//! p3 test cases (golden values from the Python run, behavioural tests of test_clock_tides.py).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::calendar::{calendar_at, Calendar, CalendarConfig};
use we_sky::consts::*;
use we_sky::sky::*;
use we_sky::system::*;
use we_sky::tides::*;

fn seed(n: u64) -> Stream {
    Stream::root(WorldSeed(n))
}

fn earth() -> PlanetSystem {
    build_system(&earth_spec(), seed(1)).unwrap()
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

const DAY: f64 = 86_400.0;

#[test]
fn earth_golden_values() {
    let s = earth();
    let year_d = s.orbit.period_s / DAY;
    assert!(close(year_d, 365.256, 0.01), "year {year_d}");
    assert!(close(s.spin.solar_day_s.unwrap(), 86_399.994_07, 1.0));
    assert!(close(s.spin.sidereal_s, 86_164.090_56, 0.01));
    assert!(close(s.planet.j2, 1.08093e-3, 1e-7), "j2 {}", s.planet.j2);
    assert!(close(s.planet.laplace_radius_m / s.planet.radius_m, 8.4077, 1e-3));
    let m = &s.moons[0];
    assert!(close(m.a_m, 384_426_140.0, 1.0), "a {}", m.a_m);
    assert_eq!(m.plane, MoonPlane::Orbit);
    assert_eq!(m.status, MoonStatus::Stable);
    let node_period_yr = std::f64::consts::TAU / m.node_rate.abs() / JULIAN_YEAR_S;
    assert!(close(node_period_yr, 18.6, 1.0), "node {node_period_yr}");
    assert!(close(m.node_rate, -1.11109e-8, 1e-12));
    assert!(close(s.spin.star_lock_time_gyr, 62.16, 0.05), "{}", s.spin.star_lock_time_gyr);
    assert!(close(s.orbit.varpi, 4.939_281_783, 1e-9));
    assert!(close(tidal_power_w(&s), 3.6093e12, 0.001e12), "{}", tidal_power_w(&s));
    let cal = Calendar::new(&s, CalendarConfig::default());
    assert_eq!(cal.months, 12);
    assert!(close(cal.synodic_s.unwrap() / DAY, 29.4905, 0.001));
    assert!(close(cal.days_per_year, 365.251_41, 1e-4));
    assert!(!cal.conventional_day);
}

#[test]
fn earth_calendar_golden() {
    let s = earth();
    let d = calendar_at(&s, 1e9, 0.0).unwrap();
    assert_eq!((d.year, d.month, d.day_of_month, d.day_of_year, d.days_in_year, d.day_index), (31, 8, 8, 252, 366, 11574));
    assert_eq!((d.hour, d.minute), (1, 47));
    assert!(close(d.second, 48.61, 0.05), "{}", d.second);
}

#[test]
fn earth_sun_and_moon_golden() {
    // Python's seeded moon angles for seed 1 (hash-dependent; pinned here so the formulas are compared).
    let mut spec = earth_spec();
    spec.moons[0].phase_deg = Some(1.618_578_14_f64.to_degrees());
    spec.moons[0].node_deg = Some(3.161_269_22_f64.to_degrees());
    spec.moons[0].argp_deg = Some(3.326_368_48_f64.to_degrees());
    let s = build_system(&spec, seed(1)).unwrap();
    let sun = sun_at(&s, 45.0, 10.0, 5e6).unwrap();
    assert!(close(sun.altitude_deg, -17.4689, 1e-3), "{}", sun.altitude_deg);
    assert!(close(sun.azimuth_deg, 324.7839, 1e-3), "{}", sun.azimuth_deg);
    assert!(close(sun.declination_deg, 19.8029, 1e-3));
    assert_eq!(sun.light, LightState::AstronomicalTwilight);
    assert!(close(sun.flux_w_m2, 1329.73, 0.01));
    let mp = moon_phase(&s, 0, 5e6).unwrap();
    assert!(close(mp.illumination, 0.53287, 1e-4), "{}", mp.illumination);
    assert!(close(mp.elongation_deg, 93.769, 1e-3));
    assert_eq!(mp.phase, MoonPhaseName::FirstQuarter);
    assert!(close(mp.distance_km, 400_186.4, 0.2));
}

#[test]
fn earth_tide_golden() {
    let s = earth();
    let c = coast_response(&s, &CoastPoint { lat: 30.0, lon: 40.0, ..Default::default() }).unwrap();
    assert!(close(c.cap_m, 25.0, 1e-9));
    assert!(close(c.mouth_amp_m, 0.87933, 1e-4), "{}", c.mouth_amp_m);
    assert!(close(c.swing_bound_m, 1.58268, 1e-4), "{}", c.swing_bound_m);
    assert!(close(c.swing_gain, 1.0, 1e-12));
    let ct = coarse_tide(&c);
    assert!(close(ct.spring_range_m, 2.3937, 1e-3), "{}", ct.spring_range_m);
    assert!(close(ct.neap_range_m, 1.0092, 1e-3));
    assert!(close(ct.mean_range_m, 1.7282, 1e-3));
    let cons = tide_constituents(&s, 0.0);
    let moon = cons.iter().find(|c| c.body == BodyRef::Moon(0)).unwrap();
    let sun = cons.iter().find(|c| c.body == BodyRef::Star).unwrap();
    assert!(close(moon.equilibrium_height_m, 0.35669, 1e-4));
    assert!(close(moon.semidiurnal_amp_m, 0.24320, 1e-4));
    assert!(close(moon.period_h.unwrap(), 12.4212, 1e-3));
    assert!(close(sun.equilibrium_height_m, 0.16385, 1e-4));
    assert!(close(sun.semidiurnal_amp_m, 0.11287, 1e-4));
    assert!(close(sun.period_h.unwrap(), 12.0, 1e-3));
    let r = (moon.semidiurnal_amp_m + sun.semidiurnal_amp_m) / (moon.semidiurnal_amp_m - sun.semidiurnal_amp_m);
    assert!(close(r, 2.7, 0.1));
}

#[test]
fn earth_sun_times_golden() {
    let s = earth();
    let st = sun_times(&s, 60.0, 0.0, 0).unwrap();
    assert!(close(st.daylight_h, 12.438, 0.01), "{}", st.daylight_h);
    assert_eq!(st.state, DayState::Normal);
}
