//! Volcanoes (p5 3.2, s10 3.7).

use we_core::math::{cbrt, exp, ln, log10, norm_cdf, powf, PI};

/// \[A\] Rock an Earth throws out of its vents in bursts, km3 of foamed rock a year: its mantle melts some 25 km3 a year, a
/// ninth of it above sinking slabs and hot spots under land; a tenth of that gets out in bursts, and the gas in it swells
/// it 2.5 times.
pub const THROWN_KM3_YR: f64 = 0.7;
/// \[A\] The most the chamber under a vent gives at once, km3 of foamed rock: an arc volcano, a caldera.
pub const CHAMBER_KM3: (f64, f64) = (200.0, 5000.0);
/// \[A\] How much more melt comes up under a caldera than under an arc volcano.
pub const CALDERA_DRAWS: f64 = 4.0;
/// \[A\] Melt that heads of hot rock bring up in floods of basalt, km3 a year on an Earth, and the most of one flood.
pub const FLOOD_KM3_YR: f64 = 0.05;
pub const FLOOD_MOST_KM3: f64 = 4.0e6;
/// \[A\] Carbon that comes out with one km3 of such basalt, Gt: half a percent of carbon dioxide in the melt.
pub const FLOOD_GTC_PER_KM3: f64 = 0.0041;
/// Dry tephra bulk density, kg/m3 (mid of 1200-1600, Spence et al. 2005).
pub const ASH_RHO_DRY: f64 = 1400.0;
/// Wet tephra bulk density, kg/m3 (mid of 1500-2000, Spence et al. 2005).
pub const ASH_RHO_WET: f64 = 1750.0;

/// Roof classes of the ash fragility (Spence et al. 2005, NHESS 5:477). There is no default class: a
/// person or place without a known building has no roof to resolve with.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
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

/// Erupted volume, km3: 10^(VEI - 5) (VEI 6 = 10 km3).
pub fn vei_volume_km3(vei: f64) -> f64 {
    powf(10.0, vei - 5.0)
}
/// VEI of a volume, the inverse of [`vei_volume_km3`].
pub fn vei_of_volume(volume_km3: f64) -> f64 {
    5.0 + log10(volume_km3)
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
        assert_eq!(vei_of_volume(vei_volume_km3(6.5)), 6.5);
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
