//! What a law sends, worked out at an instant, and whether a step is too long for it (`louder`, lines 1354-1363 of kernel.py).
use super::super::bind::{Bound, Send};
use super::super::world::GapNote;
use super::eval::{Flags, Point};
use super::stretch::Course;

/// The values of one send, in the order of [`Send::with`], if the law acts at this instant. An error: one has no value here.
///
/// An `if` in them goes as it stands at the instant: [`Flags::sides`] holds only those of the rates.
pub(in crate::run) fn sent(
    at: &Point<'_>,
    law: &Bound,
    send: &Send,
    flags: &Flags,
    stack: &mut Vec<f64>,
) -> Result<Vec<f64>, GapNote> {
    let _ = (at, law, send, flags, stack);
    todo!("task: core of signals")
}

/// Does a value that a running row of the island sends change too much in this step to be told once at its end? Too much is more than 2.5 x step x max(|a|, |b|,
/// 0.1 x peak), with a and b the value at the start and at the end, `step` that of the carrier and the peak that of [`super::Ctx::signals`]. A
/// row that does not act at the start of the step is not asked, nor is a value that cannot be worked out at both ends. `before` holds
/// the conditions at the start, by place in the laws of the island.
///
/// It is asked in every step, also in one in which no store moves: what is sent may hang on a clock alone.
pub(super) fn too_much(course: &Course<'_>, before: &[Flags]) -> bool {
    let _ = (course, before);
    todo!("task: core of signals")
}
