//! A tree into bytecode. All units are checked here, once, also inside calls of formulas.
use super::ast::{BinOp, Node};
use super::code::{Code, Fn1, Op, MAX_OPS};
use super::run::{Arith, Stop};
use crate::error::{LawsError, Result};
use crate::formula::{FormulaId, Signature};
use crate::rat::Rat;
use crate::unit::{Dim, Units};
use we_core::math;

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
    /// Does this formula, or one that it calls, use `floor`? Asked only where [`Scope::may_jump`] is false, so a scope that says so must
    /// answer this too.
    fn jumps(&self, id: FormulaId) -> bool {
        let _ = id;
        false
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
/// `unknown function or formula <name>`, `floor() jumps; count with a state and an event row`; for a formula that uses it,
/// `<id> uses floor(), which jumps; count with a state and an event row`.
/// `draw(...)` is `LawsError::not_yet("draw()")`.
pub fn compile(node: &Node, scope: &mut dyn Scope) -> Result<(Code, Ty)> {
    let mut c = Compiler {
        scope,
        ops: Vec::new(),
    };
    let ty = c.part(node)?.ty;
    Ok((Code::new(c.ops)?, ty))
}

/// As [`compile`], and the result must be a number in `want`; else `<text> has unit kg, needs J`.
pub fn compile_in(text: &str, node: &Node, want: &Dim, scope: &mut dyn Scope) -> Result<Code> {
    let (code, ty) = compile(node, scope)?;
    match ty {
        Ty::Num(have) if have == *want => Ok(code),
        Ty::Num(have) => {
            let units = scope.units();
            Err(LawsError::why(format!(
                "{text} has unit {}, needs {}",
                units.show(&have),
                units.show(want)
            )))
        }
        Ty::Truth => Err(LawsError::why(format!(
            "{text} is a condition, needs a number in {}",
            scope.units().show(want)
        ))),
    }
}

/// As [`compile`], and the result must be a truth; else `<text> is no condition`.
pub fn compile_truth(text: &str, node: &Node, scope: &mut dyn Scope) -> Result<Code> {
    match compile(node, scope)? {
        (code, Ty::Truth) => Ok(code),
        (_, Ty::Num(_)) => Err(LawsError::why(format!("{text} is no condition"))),
    }
}

/// What a part of the tree gives. `fixed` is its value if it is made of plain numbers only; its code is then
/// one [`Op::Const`].
struct Part {
    ty: Ty,
    fixed: Option<f64>,
}

impl Part {
    fn of(ty: Ty) -> Part {
        Part { ty, fixed: None }
    }
    fn number(dim: Dim) -> Part {
        Part::of(Ty::Num(dim))
    }
    /// Its unit; a truth has none and is refused.
    fn dim(self) -> Result<Dim> {
        match self.ty {
            Ty::Num(dim) => Ok(dim),
            Ty::Truth => Err(LawsError::why("a condition is used as a number")),
        }
    }
}

struct Compiler<'a> {
    scope: &'a mut dyn Scope,
    ops: Vec<Op>,
}

impl Compiler<'_> {
    fn show(&self, d: &Dim) -> String {
        self.scope.units().show(d)
    }

    fn part(&mut self, node: &Node) -> Result<Part> {
        match node {
            Node::Num(x) => {
                let start = self.ops.len();
                self.fixed(start, Ok(*x))
            }
            Node::Qty { value, unit } => {
                let dim = self.scope.units().parse(unit)?;
                self.ops.push(Op::Const(*value));
                Ok(Part::number(dim))
            }
            Node::Name(name) => {
                let named = self.scope.name(name)?;
                Ok(self.put(named))
            }
            Node::Neg(a) => self.negative(a),
            Node::Bin(..) => self.chain(node),
            Node::Cmp(op, a, b) => {
                let (x, y) = (self.number(a)?, self.number(b)?);
                if x != y {
                    return Err(LawsError::why(format!(
                        "compares {} with {}",
                        self.show(&x),
                        self.show(&y)
                    )));
                }
                self.ops.push(Op::Cmp(*op));
                Ok(Part::of(Ty::Truth))
            }
            Node::And(parts) => self.joined(parts, Op::Min),
            Node::Or(parts) => self.joined(parts, Op::Max),
            Node::If(three) => self.choice(three),
            Node::Call { name, plain, named } => self.call(name, plain, named),
        }
    }

    fn number(&mut self, node: &Node) -> Result<Dim> {
        self.part(node)?.dim()
    }

    fn truth(&mut self, node: &Node) -> Result<()> {
        match self.part(node)?.ty {
            Ty::Truth => Ok(()),
            Ty::Num(_) => Err(LawsError::why("a number is used as a condition")),
        }
    }

    fn put(&mut self, named: Named) -> Part {
        self.ops.extend(named.ops);
        Part::of(named.ty)
    }

    /// Replaces the code from `start` on by one constant.
    fn fixed(&mut self, start: usize, value: std::result::Result<f64, Stop>) -> Result<Part> {
        match value {
            Ok(x) if x.is_finite() => {
                self.ops.truncate(start);
                self.ops.push(Op::Const(x));
                Ok(Part {
                    ty: Ty::Num(Dim::none()),
                    fixed: Some(x),
                })
            }
            _ => Err(LawsError::why(
                "a part of plain numbers has no finite value",
            )),
        }
    }

    fn negative(&mut self, a: &Node) -> Result<Part> {
        let start = self.ops.len();
        let part = self.part(a)?;
        if let Some(x) = part.fixed {
            return self.fixed(start, Ok(-x));
        }
        let dim = part.dim()?;
        self.ops.push(Op::Neg);
        Ok(Part::number(dim))
    }

    /// `a+b-c...`: such a chain leans to the left and may be thousands long, so it is walked in a loop.
    fn chain(&mut self, node: &Node) -> Result<Part> {
        let start = self.ops.len();
        let mut rest = Vec::new();
        let mut first = node;
        while let Node::Bin(op, a, b) = first {
            rest.push((*op, &**b));
            first = a;
        }
        let mut left = self.part(first)?;
        for (op, b) in rest.into_iter().rev() {
            left = self.pair(op, start, left, b)?;
        }
        Ok(left)
    }

    /// `left op b`; the code of `left` stands from `start` on.
    fn pair(&mut self, op: BinOp, start: usize, left: Part, b: &Node) -> Result<Part> {
        let middle = self.ops.len();
        let right = self.part(b)?;
        if let (Some(x), Some(y)) = (left.fixed, right.fixed) {
            return self.fixed(start, folded(op, x, y));
        }
        let fixed = right.fixed;
        let (x, y) = (left.dim()?, right.dim()?);
        let (op, dim) = match op {
            BinOp::Add | BinOp::Sub => {
                if x != y {
                    return Err(LawsError::why(format!(
                        "adds {} to {}",
                        self.show(&x),
                        self.show(&y)
                    )));
                }
                let op = if op == BinOp::Add { Op::Add } else { Op::Sub };
                (op, x)
            }
            BinOp::Mul => (Op::Mul, x.times(&y)?),
            BinOp::Div => (Op::Div, x.over(&y)?),
            BinOp::Pow => {
                let dim = self.power(&x, &y, fixed)?;
                match fixed.and_then(small_whole) {
                    Some(n) => {
                        self.ops.truncate(middle);
                        (Op::PowI(n), dim)
                    }
                    None => (Op::Pow, dim),
                }
            }
        };
        self.ops.push(op);
        Ok(Part::number(dim))
    }

    /// The unit of a power.
    fn power(&self, base: &Dim, exponent: &Dim, fixed: Option<f64>) -> Result<Dim> {
        if !exponent.is_none() {
            return Err(LawsError::why(format!(
                "exponent has a unit {}",
                self.show(exponent)
            )));
        }
        match fixed {
            _ if base.is_none() => Ok(Dim::none()),
            Some(e) => base.power(Rat::near(e)?),
            None => Err(LawsError::why(format!(
                "a quantity with a unit ({}) has a variable exponent: divide by a reference first",
                self.show(base)
            ))),
        }
    }

    fn joined(&mut self, parts: &[Node], op: Op) -> Result<Part> {
        for (i, p) in parts.iter().enumerate() {
            self.truth(p)?;
            if i > 0 {
                self.ops.push(op);
            }
        }
        Ok(Part::of(Ty::Truth))
    }

    /// Condition, jump to the second value if it is false, first value, jump to the end, second value.
    fn choice(&mut self, three: &[Node; 3]) -> Result<Part> {
        let [condition, yes, no] = three;
        self.truth(condition)?;
        let first = self.ops.len();
        let x = self.number(yes)?;
        let second = self.ops.len();
        let y = self.number(no)?;
        if x != y {
            return Err(LawsError::why(format!(
                "branches of if have units {} and {}",
                self.show(&x),
                self.show(&y)
            )));
        }
        // The first jump also passes the second one. Put in from the back, so that no place moves.
        let past_no = jump(self.ops.len() - second)?;
        let past_yes = jump(second - first + 1)?;
        self.ops.insert(second, Op::Skip(past_no));
        self.ops.insert(first, Op::SkipIfNot(past_yes));
        Ok(Part::number(x))
    }

    fn call(&mut self, name: &str, plain: &[Node], named: &[(String, Node)]) -> Result<Part> {
        let of_language = Fn1::named(name);
        if of_language.is_some() || matches!(name, "min" | "max" | "atan2" | "draw") {
            if !named.is_empty() {
                return Err(LawsError::why(format!("{name} takes inputs without names")));
            }
            return match (of_language, name) {
                (Some(f), _) => self.one(f, plain),
                (None, "min") => self.pick("min", plain, Op::Min),
                (None, "max") => self.pick("max", plain, Op::Max),
                (None, "atan2") => self.angle(plain),
                (None, _) => Err(LawsError::not_yet("draw()")),
            };
        }
        let formula = self.scope.formula(name).map(|(id, s)| (id, s.clone()));
        if let Some((id, signature)) = formula {
            return self.formula(name, id, signature, plain, named);
        }
        if named.is_empty() {
            if let Some(found) = self.scope.call(name, plain)? {
                return Ok(self.put(found));
            }
        }
        Err(LawsError::why(format!(
            "unknown function or formula {name}"
        )))
    }

    fn one(&mut self, f: Fn1, plain: &[Node]) -> Result<Part> {
        let name = f.name();
        if f == Fn1::Floor && !self.scope.may_jump() {
            return Err(LawsError::why(
                "floor() jumps; count with a state and an event row",
            ));
        }
        let [x] = plain else {
            return Err(LawsError::why(format!("{name} needs one input")));
        };
        let dim = self.number(x)?;
        let dim = match f {
            Fn1::Abs => dim,
            Fn1::Sqrt => dim.power(Rat::new(1, 2)?)?,
            Fn1::Cbrt => dim.power(Rat::new(1, 3)?)?,
            _ if dim.is_none() => dim,
            _ => {
                return Err(LawsError::why(format!(
                    "{name} of a quantity with unit {}",
                    self.show(&dim)
                )))
            }
        };
        self.ops.push(Op::Fn1(f));
        Ok(Part::number(dim))
    }

    fn pick(&mut self, name: &str, plain: &[Node], op: Op) -> Result<Part> {
        let [first, rest @ ..] = plain else {
            return Err(LawsError::why(format!("{name} needs two inputs or more")));
        };
        if rest.is_empty() {
            return Err(LawsError::why(format!("{name} needs two inputs or more")));
        }
        let dim = self.number(first)?;
        for x in rest {
            if self.number(x)? != dim {
                return Err(LawsError::why(format!("{name} of different units")));
            }
            self.ops.push(op);
        }
        Ok(Part::number(dim))
    }

    fn angle(&mut self, plain: &[Node]) -> Result<Part> {
        let [y, x] = plain else {
            return Err(LawsError::why("atan2 needs two inputs"));
        };
        if self.number(y)? != self.number(x)? {
            return Err(LawsError::why("atan2 of different units"));
        }
        self.ops.push(Op::Atan2);
        Ok(Part::number(Dim::none()))
    }

    fn formula(
        &mut self,
        name: &str,
        id: FormulaId,
        signature: Signature,
        plain: &[Node],
        named: &[(String, Node)],
    ) -> Result<Part> {
        if !self.scope.may_jump() && self.scope.jumps(id) {
            return Err(LawsError::why(format!(
                "{name} uses floor(), which jumps; count with a state and an event row"
            )));
        }
        let needs = || {
            let inputs: Vec<&str> = signature.inputs.iter().map(|(n, _)| n.as_str()).collect();
            LawsError::why(format!("{name} needs {}", inputs.join(", ")))
        };
        if !plain.is_empty() || named.len() != signature.inputs.len() {
            return Err(needs());
        }
        for (input, want) in signature.inputs.iter() {
            let Some((_, node)) = named.iter().find(|(n, _)| n == input) else {
                return Err(needs());
            };
            let have = self.number(node)?;
            if have != *want {
                return Err(LawsError::why(format!(
                    "{name}: {input} is {}, needs {}",
                    self.show(&have),
                    self.show(want)
                )));
            }
        }
        self.ops.push(Op::Call(id));
        Ok(Part::number(signature.out))
    }
}

/// An operation on two plain numbers, worked out as the interpreter would do it.
fn folded(op: BinOp, x: f64, y: f64) -> std::result::Result<f64, Stop> {
    match op {
        BinOp::Add => Arith::add(x, y),
        BinOp::Sub => Arith::sub(x, y),
        BinOp::Mul => Arith::mul(x, y),
        BinOp::Div => Arith::div(x, y),
        BinOp::Pow => match small_whole(y) {
            Some(n) => Arith::powi(x, n),
            None => Arith::pow(x, y),
        },
    }
}

/// A whole number from -16 to 16.
fn small_whole(x: f64) -> Option<i8> {
    (x == math::trunc(x) && x.abs() <= 16.0).then_some(x as i8)
}

fn jump(over: usize) -> Result<u16> {
    u16::try_from(over)
        .map_err(|_| LawsError::why(format!("is too long: {over} operations, at most {MAX_OPS}")))
}

#[cfg(test)]
mod tests {
    use super::super::parse::parse;
    use super::*;
    use std::sync::Arc;

    /// Knows the formula `steps`, which uses `floor`, and `even`, which does not.
    struct Two {
        units: Units,
        signature: Signature,
        may_jump: bool,
    }

    impl Scope for Two {
        fn name(&mut self, name: &str) -> Result<Named> {
            Err(LawsError::why(format!("no word {name}")))
        }
        fn formula(&self, id: &str) -> Option<(FormulaId, &Signature)> {
            let place = ["steps", "even"].iter().position(|known| *known == id)?;
            Some((FormulaId(u32::try_from(place).ok()?), &self.signature))
        }
        fn units(&self) -> &Units {
            &self.units
        }
        fn may_jump(&self) -> bool {
            self.may_jump
        }
        fn jumps(&self, id: FormulaId) -> bool {
            id == FormulaId(0)
        }
    }

    #[test]
    fn a_formula_that_jumps_is_refused_where_floor_is() {
        let told = |text: &str, may_jump: bool| {
            let mut scope = Two {
                units: Units::default(),
                signature: Signature {
                    inputs: Arc::new([]),
                    out: Dim::none(),
                },
                may_jump,
            };
            let made = compile(&parse(text).unwrap(), &mut scope);
            made.map(|_| ()).map_err(|e| e.to_string())
        };
        let why = "steps uses floor(), which jumps; count with a state and an event row";
        assert_eq!(told("1+steps()", false), Err(why.to_string()));
        assert_eq!(told("1+steps()", true), Ok(()));
        assert_eq!(told("1+even()", false), Ok(()));
    }
}
