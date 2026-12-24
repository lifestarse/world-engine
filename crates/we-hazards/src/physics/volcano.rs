//! Volcanoes (p5 3.2, s10 3.7).

use we_core::math::{cbrt, exp, ln, log10, norm_cdf, powf, PI};

/// Eruptions per year at or above a VEI on Earth (p5 3.2; Siebert, Simkin & Kimberly 2010 order).
pub const VEI_RATE_POINTS: [(f64, f64); 6] = [(4.0, 0.1), (5.0, 0.02), (6.0, 0.01), (7.0, 0.001), (8.0, 2e-5), (8.8, 1e-6)];
/// Holocene volcanoes on Earth (Siebert, Simkin & Kimberly 2010): per-vent rate divisor (s10 3.2).
pub const HOLOCENE_VOLCANOES: f64 = 1550.0;
/// Dry tephra bulk density, kg/m3 (mid of 1200-1600, Spence et al. 2005).
pub const ASH_RHO_DRY: f64 = 1400.0;
/// Wet tephra bulk density, kg/m3 (mid of 1500-2000, Spence et al. 2005).
pub const ASH_RHO_WET: f64 = 1750.0;

/// Roof classes of the ash fragility (Spence et al. 2005, NHESS 5:477). There is no default class: a
/// person or place without a known building has no roof to resolve with.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoofClass {
    /// Timber roof, (4.5, 0.9) kPa (the roof the event's ash collapse share is computed for).
    Timber,
    /// Sheet on purlins, (2.5, 0.5) kPa.
    Sap,
    /// Old reinforced concrete, (9.5, 1.9) kPa.
    RcOld,
}

impl RoofClass {
    /// (mean, sigma) failure load, kPa.
    pub fn strength_kpa(self) -> (f64, f64) {
        match self {
            RoofClass::Timber => (4.5, 0.9),
            RoofClass::Sap => (2.5, 0.5),
            RoofClass::RcOld => (9.5, 1.9),
        }
    }
}

/// Log-linear interpolation of VEI_RATE_POINTS, clamped at the ends.
pub fn vei_rate_above(v: f64) -> f64 {
    let p = &VEI_RATE_POINTS;
    if v <= p[0].0 {
        return p[0].1;
    }
    if v > p[p.len() - 1].0 {
        return p[p.len() - 1].1;
    }
    for w in p.windows(2) {
        let (a, b) = (w[0], w[1]);
        if v <= b.0 {
            let f = (v - a.0) / (b.0 - a.0);
            let lr = log10(a.1) + f * (log10(b.1) - log10(a.1));
            return powf(10.0, lr);
        }
    }
    p[p.len() - 1].1
}
/// Erupted volume, km3: 10^(VEI - 5) (VEI 6 = 10 km3).
pub fn vei_volume_km3(vei: f64) -> f64 {
    powf(10.0, vei - 5.0)
}
/// SO2 release, Mt: 17 (V/10)^0.6 (Pinatubo 10 km3 -> 17 Mt).
pub fn eruption_so2_mt(volume_km3: f64) -> f64 {
    17.0 * powf(volume_km3.max(0.0) / 10.0, 0.6)
}
/// Ash thinning scale, km: 20 V^(1/3).
pub fn ash_scale_km(volume_km3: f64) -> f64 {
    20.0 * cbrt(volume_km3.max(0.0))
}
/// Ash thickness, m, at distance d: (V / (2 pi rs^2)) 1000 exp(-d/rs) (volume-conserving).
pub fn ash_thickness_m(volume_km3: f64, d_km: f64) -> f64 {
    let rs = ash_scale_km(volume_km3);
    if !(rs > 0.0) {
        return 0.0;
    }
    volume_km3 / (2.0 * PI * rs * rs) * 1000.0 * exp(-d_km.max(0.0) / rs)
}
/// Distance where the ash thins to `min_m`, km (0 if the vent value is already below).
pub fn ash_radius_km(volume_km3: f64, min_m: f64) -> f64 {
    let rs = ash_scale_km(volume_km3);
    let t0 = ash_thickness_m(volume_km3, 0.0);
    if t0 > min_m {
        rs * ln(t0 / min_m)
    } else {
        0.0
    }
}
/// Pyroclastic flow reach, km: 8 V^(1/3).
pub fn pyroclastic_radius_km(volume_km3: f64) -> f64 {
    8.0 * cbrt(volume_km3.max(0.0))
}
/// Share of roofs collapsing under an ash layer (Spence et al. 2005): Phi((load - mean)/sigma),
/// load = ash rho g / 1000 kPa.
pub fn ash_collapse_share(ash_m: f64, g: f64, wet: bool, roof: RoofClass) -> f64 {
    if !(ash_m > 0.0) {
        return 0.0;
    }
    let rho = if wet { ASH_RHO_WET } else { ASH_RHO_DRY };
    let load = ash_m * rho * g / 1000.0;
    let (m, s) = roof.strength_kpa();
    norm_cdf((load - m) / s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::climate::sulfate_cooling_k;
    use crate::physics::G0;

    #[test]
    fn spec_ranges() {
        let s = sulfate_cooling_k(17.0);
        assert!((0.4..=0.6).contains(&s));
        let tambora = eruption_so2_mt(150.0);
        assert!((50.0..=120.0).contains(&tambora), "{tambora}");
        let c = sulfate_cooling_k(tambora);
        assert!((0.5..=1.6).contains(&c), "{c}");
        let big = sulfate_cooling_k(eruption_so2_mt(2800.0));
        assert!((2.5..=8.0).contains(&big), "{big}");
        let r8 = 1.0 / vei_rate_above(8.0);
        assert!((1e4..=1e5).contains(&r8));
    }

    #[test]
    fn ash_volume_conserved() {
        let v = 10.0;
        // integral 2 pi r t(r) dr, r in km, t in m -> km3 = /1000
        let n = 200_000;
        let rmax = ash_scale_km(v) * 40.0;
        let dr = rmax / n as f64;
        let mut tot = 0.0;
        for i in 0..n {
            let r = (i as f64 + 0.5) * dr;
            tot += 2.0 * PI * r * ash_thickness_m(v, r) / 1000.0 * dr;
        }
        assert!((tot - v).abs() / v < 1e-6, "{tot}");
    }

    #[test]
    fn ash_fragility() {
        for roof in [RoofClass::Timber, RoofClass::Sap, RoofClass::RcOld] {
            let (m, s) = roof.strength_kpa();
            for wet in [false, true] {
                let rho = if wet { ASH_RHO_WET } else { ASH_RHO_DRY };
                let ash = m * 1000.0 / (rho * G0);
                assert!((ash_collapse_share(ash, G0, wet, roof) - 0.5).abs() < 1e-9);
            }
            let ash1 = (m + s) * 1000.0 / (ASH_RHO_DRY * G0);
            assert!((ash_collapse_share(ash1, G0, false, roof) - norm_cdf(1.0)).abs() < 1e-12);
        }
        assert_eq!(ash_collapse_share(-1.0, G0, true, RoofClass::Timber), 0.0);
        let mut prev = 0.0;
        for i in 1..50 {
            let a = i as f64 * 0.02;
            let dry = ash_collapse_share(a, G0, false, RoofClass::Timber);
            assert!(dry >= prev);
            assert!(ash_collapse_share(a, G0, true, RoofClass::Timber) >= dry);
            prev = dry;
        }
    }
}
