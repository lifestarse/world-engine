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

/// Standard gravity, m/s2.
pub const G0: f64 = 9.80665;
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
    /// Fall-injury stop-distance key of the body crate.
    pub fn fall_key(self, indoors: bool) -> &'static str {
        match self {
            MSurface::Mud | MSurface::Soil | MSurface::Grass => "soil",
            MSurface::Snow => "snow",
            MSurface::Ice | MSurface::Stones | MSurface::Asphalt | MSurface::Road => "rock",
            MSurface::Sand | MSurface::Bottom => "sand",
            MSurface::Floor => {
                if indoors {
                    "wood"
                } else {
                    "soil"
                }
            }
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

impl MTrace {
    pub fn strength(self) -> f64 {
        match self {
            MTrace::Footprints | MTrace::Landing => 0.5,
            MTrace::FootprintsDeep | MTrace::RollTrack => 0.7,
            MTrace::FootprintsLight => 0.25,
            MTrace::CrawlMarks | MTrace::WetPrints => 0.6,
            MTrace::Scuffs | MTrace::Wake => 0.3,
            MTrace::DragFurrow => 0.9,
            MTrace::DragMarks | MTrace::Hoofprints => 0.8,
            MTrace::WheelRuts => 1.0,
        }
    }
}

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

fn mbase(cls: MCls) -> MClass {
    MClass {
        cls,
        delegate: &[],
        legs: false,
        awake: true,
        limbs_any: false,
        hands: 0,
        ability: None,
        land: None,
        not_lying: false,
        riding: false,
        elevated: false,
        patient: false,
        sees_patient: false,
        reach_patient: false,
        patient_tags_any: &[],
        target_tags_any: &[],
        dest_tags_any: &[],
        patient_in_source: false,
        mount: false,
        vehicle: None,
        draft: false,
        boat_in_water: false,
        boat_tags_any: &[],
        water_path: false,
        wind: false,
        pace: PaceKind::Delegate,
        met: Met::Walk,
        skill: None,
        difficulty: None,
        diff_by: None,
        trace: None,
        process: false,
        loud: 1,
        stealth: false,
        low: false,
        prims: &[Prim::MoveSelf],
        verbnet: "",
    }
}

const ATH: Option<SkillId> = Some(SkillId::ATHLETICS);

/// The motion class table (classes.json embedded).
pub fn class(cls: MCls) -> MClass {
    use MCls as C;
    use Subsystem as S;
    let mut c = mbase(cls);
    match cls {
        C::Walk => {
            c.delegate = &[(DelKey::Place, S::SceneGraph, "go"), (DelKey::WorldPlace, S::Travel, "travel"), (DelKey::Toward, S::Body, "approach"), (DelKey::Away, S::Body, "retreat")];
            c.legs = true;
            c.land = Some(true);
            c.pace = PaceKind::Loco;
            c.trace = Some(MTrace::Footprints);
            c.verbnet = "run-51.3.2";
        }
        C::Run => {
            c.delegate = &[(DelKey::Any, S::Body, "run")];
            c.legs = true;
            c.land = Some(true);
            c.ability = Some(Ability::Run);
            c.pace = PaceKind::Loco;
            c.met = Met::Run9_7;
            c.skill = ATH;
            c.difficulty = Some(Difficulty::Easy);
            c.trace = Some(MTrace::FootprintsDeep);
            c.loud = 2;
            c.verbnet = "run-51.3.2";
        }
        C::Approach | C::Retreat => {
            c.delegate = if cls == C::Approach { &[(DelKey::Any, S::Body, "approach")] } else { &[(DelKey::Any, S::Body, "retreat")] };
            c.legs = true;
            c.land = Some(true);
            c.pace = PaceKind::Loco;
            c.trace = Some(MTrace::Footprints);
            c.verbnet = "escape-51.1";
        }
        C::Travel => {
            c.delegate = &[(DelKey::Any, S::Travel, "travel")];
            c.met = Met::Sedentary;
            c.verbnet = "vehicle-51.4.1";
        }
        C::Swim | C::Dive => {
            c.delegate = if cls == C::Swim { &[(DelKey::Any, S::Body, "swim")] } else { &[(DelKey::Any, S::Body, "dive")] };
            c.land = Some(false);
            c.ability = Some(Ability::Swim);
            c.met = Met::Swim;
            c.loud = if cls == C::Dive { 2 } else { 1 };
            c.verbnet = "swim-51.3.2";
        }
        C::ClimbOver => {
            c.delegate = &[(DelKey::Any, S::Body, "climb_over")];
            c.hands = 2;
            c.legs = true;
            c.met = Met::ArmWork;
            c.skill = Some(SkillId::CLIMBING);
            c.trace = Some(MTrace::Scuffs);
            c.verbnet = "escape-51.1";
        }
        C::Carry => {
            c.delegate = &[(DelKey::Any, S::Body, "carry")];
            c.hands = 1;
            c.legs = true;
            c.met = Met::Carry;
            c.trace = Some(MTrace::FootprintsDeep);
            c.verbnet = "carry-11.4";
        }
        C::PullOut => {
            c.delegate = &[(DelKey::Any, S::Body, "pull_out")];
            c.hands = 1;
            c.met = Met::PullOut;
            c.trace = Some(MTrace::DragMarks);
            c.loud = 2;
            c.verbnet = "remove-10.1";
        }
        C::Sidestep | C::Turn | C::Crouch => {
            c.delegate = match cls {
                C::Sidestep => &[(DelKey::Any, S::Body, "sidestep")],
                C::Turn => &[(DelKey::Any, S::Body, "turn")],
                _ => &[(DelKey::Any, S::Body, "crouch")],
            };
            c.trace = if cls == C::Sidestep { Some(MTrace::Scuffs) } else { None };
            c.loud = if cls == C::Sidestep { 1 } else { 0 };
            c.prims = if cls == C::Sidestep { &[Prim::MoveSelf] } else { &[Prim::Posture] };
            c.verbnet = "body_internal_motion-49";
        }
        C::Crawl => {
            c.land = Some(true);
            c.limbs_any = true;
            c.pace = PaceKind::Crawl;
            // Walk 4.8 proxy: the Compendium has no crawl code; army crawl 5-8 MET.
            c.met = Met::Walk4_8;
            c.trace = Some(MTrace::CrawlMarks);
            c.process = true;
            c.low = true;
            c.prims = &[Prim::Posture, Prim::MoveSelf];
            c.verbnet = "run-51.3.2";
        }
        C::Sneak => {
            c.legs = true;
            c.land = Some(true);
            c.pace = PaceKind::Sneak;
            c.met = Met::Walk3_2;
            c.skill = Some(SkillId::STEALTH);
            c.difficulty = Some(Difficulty::Average);
            c.trace = Some(MTrace::FootprintsLight);
            c.process = true;
            c.loud = 0;
            c.stealth = true;
            c.verbnet = "run-51.3.2";
        }
        C::Climb | C::ClimbDown => {
            c.hands = 2;
            c.land = if cls == C::Climb { Some(true) } else { None };
            if cls == C::Climb {
                c.target_tags_any = &["climbable", "tree", "ladder", "rope", "rock", "wall", "ice"];
            } else {
                c.elevated = true;
            }
            c.pace = PaceKind::Climb;
            // Carry-up proxies (Compendium 2011 #15535 rock climbing 8.0 MET).
            c.met = if cls == C::Climb { Met::CarryUp11 } else { Met::CarryUp7 };
            c.skill = Some(SkillId::CLIMBING);
            c.diff_by = Some(DiffBy::ClimbSurface);
            c.trace = Some(MTrace::Scuffs);
            c.process = true;
            c.prims = &[Prim::Grasp, Prim::MoveSelf, Prim::Release];
            c.verbnet = "run-51.3.2";
        }
        C::Jump => {
            c.legs = true;
            c.not_lying = true;
            c.land = Some(true);
            c.pace = PaceKind::Jump;
            c.met = Met::Run22_5;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::JumpMargin);
            c.trace = Some(MTrace::Landing);
            c.loud = 2;
            c.prims = &[Prim::ExertForce, Prim::MoveSelf];
            c.verbnet = "run-51.3.2";
        }
        C::Ford => {
            c.legs = true;
            c.water_path = true;
            c.pace = PaceKind::Wade;
            c.met = Met::Ford;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::FordFlow);
            c.trace = Some(MTrace::WetPrints);
            c.process = true;
            c.loud = 2;
            c.verbnet = "run-51.3.2";
        }
        C::Drag | C::Roll | C::Push => {
            c.hands = 1;
            c.legs = true;
            c.patient = true;
            c.pace = match cls {
                C::Drag => PaceKind::Drag,
                C::Roll => PaceKind::Roll,
                _ => PaceKind::Push,
            };
            if cls == C::Roll {
                c.patient_tags_any = &["round", "wheeled", "barrel", "log", "wheel"];
            }
            if cls == C::Push {
                c.delegate = &[(DelKey::Person, S::Body, "push")];
            }
            c.met = Met::Drag;
            c.trace = Some(if cls == C::Roll { MTrace::RollTrack } else { MTrace::DragFurrow });
            c.process = true;
            c.loud = 2;
            c.prims = &[Prim::Grasp, Prim::ExertForce, Prim::MoveSelf, Prim::Release];
            c.verbnet = "carry-11.4";
        }
        C::Lift => {
            c.delegate = &[(DelKey::PickUp, S::Body, "pick_up")];
            c.hands = 1;
            c.patient = true;
            c.pace = PaceKind::Lift;
            c.met = Met::Lifting;
            c.prims = &[Prim::Grasp, Prim::ExertForce];
            c.verbnet = "put-9.1";
        }
        C::Load | C::Unload => {
            c.hands = 1;
            c.patient = true;
            if cls == C::Load {
                c.dest_tags_any = &["container", "vehicle", "boat", "cart", "pack"];
            } else {
                c.patient_in_source = true;
            }
            c.pace = PaceKind::Lift;
            c.met = Met::Lifting;
            c.prims = &[Prim::Grasp, Prim::Carry, Prim::Place];
            c.verbnet = "put-9.1";
        }
        C::Mount => {
            c.hands = 1;
            c.legs = true;
            c.mount = true;
            c.pace = PaceKind::Fixed;
            c.met = Met::ArmWork;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::MountTemper);
            c.prims = &[Prim::Grasp, Prim::MoveSelf, Prim::Posture];
            c.verbnet = "escape-51.1";
        }
        C::Dismount => {
            c.riding = true;
            c.pace = PaceKind::Fixed;
            c.met = Met::ArmWork;
            c.trace = Some(MTrace::Landing);
            c.prims = &[Prim::MoveSelf, Prim::Posture];
            c.verbnet = "escape-51.1";
        }
        C::Ride => {
            c.delegate = &[(DelKey::WorldPlace, S::Travel, "travel")];
            c.riding = true;
            c.pace = PaceKind::Mount;
            // Proxy; Compendium #15370 horse walking 3.8 MET.
            c.met = Met::ArmWork;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::MountTemper);
            c.trace = Some(MTrace::Hoofprints);
            c.process = true;
            c.loud = 2;
            c.prims = &[Prim::ControlCreature, Prim::MoveSelf];
            c.verbnet = "vehicle-51.4.1";
        }
        C::Drive => {
            c.delegate = &[(DelKey::WorldPlace, S::Travel, "travel")];
            c.hands = 1;
            c.vehicle = Some("cart");
            c.draft = true;
            c.land = Some(true);
            c.pace = PaceKind::Vehicle;
            c.met = Met::Sedentary;
            c.skill = Some(SkillId::CRAFT);
            c.difficulty = Some(Difficulty::Easy);
            c.trace = Some(MTrace::WheelRuts);
            c.process = true;
            c.loud = 3;
            c.prims = &[Prim::ControlCreature, Prim::MoveSelf];
            c.verbnet = "vehicle-51.4.1";
        }
        C::Row => {
            c.hands = 1;
            c.vehicle = Some("boat");
            c.boat_in_water = true;
            c.pace = PaceKind::Row;
            c.met = Met::Rowing;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::WaterFlow);
            c.trace = Some(MTrace::Wake);
            c.process = true;
            c.prims = &[Prim::Operate, Prim::MoveSelf];
            c.verbnet = "vehicle-51.4.1";
        }
        C::Sail => {
            c.hands = 1;
            c.vehicle = Some("boat");
            c.boat_in_water = true;
            c.boat_tags_any = &["sail"];
            c.wind = true;
            c.pace = PaceKind::Sail;
            c.met = Met::ArmWork;
            c.skill = Some(SkillId::CRAFT);
            c.diff_by = Some(DiffBy::Wind);
            c.trace = Some(MTrace::Wake);
            c.process = true;
            c.prims = &[Prim::Operate, Prim::MoveSelf];
            c.verbnet = "vehicle-51.4.1";
        }
        C::Lead => {
            c.delegate = &[(DelKey::Place, S::SceneGraph, "go")];
            c.legs = true;
            c.patient = true;
            c.reach_patient = true;
            c.pace = PaceKind::Lead;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::MountTemper);
            c.trace = Some(MTrace::Footprints);
            c.process = true;
            c.prims = &[Prim::Grasp, Prim::ControlCreature, Prim::MoveSelf];
            c.verbnet = "bring-11.3";
        }
        C::Follow => {
            c.legs = true;
            c.patient = true;
            c.sees_patient = true;
            c.pace = PaceKind::Follow;
            c.trace = Some(MTrace::Footprints);
            c.process = true;
            c.prims = &[Prim::Perceive, Prim::MoveSelf, Prim::KeepDoing];
            c.verbnet = "chase-51.6";
        }
        C::Fly => {
            c.ability = Some(Ability::Fly);
            c.pace = PaceKind::Fly;
            c.met = Met::Run9_7;
            c.process = true;
            c.verbnet = "run-51.3.2";
        }
    }
    c
}

/// Delegated-only classes.
pub fn is_delegated(c: MCls) -> bool {
    class(c).pace == PaceKind::Delegate || matches!(c, MCls::Walk | MCls::Run | MCls::Approach | MCls::Retreat)
}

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

impl MActor {
    /// A reference adult human.
    pub fn human(id: ActorId) -> MActor {
        MActor {
            id,
            beast: false,
            alive: true,
            conscious: true,
            asleep: false,
            posture: Posture::Stand,
            hands: 2,
            hands_max: 2,
            hand_fn: 1.0,
            legs: true,
            mass_kg: 70.0,
            height_m: 1.75,
            load_kg: 0.0,
            riding: None,
            aboard: None,
            elevated_m: 0.0,
            in_water: false,
            wade_max_m: 1.2,
            one_hand_kg: 15.0,
            abilities: [Ability::Run, Ability::Swim].into_iter().collect(),
            holds_oar: false,
            fly_ms: None,
            speeds: Speeds { walk: Some(1.4), run: Some(2.7), crawl: Some(0.5), sprint: Some(7.0) },
            max_force_n: Some(400.0),
            carry_limit_kg: Some(40.0),
        }
    }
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

impl Default for MPlace {
    fn default() -> Self {
        MPlace { land: true, indoors: false, surface: MSurface::Soil, slope_deg: 0.0, footing: MFooting::Good, lux: Some(1000.0), wind_ms: 0.0, rain_mm_h: 0.0, water: MWater::default(), room_m: 20.0, id: None, xy: None }
    }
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

impl PEnt {
    pub fn new(kind: EntKind, id: Ent) -> PEnt {
        PEnt { kind, id, seen: true, dist_m: None, mass_kg: None, tags: BTreeSet::new(), height_m: None, gap_m: None, owner: None, temper: None, walk_ms: None, run_ms: None, depth_m: None, crossing_m: None, flow_ms: None, in_water: false, holder: None, draft: None, boat_ms: None }
    }
    #[must_use]
    pub fn tag(mut self, t: &str) -> PEnt {
        self.tags.insert(t.to_string());
        self
    }
    #[must_use]
    pub fn at(mut self, d: f64) -> PEnt {
        self.dist_m = Some(d);
        self
    }
    #[must_use]
    pub fn mass(mut self, kg: f64) -> PEnt {
        self.mass_kg = Some(kg);
        self
    }
    fn has_any(&self, tags: &[&str]) -> bool {
        tags.iter().any(|t| self.tags.contains(*t))
    }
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
    /// Gravity of the planet, m/s2 (None = gap for jump and drive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g: Option<f64>,
    #[serde(default)]
    pub in_scene: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<MProcess>,
}

impl MFacts {
    pub fn new(actor: MActor) -> MFacts {
        MFacts { actor, place: MPlace::default(), ents: BTreeMap::new(), step_s: 6.0, g: Some(G0), in_scene: true, process: None }
    }
    pub fn with(mut self, e: PEnt) -> MFacts {
        self.ents.insert(e.id.clone(), e);
        self
    }
    fn get(&self, e: &Option<Ent>) -> Option<&PEnt> {
        e.as_ref().and_then(|e| self.ents.get(e)).filter(|p| p.seen)
    }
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

impl MFrame {
    pub fn new(cls: MCls, actor: ActorId) -> MFrame {
        MFrame { cls, actor, patient: None, instrument: None, source: None, destination: None, place: None, manner: None, amount: None }
    }
    #[must_use]
    pub fn patient(mut self, e: Ent) -> MFrame {
        self.patient = Some(e);
        self
    }
    #[must_use]
    pub fn dest(mut self, e: Ent) -> MFrame {
        self.destination = Some(e);
        self
    }
    #[must_use]
    pub fn inst(mut self, e: Ent) -> MFrame {
        self.instrument = Some(e);
        self
    }
}

// ---------------------------------------------------------------------------------------------
// Delegation and plan (s13 4.3.1)
// ---------------------------------------------------------------------------------------------

/// The delegate of a frame, if any.
pub fn delegate_of(f: &MFrame, x: &MFacts) -> Option<Delegate> {
    let c = class(f.cls);
    if c.delegate.is_empty() {
        return None;
    }
    let find = |k: DelKey| c.delegate.iter().find(|(d, _, _)| *d == k).copied();
    let mk = |(_, to, verb): (DelKey, Subsystem, &str), target: Option<Ent>| {
        let tk = match target.as_ref().and_then(|t| x.ents.get(t)).map(|e| e.kind) {
            Some(EntKind::Person) | Some(EntKind::Beast) => TargetKind::Person,
            Some(EntKind::Thing) => TargetKind::Item,
            Some(_) => TargetKind::Place,
            None => TargetKind::None,
        };
        let mut d = Delegate::new(to, verb, target, tk);
        if let Some(m) = f.manner {
            d = d.arg("manner", m.key());
        }
        d
    };
    let target = f.destination.clone().or_else(|| f.patient.clone());
    if let Some(d) = find(DelKey::Any) {
        return Some(mk(d, target));
    }
    let dest_kind = x.get(&f.destination).map(|e| e.kind);
    if dest_kind == Some(EntKind::Place) {
        if x.in_scene {
            if let Some(d) = find(DelKey::Place) {
                return Some(mk(d, f.destination.clone()));
            }
        }
        if let Some(d) = find(DelKey::WorldPlace) {
            return Some(mk(d, f.destination.clone()));
        }
    }
    if let Some(d) = find(DelKey::Person) {
        if x.get(&f.patient).is_some_and(|p| p.kind == EntKind::Person) {
            return Some(mk(d, f.patient.clone()));
        }
    }
    if let Some(d) = find(DelKey::PickUp) {
        if x.get(&f.patient).is_some_and(|p| p.kind == EntKind::Thing && p.mass_kg.is_some_and(|m| m <= x.actor.one_hand_kg)) {
            return Some(mk(d, f.patient.clone()));
        }
    }
    let away = f.manner == Some(MManner::Away) || (f.source.is_some() && f.destination.is_none());
    if away {
        if let Some(d) = find(DelKey::Away) {
            return Some(mk(d, f.source.clone()));
        }
    }
    if f.destination.is_some() {
        if let Some(d) = find(DelKey::Toward) {
            return Some(mk(d, f.destination.clone()));
        }
    }
    if c.pace == PaceKind::Delegate || f.cls == MCls::Walk {
        if let Some(d) = find(DelKey::Toward).or_else(|| find(DelKey::WorldPlace)).or_else(|| find(DelKey::Place)) {
            return Some(mk(d, target));
        }
    }
    None
}

/// Plan steps (primitive, manner) or one delegate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MPlan {
    Plan(Vec<(Prim, Option<MManner>)>),
    Delegate(Delegate),
}

pub fn decompose(f: &MFrame, x: &MFacts) -> MPlan {
    match delegate_of(f, x) {
        Some(d) => MPlan::Delegate(d),
        None => MPlan::Plan(class(f.cls).prims.iter().map(|p| (*p, f.manner)).collect()),
    }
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

impl ReasonKey for MReason {
    fn key(&self) -> &'static str {
        MReason::key(*self)
    }
    fn coarse(&self) -> RefuseReason {
        use MReason as R;
        match self {
            R::Unconscious | R::Asleep => RefuseReason::BodyDown,
            R::SpeciesCannot => RefuseReason::SpeciesCannot,
            R::NoLegs | R::Lying | R::AlreadyRiding | R::NotRiding | R::NotHigh => RefuseReason::BodyPosture,
            R::NoHands | R::HandsBusy => RefuseReason::BodyNoHands,
            R::NotVisible => RefuseReason::ThingNotSeen,
            R::Unclear | R::SelfTarget => RefuseReason::Unclear,
            R::Nothing | R::NoTarget | R::NoBeast | R::NoBoat | R::NoCart | R::NoTeam => RefuseReason::ThingNone,
            R::WontRoll | R::NothingToGrip | R::NoSail | R::BeastTooSmall => RefuseReason::ThingUnfit,
            R::Nowhere | R::NotThere | R::CantReach => RefuseReason::ThingNoReach,
            R::BoatOnLand | R::WrongMediumWater | R::WrongMediumLand | R::NoFord | R::TooDeep | R::NoWind => RefuseReason::PlaceMedium,
            R::CantMove | R::CantLift => RefuseReason::BodyWeak,
        }
    }
}

fn rf(r: MReason, attempt: bool) -> Result<(), Refusal<MReason>> {
    Err(Refusal::new(r, attempt))
}

/// Allowed entity kinds of a role in a class.
fn allowed(cls: MCls, role: Role) -> &'static [EntKind] {
    use EntKind as E;
    match (cls, role) {
        (MCls::Mount | MCls::Ride, Role::Instrument) => &[E::Beast],
        (MCls::Drive | MCls::Row | MCls::Sail, Role::Instrument) => &[E::Thing],
        (MCls::Lead | MCls::Follow, Role::Patient) => &[E::Person, E::Beast],
        (MCls::Drag | MCls::Push, Role::Patient) => &[E::Person, E::Beast, E::Thing],
        (MCls::Roll | MCls::Lift | MCls::Load | MCls::Unload, Role::Patient) => &[E::Thing],
        (MCls::Load, Role::Destination) => &[E::Thing, E::Beast],
        (MCls::Unload, Role::Source) => &[E::Thing, E::Beast],
        (MCls::Climb | MCls::Jump, Role::Destination) => &[E::Thing, E::Zone, E::Exit, E::Place],
        _ => &[E::Person, E::Beast, E::Thing, E::Zone, E::Exit, E::Place],
    }
}

fn vehicle_of<'a>(f: &MFrame, x: &'a MFacts, tag: &str) -> Option<&'a PEnt> {
    x.get(&f.instrument).filter(|e| e.tags.contains(tag)).or_else(|| x.get(&x.actor.aboard).filter(|e| e.tags.contains(tag)))
}

fn ford_zone<'a>(f: &MFrame, x: &'a MFacts) -> Option<&'a PEnt> {
    [&f.place, &f.destination].into_iter().filter_map(|r| x.get(r)).find(|e| e.kind == EntKind::Zone && e.depth_m.is_some_and(|d| d > 0.0))
}

/// Judge a frame: Ok or a refusal with its attempt flag. Society never refuses (see society_flags).
pub fn judge(f: &MFrame, x: &MFacts) -> Result<(), Refusal<MReason>> {
    let c = class(f.cls);
    let a = &x.actor;
    if !a.alive || !a.conscious {
        return rf(MReason::Unconscious, false);
    }
    if c.awake && a.asleep {
        return rf(MReason::Asleep, false);
    }
    if let Some(ab) = c.ability {
        if !a.abilities.contains(&ab) {
            return rf(MReason::SpeciesCannot, false);
        }
    }
    if c.legs && !a.legs && a.riding.is_none() {
        return rf(MReason::NoLegs, true);
    }
    if c.limbs_any && !a.legs && a.hand_fn <= 0.0 {
        return rf(MReason::NoLegs, true);
    }
    if c.hands > 0 {
        if a.hand_fn <= 0.0 {
            return rf(MReason::NoHands, true);
        }
        if a.hands_max < c.hands {
            return rf(MReason::SpeciesCannot, false);
        }
        if a.hands < c.hands {
            return rf(MReason::HandsBusy, true);
        }
    }
    if c.not_lying && matches!(a.posture, Posture::LieDown | Posture::LieUp) {
        return rf(MReason::Lying, false);
    }
    if c.mount && a.riding.is_some() {
        return rf(MReason::AlreadyRiding, false);
    }
    if c.riding && a.riding.is_none() {
        return rf(MReason::NotRiding, false);
    }
    if c.elevated && a.elevated_m <= 0.0 {
        return rf(MReason::NotHigh, false);
    }
    // Roles: perceived and of an allowed kind.
    for (role, r) in [(Role::Patient, &f.patient), (Role::Instrument, &f.instrument), (Role::Source, &f.source), (Role::Destination, &f.destination), (Role::Place, &f.place)] {
        if let Some(e) = r {
            match x.ents.get(e) {
                Some(p) if p.seen => {
                    if !allowed(f.cls, role).contains(&p.kind) {
                        return Err(Refusal::new(MReason::Unclear, false).on(role));
                    }
                }
                _ => return Err(Refusal::new(MReason::NotVisible, false).on(role)),
            }
        }
    }
    let patient = x.get(&f.patient);
    if c.patient && patient.is_none() {
        let r = if matches!(f.cls, MCls::Drag | MCls::Roll | MCls::Push | MCls::Lift | MCls::Load | MCls::Unload) { MReason::Nothing } else { MReason::NoTarget };
        return rf(r, false);
    }
    if f.patient == Some(Ent::Actor(a.id)) {
        return rf(MReason::SelfTarget, false);
    }
    if !c.patient_tags_any.is_empty() && patient.is_some_and(|p| !p.has_any(c.patient_tags_any)) {
        return rf(MReason::WontRoll, true);
    }
    if !c.target_tags_any.is_empty() {
        let t = x.get(&f.destination).or(patient);
        if t.is_none_or(|t| !t.has_any(c.target_tags_any)) {
            return rf(MReason::NothingToGrip, t.is_some());
        }
    }
    if !c.dest_tags_any.is_empty() {
        match x.get(&f.destination) {
            None => return rf(MReason::Nowhere, false),
            Some(d) if !d.has_any(c.dest_tags_any) && d.kind != EntKind::Beast => return rf(MReason::Nowhere, true),
            _ => {}
        }
    }
    if c.patient_in_source && patient.is_some_and(|p| p.holder != f.source || f.source.is_none()) {
        return rf(MReason::NotThere, true);
    }
    if c.reach_patient && patient.is_some_and(|p| p.dist_m.unwrap_or(0.0) > LEAD_REACH_M) {
        return rf(MReason::CantReach, true);
    }
    if c.mount {
        let Some(b) = x.get(&f.instrument).filter(|b| b.kind == EntKind::Beast) else { return rf(MReason::NoBeast, false) };
        if b.dist_m.unwrap_or(0.0) > LEAD_REACH_M {
            return rf(MReason::CantReach, true);
        }
        let bm = b.mass_kg.unwrap_or(0.0);
        if bm <= 0.0 || a.mass_kg + a.load_kg > RIDER_FRAC_MAX * bm {
            return rf(MReason::BeastTooSmall, true);
        }
    }
    if let Some(tag) = c.vehicle {
        let Some(v) = vehicle_of(f, x, tag) else { return rf(if tag == "boat" { MReason::NoBoat } else { MReason::NoCart }, false) };
        if c.draft && v.draft.is_none() {
            return rf(MReason::NoTeam, true);
        }
        if c.boat_in_water && !v.in_water {
            return rf(MReason::BoatOnLand, true);
        }
        if !c.boat_tags_any.is_empty() && !v.has_any(c.boat_tags_any) {
            return rf(MReason::NoSail, false);
        }
    }
    let here_land = !a.in_water && x.place.land;
    if let Some(need_land) = c.land {
        let exempt = (f.cls == MCls::Ford && !here_land) || a.riding.is_some();
        if need_land != here_land && !exempt {
            return rf(if need_land { MReason::WrongMediumWater } else { MReason::WrongMediumLand }, false);
        }
    }
    if c.water_path {
        let Some(z) = ford_zone(f, x) else { return rf(MReason::NoFord, false) };
        if z.depth_m.unwrap_or(0.0) >= a.wade_max_m {
            return rf(MReason::TooDeep, true);
        }
    }
    if c.wind && x.place.wind_ms < WIND_MIN_MS {
        return rf(MReason::NoWind, true);
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Check spec (s13 4.3.3)
// ---------------------------------------------------------------------------------------------

/// The ford flow index h·v scaled by mass (mass 0 -> infinity).
pub fn ford_hv(depth: f64, flow: f64, mass: f64) -> f64 {
    if mass <= 0.0 {
        return f64::INFINITY;
    }
    depth * flow * (FORD_REF_MASS_KG / mass)
}

/// Jump numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JumpCalc {
    pub margin: f64,
    pub drop_m: f64,
    pub into_water: bool,
    pub reach_m: f64,
}

/// Check spec of a frame (only classes with a skill).
pub fn check_spec(f: &MFrame, x: &MFacts, jump: Option<&JumpCalc>) -> Option<CheckSpec> {
    let c = class(f.cls);
    let skill = c.skill?;
    let target = x.get(&f.destination).or_else(|| x.get(&f.patient));
    let mut d = c.difficulty.unwrap_or(Difficulty::Average);
    if let Some(by) = c.diff_by {
        d = match by {
            DiffBy::ClimbSurface => {
                let t = if f.cls == MCls::ClimbDown { x.get(&f.destination).or(x.get(&f.source)) } else { target };
                let base = t.and_then(|t| CLIMB_TAGS.iter().find(|(k, _, _)| t.tags.contains(*k))).map_or(Difficulty::Average, |r| r.2);
                let wet = matches!(x.place.surface, MSurface::Ice | MSurface::Snow) || x.place.rain_mm_h > 0.0;
                base.harder(i32::from(wet))
            }
            DiffBy::JumpMargin => match jump.map(|j| j.margin) {
                None => Difficulty::Average,
                Some(m) if m <= JUMP_MARGIN_EASY => Difficulty::Easy,
                Some(m) if m <= JUMP_MARGIN_AVERAGE => Difficulty::Average,
                Some(m) if m <= JUMP_MARGIN_HARD => Difficulty::Hard,
                Some(_) => Difficulty::VeryHard,
            },
            DiffBy::FordFlow => {
                let z = ford_zone(f, x);
                let depth = z.and_then(|z| z.depth_m).unwrap_or(x.place.water.depth_m);
                let flow = z.and_then(|z| z.flow_ms).unwrap_or(x.place.water.flow_ms);
                let hv = ford_hv(depth, flow, x.actor.mass_kg);
                let base = if hv <= FORD_HV_SAFE {
                    Difficulty::Routine
                } else if hv <= FORD_HV_LIMIT {
                    Difficulty::Average
                } else {
                    Difficulty::VeryHard
                };
                base.harder(i32::from(matches!(x.place.footing, MFooting::Poor | MFooting::Ice)))
            }
            DiffBy::WaterFlow => {
                let v = x.place.water.flow_ms;
                if v <= 0.3 {
                    Difficulty::Easy
                } else if v <= 0.8 {
                    Difficulty::Average
                } else if v <= 1.5 {
                    Difficulty::Hard
                } else if v <= 2.5 {
                    Difficulty::VeryHard
                } else {
                    Difficulty::Extreme
                }
            }
            DiffBy::Wind => {
                if x.place.wind_ms >= WIND_EXTREME_MS {
                    Difficulty::Extreme
                } else if x.place.wind_ms >= WIND_HARD_MS {
                    Difficulty::Hard
                } else {
                    Difficulty::Average
                }
            }
            DiffBy::MountTemper => {
                let beast = if f.cls == MCls::Lead { x.get(&f.patient) } else { x.get(&f.instrument).or_else(|| x.get(&x.actor.riding)) };
                match beast {
                    Some(b) if b.kind == EntKind::Person => Difficulty::Routine,
                    Some(b) => match b.temper {
                        Some(Temper::Tame) => Difficulty::Easy,
                        Some(Temper::Known) => Difficulty::Routine,
                        Some(Temper::Wild) => Difficulty::Extreme,
                        Some(Temper::Afraid) => Difficulty::VeryHard,
                        Some(Temper::Hurt) => Difficulty::Hard,
                        None => Difficulty::Extreme,
                    },
                    None => Difficulty::Extreme,
                }
            }
        };
    }
    let mut extra = 0;
    if x.place.lux.is_some_and(|l| l < 1.0) && f.cls != MCls::Sneak {
        extra += 1;
    }
    if f.cls == MCls::Sneak && matches!(x.place.surface, MSurface::Snow | MSurface::Ice) || (f.cls == MCls::Sneak && !x.place.land) {
        extra += 1;
    }
    if matches!(f.cls, MCls::Climb | MCls::Jump | MCls::ClimbDown) && x.actor.load_kg > 0.25 * x.actor.mass_kg {
        extra += 1;
    }
    Some(CheckSpec::plain(skill, d.harder(extra)))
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

/// [NEW] Load speed factor: unloaded 1.0, falling linearly to 0.5 at a load equal to body mass [unverified].
pub fn load_speed_factor(mass: f64, load: f64) -> f64 {
    if mass <= 0.0 {
        return 1.0;
    }
    (1.0 - 0.5 * (load / mass)).clamp(0.2, 1.0)
}

/// Mechanical power for pushing, W: MET x VO2_PER_MET x mass/1000 x O2_KJ_PER_L x 1000/60 x GROSS_EFF.
pub fn push_power_w(mass_kg: f64) -> f64 {
    PUSH_MET * VO2_PER_MET * mass_kg / 1000.0 * O2_KJ_PER_L * 1000.0 / 60.0 * GROSS_EFF
}

fn pace_move(f: &MFrame, x: &MFacts, c: &MClass, speed: f64, metres: Option<f64>, out: &mut MCost) {
    if speed <= 0.0 || !speed.is_finite() {
        out.refuse = Some(MReason::NoLegs);
        out.seconds = Some(x.step_s);
        return;
    }
    out.speed_ms = speed;
    match metres {
        None => {
            if f.manner == Some(MManner::Away) || f.source.is_some() || STEP_ON.contains(&f.cls) {
                out.metres = Some(speed * x.step_s);
                out.seconds = Some(x.step_s);
            } else {
                out.gap = Some(Gap::new("motion", &["dist_m"]));
            }
        }
        Some(m) => {
            out.metres = Some(m);
            let s = m / speed;
            out.seconds = Some(s);
            out.process = c.process && s > x.step_s;
        }
    }
}

/// Age of the body crate's light mover view: MActor carries no age, so the view is a reference adult
/// (Bohannon & Andrews walking-speed peak band, 20-50).
pub const VIEW_AGE: f64 = 30.0;

fn body_params() -> &'static BodyParams {
    static P: std::sync::OnceLock<BodyParams> = std::sync::OnceLock::new();
    P.get_or_init(BodyParams::default)
}

/// The body crate's ground of a rates-table surface.
pub fn body_ground(s: MSurface) -> Ground {
    match s {
        MSurface::Floor => Ground::Floor,
        MSurface::Asphalt => Ground::Paved,
        MSurface::Road => Ground::Road,
        MSurface::Soil => Ground::Dirt,
        MSurface::Grass => Ground::Grass,
        MSurface::Mud => Ground::Mud,
        MSurface::Snow => Ground::Snow,
        MSurface::Ice => Ground::Ice,
        MSurface::Sand => Ground::Sand,
        MSurface::Bottom => Ground::Riverbed,
        MSurface::Stones => Ground::Rocks,
    }
}

/// The body crate's light mover view of the actor: a reference-age adult of the actor's height and mass;
/// a swimmer gets the towing swimmer's skill (body tow_swim_skill), else 0.
pub fn mover_view(a: &MActor) -> MoverView {
    let mut v = MoverView::light(VIEW_AGE, a.height_m, a.mass_kg);
    if a.abilities.contains(&Ability::Swim) {
        v.swim_skill = f64::from(body_params().cfg.tow_swim_skill);
    }
    v
}

/// Rise over run of the place slope (signed, uphill positive).
fn slope_of(x: &MFacts) -> f64 {
    math::tan(x.place.slope_deg.to_radians())
}

fn force_move(x: &MFacts, kg: f64, coef: f64, out: &mut MCost) -> Option<f64> {
    // s13 invariant 7: unset planet gravity is a Gap, as for jump and vehicles.
    let Some(g) = x.g else {
        out.gap = Some(Gap::new("planet", &["g"]));
        return None;
    };
    let th = x.place.slope_deg.abs().to_radians();
    let need = kg * g * (coef * math::cos(th) + math::sin(th).abs());
    let Some(maxf) = x.actor.max_force_n else {
        out.gap = Some(Gap::new("body", &["max_force_n"]));
        return None;
    };
    let can = PUSH_OF_MAX_FORCE * maxf;
    if need > can {
        out.refuse = Some(MReason::CantMove);
        out.seconds = Some(x.step_s);
        out.speed_ms = 0.0;
        return None;
    }
    let walk = x.actor.speeds.walk.unwrap_or(1.4);
    let p = push_power_w(x.actor.mass_kg);
    Some(if need > 0.0 { walk.min(p / need) } else { walk })
}

/// Cost of a frame.
pub fn cost(f: &MFrame, x: &MFacts) -> MCost {
    let c = class(f.cls);
    let a = &x.actor;
    let mut out = MCost { met: Some(c.met), ..MCost::default() };
    let away = f.manner == Some(MManner::Away) || f.source.is_some();
    let dist = if away {
        f.amount
    } else {
        [&f.destination, &f.patient, &f.place, &f.source].into_iter().filter_map(|r| x.get(r)).find_map(|e| e.dist_m).or(f.amount)
    };
    let walk = a.speeds.walk;
    let gap = |s: &str| Some(Gap::new("motion", &[s]));
    match c.pace {
        PaceKind::Delegate => {
            out.seconds = Some(x.step_s);
        }
        PaceKind::Loco => {
            let v = if f.cls == MCls::Run { a.speeds.run } else { walk };
            match v {
                Some(v) => pace_move(f, x, &c, v * load_speed_factor(a.mass_kg, a.load_kg), dist, &mut out),
                None => out.gap = gap("speed_ms"),
            }
        }
        PaceKind::Crawl => match a.speeds.crawl {
            Some(v) => pace_move(f, x, &c, v, dist, &mut out),
            None => out.gap = gap("crawl_ms"),
        },
        PaceKind::Sneak => match walk {
            Some(v) => pace_move(f, x, &c, v.min(SNEAK_KMH / 3.6), dist, &mut out),
            None => out.gap = gap("speed_ms"),
        },
        PaceKind::Climb => {
            let t = if f.cls == MCls::ClimbDown { x.get(&f.destination).or(x.get(&f.source)) } else { x.get(&f.destination).or(x.get(&f.patient)) };
            let rate = t.and_then(|t| CLIMB_TAGS.iter().find(|(k, _, _)| t.tags.contains(*k)).map(|r| r.1)).or(if f.cls == MCls::ClimbDown { Some(0.12) } else { None });
            let Some(rate) = rate else {
                out.refuse = Some(MReason::NothingToGrip);
                return out;
            };
            let h = if f.cls == MCls::ClimbDown {
                Some(a.elevated_m)
            } else {
                t.and_then(|t| t.height_m).map(|th| (th - a.elevated_m).max(0.0))
            };
            let Some(h) = h else {
                out.gap = gap("height_m");
                return out;
            };
            let v = rate * a.hand_fn.clamp(0.0, 1.0) * load_speed_factor(a.mass_kg, a.load_kg);
            out.up_m = if f.cls == MCls::Climb { h } else { 0.0 };
            pace_move(f, x, &c, v, Some(h), &mut out);
        }
        PaceKind::Jump => {
            let Some(g) = x.g else {
                out.gap = Some(Gap::new("planet", &["g"]));
                return out;
            };
            let standing = JUMP_STANDING_OF_HEIGHT * a.height_m;
            let running = if x.place.room_m >= JUMP_RUNUP_M {
                a.speeds.sprint.map_or(0.0, |s| {
                    let v = JUMP_TAKEOFF_OF_RUN * s;
                    v * v * math::sin(2.0 * JUMP_TAKEOFF_DEG.to_radians()) / g
                })
            } else {
                0.0
            };
            let reach = standing.max(running);
            let t = x.get(&f.destination).or(x.get(&f.patient));
            let gap_m = t.and_then(|t| t.gap_m.or(t.dist_m)).or(f.amount).unwrap_or(0.0);
            let th = t.and_then(|t| t.height_m).unwrap_or(0.0);
            let up = (th - a.elevated_m).max(0.0);
            let drop = if f.manner != Some(MManner::Up) { (a.elevated_m - th).max(0.0) } else { 0.0 };
            let up_max = JUMP_UP_M * G0 / g;
            let div = |n: f64, d: f64| if n <= 0.0 { 0.0 } else if d <= 0.0 { f64::INFINITY } else { n / d };
            let margin = div(gap_m, reach).max(div(up, up_max));
            let into = t.is_some_and(|t| t.kind == EntKind::Zone && t.depth_m.is_some_and(|d| d > 0.0));
            out.jump = Some(JumpCalc { margin, drop_m: drop, into_water: into, reach_m: reach });
            out.metres = Some(gap_m);
            out.up_m = up;
            out.seconds = Some(JUMP_SECONDS);
            out.speed_ms = if gap_m > 0.0 { gap_m / JUMP_SECONDS } else { 0.0 };
        }
        PaceKind::Wade => {
            let Some(z) = ford_zone(f, x) else {
                out.refuse = Some(MReason::NoFord);
                return out;
            };
            let depth = z.depth_m.unwrap_or(0.0);
            // s13 4.3.4: speed = locomotion walk with depth_m (we_body speed_ms caps the walk by the wading
            // drag speed, and switches to swimming from swim_depth_frac of height). The facts' own walk speed
            // (lameness, load, place) stays an upper bound.
            let env = MoveEnv { slope: slope_of(x), ground: body_ground(x.place.surface), depth_m: depth, lux: x.place.lux, load_kg: a.load_kg };
            let v = walk.map(|w| w.min(loco::speed_ms(&mover_view(a), Gait::Walk, &env, body_params())));
            match v {
                Some(v) => pace_move(f, x, &c, v, z.crossing_m.or(dist), &mut out),
                None => out.gap = gap("speed_ms"),
            }
        }
        PaceKind::Drag => {
            let kg = x.get(&f.patient).and_then(|p| p.mass_kg).unwrap_or(0.0);
            // s13 4.3.4: body.carry.drag_plan([view], kg, 0, env + medium land, metres or 1); impossible ->
            // cant_move; else speed and MET from the plan. Unset planet g or max force is a Gap (invariant 7).
            let Some(g) = x.g else {
                out.gap = Some(Gap::new("planet", &["g"]));
                return out;
            };
            let Some(maxf) = a.max_force_n else {
                out.gap = Some(Gap::new("body", &["max_force_n"]));
                return out;
            };
            let metres = dist.unwrap_or(1.0);
            let env = DragEnv::land(body_ground(x.place.surface), slope_of(x)).with_g(g);
            let plan = loco::drag_plan(&[Carrier { view: mover_view(a), max_force_n: maxf }], kg, 0.0, &env, metres, body_params());
            if !plan.possible {
                out.refuse = Some(MReason::CantMove);
                out.seconds = Some(x.step_s);
                out.speed_ms = 0.0;
                return out;
            }
            out.met_value = Some(plan.met);
            pace_move(f, x, &c, plan.speed_ms, Some(metres), &mut out);
        }
        PaceKind::Roll | PaceKind::Push => {
            let p = x.get(&f.patient);
            let kg = p.and_then(|p| p.mass_kg).unwrap_or(0.0);
            let rolls = c.pace == PaceKind::Roll || p.is_some_and(|p| p.has_any(&["round", "wheeled", "barrel", "log", "wheel", "cart"]));
            let coef = if rolls { x.place.surface.crr() } else { x.place.surface.mu() };
            if let Some(v) = force_move(x, kg, coef, &mut out) {
                pace_move(f, x, &c, v, dist, &mut out);
            }
        }
        PaceKind::Lift => {
            let kg = x.get(&f.patient).and_then(|p| p.mass_kg).unwrap_or(0.0);
            let Some(limit) = a.carry_limit_kg else {
                out.gap = gap("carry_limit_kg");
                return out;
            };
            if kg > limit {
                out.refuse = Some(MReason::CantLift);
                out.seconds = Some(LIFT_BASE_S);
                return out;
            }
            out.seconds = Some(if f.cls == MCls::Lift { LIFT_BASE_S + LIFT_PER_KG_S * kg } else { LOAD_BASE_S + LOAD_PER_KG_S * kg });
        }
        PaceKind::Fixed => out.seconds = Some(if f.cls == MCls::Mount { MOUNT_S } else { DISMOUNT_S }),
        PaceKind::Mount => {
            let Some(b) = x.get(&a.riding) else {
                out.gap = gap("mount");
                return out;
            };
            let v = if f.manner == Some(MManner::Fast) { b.run_ms } else { b.walk_ms };
            match v {
                // [NEW] PY bug 7: the rider's carried load slows the mount too.
                Some(v) => pace_move(f, x, &c, v * load_speed_factor(b.mass_kg.unwrap_or(500.0), a.mass_kg + a.load_kg - RIDER_FRAC_OK * b.mass_kg.unwrap_or(500.0)).min(1.0), dist, &mut out),
                None => out.gap = gap("beast_view"),
            }
        }
        PaceKind::Vehicle => {
            let cart = vehicle_of(f, x, "cart");
            let beast = cart.and_then(|c| c.draft.clone()).and_then(|d| x.ents.get(&d).cloned());
            let mut missing = Vec::new();
            if x.g.is_none() {
                missing.push("g");
            }
            if cart.and_then(|c| c.mass_kg).is_none_or(|m| m <= 0.0) {
                missing.push("cart.mass_kg");
            }
            match &beast {
                None => missing.push("draft"),
                Some(b) if b.mass_kg.is_none_or(|m| m <= 0.0) => missing.push("draft.mass_kg"),
                _ => {}
            }
            if !missing.is_empty() {
                out.gap = Some(Gap::new("drive", &missing));
                return out;
            }
            let (cart, beast) = match (cart, beast) {
                (Some(c), Some(b)) => (c, b),
                _ => return out,
            };
            let cargo: f64 = x.ents.values().filter(|e| e.holder.as_ref() == Some(&cart.id)).filter_map(|e| e.mass_kg).sum();
            let total = cart.mass_kg.unwrap_or(0.0) + cargo + a.mass_kg + a.load_kg;
            let step = beast.walk_ms.unwrap_or(we_space::transport::STEP_MS);
            let v = we_space::transport::cart_speed_ms(total, beast.mass_kg.unwrap_or(0.0), x.place.surface.crr(), x.place.slope_deg.to_radians(), step);
            match v {
                Some(v) => pace_move(f, x, &c, v, dist, &mut out),
                None => {
                    out.refuse = Some(MReason::CantMove);
                    out.seconds = Some(x.step_s);
                    out.speed_ms = 0.0;
                }
            }
        }
        PaceKind::Row => {
            let boat = vehicle_of(f, x, "boat");
            let Some(v) = boat.and_then(|b| b.boat_ms) else {
                out.gap = gap("boat_ms");
                return out;
            };
            let oar = x.get(&f.instrument).is_some_and(|i| i.tags.contains("oar")) || a.holds_oar;
            let v = v * if oar { 1.0 } else { ROW_HANDS_FRAC } * a.hand_fn.clamp(0.0, 1.0);
            pace_move(f, x, &c, v, dist, &mut out);
        }
        PaceKind::Sail => pace_move(f, x, &c, SAIL_HULL_MS.min(SAIL_WIND_FRAC * x.place.wind_ms), dist, &mut out),
        PaceKind::Lead => {
            let led = x.get(&f.patient).and_then(|p| p.walk_ms);
            match walk {
                Some(w) => pace_move(f, x, &c, led.map_or(w, |l| w.min(l)), dist, &mut out),
                None => out.gap = gap("speed_ms"),
            }
        }
        PaceKind::Follow => {
            let d = x.get(&f.patient).and_then(|p| p.dist_m).unwrap_or(0.0);
            match walk {
                Some(w) => {
                    pace_move(f, x, &c, w, Some((d - FOLLOW_KEEP_M).max(0.0)), &mut out);
                    out.process = true;
                }
                None => out.gap = gap("speed_ms"),
            }
        }
        PaceKind::Fly => match a.fly_ms {
            Some(v) => pace_move(f, x, &c, v, dist, &mut out),
            None => out.gap = Some(Gap::new("species", &["fly_ms"])),
        },
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Forced degree, progress, outcome (s13 4.3.5 - 4.3.8)
// ---------------------------------------------------------------------------------------------

/// Physics overrides the roll: an impossible jump or a sweeping current fail badly.
pub fn forced_degree(f: &MFrame, x: &MFacts, cost: &MCost) -> Option<Degree> {
    if f.cls == MCls::Jump && cost.jump.as_ref().is_some_and(|j| j.margin > JUMP_MARGIN_MAX) {
        return Some(Degree::Fumble);
    }
    if f.cls == MCls::Ford {
        let z = ford_zone(f, x);
        let hv = ford_hv(z.and_then(|z| z.depth_m).unwrap_or(0.0), z.and_then(|z| z.flow_ms).unwrap_or(x.place.water.flow_ms), x.actor.mass_kg);
        if hv > FORD_HV_SWEPT {
            return Some(Degree::Fumble);
        }
    }
    None
}

/// Share of the planned progress by degree: success 1, failure 0.5, worse 0.
pub fn progress_of(d: Option<i8>) -> f64 {
    match d {
        None | Some(1..=3) => 1.0,
        Some(-1) => 0.5,
        _ => 0.0,
    }
}

/// A motion trace record.
pub fn trace_of(f: &MFrame, x: &MFacts, degree: Option<i8>, metres: f64) -> Option<Trace> {
    let c = class(f.cls);
    let kind = c.trace?;
    if metres <= 0.0 && !matches!(kind, MTrace::Landing | MTrace::Scuffs) {
        return None;
    }
    let fade_h = if kind == MTrace::Wake { 0.05 } else { x.place.surface.fade_h() } / (1.0 + x.place.rain_mm_h.max(0.0));
    if fade_h <= 0.0 {
        return None;
    }
    let mut strength = kind.strength();
    if kind == MTrace::FootprintsLight && degree.is_some_and(|d| d <= -2) {
        strength = 0.5;
    }
    Some(Trace { place: x.place.id, kind: kind.key().to_string(), on: None, by: f.actor, fade_min: fade_h * 60.0, strength, meaning: Some(if kind == MTrace::Wake { "water".to_string() } else { x.place.surface.key().to_string() }) })
}

/// Signature: stealth classes betray themselves on failure; mishaps are loud.
pub fn signature(f: &MFrame, degree: Option<i8>) -> Signature {
    let c = class(f.cls);
    let mut s = Signature { sight: Some(if c.low { SightKind::Motion } else { SightKind::Figure }), sound: Some("footsteps".into()), volume: None, victim_volume: None, loud: c.loud, stealth: c.stealth, low: c.low, threat: false };
    if c.stealth && degree.is_some_and(|d| d <= -1) {
        s.loud = s.loud.max(1);
        s.sound = Some("crack_underfoot".into());
        s.stealth = false;
    }
    if degree.is_some_and(|d| d <= -3) {
        s.loud = s.loud.max(2);
        s.sound = Some(if matches!(f.cls, MCls::Row | MCls::Sail | MCls::Ford) { "splash".into() } else { "fall".into() });
    }
    s
}

/// Society flags: use of others' things or beasts, force on a person (feeds society.law.qualify).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocietyFlag {
    UseOfOthers { role: Role, what: Ent, owner: ActorId, kind: EntKind, cls: MCls },
    ForceOnPerson { who: Ent, cls: MCls },
}

pub fn society_flags(f: &MFrame, x: &MFacts) -> Vec<SocietyFlag> {
    let mut out = Vec::new();
    for (role, r) in [(Role::Patient, &f.patient), (Role::Instrument, &f.instrument), (Role::Destination, &f.destination)] {
        if let Some(e) = x.get(r) {
            if matches!(e.kind, EntKind::Thing | EntKind::Beast) {
                if let Some(o) = e.owner.filter(|o| *o != f.actor) {
                    out.push(SocietyFlag::UseOfOthers { role, what: e.id.clone(), owner: o, kind: e.kind, cls: f.cls });
                }
            }
        }
    }
    if matches!(f.cls, MCls::Lead | MCls::Drag | MCls::Push) {
        if let Some(p) = x.get(&f.patient).filter(|p| p.kind == EntKind::Person) {
            out.push(SocietyFlag::ForceOnPerson { who: p.id.clone(), cls: f.cls });
        }
    }
    out
}

/// Law events of the society flags (force on a person is struck; use of others' things qualifies
/// as nothing by itself, the society crate decides from the flag).
pub fn law_of(f: &MFrame, flags: &[SocietyFlag]) -> Vec<LawEvent> {
    flags
        .iter()
        .filter_map(|fl| match fl {
            SocietyFlag::ForceOnPerson { who, .. } => Some(LawEvent::new(Offence::Struck, f.actor, Some(who.clone()))),
            SocietyFlag::UseOfOthers { .. } => None,
        })
        .collect()
}

fn fall_wound(height: f64, surface: &str) -> WoundFx {
    // [NEW] severity grows with the fall height: 1 per 1.5 m (soft ground one step less) [unverified].
    let soft = matches!(surface, "snow" | "sand" | "soil");
    let sev = ((height / 1.5).ceil() as i64 - i64::from(soft)).clamp(1, 5) as u8;
    WoundFx { part: None, kind: WoundKind::Blunt, severity: sev, bleed_ml_min: 0.0, cause: format!("fall:{surface}") }
}

/// The outcome of one tick of a motion with a degree and a progress share.
pub fn outcome(f: &MFrame, x: &MFacts, degree: Option<i8>, cost: &MCost) -> Outcome {
    let a = &x.actor;
    let me = f.actor;
    let share = progress_of(degree);
    let mut eff = Vec::new();
    let mut seconds = cost.seconds.unwrap_or(x.step_s);
    let mut metres = 0.0;
    let mut finished = share > 0.0;
    let mut process = None;
    if let Some(total) = cost.metres {
        let done = x.process.as_ref().map_or(0.0, |p| p.done_m);
        let left = (total - done).max(0.0);
        metres = left.min(cost.speed_ms * x.step_s * share);
        finished = left - metres <= 1e-6 && share > 0.0;
        seconds = if finished && cost.speed_ms > 0.0 { x.step_s.min(metres / cost.speed_ms) } else { x.step_s };
        if f.cls == MCls::Jump {
            seconds = JUMP_SECONDS;
        }
        if cost.process {
            process = Some(ProcessState { cls: format!("{FAMILY}.{}", f.cls.key()), actor: me, target: f.destination.clone().or_else(|| f.patient.clone()), seconds, done_m: done + metres, total_m: total, finished, passive: false });
        }
    }
    eff.push(SocEffect::Time { who: me, seconds });
    let mishap = degree.is_some_and(|d| d <= -3);
    let posture = |p: Posture| SocEffect::Posture { who: me, to: p };
    match f.cls {
        MCls::Crawl => eff.push(posture(Posture::LieDown)),
        MCls::Mount if finished && !mishap => eff.push(posture(Posture::Sit)),
        MCls::Dismount | MCls::Lift | MCls::Jump | MCls::ClimbDown if finished && !mishap => eff.push(posture(Posture::Stand)),
        MCls::Ford if mishap => eff.push(posture(Posture::Swim)),
        _ => {}
    }
    if metres > 0.0 {
        eff.push(SocEffect::Move { who: me, cls: f.cls.key().to_string(), metres, target: f.destination.clone().or_else(|| f.patient.clone()), up_m: cost.up_m * if cost.metres.unwrap_or(0.0) > 0.0 { metres / cost.metres.unwrap_or(1.0) } else { 0.0 }, finished });
    }
    let st = |who: Ent, key: &str, on: bool, vs: Vals| SocEffect::State { who, key: key.to_string(), on, vals: vs };
    let surf = x.place.surface.fall_key(x.place.indoors);
    if mishap {
        match f.cls {
            MCls::Climb | MCls::ClimbDown => {
                eff.push(st(Ent::Actor(me), "elevated_m", true, vals(vec![("m", Val::Num(0.0))])));
                eff.push(posture(Posture::LieDown));
                eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: fall_wound(a.elevated_m + 0.5 * cost.up_m.max(0.0), surf) });
            }
            MCls::Jump => {
                eff.push(posture(Posture::LieDown));
                let j = cost.jump.as_ref();
                if j.is_some_and(|j| j.into_water) {
                    eff.push(st(Ent::Actor(me), "in_water", true, Vals::new()));
                } else if j.is_some_and(|j| j.drop_m > 0.0) {
                    eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: fall_wound(j.map_or(0.0, |j| j.drop_m), surf) });
                }
            }
            MCls::Mount | MCls::Ride => {
                eff.push(st(Ent::Actor(me), "riding", false, Vals::new()));
                eff.push(posture(Posture::LieDown));
                eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: fall_wound(MOUNT_HEIGHT_M, surf) });
            }
            MCls::Ford => {
                eff.push(st(Ent::Actor(me), "in_water", true, Vals::new()));
                eff.push(st(Ent::Actor(me), "swept", true, Vals::new()));
            }
            MCls::Lift | MCls::Load | MCls::Unload | MCls::Drag | MCls::Roll | MCls::Push => {
                if let Some(p) = &f.patient {
                    eff.push(st(p.clone(), "dropped", true, Vals::new()));
                }
                if matches!(f.cls, MCls::Lift | MCls::Load) {
                    eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: WoundFx { part: None, kind: WoundKind::Crush, severity: 1, bleed_ml_min: 0.0, cause: "back_strain".into() } });
                }
            }
            MCls::Row | MCls::Sail => eff.push(st(Ent::Actor(me), "drift", true, Vals::new())),
            MCls::Lead => {
                if let Some(p) = &f.patient {
                    eff.push(st(p.clone(), "broke_free", true, vals(vec![("from", Val::Ent(Ent::Actor(me)))])));
                }
            }
            MCls::Drive => {
                if let Some(v) = vehicle_of(f, x, "cart") {
                    eff.push(st(v.id.clone(), "stuck", true, Vals::new()));
                }
            }
            _ => eff.push(posture(Posture::LieDown)),
        }
    } else if finished || degree.is_none_or(|d| d >= 1) {
        match f.cls {
            MCls::Mount => {
                if let Some(b) = &f.instrument {
                    eff.push(st(Ent::Actor(me), "riding", true, vals(vec![("on", Val::Ent(b.clone()))])));
                }
            }
            MCls::Dismount => {
                eff.push(st(Ent::Actor(me), "riding", false, Vals::new()));
                // [NEW] PY bug 7: a dismount always passes the drop to the injury model, no wound unless degree <= -1.
            }
            MCls::Lift => {
                if let Some(p) = &f.patient {
                    eff.push(SocEffect::Item { item: p.clone(), from: x.get(&f.patient).and_then(|e| e.holder.clone()), to: Ent::Actor(me), slot: Some("hand".into()) });
                }
            }
            MCls::Load => {
                if let (Some(p), Some(d)) = (&f.patient, &f.destination) {
                    let slot = if x.get(&f.destination).is_some_and(|e| e.kind == EntKind::Beast) { "pack" } else { "transport" };
                    eff.push(SocEffect::Item { item: p.clone(), from: Some(Ent::Actor(me)), to: d.clone(), slot: Some(slot.into()) });
                }
            }
            MCls::Unload => {
                if let Some(p) = &f.patient {
                    let to = x.place.id.map_or(Ent::Actor(me), Ent::Place);
                    eff.push(SocEffect::Item { item: p.clone(), from: f.source.clone(), to, slot: Some("place".into()) });
                }
            }
            MCls::Climb if finished => {
                let h = x.get(&f.destination).or(x.get(&f.patient)).and_then(|t| t.height_m).unwrap_or(a.elevated_m + cost.up_m);
                eff.push(st(Ent::Actor(me), "elevated_m", true, vals(vec![("m", Val::Num(h))])));
            }
            MCls::ClimbDown if finished => eff.push(st(Ent::Actor(me), "elevated_m", true, vals(vec![("m", Val::Num(0.0))]))),
            MCls::Follow => {
                if let Some(p) = &f.patient {
                    eff.push(st(Ent::Actor(me), "following", true, vals(vec![("target", Val::Ent(p.clone()))])));
                }
            }
            MCls::Lead => {
                if let Some(p) = &f.patient {
                    eff.push(st(Ent::Actor(me), "leading", true, vals(vec![("target", Val::Ent(p.clone()))])));
                }
            }
            MCls::Row | MCls::Sail | MCls::Drive => {
                if let Some(v) = vehicle_of(f, x, if f.cls == MCls::Drive { "cart" } else { "boat" }) {
                    eff.push(st(Ent::Actor(me), "aboard", true, vals(vec![("on", Val::Ent(v.id.clone()))])));
                }
            }
            MCls::Ford => {
                let d = ford_zone(f, x).and_then(|z| z.depth_m).unwrap_or(0.0);
                eff.push(st(Ent::Actor(me), "wet_to", true, vals(vec![("depth_m", Val::Num(d))])));
            }
            MCls::Jump => {
                // [NEW] PY bug 7: a successful jump down from height still lands: a landing wound when the drop
                // exceeds 2 m (degree 1 adds one severity step).
                if let Some(j) = &cost.jump {
                    if j.drop_m > 2.0 && !j.into_water {
                        let mut w = fall_wound(j.drop_m - 1.5, surf);
                        if degree == Some(1) {
                            w.severity = (w.severity + 1).min(5);
                        }
                        eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: w });
                    }
                }
            }
            _ => {}
        }
    }
    let traces = trace_of(f, x, degree, metres).into_iter().collect();
    let flags = society_flags(f, x);
    let result = if mishap {
        "fumble"
    } else if finished {
        "ok"
    } else if share > 0.0 {
        "going"
    } else {
        "fail"
    };
    Outcome { result: result.to_string(), effects: eff, traces, law: law_of(f, &flags), signature: signature(f, degree), process, gaps: cost.gap.clone().into_iter().collect(), seconds }
}

/// Full motion pipeline: judge, cost, forced degree or roll, outcome. Refusals with attempt cost a step.
pub fn run(f: &MFrame, x: &MFacts, phys: &dyn Physics, roll: &RollCtx) -> Result<Outcome, Refusal<MReason>> {
    judge(f, x)?;
    if let Some(d) = delegate_of(f, x) {
        return Ok(Outcome { result: format!("delegate:{}", d.verb), seconds: 0.0, ..Outcome::default() });
    }
    let k = cost(f, x);
    if let Some(r) = k.refuse {
        return Err(Refusal::new(r, true));
    }
    if let Some(g) = &k.gap {
        return Ok(Outcome { result: "gap".into(), gaps: vec![g.clone()], ..Outcome::default() });
    }
    let degree = match forced_degree(f, x, &k) {
        Some(d) => Some(d.value()),
        None => match check_spec(f, x, k.jump.as_ref()) {
            None => None,
            // s13 invariant 7: a missing skill sheet is a Gap, never a guessed roll.
            Some(spec) => match phys.check(f.actor, &spec, &roll.key("check")) {
                Some(d) => Some(d.value()),
                None => return Ok(Outcome { result: "gap".into(), gaps: vec![Gap::new("sheet", &["skill"])], ..Outcome::default() }),
            },
        },
    };
    Ok(outcome(f, x, degree, &k))
}

/// Action menu (s13 4.3.10): ranked rows, each passing the judge.
pub fn offer(x: &MFacts) -> Vec<OfferRow> {
    let me = x.actor.id;
    let mut cand: Vec<(MCls, Option<Ent>, i32, MFrame)> = Vec::new();
    for e in x.ents.values().filter(|e| e.seen) {
        let id = e.id.clone();
        if e.kind == EntKind::Zone && e.depth_m.is_some_and(|d| d > 0.0) {
            cand.push((MCls::Ford, Some(id.clone()), 6, MFrame::new(MCls::Ford, me).dest(id.clone())));
        }
        if e.has_any(&["climbable", "tree", "ladder", "rope", "rock", "wall"]) {
            cand.push((MCls::Climb, Some(id.clone()), 4, MFrame::new(MCls::Climb, me).dest(id.clone())));
        }
        if e.kind == EntKind::Beast {
            cand.push((MCls::Mount, Some(id.clone()), 3, MFrame::new(MCls::Mount, me).inst(id.clone())));
            cand.push((MCls::Lead, Some(id.clone()), 3, MFrame::new(MCls::Lead, me).patient(id.clone())));
        }
        if matches!(e.kind, EntKind::Person | EntKind::Beast) {
            cand.push((MCls::Follow, Some(id.clone()), 2, MFrame::new(MCls::Follow, me).patient(id.clone())));
            cand.push((MCls::Sneak, Some(id.clone()), 2, MFrame::new(MCls::Sneak, me).dest(id.clone())));
        }
        if e.kind == EntKind::Thing && e.holder.is_none() {
            if e.has_any(&["round", "wheeled", "barrel", "log", "wheel"]) {
                cand.push((MCls::Roll, Some(id.clone()), 3, MFrame::new(MCls::Roll, me).patient(id.clone())));
            }
            if e.mass_kg.is_some_and(|m| m > x.actor.one_hand_kg) {
                cand.push((MCls::Lift, Some(id.clone()), 2, MFrame::new(MCls::Lift, me).patient(id.clone())));
                cand.push((MCls::Drag, Some(id.clone()), 2, MFrame::new(MCls::Drag, me).patient(id.clone())));
            }
        }
        if e.tags.contains("boat") {
            cand.push((MCls::Row, Some(id.clone()), 5, MFrame::new(MCls::Row, me).inst(id.clone())));
            cand.push((MCls::Sail, Some(id.clone()), 4, MFrame::new(MCls::Sail, me).inst(id.clone())));
        }
        if e.tags.contains("cart") {
            cand.push((MCls::Drive, Some(id.clone()), 4, MFrame::new(MCls::Drive, me).inst(id.clone())));
        }
        if let Some(h) = &e.holder {
            if x.ents.get(h).is_some_and(|hh| hh.seen) {
                let mut fr = MFrame::new(MCls::Unload, me).patient(id.clone());
                fr.source = Some(h.clone());
                cand.push((MCls::Unload, Some(id.clone()), 1, fr));
            }
        }
        if e.kind == EntKind::Exit || (e.kind == EntKind::Zone && e.depth_m.is_none_or(|d| d <= 0.0)) {
            cand.push((MCls::Crawl, Some(id.clone()), 1, MFrame::new(MCls::Crawl, me).dest(id.clone())));
        }
    }
    if x.actor.riding.is_some() {
        cand.push((MCls::Dismount, None, 2, MFrame::new(MCls::Dismount, me)));
    }
    if x.actor.elevated_m > 0.0 {
        cand.push((MCls::ClimbDown, None, 5, MFrame::new(MCls::ClimbDown, me)));
    }
    if x.actor.abilities.contains(&Ability::Fly) {
        cand.push((MCls::Fly, None, 3, MFrame::new(MCls::Fly, me)));
    }
    let mut rows: Vec<OfferRow> = cand.into_iter().filter(|(_, _, _, fr)| judge(fr, x).is_ok()).map(|(c, t, s, _)| OfferRow { cls: format!("{FAMILY}.{}", c.key()), target: t, score: s }).collect();
    sort_offers(&mut rows);
    rows
}

/// Stable check key: 1 + crc32-like hash of the parts mod 2^30 (here: the we-core keyed hash; never
/// the language hash()).
pub fn check_key(parts: &[&str]) -> u64 {
    let s = we_core::rng::Stream::from_key(we_core::rng::Key128 { k0: 0x6d6f_7469_6f6e, k1: 0 }).sub(parts.join("|").as_str());
    1 + (s.u64_at(0) % (1 << 30))
}
