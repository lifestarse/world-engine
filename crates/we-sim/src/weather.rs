//! Weather bridge (w1 3.27, ARCHITECTURE.md 5.2): [`EngineWeather`] reads the planet's
//! `we_sky` weather engine through the world clock and implements [`WeatherOracle`], including the
//! hourly rows and month climate that the local hazard stepper needs. Every value is read from the
//! engine; a failed read is None (a gap), never a default sky.
use crate::oracles::{WeatherOracle, WeatherSample};
use std::sync::Arc;
use we_core::time::{Epoch, Instant};
use we_hazards::local::{HazardHour, MonthClimate};
use we_sky::calendar::TimeBase;
use we_sky::weather::engine::{HourWeather, WeatherEngine, WeatherPoint};

/// The planet's weather engine read through the world's time base.
#[derive(Clone)]
pub struct EngineWeather {
    pub engine: Arc<WeatherEngine>,
    pub base: TimeBase,
}

impl std::fmt::Debug for EngineWeather {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineWeather").field("base", &self.base).finish()
    }
}

impl EngineWeather {
    pub fn new(engine: Arc<WeatherEngine>, base: TimeBase) -> EngineWeather {
        EngineWeather { engine, base }
    }
    /// The weather of a planet model under the world epoch (the model's single calendar gives the
    /// equinox offset of the weather hours).
    pub fn from_model(model: &we_cosmos::assembly::PlanetModel, epoch: Epoch) -> EngineWeather {
        EngineWeather { engine: model.weather.clone(), base: model.calendar.time_base(epoch) }
    }
    /// Full hourly row at a point (for callers that need more than a [`WeatherSample`]).
    pub fn hour(&self, lat: f64, lon: f64, at: Instant) -> Option<HourWeather> {
        self.engine.hour_at(&self.base, WeatherPoint::new(lat, lon), at).ok()
    }
}

/// The plain sample of an hourly row: relative humidity and cloud as fractions 0..=1.
pub fn sample_of(h: &HourWeather) -> Option<WeatherSample> {
    let ok = [h.temp_c, h.rh_pct, h.wind_ms, h.cloud, h.precip_mm].iter().all(|x| x.is_finite());
    if !ok {
        return None;
    }
    Some(WeatherSample { air_c: h.temp_c, rh: (h.rh_pct / 100.0).clamp(0.0, 1.0), wind_m_s: h.wind_ms.max(0.0), cloud: h.cloud.clamp(0.0, 1.0), precip_mm_h: h.precip_mm.max(0.0), snow_mm_h: h.snow_mm.clamp(0.0, h.precip_mm.max(0.0)), fog: h.fog })
}

impl WeatherOracle for EngineWeather {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        sample_of(&self.hour(lat, lon, at)?)
    }
    fn hazard_hours(&self, lat: f64, lon: f64, start: Instant, hours: u32) -> Option<Vec<HazardHour>> {
        let i0 = self.base.weather_hour_index(start);
        let rows = self.engine.hours(WeatherPoint::new(lat, lon), i0, hours as usize).ok()?;
        Some(rows.iter().map(HazardHour::from).collect())
    }
    fn month_climate(&self, lat: f64, lon: f64, at: Instant) -> Option<MonthClimate> {
        let m = self.engine.month_at(&self.base, WeatherPoint::new(lat, lon), at, false).ok()?;
        if !(m.precip_mm.is_finite() && m.norm_precip_mm.is_finite() && m.spi3.is_finite()) {
            return None;
        }
        Some(MonthClimate { precip_mm: m.precip_mm, norm_precip_mm: m.norm_precip_mm, spi3: m.spi3, months_per_year: f64::from(self.engine.planet().months_per_year) })
    }
    fn pressure_hpa(&self, lat: f64, lon: f64, at: Instant) -> Option<f64> {
        Some(self.hour(lat, lon, at)?.pressure_hpa).filter(|p| p.is_finite() && *p >= 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    fn engine() -> EngineWeather {
        let (c, p) = we_sky::weather::fixtures::earth_like(300);
        let eng = WeatherEngine::new(c, p, Stream::root(WorldSeed(3))).expect("engine");
        EngineWeather::new(Arc::new(eng), TimeBase { epoch: Epoch::default(), equinox_offset_s: 0.0 })
    }

    #[test]
    fn samples_are_the_engine_rows_and_repeatable() {
        let w = engine();
        let at = Instant::from_minute(we_core::time::Minute(60 * 24 * 40 + 13 * 60));
        let a = w.at(45.0, 10.0, at).expect("sample");
        let h = w.hour(45.0, 10.0, at).expect("hour");
        assert_eq!(a.air_c, h.temp_c);
        assert!((0.0..=1.0).contains(&a.rh) && (0.0..=1.0).contains(&a.cloud));
        assert_eq!(w.at(45.0, 10.0, at), Some(a));
        // The fog of the hour comes with it: it darkens the light like a full cover of cloud.
        for fog in [false, true] {
            assert_eq!(sample_of(&HourWeather { fog, ..h }).expect("sample").fog, fog);
        }
        let rows = w.hazard_hours(45.0, 10.0, at, 24).expect("rows");
        assert_eq!(rows.len(), 24);
        assert_eq!(rows[0].temp_c, h.temp_c);
        let m = w.month_climate(45.0, 10.0, at).expect("month");
        assert!(m.norm_precip_mm >= 0.0);
        assert_eq!(m.months_per_year, f64::from(w.engine.planet().months_per_year), "the year of the planet");
        assert_eq!(w.pressure_hpa(45.0, 10.0, at), Some(h.pressure_hpa), "the air of the hour");
    }
}
