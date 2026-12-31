//! Item registry (s09 2.6, 3.18): where every thing is, what can be seen in a place, the item verbs (take,
//! put, throw, give, hide, wear, take off, stow, draw, search), carried mass and hands, and the small
//! thermal physics of items (items_phys).

use crate::events::{ItemFound, ItemMoved, OwnerChanged};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::locomotion::HoldLimits;
use we_body::params::BodyParams;
use we_body::timing::{item_seconds, TimingView};
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::{DoorId, SpecKey};
use we_contracts::scales::{ItemKind, ItemSize, ItemState, PersonSlot, PlaceSlot};
use we_core::geo::Xy;
use we_core::id::{ActorId, IdAlloc, ItemId, PlaceId};
use we_core::math;

/// Mass table, kg, with a size class (s09 3.18).
pub const MASS_TABLE: &[(&str, f64, ItemSize)] = &[
    ("food_set", 1.5, ItemSize::Medium),
    ("soap", 0.1, ItemSize::Small),
    ("water_l", 1.0, ItemSize::Small),
    ("coin", 0.007, ItemSize::Tiny),
    ("purse", 0.1, ItemSize::Small),
    ("key", 0.02, ItemSize::Tiny),
    ("note", 0.002, ItemSize::Small),
    ("letter", 0.01, ItemSize::Small),
    ("document", 0.01, ItemSize::Small),
    ("book", 0.5, ItemSize::Small),
    ("sign", 5.0, ItemSize::Large),
    ("knife", 0.15, ItemSize::Small),
    ("bandage", 0.1, ItemSize::Small),
    ("tourniquet", 0.15, ItemSize::Small),
    ("flask", 1.0, ItemSize::Small),
    ("pot", 0.8, ItemSize::Medium),
    ("blanket", 1.5, ItemSize::Large),
    ("bag", 0.5, ItemSize::Medium),
    ("sack", 0.3, ItemSize::Medium),
    ("phone", 0.2, ItemSize::Small),
    ("mug", 0.3, ItemSize::Small),
];

/// Vessel capacities, L.
pub const CAPACITY_L: &[(&str, f64)] = &[
    ("flask", 0.75),
    ("pot", 1.5),
    ("mug", 0.3),
    ("bucket", 10.0),
    ("kettle", 1.5),
    ("crock", 2.0),
    ("clay_pot", 3.0),
    ("jar", 20.0),
    ("tub", 40.0),
];

pub fn mass_of(spec: &str) -> Option<(f64, ItemSize)> {
    MASS_TABLE
        .iter()
        .find(|(k, _, _)| *k == spec)
        .map(|(_, m, s)| (*m, *s))
}

/// Mass a thing puts on the one who carries it, kg: its own plus the soaked water of a wet one.
pub fn load_kg(i: &Item) -> f64 {
    i.mass_kg
        + if i.state == ItemState::Wet {
            i.soak.unwrap_or(0.0)
        } else {
            0.0
        }
}

pub fn capacity_l(spec: &str) -> Option<f64> {
    CAPACITY_L.iter().find(|(k, _)| *k == spec).map(|(_, v)| *v)
}

/// Least light at which an item of a size is seen, lux: huge 0.001, large 0.01, medium 0.1, small 1, tiny 10.
pub fn min_lux(s: ItemSize) -> f64 {
    match s {
        ItemSize::Huge => 0.001,
        ItemSize::Large => 0.01,
        ItemSize::Medium => 0.1,
        ItemSize::Small => 1.0,
        ItemSize::Tiny => 10.0,
    }
}

/// An item verb.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemVerb {
    /// Pick up from the place; 'claim' takes ownership of an ownerless thing.
    Take {
        claim: bool,
    },
    Put {
        pos: Option<Xy>,
    },
    Throw {
        pos: Option<Xy>,
    },
    Give {
        to: ActorId,
    },
    Hide {
        in_bag: bool,
        pos: Option<Xy>,
    },
    Wear,
    TakeOff,
    Stow {
        slot: PersonSlot,
    },
    Draw,
}

/// Why an item verb failed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemFail {
    Unknown,
    NotHere,
    NotHeld,
    CannotHold,
    TooHeavy,
    NotWearable,
    NotWorn,
    TooBigForBag,
    BadSlot,
    NotStowed,
    SelfGive,
}

/// Where the actor is and what his body can hold and carry.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoldCtx {
    /// The actor's place.
    pub place: PlaceId,
    /// Limits of his hands and his load now ('we_body::body::Body::hold_limits').
    pub limits: HoldLimits,
}

/// Outcome of an item verb.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemOutcome {
    pub ok: bool,
    pub reason: Option<ItemFail>,
    /// Timing key ("take", "draw:sheath", "stow:bag", "hide:place", ...) of 'we_body::timing::item_seconds'.
    pub cost_key: String,
    pub moved: Vec<ItemMoved>,
    pub owner: Vec<OwnerChanged>,
}

impl ItemOutcome {
    fn fail(r: ItemFail, key: &str) -> ItemOutcome {
        ItemOutcome {
            ok: false,
            reason: Some(r),
            cost_key: key.to_string(),
            moved: vec![],
            owner: vec![],
        }
    }
}

/// What a search looks at.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchTarget {
    Place(PlaceId),
    Person(ActorId),
}

/// The registry of items.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct ItemRegistry {
    items: BTreeMap<ItemId, Item>,
}

fn wearable(k: ItemKind) -> bool {
    matches!(
        k,
        ItemKind::Clothing
            | ItemKind::Armor
            | ItemKind::Shield
            | ItemKind::Float
            | ItemKind::Container
    )
}

impl ItemRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    /// Insert an item with its own id (generated or loaded); replaces an item of the same id.
    pub fn insert(&mut self, it: Item) {
        self.items.insert(it.id, it);
    }
    /// Create an item with an allocated id (ordered effect application only).
    pub fn create(
        &mut self,
        ids: &mut IdAlloc,
        kind: ItemKind,
        spec: SpecKey,
        mass_kg: f64,
        size: ItemSize,
        at: ItemAt,
        owner: Option<ActorId>,
    ) -> ItemId {
        let id: ItemId = ids.alloc();
        self.items.insert(
            id,
            Item {
                id,
                kind,
                mass_kg,
                size,
                owner,
                at,
                state: ItemState::Whole,
                spec,
                text: None,
                lang: None,
                buoyancy_n: None,
                clo: None,
                soak: None,
                grips: 1,
                hidden: false,
                burnt_s: 0.0,
                lit_since: None,
                lump: None,
                made: None,
            },
        );
        id
    }
    pub fn get(&self, id: ItemId) -> Option<&Item> {
        self.items.get(&id)
    }
    pub fn get_mut(&mut self, id: ItemId) -> Option<&mut Item> {
        self.items.get_mut(&id)
    }
    pub fn remove(&mut self, id: ItemId) -> Option<Item> {
        self.items.remove(&id)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Item> {
        self.items.values()
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    /// Items on a person, sorted by id.
    pub fn on(&self, a: ActorId) -> Vec<&Item> {
        self.items
            .values()
            .filter(|i| i.at.holder_actor() == Some(a))
            .collect()
    }
    /// Items lying at a place (place or transport slot), sorted by id.
    pub fn at_place(&self, p: PlaceId) -> Vec<&Item> {
        self.items
            .values()
            .filter(|i| matches!(&i.at, ItemAt::Place { holder, .. } if *holder == p))
            .collect()
    }
    /// \[NEW\] The person or place at the end of the containers a thing lies in; its own location when it is in none. None =
    /// a container is missing, or they lie in each other in a ring.
    pub fn root<'a>(&'a self, at: &'a ItemAt) -> Option<&'a ItemAt> {
        let mut at = at;
        for _ in 0..=self.items.len() {
            let Some(c) = at.container() else {
                return Some(at);
            };
            at = &self.items.get(&c)?.at;
        }
        None
    }
    /// \[NEW\] Who carries a thing, also in a container on him.
    pub fn holder_of(&self, id: ItemId) -> Option<ActorId> {
        self.root(&self.items.get(&id)?.at)?.holder_actor()
    }
    /// \[NEW\] The place a thing lies at, also in a container there; None when somebody carries it.
    pub fn place_of(&self, id: ItemId) -> Option<PlaceId> {
        match self.root(&self.items.get(&id)?.at)? {
            ItemAt::Place { holder, .. } => Some(*holder),
            _ => None,
        }
    }
    /// \[NEW\] Everything a person has with him, also inside containers, sorted by id.
    pub fn carried(&self, a: ActorId) -> Vec<&Item> {
        self.items
            .values()
            .filter(|i| self.root(&i.at).and_then(ItemAt::holder_actor) == Some(a))
            .collect()
    }
    /// \[NEW\] What lies directly in a container, sorted by id.
    pub fn inside(&self, container: ItemId) -> Vec<&Item> {
        self.items
            .values()
            .filter(|i| i.at.container() == Some(container))
            .collect()
    }
    /// Does a thing at this location lie in `container`, at any depth?
    fn within(&self, at: &ItemAt, container: ItemId) -> bool {
        let mut at = at;
        for _ in 0..=self.items.len() {
            match at.container() {
                None => return false,
                Some(c) if c == container => return true,
                Some(c) => match self.items.get(&c) {
                    Some(i) => at = &i.at,
                    None => return false,
                },
            }
        }
        false
    }
    /// \[NEW\] Mass of everything in a container, at any depth, with the soaked water, kg.
    pub fn contents_kg(&self, container: ItemId) -> f64 {
        self.items
            .values()
            .filter(|i| i.id != container && self.within(&i.at, container))
            .map(load_kg)
            .sum()
    }
    /// \[NEW\] Can things be put into this one: a container by its kind, or a vessel.
    pub fn is_container(it: &Item) -> bool {
        it.kind == ItemKind::Container || capacity_l(it.spec.as_str()).is_some()
    }
    /// \[NEW\] Does a thing go into a container: a whole one of at least its size class, and not into itself or into
    /// something that lies in it. The registry knows no volumes: the size class is the only measure there is.
    pub fn fits(&self, item: ItemId, container: ItemId) -> bool {
        let (Some(it), Some(c)) = (self.items.get(&item), self.items.get(&container)) else {
            return false;
        };
        item != container
            && Self::is_container(c)
            && c.state != ItemState::Broken
            && it.size <= c.size
            && self.root(&c.at).is_some()
            && !self.within(&c.at, item)
    }
    /// Mass carried, kg: sum of masses plus soaked water of wet items, with what lies in the containers on him.
    pub fn carried_kg(&self, a: ActorId) -> f64 {
        self.carried(a).into_iter().map(load_kg).sum()
    }
    fn in_hand(&self, a: ActorId, without: Option<ItemId>) -> impl Iterator<Item = &Item> {
        self.items
            .values()
            .filter(move |i| i.at.in_hand_of(a) && Some(i.id) != without)
    }
    fn hands_without(&self, a: ActorId, without: Option<ItemId>) -> u8 {
        self.in_hand(a, without)
            .map(|i| i.grips.max(1))
            .fold(0u8, u8::saturating_add)
    }
    /// Hands in use: sum of grips of items in hand; whatever is in a hand fills one.
    pub fn hands_used(&self, a: ActorId) -> u8 {
        self.hands_without(a, None)
    }
    /// \[NEW\] Why a person of these limits cannot bring a thing into his hands; None = he can. The hands bear it with
    /// what lies in it, on top of what they hold; the grips are checked apart, because a thing of two grips may weigh what
    /// both hands bear together. What he carries already adds nothing to his load.
    pub fn hold_fail(&self, actor: ActorId, item: ItemId, limits: &HoldLimits) -> Option<ItemFail> {
        let Some(it) = self.items.get(&item) else {
            return Some(ItemFail::Unknown);
        };
        let kg = load_kg(it) + self.contents_kg(item);
        let hands = self.hands_without(actor, Some(item));
        if hands.saturating_add(it.grips.max(1)) > limits.hands {
            return Some(ItemFail::CannotHold);
        }
        let held: f64 = self
            .in_hand(actor, Some(item))
            .map(|i| load_kg(i) + self.contents_kg(i.id))
            .sum();
        if !limits.can_hold(kg, held, hands) {
            return Some(ItemFail::CannotHold);
        }
        let extra = if self.holder_of(item) == Some(actor) {
            0.0
        } else {
            kg
        };
        if !limits.load_ok(self.carried_kg(actor) + extra) {
            return Some(ItemFail::TooHeavy);
        }
        None
    }
    /// Doors the person holds keys for (items with spec "key:<door id>").
    pub fn keys_of(&self, a: ActorId) -> Vec<DoorId> {
        crate::doors::keys_from_specs(self.on(a).iter().map(|i| i.spec.as_str()))
    }
    /// Items visible in a place at a light level: lying there and not hidden, plus items on people present
    /// except bagged or hidden ones; each needs lux >= its size threshold. Sorted by id.
    pub fn visible_items(&self, place: PlaceId, lux: f64, people: &[ActorId]) -> Vec<ItemId> {
        self.items
            .values()
            .filter(|i| !i.hidden && lux >= min_lux(i.size))
            .filter(|i| match &i.at {
                ItemAt::Place { holder, .. } => *holder == place,
                ItemAt::Person { slot, holder } => {
                    people.contains(holder) && *slot != PersonSlot::Bag
                }
                // nobody sees into a container
                ItemAt::In { .. } => false,
            })
            .map(|i| i.id)
            .collect()
    }

    fn move_to(&mut self, id: ItemId, to: ItemAt, actor: ActorId, out: &mut ItemOutcome) {
        if let Some(it) = self.items.get_mut(&id) {
            let from = it.at.clone();
            it.at = to.clone();
            out.moved.push(ItemMoved {
                item: id,
                from,
                to,
                actor: Some(actor),
            });
        }
    }

    fn set_owner(&mut self, id: ItemId, to: Option<ActorId>, out: &mut ItemOutcome) {
        if let Some(it) = self.items.get_mut(&id) {
            if it.owner != to {
                out.owner.push(OwnerChanged {
                    item: id,
                    from: it.owner,
                    to,
                });
                it.owner = to;
            }
        }
    }

    /// Apply an item verb (s09 3.18 item_act). The registry changes only on success.
    pub fn act(
        &mut self,
        actor: ActorId,
        item: ItemId,
        verb: &ItemVerb,
        cx: &HoldCtx,
    ) -> ItemOutcome {
        let Some(it) = self.items.get(&item).cloned() else {
            return ItemOutcome::fail(ItemFail::Unknown, "none");
        };
        let mut out = ItemOutcome {
            ok: true,
            reason: None,
            cost_key: String::new(),
            moved: vec![],
            owner: vec![],
        };
        let in_hand = it.at.in_hand_of(actor);
        let mine_slot = match &it.at {
            ItemAt::Person { slot, holder } if *holder == actor => Some(*slot),
            _ => None,
        };
        // also in a container that stands here
        let here = self.place_of(item) == Some(cx.place);
        let in_own_bag = it.at.container().is_some() && self.holder_of(item) == Some(actor);
        let hand = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: actor,
        };
        match verb {
            ItemVerb::Take { claim } => {
                out.cost_key = "take".into();
                if !(here || in_own_bag) {
                    return ItemOutcome::fail(ItemFail::NotHere, "take");
                }
                if let Some(f) = self.hold_fail(actor, item, &cx.limits) {
                    return ItemOutcome::fail(f, "take");
                }
                self.move_to(item, hand, actor, &mut out);
                if let Some(i) = self.items.get_mut(&item) {
                    i.hidden = false;
                }
                if *claim && it.owner.is_none() {
                    self.set_owner(item, Some(actor), &mut out);
                }
            }
            ItemVerb::Put { pos } | ItemVerb::Throw { pos } => {
                let key = if matches!(verb, ItemVerb::Put { .. }) {
                    "put"
                } else {
                    "throw"
                };
                out.cost_key = key.into();
                if !in_hand {
                    return ItemOutcome::fail(ItemFail::NotHeld, key);
                }
                self.move_to(
                    item,
                    ItemAt::Place {
                        slot: PlaceSlot::Place,
                        holder: cx.place,
                        pos: *pos,
                    },
                    actor,
                    &mut out,
                );
            }
            ItemVerb::Give { to } => {
                out.cost_key = "give".into();
                if *to == actor {
                    return ItemOutcome::fail(ItemFail::SelfGive, "give");
                }
                if !in_hand {
                    return ItemOutcome::fail(ItemFail::NotHeld, "give");
                }
                self.move_to(
                    item,
                    ItemAt::Person {
                        slot: PersonSlot::Hand,
                        holder: *to,
                    },
                    actor,
                    &mut out,
                );
                if it.owner == Some(actor) {
                    self.set_owner(item, Some(*to), &mut out);
                }
            }
            ItemVerb::Hide { in_bag, pos } => {
                let key = if *in_bag { "hide:bag" } else { "hide:place" };
                out.cost_key = key.into();
                if !(in_hand || mine_slot == Some(PersonSlot::Bag) || here) {
                    return ItemOutcome::fail(ItemFail::NotHeld, key);
                }
                if *in_bag {
                    if matches!(it.size, ItemSize::Large | ItemSize::Huge) {
                        return ItemOutcome::fail(ItemFail::TooBigForBag, key);
                    }
                    if mine_slot != Some(PersonSlot::Bag) {
                        if !in_hand && self.hold_fail(actor, item, &cx.limits).is_some() {
                            return ItemOutcome::fail(ItemFail::TooHeavy, key);
                        }
                        self.move_to(
                            item,
                            ItemAt::Person {
                                slot: PersonSlot::Bag,
                                holder: actor,
                            },
                            actor,
                            &mut out,
                        );
                    }
                } else if !here {
                    self.move_to(
                        item,
                        ItemAt::Place {
                            slot: PlaceSlot::Place,
                            holder: cx.place,
                            pos: *pos,
                        },
                        actor,
                        &mut out,
                    );
                }
                if let Some(i) = self.items.get_mut(&item) {
                    i.hidden = true;
                }
            }
            ItemVerb::Wear => {
                out.cost_key = "wear".into();
                if !wearable(it.kind) {
                    return ItemOutcome::fail(ItemFail::NotWearable, "wear");
                }
                if !(in_hand || mine_slot.is_some() || here) {
                    return ItemOutcome::fail(ItemFail::NotHere, "wear");
                }
                if mine_slot.is_none()
                    && !cx
                        .limits
                        .load_ok(self.carried_kg(actor) + load_kg(&it) + self.contents_kg(item))
                {
                    return ItemOutcome::fail(ItemFail::TooHeavy, "wear");
                }
                self.move_to(
                    item,
                    ItemAt::Person {
                        slot: PersonSlot::Worn,
                        holder: actor,
                    },
                    actor,
                    &mut out,
                );
            }
            ItemVerb::TakeOff => {
                out.cost_key = "take_off".into();
                if mine_slot != Some(PersonSlot::Worn) {
                    return ItemOutcome::fail(ItemFail::NotWorn, "take_off");
                }
                if let Some(f) = self.hold_fail(actor, item, &cx.limits) {
                    return ItemOutcome::fail(f, "take_off");
                }
                self.move_to(item, hand, actor, &mut out);
            }
            ItemVerb::Stow { slot } => {
                let key = format!("stow:{}", slot.key());
                out.cost_key = key.clone();
                if !matches!(
                    slot,
                    PersonSlot::Belt | PersonSlot::Sheath | PersonSlot::Bag | PersonSlot::Back
                ) {
                    return ItemOutcome::fail(ItemFail::BadSlot, &key);
                }
                if !in_hand {
                    return ItemOutcome::fail(ItemFail::NotHeld, &key);
                }
                if *slot == PersonSlot::Bag && matches!(it.size, ItemSize::Large | ItemSize::Huge) {
                    return ItemOutcome::fail(ItemFail::TooBigForBag, &key);
                }
                self.move_to(
                    item,
                    ItemAt::Person {
                        slot: *slot,
                        holder: actor,
                    },
                    actor,
                    &mut out,
                );
            }
            ItemVerb::Draw => {
                let Some(s) = mine_slot.filter(|s| {
                    matches!(
                        s,
                        PersonSlot::Belt | PersonSlot::Sheath | PersonSlot::Bag | PersonSlot::Back
                    )
                }) else {
                    return ItemOutcome::fail(ItemFail::NotStowed, "draw");
                };
                let key = format!("draw:{}", s.key());
                out.cost_key = key.clone();
                if let Some(f) = self.hold_fail(actor, item, &cx.limits) {
                    return ItemOutcome::fail(f, &key);
                }
                self.move_to(item, hand, actor, &mut out);
                if let Some(i) = self.items.get_mut(&item) {
                    i.hidden = false;
                }
            }
        }
        out
    }

    /// Search a place or a person: hidden or bagged items are candidates; 'found' (an external stealth vs
    /// attention contest) decides which; found items stop being hidden. What lies in a container there or on him is a
    /// candidate too, hidden or not. Returns (cost key, found events).
    pub fn search(
        &mut self,
        actor: ActorId,
        target: SearchTarget,
        found: &dyn Fn(ItemId) -> bool,
    ) -> (String, Vec<ItemFound>) {
        let key = match target {
            SearchTarget::Place(_) => "search:place",
            SearchTarget::Person(_) => "search:person",
        };
        let cands: Vec<ItemId> = self
            .items
            .values()
            .filter(|i| match (&i.at, target) {
                (ItemAt::Place { holder, .. }, SearchTarget::Place(p)) => *holder == p && i.hidden,
                (ItemAt::Person { slot, holder }, SearchTarget::Person(a)) => {
                    *holder == a && (i.hidden || *slot == PersonSlot::Bag)
                }
                (ItemAt::In { .. }, SearchTarget::Place(p)) => self.place_of(i.id) == Some(p),
                (ItemAt::In { .. }, SearchTarget::Person(a)) => self.holder_of(i.id) == Some(a),
                _ => false,
            })
            .map(|i| i.id)
            .collect();
        let mut out = Vec::new();
        for id in cands {
            if found(id) {
                if let Some(i) = self.items.get_mut(&id) {
                    i.hidden = false;
                }
                out.push(ItemFound { item: id, actor });
            }
        }
        (key.to_string(), out)
    }
}

// ---------------------------------------------------------------- items_phys

/// Specific heat of water, J/kgK (CRC).
pub const C_WATER: f64 = 4186.0;
/// Specific heat of ice, J/kgK (CRC).
pub const C_ICE: f64 = 2100.0;
/// Latent heat of fusion, J/kg (CRC).
pub const L_FUSION: f64 = 334_000.0;
/// Safe reheat temperature, C (USDA FSIS).
pub const REHEAT_C: f64 = 74.0;
/// Specific heat of food, J/kgK = (3.35 x 0.75 + 0.84) kJ/kgK (Siebel; ASHRAE).
pub const C_FOOD: f64 = (3.35 * 0.75 + 0.84) * 1000.0;
/// Stone (c, rho) and iron (c, rho).
pub const STONE: (f64, f64) = (790.0, 2700.0);
pub const IRON: (f64, f64) = (450.0, 7870.0);
/// Cloth surface density used for the exposed area, kg/m2.
pub const CLOTH_KG_M2: f64 = 0.25;

/// Bottom area of a pot modelled as a cylinder with h = d: d = (4V/pi)^(1/3), A = pi d^2/4 (V in m3).
pub fn pot_bottom_m2(volume_l: f64) -> f64 {
    let v = volume_l.max(0.0) / 1000.0;
    let d = math::cbrt(4.0 * v / math::PI);
    math::PI * d * d / 4.0
}

/// Surface of a lump as a sphere of mass m and density rho, m2.
pub fn lump_area_m2(mass_kg: f64, rho: f64) -> f64 {
    if !(rho > 0.0) {
        return 0.0;
    }
    let v = mass_kg.max(0.0) / rho;
    let d = math::cbrt(6.0 * v / math::PI);
    math::PI * d * d
}

/// Heat to warm a mass by dT, J = m c dT.
pub fn heat_need_j(mass_kg: f64, c: f64, dt: f64) -> f64 {
    mass_kg * c * dt
}

/// Heat to melt ice at T0 (< 0 C), J = m (c_ice (-T0) + L_f).
pub fn melt_j(mass_kg: f64, t0_c: f64) -> f64 {
    mass_kg * (C_ICE * (-t0_c).max(0.0) + L_FUSION)
}

/// Power absorbed by a vessel over a source, W = min(q A, P).
pub fn absorbed_w(flux_w_m2: f64, area_m2: f64, power_w: f64) -> f64 {
    (flux_w_m2 * area_m2).min(power_w)
}

/// Rain caught by a vessel, kg = mm/h / 3600 s A.
pub fn rain_into_kg(mm_h: f64, seconds: f64, area_m2: f64) -> f64 {
    mm_h / 3600.0 * seconds * area_m2
}

/// Sunlight absorbed by cloth, W/m2 = S 0.7^(AM^0.678) (1 - 0.75 N^3.4) 0.7, AM = 1/sin(elevation)
/// (Meinel & Meinel 1976; Kasten & Czeplak 1980). 0 with the sun down.
pub fn solar_on_cloth_w_m2(sun_w_m2: f64, elev_deg: f64, cloud: f64) -> f64 {
    if !(elev_deg > 0.0) {
        return 0.0;
    }
    let am = 1.0 / math::sin(math::to_rad(elev_deg));
    sun_w_m2.max(0.0)
        * math::powf(0.7, math::powf(am, 0.678))
        * (1.0 - 0.75 * math::powf(cloud.clamp(0.0, 1.0), 3.4))
        * 0.7
}

/// Exposed cloth area, m2 = kg / 0.25.
pub fn cloth_area_m2(kg: f64) -> f64 {
    kg.max(0.0) / CLOTH_KG_M2
}

/// Snow melted on clothing, kg = skin_c / (0.155 max(0.1, clo)) A s / L_f.
pub fn snow_melt_on_clothing_kg(skin_c: f64, clo: f64, area_m2: f64, seconds: f64) -> f64 {
    (skin_c / (0.155 * clo.max(0.1)) * area_m2 * seconds / L_FUSION).max(0.0)
}

// ---------------------------------------------------------------- timing and the search contest

impl ItemOutcome {
    /// Seconds this verb took the body `v` (s09 3.18: cost_key -> timing table; the table is
    /// `we_body::timing::item_seconds`). Failed verbs cost their key too. None for a key nobody knows
    /// (e.g. "none" of an unknown item).
    pub fn seconds(&self, v: &TimingView, p: &BodyParams) -> Option<f64> {
        item_seconds(&self.cost_key, v, p)
    }
}

/// The stealth-vs-attention contest that decides which hidden items a search finds (s09 3.18; the Python
/// `kit["stealth_vs_attention"]`). [NEW] Local resolution through we-checks dice: the searcher rolls d100
/// against `attention` (shifted by the p6 3.9 light modifier), the hider against `stealth` of the item;
/// the searcher must succeed and beat the hider on (degree, margin), as in `we_checks::resolve::opposed`
/// with active_must_succeed.
pub struct SearchContest<'a> {
    pub dice: &'a we_checks::DiceSource,
    pub key: we_checks::RollKey,
    /// Searcher target before light, 1..=99 (clamped).
    pub attention: i32,
    /// Light in the searched place, lux.
    pub lux: f64,
    /// Hider target for an item; None means nobody hid it with skill (found on the searcher's success).
    pub stealth: &'a dyn Fn(ItemId) -> Option<i32>,
    /// Net advantage of the searcher (e.g. +1 for a slow, thorough search). Clamped by the dice to +-2.
    pub advantage: i32,
}

fn clamp_target(t: i32) -> u8 {
    u8::try_from(t.clamp(1, 99)).unwrap_or(1)
}

/// One contest for one item. Deterministic in (dice, key, item).
pub fn stealth_vs_attention(c: &SearchContest<'_>, item: ItemId) -> bool {
    let k = c.key.sub(("search", item));
    let light = we_checks::resolve::light_modifier(c.lux);
    let att_t = clamp_target(c.attention + math::round_half_even(light) as i32);
    let (adv, dis) = if c.advantage >= 0 {
        (c.advantage, 0)
    } else {
        (0, -c.advantage)
    };
    let Ok(att) = we_checks::resolve::roll_d100(att_t, c.dice, &k.sub("attention"), adv, dis)
    else {
        return false;
    };
    if !att.success {
        return false;
    }
    let Some(st) = (c.stealth)(item) else {
        return true;
    };
    let Ok(hid) = we_checks::resolve::roll_d100(clamp_target(st), c.dice, &k.sub("stealth"), 0, 0)
    else {
        return true;
    };
    (att.degree.value(), att.margin) > (hid.degree.value(), hid.margin)
}

impl ItemRegistry {
    /// Search with the local contest. [NEW] Items merely bagged (not hidden) on a searched person are
    /// found without a contest: a frisk opens the bag.
    pub fn search_contested(
        &mut self,
        actor: ActorId,
        target: SearchTarget,
        c: &SearchContest<'_>,
    ) -> (String, Vec<ItemFound>) {
        let bagged_open: Vec<ItemId> = self
            .items
            .values()
            .filter(|i| !i.hidden)
            .map(|i| i.id)
            .collect();
        self.search(actor, target, &|id| {
            bagged_open.contains(&id) || stealth_vs_attention(c, id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use we_body::body::{Body, StepCtx};
    use we_body::locomotion::MoveEnv;
    use we_body::profile::{make_profile, Occupation, PopulationParams};
    use we_body::types::Wound;
    use we_checks::ids::WoundId;
    use we_contracts::scales::WoundKind;
    use we_core::id::{PersonId, WorldSeed};
    use we_core::scale::BodyPart;
    use we_core::time::Instant;

    const LIMITS: HoldLimits = HoldLimits {
        carry_kg: 30.0,
        one_hand_kg: 20.0,
        hands: 2,
    };

    /// A rested body of this age without wounds, old or new.
    fn body(age: f64) -> Body {
        let p = BodyParams::default();
        let mut prof = make_profile(
            WorldSeed(13),
            PersonId(1),
            age,
            None,
            Some(Occupation::Peasant),
            true,
            &PopulationParams::default(),
            &[],
            &p,
        )
        .unwrap();
        prof.old_wounds.clear();
        Body::new(
            ActorId::Person(PersonId(1)),
            WorldSeed(13),
            prof,
            Instant::at_minute(10_000),
            &StepCtx::default(),
            &p,
        )
        .unwrap()
    }

    /// The same body with a cut of this severity on each of the parts.
    fn cut(b: &Body, parts: &[BodyPart], severity: u8) -> Body {
        let mut hurt = b.clone();
        hurt.wounds = parts
            .iter()
            .zip(1u64..)
            .map(|(part, id)| {
                Wound::new(WoundId(id), *part, WoundKind::Cut, severity, 0.0, b.now())
            })
            .collect();
        hurt
    }

    /// What the body can hold and carry now, at place 1.
    fn hold(b: &Body) -> HoldCtx {
        HoldCtx {
            place: PlaceId(1),
            limits: b.hold_limits(
                we_core::units::G0,
                &StepCtx::default(),
                &BodyParams::default(),
            ),
        }
    }

    fn timing(b: &Body) -> TimingView {
        b.timing_view(
            0.0,
            &MoveEnv::default(),
            240.0,
            &StepCtx::default(),
            &BodyParams::default(),
        )
    }

    /// Put a thing of this mass on the floor of place 1.
    fn drop_thing(r: &mut ItemRegistry, ids: &mut IdAlloc, kind: ItemKind, kg: f64) -> ItemId {
        r.create(
            ids,
            kind,
            SpecKey::new("thing").unwrap(),
            kg,
            ItemSize::Medium,
            ItemAt::Place {
                slot: PlaceSlot::Place,
                holder: PlaceId(1),
                pos: None,
            },
            None,
        )
    }

    fn reg() -> (ItemRegistry, IdAlloc, ItemId, ItemId) {
        let mut r = ItemRegistry::new();
        let mut ids = IdAlloc::default();
        let knife = r.create(
            &mut ids,
            ItemKind::Weapon,
            SpecKey::new("knife").unwrap(),
            0.15,
            ItemSize::Small,
            ItemAt::Place {
                slot: PlaceSlot::Place,
                holder: PlaceId(1),
                pos: None,
            },
            None,
        );
        let coat = r.create(
            &mut ids,
            ItemKind::Clothing,
            SpecKey::new("coat").unwrap(),
            2.0,
            ItemSize::Large,
            ItemAt::Place {
                slot: PlaceSlot::Place,
                holder: PlaceId(1),
                pos: None,
            },
            None,
        );
        (r, ids, knife, coat)
    }

    #[test]
    fn verbs() {
        let (mut r, _, knife, coat) = reg();
        let a = ActorId::Person(PersonId(1));
        let b = ActorId::Person(PersonId(2));
        let cx = hold(&body(30.0));
        let o = r.act(a, knife, &ItemVerb::Take { claim: true }, &cx);
        assert!(o.ok && o.owner.len() == 1 && o.moved.len() == 1);
        assert_eq!(r.hands_used(a), 1);
        assert!(
            r.act(a, knife, &ItemVerb::Take { claim: false }, &cx)
                .reason
                == Some(ItemFail::NotHere)
        );
        let o = r.act(
            a,
            knife,
            &ItemVerb::Stow {
                slot: PersonSlot::Sheath,
            },
            &cx,
        );
        assert_eq!(o.cost_key, "stow:sheath");
        assert_eq!(
            r.act(a, knife, &ItemVerb::Draw, &cx).cost_key,
            "draw:sheath"
        );
        let o = r.act(a, knife, &ItemVerb::Give { to: b }, &cx);
        assert!(o.ok);
        assert_eq!(
            r.get(knife).unwrap().owner,
            Some(b),
            "ownership passes with the gift"
        );
        assert!(r.act(a, coat, &ItemVerb::Wear, &cx).ok);
        assert!((r.carried_kg(a) - 2.0).abs() < 1e-12);
        assert!(r.act(a, coat, &ItemVerb::TakeOff, &cx).ok);
        assert_eq!(
            r.act(
                a,
                coat,
                &ItemVerb::Stow {
                    slot: PersonSlot::Bag
                },
                &cx
            )
            .reason,
            Some(ItemFail::TooBigForBag)
        );
        assert!(
            r.act(
                a,
                coat,
                &ItemVerb::Hide {
                    in_bag: false,
                    pos: None
                },
                &cx
            )
            .ok
        );
        assert!(r.get(coat).unwrap().hidden);
        assert!(r
            .visible_items(PlaceId(1), 1000.0, &[a, b])
            .contains(&knife));
        assert!(!r.visible_items(PlaceId(1), 1000.0, &[a, b]).contains(&coat));
        assert!(
            !r.visible_items(PlaceId(1), 0.5, &[a, b]).contains(&knife),
            "small things need 1 lux"
        );
        let (k, f) = r.search(b, SearchTarget::Place(PlaceId(1)), &|_| true);
        assert_eq!(k, "search:place");
        assert_eq!(f.len(), 1);
        assert!(!r.get(coat).unwrap().hidden);
        assert_eq!(
            r.act(a, knife, &ItemVerb::Put { pos: None }, &cx).reason,
            Some(ItemFail::NotHeld)
        );
    }

    #[test]
    fn phys() {
        assert!((C_FOOD - 3352.5).abs() < 1e-9);
        let a = pot_bottom_m2(1.5);
        assert!(a > 0.01 && a < 0.02, "{a}");
        assert!((melt_j(1.0, -10.0) - (21_000.0 + 334_000.0)).abs() < 1e-9);
        // sunlight of the Earth, the reference of the test
        assert_eq!(solar_on_cloth_w_m2(1361.0, -5.0, 0.0), 0.0);
        assert!(
            (solar_on_cloth_w_m2(590.0, 90.0, 0.0) - 590.0 * 0.7 * 0.7).abs() < 1e-6,
            "a farther sun"
        );
        let s = solar_on_cloth_w_m2(1361.0, 90.0, 0.0);
        assert!((s - 1361.0 * 0.7 * 0.7).abs() < 1e-6);
        assert!(snow_melt_on_clothing_kg(33.0, 1.0, 1.0, 3600.0) > 0.0);
        assert!((rain_into_kg(3600.0, 1.0, 1.0) - 1.0).abs() < 1e-12);
        assert_eq!(mass_of("coin"), Some((0.007, ItemSize::Tiny)));
        assert_eq!(capacity_l("bucket"), Some(10.0));
    }

    /// REQ-SPACE-7 (DECISIONS 62): the hold check asks the limits of the body, one hand and the whole load apart.
    #[test]
    fn the_body_decides_what_is_held_and_carried() {
        let a = ActorId::Person(PersonId(1));
        let take = |limits: HoldLimits| {
            let (mut r, _, _, coat) = reg();
            r.act(
                a,
                coat,
                &ItemVerb::Take { claim: false },
                &HoldCtx {
                    place: PlaceId(1),
                    limits,
                },
            )
            .reason
        };
        assert_eq!(take(LIMITS), None);
        assert_eq!(
            take(HoldLimits { hands: 0, ..LIMITS }),
            Some(ItemFail::CannotHold)
        );
        assert_eq!(
            take(HoldLimits {
                one_hand_kg: 0.9,
                ..LIMITS
            }),
            Some(ItemFail::CannotHold),
            "2 kg in two hands of 0.9 kg each"
        );
        // worn, not held: only the whole load counts
        let wear = |limits: HoldLimits| {
            let (mut r, _, _, coat) = reg();
            r.act(
                a,
                coat,
                &ItemVerb::Wear,
                &HoldCtx {
                    place: PlaceId(1),
                    limits,
                },
            )
            .reason
        };
        assert_eq!(
            wear(HoldLimits {
                one_hand_kg: 0.9,
                ..LIMITS
            }),
            None
        );
        assert_eq!(
            wear(HoldLimits {
                carry_kg: 1.9,
                ..LIMITS
            }),
            Some(ItemFail::TooHeavy)
        );
    }

    /// REQ-SPACE-7: a real body refuses what is too heavy for its hands or its whole load, and a third thing in two hands.
    #[test]
    fn a_body_refuses_too_heavy_and_full_hands() {
        let a = ActorId::Person(PersonId(1));
        let cx = hold(&body(30.0));
        let carry = cx.limits.carry_kg;
        let take = ItemVerb::Take { claim: false };

        let (mut r, mut ids, _, _) = reg();
        let rock = drop_thing(&mut r, &mut ids, ItemKind::Misc, 1.01 * carry);
        let o = r.act(a, rock, &take, &cx);
        assert_eq!((o.ok, o.reason), (false, Some(ItemFail::CannotHold)));
        assert!(
            o.moved.is_empty() && r.on(a).is_empty(),
            "a refusal moves nothing"
        );

        // the hands could take it, the back that already bears a pack could not
        let pack = drop_thing(&mut r, &mut ids, ItemKind::Container, 0.9 * carry);
        let sack = drop_thing(&mut r, &mut ids, ItemKind::Misc, 0.2 * carry);
        assert!(r.act(a, pack, &ItemVerb::Wear, &cx).ok);
        assert_eq!(r.act(a, sack, &take, &cx).reason, Some(ItemFail::TooHeavy));

        let (mut r, mut ids, _, _) = reg();
        let things: Vec<ItemId> = (0..3)
            .map(|_| drop_thing(&mut r, &mut ids, ItemKind::Misc, 0.1))
            .collect();
        assert!(r.act(a, things[0], &take, &cx).ok && r.act(a, things[1], &take, &cx).ok);
        assert_eq!(
            r.act(a, things[2], &take, &cx).reason,
            Some(ItemFail::CannotHold),
            "both hands full"
        );
        assert!(r.act(a, things[0], &ItemVerb::Put { pos: None }, &cx).ok);
        assert!(r.act(a, things[2], &take, &cx).ok, "a hand is free again");
    }

    /// REQ-SPACE-7: a thing of two grips needs two free hands, whichever verb brings it into the hand, and
    /// both of them bear its mass.
    #[test]
    fn a_two_handed_thing_needs_both_hands() {
        let a = ActorId::Person(PersonId(1));
        let sound = body(30.0);
        let cx = hold(&sound);
        let take = ItemVerb::Take { claim: false };
        let on_me = |slot: PersonSlot| ItemAt::Person { slot, holder: a };

        let (mut r, mut ids, knife, _) = reg();
        let plank = drop_thing(&mut r, &mut ids, ItemKind::Misc, 6.0);
        let bow = drop_thing(&mut r, &mut ids, ItemKind::Weapon, 0.9);
        let shield = drop_thing(&mut r, &mut ids, ItemKind::Shield, 4.5);
        for id in [plank, bow, shield] {
            r.get_mut(id).unwrap().grips = 2;
        }
        r.get_mut(bow).unwrap().at = on_me(PersonSlot::Back);
        r.get_mut(shield).unwrap().at = on_me(PersonSlot::Worn);

        assert!(r.act(a, knife, &take, &cx).ok);
        for (id, verb) in [
            (plank, &take),
            (bow, &ItemVerb::Draw),
            (shield, &ItemVerb::TakeOff),
        ] {
            let before = r.get(id).unwrap().at.clone();
            assert_eq!(
                r.act(a, id, verb, &cx).reason,
                Some(ItemFail::CannotHold),
                "{verb:?} with a knife in one hand"
            );
            assert_eq!(r.get(id).unwrap().at, before, "a refusal moves nothing");
        }
        assert!(r.act(a, knife, &ItemVerb::Put { pos: None }, &cx).ok);
        for (id, verb) in [
            (plank, &take),
            (bow, &ItemVerb::Draw),
            (shield, &ItemVerb::TakeOff),
        ] {
            assert!(r.act(a, id, verb, &cx).ok, "{verb:?} with both hands free");
            assert_eq!(r.hands_used(a), 2);
            assert_eq!(
                r.act(a, knife, &take, &cx).reason,
                Some(ItemFail::CannotHold),
                "no hand is left"
            );
            assert!(r.act(a, id, &ItemVerb::Put { pos: None }, &cx).ok);
        }

        // one arm out: one grip is held, two are not
        let one_arm = hold(&cut(&sound, &[BodyPart::RightArm], 5));
        assert_eq!(one_arm.limits.hands, 1);
        assert_eq!(
            r.act(a, plank, &take, &one_arm).reason,
            Some(ItemFail::CannotHold),
            "one arm out"
        );
        assert!(r.act(a, knife, &take, &one_arm).ok);

        // heavier than one hand bears, not than two: the second grip helps to lift
        let (mut r, mut ids, _, _) = reg();
        let beam = drop_thing(&mut r, &mut ids, ItemKind::Misc, LIMITS.one_hand_kg + 5.0);
        r.get_mut(beam).unwrap().grips = 2;
        assert!(
            r.act(
                a,
                beam,
                &take,
                &HoldCtx {
                    place: PlaceId(1),
                    limits: LIMITS
                }
            )
            .ok
        );
    }

    /// REQ-SPACE-7: the state of the body counts: what a healthy adult takes, a hurt arm, a child, or a body
    /// without usable arms does not.
    #[test]
    fn a_hurt_or_weak_body_is_refused_what_a_healthy_one_takes() {
        let a = ActorId::Person(PersonId(1));
        let sound = body(30.0);
        let take = |b: &Body, kg: f64| {
            let (mut r, mut ids, _, _) = reg();
            let thing = drop_thing(&mut r, &mut ids, ItemKind::Misc, kg);
            r.act(a, thing, &ItemVerb::Take { claim: false }, &hold(b))
                .reason
        };
        let heavy = 0.99 * hold(&sound).limits.carry_kg;
        assert_eq!(take(&sound, heavy), None);
        assert_eq!(
            take(&cut(&sound, &[BodyPart::RightArm], 3), heavy),
            Some(ItemFail::CannotHold),
            "a hurt arm"
        );
        assert_eq!(
            take(&body(8.0), heavy),
            Some(ItemFail::CannotHold),
            "a child"
        );
        assert_eq!(
            take(
                &cut(&sound, &[BodyPart::RightArm, BodyPart::LeftArm], 5),
                0.1
            ),
            Some(ItemFail::CannotHold),
            "both arms out"
        );
        assert_eq!(
            take(&cut(&sound, &[BodyPart::RightLeg], 3), heavy),
            None,
            "a leg does not hold"
        );
    }

    /// REQ-SPACE-8: every verb from every slot. What a verb can do has seconds in the table of we-body, so a
    /// new verb or slot cannot get a key the table does not know.
    #[test]
    fn every_cost_key_has_seconds_in_the_body_table() {
        // the key of a verb that is done with a thing from this slot; no wildcard, so a new verb must be listed
        let key_of = |v: &ItemVerb, from: Option<PersonSlot>| match v {
            ItemVerb::Take { .. } => "take".to_string(),
            ItemVerb::Put { .. } => "put".to_string(),
            ItemVerb::Throw { .. } => "throw".to_string(),
            ItemVerb::Give { .. } => "give".to_string(),
            ItemVerb::Hide { in_bag: true, .. } => "hide:bag".to_string(),
            ItemVerb::Hide { in_bag: false, .. } => "hide:place".to_string(),
            ItemVerb::Wear => "wear".to_string(),
            ItemVerb::TakeOff => "take_off".to_string(),
            ItemVerb::Stow { slot } => format!("stow:{}", slot.key()),
            ItemVerb::Draw => format!("draw:{}", from.map_or("none", PersonSlot::key)),
        };
        let p = BodyParams::default();
        let sound = body(30.0);
        let (cx, v) = (hold(&sound), timing(&sound));
        let a = ActorId::Person(PersonId(1));
        let mut verbs = vec![
            ItemVerb::Take { claim: false },
            ItemVerb::Put { pos: None },
            ItemVerb::Throw { pos: None },
            ItemVerb::Give {
                to: ActorId::Person(PersonId(2)),
            },
            ItemVerb::Hide {
                in_bag: true,
                pos: None,
            },
            ItemVerb::Hide {
                in_bag: false,
                pos: None,
            },
            ItemVerb::Wear,
            ItemVerb::TakeOff,
            ItemVerb::Draw,
        ];
        verbs.extend(
            PersonSlot::ALL
                .iter()
                .map(|slot| ItemVerb::Stow { slot: *slot }),
        );
        let starts: Vec<Option<PersonSlot>> = std::iter::once(None)
            .chain(PersonSlot::ALL.iter().copied().map(Some))
            .collect();
        let mut done = BTreeSet::new();
        for verb in &verbs {
            for from in &starts {
                let mut r = ItemRegistry::new();
                let mut ids = IdAlloc::default();
                let bag = drop_thing(&mut r, &mut ids, ItemKind::Container, 0.5);
                if let Some(slot) = from {
                    r.get_mut(bag).unwrap().at = ItemAt::Person {
                        slot: *slot,
                        holder: a,
                    };
                }
                let o = r.act(a, bag, verb, &cx);
                let s = o.seconds(&v, &p);
                match o.reason {
                    None => {
                        assert_eq!(o.cost_key, key_of(verb, *from));
                        done.insert(o.cost_key.clone());
                        assert!(
                            s.is_some_and(|s| s.is_finite() && s > 0.0),
                            "{verb:?} from {from:?}: {s:?}"
                        );
                    }
                    // not an act of any body: a slot nothing is stowed in, a draw of what is not stowed
                    Some(ItemFail::BadSlot | ItemFail::NotStowed) => {
                        assert_eq!(s, None, "{verb:?} from {from:?}")
                    }
                    Some(_) => assert!(
                        s.is_some_and(|s| s.is_finite() && s > 0.0),
                        "refused {verb:?} from {from:?}: {s:?}"
                    ),
                }
            }
        }
        // 8 plain keys, 4 slots to stow in and to draw from
        assert_eq!(done.len(), 16, "{done:?}");
        let mut r = ItemRegistry::new();
        for target in [SearchTarget::Place(PlaceId(1)), SearchTarget::Person(a)] {
            let (key, _) = r.search(a, target, &|_| true);
            assert!(item_seconds(&key, &v, &p).is_some_and(|s| s > 0.0), "{key}");
        }
    }

    /// REQ-SPACE-8: hurt arms make the same verb last longer.
    #[test]
    fn hurt_arms_are_slower() {
        let p = BodyParams::default();
        let sound = body(30.0);
        let hurt = cut(&sound, &[BodyPart::LeftArm, BodyPart::RightArm], 3);
        let secs = |b: &Body| {
            let (mut r, _, knife, _) = reg();
            let o = r.act(
                ActorId::Person(PersonId(1)),
                knife,
                &ItemVerb::Take { claim: false },
                &hold(b),
            );
            assert!(o.ok, "{o:?}");
            o.seconds(&timing(b), &p).unwrap()
        };
        assert!(
            secs(&hurt) > secs(&sound),
            "{} vs {}",
            secs(&hurt),
            secs(&sound)
        );
    }

    /// REQ-SPACE-8 (DECISIONS 62): the seconds of a verb are those of the body table, for the body that does it.
    #[test]
    fn timing_table() {
        let p = BodyParams::default();
        let sound = TimingView::reference(&p);
        let numb = TimingView {
            fine_hands: 0.5,
            ..sound.clone()
        };
        let (mut r, _, knife, _) = reg();
        let a = ActorId::Person(PersonId(1));
        let cx = HoldCtx {
            place: PlaceId(1),
            limits: LIMITS,
        };
        for (verb, key, s) in [
            (ItemVerb::Take { claim: false }, "take", 1.0),
            (
                ItemVerb::Stow {
                    slot: PersonSlot::Sheath,
                },
                "stow:sheath",
                2.25,
            ),
            (ItemVerb::Draw, "draw:sheath", 1.5),
            (ItemVerb::Put { pos: None }, "put", 1.0),
        ] {
            let o = r.act(a, knife, &verb, &cx);
            assert!(o.ok, "{o:?}");
            assert_eq!((o.cost_key.as_str(), o.seconds(&sound, &p)), (key, Some(s)));
            assert_eq!(o.seconds(&numb, &p), Some(2.0 * s), "{key}: poor hands");
        }
        assert_eq!(
            r.act(a, ItemId(424_242), &ItemVerb::Draw, &cx)
                .seconds(&sound, &p),
            None,
            "no such thing, no time"
        );
    }

    /// registry-is-the-truth-for-things: hands and back by hand-made limits, with what lies in containers.
    #[test]
    fn a_container_weighs_what_lies_in_it() {
        let limits = HoldLimits {
            carry_kg: 40.0,
            one_hand_kg: 20.0,
            hands: 2,
        };
        let a = ActorId::Person(PersonId(1));
        let on_back = ItemAt::Person {
            slot: PersonSlot::Back,
            holder: a,
        };
        let (mut r, mut ids) = (ItemRegistry::new(), IdAlloc::default());
        let rock = drop_thing(&mut r, &mut ids, ItemKind::Misc, 60.0);
        let sack = drop_thing(&mut r, &mut ids, ItemKind::Misc, 30.0);
        let pack = drop_thing(&mut r, &mut ids, ItemKind::Container, 20.0);
        assert_eq!(
            r.hold_fail(a, rock, &limits),
            Some(ItemFail::CannotHold),
            "60 kg in two hands of 20 kg"
        );
        assert_eq!(r.hold_fail(a, sack, &limits), None);
        r.get_mut(pack).unwrap().at = on_back.clone();
        assert_eq!(
            r.hold_fail(a, sack, &limits),
            Some(ItemFail::TooHeavy),
            "20 kg on the back and 30 more"
        );
        assert_eq!(
            r.hold_fail(a, pack, &limits),
            None,
            "what he carries adds nothing"
        );
        assert_eq!(
            r.hold_fail(a, ItemId(424_242), &limits),
            Some(ItemFail::Unknown)
        );

        let (mut r, mut ids) = (ItemRegistry::new(), IdAlloc::default());
        let bag = drop_thing(&mut r, &mut ids, ItemKind::Container, 1.0);
        let bread = drop_thing(&mut r, &mut ids, ItemKind::Food, 0.5);
        assert!(r.fits(bread, bag));
        r.get_mut(bread).unwrap().at = ItemAt::In { container: bag };
        assert_eq!(
            (r.place_of(bread), r.holder_of(bread)),
            (Some(PlaceId(1)), None)
        );
        r.get_mut(bag).unwrap().at = on_back;
        assert_eq!((r.place_of(bread), r.holder_of(bread)), (None, Some(a)));
        assert!((r.carried_kg(a) - 1.5).abs() < 1e-12 && (r.contents_kg(bag) - 0.5).abs() < 1e-12);
        let ids_of = |v: Vec<&Item>| v.into_iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(
            (ids_of(r.on(a)), ids_of(r.carried(a)), ids_of(r.inside(bag))),
            (vec![bag], vec![bag, bread], vec![bread])
        );
        // nobody sees it, a search finds it, and he takes it out of his own bag
        assert!(!r.visible_items(PlaceId(1), 1000.0, &[a]).contains(&bread));
        assert_eq!(
            r.search(a, SearchTarget::Person(a), &|_| true)
                .1
                .iter()
                .map(|f| f.item)
                .collect::<Vec<_>>(),
            [bread]
        );
        let cx = HoldCtx {
            place: PlaceId(1),
            limits,
        };
        assert!(r.act(a, bread, &ItemVerb::Take { claim: false }, &cx).ok);
        assert!(r.get(bread).unwrap().at.in_hand_of(a) && r.contents_kg(bag) == 0.0);
    }

    #[test]
    fn a_thing_is_taken_out_of_a_chest_that_stands_here_and_not_elsewhere() {
        let a = ActorId::Person(PersonId(1));
        let (mut r, mut ids) = (ItemRegistry::new(), IdAlloc::default());
        let chest = drop_thing(&mut r, &mut ids, ItemKind::Container, 10.0);
        let coin = drop_thing(&mut r, &mut ids, ItemKind::Money, 0.01);
        r.get_mut(coin).unwrap().at = ItemAt::In { container: chest };
        assert_eq!(
            r.search(a, SearchTarget::Place(PlaceId(1)), &|_| true)
                .1
                .len(),
            1
        );
        assert!(r
            .search(a, SearchTarget::Place(PlaceId(2)), &|_| true)
            .1
            .is_empty());
        let take = ItemVerb::Take { claim: false };
        assert_eq!(
            r.act(
                a,
                coin,
                &take,
                &HoldCtx {
                    place: PlaceId(2),
                    limits: LIMITS
                }
            )
            .reason,
            Some(ItemFail::NotHere)
        );
        assert!(
            r.act(
                a,
                coin,
                &take,
                &HoldCtx {
                    place: PlaceId(1),
                    limits: LIMITS
                }
            )
            .ok
        );
    }

    #[test]
    fn containers_never_lie_in_each_other_in_a_ring() {
        let (mut r, mut ids, knife, coat) = reg();
        let a = drop_thing(&mut r, &mut ids, ItemKind::Container, 1.0);
        let b = drop_thing(&mut r, &mut ids, ItemKind::Container, 1.0);
        assert!(!r.fits(a, a) && r.fits(a, b) && r.fits(knife, a));
        assert!(!r.fits(coat, a), "too large");
        assert!(!r.fits(a, knife), "no container");
        r.get_mut(a).unwrap().at = ItemAt::In { container: b };
        assert!(!r.fits(b, a), "b holds a");
        r.get_mut(b).unwrap().state = ItemState::Broken;
        assert!(!r.fits(knife, b));
        // a ring that came in from outside ends every walk
        r.get_mut(b).unwrap().at = ItemAt::In { container: a };
        assert_eq!(
            (
                r.place_of(a),
                r.holder_of(b),
                r.root(&ItemAt::In { container: a })
            ),
            (None, None, None)
        );
        assert!((r.contents_kg(a) - 1.0).abs() < 1e-12);
        // so does a container that is gone
        r.get_mut(knife).unwrap().at = ItemAt::In {
            container: ItemId(424_242),
        };
        assert_eq!(r.place_of(knife), None);
    }

    /// A shield that needs no grip while it is worn fills a hand when it is in one.
    #[test]
    fn whatever_is_in_a_hand_fills_it() {
        let a = ActorId::Person(PersonId(1));
        let (mut r, mut ids) = (ItemRegistry::new(), IdAlloc::default());
        let mail = drop_thing(&mut r, &mut ids, ItemKind::Armor, 10.0);
        r.get_mut(mail).unwrap().grips = 0;
        r.get_mut(mail).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: a,
        };
        assert_eq!(r.hands_used(a), 1);
    }

    #[test]
    fn contested_search() {
        use we_checks::{DiceScope, DiceSource, RollKey};
        use we_core::id::WorldSeed;
        let run = |seed: u64, attention: i32, stealth: i32, lux: f64| -> usize {
            let mut r = ItemRegistry::new();
            let mut ids = IdAlloc::default();
            for _ in 0..40 {
                let id = r.create(
                    &mut ids,
                    ItemKind::Weapon,
                    SpecKey::new("knife").unwrap(),
                    0.15,
                    ItemSize::Small,
                    ItemAt::Place {
                        slot: PlaceSlot::Place,
                        holder: PlaceId(1),
                        pos: None,
                    },
                    None,
                );
                r.get_mut(id).unwrap().hidden = true;
            }
            let dice = DiceSource::new(WorldSeed(seed), DiceScope::Act);
            let st = move |_: ItemId| Some(stealth);
            let c = SearchContest {
                dice: &dice,
                key: RollKey::new("t"),
                attention,
                lux,
                stealth: &st,
                advantage: 0,
            };
            r.search_contested(
                ActorId::Person(PersonId(9)),
                SearchTarget::Place(PlaceId(1)),
                &c,
            )
            .1
            .len()
        };
        assert_eq!(
            run(7, 60, 40, 500.0),
            run(7, 60, 40, 500.0),
            "same seed, same finds"
        );
        let good = run(7, 90, 10, 500.0);
        let bad = run(7, 20, 90, 500.0);
        assert!(good > bad, "{good} vs {bad}");
        assert!(
            run(7, 60, 30, 0.0) <= run(7, 60, 30, 500.0),
            "darkness hides"
        );
        // a bagged but not hidden item on a person is found by any frisk
        let mut r = ItemRegistry::new();
        let mut ids = IdAlloc::default();
        let p = ActorId::Person(PersonId(2));
        r.create(
            &mut ids,
            ItemKind::Weapon,
            SpecKey::new("knife").unwrap(),
            0.15,
            ItemSize::Small,
            ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: p,
            },
            None,
        );
        let dice = DiceSource::new(WorldSeed(1), DiceScope::Act);
        let st = |_: ItemId| Some(99);
        let c = SearchContest {
            dice: &dice,
            key: RollKey::new("t"),
            attention: 1,
            lux: 0.0,
            stealth: &st,
            advantage: 0,
        };
        assert_eq!(
            r.search_contested(ActorId::Person(PersonId(9)), SearchTarget::Person(p), &c)
                .1
                .len(),
            1
        );
    }
}
