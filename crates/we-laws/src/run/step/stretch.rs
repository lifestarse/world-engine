//! The stores of an island over a part of a step (`Bend`, `bent`, `at` of kernel.py).
use super::super::gauge::Reader;
use super::super::store::SlotId;
use super::super::Ms;
use super::Ctx;
use crate::expr::line::Val;
use crate::expr::run::{Env, Stop};

/// How the stores run from the start of a step to its end: straight, or as the curve that starts with its own rate
/// `first` and ends at `end`, where that rate is no wild guess (`bent`).
#[derive(Copy, Clone, Debug)]
pub struct Course<'a> {
    pub ctx: &'a Ctx<'a>,
    pub island: usize,
    pub start_ms: Ms,
    pub length_ms: Ms,
    pub start: &'a [f64],
    pub end: &'a [f64],
    /// The change over the whole step at the rate of its start (`k1` x dt); 0 for what does not move.
    pub first: &'a [f64],
}

impl Course<'_> {
    /// The values `ms` after the start. At 0 exactly `start`, at the end exactly `end`.
    pub fn at(&self, ms: Ms) -> Vec<f64> {
        let _ = ms;
        todo!("task step")
    }
    /// The part from `from` to `to` ms after the start.
    pub fn stretch(&self, from: Ms, to: Ms) -> Stretch<'_> {
        Stretch {
            course: self,
            from,
            to,
        }
    }
}

/// Every store as a line with a band that holds all its values in the stretch, the rounding of [`Course::at`]
/// included. What stands still is `Val::Still` with the same bits.
#[derive(Copy, Clone, Debug)]
pub struct Stretch<'a> {
    pub course: &'a Course<'a>,
    pub from: Ms,
    pub to: Ms,
}

impl Reader<Val> for Stretch<'_> {
    fn level(&self, s: SlotId) -> Result<Val, Stop> {
        let _ = s;
        todo!("task step")
    }
    fn since(&self, born_ms: Ms) -> Result<Val, Stop> {
        let _ = born_ms;
        todo!("task step")
    }
    fn phase(&self, length_ms: Ms) -> Result<Val, Stop> {
        let _ = length_ms;
        todo!("task step")
    }
}

impl Env<Val> for Stretch<'_> {
    fn slot(&self, n: u32) -> Result<Val, Stop> {
        let _ = n;
        todo!("task step")
    }
}
