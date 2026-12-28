//! The single calendar of the engine (ARCHITECTURE.md 12 row 3): p3's O(1) uniform-leap calendar with
//! p4's fast-rotator day packing; weather months and world local days come from it, and weather hour 0
//! is pinned to the northern vernal equinox by an offset computed here.
//!
//! [NEW] (p3 8): calendar kinds (solar uniform, lunisolar, lunar) and a week length.

use crate::astro::{mean_from_true, pymod};
use crate::error::{fin, within, SkyError, SkyResult};
use crate::system::PlanetSystem;
use serde::{Deserialize, Serialize};
use we_core::math::{self, TAU};
use we_core::time::{DayClock, Epoch, Instant, Span};

/// A conventional day, s (used when there is no usable solar day).
pub const CONVENTIONAL_DAY_S: f64 = 86_400.0;
/// Calendar days are never shorter than this: faster rotators pack several solar days (p4 3.4).
pub const MIN_CALENDAR_DAY_H: f64 = 6.0;
/// Solar days up to this length count as "fast" for the weather diurnal model (p4 3.4).
pub const FAST_DAY_MAX_H: f64 = 48.0;
/// [NEW] Largest |day index| a date is computed for (2^50 days, about 3e12 years of 24 h days): beyond
/// it f64 day arithmetic loses whole days and the O(1) year/lunation fix-ups cannot converge, so
/// `date_at` refuses such times with InvalidInput instead of hanging.
pub const MAX_CALENDAR_DAYS: f64 = 1_125_899_906_842_624.0;
/// Fix-up iterations allowed after the O(1) year / lunation estimate (a few suffice; the bound only
/// guarantees termination).
const FIXUP_STEPS: usize = 64;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarKind {
    /// p3: years of whole days with uniform leaps; months are equal integer splits.
    #[default]
    SolarUniform,
    /// [NEW]: months follow mean lunations of the main moon; years follow the solar year (12 or 13 months).
    Lunisolar,
    /// [NEW]: months follow mean lunations; a year is `months` lunations, drifting against the seasons.
    Lunar,
}

/// Options of the calendar. [NEW]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CalendarConfig {
    pub kind: CalendarKind,
    /// Days per week (default 7, at least 1).
    pub week_len: u32,
}

impl Default for CalendarConfig {
    fn default() -> Self {
        CalendarConfig {
            kind: CalendarKind::SolarUniform,
            week_len: 7,
        }
    }
}

/// The calendar-day rule of a system: day length, whether it is conventional, solar days packed.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalendarDay {
    pub day_s: f64,
    pub conventional: bool,
    /// Solar days in one calendar day (1 unless packed).
    pub solar_cycles: u32,
}

/// p3 3.3 step 10 + p4 3.4: conventional 86 400 s when there is no solar day or it exceeds a quarter
/// year; else the solar day, packed `ceil(6 h / solar)` times when shorter than 6 h (fast rotators,
/// including the sub-hour ones p4 7.10 lost).
pub fn calendar_day(sys: &PlanetSystem) -> CalendarDay {
    let year = sys.orbit.period_s;
    match sys.spin.solar_day_s {
        Some(s) if s <= year / 4.0 => {
            let min = MIN_CALENDAR_DAY_H * 3600.0;
            let cycles = if s < min {
                ((min / s) - 1e-9).ceil().max(1.0) as u32
            } else {
                1
            };
            CalendarDay {
                day_s: s * f64::from(cycles),
                conventional: false,
                solar_cycles: cycles,
            }
        }
        _ => CalendarDay {
            day_s: CONVENTIONAL_DAY_S,
            conventional: true,
            solar_cycles: 1,
        },
    }
}

/// Offset of local from global time, s: wrap(sign lon)/360 of one solar cycle (shared by the calendar,
/// `sky::day_start_s` and the event scheduler).
pub fn lon_shift(sign: f64, lon_deg: f64, solar_cycle_s: f64) -> f64 {
    math::wrap_pm180(sign * lon_deg) / 360.0 * solar_cycle_s
}

/// The one calendar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calendar {
    pub kind: CalendarKind,
    pub week_len: u32,
    pub year_s: f64,
    pub day_s: f64,
    pub conventional_day: bool,
    pub solar_day_s: Option<f64>,
    pub solar_cycles: u32,
    /// -1 when the sun moves backwards (omega_solar < 0), else +1.
    pub sign: f64,
    pub days_per_year: f64,
    /// Months per year (SolarUniform; also the weather month count).
    pub months: u32,
    /// Synodic month of the main moon, s.
    pub synodic_s: Option<f64>,
    /// Time of the first new moon at or before t = 0 (lunar kinds), s.
    pub new_moon0_s: Option<f64>,
    /// Time (<= 0) of the last northern vernal equinox at or before t = 0, s.
    pub equinox_offset_s: f64,
    /// Weather day in whole hours (p4 3.4: 24 unless fast).
    pub weather_day_h: u32,
}

/// A date (p3 2.5; weekday and lunar fields are [NEW]).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalendarDate {
    pub year: i64,
    /// 0-based.
    pub month: u32,
    pub months_in_year: u32,
    /// 0-based.
    pub day_of_month: u32,
    /// 0-based.
    pub day_of_year: u32,
    pub days_in_year: u32,
    pub day_index: i64,
    pub hour: u32,
    pub minute: u32,
    pub second: f64,
    pub day_fraction: f64,
    pub conventional_day: bool,
    pub weekday: u32,
    pub days_in_month: u32,
}

/// Calendar convention: months of a year that no moon divides.
pub const MONTHS_WITHOUT_MOON: u32 = 12;

impl Calendar {
    pub fn new(sys: &PlanetSystem, cfg: CalendarConfig) -> Calendar {
        let cd = calendar_day(sys);
        let year = sys.orbit.period_s;
        let days_per_year = year / cd.day_s;
        let mut months = MONTHS_WITHOUT_MOON;
        let mut synodic = None;
        let mut new_moon0 = None;
        if let Some(main) = sys.main_moon() {
            let rate = (main.n_ecl - sys.orbit.n).abs();
            if rate > 0.0 {
                let syn = TAU / rate;
                synodic = Some(syn);
                if 2.0 * cd.day_s <= syn && syn <= year / 2.0 {
                    months = (math::round_half_even(year / syn) as i64).clamp(2, 24) as u32;
                }
                let signed = main.n_ecl - sys.orbit.n;
                let elong0 = crate::sky::moon_vector(sys, main, 0.0).lon
                    - crate::sky::sun_vector(sys, 0.0).lon;
                // Last t <= 0 with elongation = 0 mod 2 pi (mean lunation).
                let phase = pymod(elong0, TAU);
                let back = if signed > 0.0 {
                    phase / rate
                } else {
                    pymod(-phase, TAU) / rate
                };
                new_moon0 = Some(-back);
            }
        }
        let months = months.clamp(1, (days_per_year.floor() as u32).max(1));
        let sign = if sys.spin.omega_solar < 0.0 {
            -1.0
        } else {
            1.0
        };
        let weather_day_h = match sys.spin.solar_day_s {
            Some(s) if !cd.conventional && s / 3600.0 <= FAST_DAY_MAX_H => {
                (math::round_half_even(cd.day_s / 3600.0) as u32).max(1)
            }
            _ => 24,
        };
        let o = &sys.orbit;
        let m_eq = mean_from_true(-o.varpi, o.e);
        let t_eq = pymod(m_eq - o.m0, TAU) / o.n;
        let equinox_offset_s = if t_eq > 0.0 { t_eq - year } else { t_eq };
        let kind = if synodic.is_none() {
            CalendarKind::SolarUniform
        } else {
            cfg.kind
        };
        Calendar {
            kind,
            week_len: cfg.week_len.max(1),
            year_s: year,
            day_s: cd.day_s,
            conventional_day: cd.conventional,
            solar_day_s: sys.spin.solar_day_s,
            solar_cycles: cd.solar_cycles,
            sign,
            days_per_year,
            months,
            synodic_s: synodic,
            new_moon0_s: new_moon0,
            equinox_offset_s,
            weather_day_h,
        }
    }

    /// One solar cycle, s: the calendar day for unpacked days, day_s / solar_cycles for packed ones.
    pub fn shift_day_s(&self) -> f64 {
        self.day_s / f64::from(self.solar_cycles.max(1))
    }

    /// Offset of local from global time at a longitude: wrap(sign lon)/360 times one solar cycle, so a
    /// local day starts at local solar midnight even when several solar days are packed into it
    /// (fast rotators). The longitude is wrapped to [-180, 180) as in `we_core::time::DayClock`.
    pub fn lon_shift_s(&self, lon_deg: f64) -> f64 {
        lon_shift(self.sign, lon_deg, self.shift_day_s())
    }

    /// Calendar day index and day fraction at (t, lon): local = t + wrap(sign lon)/360 solar_day;
    /// day = floor(local / day_s).
    pub fn day_index_at(&self, t_s: f64, lon_deg: f64) -> (i64, f64) {
        let local = t_s + self.lon_shift_s(lon_deg);
        let x = local / self.day_s;
        let d = x.floor();
        (d as i64, x - d)
    }

    /// First day of solar year y: floor(y days_per_year).
    pub fn year_start(&self, y: i64) -> i64 {
        (y as f64 * self.days_per_year).floor() as i64
    }

    /// Solar year containing a day (O(1) with fix-ups).
    pub fn year_of_day(&self, day: i64) -> i64 {
        let mut y = (day as f64 / self.days_per_year).floor() as i64;
        for _ in 0..FIXUP_STEPS {
            if y < i64::MAX - 1 && self.year_start(y + 1) <= day {
                y += 1;
            } else {
                break;
            }
        }
        for _ in 0..FIXUP_STEPS {
            if y > i64::MIN + 1 && self.year_start(y) > day {
                y -= 1;
            } else {
                break;
            }
        }
        y
    }

    fn syn_days(&self) -> Option<(f64, f64)> {
        Some((self.synodic_s? / self.day_s, self.new_moon0_s? / self.day_s))
    }

    /// First day of lunation k (lunar kinds): the day containing mean new moon k.
    pub fn lunation_start(&self, k: i64) -> i64 {
        match self.syn_days() {
            Some((syn, off)) => (off + k as f64 * syn).floor() as i64,
            None => k,
        }
    }

    /// Lunation containing a day.
    pub fn lunation_of_day(&self, day: i64) -> i64 {
        let Some((syn, off)) = self.syn_days() else {
            return day;
        };
        let mut k = ((day as f64 + 0.5 - off) / syn).floor() as i64;
        for _ in 0..FIXUP_STEPS {
            if k < i64::MAX - 1 && self.lunation_start(k + 1) <= day {
                k += 1;
            } else {
                break;
            }
        }
        for _ in 0..FIXUP_STEPS {
            if k > i64::MIN + 1 && self.lunation_start(k) > day {
                k -= 1;
            } else {
                break;
            }
        }
        k
    }

    /// First lunation of solar year y (lunisolar): the first lunation starting on or after year_start(y).
    fn lunisolar_first(&self, y: i64) -> i64 {
        let ys = self.year_start(y);
        let mut k = self.lunation_of_day(ys);
        if self.lunation_start(k) < ys {
            k += 1;
        }
        k
    }

    /// Weekday of a day index: day mod week_len.
    pub fn weekday(&self, day: i64) -> u32 {
        day.rem_euclid(i64::from(self.week_len)) as u32
    }

    /// The date at (t, lon) (p3 3.7; other kinds [NEW]).
    pub fn date_at(&self, t_s: f64, lon_deg: f64) -> SkyResult<CalendarDate> {
        let t = fin(t_s, "t")?;
        let lon = within(lon_deg, -360.0, 360.0, "lon_deg")?;
        let x = (t + self.lon_shift_s(lon)) / self.day_s;
        if !(x.abs() <= MAX_CALENDAR_DAYS) {
            return Err(crate::error::invalid(
                "t",
                "beyond the calendar range (|day| > 2^50)",
            ));
        }
        let (day, frac) = self.day_index_at(t, lon);
        let (year, month, months_in_year, dom, doy, diy, dim) = match self.kind {
            CalendarKind::SolarUniform => {
                let year = self.year_of_day(day);
                let ys = self.year_start(year);
                let length = self.year_start(year + 1) - ys;
                let doy = day - ys;
                let months = i64::from(self.months).min(length.max(1));
                let start = |m: i64| (m * length).div_euclid(months);
                let mut month = ((doy * months).div_euclid(length.max(1))).min(months - 1);
                while month > 0 && start(month) > doy {
                    month -= 1;
                }
                while month < months - 1 && start(month + 1) <= doy {
                    month += 1;
                }
                (
                    year,
                    month,
                    months,
                    doy - start(month),
                    doy,
                    length,
                    start(month + 1) - start(month),
                )
            }
            CalendarKind::Lunar => {
                let k = self.lunation_of_day(day);
                let per = i64::from(self.months.max(1));
                let year = k.div_euclid(per);
                let month = k.rem_euclid(per);
                let ys = self.lunation_start(year * per);
                let ye = self.lunation_start((year + 1) * per);
                let ms = self.lunation_start(k);
                let me = self.lunation_start(k + 1);
                (year, month, per, day - ms, day - ys, ye - ys, me - ms)
            }
            CalendarKind::Lunisolar => {
                let k = self.lunation_of_day(day);
                let mut year = self.year_of_day(self.lunation_start(k));
                for _ in 0..FIXUP_STEPS {
                    if self.lunisolar_first(year) > k {
                        year -= 1;
                    } else {
                        break;
                    }
                }
                for _ in 0..FIXUP_STEPS {
                    if self.lunisolar_first(year + 1) <= k {
                        year += 1;
                    } else {
                        break;
                    }
                }
                let k0 = self.lunisolar_first(year);
                let k1 = self.lunisolar_first(year + 1);
                let ys = self.lunation_start(k0);
                let ye = self.lunation_start(k1);
                let ms = self.lunation_start(k);
                let me = self.lunation_start(k + 1);
                (year, k - k0, k1 - k0, day - ms, day - ys, ye - ys, me - ms)
            }
        };
        let hours = frac * 24.0;
        let hour = hours.floor().clamp(0.0, 23.0);
        let mins = (hours - hour) * 60.0;
        let minute = mins.floor().clamp(0.0, 59.0);
        let second = (mins - minute) * 60.0;
        Ok(CalendarDate {
            year,
            month: month as u32,
            months_in_year: months_in_year as u32,
            day_of_month: dom as u32,
            day_of_year: doy as u32,
            days_in_year: diy as u32,
            day_index: day,
            hour: hour as u32,
            minute: minute as u32,
            second,
            day_fraction: frac,
            conventional_day: self.conventional_day,
            weekday: self.weekday(day),
            days_in_month: dim as u32,
        })
    }

    /// The we-core local clock of a site at `lon_deg` (world local days come from this calendar).
    pub fn day_clock(&self, epoch: Epoch, lon_deg: f64) -> SkyResult<DayClock> {
        let lon = fin(lon_deg, "lon_deg")?;
        let ms = math::round_half_even(self.day_s * 1000.0).max(1.0);
        // DayClock shifts by lon/360 of the span it is given (the packed calendar day); scale the
        // longitude so the shift is one solar cycle, as in `lon_shift_s`.
        let eff = math::wrap_pm180(self.sign * lon) / f64::from(self.solar_cycles.max(1));
        Ok(DayClock::new(epoch.origin, Span::ms(ms as i64), eff)?)
    }

    /// Time base of this calendar for an epoch.
    pub fn time_base(&self, epoch: Epoch) -> TimeBase {
        TimeBase {
            epoch,
            equinox_offset_s: self.equinox_offset_s,
        }
    }
}

/// The p3 calendar date (SolarUniform) without building a `Calendar` by hand.
pub fn calendar_at(sys: &PlanetSystem, t_s: f64, lon_deg: f64) -> SkyResult<CalendarDate> {
    Calendar::new(sys, CalendarConfig::default()).date_at(t_s, lon_deg)
}

/// Oracle time bases from the world clock (ARCHITECTURE.md 5.2): sky and tides in seconds since the
/// epoch, weather in hours since the last northern vernal equinox at or before the epoch.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimeBase {
    pub epoch: Epoch,
    pub equinox_offset_s: f64,
}

impl TimeBase {
    /// Seconds since the epoch (sky, tides).
    pub fn sky_t(&self, at: Instant) -> f64 {
        self.epoch.seconds(at)
    }
    /// Weather hours (hour 0 = northern vernal equinox).
    pub fn weather_h(&self, at: Instant) -> f64 {
        (self.epoch.seconds(at) - self.equinox_offset_s) / 3600.0
    }
    /// floor(weather hours).
    pub fn weather_hour_index(&self, at: Instant) -> i64 {
        self.weather_h(at).floor() as i64
    }
    /// Index of the first weather hour that begins at or after `at`: the exact partner of
    /// `instant_of_weather_h`. Asked at both ends of a day, neighbouring days share out the hours.
    pub fn weather_hour_from(&self, at: Instant) -> i64 {
        self.weather_hour_index(at.saturating_add(Span::ms(-1))) + 1
    }
    /// The instant of sky time t.
    pub fn instant_of_sky_t(&self, t_s: f64) -> SkyResult<Instant> {
        Ok(self.epoch.instant_at_seconds(t_s)?)
    }
    /// The instant a weather hour begins: the first whole millisecond whose `weather_h` is >= h, so
    /// `weather_hour_index(instant_of_weather_h(k as f64)) == k` despite the fractional equinox offset.
    pub fn instant_of_weather_h(&self, h: f64) -> SkyResult<Instant> {
        let h = fin(h, "weather_h")?;
        let t = h * 3600.0 + self.equinox_offset_s;
        let mut at = self
            .instant_of_sky_t(t)
            .map_err(|_| SkyError::Time(we_core::time::TimeError::OutOfRange))?;
        // Rounding to the millisecond grid can land just before h; step forward (at most a few ms).
        for _ in 0..4 {
            if self.weather_h(at) >= h {
                break;
            }
            at = at
                .checked_add(Span::ms(1))
                .ok_or(SkyError::Time(we_core::time::TimeError::OutOfRange))?;
        }
        Ok(at)
    }
}
