//! Tests of the political maps, history, coexistence, genesis homes and polities, and of the answers and refusals of the society port.

use super::*;
use crate::household::{HouseholdPack, JobSite};
use crate::surface::tests::earth;
use we_contracts::consistency::{home_setup_errors, population_errors};
use we_contracts::genesis::HomeSpec;
use we_contracts::scales::{Sense, Sex, Signal};
use we_contracts::world::{
    CellInfo, PlanetCard, PlanetColumns, PlanetRef, RefineLevel, RefinedPatch, SpeciesProfile,
    SurfaceSample,
};
use we_cosmos::SurfaceHandle;

pub(crate) fn handle() -> SurfaceHandle {
    SurfaceHandle::new((*earth()).clone())
}

pub(crate) fn conditions(h: &SurfaceHandle) -> PlanetConditions {
    let card = PlanetHandle::card(h);
    PlanetConditions {
        planet: PlanetRef {
            seed: WorldSeed(11),
            path: [0; 5],
            planet_id: we_core::id::PlanetId(3),
        },
        world_type: "terrestrial".into(),
        star_class: "G".into(),
        star_mass_sun: 1.0,
        star_age_gyr: 4.6,
        gravity_g: card.gravity_g,
        pressure_bar: card.pressure_bar,
        o2_bar: 0.21 * card.pressure_bar,
        t_surface_k: card.t_surface_k,
        sea_fraction: card.sea_fraction,
        land_fraction: card.land_fraction,
        ice_fraction: card.ice_fraction,
        hydrothermal_vents: false,
        solar_day_h: card.solar_day_h,
        year_days: card.year_days,
        has_life: true,
        land_plants: true,
        growth_kg_yr: 1.05e14,
        land_growth_kg_yr: 5.6e13,
        biosphere_from: Some(CosmicYear(1.0e9)),
        movers_from: Some(CosmicYear(3.4e9)),
        green_land_from: Some(CosmicYear(3.5e9)),
        minds_from: Some(CosmicYear(4.0e9)),
        life_until: None,
        dyings: 1.0,
        fingerprint: PlanetHandle::fingerprint(h),
        air_gas_constant: h.card.atmosphere.gas_constant(),
        air_cp_j_kg_k: h.card.atmosphere.heat_capacity(),
        lapse_k_per_km: h.planet.lapse_k_per_km,
        // The Earth's year: the polity year of the tests starts on 1 January, day 79 is the equinox.
        calendar: Some(we_contracts::world::PlanetCalendar {
            months: 12,
            equinox_offset_s: -(card.year_days - 79.0) * 86_400.0,
            obliquity_deg: 23.44,
            tidally_locked: false,
        }),
        draw: 0,
    }
}

fn profile(id: u64, human: bool, habitat: Habitat) -> SpeciesProfile {
    SpeciesProfile {
        species_id: SpeciesId(id),
        is_human: human,
        solo_mind: false,
        name: format!("sp{id}"),
        habitat,
        diet: prop(if human { "omnivore" } else { "filter" }),
        fire: human,
        density: 1.0,
        communication: we_contracts::scales::Communication::ALL[0],
        lifespan_y: 70.0,
        maturity_y: 16.0,
        o2_min_bar: 0.1,
        t_min_c: -15.0,
        t_max_c: 40.0,
        p_min_bar: 0.3,
        p_max_bar: 3.0,
        mass_kg: 70.0,
        coat_clo: 0.0,
        sex_system: we_contracts::scales::SexSystem::Two,
        manipulator: if human { 0.9 } else { 0.5 },
        tech_cap: if human { 16 } else { 9 },
        signals: vec![Signal::Speech],
        senses: BTreeMap::from([(Sense::Hearing, 8.0)]),
        night_eyes: false,
        pace: 1.0,
        run: habitat != Habitat::Water,
        swim: true,
        dig: false,
        mind: Default::default(),
    }
}

pub(crate) fn biosphere(c: &PlanetConditions, two: bool) -> Biosphere {
    let mut species = vec![profile(1, true, Habitat::Land)];
    if two {
        species.push(profile(2, false, Habitat::Water));
    }
    Biosphere {
        planet: c.planet.clone(),
        epoch: 0,
        year: CosmicYear(4.0e9),
        shares: if two { vec![0.8, 0.2] } else { vec![1.0] },
        species,
        genesis: false,
    }
}

fn engine() -> SocietyEngine {
    fed(Arc::new(NameService::default_service()))
}

/// An engine whose land bears the even food of the fixtures.
fn fed(names: Arc<NameService>) -> SocietyEngine {
    let mut e = SocietyEngine::new(names);
    e.surround(Around {
        food: Some(Arc::new(crate::geo::fixtures::EvenFood)),
        ..Around::default()
    });
    e
}

/// The port's view of a test world.
fn port<'a>(
    h: &'a dyn PlanetHandle,
    c: &'a PlanetConditions,
    b: &'a Biosphere,
    tech: &'a TechConfig,
) -> SocietyWorld<'a> {
    SocietyWorld {
        planet: h,
        conditions: c,
        biosphere: b,
        tech,
    }
}

/// The minds of the test planet are 345 years old, so a history is lived for 1345 years (`WINDOW` before them) and no longer.
const Y: f64 = 4.0e9 + 345.0;
/// Years of a chronicle: 900 000 of minds less some, so that the history begins afresh (`HORIZON_YEARS`) not long before.
const LATE: f64 = 4.0e9 + 895_000.0;

/// The head of the test homes: a woman of 30 of any species.
fn adult(_: &SpeciesProfile) -> Result<HeadFacts, String> {
    Ok(HeadFacts {
        age_years: 30.0,
        sex: Sex::Female,
        work_age_y: 12.0,
        partner_age_y: 17.0,
    })
}

/// The test planet with the given columns.
struct WithColumns<'a>(&'a SurfaceHandle, PlanetColumns);
impl PlanetHandle for WithColumns<'_> {
    fn card(&self) -> PlanetCard {
        PlanetHandle::card(self.0)
    }
    fn cell(&self, i: CellId) -> Option<CellInfo> {
        PlanetHandle::cell(self.0, i)
    }
    fn nearest(&self, lat: f64, lon: f64) -> CellId {
        PlanetHandle::nearest(self.0, lat, lon)
    }
    fn sample(&self, lat: f64, lon: f64) -> SurfaceSample {
        PlanetHandle::sample(self.0, lat, lon)
    }
    fn refine(&self, lat: f64, lon: f64, level: RefineLevel, n: u32) -> RefinedPatch {
        PlanetHandle::refine(self.0, lat, lon, level, n)
    }
    fn columns(&self) -> PlanetColumns {
        self.1.clone()
    }
    fn fingerprint(&self) -> we_core::canon::Hash128 {
        PlanetHandle::fingerprint(self.0)
    }
}

/// Water for every trade that needs it.
fn wet(_: f64, _: f64) -> bool {
    true
}

#[test]
fn political_map_is_consistent_deterministic_and_order_independent() {
    // Two engines are to come to the same by themselves.
    we_core::kept::reckon_all();
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let a = engine();
    let tech = TechConfig::default();
    let w = port(&h, &c, &b, &tech);
    let (m, lore) = a.political_map(&w, CosmicYear(Y), &[]).unwrap();
    assert_eq!(population_errors(&m), vec![]);
    assert_eq!(m.tech, TechTier::Medieval);
    assert!(
        m.population > 1_000_000,
        "a medieval Earth holds millions, got {}",
        m.population
    );
    assert!(
        m.countries.len() >= 2 && m.countries.len() < m.provinces.len(),
        "{} countries of {} provinces",
        m.countries.len(),
        m.provinces.len()
    );
    assert!(m.settlements.iter().all(|s| !s.name.is_empty()));
    assert_eq!(
        m.settlements
            .iter()
            .filter(|s| s.tier.as_str() == "capital")
            .count(),
        m.countries.len()
    );
    assert!(m.countries.iter().all(|k| m
        .settlements
        .iter()
        .any(|s| s.settlement_id == k.capital_id && s.country_id == Some(k.country_id))));
    assert_eq!(lore.states.len(), m.countries.len());
    let urban: u64 = m.settlements.iter().map(|s| s.urban).sum();
    assert!(urban > 0 && (urban as f64) < 0.5 * m.population as f64);
    // Another engine, queried in another order, answers the same.
    let later = CosmicYear(Y + 150.0);
    let m2 = a.political_map(&w, later, &[]).unwrap().0;
    let z = engine();
    assert_eq!(z.political_map(&w, later, &[]).unwrap().0, m2);
    assert_eq!(
        z.political_map(&w, CosmicYear(Y), &[]).unwrap(),
        (m.clone(), lore.clone())
    );
    assert_ne!(m2.population, m.population);
    assert_eq!(population_errors(&m2), vec![]);
    // Places.
    let big = m.settlements.iter().max_by_key(|s| s.urban).unwrap();
    let p = a
        .scene_point(
            &h,
            &m,
            &PlaceQuery {
                settlement_id: big.settlement_id,
                roll: 0.0,
            },
        )
        .unwrap();
    assert_eq!(
        (p.settlement_id, p.local_people, p.is_land),
        (big.settlement_id, big.urban, true)
    );
    let wild = a
        .scene_point(
            &h,
            &m,
            &PlaceQuery {
                settlement_id: big.settlement_id,
                roll: 0.999,
            },
        )
        .unwrap();
    assert!(wild.local_people <= RURAL_MAX_PEOPLE && wild.is_land);
    // The port refuses a bad roll and an unknown settlement instead of answering somewhere else.
    assert_eq!(
        a.scene_point(
            &h,
            &m,
            &PlaceQuery {
                settlement_id: big.settlement_id,
                roll: 1.0
            }
        ),
        Err(SocietyFault::BadRoll)
    );
    let nowhere = SiteId {
        cell: CellId(u32::MAX),
        nth: 0,
    };
    assert_eq!(
        a.scene_point(
            &h,
            &m,
            &PlaceQuery {
                settlement_id: nowhere,
                roll: 0.5
            }
        ),
        Err(SocietyFault::UnknownSettlement)
    );
    let empty = PoliticalMap {
        settlements: vec![],
        ..m.clone()
    };
    assert_eq!(
        a.point_at(&h, &empty, big.lat, big.lon),
        Err(SocietyFault::NoSettlement)
    );
    let at = a.point_at(&h, &m, big.lat, big.lon).unwrap();
    assert_eq!(
        (at.settlement_id, at.local_people),
        (big.settlement_id, big.urban)
    );
    // Trips: on foot, 1.4 km/h of elapsed time; none across the sea.
    let near = m
        .settlements
        .iter()
        .filter(|s| s.cell != big.cell && SocietyEngine::same_landmass(&h, big.cell, s.cell))
        .min_by(|x, y| {
            gc_km((x.lat, x.lon), (big.lat, big.lon), 6371.0).total_cmp(&gc_km(
                (y.lat, y.lon),
                (big.lat, big.lon),
                6371.0,
            ))
        })
        .unwrap();
    let t = a.trip(&h, &m, &at, near.settlement_id).unwrap();
    assert_eq!(t.mode, TravelMode::Foot);
    assert!((f64::from(t.minutes) - t.km / 1.4 * 60.0).abs() <= 1.0 && t.km > 0.0);
    let far = m
        .settlements
        .iter()
        .find(|s| !SocietyEngine::same_landmass(&h, big.cell, s.cell));
    if let Some(far) = far {
        assert!(a.trip(&h, &m, &at, far.settlement_id).is_err());
    }
}

#[test]
fn the_space_branch_needs_a_provider_and_asks_it_once() {
    use crate::civ::space::{tests::SyntheticTargets, TargetError};
    use std::sync::atomic::{AtomicU32, Ordering};
    #[derive(Debug, Default)]
    struct Counted(AtomicU32);
    impl TargetProvider for Counted {
        fn targets(&self, w: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            SyntheticTargets.targets(w)
        }
        fn minds(&self, w: &CivWorld, t: &SpaceTarget, y: f64) -> bool {
            SyntheticTargets.minds(w, t, y)
        }
    }
    #[derive(Debug)]
    struct Broken;
    impl TargetProvider for Broken {
        fn targets(&self, _: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError> {
            Err(TargetError("no sky".into()))
        }
        fn minds(&self, _: &CivWorld, _: &SpaceTarget, _: f64) -> bool {
            false
        }
    }
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let cfg = |space| {
        TechConfig::Chronicle(we_contracts::genesis::ChronicleConfig {
            space,
            ..Default::default()
        })
    };
    let (on, off) = (cfg(true), cfg(false));
    let world = |e: &SocietyEngine, tech: &TechConfig| {
        e.world(tech, &h, &c, &b, SocietyEngine::mode(tech, &[]).unwrap())
    };
    // No invented neighbourhood: without a provider the query fails, and a provider's error is passed on.
    assert!(matches!(
        world(&engine(), &on),
        Err(SocietyError::NoTargetProvider)
    ));
    assert!(
        matches!(world(&engine().with_targets(Arc::new(Broken)), &on), Err(SocietyError::Targets(e)) if e.0 == "no sky")
    );
    // The port reports both.
    let asked = port(&h, &c, &b, &on);
    let spec = GenesisSpec::default();
    let no_sky = SocietyFault::Targets("no sky".into());
    for (e, want) in [
        (engine(), SocietyFault::NoTargetProvider),
        (engine().with_targets(Arc::new(Broken)), no_sky.clone()),
    ] {
        assert_eq!(
            e.political_map(&asked, CosmicYear(Y), &[]).unwrap_err(),
            want
        );
        assert_eq!(
            e.genesis_home(&asked, &spec, CosmicYear(Y), &adult, None)
                .unwrap_err(),
            want
        );
    }
    assert_eq!(no_sky.to_string(), "space targets: no sky");
    // The branch is off by default: no provider is asked.
    let counted = Arc::new(Counted::default());
    assert!(world(&engine().with_targets(counted.clone()), &off).is_ok());
    assert_eq!(counted.0.load(Ordering::Relaxed), 0);
    // With a provider its targets reach the civilisation, and they are fetched once.
    let e = engine().with_targets(counted.clone());
    let w = world(&e, &on).unwrap_or_else(|x| panic!("{x}"));
    let CivMode::Chronicle { space: Some(s), .. } = &w.civ.mode else {
        panic!("space branch")
    };
    assert_eq!(*s.targets, SyntheticTargets.targets(&w.civ.world).unwrap());
    assert_eq!(w.civ.world.path, c.planet.path);
    assert!(world(&e, &on).is_ok());
    assert_eq!(counted.0.load(Ordering::Relaxed), 1);
}

#[test]
fn two_species_coexist_with_their_own_histories() {
    // Two engines are to come to the same by themselves.
    we_core::kept::reckon_all();
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, true);
    let e = engine();
    let tech = TechConfig::Fixed(TechTier::Bronze);
    let co = e
        .coexistence(&port(&h, &c, &b, &tech), CosmicYear(Y), &[])
        .unwrap();
    assert_eq!(co.species.len(), 2);
    assert_eq!(
        co,
        engine()
            .coexistence(&port(&h, &c, &b, &tech), CosmicYear(Y), &[])
            .unwrap()
    );
    let lead = &co.species[0];
    assert!(lead.sites > 0 && lead.states > 0 && lead.people > 0.0 && !lead.history.is_empty());
    // The lead layer is the one the port map is built from.
    let (_, lore) = e
        .political_map(&port(&h, &c, &b, &tech), CosmicYear(Y), &[])
        .unwrap();
    assert_eq!(lore.history, lead.history);
    assert!(co
        .contacts
        .windows(2)
        .all(|p| (p[0].a, p[0].b, p[0].prov_a, p[0].prov_b)
            < (p[1].a, p[1].b, p[1].prov_a, p[1].prov_b)));
    for k in &co.contacts {
        assert!(k.a < k.b && k.b < co.species.len() && k.cells > 0);
        assert!(k.prov_a < co.species[k.a].provinces && k.prov_b < co.species[k.b].provinces);
    }
    let cells: Vec<u32> = co.species.iter().map(|s| s.sites).collect();
    let p = co.pressure(0, 1, &cells);
    assert!((0.0..=1.0).contains(&p));
    assert_eq!(co.contacts.is_empty(), p == 0.0);
}

#[test]
fn two_species_add_up_through_the_port() {
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, true);
    let poor = engine();
    let bronze = TechConfig::Fixed(TechTier::Bronze);
    let (m, _) = poor
        .political_map(&port(&h, &c, &b, &bronze), CosmicYear(Y), &[])
        .unwrap();
    assert_eq!(population_errors(&m), vec![]);
    assert!(m.population > 0 && m.by_species.len() == 2);
    let water = m.by_species[1].people as f64 / m.population as f64;
    assert!(
        (water - 0.2).abs() < 0.02,
        "the second species keeps its share: {water}"
    );
    let genesis = Biosphere {
        genesis: true,
        ..b.clone()
    };
    assert_eq!(
        poor.political_map(&port(&h, &c, &genesis, &bronze), CosmicYear(Y), &[])
            .unwrap_err(),
        SocietyFault::GenesisBiosphere
    );
    let none = Biosphere {
        species: vec![],
        shares: vec![],
        ..b
    };
    assert_eq!(
        poor.political_map(&port(&h, &c, &none, &bronze), CosmicYear(Y), &[])
            .unwrap_err(),
        SocietyFault::NoSpecies
    );
}

#[test]
fn polity_world_continues_the_history() {
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let e = engine();
    let tech = TechConfig::Fixed(TechTier::Medieval);
    let (map, _) = e
        .political_map(&port(&h, &c, &b, &tech), CosmicYear(Y), &[])
        .unwrap();
    let mut w = e
        .polity_world_in(&tech, &h, &c, &b, CosmicYear(Y), &[])
        .unwrap();
    assert!(w.validate().is_empty(), "{:?}", w.validate());
    // same people as the map (rounding per settlement aside).
    let diff = (w.sim.world_population() as f64 - map.population as f64).abs();
    assert!(
        diff <= map.settlements.len() as f64 + 0.001 * map.population as f64,
        "{} vs {}",
        w.sim.world_population(),
        map.population
    );
    assert!(w.sim.alive().len() >= map.countries.len().min(1));
    w.advance(50.0).unwrap();
    assert!(w.validate().is_empty());
    assert!(e
        .polity_world_in(&tech, &h, &c, &b, CosmicYear(-1.0), &[])
        .is_err());
}

#[test]
fn genesis_home_passes_the_home_checks_at_every_tier() {
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let e = engine();
    let tech = TechConfig::default();
    let w = port(&h, &c, &b, &tech);
    for tier in [TechTier::Neolithic, TechTier::Medieval, TechTier::Modern] {
        let spec = GenesisSpec {
            tech: Some(tier),
            ..Default::default()
        };
        let (m, home, _) = e
            .genesis_home(&w, &spec, CosmicYear(Y), &adult, None)
            .unwrap();
        assert_eq!(population_errors(&m), vec![], "{tier:?}");
        assert_eq!(
            home_setup_errors(
                &HomeSpec {
                    species_id: SpeciesId(1),
                    tech: tier
                },
                &home,
                &m
            ),
            vec![],
            "{tier:?}"
        );
        assert_eq!(
            e.genesis_home(&w, &spec, CosmicYear(Y), &adult, None)
                .unwrap()
                .1,
            home
        );
        // The same history read at the home year and a generation later.
        assert_eq!(
            e.genesis_map(&w, &spec, CosmicYear(Y), CosmicYear(Y))
                .unwrap()
                .0,
            m
        );
        let (next, _) = e
            .genesis_map(&w, &spec, CosmicYear(Y), CosmicYear(Y + 25.0))
            .unwrap();
        assert_eq!(population_errors(&next), vec![]);
        let kept = next
            .countries
            .iter()
            .filter(|k| {
                m.countries
                    .iter()
                    .any(|o| o.country_id == k.country_id && o.name == k.name)
            })
            .count();
        assert!(
            kept * 2 >= m.countries.len(),
            "most countries survive 25 years: {kept} of {}",
            m.countries.len()
        );
        let home_city = next
            .settlements
            .iter()
            .find(|s| s.settlement_id == home.city_id)
            .unwrap();
        assert_eq!(home_city.name, home.point.settlement_name);
    }
    let (modern, _) = e
        .genesis_map(
            &w,
            &GenesisSpec {
                tech: Some(TechTier::Modern),
                ..Default::default()
            },
            CosmicYear(Y),
            CosmicYear(Y),
        )
        .unwrap();
    let (stone, _) = e
        .genesis_map(
            &w,
            &GenesisSpec {
                tech: Some(TechTier::Neolithic),
                ..Default::default()
            },
            CosmicYear(Y),
            CosmicYear(Y),
        )
        .unwrap();
    assert!(
        modern.population > 20 * stone.population,
        "{} vs {}",
        modern.population,
        stone.population
    );
    // F.4 step 2: the Modern genesis map carries the Earth 2026 land density.
    let s = crate::surface::tests::earth_surface();
    let land: f64 = (0..s.n)
        .filter(|i| !s.sea[*i])
        .map(|i| s.area_km2 * s.frac[i])
        .sum();
    let want = MODERN_PEOPLE * land / MODERN_LAND_KM2;
    assert!(
        (modern.population as f64 - want).abs() <= 1.0 + 1e-9 * want,
        "{} vs {want}",
        modern.population
    );
    let schedule = TechConfig::Schedule {
        initial: TechTier::Bronze,
        changes: vec![(Y as i64 - 10, TechTier::Iron)],
    };
    let wrong = GenesisSpec {
        tech: Some(TechTier::Bronze),
        ..Default::default()
    };
    assert_eq!(
        e.genesis_home(
            &port(&h, &c, &b, &schedule),
            &wrong,
            CosmicYear(Y),
            &adult,
            None
        )
        .unwrap_err(),
        SocietyFault::TechMismatch {
            want: TechTier::Bronze,
            have: TechTier::Iron
        }
    );
    let missing = GenesisSpec {
        species: Some(SpeciesId(99)),
        ..Default::default()
    };
    assert_eq!(
        e.genesis_home(&w, &missing, CosmicYear(Y), &adult, None)
            .unwrap_err(),
        SocietyFault::SpeciesMissing
    );
}

/// s05 8.10: the names on the map and in the genesis home come from the service the engine was given
/// (the one whose hash the snapshot stamps), not from a private default one.
#[test]
fn every_name_comes_from_the_given_names_service() {
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let spec = GenesisSpec::default();
    let tech = TechConfig::default();
    let w = port(&h, &c, &b, &tech);
    let (m, home, _) = engine()
        .genesis_home(&w, &spec, CosmicYear(Y), &adult, None)
        .unwrap();
    let kin = &home.people[0];
    // Another generator: it may not give the names the default one gave to these two.
    let taken = [
        m.settlements[0].name.to_lowercase(),
        kin.name.to_lowercase(),
    ];
    let svc = Arc::new(
        NameService::new(we_names::NamesSettings {
            reserved_substrings: taken.to_vec(),
            ..Default::default()
        })
        .unwrap(),
    );
    assert_ne!(
        svc.generator_hash().unwrap(),
        NameService::default_service().generator_hash().unwrap()
    );
    let e = fed(svc.clone());
    assert!(Arc::ptr_eq(e.names(), &svc));
    let (m2, home2, _) = e
        .genesis_home(&w, &spec, CosmicYear(Y), &adult, None)
        .unwrap();
    assert_eq!(
        (m2.population, m2.settlements.len(), home2.city_id),
        (m.population, m.settlements.len(), home.city_id),
        "only the names differ"
    );
    let names: Vec<&String> = m2
        .settlements
        .iter()
        .map(|s| &s.name)
        .chain(m2.provinces.iter().map(|p| &p.name))
        .chain(m2.countries.iter().map(|k| &k.name))
        .chain(home2.people.iter().map(|p| &p.name))
        .collect();
    for n in names {
        assert!(
            !taken.iter().any(|t| n.to_lowercase().contains(t.as_str())),
            "{n} is reserved in the given service ({taken:?})"
        );
    }
    assert_eq!(home2.people[0].person_id, kin.person_id);
}

/// The home belongs to the wanted species: the human on the Earth preset also where a native
/// outweighs them, the lead species elsewhere, and the named one wherever a species is named.
#[test]
fn the_genesis_home_is_placed_for_the_wanted_species() {
    use we_contracts::genesis::PlanetPreset;
    let h = handle();
    let c = conditions(&h);
    let native = SpeciesProfile {
        fire: true,
        tech_cap: 16,
        ..profile(2, false, Habitat::Land)
    };
    let b = Biosphere {
        species: vec![profile(1, true, Habitat::Land), native],
        shares: vec![0.3, 0.7],
        ..biosphere(&c, false)
    };
    let e = engine();
    let tech = TechConfig::default();
    let w = port(&h, &c, &b, &tech);
    for (planet_preset, species, want) in [
        (PlanetPreset::Earth, None, SpeciesId(1)),
        (PlanetPreset::Earth, Some(SpeciesId(2)), SpeciesId(2)),
        (PlanetPreset::default(), None, SpeciesId(2)),
        (PlanetPreset::default(), Some(SpeciesId(1)), SpeciesId(1)),
    ] {
        let spec = GenesisSpec {
            planet_preset,
            species,
            ..Default::default()
        };
        let (m, home, lore) = e
            .genesis_home(&w, &spec, CosmicYear(Y), &adult, None)
            .unwrap();
        assert_eq!(lore.species, Some(want), "{spec:?}");
        let city = m
            .settlements
            .iter()
            .find(|s| s.settlement_id == home.city_id)
            .unwrap();
        assert!(
            city.species
                .iter()
                .any(|x| x.species_id == want && x.people > 0),
            "{spec:?}: {:?}",
            city.species
        );
        // A map alone has no home, so it names no species.
        assert_eq!(
            e.genesis_map(&w, &spec, CosmicYear(Y), CosmicYear(Y))
                .unwrap()
                .1
                .species,
            None
        );
    }
}

/// The tier that was checked is the tier of the whole genesis world: a fire-less native with the
/// larger share does not pull the map, the home or the polity of a human genesis to the Neolithic.
#[test]
fn a_genesis_world_is_built_at_the_tier_of_its_own_species() {
    use we_contracts::genesis::PlanetPreset;
    let h = handle();
    let c = conditions(&h);
    let native = SpeciesProfile {
        fire: false,
        ..profile(2, false, Habitat::Land)
    };
    let b = Biosphere {
        species: vec![profile(1, true, Habitat::Land), native],
        shares: vec![0.3, 0.7],
        ..biosphere(&c, false)
    };
    let e = engine();
    let tech = TechConfig::default();
    let w = port(&h, &c, &b, &tech);
    let year = CosmicYear(Y);
    for (planet_preset, species) in [
        (PlanetPreset::Earth, None),
        (PlanetPreset::default(), Some(SpeciesId(1))),
    ] {
        let spec = GenesisSpec {
            planet_preset,
            species,
            tech: Some(TechTier::Medieval),
            ..Default::default()
        };
        let (m, home, lore) = e.genesis_home(&w, &spec, year, &adult, None).unwrap();
        assert_eq!(
            (m.tech, lore.species),
            (TechTier::Medieval, Some(SpeciesId(1))),
            "{spec:?}"
        );
        assert_eq!(
            home_setup_errors(
                &HomeSpec {
                    species_id: SpeciesId(1),
                    tech: TechTier::Medieval
                },
                &home,
                &m
            ),
            vec![],
            "{spec:?}"
        );
        assert_eq!(population_errors(&m), vec![]);
        // The tech timeline and the map of a later year agree with the home map.
        assert_eq!(
            e.genesis_tech(&w, &spec, year, Y as i64 + 100).unwrap(),
            (m.tech, vec![])
        );
        let (later, _) = e
            .genesis_map(&w, &spec, year, CosmicYear(Y + 25.0))
            .unwrap();
        assert_eq!(later.tech, m.tech);
        assert!(later
            .settlements
            .iter()
            .any(|s| s.settlement_id == home.city_id && s.name == home.point.settlement_name));
        // So does the polity world: the same settlements with the same people.
        let polity = e.genesis_polity_in(&tech, &h, &c, &b, &spec, year).unwrap();
        assert_eq!(polity.sim.geo.tier, m.tech);
        let diff = (polity.sim.world_population() as f64 - m.population as f64).abs();
        assert!(
            diff <= m.settlements.len() as f64 + 0.001 * m.population as f64,
            "{} vs {}",
            polity.sim.world_population(),
            m.population
        );
    }
    // The native comes first by its share. With no species asked for, the home is that of the first who stand at the
    // tier that is asked for, and both tiers have theirs.
    let home_of = |tech: TechTier, species: Option<u64>| {
        let spec = GenesisSpec {
            tech: Some(tech),
            species: species.map(SpeciesId),
            ..Default::default()
        };
        e.genesis_home(&w, &spec, year, &adult, None)
            .map(|(m, _, lore)| (m.tech, lore.species))
    };
    for (tier, who) in [(TechTier::Medieval, 1), (TechTier::Neolithic, 2)] {
        assert_eq!(home_of(tier, None), Ok((tier, Some(SpeciesId(who)))));
    }
    // Asked for by name, the native has no Medieval tier.
    assert_eq!(
        home_of(TechTier::Medieval, Some(2)).unwrap_err(),
        SocietyFault::TechByFire {
            species: SpeciesId(2),
            want: TechTier::Medieval,
            have: TechTier::Neolithic,
            why: FireLimit::NoFire
        }
    );
}

/// With no species asked for, the genesis species is the lead species of the maps: the first by share
/// that can settle the planet, not one that has no settlement on it.
#[test]
fn the_genesis_lead_species_can_settle_the_planet() {
    let h = handle();
    let c = conditions(&h);
    let nowhere = SpeciesProfile {
        t_min_c: 90.0,
        t_max_c: 100.0,
        ..profile(2, false, Habitat::Land)
    };
    let b = Biosphere {
        species: vec![profile(1, true, Habitat::Land), nowhere],
        shares: vec![0.3, 0.7],
        ..biosphere(&c, false)
    };
    let e = engine();
    let tech = TechConfig::default();
    let w = port(&h, &c, &b, &tech);
    let spec = GenesisSpec::default();
    let (m, home, lore) = e
        .genesis_home(&w, &spec, CosmicYear(Y), &adult, None)
        .unwrap();
    assert_eq!(lore.species, Some(SpeciesId(1)));
    assert_eq!(
        home_setup_errors(
            &HomeSpec {
                species_id: SpeciesId(1),
                tech: spec.tier()
            },
            &home,
            &m
        ),
        vec![]
    );
    // Asked for by name, it is refused instead of being replaced.
    let named = GenesisSpec {
        species: Some(SpeciesId(2)),
        tech: Some(TechTier::Neolithic),
        ..Default::default()
    };
    assert_eq!(
        e.genesis_home(&w, &named, CosmicYear(Y), &adult, None)
            .unwrap_err(),
        SocietyFault::NoSites
    );
    assert_eq!(
        e.genesis_home(&w, &spec, CosmicYear(f64::NAN), &adult, None)
            .unwrap_err(),
        SocietyFault::BadYear
    );
}

#[test]
fn genesis_follows_the_configured_tech_tier() {
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    // Schedule: the genesis map read after a scheduled change follows the schedule (s04b C.5: tech_tier
    // driven by WorldConfig.tech is the only tier source).
    let e = engine();
    let schedule = TechConfig::Schedule {
        initial: TechTier::Bronze,
        changes: vec![(Y as i64 + 10, TechTier::Iron)],
    };
    let sched = port(&h, &c, &b, &schedule);
    let spec = GenesisSpec {
        tech: Some(TechTier::Bronze),
        ..Default::default()
    };
    let (home, _) = e
        .genesis_map(&sched, &spec, CosmicYear(Y), CosmicYear(Y))
        .unwrap();
    assert_eq!(home.tech, TechTier::Bronze);
    let (later, _) = e
        .genesis_map(&sched, &spec, CosmicYear(Y), CosmicYear(Y + 25.0))
        .unwrap();
    assert_eq!(
        later.tech,
        TechTier::Iron,
        "the scheduled change at Y+10 is followed"
    );
    // The tech timeline of the same genesis world names the same step.
    let to = Y as i64 + 100;
    let timeline = (TechTier::Bronze, vec![(Y as i64 + 10, TechTier::Iron)]);
    assert_eq!(
        e.genesis_tech(&sched, &spec, CosmicYear(Y), to).unwrap(),
        timeline
    );
    let fixed = TechConfig::default();
    let iron = GenesisSpec {
        tech: Some(TechTier::Iron),
        ..Default::default()
    };
    assert_eq!(
        e.genesis_tech(&port(&h, &c, &b, &fixed), &iron, CosmicYear(Y), to)
            .unwrap(),
        (TechTier::Iron, vec![]),
        "Fixed: spec.tier() for the whole span"
    );
    assert_eq!(
        e.genesis_tech(&sched, &iron, CosmicYear(Y), to)
            .unwrap_err(),
        SocietyFault::TechMismatch {
            want: TechTier::Iron,
            have: TechTier::Bronze
        },
        "rule 6 holds for the timeline too"
    );
    assert_eq!(population_errors(&later), vec![]);
    // Rule 6 with the fire cap: a fire-less species cannot found a Medieval genesis world.
    let mut fireless = b.clone();
    fireless.species[0].fire = false;
    let medieval = GenesisSpec {
        tech: Some(TechTier::Medieval),
        ..Default::default()
    };
    assert_eq!(
        e.genesis_map(
            &port(&h, &c, &fireless, &fixed),
            &medieval,
            CosmicYear(Y),
            CosmicYear(Y)
        )
        .unwrap_err(),
        SocietyFault::TechByFire {
            species: SpeciesId(1),
            want: TechTier::Medieval,
            have: TechTier::Neolithic,
            why: FireLimit::NoFire
        }
    );
    // The other two causes, and the words of the port.
    let mut wet_lead = b.clone();
    wet_lead.species[0].habitat = Habitat::Water;
    let thin = PlanetConditions {
        o2_bar: 0.05,
        ..c.clone()
    };
    let why = |c: &PlanetConditions, b: &Biosphere| {
        e.genesis_tech(&port(&h, c, b, &fixed), &medieval, CosmicYear(Y), Y as i64)
            .unwrap_err()
    };
    for (fault, limit) in [
        (why(&c, &wet_lead), FireLimit::WaterHabitat),
        (why(&thin, &b), FireLimit::ThinOxygen),
    ] {
        assert_eq!(
            fault,
            SocietyFault::TechByFire {
                species: SpeciesId(1),
                want: TechTier::Medieval,
                have: TechTier::Neolithic,
                why: limit
            }
        );
        assert!(
            fault.to_string().contains("in every year")
                && fault.to_string().contains(&limit.to_string()),
            "{fault}"
        );
    }
    let stone = GenesisSpec {
        tech: Some(TechTier::Neolithic),
        ..Default::default()
    };
    assert_eq!(
        e.genesis_map(
            &port(&h, &c, &fireless, &fixed),
            &stone,
            CosmicYear(Y),
            CosmicYear(Y)
        )
        .unwrap()
        .0
        .tech,
        TechTier::Neolithic
    );
    // Chronicle: the chronicle's tier is the genesis tier; exactly one spec.tier() fits the year (rule 6:
    // the genesis search walks years upstream), instead of every tier being built as if Fixed.
    let chronicle = TechConfig::Chronicle(Default::default());
    let year = CosmicYear(LATE);
    let tiers = [
        TechTier::Neolithic,
        TechTier::Bronze,
        TechTier::Iron,
        TechTier::Medieval,
        TechTier::EarlyModern,
        TechTier::Industrial,
        TechTier::Modern,
    ];
    let mut fits = Vec::new();
    for t in tiers {
        match e.genesis_map(
            &port(&h, &c, &b, &chronicle),
            &GenesisSpec {
                tech: Some(t),
                ..Default::default()
            },
            year,
            year,
        ) {
            Ok((m, _)) => {
                assert_eq!(m.tech, t);
                fits.push(t);
            }
            Err(SocietyFault::TechMismatch { want, have }) => assert!(want == t && have != t),
            Err(other) => panic!("{t:?}: {other:?}"),
        }
    }
    assert_eq!(fits.len(), 1, "{fits:?}");
}

#[test]
fn genesis_counts_are_those_of_the_genesis_map() {
    // Two engines are to come to the same by themselves.
    we_core::kept::reckon_all();
    let h = handle();
    let c = conditions(&h);
    let b = Biosphere {
        genesis: true,
        ..biosphere(&c, true)
    };
    let home = CosmicYear(Y);
    let schedule = TechConfig::Schedule {
        initial: TechTier::Bronze,
        changes: vec![(Y as i64 + 10, TechTier::Iron)],
    };
    for (cfg, tier) in [
        (TechConfig::default(), TechTier::Medieval),
        (TechConfig::default(), TechTier::Modern),
        (schedule, TechTier::Bronze),
    ] {
        let spec = GenesisSpec {
            tech: Some(tier),
            ..Default::default()
        };
        // One engine answers only counts, the other only maps: neither leans on the other's caches.
        let (counting, mapping) = (engine(), engine());
        let w = port(&h, &c, &b, &cfg);
        let mut seen = Vec::new();
        for later in [0.0, 1.0, 25.0, 150.0] {
            let year = CosmicYear(Y + later);
            let n = counting.genesis_counts(&w, &spec, home, year).unwrap();
            let (m, lore) = mapping.genesis_map(&w, &spec, home, year).unwrap();
            assert_eq!(population_errors(&m), vec![], "{tier:?} +{later}");
            assert_eq!(n, GenesisCounts::of(&m, &lore), "{tier:?} +{later}");
            assert!(
                !n.countries.is_empty() && n.owners.len() == m.settlements.len(),
                "{tier:?} +{later}"
            );
            assert_eq!(
                n.countries.iter().map(|k| k.population).sum::<u64>() + m.unclaimed_population,
                m.population
            );
            assert_eq!(
                n.people.values().sum::<u64>(),
                m.population,
                "{tier:?} +{later}"
            );
            // The map is the same after a query for counts.
            assert_eq!(
                counting.genesis_map(&w, &spec, home, year).unwrap(),
                (m, lore),
                "{tier:?} +{later}"
            );
            seen.push(n);
        }
        assert_ne!(
            seen[0], seen[3],
            "{tier:?}: 150 years change the people or the borders"
        );
        // Read backwards the years answer the same.
        assert_eq!(
            counting.genesis_counts(&w, &spec, home, home).unwrap(),
            seen[0]
        );
        // The Modern anchor reads the home year once, not once per year asked.
        assert_eq!(
            lock(&counting.home_people).len(),
            usize::from(tier == TechTier::Modern)
        );
    }
    let e = engine();
    let tech = TechConfig::default();
    let w = port(&h, &c, &b, &tech);
    let spec = GenesisSpec::default();
    assert_eq!(
        e.genesis_counts(&w, &spec, home, CosmicYear(-1.0))
            .unwrap_err(),
        SocietyFault::BadYear
    );
    let missing = GenesisSpec {
        species: Some(SpeciesId(99)),
        ..Default::default()
    };
    assert_eq!(
        e.genesis_counts(&w, &missing, home, home).unwrap_err(),
        SocietyFault::SpeciesMissing
    );
    // The counts of another tech.
    let bronze = TechConfig::Schedule {
        initial: TechTier::Bronze,
        changes: vec![],
    };
    let of_bronze = GenesisSpec {
        tech: Some(TechTier::Bronze),
        ..Default::default()
    };
    let asked = port(&h, &c, &b, &bronze);
    assert_eq!(
        e.genesis_counts(&asked, &of_bronze, home, home),
        engine().genesis_counts(&asked, &of_bronze, home, home)
    );
    assert_eq!(
        e.genesis_counts(&asked, &spec, home, home).unwrap_err(),
        SocietyFault::TechMismatch {
            want: spec.tier(),
            have: TechTier::Bronze
        }
    );
    // A map without people has no countries and no owners; the counts say the same.
    let (w, mut r) = e
        .genesis_reading(&tech, &h, &c, &b, &spec, home, home)
        .unwrap();
    r.scripted_total = Some(0);
    let (empty, lore) = e.assemble(&w, home, &r);
    let n = r.genesis_counts(&w);
    assert!(
        empty.population == 0
            && n.countries.is_empty()
            && n.owners.is_empty()
            && n.people.is_empty()
            && n.urban.is_empty()
            && n.species.is_empty()
    );
    assert_eq!(
        n.reasons.len(),
        empty.settlements.len(),
        "the grid stands without people"
    );
    assert_eq!(GenesisCounts::of(&empty, &lore), n);
}

#[test]
fn genesis_polity_has_armies_and_wars() {
    // Two engines are to come to the same by themselves.
    we_core::kept::reckon_all();
    let h = handle();
    let c = conditions(&h);
    let b = Biosphere {
        genesis: true,
        ..biosphere(&c, false)
    };
    let e = engine();
    let tech = TechConfig::default();
    let spec = GenesisSpec::default();
    // A genesis biosphere has no polity through the generic query, but has one through the genesis query.
    assert_eq!(
        e.polity_world_in(&tech, &h, &c, &b, CosmicYear(Y), &[])
            .unwrap_err(),
        SocietyError::GenesisBiosphere
    );
    let (map, home, _) = e
        .genesis_home(&port(&h, &c, &b, &tech), &spec, CosmicYear(Y), &adult, None)
        .unwrap();
    let mut w = e
        .genesis_polity_in(&tech, &h, &c, &b, &spec, CosmicYear(Y))
        .unwrap();
    assert!(w.validate().is_empty(), "{:?}", w.validate());
    assert_eq!(w.year(), Y.floor() as Year);
    // The genesis map's population anchor.
    let diff = (w.sim.world_population() as f64 - map.population as f64).abs();
    assert!(
        diff <= map.settlements.len() as f64 + 0.001 * map.population as f64,
        "{} vs {}",
        w.sim.world_population(),
        map.population
    );
    // The home lies in a state of the polity world.
    let home_cell = map
        .settlements
        .iter()
        .find(|s| s.settlement_id == home.city_id)
        .unwrap()
        .cell;
    let home_state = w.state_of(home_cell.0).expect("the home is in a state");
    assert!(w.state_card(home_state).unwrap().army > 0.0);
    let armed = w
        .states(true)
        .into_iter()
        .filter(|s| w.state_card(*s).is_ok_and(|c| c.army > 0.0))
        .count();
    assert!(armed > 0);
    w.advance(100.0).unwrap();
    assert!(w.validate().is_empty(), "{:?}", w.validate());
    assert!(
        w.count(crate::polity::PKind::WarDeclared) > 0,
        "a century of a genesis world has some war"
    );
    // Deterministic.
    let mut again = e
        .genesis_polity_in(&tech, &h, &c, &b, &spec, CosmicYear(Y))
        .unwrap();
    again.advance(100.0).unwrap();
    assert_eq!(again.fingerprint(), w.fingerprint());
}

#[test]
fn history_runs_on_across_the_old_era_boundaries() {
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let e = engine();
    let tech = TechConfig::default();
    let w = e
        .world(&tech, &h, &c, &b, SocietyEngine::mode(&tech, &[]).unwrap())
        .unwrap();
    let sp = w.species[e.lead(&w, Y as i64)].id;
    let m0 = 4_000_000_000i64;
    // One run behind every year of the segment window: no restart at 4000-year marks.
    let o = e.origin(&w, sp, m0 + 3999);
    assert_eq!(
        o,
        HistoryOrigin {
            start: m0 - WINDOW,
            segment: m0,
            cause: RestartCause::MindsArrive
        }
    );
    for y in [m0, m0 + 4000, m0 + 8000, m0 + HORIZON_YEARS - 1] {
        assert_eq!(e.origin(&w, sp, y), o, "{y}");
    }
    // The cost cap is an explicit, reported restart on a grid fixed at the segment start.
    let far = e.origin(&w, sp, m0 + HORIZON_YEARS + 5);
    assert_eq!(
        far,
        HistoryOrigin {
            start: m0 - WINDOW + HORIZON_YEARS,
            segment: m0,
            cause: RestartCause::Horizon
        }
    );
    assert!(e.origin(&w, sp, m0 + HORIZON_YEARS).start + WINDOW <= m0 + HORIZON_YEARS);
    // Maps either side of an old era mark come from one history: the later run passes through the
    // earlier year's state.
    let (a, la) = e
        .political_map(
            &port(&h, &c, &b, &tech),
            CosmicYear((m0 + 3999) as f64),
            &[],
        )
        .unwrap();
    let (z, lz) = engine()
        .political_map(
            &port(&h, &c, &b, &tech),
            CosmicYear((m0 + 4000) as f64),
            &[],
        )
        .unwrap();
    assert_eq!(la.origin, lz.origin);
    assert_eq!(population_errors(&z), vec![]);
    let kept = z
        .countries
        .iter()
        .filter(|k| {
            a.countries
                .iter()
                .any(|o| o.country_id == k.country_id && o.capital_id == k.capital_id)
        })
        .count();
    assert!(
        kept * 10 >= a.countries.len() * 9,
        "one year later most countries stand: {kept} of {}",
        a.countries.len()
    );
    let geo = e.geo(&w, &w.species[e.lead(&w, m0 + 4000)], m0 + 4000).1;
    let mut run = Hist::new(e.hist_input(&w, &geo, sp, o.start, m0 + 4000));
    run.run_to(m0 + 3999);
    assert_eq!(run.print.hex(), la.history);
    run.run_to(m0 + 4000);
    assert_eq!(run.print.hex(), lz.history);
    // Schedule mode: a tier change restarts the run on the new grid, reported as such.
    let ch = m0 + 2500;
    let schedule = TechConfig::Schedule {
        initial: TechTier::Bronze,
        changes: vec![(ch, TechTier::Iron)],
    };
    let s = engine();
    let ws = s
        .world(
            &schedule,
            &h,
            &c,
            &b,
            SocietyEngine::mode(&schedule, &[]).unwrap(),
        )
        .unwrap();
    assert_eq!(
        s.origin(&ws, sp, ch + 10),
        HistoryOrigin {
            start: ch - WINDOW,
            segment: ch,
            cause: RestartCause::TechTier
        }
    );
    assert_eq!(s.origin(&ws, sp, ch - 10).cause, RestartCause::MindsArrive);
}

#[test]
fn chronicle_mode_scripts_the_population() {
    // Two engines are to come to the same by themselves.
    we_core::kept::reckon_all();
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let e = engine();
    let chronicle = TechConfig::Chronicle(Default::default());
    let year = CosmicYear(LATE);
    let (m, _) = e
        .political_map(&port(&h, &c, &b, &chronicle), year, &[])
        .unwrap();
    assert_eq!(population_errors(&m), vec![]);
    let (again, _) = engine()
        .political_map(&port(&h, &c, &b, &chronicle), year, &[])
        .unwrap();
    assert_eq!(again, m);
    assert!(m.population > 0, "minds have lived here for 895 000 years");
    // Before the minds: nobody, and the history says why.
    assert_eq!(
        e.political_map(&port(&h, &c, &b, &chronicle), CosmicYear(3.0e9), &[])
            .unwrap_err(),
        SocietyFault::HistoryUnavailable("the year lies outside the mind window".into())
    );
}

/// requests we-society 2: the port takes WorldConfig.tech per call: one engine answers for every tech, and the caches of
/// one leave the answers for another as they are.
#[test]
fn the_port_reads_the_world_tech() {
    // Two engines are to come to the same by themselves.
    we_core::kept::reckon_all();
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let e = engine();
    // A schedule, because the genesis queries read a Fixed tech of any tier as the tier of the spec.
    let bronze = TechConfig::Schedule {
        initial: TechTier::Bronze,
        changes: vec![],
    };
    let old = port(&h, &c, &b, &bronze);
    let (before, _) = e.political_map(&old, CosmicYear(Y), &[]).unwrap();
    assert_eq!(before.tech, TechTier::Bronze);
    let medieval = TechConfig::Fixed(TechTier::Medieval);
    let fresh = engine();
    let w = port(&h, &c, &b, &medieval);
    let (m, lore) = e.political_map(&w, CosmicYear(Y), &[]).unwrap();
    assert_eq!(m.tech, TechTier::Medieval);
    assert_eq!(
        fresh.political_map(&w, CosmicYear(Y), &[]).unwrap(),
        (m, lore)
    );
    // The genesis map, read at another year than the home's; the schedule has no such genesis.
    let spec = GenesisSpec {
        tech: Some(TechTier::Medieval),
        ..Default::default()
    };
    let later = CosmicYear(Y + 25.0);
    assert_eq!(
        e.genesis_map(&old, &spec, CosmicYear(Y), later)
            .unwrap_err(),
        SocietyFault::TechMismatch {
            want: TechTier::Medieval,
            have: TechTier::Bronze
        }
    );
    assert_eq!(
        e.genesis_map(&w, &spec, CosmicYear(Y), later).unwrap(),
        fresh.genesis_map(&w, &spec, CosmicYear(Y), later).unwrap()
    );
    // The polity worlds: the year, the states and their cards.
    let cards = |q: &dyn PolityQuery| {
        q.states(false)
            .into_iter()
            .map(|s| q.state_card(s).unwrap())
            .collect::<Vec<_>>()
    };
    let other = e
        .polity_world_in(&bronze, &h, &c, &b, CosmicYear(Y), &[])
        .unwrap();
    for (q, want) in [
        (
            e.genesis_polity(&w, &spec, CosmicYear(Y)).unwrap(),
            fresh
                .genesis_polity_in(&medieval, &h, &c, &b, &spec, CosmicYear(Y))
                .unwrap(),
        ),
        (
            e.polity(&w, CosmicYear(Y), &[]).unwrap(),
            fresh
                .polity_world_in(&medieval, &h, &c, &b, CosmicYear(Y), &[])
                .unwrap(),
        ),
    ] {
        assert_eq!((q.year(), want.year()), (Y as Year, Y as Year));
        assert!(!q.states(true).is_empty());
        assert_eq!(cards(&*q), cards(&want));
        assert_ne!(cards(&*q), cards(&other), "another tech gives other states");
    }
}

/// requests we-society 9: `polity` refuses a genesis biosphere (that world has `genesis_polity`) and
/// reads the gifts of the call: a gift it cannot parse is an error, not a world without the gift.
#[test]
fn the_port_polity_refuses_a_genesis_biosphere_and_a_bad_gift() {
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let genesis = Biosphere {
        genesis: true,
        ..b.clone()
    };
    let e = engine();
    let tech = TechConfig::default();
    assert_eq!(
        e.polity(&port(&h, &c, &genesis, &tech), CosmicYear(Y), &[])
            .err(),
        Some(SocietyFault::GenesisBiosphere)
    );
    let chronicle = TechConfig::Chronicle(Default::default());
    let bad = GiftKey::new("no_such_gift").unwrap();
    let fault = e
        .polity(&port(&h, &c, &b, &chronicle), CosmicYear(Y), &[bad])
        .err();
    assert!(
        matches!(&fault, Some(SocietyFault::Gift(why)) if why.contains("no_such_gift")),
        "{fault:?}"
    );
}

/// requests we-society 1: a genesis home that cannot be placed is an error through the port, not
/// a degenerate home.
#[test]
fn the_port_refuses_a_home_it_cannot_place() {
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let tech = TechConfig::default();
    let e = engine();
    let ask = |lived: Option<u32>| {
        let lived = move |_: &SpeciesProfile, _: f64, _: f64| lived;
        let test = HomeTest {
            days: 10,
            lived: &lived,
            water: &wet,
        };
        e.genesis_home(
            &port(&h, &c, &b, &tech),
            &GenesisSpec::default(),
            CosmicYear(Y),
            &adult,
            Some(&test),
        )
    };
    assert_eq!(
        ask(None).unwrap_err(),
        SocietyFault::NoHome,
        "places nobody knows are not taken"
    );
    // Nor is a place where the bodies die.
    assert_eq!(ask(Some(0)).unwrap_err(), SocietyFault::NoHome);
    assert_eq!(ask(Some(10)).unwrap().2.home_days, Some(10));
    let refuse = |p: &SpeciesProfile| Err::<HeadFacts, String>(format!("no head of {}", p.name));
    assert_eq!(
        e.genesis_home(
            &port(&h, &c, &b, &tech),
            &GenesisSpec::default(),
            CosmicYear(Y),
            &refuse,
            None
        )
        .unwrap_err(),
        SocietyFault::Head("no head of sp1".into())
    );
    let missing = GenesisSpec {
        species: Some(SpeciesId(99)),
        ..Default::default()
    };
    assert_eq!(
        e.genesis_home(
            &port(&h, &c, &b, &tech),
            &missing,
            CosmicYear(Y),
            &adult,
            None
        )
        .unwrap_err(),
        SocietyFault::SpeciesMissing
    );
}

/// \[NEW\] A relative settles in no town where the bodies do not live through the year: where only the home passes the test,
/// all live there.
#[test]
fn relatives_live_only_where_the_bodies_do() {
    let h = handle();
    let tech = TechConfig::default();
    let e = engine();
    let first = std::cell::Cell::new(None);
    let only_home = |_: &SpeciesProfile, lat: f64, lon: f64| {
        let home = first.get().unwrap_or((lat, lon));
        first.set(Some(home));
        Some(if home == (lat, lon) { 10 } else { 9 })
    };
    let everywhere = |_: &SpeciesProfile, _: f64, _: f64| Some(10);
    let away = |seed: u64, lived: &dyn Fn(&SpeciesProfile, f64, f64) -> Option<u32>| {
        let test = HomeTest {
            days: 10,
            lived,
            water: &wet,
        };
        let mut c = conditions(&h);
        c.planet.seed = WorldSeed(seed);
        let b = biosphere(&c, false);
        let (port, spec) = (port(&h, &c, &b, &tech), GenesisSpec::default());
        let (_, home, _) = e
            .genesis_home(&port, &spec, CosmicYear(Y), &adult, Some(&test))
            .unwrap();
        let far = |p: &&KnownPerson| p.settlement_id != home.city_id;
        home.people.iter().filter(far).count()
    };
    let mut far = 0;
    for seed in 0..8 {
        first.set(None);
        assert_eq!(away(seed, &only_home), 0, "seed {seed}");
        far += away(seed, &everywhere);
    }
    assert!(far > 0, "some relatives live in other towns");
}

/// requests we-society 9 and 12: the polity facade and the coexistence query of the port answer
/// what the engine's own polity world and coexistence answer.
#[test]
fn the_port_polity_facade_and_coexistence_follow_the_engine() {
    let h = handle();
    let c = conditions(&h);
    let b = Biosphere {
        genesis: true,
        ..biosphere(&c, false)
    };
    let tech = TechConfig::default();
    let e = engine();
    let spec = GenesisSpec::default();
    let w = port(&h, &c, &b, &tech);
    let (map, home, _) = e
        .genesis_home(&w, &spec, CosmicYear(Y), &adult, None)
        .unwrap();
    let mut q = e.genesis_polity(&w, &spec, CosmicYear(Y)).unwrap();
    let mut own = e
        .genesis_polity_in(&tech, &h, &c, &b, &spec, CosmicYear(Y))
        .unwrap();
    let home_cell = map
        .settlements
        .iter()
        .find(|s| s.settlement_id == home.city_id)
        .unwrap()
        .cell;
    let state = q.state_of(home_cell).expect("the home is in a state");
    assert_eq!(Some(state), own.state_of(home_cell.0));
    let card = q.state_card(state).unwrap();
    assert_eq!(card, PolityCard::from(&own.state_card(state).unwrap()));
    assert!(card.alive && card.army > 0.0 && card.population > 0);
    let ruled = own.sim.state(state).unwrap();
    assert_eq!(
        (card.ruler.figure, card.ruler.since, card.ruler.house),
        (ruled.ruler.fig, ruled.ruler.since, ruled.house)
    );
    assert_eq!(
        (card.language, card.faith, card.faith_kind.as_str()),
        (ruled.language, ruled.faith, own.faith_kind(ruled.faith))
    );
    assert!(q.advance(-1.0).is_err(), "time only runs forward");
    // The run starts with the people of the map and goes on from them.
    for s in &map.settlements {
        let n = q.settlement_people(s.settlement_id).unwrap();
        assert_eq!((n.people, n.kept), (s.population, 1.0), "{s:?}");
    }
    q.advance(30.0).unwrap();
    own.advance(30.0).unwrap();
    assert_eq!(q.year(), own.year());
    assert_eq!(q.states(true), own.states(true));
    let t0 = Y.floor();
    let events = q.events_for(PolityPlace::World, t0, t0 + 30.0).unwrap();
    assert_eq!(
        events,
        own.events_for(PolityPlace::World, t0, t0 + 30.0).unwrap()
    );
    assert!(!events.is_empty(), "thirty years of a world have events");
    // A known place answers; an unknown one is an error, not a quiet place.
    assert_eq!(
        q.events_for(PolityPlace::State(state), t0, t0 + 30.0)
            .unwrap(),
        own.events_for(PolityPlace::State(state), t0, t0 + 30.0)
            .unwrap()
    );
    for (place, fault) in [
        (
            PolityPlace::Settlement(u32::MAX),
            SocietyFault::UnknownSettlement,
        ),
        (
            PolityPlace::Province(u32::MAX),
            SocietyFault::Polity("unknown province 4294967295".into()),
        ),
        (
            PolityPlace::State(u32::MAX),
            SocietyFault::Polity("unknown state 4294967295".into()),
        ),
    ] {
        assert_eq!(q.events_for(place, t0, t0 + 30.0), Err(fault), "{place:?}");
    }
    let y = own.year() - 1;
    assert!(q.ledger(state, y).is_some() || !own.state_card(state).unwrap().alive);
    assert_eq!(q.ledger(state, y), own.ledger(state, y));
    assert!(q.state_card(u32::MAX).is_err());
    // The guards of a map settlement are those of its own card (s04 B.5), and those of a state are their
    // sum; a place with too few townspeople has none.
    let mut sums: BTreeMap<u32, u64> = BTreeMap::new();
    let mut lived = 0;
    for (i, s) in map.settlements.iter().enumerate() {
        let v = own.settlement(i as u32).unwrap();
        let guard = q.settlement_guard(s.settlement_id).unwrap();
        assert_eq!(
            (v.cell, guard),
            (s.cell.0, v.card.guard),
            "{:?}",
            s.settlement_id
        );
        assert!(
            v.urban >= 125 || guard == 0,
            "{} townspeople keep {guard} guards",
            v.urban
        );
        // The price of grain and what else the province gives are those of the same card.
        assert_eq!(
            q.settlement_grain(s.settlement_id).unwrap(),
            v.card.prices.grain
        );
        assert!(v.card.prices.grain > 0.0);
        let f = q.settlement_facts(s.settlement_id).unwrap();
        assert_eq!(
            (f.iron_price, f.goods),
            (v.card.prices.iron, own.sim.goods_index(v.province))
        );
        assert!(crate::geo::FAITH_KINDS.contains(&f.faith_kind.as_str()));
        assert_eq!(
            q.people_factor(s.settlement_id).unwrap(),
            PeopleFactor {
                moved: 1.0,
                lost: 1.0
            },
            "nothing came from outside"
        );
        // Their count is that of the same card, and no cataclysm has taken from it.
        let n = q.settlement_people(s.settlement_id).unwrap();
        assert_eq!(
            (n.people, n.urban, n.kept),
            (v.urban + v.rural, v.urban, 1.0)
        );
        lived += i64::from(n.people != s.population);
        assert_eq!(
            q.language_of(s.cell),
            Some(own.sim.geo.provs[v.province as usize].lang)
        );
        if let Some(o) = v.state {
            *sums.entry(o).or_default() += guard;
        }
    }
    for (o, sum) in &sums {
        assert_eq!(q.state_card(*o).unwrap().guard, *sum, "state {o}");
    }
    assert!(sums.values().any(|sum| *sum > 0));
    assert!(lived > 0, "thirty years change how many live somewhere");
    let nowhere = SiteId {
        cell: CellId(u32::MAX),
        nth: 0,
    };
    assert_eq!(
        q.settlement_guard(nowhere),
        Err(SocietyFault::UnknownSettlement)
    );
    assert_eq!(
        q.settlement_grain(nowhere),
        Err(SocietyFault::UnknownSettlement)
    );
    assert_eq!(
        q.settlement_facts(nowhere).unwrap_err(),
        SocietyFault::UnknownSettlement
    );
    assert_eq!(
        q.people_factor(nowhere).unwrap_err(),
        SocietyFault::UnknownSettlement
    );
    assert_eq!(
        q.settlement_people(nowhere).unwrap_err(),
        SocietyFault::UnknownSettlement
    );
    assert_eq!(q.language_of(nowhere.cell), None);
    // Every province with a settlement is there, at the cell of a settlement of its own.
    let spots = q.provinces();
    assert_eq!(
        spots.len(),
        map.provinces
            .iter()
            .filter(|p| !p.settlement_ids.is_empty())
            .count()
    );
    assert!(spots.windows(2).all(|x| x[0].id < x[1].id));
    assert!(spots.iter().all(|x| map
        .settlements
        .iter()
        .any(|s| s.cell == x.cell && s.province_id.0 == x.id)));
    // What is fed reaches the place it is about, in the next step and once.
    let home_site = map
        .settlements
        .iter()
        .find(|s| s.settlement_id == home.city_id)
        .unwrap();
    let struck = we_contracts::polity::ProvinceInput {
        deaths: 0.2,
        ..Default::default()
    };
    q.feed(PolityYearInput {
        provinces: BTreeMap::from([(home_site.province_id.0, struck)]),
        ..Default::default()
    });
    q.advance(1.0).unwrap();
    let after = q.people_factor(home_site.settlement_id).unwrap().lost;
    assert!((after - 0.8).abs() < 1e-12, "{after}");
    q.advance(1.0).unwrap();
    let later = q.people_factor(home_site.settlement_id).unwrap().lost;
    // Those who are left have the land of the dead: the gap closes as they grow on it, and no faster than on free land.
    let pace = crate::people::pace(own.sim.cfg.maturity_y);
    let grown = |share: f64| {
        let fed = crate::people::fed_on(share, 1.0, crate::hist::par::FREE_LAND, 1.0);
        crate::people::growth(fed, pace)
    };
    assert!((later - after * grown(after)).abs() < 1e-9, "{later}");
    assert!(grown(after) > 1.0 && grown(after) < grown(0.0), "{later}");
    // Coexistence (s04 8.9) through the port.
    let two = biosphere(&c, true);
    let bronze = TechConfig::Fixed(TechTier::Bronze);
    let co = e
        .coexistence(&port(&h, &c, &two, &bronze), CosmicYear(Y), &[])
        .unwrap();
    assert_eq!(co.species.len(), 2);
    assert_eq!(
        e.coexistence(&port(&h, &c, &b, &bronze), CosmicYear(Y), &[])
            .unwrap_err(),
        SocietyFault::GenesisBiosphere
    );
}

/// The numbers of the polity port are those of the genesis map of the same world (DECISIONS.md 52): a
/// settlement number is the index in its settlements, a province number its `ProvinceId`.
#[test]
fn the_place_numbers_of_the_polity_port_are_those_of_the_genesis_map() {
    let h = handle();
    let c = conditions(&h);
    let b = Biosphere {
        genesis: true,
        ..biosphere(&c, false)
    };
    let tech = TechConfig::default();
    let e = engine();
    let spec = GenesisSpec::default();
    let w = port(&h, &c, &b, &tech);
    let (map, _, _) = e
        .genesis_home(&w, &spec, CosmicYear(Y), &adult, None)
        .unwrap();
    let q = e.genesis_polity(&w, &spec, CosmicYear(Y)).unwrap();
    let own = e
        .genesis_polity_in(&tech, &h, &c, &b, &spec, CosmicYear(Y))
        .unwrap();
    for (i, s) in map.settlements.iter().enumerate() {
        let v = own.settlement(i as u32).unwrap();
        assert_eq!(
            (v.cell, v.province),
            (s.cell.0, s.province_id.0),
            "settlement {i}"
        );
    }
    let states = q.states(true);
    assert!(!states.is_empty());
    for id in states {
        let card = q.state_card(id).unwrap();
        let capital = map
            .settlements
            .get(card.capital as usize)
            .unwrap_or_else(|| panic!("state {id}: no settlement {}", card.capital));
        assert!(
            card.provinces.contains(&capital.province_id.0),
            "state {id}: the capital lies in {:?}, not in {:?}",
            capital.province_id,
            card.provinces
        );
        for p in &card.provinces {
            assert!(
                map.provinces.iter().any(|x| x.province_id.0 == *p),
                "state {id}: province {p} is not on the map"
            );
        }
    }
    // The ranges end where the map ends.
    let (t0, t1) = (Y.floor(), Y.floor() + 1.0);
    let (last_s, last_p) = (
        map.settlements.len() as u32 - 1,
        map.provinces.iter().map(|p| p.province_id.0).max().unwrap(),
    );
    assert!(q
        .events_for(PolityPlace::Settlement(last_s), t0, t1)
        .is_ok());
    assert_eq!(
        q.events_for(PolityPlace::Settlement(last_s + 1), t0, t1),
        Err(SocietyFault::UnknownSettlement)
    );
    assert!(q.events_for(PolityPlace::Province(last_p), t0, t1).is_ok());
    assert!(q
        .events_for(PolityPlace::Province(last_p + 1), t0, t1)
        .is_err());
}

/// requests we-society 3: columns the planet gets wrong are refused through the port, not patched up,
/// and the refusal is not remembered for the planet.
#[test]
fn the_port_refuses_a_planet_with_broken_columns() {
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let tech = TechConfig::default();
    let spec = GenesisSpec::default();
    let e = engine();
    let whole = WithColumns(&h, PlanetHandle::columns(&h));
    let mut short = WithColumns(&h, PlanetHandle::columns(&h));
    short.1.iron.pop();
    let w = SocietyWorld {
        planet: &short,
        conditions: &c,
        biosphere: &b,
        tech: &tech,
    };
    let faults = [
        e.political_map(&w, CosmicYear(Y), &[]).err(),
        e.genesis_home(&w, &spec, CosmicYear(Y), &adult, None).err(),
        e.genesis_map(&w, &spec, CosmicYear(Y), CosmicYear(Y)).err(),
        e.genesis_tech(&w, &spec, CosmicYear(Y), Y as i64 + 100)
            .err(),
        e.polity(&w, CosmicYear(Y), &[]).err(),
        e.genesis_polity(&w, &spec, CosmicYear(Y)).err(),
        e.coexistence(&w, CosmicYear(Y), &[]).err(),
    ];
    for (i, f) in faults.iter().enumerate() {
        assert!(
            matches!(f, Some(SocietyFault::Planet(why)) if why.contains("one entry per cell in every column")),
            "query {i}: {f:?}"
        );
    }
    assert_eq!(
        e.genesis_tech(
            &SocietyWorld {
                planet: &whole,
                ..w
            },
            &spec,
            CosmicYear(Y),
            Y as i64 + 100
        ),
        Ok((spec.tier(), vec![]))
    );
}

/// F.5: a key of the household pack that is no contract key is a fault of the pack for the head, the
/// relatives and the belongings alike. (The engine always draws from the built-in pack, whose keys are
/// valid, so the rule itself is tested.)
#[test]
fn a_bad_key_of_the_household_pack_is_refused() {
    use crate::household::PackError;
    assert_eq!(pack_key::<PropKey>("salt_boiler"), Ok(prop("salt_boiler")));
    for bad in ["Smith", "salt boiler", ""] {
        let fault = PackError::BadKey {
            pack: "builtin".into(),
            key: bad.into(),
        };
        assert_eq!(pack_key::<PropKey>(bad), Err(fault.clone()));
        assert_eq!(pack_key::<GoodId>(bad), Err(fault.clone()));
        assert_eq!(
            SocietyFault::from(SocietyError::from(fault.clone())),
            SocietyFault::Household(fault.to_string())
        );
    }
}

/// truth:T3: the working known people of a genesis home (relatives, friend, neighbour, landlord) carry
/// the job drawn for them from the rows open where they live (the reasons of the lore, the rank of the
/// urban population, the town flag, the ground around it), and the colleague and the boss a job of the head's workplace;
/// children and grandparents carry none.
#[test]
fn known_people_of_a_home_have_occupations() {
    use crate::geo::{ground_at, Ground};
    use crate::household::{coworker_job, known_person_works, person_job, works_with_head};
    let h = handle();
    let base = conditions(&h);
    let e = engine();
    let tech = TechConfig::default();
    let tiers =
        [TechTier::Neolithic, TechTier::Medieval, TechTier::Modern].map(|tier| (11, Y, tier));
    // More homes, soon after the minds arrive (the shortest history), until each wrong argument below
    // would have been noticed.
    let more = (1..=24).map(|seed| (seed, 4.0e9 + 50.0, TechTier::Medieval));
    let mut noticed = [0usize; 5];
    // Kin whose trade is that of the home where a draw of their own would have given another.
    let mut learned = 0usize;
    let pace = 1.0 / crate::people::pace(profile(1, true, Habitat::Land).maturity_y);
    for (n, (seed, year, tier)) in tiers.into_iter().chain(more).enumerate() {
        if n >= tiers.len() && learned > 0 && noticed.iter().all(|k| *k > 0) {
            break;
        }
        let c = PlanetConditions {
            planet: PlanetRef {
                seed: WorldSeed(seed),
                ..base.planet.clone()
            },
            ..base.clone()
        };
        let b = biosphere(&c, false);
        let spec = GenesisSpec {
            tech: Some(tier),
            ..Default::default()
        };
        let (map, home, lore) = e
            .genesis_home(
                &port(&h, &c, &b, &tech),
                &spec,
                CosmicYear(year),
                &adult,
                None,
            )
            .unwrap();
        let place = |id: SiteId| {
            let at = map
                .settlements
                .iter()
                .find(|s| s.settlement_id == id)
                .unwrap();
            (
                at,
                tier_of(at.urban).rank(),
                lore.site_reasons[&id].as_slice(),
            )
        };
        let (home_at, home_rank, home_reasons) = place(home.city_id);
        let home_ground = ground_at(&h, home_at.lat, home_at.lon, home_reasons);
        let site = |rank: usize, in_town: bool| JobSite {
            tier: tier.index() as u8,
            rank,
            in_town,
            reasons: home_reasons,
            ground: &home_ground,
        };
        let job = |k: &KnownPerson, at: JobSite<'_>| {
            person_job(polity_seed(&c, &b), k.person_id, &at).unwrap()
        };
        assert_eq!(home.holder, None, "a woman of 30 holds her home herself");
        // The kind of the home place tells the household's own flag.
        assert_eq!(
            home.in_town,
            !matches!(home.city_kind.as_str(), "suburb" | "countryside")
        );
        for r in ["friend", "neighbour", "colleague", "boss"] {
            assert!(
                home.people.iter().any(|k| k.relation.as_str() == r),
                "every home knows a {r}"
            );
        }
        for k in &home.people {
            let relation = k.relation.as_str();
            // Kin have their age on record: a trade is learned at home, so whoever of them lives there and works has the
            // trade of the home; the child and the old do not work.
            if k.age_years.is_some() && k.settlement_id == home.city_id {
                assert!(
                    k.occupation.as_ref().is_none_or(|o| *o == home.occupation),
                    "seed {seed} {tier:?} {relation}: {:?} in a home of a {:?}",
                    k.occupation,
                    home.occupation
                );
                let age = k.age_years.unwrap_or(0.0);
                assert!(
                    k.occupation.is_none() || age >= crate::village::KEEPS_HOUSE_Y * pace,
                    "{tier:?} {relation} works at {age}"
                );
                learned += usize::from(
                    k.occupation.is_some()
                        && job(k, site(home_rank, k.in_town)) != home.occupation.as_str(),
                );
                continue;
            }
            assert_eq!(
                k.occupation.is_some(),
                known_person_works(relation),
                "{tier:?} {relation}: {:?}",
                k.occupation
            );
            assert!(
                k.occupation.is_some()
                    || !matches!(
                        relation,
                        "friend" | "neighbour" | "landlord" | "colleague" | "boss"
                    ),
                "{tier:?} {relation} has no job"
            );
            let Some(o) = &k.occupation else { continue };
            let (at, rank, reasons) = place(k.settlement_id);
            let town = k.in_town;
            assert!(
                k.settlement_id != home.city_id || town == home.in_town,
                "{tier:?} {relation} lives beside the home"
            );
            assert!(
                k.settlement_id == home.city_id || !town || at.urban > 0,
                "{tier:?} {relation} lives in a town without townspeople"
            );
            let ground: BTreeSet<Ground> = ground_at(&h, at.lat, at.lon, reasons);
            let here = JobSite {
                reasons,
                ground: &ground,
                ..site(rank, town)
            };
            let open: Vec<(&str, &str)> = HouseholdPack::builtin()
                .job_rows(&here)
                .into_iter()
                .map(|(j, _)| (j.occupation.as_str(), j.workplace.as_str()))
                .collect();
            assert!(
                open.iter().any(|(j, _)| *j == o.as_str()),
                "{tier:?} {relation}: {o:?} is not a job open in {} ({open:?})",
                at.name
            );
            if works_with_head(relation) {
                let work = home.workplace.as_str();
                assert_eq!(
                    k.settlement_id, home.city_id,
                    "{tier:?} {relation} works with the head"
                );
                assert!(
                    open.contains(&(o.as_str(), work)),
                    "{tier:?} {relation}: {o:?} is not a job at the {work} of the head ({open:?})"
                );
                let want = coworker_job(polity_seed(&c, &b), k.person_id, &here, work).unwrap();
                assert_eq!(o.as_str(), want, "seed {seed} {tier:?} {relation}");
                noticed[4] += usize::from(job(k, here).as_str() != o.as_str());
                continue;
            }
            assert_eq!(
                o.as_str(),
                job(k, here),
                "seed {seed} {tier:?} {relation} in {}",
                at.name
            );
            let wrong = [
                job(k, JobSite { rank: 0, ..here }),
                job(
                    k,
                    JobSite {
                        reasons: &[],
                        ..here
                    },
                ),
                job(
                    k,
                    JobSite {
                        in_town: !town,
                        ..here
                    },
                ),
                job(k, site(home_rank, town)),
            ];
            for (seen, w) in noticed.iter_mut().zip(&wrong) {
                *seen += usize::from(w.as_str() != o.as_str());
            }
        }
        if n < tiers.len() {
            assert_eq!(
                e.genesis_home(
                    &port(&h, &c, &b, &tech),
                    &spec,
                    CosmicYear(year),
                    &adult,
                    None
                )
                .unwrap()
                .1,
                home,
                "deterministic"
            );
        }
    }
    assert!(noticed.iter().all(|k| *k > 0), "people whose job tells a wrong rank, reasons, town flag, place, a job apart from the head's workplace: {noticed:?}");
    assert!(
        learned > 0,
        "kin whose trade is told from a draw of their own"
    );
}

/// A child of five does not earn: the home and its trade are a parent's, who lives there.
#[test]
fn the_home_of_a_child_is_held_by_a_parent() {
    let h = handle();
    let base = conditions(&h);
    let tech = TechConfig::default();
    let e = engine();
    let child = |p: &SpeciesProfile| {
        adult(p).map(|f| HeadFacts {
            age_years: 5.0,
            ..f
        })
    };
    for seed in 1..=4 {
        let c = PlanetConditions {
            planet: PlanetRef {
                seed: WorldSeed(seed),
                ..base.planet.clone()
            },
            ..base.clone()
        };
        let b = biosphere(&c, false);
        let (_, home, _) = e
            .genesis_home(
                &port(&h, &c, &b, &tech),
                &GenesisSpec::default(),
                CosmicYear(4.0e9 + 50.0),
                &child,
                None,
            )
            .unwrap();
        let holder = home
            .people
            .iter()
            .find(|k| Some(k.person_id) == home.holder)
            .expect("a parent holds the home");
        assert!(
            matches!(holder.relation.as_str(), "mother" | "father"),
            "seed {seed}: {}",
            holder.relation.as_str()
        );
        assert_eq!(
            (holder.settlement_id, holder.in_town),
            (home.city_id, home.in_town),
            "seed {seed}"
        );
        assert_eq!(
            holder.occupation,
            Some(home.occupation.clone()),
            "seed {seed}"
        );
        assert!(home.people.iter().all(|k| !matches!(
            k.relation.as_str(),
            "husband" | "wife" | "partner" | "son" | "daughter" | "colleague" | "boss"
        )));
    }
}

/// Persons live on land. A lead species of the sea leaves the home to the next species; asked for by name it is refused.
#[test]
fn a_lead_species_of_the_sea_leaves_the_home_to_the_next_one() {
    let h = handle();
    let c = conditions(&h);
    let mut columns = PlanetHandle::columns(&h);
    // Without lakes the people of the water settle the sea alone.
    columns.lake.iter_mut().for_each(|x| *x = false);
    let dry = WithColumns(&h, columns);
    let b = Biosphere {
        species: vec![
            profile(1, true, Habitat::Land),
            profile(2, false, Habitat::Water),
        ],
        shares: vec![0.3, 0.7],
        ..biosphere(&c, false)
    };
    let e = engine();
    let tech = TechConfig::default();
    let w = port(&dry, &c, &b, &tech);
    let spec = GenesisSpec {
        tech: Some(TechTier::Neolithic),
        ..Default::default()
    };
    let year = CosmicYear(Y);
    assert_eq!(
        e.genesis_map(&w, &spec, year, year)
            .unwrap()
            .0
            .by_species
            .iter()
            .max_by_key(|s| s.people)
            .unwrap()
            .species_id,
        SpeciesId(2),
        "the sea leads"
    );
    let (map, home, lore) = e.genesis_home(&w, &spec, year, &adult, None).unwrap();
    assert_eq!(lore.species, Some(SpeciesId(1)));
    assert!(home.point.is_land);
    // The species of the lore gives the same map to every later query.
    let named = GenesisSpec {
        species: lore.species,
        ..spec.clone()
    };
    let n = e.genesis_counts(&w, &named, year, year).unwrap();
    assert_eq!(n, GenesisCounts::of(&map, &lore));
    assert!(n.people.keys().all(|s| n.owners.contains_key(s)));
    let sea = GenesisSpec {
        species: Some(SpeciesId(2)),
        ..spec
    };
    let fault = e.genesis_home(&w, &sea, year, &adult, None).unwrap_err();
    assert_eq!(
        fault,
        SocietyFault::NoLandHome {
            species: SpeciesId(2),
            water: true
        }
    );
    assert!(
        fault.to_string().contains("it lives in water: true"),
        "{fault}"
    );
}

/// A harbour of the map 154 km from the sea, in a desert: herders, and nobody who needs water, wood or a field.
#[test]
fn a_desert_town_far_from_the_sea_has_no_fisher() {
    let reasons = [Reason::Harbor];
    let ground = crate::geo::ground_at(
        &crate::geo::tests::Shore("desert"),
        0.0,
        154.0 / 111.195,
        &reasons,
    );
    for tier in TechTier::ALL.iter().map(|t| t.index() as u8) {
        for in_town in [false, true] {
            let rows = HouseholdPack::builtin().job_rows(&JobSite {
                tier,
                rank: 3,
                in_town,
                reasons: &reasons,
                ground: &ground,
            });
            let jobs: BTreeSet<&str> = rows.iter().map(|(j, _)| j.occupation.as_str()).collect();
            for o in [
                "fisher",
                "docker",
                "woodcutter",
                "beekeeper",
                "farmer",
                "ploughman",
                "farm_worker",
            ] {
                assert!(!jobs.contains(o), "tier {tier}, in town {in_town}: {o}");
            }
            assert_eq!(
                jobs.contains("herder"),
                tier <= 4,
                "tier {tier}, in town {in_town}"
            );
        }
    }
}

/// Colonies, contacts and the empire are those of the asked year: a colony lives from its start to its end and is free from
/// its secession on; a contact lasts from the first meeting.
#[test]
fn the_space_lore_is_that_of_the_year() {
    use crate::civ::chronicle::{CivEvent, Colony};
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let e = engine();
    let chronicle = TechConfig::Chronicle(Default::default());
    let w = e
        .world(
            &chronicle,
            &h,
            &c,
            &b,
            SocietyEngine::mode(&chronicle, &[]).unwrap(),
        )
        .unwrap_or_else(|x| panic!("{x}"));
    // The branch is off: nothing.
    assert_eq!(space_lore(&w, Y as Year), SpaceLore::default());
    let (_, start) = w.civ.epoch_of(Y).unwrap();
    let mut ch = Chronicle::clone(&w.civ.chronicle(0).unwrap());
    ch.colonies = vec![Colony {
        to: 77,
        system: 1,
        ly: 4.2,
        start: 100.0,
        end: 900.0,
        limit: 1.0e6,
        free: Some(400.0),
        kid: 0,
        r: 1.0,
        k: 0.0,
        natives: false,
        speed: 0.1,
    }];
    let event = |age: f64, kind: CivEventKind, arg: u64| CivEvent {
        age,
        kind,
        nodes: Default::default(),
        arg,
    };
    ch.events = vec![
        event(200.0, CivEventKind::Contact, 5),
        event(300.0, CivEventKind::Empire, 0),
        event(350.0, CivEventKind::Contact, 5),
        event(500.0, CivEventKind::EmpireFell, 0),
    ];
    let at = |age: f64| space_at(&ch, start, start + age);
    assert_eq!(at(99.0), SpaceLore::default());
    let since = |age: f64| (start + age).floor() as Year;
    let colony = |free: bool| ColonyLore {
        planet: PlanetId(77),
        ly: 4.2,
        since: since(100.0),
        free,
        people: 50,
    };
    let met = vec![ContactLore {
        planet: PlanetId(5),
        since: since(200.0),
    }];
    assert_eq!(
        at(100.0),
        SpaceLore {
            colonies: vec![colony(false)],
            contacts: vec![],
            empire: false
        }
    );
    assert_eq!(
        at(200.0),
        SpaceLore {
            colonies: vec![colony(false)],
            contacts: met.clone(),
            empire: false
        }
    );
    assert_eq!(
        at(400.0),
        SpaceLore {
            colonies: vec![colony(true)],
            contacts: met.clone(),
            empire: true
        }
    );
    assert_eq!(
        at(900.0),
        SpaceLore {
            colonies: vec![],
            contacts: met,
            empire: false
        }
    );
}

#[test]
fn the_name_seed_is_the_seed_of_the_names_on_the_map() {
    // So late that the people of some places speak otherwise than those who named them.
    const Y: f64 = 4.0e9 + 12_345.0;
    let h = handle();
    let c = conditions(&h);
    let b = biosphere(&c, false);
    let e = engine();
    let tech = TechConfig::default();
    let (m, lore) = e
        .political_map(&port(&h, &c, &b, &tech), CosmicYear(Y), &[])
        .unwrap();
    let speech = Speech::of(name_seed(&c, &b).0, &lore.told.tongues);
    // A place keeps the name that those gave it who spoke there when the languages were told; the map tells what is spoken
    // there now.
    let mode = SocietyEngine::mode(&tech, &[]).unwrap();
    let w = e.world(&tech, &h, &c, &b, mode).unwrap();
    let told = e.reading(&w, CosmicYear(Y), Y as Year, None).unwrap();
    let mut spoken_over = 0;
    for s in &m.settlements {
        let p = s.province_id.0 as usize;
        let (then, now) = (told.geo.provs[p].lang, lore.prov_lang[p]);
        assert_eq!(now, told.hist.prov[p].speech);
        let in_speech = |lang: u32| {
            e.name(
                &speech,
                lang,
                NameKind::Place,
                NameKey::site(s.settlement_id),
            )
        };
        assert_eq!(in_speech(then).as_deref(), Some(s.name.as_str()));
        spoken_over += usize::from(in_speech(now).as_deref() != Some(s.name.as_str()));
    }
    assert!(
        (1..m.settlements.len()).contains(&spoken_over),
        "{spoken_over} of {} places speak otherwise than those who named them",
        m.settlements.len()
    );
}
