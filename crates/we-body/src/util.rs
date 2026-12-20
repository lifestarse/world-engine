//! Helper conventions of s06 3.0: interpolation, clamping, unions of fractions and keyed draws.

use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::{Domain, KeyPart, Stream};

/// Domain of the body-generation draws (profile, population, fauna).
pub const GEN_DOMAIN: Domain = Domain("body.gen");

/// Piecewise-linear interpolation over (x, y) nodes in ascending x; flat outside the ends (s06 3.0).
/// Delegates to the reference implementation of we-checks.
pub fn interp(table: &[(f64, f64)], x: f64) -> f64 {
    we_checks::body_ref::interp(table, x)
}

/// Interpolation over nodes in descending x (tables written hot to cold).
pub fn interp_desc(table: &[(f64, f64)], x: f64) -> f64 {
    let mut v: Vec<(f64, f64)> = table.to_vec();
    v.reverse();
    interp(&v, x)
}

/// clamp(x, lo, hi), NaN-safe (NaN gives lo).
pub fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
    if x.is_nan() {
        return lo;
    }
    math::clamp(x, lo, hi)
}

/// clamp(x, 0, 1).
pub fn clamp01(x: f64) -> f64 {
    clamp(x, 0.0, 1.0)
}

/// "union" of independent fractions: 1 - prod(1 - f_i).
pub fn union(fs: impl IntoIterator<Item = f64>) -> f64 {
    1.0 - fs.into_iter().fold(1.0, |acc, f| acc * (1.0 - clamp01(f)))
}

/// Linear ramp: y0 at x <= x0, y1 at x >= x1, linear between.
pub fn ramp(x: f64, x0: f64, x1: f64, y0: f64, y1: f64) -> f64 {
    if x1 == x0 {
        return if x < x0 { y0 } else { y1 };
    }
    let t = clamp01((x - x0) / (x1 - x0));
    y0 + (y1 - y0) * t
}

/// The generation stream of a world seed.
pub fn gen_stream(seed: WorldSeed) -> Stream {
    Stream::root(seed).domain(GEN_DOMAIN)
}

/// unit(seed, id, field): keyed uniform in [0, 1).
pub fn unit(seed: WorldSeed, id: impl KeyPart, field: &str) -> f64 {
    gen_stream(seed).sub(id).unit(field)
}

/// normal(seed, id, field): keyed standard normal (Box-Muller of two keyed uniforms in we-core).
pub fn normal(seed: WorldSeed, id: impl KeyPart, field: &str) -> f64 {
    gen_stream(seed).sub(id).normal(field)
}

/// Bisection for an increasing function: x in [lo, hi] with f(x) = 0 (iters halvings).
pub fn bisect_root(mut f: impl FnMut(f64) -> f64, mut lo: f64, mut hi: f64, iters: u32) -> f64 {
    let flo = f(lo);
    for _ in 0..iters {
        let mid = 0.5 * (lo + hi);
        let fm = f(mid);
        if (fm < 0.0) == (flo < 0.0) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// x with |a - b| <= 1e-9 * max(1, |a|, |b|) (math.isclose of the Python, rel 1e-9).
pub fn is_close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1e-300)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(interp(&[(0.0, 0.0), (10.0, 1.0)], 5.0), 0.5);
        assert_eq!(interp(&[(0.0, 0.0), (10.0, 1.0)], -5.0), 0.0);
        assert_eq!(interp_desc(&[(25.0, 1.0), (0.0, 0.3)], 30.0), 1.0);
        assert!((union([0.5, 0.5]) - 0.75).abs() < 1e-12);
        assert_eq!(ramp(5.0, 0.0, 10.0, 1.0, 0.0), 0.5);
        assert_eq!(clamp(f64::NAN, 0.0, 1.0), 0.0);
        let s = WorldSeed(7);
        assert_eq!(unit(s, 1u64, "a"), unit(s, 1u64, "a"));
        assert_ne!(unit(s, 1u64, "a"), unit(s, 2u64, "a"));
        let r = bisect_root(|x| x * x - 2.0, 0.0, 2.0, 60);
        assert!((r - 2f64.sqrt()).abs() < 1e-12);
    }
}
