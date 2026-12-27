//! A tree into bytecode. All units are checked here, once, also inside calls of formulas.
use super::ast::Node;
use super::code::{Code, Op};
use crate::error::Result;
use crate::formula::{FormulaId, Signature};
use crate::unit::{Dim, Units};

/// What an expression gives: a truth, or a number with a unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ty {
    Truth,
    Num(Dim),
}

/// What a name or a special call stands for: operations that leave one value.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub ops: Vec<Op>,
    pub ty: Ty,
}

/// What the names of an expression mean at the place where it stands.
pub trait Scope {
    /// `name` with all its dots. An unknown one is an error whose text says what to do.
    fn name(&mut self, name: &str) -> Result<Named>;
    /// A call that is neither a function of the language nor a formula (`sum`, `same`); None: not known.
    /// The default knows none.
    fn call(&mut self, name: &str, plain: &[Node]) -> Result<Option<Named>> {
        let _ = (name, plain);
        Ok(None)
    }
    /// A formula that may be called.
    fn formula(&self, id: &str) -> Option<(FormulaId, &Signature)>;
    fn units(&self) -> &Units;
    /// False in a running row: `floor` jumps there, and is refused.
    fn may_jump(&self) -> bool {
        true
    }
}

/// Checks the units of `node` and makes its code (`Comp.go` of lang.py, `World.tr` of kernel.py).
///
/// The number of operations is limited by [`Code::new`].
///
/// * A part made of plain numbers only is worked out here (`const` of lang.py) and is one [`Op::Const`]; a
///   result that is not finite is refused. The exponent of a quantity with a unit must be such a constant;
///   it becomes a fraction by `Rat::near`. A whole constant exponent from -16 to 16 becomes [`Op::PowI`].
/// * Truths: comparisons give them; only `and`, `or` and the first input of `if` take them. `and` is
///   [`Op::Min`], `or` is [`Op::Max`]. A truth used as a number, or a number used as a truth, is refused.
/// * `if`: only the chosen branch runs (`SkipIfNot`, `Skip`); both must have one unit.
/// * A formula is called with exactly its inputs, by name; code puts them on the stack in the order of the
///   signature.
/// * Order of a call's meaning: `min max atan2` and [`super::code::Fn1`], then [`Scope::formula`], then
///   [`Scope::call`].
///
/// Texts (all from the prototype): `adds kg to s`, `compares kg with s`, `exponent has a unit m`,
/// `a quantity with a unit (m) has a variable exponent: divide by a reference first`,
/// `branches of if have units m and s`, `min of different units`, `atan2 of different units`,
/// `exp of a quantity with unit m`, `<id> needs <inputs>`, `<id>: <input> is m, needs s`,
/// `unknown function or formula <name>`, `floor() jumps; count with a state and an event row`.
/// `draw(...)` is `LawsError::not_yet("draw()")`.
pub fn compile(node: &Node, scope: &mut dyn Scope) -> Result<(Code, Ty)> {
    todo!("task expr: {node:?} {}", scope.may_jump())
}

/// As [`compile`], and the result must be a number in `want`; else `<text> has unit kg, needs J`.
pub fn compile_in(text: &str, node: &Node, want: &Dim, scope: &mut dyn Scope) -> Result<Code> {
    todo!("task expr: {text} {node:?} {want:?} {}", scope.may_jump())
}

/// As [`compile`], and the result must be a truth; else `<text> is no condition`.
pub fn compile_truth(text: &str, node: &Node, scope: &mut dyn Scope) -> Result<Code> {
    todo!("task expr: {text} {node:?} {}", scope.may_jump())
}
