//! Family TRADES (s12 3.4): occupational work (O*NET work activities, ATUS 05).
//!
//! Mostly a ROUTER: a work key (own class tr.*, DWA id like 4.A.1.a.1.I01.D01, ATUS code 0501xx,
//! IWA id or GWA id) maps to an own trades class or to a class of another family
//! ("<family>:<class>"), plus extra requirements (tool, place, material) beyond the class. Jobs
//! whose things do not exist in the world (computer, aircraft) refuse by themselves
//! ("no_tool:computer").
//!
//! Citation: O*NET 29.0 Database, O*NET Resource Center (US DOL/ETA), CC BY 4.0. ATUS = American
//! Time Use Survey Activity Lexicon (BLS). The GWA and ATUS 05 tables are embedded; the large DWA,
//! IWA and DWA-rule tables are a hash-checked data pack (data/onet with index.json, s12 8):
//! 'TradesPack::from_dir' / 'from_pack', or 'TradesPack::embedded()' with feature "onet-embedded".
//! 'TradesPack::tag' applies the DWA tagging rules (crate::rx) to any work title.

use crate::body_care::{grade_key, minutes_of, steps, trace_hours, CareResult, TraceLife, WorkMin};
use crate::common::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_contracts::actions::EntityId;
use we_core::id::ActorId;
use we_core::scale::{Degree, Difficulty};

/// Menu rows offered (s12 3.4 OFFER_N).
pub const OFFER_N: usize = 6;
/// Maximum plan expansion depth.
pub const MAX_DEPTH: usize = 3;
/// Refusals with no attempt.
pub const NO_ATTEMPT: &[&str] = &[
    "unknown",
    "species",
    "alive",
    "awake",
    "conscious",
    "no_patient",
    "patient_unseen",
    "no_recipient",
    "recipient_unseen",
    "delegate",
];
const BODY: &[&str] = &[
    "awake",
    "conscious",
    "hands1",
    "hands2",
    "standing",
    "can_lift",
    "voice",
];
const MIND: &[&str] = &["light", "literate", "numerate", "knows_two_langs"];
/// Sibling families a ref may name.
pub const REF_FAMILIES: &[&str] = &[
    "body_care",
    "craft",
    "elements",
    "food",
    "land_animals",
    "motion",
    "talk_society",
    "things_exchange",
    "violence",
];

pub const CLASSES_JSON: &str = include_str!("../data/trades_classes.json");
pub const WORLD_JSON: &str = include_str!("../data/trades_world.json");
pub const TRACES_JSON: &str = include_str!("../data/trades_traces.json");
pub const GWA_TSV: &str = include_str!("../data/trades_gwa.tsv");
pub const ATUS_TSV: &str = include_str!("../data/trades_atus05.tsv");

/// Society qualification record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SocRow {
    pub key: String,
    #[serde(default)]
    pub law: Option<String>,
    /// always | not_permitted | no_authority | no_consent | no_authority_no_consent | no_claim.
    #[serde(default = "always")]
    pub when: String,
}

fn always() -> String {
    "always".into()
}

/// A made product of a trade class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Made {
    pub name: String,
    pub kind: String,
    pub mass_kg: f64,
    #[serde(default = "full_part")]
    pub on: Vec<String>,
    /// \[NEW\] Role of the thing that gives the mass; None = the first role of 'uses'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

fn full_part() -> Vec<String> {
    vec!["full".into(), "part".into()]
}

/// One trades class record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TradesClass {
    pub domain: String,
    #[serde(default = "atus_default")]
    pub atus: String,
    #[serde(default = "none_s")]
    pub patient: String,
    #[serde(default = "hands")]
    pub species: String,
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default)]
    pub tool: Vec<String>,
    #[serde(default)]
    pub tool_opt: Vec<String>,
    #[serde(default)]
    pub material: Vec<String>,
    #[serde(default)]
    pub material_opt: Vec<String>,
    #[serde(default)]
    pub place: Vec<String>,
    #[serde(default)]
    pub place_opt: Vec<String>,
    #[serde(default)]
    pub people: Option<String>,
    pub plan: Vec<Vec<String>>,
    #[serde(default)]
    pub refs: Vec<String>,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default = "easy")]
    pub diff: String,
    #[serde(default)]
    pub harder: Vec<String>,
    #[serde(default)]
    pub easier: Vec<String>,
    #[serde(default = "wm")]
    pub work_min: WorkMin,
    #[serde(default)]
    pub scale: bool,
    #[serde(default = "hand_work")]
    pub met: String,
    #[serde(default)]
    pub faster: Vec<String>,
    #[serde(default)]
    pub made: Option<Made>,
    #[serde(default)]
    pub fx: BTreeMap<String, Vec<Vec<String>>>,
    #[serde(default)]
    pub uses: BTreeMap<String, u32>,
    #[serde(default)]
    pub sign: BTreeMap<String, String>,
    #[serde(default)]
    pub traces: Vec<String>,
    #[serde(default)]
    pub society: Vec<SocRow>,
    #[serde(default)]
    pub cues: Vec<String>,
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

fn atus_default() -> String {
    "050101".into()
}
fn none_s() -> String {
    "none".into()
}
fn hands() -> String {
    "hands".into()
}
fn easy() -> String {
    "easy".into()
}
fn hand_work() -> String {
    "hand_work".into()
}
fn wm() -> WorkMin {
    WorkMin(10.0, 1.0, 60.0)
}

impl TradesClass {
    /// Whether this class delegates (only tr.shift: household "work").
    pub fn delegates(&self) -> bool {
        self.domain == "shift"
            && self.plan.len() == 1
            && self.plan[0].first().map(String::as_str) == Some("keep_doing")
    }
    /// A permissive base record for Ref classes (species any, no needs).
    fn permissive() -> TradesClass {
        TradesClass {
            domain: "ref".into(),
            atus: atus_default(),
            patient: none_s(),
            species: "any".into(),
            needs: Vec::new(),
            tool: Vec::new(),
            tool_opt: Vec::new(),
            material: Vec::new(),
            material_opt: Vec::new(),
            place: Vec::new(),
            place_opt: Vec::new(),
            people: None,
            plan: Vec::new(),
            refs: Vec::new(),
            skill: None,
            diff: easy(),
            harder: Vec::new(),
            easier: Vec::new(),
            work_min: wm(),
            scale: false,
            met: hand_work(),
            faster: Vec::new(),
            made: None,
            fx: BTreeMap::new(),
            uses: BTreeMap::new(),
            sign: BTreeMap::new(),
            traces: Vec::new(),
            society: Vec::new(),
            cues: Vec::new(),
            own_result: false,
            verb: None,
            process_always: false,
        }
    }
}

/// Where a work key leads.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Own(String),
    Ref { family: String, class: String },
}

impl Target {
    /// "tr.x" -> Own; "family:class" -> Ref.
    pub fn parse(s: &str) -> Option<Target> {
        if let Some((f, c)) = s.split_once(':') {
            if REF_FAMILIES.contains(&f) && !c.is_empty() {
                return Some(Target::Ref {
                    family: f.into(),
                    class: c.into(),
                });
            }
            return None;
        }
        s.starts_with("tr.").then(|| Target::Own(s.to_string()))
    }
    pub fn key(&self) -> String {
        match self {
            Target::Own(c) => c.clone(),
            Target::Ref { family, class } => format!("{family}:{class}"),
        }
    }
}

/// A trace kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrTrace {
    pub sense: String,
    pub fade: String,
    pub life: TraceLife,
}

/// world.json maps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct World {
    pub props: Vec<String>,
    pub items: BTreeMap<String, Vec<String>>,
    pub kinds: BTreeMap<String, Vec<String>>,
    pub places: BTreeMap<String, Vec<String>>,
    pub workplaces: BTreeMap<String, Vec<String>>,
    pub occupations: BTreeMap<String, Vec<String>>,
}

/// A table row of work keys (ATUS, GWA, IWA, DWA) with extra requirements.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyRow {
    pub key: String,
    pub parent: Option<String>,
    pub target: Target,
    pub tool: Vec<String>,
    pub place: Vec<String>,
    pub material: Vec<String>,
    pub how: Option<String>,
    pub title: String,
}

/// The embedded trades tables.
#[derive(Clone, Debug, PartialEq)]
pub struct TradesData {
    pub classes: BTreeMap<String, TradesClass>,
    pub world: World,
    pub traces: BTreeMap<String, TrTrace>,
    pub gwa: BTreeMap<String, KeyRow>,
    pub atus: BTreeMap<String, KeyRow>,
}

fn tsv_rows(text: &str) -> Vec<Vec<String>> {
    let mut lines = text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty());
    let _header = lines.next();
    lines
        .map(|l| l.split('\t').map(|s| s.trim().to_string()).collect())
        .collect()
}

fn cell_list(s: Option<&String>) -> Vec<String> {
    s.map(|s| {
        s.split([',', '|'])
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(String::from)
            .collect()
    })
    .unwrap_or_default()
}

fn simple_rows(text: &str, what: &str) -> Result<BTreeMap<String, KeyRow>, String> {
    let mut out = BTreeMap::new();
    for r in tsv_rows(text) {
        if r.len() < 3 {
            return Err(format!("{what}: short row {r:?}"));
        }
        let target = Target::parse(&r[1]).ok_or_else(|| format!("{what}: bad target {}", r[1]))?;
        out.insert(
            r[0].clone(),
            KeyRow {
                key: r[0].clone(),
                parent: None,
                target,
                tool: Vec::new(),
                place: Vec::new(),
                material: Vec::new(),
                how: None,
                title: r[2].clone(),
            },
        );
    }
    Ok(out)
}

impl TradesData {
    pub fn parse() -> Result<TradesData, String> {
        let raw: BTreeMap<String, TradesClass> =
            serde_json::from_str(CLASSES_JSON).map_err(|e| format!("trades classes: {e}"))?;
        let classes = raw
            .into_iter()
            .map(|(k, v)| {
                (
                    if k.starts_with("tr.") {
                        k
                    } else {
                        format!("tr.{k}")
                    },
                    v,
                )
            })
            .collect();
        let world: World =
            serde_json::from_str(WORLD_JSON).map_err(|e| format!("trades world: {e}"))?;
        let traces: BTreeMap<String, TrTrace> =
            serde_json::from_str(TRACES_JSON).map_err(|e| format!("trades traces: {e}"))?;
        let d = TradesData {
            classes,
            world,
            traces,
            gwa: simple_rows(GWA_TSV, "gwa")?,
            atus: simple_rows(ATUS_TSV, "atus05")?,
        };
        let e = d.validate();
        if e.is_empty() {
            Ok(d)
        } else {
            Err(e.join("; "))
        }
    }

    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        for (id, c) in &self.classes {
            let WorkMin(t, lo, hi) = c.work_min;
            if !(lo > 0.0 && lo <= t && t <= hi) {
                e.push(format!("{id}: work_min"));
            }
            if met_of(&c.met).is_none() {
                e.push(format!("{id}: met {}", c.met));
            }
            if c.skill.as_deref().is_some_and(|s| skill_of(s).is_none()) {
                e.push(format!("{id}: skill {:?}", c.skill));
            }
            if difficulty_of(&c.diff).is_none() {
                e.push(format!("{id}: diff {}", c.diff));
            }
            for st in &c.plan {
                let Some(h) = st.first() else {
                    e.push(format!("{id}: empty step"));
                    continue;
                };
                if let Some(sub) = h.strip_prefix('@') {
                    match Target::parse(sub) {
                        Some(Target::Own(o)) if !self.classes.contains_key(&o) => {
                            e.push(format!("{id}: unknown sub {o}"))
                        }
                        None => e.push(format!("{id}: bad sub {sub}")),
                        _ => {}
                    }
                } else if we_acts::Prim::from_key(h).is_none() {
                    e.push(format!("{id}: unknown primitive {h}"));
                }
            }
            for r in &c.refs {
                if Target::parse(r).is_none() {
                    e.push(format!("{id}: bad ref {r}"));
                }
            }
            for t in &c.traces {
                if !self.traces.contains_key(t) {
                    e.push(format!("{id}: unknown trace {t}"));
                }
            }
            for s in &c.society {
                if ![
                    "always",
                    "not_permitted",
                    "no_authority",
                    "no_consent",
                    "no_authority_no_consent",
                    "no_claim",
                ]
                .contains(&s.when.as_str())
                {
                    e.push(format!("{id}: when {}", s.when));
                }
            }
            let known = |p: &String| {
                self.world.props.contains(p)
                    || self.world.items.contains_key(p)
                    || self
                        .world
                        .items
                        .values()
                        .chain(self.world.kinds.values())
                        .any(|v| v.contains(p))
            };
            for p in c.tool.iter().chain(&c.tool_opt) {
                if !known(p) {
                    e.push(format!("{id}: tool prop {p} not in world props"));
                }
            }
        }
        for row in self.gwa.values().chain(self.atus.values()) {
            if let Target::Own(c) = &row.target {
                if !self.classes.contains_key(c) {
                    e.push(format!("{}: unknown class {c}", row.key));
                }
            }
        }
        e
    }
}

static DATA: OnceLock<Result<TradesData, String>> = OnceLock::new();

/// The embedded tables.
#[allow(clippy::panic)]
pub fn data() -> &'static TradesData {
    match DATA.get_or_init(TradesData::parse) {
        Ok(d) => d,
        Err(e) => panic!("embedded trades tables are invalid: {e}"),
    }
}

/// The optional O*NET pack: DWA and IWA rows (2087 + 332 rows in the full tables).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TradesPack {
    pub dwa: BTreeMap<String, KeyRow>,
    pub iwa: BTreeMap<String, KeyRow>,
    /// DWA tagging rules (dwa_rules.tsv), in file order; empty when the pack was parsed without them.
    pub rules: Vec<DwaRule>,
}

/// Kind of a DWA tagging rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    /// The first matching rule in file order sets the class.
    Cls,
    /// Every matching rule adds a requirement ("tool:x", "place:x", "material:x").
    Req,
}

/// One row of dwa_rules.tsv (s12 3.4: the provenance of the cls and requirement columns of dwa.tsv).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DwaRule {
    pub id: String,
    pub kind: RuleKind,
    pub pattern: String,
    pub value: String,
}

impl DwaRule {
    /// Compile the pattern (Python re.search semantics over the lower-cased title).
    pub fn rx(&self) -> Result<crate::rx::Rx, String> {
        crate::rx::Rx::new(&self.pattern).map_err(|e| format!("rule {}: {e}", self.id))
    }
}

/// [NEW] The result of tagging a DWA title with the rules: target class, requirements and the
/// rule id that set the class ("iwa" when no class rule matched and the IWA default was used).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tagged {
    pub target: Target,
    pub req: Req,
    pub how: String,
}

/// File names of the O*NET part of the world data pack (s12 8: loaded from data files with a checksum).
pub const PACK_FILES: [&str; 3] = ["dwa.tsv", "iwa.tsv", "dwa_rules.tsv"];

/// Row counts of the full O*NET 29.0 tables (s12 6.2).
pub const DWA_ROWS: usize = 2087;
pub const IWA_ROWS: usize = 332;
pub const DWA_RULE_ROWS: usize = 203;

impl TradesPack {
    /// Parse dwa.tsv (dwa iwa gwa cls tool place material how title) and iwa.tsv (iwa gwa cls title).
    pub fn parse(dwa_tsv: &str, iwa_tsv: &str) -> Result<TradesPack, String> {
        let mut p = TradesPack::default();
        for r in tsv_rows(dwa_tsv) {
            if r.len() < 9 {
                return Err(format!("dwa: short row {:?}", r.first()));
            }
            let target =
                Target::parse(&r[3]).ok_or_else(|| format!("dwa {}: bad target {}", r[0], r[3]))?;
            p.dwa.insert(
                r[0].clone(),
                KeyRow {
                    key: r[0].clone(),
                    parent: Some(r[1].clone()),
                    target,
                    tool: cell_list(r.get(4)),
                    place: cell_list(r.get(5)),
                    material: cell_list(r.get(6)),
                    how: r.get(7).filter(|s| !s.is_empty()).cloned(),
                    title: r[8].clone(),
                },
            );
        }
        for r in tsv_rows(iwa_tsv) {
            if r.len() < 4 {
                return Err(format!("iwa: short row {:?}", r.first()));
            }
            let target =
                Target::parse(&r[2]).ok_or_else(|| format!("iwa {}: bad target {}", r[0], r[2]))?;
            p.iwa.insert(
                r[0].clone(),
                KeyRow {
                    key: r[0].clone(),
                    parent: Some(r[1].clone()),
                    target,
                    tool: Vec::new(),
                    place: Vec::new(),
                    material: Vec::new(),
                    how: None,
                    title: r[3].clone(),
                },
            );
        }
        Ok(p)
    }
    /// Parse dwa_rules.tsv (id kind pattern value) and attach it; every pattern must compile.
    pub fn with_rules(mut self, rules_tsv: &str) -> Result<TradesPack, String> {
        let mut rules = Vec::new();
        for r in tsv_rows(rules_tsv) {
            if r.len() < 4 {
                return Err(format!("dwa_rules: short row {:?}", r.first()));
            }
            let kind = match r[1].as_str() {
                "cls" => RuleKind::Cls,
                "req" => RuleKind::Req,
                k => return Err(format!("dwa_rules {}: bad kind {k}", r[0])),
            };
            if kind == RuleKind::Cls && Target::parse(&r[3]).is_none() {
                return Err(format!("dwa_rules {}: bad target {}", r[0], r[3]));
            }
            if kind == RuleKind::Req
                && !r[3].split_once(':').is_some_and(|(k, v)| {
                    ["tool", "place", "material"].contains(&k) && !v.is_empty()
                })
            {
                return Err(format!("dwa_rules {}: bad requirement {}", r[0], r[3]));
            }
            let rule = DwaRule {
                id: r[0].clone(),
                kind,
                pattern: r[2].clone(),
                value: r[3].clone(),
            };
            rule.rx()?;
            rules.push(rule);
        }
        self.rules = rules;
        Ok(self)
    }
}

/// Requirements a work key adds beyond its class.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Req {
    pub tool: Vec<String>,
    pub place: Vec<String>,
    pub material: Vec<String>,
}

/// A typed trades intent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TradesFrame {
    pub target: Target,
    pub key: String,
    pub req: Req,
    /// Roles by name ("patient", "recipient", "instrument"...).
    pub roles: BTreeMap<String, EntityId>,
    /// The work key when it came from a DWA / ATUS / IWA / GWA table.
    pub topic: Option<String>,
}

/// A plan step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PlanStep {
    Prim {
        prim: String,
        roles: Vec<String>,
        share: f64,
    },
    Ref {
        target: Target,
        share: f64,
    },
    Delegate,
}

/// Facts (s12 3.4.1): absent = unknown, never forbids.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TradesFacts {
    pub actor: ActorId,
    pub caps: Option<BTreeSet<String>>,
    pub flags: BTreeMap<String, bool>,
    pub hands_free: Option<u8>,
    pub visible: Option<BTreeSet<EntityId>>,
    pub have: Option<BTreeSet<String>>,
    pub place: Option<BTreeSet<String>>,
    pub place_id: Option<EntityId>,
    pub people: Option<Vec<EntityId>>,
    pub beasts: Option<Vec<EntityId>>,
    pub domains: Option<BTreeSet<String>>,
    pub on_shift: bool,
    pub subordinates: Vec<EntityId>,
    pub owed_by: Vec<EntityId>,
    pub authority: Option<bool>,
    pub permitted: Option<bool>,
    pub consent: Option<bool>,
    pub claim: Option<bool>,
    pub helpers: bool,
    pub conditions: BTreeSet<String>,
    pub tempo: f64,
    pub amount: f64,
    pub step_min: Option<f64>,
    /// \[NEW\] The things in reach with their mass, kg. None = unknown (the pure engine); the world always gives them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass_kg: Option<Vec<(EntityId, f64)>>,
}

#[cfg(test)]
mod tests;

mod routing;
pub use routing::*;

mod resolve;
pub use resolve::*;
