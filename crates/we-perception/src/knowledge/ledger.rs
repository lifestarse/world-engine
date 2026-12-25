//! The per-agent epistemic ledger (s08 2.2, 3.1-3.3). Engine truth is stored apart and never consulted
//! by any belief function. Ledger times are `Instant`s (critic C8); forgetting curves read them as
//! standard years (critic C4, bug B1). Subjective time is computed in exact integer milliseconds.

use crate::config::KnowledgeConfig;
use crate::error::{KResult, KnowledgeError};
use crate::knowledge::evidence::{EvidenceId, WorldEvidence};
use crate::knowledge::experiment::ExperimentResult;
use crate::knowledge::port::{slice_view, AgentPort, Claim, SelfCard, View, ViewItem};
use crate::knowledge::refs::Provenance;
use crate::knowledge::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::FactId;
use we_contracts::scales::MemorySource;
use we_core::id::{ActorId, WorldSeed};
use we_core::math;
use we_core::rng::{Domain, Stream};
use we_core::time::{Instant, MINUTES_PER_YEAR, MS_PER_MINUTE};

/// Keyed uniform of the forgetting threshold (s08 3.2.1 tag "forget").
pub const D_FORGET: Domain = Domain("perception.forget");
/// Keyed uniform of the distortion threshold (tag "distort").
pub const D_DISTORT: Domain = Domain("perception.distort");
/// Keyed uniform choosing the distorted shape (tag "shape").
pub const D_SHAPE: Domain = Domain("perception.shape");

/// Milliseconds per standard year (critic C4: `STD_YEAR_MIN` = 525 600 min).
pub const MS_PER_YEAR: f64 = (MINUTES_PER_YEAR * MS_PER_MINUTE) as f64;
/// Snapshot version (s08 5.4: version 2; this engine's own format).
pub const SNAPSHOT_VERSION: u32 = 2;

/// Base weight of a source in belief choice (base._WEIGHT; "shown" dropped).
pub const SOURCE_WEIGHT: [(MemorySource, f64); 5] =
    [(MemorySource::Seen, 1.0), (MemorySource::Inferred, 0.8), (MemorySource::Heard, 0.7), (MemorySource::Lie, 0.7), (MemorySource::Guess, 0.4)];

pub fn source_weight(s: MemorySource) -> f64 {
    SOURCE_WEIGHT.iter().find(|(k, _)| *k == s).map(|(_, w)| *w).unwrap_or(0.0)
}

/// The externally visible source: an agent cannot tell a lie from hearsay.
pub fn shown_source(s: MemorySource) -> MemorySource {
    if s == MemorySource::Lie {
        MemorySource::Heard
    } else {
        s
    }
}

/// Standard years of an instant.
pub fn years(t: Instant) -> f64 {
    t.years_f64()
}

/// The instant at a number of standard years (rounded to the millisecond, saturating).
pub fn at_years(y: f64) -> Instant {
    if !y.is_finite() {
        return if y > 0.0 { Instant::MAX } else { Instant::MIN };
    }
    let ms = math::round_half_even(y * MS_PER_YEAR);
    let ms = ms.clamp(-1.0e30, 1.0e30);
    Instant::from_total_ms(ms as i128).unwrap_or(if y > 0.0 { Instant::MAX } else { Instant::MIN })
}

/// Id of a record: 20 hex chars of the BLAKE2b-128 hash of its canonical 12-tuple (s08 3.1.1 step 7).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RecordId(pub String);

/// One remembered record (s08 2.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: RecordId,
    pub fact: FactId,
    pub value: Value,
    /// Objective time of learning.
    pub t: Instant,
    pub source: MemorySource,
    #[serde(default, skip_serializing_if = "Provenance::is_none")]
    pub from: Provenance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub because: Vec<FactId>,
    pub conf: f64,
    pub imp: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alts: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gist: Option<Value>,
    /// Sorted, unique; only moments after `t` count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rehearsals: Vec<Instant>,
    /// \[NEW\] Instants of repeated Seen learns folded into this record (a subset of
    /// `rehearsals`); kept so the merge can be re-canonicalised order-independently.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeats: Vec<Instant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<RecordId>,
    /// Index layer (s08 3.2.5 cold store): set by `forget_tick`, never changes an answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cold: bool,
}

/// A suspension of a mind (Python body death -> waking; Rust: coma, stasis, transfer).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suspension {
    pub start: Instant,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<Instant>,
}

/// Memory of one knower.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct KnowerMemory {
    /// Buckets sorted by (t, id).
    pub records: BTreeMap<FactId, Vec<Record>>,
    /// Chronological, non-overlapping, at most one open (the last).
    pub gaps: Vec<Suspension>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_write: Option<Instant>,
    /// Instant of the last `forget_tick`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mark: Option<Instant>,
    /// \[NEW\] Archival memory that never forgets (written records).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub immortal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<SelfCard>,
    /// \[NEW\] (bug B7) Visits to each evidence (by its text id), keying fresh notice rolls.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub visits: BTreeMap<String, u32>,
}

/// What to learn (s08 3.1.1 `Learn` builder). Defaults: Seen, conf 0.9, imp 0.5.
#[derive(Clone, Debug, PartialEq)]
pub struct Learn {
    pub fact: FactId,
    pub value: Value,
    pub t: Instant,
    pub source: MemorySource,
    pub from: Provenance,
    pub because: Vec<FactId>,
    pub conf: f64,
    pub imp: f64,
    pub alts: Option<Vec<Value>>,
    pub gist: Option<Value>,
    pub supersedes: Option<RecordId>,
}

impl Learn {
    pub fn new(fact: FactId, value: Value, t: Instant) -> Learn {
        Learn { fact, value, t, source: MemorySource::Seen, from: Provenance::None, because: Vec::new(), conf: 0.9, imp: 0.5, alts: None, gist: None, supersedes: None }
    }
    pub fn with_source(mut self, s: MemorySource) -> Learn {
        self.source = s;
        self
    }
    pub fn with_from(mut self, p: Provenance) -> Learn {
        self.from = p;
        self
    }
    pub fn with_because(mut self, b: Vec<FactId>) -> Learn {
        self.because = b;
        self
    }
    pub fn with_conf(mut self, c: f64) -> Learn {
        self.conf = c;
        self
    }
    pub fn with_imp(mut self, i: f64) -> Learn {
        self.imp = i;
        self
    }
    pub fn with_alts(mut self, a: Vec<Value>) -> Learn {
        self.alts = Some(a);
        self
    }
    pub fn with_gist(mut self, g: Value) -> Learn {
        self.gist = Some(g);
        self
    }
    pub fn with_supersedes(mut self, r: RecordId) -> Learn {
        self.supersedes = Some(r);
        self
    }
}

/// The belief an actor holds about a fact (engine-side; agents use the port).
#[derive(Clone, Debug, PartialEq)]
pub struct Belief {
    /// The winning record.
    pub record: Record,
    /// Retrievability of that record now.
    pub r: f64,
    /// Remembered (possibly distorted) value.
    pub value: Value,
    /// Effective confidence: stated confidence of the final successor x (0.4 + 0.6 R).
    pub eff: f64,
    /// Stated confidence of the final successor.
    pub stated: f64,
    /// Source of the final successor.
    pub source: MemorySource,
}

/// One engine-side ranked item: the view item plus the belief behind it (bug B4: unbounded).
#[derive(Clone, Debug, PartialEq)]
pub struct Ranked {
    pub item: ViewItem,
    pub belief: Belief,
}

/// Answer to "may the actor assert this?" (s08 3.3.3). `Forgotten` is engine-only.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Ok,
    Unknown,
    Forgotten,
    ValueDiffers { held: Value },
    BadClaim,
}

/// Fate of a record (s08 3.2.2): stability segments, forgetting and distortion moments (subjective years).
#[derive(Clone, Debug, PartialEq)]
pub struct Fate {
    pub segments: Vec<(f64, f64)>,
    pub forget_at: f64,
    pub distort_at: f64,
}

/// Cumulative suspension index of one knower, in exact milliseconds.
#[derive(Clone, Debug, Default)]
pub(crate) struct Timeline {
    starts: Vec<i128>,
    ends: Vec<Option<i128>>,
    cum: Vec<i128>,
}

impl Timeline {
    pub(crate) fn of(gaps: &[Suspension]) -> Timeline {
        let mut tl = Timeline::default();
        let mut acc = 0i128;
        for g in gaps {
            tl.starts.push(g.start.total_ms());
            tl.ends.push(g.end.map(Instant::total_ms));
            tl.cum.push(acc);
            if let Some(e) = g.end {
                acc += e.total_ms() - g.start.total_ms();
            }
        }
        tl
    }
    /// Subjective milliseconds at t: objective minus total suspended time before t (s08 3.1.4).
    pub(crate) fn sub_ms(&self, t: Instant) -> i128 {
        let t = t.total_ms();
        let i = self.starts.partition_point(|s| *s <= t);
        if i == 0 {
            return t;
        }
        let i = i - 1;
        let s = self.starts[i];
        let held = match self.ends[i] {
            Some(e) if t >= e => e - s,
            _ => t - s,
        };
        t - self.cum[i] - held
    }
    pub(crate) fn sub_years(&self, t: Instant) -> f64 {
        self.sub_ms(t) as f64 / MS_PER_YEAR
    }
}

/// Read-only reasoning over one knower's memory.
pub(crate) struct Mind<'a> {
    pub(crate) actor: ActorId,
    pub(crate) mem: &'a KnowerMemory,
    pub(crate) tl: Timeline,
    cfg: &'a KnowledgeConfig,
    forget: Stream,
    distort: Stream,
    shape: Stream,
}

impl<'a> Mind<'a> {
    /// s08 3.2.2.
    pub(crate) fn fate(&self, rec: &Record) -> Fate {
        let start0 = self.tl.sub_years(rec.t);
        let (smin, smax) = (self.cfg.s_min_years, self.cfg.s_max_years);
        let mut s = smin * math::powf(smax / smin, rec.imp);
        let mut start = start0;
        let mut segments = vec![(start, s)];
        if self.mem.immortal {
            return Fate { segments, forget_at: f64::INFINITY, distort_at: f64::INFINITY };
        }
        let key = (self.actor, rec.id.0.as_str());
        let u = 0.05 + 0.90 * self.forget.unit(key);
        let d = u + (1.0 - u) * 0.5 * self.distort.unit(key);
        let inv = -1.0 / self.cfg.beta;
        let k_forget = math::powf(u, inv) - 1.0;
        let k_distort = math::powf(d, inv) - 1.0;
        let mut forget_at = None;
        let mut distort_at = None;
        for m in &rec.rehearsals {
            let sr = self.tl.sub_years(*m);
            if sr <= start {
                continue;
            }
            if distort_at.is_none() && sr - start >= s * k_distort {
                distort_at = Some(start + s * k_distort);
            }
            if sr - start >= s * k_forget {
                forget_at = Some(start + s * k_forget);
                break;
            }
            // spacing effect: gain up to x3, larger for longer spacing
            s *= 1.0 + ((sr - start) / s).min(2.0);
            start = sr;
            segments.push((start, s));
        }
        Fate { segments, forget_at: forget_at.unwrap_or(start + s * k_forget), distort_at: distort_at.unwrap_or(start + s * k_distort) }
    }

    /// (alive, R, distorted) of a record at subjective years `sub`.
    pub(crate) fn state_sub(&self, rec: &Record, sub: f64) -> (bool, f64, bool) {
        let f = self.fate(rec);
        if sub >= f.forget_at {
            return (false, 0.0, true);
        }
        let seg = f.segments.iter().rev().find(|(st, _)| *st <= sub).copied().unwrap_or(f.segments[0]);
        let r = math::powf(1.0 + (sub - seg.0).max(0.0) / seg.1, -self.cfg.beta);
        (true, r, sub >= f.distort_at)
    }

    /// s08 3.2.3: remembered value of a record.
    pub(crate) fn remembered(&self, rec: &Record, distorted: bool) -> Value {
        if !distorted {
            return rec.value.clone();
        }
        let roll = self.shape.unit((self.actor, rec.id.0.as_str()));
        if let Some(alts) = rec.alts.as_ref().filter(|a| !a.is_empty()) {
            let n = alts.len();
            let i = ((roll * n as f64).floor() as usize) % n;
            return alts[i].clone();
        }
        if let Some(g) = &rec.gist {
            return g.clone();
        }
        shift_number(&rec.value, roll).unwrap_or(Value::Blurred)
    }

    /// s08 3.2.4, except that a replaced value is not believed while what replaced it is remembered
    /// (DECISIONS.md 34).
    pub(crate) fn belief(&self, fact: &FactId, t: Instant) -> Option<Belief> {
        let bucket = self.mem.records.get(fact)?;
        let recs: Vec<&Record> = bucket.iter().filter(|r| r.t <= t).collect();
        if recs.is_empty() {
            return None;
        }
        let sub = self.tl.sub_years(t);
        let mut succ: BTreeMap<&RecordId, &Record> = BTreeMap::new();
        for r in &recs {
            if let Some(p) = &r.supersedes {
                succ.insert(p, r); // ascending (t, id): the last write is the latest child
            }
        }
        let final_of = |rec: &'a Record| -> &'a Record {
            let mut cur = rec;
            let mut seen: BTreeSet<&RecordId> = BTreeSet::new();
            seen.insert(&cur.id);
            while let Some(c) = succ.get(&cur.id) {
                if !seen.insert(&c.id) {
                    break;
                }
                cur = c;
            }
            cur
        };
        let mut latest: BTreeMap<String, (&Record, f64, Value)> = BTreeMap::new();
        for r in &recs {
            let (alive, rr, dist) = self.state_sub(r, sub);
            if !alive {
                continue;
            }
            let v = self.remembered(r, dist);
            // [NEW] Judged against the recorded value of the final record: a blurred former value goes
            // too, and a refuted theory (same value) stays (DECISIONS.md 34).
            let fin = final_of(*r);
            if fin.id != r.id && self.state_sub(fin, sub).0 && v.canonical() != fin.value.canonical() {
                continue;
            }
            latest.insert(v.canonical(), (*r, rr, v));
        }
        let mut best: Option<(f64, Belief)> = None;
        for (rec, rr, v) in latest.into_values() {
            let fin = final_of(rec);
            let eff = fin.conf * (0.4 + 0.6 * rr);
            let order = source_weight(fin.source) * eff;
            let better = match &best {
                None => true,
                Some((o, b)) => order.total_cmp(o).then(rec.t.cmp(&b.record.t)).then(rec.id.cmp(&b.record.id)).is_gt(),
            };
            if better {
                best = Some((order, Belief { record: rec.clone(), r: rr, value: v, eff, stated: fin.conf, source: fin.source }));
            }
        }
        best.map(|(_, b)| b)
    }

    pub(crate) fn alive_at(&self, rec: &Record, t: Instant) -> bool {
        self.state_sub(rec, self.tl.sub_years(t)).0
    }
}

/// The 10..40 % numeric drift of s08 3.2.3 step 3 (also rumor distortion); None for non-numbers.
pub fn shift_number(v: &Value, roll: f64) -> Option<Value> {
    let sign = if roll >= 0.5 { 1.0 } else { -1.0 };
    let shift = (0.1 + 0.3 * (2.0 * roll - 1.0).abs()) * sign;
    match v {
        Value::Int(i) => {
            let m = math::round_half_even(*i as f64 * (1.0 + shift));
            let m = if m.is_finite() && m.abs() < 9.0e18 { m as i64 } else { *i };
            Some(Value::Int(if m != *i { m } else { i.saturating_add(sign as i64) }))
        }
        Value::Float(x) => {
            let m = math::round_to(x * (1.0 + shift), 6);
            let out = if m != *x { m } else { math::round_to(x + 0.1 * sign, 6) };
            Value::float(out).ok()
        }
        _ => None,
    }
}

/// The ledger (s08 2.2 `Ledger`): all knowers of one world plus engine truth, evidence and caches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(into = "LedgerSnapshot", try_from = "LedgerSnapshot")]
pub struct Ledger {
    pub(crate) seed: WorldSeed,
    pub(crate) cfg: KnowledgeConfig,
    pub(crate) now: Option<Instant>,
    pub(crate) truth: BTreeMap<FactId, Vec<(Instant, Value)>>,
    pub(crate) minds: BTreeMap<ActorId, KnowerMemory>,
    pub(crate) evidence: BTreeMap<EvidenceId, WorldEvidence>,
    pub(crate) experiments: BTreeMap<String, ExperimentResult>,
    pub(crate) observables: BTreeMap<FactId, BTreeSet<String>>,
}

impl Ledger {
    pub fn new(seed: WorldSeed) -> Ledger {
        Ledger::with_config(seed, KnowledgeConfig::default())
    }
    pub fn with_config(seed: WorldSeed, cfg: KnowledgeConfig) -> Ledger {
        Ledger { seed, cfg, now: None, truth: BTreeMap::new(), minds: BTreeMap::new(), evidence: BTreeMap::new(), experiments: BTreeMap::new(), observables: BTreeMap::new() }
    }
    pub fn seed(&self) -> WorldSeed {
        self.seed
    }
    pub fn config(&self) -> &KnowledgeConfig {
        &self.cfg
    }
    /// Max time seen.
    pub fn now(&self) -> Option<Instant> {
        self.now
    }
    pub(crate) fn stream(&self, d: Domain) -> Stream {
        Stream::root(self.seed).domain(d)
    }
    /// Engine-side read of a knower's memory.
    pub fn memory(&self, a: ActorId) -> Option<&KnowerMemory> {
        self.minds.get(&a)
    }
    /// Knowers in id order.
    pub fn knowers(&self) -> Vec<ActorId> {
        self.minds.keys().copied().collect()
    }
    pub(crate) fn mind(&self, a: ActorId) -> Option<Mind<'_>> {
        let mem = self.minds.get(&a)?;
        Some(Mind { actor: a, mem, tl: Timeline::of(&mem.gaps), cfg: &self.cfg, forget: self.stream(D_FORGET), distort: self.stream(D_DISTORT), shape: self.stream(D_SHAPE) })
    }
    /// Set the optional opaque self card shown in the knower's views.
    pub fn set_card(&mut self, a: ActorId, card: Option<SelfCard>) {
        self.minds.entry(a).or_default().card = card;
    }
    /// \[NEW\] Mark an archival knower (never forgets).
    pub fn set_immortal(&mut self, a: ActorId, on: bool) {
        self.minds.entry(a).or_default().immortal = on;
    }
    pub fn advance(&mut self, t: Instant) {
        self.now = Some(self.now.map_or(t, |n| n.max(t)));
    }

    /// s08 3.1.4 `check_alive`: the start instant itself is alive, the end instant is alive.
    pub fn check_alive(&self, a: ActorId, t: Instant) -> KResult<()> {
        let Some(mem) = self.minds.get(&a) else { return Ok(()) };
        for g in mem.gaps.iter().rev() {
            if t <= g.start {
                continue;
            }
            return match g.end {
                None => Err(KnowledgeError::Dead),
                Some(e) if t < e => Err(KnowledgeError::Dead),
                Some(_) => Ok(()),
            };
        }
        Ok(())
    }

    /// Subjective standard years of the actor at t.
    pub fn subjective_years(&self, a: ActorId, t: Instant) -> f64 {
        match self.minds.get(&a) {
            Some(m) => Timeline::of(&m.gaps).sub_years(t),
            None => years(t),
        }
    }

    /// s08 3.1.1.
    pub fn learn(&mut self, a: ActorId, l: Learn) -> KResult<RecordId> {
        match l.source {
            MemorySource::Heard | MemorySource::Lie if l.from.is_none() => return Err(KnowledgeError::Source("heard or lie needs a teller")),
            MemorySource::Inferred if l.because.is_empty() => return Err(KnowledgeError::Source("inferred needs bases")),
            _ => {}
        }
        if !(l.conf.is_finite() && (0.0..=1.0).contains(&l.conf)) {
            return Err(KnowledgeError::Range("conf"));
        }
        if !(l.imp.is_finite() && (0.0..=1.0).contains(&l.imp)) {
            return Err(KnowledgeError::Range("imp"));
        }
        self.check_alive(a, l.t)?;
        l.value.validate()?;
        if let Some(al) = &l.alts {
            for v in al {
                v.validate()?;
            }
        }
        if let Some(g) = &l.gist {
            g.validate()?;
        }
        let mut because = l.because.clone();
        because.sort();
        because.dedup();
        for b in &because {
            if self.belief(a, b, l.t).is_none() {
                return Err(KnowledgeError::Unknown(b.to_string()));
            }
        }
        let value = l.value.clone().normalized();
        let alts = l.alts.clone().map(|v| v.into_iter().map(Value::normalized).collect::<Vec<_>>());
        let gist = l.gist.clone().map(Value::normalized);
        let id = record_id(a, &l, &value, &because, &alts, &gist);
        if let Some(bucket) = self.minds.get(&a).and_then(|m| m.records.get(&l.fact)) {
            if bucket.iter().any(|r| r.id == id) {
                return Ok(id);
            }
        }
        let mergeable = self.cfg.merge_seen_repeats
            && l.source == MemorySource::Seen
            && l.supersedes.is_none()
            && because.is_empty()
            && l.from.is_none();
        if mergeable {
            if let Some(rid) = self.merge_seen(a, &l, &value, &alts, &gist) {
                return Ok(rid);
            }
        }
        let rec = Record { id: id.clone(), fact: l.fact.clone(), value, t: l.t, source: l.source, from: l.from, because, conf: l.conf, imp: l.imp, alts, gist, rehearsals: Vec::new(), repeats: Vec::new(), supersedes: l.supersedes, cold: false };
        let mem = self.minds.entry(a).or_default();
        let bucket = mem.records.entry(l.fact).or_default();
        let pos = bucket.partition_point(|r| (r.t, &r.id) < (rec.t, &rec.id));
        bucket.insert(pos, rec);
        mem.last_write = Some(mem.last_write.map_or(l.t, |w| w.max(l.t)));
        self.advance(l.t);
        Ok(id)
    }

    /// s08 3.1.1 merge of repeated Seen learns into rehearsals, done as an order-independent
    /// canonicalisation (spec invariant 13): every Seen record of the fact with the same value,
    /// conf, imp, alts and gist (and no teller, bases or supersedes) is a member of one class.
    /// The class's learn instants are re-folded greedily in time order: the earliest instant is
    /// the base record, each later instant becomes a repeat (and rehearsal) of the current record
    /// while that record is still alive at it, otherwise it starts a new record. Explicit
    /// rehearsals of class members are kept and given to every rebuilt record they postdate.
    /// Returns None when the class is empty (plain insert), else the id of the record holding `l.t`.
    fn merge_seen(&mut self, a: ActorId, l: &Learn, value: &Value, alts: &Option<Vec<Value>>, gist: &Option<Value>) -> Option<RecordId> {
        let member = |r: &Record| {
            r.source == MemorySource::Seen
                && r.value.same(value)
                && r.conf == l.conf
                && r.imp == l.imp
                && &r.alts == alts
                && &r.gist == gist
                && r.supersedes.is_none()
                && r.because.is_empty()
                && r.from.is_none()
        };
        let bucket = self.minds.get_mut(&a)?.records.get_mut(&l.fact)?;
        if !bucket.iter().any(&member) {
            return None;
        }
        if let Some(r) = bucket.iter().find(|r| member(r) && (r.t == l.t || r.repeats.contains(&l.t))) {
            return Some(r.id.clone());
        }
        let mut class: Vec<Record> = Vec::new();
        let mut keep: Vec<Record> = Vec::new();
        for r in bucket.drain(..) {
            if member(&r) { class.push(r) } else { keep.push(r) }
        }
        *bucket = keep;
        let mut times: Vec<Instant> = vec![l.t];
        let mut explicit: Vec<Instant> = Vec::new();
        for r in &class {
            times.push(r.t);
            times.extend(r.repeats.iter().copied());
            explicit.extend(r.rehearsals.iter().copied().filter(|x| !r.repeats.contains(x)));
        }
        times.sort();
        times.dedup();
        explicit.sort();
        explicit.dedup();
        let base_of = |t: Instant| {
            let mut ll = l.clone();
            ll.t = t;
            let id = record_id(a, &ll, value, &[], alts, gist);
            Record { id, fact: l.fact.clone(), value: value.clone(), t, source: MemorySource::Seen, from: Provenance::None, because: Vec::new(), conf: l.conf, imp: l.imp, alts: alts.clone(), gist: gist.clone(), rehearsals: explicit.iter().copied().filter(|x| *x > t).collect(), repeats: Vec::new(), supersedes: None, cold: false }
        };
        let mut built: Vec<Record> = Vec::new();
        let mut cur = base_of(times[0]);
        for &ti in &times[1..] {
            let alive = self.mind(a).is_some_and(|m| m.alive_at(&cur, ti));
            if alive {
                cur.repeats.push(ti);
                if !cur.rehearsals.contains(&ti) {
                    let p = cur.rehearsals.partition_point(|x| *x < ti);
                    cur.rehearsals.insert(p, ti);
                }
            } else {
                built.push(std::mem::replace(&mut cur, base_of(ti)));
            }
        }
        built.push(cur);
        let rid = built.iter().find(|r| r.t == l.t || r.repeats.contains(&l.t)).map(|r| r.id.clone());
        let mem = self.minds.get_mut(&a)?;
        let bucket = mem.records.get_mut(&l.fact)?;
        for rec in built {
            let pos = bucket.partition_point(|r| (r.t, &r.id) < (rec.t, &rec.id));
            bucket.insert(pos, rec);
        }
        mem.last_write = Some(mem.last_write.map_or(l.t, |w| w.max(l.t)));
        self.advance(l.t);
        rid
    }

    /// `believe`: Inferred when bases are given, else Guess.
    #[allow(clippy::too_many_arguments)]
    pub fn believe(&mut self, a: ActorId, fact: FactId, value: Value, t: Instant, because: Vec<FactId>, conf: f64, imp: f64) -> KResult<RecordId> {
        let src = if because.is_empty() { MemorySource::Guess } else { MemorySource::Inferred };
        self.learn(a, Learn::new(fact, value, t).with_source(src).with_because(because).with_conf(conf).with_imp(imp))
    }

    /// s08 3.1.2. A rehearsal after the forgetting moment has no effect.
    pub fn rehearse(&mut self, a: ActorId, fact: &FactId, t: Instant) -> KResult<bool> {
        self.check_alive(a, t)?;
        let mut touched: Vec<RecordId> = Vec::new();
        if let Some(bucket) = self.minds.get_mut(&a).and_then(|m| m.records.get_mut(fact)) {
            for rec in bucket.iter_mut() {
                if rec.t < t && !rec.rehearsals.contains(&t) {
                    let pos = rec.rehearsals.partition_point(|m| *m < t);
                    rec.rehearsals.insert(pos, t);
                    rec.cold = false; // per-record thaw (bug B17)
                    touched.push(rec.id.clone());
                }
            }
        }
        if touched.is_empty() {
            return Ok(false);
        }
        self.advance(t);
        let Some(m) = self.mind(a) else { return Ok(false) };
        let bucket = m.mem.records.get(fact).map(Vec::as_slice).unwrap_or(&[]);
        Ok(bucket.iter().filter(|r| touched.contains(&r.id)).any(|r| m.alive_at(r, t)))
    }

    /// \[NEW\] A rehearsal of the memory the actor goes by: only the record his belief stands on. What it
    /// has replaced is left to fade, where `rehearse` would refresh a former value along with the present
    /// one. False when he holds no belief about the fact, or this instant is already in the record.
    pub fn rehearse_held(&mut self, a: ActorId, fact: &FactId, t: Instant) -> KResult<bool> {
        self.check_alive(a, t)?;
        let Some(held) = self.belief(a, fact, t).map(|b| b.record.id) else { return Ok(false) };
        let Some(rec) = self.minds.get_mut(&a).and_then(|m| m.records.get_mut(fact)).and_then(|b| b.iter_mut().find(|r| r.id == held)) else { return Ok(false) };
        if rec.t >= t || rec.rehearsals.contains(&t) {
            return Ok(false);
        }
        let pos = rec.rehearsals.partition_point(|m| *m < t);
        rec.rehearsals.insert(pos, t);
        rec.cold = false;
        self.advance(t);
        Ok(true)
    }

    /// s08 3.1.4 `suspend`.
    pub fn suspend(&mut self, a: ActorId, t: Instant) -> KResult<()> {
        let mem = self.minds.entry(a).or_default();
        if let Some(last) = mem.gaps.last() {
            match last.end {
                None => return Err(KnowledgeError::Gap("already suspended")),
                Some(e) if t < e => return Err(KnowledgeError::Gap("before the last resume")),
                _ => {}
            }
        }
        if mem.records.values().flatten().any(|r| r.t > t) {
            return Err(KnowledgeError::Gap("records after the suspension start"));
        }
        mem.gaps.push(Suspension { start: t, end: None });
        for r in mem.records.values_mut().flatten() {
            r.cold = false;
        }
        mem.mark = None;
        self.advance(t);
        Ok(())
    }

    /// s08 3.1.4 `resume`.
    pub fn resume(&mut self, a: ActorId, t: Instant) -> KResult<()> {
        let mem = self.minds.get_mut(&a).ok_or(KnowledgeError::Gap("no open suspension"))?;
        let last = mem.gaps.last_mut().ok_or(KnowledgeError::Gap("no open suspension"))?;
        if last.end.is_some() {
            return Err(KnowledgeError::Gap("no open suspension"));
        }
        if t < last.start {
            return Err(KnowledgeError::Gap("resume before start"));
        }
        last.end = Some(t);
        for r in mem.records.values_mut().flatten() {
            r.cold = false;
        }
        mem.mark = None;
        self.advance(t);
        Ok(())
    }

    /// Engine truth timeline (engine-only): replace the point at the same t, keep sorted.
    pub fn set_truth(&mut self, fact: FactId, value: Value, t: Instant) -> KResult<()> {
        value.validate()?;
        let line = self.truth.entry(fact).or_default();
        match line.binary_search_by(|(x, _)| x.cmp(&t)) {
            Ok(i) => line[i].1 = value.normalized(),
            Err(i) => line.insert(i, (t, value.normalized())),
        }
        Ok(())
    }

    /// Engine-side belief (s08 3.2.4).
    pub fn belief(&self, a: ActorId, fact: &FactId, t: Instant) -> Option<Belief> {
        self.mind(a)?.belief(fact, t)
    }

    /// Every belief of an actor at t, by fact.
    pub fn beliefs(&self, a: ActorId, t: Instant) -> BTreeMap<FactId, Belief> {
        let Some(m) = self.mind(a) else { return BTreeMap::new() };
        m.mem.records.keys().filter_map(|f| m.belief(f, t).map(|b| (f.clone(), b))).collect()
    }

    /// s08 3.3.1 `all_items`, engine-side and unbounded (bug B4): sorted by (-(0.6 imp + 0.4 R), fact).
    pub fn ranked(&self, a: ActorId, t: Instant) -> Vec<Ranked> {
        let Some(m) = self.mind(a) else { return Vec::new() };
        let beliefs: BTreeMap<FactId, Belief> = m.mem.records.keys().filter_map(|f| m.belief(f, t).map(|b| (f.clone(), b))).collect();
        let sub_now = m.tl.sub_ms(t);
        let mut out: Vec<(f64, Ranked)> = beliefs
            .iter()
            .map(|(f, b)| {
                let score = -(0.6 * b.record.imp + 0.4 * b.r);
                let because: Vec<FactId> = b.record.because.iter().filter(|x| beliefs.contains_key(*x)).cloned().collect();
                let age_ms = (sub_now - m.tl.sub_ms(b.record.t)).max(0);
                let item = ViewItem {
                    fact: f.clone(),
                    value: b.value.clone(),
                    source: shown_source(b.record.source),
                    from: b.record.from.view(),
                    because,
                    confidence: math::round_to(b.eff, 3),
                    age_years: math::round_to(age_ms as f64 / MS_PER_YEAR, 2),
                };
                (score, Ranked { item, belief: b.clone() })
            })
            .collect();
        out.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.item.fact.cmp(&y.1.item.fact)));
        out.into_iter().map(|(_, r)| r).collect()
    }

    /// The bounded view an agent may read (s08 3.3.2). `limit` is clamped to the view cap.
    pub fn view(&self, a: ActorId, t: Instant, limit: usize) -> View {
        let items: Vec<ViewItem> = self.ranked(a, t).into_iter().map(|r| r.item).collect();
        let card = self.minds.get(&a).and_then(|m| m.card.clone());
        slice_view(card, &items, limit, &self.cfg)
    }

    /// The sealed port of one moment (s08 3.3.4).
    pub fn port(&self, a: ActorId, t: Instant) -> AgentPort {
        let items: Vec<ViewItem> = self.ranked(a, t).into_iter().map(|r| r.item).collect();
        let card = self.minds.get(&a).and_then(|m| m.card.clone());
        AgentPort::new(card, items, self.cfg.clone())
    }

    /// Whether any record of the fact learned at or before t exists (alive or not).
    pub fn ever_learned(&self, a: ActorId, fact: &FactId, t: Instant) -> bool {
        self.minds.get(&a).and_then(|m| m.records.get(fact)).is_some_and(|b| b.iter().any(|r| r.t <= t))
    }

    /// s08 3.3.3 (engine side: distinguishes Forgotten).
    pub fn can_assert(&self, a: ActorId, fact: &str, value: Option<&Value>, t: Instant) -> Verdict {
        let Ok(fid) = FactId::new(fact) else { return Verdict::BadClaim };
        if value.is_some_and(|v| !v.is_finite()) {
            return Verdict::BadClaim;
        }
        match self.belief(a, &fid, t) {
            None => {
                if self.ever_learned(a, &fid, t) {
                    Verdict::Forgotten
                } else {
                    Verdict::Unknown
                }
            }
            Some(b) => match value {
                Some(v) if !v.same(&b.value) => Verdict::ValueDiffers { held: b.value },
                _ => Verdict::Ok,
            },
        }
    }

    /// Failing verdicts of a list of claims, with their index.
    pub fn check(&self, a: ActorId, claims: &[Claim], t: Instant) -> Vec<(usize, Verdict)> {
        claims
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match self.can_assert(a, &c.fact, c.value.as_ref(), t) {
                Verdict::Ok => None,
                v => Some((i, v)),
            })
            .collect()
    }

    /// s08 3.2.5: move dead records to the cold layer; report facts whose hot layer emptied now.
    /// A pure index operation: every query answer is identical with or without it.
    pub fn forget_tick(&mut self, t: Instant, only: Option<ActorId>) -> Vec<(ActorId, FactId)> {
        let mut plan: Vec<(ActorId, FactId, Vec<RecordId>)> = Vec::new();
        for (a, mem) in &self.minds {
            if only.is_some_and(|o| o != *a) || mem.mark.is_some_and(|m| t < m) {
                continue;
            }
            let Some(m) = self.mind(*a) else { continue };
            for (f, bucket) in &mem.records {
                let dead: Vec<RecordId> = bucket.iter().filter(|r| !r.cold && r.t <= t && !m.alive_at(r, t)).map(|r| r.id.clone()).collect();
                plan.push((*a, f.clone(), dead));
            }
        }
        let mut gone = Vec::new();
        let mut marked: BTreeSet<ActorId> = BTreeSet::new();
        for (a, f, dead) in plan {
            let Some(mem) = self.minds.get_mut(&a) else { continue };
            marked.insert(a);
            if let Some(bucket) = mem.records.get_mut(&f) {
                for r in bucket.iter_mut() {
                    if dead.contains(&r.id) {
                        r.cold = true;
                    }
                }
                if !dead.is_empty() && bucket.iter().all(|r| r.cold) {
                    gone.push((a, f));
                }
            }
        }
        for a in marked {
            if let Some(mem) = self.minds.get_mut(&a) {
                mem.mark = Some(t);
            }
        }
        gone
    }

    /// Engine-only snapshot (s08 5.4).
    pub fn to_snapshot(&self) -> LedgerSnapshot {
        LedgerSnapshot::from(self.clone())
    }
    pub fn from_snapshot(s: LedgerSnapshot) -> KResult<Ledger> {
        Ledger::try_from(s)
    }
}

fn record_id(a: ActorId, l: &Learn, value: &Value, because: &[FactId], alts: &Option<Vec<Value>>, gist: &Option<Value>) -> RecordId {
    let j = |x: &dyn erased::Ser| x.json();
    let parts: Vec<serde_json::Value> = vec![
        j(&a),
        j(&l.fact),
        value.to_json(),
        j(&l.t),
        j(&l.source),
        j(&l.from),
        j(&because.to_vec()),
        j(&l.conf),
        j(&l.imp),
        alts.as_ref().map(|v| serde_json::Value::Array(v.iter().map(Value::to_json).collect())).unwrap_or(serde_json::Value::Null),
        gist.as_ref().map(Value::to_json).unwrap_or(serde_json::Value::Null),
        j(&l.supersedes),
    ];
    let bytes = we_core::canon::to_canon_bytes(&parts).unwrap_or_default();
    RecordId(we_core::canon::hash128(&bytes).hex()[..20].to_string())
}

mod erased {
    /// Canonical JSON value of any serializable part (an unserializable part becomes null).
    pub trait Ser {
        fn json(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> Ser for T {
        fn json(&self) -> serde_json::Value {
            we_core::canon::to_value(self).unwrap_or(serde_json::Value::Null)
        }
    }
}

/// One truth point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TruthPoint {
    pub t: Instant,
    pub value: Value,
}

/// One knower in a snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MindEntry {
    pub actor: ActorId,
    pub memory: KnowerMemory,
}

/// Serialized ledger (s08 5.4). Round trip reproduces identical views and serialisation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerSnapshot {
    pub version: u32,
    pub seed: WorldSeed,
    #[serde(default)]
    pub config: KnowledgeConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<Instant>,
    #[serde(default)]
    pub truth: BTreeMap<FactId, Vec<TruthPoint>>,
    #[serde(default)]
    pub minds: Vec<MindEntry>,
    #[serde(default)]
    pub evidence: Vec<WorldEvidence>,
    #[serde(default)]
    pub experiments: BTreeMap<String, ExperimentResult>,
    #[serde(default)]
    pub observables: BTreeMap<FactId, BTreeSet<String>>,
}

impl From<Ledger> for LedgerSnapshot {
    fn from(l: Ledger) -> LedgerSnapshot {
        LedgerSnapshot {
            version: SNAPSHOT_VERSION,
            seed: l.seed,
            config: l.cfg,
            now: l.now,
            truth: l.truth.into_iter().map(|(f, v)| (f, v.into_iter().map(|(t, value)| TruthPoint { t, value }).collect())).collect(),
            minds: l.minds.into_iter().map(|(actor, memory)| MindEntry { actor, memory }).collect(),
            evidence: l.evidence.into_values().collect(),
            experiments: l.experiments,
            observables: l.observables,
        }
    }
}

impl TryFrom<LedgerSnapshot> for Ledger {
    type Error = KnowledgeError;
    fn try_from(s: LedgerSnapshot) -> KResult<Ledger> {
        if s.version != SNAPSHOT_VERSION {
            return Err(KnowledgeError::Version(s.version));
        }
        let mut l = Ledger::with_config(s.seed, s.config);
        l.now = s.now;
        for (f, pts) in s.truth {
            let mut line: Vec<(Instant, Value)> = pts.into_iter().map(|p| (p.t, p.value)).collect();
            line.sort_by_key(|a| a.0);
            line.dedup_by(|a, b| a.0 == b.0);
            l.truth.insert(f, line);
        }
        for m in s.minds {
            let mut mem = m.memory;
            for b in mem.records.values_mut() {
                b.sort_by(|x, y| (x.t, &x.id).cmp(&(y.t, &y.id)));
            }
            if l.minds.insert(m.actor, mem).is_some() {
                return Err(KnowledgeError::Row(format!("duplicate knower {:?}", m.actor)));
            }
        }
        for ev in s.evidence {
            if l.evidence.insert(ev.id, ev).is_some() {
                return Err(KnowledgeError::Event("duplicate evidence id"));
            }
        }
        l.experiments = s.experiments;
        l.observables = s.observables;
        Ok(l)
    }
}
