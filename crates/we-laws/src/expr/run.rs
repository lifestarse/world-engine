//! The interpreter: one loop over the bytecode, for plain numbers and for lines with an error band.
use super::code::{CmpOp, Code, Fn1, Op};
use super::known::Asked;
use crate::formula::{FormulaId, Library, Limit};
use we_core::math;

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
    /// The question to a formula whose answer may be known already ([`super::known`]). None: it is worked out each time, as for all lines.
    fn asked(_: &Library, _: FormulaId, _: &[Self]) -> Option<Asked> {
        None
    }
    fn known(_: &Asked, _: &[Self]) -> Option<Self> {
        None
    }
    fn keep(self, _: Asked, _: &[Self]) {}
}

/// The value if it is finite, else the name of the operation that has none.
fn finite(x: f64, what: &'static str) -> Result<f64, Stop> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(Stop::Math(what))
    }
}

/// Plain numbers. `min` and `max` never see a NaN, because no operation makes one.
impl Arith for f64 {
    fn of(x: f64) -> f64 {
        x
    }
    fn add(self, o: f64) -> Result<f64, Stop> {
        finite(self + o, "an addition")
    }
    fn sub(self, o: f64) -> Result<f64, Stop> {
        finite(self - o, "a subtraction")
    }
    fn mul(self, o: f64) -> Result<f64, Stop> {
        finite(self * o, "a multiplication")
    }
    fn div(self, o: f64) -> Result<f64, Stop> {
        if o == 0.0 {
            return Err(Stop::Math("a division by zero"));
        }
        finite(self / o, "a division")
    }
    fn pow(self, o: f64) -> Result<f64, Stop> {
        finite(math::powf(self, o), "a power")
    }
    fn powi(self, n: i8) -> Result<f64, Stop> {
        finite(math::powi(self, i32::from(n)), "a power")
    }
    fn neg(self) -> f64 {
        -self
    }
    fn fn1(self, f: Fn1) -> Result<f64, Stop> {
        let y = match f {
            Fn1::Exp => math::exp(self),
            Fn1::Ln => math::ln(self),
            Fn1::Log10 => math::log10(self),
            Fn1::Sqrt => math::sqrt(self),
            Fn1::Cbrt => math::cbrt(self),
            Fn1::Sin => math::sin(self),
            Fn1::Cos => math::cos(self),
            Fn1::Tan => math::tan(self),
            Fn1::Asin => math::asin(self),
            Fn1::Acos => math::acos(self),
            Fn1::Atan => math::atan(self),
            Fn1::Sinh => math::sinh(self),
            Fn1::Cosh => math::cosh(self),
            Fn1::Tanh => math::tanh(self),
            Fn1::Erf => math::erf(self),
            Fn1::Gamma => math::gamma(self),
            Fn1::Abs => self.abs(),
            Fn1::Floor => math::floor(self),
        };
        finite(y, f.name())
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
        finite(math::atan2(self, x), "atan2")
    }
    fn cmp(self, op: CmpOp, o: f64) -> Result<f64, Stop> {
        let yes = match op {
            CmpOp::Lt => self < o,
            CmpOp::Le => self <= o,
            CmpOp::Gt => self > o,
            CmpOp::Ge => self >= o,
        };
        Ok(if yes { 1.0 } else { 0.0 })
    }
    fn truth(self) -> Result<bool, Stop> {
        Ok(self > 0.0)
    }
    fn within(self, l: &Limit) -> Result<f64, Option<f64>> {
        let below = l.lo - 1e-9 * l.lo.abs() - 1e-12 * math::clamp(l.hi - l.lo, 0.0, 1.0);
        let above = l.hi + 1e-9 * l.hi.abs();
        if !self.is_finite() || self < below || self > above {
            return Err(Some(self));
        }
        Ok(if self < l.lo { l.lo } else { self })
    }
    fn asked(lib: &Library, id: FormulaId, inputs: &[f64]) -> Option<Asked> {
        Asked::of(lib, id, inputs)
    }
    fn known(asked: &Asked, inputs: &[f64]) -> Option<f64> {
        asked.known(inputs)
    }
    fn keep(self, asked: Asked, inputs: &[f64]) {
        asked.keep(inputs, self);
    }
}

/// Where [`super::code::Op::Slot`] reads: the stores and states of a world, at an instant or over a stretch.
pub trait Env<V> {
    fn slot(&self, n: u32) -> Result<V, Stop>;
    /// Which way an `if` of the code itself goes. Those inside a formula that it calls are not asked for here.
    fn side(&self, condition: V) -> Result<bool, Stop>
    where
        V: Arith,
    {
        condition.truth()
    }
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
/// ([`Library::build`]) and stand at most [`crate::formula::library::MAX_NESTED`] deep, so the stack is safe.
pub fn run<V: Arith, E: Env<V>>(
    lib: &Library,
    code: &Code,
    env: &E,
    args: &[V],
    stack: &mut Vec<V>,
) -> Result<V, Stop> {
    let old = stack.len();
    stack.extend_from_slice(args);
    let value = steps(lib, code, env, old, stack);
    stack.truncate(old);
    value
}

/// Runs the formula `id` itself on `args`, in the order of its inputs, ranges checked.
pub fn run_formula<V: Arith>(
    lib: &Library,
    id: FormulaId,
    args: &[V],
    stack: &mut Vec<V>,
) -> Result<V, Stop> {
    let old = stack.len();
    stack.extend_from_slice(args);
    let value = call(lib, id, old, stack).and_then(|(value, first)| {
        if first == old {
            Ok(value)
        } else {
            Err(Stop::Math("a call with too many inputs"))
        }
    });
    stack.truncate(old);
    value
}

/// Takes the top of the stack; what lies below `floor` belongs to somebody else.
fn pop<V: Arith>(stack: &mut Vec<V>, floor: usize) -> Result<V, Stop> {
    if stack.len() > floor {
        if let Some(v) = stack.pop() {
            return Ok(v);
        }
    }
    Err(Stop::Math("an operation without its inputs"))
}

/// Runs the formula `id` on the inputs that lie on top of the stack, not below `floor`. Gives the value and
/// the place of the first input; the caller cuts the stack there.
fn call<V: Arith>(
    lib: &Library,
    id: FormulaId,
    floor: usize,
    stack: &mut Vec<V>,
) -> Result<(V, usize), Stop> {
    let Some(formula) = lib.at(id) else {
        return Err(Stop::Math("a formula that is not there"));
    };
    let first = match stack.len().checked_sub(formula.limits.len()) {
        Some(first) if first >= floor => first,
        _ => return Err(Stop::Math("a call without its inputs")),
    };
    for ((n, limit), v) in (0u16..)
        .zip(&formula.limits)
        .zip(stack.iter_mut().skip(first))
    {
        *v = v.within(limit).map_err(|outside| match outside {
            Some(value) => Stop::Range {
                formula: id,
                input: n,
                value,
            },
            None => Stop::Unsure,
        })?;
    }
    // A formula knows its inputs and nothing of the world.
    let inputs = first..stack.len();
    let asked = stack.get(inputs.clone()).and_then(|v| {
        let asked = V::asked(lib, id, v)?;
        Some((asked, V::known(&asked, v)))
    });
    if let Some((_, Some(value))) = asked {
        return Ok((value, first));
    }
    let value = steps(lib, &formula.code, &NoEnv, first, stack)?;
    // What ran never takes its inputs off the stack.
    if let (Some((asked, _)), Some(v)) = (asked, stack.get(inputs)) {
        value.keep(asked, v);
    }
    Ok((value, first))
}

/// Runs `code`; its inputs are what lies on the stack from `first` on. Leaves the stack as it falls.
fn steps<V: Arith, E: Env<V>>(
    lib: &Library,
    code: &Code,
    env: &E,
    first: usize,
    stack: &mut Vec<V>,
) -> Result<V, Stop> {
    let (ops, notes) = code.running();
    // The notes lie between the inputs and what is being worked out. A bit for each one that is taken.
    let (noted, mut taken) = (stack.len(), 0u64);
    stack.resize(noted + notes, V::of(0.0));
    let floor = stack.len();
    let mut at = 0;
    while let Some(op) = ops.get(at) {
        at += 1;
        let v = match *op {
            Op::Const(x) => V::of(x),
            Op::Arg(n) => {
                let place = first + usize::from(n);
                match stack.get(place) {
                    Some(v) if place < noted => *v,
                    _ => return Err(Stop::Math("an input that is not there")),
                }
            }
            Op::Slot(n) => env.slot(n)?,
            Op::Neg => pop(stack, floor)?.neg(),
            Op::PowI(n) => pop(stack, floor)?.powi(n)?,
            Op::Fn1(f) => pop(stack, floor)?.fn1(f)?,
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Pow | Op::Min | Op::Max | Op::Atan2 => {
                let b = pop(stack, floor)?;
                let a = pop(stack, floor)?;
                match *op {
                    Op::Add => a.add(b)?,
                    Op::Sub => a.sub(b)?,
                    Op::Mul => a.mul(b)?,
                    Op::Div => a.div(b)?,
                    Op::Pow => a.pow(b)?,
                    Op::Min => Arith::min(a, b),
                    Op::Max => Arith::max(a, b),
                    _ => a.atan2(b)?,
                }
            }
            Op::Cmp(how) => {
                let b = pop(stack, floor)?;
                let a = pop(stack, floor)?;
                Arith::cmp(a, how, b)?
            }
            Op::SkipIfNot(n) => {
                if !env.side(pop(stack, floor)?)? {
                    at += usize::from(n);
                }
                continue;
            }
            Op::SkipIfBelow(n) => {
                let x = pop(stack, floor)?;
                if !Arith::cmp(x, CmpOp::Ge, V::of(0.0))?.truth()? {
                    at += usize::from(n);
                }
                continue;
            }
            Op::Skip(n) => {
                at += usize::from(n);
                continue;
            }
            Op::Known(n, over) => {
                if (taken >> n) & 1 == 0 {
                    continue;
                }
                at += usize::from(over);
                match stack.get(noted + usize::from(n)) {
                    Some(v) => *v,
                    None => return Err(Stop::Math("a note that is not there")),
                }
            }
            Op::Note(n) => {
                let value = pop(stack, floor)?;
                if let Some(note) = stack.get_mut(noted + usize::from(n)) {
                    *note = value;
                    taken |= 1 << n;
                }
                value
            }
            Op::Call(id) => {
                let (value, first) = call(lib, id, floor, stack)?;
                stack.truncate(first);
                value
            }
        };
        stack.push(v);
    }
    let value = pop(stack, floor)?;
    if stack.len() == floor {
        Ok(value)
    } else {
        Err(Stop::Math("an expression that leaves more than one value"))
    }
}
