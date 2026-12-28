//! The world clock and oracle time bases (ARCHITECTURE.md 5.2, critic correction C4).
//!
//! * `Instant { minute: i64, ms: u16 }`: minute 0 is the start of the timeline. The whole timeline of
//!   1e13 standard years fits in i64 minutes (5.256e18 < 9.22e18).
//! * `Span`: signed duration in integer milliseconds (about +-2.9e8 standard years).
//! * Oracle time bases are derived through `Epoch`, never stored.
//! * Two year constants, never mixed (C4): `STD_YEAR_MIN = 525_600` (365 d: ages, lifespans, timeline
//!   year index, polity years, knowledge) and `JULIAN_YEAR_S = 31_557_600` (365.25 d: every physical rate
//!   or age "per year": orbits, stars, cataclysm and hazard rates, river discharge).

use crate::math;
use serde::{Deserialize, Serialize};

pub const MS_PER_SECOND: i64 = 1_000;
pub const MS_PER_MINUTE: i64 = 60_000;
pub const MINUTES_PER_HOUR: i64 = 60;
pub const STD_DAY_MINUTES: i64 = 1_440;
/// The standard year (365 d): ages, lifespans and timeline years (s02 2.2: sim.core.MINUTES).
pub const MINUTES_PER_YEAR: i64 = 525_600;
/// Alias of `MINUTES_PER_YEAR` under the name of critic correction C4.
pub const STD_YEAR_MIN: i64 = MINUTES_PER_YEAR;
/// Seconds of a standard year.
pub const SECONDS_PER_YEAR: f64 = 31_536_000.0;
/// Seconds of a Julian year (365.25 d): physical rates and ages per year (C4).
pub const JULIAN_YEAR_SECONDS: f64 = 31_557_600.0;
/// Alias of `JULIAN_YEAR_SECONDS` under the name of critic correction C4.
pub const JULIAN_YEAR_S: f64 = JULIAN_YEAR_SECONDS;
/// End of the timeline in standard years (s02 2.2 UNIVERSE_AGE).
pub const TIMELINE_END_YEARS: f64 = 1.0e13;
const MS_PER_YEAR: i64 = MINUTES_PER_YEAR * MS_PER_MINUTE;
const MS_PER_HOUR: i64 = MS_PER_MINUTE * MINUTES_PER_HOUR;

/// Why a time value was rejected.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum TimeError {
    #[error("time value is not finite")]
    NonFinite,
    #[error("time value is negative")]
    Negative,
    #[error("time value out of range")]
    OutOfRange,
    #[error("millisecond field must be in 0..60000")]
    BadMs,
}

/// Whole minutes since the start of the timeline.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(transparent)]
pub struct Minute(pub i64);

impl Minute {
    /// Timeline year index: `div_euclid(MINUTES_PER_YEAR)` (Python `//`).
    pub fn year(self) -> i64 {
        self.0.div_euclid(MINUTES_PER_YEAR)
    }
    pub fn years_f64(self) -> f64 {
        self.0 as f64 / MINUTES_PER_YEAR as f64
    }
    /// First whole minute at or after `years` standard years. Rejects NaN/inf, negatives, and values
    /// beyond the end of the timeline.
    pub fn from_years_ceil(years: f64) -> Result<Minute, TimeError> {
        if !years.is_finite() {
            return Err(TimeError::NonFinite);
        }
        if years < 0.0 {
            return Err(TimeError::Negative);
        }
        if years > TIMELINE_END_YEARS {
            return Err(TimeError::OutOfRange);
        }
        Ok(Minute((years * MINUTES_PER_YEAR as f64).ceil() as i64))
    }
}

/// A point on the world clock. Total order. `ms` is always in 0..60_000.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(try_from = "InstantRepr", into = "InstantRepr")]
pub struct Instant {
    minute: i64,
    ms: u16,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstantRepr {
    minute: i64,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    ms: u16,
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}

impl TryFrom<InstantRepr> for Instant {
    type Error = TimeError;
    fn try_from(r: InstantRepr) -> Result<Instant, TimeError> {
        Instant::new(r.minute, r.ms)
    }
}
impl From<Instant> for InstantRepr {
    fn from(i: Instant) -> InstantRepr {
        InstantRepr {
            minute: i.minute,
            ms: i.ms,
        }
    }
}

impl Instant {
    pub const ZERO: Instant = Instant { minute: 0, ms: 0 };
    pub const MIN: Instant = Instant {
        minute: i64::MIN,
        ms: 0,
    };
    pub const MAX: Instant = Instant {
        minute: i64::MAX,
        ms: 59_999,
    };

    pub fn new(minute: i64, ms: u16) -> Result<Instant, TimeError> {
        if i64::from(ms) >= MS_PER_MINUTE {
            return Err(TimeError::BadMs);
        }
        Ok(Instant { minute, ms })
    }
    pub fn from_minute(m: Minute) -> Instant {
        Instant { minute: m.0, ms: 0 }
    }
    /// Shorthand for `from_minute(Minute(m))`.
    pub const fn at_minute(m: i64) -> Instant {
        Instant { minute: m, ms: 0 }
    }
    pub fn minute(self) -> Minute {
        Minute(self.minute)
    }
    pub fn ms_in_minute(self) -> u16 {
        self.ms
    }
    pub fn floor_minute(self) -> Instant {
        Instant {
            minute: self.minute,
            ms: 0,
        }
    }
    /// Total milliseconds since the start of the timeline (exact).
    pub fn total_ms(self) -> i128 {
        i128::from(self.minute) * i128::from(MS_PER_MINUTE) + i128::from(self.ms)
    }
    /// From total milliseconds; None outside the representable range.
    pub fn from_total_ms(ms: i128) -> Option<Instant> {
        let m = ms.div_euclid(i128::from(MS_PER_MINUTE));
        let r = ms.rem_euclid(i128::from(MS_PER_MINUTE));
        let minute = i64::try_from(m).ok()?;
        Some(Instant {
            minute,
            ms: r as u16,
        })
    }
    pub fn checked_add(self, d: Span) -> Option<Instant> {
        Instant::from_total_ms(self.total_ms() + i128::from(d.0))
    }
    pub fn saturating_add(self, d: Span) -> Instant {
        self.checked_add(d)
            .unwrap_or(if d.0 < 0 { Instant::MIN } else { Instant::MAX })
    }
    /// `self - earlier`, exact; may be negative; saturates at the Span range.
    pub fn since(self, earlier: Instant) -> Span {
        let d = self.total_ms() - earlier.total_ms();
        Span(d.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64)
    }
    /// Standard years since the timeline start.
    pub fn years_f64(self) -> f64 {
        (self.minute as f64 + f64::from(self.ms) / MS_PER_MINUTE as f64) / MINUTES_PER_YEAR as f64
    }
    /// Timeline year index of this instant.
    pub fn year(self) -> i64 {
        self.minute().year()
    }
}

impl core::ops::Add<Span> for Instant {
    type Output = Instant;
    fn add(self, d: Span) -> Instant {
        self.saturating_add(d)
    }
}
impl core::ops::Sub<Span> for Instant {
    type Output = Instant;
    fn sub(self, d: Span) -> Instant {
        self.saturating_add(Span(d.0.saturating_neg()))
    }
}
impl core::ops::Sub<Instant> for Instant {
    type Output = Span;
    fn sub(self, o: Instant) -> Span {
        self.since(o)
    }
}

impl core::fmt::Display for Instant {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.ms == 0 {
            write!(f, "m{}", self.minute)
        } else {
            write!(f, "m{}+{}ms", self.minute, self.ms)
        }
    }
}

/// Signed duration in milliseconds.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Span(pub i64);

impl Span {
    pub const ZERO: Span = Span(0);
    pub const MAX: Span = Span(i64::MAX);
    pub fn ms(n: i64) -> Span {
        Span(n)
    }
    pub fn seconds(n: i64) -> Span {
        Span(n.saturating_mul(MS_PER_SECOND))
    }
    pub fn minutes(n: i64) -> Span {
        Span(n.saturating_mul(MS_PER_MINUTE))
    }
    pub fn hours(n: i64) -> Span {
        Span(n.saturating_mul(MS_PER_HOUR))
    }
    pub fn std_days(n: i64) -> Span {
        Span(n.saturating_mul(STD_DAY_MINUTES * MS_PER_MINUTE))
    }
    /// Standard years, checked (ARCHITECTURE.md 6 sketch): None beyond the Span range of about
    /// +-2.9e8 years. Same as `checked_years`; use `saturating_years` to clamp instead.
    pub fn years(n: i64) -> Option<Span> {
        Span::checked_years(n)
    }
    /// Standard years; None if out of the Span range.
    pub fn checked_years(n: i64) -> Option<Span> {
        n.checked_mul(MS_PER_YEAR).map(Span)
    }
    /// Standard years, saturating at `Span::MAX` / `Span(i64::MIN)` (about +-2.9e8 years).
    pub fn saturating_years(n: i64) -> Span {
        Span(n.saturating_mul(MS_PER_YEAR))
    }
    /// Seconds rounded half-even to whole milliseconds.
    pub fn from_seconds_f64(s: f64) -> Result<Span, TimeError> {
        if !s.is_finite() {
            return Err(TimeError::NonFinite);
        }
        let ms = math::round_half_even(s * 1000.0);
        if ms < -9.223_372_036_854_775e18 || ms >= 9.223_372_036_854_775e18 {
            return Err(TimeError::OutOfRange);
        }
        Ok(Span(ms as i64))
    }
    pub fn as_ms(self) -> i64 {
        self.0
    }
    pub fn as_seconds_f64(self) -> f64 {
        self.0 as f64 / 1000.0
    }
    pub fn as_minutes_floor(self) -> i64 {
        self.0.div_euclid(MS_PER_MINUTE)
    }
    pub fn as_minutes_ceil(self) -> i64 {
        let q = self.0.div_euclid(MS_PER_MINUTE);
        if self.0.rem_euclid(MS_PER_MINUTE) == 0 {
            q
        } else {
            q + 1
        }
    }
    pub fn is_negative(self) -> bool {
        self.0 < 0
    }
}

impl core::ops::Add for Span {
    type Output = Span;
    fn add(self, o: Span) -> Span {
        Span(self.0.saturating_add(o.0))
    }
}
impl core::ops::Sub for Span {
    type Output = Span;
    fn sub(self, o: Span) -> Span {
        Span(self.0.saturating_sub(o.0))
    }
}
impl core::ops::Neg for Span {
    type Output = Span;
    fn neg(self) -> Span {
        Span(self.0.saturating_neg())
    }
}
impl core::ops::Mul<i64> for Span {
    type Output = Span;
    fn mul(self, k: i64) -> Span {
        Span(self.0.saturating_mul(k))
    }
}

/// The world's reference instant: t = 0 for sky, tides, weather and orbits.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Epoch {
    pub origin: Instant,
}

impl Epoch {
    pub fn new(origin: Instant) -> Epoch {
        Epoch { origin }
    }
    fn delta_ms(&self, at: Instant) -> i128 {
        at.total_ms() - self.origin.total_ms()
    }
    /// Seconds since the epoch: exact integer difference, then f64.
    pub fn seconds(&self, at: Instant) -> f64 {
        self.delta_ms(at) as f64 / 1000.0
    }
    pub fn hours(&self, at: Instant) -> f64 {
        self.delta_ms(at) as f64 / MS_PER_HOUR as f64
    }
    /// floor(hours since epoch).
    pub fn hour_index(&self, at: Instant) -> i64 {
        let h = self.delta_ms(at).div_euclid(i128::from(MS_PER_HOUR));
        h.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    }
    /// Standard years (365 d) since the epoch: society, persons, knowledge.
    pub fn std_years(&self, at: Instant) -> f64 {
        self.delta_ms(at) as f64 / MS_PER_YEAR as f64
    }
    /// Julian years (365.25 d) since the epoch: orbits, stars, cosmos, hazards (C4).
    pub fn julian_years(&self, at: Instant) -> f64 {
        self.delta_ms(at) as f64 / (JULIAN_YEAR_SECONDS * 1000.0)
    }
    /// The instant `t_s` seconds after the epoch, rounded half-even to the millisecond.
    pub fn instant_at_seconds(&self, t_s: f64) -> Result<Instant, TimeError> {
        let d = Span::from_seconds_f64(t_s)?;
        self.origin.checked_add(d).ok_or(TimeError::OutOfRange)
    }
}

/// Double-double cosmic time in standard years, for the stars model far beyond the world clock.
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CosmicTime {
    pub hi: f64,
    pub lo: f64,
}

fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let bb = s - a;
    let err = (a - (s - bb)) + (b - bb);
    (s, err)
}

impl CosmicTime {
    pub fn from_years(y: f64) -> CosmicTime {
        CosmicTime { hi: y, lo: 0.0 }
    }
    /// Exact split: whole standard years plus the fraction of the year.
    pub fn from_instant(at: Instant) -> CosmicTime {
        let ms = at.total_ms();
        let whole = ms.div_euclid(i128::from(MS_PER_YEAR));
        let rest = ms.rem_euclid(i128::from(MS_PER_YEAR));
        CosmicTime::from_years(whole as f64).add_years(rest as f64 / MS_PER_YEAR as f64)
    }
    /// Exact two-sum accumulation.
    pub fn add_years(self, dy: f64) -> CosmicTime {
        let (s, e) = two_sum(self.hi, dy);
        let (hi, lo) = two_sum(s, e + self.lo);
        CosmicTime { hi, lo }
    }
    pub fn years(self) -> f64 {
        self.hi + self.lo
    }
    /// Difference `self - other` in years, computed in double-double.
    pub fn minus(self, other: CosmicTime) -> f64 {
        let (s, e) = two_sum(self.hi, -other.hi);
        s + (e + self.lo - other.lo)
    }
}

/// A local solar day index of one site.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct LocalDay(pub i64);

impl crate::rng::KeyPart for LocalDay {
    fn absorb(&self, h: &mut crate::rng::KeyHasher) {
        h.tag(crate::rng::tag::LOCAL_DAY);
        h.sint(self.0)
    }
}

/// Local solar time: day index, minute of that day, and the day length in whole minutes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalTime {
    pub day: LocalDay,
    pub minute: u32,
    pub day_minutes: u32,
}

impl LocalTime {
    /// Standard minute of the local day (0..1440): `minute * 1440 / day_minutes`.
    pub fn to_std(&self) -> u16 {
        let dm = u64::from(self.day_minutes.max(1));
        ((u64::from(self.minute) * STD_DAY_MINUTES as u64 / dm).min(STD_DAY_MINUTES as u64 - 1))
            as u16
    }
    /// Local minute of a standard minute: `std * day_minutes / 1440`.
    pub fn from_std(std_minute: u16, day_minutes: u32) -> u32 {
        (u64::from(std_minute) * u64::from(day_minutes) / STD_DAY_MINUTES as u64) as u32
    }
    /// Day of a 7-day week: `(day + week_offset) mod 7`.
    pub fn weekday(&self, week_offset: u8) -> u8 {
        (self.day.0 + i64::from(week_offset)).rem_euclid(7) as u8
    }
}

/// Local solar time of one site on one planet. The longitude is that of the site concerned, not of
/// a global focus (fixes w1 7.12).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DayClock {
    pub epoch: Instant,
    pub solar_day: Span,
    pub lon_deg: f64,
}

impl DayClock {
    pub fn new(epoch: Instant, solar_day: Span, lon_deg: f64) -> Result<DayClock, TimeError> {
        if !lon_deg.is_finite() {
            return Err(TimeError::NonFinite);
        }
        if solar_day.0 <= 0 {
            return Err(TimeError::Negative);
        }
        Ok(DayClock {
            epoch,
            solar_day,
            lon_deg,
        })
    }
    /// `max(1, round(solar_day in minutes))`. Only the scale of `LocalTime::to_std` / `from_std`:
    /// day index and minute of day are computed from exact milliseconds, never from this.
    /// Also the nominal grid of the hazard ledger (`ledger_minute`).
    pub fn day_minutes(&self) -> u32 {
        let m = math::round_half_even(self.solar_day.0 as f64 / MS_PER_MINUTE as f64);
        m.clamp(1.0, f64::from(u32::MAX)) as u32
    }
    /// Offset of local time from epoch time in milliseconds: `round(lon / 360 * solar_day_ms)`
    /// (half-even), with lon wrapped to [-180, 180).
    pub fn offset_ms(&self) -> i64 {
        let x =
            math::round_half_even(math::wrap_pm180(self.lon_deg) / 360.0 * self.solar_day.0 as f64);
        x.clamp(-9.0e18, 9.0e18) as i64
    }
    /// Milliseconds of local solar time since local day 0 began (exact integer arithmetic).
    fn local_ms(&self, at: Instant) -> i128 {
        at.total_ms() - self.epoch.total_ms() + i128::from(self.offset_ms())
    }
    /// Local solar time at `at`: `t = at - epoch + offset` in exact ms; `day = t div solar_day`,
    /// `minute = (t mod solar_day) / 60 000` (clamped below `day_minutes`). No drift however many
    /// days pass, whether or not the day is a whole number of minutes.
    pub fn local(&self, at: Instant) -> LocalTime {
        let sd = i128::from(self.solar_day.0.max(1));
        let t = self.local_ms(at);
        let day = t
            .div_euclid(sd)
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        let dm = self.day_minutes();
        let minute = (t.rem_euclid(sd) / i128::from(MS_PER_MINUTE)) as u64;
        LocalTime {
            day: LocalDay(day),
            minute: minute.min(u64::from(dm.saturating_sub(1))) as u32,
            day_minutes: dm,
        }
    }
    /// The instant local day `day` starts: `epoch + day * solar_day - offset`, exact in ms
    /// (saturating at the ends of the timeline).
    pub fn day_start(&self, day: LocalDay) -> Instant {
        let sd = i128::from(self.solar_day.0.max(1));
        let ms = i128::from(day.0) * sd - i128::from(self.offset_ms()) + self.epoch.total_ms();
        Instant::from_total_ms(ms).unwrap_or(if ms < 0 { Instant::MIN } else { Instant::MAX })
    }
    /// Minute on the nominal ledger scale: day * day_minutes + minute of the day.
    pub fn ledger_minute(&self, at: Instant) -> i64 {
        let l = self.local(at);
        l.day
            .0
            .saturating_mul(i64::from(l.day_minutes))
            .saturating_add(i64::from(l.minute))
    }
    /// The instant of a ledger minute; a minute beyond the end of its day belongs to the next days.
    pub fn ledger_instant(&self, m: i64) -> Instant {
        let dm = i64::from(self.day_minutes());
        self.day_start(LocalDay(m.div_euclid(dm)))
            .saturating_add(Span::minutes(m.rem_euclid(dm)))
    }
    /// Start instants of every local day in (from, to]. The fixed integration boundaries of daily systems.
    pub fn days_between(
        &self,
        from: Instant,
        to: Instant,
    ) -> impl Iterator<Item = (LocalDay, Instant)> {
        let clock = *self;
        let (d0, d1) = if to <= from {
            (1, 0)
        } else {
            (
                self.local(from).day.0.saturating_add(1),
                self.local(to).day.0,
            )
        };
        (d0..=d1).map(move |d| (LocalDay(d), clock.day_start(LocalDay(d))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ledger_grid_keeps_to_the_exact_days() {
        // 23.7123 h: 1422.738 minutes, 1423 on the nominal grid.
        let clock = DayClock::new(Instant::ZERO, Span::ms(85_364_280), 0.0).unwrap();
        assert_eq!(clock.day_minutes(), 1423);
        for m in -5000..5000 {
            assert_eq!(clock.ledger_minute(clock.ledger_instant(m)), m);
        }
        for (world, ledger) in [(1422, 1422), (1423, 1423), (5690, 5690), (5691, 5692)] {
            assert_eq!(
                clock.ledger_minute(Instant::at_minute(world)),
                ledger,
                "world minute {world}"
            );
        }
        // 2700 days on, the grid has not moved away from the days.
        let far = clock.ledger_instant(3_842_100);
        assert_eq!(far, clock.day_start(LocalDay(2700)));
        assert_eq!(far.since(Instant::ZERO), Span::ms(230_483_556_000));
    }

    #[test]
    fn minute_years() {
        assert_eq!(Minute(525_599).year(), 0);
        assert_eq!(Minute(525_600).year(), 1);
        assert_eq!(Minute(-1).year(), -1);
        assert_eq!(Minute(3 * 525_600 + 5).year(), 3);
        assert_eq!(Minute::from_years_ceil(1.0).unwrap(), Minute(525_600));
        assert_eq!(Minute::from_years_ceil(1e-9).unwrap(), Minute(1));
        assert_eq!(Minute::from_years_ceil(-1.0), Err(TimeError::Negative));
        assert_eq!(Minute::from_years_ceil(f64::NAN), Err(TimeError::NonFinite));
        assert_eq!(Minute::from_years_ceil(2e13), Err(TimeError::OutOfRange));
        assert!(Minute::from_years_ceil(1e13).unwrap().0 < i64::MAX);
    }

    #[test]
    fn instant_arithmetic() {
        assert_eq!(Instant::new(0, 60_000), Err(TimeError::BadMs));
        let a = Instant::new(10, 59_999).unwrap();
        let b = a.checked_add(Span::ms(1)).unwrap();
        assert_eq!((b.minute(), b.ms_in_minute()), (Minute(11), 0));
        let c = Instant::ZERO.checked_add(Span::ms(-1)).unwrap();
        assert_eq!((c.minute().0, c.ms_in_minute()), (-1, 59_999));
        assert_eq!(b.since(a), Span::ms(1));
        assert_eq!(a.since(b), Span::ms(-1));
        assert!(a < b && c < Instant::ZERO);
        assert_eq!(Instant::MAX.checked_add(Span::ms(1)), None);
        assert_eq!(Instant::MAX.saturating_add(Span::ms(1)), Instant::MAX);
        assert_eq!(a.floor_minute(), Instant::at_minute(10));
        assert_eq!(Instant::at_minute(525_600).years_f64(), 1.0);
        let j = serde_json::to_string(&a).unwrap();
        assert_eq!(j, "{\"minute\":10,\"ms\":59999}");
        assert_eq!(serde_json::from_str::<Instant>(&j).unwrap(), a);
        assert_eq!(
            serde_json::to_string(&Instant::at_minute(3)).unwrap(),
            "{\"minute\":3}"
        );
        assert!(serde_json::from_str::<Instant>("{\"minute\":1,\"ms\":60000}").is_err());
        assert!(serde_json::from_str::<Instant>("{\"minute\":1,\"x\":0}").is_err());
    }

    #[test]
    fn spans() {
        assert_eq!(
            Span::from_seconds_f64(1.0005).unwrap(),
            Span::ms(1000),
            "half-even at the tie is below in binary or even"
        );
        assert_eq!(Span::from_seconds_f64(0.0025).unwrap(), Span::ms(2));
        assert_eq!(
            Span::from_seconds_f64(f64::INFINITY),
            Err(TimeError::NonFinite)
        );
        assert_eq!(Span::from_seconds_f64(1e30), Err(TimeError::OutOfRange));
        assert_eq!(Span::ms(61_000).as_minutes_floor(), 1);
        assert_eq!(Span::ms(61_000).as_minutes_ceil(), 2);
        assert_eq!(Span::ms(-1).as_minutes_floor(), -1);
        assert_eq!(Span::ms(-1).as_minutes_ceil(), 0);
        assert_eq!(Span::minutes(2).as_minutes_ceil(), 2);
        assert_eq!(Span::years(1), Some(Span::minutes(525_600)));
        assert_eq!(Span::checked_years(1_000_000_000), None);
        assert_eq!(
            Span::years(1_000_000_000),
            None,
            "checked, never silently saturated"
        );
        assert_eq!(Span::saturating_years(1_000_000_000), Span::MAX);
        assert_eq!(Span::saturating_years(-1_000_000_000), Span(i64::MIN));
        assert_eq!(Span::hours(1).as_seconds_f64(), 3600.0);
    }

    #[test]
    fn epoch_conversions() {
        let e = Epoch::new(Instant::at_minute(1_000));
        let t = Instant::at_minute(1_000 + 90);
        assert_eq!(e.seconds(t), 5400.0);
        assert_eq!(e.hours(t), 1.5);
        assert_eq!(e.hour_index(t), 1);
        assert_eq!(e.hour_index(Instant::at_minute(999)), -1);
        assert_eq!(e.std_years(Instant::at_minute(1_000 + 525_600)), 1.0);
        assert!((e.julian_years(Instant::at_minute(1_000 + 525_960)) - 1.0).abs() < 1e-15);
        assert_eq!(e.instant_at_seconds(5400.0).unwrap(), t);
        assert!(e.instant_at_seconds(f64::NAN).is_err());
        // exactness far along the timeline
        let far = Epoch::new(Instant::at_minute(5_000_000_000_000_000_000));
        assert_eq!(
            far.seconds(Instant::at_minute(5_000_000_000_000_000_001)),
            60.0
        );
    }

    #[test]
    fn cosmic_time() {
        let t = CosmicTime::from_years(1e10).add_years(1e-7);
        assert_eq!(t.minus(CosmicTime::from_years(1e10)), 1e-7);
        let i = Instant::at_minute(525_600 * 3 + 262_800);
        assert_eq!(CosmicTime::from_instant(i).years(), 3.5);
    }

    #[test]
    fn day_clock_w1_cases() {
        // w1 3.1: lon 90, 24 h day: minute 1079 -> local 1439 of day 0, minute 1080 -> local 0 of day 1.
        let c = DayClock::new(Instant::ZERO, Span::hours(24), 90.0).unwrap();
        let l = c.local(Instant::at_minute(1079));
        assert_eq!((l.day, l.minute), (LocalDay(0), 1439));
        let l = c.local(Instant::at_minute(1080));
        assert_eq!((l.day, l.minute), (LocalDay(1), 0));
        assert_eq!(c.day_start(LocalDay(1)), Instant::at_minute(1080));
        assert_eq!(c.local(c.day_start(LocalDay(7))).minute, 0);
        assert!(DayClock::new(Instant::ZERO, Span::ZERO, 0.0).is_err());
        assert!(DayClock::new(Instant::ZERO, Span::hours(1), f64::NAN).is_err());
    }

    #[test]
    fn day_clock_non_earth_day_and_std_minutes() {
        // 30-hour solar day.
        let c = DayClock::new(Instant::ZERO, Span::hours(30), -45.0).unwrap();
        assert_eq!(c.day_minutes(), 1800);
        let l = c.local(Instant::at_minute(0));
        assert_eq!((l.day, l.minute), (LocalDay(-1), 1575));
        let noon = LocalTime {
            day: LocalDay(0),
            minute: 900,
            day_minutes: 1800,
        };
        assert_eq!(noon.to_std(), 720);
        assert_eq!(LocalTime::from_std(720, 1800), 900);
        assert_eq!(noon.weekday(0), 0);
        assert_eq!(
            LocalTime {
                day: LocalDay(-1),
                minute: 0,
                day_minutes: 1
            }
            .weekday(0),
            6
        );
    }

    #[test]
    fn day_clock_does_not_drift_over_ten_thousand_days() {
        // Mars-like sol: 88 775 244 ms = 1479.5874 min (not a whole number of minutes).
        let sol = Span::ms(88_775_244);
        let epoch = Instant::new(1_234, 567).unwrap();
        let c = DayClock::new(epoch, sol, 0.0).unwrap();
        assert_eq!(c.day_minutes(), 1480);
        for k in [0i64, 1, 999, 1000, 1800, 5_000, 10_000] {
            let at = epoch.checked_add(Span::ms(k * sol.0)).unwrap();
            let l = c.local(at);
            assert_eq!((l.day, l.minute), (LocalDay(k), 0), "sol {k}");
            assert_eq!(c.day_start(LocalDay(k)), at);
            // one ms before the start is the last minute of the previous day
            let before = c.local(at.checked_add(Span::ms(-1)).unwrap());
            assert_eq!(before.day, LocalDay(k - 1));
            assert_eq!(before.minute, 1479);
            // local noon stays at noon: half a sol later is std minute 720 (+-1)
            let noon = c.local(at.checked_add(Span::ms(sol.0 / 2)).unwrap());
            assert_eq!(noon.day, LocalDay(k));
            assert!(
                (i32::from(noon.to_std()) - 720).abs() <= 1,
                "{}",
                noon.to_std()
            );
        }
        // with a longitude the same holds relative to the shifted start
        let c2 = DayClock::new(epoch, sol, 123.4).unwrap();
        for k in [-3i64, 0, 10_000] {
            let s = c2.day_start(LocalDay(k));
            assert_eq!((c2.local(s).day, c2.local(s).minute), (LocalDay(k), 0));
        }
        // the ms part of `at` and of the epoch count
        let c3 = DayClock::new(Instant::new(0, 30_000).unwrap(), Span::hours(24), 0.0).unwrap();
        assert_eq!(c3.local(Instant::new(1, 29_999).unwrap()).minute, 0);
        assert_eq!(c3.local(Instant::new(1, 30_000).unwrap()).minute, 1);
        assert_eq!(c3.local(Instant::new(0, 29_999).unwrap()).day, LocalDay(-1));
    }

    #[test]
    fn days_between_split_invariance() {
        let c = DayClock::new(Instant::at_minute(17), Span::ms(86_400_000 + 37_000), 33.3).unwrap();
        let all: Vec<_> = c
            .days_between(Instant::at_minute(0), Instant::at_minute(20_000))
            .collect();
        let mut parts = Vec::new();
        let cuts = [0, 1, 1440, 1441, 5000, 9999, 20_000];
        for w in cuts.windows(2) {
            parts.extend(c.days_between(Instant::at_minute(w[0]), Instant::at_minute(w[1])));
        }
        assert_eq!(all, parts);
        assert_eq!(all.len(), 13);
        for (d, start) in &all {
            assert_eq!(c.local(*start).day, *d);
            assert_eq!(c.local(*start).minute, 0);
        }
        assert_eq!(
            c.days_between(Instant::at_minute(5), Instant::at_minute(5))
                .count(),
            0
        );
    }
}
