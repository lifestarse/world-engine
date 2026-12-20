//! Hot-loop counter-based draws (s04 A.2): one keyed hash per stream-year through we-core, then a
//! three-multiply mixer addressed by (entity, channel). No draw depends on iteration order.

use we_core::id::WorldSeed;
use we_core::rng::{Domain, KeyPart, Stream};

const C1: u64 = 0x9E37_79B9_7F4A_7C15;
const C2: u64 = 0xC2B2_AE3D_27D4_EB4F;
const C3: u64 = 0xFF51_AFD7_ED55_8CCD;

/// mix(k, e, i) of s04 A.2 (wrapping u64 arithmetic).
#[inline]
pub fn mix(k: u64, e: u64, i: u64) -> u64 {
    let mut x = k ^ (e.wrapping_mul(C1).wrapping_add(i.wrapping_mul(C2)));
    x = (x ^ (x >> 29)).wrapping_mul(C3);
    x = (x ^ (x >> 32)).wrapping_mul(C2);
    x ^ (x >> 29)
}

/// Uniform \[0, 1).
#[inline]
pub fn unit(k: u64, e: u64, i: u64) -> f64 {
    (mix(k, e, i) >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
}

/// Integer draw (mix >> 8) % m (m = 0 treated as 1).
#[inline]
pub fn pick(k: u64, e: u64, i: u64, m: u64) -> u64 {
    (mix(k, e, i) >> 8) % m.max(1)
}

/// Standard normal deviate from one addressed uniform.
#[inline]
pub fn normal(k: u64, e: u64, i: u64) -> f64 {
    let u = ((mix(k, e, i) >> 12) as f64 + 0.5) * (1.0 / 4_503_599_627_370_496.0);
    we_core::math::norm_inv(u)
}

/// A 64-bit stream key from the we-core keyed hash (replaces Python h64).
pub fn key(seed: u64, domain: Domain, part: impl KeyPart) -> u64 {
    Stream::root(WorldSeed(seed)).domain(domain).sub(part).u64_at(0)
}

/// A keyed uniform (cold paths).
pub fn u(seed: u64, domain: Domain, part: impl KeyPart) -> f64 {
    Stream::root(WorldSeed(seed)).domain(domain).unit(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_is_addressed_and_uniform() {
        let k = key(7, Domain("society.test"), (1i64, "demo"));
        assert_eq!(k, key(7, Domain("society.test"), (1i64, "demo")));
        assert_ne!(k, key(7, Domain("society.test"), (2i64, "demo")));
        let mut sum = 0.0;
        let n = 20_000u64;
        for e in 0..n {
            let x = unit(k, e, 3);
            assert!((0.0..1.0).contains(&x));
            sum += x;
            assert!(pick(k, e, 1, 7) < 7);
        }
        assert!((sum / n as f64 - 0.5).abs() < 0.01);
        assert_ne!(mix(k, 1, 2), mix(k, 2, 1));
        let z: f64 = (0..n).map(|e| normal(k, e, 5)).sum::<f64>() / n as f64;
        assert!(z.abs() < 0.03);
    }
}
