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
use we_contracts::scales::{HearLevel, LangLevel, MemorySource, RefuseReason, Role, TRACE_FRESH, TRACE_OLD};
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
    /// Knowledge classes (4 delegated, 22 own).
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
        SayOrText => "say_or_text" });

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

/// The class table.
pub fn class(cls: KCls) -> KClass {
    use KCls as C;
    use KNeed as N;
    let k = |needs: &'static [KNeed], check: KCheck, work_s: f64, unit: KUnit, met: KMet, offer: KOffer, beast: bool| KClass {
        cls,
        delegate: None,
        needs,
        check,
        work_s,
        unit,
        met,
        offer,
        beast,
        smell_ok: false,
        mark: None,
        verbnet: "",
    };
    let d = |verb: &'static str, work_s: f64, unit: KUnit| KClass { cls, delegate: Some(verb), needs: &[], check: KCheck::Delegate, work_s, unit, met: KMet::Sit, offer: KOffer::Never, beast: false, smell_ok: false, mark: None, verbnet: "" };
    let mut c = match cls {
        C::Read => d("read", 30.0, KUnit::Text),
        C::Write => d("write", 60.0, KUnit::Fixed),
        C::Teach => d("teach", 600.0, KUnit::Session),
        C::TestSelf => d("check", 30.0, KUnit::Fixed),
        C::CopyText => k(
            &[N::Awake, N::Sight, N::Light, N::Hands, N::Fine, N::Patient, N::PatientSeen, N::TextPatient, N::LiterateWrite, N::LangRead, N::ToolWriting, N::SurfaceWritable],
            KCheck::Skill(SkillId::CRAFT, Difficulty::Easy),
            600.0,
            KUnit::Text,
            KMet::Sit,
            KOffer::TextNear,
            false,
        ),
        C::ReadAloud => k(&[N::Awake, N::Sight, N::Light, N::Speech, N::Patient, N::PatientSeen, N::TextPatient, N::LiterateRead, N::LangRead], KCheck::None, 90.0, KUnit::Text, KMet::Stand, KOffer::TextNear, false),
        C::DrawSign => k(&[N::Awake, N::Hands, N::MarkTool, N::SurfaceMark], KCheck::None, 30.0, KUnit::Fixed, KMet::Hands, KOffer::SurfaceNear, false),
        C::DrawMap => k(&[N::Awake, N::Sight, N::Hands, N::Fine, N::PlacesKnown, N::MarkTool, N::SurfaceMark], KCheck::Skill(AT, Difficulty::Average), 900.0, KUnit::Fixed, KMet::Sit, KOffer::SurfaceNear, false),
        C::DrawPicture => k(&[N::Awake, N::Sight, N::Hands, N::Fine, N::MarkTool, N::SurfaceMark], KCheck::Skill(SkillId::CRAFT, Difficulty::Average), 600.0, KUnit::Fixed, KMet::Sit, KOffer::SurfaceNear, false),
        C::Count => k(&[N::Awake, N::Patient, N::PatientSeen, N::Group], KCheck::Skill(AT, Difficulty::Routine), 1.5, KUnit::Count, KMet::Stand, KOffer::GroupNear, false),
        C::Reckon => k(&[N::Awake], KCheck::Skill(AT, Difficulty::Average), 60.0, KUnit::Fixed, KMet::Sit, KOffer::Never, false),
        C::Measure => k(&[N::Awake, N::Patient, N::PatientSeen, N::PatientReach, N::Measurable], KCheck::Skill(AT, Difficulty::Easy), 20.0, KUnit::Fixed, KMet::Stand, KOffer::ThingNear, false),
        C::Weigh => k(&[N::Awake, N::Hands, N::Patient, N::PatientSeen, N::PatientReach, N::LiftPatient], KCheck::Skill(AT, Difficulty::Average), 15.0, KUnit::Fixed, KMet::Hands, KOffer::HeldThing, false),
        C::TallyDays => k(&[N::Awake], KCheck::Skill(AT, Difficulty::Routine), 20.0, KUnit::Fixed, KMet::Hands, KOffer::Always, false),
        C::Observe => k(&[N::Awake], KCheck::Skill(AT, Difficulty::Average), 300.0, KUnit::Session, KMet::Stand, KOffer::Always, true),
        C::Memorize => k(&[N::Awake], KCheck::Skill(AT, Difficulty::Easy), 120.0, KUnit::Session, KMet::Sit, KOffer::Always, true),
        C::Recall => k(&[N::Awake], KCheck::Skill(AT, Difficulty::Easy), 10.0, KUnit::Fixed, KMet::Sit, KOffer::Never, true),
        C::StudyThing => k(&[N::Awake, N::Patient, N::PatientSeen, N::PatientReach], KCheck::Skill(AT, Difficulty::Easy), 60.0, KUnit::Fixed, KMet::Stand, KOffer::ThingNear, true),
        C::StudyTrace => k(&[N::Awake, N::TracesHere], KCheck::Skill(AT, Difficulty::Hard), 120.0, KUnit::Fixed, KMet::Stand, KOffer::TraceHere, true),
        C::Learn => k(&[N::Awake, N::SkillTopic, N::TeacherOrText], KCheck::Topic(Difficulty::Average), 1800.0, KUnit::Session, KMet::Stand, KOffer::PersonNear, false),
        C::Practice => k(&[N::Awake, N::SkillTopic], KCheck::Topic(Difficulty::Easy), 1800.0, KUnit::Session, KMet::Topic, KOffer::SkillKnown, true),
        C::Verify => k(&[N::Awake, N::Patient, N::PatientSeen, N::PatientReach], KCheck::Skill(AT, Difficulty::Routine), 30.0, KUnit::Fixed, KMet::Stand, KOffer::ThingNear, false),
        C::Translate => k(&[N::Awake, N::SayOrText, N::TwoLangs], KCheck::Skill(SkillId::INSIGHT, Difficulty::Average), 60.0, KUnit::Text, KMet::Stand, KOffer::TextNear, false),
        C::Orient => k(&[N::Awake, N::Outdoor], KCheck::Skill(AT, Difficulty::Average), 60.0, KUnit::Fixed, KMet::Stand, KOffer::Outdoor, true),
        C::Forecast => k(&[N::Awake, N::Outdoor], KCheck::Skill(AT, Difficulty::Hard), 60.0, KUnit::Fixed, KMet::Stand, KOffer::Outdoor, false),
        C::TimeBySky => k(&[N::Awake, N::Sight, N::Outdoor, N::Sky], KCheck::Skill(AT, Difficulty::Easy), 20.0, KUnit::Fixed, KMet::Stand, KOffer::Outdoor, false),
    };
    c.smell_ok = matches!(cls, C::Observe | C::StudyTrace);
    c.mark = match cls {
        C::DrawSign => Some("mark"),
        C::DrawMap => Some("map"),
        C::DrawPicture => Some("picture"),
        C::TallyDays => Some("notch"),
        _ => None,
    };
    c.verbnet = match cls {
        C::Read | C::ReadAloud => "learn-14",
        C::Write | C::CopyText => "scribble-25.2",
        C::DrawSign | C::DrawMap | C::DrawPicture => "create-26.4",
        C::Count | C::Reckon | C::Measure | C::Weigh => "assessment-34.1",
        C::Observe | C::StudyThing | C::StudyTrace | C::Verify => "inspect-35.3",
        C::Memorize | C::Recall => "memorize-14.2",
        C::Learn | C::Practice | C::Teach | C::TestSelf => "learn-14",
        _ => "estimate-34.2",
    };
    c
}

/// Skills animals may practise.
pub const BEAST_SKILLS: [SkillId; 6] = [SkillId::ATHLETICS, SkillId::STEALTH, SkillId::DODGE, SkillId::ATTENTION, SkillId::WRESTLING, SkillId::CLIMBING];

/// MET of practising a skill.
pub fn skill_met(s: SkillId) -> Met {
    match s {
        SkillId::MELEE | SkillId::WRESTLING | SkillId::DODGE | SkillId::PARRY => Met::Fight,
        SkillId::STEALTH | SkillId::ATHLETICS => Met::Walk,
        SkillId::CLIMBING => Met::Dig,
        SkillId::LOCKPICKING | SkillId::SURGERY | SkillId::CRAFT => Met::Hands,
        SkillId::INSIGHT | SkillId::COMPOSURE => Met::Sedentary,
        _ => Met::Stand,
    }
}

/// MET of a class (practice: of its skill).
pub fn met_of(c: &KClass, topic: Option<SkillId>) -> Met {
    match c.met {
        KMet::Walk => Met::Walk,
        KMet::Stand => Met::Stand,
        KMet::Hands => Met::Hands,
        KMet::Sit => Met::Sedentary,
        KMet::Topic => topic.map_or(Met::Stand, skill_met),
    }
}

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

impl KEnt {
    pub fn thing() -> KEnt {
        KEnt { kind: KKind::Thing, props: BTreeSet::new(), seen: true, reach: true, held: false, mass_kg: None, size_m: None, dist_m: None, count: None, moving: false, state: None, spec: None, lang: None, chars: None, owner: None, mine: true, written: false, marks: Vec::new() }
    }
    #[must_use]
    pub fn prop(mut self, p: KProp) -> KEnt {
        self.props.insert(p);
        self
    }
    fn has(&self, p: KProp) -> bool {
        self.props.contains(&p)
    }
    fn is_text(&self) -> bool {
        self.has(KProp::Text) || self.chars.is_some()
    }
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

impl KMind {
    fn level(&self, lang: &str) -> Option<LangLevel> {
        if lang == self.native {
            return Some(LangLevel::Native);
        }
        self.langs.as_ref().and_then(|ls| ls.iter().find(|(l, _)| l == lang).map(|(_, v)| *v))
    }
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

impl KFacts {
    pub fn human(actor: ActorId) -> KFacts {
        KFacts {
            actor,
            species: KSpecies { hands: Some(2), fine: Some(true), speech: Some(true), beast: false, nose: false },
            body: KBody { conscious: true, asleep: false, free_hands: 2, tempo: 1.0, cold_hands: false, hurt_hands: false, lift_kg: Some(40.0), vision: Some(1.0) },
            entities: BTreeMap::new(),
            place: KPlace { id: None, surfaces: BTreeSet::new(), lux_ok: Some(true), indoors: false },
            skills: BTreeMap::new(),
            mind: KMind { literacy: Some(Some(3)), langs: None, native: "l0".into(), ..KMind::default() },
            sky: Some(KSky { sun: true, stars: false, cloud: 0.0 }),
            traces: Vec::new(),
            recipient: None,
            audience: Vec::new(),
            truth: KTruth { forecast: Trend::Same, day_frac: 0.5, dest_dir: None, days: 0 },
            step_s: 6.0,
        }
    }
    pub fn with(mut self, id: Ent, e: KEnt) -> KFacts {
        self.entities.insert(id, e);
        self
    }
    fn literacy(&self) -> Option<Option<u8>> {
        self.mind.literacy
    }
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

impl KFrame {
    pub fn new(cls: KCls, actor: ActorId) -> KFrame {
        KFrame { cls, actor, patient: None, instrument: None, destination: None, recipient: None, topic: None, amount_s: None, manner: None }
    }
    #[must_use]
    pub fn patient(mut self, e: Ent) -> KFrame {
        self.patient = Some(e);
        self
    }
    #[must_use]
    pub fn topic(mut self, t: &str) -> KFrame {
        self.topic = Some(t.to_string());
        self
    }
    fn topic_skill(&self) -> Option<SkillId> {
        self.topic.as_deref().and_then(SkillId::builtin_by_name)
    }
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
        WhatSkill => "what_skill", NoWords => "no_words" });

impl ReasonKey for KReason {
    fn key(&self) -> &'static str {
        KReason::key(*self)
    }
    fn coarse(&self) -> RefuseReason {
        use KReason as R;
        match self {
            R::BodyDown => RefuseReason::BodyDown,
            R::Blind | R::NotSeen => RefuseReason::ThingNotSeen,
            R::Dark => RefuseReason::PlaceDark,
            R::SpeciesCannot | R::NoWriting => RefuseReason::SpeciesCannot,
            R::NoHands => RefuseReason::BodyNoHands,
            R::Hurt => RefuseReason::BodyHurt,
            R::Weak => RefuseReason::BodyWeak,
            R::ThingNone | R::NothingKnown | R::NoTraces | R::NoTeacher | R::NoWords => RefuseReason::ThingNone,
            R::NoReach => RefuseReason::ThingNoReach,
            R::NoTool => RefuseReason::ThingNoTool,
            R::NoMaterial => RefuseReason::ThingNoMaterial,
            R::Indoors | R::NoSky => RefuseReason::PlaceNoRoom,
            _ => RefuseReason::ThingUnfit,
        }
    }
}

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

impl MarkSurface {
    pub fn kind(&self) -> SurfaceKind {
        match self {
            MarkSurface::Thing(_, k) | MarkSurface::Place(k) => *k,
        }
    }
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

impl KVerdict {
    pub fn ok(&self) -> bool {
        self.refusal.is_none()
    }
    fn no(r: KReason, attempt: bool) -> KVerdict {
        KVerdict { refusal: Some(Refusal::new(r, attempt)), delegate: None, bind: BTreeMap::new(), surface: None, quals: Vec::new() }
    }
}

fn surface_of(e: &KEnt) -> Option<SurfaceKind> {
    if e.has(KProp::Writable) {
        Some(SurfaceKind::Paper)
    } else if e.has(KProp::Notchable) {
        Some(SurfaceKind::Wood)
    } else if e.has(KProp::Hard) {
        Some(SurfaceKind::Stone)
    } else if e.has(KProp::Wall) {
        Some(SurfaceKind::Wall)
    } else {
        None
    }
}

/// Tools fitting a surface; None = a finger will do.
fn tool_fits(s: SurfaceKind, t: &KEnt) -> bool {
    match s {
        SurfaceKind::Paper => t.has(KProp::Writing),
        SurfaceKind::Wood | SurfaceKind::Stone => t.has(KProp::Sharp) || t.has(KProp::Writing),
        SurfaceKind::Wall => t.has(KProp::Writing) || t.has(KProp::Sharp),
        SurfaceKind::Ground | SurfaceKind::Sand | SurfaceKind::Snow => true,
    }
}

/// Reachable things sorted: held first, then id order.
fn reachable(x: &KFacts) -> Vec<(&Ent, &KEnt)> {
    let mut v: Vec<(&Ent, &KEnt)> = x.entities.iter().filter(|(_, e)| e.reach || e.held).collect();
    v.sort_by_key(|(_, e)| !e.held);
    v
}

/// Judge a frame (needs in data order; first failure wins; binds found roles).
pub fn judge(f: &KFrame, x: &KFacts) -> KVerdict {
    let c = class(f.cls);
    if let Some(verb) = c.delegate {
        let mut d = Delegate::new(Subsystem::World, verb, f.patient.clone(), we_contracts::scales::TargetKind::Item);
        if let Some(t) = &f.topic {
            d = d.arg("topic", t);
        }
        return KVerdict { refusal: None, delegate: Some(d), bind: BTreeMap::new(), surface: None, quals: Vec::new() };
    }
    if x.species.beast && !c.beast {
        return KVerdict::no(KReason::SpeciesCannot, false);
    }
    let mut v = KVerdict { refusal: None, delegate: None, bind: BTreeMap::new(), surface: None, quals: Vec::new() };
    let pat = f.patient.as_ref().and_then(|p| x.entities.get(p).map(|e| (p, e)));
    for need in c.needs {
        use KNeed as N;
        let r: Option<(KReason, bool)> = match need {
            N::Awake => (!x.body.conscious || x.body.asleep).then_some((KReason::BodyDown, false)),
            N::Sight => {
                let blind = x.body.vision.is_some_and(|s| s <= 0.0);
                (blind && !(x.species.beast && x.species.nose && c.smell_ok)).then_some((KReason::Blind, false))
            }
            N::Light => (x.place.lux_ok == Some(false)).then_some((KReason::Dark, false)),
            N::Hands => {
                if x.species.hands.is_some_and(|h| h < 1) {
                    Some((KReason::SpeciesCannot, false))
                } else if x.body.free_hands < 1 {
                    Some((KReason::NoHands, false))
                } else {
                    None
                }
            }
            N::Fine => {
                if x.species.fine == Some(false) {
                    Some((KReason::SpeciesCannot, false))
                } else if x.body.hurt_hands {
                    Some((KReason::Hurt, true))
                } else {
                    None
                }
            }
            N::Speech => (x.species.speech == Some(false)).then_some((KReason::SpeciesCannot, false)),
            N::LiterateRead => {
                let need = if pat.is_some_and(|(_, e)| e.spec.as_deref() == Some("signboard")) { 1 } else { 2 };
                match x.literacy() {
                    Some(None) => Some((KReason::NoWriting, false)),
                    Some(Some(l)) if l < need => Some((KReason::Illiterate, true)),
                    _ => None,
                }
            }
            N::LiterateWrite => match x.literacy() {
                Some(None) => Some((KReason::NoWriting, false)),
                Some(Some(l)) if l < 3 => Some((KReason::CannotWrite, true)),
                _ => None,
            },
            N::Patient => f.patient.is_none().then_some((KReason::ThingNone, false)),
            N::PatientSeen => pat.is_none_or(|(_, e)| !e.seen).then_some((KReason::NotSeen, false)),
            N::PatientReach => pat.is_some_and(|(_, e)| !e.reach && !e.held && !(f.cls == KCls::Measure && e.dist_m.is_some())).then_some((KReason::NoReach, false)),
            N::TextPatient => pat.is_some_and(|(_, e)| !e.is_text()).then_some((KReason::Unfit, false)),
            N::LangRead => {
                let lang = pat.and_then(|(_, e)| e.lang.clone());
                match lang {
                    Some(l) => (!matches!(x.mind.level(&l), Some(LangLevel::Native | LangLevel::Fluent | LangLevel::Daily))).then_some((KReason::Foreign, true)),
                    None => None,
                }
            }
            N::ToolWriting => {
                let given = f.instrument.as_ref().and_then(|i| x.entities.get(i).map(|e| (i, e))).filter(|(_, e)| e.has(KProp::Writing));
                match given.or_else(|| reachable(x).into_iter().find(|(id, e)| e.has(KProp::Writing) && Some(*id) != f.patient.as_ref())) {
                    Some((id, _)) => {
                        v.bind.insert(Role::Instrument, id.clone());
                        None
                    }
                    None => Some((KReason::NoTool, false)),
                }
            }
            N::SurfaceWritable => {
                let given = f.destination.as_ref().and_then(|d| x.entities.get(d).map(|e| (d, e))).filter(|(_, e)| e.has(KProp::Writable) && !e.written);
                let found = given.or_else(|| reachable(x).into_iter().find(|(id, e)| e.has(KProp::Writable) && !e.written && !e.is_text() && Some(*id) != f.patient.as_ref() && v.bind.get(&Role::Instrument) != Some(*id)));
                match found {
                    Some((id, _)) => {
                        v.bind.insert(Role::Destination, id.clone());
                        None
                    }
                    None => Some((KReason::NoMaterial, false)),
                }
            }
            N::MarkTool => None, // judged together with SurfaceMark (mark_pair)
            N::SurfaceMark => mark_pair(f, x, &mut v),
            N::Group => pat.is_some_and(|(_, e)| e.count.unwrap_or(1) < 1).then_some((KReason::NotGroup, false)),
            N::LiftPatient => {
                if let Some((id, _)) = reachable(x).into_iter().find(|(_, e)| e.has(KProp::Scales)) {
                    v.bind.insert(Role::Instrument, id.clone());
                    None
                } else {
                    // An unknown mass says nothing about the strength needed: it is the gap of `data_gap`.
                    pat.and_then(|(_, e)| e.mass_kg).is_some_and(|kg| kg > x.body.lift_kg.unwrap_or(f64::INFINITY)).then_some((KReason::Weak, true))
                }
            }
            N::Measurable => {
                if pat.is_some_and(|(_, e)| e.size_m.is_none() && e.dist_m.is_none()) {
                    Some((KReason::CannotMeasure, true))
                } else {
                    if let Some((id, _)) = reachable(x).into_iter().find(|(_, e)| e.has(KProp::Ruler)) {
                        v.bind.insert(Role::Instrument, id.clone());
                    }
                    None
                }
            }
            N::PlacesKnown => x.mind.places.is_empty().then_some((KReason::NothingKnown, true)),
            N::TracesHere => traces_here(f, x).is_empty().then_some((KReason::NoTraces, true)),
            N::Outdoor => x.place.indoors.then_some((KReason::Indoors, false)),
            N::Sky => x.sky.as_ref().is_some_and(|s| !s.sun && !s.stars).then_some((KReason::NoSky, true)),
            N::TeacherOrText => {
                let teacher = x.recipient.as_ref().is_some_and(|r| r.present && r.seen);
                let text = pat.is_some_and(|(_, e)| e.is_text()) && x.literacy().flatten().unwrap_or(0) >= 2;
                (!teacher && !text).then_some((KReason::NoTeacher, false))
            }
            N::SkillTopic => match f.topic_skill() {
                None => Some((KReason::WhatSkill, false)),
                Some(s) if x.species.beast && !BEAST_SKILLS.contains(&s) => Some((KReason::SpeciesCannot, false)),
                _ => None,
            },
            N::TwoLangs => {
                let (src, dst) = langs_of(f, x);
                let mine = |l: &str| x.mind.level(l).is_some();
                let theirs = |l: &str| x.recipient.as_ref().is_none_or(|r| r.native == l || r.langs.iter().any(|(k, _)| k == l));
                (!(mine(&src) && mine(&dst) && theirs(&dst))).then_some((KReason::Foreign, true))
            }
            N::SayOrText => (x.recipient.is_none() && f.topic.is_none() && !pat.is_some_and(|(_, e)| e.is_text())).then_some((KReason::NoWords, false)),
        };
        if let Some((reason, attempt)) = r {
            return KVerdict::no(reason, attempt);
        }
    }
    // Custom qualifications (not law).
    if let Some((id, e)) = pat {
        if let Some(o) = e.owner.filter(|o| *o != f.actor && !e.mine) {
            if matches!(f.cls, KCls::ReadAloud | KCls::CopyText | KCls::Translate) {
                v.quals.push(CustomQual::PrivateText { owner: o, item: id.clone() });
            }
        }
    }
    if let Some(MarkSurface::Thing(id, _)) = &v.surface {
        if let Some(e) = x.entities.get(id) {
            if let Some(o) = e.owner.filter(|o| *o != f.actor && !e.mine) {
                v.quals.push(CustomQual::MarkOnOther { owner: o, item: id.clone() });
            }
        }
    }
    v
}

fn mark_pair(f: &KFrame, x: &KFacts, v: &mut KVerdict) -> Option<(KReason, bool)> {
    // Surface: the given patient (reachable or a wall), else a found writable/notchable thing, else the place.
    let given = f.patient.as_ref().and_then(|p| x.entities.get(p).map(|e| (p, e))).filter(|(_, e)| (e.reach || e.held || e.has(KProp::Wall)) && surface_of(e).is_some());
    let surface = match given {
        Some((id, e)) => surface_of(e).map(|k| MarkSurface::Thing(id.clone(), k)),
        None => reachable(x)
            .into_iter()
            .find(|(_, e)| e.has(KProp::Writable) || e.has(KProp::Notchable))
            .and_then(|(id, e)| surface_of(e).map(|k| MarkSurface::Thing(id.clone(), k)))
            .or_else(|| [SurfaceKind::Ground, SurfaceKind::Sand, SurfaceKind::Snow, SurfaceKind::Wall].into_iter().find(|s| x.place.surfaces.contains(s)).map(MarkSurface::Place)),
    };
    let Some(surface) = surface else { return Some((KReason::NoMaterial, false)) };
    let k = surface.kind();
    let finger = matches!(k, SurfaceKind::Ground | SurfaceKind::Sand | SurfaceKind::Snow);
    let surf_id = match &surface {
        MarkSurface::Thing(id, _) => Some(id.clone()),
        MarkSurface::Place(_) => None,
    };
    let tool = f
        .instrument
        .as_ref()
        .and_then(|i| x.entities.get(i).map(|e| (i, e)))
        .filter(|(_, e)| tool_fits(k, e) && (e.has(KProp::Writing) || e.has(KProp::Sharp)))
        .or_else(|| reachable(x).into_iter().find(|(id, e)| Some(*id) != surf_id.as_ref() && (e.has(KProp::Writing) || e.has(KProp::Sharp)) && tool_fits(k, e)));
    match tool {
        Some((id, _)) => {
            v.bind.insert(Role::Instrument, id.clone());
        }
        None if finger => {}
        None => return Some((KReason::NoTool, false)),
    }
    if let Some(id) = &surf_id {
        v.bind.insert(Role::Destination, id.clone());
    }
    v.surface = Some(surface);
    None
}

fn traces_here<'a>(f: &KFrame, x: &'a KFacts) -> Vec<&'a TraceFact> {
    let mut t: Vec<&TraceFact> = x.traces.iter().filter(|t| f.patient.is_none() || t.on.as_ref() == f.patient.as_ref() || f.patient.as_ref().is_some_and(|p| p.fact_word() == t.id)).collect();
    t.sort_by(|a, b| a.age_min.total_cmp(&b.age_min).then_with(|| a.id.cmp(&b.id)));
    t
}

/// Source and destination languages of a translation.
fn langs_of(f: &KFrame, x: &KFacts) -> (String, String) {
    let text_lang = f.patient.as_ref().and_then(|p| x.entities.get(p)).and_then(|e| e.lang.clone());
    let rec_native = x.recipient.as_ref().map(|r| r.native.clone());
    match text_lang {
        Some(l) => (l, rec_native.unwrap_or_else(|| x.mind.native.clone())),
        None => (x.mind.native.clone(), rec_native.unwrap_or_else(|| x.mind.native.clone())),
    }
}

// ---------------------------------------------------------------------------------------------
// Check spec and cost (s13 5.3.2, 5.3.3)
// ---------------------------------------------------------------------------------------------

/// Check spec of a judged frame.
pub fn check_spec(f: &KFrame, x: &KFacts, v: &KVerdict) -> Option<CheckSpec> {
    let c = class(f.cls);
    let (skill, d) = match c.check {
        KCheck::None | KCheck::Delegate => return None,
        KCheck::Skill(s, d) => (s, d),
        KCheck::Topic(d) => (f.topic_skill()?, d),
    };
    let mut m = 0;
    let pat = f.patient.as_ref().and_then(|p| x.entities.get(p));
    let dark = x.place.lux_ok == Some(false);
    if dark && matches!(f.cls, KCls::Observe | KCls::StudyThing | KCls::Count | KCls::DrawMap | KCls::DrawPicture | KCls::Verify | KCls::Measure) {
        m += DARK_MOD;
    }
    if f.cls == KCls::Count {
        let n = pat.and_then(|e| e.count).unwrap_or(1);
        if n > COUNT_VERY_HARD_AT {
            m += COUNT_VERY_HARD_MOD;
        } else if n > COUNT_HARD_AT {
            m += COUNT_HARD_MOD;
        }
        if pat.is_some_and(|e| e.moving) {
            m += MOVING_MOD;
        }
    }
    if matches!(f.cls, KCls::Measure | KCls::Weigh) {
        m += if v.bind.contains_key(&Role::Instrument) { TOOL_BONUS } else { NO_TOOL_MOD };
    }
    if f.cls == KCls::StudyTrace {
        if let Some(t) = traces_here(f, x).first() {
            if t.fade_min > 0.0 && t.age_min / t.fade_min > TRACE_OLD {
                m += TRACE_OLD_MOD;
            }
        }
        if x.species.nose {
            m += NOSE_MOD;
        } else if dark {
            m += DARK_MOD;
        }
    }
    if matches!(f.cls, KCls::Orient | KCls::Forecast | KCls::TimeBySky) {
        let cloud = x.sky.as_ref().map_or(0.0, |s| s.cloud.clamp(0.0, 1.0));
        m += we_core::math::round_half_even(CLOUD_MOD * cloud) as i32;
    }
    if f.cls == KCls::Translate {
        let (src, dst) = langs_of(f, x);
        let worst = [src, dst].iter().filter_map(|l| x.mind.level(l)).map(lang_mod).min().unwrap_or(-40);
        m += worst;
    }
    if f.cls == KCls::Reckon && x.literacy().flatten().unwrap_or(0) >= 2 {
        m += LITERACY_RECKON_MOD;
    }
    if f.cls == KCls::Learn && x.recipient.as_ref().is_none_or(|r| !r.present) {
        m += RARE_SKILL_MOD;
    }
    Some(CheckSpec { skill, difficulty: d, modifier: m, versus: None, opponent: None })
}

/// Cost of a frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KCost {
    pub seconds: f64,
    pub met: Met,
    pub process: bool,
}

pub fn cost(f: &KFrame, x: &KFacts) -> KCost {
    let c = class(f.cls);
    let handy = c.needs.iter().any(|n| matches!(n, KNeed::Hands | KNeed::Fine));
    let mut pace = if x.body.tempo.is_finite() && x.body.tempo > 0.0 { x.body.tempo } else { 1.0 };
    if handy {
        if x.body.cold_hands {
            pace *= COLD_HANDS_PACE;
        }
        if x.body.hurt_hands {
            pace *= HURT_HANDS_PACE;
        }
    }
    let pace = pace.max(MIN_PACE);
    let pat = f.patient.as_ref().and_then(|p| x.entities.get(p));
    let work = match c.unit {
        KUnit::Fixed => c.work_s,
        KUnit::Text => {
            let chars = pat.and_then(|e| e.chars).map(f64::from).or_else(|| f.topic.as_ref().map(|t| t.chars().count() as f64)).unwrap_or(0.0);
            c.work_s * (chars / TEXT_UNIT_CHARS).max(1.0)
        }
        KUnit::Count => c.work_s * f64::from(pat.and_then(|e| e.count).unwrap_or(1).max(1)),
        KUnit::Session => f.amount_s.unwrap_or(c.work_s).clamp(SESSION_MIN_S, SESSION_MAX_S),
    };
    let seconds = r2(work / pace);
    KCost { seconds, met: met_of(&c, f.topic_skill()), process: seconds > x.step_s }
}

// ---------------------------------------------------------------------------------------------
// Grades and buckets (s13 5.3.4, 5.3.5)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Grade of a knowing act.
    KGrade { Ok => "ok", Rough => "rough", Wrong => "wrong", Fumble => "fumble", Partial => "partial" });

/// grade(degree, fraction).
pub fn grade(degree: Option<i8>, fraction: f64) -> KGrade {
    let g = match degree {
        None => KGrade::Ok,
        Some(d) if d >= 1 => KGrade::Ok,
        Some(-1) => KGrade::Rough,
        Some(-2) => KGrade::Wrong,
        Some(_) => KGrade::Fumble,
    };
    if fraction < 1.0 && g != KGrade::Fumble {
        if fraction < HALF_DONE {
            return KGrade::Partial;
        }
        return match g {
            KGrade::Ok => KGrade::Rough,
            KGrade::Rough => KGrade::Wrong,
            other => other,
        };
    }
    g
}

keyed_enum!(
    /// The fixed ordinal scales of estimates.
    Scale { Count => "count", Length => "length", LengthFine => "length_fine", Mass => "mass", MassFine => "mass_fine",
        DayParts => "day_parts", Compass => "compass", Trend => "trend", Freshness => "freshness", WeightHand => "weight_hand",
        WeightScales => "weight_scales" });

impl Scale {
    /// Upper bounds of the buckets (the last is open).
    pub fn bounds(self) -> &'static [f64] {
        const INF: f64 = f64::INFINITY;
        match self {
            Scale::Count => &[1.0, 2.0, 4.0, 6.0, 12.0, 30.0, 70.0, 150.0, 600.0, INF],
            Scale::Length => &[0.05, 0.2, 0.5, 1.0, 2.0, 6.0, 20.0, 80.0, 300.0, 1500.0, INF],
            Scale::LengthFine => &[0.01, 0.03, 0.05, 0.1, 0.2, 0.35, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0, 6.0, 12.0, 20.0, 50.0, 100.0, 300.0, 1500.0, INF],
            Scale::Mass => &[0.05, 0.5, 2.0, 10.0, 30.0, 80.0, INF],
            Scale::MassFine => &[0.01, 0.05, 0.15, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 30.0, 50.0, 80.0, INF],
            Scale::DayParts => &[0.0625, 0.1875, 0.27, 0.42, 0.54, 0.70, 0.80, 0.90, INF],
            Scale::Compass => &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
            Scale::Trend => &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0],
            Scale::Freshness => &[TRACE_FRESH, TRACE_OLD, INF],
            // things_exchange weight bands (s13 6.2): hand-felt and with scales.
            Scale::WeightHand => &[0.05, 0.5, 3.0, 15.0, 40.0, INF],
            Scale::WeightScales => &[0.02, 0.2, 1.0, 5.0, 20.0, INF],
        }
    }
    /// Ring scales wrap around (compass, trend).
    pub fn ring(self) -> bool {
        matches!(self, Scale::Compass | Scale::Trend)
    }
}

/// Bucket index of a value, moved by the error shift (clamped, or wrapped on rings).
pub fn bucket(scale: Scale, value: f64, shift: i32) -> u8 {
    let b = scale.bounds();
    let n = b.len() as i32;
    let i = if scale.ring() { (value.round() as i32).rem_euclid(n) } else { b.iter().position(|ub| value <= *ub).unwrap_or(b.len() - 1) as i32 };
    let j = if scale.ring() { (i + shift).rem_euclid(n) } else { (i + shift).clamp(0, n - 1) };
    j as u8
}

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

/// Error direction of a wrong result: from the keyed dice (fixes PY bug 8: no systematic +1).
pub fn shift_of(g: KGrade, phys: &dyn Physics, roll: &RollCtx) -> i32 {
    if g != KGrade::Wrong {
        return 0;
    }
    if phys.die(&roll.key("shift"), 2) == 1 {
        -1
    } else {
        1
    }
}

// ---------------------------------------------------------------------------------------------
// Outcome (s13 5.3.6)
// ---------------------------------------------------------------------------------------------

/// Freshness bucket of a trace.
pub fn freshness(age: f64, fade: f64) -> u8 {
    if fade <= 0.0 {
        return 0;
    }
    bucket(Scale::Freshness, age / fade, 0)
}

/// Outcome of a judged knowledge act with degree, done fraction and error shift.
pub fn outcome(f: &KFrame, x: &KFacts, v: &KVerdict, degree: Option<i8>, fraction: f64, shift: i32) -> Outcome {
    let c = class(f.cls);
    let g = grade(degree, fraction);
    let okish = matches!(g, KGrade::Ok | KGrade::Rough | KGrade::Wrong);
    let me = f.actor;
    let k = cost(f, x);
    let mut eff = vec![SocEffect::Time { who: me, seconds: r2(k.seconds * fraction.clamp(0.0, 1.0)) }];
    let mut traces = Vec::new();
    let pat = f.patient.as_ref().and_then(|p| x.entities.get(p).map(|e| (p, e)));
    let est = |scale: Scale, value: f64, src: MemorySource| Estimate { scale, bucket: bucket(scale, value, shift), sure: g, source: src, exact: None };
    let known = |key: String, vs: Vals| SocEffect::Known { who: me, key, vals: vs };
    if x.species.beast {
        eff.push(known(format!("beast.{}", g.key()), Vals::new()));
    }
    let keep = match g {
        KGrade::Ok => 1.0,
        KGrade::Rough => COPY_KEEP_ROUGH,
        KGrade::Wrong => COPY_KEEP_WRONG,
        KGrade::Partial => fraction,
        KGrade::Fumble => 0.0,
    };
    match f.cls {
        KCls::CopyText => {
            let dest = v.bind.get(&Role::Destination).cloned();
            if g == KGrade::Fumble {
                if let Some(d) = dest {
                    eff.push(SocEffect::State { who: d, key: "spoiled".into(), on: true, vals: Vals::new() });
                }
            } else {
                let mut vs = vals(vec![("keep", Val::Num(keep))]);
                if let Some((id, e)) = pat {
                    vs.insert("from".into(), Val::Ent(id.clone()));
                    if let Some(s) = &e.spec {
                        vs.insert("spec".into(), Val::Text(s.clone()));
                    }
                    if let Some(l) = &e.lang {
                        vs.insert("lang".into(), Val::Text(l.clone()));
                    }
                }
                eff.push(SocEffect::Made { by: me, spec: "text".into(), on: dest.clone(), vals: vs });
                if let Some(d) = dest {
                    eff.push(SocEffect::State { who: d, key: "written".into(), on: true, vals: Vals::new() });
                }
            }
        }
        KCls::ReadAloud => {
            if g != KGrade::Fumble {
                let key = pat.map_or("text".to_string(), |(id, _)| format!("text:{}", id.fact_word()));
                let sure = vals(vec![("grade", Val::Text(if g == KGrade::Ok { "ok".into() } else { "rough".into() }))]);
                // The hearers have it from the reader.
                let mut told = sure.clone();
                told.insert(TOLD_BY.into(), Val::Ent(Ent::Actor(me)));
                for h in x.recipient.iter().chain(x.audience.iter()) {
                    if h.hears.is_none_or(|l| l == HearLevel::Words) {
                        eff.push(SocEffect::Known { who: h.id, key: key.clone(), vals: told.clone() });
                    }
                }
                eff.push(known(key, sure));
            }
        }
        KCls::DrawSign | KCls::DrawMap | KCls::DrawPicture => {
            let surface = v.surface.clone();
            if g == KGrade::Fumble {
                if let Some(MarkSurface::Thing(id, _)) = &surface {
                    eff.push(SocEffect::State { who: id.clone(), key: "spoiled".into(), on: true, vals: Vals::new() });
                }
            } else if g != KGrade::Partial {
                let mut places: Vec<PlaceId> = x.mind.places.iter().copied().take(MAP_PLACES_MAX).collect();
                let n = places.len();
                let kept = match g {
                    KGrade::Ok => n,
                    KGrade::Rough => (2 * n).div_ceil(3),
                    _ => n.div_ceil(2),
                };
                places.truncate(kept);
                let mut vs = vals(vec![("quality", Val::Text(g.key().into())), ("kind", Val::Text(c.mark.unwrap_or("mark").into()))]);
                if let Some(t) = &f.topic {
                    vs.insert("meaning".into(), Val::Text(t.clone()));
                }
                if f.cls == KCls::DrawMap {
                    vs.insert("places".into(), Val::Ents(places.iter().map(|p| Ent::Place(*p)).collect()));
                    vs.insert("wrong".into(), Val::Bool(g == KGrade::Wrong));
                }
                let on = match &surface {
                    Some(MarkSurface::Thing(id, _)) => Some(id.clone()),
                    _ => None,
                };
                eff.push(SocEffect::Made { by: me, spec: c.mark.unwrap_or("mark").into(), on: on.clone(), vals: vs });
                if let Some(id) = &on {
                    eff.push(SocEffect::State { who: id.clone(), key: "marked".into(), on: true, vals: Vals::new() });
                }
                let fade = surface.as_ref().map_or(TRACE_DEFAULT_FADE_MIN, |s| fade_mark_min(s.kind()));
                traces.push(Trace { place: x.place.id, kind: c.mark.unwrap_or("mark").into(), on, by: me, fade_min: fade, strength: 1.0, meaning: f.topic.clone() });
            }
        }
        KCls::Count => {
            if okish {
                if let Some((id, e)) = pat {
                    let n = e.count.unwrap_or(1);
                    let mut es = est(Scale::Count, f64::from(n), MemorySource::Seen);
                    let exact = ((g == KGrade::Ok && degree.is_none_or(|d| d >= 2) && n <= COUNT_EXACT_MAX) || n <= 3) && shift == 0;
                    if exact {
                        es.exact = Some(n);
                    }
                    eff.push(SocEffect::Estimate { who: me, about: format!("count:{}", id.fact_word()), est: es });
                }
            }
        }
        KCls::Reckon => {
            if okish {
                eff.push(SocEffect::Known { who: me, key: format!("reckon:{}", f.topic.clone().unwrap_or_default()), vals: vals(vec![("source", Val::Text("inferred".into())), ("grade", Val::Text(g.key().into())), ("shift", Val::Int(i64::from(shift)))]) });
            }
        }
        KCls::Measure => {
            if okish {
                if let Some((id, e)) = pat {
                    let fine = v.bind.contains_key(&Role::Instrument);
                    let m = e.size_m.or(e.dist_m).unwrap_or(0.0);
                    eff.push(SocEffect::Estimate { who: me, about: format!("length:{}", id.fact_word()), est: est(if fine { Scale::LengthFine } else { Scale::Length }, m, MemorySource::Seen) });
                }
            }
        }
        KCls::Weigh => {
            if okish {
                // Without a mass there is nothing to estimate: `run` answers the gap before the roll.
                if let Some((id, kg)) = pat.and_then(|(id, e)| e.mass_kg.map(|kg| (id, kg))) {
                    let fine = v.bind.contains_key(&Role::Instrument);
                    eff.push(SocEffect::Estimate { who: me, about: format!("mass:{}", id.fact_word()), est: est(if fine { Scale::MassFine } else { Scale::Mass }, kg, MemorySource::Seen) });
                }
            }
        }
        KCls::TallyDays => {
            let memory = f.manner.as_deref() == Some("memory");
            match &x.mind.tally {
                None => {
                    eff.push(SocEffect::State { who: Ent::Actor(me), key: "tally".into(), on: true, vals: vals(vec![("notches", Val::Int(1))]) });
                }
                Some(_) if g == KGrade::Fumble => eff.push(SocEffect::State { who: Ent::Actor(me), key: "tally".into(), on: false, vals: Vals::new() }),
                Some(t) => {
                    let add = (1 + if g == KGrade::Wrong { shift } else { 0 }).max(0);
                    let notches = t.notches + add as u32;
                    eff.push(SocEffect::State { who: Ent::Actor(me), key: "tally".into(), on: true, vals: vals(vec![("notches", Val::Int(i64::from(notches)))]) });
                    let mut es = est(Scale::Count, f64::from(notches), MemorySource::Seen);
                    es.bucket = bucket(Scale::Count, f64::from(notches), 0);
                    es.exact = Some(notches);
                    eff.push(SocEffect::Estimate { who: me, about: "tally_days".into(), est: es });
                }
            }
            if !memory && g != KGrade::Fumble {
                let on = v.surface.as_ref().and_then(|s| if let MarkSurface::Thing(id, _) = s { Some(id.clone()) } else { None }).or_else(|| x.mind.tally.as_ref().and_then(|t| t.on.clone()));
                traces.push(Trace { place: x.place.id, kind: "notch".into(), on, by: me, fade_min: fade_mark_min(SurfaceKind::Wood), strength: 0.5, meaning: Some("tally".into()) });
            }
        }
        KCls::Observe => {
            if g != KGrade::Partial {
                let att = match g {
                    KGrade::Ok => 1.5,
                    KGrade::Rough => 1.0,
                    KGrade::Wrong => 0.6,
                    _ => 0.25,
                };
                eff.push(SocEffect::Perceive { who: me, attention: att });
                if matches!(g, KGrade::Ok | KGrade::Rough) {
                    if let Some((id, e)) = pat {
                        let mut vs = vals(vec![("props", Val::Text(e.props.iter().map(|p| p.key()).collect::<Vec<_>>().join(",")))]);
                        if let Some(s) = &e.state {
                            vs.insert("state".into(), Val::Text(s.clone()));
                        }
                        eff.push(known(format!("props:{}", id.fact_word()), vs));
                    }
                }
            }
        }
        KCls::Memorize => {
            if (x.mind.recent.unwrap_or(0) > 0 || pat.is_some()) && matches!(g, KGrade::Ok | KGrade::Rough) {
                eff.push(SocEffect::Rehearse { who: me, scope: "scene".into(), share: if g == KGrade::Ok { 1.0 } else { 0.5 } });
            }
        }
        KCls::Recall => {
            if x.mind.recall_hits.unwrap_or(1) > 0 && matches!(g, KGrade::Ok | KGrade::Rough) {
                eff.push(SocEffect::Rehearse { who: me, scope: format!("topic:{}", f.topic.clone().unwrap_or_default()), share: if g == KGrade::Ok { 1.0 } else { 0.5 } });
            }
        }
        KCls::StudyThing | KCls::Verify => {
            if matches!(g, KGrade::Ok | KGrade::Rough) {
                if let Some((id, e)) = pat {
                    let n = if g == KGrade::Ok { 3 } else { 1 };
                    let props: Vec<&str> = e.props.iter().map(|p| p.key()).take(n).collect();
                    let mut vs = vals(vec![("props", Val::Text(props.join(",")))]);
                    if f.cls == KCls::Verify {
                        if let Some(s) = &e.state {
                            vs.insert("state".into(), Val::Text(s.clone()));
                        }
                        if let Some(cn) = e.count {
                            vs.insert("count".into(), Val::Int(i64::from(cn)));
                        }
                    }
                    eff.push(known(format!("props:{}", id.fact_word()), vs));
                    for m in &e.marks {
                        let mut mv = vals(vec![("kind", Val::Text(m.kind.clone()))]);
                        if let Some(me_) = &m.meaning {
                            mv.insert("meaning".into(), Val::Text(me_.clone()));
                        }
                        if !m.places.is_empty() {
                            mv.insert("places".into(), Val::Ents(m.places.iter().map(|p| Ent::Place(*p)).collect()));
                        }
                        eff.push(known(format!("mark:{}", id.fact_word()), mv));
                    }
                }
            }
        }
        KCls::StudyTrace => {
            if matches!(g, KGrade::Ok | KGrade::Rough) {
                if let Some(t) = traces_here(f, x).first() {
                    let mut vs = vals(vec![("kind", Val::Text(t.kind.clone()))]);
                    if g == KGrade::Ok {
                        vs.insert("freshness".into(), Val::Int(i64::from(freshness(t.age_min, t.fade_min))));
                        vs.insert(
                            "who".into(),
                            Val::Text(
                                match t.by_kind {
                                    ByKind::Person => "person",
                                    ByKind::Beast => "beast",
                                    ByKind::SelfMade => "self",
                                }
                                .into(),
                            ),
                        );
                        vs.insert("by".into(), Val::Ent(Ent::Actor(t.by)));
                        if let Some(m) = &t.meaning {
                            vs.insert("meaning".into(), Val::Text(m.clone()));
                        }
                        if !t.places.is_empty() {
                            vs.insert("places".into(), Val::Ents(t.places.iter().map(|p| Ent::Place(*p)).collect()));
                        }
                    }
                    eff.push(known(format!("trace:{}", t.id), vs));
                }
            }
        }
        KCls::Learn => {
            let s = f.topic_skill();
            let mine = s.and_then(|s| x.skills.get(&s).copied()).unwrap_or(0);
            let teacher = x.recipient.as_ref().filter(|r| r.present).and_then(|r| s.and_then(|s| r.skills.get(&s).copied()));
            let weak = teacher.is_some_and(|t| t <= mine.saturating_add(TEACHER_GAP));
            if g == KGrade::Ok && !weak {
                if let Some(s) = s {
                    eff.push(SocEffect::SkillMark { who: me, skill: s, marks: 1 });
                    eff.push(known(format!("learned:{}", f.topic.clone().unwrap_or_default()), Vals::new()));
                }
            } else if weak {
                eff.push(known("learn.nothing".into(), Vals::new()));
            }
        }
        KCls::Practice => {
            if let Some(s) = f.topic_skill() {
                eff.push(SocEffect::SkillUsed { who: me, skill: s });
                if g == KGrade::Ok {
                    eff.push(SocEffect::SkillMark { who: me, skill: s, marks: 1 });
                }
                if g == KGrade::Fumble && matches!(skill_met(s), Met::Fight | Met::Walk | Met::Dig) {
                    eff.push(SocEffect::Wound { who: Ent::Actor(me), wound: WoundFx { part: None, kind: we_contracts::scales::WoundKind::Crush, severity: 1, bleed_ml_min: 0.0, cause: "strain".into() } });
                }
            }
        }
        KCls::Translate => {
            if okish {
                let about = pat.map_or(format!("said:{me}"), |(id, _)| format!("text:{}", id.fact_word()));
                for h in x.recipient.iter().chain(x.audience.iter()) {
                    eff.push(SocEffect::Known { who: h.id, key: about.clone(), vals: vals(vec![("distorted", Val::Bool(g == KGrade::Wrong)), (TOLD_BY, Val::Ent(Ent::Actor(me)))]) });
                }
            }
        }
        KCls::Orient => {
            if okish {
                eff.push(known("orient".into(), vals(vec![("grade", Val::Text(g.key().into()))])));
                if let Some(to) = &f.destination {
                    if let Some(dd) = x.truth.dest_dir {
                        eff.push(SocEffect::Estimate { who: me, about: format!("dir:{}", to.fact_word()), est: est(Scale::Compass, f64::from(dd), MemorySource::Inferred) });
                    }
                }
            }
        }
        KCls::Forecast => {
            if okish {
                let i = Trend::ALL.iter().position(|t| *t == x.truth.forecast).unwrap_or(0);
                eff.push(SocEffect::Estimate { who: me, about: format!("forecast:{FORECAST_H}h"), est: est(Scale::Trend, i as f64, MemorySource::Inferred) });
            }
        }
        KCls::TimeBySky => {
            if okish {
                eff.push(SocEffect::Estimate { who: me, about: "time_of_day".into(), est: est(Scale::DayParts, x.truth.day_frac, MemorySource::Seen) });
            }
        }
        KCls::Read | KCls::Write | KCls::Teach | KCls::TestSelf => {}
    }
    if let Some(s) = check_spec(f, x, v).map(|s| s.skill) {
        if f.cls != KCls::Practice {
            eff.push(SocEffect::SkillUsed { who: me, skill: s });
        }
    }
    let process = k.process.then(|| ProcessState { cls: format!("{FAMILY}.{}", f.cls.key()), actor: me, target: f.patient.clone(), seconds: k.seconds, done_m: 0.0, total_m: 0.0, finished: fraction >= 1.0, passive: false });
    Outcome { result: g.key().to_string(), effects: eff, traces, law: Vec::new(), signature: Signature { sight: Some(SightKind::Figure), ..Signature::default() }, process, gaps: Vec::new(), seconds: k.seconds }
}

/// The forecast trend of an estimate bucket.
pub fn trend_of(b: u8) -> Trend {
    Trend::ALL[usize::from(b) % Trend::ALL.len()]
}

/// The physical value a judged frame needs and its facts do not carry (s13 1 invariant 7). Measure has
/// a refusal of its own (`KNeed::Measurable`).
fn data_gap(f: &KFrame, x: &KFacts) -> Option<Gap> {
    let e = f.patient.as_ref().and_then(|p| x.entities.get(p))?;
    (f.cls == KCls::Weigh && e.mass_kg.is_none()).then(|| Gap::new("mass", &["mass_kg"]))
}

/// The act did nothing, because a value is missing.
fn gapped(g: Gap) -> Outcome {
    Outcome { result: "gap".into(), gaps: vec![g], ..Outcome::default() }
}

/// Full pipeline: judge, roll through physics, outcome.
pub fn run(f: &KFrame, x: &KFacts, phys: &dyn Physics, roll: &RollCtx, fraction: f64) -> Result<(KVerdict, Outcome), Refusal<KReason>> {
    let v = judge(f, x);
    if let Some(r) = &v.refusal {
        return Err(r.clone());
    }
    if v.delegate.is_some() {
        return Ok((v, Outcome { result: "delegate".into(), ..Outcome::default() }));
    }
    if let Some(g) = data_gap(f, x) {
        return Ok((v, gapped(g)));
    }
    let degree = match check_spec(f, x, &v) {
        None => None,
        // s13 invariant 7: a missing skill sheet is a Gap, never a guessed roll.
        Some(s) => match phys.check(f.actor, &s, &roll.key("check")) {
            Some(d) => Some(d.value()),
            None => return Ok((v, gapped(Gap::new("sheet", &["skill"])))),
        },
    };
    let shift = shift_of(grade(degree, fraction), phys, roll);
    let o = outcome(f, x, &v, degree, fraction, shift);
    Ok((v, o))
}

/// Action menu.
pub fn offer(x: &KFacts) -> Vec<OfferRow> {
    let mut rows = Vec::new();
    let me = x.actor;
    let mut try_row = |cls: KCls, f: KFrame, target: Option<Ent>, score: i32| {
        if judge(&f, x).ok() && data_gap(&f, x).is_none() {
            rows.push(OfferRow { cls: format!("{FAMILY}.{}", cls.key()), target, score });
        }
    };
    for (id, e) in &x.entities {
        if !e.seen {
            continue;
        }
        if e.is_text() {
            try_row(KCls::ReadAloud, KFrame::new(KCls::ReadAloud, me).patient(id.clone()), Some(id.clone()), 2);
            try_row(KCls::CopyText, KFrame::new(KCls::CopyText, me).patient(id.clone()), Some(id.clone()), 1);
        }
        if e.kind == KKind::Group || e.count.unwrap_or(0) > 1 {
            try_row(KCls::Count, KFrame::new(KCls::Count, me).patient(id.clone()), Some(id.clone()), 2);
        }
        if e.kind == KKind::Thing && (e.reach || e.held) {
            try_row(KCls::StudyThing, KFrame::new(KCls::StudyThing, me).patient(id.clone()), Some(id.clone()), 1);
            if e.held {
                try_row(KCls::Weigh, KFrame::new(KCls::Weigh, me).patient(id.clone()), Some(id.clone()), 1);
            }
        }
        if surface_of(e).is_some() && (e.reach || e.held || e.has(KProp::Wall)) {
            try_row(KCls::DrawSign, KFrame::new(KCls::DrawSign, me).patient(id.clone()), Some(id.clone()), 1);
        }
    }
    if !x.traces.is_empty() {
        try_row(KCls::StudyTrace, KFrame::new(KCls::StudyTrace, me), None, 3);
    }
    if !x.place.indoors {
        try_row(KCls::Orient, KFrame::new(KCls::Orient, me), None, 1);
        try_row(KCls::TimeBySky, KFrame::new(KCls::TimeBySky, me), None, 1);
        try_row(KCls::Forecast, KFrame::new(KCls::Forecast, me), None, 1);
    }
    try_row(KCls::Observe, KFrame::new(KCls::Observe, me), None, 1);
    try_row(KCls::TallyDays, KFrame::new(KCls::TallyDays, me), None, 0);
    if let Some(r) = &x.recipient {
        for s in r.skills.keys() {
            if let Some(n) = s.builtin_name() {
                let mut f = KFrame::new(KCls::Learn, me).topic(n);
                f.recipient = Some(r.id);
                try_row(KCls::Learn, f, Some(Ent::Actor(r.id)), 2);
            }
        }
    }
    for (s, lvl) in &x.skills {
        if *lvl > 0 {
            if let Some(n) = s.builtin_name() {
                try_row(KCls::Practice, KFrame::new(KCls::Practice, me).topic(n), None, 1);
            }
        }
    }
    sort_offers(&mut rows);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::control::has_id_text;
    use we_contracts::keys::TraceId;
    use we_core::id::{ItemId, PersonId};
    use we_core::scale::Degree;

    const ME: ActorId = ActorId::Person(PersonId(1));

    fn it(n: u64) -> Ent {
        Ent::Item(ItemId(n))
    }
    fn rc(cls: KCls) -> RollCtx {
        RollCtx::new(FAMILY, cls.key(), ME, None, 1000, 7)
    }
    /// Run a frame with a full success.
    fn done(f: &KFrame, x: &KFacts) -> Outcome {
        run(f, x, &FixedPhysics::degree(Degree::Success), &rc(f.cls), 1.0).expect("not refused").1
    }
    fn estimates(o: &Outcome) -> Vec<(&str, u8)> {
        o.effects.iter().filter_map(|e| if let SocEffect::Estimate { about, est, .. } = e { Some((about.as_str(), est.bucket)) } else { None }).collect()
    }
    fn paw(id: String, age_min: f64) -> TraceFact {
        TraceFact { id, kind: "paw".into(), by: ActorId::Person(PersonId(5)), by_kind: ByKind::Beast, age_min, fade_min: 600.0, meaning: None, places: Vec::new(), on: None }
    }

    #[test]
    fn weighing_a_thing_of_unknown_mass_is_a_gap_without_an_estimate() {
        let f = KFrame::new(KCls::Weigh, ME).patient(it(7));
        let mut boulder = KEnt::thing();
        boulder.held = true;
        let offered = |x: &KFacts| offer(x).iter().any(|r| r.cls == "knowledge.weigh" && r.target == Some(it(7)));
        let bare = KFacts::human(ME).with(it(7), boulder.clone());
        let scales = bare.clone().with(it(8), KEnt::thing().prop(KProp::Scales));
        for x in [&bare, &scales] {
            let o = done(&f, x);
            assert_eq!(o.result, "gap");
            assert_eq!(o.gaps, vec![Gap::new("mass", &["mass_kg"])]);
            assert!(o.effects.is_empty(), "the act did nothing: {o:?}");
            assert!(!offered(x), "an act that can only be a gap is not offered");
        }
        // The missing mass is told before the roll, so a missing sheet does not hide it.
        let (_, o) = run(&f, &bare, &FixedPhysics::default(), &rc(KCls::Weigh), 1.0).expect("not refused");
        assert_eq!(o.gaps, vec![Gap::new("mass", &["mass_kg"])]);
        // A known mass gets the band of that mass.
        boulder.mass_kg = Some(20.0);
        let x = bare.with(it(7), boulder);
        let o = done(&f, &x);
        assert!(o.gaps.is_empty(), "{o:?}");
        assert_eq!(estimates(&o), [(format!("mass:{}", it(7).fact_word()).as_str(), bucket(Scale::Mass, 20.0, 0))]);
        assert!(offered(&x));
    }

    /// Every estimate key about an entity carries its id text, which an observation turns into a handle;
    /// the raw short word ("t7") would reach the controller as it is.
    #[test]
    fn estimate_keys_about_an_entity_carry_its_id_text() {
        let mut e = KEnt::thing();
        e.count = Some(5);
        e.size_m = Some(0.8);
        e.mass_kg = Some(3.0);
        let mut x = KFacts::human(ME).with(it(7), e);
        x.truth.dest_dir = Some(2);
        let mut to = KFrame::new(KCls::Orient, ME);
        to.destination = Some(it(7));
        let word = it(7).fact_word();
        for (f, head) in [
            (KFrame::new(KCls::Count, ME).patient(it(7)), "count"),
            (KFrame::new(KCls::Measure, ME).patient(it(7)), "length"),
            (KFrame::new(KCls::Weigh, ME).patient(it(7)), "mass"),
            (to, "dir"),
        ] {
            let o = done(&f, &x);
            let about: Vec<&str> = estimates(&o).into_iter().map(|(a, _)| a).collect();
            assert_eq!(about, [format!("{head}:{word}")]);
            assert!(has_id_text(about[0]), "{about:?}");
        }
    }

    /// The same for the keys of the facts that reading aloud, examining and translating leave.
    #[test]
    fn fact_keys_about_an_entity_carry_its_id_text() {
        let hearer = |n: u64| KHearer { id: ActorId::Person(PersonId(n)), present: true, seen: true, hears: None, native: "l0".into(), langs: Vec::new(), skills: BTreeMap::new() };
        let mut e = KEnt::thing().prop(KProp::Text);
        e.marks = vec![Mark { kind: "sign".into(), meaning: None, places: Vec::new() }];
        let mut x = KFacts::human(ME).with(it(7), e);
        x.recipient = Some(hearer(2));
        x.audience = vec![hearer(3)];
        let (to, by) = (ActorId::Person(PersonId(2)), ActorId::Person(PersonId(3)));
        let about = |cls: KCls| KFrame::new(cls, ME).patient(it(7));
        let word = it(7).fact_word();
        let (text, props, mark, said) = (format!("text:{word}"), format!("props:{word}"), format!("mark:{word}"), format!("said:{ME}"));
        for (f, want) in [
            (about(KCls::ReadAloud), vec![(to, &text), (by, &text), (ME, &text)]),
            (about(KCls::Observe), vec![(ME, &props)]),
            (about(KCls::StudyThing), vec![(ME, &props), (ME, &mark)]),
            (about(KCls::Verify), vec![(ME, &props), (ME, &mark)]),
            (about(KCls::Translate), vec![(to, &text), (by, &text)]),
            // Spoken words have no entity: the fact is named by the speaker.
            (KFrame::new(KCls::Translate, ME).topic("hello"), vec![(to, &said), (by, &said)]),
        ] {
            let o = done(&f, &x);
            let known: Vec<(ActorId, &String)> = o.effects.iter().filter_map(|e| if let SocEffect::Known { who, key, .. } = e { Some((*who, key)) } else { None }).collect();
            assert_eq!(known, want, "{}", f.cls.key());
            assert!(known.iter().all(|(_, k)| has_id_text(k)), "{known:?}");
        }
    }

    #[test]
    fn a_studied_trace_is_named_by_id_text_and_found_by_its_entity() {
        let mut x = KFacts::human(ME).with(it(7), KEnt::thing());
        // A fresher trace elsewhere: only the match by entity picks the older one.
        x.traces = vec![paw(TraceId(3).to_string(), 1.0), paw(it(7).fact_word(), 10.0)];
        let key = |f: &KFrame| {
            let o = done(f, &x);
            o.effects.iter().find_map(|e| if let SocEffect::Known { key, .. } = e { key.starts_with("trace:").then(|| key.clone()) } else { None }).expect("a trace fact")
        };
        let on_item = key(&KFrame::new(KCls::StudyTrace, ME).patient(it(7)));
        assert_eq!(on_item, format!("trace:{}", it(7).fact_word()));
        let newest = key(&KFrame::new(KCls::StudyTrace, ME));
        assert_eq!(newest, format!("trace:{}", TraceId(3)));
        assert!(has_id_text(&on_item) && has_id_text(&newest));
    }
}
