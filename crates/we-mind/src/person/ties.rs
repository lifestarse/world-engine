//! The directed tie book, lazy decay, the talk rule and event appraisal (s07 3.11; Py person/ties.py,
//! tie_rules.py, appraisal.py).
//!
//! `ties[a][b]` is how a sees b. close and trust (-100..100) are always present; the sparse scales fear
//! (0..100), respect (-100..100), grudge (0..100) and debt (-100..100, > 0: a thinks b owes a) default to a
//! per-pair base. Fear, respect and grudge decay toward the base with half-lives in local days [OWNER].
//! Deed rules follow the CiF / Prom Week structure (McCoy et al. 2011) [OWNER deltas].

use crate::config::TieConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::scales::TieScale;
use we_contracts::world::TieRow;
use we_core::id::{ActorId, PersonId};
use we_core::math;
use we_core::time::Instant;

/// Every tie axis: the two dense ones and the four sparse ones of the contracts' `TieScale`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TieAxis {
    Close,
    Trust,
    Fear,
    Respect,
    Grudge,
    Debt,
}

impl TieAxis {
    pub const ALL: [TieAxis; 6] = [TieAxis::Close, TieAxis::Trust, TieAxis::Fear, TieAxis::Respect, TieAxis::Grudge, TieAxis::Debt];
    /// Value range.
    pub fn range(self) -> (i32, i32) {
        match self {
            TieAxis::Fear | TieAxis::Grudge => (0, 100),
            _ => (-100, 100),
        }
    }
    /// The contracts scale of any axis (every axis has one now; `sparse` names only the sparse ones).
    pub fn scale(self) -> TieScale {
        match self {
            TieAxis::Close => TieScale::Close,
            TieAxis::Trust => TieScale::Trust,
            TieAxis::Fear => TieScale::Fear,
            TieAxis::Respect => TieScale::Respect,
            TieAxis::Grudge => TieScale::Grudge,
            TieAxis::Debt => TieScale::Debt,
        }
    }
    /// The contracts scale of a sparse axis.
    pub fn sparse(self) -> Option<TieScale> {
        match self {
            TieAxis::Fear => Some(TieScale::Fear),
            TieAxis::Respect => Some(TieScale::Respect),
            TieAxis::Grudge => Some(TieScale::Grudge),
            TieAxis::Debt => Some(TieScale::Debt),
            _ => None,
        }
    }
    /// Half-life in local days (None: no decay).
    pub fn half_days(self, cfg: &TieConfig) -> Option<f64> {
        match self {
            TieAxis::Fear => Some(cfg.fear_half_days),
            TieAxis::Respect => Some(cfg.respect_half_days),
            TieAxis::Grudge => Some(cfg.grudge_half_days),
            _ => None,
        }
    }
    fn clamp(self, v: i32) -> i8 {
        let (lo, hi) = self.range();
        v.clamp(lo, hi) as i8
    }
}

impl From<TieScale> for TieAxis {
    fn from(s: TieScale) -> TieAxis {
        match s {
            TieScale::Fear => TieAxis::Fear,
            TieScale::Respect => TieAxis::Respect,
            TieScale::Grudge => TieAxis::Grudge,
            TieScale::Debt => TieAxis::Debt,
            TieScale::Close => TieAxis::Close,
            TieScale::Trust => TieAxis::Trust,
        }
    }
}

/// A directed tie.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tie {
    pub close: i8,
    pub trust: i8,
    /// Last change of close or trust.
    pub last_m: i64,
    /// Sparse scale: value and anchor minute.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sparse: BTreeMap<TieScale, (i8, i64)>,
}

impl Tie {
    pub fn new(close: i8, trust: i8, m: i64) -> Tie {
        Tie { close, trust, last_m: m, sparse: BTreeMap::new() }
    }
    /// shift(tie, dc, dt, m): clamped; when the actual change is (0, 0) last_m is not touched.
    pub fn shift(&mut self, dc: i32, dt: i32, m: i64) -> (i32, i32) {
        let c = TieAxis::Close.clamp(i32::from(self.close) + dc);
        let t = TieAxis::Trust.clamp(i32::from(self.trust) + dt);
        let d = (i32::from(c) - i32::from(self.close), i32::from(t) - i32::from(self.trust));
        if d != (0, 0) {
            self.close = c;
            self.trust = t;
            self.last_m = m;
        }
        d
    }
}

/// Relation kinds with a start tie [own].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    Mother,
    Father,
    Brother,
    Sister,
    Grandmother,
    Grandfather,
    Husband,
    /// [NEW] symmetric of husband.
    Wife,
    Partner,
    Son,
    Daughter,
    Cousin,
    Friend,
    Colleague,
    Boss,
    Neighbour,
    Landlord,
    Acquaintance,
    Unknown,
}

impl RelationKind {
    /// (close, trust) at the start.
    pub fn start(self) -> (i8, i8) {
        match self {
            RelationKind::Mother => (70, 70),
            RelationKind::Father => (60, 65),
            RelationKind::Brother => (50, 55),
            RelationKind::Sister => (55, 55),
            RelationKind::Grandmother => (60, 70),
            RelationKind::Grandfather => (55, 65),
            RelationKind::Husband | RelationKind::Wife => (75, 70),
            RelationKind::Partner => (70, 65),
            RelationKind::Son | RelationKind::Daughter => (80, 70),
            RelationKind::Cousin => (30, 35),
            RelationKind::Friend => (50, 50),
            RelationKind::Colleague => (15, 20),
            RelationKind::Boss => (10, 20),
            RelationKind::Neighbour => (5, 10),
            RelationKind::Landlord => (0, 10),
            RelationKind::Acquaintance | RelationKind::Unknown => (0, 0),
        }
    }
}

/// start_tie(relation, m).
pub fn start_tie(rel: RelationKind, m: i64) -> Tie {
    let (c, t) = rel.start();
    Tie::new(c, t, m)
}

/// Base values per pair (kinship can raise them). The default is 0 everywhere.
pub trait TieBases {
    fn base(&self, a: PersonId, b: PersonId, axis: TieAxis) -> i8;
}

/// All bases 0.
#[derive(Copy, Clone, Debug, Default)]
pub struct NoBases;

impl TieBases for NoBases {
    fn base(&self, _: PersonId, _: PersonId, _: TieAxis) -> i8 {
        0
    }
}

impl TieBases for BTreeMap<(PersonId, PersonId), (i8, i8)> {
    /// (close, trust) bases per pair (from kinship); sparse bases 0.
    fn base(&self, a: PersonId, b: PersonId, axis: TieAxis) -> i8 {
        match (self.get(&(a, b)), axis) {
            (Some((c, _)), TieAxis::Close) => *c,
            (Some((_, t)), TieAxis::Trust) => *t,
            _ => 0,
        }
    }
}

/// A change of one tie axis (for the TieChanged event).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TieChange {
    pub a: PersonId,
    pub b: PersonId,
    pub axis: TieAxis,
    pub delta: i32,
}

/// Value of a scale at now: `clamp(round(base + (v - base) * 0.5^((now - m) / (half * day_min))))`.
pub fn scale_at(tie: &Tie, axis: TieAxis, now: i64, base: i8, day_min: u32, cfg: &TieConfig) -> i8 {
    let (v, m) = match axis {
        TieAxis::Close => return tie.close,
        TieAxis::Trust => return tie.trust,
        s => match tie.sparse.get(&s.sparse().expect("sparse axis")) {
            Some(&(v, m)) => (v, m),
            None => return base,
        },
    };
    let Some(half) = axis.half_days(cfg) else { return v };
    if now <= m || v == base {
        return v;
    }
    let k = math::powf(0.5, (now - m) as f64 / (half * f64::from(day_min.max(1))));
    axis.clamp(math::round_half_even(f64::from(base) + f64::from(i32::from(v) - i32::from(base)) * k) as i32)
}

/// The tie book.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TieBook(pub BTreeMap<PersonId, BTreeMap<PersonId, Tie>>);

impl TieBook {
    pub fn get(&self, a: PersonId, b: PersonId) -> Option<&Tie> {
        self.0.get(&a).and_then(|m| m.get(&b))
    }
    pub fn insert(&mut self, a: PersonId, b: PersonId, t: Tie) {
        self.0.entry(a).or_default().insert(b, t);
    }
    /// Ties a -> anyone, in id order.
    pub fn of(&self, a: PersonId) -> impl Iterator<Item = (PersonId, &Tie)> {
        self.0.get(&a).into_iter().flat_map(|m| m.iter().map(|(b, t)| (*b, t)))
    }
    pub fn len(&self) -> usize {
        self.0.values().map(|m| m.len()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Value of a -> b on an axis at now (missing tie: the base).
    #[allow(clippy::too_many_arguments)]
    pub fn value(&self, a: PersonId, b: PersonId, axis: TieAxis, now: i64, bases: &dyn TieBases, day_min: u32, cfg: &TieConfig) -> i8 {
        let base = bases.base(a, b, axis);
        self.get(a, b).map_or(base, |t| scale_at(t, axis, now, base, day_min, cfg))
    }

    /// shift_scale: d = clamp(delta, -MAX_STEP, MAX_STEP); new = clamp(current + d). No-op when nothing
    /// changes on an existing tie; otherwise stored with anchor now. Returns the actual change.
    #[allow(clippy::too_many_arguments)]
    pub fn shift_scale(&mut self, a: PersonId, b: PersonId, axis: TieAxis, delta: i32, now: i64, bases: &dyn TieBases, day_min: u32, cfg: &TieConfig) -> i32 {
        if a == b {
            return 0;
        }
        let d = delta.clamp(-cfg.max_step, cfg.max_step);
        let base = bases.base(a, b, axis);
        let existed = self.get(a, b).is_some();
        let cur = self.value(a, b, axis, now, bases, day_min, cfg);
        let new = axis.clamp(i32::from(cur) + d);
        if new == cur && existed {
            return 0;
        }
        let tie = self.0.entry(a).or_default().entry(b).or_insert_with(|| Tie::new(bases.base(a, b, TieAxis::Close), bases.base(a, b, TieAxis::Trust), now));
        match axis {
            TieAxis::Close => {
                tie.close = new;
                tie.last_m = now;
            }
            TieAxis::Trust => {
                tie.trust = new;
                tie.last_m = now;
            }
            s => {
                let key = s.sparse().expect("sparse axis");
                if new == base && base == 0 {
                    tie.sparse.remove(&key);
                } else {
                    tie.sparse.insert(key, (new, now));
                }
            }
        }
        i32::from(new) - i32::from(cur)
    }

    /// The talk rule: close +2, trust +1 in both directions, only if the tie last changed at least
    /// `talk_gap_min` ago; a missing tie always gets the delta.
    pub fn talk(&mut self, a: PersonId, b: PersonId, now: i64, bases: &dyn TieBases, cfg: &TieConfig) -> Vec<TieChange> {
        let mut out = Vec::new();
        if a == b {
            return out;
        }
        for (x, y) in [(a, b), (b, a)] {
            let due = self.get(x, y).is_none_or(|t| now - t.last_m >= cfg.talk_gap_min);
            if !due {
                continue;
            }
            let tie = self.0.entry(x).or_default().entry(y).or_insert_with(|| Tie::new(bases.base(x, y, TieAxis::Close), bases.base(x, y, TieAxis::Trust), now));
            let (dc, dt) = tie.shift(2, 1, now);
            if dc != 0 {
                out.push(TieChange { a: x, b: y, axis: TieAxis::Close, delta: dc });
            }
            if dt != 0 {
                out.push(TieChange { a: x, b: y, axis: TieAxis::Trust, delta: dt });
            }
        }
        out
    }

    /// Drops the sparse scales that have faded to a base of 0. Value and anchor of the others stay:
    /// `scale_at` reads them lazily, and rewriting the rounded value at every call would stop the decay as
    /// soon as the loss between two calls is under half a point (DECISIONS 26).
    pub fn decay(&mut self, now: i64, bases: &dyn TieBases, day_min: u32, cfg: &TieConfig) {
        for (a, row) in self.0.iter_mut() {
            for (b, tie) in row.iter_mut() {
                let keys: Vec<TieScale> = tie.sparse.keys().copied().collect();
                for k in keys {
                    let axis = TieAxis::from(k);
                    if axis.half_days(cfg).is_none() {
                        continue;
                    }
                    let base = bases.base(*a, *b, axis);
                    if base == 0 && scale_at(tie, axis, now, base, day_min, cfg) == 0 {
                        tie.sparse.remove(&k);
                    }
                }
            }
        }
    }

    /// Contract rows of every tie (values at now).
    pub fn rows(&self, now: i64, bases: &dyn TieBases, day_min: u32, cfg: &TieConfig) -> Vec<TieRow> {
        let mut out = Vec::new();
        for (a, row) in &self.0 {
            for (b, t) in row {
                let v = |ax| i32::from(scale_at(t, ax, now, bases.base(*a, *b, ax), day_min, cfg));
                out.push(TieRow {
                    a: ActorId::Person(*a),
                    b: ActorId::Person(*b),
                    close: i32::from(t.close),
                    trust: i32::from(t.trust),
                    since: Instant::at_minute(t.last_m),
                    fear: v(TieAxis::Fear),
                    respect: v(TieAxis::Respect),
                    grudge: v(TieAxis::Grudge),
                    debt: v(TieAxis::Debt),
                });
            }
        }
        out
    }
}

/// Role of an observer in a deed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TieRole {
    Victim,
    Beneficiary,
    Witness,
}

/// Kinds of deeds appraised by observers.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeedKind {
    Helped,
    PulledOut,
    Saved,
    Gift,
    Lent,
    Repaid,
    NotRepaid,
    Insulted,
    Struck,
    Betrayed,
    OrderLosses,
    SharedDanger,
    LieExposed,
    IgnoredRequest,
    Threatened,
    Spared,
}

use TieAxis::{Close as C, Debt as D, Fear as F, Grudge as G, Respect as R, Trust as T};

/// RULES[deed][role] -> deltas [OWNER] (s07 3.11 table).
pub fn deed_rule(deed: DeedKind, role: TieRole) -> &'static [(TieAxis, i32)] {
    use DeedKind::*;
    use TieRole::*;
    match (deed, role) {
        (Helped, Beneficiary) => &[(C, 4), (T, 4), (D, -3)],
        (Helped, Witness) => &[(R, 2)],
        (PulledOut, Beneficiary) => &[(C, 10), (T, 10), (D, -10)],
        (PulledOut, Witness) => &[(R, 5), (T, 2)],
        (Saved, Beneficiary) => &[(C, 15), (T, 15), (D, -20), (R, 5)],
        (Saved, Witness) => &[(R, 8)],
        (Gift, Beneficiary) => &[(C, 5), (D, -5)],
        (Gift, Witness) => &[(R, 1)],
        (Lent, Beneficiary) => &[(T, 2), (D, -10)],
        (Repaid, Beneficiary) => &[(T, 8), (D, 10)],
        (Repaid, Witness) => &[(R, 2)],
        (NotRepaid, Victim) => &[(T, -12), (G, 10)],
        (NotRepaid, Witness) => &[(R, -4), (T, -3)],
        (Insulted, Victim) => &[(C, -6), (G, 10), (R, -4)],
        (Insulted, Witness) => &[(R, -3)],
        (Struck, Victim) => &[(C, -10), (T, -8), (G, 15), (F, 10)],
        (Struck, Witness) => &[(F, 4), (R, -2)],
        (Betrayed, Victim) => &[(C, -25), (T, -30), (G, 25)],
        (Betrayed, Witness) => &[(T, -15), (R, -10)],
        (OrderLosses, Victim) => &[(T, -10), (G, 8), (R, -5)],
        (OrderLosses, Witness) => &[(T, -5)],
        (SharedDanger, Victim) | (SharedDanger, Beneficiary) => &[(C, 6), (T, 4)],
        (SharedDanger, Witness) => &[(C, 2)],
        (LieExposed, Victim) => &[(T, -20), (G, 8)],
        (LieExposed, Witness) => &[(T, -10), (R, -5)],
        (IgnoredRequest, Victim) => &[(C, -4), (T, -3), (G, 4)],
        (Threatened, Victim) => &[(F, 12), (G, 6), (T, -5)],
        (Threatened, Witness) => &[(F, 3)],
        (Spared, Beneficiary) => &[(D, -15), (F, 5), (G, -10)],
        (Spared, Witness) => &[(R, 3)],
        _ => &[],
    }
}

/// A deed as perceived (the actor is who the observer believes did it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerceivedDeed {
    pub kind: DeedKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<PersonId>,
    pub perceived_by: Vec<PersonId>,
    /// SharedDanger: all participants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<Vec<PersonId>>,
    /// 0..1 magnitude multiplier.
    pub scale: f64,
}

/// Appraise a perceived deed for one observer. World truth never enters: the actor field is the
/// observer's belief, so misperception yields misplaced grudges.
#[allow(clippy::too_many_arguments)]
pub fn apply_perceived(book: &mut TieBook, observer: PersonId, deed: &PerceivedDeed, role: TieRole, now: i64, bases: &dyn TieBases, day_min: u32, cfg: &TieConfig) -> Vec<TieChange> {
    let mut out = Vec::new();
    if !deed.perceived_by.contains(&observer) {
        return out;
    }
    let k = if deed.scale.is_nan() { 0.0 } else { deed.scale.clamp(0.0, 1.0) };
    let targets: Vec<PersonId> = match (&deed.with, deed.kind) {
        (Some(w), DeedKind::SharedDanger) => {
            let mut v: Vec<PersonId> = w.iter().copied().filter(|p| *p != observer).collect();
            v.sort();
            v.dedup();
            v
        }
        _ => deed.actor.filter(|a| *a != observer).into_iter().collect(),
    };
    for t in targets {
        for &(axis, delta) in deed_rule(deed.kind, role) {
            let d = math::round_half_even(f64::from(delta) * k) as i32;
            if d != 0 {
                let ch = book.shift_scale(observer, t, axis, d, now, bases, day_min, cfg);
                if ch != 0 {
                    out.push(TieChange { a: observer, b: t, axis, delta: ch });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: PersonId = PersonId(1);
    const B: PersonId = PersonId(2);
    const CC: PersonId = PersonId(3);

    fn cfg() -> TieConfig {
        TieConfig::default()
    }

    #[test]
    fn start_and_shift() {
        assert_eq!(start_tie(RelationKind::Mother, 0).close, 70);
        assert_eq!(start_tie(RelationKind::Friend, 0).close, 50);
        assert_eq!(start_tie(RelationKind::Boss, 0).close, 10);
        assert_eq!(start_tie(RelationKind::Landlord, 0).close, 0);
        let mut t = Tie::new(99, 0, 5);
        assert_eq!(t.shift(10, 0, 9), (1, 0));
        assert_eq!(t.close, 100);
        assert_eq!(t.last_m, 9);
        assert_eq!(t.shift(10, 0, 20), (0, 0));
        assert_eq!(t.last_m, 9);
    }

    #[test]
    fn talk_gap() {
        let mut b = TieBook::default();
        b.insert(A, B, Tie::new(0, 0, 100));
        b.insert(B, A, Tie::new(0, 0, 100));
        assert!(b.talk(A, B, 159, &NoBases, &cfg()).is_empty());
        let ch = b.talk(A, B, 160, &NoBases, &cfg());
        assert_eq!(ch.len(), 4);
        assert_eq!((b.get(A, B).unwrap().close, b.get(A, B).unwrap().trust), (2, 1));
        let mut fresh = TieBook::default();
        assert_eq!(fresh.talk(A, CC, 0, &NoBases, &cfg()).len(), 4);
    }

    #[test]
    fn sparse_scales() {
        let c = cfg();
        let mut b = TieBook::default();
        assert_eq!(b.shift_scale(A, B, TieAxis::Fear, 10, 0, &NoBases, 1440, &c), 10);
        assert!(b.get(A, B).is_some() && b.get(B, A).is_none());
        assert_eq!(b.shift_scale(A, B, TieAxis::Grudge, 500, 0, &NoBases, 1440, &c), 30);
        let mut z = TieBook::default();
        assert_eq!(z.shift_scale(A, B, TieAxis::Fear, -20, 0, &NoBases, 1440, &c), 0);
        assert_eq!(z.value(A, B, TieAxis::Fear, 0, &NoBases, 1440, &c), 0);
        let mut d = TieBook::default();
        d.shift_scale(A, B, TieAxis::Fear, 20, 0, &NoBases, 1440, &c);
        assert_eq!(d.value(A, B, TieAxis::Fear, 7 * 1440, &NoBases, 1440, &c), 10);
        d.decay(7 * 1440, &NoBases, 1440, &c);
        assert_eq!(d.get(A, B).unwrap().sparse[&TieScale::Fear], (20, 0), "value and anchor stay");
        assert_eq!(d.value(A, B, TieAxis::Fear, 7 * 1440, &NoBases, 1440, &c), 10);
        d.decay(1_000 * 1440, &NoBases, 1440, &c);
        assert!(d.get(A, B).unwrap().sparse.is_empty());
        let rows = b.rows(0, &NoBases, 1440, &c);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].grudge, 30);
    }

    /// However often the daily pass calls `decay`, a scale fades by its half-life: the loss between two
    /// calls is mostly under half a point and must not be rounded away.
    #[test]
    fn frequent_decay_calls_do_not_stop_the_decay() {
        let c = cfg();
        for step in [720, 1440] {
            let mut book = TieBook::default();
            let mut tie = Tie::new(0, 0, 0);
            for k in [TieScale::Grudge, TieScale::Respect, TieScale::Fear] {
                tie.sparse.insert(k, (60, 0));
            }
            book.insert(A, B, tie);
            let untouched = book.clone();
            for now in (step..=330 * 1440).step_by(step as usize) {
                book.decay(now, &NoBases, 1440, &c);
                for axis in [TieAxis::Grudge, TieAxis::Respect, TieAxis::Fear] {
                    let value = |b: &TieBook| b.value(A, B, axis, now, &NoBases, 1440, &c);
                    assert_eq!(value(&book), value(&untouched), "{axis:?} at minute {now}, a call every {step} minutes");
                }
            }
            assert_eq!(book.value(A, B, TieAxis::Grudge, 330 * 1440, &NoBases, 1440, &c), 0);
            let left: Vec<TieScale> = book.get(A, B).unwrap().sparse.keys().copied().collect();
            assert_eq!(left, [TieScale::Respect], "the faded scales are gone");
        }
    }

    #[test]
    fn perceived_deeds() {
        let c = cfg();
        let mut book = TieBook::default();
        let deed = PerceivedDeed { kind: DeedKind::Struck, actor: Some(B), perceived_by: vec![A], with: None, scale: 1.0 };
        assert!(apply_perceived(&mut book, CC, &deed, TieRole::Witness, 0, &NoBases, 1440, &c).is_empty());
        assert!(book.is_empty());
        apply_perceived(&mut book, A, &deed, TieRole::Victim, 0, &NoBases, 1440, &c);
        assert!(book.value(A, B, TieAxis::Grudge, 0, &NoBases, 1440, &c) > 0);
        assert!(book.get(B, A).is_none());
        let shared = PerceivedDeed { kind: DeedKind::SharedDanger, actor: None, perceived_by: vec![A], with: Some(vec![A, B, CC]), scale: 1.0 };
        let mut b2 = TieBook::default();
        apply_perceived(&mut b2, A, &shared, TieRole::Victim, 0, &NoBases, 1440, &c);
        assert!(b2.get(A, B).is_some() && b2.get(A, CC).is_some());
        let half = PerceivedDeed { scale: 0.5, ..deed };
        let mut b3 = TieBook::default();
        apply_perceived(&mut b3, A, &half, TieRole::Victim, 0, &NoBases, 1440, &c);
        assert_eq!(b3.value(A, B, TieAxis::Close, 0, &NoBases, 1440, &c), -5);
    }

    #[test]
    fn kin_bases() {
        let c = cfg();
        let mut bases: BTreeMap<(PersonId, PersonId), (i8, i8)> = BTreeMap::new();
        bases.insert((A, B), (60, 65));
        let mut book = TieBook::default();
        assert_eq!(book.value(A, B, TieAxis::Close, 0, &bases, 1440, &c), 60);
        book.shift_scale(A, B, TieAxis::Close, 5, 0, &bases, 1440, &c);
        assert_eq!(book.get(A, B).unwrap().close, 65);
        assert_eq!(book.get(A, B).unwrap().trust, 65);
    }
}
