//! [NEW] (p4 4, ARCHITECTURE 5.2) Instant-based queries on the weather engine. The engine itself works in
//! weather hours since the northern vernal equinox; a [`WeatherClock`] pairs it with the world's
//! [`TimeBase`] so callers can ask "the weather at this Instant" without converting by hand.
//!
//! Every method is a thin, exact wrapper: `clock.hour(p, at)` is `engine.hour(p, base.weather_h(at))`,
//! the day of an instant is `floor(weather_h / day_h)`, its month is `month_of_day(day)`.

use crate::calendar::TimeBase;
use crate::error::SkyResult;
use crate::weather::engine::{DayWeather, HourWeather, MonthWeather, WeatherEngine, WeatherPoint};
use crate::weather::extras::{self, Forecast, WeatherEvent};
use crate::weather::storms::StormListing;
use we_core::time::Instant;

/// A weather engine read through the world clock.
#[derive(Copy, Clone, Debug)]
pub struct WeatherClock<'a> {
    pub engine: &'a WeatherEngine,
    pub base: TimeBase,
}

impl WeatherEngine {
    /// Read this engine through a world time base.
    pub fn clock(&self, base: TimeBase) -> WeatherClock<'_> {
        WeatherClock { engine: self, base }
    }
    /// Weather of the hour containing the instant.
    pub fn hour_at(&self, base: &TimeBase, p: WeatherPoint, at: Instant) -> SkyResult<HourWeather> {
        self.hour(p, base.weather_h(at))
    }
    /// Weather day containing the instant.
    pub fn day_at(&self, base: &TimeBase, p: WeatherPoint, at: Instant) -> SkyResult<DayWeather> {
        self.day(p, self.day_index_at(base, at) as f64)
    }
    /// Weather month containing the instant.
    pub fn month_at(&self, base: &TimeBase, p: WeatherPoint, at: Instant, detail: bool) -> SkyResult<MonthWeather> {
        self.month(p, self.month_of_day(self.day_index_at(base, at)) as f64, detail)
    }
    /// Storms active at the instant.
    pub fn storms_at_instant(&self, base: &TimeBase, at: Instant) -> SkyResult<Vec<StormListing>> {
        self.storms_at(base.weather_h(at))
    }
    /// Index of the weather day containing the instant: floor(weather_h / day_h).
    pub fn day_index_at(&self, base: &TimeBase, at: Instant) -> i64 {
        base.weather_hour_index(at).div_euclid(i64::from(self.day_h()))
    }
    /// The instant a weather day begins.
    pub fn instant_of_day(&self, base: &TimeBase, day: i64) -> SkyResult<Instant> {
        base.instant_of_weather_h((day * i64::from(self.day_h())) as f64)
    }
}

impl WeatherClock<'_> {
    pub fn hour(&self, p: WeatherPoint, at: Instant) -> SkyResult<HourWeather> {
        self.engine.hour_at(&self.base, p, at)
    }
    pub fn day(&self, p: WeatherPoint, at: Instant) -> SkyResult<DayWeather> {
        self.engine.day_at(&self.base, p, at)
    }
    pub fn month(&self, p: WeatherPoint, at: Instant, detail: bool) -> SkyResult<MonthWeather> {
        self.engine.month_at(&self.base, p, at, detail)
    }
    pub fn storms(&self, at: Instant) -> SkyResult<Vec<StormListing>> {
        self.engine.storms_at_instant(&self.base, at)
    }
    pub fn day_index(&self, at: Instant) -> i64 {
        self.engine.day_index_at(&self.base, at)
    }
    /// Every hour whose start lies in [from, to), oldest first (at most `max` rows).
    pub fn hours_between(&self, p: WeatherPoint, from: Instant, to: Instant, max: usize) -> SkyResult<Vec<HourWeather>> {
        let h0 = self.first_hour_from(from)?;
        let h1 = self.first_hour_from(to)?;
        let n = usize::try_from((h1 - h0).max(0)).unwrap_or(0).min(max);
        self.engine.hours(p, h0, n)
    }
    /// A forecast issued at `issue` for `lead_h` hours ahead (extras::forecast).
    pub fn forecast(&self, p: WeatherPoint, issue: Instant, lead_h: f64, skill: f64) -> SkyResult<Forecast> {
        extras::forecast(self.engine, p, self.base.weather_h(issue), lead_h, skill)
    }
    /// Weather events in [from, to) (extras::events_between).
    pub fn events_between(&self, p: WeatherPoint, radius_km: f64, from: Instant, to: Instant) -> SkyResult<Vec<WeatherEvent>> {
        extras::events_between(self.engine, p, radius_km, self.base.weather_h(from), self.base.weather_h(to))
    }
    /// The first hour whose start instant is at or after `at`.
    fn first_hour_from(&self, at: Instant) -> SkyResult<i64> {
        let k = self.base.weather_hour_index(at);
        Ok(if self.instant_of_hour(k)? >= at { k } else { k + 1 })
    }
    /// The instant a weather hour begins.
    pub fn instant_of_hour(&self, h: i64) -> SkyResult<Instant> {
        self.base.instant_of_weather_h(h as f64)
    }
}
