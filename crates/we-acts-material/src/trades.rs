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
pub const NO_ATTEMPT: &[&str] = &["unknown", "species", "alive", "awake", "conscious", "no_patient", "patient_unseen", "no_recipient", "recipient_unseen", "delegate"];
const BODY: &[&str] = &["awake", "conscious", "hands1", "hands2", "standing", "can_lift", "voice"];
const MIND: &[&str] = &["light", "literate", "numerate", "knows_two_langs"];
/// Sibling families a ref may name.
pub const REF_FAMILIES: &[&str] = &["body_care", "craft", "elements", "food", "land_animals", "motion", "talk_society", "things_exchange", "violence"];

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
        self.domain == "shift" && self.plan.len() == 1 && self.plan[0].first().map(String::as_str) == Some("keep_doing")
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
                return Some(Target::Ref { family: f.into(), class: c.into() });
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
    let mut lines = text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty());
    let _header = lines.next();
    lines.map(|l| l.split('\t').map(|s| s.trim().to_string()).collect()).collect()
}

fn cell_list(s: Option<&String>) -> Vec<String> {
    s.map(|s| s.split([',', '|']).map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect()).unwrap_or_default()
}

fn simple_rows(text: &str, what: &str) -> Result<BTreeMap<String, KeyRow>, String> {
    let mut out = BTreeMap::new();
    for r in tsv_rows(text) {
        if r.len() < 3 {
            return Err(format!("{what}: short row {r:?}"));
        }
        let target = Target::parse(&r[1]).ok_or_else(|| format!("{what}: bad target {}", r[1]))?;
        out.insert(r[0].clone(), KeyRow { key: r[0].clone(), parent: None, target, tool: Vec::new(), place: Vec::new(), material: Vec::new(), how: None, title: r[2].clone() });
    }
    Ok(out)
}

impl TradesData {
    pub fn parse() -> Result<TradesData, String> {
        let raw: BTreeMap<String, TradesClass> = serde_json::from_str(CLASSES_JSON).map_err(|e| format!("trades classes: {e}"))?;
        let classes = raw.into_iter().map(|(k, v)| (if k.starts_with("tr.") { k } else { format!("tr.{k}") }, v)).collect();
        let world: World = serde_json::from_str(WORLD_JSON).map_err(|e| format!("trades world: {e}"))?;
        let traces: BTreeMap<String, TrTrace> = serde_json::from_str(TRACES_JSON).map_err(|e| format!("trades traces: {e}"))?;
        let d = TradesData { classes, world, traces, gwa: simple_rows(GWA_TSV, "gwa")?, atus: simple_rows(ATUS_TSV, "atus05")? };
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
                        Some(Target::Own(o)) if !self.classes.contains_key(&o) => e.push(format!("{id}: unknown sub {o}")),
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
                if !["always", "not_permitted", "no_authority", "no_consent", "no_authority_no_consent", "no_claim"].contains(&s.when.as_str()) {
                    e.push(format!("{id}: when {}", s.when));
                }
            }
            let known = |p: &String| self.world.props.contains(p) || self.world.items.contains_key(p) || self.world.items.values().chain(self.world.kinds.values()).any(|v| v.contains(p));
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
            let target = Target::parse(&r[3]).ok_or_else(|| format!("dwa {}: bad target {}", r[0], r[3]))?;
            p.dwa.insert(
                r[0].clone(),
                KeyRow { key: r[0].clone(), parent: Some(r[1].clone()), target, tool: cell_list(r.get(4)), place: cell_list(r.get(5)), material: cell_list(r.get(6)), how: r.get(7).filter(|s| !s.is_empty()).cloned(), title: r[8].clone() },
            );
        }
        for r in tsv_rows(iwa_tsv) {
            if r.len() < 4 {
                return Err(format!("iwa: short row {:?}", r.first()));
            }
            let target = Target::parse(&r[2]).ok_or_else(|| format!("iwa {}: bad target {}", r[0], r[2]))?;
            p.iwa.insert(r[0].clone(), KeyRow { key: r[0].clone(), parent: Some(r[1].clone()), target, tool: Vec::new(), place: Vec::new(), material: Vec::new(), how: None, title: r[3].clone() });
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
            if kind == RuleKind::Req && !r[3].split_once(':').is_some_and(|(k, v)| ["tool", "place", "material"].contains(&k) && !v.is_empty()) {
                return Err(format!("dwa_rules {}: bad requirement {}", r[0], r[3]));
            }
            let rule = DwaRule { id: r[0].clone(), kind, pattern: r[2].clone(), value: r[3].clone() };
            rule.rx()?;
            rules.push(rule);
        }
        self.rules = rules;
        Ok(self)
    }
    /// Load the pack from a we-core DataPack (each file hash-checked against its index.json).
    pub fn from_pack(pack: &we_core::data::DataPack) -> Result<TradesPack, String> {
        let read = |n: &str| pack.read(n).map_err(|e| e.to_string());
        TradesPack::parse(&read("dwa.tsv")?, &read("iwa.tsv")?)?.with_rules(&read("dwa_rules.tsv")?)
    }
    /// Load the pack from a directory holding PACK_FILES and an index.json of their hashes
    /// (this crate ships one under data/onet).
    pub fn from_dir(dir: &std::path::Path) -> Result<TradesPack, String> {
        let pack = we_core::data::DataPack::open(dir).map_err(|e| e.to_string())?;
        TradesPack::from_pack(&pack)
    }
    /// The full O*NET tables compiled into the binary (feature "onet-embedded", off by default;
    /// s12 8 prefers the data pack). Always built for this crate's own tests, so the default test
    /// run checks it against the data files.
    #[cfg(any(test, feature = "onet-embedded"))]
    pub fn embedded() -> Result<TradesPack, String> {
        TradesPack::parse(include_str!("../data/onet/dwa.tsv"), include_str!("../data/onet/iwa.tsv"))?.with_rules(include_str!("../data/onet/dwa_rules.tsv"))
    }
    /// The directory of the O*NET pack shipped in this crate's source tree (data/onet). Only valid
    /// where the source tree is present (tests, tools); a deployed world ships its own data pack.
    pub fn bundled_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data").join("onet")
    }
    /// [NEW] Tag a work title with the rules (s12 3.4 provenance, also usable for DWA rows the
    /// table does not have): the first matching class rule sets the class, else 'iwa_default';
    /// every matching requirement rule adds its requirement. None when nothing gives a class.
    pub fn tag(&self, title: &str, iwa_default: Option<&Target>) -> Option<Tagged> {
        let low = title.to_lowercase();
        let mut cls: Option<(Target, String)> = None;
        let mut req = Req::default();
        for r in &self.rules {
            let Ok(rx) = r.rx() else { continue };
            match r.kind {
                RuleKind::Cls if cls.is_none() && rx.search(&low) => cls = Target::parse(&r.value).map(|t| (t, r.id.clone())),
                RuleKind::Req if rx.search(&low) => {
                    if let Some((k, v)) = r.value.split_once(':') {
                        let list = match k {
                            "tool" => &mut req.tool,
                            "place" => &mut req.place,
                            _ => &mut req.material,
                        };
                        if !list.iter().any(|x| x == v) {
                            list.push(v.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
        for l in [&mut req.tool, &mut req.place, &mut req.material] {
            l.sort();
        }
        let (target, how) = match cls {
            Some(c) => c,
            None => (iwa_default?.clone(), "iwa".to_string()),
        };
        Some(Tagged { target, req, how })
    }
    /// The rule-provenance check of s12 6.2 over every DWA row: the named class rule matches the
    /// title and gives the row's class, and the requirement columns equal the set of matching
    /// requirement rules. Returns one message per mismatch.
    pub fn provenance(&self) -> Vec<String> {
        let mut bad = Vec::new();
        let by_id: BTreeMap<&str, &DwaRule> = self.rules.iter().map(|r| (r.id.as_str(), r)).collect();
        let compiled: Vec<(&DwaRule, crate::rx::Rx)> = self.rules.iter().filter_map(|r| r.rx().ok().map(|x| (r, x))).collect();
        for row in self.dwa.values() {
            let low = row.title.to_lowercase();
            match row.how.as_deref() {
                Some("iwa") => {}
                Some(h) => match by_id.get(h) {
                    Some(rule) if rule.kind == RuleKind::Cls => {
                        if !rule.rx().is_ok_and(|x| x.search(&low)) {
                            bad.push(format!("{}: rule {h} does not match its title", row.key));
                        }
                        if Target::parse(&rule.value).as_ref() != Some(&row.target) {
                            bad.push(format!("{}: rule {h} gives {} not {}", row.key, rule.value, row.target.key()));
                        }
                    }
                    _ => bad.push(format!("{}: how {h} is not a class rule", row.key)),
                },
                None => bad.push(format!("{}: no how", row.key)),
            }
            let mut want: [BTreeSet<&str>; 3] = Default::default();
            for (r, x) in &compiled {
                if r.kind == RuleKind::Req && x.search(&low) {
                    if let Some((k, v)) = r.value.split_once(':') {
                        let i = match k {
                            "tool" => 0,
                            "place" => 1,
                            _ => 2,
                        };
                        want[i].insert(v);
                    }
                }
            }
            for (i, have) in [&row.tool, &row.place, &row.material].into_iter().enumerate() {
                let have: BTreeSet<&str> = have.iter().map(String::as_str).collect();
                if have != want[i] {
                    bad.push(format!("{}: {:?} column {:?} != rules {:?}", row.key, ["tool", "place", "material"][i], have, want[i]));
                }
            }
        }
        bad
    }
    /// Every own target of the pack exists.
    pub fn validate(&self) -> Vec<String> {
        self.dwa
            .values()
            .chain(self.iwa.values())
            .filter_map(|r| match &r.target {
                Target::Own(c) if !data().classes.contains_key(c) => Some(format!("{}: unknown class {c}", r.key)),
                _ => None,
            })
            .collect()
    }
}

/// Requirements a work key adds beyond its class.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Req {
    pub tool: Vec<String>,
    pub place: Vec<String>,
    pub material: Vec<String>,
}

/// target_of(key): tr.* own class; DWA row; ATUS code; IWA row; GWA row; else None.
pub fn target_of(key: &str, pack: Option<&TradesPack>) -> Option<(Target, Req, bool)> {
    let d = data();
    if d.classes.contains_key(key) {
        return Some((Target::Own(key.to_string()), Req::default(), false));
    }
    if let Some(t) = Target::parse(key).filter(|t| matches!(t, Target::Ref { .. })) {
        return Some((t, Req::default(), false));
    }
    let row = pack.and_then(|p| p.dwa.get(key)).or_else(|| d.atus.get(key)).or_else(|| pack.and_then(|p| p.iwa.get(key))).or_else(|| d.gwa.get(key))?;
    Some((row.target.clone(), Req { tool: row.tool.clone(), place: row.place.clone(), material: row.material.clone() }, true))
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

/// frame(key, roles).
pub fn frame(key: &str, roles: BTreeMap<String, EntityId>, pack: Option<&TradesPack>) -> Option<TradesFrame> {
    let (target, req, from_table) = target_of(key, pack)?;
    Some(TradesFrame { target, key: key.to_string(), req, roles, topic: from_table.then(|| key.to_string()) })
}

/// A plan step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PlanStep {
    Prim { prim: String, roles: Vec<String>, share: f64 },
    Ref { target: Target, share: f64 },
    Delegate,
}

impl PlanStep {
    pub fn share(&self) -> f64 {
        match self {
            PlanStep::Prim { share, .. } | PlanStep::Ref { share, .. } => *share,
            PlanStep::Delegate => 1.0,
        }
    }
}

/// plan(frame, depth): shares sum to 1; Own subs expand recursively (depth <= 3).
pub fn plan(target: &Target, depth: usize) -> Result<Vec<PlanStep>, String> {
    if depth > MAX_DEPTH {
        return Err("plan too deep".into());
    }
    let cls = match target {
        Target::Ref { .. } => return Ok(vec![PlanStep::Ref { target: target.clone(), share: 1.0 }]),
        Target::Own(c) => data().classes.get(c).ok_or("unknown class")?,
    };
    if cls.delegates() {
        return Ok(vec![PlanStep::Delegate]);
    }
    let n = cls.plan.len().max(1) as f64;
    let mut out = Vec::new();
    for st in &cls.plan {
        let Some(h) = st.first() else { continue };
        if let Some(sub) = h.strip_prefix('@') {
            match Target::parse(sub).ok_or("bad sub")? {
                t @ Target::Ref { .. } => out.push(PlanStep::Ref { target: t, share: 1.0 / n }),
                t @ Target::Own(_) => {
                    for s in plan(&t, depth + 1)? {
                        out.push(match s {
                            PlanStep::Prim { prim, roles, share } => PlanStep::Prim { prim, roles, share: share / n },
                            PlanStep::Ref { target, share } => PlanStep::Ref { target, share: share / n },
                            PlanStep::Delegate => PlanStep::Delegate,
                        });
                    }
                }
            }
        } else {
            out.push(PlanStep::Prim { prim: h.clone(), roles: st[1..].to_vec(), share: 1.0 / n });
        }
    }
    Ok(out)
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
}

impl TradesFacts {
    pub fn new(actor: ActorId) -> TradesFacts {
        TradesFacts {
            actor,
            caps: None,
            flags: BTreeMap::new(),
            hands_free: None,
            visible: None,
            have: None,
            place: None,
            place_id: None,
            people: None,
            beasts: None,
            domains: None,
            on_shift: false,
            subordinates: Vec::new(),
            owed_by: Vec::new(),
            authority: None,
            permitted: None,
            consent: None,
            claim: None,
            helpers: false,
            conditions: BTreeSet::new(),
            tempo: 1.0,
            amount: 1.0,
            step_min: None,
        }
    }
    fn flag(&self, k: &str) -> Option<bool> {
        match (k, self.hands_free) {
            ("hands1", Some(h)) => Some(h >= 1),
            ("hands2", Some(h)) => Some(h >= 2),
            _ => self.flags.get(k).copied(),
        }
    }
}

fn record(t: &Target) -> Option<std::borrow::Cow<'static, TradesClass>> {
    match t {
        Target::Own(c) => data().classes.get(c).map(std::borrow::Cow::Borrowed),
        Target::Ref { .. } => Some(std::borrow::Cow::Owned(TradesClass::permissive())),
    }
}

fn recipient_of(f: &TradesFrame, c: &TradesClass) -> Option<EntityId> {
    f.roles.get("recipient").cloned().or_else(|| if c.patient == "person" { f.roles.get("patient").cloned() } else { None })
}

/// The client of a frame: its recipient, or the patient in a class that serves a person (never the
/// load of a porter). None when the act names none.
pub(crate) fn client_of(f: &TradesFrame) -> Option<EntityId> {
    record(&f.target).and_then(|c| recipient_of(f, &c))
}

/// judge(frame, facts) -> refusal reason (s12 3.4.2).
pub fn judge(f: &TradesFrame, facts: &TradesFacts) -> Option<String> {
    let Some(c) = record(&f.target) else { return Some("unknown".into()) };
    if let Some(caps) = &facts.caps {
        if c.species != "any" && !caps.contains(&c.species) {
            return Some("species".into());
        }
    }
    if facts.flag("alive") == Some(false) {
        return Some("alive".into());
    }
    for k in BODY {
        let needed = c.needs.iter().any(|n| n == k) || ((*k == "awake" || *k == "conscious") && matches!(f.target, Target::Own(_)));
        if needed && facts.flag(k) == Some(false) {
            return Some((*k).into());
        }
    }
    let me = EntityId::Actor(facts.actor);
    let patient = f.roles.get("patient");
    let recipient_sem = c.people.as_deref() == Some("recipient");
    if ["thing", "person", "beast"].contains(&c.patient.as_str()) && patient.is_none() && !recipient_sem {
        return Some("no_patient".into());
    }
    if let (Some(p), Some(vis)) = (patient, &facts.visible) {
        if *p != me && !vis.contains(p) {
            return Some("patient_unseen".into());
        }
    }
    if recipient_sem {
        let rid = recipient_of(f, &c);
        match rid {
            None => {
                if facts.people.as_ref().is_some_and(|p| p.iter().all(|x| *x == me)) {
                    return Some("no_recipient".into());
                }
            }
            Some(r) => {
                if facts.visible.as_ref().is_some_and(|v| !v.contains(&r)) {
                    return Some("recipient_unseen".into());
                }
            }
        }
    }
    let any_missing = |want: &[String], have: Option<&BTreeSet<String>>| have.is_some_and(|h| !want.is_empty() && !want.iter().any(|w| h.contains(w)));
    let first_missing = |want: &[String], have: Option<&BTreeSet<String>>| have.and_then(|h| want.iter().find(|w| !h.contains(*w)).cloned());
    if any_missing(&c.tool, facts.have.as_ref()) {
        return Some(format!("no_tool:{}", c.tool[0]));
    }
    if let Some(p) = first_missing(&f.req.tool, facts.have.as_ref()) {
        return Some(format!("no_tool:{p}"));
    }
    if any_missing(&c.material, facts.have.as_ref()) {
        return Some(format!("no_material:{}", c.material[0]));
    }
    if let Some(p) = first_missing(&f.req.material, facts.have.as_ref()) {
        return Some(format!("no_material:{p}"));
    }
    if any_missing(&c.place, facts.place.as_ref()) {
        return Some(format!("no_place:{}", c.place[0]));
    }
    if let Some(p) = first_missing(&f.req.place, facts.place.as_ref()) {
        return Some(format!("no_place:{p}"));
    }
    if c.needs.iter().any(|n| n == "draft_beast") && facts.have.as_ref().is_some_and(|h| !h.contains("draft_beast")) && facts.flag("draft_beast") != Some(true) {
        return Some("draft_beast".into());
    }
    for k in MIND {
        if c.needs.iter().any(|n| n == k) && facts.flag(k) == Some(false) {
            return Some((*k).into());
        }
    }
    None
}

/// Conditions in force (s12 3.4.2 shift).
pub fn conditions(c: &TradesClass, facts: &TradesFacts) -> BTreeSet<String> {
    let mut cond = facts.conditions.clone();
    if !c.tool_opt.is_empty() && facts.have.as_ref().is_some_and(|h| !c.tool_opt.iter().any(|t| h.contains(t))) {
        cond.insert("no_tool".into());
    }
    if facts.domains.as_ref().is_some_and(|d| d.contains(&c.domain)) {
        cond.insert("own_trade".into());
    }
    match facts.authority {
        Some(true) => {
            cond.insert("authority".into());
        }
        Some(false) => {
            cond.insert("no_authority".into());
        }
        None => {}
    }
    if facts.helpers {
        cond.insert("helper".into());
    }
    if facts.flags.get("light") == Some(&true) {
        cond.insert("light_here".into());
    }
    if facts.flags.get("literate") == Some(&true) {
        cond.insert("literate".into());
    }
    cond
}

/// check_spec (own classes with a skill only).
pub fn check_spec(f: &TradesFrame, facts: &TradesFacts) -> Option<CheckSpec> {
    let Target::Own(id) = &f.target else { return None };
    let c = data().classes.get(id)?;
    let skill = skill_of(c.skill.as_deref()?)?;
    let s = steps(&c.harder, &c.easier, &conditions(c, facts));
    Some(CheckSpec::new(skill, shift_difficulty(difficulty_of(&c.diff).unwrap_or(Difficulty::Easy), s)))
}

/// cost: minutes and whether it is a process.
pub fn cost(c: &TradesClass, facts: &TradesFacts) -> (f64, bool) {
    let amount = if c.scale { facts.amount.max(0.0) } else { 1.0 };
    let instr = c.faster.iter().any(|x| x == "instrument") && facts.have.as_ref().is_some_and(|h| c.tool_opt.iter().chain(&c.tool).any(|t| h.contains(t)));
    let helpers = i32::from(facts.helpers) + i32::from(instr);
    let minutes = minutes_of(c.work_min, amount, facts.tempo.max(1e-6), helpers);
    (minutes, c.process_always || facts.step_min.is_some_and(|s| minutes > s))
}

/// grade_of: identical to body care.
pub fn grade_of(c: &TradesClass, degree: Option<Degree>) -> Grade {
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

/// qualify(when): emitted law keys.
pub fn qualify(c: &TradesClass, f: &TradesFrame, facts: &TradesFacts) -> Vec<SocialQual> {
    let victim = recipient_of(f, c);
    c.society
        .iter()
        .filter(|s| match s.when.as_str() {
            "not_permitted" => facts.permitted == Some(false),
            "no_authority" => facts.authority == Some(false),
            "no_consent" => facts.consent == Some(false),
            "no_authority_no_consent" => facts.authority == Some(false) && facts.consent == Some(false),
            "no_claim" => facts.claim == Some(false),
            _ => true,
        })
        .map(|s| {
            let mut q = SocialQual::new(QualKind::Law, s.law.as_deref().unwrap_or(&s.key), facts.actor).victim(victim.clone());
            q.offence = offence_of(s.law.as_deref().unwrap_or(&s.key));
            q
        })
        .collect()
}

/// resolve(frame, facts, degree) (s12 3.4.2). Ref and delegate results have done = None.
pub fn resolve(f: &TradesFrame, facts: &TradesFacts, degree: Option<Degree>) -> Result<CareResult, String> {
    let rec = record(&f.target);
    let met0 = rec.as_ref().map_or_else(|| "stand".to_string(), |c| c.met.clone());
    let empty = |reason: Option<String>, minutes: f64| CareResult {
        done: Some(false),
        grade: None,
        reason,
        plan: Vec::new(),
        minutes,
        met: met0.clone(),
        process: false,
        tail: None,
        effects: Vec::new(),
        signs: Vec::new(),
        quals: Vec::new(),
        uses: BTreeMap::new(),
        made: None,
        reveal: None,
        refs: Vec::new(),
        check: None,
    };
    if let Some(reason) = judge(f, facts) {
        let head = reason.split(':').next().unwrap_or(&reason).to_string();
        let minutes = if NO_ATTEMPT.contains(&head.as_str()) || rec.is_none() { 0.0 } else { rec.as_ref().map_or(0.0, |c| c.work_min.1) };
        let mut r = empty(Some(reason), minutes);
        if minutes > 0.0 {
            r.signs.push((Sense::Sight, f.target.key()));
        }
        return Ok(r);
    }
    let Some(c) = rec else { return Err("unknown class".into()) };
    let steps = plan(&f.target, 0)?;
    if steps.len() == 1 {
        match &steps[0] {
            PlanStep::Delegate => {
                let mut r = empty(None, 0.0);
                r.done = None;
                r.reason = Some("delegate".into());
                return Ok(r);
            }
            PlanStep::Ref { target, .. } => {
                let mut r = empty(None, 0.0);
                r.done = None;
                r.refs = vec![target.key()];
                return Ok(r);
            }
            _ => {}
        }
    }
    if check_spec(f, facts).is_some() && degree.is_none() {
        return Err(format!("{}: a skill class needs a rolled degree", f.key));
    }
    let grade = grade_of(&c, degree);
    let (minutes, process) = cost(&c, facts);
    let rows = match c.fx.get(grade_key(grade)) {
        Some(r) => r.clone(),
        None if grade == Grade::Poor => c.fx.get("full").cloned().unwrap_or_default(),
        None => Vec::new(),
    };
    let mut roles = f.roles.clone();
    if let Some(r) = recipient_of(f, &c) {
        roles.entry("recipient".into()).or_insert(r);
    }
    if let Some(p) = &facts.place_id {
        roles.entry("place".into()).or_insert_with(|| p.clone());
    }
    let mut effects = vec![MatEffect::Time { who: facts.actor, seconds: minutes * 60.0 }];
    // state keys such as "place.face" also substitute their role head.
    let rows: Vec<Vec<String>> = rows
        .into_iter()
        .map(|mut r| {
            if let Some(k) = r.get_mut(2) {
                if let Some((head, rest)) = k.clone().split_once('.') {
                    if let Some(id) = roles.get(head) {
                        *k = format!("{}.{rest}", ent_key(id));
                    }
                }
            }
            r
        })
        .collect();
    effects.extend(crate::body_care::effects_of(&rows, &roles, facts.actor));
    if grade != Grade::Fail {
        for t in &c.traces {
            let d = data().traces.get(t).ok_or_else(|| format!("{}: unknown trace {t}", f.key))?;
            effects.push(MatEffect::Trace {
                place: facts.place_id.clone(),
                kind: t.clone(),
                sense: Sense::of(&d.sense).ok_or_else(|| format!("trace {t}: unknown sense {:?}", d.sense))?,
                fade_h: trace_hours(&d.life),
                by: facts.actor,
            });
        }
    }
    let quals = qualify(&c, f, facts);
    for q in &quals {
        effects.push(MatEffect::Qual(q.clone()));
    }
    let gk = grade_key(grade).to_string();
    let made = c.made.as_ref().filter(|m| m.on.contains(&gk));
    if let Some(m) = made {
        let mut t = MadeThing::new(&m.name, m.mass_kg * if c.scale { facts.amount.max(1.0) } else { 1.0 });
        t.tags = vec![format!("kind:{}", m.kind)];
        t.at = facts.place_id.clone();
        t.owner = Some(facts.actor);
        effects.push(MatEffect::Made(t));
    }
    let mut uses = BTreeMap::new();
    if matches!(grade, Grade::Good | Grade::Poor | Grade::Spoil) {
        for (role, n) in &c.uses {
            if let Some(id) = roles.get(role) {
                uses.insert(ent_key(id), *n);
                effects.push(MatEffect::Consumed { thing: id.clone(), kg: None, count: Some(*n as i32) });
            }
        }
    }
    // The '@' steps of the class's own plan, in order: 'effects' holds the rows of this class's table
    // only, so a chained trades class ('@tr.x') has not taken effect either. The 'refs' column of the
    // class only names related classes and owes nothing.
    let refs: Vec<String> = c.plan.iter().filter_map(|st| st.first()?.strip_prefix('@')).map(str::to_string).collect();
    let mut signs: Vec<(Sense, String)> = ["see", "hear", "smell"].iter().filter_map(|s| c.sign.get(*s).map(|t| (Sense::of(s).unwrap_or(Sense::Sight), t.clone()))).collect();
    if signs.is_empty() {
        signs.push((Sense::Sight, f.target.key()));
    }
    Ok(CareResult {
        done: Some(grade.done()),
        grade: Some(grade),
        reason: None,
        plan: steps.iter().filter_map(|s| if let PlanStep::Prim { prim, roles, share } = s { Some((prim.clone(), roles.clone(), *share)) } else { None }).collect(),
        minutes,
        met: c.met.clone(),
        process,
        tail: None,
        effects,
        signs,
        quals,
        uses,
        made: made.map(|m| m.name.clone()),
        reveal: None,
        refs,
        check: check_spec(f, facts),
    })
}

/// offer_rows(facts, n): own non-delegate classes with cue hits that judge ok, sorted (-hits, id).
pub fn offer_rows(facts: &TradesFacts, n: usize) -> Vec<(String, u32)> {
    let me = EntityId::Actor(facts.actor);
    let first_person = facts.people.as_ref().and_then(|p| {
        let mut v: Vec<&EntityId> = p.iter().filter(|x| **x != me).collect();
        v.sort();
        v.first().map(|x| (*x).clone())
    });
    let mut probe = facts.clone();
    probe.visible = None;
    let mut rows = Vec::new();
    for (id, c) in &data().classes {
        if c.delegates() {
            continue;
        }
        let mut hits = 0u32;
        for q in &c.cues {
            hits += match q.split_once(':') {
                Some(("place", x)) => u32::from(facts.place.as_ref().is_some_and(|p| p.contains(x))),
                Some(("have", x)) => u32::from(facts.have.as_ref().is_some_and(|h| h.contains(x))),
                Some(("occ", x)) => 2 * u32::from(facts.domains.as_ref().is_some_and(|d| d.contains(x))),
                _ => match q.as_str() {
                    "person_near" => u32::from(first_person.is_some()),
                    "beast_near" => u32::from(facts.beasts.as_ref().is_some_and(|b| !b.is_empty())),
                    "boss_of_near" => 2 * u32::from(!facts.subordinates.is_empty()),
                    "on_shift" => 2 * u32::from(facts.on_shift),
                    "owed_by_near" => 2 * u32::from(!facts.owed_by.is_empty()),
                    "no_job" => u32::from(facts.domains.as_ref().is_some_and(BTreeSet::is_empty)),
                    _ => 0,
                },
            };
        }
        if hits == 0 {
            continue;
        }
        let mut roles = BTreeMap::new();
        if let Some(p) = &first_person {
            if c.people.as_deref() == Some("recipient") || c.patient == "person" {
                roles.insert("recipient".to_string(), p.clone());
                if c.patient == "person" {
                    roles.insert("patient".to_string(), p.clone());
                }
            }
        }
        if c.patient == "place" || c.patient == "thing_or_place" {
            if let Some(p) = &facts.place_id {
                roles.insert("patient".to_string(), p.clone());
            }
        }
        let fr = TradesFrame { target: Target::Own(id.clone()), key: id.clone(), req: Req::default(), roles, topic: None };
        if judge(&fr, &probe).is_none() {
            rows.push((id.clone(), hits));
        }
    }
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows.truncate(n);
    rows
}

/// props_of_item(name, spec, kind) = items[name] U items[spec] U kinds[kind].
pub fn props_of_item(name: &str, spec: Option<&str>, kind: Option<&str>) -> BTreeSet<String> {
    let w = &data().world;
    w.items.get(name).into_iter().chain(spec.and_then(|s| w.items.get(s))).chain(kind.and_then(|k| w.kinds.get(k))).flatten().cloned().collect()
}

/// place_caps(kind, workplace) = places[kind] U workplaces[workplace].
pub fn place_caps(kind: &str, workplace: Option<&str>) -> BTreeSet<String> {
    let w = &data().world;
    w.places.get(kind).into_iter().chain(workplace.and_then(|x| w.workplaces.get(x))).flatten().cloned().collect()
}

/// domains_of(occupation).
pub fn domains_of(occupation: &str) -> BTreeSet<String> {
    data().world.occupations.get(occupation).into_iter().flatten().cloned().collect()
}

/// coverage(): DWA counts by target family plus table sizes (diagnostic).
pub fn coverage(pack: Option<&TradesPack>) -> BTreeMap<String, usize> {
    let d = data();
    let mut m = BTreeMap::new();
    if let Some(p) = pack {
        for r in p.dwa.values() {
            let fam = match &r.target {
                Target::Own(_) => "tr".to_string(),
                Target::Ref { family, .. } => family.clone(),
            };
            *m.entry(format!("dwa:{fam}")).or_insert(0) += 1;
        }
        m.insert("iwa".into(), p.iwa.len());
    }
    m.insert("atus".into(), d.atus.len());
    m.insert("gwa".into(), d.gwa.len());
    m.insert("classes".into(), d.classes.len());
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::actions::TargetRef;
    use we_core::id::{PersonId, PlaceId};

    const DWA: &str = include_str!("../data/fixtures/dwa_sample.tsv");
    const IWA: &str = include_str!("../data/fixtures/iwa_sample.tsv");

    fn me() -> ActorId {
        ActorId::Person(PersonId(1))
    }

    #[test]
    fn tables_validate() {
        let d = data();
        assert_eq!(d.classes.len(), 120);
        assert!(d.validate().is_empty());
        assert_eq!(d.gwa.len(), 37);
        let p = TradesPack::parse(DWA, IWA).unwrap();
        assert!(p.validate().is_empty(), "{:?}", p.validate());
        assert!(p.dwa.len() >= 24 && p.iwa.len() >= 24);
    }

    #[test]
    fn a_trace_row_with_an_unknown_life_does_not_load() {
        let load = |text: &str| serde_json::from_str::<BTreeMap<String, TrTrace>>(text);
        assert_eq!(load(TRACES_JSON).unwrap(), data().traces);
        let row = |life: &str| load(&format!(r#"{{"dust": {{"sense": "see", "fade": "wind", "life": "{life}"}}}}"#));
        assert_eq!(trace_hours(&row("days").unwrap()["dust"].life), 72.0);
        assert_eq!(trace_hours(&row("season").unwrap()["dust"].life), 2160.0);
        for bad in ["day", "hour", "Days", ""] {
            assert!(row(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn routing_and_plans() {
        let p = TradesPack::parse(DWA, IWA).unwrap();
        let (t, _, table) = target_of("050101", Some(&p)).unwrap();
        assert_eq!(t, Target::Own("tr.shift".into()));
        assert!(table);
        for row in p.dwa.values() {
            assert_eq!(target_of(&row.key, Some(&p)).unwrap().0, row.target);
        }
        for id in data().classes.keys() {
            let steps = plan(&Target::Own(id.clone()), 0).unwrap();
            let total: f64 = steps.iter().map(PlanStep::share).sum();
            assert!((total - 1.0).abs() < 1e-9, "{id}");
        }
        let haircut = plan(&Target::Own("tr.cut_hair_client".into()), 0).unwrap();
        assert!(matches!(&haircut[0], PlanStep::Ref { target: Target::Ref { family, .. }, .. } if family == "body_care"));
    }

    #[test]
    fn missing_tool_refuses_with_its_name() {
        let mut f = TradesFacts::new(me());
        f.have = Some(BTreeSet::new());
        let fr = frame("tr.use_computer", BTreeMap::new(), None).unwrap();
        assert_eq!(judge(&fr, &f).as_deref(), Some("no_tool:computer"));
        let r = resolve(&fr, &f, None).unwrap();
        assert!(r.minutes > 0.0);
    }

    #[test]
    fn mine_ore_makes_ore_and_qualifies_trespass() {
        let mut f = TradesFacts::new(me());
        f.permitted = Some(false);
        f.place_id = Some(TargetRef::Place(PlaceId(3)));
        let mut roles = BTreeMap::new();
        roles.insert("patient".to_string(), TargetRef::Place(PlaceId(3)));
        let fr = frame("tr.mine_ore", roles, None).unwrap();
        assert!(resolve(&fr, &f, None).is_err());
        let r = resolve(&fr, &f, Some(Degree::Success)).unwrap();
        assert_eq!(r.made.as_deref(), Some("ore"));
        assert!(r.quals.iter().any(|q| q.key == "trespass"));
        assert!(r.effects.iter().any(|e| matches!(e, MatEffect::Symbolic { key, .. } if key == "a3.face")));
        let a = conditions(&data().classes["tr.mine_ore"], &f);
        f.domains = Some(domains_of("miner"));
        let b = conditions(&data().classes["tr.mine_ore"], &f);
        assert!(!a.contains("own_trade") && b.contains("own_trade"));
    }

    #[test]
    fn delegate_and_ref_results() {
        let f = TradesFacts::new(me());
        let r = resolve(&frame("tr.shift", BTreeMap::new(), None).unwrap(), &f, None).unwrap();
        assert_eq!(r.done, None);
        assert_eq!(r.reason.as_deref(), Some("delegate"));
        let r = resolve(&frame("craft:build", BTreeMap::new(), None).unwrap(), &f, None).unwrap();
        assert_eq!(r.refs, vec!["craft:build".to_string()]);
        // A chain names its unrun steps, a chained trades class among them; the related classes of
        // the 'refs' column are no steps.
        let client = TargetRef::Actor(ActorId::Person(PersonId(2)));
        let roles = BTreeMap::from([("patient".to_string(), client.clone()), ("recipient".to_string(), client)]);
        let r = resolve(&frame("tr.shave_client", roles.clone(), None).unwrap(), &f, Some(Degree::Success)).unwrap();
        assert_eq!(r.refs, vec!["body_care:shave_other".to_string(), "tr.take_payment".to_string()]);
        assert!(!data().classes["tr.take_payment"].refs.is_empty());
        let r = resolve(&frame("tr.take_payment", roles, None).unwrap(), &f, Some(Degree::Success)).unwrap();
        assert!(r.refs.is_empty(), "{:?}", r.refs);
    }

    fn full() -> TradesPack {
        TradesPack::from_dir(&TradesPack::bundled_dir()).unwrap()
    }

    /// s12 6.2: all 2 087 DWA rows present exactly once, each with a target here or in a sibling family.
    #[test]
    fn full_onet_pack_loads_with_checksums_and_covers_every_row() {
        let p = full();
        assert_eq!(p.dwa.len(), DWA_ROWS);
        assert_eq!(p.iwa.len(), IWA_ROWS);
        assert_eq!(p.rules.len(), DWA_RULE_ROWS);
        assert!(p.validate().is_empty(), "{:?}", p.validate());
        // exactly once: the raw file has as many data rows as distinct keys
        let raw = std::fs::read_to_string(TradesPack::bundled_dir().join("dwa.tsv")).unwrap();
        assert_eq!(tsv_rows(&raw).len(), DWA_ROWS);
        // every DWA's IWA parent exists
        for r in p.dwa.values() {
            assert!(p.iwa.contains_key(r.parent.as_deref().unwrap_or("")), "{}", r.key);
        }
        // refs into this crate's families name a real class
        let fams = crate::family::MaterialFamily::all().unwrap();
        let ids: BTreeSet<String> = fams.iter().flat_map(|f| we_acts::ActFamily::classes(f).iter().map(|c| c.id.to_string())).collect();
        let mut missing = Vec::new();
        for r in p.dwa.values().chain(p.iwa.values()) {
            if let Target::Ref { family, class } = &r.target {
                let id = match family.as_str() {
                    "food" => format!("food.{class}"),
                    "body_care" => format!("body_care.{class}"),
                    "craft" => format!("craft.{class}"),
                    "elements" => class.clone(),
                    "land_animals" => format!("land.{class}"),
                    _ => continue,
                };
                if !ids.contains(&id) {
                    missing.push(format!("{} -> {id}", r.key));
                }
            }
        }
        missing.dedup();
        assert!(missing.is_empty(), "{missing:?}");
        let cov = coverage(Some(&p));
        assert_eq!(cov.iter().filter(|(k, _)| k.starts_with("dwa:")).map(|(_, v)| v).sum::<usize>(), DWA_ROWS);
    }

    /// s12 6.2: every rule row explains rows (port of test_rules_explain_rows).
    #[test]
    fn rules_explain_rows() {
        let p = full();
        let bad = p.provenance();
        assert!(bad.is_empty(), "{} mismatches, first: {:?}", bad.len(), &bad[..bad.len().min(5)]);
        // and the tagger reproduces the table from the titles alone
        for r in p.dwa.values() {
            let iwa = p.iwa.get(r.parent.as_deref().unwrap_or("")).map(|i| &i.target);
            let t = p.tag(&r.title, iwa).unwrap();
            assert_eq!(t.how, r.how.clone().unwrap(), "{}", r.key);
            if t.how != "iwa" {
                assert_eq!(t.target, r.target, "{}", r.key);
            }
        }
    }

    #[test]
    fn embedded_pack_equals_the_data_files() {
        assert_eq!(TradesPack::embedded().unwrap(), full());
    }

    #[test]
    fn tampered_pack_is_refused() {
        let dir = std::env::temp_dir().join(format!("we-acts-material-onet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in PACK_FILES.iter().chain(["index.json"].iter()) {
            std::fs::copy(TradesPack::bundled_dir().join(n), dir.join(n)).unwrap();
        }
        assert!(TradesPack::from_dir(&dir).is_ok());
        let mut t = std::fs::read_to_string(dir.join("iwa.tsv")).unwrap();
        t.push_str("4.A.9\t4.A\ttr.inspect\tForged.\n");
        std::fs::write(dir.join("iwa.tsv"), t).unwrap();
        let e = TradesPack::from_dir(&dir).unwrap_err();
        assert!(e.contains("hash"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tagger_on_new_titles() {
        let p = full();
        let t = p.tag("Operate forklifts to move pallets in a warehouse.", None).unwrap();
        assert_eq!(t.target, Target::Own("tr.operate_lift".into()));
        assert_eq!(t.req.tool, vec!["crane".to_string()]);
        let t = p.tag("Use explosives underground in mines.", None).unwrap();
        assert_eq!(t.target, Target::Own("tr.blast_rock".into()));
        assert_eq!(t.req.place, vec!["mine".to_string()]);
        assert!(t.req.material.contains(&"explosive".to_string()));
        assert!(p.tag("Ponder quietly.", None).is_none());
        let d = Target::Own("tr.inspect".into());
        assert_eq!(p.tag("Ponder quietly.", Some(&d)).unwrap().how, "iwa");
    }

    // ---- pass 2: s12 6 trades list ----

    fn b() -> EntityId {
        TargetRef::Actor(ActorId::Person(PersonId(2)))
    }
    fn base() -> TradesFacts {
        let mut f = TradesFacts::new(me());
        for k in ["alive", "awake", "conscious"] {
            f.flags.insert(k.into(), true);
        }
        f.hands_free = Some(2);
        f.visible = Some([TargetRef::Actor(me()), b()].into_iter().collect());
        f.have = Some(BTreeSet::new());
        f.place = Some(BTreeSet::new());
        f.people = Some(vec![b()]);
        f.step_min = Some(1.0);
        f
    }
    fn set(xs: &[&str]) -> Option<BTreeSet<String>> {
        Some(xs.iter().map(|s| s.to_string()).collect())
    }
    fn fr(k: &str) -> TradesFrame {
        frame(k, BTreeMap::new(), None).unwrap()
    }

    #[test]
    fn mine_needs_pick_and_mine() {
        let mut f = base();
        f.place = set(&["mine"]);
        assert_eq!(judge(&fr("tr.mine_ore"), &f).as_deref(), Some("no_tool:pick"));
        f.have = set(&["pick"]);
        f.place = set(&["room"]);
        assert_eq!(judge(&fr("tr.mine_ore"), &f).as_deref(), Some("no_place:mine"));
        f.place = set(&["mine"]);
        assert_eq!(judge(&fr("tr.mine_ore"), &f), None);
    }

    #[test]
    fn dwa_without_world_thing_refuses_by_itself() {
        let p = full();
        let row = p.dwa.values().find(|r| r.tool.iter().any(|t| t == "computer")).unwrap();
        let f = frame(&row.key, BTreeMap::new(), Some(&p)).unwrap();
        assert_eq!(judge(&f, &base()).as_deref(), Some("no_tool:computer"));
    }

    #[test]
    fn unknown_species_body_and_mind() {
        assert!(frame("tr.fly_through_walls", BTreeMap::new(), None).is_none());
        let mut f = base();
        f.caps = set(&["mouth"]);
        assert_eq!(judge(&fr("tr.keep_ledger"), &f).as_deref(), Some("species"));
        let mut f = base();
        f.have = set(&["writing", "paper"]);
        assert_eq!(judge(&fr("tr.keep_ledger"), &f), None);
        f.flags.insert("light".into(), false);
        assert_eq!(judge(&fr("tr.keep_ledger"), &f).as_deref(), Some("light"));
        f.flags.insert("light".into(), true);
        f.flags.insert("literate".into(), false);
        assert_eq!(judge(&fr("tr.keep_ledger"), &f).as_deref(), Some("literate"));
        let mut f = base();
        f.have = set(&["writing", "paper"]);
        f.hands_free = Some(0);
        assert_eq!(judge(&fr("tr.keep_ledger"), &f).as_deref(), Some("hands1"));
    }

    #[test]
    fn recipient_needed_and_seen() {
        let mut f = base();
        f.people = Some(vec![]);
        assert_eq!(judge(&fr("tr.assign_work"), &f).as_deref(), Some("no_recipient"));
        let mut roles = BTreeMap::new();
        roles.insert("recipient".to_string(), TargetRef::Actor(ActorId::Person(PersonId(77))));
        let g = frame("tr.assign_work", roles, None).unwrap();
        assert_eq!(judge(&g, &base()).as_deref(), Some("recipient_unseen"));
        let mut roles = BTreeMap::new();
        roles.insert("recipient".to_string(), b());
        let g = frame("tr.assign_work", roles, None).unwrap();
        assert_eq!(judge(&g, &base()), None);
        // refusal without attempt costs nothing; after an attempt it costs time
        let mut f = base();
        f.people = Some(vec![]);
        assert_eq!(resolve(&fr("tr.assign_work"), &f, None).unwrap().minutes, 0.0);
        let mut f = base();
        f.place = set(&["mine"]);
        assert!(resolve(&fr("tr.mine_ore"), &f, None).unwrap().minutes > 0.0);
    }

    #[test]
    fn plans_contain_only_closed_primitives_or_refs() {
        let cat = we_acts::ActsCatalog::standard();
        let prims: BTreeSet<String> = cat.prims().iter().map(|p| p.prim.key().to_string()).collect();
        for id in data().classes.keys() {
            for s in plan(&Target::Own(id.clone()), 0).unwrap() {
                match s {
                    PlanStep::Prim { prim, .. } => assert!(prims.contains(&prim), "{id}: {prim}"),
                    PlanStep::Ref { .. } | PlanStep::Delegate => {}
                }
            }
        }
        let steps = plan(&Target::Own("tr.cut_hair_client".into()), 0).unwrap();
        assert!(matches!(&steps[0], PlanStep::Ref { target, .. } if target.key() == "body_care:cut_hair"));
        assert!(steps.iter().any(|s| matches!(s, PlanStep::Prim { prim, .. } if prim == "exchange")));
    }

    #[test]
    fn dwa_routed_to_a_sibling_is_a_ref() {
        let p = full();
        let row = p.dwa.values().find(|r| r.target.key() == "food:cook" && r.tool.is_empty() && r.place.is_empty() && r.material.is_empty()).unwrap();
        let r = resolve(&frame(&row.key, BTreeMap::new(), Some(&p)).unwrap(), &base(), None).unwrap();
        assert_eq!(r.done, None);
        assert_eq!(r.refs, vec!["food:cook".to_string()]);
    }

    #[test]
    fn check_spec_shifts() {
        let b0 = check_spec(&fr("tr.mine_ore"), &base()).unwrap();
        let mut own = base();
        own.domains = set(&["mining"]);
        let o = check_spec(&fr("tr.mine_ore"), &own).unwrap();
        let mut dark = base();
        dark.conditions = ["dark", "tired"].iter().map(|s| s.to_string()).collect();
        let d = check_spec(&fr("tr.mine_ore"), &dark).unwrap();
        assert!(o.difficulty < b0.difficulty);
        assert!(d.difficulty > b0.difficulty);
        assert!(check_spec(&fr("tr.stack_goods"), &base()).is_none());
    }

    #[test]
    fn cost_scales_with_amount_and_tempo_and_process() {
        let c = &data().classes["tr.stack_goods"];
        let mut f1 = base();
        f1.amount = 1.0;
        let mut f3 = base();
        f3.amount = 3.0;
        let (m1, p1) = cost(c, &f1);
        let (m3, _) = cost(c, &f3);
        assert!(m3 > m1 && p1);
        let mut fast = f1.clone();
        fast.tempo = 2.0;
        assert!(cost(c, &fast).0 < m1);
        let mut slow_step = base();
        slow_step.step_min = Some(5.0);
        assert!(!cost(&data().classes["tr.challenge"], &slow_step).1);
    }

    #[test]
    fn every_degree_resolves_and_is_deterministic() {
        let mut f = base();
        f.have = set(&["pick"]);
        f.place = set(&["mine"]);
        let mut roles = BTreeMap::new();
        roles.insert("patient".to_string(), TargetRef::Place(PlaceId(1)));
        f.visible.as_mut().unwrap().insert(TargetRef::Place(PlaceId(1)));
        let g = frame("tr.mine_ore", roles, None).unwrap();
        let mut grades = BTreeSet::new();
        for v in [-4i8, -3, -2, -1, 1, 2, 3] {
            let r = resolve(&g, &f, Some(Degree::from_value(v).unwrap())).unwrap();
            assert!(r.done.is_some(), "{v}: {:?}", r.reason);
            grades.insert(format!("{:?}/{:?}", r.grade, r.reason));
        }
        assert!(grades.len() >= 3, "{grades:?}");
        let full_r = resolve(&g, &f, Some(Degree::Success)).unwrap();
        assert_eq!(full_r.made.as_deref(), Some("ore"));
        assert!(full_r.effects.iter().any(|e| matches!(e, MatEffect::Trace { .. })));
        let fail = resolve(&g, &f, Some(Degree::from_value(-1).unwrap())).unwrap();
        assert!(!fail.effects.iter().any(|e| matches!(e, MatEffect::Trace { .. })));
        let mut l = base();
        l.have = set(&["writing", "paper"]);
        let k = fr("tr.keep_ledger");
        assert_eq!(resolve(&k, &l, Some(Degree::Success)), resolve(&k, &l, Some(Degree::Success)));
    }

    #[test]
    fn world_props_and_place_caps() {
        assert!(props_of_item("pick", None, None).contains("pick"));
        assert!(props_of_item("knife", Some("knife"), Some("weapon")).contains("blade"));
        assert!(place_caps("cafe", None).contains("tavern"));
        assert!(!domains_of("miner").is_empty());
    }

    #[test]
    fn offer_rows_with_mine_and_pick() {
        let mut f = base();
        f.have = set(&["pick"]);
        f.place = set(&["mine", "rock"]);
        f.domains = set(&["mining"]);
        f.flags.insert("light".into(), true);
        let rows = offer_rows(&f, OFFER_N);
        assert!(rows.iter().any(|(c, _)| c == "tr.mine_ore"), "{rows:?}");
        assert_eq!(rows, offer_rows(&f, OFFER_N));
        assert!(rows.len() <= OFFER_N);
    }

    #[test]
    fn offers_by_occupation() {
        let mut f = TradesFacts::new(me());
        f.domains = Some(domains_of("miner"));
        f.place = Some(place_caps("yard", None));
        let rows = offer_rows(&f, OFFER_N);
        assert!(rows.iter().any(|(id, _)| id.starts_with("tr.")));
        assert!(rows.len() <= OFFER_N);
        assert!(props_of_item("axe", None, Some("weapon")).contains("weapon"));
        assert_eq!(coverage(None)["classes"], 120);
    }
}
