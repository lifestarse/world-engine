//! Family violence (s13 3): violence and restraint outside the combat-round engine, plus the seam to it.
//! Classes the fight engine already implements are delegated (compiled to we-fight 'Move's); the rest
//! are executed natively here. Pure functions: (frame, facts) -> judge / plan / cost; executor
//! (frame, facts, kit) -> raw result; outcome(raw) -> effects.

use crate::common::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use we_acts::Prim;
use we_contracts::keys::DoorId;
use we_contracts::ports::{BodyTiming, TimedAct};
use we_contracts::scales::{
    DoorState, RefuseReason, Role, TargetKind, VitalStatus, Volume, WoundKind,
};
use we_core::id::{ActorId, PlaceId};
use we_core::scale::{BodyPart, Degree, Difficulty, SkillId};

/// Family id.
pub const FAMILY: &str = "violence";

// ---------------------------------------------------------------------------------------------
// Constants (consts.json, s13 3.2)
// ---------------------------------------------------------------------------------------------

/// Default reach when the actor's is unknown: arm ~0.7 m + lean [estimate].
pub const CONTACT_M: f64 = 1.0;
/// Manual movements (~1 s each) to tie wrists; a compliant person is tied in 15-30 s [estimate].
pub const BIND_WRISTS_N: f64 = 20.0;
pub const BIND_LEGS_N: f64 = 12.0;
pub const GAG_N: f64 = 8.0;
pub const BLINDFOLD_N: f64 = 6.0;
pub const TAKE_N: f64 = 2.0;
pub const ROB_N: f64 = 12.0;
pub const CAPTURE_N: f64 = 3.0;
pub const POISON_N: f64 = 4.0;
/// Resistance doubles manual work.
pub const RESIST_MULT: f64 = 2.0;
/// Extra breath a one-handed choke leaves.
pub const VENT_ONE_HAND_ADD: f64 = 0.25;
/// A ligature leaves no breath.
pub const VENT_LIGATURE: f64 = 0.0;
/// One step of attack advantage against a motionless target.
pub const HELPLESS_ADVANTAGE: i32 = 1;
/// Kick / shoulder versus arm pulling force: untrained straight kick peak ~1.5-2.5 kN [estimate].
pub const KICK_MULT: f64 = 4.0;
/// Straight kick 2008.6 +- 284.8 N [review source, not door-specific; +- read as SD]
/// (PLACES_SOURCES_2026-11-30 4). Only the relative spread is used.
pub const BREAK_MEAN_N: f64 = 2008.6;
pub const BREAK_SD_N: f64 = 284.8;
/// Darkness threshold for sneaking, lx (twilight 3-10 lx).
pub const DARK_LUX: f64 = 5.0;
/// Pace floor.
pub const MIN_PACE: f64 = 0.05;

/// Aims of torture (uniform pick).
pub const TORTURE_AIMS: [BodyPart; 4] = [
    BodyPart::LeftArm,
    BodyPart::RightArm,
    BodyPart::LeftLeg,
    BodyPart::RightLeg,
];

// ---------------------------------------------------------------------------------------------
// Data model (s13 3.1)
// ---------------------------------------------------------------------------------------------

macro_rules! keyed_enum {
    ($(#[$m:meta])* $name:ident { $($v:ident => $k:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum $name { $(#[serde(rename = $k)] $v),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            pub const fn key(self) -> &'static str { match self { $($name::$v => $k),+ } }
            pub fn from_key(s: &str) -> Option<$name> { match s { $($k => Some($name::$v),)+ _ => None } }
        }
    };
}
#[allow(unused_imports)]
pub(crate) use keyed_enum;

keyed_enum!(
/// The 33 violence classes.
VCls {
    Attack => "attack", Strike => "strike", Grab => "grab", Shove => "shove", Restrain => "restrain", Wrestle => "wrestle",
    DragOff => "drag_off", Surrender => "surrender", Flee => "flee", Pursue => "pursue", Breakthrough => "breakthrough",
    Threaten => "threaten", Defend => "defend", Hide => "hide", BreakDoor => "break_door",
    Beat => "beat", Choke => "choke", Bind => "bind", Gag => "gag", Blindfold => "blindfold", Disarm => "disarm", Rob => "rob",
    Capture => "capture", Guard => "guard", Torture => "torture", Execute => "execute", Stun => "stun", Poison => "poison",
    Ambush => "ambush", LockIn => "lock_in", Shield => "shield", BreakBarrier => "break_barrier", BreakFree => "break_free",
});

keyed_enum!(
    /// Physical preconditions.
    VNeed { Hands => "hands", Hands2 => "hands2", JawsOk => "jaws_ok", Contact => "contact", ConsciousPatient => "conscious_patient",
        AlivePatient => "alive_patient", NotWater => "not_water", PatientFeels => "patient_feels" });

keyed_enum!(
    /// Delegate conditions.
    DelegateCond { Always => "always", Fight => "fight", FightResisting => "fight_resisting", Resisting => "resisting",
        CaptiveAsked => "captive_asked", CaptiveHeld => "captive_held", ArmedResisting => "armed_resisting" });

keyed_enum!(
    /// Check kinds.
    CheckKind { Blow => "blow", Grip => "grip", Craft => "craft", Sneak => "sneak", Push => "push", Force => "force", None => "none" });

keyed_enum!(
    /// Body-timing unit of the work.
    WorkUnit { Manual => "manual", Door => "door", Round => "round", Step => "step" });

keyed_enum!(
    /// When a trace is left.
    TraceWhen { Always => "always", Success => "success", Resisted => "resisted", Wound => "wound", Bleeding => "bleeding" });

keyed_enum!(
    /// On what a trace lies.
    TraceOn { Place => "place", Patient => "patient", Material => "material" });

keyed_enum!(
    /// Violence trace kinds.
    VTrace { Blood => "blood", Scuffle => "scuffle", Splinters => "splinters", PoisonSmell => "poison_smell", Lair => "lair",
        NeckMarks => "neck_marks", RopeMarks => "rope_marks", Bruises => "bruises" });

keyed_enum!(
    /// Menu filter kinds.
    OfferKind { Never => "never", Always => "always", Helpless => "helpless", HelplessResistFree => "helpless_resist_free",
        Held => "held", Armed => "armed", Restrained => "restrained", Door => "door", Barrier => "barrier", Toxic => "toxic" });

keyed_enum!(
    /// Item-definition properties (s13 3.2 props: in Rust these are item tags, not name lookups).
    ThingProp { Cordage => "cordage", Cloth => "cloth", Toxic => "toxic", Edible => "edible", Lever => "lever", Heavy => "heavy",
        Edge => "edge", Weapon => "weapon" });

keyed_enum!(
    /// Fight weapon class of a thing (axe counts as club).
    WeaponClass { Knife => "knife", Sword => "sword", Spear => "spear", Club => "club", Fist => "fist" });

keyed_enum!(
    /// Where a delegate goes.
    DelegatePath { Fight => "fight", World => "world", Link => "link" });

keyed_enum!(
    /// Manner words of the frame.
    VManner { Quiet => "quiet", Legs => "legs", Hang => "hang", Rope => "rope" });

/// A delegate rule (first matching wins, in data order).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DelegateRule {
    pub when: DelegateCond,
    pub path: DelegatePath,
    /// Fight move key or world/link verb.
    pub verb: &'static str,
    pub target_kind: TargetKind,
}

/// When in a step the plan step happens.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum At {
    Before,
    During,
    After,
}

/// A plan step of a native class.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PlanStep {
    pub prim: Prim,
    pub at: At,
    pub roles: &'static [Role],
}

/// Check configuration of a class.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CheckCfg {
    pub kind: CheckKind,
    pub skill: Option<SkillId>,
    pub difficulty: Difficulty,
    pub versus: Option<SkillId>,
    pub resist_difficulty: Option<Difficulty>,
    pub bonds_skill: Option<SkillId>,
    pub bonds_difficulty: Option<Difficulty>,
}

/// A trace rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TraceRule {
    pub kind: VTrace,
    pub on: TraceOn,
    pub when: TraceWhen,
}

/// Static signature of a class.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ClassSig {
    pub sight: SightKind,
    pub sound: Option<Volume>,
    pub victim: Option<Volume>,
    pub threat: bool,
}

/// What a take-executor takes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TakeKind {
    Weapons,
    Things,
}

/// One violence class (s13 3.1 'ViolenceClass').
#[derive(Clone, Debug, PartialEq)]
pub struct VClass {
    pub cls: VCls,
    pub need_patient: bool,
    pub needs: &'static [VNeed],
    pub delegate: &'static [DelegateRule],
    pub native: bool,
    pub plan: &'static [PlanStep],
    pub check: CheckCfg,
    pub work: (WorkUnit, f64),
    pub met: Met,
    pub met_resisted: Option<Met>,
    pub process: bool,
    pub take: Option<TakeKind>,
    pub sig: ClassSig,
    pub trace: &'static [TraceRule],
    pub offence: Option<Offence>,
    pub offence_wound: Option<Offence>,
    pub skip_captive: bool,
    pub skip_war: bool,
    pub skip_sentence: bool,
    pub skip_own: bool,
    pub offer: OfferKind,
}

use CheckKind as K;
use DelegateCond as W;
use DelegatePath as P;
use Difficulty as D;
use TargetKind as T;
use TraceOn as On;
use TraceWhen as Wh;
use VNeed as N;
use VTrace as Tr;

const PAT: &[Role] = &[Role::Patient];
const NONE: &[Role] = &[];
const WR: Option<SkillId> = Some(SkillId::WRESTLING);

// ---------------------------------------------------------------------------------------------
// Facts and frame
// ---------------------------------------------------------------------------------------------

/// A thing the actor perceives (held, owned, carried by the patient, the frame's instrument/material).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thing {
    pub id: Ent,
    #[serde(default)]
    pub props: BTreeSet<ThingProp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon: Option<WeaponClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ActorId>,
    /// Substance tag (poisons).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub substance: Option<String>,
}

/// Actor facts (all optional data never blocks a check).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VActor {
    pub id: ActorId,
    #[serde(default)]
    pub beast: bool,
    pub alive: bool,
    pub conscious: bool,
    #[serde(default)]
    pub asleep: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hands_free: Option<u8>,
    pub hands: u8,
    #[serde(default)]
    pub jaws: bool,
    /// Exhausted.
    #[serde(default)]
    pub spent: bool,
    #[serde(default)]
    pub in_water: bool,
    #[serde(default)]
    pub held: Vec<Thing>,
    #[serde(default)]
    pub owned: Vec<Thing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach_m: Option<f64>,
    /// Body tempo, 1.0 nominal; divides the seconds of the rounds.
    pub pace: f64,
    #[serde(default)]
    pub bound: bool,
    #[serde(default = "yes")]
    pub bound_firm: bool,
    #[serde(default)]
    pub held_by: Vec<ActorId>,
    #[serde(default)]
    pub blind: bool,
    /// Doors the actor holds keys to.
    #[serde(default)]
    pub keys: BTreeSet<DoorId>,
}

/// Kind of patient.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PKind {
    Person,
    Beast,
    Door,
    Gate,
    Window,
    Shutter,
    Barrier,
    Item,
}

/// Captive state.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Captive {
    #[default]
    None,
    Asked,
    Held,
}

/// A door or barrier as the actor knows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VDoor {
    pub id: Ent,
    pub state: DoorState,
    #[serde(default)]
    pub lockable: bool,
    /// None = unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_ok: Option<bool>,
    /// Breaking strength, N (None = unset: a Gap).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength_n: Option<f64>,
    /// Names of the material constants that are missing when strength is unset.
    #[serde(default)]
    pub strength_missing: Vec<String>,
    /// The space record of the door (s13 3.3.10). When set, break_barrier delegates to
    /// `we_space::doors::door_act(door, Break, force)`, which decides against the door's own strength.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<we_contracts::space::Door>,
}

/// Patient facts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VPatient {
    pub id: Ent,
    pub kind: PKind,
    pub present: bool,
    pub dist_m: f64,
    pub alive: bool,
    pub conscious: bool,
    #[serde(default)]
    pub asleep: bool,
    #[serde(default)]
    pub bound: bool,
    #[serde(default)]
    pub gagged: bool,
    #[serde(default)]
    pub blind: bool,
    #[serde(default)]
    pub held_by: Vec<ActorId>,
    #[serde(default)]
    pub captive: Captive,
    #[serde(default)]
    pub consent: bool,
    #[serde(default)]
    pub armed: Vec<Thing>,
    #[serde(default)]
    pub things: Vec<Thing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<VDoor>,
    /// Already behind the door.
    #[serde(default)]
    pub beyond: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength_n: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ActorId>,
    #[serde(default = "yes")]
    pub in_fight: bool,
    /// Wears armour (striker self-injury).
    #[serde(default)]
    pub armour: bool,
}

/// Trace environment of a place.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum VEnv {
    Indoor,
    #[default]
    Dry,
    Rain,
    Snow,
    Water,
}

/// Place facts.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct VPlace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<PlaceId>,
    #[serde(default)]
    pub cover: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lux: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<VDoor>,
    #[serde(default)]
    pub env: VEnv,
}

/// A witness of the act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Witness {
    pub id: ActorId,
    pub sees: bool,
    #[serde(default)]
    pub hears: bool,
    #[serde(default)]
    pub guarding: bool,
}

/// Seconds of the work units for the actor's body, from the body timing port (`Timing::of`). None = the
/// body cannot do it or nobody timed it: a Gap when it is needed.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Timing {
    /// "take": one manual movement, ~1 s.
    pub manual_s: Option<f64>,
    pub close_door_s: Option<f64>,
    pub key_in_lock_s: Option<f64>,
    pub round_s: Option<f64>,
    pub step_s: Option<f64>,
}

/// The violence facts snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VFacts {
    pub actor: VActor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patient: Option<VPatient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<Thing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<Thing>,
    #[serde(default)]
    pub place: VPlace,
    /// A fight is on in the scene.
    #[serde(default)]
    pub fight: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_s: Option<f64>,
    #[serde(default)]
    pub witnesses: Vec<Witness>,
    #[serde(default)]
    pub at_war_with_victim: bool,
    #[serde(default)]
    pub self_defence: bool,
    /// Execution by lawful sentence.
    #[serde(default)]
    pub sentence: bool,
    #[serde(default)]
    pub timing: Timing,
}

/// A violence frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VFrame {
    pub cls: VCls,
    pub actor: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patient: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manner: Option<VManner>,
}

// ---------------------------------------------------------------------------------------------
// Judge (s13 3.3.4)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Violence refusal reasons (physical impossibility only).
    VReason { NoPatient => "no_patient", ActorOut => "actor_out", ActorSpent => "actor_spent", InWater => "in_water",
        NoHands => "no_hands", NoHandsKind => "no_hands_kind", Unreachable => "unreachable", PatientDead => "patient_dead",
        PatientNumb => "patient_numb", PatientOut => "patient_out", NoCord => "no_cord", NoCloth => "no_cloth", NoPoison => "no_poison",
        NoVehicle => "no_vehicle", Unarmed => "unarmed", EmptyHanded => "empty_handed", NotRestrained => "not_restrained",
        NoBarrier => "no_barrier", BarrierOpen => "barrier_open", NoDoor => "no_door", NoLock => "no_lock", NoKey => "no_key",
        NotInFight => "not_in_fight" });

/// The ruling of the violence judge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VVerdict {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal<VReason>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<Delegate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quals: Vec<LawEvent>,
}

// ---------------------------------------------------------------------------------------------
// Decompose (s13 3.3.3)
// ---------------------------------------------------------------------------------------------

/// A plan step instance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VStep {
    pub prim: Prim,
    pub at: At,
    pub roles: Vec<Role>,
}

/// A plan or one delegate step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VPlan {
    Plan(Vec<VStep>),
    Delegate(Delegate),
}

// ---------------------------------------------------------------------------------------------
// Check spec (s13 3.3.6)
// ---------------------------------------------------------------------------------------------

/// A violence check: kind plus the skill spec (None for blow/force/none).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VCheck {
    pub kind: CheckKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<CheckSpec>,
}

// ---------------------------------------------------------------------------------------------
// Cost (s13 3.3.7)
// ---------------------------------------------------------------------------------------------

/// Cost of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VCost {
    pub seconds: f64,
    pub met: Met,
    pub process: bool,
    pub resisting: bool,
}

// ---------------------------------------------------------------------------------------------
// Executors (s13 3.3.10)
// ---------------------------------------------------------------------------------------------

/// What a blow did (the body crate's strike_wound through the port).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Blow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wound: Option<WoundFx>,
    /// Self-injury of the striker (knuckles on armour): an actor wound, never the "wounded" offence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub striker_wound: Option<WoundFx>,
    pub vital: VitalStatus,
}

/// The body port of the violence executors (injury.strike_wound, vital_status).
pub trait BlowPort {
    fn strike_wound(
        &self,
        actor: ActorId,
        patient: &VPatient,
        aim: Option<BodyPart>,
        weapon: WeaponClass,
        advantage: i32,
        key: &we_checks::dice::RollKey,
    ) -> Option<Blow>;
}

/// [NEW] A simple deterministic blow model for stand-alone use and tests: severity from a d6 plus
/// advantage plus weapon (club/fist 0, knife/spear +1, sword +2); severity >= 5 on head/neck/chest kills,
/// >= 4 knocks out; edged weapons bleed 5 ml/min per severity step; fist on armour hurts the knuckles.
#[derive(Copy, Clone, Debug, Default)]
pub struct SimpleBlows<'a> {
    pub dice: Option<&'a dyn Physics>,
}

/// The executor kit: physics, body and the roll context.
pub struct VKit<'a> {
    pub phys: &'a dyn Physics,
    pub body: &'a dyn BlowPort,
    pub roll: RollCtx,
}

/// Raw result of an executor.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct VRaw {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<i8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versus_won: Option<bool>,
    #[serde(default)]
    pub wounds: Vec<WoundFx>,
    #[serde(default)]
    pub self_wounds: Vec<WoundFx>,
    #[serde(default)]
    pub bleeding: bool,
    #[serde(default)]
    pub dead: bool,
    #[serde(default)]
    pub out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vent: Option<f64>,
    #[serde(default)]
    pub took: Vec<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door_to: Option<DoorState>,
    #[serde(default)]
    pub held: bool,
    #[serde(default)]
    pub detected_by: Vec<ActorId>,
    /// Instrument used by tie/poison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<Ent>,
    /// Break force applied, N.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_n: Option<f64>,
    pub seconds: f64,
    #[serde(default)]
    pub resisting: bool,
}

// ---------------------------------------------------------------------------------------------
// Outcome (s13 3.3.11)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Result of a violence act.
    VResult { Ok => "ok", Partial => "partial", Fail => "fail", Fumble => "fumble", Resisted => "resisted", Held => "held",
        Out => "out", Dead => "dead", Seen => "seen" });

#[cfg(test)]
mod tests;

mod class;
pub use class::*;

mod judge;
pub use judge::*;

mod execute;
pub use execute::*;
