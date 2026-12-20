//! Property tests (proptest): ranges and determinism of the sky, tide and weather oracles over random
//! places and times.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use proptest::prelude::*;
use std::sync::OnceLock;
use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::light::{lux_outdoor, sky_view};
use we_sky::sky::*;
use we_sky::system::{build_system, earth_spec, PlanetSystem};
use we_sky::tides::{coast_response, height_m, tide_at, CoastPoint};
use we_sky::weather::engine::{WeatherEngine, WeatherPoint};
use we_sky::weather::fixtures;

fn sys() -> &'static PlanetSystem {
    static S: OnceLock<PlanetSystem> = OnceLock::new();
    S.get_or_init(|| build_system(&earth_spec(), Stream::root(WorldSeed(1))).unwrap())
}

fn weather() -> &'static WeatherEngine {
    static W: OnceLock<WeatherEngine> = OnceLock::new();
    W.get_or_init(|| {
        let (c, p) = fixtures::earth_like(600);
        WeatherEngine::new(c, p, Stream::root(WorldSeed(4))).unwrap()
    })
}

proptest! {
    // Fixed seed: the property inputs are reproducible run to run (engine determinism rule).
    #![proptest_config(ProptestConfig { cases: 96, rng_seed: proptest::test_runner::RngSeed::Fixed(0x5ee_d5c1), failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn sun_and_moon_stay_in_range(lat in -90.0f64..=90.0, lon in -180.0f64..180.0, t in -1.0e10f64..1.0e10) {
        let s = sys();
        let sun = sun_at(s, lat, lon, t).unwrap();
        prop_assert!((-90.0..=90.0).contains(&sun.altitude_deg));
        prop_assert!((0.0..360.0).contains(&sun.azimuth_deg) || sun.azimuth_deg == 360.0);
        prop_assert!(sun.declination_deg.abs() <= 23.5);
        let ph = moon_phase(s, 0, t).unwrap();
        prop_assert!((0.0..=1.0).contains(&ph.illumination));
        prop_assert!(ph.distance_km > 3.5e5 && ph.distance_km < 4.1e5, "{}", ph.distance_km);
        // Same query, same bits.
        prop_assert_eq!(sun_at(s, lat, lon, t).unwrap(), sun);
    }

    #[test]
    fn lux_is_bounded_and_monotone_in_cloud(lat in -89.0f64..=89.0, lon in -180.0f64..180.0, t in 0.0f64..1.0e9, c in 0.0f64..=1.0) {
        let v = sky_view(sys(), lat, lon, t).unwrap();
        let clear = lux_outdoor(&v, 0.0, false).unwrap();
        let cloudy = lux_outdoor(&v, c, false).unwrap();
        prop_assert!(clear > 0.0 && clear < 1.5e5, "{clear}");
        prop_assert!(cloudy <= clear + 1e-9);
        prop_assert!(lux_outdoor(&v, c, true).unwrap() <= cloudy + 1e-9);
    }

    #[test]
    fn tide_stays_under_the_cap(lat in -80.0f64..=80.0, lon in -180.0f64..180.0, t in -1.0e9f64..1.0e9) {
        let s = sys();
        let c = coast_response(s, &CoastPoint { lat, lon, ..CoastPoint::default() }).unwrap();
        let z = height_m(s, &c, t);
        prop_assert!(z.abs() <= c.cap_m);
        let st = tide_at(s, &c, t);
        prop_assert_eq!(st.height_m, z);
        prop_assert!(st.unlimited_swing_m.abs() <= c.swing_bound_m * (1.0 + 1e-9) + 1e-9);
    }

    #[test]
    fn weather_hour_is_physical(lat in -90.0f64..=90.0, lon in -180.0f64..180.0, t in 0.0f64..200_000.0) {
        let w = weather();
        let p = WeatherPoint::new(lat, lon);
        let h = w.hour(p, t).unwrap();
        prop_assert!(-90.0 < h.temp_c && h.temp_c < 62.0, "{}", h.temp_c);
        prop_assert!((0.0..=100.0).contains(&h.rh_pct));
        prop_assert!((0.0..=1.0).contains(&h.cloud));
        prop_assert!(h.rain_mm >= 0.0 && h.snow_mm >= 0.0);
        prop_assert!((h.rain_mm + h.snow_mm - h.precip_mm).abs() < 1e-12);
        prop_assert!(h.dew_point_c <= h.temp_c + 0.05);
        prop_assert!(h.gust_ms >= h.wind_ms);
        prop_assert!((0.0..360.0).contains(&h.wind_dir_deg));
        prop_assert_eq!(h.t_h, t.floor() as i64);
        // Cache independence: a cleared engine gives the same row.
        w.clear_caches();
        prop_assert_eq!(w.hour(p, t).unwrap(), h);
    }

    #[test]
    fn day_is_the_sum_of_its_hours(lat in -70.0f64..=70.0, lon in -180.0f64..180.0, d in 0i64..5000) {
        let w = weather();
        let p = WeatherPoint::new(lat, lon);
        let day = w.day(p, d as f64).unwrap();
        let dh = i64::from(w.day_h());
        let hours = w.hours(p, d * dh, dh as usize).unwrap();
        let sum: f64 = hours.iter().map(|h| h.precip_mm).sum();
        prop_assert!((sum - day.precip_mm).abs() < 1e-8);
        let mx = hours.iter().map(|h| h.temp_c).fold(f64::MIN, f64::max);
        prop_assert_eq!(mx, day.temp_max_c);
    }
}
