//! Planet parameters of the weather engine (p4 2.1) and the derived weather-day constants (p4 2.2, 3.4).
//! `PlanetParams::from_system` is the adapter that makes weather agree with the one `Calendar` and the
//! ephemeris (day length, months, equinox, local solar phase).

use crate::calendar::Calendar;
use crate::error::{within, SkyError, SkyResult};
use crate::system::PlanetSystem;
use crate::weather::pair::PairSky;
use serde::{Deserialize, Serialize};
use we_core::math::{self, PI};

/// Body block of the planet (plain numbers). Every value is the planet's: there is no default, and a
/// missing key of a saved block is an error. [`PlanetParams::earth`] is the named Earth preset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetParams {
    /// > 0.
    pub radius_km: f64,
    /// In g0, > 0.
    pub gravity_g: f64,
    /// Sidereal rotation, h; negative = retrograde; != 0.
    pub rotation_h: f64,
    /// Orbital period, h.
    pub year_h: f64,
    /// |x| <= 180.
    pub obliquity_deg: f64,
    pub tidally_locked: bool,
    /// Sea-level surface pressure, bar, >= 0.
    pub pressure_bar: f64,
    /// Gas constant of this planet's dry air, J/(kg K): 8.314 over its mean molar mass.
    pub r_dry: f64,
    /// Heat capacity of this planet's dry air at constant pressure, J/(kg K).
    pub cp_j_kg_k: f64,
    /// Fall of the air temperature with height, K/km, >= 0: the planet's own (`we_planet::PlanetData::lapse_k_per_km`).
    pub lapse_k_per_km: f64,
    /// Only used when locked.
    pub substellar_lon_deg: f64,
    /// Override of the solar day (sign = direction of sun motion).
    pub solar_day_h: Option<f64>,
    /// [NEW] months per year (from the Calendar).
    pub months_per_year: u32,
    /// [NEW] weather day in whole hours (from the Calendar); None = p4 rule.
    pub day_h: Option<u32>,
    /// [NEW] local solar phase at weather hour 0 and lon 0, so weather noon matches the ephemeris.
    pub solar_phase0: f64,
    /// [NEW] (p4 8) orbital eccentricity: an eccentric seasonal term; 0 keeps p4 behaviour.
    pub eccentricity: f64,
    /// [NEW] longitude of periapsis from the vernal point, degrees.
    pub perihelion_deg: f64,
    /// [NEW] The sky of a planet with two suns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<Box<PairSky>>,
}

impl PlanetParams {
    /// The Earth preset of tests and fixtures. Never a fallback for a planet with missing data.
    pub fn earth() -> PlanetParams {
        PlanetParams {
            radius_km: 6371.0,
            gravity_g: 1.0,
            rotation_h: 23.9345,
            year_h: 365.2422 * 24.0,
            obliquity_deg: 23.44,
            tidally_locked: false,
            pressure_bar: 1.0,
            r_dry: crate::weather::physics::R_DRY,
            cp_j_kg_k: crate::weather::physics::CP_DRY,
            lapse_k_per_km: 6.5,
            substellar_lon_deg: 0.0,
            solar_day_h: None,
            months_per_year: 12,
            day_h: None,
            solar_phase0: 0.0,
            eccentricity: 0.0,
            perihelion_deg: 0.0,
            pair: None,
        }
    }

    /// Validate (p4 2.1): finite, year > 0, rotation != 0, radius > 0, gravity > 0, gas constant > 0,
    /// heat capacity > 0, pressure >= 0, lapse >= 0, |obliquity| <= 180.
    pub fn validate(&self) -> SkyResult<()> {
        let pos = |x: f64, f: &'static str| -> SkyResult<()> {
            let x = within(x, f64::MIN, f64::MAX, f)?;
            if x <= 0.0 {
                return Err(crate::error::invalid(f, "must be positive"));
            }
            Ok(())
        };
        pos(self.radius_km, "planet.radius_km")?;
        pos(self.gravity_g, "planet.gravity_g")?;
        pos(self.year_h, "planet.year_h")?;
        pos(self.r_dry, "planet.r_dry")?;
        pos(self.cp_j_kg_k, "planet.cp_j_kg_k")?;
        within(self.lapse_k_per_km, 0.0, f64::MAX, "planet.lapse_k_per_km")?;
        within(self.rotation_h, f64::MIN, f64::MAX, "planet.rotation_h")?;
        if self.rotation_h == 0.0 {
            return Err(crate::error::invalid("planet.rotation_h", "zero"));
        }
        within(self.pressure_bar, 0.0, f64::MAX, "planet.pressure_bar")?;
        within(self.obliquity_deg, -180.0, 180.0, "planet.obliquity_deg")?;
        within(
            self.substellar_lon_deg,
            -720.0,
            720.0,
            "planet.substellar_lon_deg",
        )?;
        if let Some(s) = self.solar_day_h {
            within(s, f64::MIN, f64::MAX, "planet.solar_day_h")?;
            if s == 0.0 {
                return Err(crate::error::invalid("planet.solar_day_h", "zero"));
            }
        }
        within(self.solar_phase0, -1e6, 1e6, "planet.solar_phase0")?;
        within(self.eccentricity, 0.0, 0.9, "planet.eccentricity")?;
        within(self.perihelion_deg, -720.0, 720.0, "planet.perihelion_deg")?;
        if self.months_per_year == 0 || self.day_h == Some(0) {
            return Err(SkyError::Climate(
                "months_per_year and day_h must be positive",
            ));
        }
        Ok(())
    }

    /// The adapter from the built system and its calendar. The air is not known to the sky system:
    /// its pressure, gas constant, heat capacity and lapse rate are passed in; gravity comes from the planet.
    pub fn from_system(
        sys: &PlanetSystem,
        cal: &Calendar,
        pressure_bar: f64,
        r_dry: f64,
        cp_j_kg_k: f64,
        lapse_k_per_km: f64,
    ) -> PlanetParams {
        let year_h = sys.orbit.period_s / 3600.0;
        let solar_day_h = sys.spin.solar_day_s.map(|s| cal.sign * s / 3600.0);
        // Local solar phase must be 0 (midnight) at lon 0 at sky t = 0, i.e. at weather hour -offset/3600.
        let solar_phase0 = match sys.spin.solar_day_s {
            Some(s) => crate::astro::pymod(cal.equinox_offset_s / s, 1.0),
            None => 0.0,
        };
        let eps_deg = math::to_deg(sys.planet.obliquity_rad);
        PlanetParams {
            radius_km: sys.planet.radius_m / 1000.0,
            gravity_g: sys.planet.gravity / crate::weather::physics::G0,
            // The weather latitude frame is the spin-pole frame (obliquity folded to [0, 90], sky sunrise
            // in the east), where the planet always spins prograde: rotation is positive so Coriolis,
            // trades and storm spin agree with the sun's motion. Retrograde spin shows only as a shorter
            // solar day (omega + n) through `solar_day_h`.
            rotation_h: sys.spin.sidereal_s / 3600.0,
            year_h,
            obliquity_deg: if eps_deg > 90.0 {
                180.0 - eps_deg
            } else {
                eps_deg
            },
            tidally_locked: sys.spin.solar_day_s.is_none(),
            pressure_bar,
            r_dry,
            cp_j_kg_k,
            lapse_k_per_km,
            substellar_lon_deg: 0.0,
            solar_day_h,
            months_per_year: cal.months,
            day_h: Some(cal.weather_day_h),
            solar_phase0,
            eccentricity: sys.orbit.e,
            perihelion_deg: math::to_deg(sys.orbit.varpi),
            pair: PairSky::of(sys, cal.equinox_offset_s, cal.sign),
        }
    }
}

/// Derived weather-day constants (p4 2.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherCalendar {
    /// Solar day, h; None = star fixed in the sky.
    pub solar_h: Option<f64>,
    pub spin: f64,
    pub locked: bool,
    pub fast_day: bool,
    pub solar_cycles: u32,
    pub day_h: u32,
    pub hour_avg: f64,
    pub samples_per_day: u32,
    pub sample_h: f64,
    pub year_h: f64,
    pub days_per_year: f64,
    pub days_per_month: f64,
    pub month_h: f64,
    pub months_per_year: u32,
    pub solar_phase0: f64,
}

/// Information about a weather hour (p4 2.6 CalendarInfo).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalendarInfo {
    pub hour: i64,
    pub day: i64,
    pub hour_of_day: u32,
    /// Running month counter since the epoch.
    pub month: i64,
    pub month_of_year: u32,
    pub year: i64,
    pub day_h: u32,
    pub solar_day_h: Option<f64>,
    pub solar_cycles_per_day: u32,
    pub days_in_month: u32,
    pub year_fraction: f64,
}

impl WeatherCalendar {
    pub fn new(p: &PlanetParams) -> WeatherCalendar {
        let (solar_h, spin) = if p.tidally_locked {
            (None, 1.0)
        } else if let Some(s) = p.solar_day_h {
            (Some(s.abs()), s.signum())
        } else {
            let rate = 1.0 / p.rotation_h - 1.0 / p.year_h;
            if (rate * p.year_h).abs() < 1e-6 {
                (None, 1.0)
            } else {
                (Some((1.0 / rate).abs()), rate.signum())
            }
        };
        let locked = p.tidally_locked || solar_h.is_none();
        // p4 7.10 fixed: sub-hour solar days count as fast (packed), not as slow.
        let fast = solar_h.is_some_and(|s| s <= 48.0);
        let solar_cycles = match solar_h {
            Some(s) if fast && s < 6.0 => ((6.0 / s - 1e-9).ceil() as u32).max(1),
            _ => 1,
        };
        let rule_day_h = match solar_h {
            Some(s) if fast => (math::round_half_even(s * f64::from(solar_cycles)) as u32).max(1),
            _ => 24,
        };
        let day_h = p.day_h.unwrap_or(rule_day_h).max(1);
        let hour_avg = match solar_h {
            Some(s) if fast => crate::astro::sinc(PI / s),
            _ => 1.0,
        };
        let samples = day_h.min(4);
        let days_per_year = p.year_h / f64::from(day_h);
        let days_per_month = (days_per_year / f64::from(p.months_per_year.max(1))).max(1.0);
        WeatherCalendar {
            solar_h,
            spin,
            locked,
            fast_day: fast,
            solar_cycles,
            day_h,
            hour_avg,
            samples_per_day: samples,
            sample_h: f64::from(day_h) / f64::from(samples),
            year_h: p.year_h,
            days_per_year,
            days_per_month,
            month_h: days_per_month * f64::from(day_h),
            months_per_year: p.months_per_year.max(1),
            solar_phase0: p.solar_phase0,
        }
    }

    /// Local solar phase (fraction of the solar day, 0.5 = noon).
    pub fn solar_phase(&self, t: f64, lon: f64) -> Option<f64> {
        self.solar_h
            .map(|s| crate::astro::pymod(t / s + self.spin * lon / 360.0 + self.solar_phase0, 1.0))
    }

    /// First day of running month m: floor(m days_per_month + 1e-9).
    pub fn month_start(&self, m: i64) -> i64 {
        (m as f64 * self.days_per_month + 1e-9).floor() as i64
    }

    pub fn month_of_day(&self, day: i64) -> i64 {
        let mut m = ((day as f64 + 0.5) / self.days_per_month).floor() as i64;
        while self.month_start(m) > day {
            m -= 1;
        }
        while self.month_start(m + 1) <= day {
            m += 1;
        }
        m
    }

    /// Calendar of a weather hour (p4 3.4).
    pub fn info(&self, t_h: f64) -> CalendarInfo {
        let hour = t_h.floor() as i64;
        let dh = i64::from(self.day_h);
        let day = hour.div_euclid(dh);
        let month = self.month_of_day(day);
        let year = (hour as f64 / self.year_h).floor() as i64;
        let frac = (hour as f64 / self.year_h - year as f64).clamp(0.0, 1.0 - 1e-12);
        let per_year = self.year_h / self.month_h;
        CalendarInfo {
            hour,
            day,
            hour_of_day: (hour - day * dh) as u32,
            month,
            month_of_year: ((frac * per_year).floor() as u32)
                .min((per_year.ceil() as u32).saturating_sub(1)),
            year,
            day_h: self.day_h,
            solar_day_h: self.solar_h,
            solar_cycles_per_day: if self.solar_h.is_some() {
                self.solar_cycles
            } else {
                0
            },
            days_in_month: (self.month_start(month + 1) - self.month_start(month)) as u32,
            year_fraction: frac,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p4_calendar_rules() {
        let c = WeatherCalendar::new(&PlanetParams::earth());
        assert_eq!(c.day_h, 24);
        assert!((c.solar_h.unwrap() - 24.0).abs() < 1e-3);
        let fast = WeatherCalendar::new(&PlanetParams {
            rotation_h: 1.4,
            ..PlanetParams::earth()
        });
        assert_eq!(fast.solar_cycles, 5);
        assert_eq!(fast.day_h, 7);
        let slow = WeatherCalendar::new(&PlanetParams {
            rotation_h: 600.0,
            year_h: 200.0 * 24.0,
            ..PlanetParams::earth()
        });
        assert!((slow.solar_h.unwrap() - 685.7).abs() < 0.1);
        assert!(!slow.fast_day);
        assert_eq!(slow.day_h, 24);
        let sub = WeatherCalendar::new(&PlanetParams {
            rotation_h: 0.5,
            ..PlanetParams::earth()
        });
        assert!(
            sub.fast_day && sub.day_h >= 6,
            "sub-hour rotators keep a diurnal cycle"
        );
        let sync = WeatherCalendar::new(&PlanetParams {
            rotation_h: 2400.0,
            year_h: 2400.0,
            ..PlanetParams::earth()
        });
        assert!(sync.locked);
        // Months: contiguous integer days.
        for d in -50..400 {
            let m = c.month_of_day(d);
            assert!(c.month_start(m) <= d && d < c.month_start(m + 1));
        }
        let three = WeatherCalendar::new(&PlanetParams {
            year_h: 72.0,
            ..PlanetParams::earth()
        });
        assert_eq!(
            three.month_start(1) - three.month_start(0),
            1,
            "3-day year: months of one day"
        );
    }

    #[test]
    fn a_planet_block_has_no_silent_values() {
        let e = PlanetParams::earth();
        assert!(e.validate().is_ok());
        for bad in [
            PlanetParams {
                lapse_k_per_km: -1.0,
                ..e.clone()
            },
            PlanetParams {
                lapse_k_per_km: f64::NAN,
                ..e.clone()
            },
            PlanetParams {
                r_dry: 0.0,
                ..e.clone()
            },
            PlanetParams {
                cp_j_kg_k: 0.0,
                ..e.clone()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        // A saved block without one of its values is refused, not completed with the Earth's.
        let full = serde_json::to_value(&e).unwrap();
        assert_eq!(
            serde_json::from_value::<PlanetParams>(full.clone()).unwrap(),
            e
        );
        for key in [
            "gravity_g",
            "lapse_k_per_km",
            "r_dry",
            "cp_j_kg_k",
            "pressure_bar",
            "rotation_h",
        ] {
            let mut cut = full.clone();
            cut.as_object_mut().unwrap().remove(key);
            assert!(
                serde_json::from_value::<PlanetParams>(cut).is_err(),
                "{key}"
            );
        }
    }
}
