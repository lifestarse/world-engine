//! The first ms inside a step at which a condition is not what it was (`prove`, `first`, `locate` of kernel.py).
use super::super::Ms;
use super::eval::Flags;
use super::stretch::Course;

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Where the step must end: ms after its start; its full length if nothing changes.
    pub end_ms: Ms,
    /// Events whose condition ended up to there (places in the binding).
    pub armed: Vec<usize>,
}

/// Looks through all laws of the island. `before` holds the conditions at the start, by place in [`super::super::bind::Island::laws`].
///
/// * It is **proved** on lines that nothing changes over a stretch ([`Course::stretch`]); if it cannot be, the stretch is halved, the earlier half
///   first, down to 1 ms. After 160 halvings for an event and 120 for a running row the rest is looked at in 16 places instead.
/// * An event whose condition holds at the start must first cease to hold (then it is armed), and is looked for from there on. An event
///   ends the step at the ms at which it becomes true. Dated rows are not looked for: the step ends at their dates anyway.
/// * A running row ends the step only if to ignore the change would matter: the amount that would be wrong, over all its changes in the step, is more
///   than what the error of a store may be ([`super::solve::allowed`]; for heat 0.3 K x tol x capacity).
/// * A law that reads nothing which moves is skipped.
pub fn locate(course: &Course<'_>, before: &[Flags]) -> Found {
    let _ = (course, before);
    todo!("task step")
}
