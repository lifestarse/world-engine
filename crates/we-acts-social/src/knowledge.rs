//! Family knowledge (s13 5): acts of knowing. Literacy, marks, maps and pictures, counting, measuring,
//! weighing, tallying days, observing, memorising, recalling, studying things and tracks, learning and
//! practising skills, verifying, translating, orienting, weather lore and telling time from the sky.
//!
//! The core mechanic: the agent never receives the world's number. It receives an ordinal bucket
//! 'Estimate' on a fixed scale, and an error lands in the neighbouring bucket with the same confidence.

use crate::common::*;
use crate::contract::TOLD_BY;
use crate::violence::keyed_enum;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::scales::{
    HearLevel, LangLevel, MemorySource, RefuseReason, Role, TRACE_FRESH, TRACE_OLD,
};
use we_core::id::{ActorId, PlaceId};
use we_core::scale::{Difficulty, SkillId};

pub const FAMILY: &str = "knowledge";

// ---------------------------------------------------------------------------------------------
// Constants (all [own estimates]; percentile-style additive modifiers)
// ---------------------------------------------------------------------------------------------

pub const MIN_PACE: f64 = 0.2;
pub const COLD_HANDS_PACE: f64 = 0.6;
pub const HURT_HANDS_PACE: f64 = 0.7;
pub const DARK_MOD: i32 = -30;
pub const COUNT_HARD_AT: u32 = 12;
pub const COUNT_VERY_HARD_AT: u32 = 60;
pub const COUNT_HARD_MOD: i32 = -20;
pub const COUNT_VERY_HARD_MOD: i32 = -40;
pub const MOVING_MOD: i32 = -20;
pub const TOOL_BONUS: i32 = 15;
pub const NO_TOOL_MOD: i32 = -15;
pub const CLOUD_MOD: f64 = -40.0;
pub const TRACE_OLD_MOD: i32 = -30;
pub const NOSE_MOD: i32 = 30;
pub const TEXT_UNIT_CHARS: f64 = 400.0;
pub const TEACHER_GAP: u8 = 10;
pub const MAP_PLACES_MAX: usize = 12;
pub const COPY_KEEP_ROUGH: f64 = 0.75;
pub const COPY_KEEP_WRONG: f64 = 0.4;
pub const SESSION_MIN_S: f64 = 60.0;
pub const SESSION_MAX_S: f64 = 14400.0;
pub const HALF_DONE: f64 = 0.5;
pub const RARE_SKILL_MOD: i32 = -10;
pub const LITERACY_RECKON_MOD: i32 = 10;
pub const TRACE_DEFAULT_FADE_MIN: f64 = 720.0;
pub const COUNT_EXACT_MAX: u32 = 10;
pub const FORECAST_H: u32 = 6;

/// Language level modifier.
pub fn lang_mod(l: LangLevel) -> i32 {
    match l {
        LangLevel::Native => 0,
        LangLevel::Fluent => -5,
        LangLevel::Daily => -20,
        LangLevel::Words => -40,
    }
}

/// Fade minutes of a mark by surface.
pub fn fade_mark_min(s: SurfaceKind) -> f64 {
    match s {
        SurfaceKind::Ground => 720.0,
        SurfaceKind::Sand => 240.0,
        SurfaceKind::Snow => 360.0,
        SurfaceKind::Wood => 5_256_000.0,
        SurfaceKind::Stone => 52_560_000.0,
        SurfaceKind::Paper => f64::INFINITY,
        SurfaceKind::Wall => 525_600.0,
    }
}

// ---------------------------------------------------------------------------------------------
// Data model (s13 5.1)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Knowledge classes (3 delegated, 23 own).
    KCls { Read => "read", Write => "write", Teach => "teach", TestSelf => "test_self",
        CopyText => "copy_text", ReadAloud => "read_aloud", DrawSign => "draw_sign", DrawMap => "draw_map", DrawPicture => "draw_picture",
        Count => "count", Reckon => "reckon", Measure => "measure", Weigh => "weigh", TallyDays => "tally_days", Observe => "observe",
        Memorize => "memorize", Recall => "recall", StudyThing => "study_thing", StudyTrace => "study_trace", Learn => "learn",
        Practice => "practice", Verify => "verify", Translate => "translate", Orient => "orient", Forecast => "forecast", TimeBySky => "time_by_sky" });

keyed_enum!(
    /// Needs, checked in data order.
    KNeed { Awake => "awake", Sight => "sight", Light => "light", Hands => "hands", Fine => "fine", Speech => "speech",
        LiterateRead => "literate_read", LiterateWrite => "literate_write", Patient => "patient", PatientSeen => "patient_seen",
        PatientReach => "patient_reach", TextPatient => "text_patient", LangRead => "lang_read", ToolWriting => "tool_writing",
        MarkTool => "mark_tool", SurfaceMark => "surface_mark", SurfaceWritable => "surface_writable", Group => "group",
        LiftPatient => "lift_patient", PlacesKnown => "places_known", TracesHere => "traces_here", Outdoor => "outdoor", Sky => "sky",
        TeacherOrText => "teacher_or_text", SkillTopic => "skill_topic", TwoLangs => "two_langs", Measurable => "measurable",
        SayOrText => "say_or_text", Pupil => "pupil" });

keyed_enum!(
    /// Work unit.
    KUnit { Fixed => "fixed", Text => "text", Count => "count", Session => "session" });

keyed_enum!(
    /// Menu kinds.
    KOffer { Never => "never", Always => "always", TextNear => "text_near", SurfaceNear => "surface_near", GroupNear => "group_near",
        ThingNear => "thing_near", HeldThing => "held_thing", TraceHere => "trace_here", PersonNear => "person_near", Outdoor => "outdoor",
        SkillKnown => "skill_known", TallyOn => "tally_on" });

keyed_enum!(
    /// Item properties used by knowledge (item-definition tags).
    KProp { Writing => "writing", Sharp => "sharp", Writable => "writable", Notchable => "notchable", Hard => "hard", Wall => "wall",
        Ruler => "ruler", Scales => "scales", Text => "text" });

keyed_enum!(
    /// Surfaces a mark can lie on (fade table).
    SurfaceKind { Ground => "ground", Sand => "sand", Snow => "snow", Wood => "wood", Stone => "stone", Paper => "paper", Wall => "wall" });

/// MET key of a class (or of the practised skill).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KMet {
    Walk,
    Stand,
    Hands,
    Sit,
    Topic,
}

/// The check of a class.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum KCheck {
    None,
    Skill(SkillId, Difficulty),
    /// The skill named by the topic.
    Topic(Difficulty),
    Delegate,
}

/// One knowledge class.
#[derive(Clone, Debug, PartialEq)]
pub struct KClass {
    pub cls: KCls,
    pub delegate: Option<&'static str>,
    pub needs: &'static [KNeed],
    pub check: KCheck,
    pub work_s: f64,
    pub unit: KUnit,
    pub met: KMet,
    pub offer: KOffer,
    /// Usable by animals.
    pub beast: bool,
    /// Beasts may substitute smell for sight.
    pub smell_ok: bool,
    /// Trace left (a mark kind).
    pub mark: Option<&'static str>,
    pub verbnet: &'static str,
}

const AT: SkillId = SkillId::ATTENTION;

/// Skills animals may practise.
pub const BEAST_SKILLS: [SkillId; 6] = [
    SkillId::ATHLETICS,
    SkillId::STEALTH,
    SkillId::DODGE,
    SkillId::ATTENTION,
    SkillId::WRESTLING,
    SkillId::CLIMBING,
];

/// Kind of an entity known to the actor.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KKind {
    Thing,
    Person,
    Beast,
    Group,
}

/// A mark on a thing (a map, a sign).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<String>,
    #[serde(default)]
    pub places: Vec<PlaceId>,
}

/// An entity as the actor knows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KEnt {
    pub kind: KKind,
    #[serde(default)]
    pub props: BTreeSet<KProp>,
    #[serde(default)]
    pub seen: bool,
    #[serde(default)]
    pub reach: bool,
    #[serde(default)]
    pub held: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass_kg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dist_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default)]
    pub moving: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Document kind ("book", "signboard", "letter").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chars: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ActorId>,
    #[serde(default)]
    pub mine: bool,
    #[serde(default)]
    pub written: bool,
    #[serde(default)]
    pub marks: Vec<Mark>,
}

/// Species capabilities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KSpecies {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hands: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fine: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech: Option<bool>,
    #[serde(default)]
    pub beast: bool,
    #[serde(default)]
    pub nose: bool,
}

/// Body state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KBody {
    pub conscious: bool,
    #[serde(default)]
    pub asleep: bool,
    pub free_hands: u8,
    pub tempo: f64,
    #[serde(default)]
    pub cold_hands: bool,
    #[serde(default)]
    pub hurt_hands: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lift_kg: Option<f64>,
    /// 0..1 (None = unknown, normal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<f64>,
}

/// The place.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct KPlace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<PlaceId>,
    /// Ground, sand, snow, wall.
    #[serde(default)]
    pub surfaces: BTreeSet<SurfaceKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lux_ok: Option<bool>,
    #[serde(default)]
    pub indoors: bool,
}

/// A day tally kept by the actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub notches: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Ent>,
}

/// The actor's mind as the family needs it.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct KMind {
    /// None = unknown; Some(None) = writing does not exist in this world; Some(Some(0..3)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub literacy: Option<Option<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub langs: Option<Vec<(String, LangLevel)>>,
    #[serde(default)]
    pub native: String,
    #[serde(default)]
    pub places: Vec<PlaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tally: Option<Tally>,
    /// Fresh scene facts available to rehearse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall_hits: Option<u32>,
}

/// Sky visibility.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KSky {
    pub sun: bool,
    pub stars: bool,
    /// 0..1.
    pub cloud: f64,
}

/// Who left a trace.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByKind {
    Person,
    Beast,
    SelfMade,
}

/// A trace at the place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceFact {
    /// Text form of the id of the trace ("tr_<16 hex>"), or the `TargetRef::fact_word` of the entity
    /// that is itself the trace. It goes into the fact key "trace:<id>", where an observation finds the
    /// id text and shows it as a handle.
    pub id: String,
    pub kind: String,
    pub by: ActorId,
    pub by_kind: ByKind,
    pub age_min: f64,
    pub fade_min: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<String>,
    #[serde(default)]
    pub places: Vec<PlaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Ent>,
}

/// A hearer (recipient or audience).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KHearer {
    pub id: ActorId,
    pub present: bool,
    pub seen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hears: Option<HearLevel>,
    #[serde(default)]
    pub native: String,
    #[serde(default)]
    pub langs: Vec<(String, LangLevel)>,
    #[serde(default)]
    pub skills: BTreeMap<SkillId, u8>,
}

keyed_enum!(
    /// Weather trends (ordered ring).
    Trend { Storm => "storm", Rain => "rain", Snow => "snow", Wind => "wind", Fog => "fog", Cold => "cold", Warm => "warm",
        Clear => "clear", Same => "same" });

/// World truth: used only by the outcome, never shown to the mind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KTruth {
    pub forecast: Trend,
    /// Fraction of the day from midnight.
    pub day_frac: f64,
    /// Compass octant 0..7 of the destination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_dir: Option<u8>,
    #[serde(default)]
    pub days: u32,
}

/// Knowledge facts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KFacts {
    pub actor: ActorId,
    pub species: KSpecies,
    pub body: KBody,
    pub entities: BTreeMap<Ent, KEnt>,
    #[serde(default)]
    pub place: KPlace,
    #[serde(default)]
    pub skills: BTreeMap<SkillId, u8>,
    #[serde(default)]
    pub mind: KMind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky: Option<KSky>,
    #[serde(default)]
    pub traces: Vec<TraceFact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<KHearer>,
    #[serde(default)]
    pub audience: Vec<KHearer>,
    pub truth: KTruth,
    pub step_s: f64,
}

/// A knowledge frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KFrame {
    pub cls: KCls,
    pub actor: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patient: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<ActorId>,
    /// Skill topic or spoken / written text token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// Session length asked, s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount_s: Option<f64>,
    /// "memory" (tally in the head) and the like.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manner: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Judge (s13 5.3.1)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Knowledge refusals.
    KReason { BodyDown => "body.down", Blind => "blind", Dark => "place.dark", SpeciesCannot => "species.cannot", NoHands => "body.no_hands",
        Hurt => "body.hurt", NoWriting => "no_writing", Illiterate => "illiterate", CannotWrite => "cannot_write", ThingNone => "thing.none",
        NotSeen => "thing.not_seen", NoReach => "thing.no_reach", Unfit => "thing.unfit", Foreign => "foreign", NoTool => "thing.no_tool",
        NoMaterial => "thing.no_material", NotGroup => "not_group", Weak => "body.weak", CannotMeasure => "cannot_measure",
        NothingKnown => "nothing_known", NoTraces => "no_traces", Indoors => "indoors", NoSky => "no_sky", NoTeacher => "no_teacher",
        WhatSkill => "what_skill", NoWords => "no_words", NoPupil => "no_pupil", TeacherWeak => "teacher_weak" });

/// A custom (not law) qualification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomQual {
    /// Reading, copying or translating someone else's text.
    PrivateText { owner: ActorId, item: Ent },
    /// Marking someone else's thing.
    MarkOnOther { owner: ActorId, item: Ent },
}

/// The surface a mark goes on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkSurface {
    Thing(Ent, SurfaceKind),
    /// A surface of the place ("place:<p>").
    Place(SurfaceKind),
}

/// The knowledge verdict.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KVerdict {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal<KReason>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<Delegate>,
    #[serde(default)]
    pub bind: BTreeMap<Role, Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<MarkSurface>,
    #[serde(default)]
    pub quals: Vec<CustomQual>,
}

/// Cost of a frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KCost {
    pub seconds: f64,
    pub met: Met,
    pub process: bool,
}

// ---------------------------------------------------------------------------------------------
// Grades and buckets (s13 5.3.4, 5.3.5)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Grade of a knowing act.
    KGrade { Ok => "ok", Rough => "rough", Wrong => "wrong", Fumble => "fumble", Partial => "partial" });

keyed_enum!(
    /// The fixed ordinal scales of estimates.
    Scale { Count => "count", Length => "length", LengthFine => "length_fine", Mass => "mass", MassFine => "mass_fine",
        DayParts => "day_parts", Compass => "compass", Trend => "trend", Freshness => "freshness", WeightHand => "weight_hand",
        WeightScales => "weight_scales" });

/// [NEW] An estimate stored in memory (display labels are an i18n concern).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Estimate {
    pub scale: Scale,
    pub bucket: u8,
    /// Confidence: the grade of the act (a wrong estimate is held with the same confidence as a right one).
    pub sure: KGrade,
    pub source: MemorySource,
    /// The exact small number when the count was exact (1..10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact: Option<u32>,
}

#[cfg(test)]
mod tests;

mod judge;
pub use judge::*;

mod checks_and_estimates;
pub use checks_and_estimates::*;

mod outcome;
pub use outcome::*;

mod offer;
pub use offer::*;
