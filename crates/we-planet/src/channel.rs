//! Channel hydraulic geometry (s03 3.23; verbatim citations from Python `sim/planet/channel.py`).
//!
//! Channel size follows the **bankfull** discharge, not the mean annual one: the channel is shaped
//! by water level with the banks; the channel-size database of Andreadis K.M., Schumann G., Pavelsky
//! T. (2013) Water Resour. Res. 49:7164-7168, doi 10.1002/wrcr.20440 is built at bankfull discharge,
//! taken there as the 2-year return flow. Its depth law 0.27*Q^0.39 is deliberately NOT used
//! (exponent disagrees with the retelling in Modaresi Rad et al. 2024, doi 10.1029/2024JH000173,
//! which gives 0.30; original not verified). No number of that database is in the code.
//!
//! Stated limits: at-a-station exponents extrapolated to the bank; US rivers; the bankfull ratio is
//! derived from rainfall, not measured; gravel channels may be narrower. Cross-check value:
//! 7.2*Q^0.5 (Modaresi Rad et al. 2024, retelling).

use serde::{Deserialize, Serialize};
use we_core::math::{self, powf};

/// km3/yr -> m3/s: `1e9 / YEAR_S` (Julian year, C4).
pub const KM3Y_TO_M3S: f64 = 1e9 / crate::consts::YEAR_S;
/// Downstream exponents at constant flow frequency: b = 0.5, f = 0.4 - Leopold L.B., Maddock T.
/// (1953) USGS Prof. Paper 252; m = 1 - b - f = 0.1 from continuity Q = W*D*V.
pub const WIDTH_EXP: f64 = 0.5;
pub const DEPTH_EXP: f64 = 0.4;
pub const SPEED_EXP: f64 = 0.1;
/// Bankfull recurrence on the ANNUAL-MAXIMUM series, regression mid-point, range 1.0-2.5: Leopold,
/// Wolman & Miller 1964 ("about 1.5 years"); Dunne & Leopold 1978 p. 315 as quoted in Edwards,
/// Watson & Wood 2019; Dury 1973: 97 % of the 1.58-year flow.
pub const BANKFULL_YEARS: f64 = 1.5;
/// Median W/Q_mean^0.5, quartiles 8.04-12.38, from PP 252 appendix A (47 rows, Q 0.59-2737 m3/s).
pub const MEAN_WIDTH_K: f64 = 9.79;
/// Median D/Q_mean^0.4, same source.
pub const MEAN_DEPTH_K: f64 = 0.233;
/// At-a-station exponents, PP 252.
pub const STATION_WIDTH_EXP: f64 = 0.26;
pub const STATION_DEPTH_EXP: f64 = 0.40;
pub const STATION_SPEED_EXP: f64 = 1.0 - 0.26 - 0.40;
/// Earth year in days, of the reference law [`ChannelLaw::earth`] only.
pub const EARTH_YEAR_DAYS: f64 = 365.25;

/// Same recurrence on the partial-duration series (Poisson exceedances:
/// T_am = 1/(1 - exp(-1/T_pd)), Langbein): `-1/ln(1 - 1/BANKFULL_YEARS)` = 0.910239...
pub fn partial_years() -> f64 {
    -1.0 / math::ln(1.0 - 1.0 / BANKFULL_YEARS)
}

/// Ratio of bankfull to mean annual discharge: `ln(max(PARTIAL_YEARS*year_days/3, 1.0001))`.
/// Daily water depth is exponential with mean m (Todorovic & Woolhiser 1975); the 3-day threshold
/// exceeded once per T_pd years is 3m*ln(T_pd*days/3), the mean 3-day depth is 3m. Limitation:
/// describes rainfall, not runoff (no losses, catchment inertia or snow).
pub fn bankfull_ratio(year_days: f64) -> f64 {
    math::ln((partial_years() * year_days / 3.0).max(1.0001))
}

/// Channel geometry at bankfull.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelGeometry {
    pub depth_m: f64,
    pub width_m: f64,
}

/// The width/depth/speed coefficients for one year length (s03 8.9: one function, per planet).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelLaw {
    /// Bankfull / mean discharge.
    pub ratio: f64,
    /// m at 1 m3/s bankfull: `MEAN_WIDTH_K*r^(0.26 - 0.5)`.
    pub width_k: f64,
    /// `MEAN_DEPTH_K*r^(0.40 - 0.4)`.
    pub depth_k: f64,
    /// m/s at 1 m3/s (continuity): `1/(WIDTH_K*DEPTH_K)`.
    pub speed_k: f64,
}

impl ChannelLaw {
    /// The law of a planet with the given year length in days.
    pub fn for_year(year_days: f64) -> ChannelLaw {
        let r = bankfull_ratio(year_days);
        let width_k = MEAN_WIDTH_K * powf(r, STATION_WIDTH_EXP - WIDTH_EXP);
        let depth_k = MEAN_DEPTH_K * powf(r, STATION_DEPTH_EXP - DEPTH_EXP);
        ChannelLaw { ratio: r, width_k, depth_k, speed_k: 1.0 / (width_k * depth_k) }
    }
    /// Reference only (tests and fixtures): the law of a 365.25-day year. A planet has its own,
    /// `Planet::channel_law`.
    pub fn earth() -> ChannelLaw {
        ChannelLaw::for_year(EARTH_YEAR_DAYS)
    }
    /// Geometry from bankfull discharge, m3/s.
    pub fn geometry(&self, q_bankfull_m3s: f64) -> ChannelGeometry {
        if !(q_bankfull_m3s > 0.0) {
            return ChannelGeometry { depth_m: 0.0, width_m: 0.0 };
        }
        ChannelGeometry {
            depth_m: powf(q_bankfull_m3s, DEPTH_EXP) / (self.width_k * self.speed_k),
            width_m: self.width_k * powf(q_bankfull_m3s, WIDTH_EXP),
        }
    }
    /// Bankfull discharge from width (inverse of the width law); 0 for width <= 0.
    pub fn discharge(&self, width_m: f64) -> f64 {
        if !(width_m > 0.0) {
            return 0.0;
        }
        let x = width_m / self.width_k;
        x * x
    }
    /// \[NEW\] Depth of the water over the banks, m, of a river of mean flow `q_mean`, m3/s, whose bed holds `bank` times that
    /// flow, when it brings `stage` times what its bed holds; 0 when the bed holds it.
    pub fn over_banks_m(&self, q_mean: f64, bank: f64, stage: f64) -> f64 {
        if !(stage > 1.0) || !(q_mean > 0.0) {
            return 0.0;
        }
        let full = q_mean * bank;
        self.geometry(full * stage).depth_m - self.geometry(full).depth_m
    }
    /// Mean flow speed at bankfull, m/s.
    pub fn speed(&self, q_bankfull_m3s: f64) -> f64 {
        if !(q_bankfull_m3s > 0.0) {
            return 0.0;
        }
        self.speed_k * powf(q_bankfull_m3s, SPEED_EXP)
    }
    /// Bankfull width of a river with the given mean annual discharge, km3/yr.
    pub fn width_of_flow(&self, flow_km3y: f64) -> f64 {
        self.geometry(flow_km3y * KM3Y_TO_M3S * self.ratio).width_m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(a: f64, b: f64) -> f64 {
        ((a - b) / b).abs()
    }

    #[test]
    fn reference_constants() {
        let law = ChannelLaw::earth();
        assert!(rel(law.ratio, 4.707921934346) < 1e-9);
        assert!(rel(law.width_k, 6.749998419102937) < 1e-9);
        assert!(rel(law.speed_k, 0.6358291109248305) < 1e-9);
        assert!(rel(partial_years(), 0.9102392266268375) < 1e-12);
        let g = ChannelLaw::earth().geometry(100.0);
        assert!(rel(g.depth_m, 1.4701306126388503) < 1e-9);
        assert!(rel(g.width_m, 67.49998419102937) < 1e-9);
        assert_eq!(we_core::math::round_to(law.ratio, 2), 4.71);
        assert_eq!(we_core::math::round_to(law.width_k, 2), 6.75);
        assert_eq!(we_core::math::round_to(law.speed_k, 3), 0.636);
    }

    #[test]
    fn exponents_and_continuity() {
        assert!((WIDTH_EXP + DEPTH_EXP + SPEED_EXP - 1.0).abs() < 1e-15);
        let law = ChannelLaw::earth();
        assert!(rel(law.width_k, 9.79 * powf(law.ratio, -0.24)) < 1e-12);
        assert!(rel(1.0 / (law.width_k * law.speed_k), 0.233) < 1e-12);
        for q in [0.01, 1.0, 100.0, 2e5] {
            let g = law.geometry(q);
            assert!(rel(g.width_m, law.width_k * we_core::math::sqrt(q)) < 1e-12);
            let v = law.speed(q);
            assert!(rel(g.width_m * g.depth_m * v, q) < 1e-12);
        }
        let a = law.geometry(10.0);
        let b = law.geometry(100.0);
        assert!((math::log10(b.width_m / a.width_m) - 0.5).abs() < 1e-12);
        assert!((math::log10(b.depth_m / a.depth_m) - 0.4).abs() < 1e-12);
    }

    #[test]
    fn guards_and_inverse() {
        assert_eq!(ChannelLaw::earth().geometry(0.0), ChannelGeometry { depth_m: 0.0, width_m: 0.0 });
        assert_eq!(ChannelLaw::earth().geometry(-5.0), ChannelGeometry { depth_m: 0.0, width_m: 0.0 });
        assert_eq!(ChannelLaw::earth().discharge(0.0), 0.0);
        assert_eq!(ChannelLaw::earth().discharge(-1.0), 0.0);
        for q in [0.5, 3.0, 1234.0] {
            assert!(
                rel(
                    ChannelLaw::earth().discharge(ChannelLaw::earth().geometry(q).width_m),
                    q
                ) < 1e-12
            );
        }
        assert_eq!(bankfull_ratio(0.1), math::ln(1.0001));
        assert!((KM3Y_TO_M3S * crate::consts::YEAR_S - 1e9).abs() < 1e-3);
    }
}
