use super::*;

#[test]
pub(in super::super) fn a_planet_with_forced_conditions_is_a_gap() {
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
pub(in super::super) fn a_year_with_the_wrong_tech_is_followed_by_the_next_year() {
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
    let society = SocietyEngine::new(cfg.tech.clone(), world_names());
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
pub(in super::super) fn the_head_gets_a_sex_its_species_has() {
    use we_contracts::scales::SexSystem;
    let life = LifeService::new(LifeConfig { human_share: 0.0 }, None).unwrap();
    let human = we_cosmos::life::species::human_profile();
    let ask = |sex| GenesisSpec {
        sex,
        ..GenesisSpec::default()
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
                genesis_sex(WorldSeed(s), &life, &p, &ask(None)).unwrap(),
                Some(Sex::Female)
            );
            assert_eq!(
                genesis_sex(WorldSeed(s), &life, &p, &ask(Some(Sex::Female))).unwrap(),
                Some(Sex::Female)
            );
            let got = genesis_sex(WorldSeed(s), &life, &p, &ask(Some(Sex::Male)));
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
        genesis_sex(WorldSeed(1), &life, &p, &ask(Some(Sex::Male))).unwrap(),
        Some(Sex::Male)
    );
    assert_eq!(
        genesis_sex(WorldSeed(1), &life, &human, &ask(Some(Sex::Male))).unwrap(),
        Some(Sex::Male)
    );
    assert_eq!(
        genesis_sex(WorldSeed(1), &life, &human, &ask(None)).unwrap(),
        None
    );
    // A generated profile that breaks its own contract is not blamed on the spec.
    let broken = SpeciesProfile {
        mass_kg: f64::NAN,
        ..p
    };
    match genesis_sex(WorldSeed(1), &life, &broken, &ask(None)) {
        Err(GenesisError::Cosmos(e)) => assert!(e.contains("mass_kg"), "{e}"),
        got => panic!("not a cosmos error: {got:?}"),
    }
}

#[test]
pub(in super::super) fn a_gift_that_does_not_parse_is_a_config_error() {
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
pub(in super::super) fn a_species_no_candidate_year_has_is_a_spec_error() {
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
pub(in super::super) fn a_species_of_a_later_life_epoch_is_not_refused_at_the_first_year() {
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
    match first_home(
        model,
        &life,
        SocietyEngine::new(cfg.tech.clone(), world_names()),
        &spec,
        &cfg,
    ) {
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
pub(in super::super) fn a_sex_the_lead_of_a_later_life_epoch_has_is_not_refused_at_the_first_year()
{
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
            SocietyEngine::new(cfg.tech.clone(), world_names()),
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
pub(in super::super) fn genesis_persons_of_the_earth_preset_are_human_also_under_a_native_lead() {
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
    assert!(st
        .people
        .iter()
        .all(|(_, p)| p.core.species == Some(HUMAN_ID)));
}

#[test]
pub(in super::super) fn the_genesis_species_is_the_one_the_home_was_placed_for() {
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

/// The ages of all persons come from the human person model, so their life stage does too: a
/// head of 30 is an adult whatever the timing of its species.
#[test]
pub(in super::super) fn a_working_head_of_a_native_species_is_an_adult() {
    let id = SpeciesId(77);
    for (maturity_y, lifespan_y) in [(60.0, 300.0), (5.0, 20.0)] {
        let (_, mut model) =
            planet_of(WorldSeed(1), &GenesisSpec::default(), &small_cfg()).unwrap();
        let bio = model.biosphere.as_mut().unwrap();
        bio.species = vec![SpeciesProfile {
            species_id: id,
            is_human: false,
            maturity_y,
            lifespan_y,
            ..we_cosmos::life::species::human_profile()
        }];
        bio.shares = vec![1.0];
        let spec = GenesisSpec {
            species: Some(id),
            age_years: Some(30.0),
            ..GenesisSpec::default()
        };
        let mut e = crate::Engine::genesis(
            WorldSeed(1),
            &spec,
            EngineConfig::bare(),
            we_core::record::MemStore::new(),
        )
        .unwrap();
        // The bare world has no planet of its own; give it the one with this species.
        e.or.model = Some(Arc::new(model));
        let head = e.info().head.unwrap();
        assert_eq!(e.god().person(head).unwrap().core.species, Some(id));
        assert_eq!(
            e.god().life_stage(head),
            Some("adult"),
            "maturity {maturity_y}, lifespan {lifespan_y}"
        );
    }
}

/// A spec every species can meet (the Neolithic needs no fire).
pub(in super::super) fn neolithic() -> GenesisSpec {
    GenesisSpec {
        persons: 8,
        tech: we_contracts::genesis::TechTier::Neolithic,
        ..GenesisSpec::default()
    }
}

#[test]
pub(in super::super) fn genesis_persons_are_of_the_lead_species_when_the_spec_names_none() {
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
    assert!(
        bio.shares.iter().all(|s| *s <= share),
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
    // The human stand-in body of a native species is recorded, not hidden.
    assert!(
        gaps.iter()
            .any(|g| g.starts_with("world.genesis.species_body:")),
        "{gaps:?}"
    );
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    assert!(st
        .people
        .iter()
        .any(|(_, p)| p.core.natural.starts_with("genesis.hh.")));
    for (_, p) in st.people.iter() {
        assert_eq!(p.core.species, Some(id), "{}", p.core.natural);
    }
}

#[test]
pub(in super::super) fn a_world_of_a_one_sex_species_refuses_a_male_head() {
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
pub(in super::super) fn head_ages_fall_off_smoothly_from_the_youngest_to_the_oldest() {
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
pub(in super::super) fn materialise_all(st: &mut WorldState, or: &WorldOracles, roster: &Roster) {
    let now = st.now;
    for i in 0..roster.households.len() {
        materialise_household(st, or, roster, i, now, &mut Vec::new()).unwrap();
    }
}

/// A bare world of `persons` with the whole resident roster materialised.
pub(in super::super) fn bare_households(persons: u32) -> WorldState {
    let cfg = EngineConfig::bare();
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = persons;
    let seed = WorldSeed(1234);
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let mut st = populate(seed, &spec, &cfg, &d, &or).unwrap().0;
    let r = roster(seed, &spec, &cfg, &d, first_epoch(&d, &st)).unwrap();
    materialise_all(&mut st, &or, &r);
    assert_eq!(st.people.len() as u32, persons);
    st
}

#[test]
pub(in super::super) fn the_genesis_age_pyramid_has_no_cliff_past_sixty() {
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
pub(in super::super) fn genesis_households_draw_from_the_whole_pre_industrial_job_table() {
    // WB-10: only 5 occupations and most working-age people jobless.
    let st = bare_households(1000);
    let occs: std::collections::BTreeSet<&str> = st
        .people
        .iter()
        .filter_map(|(_, p)| p.core.occupation.as_deref())
        .collect();
    assert!(occs.len() >= 12, "{occs:?}");
    // Village jobs: no town-only row in a countryside settlement of rank 0.
    assert!(
        !occs.contains("merchant") && !occs.contains("baker"),
        "{occs:?}"
    );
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
                if age >= CHILD_WORK_AGE + 0.01 {
                    assert_eq!(p.core.occupation, head.core.occupation);
                } else if age < CHILD_WORK_AGE - 0.01 {
                    assert_eq!(p.core.occupation, None);
                }
                // Born inside the mother's fertile window.
                assert!(age <= CHILD_LEAVES);
            }
            _ => {}
        }
    }
}

/// Households of `want` persons at a bare site whose jobs come from `place`.
pub(in super::super) fn households_at(place: &JobPlace, want: u32) -> WorldState {
    let cfg = EngineConfig::bare();
    let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    let seed = WorldSeed(77);
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let mut st = WorldState::new(seed, d.start());
    st.add_site(SiteState::new(BARE_SITE, BARE_LAT, BARE_LON, d.start()));
    let r = Roster::plan(seed, BARE_SITE, None, place, genesis_epoch(0), want).unwrap();
    materialise_all(&mut st, &or, &r);
    st
}

#[test]
pub(in super::super) fn genesis_household_heads_take_the_f5_weighted_job_of_their_place() {
    // A harbour town of rank 2 at the medieval tier: town-only, rank-2 and harbour-tag rows open.
    let place = JobPlace {
        tier: 3,
        rank: 2,
        in_town: true,
        reasons: vec![we_society::geo::Reason::Harbor],
    };
    let st = households_at(&place, 600);
    let pack = we_society::household::HouseholdPack::builtin();
    let rows = pack.job_rows(place.tier, place.rank, place.in_town, &place.reasons);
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
        in_town: false,
        reasons: Vec::new(),
    };
    let open: std::collections::BTreeSet<&str> = pack
        .job_rows(3, 0, false, &[])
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

#[test]
pub(in super::super) fn a_home_missing_from_the_map_lore_is_an_error() {
    let lore = MapLore::default();
    assert!(matches!(
        home_reasons(&lore, BARE_SITE),
        Err(GenesisError::Sim(_))
    ));
    let mut lore = lore;
    lore.site_reasons
        .insert(BARE_SITE, vec![we_society::geo::Reason::Coast]);
    assert_eq!(
        home_reasons(&lore, BARE_SITE).unwrap(),
        vec![we_society::geo::Reason::Coast]
    );
}

#[test]
pub(in super::super) fn every_pre_industrial_household_job_has_an_occupation_row() {
    let table = we_mind::OccupationTable::builtin();
    let missing: Vec<&str> = we_society::household::HouseholdPack::builtin()
        .jobs
        .iter()
        .filter(|j| j.first_tier <= 4)
        .map(|j| j.occupation.as_str())
        .filter(|o| table.get(o).is_none())
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}
