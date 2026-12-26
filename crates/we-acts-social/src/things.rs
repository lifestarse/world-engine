//! Family things and exchange (s13 6): handling things (take, put, open, lock, hide, search, tie, break,
//! pack, weigh, find ...) and exchange between people (give, gift, lend, borrow, return, buy, sell, haggle,
//! pay, steal, appropriate, share, barter). Operates on item records, doors, person counters, the
//! obligations ledger and the exchange rules, all read from immutable facts; the result is a typed
//! effect journal.
//!
//! Fixes of the Python version (s13 11): every declared precondition is judged (seller_agrees,
//! buyer_agrees, buyer_cash, own, not_tied, light_or_touch, seen); barter, buy and sell ask the
//! counter-party ([NEW] consent decision); the check never mutates the frame (the manner it picks is
//! returned in the check); the steal contest is a mandatory port (Physics).

use crate::common::*;
use crate::knowledge::{bucket, Estimate, KGrade, Scale};
use crate::violence::keyed_enum;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::{DoorId, GoodId};
use we_contracts::ports::{BodyTiming, TimedAct};
use we_contracts::scales::{DoorState, ItemKind, ItemSize, MemorySource, RefuseReason, TargetKind};
use we_core::id::{ActorId, ItemId, PlaceId};
use we_core::scale::{Degree, Difficulty, SkillId};

pub const FAMILY: &str = "things_exchange";

// ---------------------------------------------------------------------------------------------
// Constants (properties.json, s13 6.2)
// ---------------------------------------------------------------------------------------------

/// Patients this heavy switch the MET to lifting, kg.
pub const HEAVY_KG: f64 = 15.0;
/// Haggling opens at 1.2-2x the fair price and the deal lands near it [reference]: floor and markup.
pub const FLOOR_SHARE: f64 = 0.85;
pub const OPEN_MARKUP: f64 = 0.5;
/// Daily price spread.
pub const DAILY_SPREAD: f64 = 0.03;
/// Haggle rounds.
pub const ROUNDS: u32 = 3;
/// Loan due, minutes (7 days).
pub const LOAN_DUE_MIN: i64 = 10080;
pub const SHARE_MIN_EACH: u32 = 1;
/// The persuasion ground of haggle round `n` (0-based): benefit, weight round(0.3 + 0.2 n, 1)
/// (s13 6.3.2; the same ground as we_mind person.exchange.haggle).
pub fn haggle_ground(n: u32) -> we_checks::social::Ground {
    we_checks::social::Ground {
        kind: we_checks::social::GroundKind::Benefit,
        id: we_checks::ids::GroundId::named(&format!("haggle.benefit.{n}")),
        weight: we_core::math::round_to(0.3 + 0.2 * f64::from(n), 1),
    }
}
/// Lock picking time, s.
pub const PICK_S: f64 = 90.0;
/// Mass of one coin and one counted good, kg [unverified].
pub const COIN_KG: f64 = 0.005;
pub const GOOD_KG: f64 = 1.0;

/// Size rank (unknown -> 1).
pub fn size_rank(s: Option<ItemSize>) -> i32 {
    match s {
        Some(ItemSize::Tiny) => 0,
        Some(ItemSize::Small) | None => 1,
        Some(ItemSize::Medium) => 2,
        Some(ItemSize::Large) => 3,
        Some(ItemSize::Huge) => 4,
    }
}

/// Break difficulty by item kind.
pub fn break_difficulty(k: ItemKind) -> Difficulty {
    match k {
        ItemKind::Food | ItemKind::Text => Difficulty::Routine,
        ItemKind::Light => Difficulty::Easy,
        ItemKind::Clothing | ItemKind::Container | ItemKind::Misc | ItemKind::Float => Difficulty::Average,
        ItemKind::Rope | ItemKind::Tool | ItemKind::Weapon => Difficulty::Hard,
        ItemKind::Shield => Difficulty::VeryHard,
        ItemKind::Money | ItemKind::Armor => Difficulty::Extreme,
    }
}

/// Break difficulty overrides by spec.
pub fn break_spec(spec: &str) -> Option<Difficulty> {
    Some(match spec {
        "mug" | "note" | "letter" => Difficulty::Routine,
        "phone" => Difficulty::Easy,
        "key" | "knife" | "pot" => Difficulty::VeryHard,
        "coin" => Difficulty::Extreme,
        _ => return None,
    })
}

/// Size steps of breaking.
pub fn size_steps(s: Option<ItemSize>) -> i32 {
    size_rank(s) - 1
}

/// Container specs by spec name (properties.json container table; in Rust they belong on the item
/// definition, this is the fallback).
pub fn container_spec(spec: &str) -> ContainerSpec {
    let c = |holds, openable, lockable, starts_open| ContainerSpec { holds, openable, lockable, starts_open };
    use ItemSize as S;
    match spec {
        "chest" => c(S::Medium, true, true, false),
        "casket" | "jewel_box" => c(S::Small, true, true, false),
        "crate" | "barrel" => c(S::Medium, true, false, false),
        "wardrobe" => c(S::Large, true, true, false),
        "basket" => c(S::Medium, false, false, true),
        "sack" => c(S::Medium, true, false, true),
        "satchel" => c(S::Small, true, false, true),
        "purse" | "mug" => c(S::Tiny, spec == "purse", false, true),
        "pot" => c(S::Small, false, false, true),
        _ => c(S::Small, true, false, true),
    }
}

/// Trace fade minutes (inside / outside / wet).
pub fn trace_fade(kind: &str, inside: bool, wet: bool) -> f64 {
    let row = match kind {
        "debris" => [43200.0, 10080.0, 4320.0],
        "disorder" => [4320.0, 720.0, 360.0],
        "lock_scratches" => [129600.0, 43200.0, 20160.0],
        _ => [43200.0, 4320.0, 2880.0], // rope_bits
    };
    if wet {
        row[2]
    } else if inside {
        row[0]
    } else {
        row[1]
    }
}

// ---------------------------------------------------------------------------------------------
// Data model (s13 6.1)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// The 31 classes.
    XCls { Take => "take", Put => "put", PutIn => "put_in", TakeOut => "take_out", Open => "open", Close => "close", Lock => "lock",
        Unlock => "unlock", Hide => "hide", Search => "search", Tie => "tie", Untie => "untie", Break => "break", Discard => "discard",
        Pack => "pack", Unpack => "unpack", Weigh => "weigh", Give => "give", Gift => "gift", Lend => "lend", Borrow => "borrow",
        Return => "return", Buy => "buy", Sell => "sell", Haggle => "haggle", Pay => "pay", Steal => "steal", Find => "find",
        Appropriate => "appropriate", Share => "share", Barter => "barter" });

keyed_enum!(
    /// Preconditions (all judged; s13 11 bug 1).
    XPre { Grasp => "grasp", Hands2 => "hands2", Fine => "fine", Speech => "speech", Trade => "trade", Reach => "reach",
        ReachOrHand => "reach_or_hand", Holdable => "holdable", NotInOthersHands => "not_in_others_hands", ContainerOpen => "container_open",
        InHand => "in_hand", ReachDest => "reach_dest", Fits => "fits", InContainer => "in_container", Openable => "openable",
        NotLocked => "not_locked", IsOpen => "is_open", Lockable => "lockable", IsClosed => "is_closed", KeyOrInside => "key_or_inside",
        IsLocked => "is_locked", KeyOrPick => "key_or_pick", HideSpot => "hide_spot", LightOrTouch => "light_or_touch", Rope => "rope",
        IsTied => "is_tied", NotTied => "not_tied", NotBroken => "not_broken", LiftableOrScales => "liftable_or_scales", Have => "have",
        Own => "own", RecipientHere => "recipient_here", RecipientCanTake => "recipient_can_take", SourceHere => "source_here",
        PriceKnown => "price_known", CashEnough => "cash_enough", SellerHas => "seller_has", SellerAgrees => "seller_agrees",
        BuyerCash => "buyer_cash", BuyerAgrees => "buyer_agrees", AmountKnown => "amount_known", Foreign => "foreign",
        Pocketable => "pocketable", ForeignOrLost => "foreign_or_lost", Divisible => "divisible", OtherHas => "other_has", Seen => "seen" });

/// How a container is built.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerSpec {
    pub holds: ItemSize,
    pub openable: bool,
    pub lockable: bool,
    pub starts_open: bool,
}

/// Item slots.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Hand,
    Belt,
    Sheath,
    Bag,
    Worn,
    Back,
    Place,
    Transport,
    /// Inside a container item.
    In,
}

impl Slot {
    pub fn key(self) -> &'static str {
        match self {
            Slot::Hand => "hand",
            Slot::Belt => "belt",
            Slot::Sheath => "sheath",
            Slot::Bag => "bag",
            Slot::Worn => "worn",
            Slot::Back => "back",
            Slot::Place => "place",
            Slot::Transport => "transport",
            Slot::In => "in",
        }
    }
}

/// An item record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XItem {
    pub spec: String,
    pub kind: ItemKind,
    pub slot: Slot,
    /// Holder: a person, a place, or a container item.
    pub holder: Ent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<ItemSize>,
    pub mass_kg: f64,
    #[serde(default = "one")]
    pub grips: u8,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub broken: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<ContainerSpec>,
    /// Item tags: rope, blade, scales, tool...
    #[serde(default)]
    pub tags: BTreeSet<String>,
    /// The lock this key opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_for: Option<Ent>,
}

fn one() -> u8 {
    1
}

impl XItem {
    pub fn new(spec: &str, kind: ItemKind, slot: Slot, holder: Ent, mass_kg: f64) -> XItem {
        XItem { spec: spec.to_string(), kind, slot, holder, owner: None, size: Some(ItemSize::Small), mass_kg, grips: 1, hidden: false, broken: false, container: None, tags: BTreeSet::new(), key_for: None }
    }
    #[must_use]
    pub fn tag(mut self, t: &str) -> XItem {
        self.tags.insert(t.to_string());
        self
    }
    #[must_use]
    pub fn owned(mut self, o: ActorId) -> XItem {
        self.owner = Some(o);
        self
    }
    #[must_use]
    pub fn sized(mut self, s: ItemSize) -> XItem {
        self.size = Some(s);
        self
    }
    #[must_use]
    pub fn as_container(mut self) -> XItem {
        self.container = Some(container_spec(&self.spec));
        self.kind = ItemKind::Container;
        self
    }
    fn is_container(&self) -> bool {
        self.container.is_some() || self.kind == ItemKind::Container
    }
}

/// A tie on an entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tie {
    pub rope: ItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Ent>,
    /// 1..3.
    pub knot: u8,
    pub by: ActorId,
}

/// The exchange store as facts ([NEW] owned by the world: open/locked/contents/tied on the item
/// component, deals on the market ledger, stolen on provenance, known on the agent's memory).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct XStore {
    #[serde(default)]
    pub open: BTreeMap<ItemId, bool>,
    #[serde(default)]
    pub locked: BTreeMap<ItemId, bool>,
    #[serde(default)]
    pub contents: BTreeMap<ItemId, BTreeSet<ItemId>>,
    #[serde(default)]
    pub tied: BTreeMap<ItemId, Tie>,
    /// Agreed prices by (buyer, other, good).
    #[serde(default)]
    pub deals: BTreeMap<(ActorId, ActorId, String), u32>,
    #[serde(default)]
    pub known: BTreeSet<ItemId>,
}

/// A door as the actor knows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XDoor {
    pub state: DoorState,
    /// The actor is on the inside (bolt).
    #[serde(default)]
    pub inside: bool,
    #[serde(default)]
    pub lockable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ActorId>,
}

/// An open debt (obligations ledger).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Debt {
    pub debtor: ActorId,
    pub creditor: ActorId,
    /// None = cash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub good: Option<String>,
    pub amount: u32,
}

/// What a person can hold: (max kg in hands, grips).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoldCap {
    pub max_kg: f64,
    pub grips: u8,
}

/// [NEW] How a counter-party answers an exchange: an agent (its controller answers a proposal later)
/// or the utility rule accept iff value_received >= value_given x (1 - generosity).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Party {
    #[serde(default)]
    pub agent: bool,
    /// 0..1 generosity from the tie toward the actor.
    #[serde(default)]
    pub generosity: f64,
    /// Haggling / trading skill 0..100.
    #[serde(default)]
    pub trade_skill: u8,
    /// Trust toward the actor -100..100.
    #[serde(default)]
    pub trust: i32,
}

impl Default for Party {
    fn default() -> Self {
        Party { agent: false, generosity: 0.0, trade_skill: 30, trust: 0 }
    }
}

/// Species capabilities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XSpecies {
    pub hands: u8,
    #[serde(default)]
    pub mouth: bool,
    #[serde(default = "yes")]
    pub fine: bool,
    #[serde(default = "yes")]
    pub speech: bool,
    #[serde(default = "yes")]
    pub trade: bool,
}

fn yes() -> bool {
    true
}

/// A watcher who may notice covert acts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Watcher {
    pub id: ActorId,
    pub sees: bool,
}

/// Things and exchange facts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XFacts {
    pub actor: ActorId,
    pub species: XSpecies,
    pub awake: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lux: Option<f64>,
    #[serde(default)]
    pub inside: bool,
    #[serde(default)]
    pub wet: bool,
    pub items: BTreeMap<ItemId, XItem>,
    #[serde(default)]
    pub visible: BTreeSet<ItemId>,
    #[serde(default)]
    pub known: BTreeSet<ItemId>,
    #[serde(default)]
    pub present: Vec<ActorId>,
    #[serde(default)]
    pub asleep: BTreeSet<ActorId>,
    /// Counted goods by person.
    #[serde(default)]
    pub things: BTreeMap<ActorId, BTreeMap<String, u32>>,
    #[serde(default)]
    pub cash: BTreeMap<ActorId, u32>,
    #[serde(default)]
    pub doors: BTreeMap<DoorId, XDoor>,
    #[serde(default)]
    pub keys: BTreeSet<DoorId>,
    #[serde(default)]
    pub store: XStore,
    /// Settlement prices by good / spec.
    #[serde(default)]
    pub prices: BTreeMap<String, u32>,
    #[serde(default)]
    pub debts: Vec<Debt>,
    pub minute: i64,
    /// Body slowness multiplier (>= 1) of the work with base seconds of its own. The seconds in `timing`
    /// hold the body already and are not multiplied (DECISIONS 64).
    #[serde(default = "onef")]
    pub manual: f64,
    #[serde(default)]
    pub hold: BTreeMap<ActorId, HoldCap>,
    #[serde(default)]
    pub parties: BTreeMap<ActorId, Party>,
    #[serde(default)]
    pub rent_place: bool,
    #[serde(default)]
    pub present_sellers: bool,
    #[serde(default)]
    pub watchers: Vec<Watcher>,
    /// Actor's trade skill 0..100 (price band edge).
    #[serde(default)]
    pub trade_skill: u8,
    /// Seconds of the door acts for the actor's body by `timing_key`, from `timing`. An act that is missing
    /// is one the body cannot do or nobody timed: its cost is a Gap.
    #[serde(default)]
    pub timing: BTreeMap<String, f64>,
}

fn onef() -> f64 {
    1.0
}

/// `XFacts::timing` of the body of `who`, answered by the body timing port.
pub fn timing(port: &dyn BodyTiming, who: ActorId) -> BTreeMap<String, f64> {
    [TimedAct::DoorOpen, TimedAct::DoorClose, TimedAct::KeyInLock, TimedAct::Bolt].into_iter().filter_map(|act| Some((timing_key(act).to_string(), port.action_seconds(who, act)?))).collect()
}

impl XFacts {
    pub fn new(actor: ActorId) -> XFacts {
        XFacts {
            actor,
            species: XSpecies { hands: 2, mouth: true, fine: true, speech: true, trade: true },
            awake: true,
            place: None,
            lux: Some(500.0),
            inside: true,
            wet: false,
            items: BTreeMap::new(),
            visible: BTreeSet::new(),
            known: BTreeSet::new(),
            present: Vec::new(),
            asleep: BTreeSet::new(),
            things: BTreeMap::new(),
            cash: BTreeMap::new(),
            doors: BTreeMap::new(),
            keys: BTreeSet::new(),
            store: XStore::default(),
            prices: BTreeMap::new(),
            debts: Vec::new(),
            minute: 0,
            manual: 1.0,
            hold: BTreeMap::new(),
            parties: BTreeMap::new(),
            rent_place: false,
            present_sellers: false,
            watchers: Vec::new(),
            trade_skill: 30,
            timing: BTreeMap::new(),
        }
    }
    /// Add an item, visible.
    pub fn with(mut self, id: ItemId, it: XItem) -> XFacts {
        self.visible.insert(id);
        self.items.insert(id, it);
        self
    }
    fn carried(&self, i: ItemId) -> bool {
        self.items.get(&i).is_some_and(|it| self.on_person(it, self.actor))
    }
    /// The item is on a person (directly or in a container on them).
    fn on_person(&self, it: &XItem, who: ActorId) -> bool {
        match &it.holder {
            Ent::Actor(a) => *a == who,
            Ent::Item(c) => self.items.get(c).is_some_and(|ci| ci.slot != Slot::Place && self.on_person(ci, who)),
            _ => false,
        }
    }
    fn holder_person(&self, it: &XItem) -> Option<ActorId> {
        match &it.holder {
            Ent::Actor(a) => Some(*a),
            Ent::Item(c) => self.items.get(c).and_then(|ci| self.holder_person(ci)),
            _ => None,
        }
    }
    fn is_open(&self, c: ItemId) -> bool {
        self.store.open.get(&c).copied().unwrap_or_else(|| self.items.get(&c).and_then(|i| i.container).is_none_or(|s| s.starts_open))
    }
    fn is_locked(&self, c: ItemId) -> bool {
        self.store.locked.get(&c).copied().unwrap_or(false)
    }
    fn knows(&self, i: ItemId) -> bool {
        self.visible.contains(&i) || self.known.contains(&i) || self.store.known.contains(&i) || self.carried(i)
    }
    fn mine(&self, it: &XItem) -> bool {
        it.owner.is_none_or(|o| o == self.actor)
    }
    fn cash_of(&self, a: ActorId) -> u32 {
        self.cash.get(&a).copied().unwrap_or(0)
    }
    fn good_of(&self, a: ActorId, g: &str) -> u32 {
        self.things.get(&a).and_then(|m| m.get(g)).copied().unwrap_or(0)
    }
    fn held_mass(&self, a: ActorId) -> (f64, u8) {
        self.items.values().filter(|it| it.slot == Slot::Hand && it.holder == Ent::Actor(a)).fold((0.0, 0), |(m, g), it| (m + it.mass_kg, g + it.grips))
    }
    /// Can a person take this into the hands (body.can_hold)?
    fn can_hold(&self, a: ActorId, it: &XItem) -> bool {
        let cap = self.hold.get(&a).copied().unwrap_or(HoldCap { max_kg: 25.0, grips: if a == self.actor { self.species.hands.max(u8::from(self.species.mouth)) } else { 2 } });
        let (m, g) = self.held_mass(a);
        m + it.mass_kg <= cap.max_kg && g + it.grips <= cap.grips
    }
    fn contents_of(&self, c: ItemId) -> Vec<ItemId> {
        let mut v: BTreeSet<ItemId> = self.store.contents.get(&c).cloned().unwrap_or_default();
        v.extend(self.items.iter().filter(|(_, it)| it.holder == Ent::Item(c)).map(|(id, _)| *id));
        v.into_iter().collect()
    }
}

/// Entities of the frame.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XEnt {
    Item(ItemId),
    Door(DoorId),
    Person(ActorId),
    /// A counted good ("grain", "soap").
    Counted(GoodId),
    Cash,
    /// The actor's own bag.
    OwnBag,
    Place(PlaceId),
}

impl XEnt {
    pub fn ent(&self, x: &XFacts) -> Ent {
        match self {
            XEnt::Item(i) => Ent::Item(*i),
            XEnt::Door(d) => Ent::Door(*d),
            XEnt::Person(a) => Ent::Actor(*a),
            XEnt::Counted(g) => Ent::Good(g.clone()),
            XEnt::Cash => Ent::Good(cash_good()),
            XEnt::OwnBag => Ent::Actor(x.actor),
            XEnt::Place(p) => Ent::Place(*p),
        }
    }
}

#[allow(clippy::expect_used)]
fn cash_good() -> GoodId {
    GoodId::new("cash").expect("valid key")
}

/// Manner of an exchange act.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XManner {
    Pick,
    Cut,
    Loud,
    Consent,
    Memory,
}

/// A frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XFrame {
    pub cls: XCls,
    pub actor: ActorId,
    #[serde(default)]
    pub patient: Vec<XEnt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<XEnt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<XEnt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<XEnt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<XEnt>,
    #[serde(default)]
    pub recipient: Vec<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manner: Option<XManner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<u32>,
}

impl XFrame {
    pub fn new(cls: XCls, actor: ActorId) -> XFrame {
        XFrame { cls, actor, patient: Vec::new(), instrument: None, material: None, source: None, destination: None, recipient: Vec::new(), manner: None, amount: None }
    }
    #[must_use]
    pub fn p(mut self, e: XEnt) -> XFrame {
        self.patient.push(e);
        self
    }
    #[must_use]
    pub fn to(mut self, a: ActorId) -> XFrame {
        self.recipient.push(a);
        self
    }
    #[must_use]
    pub fn dest(mut self, e: XEnt) -> XFrame {
        self.destination = Some(e);
        self
    }
    #[must_use]
    pub fn src(mut self, e: XEnt) -> XFrame {
        self.source = Some(e);
        self
    }
    #[must_use]
    pub fn amount(mut self, n: u32) -> XFrame {
        self.amount = Some(n);
        self
    }
    fn items(&self) -> Vec<ItemId> {
        self.patient.iter().filter_map(|e| if let XEnt::Item(i) = e { Some(*i) } else { None }).collect()
    }
}

/// One class of the table.
#[derive(Clone, Debug, PartialEq)]
pub struct XClass {
    pub cls: XCls,
    pub pre: &'static [XPre],
    /// Base seconds; not used by a class with `timing`.
    pub base_s: f64,
    /// The act of the body whose seconds the class takes.
    pub timing: Option<TimedAct>,
    pub met: Met,
    pub per_item: bool,
    /// Needs a patient.
    pub need_patient: bool,
    pub sense: &'static str,
}

/// The class table (classes.json).
pub fn class(cls: XCls) -> XClass {
    use XCls as C;
    use XPre as P;
    let k = |pre: &'static [XPre], base_s: f64, met: Met, sense: &'static str| XClass { cls, pre, base_s, timing: None, met, per_item: false, need_patient: true, sense };
    let mut c = match cls {
        C::Take => k(&[P::Grasp, P::Seen, P::Reach, P::Holdable, P::NotInOthersHands, P::ContainerOpen], 1.0, Met::Hands, "sight"),
        C::Put => k(&[P::InHand], 1.0, Met::Hands, "quiet"),
        C::PutIn => k(&[P::Grasp, P::InHand, P::ReachDest, P::ContainerOpen, P::Fits], 2.0, Met::Hands, "quiet"),
        C::TakeOut => k(&[P::Grasp, P::Reach, P::ContainerOpen, P::Holdable, P::InContainer], 2.0, Met::Hands, "quiet"),
        C::Open => k(&[P::Grasp, P::Reach, P::Openable, P::NotLocked], 0.0, Met::Hands, "quiet"),
        C::Close => k(&[P::Grasp, P::Reach, P::Openable, P::IsOpen], 0.0, Met::Hands, "quiet"),
        C::Lock => k(&[P::Fine, P::Reach, P::Lockable, P::IsClosed, P::KeyOrInside], 0.0, Met::Hands, "quiet"),
        C::Unlock => k(&[P::Fine, P::Reach, P::Lockable, P::IsLocked, P::KeyOrPick], 0.0, Met::Hands, "quiet"),
        C::Hide => k(&[P::Grasp, P::ReachOrHand, P::HideSpot], 4.0, Met::Hands, "covert"),
        C::Search => k(&[P::LightOrTouch], 60.0, Met::Hands, "quiet"),
        C::Tie => k(&[P::Hands2, P::Fine, P::Reach, P::Rope], 20.0, Met::Hands, ""),
        C::Untie => k(&[P::Hands2, P::Fine, P::Reach, P::IsTied], 15.0, Met::Hands, ""),
        C::Break => k(&[P::Grasp, P::Reach, P::NotBroken], 5.0, Met::Lifting, "loud"),
        C::Discard => k(&[P::InHand], 1.0, Met::Hands, "quiet"),
        C::Pack => k(&[P::Hands2, P::Reach, P::ContainerOpen, P::Fits], 6.0, Met::Hands, "quiet"),
        C::Unpack => k(&[P::Hands2, P::Reach, P::NotLocked, P::NotTied], 4.0, Met::Hands, "quiet"),
        C::Weigh => k(&[P::Grasp, P::Reach, P::LiftableOrScales], 3.0, Met::Hands, ""),
        C::Give => k(&[P::Grasp, P::Have, P::RecipientHere, P::RecipientCanTake], 1.5, Met::Hands, ""),
        C::Gift => k(&[P::Grasp, P::Have, P::Own, P::RecipientHere, P::RecipientCanTake], 1.5, Met::Hands, ""),
        C::Lend => k(&[P::Grasp, P::Have, P::Own, P::RecipientHere, P::RecipientCanTake], 10.0, Met::Stand, ""),
        C::Borrow => k(&[P::Speech, P::SourceHere], 30.0, Met::Stand, "speech"),
        C::Return => k(&[P::Grasp, P::Have, P::RecipientHere, P::RecipientCanTake], 1.5, Met::Hands, ""),
        C::Buy => k(&[P::Trade, P::SourceHere, P::PriceKnown, P::CashEnough, P::SellerHas, P::SellerAgrees], 60.0, Met::Stand, "speech"),
        C::Sell => k(&[P::Trade, P::Have, P::RecipientHere, P::PriceKnown, P::BuyerCash, P::BuyerAgrees], 60.0, Met::Stand, "speech"),
        C::Haggle => k(&[P::Speech, P::Trade, P::RecipientHere, P::PriceKnown], 40.0, Met::Stand, "speech"),
        C::Pay => k(&[P::Grasp, P::Trade, P::RecipientHere, P::CashEnough, P::AmountKnown], 10.0, Met::Hands, "quiet"),
        C::Steal => k(&[P::Grasp, P::Fine, P::Reach, P::Foreign, P::Pocketable, P::ContainerOpen], 2.0, Met::Hands, "covert"),
        C::Find => k(&[P::LightOrTouch], 30.0, Met::Hands, "quiet"),
        C::Appropriate => k(&[P::Grasp, P::ReachOrHand, P::ForeignOrLost], 3.0, Met::Hands, "covert"),
        C::Share => k(&[P::Grasp, P::Have, P::RecipientHere, P::Divisible], 5.0, Met::Hands, "speech"),
        C::Barter => k(&[P::Grasp, P::Trade, P::Have, P::RecipientHere, P::OtherHas, P::BuyerAgrees], 60.0, Met::Stand, "speech"),
    };
    c.timing = match cls {
        C::Open => Some(TimedAct::DoorOpen),
        C::Close => Some(TimedAct::DoorClose),
        C::Lock | C::Unlock => Some(TimedAct::KeyInLock),
        _ => None,
    };
    c.per_item = matches!(cls, C::Pack | C::Unpack | C::Haggle | C::Share);
    c.need_patient = !matches!(cls, C::Search | C::Find | C::Pay | C::Borrow);
    c
}

// ---------------------------------------------------------------------------------------------
// Judge (s13 6.3.1)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Refusal reasons (stable dotted keys).
    XReason { Unknown => "frame.unknown", NoPatient => "frame.no_patient", WrongPatient => "frame.wrong_patient", NoDestination => "frame.no_destination",
        WrongDestination => "frame.wrong_destination", NoRecipient => "frame.no_recipient", NoPerson => "frame.no_person",
        SelfTarget => "frame.self", Whose => "frame.whose", Unseen => "sense.unseen", NoSuch => "world.no_such", Asleep => "body.asleep",
        NoGrasp => "species.no_grasp", NoHands => "species.no_hands", NoFine => "species.no_fine", NoSpeech => "species.no_speech",
        NoTrade => "species.no_trade", OutOfReach => "place.out_of_reach", CannotHold => "body.cannot_hold", TooBigForMouth => "body.too_big_for_mouth",
        InOthersHands => "thing.in_others_hands", Locked => "thing.locked", NotInHand => "thing.not_in_hand", DoesNotFit => "thing.does_not_fit",
        NotContainer => "thing.not_container", NotInside => "thing.not_inside", NotOpenable => "thing.not_openable", AlreadyClosed => "thing.already_closed",
        AlreadyOpen => "thing.already_open", NoLock => "thing.no_lock", AlreadyLocked => "thing.already_locked", NoKey => "thing.no_key",
        NotLocked => "thing.not_locked", TooBigToHide => "thing.too_big_to_hide", NoRope => "thing.no_rope", NotTied => "thing.not_tied",
        Tied => "thing.tied", AlreadyBroken => "thing.already_broken", CannotLift => "body.cannot_lift", NotEnough => "money.not_enough",
        NotHave => "thing.not_have", NotHere => "person.not_here", CannotTake => "person.cannot_take", HandsFull => "person.hands_full",
        NoPrice => "trade.no_price", HowMuch => "money.how_much", SellerHasNone => "trade.seller_has_none", OtherHasNone => "trade.other_has_none",
        Refused => "trade.refused", BuyerPoor => "trade.buyer_poor", AlreadyYours => "thing.already_yours", TooBig => "thing.too_big",
        Indivisible => "thing.indivisible", NotOwn => "thing.not_own", Dark => "place.dark", Pending => "trade.pending" });

impl ReasonKey for XReason {
    fn key(&self) -> &'static str {
        XReason::key(*self)
    }
    fn coarse(&self) -> RefuseReason {
        use XReason as R;
        match self {
            R::Unknown | R::NoPerson | R::SelfTarget | R::Whose | R::Pending => RefuseReason::Unclear,
            R::Unseen => RefuseReason::ThingNotSeen,
            R::NoSuch | R::NoPatient | R::NoDestination | R::NoRecipient | R::NotHere | R::SellerHasNone | R::OtherHasNone | R::NotHave => RefuseReason::ThingNone,
            R::Asleep => RefuseReason::BodyDown,
            R::NoGrasp | R::NoHands | R::NoFine | R::NoSpeech | R::NoTrade => RefuseReason::SpeciesCannot,
            R::OutOfReach => RefuseReason::ThingNoReach,
            R::CannotHold | R::TooBigForMouth | R::CannotLift => RefuseReason::BodyWeak,
            R::NotInHand => RefuseReason::ThingNotHeld,
            R::NoKey | R::NoRope => RefuseReason::ThingNoTool,
            R::Dark => RefuseReason::PlaceDark,
            _ => RefuseReason::ThingUnfit,
        }
    }
}

/// The check an act rolls (with the manner the judge chose; s13 11 bug 2: the frame is not mutated).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XCheck {
    pub spec: CheckSpec,
    /// Contest against the watchers (stealth versus attention).
    #[serde(default)]
    pub contest: bool,
}

/// A judge verdict.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XVerdict {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal<XReason>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<Delegate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<XCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manner: Option<XManner>,
    #[serde(default)]
    pub offences: Vec<LawEvent>,
    /// The rope or key the judge found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ItemId>,
    /// Price fixed by the judge (buy/sell/pay).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<u32>,
    /// [NEW] The counter-party is an agent: the exchange becomes a proposal.
    #[serde(default)]
    pub proposal: bool,
}

impl XVerdict {
    pub fn ok(&self) -> bool {
        self.refusal.is_none()
    }
    fn no(r: XReason) -> XVerdict {
        let attempt = !r.key().starts_with("frame.") && r != XReason::Unseen && r != XReason::Unknown;
        XVerdict { refusal: Some(Refusal::new(r, attempt)), delegate: None, check: None, manner: None, offences: Vec::new(), tool: None, price: None, proposal: false }
    }
    fn yes() -> XVerdict {
        XVerdict { refusal: None, delegate: None, check: None, manner: None, offences: Vec::new(), tool: None, price: None, proposal: false }
    }
}

fn reach(x: &XFacts, it: &XItem) -> bool {
    if x.on_person(it, x.actor) {
        return true;
    }
    match &it.holder {
        Ent::Place(p) => Some(*p) == x.place && matches!(it.slot, Slot::Place | Slot::Transport),
        Ent::Actor(a) => x.present.contains(a),
        Ent::Item(c) => x.items.get(c).is_some_and(|ci| reach(x, ci)),
        _ => false,
    }
}

fn counted_name(f: &XFrame) -> Option<String> {
    f.patient.iter().find_map(|e| if let XEnt::Counted(g) = e { Some(g.to_string()) } else { None })
}

fn the_other(f: &XFrame) -> Option<ActorId> {
    f.recipient.first().copied().or(match &f.source {
        Some(XEnt::Person(a)) => Some(*a),
        _ => None,
    })
}

fn good_key(f: &XFrame, x: &XFacts) -> Option<String> {
    counted_name(f).or_else(|| f.items().first().and_then(|i| x.items.get(i)).map(|it| it.spec.clone()))
}

/// price_of: explicit amount > agreed deal > settlement price > None.
pub fn price_of(f: &XFrame, x: &XFacts) -> Option<u32> {
    if let Some(a) = f.amount.filter(|_| f.cls != XCls::Pay) {
        if counted_name(f).is_none() || f.cls == XCls::Haggle {
            return Some(a);
        }
    }
    let good = good_key(f, x)?;
    let other = the_other(f)?;
    let (buyer, seller) = if f.cls == XCls::Sell { (other, f.actor) } else { (f.actor, other) };
    x.store.deals.get(&(buyer, seller, good.clone())).copied().or_else(|| x.prices.get(&good).copied())
}

/// Price band: (fair, floor, ask). floor = max(1, round(fair x 0.85)); ask = max(fair, round(fair x 1.5)).
pub fn band(fair: u32) -> (u32, u32, u32) {
    let f = f64::from(fair);
    let floor = (we_core::math::round_half_even(f * FLOOR_SHARE) as u32).max(1);
    // Invariant floor <= fair <= ask, also for a free good (fair 0 -> 0, 0, 0).
    let floor = floor.min(fair);
    let ask = (we_core::math::round_half_even(f * (1.0 + OPEN_MARKUP)) as u32).max(fair).max(floor);
    (fair, floor, ask)
}

/// person.exchange.price_at (full form): day factor from a d100, skill edge widens the markup.
pub fn price_at(price: u32, unit: f64, d100: u32, seller_skill: u8, buyer_skill: u8) -> (u32, u32, u32) {
    let day = 1.0 + DAILY_SPREAD * (f64::from(d100) - 50.5) / 49.5;
    let fair = f64::from(price) * day * unit;
    let edge = ((f64::from(seller_skill) - f64::from(buyer_skill)) / 100.0).clamp(-1.0, 1.0);
    let ask = fair * (1.0 + OPEN_MARKUP * (0.5 + 0.5 * edge));
    let floor = fair * FLOOR_SHARE;
    let r = |v: f64| (we_core::math::round_half_even(v) as u32).max(1);
    let fair_i = r(fair);
    (fair_i, r(floor).min(fair_i), r(ask).max(fair_i))
}

/// [NEW] Consent of a counter-party: accept iff value received >= value given x (1 - generosity).
pub fn consents(p: &Party, received: f64, given: f64) -> bool {
    received >= given * (1.0 - p.generosity.clamp(0.0, 1.0))
}

/// s13 6.3.1 roles gate: may this kind of entity be the patient of the class? (Tie of a person and
/// Break of a door are delegated before the gate.)
fn patient_kind_ok(cls: XCls, e: &XEnt) -> bool {
    use XCls as C;
    let item = matches!(e, XEnt::Item(_));
    match cls {
        C::Take | C::TakeOut | C::Weigh | C::Give | C::Gift | C::Lend | C::Return | C::Steal | C::Share => item || matches!(e, XEnt::Counted(_) | XEnt::Cash),
        // Cash is the price of a trade, never the thing traded.
        C::Discard | C::Barter | C::Buy | C::Sell | C::Haggle => item || matches!(e, XEnt::Counted(_)),
        // The own bag counts as a container: the openable / lockable preconditions answer for it.
        C::Open | C::Close | C::Lock | C::Unlock => item || matches!(e, XEnt::Door(_) | XEnt::OwnBag),
        // Unpacking empties its patient: a container, and the own bag is one.
        C::Unpack => item || matches!(e, XEnt::OwnBag),
        C::Put | C::PutIn | C::Pack | C::Hide | C::Tie | C::Untie | C::Break | C::Appropriate => item,
        // The patient is optional here and only narrows the act.
        C::Search | C::Find | C::Pay | C::Borrow => true,
    }
}

/// s13 6.3.1 roles gate: a role value must resolve to an entity the actor knows of (searching and
/// finding are for the unknown).
fn unresolved(cls: XCls, e: &XEnt, x: &XFacts) -> Option<XReason> {
    match e {
        XEnt::Item(i) if !x.items.contains_key(i) => Some(XReason::NoSuch),
        XEnt::Item(i) if !x.knows(*i) && !matches!(cls, XCls::Search | XCls::Find) => Some(XReason::Unseen),
        XEnt::Door(d) if !x.doors.contains_key(d) => Some(XReason::NoSuch),
        _ => None,
    }
}

/// s13 6.3.1 roles gate of the destination: putting in and packing need a container item or the own
/// bag, and the frame names it (nothing named is not the own bag).
fn destination_refusal(f: &XFrame, x: &XFacts) -> Option<XReason> {
    if !matches!(f.cls, XCls::PutIn | XCls::Pack) {
        return None;
    }
    let Some(d) = &f.destination else { return Some(XReason::NoDestination) };
    unresolved(f.cls, d, x).or_else(|| (!matches!(d, XEnt::Item(_) | XEnt::OwnBag)).then_some(XReason::WrongDestination))
}

/// Judge a frame.
pub fn judge(f: &XFrame, x: &XFacts) -> XVerdict {
    let c = class(f.cls);
    let me = x.actor;
    // Delegates first.
    let pperson = f.patient.iter().find_map(|e| if let XEnt::Person(a) = e { Some(*a) } else { None });
    let pdoor = f.patient.iter().find_map(|e| if let XEnt::Door(d) = e { Some(*d) } else { None });
    if f.cls == XCls::Tie {
        if let Some(p) = pperson {
            return XVerdict { delegate: Some(Delegate::new(Subsystem::Link, "bind_prisoner", Some(Ent::Actor(p)), TargetKind::Person)), ..XVerdict::yes() };
        }
    }
    if f.cls == XCls::Break {
        if let Some(d) = pdoor {
            return XVerdict { delegate: Some(Delegate::new(Subsystem::Body, "kick_door", Some(Ent::Door(d)), TargetKind::Door)), ..XVerdict::yes() };
        }
    }
    if f.cls == XCls::Buy && matches!(f.source, None | Some(XEnt::Place(_))) && !x.present_sellers {
        return XVerdict { delegate: Some(Delegate::new(Subsystem::Shop, "buy", x.place.map(Ent::Place), TargetKind::Place)), ..XVerdict::yes() };
    }
    if f.cls == XCls::Pay && f.recipient.is_empty() && x.rent_place && !x.debts.iter().any(|d| d.debtor == me && d.good.is_none()) {
        return XVerdict { delegate: Some(Delegate::new(Subsystem::Person, "pay_rent", x.place.map(Ent::Place), TargetKind::Place)), ..XVerdict::yes() };
    }
    // Roles.
    if c.need_patient && f.patient.is_empty() {
        return XVerdict::no(XReason::NoPatient);
    }
    for e in &f.patient {
        if let Some(r) = unresolved(f.cls, e, x) {
            return XVerdict::no(r);
        }
        if !patient_kind_ok(f.cls, e) {
            return XVerdict::no(XReason::WrongPatient);
        }
    }
    if let Some(r) = destination_refusal(f, x) {
        return XVerdict::no(r);
    }
    // Species gate.
    if !x.awake {
        return XVerdict::no(XReason::Asleep);
    }
    let grasp = c.pre.iter().any(|p| matches!(p, XPre::Grasp | XPre::Hands2 | XPre::Fine));
    if grasp && x.species.hands == 0 && !x.species.mouth {
        return XVerdict::no(XReason::NoGrasp);
    }
    if c.pre.contains(&XPre::Hands2) && x.species.hands < 2 {
        return XVerdict::no(XReason::NoHands);
    }
    if c.pre.contains(&XPre::Fine) && (x.species.hands == 0 || !x.species.fine) {
        return XVerdict::no(XReason::NoFine);
    }
    if c.pre.contains(&XPre::Speech) && !x.species.speech {
        return XVerdict::no(XReason::NoSpeech);
    }
    if c.pre.contains(&XPre::Trade) && !x.species.trade {
        return XVerdict::no(XReason::NoTrade);
    }
    let mut v = XVerdict::yes();
    for p in c.pre {
        if let Some(r) = pre(*p, f, x, &mut v) {
            return XVerdict::no(r);
        }
    }
    v.check = check_of(f, x, &mut v.manner);
    v.offences = offences_of(f, x, &v);
    v
}

fn amount(f: &XFrame) -> u32 {
    f.amount.unwrap_or(1).max(1)
}

fn pre(p: XPre, f: &XFrame, x: &XFacts, v: &mut XVerdict) -> Option<XReason> {
    use XPre as P;
    use XReason as R;
    let me = x.actor;
    let items: Vec<(ItemId, &XItem)> = f.items().into_iter().filter_map(|i| x.items.get(&i).map(|it| (i, it))).collect();
    let door = f.patient.iter().find_map(|e| if let XEnt::Door(d) = e { x.doors.get(d).map(|dd| (*d, dd)) } else { None });
    let container = items.iter().find(|(_, it)| it.is_container()).copied();
    let other = the_other(f);
    let mouth_only = x.species.hands == 0 && x.species.mouth;
    match p {
        P::Grasp | P::Hands2 | P::Fine | P::Speech | P::Trade => None,
        P::Seen => items.iter().any(|(i, _)| !x.knows(*i)).then_some(R::Unseen),
        P::Reach => {
            if door.is_some() {
                return None;
            }
            items.iter().any(|(_, it)| !reach(x, it)).then_some(R::OutOfReach)
        }
        P::ReachOrHand => items.iter().any(|(i, it)| !reach(x, it) && !x.carried(*i)).then_some(R::OutOfReach),
        P::Holdable => {
            for (_, it) in &items {
                if mouth_only && size_rank(it.size) > 2 {
                    return Some(R::TooBigForMouth);
                }
                if !x.can_hold(me, it) && !(it.slot == Slot::Hand && it.holder == Ent::Actor(me)) {
                    return Some(R::CannotHold);
                }
            }
            None
        }
        P::NotInOthersHands => items.iter().any(|(_, it)| matches!(it.slot, Slot::Hand | Slot::Worn) && matches!(it.holder, Ent::Actor(a) if a != me && x.present.contains(&a))).then_some(R::InOthersHands),
        P::ContainerOpen => {
            for (_, it) in &items {
                if let Ent::Item(c) = it.holder {
                    if x.is_locked(c) {
                        return Some(R::Locked);
                    }
                }
            }
            if let Some(XEnt::Item(d)) = &f.destination {
                if x.is_locked(*d) {
                    return Some(R::Locked);
                }
            }
            None
        }
        P::InHand => items.iter().any(|(_, it)| !(it.slot == Slot::Hand && it.holder == Ent::Actor(me))).then_some(R::NotInHand),
        P::ReachDest => match &f.destination {
            Some(XEnt::Item(d)) => x.items.get(d).is_none_or(|it| !reach(x, it)).then_some(R::OutOfReach),
            Some(XEnt::OwnBag) => None,
            _ => Some(R::WrongDestination),
        },
        P::Fits => match &f.destination {
            Some(XEnt::OwnBag) => items.iter().any(|(_, it)| size_rank(it.size) >= 3).then_some(R::DoesNotFit),
            Some(XEnt::Item(d)) => {
                let Some(dc) = x.items.get(d) else { return Some(R::NoSuch) };
                if !dc.is_container() {
                    return Some(R::NotContainer);
                }
                let holds = dc.container.map_or(ItemSize::Small, |s| s.holds);
                items.iter().any(|(_, it)| size_rank(it.size) > size_rank(Some(holds))).then_some(R::DoesNotFit)
            }
            _ => Some(R::WrongDestination),
        },
        P::InContainer => {
            let src = match &f.source {
                Some(XEnt::Item(c)) => Some(Ent::Item(*c)),
                Some(XEnt::OwnBag) => None,
                _ => None,
            };
            let ok = items.iter().all(|(_, it)| match &src {
                Some(s) => it.holder == *s,
                None => it.slot == Slot::Bag || matches!(it.holder, Ent::Item(_)),
            });
            (!ok).then_some(R::NotInside)
        }
        P::Openable => match (door, container) {
            (Some(_), _) => None,
            (None, Some((_, it))) => (!it.container.is_none_or(|s| s.openable)).then_some(R::NotOpenable),
            _ => Some(R::NotOpenable),
        },
        P::NotLocked => match (door, container) {
            (Some((_, d)), _) => (d.state == DoorState::Locked).then_some(R::Locked),
            (None, Some((i, _))) => x.is_locked(i).then_some(R::Locked),
            _ => None,
        },
        P::IsOpen => match (door, container) {
            (Some((_, d)), _) => (d.state != DoorState::Open).then_some(R::AlreadyClosed),
            (None, Some((i, _))) => (!x.is_open(i)).then_some(R::AlreadyClosed),
            _ => None,
        },
        P::Lockable => match (door, container) {
            (Some((_, d)), _) => (!d.lockable).then_some(R::NoLock),
            (None, Some((_, it))) => (!it.container.is_some_and(|s| s.lockable)).then_some(R::NoLock),
            _ => Some(R::NoLock),
        },
        P::IsClosed => match (door, container) {
            (Some((_, d)), _) => match d.state {
                DoorState::Locked => Some(R::AlreadyLocked),
                DoorState::Open => Some(R::AlreadyOpen),
                DoorState::Closed => None,
            },
            (None, Some((i, _))) => {
                if x.is_locked(i) {
                    Some(R::AlreadyLocked)
                } else {
                    None
                }
            }
            _ => None,
        },
        P::KeyOrInside => {
            let (target, inside) = match (door, container) {
                (Some((d, dd)), _) => (Ent::Door(d), dd.inside),
                (None, Some((i, _))) => (Ent::Item(i), false),
                _ => return Some(R::NoKey),
            };
            if inside {
                return None;
            }
            match key_for(x, &target) {
                Some(k) => {
                    v.tool = k;
                    None
                }
                None => Some(R::NoKey),
            }
        }
        P::IsLocked => match (door, container) {
            (Some((_, d)), _) => (d.state != DoorState::Locked).then_some(R::NotLocked),
            (None, Some((i, _))) => (!x.is_locked(i)).then_some(R::NotLocked),
            _ => Some(R::NotLocked),
        },
        P::KeyOrPick => {
            let (target, inside) = match (door, container) {
                (Some((d, dd)), _) => (Ent::Door(d), dd.inside),
                (None, Some((i, _))) => (Ent::Item(i), false),
                _ => return Some(R::NoKey),
            };
            if inside {
                return None;
            }
            if let Some(k) = key_for(x, &target) {
                v.tool = k;
                return None;
            }
            let pick = match &f.instrument {
                Some(XEnt::Item(i)) => x.items.get(i).filter(|it| x.carried(*i) && matches!(it.kind, ItemKind::Tool | ItemKind::Weapon)).map(|_| *i),
                _ => None,
            };
            match pick {
                Some(i) => {
                    v.tool = Some(i);
                    v.manner = Some(XManner::Pick);
                    None
                }
                None => Some(R::NoKey),
            }
        }
        P::HideSpot => {
            let bag = matches!(f.destination, Some(XEnt::OwnBag));
            items.iter().any(|(_, it)| if bag { size_rank(it.size) >= 3 } else { size_rank(it.size) >= 4 }).then_some(if bag { R::DoesNotFit } else { R::TooBigToHide })
        }
        P::LightOrTouch => {
            // [NEW] s13 11 bug 1: searching in total darkness gropes (touch) only within arm's reach:
            // refused when nothing is within reach and it is pitch dark.
            let dark = x.lux.is_some_and(|l| l < 0.1);
            let any_reach = !items.is_empty() || f.patient.iter().any(|e| matches!(e, XEnt::Person(_))) || x.items.values().any(|it| reach(x, it));
            (dark && !any_reach).then_some(R::Dark)
        }
        P::Rope => {
            let named = match &f.instrument {
                Some(XEnt::Item(i)) => x.items.get(i).filter(|it| it.tags.contains("rope") && (reach(x, it) || x.carried(*i))).map(|_| *i),
                _ => None,
            };
            let pats = f.items();
            let found = named.or_else(|| x.items.iter().find(|(i, it)| it.tags.contains("rope") && x.carried(**i) && !pats.contains(i)).map(|(i, _)| *i));
            match found {
                Some(r) => {
                    v.tool = Some(r);
                    None
                }
                None => Some(R::NoRope),
            }
        }
        P::IsTied => items.iter().any(|(i, _)| !x.store.tied.contains_key(i)).then_some(R::NotTied),
        P::NotTied => items.iter().any(|(i, _)| x.store.tied.contains_key(i)).then_some(R::Tied),
        P::NotBroken => items.iter().any(|(_, it)| it.broken).then_some(R::AlreadyBroken),
        P::LiftableOrScales => {
            let scales = matches!(&f.instrument, Some(XEnt::Item(i)) if x.items.get(i).is_some_and(|it| it.tags.contains("scales")));
            if scales {
                return None;
            }
            items.iter().any(|(i, it)| !x.carried(*i) && !x.can_hold(me, it)).then_some(R::CannotLift)
        }
        P::Have => {
            if f.patient.contains(&XEnt::Cash) {
                return (x.cash_of(me) < amount(f)).then_some(R::NotEnough);
            }
            if let Some(g) = counted_name(f) {
                let need = if f.cls == XCls::Share { 1 } else { amount(f) };
                return (x.good_of(me, &g) < need).then_some(R::NotHave);
            }
            items.iter().any(|(i, _)| !x.carried(*i)).then_some(R::NotHave)
        }
        P::Own => items.iter().any(|(_, it)| !x.mine(it)).then_some(R::NotOwn),
        P::RecipientHere | P::SourceHere => {
            let who: Vec<ActorId> = if p == P::SourceHere {
                match &f.source {
                    Some(XEnt::Person(a)) => vec![*a],
                    _ => f.recipient.clone(),
                }
            } else {
                f.recipient.clone()
            };
            if who.is_empty() {
                if matches!(f.cls, XCls::Pay | XCls::Return | XCls::Share) {
                    return None;
                }
                return Some(R::NoPerson);
            }
            for w in who {
                if w == me {
                    return Some(R::SelfTarget);
                }
                if !x.present.contains(&w) {
                    return Some(R::NotHere);
                }
                if x.asleep.contains(&w) {
                    return Some(R::CannotTake);
                }
            }
            None
        }
        P::RecipientCanTake => {
            for r in &f.recipient {
                if items.iter().any(|(_, it)| !x.can_hold(*r, it)) {
                    return Some(R::HandsFull);
                }
            }
            None
        }
        P::PriceKnown => match price_of(f, x) {
            Some(pr) => {
                v.price = Some(pr);
                None
            }
            None => Some(R::NoPrice),
        },
        P::CashEnough => {
            let need = if f.cls == XCls::Pay { f.amount.unwrap_or_else(|| open_cash_debt(x, me, f.recipient.first().copied())) } else { v.price.unwrap_or(0) * if counted_name(f).is_some() { amount(f) } else { 1 } };
            (x.cash_of(me) < need).then_some(R::NotEnough)
        }
        P::AmountKnown => (f.amount.is_none() && open_cash_debt(x, me, f.recipient.first().copied()) == 0).then_some(R::HowMuch),
        P::SellerHas | P::OtherHas => {
            let Some(o) = other else { return Some(R::NoPerson) };
            let item = if p == P::OtherHas { f.material.clone() } else { f.patient.first().cloned() };
            let has = match item {
                Some(XEnt::Counted(g)) => x.good_of(o, g.as_str()) > 0,
                Some(XEnt::Item(i)) => x.items.get(&i).is_some_and(|it| x.holder_person(it) == Some(o)),
                Some(XEnt::Cash) => x.cash_of(o) > 0,
                _ => false,
            };
            (!has).then_some(if p == P::OtherHas { R::OtherHasNone } else { R::SellerHasNone })
        }
        P::SellerAgrees | P::BuyerAgrees => {
            let Some(o) = other else { return Some(R::NoPerson) };
            let party = x.parties.get(&o).cloned().unwrap_or_default();
            if party.agent {
                v.proposal = true;
                return None;
            }
            let price = v.price.unwrap_or(0);
            let fair = good_key(f, x).and_then(|g| x.prices.get(&g).copied()).unwrap_or(price);
            let (_, floor, ask) = band(fair);
            match f.cls {
                XCls::Buy => (price < floor || !consents(&party, f64::from(price), f64::from(floor))).then_some(R::Refused),
                XCls::Sell => (price > ask || !consents(&party, f64::from(ask), f64::from(price))).then_some(R::Refused),
                _ => {
                    // Barter: value of what the other receives versus gives.
                    let val = |e: &Option<XEnt>| -> f64 {
                        match e {
                            Some(XEnt::Item(i)) => x.items.get(i).and_then(|it| x.prices.get(&it.spec)).map_or(1.0, |p| f64::from(*p)),
                            Some(XEnt::Counted(g)) => x.prices.get(g.as_str()).map_or(1.0, |p| f64::from(*p)),
                            Some(XEnt::Cash) => 1.0,
                            _ => 0.0,
                        }
                    };
                    let received = val(&f.patient.first().cloned());
                    let given = val(&f.material);
                    (!consents(&party, received, given)).then_some(R::Refused)
                }
            }
        }
        P::BuyerCash => {
            let Some(o) = other else { return Some(R::NoPerson) };
            (x.cash_of(o) < v.price.unwrap_or(0) * if counted_name(f).is_some() { amount(f) } else { 1 }).then_some(R::BuyerPoor)
        }
        P::Foreign => {
            if f.patient.iter().any(|e| matches!(e, XEnt::Counted(_) | XEnt::Cash)) && !matches!(f.source, Some(XEnt::Person(_))) {
                return Some(R::Whose);
            }
            items.iter().any(|(i, it)| x.carried(*i) || it.owner == Some(me)).then_some(R::AlreadyYours)
        }
        P::Pocketable => {
            for (_, it) in &items {
                if let Some(holder) = x.holder_person(it).filter(|h| *h != me) {
                    if x.present.contains(&holder) {
                        if matches!(it.slot, Slot::Hand | Slot::Worn) && it.holder == Ent::Actor(holder) {
                            return Some(R::InOthersHands);
                        }
                        if size_rank(it.size) > 1 {
                            return Some(R::TooBig);
                        }
                        continue;
                    }
                }
                if !reach(x, it) {
                    return Some(R::OutOfReach);
                }
            }
            None
        }
        P::ForeignOrLost => items.iter().any(|(_, it)| it.owner == Some(me)).then_some(R::AlreadyYours),
        P::Divisible => {
            let n = sharers(f, x).len() as u32;
            if n < 2 {
                return Some(R::NoPerson);
            }
            if !items.is_empty() {
                return Some(R::Indivisible);
            }
            let have = if f.patient.contains(&XEnt::Cash) { x.cash_of(me) } else { counted_name(f).map_or(0, |g| x.good_of(me, &g)) };
            let total = f.amount.map_or(have, |a| a.min(have));
            (total < n * SHARE_MIN_EACH).then_some(R::NotHave)
        }
    }
}

fn key_for(x: &XFacts, target: &Ent) -> Option<Option<ItemId>> {
    if let Ent::Door(d) = target {
        if x.keys.contains(d) {
            return Some(None);
        }
    }
    x.items.iter().find(|(i, it)| x.carried(**i) && it.key_for.as_ref() == Some(target)).map(|(i, _)| Some(*i))
}

fn open_cash_debt(x: &XFacts, me: ActorId, to: Option<ActorId>) -> u32 {
    x.debts.iter().filter(|d| d.debtor == me && d.good.is_none() && to.is_none_or(|t| d.creditor == t)).map(|d| d.amount).sum()
}

fn sharers(f: &XFrame, x: &XFacts) -> Vec<ActorId> {
    let mut v = vec![x.actor];
    if f.recipient.is_empty() {
        v.extend(x.present.iter().filter(|p| **p != x.actor && !x.asleep.contains(p)));
    } else {
        v.extend(f.recipient.iter().copied());
    }
    v.sort();
    v.dedup();
    v
}

// ---------------------------------------------------------------------------------------------
// Check, offences, cost (s13 6.3.4 - 6.3.6)
// ---------------------------------------------------------------------------------------------

fn dark(x: &XFacts) -> bool {
    x.lux.is_some_and(|l| l < 1.0)
}

fn watched(x: &XFacts) -> bool {
    x.watchers.iter().any(|w| w.sees && w.id != x.actor)
}

/// The check of an act; the chosen manner (pick, cut) is returned, never written into the frame.
pub fn check_of(f: &XFrame, x: &XFacts, manner: &mut Option<XManner>) -> Option<XCheck> {
    let items: Vec<&XItem> = f.items().iter().filter_map(|i| x.items.get(i)).collect();
    let plain = |s: SkillId, d: Difficulty| Some(XCheck { spec: CheckSpec::plain(s, d), contest: false });
    match f.cls {
        XCls::Unlock => {
            if *manner == Some(XManner::Pick) {
                plain(SkillId::LOCKPICKING, Difficulty::Hard.harder(i32::from(dark(x))))
            } else {
                None
            }
        }
        XCls::Untie => {
            let blade = matches!(&f.instrument, Some(XEnt::Item(i)) if x.items.get(i).is_some_and(|it| it.tags.contains("blade")));
            if blade {
                *manner = Some(XManner::Cut);
                return None;
            }
            let knot = f.items().iter().filter_map(|i| x.store.tied.get(i)).map(|t| t.knot).max().unwrap_or(1);
            (knot >= 2).then(|| XCheck { spec: CheckSpec::plain(SkillId::CRAFT, Difficulty::Easy.harder(i32::from(knot) - 1)), contest: false })
        }
        XCls::Tie => plain(SkillId::CRAFT, Difficulty::Easy),
        XCls::Break => {
            let it = items.first()?;
            let base = break_spec(&it.spec).unwrap_or_else(|| break_difficulty(it.kind));
            let tool = x.items.iter().any(|(i, t)| x.carried(*i) && matches!(t.kind, ItemKind::Tool | ItemKind::Weapon) && !f.items().contains(i));
            plain(SkillId::ATHLETICS, base.harder(size_steps(it.size) - i32::from(tool)))
        }
        XCls::Hide | XCls::Appropriate => {
            let d = Difficulty::Average.harder(i32::from(dark(x)));
            Some(XCheck { spec: CheckSpec::plain(SkillId::STEALTH, d), contest: watched(x) })
        }
        XCls::Steal => Some(XCheck { spec: CheckSpec::plain(SkillId::STEALTH, Difficulty::Average), contest: true }),
        XCls::Search | XCls::Find => {
            let on_person = f.patient.iter().any(|e| matches!(e, XEnt::Person(_)));
            let hidden = f.cls == XCls::Search || f.items().iter().any(|i| x.items.get(i).is_some_and(|it| it.hidden));
            hidden.then(|| XCheck { spec: CheckSpec::plain(SkillId::ATTENTION, Difficulty::Average.harder(i32::from(dark(x)) - i32::from(on_person))), contest: false })
        }
        XCls::Haggle => {
            let mut s = CheckSpec::plain(SkillId::PERSUASION, Difficulty::Average);
            s.versus = Some(SkillId::PERSUASION);
            s.opponent = the_other(f);
            Some(XCheck { spec: s, contest: true })
        }
        _ => None,
    }
}

/// Offences of an act (society qualifies, never forbids).
pub fn offences_of(f: &XFrame, x: &XFacts, v: &XVerdict) -> Vec<LawEvent> {
    let me = x.actor;
    let items: Vec<&XItem> = f.items().iter().filter_map(|i| x.items.get(i)).collect();
    let owner_other = items.iter().find_map(|it| it.owner.filter(|o| *o != me));
    let victim_of = |it: Option<&&XItem>| -> Option<Ent> {
        it.and_then(|it| it.owner.or_else(|| x.holder_person(it)).filter(|o| *o != me)).map(Ent::Actor).or(match &f.source {
            Some(XEnt::Person(a)) => Some(Ent::Actor(*a)),
            _ => None,
        })
    };
    let ev = |k: Offence, victim: Option<Ent>| LawEvent::new(k, me, victim);
    let mut out = Vec::new();
    match f.cls {
        XCls::Steal => out.push(ev(Offence::Stole, victim_of(items.first()))),
        XCls::Appropriate => {
            if let Some(o) = owner_other {
                out.push(ev(Offence::Stole, Some(Ent::Actor(o))));
            }
        }
        XCls::Break => {
            if let Some(o) = owner_other {
                out.push(ev(Offence::Damaged, Some(Ent::Actor(o))));
            }
        }
        XCls::Sell => {
            if let Some(o) = owner_other {
                out.push(ev(Offence::Stole, Some(Ent::Actor(o))));
            }
        }
        XCls::Give | XCls::Gift | XCls::Lend => {
            if let Some(o) = owner_other {
                if !f.recipient.contains(&o) {
                    out.push(ev(Offence::Stole, Some(Ent::Actor(o))));
                }
            }
        }
        XCls::Unlock => {
            if v.manner == Some(XManner::Pick) {
                let lock_owner = f.patient.iter().find_map(|e| match e {
                    XEnt::Door(d) => x.doors.get(d).and_then(|dd| dd.owner),
                    XEnt::Item(i) => x.items.get(i).and_then(|it| it.owner),
                    _ => None,
                });
                if let Some(o) = lock_owner.filter(|o| *o != me) {
                    out.push(ev(Offence::Trespass, Some(Ent::Actor(o))));
                }
            }
        }
        XCls::Search => {
            for e in &f.patient {
                if let XEnt::Person(p) = e {
                    if !x.asleep.contains(p) && f.manner != Some(XManner::Consent) {
                        out.push(ev(Offence::Insulted, Some(Ent::Actor(*p))));
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Seconds and MET of an act (n items / rounds / recipients; failed -> half; refusal without attempt -> 0).
/// The seconds of a door act are those of the actor's body; a missing one is a Gap (s13 1 invariant 7).
pub fn cost(f: &XFrame, x: &XFacts, v: &XVerdict, failed: bool) -> Result<(f64, Met), Gap> {
    let c = class(f.cls);
    if v.refusal.as_ref().is_some_and(|r| !r.attempt) {
        return Ok((0.0, c.met));
    }
    let door_inside = f.patient.iter().any(|e| matches!(e, XEnt::Door(d) if x.doors.get(d).is_some_and(|dd| dd.inside)));
    let act = match (c.timing, f.cls) {
        (_, XCls::Unlock) if v.manner == Some(XManner::Pick) => None,
        (Some(_), XCls::Lock | XCls::Unlock) if door_inside => Some(TimedAct::Bolt),
        (t, _) => t,
    };
    let mut base = c.base_s;
    if f.cls == XCls::Unlock && v.manner == Some(XManner::Pick) {
        base = PICK_S;
    }
    if f.cls == XCls::Hide && matches!(f.destination, Some(XEnt::OwnBag)) {
        base = 2.0;
    }
    if f.cls == XCls::Search && f.patient.iter().any(|e| matches!(e, XEnt::Person(_))) {
        base = 20.0;
    }
    if f.cls == XCls::Untie && v.manner == Some(XManner::Cut) {
        base = 3.0;
    }
    if f.cls == XCls::Weigh && matches!(&f.instrument, Some(XEnt::Item(i)) if x.items.get(i).is_some_and(|it| it.tags.contains("scales"))) {
        base = 20.0;
    }
    let n = match f.cls {
        XCls::Pack | XCls::Unpack => f.patient.len().max(1) as f64,
        XCls::Haggle => f64::from(ROUNDS),
        XCls::Share => (sharers(f, x).len().saturating_sub(1)).max(1) as f64,
        _ => 1.0,
    };
    let each = match act {
        Some(a) => x.timing.get(timing_key(a)).copied().ok_or_else(|| Gap::new("timing", &[timing_key(a)]))?,
        None => base * if x.manual.is_finite() { x.manual.max(1.0) } else { 1.0 },
    };
    let mut s = each * n;
    if failed {
        s *= 0.5;
    }
    let heavy = f.items().iter().any(|i| x.items.get(i).is_some_and(|it| it.mass_kg >= HEAVY_KG));
    Ok((r2(s), if heavy && c.met == Met::Hands { Met::Lifting } else { c.met }))
}

// ---------------------------------------------------------------------------------------------
// Run (s13 6.3.7)
// ---------------------------------------------------------------------------------------------

/// Result of an exchange act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<i8>,
    pub effects: Vec<SocEffect>,
    pub traces: Vec<Trace>,
    pub offences: Vec<LawEvent>,
    pub seconds: f64,
    pub met: Met,
    #[serde(default)]
    pub covert: bool,
    #[serde(default)]
    pub detected: Vec<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<Delegate>,
    /// The agreed price of a haggle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<u32>,
    /// s13 invariant 7: data holes (e.g. a missing skill sheet); the act did nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}

fn search_share(d: i8) -> f64 {
    match d {
        3 | 2 => 1.0,
        1 => 0.75,
        -1 => 0.4,
        _ => 0.0,
    }
}

/// Resolve an act: judge, roll through the physics port, effects.
pub fn run(f: &XFrame, x: &XFacts, phys: &dyn Physics, roll: &RollCtx) -> XResult {
    let v = judge(f, x);
    let me = x.actor;
    let c = class(f.cls);
    let blank = |ok: bool, reason: Option<String>, secs: f64, met: Met| XResult { ok, reason, degree: None, effects: Vec::new(), traces: Vec::new(), offences: Vec::new(), seconds: secs, met, covert: c.sense == "covert", detected: Vec::new(), delegate: None, price: None, gaps: Vec::new() };
    // A price nobody knows: the act does nothing and the hole is told.
    let unpriced = |reason: &str, g: Gap| {
        let mut out = blank(false, Some(reason.to_string()), 0.0, c.met);
        out.gaps.push(g);
        out
    };
    if let Some(r) = &v.refusal {
        let (s, m) = match cost(f, x, &v, true) {
            Ok(k) => k,
            Err(g) => return unpriced(r.reason.key(), g),
        };
        let mut out = blank(false, Some(r.reason.key().to_string()), s, m);
        out.effects.push(SocEffect::Time { who: me, seconds: s });
        return out;
    }
    if let Some(d) = v.delegate.clone() {
        let mut out = blank(true, None, 0.0, c.met);
        out.delegate = Some(d);
        return out;
    }
    if v.proposal {
        // [NEW] The counter-party is an agent: the exchange is proposed, its controller answers.
        let (s, m) = match cost(f, x, &v, false) {
            Ok(k) => k,
            Err(g) => return unpriced("gap", g),
        };
        let mut out = blank(true, Some(XReason::Pending.key().to_string()), s, m);
        let to = the_other(f).map_or(Ent::Actor(me), Ent::Actor);
        out.effects.push(SocEffect::Request { from: me, to, what: format!("{}:{}", f.cls.key(), good_key(f, x).unwrap_or_default()) });
        out.effects.push(SocEffect::Time { who: me, seconds: s });
        return out;
    }
    // Roll.
    // s13 invariant 7: a missing skill sheet is a Gap, never a guessed roll; the act does nothing.
    let no_sheet = |missing: &str| {
        let mut out = blank(false, Some("gap".to_string()), 0.0, c.met);
        out.gaps.push(Gap::new("sheet", &[missing]));
        out
    };
    let mut degree: Option<i8> = None;
    let mut detected = Vec::new();
    if let Some(ch) = &v.check {
        if ch.contest && f.cls != XCls::Haggle {
            let mut first = None;
            let mut ws: Vec<&Watcher> = x.watchers.iter().filter(|w| w.sees && w.id != me).collect();
            ws.sort_by_key(|w| w.id);
            for w in ws {
                // A watcher without an answer is not a watcher who saw nothing. The hider rolls against
                // the verdict's own check (s13 6.3.4: +1 dark), watched or not.
                let Some((d, det)) = phys.stealth_vs_attention(me, w.id, false, &ch.spec, &roll.key(&format!("watch.{}", actor_key(w.id)))) else {
                    return no_sheet("stealth");
                };
                first.get_or_insert(d.value());
                if det {
                    detected.push(w.id);
                }
            }
            // Nobody watches: a plain check.
            degree = first.or_else(|| phys.check(me, &ch.spec, &roll.key("check")).map(Degree::value));
        } else if f.cls != XCls::Haggle {
            degree = phys.check(me, &ch.spec, &roll.key("check")).map(Degree::value);
        }
        if degree.is_none() && f.cls != XCls::Haggle {
            return no_sheet("skill");
        }
    }
    let failed = degree.is_some_and(|d| d < 1) && !matches!(f.cls, XCls::Search | XCls::Hide | XCls::Appropriate | XCls::Steal);
    let (seconds, met) = match cost(f, x, &v, failed) {
        Ok(k) => k,
        Err(g) => return unpriced("gap", g),
    };
    let mut out = blank(true, None, seconds, met);
    out.degree = degree;
    out.detected = detected.clone();
    let mut eff = Vec::new();
    let item_to = |i: ItemId, to: Ent, slot: &str| SocEffect::Item { item: Ent::Item(i), from: x.items.get(&i).map(|it| it.holder.clone()), to, slot: Some(slot.to_string()) };
    let st = |who: Ent, key: &str, on: bool| SocEffect::State { who, key: key.to_string(), on, vals: Vals::new() };
    let fail = |out: &mut XResult, r: &str| {
        out.ok = false;
        out.reason = Some(r.to_string());
    };
    let n = amount(f);
    match f.cls {
        XCls::Take | XCls::TakeOut => {
            for e in &f.patient {
                match e {
                    XEnt::Cash => {
                        let from = match &f.source { Some(XEnt::Person(a)) => Ent::Actor(*a), _ => x.place.map_or(Ent::Actor(me), Ent::Place) };
                        eff.push(SocEffect::Money { from, to: Ent::Actor(me), amount: n });
                    }
                    XEnt::Counted(g) => {
                        let from = match &f.source { Some(XEnt::Person(a)) => Ent::Actor(*a), _ => x.place.map_or(Ent::Actor(me), Ent::Place) };
                        eff.push(SocEffect::Goods { from, to: Ent::Actor(me), good: g.to_string(), n });
                    }
                    XEnt::Item(i) => {
                        if let Some(it) = x.items.get(i) {
                            if let Ent::Item(c) = it.holder {
                                if !x.is_open(c) {
                                    eff.push(st(Ent::Item(c), "open", true));
                                }
                            }
                            eff.push(item_to(*i, Ent::Actor(me), "hand"));
                            if it.hidden {
                                eff.push(st(Ent::Item(*i), "hidden", false));
                            }
                            if it.owner.is_none() {
                                eff.push(SocEffect::Owner { item: Ent::Item(*i), to: Some(me) });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        XCls::Put | XCls::Discard => {
            for i in f.items() {
                let to = x.place.map_or(Ent::Actor(me), Ent::Place);
                eff.push(item_to(i, to, "place"));
                if f.cls == XCls::Discard && x.items.get(&i).is_some_and(|it| it.owner == Some(me)) {
                    eff.push(SocEffect::Owner { item: Ent::Item(i), to: None });
                }
            }
            if f.cls == XCls::Discard {
                if let Some(g) = counted_name(f) {
                    eff.push(SocEffect::Goods { from: Ent::Actor(me), to: x.place.map_or(Ent::Actor(me), Ent::Place), good: g, n: 1 });
                }
            }
        }
        XCls::PutIn | XCls::Pack => {
            let dest = match &f.destination {
                Some(XEnt::Item(d)) => Some(Ent::Item(*d)),
                Some(XEnt::OwnBag) => None,
                // Refused by destination_refusal.
                _ => {
                    fail(&mut out, XReason::WrongDestination.key());
                    return finish(out, eff, &v, me);
                }
            };
            if let Some(Ent::Item(d)) = &dest {
                if !x.is_open(*d) {
                    eff.push(st(Ent::Item(*d), "open", true));
                }
            }
            for i in f.items() {
                match &dest {
                    Some(d) => {
                        eff.push(item_to(i, d.clone(), "in"));
                        eff.push(st(Ent::Item(i), "hidden", true));
                    }
                    None => eff.push(item_to(i, Ent::Actor(me), "bag")),
                }
            }
            if f.cls == XCls::Pack {
                if let (Some(XEnt::Item(r)), Some(d)) = (&f.instrument, &dest) {
                    eff.push(SocEffect::State { who: d.clone(), key: "tied".into(), on: true, vals: vals(vec![("rope", Val::Ent(Ent::Item(*r))), ("knot", Val::Int(1))]) });
                    eff.push(st(d.clone(), "open", false));
                }
            }
        }
        XCls::Open | XCls::Close => {
            let open = f.cls == XCls::Open;
            for e in &f.patient {
                match e {
                    XEnt::Door(d) => {
                        let from = x.doors.get(d).map(|dd| dd.state);
                        eff.push(SocEffect::Door { door: Ent::Door(*d), from, to: if open { DoorState::Open } else { DoorState::Closed } });
                    }
                    XEnt::Item(i) => {
                        if open && x.is_open(*i) {
                            fail(&mut out, "thing.already_open");
                        } else {
                            eff.push(st(Ent::Item(*i), "open", open));
                            if open {
                                for c in x.contents_of(*i) {
                                    eff.push(SocEffect::Known { who: me, key: format!("item:{}", Ent::Item(c).fact_word()), vals: Vals::new() });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !open && f.manner == Some(XManner::Loud) {
                out.reason = Some("slam".into());
            }
        }
        XCls::Lock | XCls::Unlock => {
            let lock = f.cls == XCls::Lock;
            if !lock && degree.is_some_and(|d| d < 1) {
                fail(&mut out, "skill.lock_holds");
                if degree.is_some_and(|d| d <= -3) {
                    out.traces.push(Trace { place: x.place, kind: "lock_scratches".into(), on: f.patient.first().map(|e| e.ent(x)), by: me, fade_min: trace_fade("lock_scratches", x.inside, x.wet), strength: 0.5, meaning: None });
                }
            } else {
                if !lock && degree == Some(1) {
                    out.traces.push(Trace { place: x.place, kind: "lock_scratches".into(), on: f.patient.first().map(|e| e.ent(x)), by: me, fade_min: trace_fade("lock_scratches", x.inside, x.wet), strength: 0.3, meaning: None });
                }
                for e in &f.patient {
                    match e {
                        XEnt::Door(d) => {
                            let from = x.doors.get(d).map(|dd| dd.state);
                            eff.push(SocEffect::Door { door: Ent::Door(*d), from, to: if lock { DoorState::Locked } else { DoorState::Closed } });
                        }
                        XEnt::Item(i) => {
                            eff.push(st(Ent::Item(*i), "locked", lock));
                            if lock {
                                eff.push(st(Ent::Item(*i), "open", false));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        XCls::Hide => {
            for i in f.items() {
                match &f.destination {
                    Some(XEnt::OwnBag) => eff.push(item_to(i, Ent::Actor(me), "bag")),
                    Some(XEnt::Item(c)) => eff.push(item_to(i, Ent::Item(*c), "in")),
                    _ => {}
                }
                eff.push(SocEffect::State { who: Ent::Item(i), key: "hidden".into(), on: true, vals: vals(vec![("quality", Val::Int(i64::from(degree.unwrap_or(1))))]) });
            }
            for w in &detected {
                for i in f.items() {
                    eff.push(SocEffect::Known { who: *w, key: format!("item:{}", Ent::Item(i).fact_word()), vals: vals(vec![("hidden_by", Val::Ent(Ent::Actor(me)))]) });
                }
            }
        }
        XCls::Search | XCls::Find => {
            let share = search_share(degree.unwrap_or(2));
            let mut cand: Vec<ItemId> = Vec::new();
            let on_person = f.patient.iter().find_map(|e| if let XEnt::Person(p) = e { Some(*p) } else { None });
            let box_ = f.patient.iter().find_map(|e| if let XEnt::Item(i) = e { x.items.get(i).filter(|it| it.is_container()).map(|_| *i) } else { None });
            if let Some(b) = box_ {
                if !x.is_open(b) {
                    eff.push(st(Ent::Item(b), "open", true));
                }
                cand = x.contents_of(b);
            } else {
                for (i, it) in &x.items {
                    let here = match on_person {
                        Some(p) => x.holder_person(it) == Some(p) && (it.holder == Ent::Actor(p) || matches!(it.holder, Ent::Item(c) if x.is_open(c))),
                        None => match &it.holder {
                            Ent::Place(pl) => Some(*pl) == x.place,
                            Ent::Item(c) => x.is_open(*c) && x.items.get(c).is_some_and(|ci| matches!(ci.holder, Ent::Place(pl) if Some(pl) == x.place)),
                            _ => false,
                        },
                    };
                    if here && (it.hidden || on_person.is_some()) && !x.knows(*i) || (here && it.hidden) {
                        cand.push(*i);
                    }
                }
            }
            cand.sort();
            cand.dedup();
            let k = we_core::math::round_half_even(cand.len() as f64 * share) as usize;
            let mut found: Vec<ItemId> = cand.into_iter().take(k).collect();
            let wanted: Vec<ItemId> = f.items().into_iter().filter(|i| Some(*i) != box_).collect();
            if !wanted.is_empty() {
                let specs: BTreeSet<&str> = wanted.iter().filter_map(|i| x.items.get(i)).map(|it| it.spec.as_str()).collect();
                found.retain(|i| wanted.contains(i) || x.items.get(i).is_some_and(|it| specs.contains(it.spec.as_str())));
            }
            for i in &found {
                eff.push(SocEffect::Known { who: me, key: format!("item:{}", Ent::Item(*i).fact_word()), vals: vals(vec![("found", Val::Bool(true))]) });
            }
            if f.cls == XCls::Search && on_person.is_none() {
                out.traces.push(Trace { place: x.place, kind: "disorder".into(), on: None, by: me, fade_min: trace_fade("disorder", x.inside, x.wet), strength: 0.5, meaning: None });
            }
            if f.cls == XCls::Find {
                match found.iter().find(|i| !x.carried(**i)) {
                    Some(i) => eff.push(item_to(*i, Ent::Actor(me), "hand")),
                    None => fail(&mut out, "find.nothing"),
                }
            } else if found.is_empty() {
                fail(&mut out, "search.nothing");
            }
        }
        XCls::Tie => {
            if degree.is_some_and(|d| d <= -2) {
                fail(&mut out, "skill.knot_slips");
            } else if let Some(r) = v.tool {
                let knot = degree.unwrap_or(1).max(1);
                for i in f.items() {
                    let mut vs = vals(vec![("rope", Val::Ent(Ent::Item(r))), ("knot", Val::Int(i64::from(knot))), ("by", Val::Ent(Ent::Actor(me)))]);
                    if let Some(d) = &f.destination {
                        vs.insert("to".into(), Val::Ent(d.ent(x)));
                    }
                    eff.push(SocEffect::State { who: Ent::Item(i), key: "tied".into(), on: true, vals: vs });
                    eff.push(item_to(r, Ent::Item(i), "in"));
                }
            }
        }
        XCls::Untie => {
            if degree.is_some_and(|d| d < 1) {
                fail(&mut out, "skill.knot_tight");
            } else {
                for i in f.items() {
                    eff.push(st(Ent::Item(i), "tied", false));
                    if let Some(t) = x.store.tied.get(&i) {
                        if v.manner == Some(XManner::Cut) {
                            eff.push(st(Ent::Item(t.rope), "broken", true));
                            out.traces.push(Trace { place: x.place, kind: "rope_bits".into(), on: None, by: me, fade_min: trace_fade("rope_bits", x.inside, x.wet), strength: 0.4, meaning: None });
                        }
                        eff.push(item_to(t.rope, x.place.map_or(Ent::Actor(me), Ent::Place), "place"));
                    }
                }
            }
        }
        XCls::Break => {
            if degree.is_some_and(|d| d < 1) {
                fail(&mut out, "skill.too_strong");
                if degree.is_some_and(|d| d <= -3) {
                    eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: WoundFx { part: None, kind: we_contracts::scales::WoundKind::Crush, severity: 1, bleed_ml_min: 0.0, cause: "hand_strain".into() } });
                }
            } else {
                for i in f.items() {
                    eff.push(st(Ent::Item(i), "broken", true));
                    if x.items.get(&i).is_some_and(XItem::is_container) {
                        eff.push(st(Ent::Item(i), "locked", false));
                        eff.push(st(Ent::Item(i), "open", true));
                    }
                }
                out.traces.push(Trace { place: x.place, kind: "debris".into(), on: None, by: me, fade_min: trace_fade("debris", x.inside, x.wet), strength: 0.7, meaning: None });
            }
        }
        XCls::Unpack => {
            for e in &f.patient {
                let inside: Vec<ItemId> = match e {
                    XEnt::Item(i) => {
                        if x.store.tied.contains_key(i) {
                            eff.push(st(Ent::Item(*i), "tied", false));
                        }
                        x.contents_of(*i)
                    }
                    XEnt::OwnBag => x.items.iter().filter(|(_, it)| it.slot == Slot::Bag && it.holder == Ent::Actor(me)).map(|(i, _)| *i).collect(),
                    // Refused by patient_kind_ok.
                    XEnt::Door(_) | XEnt::Person(_) | XEnt::Counted(_) | XEnt::Cash | XEnt::Place(_) => Vec::new(),
                };
                for c in inside {
                    eff.push(item_to(c, x.place.map_or(Ent::Actor(me), Ent::Place), "place"));
                    // Taken out and put down in the open (s13 6.3.7: a taken item becomes visible).
                    if x.items.get(&c).is_some_and(|it| it.hidden) {
                        eff.push(st(Ent::Item(c), "hidden", false));
                    }
                }
            }
        }
        XCls::Weigh => {
            let scales = matches!(&f.instrument, Some(XEnt::Item(i)) if x.items.get(i).is_some_and(|it| it.tags.contains("scales")));
            let scale = if scales { Scale::WeightScales } else { Scale::WeightHand };
            // An estimate is keyed by the thing it is about, so every patient gets the band of its own mass.
            for e in &f.patient {
                let kg = match e {
                    XEnt::Item(i) => x.items.get(i).map(|it| it.mass_kg),
                    XEnt::Counted(_) => Some(GOOD_KG * f64::from(n)),
                    XEnt::Cash => Some(COIN_KG * f64::from(n)),
                    // Refused by patient_kind_ok.
                    XEnt::Door(_) | XEnt::Person(_) | XEnt::OwnBag | XEnt::Place(_) => None,
                };
                if let Some(kg) = kg {
                    eff.push(SocEffect::Estimate { who: me, about: format!("mass:{}", e.ent(x).fact_word()), est: Estimate { scale, bucket: bucket(scale, kg, 0), sure: KGrade::Ok, source: MemorySource::Seen, exact: None } });
                }
            }
        }
        XCls::Give | XCls::Gift | XCls::Lend | XCls::Return => {
            let to = f.recipient.first().copied().or_else(|| f.items().first().and_then(|i| x.items.get(i)).and_then(|it| it.owner)).or_else(|| x.debts.iter().find(|d| d.debtor == me).map(|d| d.creditor));
            let Some(to) = to else {
                fail(&mut out, "frame.no_person");
                return finish(out, eff, &v, me);
            };
            for e in &f.patient {
                match e {
                    XEnt::Cash => eff.push(SocEffect::Money { from: Ent::Actor(me), to: Ent::Actor(to), amount: n }),
                    XEnt::Counted(g) => eff.push(SocEffect::Goods { from: Ent::Actor(me), to: Ent::Actor(to), good: g.to_string(), n }),
                    XEnt::Item(i) => {
                        eff.push(item_to(*i, Ent::Actor(to), "hand"));
                        let own = x.items.get(i).is_some_and(|it| x.mine(it));
                        let keep_owner = crate::family::keeps_owner(f.cls) || !own;
                        if !keep_owner {
                            eff.push(SocEffect::Owner { item: Ent::Item(*i), to: Some(to) });
                        }
                    }
                    _ => {}
                }
            }
            if f.cls == XCls::Gift {
                eff.push(SocEffect::Tie { who: Ent::Actor(to), toward: me, axis: TieAxis::Close, delta: 2 });
                eff.push(SocEffect::Known { who: to, key: format!("gift.{me}"), vals: Vals::new() });
            }
            if f.cls == XCls::Lend {
                let good = good_key(f, x);
                eff.push(SocEffect::Obligation { kind: "debt".into(), debtor: Ent::Actor(to), creditor: Ent::Actor(me), good, amount: n, due_min: Some(x.minute + LOAN_DUE_MIN) });
            }
            if f.cls == XCls::Return {
                let good = good_key(f, x);
                let open: u32 = x.debts.iter().filter(|d| d.debtor == me && d.creditor == to && d.good == good).map(|d| d.amount).sum();
                if open > 0 {
                    eff.push(SocEffect::Settle { debtor: Ent::Actor(me), creditor: Ent::Actor(to), good, amount: n.min(open) });
                }
            }
        }
        XCls::Borrow => {
            let to = match &f.source {
                Some(XEnt::Person(a)) => Ent::Actor(*a),
                _ => f.recipient.first().map_or(Ent::Actor(me), |a| Ent::Actor(*a)),
            };
            eff.push(SocEffect::Request { from: me, to, what: format!("borrow:{}", good_key(f, x).unwrap_or_default()) });
        }
        XCls::Buy | XCls::Sell => {
            let other = the_other(f).unwrap_or(me);
            let (buyer, seller) = if f.cls == XCls::Buy { (me, other) } else { (other, me) };
            let price = v.price.unwrap_or(0);
            match counted_name(f) {
                Some(g) => {
                    if x.good_of(seller, &g) < n {
                        fail(&mut out, "trade.stock");
                    } else {
                        eff.push(SocEffect::Money { from: Ent::Actor(buyer), to: Ent::Actor(seller), amount: price * n });
                        eff.push(SocEffect::Goods { from: Ent::Actor(seller), to: Ent::Actor(buyer), good: g, n });
                    }
                }
                None => {
                    eff.push(SocEffect::Money { from: Ent::Actor(buyer), to: Ent::Actor(seller), amount: price });
                    for i in f.items() {
                        eff.push(item_to(i, Ent::Actor(buyer), "hand"));
                        eff.push(SocEffect::Owner { item: Ent::Item(i), to: Some(buyer) });
                    }
                }
            }
        }
        XCls::Haggle => {
            let other = the_other(f).unwrap_or(me);
            let fair = good_key(f, x).and_then(|g| x.prices.get(&g).copied()).or(v.price).unwrap_or(1);
            let (_, floor, ask) = band(fair);
            let mut want = floor;
            let mut agreed = None;
            let mut rounds = 0;
            let trust = x.parties.get(&other).map_or(0, |p| p.trust);
            for r in 0..ROUNDS {
                rounds = r + 1;
                let ask_cost = we_core::math::round_half_even(100.0 * f64::from(ask.saturating_sub(want)) / f64::from(ask.saturating_sub(floor).max(1)));
                // s13 6.3.2: grounds = one benefit of weight 0.3 + 0.2 n (as person.exchange.haggle).
                let ground = haggle_ground(r);
                match phys.persuade_with(me, other, trust, &format!("haggle:{}", good_key(f, x).unwrap_or_default()), ask_cost, &[ground], &roll.key(&format!("haggle.{r}"))) {
                    Some(true) => {
                        agreed = Some(want);
                        break;
                    }
                    // No automatic deal at the ask: only an agreement closes; three refusals are no deal.
                    Some(false) => want += ask.saturating_sub(want).div_ceil(2),
                    // No answer is a data hole, not a refusal by the other side.
                    None => return no_sheet("persuasion"),
                }
            }
            out.seconds = r2(c.base_s * f64::from(rounds.max(1)) * x.manual.max(1.0));
            match agreed {
                Some(p) => {
                    out.price = Some(p);
                    let good = good_key(f, x).unwrap_or_default();
                    eff.push(SocEffect::State { who: Ent::Actor(me), key: "deal".into(), on: true, vals: vals(vec![("with", Val::Ent(Ent::Actor(other))), ("good", Val::Text(good)), ("price", Val::Int(i64::from(p))), ("better", Val::Bool(p < ask))]) });
                }
                None => fail(&mut out, "trade.no_deal"),
            }
        }
        XCls::Pay => {
            let to = f.recipient.first().copied().or_else(|| x.debts.iter().find(|d| d.debtor == me && d.good.is_none()).map(|d| d.creditor));
            let Some(to) = to else {
                fail(&mut out, "frame.no_person");
                return finish(out, eff, &v, me);
            };
            let amt = f.amount.unwrap_or_else(|| open_cash_debt(x, me, Some(to)));
            eff.push(SocEffect::Money { from: Ent::Actor(me), to: Ent::Actor(to), amount: amt });
            let open = open_cash_debt(x, me, Some(to));
            if open > 0 {
                eff.push(SocEffect::Settle { debtor: Ent::Actor(me), creditor: Ent::Actor(to), good: None, amount: amt.min(open) });
            }
        }
        XCls::Steal => {
            if !detected.is_empty() || degree.is_some_and(|d| d < 1) {
                fail(&mut out, "steal.noticed");
            }
            if out.ok {
                for e in &f.patient {
                    match e {
                        XEnt::Item(i) => {
                            eff.push(item_to(*i, Ent::Actor(me), "bag"));
                            eff.push(st(Ent::Item(*i), "hidden", false));
                            eff.push(SocEffect::State { who: Ent::Item(*i), key: "stolen".into(), on: true, vals: vals(vec![("by", Val::Ent(Ent::Actor(me))), ("minute", Val::Int(x.minute))]) });
                        }
                        XEnt::Cash => {
                            if let Some(XEnt::Person(a)) = &f.source {
                                eff.push(SocEffect::Money { from: Ent::Actor(*a), to: Ent::Actor(me), amount: n.min(x.cash_of(*a)) });
                            }
                        }
                        XEnt::Counted(g) => {
                            if let Some(XEnt::Person(a)) = &f.source {
                                eff.push(SocEffect::Goods { from: Ent::Actor(*a), to: Ent::Actor(me), good: g.to_string(), n: n.min(x.good_of(*a, g.as_str())) });
                            }
                        }
                        _ => {}
                    }
                }
            }
            for w in &detected {
                eff.push(SocEffect::Known { who: *w, key: format!("saw.steal.{me}"), vals: Vals::new() });
            }
        }
        XCls::Appropriate => {
            for i in f.items() {
                eff.push(item_to(i, Ent::Actor(me), "bag"));
                if x.items.get(&i).is_some_and(|it| it.owner.is_none()) {
                    eff.push(SocEffect::Owner { item: Ent::Item(i), to: Some(me) });
                } else {
                    eff.push(SocEffect::State { who: Ent::Item(i), key: "stolen".into(), on: true, vals: vals(vec![("by", Val::Ent(Ent::Actor(me))), ("minute", Val::Int(x.minute))]) });
                }
            }
            for w in &detected {
                eff.push(SocEffect::Known { who: *w, key: format!("saw.appropriate.{me}"), vals: Vals::new() });
            }
        }
        XCls::Share => {
            let ppl = sharers(f, x);
            let k = ppl.len() as u32;
            let cash = f.patient.contains(&XEnt::Cash);
            let have = if cash { x.cash_of(me) } else { counted_name(f).map_or(0, |g| x.good_of(me, &g)) };
            let total = f.amount.map_or(have, |a| a.min(have));
            let each = total / k.max(1);
            for p in ppl.iter().filter(|p| **p != me) {
                if cash {
                    eff.push(SocEffect::Money { from: Ent::Actor(me), to: Ent::Actor(*p), amount: each });
                } else if let Some(g) = counted_name(f) {
                    eff.push(SocEffect::Goods { from: Ent::Actor(me), to: Ent::Actor(*p), good: g, n: each });
                }
            }
            out.reason = Some(if total.is_multiple_of(k.max(1)) { "even".into() } else { "uneven".into() });
        }
        XCls::Barter => {
            let other = the_other(f).unwrap_or(me);
            for e in &f.patient {
                match e {
                    XEnt::Item(i) => {
                        eff.push(item_to(*i, Ent::Actor(other), "hand"));
                        eff.push(SocEffect::Owner { item: Ent::Item(*i), to: Some(other) });
                    }
                    XEnt::Counted(g) => eff.push(SocEffect::Goods { from: Ent::Actor(me), to: Ent::Actor(other), good: g.to_string(), n: 1 }),
                    _ => {}
                }
            }
            match &f.material {
                Some(XEnt::Item(i)) => {
                    eff.push(item_to(*i, Ent::Actor(me), "hand"));
                    eff.push(SocEffect::Owner { item: Ent::Item(*i), to: Some(me) });
                }
                // s13 6.3.7: "counter 1 or item"; cash is a counter too, and the consent rule values it as one coin.
                Some(XEnt::Counted(g)) => eff.push(SocEffect::Goods { from: Ent::Actor(other), to: Ent::Actor(me), good: g.to_string(), n: 1 }),
                Some(XEnt::Cash) => eff.push(SocEffect::Money { from: Ent::Actor(other), to: Ent::Actor(me), amount: 1 }),
                // Refused by other_has.
                Some(XEnt::Door(_) | XEnt::Person(_) | XEnt::OwnBag | XEnt::Place(_)) | None => {}
            }
        }
    }
    finish(out, eff, &v, me)
}

fn finish(mut out: XResult, mut eff: Vec<SocEffect>, v: &XVerdict, me: ActorId) -> XResult {
    // Offences are kept on success, or on an attempted failure.
    out.offences = v.offences.clone();
    eff.push(SocEffect::Time { who: me, seconds: out.seconds });
    out.effects = eff;
    out
}

/// Action menu: take visible loose things, open/close containers and doors, give to present persons.
pub fn offer(x: &XFacts) -> Vec<OfferRow> {
    let me = x.actor;
    let mut rows = Vec::new();
    let mut push = |f: XFrame, target: Ent, score: i32| {
        if judge(&f, x).ok() {
            rows.push(OfferRow { cls: format!("{FAMILY}.{}", f.cls.key()), target: Some(target), score });
        }
    };
    for (i, it) in &x.items {
        if !x.visible.contains(i) {
            continue;
        }
        if !x.carried(*i) {
            push(XFrame::new(XCls::Take, me).p(XEnt::Item(*i)), Ent::Item(*i), 2);
        }
        if it.is_container() {
            let cls = if x.is_open(*i) { XCls::Close } else { XCls::Open };
            push(XFrame::new(cls, me).p(XEnt::Item(*i)), Ent::Item(*i), 1);
        }
        if x.carried(*i) {
            for p in &x.present {
                if *p != me {
                    push(XFrame::new(XCls::Give, me).p(XEnt::Item(*i)).to(*p), Ent::Actor(*p), 1);
                }
            }
        }
    }
    for (d, dd) in &x.doors {
        let cls = match dd.state {
            DoorState::Open => XCls::Close,
            DoorState::Closed => XCls::Open,
            DoorState::Locked => XCls::Unlock,
        };
        push(XFrame::new(cls, me).p(XEnt::Door(*d)), Ent::Door(*d), 1);
    }
    sort_offers(&mut rows);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::{PersonId, WorldSeed};

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }
    fn good(key: &str) -> XEnt {
        XEnt::Counted(GoodId::new(key).expect("valid key"))
    }
    fn rc(cls: XCls) -> RollCtx {
        RollCtx::new(FAMILY, cls.key(), p(1), None, 1000, 7)
    }
    /// Person 1 next to a mug of person 2, seen by the given watchers.
    fn mug_watched_by(watchers: &[u64]) -> XFacts {
        let here = PlaceId(5);
        let mut x = XFacts::new(p(1)).with(ItemId(1), XItem::new("mug", ItemKind::Misc, Slot::Place, Ent::Place(here), 0.3).owned(p(2)));
        x.place = Some(here);
        x.present = vec![p(1), p(2), p(3), p(4)];
        x.watchers = watchers.iter().map(|w| Watcher { id: p(*w), sees: true }).collect();
        x.timing = timing(&crate::tests::Hands(1.0), p(1));
        x
    }
    fn sheets(ids: &[u64]) -> JudgePhysics {
        ids.iter().fold(JudgePhysics::new(WorldSeed(3)), |ph, i| ph.with_sheet(p(*i), 30.0, &[(SkillId::STEALTH, 60), (SkillId::ATTENTION, 30)]))
    }

    #[test]
    fn a_watcher_without_a_sheet_is_a_gap_not_a_blind_watcher() {
        for cls in [XCls::Steal, XCls::Hide, XCls::Appropriate] {
            let f = XFrame::new(cls, p(1)).p(XEnt::Item(ItemId(1)));
            // One watcher without a sheet; then two, of whom only one (the first or the second) has a sheet.
            for (watchers, with_sheet) in [(vec![3], vec![1]), (vec![3, 4], vec![1, 3]), (vec![3, 4], vec![1, 4])] {
                let r = run(&f, &mug_watched_by(&watchers), &sheets(&with_sheet), &rc(cls));
                assert!(!r.ok, "{r:?}");
                assert_eq!(r.reason.as_deref(), Some("gap"), "{r:?}");
                assert_eq!(r.gaps, vec![Gap::new("sheet", &["stealth"])]);
                assert!(r.effects.is_empty() && r.offences.is_empty(), "the act did nothing: {r:?}");
            }
            // Every sheet present, and nobody watching: the act is rolled.
            for (watchers, with_sheet) in [(vec![3, 4], vec![1, 3, 4]), (vec![], vec![1])] {
                let r = run(&f, &mug_watched_by(&watchers), &sheets(&with_sheet), &rc(cls));
                assert!(r.gaps.is_empty() && r.degree.is_some(), "{r:?}");
            }
        }
    }

    /// The fact names the thief by the text form of his id, which an observation turns into a handle.
    #[test]
    fn a_noticed_thief_is_named_by_his_id_text() {
        let mut phys = FixedPhysics::degree(Degree::Success);
        phys.detected.insert(p(3), true);
        let r = run(&XFrame::new(XCls::Steal, p(1)).p(XEnt::Item(ItemId(1))), &mug_watched_by(&[3]), &phys, &rc(XCls::Steal));
        assert_eq!(known(&r), vec![(p(3), format!("saw.steal.{}", p(1)))]);
        assert!(we_contracts::control::has_id_text(&known(&r)[0].1));
    }

    /// Every (who, key) an act made known.
    fn known(r: &XResult) -> Vec<(ActorId, String)> {
        r.effects.iter().filter_map(|e| if let SocEffect::Known { who, key, .. } = e { Some((*who, key.clone())) } else { None }).collect()
    }

    /// Opening a container, finding a hidden thing and a gift name the thing or the giver by the id text,
    /// which an observation turns into a handle.
    #[test]
    fn what_opening_searching_and_giving_teach_is_keyed_by_id_text() {
        let here = PlaceId(5);
        let phys = FixedPhysics::degree(Degree::Success);
        let ring = ItemId(2);
        // A closed chest with a ring in it.
        let mut x = mug_watched_by(&[]).with(ItemId(3), XItem::new("chest", ItemKind::Container, Slot::Place, Ent::Place(here), 20.0).as_container()).with(ring, XItem::new("ring", ItemKind::Misc, Slot::In, Ent::Item(ItemId(3)), 0.01));
        x.visible.insert(ItemId(3));
        let opened = run(&XFrame::new(XCls::Open, p(1)).p(XEnt::Item(ItemId(3))), &x, &phys, &rc(XCls::Open));
        assert!(opened.ok, "{opened:?}");
        assert_eq!(known(&opened), vec![(p(1), format!("item:{ring}"))]);
        // A ring hidden in the room.
        let mut hidden = XItem::new("ring", ItemKind::Misc, Slot::Place, Ent::Place(here), 0.01);
        hidden.hidden = true;
        let found = run(&XFrame::new(XCls::Search, p(1)), &mug_watched_by(&[]).with(ring, hidden), &phys, &rc(XCls::Search));
        assert!(found.ok, "{found:?}");
        assert_eq!(known(&found), vec![(p(1), format!("item:{ring}"))]);
        // A gift to person 2.
        let own = XItem::new("ring", ItemKind::Misc, Slot::Hand, Ent::Actor(p(1)), 0.01).owned(p(1));
        let gift = run(&XFrame::new(XCls::Gift, p(1)).p(XEnt::Item(ring)).to(p(2)), &mug_watched_by(&[]).with(ring, own), &phys, &rc(XCls::Gift));
        assert!(gift.ok, "{gift:?}");
        assert_eq!(known(&gift), vec![(p(2), format!("gift.{}", p(1)))]);
        for r in [&opened, &found, &gift] {
            assert!(known(r).iter().all(|(_, key)| we_contracts::control::has_id_text(key)), "{r:?}");
        }
    }

    /// s13 6.3.4: the dark makes hiding one step harder, also when somebody watches.
    #[test]
    fn a_watched_hide_is_harder_in_the_dark() {
        let phys = sheets(&[1, 3]);
        for cls in [XCls::Hide, XCls::Appropriate] {
            let f = XFrame::new(cls, p(1)).p(XEnt::Item(ItemId(1)));
            let mut worse = 0;
            for n in 0..200 {
                let at = |lux: f64| {
                    let mut x = mug_watched_by(&[3]);
                    x.lux = Some(lux);
                    run(&f, &x, &phys, &RollCtx::new(FAMILY, cls.key(), p(1), None, 1000, n))
                };
                let (light, dark) = (at(500.0), at(0.5));
                let (l, d) = (light.degree.expect("rolled"), dark.degree.expect("rolled"));
                // The same dice: the dark never helps the roll, and never hides the act better.
                assert!(d <= l, "{} {n}: dark {d} light {l}", cls.key());
                assert!(light.detected.iter().all(|w| dark.detected.contains(w)), "{} {n}", cls.key());
                worse += usize::from(d < l);
            }
            assert!(worse > 0, "{}: the dark changed no roll", cls.key());
        }
    }

    #[test]
    fn a_haggle_without_a_sheet_is_a_gap_not_a_refusal() {
        let mut x = mug_watched_by(&[]);
        x.prices.insert("soap".into(), 10);
        x.things.insert(p(2), BTreeMap::from([("soap".to_string(), 4)]));
        let f = XFrame::new(XCls::Haggle, p(1)).p(good("soap")).src(XEnt::Person(p(2))).to(p(2));
        // Only the buyer has a sheet; only the seller has one.
        for with_sheet in [1, 2] {
            let r = run(&f, &x, &sheets(&[with_sheet]), &rc(XCls::Haggle));
            assert!(!r.ok, "{r:?}");
            assert_eq!(r.reason.as_deref(), Some("gap"), "{r:?}");
            assert_eq!(r.gaps, vec![Gap::new("sheet", &["persuasion"])]);
            assert!(r.effects.is_empty() && r.price.is_none(), "the act did nothing: {r:?}");
            assert_eq!(r.seconds, 0.0, "no round was held: {r:?}");
        }
        // Both sheets: the haggle is held, and a refusal is a refusal.
        let r = run(&f, &x, &sheets(&[1, 2]), &rc(XCls::Haggle));
        assert!(r.gaps.is_empty() && r.seconds > 0.0, "{r:?}");
        assert!(r.ok || r.reason.as_deref() == Some("trade.no_deal"), "{r:?}");
    }

    #[test]
    fn weighing_what_has_no_item_mass_is_refused_without_an_estimate() {
        let mut x = mug_watched_by(&[]);
        x.doors.insert(DoorId(1), XDoor { state: DoorState::Closed, inside: false, lockable: true, owner: None });
        let phys = FixedPhysics::degree(Degree::Success);
        for e in [XEnt::Person(p(2)), XEnt::Door(DoorId(1)), XEnt::Place(PlaceId(5)), XEnt::OwnBag] {
            // Alone, and next to a thing that can be weighed.
            for f in [XFrame::new(XCls::Weigh, p(1)).p(e.clone()), XFrame::new(XCls::Weigh, p(1)).p(XEnt::Item(ItemId(1))).p(e.clone())] {
                let r = run(&f, &x, &phys, &rc(XCls::Weigh));
                assert!(!r.ok, "{e:?}: {r:?}");
                assert_eq!(r.reason.as_deref(), Some("frame.wrong_patient"));
                assert_eq!(r.seconds, 0.0, "a wrong frame is no attempt");
                assert!(!r.effects.iter().any(|s| matches!(s, SocEffect::Estimate { .. })), "{r:?}");
            }
        }
        for e in [XEnt::Item(ItemId(1)), good("grain"), XEnt::Cash] {
            let r = run(&XFrame::new(XCls::Weigh, p(1)).p(e), &x, &phys, &rc(XCls::Weigh));
            assert!(r.ok && r.effects.iter().any(|s| matches!(s, SocEffect::Estimate { .. })), "{r:?}");
        }
    }

    #[test]
    fn every_weighed_patient_gets_the_estimate_of_its_own_mass() {
        let x = mug_watched_by(&[]).with(ItemId(2), XItem::new("sack", ItemKind::Misc, Slot::Hand, Ent::Actor(p(1)), 10.0));
        let phys = FixedPhysics::degree(Degree::Success);
        // Items, a counted good (3 x 1 kg) and coins (3 x 5 g), in both orders.
        let mut mix = [(XEnt::Item(ItemId(2)), 10.0), (good("grain"), 3.0 * GOOD_KG), (XEnt::Cash, 3.0 * COIN_KG), (XEnt::Item(ItemId(1)), 0.3)];
        for _ in 0..2 {
            let f = mix.iter().fold(XFrame::new(XCls::Weigh, p(1)).amount(3), |f, (e, _)| f.p(e.clone()));
            let r = run(&f, &x, &phys, &rc(XCls::Weigh));
            assert!(r.ok, "{r:?}");
            let got: Vec<_> = r.effects.iter().filter_map(|s| if let SocEffect::Estimate { about, est, .. } = s { Some((about.clone(), est.bucket)) } else { None }).collect();
            let want: Vec<_> = mix.iter().map(|(e, kg)| (format!("mass:{}", e.ent(&x).fact_word()), bucket(Scale::WeightHand, *kg, 0))).collect();
            assert_eq!(got, want);
            // An item is named by its id text, which an observation turns into a handle.
            assert!(got.iter().filter(|(about, _)| we_contracts::control::has_id_text(about)).count() >= 2, "{got:?}");
            mix.reverse();
        }
    }

    #[test]
    fn a_barter_against_cash_receives_the_coin() {
        let mut x = mug_watched_by(&[]).with(ItemId(2), XItem::new("cup", ItemKind::Misc, Slot::Hand, Ent::Actor(p(1)), 0.3).owned(p(1)));
        x.cash.insert(p(2), 4);
        let mut f = XFrame::new(XCls::Barter, p(1)).p(XEnt::Item(ItemId(2))).to(p(2));
        f.material = Some(XEnt::Cash);
        let phys = FixedPhysics::degree(Degree::Success);
        let r = run(&f, &x, &phys, &rc(XCls::Barter));
        assert!(r.ok, "{r:?}");
        assert!(r.effects.contains(&SocEffect::Owner { item: Ent::Item(ItemId(2)), to: Some(p(2)) }), "{r:?}");
        assert!(r.effects.contains(&SocEffect::Money { from: Ent::Actor(p(2)), to: Ent::Actor(p(1)), amount: 1 }), "{r:?}");
        // The other side has no coin: nothing changes hands.
        x.cash.insert(p(2), 0);
        let r = run(&f, &x, &phys, &rc(XCls::Barter));
        assert_eq!(r.reason.as_deref(), Some("trade.other_has_none"), "{r:?}");
        assert!(!r.effects.iter().any(|s| matches!(s, SocEffect::Item { .. } | SocEffect::Owner { .. } | SocEffect::Money { .. })), "{r:?}");
    }

    #[test]
    fn a_patient_of_a_wrong_kind_is_refused_and_delegates_stay() {
        let mut x = mug_watched_by(&[]);
        x.doors.insert(DoorId(1), XDoor { state: DoorState::Closed, inside: false, lockable: true, owner: None });
        for cls in [XCls::Take, XCls::Unpack, XCls::Hide, XCls::Steal, XCls::Appropriate, XCls::Open] {
            let v = judge(&XFrame::new(cls, p(1)).p(XEnt::Person(p(2))), &x);
            assert_eq!(v.refusal.map(|r| (r.reason, r.attempt)), Some((XReason::WrongPatient, false)), "{}", cls.key());
        }
        assert!(judge(&XFrame::new(XCls::Tie, p(1)).p(XEnt::Person(p(2))), &x).delegate.is_some());
        assert!(judge(&XFrame::new(XCls::Break, p(1)).p(XEnt::Door(DoorId(1))), &x).delegate.is_some());
        assert!(judge(&XFrame::new(XCls::Open, p(1)).p(XEnt::Door(DoorId(1))), &x).ok());
        assert!(judge(&XFrame::new(XCls::Search, p(1)).p(XEnt::Person(p(2))), &x).ok());
    }

    /// s13 6.3.1 roles gate, the whole table: which kinds each class accepts as its patient.
    #[test]
    fn every_class_accepts_only_its_kinds_of_patient() {
        let mut x = mug_watched_by(&[]);
        x.doors.insert(DoorId(1), XDoor { state: DoorState::Closed, inside: false, lockable: true, owner: None });
        let kinds = [
            ("item", XEnt::Item(ItemId(1))),
            ("door", XEnt::Door(DoorId(1))),
            ("person", XEnt::Person(p(2))),
            ("counted", good("grain")),
            ("cash", XEnt::Cash),
            ("own_bag", XEnt::OwnBag),
            ("place", XEnt::Place(PlaceId(5))),
        ];
        for cls in XCls::ALL.iter().copied() {
            use XCls as C;
            let want: &[&str] = match cls {
                C::Take | C::TakeOut | C::Weigh | C::Give | C::Gift | C::Lend | C::Return | C::Steal | C::Share => &["item", "counted", "cash"],
                C::Discard | C::Barter | C::Buy | C::Sell | C::Haggle => &["item", "counted"],
                C::Open | C::Close | C::Lock | C::Unlock => &["item", "door", "own_bag"],
                C::Unpack => &["item", "own_bag"],
                C::Put | C::PutIn | C::Pack | C::Hide | C::Untie | C::Appropriate => &["item"],
                // Binding a person and kicking a door in are delegated.
                C::Tie => &["item", "person"],
                C::Break => &["item", "door"],
                C::Search | C::Find | C::Pay | C::Borrow => &["item", "door", "person", "counted", "cash", "own_bag", "place"],
            };
            let accepted: Vec<&str> = kinds
                .iter()
                .filter(|(_, e)| {
                    // A person as the source: buying from nobody is delegated to the shop before the gate.
                    let v = judge(&XFrame::new(cls, p(1)).p(e.clone()).src(XEnt::Person(p(2))), &x);
                    v.refusal.is_none_or(|r| r.reason != XReason::WrongPatient)
                })
                .map(|(k, _)| *k)
                .collect();
            assert_eq!(accepted, want, "{}", cls.key());
        }
    }

    /// s13 6.3.1 "own bag counts as container", 6.3.7 "unpack: untie, take each, put down".
    #[test]
    fn unpacking_puts_down_what_is_inside_the_own_bag_or_a_container() {
        let here = Ent::Place(PlaceId(5));
        let cup = |slot, holder| XItem::new("cup", ItemKind::Misc, slot, holder, 0.3);
        let mut hidden = cup(Slot::Bag, Ent::Actor(p(1)));
        hidden.hidden = true;
        let mut in_chest = cup(Slot::In, Ent::Item(ItemId(8)));
        in_chest.hidden = true;
        let x = mug_watched_by(&[])
            .with(ItemId(2), cup(Slot::Bag, Ent::Actor(p(1))))
            .with(ItemId(3), hidden)
            // Not in the own bag: in the hand, and in the bag of another person.
            .with(ItemId(4), cup(Slot::Hand, Ent::Actor(p(1))))
            .with(ItemId(5), cup(Slot::Bag, Ent::Actor(p(2))))
            // A purse in the bag comes out with what it holds.
            .with(ItemId(6), XItem::new("purse", ItemKind::Container, Slot::Bag, Ent::Actor(p(1)), 0.1).as_container())
            .with(ItemId(7), cup(Slot::In, Ent::Item(ItemId(6))))
            .with(ItemId(8), XItem::new("chest", ItemKind::Container, Slot::Place, here.clone(), 20.0).as_container())
            .with(ItemId(9), in_chest);
        let phys = FixedPhysics::degree(Degree::Success);
        for (patient, from, moved, shown) in [(XEnt::OwnBag, Ent::Actor(p(1)), vec![2, 3, 6], 3), (XEnt::Item(ItemId(8)), Ent::Item(ItemId(8)), vec![9], 9)] {
            let f = XFrame::new(XCls::Unpack, p(1)).p(patient);
            assert!(judge(&f, &x).ok(), "{f:?}");
            let r = run(&f, &x, &phys, &rc(XCls::Unpack));
            assert!(r.ok && r.seconds > 0.0, "{r:?}");
            let got: Vec<_> = r.effects.iter().filter(|e| matches!(e, SocEffect::Item { .. })).cloned().collect();
            let want: Vec<_> = moved.into_iter().map(|i| SocEffect::Item { item: Ent::Item(ItemId(i)), from: Some(from.clone()), to: here.clone(), slot: Some("place".into()) }).collect();
            assert_eq!(got, want);
            // What lies in the open is hidden no more.
            let state: Vec<_> = r.effects.iter().filter(|e| matches!(e, SocEffect::State { .. })).cloned().collect();
            assert_eq!(state, [SocEffect::State { who: Ent::Item(ItemId(shown)), key: "hidden".into(), on: false, vals: Vals::new() }]);
        }
    }

    /// Money for money is no trade: nothing is paid when the frame names no thing to hand over.
    #[test]
    fn cash_is_never_the_thing_traded() {
        let mut x = mug_watched_by(&[]);
        x.cash = BTreeMap::from([(p(1), 9), (p(2), 9)]);
        let phys = FixedPhysics::degree(Degree::Success);
        for cls in [XCls::Buy, XCls::Sell, XCls::Haggle] {
            let f = XFrame::new(cls, p(1)).p(XEnt::Cash).src(XEnt::Person(p(2))).to(p(2)).amount(5);
            let r = run(&f, &x, &phys, &rc(cls));
            assert!(!r.ok, "{r:?}");
            assert_eq!(r.reason.as_deref(), Some("frame.wrong_patient"), "{}", cls.key());
            assert!(!r.effects.iter().any(|s| matches!(s, SocEffect::Money { .. } | SocEffect::State { .. })), "{r:?}");
        }
    }

    #[test]
    fn a_thing_is_put_only_into_a_container_or_the_own_bag() {
        let held = |size| XItem::new("cup", ItemKind::Misc, Slot::Hand, Ent::Actor(p(1)), 0.3).owned(p(1)).sized(size);
        let mut x = mug_watched_by(&[]).with(ItemId(2), held(ItemSize::Small)).with(ItemId(3), held(ItemSize::Huge));
        x = x.with(ItemId(4), XItem::new("chest", ItemKind::Container, Slot::Place, Ent::Place(PlaceId(5)), 20.0).as_container());
        x.doors.insert(DoorId(1), XDoor { state: DoorState::Open, inside: false, lockable: true, owner: None });
        // A chest in the room that the actor has not seen.
        x.items.insert(ItemId(5), x.items[&ItemId(4)].clone());
        let phys = FixedPhysics::degree(Degree::Success);
        for cls in [XCls::PutIn, XCls::Pack] {
            let go = |item: u64, dest: Option<XEnt>| {
                let mut f = XFrame::new(cls, p(1)).p(XEnt::Item(ItemId(item)));
                f.destination = dest;
                run(&f, &x, &phys, &rc(cls))
            };
            let wrong = "frame.wrong_destination";
            for (item, dest, reason) in [
                (2, Some(XEnt::Place(PlaceId(5))), wrong),
                (2, Some(XEnt::Person(p(2))), wrong),
                (2, Some(XEnt::Door(DoorId(1))), wrong),
                (2, Some(XEnt::Cash), wrong),
                (2, Some(good("grain")), wrong),
                (2, None, "frame.no_destination"),
                (2, Some(XEnt::Item(ItemId(99))), "world.no_such"),
                (2, Some(XEnt::Item(ItemId(5))), "sense.unseen"),
                (2, Some(XEnt::Item(ItemId(1))), "thing.not_container"),
                (3, Some(XEnt::OwnBag), "thing.does_not_fit"),
            ] {
                let r = go(item, dest.clone());
                assert!(!r.ok, "{} {dest:?}: {r:?}", cls.key());
                assert_eq!(r.reason.as_deref(), Some(reason), "{} {dest:?}", cls.key());
                assert!(!r.effects.iter().any(|s| matches!(s, SocEffect::Item { .. })), "{r:?}");
            }
            for (dest, to, slot) in [(XEnt::OwnBag, Ent::Actor(p(1)), "bag"), (XEnt::Item(ItemId(4)), Ent::Item(ItemId(4)), "in")] {
                let r = go(2, Some(dest));
                assert!(r.ok, "{r:?}");
                assert!(r.effects.contains(&SocEffect::Item { item: Ent::Item(ItemId(2)), from: Some(Ent::Actor(p(1))), to, slot: Some(slot.to_string()) }), "{r:?}");
            }
        }
    }

    /// A counted good is a catalogue key (s13 6.1): a name that is none does not make a frame, and two
    /// goods never share one estimate.
    #[test]
    fn a_counted_good_has_a_valid_key_of_its_own() {
        assert!(serde_json::from_str::<XEnt>(r#"{"counted":"Rye Bread"}"#).is_err());
        assert_eq!(serde_json::from_str::<XEnt>(r#"{"counted":"rye_bread"}"#).expect("valid key"), good("rye_bread"));
        let f = XFrame::new(XCls::Weigh, p(1)).p(good("rye_bread")).p(good("salt_fish"));
        let r = run(&f, &mug_watched_by(&[]), &FixedPhysics::degree(Degree::Success), &rc(XCls::Weigh));
        let about: Vec<_> = r.effects.iter().filter_map(|s| if let SocEffect::Estimate { about, .. } = s { Some(about.as_str()) } else { None }).collect();
        assert_eq!(about, ["mass:g.rye_bread", "mass:g.salt_fish"]);
    }
}
