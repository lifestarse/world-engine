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
    /// What an fx row changes.
    FxWhat { Mood => "mood", Tie => "tie", Skill => "skill", Owner => "owner", State => "state", Wound => "wound", Known => "known",
        Record => "record", Need => "need" });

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
    /// Kinds of entities the world reports.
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
}

impl PafClass {
    /// The class id ("play_art_faith.<name>").
    pub fn id(&self) -> String {
        format!("{FAMILY}.{}", self.name)
    }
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
}

/// Data errors of the embedded catalogue (validated by the tests; skipped rows are reported).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataError {
    pub class: String,
    pub what: String,
}

fn steps(raw: &[Vec<String>], cls: &str, errs: &mut Vec<DataError>) -> Vec<PStep> {
    let mut out = Vec::new();
    for s in raw {
        let Some(head) = s.first() else { continue };
        let Some(prim) = Prim::from_key(head) else {
            errs.push(DataError { class: cls.into(), what: format!("prim {head}") });
            continue;
        };
        let mut roles = Vec::new();
        for r in &s[1..] {
            match PRole::from_key(r) {
                Some(x) => roles.push(x),
                None => errs.push(DataError { class: cls.into(), what: format!("role {r}") }),
            }
        }
        out.push(PStep { prim, roles });
    }
    out
}

fn build_catalogue() -> (Vec<PafClass>, Vec<DataError>) {
    let mut errs = Vec::new();
    let raw: BTreeMap<String, RawClass> = match serde_json::from_str(CLASSES_JSON) {
        Ok(r) => r,
        Err(e) => return (Vec::new(), vec![DataError { class: "*".into(), what: e.to_string() }]),
    };
    if let Err(what) = traces() {
        errs.push(DataError { class: "*".into(), what });
    }
    let mut out = Vec::new();
    for (name, r) in raw {
        let wm = r.work_min.unwrap_or([1.0, 1.0, 1.0]);
        let sk = |s: &Option<String>, errs: &mut Vec<DataError>| -> Option<SkillId> {
            let s = s.as_ref()?;
            let k = skill(s);
            if k.is_none() {
                errs.push(DataError { class: name.clone(), what: format!("skill {s}") });
            }
            k
        };
        let skill_id = sk(&r.skill, &mut errs);
        let versus = sk(&r.versus, &mut errs);
        let mut fx = BTreeMap::new();
        for (g, rows) in &r.fx {
            let Some(grade) = Grade::from_key(g) else {
                errs.push(DataError { class: name.clone(), what: format!("grade {g}") });
                continue;
            };
            let mut v = Vec::new();
            for [who, what, key, delta] in rows {
                match (FxWho::from_key(who), FxWhat::from_key(what)) {
                    (Some(w), Some(t)) => v.push(FxRow { who: w, what: t, key: key.clone(), delta: delta.clone() }),
                    _ => errs.push(DataError { class: name.clone(), what: format!("fx {who}/{what}") }),
                }
            }
            fx.insert(grade, v);
        }
        let mut uses = BTreeMap::new();
        for (k, n) in &r.uses {
            if let Some(role) = PRole::from_key(k) {
                uses.insert(role, *n);
            }
        }
        let mut variants = BTreeMap::new();
        for (vn, v) in &r.variants {
            variants.insert(
                vn.clone(),
                PVariant {
                    plan: steps(&v.plan, &name, &mut errs),
                    place: v.place.clone(),
                    place_opt: v.place_opt.clone(),
                    material: v.material.clone(),
                    instrument_opt: v.instrument_opt.clone(),
                    work_min: v.work_min.map(|w| (w[0], w[1], w[2])),
                    met: v.met,
                    traces: v.traces.clone(),
                },
            );
        }
        out.push(PafClass {
            plan: steps(&r.plan, &name, &mut errs),
            name,
            atus: r.atus,
            group: r.group,
            patient: r.patient.unwrap_or(PatientKind::None),
            species: r.species.unwrap_or(Caps::Any),
            needs: r.needs,
            patient_props: r.patient_props,
            instrument: r.instrument,
            instrument_opt: r.instrument_opt,
            material: r.material,
            material_opt: r.material_opt,
            place: r.place,
            place_opt: r.place_opt,
            custom: r.custom,
            variant_from: r.variant_from,
            variants,
            work_min: (wm[0], wm[1], wm[2]),
            duration: r.duration,
            met: r.met.unwrap_or(Met::Stand),
            skill: skill_id,
            diff: r.diff.as_deref().map_or(Difficulty::Average, diff),
            versus,
            topic_skill: r.topic_skill,
            harder: r.harder,
            easier: r.easier,
            fx,
            uses,
            made: r.made,
            sign: r.sign,
            traces: r.traces,
            society: r.society,
            cues: r.cues,
            delegate: r.delegate,
            process_always: r.process_always,
            passive: r.passive,
        });
    }
    (out, errs)
}

static CATALOGUE: OnceLock<(Vec<PafClass>, Vec<DataError>)> = OnceLock::new();

/// The class catalogue in name order.
pub fn catalogue() -> &'static [PafClass] {
    &CATALOGUE.get_or_init(build_catalogue).0
}

/// Errors met while loading the embedded data (empty when the data is sound).
pub fn data_errors() -> &'static [DataError] {
    &CATALOGUE.get_or_init(build_catalogue).1
}

/// A class by name ("dice") or id ("play_art_faith.dice").
pub fn class(name: &str) -> Option<&'static PafClass> {
    let n = name.strip_prefix("play_art_faith.").unwrap_or(name);
    catalogue().iter().find(|c| c.name == n)
}

// ---------------------------------------------------------------------------------------------
// Traces and society tables
// ---------------------------------------------------------------------------------------------

keyed_enum!(
    /// Base life class of a trace.
    TraceBase { Footprint => "footprint", Debris => "debris", Shavings => "shavings", Stain => "stain", Ash => "ash", Smell => "smell",
        Dug => "dug", Hole => "hole" });

impl TraceBase {
    /// Base life, minutes (outdoors, no weather) [unverified].
    pub const fn life_min(self) -> f64 {
        match self {
            TraceBase::Footprint => 720.0,
            TraceBase::Debris => 10080.0,
            TraceBase::Shavings | TraceBase::Ash => 4320.0,
            TraceBase::Stain => 2880.0,
            TraceBase::Smell => 360.0,
            TraceBase::Dug => 20160.0,
            TraceBase::Hole => 43200.0,
        }
    }
}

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

/// The embedded trace table, or why it does not parse.
fn traces() -> Result<&'static BTreeMap<String, TraceDef>, String> {
    TRACES.get_or_init(|| serde_json::from_str(TRACES_JSON).map_err(|e| format!("trace table: {e}"))).as_ref().map_err(Clone::clone)
}

/// The rows of the trace table. A table that does not parse has none: it is then a data error, and
/// 'trace_life_min' fails for every key.
pub fn traces_table() -> &'static BTreeMap<String, TraceDef> {
    static NO_ROWS: BTreeMap<String, TraceDef> = BTreeMap::new();
    traces().unwrap_or(&NO_ROWS)
}

pub fn society_table() -> &'static BTreeMap<String, SocietyRow> {
    SOCIETY.get_or_init(|| serde_json::from_str(SOCIETY_JSON).unwrap_or_default())
}

/// Life of a trace by its row of the trace table, minutes. A key without a row has no life: that is an
/// error of the data.
pub(crate) fn trace_life_min(key: &str) -> Result<f64, String> {
    traces()?.get(key).map(|d| d.base.life_min()).ok_or_else(|| format!("trace {key}: no row in the trace table"))
}

// ---------------------------------------------------------------------------------------------
// Customs (s13 8.3.1)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
struct FestDef {
    at: f64,
    days: [u32; 2],
    acts: Vec<String>,
    kinds: Vec<String>,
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
}

static FORMS: OnceLock<Option<FormSpace>> = OnceLock::new();

fn forms() -> Option<&'static FormSpace> {
    FORMS.get_or_init(|| serde_json::from_str(CUSTOMS_JSON).ok()).as_ref()
}

/// A named entry (the name is a seed for the world's language, never text).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named {
    pub key: String,
    pub name_seed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prayer {
    pub posture: Vec<String>,
    pub voice: String,
    pub place: Vec<String>,
    pub times: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
}

/// Stable hash of key parts through the we-core streams (replaces the reference's SHA-256 prefix).
pub fn stable(lang_seed: u64, parts: &[&str]) -> u64 {
    let mut s = Stream::root(WorldSeed(lang_seed)).domain(DOMAIN).sub("paf.customs".to_string());
    for p in parts {
        s = s.sub((*p).to_string());
    }
    s.u64_at(0)
}

struct Keyer<'a> {
    seed: u64,
    faith: &'a str,
    kind: &'a str,
}

impl Keyer<'_> {
    fn h(&self, parts: &[&str]) -> u64 {
        let mut v = vec![self.faith, self.kind];
        v.extend_from_slice(parts);
        stable(self.seed, &v)
    }
    fn order(&self, opts: &[String], field: &str) -> Vec<String> {
        let mut v: Vec<(u64, String)> = opts.iter().map(|o| (self.h(&[field, o]), o.clone())).collect();
        v.sort();
        v.into_iter().map(|(_, o)| o).collect()
    }
    fn pick<T: Clone>(&self, opts: &[T], field: &str) -> Option<T> {
        if opts.is_empty() {
            return None;
        }
        opts.get((self.h(&[field]) % opts.len() as u64) as usize).cloned()
    }
    fn span(&self, r: [u32; 2], field: &str) -> u32 {
        let (lo, hi) = (r[0].min(r[1]), r[0].max(r[1]));
        lo + (self.h(&["span", field]) % u64::from(hi - lo + 1)) as u32
    }
}

fn strs(v: &[serde_json::Value]) -> Vec<String> {
    v.iter().map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string)).collect()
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

/// The name key of one named custom entry: a structured raw key "paf:<faith>:<group>:<key>:<seed>",
/// so the same customs always ask the language for the same word. [NEW]
pub fn custom_name_key(faith: &str, group: &str, key: &str, seed: u64) -> we_names::NameKey {
    we_names::NameKey::Raw(format!("paf:{faith}:{group}:{key}:{seed:016x}"))
}

/// Turn the name seeds of a faith's customs into words of language `lang` through we-names (s05 NameKind::Faith).
/// Deterministic: each entry is a `NameRequest{kind: Faith, key: custom_name_key(..)}`, so the same
/// (language, customs) always gives the same words. Entries the service refuses are left out. [NEW]
pub fn name_customs(c: &Customs, svc: &we_names::NameService, lang: we_names::LanguageId) -> CustomsNames {
    let mk = |group: &str, key: &str, seed: u64| -> Option<String> {
        let req = we_names::NameRequest::new(lang, we_names::NameKind::Faith, custom_name_key(&c.faith, group, key, seed));
        svc.make(&req).ok().map(|r| r.display().to_string())
    };
    let mut out = CustomsNames { faith: c.faith.clone(), ..CustomsNames::default() };
    for a in &c.addressee {
        if let Some(n) = mk("addressee", &a.key, a.name_seed) {
            out.addressee.insert(a.key.clone(), n);
        }
    }
    for f in &c.festivals {
        if let Some(n) = mk("festival", &f.key, f.name_seed) {
            out.festival.insert(f.key.clone(), n);
        }
    }
    for s in &c.sacred {
        if let Some(n) = mk("sacred", &s.key, s.name_seed) {
            out.sacred.insert(s.key.clone(), n);
        }
    }
    for r in &c.rites {
        // A festival rite shares its festival's seed and so its word.
        let n = c.festivals.iter().find(|f| f.key == r.key && f.name_seed == r.name_seed).and_then(|f| out.festival.get(&f.key).cloned());
        if let Some(n) = n.or_else(|| mk("rite", &r.key, r.name_seed)) {
            out.rite.insert(r.key.clone(), n);
        }
    }
    out
}

/// Customs of a world faith: None for an unknown kind; an override (the world stores customs) wins.
pub fn customs_of(faith: &str, kind: &str, lang_seed: u64, over: Option<&Customs>) -> Option<Customs> {
    if let Some(o) = over {
        return Some(o.clone());
    }
    let fk = FaithKind::from_key(kind)?;
    let fs = forms()?;
    let k = Keyer { seed: lang_seed, faith, kind };
    let form = |f: &str| -> Vec<serde_json::Value> { fs.forms.get(f).and_then(|m| m.get(kind)).cloned().unwrap_or_default() };
    let range = |f: &str| -> [u32; 2] { fs.ranges.get(f).and_then(|m| m.get(kind)).copied().unwrap_or([0, 0]) };
    let passage = |p: &str| -> Vec<String> { fs.passages.get(p).and_then(|m| m.get(kind)).cloned().unwrap_or_default() };
    let addressee = k.order(&strs(&form("addressee")), "addressee").into_iter().map(|a| Named { name_seed: k.h(&["name", &a]), key: a }).collect();
    let prayer = Prayer {
        posture: k.order(&strs(&form("prayer_posture")), "prayer_posture"),
        voice: k.pick(&strs(&form("prayer_voice")), "prayer_voice").unwrap_or_default(),
        place: k.order(&strs(&form("prayer_place")), "prayer_place"),
        times: strs(&form("prayer_times")),
    };
    let blood = form("blood_offering").iter().filter_map(serde_json::Value::as_bool).collect::<Vec<_>>();
    let offering = OfferingCustom { manner: k.order(&strs(&form("offering_manner")), "offering_manner"), what: k.order(&strs(&form("offering_what")), "offering_what"), blood: k.pick(&blood, "blood").unwrap_or(false) };
    let abl = form("ablution").iter().filter_map(serde_json::Value::as_bool).collect::<Vec<_>>();
    let mut cands: Vec<(&String, &FestDef)> = fs.festivals.iter().filter(|(_, f)| f.kinds.iter().any(|x| x == kind)).collect();
    cands.sort_by_key(|(n, _)| (k.h(&["festival", n]), (*n).clone()));
    let n = (k.span(range("festival_count"), "festival_count") as usize).min(cands.len());
    let festivals: Vec<Festival> = cands
        .into_iter()
        .take(n)
        .map(|(key, f)| {
            let shift = ((k.h(&["festival_at", key]) % 21) as f64 - 10.0) / 365.0;
            let at = (f.at + shift).rem_euclid(1.0);
            Festival { key: key.clone(), name_seed: k.h(&["name", key]), at, days: k.span(f.days, &format!("festival_days.{key}")).max(1), acts: f.acts.clone() }
        })
        .collect();
    let sacred = k
        .order(&fs.sacred_kinds.get(kind).cloned().unwrap_or_default(), "sacred")
        .into_iter()
        .map(|s| Sacred { key: format!("{faith}:{s}"), name_seed: k.h(&["name", &s]), kind: s })
        .collect();
    let mut rites: Vec<Named> = ["birth", "age", "wedding", "death"].iter().map(|p| Named { key: (*p).to_string(), name_seed: k.h(&["rite", p]) }).collect();
    rites.extend(festivals.iter().map(|f| Named { key: f.key.clone(), name_seed: f.name_seed }));
    let mut signs = k.order(&strs(&form("mourning_signs")), "mourning_signs");
    signs.truncate(2);
    Some(Customs {
        faith: faith.to_string(),
        kind: fk,
        addressee,
        prayer,
        offering,
        burial: k.order(&strs(&form("burial_mode")), "burial_mode"),
        mourning_days: k.span(range("mourning_days"), "mourning_days"),
        mourning_signs: signs,
        memorial_after_days: k.span(range("memorial_after_days"), "memorial_after_days"),
        fast_days: k.span(range("fast_days"), "fast_days"),
        fast_rule: k.pick(&strs(&form("fast_rule")), "fast_rule").unwrap_or_default(),
        divination: k.order(&strs(&form("divination")), "divination"),
        ablution: k.pick(&abl, "ablution").unwrap_or(false),
        officiant: k.pick(&strs(&form("rite_officiant")), "rite_officiant").unwrap_or_default(),
        passages: Passages {
            birth: passage("birth"),
            naming_after_days: k.span(range("naming_after_days"), "naming_after_days"),
            age: passage("age"),
            age_years: k.span(range("age_years"), "age_years"),
            wedding: passage("wedding"),
            death: passage("death"),
        },
        festivals,
        sacred,
        rites,
    })
}

/// The festival running today: ((year_frac − at) mod 1)·year_days < days.
pub fn festival_on(c: &Customs, year_frac: f64, year_days: f64) -> Option<&Festival> {
    c.festivals.iter().find(|f| (year_frac - f.at).rem_euclid(1.0) * year_days < f64::from(f.days))
}

/// A festival within the next 3 days: 0 < ((at − year_frac) mod 1)·year_days ≤ 3.
pub fn festival_soon(c: &Customs, year_frac: f64, year_days: f64) -> Option<&Festival> {
    c.festivals.iter().find(|f| {
        let d = (f.at - year_frac).rem_euclid(1.0) * year_days;
        d > 0.0 && d <= SOON_DAYS
    })
}

/// A memorial is due: |days_since − after| < 1.
pub fn memorial_due(c: &Customs, days_since: f64) -> bool {
    (days_since - f64::from(c.memorial_after_days)).abs() < 1.0
}

/// Omen read from a hash: unclear on failure, good/bad by parity on success (never truth).
pub fn omen_of(h: u64, degree: i8) -> &'static str {
    if degree < 1 {
        "unclear"
    } else if h.is_multiple_of(2) {
        "good"
    } else {
        "bad"
    }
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
    #[serde(default = "year_days")]
    pub year_days: f64,
    /// Days since the death being remembered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days_since_death: Option<f64>,
    #[serde(default = "onef")]
    pub tempo: f64,
    #[serde(default = "step_min")]
    pub step_min: f64,
    #[serde(default = "day_min")]
    pub day_min: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_km: Option<f64>,
    /// Omen hash given by the world (else drawn from the dice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omen: Option<u64>,
    #[serde(default)]
    pub sacred_ids: BTreeSet<Ent>,
}

fn year_days() -> f64 {
    360.0
}
fn onef() -> f64 {
    1.0
}
fn step_min() -> f64 {
    1.0
}
fn day_min() -> f64 {
    1440.0
}

impl Default for PafFacts {
    fn default() -> Self {
        PafFacts {
            caps: None,
            flags: BTreeMap::new(),
            hands_free: None,
            visible: None,
            kinds: BTreeMap::new(),
            props_of: BTreeMap::new(),
            have: None,
            place: None,
            place_id: None,
            conditions: BTreeSet::new(),
            partners: None,
            audience: None,
            owners: BTreeMap::new(),
            bans: BTreeSet::new(),
            customs: None,
            year_frac: None,
            year_days: 360.0,
            days_since_death: None,
            tempo: 1.0,
            step_min: 1.0,
            day_min: 1440.0,
            dest_km: None,
            omen: None,
            sacred_ids: BTreeSet::new(),
        }
    }
}

impl PafFacts {
    fn flag_false(&self, f: &str) -> bool {
        self.flags.get(f) == Some(&false)
    }
    fn flag_true(&self, f: &str) -> bool {
        self.flags.get(f) == Some(&true)
    }
    fn has_any(&self, props: &[String]) -> Option<bool> {
        self.have.as_ref().map(|h| props.iter().any(|p| h.contains(p)))
    }
    fn place_any(&self, props: &[String]) -> Option<bool> {
        self.place.as_ref().map(|h| props.iter().any(|p| h.contains(p)))
    }
    fn festival_today(&self) -> Option<&Festival> {
        let c = self.customs.as_ref()?;
        festival_on(c, self.year_frac?, self.year_days)
    }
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

impl PafFrame {
    pub fn new(cls: &str, actor: ActorId) -> PafFrame {
        PafFrame { cls: cls.to_string(), actor, patient: None, instrument: None, material: None, source: None, destination: None, recipient: None, manner: None, topic: None }
    }
    fn role(&self, r: PRole, x: &PafFacts) -> Option<Ent> {
        match r {
            PRole::Actor => Some(Ent::Actor(self.actor)),
            PRole::Patient => self.patient.clone(),
            PRole::Instrument => self.instrument.clone(),
            PRole::Material => self.material.clone(),
            PRole::Source => self.source.clone(),
            PRole::Destination => self.destination.clone(),
            PRole::Recipient => self.recipient.map(Ent::Actor),
            PRole::Place => x.place_id.map(Ent::Place),
            PRole::Topic | PRole::Manner => None,
        }
    }
    fn patient_is_self(&self) -> bool {
        self.patient.as_ref() == Some(&Ent::Actor(self.actor))
    }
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

fn fits(v: &PVariant, f: &PafFrame, x: &PafFacts) -> bool {
    let place_ok = v.place.is_empty() || x.place_any(&v.place).unwrap_or(true);
    let mat_ok = v.material.is_empty() || f.material.is_some() || x.has_any(&v.material).unwrap_or(true);
    place_ok && mat_ok
}

/// The variant of an act: the frame's manner if it names one; else the first custom option that fits;
/// else the first fitting variant by name; else the first.
pub fn variant_of(c: &PafClass, f: &PafFrame, x: &PafFacts) -> Option<String> {
    if c.variants.is_empty() {
        return None;
    }
    if let Some(m) = f.manner.as_ref().filter(|m| c.variants.contains_key(*m)) {
        return Some(m.clone());
    }
    let opts: Vec<String> = match (c.variant_from.as_deref(), x.customs.as_ref()) {
        (Some("offering.manner"), Some(cu)) => cu.offering.manner.clone(),
        (Some("burial.mode"), Some(cu)) => cu.burial.clone(),
        _ => Vec::new(),
    };
    for o in &opts {
        if let Some(v) = c.variants.get(o) {
            if fits(v, f, x) {
                return Some(o.clone());
            }
        }
    }
    c.variants.iter().find(|(_, v)| fits(v, f, x)).or_else(|| c.variants.iter().next()).map(|(k, _)| k.clone())
}

fn all_postures() -> BTreeSet<String> {
    forms().and_then(|f| f.forms.get("prayer_posture")).map(|m| m.values().flat_map(|v| strs(v)).collect()).unwrap_or_default()
}

/// Custom state of an act (None = the custom does not speak to it).
pub fn state_of(c: &PafClass, f: &PafFrame, x: &PafFacts, variant: Option<&str>) -> Option<CustomState> {
    let key = c.custom?;
    let cu = x.customs.as_ref()?;
    let ks = |b: bool| Some(if b { CustomState::Known } else { CustomState::Strange });
    let topic = f.topic.clone().unwrap_or_default();
    match key {
        CustomKey::Prayer => match &f.manner {
            Some(m) if all_postures().contains(m) && !cu.prayer.posture.contains(m) => Some(CustomState::Strange),
            _ => Some(CustomState::Known),
        },
        CustomKey::Offering => {
            if cu.offering.manner.is_empty() {
                return Some(CustomState::Strange);
            }
            if let Some(v) = variant {
                if !cu.offering.manner.iter().any(|m| m == v) {
                    return Some(CustomState::Strange);
                }
            }
            let beast = c.patient == PatientKind::Beast || f.patient.as_ref().is_some_and(|p| x.kinds.get(p) == Some(&EKind::Beast));
            ks(!(beast && !cu.offering.blood))
        }
        CustomKey::Burial => ks(variant.is_some_and(|v| cu.burial.iter().any(|m| m == v))),
        CustomKey::Fast => ks(cu.fast_days > 0),
        CustomKey::Mourning => ks(cu.mourning_days > 0),
        CustomKey::Memorial => {
            let due = x.flag_true("memorial_due") || x.days_since_death.is_some_and(|d| memorial_due(cu, d));
            due.then_some(CustomState::Known)
        }
        CustomKey::Festival => x.festival_today().map(|_| CustomState::Known),
        CustomKey::Divination => ks(!cu.divination.is_empty()),
        CustomKey::Ablution => ks(cu.ablution),
        CustomKey::PassageBirth => ks(!cu.passages.birth.is_empty()),
        CustomKey::PassageAge => ks(!cu.passages.age.is_empty()),
        CustomKey::PassageWedding => ks(!cu.passages.wedding.is_empty()),
        CustomKey::Sacred => {
            if sacred_named(cu, &topic) || f.destination.as_ref().is_some_and(|d| x.sacred_ids.contains(d)) {
                Some(CustomState::Known)
            } else if f.destination.is_some() {
                Some(CustomState::Strange)
            } else {
                None
            }
        }
        CustomKey::Rites => ks(!topic.is_empty() && cu.rites.iter().any(|r| topic.contains(r.key.as_str()))),
    }
}

fn sacred_named(cu: &Customs, topic: &str) -> bool {
    !topic.is_empty() && cu.sacred.iter().any(|s| topic.contains(s.key.as_str()) || topic.contains(s.kind.as_str()))
}

/// Plan of an act: the variant's plan, plus the act steps of today's festival (celebrate).
pub fn plan_of(c: &PafClass, f: &PafFrame, x: &PafFacts) -> Vec<PStep> {
    let v = variant_of(c, f, x);
    let mut plan = v.as_ref().and_then(|n| c.variants.get(n)).filter(|v| !v.plan.is_empty()).map_or_else(|| c.plan.clone(), |v| v.plan.clone());
    if c.custom == Some(CustomKey::Festival) {
        if let (Some(fest), Some(fs)) = (x.festival_today(), forms()) {
            let mut errs = Vec::new();
            for a in &fest.acts {
                if let Some(def) = fs.act_steps.get(a) {
                    let ok = def.need.as_ref().is_none_or(|n| x.has_any(std::slice::from_ref(n)).unwrap_or(true));
                    if ok {
                        plan.extend(steps(&def.steps, &c.name, &mut errs));
                    }
                }
            }
        }
    }
    plan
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

impl PReason {
    /// NO_ATTEMPT reasons cost 0 minutes; the rest cost work_min.lo.
    pub fn no_attempt(self) -> bool {
        use PReason as R;
        matches!(self, R::Unknown | R::Species | R::PatientUnseen | R::PatientSelfOnly | R::PatientOtherOnly | R::NoPatient | R::PatientKind | R::Awake | R::Conscious | R::Alive | R::DestinationKnown | R::Partner | R::Listener | R::Audience | R::Fasting | R::RiteHere | R::Tempo)
    }
}

impl ReasonKey for PReason {
    fn key(&self) -> &'static str {
        PReason::key(*self)
    }
    fn coarse(&self) -> we_contracts::scales::RefuseReason {
        use we_contracts::scales::RefuseReason as C;
        use PReason as R;
        match self {
            R::Unknown | R::Tempo => C::Unclear,
            R::Species => C::SpeciesCannot,
            R::Alive | R::Awake | R::Conscious => C::BodyDown,
            R::Hands1 | R::Hands2 => C::BodyNoHands,
            R::Legs | R::CanLift => C::BodyWeak,
            R::Voice | R::Air => C::BodyHurt,
            R::Light => C::PlaceDark,
            R::PatientUnseen => C::ThingNotSeen,
            R::NoInstrument | R::NoMaterial => C::ThingNoTool,
            R::NoPatient | R::Partner | R::Listener | R::Audience => C::ThingNone,
            R::PatientNear => C::ThingNoReach,
            _ => C::ThingUnfit,
        }
    }
}

fn caps_ok(c: &PafClass, x: &PafFacts) -> bool {
    c.species == Caps::Any || x.caps.as_ref().is_none_or(|s| s.contains(&c.species))
}

fn kind_ok(k: PatientKind, e: EKind, is_self: bool) -> bool {
    match k {
        PatientKind::None => true,
        PatientKind::SelfOnly => is_self,
        PatientKind::Other | PatientKind::Child | PatientKind::SelfOrOther => e == EKind::Person,
        PatientKind::Beast => e == EKind::Beast,
        PatientKind::Corpse => e == EKind::Corpse,
        PatientKind::Thing => e == EKind::Thing,
        PatientKind::Place => e == EKind::Place,
        PatientKind::ThingOrPlace => matches!(e, EKind::Thing | EKind::Place),
    }
}

/// Judge a frame: None = allowed.
pub fn judge(f: &PafFrame, x: &PafFacts) -> Option<PReason> {
    use PReason as R;
    let Some(c) = class(&f.cls) else { return Some(R::Unknown) };
    if !caps_ok(c, x) {
        return Some(R::Species);
    }
    let needs: BTreeSet<&str> = c.needs.iter().map(String::as_str).collect();
    let body = [("alive", R::Alive), ("awake", R::Awake), ("conscious", R::Conscious), ("hands1", R::Hands1), ("hands2", R::Hands2), ("legs", R::Legs), ("voice", R::Voice), ("air", R::Air), ("light", R::Light), ("literate", R::Literate), ("can_lift", R::CanLift)];
    for (flag, r) in body {
        let checked = needs.contains(flag) || flag == "alive";
        if !checked {
            continue;
        }
        let bad = match flag {
            "hands1" => x.hands_free.map_or(x.flag_false(flag), |h| h < 1),
            "hands2" => x.hands_free.map_or(x.flag_false(flag), |h| h < 2),
            _ => x.flag_false(flag),
        };
        if bad {
            return Some(r);
        }
    }
    // Patient kind.
    let is_self = f.patient_is_self();
    match c.patient {
        PatientKind::SelfOnly if f.patient.is_some() && !is_self => return Some(R::PatientSelfOnly),
        PatientKind::Other | PatientKind::Child | PatientKind::Beast | PatientKind::Corpse if is_self => return Some(R::PatientOtherOnly),
        PatientKind::Other | PatientKind::Child | PatientKind::Beast | PatientKind::Corpse | PatientKind::Thing | PatientKind::Place | PatientKind::ThingOrPlace if f.patient.is_none() => return Some(R::NoPatient),
        _ => {}
    }
    if let Some(vis) = &x.visible {
        let roles = [f.patient.clone().filter(|_| !is_self), f.instrument.clone(), f.material.clone(), f.recipient.map(Ent::Actor)];
        if roles.iter().flatten().any(|e| !vis.contains(e)) {
            return Some(R::PatientUnseen);
        }
    }
    if let Some(p) = &f.patient {
        if let Some(k) = x.kinds.get(p) {
            if !kind_ok(c.patient, *k, is_self) {
                return Some(R::PatientKind);
            }
        }
        if !c.patient_props.is_empty() {
            if let Some(props) = x.props_of.get(p) {
                if !c.patient_props.iter().all(|pp| props.contains(pp)) {
                    return Some(R::PatientUnfit);
                }
            }
        }
    }
    for (flag, r) in [("patient_near", R::PatientNear), ("patient_consent", R::PatientConsent), ("patient_alive", R::PatientAlive), ("patient_held", R::PatientHeld), ("patient_dead", R::PatientDead)] {
        if needs.contains(flag) && x.flag_false(flag) {
            return Some(r);
        }
    }
    // People.
    let other_patient = f.patient.as_ref().is_some_and(|p| matches!(p, Ent::Actor(a) if *a != f.actor));
    if needs.contains("partner") {
        let has = f.recipient.is_some() || other_patient || x.partners.as_ref().is_none_or(|p| p.iter().any(|a| *a != f.actor));
        if !has {
            return Some(R::Partner);
        }
    }
    if needs.contains("listener") {
        let known = x.partners.is_some() || x.audience.is_some();
        let has = f.recipient.is_some() || x.partners.as_ref().is_some_and(|p| !p.is_empty()) || x.audience.as_ref().is_some_and(|p| !p.is_empty());
        if known && !has {
            return Some(R::Listener);
        }
    }
    if needs.contains("audience") && x.audience.as_ref().is_some_and(|a| a.iter().all(|w| *w == f.actor)) {
        return Some(R::Audience);
    }
    // Instruments, material, place (variant overrides).
    let variant = variant_of(c, f, x);
    let v = variant.as_ref().and_then(|n| c.variants.get(n));
    if !c.instrument.is_empty() && f.instrument.is_none() && x.has_any(&c.instrument) == Some(false) {
        return Some(R::NoInstrument);
    }
    let material = v.map(|v| &v.material).filter(|m| !m.is_empty()).unwrap_or(&c.material);
    if !material.is_empty() && f.material.is_none() && x.has_any(material) == Some(false) {
        return Some(R::NoMaterial);
    }
    let place = v.map(|v| &v.place).filter(|m| !m.is_empty()).unwrap_or(&c.place);
    if !place.is_empty() && x.place_any(place) == Some(false) {
        return Some(R::NoPlace);
    }
    // Other flags.
    for (flag, r) in [("fasting", R::Fasting), ("rite_here", R::RiteHere)] {
        if needs.contains(flag) && x.flag_false(flag) {
            return Some(r);
        }
    }
    if needs.contains("destination_known") {
        let named = x.customs.as_ref().is_some_and(|cu| sacred_named(cu, f.topic.as_deref().unwrap_or("")));
        if f.destination.is_none() && !named && x.flag_false("destination_known") {
            return Some(R::DestinationKnown);
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------
// Conditions, check, cost (s13 8.3.5, 8.3.6)
// ---------------------------------------------------------------------------------------------

/// Conditions of an act: world conditions plus instrument / no_tool / partner / sacred / self_target /
/// custom_known | custom_strange.
pub fn conditions(c: &PafClass, f: &PafFrame, x: &PafFacts, state: Option<CustomState>) -> BTreeSet<String> {
    let mut s = x.conditions.clone();
    if f.instrument.is_some() || (!c.instrument_opt.is_empty() && x.has_any(&c.instrument_opt) == Some(true)) {
        s.insert("instrument".into());
    }
    if !c.instrument.is_empty() && f.instrument.is_none() && x.has_any(&c.instrument) == Some(false) {
        s.insert("no_tool".into());
    }
    if f.recipient.is_some() || x.partners.as_ref().is_some_and(|p| p.iter().any(|a| *a != f.actor)) {
        s.insert("partner".into());
    }
    if x.place.as_ref().is_some_and(|p| p.contains("sacred")) || f.destination.as_ref().is_some_and(|d| x.sacred_ids.contains(d)) {
        s.insert("sacred".into());
    }
    if f.patient_is_self() {
        s.insert("self_target".into());
    }
    match state {
        Some(CustomState::Known) => {
            s.insert("custom_known".into());
        }
        Some(CustomState::Strange) => {
            s.insert("custom_strange".into());
        }
        None => {}
    }
    s
}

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

pub fn topic_skill(topic: &str) -> Option<SkillId> {
    let t = topic.to_lowercase();
    TOPIC_SKILL.iter().filter(|(s, _)| t.contains(s)).max_by_key(|(s, _)| (s.len(), std::cmp::Reverse(*s))).map(|(_, k)| *k)
}

/// The check of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PCheck {
    None,
    Skill(CheckSpec),
    Opposed(CheckSpec),
}

/// Whom the act is done with or against: first of partners, recipient, patient (kind other) other than the
/// actor.
fn partner_of(c: &PafClass, f: &PafFrame, x: &PafFacts) -> Option<ActorId> {
    let mut cand: Vec<ActorId> = x.partners.clone().unwrap_or_default();
    cand.extend(f.recipient);
    if c.patient == PatientKind::Other {
        if let Some(Ent::Actor(a)) = &f.patient {
            cand.push(*a);
        }
    }
    cand.into_iter().find(|a| *a != f.actor)
}

/// Opponent: the first partner ('partner_of'). An act shown to an audience (tricks) that has none is up
/// against the first who watches it; he only watches, so he stays in the audience.
pub fn opponent(c: &PafClass, f: &PafFrame, x: &PafFacts) -> Option<ActorId> {
    partner_of(c, f, x).or_else(|| {
        let shown = c.needs.iter().any(|n| n == "audience");
        x.audience.iter().filter(|_| shown).flatten().copied().find(|a| *a != f.actor)
    })
}

pub fn check_of(c: &PafClass, f: &PafFrame, x: &PafFacts, conds: &BTreeSet<String>) -> PCheck {
    let skill = if c.topic_skill { f.topic.as_deref().and_then(topic_skill).or(c.skill) } else { c.skill };
    let Some(skill) = skill else { return PCheck::None };
    let harder = c.harder.iter().filter(|h| conds.contains(*h)).count() as i32;
    let easier = c.easier.iter().filter(|h| conds.contains(*h)).count() as i32;
    let mut spec = CheckSpec::plain(skill, c.diff.harder(harder - easier));
    if c.versus.is_some() || c.topic_skill {
        if let Some(o) = opponent(c, f, x) {
            spec.versus = Some(if c.topic_skill { skill } else { c.versus.unwrap_or(skill) });
            spec.opponent = Some(o);
            return PCheck::Opposed(spec);
        }
    }
    PCheck::Skill(spec)
}

/// Minutes of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PCost {
    pub minutes: f64,
    pub met: Met,
    pub process: bool,
    pub passive: bool,
}

/// Cost (tempo > 0 required).
pub fn cost(c: &PafClass, f: &PafFrame, x: &PafFacts, variant: Option<&str>) -> Option<PCost> {
    if !(x.tempo > 0.0) || !x.tempo.is_finite() {
        return None;
    }
    let v = variant.and_then(|n| c.variants.get(n));
    let (typ, lo, hi) = v.and_then(|v| v.work_min).unwrap_or(c.work_min);
    let met = v.and_then(|v| v.met).unwrap_or(c.met);
    let fixed = match c.duration {
        Some(DurationKey::FastDays) => x.customs.as_ref().map(|cu| f64::from(cu.fast_days) * x.day_min),
        Some(DurationKey::MourningDays) => x.customs.as_ref().map(|cu| f64::from(cu.mourning_days) * x.day_min),
        Some(DurationKey::WalkDestination) => x.dest_km.map(|km| km / (WALK_KMH * WALK_H_PER_DAY) * x.day_min),
        None => None,
    };
    let minutes = match fixed {
        Some(m) => m.clamp(lo, hi),
        None => {
            let inst_opt = v.map(|v| &v.instrument_opt).filter(|o| !o.is_empty()).unwrap_or(&c.instrument_opt);
            let mut helpers = 0;
            if !inst_opt.is_empty() && (f.instrument.is_some() || x.has_any(inst_opt) == Some(true)) {
                helpers += 1;
            }
            let partner = f.recipient.is_some() || x.partners.as_ref().is_some_and(|p| p.iter().any(|a| *a != f.actor));
            if partner && c.easier.iter().any(|e| e == "partner") {
                helpers += 1;
            }
            let mut m = typ / x.tempo;
            for _ in 0..helpers {
                m /= FASTER;
            }
            m.clamp(lo, hi)
        }
    };
    let minutes = r2(minutes);
    Some(PCost { minutes, met, process: c.process_always || minutes > x.step_min, passive: c.passive })
}

// ---------------------------------------------------------------------------------------------
// Grade and resolve (s13 8.3.7, 8.3.8)
// ---------------------------------------------------------------------------------------------

/// Grade of an act.
pub fn grade_of(c: &PafClass, degree: Option<i8>, won: Option<bool>, custom_hit: bool) -> Grade {
    if let Some(d) = degree {
        if d == -3 {
            if c.fx.contains_key(&Grade::Harm) {
                return Grade::Harm;
            }
            if c.fx.contains_key(&Grade::Spoil) {
                return Grade::Spoil;
            }
        }
    }
    if let Some(w) = won {
        return if w { Grade::Win } else { Grade::Lose };
    }
    match degree {
        None => full(c, custom_hit),
        Some(d) if d >= 2 => full(c, custom_hit),
        Some(1) => Grade::Part,
        Some(-2) if c.fx.contains_key(&Grade::Spoil) => Grade::Spoil,
        _ => Grade::Fail,
    }
}

fn full(c: &PafClass, custom_hit: bool) -> Grade {
    if custom_hit && c.fx.contains_key(&Grade::FullCustom) {
        Grade::FullCustom
    } else {
        Grade::Full
    }
}

/// fx rows of a grade with fallbacks (part/win/full+custom -> full; lose -> fail).
pub fn fx_rows(c: &PafClass, g: Grade) -> &[FxRow] {
    if let Some(r) = c.fx.get(&g) {
        return r;
    }
    let fb = match g {
        Grade::Part | Grade::Win | Grade::FullCustom => Some(Grade::Full),
        Grade::Lose => Some(Grade::Fail),
        _ => None,
    };
    fb.and_then(|g| c.fx.get(&g)).map_or(&[], Vec::as_slice)
}

/// A society qualification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PQual {
    pub key: String,
    /// None = rumour only.
    pub event: Option<LawEvent>,
}

fn offence_of(s: &str) -> Option<Offence> {
    Some(match s {
        "struck" => Offence::Struck,
        "stole" => Offence::Stole,
        "insulted" => Offence::Insulted,
        "wounded" => Offence::Wounded,
        "trespass" => Offence::Trespass,
        _ => return None,
    })
}

/// Qualifications of an act per the society table.
pub fn society_of(c: &PafClass, f: &PafFrame, x: &PafFacts, state: Option<CustomState>) -> Vec<PQual> {
    let me = f.actor;
    let owned_other = |e: &Option<Ent>| e.as_ref().and_then(|e| x.owners.get(e)).is_some_and(|o| *o != me);
    let public = x.audience.as_ref().is_some_and(|a| a.iter().any(|w| *w != me));
    let hears = x.flags.get("hears").copied().unwrap_or(true);
    let mut out = Vec::new();
    for key in &c.society {
        let Some(row) = society_table().get(key) else { continue };
        let (hit, victim): (bool, Option<Ent>) = match row.when.as_str() {
            w if w.starts_with("law_bans:") => (x.bans.contains(&w["law_bans:".len()..]), None),
            "patient_no_consent" => (x.flag_false("patient_consent") && f.patient.is_some() && !f.patient_is_self(), f.patient.clone()),
            "patient_owned_other" => (owned_other(&f.patient), f.patient.as_ref().and_then(|p| x.owners.get(p)).map(|o| Ent::Actor(*o))),
            "material_owned_other" => (owned_other(&f.material), f.material.as_ref().and_then(|p| x.owners.get(p)).map(|o| Ent::Actor(*o))),
            "patient_hears" => (f.patient.is_some() && hears, f.patient.clone()),
            "recipient_hears" => (f.recipient.is_some() && hears, f.recipient.map(Ent::Actor)),
            "custom_strange_public" => (state == Some(CustomState::Strange) && public, None),
            "officiant_missing_public" => (x.flag_false("officiant") && public, None),
            "place_owned_other" => {
                let pl = x.place_id.map(Ent::Place);
                (owned_other(&pl), pl.as_ref().and_then(|p| x.owners.get(p)).map(|o| Ent::Actor(*o)))
            }
            "destination_closed" => (x.flag_true("destination_closed"), f.destination.clone()),
            _ => (false, None),
        };
        if hit {
            let event = row.offence.as_deref().and_then(offence_of).map(|o| LawEvent::new(o, me, victim));
            out.push(PQual { key: key.clone(), event });
        }
    }
    out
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

impl PResult {
    fn refused(r: PReason, minutes: f64) -> PResult {
        PResult { done: Some(false), reason: Some(r), delegate: None, grade: None, variant: None, custom: None, minutes, process: false, passive: false, met: None, degree: None, won: None, omen: None, plan: Vec::new(), conditions: BTreeSet::new(), effects: Vec::new(), traces: Vec::new(), quals: Vec::new(), gaps: Vec::new() }
    }
    fn gap(g: Gap) -> PResult {
        let mut r = PResult::refused(PReason::Unknown, 0.0);
        r.reason = None;
        r.gaps = vec![g];
        r
    }
}

/// Resolve an act: judge, roll through the physics port, graded fx.
pub fn resolve(f: &PafFrame, x: &PafFacts, phys: &dyn Physics, rc: &RollCtx) -> PResult {
    let Some(c) = class(&f.cls) else { return PResult::refused(PReason::Unknown, 0.0) };
    if let Some(r) = judge(f, x) {
        let m = if r.no_attempt() { 0.0 } else { c.work_min.1 };
        let mut out = PResult::refused(r, m);
        out.effects.push(SocEffect::Time { who: f.actor, seconds: m * 60.0 });
        return out;
    }
    if let Some(d) = &c.delegate {
        let mut out = PResult::refused(PReason::Unknown, 0.0);
        out.done = None;
        out.reason = None;
        out.delegate = Some(d.clone());
        return out;
    }
    let variant = variant_of(c, f, x);
    let state = state_of(c, f, x, variant.as_deref());
    let conds = conditions(c, f, x, state);
    let Some(pc) = cost(c, f, x, variant.as_deref()) else { return PResult::refused(PReason::Tempo, 0.0) };
    let check = check_of(c, f, x, &conds);
    let opp = opponent(c, f, x);
    // s13 invariant 7: a missing skill sheet is a Gap, never a guessed roll.
    let plain = |s: &CheckSpec| phys.check(f.actor, s, &rc.key("check")).map(Degree::value);
    let (degree, won) = match &check {
        PCheck::None => (None, None),
        PCheck::Skill(s) => match plain(s) {
            Some(d) => (Some(d), None),
            None => return PResult::gap(Gap::new("sheet", &["skill"])),
        },
        PCheck::Opposed(s) => match s.opponent {
            // An opponent without a sheet is the same gap: never a contest won against nobody.
            Some(o) => match phys.opposed(f.actor, o, s, &rc.key("opposed")) {
                Some((d, _, w)) => (Some(d.value()), Some(w)),
                None => return PResult::gap(Gap::new("sheet", &["skill"])),
            },
            None => match plain(s) {
                Some(d) => (Some(d), None),
                None => return PResult::gap(Gap::new("sheet", &["skill"])),
            },
        },
    };
    // Contest classes with fx win/lose grade by the contest; others ignore 'won'.
    let has_wl = c.fx.contains_key(&Grade::Win) || c.fx.contains_key(&Grade::Lose);
    let grade = grade_of(c, degree, won.filter(|_| has_wl), state == Some(CustomState::Known));
    let me = Ent::Actor(f.actor);
    let mut partners: Vec<ActorId> = x.partners.clone().unwrap_or_default();
    partners.extend(f.recipient);
    partners.extend(partner_of(c, f, x));
    partners.retain(|a| *a != f.actor);
    partners.sort();
    partners.dedup();
    let audience: Vec<ActorId> = {
        let mut a: Vec<ActorId> = x.audience.clone().unwrap_or_default().into_iter().filter(|w| *w != f.actor && !partners.contains(w)).collect();
        a.sort();
        a.dedup();
        a
    };
    let omen = if c.custom == Some(CustomKey::Divination) {
        let h = x.omen.unwrap_or_else(|| u64::from(phys.die(&rc.key("omen"), 1_000_000)));
        Some(omen_of(h, degree.unwrap_or(2)).to_string())
    } else {
        None
    };
    let winner = match won {
        Some(true) => Some(me.clone()),
        Some(false) => opp.map(Ent::Actor),
        None => None,
    };
    let role_ent = |r: PRole| f.role(r, x);
    let mut eff = vec![SocEffect::Time { who: f.actor, seconds: pc.minutes * 60.0 }];
    for row in fx_rows(c, grade) {
        let whos: Vec<Ent> = match row.who {
            FxWho::Actor => vec![me.clone()],
            FxWho::Partners => partners.iter().map(|a| Ent::Actor(*a)).collect(),
            FxWho::Audience => audience.iter().map(|a| Ent::Actor(*a)).collect(),
            FxWho::Patient => role_ent(PRole::Patient).into_iter().collect(),
            FxWho::Instrument => role_ent(PRole::Instrument).into_iter().collect(),
            FxWho::Material => role_ent(PRole::Material).into_iter().collect(),
            FxWho::Source => role_ent(PRole::Source).into_iter().collect(),
            FxWho::Destination => role_ent(PRole::Destination).into_iter().collect(),
            FxWho::Recipient => role_ent(PRole::Recipient).into_iter().collect(),
            FxWho::Place => role_ent(PRole::Place).into_iter().collect(),
        };
        let delta = match row.delta.as_str() {
            "mode" => variant.clone().unwrap_or_default(),
            "omen" => omen.clone().unwrap_or_else(|| "unclear".into()),
            "topic" => f.topic.clone().unwrap_or_default(),
            "winner" => winner.as_ref().map(ent_key).unwrap_or_default(),
            d => match PRole::from_key(d) {
                Some(r) if r != PRole::Actor => role_ent(r).map_or_else(|| d.to_string(), |e| ent_key(&e)),
                _ => d.to_string(),
            },
        };
        for w in whos {
            if row.what == FxWhat::Owner {
                // The stake goes into the winner's hand. It becomes his only when it was a contestant's (the
                // actor's or any partner's) or nobody's to lose: a third person's thing changes hands but
                // keeps its owner (DECISIONS.md 27).
                let Some(Ent::Actor(a)) = &winner else { continue };
                eff.push(SocEffect::Item { item: w.clone(), from: None, to: Ent::Actor(*a), slot: Some("hand".into()) });
                if x.owners.get(&w).is_none_or(|o| *o == f.actor || partners.contains(o)) {
                    eff.push(SocEffect::Owner { item: w, to: Some(*a) });
                }
                continue;
            }
            eff.push(SocEffect::Fx { who: w, what: row.what.key().to_string(), key: row.key.clone(), delta: delta.clone() });
        }
    }
    let done = !matches!(grade, Grade::Fail | Grade::Lose);
    // Uses consumed when done or spoilt.
    if done || grade == Grade::Spoil {
        for (role, n) in &c.uses {
            if let Some(e) = role_ent(*role) {
                eff.push(SocEffect::Fx { who: e, what: "used".into(), key: role.key().into(), delta: n.to_string() });
            }
        }
    }
    if let Some(m) = &c.made {
        if matches!(grade, Grade::Full | Grade::FullCustom | Grade::Part) {
            eff.push(SocEffect::Made { by: f.actor, spec: m.clone(), on: None, vals: vals(vec![("grade", Val::Text(grade.key().into()))]) });
        }
    }
    if let Some(s) = c.skill {
        eff.push(SocEffect::SkillUsed { who: f.actor, skill: s });
    }
    let mut traces = Vec::new();
    if grade != Grade::Fail {
        let tlist = variant.as_ref().and_then(|n| c.variants.get(n)).and_then(|v| v.traces.clone()).unwrap_or_else(|| c.traces.clone());
        for t in tlist {
            // s13 invariant 7: a trace the table does not know is a Gap, never a guessed life.
            let Ok(fade_min) = trace_life_min(&t) else { return PResult::gap(Gap::new("trace_table", &[t.as_str()])) };
            traces.push(Trace { place: x.place_id, kind: t, on: None, by: f.actor, fade_min, strength: 0.5, meaning: None });
        }
    }
    let quals = society_of(c, f, x, state);
    PResult {
        done: Some(done),
        reason: None,
        delegate: None,
        grade: Some(grade),
        variant,
        custom: state,
        minutes: pc.minutes,
        process: pc.process,
        passive: pc.passive,
        met: Some(pc.met),
        degree,
        won,
        omen,
        plan: plan_of(c, f, x),
        conditions: conds,
        effects: eff,
        traces,
        quals,
        gaps: Vec::new(),
    }
}

/// Menu rows: own classes with at least one matching cue and the species able, ranked by hits then id.
pub fn offer_rows(cues: &BTreeSet<String>, x: &PafFacts) -> Vec<OfferRow> {
    let mut rows: Vec<OfferRow> = catalogue()
        .iter()
        .filter(|c| c.delegate.is_none() && caps_ok(c, x))
        .filter_map(|c| {
            let hits = c.cues.iter().filter(|q| cues.contains(*q)).count() as i32;
            (hits > 0).then(|| OfferRow { cls: c.id(), target: None, score: hits })
        })
        .collect();
    sort_offers(&mut rows);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::{ItemId, PersonId};

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    /// The hand-over and owner rows of a dice game of person 1 with 'partners', person 2 the opponent, for a
    /// stake of 'owner'.
    fn stake_rows(partners: &[ActorId], owner: Option<ActorId>, won: bool) -> Vec<SocEffect> {
        let stake = Ent::Item(ItemId(4));
        let mut f = PafFrame::new("dice", p(1));
        f.recipient = Some(p(2));
        f.material = Some(stake.clone());
        let mut x = PafFacts { partners: Some(partners.to_vec()), ..PafFacts::default() };
        x.owners.extend(owner.map(|o| (stake, o)));
        let phys = FixedPhysics { versus_won: Some(won), ..FixedPhysics::degree(Degree::Success) };
        let r = resolve(&f, &x, &phys, &RollCtx::new(FAMILY, "dice", p(1), None, 1000, 7));
        assert_eq!(r.grade, Some(if won { Grade::Win } else { Grade::Lose }), "{r:?}");
        r.effects.into_iter().filter(|e| matches!(e, SocEffect::Item { .. } | SocEffect::Owner { .. })).collect()
    }

    fn handed(to: ActorId) -> SocEffect {
        SocEffect::Item { item: Ent::Item(ItemId(4)), from: None, to: Ent::Actor(to), slot: Some("hand".into()) }
    }

    #[test]
    fn a_stake_is_handed_to_the_winner_with_its_ownership() {
        for (won, winner) in [(true, p(1)), (false, p(2))] {
            let owned = SocEffect::Owner { item: Ent::Item(ItemId(4)), to: Some(winner) };
            for owner in [None, Some(p(1)), Some(p(2))] {
                assert_eq!(stake_rows(&[p(2)], owner, won), [handed(winner), owned.clone()], "won={won} owner={owner:?}");
            }
        }
    }

    #[test]
    fn a_stake_of_any_partner_becomes_the_winners() {
        // Person 3 plays too, though the roll is against person 2: what he staked is his to lose.
        for (won, winner) in [(true, p(1)), (false, p(2))] {
            let owned = SocEffect::Owner { item: Ent::Item(ItemId(4)), to: Some(winner) };
            assert_eq!(stake_rows(&[p(2), p(3)], Some(p(3)), won), [handed(winner), owned], "won={won}");
        }
    }

    #[test]
    fn a_stake_of_a_third_person_keeps_its_owner() {
        for (won, winner) in [(true, p(1)), (false, p(2))] {
            assert_eq!(stake_rows(&[p(2)], Some(p(3)), won), [handed(winner)], "won={won}");
        }
    }

    #[test]
    fn every_trace_of_the_catalogue_has_a_row_and_an_unknown_one_has_no_life() {
        for c in catalogue() {
            for t in c.traces.iter().chain(c.variants.values().filter_map(|v| v.traces.as_ref()).flatten()) {
                assert!(trace_life_min(t).is_ok(), "{}: {t}", c.name);
            }
        }
        assert_eq!(trace_life_min("smoke_smell"), Ok(360.0));
        let e = trace_life_min("smoke_smel").unwrap_err();
        assert!(e.contains("smoke_smel"), "{e}");
    }

    #[test]
    fn a_trace_row_with_an_unknown_base_or_sense_does_not_parse() {
        let row = |base: &str, sense: &str| serde_json::from_str::<TraceDef>(&format!(r#"{{"base":"{base}","sense":"{sense}"}}"#));
        assert_eq!(row("debris", "see").unwrap(), TraceDef { base: TraceBase::Debris, sense: TraceSense::See });
        assert!(row("debris", "hear").is_err());
        assert!(row("rubble", "see").is_err());
    }
}
