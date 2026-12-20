//! Snowpack on the ground (s09 3.16, `snow.py`): hourly energy balance of USACE EM 1110-2-1406 (1998).
//! Rust keeps an incremental state per cell instead of replaying the whole history (s09 7.10).

use crate::error::EnvResult;
use crate::weather::{WeatherHour, P0_HPA};
use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::units::{SIGMA_SB, ZERO_CELSIUS_K};

/// Albedo of fresh and of melted (old) snow (EM sect. 2-4).
pub const ALBEDO_FRESH: f64 = 0.80;
pub const ALBEDO_MELTED: f64 = 0.40;
/// Snow emissivity (Dozier & Warren 1982 [S]).
pub const SNOW_EPS: f64 = 0.985;
/// Latent heat of the EM, kJ/kg; water density; thermal quality B (EM eq. 2-2).
pub const L_MELT_KJ_KG: f64 = 334.9;
pub const RHO_WATER: f64 = 1000.0;
pub const THERMAL_QUALITY: f64 = 0.97;
/// Brutsaert 1975/82 sky emissivity [S].
pub const SKY_EPS_A: f64 = 1.24;
pub const SKY_EPS_CLOUD: f64 = 0.22;
/// EM convection 0.00629 and condensation 0.054 inch/day per mph (eq. 5-10, 5-12, read by OCR).
pub const CONV_EM: f64 = 0.00629;
pub const COND_EM: f64 = 0.054;
/// Saturation pressure over melting snow, hPa (EM eq. 5-12).
pub const E_SURFACE_HPA: f64 = 6.11;
/// Rain melt 0.0125 T P mm (EM eq. 5-17).
pub const RAIN_MELT_PER_C: f64 = 0.0125;
/// Ground heat, mm/day (EM sect. 5).
pub const GROUND_MM_DAY: f64 = 0.5;

/// EM coefficient (inch/day per mph) times the height factor ((2/0.3048)(10/0.3048))^(-1/6) in mm/day per m/s
/// (conv 0.263, cond 1.25) [calc].
pub fn turbulent_coef(em: f64) -> f64 {
    let foot = 0.3048;
    let mph = 5280.0 * foot / 3600.0;
    em * math::powf((2.0 / foot) * (10.0 / foot), -1.0 / 6.0) * 25.4 / mph
}

/// Sky longwave on the ground, W/m2: min(1, 1.24 (e/T)^(1/7)(1 + 0.22 c^2)) sigma T^4; fog counts as c = 1.
pub fn sky_ir_w_m2(w: &WeatherHour) -> f64 {
    let t = w.temp_c + ZERO_CELSIUS_K;
    if !(t > 0.0) {
        return 0.0;
    }
    let c = if w.fog { 1.0 } else { w.cloud.clamp(0.0, 1.0) };
    let eps = SKY_EPS_A * math::powf(w.vapor_hpa.max(0.0) / t, 1.0 / 7.0) * (1.0 + SKY_EPS_CLOUD * c * c);
    eps.min(1.0) * SIGMA_SB * math::powi(t, 4)
}

/// Sun on the ground under cloud and fog, W/m2 (Kasten & Czeplak 1980 via we-sky).
pub fn sun_ground_w_m2(w: &WeatherHour, flux_ratio: f64) -> EnvResult<f64> {
    if w.sun_elev_deg <= 0.0 {
        return Ok(0.0);
    }
    Ok(we_sky::light::shortwave_w_m2(w.sun_elev_deg, w.cloud, w.fog, flux_ratio)?)
}

/// Melt potential of one weather hour, mm w.e. (>= 0): radiation + (convection + condensation + 0.5) h/24 +
/// 0.0125 max(0, T) rain.
pub fn melt_potential_mm(w: &WeatherHour, albedo: f64, flux_ratio: f64, hours: f64) -> EnvResult<f64> {
    let out = SNOW_EPS * SIGMA_SB * math::powi(ZERO_CELSIUS_K, 4);
    let rad_w = (1.0 - albedo) * sun_ground_w_m2(w, flux_ratio)? + SNOW_EPS * sky_ir_w_m2(w) - out;
    let rad_mm = 1000.0 * (rad_w * hours * 3600.0 / 1000.0) / (L_MELT_KJ_KG * RHO_WATER * THERMAL_QUALITY);
    let conv = turbulent_coef(CONV_EM) * (9.0 / 5.0) * (w.pressure_hpa / P0_HPA) * w.temp_c * w.wind_ms;
    let cond = turbulent_coef(COND_EM) * (w.vapor_hpa - E_SURFACE_HPA) * w.wind_ms;
    let rain = RAIN_MELT_PER_C * w.temp_c.max(0.0) * w.rain_mm;
    Ok((rad_mm + (conv + cond + GROUND_MM_DAY) * hours / 24.0 + rain).max(0.0))
}

/// Snow on the ground of one cell.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SnowState {
    /// Snow water equivalent, mm.
    pub swe_mm: f64,
    /// The pack has melted since the last snowfall (old snow albedo).
    pub melted: bool,
}

impl SnowState {
    /// Advance one weather hour; returns the melt, mm w.e. Melt never exceeds the pack.
    pub fn step_hour(&mut self, w: &WeatherHour, flux_ratio: f64) -> EnvResult<f64> {
        w.check()?;
        self.swe_mm += w.snow_mm;
        if self.swe_mm <= 0.0 {
            self.swe_mm = 0.0;
            self.melted = false;
            return Ok(0.0);
        }
        if w.snow_mm > 0.0 {
            self.melted = false;
        }
        let albedo = self.albedo();
        let melt = melt_potential_mm(w, albedo, flux_ratio, 1.0)?.min(self.swe_mm);
        self.swe_mm -= melt;
        self.melted |= melt > 0.0;
        if self.swe_mm <= 0.0 {
            self.swe_mm = 0.0;
            self.melted = false;
        }
        Ok(melt)
    }
    pub fn albedo(&self) -> f64 {
        if self.melted {
            ALBEDO_MELTED
        } else {
            ALBEDO_FRESH
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coefficients() {
        // the spec's 0.263 includes the 9/5 of the Fahrenheit difference
        assert!((turbulent_coef(CONV_EM) * 1.8 - 0.263).abs() < 0.002, "{}", turbulent_coef(CONV_EM));
        assert!((turbulent_coef(COND_EM) - 1.25).abs() < 0.02, "{}", turbulent_coef(COND_EM));
    }

    #[test]
    fn fresh_snow_and_bounds() {
        let mut s = SnowState::default();
        let mut w = WeatherHour::calm(-5.0, -10.0);
        w.snow_mm = 4.0;
        s.step_hour(&w, 1.0).unwrap();
        assert_eq!(s.albedo(), ALBEDO_FRESH);
        assert!(s.swe_mm > 3.9 && s.swe_mm <= 4.0);
        // warm sunny windy hours melt it, never below zero
        let mut warm = WeatherHour::calm(12.0, 50.0);
        warm.wind_ms = 5.0;
        warm.vapor_hpa = 12.0;
        for _ in 0..48 {
            let before = s.swe_mm;
            let m = s.step_hour(&warm, 1.0).unwrap();
            assert!(m <= before + 1e-12 && m >= 0.0);
            assert!(s.swe_mm >= 0.0);
        }
        assert_eq!(s.swe_mm, 0.0);
        assert!(!s.melted, "all gone: melted resets");
        // bare ground stays bare
        assert_eq!(s.step_hour(&warm, 1.0).unwrap(), 0.0);
    }

    #[test]
    fn melted_flag() {
        let mut s = SnowState { swe_mm: 100.0, melted: false };
        let w = WeatherHour::calm(5.0, 40.0);
        let m = s.step_hour(&w, 1.0).unwrap();
        assert!(m > 0.0);
        assert!(s.melted);
        assert_eq!(s.albedo(), ALBEDO_MELTED);
        let mut fresh = WeatherHour::calm(-2.0, -5.0);
        fresh.snow_mm = 1.0;
        s.step_hour(&fresh, 1.0).unwrap();
        assert!(!s.melted, "fresh snowfall resets melted");
    }
}
