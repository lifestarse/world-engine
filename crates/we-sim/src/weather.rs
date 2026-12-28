//! Weather bridge (w1 3.27, ARCHITECTURE.md 5.2): [`EngineWeather`] reads the planet's
//! `we_sky` weather engine through the world clock and implements [`WeatherOracle`], including the
//! hourly rows and month climate that the local hazard stepper needs. Every value is read from the
//! engine, in the air the cataclysm schedule leaves (`EngineWeather::under`); a failed read, of the engine or of the
//! schedule, is None (a gap), never a default sky and never the air without the schedule.
use crate::oracles::{AirRow, WeatherOracle, WeatherSample};
use std::sync::Arc;
use we_core::time::{Epoch, Instant};
use we_hazards::cataclysm::{years_of, CataclysmWorld};
use we_hazards::local::{HazardHour, MonthClimate};
use we_sky::calendar::TimeBase;
use we_sky::system::PlanetSystem;
use we_sky::weather::engine::{HourWeather, WeatherEngine, WeatherPoint};

/// The planet's weather engine read through the world's time base.
#[derive(Clone)]
pub struct EngineWeather {
    pub engine: Arc<WeatherEngine>,
    pub base: TimeBase,
    /// \[NEW\] Star and orbit: the sunlight of an hour goes with the distance of the star.
    pub sky: Arc<PlanetSystem>,
    /// \[NEW\] The schedule whose veils, ice and warming change the air; None = none is known.
    pub cataclysm: Option<Arc<CataclysmWorld>>,
}

impl std::fmt::Debug for EngineWeather {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineWeather")
            .field("base", &self.base)
            .field("cataclysm", &self.cataclysm.is_some())
            .finish()
    }
}

impl EngineWeather {
    pub fn new(
        engine: Arc<WeatherEngine>,
        base: TimeBase,
        sky: Arc<PlanetSystem>,
    ) -> EngineWeather {
        EngineWeather {
            engine,
            base,
            sky,
            cataclysm: None,
        }
    }
    /// The weather of a planet model under the world epoch (the model's single calendar gives the
    /// equinox offset of the weather hours). It is the climate alone: a world adds its schedule with `under`.
    pub fn from_model(model: &we_cosmos::assembly::PlanetModel, epoch: Epoch) -> EngineWeather {
        EngineWeather::new(
            model.weather.clone(),
            model.calendar.time_base(epoch),
            model.sky.clone(),
        )
    }
    /// Full hourly row at a point (for callers that need more than a [`WeatherSample`]).
    pub fn hour(&self, lat: f64, lon: f64, at: Instant) -> Option<HourWeather> {
        self.hours(lat, lon, self.base.weather_hour_index(at), 1)
            .ok()?
            .pop()
    }
    /// \[NEW\] This air under the veils, the ice and the warming of a cataclysm schedule. None = no schedule is known.
    #[must_use]
    pub fn under(self, cataclysm: Option<Arc<CataclysmWorld>>) -> EngineWeather {
        EngineWeather { cataclysm, ..self }
    }
    /// Change of the air temperature of one weather day at a point, K. It is taken at the start of the day, so every
    /// caller finds the same air in the same hour.
    fn shift_k(&self, lat: f64, lon: f64, day: i64) -> Result<f64, String> {
        let Some(cw) = self.cataclysm.as_ref() else {
            return Ok(0.0);
        };
        let start = self
            .engine
            .instant_of_day(&self.base, day)
            .map_err(|e| e.to_string())?;
        cw.temperature_anomaly_k(lat, lon, years_of(&self.base.epoch, start))
            .map_err(|e| e.to_string())
    }
    /// \[NEW\] `count` full hourly rows from the weather hour `first` on. The error text says which read failed.
    pub fn hours(
        &self,
        lat: f64,
        lon: f64,
        first: i64,
        count: usize,
    ) -> Result<Vec<HourWeather>, String> {
        let day_h = i64::from(self.engine.day_h());
        let p = WeatherPoint::new(lat, lon);
        let mut rows = Vec::with_capacity(count);
        let mut shift: Option<(i64, f64)> = None;
        for i in 0..count as i64 {
            let hour = first + i;
            let day = hour.div_euclid(day_h);
            let k = match shift {
                Some((d, k)) if d == day => k,
                _ => self.shift_k(lat, lon, day)?,
            };
            shift = Some((day, k));
            rows.push(
                self.engine
                    .hour_shifted(p, hour as f64, k)
                    .map_err(|e| e.to_string())?,
            );
        }
        Ok(rows)
    }
    /// \[NEW\] Sunlight of the weather hour `i` against the mean of the orbit, by the distance of the star at its middle.
    pub fn flux_ratio_of_hour(&self, i: i64) -> f64 {
        we_sky::light::flux_ratio_at(
            &self.sky,
            (i as f64 + 0.5) * 3600.0 + self.base.equinox_offset_s,
        )
    }
}

/// The plain sample of an hourly row: relative humidity and cloud as fractions 0..=1.
pub fn sample_of(h: &HourWeather) -> Option<WeatherSample> {
    let ok = [h.temp_c, h.rh_pct, h.wind_ms, h.cloud, h.precip_mm]
        .iter()
        .all(|x| x.is_finite());
    if !ok {
        return None;
    }
    Some(WeatherSample {
        air_c: h.temp_c,
        rh: (h.rh_pct / 100.0).clamp(0.0, 1.0),
        wind_m_s: h.wind_ms.max(0.0),
        cloud: h.cloud.clamp(0.0, 1.0),
        precip_mm_h: h.precip_mm.max(0.0),
        snow_mm_h: h.snow_mm.clamp(0.0, h.precip_mm.max(0.0)),
        fog: h.fog,
    })
}

/// \[NEW\] The plain sample of a row of the hazard stepper; the same rule as `sample_of`.
pub fn sample_of_row(h: &HazardHour) -> Option<WeatherSample> {
    let ok = [h.temp_c, h.rh_pct, h.wind_ms, h.cloud, h.precip_mm]
        .iter()
        .all(|x| x.is_finite());
    if !ok {
        return None;
    }
    Some(WeatherSample {
        air_c: h.temp_c,
        rh: (h.rh_pct / 100.0).clamp(0.0, 1.0),
        wind_m_s: h.wind_ms.max(0.0),
        cloud: h.cloud.clamp(0.0, 1.0),
        precip_mm_h: h.precip_mm.max(0.0),
        snow_mm_h: h.snow_mm.clamp(0.0, h.precip_mm.max(0.0)),
        fog: h.fog,
    })
}

impl WeatherOracle for EngineWeather {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        sample_of(&self.hour(lat, lon, at)?)
    }
    fn hazard_hours(
        &self,
        lat: f64,
        lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<HazardHour>> {
        let i0 = self.base.weather_hour_index(start);
        let rows = self.hours(lat, lon, i0, hours as usize).ok()?;
        Some(
            rows.iter()
                .zip(i0..)
                .map(|(h, i)| HazardHour::of_hour(h, self.flux_ratio_of_hour(i)))
                .collect(),
        )
    }
    fn hours_in(&self, from: Instant, to: Instant) -> Option<(Instant, u32)> {
        let (i0, i1) = (
            self.base.weather_hour_from(from),
            self.base.weather_hour_from(to),
        );
        Some((
            self.base.instant_of_weather_h(i0 as f64).ok()?,
            u32::try_from((i1 - i0).max(0)).ok()?,
        ))
    }
    fn month_climate(&self, lat: f64, lon: f64, at: Instant) -> Option<MonthClimate> {
        // Rain and its normal only: a change of temperature has nothing to change here.
        let m = self
            .engine
            .month_at(&self.base, WeatherPoint::new(lat, lon), at, false)
            .ok()?;
        if !(m.precip_mm.is_finite() && m.norm_precip_mm.is_finite() && m.spi3.is_finite()) {
            return None;
        }
        Some(MonthClimate {
            precip_mm: m.precip_mm,
            norm_precip_mm: m.norm_precip_mm,
            spi3: m.spi3,
            months_per_year: f64::from(self.engine.planet().months_per_year),
        })
    }
    fn pressure_hpa(&self, lat: f64, lon: f64, at: Instant) -> Option<f64> {
        Some(self.hour(lat, lon, at)?.pressure_hpa).filter(|p| p.is_finite() && *p >= 0.0)
    }
    fn air_row(&self, lat: f64, lon: f64, at: Instant) -> Option<AirRow> {
        let air_c = self.at(lat, lon, at)?.air_c;
        let k = self.base.weather_hour_index(at);
        let from = self.base.instant_of_weather_h(k as f64).ok()?;
        let until = self
            .base
            .instant_of_weather_h(k.checked_add(1)? as f64)
            .ok()?;
        // So far from the epoch that hours are no longer told apart there is no row to give.
        (air_c.is_finite() && from <= at && at < until).then_some(AirRow {
            air_c,
            from,
            until: Some(until),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;
    use we_core::time::Span;

    pub(crate) fn engine() -> EngineWeather {
        let (c, p) = we_sky::weather::fixtures::earth_like(300);
        let eng = WeatherEngine::new(c, p, Stream::root(WorldSeed(3))).expect("engine");
        let sky =
            we_sky::system::build_system(&we_sky::system::earth_spec(), Stream::root(WorldSeed(3)))
                .expect("sky");
        EngineWeather::new(
            Arc::new(eng),
            TimeBase {
                epoch: Epoch::default(),
                equinox_offset_s: 0.0,
            },
            Arc::new(sky),
        )
    }

    /// The war of the design: 150 Mt over cities, 5.598 K at the peak of its soot.
    pub(crate) fn war(t: f64) -> Arc<CataclysmWorld> {
        use we_hazards::cataclysm::{example_planet, ForcedEventSpec, Kind, PlanetInput};
        let quiet = PlanetInput {
            volcanoes: vec![],
            co2_bar: 0.0,
            glacial_sensitivity: 0.0,
            ..example_planet(3, 8e9, 48)
        };
        let ev = ForcedEventSpec::new(Kind::NuclearWar, t)
            .at(10.0, 20.0)
            .with_scale(5)
            .num("share_used", 1.0)
            .num("warheads", 1500.0)
            .num("warhead_kt", 100.0);
        Arc::new(CataclysmWorld::new(3, quiet, vec![], vec![ev]).expect("cataclysm world"))
    }

    /// The sample of an hour, the hourly rows and the single hours are all of one air, colder by the veil; the rain and
    /// the pressure do not move, and before the war nothing does.
    #[test]
    fn every_question_finds_the_same_colder_air() {
        let (w, cold) = (engine(), engine().under(Some(war(100.0))));
        let (lat, lon) = (45.0, 10.0);
        let start = Instant::at_minute((100.30 * 525_960.0) as i64);
        let hour = |h: i64| start.saturating_add(we_core::time::Span::minutes(60 * h));
        // Moist air is drawn towards its wet bulb, so the plain shift shows in an hour far from any rain.
        let dry = |h: i64| {
            (h - 30..=h + 30).all(|k| w.at(lat, lon, hour(k)).expect("sample").precip_mm_h == 0.0)
        };
        let h = (0..24 * 90).find(|h| dry(*h)).expect("a dry hour");
        let (a, b) = (
            w.at(lat, lon, hour(h)).expect("warm"),
            cold.at(lat, lon, hour(h)).expect("cold"),
        );
        assert!(
            (a.air_c - b.air_c - 5.564).abs() < 0.3,
            "{} against {}",
            a.air_c,
            b.air_c
        );
        let rows = cold.hazard_hours(lat, lon, start, 48).expect("rows");
        let halves: Vec<HazardHour> = [0, 24]
            .into_iter()
            .flat_map(|k| cold.hazard_hours(lat, lon, hour(k), 24).expect("half"))
            .collect();
        assert_eq!(rows, halves);
        for (k, row) in rows.iter().enumerate() {
            assert_eq!(
                row.temp_c,
                cold.hour(lat, lon, hour(k as i64)).expect("hour").temp_c
            );
        }
        assert_eq!(
            cold.month_climate(lat, lon, start),
            w.month_climate(lat, lon, start)
        );
        assert_eq!(
            cold.pressure_hpa(lat, lon, start),
            w.pressure_hpa(lat, lon, start)
        );
        let before = Instant::at_minute((99.0 * 525_960.0) as i64);
        assert_eq!(cold.at(lat, lon, before), w.at(lat, lon, before));
        assert_eq!(
            cold.hazard_hours(lat, lon, before, 24),
            w.hazard_hours(lat, lon, before, 24)
        );
    }

    /// Neighbouring days share out the hours of the grid: none is read twice and none is left out, whatever the length
    /// of the local day.
    #[test]
    fn each_hour_of_weather_is_in_one_local_day() {
        use crate::oracles::hours_between;
        use crate::time::SiteDay;
        use we_core::time::{LocalDay, Span};
        let w = engine();
        let (lat, lon) = (45.0, 10.0);
        for (day, want) in [
            (SiteDay::unit(1441, 0.0), 1441),
            (SiteDay::unit(361, 0.0), 361),
            (
                SiteDay {
                    len: Span::ms(85_364_280),
                    shift_deg: 0.0,
                },
                1423,
            ),
        ] {
            let clock = day.clock(Epoch::default());
            let days: Vec<_> = (0..60)
                .map(|d| {
                    hours_between(
                        &w,
                        lat,
                        lon,
                        clock.day_start(LocalDay(d)),
                        clock.day_start(LocalDay(d + 1)),
                    )
                    .expect("a day")
                })
                .collect();
            assert_eq!(
                days.iter().map(|d| d.rows.len()).sum::<usize>(),
                want,
                "{day:?}"
            );
            let read: f64 = days.iter().flat_map(|d| &d.rows).map(|r| r.precip_mm).sum();
            let all: f64 = w
                .engine
                .hours(WeatherPoint::new(lat, lon), 0, want)
                .expect("hours")
                .iter()
                .map(|r| r.precip_mm)
                .sum();
            assert!((read - all).abs() < 1e-9, "{read} mm of {all} mm");
            if want == 1423 {
                assert_eq!(
                    days[1].first_min, 17,
                    "hour 24 begins at 1440, the day at 1422.738"
                );
            }
        }
    }

    /// The light of the rows follows the distance of the star over the year.
    #[test]
    fn the_hours_carry_the_light_of_their_time() {
        let w = engine();
        let flux: Vec<f64> = (0..8766).map(|i| w.flux_ratio_of_hour(i)).collect();
        let (lo, hi) = flux.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), x| {
            (lo.min(*x), hi.max(*x))
        });
        assert!(
            (hi / lo - (1.0167f64 / 0.9833).powi(2)).abs() < 1e-3,
            "{hi} / {lo}"
        );
        let row = w
            .hazard_hours(45.0, 10.0, Instant::at_minute(60 * 5), 1)
            .expect("row");
        assert_eq!(row[0].flux_ratio, flux[5]);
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
            assert_eq!(
                sample_of(&HourWeather { fog, ..h }).expect("sample").fog,
                fog
            );
        }
        let rows = w.hazard_hours(45.0, 10.0, at, 24).expect("rows");
        assert_eq!(rows.len(), 24);
        assert_eq!(rows[0].temp_c, h.temp_c);
        let m = w.month_climate(45.0, 10.0, at).expect("month");
        assert!(m.norm_precip_mm >= 0.0);
        assert_eq!(
            m.months_per_year,
            f64::from(w.engine.planet().months_per_year),
            "the year of the planet"
        );
        assert_eq!(
            w.pressure_hpa(45.0, 10.0, at),
            Some(h.pressure_hpa),
            "the air of the hour"
        );
    }

    /// The hours of the weather begin at the equinox, here 0.6 h after a full hour of the world: 48 h of
    /// the world from a full hour on meet the end of one row, 47 whole rows and the beginning of another.
    #[test]
    fn a_row_of_air_has_the_beginning_and_the_end_of_its_weather_hour() {
        let mut w = engine();
        w.base.equinox_offset_s = 2160.0;
        let (lat, lon) = (45.0, 10.0);
        let end = Instant::at_minute(48 * 60);
        let mut rows: Vec<AirRow> = Vec::new();
        let mut at = Instant::ZERO;
        while at < end {
            let row = w.air_row(lat, lon, at).expect("row");
            let until = row.until.expect("an hour ends");
            assert_eq!(
                (row.from.minute().0.rem_euclid(60), row.from.ms_in_minute()),
                (36, 0)
            );
            assert_eq!(until.since(row.from), Span::hours(1));
            assert!(row.from <= at && at < until);
            if let Some(before) = rows.last() {
                assert_eq!(before.until, Some(row.from), "no gap and no overlap");
            }
            let last = until.checked_add(Span::ms(-1)).expect("instant");
            for t in [row.from, last] {
                assert_eq!(w.air_row(lat, lon, t), Some(row));
                assert_eq!(
                    w.at(lat, lon, t).expect("sample").air_c.to_bits(),
                    row.air_c.to_bits()
                );
            }
            rows.push(row);
            at = until;
        }
        assert_eq!(rows.len(), 49);
        assert_eq!(rows[0].from, Instant::at_minute(-24));
        assert!(
            rows.iter().any(|r| r.air_c != rows[0].air_c),
            "the air changes from row to row"
        );
    }

    #[test]
    fn a_temperature_that_is_not_finite_gives_no_row() {
        let mut w = engine();
        let h = w.hour(45.0, 10.0, Instant::ZERO).expect("hour");
        for temp_c in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                sample_of(&HourWeather { temp_c, ..h }),
                None,
                "the row takes its air from this sample"
            );
        }
        assert_eq!(
            w.air_row(f64::NAN, 10.0, Instant::ZERO),
            None,
            "no such point"
        );
        w.base.equinox_offset_s = f64::NAN;
        assert_eq!(
            w.air_row(45.0, 10.0, Instant::ZERO),
            None,
            "hours without a beginning"
        );
    }
}
