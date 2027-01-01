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
use std::sync::OnceLock;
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
pub const SOURCE_WEIGHT: [(MemorySource, f64); 5] = [
    (MemorySource::Seen, 1.0),
    (MemorySource::Inferred, 0.8),
    (MemorySource::Heard, 0.7),
    (MemorySource::Lie, 0.7),
    (MemorySource::Guess, 0.4),
];

pub fn source_weight(s: MemorySource) -> f64 {
    SOURCE_WEIGHT
        .iter()
        .find(|(k, _)| *k == s)
        .map(|(_, w)| *w)
        .unwrap_or(0.0)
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
    /// \[NEW\] Instants of repeated learns from the same source folded into this record (a subset of
    /// `rehearsals`); kept so the merge can be re-canonicalised order-independently.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeats: Vec<Instant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<RecordId>,
    /// \[NEW\] When whoever saw it last saw it so, of a thing that is so only for a while (a locked door): hearsay keeps
    /// it, and the later sight wins over the earlier. None = nobody asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<Instant>,
    /// Index layer (s08 3.2.5 cold store): set by `forget_tick`, never changes an answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cold: bool,
    /// \[NEW\] Its thresholds, once somebody asked for them.
    #[serde(skip)]
    pub holds: Holds,
}

/// \[NEW\] What `Mind::holds_for` drew for a record: a function of its id, which never changes, and of the asker, who is
/// noted with it. No part of the record: records are equal whether it was drawn or not, and it is not saved.
#[derive(Clone, Debug, Default)]
pub struct Holds(OnceLock<Drawn>);

#[derive(Copy, Clone, Debug)]
struct Drawn {
    actor: ActorId,
    forget: Stream,
    beta: f64,
    holds: (f64, f64),
}

impl PartialEq for Holds {
    fn eq(&self, _: &Holds) -> bool {
        true
    }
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
    /// \[NEW\] How long this mind keeps things, over how long a man does (`MindCard::keeps`); None = as a man.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keeps: Option<f64>,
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
    /// \[NEW\] `Record::as_of`.
    pub as_of: Option<Instant>,
}

impl Learn {
    pub fn new(fact: FactId, value: Value, t: Instant) -> Learn {
        Learn {
            fact,
            value,
            t,
            source: MemorySource::Seen,
            from: Provenance::None,
            because: Vec::new(),
            conf: 0.9,
            imp: 0.5,
            alts: None,
            gist: None,
            supersedes: None,
            as_of: None,
        }
    }
    /// \[NEW\] Somebody saw it so at `seen`, and it may have changed since.
    pub fn with_as_of(mut self, seen: Instant) -> Learn {
        self.as_of = Some(seen);
        self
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

impl Belief {
    /// \[NEW\] As of when he knows it: when it was seen so, else when he learnt it.
    pub fn as_of(&self) -> Instant {
        self.record.as_of.unwrap_or(self.record.t)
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
    /// The last forgetting pass: a cold record was gone by then.
    passed: Option<Instant>,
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
        if let Some(k) = self.mem.keeps {
            s *= k;
        }
        let mut start = start0;
        let mut segments = vec![(start, s)];
        if self.mem.immortal {
            return Fate {
                segments,
                forget_at: f64::INFINITY,
                distort_at: f64::INFINITY,
            };
        }
        let (k_forget, k_distort) = self.holds_for(rec);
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
        Fate {
            segments,
            forget_at: forget_at.unwrap_or(start + s * k_forget),
            distort_at: distort_at.unwrap_or(start + s * k_distort),
        }
    }

    /// How long a record holds without a rehearsal, in stabilities: till it is gone and till it is distorted.
    fn holds_for(&self, rec: &Record) -> (f64, f64) {
        let known = rec.holds.0.get_or_init(|| Drawn {
            actor: self.actor,
            forget: self.forget,
            beta: self.cfg.beta,
            holds: self.draw_holds(rec),
        });
        let (actor, beta) = (self.actor, self.cfg.beta);
        if known.actor == actor && known.forget == self.forget && known.beta == beta {
            known.holds
        } else {
            // Drawn for the mind this one was copied from.
            self.draw_holds(rec)
        }
    }

    fn draw_holds(&self, rec: &Record) -> (f64, f64) {
        let key = (self.actor, rec.id.0.as_str());
        let u = 0.05 + 0.90 * self.forget.unit(key);
        let d = u + (1.0 - u) * 0.5 * self.distort.unit(key);
        let inv = -1.0 / self.cfg.beta;
        (math::powf(u, inv) - 1.0, math::powf(d, inv) - 1.0)
    }

    /// \[NEW\] The rehearsals of a living record without those that no longer tell on it from `now` on. Rehearsals
    /// in quick succession add to the stability just the time between the first and the last of them, so the ones in the
    /// middle say nothing. None = all of them tell.
    pub(crate) fn thinned(&self, rec: &Record, now: Instant) -> Option<Vec<Instant>> {
        let times = &rec.rehearsals;
        if times.len() < 3 || self.mem.immortal {
            return None;
        }
        let (k_forget, k_distort) = self.holds_for(rec);
        let (mut start, mut s) = self.fate(rec).segments[0];
        let mut distorted = false;
        let mut kept = Vec::new();
        for (i, t) in times.iter().enumerate() {
            let next = times.get(i + 1).filter(|n| **n <= now);
            let limit = if distorted { k_forget } else { k_distort };
            if next.is_some_and(|n| self.tl.sub_years(*n) - start < s * limit.min(2.0)) {
                continue;
            }
            kept.push(*t);
            let gap = self.tl.sub_years(*t) - start;
            if gap > 0.0 {
                distorted |= gap >= s * k_distort;
                s *= 1.0 + (gap / s).min(2.0);
                start += gap;
            }
        }
        (kept.len() < times.len()).then_some(kept)
    }

    /// (alive, R, distorted) of a record at subjective years `sub`.
    pub(crate) fn state_sub(&self, rec: &Record, sub: f64) -> (bool, f64, bool) {
        if rec.cold && self.passed.is_some_and(|m| sub >= self.tl.sub_years(m)) {
            return (false, 0.0, true);
        }
        let f = self.fate(rec);
        if sub >= f.forget_at {
            return (false, 0.0, true);
        }
        let seg = f
            .segments
            .iter()
            .rev()
            .find(|(st, _)| *st <= sub)
            .copied()
            .unwrap_or(f.segments[0]);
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
        // One record: nothing replaces it and nothing competes with it.
        if let [r] = recs[..] {
            let (alive, rr, dist) = self.state_sub(r, sub);
            return alive.then(|| Belief {
                record: r.clone(),
                r: rr,
                value: self.remembered(r, dist),
                eff: r.conf * (0.4 + 0.6 * rr),
                stated: r.conf,
                source: r.source,
            });
        }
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
            if fin.id != r.id
                && self.state_sub(fin, sub).0
                && v.canonical() != fin.value.canonical()
            {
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
                Some((o, b)) => order
                    .total_cmp(o)
                    .then(rec.t.cmp(&b.record.t))
                    .then(rec.id.cmp(&b.record.id))
                    .is_gt(),
            };
            if better {
                best = Some((
                    order,
                    Belief {
                        record: rec.clone(),
                        r: rr,
                        value: v,
                        eff,
                        stated: fin.conf,
                        source: fin.source,
                    },
                ));
            }
        }
        best.map(|(_, b)| b)
    }

    /// A held fact with its belief as an item of a view at `t`.
    pub(crate) fn ranked_item(
        &self,
        fact: &FactId,
        b: Belief,
        because: Vec<FactId>,
        t: Instant,
    ) -> Ranked {
        let age_ms = (self.tl.sub_ms(t) - self.tl.sub_ms(b.record.t)).max(0);
        let item = ViewItem {
            fact: fact.clone(),
            value: b.value.clone(),
            source: shown_source(b.record.source),
            from: b.record.from.view(),
            because,
            confidence: math::round_to(b.eff, 3),
            age_years: math::round_to(age_ms as f64 / MS_PER_YEAR, 2),
        };
        Ranked { item, belief: b }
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
            let m = if m.is_finite() && m.abs() < 9.0e18 {
                m as i64
            } else {
                *i
            };
            Some(Value::Int(if m != *i {
                m
            } else {
                i.saturating_add(sign as i64)
            }))
        }
        Value::Float(x) => {
            let m = math::round_to(x * (1.0 + shift), 6);
            let out = if m != *x {
                m
            } else {
                math::round_to(x + 0.1 * sign, 6)
            };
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
        Ledger {
            seed,
            cfg,
            now: None,
            truth: BTreeMap::new(),
            minds: BTreeMap::new(),
            evidence: BTreeMap::new(),
            experiments: BTreeMap::new(),
            observables: BTreeMap::new(),
        }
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

mod learning_and_recall;
