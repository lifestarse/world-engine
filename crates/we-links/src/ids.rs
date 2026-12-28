//! Typed identifiers of the link layer: links, actions (verbs), ports, fires, targets (w2 2.1, 2.5, 8).

use serde::{Deserialize, Serialize};
use we_contracts::keys::{ItemId, PlaceId, ZoneId};
use we_core::id::ActorId;

/// One link (subsystem glued into the scene). Declaration order IS the run order (w2 3.1: the
/// Python lexicographic module order, with the family links folded into `Acts`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkId {
    /// Witness signatures and the generic process runner (link_acts minus the 3.14 dispatcher).
    Acts,
    Approach,
    Beast,
    Body,
    Creatures,
    Fight,
    Fire,
    FireActs,
    GearHands,
    Hazards,
    ItemsActs,
    Knowledge,
    Perception,
    Society,
    Space,
    Touch,
    WaterActs,
    WorldData,
}

/// Explicit order of all links (w2 3.1, bug 7.5: no order by file name).
pub const LINK_ORDER: [LinkId; 18] = [
    LinkId::Acts,
    LinkId::Approach,
    LinkId::Beast,
    LinkId::Body,
    LinkId::Creatures,
    LinkId::Fight,
    LinkId::Fire,
    LinkId::FireActs,
    LinkId::GearHands,
    LinkId::Hazards,
    LinkId::ItemsActs,
    LinkId::Knowledge,
    LinkId::Perception,
    LinkId::Society,
    LinkId::Space,
    LinkId::Touch,
    LinkId::WaterActs,
    LinkId::WorldData,
];

/// The load-bearing order dependencies of w2 3.1, asserted at registry build.
pub const ORDER_CONSTRAINTS: [(LinkId, LinkId, &str); 9] = [
    (
        LinkId::Fire,
        LinkId::FireActs,
        "fire.scene_start sets the store before fire_acts adds place fires",
    ),
    (
        LinkId::Fight,
        LinkId::Space,
        "fight.resolve syncs the arena before space moves",
    ),
    (
        LinkId::Perception,
        LinkId::Space,
        "perception.resolve sets bg_sources before space reads them",
    ),
    (
        LinkId::Acts,
        LinkId::Body,
        "perceive chain: witness signatures before wake",
    ),
    (
        LinkId::Body,
        LinkId::Hazards,
        "perceive chain: wake before hazard signs",
    ),
    (
        LinkId::Hazards,
        LinkId::Perception,
        "perceive chain: hazard signs are subject to attention",
    ),
    (
        LinkId::Perception,
        LinkId::Society,
        "perceive chain: society guesses on noticed percepts only",
    ),
    (
        LinkId::Body,
        LinkId::Fire,
        "body fear from new wounds before fire adds burn wounds",
    ),
    (
        LinkId::Beast,
        LinkId::Fight,
        "beast info before the fight env",
    ),
];

/// Actions (verbs) contributed by links (w2 8: typed instead of verb strings).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionId {
    FireKindle,
    FireFeed,
    FireSet,
    FireTorch,
    FireQuench,
    FireFlee,
    FireStepAway,
    Approach,
    Touch,
    CheckBreath,
    PressWound,
    Draw,
    Stow,
    Drop,
    ShowPalm,
    Order,
    Hearten,
    Hold,
    Charge,
    Incite,
    Intimidate,
    CaptiveAccept,
    CaptiveDisarm,
    CaptiveBind,
    CaptiveGuard,
    CaptiveRelease,
    Chase,
    Drink,
    TakeSubstance,
}

/// Ports (executors used by the action pipeline, w2 2.5).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortId {
    FireIgnite,
    FireKindle,
    FireFeed,
    FireExtinguish,
    FireQuench,
    FireSet,
    FireCarry,
    FireHeat,
    FireFan,
    FireDry,
    FireWarm,
    FireLight,
    WaterDraw,
    WaterCarry,
    WaterPour,
    WaterDam,
    WaterDig,
    WaterDrain,
    WaterBreakIce,
    WaterWallow,
    WaterDry,
    HazardAt,
    HazardShelter,
    CreatureReact,
    FightMove,
    ItemsAct,
    ItemsProps,
    ExchangeTransfer,
    LawQualify,
    ActsRoll,
    ActsTraces,
}

impl PortId {
    /// Every declared port (the Python PORTS tuple).
    pub const ALL: [PortId; 31] = [
        PortId::FireIgnite,
        PortId::FireKindle,
        PortId::FireFeed,
        PortId::FireExtinguish,
        PortId::FireQuench,
        PortId::FireSet,
        PortId::FireCarry,
        PortId::FireHeat,
        PortId::FireFan,
        PortId::FireDry,
        PortId::FireWarm,
        PortId::FireLight,
        PortId::WaterDraw,
        PortId::WaterCarry,
        PortId::WaterPour,
        PortId::WaterDam,
        PortId::WaterDig,
        PortId::WaterDrain,
        PortId::WaterBreakIce,
        PortId::WaterWallow,
        PortId::WaterDry,
        PortId::HazardAt,
        PortId::HazardShelter,
        PortId::CreatureReact,
        PortId::FightMove,
        PortId::ItemsAct,
        PortId::ItemsProps,
        PortId::ExchangeTransfer,
        PortId::LawQualify,
        PortId::ActsRoll,
        PortId::ActsTraces,
    ];
}

/// Why a port refused.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortFail {
    NoFire,
    NoItem,
    NoContainer,
    NoWater,
    NoRain,
    NoEcon,
    NoAir,
    NoLight,
    NoBody,
    NoMedium,
    NoEnv,
    NoCreature,
    NoVerb,
    NoPort,
    NoReach,
    /// No words could pass: the speaker cannot speak, or no listener could take the words in.
    NoWords,
    /// The body of his species cannot do this at all.
    Species,
    Wet,
    Transfer(String),
}

/// A fire of a scene (w2 5 'FireId'): world place fires, kindled, cloth, things, hand-held, the room
/// fire and the grass grid cells.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireId {
    /// "fire:w<n>": a place fire from the world (hearth, lamp, hazard).
    World(u32),
    /// "fire:k<n>": kindled by an actor.
    Kindled(u32),
    /// "fire:c<n>": burning clothes (carried by a person).
    Cloth(u32),
    /// "fire:t<n>": a burning thing.
    Thing(u32),
    /// "fire:hand:<item>": a lit item in a hand.
    Hand(ItemId),
    /// "fire:room": the room fire of the scene place.
    Room,
    /// "fire:g<i>_<j>": a grass grid cell.
    Grass(u16, u16),
}

impl FireId {
    /// Stable text form.
    pub fn code(&self) -> String {
        match self {
            FireId::World(n) => format!("fire:w{n}"),
            FireId::Kindled(n) => format!("fire:k{n}"),
            FireId::Cloth(n) => format!("fire:c{n}"),
            FireId::Thing(n) => format!("fire:t{n}"),
            FireId::Hand(i) => format!("fire:hand:{}", i.0),
            FireId::Room => "fire:room".to_string(),
            FireId::Grass(i, j) => format!("fire:g{i}_{j}"),
        }
    }
}

/// The target of an offer, intent or result (typed ids, never words: w2 8).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    #[default]
    None,
    Myself,
    Actor(ActorId),
    Item(ItemId),
    Fire(FireId),
    /// The building (room fire).
    House,
    /// The grass of a field place.
    Grass,
    Place(PlaceId),
    Zone(ZoneId),
    /// All present (an order to everybody).
    All,
}

impl Target {
    pub fn actor(&self) -> Option<ActorId> {
        match self {
            Target::Actor(a) => Some(*a),
            _ => None,
        }
    }
    pub fn item(&self) -> Option<ItemId> {
        match self {
            Target::Item(i) => Some(*i),
            _ => None,
        }
    }
    pub fn fire(&self) -> Option<FireId> {
        match self {
            Target::Fire(f) => Some(*f),
            _ => None,
        }
    }
}
