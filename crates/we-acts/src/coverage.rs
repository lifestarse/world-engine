//! \[NEW\] s11 3.14 / invariant 6: offline coverage of the catalogue against reference corpora.
//!
//! Nothing here runs in the engine and no corpus is embedded: the caller (a build tool or a test) reads
//! the corpus files and passes their text. Inputs (Python 'sim/acts/data/sources/'):
//! * 'vn_pred_prims.tsv': pred, kind (event | mind | state | time | abstract | world), prims (comma), note;
//! * 'verbnet.json': {class_id: {preds: [..], ..}} (VerbNet 3.4 / GL);
//! * 'atus.tsv': code (6 digits), major, tier2, title, note, examples (ATUS Activity Lexicon 2025).
//!
//! Invariant 6: every VerbNet predicate used by a class appears in vn_pred_prims; event predicates have
//! at least one primitive; listed primitives are among the 65.

use crate::catalog::ActsCatalog;
use crate::prim::Prim;
use crate::timeuse::major_of;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

crate::prim::closed!(
    /// Kind of a VerbNet predicate in the decomposition table.
    PredKind { Event => "event", Mind => "mind", State => "state", Time => "time", Abstract => "abstract", World => "world" });

/// One row of vn_pred_prims.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PredPrimRow {
    pub pred: String,
    pub kind: PredKind,
    pub prims: Vec<Prim>,
    /// Listed names that are not primitives (invariant 6 fault).
    pub unknown: Vec<String>,
    pub note: String,
}

/// Parse vn_pred_prims text ('#' comments and the 'pred' header skipped).
pub fn parse_pred_prims(text: &str) -> Result<Vec<PredPrimRow>, String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') || line.starts_with("pred\t") {
            continue;
        }
        let c: Vec<&str> = line.split('\t').collect();
        let pred = c[0].trim();
        if pred.is_empty() {
            return Err(format!("vn_pred_prims line {}: empty predicate", i + 1));
        }
        if !seen.insert(pred.to_string()) {
            return Err(format!("vn_pred_prims line {}: duplicate predicate '{pred}'", i + 1));
        }
        let kind = c.get(1).and_then(|k| PredKind::from_key(k.trim())).ok_or_else(|| format!("vn_pred_prims line {}: bad kind", i + 1))?;
        let mut prims = Vec::new();
        let mut unknown = Vec::new();
        for p in c.get(2).copied().unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match Prim::from_key(p) {
                Some(p) => prims.push(p),
                None => unknown.push(p.to_string()),
            }
        }
        out.push(PredPrimRow { pred: pred.to_string(), kind, prims, unknown, note: c.get(3).copied().unwrap_or("").to_string() });
    }
    Ok(out)
}

/// Predicates per VerbNet class from verbnet.json (class-level 'preds' plus the predicate names of
/// every frame's semantics, arguments stripped).
pub fn parse_verbnet(json: &str) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("verbnet.json: {e}"))?;
    let obj = v.as_object().ok_or("verbnet.json: not an object")?;
    let mut out = BTreeMap::new();
    for (cls, rec) in obj {
        let mut preds = BTreeSet::new();
        if let Some(ps) = rec.get("preds").and_then(|p| p.as_array()) {
            preds.extend(ps.iter().filter_map(|p| p.as_str()).map(pred_name));
        }
        if let Some(frames) = rec.get("frames").and_then(|f| f.as_array()) {
            for f in frames {
                if let Some(sem) = f.get(2).and_then(|s| s.as_array()) {
                    preds.extend(sem.iter().filter_map(|p| p.as_str()).map(pred_name));
                }
            }
        }
        preds.retain(|p| !p.is_empty());
        out.insert(cls.clone(), preds);
    }
    Ok(out)
}

/// "!motion(e1,Theme)" -> "motion".
fn pred_name(s: &str) -> String {
    s.trim().trim_start_matches('!').split('(').next().unwrap_or("").trim().to_string()
}

/// ATUS codes of the lexicon text: code -> major name.
pub fn parse_atus(text: &str) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let c: Vec<&str> = line.split('\t').collect();
        if c[0].len() == 6 && c[0].bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(code) = c[0].parse() {
                out.insert(code, c.get(1).copied().unwrap_or("").to_string());
            }
        }
    }
    out
}

/// ATUS coverage of the catalogue.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AtusCoverage {
    pub codes: usize,
    /// Codes some class refers to, with the classes.
    pub covered: BTreeMap<u32, Vec<String>>,
    /// Per major category: (codes in the lexicon, codes covered).
    pub by_major: BTreeMap<u8, (usize, usize)>,
    /// Class references to codes that are not in the lexicon.
    pub unknown_refs: Vec<(String, u32)>,
}

/// Coverage report of one catalogue.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CoverageReport {
    pub pred_rows: usize,
    pub by_kind: BTreeMap<String, usize>,
    /// Invariant 6: event predicates without primitives.
    pub event_without_prims: Vec<String>,
    /// Invariant 6: names in the table that are not primitives, (pred, name).
    pub unknown_prims: Vec<(String, String)>,
    /// Primitives no predicate decomposes into.
    pub prims_unmapped: Vec<Prim>,
    /// Classes whose VerbNet reference is not in verbnet.json, (class, vn).
    pub missing_vn_classes: Vec<(String, String)>,
    /// Invariant 6: predicates used by a referenced VerbNet class missing from the table, (class, vn, pred).
    pub missing_preds: Vec<(String, String, String)>,
    /// Primitives used by no class plan (bare primitive classes not counted).
    pub prims_unused_by_plans: Vec<Prim>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub atus: Option<AtusCoverage>,
}

impl CoverageReport {
    /// Invariant 6 faults as lines (empty = the invariant holds); ATUS references to unknown codes too.
    pub fn faults(&self) -> Vec<String> {
        let mut out = Vec::new();
        out.extend(self.event_without_prims.iter().map(|p| format!("event predicate '{p}' has no primitive")));
        out.extend(self.unknown_prims.iter().map(|(p, n)| format!("predicate '{p}' lists unknown primitive '{n}'")));
        out.extend(self.missing_preds.iter().map(|(c, v, p)| format!("class '{c}' ({v}) uses predicate '{p}' not in vn_pred_prims")));
        if let Some(a) = &self.atus {
            out.extend(a.unknown_refs.iter().map(|(c, k)| format!("class '{c}' refers to ATUS code {k:06} not in the lexicon")));
        }
        out
    }
}

/// Build the report. 'verbnet' and 'atus' are optional corpus texts.
pub fn report(cat: &ActsCatalog, pred_prims: &str, verbnet: Option<&str>, atus: Option<&str>) -> Result<CoverageReport, String> {
    let rows = parse_pred_prims(pred_prims)?;
    let mut r = CoverageReport { pred_rows: rows.len(), ..CoverageReport::default() };
    let mut mapped = BTreeSet::new();
    for row in &rows {
        *r.by_kind.entry(row.kind.key().to_string()).or_default() += 1;
        if row.kind == PredKind::Event && row.prims.is_empty() {
            r.event_without_prims.push(row.pred.clone());
        }
        r.unknown_prims.extend(row.unknown.iter().map(|n| (row.pred.clone(), n.clone())));
        mapped.extend(row.prims.iter().copied());
    }
    r.prims_unmapped = Prim::ALL.iter().copied().filter(|p| !mapped.contains(p)).collect();
    let table: BTreeSet<&str> = rows.iter().map(|r| r.pred.as_str()).collect();
    let mut used = BTreeSet::new();
    let prim_names: BTreeSet<&str> = Prim::ALL.iter().map(|p| p.key()).collect();
    for c in cat.classes() {
        if !prim_names.contains(c.id.as_str()) || c.plan.len() != 1 {
            used.extend(c.plan.iter().map(|s| s.prim));
        }
    }
    r.prims_unused_by_plans = Prim::ALL.iter().copied().filter(|p| !used.contains(p)).collect();
    if let Some(json) = verbnet {
        let vn = parse_verbnet(json)?;
        for c in cat.classes() {
            let Some(v) = &c.vn_ref else { continue };
            match vn.get(v) {
                None => r.missing_vn_classes.push((c.id.to_string(), v.clone())),
                Some(preds) => {
                    for p in preds {
                        if !table.contains(p.as_str()) {
                            r.missing_preds.push((c.id.to_string(), v.clone(), p.clone()));
                        }
                    }
                }
            }
        }
    }
    if let Some(text) = atus {
        let lex = parse_atus(text);
        let mut a = AtusCoverage { codes: lex.len(), ..AtusCoverage::default() };
        for c in cat.classes() {
            for code in &c.atus {
                if lex.contains_key(code) {
                    a.covered.entry(*code).or_default().push(c.id.to_string());
                } else {
                    a.unknown_refs.push((c.id.to_string(), *code));
                }
            }
        }
        for code in lex.keys() {
            let e = a.by_major.entry(major_of(*code)).or_default();
            e.0 += 1;
            if a.covered.contains_key(code) {
                e.1 += 1;
            }
        }
        r.atus = Some(a);
    }
    Ok(r)
}


// ------------------------------------------------------------------ verb matching (s11 3.14, pass 3)

/// \[NEW\] One VerbNet class as the verb matcher needs it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VnClass {
    /// Class-level predicates (frame semantics included), arguments stripped.
    pub preds: BTreeSet<String>,
    /// Parent class id (subclasses inherit the parent's predicates).
    pub parent: Option<String>,
    /// Member lemmas, lower case (multiword members joined with '_').
    pub members: BTreeSet<String>,
}

/// \[NEW\] VerbNet index: classes plus the member lemma -> classes map.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VnIndex {
    pub classes: BTreeMap<String, VnClass>,
    pub by_member: BTreeMap<String, BTreeSet<String>>,
}

impl VnIndex {
    /// Parse verbnet.json (fields 'preds', 'frames', 'parent', 'members'; missing fields are empty).
    pub fn parse(json: &str) -> Result<Self, String> {
        let preds = parse_verbnet(json)?;
        let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("verbnet.json: {e}"))?;
        let obj = v.as_object().ok_or("verbnet.json: not an object")?;
        let mut ix = VnIndex::default();
        for (cid, rec) in obj {
            let parent = rec.get("parent").and_then(|p| p.as_str()).filter(|p| !p.is_empty() && *p != "None" && *p != cid.as_str()).map(str::to_string);
            let mut members = BTreeSet::new();
            if let Some(ms) = rec.get("members").and_then(|m| m.as_array()) {
                for m in ms {
                    let name = m.as_array().and_then(|a| a.first()).and_then(|n| n.as_str()).or_else(|| m.as_str());
                    if let Some(n) = name {
                        let n = n.trim().to_lowercase().replace(' ', "_");
                        if !n.is_empty() {
                            members.insert(n);
                        }
                    }
                }
            }
            for m in &members {
                ix.by_member.entry(m.clone()).or_default().insert(cid.clone());
            }
            ix.classes.insert(cid.clone(), VnClass { preds: preds.get(cid).cloned().unwrap_or_default(), parent, members });
        }
        Ok(ix)
    }

    /// Lemmas known as VerbNet members.
    pub fn is_verb(&self, w: &str) -> bool {
        self.by_member.contains_key(w)
    }

    /// The class and its ancestors (cycle- and depth-safe: at most 16 steps).
    pub fn lineage<'a>(&'a self, cid: &'a str) -> Vec<&'a str> {
        let mut out: Vec<&str> = Vec::new();
        let mut cur = Some(cid);
        while let Some(c) = cur {
            if out.contains(&c) || out.len() >= 16 {
                break;
            }
            let Some(rec) = self.classes.get(c) else { break };
            out.push(c);
            cur = rec.parent.as_deref();
        }
        out
    }
}

/// \[NEW\] How a VerbNet class decomposes (Python acts_coverage vn_prims).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VnStatus {
    /// Some predicate of the lineage maps to primitives.
    Prims,
    /// Only state / abstract / time / world predicates: describes, does not act.
    StateOnly,
    /// Unmapped predicates or event predicates with no primitive.
    Gap,
}

/// Irregular past forms to lemmas (Python acts_atomic _IRREG).
const IRREG: &[(&str, &str)] = &[
    ("went", "go"), ("gone", "go"), ("made", "make"), ("took", "take"), ("taken", "take"), ("gave", "give"),
    ("given", "give"), ("got", "get"), ("gotten", "get"), ("ate", "eat"), ("eaten", "eat"), ("saw", "see"),
    ("seen", "see"), ("came", "come"), ("ran", "run"), ("had", "have"), ("has", "have"), ("is", "be"),
    ("was", "be"), ("are", "be"), ("were", "be"), ("did", "do"), ("does", "do"), ("done", "do"), ("said", "say"),
    ("told", "tell"), ("found", "find"), ("thought", "think"), ("brought", "bring"), ("bought", "buy"),
    ("caught", "catch"), ("taught", "teach"), ("fought", "fight"), ("left", "leave"), ("felt", "feel"),
    ("kept", "keep"), ("slept", "sleep"), ("met", "meet"), ("sat", "sit"), ("stood", "stand"), ("lost", "lose"),
    ("held", "hold"), ("wrote", "write"), ("written", "write"), ("drove", "drive"), ("rode", "ride"),
    ("fell", "fall"), ("threw", "throw"), ("drew", "draw"), ("drank", "drink"), ("sang", "sing"), ("swam", "swim"),
    ("began", "begin"), ("broke", "break"), ("spoke", "speak"), ("woke", "wake"), ("wore", "wear"),
    ("tore", "tear"), ("chose", "choose"), ("froze", "freeze"), ("stole", "steal"), ("built", "build"),
    ("sent", "send"), ("spent", "spend"), ("lent", "lend"), ("paid", "pay"), ("laid", "lay"), ("led", "lead"),
    ("fed", "feed"), ("fled", "flee"), ("heard", "hear"), ("knew", "know"), ("grew", "grow"), ("flew", "fly"),
    ("hid", "hide"), ("bit", "bite"), ("shot", "shoot"), ("won", "win"), ("sold", "sell"),
];

/// \[NEW\] Lemma of an inflected token among the known verbs (-ing, -ies, -es, -s, -ied, -ed, doubled
/// consonants, irregular pasts). None when no candidate is a known verb.
pub fn verb_lemma(tok: &str, is_verb: impl Fn(&str) -> bool) -> Option<String> {
    let t = tok.trim_matches(|c: char| ".,!?'\"();:*".contains(c)).to_lowercase();
    if t.is_empty() {
        return None;
    }
    if let Some((_, l)) = IRREG.iter().find(|(f, _)| *f == t) {
        return Some((*l).to_string());
    }
    let b = t.as_bytes();
    let n = b.len();
    let mut cands = vec![t.clone()];
    if let Some(s) = t.strip_suffix("ing") {
        cands.push(s.to_string());
        cands.push(format!("{s}e"));
        if n > 5 && b[n - 4] == b[n - 5] {
            cands.push(t[..n - 4].to_string());
        }
    }
    if let Some(s) = t.strip_suffix("ies") {
        cands.push(format!("{s}y"));
    }
    if let Some(s) = t.strip_suffix("es") {
        cands.push(s.to_string());
    }
    if let Some(s) = t.strip_suffix('s') {
        cands.push(s.to_string());
    }
    if let Some(s) = t.strip_suffix("ied") {
        cands.push(format!("{s}y"));
    }
    if t.ends_with("ed") {
        cands.push(t[..n - 2].to_string());
        cands.push(t[..n - 1].to_string());
        if n > 4 && b[n - 3] == b[n - 4] {
            cands.push(t[..n - 3].to_string());
        }
    }
    cands.into_iter().find(|c| is_verb(c))
}

/// \[NEW\] Verbs of a lexicon text (Python text_verbs): the text is split on | , ; / ( ); in each part the
/// -ing forms are read (ATUS examples are gerunds) and, unless 'gerund_only', also the first word. A lemma
/// followed by a particle that makes a known multiword verb ("take_off") is read as that verb. Order of
/// first appearance, no repeats.
pub fn text_verbs(text: &str, is_verb: impl Fn(&str) -> bool, gerund_only: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split(|c: char| "|,;/()".contains(c)) {
        let toks: Vec<&str> = part.split(|c: char| !(c.is_ascii_alphabetic() || c == '\'' || c == '-')).filter(|s| !s.is_empty()).collect();
        for (i, t) in toks.iter().enumerate() {
            if !(t.to_lowercase().ends_with("ing") || (!gerund_only && i == 0)) {
                continue;
            }
            let Some(mut lem) = verb_lemma(t, &is_verb) else { continue };
            if let Some(nx) = toks.get(i + 1) {
                let multi = format!("{lem}_{}", nx.to_lowercase());
                if is_verb(&multi) {
                    lem = multi;
                }
            }
            if !out.contains(&lem) {
                out.push(lem);
            }
        }
    }
    out
}

/// \[NEW\] Level at which a lexicon row (an ATUS activity or a Compendium activity) is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    /// An engine class carries the code directly.
    Class,
    /// A verb of the row belongs to a VerbNet class some engine class refers to (or an ancestor of it).
    VnClass,
    /// The row's verbs decompose into primitives, but no engine class covers them.
    Prims,
    /// Nothing reaches the row.
    Gap,
}

/// \[NEW\] What the verbs of one lexicon row reach.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerbReach {
    pub title: String,
    pub level: Reach,
    /// Engine classes carrying the code directly.
    pub classes: Vec<String>,
    pub verbs: Vec<String>,
    pub vn: Vec<String>,
    pub prims: Vec<Prim>,
    /// Engine classes reached through the verbs' VerbNet classes.
    pub via: Vec<String>,
}

/// \[NEW\] Verb-level coverage of one lexicon (ATUS or Compendium).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LexiconReach {
    pub total: usize,
    pub levels: BTreeMap<Reach, usize>,
    /// Row key (ATUS code, Compendium code) -> reach.
    pub items: BTreeMap<String, VerbReach>,
}

/// \[NEW\] Compendium MET of an activity row and the verbs it matched.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompendiumRow {
    pub code: String,
    pub met: f64,
    pub heading: String,
    pub activity: String,
}

/// Parse compendium.tsv: code, met, heading, activity ('#' comments and the header skipped; rows with a
/// MET that is not a positive number are refused).
pub fn parse_compendium(text: &str) -> Result<Vec<CompendiumRow>, String> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') || line.starts_with("code\t") {
            continue;
        }
        let c: Vec<&str> = line.split('\t').collect();
        let met: f64 = c.get(1).and_then(|m| m.trim().parse().ok()).filter(|m: &f64| m.is_finite() && *m > 0.0).ok_or_else(|| format!("compendium line {}: bad MET", i + 1))?;
        out.push(CompendiumRow { code: c[0].trim().to_string(), met, heading: c.get(2).copied().unwrap_or("").to_string(), activity: c.get(3).copied().unwrap_or("").to_string() });
    }
    Ok(out)
}

/// \[NEW\] Verb-level coverage of the catalogue (the parts of the Python acts_coverage report that need
/// no family data files: ATUS through verbs, VerbNet class status, Compendium through verbs).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VerbCoverage {
    /// VerbNet class -> status, primitives and the engine classes on its lineage.
    pub verbnet: BTreeMap<String, (VnStatus, Vec<Prim>, Vec<String>)>,
    pub verbnet_levels: BTreeMap<VnStatus, usize>,
    pub atus: Option<LexiconReach>,
    pub compendium: Option<LexiconReach>,
}

/// Primitives and status of a VerbNet class over its lineage (Python vn_prims): event, mind and time
/// predicates always add their primitives; state-like ones only while nothing else has.
pub fn vn_prims(ix: &VnIndex, table: &BTreeMap<&str, &PredPrimRow>, cid: &str) -> (Vec<Prim>, VnStatus) {
    let mut prims = BTreeSet::new();
    let mut kinds = BTreeSet::new();
    let mut unmapped = false;
    for c in ix.lineage(cid) {
        for p in &ix.classes[c].preds {
            let Some(r) = table.get(p.as_str()) else {
                unmapped = true;
                continue;
            };
            kinds.insert(r.kind);
            if matches!(r.kind, PredKind::Event | PredKind::Mind | PredKind::Time) || prims.is_empty() {
                prims.extend(r.prims.iter().copied());
            }
        }
    }
    let status = if !prims.is_empty() {
        VnStatus::Prims
    } else if !unmapped && !kinds.is_empty() && kinds.iter().all(|k| matches!(k, PredKind::Abstract | PredKind::State | PredKind::Time | PredKind::World)) {
        VnStatus::StateOnly
    } else {
        VnStatus::Gap
    };
    (prims.into_iter().collect(), status)
}

fn engine_by_vn(cat: &ActsCatalog) -> BTreeMap<String, BTreeSet<String>> {
    let mut m: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for c in cat.classes() {
        if let Some(v) = &c.vn_ref {
            m.entry(v.clone()).or_default().insert(c.id.to_string());
        }
    }
    m
}

fn engine_for_vn(ix: &VnIndex, by_vn: &BTreeMap<String, BTreeSet<String>>, cid: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for c in ix.lineage(cid) {
        if let Some(s) = by_vn.get(c) {
            out.extend(s.iter().cloned());
        }
    }
    out
}

fn reach_of(ix: &VnIndex, table: &BTreeMap<&str, &PredPrimRow>, by_vn: &BTreeMap<String, BTreeSet<String>>, title: &str, text: &str, direct: Vec<String>) -> VerbReach {
    let verbs = text_verbs(text, |w| ix.is_verb(w), false);
    let vn: BTreeSet<String> = verbs.iter().filter_map(|w| ix.by_member.get(w)).flatten().cloned().collect();
    let mut prims = BTreeSet::new();
    let mut via = BTreeSet::new();
    for c in &vn {
        prims.extend(vn_prims(ix, table, c).0);
        via.extend(engine_for_vn(ix, by_vn, c));
    }
    let level = if !direct.is_empty() {
        Reach::Class
    } else if !via.is_empty() {
        Reach::VnClass
    } else if !prims.is_empty() {
        Reach::Prims
    } else {
        Reach::Gap
    };
    VerbReach { title: title.to_string(), level, classes: direct, verbs, vn: vn.into_iter().collect(), prims: prims.into_iter().collect(), via: via.into_iter().collect() }
}

/// \[NEW\] Build the verb-level coverage. 'atus' is atus.tsv (code, major, tier2, title, note, examples);
/// 'compendium' is compendium.tsv. Pure: same inputs, same report.
pub fn verb_coverage(cat: &ActsCatalog, pred_prims: &str, verbnet: &str, atus: Option<&str>, compendium: Option<&str>) -> Result<VerbCoverage, String> {
    let rows = parse_pred_prims(pred_prims)?;
    let table: BTreeMap<&str, &PredPrimRow> = rows.iter().map(|r| (r.pred.as_str(), r)).collect();
    let ix = VnIndex::parse(verbnet)?;
    let by_vn = engine_by_vn(cat);
    let mut out = VerbCoverage::default();
    for cid in ix.classes.keys() {
        let (prims, status) = vn_prims(&ix, &table, cid);
        *out.verbnet_levels.entry(status).or_default() += 1;
        out.verbnet.insert(cid.clone(), (status, prims, engine_for_vn(&ix, &by_vn, cid).into_iter().collect()));
    }
    if let Some(text) = atus {
        let mut direct: BTreeMap<u32, Vec<String>> = BTreeMap::new();
        for c in cat.classes() {
            for code in &c.atus {
                direct.entry(*code).or_default().push(c.id.to_string());
            }
        }
        let mut lr = LexiconReach::default();
        for line in text.lines() {
            let c: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
            if !(c[0].len() == 6 && c[0].bytes().all(|b| b.is_ascii_digit())) {
                continue;
            }
            let Ok(code) = c[0].parse::<u32>() else { continue };
            let title = c.get(3).copied().unwrap_or("");
            let examples = c.get(5).copied().unwrap_or("");
            let r = reach_of(&ix, &table, &by_vn, title, &format!("{title} | {examples}"), direct.get(&code).cloned().unwrap_or_default());
            *lr.levels.entry(r.level).or_default() += 1;
            lr.total += 1;
            lr.items.insert(c[0].to_string(), r);
        }
        out.atus = Some(lr);
    }
    if let Some(text) = compendium {
        let mut lr = LexiconReach::default();
        for row in parse_compendium(text)? {
            let r = reach_of(&ix, &table, &by_vn, &row.activity, &row.activity, Vec::new());
            *lr.levels.entry(r.level).or_default() += 1;
            lr.total += 1;
            lr.items.insert(row.code.clone(), r);
        }
        out.compendium = Some(lr);
    }
    Ok(out)
}
