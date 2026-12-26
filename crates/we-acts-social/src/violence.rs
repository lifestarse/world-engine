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
use we_contracts::scales::{DoorState, RefuseReason, Role, TargetKind, VitalStatus, Volume, WoundKind};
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

/// Breath left to a choked victim by check degree.
pub fn vent_by_degree(d: i8) -> f64 {
    match d {
        3 => 0.0,
        2 => 0.05,
        1 => 0.2,
        -1 => 0.7,
        _ => 1.0,
    }
}

/// Tool multipliers for breaking (lever 2.0, heavy 2.5, edge 1.5).
pub fn tool_mult(p: ThingProp) -> f64 {
    match p {
        ThingProp::Lever => 2.0,
        ThingProp::Heavy => 2.5,
        ThingProp::Edge => 1.5,
        _ => 1.0,
    }
}

/// Aims of torture (uniform pick).
pub const TORTURE_AIMS: [BodyPart; 4] = [BodyPart::LeftArm, BodyPart::RightArm, BodyPart::LeftLeg, BodyPart::RightLeg];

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

impl WeaponClass {
    /// Damage kind of the weapon.
    pub fn wound_kind(self) -> WoundKind {
        match self {
            WeaponClass::Knife | WeaponClass::Sword => WoundKind::Cut,
            WeaponClass::Spear => WoundKind::Pierce,
            WeaponClass::Club | WeaponClass::Fist => WoundKind::Blunt,
        }
    }
    /// Execute aims: cut -> neck, pierce -> chest, blunt -> head.
    pub fn execute_aim(self) -> BodyPart {
        match self.wound_kind() {
            WoundKind::Cut => BodyPart::Neck,
            WoundKind::Pierce => BodyPart::Chest,
            _ => BodyPart::Head,
        }
    }
}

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

const fn dr(when: DelegateCond, path: DelegatePath, verb: &'static str, target_kind: TargetKind) -> DelegateRule {
    DelegateRule { when, path, verb, target_kind }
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

const fn ps(prim: Prim, at: At, roles: &'static [Role]) -> PlanStep {
    PlanStep { prim, at, roles }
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

const fn ck(kind: CheckKind, skill: Option<SkillId>, difficulty: Difficulty, versus: Option<SkillId>, resist: Option<Difficulty>) -> CheckCfg {
    CheckCfg { kind, skill, difficulty, versus, resist_difficulty: resist, bonds_skill: None, bonds_difficulty: None }
}

/// A trace rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TraceRule {
    pub kind: VTrace,
    pub on: TraceOn,
    pub when: TraceWhen,
}

const fn tr(kind: VTrace, on: TraceOn, when: TraceWhen) -> TraceRule {
    TraceRule { kind, on, when }
}

/// Static signature of a class.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ClassSig {
    pub sight: SightKind,
    pub sound: Option<Volume>,
    pub victim: Option<Volume>,
    pub threat: bool,
}

const fn sg(sight: SightKind, sound: Option<Volume>, victim: Option<Volume>, threat: bool) -> ClassSig {
    ClassSig { sight, sound, victim, threat }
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

fn base(cls: VCls) -> VClass {
    VClass {
        cls,
        need_patient: true,
        needs: &[],
        delegate: &[],
        native: false,
        plan: &[],
        check: ck(K::None, None, D::Average, None, None),
        work: (WorkUnit::Round, 1.0),
        met: Met::Rest,
        met_resisted: None,
        process: false,
        take: None,
        sig: sg(SightKind::Figure, None, None, false),
        trace: &[],
        offence: None,
        offence_wound: None,
        skip_captive: false,
        skip_war: false,
        skip_sentence: false,
        skip_own: false,
        offer: OfferKind::Never,
    }
}

/// The class table (classes.json, embedded as Rust data).
pub fn class(cls: VCls) -> VClass {
    use VCls as C;
    let mut c = base(cls);
    match cls {
        C::Attack => {
            c.delegate = const { &[dr(W::Fight, P::Fight, "strike", T::Enemy), dr(W::Always, P::World, "strike", T::Person)] };
            c.plan = const { &[ps(Prim::MoveSelf, At::Before, PAT), ps(Prim::Strike, At::During, PAT)] };
            c.met = Met::Fight;
            c.offence = Some(Offence::Struck);
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Strike => {
            c.delegate = const { &[dr(W::Fight, P::Fight, "strike", T::Enemy), dr(W::Always, P::World, "strike", T::Person)] };
            c.plan = const { &[ps(Prim::Strike, At::During, PAT)] };
            c.met = Met::Fight;
            c.offence = Some(Offence::Struck);
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Grab => {
            c.delegate = const { &[dr(W::Fight, P::Fight, "grab", T::Enemy), dr(W::Always, P::World, "grab", T::Person)] };
            c.plan = const { &[ps(Prim::Grasp, At::During, PAT)] };
            c.met = Met::Wrestle;
            c.offence = Some(Offence::Struck);
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), None, true);
        }
        C::Shove => {
            c.delegate = const { &[dr(W::Fight, P::Fight, "shove", T::Enemy), dr(W::Always, P::World, "push", T::Person)] };
            c.plan = const { &[ps(Prim::ExertForce, At::During, PAT)] };
            c.met = Met::Wrestle;
            c.offence = Some(Offence::Struck);
        }
        C::Restrain => {
            c.delegate = const { &[dr(W::Fight, P::Fight, "keep", T::Enemy), dr(W::Always, P::World, "hold", T::Person)] };
            c.plan = const { &[ps(Prim::Grasp, At::During, PAT)] };
            c.met = Met::Wrestle;
            c.offence = Some(Offence::Struck);
        }
        C::Wrestle => {
            c.delegate = const { &[dr(W::Always, P::World, "wrestle", T::Person)] };
            c.plan = const { &[ps(Prim::BodyContact, At::During, PAT)] };
            c.met = Met::Wrestle;
        }
        C::DragOff => {
            c.delegate = const { &[dr(W::Fight, P::Fight, "drag", T::Enemy), dr(W::Always, P::World, "drag_out", T::Person)] };
            c.plan = const { &[ps(Prim::Grasp, At::Before, PAT), ps(Prim::Carry, At::During, PAT)] };
            c.met = Met::Drag;
            c.offence = Some(Offence::Abducted);
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), None, false);
        }
        C::Surrender => {
            c.need_patient = false;
            c.delegate = const { &[dr(W::Fight, P::Fight, "surrender", T::None), dr(W::Always, P::World, "surrender", T::None)] };
            c.plan = const { &[ps(Prim::Gesture, At::During, NONE)] };
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, false);
        }
        C::Flee => {
            c.need_patient = false;
            c.delegate = const { &[dr(W::Fight, P::Fight, "flee", T::None), dr(W::Always, P::World, "run", T::Place)] };
            c.plan = const { &[ps(Prim::MoveSelf, At::During, NONE)] };
            c.met = Met::Run14_5;
            c.sig = sg(SightKind::Motion, Some(Volume::Normal), None, false);
        }
        C::Pursue => {
            c.delegate = const { &[dr(W::Always, P::Link, "pursue", T::Person)] };
            c.plan = const { &[ps(Prim::MoveSelf, At::During, PAT)] };
            c.met = Met::Run14_5;
            c.sig = sg(SightKind::Motion, Some(Volume::Normal), None, true);
        }
        C::Breakthrough => {
            c.need_patient = false;
            c.delegate = const { &[dr(W::Fight, P::Fight, "breach", T::Place)] };
            c.plan = const { &[ps(Prim::MoveSelf, At::During, NONE)] };
            c.met = Met::Run14_5;
            c.sig = sg(SightKind::Motion, Some(Volume::Loud), None, false);
        }
        C::Threaten => {
            c.delegate = const { &[dr(W::Always, P::Link, "intimidate", T::Person)] };
            c.plan = const { &[ps(Prim::Gesture, At::During, PAT)] };
            c.offence = Some(Offence::Insulted);
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Defend => {
            c.need_patient = false;
            c.delegate = const { &[dr(W::Fight, P::Fight, "hold", T::None)] };
            c.plan = const { &[ps(Prim::Posture, At::During, NONE)] };
            c.met = Met::FightLight;
        }
        C::Hide => {
            c.need_patient = false;
            c.delegate = const { &[dr(W::Always, P::World, "hide", T::Place)] };
            c.plan = const { &[ps(Prim::Posture, At::During, NONE)] };
            c.sig = sg(SightKind::Motion, None, None, false);
        }
        C::BreakDoor => {
            c.delegate = const { &[dr(W::Always, P::World, "kick_door", T::Door)] };
            c.plan = const { &[ps(Prim::Strike, At::During, PAT)] };
            c.met = Met::Fight;
            c.offence = Some(Offence::Trespass);
            c.sig = sg(SightKind::Figure, Some(Volume::Shout), None, false);
        }
        C::Beat => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient];
            c.delegate = const { &[dr(W::FightResisting, P::Fight, "strike", T::Enemy)] };
            c.plan = const { &[ps(Prim::MoveSelf, At::Before, PAT), ps(Prim::Strike, At::During, PAT)] };
            c.check = ck(K::Blow, None, D::Average, None, None);
            c.met = Met::Fight;
            c.process = true;
            c.trace = const { &[tr(Tr::Blood, On::Place, Wh::Bleeding), tr(Tr::Scuffle, On::Place, Wh::Always), tr(Tr::Bruises, On::Patient, Wh::Wound)] };
            c.offence = Some(Offence::Struck);
            c.offence_wound = Some(Offence::Wounded);
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), Some(Volume::Shout), true);
        }
        C::Choke => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient, N::Hands, N::JawsOk];
            c.plan = const { &[ps(Prim::Grasp, At::Before, PAT), ps(Prim::ExertForce, At::During, PAT), ps(Prim::KeepDoing, At::During, NONE)] };
            c.check = ck(K::Grip, WR, D::Easy, WR, Some(D::Hard));
            c.met = Met::Wrestle;
            c.process = true;
            c.trace = const { &[tr(Tr::NeckMarks, On::Patient, Wh::Success), tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Wounded);
            c.offer = OfferKind::Held;
            c.sig = sg(SightKind::Figure, Some(Volume::Undertone), None, true);
        }
        C::Bind => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands2];
            c.delegate = const { &[dr(W::CaptiveHeld, P::Link, "bind_prisoner", T::Person)] };
            c.plan = const { &[ps(Prim::Grasp, At::Before, PAT), ps(Prim::Attach, At::During, &[Role::Patient, Role::Instrument, Role::Destination]), ps(Prim::TransferPossession, At::After, &[Role::Instrument, Role::Patient])] };
            c.check = ck(K::Craft, Some(SkillId::CRAFT), D::Easy, WR, Some(D::VeryHard));
            c.work = (WorkUnit::Manual, BIND_WRISTS_N);
            c.met = Met::Cooking;
            c.met_resisted = Some(Met::Wrestle);
            c.process = true;
            c.trace = const { &[tr(Tr::RopeMarks, On::Patient, Wh::Success), tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Confined);
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Whisper), Some(Volume::Shout), false);
        }
        C::Gag | C::Blindfold => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands];
            c.plan = const { &[ps(Prim::Grasp, At::Before, PAT), ps(Prim::Attach, At::During, &[Role::Instrument, Role::Patient])] };
            let d = if cls == C::Gag { D::Easy } else { D::Routine };
            c.check = ck(K::Craft, Some(SkillId::CRAFT), d, WR, Some(D::Hard));
            c.work = (WorkUnit::Manual, if cls == C::Gag { GAG_N } else { BLINDFOLD_N });
            c.met = Met::Cooking;
            c.met_resisted = Some(Met::Wrestle);
            c.offence = Some(Offence::Confined);
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Whisper), None, false);
        }
        C::Disarm => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands];
            c.delegate = const { &[dr(W::CaptiveHeld, P::Link, "disarm_prisoner", T::Person), dr(W::FightResisting, P::Fight, "wrest", T::Item)] };
            c.plan = const { &[ps(Prim::Grasp, At::During, &[Role::Instrument]), ps(Prim::TransferPossession, At::After, &[Role::Instrument])] };
            c.check = ck(K::Grip, WR, D::Routine, WR, Some(D::Hard));
            c.work = (WorkUnit::Manual, TAKE_N);
            c.met = Met::Wrestle;
            c.take = Some(TakeKind::Weapons);
            c.trace = const { &[tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Robbed);
            c.skip_captive = true;
            c.offer = OfferKind::Armed;
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), None, true);
        }
        C::Rob => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands];
            c.delegate = const { &[dr(W::FightResisting, P::Fight, "wrest", T::Item)] };
            c.plan = const { &[ps(Prim::Search, At::Before, PAT), ps(Prim::Grasp, At::During, &[Role::Material]), ps(Prim::TransferPossession, At::After, &[Role::Material])] };
            c.check = ck(K::Grip, WR, D::Routine, WR, Some(D::Hard));
            c.work = (WorkUnit::Manual, ROB_N);
            c.met = Met::Wrestle;
            c.take = Some(TakeKind::Things);
            c.trace = const { &[tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Robbed);
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), Some(Volume::Shout), true);
        }
        C::Capture => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient];
            c.delegate = const { &[dr(W::CaptiveAsked, P::Link, "take_prisoner", T::Person), dr(W::FightResisting, P::Fight, "grab", T::Enemy)] };
            c.plan = const { &[ps(Prim::Grasp, At::During, PAT), ps(Prim::Command, At::After, PAT)] };
            c.check = ck(K::Grip, WR, D::Routine, WR, Some(D::VeryHard));
            c.work = (WorkUnit::Manual, CAPTURE_N);
            c.met = Met::Wrestle;
            c.trace = const { &[tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Abducted);
            c.skip_war = true;
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Guard => {
            c.native = true;
            c.delegate = const { &[dr(W::CaptiveHeld, P::Link, "guard_prisoner", T::Person)] };
            c.plan = const { &[ps(Prim::Perceive, At::During, PAT), ps(Prim::KeepDoing, At::During, NONE)] };
            c.process = true;
            c.offer = OfferKind::Always;
        }
        C::Torture => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands, N::AlivePatient, N::PatientFeels];
            c.plan = const { &[ps(Prim::Strike, At::During, PAT), ps(Prim::KeepDoing, At::During, NONE)] };
            c.check = ck(K::Blow, None, D::Average, None, None);
            c.met = Met::FightLight;
            c.process = true;
            c.trace = const { &[tr(Tr::Blood, On::Place, Wh::Bleeding), tr(Tr::Bruises, On::Patient, Wh::Wound)] };
            c.offence = Some(Offence::Tortured);
            c.offer = OfferKind::HelplessResistFree;
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), Some(Volume::Shout), true);
        }
        C::Execute => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient];
            c.delegate = const { &[dr(W::FightResisting, P::Fight, "strike", T::Enemy), dr(W::Resisting, P::World, "strike", T::Person)] };
            c.plan = const { &[ps(Prim::Grasp, At::Before, &[Role::Instrument]), ps(Prim::Strike, At::During, &[Role::Patient, Role::Instrument])] };
            c.check = ck(K::Blow, None, D::Average, None, None);
            c.met = Met::Fight;
            c.process = true;
            c.trace = const { &[tr(Tr::Blood, On::Place, Wh::Bleeding)] };
            c.offence = Some(Offence::Killed);
            c.skip_sentence = true;
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), Some(Volume::Shout), true);
        }
        C::Stun => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient];
            c.delegate = const { &[dr(W::FightResisting, P::Fight, "strike", T::Enemy), dr(W::Resisting, P::World, "strike", T::Person)] };
            c.plan = const { &[ps(Prim::Strike, At::During, &[Role::Patient, Role::Instrument])] };
            c.check = ck(K::Blow, None, D::Average, None, None);
            c.met = Met::Fight;
            c.trace = const { &[tr(Tr::Blood, On::Place, Wh::Bleeding)] };
            c.offence = Some(Offence::Struck);
            c.offence_wound = Some(Offence::Wounded);
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Poison => {
            c.native = true;
            c.need_patient = false;
            c.needs = &[N::Hands, N::NotWater];
            c.plan = const { &[ps(Prim::Grasp, At::Before, &[Role::Instrument]), ps(Prim::Mix, At::During, &[Role::Instrument, Role::Material]), ps(Prim::Release, At::After, &[Role::Instrument])] };
            c.check = ck(K::Sneak, Some(SkillId::STEALTH), D::Average, None, None);
            c.work = (WorkUnit::Manual, POISON_N);
            c.trace = const { &[tr(Tr::PoisonSmell, On::Material, Wh::Success)] };
            c.offence = Some(Offence::Wounded);
            c.offer = OfferKind::Toxic;
            c.sig = sg(SightKind::Detail, None, None, false);
        }
        C::Ambush => {
            c.native = true;
            c.plan = const { &[ps(Prim::MoveSelf, At::Before, &[Role::Place]), ps(Prim::Posture, At::Before, NONE), ps(Prim::Wait, At::During, PAT), ps(Prim::Perceive, At::During, PAT), ps(Prim::Strike, At::After, &[Role::Patient, Role::Instrument])] };
            c.check = ck(K::Sneak, Some(SkillId::STEALTH), D::Average, None, None);
            c.process = true;
            c.trace = const { &[tr(Tr::Lair, On::Place, Wh::Always)] };
            c.offer = OfferKind::Always;
            c.sig = sg(SightKind::Motion, None, None, false);
        }
        C::LockIn => {
            c.native = true;
            c.needs = &[N::Hands];
            c.plan = const { &[ps(Prim::ExertForce, At::Before, PAT), ps(Prim::Close, At::During, &[Role::Destination]), ps(Prim::Operate, At::After, &[Role::Destination, Role::Instrument])] };
            c.check = ck(K::Push, WR, D::Routine, WR, Some(D::Hard));
            c.work = (WorkUnit::Door, 1.0);
            c.met = Met::Walk;
            c.met_resisted = Some(Met::Wrestle);
            c.trace = const { &[tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Confined);
            c.skip_captive = true;
            c.offer = OfferKind::Door;
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, false);
        }
        C::Shield => {
            c.native = true;
            c.delegate = const { &[dr(W::Fight, P::Fight, "cover", T::AllyUp)] };
            c.plan = const { &[ps(Prim::MoveSelf, At::Before, PAT), ps(Prim::Posture, At::During, NONE)] };
            c.work = (WorkUnit::Step, 2.0);
            c.met = Met::Walk;
            c.process = true;
            c.offer = OfferKind::Always;
        }
        C::BreakBarrier => {
            c.native = true;
            c.needs = &[N::Contact];
            c.plan = const { &[ps(Prim::Strike, At::During, &[Role::Patient, Role::Instrument]), ps(Prim::Break, At::After, PAT)] };
            c.check = ck(K::Force, None, D::Average, None, None);
            c.met = Met::Fight;
            c.process = true;
            c.trace = const { &[tr(Tr::Splinters, On::Place, Wh::Success)] };
            c.offence = Some(Offence::Trespass);
            c.skip_own = true;
            c.offer = OfferKind::Barrier;
            c.sig = sg(SightKind::Figure, Some(Volume::Shout), None, false);
        }
        C::BreakFree => {
            c.native = true;
            c.need_patient = false;
            c.plan = const { &[ps(Prim::ExertForce, At::During, NONE), ps(Prim::Detach, At::After, NONE)] };
            c.check = CheckCfg { kind: K::Grip, skill: WR, difficulty: D::Average, versus: WR, resist_difficulty: None, bonds_skill: Some(SkillId::CRAFT), bonds_difficulty: Some(D::Hard) };
            c.met = Met::Wrestle;
            c.process = true;
            c.offer = OfferKind::Restrained;
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), None, false);
        }
    }
    c
}

/// Load-time validation (s13 3.2): every class has native or delegate; closed sets hold by type.
pub fn validate() -> Result<(), String> {
    for c in VCls::ALL {
        let k = class(*c);
        if !k.native && k.delegate.is_empty() {
            return Err(format!("{}: no executor and no delegate", c.key()));
        }
        for d in k.delegate {
            if d.path == DelegatePath::Fight && fight_move(ActorId::Person(we_core::id::PersonId(0)), d.verb, None, d.target_kind).is_none() {
                return Err(format!("{}: unknown fight move {}", c.key(), d.verb));
            }
        }
        if k.native && k.plan.is_empty() {
            return Err(format!("{}: native class without plan", c.key()));
        }
    }
    Ok(())
}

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

impl Thing {
    pub fn new(id: Ent) -> Thing {
        Thing { id, props: BTreeSet::new(), weapon: None, owner: None, substance: None }
    }
    #[must_use]
    pub fn with(mut self, p: ThingProp) -> Thing {
        self.props.insert(p);
        self
    }
    pub fn has(&self, p: ThingProp) -> bool {
        self.props.contains(&p)
    }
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

fn yes() -> bool {
    true
}

impl VActor {
    pub fn person(id: ActorId) -> VActor {
        VActor {
            id,
            beast: false,
            alive: true,
            conscious: true,
            asleep: false,
            hands_free: Some(2),
            hands: 2,
            jaws: false,
            spent: false,
            in_water: false,
            held: Vec::new(),
            owned: Vec::new(),
            reach_m: None,
            pace: 1.0,
            bound: false,
            bound_firm: true,
            held_by: Vec::new(),
            blind: false,
            keys: BTreeSet::new(),
        }
    }
    fn free(&self) -> u8 {
        self.hands_free.unwrap_or(self.hands)
    }
    /// First held, then owned thing with a property.
    pub fn find(&self, p: ThingProp) -> Option<&Thing> {
        self.held.iter().chain(self.owned.iter()).find(|t| t.has(p))
    }
    /// The wielded weapon class (first held weapon), else fist.
    pub fn wielded(&self) -> WeaponClass {
        self.held.iter().find_map(|t| t.weapon).unwrap_or(WeaponClass::Fist)
    }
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

impl PKind {
    pub fn living(self) -> bool {
        matches!(self, PKind::Person | PKind::Beast)
    }
    pub fn doorish(self) -> bool {
        matches!(self, PKind::Door | PKind::Gate | PKind::Window | PKind::Shutter)
    }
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

impl VPatient {
    pub fn person(id: ActorId, dist_m: f64) -> VPatient {
        VPatient {
            id: Ent::Actor(id),
            kind: PKind::Person,
            present: true,
            dist_m,
            alive: true,
            conscious: true,
            asleep: false,
            bound: false,
            gagged: false,
            blind: false,
            held_by: Vec::new(),
            captive: Captive::None,
            consent: false,
            armed: Vec::new(),
            things: Vec::new(),
            door: None,
            beyond: false,
            strength_n: None,
            owner: None,
            in_fight: true,
            armour: false,
        }
    }
    pub fn actor(&self) -> Option<ActorId> {
        self.id.actor()
    }
}

/// Trace environment of a place.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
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

impl Timing {
    /// The seconds of the body of `who`.
    pub fn of(port: &dyn BodyTiming, who: ActorId) -> Timing {
        let s = |act| port.action_seconds(who, act);
        Timing { manual_s: s(TimedAct::Take), close_door_s: s(TimedAct::DoorClose), key_in_lock_s: s(TimedAct::KeyInLock), round_s: s(TimedAct::Round), step_s: s(TimedAct::Step { n: 1 }) }
    }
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

impl VFacts {
    pub fn new(actor: VActor) -> VFacts {
        VFacts { actor, patient: None, instrument: None, material: None, place: VPlace::default(), fight: false, step_s: None, witnesses: Vec::new(), at_war_with_victim: false, self_defence: false, sentence: false, timing: Timing::default() }
    }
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

impl VFrame {
    pub fn new(cls: VCls, actor: ActorId, patient: Option<Ent>) -> VFrame {
        VFrame { cls, actor, patient, instrument: None, material: None, recipient: None, destination: None, manner: None }
    }
}

// ---------------------------------------------------------------------------------------------
// Predicates (s13 3.3.1, 3.3.2)
// ---------------------------------------------------------------------------------------------

/// helpless(p): dead, out, asleep, bound, captive, consenting or held.
pub fn helpless(p: &VPatient) -> bool {
    !p.alive || !p.conscious || p.asleep || p.bound || p.captive != Captive::None || p.consent || !p.held_by.is_empty()
}

/// resisting(p): present, alive kind and not helpless.
pub fn resisting(p: Option<&VPatient>) -> bool {
    p.is_some_and(|p| p.present && p.kind.living() && !helpless(p))
}

fn cond_holds(c: DelegateCond, f: &VFacts) -> bool {
    let p = f.patient.as_ref();
    let fight = f.fight && p.is_none_or(|p| p.in_fight);
    match c {
        DelegateCond::Always => true,
        DelegateCond::Fight => fight,
        DelegateCond::Resisting => resisting(p),
        DelegateCond::FightResisting => fight && resisting(p),
        DelegateCond::CaptiveAsked => p.is_some_and(|p| p.captive == Captive::Asked),
        DelegateCond::CaptiveHeld => p.is_some_and(|p| p.captive == Captive::Held),
        DelegateCond::ArmedResisting => p.is_some_and(|p| !p.armed.is_empty()) && resisting(p),
    }
}

/// The first delegate rule whose condition holds.
pub fn delegate_of(c: &VClass, f: &VFacts) -> Option<DelegateRule> {
    c.delegate.iter().copied().find(|d| cond_holds(d.when, f))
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

impl ReasonKey for VReason {
    fn key(&self) -> &'static str {
        VReason::key(*self)
    }
    fn coarse(&self) -> RefuseReason {
        use VReason as R;
        match self {
            R::NoPatient => RefuseReason::ThingNone,
            R::ActorOut => RefuseReason::BodyDown,
            R::ActorSpent => RefuseReason::BodyTired,
            R::InWater => RefuseReason::PlaceMedium,
            R::NoHands => RefuseReason::BodyNoHands,
            R::NoHandsKind => RefuseReason::SpeciesCannot,
            R::Unreachable => RefuseReason::ThingNoReach,
            R::PatientDead | R::PatientNumb | R::PatientOut | R::Unarmed | R::EmptyHanded | R::NotRestrained | R::NoBarrier | R::BarrierOpen => RefuseReason::ThingUnfit,
            R::NoCord | R::NoCloth | R::NoPoison | R::NoLock | R::NoKey => RefuseReason::ThingNoTool,
            R::NoVehicle => RefuseReason::ThingNoMaterial,
            R::NoDoor => RefuseReason::ThingNone,
            R::NotInFight => RefuseReason::Unclear,
        }
    }
}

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

impl VVerdict {
    fn refuse(r: VReason) -> VVerdict {
        VVerdict { ok: false, refusal: Some(Refusal::new(r, false)), delegate: None, quals: Vec::new() }
    }
}

fn compile_delegate(f: &VFrame, d: DelegateRule) -> Delegate {
    let target = f.patient.clone().or_else(|| f.recipient.clone());
    let (to, fight) = match d.path {
        DelegatePath::Fight => (Subsystem::Fight, fight_move(f.actor, d.verb, target.clone(), d.target_kind)),
        DelegatePath::World => (Subsystem::World, None),
        DelegatePath::Link => (Subsystem::Link, None),
    };
    let mut del = Delegate::new(to, d.verb, target, d.target_kind);
    del.fight = fight;
    del
}

/// Judge a frame. First refusal wins; society only qualifies.
pub fn judge(f: &VFrame, x: &VFacts) -> VVerdict {
    let c = class(f.cls);
    if c.need_patient && f.patient.is_none() {
        return VVerdict::refuse(VReason::NoPatient);
    }
    let a = &x.actor;
    if !a.alive || !a.conscious || a.asleep {
        return VVerdict::refuse(VReason::ActorOut);
    }
    if let Some(d) = delegate_of(&c, x) {
        // s13 3.3.4 step 3: a delegated act is ok with no further checks; the delegate's handler judges and
        // qualifies it, so no quals here (only the native path, step 9, attaches them).
        return VVerdict { ok: true, refusal: None, delegate: Some(compile_delegate(f, d)), quals: Vec::new() };
    }
    if !c.native {
        // Fix of PY bug 5: a fight-only delegate outside a fight is refused instead of handed to the fight engine.
        let last = c.delegate.last().copied();
        return match last {
            Some(d) if d.when == DelegateCond::Fight && d.path == DelegatePath::Fight && !x.fight => VVerdict::refuse(VReason::NotInFight),
            Some(d) => VVerdict { ok: true, refusal: None, delegate: Some(compile_delegate(f, d)), quals: Vec::new() },
            None => VVerdict::refuse(VReason::NotInFight),
        };
    }
    if a.spent && !matches!(c.met, Met::Rest | Met::Walk) {
        return VVerdict::refuse(VReason::ActorSpent);
    }
    if c.needs.contains(&VNeed::NotWater) && a.in_water {
        return VVerdict::refuse(VReason::InWater);
    }
    let no_hands = if a.beast { VReason::NoHandsKind } else { VReason::NoHands };
    if c.needs.contains(&VNeed::Hands2) && a.free() < 2 {
        return VVerdict::refuse(no_hands);
    }
    if c.needs.contains(&VNeed::Hands) && a.free() < 1 && !(c.needs.contains(&VNeed::JawsOk) && a.jaws) {
        return VVerdict::refuse(no_hands);
    }
    if f.patient.is_some() {
        if let Some(p) = &x.patient {
            if !p.present {
                return VVerdict::refuse(VReason::Unreachable);
            }
            if c.needs.contains(&VNeed::AlivePatient) && !p.alive {
                return VVerdict::refuse(VReason::PatientDead);
            }
            if c.needs.contains(&VNeed::PatientFeels) && !p.conscious {
                return VVerdict::refuse(VReason::PatientNumb);
            }
            if c.needs.contains(&VNeed::ConsciousPatient) && !p.conscious {
                return VVerdict::refuse(VReason::PatientOut);
            }
        } else {
            return VVerdict::refuse(VReason::Unreachable);
        }
    }
    let inst_has = |p: ThingProp| x.instrument.as_ref().is_some_and(|t| t.has(p)) || a.find(p).is_some();
    match f.cls {
        VCls::Bind if !inst_has(ThingProp::Cordage) => return VVerdict::refuse(VReason::NoCord),
        VCls::Blindfold if !inst_has(ThingProp::Cloth) => return VVerdict::refuse(VReason::NoCloth),
        VCls::Poison => {
            if !inst_has(ThingProp::Toxic) {
                return VVerdict::refuse(VReason::NoPoison);
            }
            if f.material.is_none() && x.material.is_none() {
                return VVerdict::refuse(VReason::NoVehicle);
            }
        }
        VCls::Disarm if x.patient.as_ref().is_none_or(|p| p.armed.is_empty()) => return VVerdict::refuse(VReason::Unarmed),
        VCls::Rob if x.patient.as_ref().is_none_or(|p| p.armed.is_empty() && p.things.is_empty()) => return VVerdict::refuse(VReason::EmptyHanded),
        VCls::BreakFree => {
            if !(a.bound || !a.held_by.is_empty()) {
                if !a.blind {
                    return VVerdict::refuse(VReason::NotRestrained);
                }
                if a.free() < 1 {
                    return VVerdict::refuse(VReason::NoHands);
                }
            }
        }
        VCls::BreakBarrier => {
            let Some(p) = &x.patient else { return VVerdict::refuse(VReason::NoBarrier) };
            if !(p.kind.doorish() || p.kind == PKind::Barrier) {
                return VVerdict::refuse(VReason::NoBarrier);
            }
            if p.door.as_ref().is_some_and(|d| d.state == DoorState::Open) {
                return VVerdict::refuse(VReason::BarrierOpen);
            }
        }
        VCls::LockIn => {
            let Some(d) = &x.place.door else { return VVerdict::refuse(VReason::NoDoor) };
            let lever = inst_has(ThingProp::Lever);
            if !d.lockable && !lever {
                return VVerdict::refuse(VReason::NoLock);
            }
            if d.key_ok == Some(false) && !lever {
                return VVerdict::refuse(VReason::NoKey);
            }
        }
        _ => {}
    }
    VVerdict { ok: true, refusal: None, delegate: None, quals: law_event(f, x, false, false).into_iter().collect() }
}

/// The law event of an act (s13 3.3.5).
pub fn law_event(f: &VFrame, x: &VFacts, wounded: bool, dead: bool) -> Option<LawEvent> {
    let c = class(f.cls);
    let mut kind = c.offence;
    if wounded && c.offence_wound.is_some() {
        kind = c.offence_wound;
    }
    if dead && f.patient.is_some() {
        kind = Some(Offence::Killed);
    }
    let kind = kind?;
    let p = x.patient.as_ref();
    if c.skip_captive && p.is_some_and(|p| p.captive == Captive::Held) {
        return None;
    }
    if c.skip_war && x.at_war_with_victim {
        return None;
    }
    if c.skip_sentence && x.sentence {
        return None;
    }
    if c.skip_own && p.is_none_or(|p| p.owner.is_none() || p.owner == Some(f.actor)) {
        return None;
    }
    let victim = if f.cls == VCls::Poison {
        x.material.as_ref().and_then(|m| m.owner).map(Ent::Actor).or_else(|| p.map(|p| p.id.clone()))
    } else {
        match p {
            Some(p) if p.kind.doorish() || matches!(p.kind, PKind::Barrier | PKind::Item) => p.owner.map(Ent::Actor),
            Some(p) => Some(p.id.clone()),
            None => f.patient.clone(),
        }
    };
    Some(LawEvent { kind, actor: f.actor, victim, at_war: x.at_war_with_victim, self_defence: x.self_defence, order: x.sentence })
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

/// Decompose a frame: a delegate step, or the native plan sorted by phase (approach skipped in reach).
pub fn decompose(f: &VFrame, x: &VFacts) -> VPlan {
    let c = class(f.cls);
    if let Some(d) = delegate_of(&c, x) {
        return VPlan::Delegate(compile_delegate(f, d));
    }
    if !c.native {
        if let Some(d) = c.delegate.last() {
            return VPlan::Delegate(compile_delegate(f, *d));
        }
    }
    let reach = x.actor.reach_m.unwrap_or(CONTACT_M);
    let close = x.patient.as_ref().is_some_and(|p| p.dist_m <= reach);
    let mut steps: Vec<VStep> = c.plan.iter().filter(|s| !(s.prim == Prim::MoveSelf && s.at == At::Before && close && s.roles == PAT)).map(|s| VStep { prim: s.prim, at: s.at, roles: s.roles.to_vec() }).collect();
    steps.sort_by_key(|s| s.at);
    VPlan::Plan(steps)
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

/// Check spec of a frame.
pub fn check_spec(f: &VFrame, x: &VFacts) -> VCheck {
    let c = class(f.cls);
    let res = resisting(x.patient.as_ref());
    let mut spec = c.check.skill.map(|s| {
        let d = if res { c.check.resist_difficulty.unwrap_or(c.check.difficulty) } else { c.check.difficulty };
        let mut cs = CheckSpec::plain(s, d);
        if res {
            cs.versus = c.check.versus;
            cs.opponent = x.patient.as_ref().and_then(VPatient::actor);
        }
        cs
    });
    if c.check.kind == CheckKind::Sneak {
        if let Some(cs) = spec.as_mut() {
            cs.difficulty = if x.witnesses.iter().any(|w| w.sees) {
                Difficulty::VeryHard
            } else if x.place.lux.is_some_and(|l| l < DARK_LUX) {
                Difficulty::Easy
            } else if x.place.cover {
                Difficulty::Average
            } else {
                Difficulty::Hard
            };
        }
    }
    if f.cls == VCls::BreakFree && x.actor.bound {
        spec = c.check.bonds_skill.map(|s| CheckSpec::plain(s, if x.actor.bound_firm { c.check.bonds_difficulty.unwrap_or(Difficulty::Hard) } else { Difficulty::Average }));
    }
    VCheck { kind: c.check.kind, spec }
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

/// Seconds = n x unit_s x mult; rounds, which last the same for every body, are divided by
/// max(0.05, pace). The other units are timed for the actor's body, so its slowness is in them already
/// (DECISIONS 64). A missing unit time is a contract gap.
pub fn cost(f: &VFrame, x: &VFacts) -> Result<VCost, Gap> {
    let c = class(f.cls);
    let (unit, mut n) = c.work;
    if f.cls == VCls::Bind && f.manner == Some(VManner::Legs) {
        n = BIND_LEGS_N;
    }
    let t = &x.timing;
    let need = |s: Option<f64>, act: TimedAct| s.ok_or_else(|| Gap::new("timing", &[timing_key(act)]));
    let unit_s = match unit {
        WorkUnit::Manual => need(t.manual_s, TimedAct::Take)?,
        WorkUnit::Door => need(t.close_door_s, TimedAct::DoorClose)? + need(t.key_in_lock_s, TimedAct::KeyInLock)?,
        WorkUnit::Round => need(t.round_s, TimedAct::Round)?,
        WorkUnit::Step => need(t.step_s, TimedAct::Step { n: 1 })?,
    };
    let res = resisting(x.patient.as_ref());
    let mult = if res && unit == WorkUnit::Manual { RESIST_MULT } else { 1.0 };
    let pace = if unit == WorkUnit::Round && x.actor.pace.is_finite() { x.actor.pace.max(MIN_PACE) } else { 1.0 };
    let seconds = r2(n * unit_s * mult / pace);
    let present = x.patient.as_ref().is_some_and(|p| p.present);
    let met = if res && present { c.met_resisted.unwrap_or(c.met) } else { c.met };
    let process = c.process || x.step_s.is_some_and(|s| seconds > s);
    Ok(VCost { seconds, met, process, resisting: res })
}

// ---------------------------------------------------------------------------------------------
// Signature (s13 3.3.8)
// ---------------------------------------------------------------------------------------------

/// The signature of an act for perception.
pub fn signature(f: &VFrame, x: &VFacts) -> Signature {
    let c = class(f.cls);
    let mut s = Signature { sight: Some(c.sig.sight), sound: c.sig.sound.map(|_| "struggle".to_string()), volume: c.sig.sound, victim_volume: c.sig.victim, loud: 0, stealth: false, low: false, threat: c.sig.threat };
    if x.patient.as_ref().is_some_and(|p| p.gagged || !p.conscious || !p.alive) {
        s.victim_volume = None;
    }
    if f.manner == Some(VManner::Quiet) && matches!(s.volume, Some(Volume::Normal | Volume::Loud)) {
        s.volume = Some(Volume::Undertone);
        s.low = true;
    }
    s.loud = match s.volume {
        None | Some(Volume::Whisper) => 0,
        Some(Volume::Undertone) | Some(Volume::Normal) => 1,
        Some(Volume::Loud) => 2,
        Some(Volume::Shout) => 3,
    };
    s
}

// ---------------------------------------------------------------------------------------------
// Offer (s13 3.3.9, with the fix of PY bug 6)
// ---------------------------------------------------------------------------------------------

/// Menu filter: may the actor be offered this class against this patient?
pub fn offer_ok(cls: VCls, x: &VFacts, p: Option<&VPatient>) -> bool {
    let a = &x.actor;
    let c = class(cls);
    let help = p.is_some_and(helpless);
    let alive = p.is_some_and(|p| p.alive);
    match c.offer {
        OfferKind::Never => false,
        OfferKind::Always => true,
        OfferKind::Helpless => help && alive,
        OfferKind::HelplessResistFree => help && alive && p.is_some_and(|p| p.conscious),
        OfferKind::Held => p.is_some_and(|p| p.held_by.contains(&a.id)) || help,
        OfferKind::Armed => p.is_some_and(|p| !p.armed.is_empty()) && help,
        OfferKind::Restrained => a.bound || !a.held_by.is_empty() || a.blind,
        // [NEW] PY bug 6: filtered by the actual context, not unconditionally true.
        OfferKind::Door => x.place.door.as_ref().is_some_and(|d| d.state != DoorState::Locked),
        OfferKind::Barrier => p.is_some_and(|p| (p.kind.doorish() || p.kind == PKind::Barrier) && p.door.as_ref().is_none_or(|d| d.state != DoorState::Open)),
        OfferKind::Toxic => a.find(ThingProp::Toxic).is_some(),
    }
}

/// The violence menu over the patients the actor perceives: every class that passes the filter and the judge.
pub fn offer(x: &VFacts, patients: &[VPatient]) -> Vec<OfferRow> {
    let mut rows = Vec::new();
    for cls in VCls::ALL {
        let c = class(*cls);
        if !c.native {
            continue;
        }
        let targets: Vec<Option<&VPatient>> = if c.need_patient { patients.iter().map(Some).collect() } else { vec![None] };
        for p in targets {
            if !offer_ok(*cls, x, p) {
                continue;
            }
            let mut fx = x.clone();
            fx.patient = p.cloned();
            let f = VFrame::new(*cls, x.actor.id, p.map(|p| p.id.clone()));
            let v = judge(&f, &fx);
            if v.ok && v.delegate.is_none() {
                let score = match c.offer {
                    OfferKind::Restrained => 5,
                    OfferKind::Held | OfferKind::Armed => 3,
                    OfferKind::Always => 1,
                    _ => 2,
                };
                rows.push(OfferRow { cls: format!("{FAMILY}.{}", cls.key()), target: p.map(|p| p.id.clone()), score });
            }
        }
    }
    sort_offers(&mut rows);
    rows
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
    fn strike_wound(&self, actor: ActorId, patient: &VPatient, aim: Option<BodyPart>, weapon: WeaponClass, advantage: i32, key: &we_checks::dice::RollKey) -> Option<Blow>;
}

/// [NEW] A simple deterministic blow model for stand-alone use and tests: severity from a d6 plus
/// advantage plus weapon (club/fist 0, knife/spear +1, sword +2); severity >= 5 on head/neck/chest kills,
/// >= 4 knocks out; edged weapons bleed 5 ml/min per severity step; fist on armour hurts the knuckles.
#[derive(Copy, Clone, Debug, Default)]
pub struct SimpleBlows<'a> {
    pub dice: Option<&'a dyn Physics>,
}

impl std::fmt::Debug for dyn Physics + '_ {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Physics")
    }
}

impl BlowPort for SimpleBlows<'_> {
    fn strike_wound(&self, _actor: ActorId, p: &VPatient, aim: Option<BodyPart>, weapon: WeaponClass, advantage: i32, key: &we_checks::dice::RollKey) -> Option<Blow> {
        let d6 = self.dice.map_or(3, |d| d.die(&key.sub("blow"), 6)) as i32;
        let bonus = match weapon {
            WeaponClass::Club | WeaponClass::Fist => 0,
            WeaponClass::Knife | WeaponClass::Spear => 1,
            WeaponClass::Sword => 2,
        };
        let armour = if p.armour { 2 } else { 0 };
        let sev = (d6 / 2 + advantage + bonus - armour).clamp(0, 5);
        let part = aim.unwrap_or(BodyPart::Chest);
        let kind = weapon.wound_kind();
        let wound = (sev > 0).then(|| WoundFx { part: Some(part), kind, severity: sev as u8, bleed_ml_min: if kind == WoundKind::Blunt { 0.0 } else { 5.0 * f64::from(sev) }, cause: "blow".into() });
        let vital_part = matches!(part, BodyPart::Head | BodyPart::Neck | BodyPart::Chest);
        let vital = if sev >= 5 && vital_part {
            VitalStatus::Dead
        } else if sev >= 4 || (sev >= 3 && part == BodyPart::Head) {
            VitalStatus::Unconscious
        } else if sev > 0 {
            VitalStatus::Wounded
        } else {
            VitalStatus::Ok
        };
        let striker_wound = (p.armour && weapon == WeaponClass::Fist).then(|| WoundFx { part: Some(BodyPart::RightArm), kind: WoundKind::Blunt, severity: 1, bleed_ml_min: 0.0, cause: "knuckles".into() });
        Some(Blow { wound, striker_wound, vital })
    }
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

fn contest_then(f: &VFrame, k: &VKit, spec: Option<&CheckSpec>, raw: &mut VRaw) -> Result<bool, Gap> {
    let Some(spec) = spec else {
        raw.ok = Some(true);
        return Ok(true);
    };
    if let (Some(_), Some(opp)) = (spec.versus, spec.opponent) {
        let (won, own) = k.phys.force_vs_force(f.actor, opp, &k.roll.key("versus")).ok_or_else(|| Gap::new("sheet", &["force"]))?;
        raw.versus_won = Some(won);
        if !won {
            // s13 3.3.10: the actor's own wrestling degree, or -1 when physics decided without dice.
            raw.degree = Some(own.map_or(-1, Degree::value));
            raw.ok = Some(false);
            return Ok(false);
        }
    }
    let plain = CheckSpec { versus: None, opponent: None, ..spec.clone() };
    let d = k.phys.check(f.actor, &plain, &k.roll.key("check")).ok_or_else(|| Gap::new("sheet", &["skill"]))?;
    raw.degree = Some(d.value());
    raw.ok = Some(d.is_success());
    Ok(d.is_success())
}

fn blow(f: &VFrame, x: &VFacts, k: &VKit, aim: Option<BodyPart>, raw: &mut VRaw) -> Result<(), Gap> {
    let p = x.patient.as_ref().ok_or_else(|| Gap::new("patient", &["patient"]))?;
    let weapon = x.instrument.as_ref().and_then(|t| t.weapon).unwrap_or_else(|| x.actor.wielded());
    let adv = if helpless(p) { HELPLESS_ADVANTAGE } else { 0 };
    let b = k.body.strike_wound(f.actor, p, aim, weapon, adv, &k.roll.key("blow")).ok_or_else(|| Gap::new("body", &["strike_wound"]))?;
    if let Some(w) = b.wound {
        raw.bleeding |= w.bleed_ml_min > 0.0;
        raw.wounds.push(w);
    }
    if let Some(w) = b.striker_wound {
        raw.self_wounds.push(w);
    }
    match b.vital {
        VitalStatus::Dead => raw.dead = true,
        VitalStatus::Unconscious => raw.out = true,
        _ => {}
    }
    raw.ok = Some(true);
    Ok(())
}

/// Execute a native class (pure function of facts and the keyed dice).
pub fn execute(f: &VFrame, x: &VFacts, k: &VKit) -> Result<VRaw, Gap> {
    let cost = cost(f, x)?;
    let chk = check_spec(f, x);
    let spec = chk.spec.as_ref();
    let mut raw = VRaw { seconds: cost.seconds, resisting: cost.resisting, ..VRaw::default() };
    let a = &x.actor;
    match f.cls {
        VCls::Beat => blow(f, x, k, None, &mut raw)?,
        VCls::Torture => {
            let i = k.phys.die(&k.roll.key("aim"), 4) as usize;
            blow(f, x, k, Some(TORTURE_AIMS[(i.max(1) - 1).min(3)]), &mut raw)?;
        }
        VCls::Stun => blow(f, x, k, Some(BodyPart::Head), &mut raw)?,
        VCls::Execute => {
            let ligature = matches!(f.manner, Some(VManner::Hang | VManner::Rope));
            if ligature {
                choke(f, x, k, spec, true, &mut raw)?;
            } else {
                let weapon = x.instrument.as_ref().and_then(|t| t.weapon).unwrap_or_else(|| a.wielded());
                blow(f, x, k, Some(weapon.execute_aim()), &mut raw)?;
            }
        }
        VCls::Choke => {
            let lig = f.manner == Some(VManner::Rope) || x.instrument.as_ref().is_some_and(|t| t.has(ThingProp::Cordage));
            choke(f, x, k, spec, lig, &mut raw)?;
        }
        VCls::Bind | VCls::Gag | VCls::Blindfold => {
            let prop = match f.cls {
                VCls::Bind => ThingProp::Cordage,
                VCls::Blindfold => ThingProp::Cloth,
                _ => {
                    if a.find(ThingProp::Cloth).is_some() || x.instrument.as_ref().is_some_and(|t| t.has(ThingProp::Cloth)) {
                        ThingProp::Cloth
                    } else {
                        ThingProp::Cordage
                    }
                }
            };
            raw.with = x.instrument.as_ref().filter(|t| t.has(prop)).or_else(|| a.find(prop)).map(|t| t.id.clone());
            contest_then(f, k, spec, &mut raw)?;
        }
        VCls::Disarm | VCls::Rob => {
            let p = x.patient.as_ref().ok_or_else(|| Gap::new("patient", &["patient"]))?;
            let pool: Vec<Ent> = if f.cls == VCls::Disarm {
                p.armed.iter().map(|t| t.id.clone()).collect()
            } else if let Some(m) = &f.material {
                vec![m.clone()]
            } else {
                p.armed.iter().chain(p.things.iter()).map(|t| t.id.clone()).collect()
            };
            let mut hands = usize::from(a.free());
            if cost.resisting {
                if !contest_then(f, k, spec, &mut raw)? {
                    return Ok(raw);
                }
                hands = hands.min(1);
            } else {
                raw.ok = Some(true);
            }
            raw.took = if f.cls == VCls::Disarm { pool.into_iter().take(hands.max(1)).collect() } else { pool };
        }
        VCls::Capture => {
            if cost.resisting {
                contest_then(f, k, spec, &mut raw)?;
            } else {
                raw.ok = Some(true);
            }
        }
        VCls::Guard | VCls::Shield => raw.ok = Some(true),
        VCls::Poison | VCls::Ambush => {
            raw.with = x.instrument.as_ref().filter(|t| t.has(ThingProp::Toxic)).or_else(|| a.find(ThingProp::Toxic)).map(|t| t.id.clone());
            let mut seers: Vec<&Witness> = x.witnesses.iter().filter(|w| w.sees).collect();
            seers.sort_by_key(|w| w.id);
            if seers.is_empty() {
                contest_then(f, k, spec, &mut raw)?;
            } else {
                let hide = spec.ok_or_else(|| Gap::new("check", &["spec"]))?;
                let mut first: Option<Degree> = None;
                for w in seers {
                    let (d, det) = k.phys.stealth_vs_attention(f.actor, w.id, w.guarding, hide, &k.roll.key(&format!("hide.{}", actor_key(w.id)))).ok_or_else(|| Gap::new("sheet", &["stealth"]))?;
                    first.get_or_insert(d);
                    if det {
                        raw.detected_by.push(w.id);
                    }
                }
                let d = first.unwrap_or(Degree::Success);
                raw.degree = Some(d.value());
                raw.ok = Some(d.is_success());
            }
        }
        VCls::LockIn => {
            let door = x.place.door.as_ref().ok_or_else(|| Gap::new("door", &["door"]))?;
            let p = x.patient.as_ref();
            if p.is_some_and(|p| !p.beyond) && cost.resisting && !contest_then(f, k, spec, &mut raw)? {
                raw.held = true;
                return Ok(raw);
            }
            let mut state = door.state;
            if state == DoorState::Open {
                state = DoorState::Closed;
            }
            if door.lockable && (door.key_ok.unwrap_or(false) || door.id_key(a)) {
                state = DoorState::Locked;
            }
            let lever = x.instrument.as_ref().is_some_and(|t| t.has(ThingProp::Lever)) || a.find(ThingProp::Lever).is_some();
            if state != DoorState::Locked && lever {
                state = DoorState::Locked; // propped from outside
            }
            raw.door_to = Some(state);
            raw.ok = Some(state == DoorState::Locked);
            raw.held = state != DoorState::Locked;
        }
        VCls::BreakBarrier => {
            let p = x.patient.as_ref().ok_or_else(|| Gap::new("patient", &["patient"]))?;
            let eff = k.phys.effective_force_n(f.actor).ok_or_else(|| Gap::new("sheet", &["effective_force_n"]))?;
            let tool = x.instrument.as_ref().map_or(1.0, |t| t.props.iter().map(|p| tool_mult(*p)).fold(1.0, f64::max));
            let roll = f64::from(k.phys.die(&k.roll.key("force"), 1000));
            let fn_ = break_force(eff, tool, roll);
            raw.force_n = Some(fn_);
            if let Some(sd) = p.door.as_ref().and_then(|d| d.space.as_ref()) {
                // s13 3.3.10: doors/gates/windows go through space.doors.door_act(door, "break", force).
                let (opened, to) = space_break(sd, fn_)?;
                raw.ok = Some(opened);
                raw.degree = Some(if opened { 2 } else { -1 });
                raw.door_to = to;
                return Ok(raw);
            }
            let strength = p.door.as_ref().and_then(|d| d.strength_n).or(p.strength_n);
            let Some(s) = strength else {
                let missing: Vec<String> = p.door.as_ref().map(|d| d.strength_missing.clone()).filter(|m| !m.is_empty()).unwrap_or_else(|| vec!["strength_n".to_string()]);
                return Err(Gap { what: "strength_unset".into(), missing });
            };
            let opened = fn_ >= s;
            raw.ok = Some(opened);
            // A broken barrier is a full success ("ok"), a held one a failure.
            raw.degree = Some(if opened { 2 } else { -1 });
            if opened && p.door.is_some() {
                raw.door_to = Some(DoorState::Open);
            }
        }
        VCls::BreakFree => {
            if a.bound {
                contest_then(f, k, spec, &mut raw)?;
            } else if let Some(h) = a.held_by.first() {
                // s13 3.3.10: here the degree is 2 or -1 by the winner alone, not the rolled one.
                let (won, _) = k.phys.force_vs_force(f.actor, *h, &k.roll.key("versus")).ok_or_else(|| Gap::new("sheet", &["force"]))?;
                raw.versus_won = Some(won);
                raw.degree = Some(if won { 2 } else { -1 });
                raw.ok = Some(won);
            } else {
                raw.ok = Some(true);
            }
        }
        _ => raw.ok = Some(true),
    }
    Ok(raw)
}

/// Break a door through the space crate's door state machine (`we_space::doors::door_break`; the world
/// applies the resulting state change through the Door effect). Returns (opened, new state if changed).
fn space_break(d: &we_contracts::space::Door, force_n: f64) -> Result<(bool, Option<DoorState>), Gap> {
    use we_space::doors::{door_break, DoorFail};
    let o = door_break(d, force_n);
    match o.reason {
        Some(DoorFail::StrengthUnset) => {
            let missing: Vec<String> = o.gaps.iter().map(|gp| gp.code.as_str().to_string()).collect();
            Err(Gap { what: "strength_unset".into(), missing: if missing.is_empty() { vec!["strength_n".into()] } else { missing } })
        }
        Some(DoorFail::NoForce) => Err(Gap::new("sheet", &["effective_force_n"])),
        _ => Ok((o.ok, (o.ok && o.state != o.from).then_some(o.state))),
    }
}

impl VDoor {
    fn id_key(&self, a: &VActor) -> bool {
        matches!(self.id, Ent::Door(d) if a.keys.contains(&d))
    }
}

/// Break force: F = eff x kick_mult x tool x (1 + sqrt(3)·sd/mean·(2u - 1)), u = (roll - 0.5)/1000.
/// sqrt(3)·284.8/2008.6 = 0.2456, the half-width of a uniform with the measured relative SD.
pub fn break_force(eff_n: f64, tool: f64, roll_1_1000: f64) -> f64 {
    let u = (roll_1_1000 - 0.5) / 1000.0;
    eff_n * KICK_MULT * tool.max(1.0) * (1.0 + we_core::math::sqrt(3.0) * BREAK_SD_N / BREAK_MEAN_N * (2.0 * u - 1.0))
}

fn choke(f: &VFrame, x: &VFacts, k: &VKit, spec: Option<&CheckSpec>, ligature: bool, raw: &mut VRaw) -> Result<(), Gap> {
    let p = x.patient.as_ref().ok_or_else(|| Gap::new("patient", &["patient"]))?;
    if !p.conscious && p.alive {
        raw.degree = Some(3);
        raw.vent = Some(0.0);
        raw.out = true;
        raw.ok = Some(true);
        return Ok(());
    }
    contest_then(f, k, spec, raw)?;
    let mut vent = vent_by_degree(raw.degree.unwrap_or(1));
    if ligature && vent < 1.0 {
        vent = vent.min(VENT_LIGATURE);
    } else if !x.actor.beast && x.actor.free() < 2 {
        vent = (vent + VENT_ONE_HAND_ADD).min(1.0);
    }
    if raw.versus_won == Some(false) {
        vent = 1.0;
    }
    raw.vent = Some(vent);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Outcome (s13 3.3.11)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Result of a violence act.
    VResult { Ok => "ok", Partial => "partial", Fail => "fail", Fumble => "fumble", Resisted => "resisted", Held => "held",
        Out => "out", Dead => "dead", Seen => "seen" });

/// result_of: dead > out > resisted > held > degree.
pub fn result_of(r: &VRaw) -> VResult {
    if r.dead {
        return VResult::Dead;
    }
    if r.out {
        return VResult::Out;
    }
    if r.versus_won == Some(false) {
        return VResult::Resisted;
    }
    if r.held {
        return VResult::Held;
    }
    let base = match r.degree {
        None => {
            if r.ok.unwrap_or(true) {
                VResult::Ok
            } else {
                VResult::Fail
            }
        }
        Some(d) if d >= 2 => VResult::Ok,
        Some(1) => VResult::Partial,
        Some(d) if d <= -3 => VResult::Fumble,
        Some(_) => VResult::Fail,
    };
    if matches!(base, VResult::Ok | VResult::Partial) && !r.detected_by.is_empty() {
        VResult::Seen
    } else {
        base
    }
}

/// Fade minutes of a trace kind in an environment.
pub fn fade_min(kind: VTrace, env: Option<VEnv>) -> f64 {
    let row: Option<[f64; 5]> = match kind {
        VTrace::Blood => Some([20160.0, 4320.0, 60.0, 1440.0, 1.0]),
        VTrace::Scuffle => Some([240.0, 720.0, 120.0, 2880.0, 1.0]),
        VTrace::Splinters => Some([43200.0, 20160.0, 10080.0, 2880.0, 60.0]),
        VTrace::PoisonSmell => Some([120.0, 60.0, 20.0, 60.0, 1.0]),
        VTrace::Lair => Some([120.0, 1440.0, 360.0, 2880.0, 1.0]),
        _ => None,
    };
    let body = match kind {
        VTrace::NeckMarks => Some(4320.0),
        VTrace::RopeMarks => Some(1440.0),
        VTrace::Bruises => Some(10080.0),
        _ => None,
    };
    let idx = |e: VEnv| match e {
        VEnv::Indoor => 0,
        VEnv::Dry => 1,
        VEnv::Rain => 2,
        VEnv::Snow => 3,
        VEnv::Water => 4,
    };
    match (row, env) {
        (Some(r), Some(e)) => r[idx(e)],
        (Some(r), None) => body.unwrap_or(r[1]),
        (None, _) => body.unwrap_or(60.0),
    }
}

/// Outcome of a raw result: effects, traces, law, signature, process.
pub fn outcome(f: &VFrame, x: &VFacts, raw: &VRaw) -> Outcome {
    let c = class(f.cls);
    let res = result_of(raw);
    let good = matches!(res, VResult::Ok | VResult::Partial | VResult::Seen | VResult::Out | VResult::Dead);
    let mut eff = Vec::new();
    let pid = x.patient.as_ref().map(|p| p.id.clone()).or_else(|| f.patient.clone());
    if let Some(p) = &pid {
        for w in &raw.wounds {
            eff.push(SocEffect::Wound { who: p.clone(), wound: w.clone() });
        }
    }
    for w in &raw.self_wounds {
        eff.push(SocEffect::Wound { who: Ent::Actor(f.actor), wound: w.clone() });
    }
    let st = |who: Ent, key: &str, vs: Vals| SocEffect::State { who, key: key.to_string(), on: true, vals: vs };
    if good {
        if let Some(p) = pid.clone() {
            match f.cls {
                VCls::Bind => {
                    let mut v = vals(vec![("by", Val::Ent(Ent::Actor(f.actor))), ("firm", Val::Bool(res == VResult::Ok)), ("legs", Val::Bool(f.manner == Some(VManner::Legs)))]);
                    if let Some(w) = &raw.with {
                        v.insert("with".into(), Val::Ent(w.clone()));
                    }
                    eff.push(st(p, "bound", v));
                }
                VCls::Gag => eff.push(st(p, "gagged", vals(vec![("by", Val::Ent(Ent::Actor(f.actor)))]))),
                VCls::Blindfold => eff.push(st(p, "blind", vals(vec![("by", Val::Ent(Ent::Actor(f.actor)))]))),
                VCls::Choke => {
                    if raw.vent.is_some_and(|v| v < 1.0) {
                        eff.push(st(p.clone(), "airway", vals(vec![("by", Val::Ent(Ent::Actor(f.actor))), ("vent", Val::Num(raw.vent.unwrap_or(1.0))), ("seconds", Val::Num(raw.seconds))])));
                        eff.push(SocEffect::Grab { who: f.actor, target: p });
                    }
                }
                VCls::Execute if raw.vent.is_some_and(|v| v < 1.0) => {
                    eff.push(st(p, "airway", vals(vec![("by", Val::Ent(Ent::Actor(f.actor))), ("vent", Val::Num(raw.vent.unwrap_or(1.0))), ("seconds", Val::Num(raw.seconds)), ("ligature", Val::Bool(true))])));
                }
                VCls::Capture => {
                    eff.push(st(p.clone(), "captive", vals(vec![("captor", Val::Ent(Ent::Actor(f.actor))), ("held", Val::Bool(true))])));
                    eff.push(SocEffect::Grab { who: f.actor, target: p });
                }
                VCls::Guard => eff.push(st(Ent::Actor(f.actor), "guarding", vals(vec![("target", Val::Ent(p))]))),
                VCls::Shield => eff.push(st(Ent::Actor(f.actor), "covering", vals(vec![("ward", Val::Ent(p))]))),
                VCls::Ambush => {
                    let mut v = vals(vec![("target", Val::Ent(p)), ("hidden", Val::Bool(matches!(res, VResult::Ok | VResult::Partial)))]);
                    if let Some(pl) = x.place.id {
                        v.insert("place".into(), Val::Ent(Ent::Place(pl)));
                    }
                    v.insert("seen_by".into(), Val::Ents(raw.detected_by.iter().map(|a| Ent::Actor(*a)).collect()));
                    eff.push(st(Ent::Actor(f.actor), "ambush", v));
                }
                _ => {}
            }
        }
        if f.cls == VCls::Ambush && pid.is_none() {
            eff.push(st(Ent::Actor(f.actor), "ambush", vals(vec![("hidden", Val::Bool(matches!(res, VResult::Ok | VResult::Partial)))])));
        }
        if f.cls == VCls::Poison {
            let thing = f.material.clone().or_else(|| x.material.as_ref().map(|m| m.id.clone()));
            let owner = x.material.as_ref().and_then(|m| m.owner).unwrap_or(f.actor);
            let mut v = vals(vec![("by", Val::Ent(Ent::Actor(f.actor)))]);
            if let Some(t) = thing {
                v.insert("thing".into(), Val::Ent(t));
            }
            if let Some(s) = x.instrument.as_ref().and_then(|t| t.substance.clone()).or_else(|| x.actor.find(ThingProp::Toxic).and_then(|t| t.substance.clone())) {
                v.insert("substance".into(), Val::Text(s));
            }
            eff.push(st(Ent::Actor(owner), "tainted", v));
        }
        if f.cls == VCls::BreakFree && matches!(res, VResult::Ok | VResult::Partial) {
            let mut v = vals(vec![("bonds", Val::Bool(x.actor.bound)), ("blind", Val::Bool(x.actor.blind))]);
            if let Some(h) = x.actor.held_by.first() {
                v.insert("from".into(), Val::Ent(Ent::Actor(*h)));
            }
            eff.push(st(Ent::Actor(f.actor), "freed", v));
        }
    }
    if let Some(p) = &pid {
        for t in &raw.took {
            eff.push(SocEffect::Item { item: t.clone(), from: Some(p.clone()), to: Ent::Actor(f.actor), slot: Some("hand".into()) });
        }
    }
    if let Some(to) = raw.door_to {
        let door = if f.cls == VCls::LockIn { x.place.door.as_ref().map(|d| d.id.clone()) } else { x.patient.as_ref().and_then(|p| p.door.as_ref().map(|d| d.id.clone())).or_else(|| pid.clone()) };
        let from = if f.cls == VCls::LockIn { x.place.door.as_ref().map(|d| d.state) } else { x.patient.as_ref().and_then(|p| p.door.as_ref().map(|d| d.state)) };
        if let Some(d) = door {
            eff.push(SocEffect::Door { door: d, from, to });
        }
    }
    for w in &raw.detected_by {
        eff.push(SocEffect::Known { who: *w, key: format!("saw.{}.{}", f.cls.key(), f.actor), vals: Vals::new() });
    }
    // Traces.
    let mut traces = Vec::new();
    for rule in c.trace {
        let fire = match rule.when {
            TraceWhen::Always => true,
            TraceWhen::Success => good,
            TraceWhen::Resisted => raw.resisting || res == VResult::Resisted,
            TraceWhen::Wound => !raw.wounds.is_empty(),
            TraceWhen::Bleeding => raw.bleeding,
        };
        if !fire {
            continue;
        }
        let (on, env) = match rule.on {
            TraceOn::Patient => (pid.clone(), None),
            TraceOn::Material => (f.material.clone().or_else(|| x.material.as_ref().map(|m| m.id.clone())), Some(x.place.env)),
            TraceOn::Place => (None, Some(x.place.env)),
        };
        traces.push(Trace { place: x.place.id, kind: rule.kind.key().to_string(), on, by: f.actor, fade_min: fade_min(rule.kind, env), strength: 1.0, meaning: None });
    }
    eff.push(SocEffect::Time { who: f.actor, seconds: raw.seconds });
    let process = cost(f, x).ok().filter(|k| k.process && !matches!(res, VResult::Dead | VResult::Fumble) && !(matches!(f.cls, VCls::Choke | VCls::Stun) && res == VResult::Out)).map(|k| ProcessState {
        cls: format!("{FAMILY}.{}", f.cls.key()),
        actor: f.actor,
        target: pid.clone(),
        seconds: k.seconds,
        done_m: 0.0,
        total_m: 0.0,
        finished: false,
        passive: false,
    });
    let mut law = Vec::new();
    let attempted = matches!(f.cls, VCls::Beat | VCls::Torture | VCls::Execute | VCls::Choke | VCls::Stun);
    if !matches!(res, VResult::Fail | VResult::Fumble) || attempted {
        if let Some(ev) = law_event(f, x, !raw.wounds.is_empty(), raw.dead) {
            if !matches!(res, VResult::Fail | VResult::Fumble) || !raw.wounds.is_empty() {
                law.push(ev);
            }
        }
    }
    Outcome { result: res.key().to_string(), effects: eff, traces, law, signature: signature(f, x), process, gaps: Vec::new(), seconds: raw.seconds }
}

/// The whole pipeline: judge -> (delegate | execute -> outcome). A gap does nothing and is reported.
pub fn run(f: &VFrame, x: &VFacts, k: &VKit) -> (VVerdict, Option<Outcome>) {
    let v = judge(f, x);
    if !v.ok || v.delegate.is_some() {
        return (v, None);
    }
    match execute(f, x, k) {
        Ok(raw) => {
            let o = outcome(f, x, &raw);
            (v, Some(o))
        }
        Err(g) => (v, Some(Outcome { result: "gap".into(), gaps: vec![g], ..Outcome::default() })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::{PersonId, WorldSeed};

    const ME: ActorId = ActorId::Person(PersonId(1));
    const FOE: ActorId = ActorId::Person(PersonId(2));

    /// The raw result of an act against an awake foe who resists, with the n-th roll context.
    fn raw_of(cls: VCls, x: &VFacts, phys: &JudgePhysics, n: u64) -> (VRaw, RollCtx) {
        let roll = RollCtx::new(FAMILY, cls.key(), ME, Some(Ent::Actor(FOE)), 1000, n);
        let kit = VKit { phys, body: &SimpleBlows { dice: None }, roll: roll.clone() };
        (execute(&VFrame::new(cls, ME, Some(Ent::Actor(FOE))), x, &kit).expect("both sheets are there"), roll)
    }

    fn resisted() -> VFacts {
        let mut x = VFacts::new(VActor::person(ME));
        x.patient = Some(VPatient::person(FOE, 0.5));
        x.timing = Timing::of(&crate::tests::Hands(1.0), ME);
        x
    }

    /// The witness who notices a hidden act learns the actor by his id text, which an observation turns
    /// into a handle; the witness who does not notice learns nothing.
    #[test]
    fn a_noticed_poisoner_or_ambusher_is_named_by_his_id_text() {
        let (noticing, blind) = (ActorId::Person(PersonId(3)), ActorId::Person(PersonId(4)));
        let mut phys = FixedPhysics::degree(Degree::Success);
        phys.detected.insert(noticing, true);
        phys.detected.insert(blind, false);
        let mut x = resisted();
        x.witnesses = [noticing, blind].map(|id| Witness { id, sees: true, hears: false, guarding: false }).to_vec();
        for cls in [VCls::Poison, VCls::Ambush] {
            let f = VFrame::new(cls, ME, Some(Ent::Actor(FOE)));
            let kit = VKit { phys: &phys, body: &SimpleBlows { dice: None }, roll: RollCtx::new(FAMILY, cls.key(), ME, Some(Ent::Actor(FOE)), 1000, 7) };
            let raw = execute(&f, &x, &kit).expect("the fixed port answers");
            let o = outcome(&f, &x, &raw);
            let known: Vec<_> = o.effects.iter().filter_map(|e| if let SocEffect::Known { who, key, .. } = e { Some((*who, key.clone())) } else { None }).collect();
            assert_eq!(known, vec![(noticing, format!("saw.{}.{ME}", cls.key()))]);
            assert!(we_contracts::control::has_id_text(&known[0].1), "{known:?}");
        }
    }

    /// s13 3.3.10: a lost force contest records the degree of the actor's own wrestling check.
    #[test]
    fn a_lost_force_contest_keeps_the_actors_own_degree() {
        let phys = JudgePhysics::new(WorldSeed(5)).with_sheet(ME, 30.0, &[(SkillId::WRESTLING, 50)]).with_sheet(FOE, 30.0, &[(SkillId::WRESTLING, 50)]);
        let x = resisted();
        let mut lost = BTreeSet::new();
        for n in 0..300 {
            let (raw, roll) = raw_of(VCls::Bind, &x, &phys, n);
            let c = phys.judge.force_vs_force(&phys.sheets[&ME], &phys.sheets[&FOE], &phys.dice, &roll.key("versus")).expect("contest");
            assert_eq!(raw.versus_won, Some(c.a_wins), "{n}");
            if !c.a_wins {
                let own = c.a_check.expect("equal forces are rolled").degree().value();
                assert_eq!((raw.degree, raw.ok), (Some(own), Some(false)), "{n}");
                assert_eq!(result_of(&raw), VResult::Resisted, "{n}");
                lost.insert(own);
            }
        }
        // Both a success that was beaten and a failure worse than -1 occur among the losses.
        assert!(lost.iter().any(|d| *d > 0) && lost.iter().any(|d| *d < -1), "{lost:?}");
    }

    /// A contest that physics decides has no check of the actor: a loss is -1.
    #[test]
    fn a_force_contest_lost_without_dice_is_a_plain_failure() {
        let phys = JudgePhysics::new(WorldSeed(5)).with_sheet(ME, 0.5, &[(SkillId::WRESTLING, 100)]).with_sheet(FOE, 30.0, &[]);
        let x = resisted();
        for n in 0..50 {
            let (raw, roll) = raw_of(VCls::Bind, &x, &phys, n);
            let c = phys.judge.force_vs_force(&phys.sheets[&ME], &phys.sheets[&FOE], &phys.dice, &roll.key("versus")).expect("contest");
            assert!(c.auto && c.a_check.is_none(), "{c:?}");
            assert_eq!((raw.versus_won, raw.degree, raw.ok), (Some(false), Some(-1), Some(false)), "{n}");
        }
    }

    /// s13 3.3.10: breaking a hold is 2 when won and -1 when lost, whatever the rolled degree.
    #[test]
    fn breaking_a_hold_is_graded_by_the_winner_alone() {
        let phys = JudgePhysics::new(WorldSeed(5)).with_sheet(ME, 30.0, &[(SkillId::WRESTLING, 50)]).with_sheet(FOE, 30.0, &[(SkillId::WRESTLING, 50)]);
        let mut x = VFacts::new(VActor::person(ME));
        x.actor.held_by.push(FOE);
        x.timing = Timing::of(&crate::tests::Hands(1.0), ME);
        let mut seen = BTreeSet::new();
        for n in 0..100 {
            let (raw, _) = raw_of(VCls::BreakFree, &x, &phys, n);
            let won = raw.versus_won.expect("contested");
            assert_eq!(raw.degree, Some(if won { 2 } else { -1 }), "{n}");
            seen.insert(won);
        }
        assert_eq!(seen.len(), 2, "both outcomes occur");
    }
}
