use super::*;

fn close(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * b.abs()
}
fn kasting() -> StarParams {
    StarParams {
        hz_model: HzModel::Kasting93,
        ..StarParams::default()
    }
}

#[test]
fn sun_today() {
    let s = star_state_with(1.0, 4.57e9, &kasting()).unwrap();
    assert_eq!(s.stage, Stage::MainSequence);
    assert!(
        close(s.luminosity_lsun, 0.9965, 0.03),
        "{}",
        s.luminosity_lsun
    );
    assert!(close(s.teff_k, 5770.0, 0.02));
    assert!(close(s.radius_rsun, 0.999, 0.01), "{}", s.radius_rsun);
    let hz = s.habitable_zone.clone().unwrap();
    assert!(close(hz.inner_au, 0.9518, 1e-3), "{}", hz.inner_au);
    assert!(close(hz.outer_au, 1.3712, 1e-3), "{}", hz.outer_au);
    assert!(close(hz.stable_yr, 5.47e9, 0.01));
    assert!(hz.long_lived);
    assert_eq!(ms_lifetime(1.0).unwrap(), 1e10);
    let young = star_state(1.0, 4e7 + 1e6, None, Z_SUN, Some(1e37)).unwrap();
    assert!(
        close(young.luminosity_lsun, 0.71, 0.03),
        "{}",
        young.luminosity_lsun
    );
    assert!(close(remnant_of(1.0, Z_SUN).unwrap().mass_msun, 0.57, 0.06));
    // Kopparapu default: inner edge near 0.95-1.0 AU, outer near 1.67 AU for the Sun.
    let k = star_state(1.0, 4.57e9, None, Z_SUN, Some(1e37))
        .unwrap()
        .habitable_zone
        .unwrap();
    assert!(k.inner_au > 0.9 && k.inner_au < 1.05, "{}", k.inner_au);
    assert!(k.outer_au > 1.6 && k.outer_au < 1.75, "{}", k.outer_au);
    assert!(k.optimistic_inner_au < k.inner_au && k.optimistic_outer_au > k.outer_au);
}

#[test]
fn monotone_relations() {
    let mut prev_l = 0.0;
    let mut prev_t = f64::INFINITY;
    for i in 0..301 {
        let m = math::exp(math::ln(0.08) + (math::ln(150.0) - math::ln(0.08)) * i as f64 / 300.0);
        let l = ms_luminosity(m).unwrap();
        let t = ms_lifetime(m).unwrap();
        assert!(l > prev_l && t < prev_t, "m = {m}");
        prev_l = l;
        prev_t = t;
    }
    assert!(close(ms_luminosity(2.06).unwrap(), 25.4, 0.35));
    assert!(close(ms_luminosity(10.0).unwrap(), 4472.1, 1e-4));
    assert!(close(ms_luminosity(55.0).unwrap(), 1.745e6, 1e-3));
    assert!(close(ms_luminosity(100.0).unwrap(), 3.173e6, 1e-3));
    assert!(close(ms_lifetime(0.1).unwrap(), 6e12, 0.01));
    assert!(ms_lifetime(0.12).unwrap() > 1e12);
    assert!(ms_lifetime(20.0).unwrap() < 1.2e7);
}

#[test]
fn compact_objects() {
    assert!(close(chandrasekhar_mass(2.0).unwrap(), 1.4575, 1e-12));
    assert!(close(white_dwarf_radius(0.6).unwrap(), 0.0128, 0.08));
    assert!(close(schwarzschild_radius_km(1.0).unwrap(), 2.953, 1e-3));
    assert!(close(hawking_temperature(1.0).unwrap(), 6.17e-8, 0.005));
    assert!(close(hawking_lifetime_yr(1.0).unwrap(), 2.1e67, 0.02));
    assert!(close(evaporation_start_yr(10.0).unwrap(), 3.588e11, 0.01));
}

#[test]
fn remnants() {
    let r = |m: f64, z: f64| remnant_of(m, z).unwrap();
    assert_eq!(r(0.3, Z_SUN).core, Some(WdCore::Helium));
    assert!(close(r(0.3, Z_SUN).mass_msun, 0.282, 1e-3));
    assert!(close(r(0.6, Z_SUN).mass_msun, 0.4959, 1e-3));
    assert!(close(r(3.0, Z_SUN).mass_msun, 0.745, 1e-3));
    assert!(close(r(7.5, Z_SUN).mass_msun, 1.2931, 1e-3));
    assert_eq!(r(7.5, Z_SUN).core, Some(WdCore::OxygenNeon));
    assert_eq!(r(1.0, Z_SUN).kind, RemnantKind::WhiteDwarf);
    assert!(r(7.9, Z_SUN).mass_msun < CHANDRASEKHAR);
    assert_eq!(r(12.0, Z_SUN).kind, RemnantKind::NeutronStar);
    assert!(close(r(12.0, Z_SUN).mass_msun, 1.29, 1e-9));
    assert!(close(r(24.0, Z_SUN).mass_msun, 1.65, 1e-9));
    assert_eq!(r(35.0, Z_SUN).kind, RemnantKind::BlackHole);
    assert!(close(r(30.0, Z_SUN).mass_msun, 7.5, 1e-12));
    assert!(close(r(50.0, Z_SUN).mass_msun, 12.5, 1e-12));
    assert_eq!(r(100.0, Z_SUN).death, Death::DirectCollapse);
    assert!(close(r(100.0, Z_SUN).mass_msun, 20.0, 1e-12));
    assert_eq!(r(200.0, 1e-4).kind, RemnantKind::None);
    assert_eq!(r(200.0, 1e-4).death, Death::PairInstabilitySupernova);
}

#[test]
fn white_and_black_dwarfs() {
    let wd = star_state(1.0, 1.3e10, None, Z_SUN, Some(1e37)).unwrap();
    assert_eq!(wd.kind, ObjectKind::WhiteDwarf);
    assert!(!wd.is_ordinary_star && !wd.shining_by_fusion);
    assert!(!wd.habitable_zone.unwrap().long_lived);
    let end = death_age(1.0);
    let s = star_state(1.0, end + 1e10, Some(1e9), Z_SUN, Some(1e37)).unwrap();
    assert!(
        s.luminosity_lsun > 1e-6 && s.luminosity_lsun < 1e-3,
        "{}",
        s.luminosity_lsun
    );
    assert!(
        close(s.luminosity_lsun, 3.0e-5, 0.05),
        "{}",
        s.luminosity_lsun
    );
    assert!(close(s.teff_k, 3753.0, 0.02), "{}", s.teff_k);
    assert!(close(s.mass_msun, 0.569, 1e-3));
    let bd = star_state(1.0, 1e30, Some(1e9), Z_SUN, Some(1e37)).unwrap();
    assert_eq!(bd.stage, Stage::BlackDwarf);
    assert!(bd.teff_k > 0.03 && bd.teff_k < 0.12, "{}", bd.teff_k);
    assert_eq!(
        star_state(1.0, 1e41, Some(1e9), Z_SUN, Some(1e37))
            .unwrap()
            .stage,
        Stage::Decayed
    );
    assert_eq!(
        star_state(1.0, 1e41, Some(1e9), Z_SUN, None).unwrap().stage,
        Stage::BlackDwarf
    );
}

#[test]
fn black_holes() {
    let s = black_hole_state(10.0, 1e11, 1e10).unwrap();
    assert_eq!(s.status, BhStatus::Stable);
    assert!(s.evaporation_start_yr > t_now());
    let mid = 0.5 * (s.evaporation_start_yr + s.evaporation_end_yr);
    let m = black_hole_state(10.0, mid, 1e10).unwrap();
    assert!((m.mass_msun - 10.0 * math::cbrt(0.5)).abs() < 1e-6);
    assert_eq!(
        black_hole_state(10.0, 1e72, 1e10).unwrap().status,
        BhStatus::Evaporated
    );
    assert!(black_hole_state(0.0, 1.0, 1.0).is_err());
    let grown = black_hole_state_with(
        10.0,
        2e9,
        1e9,
        Some(Accretion {
            efold_yr: 1e9,
            until_yr: 3e9,
        }),
    )
    .unwrap();
    assert_eq!(grown.status, BhStatus::Growing);
    assert!(close(grown.mass_msun, 10.0 * math::exp(1.0), 1e-9));
}

#[test]
fn default_birth_lets_objects_die() {
    assert_eq!(
        star_state(30.0, 1e100, None, Z_SUN, Some(1e37))
            .unwrap()
            .stage,
        Stage::Evaporated
    );
    assert_eq!(
        star_state(1.0, 1e40, None, Z_SUN, Some(1e37))
            .unwrap()
            .stage,
        Stage::Decayed
    );
    assert!(star_state(1.0, 1e9, Some(-1.0), Z_SUN, Some(1e37)).is_err());
    assert!(star_state(-1.0, 1e9, None, Z_SUN, None).is_err());
    assert!(star_state(f64::NAN, 1e9, None, Z_SUN, None).is_err());
}

#[test]
fn proton_decay_applied_once() {
    for &t in &[1e36, 1e37, 3e37] {
        let s = star_state(1.0, t - 1e9, Some(1e9), Z_SUN, Some(1e37)).unwrap();
        let want = s.mass_msun * M_SUN * C * C / (1e37 * YEAR) / L_SUN;
        assert!(
            close(s.luminosity_lsun, want, 1e-6),
            "{t}: {} vs {want}",
            s.luminosity_lsun
        );
    }
    assert_eq!(
        star_state(0.05, 1e45, Some(1e9), Z_SUN, Some(1e37))
            .unwrap()
            .stage,
        Stage::Decayed
    );
    assert!(
        star_state(0.05, 1e37, Some(1e9), Z_SUN, Some(1e37))
            .unwrap()
            .mass_msun
            < 0.05
    );
    assert_eq!(
        star_state(0.05, 1e37, Some(1e9), Z_SUN, None)
            .unwrap()
            .mass_msun,
        0.05
    );
}

#[test]
fn giant_mass_loss_and_stage_table() {
    let sched = schedule(1.0);
    let rg = sched.iter().find(|s| s.stage == Stage::RedGiant).unwrap();
    let age = rg.age_start + 0.999 * (rg.age_end - rg.age_start);
    let m = star_state(1.0, age, None, Z_SUN, Some(1e37))
        .unwrap()
        .mass_msun;
    assert!(m > 0.7 && m < 0.95, "{m}");
    assert_eq!(
        star_state(1.0, 5e9, None, Z_SUN, Some(1e37))
            .unwrap()
            .mass_msun,
        1.0
    );
    let expect = [
        (Stage::PreMainSequence, 2.25, 5194.8, 1.852, 1.0),
        (Stage::MainSequence, 1.0391, 5794.2, 1.0116, 1.0),
        (Stage::Subgiant, 3.8115, 5050.5, 2.550, 0.99999),
        (Stage::RedGiant, 11.407, 4617.0, 5.279, 0.9725),
        (Stage::CoreHelium, 50.0, 5300.0, 8.387, 0.7366),
        (Stage::AsymptoticGiant, 99.010, 3140.7, 33.61, 0.5941),
        (Stage::PlanetaryNebula, 4552.0, 100000.0, 0.2248, 0.5690),
    ];
    for (stage, l, t, r, mass) in expect {
        let sp = sched.iter().find(|s| s.stage == stage).unwrap();
        let s = star_state(
            1.0,
            0.5 * (sp.age_start + sp.age_end),
            None,
            Z_SUN,
            Some(1e37),
        )
        .unwrap();
        assert_eq!(s.stage, stage);
        assert!(
            close(s.luminosity_lsun, l, 2e-3),
            "{stage:?} L {}",
            s.luminosity_lsun
        );
        assert!(close(s.teff_k, t, 2e-3), "{stage:?} T {}", s.teff_k);
        assert!(
            close(s.radius_rsun, r, 3e-3),
            "{stage:?} R {}",
            s.radius_rsun
        );
        assert!(
            close(s.mass_msun, mass, 2e-3),
            "{stage:?} M {}",
            s.mass_msun
        );
    }
    let ages: Vec<f64> = sched.iter().map(|s| s.age_end).collect();
    assert!(close(ages[6], 1.138002e10, 1e-6), "{}", ages[6]);
}

#[test]
fn remnant_references() {
    let ns = star_state(15.0, death_age(15.0) + 1e6, None, Z_SUN, Some(1e37)).unwrap();
    assert!(close(ns.mass_msun, 1.38, 1e-3));
    assert!(
        close(ns.luminosity_lsun, 2.215e-3, 0.01),
        "{}",
        ns.luminosity_lsun
    );
    assert!(close(ns.teff_k, 3.015e5, 0.01));
    let bh = star_state(30.0, death_age(30.0) + 1e6, None, Z_SUN, Some(1e37)).unwrap();
    let b = bh.black_hole.unwrap();
    assert!(close(bh.mass_msun, 7.5, 1e-9));
    assert!(close(b.schwarzschild_radius_km, 22.15, 1e-3));
    assert!(close(b.hawking_temperature_k.unwrap(), 8.23e-9, 0.005));
    assert!(close(b.evaporation_end_yr, 8.84e69, 0.01));
    let bd = star_state(0.05, 1e9, None, Z_SUN, Some(1e37)).unwrap();
    assert!(close(bd.luminosity_lsun, 5.623e-5, 1e-3));
    assert!(close(bd.teff_k, 1580.6, 1e-3));
    assert_eq!(
        star_state(0.005, 1e9, None, Z_SUN, None).unwrap().kind,
        ObjectKind::Planemo
    );
}

#[test]
fn metallicity_scaling_is_opt_in() {
    let base = star_state(1.0, 4.57e9, None, 0.001, None).unwrap();
    let sun = star_state(1.0, 4.57e9, None, Z_SUN, None).unwrap();
    assert_eq!(base.luminosity_lsun, sun.luminosity_lsun);
    let p = StarParams {
        z: 0.001,
        metallicity_scaling: true,
        proton_lifetime_yr: None,
        ..StarParams::default()
    };
    let poor = star_state_with(1.0, 4.57e9, &p).unwrap();
    assert!(poor.luminosity_lsun > 1.3 * sun.luminosity_lsun);
    assert!(death_age_model(1.0, Model::from_params(&p)) < death_age(1.0));
}

#[test]
fn stage_blending_removes_jumps_but_keeps_stages() {
    let exact = StarParams::default();
    let smooth = StarParams {
        stage_blend_frac: Some(0.05),
        ..StarParams::default()
    };
    for m in [1.0, 2.0, 0.8] {
        let sched = schedule(m);
        for w in sched.windows(2) {
            let b = w[0].age_end;
            // Step off the boundary by a tiny fraction of the shorter adjacent stage, so the
            // step stays well inside the blend window even for the 2e4 yr nebula stage (whose
            // Teff jumps ~30x from the AGB) and for long-lived stars.
            let eps = 1e-7 * (b - w[0].age_start).min(w[1].age_end - b);
            let jump = |p: &StarParams| {
                let lo = star_state_with(m, b - eps, p).unwrap();
                let hi = star_state_with(m, b + eps, p).unwrap();
                assert_ne!(lo.stage, hi.stage);
                (
                    (math::ln(hi.luminosity_lsun / lo.luminosity_lsun)).abs(),
                    (hi.teff_k - lo.teff_k).abs() / lo.teff_k,
                )
            };
            let (dl, dt) = jump(&smooth);
            assert!(
                dl < 1e-3 && dt < 1e-3,
                "m {m} {:?}->{:?}: {dl} {dt}",
                w[0].stage,
                w[1].stage
            );
            // Stage labels are the exact ones.
            for age in [b - eps, b + eps, b + 0.5 * (w[1].age_end - b)] {
                assert_eq!(
                    star_state_with(m, age, &smooth).unwrap().stage,
                    star_state_with(m, age, &exact).unwrap().stage
                );
            }
            // After the window the blended state is the exact one.
            let after = b + 0.06 * (w[1].age_end - b);
            assert_eq!(
                star_state_with(m, after, &smooth).unwrap().luminosity_lsun,
                star_state_with(m, after, &exact).unwrap().luminosity_lsun
            );
        }
    }
    // The helium flash really jumps without blending.
    let rg = schedule(1.0)
        .into_iter()
        .find(|s| s.stage == Stage::RedGiant)
        .unwrap();
    let lo = star_state_with(1.0, rg.age_end * (1.0 - 1e-9), &exact).unwrap();
    let hi = star_state_with(1.0, rg.age_end * (1.0 + 1e-9), &exact).unwrap();
    assert!(lo.luminosity_lsun > 10.0 * hi.luminosity_lsun);
    // Nebula -> white dwarf is continuous in L with blending.
    let end = death_age(1.0);
    let pn = star_state_with(1.0, end * (1.0 - 1e-12), &smooth).unwrap();
    let wd = star_state_with(1.0, end * (1.0 + 1e-12), &smooth).unwrap();
    assert_eq!(wd.stage, Stage::WhiteDwarf);
    assert!(
        (math::ln(wd.luminosity_lsun / pn.luminosity_lsun)).abs() < 1e-2,
        "{} {}",
        pn.luminosity_lsun,
        wd.luminosity_lsun
    );
    assert!(star_state_with(
        1.0,
        1e9,
        &StarParams {
            stage_blend_frac: Some(f64::NAN),
            ..StarParams::default()
        }
    )
    .is_err());
}
