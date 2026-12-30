//! Bytecode: a stack machine whose jumps are relative, so that code can be put inside other code.
use super::shared::shared;
use crate::error::{LawsError, Result};
use crate::formula::{FormulaId, Library};

/// Most operations of one formula or expression (design.md, section 6).
pub const MAX_OPS: usize = 1000;
/// \[NEW\] Most operations of one expression when the formulas it calls, and those they call, are counted in.
pub const MAX_COST: usize = 20_000;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
}

/// The functions of one number.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Fn1 {
    Exp,
    Ln,
    Log10,
    Sqrt,
    Cbrt,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sinh,
    Cosh,
    Tanh,
    Erf,
    Gamma,
    Abs,
    Floor,
}

impl Fn1 {
    pub const ALL: [(&'static str, Fn1); 18] = [
        ("exp", Fn1::Exp),
        ("ln", Fn1::Ln),
        ("log10", Fn1::Log10),
        ("sqrt", Fn1::Sqrt),
        ("cbrt", Fn1::Cbrt),
        ("sin", Fn1::Sin),
        ("cos", Fn1::Cos),
        ("tan", Fn1::Tan),
        ("asin", Fn1::Asin),
        ("acos", Fn1::Acos),
        ("atan", Fn1::Atan),
        ("sinh", Fn1::Sinh),
        ("cosh", Fn1::Cosh),
        ("tanh", Fn1::Tanh),
        ("erf", Fn1::Erf),
        ("gamma", Fn1::Gamma),
        ("abs", Fn1::Abs),
        ("floor", Fn1::Floor),
    ];

    pub fn named(name: &str) -> Option<Fn1> {
        Fn1::ALL.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
    }
    pub fn name(self) -> &'static str {
        Fn1::ALL
            .iter()
            .find(|(_, f)| *f == self)
            .map_or("?", |(n, _)| n)
    }
}

/// One operation. A condition is a number: 1 is true, 0 is false.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Op {
    Const(f64),
    /// Input number n of the formula that runs.
    Arg(u16),
    /// Store or state number n of the world, read from the [`super::run::Env`].
    Slot(u32),
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    /// A constant whole power, up to 16 either way: by multiplications, `math::powi`.
    PowI(i8),
    Neg,
    Fn1(Fn1),
    Min,
    Max,
    Atan2,
    Cmp(CmpOp),
    /// Takes a condition; jumps over the next n operations if it is false.
    SkipIfNot(u16),
    /// Takes a number; jumps over the next n operations if it is below 0. No text has it: the kernel puts it where stuff may flow either way,
    /// and unlike an `if` ([`super::run::Env::side`]) it always goes by the number as it is.
    SkipIfBelow(u16),
    /// Jumps over the next n operations.
    Skip(u16),
    /// Takes the inputs of the formula, in its own order, and leaves its value.
    Call(FormulaId),
    /// If note number .0 is taken in this run, leaves its value and jumps over the next .1 operations. Only [`super::shared`] makes these two.
    Known(u16, u16),
    /// Takes note number .0 of the value on top, and leaves it there.
    Note(u16),
}

/// Checked bytecode: no jump leaves it, the stack never runs empty, and one value is left at the end.
#[derive(Clone, Debug, PartialEq)]
pub struct Code {
    ops: Box<[Op]>,
    /// What runs instead of `ops`, and how many notes it takes ([`Code::quicken`]).
    quick: Option<(Box<[Op]>, usize)>,
}

impl Code {
    /// Refuses more than [`MAX_OPS`] operations.
    pub fn new(ops: Vec<Op>) -> Result<Code> {
        if ops.len() > MAX_OPS {
            return Err(LawsError::why(format!(
                "is too long: {} operations, at most {MAX_OPS}",
                ops.len()
            )));
        }
        Ok(Code {
            ops: ops.into_boxed_slice(),
            quick: None,
        })
    }
    /// From now on works out once what stands in it more than once. Its values stay the same to the bit.
    pub fn quicken(&mut self, lib: &Library) {
        self.quick = shared(lib, &self.ops).map(|(ops, notes)| (ops.into_boxed_slice(), notes));
    }
    /// What the interpreter runs, and how many notes it takes.
    pub(super) fn running(&self) -> (&[Op], usize) {
        match &self.quick {
            Some((ops, notes)) => (ops, *notes),
            None => (&self.ops, 0),
        }
    }
    pub fn ops(&self) -> &[Op] {
        &self.ops
    }
}
