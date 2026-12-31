use super::shelter_tests::Const;
use super::*;
use crate::oracles::WalkPace;
use std::sync::Arc;
use we_core::id::{CellId, WorldSeed};
use we_core::time::Span;
use we_hazards::local::{HazardHour, MonthClimate};

fn sample(air_c: f64, precip_mm_h: f64, snow_mm_h: f64) -> WeatherSample {
    WeatherSample {
        air_c,
        rh: 0.8,
        wind_m_s: 3.0,
        cloud: 0.5,
        precip_mm_h,
        snow_mm_h,
        fog: false,
    }
}

fn world_at(lat: f64, lon: f64) -> (WorldState, SiteId) {
    let now = Instant::at_minute(10_000);
    let site = SiteId {
        cell: CellId(7),
        nth: 0,
    };
    let mut st = WorldState::new(WorldSeed(1), now);
    st.add_site(SiteState::new(site, lat, lon, now, 1440));
    (st, site)
}

/// The smallest whole planet model (subdivision 2) of a default genesis.
fn small_model() -> Arc<we_cosmos::PlanetModel> {
    let cosmos = we_cosmos::PlanetCosmosService::new(we_cosmos::CosmosConfig {
        subdiv: 2,
        planet_cache: 2,
        card_cache: 256,
        ..we_cosmos::CosmosConfig::default()
    })
    .expect("cosmos");
    let r = cosmos
        .try_genesis_world(WorldSeed(1), &we_contracts::genesis::GenesisSpec::default())
        .expect("a genesis planet");
    Arc::new(we_cosmos::assemble(&cosmos, &r).expect("model"))
}

/// A land cell centre of the planet where the ground is not level.
fn sloping_land(p: &we_planet::Planet) -> (f64, f64) {
    (0..p.n_cells() as u32)
        .filter_map(|i| p.cell(i).ok())
        .filter(|c| c.land)
        .map(|c| (c.lat, c.lon))
        .find(|&(lat, lon)| p.gradient(lat, lon, 1.0).is_ok_and(|g| g.slope_deg > 0.0))
        .expect("sloping land")
}

/// Hourly weather back from `now`: the first sample is the current hour; None or beyond the list
/// = unknown.
struct Hours {
    now: Instant,
    back: Vec<Option<WeatherSample>>,
}
impl crate::oracles::WeatherOracle for Hours {
    fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
        let h = usize::try_from((self.now.minute().0 - at.minute().0) / 60).ok()?;
        self.back.get(h).copied().flatten()
    }
}

/// The ground at the end of the hours (current hour first) under a mud threshold.
fn ground(back: &[Option<WeatherSample>], mud_rain_mm: Option<f64>) -> OutsideGround {
    let (st, site) = world_at(45.0, 10.0);
    let mut or = WorldOracles::bare();
    or.cfg.mud_rain_mm = mud_rain_mm;
    or.weather = Some(Arc::new(Hours {
        now: st.now,
        back: back.to_vec(),
    }));
    outside_ground(&st, &or, site, st.now).expect("the current hour is known")
}

/// The same sample at every hour, and the same full row for the snowpack (None = no hourly detail).
struct Rows {
    sample: WeatherSample,
    row: Option<HazardHour>,
}
impl crate::oracles::WeatherOracle for Rows {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
        Some(self.sample)
    }
    fn hazard_hours(
        &self,
        _lat: f64,
        _lon: f64,
        _start: Instant,
        hours: u32,
    ) -> Option<Vec<HazardHour>> {
        self.row.clone().map(|r| vec![r; hours as usize])
    }
    /// A dry climate: 10 mm a month.
    fn month_climate(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<MonthClimate> {
        Some(MonthClimate {
            precip_mm: 10.0,
            norm_precip_mm: 10.0,
            spi3: 0.0,
            months_per_year: 12.0,
        })
    }
}

/// `Rows` without the hourly rows of the day that starts at `missing`.
struct Skips {
    rows: Rows,
    missing: Instant,
}
impl crate::oracles::WeatherOracle for Skips {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        self.rows.at(lat, lon, at)
    }
    fn hazard_hours(
        &self,
        lat: f64,
        lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<HazardHour>> {
        if start == self.missing {
            return None;
        }
        self.rows.hazard_hours(lat, lon, start, hours)
    }
    fn month_climate(&self, lat: f64, lon: f64, at: Instant) -> Option<MonthClimate> {
        self.rows.month_climate(lat, lon, at)
    }
}

/// Hourly rows made by a rule from the start of each hour; keeps the (start, hours) asked for.
struct ByHour<F> {
    sample: WeatherSample,
    row: F,
    asked: std::sync::Mutex<Vec<(Instant, u32)>>,
}
impl<F: Fn(Instant) -> HazardHour> crate::oracles::WeatherOracle for ByHour<F> {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
        Some(self.sample)
    }
    fn hazard_hours(
        &self,
        _lat: f64,
        _lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<HazardHour>> {
        self.asked.lock().expect("asked").push((start, hours));
        Some(
            (0..hours)
                .map(|h| (self.row)(start.saturating_add(Span::hours(i64::from(h)))))
                .collect(),
        )
    }
    /// A dry climate: 10 mm a month.
    fn month_climate(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<MonthClimate> {
        Some(MonthClimate {
            precip_mm: 10.0,
            norm_precip_mm: 10.0,
            spi3: 0.0,
            months_per_year: 12.0,
        })
    }
}

fn dry_frost() -> Rows {
    Rows {
        sample: sample(-10.0, 0.0, 0.0),
        row: Some(HazardHour::calm(-10.0, 60.0)),
    }
}

/// Ends the local day of `st.now`: the hazard stepper of the site does it at the next local midnight.
fn end_day(st: &mut WorldState, or: &WorldOracles, site: SiteId) {
    let s = st.sites.get_mut(site).expect("site");
    s.hazard_site
        .get_or_insert_with(|| we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    let clock = st.sites.get(site).expect("site").clock(st.epoch);
    let day = clock.local(st.now).day;
    st.now = clock.day_start(LocalDay(day.0 + 1));
    let at = st.now;
    crate::hazards::local_day(st, or, site, day, at);
}

/// Leaves `swe_mm`, and no older snow, on the ground of a site at the end of the local day `days_ago`
/// before that of `st.now`.
fn lay_snow(st: &mut WorldState, site: SiteId, swe_mm: f64, days_ago: i64) {
    let (epoch, now) = (st.epoch, st.now);
    let s = st.sites.get_mut(site).expect("site");
    s.hazards.state.day = Some(s.clock(epoch).local(now).day.0 - days_ago);
    s.hazards.state.swe_mm = swe_mm;
    s.hazards.state.snow_unseen_mm = Some(0.0);
    s.hazard_site
        .get_or_insert_with(|| we_hazards::local::Site::flat(we_planet::Biome::Grassland));
}

#[test]
fn body_env_carries_light_slope_and_surface_and_keeps_the_unknown() {
    let w = sample(10.0, 2.0, 0.0);
    let place = PlacePhysics {
        gravity_ms2: 3.71,
        pressure_bar: 0.5,
        ..WorldOracles::bare().bare.physics
    };
    let e = body_env(&w, Some(place), Some(123.0), Some(7.5), Some(Surface::Ice));
    assert_eq!(
        (e.lux, e.slope_deg, e.surface),
        (Some(123.0), Some(7.5), Some(Surface::Ice))
    );
    assert_eq!((e.gravity_ms2, e.pressure_hpa), (Some(3.71), Some(500.0)));
    let e = body_env(&w, None, None, None, None);
    assert_eq!((e.lux, e.slope_deg, e.surface), (None, None, None));
    assert_eq!(
        (e.gravity_ms2, e.pressure_hpa),
        (None, None),
        "an unknown place is no Earth"
    );
}

/// Every environment of a bare world, outside and in a dwelling, has the gravity and the air of the one place
/// in its configuration.
#[test]
fn a_bare_world_has_its_configured_place_everywhere() {
    let (st, site) = world_at(45.0, 10.0);
    let mut or = WorldOracles::bare();
    or.bare.physics = PlacePhysics {
        gravity_ms2: 5.0,
        ..or.bare.physics.at_pressure(0.6)
    };
    assert_eq!(or.place(&st, 45.0, 10.0, st.now), Some(or.bare.physics));
    let known = |e: &BodyEnv| (e.gravity_ms2, e.pressure_hpa) == (Some(5.0), Some(600.0));
    assert!(
        known(&outside_body_env(&st, &or, site, st.now)),
        "without weather"
    );
    or.weather = Some(Arc::new(Const(sample(10.0, 0.0, 0.0))));
    assert!(known(&outside_body_env(&st, &or, site, st.now)));
    assert!(known(
        &shelter_at(&or, 45.0, 10.0, Span::minutes(1440), st.now, HEARTH).expect("env")
    ));
    let (day, now) = (Span::minutes(1440), st.now);
    let from = now.saturating_add(-day);
    assert!(shelter_slices(&or, 45.0, 10.0, day, from, now, HEARTH)
        .expect("slices")
        .iter()
        .all(|s| known(&s.env)));
}

/// With a planet: its gravity and the pressure of the hour at the point; a weather that knows no pressure
/// leaves both unknown.
#[test]
fn the_place_of_a_planet_is_its_own() {
    let model = small_model();
    let (lat, lon) = sloping_land(&model.planet);
    let (st, site) = world_at(lat, lon);
    let mut or = WorldOracles::bare();
    or.model = Some(model.clone());
    assert_eq!(or.place(&st, lat, lon, st.now), None);
    or.weather = Some(Arc::new(Const(sample(10.0, 0.0, 0.0))));
    assert_eq!(or.place(&st, lat, lon, st.now), None);
    let e = outside_body_env(&st, &or, site, st.now);
    assert_eq!((e.gravity_ms2, e.pressure_hpa), (None, None));

    let wx = crate::EngineWeather::from_model(&model, st.epoch);
    let hpa = wx.hour(lat, lon, st.now).expect("weather").pressure_hpa;
    or.weather = Some(Arc::new(wx));
    let place = or.place(&st, lat, lon, st.now).expect("place");
    let sea = model.conditions.sea_level();
    assert_eq!(
        (place.gravity_ms2, place.r_dry, place.cp_j_kg_k),
        (sea.gravity_ms2, sea.r_dry, sea.cp_j_kg_k)
    );
    assert!((place.pressure_bar - hpa / 1000.0).abs() < 1e-12);
    let e = outside_body_env(&st, &or, site, st.now);
    assert_eq!(e.gravity_ms2, Some(sea.gravity_ms2));
    assert!(
        e.pressure_hpa.is_some_and(|p| (p - hpa).abs() < 1e-9),
        "{e:?}"
    );
}

#[test]
fn precipitation_is_split_by_the_sample_or_else_by_the_air() {
    // (air C, precipitation, its snow part) -> (rain, snow).
    for (air, p, snow, want) in [
        (10.0, 2.0, 0.0, (2.0, 0.0)),
        (0.1, 2.0, 0.0, (2.0, 0.0)),
        (0.0, 2.0, 0.0, (0.0, 2.0)),
        (-1.0, 2.0, 0.0, (0.0, 2.0)),
        (1.0, 2.0, 0.5, (1.5, 0.5)),
        (-1.0, 2.0, 0.5, (1.5, 0.5)),
        (1.0, 2.0, 3.0, (0.0, 2.0)),
        (10.0, -1.0, 0.0, (0.0, 0.0)),
        (10.0, f64::NAN, 0.0, (0.0, 0.0)),
        (10.0, f64::INFINITY, 0.0, (0.0, 0.0)),
        // Without a temperature there is no frost to make it snow.
        (f64::NAN, 2.0, 0.0, (2.0, 0.0)),
        (f64::NEG_INFINITY, 2.0, 0.0, (2.0, 0.0)),
        (f64::INFINITY, 2.0, 0.0, (2.0, 0.0)),
        (f64::NEG_INFINITY, 2.0, 0.5, (1.5, 0.5)),
    ] {
        assert_eq!(
            rain_and_snow(&sample(air, p, snow)),
            want,
            "{air} C, {p} mm/h, snow {snow}"
        );
    }
}

#[test]
fn the_trace_of_rain_in_a_snowfall_wets_nothing() {
    let part = we_sky::weather::physics::snow_fraction(-5.0);
    assert!(
        rain_and_snow(&sample(-5.0, 2.0, 2.0 * part)).0 > 0.0,
        "the split leaves a trace"
    );
    // (air C, precipitation, its snow part) -> rain that wets.
    for (air, p, snow, want) in [
        (-5.0, 2.0, 2.0 * part, 0.0),
        (0.5, 2.0, 1.0, 1.0),
        (10.0, 2.0, 0.0, 2.0),
        (-1.0, 2.0, 0.0, 0.0),
        (10.0, 0.0, 0.0, 0.0),
    ] {
        assert_eq!(
            wetting_rain(&sample(air, p, snow)),
            want,
            "{air} C, {p} mm/h, snow {snow}"
        );
    }
}

/// s01 3.9: without `env.mud_rain_mm` rain never makes mud, and the undecided mud is reported.
#[test]
fn rain_makes_mud_only_from_the_decided_threshold_over_the_moist_window() {
    let (rain, calm) = (Some(sample(10.0, 2.0, 0.0)), Some(sample(10.0, 0.0, 0.0)));
    let unknown = OutsideGround {
        surface: None,
        footing: Footing::Good,
        snow_we_mm: 0.0,
        mud_unknown: false,
        snow_unknown: false,
    };
    for p in [0.1, 2.0, 50.0] {
        assert_eq!(
            ground(&[Some(sample(10.0, p, 0.0)), calm, calm], None),
            OutsideGround {
                mud_unknown: true,
                ..unknown
            },
            "{p} mm"
        );
    }
    let mud = OutsideGround {
        surface: Some(Surface::Mud),
        footing: Footing::Poor,
        ..unknown
    };
    assert_eq!(
        ground(&[rain, rain, rain], Some(5.0)),
        mud,
        "6 mm in three hours"
    );
    assert_eq!(ground(&[rain, rain, calm], Some(5.0)), unknown, "4 mm");
    assert_eq!(
        ground(&[calm, calm, Some(sample(10.0, 6.0, 0.0))], Some(5.0)),
        mud,
        "the window, not the current hour"
    );
    assert_eq!(
        ground(&[calm, calm, calm, Some(sample(10.0, 6.0, 0.0))], Some(5.0)),
        unknown,
        "rain before the window"
    );
    assert_eq!(
        ground(&[calm, calm, calm], None),
        unknown,
        "no rain, nothing undecided"
    );
}

#[test]
fn snow_and_ice_outlast_the_hour_they_formed_in_and_bare_ground_is_never_claimed() {
    let (frost, snow) = (Some(sample(-10.0, 0.0, 0.0)), Some(sample(-10.0, 2.0, 2.0)));
    let surface = |back: &[Option<WeatherSample>]| ground(back, None).surface;
    assert_eq!(surface(&[snow, frost, frost]), Some(Surface::Snow));
    assert_eq!(
        surface(&[Some(sample(0.0, 1.0, 0.0)), frost, frost]),
        Some(Surface::Snow),
        "precipitation at freezing without a split"
    );
    assert_eq!(
        surface(&[frost, frost, snow]),
        Some(Surface::Snow),
        "it stopped snowing, the snow lies"
    );
    assert_eq!(ground(&[frost, snow, snow], None).snow_we_mm, 4.0);
    // The weather engine leaves a trace of rain in every snowfall: that is snow, not ice.
    for air in [-1.0, -5.0, -10.0] {
        let part = we_sky::weather::physics::snow_fraction(air);
        assert!(part < 1.0, "{air} C: {part}");
        let fall = Some(sample(air, 2.0, 2.0 * part));
        assert_eq!(
            surface(&[fall, fall, fall]),
            Some(Surface::Snow),
            "{air} C, snow share {part}"
        );
    }
    assert_eq!(
        surface(&[frost, frost, frost, snow]),
        None,
        "older snow is unknown, not dry ground"
    );
    assert_eq!(
        surface(&[frost, Some(sample(5.0, 0.0, 0.0)), snow]),
        None,
        "a thaw leaves an unknown rest"
    );
    assert_eq!(
        surface(&[frost, None, snow]),
        None,
        "so does an unknown hour"
    );
    assert_eq!(
        surface(&[Some(sample(1.0, 2.0, 2.0)), frost, frost]),
        None,
        "snow falling above freezing"
    );
    let rain = Some(sample(3.0, 1.0, 0.0));
    assert_eq!(
        surface(&[frost, frost, rain]),
        Some(Surface::Ice),
        "rain, then frost"
    );
    assert_eq!(
        surface(&[Some(sample(-1.0, 2.0, 0.5)), None, None]),
        Some(Surface::Ice),
        "freezing rain needs no earlier hour"
    );
}

/// An hour with a broken temperature neither freezes the ground nor keeps the snow on it.
#[test]
fn an_hour_without_a_temperature_makes_no_ice_and_leaves_the_snow_unknown() {
    let (frost, snow, rain) = (
        Some(sample(-10.0, 0.0, 0.0)),
        Some(sample(-10.0, 2.0, 2.0)),
        Some(sample(3.0, 1.0, 0.0)),
    );
    for air in [f64::NAN, f64::NEG_INFINITY, f64::INFINITY] {
        let broken = Some(sample(air, 0.0, 0.0));
        let g = ground(&[broken, frost, rain], None);
        assert_eq!(
            (g.surface, g.footing, g.mud_unknown),
            (None, Footing::Good, true),
            "{air}: no ice"
        );
        let g = ground(&[frost, broken, snow], None);
        assert_eq!(
            (g.surface, g.snow_we_mm, g.snow_unknown),
            (None, 0.0, true),
            "{air}: the snow may have melted"
        );
    }
}

#[test]
fn the_footing_is_the_one_of_ground_at_and_any_lying_snow_is_poor() {
    let (frost, calm) = (Some(sample(-10.0, 0.0, 0.0)), Some(sample(10.0, 0.0, 0.0)));
    for mm in [0.01, 0.5, 20.0] {
        let g = ground(&[Some(sample(-10.0, mm, mm)), frost, frost], None);
        assert_eq!(
            (g.surface, g.footing, g.snow_we_mm),
            (Some(Surface::Snow), Footing::Poor, mm)
        );
    }
    let g = ground(&[frost, frost, Some(sample(3.0, 1.0, 0.0))], None);
    assert_eq!((g.surface, g.footing), (Some(Surface::Ice), Footing::Ice));
    assert_eq!(ground(&[calm, calm, calm], None).footing, Footing::Good);
}

#[test]
fn snow_is_undecided_only_where_the_window_holds_a_sign_of_it() {
    let (frost, snow, calm) = (
        Some(sample(-10.0, 0.0, 0.0)),
        Some(sample(-10.0, 2.0, 2.0)),
        Some(sample(10.0, 0.0, 0.0)),
    );
    // (is the mud undecided, is the snow undecided)
    let open = |back: &[Option<WeatherSample>]| {
        let g = ground(back, None);
        (g.mud_unknown, g.snow_unknown)
    };
    assert_eq!(
        open(&[frost, frost, frost]),
        (false, true),
        "older snow would still lie"
    );
    assert_eq!(
        open(&[calm, calm, snow]),
        (false, true),
        "a thaw leaves an unknown rest"
    );
    assert_eq!(open(&[calm, None, calm]), (false, true), "an unknown hour");
    assert_eq!(open(&[calm, calm, calm]), (false, false), "no sign of snow");
    assert_eq!(
        open(&[snow, frost, frost]),
        (false, false),
        "the snow is seen"
    );
    let rain = Some(sample(10.0, 3.0, 0.0));
    assert_eq!(open(&[rain, calm, calm]), (true, false));
    assert_eq!(open(&[rain, calm, frost]), (true, true));
    // The weather engine leaves a trace of snow in every rain: that is no sign of lying snow.
    for air in [5.0, 15.0, 30.0] {
        let part = we_sky::weather::physics::snow_fraction(air);
        assert!(part > 0.0, "{air} C: {part}");
        let rain = Some(sample(air, 2.0, 2.0 * part));
        assert_eq!(
            open(&[rain, rain, rain]),
            (true, false),
            "{air} C, snow share {part}"
        );
    }
    // A real share of wet snow above freezing is one.
    let wet_snow = Some(sample(1.5, 2.0, 0.5));
    assert_eq!(open(&[calm, calm, wet_snow]), (true, true));
}

/// The hazard stepper keeps the snowpack of a site (s09 3.16): the ground outside reads it.
#[test]
fn the_snowpack_of_the_site_decides_what_the_window_leaves_open() {
    let (mut st, site) = world_at(45.0, 10.0);
    let mut or = WorldOracles::bare();
    let ground = |st: &WorldState, or: &WorldOracles| {
        let g = outside_ground(st, or, site, st.now).expect("weather");
        (g.surface, g.footing, g.snow_we_mm, g.snow_unknown)
    };
    let unknown = (None, Footing::Good, 0.0, true);
    let frost = |row: Option<HazardHour>| {
        Some(Arc::new(Rows {
            sample: sample(-10.0, 0.0, 0.0),
            row,
        }) as Arc<dyn crate::oracles::WeatherOracle>)
    };
    let cold = HazardHour::calm(-10.0, 60.0);
    or.weather = frost(Some(cold.clone()));
    assert_eq!(ground(&st, &or), unknown, "never stepped");
    lay_snow(&mut st, site, 30.0, 3);
    assert_eq!(ground(&st, &or), unknown, "two days behind");
    for days_ago in [2, 1] {
        or.weather = frost(Some(cold.clone()));
        lay_snow(&mut st, site, 30.0, days_ago);
        assert_eq!(
            ground(&st, &or),
            (Some(Surface::Snow), Footing::Poor, 30.0, false),
            "old snow, a dry window"
        );
        or.weather = frost(None);
        assert_eq!(ground(&st, &or), unknown, "the hours since cannot be read");
    }
    // Bare ground at midnight stays bare in a dry frost, and is known to be.
    or.weather = frost(Some(cold.clone()));
    lay_snow(&mut st, site, 0.0, 1);
    assert_eq!(ground(&st, &or), (None, Footing::Good, 0.0, false));
    // Snow that fell today before the window is in the hours since midnight.
    or.weather = frost(Some(HazardHour {
        snow_mm: 1.0,
        precip_mm: 1.0,
        ..cold
    }));
    let (surface, _, swe_mm, _) = ground(&st, &or);
    assert!(
        surface == Some(Surface::Snow) && swe_mm >= 1.0,
        "{surface:?}, {swe_mm} mm"
    );
    // A thaw takes a thin pack within the hour and leaves the rest of a deep one.
    let thaw = HazardHour {
        wind_ms: 5.0,
        vapor_hpa: 12.0,
        ..HazardHour::calm(12.0, 85.0)
    };
    or.weather = Some(Arc::new(Rows {
        sample: sample(12.0, 0.0, 0.0),
        row: Some(thaw),
    }));
    lay_snow(&mut st, site, 0.5, 1);
    assert_eq!(ground(&st, &or), (None, Footing::Good, 0.0, false));
    lay_snow(&mut st, site, 500.0, 1);
    let (surface, _, swe_mm, _) = ground(&st, &or);
    assert!(
        surface == Some(Surface::Snow) && swe_mm > 0.0 && swe_mm < 500.0,
        "{surface:?}, {swe_mm} mm"
    );
}

/// The pack is carried over every hour since the last stepped day, each once, and over no earlier one.
#[test]
fn the_snowpack_is_carried_over_exactly_the_hours_since_the_last_stepped_day() {
    let (mut st, site) = world_at(45.0, 10.0);
    let clock = st.sites.get(site).expect("site").clock(st.epoch);
    // 05:20 local.
    let midnight = clock.day_start(clock.local(st.now).day);
    st.now = midnight.saturating_add(Span::minutes(5 * 60 + 20));
    let eve = clock.day_start(LocalDay(clock.local(st.now).day.0 - 1));
    // 1 mm at 02:00 today, 4 mm at 22:00 yesterday, 50 mm an hour on the days before; no melt.
    let row = move |t: Instant| {
        let hour = t.since(midnight).as_minutes_floor().div_euclid(60);
        let snow_mm = match hour {
            2 => 1.0,
            -2 => 4.0,
            h if h < -24 => 50.0,
            _ => 0.0,
        };
        HazardHour {
            snow_mm,
            precip_mm: snow_mm,
            ..HazardHour::calm(-10.0, 60.0)
        }
    };
    let wx = Arc::new(ByHour {
        sample: sample(-10.0, 0.0, 0.0),
        row,
        asked: Default::default(),
    });
    let mut or = WorldOracles::bare();
    or.weather = Some(wx.clone());
    for (days_ago, want_mm, want_asked) in [
        (1, 31.0, vec![(midnight, 6)]),
        (2, 35.0, vec![(eve, 24), (midnight, 6)]),
    ] {
        lay_snow(&mut st, site, 30.0, days_ago);
        let g = outside_ground(&st, &or, site, st.now).expect("weather");
        assert_eq!(
            (g.surface, g.snow_we_mm, g.snow_unknown),
            (Some(Surface::Snow), want_mm, false),
            "{days_ago}"
        );
        assert_eq!(
            std::mem::take(&mut *wx.asked.lock().expect("asked")),
            want_asked,
            "{days_ago}"
        );
    }
}

/// The ground of the last hour of a day is what the stepper leaves at its midnight: the same hours, sun,
/// stellar flux and albedo.
#[test]
fn the_snowpack_of_the_last_hour_is_the_one_the_stepper_leaves() {
    // The snow left of 2000 mm after a sunny day with fresh snow at 20:00.
    let left = |melted: bool, flux: f64, days_ago: i64| {
        let (mut st, site) = world_at(45.0, 10.0);
        let clock = st.sites.get(site).expect("site").clock(st.epoch);
        let today = clock.local(st.now).day;
        let (midnight, next) = (
            clock.day_start(today),
            clock.day_start(LocalDay(today.0 + 1)),
        );
        let row = move |t: Instant| {
            let hour = t
                .since(midnight)
                .as_minutes_floor()
                .div_euclid(60)
                .rem_euclid(24);
            let sun_elevation_deg = if (6..18).contains(&hour) { 60.0 } else { -20.0 };
            let snow_mm = if hour == 20 { 5.0 } else { 0.0 };
            HazardHour {
                sun_elevation_deg,
                snow_mm,
                precip_mm: snow_mm,
                vapor_hpa: 4.0,
                flux_ratio: flux,
                ..HazardHour::calm(-5.0, 90.0)
            }
        };
        let mut or = WorldOracles::bare();
        or.weather = Some(Arc::new(ByHour {
            sample: sample(-5.0, 0.0, 0.0),
            row,
            asked: Default::default(),
        }));
        lay_snow(&mut st, site, 2000.0, days_ago);
        let s = st.sites.get_mut(site).expect("site");
        s.hazards.state.snow_melted = melted;
        s.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
        let last_hour = next.saturating_add(Span::minutes(-1));
        let seen = outside_ground(&st, &or, site, last_hour)
            .expect("weather")
            .snow_we_mm;
        crate::hazards::local_day(&mut st, &or, site, today, next);
        let state = &st.sites.get(site).expect("site").hazards.state;
        assert_eq!(
            (state.day, state.swe_mm),
            (Some(today.0), seen),
            "melted {melted}, flux {flux}, {days_ago} days"
        );
        seen
    };
    for days_ago in [1, 2] {
        let (old, fresh, bright) = (
            left(true, 1.0, days_ago),
            left(false, 1.0, days_ago),
            left(true, 2.0, days_ago),
        );
        assert!(
            0.0 < bright && bright < old && old < fresh && fresh < 2000.0,
            "{bright} < {old} < {fresh}"
        );
    }
}

/// The weather engine leaves a trace of snow in every rain, and a cool calm night melts none of it: that
/// is rain for the snowpack too, today and in the days the stepper has done.
#[test]
fn the_trace_of_snow_in_a_cool_rain_never_lies() {
    use we_sky::weather::physics::{snow_fraction, wet_bulb_c};
    let mm = 0.5;
    let trace = mm * snow_fraction(wet_bulb_c(4.0, 95.0));
    let rain = HazardHour {
        vapor_hpa: 7.7,
        wind_ms: 1.0,
        cloud: 0.8,
        rain_mm: mm - trace,
        snow_mm: trace,
        precip_mm: mm,
        sun_elevation_deg: -20.0,
        ..HazardHour::calm(4.0, 95.0)
    };
    let melt = we_environ::snow::melt_potential_mm(
        &rain.to_environ(),
        we_environ::snow::ALBEDO_FRESH,
        1.0,
        1.0,
    )
    .expect("melt");
    assert!(
        trace > 0.0 && melt == 0.0,
        "the hour would leave its {trace} mm: melt {melt}"
    );

    let (mut st, site) = world_at(45.0, 10.0);
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(Rows {
        sample: sample(4.0, mm, trace),
        row: Some(rain),
    }));
    let bare = |st: &WorldState| {
        let g = outside_ground(st, &or, site, st.now).expect("weather");
        assert_eq!(
            (g.surface, g.footing, g.snow_we_mm),
            (None, Footing::Good, 0.0)
        );
        assert!(g.mud_unknown && !g.snow_unknown, "{g:?}");
    };
    lay_snow(&mut st, site, 0.0, 1);
    bare(&st);
    end_day(&mut st, &or, site);
    assert_eq!(
        st.sites.get(site).expect("site").hazards.state.swe_mm,
        0.0,
        "the stepper"
    );
    bare(&st);
}

/// An NPC turn at local midnight comes before the daily tick of that midnight (`daily::advance_timed`):
/// he walks on the same snow as a minute earlier and as after the tick.
#[test]
fn a_road_at_local_midnight_reads_the_snowpack_before_the_tick() {
    let mut or = WorldOracles::bare();
    let (mut st, ids) = crate::tests::world(76, &or);
    let (site, me) = (crate::tests::site_a(), ids[2]);
    or.weather = Some(Arc::new(dry_frost()));
    // The evening of a day whose eve is stepped.
    let clock = st.sites.get(site).expect("site").clock(st.epoch);
    let midnight = clock.day_start(LocalDay(clock.local(st.now).day.0 + 1));
    st.now = midnight.saturating_add(Span::minutes(-1));
    lay_snow(&mut st, site, 0.0, 1);
    let bare = WalkPace::of(&st, &or, me, midnight).expect("a body");
    lay_snow(&mut st, site, 30.0, 1);
    let read = |st: &WorldState, at: Instant| {
        assert!(
            or.road_ground_gaps(st, me, at).is_empty(),
            "the snowpack is known"
        );
        (
            outside_ground(st, &or, site, at).expect("weather"),
            WalkPace::of(st, &or, me, at).expect("a body"),
        )
    };
    let (evening, turn) = (read(&st, st.now), read(&st, midnight));
    assert_eq!(
        (turn.0.surface, turn.0.snow_we_mm),
        (Some(Surface::Snow), 30.0)
    );
    assert!(
        turn.1.outdoors_ms > 0.0 && turn.1.outdoors_ms < bare.outdoors_ms,
        "{turn:?} vs {bare:?}"
    );
    assert_eq!(evening.0, turn.0);
    end_day(&mut st, &or, site);
    assert_eq!(st.now, midnight);
    assert_eq!(
        st.sites.get(site).expect("site").hazards.state.day,
        Some(clock.local(midnight).day.0 - 1),
        "the tick ran"
    );
    assert_eq!(read(&st, midnight), turn, "after the tick");
}

/// The stepper starts from 0 mm without having seen the snow before its first day: bare ground is only
/// known once a thaw had the strength to take what may have lain there, and no day was missed since.
#[test]
fn snow_older_than_the_first_stepped_day_stays_undecided_until_a_thaw() {
    let (mut st, site) = world_at(45.0, 10.0);
    let mut or = WorldOracles::bare();
    let frost = || Some(Arc::new(dry_frost()) as Arc<dyn crate::oracles::WeatherOracle>);
    let thaw = || {
        let row = HazardHour {
            wind_ms: 5.0,
            vapor_hpa: 12.0,
            ..HazardHour::calm(12.0, 85.0)
        };
        Some(Arc::new(Rows {
            sample: sample(12.0, 0.0, 0.0),
            row: Some(row),
        }) as Arc<dyn crate::oracles::WeatherOracle>)
    };
    let ground = |st: &WorldState, or: &WorldOracles| {
        let g = outside_ground(st, or, site, st.now).expect("weather");
        (g.surface, g.snow_we_mm, g.snow_unknown)
    };
    let stepped = |st: &WorldState| st.sites.get(site).expect("site").hazards.state.day;
    let day0 = st
        .sites
        .get(site)
        .expect("site")
        .clock(st.epoch)
        .local(st.now)
        .day
        .0;

    or.weather = frost();
    for day in day0..day0 + 2 {
        end_day(&mut st, &or, site);
        assert_eq!(stepped(&st), Some(day));
        assert_eq!(
            ground(&st, &or),
            (None, 0.0, true),
            "nobody saw the ground before day {day0}"
        );
    }
    // About 48 mm of melt a day against the 120 mm a year of this climate brings.
    or.weather = thaw();
    end_day(&mut st, &or, site);
    or.weather = frost();
    assert_eq!(ground(&st, &or), (None, 0.0, true), "one mild day");
    or.weather = thaw();
    for _ in 0..3 {
        end_day(&mut st, &or, site);
    }
    or.weather = frost();
    assert_eq!(
        ground(&st, &or),
        (None, 0.0, false),
        "all older snow is gone"
    );

    // A day without rows may have brought snow: it is caught up without them.
    let missing = st
        .sites
        .get(site)
        .expect("site")
        .clock(st.epoch)
        .day_start(LocalDay(day0 + 6));
    or.weather = Some(Arc::new(Skips {
        rows: dry_frost(),
        missing,
    }));
    assert_eq!(st.now, missing);
    end_day(&mut st, &or, site);
    assert_eq!(
        (stepped(&st), ground(&st, &or)),
        (Some(day0 + 5), (None, 0.0, true)),
        "the day cannot be read"
    );
    end_day(&mut st, &or, site);
    assert_eq!(
        (stepped(&st), ground(&st, &or)),
        (Some(day0 + 7), (None, 0.0, true)),
        "the day was skipped"
    );

    // Snow the stepper did see lies there whatever is under it.
    let state = &mut st.sites.get_mut(site).expect("site").hazards.state;
    state.swe_mm = 30.0;
    assert!(
        state.snow_unseen_mm.is_some_and(|mm| mm > 0.0),
        "{:?}",
        state.snow_unseen_mm
    );
    assert_eq!(ground(&st, &or), (Some(Surface::Snow), 30.0, false));
}

#[test]
fn old_snow_and_the_decided_darkness_of_a_bare_world_slow_the_walk_outside() {
    let mut or = WorldOracles::bare();
    let (mut st, ids) = crate::tests::world(75, &or);
    let site = crate::tests::site_a();
    let pace =
        |st: &WorldState, or: &WorldOracles| WalkPace::of(st, or, ids[2], st.now).expect("a body");
    // The light needs no weather.
    or.bare_lux = Some(10_000.0);
    let day = pace(&st, &or);
    or.bare_lux = Some(0.5);
    let night = pace(&st, &or);
    assert!(
        night.outdoors_ms > 0.0 && night.outdoors_ms < day.outdoors_ms,
        "{night:?} vs {day:?}"
    );
    assert_eq!(night.indoors_ms, day.indoors_ms);

    or.bare_lux = None;
    or.weather = Some(Arc::new(Rows {
        sample: sample(-10.0, 0.0, 0.0),
        row: Some(HazardHour::calm(-10.0, 60.0)),
    }));
    lay_snow(&mut st, site, 0.0, 1);
    let bare = pace(&st, &or);
    lay_snow(&mut st, site, 30.0, 1);
    let snow = pace(&st, &or);
    assert!(
        snow.outdoors_ms > 0.0 && snow.outdoors_ms < bare.outdoors_ms,
        "{snow:?} vs {bare:?}"
    );
}

#[test]
fn the_outside_of_a_bare_world_reads_the_ground_but_not_the_light_or_the_slope() {
    let mut or = WorldOracles::bare();
    let (st, site) = world_at(45.0, 10.0);
    // The gravity, the pressure and the oxygen of a bare world are those of its configured place and need no weather.
    let place = BodyEnv {
        gravity_ms2: Some(or.bare.physics.gravity_ms2),
        pressure_hpa: Some(or.bare.physics.pressure_bar * 1000.0),
        o2_hpa: Some(or.bare.physics.o2_bar * 1000.0),
        ..BodyEnv::default()
    };
    assert_eq!(
        outside_body_env_ground(&st, &or, site, st.now),
        (place, None),
        "no weather, no more environment"
    );
    assert!(
        outside_weather(&st, &or, site, st.now).is_none()
            && outside_ground(&st, &or, site, st.now).is_none()
    );
    let w = sample(10.0, 2.0, 0.0);
    or.weather = Some(Arc::new(Const(w)));
    assert_eq!(outside_weather(&st, &or, site, st.now), Some(w));
    let (e, ground) = outside_body_env_ground(&st, &or, site, st.now);
    assert_eq!(
        (e.air_c, ground),
        (Some(w.air_c), outside_ground(&st, &or, site, st.now))
    );
    assert!(ground.is_some_and(|g| g.mud_unknown), "{ground:?}");
    assert_eq!(
        (e.lux, e.slope_deg, e.surface),
        (None, None, None),
        "no mud without env.mud_rain_mm"
    );
    assert_eq!(slope_deg(&or, 45.0, 10.0), None);
    or.cfg.mud_rain_mm = Some(5.0);
    let e = outside_body_env(&st, &or, site, st.now);
    assert_eq!(e.surface, Some(Surface::Mud), "6 mm in the window");
}

#[test]
fn a_bare_world_has_its_decided_light_with_and_without_weather() {
    let mut or = WorldOracles::bare();
    let (st, site) = world_at(45.0, 10.0);
    for weather in [
        None,
        Some(Arc::new(Const(sample(10.0, 0.0, 0.0))) as Arc<dyn crate::oracles::WeatherOracle>),
    ] {
        or.weather = weather;
        for (bare_lux, want) in [
            (None, None),
            (Some(0.5), Some(0.5)),
            (Some(f64::NAN), None),
            (Some(-1.0), None),
        ] {
            or.bare_lux = bare_lux;
            assert_eq!(lux_at(&st, &or, site, st.now), want, "{bare_lux:?}");
            assert_eq!(
                outside_body_env(&st, &or, site, st.now).lux,
                want,
                "{bare_lux:?}"
            );
        }
    }
}

#[test]
fn the_outside_takes_the_slope_and_the_light_of_the_planet_model() {
    let model = small_model();
    let (lat, lon) = sloping_land(&model.planet);
    let want = model
        .planet
        .gradient(lat, lon, 1.0)
        .expect("gradient")
        .slope_deg;
    let mut or = WorldOracles::bare();
    or.model = Some(model);
    assert_eq!(slope_deg(&or, lat, lon), Some(want));
    assert_eq!(
        slope_deg(&or, f64::NAN, lon),
        None,
        "a failed gradient is unknown, not level"
    );

    let (st, site) = world_at(lat, lon);
    let bare = BodyEnv {
        slope_deg: Some(want),
        ..BodyEnv::default()
    };
    assert_eq!(
        outside_body_env(&st, &or, site, st.now),
        bare,
        "the hill stays without weather"
    );
    or.bare_lux = Some(0.5);
    assert_eq!(
        lux_at(&st, &or, site, st.now),
        None,
        "a planet has its own light, not the constant one"
    );

    let w = sample(10.0, 0.0, 0.0);
    or.weather = Some(Arc::new(Const(w)));
    let e = outside_body_env(&st, &or, site, st.now);
    assert_eq!((e.air_c, e.rh), (Some(w.air_c), Some(w.rh)));
    assert!(e.lux.is_some(), "a planet has a sky");
    assert_eq!(
        (e.lux, e.slope_deg, e.surface),
        (lux_at(&st, &or, site, st.now), Some(want), None)
    );
}

/// w1 3.27: sun, moons and stars under the cloud and the fog of the hour, as in a scene.
#[test]
fn the_light_of_a_planet_is_its_full_sky_under_the_cloud_and_the_fog_of_the_hour() {
    let model = small_model();
    let (lat, lon) = sloping_land(&model.planet);
    let (st, site) = world_at(lat, lon);
    let mut or = WorldOracles::bare();
    or.model = Some(model.clone());
    let sky = |at: Instant| {
        we_sky::light::sky_view(&model.sky, lat, lon, st.epoch.seconds(at)).expect("sky")
    };
    let hours = || (0..24).map(|h| st.now.saturating_add(Span::hours(h)));

    let wx = crate::EngineWeather::from_model(&model, st.epoch);
    or.weather = Some(Arc::new(wx.clone()));
    for at in hours() {
        let h = wx.hour(lat, lon, at).expect("weather");
        let want = we_sky::light::lux_outdoor(&sky(at), h.cloud, h.fog).expect("light");
        assert_eq!(
            outside_body_env(&st, &or, site, at).lux,
            Some(want),
            "{at:?}"
        );
        assert_eq!(lux_at(&st, &or, site, at), Some(want), "{at:?}");
    }

    let cloud = sample(10.0, 0.0, 0.0).cloud;
    for at in hours() {
        let lux = [false, true].map(|fog| {
            or.weather = Some(Arc::new(Const(WeatherSample {
                fog,
                ..sample(10.0, 0.0, 0.0)
            })));
            outside_body_env(&st, &or, site, at).lux
        });
        let want = [false, true]
            .map(|fog| we_sky::light::lux_outdoor(&sky(at), cloud, fog).expect("light"));
        assert_eq!(lux, want.map(Some), "{at:?}");
        assert!(want[1] < want[0], "fog dims day and night: {want:?}");
    }
}

#[test]
fn a_dwelling_floor_is_level_and_dry_in_any_weather() {
    let at = Instant::at_minute(1_000_000);
    for w in [
        sample(10.0, 5.0, 0.0),
        sample(-10.0, 5.0, 5.0),
        sample(30.0, 0.0, 0.0),
    ] {
        let or = WorldOracles {
            weather: Some(Arc::new(Const(w))),
            ..WorldOracles::bare()
        };
        let len = Span::minutes(1440);
        let from = at.saturating_add(-len);
        let day = shelter_at(&or, 50.0, 10.0, len, at, HEARTH).expect("env");
        let slices = shelter_slices(&or, 50.0, 10.0, len, from, at, HEARTH).expect("slices");
        assert_eq!(slices.len(), 24);
        for e in std::iter::once(&day).chain(slices.iter().map(|s| &s.env)) {
            assert_eq!(
                (e.lux, e.slope_deg, e.surface),
                (None, Some(0.0), Some(Surface::Dry)),
                "{w:?}"
            );
        }
    }
}

/// From the war to the pace of a walk: where the climate has a cold rain, its veil leaves snow, and who goes over it is
/// slower.
#[test]
fn a_veil_leaves_snow_where_the_climate_has_rain() {
    use crate::oracles::WeatherOracle;
    use crate::weather::tests::{engine, war};
    /// The war, in years since the epoch of the weather.
    const T: f64 = 0.1;
    let (climate, veiled) = (engine(), engine().under(Some(war(T))));
    // The snow on the ground at the end of a day, what a walker finds there, and his pace.
    let after = |air: &crate::EngineWeather, lat: f64, lon: f64, day: LocalDay| {
        let mut or = WorldOracles::bare();
        let (mut st, ids) = crate::tests::world(77, &or);
        let site = crate::tests::site_a();
        let s = st.sites.get_mut(site).expect("site");
        (s.lat, s.lon, s.local_day) = (lat, lon, crate::time::SiteDay::unit(1440, lon));
        st.epoch = we_core::time::Epoch::default();
        let clock = st.sites.get(site).expect("site").clock(st.epoch);
        st.now = clock.day_start(day).saturating_add(Span::hours(1));
        or.weather = Some(Arc::new(air.clone()));
        lay_snow(&mut st, site, 0.0, 1);
        end_day(&mut st, &or, site);
        let swe_mm = st.sites.get(site).expect("site").hazards.state.swe_mm;
        let ground = outside_ground(&st, &or, site, st.now).expect("weather");
        let pace = WalkPace::of(&st, &or, ids[2], st.now).expect("a body");
        (swe_mm, ground.surface, pace.outdoors_ms)
    };
    // The wettest day of the cold months whose hours all lie a little above freezing and whose snow, if any fell, does
    // not stay on the ground: at such temperatures the wet bulb gives real snow too.
    let mut found = None;
    for (lat, lon) in [
        (45.0, 10.0),
        (45.0, -100.0),
        (50.0, -100.0),
        (50.0, -80.0),
        (55.0, -100.0),
        (60.0, -90.0),
    ] {
        let clock = crate::time::SiteDay::unit(1440, lon).clock(we_core::time::Epoch::default());
        let of_year = |t: f64| {
            clock
                .local(Instant::at_minute((t * 525_960.0) as i64))
                .day
                .0
        };
        let mut days: Vec<(f64, LocalDay)> = Vec::new();
        for d in of_year(T + 0.27)..of_year(T + 1.0) {
            let rows = climate
                .hazard_hours(lat, lon, clock.day_start(LocalDay(d)), 24)
                .expect("rows");
            let rain: f64 = rows.iter().map(|r| r.rain_mm).sum();
            if rain >= 2.0 && rows.iter().all(|r| (0.5..=4.0).contains(&r.temp_c)) {
                days.push((rain, LocalDay(d)));
            }
        }
        days.sort_by(|a, b| b.0.total_cmp(&a.0));
        found = days.into_iter().find_map(|(rain, d)| {
            let wet = after(&climate, lat, lon, d);
            (wet.1 != Some(Surface::Snow)).then_some((rain, lat, lon, d, wet))
        });
        if found.is_some() {
            break;
        }
    }
    let (rain, lat, lon, day, wet) = found.expect("a day of cold rain that leaves no snow");
    let white = after(&veiled, lat, lon, day);
    assert!(
        white.0 > wet.0,
        "{rain} mm at {lat}, {lon}: {white:?} under the veil, {wet:?} without"
    );
    assert_eq!(white.1, Some(Surface::Snow), "{white:?}");
    assert!(
        0.0 < white.2 && white.2 < wet.2,
        "{white:?} against {wet:?}"
    );
}
