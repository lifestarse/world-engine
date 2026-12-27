//! What an expression can read at a place. One formula each, for plain numbers and for lines with a band, so that a
//! condition is proved with the same arithmetic with which it is worked out (`World.read` of kernel.py, whose text
//! became code twice).
//!
//! In the code of a bound law `Op::Slot(n)` is number n of [`super::bind::Binding::gauges`]. What cannot change (a
//! number of a thing, everything kept in an outside node) is a constant in the code and has no gauge.
use super::store::SlotId;
use super::Ms;
use crate::expr::run::{Arith, Stop};

/// The cause in `Stop::Math` when a temperature is asked of a node that holds nothing with a heat capacity. It is no gap:
/// a law that reads it rests.
pub const EMPTY: &str = "the temperature of something empty";

/// The heat of a node and what holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Warmth {
    pub node: String,
    pub heat: SlotId,
    /// Every kind of the node with h or c_p: store, h, c_p. Sorted by name of the kind.
    pub kinds: Vec<(SlotId, f64, f64)>,
    pub capacity0: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Gauge {
    /// A state or a store of energy as it is.
    Level(SlotId),
    /// An amount of a kind, or of all kinds with a tag: the sum of max(x, 0).
    Amount(Vec<SlotId>),
    /// `a.m`: the sum of amount x kg, plus 1e-30 kg.
    Mass(Vec<(SlotId, f64)>),
    /// `a.gas`: the sum of max(x, 0) / M.
    Moles(Vec<(SlotId, f64)>),
    /// `a.C`: the sum of max(x, 0) x c_p, plus 1e-30.
    Capacity(Warmth),
    /// `a.heat`: H minus the sum of x h.
    Heat(Warmth),
    /// `a.T`: T0 + heat / capacity, or [`EMPTY`] if the capacity is not above 1e-9 capacity0 + 1e-24.
    Temperature(Warmth),
    /// `left`: the least of max(x, 0) / n over what a reaction uses up and is no gas.
    Left(Vec<(SlotId, f64)>),
    /// `a.age`, `l.age`: seconds since `born_ms`, plus `start_s`.
    Age { born_ms: Ms, start_s: f64 },
    /// `w.<cycle>`: the share 0..1 of a cycle that has passed.
    Phase { length_ms: Ms },
}

/// Where a gauge reads: an instant, or a stretch of a step.
pub trait Reader<V> {
    fn level(&self, s: SlotId) -> Result<V, Stop>;
    /// Seconds since an instant. From whole ms, so the same at every slicing.
    fn since(&self, born_ms: Ms) -> Result<V, Stop>;
    /// (now mod length) / length, from whole ms. Over a stretch that passes the end of the cycle: the band 0..1.
    fn phase(&self, length_ms: Ms) -> Result<V, Stop>;
}

impl Gauge {
    pub fn read<V: Arith, R: Reader<V>>(&self, at: &R) -> Result<V, Stop> {
        let _ = at;
        todo!("task bind")
    }

    /// The stores it reads.
    pub fn stores(&self) -> Vec<SlotId> {
        todo!("task bind")
    }

    /// Does it change by time alone?
    pub fn is_clock(&self) -> bool {
        matches!(self, Gauge::Age { .. } | Gauge::Phase { .. })
    }
}
