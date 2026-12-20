//! p3 behaviour: locks, resonances, moon assessment, calendar continuity, eclipses, events, determinism.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::calendar::{Calendar, CalendarConfig, CalendarKind};
use we_sky::events::{events_between, Subscriptions};
use we_sky::sky::*;
use we_sky::system::*;

fn seed(n: u64) -> Stream {
    Stream::root(WorldSeed(n))
}

fn planet(f: impl FnOnce(&mut PlanetSpec)) -> SystemSpec {
    let mut s = earth_spec();
    s.moons.clear();
    s.planet.lock = LockMode::Auto;
    f(&mut s.planet);
    s
}

#[test]
fn build_is_deterministic_and_round_trips() {
    let a = build_system(&earth_spec(), seed(5)).unwrap();
    let b = build_system(&earth_spec(), seed(5)).unwrap();
    assert_eq!(a, b);
    let json = system_to_json(&a);
    assert_eq!(system_from_json(&json).unwrap(), a);
    let c = build_system(&earth_spec(), seed(6)).unwrap();
    assert_ne!(a.moons[0].m0, c.moons[0].m0, "seeded moon angles depend on the seed");
}

#[test]
fn m_dwarf_planet_is_star_locked() {
    let mut s = planet(|p| {
        p.a_au = Some(0.03);
        p.eccentricity = Some(0.0);
        p.rotation_h = Some(20.0);
    });
    s.star = StarSpec { mass_sun: Some(0.2), luminosity_sun: Some(0.005), radius_sun: Some(0.25) };
    let sys = build_system(&s, seed(1)).unwrap();
    assert!(sys.spin.star_locked, "{:?}", sys.spin);
    assert!(sys.spin.solar_day_s.is_none());
    let cal = Calendar::new(&sys, CalendarConfig::default());
    let d = cal.date_at(1.0e7, 0.0).unwrap();
    assert!(d.conventional_day, "locked worlds keep a conventional 86400 s day");
}

#[test]
fn eccentric_close_planet_takes_a_resonance() {
    // p3 6: Mercury (0.0553 M_E, 0.383 R_E, 0.3871 AU, e 0.2056, rot 1407.6 h, lock auto) -> locked,
    // resonance 1.5, year 87.97 d, solar day 175.94 d.
    let sys = build_system(
        &planet(|p| {
            p.mass_earth = Some(0.0553);
            p.radius_earth = Some(0.383);
            p.a_au = Some(0.3871);
            p.eccentricity = Some(0.2056);
            p.rotation_h = Some(1407.6);
        }),
        seed(1),
    )
    .unwrap();
    assert!(sys.spin.star_locked, "{:?}", sys.spin);
    assert_eq!(sys.spin.resonance, Some(1.5));
    let ratio = sys.orbit.period_s / sys.spin.sidereal_s;
    assert!((ratio - 1.5).abs() < 1e-9, "spin follows the resonance: {ratio}");
    assert!((sys.orbit.period_s / 86_400.0 - 87.97).abs() < 0.01, "year {}", sys.orbit.period_s / 86_400.0);
    let solar_d = sys.spin.solar_day_s.unwrap() / 86_400.0;
    assert!((solar_d - 175.94).abs() < 0.01, "Mercury solar day {solar_d}");
}

#[test]
fn retrograde_venus_has_a_long_solar_day() {
    let sys = build_system(
        &planet(|p| {
            p.mass_earth = Some(0.815);
            p.radius_earth = Some(0.949);
            p.a_au = Some(0.723);
            p.eccentricity = Some(0.0068);
            p.obliquity_deg = Some(177.36);
            p.rotation_h = Some(5832.5);
            p.lock = LockMode::Disabled;
        }),
        seed(1),
    )
    .unwrap();
    assert_eq!(sys.spin.sgn, -1.0);
    let solar_d = sys.spin.solar_day_s.unwrap() / 86_400.0;
    // p3 6: solar day = 1/(1/P_rot + 1/P_orb) +/- 0.01 d.
    let p_rot = sys.spin.sidereal_s / 86_400.0;
    let p_orb = sys.orbit.period_s / 86_400.0;
    let closed = 1.0 / (1.0 / p_rot + 1.0 / p_orb);
    assert!((solar_d - closed).abs() < 0.01, "Venus solar day {solar_d} vs closed form {closed}");
}

#[test]
fn impossible_moons_are_dropped_with_reasons() {
    let mut s = earth_spec();
    s.moons.push(MoonSpec { mass_ratio: 0.002, dist_r: Some(1.2), ..MoonSpec::default() });
    s.moons.push(MoonSpec { mass_ratio: 0.002, dist_r: Some(5000.0), ..MoonSpec::default() });
    let sys = build_system(&s, seed(2)).unwrap();
    assert_eq!(sys.moons.len(), 1, "only the Moon survives: {:?}", sys.dropped_moons);
    let reasons: Vec<DropReason> = sys.dropped_moons.iter().map(|d| d.reason).collect();
    assert!(reasons.contains(&DropReason::InsideRoche));
    assert!(reasons.contains(&DropReason::OutsideHill));
}

#[test]
fn calendar_is_continuous_for_every_kind() {
    let sys = build_system(&earth_spec(), seed(1)).unwrap();
    for kind in [CalendarKind::SolarUniform, CalendarKind::Lunisolar, CalendarKind::Lunar] {
        let cal = Calendar::new(&sys, CalendarConfig { kind, ..CalendarConfig::default() });
        let mut prev = cal.date_at(-3.0e7, 0.0).unwrap();
        for k in 1..2000 {
            let d = cal.date_at(-3.0e7 + k as f64 * 86_400.0, 0.0).unwrap();
            assert_eq!(d.day_index, prev.day_index + 1);
            assert!(d.day_of_month < d.days_in_month);
            assert!(d.day_of_year < d.days_in_year);
            assert!(d.month < d.months_in_year);
            if d.year == prev.year {
                assert_eq!(d.day_of_year, prev.day_of_year + 1, "{kind:?}");
            } else {
                assert_eq!(d.year, prev.year + 1);
                assert_eq!(d.day_of_year, 0);
                assert_eq!(prev.day_of_year + 1, prev.days_in_year);
            }
            assert_eq!(d.weekday, (prev.weekday + 1) % 7);
            prev = d;
        }
    }
}

#[test]
fn earth_has_eclipses() {
    let sys = build_system(&earth_spec(), seed(1)).unwrap();
    let year = sys.orbit.period_s;
    let ev = eclipses_between(&sys, 0.0, 3.0 * year).unwrap();
    assert!(ev.len() >= 6, "{} eclipses in 3 years", ev.len());
    assert!(ev.windows(2).all(|p| p[0].t_s <= p[1].t_s));
    assert!(ev.iter().any(|e| matches!(e.kind, EclipseKind::SolarPartial | EclipseKind::SolarAnnular | EclipseKind::SolarTotal)));
    assert!(ev.iter().any(|e| matches!(e.kind, EclipseKind::LunarPenumbral | EclipseKind::LunarPartial | EclipseKind::LunarTotal)));
}

#[test]
fn events_are_sorted_half_open_and_deterministic() {
    let sys = build_system(&earth_spec(), seed(1)).unwrap();
    let cal = Calendar::new(&sys, CalendarConfig::default());
    let coast = we_sky::tides::coast_response(&sys, &we_sky::tides::CoastPoint { lat: 30.0, lon: 40.0, ..Default::default() }).unwrap();
    let subs = Subscriptions { sites: vec![(1, 45.0, 10.0)], coasts: vec![(7, coast)], moons: true, seasons: true };
    let (t0, t1) = (0.0, 40.0 * 86_400.0);
    let ev = events_between(&sys, &cal, &subs, t0, t1).unwrap();
    assert!(ev.len() > 80, "{}", ev.len());
    assert!(ev.iter().all(|e| e.t_s >= t0 && e.t_s < t1));
    assert!(ev.windows(2).all(|p| p[0].t_s <= p[1].t_s));
    let a = events_between(&sys, &cal, &subs, t0, 20.0 * 86_400.0).unwrap();
    let b = events_between(&sys, &cal, &subs, 20.0 * 86_400.0, t1).unwrap();
    assert_eq!(a.len() + b.len(), ev.len(), "splitting the window loses or duplicates nothing");
    // The parts concatenate to the whole: the same events in the same order, at the same times up to
    // root-refinement noise (sub-millisecond).
    let joined: Vec<_> = a.into_iter().chain(b).collect();
    for (x, y) in joined.iter().zip(&ev) {
        assert_eq!(std::mem::discriminant(&x.event), std::mem::discriminant(&y.event), "{x:?} vs {y:?}");
        assert!((x.t_s - y.t_s).abs() < 1e-3, "{x:?} vs {y:?}");
    }
    assert_eq!(ev, events_between(&sys, &cal, &subs, t0, t1).unwrap());
}

#[test]
fn sun_events_bracket_daylight() {
    let sys = build_system(&earth_spec(), seed(1)).unwrap();
    for lat in [-60.0, 0.0, 30.0, 60.0] {
        let st = sun_times(&sys, lat, 0.0, 100).unwrap();
        assert_eq!(st.state, DayState::Normal, "mid-latitudes have a normal day at {lat}");
        let (rise, set) = (st.sunrise_s.unwrap(), st.sunset_s.unwrap());
        assert!(st.start_s <= rise && rise < set && set < st.end_s, "rise before set inside the day at {lat}");
        assert!((st.daylight_s - (set - rise)).abs() < 1.0, "daylight is the up interval at {lat}: {} vs {}", st.daylight_s, set - rise);
        assert!((st.daylight_h - st.daylight_s / 3600.0).abs() < 1e-9);
        let mid = sun_at(&sys, lat, 0.0, 0.5 * (rise + set)).unwrap();
        assert!(mid.altitude_deg > 0.0, "the sun is up between rise and set");
        let before = sun_at(&sys, lat, 0.0, rise - 600.0).unwrap();
        assert!(before.altitude_deg < mid.altitude_deg);
        let a = sun_at(&sys, lat, 0.0, 100.0 * 86_400.0 + 43_200.0).unwrap();
        let b = sun_at(&sys, lat, 0.0, 100.0 * 86_400.0).unwrap();
        assert!(a.altitude_deg > b.altitude_deg, "noon higher than midnight at {lat}");
    }
}
