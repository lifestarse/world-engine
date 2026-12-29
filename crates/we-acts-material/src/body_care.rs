//! Family BODY_CARE (s12 3.2): own body, care of others, home upkeep, treatment, childbirth, beast
//! self-care. Fully data-driven (128 classes, ATUS 01/02/03/04 codes) with symbolic effect
//! magnitudes: the family never computes numbers; the receiving subsystem (body, space, items) turns
//! "restore / improve / set:x" into numbers (s12 8: one table owned by s06).
//!
//! Taxonomy: ATUS (American Time Use Survey, BLS) activity codes 01 personal care, 0201 housework,
//! 03 caring for household members, 04 caring for non-household members.

use crate::common::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_contracts::actions::EntityId;
use we_core::id::ActorId;
use we_core::scale::{Degree, Difficulty};

/// Each matching helper divides time by this (s12 3.2.1 FASTER) [unverified: author's estimate].
pub const FASTER: f64 = 1.5;

/// Capabilities a human has when the actor's caps are unknown.
pub const HUMAN_CAPS: &[&str] = &["any", "hands", "mouth", "speech", "lactation"];

/// Body-layer precondition keys, judged in this order.
pub const BODY_KEYS: &[&str] = &[
    "awake", "conscious", "hands1", "hands2", "not_in_water", "can_lift", "lactating", "in_labor", "actor_adult", "literate", "is_dressed", "is_shod",
    "is_wet", "has_beard", "long_hair", "need_bladder", "need_bowel", "nausea",
];
/// Place-layer precondition keys.
pub const PLACE_KEYS: &[&str] = &["openable_near", "bed_here", "text_here", "light"];
/// Refusals that happen before any attempt (no time, no witnesses).
pub const NO_ATTEMPT: &[&str] = &["unknown", "species", "patient_unseen", "patient_self_only", "patient_other_only", "no_patient", "awake", "conscious", "alive"];

/// Time of a class in minutes: typical, low, high (invariant lo <= typ <= hi).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkMin(pub f64, pub f64, pub f64);

/// Unattended tail of a class (drying).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tail {
    pub prim: String,
    pub work_min: WorkMin,
    #[serde(default)]
    pub faster: Vec<String>,
}

/// One body-care class record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BcClass {
    #[serde(default)]
    pub atus: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub patient: Option<String>,
    #[serde(default = "hands")]
    pub species: String,
    #[serde(default = "default_needs")]
    pub needs: Vec<String>,
    #[serde(default)]
    pub instrument: Vec<String>,
    #[serde(default)]
    pub instrument_opt: Vec<String>,
    #[serde(default)]
    pub material: Vec<String>,
    #[serde(default)]
    pub material_opt: Vec<String>,
    #[serde(default)]
    pub place: Vec<String>,
    #[serde(default)]
    pub place_opt: Vec<String>,
    pub plan: Vec<Vec<String>>,
    pub work_min: WorkMin,
    #[serde(default = "hand_work")]
    pub met: String,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default = "easy")]
    pub diff: String,
    #[serde(default)]
    pub harder: Vec<String>,
    #[serde(default)]
    pub easier: Vec<String>,
    #[serde(default)]
    pub faster: Vec<String>,
    #[serde(default)]
    pub scale: Option<String>,
    #[serde(default)]
    pub fx: BTreeMap<String, Vec<Vec<String>>>,
    #[serde(default)]
    pub uses: BTreeMap<String, u32>,
    #[serde(default)]
    pub made: Option<String>,
    #[serde(default)]
    pub reveal: Option<String>,
    #[serde(default)]
    pub sign: BTreeMap<String, String>,
    #[serde(default)]
    pub traces: Vec<String>,
    #[serde(default)]
    pub society: Vec<String>,
    #[serde(default)]
    pub cues: Vec<String>,
    #[serde(default)]
    pub process: Option<Tail>,
    /// \[NEW\] The act is its own result (a stretch, a look at the child): it promises no change of the world, of a body or
    /// of another person, so it is done though no store keeps anything of it.
    #[serde(default)]
    pub own_result: bool,
    /// \[NEW\] The verb of the world that does this act.
    #[serde(default)]
    pub verb: Option<String>,
    #[serde(default)]
    pub process_always: bool,
}

fn hands() -> String {
    "hands".into()
}
fn default_needs() -> Vec<String> {
    vec!["awake".into(), "conscious".into()]
}
fn hand_work() -> String {
    "hand_work".into()
}
fn easy() -> String {
    "easy".into()
}

/// Life class of a trace in the body-care and trades trace tables. The set is closed (s12 3.2.1):
/// a table row with any other word does not parse.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceLife {
    Minutes,
    Hours,
    Days,
    Weeks,
    Season,
}

/// Sense words of the body-care trace table (s12 3.2.1: See | Smell | Touch); any other is refused at load.
pub const TRACE_SENSES: &[&str] = &["see", "smell", "touch"];

/// One body-care trace kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BcTrace {
    pub sense: String,
    pub fade: String,
    pub life: TraceLife,
}

/// The body-care tables.
#[derive(Clone, Debug, PartialEq)]
pub struct BcData {
    /// Keyed "body_care.<name>".
    pub classes: BTreeMap<String, BcClass>,
    pub traces: BTreeMap<String, BcTrace>,
}

pub const FILES: [&str; 5] = [
    include_str!("../data/body_care_self.json"),
    include_str!("../data/body_care_care.json"),
    include_str!("../data/body_care_home.json"),
    include_str!("../data/body_care_treat.json"),
    include_str!("../data/body_care_beast.json"),
];
pub const TRACES_JSON: &str = include_str!("../data/body_care_traces.json");

impl BcData {
    pub fn parse(files: &[&str], traces: &str) -> Result<BcData, String> {
        let mut classes = BTreeMap::new();
        for f in files {
            let m: BTreeMap<String, BcClass> = serde_json::from_str(f).map_err(|e| format!("body care: {e}"))?;
            for (k, c) in m {
                let id = format!("body_care.{k}");
                if classes.insert(id.clone(), c).is_some() {
                    return Err(format!("duplicate class {id}"));
                }
            }
        }
        let traces: BTreeMap<String, BcTrace> = serde_json::from_str(traces).map_err(|e| format!("body care traces: {e}"))?;
        let d = BcData { classes, traces };
        let e = d.validate();
        if e.is_empty() {
            Ok(d)
        } else {
            Err(e.join("; "))
        }
    }

    /// Data invariants (s12 6.1, 6.2).
    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        for (t, d) in &self.traces {
            if !TRACE_SENSES.contains(&d.sense.as_str()) {
                e.push(format!("trace {t}: unknown sense {:?}", d.sense));
            }
        }
        for (id, c) in &self.classes {
            let WorkMin(t, lo, hi) = c.work_min;
            if !(lo > 0.0 && lo <= t && t <= hi) {
                e.push(format!("{id}: work_min must satisfy 0 < lo <= typ <= hi"));
            }
            if c.atus.len() != 6 || !c.atus.bytes().all(|b| b.is_ascii_digit()) {
                e.push(format!("{id}: bad ATUS code {}", c.atus));
            }
            for st in &c.plan {
                if st.first().and_then(|p| we_acts::Prim::from_key(p)).is_none() {
                    e.push(format!("{id}: unknown primitive {:?}", st.first()));
                }
            }
            if let Some(t) = &c.process {
                if we_acts::Prim::from_key(&t.prim).is_none() {
                    e.push(format!("{id}: unknown tail primitive {}", t.prim));
                }
            }
            if met_of(&c.met).is_none() {
                e.push(format!("{id}: unknown MET key {}", c.met));
            }
            if let Some(s) = &c.skill {
                if skill_of(s).is_none() {
                    e.push(format!("{id}: unknown skill {s}"));
                }
            }
            if difficulty_of(&c.diff).is_none() {
                e.push(format!("{id}: unknown difficulty {}", c.diff));
            }
            for t in &c.traces {
                if !self.traces.contains_key(t) {
                    e.push(format!("{id}: unknown trace {t}"));
                }
            }
            for g in c.fx.keys() {
                if !["full", "part", "fail", "spoil", "harm"].contains(&g.as_str()) {
                    e.push(format!("{id}: bad grade {g}"));
                }
            }
            if species_need(&c.species).is_none() {
                e.push(format!("{id}: unknown species cap {}", c.species));
            }
        }
        e
    }
}

fn species_need(s: &str) -> Option<&'static str> {
    ["any", "hands", "mouth", "tongue", "fur", "speech", "lactation", "paws_or_mouth"].into_iter().find(|x| *x == s)
}

static DATA: OnceLock<Result<BcData, String>> = OnceLock::new();

/// The embedded tables (checked by the tests).
#[allow(clippy::panic)]
pub fn data() -> &'static BcData {
    match DATA.get_or_init(|| BcData::parse(&FILES, TRACES_JSON)) {
        Ok(d) => d,
        Err(e) => panic!("embedded body-care tables are invalid: {e}"),
    }
}

/// Facts (s12 3.2.1): everything optional; ABSENT = unknown and never forbids.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BcFacts {
    pub actor: ActorId,
    /// None = human.
    #[serde(default)]
    pub caps: Option<BTreeSet<String>>,
    /// Tri-state precondition flags (absent = unknown).
    #[serde(default)]
    pub flags: BTreeMap<String, bool>,
    #[serde(default)]
    pub hands_free: Option<u8>,
    #[serde(default)]
    pub visible: Option<BTreeSet<EntityId>>,
    /// Props of reachable things and substances.
    #[serde(default)]
    pub have: Option<BTreeSet<String>>,
    #[serde(default)]
    pub place: Option<BTreeSet<String>>,
    #[serde(default)]
    pub place_id: Option<EntityId>,
    #[serde(default)]
    pub conditions: BTreeSet<String>,
    #[serde(default = "one")]
    pub tempo: f64,
    #[serde(default = "one")]
    pub amount: f64,
    #[serde(default)]
    pub step_min: Option<f64>,
}

fn one() -> f64 {
    1.0
}

impl BcFacts {
    pub fn new(actor: ActorId) -> BcFacts {
        BcFacts { actor, caps: None, flags: BTreeMap::new(), hands_free: None, visible: None, have: None, place: None, place_id: None, conditions: BTreeSet::new(), tempo: 1.0, amount: 1.0, step_min: None }
    }
    /// flag(key): hands1/hands2 from hands_free when known, else the tri-state flag.
    pub fn flag(&self, key: &str) -> Option<bool> {
        match (key, self.hands_free) {
            ("hands1", Some(h)) => Some(h >= 1),
            ("hands2", Some(h)) => Some(h >= 2),
            _ => self.flags.get(key).copied(),
        }
    }
}

/// A typed frame: class plus role bindings by role name ("patient", "instrument", "material", "place").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BcFrame {
    pub class: String,
    #[serde(default)]
    pub roles: BTreeMap<String, EntityId>,
}

impl BcFrame {
    pub fn new(class: &str) -> BcFrame {
        let class = if class.starts_with("body_care.") { class.to_string() } else { format!("body_care.{class}") };
        BcFrame { class, roles: BTreeMap::new() }
    }
    #[must_use]
    pub fn with(mut self, role: &str, id: EntityId) -> BcFrame {
        self.roles.insert(role.to_string(), id);
        self
    }
}

/// Grades of body care (Full, Part, Fail, Spoil, Harm) on the shared scale.
pub fn grade_of(c: &BcClass, degree: Option<Degree>) -> Grade {
    match degree.map(Degree::value) {
        None | Some(3) | Some(2) => Grade::Good,
        Some(1) => Grade::Poor,
        Some(-3) => {
            if c.fx.contains_key("harm") {
                Grade::Harm
            } else if c.fx.contains_key("spoil") {
                Grade::Spoil
            } else {
                Grade::Fail
            }
        }
        Some(_) => Grade::Fail,
    }
}

/// Name of a grade in the fx tables.
pub fn grade_key(g: Grade) -> &'static str {
    match g {
        Grade::Good => "full",
        Grade::Poor => "part",
        Grade::Spoil => "spoil",
        Grade::Harm => "harm",
        Grade::Fail | Grade::Impossible => "fail",
    }
}

/// species_ok(class, caps).
pub fn species_ok(species: &str, caps: Option<&BTreeSet<String>>) -> bool {
    let have: BTreeSet<String> = match caps {
        None => HUMAN_CAPS.iter().map(|s| s.to_string()).collect(),
        Some(c) => c.iter().cloned().chain(std::iter::once("any".to_string())).collect(),
    };
    match species {
        "paws_or_mouth" => ["hands", "paws", "mouth"].iter().any(|k| have.contains(*k)),
        s => have.contains(s),
    }
}

fn missing_any(want: &[String], have: Option<&BTreeSet<String>>) -> bool {
    match have {
        None => false,
        Some(h) => !want.is_empty() && !want.iter().any(|w| h.contains(w)),
    }
}

/// Default patient binding: actor for self kinds and wounds, the place for place kinds.
pub fn bind(c: &BcClass, frame: &BcFrame, facts: &BcFacts) -> BcFrame {
    let mut f = frame.clone();
    if !f.roles.contains_key("patient") {
        match c.patient.as_deref().unwrap_or("self") {
            "self" | "self_or_other" | "wound" => {
                f.roles.insert("patient".into(), EntityId::Actor(facts.actor));
            }
            "place" | "thing_or_place" => {
                if let Some(p) = &facts.place_id {
                    f.roles.insert("patient".into(), p.clone());
                }
            }
            _ => {}
        }
    }
    f
}

/// judge (s12 3.2.2): the first hit wins; physical impossibility only.
pub fn judge_reason(frame: &BcFrame, facts: &BcFacts) -> Option<String> {
    let Some(c) = data().classes.get(&frame.class) else { return Some("unknown".into()) };
    if !species_ok(&c.species, facts.caps.as_ref()) {
        return Some("species".into());
    }
    let f = bind(c, frame, facts);
    let me = EntityId::Actor(facts.actor);
    for key in std::iter::once("alive").chain(BODY_KEYS.iter().copied()) {
        if (key == "alive" || c.needs.iter().any(|n| n == key)) && facts.flag(key) == Some(false) {
            return Some(key.into());
        }
    }
    let patient = f.roles.get("patient");
    match c.patient.as_deref().unwrap_or("self") {
        "self" if patient.is_some_and(|p| *p != me) => return Some("patient_self_only".into()),
        "other" if patient == Some(&me) => return Some("patient_other_only".into()),
        "other" | "thing" | "thing_or_place" if patient.is_none() => return Some("no_patient".into()),
        _ => {}
    }
    if let Some(vis) = &facts.visible {
        for r in ["patient", "instrument", "material"] {
            if let Some(e) = f.roles.get(r) {
                if *e != me && !vis.contains(e) && Some(e) != facts.place_id.as_ref() {
                    return Some("patient_unseen".into());
                }
            }
        }
    }
    for n in &c.needs {
        if (n.starts_with("patient_") || ["foreign_body", "dislocation", "envenomed", "newborn_cord"].contains(&n.as_str())) && facts.flag(n) == Some(false) {
            return Some(n.clone());
        }
    }
    if missing_any(&c.instrument, facts.have.as_ref()) {
        return Some("no_instrument".into());
    }
    if missing_any(&c.material, facts.have.as_ref()) {
        return Some("no_material".into());
    }
    if missing_any(&c.place, facts.place.as_ref()) {
        return Some("no_place".into());
    }
    for n in &c.needs {
        if PLACE_KEYS.contains(&n.as_str()) && facts.flag(n) == Some(false) {
            return Some(n.clone());
        }
    }
    for n in &c.needs {
        if facts.flag(n) == Some(false) {
            return Some(n.clone());
        }
    }
    None
}

/// The conditions in force (s12 3.2.2 shift).
pub fn conditions(c: &BcClass, f: &BcFrame, facts: &BcFacts) -> BTreeSet<String> {
    let mut cond = facts.conditions.clone();
    if let Some(h) = &facts.have {
        if !c.instrument_opt.is_empty() && !c.instrument_opt.iter().any(|x| h.contains(x)) {
            cond.insert("no_tool".into());
        }
        if !c.material_opt.is_empty() && !c.material_opt.iter().any(|x| h.contains(x)) {
            cond.insert("no_material".into());
        }
        for e in &c.easier {
            if let Some(x) = e.strip_prefix("material:") {
                if h.contains(x) {
                    cond.insert(e.clone());
                }
            }
        }
    }
    if f.roles.get("patient") == Some(&EntityId::Actor(facts.actor)) {
        cond.insert("self_target".into());
    }
    cond
}

/// Difficulty steps: harder hits minus easier hits.
pub fn steps(harder: &[String], easier: &[String], cond: &BTreeSet<String>) -> i32 {
    harder.iter().filter(|h| cond.contains(*h)).count() as i32 - easier.iter().filter(|e| cond.contains(*e)).count() as i32
}

/// check_spec (None for skill-less classes, s12 7.5).
pub fn check_spec(frame: &BcFrame, facts: &BcFacts) -> Option<CheckSpec> {
    let c = data().classes.get(&frame.class)?;
    let skill = skill_of(c.skill.as_deref()?)?;
    let f = bind(c, frame, facts);
    let s = steps(&c.harder, &c.easier, &conditions(c, &f, facts));
    Some(CheckSpec::new(skill, shift_difficulty(difficulty_of(&c.diff).unwrap_or(Difficulty::Easy), s)))
}

/// Number of matching helpers.
pub fn helpers(faster: &[String], c_instr: &[String], c_mat: &[String], facts: &BcFacts) -> i32 {
    let mut n = 0;
    for h in faster {
        let hit = match h.as_str() {
            "instrument" => facts.have.as_ref().is_some_and(|hv| c_instr.iter().any(|x| hv.contains(x))),
            "material" => facts.have.as_ref().is_some_and(|hv| c_mat.iter().any(|x| hv.contains(x))),
            p => p.strip_prefix("place:").is_some_and(|x| facts.place.as_ref().is_some_and(|pl| pl.contains(x))),
        };
        if hit {
            n += 1;
        }
    }
    n
}

/// Cost in minutes of a class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BcCost {
    pub minutes: f64,
    pub met: String,
    pub process: bool,
    /// (primitive, minutes) of an unattended tail.
    #[serde(default)]
    pub tail: Option<(String, f64)>,
}

/// minutes = clamp(typ * amount / tempo / 1.5^helpers, lo, hi * max(1, amount)).
pub fn minutes_of(w: WorkMin, amount: f64, tempo: f64, helpers: i32) -> f64 {
    let WorkMin(t, lo, hi) = w;
    let m = t * amount / tempo / we_core::math::powi(FASTER, helpers);
    m.clamp(lo, hi * amount.max(1.0))
}

/// cost (s12 3.2.2). Tempo <= 0 is an error.
pub fn cost(frame: &BcFrame, facts: &BcFacts) -> Result<BcCost, String> {
    let c = data().classes.get(&frame.class).ok_or("unknown class")?;
    if !(facts.tempo > 0.0) {
        return Err("tempo must be > 0".into());
    }
    let instr: Vec<String> = c.instrument_opt.iter().chain(&c.instrument).cloned().collect();
    let mat: Vec<String> = c.material_opt.iter().chain(&c.material).cloned().collect();
    let amount = if c.scale.is_some() { facts.amount.max(0.0) } else { 1.0 };
    let minutes = minutes_of(c.work_min, amount, facts.tempo, helpers(&c.faster, &instr, &mat, facts));
    let process = c.process_always || facts.step_min.is_some_and(|s| minutes > s);
    let tail = c.process.as_ref().map(|t| {
        let WorkMin(ty, lo, hi) = t.work_min;
        let h = helpers(&t.faster, &instr, &mat, facts);
        (t.prim.clone(), (ty / we_core::math::powi(FASTER, h)).clamp(lo, hi))
    });
    Ok(BcCost { minutes, met: c.met.clone(), process, tail })
}

/// Substitute role names in the fx rows: who role -> bound id, delta "head:role" -> "head:<id>".
pub fn effects_of(rows: &[Vec<String>], roles: &BTreeMap<String, EntityId>, actor: ActorId) -> Vec<MatEffect> {
    let lookup = |r: &str| -> Option<EntityId> {
        if r == "actor" {
            Some(EntityId::Actor(actor))
        } else {
            roles.get(r).cloned()
        }
    };
    rows.iter()
        .filter(|r| r.len() >= 3)
        .map(|r| {
            let who = lookup(&r[0]);
            let mut key = r[2].clone();
            if let Some((head, role)) = key.split_once(':') {
                if let Some(id) = lookup(role) {
                    key = format!("{head}:{}", ent_key(&id));
                }
            }
            let mut delta = r.get(3).cloned().unwrap_or_default();
            if let Some((head, role)) = delta.split_once(':') {
                if let Some(id) = lookup(role) {
                    delta = format!("{head}:{}", ent_key(&id));
                }
            } else if let Some(id) = lookup(&delta) {
                delta = ent_key(&id);
            }
            MatEffect::Symbolic { who, role: r[0].clone(), what: r[1].clone(), key, delta }
        })
        .collect()
}

/// The common result shape of body care and trades (s12 3.2.2 resolve).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CareResult {
    /// Some(true) done, Some(false) not done, None = handed to another family (trades refs).
    pub done: Option<bool>,
    #[serde(default)]
    pub grade: Option<Grade>,
    #[serde(default)]
    pub reason: Option<String>,
    pub plan: Vec<(String, Vec<String>, f64)>,
    pub minutes: f64,
    pub met: String,
    pub process: bool,
    #[serde(default)]
    pub tail: Option<(String, f64)>,
    pub effects: Vec<MatEffect>,
    pub signs: Vec<(Sense, String)>,
    pub quals: Vec<SocialQual>,
    pub uses: BTreeMap<String, u32>,
    #[serde(default)]
    pub made: Option<String>,
    #[serde(default)]
    pub reveal: Option<String>,
    /// The chained steps this act hands over and did not run itself, in plan order: a sibling
    /// family's class ("body_care:shave_other") or another trades class ("tr.take_payment"). Related
    /// classes of the data's 'refs' column are not steps and are not listed.
    #[serde(default)]
    pub refs: Vec<String>,
    #[serde(default)]
    pub check: Option<CheckSpec>,
}

fn signs(c: &BcClass, class_id: &str) -> Vec<(Sense, String)> {
    let mut v: Vec<(Sense, String)> = ["see", "hear", "smell"].iter().filter_map(|s| c.sign.get(*s).map(|t| (Sense::of(s).unwrap_or(Sense::Sight), t.clone()))).collect();
    if v.is_empty() {
        v.push((Sense::Sight, class_id.to_string()));
    }
    v
}

/// Hours a life class of the body-care and trades trace tables lasts.
pub(crate) fn trace_hours(life: &TraceLife) -> f64 {
    match life {
        TraceLife::Minutes => 0.25,
        TraceLife::Hours => 6.0,
        TraceLife::Days => 72.0,
        TraceLife::Weeks => 336.0,
        TraceLife::Season => 2160.0,
    }
}

/// resolve(class, frame, facts, degree) (s12 3.2.2). A skill class needs a degree (error otherwise).
pub fn resolve(frame: &BcFrame, facts: &BcFacts, degree: Option<Degree>) -> Result<CareResult, String> {
    let c = data().classes.get(&frame.class);
    if let Some(reason) = judge_reason(frame, facts) {
        let lo = c.map_or(0.0, |c| c.work_min.1);
        let minutes = if NO_ATTEMPT.contains(&reason.as_str()) || c.is_none() { 0.0 } else { lo };
        return Ok(CareResult {
            done: Some(false),
            grade: None,
            reason: Some(reason),
            plan: Vec::new(),
            minutes,
            met: c.map_or_else(|| "stand".to_string(), |c| c.met.clone()),
            process: false,
            tail: None,
            effects: Vec::new(),
            signs: if minutes > 0.0 { c.map(|c| signs(c, &frame.class)).unwrap_or_default() } else { Vec::new() },
            quals: Vec::new(),
            uses: BTreeMap::new(),
            made: None,
            reveal: None,
            refs: Vec::new(),
            check: None,
        });
    }
    let Some(c) = c else { return Err("unknown class".into()) };
    if c.skill.is_some() && degree.is_none() {
        return Err(format!("{}: a skill class needs a rolled degree", frame.class));
    }
    let f = bind(c, frame, facts);
    let grade = grade_of(c, degree);
    let cst = cost(&f, facts)?;
    let used = matches!(grade, Grade::Good | Grade::Poor | Grade::Spoil);
    let key = grade_key(grade);
    let rows = match c.fx.get(key) {
        Some(r) => r.clone(),
        None if grade == Grade::Poor => c.fx.get("full").cloned().unwrap_or_default(),
        None => Vec::new(),
    };
    let mut effects = vec![MatEffect::Time { who: facts.actor, seconds: cst.minutes * 60.0 }];
    effects.extend(effects_of(&rows, &f.roles, facts.actor));
    if grade != Grade::Fail {
        for t in &c.traces {
            let d = data().traces.get(t).ok_or_else(|| format!("{}: unknown trace {t}", frame.class))?;
            effects.push(MatEffect::Trace {
                place: facts.place_id.clone(),
                kind: t.clone(),
                sense: Sense::of(&d.sense).ok_or_else(|| format!("trace {t}: unknown sense {:?}", d.sense))?,
                fade_h: trace_hours(&d.life),
                by: facts.actor,
            });
        }
    }
    let me = EntityId::Actor(facts.actor);
    let patient = f.roles.get("patient").cloned();
    let mut quals = Vec::new();
    for k in &c.society {
        let fires = match k.as_str() {
            k if k.starts_with("public_") => facts.flags.get("public") == Some(&true),
            "touch_unasked" => patient.as_ref().is_some_and(|p| *p != me) && facts.flags.get("patient_consent") == Some(&false),
            "medical_harm" => grade == Grade::Harm,
            "dump_in_common" => facts.flags.get("common_place") == Some(&true),
            "touch_unasked_exempt" => false,
            _ => true,
        };
        if fires {
            let victim = patient.clone().filter(|p| *p != me);
            quals.push(SocialQual::new(QualKind::Law, k, facts.actor).victim(victim));
        }
    }
    for q in &quals {
        effects.push(MatEffect::Qual(q.clone()));
    }
    let mut uses = BTreeMap::new();
    if used {
        for (role, n) in &c.uses {
            if let Some(id) = f.roles.get(role) {
                uses.insert(ent_key(id), *n);
                effects.push(MatEffect::Consumed { thing: id.clone(), kg: None, count: Some(*n as i32) });
            }
        }
    }
    let done = grade.done();
    if done {
        if let Some(m) = &c.made {
            let mut t = MadeThing::new(m, 0.0);
            t.at = facts.place_id.clone();
            effects.push(MatEffect::Made(t));
        }
    }
    let n = c.plan.len().max(1) as f64;
    let plan = c.plan.iter().map(|st| (st[0].clone(), st[1..].to_vec(), 1.0 / n)).collect();
    let tail = if used { cst.tail.clone() } else { None };
    if let Some((_, m)) = &tail {
        effects.push(MatEffect::Process { left_s: m * 60.0, attend: false, then: Vec::new() });
    }
    Ok(CareResult {
        done: Some(done),
        grade: Some(grade),
        reason: None,
        plan,
        minutes: cst.minutes,
        met: cst.met,
        process: cst.process,
        tail,
        effects,
        signs: signs(c, &frame.class),
        quals,
        uses,
        made: if done { c.made.clone() } else { None },
        reveal: if done { c.reveal.clone() } else { None },
        refs: Vec::new(),
        check: check_spec(&f, facts),
    })
}

/// offer_rows(cues, caps, own): classes with species_ok and cue hits, sorted by (-hits, id).
pub fn offer_rows(cues: &BTreeSet<String>, caps: Option<&BTreeSet<String>>, limit: usize) -> Vec<(String, usize)> {
    let mut rows: Vec<(String, usize)> = data()
        .classes
        .iter()
        .filter(|(_, c)| species_ok(&c.species, caps))
        .map(|(id, c)| (id.clone(), c.cues.iter().filter(|q| cues.contains(*q)).count()))
        .filter(|(_, h)| *h > 0)
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows.truncate(limit);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::actions::TargetRef;
    use we_core::id::{ItemId, PersonId};

    fn me() -> ActorId {
        ActorId::Person(PersonId(1))
    }
    fn other() -> EntityId {
        TargetRef::Actor(ActorId::Person(PersonId(2)))
    }

    #[test]
    fn tables_validate() {
        let d = data();
        assert_eq!(d.classes.len(), 128);
        assert!(d.validate().is_empty());
    }

    #[test]
    fn an_unknown_trace_life_is_refused() {
        assert_eq!(trace_hours(&data().traces["wallow_pit"].life), 2160.0);
        let mut traces: serde_json::Value = serde_json::from_str(TRACES_JSON).unwrap();
        assert!(BcData::parse(&FILES, &traces.to_string()).is_ok());
        // "day" is not "days": the row must not quietly last a season.
        traces["wallow_pit"]["life"] = "day".into();
        let err = BcData::parse(&FILES, &traces.to_string()).unwrap_err();
        assert!(err.contains("body care traces") && err.contains("`day`"), "{err}");
    }

    #[test]
    fn an_unknown_trace_sense_is_refused() {
        for s in TRACE_SENSES {
            assert!(Sense::of(s).is_some(), "{s}");
        }
        // No sense at all, and a sense a body-care trace cannot have (s12 3.2.1).
        for bad in ["sihgt", "", "hear"] {
            let mut traces: serde_json::Value = serde_json::from_str(TRACES_JSON).unwrap();
            traces["wallow_pit"]["sense"] = bad.into();
            let err = BcData::parse(&FILES, &traces.to_string()).unwrap_err();
            assert_eq!(err, format!("trace wallow_pit: unknown sense {bad:?}"));
        }
    }

    #[test]
    fn body_first_and_unknown_facts_never_forbid() {
        let f = BcFacts::new(me());
        assert_eq!(judge_reason(&BcFrame::new("wash_hands"), &f), None);
        let mut f2 = f.clone();
        f2.flags.insert("awake".into(), false);
        f2.have = Some(BTreeSet::new());
        assert_eq!(judge_reason(&BcFrame::new("shave"), &f2).as_deref(), Some("awake"));
        assert_eq!(judge_reason(&BcFrame::new("no_such"), &f).as_deref(), Some("unknown"));
    }

    #[test]
    fn patient_kinds() {
        let f = BcFacts::new(me());
        assert_eq!(judge_reason(&BcFrame::new("wash_self").with("patient", other()), &f).as_deref(), Some("patient_self_only"));
        assert_eq!(judge_reason(&BcFrame::new("wake_other").with("patient", TargetRef::Actor(me())), &f).as_deref(), Some("patient_other_only"));
        assert_eq!(judge_reason(&BcFrame::new("wake_other"), &f).as_deref(), Some("no_patient"));
        let mut f2 = f.clone();
        f2.visible = Some(BTreeSet::new());
        assert_eq!(judge_reason(&BcFrame::new("wake_other").with("patient", other()), &f2).as_deref(), Some("patient_unseen"));
    }

    #[test]
    fn harder_conditions_raise_difficulty() {
        let mut f = BcFacts::new(me());
        let a = check_spec(&BcFrame::new("shave"), &f).unwrap().difficulty;
        f.conditions.insert("dark".into());
        f.conditions.insert("cold_hands".into());
        let b = check_spec(&BcFrame::new("shave"), &f).unwrap().difficulty;
        assert!(b > a);
        assert!(check_spec(&BcFrame::new("wash_hands"), &f).is_none());
    }

    #[test]
    fn tempo_process_and_helpers() {
        let mut f = BcFacts::new(me());
        let base = cost(&BcFrame::new("dry_self"), &f).unwrap().minutes;
        f.place = Some(["fire".to_string()].into_iter().collect());
        let fast = cost(&BcFrame::new("dry_self"), &f).unwrap().minutes;
        assert!(fast < base);
        f.tempo = 0.5;
        assert!(cost(&BcFrame::new("dry_self"), &f).unwrap().minutes > fast);
        f.step_min = Some(1.0);
        assert!(cost(&BcFrame::new("dry_self"), &f).unwrap().process);
        f.tempo = 0.0;
        assert!(cost(&BcFrame::new("dry_self"), &f).is_err());
    }

    #[test]
    fn every_degree_maps_and_skill_needs_degree() {
        let f = BcFacts::new(me());
        assert!(resolve(&BcFrame::new("shave"), &f, None).is_err());
        for d in Degree::ALL {
            let r = resolve(&BcFrame::new("shave"), &f, Some(d)).unwrap();
            assert!(r.grade.is_some());
            assert_eq!(r.done, Some(r.grade.unwrap().done()));
        }
        let fail = resolve(&BcFrame::new("shave"), &f, Some(Degree::Failure)).unwrap();
        assert!(!fail.effects.iter().any(|e| matches!(e, MatEffect::Trace { .. })));
        let a = resolve(&BcFrame::new("shave"), &f, Some(Degree::Success)).unwrap();
        let b = resolve(&BcFrame::new("shave"), &f, Some(Degree::Success)).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn role_substitution_and_refusal_costs() {
        let f = BcFacts::new(me());
        let r = resolve(&BcFrame::new("feed_other").with("patient", other()).with("material", TargetRef::Item(ItemId(4))), &f, Some(Degree::Great)).unwrap();
        assert!(r.effects.iter().any(|e| matches!(e, MatEffect::Symbolic { who: Some(w), delta, .. } if *w == other() && delta == "portion:t4")));
        let no = resolve(&BcFrame::new("wake_other"), &f, None).unwrap();
        assert_eq!(no.minutes, 0.0);
        let mut f2 = f.clone();
        f2.have = Some(BTreeSet::new());
        let tried = resolve(&BcFrame::new("cut_hair"), &f2, Some(Degree::Success)).unwrap();
        assert_eq!(tried.reason.as_deref(), Some("no_instrument"));
        assert!(tried.minutes > 0.0);
    }

    #[test]
    fn society_qualifies() {
        let mut f = BcFacts::new(me());
        f.flags.insert("patient_consent".into(), false);
        let r = resolve(&BcFrame::new("wake_other").with("patient", other()), &f, None).unwrap();
        assert!(r.quals.iter().any(|q| q.key == "touch_unasked"));
        assert_eq!(r.done, Some(true));
    }

    #[test]
    fn offer_by_cues() {
        let cues: BTreeSet<String> = ["sleepy".to_string()].into_iter().collect();
        let rows = offer_rows(&cues, None, 5);
        assert!(rows.iter().any(|(id, _)| id == "body_care.sleep"));
    }
}
