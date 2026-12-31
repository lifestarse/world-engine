//! Wave-2 gate (ARCHITECTURE.md 13): the planet model builds for seeds 0..29 with consistent
//! star, orbit, planet and sky numbers; plus the cross-service invariants of s02 section 6.

use we_contracts::genesis::{GenesisSpec, PlanetPreset};
use we_contracts::ports::PlanetCosmos;
use we_contracts::world::RefineLevel;
use we_core::id::WorldSeed;
use we_cosmos::assembly::{assemble, cell_region_id};
use we_cosmos::{
    CosmosConfig, CosmosError, CosmosResult, LifeService, Origin, PlanetCosmosService, PlanetModel,
};

fn svc() -> PlanetCosmosService {
    PlanetCosmosService::new(CosmosConfig {
        subdiv: 2,
        planet_cache: 4,
        card_cache: 4096,
        ..CosmosConfig::default()
    })
    .expect("a valid config")
}

fn spec(preset: PlanetPreset) -> GenesisSpec {
    GenesisSpec {
        planet_preset: preset,
        ..GenesisSpec::default()
    }
}

/// The genesis model of a seed with its biosphere at the snapshot year.
fn model_with_life(
    cosmos: &PlanetCosmosService,
    life: &LifeService,
    seed: WorldSeed,
    g: &GenesisSpec,
) -> CosmosResult<PlanetModel> {
    let r = cosmos.try_genesis_world(seed, g)?;
    let mut m = assemble(cosmos, &r)?;
    let year = m.window.snapshot;
    m.with_life(life, g, year)?;
    Ok(m)
}

#[test]
fn default_genesis_models_build() {
    let cosmos = svc();
    let life = LifeService::new();
    let g = GenesisSpec::default();
    for seed in 0..6u64 {
        let seed = WorldSeed(seed);
        let m = model_with_life(&cosmos, &life, seed, &g)
            .unwrap_or_else(|e| panic!("seed {seed:?}: {e}"));
        assert_eq!(m.consistency(), Vec::<String>::new(), "seed {seed:?}");
        assert_eq!(m.refs, cosmos.genesis_world(seed, &g).unwrap());
        assert!(m.conditions.has_life, "seed {seed:?}");
        let bio = m.biosphere.as_ref().expect("a genesis biosphere");
        assert!(!bio.species.is_empty() && bio.genesis);
        // Nobody is put there: they came of the life of the planet, and one of them can keep a fire.
        assert!(!bio.has_human(), "seed {seed:?}");
        assert!(
            (bio.species.iter()).any(|p| we_cosmos::life::keeps_fire(&m.conditions, p)),
            "seed {seed:?}"
        );
        assert!(m.calendar.weather_day_h > 0);
        assert!(m.window.born < m.window.snapshot);
        // The audit record verifies against a rebuilt model.
        let again = assemble(&svc_with(&g, seed), &m.refs).unwrap();
        assert_eq!(again.fingerprints, m.fingerprints, "seed {seed:?}");
        assert!(again.verify(&m.materialized()).is_ok());
        let c = m.cataclysm_planet(0.0);
        assert!(
            c.radius_km > 0.0
                && c.g > 0.0
                && (0.0..=1.0).contains(&c.ocean_fraction)
                && c.star.flux_w_m2 > 0.0
        );
        assert!(c
            .boundaries
            .iter()
            .all(|b| b.rate_mm_yr.is_finite() && b.rate_mm_yr >= 0.0));
        assert_eq!(c, m.cataclysm_planet(0.0));
        assert_eq!(c.validate(), Vec::<String>::new(), "seed {seed:?}");
        assert!(!c.regions.is_empty() && c.population() == 0.0);
        assert!(c
            .regions
            .iter()
            .all(|r| r.radius_km > 0.0 && r.coast_km >= 0.0 && r.lat.abs() <= 90.0));
        // Every cell of a landmass names that landmass's region; sea cells name none (REQ-COSMOS-10).
        for l in &m.planet.continents {
            let want = format!("r{}", l.id);
            assert!(
                l.cells
                    .iter()
                    .all(|&i| cell_region_id(&m.planet, i).as_deref() == Some(want.as_str())),
                "seed {seed:?} land {}",
                l.id
            );
        }
        for sea in m
            .planet
            .columns
            .sea
            .as_slice()
            .iter()
            .enumerate()
            .filter(|(_, s)| **s)
            .map(|(i, _)| i as u32)
        {
            assert_eq!(
                cell_region_id(&m.planet, sea),
                None,
                "seed {seed:?} sea cell {sea}"
            );
        }
        assert_eq!(cell_region_id(&m.planet, u32::MAX), None);
        assert!(
            c.regions.iter().all(|r| m
                .planet
                .continents
                .iter()
                .any(|l| format!("r{}", l.id) == r.id)),
            "seed {seed:?}"
        );
    }
}

fn svc_with(g: &GenesisSpec, seed: WorldSeed) -> PlanetCosmosService {
    let s = svc();
    s.try_genesis_world(seed, g)
        .expect("genesis world registers");
    s
}

#[test]
fn earth_and_generic_models_are_consistent() {
    let cosmos = svc();
    for seed in 0..4u64 {
        let seed = WorldSeed(seed);
        let r = cosmos
            .try_genesis_world(seed, &spec(PlanetPreset::Earth))
            .unwrap();
        let m = assemble(&cosmos, &r).unwrap();
        assert_eq!(m.origin, Origin::Earth);
        assert_eq!(m.consistency(), Vec::<String>::new());
        assert_eq!(m.system.home, "Earth");
        assert!(
            (m.conditions.solar_day_h - 24.0).abs() < 0.01
                && (m.conditions.year_days - 365.25).abs() < 0.5
        );
    }
    // Ordinary planets of the tree: every one with a sky system assembles consistently.
    let (mut built, mut no_sky) = (0, 0);
    for i in 0..30i64 {
        // The first star of the galaxy that has planets.
        let r = (0..10_000)
            .find_map(|star| {
                let of = cosmos.try_planets_of(WorldSeed(11), [i, i % 100, i % 1000, star]);
                of.unwrap().into_iter().next()
            })
            .unwrap();
        match assemble(&cosmos, &r) {
            Ok(m) => {
                built += 1;
                assert_eq!(m.origin, Origin::Generic);
                assert_eq!(m.consistency(), Vec::<String>::new(), "planet {i}");
                assert!(m.verify(&m.materialized()).is_ok());
            }
            Err(CosmosError::NoSky(_)) => no_sky += 1,
            Err(e) => panic!("planet {i}: {e}"),
        }
    }
    assert!(built >= 20, "built {built}, no sky {no_sky}");
}

#[test]
fn drift_is_detected() {
    let cosmos = svc();
    let r = cosmos
        .try_genesis_world(WorldSeed(1), &spec(PlanetPreset::Earth))
        .unwrap();
    let m = assemble(&cosmos, &r).unwrap();
    let mut rec = m.materialized();
    rec.model_version += 1;
    assert_eq!(m.verify(&rec), Err(CosmosError::Drift { what: "planet" }));
    let mut rec = m.materialized();
    rec.fingerprints.sky = rec.fingerprints.planet;
    assert_eq!(m.verify(&rec), Err(CosmosError::Drift { what: "sky" }));
    let json = serde_json::to_string(&m.materialized()).unwrap();
    assert!(json.contains("\"ref\""));
}

#[test]
fn ports_work_end_to_end() {
    let cosmos = svc();
    let life = LifeService::new();
    let g = spec(PlanetPreset::Earth);
    let seed = WorldSeed(42);
    let r = PlanetCosmos::genesis_world(&cosmos, seed, &g).unwrap();
    assert!(cosmos.may_host(&r).unwrap());
    let c = cosmos.conditions(&r).unwrap();
    let h = cosmos.planet(&r).unwrap();
    let card = h.card();
    assert_eq!(card.fingerprint, c.fingerprint);
    assert_eq!(card.cells, 162);
    let cell = h.nearest(10.0, 20.0);
    let info = h.cell(cell).expect("a cell");
    assert_eq!(info.cell, cell);
    assert!(h.cell(we_core::id::CellId(1_000_000)).is_none());
    let s = h.sample(10.0, 20.0);
    assert_eq!(s.is_land, s.elev_m > 0.0 || s.is_land);
    let patch = h.refine(10.0, 20.0, RefineLevel::City, 8);
    assert_eq!((patch.n, patch.elev_m.len(), patch.land.len()), (9, 81, 81));
    // Rows run from the north: the centre is the middle sample.
    assert!((patch.elev_m[40] - h.sample(10.0, 20.0).elev_m).abs() < 1.0e-6);
    let w = cosmos.window(&r).unwrap();
    let year = cosmos.snapshot_year(&r).unwrap().0;
    assert!(w.minds_from.unwrap().0 < year && year < w.life_until.unwrap().0);
    let bio = life.genesis_biosphere(&c, &g, year).unwrap();
    // The history of the Earth is given: its people are the template human, and nobody else.
    assert_eq!(bio.species, vec![we_cosmos::life::human_profile()]);
    // No life model finds humans by itself.
    assert!(!life.biosphere(&c, year).is_some_and(|b| b.has_human()));
    assert_eq!(cosmos.cache_info().limit, 4);
}

#[test]
fn determinism_across_services() {
    // Both must reckon it: a result kept by one would answer for the other.
    we_core::kept::reckon_all();
    let g = GenesisSpec::default();
    let (a, b) = (svc(), svc());
    // Its world is found soon, after a few that were turned down; the claim is exact, so one shows it.
    for seed in [306u64] {
        let seed = WorldSeed(seed);
        let (ra, rb) = (
            a.genesis_world(seed, &g).unwrap(),
            b.genesis_world(seed, &g).unwrap(),
        );
        assert_eq!(ra, rb);
        assert_eq!(a.conditions(&ra).unwrap(), b.conditions(&rb).unwrap());
        assert_eq!(a.far(&ra).unwrap(), b.far(&rb).unwrap());
    }
}

/// The wave-2 gate at the production subdivision (5). The search of a world with minds is most of its time, so few seeds;
/// it runs in the default `cargo test` like every other gate.
#[test]
fn default_genesis_models_build_at_subdivision_5() {
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: 5,
        planet_cache: 2,
        card_cache: 4096,
        ..CosmosConfig::default()
    })
    .unwrap();
    let life = LifeService::new();
    let g = GenesisSpec::default();
    for seed in 0..4u64 {
        let seed = WorldSeed(seed);
        let m = model_with_life(&cosmos, &life, seed, &g)
            .unwrap_or_else(|e| panic!("seed {seed:?}: {e}"));
        assert_eq!(m.consistency(), Vec::<String>::new(), "seed {seed:?}");
        assert!(m.conditions.has_life, "seed {seed:?}");
    }
}

#[test]
fn genesis_siblings_share_the_preset_star_and_orbit_system() {
    for (seed, preset) in [
        (0u64, PlanetPreset::Earth),
        (0, PlanetPreset::Random { host_age_gyr: 4.6 }),
        (5, PlanetPreset::Random { host_age_gyr: 4.6 }),
    ] {
        let cosmos = svc();
        let seed = WorldSeed(seed);
        let home = cosmos
            .try_genesis_world(seed, &spec(preset.clone()))
            .unwrap();
        let g = cosmos.resolve(&home).unwrap();
        let sys = g.orbits.clone().expect("a charted orbit system");
        let system = [home.path[0], home.path[1], home.path[2], home.path[3]];
        let listed = cosmos.try_planets_of(seed, system).unwrap();
        let fan = we_cosmos::fanout(
            seed,
            &[
                system[0] as u64,
                system[1] as u64,
                system[2] as u64,
                system[3] as u64,
            ],
        ) as usize;
        assert_eq!(listed.len(), sys.planets.len().min(fan), "{preset:?}");
        assert!(listed.contains(&home));
        let mut names = std::collections::BTreeSet::new();
        for r in &listed {
            let s = match cosmos.resolve(r) {
                // A giant of gas has no ground to resolve.
                Err(we_cosmos::CosmosError::NoGround) => continue,
                other => other.unwrap(),
            };
            assert_eq!(
                s.far.star.mass_sun, g.far.star.mass_sun,
                "{preset:?} {:?}",
                r.path
            );
            // A second star outside of the orbits lights the outer planets more.
            assert!((s.far.star.luminosity_sun - s.star.light_at(s.far.body.a_au)).abs() < 1e-9);
            assert_eq!(s.far.star.age_gyr, g.far.star.age_gyr);
            assert_eq!(s.star, g.star);
            if *r == home {
                continue;
            }
            assert_eq!(s.origin, Origin::Sibling);
            let name = s
                .system_body
                .clone()
                .expect("a listed sibling holds a body of the orbit system");
            let body = sys.planet(&name).unwrap();
            assert!(
                (s.far.body.a_au - body.a_au.clamp(0.01, 100.0)).abs() < 1e-9,
                "{name}"
            );
            assert!(names.insert(name));
        }
        // Siblings resolve the same in a fresh service (no dependence on call order).
        let other = svc();
        other
            .try_genesis_world(seed, &spec(preset.clone()))
            .unwrap();
        let last = listed
            .iter()
            .rev()
            .find(|r| cosmos.resolve(r).is_ok())
            .unwrap();
        assert_eq!(
            other.resolve(last).unwrap().far,
            cosmos.resolve(last).unwrap().far
        );
        // Another system of the same seed keeps its own star.
        let far_away = (0..1000)
            .filter(|star| *star != system[3])
            .find_map(|star| {
                let at = [system[0], system[1], system[2], star];
                let listed = cosmos.try_planets_of(seed, at).unwrap();
                listed.into_iter().find(|r| cosmos.resolve(r).is_ok())
            })
            .unwrap();
        assert_eq!(cosmos.resolve(&far_away).unwrap().origin, Origin::Generic);
    }
}

#[test]
fn bad_configs_are_refused_up_front() {
    for cfg in [
        CosmosConfig {
            subdiv: 12,
            ..CosmosConfig::default()
        },
        CosmosConfig {
            subdiv: 1,
            ..CosmosConfig::default()
        },
        CosmosConfig {
            planet_cache: 0,
            ..CosmosConfig::default()
        },
        CosmosConfig {
            card_cache: 0,
            ..CosmosConfig::default()
        },
    ] {
        assert!(
            matches!(PlanetCosmosService::new(cfg), Err(CosmosError::BadArg(_))),
            "{cfg:?}"
        );
    }
    assert!(PlanetCosmosService::new(CosmosConfig::default()).is_ok());
}

#[test]
fn model_drift_is_named() {
    let cosmos = svc();
    let r = cosmos
        .try_genesis_world(WorldSeed(1), &spec(PlanetPreset::Earth))
        .unwrap();
    let m = assemble(&cosmos, &r).unwrap();
    let mut rec = m.materialized();
    rec.fingerprints.model = rec.fingerprints.planet;
    assert_eq!(m.verify(&rec), Err(CosmosError::Drift { what: "model" }));
    let mut rec = m.materialized();
    rec.fingerprints.weather = rec.fingerprints.planet;
    assert_eq!(m.verify(&rec), Err(CosmosError::Drift { what: "weather" }));
}
