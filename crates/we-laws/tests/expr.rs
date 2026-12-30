//! The formula language: reading, units, bytecode and the interpreter on plain numbers.

#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use we_core::math;
use we_laws::expr::ast::BinOp;
use we_laws::expr::code::{CmpOp, Fn1, Op};
use we_laws::expr::compile::{compile_in, compile_truth};
use we_laws::expr::parse::{parse, MAX_DEPTH};
use we_laws::expr::run::{run_formula, Arith};
use we_laws::expr::{compile, run, Code, Env, Named, NoEnv, Node, Scope, Stop, Ty};
use we_laws::formula::library::MAX_NESTED;
use we_laws::formula::{FormulaId, FormulaRow, Library, Limit, Signature};
use we_laws::{LawsError, Units};

/// a, b and c are inputs; the names with dots are read from a world.
const INPUTS: [&str; 3] = ["a", "b", "c"];
const STORES: [(&str, &str, f64); 4] = [
    ("a.m", "kg", 7.0),
    ("a.T", "K", 300.0),
    ("l.far", "m", 9.0),
    ("w.t", "s", 2.0),
];

struct Names {
    units: Units,
    library: Library,
    may_jump: bool,
}

impl Names {
    fn with(library: Library) -> Names {
        Names {
            units: Units::default(),
            library,
            may_jump: true,
        }
    }
    fn new() -> Names {
        Names::with(Library::default())
    }
}

impl Scope for Names {
    fn name(&mut self, name: &str) -> Result<Named, LawsError> {
        let (op, unit) = if let Some(i) = INPUTS.iter().position(|n| *n == name) {
            (Op::Arg(i as u16), "1")
        } else if let Some(i) = STORES.iter().position(|(n, _, _)| *n == name) {
            (Op::Slot(i as u32), STORES[i].1)
        } else {
            return Err(LawsError::why(format!("no word {name}")));
        };
        Ok(Named {
            ops: vec![op],
            ty: Ty::Num(self.units.parse(unit)?),
        })
    }
    /// twice(x): the code of x put in two times, as a sum over two neighbours does it.
    fn call(&mut self, name: &str, plain: &[Node]) -> Result<Option<Named>, LawsError> {
        let ("twice", [x]) = (name, plain) else {
            return Ok(None);
        };
        let (code, ty) = compile(x, self)?;
        let mut ops = code.ops().to_vec();
        ops.extend_from_slice(code.ops());
        ops.push(Op::Add);
        Ok(Some(Named { ops, ty }))
    }
    fn formula(&self, id: &str) -> Option<(FormulaId, &Signature)> {
        self.library.find(id).map(|(i, f)| (i, &f.signature))
    }
    fn units(&self) -> &Units {
        &self.units
    }
    fn may_jump(&self) -> bool {
        self.may_jump
    }
}

struct World;

impl Env<f64> for World {
    fn slot(&self, n: u32) -> Result<f64, Stop> {
        STORES
            .get(n as usize)
            .map(|s| s.2)
            .ok_or(Stop::Math("no such store"))
    }
}

const ABC: [f64; 3] = [2.0, 3.0, 4.0];

fn code(names: &mut Names, text: &str) -> (Code, Ty) {
    let node = parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
    compile(&node, names).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn result(names: &mut Names, text: &str) -> Result<f64, Stop> {
    let (code, _) = code(names, text);
    run(&names.library, &code, &World, &ABC, &mut Vec::new())
}

fn refusal(names: &mut Names, text: &str) -> String {
    match parse(text).and_then(|n| compile(&n, names)) {
        Ok(_) => panic!("{text} was accepted"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn signs_bind_as_in_mathematics() {
    for (text, want) in [
        ("-a^2", -4.0),
        ("(-a)^2", 4.0),
        ("2^-1", 0.5),
        ("a^b^2", 512.0),
        ("(a^b)^2", 64.0),
        ("2^-a^2", 0.0625),
        ("a-b-c", -5.0),
        ("a-(b-c)", 3.0),
        ("c/a/2", 1.0),
        ("c/a*b", 6.0),
        ("a+b*c", 14.0),
        ("(a+b)*c", 20.0),
        ("-a*b", -6.0),
        ("a*-b", -6.0),
        ("1 - -1", 2.0),
        ("--a", 2.0),
        ("+a", 2.0),
        ("2.6e6*a", 5_200_000.0),
        (".5+5.", 5.5),
        ("1e-3", 0.001),
        ("2E+2", 200.0),
        (" a\n+\tb ", 5.0),
        ("pi", std::f64::consts::PI),
        ("min(c,b,a)", 2.0),
        ("max(a,c,b)", 4.0),
        ("abs(a-c)", 2.0),
        ("floor(b/a)", 1.0),
        ("sqrt(c)", 2.0),
        ("cbrt(-8)", -2.0),
        ("atan2(0,a)", 0.0),
        ("twice(if(a>b,1,10))+1", 21.0),
    ] {
        assert_eq!(result(&mut Names::new(), text), Ok(want), "{text}");
    }
}

#[test]
fn conditions_stand_inside_each_other() {
    for (text, want) in [
        ("if(b<=3,1,0)", 1.0),
        ("if(b<3,1,0)", 0.0),
        ("if(b>=3,1,0)", 1.0),
        ("if(b>3,1,0)", 0.0),
        ("if(a<b and b<c,1,2)", 1.0),
        ("if(a>b and b<c,1,2)", 2.0),
        ("if(a>b or b<c,1,2)", 1.0),
        ("if(a>b or b>c,1,2)", 2.0),
        // "and" binds closer than "or".
        ("if(a<b or b<c and c<a,1,2)", 1.0),
        ("if((a<b or b<c) and c<a,1,2)", 2.0),
        ("if(a<b and b<c and c<a,1,2)", 2.0),
        ("if(if(a<b,1,2)<2,if(b>c,3,4),5)", 4.0),
        ("if(a>b,3,if(a>c,4,5))", 5.0),
        ("a*if(a>b,1,10)+c", 24.0),
        ("max(a,if(b>=3,7,8))", 7.0),
    ] {
        assert_eq!(result(&mut Names::new(), text), Ok(want), "{text}");
    }
}

#[test]
fn only_the_chosen_branch_runs() {
    let mut n = Names::new();
    assert_eq!(result(&mut n, "if(a>0,a,ln(-a))"), Ok(2.0));
    assert_eq!(result(&mut n, "if(a>9,ln(-a),1)"), Ok(1.0));
    assert_eq!(result(&mut n, "if(a<9,ln(-a),1)"), Err(Stop::Math("ln")));
    // Both sides of "and" do run: a fault is told, not hidden.
    assert_eq!(
        result(&mut n, "if(a>b and ln(a-b)<1,1,2)"),
        Err(Stop::Math("ln"))
    );
}

#[test]
fn a_result_that_is_not_finite_is_named() {
    for (text, what) in [
        ("1/(a-2)", "a division by zero"),
        ("(a-2)^-1", "a power"),
        ("(a-10)^(1/3)", "a power"),
        ("(a-10)^(a/4)", "a power"),
        ("10^(a*200)", "a power"),
        ("1e300*a*1e300", "a multiplication"),
        ("1.7e308*(a/2)+1.7e308", "an addition"),
        ("ln(a-2)", "ln"),
        ("log10(a-b)", "log10"),
        ("sqrt(a-b)", "sqrt"),
        ("asin(a)", "asin"),
        ("acos(a)", "acos"),
        ("exp(a*1000)", "exp"),
        ("cosh(a*1000)", "cosh"),
        ("gamma(a-2)", "gamma"),
        ("gamma(a-4)", "gamma"),
    ] {
        assert_eq!(
            result(&mut Names::new(), text),
            Err(Stop::Math(what)),
            "{text}"
        );
    }
}

#[test]
fn a_text_that_is_no_expression_is_refused_with_its_place() {
    for (text, place) in [
        ("", 1),
        ("a b", 3),
        ("a<b<c", 4),
        ("(a", 3),
        ("a)", 2),
        ("-", 2),
        ("a**b", 2),
        ("a!=b", 2),
        ("a%b", 2),
        ("a[0]", 2),
        ("a=b", 2),
        ("'a'", 1),
        ("a.", 3),
        ("a.1", 3),
        ("abs(a,)", 7),
        ("f(a,b=c)", 5),
        ("f(a=b,c)", 7),
        ("1.5.2", 4),
        ("1e999", 1),
        ("1_000", 2),
        ("0x10", 2),
        ("5kg", 2),
        ("5 m^x", 5),
        ("5 m ^2", 5),
        ("5 m^2^3", 6),
        ("5 m^2.5", 6),
        ("a \u{436}", 3),
    ] {
        assert_eq!(
            parse(text).unwrap_err().to_string(),
            format!("cannot read \"{text}\" (near place {place})")
        );
    }
}

#[test]
fn every_refusal_says_why() {
    let same = "compare with one of < <= > >= ; for \"is the same\" use same(a,b)";
    let truth = "a condition is used as a number";
    let number = "a number is used as a condition";
    let count = "if(a<b, x, y) expected";
    let endless = "a part of plain numbers has no finite value";
    let mut names = Names::new();
    names.may_jump = false;
    for (text, why) in [
        ("a.m+w.t", "adds kg to s"),
        ("a.m-w.t", "adds kg to s"),
        ("a.m+1", "adds kg to 1"),
        ("a.m>w.t", "compares kg with s"),
        ("a.m>5 s", "compares kg with s"),
        ("2^l.far", "exponent has a unit m"),
        (
            "l.far^a",
            "a quantity with a unit (m) has a variable exponent: divide by a reference first",
        ),
        ("if(a<b,l.far,w.t)", "branches of if have units m and s"),
        ("min(l.far,w.t)", "min of different units"),
        ("max(l.far,1)", "max of different units"),
        ("atan2(l.far,w.t)", "atan2 of different units"),
        ("exp(l.far)", "exp of a quantity with unit m"),
        ("sin(1/w.t)", "sin of a quantity with unit s^-1"),
        ("odd(a)", "unknown function or formula odd"),
        ("odd(x=a)", "unknown function or formula odd"),
        ("twice(x=a)", "unknown function or formula twice"),
        (
            "floor(a)",
            "floor() jumps; count with a state and an event row",
        ),
        ("draw(1)", "draw() is not in this build yet"),
        ("draw()", "draw() is not in this build yet"),
        ("a+(a<b)", truth),
        ("-(a<b)", truth),
        ("(a<b)<c", truth),
        ("abs(a<b)", truth),
        ("if(a<b,a<b,b<c)", truth),
        ("if(a,1,2)", number),
        ("a and a<b", number),
        ("a<b or 1", number),
        ("if(a<b,1)", count),
        ("if(a<b,1,2,3)", count),
        ("if()", count),
        ("if(x=a,y=b,z=c)", count),
        ("a==b", same),
        ("nothing", "no word nothing"),
        ("l.far^2000", "the exponent of a unit is too large"),
        ("sqrt(a,b)", "sqrt needs one input"),
        ("sqrt()", "sqrt needs one input"),
        ("min(a)", "min needs two inputs or more"),
        ("max()", "max needs two inputs or more"),
        ("atan2(a)", "atan2 needs two inputs"),
        ("exp(x=a)", "exp takes inputs without names"),
        ("f(x=a,x=b)", "f: x is given twice"),
        ("1/0", endless),
        ("a+0^-1", endless),
        ("a*(-8)^(1/3)", endless),
        ("1e300*1e300", endless),
        (
            "3 a.T",
            "unknown unit \"a.T\" in \"a.T\" (SI only, no prefixes, no slash)",
        ),
        (
            "5 km*a",
            "unknown unit \"km\" in \"km\" (SI only, no prefixes, no slash)",
        ),
    ] {
        assert_eq!(refusal(&mut names, text), why, "{text}");
    }
}

#[test]
fn units_have_fractions() {
    let mut n = Names::new();
    for (text, unit, value) in [
        ("sqrt(l.far)", "m^1/2", 3.0),
        ("l.far^0.5", "m^1/2", 3.0),
        ("l.far^(1/2)*l.far^(1/2)", "m", 9.0),
        ("cbrt(l.far*l.far*l.far)", "m", 9.0),
        ("(a.m*l.far-62 kg m)^-0.5", "kg^-1/2 m^-1/2", 1.0),
        ("a.m*l.far/w.t^2", "N", 15.75),
        ("l.far^0", "1", 1.0),
        ("abs(-l.far)", "m", 9.0),
        ("-l.far", "m", -9.0),
        ("min(l.far,4 m)", "m", 4.0),
        ("if(a<b,l.far,1 m)", "m", 9.0),
        ("atan2(0 m,l.far)", "rad", 0.0),
        ("twice(l.far)", "m", 18.0),
    ] {
        let want = n.units.parse(unit).unwrap();
        let node = parse(text).unwrap();
        let code = compile_in(text, &node, &want, &mut n).unwrap_or_else(|e| panic!("{text}: {e}"));
        let got = run(&n.library, &code, &World, &ABC, &mut Vec::new()).unwrap();
        assert!((got - value).abs() < 1e-12, "{text}: {got}");
    }
}

#[test]
fn a_number_may_carry_its_unit() {
    let mut n = Names::new();
    for (text, want) in [
        ("if(a.m>5 kg,1,2)", 1.0),
        ("if(a.m > 5 kg and l.far<10 m,1,2)", 1.0),
        ("if(a.m>8 kg or l.far>1e1 m,1,2)", 2.0),
        ("5 kg*2", 10.0),
        ("1000 kg m^-3", 1000.0),
        ("(5 kg)^2/1 kg", 25.0),
        ("a.T/3 K", 100.0),
        ("5 N/1 kg m   s^-2", 5.0),
    ] {
        assert_eq!(result(&mut n, text), Ok(want), "{text}");
    }
    let heat = |unit: &str| {
        let q = Node::Qty {
            value: 5.0,
            unit: unit.into(),
        };
        Node::Bin(BinOp::Mul, Box::new(q), Box::new(Node::Name("heat".into())))
    };
    assert_eq!(parse("5 kg*heat").unwrap(), heat("kg"));
    assert_eq!(parse("5  kg   m^-3 * heat").unwrap(), heat("kg m^-3"));
    let plain = Node::Bin(
        BinOp::Mul,
        Box::new(Node::Num(5.0)),
        Box::new(Node::Name("heat".into())),
    );
    assert_eq!(parse("5*heat").unwrap(), plain);
}

#[test]
fn a_result_must_fit_its_place() {
    let mut n = Names::new();
    let joule = n.units.parse("J").unwrap();
    let mut in_joule = |text: &str| {
        let node = parse(text).unwrap();
        compile_in(text, &node, &joule, &mut n).map_err(|e| e.to_string())
    };
    assert!(in_joule("a.m*(l.far/w.t)^2").is_ok());
    assert_eq!(
        in_joule("a.m").unwrap_err(),
        "a.m has unit kg, needs kg m^2 s^-2"
    );
    assert_eq!(
        in_joule("a<b").unwrap_err(),
        "a<b is a condition, needs a number in kg m^2 s^-2"
    );
    let mut truth = |text: &str| {
        let node = parse(text).unwrap();
        compile_truth(text, &node, &mut n).map_err(|e| e.to_string())
    };
    assert!(truth("a<b or b<c").is_ok());
    assert_eq!(truth("a+b").unwrap_err(), "a+b is no condition");
}

#[test]
fn plain_numbers_are_worked_out_once() {
    let mut n = Names::new();
    let two_pi = 2.0 * std::f64::consts::PI;
    for (text, want) in [
        ("2*pi*a", vec![Op::Const(two_pi), Op::Arg(0), Op::Mul]),
        ("-(1+2)*3", vec![Op::Const(-9.0)]),
        ("a^2", vec![Op::Arg(0), Op::PowI(2)]),
        ("a^(2-4)", vec![Op::Arg(0), Op::PowI(-2)]),
        ("a^17", vec![Op::Arg(0), Op::Const(17.0), Op::Pow]),
        ("a^0.5", vec![Op::Arg(0), Op::Const(0.5), Op::Pow]),
        (
            "if(a<b,a,1)",
            vec![
                Op::Arg(0),
                Op::Arg(1),
                Op::Cmp(CmpOp::Lt),
                Op::SkipIfNot(2),
                Op::Arg(0),
                Op::Skip(1),
                Op::Const(1.0),
            ],
        ),
    ] {
        assert_eq!(code(&mut n, text).0.ops(), want.as_slice(), "{text}");
    }
}

#[test]
fn a_runaway_text_does_not_break_the_stack() {
    let mut n = Names::new();
    let d = MAX_DEPTH;
    let deep = |open: &str, close: &str, times: usize| {
        format!("{}a{}", open.repeat(times), close.repeat(times))
    };
    for (open, close) in [
        ("(", ")"),
        ("-", ""),
        ("+", ""),
        ("abs(", ")"),
        ("", "^1"),
        ("if(a<b,", ",1)"),
        ("0+1*(", ")"),
    ] {
        let text = deep(open, close, d);
        assert_eq!(result(&mut n, &text), Ok(2.0), "{open}");
        for times in [d + 1, 1500] {
            let e = refusal(&mut n, &deep(open, close, times));
            assert!(e.starts_with("cannot read"), "{open}: {e}");
        }
    }
    let sum = |x: &str, more: usize| format!("{x}{}", format!("+{x}").repeat(more));
    assert_eq!(result(&mut n, &sum("1", 2499)), Ok(2500.0));
    assert!(refusal(&mut n, &sum("1", 2500)).starts_with("cannot read"));
    assert_eq!(result(&mut n, &sum("a", 499)), Ok(1000.0));
    assert_eq!(
        refusal(&mut n, &sum("a", 500)),
        "is too long: 1001 operations, at most 1000"
    );
    assert_eq!(
        refusal(&mut n, &" ".repeat(20_001)),
        "is too long: 20001 characters, at most 20000"
    );
}

#[test]
fn the_working_room_is_left_as_it_was() {
    let mut n = Names::new();
    let (good, _) = code(&mut n, "(a+b)*(b+c*(a+1))");
    let (bad, _) = code(&mut n, "a+(b+ln(a-b))");
    let mut stack = vec![9.0];
    assert_eq!(run(&n.library, &good, &World, &ABC, &mut stack), Ok(75.0));
    let room = stack.capacity();
    for _ in 0..3 {
        assert_eq!(run(&n.library, &good, &World, &ABC, &mut stack), Ok(75.0));
        assert_eq!(
            run(&n.library, &bad, &World, &ABC, &mut stack),
            Err(Stop::Math("ln"))
        );
        assert_eq!(stack, [9.0]);
    }
    assert_eq!(stack.capacity(), room);
}

#[test]
fn bad_code_is_an_error_and_no_panic() {
    let lib = Library::default();
    for ops in [
        vec![],
        vec![Op::Add],
        vec![Op::Const(1.0), Op::Mul],
        vec![Op::Const(1.0), Op::Const(1.0)],
        vec![
            Op::Const(1.0),
            Op::Skip(9),
            Op::Const(1.0),
            Op::Neg,
            Op::Add,
            Op::Add,
        ],
        vec![Op::SkipIfNot(1)],
        vec![Op::Arg(3)],
        vec![Op::Slot(0)],
        vec![Op::Call(FormulaId(0))],
    ] {
        let code = Code::new(ops.clone()).unwrap();
        let mut stack = vec![5.0];
        let got = run(&lib, &code, &NoEnv, &ABC, &mut stack);
        if ops.len() == 6 {
            assert_eq!(got, Ok(1.0), "a jump past the end ends the code");
        } else {
            assert!(matches!(got, Err(Stop::Math(_))), "{ops:?}: {got:?}");
        }
        assert_eq!(stack, [5.0]);
    }
    let none = run_formula(&lib, FormulaId(7), &ABC, &mut Vec::new());
    assert!(matches!(none, Err(Stop::Math(_))));
}

/// One formula as a file gives it; the example is not worked out here.
fn row(id: &str, expr: &str, inputs: Value, out: &str) -> FormulaRow {
    let example: BTreeMap<String, f64> = inputs
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, input)| (k.clone(), input["min"].as_f64().unwrap_or(2.0)))
        .collect();
    let v = json!({
        "id": id, "science": "none", "title": id, "kind": "value", "status": "law", "expr": expr,
        "in": inputs, "out": {"name": "y", "unit": out}, "valid": "everywhere",
        "source": [{"title": "a test", "year": 2026}],
        "examples": [{"in": example, "out": 1.0}], "used_for": "a test"
    });
    FormulaRow::read(&Units::default(), &v).unwrap()
}

fn library(rows: Vec<FormulaRow>) -> Library {
    let (lib, refused) = Library::build(&Units::default(), rows, Vec::new(), &BTreeMap::new());
    assert!(refused.is_empty(), "{refused:?}");
    lib
}

fn small_library() -> Library {
    library(vec![
        row(
            "t.low",
            "x",
            json!({"x": {"unit": "1", "min": 1, "max": 4}}),
            "1",
        ),
        row(
            "t.minus",
            "x-y",
            json!({"x": {"unit": "1"}, "y": {"unit": "1"}}),
            "1",
        ),
        row(
            "t.way",
            "v*t",
            json!({"v": {"unit": "m s^-1"}, "t": {"unit": "s"}}),
            "m",
        ),
        row("t.over", "2*t.low(x=z)", json!({"z": {"unit": "1"}}), "1"),
    ])
}

#[test]
fn a_formula_is_called_by_the_names_of_its_inputs() {
    let mut n = Names::with(small_library());
    assert_eq!(result(&mut n, "t.minus(x=a,y=b)"), Ok(-1.0));
    assert_eq!(result(&mut n, "10*t.minus(y=a,x=b)+t.over(z=a)"), Ok(14.0));
    assert_eq!(
        result(&mut n, "t.minus(x=t.minus(x=c,y=a),y=t.low(x=b))"),
        Ok(-1.0)
    );
    assert_eq!(result(&mut n, "t.way(v=l.far/w.t,t=2 s)/1 m"), Ok(9.0));
    for (text, why) in [
        ("t.minus(x=a)", "t.minus needs x, y"),
        ("t.minus(a,b)", "t.minus needs x, y"),
        ("t.minus()", "t.minus needs x, y"),
        ("t.low(y=a)", "t.low needs x"),
        ("t.low(x=a,y=a)", "t.low needs x"),
        ("t.way(v=l.far,t=w.t)", "t.way: v is m, needs m s^-1"),
        ("t.low(x=a<b)", "a condition is used as a number"),
        ("t.way(v=l.far/w.t,t=w.t)+1", "adds m to 1"),
    ] {
        assert_eq!(refusal(&mut n, text), why, "{text}");
    }
}

#[test]
fn outside_its_range_a_formula_gives_a_gap() {
    let mut n = Names::with(small_library());
    let low = n.library.find("t.low").unwrap().0;
    let of = |x: f64| run_formula(&n.library, low, &[x], &mut Vec::new());
    let gap = |value: f64| -> Result<f64, Stop> {
        Err(Stop::Range {
            formula: low,
            input: 0,
            value,
        })
    };
    assert_eq!(of(1.0), Ok(1.0));
    assert_eq!(of(4.0), Ok(4.0));
    assert_eq!(of(1.0 - 1e-10), Ok(1.0), "a hair below is the range");
    let hair = 4.0 + 1e-9;
    assert_eq!(of(hair), Ok(hair), "a hair above is let through");
    for x in [0.9, 1.0 - 1e-8, 4.0 + 1e-7, 5.0, f64::INFINITY, -3.0] {
        assert_eq!(of(x), gap(x));
    }
    assert!(matches!(of(f64::NAN), Err(Stop::Range { .. })));
    for args in [vec![], vec![2.0, 2.0]] {
        let got = run_formula(&n.library, low, &args, &mut Vec::new());
        assert!(matches!(got, Err(Stop::Math(_))), "{args:?}");
    }

    // The gap names the formula whose range it is, also from deep inside, and the second input of a call.
    assert_eq!(result(&mut n, "t.over(z=a*b)"), gap(6.0));
    let two = library(vec![row(
        "t.two",
        "x*y",
        json!({"x": {"unit": "1", "max": 9}, "y": {"unit": "1", "min": 3}}),
        "1",
    )]);
    let id = two.find("t.two").unwrap().0;
    let mut n = Names::with(two);
    assert_eq!(result(&mut n, "t.two(y=b,x=a)"), Ok(6.0));
    assert_eq!(
        result(&mut n, "t.two(y=a,x=b)"),
        Err(Stop::Range {
            formula: id,
            input: 1,
            value: 2.0
        })
    );
}

#[test]
fn an_open_side_of_a_range_takes_every_number_but_infinity() {
    let open = Limit {
        lo: f64::NEG_INFINITY,
        hi: f64::INFINITY,
    };
    for x in [-1e300, 0.0, 1e300] {
        assert_eq!(<f64 as Arith>::within(x, &open), Ok(x));
    }
    for x in [f64::NEG_INFINITY, f64::INFINITY] {
        assert_eq!(<f64 as Arith>::within(x, &open), Err(Some(x)));
    }
    let share = Limit { lo: 0.0, hi: 1.0 };
    assert_eq!(<f64 as Arith>::within(-1e-13, &share), Ok(0.0));
    assert_eq!(<f64 as Arith>::within(-1e-11, &share), Err(Some(-1e-11)));
}

#[test]
fn a_long_chain_of_formulas_is_stopped_before_the_stack_ends() {
    let id = |i: usize| format!("t.c{i:03}");
    let rows = (0..80)
        .map(|i| {
            let expr = match i {
                0 => "x".to_string(),
                _ => format!("{}(x=x)", id(i - 1)),
            };
            row(&id(i), &expr, json!({"x": {"unit": "1"}}), "1")
        })
        .collect();
    let (lib, refused) = Library::build(&Units::default(), rows, Vec::new(), &BTreeMap::new());
    assert_eq!(refused.len(), 80 - MAX_NESTED);
    assert!(lib.find(&id(MAX_NESTED)).is_none());
    // The deepest one that is taken still runs.
    for i in [0, MAX_NESTED - 1] {
        let place = lib.find(&id(i)).unwrap().0;
        assert_eq!(run_formula(&lib, place, &[2.0], &mut Vec::new()), Ok(2.0));
    }
}

// ------------------------------------------------------------ random trees against a plain recursion

const MEN: [BinOp; 4] = [BinOp::Add, BinOp::Sub, BinOp::Mul, BinOp::Div];
const HOW: [CmpOp; 4] = [CmpOp::Lt, CmpOp::Le, CmpOp::Gt, CmpOp::Ge];

fn bin(op: BinOp, a: Node, b: Node) -> Node {
    Node::Bin(op, Box::new(a), Box::new(b))
}

fn function(name: &str, plain: Vec<Node>) -> Node {
    Node::Call {
        name: name.into(),
        plain,
        named: Vec::new(),
    }
}

fn truths(of: BoxedStrategy<Node>) -> BoxedStrategy<Node> {
    let one = (prop::sample::select(HOW.to_vec()), of.clone(), of)
        .prop_map(|(op, a, b)| Node::Cmp(op, Box::new(a), Box::new(b)))
        .boxed();
    prop_oneof![
        3 => one.clone(),
        1 => prop::collection::vec(one.clone(), 2..4).prop_map(Node::And),
        1 => prop::collection::vec(one, 2..4).prop_map(Node::Or),
    ]
    .boxed()
}

fn numbers() -> BoxedStrategy<Node> {
    let leaf = prop_oneof![
        (0u32..40).prop_map(|n| Node::Num(f64::from(n) / 4.0)),
        prop::sample::select(INPUTS.to_vec()).prop_map(|n| Node::Name(n.into())),
    ];
    leaf.prop_recursive(6, 80, 4, |inner| {
        let x = inner.boxed();
        let functions: Vec<&'static str> = Fn1::ALL.iter().map(|(n, _)| *n).collect();
        prop_oneof![
            4 => (prop::sample::select(MEN.to_vec()), x.clone(), x.clone())
                .prop_map(|(op, a, b)| bin(op, a, b)),
            1 => (x.clone(), x.clone()).prop_map(|(a, b)| bin(BinOp::Pow, a, b)),
            1 => (x.clone(), 0u32..20).prop_map(|(a, n)| bin(BinOp::Pow, a, Node::Num(f64::from(n)))),
            1 => x.clone().prop_map(|a| Node::Neg(Box::new(a))),
            2 => (prop::sample::select(functions), x.clone()).prop_map(|(f, a)| function(f, vec![a])),
            1 => (prop::sample::select(vec!["min", "max"]), prop::collection::vec(x.clone(), 2..4))
                .prop_map(|(f, v)| function(f, v)),
            1 => (x.clone(), x.clone()).prop_map(|(a, b)| function("atan2", vec![a, b])),
            2 => (truths(x.clone()), x.clone(), x).prop_map(|(c, a, b)| Node::If(Box::new([c, a, b]))),
        ]
    })
    .boxed()
}

/// Made of plain numbers only?
fn plain(n: &Node) -> bool {
    match n {
        Node::Num(_) => true,
        Node::Neg(_) | Node::Bin(..) => n.parts().into_iter().all(plain),
        _ => false,
    }
}

fn number(n: &Node, v: &[f64; 3]) -> Option<f64> {
    let y = match n {
        Node::Num(x) => *x,
        Node::Name(name) => v[INPUTS.iter().position(|i| i == name)?],
        Node::Neg(a) => -number(a, v)?,
        Node::Bin(op, a, b) => {
            let (x, y) = (number(a, v)?, number(b, v)?);
            match op {
                BinOp::Add => x + y,
                BinOp::Sub => x - y,
                BinOp::Mul => x * y,
                BinOp::Div => x / y,
                BinOp::Pow if plain(b) && y == math::floor(y) && y.abs() <= 16.0 => {
                    math::powi(x, y as i32)
                }
                BinOp::Pow => math::powf(x, y),
            }
        }
        Node::If(three) => number(&three[if truth(&three[0], v)? { 1 } else { 2 }], v)?,
        Node::Call { name, plain, .. } => {
            let x: Vec<f64> = plain.iter().map(|p| number(p, v)).collect::<Option<_>>()?;
            match name.as_str() {
                "min" => x
                    .iter()
                    .skip(1)
                    .fold(x[0], |m, y| if *y < m { *y } else { m }),
                "max" => x
                    .iter()
                    .skip(1)
                    .fold(x[0], |m, y| if *y > m { *y } else { m }),
                "atan2" => math::atan2(x[0], x[1]),
                "exp" => math::exp(x[0]),
                "ln" => math::ln(x[0]),
                "log10" => math::log10(x[0]),
                "sqrt" => math::sqrt(x[0]),
                "cbrt" => math::cbrt(x[0]),
                "sin" => math::sin(x[0]),
                "cos" => math::cos(x[0]),
                "tan" => math::tan(x[0]),
                "asin" => math::asin(x[0]),
                "acos" => math::acos(x[0]),
                "atan" => math::atan(x[0]),
                "sinh" => math::sinh(x[0]),
                "cosh" => math::cosh(x[0]),
                "tanh" => math::tanh(x[0]),
                "erf" => math::erf(x[0]),
                "gamma" => math::gamma(x[0]),
                "abs" => x[0].abs(),
                "floor" => math::floor(x[0]),
                other => panic!("{other}"),
            }
        }
        other => panic!("no number: {other:?}"),
    };
    y.is_finite().then_some(y)
}

fn truth(n: &Node, v: &[f64; 3]) -> Option<bool> {
    match n {
        Node::Cmp(op, a, b) => {
            let (x, y) = (number(a, v)?, number(b, v)?);
            Some(match op {
                CmpOp::Lt => x < y,
                CmpOp::Le => x <= y,
                CmpOp::Gt => x > y,
                CmpOp::Ge => x >= y,
            })
        }
        Node::And(p) | Node::Or(p) => {
            let all: Vec<bool> = p.iter().map(|x| truth(x, v)).collect::<Option<_>>()?;
            let and = matches!(n, Node::And(_));
            Some(if and {
                all.iter().all(|x| *x)
            } else {
                all.iter().any(|x| *x)
            })
        }
        other => panic!("no condition: {other:?}"),
    }
}

/// Does some part of plain numbers have no value? Such a text is refused, in whichever branch it stands.
fn endless(n: &Node) -> bool {
    (plain(n) && number(n, &ABC).is_none()) || n.parts().into_iter().any(endless)
}

/// The tree as a text with every bracket.
fn written(n: &Node) -> String {
    let list = |v: &[Node], by: &str| v.iter().map(written).collect::<Vec<_>>().join(by);
    match n {
        Node::Num(x) => format!("{x:?}"),
        Node::Name(s) => s.clone(),
        Node::Neg(a) => format!("(-{})", written(a)),
        Node::Bin(op, a, b) => {
            let sign = match op {
                BinOp::Add => '+',
                BinOp::Sub => '-',
                BinOp::Mul => '*',
                BinOp::Div => '/',
                BinOp::Pow => '^',
            };
            format!("({}{sign}{})", written(a), written(b))
        }
        Node::Cmp(op, a, b) => {
            let sign = match op {
                CmpOp::Lt => "<",
                CmpOp::Le => "<=",
                CmpOp::Gt => ">",
                CmpOp::Ge => ">=",
            };
            format!("({} {sign} {})", written(a), written(b))
        }
        Node::And(v) => format!("({})", list(v, " and ")),
        Node::Or(v) => format!("({})", list(v, " or ")),
        Node::If(v) => format!("if({})", list(v.as_slice(), ", ")),
        Node::Call { name, plain, .. } => format!("{name}({})", list(plain, ",")),
        Node::Qty { value, unit } => format!("({value:?} {unit})"),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn random_trees_give_what_a_plain_recursion_gives(
        n in numbers(),
        v in (-8.0f64..8.0, -8.0f64..8.0, 0.0f64..3.0),
    ) {
        let v = [v.0, v.1, v.2];
        let text = written(&n);
        // An operation takes two characters or more, so shorter texts keep the limit of operations.
        if text.len() >= 1600 {
            return Ok(());
        }
        let back = parse(&text).unwrap();
        prop_assert_eq!(&back, &n, "{}", text);
        match compile(&n, &mut Names::new()) {
            Err(e) => {
                prop_assert!(e.to_string().contains("no finite value"), "{}: {}", text, e);
                prop_assert!(endless(&n), "{}", text);
            }
            Ok((code, ty)) => {
                prop_assert!(!endless(&n), "{}", text);
                prop_assert!(matches!(ty, Ty::Num(d) if d.is_none()));
                let got = run(&Library::default(), &code, &NoEnv, &v, &mut Vec::new());
                match (got, number(&n, &v)) {
                    (Ok(x), Some(y)) => prop_assert_eq!(x.to_bits(), y.to_bits(), "{}: {} {}", text, x, y),
                    (Err(Stop::Math(_)), None) => {}
                    (x, y) => prop_assert!(false, "{}: {:?} {:?}", text, x, y),
                }
            }
        }
    }
}

/// What a formula gave is kept for the same inputs, but not for another library with a formula at the same place.
#[test]
fn an_answer_is_kept_for_its_own_library_only() {
    let input = || json!({"x": {"unit": "1"}});
    let mut one = Names::with(library(vec![row("t.f", "x*x*x+2*x+1", input(), "1")]));
    let mut two = Names::with(library(vec![row("t.f", "x*x*x+2*x+5", input(), "1")]));
    for _ in 0..2 {
        assert_eq!(result(&mut one, "t.f(x=a)"), Ok(13.0));
        assert_eq!(result(&mut two, "t.f(x=a)"), Ok(17.0));
        assert_eq!(result(&mut one, "t.f(x=b)"), Ok(34.0));
    }
}
