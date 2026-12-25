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
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::StateKey;
use we_contracts::scales::{ItemState, NeedKey, PersonSlot};
use we_contracts::validate::Record;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId};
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
type SimWhere = Option<Option<PlaceId>>;

/// \[NEW\] The state keys that say how a thing is joined to a person or to another thing, not what
/// condition it is in. They hold side by side with the condition (a worn cloak is wet, then dry, and
/// still worn), so they never take the one open-state slot of the thing: `worn` and `off` are its
/// place (the `Worn` slot of who wears it), `attached` and `detached` are `WorldState::attached`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Join {
    Worn,
    Off,
    Attached,
    Detached,
}

fn join_of(entity: &EntityId, key: &StateKey) -> Option<(ItemId, Join)> {
    let EntityId::Item(item) = entity else { return None };
    let join = match key.as_str() {
        "worn" => Join::Worn,
        "off" => Join::Off,
        "attached" => Join::Attached,
        "detached" => Join::Detached,
        _ => return None,
    };
    Some((*item, join))
}

/// Where a thing at `at` is once it is put on or taken off: put on by the one who has it, taken off
/// into the hand of the one who wore it. None: it stays where it is.
fn joined_at(at: &ItemAt, join: Join) -> Option<ItemAt> {
    match (join, at) {
        (Join::Worn, ItemAt::Person { holder, .. }) => Some(ItemAt::Person { slot: PersonSlot::Worn, holder: *holder }),
        (Join::Off, ItemAt::Person { slot: PersonSlot::Worn, holder }) => Some(ItemAt::Person { slot: PersonSlot::Hand, holder: *holder }),
        _ => None,
    }
}

/// Whether a change of the record mends the thing: what was attached to mend it is part of it now,
/// so nothing is left to detach.
fn mends(from: ItemState, to: ItemState) -> bool {
    from == ItemState::Broken && to == ItemState::Whole
}

/// Gives a thing the state an effect names. The effect does not say how much water is in the thing, so an
/// amount known from before (`Item.soak`) ends here, also when a wet thing is wetted once more. Who knows
/// the new amount writes it afterwards.
fn set_state(it: &mut Item, to: ItemState) {
    it.state = to;
    it.soak = None;
}

/// The things of the world and the open states as the earlier effects of a batch leave them.
struct Things<'a> {
    st: &'a WorldState,
    /// Changed things; None: used up.
    items: BTreeMap<ItemId, Option<Item>>,
    /// Changed open states; None: cleared.
    open: BTreeMap<EntityId, Option<StateKey>>,
    attached: BTreeMap<ItemId, bool>,
}

impl<'a> Things<'a> {
    fn new(st: &'a WorldState) -> Things<'a> {
        Things { st, items: BTreeMap::new(), open: BTreeMap::new(), attached: BTreeMap::new() }
    }

    fn item(&self, id: ItemId) -> Option<&Item> {
        match self.items.get(&id) {
            Some(it) => it.as_ref(),
            None => self.st.items.get(id),
        }
    }

    fn open(&self, entity: &EntityId) -> Option<&StateKey> {
        match self.open.get(entity) {
            Some(key) => key.as_ref(),
            None => self.st.entity_states.get(entity),
        }
    }

    /// Whether the entity is in the state `key`: its open state, or how the thing is joined.
    fn is_in(&self, entity: &EntityId, key: &StateKey) -> bool {
        let Some((item, join)) = join_of(entity, key) else { return self.open(entity) == Some(key) };
        let worn = self.item(item).is_some_and(|it| matches!(it.at, ItemAt::Person { slot: PersonSlot::Worn, .. }));
        let attached = self.attached.get(&item).copied().unwrap_or_else(|| self.st.attached.contains(&item));
        match join {
            Join::Worn => worn,
            Join::Off => !worn,
            Join::Attached => attached,
            Join::Detached => !attached,
        }
    }

    /// Whether the thing can come to be joined so: only what someone has on him can be put on.
    fn can_join(&self, item: ItemId, join: Join) -> bool {
        join != Join::Worn || self.item(item).is_some_and(|it| it.at.holder_actor().is_some())
    }

    fn change(&mut self, id: ItemId, f: impl FnOnce(&mut Item)) {
        let mut it = self.item(id).cloned();
        if let Some(it) = it.as_mut() {
            f(it);
        }
        self.items.insert(id, it);
    }

    /// Takes in what an effect of the batch does; the same as `apply_effects` does to the stores.
    fn note(&mut self, e: &Effect) {
        match e {
            Effect::ItemState { item, to, .. } => {
                if self.item(*item).is_some_and(|it| mends(it.state, *to)) {
                    self.attached.insert(*item, false);
                }
                self.change(*item, |it| set_state(it, *to));
                self.open.insert(EntityId::Item(*item), None);
            }
            Effect::ItemMoved { item, to } => self.change(*item, |it| it.at = to.clone()),
            Effect::EntityState { entity, to, .. } => match join_of(entity, to) {
                Some((item, join @ (Join::Worn | Join::Off))) => self.change(item, |it| {
                    if let Some(at) = joined_at(&it.at, join) {
                        it.at = at;
                    }
                }),
                Some((item, join)) => {
                    self.attached.insert(item, join == Join::Attached);
                }
                None => {
                    self.open.insert(entity.clone(), Some(to.clone()));
                }
            },
            Effect::ItemMade { spec, .. } => self.items.extend(spec.from.iter().map(|used| (*used, None))),
            _ => {}
        }
    }
}

/// The things an effect changes or uses up.
fn things_of(e: &Effect) -> &[ItemId] {
    match e {
        Effect::EntityState { entity: EntityId::Item(item), .. }
        | Effect::ItemState { item, .. }
        | Effect::ItemMoved { item, .. }
        | Effect::ItemHidden { item, .. }
        | Effect::ItemOwner { item, .. }
        | Effect::Text { item, .. } => std::slice::from_ref(item),
        Effect::ItemMade { spec, .. } => &spec.from,
        _ => &[],
    }
}

fn precheck(st: &WorldState, effects: &[Effect], at: Instant) -> SimResult<()> {
    let fail = |m: String| Err(SimError::Effects(m));
    let mut things = Things::new(st);
    let mut places: BTreeMap<PlaceId, StateKey> = BTreeMap::new();
    let mut whereis: BTreeMap<ActorId, SimWhere> = BTreeMap::new();
    let where_now = |w: &BTreeMap<ActorId, SimWhere>, a: ActorId| -> SimWhere {
        match w.get(&a) {
            Some(s) => *s,
            None => st.whereabouts.where_is(a).map(|x| if x.transit.is_some() { None } else { Some(x.place) }),
        }
    };
    for e in effects {
        match e {
            Effect::ItemState { item, from, .. } => match things.item(*item) {
                None => return fail(format!("no item {item:?}")),
                Some(it) if from.is_some_and(|f| f != it.state) => return fail(format!("item {item:?} is not in the expected state")),
                Some(_) => {}
            },
            Effect::ItemMoved { item, .. } | Effect::ItemHidden { item, .. } | Effect::ItemOwner { item, .. } if things.item(*item).is_none() => return fail(format!("no item {item:?}")),
            Effect::EntityState { entity, from, to } => {
                match entity {
                    EntityId::Item(item) if things.item(*item).is_none() => return fail(format!("no item {item:?}")),
                    EntityId::Actor(ActorId::Person(p)) | EntityId::Part(ActorId::Person(p), _) if !st.people.contains(*p) => return Err(SimError::UnknownPerson(format!("{p:?}"))),
                    _ => {}
                }
                if from.as_ref().is_some_and(|f| !things.is_in(entity, f)) {
                    return fail(format!("{entity:?} is not in the expected state"));
                }
                if join_of(entity, to).is_some_and(|(item, join)| !things.can_join(item, join)) {
                    return fail(format!("{entity:?} is on nobody and cannot be {to}"));
                }
            }
            Effect::Text { item, .. } if things.item(*item).is_none() => return fail(format!("no text item {item:?}")),
            Effect::PlaceState { place, from, to } => {
                let cur = places.get(place).or_else(|| st.place_states.get(place));
                if from.is_some() && cur != from.as_ref() {
                    return fail(format!("place {place:?} is not in the expected state"));
                }
                places.insert(*place, to.clone());
            }
            Effect::Process { op } if !matches!(op, we_contracts::effect::ProcessOp::Start { .. }) && !st.acts.processes.contains_key(&op.id()) && !st.marks.processes.contains_key(&op.id()) => {
                return fail(format!("no process {:?}", op.id()))
            }
            Effect::Process { op: we_contracts::effect::ProcessOp::Interrupt { id, .. } } if st.acts.processes.get(id).is_some_and(|p| p.state == we_acts::ProcState::Going) => {
                return fail(format!("the long act {id:?} is still going: the acts store stops it, not an effect"))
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
        things.note(e);
    }
    Ok(())
}

/// \[NEW\] The effects of a long act that finished or was stopped, resolved against the world of now
/// (s11 3.10). The act planned them when it STARTED, and others may have changed or used up its
/// things since. The strict precheck of `apply_effects` would refuse the whole batch over one such
/// thing, and the time, the skill mark and the wounds of the act with it. Every caller that applies
/// the contract of a process report passes it through here first.
///
/// Returns the effects to apply, in order, each state change expecting the state its entity has now
/// (or the one an earlier effect of the batch leaves), and the effects left out, for the caller to
/// report: those on a thing or person no longer there, a product whose material is not all there any
/// more (it would be made of nothing), and the putting on of a thing nobody has on him any more.
///
/// Nobody takes a thing from afar: its coming into the hand of one who neither has it nor is at its
/// place (on the way or nowhere counts as not there) is left out, and so is every later effect of the
/// batch on that thing, which was to happen to it in his hand (else the one who carried a cloak off
/// would be the one to wear it).
pub fn settle_late(st: &WorldState, effects: &[Effect]) -> (Vec<Effect>, Vec<Effect>) {
    let mut things = Things::new(st);
    let mut places: BTreeMap<PlaceId, StateKey> = BTreeMap::new();
    // Who the batch has moved so far; None: on the way.
    let mut went: BTreeMap<ActorId, Option<PlaceId>> = BTreeMap::new();
    let place_of = |went: &BTreeMap<ActorId, Option<PlaceId>>, a: ActorId| went.get(&a).copied().unwrap_or_else(|| st.whereabouts.place_of(a));
    let mut not_taken: BTreeSet<ItemId> = BTreeSet::new();
    let (mut kept, mut left_out) = (Vec::new(), Vec::new());
    for e in effects {
        let there = things_of(e).iter().all(|item| things.item(*item).is_some() && !not_taken.contains(item));
        let possible = there
            && match e {
                Effect::EntityState { entity: EntityId::Actor(ActorId::Person(p)) | EntityId::Part(ActorId::Person(p), _), .. } => st.people.contains(*p),
                Effect::EntityState { entity, to, .. } => join_of(entity, to).is_none_or(|(item, join)| things.can_join(item, join)),
                Effect::ItemMoved { item, to: ItemAt::Person { slot: PersonSlot::Hand, holder } } => {
                    let here = place_of(&went, *holder);
                    let at_hand = things.item(*item).is_some_and(|it| match &it.at {
                        ItemAt::Person { holder: has, .. } => has == holder || (here.is_some() && place_of(&went, *has) == here),
                        ItemAt::Place { holder: place, .. } => here == Some(*place),
                    });
                    if !at_hand {
                        not_taken.insert(*item);
                    }
                    at_hand
                }
                _ => true,
            };
        if !possible {
            left_out.push(e.clone());
            continue;
        }
        kept.push(match e {
            Effect::ItemState { item, to, .. } => Effect::ItemState { item: *item, from: things.item(*item).map(|it| it.state), to: *to },
            Effect::EntityState { entity, to, .. } => Effect::EntityState { entity: entity.clone(), from: things.open(entity).cloned(), to: to.clone() },
            Effect::PlaceState { place, to, .. } => {
                let from = places.insert(*place, to.clone()).or_else(|| st.place_states.get(place).cloned());
                Effect::PlaceState { place: *place, from, to: to.clone() }
            }
            _ => e.clone(),
        });
        match e {
            Effect::Move { who, to } => {
                went.insert(*who, Some(to.place));
            }
            Effect::Transit { who, .. } => {
                went.insert(*who, None);
            }
            _ => {}
        }
        things.note(e);
    }
    (kept, left_out)
}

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
/// mind-owned part is atomic in we-mind.
///
/// A process op on a long act of the acts store only reports what that store has already done. An
/// `Interrupt` of one still going is refused: stopping it yields effects that need its family, its
/// staging and the facts of its actor, which only the world that runs the act has.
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
                        // Energy spent is no meal.
                        if *delta > 0 {
                            p.ext.last_meal = now;
                        }
                    }
                    NeedKey::Thirst => {
                        if let (Some(b), true) = (p.body.as_mut(), *delta > 0) {
                            // The verb's water is the least a drink takes; a thirsty person drinks
                            // to satiety (we-body `drink_to_satiety_ml`, requests/we-sim.md 9).
                            let ml = b.needs.reserves.drink_to_satiety_ml(f64::from(*delta)).round();
                            b.drink(ml, false, false, &or.body);
                        }
                        // Water lost is no drink.
                        if *delta > 0 {
                            p.ext.last_drink = now;
                        }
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
            Effect::Aid { who: ActorId::Person(pid), wound, kind, degree } => {
                let done = st.people.get_mut(*pid).and_then(|p| p.body.as_mut()).map(|b| b.aid(*kind, Some(*wound), *degree));
                match done {
                    Some(true) => out.push(SimEvent::Applied { owner: "body".to_string(), effect: Box::new(e.clone()) }),
                    // No body, or the body refused it (no such wound, a tourniquet off a limb): nothing
                    // was applied, so it is reported as not taken, like a wound the body did not take.
                    // It is also a gap: whoever sent the aid saw a wound the body does not have, and may
                    // already have used the bandage up.
                    Some(false) | None => {
                        out.push(SimEvent::Routed { owner: "body".to_string(), effect: Box::new(e.clone()) });
                        out.extend(st.gap("sim.effects.aid", format!("{pid:?}:{wound:?}:{}", kind.key())));
                    }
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
                    if mends(it.state, *to) {
                        st.attached.remove(item);
                    }
                    set_state(it, *to);
                }
                // One condition per thing: the newer closed state replaces an open key ("cut", then
                // "wet"). Whether it is worn or attached is not a condition and stays (`Join`).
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
            // `from` was checked by the precheck, in batch order.
            Effect::PlaceState { place, from: _, to } => {
                st.place_states.insert(*place, to.clone());
                out.push(SimEvent::Applied { owner: "acts".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::EntityState { entity, to, .. } => {
                // `from` is checked by the precheck, in batch order. The record state of an item
                // stays: cleaning or cutting a wet, lit or broken thing neither dries, puts out nor
                // mends it. Only `ItemState` changes the record.
                let owner = match join_of(entity, to) {
                    // Where the thing is worn is its place, which we-space keeps.
                    Some((item, join @ (Join::Worn | Join::Off))) => {
                        if let Some(it) = st.items.get_mut(item) {
                            if let Some(place) = joined_at(&it.at, join) {
                                it.at = place;
                            }
                        }
                        "space"
                    }
                    Some((item, Join::Attached)) => {
                        st.attached.insert(item);
                        "acts"
                    }
                    Some((item, Join::Detached)) => {
                        st.attached.remove(&item);
                        "acts"
                    }
                    None => {
                        st.entity_states.insert(entity.clone(), to.clone());
                        "acts"
                    }
                };
                out.push(SimEvent::Applied { owner: owner.to_string(), effect: Box::new(e.clone()) });
            }
            Effect::ItemOwner { item, to } => {
                if let Some(it) = st.items.get_mut(*item) {
                    it.owner = *to;
                }
                out.push(SimEvent::Applied { owner: "space".to_string(), effect: Box::new(e.clone()) });
            }
            Effect::Trace { place, kind, key, channel, by, life } => {
                st.acts.leave_trace(*place, *kind, key.clone(), *channel, *by, at, we_acts::FamilyId::core(), Some(*life), we_contracts::simple::SimpleValue::NULL);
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
                // Of a process of the acts store this is the report: the store has done it already.
                if st.acts.processes.contains_key(&op.id()) || st.marks.process(op, at) {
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
    use we_contracts::effect::{ProcessOp, ThingSpec};
    use we_contracts::keys::{ClassId, SpecKey};
    use we_contracts::scales::{ItemKind, ItemSize, PlaceSlot};
    use we_core::id::{CellId, ProcessId, SiteId, WorldSeed};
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
        let at = ItemAt::Place { slot: PlaceSlot::Place, holder: PLACE, pos: None };
        let loaf = st.items.create(&mut st.ids, ItemKind::Food, SpecKey::new("bread").expect("key"), 0.5, ItemSize::Small, at, None);
        (st, who, loaf)
    }

    fn open(item: ItemId, from: Option<&str>, to: &str) -> Effect {
        Effect::EntityState { entity: EntityId::Item(item), from: from.map(key), to: key(to) }
    }

    /// Only what is taken in sets the clock of the last meal and drink: what an act spends, or a row of nothing,
    /// leaves the person as hungry and thirsty as he was. A full stomach still had its meal.
    #[test]
    fn a_need_that_is_spent_is_no_meal_and_no_drink() {
        let or = WorldOracles::bare();
        let (mut st, who, _) = world(&or);
        let at = st.now;
        let (now, then) = (at.minute().0, at.minute().0 - 480);
        for (delta, taken) in [(0, false), (-300, false), (300, true)] {
            for need in [NeedKey::Hunger, NeedKey::Thirst] {
                let ext = &mut st.people.get_mut(who).expect("person").ext;
                (ext.last_meal, ext.last_drink) = (then, then);
                apply_effects(&mut st, &or, &[Effect::Need { who, need, delta }], None, at).expect("applied");
                let ext = &st.people.get(who).expect("person").ext;
                let want = match need {
                    NeedKey::Hunger if taken => (now, then),
                    NeedKey::Thirst if taken => (then, now),
                    _ => (then, then),
                };
                assert_eq!((ext.last_meal, ext.last_drink), want, "{need:?} {delta}");
            }
        }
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

    /// Stops a going long act the way the world does: the acts store stops it, and its contract is
    /// resolved against the world of now and applied. Returns the effects left out.
    fn stop(st: &mut WorldState, or: &WorldOracles, id: ProcessId) -> Vec<Effect> {
        let at = st.now;
        let rep = st.acts.interrupt(id, at, None).expect("going");
        let (kept, left_out) = settle_late(st, &rep.contract);
        apply_effects(st, or, &kept, None, at).expect("applicable");
        left_out
    }

    fn marked(st: &WorldState, who: PersonId) -> bool {
        st.people.get(who).is_some_and(|p| p.mind.marks.contains(&SkillId::CRAFT))
    }

    #[test]
    fn a_going_long_act_is_not_stopped_by_an_effect() {
        let or = WorldOracles::bare();
        let (mut st, who, loaf) = world(&or);
        let at = st.now;
        apply_effects(&mut st, &or, &[open(loaf, None, "cut")], None, at).expect("cut");
        let id = cooking(&mut st, who, loaf);
        let why = we_contracts::actions::CodeKey::new("t.stop").expect("key");
        let op = Effect::Process { op: ProcessOp::Interrupt { id, why } };
        assert!(apply_effects(&mut st, &or, std::slice::from_ref(&op), None, at).is_err());
        assert_eq!(st.acts.processes.get(&id).map(|p| p.state), Some(we_acts::ProcState::Going));
        assert_eq!((state_of(&st, loaf), marked(&st, who)), (Some("cut"), false), "a refused batch writes nothing");
        // Once the acts store has stopped it, the op is its report and changes nothing by itself.
        st.acts.interrupt(id, at, None).expect("going");
        let ev = apply_effects(&mut st, &or, std::slice::from_ref(&op), None, at).expect("report");
        assert_eq!(ev, vec![SimEvent::Applied { owner: "acts".to_string(), effect: Box::new(op) }]);
        assert_eq!((state_of(&st, loaf), marked(&st, who)), (Some("cut"), false));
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
        assert_eq!(stop(&mut st, &or, id), vec![]);
        assert_eq!(state_of(&st, loaf), Some("half"));
        assert_eq!(st.items.get(loaf).map(|i| i.state), Some(ItemState::Wet), "an open state does not dry the thing");
        assert!(marked(&st, who));
    }

    /// A state effect does not say how much water there is: an old amount does not come back with `Wet`, and
    /// more water on a wet thing makes it unknown. Effects of another kind leave the amount as it is.
    #[test]
    fn a_state_effect_ends_the_known_amount_of_water() {
        let or = WorldOracles::bare();
        let (mut st, _, loaf) = world(&or);
        let at = st.now;
        let record = |to| Effect::ItemState { item: loaf, from: None, to };
        let water = |st: &WorldState| st.items.get(loaf).map(|i| (i.state, i.soak));
        let wet_with = |st: &mut WorldState, kg: f64| {
            let it = st.items.get_mut(loaf).expect("loaf");
            (it.state, it.soak) = (ItemState::Wet, Some(kg));
        };
        wet_with(&mut st, 0.3);
        apply_effects(&mut st, &or, &[Effect::ItemHidden { item: loaf, hidden: true }, open(loaf, None, "cut")], None, at).expect("hidden, cut");
        assert_eq!(water(&st), Some((ItemState::Wet, Some(0.3))));
        apply_effects(&mut st, &or, &[record(ItemState::Whole)], None, at).expect("dry");
        assert_eq!(water(&st), Some((ItemState::Whole, None)));
        apply_effects(&mut st, &or, &[record(ItemState::Wet)], None, at).expect("wet");
        assert_eq!(water(&st), Some((ItemState::Wet, None)));
        wet_with(&mut st, 0.3);
        apply_effects(&mut st, &or, &[record(ItemState::Wet)], None, at).expect("wet again");
        assert_eq!(water(&st), Some((ItemState::Wet, None)));
    }

    #[test]
    fn a_long_act_stopped_after_its_thing_is_gone_loses_only_that_change() {
        let or = WorldOracles::bare();
        let (mut st, who, loaf) = world(&or);
        let id = cooking(&mut st, who, loaf);
        st.remove_item(loaf);
        assert_eq!(stop(&mut st, &or, id), vec![open(loaf, Some("cut"), "half")], "the lost change is reported");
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

    #[test]
    fn a_thing_used_up_by_one_late_act_makes_no_second_product() {
        let or = WorldOracles::bare();
        let (mut st, who, loaf) = world(&or);
        let at = st.now;
        let by = ActorId::Person(who);
        let thing = |spec: &str, from: Vec<ItemId>| Effect::ItemMade { spec: ThingSpec { spec: SpecKey::new(spec).expect("key"), kind: ItemKind::Misc, mass_kg: 0.5, from, state: ItemState::Whole }, by, at: PLACE };
        apply_effects(&mut st, &or, &[thing("rag", vec![])], None, at).expect("rag");
        let rag = st.items.at_place(PLACE).iter().map(|i| i.id).find(|i| *i != loaf).expect("rag");
        let kg = |st: &WorldState| st.items.at_place(PLACE).iter().map(|i| i.mass_kg).sum::<f64>();
        assert_eq!(kg(&st), 1.0);
        // Two acts planned a product of the same loaf; both contracts were lowered while it was there.
        let (first, second) = (thing("rag", vec![loaf]), thing("rag", vec![loaf, rag]));
        let (kept, left_out) = settle_late(&st, std::slice::from_ref(&first));
        assert_eq!((&kept, left_out), (&vec![first.clone()], vec![]));
        apply_effects(&mut st, &or, &kept, None, at).expect("first");
        // The second still changes the rag it did not use up; only the product is left out.
        let coat = open(rag, None, "coated");
        let (kept, left_out) = settle_late(&st, &[second.clone(), coat.clone()]);
        assert_eq!((&kept, left_out), (&vec![coat], vec![second]));
        apply_effects(&mut st, &or, &kept, None, at).expect("second");
        assert_eq!(kg(&st), 1.0, "nothing is made of nothing");
        // The same inside one batch: the rag is still in the store, only the first product uses it up.
        let one = thing("rag", vec![rag]);
        assert_eq!(settle_late(&st, &[one.clone(), one.clone()]), (vec![one.clone()], vec![one]));
    }

    /// A late taking needs the thing at hand: what is left out takes everything else that was to happen to
    /// the thing with it, and the rest of the act stays.
    #[test]
    fn a_late_act_takes_nothing_from_another_place() {
        let or = WorldOracles::bare();
        let (mut st, who, cloak) = world(&or);
        let site = SiteId { cell: CellId(7), nth: 0 };
        let mut init = PersonInit::new("p1".to_string(), site);
        init.age = Some(30.0);
        let other = ActorId::Person(st.add_person(&or, init).expect("person").0);
        let me = ActorId::Person(who);
        let away = PlaceId(78);
        let put = |st: &mut WorldState, a: ActorId, place: PlaceId| {
            st.whereabouts.remove(a);
            st.whereabouts.place(a, place, None, None).expect("place");
        };
        let hand = |holder| ItemAt::Person { slot: PersonSlot::Hand, holder };
        let lying = |holder| ItemAt::Place { slot: PlaceSlot::Place, holder, pos: None };
        let take = Effect::ItemMoved { item: cloak, to: hand(me) };
        let owned = Effect::ItemOwner { item: cloak, to: Some(me) };
        let mark = Effect::Skill { who, skill: SkillId::CRAFT, mark: true };
        let late = [take.clone(), open(cloak, None, "worn"), mark.clone(), owned.clone()];
        put(&mut st, me, PLACE);
        for (other_at, at, taken) in [
            (PLACE, hand(other), true),
            (away, hand(other), false),
            (away, lying(PLACE), true),
            (PLACE, lying(away), false),
            // He has it already, wherever the others are.
            (away, hand(me), true),
        ] {
            put(&mut st, other, other_at);
            st.items.get_mut(cloak).expect("cloak").at = at.clone();
            let (kept, left_out) = settle_late(&st, &late);
            if taken {
                assert_eq!((kept, left_out), (late.to_vec(), vec![]), "{at:?}");
            } else {
                assert_eq!((kept, left_out), (vec![mark.clone()], vec![take.clone(), open(cloak, None, "worn"), owned.clone()]), "{at:?}");
            }
        }
        // Where the batch itself takes him counts; whoever is nowhere has nothing at hand.
        st.items.get_mut(cloak).expect("cloak").at = lying(away);
        let go = Effect::Move { who: me, to: we_contracts::effect::Location { place: away, pos: None } };
        assert_eq!(settle_late(&st, &[go.clone(), take.clone()]), (vec![go, take.clone()], vec![]));
        st.items.get_mut(cloak).expect("cloak").at = hand(other);
        st.whereabouts.remove(me);
        st.whereabouts.remove(other);
        assert_eq!(settle_late(&st, std::slice::from_ref(&take)), (vec![], vec![take]));
    }

    #[test]
    fn an_attached_thing_stays_attached_until_it_is_detached() {
        let or = WorldOracles::bare();
        let (mut st, _, rope) = world(&or);
        let at = st.now;
        let record = |to| Effect::ItemState { item: rope, from: None, to };
        apply_effects(&mut st, &or, &[open(rope, None, "attached")], None, at).expect("attach");
        assert!(st.attached.contains(&rope));
        // Its condition changes on its own, through the open keys and through the record.
        apply_effects(&mut st, &or, &[open(rope, None, "cut"), record(ItemState::Wet), record(ItemState::Whole), open(rope, None, "moved")], None, at).expect("cut, wet, dry, pulled");
        assert!(st.attached.contains(&rope));
        // A plan names the join as the state its earlier step left.
        assert!(apply_effects(&mut st, &or, &[open(rope, Some("detached"), "cut")], None, at).is_err());
        apply_effects(&mut st, &or, &[open(rope, Some("moved"), "detached"), open(rope, Some("detached"), "cut")], None, at).expect("detach");
        assert!(!st.attached.contains(&rope));
        assert_eq!(state_of(&st, rope), Some("cut"));
        // What is attached to mend a broken thing is part of the mended thing.
        apply_effects(&mut st, &or, &[record(ItemState::Broken), open(rope, None, "attached"), record(ItemState::Whole)], None, at).expect("mend");
        assert!(!st.attached.contains(&rope));
    }

    #[test]
    fn worn_is_the_slot_of_the_item() {
        let or = WorldOracles::bare();
        let (mut st, who, cloak) = world(&or);
        let at = st.now;
        let me = ActorId::Person(who);
        let on = |slot| ItemAt::Person { slot, holder: me };
        let at_of = |st: &WorldState| st.items.get(cloak).map(|i| i.at.clone());
        let (wear, undress) = (open(cloak, None, "worn"), open(cloak, None, "off"));
        // Nobody has it: it cannot be put on, and a late act leaves that out.
        assert!(apply_effects(&mut st, &or, std::slice::from_ref(&wear), None, at).is_err());
        assert_eq!(settle_late(&st, std::slice::from_ref(&wear)), (vec![], vec![wear.clone()]));
        // Taken in hand and put on in one batch, then wetted and dried: still worn.
        let take = Effect::ItemMoved { item: cloak, to: on(PersonSlot::Hand) };
        apply_effects(&mut st, &or, &[take, wear.clone(), open(cloak, Some("worn"), "coated")], None, at).expect("wear");
        assert_eq!((at_of(&st), state_of(&st, cloak)), (Some(on(PersonSlot::Worn)), Some("coated")));
        for to in [ItemState::Wet, ItemState::Whole] {
            apply_effects(&mut st, &or, &[Effect::ItemState { item: cloak, from: None, to }], None, at).expect("wet, dry");
        }
        assert_eq!((at_of(&st), state_of(&st, cloak)), (Some(on(PersonSlot::Worn)), None));
        apply_effects(&mut st, &or, std::slice::from_ref(&undress), None, at).expect("undress");
        assert_eq!((at_of(&st), state_of(&st, cloak)), (Some(on(PersonSlot::Hand)), None));
        // Put on again and laid down: nothing says it is worn any more.
        let floor = ItemAt::Place { slot: PlaceSlot::Place, holder: PLACE, pos: None };
        apply_effects(&mut st, &or, &[wear, Effect::ItemMoved { item: cloak, to: floor.clone() }], None, at).expect("wear, drop");
        assert!(apply_effects(&mut st, &or, &[open(cloak, Some("worn"), "cut")], None, at).is_err());
        assert_eq!((at_of(&st), state_of(&st, cloak)), (Some(floor), None));
    }
}

#[cfg(test)]
mod on_screen_tests {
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

#[cfg(test)]
mod aid_tests {
    use super::*;
    use crate::state::{PersonInit, SiteState};
    use we_contracts::effect::WoundSpec;
    use we_contracts::keys::WoundId;
    use we_contracts::scales::{AidKind, WoundKind};
    use we_core::id::{CellId, SiteId, WorldSeed};
    use we_core::scale::{BodyPart, Degree};

    /// A world of one person with one bleeding cut of severity 3 on `part`: the state, the patient, the wound.
    fn wounded(or: &WorldOracles, part: BodyPart) -> (WorldState, PersonId, WoundId) {
        let now = Instant::at_minute(10_000);
        let site = SiteId { cell: CellId(9), nth: 1 };
        let mut st = WorldState::new(WorldSeed(21), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now));
        let mut init = PersonInit::new("patient".to_string(), site);
        init.age = Some(30.0);
        let pid = st.add_person(or, init).expect("person").0;
        let cut = WoundSpec { id: None, part: Some(part), kind: WoundKind::Cut, severity: 3, bleed_ml_min: 60.0, dirty_water: false };
        apply_effects(&mut st, or, &[Effect::Wound { who: ActorId::Person(pid), wound: cut }], None, now).expect("wound");
        let wounds = &st.people.get(pid).and_then(|p| p.body.as_ref()).expect("body").wounds;
        assert_eq!(wounds.len(), 1);
        let id = wounds[0].id;
        (st, pid, id)
    }

    fn bleed(st: &WorldState, pid: PersonId) -> f64 {
        st.people.get(pid).and_then(|p| p.body.as_ref()).expect("body").wounds[0].bleed_ml_min
    }

    /// REQ-BODY-10: the factor is the one of the rolled degree, not of a plain success or failure.
    #[test]
    fn a_bandage_leaves_the_share_of_its_degree() {
        let or = WorldOracles::bare();
        for (degree, share) in [(Degree::Great, 0.2), (Degree::Failure, 0.7)] {
            let (mut st, pid, wound) = wounded(&or, BodyPart::LeftArm);
            let before = bleed(&st, pid);
            assert!(before > 0.0);
            let aid = Effect::Aid { who: ActorId::Person(pid), wound, kind: AidKind::Bandage, degree };
            let at = st.now;
            let ev = apply_effects(&mut st, &or, std::slice::from_ref(&aid), None, at).expect("aid");
            assert_eq!(ev, vec![SimEvent::Applied { owner: "body".to_string(), effect: Box::new(aid) }]);
            assert!((bleed(&st, pid) - share * before).abs() < 1e-9, "{degree:?}: {before} -> {}", bleed(&st, pid));
        }
    }

    /// REQ-BODY-10: a fight strikes and bandages in one batch, and names the new wound by its own id. The
    /// body keeps the wound under that id, so the bandage reaches it and not an older wound.
    #[test]
    fn a_bandage_reaches_a_wound_of_the_same_batch() {
        let or = WorldOracles::bare();
        let (mut st, pid, old) = wounded(&or, BodyPart::LeftArm);
        let old_bleed = bleed(&st, pid);
        let who = ActorId::Person(pid);
        let new = WoundId(0x1234_5678_9abc);
        let cut = WoundSpec { id: Some(new), part: Some(BodyPart::RightLeg), kind: WoundKind::Cut, severity: 3, bleed_ml_min: 90.0, dirty_water: false };
        let aid = Effect::Aid { who, wound: new, kind: AidKind::Bandage, degree: Degree::Success };
        let at = st.now;
        let ev = apply_effects(&mut st, &or, &[Effect::Wound { who, wound: cut }, aid.clone()], None, at).expect("batch");
        assert_eq!(ev, vec![SimEvent::Applied { owner: "body".to_string(), effect: Box::new(aid) }]);
        let wounds = &st.people.get(pid).and_then(|p| p.body.as_ref()).expect("body").wounds;
        let rates: Vec<(WoundId, f64)> = wounds.iter().map(|w| (w.id, w.bleed_ml_min)).collect();
        let factor = we_body::bleeding::bandage_bleed_factor(3, Degree::Success);
        assert!(factor < 1.0);
        assert_eq!(rates, vec![(old, old_bleed), (new, 90.0 * factor)]);
    }

    /// A wound with an id keeps it, whatever its kind; one without gets an id no wound of the body has, also
    /// after an older wound left the list.
    #[test]
    fn a_new_wound_never_replaces_another() {
        let or = WorldOracles::bare();
        let (mut st, pid, first) = wounded(&or, BodyPart::LeftArm);
        let at = st.now;
        let deal = |st: &mut WorldState, id: Option<WoundId>, kind: WoundKind| {
            let wound = WoundSpec { id, part: Some(BodyPart::RightLeg), kind, severity: 2, bleed_ml_min: 0.0, dirty_water: false };
            apply_effects(st, &or, &[Effect::Wound { who: ActorId::Person(pid), wound }], None, at).expect("wound");
        };
        deal(&mut st, None, WoundKind::Cut);
        st.people.get_mut(pid).and_then(|p| p.body.as_mut()).expect("body").wounds.retain(|w| w.id != first);
        deal(&mut st, None, WoundKind::Cut);
        deal(&mut st, None, WoundKind::Burn);
        deal(&mut st, Some(WoundId(900)), WoundKind::Burn);
        deal(&mut st, Some(WoundId(901)), WoundKind::Cut);
        let ids: Vec<WoundId> = st.people.get(pid).and_then(|p| p.body.as_ref()).expect("body").wounds.iter().map(|w| w.id).collect();
        assert_eq!(ids.len(), 5, "{ids:?}");
        assert_eq!(ids[3..], [WoundId(900), WoundId(901)]);
        assert_eq!(ids.iter().collect::<std::collections::BTreeSet<_>>().len(), 5, "{ids:?}");
    }

    /// An aid the body refuses changes nothing, is not reported as applied and is a gap.
    #[test]
    fn an_aid_the_body_refuses_is_not_applied() {
        let or = WorldOracles::bare();
        let (mut st, pid, chest) = wounded(&or, BodyPart::Chest);
        let before = st.people.get(pid).and_then(|p| p.body.clone()).expect("body");
        let at = st.now;
        let who = ActorId::Person(pid);
        for (wound, kind) in [(chest, AidKind::Tourniquet), (WoundId(chest.0 + 1), AidKind::Bandage)] {
            let aid = Effect::Aid { who, wound, kind, degree: Degree::Success };
            let ev = apply_effects(&mut st, &or, std::slice::from_ref(&aid), None, at).expect("batch");
            let gap = SimEvent::Gap { code: format!("sim.effects.aid:{pid:?}:{wound:?}:{}", kind.key()) };
            assert_eq!(ev, vec![SimEvent::Routed { owner: "body".to_string(), effect: Box::new(aid) }, gap]);
        }
        let after = st.people.get(pid).and_then(|p| p.body.as_ref()).expect("body");
        assert_eq!(serde_json::to_string(after).expect("json"), serde_json::to_string(&before).expect("json"));
    }
}
