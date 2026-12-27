//! One step of one island (`advance` of kernel.py and all it calls).
//!
//! | File | Job | Prototype |
//! |---|---|---|
//! | [`eval`] | conditions and rates at an instant | `flags`, `rates` |
//! | [`stretch`] | all stores over a part of a step, as lines | `Bend`, `bent`, `at` |
//! | [`solve`] | ROS2 with an error estimate | `solve_step`, `denom` |
//! | [`post`] | amounts become grains; nobody gives more than he has | `post` |
//! | [`locate`] | the first ms at which a condition changes | `prove`, `first`, `locate` |
//! | this one | the length of the step, dates, events, budget | `advance`, `fire` |

pub mod eval;
pub mod locate;
pub mod post;
pub mod solve;
pub mod stretch;

use super::bind::Binding;
use super::grains::Grains;
use super::place::Pace;
use super::store::{SlotId, Stores};
use super::world::GapNote;
use super::Ms;
use crate::book::Book;
use crate::error::Result;

/// Steps in one day before the floor of 1 s comes.
pub const BUDGET: u32 = 200_000;
/// The longest step, ms.
pub const LONGEST_MS: Ms = 1 << 44;
pub const DAY_MS: Ms = 86_400_000;

/// What a step reads and never changes.
#[derive(Copy, Clone, Debug)]
pub struct Ctx<'a> {
    pub book: &'a Book,
    pub binding: &'a Binding,
    pub stores: &'a Stores,
    /// 0.1 is normal; smaller is more exact.
    pub tol: f64,
}

/// What a law remembers of its own past. By place in [`Binding::laws`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    /// An event that has happened and whose condition has held ever since (`off`): it waits until that ends.
    pub spent: bool,
    /// The ms at which it happened last.
    pub fired_ms: Option<Ms>,
}

/// An event that happens at the end of a step of length 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Fired {
    /// Place in [`Binding::laws`].
    pub law: usize,
    /// False: it was due, but not all of it could be done, so nothing was; a gap says why.
    pub done: bool,
}

/// A finished step that has not been taken yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Ahead {
    pub island: usize,
    /// Where the island stands afterwards.
    pub pace: Pace,
    /// The value of every store of the island afterwards, in the order of [`super::bind::Island::slots`]. For a store with grains it is
    /// the amount of the grains after `moved`.
    pub values: Vec<f64>,
    /// Grains to add, sorted by store; fixed stores are among them.
    pub moved: Vec<(SlotId, Grains)>,
    pub fired: Option<Fired>,
    /// Events whose condition ended in this step, so that they can happen again (`arm`).
    pub armed: Vec<usize>,
    pub gaps: Vec<GapNote>,
    /// For the report only: steps tried and laws worked out.
    pub steps: u64,
    pub calls: u64,
}

/// Works out the next step of an island, or the event that is due now. A pure function of its inputs; the world does not
/// change. `memory` is by place in [`Binding::laws`].
///
/// 1. If an event is due it happens alone, in a step of length 0: in the order of keys the first whose condition holds and that is
///    not `spent`; a dated one if now is one of its dates. No event happens twice in one ms: if one that has already happened now is due
///    again, the step is 1 ms long.
/// 2. The first try is `pace.step_ms`, not over `longest_ms` of the island, [`LONGEST_MS`], the next date and `limit` (an instant that must
///    not be passed: an input, or the end of a look).
/// 3. The step is cut and tried again if the solver finds no answer, if its error is above 1, if a store ran dry inside, if a node that still holds
///    something would not be above 0 K, or if a condition changes inside ([`locate`]). Never below 1 ms; what cannot be
///    stepped even so stays for that ms, with the gap `cannot be stepped`.
/// 4. `pace.step_ms` afterwards: the longest length whose error was good, times at most 8 (`good*more`), and not over `step_ms` before if that error
///    left no room to grow. A step cut by `limit`, a date or a condition does not make the next one short.
/// 5. More than [`BUDGET`] steps in one day: no step below 1 s, and the gap `needs more than 200000 steps in a day; held at 1 s`. That floor yields to
///    `limit` and to dates.
///
/// Errors: only what the ledger cannot hold.
pub fn advance(
    ctx: &Ctx<'_>,
    island: usize,
    pace: Pace,
    memory: &[Memory],
    limit: Option<Ms>,
) -> Result<Ahead> {
    let _ = (ctx, island, pace, memory, limit);
    todo!("task step")
}
