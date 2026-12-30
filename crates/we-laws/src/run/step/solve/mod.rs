//! ROS2, a method of second order for stiff equations, with an error estimate (`solve_step` of kernel.py).
//!
//! | File | Job |
//! |---|---|
//! | this one | what a step is, and which way of working it out is taken |
//! | [`method`] | the method itself: rates, slopes, two stages, error |
//! | [`inside`] | the same two stages where a store is nearly empty: they never look below its end |
//! | [`clock`] | what a rate that reads a clock does between both ends of a step |
//! | [`past_aim`] | the last step to be tried: what is thrown past its aim. **Goes as a whole** with part 3 of the plan (pieces inside a ms); put nothing new here |
//! | [`amounts`] | what amounts of flows bring to the stores |
//! | [`factors`] | sparse equations |

mod amounts;
mod clock;
mod factors;
mod inside;
mod method;
mod past_aim;
#[cfg(test)]
mod tests;

use super::super::store::{Sort, StoreRow};
use super::super::world::GapNote;
use super::super::Ms;
use super::eval::Flags;
use super::Ctx;
use method::{has_ramp, work_out, Ramps};
use past_aim::{instead, stopped, turned_back};
use std::collections::BTreeSet;

/// A step before it is posted.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    /// For each law in `acting` one amount for each of its flows, over the whole step.
    pub amounts: Vec<Vec<f64>>,
    /// The largest error as a share of what is allowed; the step holds up to 1. Of a node with heat it is the error of the temperature
    /// that counts, not that of its heat of formation. A rate that reads a clock counts with all it does between the ends of the step.
    pub error: f64,
    /// As [`super::stretch::Course::first`], by slot of the island.
    pub first: Vec<f64>,
    /// Of a `rough` step: the places in the island of the stores that are stiff in it (`stiff`). Else empty.
    pub stiff: BTreeSet<usize>,
    /// Of a `rough` step: the places in the island of the stores that the flows reaching them damp fast by themselves (`damped`). Else empty.
    pub damped: BTreeSet<usize>,
    /// It is worked out as a `rough` step.
    pub rough: bool,
    /// It ends where what goes from a nearly empty store and what comes into it balance ([`inside`]), so the little that is left there stays.
    pub balanced: bool,
    pub gaps: Vec<GapNote>,
}

/// Which step is tried.
#[derive(Copy, Clone, Debug)]
pub struct Span<'a> {
    pub start: &'a [f64],
    pub start_ms: Ms,
    pub length_ms: Ms,
    /// No shorter step will be tried.
    pub last: bool,
    /// Works it out by the implicit method of first order, for a `last` step whose answer cannot be true. See [`solve`].
    pub rough: bool,
}

/// What the error of a store is measured by: tol x (scale + 3e-3 |x|), for a state tol x (scale + 1e-3 |x|)
/// (`denom`).
pub fn allowed(row: &StoreRow, x: f64, tol: f64) -> f64 {
    let share = if row.sort == Sort::State { 1e-3 } else { 3e-3 };
    tol * (row.scale + share * x.abs())
}

/// What the error of a temperature is measured by, K.
pub fn allowed_heat(t: f64, tol: f64) -> f64 {
    tol * (0.3 + 3e-3 * t.abs())
}

/// Works out a step with the laws `acting` (numbers in the binding, with their conditions at the start; running rows whose condition
/// holds).
///
/// Slopes by difference quotients, one store after the other, only for the laws that read it, each to the side to which the store goes
/// (`beside`). Time is one of the unknowns: its slope is the
/// change of a rate from the first to the last ms of the step while all stores stand still. The equations are solved sparsely in the order of
/// [`super::super::bind::Island::moving`], which hangs on names only. Every store that a flow reaches (`reach`) is an unknown: speeds and places too, and those who pay
/// for work or take its heat. A store that is only read is none and costs nothing. The conditions and the side of every `if` are those of the start in both stages, the slopes
/// and the drift.
///
/// A law that cannot be worked out at the start rests for the step, with its gap. If it could act at the end of the step, what it leaves undone
/// counts as an error, so that a long step does not sleep through the ms from which it can act. None: a pivot is too small, something
/// that moves grows faster than the step can follow (`Factors::solve`), a number is not finite, or a law that acts at the start cannot be worked out at the second stage and the step is not the `last` one to be tried.
/// `calls` counts the laws worked out.
///
/// The method sees a rate only at the first and at the last ms. What a rate that reads a clock does in between is bounded on lines
/// (`between`), and what the way between both ends misses counts as an error too. If it cannot be bounded, the rate is looked at in
/// many places, and a gap says so. This is left out in the `last` step to be tried: it is taken whatever its error is, and it is 1 ms long
/// or has a gap of its own.
///
/// The `last` step is taken even if its error is above 1. If something that moves grows fast in it (`FAST_PIVOT`), the gap `too fast` says
/// that its amount is rough: such an error does not die out, as that of something stiff does, but grows along.
///
/// The ramp of a strict condition is narrow, so a slow row that lifts itself over its own threshold looks there like something that grows
/// fast. It is not: its rate ends at the top of the ramp. So a `last` step that has no answer, or a rough one because of growth, is worked out
/// once more with no slope across the ramps (`Ramps::Held`). The rows then leave their ramps by themselves within a few steps.
/// Growth that is still there then is growth of a rate itself.
///
/// But the second stage reads a row where it may be whole already, and the slopes know only the part of it that acts at the start. If the
/// whole row is stiff, the second stage throws the store far past its aim, even to where the row sleeps, and there it would stay. The error
/// shows that. So with held ramps an error above 1 is never passed over. If there is no other answer, the step is then `rough`: with one stage
/// a row that damps cannot pass its aim. The two stages are taken only if that has no answer either. Each way the gap `too fast` is told.
///
/// The same comes from the other side: a stiff row that is whole at the start can be read below its threshold by the second stage. The
/// correction it would make there is then missing. And without any ramp two stages pass the aim of something stiff by up to a fifth of the way. If
/// a threshold lies there, the row sleeps from then on, or an event happens that was never due. So a `last` step that throws a store past its aim
/// in one of these ways is worked out with one stage too, and told (`instead`). A reaction that cannot run backwards rests past its aim as well.
///
/// All this goes by the slopes at the start. A rate that is flat there and cut off or turned round on the way has none, so neither method sees its aim.
/// So the step that was chosen as a `last` one is looked at twice more if its error is 1 or more. If a rate turns round on the way, the two stages
/// may cancel each other and stand still far from the aim: then one stage is taken, up to the aim, and it is told ([`turned_back`]). And what goes
/// past an aim beyond which the rate is cut off is made less ([`stopped`]). That is told too, but not if only the
/// end of a payer or another store cuts the rate off: that is an ordinary end, and the amount is right.
///
/// Where a store is nearly empty, such as the film of water on a block of ice, what it holds goes over many times within a step, and the slopes at the start
/// say nothing of where it ends. If the two stages throw such an island to and fro, look below the end of a store or have no answer, the same two stages are
/// solved for the rates at their own ends ([`inside`]), held to the same bounds. Only a `last` step for which that is not enough goes on with
/// one stage, in pieces if need be. What is left there is in balance, so it is no crumb and no row has passed its aim.
///
/// A `rough` step has one stage and no estimate of its error: 1 stands there. It is less exact, but no rate is read at a place that lies far
/// off, and heat that goes with stuff belongs to the amount of that stuff (`with_stuff`).
pub fn solve(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[(usize, &Flags)],
    span: Span<'_>,
    calls: &mut u64,
) -> Option<Trial> {
    let mut found = work_out(ctx, island, acting, span, Ramps::Followed, calls);
    let calm = |found: &Option<(Trial, bool)>| matches!(found, Some((_, false)));
    let law = |l: usize| ctx.binding.law(l);
    let ramps = acting.iter().any(|(l, _)| law(*l).is_some_and(has_ramp));
    if span.last && ramps && !calm(&found) {
        let mut held = |span: Span<'_>| work_out(ctx, island, acting, span, Ramps::Held, calls);
        let fine = held(span);
        if calm(&fine) {
            found = fine;
        } else if found.is_none() {
            let rough = Span {
                rough: true,
                ..span
            };
            found = held(rough).or(fine);
        }
    } else if span.last && !span.rough && calm(&found) {
        let other = found
            .as_ref()
            .filter(|(two, _)| !two.balanced)
            .and_then(|(two, _)| instead(ctx, island, acting, span, two, calls));
        found = other.or(found);
    }
    let (mut trial, mut too_fast) = found?;
    if span.last && trial.error >= 1.0 && !trial.balanced {
        if let Some(less) = turned_back(ctx, island, acting, span, &trial, calls) {
            trial = less;
            too_fast = true;
        }
        if let Some((less, told)) = stopped(ctx, island, acting, span, &trial, calls) {
            trial = less;
            too_fast |= told;
        }
    }
    if too_fast {
        trial.gaps.push(GapNote {
            at: super::name(ctx.binding.islands.get(island)?),
            sort: super::TOO_FAST.to_string(),
            text: "something changes too fast for the shortest step; its amount is rough"
                .to_string(),
        });
    }
    Some(trial)
}
