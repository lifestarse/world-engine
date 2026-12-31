//! Family play, art and faith (s13 8): leisure, play, sport, music, dance, storytelling, visual art and
//! ornament, adornment and religious practice (ATUS 12 socialising/leisure, 13 sport, 14 religious).
//!
//! The 73-class catalogue, the faith form space, the traces and the society table are embedded data
//! (data/paf_*.json, English keys only; the Russian prose of the reference is dropped). Faith customs are
//! procedurally generated per world faith from the we-core RNG streams (stable, seed-dependent); custom
//! makes an act known (easier, fuller result "full+custom") or strange (harder, publicly noticed), never
//! forbidden.

use crate::common::*;
use crate::violence::keyed_enum;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_acts::Prim;
use we_core::id::{ActorId, PlaceId, WorldSeed};
use we_core::rng::Stream;
use we_core::scale::{Degree, Difficulty, SkillId};

pub const FAMILY: &str = "play_art_faith";
/// Speed-up per helper (optional instrument at hand, partner when the class is easier with one) [own].
pub const FASTER: f64 = 1.5;
/// Walking speed, km/h (Compendium 17190 walking 3 mph).
pub const WALK_KMH: f64 = 4.8;
/// Walking hours per day of a pilgrimage [unverified].
pub const WALK_H_PER_DAY: f64 = 8.0;
/// Festival "soon" window, days.
pub const SOON_DAYS: f64 = 3.0;

const CLASSES_JSON: &str = include_str!("../data/paf_classes.json");
const CUSTOMS_JSON: &str = include_str!("../data/paf_customs.json");
const TRACES_JSON: &str = include_str!("../data/paf_traces.json");
const SOCIETY_JSON: &str = include_str!("../data/paf_society.json");

// ---------------------------------------------------------------------------------------------
// Data model (s13 8.1)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Species capability needed (humans have all).
    Caps { Any => "any", Hands => "hands", Legs => "legs", Voice => "voice", Speech => "speech" });

keyed_enum!(
    /// What the patient must be.
    PatientKind { None => "none", SelfOnly => "self", Other => "other", Child => "child", Beast => "beast", Corpse => "corpse", Thing => "thing",
        Place => "place", ThingOrPlace => "thing_or_place", SelfOrOther => "self_or_other" });

keyed_enum!(
    /// Graded outcomes.
    Grade { Full => "full", FullCustom => "full+custom", Part => "part", Fail => "fail", Spoil => "spoil", Harm => "harm", Win => "win", Lose => "lose" });

keyed_enum!(
    /// Who an fx row lands on.
    FxWho { Actor => "actor", Patient => "patient", Instrument => "instrument", Material => "material", Source => "source",
        Destination => "destination", Recipient => "recipient", Place => "place", Partners => "partners", Audience => "audience" });

keyed_enum!(
    /// What an fx row changes. `Rite`: what is done with a dead body, whose delta is the way of it (key `body`) and who
    /// is the place it is brought to (key `place`); the world does it to the remains.
    FxWhat { Mood => "mood", Tie => "tie", Skill => "skill", Owner => "owner", State => "state", Wound => "wound", Known => "known",
        Record => "record", Need => "need", Rite => "rite" });

keyed_enum!(
    /// Class groups.
    Group { Game => "game", Sport => "sport", Child => "child", Show => "show", Contest => "contest", Beast => "beast", Watch => "watch",
        Leisure => "leisure", Music => "music", Dance => "dance", Story => "story", Visual => "visual", Ornament => "ornament", Adorn => "adorn",
        Prayer => "prayer", Offering => "offering", Fast => "fast", Purity => "purity", Omen => "omen", Service => "service", Passage => "passage",
        Death => "death", Feast => "feast", Pilgrim => "pilgrim" });

keyed_enum!(
    /// Custom keys.
    CustomKey { Prayer => "prayer", Offering => "offering", Fast => "fast", Burial => "burial", Mourning => "mourning", Memorial => "memorial",
        Festival => "festival", Divination => "divination", Ablution => "ablution", Rites => "rites", Sacred => "sacred",
        PassageBirth => "passage.birth", PassageAge => "passage.age", PassageWedding => "passage.wedding" });

keyed_enum!(
    /// Faith kinds of the world.
    FaithKind { AncestorCult => "ancestor_cult", SkyCult => "sky_cult", EarthCult => "earth_cult", SeaCult => "sea_cult",
        DualCreed => "dual_creed", OneGod => "one_god", Philosophy => "philosophy" });

keyed_enum!(
    /// Frame roles of plan steps.
    PRole { Actor => "actor", Patient => "patient", Instrument => "instrument", Material => "material", Source => "source",
        Destination => "destination", Recipient => "recipient", Place => "place", Topic => "topic", Manner => "manner" });

keyed_enum!(
    /// Duration from custom or path.
    DurationKey { FastDays => "fast.days", MourningDays => "mourning.days", WalkDestination => "walk.destination" });

keyed_enum!(
    /// Kinds of entities the world reports. A corpse is a dead person, named as himself or by the thing that is left
    /// of him.
    EKind { Person => "person", Beast => "beast", Thing => "thing", Place => "place", Corpse => "corpse" });

/// One fx row: (who, what, key, delta token).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FxRow {
    pub who: FxWho,
    pub what: FxWhat,
    pub key: String,
    pub delta: String,
}

/// Sensory signature of a class.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PSign {
    #[serde(default)]
    pub see: bool,
    #[serde(default)]
    pub hear: bool,
    #[serde(default)]
    pub smell: bool,
}

/// A delegate target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PDelegate {
    pub to: String,
    pub family: String,
    pub cls: String,
}

/// A step of a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PStep {
    pub prim: Prim,
    pub roles: Vec<PRole>,
}

/// Overrides of a variant (burial mode, offering manner).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PVariant {
    pub plan: Vec<PStep>,
    pub place: Vec<String>,
    pub place_opt: Vec<String>,
    pub material: Vec<String>,
    pub instrument_opt: Vec<String>,
    pub work_min: Option<(f64, f64, f64)>,
    pub met: Option<Met>,
    pub traces: Option<Vec<String>>,
}

/// A class of the catalogue.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PafClass {
    /// Name without the family prefix.
    pub name: String,
    pub atus: String,
    pub group: Group,
    pub patient: PatientKind,
    pub species: Caps,
    pub needs: Vec<String>,
    pub patient_props: Vec<String>,
    pub instrument: Vec<String>,
    pub instrument_opt: Vec<String>,
    pub material: Vec<String>,
    pub material_opt: Vec<String>,
    pub place: Vec<String>,
    pub place_opt: Vec<String>,
    pub plan: Vec<PStep>,
    pub custom: Option<CustomKey>,
    pub variant_from: Option<String>,
    pub variants: BTreeMap<String, PVariant>,
    /// (typ, lo, hi) minutes at tempo 1.
    pub work_min: (f64, f64, f64),
    pub duration: Option<DurationKey>,
    pub met: Met,
    pub skill: Option<SkillId>,
    pub diff: Difficulty,
    pub versus: Option<SkillId>,
    pub topic_skill: bool,
    pub harder: Vec<String>,
    pub easier: Vec<String>,
    pub fx: BTreeMap<Grade, Vec<FxRow>>,
    pub uses: BTreeMap<PRole, u32>,
    pub made: Option<String>,
    pub sign: PSign,
    pub traces: Vec<String>,
    pub society: Vec<String>,
    pub cues: Vec<String>,
    pub delegate: Option<PDelegate>,
    pub process_always: bool,
    pub passive: bool,
    /// \[NEW\] The act is its own result: it promises no change of the world, of a body or of another person, so it is done
    /// though no store keeps anything of it.
    pub own_result: bool,
}

#[derive(Deserialize)]
struct RawVariant {
    #[serde(default)]
    plan: Vec<Vec<String>>,
    #[serde(default)]
    place: Vec<String>,
    #[serde(default)]
    place_opt: Vec<String>,
    #[serde(default)]
    material: Vec<String>,
    #[serde(default)]
    instrument_opt: Vec<String>,
    #[serde(default)]
    work_min: Option<[f64; 3]>,
    #[serde(default)]
    met: Option<Met>,
    #[serde(default)]
    traces: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct RawClass {
    atus: String,
    group: Group,
    #[serde(default)]
    species: Option<Caps>,
    #[serde(default)]
    patient: Option<PatientKind>,
    #[serde(default)]
    needs: Vec<String>,
    #[serde(default)]
    patient_props: Vec<String>,
    #[serde(default)]
    instrument: Vec<String>,
    #[serde(default)]
    instrument_opt: Vec<String>,
    #[serde(default)]
    material: Vec<String>,
    #[serde(default)]
    material_opt: Vec<String>,
    #[serde(default)]
    place: Vec<String>,
    #[serde(default)]
    place_opt: Vec<String>,
    #[serde(default)]
    plan: Vec<Vec<String>>,
    #[serde(default)]
    custom: Option<CustomKey>,
    #[serde(default)]
    variant_from: Option<String>,
    #[serde(default)]
    variants: BTreeMap<String, RawVariant>,
    #[serde(default)]
    work_min: Option<[f64; 3]>,
    #[serde(default)]
    duration: Option<DurationKey>,
    #[serde(default)]
    met: Option<Met>,
    #[serde(default)]
    skill: Option<String>,
    #[serde(default)]
    diff: Option<String>,
    #[serde(default)]
    versus: Option<String>,
    #[serde(default)]
    topic_skill: bool,
    #[serde(default)]
    harder: Vec<String>,
    #[serde(default)]
    easier: Vec<String>,
    #[serde(default)]
    fx: BTreeMap<String, Vec<[String; 4]>>,
    #[serde(default)]
    uses: BTreeMap<String, u32>,
    #[serde(default)]
    made: Option<String>,
    #[serde(default)]
    sign: PSign,
    #[serde(default)]
    traces: Vec<String>,
    #[serde(default)]
    society: Vec<String>,
    #[serde(default)]
    cues: Vec<String>,
    #[serde(default)]
    delegate: Option<PDelegate>,
    #[serde(default)]
    process_always: bool,
    #[serde(default)]
    passive: bool,
    #[serde(default)]
    own_result: bool,
}

/// Data errors of the embedded catalogue (validated by the tests; skipped rows are reported).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataError {
    pub class: String,
    pub what: String,
}

static CATALOGUE: OnceLock<(Vec<PafClass>, Vec<DataError>)> = OnceLock::new();

// ---------------------------------------------------------------------------------------------
// Traces and society tables
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Base life class of a trace.
    TraceBase { Footprint => "footprint", Debris => "debris", Shavings => "shavings", Stain => "stain", Ash => "ash", Smell => "smell",
        Dug => "dug", Hole => "hole" });

keyed_enum!(
    /// The sense that notices a trace.
    TraceSense { See => "see", Smell => "smell" });

/// A trace kind: base life class and the sense that notices it. A row with an unknown base or sense does
/// not parse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceDef {
    pub base: TraceBase,
    pub sense: TraceSense,
}

/// Society table row: offence (None = only a rumour) and when it applies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocietyRow {
    pub offence: Option<String>,
    pub when: String,
}

static TRACES: OnceLock<Result<BTreeMap<String, TraceDef>, String>> = OnceLock::new();
static SOCIETY: OnceLock<BTreeMap<String, SocietyRow>> = OnceLock::new();

// ---------------------------------------------------------------------------------------------
// Customs (s13 8.3.1)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
struct FestDef {
    at: f64,
    days: [u32; 2],
    acts: Vec<String>,
    kinds: Vec<String>,
    /// \[NEW\] The things nobody can explain that it is kept for (`we_society/data/tales.json`).
    of: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct ActStepDef {
    steps: Vec<Vec<String>>,
    need: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct FormSpace {
    forms: BTreeMap<String, BTreeMap<String, Vec<serde_json::Value>>>,
    ranges: BTreeMap<String, BTreeMap<String, [u32; 2]>>,
    festivals: BTreeMap<String, FestDef>,
    act_steps: BTreeMap<String, ActStepDef>,
    passages: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    sacred_kinds: BTreeMap<String, Vec<String>>,
    /// \[NEW\] What each of those is served by whom a people holds for the masters of things.
    powers: BTreeMap<String, Power>,
}

/// \[NEW\] A power is met where it is and when it shows itself, and gets what is given to it by the way that leads there.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Power {
    /// The ways of burial that bring the dead to it.
    dead: Vec<String>,
    place: Vec<String>,
    times: Vec<String>,
    posture: String,
    voice: String,
    manner: Vec<String>,
    signs: Vec<String>,
    divination: Vec<String>,
    sacred: Vec<String>,
}

/// \[NEW\] What the people of a place tell and meet, and whether they keep one who knows the rites.
#[derive(Copy, Clone, Debug)]
pub struct Believes<'a> {
    pub creed: &'a we_contracts::polity::Creed,
    pub met: &'a BTreeMap<String, f64>,
    /// Somebody lives by the rites, out of what lies over in the barns; so there is a house for them too.
    pub priest: bool,
    /// Days of a year for which their land does not feed them, and the part of their hours that food leaves them.
    pub lean_d: f64,
    pub leisure: f64,
    /// They pay dues to a lord; and to one they never see.
    pub lord: bool,
    pub far_lord: bool,
    /// They keep beasts; there is water where they live.
    pub beasts: bool,
    pub water: bool,
    /// Local days from one new moon to the next. None = no moon.
    pub month_d: Option<f64>,
}

static FORMS: OnceLock<Option<FormSpace>> = OnceLock::new();

/// A named entry (the name is a seed for the world's language, never text).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named {
    pub key: String,
    pub name_seed: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prayer {
    pub posture: Vec<String>,
    pub voice: String,
    pub place: Vec<String>,
    pub times: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferingCustom {
    pub manner: Vec<String>,
    pub what: Vec<String>,
    pub blood: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passages {
    pub birth: Vec<String>,
    pub naming_after_days: u32,
    pub age: Vec<String>,
    pub age_years: u32,
    pub wedding: Vec<String>,
    pub death: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Festival {
    pub key: String,
    pub name_seed: u64,
    /// Year fraction.
    pub at: f64,
    pub days: u32,
    pub acts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sacred {
    /// "<faith>:<kind>".
    pub key: String,
    pub kind: String,
    pub name_seed: u64,
}

/// The customs of one world faith.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Customs {
    pub faith: String,
    pub kind: FaithKind,
    pub addressee: Vec<Named>,
    pub prayer: Prayer,
    pub offering: OfferingCustom,
    pub burial: Vec<String>,
    pub mourning_days: u32,
    pub mourning_signs: Vec<String>,
    pub memorial_after_days: u32,
    pub fast_days: u32,
    pub fast_rule: String,
    pub divination: Vec<String>,
    pub ablution: bool,
    pub officiant: String,
    pub passages: Passages,
    pub festivals: Vec<Festival>,
    pub sacred: Vec<Sacred>,
    pub rites: Vec<Named>,
    /// \[NEW\] Who breaks them is held to account by those who see it (`we_sim::customs`).
    #[serde(default)]
    pub binding: bool,
}

struct Keyer<'a> {
    seed: u64,
    faith: &'a str,
    kind: &'a str,
}

/// Rendered names of a faith's customs: entry key -> display text.
/// `addressee`, `festival`, `sacred` and `rite` maps are keyed like the `Customs` entries.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomsNames {
    pub faith: String,
    pub addressee: BTreeMap<String, String>,
    pub festival: BTreeMap<String, String>,
    pub sacred: BTreeMap<String, String>,
    pub rite: BTreeMap<String, String>,
}

// ---------------------------------------------------------------------------------------------
// Facts and frame
// ---------------------------------------------------------------------------------------------

/// Play/art/faith facts (s13 8.1 PafFacts).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PafFacts {
    /// Species capabilities; None = human (all).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caps: Option<BTreeSet<Caps>>,
    /// Body / situation flags; refuse only on explicit false.
    #[serde(default)]
    pub flags: BTreeMap<String, bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hands_free: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<BTreeSet<Ent>>,
    #[serde(default)]
    pub kinds: BTreeMap<Ent, EKind>,
    #[serde(default)]
    pub props_of: BTreeMap<Ent, BTreeSet<String>>,
    /// Props of things at hand; None = unknown (assumed present).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub have: Option<BTreeSet<String>>,
    /// Place props; None = unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place_id: Option<PlaceId>,
    #[serde(default)]
    pub conditions: BTreeSet<String>,
    /// None = the world did not say who is around.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partners: Option<Vec<ActorId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<Vec<ActorId>>,
    #[serde(default)]
    pub owners: BTreeMap<Ent, ActorId>,
    /// Banned activities of the local law ("gamble").
    #[serde(default)]
    pub bans: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customs: Option<Customs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year_frac: Option<f64>,
    /// \[NEW\] Local days in the year of the planet; None = unknown: then no festival can be placed, and an act
    /// that asks for the festival of the day is a gap (s13 invariant 7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year_days: Option<f64>,
    /// Days since the death being remembered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days_since_death: Option<f64>,
    #[serde(default = "onef")]
    pub tempo: f64,
    #[serde(default = "step_min")]
    pub step_min: f64,
    /// Minutes of the local day of the place. The world fills it from the site; the default is the standard day
    /// of test fixtures.
    #[serde(default = "day_min")]
    pub day_min: f64,
    /// Minutes the work takes as the matter asks (the earth of a grave, the wood of a pyre, the stones of a cairn),
    /// for the hands that do it. They stand before the minutes of the table; None = the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_km: Option<f64>,
    /// Omen hash given by the world (else drawn from the dice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omen: Option<u64>,
    #[serde(default)]
    pub sacred_ids: BTreeSet<Ent>,
}

/// A frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PafFrame {
    /// Class name or id.
    pub cls: String,
    pub actor: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patient: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<Ent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Custom state and variant (s13 8.3.2, 8.3.3)
// ---------------------------------------------------------------------------------------------

/// Custom state of an act.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomState {
    Known,
    Strange,
}

// ---------------------------------------------------------------------------------------------
// Judge (s13 8.3.4)
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Refusal reasons.
    PReason { Unknown => "unknown", Species => "species", Alive => "alive", Awake => "awake", Conscious => "conscious", Hands1 => "hands1",
        Hands2 => "hands2", Legs => "legs", Voice => "voice", Air => "air", Light => "light", Literate => "literate", CanLift => "can_lift",
        PatientSelfOnly => "patient_self_only", PatientOtherOnly => "patient_other_only", NoPatient => "no_patient", PatientUnseen => "patient_unseen",
        PatientKind => "patient_kind", PatientUnfit => "patient_unfit", PatientNear => "patient_near", PatientConsent => "patient_consent",
        PatientAlive => "patient_alive", PatientHeld => "patient_held", PatientDead => "patient_dead", Partner => "partner", Listener => "listener",
        Audience => "audience", NoInstrument => "no_instrument", NoMaterial => "no_material", NoPlace => "no_place", Fasting => "fasting",
        RiteHere => "rite_here", DestinationKnown => "destination_known", Tempo => "tempo" });

/// [NEW] Typed topic -> skill table (English stems; the longest stem found in the topic wins).
pub const TOPIC_SKILL: &[(&str, SkillId)] = &[
    ("run", SkillId::ATHLETICS),
    ("race", SkillId::ATHLETICS),
    ("swim", SkillId::ATHLETICS),
    ("jump", SkillId::ATHLETICS),
    ("strength", SkillId::ATHLETICS),
    ("throw", SkillId::ATHLETICS),
    ("dance", SkillId::ATHLETICS),
    ("agility", SkillId::ATHLETICS),
    ("catch", SkillId::ATHLETICS),
    ("wrestl", SkillId::WRESTLING),
    ("fist", SkillId::WRESTLING),
    ("shoot", SkillId::ARCHERY),
    ("bow", SkillId::ARCHERY),
    ("arrow", SkillId::ARCHERY),
    ("sword", SkillId::MELEE),
    ("fenc", SkillId::MELEE),
    ("stick", SkillId::MELEE),
    ("riddle", SkillId::INSIGHT),
    ("wit", SkillId::INSIGHT),
    ("song", SkillId::COMPOSURE),
    ("sing", SkillId::COMPOSURE),
    ("drink", SkillId::COMPOSURE),
    ("craft", SkillId::CRAFT),
    ("carv", SkillId::CRAFT),
    ("oratory", SkillId::PERSUASION),
    ("story", SkillId::PERSUASION),
    ("hide", SkillId::STEALTH),
    ("track", SkillId::ATTENTION),
    ("eye", SkillId::ATTENTION),
];

/// The check of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PCheck {
    None,
    Skill(CheckSpec),
    Opposed(CheckSpec),
}

/// Minutes of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PCost {
    pub minutes: f64,
    pub met: Met,
    pub process: bool,
    pub passive: bool,
}

/// A society qualification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PQual {
    pub key: String,
    /// None = rumour only.
    pub event: Option<LawEvent>,
}

/// Result of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PResult {
    /// None = delegated.
    pub done: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<PReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<PDelegate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<Grade>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<CustomState>,
    pub minutes: f64,
    #[serde(default)]
    pub process: bool,
    #[serde(default)]
    pub passive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub met: Option<Met>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<i8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub won: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omen: Option<String>,
    pub plan: Vec<PStep>,
    pub conditions: BTreeSet<String>,
    pub effects: Vec<SocEffect>,
    pub traces: Vec<Trace>,
    pub quals: Vec<PQual>,
    /// s13 invariant 7: data holes (e.g. a missing skill sheet); the act did nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}

#[cfg(test)]
mod tests;

mod catalogue_and_customs;
pub use catalogue_and_customs::*;

mod judge;
pub use judge::*;

mod resolve;
pub use resolve::*;
