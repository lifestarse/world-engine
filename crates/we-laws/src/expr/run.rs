//! The interpreter: one loop over the bytecode, for plain numbers and for lines with an error band.
use super::code::{CmpOp, Code, Fn1};
use crate::formula::{FormulaId, Library, Limit};

/// Why a value cannot be given. Small, because it is made often; [`Library::explain`] turns it into words.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Stop {
    /// Input number `input` of a formula is outside its range.
    Range {
        formula: FormulaId,
        input: u16,
        value: f64,
    },
    /// The named operation has no finite result here (a division by zero, the logarithm of -1).
    Math(&'static str),
    /// Lines only: it changes, or may change, inside the stretch. The stretch must be halved.
    Unsure,
}

/// A number the interpreter can work with. No operation returns a value that is not finite: that is
/// [`Stop::Math`]. Transcendentals only through `we_core::math`.
pub trait Arith: Copy + std::fmt::Debug {
    fn of(x: f64) -> Self;
    fn add(self, o: Self) -> Result<Self, Stop>;
    fn sub(self, o: Self) -> Result<Self, Stop>;
    fn mul(self, o: Self) -> Result<Self, Stop>;
    fn div(self, o: Self) -> Result<Self, Stop>;
    fn pow(self, o: Self) -> Result<Self, Stop>;
    fn powi(self, n: i8) -> Result<Self, Stop>;
    fn neg(self) -> Self;
    fn fn1(self, f: Fn1) -> Result<Self, Stop>;
    fn min(self, o: Self) -> Self;
    fn max(self, o: Self) -> Self;
    fn atan2(self, x: Self) -> Result<Self, Stop>;
    /// 1 or 0; a line that cannot tell gives the band 0..1 and no error, so that `false and unsure` is still
    /// false (`prove` of kernel.py).
    fn cmp(self, op: CmpOp, o: Self) -> Result<Self, Stop>;
    /// Is this condition true? The band 0..1 of a line gives [`Stop::Unsure`].
    fn truth(self) -> Result<bool, Stop>;
    /// The value as an input with the range `l` (`guarded` and `guardedL` of kernel.py): a hair below its
    /// range (1e-9 of the limit and 1e-12 of min(1, width)) is the range, a hair above it is let through,
    /// else the value outside is the error. A line that is partly outside gives `Err(None)` (unsure).
    fn within(self, l: &Limit) -> Result<Self, Option<f64>>;
}

/// Plain numbers. `min` and `max` never see a NaN, because no operation makes one.
impl Arith for f64 {
    fn of(x: f64) -> f64 {
        x
    }
    fn add(self, o: f64) -> Result<f64, Stop> {
        todo!("task expr: {o}")
    }
    fn sub(self, o: f64) -> Result<f64, Stop> {
        todo!("task expr: {o}")
    }
    fn mul(self, o: f64) -> Result<f64, Stop> {
        todo!("task expr: {o}")
    }
    fn div(self, o: f64) -> Result<f64, Stop> {
        todo!("task expr: {o}")
    }
    fn pow(self, o: f64) -> Result<f64, Stop> {
        todo!("task expr: {o}")
    }
    fn powi(self, n: i8) -> Result<f64, Stop> {
        todo!("task expr: {n}")
    }
    fn neg(self) -> f64 {
        -self
    }
    fn fn1(self, f: Fn1) -> Result<f64, Stop> {
        todo!("task expr: {f:?}")
    }
    fn min(self, o: f64) -> f64 {
        if o < self {
            o
        } else {
            self
        }
    }
    fn max(self, o: f64) -> f64 {
        if o > self {
            o
        } else {
            self
        }
    }
    fn atan2(self, x: f64) -> Result<f64, Stop> {
        todo!("task expr: {x}")
    }
    fn cmp(self, op: CmpOp, o: f64) -> Result<f64, Stop> {
        todo!("task expr: {op:?} {o}")
    }
    fn truth(self) -> Result<bool, Stop> {
        Ok(self > 0.0)
    }
    fn within(self, l: &Limit) -> Result<f64, Option<f64>> {
        todo!("task expr: {l:?}")
    }
}

/// Where [`super::code::Op::Slot`] reads: the stores and states of a world, at an instant or over a stretch.
pub trait Env<V> {
    fn slot(&self, n: u32) -> Result<V, Stop>;
}

/// No world: an expression of constants and inputs only.
#[derive(Copy, Clone, Debug)]
pub struct NoEnv;

impl<V> Env<V> for NoEnv {
    fn slot(&self, _: u32) -> Result<V, Stop> {
        Err(Stop::Math("reading a store without a world"))
    }
}

/// Runs `code` with the inputs `args` ([`super::code::Op::Arg`]). `stack` is working room that the caller
/// keeps, so that no call allocates; it is left as long as it was, also after an error.
///
/// A call ([`super::code::Op::Call`]) checks each input against the range of the formula
/// ([`Arith::within`]) and then runs its code. Formulas never call each other in a circle
/// ([`Library::build`]), so the depth is bounded.
pub fn run<V: Arith, E: Env<V>>(
    lib: &Library,
    code: &Code,
    env: &E,
    args: &[V],
    stack: &mut Vec<V>,
) -> Result<V, Stop> {
    let _ = env;
    todo!("task expr: {} {code:?} {args:?} {}", lib.len(), stack.len())
}

/// Runs the formula `id` itself on `args`, in the order of its inputs, ranges checked.
pub fn run_formula<V: Arith>(
    lib: &Library,
    id: FormulaId,
    args: &[V],
    stack: &mut Vec<V>,
) -> Result<V, Stop> {
    todo!("task expr: {} {id:?} {args:?} {}", lib.len(), stack.len())
}
