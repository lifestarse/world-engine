//! Tests of the choice of home year and species, the sex, age and jobs of the first households, and gaps and errors of faulty input.

use super::*;
use we_society::household::JobSite;

#[test]
pub(super) fn a_planet_with_forced_conditions_is_a_gap() {
    use we_cosmos::chain::ChartFailure;
    let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), small_cfg());
    let gaps_of = |forced: Option<ChartFailure>| {
        let (_, mut model) = planet_of(seed, &spec, &cfg).unwrap();
        model.forced = forced;
        // A bare derivation with that planet: no society, so nothing else speaks up.
        let mut d = derive(seed, &spec, &EngineConfig::bare()).unwrap();
        d.model = Some(Arc::new(model));
        let (_, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        gaps.into_iter()
            .filter(|g| g.starts_with("world.genesis.forced_planet"))
            .collect::<Vec<_>>()
    };
    let met = ChartFailure {
        unsuited: 63,
        failed: 1,
        last_error: Some(CosmosError::NoSky("no orbit".into())),
        ..ChartFailure::default()
    };
    let gaps = gaps_of(Some(met));
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert!(
        gaps[0].starts_with("world.genesis.forced_planet:63 unsuited")
            && gaps[0].contains("no orbit"),
        "{gaps:?}"
    );
    assert!(gaps_of(None).is_empty());
}

#[test]
pub(super) fn a_year_with_the_wrong_tech_is_followed_by_the_next_year() {
    use we_contracts::genesis::{TechConfig, TechTier};
    let mut cfg = EngineConfig {
        first_tries: 2,
        ..small_cfg()
    };
    // The template can use fire, so the schedule alone decides the tier.
    let spec = GenesisSpec {
        species: Some(HUMAN_ID),
        ..GenesisSpec::default()
    };
    let (life, model) = planet_of(WorldSeed(1), &spec, &cfg).unwrap();
    // Bronze in the first candidate year, Neolithic in the second: the error names the second.
    let second = first_year(model.window.snapshot, cfg.block_years, cfg.first_block_year) as i64
        + cfg.block_years;
    cfg.tech = TechConfig::Schedule {
        initial: TechTier::Bronze,
        changes: vec![(second, TechTier::Neolithic)],
    };
    let society = SocietyEngine::new(world_names());
    let want = SocietyFault::TechMismatch {
        want: spec.tech,
        have: TechTier::Neolithic,
    }
    .to_string();
    match first_home(model, &life, society, &spec, &cfg) {
        Err(GenesisError::NoSuitablePlace { tries, last }) => assert_eq!((tries, last), (2, want)),
        Err(e) => panic!("the search stopped early: {e}"),
        Ok(_) => panic!("a home at the wrong tech tier"),
    }
}

#[test]
pub(super) fn the_head_gets_a_sex_its_species_has() {
    use we_contracts::scales::SexSystem;
    let life = LifeService::new(LifeConfig { human_share: 0.0 }, None).unwrap();
    let human = we_cosmos::life::species::human_profile();
    let ask = |sex| GenesisSpec {
        sex,
        ..GenesisSpec::default()
    };
    let sex_of = |seed: WorldSeed, p: &SpeciesProfile, spec: &GenesisSpec| {
        genesis_body(seed, &life, p, spec).map(|b| b.map(|b| b.sex))
    };
    for sex_system in [
        SexSystem::Unisex,
        SexSystem::Hermaphrodite,
        SexSystem::Swarm,
        SexSystem::Colony,
    ] {
        let p = SpeciesProfile {
            species_id: SpeciesId(77),
            is_human: false,
            sex_system,
            ..human.clone()
        };
        for s in 0..8 {
            // Never a Male drawn for a species with one kind of body, and never one on request.
            assert_eq!(
                sex_of(WorldSeed(s), &p, &ask(None)).unwrap(),
                Some(Sex::Female)
            );
            assert_eq!(
                sex_of(WorldSeed(s), &p, &ask(Some(Sex::Female))).unwrap(),
                Some(Sex::Female)
            );
            let got = sex_of(WorldSeed(s), &p, &ask(Some(Sex::Male)));
            assert!(
                matches!(got, Err(GenesisError::Spec(_))),
                "{sex_system:?}: {got:?}"
            );
        }
    }
    let p = SpeciesProfile {
        species_id: SpeciesId(77),
        is_human: false,
        sex_system: SexSystem::Two,
        ..human.clone()
    };
    assert_eq!(
        sex_of(WorldSeed(1), &p, &ask(Some(Sex::Male))).unwrap(),
        Some(Sex::Male)
    );
    // The template has no body of the life model: the sex and the age of its head are the asked ones, else drawn.
    assert_eq!(
        sex_of(WorldSeed(1), &human, &ask(Some(Sex::Male))).unwrap(),
        None
    );
    assert_eq!(
        head_facts(WorldSeed(1), &life, &human, &ask(Some(Sex::Male)))
            .unwrap()
            .0
            .sex,
        Sex::Male
    );
    let drawn = head_facts(WorldSeed(1), &life, &human, &ask(None))
        .unwrap()
        .0;
    assert_eq!(
        drawn.sex,
        we_sim::life::drawn_sex(WorldSeed(1), we_sim::det::person_id(WorldSeed(1), HEAD_KEY))
    );
    // A generated profile that breaks its own contract is not blamed on the spec.
    let broken = SpeciesProfile {
        mass_kg: f64::NAN,
        ..p
    };
    match sex_of(WorldSeed(1), &broken, &ask(None)) {
        Err(GenesisError::Cosmos(e)) => assert!(e.contains("mass_kg"), "{e}"),
        got => panic!("not a cosmos error: {got:?}"),
    }
}

#[test]
pub(super) fn a_gift_that_does_not_parse_is_a_config_error() {
    use we_contracts::genesis::{ChronicleConfig, GiftKey, TechConfig};
    let gifts = vec![GiftKey::new("fire").unwrap()];
    let cfg = EngineConfig {
        tech: TechConfig::Chronicle(ChronicleConfig {
            gifts,
            ..ChronicleConfig::default()
        }),
        ..small_cfg()
    };
    assert!(
        cfg.errors().is_empty(),
        "only the society knows the form of a gift: {:?}",
        cfg.errors()
    );
    match derive(WorldSeed(1), &GenesisSpec::default(), &cfg) {
        Err(GenesisError::Config(e)) => assert!(e.contains("gift") && e.contains("fire"), "{e}"),
        Err(e) => panic!("not a config error: {e}"),
        Ok(_) => panic!("a world with a gift nobody can read"),
    }
}

#[test]
pub(super) fn a_species_no_candidate_year_has_is_a_spec_error() {
    let cfg = small_cfg();
    let spec = GenesisSpec {
        species: Some(SpeciesId(5)),
        ..GenesisSpec::default()
    };
    for seed in 1..=3 {
        match derive(WorldSeed(seed), &spec, &cfg) {
            Err(GenesisError::Spec(e)) => assert!(
                e.contains(&format!("none of {} candidate years", cfg.first_tries)),
                "{e}"
            ),
            Err(e) => panic!("not a spec error: {e}"),
            Ok(d) => panic!("a world of {:?}", d.species),
        }
    }
}

#[test]
pub(super) fn a_species_of_a_later_life_epoch_is_not_refused_at_the_first_year() {
    use we_cosmos::life::species::BIO_EPOCH_YEARS;
    // One candidate year per life epoch: the species of the second year are not there in the first.
    let cfg = EngineConfig {
        first_tries: 2,
        block_years: BIO_EPOCH_YEARS as i64,
        ..small_cfg()
    };
    let found = (1..=80).map(WorldSeed).find_map(|seed| {
        let (life, model) = planet_of(seed, &neolithic(), &cfg).ok()?;
        let first = first_year(model.window.snapshot, cfg.block_years, cfg.first_block_year);
        let later = life.biosphere(&model.conditions, first + cfg.block_years as f64)?;
        let id = later
            .species
            .iter()
            .map(|s| s.species_id)
            .find(|id| *id != HUMAN_ID)?;
        Some((life, model, id))
    });
    let Some((life, model, id)) = found else {
        panic!("no seed with natives in the second epoch")
    };
    let spec = GenesisSpec {
        species: Some(id),
        ..neolithic()
    };
    match first_home(model, &life, SocietyEngine::new(world_names()), &spec, &cfg) {
        Ok(d) => assert_eq!((d.attempts, d.species), (2, Some(id))),
        // The species is there in the second year, but it may have no home.
        Err(GenesisError::NoSuitablePlace { tries, .. }) => assert_eq!(tries, 2),
        Err(e) => panic!("the search blamed the spec: {e}"),
    }
}

/// Epochs with a one-sex lead before a lead with two sexes, on a planet with a home in both, are
/// too rare to search for. So this is the default world of seed 1 (its home is pinned by
/// tests/genesis_full.rs), and each candidate year has the natural species with the sex system
/// the test gives that year, as if the years lay in different life epochs.
#[test]
pub(super) fn a_sex_the_lead_of_a_later_life_epoch_has_is_not_refused_at_the_first_year() {
    use we_contracts::scales::SexSystem;
    let any_sex = GenesisSpec::default();
    let male = GenesisSpec {
        sex: Some(Sex::Male),
        ..GenesisSpec::default()
    };
    // The home search with one-sex species up to and including the year `last_one_sex`, and with
    // two sexes after it.
    let search = |spec: &GenesisSpec, cfg: &EngineConfig, last_one_sex: f64| {
        let (life, model) = planet_of(WorldSeed(1), spec, cfg).unwrap();
        let natives = |m: &mut PlanetModel, year: f64| -> Result<(), CosmosError> {
            m.with_life(&life, spec, year)?;
            let sex_system = if year <= last_one_sex {
                SexSystem::Unisex
            } else {
                SexSystem::Two
            };
            for p in m.biosphere.iter_mut().flat_map(|b| b.species.iter_mut()) {
                p.sex_system = sex_system;
            }
            Ok(())
        };
        first_home_with(
            model,
            &life,
            SocietyEngine::new(world_names()),
            spec,
            cfg,
            natives,
        )
    };
    let any = search(&any_sex, &small_cfg(), f64::INFINITY).unwrap();
    assert_eq!(any.head_sex, Some(Sex::Female));
    // From here on the search starts at the year of that home, so its first year fails only for
    // the sex.
    let snapshot = any.model.as_ref().unwrap().window.snapshot;
    let block = small_cfg().block_years;
    let into = any.year - (snapshot / block as f64).floor() * block as f64;
    let cfg = EngineConfig {
        first_block_year: into as i64,
        ..small_cfg()
    };
    assert_eq!(
        first_year(snapshot, cfg.block_years, cfg.first_block_year),
        any.year
    );
    let d = search(&male, &cfg, any.year).unwrap();
    assert_eq!(d.head_sex, Some(Sex::Male));
    assert!(
        d.attempts > 1 && d.year > any.year,
        "attempt {}, year {}",
        d.attempts,
        d.year
    );
    // No candidate year has the sex: the spec is wrong.
    let cfg = EngineConfig {
        first_tries: 3,
        ..cfg
    };
    match search(&male, &cfg, f64::INFINITY) {
        Err(GenesisError::Spec(e)) => assert!(
            e.contains("none of 3 candidate years") && e.contains("no body of the requested sex"),
            "{e}"
        ),
        Err(e) => panic!("not a spec error: {e}"),
        Ok(d) => panic!("a male head: {:?}", d.head_sex),
    }
}

#[test]
pub(super) fn genesis_persons_of_the_earth_preset_are_human_also_under_a_native_lead() {
    use we_contracts::genesis::PlanetPreset;
    use we_cosmos::life::species::{epoch_of, minds};
    let cfg = EngineConfig {
        human_share: 1.0,
        ..small_cfg()
    };
    let spec = GenesisSpec {
        planet_preset: PlanetPreset::Earth,
        persons: 8,
        ..GenesisSpec::default()
    };
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: cfg.cosmos_subdiv,
        ..CosmosConfig::default()
    })
    .unwrap();
    let found = (1..=400).map(WorldSeed).find_map(|seed| {
        // Cheap filter: only an epoch with two minds has a native beside the human.
        let r = cosmos.try_genesis_world(seed, &spec).ok()?;
        let year = first_year(
            cosmos.try_snapshot_year(&r).ok()?,
            cfg.block_years,
            cfg.first_block_year,
        );
        if minds(&r, epoch_of(year)) < 2 {
            return None;
        }
        let d = derive(seed, &spec, &cfg).ok()?;
        let bio = d.model.as_ref()?.biosphere.clone()?;
        let human = bio.shares[bio.species.iter().position(|s| s.species_id == HUMAN_ID)?];
        bio.shares.iter().any(|s| *s > human).then_some((seed, d))
    });
    let Some((seed, d)) = found else {
        panic!("no Earth with a home and a native that outweighs the human")
    };
    assert_eq!(d.species, Some(HUMAN_ID));
    // The map and the home are at the tier the spec asks for, not at that of the native lead.
    assert_eq!(d.map.as_ref().unwrap().tech, spec.tech);
    assert_eq!(d.home.as_ref().unwrap().point.tech, spec.tech);
    let home = d.home.as_ref().unwrap().city_id;
    let city = d
        .map
        .as_ref()
        .unwrap()
        .settlements
        .iter()
        .find(|s| s.settlement_id == home)
        .unwrap();
    assert!(
        city.species
            .iter()
            .any(|c| c.species_id == HUMAN_ID && c.people > 0),
        "{:?}",
        city.species
    );
    let (or, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    assert!(
        !gaps
            .iter()
            .any(|g| g.starts_with("world.genesis.species_body")),
        "{gaps:?}"
    );
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let mut household = 0;
    for (_, p) in st.people.iter() {
        // The residents of a settlement are of the species counted there; the household of the head and its kin are human.
        let natural = &p.core.natural;
        if natural.starts_with("genesis.hh.") || natural.starts_with("genesis.at.") {
            let settlements = &d.map.as_ref().unwrap().settlements;
            let town = settlements
                .iter()
                .find(|s| s.settlement_id == p.core.site)
                .unwrap();
            assert!(
                town.species
                    .iter()
                    .any(|c| Some(c.species_id) == p.core.species && c.people > 0),
                "{}",
                p.core.natural
            );
        } else {
            household += 1;
            assert_eq!(p.core.species, Some(HUMAN_ID), "{}", p.core.natural);
        }
    }
    assert!(household > 0);
}

#[test]
pub(super) fn the_genesis_species_is_the_one_the_home_was_placed_for() {
    let (_, model) = planet_of(
        WorldSeed(1),
        &GenesisSpec {
            species: Some(HUMAN_ID),
            ..GenesisSpec::default()
        },
        &small_cfg(),
    )
    .unwrap();
    let bio = model.biosphere.unwrap();
    let lore = |species| MapLore {
        species,
        ..MapLore::default()
    };
    assert_eq!(
        home_species(&lore(Some(HUMAN_ID)), &bio)
            .unwrap()
            .species_id,
        HUMAN_ID
    );
    // No species, or one the biosphere does not have, is a broken map, not another species.
    for bad in [None, Some(SpeciesId(5))] {
        assert!(
            matches!(home_species(&lore(bad), &bio), Err(GenesisError::Sim(_))),
            "{bad:?}"
        );
    }
}

/// A native species with the build of the template and a timing of its own.
pub(super) fn native(mass_kg: f64, maturity_y: f64, lifespan_y: f64) -> SpeciesProfile {
    SpeciesProfile {
        species_id: SpeciesId(77),
        is_human: false,
        mass_kg,
        maturity_y,
        lifespan_y,
        ..we_cosmos::life::species::human_profile()
    }
}

/// The world of seed 1 as `derive` makes it, with `p` as the only people of the planet.
pub(super) fn world_of(
    p: &SpeciesProfile,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
) -> Result<Derived, GenesisError> {
    let any = GenesisSpec::default();
    let (life, model) = planet_of(WorldSeed(1), &any, cfg).unwrap();
    let only = |m: &mut PlanetModel, year: f64| -> Result<(), CosmosError> {
        m.with_life(&life, &any, year)?;
        if let Some(b) = m.biosphere.as_mut() {
            (b.species, b.shares) = (vec![p.clone()], vec![1.0]);
        }
        Ok(())
    };
    first_home_with(
        model,
        &life,
        SocietyEngine::new(world_names()),
        spec,
        cfg,
        only,
    )
}

/// The first state of a derived world.
pub(super) fn populated(
    d: &Derived,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
) -> (WorldState, WorldOracles, PersonId) {
    let (or, _) = oracles(WorldSeed(1), spec, cfg, d, Epoch::new(d.start()));
    let (st, _, info) = populate(WorldSeed(1), spec, cfg, d, &or).unwrap();
    (st, or, info.head.unwrap())
}

/// persons T1: 30 years are few for a species that grows up at 60 and many for one that lives for 20.
#[test]
pub(super) fn an_age_is_read_on_the_timing_of_the_species() {
    let spec = GenesisSpec {
        age_years: Some(30.0),
        ..GenesisSpec::default()
    };
    for (maturity_y, lifespan_y, want) in [(60.0, 300.0, "child"), (5.0, 20.0, "elder")] {
        let d = world_of(&native(70.0, maturity_y, lifespan_y), &spec, &small_cfg()).unwrap();
        let (st, or, head) = populated(&d, &spec, &small_cfg());
        let p = st.people.get(head).unwrap();
        let age = p.core.age_years(st.now);
        assert!((age - 30.0).abs() < 1e-3, "{age}");
        let kind = we_sim::life::kind_or_human(&or, p.core.species);
        assert_eq!(
            crate::control::life_stage(&kind, age),
            want,
            "maturity {maturity_y}, lifespan {lifespan_y}"
        );
        // His body is that of a human of the same maturity.
        let body = p.body.as_ref().expect("a body").profile.age;
        assert!((body - kind.human_years(age)).abs() < 1e-3, "{body}");
        // A child has somebody to live with.
        assert_eq!(p.core.head.is_some(), want == "child");
    }
}

/// persons T2: a small people that grows up at three: its households, its bodies and its children follow its own years.
#[test]
pub(super) fn a_world_of_a_small_species() {
    let spec = GenesisSpec {
        persons: 60,
        ..GenesisSpec::default()
    };
    let d = world_of(&native(5.0, 3.0, 15.0), &spec, &small_cfg()).unwrap();
    let (mut st, or, _) = populated(&d, &spec, &small_cfg());
    for epoch in first_epochs(&spec, &small_cfg(), &d, &st, &or) {
        let r = Roster::plan(WorldSeed(1), epoch, &|s| {
            we_sim::life::kind_or_human(&or, s)
        })
        .unwrap();
        materialise_all(&mut st, &or, &r);
    }
    let mut grown = 0;
    for (_, p) in st.people.iter() {
        let age = p.core.age_years(st.now);
        assert!(age <= 25.01, "{}: {age}", p.core.natural);
        let kg = p.body.as_ref().expect("a body").profile.kg;
        if age >= 3.0 {
            grown += 1;
            assert!(
                (2.0..=11.0).contains(&kg),
                "{}: {kg} kg at {age}",
                p.core.natural
            );
        }
        if p.core.natural.contains(".hh.")
            && matches!(p.core.relation, Some(Relation::Son | Relation::Daughter))
        {
            assert!(age <= 3.01, "{}: {age}", p.core.natural);
            if let Some(mother) = p.core.mother.and_then(|m| st.people.get(m)) {
                let at_birth = mother.core.age_years(st.now) - age;
                assert!(
                    (2.79..=9.58).contains(&at_birth),
                    "{}: {at_birth}",
                    p.core.natural
                );
            }
        }
    }
    assert!(grown > 20, "{grown}");
}

/// persons T3: nobody is older than his species gets, and an old age of a long-lived species is no reason to refuse it.
#[test]
pub(super) fn an_age_beyond_the_species_is_refused() {
    let aged = |age: f64| GenesisSpec {
        age_years: Some(age),
        species: Some(HUMAN_ID),
        ..GenesisSpec::default()
    };
    for cfg in [EngineConfig::bare(), small_cfg()] {
        match derive(WorldSeed(1), &aged(200.0), &cfg) {
            Err(GenesisError::Spec(e)) => assert!(e.contains("age 200"), "{e}"),
            Err(e) => panic!("not a spec error: {e}"),
            Ok(_) => panic!("a human of 200 years"),
        }
    }
    let cfg = EngineConfig::bare();
    let d = derive(WorldSeed(1), &aged(120.0), &cfg).unwrap();
    let (st, _, head) = populated(&d, &aged(120.0), &cfg);
    let age = st.people.get(head).unwrap().core.age_years(st.now);
    assert!((age - 120.0).abs() < 1e-5, "{age}");

    let spec = GenesisSpec {
        age_years: Some(200.0),
        ..GenesisSpec::default()
    };
    let d = world_of(&native(70.0, 100.0, 500.0), &spec, &small_cfg()).unwrap();
    assert_eq!(d.head_age, Some(200.0));
    let (st, or, head) = populated(&d, &spec, &small_cfg());
    let core = &st.people.get(head).unwrap().core;
    let span = d.head_body.as_ref().expect("a body of its own").span_years;
    let left =
        core.dies.since(st.now).as_minutes_floor() as f64 / we_core::time::MINUTES_PER_YEAR as f64;
    assert!(
        (left - (span - 200.0)).abs() < 1e-3,
        "{left} years left of {span}"
    );
    assert_eq!(
        crate::control::life_stage(&we_sim::life::kind_or_human(&or, core.species), 200.0),
        "adult"
    );
}

/// A spec every species can meet (the Neolithic needs no fire).
pub(super) fn neolithic() -> GenesisSpec {
    GenesisSpec {
        persons: 8,
        tech: we_contracts::genesis::TechTier::Neolithic,
        ..GenesisSpec::default()
    }
}

#[test]
pub(super) fn genesis_persons_are_of_the_lead_species_when_the_spec_names_none() {
    // More persons than a genesis household holds, so that the roster has households too.
    let (seed, cfg, spec) = (
        WorldSeed(35),
        small_cfg(),
        GenesisSpec {
            persons: 40,
            ..neolithic()
        },
    );
    let d = derive(seed, &spec, &cfg).unwrap();
    assert_ne!(
        d.species,
        Some(HUMAN_ID),
        "seed 35 no longer has a native lead: pin another seed"
    );
    let bio = d.model.as_ref().unwrap().biosphere.clone().unwrap();
    let id = d.species.unwrap();
    let share = bio.shares[bio.species.iter().position(|s| s.species_id == id).unwrap()];
    // Persons live on land, so the lead of the land peoples has the home.
    let on_land = |p: &SpeciesProfile| p.habitat != we_contracts::scales::Habitat::Water;
    assert!(
        bio.species
            .iter()
            .zip(&bio.shares)
            .filter(|(p, _)| on_land(p))
            .all(|(_, s)| *s <= share),
        "{id:?} does not lead {:?}",
        bio.shares
    );
    // The home was chosen among the settlements of this species.
    let home = d.home.as_ref().unwrap().city_id;
    let city = d
        .map
        .as_ref()
        .unwrap()
        .settlements
        .iter()
        .find(|s| s.settlement_id == home)
        .unwrap();
    assert!(city
        .species
        .iter()
        .any(|c| c.species_id == id && c.people > 0));
    let (or, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    // A native species has bodies of its own: nothing stands in for them.
    assert!(
        !gaps
            .iter()
            .any(|g| g.starts_with("world.genesis.species_body")),
        "{gaps:?}"
    );
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    assert!(st
        .people
        .iter()
        .any(|(_, p)| p.core.natural.starts_with("genesis.hh.")));
    // The head and his kin are of the lead; the other households are of the peoples counted in the town.
    for (_, p) in st.people.iter() {
        if p.core.natural.starts_with("genesis.hh.") {
            assert!(
                city.species
                    .iter()
                    .any(|c| Some(c.species_id) == p.core.species && c.people > 0),
                "{}",
                p.core.natural
            );
        } else if p.core.natural == HEAD_KEY || p.core.natural.starts_with(KIN_KEY) {
            assert_eq!(p.core.species, Some(id), "{}", p.core.natural);
        }
    }
}

#[test]
pub(super) fn a_world_of_a_one_sex_species_refuses_a_male_head() {
    let cfg = small_cfg();
    // The seed is pinned: a search builds a world per seed and took minutes.
    let seed = WorldSeed(44);
    let (_, model) = planet_of(seed, &neolithic(), &cfg).unwrap();
    let bio = model.biosphere.unwrap();
    let found = bio
        .species
        .iter()
        .filter(|p| we_cosmos::life::service::profile_sexes(p).len() == 1)
        .find_map(|p| {
            let spec = GenesisSpec {
                species: Some(p.species_id),
                ..neolithic()
            };
            derive(seed, &spec, &cfg).ok().map(|d| (spec, d))
        });
    let Some((spec, d)) = found else {
        panic!("{seed:?} has no home for a one-sex species: pin a seed that has")
    };
    assert_eq!((d.species, d.head_sex), (spec.species, Some(Sex::Female)));
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    assert_eq!(
        st.people.get(info.head.unwrap()).unwrap().core.sex,
        Some(Sex::Female)
    );
    let male = GenesisSpec {
        sex: Some(Sex::Male),
        ..spec
    };
    match derive(seed, &male, &cfg) {
        Err(GenesisError::Spec(e)) => assert!(e.contains("no body of the requested sex"), "{e}"),
        Err(e) => panic!("not a spec error: {e}"),
        Ok(d) => panic!("a male head: {:?}", d.head_sex),
    }
}

#[test]
pub(super) fn head_ages_fall_off_smoothly_from_the_youngest_to_the_oldest() {
    assert_eq!(head_age(0.0), HEAD_AGE_MIN);
    assert!((head_age(1.0) - HEAD_AGE_MAX).abs() < 1e-9);
    // Median of the linear-falling density: max - span * sqrt(1/2).
    assert!((head_age(0.5) - (HEAD_AGE_MAX - 60.0 * 0.5f64.sqrt())).abs() < 1e-9);
    let mut last = head_age(0.0);
    for i in 1..=100 {
        let a = head_age(f64::from(i) / 100.0);
        assert!(a > last);
        last = a;
    }
}

/// Materialises every household of `roster` into `st` at its clock.
pub(super) fn materialise_all(st: &mut WorldState, or: &WorldOracles, roster: &Roster) {
    let now = st.now;
    for i in 0..roster.households.len() {
        materialise_household(st, or, roster, i, now, &mut Vec::new()).unwrap();
    }
}

/// A bare world of `persons` with the whole resident roster materialised.
pub(super) fn bare_households(persons: u32) -> WorldState {
    let cfg = EngineConfig::bare();
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = persons;
    let seed = WorldSeed(1234);
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let mut st = populate(seed, &spec, &cfg, &d, &or).unwrap().0;
    let r = planned(seed, first_epochs(&spec, &cfg, &d, &st, &or).remove(0));
    materialise_all(&mut st, &or, &r);
    assert_eq!(st.people.len() as u32, persons);
    st
}

#[test]
pub(super) fn the_genesis_age_pyramid_has_no_cliff_past_sixty() {
    // WB-10: heads used to be drawn uniformly from 20 to 60, so the pyramid fell from 262
    // people aged 50-59 to 36 aged 60-69 in a 2,000-person settlement.
    let st = bare_households(1000);
    let mut decade = [0u32; 10];
    for (_, p) in st.people.iter() {
        let a = p.core.age_years(st.now);
        assert!(a <= HH_MAX_AGE + 1.0, "{a}");
        decade[((a / 10.0) as usize).min(9)] += 1;
    }
    // From the twenties to the sixties no decade holds less than a third of the one before.
    for d in 2..6 {
        assert!(decade[d + 1] * 3 >= decade[d], "decade {d}: {decade:?}");
    }
    assert!(decade[6] >= 40 && decade[7] > 0, "{decade:?}");
}

#[test]
pub(super) fn genesis_households_draw_from_the_whole_pre_industrial_job_table() {
    // WB-10: only 5 occupations and most working-age people jobless.
    let st = bare_households(1000);
    let occs: std::collections::BTreeSet<&str> = st
        .people
        .iter()
        .filter_map(|(_, p)| p.core.occupation.as_deref())
        .collect();
    assert!(occs.len() >= 10, "{occs:?}");
    // Village jobs: no town-only row in a countryside settlement of rank 0.
    assert!(
        !occs.contains("merchant") && !occs.contains("baker"),
        "{occs:?}"
    );
    let work_age = we_sim::life::work_age_y(spec_tech());
    for (_, p) in st.people.iter() {
        let age = p.core.age_years(st.now);
        match p.core.relation {
            // The bare world's first head has no drawn job; every household head has one.
            Some(Relation::Head) if p.core.natural.starts_with("genesis.hh.") => {
                assert!(p.core.occupation.is_some())
            }
            // Pre-industrial children from twelve work in the head's trade.
            Some(Relation::Son | Relation::Daughter) => {
                let head = p.core.head.and_then(|h| st.people.get(h)).unwrap();
                if age >= work_age + 0.01 {
                    assert_eq!(p.core.occupation, head.core.occupation);
                } else if age < work_age - 0.01 {
                    assert_eq!(p.core.occupation, None);
                }
                // Born inside the mother's fertile window.
                assert!(age <= CHILD_LEAVES);
            }
            _ => {}
        }
    }
}

/// The tier a spec without a word for it asks for.
fn spec_tech() -> TechTier {
    GenesisSpec::default().tech
}

/// Households of `want` persons at a bare site whose jobs come from `place`.
pub(super) fn households_at(place: &JobPlace, want: u32) -> WorldState {
    let cfg = EngineConfig::bare();
    let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    let seed = WorldSeed(77);
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let mut st = WorldState::new(seed, d.start());
    st.add_site(SiteState::new(
        BARE_SITE,
        or.bare.lat,
        or.bare.lon,
        d.start(),
        or.bare.day_min,
    ));
    let r = planned(
        seed,
        RosterEpoch {
            place: place.clone(),
            ..village(0, d.start(), 0, want)
        },
    );
    materialise_all(&mut st, &or, &r);
    st
}

#[test]
pub(super) fn genesis_household_heads_take_the_f5_weighted_job_of_their_place() {
    // A harbour town of rank 2 at the medieval tier: town-only, rank-2 and harbour-tag rows open.
    let mut ground = plain();
    ground.insert(Ground::Water);
    let place = JobPlace {
        tier: 3,
        rank: 2,
        urban_share: 1.0,
        reasons: vec![we_society::geo::Reason::Harbor],
        ground,
    };
    let st = households_at(&place, 600);
    let pack = we_society::household::HouseholdPack::builtin();
    let rows = pack.job_rows(&JobSite {
        tier: place.tier,
        rank: place.rank,
        in_town: true,
        reasons: &place.reasons,
        ground: &place.ground,
    });
    let mut heads = 0;
    for (_, p) in st.people.iter() {
        let Some(k) = p
            .core
            .natural
            .strip_prefix("genesis.hh.")
            .and_then(|r| r.strip_suffix(".head"))
        else {
            continue;
        };
        heads += 1;
        // Each head's job is the F.5 weighted pick of its own "occ" draw (not a uniform pick).
        let u = we_core::rng::Stream::root(st.seed)
            .domain(DOMAIN_GENESIS)
            .sub(k.parse::<u32>().unwrap())
            .unit("occ");
        let want = we_society::household::weighted(&rows, u).map(|j| j.occupation.as_str());
        assert_eq!(p.core.occupation.as_deref(), want, "head {k}");
    }
    assert!(heads > 50, "{heads}");
    // Town-only, rank-gated and harbour-tag rows are all drawn here.
    let occs = |st: &WorldState| -> std::collections::BTreeSet<String> {
        st.people
            .iter()
            .filter_map(|(_, p)| p.core.occupation.clone())
            .collect()
    };
    let town = occs(&st);
    for o in ["merchant", "scribe", "smith", "fisher"] {
        assert!(town.contains(o), "{o}: {town:?}");
    }
    // A rank-0 countryside draws only rows open there: no town, rank-gated or harbour row.
    let village_place = JobPlace {
        tier: 3,
        rank: 0,
        urban_share: 0.0,
        reasons: Vec::new(),
        ground: plain(),
    };
    let open: std::collections::BTreeSet<&str> = pack
        .job_rows(&JobSite {
            tier: 3,
            rank: 0,
            in_town: false,
            reasons: &[],
            ground: &village_place.ground,
        })
        .into_iter()
        .map(|(j, _)| j.occupation.as_str())
        .collect();
    let village = occs(&households_at(&village_place, 600));
    assert!(
        village.iter().all(|o| open.contains(o.as_str())),
        "{village:?} not in {open:?}"
    );
    for o in ["merchant", "scribe", "smith", "fisher", "priest", "guard"] {
        assert!(!open.contains(o), "{o}");
    }
}

/// household 7: a settlement of 13 000 with 3000 townspeople: about a quarter of its households live in the town, in flats
/// and by the trades of a town; the others live in houses and nearly all of them make food.
#[test]
pub(super) fn households_of_one_town_live_in_town_and_in_the_country() {
    let place = JobPlace {
        tier: 3,
        rank: 2,
        urban_share: 3000.0 / 13_000.0,
        reasons: Vec::new(),
        ground: plain(),
    };
    let mut st = households_at(&place, 600);
    assert!(we_sim::homes::assign(&mut st).is_empty());
    let pack = we_society::household::HouseholdPack::builtin();
    let row = |o: &str| {
        pack.jobs
            .iter()
            .find(|j| j.occupation == o && j.first_tier <= 3 && 3 <= j.last_tier)
            .unwrap()
    };
    let (mut town, mut country, mut food, mut of_town) = (0, 0, 0, 0);
    for (_, p) in st.people.iter() {
        assert_eq!(
            p.ext.address.expect("housed").flat.is_some(),
            p.core.in_town,
            "{}",
            p.core.natural
        );
        if p.core.relation != Some(Relation::Head) {
            continue;
        }
        let job = row(p.core.occupation.as_deref().unwrap());
        if p.core.in_town {
            town += 1;
            of_town += u32::from(job.scope == we_society::household::JobScope::Town);
        } else {
            country += 1;
            food += u32::from(job.food);
        }
    }
    let share = f64::from(town) / f64::from(town + country);
    assert!((0.15..=0.32).contains(&share), "{share}");
    assert!(
        of_town > 0,
        "no merchant, scribe, guard, innkeeper or baker among {town}"
    );
    let food = f64::from(food) / f64::from(country);
    assert!((0.80..=0.99).contains(&food), "{food}");
}

/// household 9: what a row pays is what the table of occupations says its trade earns.
#[test]
pub(super) fn every_household_job_has_an_occupation_row_and_its_wage() {
    let table = we_mind::OccupationTable::builtin();
    for j in &we_society::household::HouseholdPack::builtin().jobs {
        let row = table
            .get(j.occupation.as_str())
            .unwrap_or_else(|| panic!("no row for {}", j.occupation));
        assert_eq!(
            (j.wage * 1000.0).round() as i64,
            i64::from(row.income_permille),
            "{}",
            j.occupation
        );
    }
}

/// household 10: nothing a home can hold is without a mass, so it can be carried, stolen and left behind.
#[test]
pub(super) fn every_thing_of_a_home_has_a_mass() {
    let pack = we_society::household::HouseholdPack::builtin();
    let extras = [
        "transit_pass",
        "lantern",
        "torch",
        "coat",
        "fan",
        "raincoat",
        "cloak",
    ];
    let things = pack.jobs.iter().map(|j| j.item.as_str());
    let things = things.chain(pack.things.iter().map(String::as_str)).chain(
        pack.kit
            .iter()
            .flat_map(|k| k.items.iter().map(String::as_str)),
    );
    let without: Vec<&str> = things
        .chain(extras)
        .filter(|t| we_sim::gear::mass_kg(t).is_none())
        .collect();
    assert!(without.is_empty(), "{without:?}");
}

/// genesis-choice 10: a town of two peoples has households of both by their numbers, each household of one.
#[test]
pub(super) fn the_households_of_a_town_are_of_its_peoples() {
    let (a, b) = (HUMAN_ID, SpeciesId(8));
    let species = vec![
        SpeciesCount {
            species_id: a,
            people: 6000,
        },
        SpeciesCount {
            species_id: b,
            people: 4000,
        },
    ];
    let r = planned(
        WorldSeed(11),
        RosterEpoch {
            species,
            lead: Some(a),
            ..village(0, Instant::ZERO, 0, 2000)
        },
    );
    let mut of_b = 0;
    for i in 0..r.households.len() {
        let members = r.members(i).unwrap();
        assert!(
            members.iter().all(|m| m.species == members[0].species),
            "household {i}"
        );
        of_b += u32::from(members[0].species == Some(b));
    }
    let share = f64::from(of_b) / r.households.len() as f64;
    assert!((0.33..0.47).contains(&share), "{share}");
}

/// persons T8: a child of the roster knows its parents by id, and was born in the fertile years of its mother.
#[test]
pub(super) fn children_have_the_parents_of_their_household() {
    let st = bare_households(1000);
    let mut children = 0;
    for (_, p) in st.people.iter() {
        if !p.core.natural.starts_with("genesis.hh.")
            || !matches!(p.core.relation, Some(Relation::Son | Relation::Daughter))
        {
            continue;
        }
        children += 1;
        let head = st.people.get(p.core.head.unwrap()).unwrap();
        let partner = st.people.iter().find(|(_, x)| {
            x.core.head == Some(head.core.id) && x.core.relation.is_some_and(Relation::is_partner)
        });
        let partner = partner.expect("a child has two parents in the house").1;
        let (woman, man) = if head.core.sex == Some(Sex::Female) {
            (head, partner)
        } else {
            (partner, head)
        };
        assert_eq!(
            (woman.core.sex, man.core.sex),
            (Some(Sex::Female), Some(Sex::Male))
        );
        assert_eq!(
            (p.core.mother, p.core.father),
            (Some(woman.core.id), Some(man.core.id)),
            "{}",
            p.core.natural
        );
        let at_birth = woman.core.age_years(st.now) - p.core.age_years(st.now);
        assert!(
            (MOTHER_FIRST - 0.01..=MOTHER_LAST + 0.01).contains(&at_birth),
            "{at_birth}"
        );
    }
    assert!(children > 100, "{children}");
}

/// The roster of `st` with nobody of it materialised but the state's own people, and the state.
fn unseen(want: u32) -> (WorldState, WorldOracles, Roster) {
    let (seed, cfg) = (WorldSeed(1234), EngineConfig::bare());
    let d = derive(seed, &GenesisSpec::default(), &cfg).unwrap();
    let (or, _) = oracles(seed, &d.world_spec, &cfg, &d, Epoch::new(d.start()));
    let mut st = WorldState::new(seed, d.start());
    st.add_site(SiteState::new(
        BARE_SITE,
        or.bare.lat,
        or.bare.lon,
        d.start(),
        or.bare.day_min,
    ));
    let r = planned(seed, village(0, d.start(), 0, want));
    (st, or, r)
}

/// The dwellings of the place graph (the engine sets them in `refresh_places`).
fn register_homes(st: &mut WorldState) {
    use we_sim::hazards::{dwelling_key, home_place_id};
    for (_, p) in st.people.iter_mut() {
        p.ext.home = Some(home_place_id(st.seed, p.core.site, &dwelling_key(p)));
    }
}

/// persons T9: a household whose head died before anybody saw it is headed by his widow, else by its eldest child.
#[test]
pub(super) fn orphans_have_a_head() {
    let (st, or, r) = unseen(2000);
    let day = we_core::time::Span::minutes(24 * 60);
    let (mut widows, mut orphans) = (0, 0);
    for i in 0..r.households.len() {
        let members = r.members(i).unwrap();
        let kids: Vec<PersonId> = members
            .iter()
            .filter(|m| m.natural.contains(".child."))
            .map(|m| we_sim::det::person_id(st.seed, &m.natural))
            .collect();
        if kids.len() < 2 {
            continue;
        }
        let mut all = st.clone();
        materialise_household(&mut all, &or, &r, i, r.epoch.at, &mut Vec::new()).unwrap();
        let dies = |pid: PersonId| all.people.get(pid).unwrap().core.dies;
        let head = we_sim::det::person_id(st.seed, &members[0].natural);
        let partner = we_sim::det::person_id(st.seed, &members[1].natural);
        let seen_at = |at: Instant| {
            let mut late = st.clone();
            late.now = at;
            materialise_household(&mut late, &or, &r, i, at, &mut Vec::new()).unwrap();
            // A second time nobody comes.
            assert!(
                materialise_household(&mut late, &or, &r, i, at, &mut Vec::new())
                    .unwrap()
                    .is_empty()
            );
            assert!(we_sim::homes::assign(&mut late).is_empty());
            register_homes(&mut late);
            late
        };
        if dies(head) < dies(partner) {
            let at = dies(head).saturating_add(day);
            let living: Vec<PersonId> = kids.iter().copied().filter(|k| dies(*k) > at).collect();
            if dies(partner) > at && !living.is_empty() {
                widows += 1;
                let late = seen_at(at);
                let her = late.people.get(partner).unwrap();
                assert_eq!(
                    (her.core.relation, her.core.succeeded),
                    (Some(Relation::Head), Some(head))
                );
                assert!(!late.people.contains(head));
                for k in living {
                    let c = late.people.get(k).unwrap();
                    assert!(
                        matches!(c.core.relation, Some(Relation::Son | Relation::Daughter)),
                        "{:?}",
                        c.core.relation
                    );
                    assert!(
                        [c.core.mother, c.core.father].contains(&Some(head)),
                        "the dead parent is recorded"
                    );
                    assert_eq!(c.ext.address, her.ext.address);
                    assert_eq!(we_sim::household::purse_head(&late, k), Some(partner));
                }
            }
        }
        let at = dies(head).max(dies(partner)).saturating_add(day);
        let mut living: Vec<PersonId> = kids.iter().copied().filter(|k| dies(*k) > at).collect();
        // An elder in the house would be the oldest.
        if living.len() < 2 || members.iter().any(|m| m.natural.ends_with(".elder")) {
            continue;
        }
        orphans += 1;
        living.sort_by_key(|k| all.people.get(*k).unwrap().core.born);
        let late = seen_at(at);
        let eldest = late.people.get(living[0]).unwrap();
        assert_eq!(
            (eldest.core.relation, eldest.core.succeeded),
            (Some(Relation::Head), Some(head))
        );
        for k in &living[1..] {
            let c = late.people.get(*k).unwrap();
            assert!(
                c.core.lives_in
                    && matches!(c.core.relation, Some(Relation::Brother | Relation::Sister)),
                "{:?}",
                c.core.relation
            );
            assert_eq!(c.ext.address, eldest.ext.address);
            assert_eq!(we_sim::household::purse_head(&late, *k), Some(living[0]));
        }
    }
    assert!(
        widows > 0 && orphans > 0,
        "{widows} widows, {orphans} orphaned households"
    );
}

/// persons T10: a parent whom the household keeps lives under its roof and eats from its purse.
#[test]
pub(super) fn an_elder_of_the_house_lives_in_it() {
    let (mut st, or, r) = unseen(1000);
    materialise_all(&mut st, &or, &r);
    assert!(we_sim::homes::assign(&mut st).is_empty());
    register_homes(&mut st);
    let mut elders = 0;
    for (pid, p) in st
        .people
        .iter()
        .filter(|(_, p)| p.core.natural.ends_with(".elder"))
    {
        elders += 1;
        let head = p.core.head.expect("he lives with his child");
        let child = st.people.get(head).unwrap();
        assert!(
            [child.core.mother, child.core.father].contains(&Some(pid)),
            "{}",
            p.core.natural
        );
        assert_eq!(p.ext.address, child.ext.address);
        assert_eq!(we_sim::household::purse_head(&st, pid), Some(head));
    }
    assert!(elders > 0);
}

/// The facts of one country by year.
struct Lived(BTreeMap<i64, PolityFacts>);
impl we_sim::PolityOracle for Lived {
    fn facts(&self, _polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable> {
        self.0
            .get(&year)
            .cloned()
            .ok_or(PolityUnavailable::NotRecorded)
    }
    fn site_guard(&self, _site: SiteId, _year: i64) -> Result<u64, PolityUnavailable> {
        Err(PolityUnavailable::NotRecorded)
    }
}

/// persons T6: the bodies of a household are those of the food its people grew up with, whenever somebody first sees it.
#[test]
pub(super) fn a_resident_has_one_body_whenever_he_is_seen() {
    use we_contracts::world_acts::LevyWay;
    let (mut st, mut or, _) = unseen(0);
    let (start, country) = (st.now, PolityId(1));
    let mut lived = BTreeMap::new();
    for (year, food) in [(start.year(), 4.0), (start.year() + 1, 0.0)] {
        let none = BTreeSet::new;
        lived.insert(
            year,
            PolityFacts {
                polity: country,
                population: 100_000,
                army: 0,
                wars: none(),
                allies: none(),
                conscription: LevyWay::Levy,
                law: None,
                land: None,
                food_months: Some(food),
                state: None,
            },
        );
    }
    or.polity = Some(Arc::new(Lived(lived)));
    st.sites.get_mut(BARE_SITE).unwrap().polity = Some(country);
    let later = start.saturating_add(we_core::time::Span::minutes(
        we_core::time::MINUTES_PER_YEAR + 60,
    ));
    let epoch = |at: Instant, st: &WorldState| RosterEpoch {
        food_months: we_sim::life::food_stock(st, &or, BARE_SITE, at),
        ..village(0, at, 0, 40)
    };
    let r = planned(st.seed, epoch(start, &st));
    assert_eq!(r.epoch.food_months, Some(4.0));
    let (mut early, mut late) = (st.clone(), st.clone());
    late.now = later;
    let mut seen = 0;
    for i in 0..r.households.len() {
        materialise_household(&mut early, &or, &r, i, start, &mut Vec::new()).unwrap();
        for pid in materialise_household(&mut late, &or, &r, i, later, &mut Vec::new()).unwrap() {
            let (x, y) = (
                early.people.get(pid).unwrap(),
                late.people.get(pid).unwrap(),
            );
            assert_eq!((x.core.born, x.core.dies), (y.core.born, y.core.dies));
            let (a, b) = (
                &x.body.as_ref().unwrap().profile,
                &y.body.as_ref().unwrap().profile,
            );
            assert_eq!((a.z_cm, &a.pop), (b.z_cm, &b.pop), "{}", x.core.natural);
            // Only a child has grown in the year.
            if x.core.age_years(start) > 25.0 && y.core.age_years(later) < 40.0 {
                assert!((a.cm - b.cm).abs() < 1e-6, "{} and {} cm", a.cm, b.cm);
                seen += 1;
            }
        }
    }
    assert!(seen > 0);
    // Who is born into the hungry year is of another build.
    let hungry = planned(
        st.seed,
        RosterEpoch {
            generation: 1,
            ..epoch(later, &st)
        },
    );
    assert_eq!(hungry.epoch.food_months, Some(0.0));
    materialise_household(&mut late, &or, &hungry, 0, later, &mut Vec::new()).unwrap();
    let head = we_sim::det::person_id(st.seed, "gen.1.hh.0.head");
    let thin = late
        .people
        .get(head)
        .unwrap()
        .body
        .as_ref()
        .unwrap()
        .profile
        .pop
        .clone();
    let fed = early
        .people
        .iter()
        .next()
        .unwrap()
        .1
        .body
        .as_ref()
        .unwrap()
        .profile
        .pop
        .clone();
    assert!(
        thin.bmi_k < fed.bmi_k && thin.height_k < fed.height_k,
        "{thin:?} {fed:?}"
    );
}
