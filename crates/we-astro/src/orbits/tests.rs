//! Cross-module tests of the orbits subsystem (p2 6).

use super::consts::*;
use super::gen::{default_host, generate_system, GenOptions};
use super::kepler::{orbit_state, state_to_elements, Elements, OrbitShape};
use super::small::{small_body, SmallBody, SmallKind, SmallType};
use super::*;
use crate::util::v3;
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::Stream;

fn solar() -> StarSystem {
    solar_system()
}

#[test]
fn planet_and_moon_periods() {
    let sys = solar();
    let days = [
        87.969, 224.701, 365.256, 686.98, 4332.59, 10759.2, 30688.5, 60182.0,
    ];
    for (p, d) in sys.planets.iter().zip(days) {
        let got = sys.planet_period_yr(&p.name).unwrap() * YEAR_DAYS;
        assert!((got / d - 1.0).abs() < 0.002, "{} {got}", p.name);
    }
    let moons = [
        ("Moon", 27.3217),
        ("Io", 1.7691),
        ("Europa", 3.5512),
        ("Ganymede", 7.1546),
        ("Callisto", 16.689),
        ("Titan", 15.945),
        ("Phobos", 0.3189),
        ("Deimos", 1.2624),
    ];
    for (m, d) in moons {
        let got = sys.moon_period_yr(m).unwrap() * YEAR_DAYS;
        assert!((got / d - 1.0).abs() < 0.01, "{m} {got}");
    }
}

#[test]
fn earth_distance_and_moon_range() {
    let sys = solar();
    let (mut lo, mut hi) = (f64::MAX, 0.0_f64);
    for i in 0..=2000 {
        let r = v3::norm(
            sys.position("Earth", i as f64 / 2000.0, Detail::Fine)
                .unwrap(),
        );
        lo = lo.min(r);
        hi = hi.max(r);
    }
    assert!(
        (lo - 0.9833).abs() < 0.005 && (hi - 1.0167).abs() < 0.005,
        "{lo} {hi}"
    );
    let (mut lo, mut hi) = (f64::MAX, 0.0_f64);
    for i in 0..=6000 {
        let t = 0.6 * i as f64 / 6000.0;
        let d = v3::norm(v3::sub(
            sys.position("Moon", t, Detail::Fine).unwrap(),
            sys.position("Earth", t, Detail::Fine).unwrap(),
        )) * AU_KM;
        lo = lo.min(d);
        hi = hi.max(d);
    }
    assert!(
        (lo - 363_300.0).abs() < 3000.0 && (hi - 405_500.0).abs() < 3000.0,
        "{lo} {hi}"
    );
}

#[test]
fn barycentre_identity() {
    let sys = solar();
    let me = sys.planet("Earth").unwrap().mass_kg;
    let mm = sys.moon("Moon").unwrap().mass_kg;
    for t in [0.0, 3.3, 47.0, 1234.5] {
        let e = sys.position("Earth", t, Detail::Fine).unwrap();
        let m = sys.position("Moon", t, Detail::Fine).unwrap();
        let el = sys.planet_elements("Earth", t, Detail::Fine).unwrap();
        let emb = orbit_position(&el);
        let c = v3::scale(v3::add(v3::scale(e, me), v3::scale(m, mm)), 1.0 / (me + mm));
        assert!(v3::norm(v3::sub(c, emb)) < 1e-10);
    }
}

#[test]
fn reference_elements_and_positions() {
    let sys = solar();
    let el = sys.planet_elements("Earth", 10.0, Detail::Fine).unwrap();
    assert!((el.a - 1.000003172).abs() < 1e-8);
    assert!((el.e - 0.016706838).abs() < 1e-8);
    assert!((el.inc - 2.2863e-5).abs() < 1e-8);
    assert!(
        (crate::util::wrap_2pi(el.node) - math::PI).abs() < 1e-6,
        "{}",
        el.node
    );
    assert!((el.varpi - 1.79716569).abs() < 1e-7);
    let p = sys.position("Earth", 0.0, Detail::Fine).unwrap();
    for (a, b) in p.iter().zip([-0.177147445, 0.967236365, -3.1444e-6]) {
        assert!((a - b).abs() < 1e-8, "{p:?}");
    }
    let p = sys.position("Mars", 1000.0, Detail::Fine).unwrap();
    for (a, b) in p.iter().zip([-1.043044407, -1.167270686, -0.001303388]) {
        assert!((a - b).abs() < 1e-6, "{p:?}");
    }
}

#[test]
fn blend_is_continuous() {
    let sys = solar();
    for edge in [-300.0, -100.0, 100.0, 300.0] {
        for name in ["Earth", "Jupiter", "Mercury"] {
            let a = sys
                .planet_elements(name, edge - 1e-9, Detail::Fine)
                .unwrap();
            let b = sys
                .planet_elements(name, edge + 1e-9, Detail::Fine)
                .unwrap();
            assert!(
                (a.e - b.e).abs() < 1e-7
                    && (a.inc - b.inc).abs() < 1e-7
                    && (a.a - b.a).abs() < 1e-7,
                "{name} {edge}"
            );
        }
    }
}

#[test]
fn secular_frequencies_and_bounds() {
    let sys = solar();
    let g_ref = [
        0.6345, 2.7076, 3.7322, 5.8748, 7.4268, 17.3768, 18.0354, 22.5119,
    ];
    let s_ref = [
        -25.9873, -18.7467, -17.6374, -6.5706, -5.2010, -2.9094, -0.6788, 0.0,
    ];
    for i in 0..8 {
        assert!(
            (sys.secular.g_ll_arcsec[i] - g_ref[i]).abs() < 0.01,
            "g{} {}",
            i + 1,
            sys.secular.g_ll_arcsec[i]
        );
        assert!(
            (sys.secular.s_ll_arcsec[i] - s_ref[i]).abs() < 0.01,
            "s{} {}",
            i + 1,
            sys.secular.s_ll_arcsec[i]
        );
    }
    for i in 0..7 {
        assert!((sys.secular.g_ll_arcsec[i] - catalog::LASKAR_G[i]).abs() < 0.6);
    }
    assert!((sys.secular.g_ll_arcsec[7] - catalog::LASKAR_G[7]).abs() < 6.0);
    assert!(sys.secular.s_ll_arcsec[7].abs() < 1e-6);
    let b = sys.secular_e_bounds();
    for (x, r) in b.iter().zip([
        0.2332, 0.0721, 0.0649, 0.1401, 0.0605, 0.0830, 0.0774, 0.0142,
    ]) {
        assert!((x - r).abs() < 5e-4, "{x} vs {r}");
    }
    for (i, p) in sys.planets.iter().enumerate() {
        let (z, zeta) = sys.secular.state(i, 0.0);
        assert!((z.abs() - p.e).abs() < 1e-10);
        assert!((zeta.abs() - math::sin(p.i_deg * DEG / 2.0).abs()).abs() < 1e-10);
    }
}

#[test]
fn milankovitch() {
    let sys = solar();
    let c = sys.cycle_periods(4).unwrap();
    let has = |xs: &[f64], v: f64, tol: f64| xs.iter().any(|x| (x - v).abs() < tol);
    assert!(
        has(&c.eccentricity_yr, 405_000.0, 3000.0)
            && has(&c.eccentricity_yr, 95_000.0, 3000.0)
            && has(&c.eccentricity_yr, 124_000.0, 3000.0),
        "{:?}",
        c.eccentricity_yr
    );
    assert!(
        (c.obliquity_yr[0] - 41_000.0).abs() < 500.0,
        "{:?}",
        c.obliquity_yr
    );
    assert!(
        has(&c.precession_yr, 23_700.0, 300.0) && has(&c.precession_yr, 19_000.0, 300.0),
        "{:?}",
        c.precession_yr
    );
    let now = sys.climate_forcing(0.0, 65.0, None).unwrap();
    assert!((now.eccentricity - 0.0167).abs() < 1e-4);
    assert!((now.obliquity_deg - 23.439).abs() < 1e-3);
    assert!(
        (now.summer_insolation_w_m2 - 477.92753).abs() < 5.0,
        "{}",
        now.summer_insolation_w_m2
    );
    let rate = (sys.obliquity_rad(50.0).unwrap() - sys.obliquity_rad(-50.0).unwrap()) / ARCSEC;
    assert!((rate + 46.8).abs() < 2.0, "{rate}");
    let series = sys.forcing_series(-1_000_000.0, 0.0, 1000.0, 65.0).unwrap();
    assert_eq!(series.len(), 1001);
    let max_e = series.iter().map(|f| f.eccentricity).fold(0.0, f64::max);
    let min_o = series.iter().map(|f| f.obliquity_deg).fold(90.0, f64::min);
    let max_o = series.iter().map(|f| f.obliquity_deg).fold(0.0, f64::max);
    assert!(max_e > 0.05 && max_e < 0.07, "{max_e}");
    assert!(
        (min_o - 22.05).abs() < 0.35 && (max_o - 24.5).abs() < 0.35,
        "{min_o} {max_o}"
    );
    assert!(series
        .iter()
        .all(|f| f.summer_insolation_w_m2 > 420.0 && f.summer_insolation_w_m2 < 575.0));
    let holo = sys.climate_forcing(-11_000.0, 65.0, None).unwrap();
    assert!(holo.summer_insolation_w_m2 > now.summer_insolation_w_m2 + 35.0);
    let south = sys.climate_forcing(0.0, -65.0, None).unwrap();
    let e = now.eccentricity;
    let ratio = south.summer_insolation_w_m2 / now.summer_insolation_w_m2;
    assert!(
        (ratio - ((1.0 + e) / (1.0 - e)) * ((1.0 + e) / (1.0 - e))).abs() < 0.01,
        "{ratio}"
    );
    assert_eq!(south.summer_solstice, Solstice::December);
    assert!(
        sys.climate_forcing(0.0, -90.0, None)
            .unwrap()
            .summer_insolation_w_m2
            > 500.0
    );
    assert!(sys.climate_forcing(f64::NAN, 65.0, None).is_err());
    assert!(sys.climate_forcing(0.0, 91.0, None).is_err());
    assert!(now.obliquity_reliable);
    // Earth's precession constant.
    let moons = [(MMOON_KG, 384_399.0, 0.0549)];
    let alpha = secular::precession_constant(
        1.0,
        1.0,
        catalog::EARTH_ROTATION_H,
        catalog::EARTH_DYNAMICAL_ELLIPTICITY,
        &moons,
        MEARTH_KG,
    );
    assert!((alpha - 55.365).abs() < 0.5, "{alpha}");
}

#[test]
fn snapshot_and_errors() {
    let sys = solar();
    let s = sys.snapshot(12.0, None).unwrap();
    assert_eq!(s.bodies["Earth"].detail, Detail::Fine);
    assert_eq!(s.bodies["Mars"].detail, Detail::Coarse);
    assert!(s.bodies.contains_key("Moon") && !s.bodies.contains_key("Io"));
    let s = sys.snapshot(12.0, Some("Io")).unwrap();
    assert_eq!(s.bodies["Jupiter"].detail, Detail::Fine);
    assert!(s.bodies.contains_key("Ganymede"));
    assert!(sys.snapshot(0.0, Some("Vulcan")).is_err());
    assert!(sys.position("Earth", f64::INFINITY, Detail::Fine).is_err());
}

#[test]
fn velocity_matches_finite_difference() {
    let sys = solar();
    for name in ["Earth", "Moon", "Jupiter", "Io"] {
        let h = 1e-6;
        let a = sys.position(name, 5.0 - h, Detail::Fine).unwrap();
        let b = sys.position(name, 5.0 + h, Detail::Fine).unwrap();
        let fd = v3::scale(v3::sub(b, a), 0.5 / h);
        let v = sys.velocity(name, 5.0).unwrap();
        assert!(
            v3::norm(v3::sub(fd, v)) < 2e-3 * v3::norm(fd),
            "{name} {fd:?} {v:?}"
        );
    }
}

fn gen(seed: u64) -> StarSystem {
    let host = default_host(WorldSeed(seed)).unwrap();
    let (now, stuff) = (crate::stars::cosmology::t_now(), super::DiskStuff::SUN);
    generate_system(
        Stream::root(WorldSeed(seed)),
        &host,
        None,
        now,
        &stuff,
        &GenOptions::default(),
    )
    .unwrap()
}

#[test]
fn generator_invariants() {
    let mut needed_retry = 0;
    for seed in 0..200u64 {
        let sys = gen(seed);
        assert_eq!(sys.stable_secular, Some(true), "seed {seed}");
        needed_retry += (sys.generation_attempt.unwrap() > 0) as u32;
        for w in sys.planets.windows(2) {
            assert!(w[1].a_au > w[0].a_au);
        }
        for i in 0..sys.planets.len() - 1 {
            assert!(
                sys.hill_spacing(i) > 3.5,
                "seed {seed} pair {i}: {}",
                sys.hill_spacing(i)
            );
        }
        for t in [-5e5, 1e5, 9e5] {
            for p in &sys.planets {
                assert!(sys.planet_elements(&p.name, t, Detail::Fine).unwrap().e < 0.3);
            }
            let eps = sys.obliquity_rad(t).unwrap();
            assert!((0.0..=math::PI / 2.0).contains(&eps));
        }
        let home = sys.planet(&sys.home).unwrap();
        let hill =
            home.a_au * AU_KM * math::cbrt(home.mass_kg / (3.0 * sys.star.mass_msun * MSUN_KG));
        let ms: Vec<_> = sys.moons.iter().filter(|m| m.parent == home.name).collect();
        for m in &ms {
            assert!(m.a_km <= 0.4 * hill * (1.0 + 1e-12));
        }
        if ms.len() == 2 {
            let (a1, a2) = (ms[0].a_km, ms[1].a_km);
            assert!(a1 < a2);
            let rh = 0.5
                * (a1 + a2)
                * math::cbrt((ms[0].mass_kg + ms[1].mass_kg) / (3.0 * home.mass_kg));
            assert!((a2 - a1) / rh >= 8.0 - 1e-9);
        }
        // p2 7.9: heavy home moons make the home planet barycentric.
        let mm: f64 = ms.iter().map(|m| m.mass_kg).sum();
        assert_eq!(home.barycenter, mm > 1e-4 * home.mass_kg);
        // The star comes from stars, not L = M^4.
        let host = sys.star.host.as_ref().unwrap();
        let st = host.state_at(sys.star.epoch_cosmic_yr.unwrap()).unwrap();
        assert_eq!(st.luminosity_lsun, sys.star.luminosity_lsun);
    }
    assert!(needed_retry < 100, "{needed_retry}");
    // The star evolves under the system: luminosity grows on the main sequence.
    let sys = gen(3);
    assert!(sys.luminosity_at(5e8) > sys.luminosity_at(0.0));
    assert_eq!(sys.luminosity_at(0.0), sys.star.luminosity_lsun);
}

#[test]
fn generator_is_deterministic_and_round_trips() {
    let a = gen(7);
    let b = gen(7);
    assert_eq!(a.to_json().unwrap(), b.to_json().unwrap());
    assert_ne!(a.to_json().unwrap(), gen(8).to_json().unwrap());
    let back = StarSystem::from_json(&a.to_json().unwrap()).unwrap();
    for t in [0.0, 17.0, 3e4] {
        for p in &a.planets {
            assert_eq!(
                a.position(&p.name, t, Detail::Fine).unwrap(),
                back.position(&p.name, t, Detail::Fine).unwrap()
            );
        }
    }
    let solar = solar();
    let back = StarSystem::from_json(&solar.to_json().unwrap()).unwrap();
    assert_eq!(
        back.position("Moon", 3.0, Detail::Fine).unwrap(),
        solar.position("Moon", 3.0, Detail::Fine).unwrap()
    );
    // Schema checks and NaN refusal.
    let text = solar
        .to_json()
        .unwrap()
        .replacen("\"schema\":2", "\"schema\":7", 1);
    assert!(StarSystem::from_json(&text).is_err());
    let text = solar
        .to_json()
        .unwrap()
        .replacen("\"schema\":2", "\"schema\":1", 1);
    assert!(StarSystem::from_json(&text).is_ok());
    assert!(StarSystem::from_json("{\"schema\": NaN}").is_err());
    let mut bad = solar.clone();
    bad.planets[0].e = f64::NAN;
    assert!(bad.to_json().is_err());
    // Order independence of queries.
    let x1 = a.position("P1", 5.0, Detail::Fine).unwrap();
    let _ = a.position("P2", 9.0, Detail::Fine).unwrap();
    assert_eq!(x1, a.position("P1", 5.0, Detail::Fine).unwrap());
}

#[test]
fn moid_cases() {
    let c1 = OrbitShape {
        a: 1.0,
        e: 0.0,
        inc: 0.0,
        node: 0.0,
        argp: 0.0,
    };
    let c2 = OrbitShape {
        a: 1.5,
        e: 0.0,
        inc: 0.0,
        node: 0.0,
        argp: 0.0,
    };
    assert!((moid(&c1, &c2).dist_au - 0.5).abs() < 1e-5);
    let cross = OrbitShape {
        a: 1.5,
        e: 0.5,
        inc: 0.0,
        node: 0.0,
        argp: 0.0,
    };
    assert!(moid(&c1, &cross).dist_au < 1e-4);
    let s = Stream::root(WorldSeed(3)).sub("moid");
    for i in 0..6u64 {
        let a = OrbitShape {
            a: 0.8 + s.unit_at(10 * i),
            e: 0.7 * s.unit_at(10 * i + 1),
            inc: s.unit_at(10 * i + 2),
            node: 6.0 * s.unit_at(10 * i + 3),
            argp: 6.0 * s.unit_at(10 * i + 4),
        };
        let b = OrbitShape {
            a: 0.9 + s.unit_at(10 * i + 5),
            e: 0.5 * s.unit_at(10 * i + 6),
            inc: 0.5 * s.unit_at(10 * i + 7),
            node: 6.0 * s.unit_at(10 * i + 8),
            argp: 6.0 * s.unit_at(10 * i + 9),
        };
        let got = moid(&a, &b).dist_au;
        let pa: Vec<_> = (0..700)
            .map(|k| {
                super::kepler::position_raw(
                    a.a,
                    a.e,
                    a.inc,
                    a.node,
                    a.argp,
                    math::TAU * k as f64 / 700.0,
                    1e-12,
                )
            })
            .collect();
        let pb: Vec<_> = (0..700)
            .map(|k| {
                super::kepler::position_raw(
                    b.a,
                    b.e,
                    b.inc,
                    b.node,
                    b.argp,
                    math::TAU * k as f64 / 700.0,
                    1e-12,
                )
            })
            .collect();
        let brute = pa
            .iter()
            .flat_map(|x| pb.iter().map(move |y| v3::norm(v3::sub(*x, *y))))
            .fold(f64::INFINITY, f64::min);
        assert!(
            got <= brute + 1e-9 && got > brute - 0.03,
            "{got} vs {brute}"
        );
        assert!((moid(&b, &a).dist_au - got).abs() < 1e-6);
    }
}

/// A body planted to hit Earth at t = 10 (state = Earth's position with a different velocity).
fn planted(sys: &StarSystem) -> SmallBody {
    let t = 10.0;
    let mu = MU_SUN * sys.star.mass_msun;
    let r = sys.position("Earth", t, Detail::Fine).unwrap();
    let ve = sys.velocity("Earth", t).unwrap();
    let v = v3::add(v3::scale(ve, 0.8), [0.0, 0.0, 1.5]);
    let el: Elements = state_to_elements(&super::kepler::StateVec { r, v }, mu).unwrap();
    let mut b = small_body(sys, SmallKind::Nea, 0);
    b.id = "planted".into();
    b.a_au = el.a;
    b.e = el.e;
    b.i_deg = el.inc / DEG;
    b.node_deg = el.node / DEG;
    b.argp_deg = el.argp / DEG;
    // Epoch at the planted instant: the secular precession is zero there by construction.
    b.epoch_yr = t;
    b.m0_deg = el.mean_anomaly / DEG;
    b.type_ = SmallType::S;
    b.secular = crate::orbits::small::small_secular(sys, &b);
    assert!(b.secular.is_some());
    b
}

#[test]
fn close_approach_finds_a_planted_impact() {
    let sys = solar();
    let b = planted(&sys);
    let rows = close_approaches(&sys, &b, "Earth", 8.0, 12.0, 0.01).unwrap();
    let hit = rows.iter().find(|r| r.impact).expect("impact found");
    assert!(
        (hit.t_yr - 10.0).abs() < 1e-3 && hit.dist_km < 20_000.0,
        "{hit:?}"
    );
    let a = close_approaches(&sys, &b, "Earth", 8.0, 9.31, 0.01).unwrap();
    let c = close_approaches(&sys, &b, "Earth", 9.31, 12.0, 0.01).unwrap();
    let joined: Vec<_> = a.iter().chain(&c).collect();
    assert_eq!(joined.len(), rows.len());
    for (x, y) in joined.iter().zip(&rows) {
        assert!((x.t_yr - y.t_yr).abs() < 1e-5);
    }
    for thr in [1e-4, 2e-5] {
        assert!(close_approaches(&sys, &b, "Earth", 8.0, 12.0, thr)
            .unwrap()
            .iter()
            .any(|r| r.impact));
    }
    // Orbit state round trip sanity of the plant.
    let st = orbit_state(
        &Elements {
            a: b.a_au,
            e: b.e,
            inc: b.i_deg * DEG,
            node: b.node_deg * DEG,
            argp: b.argp_deg * DEG,
            mean_anomaly: 0.0,
            varpi: 0.0,
        },
        MU_SUN,
    );
    assert!(v3::norm(st.r) > 0.0);
    assert!(close_approaches(&sys, &b, "Earth", 0.0, 1.0, 0.0).is_err());
}

#[test]
fn hazard_scan_is_deterministic() {
    let sys = solar();
    let q = HazardQuery {
        count: 150,
        t_end_yr: 30.0,
        ..HazardQuery::default()
    };
    let a = scan_hazards(&sys, &q).unwrap();
    let b = scan_hazards(&sys, &q).unwrap();
    assert_eq!(a, b);
    assert!(a.hazardous.iter().all(|h| h.moid_au <= 0.05));
    let wide = HazardQuery {
        threshold_au: 0.1,
        ..q.clone()
    };
    let wide2 = HazardQuery {
        threshold_au: 0.1,
        moid_limit_au: 0.1,
        ..q
    };
    assert_eq!(
        scan_hazards(&sys, &wide).unwrap().approaches,
        scan_hazards(&sys, &wide2).unwrap().approaches
    );
}

#[test]
fn collisions_chain_and_are_order_independent() {
    let sys = solar();
    let theia = collision_outcome(&CollisionInput::new(
        MEARTH_KG,
        0.11 * MEARTH_KG,
        10.0,
        0.72,
    ))
    .unwrap();
    let small = collision_outcome(&CollisionInput::new(MEARTH_KG, 1e18, 20.0, 0.5)).unwrap();
    let (a1, ev) = sys.apply_collision("Earth", &theia, 100.0, None).unwrap();
    assert_eq!(sys, solar(), "input untouched");
    assert_eq!(ev.len(), 1);
    let moon_name = ev[0].new_moon.clone().unwrap();
    assert!(!a1.alive(&moon_name, 99.0) && a1.alive(&moon_name, 100.0));
    assert!(matches!(
        a1.position(&moon_name, 50.0, Detail::Fine),
        Err(crate::AstroError::NotYetBorn { .. })
    ));
    assert_eq!(a1.mass_at(&moon_name, 50.0).unwrap(), 0.0);
    assert_eq!(a1.mass_at("Earth", 99.0).unwrap(), MEARTH_KG);
    let after = a1.mass_at("Earth", 101.0).unwrap();
    assert!((after - theia.target_mass_after_kg).abs() < 1e-6 * after);
    let (ab, _) = a1.apply_collision("Earth", &small, 100.0, None).unwrap();
    let (b1, _) = sys.apply_collision("Earth", &small, 100.0, None).unwrap();
    let (ba, _) = b1.apply_collision("Earth", &theia, 100.0, None).unwrap();
    assert_eq!(ab.events, ba.events);
    assert_eq!(ab.moons, ba.moons);
    assert_eq!(ab.to_json().unwrap(), ba.to_json().unwrap());
    // A new secular segment starts at the event.
    assert_eq!(ab.segments.len(), 1);
    let before = ab.planet_elements("Earth", 99.0, Detail::Fine).unwrap();
    let later = ab.planet_elements("Earth", 100.5, Detail::Fine).unwrap();
    assert!((before.e - later.e).abs() < 1e-3);
    // An impactor planet is destroyed.
    let mars_hit =
        collision_outcome(&CollisionInput::new(MEARTH_KG, 6.4171e23, 12.0, 0.3)).unwrap();
    let (c, evs) = sys
        .apply_collision("Earth", &mars_hit, 500.0, Some("Mars"))
        .unwrap();
    assert_eq!(evs.len(), 2);
    assert_eq!(evs[1].destroyed, Some(true));
    assert!(c.alive("Mars", 499.0) && !c.alive("Mars", 500.0));
    assert!(c.position("Mars", 600.0, Detail::Fine).is_err());
    assert!(c.position("Earth", 600.0, Detail::Fine).is_ok());
    assert_eq!(c.segments.last().unwrap().names.len(), 7);
}

#[test]
fn observation_and_eclipses() {
    let sys = solar();
    let sun = apparent_position(&sys, "Earth", 45.0, 0.0, 0.0, &Target::Star).unwrap();
    assert!((sun.magnitude + 26.74).abs() < 0.1);
    assert!((sun.distance_au - 0.983).abs() < 0.01);
    let moon = apparent_position(&sys, "Earth", 45.0, 0.0, 0.0, &Target::Body("Moon")).unwrap();
    assert!(moon.distance_au * AU_KM > 350_000.0 && moon.distance_au * AU_KM < 410_000.0);
    let jup = apparent_position(&sys, "Earth", 0.0, 0.0, 0.0, &Target::Body("Jupiter")).unwrap();
    assert!(
        jup.magnitude < -1.0 && jup.magnitude > -3.5,
        "{}",
        jup.magnitude
    );
    // Only the planet whose axis and day are known has a horizon.
    assert!(matches!(
        apparent_position(&sys, "Mars", 0.0, 0.0, 0.0, &Target::Star),
        Err(crate::error::AstroError::BadParam(_))
    ));
    let ec = find_eclipses(&sys, None, 0.0, 3.0).unwrap();
    let solar_n = ec
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                EclipseKind::SolarTotal | EclipseKind::SolarAnnular | EclipseKind::SolarPartial
            )
        })
        .count();
    let lunar_n = ec.len() - solar_n;
    // About 2-5 solar and 2-5 lunar eclipses (penumbral included) per year.
    assert!((4..=16).contains(&solar_n), "{solar_n}");
    assert!((3..=16).contains(&lunar_n), "{lunar_n}");
    assert!(ec.windows(2).all(|w| w[0].t_yr <= w[1].t_yr));
}

#[test]
fn repeated_identical_collisions_are_both_recorded() {
    let sys = solar();
    let small = collision_outcome(&CollisionInput::new(MEARTH_KG, 1e21, 20.0, 0.5)).unwrap();
    let (a, e1) = sys.apply_collision("Earth", &small, 100.0, None).unwrap();
    let m1 = a.mass_at("Earth", 101.0).unwrap();
    let (b, e2) = a.apply_collision("Earth", &small, 100.0, None).unwrap();
    assert_ne!(e1[0].id, e2[0].id);
    assert_eq!(b.events.len(), 2);
    let m2 = b.mass_at("Earth", 101.0).unwrap();
    let f = small.target_mass_after_kg / small.target_mass_before_kg;
    if f != 1.0 {
        assert!((m2 - m1 * f).abs() <= 1e-9 * m1, "{m1} {m2}");
    }
}

#[test]
fn eclipse_scan_covers_whole_window_or_errors() {
    let sys = solar();
    // Phobos over 15 yr needs ~6.9e6 samples: beyond the old 5e6 cap, so eclipses must
    // continue to the end of the window.
    let ec = find_eclipses(&sys, Some("Mars"), 0.0, 15.0).unwrap();
    let last = ec
        .iter()
        .filter(|e| e.moon == "Phobos")
        .map(|e| e.t_yr)
        .fold(0.0, f64::max);
    assert!(last > 14.0, "{last}");
    // Far too long a window is refused, not truncated.
    assert!(find_eclipses(&sys, Some("Mars"), 0.0, 1e4).is_err());
}

#[test]
fn ephemeris_trait() {
    let sys = solar();
    let s = sys.state("Earth", 1.0).unwrap();
    assert!((v3::norm(s.v) - TWO_PI).abs() < 0.2);
}

// ---- p2 8: body ids and typed units; p2 7.12: mean-longitude corrections ----

#[test]
fn body_ids_are_stable_and_resolve() {
    let sys = solar();
    let ids = sys.body_ids();
    assert_eq!(ids[0], BodyId::STAR);
    assert_eq!(ids.len(), 1 + sys.planets.len() + sys.moons.len());
    for id in &ids {
        let name = sys.body_name(*id).unwrap().to_string();
        assert_eq!(sys.body_id(&name).unwrap(), *id, "{name}");
    }
    let earth = sys.body_id("Earth").unwrap();
    assert_eq!(earth, BodyId::planet(2));
    assert_eq!(earth.kind(), BodyKind::Planet);
    let moon = sys.body_id("Moon").unwrap();
    assert_eq!(moon.kind(), BodyKind::Moon);
    assert_eq!(sys.parent_id(moon).unwrap(), Some(earth));
    assert_eq!(sys.parent_id(earth).unwrap(), Some(BodyId::STAR));
    assert_eq!(sys.parent_id(BodyId::STAR).unwrap(), None);
    assert_eq!(sys.moons_of(earth).unwrap(), vec![moon]);
    assert!(sys.body(BodyId(0x0000_ffff)).is_err());
    assert!(sys.body_id("Vulcan").is_err());
    // Typed queries agree with the string ones.
    let p = sys.position_of(earth, Yr(10.0), Detail::Fine).unwrap();
    let raw = sys.position("Earth", 10.0, Detail::Fine).unwrap();
    assert_eq!(units::raw_vec(p), raw);
    assert_eq!(sys.mass_of(earth, Yr(0.0)).unwrap(), Kg(MEARTH_KG));
    assert!((sys.mass_of(BodyId::STAR, Yr(0.0)).unwrap().get() / MSUN_KG - 1.0).abs() < 1e-12);
    let d = sys
        .distance_between(earth, moon, Yr(3.0))
        .unwrap()
        .to_km()
        .get();
    assert!(d > 356_000.0 && d < 407_000.0, "{d}");
    assert!((sys.period_of(earth).unwrap().get() - 1.0).abs() < 1e-3);
    assert_eq!(
        sys.position_of(BodyId::STAR, Yr(5.0), Detail::Fine)
            .unwrap(),
        [Au(0.0); 3]
    );
    // Collisions keep every old id and give the impact moon a flagged, order-free id.
    let theia =
        collision_outcome(&CollisionInput::new(MEARTH_KG, 0.1 * MEARTH_KG, 9.3, 0.7)).unwrap();
    let (after, ev) = sys.apply_collision("Earth", &theia, 100.0, None).unwrap();
    for id in &ids {
        assert_eq!(after.body_name(*id).unwrap(), sys.body_name(*id).unwrap());
    }
    if let Some(name) = ev[0].new_moon.as_deref() {
        let born = after.body_id(name).unwrap();
        assert_ne!(born.0 & BodyId::BORN_FLAG, 0);
        assert_eq!(after.body_name(born).unwrap(), name);
        assert!(!after.alive_id(born, Yr(99.0)) && after.alive_id(born, Yr(100.0)));
        assert!(after.moons_of(earth).unwrap().contains(&born));
    }
}

#[test]
fn generated_mean_longitudes_get_the_secular_correction() {
    let sys = generate_world_system(WorldSeed(11)).unwrap();
    let sol = solar();
    // Observed (JPL) mean motions are left alone.
    let earth = sol.planet("Earth").unwrap();
    assert_eq!(sol.lambda_offset(earth, 5000.0), 0.0);
    assert_eq!(
        sol.mean_motion_rad_yr("Earth", 0.0).unwrap(),
        earth.n_deg_yr * DEG
    );
    // Generated planets drift by the Lagrange d(epsilon)/dt of their secular model.
    let mut nonzero = 0;
    for (i, p) in sys.planets.iter().enumerate() {
        let dn = sys.secular.dn_rad_yr[i];
        let off = sys.lambda_offset(p, 1000.0);
        assert!((off - dn * 1000.0).abs() < 1e-12, "{}", p.name);
        assert!(
            (dn / (p.n_deg_yr * DEG)).abs() < 1e-2,
            "{} relative {}",
            p.name,
            dn / (p.n_deg_yr * DEG)
        );
        nonzero += (dn != 0.0) as usize;
        let el = sys.planet_elements(&p.name, 1000.0, Detail::Fine).unwrap();
        let lam = el.mean_anomaly + el.varpi;
        let want = (p.l_deg + p.n_deg_yr * 1000.0) * DEG + dn * 1000.0;
        assert!(crate::util::wrap_pi(lam - want).abs() < 1e-9, "{}", p.name);
    }
    assert!(nonzero >= 1 || sys.planets.len() == 1);
    // A saved system keeps the corrections; a save without them gets them back on load.
    let back = StarSystem::from_json(&sys.to_json().unwrap()).unwrap();
    assert_eq!(back, sys);
    let mut old = sys.clone();
    old.secular.dn_rad_yr.clear();
    let restored = StarSystem::from_json(&old.to_json().unwrap()).unwrap();
    assert_eq!(restored.secular.dn_rad_yr, sys.secular.dn_rad_yr);
}

#[test]
fn mean_longitude_is_continuous_across_secular_segments() {
    let sys = generate_world_system(WorldSeed(3)).unwrap();
    let home = sys.home.clone();
    let m = sys.mass_at(&home, 0.0).unwrap();
    let hit = collision_outcome(&CollisionInput::new(m, 0.05 * m, 12.0, 0.6)).unwrap();
    let (after, _) = sys.apply_collision(&home, &hit, 400.0, None).unwrap();
    assert_eq!(after.segments.len(), 1);
    for p in &after.planets {
        let a = after.lambda_offset(p, 400.0 - 1e-9);
        let b = after.lambda_offset(p, 400.0 + 1e-9);
        assert!((a - b).abs() < 1e-9, "{}", p.name);
        // Before the event nothing changed.
        assert_eq!(after.lambda_offset(p, 300.0), sys.lambda_offset(p, 300.0));
    }
}

#[test]
fn mean_motion_calibration_feeds_the_model() {
    let sys = generate_world_system(WorldSeed(5)).unwrap();
    let name = sys.planets[0].name.clone();
    let n0 = sys.mean_motion_rad_yr(&name, 0.0).unwrap();
    let scales: std::collections::BTreeMap<String, f64> =
        [(name.clone(), 1.0 + 2e-4)].into_iter().collect();
    let cal = sys.with_mean_motion_calibration(&scales).unwrap();
    let n1 = cal.mean_motion_rad_yr(&name, 0.0).unwrap();
    assert!((n1 - n0 - 1.5 * n0 * 2e-4).abs() < 1e-9 * n0, "{n0} {n1}");
    let p0 = sys.planet_elements(&name, 100.0, Detail::Fine).unwrap();
    let p1 = cal.planet_elements(&name, 100.0, Detail::Fine).unwrap();
    let dl = crate::util::wrap_pi(p1.mean_anomaly - p0.mean_anomaly);
    assert!((dl - 1.5 * n0 * 2e-4 * 100.0).abs() < 1e-9, "{dl}");
    assert_eq!(StarSystem::from_json(&cal.to_json().unwrap()).unwrap(), cal);
    assert!(sys
        .with_mean_motion_calibration(&[("Vulcan".to_string(), 1.0)].into_iter().collect())
        .is_err());
    // A scale must be finite and > 0, as in `NBodyOpts::a_scale`.
    for bad in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
        match sys.with_mean_motion_calibration(&[(name.clone(), bad)].into_iter().collect()) {
            Err(crate::error::AstroError::Invalid(e)) => assert_eq!(e.field, "a_scale", "{bad}"),
            other => panic!("scale {bad}: {other:?}"),
        }
    }
}

#[test]
fn hazard_scan_sees_precessing_orbits() {
    // Over a long window the body orbits move; every pass found by the exhaustive per-body
    // search of a candidate is also found by the scan (no-miss with the drift margin).
    let sys = solar();
    let q = HazardQuery {
        kind: SmallKind::Nea,
        start: 0,
        count: 60,
        t_start_yr: 0.0,
        t_end_yr: 30.0,
        moid_limit_au: 0.05,
        threshold_au: 0.02,
        ..HazardQuery::default()
    };
    let scan = scan_hazards(&sys, &q).unwrap();
    for b in small::small_bodies(&sys, SmallKind::Nea, 0..60) {
        let direct = close_approaches(&sys, &b, "Earth", 0.0, 30.0, 0.02).unwrap();
        for d in &direct {
            assert!(
                scan.approaches
                    .iter()
                    .any(|a| a.body == d.body && (a.t_yr - d.t_yr).abs() < 1e-4),
                "{} at {}",
                d.body,
                d.t_yr
            );
        }
    }
}

#[test]
fn compact_save_rebuilds_the_derived_secular_model() {
    // p2 8 persistence: the derived secular theory is not stored; loading rebuilds it bit for bit.
    let solar_sys = solar();
    let gen = generate_world_system(WorldSeed(11)).unwrap();
    let theia = collision_outcome(&CollisionInput::new(
        MEARTH_KG,
        0.11 * MEARTH_KG,
        10.0,
        0.72,
    ))
    .unwrap();
    let mars_hit =
        collision_outcome(&CollisionInput::new(MEARTH_KG, 6.4171e23, 12.0, 0.3)).unwrap();
    let (hit, _) = solar_sys
        .apply_collision("Earth", &theia, 100.0, None)
        .unwrap();
    let (hit, _) = hit
        .apply_collision("Earth", &mars_hit, 500.0, Some("Mars"))
        .unwrap();
    let home = gen.home.clone();
    let m = gen.mass_at(&home, 0.0).unwrap();
    let (gen_hit, _) = gen
        .apply_collision(
            &home,
            &collision_outcome(&CollisionInput::new(m, 0.05 * m, 12.0, 0.6)).unwrap(),
            250.0,
            None,
        )
        .unwrap();
    for sys in [&solar_sys, &gen, &hit, &gen_hit] {
        let text = sys.to_json().unwrap();
        assert!(
            !text.contains("e_amp") && !text.contains("\"segments\""),
            "derived data stored"
        );
        let full = sys.to_json_full().unwrap();
        assert!(text.len() < full.len());
        let back = StarSystem::from_json(&text).unwrap();
        assert_eq!(&back, sys, "{}", sys.name);
        assert_eq!(back.to_json().unwrap(), text, "stable text");
        // The full form still loads.
        assert_eq!(&StarSystem::from_json(&full).unwrap(), sys);
    }
    // The Solar override (La2004 frequencies) is stored as given.
    let text = solar_sys.to_json().unwrap();
    assert!(text.contains("override_g_arcsec"));
    assert!(!gen.to_json().unwrap().contains("override_g_arcsec"));
    // Malformed compact specs are refused.
    let bad = text.replacen("\"derived\":true", "\"derived\":true,\"junk\":1", 1);
    assert!(StarSystem::from_json(&bad).is_err());
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["secular"]
        .as_object_mut()
        .unwrap()
        .remove("override_s_arcsec");
    assert!(StarSystem::from_json(&v.to_string()).is_err());
}

#[test]
fn small_body_theory_follows_secular_segments() {
    // Jupiter is destroyed by a merger with Saturn at t = 1000: from then on the belt precesses
    // much more slowly, with no jump in the elements at the event.
    let sys = solar();
    let jm = sys.planet("Jupiter").unwrap().mass_kg;
    let sm = sys.planet("Saturn").unwrap().mass_kg;
    let merge = collision_outcome(&CollisionInput::new(sm, jm, 15.0, 0.1)).unwrap();
    let (after, _) = sys
        .apply_collision("Saturn", &merge, 1000.0, Some("Jupiter"))
        .unwrap();
    assert!(!after.alive("Jupiter", 1000.0));
    assert_eq!(after.segments.len(), 1);
    let before_b = small_body(&sys, SmallKind::Asteroid, 12);
    let b = small_body(&after, SmallKind::Asteroid, 12);
    let s = b.secular.clone().unwrap();
    assert_eq!(s.pieces.len(), 1);
    let piece = &s.pieces[0];
    assert_eq!(piece.start_yr, Some(1000.0));
    assert!(piece.end_yr.is_none());
    // Jupiter dominates the free precession of the belt.
    assert!(
        piece.a_rad_yr.abs() < 0.5 * s.a_rad_yr.abs(),
        "{} {}",
        piece.a_rad_yr,
        s.a_rad_yr
    );
    // Before the event the body is the one of the unchanged system.
    for t in [0.0, 400.0, 999.0] {
        let x = small_body_elements(&sys, &before_b, t);
        let y = small_body_elements(&after, &b, t);
        assert!(
            (x.e - y.e).abs() < 1e-12 && (x.varpi - y.varpi).abs() < 1e-9,
            "t {t}"
        );
    }
    // Continuous at the boundary.
    let lo = small_body_elements(&after, &b, 1000.0 - 1e-6);
    let hi = small_body_elements(&after, &b, 1000.0);
    assert!((lo.e - hi.e).abs() < 1e-9 && crate::util::wrap_pi(lo.varpi - hi.varpi).abs() < 1e-6);
    assert!((lo.inc - hi.inc).abs() < 1e-9 && crate::util::wrap_pi(lo.node - hi.node).abs() < 1e-6);
    // Long after, the two histories differ.
    let x = small_body_elements(&sys, &before_b, 50_000.0);
    let y = small_body_elements(&after, &b, 50_000.0);
    assert!((x.e - y.e).abs() + crate::util::wrap_pi(x.varpi - y.varpi).abs() > 1e-3);
    // Bounds cover every piece.
    assert!(b.e_max() >= s.e_max() - 1e-15);
    for t in [0.0, 2e3, 3e4, 2e5] {
        assert!(small_body_elements(&after, &b, t).e <= b.e_max() + 1e-12);
    }
    // A body whose epoch is after the event gets a backward piece, matched at the event.
    let mut late = b.clone();
    late.epoch_yr = 3000.0;
    late.secular = crate::orbits::small::small_secular(&after, &late);
    let ls = late.secular.clone().unwrap();
    assert_eq!(ls.pieces.len(), 1);
    assert!(ls.pieces[0].start_yr.is_none() && ls.pieces[0].end_yr == Some(1000.0));
    let el = small_body_elements(&after, &late, 3000.0);
    assert!((el.e - late.e).abs() < 1e-12);
    let lo = small_body_elements(&after, &late, 1000.0 - 1e-6);
    let hi = small_body_elements(&after, &late, 1000.0);
    assert!((lo.e - hi.e).abs() < 1e-9 && crate::util::wrap_pi(lo.varpi - hi.varpi).abs() < 1e-6);
    // Pure function and serde round trip.
    assert_eq!(small_body(&after, SmallKind::Asteroid, 12), b);
    let text = serde_json::to_string(&b).unwrap();
    assert_eq!(serde_json::from_str::<SmallBody>(&text).unwrap(), b);
}

#[test]
fn parallel_hazard_scan_matches_serial() {
    let sys = solar();
    let q = HazardQuery {
        kind: SmallKind::Nea,
        start: 5,
        count: 90,
        t_start_yr: 0.0,
        t_end_yr: 20.0,
        moid_limit_au: 0.05,
        threshold_au: 0.02,
        ..HazardQuery::default()
    };
    let serial = scan_hazards(&sys, &q).unwrap();
    for threads in [1, 2, 3, 7, 64] {
        assert_eq!(
            scan_hazards_parallel(&sys, &q, threads).unwrap(),
            serial,
            "threads {threads}"
        );
    }
    let tiny = HazardQuery {
        count: 3,
        ..q.clone()
    };
    assert_eq!(
        scan_hazards_parallel(&sys, &tiny, 8).unwrap(),
        scan_hazards(&sys, &tiny).unwrap()
    );
    let bad = HazardQuery {
        target: Some("Vulcan".into()),
        ..q
    };
    assert!(scan_hazards_parallel(&sys, &bad, 4).is_err());
}
