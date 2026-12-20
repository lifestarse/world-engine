//! Deterministic noise fields (p4 3.2): stationary random fields on (unit sphere x time), sums of
//! travelling plane waves with exact interval means, so means of adjacent intervals compose exactly.
//! The Python Mersenne Twister is not reproduced (p4 5): draws come from a keyed we-core stream.

use crate::astro::{dot, sinc};
use serde::{Deserialize, Serialize};
use we_core::math::{self, TAU};
use we_core::rng::{Domain, Stream};

/// RNG domain of the wave fields: `seed.domain(WAVES_DOMAIN).sub(name)`.
pub const WAVES_DOMAIN: Domain = Domain("sky.weather.waves");

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wave {
    pub k: [f64; 3],
    pub omega_rad_h: f64,
    pub phase: f64,
    pub amp: f64,
}

/// A field of unit variance, bounded by sqrt(2n).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Waves {
    pub items: Vec<Wave>,
}

/// ln I0(x): asymptotic for |x| > 12, else the power series (up to 59 terms).
pub fn ln_i0(x: f64) -> f64 {
    let x = x.abs();
    // [NEW] p4 uses the one-term asymptotic above 12 (a 5e-4 jump at the branch); here the series runs
    // to 30 and the asymptotic keeps three terms (error < 1e-7).
    if x > 30.0 {
        let y = 1.0 / x;
        return x - 0.5 * math::ln(TAU * x) + math::ln_1p(y / 8.0 + 9.0 * y * y / 128.0 + 225.0 * y * y * y / 3072.0);
    }
    let q = x * x / 4.0;
    let mut term = 1.0;
    let mut total = 1.0;
    for k in 1..200 {
        term *= q / (f64::from(k) * f64::from(k));
        total += term;
        if term < 1e-16 * total {
            break;
        }
    }
    math::ln(total)
}

impl Waves {
    /// n waves with wavenumbers in kappa and log-uniform periods in period_h (hours). Draw order per
    /// wave: z, azimuth, k, period, phase (p4 3.2).
    pub fn new(seed: Stream, name: &str, n: usize, kappa: (f64, f64), period_h: (f64, f64)) -> Waves {
        let mut rng = seed.domain(WAVES_DOMAIN).sub(name).seq();
        let amp = math::sqrt(2.0 / n as f64);
        let (lp0, lp1) = (math::ln(period_h.0), math::ln(period_h.1));
        let mut items = Vec::with_capacity(n);
        for _ in 0..n {
            let z = rng.range_f64(-1.0, 1.0);
            let a = rng.range_f64(0.0, TAU);
            let k = rng.range_f64(kappa.0, kappa.1);
            let per = math::exp(rng.range_f64(lp0, lp1));
            let phase = rng.range_f64(0.0, TAU);
            let q = math::sqrt((1.0 - z * z).max(0.0));
            items.push(Wave {
                k: [k * q * math::cos(a), k * q * math::sin(a), k * z],
                omega_rad_h: TAU / per,
                phase,
                amp,
            });
        }
        Waves { items }
    }

    /// Field value at unit vector x and hour t.
    pub fn value(&self, x: [f64; 3], t: f64) -> f64 {
        self.items.iter().map(|w| w.amp * math::cos(dot(w.k, x) + w.phase - w.omega_rad_h * t)).sum()
    }

    /// Exact mean over [t0, t1).
    pub fn mean(&self, x: [f64; 3], t0: f64, t1: f64) -> f64 {
        let mid = 0.5 * (t0 + t1);
        let half = 0.5 * (t1 - t0);
        self.items
            .iter()
            .map(|w| w.amp * sinc(w.omega_rad_h * half) * math::cos(dot(w.k, x) + w.phase - w.omega_rad_h * mid))
            .sum()
    }

    /// Variance of the mean over windows of length L (random phases).
    pub fn variance_of_mean(&self, l: f64) -> f64 {
        self.items.iter().map(|w| 0.5 * w.amp * w.amp * math::powi(sinc(w.omega_rad_h * l / 2.0), 2)).sum()
    }

    /// ln E[exp(sigma mean_L)] under uniform random phases: sum ln I0(sigma amp sinc(omega L/2)).
    pub fn log_norm(&self, sigma: f64, l: f64) -> f64 {
        self.items.iter().map(|w| ln_i0(sigma * w.amp * sinc(w.omega_rad_h * l / 2.0))).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    fn field() -> Waves {
        Waves::new(Stream::root(WorldSeed(3)), "temp", 12, (1.2, 3.0), (100.0, 10_000.0))
    }

    #[test]
    fn means_compose_and_match_values() {
        let w = field();
        let x = crate::astro::unit(20.0, 30.0);
        let a = w.mean(x, 0.0, 10.0);
        let b = w.mean(x, 10.0, 30.0);
        let ab = w.mean(x, 0.0, 30.0);
        assert!(((a * 10.0 + b * 20.0) / 30.0 - ab).abs() < 1e-12);
        // Mean of a short window ~ value at its middle.
        assert!((w.mean(x, 5.0, 5.001) - w.value(x, 5.0005)).abs() < 1e-9);
        assert!(w.value(x, 3.0).abs() <= (24.0f64).sqrt());
    }

    #[test]
    fn deterministic_and_named() {
        assert_eq!(field(), field());
        let other = Waves::new(Stream::root(WorldSeed(3)), "precip", 12, (1.2, 3.0), (100.0, 10_000.0));
        assert_ne!(field(), other);
    }

    #[test]
    fn ln_i0_branches() {
        assert_eq!(ln_i0(0.0), 0.0);
        assert!((ln_i0(1.0) - 0.235_914_358).abs() < 1e-8);
        // Continuity at the branch point.
        assert!((ln_i0(30.0) - ln_i0(30.000_000_1)).abs() < 1e-6);
    }
}
