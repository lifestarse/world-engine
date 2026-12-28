//! Climate shocks (p5 3.2). The aerosol curves take the mass as if spread over the Earth: the caller divides
//! the mass by the planet's area relative to the Earth's (`PlanetInput::area`).

use super::{EARTH_PRESSURE_BAR, EARTH_R_DRY, G0};
use we_core::math::{exp, ln, powf};

/// Sulfate aerosol cooling, K: 12 (1 - exp(-x/12)), x = 0.5 (so2/17)^0.6 (Pinatubo ~0.5 K).
pub fn sulfate_cooling_k(so2_mt: f64) -> f64 {
    let x = 0.5 * powf(so2_mt.max(0.0) / 17.0, 0.6);
    12.0 * (1.0 - exp(-x / 12.0))
}
/// Soot cooling, K: 30 (1 - exp(-x/30)), x = 1.6 (Tg/5)^0.49 (order of Robock et al. 2007).
pub fn soot_cooling_k(tg: f64) -> f64 {
    let x = 1.6 * powf(tg.max(0.0) / 5.0, 0.49);
    30.0 * (1.0 - exp(-x / 30.0))
}
/// Soot of a nuclear war, Tg: 5 (Mt/1.5)^0.6.
pub fn war_soot_tg(total_mt: f64) -> f64 {
    5.0 * powf(total_mt.max(0.0) / 1.5, 0.6)
}
/// Impact dust as soot-equivalent, Tg: 3e-5 E_Mt.
pub fn impact_dust_soot_eq_tg(e_mt: f64) -> f64 {
    3e-5 * e_mt
}
/// CO2 forcing, W/m2: 5.35 ln(ppm/base) (Myhre et al. 1998).
pub fn co2_forcing_w_m2(ppm: f64, base: f64) -> f64 {
    5.35 * ln(ppm / base)
}
/// Pre-industrial CO2 of the Earth, ppm (the number of the named Earth presets).
pub const EARTH_CO2_BASE_PPM: f64 = 280.0;
/// Carbon that makes one ppm of CO2 in the Earth's air, GtC.
pub const EARTH_GTC_PER_PPM: f64 = 2.13;
/// Carbon that makes one ppm of CO2 in the air of a planet, GtC: the Earth's 2.13 by the moles of air,
/// n = p A R_dry / (g R). `area` is relative to the Earth's.
pub fn gtc_per_ppm(area: f64, pressure_bar: f64, g: f64, r_dry: f64) -> f64 {
    EARTH_GTC_PER_PPM * area * (pressure_bar / EARTH_PRESSURE_BAR) * (G0 / g) * (r_dry / EARTH_R_DRY)
}
/// Atmospheric CO2 rise of a carbon pulse, ppm: GtC 0.45 / (GtC per ppm).
pub fn carbon_pulse_ppm(gtc: f64, gtc_per_ppm: f64) -> f64 {
    gtc * 0.45 / gtc_per_ppm
}
/// Warming of a carbon pulse, K: 0.8 forcing(base + pulse).
pub fn carbon_pulse_warming_k(gtc: f64, base_ppm: f64, gtc_per_ppm: f64) -> f64 {
    0.8 * co2_forcing_w_m2(base_ppm + carbon_pulse_ppm(gtc, gtc_per_ppm), base_ppm)
}
/// Absorbed stellar flux, W/m2: F (1 - A) / 4.
pub fn absorbed_flux(flux: f64, albedo: f64) -> f64 {
    flux * (1.0 - albedo) / 4.0
}
/// Runaway margin, W/m2: 282 - absorbed - forcing (Earth > 30, Venus-like < 0).
pub fn runaway_margin(flux: f64, albedo: f64, forcing: f64) -> f64 {
    super::RUNAWAY_LIMIT_W_M2 - absorbed_flux(flux, albedo) - forcing
}
/// Crop loss of a cooling, share: 1 - exp(-0.30 max(K - 0.3, 0)).
pub fn crop_loss_from_cooling(k: f64) -> f64 {
    1.0 - exp(-0.30 * (k - 0.3).max(0.0))
}
/// Famine death share of a food deficit: 0 below 0.1, else min(0.9, 0.003 d + 1.6 max(0, d - reserve)^1.5).
pub fn famine_death_share(deficit: f64, reserve: f64) -> f64 {
    if deficit < 0.1 {
        0.0
    } else {
        (0.003 * deficit + 1.6 * powf((deficit - reserve).max(0.0), 1.5)).min(0.9)
    }
}
/// Warming from a star brighter than the Sun is at the Earth (the reference 1361 W/m2, albedo 0.3), K: 255 ((max(F(1-A)/(1361*0.7), 0))^0.25 - 1).
pub fn stellar_warming_k(flux: f64, albedo: f64) -> f64 {
    255.0 * (powf((flux * (1.0 - albedo) / (1361.0 * 0.7)).max(0.0), 0.25) - 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_ranges() {
        assert!((130.0..=170.0).contains(&war_soot_tg(440.0)));
        assert!((1.2..=1.8).contains(&soot_cooling_k(5.0)));
        assert!((5.0..=10.0).contains(&soot_cooling_k(150.0)));
        assert!((3.6..=3.8).contains(&co2_forcing_w_m2(560.0, 280.0)));
        assert!((5.0..=8.0).contains(&carbon_pulse_warming_k(5000.0, EARTH_CO2_BASE_PPM, EARTH_GTC_PER_PPM)));
        assert!(runaway_margin(1361.0, 0.3, 0.0) > 30.0);
        assert!(runaway_margin(2600.0, 0.3, 0.0) < 0.0);
    }

    #[test]
    fn carbon_mixes_into_the_air_of_the_planet() {
        assert_eq!(gtc_per_ppm(1.0, EARTH_PRESSURE_BAR, G0, EARTH_R_DRY), EARTH_GTC_PER_PPM);
        // half the area, double the pressure, half the gravity: twice the moles
        let k = gtc_per_ppm(0.5, 2.0 * EARTH_PRESSURE_BAR, 0.5 * G0, EARTH_R_DRY);
        assert!((k / EARTH_GTC_PER_PPM - 2.0).abs() < 1e-12);
        assert!((carbon_pulse_ppm(1000.0, k) / carbon_pulse_ppm(1000.0, EARTH_GTC_PER_PPM) - 0.5).abs() < 1e-12);
        // the same carbon warms an air rich in CO2 less
        assert!(carbon_pulse_warming_k(1000.0, 5000.0, k) < carbon_pulse_warming_k(1000.0, EARTH_CO2_BASE_PPM, k));
    }
}
