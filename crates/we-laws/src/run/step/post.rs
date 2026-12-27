//! Amounts become whole grains, with one number on both sides (`post` of kernel.py).
use super::super::grains::Grains;
use super::super::store::SlotId;
use super::Ctx;
use crate::error::Result;

#[derive(Clone, Debug, PartialEq)]
pub struct Posted {
    /// As [`super::Ahead::values`].
    pub values: Vec<f64>,
    /// As [`super::Ahead::moved`]. Without zeros.
    pub moved: Vec<(SlotId, Grains)>,
    /// Stores that had less than was asked of them; sorted by name. For an event: then nothing of it is done.
    pub short: Vec<SlotId>,
    /// A store with something in it ran dry inside the step: a shorter one must be tried.
    pub ran_dry: bool,
}

/// Posts the amounts of the laws `acting`.
///
/// * **Never more than is there.** If takers want more than a store holds above its lower limit (or more would come than fits under
///   the upper one), each law that takes from it shrinks as a whole, all its flows by one factor; up to 8 rounds, because what
///   shrinks also gives less. If after them a store would still go below its limit by grains, the largest taker's law is cut to what is there: no kind
///   and no named store ever holds less than 0 grains. Heat may only be taken down to 0 K; in a step above 1 ms that is left to the caller, who
///   takes a shorter one.
/// * **Crumbs.** In a running row, if only takers are at a store and less than 1e-3 of its scale would be left, the row that takes gets it all, as
///   far as its other givers have enough.
/// * **Grains.** A pair: one rounded number, minus and plus. A turn whose numbers are all whole: one rounded turnover times each number. Any other
///   turn: each kind rounded, and the mass that is over or lacking (in grains of 2^-100 kg) goes to the largest part counted in kg. So the kg
///   of all kinds never change by a grain.
/// * Fixed stores take and give without end; their value stays.
/// * A state changes by its amount and keeps within its limits.
pub fn post(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[usize],
    amounts: &[Vec<f64>],
    start: &[f64],
    instant: bool,
    length_s: f64,
) -> Result<Posted> {
    let _ = (ctx, island, acting, amounts, start, instant, length_s);
    todo!("task step")
}
