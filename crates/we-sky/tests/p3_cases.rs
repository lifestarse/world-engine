//! p3 behavioural cases ported from test_clock_tides.py (spec p3 section 6): mutual locks, decaying
//! moons, mutual instability, retrograde Hill limit, dual synchronicity, and the [NEW] surge, wind
//! set-up and tidal current helpers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::sky::*;
use we_sky::system::*;
use we_sky::tides::*;

const DAY: f64 = 86_400.0;

fn seed(n: u64) -> Stream {
    Stream::root(WorldSeed(n))
}

/// Python `spec(**planet)`: Earth-sized planet at 1 AU, 24 h, obliquity 23, lock off.
fn spec(moons: Vec<MoonSpec>, f: impl FnOnce(&mut PlanetSpec)) -> SystemSpec {
    let mut p = PlanetSpec {
        mass_earth: Some(1.0),
        radius_earth: Some(1.0),
        a_au: Some(1.0),
        eccentricity: Some(0.0),
        ocean_depth_m: Some(4000.0),
        rotation_h: Some(24.0),
        obliquity_deg: Some(23.0),
        age_gyr: Some(4.5),
        lock: LockMode::Disabled,
        ..PlanetSpec::default()
    };
    f(&mut p);
    SystemSpec { star: StarSpec { mass_sun: Some(1.0), ..StarSpec::default() }, companion: None, planet: p, moons }
}

/// Python `earth(moons, **planet)`.
fn earth(moons: Vec<MoonSpec>, f: impl FnOnce(&mut PlanetSpec)) -> SystemSpec {
    let mut s = earth_spec();
    s.moons = moons;
    f(&mut s.planet);
    s
}

fn flat_moon(q: f64, dist_r: f64) -> MoonSpec {
    MoonSpec {
        mass_ratio: q,
        dist_r: Some(dist_r),
        eccentricity: Some(0.0),
        inclination_deg: Some(0.0),
        phase_deg: Some(0.0),
        ..MoonSpec::default()
    }
}

fn moon_part(st: &TideState, idx: usize) -> f64 {
    st.by_body.iter().find(|(b, _)| *b == BodyRef::Moon(idx)).map(|x| x.1).unwrap_or(0.0)
}

fn coast(lat: f64, lon: f64) -> CoastPoint {
    CoastPoint { lat, lon, ..CoastPoint::default() }
}

fn pluto_charon() -> SystemSpec {
    SystemSpec {
        star: StarSpec { mass_sun: Some(1.0), ..StarSpec::default() },
        companion: None,
        planet: PlanetSpec {
            mass_earth: Some(0.00218),
            radius_earth: Some(0.1868),
            a_au: Some(39.48),
            eccentricity: Some(0.2488),
            obliquity_deg: Some(57.0),
            rotation_h: Some(153.3),
            age_gyr: Some(4.5),
            lock: LockMode::Disabled,
            k2_over_q: Some(0.003),
            ocean_depth_m: Some(4000.0),
            ..PlanetSpec::default()
        },
        moons: vec![MoonSpec {
            mass_ratio: 0.1218,
            distance_km: Some(19596.0),
            eccentricity: Some(0.0),
            inclination_deg: Some(0.0),
            density_kg_m3: Some(1700.0),
            ..MoonSpec::default()
        }],
    }
}

fn phobos() -> SystemSpec {
    SystemSpec {
        star: StarSpec { mass_sun: Some(1.0), ..StarSpec::default() },
        companion: None,
        planet: PlanetSpec {
            mass_earth: Some(0.1074),
            radius_earth: Some(0.532),
            a_au: Some(1.524),
            eccentricity: Some(0.0934),
            obliquity_deg: Some(25.19),
            rotation_h: Some(24.623),
            age_gyr: Some(4.5),
            lock: LockMode::Disabled,
            k2_over_q: Some(0.0009),
            k2_over_q_long: Some(0.0009),
            ocean_depth_m: Some(4000.0),
            ..PlanetSpec::default()
        },
        moons: vec![MoonSpec {
            mass_ratio: 1.66e-8,
            distance_km: Some(9376.0),
            eccentricity: Some(0.015),
            inclination_deg: Some(1.1),
            density_kg_m3: Some(1876.0),
            ..MoonSpec::default()
        }],
    }
}

#[test]
fn pluto_charon_mutual_lock_and_circularization() {
    let sys = build_system(&pluto_charon(), seed(1)).unwrap();
    assert_eq!(sys.moons.len(), 1, "{:?}", sys.dropped_moons);
    assert_eq!(sys.spin.moon_locked_index, Some(0));
    let m = &sys.moons[0];
    let period_d = m.period_s / DAY;
    assert!((period_d - 6.387).abs() < 0.15, "Charon period {period_d}");
    assert_eq!(m.status, MoonStatus::Synchronous);
    assert_eq!(m.eccentricity, 0.0);
    assert_eq!(m.inclination_rad, 0.0);
    assert_eq!(m.plane, MoonPlane::Equator);
    assert!(sys.flags.contains(&SystemFlag::MutualLockOrbitCircularized));
    // The planet spins with the moon's orbit.
    assert!((sys.spin.sidereal_s - m.period_s).abs() / m.period_s < 1e-6, "{} vs {}", sys.spin.sidereal_s, m.period_s);
    let c = coast_response(&sys, &coast(0.0, 0.0)).unwrap();
    let amp: Vec<f64> = (0..200).map(|i| moon_part(&tide_at(&sys, &c, i as f64 * 3600.0), 0)).collect();
    let swing = amp.iter().cloned().fold(f64::MIN, f64::max) - amp.iter().cloned().fold(f64::MAX, f64::min);
    assert!(swing < 1.0, "Charon tide swing {swing}");
}

#[test]
fn mutual_lock_has_no_moon_tide() {
    let mut m = flat_moon(0.03, 12.0);
    m.eccentricity = Some(0.05);
    m.inclination_deg = None;
    m.phase_deg = None;
    let sys = build_system(&spec(vec![m], |_| {}), seed(1)).unwrap();
    assert_eq!(sys.spin.moon_locked_index, Some(0));
    assert_eq!(sys.moons[0].eccentricity, 0.0);
    let c = coast_response(&sys, &coast(10.0, 20.0)).unwrap();
    let v: Vec<f64> = (0..300).map(|i| moon_part(&tide_at(&sys, &c, i as f64 * 5000.0), 0)).collect();
    let swing = v.iter().cloned().fold(f64::MIN, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min);
    assert!(swing < 0.01, "locked moon tide swing {swing}");
}

#[test]
fn phobos_like_moon_decays_and_falls() {
    let sys = build_system(&phobos(), seed(1)).unwrap();
    assert_eq!(sys.moons.len(), 1);
    let m = sys.moons[0].clone();
    assert_eq!(m.status, MoonStatus::Decaying);
    let life = m.lifetime_gyr.unwrap();
    assert!(0.02 < life && life < 0.12, "Phobos lifetime {life} Gyr");
    let falls = m.falls_at_s.unwrap();
    assert!(!moon_phase(&sys, 0, falls * 0.5).unwrap().fallen);
    assert!(moon_phase(&sys, 0, falls * 3.0).unwrap().fallen);
    assert!(moons_at(&sys, 0.0, 0.0, falls * 3.0).unwrap().is_empty());
    assert!(!moons_at(&sys, 0.0, 0.0, falls * 0.5).unwrap().is_empty());
    assert!(spring_neap(&sys, 0, falls * 2.0, falls * 2.0 + 30.0 * DAY).unwrap().is_empty());
    let c = coast_response(&sys, &coast(0.0, 0.0)).unwrap();
    assert_eq!(moon_part(&tide_at(&sys, &c, falls * 3.0), 0), 0.0, "a fallen moon raises no tide");
    // Inside the synchronous radius: the moon orbits faster than the planet spins.
    assert!(m.period_s < sys.spin.sidereal_s);
}

#[test]
fn mutual_instability_drops_the_lighter_moon() {
    let sys = build_system(&spec(vec![flat_moon(0.005, 70.0), flat_moon(0.001, 70.5)], |_| {}), seed(1)).unwrap();
    assert_eq!(sys.moons.len(), 1);
    assert_eq!(sys.moons[0].mass_ratio, 0.005);
    assert_eq!(sys.dropped_moons.len(), 1);
    assert_eq!(sys.dropped_moons[0].reason, DropReason::MutualInstability);
    assert_eq!(sys.dropped_moons[0].index, 1);
}

#[test]
fn dust_does_not_tighten_the_gap() {
    let moons = vec![flat_moon(0.0123, 60.0), flat_moon(1e-4, 110.0), flat_moon(1e-12, 20.0)];
    let sys = build_system(&earth(moons, |_| {}), seed(1)).unwrap();
    let mut idx: Vec<usize> = sys.moons.iter().map(|m| m.index).collect();
    idx.sort();
    assert_eq!(idx, vec![0, 1, 2], "{:?}", sys.dropped_moons);
}

#[test]
fn retrograde_moons_have_a_wider_hill_limit() {
    let base = build_system(&earth(vec![], |p| p.eccentricity = Some(0.0)), seed(1)).unwrap();
    let rh = hill_radius_m(base.orbit.a_m, 0.0, base.planet.mass_kg, base.star.mass_kg);
    let moon = |incl: f64| MoonSpec {
        mass_ratio: 1e-6,
        distance_km: Some(0.7 * rh / 1000.0),
        inclination_deg: Some(incl),
        eccentricity: Some(0.0),
        ..MoonSpec::default()
    };
    let retro = build_system(&earth(vec![moon(170.0)], |p| p.eccentricity = Some(0.0)), seed(1)).unwrap();
    assert_eq!(retro.moons.len(), 1, "{:?}", retro.dropped_moons);
    assert!(retro.moons[0].n < 0.0, "retrograde moons carry a negative signed mean motion");
    let pro = build_system(&earth(vec![moon(10.0)], |p| p.eccentricity = Some(0.0)), seed(1)).unwrap();
    assert!(pro.moons.is_empty());
    assert_eq!(pro.dropped_moons[0].reason, DropReason::OutsideHill);
    // The helper agrees: prograde limit &lt; 0.7 rH &lt; retrograde limit.
    let lim_p = hill_stable_limit_m(base.orbit.a_m, 0.0, base.planet.mass_kg, base.star.mass_kg, 0.0, false);
    let lim_r = hill_stable_limit_m(base.orbit.a_m, 0.0, base.planet.mass_kg, base.star.mass_kg, 0.0, true);
    assert!(lim_p < 0.7 * rh && 0.7 * rh < lim_r, "{lim_p} {rh} {lim_r}");
}

#[test]
fn mirror_geometries_both_decay() {
    for d in [30.0, 40.0, 50.0] {
        let mut m = flat_moon(0.0123, d);
        m.inclination_deg = Some(170.0);
        let a = build_system(&earth(vec![m], |p| p.obliquity_deg = Some(0.0)), seed(1)).unwrap();
        let b = build_system(&earth(vec![flat_moon(0.0123, d)], |p| p.obliquity_deg = Some(170.0)), seed(1)).unwrap();
        for s in [&a, &b] {
            assert!(s.moons.is_empty(), "dist {d}: {:?}", s.moons.first().map(|m| m.status));
            assert_eq!(s.dropped_moons[0].reason, DropReason::TidalDecay);
        }
    }
}

#[test]
fn slow_rotator_reaches_dual_sync() {
    for (d, want) in [(20.0, 16.63), (30.0, 28.11), (45.0, 43.84)] {
        let sys = build_system(&earth(vec![flat_moon(0.0123, d)], |p| p.rotation_h = Some(5832.0)), seed(1)).unwrap();
        let m = &sys.moons[0];
        assert!((m.dist_r - want).abs() < 0.02, "dist {d}: got {} want {want}", m.dist_r);
        assert_eq!(m.status, MoonStatus::Synchronous);
        assert_eq!(sys.spin.moon_locked_index, Some(0));
    }
    let young = build_system(
        &earth(vec![flat_moon(0.0123, 45.0)], |p| {
            p.rotation_h = Some(5832.0);
            p.age_gyr = Some(0.01);
        }),
        seed(1),
    )
    .unwrap();
    let m = &young.moons[0];
    assert_eq!(m.status, MoonStatus::Migrated);
    assert!(43.84 < m.dist_r && m.dist_r < 45.0, "{}", m.dist_r);
    assert_eq!(young.spin.moon_locked_index, None);
}

#[test]
fn near_sync_moon_is_not_synchronous() {
    let p = build_system(&spec(vec![], |p| p.rotation_h = Some(22.0)), seed(1)).unwrap();
    let a_sync = sync_radius_m(p.planet.mass_kg, 0.0006, std::f64::consts::TAU / (22.0 * 3600.0));
    let m = MoonSpec { mass_ratio: 0.0006, dist_r: Some(0.995 * a_sync / p.planet.radius_m), ..MoonSpec::default() };
    let sys = build_system(&spec(vec![m], |p| p.rotation_h = Some(22.0)), seed(1)).unwrap();
    assert!(!(sys.moons.first().is_some_and(|m| m.status == MoonStatus::Synchronous)));
}

#[test]
fn locked_star_world_has_static_tide_and_fixed_sun() {
    let s = SystemSpec {
        star: StarSpec { mass_sun: Some(0.3), luminosity_sun: Some(0.012), radius_sun: None },
        companion: None,
        planet: PlanetSpec {
            mass_earth: Some(1.0),
            rotation_h: Some(24.0),
            ocean_depth_m: Some(4000.0),
            a_au: Some(0.1),
            eccentricity: Some(0.0),
            obliquity_deg: Some(20.0),
            age_gyr: Some(5.0),
            ..PlanetSpec::default()
        },
        moons: vec![],
    };
    let sys = build_system(&s, seed(1)).unwrap();
    assert!(sys.spin.star_locked);
    assert!(sys.spin.solar_day_s.is_none());
    assert_eq!(sys.planet.obliquity_rad, 0.0);
    let c = coast_response(&sys, &coast(10.0, 30.0)).unwrap();
    let zs: Vec<f64> = (0..300).map(|i| height_m(&sys, &c, i as f64 * 7200.0)).collect();
    let swing = zs.iter().cloned().fold(f64::MIN, f64::max) - zs.iter().cloned().fold(f64::MAX, f64::min);
    assert!(swing < 1e-6, "{swing}");
    assert_eq!(sun_times(&sys, 0.0, 0.0, 3).unwrap().state, DayState::PermanentDay);
    assert_eq!(sun_times(&sys, 0.0, 180.0, 3).unwrap().state, DayState::PermanentNight);
    assert!(daily_insolation(&sys, 0.0, 0.0, None).is_err(), "locked worlds need a longitude");
    assert_eq!(daily_insolation(&sys, 0.0, 0.0, Some(180.0)).unwrap(), 0.0);
}

#[test]
fn moon_input_order_is_irrelevant() {
    let a = vec![flat_moon(0.0123, 60.0), flat_moon(1e-4, 110.0)];
    let b: Vec<MoonSpec> = a.iter().rev().cloned().collect();
    let sa = build_system(&earth(a, |_| {}), seed(3)).unwrap();
    let sb = build_system(&earth(b, |_| {}), seed(3)).unwrap();
    let key = |s: &PlanetSystem| s.moons.iter().map(|m| (m.mass_ratio.to_bits(), m.a_m.to_bits(), m.m0.to_bits(), m.node0.to_bits())).collect::<Vec<_>>();
    assert_eq!(key(&sa), key(&sb));
}

#[test]
fn surge_wind_setup_and_current_helpers() {
    let sys = build_system(&earth_spec(), seed(1)).unwrap();
    let c = coast_response(&sys, &coast(30.0, 40.0)).unwrap();
    // The surge adds linearly until the cap.
    for t in [0.0, 12_345.0, 99_999.0] {
        let base = height_m(&sys, &c, t);
        let with = height_with_surge(&sys, &c, t, 0.3).unwrap();
        assert!((with - (base + 0.3).clamp(-c.cap_m, c.cap_m)).abs() < 1e-12);
        assert_eq!(height_with_surge(&sys, &c, t, 0.0).unwrap(), base);
        assert_eq!(height_with_surge(&sys, &c, t, 1e6).unwrap(), c.cap_m, "the cap binds");
    }
    assert!(height_with_surge(&sys, &c, 0.0, f64::NAN).is_err());
    // Inverse barometer: the weight of the missing air as a column of sea water, 1 cm per hPa here.
    let g = sys.planet.gravity;
    assert!((inverse_barometer_m(990.0, 1013.0, g) - 2300.0 / (SEA_WATER_DENSITY * g)).abs() < 1e-12);
    assert!((inverse_barometer_m(990.0, 1013.0, g) - 0.23).abs() < 0.003);
    assert_eq!(inverse_barometer_m(1013.0, 1013.0, g), 0.0);
    assert!(inverse_barometer_m(1030.0, 1013.0, g) < 0.0);
    assert!((inverse_barometer_m(990.0, 1013.0, 0.5 * g) / inverse_barometer_m(990.0, 1013.0, g) - 2.0).abs() < 1e-9, "a weaker gravity lifts more water");
    // Wind set-up: quadratic in wind, linear in fetch and air density, inverse in depth and gravity,
    // signed by direction.
    let air = 1.2;
    let w1 = wind_setup_m(10.0, 100.0, 20.0, g, air);
    let w2 = wind_setup_m(20.0, 100.0, 20.0, g, air);
    assert!(w1 > 0.0 && (w2 / w1 - 4.0).abs() < 1e-9);
    assert!((wind_setup_m(10.0, 200.0, 20.0, g, air) / w1 - 2.0).abs() < 1e-9);
    assert!((wind_setup_m(10.0, 100.0, 40.0, g, air) / w1 - 0.5).abs() < 1e-9);
    assert!((wind_setup_m(10.0, 100.0, 20.0, 2.0 * g, air) / w1 - 0.5).abs() < 1e-9);
    assert!((wind_setup_m(10.0, 100.0, 20.0, g, 3.0 * air) / w1 - 3.0).abs() < 1e-9);
    assert_eq!(wind_setup_m(10.0, 100.0, 20.0, g, 0.0), 0.0, "no air, no push");
    assert!((wind_setup_m(-10.0, 100.0, 20.0, g, air) + w1).abs() < 1e-12, "offshore wind draws the water down");
    // A hurricane over a shallow shelf gives metres of set-up.
    let hurricane = wind_setup_m(50.0, 100.0, 10.0, g, air);
    assert!(hurricane > 1.0 && hurricane < 20.0, "{hurricane}");
    // Tidal current: flood while rising, ebb while falling.
    let mut floods = 0;
    let mut ebbs = 0;
    for i in 0..200 {
        let t = i as f64 * 1800.0;
        let st = tide_at(&sys, &c, t);
        let u = tidal_current_ms(&sys, &c, t);
        assert!(u.is_finite());
        if st.rate_m_per_h > 1e-6 {
            assert!(u > 0.0);
            floods += 1;
        } else if st.rate_m_per_h < -1e-6 {
            assert!(u < 0.0);
            ebbs += 1;
        }
        assert!(u.abs() < 5.0, "open-coast current {u} m/s");
    }
    assert!(floods > 50 && ebbs > 50);
    // In a bay the current is the tidal prism through the mouth: it follows the rate of rise and stays
    // physical (well under 10 m/s for a Fundy-sized funnel).
    let bay = Bay { length_km: 250.0, mouth_width_km: 80.0, head_width_km: 5.0, mouth_depth_m: 100.0, head_depth_m: 10.0 };
    let cb = coast_response(&sys, &CoastPoint { bay: Some(bay), ..coast(45.0, -66.0) }).unwrap();
    let mut peak_bay: f64 = 0.0;
    for i in 0..200 {
        let t = i as f64 * 1800.0;
        let st = tide_at(&sys, &cb, t);
        let u = tidal_current_ms(&sys, &cb, t);
        let expect = st.rate_m_per_h / 3600.0 * 250.0e3 * 42.5e3 / (80.0e3 * 100.0);
        assert!((u - expect).abs() <= 1e-12 * expect.abs().max(1.0), "prism current {u} vs {expect}");
        peak_bay = peak_bay.max(u.abs());
    }
    assert!(peak_bay > 0.01 && peak_bay < 10.0, "bay current {peak_bay} m/s");
}

#[test]
fn time_skip_is_exact_and_queries_are_order_free() {
    let sys = build_system(&earth_spec(), seed(1)).unwrap();
    let c = coast_response(&sys, &coast(10.0, 20.0)).unwrap();
    let far = 1.0e11;
    let a = height_m(&sys, &c, far);
    let _ = (0..50).map(|i| height_m(&sys, &c, i as f64 * 1e3)).sum::<f64>();
    assert_eq!(height_m(&sys, &c, far).to_bits(), a.to_bits());
    let json = system_to_json(&sys);
    let back = system_from_json(&json).unwrap();
    let cb = coast_response(&back, &coast(10.0, 20.0)).unwrap();
    assert_eq!(height_m(&back, &cb, far).to_bits(), a.to_bits(), "JSON round trip keeps heights bit-identical");
}

#[test]
fn a_planet_without_its_own_numbers_is_refused() {
    type Cut = fn(&mut SystemSpec);
    let cuts: [(&str, Cut); 8] = [
        ("star.mass_sun", |s| s.star.mass_sun = None),
        ("planet.mass_earth", |s| s.planet.mass_earth = None),
        ("planet.a_au", |s| s.planet.a_au = None),
        ("planet.eccentricity", |s| s.planet.eccentricity = None),
        ("planet.obliquity_deg", |s| s.planet.obliquity_deg = None),
        ("planet.rotation_h", |s| s.planet.rotation_h = None),
        ("planet.age_gyr", |s| s.planet.age_gyr = None),
        ("planet.ocean_depth_m", |s| s.planet.ocean_depth_m = None),
    ];
    for (field, cut) in cuts {
        let mut s = earth_spec();
        cut(&mut s);
        let e = build_system(&s, seed(1)).unwrap_err();
        assert!(format!("{e:?}").contains(field), "{field}: {e:?}");
    }
}
