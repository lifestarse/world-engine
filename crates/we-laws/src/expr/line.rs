//! Numbers that move inside a stretch of a step: with them a condition is proved, not sampled (class `Ln` of
//! kernel.py, from `class Ln` to `LENV`).
use super::code::{CmpOp, Fn1};
use super::run::{Arith, Stop};
use crate::formula::Limit;

/// All values `c + s*x + d` with x in -1..1 and |d| <= e: middle, slope over half the stretch, error band.
///
/// **The one law of this file: the true value never lies outside the band.** The prototype leaves out the
/// rounding of f64; here every operation widens `e` by its rounding (a few units in the last place of the
/// largest number that took part).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Line {
    pub c: f64,
    pub s: f64,
    pub e: f64,
}

impl Line {
    pub fn new(c: f64, s: f64, e: f64) -> Line {
        Line { c, s, e }
    }
    /// Half the width: |s| + e.
    pub fn r(self) -> f64 {
        self.s.abs() + self.e
    }
    pub fn lo(self) -> f64 {
        self.c - self.r()
    }
    pub fn hi(self) -> f64 {
        self.c + self.r()
    }
}

/// What the second interpreter works on: a number that stands still, or a line. Two that stand still are worked
/// out exactly as [`f64`] does it, to the same bit.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Val {
    Still(f64),
    Line(Line),
}

/// Ports the operators of `Ln`, `uni`, `lexp`, `lln`, `lroot`, `lwave`, `lstep`, `lpick`, `latan2` and the table
/// `LF`. `tan` and `gamma` of a line are [`Stop::Unsure`] (`lno`). A line whose numbers are not finite, or that
/// touches a place where the operation has no value, is Unsure; one that lies wholly there is [`Stop::Math`].
/// An even power of a line that crosses 0 never goes below 0. A comparison that is not certain is the line
/// (0.5, 0, 0.5), and [`Arith::truth`] of it is Unsure.
impl Arith for Val {
    fn of(x: f64) -> Val {
        Val::Still(x)
    }
    fn add(self, o: Val) -> Result<Val, Stop> {
        todo!("task line: {o:?}")
    }
    fn sub(self, o: Val) -> Result<Val, Stop> {
        todo!("task line: {o:?}")
    }
    fn mul(self, o: Val) -> Result<Val, Stop> {
        todo!("task line: {o:?}")
    }
    fn div(self, o: Val) -> Result<Val, Stop> {
        todo!("task line: {o:?}")
    }
    fn pow(self, o: Val) -> Result<Val, Stop> {
        todo!("task line: {o:?}")
    }
    fn powi(self, n: i8) -> Result<Val, Stop> {
        todo!("task line: {n}")
    }
    fn neg(self) -> Val {
        todo!("task line")
    }
    fn fn1(self, f: Fn1) -> Result<Val, Stop> {
        todo!("task line: {f:?}")
    }
    fn min(self, o: Val) -> Val {
        todo!("task line: {o:?}")
    }
    fn max(self, o: Val) -> Val {
        todo!("task line: {o:?}")
    }
    fn atan2(self, x: Val) -> Result<Val, Stop> {
        todo!("task line: {x:?}")
    }
    fn cmp(self, op: CmpOp, o: Val) -> Result<Val, Stop> {
        todo!("task line: {op:?} {o:?}")
    }
    fn truth(self) -> Result<bool, Stop> {
        todo!("task line")
    }
    fn within(self, l: &Limit) -> Result<Val, Option<f64>> {
        todo!("task line: {l:?}")
    }
}
