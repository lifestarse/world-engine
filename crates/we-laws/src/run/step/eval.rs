//! Conditions and rates at one instant (`flags`, `rates` of kernel.py).
use super::super::bind::{Bound, Gate};
use super::super::gauge::Reader;
use super::super::store::SlotId;
use super::super::world::GapNote;
use super::super::Ms;
use super::Ctx;
use crate::expr::run::{Env, Stop};

/// The stores of an island at one whole ms.
#[derive(Copy, Clone, Debug)]
pub struct Point<'a> {
    pub ctx: &'a Ctx<'a>,
    /// In the order of the slots of the island.
    pub values: &'a [f64],
    pub at_ms: Ms,
}

impl Reader<f64> for Point<'_> {
    fn level(&self, s: SlotId) -> Result<f64, Stop> {
        let _ = s;
        todo!("task step")
    }
    fn since(&self, born_ms: Ms) -> Result<f64, Stop> {
        let _ = born_ms;
        todo!("task step")
    }
    fn phase(&self, length_ms: Ms) -> Result<f64, Stop> {
        let _ = length_ms;
        todo!("task step")
    }
}

/// `Op::Slot(n)` is gauge number n.
impl Env<f64> for Point<'_> {
    fn slot(&self, n: u32) -> Result<f64, Stop> {
        let _ = n;
        todo!("task step")
    }
}

/// The conditions of a law at an instant.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flags {
    /// By leaf.
    pub leaves: Vec<bool>,
    /// `when` holds, and there is something of all it eats.
    pub on: bool,
    pub ifs: Vec<bool>,
    /// A leaf left the range of a formula; told only if the law is not on.
    pub gap: Option<GapNote>,
}

pub fn gate(g: &Gate, leaves: &[bool]) -> bool {
    match g {
        Gate::Fixed(b) => *b,
        Gate::Leaf(i) => leaves.get(*i).copied().unwrap_or(false),
        Gate::And(v) => v.iter().all(|g| gate(g, leaves)),
        Gate::Or(v) => v.iter().any(|g| gate(g, leaves)),
    }
}

pub fn flags(at: &Point<'_>, law: &Bound, stack: &mut Vec<f64>) -> Flags {
    let _ = (at, law, stack);
    todo!("task step")
}

/// Why a law does nothing at an instant at which its condition holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Rest {
    /// It reads the temperature of something empty. No gap.
    Empty,
    /// A gap: outside a range, no finite value, a reaction backwards, heat uphill.
    Gap(GapNote),
}

/// One amount for each flow, per second in a running row (`rates`).
///
/// * For a running row all are multiplied by one factor: the least of the ramp (the leaves with a ramp count margin / (1e-3 size) cut to 0..1, the
///   others 0 or 1, and `and` / `or` take the least / the most), of x / (x + 0.01 scale) for each store in `stock` that gives in a
///   flow that fades or carries energy, and of T - 0.001 for a giver of heat below 1.001 K.
/// * A turn without `reverse` below 0 (more than 1e-30): `would run its reaction backwards`.
/// * The second law, unless the book switches it off: the sum over the heat passes that are not `free` of amount / T of the taker minus amount /
///   T of the giver must not be below 0 (slack as in the prototype): `would make heat run uphill without enough work to pay for it`. Its
///   cases are tests of part 3; it stands here because a law that breaks it must never pass in silence.
pub fn rates(at: &Point<'_>, law: &Bound, stack: &mut Vec<f64>) -> Result<Vec<f64>, Rest> {
    let _ = (at, law, stack);
    todo!("task step")
}
