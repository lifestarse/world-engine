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
        ItemKind::Clothing | ItemKind::Container | ItemKind::Misc | ItemKind::Float => {
            Difficulty::Average
        }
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
    let c = |holds, openable, lockable, starts_open| ContainerSpec {
        holds,
        openable,
        lockable,
        starts_open,
    };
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
    /// \[NEW\] He has accepted this very offer.
    #[serde(default)]
    pub agreed: bool,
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
    /// Counted goods by person: soap and water, no food.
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
    /// Settlement prices by good, for one piece, and by the spec of a thing, for the thing as it is.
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

/// Entities of the frame.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XEnt {
    Item(ItemId),
    Door(DoorId),
    Person(ActorId),
    /// A counted good of the household ("soap", "water"). Food is no counted good: it is an item, and a frame
    /// that counts it is refused.
    Counted(GoodId),
    Cash,
    /// The actor's own bag.
    OwnBag,
    Place(PlaceId),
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

#[cfg(test)]
mod tests;

mod model;
pub use model::*;

mod judge;
pub use judge::*;

mod check_offence_cost;
pub use check_offence_cost::*;

mod run;
pub use run::*;

mod offer;
pub use offer::*;
