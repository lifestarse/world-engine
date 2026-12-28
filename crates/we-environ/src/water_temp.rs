//! Water temperature of a water body (s09 3.16, `water_temp.py`): equilibrium-temperature method of Edinger,
//! Brady & Geyer 1974 (via HESSD 2017-443 eq. 7-9), CE-QUAL-W2 v3.1 A-205, QUAL2K, CEH/WMO 2008 ch. 8.
//! Incremental hourly state: integrating in chunks equals integrating the whole series (I10).

use crate::error::{positive, EnvResult};
use crate::weather::{WeatherHour, P0_HPA};
use serde::{Deserialize, Serialize};
use we_core::math;

/// Volumetric heat capacity of water, J/m3K.
pub const RHO_C: f64 = 4.186e6;
/// K = 4.5 + 0.05 T_w + (beta + 0.47) f (Edinger et al. 1974).
pub const K_BASE: f64 = 4.5;
pub const K_SLOPE: f64 = 0.05;
/// beta = 0.35 + 0.015 T_m + 0.0012 T_m^2.
pub const BETA: [f64; 3] = [0.35, 0.015, 0.0012];
/// Bowen constant at the reference pressure P0_HPA, mmHg/C (QUAL2K); it is proportional to the pressure.
pub const BOWEN: f64 = 0.47;
/// f = 9.2 + 0.46 W2^2 (CE-QUAL-W2 v3.1 A-205), W at 2 m.
pub const WIND_F: [f64; 2] = [9.2, 0.46];
/// Refractive index of water.
pub const N_WATER: f64 = 1.333;
/// Memory window: the start is forgotten after 3 tau (exp(-3) = 5 %).
pub const FULL_TAUS: f64 = 3.0;
/// One weather hour, s.
pub const DT_S: f64 = 3600.0;

/// Wind at 2 m from the 10 m wind: W2 = W10 (2/10)^(1/6).
pub fn wind_2m(w10: f64) -> f64 {
    w10 * math::powf(0.2, 1.0 / 6.0)
}

fn beta(t_m: f64) -> f64 {
    BETA[0] + BETA[1] * t_m + BETA[2] * t_m * t_m
}

/// Bowen term at a pressure, mmHg/C.
fn bowen(pressure_hpa: f64) -> f64 {
    BOWEN * (pressure_hpa / P0_HPA)
}

/// Exchange coefficient K, W/m2K, under the air pressure of the place.
pub fn exchange_w_m2_k(t_w: f64, t_d: f64, w2: f64, pressure_hpa: f64) -> f64 {
    let f = WIND_F[0] + WIND_F[1] * w2 * w2;
    K_BASE + K_SLOPE * t_w + (beta((t_d + t_w) / 2.0) + bowen(pressure_hpa)) * f
}

/// Smallest K at a pressure: T_w = 0, W = 0, beta at its vertex T_m = -6.25.
pub fn k_min(pressure_hpa: f64) -> f64 {
    K_BASE + (beta(-BETA[1] / (2.0 * BETA[2])) + bowen(pressure_hpa)) * WIND_F[0]
}

/// Hours of weather needed before the temperature is valid: ceil(3 rho c h / (K_min 3600)), at the reference
/// pressure P0_HPA. Under a thinner air the exchange is slower and the window longer: `hours_needed_at`.
pub fn hours_needed(depth_m: f64) -> u32 {
    hours_needed_at(depth_m, P0_HPA)
}

/// `hours_needed` under the air pressure of the place.
pub fn hours_needed_at(depth_m: f64, pressure_hpa: f64) -> u32 {
    (FULL_TAUS * RHO_C * depth_m / (k_min(pressure_hpa) * DT_S)).ceil() as u32
}

/// Fresnel reflectance of unpolarised light on water (1 at or below the horizon).
pub fn water_albedo(sun_elev_deg: f64) -> f64 {
    if sun_elev_deg <= 0.0 {
        return 1.0;
    }
    let i = math::to_rad(90.0 - sun_elev_deg);
    let ci = math::cos(i);
    let s = math::sin(i) / N_WATER;
    let cr = math::sqrt(1.0 - s * s);
    let rs = math::powi((ci - N_WATER * cr) / (ci + N_WATER * cr), 2);
    let rp = math::powi((N_WATER * ci - cr) / (N_WATER * ci + cr), 2);
    (rs + rp) / 2.0
}

/// Net shortwave absorbed by water, W/m2.
pub fn net_shortwave_w_m2(w: &WeatherHour, flux_ratio: f64) -> EnvResult<f64> {
    if w.sun_elev_deg <= 0.0 {
        return Ok(0.0);
    }
    Ok((1.0 - water_albedo(w.sun_elev_deg))
        * we_sky::light::shortwave_w_m2(w.sun_elev_deg, w.cloud, w.fog, flux_ratio)?)
}

/// Temperature state of one water body (or one cell of it).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct WaterTempState {
    /// None before the first hour.
    pub t_c: Option<f64>,
    /// Sum of dt/tau so far.
    pub taus: f64,
    pub hours: u64,
}

impl WaterTempState {
    /// One hour of exchange for a body of whole-body depth 'depth_m' (lake mean depth, river mean depth).
    pub fn step_hour(&mut self, w: &WeatherHour, depth_m: f64, flux_ratio: f64) -> EnvResult<()> {
        w.check()?;
        let h = positive(depth_m, "water.depth_m")?;
        let t = self.t_c.unwrap_or_else(|| w.temp_c.max(0.0));
        let t_d = w.dew_point_c();
        let k = exchange_w_m2_k(t, t_d, wind_2m(w.wind_ms), w.pressure_hpa);
        let s = net_shortwave_w_m2(w, flux_ratio)?;
        let t_e = t_d + s / k;
        let tau = RHO_C * h / k;
        self.t_c = Some((t_e + (t - t_e) * math::exp(-DT_S / tau)).max(0.0));
        self.taus += DT_S / tau;
        self.hours += 1;
        Ok(())
    }
    /// Valid once the series covers 3 tau.
    pub fn full(&self) -> bool {
        self.taus >= FULL_TAUS
    }
    /// The temperature if the window is full.
    pub fn valid_c(&self) -> Option<f64> {
        if self.full() {
            self.t_c
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(n: usize) -> Vec<WeatherHour> {
        (0..n)
            .map(|i| {
                let mut w = WeatherHour::calm(
                    10.0 + 8.0 * math::sin(i as f64 * 0.26),
                    40.0 * math::sin(i as f64 * 0.26),
                );
                w.wind_ms = 2.0 + (i % 5) as f64;
                w.vapor_hpa = 9.0;
                w
            })
            .collect()
    }

    #[test]
    fn chunked_equals_whole() {
        let s = series(500);
        let mut a = WaterTempState::default();
        for w in &s {
            a.step_hour(w, 2.0, 1.0).unwrap();
        }
        let mut b = WaterTempState::default();
        for w in &s[..123] {
            b.step_hour(w, 2.0, 1.0).unwrap();
        }
        // the state survives a save in the middle
        let mut c: WaterTempState =
            serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        for w in &s[123..] {
            c.step_hour(w, 2.0, 1.0).unwrap();
        }
        assert!((a.t_c.unwrap() - c.t_c.unwrap()).abs() < 1e-9);
        assert_eq!(a.hours, c.hours);
    }

    #[test]
    fn thin_air_slows_the_exchange() {
        // only the Bowen term follows the pressure: K falls by 0.47 (1 - p/p0) f
        let (full, thin) = (
            exchange_w_m2_k(15.0, 10.0, 2.0, P0_HPA),
            exchange_w_m2_k(15.0, 10.0, 2.0, 0.25 * P0_HPA),
        );
        let f = WIND_F[0] + WIND_F[1] * 4.0;
        assert!(
            (full - thin - 0.75 * BOWEN * f).abs() < 1e-12,
            "{full} {thin}"
        );
        let need = hours_needed_at(0.5, 0.25 * P0_HPA);
        assert!(need > hours_needed(0.5));
        let mut a = WaterTempState::default();
        let mut w = WeatherHour::calm(1.0, -10.0);
        w.pressure_hpa = 0.25 * P0_HPA;
        for _ in 0..need {
            a.step_hour(&w, 0.5, 1.0).unwrap();
        }
        assert!(
            a.full(),
            "the window of the thin air fills in its own hours"
        );
    }

    #[test]
    fn window() {
        let s = series(10);
        let mut a = WaterTempState::default();
        for w in &s {
            a.step_hour(w, 10.0, 1.0).unwrap();
        }
        assert!(!a.full(), "invalid before 3 tau");
        assert_eq!(a.valid_c(), None);
        assert!(hours_needed(10.0) > 10);
        let mut b = WaterTempState::default();
        for w in &series(hours_needed(0.5) as usize) {
            b.step_hour(w, 0.5, 1.0).unwrap();
        }
        assert!(b.full());
        assert!(b.valid_c().unwrap() >= 0.0);
        assert!((k_min(P0_HPA) - 11.61).abs() < 0.01, "{}", k_min(P0_HPA));
        assert_eq!(water_albedo(-1.0), 1.0);
        assert!((water_albedo(90.0) - 0.0201).abs() < 1e-3);
        assert!(a.clone().step_hour(&s[0], 0.0, 1.0).is_err());
    }
}
