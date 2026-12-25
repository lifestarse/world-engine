//! `apply_effects`: the single-writer router (ARCHITECTURE.md 8.3). Each effect goes to the
//! store that owns it; every mutation ends in events. Mind-owned effects (money, goods, mood,
//! skill marks, ties, obligations) are applied atomically by we-mind; money and goods are
//! double-entry there.
use crate::error::{SimError, SimResult};
use crate::events::SimEvent;
use crate::law::{record_offence, surrender, RawCase};
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{Effect, Party, StoreOwner};
use we_contracts::scales::NeedKey;
use we_contracts::validate::Record;
use we_core::id::{ActorId, PersonId};
use we_core::time::Instant;
use we_mind::person::ties::Tie;
use we_mind::{EffectSource, Econ, MindState, MindStores};

fn persons_of(effects: &[Effect]) -> BTreeSet<PersonId> {
    let mut s = BTreeSet::new();
    let party = |p: &Party, s: &mut BTreeSet<PersonId>| {
        if let Party::Person(id) = p {
            s.insert(*id);
        }
    };
    for e in effects {
        match e {
            Effect::Money { from, to, .. } | Effect::Thing { from, to, .. } => {
                party(from, &mut s);
                party(to, &mut s);
            }
            Effect::Mood { who, .. } | Effect::Skill { who, .. } => {
                s.insert(*who);
            }
            _ => {}
        }
    }
    s
}

/// Simulated location of an actor during the precheck: None = nowhere, Some(None) = in transit.
type SimWhere = Option<Option<we_core::id::PlaceId>>;

fn precheck(st: &WorldState, effects: &[Effect], at: Instant) -> SimResult<()> {
    use we_contracts::scales::ItemState as IS;
    let fail = |m: String| Err(SimError::Effects(m));
    let mut items: BTreeMap<we_core::id::ItemId, Option<IS>> = BTreeMap::new();
    let mut places: BTreeMap<we_core::id::PlaceId, Option<StateKeyOf>> = BTreeMap::new();
    let mut whereis: BTreeMap<ActorId, SimWhere> = BTreeMap::new();
    let item_now = |items: &BTreeMap<we_core::id::ItemId, Option<IS>>, id: we_core::id::ItemId| -> Option<IS> {
        match items.get(&id) {
            Some(s) => *s,
            None => st.items.get(id).map(|it| it.state),
        }
    };
    let where_now = |w: &BTreeMap<ActorId, SimWhere>, a: ActorId| -> SimWhere {
        match w.get(&a) {
            Some(s) => *s,
            None => st.whereabouts.where_is(a).map(|x| if x.transit.is_some() { None } else { Some(x.place) }),
        }
    };
    for e in effects {
        match e {
            Effect::ItemState { item, from, to } => match item_now(&items, *item) {
                None => return fail(format!("no item {item:?}")),
                Some(s) if from.is_some_and(|f| f != s) => return fail(format!("item {item:?} is not in the expected state")),
                Some(_) => {
                    items.insert(*item, Some(*to));
                }
            },
            Effect::ItemMoved { item, .. } | Effect::ItemHidden { item, .. } if item_now(&items, *item).is_none() => return fail(format!("no item {item:?}")),
            Effect::Text { item, .. } if item_now(&items, *item).is_none() => return fail(format!("no text item {item:?}")),
            Effect::ItemMade { spec, .. } => {
                for used in &spec.from {
                    items.insert(*used, None);
                }
            }
            Effect::PlaceState { place, from, to } => {
                let cur = match places.get(place) {
                    Some(s) => s.clone(),
                    None => st.place_states.get(place).cloned(),
                };
                if let Some(f) = from {
                    if cur.as_ref() != Some(f) {
                        return fail(format!("place {place:?} is not in the expected state"));
                    }
                }
                places.insert(*place, Some(to.clone()));
            }
            Effect::Process { op } if !matches!(op, we_contracts::effect::ProcessOp::Start { .. }) && !st.acts.processes.contains_key(&op.id()) && !st.marks.processes.contains_key(&op.id()) => {
                return fail(format!("no process {:?}", op.id()))
            }
            Effect::Move { who, to } => match where_now(&whereis, *who) {
                Some(None) => return fail(format!("{who:?} is travelling")),
                _ => {
                    whereis.insert(*who, Some(Some(to.place)));
                }
            },
            Effect::Transit { who, transit } => match where_now(&whereis, *who) {
                None => return fail(format!("{who:?} is nowhere")),
                Some(None) => return fail(format!("{who:?} cannot start this transit")),
                Some(Some(p)) if p == transit.to => return fail(format!("{who:?} cannot start this transit")),
                Some(Some(_)) => {
                    if !(transit.arrive >= transit.depart) {
                        return fail(format!("{who:?}: transit arrives before it departs"));
                    }
                    whereis.insert(*who, Some(None));
                }
            },
            Effect::Need { who, .. } if !st.people.contains(*who) => return Err(SimError::UnknownPerson(format!("{who:?}"))),
            Effect::Learn { who, fact, source } => {
                let value = we_perception::knowledge::Value::from_json(fact.value.get()).map_err(|x| SimError::Effects(x.to_string()))?;
                value.validate().map_err(|x| SimError::Effects(x.to_string()))?;
                use we_contracts::scales::MemorySource as M;
                let needs_teller = matches!(source.kind, M::Heard | M::Lie) && source.from.is_none();
                if needs_teller || source.kind == M::Inferred {
                    return fail(format!("learn {:?}: this source needs a teller or bases", fact.fact));
                }
                st.knowledge.check_alive(ActorId::Person(*who), at).map_err(|x| SimError::Effects(x.to_string()))?;
            }
            _ => {}
        }
    }
    Ok(())
}

type StateKeyOf = we_contracts::keys::StateKey;

/// When the act of `who` behind a batch applied at `at` began: a batch is applied when its act ends, and
/// its Time effect says how long the act took. Without one the batch is a moment of its own.
fn act_start(effects: &[Effect], who: PersonId, at: Instant) -> Instant {
    let spent = effects.iter().rev().find_map(|e| match e {
        Effect::Time { who: ActorId::Person(w), spent } if *w == who => Some(spent.0.max(0)),
        _ => None,
    });
    at.saturating_add(we_core::time::Span(-spent.unwrap_or(0)))
}

/// Whose body this effect starts a course in (a sleep, a drink), which runs from the moment of the act.
fn starts_a_course(e: &Effect) -> Option<PersonId> {
    match e {
        Effect::Need { who, need: NeedKey::Sleep, delta } if *delta > 0 => Some(*who),
        Effect::Intox { who: ActorId::Person(p), .. } => Some(*p),
        _ => None,
    }
}

/// Applies a batch of effects at `at`. `src` names the action that produced them (memories and
/// tie causes). On `Err` nothing was applied: every fallible condition (items, place states,
/// whereabouts, unknown persons, knowledge values) is checked over the whole batch first, and the
/// mind-owned part is atomic in we-mind. Follow-up effects of an interrupted process are applied
/// as their own batch; their failure is a gap, not an error of this batch.
pub fn apply_effects(st: &mut WorldState, or: &WorldOracles, effects: &[Effect], src: Option<&EffectSource>, at: Instant) -> SimResult<Vec<SimEvent>> {
    for e in effects {
        if let Some(err) = e.errors().into_iter().next() {
            return Err(SimError::Effects(err.to_string()));
        }
    }
    // Every fallible store precondition is checked before anything is written (atomic batch):
    // the batch is simulated in order over the item, place-state and whereabouts tables, so a
    // later effect that depends on an earlier one of the same batch is judged against it.
    precheck(st, effects, at)?;
    let mut out = Vec::new();
    let now = at.minute().0;
    // [NEW] A lie the listener saw through leaves a grudge (listener -> speaker, +1): the mind
    // batch gets the derived tie effect, so it is atomic with the rest of the batch.
    let mut mind_batch: Vec<Effect> = effects.iter().filter(|e| e.owner() == StoreOwner::Mind).cloned().collect();
    for e in effects {
        if let Effect::Lie { speaker: ActorId::Person(s), listener: ActorId::Person(l), believed: false } = e {
            if s != l {
                mind_batch.push(Effect::Tie { a: *l, b: *s, scale: we_contracts::scales::TieScale::Grudge, delta: 1 });
            }
        }
    }
    // 1. Mind-owned stores, one atomic batch.
    if !mind_batch.is_empty() {
        let effects = &mind_batch[..];
        let ids = persons_of(effects);
        let mut minds: BTreeMap<PersonId, MindState> = BTreeMap::new();
        let mut econs: BTreeMap<PersonId, Econ> = BTreeMap::new();
        let mut day_min = 1440;
        for id in &ids {
            if let Some(p) = st.people.get(*id) {
                minds.insert(*id, p.mind.clone());
                econs.insert(*id, p.econ.clone());
                day_min = st.sites.get(p.core.site).map(|s| s.day_min).unwrap_or(1440);
            }
        }
        // A tie touched for the first time between kin starts from its kin base (s07 ties, w1
        // 3.18; integration v2, F12), not from a stranger's 0.
        let tied: Vec<PersonId> = effects.iter().flat_map(|e| match e {
            Effect::Tie { a, b, .. } => vec![*a, *b],
            _ => Vec::new(),
        }).collect::<BTreeSet<PersonId>>().into_iter().collect();
        let bases = crate::kin::bases_among(st, &tied);
        let events = {
            let mut stores = MindStores { minds: &mut minds, econs: &mut econs, accounts: &mut st.accounts, ties: &mut st.ties, obligations: &mut st.obligations };
            we_mind::apply_action_effects(effects, src, &mut stores, now, st.seed, &bases, day_min, &or.mind).map_err(SimError::Mind)?
        };
        for (id, m) in minds {
            if let Some(p) = st.people.get_mut(id) {
                p.mind = m;
            }
        }
        for (id, e) in econs {
            if let Some(p) = st.people.get_mut(id) {
                p.econ = e;
            }
        }
        out.extend(events.into_iter().map(SimEvent::Mind));
    }
    // [NEW] A body is stepped once a day, so between two steps its clock stands at the last midnight. A
    // sleep and a drink run from the start of their act: the body is first brought there, or a sleep
    // of ten in the evening would have been slept by the morning before, and the drink burnt off.
    // Before the loop, which logs the effort of this very act for the next step.
    for pid in effects.iter().filter_map(starts_a_course).collect::<BTreeSet<PersonId>>() {
        out.extend(crate::daily::catch_up_person(st, or, pid, act_start(effects, pid, at)));
    }
    // 2. Everything else, in order.
    for e in effects {
        match e {
            Effect::Need { who, need, delta } => {
                let ctx = st.step_ctx(*who, at);
                let began = act_start(effects, *who, at).minute().0;
                let Some(p) = st.people.get_mut(*who) else { continue };
                let mut sink = Vec::new();
                match need {
                    NeedKey::Hunger => {
                        if let (Some(b), true) = (p.body.as_mut(), *delta > 0) {
                            // A person eats until sated (integration v2, life:WB-01): the verb's
                            // energy is the most a meal gives; it takes no more than brings the
                            // short-term store (we-body `food_cap`) up to full, counting what the
                            // body has spent since its last step (the daily tick steps it later)
                            // and what is still in the gut. Otherwise every meal of an on-screen
                            // day on top of a full store was laid down as fat.
                            let minutes = at.since(p.cursor).as_seconds_f64().max(0.0) / 60.0;
                            let met = crate::daily::mean_met(p.ext.met_min, p.ext.met_cover_min, minutes).unwrap_or(1.0);
                            let r = &b.needs.reserves;
                            let spent = r.spend_kcal(minutes, met, 0.0);
                            let room = (r.food_cap(ctx.day_min, &or.body) - (r.store_kcal - spent) - r.gut_kcal).max(0.0);
                            let kcal = f64::from(*delta).min(room).round();
                            if kcal > 0.0 {
                                b.eat(kcal, 0.0);
                            }
                        }
                        p.ext.last_meal = now;
                    }
                    NeedKey::Thirst => {
                        if let (Some(b), true) = (p.body.as_mut(), *delta > 0) {
                            // The verb's water is the least a drink takes; a thirsty person drinks
                            // to satiety (we-body `drink_to_satiety_ml`, requests/we-sim.md 9).
                            let ml = b.needs.reserves.drink_to_satiety_ml(f64::from(*delta)).round();
                            b.drink(ml, false, false, &or.body);
                        }
                        p.ext.last_drink = now;
                    }
                    NeedKey::Sleep => {
                        if let (Some(b), true) = (p.body.as_mut(), *delta > 0) {
                            b.fall_asleep(Some(f64::from(*delta)), None, &ctx, &mut sink);
                        }
                        p.ext.woke = began + i64::from((*delta).max(0));
                    }
                    NeedKey::Fatigue => {
                        p.ext.met_min += i64::from(*delta);
                        // Minutes the effort covered: the action's own Time effect in this batch.
                        let cover = effects.iter().rev().find_map(|x| match x {
                            Effect::Time { who: ActorId::Person(w), spent } if w == who => Some(spent.as_minutes_ceil()),
                            _ => None,
                        });
                        p.ext.met_cover_min += cover.unwrap_or(0).max(0);
                    }
                    NeedKey::Hygiene => p.ext.last_wash = now,
                    NeedKey::Social => p.ext.last_talk = now,
                    NeedKey::Warmth | NeedKey::Bladder => out.push(SimEvent::Routed { owner: "body".to_string(), effect: Box::new(e.clone()) }),
                }
            }
            Effect::Intox { who: ActorId::Person(pid), ethanol_g } => {
                if let Some(b) = st.people.get_mut(*pid).and_then(|p| p.body.as_mut()) {
                    b.alcohol(*ethanol_g, true);
                }
            }
            Effect::Wound { who: ActorId::Person(pid), wound } => {
                let ok = st.people.get_mut(*pid).and_then(|p| p.body.as_mut()).map(|b| crate::daily::wound_body(b, wound)).unwrap_or(false);
                if !ok {
                    out.push(SimEvent::Routed { owner: "body".to_string(), effect: Box::new(e.clone()) });
                }
            }
            Effect::Learn { who, fact, source } => {
                // Parsed and validated by the precheck; a residual refusal is a gap.
                match we_perception::knowledge::Value::from_json(fact.value.get()) {
                    Ok(value) => {
                        let mut l = we_perception::knowledge::Learn::new(fact.fact.clone(), value, at);
                        l.source = source.kind;
                        if let Some(from) = source.from {
                            // The teller as an actor the listener has not named (s08 provenance).
                            l.from = we_perception::knowledge::Provenance::One(we_perception::knowledge::TellerRef::new(Some(from), we_perception::knowledge::PersonRef::Someone));
                        }
                        if let Err(x) = st.knowledge.learn(ActorId::Person(*who), l) {
                            out.extend(st.gap("sim.effects.learn", format!("{who:?}:{x}")));
                        }
                    }
                    Err(x) => out.extend(st.gap("sim.effects.learn", format!("{who:?}:{x}"))),
                }
            }
            Effect::Known { who, whom } => {
                if st.ties.get(*who, *whom).is_none() {
                    st.ties.insert(*who, *whom, Tie::new(0, 0, now));
                }
            }
            Effect::Move { who, to } => {
                // A placed person is moved (removed and placed again); the precheck refused one in transit.
                st.whereabouts.remove(*who);
                if let Err(x) = st.whereabouts.place(*who, to.place, to.pos, Some(at)) {
                    out.extend(st.gap("sim.effects.move", format!("{who:?}:{x}")));
                }
                if let ActorId::Person(pid) = who {
                    note_arrival(st, *pid, to.place, at);
                }
                out.push(SimEvent::Arrived { who: *who, place: to.place, at });
            }
            Effect::Offence { kind, actor, victim } => {
                let victim_alive = victim.and_then(|v| st.people.get(v)).is_some_and(|p| p.core.alive);
                let witnesses: Vec<PersonId> = match st.whereabouts.place_of(ActorId::Person(*actor)) {
                    Some(pl) => st.whereabouts.who_at(pl).into_iter().filter_map(|a| a.person()).filter(|p| p != actor && Some(*p) != *victim).collect(),
                    None => Vec::new(),
                };
                let at_war = victim.is_some_and(|v| crate::polity::stance(st, *actor, v) == crate::polity::Stance::Enemy);
                let raw = RawCase { at, kind: *kind, actor: *actor, victim: *victim, witnesses, victim_alive, actor_left: false, self_defence: false, at_war_with_victim: at_war };
                record_offence(st, raw);
            }
            Effect::Surrender { who: ActorId::Person(pid), to } => {
                st.society.captives.insert(*pid, surrender(*pid, &format!("{to:?}"), at));
            }
            Effect::Time { who: ActorId::Person(pid), .. } => {
                // w1 3.10: `onscreen_m` is the end of the action, and a batch is applied when its act
                // ends (`act_start`): `at` already holds the time spent.
                if let Some(p) = st.people.get_mut(*pid) {
                    p.ext.onscreen = Some(at);
                }
            }
            Effect::Aid { who: ActorId::Person(pid), wound, kind, ok } => {
                let degree = if *ok { we_core::scale::Degree::Success } else { we_core::scale::Degree::Failure };
                let done = st.people.get_mut(*pid).and_then(|p| p.body.as_mut()).map(|b| b.aid(*kind, Some(*wound), degree));
                match done {
                    Some(_) => out.push(SimEvent::Applied { owner: "body".to_string(), effect: Box::new(e.clone()) }),
                    None => out.push(SimEvent::Routed { owner: "body".to_string(), effect: Box::new(e.clone()) }),
                }
            }
            Effect::Posture { who: ActorId::Person(pid), to } => {
                if let Some(p) = st.people.get_mut(*pid) {
                    p.ext.posture = Some(*to);
                    out.push(SimEvent::Applied { owner: "body".to_string(), effect: Box::new(e.clone()) });
                }
            }
            // `from` was checked by the precheck, in batch order.
            Effect::ItemState { item, from: _, to } => {
                if let Some(it) = st.items.get_mut(*item) {
                    it.state = *to;
                }
                out.push(SimEvent::Applied { owner: "space".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::ItemMoved { item, to } => {
                if let Some(it) = st.items.get_mut(*item) {
                    it.at = to.clone();
                }
                out.push(SimEvent::Applied { owner: "space".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::ItemHidden { item, hidden } => {
                if let Some(it) = st.items.get_mut(*item) {
                    it.hidden = *hidden;
                }
                out.push(SimEvent::Applied { owner: "space".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::ItemMade { spec, by, at: place } => {
                for used in &spec.from {
                    st.items.remove(*used);
                }
                let size = we_space::items::mass_of(spec.spec.as_str()).map_or(we_contracts::scales::ItemSize::Small, |(_, s)| s);
                let mass = if spec.mass_kg.is_finite() && spec.mass_kg > 0.0 { spec.mass_kg } else { we_space::items::mass_of(spec.spec.as_str()).map_or(0.1, |(m, _)| m) };
                let place_at = we_contracts::items::ItemAt::Place { slot: we_contracts::scales::PlaceSlot::Place, holder: *place, pos: None };
                let id = st.items.create(&mut st.ids, spec.kind, spec.spec.clone(), mass, size, place_at, Some(*by));
                if let Some(it) = st.items.get_mut(id) {
                    it.state = spec.state;
                }
                out.push(SimEvent::Applied { owner: "space".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Transit { who, transit } => {
                let minutes = transit.arrive.since(transit.depart).as_ms() as f64 / 60_000.0;
                let mode = we_space::transport::TransportMode::of_travel(transit.mode);
                if let Err(x) = st.whereabouts.start_move(*who, transit.to, transit.depart, Some(minutes), mode) {
                    out.extend(st.gap("sim.effects.transit", format!("{who:?}:{x}")));
                }
                out.push(SimEvent::Applied { owner: "space".to_string(), effect: Box::new(e.clone()) });
            }
            // `from` was checked by the precheck, in batch order.
            Effect::PlaceState { place, from: _, to } => {
                st.place_states.insert(*place, to.clone());
                out.push(SimEvent::Applied { owner: "acts".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Trace { place, kind, by, life } => {
                let env = we_acts::trace::TraceEnv { indoors: false, rain: false, wind: false };
                let Ok(fam) = we_acts::catalog::FamilyId::new(we_acts::catalog::FamilyId::CORE) else { continue };
                st.acts.leave_trace(*place, *kind, *by, at, env, fam, Some(Some(*life)), we_contracts::simple::SimpleValue::NULL);
                out.push(SimEvent::Applied { owner: "acts".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Door { door, to } => {
                st.marks.set_door(*door, *to);
                out.push(SimEvent::Applied { owner: "space".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Grab { who, target, on } => {
                st.marks.set_grab(*who, *target, *on);
                out.push(SimEvent::Applied { owner: "space".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Hidden { who, from, hidden } => {
                st.marks.set_hidden(*who, *from, *hidden);
                out.push(SimEvent::Applied { owner: "perception".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Lie { speaker, listener, believed } => {
                st.marks.lies.push(crate::marks::LieRow { speaker: *speaker, listener: *listener, believed: *believed, at });
                out.push(SimEvent::Applied { owner: "perception".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Signal { from, signature } => {
                st.marks.signals.push(crate::marks::SignalRow { from: *from, gesture: signature.gesture, to: signature.to, at });
                out.push(SimEvent::Applied { owner: "perception".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Text { who, item, op } => {
                st.marks.text(*who, *item, *op, at);
                out.push(SimEvent::Applied { owner: "perception".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Forced { who, cause } => {
                use we_contracts::scales::ForcedCause as F;
                st.marks.forced.insert(*who, (*cause, at));
                // [NEW] Falling, being knocked down, swept away or knocked out leaves a person lying.
                if matches!(cause, F::Fell | F::Pushed | F::Swept | F::Unconscious) {
                    if let ActorId::Person(pid) = who {
                        if let Some(p) = st.people.get_mut(*pid) {
                            p.ext.posture = Some(we_contracts::scales::Posture::LieDown);
                        }
                    }
                }
                out.push(SimEvent::Applied { owner: "body".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Process { op } => {
                use we_contracts::effect::ProcessOp;
                let id = op.id();
                if st.acts.processes.contains_key(&id) {
                    // The acts store owns it: an interrupt from outside stops it there and its
                    // contract effects (other than process reports) are applied in turn.
                    if let ProcessOp::Interrupt { .. } = op {
                        if let Some(rep) = st.acts.interrupt(id, at, None) {
                            let follow: Vec<Effect> = rep.contract.into_iter().filter(|x| !matches!(x, Effect::Process { .. })).collect();
                            if !follow.is_empty() {
                                match apply_effects(st, or, &follow, src, at) {
                                    Ok(ev) => out.extend(ev),
                                    Err(x) => out.extend(st.gap("sim.effects.interrupt_follow", x.to_string())),
                                }
                            }
                        }
                    }
                    out.push(SimEvent::Applied { owner: "acts".to_string(), effect: Box::new(e.clone()) });
                } else if st.marks.process(op, at) {
                    out.push(SimEvent::Applied { owner: "acts".to_string(), effect: Box::new(e.clone()) });
                } else {
                    out.push(SimEvent::Routed { owner: "acts".to_string(), effect: Box::new(e.clone()) });
                }
            }
            other => {
                if other.owner() != StoreOwner::Mind {
                    out.push(SimEvent::Routed { owner: other.owner().key().to_string(), effect: Box::new(other.clone()) });
                }
            }
        }
    }
    Ok(out)
}

/// Records the first arrival at the workplace of the local day (w1 7.14).
pub fn note_arrival(st: &mut WorldState, pid: PersonId, place: we_core::id::PlaceId, at: Instant) {
    let lt = st.clock_of(pid).local(at);
    if let Some(p) = st.people.get_mut(pid) {
        let at_work = p.econ.job.as_ref().and_then(|j| j.place) == Some(place);
        if at_work && p.ext.arrived_work.map(|(d, _)| d) != Some(lt.day) {
            p.ext.arrived_work = Some((lt.day, lt.minute));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::action::{self, NoExecutor};
    use crate::tests::{oracles, req, with_args, world};
    use we_core::time::Span;

    /// w1 3.10: a person is on screen until the end of his action, not for its length once more.
    #[test]
    fn he_is_on_screen_until_his_act_ends() {
        let or = oracles(true);
        for minutes in [420, 480] {
            let (mut st, ids) = world(54, &or);
            let me = ids[3];
            let bed = st.now;
            let sleep = with_args(req(me, "sleep"), serde_json::json!({ "minutes": minutes }));
            let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &sleep, None);
            assert!(out.done, "{:?}", out.verdict);
            assert_eq!(i64::from(out.cost.minutes), minutes);
            let p = st.people.get(me).expect("me");
            assert_eq!(p.ext.onscreen, Some(bed.saturating_add(Span::minutes(minutes))));
        }
    }
}
