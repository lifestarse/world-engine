//! The hourly weather row the environment consumes (plain numbers; built from `we_sky` weather or by hand).

use crate::error::{fin, nonneg, EnvResult};
use serde::{Deserialize, Serialize};
use we_sky::light::{day_elevation_deg, SunLight};
use we_sky::weather::HourWeather;

/// Hours of the wetting window after rain (MOIST_H of the weather engine, Python physics/weather/engine.py).
pub const MOIST_H: usize = 3;
/// Reference pressure of the measured exchange laws (Bowen term, snow melt), hPa: they scale with p / P0_HPA.
pub const P0_HPA: f64 = 1013.25;

/// One hour of weather at a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherHour {
    pub temp_c: f64,
    pub vapor_hpa: f64,
    pub pressure_hpa: f64,
    /// 10 m wind, m/s.
    pub wind_ms: f64,
    /// Where the wind blows FROM, compass degrees.
    pub wind_from_deg: f64,
    pub gust_ms: f64,
    /// 0..1.
    pub cloud: f64,
    pub fog: bool,
    /// mm this hour.
    pub rain_mm: f64,
    /// mm water equivalent this hour.
    pub snow_mm: f64,
    pub sun_elev_deg: f64,
    /// [NEW] The second sun of a pair of stars; the elevation above is that of the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_sun: Option<SunLight>,
    /// Relative humidity 0..1; None = unknown.
    #[serde(default)]
    pub rh: Option<f64>,
    #[serde(default)]
    pub feels_like_c: Option<f64>,
}

impl WeatherHour {
    /// A calm, dry, overcast-free hour (tests and fixtures).
    pub fn calm(temp_c: f64, sun_elev_deg: f64) -> WeatherHour {
        WeatherHour {
            temp_c,
            vapor_hpa: 8.0,
            pressure_hpa: P0_HPA,
            wind_ms: 0.0,
            wind_from_deg: 0.0,
            gust_ms: 0.0,
            cloud: 0.0,
            fog: false,
            rain_mm: 0.0,
            snow_mm: 0.0,
            sun_elev_deg,
            second_sun: None,
            rh: Some(0.6),
            feels_like_c: None,
        }
    }
    /// Validate the fields used by the physics.
    pub fn check(&self) -> EnvResult<()> {
        fin(self.temp_c, "weather.temp_c")?;
        nonneg(self.vapor_hpa, "weather.vapor_hpa")?;
        nonneg(self.pressure_hpa, "weather.pressure_hpa")?;
        nonneg(self.wind_ms, "weather.wind_ms")?;
        fin(self.wind_from_deg, "weather.wind_from_deg")?;
        nonneg(self.gust_ms, "weather.gust_ms")?;
        nonneg(self.cloud, "weather.cloud")?;
        nonneg(self.rain_mm, "weather.rain_mm")?;
        nonneg(self.snow_mm, "weather.snow_mm")?;
        fin(self.sun_elev_deg, "weather.sun_elev_deg")?;
        if let Some(s) = self.second_sun {
            fin(s.elev_deg, "weather.second_sun.elev_deg")?;
        }
        Ok(())
    }
    /// [NEW] What all suns above the horizon give together: `gives` of the elevation and the flux ratio of each. `flux_ratio` is that of
    /// the first sun.
    pub fn of_suns(&self, flux_ratio: f64, gives: impl Fn(f64, f64) -> EnvResult<f64>) -> EnvResult<f64> {
        let mut sum = 0.0;
        let first = std::iter::once((self.sun_elev_deg, flux_ratio));
        for (elev, flux) in first.chain(self.second_sun.map(|s| (s.elev_deg, s.flux_ratio))) {
            if !(elev <= 0.0) {
                sum += gives(elev, flux)?;
            }
        }
        Ok(sum)
    }
    /// [NEW] Elevation of the sun that makes the day, degrees.
    pub fn day_elev_deg(&self) -> f64 {
        day_elevation_deg(self.sun_elev_deg, self.second_sun)
    }
    /// Dew point of the vapour pressure, deg C (we-sky Magnus inverse); -100 for dry air.
    pub fn dew_point_c(&self) -> f64 {
        if self.vapor_hpa > 1e-5 {
            we_sky::weather::physics::dew_point_c(self.vapor_hpa)
        } else {
            -100.0
        }
    }
}

impl From<&HourWeather> for WeatherHour {
    fn from(h: &HourWeather) -> WeatherHour {
        WeatherHour {
            temp_c: h.temp_c,
            vapor_hpa: h.vapor_hpa,
            pressure_hpa: h.pressure_hpa,
            wind_ms: h.wind_ms,
            wind_from_deg: h.wind_dir_deg,
            gust_ms: h.gust_ms,
            cloud: h.cloud,
            fog: h.fog,
            rain_mm: h.rain_mm,
            snow_mm: h.snow_mm,
            sun_elev_deg: h.sun_elevation_deg,
            second_sun: h.second_sun,
            rh: if h.rh_pct.is_finite() { Some((h.rh_pct / 100.0).clamp(0.0, 1.0)) } else { None },
            feels_like_c: if h.feels_like_c.is_finite() { Some(h.feels_like_c) } else { None },
        }
    }
}
