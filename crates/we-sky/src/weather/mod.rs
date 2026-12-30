//! The weather engine (spec p4): weather = climate + deterministic anomalies, a pure function of
//! (seed, climate, planet, place, time). Time is weather hours since the northern vernal equinox;
//! `crate::calendar::TimeBase` converts from world instants.

pub mod climate;
pub mod clock;
pub mod engine;
pub mod extras;
pub mod fixtures;
pub mod noise;
pub mod pair;
pub mod physics;
pub mod planet;
pub mod storms;

pub use climate::{ClimateColumns, ClimateMap};
pub use clock::WeatherClock;
pub use engine::{
    DayWeather, HourWeather, MonthWeather, PrecipKind, Spell, SpellEnd, WeatherEngine,
    WeatherInput, WeatherPoint, WeatherState,
};
pub use planet::{CalendarInfo, PlanetParams, WeatherCalendar};
pub use storms::{StormId, StormKind, StormListing};
