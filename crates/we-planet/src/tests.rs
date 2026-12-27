//! Crate tests: ported reference vectors (s03 6.1), property tests (6.2), regressions (6.3),
//! channel tests live in channel.rs, grid tests in grid.rs, additional invariants (6.6) and tests of
//! the [NEW] mechanics. Reference vectors that the C4 year change touches are converted.

use crate::consts::{PY_YEAR_S, YEAR_S};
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
        assert!(rel(a, b) <= $tol, "{} = {} expected {} (rel {})", stringify!($a), a, b, rel(a, b));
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
        co2_factor: Some(1.5),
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
    close!(s.disk_mass_sun, 0.01);
    let b = &f.body;
    close!(b.radius_earth, 1.00186520125);
    close!(b.radius_km, 6382.883197163751);
    close!(b.area_km2, 511968992.1928666);
    close!(b.density_kg_m3, 5482.523453519417);
    close!(b.gravity_ms2, 9.78300345742952);
    close!(b.gravity_g, 0.9972480588613171);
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
    close!(i.volcanism_index, 1.0260366160816632);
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
    close!(a.atmosphere_retention, 0.9698206746142013);
    close!(a.partial(Gas::N2), 0.7523023875256777);
    close!(a.partial(Gas::O2), 0.2095);
    close!(a.partial(Gas::Ar), 0.009109288823996817);
    close!(a.partial(Gas::CO2), 0.0003103788178809234, 1e-7);
    close!(a.partial(Gas::H2O), 0.016753803557432473, 1e-7);
    close!(a.partial(Gas::CH4), 1.7e-6);
    close!(a.pressure_bar, 0.9879775587249879, 1e-8);
    close!(a.albedo, 0.3);
    close!(a.optical_depth, 0.8393481011704269, 1e-7);
    close!(a.t_equilibrium_k, 254.84185886704432);
    close!(a.t_surface_k, 287.92879085056484, 1e-8);
    close!(a.t_boil_k, 372.432243440397, 1e-8);
    assert_eq!(a.water_state, WaterState::Liquid);
    close!(a.surface_water_km3, 1332106885.8230824);
    assert!(a.life && a.photosynthesis && a.land_plants);
}

#[test]
fn venus_like_reference_vector() {
    let f = describe(3, 0, &venus()).unwrap();
    let b = &f.body;
    close!(b.gravity_g, 0.8983726278255919);
    close!(b.flux_earth, 1.9130840280535648);
    assert!(!b.tidally_locked);
    close!(b.lock_time_gyr, 0.0458593753484478 * PY_YEAR_S / YEAR_S);
    close!(b.solar_day_h.unwrap(), 70946.59641329326);
    let i = &f.interior;
    close!(i.heat_flow_w_m2, 0.08339301793897454);
    assert!(!i.dynamo);
    assert_eq!(i.volcanism, Volcanism::Low);
    close!(i.volcanism_index, 0.3834161744320669);
    let a = &f.atmosphere;
    close!(a.atmosphere_retention, 0.8170048141719877);
    close!(a.partial(Gas::CO2), 59.344455200787394);
    close!(a.partial(Gas::N2), 0.5143186117401575);
    close!(a.partial(Gas::Ar), 0.006227651087626333);
    close!(a.partial(Gas::H2O), 0.0003230460905220824, 1e-6);
    close!(a.pressure_bar, 59.8653245097057, 1e-8);
    close!(a.albedo, 0.7);
    close!(a.optical_depth, 73.29152741035533, 1e-8);
    close!(a.t_surface_k, 663.2559222448617, 1e-7);
    close!(a.t_boil_k, 541.7579861278352, 1e-8);
    assert_eq!(a.water_state, WaterState::Steam);
    assert_eq!(a.surface_water_km3, 0.0);
    assert!(!a.life);
}

#[test]
fn mars_like_reference_vector() {
    let f = describe(4, 0, &mars()).unwrap();
    let b = &f.body;
    close!(b.radius_earth, 0.5573210683901034);
    close!(b.gravity_g, 0.34482174042060737);
    close!(b.escape_kms, 4.901210489667437);
    close!(b.flux_earth, 0.43243052355527634);
    let a = &f.atmosphere;
    close!(a.atmosphere_retention, 2.0460929747630183e-4, 1e-8);
    close!(a.pressure_bar, 0.001478913656424903, 1e-7);
    close!(a.partial(Gas::CO2), 0.0014597076823462266, 1e-7);
    close!(a.albedo, 0.15002711341703445, 1e-8);
    close!(a.t_surface_k, 222.76424014009535, 1e-8);
    close!(a.t_boil_k, 273.16);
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
    assert!((0.55..=0.82).contains(&c.surface.sea_fraction), "{}", c.surface.sea_fraction);
    assert!(c.surface.n_rivers > 5);
    assert!(c.surface.t_min_c < -10.0);
    assert!(c.surface.t_max_c > 20.0);
    assert_eq!(c.world_type, WorldType::Terran);
    assert_eq!(p.validate(), vec![]);
}

#[test]
fn other_worlds_validate() {
    let v = generate(3, 0, &PlanetOverrides { subdiv: Some(4), ..venus() }).unwrap();
    let a = &v.atmosphere;
    assert!((550.0..=850.0).contains(&a.t_surface_k));
    assert!((20.0..=200.0).contains(&a.pressure_bar));
    assert!(!v.columns.sea.as_slice().contains(&true));
    assert_eq!(a.partial(Gas::O2), 0.0);
    assert!(!v.interior.dynamo);
    assert_eq!(v.validate(), vec![]);
    assert_eq!(v.card().world_type, WorldType::Hothouse);

    let m = generate(4, 0, &PlanetOverrides { subdiv: Some(4), ..mars() }).unwrap();
    assert!(m.atmosphere.pressure_bar < 0.2);
    assert!(m.atmosphere.t_surface_k < 250.0);
    assert!(m.body.gravity_g < 0.5);
    assert_eq!(m.validate(), vec![]);

    // the Earth's moon cannot orbit inside the 0.5 AU Hill sphere: with the 7.7 fix that is an error,
    // so the moon is removed for this case
    assert!(matches!(describe(5, 0, &PlanetOverrides { a_au: Some(0.5), ..earth() }), Err(PlanetError::ImpossibleMoon { .. })));
    let close_in = generate(5, 0, &PlanetOverrides { a_au: Some(0.5), subdiv: Some(4), moons: Some(vec![]), ..earth() }).unwrap();
    assert!(!close_in.columns.sea.as_slice().contains(&true));
    assert_eq!(close_in.atmosphere.partial(Gas::O2), 0.0);
    assert_eq!(close_in.validate(), vec![]);
}

#[test]
fn earth_has_lakes_and_one_sea() {
    let total: usize = earth_planets().iter().map(|p| p.lakes().len()).sum();
    assert!(total > 0);
    for p in earth_planets() {
        assert_eq!(p.seas().len(), 1, "exactly one connected sea component");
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
    assert_eq!(PlanetOverrides::from_json(&bad), Err(PlanetError::UnknownKey(vec!["aaa".into(), "zzz".into()])));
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
        let ov = PlanetOverrides { mass: Some(x), ..Default::default() };
        assert!(generate(1, 0, &ov).is_err());
        let ov = PlanetOverrides { a_au: Some(x), ..Default::default() };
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
        moons: Some(vec![MoonSpec { mass_ratio: 0.01, dist_r: 30.0 }, MoonSpec { mass_ratio: 0.01, dist_r: 30.2 }]),
        ..earth()
    };
    assert_eq!(describe(1, 0, &close_pair).unwrap_err(), PlanetError::UnstableMoons);
    // [NEW] 7.7: an explicit moon inside the Roche limit is an error, not silently dropped
    let inside = PlanetOverrides { moons: Some(vec![MoonSpec { mass_ratio: 0.01, dist_r: 1.5 }]), ..earth() };
    assert!(matches!(describe(1, 0, &inside), Err(PlanetError::ImpossibleMoon { .. })));
    let outside = PlanetOverrides { moons: Some(vec![MoonSpec { mass_ratio: 0.01, dist_r: 9000.0 }]), ..earth() };
    assert!(matches!(describe(1, 0, &outside), Err(PlanetError::ImpossibleMoon { .. })));
    // different explicit moons -> different fingerprint
    let a = generate(1, 0, &PlanetOverrides::earth_at(2)).unwrap();
    let b = generate(1, 0, &PlanetOverrides { moons: Some(vec![MoonSpec { mass_ratio: 0.0123, dist_r: 50.0 }]), ..PlanetOverrides::earth_at(2) }).unwrap();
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
    assert_eq!(Planet::from_recipe(&bad).unwrap_err(), PlanetError::FingerprintMismatch);
    let mut old = r;
    old.version = 2;
    assert!(matches!(Planet::from_recipe(&old), Err(PlanetError::VersionMismatch { .. })));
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
        assert_eq!(Planet::from_full_bytes(&bytes).unwrap_err(), PlanetError::FingerprintMismatch);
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
    let area: f64 = (0..p.n_cells() as u32).map(|i| p.cell(i).unwrap().area_km2).sum();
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
            assert!(!matches!(p.rivers()[cur as usize].end, RiverEnd::Confluence { .. }), "confluence chain cycles");
            for w in r.course.windows(2) {
                assert!(c.surface_m[CellId(w[1])] <= c.surface_m[CellId(w[0])]);
            }
        }
        for i in 0..n as u32 {
            if c.sea[CellId(i)] {
                assert_eq!(c.res[Resource::FreshWater.index()][CellId(i)], 0.0);
            }
            for k in 0..9 {
                assert!((0.0..=1.0).contains(&c.res[k][CellId(i)]));
            }
        }
    }
    let p = earth_planet();
    let max = |r: Resource| p.columns.res[r.index()].as_slice().iter().cloned().fold(0.0, f64::max);
    assert!(max(Resource::Coal) > 0.0);
    assert!(max(Resource::Copper) > 0.0);
    let dead = generate(1, 0, &PlanetOverrides { photosynthesis: Some(false), o2_bar: Some(0.0), subdiv: Some(4), ..earth() }).unwrap();
    assert_eq!(dead.atmosphere.partial(Gas::O2), 0.0);
    let maxd = |r: Resource| dead.columns.res[r.index()].as_slice().iter().cloned().fold(0.0, f64::max);
    assert_eq!(maxd(Resource::Coal), 0.0);
    assert_eq!(maxd(Resource::FertileSoil), 0.0);
    assert_eq!(dead.validate(), vec![]);
}

#[test]
fn diversity_random_planets_validate() {
    for k in 0..6u64 {
        let p = generate(100, k, &PlanetOverrides { subdiv: Some(4), ..Default::default() }).unwrap();
        assert_eq!(p.validate(), vec![], "planet {k}");
    }
}

// ------------------------------------------------------------------ refinement (6.2, 6.3)

fn corners_of(p: &Planet, x: [f64; 3]) -> ([u32; 3], [f64; 3]) {
    let g = p.grid();
    g.barycentric(g.nearest_xyz(x), x)
}

#[test]
fn sampling_cell_centres_and_random_points() {
    let p = earth_planet();
    let g = p.grid().clone();
    let c = &p.columns;
    for i in (0..g.n).step_by(37) {
        let (la, lo) = xyz_to_latlon(g.xyz[i]);
        let s = p.sample_xyz(g.xyz[i], la, lo);
        assert_eq!(s.owner, i as u32);
        assert_eq!(s.land, !c.sea[CellId(i as u32)]);
        if c.lake[CellId(i as u32)] < 0 && !s.river {
            assert!((s.elev_m - c.elev_m[CellId(i as u32)]).abs() <= 0.06, "cell {i}: {} vs {}", s.elev_m, c.elev_m[CellId(i as u32)]);
        }
    }
    let mut r = crate::rng::stream(99, 0, "sample-test");
    let mut pts = Vec::new();
    for _ in 0..1500 {
        let x = unit(r.normal(), r.normal(), r.normal());
        let (la, lo) = xyz_to_latlon(x);
        let s = p.sample(la, lo);
        let raw = p.nearest(la, lo);
        assert!(s.owner == raw || g.is_neighbor(raw, s.owner));
        assert_eq!(s.land, !c.sea[CellId(s.owner)]);
        if s.water.is_none() {
            let (cs, _) = corners_of(p, latlon_to_xyz(la, lo));
            let basin = cs.iter().any(|&k| !c.sea[CellId(k)] && c.elev_m[CellId(k)] <= 0.0);
            assert!(s.elev_m > 0.0 || basin, "dry point below sea level: {s:?}");
        }
        if s.water == Some(WaterBody::Sea) {
            assert!(s.elev_m < 0.0);
        }
        pts.push(((la, lo), s));
    }
    // order independence: a fresh planet queried in reverse order gives the same samples
    let q = earth_planet().clone();
    for ((la, lo), s) in pts.iter().rev() {
        assert_eq!(&q.sample(*la, *lo), s);
    }
}

#[test]
fn same_point_same_elevation_at_every_level() {
    let p = earth_planet();
    let s = p.sample(10.0, 20.0);
    for level in RefineLevel::ALL {
        let patch = p.refine(10.0, 20.0, level, 3).unwrap();
        let mid = &patch.samples[1][1].s;
        assert!((mid.elev_m - s.elev_m).abs() < 0.011, "{level:?}");
        assert_eq!(mid.owner, s.owner);
    }
    let street = p.refine(10.0, 20.0, RefineLevel::Street, 5).unwrap();
    assert_eq!(street.spacing_km, 0.01);
    assert!((street.size_km - 0.04).abs() < 1e-12);
    assert!(p.refine(10.0, 20.0, RefineLevel::City, 4).is_err());
    assert!(p.refine(10.0, 20.0, RefineLevel::City, 131).is_err());
    assert!(p.refine(f64::NAN, 20.0, RefineLevel::City, 3).is_err());
}

#[test]
fn river_cells_sample_as_rivers() {
    let p = earth_planet();
    let g = p.grid();
    let mut checked = 0;
    for r in p.rivers().iter().take(40) {
        for &cell in &r.course {
            let x = g.xyz[cell as usize];
            let (la, lo) = xyz_to_latlon(x);
            let s = p.sample_xyz(x, la, lo);
            assert!(s.river, "river {} cell {cell} not a river: {s:?}", r.id);
            assert_eq!(s.river_id, r.id as i32);
            let w = p.bankfull_width_m(p.columns.flow_km3y[CellId(s.river_edge_cell(p))]);
            assert!(w > 0.0);
            checked += 1;
        }
    }
    assert!(checked > 10);
}

impl Sample {
    /// Test helper: the edge cell of the river this sample is on (its own cell when on a course).
    fn river_edge_cell(&self, p: &Planet) -> u32 {
        let id = self.river_id;
        let near = p.rivers()[id as usize].course.iter().copied().min_by(|&a, &b| {
            let pa = p.grid().xyz[a as usize];
            let pb = p.grid().xyz[b as usize];
            let x = latlon_to_xyz(self.lat, self.lon);
            dot(pb, x).total_cmp(&dot(pa, x))
        });
        near.unwrap_or(0)
    }
}

#[test]
fn sampled_river_width_is_bankfull_width_of_own_flow() {
    let p = earth_planet();
    let g = p.grid();
    let r = &p.rivers()[0];
    let cell = r.course[r.course.len() / 2];
    let x = g.xyz[cell as usize];
    let (la, lo) = xyz_to_latlon(x);
    let s = p.sample_xyz(x, la, lo);
    let want = we_core::math::round_to(p.bankfull_width_m(p.columns.flow_km3y[CellId(cell)]), 1);
    assert_eq!(s.river_width_m, want);
}

#[test]
fn rivers_do_not_climb_along_polylines() {
    let p = earth_planet();
    let mut used = 0;
    let mut climbing = 0;
    for r in p.rivers().iter().take(60) {
        for &a in &r.course {
            if p.columns.next[CellId(a)] < 0 {
                continue;
            }
            used += 1;
            let poly = p.river_polyline(a);
            let mut prev: Option<f64> = None;
            let mut rises = false;
            for pt in poly.iter().step_by(8) {
                let x = [pt[0], pt[1], pt[2]];
                let (la, lo) = xyz_to_latlon(x);
                let z = p.sample_xyz(x, la, lo).elev_m;
                if let Some(pz) = prev {
                    if z > pz + 0.5 {
                        rises = true;
                    }
                }
                prev = Some(z);
            }
            climbing += usize::from(rises);
        }
    }
    assert!(used > 30);
    assert!(climbing <= 1usize.max(used / 30), "{climbing} of {used} edges climb");
}

fn bisect_pair(p: &Planet, mut a: [f64; 3], mut b: [f64; 3], f: &dyn Fn(&Sample) -> bool) -> (Sample, Sample) {
    let s = |x: [f64; 3]| {
        let (la, lo) = xyz_to_latlon(x);
        p.sample_xyz(x, la, lo)
    };
    let fa = f(&s(a));
    for _ in 0..40 {
        let m = unit(a[0] + b[0], a[1] + b[1], a[2] + b[2]);
        if f(&s(m)) == fa {
            a = m;
        } else {
            b = m;
        }
        let dd = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let d = math::sqrt(dot(dd, dd)) * p.body.radius_km * 1000.0;
        if d < 1.0 {
            break;
        }
    }
    (s(a), s(b))
}

#[test]
fn coast_continuity() {
    let p = earth_planet();
    let g = p.grid();
    let mut r = crate::rng::stream(5, 0, "coast-test");
    let mut pairs = 0;
    let mut tries = 0;
    while pairs < 40 && tries < 20000 {
        tries += 1;
        // start at a random coastal cell and step a few km
        let i = r.below(g.n as u64) as usize;
        let sea_i = p.columns.sea[CellId(i as u32)];
        let Some(&j) = g.nbr[i].iter().find(|&&j| p.columns.sea[CellId(j)] != sea_i) else { continue };
        let a = g.xyz[i];
        let b = g.xyz[j as usize];
        let sa = p.sample_xyz(a, 0.0, 0.0);
        let sb = p.sample_xyz(b, 0.0, 0.0);
        if sa.land == sb.land || sa.water == Some(WaterBody::Lake) || sb.water == Some(WaterBody::Lake) || sa.river || sb.river {
            continue;
        }
        let (x, y) = bisect_pair(p, a, b, &|s| s.land);
        if x.river || y.river || x.water == Some(WaterBody::Lake) || y.water == Some(WaterBody::Lake) {
            continue;
        }
        assert!((x.elev_m - y.elev_m).abs() < 5.0, "coast jump {} vs {}", x.elev_m, y.elev_m);
        pairs += 1;
    }
    assert!(pairs >= 20, "only {pairs} coast pairs");
}

#[test]
fn lake_shore_continuity() {
    let mut pairs = 0;
    for p in earth_planets() {
        let g = p.grid();
        let c = &p.columns;
        for lk in p.lakes() {
            for &k in &lk.cells {
                for &j in &g.nbr[k as usize] {
                    if c.lake[CellId(j)] >= 0 || c.sea[CellId(j)] {
                        continue;
                    }
                    let a = g.xyz[k as usize];
                    let b = g.xyz[j as usize];
                    let sa = p.sample_xyz(a, 0.0, 0.0);
                    let sb = p.sample_xyz(b, 0.0, 0.0);
                    if sa.water != Some(WaterBody::Lake) || sb.water.is_some() || sb.river {
                        continue;
                    }
                    let (x, y) = bisect_pair(p, a, b, &|s| s.water == Some(WaterBody::Lake));
                    let (wet, dry) = if x.water == Some(WaterBody::Lake) { (x, y) } else { (y, x) };
                    // river valleys converge to their channel (s03 3.22) and are not shores
                    let in_valley = dry.river_dist_km.is_some_and(|d| d < 0.5 + (3.0 * dry.river_width_m / 1000.0).max(1.0));
                    if dry.river || in_valley || dry.water.is_some() || wet.water != Some(WaterBody::Lake) {
                        continue;
                    }
                    let (cs, _) = corners_of(p, latlon_to_xyz(dry.lat, dry.lon));
                    if cs.iter().any(|&q| c.sea[CellId(q)]) {
                        continue;
                    }
                    assert!((wet.elev_m - dry.elev_m).abs() < 5.0, "lake shore jump {} vs {}", wet.elev_m, dry.elev_m);
                    let level = wet.elev_m + wet.depth_m.unwrap_or(0.0);
                    assert!(dry.elev_m > level - 1.0, "dry shore {} below lake level {level}", dry.elev_m);
                    pairs += 1;
                }
            }
        }
    }
    assert!(pairs > 0);
}

#[test]
fn land_share_of_samples_matches_grid() {
    let p = earth_planet();
    let mut r = crate::rng::stream(6, 0, "share-test");
    let land = (0..3000)
        .filter(|_| {
            let x = unit(r.normal(), r.normal(), r.normal());
            let (la, lo) = xyz_to_latlon(x);
            p.sample(la, lo).land
        })
        .count() as f64
        / 3000.0;
    assert!((land - p.card().surface.land_fraction).abs() <= 0.035, "{land}");
}

#[test]
fn lake_depths_at_points_and_means() {
    let mut lake_points = 0;
    let mut river_points = 0;
    let mut refine_checks = 0;
    for p in earth_planets() {
        let g = p.grid();
        let c = &p.columns;
        let fp = p.fingerprint();
        for lk in p.lakes() {
            // mean depth
            let cells: Vec<u32> = lk.cells.iter().copied().filter(|&k| c.lake[CellId(k)] == lk.id as i32).collect();
            let num: f64 = cells.iter().map(|&k| g.frac[k as usize] * (c.surface_m[CellId(k)] - c.elev_m[CellId(k)]).max(0.0)).sum();
            let den: f64 = cells.iter().map(|&k| g.frac[k as usize]).sum();
            let want = num / den;
            match p.lake_mean_depth(lk.id) {
                Some(m) => close!(m, want),
                None => assert!(!(want > 0.0) || !(lk.max_depth_m > 0.0)),
            }
            assert_eq!(p.lake_mean_depth(lk.id), p.lake_mean_depth(lk.id));
            for &k in &lk.cells {
                let mut pts = vec![g.xyz[k as usize]];
                for &j in &g.nbr[k as usize] {
                    let q = g.xyz[j as usize];
                    let a = g.xyz[k as usize];
                    pts.push(unit(0.7 * a[0] + 0.3 * q[0], 0.7 * a[1] + 0.3 * q[1], 0.7 * a[2] + 0.3 * q[2]));
                }
                for x in pts {
                    let (la, lo) = xyz_to_latlon(x);
                    let s = p.sample_xyz(x, la, lo);
                    // s03 6.3: a river channel (an inland river cutting the lake included) has no depth
                    if s.river {
                        assert!(s.water.is_none() && s.depth_m.is_none() && s.lake_depth_m.is_none(), "{s:?}");
                        river_points += 1;
                    }
                    // s03 6.3: `sample` and `refine` agree on the point
                    if refine_checks < 120 && (refine_checks == 0 || lake_points % 7 == 0) {
                        refine_checks += 1;
                        let patch = p.refine(la, lo, RefineLevel::City, 3).unwrap();
                        let mid = &patch.samples[1][1].s;
                        assert_eq!(mid.water, s.water, "refine vs sample water at {la},{lo}");
                        assert_eq!(mid.river, s.river);
                        assert_eq!(mid.depth_m.is_some(), s.depth_m.is_some());
                        if let (Some(a), Some(b)) = (mid.depth_m, s.depth_m) {
                            assert!((a - b).abs() <= 0.011, "refine depth {a} vs sample depth {b}");
                        }
                        assert_eq!(mid.lake_depth_m, s.lake_depth_m);
                    }
                    match s.water {
                        Some(WaterBody::Lake) => {
                            lake_points += 1;
                            let d = s.depth_m.expect("lake point has a depth");
                            assert!(d > 0.0);
                            let limit = 0.01f64.max(lk.max_depth_m) + 0.1;
                            assert!(d <= limit, "depth {d} > {limit}");
                            let (cs, _) = corners_of(p, x);
                            let plain = cs.iter().all(|&q| !c.sea[CellId(q)]);
                            let lid = c.lake[CellId(s.owner)];
                            if plain && lid >= 0 {
                                let level = p.lakes()[lid as usize].level_m;
                                let key_level = cs.iter().filter(|&&q| c.lake[CellId(q)] == lid).map(|&q| c.surface_m[CellId(q)]).next().unwrap_or(level);
                                assert!((s.elev_m + d - key_level).abs() <= 0.0101, "elev {} + depth {d} != {key_level}", s.elev_m);
                            }
                            assert_eq!(s.lake_depth_m, p.lake_mean_depth(lid as u32));
                        }
                        _ => {
                            assert!(s.depth_m.is_none());
                            assert!(s.lake_depth_m.is_none());
                        }
                    }
                }
            }
        }
        assert_eq!(p.fingerprint(), fp, "computing lake depths does not change the fingerprint");
    }
    assert!(lake_points > 0);
    assert!(refine_checks > 10, "{refine_checks}");
    // inland rivers cutting lakes: river channel points next to lake cells carry no lake depth
    for p in earth_planets() {
        let g = p.grid();
        let c = &p.columns;
        for a in 0..p.n_cells() as u32 {
            let nx = c.next[CellId(a)];
            if c.river[CellId(a)] < 0 || nx < 0 || c.sea[CellId(nx as u32)] {
                continue;
            }
            let near_lake = c.lake[CellId(a)] >= 0 || g.nbr[a as usize].iter().any(|&j| c.lake[CellId(j)] >= 0);
            if !near_lake {
                continue;
            }
            for q in p.river_polyline(a).iter().step_by(4) {
                let x = unit(q[0], q[1], q[2]);
                let (la, lo) = xyz_to_latlon(x);
                let s = p.sample_xyz(x, la, lo);
                if s.river {
                    river_points += 1;
                    assert!(s.depth_m.is_none() && s.lake_depth_m.is_none() && s.water.is_none(), "{s:?}");
                }
            }
        }
    }
    assert!(river_points > 0, "no river channel point near a lake was sampled");
}

// ------------------------------------------------------------------ 6.3 regressions

#[test]
fn no_warm_land_ice() {
    for p in earth_planets() {
        let c = &p.columns;
        for i in 0..p.n_cells() as u32 {
            if c.ice[CellId(i)] && !c.sea[CellId(i)] {
                assert!(c.t_north_summer_c[CellId(i)].max(c.t_south_summer_c[CellId(i)]) < 5.01);
            }
        }
    }
}

#[test]
fn random_planets_have_no_boiling_water_and_validate() {
    for k in 0..60u64 {
        let p = generate(144, k, &PlanetOverrides { subdiv: Some(3), ..Default::default() }).unwrap();
        let c = &p.columns;
        let limit = p.atmosphere.t_boil_k - 273.15;
        for i in 0..p.n_cells() as u32 {
            let id = CellId(i);
            if !c.sea[id] && (c.river[id] >= 0 || c.lake[id] >= 0) {
                assert!(c.t_mean_c[id].max(c.t_north_summer_c[id]).max(c.t_south_summer_c[id]) < limit + 0.02);
            }
        }
        assert_eq!(p.validate(), vec![], "planet {k}");
    }
}

#[test]
fn locked_planets_tides() {
    let mut locked = 0;
    for k in 0..80u64 {
        let f = describe(259, k, &PlanetOverrides::default()).unwrap();
        let b = &f.body;
        if b.tidally_locked {
            locked += 1;
            assert!(b.tide_range_m <= b.static_tide_m * 1.0f64.min(3.0 * b.eccentricity) + 1e-6);
            assert!(b.moons.is_empty());
            assert!(b.solar_day_h.is_none());
        }
    }
    assert!(locked > 5, "{locked}");
}

#[test]
fn generated_moon_pairs_are_hill_stable() {
    let mut pairs = 0;
    for k in 0..200u64 {
        let b = describe(11, k, &PlanetOverrides::default()).unwrap().body;
        let r_km = b.radius_km;
        for w in b.moons.windows(2) {
            pairs += 1;
            let r_hill = math::powf((w[0].mass_ratio + w[1].mass_ratio) / 3.0, 1.0 / 3.0) * 0.5 * (w[0].distance_km + w[1].distance_km);
            assert!(w[1].distance_km - w[0].distance_km >= 0.999 * crate::consts::MOON_MIN_GAP_HILL * r_hill);
            assert!(w[0].distance_km > 1.05 * 2.44 * r_km);
        }
    }
    assert!(pairs > 5, "{pairs}");
}

#[test]
fn airless_locked_world() {
    let ov = PlanetOverrides {
        star_mass: Some(0.5),
        age_gyr: Some(5.0),
        a_au: Some(0.12),
        mass: Some(0.3),
        water_fraction: Some(0.0),
        n2_factor: Some(0.0),
        co2_factor: Some(0.0),
        moons: Some(vec![]),
        subdiv: Some(3),
        ..Default::default()
    };
    let p = generate(2, 0, &ov).unwrap();
    assert!(p.body.tidally_locked);
    assert!(p.atmosphere.pressure_bar < 1e-3);
    let s = p.card().surface;
    assert!(s.t_min_c < -150.0, "{}", s.t_min_c);
    assert!(s.t_max_c - s.t_min_c > 150.0);
    assert_eq!(p.validate(), vec![]);
}

#[test]
fn sea_level_conserves_volume() {
    let g = grid(4);
    let mut r = crate::rng::stream(8, 0, "sea-level-test");
    let h: Vec<f64> = (0..g.n).map(|_| r.range_f64(-5000.0, 3000.0)).collect();
    let area = 5.1e8;
    let vol = 1e9;
    let sl = apply_sea_level(&g, &h, area, vol);
    let level = sl.level.unwrap();
    let got: f64 = (0..g.n).filter(|&i| sl.sea[i]).map(|i| g.frac[i] * area * (level - h[i]) / 1000.0).sum();
    assert!((got / vol - 1.0).abs() <= 0.02, "{got}");
    for i in 0..g.n {
        if sl.sea[i] {
            assert!(sl.h[i] <= -1.0);
        }
    }
}

#[test]
fn unconnected_basins_keep_their_elevation() {
    // s03 7.3 fix: an isolated basin below the sea level is not lifted to +1 m
    let g = grid(3);
    let mut h = vec![500.0; g.n];
    let mut basin = None;
    for i in 0..g.n {
        if g.lat[i] < -30.0 {
            h[i] = -3000.0;
        }
    }
    for i in 0..g.n {
        if g.lat[i] > 60.0 && basin.is_none() {
            basin = Some(i);
            h[i] = -2500.0;
        }
    }
    let b = basin.unwrap();
    let sl = apply_sea_level(&g, &h, 5.1e8, 2e8);
    assert!(!sl.sea[b]);
    assert!(sl.h[b] < 0.0, "{}", sl.h[b]);
}

#[test]
fn steam_worlds_are_consistent() {
    let mut steam = 0;
    for k in 0..120u64 {
        let a = describe(365, k, &PlanetOverrides::default()).unwrap().atmosphere;
        if a.water_state == WaterState::Steam {
            steam += 1;
            assert!(a.t_surface_k >= boiling_k(a.pressure_bar) - 0.5);
            assert!(a.partial(Gas::H2O) <= 1.001 * es_bar(a.t_surface_k));
        }
    }
    assert!(steam > 0);
}

#[test]
fn dry_planets_have_no_lakes_rivers_or_wetlands() {
    // s03 7.1: the Mars-like planet had 49 lakes in Python
    let m = generate(4, 0, &PlanetOverrides { subdiv: Some(4), ..mars() }).unwrap();
    assert_eq!(m.atmosphere.water_state, WaterState::None);
    assert!(m.lakes().is_empty());
    assert!(m.rivers().is_empty());
    assert!(!m.columns.wetland.as_slice().contains(&true));
    assert!(!m.columns.biome.as_slice().contains(&Biome::Lake));
    assert_eq!(m.columns.res[Resource::FreshWater.index()].as_slice().iter().cloned().fold(0.0, f64::max), 0.0);
    let mut dry = 0;
    for k in 0..34u64 {
        let p = generate(21, k, &PlanetOverrides { subdiv: Some(2), ..Default::default() }).unwrap();
        if !p.atmosphere.water_state.is_condensed() {
            dry += 1;
            assert!(p.lakes().is_empty() && p.rivers().is_empty());
        }
        assert_eq!(p.validate(), vec![], "planet {k}");
    }
    assert!(dry > 0);
}

// ------------------------------------------------------------------ 6.6 invariants

#[test]
fn describe_equals_generate_card() {
    let ov = PlanetOverrides { subdiv: Some(3), ..Default::default() };
    for k in 0..5u64 {
        let f = describe(42, k, &ov).unwrap();
        let p = generate(42, k, &ov).unwrap();
        let c = p.card();
        assert_eq!(f.star, c.star);
        assert_eq!(f.body, c.body);
        assert_eq!(f.interior, c.interior);
        assert_eq!(f.atmosphere, c.atmosphere);
        assert_eq!(f, p.far_card());
    }
}

#[test]
fn overrides_do_not_shift_other_draws() {
    let base = describe(5, 1, &PlanetOverrides::default()).unwrap();
    let m = describe(5, 1, &PlanetOverrides { mass: Some(2.0), ..Default::default() }).unwrap();
    assert_eq!(base.star, m.star);
    assert_eq!(base.body.a_au, m.body.a_au);
    assert_eq!(base.body.eccentricity, m.body.eccentricity);
    assert_eq!(base.body.cmf, m.body.cmf);
    assert_eq!(base.body.water_fraction, m.body.water_fraction);
    assert_eq!(base.body.obliquity_deg, m.body.obliquity_deg);
    let a = describe(5, 1, &PlanetOverrides { a_au: Some(1.0), ..Default::default() }).unwrap();
    assert_eq!(base.body.mass_earth, a.body.mass_earth);
    assert_eq!(base.body.eccentricity, a.body.eccentricity);
    let ecc = describe(5, 1, &PlanetOverrides { eccentricity: Some(0.1), feh: Some(0.0), ..Default::default() }).unwrap();
    assert_eq!(base.star.mass_sun, ecc.star.mass_sun);
    assert_eq!(base.star.age_gyr, ecc.star.age_gyr);
    // the plate count is drawn even when overridden: continents of the same plates stay put
    let g1 = generate(5, 1, &PlanetOverrides { subdiv: Some(3), tectonics: Some(true), n_plates: Some(10), ..Default::default() }).unwrap();
    let g2 = generate(5, 1, &PlanetOverrides { subdiv: Some(3), tectonics: Some(true), n_plates: Some(10), o2_bar: Some(0.3), ..Default::default() }).unwrap();
    assert_eq!(g1.columns.plate, g2.columns.plate);
}

#[test]
fn may_have_life_false_implies_no_life() {
    let mut no = 0;
    let mut alive = 0;
    // s03 6.6: scan 10 000 planets
    for k in 0..10_000u64 {
        let ov = PlanetOverrides::default();
        let may = may_have_life(77, k, &ov).unwrap();
        let a = describe(77, k, &ov).unwrap().atmosphere;
        if !may {
            no += 1;
            assert!(!a.life);
        }
        alive += usize::from(a.life);
        assert!(!a.life || a.water_state == WaterState::Liquid);
        assert!(!a.land_plants || a.photosynthesis);
        assert!(!a.photosynthesis || a.life);
    }
    assert!(no > 0 && alive > 0, "{no} {alive}");
}

// ------------------------------------------------------------------ [NEW] mechanics

#[test]
fn star_overrides_from_astro() {
    let ov = PlanetOverrides { star_luminosity: Some(0.5), star_radius: Some(0.8), star_teff: Some(5000.0), ..earth() };
    let f = describe(1, 0, &ov).unwrap();
    assert_eq!(f.star.luminosity_sun, 0.5);
    assert_eq!(f.star.radius_sun, 0.8);
    assert_eq!(f.star.teff_k, 5000.0);
    assert_eq!(f.star.spectral_class, SpectralClass::K);
    close!(f.star.hz_inner_au, math::sqrt(0.5 / 1.107));
    close!(f.body.flux_earth, 0.5 / (1.0 * math::sqrt(1.0 - 0.0167 * 0.0167)));
    // only the luminosity: Teff follows from L and the model radius
    let g = describe(1, 0, &PlanetOverrides { star_luminosity: Some(1.0), ..earth() }).unwrap();
    close!(g.star.teff_k, 5772.0);
    let h = describe(1, 0, &PlanetOverrides { star_luminosity: Some(4.0), star_teff: Some(5772.0), ..earth() }).unwrap();
    close!(h.star.radius_sun, 2.0);
    // only the radius: Teff follows from L and R
    let r = describe(1, 0, &PlanetOverrides { star_luminosity: Some(4.0), star_radius: Some(2.0), ..earth() }).unwrap();
    close!(r.star.teff_k, 5772.0);
    // radius and Teff without L: L = R^2 (Teff/5772)^4 drives HZ, frost line and flux
    let rt = describe(1, 0, &PlanetOverrides { star_radius: Some(2.0), star_teff: Some(5772.0), ..earth() }).unwrap();
    close!(rt.star.luminosity_sun, 4.0);
    close!(rt.star.radius_sun, 2.0);
    close!(rt.star.teff_k, 5772.0);
    close!(rt.star.hz_inner_au, math::sqrt(4.0 / 1.107));
    close!(rt.star.frost_line_au, 2.7 * 2.0);
    close!(rt.body.flux_earth, 4.0 / (1.0 * math::sqrt(1.0 - 0.0167 * 0.0167)));
    let rt2 = describe(1, 0, &PlanetOverrides { star_radius: Some(0.5), star_teff: Some(2886.0), ..earth() }).unwrap();
    close!(rt2.star.luminosity_sun, 0.25 * 0.0625);
    assert_eq!(rt2.star.spectral_class, SpectralClass::M);
}

#[test]
fn forced_tidal_lock() {
    let f = describe(1, 0, &PlanetOverrides { tidally_locked: Some(true), ..earth() }).unwrap();
    assert!(f.body.tidally_locked);
    close!(f.body.rotation_h, f.body.year_days * 24.0);
    assert!(f.body.solar_day_h.is_none());
    assert_eq!(f.body.obliquity_deg, 23.44); // overridden obliquity is kept
    let mut found = None;
    for k in 0..200 {
        let d = describe(259, k, &PlanetOverrides::default()).unwrap();
        if d.body.tidally_locked {
            found = Some(k);
            break;
        }
    }
    let k = found.expect("some planet locks");
    let free = describe(259, k, &PlanetOverrides { tidally_locked: Some(false), ..Default::default() }).unwrap();
    assert!(!free.body.tidally_locked);
}

#[test]
fn monthly_climatology() {
    let p = generate(1, 0, &PlanetOverrides { eccentricity: Some(0.0), subdiv: Some(4), ..earth() }).unwrap();
    let c = &p.columns;
    let mut checked = 0;
    for i in 0..p.n_cells() as u32 {
        let id = CellId(i);
        let share: f64 = c.precip_share[id].iter().sum();
        assert!((share - 1.0).abs() < 1e-3);
        let m = c.t_month_c[id];
        let mean = m.iter().sum::<f64>() / 12.0;
        let floor_hit = m.iter().any(|&t| t <= 30.0 - 273.15 + 0.01);
        if !floor_hit && !c.sea[id] {
            assert!((mean - c.t_mean_c[id]).abs() < 0.05, "cell {i}: {mean} vs {}", c.t_mean_c[id]);
            checked += 1;
        }
        // poleward of the tropics the warmest month is no warmer than the warmer solstice
        if p.grid().lat[i as usize].abs() > 30.0 {
            let warm = m.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            assert!(warm <= c.t_north_summer_c[id].max(c.t_south_summer_c[id]) + 0.05);
        }
    }
    assert!(checked > 100);
    // northern months 5..7 warmer than 9..11 at 50 N on land
    let i = p.nearest(50.0, 10.0);
    let m = c.t_month_c[CellId(i)];
    assert!(m[2] > m[8], "{m:?}");
    // eccentricity shifts the seasons' insolation but keeps the mean
    let f = climate::distance_factors(0.1);
    close!(f.iter().sum::<f64>() / 12.0, 1.0, 1e-12);
    assert!(f[9] > f[3]);
}

#[test]
fn productivity_soil_and_gradient() {
    let p = earth_planet();
    let c = &p.columns;
    let mut max_npp = 0.0f64;
    for i in 0..p.n_cells() as u32 {
        let id = CellId(i);
        if c.sea[id] || c.ice[id] || c.lake[id] >= 0 {
            assert_eq!(c.npp_g_m2_y[id], 0.0);
        }
        if c.ice[id] && !c.sea[id] {
            assert_eq!(c.soil_texture[id], SoilTexture::Ice);
        }
        if c.wetland[id] {
            assert_eq!(c.soil_texture[id], SoilTexture::Peat);
        }
        assert!(c.soil_depth_m[id] >= 0.0);
        max_npp = max_npp.max(c.npp_g_m2_y[id]);
    }
    assert!(max_npp > 1000.0 && max_npp <= 3000.0, "{max_npp}");
    close!(surface::npp_miami(30.0, 5000.0), 3000.0 / (1.0 + math::exp(1.315 - 0.119 * 30.0)));
    assert_eq!(surface::npp_miami(10.0, 0.0), 0.0);
    // gradient: open ocean far from coasts is nearly flat at 10 km
    let sea_cell = (0..p.n_cells() as u32).find(|&i| c.sea[CellId(i)] && p.neighbors(i).iter().all(|&j| c.sea[CellId(j)])).unwrap();
    let x = p.grid().xyz[sea_cell as usize];
    let (la, lo) = xyz_to_latlon(x);
    let gr = p.gradient(la, lo, 10.0).unwrap();
    assert!(gr.slope_deg >= 0.0 && gr.slope_deg < 5.0, "{gr:?}");
    if let Some(a) = gr.aspect_deg {
        assert!((0.0..360.0).contains(&a));
    }
    assert!(p.gradient(la, lo, 0.0).is_err());
    assert!(p.has_hydrothermal_vents());
    assert_eq!(p.snapshot_age_gyr(), 4.57);
}

#[test]
fn closed_basins_below_sea_level_are_endorheic() {
    let mut below = 0;
    for p in earth_planets() {
        let c = &p.columns;
        for i in 0..p.n_cells() {
            let id = CellId(i as u32);
            if !c.sea[id] && c.lake[id] < 0 && c.elev_m[id] <= 0.0 {
                below += 1;
                assert!(p.drains_inland(i));
            }
        }
    }
    // informative: below-sea-level dry land is rare but allowed
    assert!(below < 1000);
}

#[test]
fn life_does_not_outlive_its_ocean() {
    // s03 7.2: an anoxic biosphere whose methane boils the ocean is reset
    for k in 0..400u64 {
        let a = describe(91, k, &PlanetOverrides::default()).unwrap().atmosphere;
        if a.life {
            assert_eq!(a.water_state, WaterState::Liquid);
        }
    }
}

#[test]
fn domains_are_unique_and_namespaced() {
    assert!(we_core::rng::assert_unique_domains(&[DOMAINS, we_core::DOMAINS]).is_ok());
    assert!(DOMAINS.iter().all(|d| d.0.starts_with("planet.")));
}

#[test]
fn planet_is_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<Planet>();
    check::<Grid>();
}

#[test]
fn water_world_and_sampling_on_random_planets() {
    let ww = generate(3, 0, &PlanetOverrides { water_fraction: Some(0.05), subdiv: Some(3), ..earth() }).unwrap();
    assert!(ww.card().surface.sea_fraction > 0.99);
    assert_eq!(ww.validate(), vec![]);
    for k in 0..8u64 {
        let p = generate(31, k, &PlanetOverrides { subdiv: Some(3), ..Default::default() }).unwrap();
        let mut r = crate::rng::stream(31, k, "sweep-sample");
        for _ in 0..200 {
            let x = unit(r.normal(), r.normal(), r.normal());
            let (la, lo) = xyz_to_latlon(x);
            let s = p.sample(la, lo);
            assert!(s.elev_m.is_finite() && s.t_mean_c.is_finite() && s.precip_mm.is_finite());
            assert!(s.owner < p.n_cells() as u32);
            assert!(we_core::canon::to_canon_bytes(&s).is_ok());
        }
        let patch = p.refine(-20.0, 140.0, RefineLevel::Region, 9).unwrap();
        assert_eq!(patch.samples.len(), 9);
        assert!(patch.owners.windows(2).all(|w| w[0] < w[1]));
    }
}

#[test]
#[ignore = "sweep: cargo test -p we-planet sweep -- --ignored --nocapture"]
fn sweep_random_planets_validate() {
    let mut bad = 0;
    for seed in 0..10u64 {
        for k in 0..40u64 {
            let sub = if k % 2 == 0 { 2 } else { 3 };
            let p = generate(1000 + seed, k, &PlanetOverrides { subdiv: Some(sub), ..Default::default() }).unwrap();
            let v = p.validate();
            if !v.is_empty() {
                bad += 1;
                println!("seed {} id {k} sub {sub} {:?} {:?}", 1000 + seed, p.atmosphere.water_state, v);
            }
            assert!(p.to_full_bytes().unwrap().len() > 100);
        }
    }
    assert_eq!(bad, 0);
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

/// s03 8.12: the debug-build check at the end of `generate` rejects an inconsistent planet.
#[test]
#[cfg(all(debug_assertions, feature = "debug-validate"))]
fn debug_validate_rejects_broken_planet() {
    let p = generate(7, 3, &PlanetOverrides::earth_at(3)).unwrap();
    crate::planet::debug_validate(&p); // a generated planet passes
    let mut d = p.into_data();
    d.body.gravity_ms2 *= 1.5; // breaks rule 1
    let broken = Planet::from_data(d).unwrap();
    assert!(broken.validate().contains(&crate::validate::Violation::Gravity));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::planet::debug_validate(&broken)));
    assert!(r.is_err());
}


// ------------------------------------------------------------------ review regressions (pass 3)

/// Corners of the accepted override ranges must generate in a debug build: the debug check of
/// s03 8.12 asserts generator invariants only, not the plausibility window of rule 2.
#[test]
fn override_range_corners_generate() {
    // no explicit moons: a moon that cannot exist at a corner (e = 0.95 shrinks the Hill sphere)
    // is a legitimate error (s03 7.7), not what this test is about
    let e = PlanetOverrides { moons: Some(vec![]), ..PlanetOverrides::earth_at(3) };
    let corners: Vec<PlanetOverrides> = vec![
        PlanetOverrides { mass: Some(0.01), ..e.clone() },
        PlanetOverrides { mass: Some(20.0), cmf: Some(0.9), ..e.clone() },
        PlanetOverrides { mass: Some(20.0), cmf: Some(0.01), water_fraction: Some(0.5), ..e.clone() },
        PlanetOverrides { water_fraction: Some(0.5), cmf: Some(0.07), ..e.clone() },
        PlanetOverrides { water_fraction: Some(0.46), cmf: Some(0.07), ..e.clone() },
        PlanetOverrides { water_fraction: Some(0.0), ..e.clone() },
        PlanetOverrides { cmf: Some(0.01), mass: Some(0.01), ..e.clone() },
        PlanetOverrides { eccentricity: Some(0.95), ..e.clone() },
        PlanetOverrides { obliquity: Some(180.0), ..e.clone() },
        PlanetOverrides { obliquity: Some(90.0), ..e.clone() },
        PlanetOverrides { rotation_h: Some(1.0), ..e.clone() },
        PlanetOverrides { rotation_h: Some(1e5), ..e.clone() },
        PlanetOverrides { a_au: Some(0.01), ..e.clone() },
        PlanetOverrides { a_au: Some(100.0), ..e.clone() },
        PlanetOverrides { star_mass: Some(0.08), ..e.clone() },
        PlanetOverrides { star_mass: Some(8.0), ..e.clone() },
        PlanetOverrides { age_gyr: Some(0.01), ..e.clone() },
        PlanetOverrides { age_gyr: Some(14.0), ..e.clone() },
        PlanetOverrides { o2_bar: Some(10.0), ..e.clone() },
        PlanetOverrides { n2_factor: Some(1000.0), co2_factor: Some(1000.0), ..e.clone() },
        PlanetOverrides { n2_factor: Some(0.0), co2_factor: Some(0.0), ..e.clone() },
        PlanetOverrides { continental_fraction: Some(0.0), ..e.clone() },
        PlanetOverrides { continental_fraction: Some(1.0), ..e.clone() },
        PlanetOverrides { rad_factor: Some(100.0), ..e.clone() },
        PlanetOverrides { rad_factor: Some(0.0), ..e.clone() },
        PlanetOverrides { star_luminosity: Some(1e-6), ..e.clone() },
        PlanetOverrides { star_luminosity: Some(1e7), ..e.clone() },
        PlanetOverrides { star_teff: Some(500.0), ..e.clone() },
        PlanetOverrides { star_teff: Some(1e5), star_radius: Some(2000.0), ..e.clone() },
        PlanetOverrides { feh: Some(-2.0), ..e.clone() },
        PlanetOverrides { feh: Some(1.0), ..e.clone() },
    ];
    let mut density_flagged = 0;
    for (k, ov) in corners.iter().enumerate() {
        let p = generate(5, k as u64, ov).unwrap_or_else(|err| panic!("corner {k}: {err}"));
        let bad = p.validate();
        assert!(bad.iter().all(crate::validate::Violation::is_plausibility), "corner {k}: {bad:?}");
        density_flagged += usize::from(!bad.is_empty());
    }
    assert!(density_flagged >= 2, "mass 0.01 and mass 20 / cmf 0.9 lie outside the density window");
}

/// A clone carries the channel law of its own year: `sample` on the clone equals `sample` on the
/// original for a planet whose year is not 365.25 days.
#[test]
fn clone_keeps_channel_law_of_its_year() {
    let p = generate(9, 0, &PlanetOverrides { subdiv: Some(3), ..Default::default() }).unwrap();
    assert!((p.body.year_days - 365.25).abs() > 1.0, "test needs a non-Earth year: {}", p.body.year_days);
    let q = p.clone();
    assert_eq!(q.channel_law(), p.channel_law());
    assert_eq!(q.channel_law(), ChannelLaw::for_year(p.body.year_days));
    assert_ne!(q.channel_law(), ChannelLaw::earth());
    assert_eq!(q.bankfull_width_m(818.8), p.bankfull_width_m(818.8));
    let g = p.grid();
    let mut river_samples = 0;
    for r in p.rivers() {
        for &a in r.course.iter().step_by(2) {
            let x = g.xyz[a as usize];
            let (la, lo) = xyz_to_latlon(x);
            let s = p.sample(la, lo);
            assert_eq!(q.sample(la, lo), s);
            river_samples += usize::from(s.river);
        }
    }
    let mut r = crate::rng::stream(9, 1, "clone-test");
    for _ in 0..300 {
        let x = unit(r.normal(), r.normal(), r.normal());
        let (la, lo) = xyz_to_latlon(x);
        assert_eq!(q.sample(la, lo), p.sample(la, lo));
    }
    assert!(river_samples > 0 || p.rivers().is_empty());
}

/// s03 8.5 with eccentricity: the twelve months average to the annual mean, land ice has no month
/// at or above 5 C, and the planet validates.
#[test]
fn monthly_climatology_with_eccentricity() {
    for (e, s) in [(0.0167, 4u8), (0.1, 4), (0.3, 3), (0.6, 3)] {
        let p = generate(1, 0, &PlanetOverrides { eccentricity: Some(e), subdiv: Some(s), moons: Some(vec![]), ..earth() }).unwrap();
        assert!(p.validate().is_empty(), "e {e}: {:?}", p.validate());
        let c = &p.columns;
        let mut checked = 0;
        let mut worst: f64 = 0.0;
        for i in 0..p.n_cells() as u32 {
            let id = CellId(i);
            let m = c.t_month_c[id];
            if !c.sea[id] {
                let mean = m.iter().sum::<f64>() / 12.0;
                worst = worst.max((mean - c.t_mean_c[id]).abs());
                checked += 1;
                if c.ice[id] {
                    assert!(m.iter().all(|&t| t < 5.01), "e {e}: glacier cell {i} has a warm month {m:?}");
                    assert!(c.t_north_summer_c[id].max(c.t_south_summer_c[id]) < 5.01);
                }
            }
        }
        assert!(checked > 50);
        assert!(worst < 0.01, "e {e}: monthly mean differs from t_mean by {worst}");
        // perihelion in the southern summer: at 45 S the southern summer month is warmer with e
        if e >= 0.1 {
            let base = generate(1, 0, &PlanetOverrides { eccentricity: Some(0.0), subdiv: Some(s), moons: Some(vec![]), ..earth() }).unwrap();
            let i = CellId(p.nearest(-45.0, 140.0));
            let hot = |pl: &Planet| pl.columns.t_month_c[i].iter().copied().fold(f64::NEG_INFINITY, f64::max);
            assert!(hot(&p) > hot(&base), "e {e}: {} vs {}", hot(&p), hot(&base));
        }
    }
}

/// Obliquity x and 180 - x are the same insolation geometry (retrograde spin): identical columns.
#[test]
fn obliquity_above_ninety_mirrors_below() {
    for (lo, hi) in [(30.0, 150.0), (0.0, 180.0), (60.0, 120.0), (3.0, 177.0)] {
        let a = generate(2, 0, &PlanetOverrides { obliquity: Some(lo), subdiv: Some(3), ..earth() }).unwrap();
        let b = generate(2, 0, &PlanetOverrides { obliquity: Some(hi), subdiv: Some(3), ..earth() }).unwrap();
        assert_eq!(a.columns, b.columns, "obliquity {lo} vs {hi}");
        assert_eq!(a.rivers(), b.rivers());
        assert_eq!(a.lakes(), b.lakes());
    }
    assert_eq!(climate::effective_obliquity_deg(120.0), 60.0);
    assert_eq!(climate::effective_obliquity_deg(90.0), 90.0);
    // the equator still gets sunlight at a 120-degree tilt
    let eps = math::to_rad(climate::effective_obliquity_deg(120.0));
    assert!(climate::daily_insolation(0.0, eps) > 0.5);
}

/// Random override sets drawn over the whole accepted ranges always generate in a debug build
/// (s03 8.12 debug check) and only ever violate plausibility rules. Some of them must violate one:
/// otherwise the draws never leave the plausible region and the second claim checks nothing.
#[test]
fn random_overrides_over_accepted_ranges_generate() {
    let mut r = crate::rng::stream(2024, 0, "override-fuzz");
    let mut flagged = 0;
    for k in 0..240u64 {
        let mut ov = PlanetOverrides { subdiv: Some(2), moons: Some(vec![]), ..Default::default() };
        for &(key, lo, hi) in crate::overrides::RANGES {
            if r.unit() < 0.5 {
                continue;
            }
            let x = r.unit();
            let v = if lo > 0.0 && hi / lo > 1e3 { lo * math::powf(hi / lo, x) } else { lo + x * (hi - lo) };
            let v = v.clamp(lo, hi);
            match key {
                "star_mass" => ov.star_mass = Some(v),
                "age_gyr" => ov.age_gyr = Some(v),
                "feh" => ov.feh = Some(v),
                "a_au" => ov.a_au = Some(v),
                "eccentricity" => ov.eccentricity = Some(v),
                "mass" => ov.mass = Some(v),
                "cmf" => ov.cmf = Some(v),
                "water_fraction" => ov.water_fraction = Some(v),
                "rotation_h" => ov.rotation_h = Some(v),
                "obliquity" => ov.obliquity = Some(v),
                "o2_bar" => ov.o2_bar = Some(v),
                "n2_factor" => ov.n2_factor = Some(v),
                "co2_factor" => ov.co2_factor = Some(v),
                "continental_fraction" => ov.continental_fraction = Some(v),
                "rad_factor" => ov.rad_factor = Some(v),
                "star_luminosity" => ov.star_luminosity = Some(v),
                "star_radius" => ov.star_radius = Some(v),
                "star_teff" => ov.star_teff = Some(v),
                other => panic!("unknown range key {other}"),
            }
        }
        let p = generate(31, k, &ov).unwrap_or_else(|e| panic!("planet {k} {ov:?}: {e}"));
        let bad = p.validate();
        assert!(bad.iter().all(crate::validate::Violation::is_plausibility), "planet {k} {ov:?}: {bad:?}");
        flagged += usize::from(!bad.is_empty());
    }
    assert!(flagged > 0, "no random override set left the density window: the plausibility check is vacuous");
}

/// s03 8.4: biomes and resources read the embedded tables (same numbers as the s03 text).
#[test]
fn biome_thresholds_come_from_the_table() {
    let b = crate::tables::biomes();
    assert_eq!(classify_biome(25.0, b.tropical_rainforest_p_min_mm, true, false, false, false, false, 0.0), Biome::TropicalRainforest);
    assert_eq!(classify_biome(25.0, b.tropical_rainforest_p_min_mm - 1.0, true, false, false, false, false, 0.0), Biome::TropicalSeasonalForest);
    assert_eq!(classify_biome(b.tundra_t_max_c - 0.1, 800.0, true, false, false, false, false, 0.0), Biome::Tundra);
    assert_eq!(classify_biome(0.0, 800.0, true, false, false, false, false, b.alpine_elev_m + 1.0), Biome::Alpine);
    assert_eq!(classify_biome(10.0, 100.0, true, false, false, false, false, 0.0), Biome::Desert);
}


// ---- [NEW] plate Euler vectors and the volcano list (we-cosmos request 8) ----

fn tect_planet(seed: u64, plates: Option<u32>) -> Planet {
    generate(seed, 3, &PlanetOverrides { subdiv: Some(3), tectonics: Some(true), n_plates: plates, ..Default::default() }).unwrap()
}

#[test]
fn plate_euler_is_the_relief_models_pole() {
    for (seed, plates) in [(5u64, None), (11, Some(4)), (23, Some(17))] {
        let ov = PlanetOverrides { subdiv: Some(3), tectonics: Some(true), n_plates: plates, ..Default::default() };
        let p = generate(seed, 3, &ov).unwrap();
        // the relief stage exactly as generate runs it
        let (star, body, inner, _) = crate::planet::physics(seed, 3, &ov).unwrap();
        let g = grid(3);
        let noise = Noise::new(&mut crate::rng::stream(seed, 3, crate::rng::names::RELIEF_NOISE));
        let rel = make_relief(&g, &mut crate::rng::stream(seed, 3, crate::rng::names::RELIEF), &noise, &body, &inner, &star, &ov);
        assert_eq!(rel.plate, p.columns.plate.as_slice());
        assert_eq!(rel.poles.len(), p.n_plates as usize);
        let s = math::to_rad(PLATE_POLE_DEG_MYR) / 1.0e6;
        for (k, w) in rel.poles.iter().enumerate() {
            let e = p.plate_euler(k as u32).unwrap();
            for a in 0..3 {
                close!(e[a], w[a] * s, 1e-12);
            }
            // 1..10 model units: 0.12..1.2 deg/Myr
            let deg_myr = math::to_deg(math::sqrt(dot(e, e))) * 1.0e6;
            assert!((0.12 - 1e-9..=1.2 + 1e-9).contains(&deg_myr), "{deg_myr}");
        }
        assert_eq!(p.plate_euler(p.n_plates), None);
    }
}

#[test]
fn plate_euler_reproduces_the_boundary_column() {
    // Transform / convergent / divergent class of every boundary cell from the exposed poles.
    #[derive(PartialEq, Debug, Clone, Copy)]
    enum Class {
        Transform,
        Converge,
        Diverge,
    }
    let class = |b: Boundary| match b {
        Boundary::None => None,
        Boundary::Transform => Some(Class::Transform),
        Boundary::Collision | Boundary::IslandArc | Boundary::Subduction => Some(Class::Converge),
        Boundary::Ridge | Boundary::Rift => Some(Class::Diverge),
    };
    for seed in [5u64, 6, 7] {
        let p = tect_planet(seed, None);
        let g = p.grid();
        let plate = p.columns.plate.as_slice();
        let vel: Vec<[f64; 3]> = (0..g.n).map(|i| crate::grid::cross(p.plate_euler(plate[i]).unwrap(), g.xyz[i])).collect();
        let mut checked = 0;
        for i in 0..g.n {
            let mut best: Option<(f64, Class)> = None;
            for &jj in &g.nbr[i] {
                let j = jj as usize;
                if plate[j] == plate[i] {
                    continue;
                }
                let d = [g.xyz[j][0] - g.xyz[i][0], g.xyz[j][1] - g.xyz[i][1], g.xyz[j][2] - g.xyz[i][2]];
                let rv = [vel[i][0] - vel[j][0], vel[i][1] - vel[j][1], vel[i][2] - vel[j][2]];
                let c = dot(rv, d) / math::sqrt(dot(d, d));
                let sp = math::sqrt(dot(rv, rv));
                if best.is_some_and(|(b, _)| c.abs() <= b.abs()) {
                    continue;
                }
                let k = if c.abs() / sp < 0.3 {
                    Class::Transform
                } else if c > 0.0 {
                    Class::Converge
                } else {
                    Class::Diverge
                };
                best = Some((c, k));
            }
            // the column copies the kind of the nearest boundary cell inland; compare the cells on it
            assert_eq!(best.is_some(), p.columns.boundary_dist.as_slice()[i] == 0, "seed {seed} cell {i}");
            if best.is_some() {
                assert_eq!(best.map(|b| b.1), class(p.columns.boundary.as_slice()[i]), "seed {seed} cell {i}");
                checked += 1;
            }
        }
        assert!(checked > 0);
    }
}

#[test]
fn plate_euler_without_tectonics_and_after_reload() {
    let p = generate(5, 3, &PlanetOverrides { subdiv: Some(3), tectonics: Some(false), ..Default::default() }).unwrap();
    assert_eq!(p.n_plates, 0);
    assert!(p.plate_eulers().is_empty());
    assert_eq!(p.plate_euler(0), None);
    let t = tect_planet(9, Some(8));
    assert_eq!(t.plate_eulers().len(), 8);
    let back = Planet::from_full_bytes(&t.to_full_bytes().unwrap()).unwrap();
    assert_eq!(back.plate_eulers(), t.plate_eulers());
    assert_eq!(t.clone().plate_eulers(), t.plate_eulers());
    // distinct plates move differently
    assert_ne!(t.plate_euler(0), t.plate_euler(1));
}

#[test]
fn volcano_list_follows_the_column() {
    let mut seen = 0;
    for seed in 1..=6u64 {
        let p = tect_planet(seed, None);
        let col = p.columns.volcano.as_slice();
        let list = p.volcanoes();
        let want = col.iter().filter(|&&v| v >= VOLCANO_LISTED).count();
        assert_eq!(list.len(), want);
        for w in list.windows(2) {
            assert!(w[0].strength > w[1].strength || (w[0].strength == w[1].strength && w[0].cell < w[1].cell));
        }
        for v in &list {
            assert_eq!(v.strength, col[v.cell as usize]);
            assert_eq!(v.kind == VolcanoKind::Caldera, v.strength >= VOLCANO_CALDERA);
            assert_eq!(p.cell(v.cell).unwrap().volcano, v.strength);
        }
        // every hotspot centre (column 1.0) is a caldera at the head of the list
        if col.iter().any(|&v| v >= 1.0) {
            assert_eq!(list[0].kind, VolcanoKind::Caldera);
        }
        seen += list.len();
    }
    assert!(seen > 0, "no volcano listed on six planets");
}

/// requests/we-planet.md item 6: ARCHITECTURE.md section 3.1 lists every field of `Columns`, and nothing else,
/// so the column list cannot drift from the struct.
#[test]
fn architecture_lists_every_column() {
    const ARCH: &str = include_str!("../../../ARCHITECTURE.md");
    let start = ARCH.find("### 3.1 `we-planet` cell columns").expect("ARCHITECTURE.md section 3.1 exists");
    let rest = &ARCH[start..];
    // 3.1 ends at the next heading of any level, so the names in 3.2 are not read as columns
    let section = &rest[..rest.find("\n##").expect("a heading follows 3.1")];
    let list = section.split("Full field list:").nth(1).expect("section 3.1 has a full field list");
    let listed: Vec<&str> = list.split('`').skip(1).step_by(2).filter(|w| *w != "Resource").collect();
    let value = serde_json::to_value(&earth_planet().data().columns).unwrap();
    let mut fields: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
    let mut sorted = listed.clone();
    sorted.sort_unstable();
    fields.sort_unstable();
    assert_eq!(sorted, fields, "ARCHITECTURE.md 3.1 full field list vs we_planet::Columns");
}
