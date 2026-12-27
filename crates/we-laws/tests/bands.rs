//! Proof by many tries that no error band is too narrow: the plain interpreter on numbers from inside a stretch
//! must give what lies in the band of the line interpreter. No tolerance is added anywhere.
//!
//! The random lines have short numbers, so that `c + s*x + d`, `lo()` and `hi()` are exact in f64.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use we_core::math;
use we_laws::expr::code::{CmpOp, Fn1, Op};
use we_laws::expr::line::{Line, Val};
use we_laws::expr::run::{run_formula, Arith};
use we_laws::expr::{run, Code, NoEnv, Stop};
use we_laws::formula::{FormulaRow, Limit};
use we_laws::{Library, Units};

/// Places in a stretch are counted in these parts: -PARTS is one end, PARTS the other.
const PARTS: i64 = 1024;
const MANTISSA: i64 = 1 << 20;

/// A small generator with a fixed seed (splitmix64).
struct Rng(u64);

impl Rng {
    fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// From `lo` to `hi`, both included.
    fn whole(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.bits() % (hi - lo + 1) as u64) as i64
    }
    fn pick<T: Copy>(&mut self, v: &[T]) -> T {
        v[self.whole(0, v.len() as i64 - 1) as usize]
    }
    /// A line whose numbers are up to 2^low .. 2^high; often it stands on 0, crosses it, or has no slope or band.
    fn line(&mut self, low: i64, high: i64) -> Line {
        let unit = math::powi(2.0, (self.whole(low, high) - 20) as i32);
        let mut c = self.whole(-MANTISSA, MANTISSA) as f64;
        let mut s =
            self.whole(-MANTISSA, MANTISSA) as f64 * math::powi(2.0, -self.whole(0, 20) as i32);
        let mut e = self.whole(1, MANTISSA) as f64 * math::powi(2.0, -self.whole(0, 20) as i32);
        match self.whole(0, 7) {
            0 => s = 0.0,
            1 => {
                e = 0.0;
                if s == 0.0 {
                    s = 1.0;
                }
            }
            2 => c = s.abs() + e,
            3 => c = 0.0,
            _ => {}
        }
        Line::new(c * unit, s * unit, e * unit)
    }
    /// A place in the stretch and a place in the band of each of two lines: ends, middles, and some more.
    fn places(&mut self) -> Vec<[i64; 3]> {
        let mut out = Vec::new();
        for x in [-PARTS, 0, PARTS] {
            for d in [-PARTS, 0, PARTS] {
                out.push([x, d, d]);
                out.push([x, d, -d]);
            }
        }
        for _ in 0..6 {
            out.push([0; 3].map(|_| self.whole(-PARTS, PARTS)));
        }
        out
    }
}

/// The number of the line at a place; exact.
fn at(l: Line, x: i64, d: i64) -> f64 {
    let part = |n: i64| n as f64 / PARTS as f64;
    let v = l.c + l.s * part(x) + l.e * part(d);
    assert!(
        l.lo() <= v && v <= l.hi(),
        "the test itself is wrong: {l:?} {v:e}"
    );
    v
}

fn ends(v: Val) -> (f64, f64) {
    match v {
        Val::Still(x) => (x, x),
        Val::Line(l) => (l.lo(), l.hi()),
    }
}

#[derive(Copy, Clone, Debug, Default)]
struct Tally {
    sure: u32,
    unsure: u32,
    none: u32,
}

impl Tally {
    /// Compares a band with plain values from the same stretch.
    fn hold(
        &mut self,
        what: &str,
        band: Result<Val, Stop>,
        places: &[[i64; 3]],
        value: impl Fn([i64; 3]) -> Result<f64, Stop>,
    ) {
        match band {
            Err(Stop::Unsure) => self.unsure += 1,
            Err(stop) => {
                self.none += 1;
                for &p in places {
                    let v = value(p);
                    assert!(v.is_err(), "{what}: {stop:?}, but at {p:?} it is {v:?}");
                }
            }
            Ok(band) => {
                self.sure += 1;
                let (lo, hi) = ends(band);
                for &p in places {
                    match value(p) {
                        Ok(v) => assert!(
                            lo <= v && v <= hi,
                            "{what}: at {p:?} it is {v:e}, outside {lo:e}..{hi:e} ({band:?})"
                        ),
                        Err(stop) => panic!("{what}: {band:?}, but at {p:?} {stop:?}"),
                    }
                }
            }
        }
    }
    /// Says how often there was no answer, and requires that `percent` or more of the stretches had one.
    fn close(self, what: &str, percent: u32) {
        let all = self.sure + self.unsure + self.none;
        println!(
            "{what}: {all} stretches, {} with a band, {} unsure, {} without a value",
            self.sure, self.unsure, self.none
        );
        assert!(
            self.sure * 100 >= all * percent,
            "{what}: hardly ever an answer: {self:?}"
        );
    }
}

/// `f(x)`, and `f(x) - x`: the second is only right if the slope is.
#[test]
fn functions_of_one_number_stay_in_their_bands() {
    let mut rng = Rng(1);
    for (name, f) in Fn1::ALL {
        let high = match f {
            Fn1::Exp | Fn1::Sinh | Fn1::Cosh => 10,
            Fn1::Asin | Fn1::Acos => 2,
            Fn1::Tanh | Fn1::Erf => 4,
            Fn1::Sin | Fn1::Cos => 12,
            _ => 40,
        };
        let (mut alone, mut minus) = (Tally::default(), Tally::default());
        for _ in 0..1500 {
            let x = rng.line(-30, high);
            let places = rng.places();
            let y = Val::Line(x).fn1(f);
            let what = format!("{name} of {x:?}");
            alone.hold(&what, y, &places, |[p, d, _]| at(x, p, d).fn1(f));
            let rest = y.and_then(|y| Arith::sub(y, Val::Line(x)));
            minus.hold(&what, rest, &places, |[p, d, _]| {
                let v = at(x, p, d);
                Arith::sub(v.fn1(f)?, v)
            });
        }
        if matches!(f, Fn1::Tan | Fn1::Gamma) {
            assert_eq!(alone.unsure, 1500, "{name} is never told for a line");
        } else {
            alone.close(name, 20);
            minus.close(&format!("{name}(x) - x"), 20);
        }
    }
}

type Two<V> = fn(V, V) -> Result<V, Stop>;

const TWO: [(&str, Two<Val>, Two<f64>, u32); 6] = [
    ("+", <Val as Arith>::add, <f64 as Arith>::add, 90),
    ("-", <Val as Arith>::sub, <f64 as Arith>::sub, 90),
    ("*", <Val as Arith>::mul, <f64 as Arith>::mul, 70),
    ("/", <Val as Arith>::div, <f64 as Arith>::div, 40),
    (
        "min",
        |a, b| Ok(Arith::min(a, b)),
        |a, b| Ok(Arith::min(a, b)),
        90,
    ),
    (
        "max",
        |a, b| Ok(Arith::max(a, b)),
        |a, b| Ok(Arith::max(a, b)),
        90,
    ),
];

/// Two lines, a line and a number, a number and a line; also with numbers near both ends of f64.
#[test]
fn operators_stay_in_their_bands() {
    let mut rng = Rng(2);
    for (low, high) in [(-20, 20), (-1000, 1000)] {
        for (name, band, plain, percent) in TWO {
            let mut tally = Tally::default();
            for i in 0..3000 {
                let (mut a, mut b) = (rng.line(low, high), rng.line(low, high));
                let (mut va, mut vb) = (Val::Line(a), Val::Line(b));
                if i % 3 == 1 {
                    a = Line::new(a.c, 0.0, 0.0);
                    va = Val::Still(a.c);
                }
                if i % 3 == 2 {
                    b = Line::new(b.c, 0.0, 0.0);
                    vb = Val::Still(b.c);
                }
                let what = format!("{va:?} {name} {vb:?}");
                tally.hold(&what, band(va, vb), &rng.places(), |[x, d, g]| {
                    plain(at(a, x, d), at(b, x, g))
                });
            }
            // Large numbers overflow often; there only an answer now and then is asked for.
            tally.close(name, if high > 20 { 30 } else { percent });
        }
    }
}

#[test]
fn powers_stay_in_their_bands() {
    let mut rng = Rng(3);
    for (low, high, percent) in [(-10, 10, 50), (-1000, 1000, 20)] {
        let (mut whole, mut other) = (Tally::default(), Tally::default());
        for _ in 0..4000 {
            let a = rng.line(low, high);
            let n = rng.whole(-16, 16) as i8;
            let what = format!("{a:?} ^ {n}");
            whole.hold(&what, Val::Line(a).powi(n), &rng.places(), |[x, d, _]| {
                Arith::powi(at(a, x, d), n)
            });
            let p = rng.pick(&[
                0.5,
                1.5,
                -0.5,
                1.0 / 3.0,
                2.7,
                -1.25,
                0.0,
                1.0,
                2.0,
                3.0,
                -3.0,
                20.0,
                21.0,
            ]);
            let what = format!("{a:?} ^ {p}");
            other.hold(
                &what,
                Val::Line(a).pow(Val::Still(p)),
                &rng.places(),
                |[x, d, _]| at(a, x, d).pow(p),
            );
        }
        whole.close("a whole power", percent);
        other.close("a power", percent);
    }
    // The exponent moves.
    let mut tally = Tally::default();
    for i in 0..4000 {
        let mut a = rng.line(-6, 6);
        let b = rng.line(-6, 4);
        a.c = a.c.abs();
        let mut va = Val::Line(a);
        if i % 4 == 0 {
            a = Line::new(a.c, 0.0, 0.0);
            va = Val::Still(a.c);
        }
        let what = format!("{va:?} ^ {b:?}");
        tally.hold(&what, va.pow(Val::Line(b)), &rng.places(), |[x, d, g]| {
            at(a, x, d).pow(at(b, x, g))
        });
    }
    tally.close("a power with a moving exponent", 40);
}

#[test]
fn angles_stay_in_their_bands() {
    let mut rng = Rng(4);
    let mut tally = Tally::default();
    for i in 0..4000 {
        let (y, mut x) = (rng.line(-10, 10), rng.line(-10, 10));
        let mut vx = Val::Line(x);
        if i % 4 == 0 {
            x = Line::new(x.c, 0.0, 0.0);
            vx = Val::Still(x.c);
        }
        let what = format!("atan2({y:?}, {vx:?})");
        tally.hold(
            &what,
            Arith::atan2(Val::Line(y), vx),
            &rng.places(),
            |[p, d, g]| Arith::atan2(at(y, p, d), at(x, p, g)),
        );
    }
    tally.close("atan2", 40);
    // The sign of a zero decides between a half turn and minus a half turn; a line does not know it.
    let zero = Arith::mul(Val::Line(Line::new(0.0, 1.0, 0.0)), Val::Still(0.0)).unwrap();
    assert_eq!(Arith::atan2(zero, Val::Still(-1.0)), Err(Stop::Unsure));
}

#[test]
fn a_certain_comparison_is_true_everywhere() {
    let mut rng = Rng(5);
    for op in [CmpOp::Lt, CmpOp::Le, CmpOp::Gt, CmpOp::Ge] {
        let mut tally = Tally::default();
        for i in 0..1500 {
            let a = rng.line(-3, 3);
            let mut b = rng.line(-3, 3);
            let mut vb = Val::Line(b);
            if i % 3 == 0 {
                b = Line::new(b.c, 0.0, 0.0);
                vb = Val::Still(b.c);
            }
            let yes = Arith::cmp(Val::Line(a), op, vb).unwrap();
            let told = yes.truth().map(|t| Val::Still(f64::from(u8::from(t))));
            let what = format!("{a:?} {op:?} {vb:?}");
            tally.hold(&what, told, &rng.places(), |[x, d, g]| {
                Arith::cmp(at(a, x, d), op, at(b, x, g))
            });
        }
        tally.close(&format!("{op:?}"), 30);
    }
}

fn formula(id: &str, expr: &str) -> FormulaRow {
    let side =
        |min: f64| serde_json::json!({"unit": "1", "desc": "a number", "min": min, "max": 50.0});
    let row = serde_json::json!({
        "id": id, "science": "test", "title": id, "kind": "value", "status": "model", "expr": expr,
        "in": {"a": side(-50.0), "b": side(0.0)},
        "out": {"name": "y", "unit": "1"},
        "valid": "in this test",
        "source": [{"title": "made for this test", "year": 2026}],
        "examples": [{"in": {"a": 1.0, "b": 1.0}, "out": 0.0}],
        "used_for": "a test"
    });
    FormulaRow::read(&Units::default(), &row).unwrap()
}

const COMPOSED: [(&str, &str); 14] = [
    ("t.radiation", "5.67e-8*(a^4-b^4)"),
    ("t.fade", "a*exp(-b)"),
    ("t.hump", "b*exp(-b)+0*a"),
    ("t.length", "sqrt(a*a+b*b)"),
    ("t.either", "if(a>b, a*a, b*b*b)"),
    ("t.middle", "min(max(a,-b),b*b+1)"),
    ("t.power", "a*b^1.5"),
    ("t.angle", "atan2(a,b)"),
    ("t.ratio", "(a-b)/(1+a*a+b)"),
    ("t.wave", "sin(a)*cos(b)+erf(a*b)"),
    ("t.root", "cbrt(a)-ln(1+b)/log10(2+b)"),
    ("t.logic", "if(a>0 and b<20 or a<-20, tanh(a), floor(b))"),
    ("t.same", "(a+b)^2-a^2-2*a*b-b^2"),
    ("t.calls", "t.fade(a=a/2,b=b)+t.length(a=b,b=abs(a))"),
];

#[test]
fn whole_formulas_stay_in_their_bands() {
    let rows = COMPOSED
        .iter()
        .map(|(id, expr)| formula(id, expr))
        .collect();
    let (lib, bad) = Library::build(&Units::default(), rows, Vec::new(), &BTreeMap::new());
    assert!(bad.is_empty(), "{bad:?}");
    let mut rng = Rng(6);
    for (name, expr) in COMPOSED {
        let (id, _) = lib.find(name).unwrap();
        let mut tally = Tally::default();
        let mut outside = 0;
        for _ in 0..1500 {
            let (a, mut b) = (rng.line(-6, 6), rng.line(-6, 6));
            b.c = b.c.abs();
            let band = run_formula(&lib, id, &[Val::Line(a), Val::Line(b)], &mut Vec::new());
            outside += u32::from(matches!(band, Err(Stop::Range { .. })));
            let what = format!("{expr} with a = {a:?}, b = {b:?}");
            tally.hold(&what, band, &rng.places(), |[x, d, g]| {
                run_formula(&lib, id, &[at(a, x, d), at(b, x, g)], &mut Vec::new())
            });
        }
        tally.close(expr, 25);
        assert!(
            outside > 0,
            "{expr}: no stretch wholly outside the range was tried"
        );
    }
}

/// A narrow stretch must give a narrow band: the error falls with the square of the width.
#[test]
fn a_shorter_stretch_gives_a_much_narrower_band() {
    let e = |half: f64, f: Fn1| match Val::Line(Line::new(1.3, half, 0.0)).fn1(f).unwrap() {
        Val::Line(l) => l.e,
        Val::Still(_) => 0.0,
    };
    for f in [
        Fn1::Exp,
        Fn1::Ln,
        Fn1::Log10,
        Fn1::Sqrt,
        Fn1::Sin,
        Fn1::Cos,
        Fn1::Cosh,
    ] {
        assert!(e(1e-3, f) < 1e-5, "{f:?}");
        assert!(e(1e-4, f) < e(1e-3, f) / 50.0, "{f:?}");
    }
}

fn line_of(v: Result<Val, Stop>) -> Line {
    match v {
        Ok(Val::Line(l)) => l,
        other => panic!("no line: {other:?}"),
    }
}

#[test]
fn straight_functions_are_exact_up_to_rounding() {
    let (a, b) = (Line::new(5.0, 2.0, 0.25), Line::new(-3.0, 0.5, 0.125));
    let near = |got: Line, c: f64, s: f64, e: f64| {
        assert_eq!((got.c, got.s), (c, s));
        assert!(got.e >= e && got.e <= e + 1e-13, "{got:?}");
    };
    let (la, lb) = (Val::Line(a), Val::Line(b));
    near(line_of(Arith::add(la, lb)), 2.0, 2.5, 0.375);
    near(line_of(Arith::sub(la, lb)), 8.0, 1.5, 0.375);
    near(line_of(Arith::mul(la, Val::Still(-2.0))), -10.0, -4.0, 0.5);
    near(line_of(Arith::div(la, Val::Still(4.0))), 1.25, 0.5, 0.0625);
    assert_eq!(Arith::neg(la), Val::Line(Line::new(-5.0, -2.0, 0.25)));
    // Nothing is added, so nothing is rounded.
    assert_eq!(Arith::add(la, Val::Still(0.0)), Ok(la));
    assert_eq!(la.powi(1), Ok(la));
    assert_eq!(la.powi(0), Ok(Val::Still(1.0)));
}

#[test]
fn what_is_never_negative_has_no_negative_band() {
    let mut rng = Rng(7);
    for _ in 0..3000 {
        let x = Val::Line(rng.line(-10, 7));
        let size = x.fn1(Fn1::Abs).unwrap();
        let mut all = vec![
            size,
            Arith::mul(size, size).unwrap(),
            Arith::add(size, size).unwrap(),
        ];
        all.extend([2, 4, 16].map(|n| x.powi(n).unwrap()));
        all.push(x.pow(Val::Still(20.0)).unwrap());
        all.push(x.fn1(Fn1::Exp).unwrap());
        all.push(size.fn1(Fn1::Sqrt).unwrap());
        for v in all {
            assert!(ends(v).0 >= 0.0, "{x:?} gives {v:?}");
        }
    }
}

fn same(plain: Result<f64, Stop>, val: Result<Val, Stop>, what: &str) {
    match (plain, val) {
        (Ok(a), Ok(Val::Still(b))) => assert_eq!(a.to_bits(), b.to_bits(), "{what}"),
        (Err(a), Err(b)) => assert_eq!(a, b, "{what}"),
        other => panic!("{what}: {other:?}"),
    }
}

#[test]
fn numbers_that_stand_still_are_plain_numbers_to_the_bit() {
    let mut rng = Rng(8);
    let special = [
        0.0, -0.0, 1.0, -1.0, 0.5, 2.0, 1e308, -1e308, 5e-324, 1e-300,
    ];
    let mut number = |i: i32| match i % 4 {
        0 => rng.pick(&special),
        1 => f64::from_bits(rng.bits()),
        _ => rng.line(-8, 8).c,
    };
    for i in 0..6000 {
        let (a, b) = (number(i), number(i / 4));
        if !a.is_finite() || !b.is_finite() {
            continue;
        }
        let (va, vb) = (Val::of(a), Val::of(b));
        let what = format!("{a:e} {b:e}");
        for (name, band, plain, _) in TWO {
            same(plain(a, b), band(va, vb), &format!("{name} {what}"));
        }
        same(a.pow(b), va.pow(vb), &what);
        same(Arith::atan2(a, b), Arith::atan2(va, vb), &what);
        same(Ok(-a), Ok(Arith::neg(va)), &what);
        for (name, f) in Fn1::ALL {
            same(a.fn1(f), va.fn1(f), &format!("{name} {what}"));
        }
        for n in [-16, -3, -1, 0, 1, 2, 7, 16] {
            same(Arith::powi(a, n), va.powi(n), &what);
        }
        for op in [CmpOp::Lt, CmpOp::Le, CmpOp::Gt, CmpOp::Ge] {
            same(Arith::cmp(a, op, b), Arith::cmp(va, op, vb), &what);
        }
        assert_eq!(a.truth(), va.truth());
        let l = Limit { lo: -1.0, hi: 2.0 };
        assert_eq!(
            Arith::within(a, &l).map(Val::Still),
            va.within(&l),
            "{what}"
        );
    }
}

fn told(a: Line, op: CmpOp, b: Val) -> Result<bool, Stop> {
    Arith::cmp(Val::Line(a), op, b)?.truth()
}

#[test]
fn comparisons_at_the_edges() {
    let up = Line::new(0.5, 0.5, 0.0);
    let zero = Val::Still(0.0);
    assert_eq!(told(up, CmpOp::Ge, zero), Ok(true));
    assert_eq!(told(up, CmpOp::Lt, zero), Ok(false));
    assert_eq!(told(up, CmpOp::Gt, zero), Err(Stop::Unsure));
    assert_eq!(told(up, CmpOp::Le, zero), Err(Stop::Unsure));
    let down = Line::new(-0.5, 0.5, 0.0);
    assert_eq!(told(down, CmpOp::Le, zero), Ok(true));
    assert_eq!(told(down, CmpOp::Gt, zero), Ok(false));
    assert_eq!(told(down, CmpOp::Lt, zero), Err(Stop::Unsure));
    // Both move together: the bands overlap and still the answer is certain.
    let (low, high) = (Line::new(0.0, 100.0, 0.0), Line::new(1.0, 100.0, 0.0));
    assert_eq!(told(low, CmpOp::Lt, Val::Line(high)), Ok(true));
    assert_eq!(told(low, CmpOp::Ge, Val::Line(high)), Ok(false));
    assert_eq!(Arith::min(Val::Line(low), Val::Line(high)), Val::Line(low));
    assert_eq!(Arith::max(Val::Line(low), Val::Line(high)), Val::Line(high));
}

#[test]
fn and_or_know_what_an_unsure_part_cannot_change() {
    let x = Val::Line(Line::new(0.0, 1.0, 0.0));
    let unsure = Arith::cmp(x, CmpOp::Gt, Val::Still(0.0)).unwrap();
    assert_eq!(unsure, Val::Line(Line::new(0.5, 0.0, 0.5)));
    assert_eq!(unsure.truth(), Err(Stop::Unsure));
    let (yes, no) = (Val::Still(1.0), Val::Still(0.0));
    for (a, b) in [(no, unsure), (unsure, no)] {
        assert_eq!(Arith::min(a, b).truth(), Ok(false));
        assert_eq!(Arith::max(a, b).truth(), Err(Stop::Unsure));
    }
    for (a, b) in [(yes, unsure), (unsure, yes)] {
        assert_eq!(Arith::max(a, b).truth(), Ok(true));
        assert_eq!(Arith::min(a, b).truth(), Err(Stop::Unsure));
    }
    // The same through the interpreter: `x>0 and 1<0`.
    let ops = vec![
        Op::Arg(0),
        Op::Const(0.0),
        Op::Cmp(CmpOp::Gt),
        Op::Const(1.0),
        Op::Const(0.0),
        Op::Cmp(CmpOp::Lt),
        Op::Min,
    ];
    let code = Code::new(ops).unwrap();
    let v = run(&Library::default(), &code, &NoEnv, &[x], &mut Vec::new()).unwrap();
    assert_eq!(v.truth(), Ok(false));
}

#[test]
fn a_place_without_a_value_is_unsure_or_wholly_there() {
    let line = |c: f64, s: f64| Val::Line(Line::new(c, s, 0.0));
    let nowhere = |v: Result<Val, Stop>| assert!(matches!(v, Err(Stop::Math(_))), "{v:?}");
    let unsure = |v: Result<Val, Stop>| assert_eq!(v, Err(Stop::Unsure));
    unsure(line(0.0, 1.0).fn1(Fn1::Ln));
    nowhere(line(-3.0, 1.0).fn1(Fn1::Ln));
    unsure(line(0.0, 1.0).fn1(Fn1::Sqrt));
    nowhere(line(-3.0, 1.0).fn1(Fn1::Sqrt));
    unsure(line(1.0, 0.5).fn1(Fn1::Asin));
    unsure(line(0.0, 2.0).fn1(Fn1::Asin));
    nowhere(line(3.0, 1.0).fn1(Fn1::Acos));
    unsure(line(700.0, 50.0).fn1(Fn1::Exp));
    nowhere(line(900.0, 50.0).fn1(Fn1::Exp));
    // Both ends are too large, the middle is not.
    unsure(line(0.0, 1000.0).fn1(Fn1::Sinh));
    unsure(line(0.0, 1000.0).fn1(Fn1::Cosh));
    unsure(Arith::div(Val::Still(1.0), line(1.0, 1.0)));
    unsure(Arith::div(Val::Still(1.0), line(0.0, 1.0)));
    nowhere(Arith::div(line(1.0, 1.0), Val::Still(0.0)));
    unsure(line(1.0, 1.0).powi(-2));
    unsure(line(0.0, 1.0).powi(-2));
    unsure(line(0.0, 1.0).pow(Val::Still(1.5)));
    nowhere(line(-3.0, 1.0).pow(Val::Still(1.5)));
    unsure(line(1.0, 1.0).pow(line(1.0, 1.0)));
    // A square root and a power that stand on 0 have a value.
    assert!(line(1.0, 1.0).fn1(Fn1::Sqrt).is_ok());
    assert!(line(1.0, 1.0).pow(Val::Still(1.5)).is_ok());
    // A line that does not move is a number.
    assert_eq!(
        ends(line(2.0, 0.0).fn1(Fn1::Tan).unwrap()).0,
        math::tan(2.0)
    );
}

#[test]
fn a_line_that_is_not_finite_is_unsure() {
    let one = Val::Still(1.0);
    for bad in [
        Line::new(f64::NAN, 0.0, 0.0),
        Line::new(0.0, f64::NAN, 0.0),
        Line::new(0.0, 0.0, f64::NAN),
        Line::new(f64::INFINITY, 0.0, 0.0),
        Line::new(0.0, 0.0, f64::INFINITY),
        Line::new(1e308, 1e308, 0.0),
    ] {
        let v = Val::Line(bad);
        for (name, band, _, _) in TWO.into_iter().take(4) {
            assert_eq!(band(v, one), Err(Stop::Unsure), "{name} {bad:?}");
            assert_eq!(band(one, v), Err(Stop::Unsure), "{name} {bad:?}");
        }
        for (name, f) in Fn1::ALL {
            assert_eq!(v.fn1(f), Err(Stop::Unsure), "{name} {bad:?}");
        }
        for r in [
            v.pow(one),
            one.pow(v),
            v.powi(2),
            Arith::atan2(v, one),
            Arith::atan2(one, v),
        ] {
            assert_eq!(r, Err(Stop::Unsure), "{bad:?}");
        }
        for r in [Arith::min(v, one), Arith::max(one, v), v] {
            assert_eq!(r.truth(), Err(Stop::Unsure), "{bad:?}");
            assert_eq!(Arith::add(r, one), Err(Stop::Unsure), "{bad:?}");
        }
        assert_eq!(told(bad, CmpOp::Lt, one), Err(Stop::Unsure), "{bad:?}");
        assert_eq!(v.within(&Limit { lo: 0.0, hi: 1.0 }), Err(None), "{bad:?}");
    }
    // Finite numbers, but not their product.
    let big = Val::Line(Line::new(1e200, 1e199, 0.0));
    assert_eq!(Arith::mul(big, big), Err(Stop::Unsure));
}

#[test]
fn the_range_of_an_input() {
    let l = Limit { lo: 1.0, hi: 4.0 };
    let line = |c: f64, s: f64| Val::Line(Line::new(c, s, 0.0));
    assert_eq!(line(2.0, 1.0).within(&l), Ok(line(2.0, 1.0)));
    assert_eq!(line(0.0, 0.5).within(&l), Err(Some(0.5)));
    assert_eq!(line(7.0, 1.0).within(&l), Err(Some(6.0)));
    assert_eq!(line(1.0, 0.5).within(&l), Err(None));
    assert_eq!(line(4.0, 0.5).within(&l), Err(None));
    assert_eq!(line(3.0, 9.0).within(&l), Err(None));
    // A hair above is let through, a hair below is the limit.
    let hair = 1e-10;
    assert_eq!(line(4.0, hair).within(&l), Ok(line(4.0, hair)));
    let (lo, hi) = ends(line(1.0, hair).within(&l).unwrap());
    assert!(
        lo <= 1.0 && lo > 1.0 - 1e-15 && hi >= 1.0 + hair && hi < 1.0 + 2.0 * hair,
        "{lo} {hi}"
    );
    let open = Limit {
        lo: f64::NEG_INFINITY,
        hi: f64::INFINITY,
    };
    assert_eq!(line(0.0, 1e300).within(&open), Ok(line(0.0, 1e300)));
}
