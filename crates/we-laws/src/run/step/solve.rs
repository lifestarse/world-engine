//! ROS2, a method of second order for stiff equations, with an error estimate (`solve_step` of kernel.py).
use super::super::store::StoreRow;
use super::super::world::GapNote;
use super::super::Ms;
use super::Ctx;

/// A step before it is posted.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    /// For each law in `acting` one amount for each of its flows, over the whole step.
    pub amounts: Vec<Vec<f64>>,
    /// The largest error as a share of what is allowed; the step holds up to 1. Of a node with heat it is the error of the temperature
    /// that counts, not that of its heat of formation.
    pub error: f64,
    /// As [`super::stretch::Course::first`], by slot of the island.
    pub first: Vec<f64>,
    pub gaps: Vec<GapNote>,
    pub calls: u64,
}

/// What the error of a store is measured by: tol x (scale + 3e-3 |x|), for a state tol x (scale + 1e-3 |x|)
/// (`denom`).
pub fn allowed(row: &StoreRow, x: f64, tol: f64) -> f64 {
    let _ = (row, x, tol);
    todo!("task step")
}

/// Works out a step of `length_ms` from `start` with the laws `acting` (places in the binding; running rows whose condition holds).
///
/// Slopes by difference quotients, one store after the other, only for the laws that read it; time is one of the unknowns (its slope
/// must not come from the seconds since the start of the world). The equations are solved sparsely in the order of
/// [`super::super::bind::Island::moving`]. A law that cannot be worked out at the start rests for the step, with its gap. None: a pivot is
/// too small, or a law that acts at the start cannot be worked out at the second stage and the step is longer than 1 ms.
pub fn solve(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[usize],
    start: &[f64],
    start_ms: Ms,
    length_ms: Ms,
) -> Option<Trial> {
    let _ = (ctx, island, acting, start, start_ms, length_ms);
    todo!("task step")
}
