//! Numbers that move inside a stretch of a step: with them a condition is proved, not sampled (class `Ln` of
//! kernel.py, from `class Ln` to `LENV`).
use super::code::{CmpOp, Fn1};
use super::run::{Arith, Stop};
use crate::formula::Limit;
use we_core::math;

/// \[NEW\] How far a computed number may lie from the true one, in units of f64::EPSILON of the largest number
/// that took part. It covers a few rounded operations and a function of libm (off by a unit or two).
const ULPS: f64 = 8.0;
/// \[NEW\] The same for results so small that f64 loses digits: an absolute error.
const TINY: f64 = 4.0 * f64::MIN_POSITIVE;
/// \[NEW\] A band with a slope may be this many times as wide as the flat one before the flat one is taken.
const WORTH_A_SLOPE: f64 = 1.5;

/// All values `c + s*x + d` with x in -1..1 and |d| <= e: middle, slope over half the stretch, error band.
///
/// **The one law of this file: the true value never lies outside the band.** The prototype leaves out the
/// rounding of f64; here every operation widens `e` by its rounding (a few units in the last place of the
/// largest number that took part), and by enough that [`Line::lo`] and [`Line::hi`], rounded too, stay outside.
/// Who makes a line owes it the same: every value must lie from `lo()` to `hi()`.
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
    /// The largest number in it, or more.
    fn size(self) -> f64 {
        self.c.abs() + self.r()
    }
    /// Can it be worked with? False if anything about it is not finite.
    fn sound(self) -> bool {
        self.s.is_finite() && self.e >= 0.0 && self.lo().is_finite() && self.hi().is_finite()
    }
    fn resting(c: f64) -> Line {
        Line::new(c, 0.0, 0.0)
    }
    fn negated(self) -> Line {
        Line::new(-self.c, -self.s, self.e)
    }
    /// The line if it is sound; else nothing can be said.
    fn checked(self) -> Result<Val, Stop> {
        if self.sound() {
            Ok(Val::Line(self))
        } else {
            Err(Stop::Unsure)
        }
    }
}

/// The band of a comparison that is not certain.
const PERHAPS: Line = Line {
    c: 0.5,
    s: 0.0,
    e: 0.5,
};

/// A line widened by the rounding of numbers as large as `size`.
fn rounded(c: f64, s: f64, e: f64, size: f64, ulps: f64) -> Line {
    let all = size + c.abs() + s.abs() + e;
    Line::new(c, s, e + ulps * f64::EPSILON * all)
}

/// A sure upper bound of a computed one.
fn up(x: f64, ulps: f64) -> f64 {
    x + ulps * f64::EPSILON * x.abs() + TINY
}

/// A sure lower bound of a computed one. What is never negative stays so.
fn down(x: f64, ulps: f64) -> f64 {
    let y = x - ulps * f64::EPSILON * x.abs() - TINY;
    if x >= 0.0 {
        y.max(0.0)
    } else {
        y
    }
}

/// The band from `lo` to `hi` without a slope. From 0 upwards (or downwards) it does not cross 0.
fn span(lo: f64, hi: f64) -> Line {
    let c = lo / 2.0 + hi / 2.0;
    let e = (c - lo).max(hi - c);
    if c - e <= lo && c + e >= hi {
        return Line::new(c, 0.0, e);
    }
    let wide = e + ULPS * f64::EPSILON * (c.abs() + e) + TINY;
    let one_sided = (lo >= 0.0 || hi <= 0.0) && c.abs() >= f64::MIN_POSITIVE;
    Line::new(c, 0.0, if one_sided { wide.min(c.abs()) } else { wide })
}

/// The line, or the flat band if all values are known to be from `low` (0 or more) to `high` and the line would go
/// below 0: a root or a quotient after it could then not be told.
fn not_below(line: Line, low: f64, high: f64) -> Result<Val, Stop> {
    if low >= 0.0 && !(line.lo() >= 0.0) {
        span(down(low, ULPS), up(high, ULPS)).checked()
    } else {
        line.checked()
    }
}

fn plus(a: Line, b: Line) -> Line {
    rounded(a.c + b.c, a.s + b.s, a.e + b.e, a.size() + b.size(), ULPS)
}

fn times(a: Line, b: Line) -> Result<Val, Stop> {
    let e = a.c.abs() * b.e + b.c.abs() * a.e + a.s.abs() * b.r() + a.e * b.r();
    let line = rounded(
        a.c * b.c,
        a.c * b.s + b.c * a.s,
        e + TINY,
        a.size() * b.size(),
        ULPS,
    );
    if a.lo() >= 0.0 && b.lo() >= 0.0 {
        not_below(line, a.lo() * b.lo(), a.hi() * b.hi())
    } else {
        line.checked()
    }
}

/// Is every value of `a` below the value of `b` at the same instant? The difference knows that both move together.
fn below(a: Line, b: Line) -> bool {
    a.hi() < b.lo() || plus(a, b.negated()).hi() < 0.0
}

/// As [`below`], or equal.
fn not_above(a: Line, b: Line) -> bool {
    a.hi() <= b.lo() || plus(a, b.negated()).hi() <= 0.0
}

/// The values at both ends. If both have none and the stretch lies on one side of 0, no place in it has one: each
/// function of the language that fails at two places of one sign fails between them.
fn ends(x: Line, f: impl Fn(f64) -> Result<f64, Stop>) -> Result<(f64, f64), Stop> {
    match (f(x.lo()), f(x.hi())) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(none), Err(_)) if x.lo() >= 0.0 || x.hi() <= 0.0 => Err(none),
        _ => Err(Stop::Unsure),
    }
}

/// A function that only rises or only falls (`lstep`).
fn one_way(x: Line, f: impl Fn(f64) -> Result<f64, Stop>) -> Result<Val, Stop> {
    let (a, b) = ends(x, f)?;
    span(down(a.min(b), ULPS), up(a.max(b), ULPS)).checked()
}

/// A function `f` that is curved to one side only on the stretch (`uni`): the largest error of the tangent lies at
/// an end. `slope` gets a place and the value there. `least` is the smallest value if it does not lie at an end.
/// The flat band is taken if the tangent is no better, has no finite slope, or goes below 0 where `f` does not.
fn curved(
    x: Line,
    ulps: f64,
    least: Option<f64>,
    f: impl Fn(f64) -> Result<f64, Stop>,
    slope: impl Fn(f64, f64) -> f64,
) -> Result<Val, Stop> {
    let (a, b) = ends(x, &f)?;
    let low = least.map_or(a.min(b), |l| l.min(a).min(b));
    let high = a.max(b);
    let m = f(x.c)?;
    let k = slope(x.c, m);
    let (left, right) = (x.lo() - x.c, x.hi() - x.c);
    let bend = (a - m - k * left).abs().max((b - m - k * right).abs());
    let size = a.abs() + b.abs() + m.abs() + k.abs() * right.max(-left);
    let line = rounded(m, k * x.s, k.abs() * x.e + bend + TINY, size, ulps);
    let worth = k.abs() * x.r() + bend <= WORTH_A_SLOPE * (high / 2.0 - low / 2.0);
    if line.sound() && worth && !(low >= 0.0 && line.lo() < 0.0) {
        Ok(Val::Line(line))
    } else {
        span(down(low, ulps), up(high, ulps)).checked()
    }
}

/// `f(x) = x^p`. Only whole powers have values on both sides of 0 (else an end fails); there the even ones turn at 0
/// and the odd ones change the side they curve to.
fn power(x: Line, p: f64, ulps: f64, f: impl Fn(f64) -> Result<f64, Stop>) -> Result<Val, Stop> {
    if !(x.lo() < 0.0 && x.hi() > 0.0) {
        return curved(x, ulps, None, f, |v, m| p * m / v);
    }
    if p < 0.0 {
        return Err(Stop::Unsure);
    }
    let (a, b) = ends(x, f)?;
    let even = math::floor(p / 2.0) * 2.0 == p;
    let low = if even { 0.0 } else { down(a, ulps) };
    span(low, up(a.max(b), ulps)).checked()
}

/// Sine and cosine (`lwave`): `m` and `k` are value and slope in the middle; no wave bends by more than r^2/2.
fn wave(x: Line, m: f64, k: f64) -> Result<Val, Stop> {
    let far = (x.hi() - x.c).max(x.c - x.lo());
    let bend = far * far / 2.0;
    let reach = k.abs() * far;
    if !(reach + bend < 1.0) {
        return Ok(Val::Line(Line::new(0.0, 0.0, 1.0)));
    }
    rounded(
        m,
        k * x.s,
        k.abs() * x.e + bend + TINY,
        m.abs() + reach,
        ULPS,
    )
    .checked()
}

/// What the second interpreter works on: a number that stands still, or a line. Two that stand still are worked
/// out exactly as [`f64`] does it, to the same bit.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Val {
    Still(f64),
    Line(Line),
}

impl Val {
    /// As a line that can be worked with.
    fn line(self) -> Result<Line, Stop> {
        let l = match self {
            Val::Still(x) => Line::resting(x),
            Val::Line(l) => l,
        };
        if l.sound() {
            Ok(l)
        } else {
            Err(Stop::Unsure)
        }
    }
    /// The number, if it does not move.
    fn at_rest(self) -> Option<f64> {
        match self {
            Val::Still(x) => Some(x),
            Val::Line(l) => (l.s == 0.0 && l.e == 0.0 && l.c.is_finite()).then_some(l.c),
        }
    }
    /// `f` of two numbers that do not move, else None. A line that rests stays a line: the sign of its zero is not
    /// known, and [`Arith::atan2`] must see that.
    fn both(self, o: Val, f: impl Fn(f64, f64) -> Result<f64, Stop>) -> Option<Result<Val, Stop>> {
        match (self, o) {
            (Val::Still(a), Val::Still(b)) => Some(f(a, b).map(Val::Still)),
            _ => {
                let v = f(self.at_rest()?, o.at_rest()?);
                Some(v.map(|v| Val::Line(Line::resting(v))))
            }
        }
    }
    /// The smaller or the larger of two (`lpick`).
    fn pick(self, o: Val, larger: bool) -> Val {
        let (Ok(a), Ok(b)) = (self.line(), o.line()) else {
            // Nothing is known; no operation takes this band for an answer.
            return Val::Line(Line::new(0.0, 0.0, f64::INFINITY));
        };
        if not_above(a, b) {
            return if larger { o } else { self };
        }
        if not_above(b, a) {
            return if larger { self } else { o };
        }
        Val::Line(if larger {
            span(a.lo().max(b.lo()), a.hi().max(b.hi()))
        } else {
            span(a.lo().min(b.lo()), a.hi().min(b.hi()))
        })
    }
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
        if let Some(v) = self.both(o, <f64 as Arith>::add) {
            return v;
        }
        let (a, b) = (self.line()?, o.line()?);
        if b.size() == 0.0 {
            return Ok(self);
        }
        if a.size() == 0.0 {
            return Ok(o);
        }
        not_below(plus(a, b), a.lo() + b.lo(), a.hi() + b.hi())
    }
    fn sub(self, o: Val) -> Result<Val, Stop> {
        match self.both(o, <f64 as Arith>::sub) {
            Some(v) => v,
            None => Arith::add(self, Arith::neg(o)),
        }
    }
    fn mul(self, o: Val) -> Result<Val, Stop> {
        if let Some(v) = self.both(o, <f64 as Arith>::mul) {
            return v;
        }
        let (a, b) = (self.line()?, o.line()?);
        if a.size() == 0.0 || b.size() == 0.0 {
            return Ok(Val::Line(Line::resting(0.0)));
        }
        times(a, b)
    }
    fn div(self, o: Val) -> Result<Val, Stop> {
        if let Some(v) = self.both(o, <f64 as Arith>::div) {
            return v;
        }
        let (a, b) = (self.line()?, o.line()?);
        let inverse = |v: f64| <f64 as Arith>::div(1.0, v);
        let Some(d) = o.at_rest() else {
            let one_over = power(b, -1.0, ULPS, inverse)?;
            return Arith::mul(self, one_over);
        };
        if d == 0.0 {
            return inverse(d).map(Val::Still);
        }
        let k = d.abs();
        let line = rounded(a.c / d, a.s / d, a.e / k + TINY, a.size() / k, ULPS);
        if d > 0.0 {
            not_below(line, a.lo() / d, a.hi() / d)
        } else {
            not_below(line, a.hi() / d, a.lo() / d)
        }
    }
    fn pow(self, o: Val) -> Result<Val, Stop> {
        if let Some(v) = self.both(o, <f64 as Arith>::pow) {
            return v;
        }
        let x = self.line()?;
        let Some(p) = o.at_rest() else {
            // The exponent moves: a^b = exp(b ln a), for a base that is surely above 0.
            o.line()?;
            if !(x.lo() > 0.0) {
                return Err(Stop::Unsure);
            }
            let ln = Arith::fn1(self, Fn1::Ln)?;
            return Arith::fn1(Arith::mul(o, ln)?, Fn1::Exp);
        };
        o.line()?;
        let f = |v: f64| <f64 as Arith>::pow(v, p);
        if p == 0.0 {
            f(x.c).map(Val::Still)
        } else if p == 1.0 {
            Ok(self)
        } else {
            power(x, p, ULPS, f)
        }
    }
    fn powi(self, n: i8) -> Result<Val, Stop> {
        let f = |v: f64| <f64 as Arith>::powi(v, n);
        if let Val::Still(v) = self {
            return f(v).map(Val::Still);
        }
        let x = self.line()?;
        let p = f64::from(n);
        match n {
            0 => f(x.c).map(Val::Still),
            1 => Ok(self),
            // Each of the multiplications rounds.
            _ => power(x, p, ULPS + p.abs(), f),
        }
    }
    fn neg(self) -> Val {
        match self {
            Val::Still(x) => Val::Still(-x),
            Val::Line(l) => Val::Line(l.negated()),
        }
    }
    fn fn1(self, f: Fn1) -> Result<Val, Stop> {
        let at = |v: f64| <f64 as Arith>::fn1(v, f);
        if let Val::Still(v) = self {
            return at(v).map(Val::Still);
        }
        let x = self.line()?;
        if let Some(v) = self.at_rest() {
            return at(v).map(|v| Val::Line(Line::resting(v)));
        }
        let crosses_0 = x.lo() < 0.0 && x.hi() > 0.0;
        match f {
            Fn1::Exp => curved(x, ULPS, None, at, |_, m| m),
            Fn1::Ln => curved(x, ULPS, None, at, |v, _| 1.0 / v),
            Fn1::Log10 => curved(x, ULPS, None, at, |v, _| {
                1.0 / (v * std::f64::consts::LN_10)
            }),
            Fn1::Sqrt => curved(x, ULPS, None, at, |_, m| 0.5 / m),
            Fn1::Cosh => curved(x, ULPS, crosses_0.then_some(1.0), at, |v, _| math::sinh(v)),
            Fn1::Sin => wave(x, at(x.c)?, math::cos(x.c)),
            Fn1::Cos => wave(x, at(x.c)?, -math::sin(x.c)),
            Fn1::Cbrt | Fn1::Asin | Fn1::Acos | Fn1::Atan | Fn1::Sinh | Fn1::Tanh | Fn1::Erf => {
                one_way(x, at)
            }
            Fn1::Tan | Fn1::Gamma => Err(Stop::Unsure),
            Fn1::Abs => Ok(if x.lo() >= 0.0 {
                self
            } else if x.hi() <= 0.0 {
                Arith::neg(self)
            } else {
                Val::Line(span(0.0, x.hi().max(-x.lo())))
            }),
            Fn1::Floor => span(at(x.lo())?, at(x.hi())?).checked(),
        }
    }
    fn min(self, o: Val) -> Val {
        match (self, o) {
            (Val::Still(a), Val::Still(b)) => Val::Still(Arith::min(a, b)),
            _ => self.pick(o, false),
        }
    }
    fn max(self, o: Val) -> Val {
        match (self, o) {
            (Val::Still(a), Val::Still(b)) => Val::Still(Arith::max(a, b)),
            _ => self.pick(o, true),
        }
    }
    fn atan2(self, x: Val) -> Result<Val, Stop> {
        let f = <f64 as Arith>::atan2;
        if let (Val::Still(y), Val::Still(x)) = (self, x) {
            return f(y, x).map(Val::Still);
        }
        let (y, x) = (self.line()?, x.line()?);
        // The angle jumps by a whole turn there, and at 0, 0 it has no direction.
        if x.lo() <= 0.0 && y.lo() <= 0.0 && y.hi() >= 0.0 {
            return Err(Stop::Unsure);
        }
        // Along each side of the rectangle the angle only rises or only falls: its ends lie at corners.
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for b in [y.lo(), y.hi()] {
            for a in [x.lo(), x.hi()] {
                let v = f(b, a)?;
                low = low.min(v);
                high = high.max(v);
            }
        }
        span(down(low, ULPS), up(high, ULPS)).checked()
    }
    fn cmp(self, op: CmpOp, o: Val) -> Result<Val, Stop> {
        if let (Val::Still(a), Val::Still(b)) = (self, o) {
            return Arith::cmp(a, op, b).map(Val::Still);
        }
        let (Ok(x), Ok(y)) = (self.line(), o.line()) else {
            return Ok(Val::Line(PERHAPS));
        };
        let (yes, no) = match op {
            CmpOp::Lt => (below(x, y), not_above(y, x)),
            CmpOp::Le => (not_above(x, y), below(y, x)),
            CmpOp::Gt => (below(y, x), not_above(x, y)),
            CmpOp::Ge => (not_above(y, x), below(x, y)),
        };
        Ok(if yes {
            Val::Still(1.0)
        } else if no {
            Val::Still(0.0)
        } else {
            Val::Line(PERHAPS)
        })
    }
    fn truth(self) -> Result<bool, Stop> {
        if let Val::Still(x) = self {
            return Arith::truth(x);
        }
        let x = self.line()?;
        if x.lo() > 0.0 {
            Ok(true)
        } else if x.hi() <= 0.0 {
            Ok(false)
        } else {
            Err(Stop::Unsure)
        }
    }
    /// A line that reaches a hair below the range is the flat band from the limit on, because there each value is
    /// replaced by the limit.
    fn within(self, l: &Limit) -> Result<Val, Option<f64>> {
        let x = match self {
            Val::Still(v) => return Arith::within(v, l).map(Val::Still),
            Val::Line(x) => x,
        };
        if !x.sound() {
            return Err(None);
        }
        let (a, b) = (x.lo(), x.hi());
        match (Arith::within(a, l), Arith::within(b, l)) {
            (Ok(low), Ok(_)) if low == a => Ok(self),
            (Ok(low), Ok(high)) => Ok(Val::Line(span(low, high))),
            (Err(_), Err(_)) if b < l.lo => Err(Some(b)),
            (Err(_), Err(_)) if a > l.hi => Err(Some(a)),
            _ => Err(None),
        }
    }
}
