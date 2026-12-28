//! `apply_effects`: the single-writer router (ARCHITECTURE.md 8.3). Each effect goes to the
//! store that owns it; every mutation ends in events. Mind-owned effects (money, goods, mood,
//! skill marks, ties, obligations) are applied atomically by we-mind; money and goods are
//! double-entry there.
use crate::error::{SimError, SimResult};
use crate::events::SimEvent;
use crate::law::{in_custody, note_wound, record_offence, surrender, Captor, RawCase};
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::EntityId;
use we_contracts::effect::{
    Effect, FactRef, FoodAt, OffenceKind, Party, StoreOwner, Taken, ThingSpec,
};
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::StateKey;
use we_contracts::lump::{Bed, Lump, Sink, Stay, Stuff};
use we_contracts::scales::{HearLevel, ItemState, NeedKey, PersonSlot, Posture, Understand};
use we_contracts::validate::Record;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::time::Instant;
use we_mind::person::ties::Tie;
use we_mind::{Econ, EffectSource, MindState, MindStores};
use we_perception::knowledge::{HeardUtterance, PersonRef, TellerRef, Value};
use we_space::items::ItemRegistry;

/// Mass left above which a partly consumed item still stands in the registry (kg). [unverified]
const CONSUME_EPS_KG: f64 = 1e-6;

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
            Effect::Food { from, to, .. } => {
                for x in [from, to] {
                    if let FoodAt::Of(p) = x {
                        party(p, &mut s);
                    }
                }
            }
            Effect::Cook { by, .. } => party(by, &mut s),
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
/// place (the `Worn` slot of who wears it), `attached` and `detached` are `WorldState::attached`, `locked` and `unlocked` are
/// `WorldState::locked`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Join {
    Worn,
    Off,
    Attached,
    Detached,
    Locked,
    Unlocked,
}

fn join_of(entity: &EntityId, key: &StateKey) -> Option<(ItemId, Join)> {
    let EntityId::Item(item) = entity else {
        return None;
    };
    let join = match key.as_str() {
        "worn" => Join::Worn,
        "off" => Join::Off,
        "attached" => Join::Attached,
        "detached" => Join::Detached,
        "locked" => Join::Locked,
        "unlocked" => Join::Unlocked,
        _ => return None,
    };
    Some((*item, join))
}

/// Where a thing at `at` is once it is put on or taken off: put on by the one who has it, taken off
/// into the hand of the one who wore it. None: it stays where it is.
fn joined_at(at: &ItemAt, join: Join) -> Option<ItemAt> {
    match (join, at) {
        (Join::Worn, ItemAt::Person { holder, .. }) => Some(ItemAt::Person {
            slot: PersonSlot::Worn,
            holder: *holder,
        }),
        (
            Join::Off,
            ItemAt::Person {
                slot: PersonSlot::Worn,
                holder,
            },
        ) => Some(ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: *holder,
        }),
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
/// the new amount writes it afterwards. What is lit burns from `at`, what goes out keeps how long it has burnt.
pub(crate) fn set_state(it: &mut Item, to: ItemState, at: Instant) {
    if to == ItemState::Lit {
        // Lighting what burns does not start its burning anew.
        if it.state != ItemState::Lit || it.lit_since.is_none() {
            it.lit_since = Some(at);
        }
    } else {
        it.burnt_s = it.burnt_s_at(at);
        it.lit_since = None;
        // A lamp that has burnt empty is taken as filled for its next use (gap at the burn-out).
        if crate::lights::light_row(it.spec.as_str(), it.mass_kg)
            .is_some_and(|r| r.spent == ItemState::Whole && it.burnt_s >= r.burn_s)
        {
            it.burnt_s = 0.0;
        }
    }
    it.state = to;
    it.soak = None;
}

/// \[NEW\] A torch or a candle that has burnt down: nothing is left of it that could be lit again.
fn burnt_out(it: &Item) -> bool {
    crate::lights::light_row(it.spec.as_str(), it.mass_kg)
        .is_some_and(|r| r.spent == ItemState::Broken && it.burnt_s >= r.burn_s)
}

/// The things of the world and the open states as the earlier effects of a batch leave them.
struct Things<'a> {
    st: &'a WorldState,
    /// Changed things; None: used up.
    items: BTreeMap<ItemId, Option<Item>>,
    /// Changed open states; None: cleared.
    open: BTreeMap<EntityId, Option<StateKey>>,
    attached: BTreeMap<ItemId, bool>,
    locked: BTreeMap<ItemId, bool>,
}

impl<'a> Things<'a> {
    fn new(st: &'a WorldState) -> Things<'a> {
        Things {
            st,
            items: BTreeMap::new(),
            open: BTreeMap::new(),
            attached: BTreeMap::new(),
            locked: BTreeMap::new(),
        }
    }

    fn item(&self, id: ItemId) -> Option<&Item> {
        match self.items.get(&id) {
            Some(it) => it.as_ref(),
            None => self.st.items.get(id),
        }
    }

    /// Where a thing is in the end: the person or the place that has it, through the containers around it. None for an
    /// unknown thing or container.
    fn root(&self, id: ItemId) -> Option<ItemAt> {
        let mut at = self.item(id)?.at.clone();
        // No chain is longer than there are things; a ring has no end.
        for _ in 0..=self.st.items.len() {
            let Some(container) = at.container() else {
                return Some(at);
            };
            at = self.item(container)?.at.clone();
        }
        None
    }

    /// Whether a thing goes into a container as the batch leaves both (`ItemRegistry::fits` over the changed things).
    fn fits(&self, id: ItemId, container: ItemId) -> bool {
        let (Some(it), Some(c)) = (self.item(id), self.item(container)) else {
            return false;
        };
        if id == container
            || !ItemRegistry::is_container(c)
            || c.state == ItemState::Broken
            || it.size > c.size
            || self.root(container).is_none()
        {
            return false;
        }
        let mut around = c.at.container();
        while let Some(x) = around {
            if x == id {
                return false;
            }
            around = self.item(x).and_then(|x| x.at.container());
        }
        true
    }

    /// The things directly in a container.
    fn inside(&self, container: ItemId) -> Vec<ItemId> {
        let ids: BTreeSet<ItemId> = self
            .st
            .items
            .inside(container)
            .iter()
            .map(|i| i.id)
            .chain(self.items.keys().copied())
            .collect();
        ids.into_iter()
            .filter(|i| {
                self.item(*i)
                    .is_some_and(|it| it.at.container() == Some(container))
            })
            .collect()
    }

    fn open(&self, entity: &EntityId) -> Option<&StateKey> {
        match self.open.get(entity) {
            Some(key) => key.as_ref(),
            None => self.st.entity_states.get(entity),
        }
    }

    /// Whether the entity is in the state `key`: its open state, or how the thing is joined.
    fn is_in(&self, entity: &EntityId, key: &StateKey) -> bool {
        let Some((item, join)) = join_of(entity, key) else {
            return self.open(entity) == Some(key);
        };
        let worn = self.item(item).is_some_and(|it| {
            matches!(
                it.at,
                ItemAt::Person {
                    slot: PersonSlot::Worn,
                    ..
                }
            )
        });
        let attached = self
            .attached
            .get(&item)
            .copied()
            .unwrap_or_else(|| self.st.attached.contains(&item));
        let locked = self
            .locked
            .get(&item)
            .copied()
            .unwrap_or_else(|| self.st.locked.contains(&item));
        match join {
            Join::Worn => worn,
            Join::Off => !worn,
            Join::Attached => attached,
            Join::Detached => !attached,
            Join::Locked => locked,
            Join::Unlocked => !locked,
        }
    }

    /// Whether the thing can come to be joined so: only what someone has on him can be put on.
    fn can_join(&self, item: ItemId, join: Join) -> bool {
        join != Join::Worn
            || self
                .item(item)
                .is_some_and(|it| it.at.holder_actor().is_some())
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
                if *to == ItemState::Broken {
                    self.locked.insert(*item, false);
                }
                // A copy for the checks: nobody reads how long it has burnt after this moment.
                let now = self.st.now;
                self.change(*item, |it| set_state(it, *to, now));
                self.open.insert(EntityId::Item(*item), None);
            }
            Effect::ItemMoved { item, to } => self.change(*item, |it| it.at = to.clone()),
            Effect::EntityState { entity, to, .. } => match join_of(entity, to) {
                Some((item, join @ (Join::Worn | Join::Off))) => self.change(item, |it| {
                    if let Some(at) = joined_at(&it.at, join) {
                        it.at = at;
                    }
                }),
                Some((item, join @ (Join::Locked | Join::Unlocked))) => {
                    self.locked.insert(item, join == Join::Locked);
                }
                Some((item, join)) => {
                    self.attached.insert(item, join == Join::Attached);
                }
                None => {
                    self.open.insert(entity.clone(), Some(to.clone()));
                }
            },
            Effect::ItemMade { spec, .. } => {
                for used in &spec.from {
                    // What lay in a container that is used up is left where the container was.
                    if let Some(at) = self.item(*used).map(|it| it.at.clone()) {
                        for held in self.inside(*used) {
                            self.change(held, |it| it.at = at.clone());
                        }
                    }
                    self.items.insert(*used, None);
                }
            }
            Effect::ConsumeItem { item, kg } => match kg {
                Some(kg) if !used_up(self.item(*item), *kg) => {
                    self.change(*item, |it| {
                        take_off(it, kg.max(0.0));
                    });
                }
                _ => {
                    // What lay in it is left where it was.
                    if let Some(at) = self.item(*item).map(|it| it.at.clone()) {
                        for held in self.inside(*item) {
                            self.change(held, |it| it.at = at.clone());
                        }
                    }
                    self.items.insert(*item, None);
                }
            },
            _ => {}
        }
    }
}

/// The things an effect changes or uses up.
fn things_of(e: &Effect) -> &[ItemId] {
    match e {
        Effect::EntityState {
            entity: EntityId::Item(item),
            ..
        }
        | Effect::ItemState { item, .. }
        | Effect::ItemMoved { item, .. }
        | Effect::ItemHidden { item, .. }
        | Effect::ItemOwner { item, .. }
        | Effect::ConsumeItem { item, .. }
        | Effect::Text { item, .. } => std::slice::from_ref(item),
        Effect::ItemMade { spec, .. } => &spec.from,
        _ => &[],
    }
}

/// Whether what a person is to be told is a value of the ledger, and whether he can learn it.
fn check_told(st: &WorldState, who: ActorId, fact: &FactRef, at: Instant) -> SimResult<()> {
    let value = Value::from_json(fact.value.get()).map_err(|x| SimError::Effects(x.to_string()))?;
    value
        .validate()
        .map_err(|x| SimError::Effects(x.to_string()))?;
    st.knowledge
        .check_alive(who, at)
        .map_err(|x| SimError::Effects(x.to_string()))
}

fn precheck(st: &WorldState, effects: &[Effect], at: Instant) -> SimResult<()> {
    let fail = |m: String| Err(SimError::Effects(m));
    let mut things = Things::new(st);
    let mut places: BTreeMap<PlaceId, StateKey> = BTreeMap::new();
    let mut whereis: BTreeMap<ActorId, SimWhere> = BTreeMap::new();
    let where_now = |w: &BTreeMap<ActorId, SimWhere>, a: ActorId| -> SimWhere {
        match w.get(&a) {
            Some(s) => *s,
            None => st.whereabouts.where_is(a).map(|x| {
                if x.transit.is_some() {
                    None
                } else {
                    Some(x.place)
                }
            }),
        }
    };
    for e in effects {
        match e {
            Effect::ConsumeItem { item, .. } if things.item(*item).is_none() => {
                return fail(format!("no item {item:?}"))
            }
            Effect::Dose {
                who: ActorId::Person(p),
                ..
            }
            | Effect::Antidote {
                who: ActorId::Person(p),
                ..
            } if !st.people.contains(*p) => {
                return Err(SimError::UnknownPerson(format!("{p:?}")));
            }
            Effect::ItemState { item, from, to } => match things.item(*item) {
                None => return fail(format!("no item {item:?}")),
                Some(it) if from.is_some_and(|f| f != it.state) => {
                    return fail(format!("item {item:?} is not in the expected state"))
                }
                Some(it) if *to == ItemState::Lit && burnt_out(it) => {
                    return fail(format!("{item:?} has burnt out"))
                }
                Some(_) => {}
            },
            Effect::ItemMoved { item, .. }
            | Effect::ItemHidden { item, .. }
            | Effect::ItemOwner { item, .. }
                if things.item(*item).is_none() =>
            {
                return fail(format!("no item {item:?}"))
            }
            Effect::ItemMoved {
                item,
                to: ItemAt::In { container },
            } if !things.fits(*item, *container) => {
                return fail(format!("item {item:?} does not go into {container:?}"))
            }
            Effect::ItemMoved {
                to:
                    ItemAt::Person {
                        holder: ActorId::Person(p),
                        ..
                    },
                ..
            } if !st.people.contains(*p) => return Err(SimError::UnknownPerson(format!("{p:?}"))),
            Effect::EntityState { entity, from, to } => {
                match entity {
                    EntityId::Item(item) if things.item(*item).is_none() => {
                        return fail(format!("no item {item:?}"))
                    }
                    EntityId::Actor(ActorId::Person(p)) | EntityId::Part(ActorId::Person(p), _)
                        if !st.people.contains(*p) =>
                    {
                        return Err(SimError::UnknownPerson(format!("{p:?}")))
                    }
                    _ => {}
                }
                if from.as_ref().is_some_and(|f| !things.is_in(entity, f)) {
                    return fail(format!("{entity:?} is not in the expected state"));
                }
                if join_of(entity, to).is_some_and(|(item, join)| !things.can_join(item, join)) {
                    return fail(format!("{entity:?} is on nobody and cannot be {to}"));
                }
            }
            Effect::Text { item, .. } if things.item(*item).is_none() => {
                return fail(format!("no text item {item:?}"))
            }
            Effect::PlaceState { place, from, to } => {
                let cur = places.get(place).or_else(|| st.place_states.get(place));
                if from.is_some() && cur != from.as_ref() {
                    return fail(format!("place {place:?} is not in the expected state"));
                }
                places.insert(*place, to.clone());
            }
            Effect::Process { op }
                if !matches!(op, we_contracts::effect::ProcessOp::Start { .. })
                    && !st.acts.processes.contains_key(&op.id())
                    && !st.marks.processes.contains_key(&op.id()) =>
            {
                return fail(format!("no process {:?}", op.id()))
            }
            Effect::Process {
                op: we_contracts::effect::ProcessOp::Interrupt { id, .. },
            } if st
                .acts
                .processes
                .get(id)
                .is_some_and(|p| p.state == we_acts::ProcState::Going) =>
            {
                return fail(format!(
                    "the long act {id:?} is still going: the acts store stops it, not an effect"
                ))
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
                Some(Some(p)) if p == transit.to => {
                    return fail(format!("{who:?} cannot start this transit"))
                }
                Some(Some(_)) => {
                    if !(transit.arrive >= transit.depart) {
                        return fail(format!("{who:?}: transit arrives before it departs"));
                    }
                    whereis.insert(*who, Some(None));
                }
            },
            Effect::Need { who, .. } | Effect::Cook { who, .. } if !st.people.contains(*who) => {
                return Err(SimError::UnknownPerson(format!("{who:?}")))
            }
            Effect::Learn { who, fact, source } => {
                use we_contracts::scales::MemorySource as M;
                let needs_teller =
                    matches!(source.kind, M::Heard | M::Lie) && source.from.is_none();
                if needs_teller || source.kind == M::Inferred {
                    return fail(format!(
                        "learn {:?}: this source needs a teller or bases",
                        fact.fact
                    ));
                }
                check_told(st, ActorId::Person(*who), fact, at)?;
            }
            Effect::Lie {
                listener, claim, ..
            } => {
                if let Some(p) = listener.person().filter(|p| !st.people.contains(*p)) {
                    return Err(SimError::UnknownPerson(format!("{p:?}")));
                }
                check_told(st, *listener, claim, at)?;
            }
            _ => {}
        }
        things.note(e);
    }
    // Food is checked over the whole batch at once: one effect of it may eat what an earlier one brought.
    crate::larder::check_food(st, effects).map_err(|x| SimError::Effects(format!("food: {x:?}")))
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
/// more or of which nothing is left (it would be made of nothing), the putting on of a thing nobody has on him any more,
/// the putting into a container that does not take it any more, the lighting of a torch that has burnt down, and food that
/// is not where it was. How much a product weighs is decided where it is made (`make_item`).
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
    let place_of = |went: &BTreeMap<ActorId, Option<PlaceId>>, a: ActorId| {
        went.get(&a)
            .copied()
            .unwrap_or_else(|| st.whereabouts.place_of(a))
    };
    let mut not_taken: BTreeSet<ItemId> = BTreeSet::new();
    let (mut kept, mut left_out) = (Vec::new(), Vec::new());
    // The moves of food kept so far: each is checked together with those before it.
    let mut food: Vec<Effect> = Vec::new();
    for e in effects {
        let there = things_of(e)
            .iter()
            .all(|item| things.item(*item).is_some() && !not_taken.contains(item));
        let possible = there
            && match e {
                Effect::EntityState {
                    entity:
                        EntityId::Actor(ActorId::Person(p)) | EntityId::Part(ActorId::Person(p), _),
                    ..
                } => st.people.contains(*p),
                Effect::EntityState { entity, to, .. } => {
                    join_of(entity, to).is_none_or(|(item, join)| things.can_join(item, join))
                }
                Effect::ItemMoved {
                    item,
                    to:
                        ItemAt::Person {
                            slot: PersonSlot::Hand,
                            holder,
                        },
                } => {
                    let here = place_of(&went, *holder);
                    let at_hand = things.root(*item).is_some_and(|at| match at {
                        ItemAt::Person { holder: has, .. } => {
                            has == *holder || (here.is_some() && place_of(&went, has) == here)
                        }
                        ItemAt::Place { holder: place, .. } => here == Some(place),
                        ItemAt::In { .. } => false,
                    });
                    if !at_hand {
                        not_taken.insert(*item);
                    }
                    at_hand
                }
                Effect::ItemMoved {
                    item,
                    to: ItemAt::In { container },
                } => things.fits(*item, *container),
                Effect::ItemState {
                    item,
                    to: ItemState::Lit,
                    ..
                } => !things.item(*item).is_some_and(burnt_out),
                Effect::ItemMade { spec, .. } if !spec.from.is_empty() => {
                    let left: f64 = spec
                        .from
                        .iter()
                        .filter_map(|i| things.item(*i))
                        .map(|it| it.mass_kg)
                        .sum();
                    left > CONSUME_EPS_KG
                }
                Effect::Cook { who, .. } if !st.people.contains(*who) => false,
                Effect::Food { .. } | Effect::Cook { .. } => {
                    food.push(e.clone());
                    let there = crate::larder::check_food(st, &food).is_ok();
                    if !there {
                        food.pop();
                    }
                    there
                }
                _ => true,
            };
        if !possible {
            left_out.push(e.clone());
            continue;
        }
        kept.push(match e {
            Effect::ItemState { item, to, .. } => Effect::ItemState {
                item: *item,
                from: things.item(*item).map(|it| it.state),
                to: *to,
            },
            Effect::EntityState { entity, to, .. } => Effect::EntityState {
                entity: entity.clone(),
                from: things.open(entity).cloned(),
                to: to.clone(),
            },
            Effect::PlaceState { place, to, .. } => {
                let from = places
                    .insert(*place, to.clone())
                    .or_else(|| st.place_states.get(place).cloned());
                Effect::PlaceState {
                    place: *place,
                    from,
                    to: to.clone(),
                }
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

/// Mass of a new thing that is made of no named thing, when neither its maker nor the catalogue tells one (kg) [unverified].
const UNTOLD_KG: f64 = 0.1;

/// The mass its maker planned for a product, kg.
fn planned_kg(spec: &ThingSpec) -> Option<f64> {
    (spec.mass_kg.is_finite() && spec.mass_kg > 0.0).then_some(spec.mass_kg)
}

/// \[NEW\] Where a thing lies as far as matter goes: the settlement, whether under a roof, whether in water. What someone
/// carries lies where he is, and in the open while he is under way. None: nobody knows.
fn lies(st: &WorldState, item: ItemId) -> Option<(SiteId, bool, bool)> {
    let known =
        |place: PlaceId| crate::remains::place_kind(st, place).map(|k| (k.site, k.indoors, k.wet));
    match st.items.root(&st.items.get(item)?.at)? {
        ItemAt::Place { holder, .. } => known(*holder),
        ItemAt::Person { holder, .. } => match st.whereabouts.place_of(*holder) {
            Some(place) => known(place),
            None => {
                let site = match holder {
                    ActorId::Person(p) => st.people.get(*p)?.core.site,
                    ActorId::Creature(c) => st.creatures.get(*c)?.site,
                };
                Some((site, false, false))
            }
        },
        ItemAt::In { .. } => None,
    }
}

/// \[NEW\] A thing and all that is in it, at any depth.
fn with_contents(st: &WorldState, item: ItemId) -> Vec<ItemId> {
    let (mut out, mut open) = (Vec::new(), vec![item]);
    while let Some(id) = open.pop() {
        if !out.contains(&id) {
            out.push(id);
            open.extend(st.items.inside(id).iter().map(|i| i.id));
        }
    }
    out
}

/// \[NEW\] Writes into the matter of a thing that was moved at `at`, and of all that is in it, where it lay until then
/// (`was`, from `lies`). Nobody worked out what became of it there; the laws do that when it is next asked for. What was
/// brought to `at` before the move, and what lies as it lay, needs no such row. It is also what ends a stay in a fire.
fn note_stay(
    st: &mut WorldState,
    item: ItemId,
    was: Option<(SiteId, bool, bool)>,
    at: Instant,
) -> Option<SimEvent> {
    let is = lies(st, item);
    let mut unknown = false;
    for id in with_contents(st, item) {
        let Some(l) = st.items.get_mut(id).and_then(|it| it.lump.as_mut()) else {
            continue;
        };
        // Taken out of a fire that was still to burn, it lay there up to now and no longer.
        if let Some(mut fire) = l.past.iter().find(|s| s.until > at).cloned() {
            fire.until = at;
            l.stayed(fire);
            continue;
        }
        if l.aged_to >= at || (was == is && l.bed == Bed::Open) {
            continue;
        }
        match was {
            Some((site, indoors, wet)) => l.stayed(Stay {
                until: at,
                site,
                indoors,
                wet,
                bed: l.bed,
                fire: None,
            }),
            None => unknown = true,
        }
    }
    if unknown {
        st.gap("sim.effects.no_spot", format!("{item:?}"))
    } else {
        None
    }
}

/// \[NEW\] Takes `kg` off a thing and gives the stuff that went (`Item::take_kg`). Stays that nobody has worked out yet
/// go on with what is left, together with the fuel in them.
pub(crate) fn take_off(it: &mut Item, kg: f64) -> Stuff {
    let past = it
        .lump
        .as_mut()
        .map(|l| std::mem::take(&mut l.past))
        .unwrap_or_default();
    let stuff = it.take_kg(kg);
    if let Some(l) = it.lump.as_mut() {
        l.past = past;
    }
    stuff
}

/// \[NEW\] The matter of several things as one lump. They should have been brought to one instant by who uses them up; where
/// that was not done, the change they still had to make is left out (gap) and no matter is lost: the fuel of a fire they
/// lay in goes to the ground.
fn join_lumps(
    st: &mut WorldState,
    lumps: Vec<Lump>,
    about: &str,
    out: &mut Vec<SimEvent>,
) -> Option<Lump> {
    let to = lumps.iter().map(|l| l.aged_to).max()?;
    let mut all: Option<Lump> = None;
    let mut late = false;
    for mut l in lumps {
        late |= l.aged_to != to || !l.past.is_empty();
        for fuel in l.fuel_in_stays() {
            st.matter_out.out(Sink::Ground, &fuel.stuff);
        }
        l.past.clear();
        l.aged_to = to;
        match all.as_mut() {
            Some(a) => a.join(l),
            None => all = Some(l),
        }
    }
    if late {
        out.extend(st.gap("sim.effects.material_not_brought", about));
    }
    all
}

/// \[NEW\] The one rule by which a new thing comes to be. Made of named things it is their matter under another name and in
/// another form: it weighs what was planned and never more than they do, what is over is booked as used, and of nothing
/// nothing is made. Made of no named thing (earth, sheaves) it has the planned mass, and its matter comes in as made.
fn make_item(
    st: &mut WorldState,
    spec: &ThingSpec,
    by: ActorId,
    place: PlaceId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> bool {
    let name = spec.spec.as_str();
    let catalogue = we_space::items::mass_of(name);
    let mut parts: Vec<ItemId> = Vec::new();
    for id in &spec.from {
        if st.items.get(*id).is_some() && !parts.contains(id) {
            parts.push(*id);
        }
    }
    let have: f64 = parts
        .iter()
        .filter_map(|id| st.items.get(*id))
        .map(|it| it.mass_kg)
        .sum();
    let (mass, share) = if spec.from.is_empty() {
        let kg = planned_kg(spec).unwrap_or_else(|| catalogue.map_or(UNTOLD_KG, |(m, _)| m));
        (kg, 0.0)
    } else if have > CONSUME_EPS_KG {
        let kg = planned_kg(spec).map_or(have, |m| m.min(have));
        (kg, kg / have)
    } else {
        out.extend(st.gap("sim.effects.no_material", name));
        return false;
    };
    let was = parts.first().and_then(|id| lies(st, *id));
    let (mut lumps, mut bare_kg) = (Vec::new(), 0.0);
    for id in parts {
        let Some(it) = st.lift_item(id) else {
            continue;
        };
        match it.lump {
            Some(l) => lumps.push(l),
            None => bare_kg += it.mass_kg,
        }
    }
    // One thing that goes over whole keeps the stays it has.
    let mut matter = if lumps.len() == 1 && share >= 1.0 && !(bare_kg > 0.0) {
        lumps.pop()
    } else {
        join_lumps(st, lumps, name, out)
    };
    if let Some(l) = matter.as_mut().filter(|_| share < 1.0) {
        let part = l.take(share, &BTreeMap::new());
        let rest = std::mem::replace(l, part);
        st.matter_out.out(Sink::Used, &rest.stuff);
    }
    let mut matter = matter.filter(|l| !l.stuff.is_empty());
    // Material that has no matter of its own yet gets it now, by the row of the product.
    if let Some(l) = matter.as_mut().filter(|_| bare_kg > 0.0) {
        match Lump::of_spec(name, bare_kg * share, None, l.aged_to) {
            Some(more) => {
                st.matter_out.came(Sink::Made, &more.stuff);
                l.join(more);
            }
            None => out.extend(st.gap("sim.effects.part_without_matter", name)),
        }
    }
    let id = st.items.create(
        &mut st.ids,
        spec.kind,
        spec.spec.clone(),
        mass,
        catalogue.map_or(we_contracts::scales::ItemSize::Small, |(_, s)| s),
        ItemAt::Place {
            slot: we_contracts::scales::PlaceSlot::Place,
            holder: place,
            pos: None,
        },
        Some(by),
    );
    if let Some(it) = st.items.get_mut(id) {
        if let Some(mut l) = matter {
            l.shape_as(name);
            it.set_lump(l);
        }
        set_state(it, spec.state, at);
    }
    out.extend(note_stay(st, id, was, at));
    if let Some(l) = st.items.get_mut(id).and_then(|it| it.lump.as_mut()) {
        l.bed = Bed::Open;
    }
    fill(st, id, at);
    true
}

const MS_PER_S: i64 = 1000;

/// When the act of `who` behind a batch applied at `at` began: a batch is applied when its act ends, and
/// its Time effect says how long the act took, else what it cooked. Without either the batch is a moment of its own.
fn act_start(effects: &[Effect], who: PersonId, at: Instant) -> Instant {
    let spent = effects.iter().rev().find_map(|e| match e {
        Effect::Time {
            who: ActorId::Person(w),
            spent,
        } if *w == who => Some(spent.0.max(0)),
        _ => None,
    });
    let spent = spent.or_else(|| {
        effects.iter().rev().find_map(|e| match e {
            Effect::Cook {
                who: w, seconds, ..
            } if *w == who => Some(i64::from(*seconds) * MS_PER_S),
            _ => None,
        })
    });
    at.saturating_add(we_core::time::Span(-spent.unwrap_or(0)))
}

/// Whose body this effect starts a course in (a sleep, a drink, a drug), which runs from the moment of the act.
fn starts_a_course(e: &Effect) -> Option<PersonId> {
    match e {
        Effect::Need {
            who,
            need: NeedKey::Sleep | NeedKey::Thirst,
            delta,
        } if *delta > 0 => Some(*who),
        Effect::Intox {
            who: ActorId::Person(p),
            ..
        }
        | Effect::Dose {
            who: ActorId::Person(p),
            ..
        }
        | Effect::Antidote {
            who: ActorId::Person(p),
            ..
        } => Some(*p),
        _ => None,
    }
}

/// \[NEW\] Water a meal brings with its energy, ml per kcal: the portion row, 0.4 kg, 700 kcal, 60 % water.
pub const MEAL_WATER_ML_PER_KCAL: f64 = 240.0 / 700.0;

/// \[NEW\] What a mouth takes in at one moment. The caller has limited it by the mass that was used up.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct Intake {
    pub kcal: f64,
    pub water_ml: f64,
    /// Sea water.
    pub sea: bool,
    /// It is drunk, not eaten.
    pub drink: bool,
}

/// \[NEW\] The one way food and drink of things come into a body: the body is brought to `at` first. No cap and no satiety;
/// the liquid of things is never foul (only the water of the common source is). Returns the events of the catch-up.
pub fn take_in(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    x: Intake,
    at: Instant,
) -> Vec<SimEvent> {
    let out = crate::daily::catch_up_person(st, or, who, at);
    let day_min = st.step_ctx(who, at).day_min;
    let now = at.minute().0;
    let Some(p) = st.people.get_mut(who).filter(|p| p.core.alive) else {
        return out;
    };
    let (kcal, water) = (x.kcal.max(0.0), x.water_ml.max(0.0));
    let drinks = x.drink || x.sea;
    if let Some(b) = p.body.as_mut() {
        let eaten_water = if drinks { 0.0 } else { water };
        if kcal > 0.0 || eaten_water > 0.0 {
            b.eat(kcal, eaten_water);
        }
        if drinks && water > 0.0 {
            b.drink_on(water, x.sea, None, day_min, &or.body);
        }
    }
    if kcal > 0.0 && !drinks {
        p.ext.last_meal = now;
    }
    if drinks && water > 0.0 {
        p.ext.last_drink = now;
    }
    out
}

/// \[NEW\] The most a meal at `at` gives this person, kcal; None without a person or a body.
///
/// A person eats until sated (integration v2, life:WB-01): the verb's energy is the most a meal gives; it takes no more
/// than brings the short-term store (we-body `food_cap`) up to full, counting what the body has spent since its last step
/// (the daily tick steps it later) and what is still in the gut. Otherwise every meal of an on-screen day on top of a full
/// store was laid down as fat.
pub fn meal_room_kcal(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    at: Instant,
) -> Option<f64> {
    let p = st.people.get(who)?;
    let b = p.body.as_ref()?;
    let minutes = at.since(p.cursor).as_seconds_f64().max(0.0) / 60.0;
    let met = crate::daily::mean_met(p.ext.met_min, p.ext.met_cover_min, minutes).unwrap_or(1.0);
    let r = &b.needs.reserves;
    let spent = r.spend_kcal(minutes, met, b.extra_kcal_day);
    Some(
        (r.food_cap(st.step_ctx(who, at).day_min, &or.body) - (r.store_kcal - spent) - r.gut_kcal)
            .max(0.0),
    )
}

/// He sets out on his feet: who kneels, sits or lies stands up first.
fn stand_up(st: &mut WorldState, who: ActorId) {
    if let Some(b) = who
        .person()
        .and_then(|p| st.people.get_mut(p))
        .and_then(|p| p.body.as_mut())
    {
        if matches!(
            b.posture,
            Posture::Kneel | Posture::Sit | Posture::LieDown | Posture::LieUp
        ) {
            b.take_posture(Posture::Stand);
        }
    }
}

/// Which hands of a person work; None without a body.
fn hands_of(st: &WorldState, pid: PersonId) -> Option<[bool; 2]> {
    st.people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .map(|b| b.hands_work())
}

/// Whether taking `kg` of a thing leaves nothing of it worth keeping.
pub(crate) fn used_up(it: Option<&Item>, kg: f64) -> bool {
    !it.is_some_and(|it| it.mass_kg - kg.max(0.0) > CONSUME_EPS_KG)
}

/// Uses up `kg` of a thing, None = the whole (`WorldState::use_up`). False when there is no such thing.
pub(crate) fn consume_item_now(st: &mut WorldState, item: ItemId, kg: Option<f64>) -> bool {
    st.use_up(item, kg, Sink::Used)
}

/// \[NEW\] Gives a new item its matter when its spec has a make-up row, and books where it came from. Only the two births
/// of a thing call it: `Effect::ItemMade` and `gear::create_on`.
pub(crate) fn fill(st: &mut WorldState, id: ItemId, at: Instant) {
    let Some(it) = st.items.get_mut(id).filter(|it| it.lump.is_none()) else {
        return;
    };
    // Its temperature is not told: it takes that of its place when the laws first run on it.
    if let Some(lump) = Lump::of_spec(it.spec.as_str(), it.mass_kg, None, at) {
        st.matter_out.came(Sink::Made, &lump.stuff);
        it.set_lump(lump);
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
pub fn apply_effects(
    st: &mut WorldState,
    or: &WorldOracles,
    effects: &[Effect],
    src: Option<&EffectSource>,
    at: Instant,
) -> SimResult<Vec<SimEvent>> {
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
    let mut mind_batch: Vec<Effect> = effects
        .iter()
        .filter(|e| e.owner() == StoreOwner::Mind)
        .cloned()
        .collect();
    for e in effects {
        if let Effect::Lie {
            speaker: ActorId::Person(s),
            listener: ActorId::Person(l),
            believed: false,
            ..
        } = e
        {
            if s != l {
                mind_batch.push(Effect::Tie {
                    a: *l,
                    b: *s,
                    scale: we_contracts::scales::TieScale::Grudge,
                    delta: 1,
                });
            }
        }
    }
    // 1. Mind-owned stores, one atomic batch.
    if !mind_batch.is_empty() {
        let effects = &mind_batch[..];
        let ids = persons_of(effects);
        let mut minds: BTreeMap<PersonId, MindState> = BTreeMap::new();
        let mut econs: BTreeMap<PersonId, Econ> = BTreeMap::new();
        // Only the decay of ties reads it. Without a person whose site is known there is no local day: then the
        // day of the bare world counts, with a gap.
        let mut day_min = None;
        let mut no_site: Vec<PersonId> = Vec::new();
        for id in &ids {
            if let Some(p) = st.people.get(*id) {
                minds.insert(*id, p.mind.clone());
                econs.insert(*id, p.econ.clone());
                match st.sites.get(p.core.site) {
                    Some(s) => day_min = Some(s.day_min()),
                    None => no_site.push(*id),
                }
            }
        }
        let day_min = day_min.unwrap_or(or.bare.day_min);
        // A tie touched for the first time between kin starts from its kin base (s07 ties, w1
        // 3.18; integration v2, F12), not from a stranger's 0.
        let tied: Vec<PersonId> = effects
            .iter()
            .flat_map(|e| match e {
                Effect::Tie { a, b, .. } => vec![*a, *b],
                _ => Vec::new(),
            })
            .collect::<BTreeSet<PersonId>>()
            .into_iter()
            .collect();
        let bases = crate::kin::bases_among(st, &tied);
        let events = {
            let mut stores = MindStores {
                minds: &mut minds,
                econs: &mut econs,
                accounts: &mut st.accounts,
                ties: &mut st.ties,
                obligations: &mut st.obligations,
            };
            we_mind::apply_action_effects(
                effects,
                src,
                &mut stores,
                now,
                st.seed,
                &bases,
                day_min,
                &or.mind,
            )
            .map_err(SimError::Mind)?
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
        for id in no_site {
            out.extend(st.gap(crate::state::UNKNOWN_SITE_GAP, format!("{id:?}")));
        }
        // The counters have moved; the things go with them.
        out.extend(crate::gear::carry_things(st, effects));
    }
    // [NEW] A body is stepped once a day, so between two steps its clock stands at the last midnight. A
    // sleep and a drink run from the start of their act: the body is first brought there, or a sleep
    // of ten in the evening would have been slept by the morning before, and the drink burnt off.
    // Before the loop, which logs the effort of this very act for the next step.
    for pid in effects
        .iter()
        .filter_map(starts_a_course)
        .collect::<BTreeSet<PersonId>>()
    {
        out.extend(crate::daily::catch_up_person(
            st,
            or,
            pid,
            act_start(effects, pid, at),
        ));
    }
    // The offences of the batch: felt after the loop, so that a hiding, a move or a wound of the same batch counts.
    let mut deeds: Vec<RawCase> = Vec::new();
    // 2. Everything else, in order.
    for e in effects {
        match e {
            Effect::Need { who, need, delta } => {
                let ctx = st.step_ctx(*who, at);
                let began = act_start(effects, *who, at).minute().0;
                let taken = *delta > 0;
                let room = if taken && *need == NeedKey::Hunger {
                    meal_room_kcal(st, or, *who, at)
                } else {
                    None
                };
                let foul = if taken && *need == NeedKey::Thirst {
                    st.people
                        .get(*who)
                        .map(|p| p.core.site)
                        .and_then(|s| crate::illness::water_fouled(st, or, s, at))
                } else {
                    None
                };
                let mut caught = None;
                let Some(p) = st.people.get_mut(*who) else {
                    continue;
                };
                let mut sink = Vec::new();
                match need {
                    // Energy spent is no meal, and neither is what a full stomach leaves on the plate.
                    NeedKey::Hunger if taken => {
                        let kcal = room.map_or(f64::from(*delta), |room| {
                            f64::from(*delta).min(room).round()
                        });
                        if kcal > 0.0 {
                            if let Some(b) = p.body.as_mut() {
                                b.eat(kcal, kcal * MEAL_WATER_ML_PER_KCAL);
                            }
                            p.ext.last_meal = now;
                        }
                    }
                    // Water lost is no drink.
                    NeedKey::Thirst if taken => {
                        if let Some(b) = p.body.as_mut() {
                            // The verb's water is the least a drink takes; a thirsty person drinks
                            // to satiety (we-body `drink_to_satiety_ml`, requests/we-sim.md 9).
                            let ml = b
                                .needs
                                .reserves
                                .drink_to_satiety_ml(f64::from(*delta))
                                .round();
                            caught = b.drink_on(ml, false, foul, ctx.day_min, &or.body);
                        }
                        p.ext.last_drink = now;
                    }
                    NeedKey::Hunger | NeedKey::Thirst => {}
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
                            Effect::Time {
                                who: ActorId::Person(w),
                                spent,
                            } if w == who => Some(spent.as_minutes_ceil()),
                            _ => None,
                        });
                        p.ext.met_cover_min += cover.unwrap_or(0).max(0);
                    }
                    NeedKey::Hygiene => p.ext.last_wash = now,
                    NeedKey::Social => p.ext.last_talk = now,
                    NeedKey::Warmth | NeedKey::Bladder => out.push(SimEvent::Routed {
                        owner: "body".to_string(),
                        effect: Box::new(e.clone()),
                    }),
                }
                if let Some(id) = caught {
                    out.push(SimEvent::FellIll {
                        who: *who,
                        illness: crate::illness::name_of(id, &or.body),
                    });
                }
            }
            Effect::Intox {
                who: ActorId::Person(pid),
                ethanol_g,
            } => {
                if let Some(b) = st.people.get_mut(*pid).and_then(|p| p.body.as_mut()) {
                    b.alcohol(*ethanol_g, true);
                }
            }
            Effect::Dose {
                who: ActorId::Person(pid),
                substance,
                mg,
            } => {
                let done = st
                    .people
                    .get_mut(*pid)
                    .and_then(|p| p.body.as_mut())
                    .map(|b| b.dose(substance, *mg));
                match done {
                    Some(()) => out.push(SimEvent::Applied {
                        owner: "body".to_string(),
                        effect: Box::new(e.clone()),
                    }),
                    None => out.extend(st.gap("sim.effects.dose", format!("{pid:?}"))),
                }
            }
            Effect::Antidote {
                who: ActorId::Person(pid),
                substance,
                block,
            } => {
                let done = st
                    .people
                    .get_mut(*pid)
                    .and_then(|p| p.body.as_mut())
                    .map(|b| b.antidote(substance, *block));
                match done {
                    Some(()) => out.push(SimEvent::Applied {
                        owner: "body".to_string(),
                        effect: Box::new(e.clone()),
                    }),
                    None => out.extend(st.gap("sim.effects.antidote", format!("{pid:?}"))),
                }
            }
            Effect::ConsumeItem { item, kg } => {
                if consume_item_now(st, *item, *kg) {
                    out.push(SimEvent::Applied {
                        owner: "space".to_string(),
                        effect: Box::new(e.clone()),
                    });
                }
            }
            Effect::Wound {
                who: ActorId::Person(pid),
                wound,
            } => {
                let before = hands_of(st, *pid);
                let hit = st
                    .people
                    .get_mut(*pid)
                    .and_then(|p| p.body.as_mut())
                    .map(|b| {
                        let n = b.wounds.len();
                        (
                            crate::daily::wound_body(b, wound),
                            b.wounds.get(n).map(|w| w.id),
                        )
                    });
                let (ok, id) = hit.unwrap_or((false, None));
                if let (Some(id), Some(by)) = (id, src) {
                    note_wound(st, by.actor, *pid, id, at);
                }
                if !ok {
                    out.push(SimEvent::Routed {
                        owner: "body".to_string(),
                        effect: Box::new(e.clone()),
                    });
                }
                if let Some(before) = before {
                    out.extend(crate::gear::let_go_of_lost(st, or, *pid, before, at));
                }
            }
            Effect::Learn { who, fact, source } => {
                // Parsed and validated by the precheck; a residual refusal is a gap.
                match Value::from_json(fact.value.get()) {
                    Ok(value) => {
                        let mut l =
                            we_perception::knowledge::Learn::new(fact.fact.clone(), value, at);
                        l.source = source.kind;
                        if let Some(from) = source.from {
                            // The teller by his actor id: the observation turns it into a handle.
                            l.from = we_perception::knowledge::Provenance::One(TellerRef::new(
                                Some(from),
                                PersonRef::actor(from),
                            ));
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
                    // Kin who meet keep their kin base; only strangers start from 0 (w1 3.18).
                    let (close, trust) = crate::kin::pair_bases(st, *who, *whom)
                        .get(&(*who, *whom))
                        .copied()
                        .unwrap_or((0, 0));
                    st.ties.insert(*who, *whom, Tie::new(close, trust, now));
                }
                st.acquainted.acquaint(*who, *whom, now);
            }
            Effect::Move { who, to } => {
                // The precheck refused one in transit.
                let left = st.whereabouts.place_of(*who) != Some(to.place);
                stand_up(st, *who);
                match who {
                    // He sets out when his act began and arrives now.
                    ActorId::Person(pid) => st.whereabouts.walk(
                        *who,
                        to.place,
                        to.pos,
                        act_start(effects, *pid, at),
                        at,
                    ),
                    ActorId::Creature(_) => st.whereabouts.relocate(*who, to.place, to.pos, at),
                }
                if left {
                    st.marks.end_contacts(*who);
                }
                if let ActorId::Person(pid) = who {
                    note_arrival(st, *pid, to.place, at);
                }
                out.push(SimEvent::Arrived {
                    who: *who,
                    place: to.place,
                    at,
                });
            }
            Effect::Offence {
                kind,
                actor,
                victim,
                taken,
            } => match st.people.get(*actor).map(|p| p.core.site) {
                None => out.extend(st.gap("sim.offence.no_actor", format!("{actor:?}"))),
                Some(site) => {
                    let by = crate::witness::perceivers(st, or, *kind, *actor, *victim, at);
                    if !by.light_known {
                        out.extend(st.gap("sim.offence.light", format!("{site:?}")));
                    }
                    let victim_alive = victim
                        .and_then(|v| st.people.get(v))
                        .is_some_and(|p| p.core.alive);
                    let at_war = victim.is_some_and(|v| {
                        crate::polity::stance(st, *actor, v) == crate::polity::Stance::Enemy
                    });
                    let taken = taken_from(st, *kind, *actor, *victim, taken, effects);
                    let raw = RawCase {
                        witnesses: by.witnesses,
                        victim_alive,
                        victim_perceived: by.victim,
                        at_war_with_victim: at_war,
                        taken,
                        ..RawCase::new(at, *kind, *actor, *victim, site)
                    };
                    deeds.push(raw.clone());
                    record_offence(st, raw);
                }
            },
            Effect::Surrender {
                who: ActorId::Person(pid),
                to,
            } => {
                // Who is held already, by the guard or by a captor, gives nobody else a claim on him: his record
                // stands, and with it the end of his sentence.
                if !in_custody(st, *pid) {
                    st.society
                        .captives
                        .insert(*pid, surrender(*pid, Captor::Actor(*to), at));
                }
            }
            Effect::Time {
                who: ActorId::Person(pid),
                ..
            } => {
                // w1 3.10: `onscreen_m` is the end of the action, and a batch is applied when its act
                // ends (`act_start`): `at` already holds the time spent.
                if let Some(p) = st.people.get_mut(*pid) {
                    p.ext.onscreen = Some(at);
                }
            }
            Effect::Aid {
                who: ActorId::Person(pid),
                wound,
                kind,
                degree,
            } => {
                let before = hands_of(st, *pid);
                let done = st
                    .people
                    .get_mut(*pid)
                    .and_then(|p| p.body.as_mut())
                    .map(|b| b.aid(*kind, Some(*wound), *degree));
                match done {
                    Some(true) => out.push(SimEvent::Applied {
                        owner: "body".to_string(),
                        effect: Box::new(e.clone()),
                    }),
                    // No body, or the body refused it (no such wound, a tourniquet off a limb): nothing
                    // was applied, so it is reported as not taken, like a wound the body did not take.
                    // It is also a gap: whoever sent the aid saw a wound the body does not have, and may
                    // already have used the bandage up.
                    Some(false) | None => {
                        out.push(SimEvent::Routed {
                            owner: "body".to_string(),
                            effect: Box::new(e.clone()),
                        });
                        out.extend(st.gap(
                            "sim.effects.aid",
                            format!("{pid:?}:{wound:?}:{}", kind.key()),
                        ));
                    }
                }
                // A tourniquet takes the hand.
                if let Some(before) = before {
                    out.extend(crate::gear::let_go_of_lost(st, or, *pid, before, at));
                }
            }
            Effect::Posture {
                who: ActorId::Person(pid),
                to,
            } => {
                // Without a body, unconscious or in water he takes none.
                let taken = st
                    .people
                    .get_mut(*pid)
                    .and_then(|p| p.body.as_mut())
                    .is_some_and(|b| b.take_posture(*to));
                let (owner, effect) = ("body".to_string(), Box::new(e.clone()));
                out.push(if taken {
                    SimEvent::Applied { owner, effect }
                } else {
                    SimEvent::Routed { owner, effect }
                });
            }
            // The food was checked by the precheck; the money of the same batch has moved already.
            Effect::Food { .. } => {
                let (owner, effect) = (e.owner().key().to_string(), Box::new(e.clone()));
                match crate::larder::move_food(st, or, e, at) {
                    Ok(()) => out.push(SimEvent::Applied { owner, effect }),
                    Err(x) => {
                        out.push(SimEvent::Routed { owner, effect });
                        out.extend(st.gap("sim.effects.food", format!("{x:?}")));
                    }
                }
            }
            Effect::Cook {
                who,
                by,
                spec,
                grams,
                way,
                ..
            } => {
                let (owner, effect) = (e.owner().key().to_string(), Box::new(e.clone()));
                let way = Some(way.as_str()).filter(|w| !w.is_empty());
                let kg = f64::from(*grams) / 1000.0;
                match crate::larder::cook_lot(st, or, *by, spec, kg, way, at) {
                    Ok(_) => out.push(SimEvent::Applied { owner, effect }),
                    Err(x) => {
                        out.push(SimEvent::Routed { owner, effect });
                        out.extend(st.gap("sim.effects.cook", format!("{}:{x}", spec.as_str())));
                    }
                }
                // The batch is applied when the cooking ends, as with `Effect::Time`.
                if let Some(p) = st.people.get_mut(*who) {
                    p.ext.onscreen = Some(at);
                }
            }
            // `from` was checked by the precheck, in batch order.
            Effect::ItemState { item, from: _, to } => {
                if let Some(it) = st.items.get_mut(*item) {
                    if mends(it.state, *to) {
                        st.attached.remove(item);
                    }
                    set_state(it, *to, at);
                }
                // A broken lock holds nothing.
                if *to == ItemState::Broken {
                    st.locked.remove(item);
                }
                // One condition per thing: the newer closed state replaces an open key ("cut", then
                // "wet"). Whether it is worn or attached is not a condition and stays (`Join`).
                st.entity_states.remove(&EntityId::Item(*item));
                out.push(SimEvent::Applied {
                    owner: "space".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::ItemMoved { item, to } => {
                let (keys, was) = (crate::gear::keys_in(st, *item), st.items.holder_of(*item));
                let lay = lies(st, *item);
                if let Some(it) = st.items.get_mut(*item) {
                    it.at = to.clone();
                }
                out.extend(note_stay(st, *item, lay, at));
                if let Some(it) = st.items.get_mut(*item) {
                    // What lay in the ground or under stones is dug up by it.
                    if let Some(l) = it.lump.as_mut().filter(|l| l.bed != Bed::Open) {
                        l.bed = Bed::Open;
                        it.hidden = false;
                    }
                }
                let is = st.items.holder_of(*item);
                if was != is {
                    for pid in [was, is].into_iter().flatten().filter_map(|a| a.person()) {
                        crate::gear::recount(st, pid, &keys);
                    }
                }
                out.push(SimEvent::Applied {
                    owner: "space".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::ItemHidden { item, hidden } => {
                if let Some(it) = st.items.get_mut(*item) {
                    it.hidden = *hidden;
                }
                out.push(SimEvent::Applied {
                    owner: "space".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::ItemMade {
                spec,
                by,
                at: place,
            } => {
                if make_item(st, spec, *by, *place, at, &mut out) {
                    out.push(SimEvent::Applied {
                        owner: "space".to_string(),
                        effect: Box::new(e.clone()),
                    });
                }
            }
            Effect::Transit { who, transit } => {
                let minutes = transit.arrive.since(transit.depart).as_ms() as f64 / 60_000.0;
                let mode = we_space::transport::TransportMode::of_travel(transit.mode);
                match st.whereabouts.start_move(
                    *who,
                    transit.to,
                    transit.depart,
                    Some(minutes),
                    mode,
                ) {
                    Ok(_) => {
                        // Who rides stood up to mount.
                        stand_up(st, *who);
                        st.marks.end_contacts(*who);
                    }
                    Err(x) => out.extend(st.gap("sim.effects.transit", format!("{who:?}:{x}"))),
                }
                out.push(SimEvent::Applied {
                    owner: "space".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            // `from` was checked by the precheck, in batch order.
            Effect::PlaceState { place, from: _, to } => {
                st.place_states.insert(*place, to.clone());
                out.push(SimEvent::Applied {
                    owner: "acts".to_string(),
                    effect: Box::new(e.clone()),
                });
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
                    Some((item, Join::Locked)) => {
                        st.locked.insert(item);
                        "acts"
                    }
                    Some((item, Join::Unlocked)) => {
                        st.locked.remove(&item);
                        "acts"
                    }
                    None => {
                        st.entity_states.insert(entity.clone(), to.clone());
                        "acts"
                    }
                };
                out.push(SimEvent::Applied {
                    owner: owner.to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::ItemOwner { item, to } => {
                if let Some(it) = st.items.get_mut(*item) {
                    it.owner = *to;
                }
                out.push(SimEvent::Applied {
                    owner: "space".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::Trace {
                place,
                kind,
                key,
                channel,
                by,
                life,
            } => {
                st.acts.leave_trace(
                    *place,
                    *kind,
                    key.clone(),
                    *channel,
                    *by,
                    at,
                    we_acts::FamilyId::core(),
                    Some(*life),
                    we_contracts::simple::SimpleValue::NULL,
                );
                out.push(SimEvent::Applied {
                    owner: "acts".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::Door { door, to } => {
                st.marks.set_door(*door, *to);
                out.push(SimEvent::Applied {
                    owner: "space".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::Grab { who, target, on } => {
                st.marks.set_grab(*who, *target, *on);
                out.push(SimEvent::Applied {
                    owner: "space".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::Hidden { who, from, hidden } => {
                st.marks.set_hidden(*who, *from, *hidden);
                if *hidden {
                    st.marks.hidden_since.insert(*who, at);
                }
                out.push(SimEvent::Applied {
                    owner: "perception".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::Lie {
                speaker,
                listener,
                believed,
                claim,
            } => {
                st.marks.lies.push(crate::marks::LieRow {
                    speaker: *speaker,
                    listener: *listener,
                    believed: *believed,
                    at,
                });
                if *believed {
                    // He takes it for true as far as he trusts the teller; the ledger keeps that it was a lie.
                    let trust = match (listener.person(), speaker.person()) {
                        (Some(l), Some(s)) => crate::acquaintance::trust01(st, or, l, s, now),
                        _ => 0.5,
                    };
                    // Checked by the precheck; a residual refusal is a gap.
                    let heard = Value::from_json(claim.value.get())
                        .map_err(|x| x.to_string())
                        .and_then(|value| {
                            let u = HeardUtterance {
                                speaker: TellerRef::new(Some(*speaker), PersonRef::actor(*speaker)),
                                text: None,
                                level: HearLevel::Words,
                                understood: Understand::Full,
                                about: Vec::new(),
                                claims: BTreeMap::from([(claim.fact.clone(), value)]),
                                gist: None,
                                addressed: true,
                                importance: None,
                            };
                            we_perception::knowledge::telling::from_utterance(
                                &mut st.knowledge,
                                *listener,
                                &u,
                                trust,
                                at,
                            )
                            .map_err(|x| x.to_string())
                        });
                    if let Err(x) = heard {
                        out.extend(st.gap("sim.effects.lie", x));
                    }
                }
                out.push(SimEvent::Applied {
                    owner: "perception".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::Signal { from, signature } => {
                st.marks.signals.push(crate::marks::SignalRow {
                    from: *from,
                    gesture: signature.gesture,
                    to: signature.to,
                    at,
                });
                out.push(SimEvent::Applied {
                    owner: "perception".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::Text { who, item, op } => {
                st.marks.text(*who, *item, *op, at);
                out.push(SimEvent::Applied {
                    owner: "perception".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::Forced { who, cause } => {
                use we_contracts::scales::ForcedCause as F;
                st.marks.forced.insert(*who, (*cause, at));
                // [NEW] Falling, being knocked down, swept away or knocked out leaves a person lying.
                if matches!(cause, F::Fell | F::Pushed | F::Swept | F::Unconscious) {
                    if let Some(b) = who
                        .person()
                        .and_then(|p| st.people.get_mut(p))
                        .and_then(|p| p.body.as_mut())
                    {
                        b.lie_down_forced();
                    }
                }
                out.push(SimEvent::Applied {
                    owner: "body".to_string(),
                    effect: Box::new(e.clone()),
                });
            }
            Effect::Process { op } => {
                // Of a process of the acts store this is the report: the store has done it already.
                if st.acts.processes.contains_key(&op.id()) || st.marks.process(op, at) {
                    out.push(SimEvent::Applied {
                        owner: "acts".to_string(),
                        effect: Box::new(e.clone()),
                    });
                } else {
                    out.push(SimEvent::Routed {
                        owner: "acts".to_string(),
                        effect: Box::new(e.clone()),
                    });
                }
            }
            other => {
                if other.owner() != StoreOwner::Mind {
                    out.push(SimEvent::Routed {
                        owner: other.owner().key().to_string(),
                        effect: Box::new(other.clone()),
                    });
                }
            }
        }
    }
    out.extend(crate::law::feel_deeds(st, or, &deeds, src));
    Ok(out)
}

/// \[NEW\] What a theft or a robbery took from the victim: the things its sender names, as far as they are the victim's
/// (his by right or in his hands), and the money and goods that go from the victim to the offender in the same batch.
fn taken_from(
    st: &WorldState,
    kind: OffenceKind,
    actor: PersonId,
    victim: Option<PersonId>,
    named: &[Taken],
    batch: &[Effect],
) -> Vec<Taken> {
    let Some(v) = victim.filter(|_| matches!(kind, OffenceKind::Stole | OffenceKind::Robbed))
    else {
        return Vec::new();
    };
    let his = Some(ActorId::Person(v));
    let is_his = |t: &&Taken| match t {
        Taken::Item(i) => st.items.get(*i).is_some_and(|it| {
            it.owner == his || (it.owner.is_none() && it.at.holder_actor() == his)
        }),
        _ => true,
    };
    let mut out: Vec<Taken> = named.iter().filter(is_his).cloned().collect();
    // A sender that names the money and the goods itself is not counted twice.
    if !named.iter().any(|t| !matches!(t, Taken::Item(_))) {
        let (from_him, to_me) = (Party::Person(v), Party::Person(actor));
        out.extend(batch.iter().filter_map(|e| match e {
            Effect::Money { from, to, amount } if *from == from_him && *to == to_me => {
                Some(Taken::Money(*amount))
            }
            Effect::Thing {
                from,
                to,
                good,
                count,
            } if *from == from_him && *to == to_me => Some(Taken::Good {
                good: good.clone(),
                count: *count,
            }),
            // Out of his own larder or that of the household he eats from.
            Effect::Food {
                from: FoodAt::Of(Party::Person(p)),
                to: FoodAt::Of(to),
                spec,
                grams,
            } if (*p == v || crate::household::purse_head(st, v) == Some(*p)) && *to == to_me => {
                Some(Taken::Food {
                    spec: spec.clone(),
                    grams: *grams,
                })
            }
            _ => None,
        }));
    }
    out
}

/// \[NEW\] One felt event of a living person: mood, stress and a memory, reported.
#[allow(clippy::too_many_arguments)]
pub fn feel_event(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    kind: &str,
    by: Option<PersonId>,
    emotion: we_mind::mind::mood::Emotion,
    strength: u8,
    now: i64,
) -> Vec<SimEvent> {
    use we_mind::events::{Memory, MindEvent, MoodChanged};
    let key = match we_contracts::keys::VerbKey::new(kind.to_string()) {
        Ok(k) => k,
        Err(e) => {
            return st
                .gap("sim.effects.feel", format!("{kind}:{e:?}"))
                .into_iter()
                .collect()
        }
    };
    let temper = we_mind::mind::mood::temper(st.seed, who);
    let Some(p) = st.people.get_mut(who).filter(|p| p.core.alive) else {
        return Vec::new();
    };
    match p
        .mind
        .feel_emotion(temper, now, key, by, emotion, strength, &or.mind.mood)
    {
        Ok((ch, ev)) => {
            let mut out = vec![SimEvent::Mind(MindEvent::MoodChanged(MoodChanged {
                pid: who,
                dp: ch.dp,
                da: ch.da,
                dstress: ch.dstress,
            }))];
            out.extend(ev.map(|ev| SimEvent::Mind(MindEvent::Memory(Memory { pid: who, ev }))));
            out
        }
        Err(e) => st
            .gap("sim.effects.feel", format!("{who:?}:{kind}:{e}"))
            .into_iter()
            .collect(),
    }
}

/// Records the first arrival at the workplace of the local day (w1 7.14).
pub fn note_arrival(st: &mut WorldState, pid: PersonId, place: PlaceId, at: Instant) {
    let lt = st.clock_of(pid).local(at);
    if let Some(p) = st.people.get_mut(pid) {
        let at_work = p.econ.job.as_ref().and_then(|j| j.place) == Some(place);
        if at_work && p.ext.arrived_work.map(|(d, _)| d) != Some(lt.day) {
            p.ext.arrived_work = Some((lt.day, lt.minute));
        }
    }
}

#[cfg(test)]
mod tests;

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
            assert_eq!(
                p.ext.onscreen,
                Some(bed.saturating_add(Span::minutes(minutes)))
            );
        }
    }
}

#[cfg(test)]
mod aid_tests;
