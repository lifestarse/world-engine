use super::*;
use crate::orbits::system::solar_system;

#[test]
fn kepler_drift_closes_an_orbit() {
    let (r, v) = kepler_drift([1.0, 0.0, 0.0], [0.0, TWO_PI * 1.1, 0.0], MU_SUN, 0.0);
    assert!((r[0] - 1.0).abs() < 1e-12 && (v[1] - TWO_PI * 1.1).abs() < 1e-12);
    let mu = MU_SUN;
    let el = super::super::kepler::Elements {
        a: 1.3,
        e: 0.4,
        inc: 0.2,
        node: 0.3,
        argp: 0.5,
        mean_anomaly: 0.1,
        varpi: 0.8,
    };
    let s = super::super::kepler::orbit_state(&el, mu);
    let p = super::super::kepler::period_years(1.3, mu);
    let (r, _) = kepler_drift(s.r, s.v, mu, p);
    assert!(v3::norm(v3::sub(r, s.r)) < 1e-9);
}

#[test]
fn solar_system_is_stable_and_conserves_energy() {
    let sys = solar_system();
    let wh = integrate_nbody(&sys, &[100.0, 1000.0], &NBodyOpts::default()).unwrap();
    assert!(wh.energy_error < 1e-6, "{}", wh.energy_error);
    let dp = integrate_nbody(
        &sys,
        &[50.0],
        &NBodyOpts {
            integrator: Integrator::DormandPrince,
            ..NBodyOpts::default()
        },
    )
    .unwrap();
    assert!(dp.energy_error < 1e-8, "{}", dp.energy_error);
    // Earth stays near 1 AU.
    let k = wh.names.iter().position(|n| n == "Earth").unwrap();
    let r = v3::norm(wh.frames[1].states[k].r);
    assert!(r > 0.97 && r < 1.03);
    let rep = planet_stability(&sys, 2000.0, 20).unwrap();
    assert_eq!(rep.crossing_frames, 0);
    assert_eq!(
        moon_stability(&sys, "Earth", 30.0).unwrap(),
        MoonStability::Stable
    );
}

#[test]
fn invalid_tolerance_and_times_are_errors() {
    let sys = solar_system();
    for integrator in [Integrator::DormandPrince, Integrator::WisdomHolman] {
        for tolerance in [0.0, -1e-10, f64::NAN, f64::INFINITY] {
            match integrate_nbody(
                &sys,
                &[50.0],
                &NBodyOpts {
                    integrator,
                    tolerance,
                    ..NBodyOpts::default()
                },
            ) {
                Err(AstroError::Invalid(e)) => assert_eq!(e.field, "tolerance"),
                other => panic!("{integrator:?}, tolerance {tolerance}: {other:?}"),
            }
        }
    }
    let f = |_: f64, y: &[f64]| vec![y[0]];
    for tol in [0.0, -1e-10, f64::NAN] {
        assert!(
            dormand_prince(&f, 0.0, &[1.0], 1.0, tol, 0.1).is_err(),
            "{tol}"
        );
    }
    // A NaN t0 or t1 used to return the start state as the state at t1.
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for (field, t0, t1, h0) in [
            ("t0", bad, 1.0, 0.1),
            ("t1", 0.0, bad, 0.1),
            ("h0", 0.0, 1.0, bad),
        ] {
            match dormand_prince(&f, t0, &[1.0], t1, 1e-10, h0) {
                Err(AstroError::Invalid(e)) => assert_eq!(e.field, field, "{bad}"),
                other => panic!("{field} = {bad}: {other:?}"),
            }
        }
    }
}

#[test]
fn invalid_a_scale_is_an_error() {
    let sys = solar_system();
    for integrator in [Integrator::DormandPrince, Integrator::WisdomHolman] {
        // With an explicit step too: the default one also fails on a broken orbit.
        for dt_yr in [None, Some(0.01)] {
            let run = |name: &str, scale: f64| {
                let a_scale = BTreeMap::from([(name.to_string(), scale)]);
                integrate_nbody(
                    &sys,
                    &[0.01],
                    &NBodyOpts {
                        integrator,
                        dt_yr,
                        a_scale,
                        ..NBodyOpts::default()
                    },
                )
            };
            // f64::MAX is a valid number, but Neptune's scaled axis overflows.
            for (name, scale) in [
                ("Earth", -1.0),
                ("Earth", 0.0),
                ("Earth", f64::NAN),
                ("Earth", f64::INFINITY),
                ("Neptune", f64::MAX),
            ] {
                match run(name, scale) {
                    Err(AstroError::Invalid(e)) => assert_eq!(e.field, "a_scale"),
                    other => panic!("{integrator:?}, {dt_yr:?}, {name} x {scale}: {other:?}"),
                }
            }
            // Wrong case, and a moon: neither is a planet of the system.
            for name in ["earth", "Moon"] {
                assert_eq!(
                    run(name, 1.01),
                    Err(AstroError::UnknownBody(name.to_string())),
                    "{integrator:?}, {dt_yr:?}"
                );
            }
            assert!(run("Earth", 1.01).is_ok(), "{integrator:?}, {dt_yr:?}");
        }
    }
}

#[test]
fn non_finite_states_are_errors() {
    // |r|^2 overflows at 1e200 AU: the start is finite, the first Kepler drift is not.
    let far = |dt_yr| NBodyOpts {
        dt_yr,
        a_scale: BTreeMap::from([("Earth".to_string(), 1e200)]),
        ..NBodyOpts::default()
    };
    let sys = solar_system();
    assert_eq!(
        integrate_nbody(&sys, &[0.01], &far(Some(0.01))),
        Err(AstroError::BadParam("the N-body state is not finite"))
    );
    // |r|^2 underflows at 1e-200 AU: the energy is infinite from the start. At t = 0 no step is
    // taken; at t = 0.01 Dormand-Prince would fail with a step underflow if the start passed.
    for integrator in [Integrator::DormandPrince, Integrator::WisdomHolman] {
        for t in [0.0, 0.01] {
            let near = NBodyOpts {
                integrator,
                dt_yr: Some(0.01),
                a_scale: BTreeMap::from([("Earth".to_string(), 1e-200)]),
                ..NBodyOpts::default()
            };
            assert_eq!(
                integrate_nbody(&sys, &[t], &near),
                Err(AstroError::BadParam("the N-body state is not finite")),
                "{integrator:?}, {t}"
            );
        }
    }
    // The default step used to skip a planet without an elliptic orbit.
    assert_eq!(
        integrate_nbody(&sys, &[0.01], &far(None)),
        Err(AstroError::NotElliptic)
    );
    // Two planets at one point: finite coordinates, infinite energy.
    let s = StateVec {
        r: [1.0, 0.0, 0.0],
        v: [0.0, TWO_PI, 0.0],
    };
    assert!(to_dh(MU_SUN, &[1e-4], &[s]).finite_energy().is_ok());
    assert!(to_dh(MU_SUN, &[1e-4, 1e-4], &[s, s])
        .finite_energy()
        .is_err());
}

#[test]
fn a_step_below_the_resolution_of_time_is_an_error() {
    // t + dt == t at 1e6 yr: the fixed-step loop used to run forever.
    let sys = solar_system();
    let run = |t0_yr: f64, dt: f64, t1: f64| {
        integrate_nbody(
            &sys,
            &[t1],
            &NBodyOpts {
                t0_yr,
                dt_yr: Some(dt),
                ..NBodyOpts::default()
            },
        )
    };
    for (t0, t1) in [(1e6, 1e6 + 1.0), (-1e6, -1e6 + 1.0), (0.0, 1e6)] {
        match run(t0, 1e-11, t1) {
            Err(AstroError::Invalid(e)) => assert_eq!(e.field, "dt_yr"),
            other => panic!("{t0}..{t1}: {other:?}"),
        }
    }
    assert!(run(1e6, 0.01, 1e6 + 1.0).is_ok());
    // The default step underflows to 0, and with every time 0 the resolution bound is 0 too: the
    // loop used to run forever.
    let tiny = NBodyOpts {
        a_scale: BTreeMap::from([("Mercury".to_string(), 1e-110)]),
        ..NBodyOpts::default()
    };
    match integrate_nbody(&sys, &[0.0], &tiny) {
        Err(AstroError::Invalid(e)) => assert_eq!(e.field, "dt_yr"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn moon_stability_needs_a_positive_span() {
    // Zero and NaN spans used to report the moons as stable with nothing integrated.
    let sys = solar_system();
    for orbits in [0.0, -30.0, f64::NAN, f64::INFINITY] {
        // Venus has no moons.
        for planet in ["Earth", "Venus"] {
            match moon_stability(&sys, planet, orbits) {
                Err(AstroError::Invalid(e)) => assert_eq!(e.field, "orbits"),
                other => panic!("{planet}, {orbits}: {other:?}"),
            }
        }
        assert!(verify_moons(0..0, orbits).is_err(), "{orbits}");
    }
    assert_eq!(
        moon_stability(&sys, "Venus", 30.0),
        Ok(MoonStability::Stable)
    );
}

#[test]
fn planet_checks_need_a_positive_span() {
    // A zero span used to pass: a stable report, a zero drift and a unit a-scale with nothing
    // integrated.
    fn rejected<T: core::fmt::Debug>(what: &str, span_yr: f64, res: AstroResult<T>) {
        match res {
            Err(AstroError::Invalid(e)) => assert_eq!(e.field, "span_yr", "{what}, {span_yr}"),
            other => panic!("{what}, {span_yr}: {other:?}"),
        }
    }
    let sys = solar_system();
    for span_yr in [0.0, -100.0, f64::NAN, f64::INFINITY] {
        let c = CalibOpts {
            iterations: 1,
            span_yr,
            frames: 2,
        };
        rejected(
            "planet_stability",
            span_yr,
            planet_stability(&sys, span_yr, 2),
        );
        rejected(
            "verify_planets",
            span_yr,
            verify_planets(0..0, 1, span_yr, 2),
        );
        rejected(
            "compare_secular",
            span_yr,
            compare_secular(&sys, span_yr, 16),
        );
        rejected(
            "mean_longitude_drift",
            span_yr,
            mean_longitude_drift(&sys, &c, &BTreeMap::new()),
        );
        rejected(
            "calibrate_mean_motions",
            span_yr,
            calibrate_mean_motions(&sys, &c),
        );
        rejected(
            "calibrate_and_apply",
            span_yr,
            calibrate_and_apply(&sys, &c),
        );
    }
    // Positive, but its square underflows to 0: the fit has no slope.
    let tiny = CalibOpts {
        iterations: 1,
        span_yr: 1e-170,
        frames: 2,
    };
    rejected(
        "mean_longitude_drift",
        tiny.span_yr,
        mean_longitude_drift(&sys, &tiny, &BTreeMap::new()),
    );
}

#[test]
fn dormand_prince_reaches_the_end_time_or_fails() {
    let grow = |_: f64, y: &[f64]| vec![y[0]];
    let (y, _) = dormand_prince(&grow, 0.0, &[1.0], 1.0, 1e-10, 1e-3).unwrap();
    assert!((y[0] - math::exp(1.0)).abs() < 1e-8, "{}", y[0]);
    // The step limit runs out before t1.
    assert_eq!(
        dormand_prince_limited(&grow, 0.0, &[1.0], 1.0, 1e-10, 1e-3, 3),
        Err(DP_STEP_LIMIT)
    );
    // y = 1 / (1 - t) has no value at t = 2: the step underflows, long before the step limit.
    assert_eq!(
        dormand_prince(&|_, y| vec![y[0] * y[0]], 0.0, &[1.0], 2.0, 1e-10, 1e-3),
        Err(DP_UNDERFLOW)
    );
    // No derivative after t = 0.5.
    assert_eq!(
        dormand_prince(
            &|t, _| vec![if t > 0.5 { f64::NAN } else { 1.0 }],
            0.0,
            &[0.0],
            1.0,
            1e-10,
            0.1
        ),
        Err(DP_UNDERFLOW)
    );
    // A first step below the resolution of t still advances.
    let (y, _) = dormand_prince(&|_, _| vec![1.0], 1e9, &[0.0], 1e9 + 1.0, 1e-10, 1e-12).unwrap();
    assert!((y[0] - 1.0).abs() < 1e-5, "{}", y[0]);
}

#[test]
fn dormand_prince_retries_a_non_finite_trial_step() {
    // The first trial steps overshoot to y < 0, where the derivative is NaN.
    let f = |_: f64, y: &[f64]| vec![if y[0] < 0.0 { f64::NAN } else { -50.0 * y[0] }];
    let (y, _) = dormand_prince(&f, 0.0, &[1.0], 0.2, 1e-10, 1.0).unwrap();
    assert!((y[0] - math::exp(-10.0)).abs() < 1e-8, "{}", y[0]);
}

#[test]
fn windowed_dft_finds_the_dominant_mode() {
    use crate::util::Complex;
    let a = super::super::consts::ARCSEC;
    let times: Vec<f64> = (0..2000).map(|i| 200_000.0 * i as f64 / 1999.0).collect();
    let z: Vec<Complex> = times
        .iter()
        .map(|&t| {
            Complex::from_polar(0.044, 4.3 * a * t + 0.3)
                + Complex::from_polar(0.016, 28.2 * a * t + 1.0)
        })
        .collect();
    let g = windowed_dft_peak(&times, &z, -60.0, 60.0, 0.5);
    assert!((g - 4.3).abs() < 0.3, "{g}");
    let z2: Vec<Complex> = times
        .iter()
        .map(|&t| {
            Complex::from_polar(0.015, 4.3 * a * t) + Complex::from_polar(0.048, 28.2 * a * t)
        })
        .collect();
    assert!((windowed_dft_peak(&times, &z2, -60.0, 60.0, 0.5) - 28.2).abs() < 0.5);
}

#[test]
fn giants_g5_g6_nbody_against_secular() {
    let sys = solar_system()
        .subsystem(&["Jupiter", "Saturn", "Uranus", "Neptune"])
        .unwrap();
    let rows = compare_secular(&sys, 200_000.0, 2000).unwrap();
    let get = |n: &str| rows.iter().find(|r| r.name == n).unwrap().clone();
    let (j, s) = (get("Jupiter"), get("Saturn"));
    eprintln!("{rows:#?}");
    // La2004: g5 = 4.257 "/yr, g6 = 28.245 "/yr (dominant in Jupiter and Saturn respectively).
    assert!(
        (j.g_nbody_arcsec - 4.26).abs() < 1.0,
        "g5 N-body {}",
        j.g_nbody_arcsec
    );
    assert!(
        (s.g_nbody_arcsec - 28.2).abs() < 3.0,
        "g6 N-body {}",
        s.g_nbody_arcsec
    );
    // Raw Laplace-Lagrange underestimates g6 (near 5:2 resonance) but is within 25 %.
    assert!(
        (s.g_model_arcsec / s.g_nbody_arcsec - 1.0).abs() < 0.25,
        "{} vs {}",
        s.g_model_arcsec,
        s.g_nbody_arcsec
    );
    assert!((j.g_model_arcsec - j.g_nbody_arcsec).abs() < 1.5);
    // e ranges overlap and Jupiter's e stays in its known band.
    for r in [&j, &s] {
        assert!(
            r.e_range_nbody.0 < r.e_range_model.1 && r.e_range_model.0 < r.e_range_nbody.1,
            "{r:?}"
        );
    }
    assert!(
        j.e_range_nbody.0 > 0.02 && j.e_range_nbody.1 < 0.07,
        "{:?}",
        j.e_range_nbody
    );
}

#[test]
fn verify_moons_over_200_seeds() {
    let census = verify_moons(0..200, 300.0).unwrap();
    eprintln!(
        "two-moon systems {} unstable {:?}",
        census.systems.len(),
        census.unstable
    );
    assert!(!census.systems.is_empty());
    assert!(census.unstable.is_empty(), "{:?}", census.unstable);
    // With the star's tide only the outermost-cap moons may leave the osculating band.
    for (seed, _) in &census.unstable_with_star {
        let sys = crate::orbits::gen::generate_world_system(we_core::id::WorldSeed(*seed)).unwrap();
        let p = sys.planet(&sys.home).unwrap();
        let hill = p.a_au
            * super::super::consts::AU_KM
            * math::cbrt(p.mass_kg / (3.0 * sys.star.mass_msun * super::super::consts::MSUN_KG));
        let outer = sys
            .moons
            .iter()
            .filter(|m| m.parent == sys.home)
            .map(|m| m.a_km / hill)
            .fold(0.0, f64::max);
        assert!(outer > 0.35, "seed {seed}: outer moon at {outer} R_H");
    }
    assert!(
        census.unstable_with_star.len() * 4 <= census.systems.len(),
        "{:?}",
        census.unstable_with_star
    );
}

#[test]
fn verify_planets_top_secular_bounds() {
    let rows = verify_planets(0..200, 2, 3000.0, 30).unwrap();
    eprintln!("{rows:?}");
    assert_eq!(rows.len(), 2);
    assert!(rows[0].secular_e_bound >= rows[1].secular_e_bound);
    for r in &rows {
        assert_eq!(r.report.crossing_frames, 0, "{r:?}");
        assert!(r.report.energy_error < 1e-4, "{r:?}");
    }
}

/// Full-scale port of `verify_stability planets` (top 4 of 200 seeds, 200 kyr, 40 frames).
/// Tens of millions of Wisdom-Holman steps; not part of the default run, but of `scripts/check.sh`.
#[test]
#[ignore = "slow (over a minute); run with: cargo test --release -p we-astro --features nbody verify_planets_full_spec -- --ignored"]
fn verify_planets_full_spec() {
    for r in verify_planets(0..200, 4, 200_000.0, 40).unwrap() {
        assert_eq!(r.report.crossing_frames, 0, "{r:?}");
    }
}

#[test]
fn calibration_is_fed_back_into_the_model() {
    let sys = crate::orbits::gen::generate_world_system(we_core::id::WorldSeed(5)).unwrap();
    let c = CalibOpts {
        iterations: 2,
        span_yr: 400.0,
        frames: 20,
    };
    let before = mean_longitude_drift(&sys, &c, &BTreeMap::new()).unwrap();
    let mut flat = sys.clone();
    for x in flat.secular.dn_rad_yr.iter_mut() {
        *x = 0.0;
    }
    let without = mean_longitude_drift(&flat, &c, &BTreeMap::new()).unwrap();
    let cal = calibrate_and_apply(&sys, &c).unwrap();
    let after = mean_longitude_drift(&cal, &c, &BTreeMap::new()).unwrap();
    eprintln!("without dn {without:?}\nwith dn {before:?}\ncalibrated {after:?}");
    // The analytic secular d(epsilon)/dt (p2 7.12) already removes part of the drift in total.
    let sum = |m: &BTreeMap<String, f64>| m.values().map(|x| x.abs()).sum::<f64>();
    assert!(
        sum(&before) < sum(&without),
        "{} vs {}",
        sum(&before),
        sum(&without)
    );
    let worst = before.values().fold(0.0_f64, |m, x| m.max(x.abs()));
    let worst_after = after.values().fold(0.0_f64, |m, x| m.max(x.abs()));
    assert!(
        worst_after < 0.3 * worst.max(1e-9),
        "{worst} -> {worst_after}"
    );
    assert_eq!(calibrate_and_apply(&sys, &c).unwrap(), cal, "deterministic");
}

#[test]
fn ephemeris_interpolates() {
    let sys = solar_system();
    let eph = NBodyEphemeris::build(&sys, 0.0, 2.0, 0.01).unwrap();
    let s = eph.state("Earth", 1.005).unwrap();
    let a = sys.state("Earth", 1.005).unwrap();
    assert!(v3::norm(v3::sub(s.r, a.r)) < 2e-3, "{:?} {:?}", s.r, a.r);
    assert!(eph.state("Earth", 3.0).is_err());
    // A NaN time is not outside the span by comparison; it used to give a NaN state.
    assert!(
        matches!(eph.state("Earth", f64::NAN), Err(AstroError::Invalid(e)) if e.field == "t_yr")
    );
}

#[test]
fn ephemeris_checks_its_span() {
    let sys = solar_system();
    for (field, t0, t1, step) in [
        ("t0", f64::NAN, 1.0, 0.01),
        ("t0", f64::NEG_INFINITY, 1.0, 0.01),
        ("t1", 0.0, f64::NAN, 0.01),
        // Used to panic with a capacity overflow.
        ("t1", 0.0, f64::INFINITY, 0.01),
        ("t1", 0.0, -1.0, 0.01),
        ("step_yr", 0.0, 1.0, 0.0),
    ] {
        match NBodyEphemeris::build(&sys, t0, t1, step).map(|e| e.result) {
            Err(AstroError::Invalid(e)) => assert_eq!(e.field, field, "{t0}..{t1} by {step}"),
            other => panic!("{t0}..{t1} by {step}: {other:?}"),
        }
    }
    // Too many frames, also when their number or the span overflows.
    for (t0, t1, step) in [
        (0.0, 2.0, 1e-300),
        (0.0, 2.0, f64::MIN_POSITIVE),
        (-f64::MAX, f64::MAX, 0.01),
    ] {
        assert_eq!(
            NBodyEphemeris::build(&sys, t0, t1, step).map(|e| e.result),
            Err(EPHEMERIS_STEP_LIMIT),
            "{t0}..{t1} by {step}"
        );
    }
    // An empty span is one frame, and steps below the resolution of t give no equal frames:
    // both used to interpolate over an interval of length 0 and return NaN. On [0, 0.208] the
    // last frame used to be an ulp before t1, so that the state at t1 was an error.
    for (t0, t1, step) in [
        (0.0, 0.0, 0.01),
        (1e6, 1e6 + 1e-9, 1e-11),
        (0.0, 0.208, 0.01),
    ] {
        let eph = NBodyEphemeris::build(&sys, t0, t1, step).unwrap();
        assert_eq!(
            eph.result.frames.last().map(|f| f.t_yr),
            Some(t1),
            "{t0}..{t1}"
        );
        assert!(
            eph.result.frames.windows(2).all(|w| w[0].t_yr < w[1].t_yr),
            "{t0}..{t1}"
        );
        let (s, a) = (
            eph.state("Earth", t1).unwrap(),
            sys.state("Earth", t1).unwrap(),
        );
        assert!(s.r.iter().chain(&s.v).all(|x| x.is_finite()), "{s:?}");
        assert!(v3::norm(v3::sub(s.r, a.r)) < 2e-3, "{:?} {:?}", s.r, a.r);
    }
    assert_eq!(
        NBodyEphemeris::build(&sys, 0.0, 0.0, 0.01)
            .unwrap()
            .result
            .frames
            .len(),
        1
    );
}
