//! Family motion (s13 4): moving oneself and loads, for humans and beasts, with one pipeline. Walk, run,
//! approach, retreat, travel, swim, dive, climb over, carry, pull out, sidestep, turn and crouch are
//! delegated to the body / locomotion layer; the 21 own classes (crawl ... fly) are judged, priced and
//! resolved here. Roles bind only to entities the actor perceives (the perception filter).

use crate::common::*;
use crate::violence::keyed_enum;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_acts::Prim;
use we_contracts::scales::{Posture, RefuseReason, Role, TargetKind, WoundKind};
use we_core::id::ActorId;
use we_core::math;
use we_core::scale::{Degree, Difficulty, SkillId};
use we_body::locomotion::{self as loco, Carrier, DragEnv, Gait, Ground, MoveEnv, MoverView};
use we_body::params::BodyParams;

pub const FAMILY: &str = "motion";

// ---------------------------------------------------------------------------------------------
// rates.json (embedded; sources kept)
// ---------------------------------------------------------------------------------------------

/// Standard gravity, m/s2: the reference the jump heights below were measured at, never the gravity of a place
/// (`MFacts::g`).
pub use we_core::units::G0;
/// Standing long jump ~1.1-1.25 x stature (GTO/Eurofit norms).
pub const JUMP_STANDING_OF_HEIGHT: f64 = 1.15;
/// Take-off angle, deg (Hay 1993; Linthorne 2001).
pub const JUMP_TAKEOFF_DEG: f64 = 20.0;
/// Take-off speed as a share of sprint speed.
pub const JUMP_TAKEOFF_OF_RUN: f64 = 0.9;
/// Counter-movement jump height, m (CMJ 0.3-0.6 m, Bosco).
pub const JUMP_UP_M: f64 = 0.45;
pub const JUMP_MARGIN_EASY: f64 = 0.6;
pub const JUMP_MARGIN_AVERAGE: f64 = 0.8;
pub const JUMP_MARGIN_HARD: f64 = 0.95;
pub const JUMP_MARGIN_MAX: f64 = 1.15;
pub const JUMP_SECONDS: f64 = 1.5;
/// Run-up room needed for a running jump, m [estimate].
pub const JUMP_RUNUP_M: f64 = 10.0;
/// Ford h x v thresholds, m2/s (danger at > 0.6 for adults, Jonkman & Penning-Rowsell 2008; Abt et al.
/// 1989: 0.7-2.1 for trained subjects; mass scaling [estimate]).
pub const FORD_HV_SAFE: f64 = 0.3;
pub const FORD_HV_LIMIT: f64 = 0.6;
pub const FORD_HV_SWEPT: f64 = 1.2;
pub const FORD_REF_MASS_KG: f64 = 70.0;
/// Whole-body push versus one-hand max force [estimate].
pub const PUSH_OF_MAX_FORCE: f64 = 1.5;
pub const LIFT_BASE_S: f64 = 1.0;
pub const LIFT_PER_KG_S: f64 = 0.05;
pub const LOAD_BASE_S: f64 = 3.0;
pub const LOAD_PER_KG_S: f64 = 0.08;
/// A horse carries ~20 % of body mass without harm (Powell et al. 2008, J Equine Vet Sci; limit 25-30 %).
pub const RIDER_FRAC_OK: f64 = 0.2;
pub const RIDER_FRAC_MAX: f64 = 0.3;
pub const MOUNT_S: f64 = 8.0;
pub const DISMOUNT_S: f64 = 3.0;
/// Fall height from a mount, m.
pub const MOUNT_HEIGHT_M: f64 = 1.5;
/// Rowing without oars.
pub const ROW_HANDS_FRAC: f64 = 0.3;
pub const SAIL_WIND_FRAC: f64 = 0.35;
/// Hull speed 1.34 sqrt(LWL[ft]) kn (Froude): a 5 m boat ~2.5 m/s.
pub const SAIL_HULL_MS: f64 = 2.5;
pub const WIND_MIN_MS: f64 = 1.5;
pub const WIND_HARD_MS: f64 = 10.0;
pub const WIND_EXTREME_MS: f64 = 15.0;
pub const FOLLOW_KEEP_M: f64 = 4.0;
pub const LEAD_REACH_M: f64 = 1.5;
pub const SNEAK_KMH: f64 = 3.2;
/// Oxygen per MET, ml/kg/min.
pub const VO2_PER_MET: f64 = 3.5;
/// Energy per litre of O2, kJ [unverified: 20.1 kJ/L ~ 4.8 kcal/L].
pub const O2_KJ_PER_L: f64 = 20.1;
/// Gross mechanical efficiency of pushing [unverified].
pub const GROSS_EFF: f64 = 0.2;
/// MET of hard pushing used for the mechanical power [unverified].
pub const PUSH_MET: f64 = 6.0;

keyed_enum!(
    /// Ground surfaces of the rates tables.
    MSurface { Floor => "floor", Asphalt => "asphalt", Road => "road", Soil => "soil", Grass => "grass", Mud => "mud", Snow => "snow",
        Ice => "ice", Sand => "sand", Bottom => "bottom", Stones => "stones" });

impl MSurface {
    /// Rolling resistance (order-of-magnitude reference; cross-checked against Baker 1903 table 8 22;
    /// sand 0.3 kept though 3x Baker's upper bound).
    pub fn crr(self) -> f64 {
        match self {
            MSurface::Floor => 0.01,
            MSurface::Asphalt => 0.015,
            MSurface::Road => 0.02,
            MSurface::Soil => 0.05,
            MSurface::Grass => 0.08,
            MSurface::Mud => 0.15,
            MSurface::Snow => 0.1,
            MSurface::Ice => 0.01,
            MSurface::Sand => 0.3,
            MSurface::Bottom => 0.2,
            MSurface::Stones => 0.1,
        }
    }
    /// Sliding friction (used for push of non-rolling loads and drag; PY bug 7: was unused).
    pub fn mu(self) -> f64 {
        match self {
            MSurface::Floor => 0.4,
            MSurface::Asphalt | MSurface::Road | MSurface::Sand | MSurface::Stones => 0.6,
            MSurface::Soil => 0.55,
            MSurface::Grass => 0.45,
            MSurface::Mud => 0.4,
            MSurface::Snow => 0.12,
            MSurface::Ice => 0.05,
            MSurface::Bottom => 0.5,
        }
    }
    /// Trace fade hours.
    pub fn fade_h(self) -> f64 {
        match self {
            MSurface::Mud => 72.0,
            MSurface::Snow => 48.0,
            MSurface::Sand => 24.0,
            MSurface::Soil => 12.0,
            MSurface::Grass => 6.0,
            MSurface::Floor | MSurface::Ice => 2.0,
            MSurface::Asphalt | MSurface::Stones => 1.0,
            MSurface::Road => 4.0,
            MSurface::Bottom => 0.0,
        }
    }

}

/// Climb rate by tag, m/s vertical (ladder 0.3-0.5 m/s, Kines 2002 order of magnitude; amateur rock 3-6
/// m/min; rest [estimate]), in tag priority order.
pub const CLIMB_TAGS: [(&str, f64, Difficulty); 7] = [
    ("ladder", 0.35, Difficulty::Routine),
    ("tree", 0.15, Difficulty::Easy),
    ("rope", 0.2, Difficulty::Hard),
    ("rock", 0.07, Difficulty::Hard),
    ("wall", 0.06, Difficulty::VeryHard),
    ("ice", 0.03, Difficulty::Extreme),
    ("climbable", 0.12, Difficulty::Average),
];

// ---------------------------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Motion classes: 13 delegated, 21 own.
    MCls {
        Walk => "walk", Run => "run", Approach => "approach", Retreat => "retreat", Travel => "travel", Swim => "swim", Dive => "dive",
        ClimbOver => "climb_over", Carry => "carry", PullOut => "pull_out", Sidestep => "sidestep", Turn => "turn", Crouch => "crouch",
        Crawl => "crawl", Sneak => "sneak", Climb => "climb", ClimbDown => "climb_down", Jump => "jump", Ford => "ford", Drag => "drag",
        Roll => "roll", Push => "push", Lift => "lift", Load => "load", Unload => "unload", Mount => "mount", Dismount => "dismount",
        Ride => "ride", Drive => "drive", Row => "row", Sail => "sail", Lead => "lead", Follow => "follow", Fly => "fly",
    });

keyed_enum!(
    /// Entity kinds the roles accept.
    EntKind { Person => "person", Beast => "beast", Thing => "thing", Zone => "zone", Exit => "exit", Place => "place" });

keyed_enum!(
    /// Manners.
    MManner { Away => "away", Toward => "toward", Up => "up", Down => "down", Stealth => "stealth", Fast => "fast", Slow => "slow" });

keyed_enum!(
    /// Species abilities.
    Ability { Run => "run", Swim => "swim", Fly => "fly" });

keyed_enum!(
    /// Pace kinds.
    PaceKind { Loco => "loco", Crawl => "crawl", Sneak => "sneak", Climb => "climb", Jump => "jump", Wade => "wade", Drag => "drag",
        Roll => "roll", Push => "push", Lift => "lift", Fixed => "fixed", Mount => "mount", Vehicle => "vehicle", Row => "row",
        Sail => "sail", Lead => "lead", Follow => "follow", Fly => "fly", Delegate => "delegate" });

keyed_enum!(
    /// What the base difficulty depends on.
    DiffBy { ClimbSurface => "climb_surface", JumpMargin => "jump_margin", FordFlow => "ford_flow", WaterFlow => "water_flow",
        Wind => "wind", MountTemper => "mount_temper" });

keyed_enum!(
    /// Motion traces.
    MTrace { Footprints => "footprints", FootprintsDeep => "footprints_deep", FootprintsLight => "footprints_light",
        CrawlMarks => "crawl_marks", Scuffs => "scuffs", Landing => "landing", WetPrints => "wet_prints", DragFurrow => "drag_furrow",
        DragMarks => "drag_marks", RollTrack => "roll_track", Hoofprints => "hoofprints", WheelRuts => "wheel_ruts", Wake => "wake" });

/// Keys of the delegate map.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DelKey {
    Any,
    Place,
    WorldPlace,
    Toward,
    Away,
    Person,
    PickUp,
}

/// One class of the motion table.
#[derive(Clone, Debug, PartialEq)]
pub struct MClass {
    pub cls: MCls,
    pub delegate: &'static [(DelKey, Subsystem, &'static str)],
    pub legs: bool,
    pub awake: bool,
    pub limbs_any: bool,
    pub hands: u8,
    pub ability: Option<Ability>,
    /// Some(true) = land, Some(false) = water.
    pub land: Option<bool>,
    pub not_lying: bool,
    pub riding: bool,
    pub elevated: bool,
    pub patient: bool,
    pub sees_patient: bool,
    pub reach_patient: bool,
    pub patient_tags_any: &'static [&'static str],
    pub target_tags_any: &'static [&'static str],
    pub dest_tags_any: &'static [&'static str],
    pub patient_in_source: bool,
    pub mount: bool,
    /// "cart" or "boat".
    pub vehicle: Option<&'static str>,
    pub draft: bool,
    pub boat_in_water: bool,
    pub boat_tags_any: &'static [&'static str],
    pub water_path: bool,
    pub wind: bool,
    pub pace: PaceKind,
    pub met: Met,
    pub skill: Option<SkillId>,
    pub difficulty: Option<Difficulty>,
    pub diff_by: Option<DiffBy>,
    pub trace: Option<MTrace>,
    pub process: bool,
    pub loud: u8,
    pub stealth: bool,
    pub low: bool,
    pub prims: &'static [Prim],
    pub verbnet: &'static str,
}

const ATH: Option<SkillId> = Some(SkillId::ATHLETICS);

/// Temper of a beast.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Temper {
    Tame,
    Known,
    Wild,
    Afraid,
    Hurt,
}

/// Footing of the place.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MFooting {
    #[default]
    Good,
    Poor,
    Ice,
}

/// Locomotion speeds of a body, m/s (from the body crate for this place and load; None = gap).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Speeds {
    pub walk: Option<f64>,
    pub run: Option<f64>,
    pub crawl: Option<f64>,
    pub sprint: Option<f64>,
}

/// The moving actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MActor {
    pub id: ActorId,
    #[serde(default)]
    pub beast: bool,
    pub alive: bool,
    pub conscious: bool,
    #[serde(default)]
    pub asleep: bool,
    pub posture: Posture,
    /// Free hands.
    pub hands: u8,
    pub hands_max: u8,
    /// Hand function 0..1.
    pub hand_fn: f64,
    pub legs: bool,
    pub mass_kg: f64,
    pub height_m: f64,
    #[serde(default)]
    pub load_kg: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub riding: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aboard: Option<Ent>,
    #[serde(default)]
    pub elevated_m: f64,
    #[serde(default)]
    pub in_water: bool,
    pub wade_max_m: f64,
    pub one_hand_kg: f64,
    #[serde(default)]
    pub abilities: BTreeSet<Ability>,
    #[serde(default)]
    pub holds_oar: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fly_ms: Option<f64>,
    #[serde(default)]
    pub speeds: Speeds,
    /// One-hand maximal force, N (body.hold.max_force_n).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_force_n: Option<f64>,
    /// Carry limit, kg (body.carry.carry_plan limit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carry_limit_kg: Option<f64>,
}

/// Water at the place.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct MWater {
    pub depth_m: f64,
    pub flow_ms: f64,
}

/// The place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MPlace {
    /// true = land, false = water.
    pub land: bool,
    #[serde(default)]
    pub indoors: bool,
    pub surface: MSurface,
    #[serde(default)]
    pub slope_deg: f64,
    #[serde(default)]
    pub footing: MFooting,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lux: Option<f64>,
    #[serde(default)]
    pub wind_ms: f64,
    #[serde(default)]
    pub rain_mm_h: f64,
    #[serde(default)]
    pub water: MWater,
    /// Run-up room, m.
    #[serde(default)]
    pub room_m: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<we_core::id::PlaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xy: Option<we_core::geo::Xy>,
}

/// An entity the actor perceives (only perceived entities are in the facts).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PEnt {
    pub kind: EntKind,
    pub id: Ent,
    pub seen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dist_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass_kg: Option<f64>,
    #[serde(default)]
    pub tags: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temper: Option<Temper>,
    /// Walking speed of a creature (led, mounted or draft), m/s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walk_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crossing_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_ms: Option<f64>,
    #[serde(default)]
    pub in_water: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<Ent>,
    /// A cart's draft beast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<Ent>,
    /// Boat transport speed, m/s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boat_ms: Option<f64>,
}

/// A running motion process.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct MProcess {
    pub done_m: f64,
    pub total_m: f64,
}

/// Motion facts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MFacts {
    pub actor: MActor,
    pub place: MPlace,
    pub ents: BTreeMap<Ent, PEnt>,
    pub step_s: f64,
    /// Gravity of the planet, m/s2 (None = gap for every act that needs it: jump, drag, push, roll and drive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g: Option<f64>,
    #[serde(default)]
    pub in_scene: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<MProcess>,
}

/// A motion frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MFrame {
    pub cls: MCls,
    pub actor: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patient: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manner: Option<MManner>,
    /// Metres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<f64>,
}

/// Plan steps (primitive, manner) or one delegate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MPlan {
    Plan(Vec<(Prim, Option<MManner>)>),
    Delegate(Delegate),
}

// ---------------------------------------------------------------------------------------------
// Judge (s13 4.3.2)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Motion refusals.
    MReason { Unconscious => "unconscious", Asleep => "asleep", SpeciesCannot => "species_cannot", NoLegs => "no_legs",
        NoHands => "no_hands", HandsBusy => "hands_busy", Lying => "lying", AlreadyRiding => "already_riding", NotRiding => "not_riding",
        NotHigh => "not_high", NotVisible => "not_visible", Unclear => "unclear", Nothing => "nothing", NoTarget => "no_target",
        SelfTarget => "self", WontRoll => "wont_roll", NothingToGrip => "nothing_to_grip", Nowhere => "nowhere", NotThere => "not_there",
        CantReach => "cant_reach", NoBeast => "no_beast", BeastTooSmall => "beast_too_small", NoBoat => "no_boat", NoCart => "no_cart",
        NoTeam => "no_team", BoatOnLand => "boat_on_land", NoSail => "no_sail", WrongMediumWater => "wrong_medium_water",
        WrongMediumLand => "wrong_medium_land", NoFord => "no_ford", TooDeep => "too_deep", NoWind => "no_wind", CantMove => "cant_move",
        CantLift => "cant_lift" });

/// Jump numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JumpCalc {
    pub margin: f64,
    pub drop_m: f64,
    pub into_water: bool,
    pub reach_m: f64,
}

// ---------------------------------------------------------------------------------------------
// Cost (s13 4.3.4)
// ---------------------------------------------------------------------------------------------

/// Cost of one motion.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct MCost {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    pub speed_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metres: Option<f64>,
    #[serde(default)]
    pub up_m: f64,
    pub met: Option<Met>,
    /// The MET a body model computed for this motion (drag: body.carry.drag_plan); when set it is the
    /// motion's MET and `met` is only its catalogue key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub met_value: Option<f64>,
    #[serde(default)]
    pub process: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refuse: Option<MReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<Gap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<JumpCalc>,
}

const STEP_ON: [MCls; 7] = [MCls::Row, MCls::Sail, MCls::Drive, MCls::Ride, MCls::Fly, MCls::Crawl, MCls::Sneak];

/// Age of the body crate's light mover view: MActor carries no age, so the view is a reference adult
/// (Bohannon & Andrews walking-speed peak band, 20-50).
pub const VIEW_AGE: f64 = 30.0;

/// Society flags: use of others' things or beasts, force on a person (feeds society.law.qualify).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocietyFlag {
    UseOfOthers { role: Role, what: Ent, owner: ActorId, kind: EntKind, cls: MCls },
    ForceOnPerson { who: Ent, cls: MCls },
}

mod class;
pub use class::*;

mod judge;
pub use judge::*;

mod cost_and_outcome;
pub use cost_and_outcome::*;

mod run_and_offer;
pub use run_and_offer::*;
