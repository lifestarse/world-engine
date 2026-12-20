//! p3 6 behavioural checks and regressions from review: tide extrema near window edges, the packed
//! fast-rotator day start, the calendar range guard and the reference numbers of p3 6.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::calendar::{calendar_at, Calendar, CalendarConfig, CalendarKind};
use we_sky::events::{events_between, SkyEventKind, Subscriptions};
use we_sky::sky::*;
use we_sky::system::*;
use we_sky::tides::*;

const DAY: f64 = 86_400.0;

fn seed(n: u64) -> Stream {
    Stream::root(WorldSeed(n))
}

fn earth() -> PlanetSystem {
    build_system(&earth_spec(), seed(1)).unwrap()
}

fn with_planet(f: impl FnOnce(&mut PlanetSpec)) -> SystemSpec {
    let mut s = earth_spec();
    s.moons.clear();
    f(&mut s.planet);
    s
}

/// Day index (at lon 0) whose start is nearest the June solstice (solar longitude 90).
fn june_solstice_day(sys: &PlanetSystem) -> i64 {
    (0..400)
        .min_by(|&a, &b| {
            let la = (season_at(sys, 0.0, a as f64 * DAY).unwrap().solar_longitude_deg - 90.0).abs();
            let lb = (season_at(sys, 0.0, b as f64 * DAY).unwrap().solar_longitude_deg - 90.0).abs();
            la.total_cmp(&lb)
        })
        .unwrap()
}

#[test]
fn tide_extrema_near_window_edges_are_kept() {
    // Review: extrema within one grid step of t0 or t1 were dropped from both parts of a split window.
    let sys = earth();
    let c = coast_response(&sys, &CoastPoint { lat: 30.0, lon: 40.0, ..Default::default() }).unwrap();
    let (t0, t1) = (0.0, 10.0 * DAY);
    let all = tide_extrema(&sys, &c, t0, t1).unwrap();
    assert!(all.len() >= 36, "{} extrema in 10 days", all.len());
    let step = 12.4206 * 3600.0 / 16.0;
    for x in all.iter().skip(2).take(10) {
        for frac in [0.05, 0.2, 0.4] {
            let cut = x.t_s - frac * step;
            let a = tide_extrema(&sys, &c, t0, cut).unwrap();
            let b = tide_extrema(&sys, &c, cut, t1).unwrap();
            let joined: Vec<TideExtremum> = a.into_iter().chain(b).collect();
            assert_eq!(joined, all, "cut {frac} step before the extremum at {}", x.t_s);
        }
    }
    // The same through the event scheduler with a subscribed coast.
    let cal = Calendar::new(&sys, CalendarConfig::default());
    let subs = Subscriptions { sites: vec![], coasts: vec![(3, c)], moons: false, seasons: false };
    let ev = events_between(&sys, &cal, &subs, t0, t1).unwrap();
    assert_eq!(ev.len(), all.len());
    let cut = all[5].t_s - 0.05 * step;
    let mut joined = events_between(&sys, &cal, &subs, t0, cut).unwrap();
    joined.extend(events_between(&sys, &cal, &subs, cut, t1).unwrap());
    assert_eq!(joined, ev);
    assert!(ev.iter().all(|e| matches!(e.event, SkyEventKind::HighWater { .. } | SkyEventKind::LowWater { .. })));
}

#[test]
fn split_events_with_eclipses_and_spring_neap_concatenate() {
    let sys = earth();
    let cal = Calendar::new(&sys, CalendarConfig::default());
    let c = coast_response(&sys, &CoastPoint { lat: 10.0, lon: 20.0, ..Default::default() }).unwrap();
    let subs = Subscriptions { sites: vec![(1, -33.0, 151.0)], coasts: vec![(2, c)], moons: true, seasons: true };
    let (t0, t1) = (0.0, 200.0 * DAY);
    let ev = events_between(&sys, &cal, &subs, t0, t1).unwrap();
    assert!(ev.iter().any(|e| matches!(e.event, SkyEventKind::Eclipse { .. })));
    assert!(ev.iter().any(|e| matches!(e.event, SkyEventKind::Spring { .. })));
    // Cut right before an eclipse, a spring tide and a high water.
    let cuts: Vec<f64> = ev
        .iter()
        .filter(|e| matches!(e.event, SkyEventKind::Eclipse { .. } | SkyEventKind::Spring { .. } | SkyEventKind::HighWater { .. }))
        .take(6)
        .map(|e| e.t_s - 30.0)
        .collect();
    let mut bounds = vec![t0];
    bounds.extend(cuts);
    bounds.push(t1);
    bounds.sort_by(f64::total_cmp);
    bounds.dedup();
    let mut joined = Vec::new();
    for w in bounds.windows(2) {
        joined.extend(events_between(&sys, &cal, &subs, w[0], w[1]).unwrap());
    }
    assert_eq!(joined.len(), ev.len());
    for (x, y) in joined.iter().zip(&ev) {
        assert_eq!(std::mem::discriminant(&x.event), std::mem::discriminant(&y.event), "{x:?} vs {y:?}");
        assert!((x.t_s - y.t_s).abs() < 1e-3, "{x:?} vs {y:?}");
    }
}

#[test]
fn packed_days_start_at_local_solar_midnight() {
    // Review: with 2 solar cycles per calendar day the longitude shift used the calendar day.
    let sys = build_system(&with_planet(|p| p.rotation_h = Some(3.0)), seed(1)).unwrap();
    let cal = Calendar::new(&sys, CalendarConfig::default());
    assert!(cal.solar_cycles >= 2, "rotation 3 h packs solar days: {}", cal.solar_cycles);
    for lon in [0.0, 45.0, 90.0, 135.0, 179.0, -120.0] {
        let t = day_start_s(&sys, lon, 100);
        let ha = sun_at(&sys, 0.0, lon, t).unwrap().hour_angle_deg;
        let off = (ha.rem_euclid(360.0) - 180.0).abs();
        assert!(off < 0.5, "day 100 at lon {lon} starts at hour angle {ha}");
        assert_eq!(cal.date_at(t + 1.0, lon).unwrap().day_index, 100, "lon {lon}");
        assert_eq!(cal.date_at(t - 1.0, lon).unwrap().day_index, 99, "lon {lon}");
    }
}

#[test]
fn far_times_are_refused_quickly() {
    // Review: calendar_at(1e24) never returned.
    let sys = earth();
    // The bound is |day| <= 2^50 (we_sky::calendar::MAX_CALENDAR_DAYS): 1e19 s is inside, 1e20 s beyond.
    assert!(calendar_at(&sys, 1e19, 0.0).is_ok());
    assert!(calendar_at(&sys, 1e20, 0.0).is_err());
    for t in [1e24, -1e24, 1e300] {
        assert!(calendar_at(&sys, t, 0.0).is_err(), "t {t}");
    }
    for kind in [CalendarKind::SolarUniform, CalendarKind::Lunisolar, CalendarKind::Lunar] {
        let cal = Calendar::new(&sys, CalendarConfig { kind, ..CalendarConfig::default() });
        assert!(cal.date_at(1e24, 0.0).is_err());
        assert!(cal.date_at(1e19, 0.0).is_ok(), "{kind:?}");
        // Fix-ups stay bounded even when called directly with saturated indices.
        let _ = cal.year_of_day(i64::MAX);
        let _ = cal.year_of_day(i64::MIN);
    }
}

#[test]
fn solstice_day_lengths_and_polar_states() {
    // p3 6: lat 60 18.87 +/- 0.15 h, equator 12.12 +/- 0.05 h; 75 PolarDay, -75 PolarNight.
    let sys = earth();
    let d = june_solstice_day(&sys);
    let h60 = sun_times(&sys, 60.0, 0.0, d).unwrap();
    assert!((h60.daylight_h - 18.87).abs() < 0.15, "60N {}", h60.daylight_h);
    let h0 = sun_times(&sys, 0.0, 0.0, d).unwrap();
    assert!((h0.daylight_h - 12.12).abs() < 0.05, "equator {}", h0.daylight_h);
    assert_eq!(sun_times(&sys, 75.0, 0.0, d).unwrap().state, DayState::PolarDay);
    assert_eq!(sun_times(&sys, -75.0, 0.0, d).unwrap().state, DayState::PolarNight);
    // Seasons at solstice + 5 d.
    let t = (d as f64 + 5.0) * DAY;
    assert_eq!(season_at(&sys, 45.0, t).unwrap().season, Season::Summer);
    assert_eq!(season_at(&sys, -45.0, t).unwrap().season, Season::Winter);
}

#[test]
fn insolation_reference_values() {
    // p3 6: annual mean at the equator 417 +/- 6; north pole at solstice 523 +/- 15; south pole 0.
    let sys = earth();
    let year = sys.orbit.period_s;
    let n = 365;
    let mean: f64 = (0..n).map(|i| daily_insolation(&sys, 0.0, (i as f64 + 0.5) * year / n as f64, None).unwrap()).sum::<f64>() / n as f64;
    assert!((mean - 417.0).abs() < 6.0, "equator annual mean {mean}");
    let t = june_solstice_day(&sys) as f64 * DAY;
    let np = daily_insolation(&sys, 90.0, t, None).unwrap();
    assert!((np - 523.0).abs() < 15.0, "north pole {np}");
    assert_eq!(daily_insolation(&sys, -90.0, t, None).unwrap(), 0.0);
}

#[test]
fn spring_neap_and_high_water_spacing() {
    let sys = earth();
    // p3 6: mean spring spacing over 20000 d = 14.765 +/- 0.03 d.
    let ev = spring_neap(&sys, 0, 0.0, 20_000.0 * DAY).unwrap();
    let springs: Vec<f64> = ev.iter().filter(|e| e.kind == SyzygyKind::Spring).map(|e| e.t_s).collect();
    let mean = (springs[springs.len() - 1] - springs[0]) / (springs.len() - 1) as f64 / DAY;
    assert!((mean - 14.765).abs() < 0.03, "spring spacing {mean}");
    // Events over 7300 d spaced 5-10 d, count 7300/7.3826 +/- 2.
    let ev = spring_neap(&sys, 0, 0.0, 7300.0 * DAY).unwrap();
    let expect = 7300.0 / 7.3826;
    assert!((ev.len() as f64 - expect).abs() <= 2.0, "{} spring/neap events", ev.len());
    assert!(ev.windows(2).all(|p| (5.0..=10.0).contains(&((p[1].t_s - p[0].t_s) / DAY))));
    assert!(ev.windows(2).all(|p| p[0].kind != p[1].kind), "spring and neap alternate");
    // High waters at (10, 20) over 60 d: mean spacing 12.42 +/- 0.05 h.
    let c = coast_response(&sys, &CoastPoint { lat: 10.0, lon: 20.0, ..Default::default() }).unwrap();
    let hw: Vec<f64> = tide_extrema(&sys, &c, 0.0, 60.0 * DAY).unwrap().iter().filter(|x| x.kind == WaterKind::High).map(|x| x.t_s).collect();
    let sp = (hw[hw.len() - 1] - hw[0]) / (hw.len() - 1) as f64 / 3600.0;
    assert!((sp - 12.42).abs() < 0.05, "high-water spacing {sp}");
    // Open coast (30, 40) 60 d range in (0.5, 5) m.
    let c = coast_response(&sys, &CoastPoint { lat: 30.0, lon: 40.0, ..Default::default() }).unwrap();
    let xs = tide_extrema(&sys, &c, 0.0, 60.0 * DAY).unwrap();
    let hi = xs.iter().map(|x| x.height_m).fold(f64::NEG_INFINITY, f64::max);
    let lo = xs.iter().map(|x| x.height_m).fold(f64::INFINITY, f64::min);
    assert!(hi - lo > 0.5 && hi - lo < 5.0, "range {}", hi - lo);
}

#[test]
fn radii_and_moon_recession() {
    let sys = earth();
    let p = &sys.planet;
    let moon = &sys.moons[0];
    // p3 6: Roche (rho 3344) 18.4 +/- 0.3 Mm; Hill 1.47 +/- 0.05 Gm; geosync 42.16 +/- 0.05 Mm; dual sync in (500, 620) Mm.
    let roche = roche_limit_m(p.radius_m, p.rho, 3344.0, false) / 1e6;
    assert!((roche - 18.4).abs() < 0.3, "Roche {roche} Mm");
    let hill = hill_radius_m(sys.orbit.a_m, sys.orbit.e, p.mass_kg, sys.star.mass_kg) / 1e9;
    assert!((hill - 1.47).abs() < 0.05, "Hill {hill} Gm");
    let geo = sync_radius_m(p.mass_kg, 0.0, sys.spin.omega) / 1e6;
    assert!((geo - 42.16).abs() < 0.05, "geosync {geo} Mm");
    let dual = dual_sync_radius_m(p.mass_kg, moon.mass_ratio, p.inertia, sys.spin.omega, moon.a_m).map(|r| r / 1e6);
    assert!(dual.is_some_and(|d| d > 500.0 && d < 620.0), "dual sync {dual:?}");
    // Moon recession at k2/Q 0.024: 3.8 +/- 0.5 cm/yr.
    let rate = migration_rate_m_s(moon.a_m, p.mass_kg, moon.mass_ratio, p.radius_m, 0.024) * 365.25 * DAY * 100.0;
    assert!((rate - 3.8).abs() < 0.5, "recession {rate} cm/yr");
}

#[test]
fn m_dwarf_insolation_and_lock_flags() {
    // p3 6: L = 0.01, lock forced: insolation at (0,0) = 1361.2 +/- 0.5, at lon 180 = 0, no lon -> Err.
    let mut s = with_planet(|p| {
        p.a_au = Some(0.1);
        p.eccentricity = Some(0.0);
        p.obliquity_deg = Some(20.0);
        p.age_gyr = Some(5.0);
        p.lock = LockMode::Forced;
    });
    s.star = StarSpec { mass_sun: Some(0.3), luminosity_sun: Some(0.01), radius_sun: None };
    let sys = build_system(&s, seed(1)).unwrap();
    assert!(sys.spin.star_locked && sys.spin.solar_day_s.is_none());
    assert!(sys.planet.obliquity_rad.abs() < 1e-12, "lock damps the obliquity");
    let sub = daily_insolation(&sys, 0.0, 1e6, Some(0.0)).unwrap();
    assert!((sub - 1361.2).abs() < 0.5, "substellar {sub}");
    assert_eq!(daily_insolation(&sys, 0.0, 1e6, Some(180.0)).unwrap(), 0.0);
    assert!(daily_insolation(&sys, 0.0, 1e6, None).is_err());
    assert_eq!(sun_times(&sys, 0.0, 0.0, 3).unwrap().state, DayState::PermanentDay);
    assert_eq!(sun_times(&sys, 0.0, 180.0, 3).unwrap().state, DayState::PermanentNight);
    // Close M-dwarf without lock (a 0.04 AU, rot 20 h): LockExpectedButDisabled; shelf 40 m |h| <= 20 m;
    // open ocean <= 400 m.
    let mut s = with_planet(|p| {
        p.a_au = Some(0.04);
        p.eccentricity = Some(0.0);
        p.rotation_h = Some(20.0);
        p.lock = LockMode::Disabled;
    });
    s.star = StarSpec { mass_sun: Some(0.3), luminosity_sun: Some(0.012), radius_sun: None };
    let sys = build_system(&s, seed(1)).unwrap();
    assert!(sys.flags.contains(&SystemFlag::LockExpectedButDisabled), "{:?}", sys.flags);
    let shelf = coast_response(&sys, &CoastPoint { lat: 20.0, lon: 0.0, shelf_depth_m: Some(40.0), ..Default::default() }).unwrap();
    let open = coast_response(&sys, &CoastPoint { lat: 20.0, lon: 0.0, open_ocean: true, ..Default::default() }).unwrap();
    for i in 0..400 {
        let t = i as f64 * 1234.5;
        assert!(height_m(&sys, &shelf, t).abs() <= 20.0);
        assert!(height_m(&sys, &open, t).abs() <= 400.0);
    }
}

#[test]
fn rotation_limits() {
    // p3 6: rotation 0.5 h at Earth mass -> breakup Err; 1.9 h -> NearBreakupRotation flag.
    assert!(build_system(&with_planet(|p| p.rotation_h = Some(0.5)), seed(1)).is_err());
    let sys = build_system(&with_planet(|p| p.rotation_h = Some(1.9)), seed(1)).unwrap();
    assert!(sys.flags.contains(&SystemFlag::NearBreakupRotation), "{:?}", sys.flags);
    assert!(!earth().flags.contains(&SystemFlag::NearBreakupRotation));
}

#[test]
fn four_hundred_years_of_calendar() {
    let cal = Calendar::new(&earth(), CalendarConfig::default());
    let (mut short, mut long) = (0, 0);
    for y in 0..400 {
        match cal.year_start(y + 1) - cal.year_start(y) {
            365 => short += 1,
            366 => long += 1,
            n => panic!("year {y} has {n} days"),
        }
    }
    assert_eq!((short, long), (300, 100));
}

#[test]
fn new_and_full_moon_illumination() {
    let sys = earth();
    let ev = spring_neap(&sys, 0, 0.0, 60.0 * DAY).unwrap();
    for e in ev.iter().filter(|e| e.kind == SyzygyKind::Spring) {
        let ph = moon_phase(&sys, 0, e.t_s).unwrap();
        match e.moon_phase {
            MoonPhaseName::New => assert!(ph.illumination < 0.01, "new {}", ph.illumination),
            MoonPhaseName::Full => assert!(ph.illumination > 0.99, "full {}", ph.illumination),
            other => panic!("spring tide at {other:?}"),
        }
    }
}

#[test]
fn near_synchronous_eccentric_rotator_has_twenty_sun_events_in_ten_years() {
    // p3 6: a 0.1 AU, e 0.3, perihelion 0, rot = 1.0005 year: exactly 20 sun events in 10 years at lon 90.
    let base = with_planet(|p| {
        p.a_au = Some(0.1);
        p.eccentricity = Some(0.3);
        p.perihelion_deg = Some(0.0);
        p.lock = LockMode::Disabled;
    });
    let year_h = build_system(&base, seed(1)).unwrap().orbit.period_s / 3600.0;
    let mut s = base;
    s.planet.rotation_h = Some(1.0005 * year_h);
    let sys = build_system(&s, seed(1)).unwrap();
    let ev = sun_events(&sys, 0.0, 90.0, 0.0, 10.0 * sys.orbit.period_s, None).unwrap();
    assert_eq!(ev.len(), 20, "{ev:?}");
}

#[test]
fn coarse_and_detailed_tides_agree_across_obliquities() {
    // p3 6: coarse/detailed (30-day swing) ratio in (0.5, 2) for every obliquity; retrograde spin (177.4)
    // keeps M2 amp > 0.2.
    for obl in [0.0, 23.44, 60.0, 90.0, 120.0, 170.0, 177.4, 180.0] {
        let mut s = earth_spec();
        s.planet.obliquity_deg = Some(obl);
        let sys = build_system(&s, seed(1)).unwrap();
        let c = coast_response(&sys, &CoastPoint { lat: 30.0, lon: 40.0, ..Default::default() }).unwrap();
        let xs = tide_extrema(&sys, &c, 0.0, 30.0 * DAY).unwrap();
        let hi = xs.iter().map(|x| x.height_m).fold(f64::NEG_INFINITY, f64::max);
        let lo = xs.iter().map(|x| x.height_m).fold(f64::INFINITY, f64::min);
        let ratio = coarse_tide(&c).spring_range_m / (hi - lo);
        assert!(ratio > 0.5 && ratio < 2.0, "obliquity {obl}: coarse/detailed {ratio}");
        if obl == 177.4 {
            let m2 = tide_constituents(&sys, 0.0).iter().map(|k| k.semidiurnal_amp_m).fold(0.0, f64::max);
            assert!(m2 > 0.2, "retrograde M2 {m2}");
        }
    }
}

#[test]
fn heavy_close_moons_migrate_or_lock() {
    // p3 6: (0.03, 5R), (0.0136, 5R), (0.1, 3.5R), (0.03, 12R) at 24 h: each case either migrated beyond
    // 20 R or mutually locked; moons and dropped moons are never both empty.
    for (q, r) in [(0.03, 5.0), (0.0136, 5.0), (0.1, 3.5), (0.03, 12.0)] {
        let mut s = earth_spec();
        s.planet.rotation_h = Some(24.0);
        s.moons = vec![MoonSpec { mass_ratio: q, dist_r: Some(r), ..MoonSpec::default() }];
        let sys = build_system(&s, seed(1)).unwrap();
        assert!(!(sys.moons.is_empty() && sys.dropped_moons.is_empty()), "({q}, {r})");
        for m in &sys.moons {
            assert!(m.dist_r > 20.0 || sys.spin.moon_locked_index == Some(m.index), "({q}, {r}): {} R, {:?}", m.dist_r, m.status);
        }
    }
}

#[test]
fn retrograde_moon_phase_names_follow_illumination() {
    // p3 6: a retrograde moon (175 deg): "waxing" names iff the illumination is increasing.
    let mut s = earth_spec();
    s.moons[0].inclination_deg = Some(175.0);
    let sys = build_system(&s, seed(1)).unwrap();
    for i in 0..300 {
        let t = i as f64 * 0.37 * DAY;
        let ph = moon_phase(&sys, 0, t).unwrap();
        let next = moon_phase(&sys, 0, t + 3600.0).unwrap();
        let growing = next.illumination > ph.illumination;
        match ph.phase {
            MoonPhaseName::WaxingCrescent | MoonPhaseName::WaxingGibbous => assert!(growing, "{ph:?} at {t}"),
            MoonPhaseName::WaningCrescent | MoonPhaseName::WaningGibbous => assert!(!growing, "{ph:?} at {t}"),
            _ => {}
        }
    }
}
