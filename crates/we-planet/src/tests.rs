//! Crate tests: ported reference vectors (s03 6.1), property tests (6.2), regressions (6.3),
//! channel tests live in channel.rs, grid tests in grid.rs, additional invariants (6.6) and tests of
//! the [NEW] mechanics. Reference vectors that the C4 year change touches are converted.

use crate::consts::{G_E, PY_YEAR_S, YEAR_S};
use crate::grid::{dot, unit};
use crate::*;
use std::sync::OnceLock;
use we_core::id::CellId;
use we_core::math;

fn rel(a: f64, b: f64) -> f64 {
    if b == 0.0 {
        a.abs()
    } else {
        ((a - b) / b).abs()
    }
}

macro_rules! close {
    ($a:expr, $b:expr) => {
        close!($a, $b, 1e-9)
    };
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!(
            rel(a, b) <= $tol,
            "{} = {} expected {} (rel {})",
            stringify!($a),
            a,
            b,
            rel(a, b)
        );
    }};
}

fn earth_planet() -> &'static Planet {
    static P: OnceLock<Planet> = OnceLock::new();
    P.get_or_init(|| generate(1, 0, &earth()).unwrap())
}

fn earth_planets() -> &'static [Planet] {
    static P: OnceLock<Vec<Planet>> = OnceLock::new();
    P.get_or_init(|| (1..=3).map(|s| generate(s, 0, &earth()).unwrap()).collect())
}

fn venus() -> PlanetOverrides {
    PlanetOverrides {
        star_mass: Some(1.0),
        age_gyr: Some(4.57),
        feh: Some(0.0),
        a_au: Some(0.723),
        eccentricity: Some(0.007),
        mass: Some(0.815),
        cmf: Some(0.30),
        water_fraction: Some(2e-4),
        rotation_h: Some(5832.0),
        obliquity: Some(3.0),
        moons: Some(vec![]),
        tectonics: Some(false),
        rad_factor: Some(1.0),
        n2_factor: Some(1.0),
        co2_factor: Some(1.0),
        ..Default::default()
    }
}

fn mars() -> PlanetOverrides {
    PlanetOverrides {
        star_mass: Some(1.0),
        age_gyr: Some(4.57),
        feh: Some(0.0),
        a_au: Some(1.524),
        eccentricity: Some(0.093),
        mass: Some(0.107),
        cmf: Some(0.24),
        water_fraction: Some(2e-5),
        rotation_h: Some(24.6),
        obliquity: Some(25.2),
        moons: Some(vec![]),
        tectonics: Some(false),
        rad_factor: Some(1.0),
        n2_factor: Some(1.0),
        co2_factor: Some(1.0),
        ..Default::default()
    }
}

// ------------------------------------------------------------------ 6.1 reference vectors

#[test]
fn earth_preset_reference_vector() {
    let f = describe(1, 0, &earth()).unwrap();
    let s = &f.star;
    close!(s.luminosity_sun, 1.0);
    close!(s.radius_sun, 1.0);
    close!(s.teff_k, 5772.0);
    assert_eq!(s.spectral_class, SpectralClass::G);
    close!(s.main_sequence_gyr, 10.0);
    close!(s.hz_inner_au, 0.950443247520335);
    close!(s.hz_outer_au, 1.6760038078849773);
    close!(s.frost_line_au, 2.7);
    assert_eq!((s.companion_mass_sun, s.pull_sun()), (0.0, 1.0));
    let b = &f.body;
    close!(b.radius_earth, 1.00186520125);
    close!(b.radius_km, 6382.883197163751);
    close!(b.area_km2, 511968992.1928666);
    close!(b.density_kg_m3, 5482.523453519417);
    close!(b.gravity_ms2, 9.78300345742952);
    close!(b.gravity_g, 0.9972480588613171 * G_E / we_core::units::G0);
    close!(b.escape_kms, 11.175309247284549);
    close!(b.year_days, 365.25);
    close!(b.solar_day_h.unwrap(), 23.99952642773459);
    assert!(!b.tidally_locked);
    // C4: lock time is per Julian year now; the Python value used 3.156e7 s
    close!(b.lock_time_gyr, 82.60368405324432 * PY_YEAR_S / YEAR_S);
    assert_eq!(b.moons.len(), 1);
    close!(b.moons[0].distance_km, 384887.85678897414);
    close!(b.moons[0].period_days, 27.33756450207358);
    close!(b.moons[0].tide_m, 0.3580717610593297);
    close!(b.tide_range_m, 1.0463744827383117);
    close!(b.flux_earth, 1.0001394741741425);
    let i = &f.interior;
    close!(i.core_radius_fraction, 0.5472842040475863);
    close!(i.radiogenic_tw, 19.870003090905573);
    close!(i.heat_tw, 45.70100710908282);
    close!(i.heat_flow_w_m2, 0.0892651855991047);
    assert!(i.plate_tectonics && i.dynamo);
    close!(i.magnetic_field_ut, 31.487882745869666);
    assert_eq!(i.volcanism, Volcanism::Moderate);
    close!(i.volcanism_index, 1.0260366160816634);
    for (k, v) in [
        (Oxide::SiO2, 0.5941),
        (Oxide::Al2O3, 0.1584),
        (Oxide::CaO, 0.0644),
        (Oxide::FeO, 0.0693),
        (Oxide::MgO, 0.0446),
        (Oxide::Na2O, 0.0297),
        (Oxide::K2O, 0.0248),
        (Oxide::Other, 0.0149),
    ] {
        assert_eq!(i.crust.get(k), v, "{k:?}");
    }
    let a = &f.atmosphere;
    close!(a.atmosphere_retention, 0.9868165737031291);
    close!(a.partial(Gas::N2), 0.7654863253375133);
    close!(a.partial(Gas::O2), 0.2095);
    close!(a.partial(Gas::Ar), 0.009268927154749187);
    // The sea binds carbon by its lime and its acid now, not by a half-full rule, so the gas over it is less by 4e-5 of itself, and
    // vapour, pressure and heat follow.
    close!(a.partial(Gas::CO2), 0.0002878024226261132, 1e-7);
    close!(a.partial(Gas::H2O), 0.015952798036093483, 1e-7);
    close!(a.partial(Gas::CH4), 1.7e-6);
    close!(a.pressure_bar, 1.000497552950982, 1e-8);
    close!(a.albedo, 0.3);
    close!(a.optical_depth, 0.815317253112071, 1e-7);
    close!(a.t_equilibrium_k, 254.84185886704432);
    close!(a.t_surface_k, 287.10069821216166, 1e-8);
    close!(a.t_boil_k, 372.78974140655885, 1e-8);
    assert_eq!(a.water_state, WaterState::Liquid);
    close!(a.surface_water_km3, 1373129007.878462);
    assert!(a.life && a.photosynthesis && a.land_plants);
}

#[test]
fn venus_like_reference_vector() {
    let f = describe(3, 0, &venus()).unwrap();
    let b = &f.body;
    close!(b.gravity_g, 0.8983726278255919 * G_E / we_core::units::G0);
    close!(b.flux_earth, 1.9130840280535648);
    assert!(!b.tidally_locked);
    close!(b.lock_time_gyr, 0.0458593753484478 * PY_YEAR_S / YEAR_S);
    close!(b.solar_day_h.unwrap(), 70946.59641329326);
    let i = &f.interior;
    close!(i.heat_flow_w_m2, 0.08339301793897454);
    assert!(!i.dynamo);
    assert_eq!(i.volcanism, Volcanism::Low);
    close!(i.volcanism_index, 0.3839288498562469);
    let a = &f.atmosphere;
    close!(a.atmosphere_retention, 0.8743648161861642);
    close!(a.partial(Gas::CO2), 97.93303773007852, 1e-7);
    close!(a.partial(Gas::N2), 0.5504277216176099);
    close!(a.partial(Gas::Ar), 0.006664879942014256);
    close!(a.partial(Gas::H2O), 0.0003939595062397984, 1e-6);
    close!(a.pressure_bar, 98.49052429114438, 1e-8);
    close!(a.albedo, 0.6999973602057428);
    close!(a.optical_depth, 130.68324665606812, 1e-8);
    close!(a.t_surface_k, 764.9240634124726, 1e-7);
    close!(a.t_boil_k, 573.3808279717706, 1e-8);
    assert_eq!(a.water_state, WaterState::Steam);
    assert_eq!(a.surface_water_km3, 0.0);
    assert!(!a.life);
}

#[test]
fn mars_like_reference_vector() {
    let f = describe(4, 0, &mars()).unwrap();
    let b = &f.body;
    close!(b.radius_earth, 0.5573210683901034);
    close!(b.gravity_g, 0.34482174042060737 * G_E / we_core::units::G0);
    close!(b.escape_kms, 4.901210489667437);
    close!(b.flux_earth, 0.43243052355527634);
    let a = &f.atmosphere;
    close!(a.atmosphere_retention, 5.536416447993821e-5, 1e-6);
    close!(a.pressure_bar, 0.005248684954201476, 1e-7);
    close!(a.partial(Gas::CO2), 0.005243488109673859, 1e-7);
    close!(a.albedo, 0.21421015526481438, 1e-8);
    close!(a.t_surface_k, 208.4077971521765, 1e-8);
    close!(a.t_boil_k, 273.16, 1e-8);
    assert_eq!(a.water_state, WaterState::None);
}

#[test]
fn thermodynamic_helpers() {
    close!(boiling_k(0.005), 273.16);
    close!(boiling_k(0.01), 275.92095225942353);
    close!(boiling_k(0.1), 317.1177616548102);
    close!(boiling_k(1.01325), 373.15);
    close!(boiling_k(10.0), 452.12959433632835);
    close!(boiling_k(100.0), 574.4051319096703);
    close!(boiling_k(300.0), 647.0);
    close!(es_bar(250.0), 0.0015917706301243574);
    close!(es_bar(273.15), 0.008354335379914144);
    close!(es_bar(288.0), 0.021030390027421013);
    close!(es_bar(500.0), 28.16792319730711);
}

// ------------------------------------------------------------------ 6.2 property tests

#[test]
fn earth_preset_properties() {
    let p = earth_planet();
    let c = p.card();
    let (b, s, a, i) = (&c.body, &c.star, &c.atmosphere, &c.interior);
    assert!((b.radius_earth - 1.0).abs() <= 0.02);
    assert!((b.gravity_ms2 - 9.8).abs() <= 0.3);
    assert!((b.density_kg_m3 - 5510.0).abs() <= 200.0);
    assert!((b.area_km2 / 5.1e8 - 1.0).abs() <= 0.04);
    assert!((b.year_days - 365.25).abs() <= 0.5);
    assert!((b.tide_range_m - 1.05).abs() <= 0.25);
    assert!((s.luminosity_sun - 1.0).abs() <= 0.02);
    assert!((s.teff_k - 5772.0).abs() <= 40.0);
    assert!(s.hz_inner_au < 1.0 && 1.0 < s.hz_outer_au);
    assert!((30.0..=65.0).contains(&i.heat_tw));
    assert!((15.0..=60.0).contains(&i.magnetic_field_ut));
    assert!((a.pressure_bar - 1.0).abs() <= 0.08);
    assert!((a.t_surface_k - 288.0).abs() <= 6.0);
    assert!((a.t_equilibrium_k - 255.0).abs() <= 6.0);
    assert!((a.fractions[&Gas::O2] - 0.21).abs() <= 0.02);
    assert!((a.fractions[&Gas::N2] - 0.77).abs() <= 0.03);
    assert!(
        (0.55..=0.82).contains(&c.surface.sea_fraction),
        "{}",
        c.surface.sea_fraction
    );
    assert!(c.surface.n_rivers > 5);
    assert!(c.surface.t_min_c < -10.0);
    assert!(c.surface.t_max_c > 20.0);
    assert_eq!(c.world_type, WorldType::Terran);
    assert_eq!(p.validate(), vec![]);
}

#[test]
fn other_worlds_validate() {
    let v = generate(
        3,
        0,
        &PlanetOverrides {
            subdiv: Some(4),
            ..venus()
        },
    )
    .unwrap();
    let a = &v.atmosphere;
    assert!((550.0..=850.0).contains(&a.t_surface_k));
    assert!((20.0..=200.0).contains(&a.pressure_bar));
    assert!(!v.columns.sea.as_slice().contains(&true));
    assert_eq!(a.partial(Gas::O2), 0.0);
    assert!(!v.interior.dynamo);
    assert_eq!(v.validate(), vec![]);
    assert_eq!(v.card().world_type, WorldType::Hothouse);

    let m = generate(
        4,
        0,
        &PlanetOverrides {
            subdiv: Some(4),
            ..mars()
        },
    )
    .unwrap();
    assert!(
        (0.002..0.02).contains(&m.atmosphere.pressure_bar),
        "Mars has 0.006 bar"
    );
    assert!(m.atmosphere.t_surface_k < 250.0);
    assert!(m.body.gravity_g < 0.5);
    assert_eq!(m.validate(), vec![]);

    // the Earth's moon cannot orbit inside the 0.5 AU Hill sphere: with the 7.7 fix that is an error,
    // so the moon is removed for this case
    assert!(matches!(
        describe(
            5,
            0,
            &PlanetOverrides {
                a_au: Some(0.5),
                ..earth()
            }
        ),
        Err(PlanetError::ImpossibleMoon { .. })
    ));
    let close_in = generate(
        5,
        0,
        &PlanetOverrides {
            a_au: Some(0.5),
            subdiv: Some(4),
            moons: Some(vec![]),
            ..earth()
        },
    )
    .unwrap();
    assert!(!close_in.columns.sea.as_slice().contains(&true));
    assert_eq!(close_in.atmosphere.partial(Gas::O2), 0.0);
    assert_eq!(close_in.validate(), vec![]);
}

#[test]
fn earth_has_lakes_and_one_sea() {
    let total: usize = earth_planets().iter().map(|p| p.lakes().len()).sum();
    assert!(total > 0);
    for p in earth_planets() {
        // A basin that the sea ran over into stands at the one level of the sea, also when that level falls below the sill
        // between them; so there may be a second sea, but one is the ocean.
        let all: usize = p.seas().iter().map(|s| s.cells.len()).sum();
        let most = p.seas().iter().map(|s| s.cells.len()).max().unwrap();
        assert!(most as f64 > 0.95 * all as f64, "{most} of {all}");
        assert_eq!(p.validate(), vec![]);
    }
}

#[test]
fn determinism_and_seed_sensitivity() {
    let ov = PlanetOverrides::earth_at(3);
    let a = generate(11, 2, &ov).unwrap();
    let b = generate(11, 2, &ov).unwrap();
    assert_eq!(a.fingerprint(), b.fingerprint());
    assert_eq!(a.to_full_bytes().unwrap(), b.to_full_bytes().unwrap());
    let c = generate(12, 2, &ov).unwrap();
    assert_ne!(a.fingerprint(), c.fingerprint());
    let d = generate(11, 3, &ov).unwrap();
    assert_ne!(a.fingerprint(), d.fingerprint());
}

#[test]
fn unknown_and_bad_overrides_are_errors() {
    let bad = serde_json::json!({"mass": 1.0, "zzz": 2, "aaa": 1});
    assert_eq!(
        PlanetOverrides::from_json(&bad),
        Err(PlanetError::UnknownKey(vec!["aaa".into(), "zzz".into()]))
    );
    for v in [
        serde_json::json!({"n_plates": 200}),
        serde_json::json!({"n_plates": 0}),
        serde_json::json!({"mass": 0}),
        serde_json::json!({"mass": -1}),
        serde_json::json!({"a_au": 0}),
        serde_json::json!({"a_au": 0.005}),
        serde_json::json!({"eccentricity": 1}),
        serde_json::json!({"star_mass": 0}),
        serde_json::json!({"rotation_h": 0}),
        serde_json::json!({"moons": [{"mass_ratio": 0.01}]}),
        serde_json::json!({"moons": [{"mass_ratio": 0.01, "dist_r": 30, "x": 1}]}),
        serde_json::json!({"tectonics": 1}),
        serde_json::json!({"mass": true}),
        serde_json::json!({"n_plates": 3.5}),
        serde_json::json!({"subdiv": 8}),
    ] {
        assert!(PlanetOverrides::from_json(&v).is_err(), "{v}");
    }
    for x in [f64::NAN, f64::INFINITY] {
        let ov = PlanetOverrides {
            mass: Some(x),
            ..Default::default()
        };
        assert!(generate(1, 0, &ov).is_err());
        let ov = PlanetOverrides {
            a_au: Some(x),
            ..Default::default()
        };
        assert!(describe(1, 0, &ov).is_err());
    }
    let ok = PlanetOverrides::from_json(&serde_json::to_value(earth()).unwrap()).unwrap();
    assert_eq!(ok, earth());
    // typed JSON rejects unknown fields too
    assert!(serde_json::from_str::<PlanetOverrides>(r#"{"bogus":1}"#).is_err());
}

#[test]
fn explicit_moon_errors() {
    let close_pair = PlanetOverrides {
        moons: Some(vec![
            MoonSpec {
                mass_ratio: 0.01,
                dist_r: 30.0,
            },
            MoonSpec {
                mass_ratio: 0.01,
                dist_r: 30.2,
            },
        ]),
        ..earth()
    };
    assert_eq!(
        describe(1, 0, &close_pair).unwrap_err(),
        PlanetError::UnstableMoons
    );
    // [NEW] 7.7: an explicit moon inside the Roche limit is an error, not silently dropped
    let inside = PlanetOverrides {
        moons: Some(vec![MoonSpec {
            mass_ratio: 0.01,
            dist_r: 1.5,
        }]),
        ..earth()
    };
    assert!(matches!(
        describe(1, 0, &inside),
        Err(PlanetError::ImpossibleMoon { .. })
    ));
    let outside = PlanetOverrides {
        moons: Some(vec![MoonSpec {
            mass_ratio: 0.01,
            dist_r: 9000.0,
        }]),
        ..earth()
    };
    assert!(matches!(
        describe(1, 0, &outside),
        Err(PlanetError::ImpossibleMoon { .. })
    ));
    // different explicit moons -> different fingerprint
    let a = generate(1, 0, &PlanetOverrides::earth_at(2)).unwrap();
    let b = generate(
        1,
        0,
        &PlanetOverrides {
            moons: Some(vec![MoonSpec {
                mass_ratio: 0.0123,
                dist_r: 50.0,
            }]),
            ..PlanetOverrides::earth_at(2)
        },
    )
    .unwrap();
    assert_ne!(a.fingerprint(), b.fingerprint());
}

#[test]
fn recipe_and_full_round_trip() {
    let p = generate(7, 3, &PlanetOverrides::earth_at(4)).unwrap();
    let r = p.to_recipe();
    let json = serde_json::to_string(&r).unwrap();
    let r2: Recipe = serde_json::from_str(&json).unwrap();
    let q = Planet::from_recipe(&r2).unwrap();
    assert_eq!(q.fingerprint(), p.fingerprint());
    let bytes = p.to_full_bytes().unwrap();
    let f = Planet::from_full_bytes(&bytes).unwrap();
    assert_eq!(f.fingerprint(), p.fingerprint());
    assert_eq!(f.to_full_bytes().unwrap(), bytes);
    let rp = p.refine(10.0, 20.0, RefineLevel::City, 5).unwrap();
    assert_eq!(rp, q.refine(10.0, 20.0, RefineLevel::City, 5).unwrap());
    assert_eq!(rp, f.refine(10.0, 20.0, RefineLevel::City, 5).unwrap());
    // a wrong fingerprint in a recipe is detected
    let mut bad = r.clone();
    bad.overrides.n2_factor = Some(1.1);
    assert_eq!(
        Planet::from_recipe(&bad).unwrap_err(),
        PlanetError::FingerprintMismatch
    );
    let mut old = r;
    old.version = 2;
    assert!(matches!(
        Planet::from_recipe(&old),
        Err(PlanetError::VersionMismatch { .. })
    ));
}

#[test]
fn tampering_is_detected() {
    let p = generate(7, 3, &PlanetOverrides::earth_at(3)).unwrap();
    let base: serde_json::Value = serde_json::from_slice(&p.to_full_bytes().unwrap()).unwrap();
    type Edit = Box<dyn Fn(&mut serde_json::Value)>;
    let edits: Vec<Edit> = vec![
        Box::new(|v| v["planet"]["columns"]["elev_m"][5] = serde_json::json!(12345.6)),
        Box::new(|v| v["planet"]["star"]["mass_sun"] = serde_json::json!(1.01)),
        Box::new(|v| v["planet"]["atmosphere"]["pressure_bar"] = serde_json::json!(2.0)),
        Box::new(|v| v["planet"]["columns"]["res"][0][3] = serde_json::json!(0.999)),
    ];
    for e in edits {
        let mut v = base.clone();
        e(&mut v);
        let bytes = serde_json::to_vec(&v).unwrap();
        assert_eq!(
            Planet::from_full_bytes(&bytes).unwrap_err(),
            PlanetError::FingerprintMismatch
        );
    }
    // the untouched document loads through plain serde_json too
    assert!(Planet::from_full_bytes(&serde_json::to_vec(&base).unwrap()).is_ok());
}

#[test]
fn queries_return_copies_and_views_are_consistent() {
    let p = earth_planet();
    let fp = p.fingerprint();
    let mut card = p.card();
    card.surface.n_rivers = 0;
    let mut cell = p.cell(17).unwrap();
    cell.elev_m = 1e6;
    assert_eq!(p.fingerprint(), fp);
    assert_ne!(p.card().surface.n_rivers, 0);
    let v = p.cell(17).unwrap();
    assert_eq!(v.resources, p.resources_at(17).unwrap());
    assert_eq!(v.neighbors.as_slice(), p.neighbors(17));
    assert!(p.cell(u32::MAX).is_err());
    let area: f64 = (0..p.n_cells() as u32)
        .map(|i| p.cell(i).unwrap().area_km2)
        .sum();
    assert!((area / p.body.area_km2 - 1.0).abs() < 1e-9);
}

#[test]
fn partitions_rivers_and_resources() {
    for p in earth_planets() {
        let c = &p.columns;
        let n = p.n_cells();
        let mut seen = vec![0u8; n];
        for s in p.seas() {
            for &x in &s.cells {
                assert!(c.sea[CellId(x)]);
                seen[x as usize] += 1;
            }
        }
        for l in p.continents() {
            for &x in &l.cells {
                assert!(!c.sea[CellId(x)]);
                seen[x as usize] += 1;
            }
        }
        assert!(seen.iter().all(|&k| k == 1));
        for r in p.rivers() {
            let mut cur = r.id;
            for _ in 0..=p.rivers().len() {
                match p.rivers()[cur as usize].end {
                    RiverEnd::Confluence { river } => cur = river,
                    _ => break,
                }
            }
            assert!(
                !matches!(p.rivers()[cur as usize].end, RiverEnd::Confluence { .. }),
                "confluence chain cycles"
            );
            for w in r.course.windows(2) {
                assert!(c.surface_m[CellId(w[1])] <= c.surface_m[CellId(w[0])]);
            }
        }
        for i in 0..n as u32 {
            if c.sea[CellId(i)] {
                assert_eq!(c.res[Resource::FreshWater.index()][CellId(i)], 0.0);
            }
            for k in Resource::ALL {
                assert!((0.0..=1.0).contains(&c.res[k.index()][CellId(i)]));
            }
        }
    }
    let p = earth_planet();
    let max = |r: Resource| {
        p.columns.res[r.index()]
            .as_slice()
            .iter()
            .cloned()
            .fold(0.0, f64::max)
    };
    for r in Resource::ALL {
        assert!(max(r) > 0.0, "the Earth has {r:?}");
    }
    let dead = generate(
        1,
        0,
        &PlanetOverrides {
            photosynthesis: Some(false),
            o2_bar: Some(0.0),
            subdiv: Some(4),
            ..earth()
        },
    )
    .unwrap();
    assert_eq!(dead.atmosphere.partial(Gas::O2), 0.0);
    let maxd = |r: Resource| {
        dead.columns.res[r.index()]
            .as_slice()
            .iter()
            .cloned()
            .fold(0.0, f64::max)
    };
    assert_eq!(maxd(Resource::Coal), 0.0);
    assert_eq!(maxd(Resource::Peat), 0.0);
    assert_eq!(maxd(Resource::FertileSoil), 0.0);
    assert_eq!(dead.validate(), vec![]);
}

#[test]
fn diversity_random_planets_validate() {
    for k in 0..6u64 {
        let p = generate(
            100,
            k,
            &PlanetOverrides {
                subdiv: Some(4),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(p.validate(), vec![], "planet {k}");
    }
}

// ------------------------------------------------------------------ refinement (6.2, 6.3)

fn corners_of(p: &Planet, x: [f64; 3]) -> ([u32; 3], [f64; 3]) {
    let g = p.grid();
    g.barycentric(g.nearest_xyz(x), x)
}

// ------------------------------------------------------------------ proptest

mod props {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

        #[test]
        fn describe_is_deterministic(seed in 0u64..1_000_000, id in 0u64..1000) {
            let ov = PlanetOverrides::default();
            let a = describe(seed, id, &ov).unwrap();
            let b = describe(seed, id, &ov).unwrap();
            prop_assert_eq!(&a, &b);
            let back: FarCard = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
            prop_assert_eq!(&back, &a);
            prop_assert!(a.atmosphere.pressure_bar.is_finite());
            prop_assert!(a.atmosphere.partial_bar.values().all(|&v| v > 0.0));
        }

        #[test]
        fn overrides_round_trip(mass in 0.01f64..20.0, a in 0.01f64..100.0, plates in 1u32..64) {
            let ov = PlanetOverrides { mass: Some(mass), a_au: Some(a), n_plates: Some(plates), ..Default::default() };
            prop_assert!(ov.validate().is_ok());
            let v = serde_json::to_value(&ov).unwrap();
            prop_assert_eq!(PlanetOverrides::from_json(&v).unwrap(), ov.clone());
            let back: PlanetOverrides = serde_json::from_value(v).unwrap();
            prop_assert_eq!(back, ov);
        }
    }
}

mod point_sampling;

mod water_life_and_climate;

mod validation_and_plates;

/// The heat of the currents comes to rest on a coarse net too: where a cell is wide the air spreads little, and what it
/// takes from the water must be weighed with the air it warms.
#[test]
fn a_coarse_net_has_the_climate_of_a_fine_one() {
    for seed in [1, 7, 9, 44] {
        let p = generate(seed, 0, &PlanetOverrides::earth_at(2)).unwrap();
        let cells: Vec<_> = (0..).map_while(|i| p.cell(i).ok()).collect();
        assert_eq!(cells.len(), 162);
        for c in cells.iter().filter(|c| c.elev_m < 1000.0) {
            assert!(
                (-50.0..45.0).contains(&c.t_mean_c),
                "seed {seed}, latitude {}: {} C",
                c.lat,
                c.t_mean_c
            );
        }
    }
}
