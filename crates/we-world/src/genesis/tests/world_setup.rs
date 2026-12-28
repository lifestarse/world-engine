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
        in_town: false,
        holder: None,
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
    starting_knowledge(&mut st, &or, &BTreeSet::from([head]), &mut events);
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
    assert_eq!(d.world_spec, spec);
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
    // At 40 every brother is of an age to work.
    let (seed, spec, cfg) = (
        WorldSeed(1),
        GenesisSpec {
            age_years: Some(40.0),
            species: Some(HUMAN_ID),
            ..GenesisSpec::default()
        },
        small_cfg(),
    );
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
        in_town: false,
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

/// household 1: every settlement pays on the scale of its country and of its own size, whatever the income of the home
/// is; the head has that income all the same, and a friend in another town the pay of that town.
#[test]
pub(super) fn settlements_pay_on_the_scale_of_their_country() {
    use we_society::tech::tier_of;
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let grown = GenesisSpec {
        age_years: Some(40.0),
        species: Some(HUMAN_ID),
        ..GenesisSpec::default()
    };
    let mut d = derive(seed, &grown, &cfg).unwrap();
    let map = d.map.clone().unwrap();
    let home = d.home.as_mut().unwrap();
    let away = map
        .settlements
        .iter()
        .find(|s| s.settlement_id != home.city_id && s.population > 0)
        .expect("a second settlement");
    // Far from every scale of the map.
    home.monthly_income = Money(250_000);
    let friend = home
        .people
        .iter_mut()
        .find(|k| k.relation.as_str() == "friend")
        .expect("every home has a friend");
    friend.settlement_id = away.settlement_id;
    let natural = format!("{KIN_KEY}{}", friend.person_id.0);
    let trade = friend.occupation.clone().expect("the friend works");

    // Every settlement of the map is active.
    let spec = GenesisSpec {
        active_settlements: map.settlements.len() as u32,
        ..grown
    };
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let model = d.model.as_ref().unwrap();
    let money_seed = polity_seed(&model.conditions, model.biosphere.as_ref().unwrap());
    let mut countries = BTreeSet::new();
    for (id, s) in st.sites.iter() {
        let on_map = map.settlement(id).expect("a settlement of the map");
        let money = CountryMoney::of(money_seed, on_map.country_id.map_or(0, |c| c.0));
        countries.insert(on_map.country_id);
        assert_eq!(
            s.ref_income,
            Money(money.reference(tier_of(on_map.urban).rank())),
            "{id:?}"
        );
    }
    assert!(countries.len() > 1, "a country beside the home's");
    let head = st.people.get(info.head.unwrap()).unwrap();
    assert_eq!(
        head.econ.job.as_ref().expect("the head works").wage,
        Money(250_000)
    );
    let (_, p) = st
        .people
        .iter()
        .find(|(_, p)| p.core.natural == natural)
        .unwrap();
    assert_eq!(p.core.site, away.settlement_id);
    let wage = p.econ.job.as_ref().expect("a job").wage.0 as f64;
    let permille = f64::from(
        we_mind::mind::occupations::occupation(trade.as_str())
            .expect("a row")
            .income_permille,
    );
    let usual = st.sites.get(p.core.site).unwrap().ref_income.0 as f64 * permille / 1000.0;
    assert!(
        (0.5..1.5).contains(&(wage / usual)),
        "{wage} for about {usual}"
    );
}

/// household 2: the head has the income, the rent, the savings and the things his home was drawn with, and the landlord of
/// his people is the one he owes the rent.
#[test]
pub(super) fn the_head_lives_by_his_home() {
    use we_contracts::effect::Party;
    use we_contracts::keys::{GoodId, PropKey};
    use we_contracts::world::RelationKey;
    use we_mind::person::money::{good, Housing};
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let spec = GenesisSpec {
        age_years: Some(40.0),
        species: Some(HUMAN_ID),
        ..GenesisSpec::default()
    };
    let mut d = derive(seed, &spec, &cfg).unwrap();
    let home = d.home.as_mut().unwrap();
    home.housing = PropKey::new("rented_house").unwrap();
    (home.monthly_income, home.monthly_rent, home.savings) = (Money(1780), Money(400), Money(500));
    home.belongings = ["knife", "pouch", "fire_striker", "sickle", "torch", "coat"]
        .map(|g| GoodId::new(g).unwrap())
        .to_vec();
    home.people.retain(|k| k.relation.as_str() != "landlord");
    let owner = home
        .people
        .iter_mut()
        .find(|k| k.relation.as_str() == "neighbour")
        .expect("every home has a neighbour");
    owner.relation = RelationKey::new("landlord").unwrap();
    let landlord = we_sim::det::person_id(seed, &format!("{KIN_KEY}{}", owner.person_id.0));
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let head = st.people.get(info.head.unwrap()).unwrap();
    assert_eq!(
        head.econ.job.as_ref().expect("the head works").wage,
        Money(1780)
    );
    let lease = head.econ.home.as_ref().expect("a home");
    assert_eq!(
        (lease.housing, lease.rent, lease.landlord),
        (Housing::Rented, Money(400), Party::Person(landlord))
    );
    let cash = head.econ.wallet.cash.0;
    assert!((500..=500 + 1780).contains(&cash), "{cash}");
    for thing in ["flint_steel", "sickle", "coat"] {
        assert!(
            head.econ.stock.count(&good(thing)) > 0,
            "{thing}: {:?}",
            head.econ.stock
        );
    }
    // The landlord lives in a home of his own.
    let his = st
        .people
        .get(landlord)
        .unwrap()
        .econ
        .home
        .as_ref()
        .expect("a home");
    assert_eq!((his.housing, his.rent), (Housing::Owned, Money(0)));
}

/// household 3 and 13: what people start with is written down as brought in from outside, and every address has one lease.
#[test]
pub(super) fn money_and_goods_come_from_the_world() {
    use we_mind::person::{money::good, total_cash, total_goods, Econ};
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let spec = GenesisSpec {
        persons: 40,
        ..GenesisSpec::default()
    };
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let econ: BTreeMap<PersonId, Econ> = st
        .people
        .iter()
        .map(|(id, p)| (id, p.econ.clone()))
        .collect();
    assert!(econ.values().any(|e| e.wallet.cash.0 > 0));
    assert_eq!(total_cash(&econ, &st.accounts), 0);
    let mut goods: BTreeSet<_> = econ
        .values()
        .flat_map(|e| e.stock.0.keys().cloned())
        .collect();
    goods.extend([good("groceries"), good("portion")]);
    for g in &goods {
        assert_eq!(total_goods(&econ, &st.accounts, g), 0, "{g:?}");
    }
    let mut leases = BTreeSet::new();
    for (_, p) in st.people.iter().filter(|(_, p)| p.econ.home.is_some()) {
        let at = p.ext.address.expect("a lease has an address");
        assert!(
            leases.insert((p.core.site, at)),
            "{}: a second lease of {at}",
            p.core.natural
        );
    }
}

/// household 4: a child of five lives with a parent, who has the trade, the wage and the rent of the home.
#[test]
pub(super) fn a_child_of_five_lives_with_a_parent() {
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let spec = GenesisSpec {
        age_years: Some(5.0),
        species: Some(HUMAN_ID),
        ..GenesisSpec::default()
    };
    let d = derive(seed, &spec, &cfg).unwrap();
    let home = d.home.as_ref().unwrap();
    let holder = home.holder.expect("somebody keeps the home of a child");
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let child = info.head.unwrap();
    let c = st.people.get(child).unwrap();
    assert!(c.core.occupation.is_none() && c.econ.job.is_none());
    let facts = &st.knowledge.memory(ActorId::Person(child)).unwrap().records;
    assert!(!facts.contains_key(&FactId::new("work.occupation").unwrap()));
    let parent = c.core.head.expect("he has somebody to live with");
    assert_eq!(
        parent,
        we_sim::det::person_id(seed, &format!("{KIN_KEY}{}", holder.0))
    );
    assert!([c.core.mother, c.core.father].contains(&Some(parent)));
    let p = st.people.get(parent).unwrap();
    assert_eq!(p.core.relation, Some(Relation::Head));
    assert_eq!(p.ext.address, c.ext.address);
    assert!(
        p.core.age_years(st.now) - 5.0 > MOTHER_FIRST - 3.0,
        "{}",
        p.core.age_years(st.now)
    );
    assert_eq!(p.core.occupation.as_deref(), Some(home.occupation.as_str()));
    assert_eq!(
        p.econ.job.as_ref().expect("a job").wage,
        home.monthly_income
    );
    assert_eq!(
        p.econ.home.as_ref().expect("a home").rent,
        home.monthly_rent
    );
    assert!(c.econ.home.is_none(), "one home, one rent");
    // Nobody is the child or the workmate of a child of five.
    let of_him = |id: PersonId| {
        st.people
            .iter()
            .any(|(_, x)| [x.core.mother, x.core.father].contains(&Some(id)))
    };
    assert!(!of_him(child));
    assert!(st
        .people
        .iter()
        .all(|(_, x)| x.core.head != Some(parent) || x.core.relation != Some(Relation::Colleague)));
}

/// household 6: the spouse of a man is a woman, by word and by body.
#[test]
pub(super) fn a_male_head_has_a_wife() {
    let cfg = small_cfg();
    let spec = GenesisSpec {
        sex: Some(Sex::Male),
        age_years: Some(35.0),
        species: Some(HUMAN_ID),
        ..GenesisSpec::default()
    };
    let found = (1..=40).map(WorldSeed).find_map(|seed| {
        let d = derive(seed, &spec, &cfg).ok()?;
        let has = |word: &[&str]| {
            d.home
                .as_ref()
                .is_some_and(|h| h.people.iter().any(|k| word.contains(&k.relation.as_str())))
        };
        assert!(!has(&["husband"]), "{seed:?}");
        (has(&["wife"]) && has(&["son", "daughter"])).then_some((seed, d))
    });
    let (seed, d) = found.expect("a home with a wife and a child");
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let head = info.head.unwrap();
    let (wife, w) = st
        .people
        .iter()
        .find(|(_, p)| p.core.head == Some(head) && p.core.relation == Some(Relation::Wife))
        .expect("a wife");
    assert_eq!(
        (st.people.get(head).unwrap().core.sex, w.core.sex),
        (Some(Sex::Male), Some(Sex::Female))
    );
    let child = |p: &we_sim::state::Person| {
        matches!(p.core.relation, Some(Relation::Son | Relation::Daughter))
            && p.core.natural.starts_with(KIN_KEY)
    };
    for (_, c) in st.people.iter().filter(|(_, p)| child(p)) {
        assert_eq!((c.core.mother, c.core.father), (Some(wife), Some(head)));
    }
}

/// household 11, genesis-choice 7: before the metal nobody has coin, rent or letters, and work is paid in food.
#[test]
pub(super) fn a_neolithic_home_has_no_coin() {
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let spec = GenesisSpec {
        persons: 40,
        age_years: Some(40.0),
        species: Some(HUMAN_ID),
        ..neolithic()
    };
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    assert!(st.sites.iter().all(|(_, s)| s.ref_income == Money::ZERO));
    let mut fed = 0;
    for (_, p) in st.people.iter() {
        let name = &p.core.natural;
        assert_eq!(p.econ.wallet.cash, Money::ZERO, "{name}");
        assert!(
            p.econ.home.as_ref().is_none_or(|h| h.rent == Money::ZERO),
            "{name}"
        );
        assert_ne!(p.core.relation, Some(Relation::Landlord), "{name}");
        assert_eq!(p.literacy.unwrap_or(0), 0, "{name}");
        if let Some(j) = &p.econ.job {
            assert_eq!(j.wage, Money::ZERO, "{name}");
            fed += u32::from(j.food > 0);
        }
    }
    assert!(
        fed > 0
            && st
                .people
                .get(info.head.unwrap())
                .unwrap()
                .econ
                .job
                .is_some()
    );
}

/// genesis-choice 1: a year of the spec is the only one tried, and it is refused with its reason.
#[test]
pub(super) fn a_named_year_is_the_year_of_the_world() {
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let any = derive(seed, &GenesisSpec::default(), &cfg).unwrap();
    let year = any.year as i64 + 7;
    let in_year = |tech_year: i64| GenesisSpec {
        tech_year: Some(tech_year),
        ..GenesisSpec::default()
    };
    let d = derive(seed, &in_year(year), &cfg).unwrap();
    assert_eq!((d.year, d.attempts), (year as f64, 1));
    assert_eq!(
        d.start().minute(),
        Minute::from_years_ceil(year as f64).unwrap()
    );
    let refused = |spec: &GenesisSpec, cfg: &EngineConfig| match derive(seed, spec, cfg) {
        Err(GenesisError::Spec(e)) => e,
        Err(e) => panic!("not a spec error: {e}"),
        Ok(d) => panic!("a world of the year {}", d.year),
    };
    refused(&in_year(-1), &cfg);
    let early = refused(&in_year(1), &cfg);
    assert!(
        early.contains("tech_year 1") && early.contains("known from year"),
        "{early}"
    );
    let changes = vec![(year + 93, TechTier::Medieval)];
    let bronze = EngineConfig {
        tech: TechConfig::Schedule {
            initial: TechTier::Bronze,
            changes,
        },
        ..small_cfg()
    };
    let spec = GenesisSpec {
        tech: TechTier::Medieval,
        species: Some(HUMAN_ID),
        ..in_year(year)
    };
    let why = refused(&spec, &bronze);
    assert!(
        why.contains(&format!("tech_year {year}")) && why.contains("Bronze"),
        "{why}"
    );
}

/// genesis-choice 3: a people without fire never gets to the metal: a wrong spec, whatever the year.
#[test]
pub(super) fn a_people_without_fire_is_refused_a_medieval_home() {
    let spec = GenesisSpec {
        tech: TechTier::Medieval,
        ..GenesisSpec::default()
    };
    let mut p = native(70.0, 16.0, 75.0);
    p.fire = false;
    match world_of(&p, &spec, &small_cfg()) {
        Err(GenesisError::Spec(e)) => {
            assert!(
                e.contains(&p.species_id.to_string())
                    && e.contains("cannot handle fire")
                    && !e.contains("schedule"),
                "{e}"
            );
        }
        Err(e) => panic!("not a spec error: {e}"),
        Ok(_) => panic!("a medieval home without fire"),
    }
}

/// genesis-choice 6: the names given in the world are of the language of the names on its map, in every province.
#[test]
pub(super) fn the_language_of_a_town_is_that_of_its_province() {
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let spec = GenesisSpec {
        active_settlements: 3,
        ..GenesisSpec::default()
    };
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let model = d.model.as_ref().unwrap();
    assert_eq!(
        st.lang_seed,
        we_society::engine::name_seed(&model.conditions, model.biosphere.as_ref().unwrap())
    );
    let map = d.map.as_ref().unwrap();
    for (id, s) in st.sites.iter() {
        let province = map.settlement(id).unwrap().province_id;
        assert_eq!(
            s.name_lang,
            Some(d.prov_lang[province.0 as usize]),
            "{id:?}"
        );
    }
    assert!(
        st.people.iter().all(|(_, p)| !p.langs.is_empty()),
        "everybody speaks"
    );
}

/// genesis-choice 8: nobody asks more people into a settlement than live there; what is missing is said once.
#[test]
pub(super) fn a_small_home_has_no_more_residents_than_people() {
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let spec = GenesisSpec {
        persons: 1000,
        ..GenesisSpec::default()
    };
    let mut d = derive(seed, &spec, &cfg).unwrap();
    let id = home_site(&d);
    let people = vec![SpeciesCount {
        species_id: d.species.unwrap(),
        people: 300,
    }];
    let mut map = (**d.map.as_ref().unwrap()).clone();
    let s = map
        .settlements
        .iter_mut()
        .find(|s| s.settlement_id == id)
        .unwrap();
    (s.population, s.species) = (300, people.clone());
    let mut counts = (**d.counts.as_ref().unwrap()).clone();
    counts.species.insert(id, people);
    counts.people.insert(id, 300);
    (d.map, d.counts) = (Some(Arc::new(map)), Some(Arc::new(counts)));
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, events, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let epoch = first_epochs(&spec, &cfg, &d, &st, &or)
        .into_iter()
        .find(|e| e.home)
        .unwrap();
    assert_eq!((epoch.want, epoch.base), (300, genesis_household(&st, id)));
    assert_eq!(planned(seed, epoch.clone()).persons(), 300 - epoch.base);
    let gaps: Vec<&String> = events
        .iter()
        .filter_map(|e| {
            if let SimEvent::Gap { code } = e {
                Some(code)
            } else {
                None
            }
        })
        .collect();
    let said = gaps
        .iter()
        .filter(|c| {
            c.starts_with("world.genesis.persons:") && c.contains("1000 asked, 300 live there")
        })
        .count();
    assert_eq!(said, 1, "{gaps:?}");
}

/// genesis-choice 9: every active settlement has residents of its own, and a relative in another town has neighbours there.
#[test]
pub(super) fn every_town_in_play_has_residents() {
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let grown = GenesisSpec {
        age_years: Some(40.0),
        species: Some(HUMAN_ID),
        ..GenesisSpec::default()
    };
    let spec = GenesisSpec {
        active_settlements: 3,
        persons: 40,
        ..grown.clone()
    };
    let mut d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let active: Vec<SiteId> = st
        .sites
        .iter()
        .filter(|(_, s)| s.lod == Lod::Active)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(active.len(), 3);
    let epochs = first_epochs(&spec, &cfg, &d, &st, &or);
    for id in active {
        let e = epochs.iter().find(|e| e.site == id).expect("a roster");
        assert_eq!(
            u64::from(e.want),
            st.sites.get(id).unwrap().population.min(40),
            "{id:?}"
        );
        assert!(!st.residents(id).is_empty(), "{id:?}");
    }

    // The default: one person asked for, and a friend in the biggest other town.
    let map = d.map.clone().unwrap();
    let home = d.home.as_mut().unwrap();
    let away = map
        .settlements
        .iter()
        .filter(|s| s.settlement_id != home.city_id)
        .max_by_key(|s| s.population)
        .unwrap();
    for k in &mut home.people {
        k.settlement_id = home.city_id;
    }
    home.people
        .iter_mut()
        .find(|k| k.relation.as_str() == "friend")
        .unwrap()
        .settlement_id = away.settlement_id;
    let (or, _) = oracles(seed, &grown, &cfg, &d, Epoch::new(d.start()));
    let (st, _, _) = populate(seed, &grown, &cfg, &d, &or).unwrap();
    let epochs = first_epochs(&grown, &cfg, &d, &st, &or);
    let there = epochs
        .iter()
        .find(|e| e.site == away.settlement_id)
        .expect("a roster where the friend lives");
    assert_eq!((there.home, there.base), (false, 1));
    assert_eq!(
        u64::from(there.want),
        away.population.min(u64::from(SURROUND_PERSONS))
    );
    let near = st
        .people
        .iter()
        .filter(|(_, p)| {
            p.core.site == away.settlement_id && p.core.natural.starts_with("genesis.at.")
        })
        .count();
    assert!(near > 0, "nobody lives beside the friend");
    // He is no resident of the home.
    let (home, kin) = (
        home_site(&d),
        st.people
            .iter()
            .filter(|(_, p)| p.core.natural.starts_with(KIN_KEY))
            .count() as u32,
    );
    assert_eq!(
        genesis_household(&st, home),
        kin,
        "the head, and all the kin but the friend"
    );
}

/// travel 14: the journeys of the world are those of the society on its genesis map.
#[test]
pub(super) fn the_ways_between_the_settlements_are_those_of_the_map() {
    use we_sim::oracles::TripUnavailable;
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let spec = GenesisSpec {
        active_settlements: 4,
        ..GenesisSpec::default()
    };
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    assert!(
        !gaps.iter().any(|g| g.starts_with("world.travel")),
        "{gaps:?}"
    );
    let trips = or.trips.clone().expect("a world with a map has ways");
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let (map, model, society) = (
        d.map.as_ref().unwrap(),
        d.model.as_ref().unwrap(),
        d.society.as_ref().unwrap(),
    );
    let (home, year) = (home_site(&d), d.start().year());
    let from = map.settlement(home).unwrap();
    let here = society
        .point_at(&*model.surface, map, from.lat, from.lon)
        .unwrap();
    let mut reached = 0;
    for id in map
        .settlements
        .iter()
        .map(|s| s.settlement_id)
        .filter(|id| *id != home)
    {
        let want = society
            .trip(&*model.surface, map, &here, id)
            .map_err(|_| TripUnavailable::NoRoute);
        if st.sites.contains(id) {
            reached += 1;
        }
        // A settlement beyond the sea is refused by both.
        assert_eq!(trips.trip(home, id, year), want, "{id:?}");
    }
    assert!(reached >= 3);
    let nowhere = SiteId {
        cell: home.cell,
        nth: 9_999,
    };
    assert!(matches!(
        trips.trip(home, nowhere, year),
        Err(TripUnavailable::Unknown(_))
    ));
}

/// clock 6: the day of a settlement is that of its planet at its longitude, whatever the bare place says.
#[test]
pub(super) fn the_day_of_a_settlement_is_that_of_the_planet() {
    let mut cfg = small_cfg();
    cfg.bare_place.day_min = 1480;
    let d = derive(WorldSeed(1), &GenesisSpec::default(), &cfg).unwrap();
    let calendar = &d.model.as_ref().unwrap().calendar;
    for s in &d.map.as_ref().unwrap().settlements {
        let site =
            map_site(&d, &cfg, s.settlement_id, Lod::Background, d.start()).expect("on the map");
        assert_eq!(
            site.local_day,
            we_sim::time::SiteDay::of_planet(calendar, s.lon).unwrap(),
            "{:?}",
            s.settlement_id
        );
    }
    assert!(map_site(
        &d,
        &cfg,
        SiteId {
            cell: BARE_SITE.cell,
            nth: 9_999
        },
        Lod::Active,
        d.start()
    )
    .is_none());
}

/// genesis-choice 13: people tell of the worlds beyond their own only what there is to tell.
#[test]
pub(super) fn the_worlds_beyond_are_known_only_when_there_are_any() {
    use we_contracts::polity::{ColonyLore, ContactLore};
    use we_core::id::PlanetId;
    assert!(space_texts(&SpaceLore::default()).is_empty());
    let colony = |n: u64, ly: f64, free: bool| ColonyLore {
        planet: PlanetId(n),
        ly,
        since: 100,
        free,
        people: 50,
    };
    let lore = SpaceLore {
        colonies: vec![colony(1, 12.5, false), colony(2, 4.0, true)],
        contacts: vec![ContactLore {
            planet: PlanetId(3),
            since: 200,
        }],
        empire: true,
    };
    let got = space_texts(&lore);
    assert_eq!(
        got.iter().map(|r| r.0).collect::<Vec<_>>(),
        ["world.colonies", "world.contacts", "world.empire"]
    );
    assert!(
        got[0].1.contains("2 settled worlds")
            && got[0].1.contains("1 of them free")
            && got[0].1.contains("4.0"),
        "{}",
        got[0].1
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
