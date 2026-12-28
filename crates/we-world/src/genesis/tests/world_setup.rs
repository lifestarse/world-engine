//! Tests of bare and full world creation: starting facts, known people, pay, tech epochs, the star map and errors that end it.

use super::*;

#[test]
pub(super) fn a_bare_world_derives_nothing_and_populates_one_site() {
    let cfg = EngineConfig::bare();
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 7;
    let seed = WorldSeed(5);
    let d = derive(seed, &spec, &cfg).unwrap();
    assert!(d.model.is_none() && d.home.is_none());
    let (or, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    assert!(gaps.is_empty() && or.weather.is_some() && or.model.is_none());
    assert!(
        Arc::ptr_eq(&or.names, &d.names),
        "one names service per world"
    );
    let (st, _events, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    assert_eq!((st.people.len(), st.sites.len(), info.persons), (7, 1, 7));
    assert_eq!(info.home_site, BARE_SITE);
    let head = info.head.unwrap();
    // Everybody but the heads of households belongs to a household of the same site, and
    // everybody has a sex and a name.
    assert!(st.people.contains(head));
    assert!(st.people.iter().all(|(_, p)| match p.core.head {
        Some(h) => st.people.get(h).is_some_and(|x| x.core.site == p.core.site),
        None => p.core.relation == Some(Relation::Head),
    }));
    assert!(st
        .people
        .iter()
        .all(|(_, p)| p.core.sex.is_some() && p.core.name.is_some()));
    // Same inputs, same state.
    let (st2, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    assert_eq!(st.fingerprint().unwrap(), st2.fingerprint().unwrap());
    // A bad config stops genesis before anything is built.
    let bad = EngineConfig {
        block_years: 0,
        ..EngineConfig::bare()
    };
    assert!(matches!(
        derive(seed, &spec, &bad),
        Err(GenesisError::Config(_))
    ));
    spec.persons = 0;
    assert!(matches!(
        derive(seed, &spec, &cfg),
        Err(GenesisError::Spec(_))
    ));
}

/// The rows of s08 3.21 for a home with this city, address and occupation, as we-perception
/// seeds them.
pub(super) fn seeding_rows(
    who: ActorId,
    city: &str,
    address: &str,
    occupation: &str,
    at: Instant,
) -> Vec<we_contracts::world::MemoryRow> {
    use we_contracts::genesis::TechTier;
    use we_contracts::keys::{BiomeKey, CurrencyKey, PropKey};
    use we_contracts::world::{PlanetRef, ScenePoint, TierKey};
    use we_core::id::{CellId, PlanetId, ProvinceId};
    use we_core::units::Money;
    let home = HomeSetup {
        city_id: BARE_SITE,
        city_kind: TierKey::new("town").unwrap(),
        housing: PropKey::new("house").unwrap(),
        occupation: PropKey::new(occupation).unwrap(),
        workplace: PropKey::new("mill").unwrap(),
        address: address.to_string(),
        currency: CurrencyKey::new("crown").unwrap(),
        monthly_income: Money(1200),
        monthly_rent: Money(300),
        savings: Money(50),
        people: Vec::new(),
        belongings: Vec::new(),
        point: ScenePoint {
            planet: PlanetRef {
                seed: WorldSeed(1),
                path: [0, 0, 0, 0, 1],
                planet_id: PlanetId(9),
            },
            year: CosmicYear(0.0),
            lat: 45.0,
            lon: 10.0,
            cell: CellId(1),
            biome: BiomeKey::new("forest").unwrap(),
            elev_m: 100.0,
            t_mean_c: 10.0,
            is_land: true,
            settlement_id: BARE_SITE,
            settlement_name: city.to_string(),
            province_id: ProvinceId(2),
            province_name: "Vale".into(),
            country_id: None,
            country_name: None,
            local_people: 900,
            tech: TechTier::DEFAULT,
        },
    };
    let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    we_perception::knowledge::seed::first_life_rows(&spec, &home, who, at)
}

/// The starting facts of a genesis person are rows of s08 3.21: same key, value, source,
/// confidence and importance as the seeding table of we-perception.
#[test]
pub(super) fn starting_facts_are_rows_of_the_seeding_table() {
    let cfg = EngineConfig::bare();
    let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    let seed = WorldSeed(5);
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (mut st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let head = info.head.unwrap();
    // A bare site has no name and its head no given trade: give both, then seed anew.
    st.sites.get_mut(BARE_SITE).unwrap().name = Some("Oakford".into());
    let p = st.people.get_mut(head).unwrap();
    p.core.occupation = Some("miller".into());
    let address = p
        .ext
        .address
        .as_ref()
        .expect("genesis houses the head")
        .to_string();
    st.knowledge = we_perception::knowledge::Ledger::new(seed);
    let mut events = Vec::new();
    starting_knowledge(&mut st, &BTreeSet::from([head]), &mut events);
    assert!(events.is_empty(), "{events:?}");

    let who = ActorId::Person(head);
    let mem = st.knowledge.memory(who).unwrap();
    let table = seeding_rows(who, "Oakford", &address, "miller", st.now);
    let want = [
        ("home.address", address.as_str(), 0.95, 0.85),
        ("home.city", "Oakford", 0.95, 0.95),
        ("work.occupation", "miller", 0.95, 0.85),
    ];
    let keys: Vec<&str> = mem.records.keys().map(|k| k.as_str()).collect();
    assert_eq!(keys, want.map(|w| w.0));
    for (key, value, conf, imp) in want {
        let records = &mem.records[&FactId::new(key).unwrap()];
        assert_eq!(records.len(), 1, "{key}");
        let r = &records[0];
        assert_eq!(r.value, Value::text(value), "{key}");
        assert_eq!((r.conf, r.imp), (conf, imp), "{key}");
        let row = table.iter().find(|x| x.fact_id.as_str() == key).expect(key);
        assert_eq!(row.value.get(), &r.value.to_json(), "{key}");
        assert_eq!(
            (row.source, row.confidence, row.importance),
            (r.source, r.conf, r.imp),
            "{key}"
        );
    }
}

/// A name the generator refuses is a gap, and the person stays without one.
#[test]
pub(super) fn a_genesis_name_the_generator_refuses_is_a_gap() {
    let cfg = EngineConfig::bare();
    let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    let seed = WorldSeed(5);
    let d = derive(seed, &spec, &cfg).unwrap();
    let (mut or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let head = info.head.unwrap();
    // Whether the head gets a name in the base language `lang` of the site.
    let named = |or: &WorldOracles, lang: u32| {
        let mut st = st.clone();
        st.people.get_mut(head).unwrap().core.name = None;
        st.sites.get_mut(BARE_SITE).unwrap().name_lang = Some(lang);
        let mut events = Vec::new();
        name_people(&mut st, or, &BTreeSet::from([head]), &mut events);
        let some = st.people.get(head).unwrap().core.name.is_some();
        let code = format!("{}:{head:?}:", we_sim::vital::NAME_GAP);
        let gap = matches!(&events[..], [SimEvent::Gap { code: c }] if c.starts_with(&code));
        assert_eq!(
            (some, events.is_empty()),
            (!gap, !gap),
            "{lang}: {events:?}"
        );
        some
    };
    assert!((0..40).any(|lang| named(&or, lang)));
    or.names = tight_names();
    assert!(!(0..40).all(|lang| named(&or, lang)));
}

#[test]
pub(super) fn a_planet_path_outside_the_tree_is_a_spec_error() {
    use we_contracts::genesis::PlanetPreset;
    // A star has at most 12 planets, so index 12 names none. The path comes from the user's spec:
    // a wrong input, not a failure of the cosmos model.
    let spec = GenesisSpec {
        planet_preset: PlanetPreset::Path([0, 0, 0, 0, 12]),
        ..GenesisSpec::default()
    };
    assert!(spec.check().is_ok(), "only the cosmos knows the fan-out");
    match derive(WorldSeed(1), &spec, &small_cfg()) {
        Err(GenesisError::Spec(e)) => assert!(e.contains("component 4 = 12"), "{e}"),
        Err(e) => panic!("not a spec error: {e}"),
        Ok(d) => panic!("a world on {:?}", d.model.map(|m| m.refs.clone())),
    }
    // So are a negative index and a species the planet does not have.
    assert!(matches!(
        cosmos_error(CosmosError::NegativeComponent {
            index: 0,
            value: -1
        }),
        GenesisError::Spec(_)
    ));
    assert!(matches!(
        cosmos_error(CosmosError::MissingSpecies(SpeciesId(5))),
        GenesisError::Spec(_)
    ));
    // A failure of the model itself is not blamed on the spec.
    assert!(matches!(
        cosmos_error(CosmosError::NoSky("no orbit".into())),
        GenesisError::Cosmos(_)
    ));
    assert!(matches!(
        cosmos_error(CosmosError::FounderUnfit),
        GenesisError::Cosmos(_)
    ));
}

/// A full world on a coarse planet.
pub(super) fn small_cfg() -> EngineConfig {
    EngineConfig {
        cosmos_subdiv: 2,
        ..EngineConfig::default()
    }
}

/// The same with a chronicle that has the space branch.
pub(super) fn space_cfg() -> EngineConfig {
    use we_contracts::genesis::{ChronicleConfig, TechConfig};
    let tech = TechConfig::Chronicle(ChronicleConfig {
        space: true,
        ..ChronicleConfig::default()
    });
    EngineConfig {
        tech,
        ..small_cfg()
    }
}

/// The life service and the genesis planet of a seed, built as `derive` does, with the biosphere
/// of the snapshot year (`first_home` replaces it for each candidate year).
pub(super) fn planet_of(
    seed: WorldSeed,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
) -> Result<(LifeService, PlanetModel), CosmosError> {
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: cfg.cosmos_subdiv,
        ..CosmosConfig::default()
    })
    .unwrap();
    let life = LifeService::new(
        LifeConfig {
            human_share: cfg.human_share,
        },
        None,
    )
    .unwrap();
    let planet = cosmos.try_genesis_world(seed, spec)?;
    let mut model = assemble(&cosmos, &planet)?;
    let year = model.window.snapshot;
    model.with_life(&life, spec, year)?;
    Ok((life, model))
}

impl TargetProvider for BrokenSky {
    fn targets(
        &self,
        _: &CivWorld,
    ) -> Result<Vec<we_society::civ::chronicle::SpaceTarget>, we_society::civ::space::TargetError>
    {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(we_society::civ::space::TargetError(
            "the star map is torn".into(),
        ))
    }
    fn minds(&self, _: &CivWorld, _: &we_society::civ::chronicle::SpaceTarget, _: f64) -> bool {
        false
    }
}

#[test]
pub(super) fn a_broken_star_map_ends_genesis_at_the_first_year() {
    let cfg = space_cfg();
    assert!(cfg.first_tries > 1);
    let spec = GenesisSpec::default();
    let (life, model) = planet_of(WorldSeed(1), &spec, &cfg).unwrap();
    let asked = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let society = SocietyEngine::new(cfg.tech.clone(), world_names())
        .with_targets(Arc::new(BrokenSky(asked.clone())));
    match first_home(model, &life, society, &spec, &cfg) {
        Err(GenesisError::Cosmos(e)) => assert_eq!(e, "space targets: the star map is torn"),
        Err(e) => panic!("not a cosmos error: {e}"),
        Ok(_) => panic!("a home under a broken star map"),
    }
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "another year was tried"
    );
}

#[test]
pub(super) fn conditions_the_life_model_refuses_end_genesis_with_its_error() {
    let cfg = small_cfg();
    assert!(cfg.first_tries > 1);
    let spec = GenesisSpec::default();
    let (life, mut model) = planet_of(WorldSeed(1), &spec, &cfg).unwrap();
    model.conditions.star_age_gyr = f64::NAN;
    // The conditions are the same in every year: neither a year without a biosphere nor a home
    // under the biosphere the model already has.
    match first_home(
        model,
        &life,
        SocietyEngine::new(cfg.tech.clone(), world_names()),
        &spec,
        &cfg,
    ) {
        Err(GenesisError::Cosmos(e)) => assert!(e.contains("star_age_gyr"), "{e}"),
        Err(e) => panic!("not a cosmos error: {e}"),
        Ok(_) => panic!("a home on a planet the life model refuses"),
    }
}

/// The rates of the disasters are those of this planet: its volcanism (per unit of
/// surface: the tiers take the area), its distance to the star and the small bodies of its system. What is not known is a gap.
#[test]
pub(super) fn the_cataclysm_rates_are_those_of_the_planet() {
    use we_hazards::cataclysm::PlanetInput;
    let (_, model) = planet_of(WorldSeed(1), &GenesisSpec::default(), &small_cfg()).unwrap();
    let t = model.cosmic_year(0.0);
    let mut input = PlanetInput::from(&model.cataclysm_planet(0.0));
    let mut gaps = Vec::new();
    let r = cataclysm_rates(&model, &input, &mut gaps);
    assert!(gaps.is_empty(), "{gaps:?}");
    assert_eq!(r.volcano_factor, Some(input.volcanism_index));
    assert_eq!(r.flare_factor, Some(1.0 / (input.a_au * input.a_au)));
    // The law times the area of the tiers gives back the impacts of the orbits, at both fitted diameters.
    let law = r.impact.expect("an impact law");
    for d in [IMPACT_FIT_KM.0, IMPACT_FIT_KM.1] {
        let want =
            we_astro::orbits::impacts::total_impact_rate(&model.system, &model.system.home, d, t)
                .unwrap();
        let got = input.area() * law.coeff * we_core::math::powf(d, -law.slope);
        assert!((got / want - 1.0).abs() < 1e-9, "{d} km: {got} {want}");
    }
    // Twice as far from its star a planet has a quarter of the flares; a quiet one has no eruptions.
    input.a_au *= 2.0;
    input.volcanism_index = 0.0;
    let far = cataclysm_rates(&model, &input, &mut gaps);
    assert!((far.flare_factor.unwrap() / r.flare_factor.unwrap() - 0.25).abs() < 1e-12);
    assert_eq!(far.volcano_factor, Some(0.0));
    input.a_au = f64::NAN;
    let unknown = cataclysm_rates(&model, &input, &mut gaps);
    assert_eq!(unknown.flare_factor, None);
    assert!(
        gaps.len() == 1 && gaps[0].starts_with("world.cataclysm.distance"),
        "{gaps:?}"
    );
}

/// The epochs come from `WorldConfig.tech`, not from the tech the society engine was built with.
#[test]
pub(super) fn the_cataclysm_tech_epochs_follow_the_tech_of_the_configuration() {
    use we_contracts::genesis::TechTier;
    let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), small_cfg());
    let mut d = derive(seed, &spec, &cfg).unwrap();
    // The species of the home, named, so that no other tech can move the lead to another one.
    let spec = GenesisSpec {
        species: d.species,
        ..spec
    };
    let from = d.year.floor() as i64;
    let step = from + TECH_HORIZON_YEARS / 4;
    // The engine's own tech has another step at another year.
    let own = TechConfig::Schedule {
        initial: spec.tech,
        changes: vec![(step + 100, TechTier::Industrial)],
    };
    d.society = Some(Arc::new(SocietyEngine::new(own, d.names.clone())));
    let epochs_under = |tech: TechConfig| {
        let cfg = EngineConfig {
            tech,
            ..cfg.clone()
        };
        let (or, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let gaps: Vec<String> = gaps
            .into_iter()
            .filter(|g| g.starts_with("world.cataclysm.tech"))
            .collect();
        (
            or.cataclysm.expect("a cataclysm schedule").state().tech,
            gaps,
        )
    };
    let (got, gaps) = epochs_under(TechConfig::Schedule {
        initial: spec.tech,
        changes: vec![(step, TechTier::Modern)],
    });
    assert!(gaps.is_empty(), "{gaps:?}");
    let want = tech_epochs(
        &Epoch::new(d.start()),
        spec.tech,
        &[(step, TechTier::Modern)],
        from + TECH_HORIZON_YEARS,
    )
    .unwrap();
    assert_eq!(got, want);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[0].warheads == 0 && got[1].warheads > 0, "{got:?}");
    // A tech that contradicts the genesis tier is a gap, not the timeline of the engine's own tech.
    let (got, gaps) = epochs_under(TechConfig::Schedule {
        initial: TechTier::Modern,
        changes: Vec::new(),
    });
    let fault = SocietyFault::TechMismatch {
        want: spec.tech,
        have: TechTier::Modern,
    };
    assert_eq!(gaps, vec![format!("world.cataclysm.tech:{fault}")]);
    assert!(got.is_empty(), "{got:?}");
}

/// truth:T3: the kin of the genesis household have the occupation of their home record, and a
/// known person without one gets none.
#[test]
pub(super) fn known_people_bring_their_occupation_into_the_world() {
    use we_contracts::keys::PropKey;
    use we_contracts::world::{KnownPerson, RelationKey};
    let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), small_cfg());
    let mut d = derive(seed, &spec, &cfg).unwrap();
    let home = d.home.as_mut().unwrap();
    let settlement_id = home.city_id;
    let brother = |id: u64, occupation: Option<&str>| KnownPerson {
        person_id: PersonId(id),
        name: format!("Brother {id}"),
        relation: RelationKey::new("brother").unwrap(),
        settlement_id,
        city: "home".into(),
        sex: Some(Sex::Male),
        occupation: occupation.map(|o| PropKey::new(o).unwrap()),
    };
    home.people = vec![brother(11, Some("weaver")), brother(12, None)];
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let occupation = |id: u64| {
        let pid = we_sim::det::person_id(seed, &format!("genesis.kin.{id}"));
        st.people
            .get(pid)
            .expect("a known person is in the world")
            .core
            .occupation
            .as_deref()
    };
    assert_eq!((occupation(11), occupation(12)), (Some("weaver"), None));
}

/// society-port-planet#0: the settlements around the home pay in the money of their country. Those of the
/// home country have the home's reference income, and so does the wage of a relative who lives there.
#[test]
pub(super) fn settlements_pay_on_the_scale_of_their_country() {
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let mut d = derive(seed, &GenesisSpec::default(), &cfg).unwrap();
    let map = d.map.clone().unwrap();
    let home = d.home.as_mut().unwrap();
    let country = map.settlement(home.city_id).unwrap().country_id;
    let away = map
        .settlements
        .iter()
        .find(|s| s.settlement_id != home.city_id && s.country_id == country)
        .expect("a second settlement of the home country");
    // Far from the default of a site (3000).
    home.monthly_income = Money(250_000);
    let friend = home
        .people
        .iter_mut()
        .find(|k| k.relation.as_str() == "friend")
        .expect("every home has a friend");
    friend.settlement_id = away.settlement_id;
    let natural = format!("genesis.kin.{}", friend.person_id.0);
    let trade = friend.occupation.clone().expect("the friend works");

    // Every settlement of the map is active.
    let spec = GenesisSpec {
        active_settlements: map.settlements.len() as u32,
        ..GenesisSpec::default()
    };
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let model = d.model.as_ref().unwrap();
    let money_seed = polity_seed(&model.conditions, model.biosphere.as_ref().unwrap());
    let money = |c: Option<PolityId>| CountryMoney::of(money_seed, c.map_or(0, |c| c.0));
    let mut abroad = 0;
    for (id, s) in st.sites.iter() {
        if s.polity == country {
            assert_eq!(s.ref_income, Money(250_000), "{id:?}");
        } else {
            abroad += 1;
            let (own, here) = (money(s.polity), money(country));
            let want = 250_000.0 * own.base / here.base;
            assert!(
                (s.ref_income.0 as f64 - want).abs() <= own.step(),
                "{id:?}: {:?} for {want}",
                s.ref_income
            );
        }
    }
    assert!(abroad > 0, "a country beside the home's");
    let (_, p) = st
        .people
        .iter()
        .find(|(_, p)| p.core.natural == natural)
        .unwrap();
    assert_eq!(p.core.site, away.settlement_id);
    let wage = p.econ.job.as_ref().expect("a job").wage.0 as f64;
    let usual = 250.0
        * f64::from(
            we_mind::mind::occupations::occupation(trade.as_str())
                .expect("a row")
                .income_permille,
        );
    assert!(
        (0.5..1.5).contains(&(wage / usual)),
        "{wage} for about {usual}"
    );
}

/// society-port-planet#50, #51, #53: a colleague and a boss with trades of their own work in the head's
/// building, and it stands as long as somebody works there, also when the head is dead.
#[test]
pub(super) fn the_colleague_and_the_boss_work_in_the_heads_building() {
    use crate::places::{place_id, site_graph, work_key};
    use we_contracts::keys::PropKey;
    let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), small_cfg());
    let mut d = derive(seed, &spec, &cfg).unwrap();
    let home = d.home.as_mut().unwrap();
    let site = home.city_id;
    // Three trades of the workplace kind "workshop".
    (home.occupation, home.workplace) = (
        PropKey::new("potter").unwrap(),
        PropKey::new("workshop").unwrap(),
    );
    let mut naturals = Vec::new();
    for (rel, trade) in [("colleague", "carpenter"), ("boss", "tailor")] {
        let k = home
            .people
            .iter_mut()
            .find(|k| k.relation.as_str() == rel)
            .unwrap();
        k.occupation = Some(PropKey::new(trade).unwrap());
        naturals.push(format!("genesis.kin.{}", k.person_id.0));
    }
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (mut st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let head = info.head.unwrap();
    let work = place_id(seed, site, &work_key("potter"));
    let others: Vec<PersonId> = naturals
        .iter()
        .map(|n| we_sim::det::person_id(seed, n))
        .collect();
    let g = site_graph(&st, site, false);
    for pid in others.iter().chain([&head]) {
        assert_eq!(g.work_of[pid], work, "{pid:?}");
    }
    for pid in &others {
        assert_eq!(
            st.people
                .get(*pid)
                .unwrap()
                .econ
                .job
                .as_ref()
                .unwrap()
                .place,
            Some(work)
        );
    }
    // Everybody else in the settlement who is a potter is gone with the head.
    let potters: Vec<PersonId> = g
        .work_of
        .iter()
        .filter(|(pid, at)| **at == work && !others.contains(*pid))
        .map(|(pid, _)| *pid)
        .collect();
    assert!(potters.contains(&head));
    for pid in potters {
        st.people.get_mut(pid).unwrap().core.alive = false;
    }
    let g = site_graph(&st, site, false);
    assert_eq!(g.place(work).map(|p| p.key.as_str()), Some("work.potter"));
    assert!(
        others.iter().all(|pid| g.work_of[pid] == work),
        "{:?}",
        g.work_of
    );
}

impl TargetProvider for Recorded {
    fn targets(
        &self,
        w: &CivWorld,
    ) -> Result<Vec<we_society::civ::chronicle::SpaceTarget>, we_society::civ::space::TargetError>
    {
        let t = self.0.targets(w)?;
        lock(&self.1).push((w.clone(), t.clone()));
        Ok(t)
    }
    fn minds(&self, w: &CivWorld, t: &we_society::civ::chronicle::SpaceTarget, y: f64) -> bool {
        self.0.minds(w, t, y)
    }
}

#[test]
pub(super) fn genesis_asks_the_real_star_map_for_the_targets_of_the_home_world() {
    let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), space_cfg());
    let asked = Asked::default();
    let got = derive_with(seed, &spec, &cfg, |c| {
        Arc::new(Recorded(star_map(c), asked.clone()))
    });
    // The chronicle decides the tier of the year, so the default tier may have no home; nothing
    // else may fail.
    match got {
        Ok(_) | Err(GenesisError::NoSuitablePlace { .. }) => {}
        Err(e) => panic!("{e}"),
    }
    // The home world was asked for, and the answer is the star map of a service with the same
    // genesis planet.
    let cosmos = Arc::new(
        PlanetCosmosService::new(CosmosConfig {
            subdiv: cfg.cosmos_subdiv,
            ..CosmosConfig::default()
        })
        .unwrap(),
    );
    let home = cosmos.try_genesis_world(seed, &spec).unwrap();
    let asked = lock(&asked);
    let (w, t) = asked.first().expect("the provider is asked");
    assert_eq!((w.path, w.planet), (home.path, home.planet_id.0));
    assert!(!t.is_empty());
    assert_eq!(*t, CosmosTargets::new(cosmos).targets(w).unwrap());
}
