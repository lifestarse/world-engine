//! Property tests (proptest): ranges and determinism of the sky, tide and weather oracles over random
//! places and times.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use proptest::prelude::*;
use std::sync::OnceLock;
use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::light::{lux_outdoor, sky_view};
use we_sky::sky::*;
use we_core::math;
use we_sky::system::{build_system, earth_spec, LockMode, MoonSpec, PlanetSpec, PlanetSystem, StarSpec, SystemSpec};
use we_sky::tides::{coarse_tide, coast_response, height_m, tide_at, tide_extrema, Bay, CoastPoint, CoastResponse};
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

// ---------------------------------------------------------------------------------------------------
// p3 6 tide-limit properties over generated systems (ported from test_clock_tides.py ReviewTideLimit and
// BayAndLimits.test_legacy_space_is_bounded). Seeded loops with the spec's case counts: the inputs are
// reproducible run to run.

const DAY: f64 = 86_400.0;
const FUNDY: Bay = Bay { length_km: 300.0, mouth_width_km: 90.0, head_width_km: 8.0, mouth_depth_m: 110.0, head_depth_m: 22.0 };

fn flat_moon(q: f64, dist_r: f64) -> MoonSpec {
    MoonSpec { mass_ratio: q, dist_r: Some(dist_r), eccentricity: Some(0.0), inclination_deg: Some(0.0), phase_deg: Some(0.0), ..MoonSpec::default() }
}

/// Python `earth(moons, rotation_h=5, age_gyr=0, ...)` with one flat moon.
fn flat_moon_system(q: f64, dist_r: f64, obliquity_deg: Option<f64>) -> PlanetSystem {
    let mut s = earth_spec();
    s.moons = vec![flat_moon(q, dist_r)];
    s.planet.rotation_h = Some(5.0);
    s.planet.age_gyr = Some(0.0);
    if obliquity_deg.is_some() {
        s.planet.obliquity_deg = obliquity_deg;
    }
    build_system(&s, Stream::root(WorldSeed(1))).unwrap()
}

/// Python `swing(system, coast, days, n)`: max - min of n samples over `days`.
fn swing(sys: &PlanetSystem, c: &CoastResponse, days: f64, n: usize) -> f64 {
    let z: Vec<f64> = (0..n).map(|i| height_m(sys, c, i as f64 * days * DAY / n as f64)).collect();
    z.iter().copied().fold(f64::NEG_INFINITY, f64::max) - z.iter().copied().fold(f64::INFINITY, f64::min)
}

#[test]
fn swing_bound_holds_over_random_systems() {
    // p3 6: 120 random systems x 40 times, |unlimited_swing| <= bound (1 + 1e-9) + 1e-9.
    let rng = Stream::root(WorldSeed(21));
    for k in 0..120u64 {
        let r = rng.sub(k);
        let count = r.range_i64("count", 1, 3) as u64;
        let mut s = earth_spec();
        s.moons = (0..count)
            .map(|j| {
                let m = r.sub(("moon", j));
                MoonSpec {
                    mass_ratio: math::powf(10.0, m.range_f64("q", -5.0, -1.0)),
                    dist_r: Some(m.range_f64("dist", 4.0, 90.0)),
                    eccentricity: Some(m.range_f64("e", 0.0, 0.4)),
                    ..MoonSpec::default()
                }
            })
            .collect();
        s.planet.rotation_h = Some(r.range_f64("rot", 5.0, 60.0));
        s.planet.age_gyr = Some(r.range_f64("age", 0.0, 5.0));
        s.planet.obliquity_deg = Some(r.range_f64("obl", 0.0, 180.0));
        s.planet.eccentricity = Some(r.range_f64("ecc", 0.0, 0.3));
        let sys = build_system(&s, Stream::root(WorldSeed(k))).unwrap_or_else(|e| panic!("system {k}: {e:?} {s:?}"));
        let c = coast_response(&sys, &CoastPoint { lat: r.range_f64("lat", -70.0, 70.0), lon: 10.0, ..CoastPoint::default() }).unwrap();
        for i in 0..40 {
            let st = tide_at(&sys, &c, i as f64 * 7777.0);
            assert!(
                st.unlimited_swing_m.abs() <= c.swing_bound_m * (1.0 + 1e-9) + 1e-9,
                "system {k} t {}: swing {} bound {}",
                i as f64 * 7777.0,
                st.unlimited_swing_m,
                c.swing_bound_m
            );
        }
    }
}

#[test]
fn random_moon_systems_with_a_fundy_bay_stay_bounded() {
    // p3 6: 400 random 1-3 moon systems with the Fundy bay: coarse spring range <= 2 cap and < 22 m
    // (the legacy formula gave > 100 m over the same moons).
    let rng = Stream::root(WorldSeed(77));
    let (mut legacy, mut worst): (f64, f64) = (0.0, 0.0);
    for i in 0..400u64 {
        let r = rng.sub(i);
        let count = r.range_i64("count", 1, 3) as u64;
        let moons: Vec<MoonSpec> = (0..count)
            .map(|j| {
                let m = r.sub(("moon", j));
                let q = math::powf(10.0, -3.0 + 0.7 * m.normal("q")).clamp(1e-5, 0.03);
                MoonSpec { mass_ratio: q, dist_r: Some(5.0 + 70.0 * m.unit("dist")), ..MoonSpec::default() }
            })
            .collect();
        legacy = legacy.max(2.0 * moons.iter().map(|m| m.mass_ratio / math::powi(m.dist_r.unwrap(), 3) * 6.371e6).sum::<f64>());
        // Python `spec(moons=..., rotation_h=...)`: Earth-sized planet at 1 AU, obliquity 23, lock off.
        let s = SystemSpec {
            star: StarSpec { mass_sun: Some(1.0), ..StarSpec::default() },
            companion: None,
            planet: PlanetSpec {
                mass_earth: Some(1.0),
                radius_earth: Some(1.0),
                a_au: Some(1.0),
                eccentricity: Some(0.0),
                ocean_depth_m: Some(4000.0),
                rotation_h: Some(6.0 + 60.0 * r.unit("rot")),
                obliquity_deg: Some(23.0),
                age_gyr: Some(4.5),
                lock: LockMode::Disabled,
                ..PlanetSpec::default()
            },
            moons,
        };
        let sys = build_system(&s, Stream::root(WorldSeed(i))).unwrap_or_else(|e| panic!("system {i}: {e:?} {s:?}"));
        let p = CoastPoint { lat: r.range_f64("lat", -60.0, 60.0), lon: r.range_f64("lon", -180.0, 180.0), bay: Some(FUNDY), ..CoastPoint::default() };
        let c = coast_response(&sys, &p).unwrap();
        let spring = coarse_tide(&c).spring_range_m;
        assert!(spring <= 2.0 * c.cap_m, "system {i}: spring {spring} cap {}", c.cap_m);
        worst = worst.max(spring);
    }
    assert!(legacy > 100.0, "legacy {legacy}");
    assert!(worst < 22.0, "worst spring range {worst}");
}

#[test]
fn range_grows_as_a_flat_moon_approaches() {
    // p3 6: a flat moon (q 0.1, rotation 5 h, age 0, obliquity 0) approaching 40 -> 4 R: the 2-day swing is
    // monotone (within 0.1 %) and ends above 49 m.
    let mut last: f64 = 0.0;
    for dist in [40.0, 30.0, 25.0, 20.0, 16.0, 14.0, 12.0, 10.0, 8.0, 6.0, 5.0, 4.0] {
        let sys = flat_moon_system(0.1, dist, Some(0.0));
        let c = coast_response(&sys, &CoastPoint::default()).unwrap();
        let v = swing(&sys, &c, 2.0, 1500);
        assert!(v >= last * 0.999, "dist {dist} R: swing {v} after {last}");
        last = v;
    }
    assert!(last > 49.0, "final swing {last}");
}

#[test]
fn saturated_tide_keeps_high_and_low_water() {
    // p3 6: the saturated tide (the same flat moon: q 0.1, rotation 5 h, age 0, obliquity 0, at 4 R) still
    // has > 15 extrema in 2 days and swing <= 2 cap.
    let sys = flat_moon_system(0.1, 4.0, Some(0.0));
    let c = coast_response(&sys, &CoastPoint::default()).unwrap();
    let xs = tide_extrema(&sys, &c, 0.0, 2.0 * DAY).unwrap();
    assert!(xs.len() > 15, "{} extrema", xs.len());
    let v = swing(&sys, &c, 2.0, 1500);
    assert!(v <= 2.0 * c.cap_m + 1e-9, "swing {v} cap {}", c.cap_m);
}

#[test]
fn depth_cap_uses_the_shallowest_depth() {
    // p3 6: ocean 100 m, shelf 5000 m -> cap 50 m, and the height never exceeds it.
    let sys = flat_moon_system(0.1, 4.0, None);
    let c = coast_response(&sys, &CoastPoint { ocean_depth_m: Some(100.0), shelf_depth_m: Some(5000.0), ..CoastPoint::default() }).unwrap();
    assert_eq!(c.cap_m, 50.0);
    let top = (0..800).map(|i| height_m(&sys, &c, i as f64 * 50.0).abs()).fold(0.0, f64::max);
    assert!(top <= 50.0, "{top}");
}
