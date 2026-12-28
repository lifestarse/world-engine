//! Deterministic f64 math (ARCHITECTURE.md 5.4).
//!
//! IEEE `+ - * / sqrt` are bit-reproducible on every supported target; every other transcendental
//! goes through this module, which wraps the pure-Rust `libm` port of musl. The std methods
//! (`f64::sin` ...) are listed under clippy `disallowed-methods` in the workspace. No FMA.
//! Solvers use fixed iteration counts so results never depend on a tolerance met early.

use crate::error::{InvalidInput, InvalidReason};

/// The exact libm release every transcendental goes through. Patch releases of libm are not
/// guaranteed bit-stable, so the dependency is pinned with `=` in we-core's Cargo.toml and this
/// string is part of `canon::Versions::engine`: a libm bump is a save-format change.
pub const LIBM_VERSION: &str = "0.2.16";
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const PI: f64 = core::f64::consts::PI;
pub const TAU: f64 = core::f64::consts::TAU;
pub const SQRT_2: f64 = core::f64::consts::SQRT_2;
/// sqrt(2 pi).
pub const SQRT_2PI: f64 = 2.506_628_274_631_000_2;
pub const DEG_TO_RAD: f64 = PI / 180.0;
pub const RAD_TO_DEG: f64 = 180.0 / PI;

#[inline]
pub fn sin(x: f64) -> f64 {
    libm::sin(x)
}
#[inline]
pub fn cos(x: f64) -> f64 {
    libm::cos(x)
}
#[inline]
pub fn tan(x: f64) -> f64 {
    libm::tan(x)
}
#[inline]
pub fn asin(x: f64) -> f64 {
    libm::asin(x)
}
#[inline]
pub fn acos(x: f64) -> f64 {
    libm::acos(x)
}
#[inline]
pub fn atan(x: f64) -> f64 {
    libm::atan(x)
}
#[inline]
pub fn atan2(y: f64, x: f64) -> f64 {
    libm::atan2(y, x)
}
#[inline]
pub fn sinh(x: f64) -> f64 {
    libm::sinh(x)
}
#[inline]
pub fn cosh(x: f64) -> f64 {
    libm::cosh(x)
}
#[inline]
pub fn tanh(x: f64) -> f64 {
    libm::tanh(x)
}
#[inline]
pub fn asinh(x: f64) -> f64 {
    libm::asinh(x)
}
#[inline]
pub fn acosh(x: f64) -> f64 {
    libm::acosh(x)
}
#[inline]
pub fn atanh(x: f64) -> f64 {
    libm::atanh(x)
}
/// Exact IEEE rounding operations (no libm involved), re-exported so every crate has one path.
#[inline]
pub fn floor(x: f64) -> f64 {
    x.floor()
}
#[inline]
pub fn ceil(x: f64) -> f64 {
    x.ceil()
}
#[inline]
pub fn trunc(x: f64) -> f64 {
    x.trunc()
}
#[inline]
pub fn round(x: f64) -> f64 {
    x.round()
}
#[inline]
pub fn exp(x: f64) -> f64 {
    libm::exp(x)
}
#[inline]
pub fn exp_m1(x: f64) -> f64 {
    libm::expm1(x)
}
#[inline]
pub fn ln(x: f64) -> f64 {
    libm::log(x)
}
#[inline]
pub fn ln_1p(x: f64) -> f64 {
    libm::log1p(x)
}
#[inline]
pub fn log10(x: f64) -> f64 {
    libm::log10(x)
}
#[inline]
pub fn log2(x: f64) -> f64 {
    libm::log2(x)
}
#[inline]
pub fn powf(x: f64, y: f64) -> f64 {
    libm::pow(x, y)
}
#[inline]
pub fn cbrt(x: f64) -> f64 {
    libm::cbrt(x)
}
#[inline]
pub fn hypot(x: f64, y: f64) -> f64 {
    libm::hypot(x, y)
}
#[inline]
pub fn erf(x: f64) -> f64 {
    libm::erf(x)
}
#[inline]
pub fn erfc(x: f64) -> f64 {
    libm::erfc(x)
}
/// ln |Gamma(x)|.
#[inline]
pub fn ln_gamma(x: f64) -> f64 {
    libm::lgamma(x)
}
/// Gamma(x). A pole (0, -1, -2, ...) gives an infinite value or NaN.
#[inline]
pub fn gamma(x: f64) -> f64 {
    libm::tgamma(x)
}
/// Degrees to radians (one multiplication).
#[inline]
pub fn to_rad(deg: f64) -> f64 {
    deg * DEG_TO_RAD
}
/// Radians to degrees (one multiplication).
#[inline]
pub fn to_deg(rad: f64) -> f64 {
    rad * RAD_TO_DEG
}
/// Square root (IEEE, correctly rounded).
#[inline]
pub fn sqrt(x: f64) -> f64 {
    x.sqrt()
}

/// x^n by repeated squaring (exact sequence of multiplications; negative n gives 1 / x^|n|).
pub fn powi(x: f64, n: i32) -> f64 {
    let mut e = n.unsigned_abs();
    let mut base = x;
    let mut acc = 1.0;
    while e > 0 {
        if e & 1 == 1 {
            acc *= base;
        }
        base *= base;
        e >>= 1;
    }
    if n < 0 {
        1.0 / acc
    } else {
        acc
    }
}

/// Standard normal CDF: `0.5 * erfc(-z / sqrt 2)`.
pub fn norm_cdf(z: f64) -> f64 {
    0.5 * erfc(-z / SQRT_2)
}

/// Inverse standard normal CDF: Acklam's rational approximation (rel. error 1.15e-9) refined by one
/// Halley step. p <= 0 gives -inf, p >= 1 gives +inf, NaN stays NaN.
#[allow(clippy::excessive_precision)] // Acklam's published coefficients, kept verbatim
pub fn norm_inv(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_690e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996,
        3.754_408_661_907_416,
    ];
    const P_LOW: f64 = 0.024_25;
    if p.is_nan() {
        return p;
    }
    if p <= 0.0 {
        return f64::NEG_INFINITY;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    let tail = |q: f64| {
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    };
    let x = if p < P_LOW {
        tail(sqrt(-2.0 * ln(p)))
    } else if p <= 1.0 - P_LOW {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        -tail(sqrt(-2.0 * ln_1p(-p)))
    };
    // One Halley step.
    let e = 0.5 * erfc(-x / SQRT_2) - p;
    let u = e * SQRT_2PI * exp(x * x / 2.0);
    let refined = x - u / (1.0 + x * u / 2.0);
    if refined.is_finite() {
        refined
    } else {
        x
    }
}

// ------------------------------------------------------------------------------- rounding, integers

/// Round to nearest, ties to even (the rounding of every "round" in the specs).
#[inline]
pub fn round_half_even(x: f64) -> f64 {
    x.round_ties_even()
}

/// The powers of ten `round_to` works with directly; each is exact.
const POW10: [f64; 10] = [1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9];

/// Round to `decimals` places, half-even on the exact decimal value of x (as Python's round).
/// Uses Rust's exact float formatting, which is correctly rounded with ties to even.
pub fn round_to(x: f64, decimals: u32) -> f64 {
    if !x.is_finite() || decimals > 340 {
        return x;
    }
    // Far enough from a tie the product decides the last digit, and the quotient of two exact numbers is the
    // nearest float to the decimal, as the parse gives.
    if let Some(p) = POW10.get(decimals as usize) {
        let y = x * p;
        if y.abs() < 1e12 && ((y - y.floor()) - 0.5).abs() > 1e-3 {
            let v = y.round_ties_even() / p;
            return if v == 0.0 { 0.0 } else { v };
        }
    }
    round_to_by_text(x, decimals)
}

/// `round_to` through the exact decimal text of x.
fn round_to_by_text(x: f64, decimals: u32) -> f64 {
    let s = format!("{:.*}", decimals as usize, x);
    let v: f64 = s.parse().unwrap_or(x);
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// Python `a // b` (floor division). Total: b == 0 gives 0, and the one overflowing case
/// `i64::MIN // -1` (= 2^63) saturates to `i64::MAX`. Never panics.
pub fn div_floor(a: i64, b: i64) -> i64 {
    if b == 0 {
        return 0;
    }
    if a == i64::MIN && b == -1 {
        return i64::MAX;
    }
    let q = a / b;
    let r = a % b;
    if r != 0 && ((r < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

/// `n / d` rounded to the nearest integer, ties to even, exact over the whole u64 range.
/// Panics if `d` is 0, like `/`: the caller checks a divisor that comes from input.
pub fn div_half_even(n: u64, d: u64) -> u64 {
    let q = n / d;
    let r = n % d;
    // Widened: the doubled remainder does not fit a u64 for a large d.
    let up = match (u128::from(r) * 2).cmp(&u128::from(d)) {
        core::cmp::Ordering::Greater => true,
        core::cmp::Ordering::Less => false,
        core::cmp::Ordering::Equal => q % 2 == 1,
    };
    q + u64::from(up)
}

/// [`div_half_even`] for a signed numerator: the rule is symmetric around 0. Panics if `den` is 0.
pub fn div_half_even_signed(num: i64, den: u64) -> i64 {
    let m = div_half_even(num.unsigned_abs(), den);
    if num < 0 {
        // m <= 2^63, so 0 - m always fits (2^63 only for i64::MIN / 1).
        0i64.wrapping_sub_unsigned(m)
    } else {
        // m <= num <= i64::MAX.
        m as i64
    }
}

/// Python `a % b` (sign of b). Total: b == 0 gives 0; `i64::MIN % -1` is 0. Never panics.
pub fn mod_floor(a: i64, b: i64) -> i64 {
    if b == 0 {
        return 0;
    }
    let r = a.wrapping_rem(b);
    if r != 0 && ((r < 0) != (b < 0)) {
        r + b
    } else {
        r
    }
}

/// Clamp; NaN maps to lo.
pub fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
    if x.is_nan() {
        return lo;
    }
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Hermite smoothstep of x between e0 and e1 (0 below, 1 above). e0 == e1 is a step at e0.
pub fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    if e0 == e1 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Degrees into [0, 360).
pub fn wrap_deg(x: f64) -> f64 {
    let r = x.rem_euclid(360.0);
    if r >= 360.0 {
        0.0
    } else {
        r
    }
}

/// Degrees into (-180, 180].
pub fn wrap_pm180(x: f64) -> f64 {
    let r = wrap_deg(x);
    if r > 180.0 {
        r - 360.0
    } else {
        r
    }
}

// --------------------------------------------------------------------------------------- validation

/// The value if finite, else `InvalidInput { field, NonFinite }`.
pub fn finite(x: f64, field: &'static str) -> Result<f64, InvalidInput> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(InvalidInput {
            field,
            reason: InvalidReason::NonFinite,
        })
    }
}

/// Finite and in [lo, hi].
pub fn in_range(x: f64, lo: f64, hi: f64, field: &'static str) -> Result<f64, InvalidInput> {
    let x = finite(x, field)?;
    if x < lo || x > hi {
        return Err(InvalidInput {
            field,
            reason: InvalidReason::OutOfRange { lo, hi, got: x },
        });
    }
    Ok(x)
}

/// Finite and in [0, 1].
pub fn share(x: f64, field: &'static str) -> Result<f64, InvalidInput> {
    in_range(x, 0.0, 1.0, field)
}

/// Total-order f64 for map keys and sorting; construction rejects NaN and maps -0.0 to 0.0.
#[derive(Copy, Clone, Debug)]
pub struct OrdF64(f64);

impl OrdF64 {
    pub fn new(x: f64) -> Option<OrdF64> {
        if x.is_nan() {
            None
        } else if x == 0.0 {
            Some(OrdF64(0.0))
        } else {
            Some(OrdF64(x))
        }
    }
    pub fn get(self) -> f64 {
        self.0
    }
}
impl PartialEq for OrdF64 {
    fn eq(&self, o: &Self) -> bool {
        self.0.to_bits() == o.0.to_bits()
    }
}
impl Eq for OrdF64 {}
impl PartialOrd for OrdF64 {
    fn partial_cmp(&self, o: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for OrdF64 {
    fn cmp(&self, o: &Self) -> core::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}
impl core::hash::Hash for OrdF64 {
    fn hash<H: core::hash::Hasher>(&self, h: &mut H) {
        self.0.to_bits().hash(h)
    }
}
impl Serialize for OrdF64 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(self.0)
    }
}
impl<'de> Deserialize<'de> for OrdF64 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let x = f64::deserialize(d)?;
        OrdF64::new(x).ok_or_else(|| serde::de::Error::custom("NaN is not an OrdF64"))
    }
}

// ----------------------------------------------------------------------------- sums, interpolation

/// Neumaier compensated sum (order-dependent like any float sum: iterate in a defined order).
pub fn sum_neumaier(xs: impl IntoIterator<Item = f64>) -> f64 {
    let mut sum = 0.0f64;
    let mut c = 0.0f64;
    for x in xs {
        let t = sum + x;
        if sum.abs() >= x.abs() {
            c += (sum - t) + x;
        } else {
            c += (x - t) + sum;
        }
        sum = t;
    }
    sum + c
}

/// Piecewise-linear interpolation over ascending xs, clamped at the ends.
/// \[NEW\] An empty table gives 0.0; tables of unequal length use the common prefix.
pub fn interp_linear(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    let n = xs.len().min(ys.len());
    if n == 0 {
        return 0.0;
    }
    if n == 1 || x <= xs[0] {
        return ys[0];
    }
    if x >= xs[n - 1] {
        return ys[n - 1];
    }
    let i = xs[..n]
        .partition_point(|&v| v <= x)
        .saturating_sub(1)
        .min(n - 2);
    let (x0, x1, y0, y1) = (xs[i], xs[i + 1], ys[i], ys[i + 1]);
    if x1 == x0 {
        return y0;
    }
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}

/// Linear interpolation in log-log space (power-law segments); falls back to linear if any
/// abscissa, ordinate or x is not positive.
pub fn interp_loglog(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    let n = xs.len().min(ys.len());
    if x <= 0.0 || xs[..n].iter().chain(ys[..n].iter()).any(|&v| !(v > 0.0)) {
        return interp_linear(xs, ys, x);
    }
    let lx: Vec<f64> = xs[..n].iter().map(|&v| ln(v)).collect();
    let ly: Vec<f64> = ys[..n].iter().map(|&v| ln(v)).collect();
    exp(interp_linear(&lx, &ly, ln(x)))
}

// ------------------------------------------------------------------------------------------ solvers

/// Bisection for a root of f in [lo, hi] with exactly `steps` halvings; returns the midpoint.
/// If f(lo) and f(hi) have the same sign the bracket still shrinks deterministically toward hi.
pub fn bisect(mut f: impl FnMut(f64) -> f64, lo: f64, hi: f64, steps: u32) -> f64 {
    let (mut a, mut b) = (lo, hi);
    let fa_neg = f(a) < 0.0;
    for _ in 0..steps {
        let m = 0.5 * (a + b);
        if (f(m) < 0.0) == fa_neg {
            a = m;
        } else {
            b = m;
        }
    }
    0.5 * (a + b)
}

/// Bisection on the geometric midpoint (lo, hi > 0): for roots spanning many orders of magnitude.
pub fn bisect_geometric(mut f: impl FnMut(f64) -> f64, lo: f64, hi: f64, steps: u32) -> f64 {
    if !(lo > 0.0 && hi > 0.0) {
        return bisect(f, lo, hi, steps);
    }
    let (mut a, mut b) = (lo, hi);
    let fa_neg = f(a) < 0.0;
    for _ in 0..steps {
        let m = sqrt(a * b);
        if (f(m) < 0.0) == fa_neg {
            a = m;
        } else {
            b = m;
        }
    }
    sqrt(a * b)
}

/// Golden-section minimisation on [lo, hi] with exactly `steps` steps. Returns (x, f(x)).
pub fn golden_min(mut f: impl FnMut(f64) -> f64, lo: f64, hi: f64, steps: u32) -> (f64, f64) {
    const INV_PHI: f64 = 0.618_033_988_749_894_9;
    let (mut a, mut b) = (lo, hi);
    let mut c = b - (b - a) * INV_PHI;
    let mut d = a + (b - a) * INV_PHI;
    let mut fc = f(c);
    let mut fd = f(d);
    for _ in 0..steps {
        if fc < fd {
            b = d;
            d = c;
            fd = fc;
            c = b - (b - a) * INV_PHI;
            fc = f(c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + (b - a) * INV_PHI;
            fd = f(d);
        }
    }
    let x = 0.5 * (a + b);
    let fx = f(x);
    (x, fx)
}

/// One classic Runge-Kutta 4 step of dy/dt = f(t, y).
pub fn rk4_step<const N: usize>(
    mut f: impl FnMut(f64, &[f64; N]) -> [f64; N],
    t: f64,
    y: &[f64; N],
    h: f64,
) -> [f64; N] {
    let add = |y: &[f64; N], k: &[f64; N], s: f64| {
        let mut out = *y;
        for i in 0..N {
            out[i] = y[i] + k[i] * s;
        }
        out
    };
    let k1 = f(t, y);
    let k2 = f(t + h / 2.0, &add(y, &k1, h / 2.0));
    let k3 = f(t + h / 2.0, &add(y, &k2, h / 2.0));
    let k4 = f(t + h, &add(y, &k3, h));
    let mut out = *y;
    for i in 0..N {
        out[i] = y[i] + h / 6.0 * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The short way of `round_to` gives the bits of the exact text, also near and on the ties.
    #[test]
    fn round_to_is_the_exact_text() {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        for i in 0..200_000u32 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let d = i % 10;
            let unit = (x >> 11) as f64 / (1u64 << 53) as f64;
            let wide = (unit - 0.5) * powi(10.0, (i % 14) as i32);
            let tie = ((x % 200_001) as f64 - 100_000.0 + 0.5) / powi(10.0, d as i32);
            for v in [wide, tie, tie.next_up(), tie.next_down()] {
                let (got, want) = (round_to(v, d), round_to_by_text(v, d));
                assert_eq!(
                    got.to_bits(),
                    want.to_bits(),
                    "{v:?} to {d}: {got:?} {want:?}"
                );
            }
        }
        assert_eq!(round_to(-0.2, 0).to_bits(), 0.0f64.to_bits());
    }

    /// Stored table of libm values: exact bit patterns, frozen with the pinned `libm = "=0.2.16"`
    /// (see `LIBM_VERSION`). libm is a pure-Rust port of musl, so these hold on every platform. The
    /// table includes hard arguments (huge sin/cos inputs, pow near 1, lgamma near poles and 1, 2).
    /// A change here is a save-format change: bump `FORMAT_VERSION` and `LIBM_VERSION` together.
    #[test]
    fn libm_wrappers_table() {
        let cases: &[(&str, f64, u64)] = &[
            ("sin", sin(1.0), 0x3feaed548f090cee),
            ("cos", cos(1.0), 0x3fe14a280fb5068c),
            ("tan", tan(0.5), 0x3fe17b4f5bf3474a),
            ("atan2", atan2(1.0, -1.0), 0x4002d97c7f3321d2),
            ("exp", exp(1.0), 0x4005bf0a8b14576a),
            ("ln", ln(10.0), 0x40026bb1bbb55516),
            ("log10", log10(1000.0), 0x4008000000000000),
            ("log2", log2(8.0), 0x4008000000000000),
            ("pow", powf(2.0, 0.5), 0x3ff6a09e667f3bcd),
            ("cbrt", cbrt(27.0), 0x4008000000000000),
            ("hypot", hypot(3.0, 4.0), 0x4014000000000000),
            ("erf", erf(0.5), 0x3fe0a7ef5c18edd2),
            ("erfc", erfc(0.5), 0x3fdeb02147ce245c),
            ("lgamma", ln_gamma(5.0), 0x40096ca77c922cf9),
            ("asin", asin(1.0), 0x3ff921fb54442d18),
            ("acos", acos(-1.0), 0x400921fb54442d18),
            ("tanh", tanh(0.5), 0x3fdd9353d7568af3),
            ("expm1", exp_m1(1e-10), 0x3ddb7cdfd9dda4e3),
            ("log1p", ln_1p(1e-10), 0x3ddb7cdfd9d1d693),
            ("atan", atan(0.7), 0x3fe38b112d7bd4ad),
            ("sinh", sinh(0.3), 0x3fd37d42af54b926),
            ("cosh", cosh(0.3), 0x3ff0b9b4e0b6ec4c),
            ("sin_big", sin(1e22), 0xbfeb453ab76bf397),
            ("cos_big", cos(1e22), 0x3fe0be2cef01c8f4),
            ("sin_huge", sin(1.0e300), 0xbfea2c16b010e385),
            (
                "cos_pi2",
                cos(core::f64::consts::FRAC_PI_2),
                0x3c91a62633145c07,
            ),
            ("sin_near_pi", sin(PI), 0x3ca1a62633145c07),
            (
                "tan_near_pi2",
                tan(core::f64::consts::FRAC_PI_2),
                0x434d02967c31cdb5,
            ),
            (
                "pow_near_1",
                powf(1.000_000_000_000_1, 1.0e15),
                0x48f1ce06091c0e91,
            ),
            (
                "pow_frac",
                powf(0.999_999_999_9, -3.5e9),
                0x3ff6b480378a1905,
            ),
            ("pow_big", powf(10.0, 300.5), 0x7e52e34f399a87bc),
            (
                "lgamma_pole_neg",
                ln_gamma(-2.000_000_001),
                0x403407b5d9ccd94d,
            ),
            ("lgamma_near0", ln_gamma(1.0e-300), 0x4085963447f87fb5),
            ("lgamma_near1", ln_gamma(1.000_000_01), 0xbe38ca8da01572ee),
            ("lgamma_near2", ln_gamma(2.000_000_01), 0x3e3228901c5036c0),
            ("lgamma_neg_half", ln_gamma(-0.5), 0x3ff43f89a3f0edd6),
            ("exp_big", exp(709.0), 0x7fdd422d2be5dc9b),
            ("exp_small", exp(-745.0), 0x0000000000000001),
            ("ln_tiny", ln(5e-324), 0xc0874385446d71c3),
            ("erfc_tail", erfc(26.0), 0x02a284bfe1cdea24),
            ("cbrt_neg", cbrt(-2.0), 0xbff428a2f98d728b),
            ("hypot_big", hypot(1e300, 1e300), 0x7e40e4d50f99b211),
            ("atan2_neg0", atan2(-0.0, -1.0), 0xc00921fb54442d18),
        ];
        for (name, got, want) in cases {
            assert_eq!(
                got.to_bits(),
                *want,
                "{name}: {got} (0x{:016x}) vs 0x{want:016x}",
                got.to_bits()
            );
        }
        // The decimal reference values of the original table still agree to the bit.
        assert_eq!(sin(1.0), 0.841_470_984_807_896_5);
        // exp(1) is one ulp above the correctly rounded E in this libm: frozen as is.
        assert_eq!(exp(1.0).to_bits(), core::f64::consts::E.to_bits() + 1);
        assert_eq!(powf(2.0, 0.5), SQRT_2);
        assert_eq!(asin(1.0), PI / 2.0);
    }

    #[test]
    fn gamma_is_the_factorial() {
        assert!((gamma(5.0) - 24.0).abs() < 1e-12);
        assert!((gamma(0.5) - sqrt(PI)).abs() < 1e-14);
        assert!((gamma(-0.5) + 2.0 * sqrt(PI)).abs() < 1e-13);
        assert!(!gamma(0.0).is_finite() && !gamma(-2.0).is_finite());
    }

    #[test]
    fn floor_division_is_total() {
        assert_eq!(div_floor(7, 2), 3);
        assert_eq!(div_floor(-7, 2), -4);
        assert_eq!(div_floor(7, -2), -4);
        assert_eq!(div_floor(-7, -2), 3);
        assert_eq!(div_floor(5, 0), 0);
        assert_eq!(
            div_floor(i64::MIN, -1),
            i64::MAX,
            "saturates instead of overflowing"
        );
        assert_eq!(div_floor(i64::MIN, 1), i64::MIN);
        assert_eq!(div_floor(i64::MAX, -1), -i64::MAX);
        assert_eq!(mod_floor(i64::MIN, -1), 0);
        assert_eq!(mod_floor(-7, 2), 1);
        assert_eq!(mod_floor(7, -2), -1);
        assert_eq!(mod_floor(i64::MIN, 7), i64::MIN.rem_euclid(7));
        assert_eq!(mod_floor(5, 0), 0);
    }

    #[test]
    fn norm_inv_and_cdf() {
        for &p in &[
            1e-12,
            1e-6,
            0.01,
            0.024,
            0.1,
            0.3,
            0.5,
            0.7,
            0.9,
            0.976,
            0.99,
            1.0 - 1e-6,
        ] {
            let z = norm_inv(p);
            assert!((norm_cdf(z) - p).abs() < 1e-13 * p.max(1e-3), "p={p} z={z}");
        }
        assert_eq!(norm_inv(0.5), 0.0);
        assert!((norm_inv(0.975) - 1.959_963_984_540_054).abs() < 1e-12);
        assert_eq!(norm_inv(0.0), f64::NEG_INFINITY);
        assert_eq!(norm_inv(1.0), f64::INFINITY);
    }

    #[test]
    fn integer_division_rounds_half_even() {
        for (n, d, want) in [
            (5, 2, 2),
            (7, 2, 4),
            (50, 20, 2),
            (70, 20, 4),
            (0, 3, 0),
            (1, 3, 0),
            (2, 3, 1),
        ] {
            assert_eq!(div_half_even(n, d), want, "{n}/{d}");
        }
        assert_eq!(div_half_even(u64::MAX, 1), u64::MAX);
        // The doubled remainder overflows a u64 here.
        assert_eq!(div_half_even(u64::MAX - 1, u64::MAX), 1);
        assert_eq!(div_half_even_signed(5, 2), 2);
        assert_eq!(div_half_even_signed(7, 2), 4);
        assert_eq!(div_half_even_signed(-5, 2), -2);
        assert_eq!(div_half_even_signed(-7, 2), -4);
        assert_eq!(div_half_even_signed(-2, 3), -1);
        assert_eq!(div_half_even_signed(i64::MIN, 1), i64::MIN);
        assert_eq!(div_half_even_signed(i64::MAX, 1), i64::MAX);
    }

    #[test]
    fn rounding() {
        assert_eq!(round_half_even(0.5), 0.0);
        assert_eq!(round_half_even(1.5), 2.0);
        assert_eq!(round_half_even(2.5), 2.0);
        assert_eq!(round_half_even(-2.5), -2.0);
        assert_eq!(round_to(0.125, 2), 0.12);
        assert_eq!(round_to(0.375, 2), 0.38);
        assert_eq!(round_to(2.675, 2), 2.67, "2.675 is below the tie in binary");
        assert_eq!(round_to(1.005, 2), 1.0);
        assert_eq!(round_to(-0.0001, 2), 0.0);
        assert_eq!(round_to(123.456, 0), 123.0);
        assert_eq!(div_floor(7, 2), 3);
        assert_eq!(div_floor(-7, 2), -4);
        assert_eq!(div_floor(7, -2), -4);
        assert_eq!(div_floor(-7, -2), 3);
        assert_eq!(div_floor(-6, 2), -3);
        assert_eq!(div_floor(1, 0), 0);
        assert_eq!(mod_floor(-7, 3), 2);
        assert_eq!(mod_floor(7, -3), -2);
        assert_eq!(powi(2.0, 10), 1024.0);
        assert_eq!(powi(2.0, -2), 0.25);
        assert_eq!(powi(5.0, 0), 1.0);
    }

    #[test]
    fn wrapping_and_clamps() {
        assert_eq!(wrap_deg(-90.0), 270.0);
        assert_eq!(wrap_deg(720.0), 0.0);
        assert_eq!(wrap_deg(-1e-20), 0.0);
        assert_eq!(wrap_pm180(180.0), 180.0);
        assert_eq!(wrap_pm180(-180.0), 180.0);
        assert_eq!(wrap_pm180(190.0), -170.0);
        assert_eq!(clamp(f64::NAN, 0.0, 1.0), 0.0);
        assert_eq!(smoothstep(0.0, 1.0, 0.5), 0.5);
        assert_eq!(smoothstep(1.0, 1.0, 0.5), 0.0);
        assert_eq!(lerp(2.0, 4.0, 0.25), 2.5);
    }

    #[test]
    fn validation() {
        assert!(finite(1.0, "x").is_ok());
        assert_eq!(
            finite(f64::NAN, "x").unwrap_err().reason,
            InvalidReason::NonFinite
        );
        assert!(share(1.0, "s").is_ok());
        assert!(share(1.5, "s").is_err());
        assert!(in_range(-0.1, 0.0, 1.0, "r").is_err());
    }

    #[test]
    fn ordf64() {
        assert!(OrdF64::new(f64::NAN).is_none());
        assert_eq!(OrdF64::new(-0.0), OrdF64::new(0.0));
        let mut v = [
            OrdF64::new(3.0).unwrap(),
            OrdF64::new(-1.0).unwrap(),
            OrdF64::new(2.0).unwrap(),
        ];
        v.sort();
        assert_eq!(
            v.iter().map(|x| x.get()).collect::<Vec<_>>(),
            vec![-1.0, 2.0, 3.0]
        );
        assert!(serde_json::from_str::<OrdF64>("1.5").is_ok());
    }

    #[test]
    fn sums_and_interp() {
        let xs = [1e16, 1.0, -1e16];
        assert_eq!(sum_neumaier(xs), 1.0);
        assert_eq!(interp_linear(&[0.0, 10.0], &[0.0, 100.0], 2.5), 25.0);
        assert_eq!(interp_linear(&[0.0, 10.0], &[0.0, 100.0], -1.0), 0.0);
        assert_eq!(interp_linear(&[0.0, 10.0], &[0.0, 100.0], 11.0), 100.0);
        assert_eq!(interp_linear(&[], &[], 1.0), 0.0);
        assert_eq!(interp_linear(&[0.0, 1.0, 2.0], &[0.0, 10.0, 0.0], 1.5), 5.0);
        let v = interp_loglog(&[1.0, 100.0], &[1.0, 10_000.0], 10.0);
        assert!((v - 100.0).abs() < 1e-9);
    }

    #[test]
    fn solvers() {
        let r = bisect(|x| x * x - 2.0, 0.0, 2.0, 60);
        assert!((r - SQRT_2).abs() < 1e-15);
        let r = bisect_geometric(|x| x - 1e-6, 1e-12, 1.0, 80);
        assert!((r - 1e-6).abs() < 1e-18);
        let (x, fx) = golden_min(|x| (x - 1.5) * (x - 1.5) + 2.0, 0.0, 4.0, 80);
        assert!((x - 1.5).abs() < 1e-7 && (fx - 2.0).abs() < 1e-12);
        // y' = y, y(0) = 1: 100 steps of 0.01 to t = 1.
        let mut y = [1.0];
        let mut t = 0.0;
        for _ in 0..100 {
            y = rk4_step(|_, y: &[f64; 1]| [y[0]], t, &y, 0.01);
            t += 0.01;
        }
        assert!((y[0] - core::f64::consts::E).abs() < 1e-9);
    }
}
