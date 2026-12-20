//! Small numeric helpers shared by stars and orbits: functions we-core::math does not wrap, built
//! only from its deterministic primitives, and a minimal complex type for secular theory.

use serde::{Deserialize, Serialize};
use we_core::math;

/// ln 2.
pub const LN_2: f64 = core::f64::consts::LN_2;
/// ln 10.
pub const LN_10: f64 = core::f64::consts::LN_10;

/// Inverse hyperbolic sine: the shared we-core wrapper (libm), re-exported for the old path.
pub use we_core::math::asinh;

/// `10^x`.
#[inline]
pub fn pow10(x: f64) -> f64 {
    math::powf(10.0, x)
}

/// Python's `bisect.bisect_right` over an ascending slice.
#[inline]
pub fn bisect_right(xs: &[f64], x: f64) -> usize {
    xs.partition_point(|&v| v <= x)
}

/// The largest f64 below a positive x (`math.nextafter(x, 0)`); 0 stays 0.
pub fn next_down_positive(x: f64) -> f64 {
    if x > 0.0 && x.is_finite() {
        f64::from_bits(x.to_bits() - 1)
    } else {
        x
    }
}

/// `fmod` into (-pi, pi] (p2 3.1).
pub fn wrap_pi(x: f64) -> f64 {
    let mut y = x % math::TAU;
    if y > math::PI {
        y -= math::TAU;
    } else if y <= -math::PI {
        y += math::TAU;
    }
    y
}

/// `fmod` into [0, 2 pi) (p2 3.1).
pub fn wrap_2pi(x: f64) -> f64 {
    let y = x % math::TAU;
    if y < 0.0 {
        let z = y + math::TAU;
        if z >= math::TAU {
            0.0
        } else {
            z
        }
    } else {
        y
    }
}

/// Degrees into [0, 360).
pub fn wrap_360(x: f64) -> f64 {
    let y = x % 360.0;
    if y < 0.0 {
        let z = y + 360.0;
        if z >= 360.0 {
            0.0
        } else {
            z
        }
    } else {
        y
    }
}

/// Round to `digits` significant digits (Python `float("%.*e" % (digits-1, x))`); 0 stays 0.
pub fn round_sig(x: f64, digits: u32) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let text = format!("{:.*e}", digits.saturating_sub(1) as usize, x);
    text.parse().unwrap_or(x)
}

/// 3-vector helpers.
pub mod v3 {
    pub type V3 = [f64; 3];
    #[inline]
    pub fn add(a: V3, b: V3) -> V3 {
        [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
    }
    #[inline]
    pub fn sub(a: V3, b: V3) -> V3 {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }
    #[inline]
    pub fn scale(a: V3, k: f64) -> V3 {
        [a[0] * k, a[1] * k, a[2] * k]
    }
    #[inline]
    pub fn dot(a: V3, b: V3) -> f64 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    #[inline]
    pub fn cross(a: V3, b: V3) -> V3 {
        [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
    }
    #[inline]
    pub fn norm(a: V3) -> f64 {
        dot(a, a).sqrt()
    }
}

/// A complex number (p2 2.4 `Complex64`): only what secular theory needs.
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub const ZERO: Complex = Complex { re: 0.0, im: 0.0 };
    pub fn new(re: f64, im: f64) -> Complex {
        Complex { re, im }
    }
    /// `r e^{i phi}`.
    pub fn from_polar(r: f64, phi: f64) -> Complex {
        Complex { re: r * math::cos(phi), im: r * math::sin(phi) }
    }
    /// `e^{i phi}`.
    pub fn cis(phi: f64) -> Complex {
        Complex::from_polar(1.0, phi)
    }
    pub fn abs(self) -> f64 {
        math::hypot(self.re, self.im)
    }
    pub fn arg(self) -> f64 {
        math::atan2(self.im, self.re)
    }
    pub fn scale(self, k: f64) -> Complex {
        Complex { re: self.re * k, im: self.im * k }
    }
    pub fn conj(self) -> Complex {
        Complex { re: self.re, im: -self.im }
    }
}

impl core::ops::Add for Complex {
    type Output = Complex;
    fn add(self, o: Complex) -> Complex {
        Complex { re: self.re + o.re, im: self.im + o.im }
    }
}
impl core::ops::Sub for Complex {
    type Output = Complex;
    fn sub(self, o: Complex) -> Complex {
        Complex { re: self.re - o.re, im: self.im - o.im }
    }
}
impl core::ops::Mul for Complex {
    type Output = Complex;
    fn mul(self, o: Complex) -> Complex {
        Complex { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }
}
impl core::ops::AddAssign for Complex {
    fn add_assign(&mut self, o: Complex) {
        self.re += o.re;
        self.im += o.im;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn asinh_matches_definition() {
        for &x in &[0.0, 1e-12, 1e-3, 0.5, 1.0, 3.0, 1e5, 1e9, -2.0] {
            let want = math::ln(x + math::sqrt(x * x + 1.0));
            let got = asinh(x);
            assert!((got - want).abs() <= 1e-12 * (1.0 + want.abs()), "{x}: {got} vs {want}");
        }
    }
    #[test]
    fn wraps() {
        assert!((wrap_pi(3.0 * math::PI) - math::PI).abs() < 1e-12);
        assert!(wrap_2pi(-1e-20) < math::TAU);
        assert_eq!(wrap_360(-0.0), 0.0);
        assert!((wrap_360(-10.0) - 350.0).abs() < 1e-12);
        assert_eq!(round_sig(4036.4, 2), 4000.0);
        assert_eq!(next_down_positive(1.0), 1.0 - f64::EPSILON / 2.0);
    }
}
