//! p4 6 checks on the spec fixtures and regressions from review: one-day months with a deep perihelion
//! swing, retrograde conventions (direct parameters and `from_system`), short years, fast rotation,
//! poles, map winds, midnight and month-boundary continuity and cache keys.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::calendar::{Calendar, CalendarConfig};
use we_sky::sky::{sun_at, sun_times};
use we_sky::system::{build_system, earth_spec};
use we_sky::weather::engine::*;
use we_sky::weather::fixtures;
use we_sky::weather::physics as ph;
use we_sky::weather::planet::PlanetParams;
use we_sky::weather::ClimateColumns;

fn seed(n: u64) -> Stream {
    Stream::root(WorldSeed(n))
}

fn spec_earth() -> WeatherEngine {
    let (c, p) = fixtures::spec_earth_like(6.0);
    WeatherEngine::new(c, p, seed(11)).unwrap()
}

/// Hour (0-based) of the highest sun in weather day `day` at a point.
fn noon_hour(w: &WeatherEngine, lat: f64, lon: f64, day: i64) -> i64 {
    let d = i64::from(w.day_h());
    let hs = w
        .hours(WeatherPoint::new(lat, lon), day * d, d as usize)
        .unwrap();
    (0..d)
        .max_by(|&a, &b| {
            hs[a as usize]
                .sun_elevation_deg
                .total_cmp(&hs[b as usize].sun_elevation_deg)
        })
        .unwrap()
}

#[test]
fn spec_fixture_matches_the_reference_formulas() {
    let (c, p) = fixtures::spec_earth_like(6.0);
    assert_eq!(c.lat.len(), 30 * 60);
    assert_eq!((c.lat[0], c.lon[0]), (-87.0, -177.0));
    let i = c.lat.iter().position(|&l| l == 3.0).unwrap();
    let s = we_core::math::sin(we_core::math::to_rad(3.0));
    assert!((c.tm[i] - (300.15 - 45.0 * s * s)).abs() < 1e-12);
    let sea = c.sea.as_ref().unwrap();
    let share = sea.iter().filter(|&&x| x).count() as f64 / sea.len() as f64;
    assert!(share > 0.4 && share < 0.9, "sea share {share}");
    assert_eq!(p, PlanetParams::earth());
    let (_, lp) = fixtures::spec_tidally_locked(6.0, 11.2);
    assert!(lp.tidally_locked && (lp.rotation_h - 11.2 * 24.0).abs() < 1e-12);
    let (_, sp) = fixtures::spec_slow_rotator(6.0);
    assert_eq!(
        (sp.rotation_h, sp.obliquity_deg, sp.radius_km),
        (600.0, 5.0, 6000.0)
    );
}

#[test]
fn one_day_months_with_a_deep_perihelion_swing_stay_finite() {
    // Review: k = (mt - floor)/(mt - low) was 0/0 in one-day months; NaN reached heat_index_c and panicked.
    let (c, _) = fixtures::earth_like(400);
    let n = c.lat.len();
    let c = ClimateColumns {
        tm: vec![200.0; n],
        tj: Some(vec![280.0; n]),
        td: Some(vec![120.0; n]),
        precip: vec![500.0; n],
        sea: Some(vec![false; n]),
        h: Some(vec![0.0; n]),
        ..c
    };
    let p = PlanetParams {
        year_h: 264.0,
        eccentricity: 0.9,
        perihelion_deg: 165.0,
        ..PlanetParams::earth()
    };
    let w = WeatherEngine::new(c, p, seed(3)).unwrap();
    let pt = WeatherPoint::new(10.0, 20.0);
    let floor = w.site(pt).unwrap().t_floor_k - 273.15;
    for d in 0..44 {
        assert_eq!(
            w.month_start(w.month_of_day(d) + 1) - w.month_start(w.month_of_day(d)),
            1,
            "one-day months"
        );
        let m = w.day_mean_temp_c(pt, d).unwrap();
        assert!(m.is_finite(), "day {d} mean {m}");
        assert!(
            m >= floor - 1e-9,
            "day {d} mean {m} below the floor {floor}"
        );
        let day_h = i64::from(w.day_h());
        for h in w.hours(pt, d * day_h, day_h as usize).unwrap() {
            assert!(
                h.temp_c.is_finite() && h.feels_like_c.is_finite(),
                "hour {} {h:?}",
                h.t_h
            );
            assert!(
                h.temp_c >= floor - 1e-9,
                "hour {} at {} below the floor {floor}",
                h.t_h,
                h.temp_c
            );
        }
    }
    // NaN input passes through the comfort indices instead of panicking.
    assert!(ph::heat_index_c(f64::NAN, 50.0).is_nan());
    assert!(ph::feels_like_c(f64::NAN, 50.0, 3.0).is_nan());
}

#[test]
fn retrograde_parameters_shift_noon_and_storm_spin() {
    // p4 6: rotation -23.9345 h: (noon(90) - noon(0)) mod 24 = 6; all northern storms have hemisphere < 0.
    let (c, _) = fixtures::spec_earth_like(6.0);
    let w = WeatherEngine::new(
        c,
        PlanetParams {
            rotation_h: -23.9345,
            ..PlanetParams::earth()
        },
        seed(11),
    )
    .unwrap();
    let off = (noon_hour(&w, 0.0, 90.0, 40) - noon_hour(&w, 0.0, 0.0, 40)).rem_euclid(24);
    assert_eq!(off, 6);
    let mut north = 0;
    for d in 0..60 {
        for s in w.storms_born_on(d).iter().filter(|s| s.nodes[0].lat > 0.0) {
            north += 1;
            assert!(s.hemisphere < 0.0, "storm {:?} spins prograde", s.id);
        }
    }
    assert!(north > 50, "{north} northern storms");
    assert!(ph::coriolis(45.0, -23.9345) < 0.0);
}

#[test]
fn from_system_retrograde_spin_agrees_with_the_sky() {
    // Review: obliquity > 90 folded the latitude frame but kept a negative rotation.
    let mut spec = earth_spec();
    spec.planet.obliquity_deg = Some(170.0);
    let sys = build_system(&spec, seed(1)).unwrap();
    assert_eq!(sys.spin.sgn, -1.0);
    let cal = Calendar::new(&sys, CalendarConfig::default());
    let p = PlanetParams::from_system(
        &sys,
        &cal,
        1.0,
        we_sky::weather::physics::R_DRY,
        we_sky::weather::physics::CP_DRY,
        6.5,
    );
    assert!((p.obliquity_deg - 10.0).abs() < 1e-9);
    // The sky: the sun rises in the east in this frame.
    let st = sun_times(&sys, 0.0, 0.0, 10).unwrap();
    let az = sun_at(&sys, 0.0, 0.0, st.sunrise_s.unwrap())
        .unwrap()
        .azimuth_deg;
    assert!(az > 0.0 && az < 180.0, "sunrise azimuth {az}");
    // The weather: prograde in the same frame.
    assert!(p.rotation_h > 0.0, "rotation {}", p.rotation_h);
    assert!(ph::coriolis(45.0, p.rotation_h) > 0.0);
    let (c, _) = fixtures::spec_earth_like(6.0);
    let w = WeatherEngine::new(c, p, seed(11)).unwrap();
    assert_eq!(w.weather_calendar().spin, 1.0);
    let d = i64::from(w.day_h());
    let off = (noon_hour(&w, 0.0, 0.0, 40) - noon_hour(&w, 0.0, 90.0, 40)).rem_euclid(d);
    assert!(
        (off - d / 4).abs() <= 1,
        "noon at lon 90 is a quarter day earlier: {off} of {d}"
    );
    // Trades blow from the east at 15N over the open sea.
    let trades = (-180..180)
        .step_by(10)
        .filter_map(|lon| w.site(WeatherPoint::new(15.0, f64::from(lon))).ok())
        .filter(|s| s.sea);
    let us: Vec<f64> = trades.map(|s| s.u).collect();
    assert!(!us.is_empty());
    assert!(
        us.iter().sum::<f64>() / (us.len() as f64) < 0.0,
        "trade winds {us:?}"
    );
    let mut north = 0;
    for day in 0..30 {
        for s in w
            .storms_born_on(day)
            .iter()
            .filter(|s| s.nodes[0].lat > 0.0)
        {
            north += 1;
            assert!(s.hemisphere > 0.0);
        }
    }
    assert!(north > 20, "{north} northern storms");
}

#[test]
fn short_years_keep_a_consistent_calendar() {
    let (c, _) = fixtures::spec_earth_like(6.0);
    for days in [5.5, 11.2, 1.25, 3.0] {
        let year_h = days * 24.0;
        let w = WeatherEngine::new(
            c.clone(),
            PlanetParams {
                year_h,
                ..PlanetParams::earth()
            },
            seed(1),
        )
        .unwrap();
        for k in 0..500 {
            // Weather time is whole hours (the calendar floors t_h first).
            let t = f64::from(k * 7 - 300);
            let info = w.calendar(t);
            assert_eq!(
                info.year,
                (t / year_h).floor() as i64,
                "year length {days} d at {t}"
            );
            assert!(
                (0.0..1.0).contains(&info.year_fraction),
                "{}",
                info.year_fraction
            );
        }
        if days == 3.0 {
            assert!(
                (0..20).all(|m| w.month_start(m + 1) - w.month_start(m) == 1),
                "3-day year: month = 1 day"
            );
        }
    }
}

#[test]
fn fast_rotators_keep_a_diurnal_cycle() {
    // p4 6: rotation 1.4, 2.49, 3.4 h: day_h >= 6 and diurnal range > 0.5 K.
    let (c, _) = fixtures::spec_earth_like(6.0);
    for rot in [1.4, 2.49, 3.4] {
        let w = WeatherEngine::new(
            c.clone(),
            PlanetParams {
                rotation_h: rot,
                ..PlanetParams::earth()
            },
            seed(1),
        )
        .unwrap();
        assert!(w.day_h() >= 6, "rotation {rot}: day_h {}", w.day_h());
        let d = i64::from(w.day_h());
        let mut range = 0.0;
        for day in 0..10 {
            let hs = w
                .hours(WeatherPoint::new(30.0, 20.0), day * d, d as usize)
                .unwrap();
            let hi = hs
                .iter()
                .map(|h| h.temp_c)
                .fold(f64::NEG_INFINITY, f64::max);
            let lo = hs.iter().map(|h| h.temp_c).fold(f64::INFINITY, f64::min);
            range += (hi - lo) / 10.0;
        }
        assert!(range > 0.5, "rotation {rot}: mean diurnal range {range}");
    }
}

#[test]
fn poles_are_the_same_for_every_longitude() {
    let w = spec_earth();
    for lat in [90.0, -90.0] {
        let a = w.hour(WeatherPoint::new(lat, 0.0), 1234.0).unwrap();
        for lon in [90.0, -120.0, 179.0] {
            assert_eq!(
                w.hour(WeatherPoint::new(lat, lon), 1234.0).unwrap(),
                a,
                "lat {lat} lon {lon}"
            );
        }
    }
}

#[test]
fn mars_like_world_has_a_large_hourly_range() {
    // p4 6: diurnal range > 40 K; Mars-like hourly range in [55, 110] K at (0, 0).
    let (c, p) = fixtures::spec_dry_planet(6.0);
    let w = WeatherEngine::new(c, p, seed(4)).unwrap();
    let d = i64::from(w.day_h());
    let hs = w
        .hours(WeatherPoint::new(0.0, 0.0), 0, (40 * d) as usize)
        .unwrap();
    let hi = hs
        .iter()
        .map(|h| h.temp_c)
        .fold(f64::NEG_INFINITY, f64::max);
    let lo = hs.iter().map(|h| h.temp_c).fold(f64::INFINITY, f64::min);
    assert!(
        (55.0..=110.0).contains(&(hi - lo)),
        "hourly range {}",
        hi - lo
    );
    let day = w.day(WeatherPoint::new(0.0, 0.0), 5.0).unwrap();
    assert!(
        day.temp_max_c - day.temp_min_c > 40.0,
        "diurnal range {}",
        day.temp_max_c - day.temp_min_c
    );
    assert!(hs.iter().all(|h| h.precip_mm == 0.0 && !h.fog));
}

#[test]
fn map_wind_magnitude_is_respected() {
    // p4 6: map u = 20 m/s gives a mean wind > (u = 1 case) + 10.
    let mean_wind = |u: f64| {
        let (mut c, p) = fixtures::spec_earth_like(6.0);
        let n = c.lat.len();
        c.wind_u = Some(vec![u; n]);
        c.wind_v = Some(vec![0.0; n]);
        let w = WeatherEngine::new(c, p, seed(11)).unwrap();
        let hs = w.hours(WeatherPoint::new(48.0, 15.0), 0, 24 * 60).unwrap();
        hs.iter().map(|h| h.wind_ms).sum::<f64>() / hs.len() as f64
    };
    let (strong, weak) = (mean_wind(20.0), mean_wind(1.0));
    assert!(strong > weak + 10.0, "{strong} vs {weak}");
}

#[test]
fn climate_of_weather_at_48n_15e() {
    // p4 6: over 1500 days: mean wind in [2.5, 10]; wet-day (>= 1 mm) share in [0.18, 0.5]; storm-day
    // share < 0.03.
    let w = spec_earth();
    let pt = WeatherPoint::new(48.0, 15.0);
    let days: Vec<DayWeather> = (0..1500)
        .map(|d| w.day(pt, f64::from(d)).unwrap())
        .collect();
    let n = days.len() as f64;
    let wind = days.iter().map(|d| d.wind_ms).sum::<f64>() / n;
    let wet = days.iter().filter(|d| d.precip_mm >= 1.0).count() as f64 / n;
    let storm = days.iter().filter(|d| d.storm_hours > 0).count() as f64 / n;
    assert!((2.5..=10.0).contains(&wind), "mean wind {wind}");
    assert!((0.18..=0.5).contains(&wet), "wet-day share {wet}");
    assert!(storm < 0.03, "storm-day share {storm}");
}

#[test]
fn month_boundaries_and_midnights_are_continuous() {
    let w = spec_earth();
    // p4 6: month boundary jump of the daily temperature < 16 K (months 100-111 at 45N 10E).
    let pt = WeatherPoint::new(45.0, 10.0);
    for m in 100..112 {
        let d = w.month_start(m);
        let jump =
            (w.day_mean_temp_c(pt, d).unwrap() - w.day_mean_temp_c(pt, d - 1).unwrap()).abs();
        assert!(jump < 16.0, "month {m} boundary jump {jump}");
    }
    // No midnight step: mean |dT| at midnight < 1.5x the overall mean; max hourly step < 6 K (48N 15E, 90 days).
    let hs = w.hours(WeatherPoint::new(48.0, 15.0), 0, 24 * 90).unwrap();
    let steps: Vec<(u32, f64)> = hs
        .windows(2)
        .map(|p| (p[1].hour_of_day, (p[1].temp_c - p[0].temp_c).abs()))
        .collect();
    let all = steps.iter().map(|s| s.1).sum::<f64>() / steps.len() as f64;
    let mid: Vec<f64> = steps.iter().filter(|s| s.0 == 0).map(|s| s.1).collect();
    let mid_mean = mid.iter().sum::<f64>() / mid.len() as f64;
    let max = steps.iter().map(|s| s.1).fold(0.0, f64::max);
    assert!(mid_mean < 1.5 * all, "midnight {mid_mean} vs overall {all}");
    assert!(max < 6.0, "max hourly step {max}");
}

#[test]
fn close_but_different_inputs_do_not_share_cache_entries() {
    let w = spec_earth();
    let fresh = spec_earth();
    let a = WeatherPoint::new(45.0, -90.0 + 2e-7);
    let b = WeatherPoint::new(45.0, -90.0 - 2e-7);
    let _ = w.hour(a, 500.0).unwrap();
    assert_eq!(w.hour(b, 500.0).unwrap(), fresh.hour(b, 500.0).unwrap());
    let e1 = WeatherPoint::at(30.0, 20.0, 99.96);
    let e2 = WeatherPoint::at(30.0, 20.0, 100.04);
    let h1 = w.hour(e1, 700.0).unwrap();
    let h2 = w.hour(e2, 700.0).unwrap();
    assert_eq!(h2, fresh.hour(e2, 700.0).unwrap());
    assert_ne!(
        h1.pressure_hpa, h2.pressure_hpa,
        "different elevations give different pressure"
    );
}

#[test]
fn normal_peaks_by_hemisphere() {
    // p4 6: northern normal peak month in [3, 5], southern in [9, 11].
    let w = spec_earth();
    let peak = |lat: f64| {
        (0..12)
            .max_by(|&a, &b| {
                let ta = w
                    .climate_normal(WeatherPoint::new(lat, 30.0), f64::from(a))
                    .unwrap()
                    .0;
                let tb = w
                    .climate_normal(WeatherPoint::new(lat, 30.0), f64::from(b))
                    .unwrap()
                    .0;
                ta.total_cmp(&tb)
            })
            .unwrap()
    };
    assert!((3..=5).contains(&peak(45.0)), "north peak {}", peak(45.0));
    assert!(
        (9..=11).contains(&peak(-45.0)),
        "south peak {}",
        peak(-45.0)
    );
}

#[test]
fn long_run_mean_matches_the_map() {
    // p4 6: 200-year mean of the monthly temperature = site tm +/- 0.25 K.
    let w = spec_earth();
    for pt in [
        WeatherPoint::new(45.0, 10.0),
        WeatherPoint::new(-20.0, 140.0),
    ] {
        let tm = w.site(pt).unwrap().tm_k - 273.15;
        let months = 200 * 12;
        let mean = (0..months)
            .map(|m| w.month(pt, f64::from(m), false).unwrap().temp_c)
            .sum::<f64>()
            / f64::from(months);
        assert!((mean - tm).abs() < 0.25, "200-year mean {mean} vs tm {tm}");
    }
}

#[test]
fn spec_fixture_storm_climatology() {
    // p4 6 on the reference fixture (earth_like(6 deg), seed 11): ETC per day in [3, 7], TC per year in
    // [60, 130], > 400 TCs in 3000 days, all born at |lat| >= 5 and < 41.
    let w = spec_earth();
    let (mut etc, mut tc) = (0u32, 0u32);
    for d in 0..3000 {
        for s in w.storms_born_on(d).iter() {
            match s.kind {
                we_sky::weather::storms::StormKind::Extratropical => etc += 1,
                we_sky::weather::storms::StormKind::Tropical => {
                    tc += 1;
                    let lat = s.nodes[0].lat.abs();
                    assert!((5.0..41.0).contains(&lat), "TC born at {lat}");
                }
            }
        }
    }
    let years = 3000.0 * 24.0 / w.planet().year_h;
    let (etc_day, tc_year) = (f64::from(etc) / 3000.0, f64::from(tc) / years);
    assert!((3.0..=7.0).contains(&etc_day), "ETC per day {etc_day}");
    assert!((60.0..=130.0).contains(&tc_year), "TC per year {tc_year}");
    assert!(tc > 400, "{tc} TCs");
}

#[test]
fn synchronous_rotation_without_the_flag_has_a_fixed_sun() {
    // p4 6: rot 2400 h, year 100 d, not flagged as locked: the sun elevation is constant.
    let (c, _) = fixtures::spec_earth_like(6.0);
    let p = PlanetParams {
        rotation_h: 2400.0,
        year_h: 2400.0,
        obliquity_deg: 0.0,
        ..PlanetParams::earth()
    };
    let w = WeatherEngine::new(c, p, seed(1)).unwrap();
    let hs = w.hours(WeatherPoint::new(20.0, 30.0), 0, 24 * 30).unwrap();
    let e0 = hs[0].sun_elevation_deg;
    assert!(
        hs.iter().all(|h| (h.sun_elevation_deg - e0).abs() < 1e-6),
        "sun moves"
    );
}

/// Places of the rain tests on `fixtures::earth_like(600)`.
const RAIN_PLACES: [(f64, f64); 5] = [
    (10.0, 30.0),
    (45.0, 10.0),
    (-20.0, 140.0),
    (5.0, -60.0),
    (36.8, 20.0),
];

fn rain_engine() -> WeatherEngine {
    let (c, p) = fixtures::earth_like(600);
    WeatherEngine::new(c, p, seed(42)).unwrap()
}

/// One climate everywhere, flat: mean, July and January temperature (K) and rain (mm a year).
fn uniform(tm: f64, tj: f64, td: f64, precip: f64, sea: bool) -> WeatherEngine {
    let (c, p) = fixtures::earth_like(400);
    let n = c.lat.len();
    let c = ClimateColumns {
        tm: vec![tm; n],
        tj: Some(vec![tj; n]),
        td: Some(vec![td; n]),
        precip: vec![precip; n],
        sea: Some(vec![sea; n]),
        h: Some(vec![0.0; n]),
        ..c
    };
    WeatherEngine::new(c, p, seed(17)).unwrap()
}

#[test]
fn rain_brings_the_air_to_92_percent() {
    // p4 3.12: the rain of the three hours before and after gives water to the air at constant energy. R mm of it take the air
    // the part R / (R + 3) of the way to 92 % of what it can hold: a downpour nearly all of it, a drizzle little.
    let w = rain_engine();
    let (mut rain_hours, mut raised, mut warm, mut drizzle, mut dry) = (0usize, 0, 0, 0, 0);
    for (lat, lon) in RAIN_PLACES {
        let hours = w.hours(WeatherPoint::new(lat, lon), 0, 8760).unwrap();
        for (k, h) in hours.iter().enumerate().skip(3).take(8760 - 6) {
            if h.precip_mm <= 0.0 || h.vapor_hpa >= 0.5 * h.pressure_hpa {
                continue;
            }
            rain_hours += 1;
            let near: f64 = hours[k - 3..=k + 3].iter().map(|h| h.precip_mm).sum();
            let part = near / (near + 3.0);
            // On that way the air never gets colder than its wet bulb, and it had no less than no vapour before.
            let full = h.vapor_hpa / (h.rh_pct / 100.0) * es_share(h.wet_bulb_c, h.temp_c);
            assert!(
                h.vapor_hpa >= 0.92 * part * full * (1.0 - 1e-6),
                "({lat}, {lon}) t {}: rh {} after {near} mm",
                h.t_h,
                h.rh_pct
            );
            if near >= 9.0 {
                // Three quarters of the way and more.
                assert!(
                    h.rh_pct > 69.0,
                    "({lat}, {lon}) t {}: rh {} after {near} mm",
                    h.t_h,
                    h.rh_pct
                );
                raised += 1;
                warm += usize::from(h.temp_c >= 20.0);
            } else if near < 0.5 {
                drizzle += 1;
                dry += usize::from(h.rh_pct < 80.0);
            }
        }
    }
    assert!(rain_hours > 500, "{rain_hours} rain hours");
    assert!(
        raised > 20 && warm > 0,
        "{raised} hours of steady rain, {warm} at 20 C or warmer"
    );
    assert!(
        dry > 0,
        "none of {drizzle} hours of drizzle left the air dry"
    );
}

/// What air can hold at `a` against what it can hold at `b`, C (Magnus over water).
fn es_share(a: f64, b: f64) -> f64 {
    let f = |t: f64| 17.625 * t / (t + 243.04);
    (f(a) - f(b)).exp()
}

#[test]
fn rain_keeps_the_mean_of_the_day_and_of_the_month() {
    let w = rain_engine();
    let day_h = i64::from(w.day_h());
    for (lat, lon) in RAIN_PLACES {
        let pt = WeatherPoint::new(lat, lon);
        for m in 0..12 {
            let (d0, d1) = (w.month_start(m), w.month_start(m + 1));
            let mut sum = 0.0;
            for d in d0..d1 {
                let hours = w.hours(pt, d * day_h, day_h as usize).unwrap();
                let mean = hours.iter().map(|h| h.temp_c).sum::<f64>() / day_h as f64;
                let day = w.day_mean_temp_c(pt, d).unwrap();
                assert!(
                    (mean - day).abs() < 1e-9,
                    "({lat}, {lon}) day {d}: hours {mean}, day {day}"
                );
                sum += mean;
            }
            let month = w.month(pt, m as f64, false).unwrap().temp_c;
            let days = sum / (d1 - d0) as f64;
            assert!(
                (days - month).abs() < 1e-6,
                "({lat}, {lon}) month {m}: days {days}, month {month}"
            );
        }
    }
}

#[test]
fn rain_in_a_hot_land_is_not_deadly() {
    let w = uniform(309.15, 309.15, 309.15, 600.0, false);
    let hours = w.hours(WeatherPoint::new(20.0, 20.0), 0, 3 * 8760).unwrap();
    let mut wet_bulbs: Vec<f64> = hours
        .iter()
        .filter(|h| h.precip_mm > 0.0)
        .map(|h| h.wet_bulb_c)
        .collect();
    assert!(wet_bulbs.len() > 100, "{} rain hours", wet_bulbs.len());
    wet_bulbs.sort_by(f64::total_cmp);
    let p95 = wet_bulbs[wet_bulbs.len() * 95 / 100];
    assert!(
        p95 < 35.0,
        "95th percentile of the wet bulb in rain {p95} C"
    );
    // Moistened at its own temperature the mean air of this land would be at the limit of life already.
    assert!(ph::wet_bulb_c(36.0, 92.0) > 34.8);
}

#[test]
fn a_wet_day_is_cooler_than_a_dry_one_of_its_month() {
    let w = uniform(309.15, 309.15, 309.15, 600.0, false);
    let pt = WeatherPoint::new(20.0, 20.0);
    let (mut wet, mut dry) = (Vec::new(), Vec::new());
    for d in 0..3 * 365 {
        let mm = w.day_precip_mm(pt, d).unwrap();
        // Against the mean of its own month, so slow swings of the climate do not count.
        let month = w.month(pt, w.month_of_day(d) as f64, false).unwrap().temp_c;
        let off = w.day_mean_temp_c(pt, d).unwrap() - month;
        if mm >= 5.0 {
            wet.push(off);
        } else if mm <= 0.0 {
            dry.push(off);
        }
    }
    let mean = |xs: &[f64]| xs.iter().sum::<f64>() / xs.len() as f64;
    assert!(
        wet.len() > 10 && dry.len() > 100,
        "{} wet and {} dry days",
        wet.len(),
        dry.len()
    );
    assert!(
        mean(&wet) < mean(&dry),
        "wet {} K, dry {} K off the month",
        mean(&wet),
        mean(&dry)
    );
}

#[test]
fn thunder_days_are_those_of_the_climate() {
    let days_a_year = |w: &WeatherEngine, lat: f64| {
        let days = (0..3 * 365)
            .filter(|&d| {
                w.day(WeatherPoint::new(lat, 20.0), f64::from(d))
                    .unwrap()
                    .thunder_hours
                    > 0
            })
            .count();
        days as f64 / 3.0
    };
    let temperate = days_a_year(&uniform(283.15, 293.15, 273.15, 650.0, false), 48.0);
    assert!(
        (4.0..=45.0).contains(&temperate),
        "temperate land: {temperate} thunder days a year"
    );
    let equator = days_a_year(&uniform(298.15, 298.15, 298.15, 1700.0, false), 2.0);
    assert!(
        (70.0..=220.0).contains(&equator),
        "wet equator: {equator} thunder days a year"
    );
    let sea = days_a_year(&uniform(299.15, 299.15, 299.15, 1100.0, true), 15.0);
    assert!(sea <= 25.0, "trade-wind sea: {sea} thunder days a year");
    let tundra = days_a_year(&uniform(265.15, 283.15, 247.15, 350.0, false), 68.0);
    assert!(tundra <= 5.0, "tundra: {tundra} thunder days a year");
}
