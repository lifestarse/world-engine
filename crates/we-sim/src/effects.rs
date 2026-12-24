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
use we_contracts::actions::EntityId;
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
    let mut ents: BTreeMap<EntityId, Option<StateKeyOf>> = BTreeMap::new();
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
                    ents.insert(EntityId::Item(*item), None);
                }
            },
            Effect::ItemMoved { item, .. } | Effect::ItemHidden { item, .. } | Effect::ItemOwner { item, .. } if item_now(&items, *item).is_none() => return fail(format!("no item {item:?}")),
            Effect::EntityState { entity, from, to } => {
                match entity {
                    EntityId::Item(item) if item_now(&items, *item).is_none() => return fail(format!("no item {item:?}")),
                    EntityId::Actor(ActorId::Person(p)) | EntityId::Part(ActorId::Person(p), _) if !st.people.contains(*p) => return Err(SimError::UnknownPerson(format!("{p:?}"))),
                    _ => {}
                }
                let cur = match ents.get(entity) {
                    Some(s) => s.as_ref(),
                    None => st.entity_states.get(entity),
                };
                if from.is_some() && cur != from.as_ref() {
                    return fail(format!("{entity:?} is not in the expected state"));
                }
                ents.insert(entity.clone(), Some(to.clone()));
            }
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

/// \[NEW\] The effects of a long act that finished or was stopped, resolved against the world of now
/// (s11 3.10). The act planned them when it STARTED, and others may have changed or used up its
/// things since. The strict precheck of `apply_effects` would refuse the whole batch over one such
/// thing, and the time, the skill mark and the wounds of the act with it. Every caller that applies
/// the contract of a process report passes it through here first.
///
/// Returns the effects to apply, in order, each state change expecting the state its entity has now
/// (or the one an earlier effect of the batch leaves), and the effects left out, for the caller to
/// report: those on a thing or person no longer there.
pub fn settle_late(st: &WorldState, effects: &[Effect]) -> (Vec<Effect>, Vec<Effect>) {
    use we_contracts::scales::ItemState as IS;
    let mut items: BTreeMap<we_core::id::ItemId, Option<IS>> = BTreeMap::new();
    let mut ents: BTreeMap<EntityId, Option<StateKeyOf>> = BTreeMap::new();
    let mut places: BTreeMap<we_core::id::PlaceId, StateKeyOf> = BTreeMap::new();
    let (mut kept, mut left_out) = (Vec::new(), Vec::new());
    for e in effects {
        let item = match e {
            Effect::ItemState { item, .. }
            | Effect::ItemMoved { item, .. }
            | Effect::ItemHidden { item, .. }
            | Effect::ItemOwner { item, .. }
            | Effect::Text { item, .. }
            | Effect::EntityState { entity: EntityId::Item(item), .. } => Some(*item),
            _ => None,
        };
        // The record state of the thing the effect is on; None: no such thing, or not on a thing.
        let now = item.and_then(|id| items.get(&id).copied().unwrap_or_else(|| st.items.get(id).map(|it| it.state)));
        let gone = match e {
            Effect::EntityState { entity: EntityId::Actor(ActorId::Person(p)) | EntityId::Part(ActorId::Person(p), _), .. } => !st.people.contains(*p),
            _ => item.is_some() && now.is_none(),
        };
        if gone {
            left_out.push(e.clone());
            continue;
        }
        kept.push(match e {
            Effect::ItemState { item, to, .. } => {
                items.insert(*item, Some(*to));
                ents.insert(EntityId::Item(*item), None);
                Effect::ItemState { item: *item, from: now, to: *to }
            }
            Effect::EntityState { entity, to, .. } => {
                let from = ents.insert(entity.clone(), Some(to.clone())).unwrap_or_else(|| st.entity_states.get(entity).cloned());
                Effect::EntityState { entity: entity.clone(), from, to: to.clone() }
            }
            Effect::PlaceState { place, to, .. } => {
                let from = places.insert(*place, to.clone()).or_else(|| st.place_states.get(place).cloned());
                Effect::PlaceState { place: *place, from, to: to.clone() }
            }
            Effect::ItemMade { spec, .. } => {
                for used in &spec.from {
                    items.insert(*used, None);
                }
                e.clone()
            }
            _ => e.clone(),
        });
    }
    (kept, left_out)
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
            we_mind::apply_action_effects(effects, src, &mut stores, now, st.seed, &bases, day_min, &or.mind).map_err(|e| SimError::Effects(e.to_string()))?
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
    // 2. Everything else, in order.
    for e in effects {
        match e {
            Effect::Need { who, need, delta } => {
                let ctx = st.step_ctx(*who, at);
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
                                p.ext.ate_kcal += kcal as i64;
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
                            p.ext.drank_ml += ml as i64;
                        }
                        p.ext.last_drink = now;
                    }
                    NeedKey::Sleep => {
                        if let (Some(b), true) = (p.body.as_mut(), *delta > 0) {
                            b.fall_asleep(Some(f64::from(*delta)), None, &ctx, &mut sink);
                        }
                        p.ext.woke = now + i64::from((*delta).max(0));
                    }
                    NeedKey::Fatigue => {
                        p.ext.met_min += i64::from(*delta);
                        // Minutes the effort covered: the action's own Time effect in this batch.
                        let cover = effects.iter().find_map(|x| match x {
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
            Effect::Time { who: ActorId::Person(pid), spent } => {
                if let Some(p) = st.people.get_mut(*pid) {
                    p.ext.onscreen = Some(at.saturating_add(*spent));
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
            Effect::ItemState { item, from, to } => {
                let _ = from; // checked by the precheck, in batch order
                if let Some(it) = st.items.get_mut(*item) {
                    it.state = *to;
                }
                // One state per thing: the newer closed state replaces an open key ("cut", then "wet").
                st.entity_states.remove(&EntityId::Item(*item));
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
                    st.remove_item(*used);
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
            Effect::PlaceState { place, from, to } => {
                let _ = from; // checked by the precheck, in batch order
                st.place_states.insert(*place, to.clone());
                out.push(SimEvent::Applied { owner: "acts".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::EntityState { entity, to, .. } => {
                // `from` is checked by the precheck, in batch order. The record state of an item
                // stays: cleaning or cutting a wet, lit or broken thing neither dries, puts out nor
                // mends it. Only `ItemState` changes the record.
                st.entity_states.insert(entity.clone(), to.clone());
                out.push(SimEvent::Applied { owner: "acts".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::ItemOwner { item, to } => {
                if let Some(it) = st.items.get_mut(*item) {
                    it.owner = *to;
                }
                out.push(SimEvent::Applied { owner: "space".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Trace { place, kind, key, channel, by, life } => {
                // The effect carries its life, so the environment does not change it.
                let env = we_acts::trace::TraceEnv::default();
                st.acts.leave_trace(*place, *kind, key.clone(), *channel, *by, at, env, we_acts::FamilyId::core(), Some(Some(*life)), we_contracts::simple::SimpleValue::NULL);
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
                    // contract effects are applied in turn, other than process reports and the
                    // traces, which the acts store has already laid itself.
                    if let ProcessOp::Interrupt { .. } = op {
                        if let Some(rep) = st.acts.interrupt(id, at, None) {
                            let follow: Vec<Effect> = rep.contract.into_iter().filter(|x| !matches!(x, Effect::Process { .. } | Effect::Trace { .. })).collect();
                            let (follow, left_out) = settle_late(st, &follow);
                            for x in left_out {
                                out.extend(st.gap("sim.effects.interrupt_late", format!("{x:?}")));
                            }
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
    use super::*;
    use crate::state::{PersonInit, SiteState};
    use we_contracts::effect::ProcessOp;
    use we_contracts::keys::{ClassId, SpecKey, StateKey};
    use we_contracts::scales::{ItemKind, ItemSize, ItemState, PlaceSlot};
    use we_core::id::{CellId, ItemId, PlaceId, ProcessId, SiteId, WorldSeed};
    use we_core::scale::SkillId;

    const PLACE: PlaceId = PlaceId(77);

    fn key(k: &str) -> StateKey {
        StateKey::new(k).expect("key")
    }

    /// One person and one whole loaf at `PLACE`.
    fn world(or: &WorldOracles) -> (WorldState, PersonId, ItemId) {
        let now = Instant::at_minute(10_000);
        let site = SiteId { cell: CellId(7), nth: 0 };
        let mut st = WorldState::new(WorldSeed(6), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now));
        let mut init = PersonInit::new("p0".to_string(), site);
        init.age = Some(30.0);
        let who = st.add_person(or, init).expect("person").0;
        let at = we_contracts::items::ItemAt::Place { slot: PlaceSlot::Place, holder: PLACE, pos: None };
        let loaf = st.items.create(&mut st.ids, ItemKind::Food, SpecKey::new("bread").expect("key"), 0.5, ItemSize::Small, at, None);
        (st, who, loaf)
    }

    fn open(item: ItemId, from: Option<&str>, to: &str) -> Effect {
        Effect::EntityState { entity: EntityId::Item(item), from: from.map(key), to: key(to) }
    }

    fn state_of(st: &WorldState, item: ItemId) -> Option<&str> {
        st.entity_states.get(&EntityId::Item(item)).map(|k| k.as_str())
    }

    /// A going long act of `who`, half worked, that found the loaf `cut` and will leave it cooked.
    fn cooking(st: &mut WorldState, who: PersonId, loaf: ItemId) -> ProcessId {
        let me = ActorId::Person(who);
        let frame = we_contracts::acts::ActFrame { cls: ClassId::new("cook").expect("key"), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: we_contracts::scales::FrameSource::Free };
        let effects = vec![
            we_acts::ActEffect::StateChange { entity: EntityId::Item(loaf), from: Some(key("cut")), to: key("cooked") },
            we_acts::ActEffect::SkillUsed { who: me, skill: SkillId::CRAFT },
        ];
        let at = st.now;
        let id = st.acts.start_process(&mut st.ids, me, we_acts::Plan { frame, steps: vec![] }, 90.0, Some(PLACE), effects, we_acts::FamilyId::core(), we_contracts::simple::SimpleValue::NULL, at);
        st.acts.processes.get_mut(&id).expect("going").done_s = 45.0;
        id
    }

    fn stop(st: &mut WorldState, or: &WorldOracles, id: ProcessId) -> Vec<SimEvent> {
        let why = we_contracts::actions::CodeKey::new("t.stop").expect("key");
        let at = st.now;
        apply_effects(st, or, &[Effect::Process { op: ProcessOp::Interrupt { id, why } }], None, at).expect("interrupt")
    }

    fn marked(st: &WorldState, who: PersonId) -> bool {
        st.people.get(who).is_some_and(|p| p.mind.marks.contains(&SkillId::CRAFT))
    }

    fn gaps(ev: &[SimEvent]) -> usize {
        ev.iter().filter(|e| matches!(e, SimEvent::Gap { .. })).count()
    }

    #[test]
    fn two_open_states_of_one_thing_in_one_batch_are_judged_in_order() {
        let or = WorldOracles::bare();
        let (mut st, _, loaf) = world(&or);
        let at = st.now;
        apply_effects(&mut st, &or, &[open(loaf, None, "cut")], None, at).expect("cut");
        // The second change of a batch expects what the first one left, not what was stored.
        assert!(apply_effects(&mut st, &or, &[open(loaf, Some("cut"), "cooked"), open(loaf, Some("cut"), "coated")], None, at).is_err());
        assert_eq!(state_of(&st, loaf), Some("cut"), "a refused batch writes nothing");
        apply_effects(&mut st, &or, &[open(loaf, Some("cut"), "cooked"), open(loaf, Some("cooked"), "coated")], None, at).expect("cooked, then coated");
        assert_eq!(state_of(&st, loaf), Some("coated"));
    }

    #[test]
    fn a_long_act_stopped_after_its_thing_changed_keeps_its_skill_mark() {
        let or = WorldOracles::bare();
        let (mut st, who, loaf) = world(&or);
        let at = st.now;
        apply_effects(&mut st, &or, &[open(loaf, None, "cut")], None, at).expect("cut");
        let id = cooking(&mut st, who, loaf);
        // Another wets the loaf meanwhile: it is no longer in the state the cook found it in.
        apply_effects(&mut st, &or, &[Effect::ItemState { item: loaf, from: None, to: ItemState::Wet }], None, at).expect("wet");
        assert_eq!(state_of(&st, loaf), None);
        assert!(!marked(&st, who));
        let ev = stop(&mut st, &or, id);
        assert_eq!(gaps(&ev), 0, "{ev:?}");
        assert_eq!(state_of(&st, loaf), Some("half"));
        assert_eq!(st.items.get(loaf).map(|i| i.state), Some(ItemState::Wet), "an open state does not dry the thing");
        assert!(marked(&st, who));
    }

    #[test]
    fn a_long_act_stopped_after_its_thing_is_gone_loses_only_that_change() {
        let or = WorldOracles::bare();
        let (mut st, who, loaf) = world(&or);
        let id = cooking(&mut st, who, loaf);
        st.remove_item(loaf);
        let ev = stop(&mut st, &or, id);
        assert_eq!(gaps(&ev), 1, "the lost change is reported: {ev:?}");
        assert_eq!(state_of(&st, loaf), None);
        assert!(marked(&st, who));
    }

    #[test]
    fn late_effects_expect_the_states_of_now() {
        let or = WorldOracles::bare();
        let (mut st, _, loaf) = world(&or);
        let at = st.now;
        let record = |from, to| Effect::ItemState { item: loaf, from, to };
        let hearth = |from: Option<&str>, to: &str| Effect::PlaceState { place: PLACE, from: from.map(key), to: key(to) };
        apply_effects(&mut st, &or, &[hearth(None, "swept")], None, at).expect("swept");
        // Every `from` is stale; the chain inside the batch is kept, and the result is applicable.
        let late = [open(loaf, Some("cut"), "cooked"), open(loaf, Some("cooked"), "coated"), record(Some(ItemState::Lit), ItemState::Wet), open(loaf, Some("coated"), "half"), hearth(Some("dirty"), "half")];
        let (kept, left_out) = settle_late(&st, &late);
        assert_eq!(kept, vec![open(loaf, None, "cooked"), open(loaf, Some("cooked"), "coated"), record(Some(ItemState::Whole), ItemState::Wet), open(loaf, None, "half"), hearth(Some("swept"), "half")]);
        assert_eq!(left_out, vec![]);
        apply_effects(&mut st, &or, &kept, None, at).expect("applicable");
        // Of a thing used up, only what was to happen to it is left out.
        st.remove_item(loaf);
        let late = [record(None, ItemState::Broken), hearth(Some("dirty"), "swept")];
        let (kept, left_out) = settle_late(&st, &late);
        assert_eq!((kept, left_out), (vec![hearth(Some("half"), "swept")], vec![record(None, ItemState::Broken)]));
    }
}
