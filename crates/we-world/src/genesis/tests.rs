//! Tests of the light, laws, tech epochs, clock, countries and relation keys of a world, and of its resident generations and their names.

use super::*;
use we_core::time::Span;
use we_society::civ::CivWorld;

/// The constant light of a bare world reaches every reader of the oracles, so a road in the dark
/// is walked slower; a floor is not.
#[test]
fn the_light_of_a_bare_world_is_the_light_of_its_roads() {
    let pace = |lux: f64| {
        let e = crate::scene::fixture::bare(43, 4, |c| c.bare_lux = Some(lux));
        let now = e.st.now;
        let site = e.info().home_site;
        assert_eq!(we_sim::sky::lux_at(&e.st, &e.or, site, now), Some(lux));
        let who = e.info().head.expect("a head");
        we_sim::oracles::WalkPace::of(&e.st, &e.or, who, now).expect("a body")
    };
    let (day, dark) = (pace(10_000.0), pace(0.1));
    assert!(
        dark.outdoors_ms > 0.0 && dark.outdoors_ms < day.outdoors_ms,
        "{dark:?} vs {day:?}"
    );
    assert_eq!(dark.indoors_ms, day.indoors_ms);
}

/// The place of a bare world comes from its configuration and nowhere else.
#[test]
fn the_place_of_a_bare_world_is_that_of_its_configuration() {
    let e = crate::scene::fixture::bare(43, 2, |c| {
        c.bare_place.physics.gravity_ms2 = 3.71;
        (c.bare_place.lat, c.bare_place.lon, c.bare_place.day_min) = (-20.0, 30.0, 1480);
    });
    let s = e.st.sites.get(BARE_SITE).expect("the site");
    assert_eq!((s.lat, s.lon, s.day_min()), (-20.0, 30.0, 1480));
    assert_eq!(
        e.or.place(&e.st, s.lat, s.lon, e.st.now),
        Some(e.cfg.bare_place.physics)
    );
    assert_eq!(e.or.bare, e.cfg.bare_place);
}

/// The laws of a world come from its configuration, and a set this build cannot run stops genesis.
#[test]
fn the_laws_of_a_world_are_those_of_its_configuration() {
    use we_contracts::laws::Num;
    let ordinary = crate::scene::fixture::bare(43, 2, |_| ());
    assert!(ordinary.or.laws.is_ordinary());
    assert_eq!(
        ordinary.or.laws().num(Num::PointLoad),
        Num::PointLoad.ordinary().value
    );
    let bytes = ordinary.snapshot_bytes().expect("snapshot");
    assert!(
        !String::from_utf8_lossy(&bytes).contains("world_laws"),
        "an ordinary world has no such key"
    );

    let seed = WorldSeed(43);
    let mut spec: GenesisSpec = serde_json::from_str("{}").expect("spec");
    spec.persons = 2;
    let mut cfg = EngineConfig::bare();
    let d = derive(seed, &spec, &cfg).expect("an ordinary world");
    cfg.world_laws.numbers.insert(Num::PointLoad, 1.2);
    // `derive` refuses the set (below); the oracles hand on what the configuration says, never the ordinary
    // numbers in its place.
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    assert_eq!(*or.laws, cfg.world_laws);
    assert_eq!(or.laws().num(Num::PointLoad), 1.2);

    let made = crate::engine::Engine::genesis(seed, &spec, cfg, we_core::record::MemStore::new());
    match made.err() {
        Some(GenesisError::Config(m)) => assert_eq!(
            m,
            "world_laws.numbers.point_load: not read by this build yet"
        ),
        other => panic!("expected a refused configuration, got {other:?}"),
    }
}

#[test]
fn tech_epochs_follow_the_timeline_steps() {
    use we_contracts::genesis::TechTier;
    // The world starts at calendar year 100 (cataclysm t = 0); Julian years per 365-day year.
    let epoch = Epoch::new(Instant::from_minute(
        Minute::from_years_ceil(100.0).unwrap(),
    ));
    let k = 365.0 / 365.25;
    // The step at year 50 is before the start: it sets the starting tier (Modern, not Bronze).
    let steps = [
        (50, TechTier::Modern),
        (110, TechTier::Industrial),
        (130, TechTier::Modern),
        (400, TechTier::Medieval),
    ];
    let got = tech_epochs(&epoch, TechTier::Bronze, &steps, 200).unwrap();
    let spans = [
        (TechTier::Modern, 0.0, 10.0 * k),
        (TechTier::Industrial, 10.0 * k, 30.0 * k),
        (TechTier::Modern, 30.0 * k, 100.0 * k),
    ];
    assert_eq!(got.len(), spans.len(), "{got:?}");
    for (e, (tier, t0, t1)) in got.iter().zip(spans) {
        assert!(
            (e.t0 - t0).abs() < 1e-9 && (e.t1 - t1).abs() < 1e-9,
            "{e:?}"
        );
        assert_eq!(*e, tech_epoch(tier, e.t0, e.t1));
    }
    we_hazards::cataclysm::validate_tech(&got).unwrap();
    // Only Modern carries technogenic hazards.
    for e in [&got[0], &got[2]] {
        assert!(e.warheads > 0 && e.reactors > 0 && e.telescopes, "{e:?}");
    }
    let quiet = &got[1];
    assert!(quiet.warheads == 0 && quiet.reactors == 0 && quiet.stations == 0);
    assert_eq!(quiet.biolab, 0.0);
    // A step exactly at the start year also sets the starting tier.
    let at_start = tech_epochs(&epoch, TechTier::Bronze, &[(100, TechTier::Modern)], 200);
    let at_start = at_start.unwrap();
    assert_eq!(at_start.len(), 1, "{at_start:?}");
    let e = &at_start[0];
    assert_eq!(*e, tech_epoch(TechTier::Modern, 0.0, e.t1));
    assert!((e.t1 - 100.0 * k).abs() < 1e-9, "{e:?}");
    // No steps: one epoch over the whole span; an empty span: none.
    assert_eq!(
        tech_epochs(&epoch, TechTier::Modern, &[], 200)
            .unwrap()
            .len(),
        1
    );
    assert!(tech_epochs(&epoch, TechTier::Modern, &[], 100)
        .unwrap()
        .is_empty());
    // Steps out of order are an error, not a silent reorder.
    let unordered = [(130, TechTier::Modern), (110, TechTier::Industrial)];
    assert!(tech_epochs(&epoch, TechTier::Bronze, &unordered, 200).is_err());
}

#[test]
fn first_year_is_1400_years_into_a_block_at_or_after_the_snapshot() {
    // w1 3.2: base = floor(snapshot / 2000) * 2000 + 1400, one block later if before the snapshot.
    assert_eq!(first_year(0.0, 2000, 1400), 1400.0);
    assert_eq!(first_year(1400.0, 2000, 1400), 1400.0);
    assert_eq!(first_year(1500.0, 2000, 1400), 3400.0);
    assert_eq!(first_year(4.5e9, 2000, 1400), 4.5e9 + 1400.0);
    assert_eq!(first_year(4_500_001_999.0, 2000, 1400), 4_500_003_400.0);
    assert_eq!(first_year(-100.0, 2000, 1400), 1400.0);
}

/// The parts of the world around the countries of `d`: its own weather and names, no disasters.
fn around(d: &Derived) -> Surroundings {
    let epoch = Epoch::new(d.start());
    let model = d.model.as_ref().expect("a planet");
    Surroundings {
        names: d.names.clone(),
        weather: Arc::new(we_sim::EngineWeather::from_model(model, epoch)),
        cataclysm: None,
        epoch,
    }
}

/// The countries of `d` under the tech of `cfg`, among `around`.
fn polity_of(
    d: &Derived,
    cfg: &EngineConfig,
    first: Option<Arc<GenesisCounts>>,
    around: Surroundings,
) -> MapPolity {
    let (society, model) = (d.society.clone().unwrap(), d.model.clone().unwrap());
    MapPolity::new(
        society,
        model,
        d.world_spec.clone(),
        cfg.tech.clone(),
        d.year,
        first,
        around,
    )
}

/// Rain that is always the usual one, except in one year without a drop.
struct RainBut(Option<i64>);

impl WeatherOracle for RainBut {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
        None
    }
    fn month_climate(
        &self,
        _lat: f64,
        _lon: f64,
        at: Instant,
    ) -> Option<we_hazards::local::MonthClimate> {
        let dry = self.0 == Some(at.year());
        let (precip_mm, spi3) = if dry { (0.0, -2.0) } else { (60.0, 0.0) };
        Some(we_hazards::local::MonthClimate {
            precip_mm,
            norm_precip_mm: 60.0,
            spi3,
            months_per_year: 12.0,
        })
    }
}

/// goldens:G6: the owner of a settlement in a year is a country of that year, also when the country
/// that held it at the start of the world has died by then. Seed 2: a country dies in its map history
/// (that of seed 1 keeps the same countries, so it has no case to test).
#[test]
fn a_settlement_follows_its_owner_when_its_country_dies() {
    let cfg = EngineConfig {
        cosmos_subdiv: 2,
        ..EngineConfig::default()
    };
    let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    let d = derive(WorldSeed(2), &spec, &cfg).unwrap();
    let (map, home) = (d.map.clone().unwrap(), d.home.clone().unwrap().city_id);
    let polity = polity_of(&d, &cfg, d.counts.clone(), around(&d));
    let y0 = d.year.floor() as i64;
    let at_start = polity.site_polity(home, y0);
    assert_eq!(at_start, Ok(map.settlement(home).unwrap().country_id));
    assert!(matches!(at_start, Ok(Some(_))));
    assert_eq!(
        polity.site_polity(home, y0 - 1),
        Err(PolityUnavailable::BeforeHome),
        "nothing is known before the home year"
    );
    assert_eq!(
        polity.site_people(home, y0),
        Ok(Some(map.settlement(home).unwrap().population))
    );
    assert_eq!(
        polity.site_people(home, y0 - 1),
        Err(PolityUnavailable::BeforeHome)
    );

    let fallen = (1..=20).find_map(|k| {
        let year = y0 + 25 * k;
        let now = polity.counts_at(year).unwrap();
        let lives = |id: PolityId| now.countries.iter().any(|c| c.country_id == id);
        for (site, owner) in &now.owners {
            assert!(
                lives(*owner),
                "{site:?} belongs to the dead {owner:?} in {year}"
            );
            assert_eq!(polity.site_polity(*site, year), Ok(Some(*owner)));
        }
        let lost = |s: &&we_contracts::world::Settlement| {
            s.country_id.is_some_and(|id| !lives(id)) && now.owners.contains_key(&s.settlement_id)
        };
        map.settlements
            .iter()
            .find(lost)
            .map(|s| (s.settlement_id, s.country_id, year))
    });
    let (site, old, year) = fallen.expect("a country dies within 500 years (seed 2)");
    assert_ne!(polity.site_polity(site, year), Ok(old));
    assert_eq!(
        polity.facts(old.unwrap(), year),
        Err(PolityUnavailable::NotOnMap),
        "a dead country has no facts"
    );
}

/// society-port-planet#2, #16, far-skip-rollup#15: a fault of the society reaches the log, from the map
/// history and from the polity simulator.
#[test]
fn a_fault_of_the_society_is_named_by_the_polity_gap() {
    let (seed, cfg) = (WorldSeed(1), small_cfg());
    let d = derive(seed, &GenesisSpec::default(), &cfg).unwrap();
    let (map, home) = (d.map.clone().unwrap(), d.home.as_ref().unwrap().city_id);
    // The society has no such species, so it refuses every question.
    let spec = GenesisSpec {
        species: Some(SpeciesId(99)),
        ..GenesisSpec::default()
    };
    let country = map.settlement(home).unwrap().country_id.unwrap();
    let why = PolityUnavailable::Society(SocietyFault::SpeciesMissing);
    let year = d.year.floor() as i64;
    // With the genesis map at hand the owner is known and the simulator fails; without it, the history.
    for first in [d.counts.clone(), None] {
        let known = first.is_some();
        let (society, model) = (d.society.clone().unwrap(), d.model.clone().unwrap());
        let polity = MapPolity::new(
            society,
            model,
            spec.clone(),
            cfg.tech.clone(),
            d.year,
            first,
            around(&d),
        );
        assert_eq!(polity.facts(country, year), Err(why.clone()));
        assert_eq!(polity.site_guard(home, year), Err(why.clone()));
        let mut or = WorldOracles::bare();
        or.polity = Some(Arc::new(polity));
        let mut st = WorldState::new(seed, d.start());
        let mut site = SiteState::new(home, 0.0, 0.0, d.start(), 1440);
        site.polity = Some(country);
        st.add_site(site);
        let day = st
            .sites
            .get(home)
            .unwrap()
            .clock(st.epoch)
            .local(d.start())
            .day;
        let codes: Vec<String> = we_sim::polity::refresh(&mut st, &or, home, day, d.start())
            .into_iter()
            .map(|e| match e {
                SimEvent::Gap { code } => code,
                e => panic!("not a gap: {e:?}"),
            })
            .collect();
        let fault = SocietyFault::SpeciesMissing;
        let mut want = Vec::new();
        if !known {
            want.push(format!("sim.polity.owner_unavailable:{home:?}: {fault}"));
        }
        // What the place is like is asked again every year (`we_sim::polity::refresh_place`).
        want.push(format!("sim.polity.place_unavailable:{home:?}: {fault}"));
        want.push(format!("sim.polity.society_unavailable:{home:?}: {fault}"));
        want.push(format!("sim.polity.unavailable:{country:?}: {fault}"));
        assert_eq!(codes, want);
    }
}

/// goldens:G6: the owner of a place in a year is that of the full, named map of the year, made by a second reader of the same
/// history; the people are the one count of the simulator: a country has those of its settlements, and no question
/// changes the answer.
#[test]
fn facts_of_later_years_are_those_of_one_count() {
    let cfg = EngineConfig {
        cosmos_subdiv: 2,
        ..EngineConfig::default()
    };
    let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    let d = derive(WorldSeed(1), &spec, &cfg).unwrap();
    let calm = || Surroundings {
        weather: Arc::new(RainBut(None)),
        ..around(&d)
    };
    let polity = polity_of(&d, &cfg, d.counts.clone(), calm());
    let other = polity_of(&d, &cfg, None, calm());
    let world = other.world().unwrap();
    let mapping = d.society.clone().unwrap();
    for later in [1, 2, 10, 50] {
        let year = d.year.floor() as i64 + later;
        let (map, _) = mapping
            .genesis_map(
                &world,
                &d.world_spec,
                CosmicYear(d.year),
                CosmicYear(year as f64),
            )
            .unwrap();
        let mut lives: BTreeMap<PolityId, u64> = BTreeMap::new();
        for s in &map.settlements {
            let site = s.settlement_id;
            assert_eq!(
                polity.site_polity(site, year),
                Ok(s.country_id),
                "{site:?} +{later}"
            );
            let n = polity.count_of(site, year).unwrap();
            assert_eq!(Ok(n), other.count_of(site, year), "{site:?} +{later}");
            assert!(n.urban <= n.people, "{site:?} +{later}: {n:?}");
            let whole = polity.site_people(site, year).unwrap().unwrap();
            assert!(whole >= n.people, "{site:?} +{later}: {n:?} of {whole}");
            if let Some(id) = s.country_id {
                *lives.entry(id).or_default() += n.people;
            }
        }
        let mut known = 0;
        for c in &map.countries {
            let got = polity.facts(c.country_id, year);
            assert_eq!(got, other.facts(c.country_id, year), "+{later}");
            if let Ok(f) = got {
                assert_eq!(
                    (f.polity, f.population),
                    (c.country_id, lives[&c.country_id]),
                    "+{later}"
                );
                known += 1;
            }
        }
        assert!(known > 0, "+{later}");
    }
}

/// one-food-price-per-site: a town pays the grain price of its own card in the running polity simulator, whatever year was
/// asked for before.
#[test]
fn the_town_pays_the_grain_price_of_its_card() {
    let cfg = small_cfg();
    let d = derive(WorldSeed(1), &GenesisSpec::default(), &cfg).unwrap();
    let home = d.home.as_ref().unwrap().city_id;
    let polity = polity_of(
        &d,
        &cfg,
        d.counts.clone(),
        Surroundings {
            weather: Arc::new(RainBut(None)),
            ..around(&d)
        },
    );
    let y0 = d.year.floor() as i64;
    let world = polity.world().unwrap();
    let mut sim = d
        .society
        .as_ref()
        .unwrap()
        .genesis_polity(&world, &d.world_spec, CosmicYear(d.year))
        .unwrap();
    let mut want = Vec::new();
    for year in y0..y0 + 3 {
        while sim.year() < year {
            let input = polity.input_of(&*sim, sim.year()).unwrap();
            sim.feed(input);
            sim.advance(1.0).unwrap();
        }
        want.push(Ok(Some(sim.settlement_grain(home).unwrap())));
    }
    let got: Vec<_> = (y0..y0 + 3).map(|y| polity.site_grain(home, y)).collect();
    assert_eq!(got, want);
    assert_eq!(polity.site_grain(home, y0), want[0], "the first year again");
    let nowhere = SiteId {
        cell: home.cell,
        nth: 9_999,
    };
    assert_eq!(
        polity.site_grain(nowhere, y0),
        Err(PolityUnavailable::Society(SocietyFault::UnknownSettlement))
    );
    assert_eq!(
        polity.site_grain(home, y0 - 1),
        Err(PolityUnavailable::BeforeHome)
    );
}

/// country-facts 17 and 20: the army of a country is that of the simulator, which counts the people too, and the country has
/// one name on the map and in its facts.
#[test]
fn the_army_and_the_name_are_those_of_the_country_on_the_map() {
    let cfg = small_cfg();
    let d = derive(WorldSeed(1), &GenesisSpec::default(), &cfg).unwrap();
    let polity = polity_of(&d, &cfg, d.counts.clone(), around(&d));
    let y0 = d.year.floor() as i64;
    let map = d.map.as_ref().unwrap();
    let mut known = 0;
    for c in &d.counts.as_ref().unwrap().countries {
        let Ok(f) = polity.facts(c.country_id, y0) else {
            continue;
        };
        known += 1;
        let card = polity
            .in_year(y0, |w| {
                Ok(w.state_card(w.state_of(c.capital).expect("a state"))?)
            })
            .unwrap();
        let want = card.army;
        assert!(
            (f.army as f64 - want).abs() <= 1.0,
            "{:?}: {} for {want}",
            c.country_id,
            f.army
        );
        let state = f.state.expect("the map knows its rulers");
        let on_map = map
            .countries
            .iter()
            .find(|k| k.country_id == c.country_id)
            .unwrap();
        assert_eq!(state.names.get(&c.country_id), Some(&on_map.name));
        assert!(
            f.wars
                .iter()
                .chain(&f.allies)
                .all(|id| state.names.contains_key(id)),
            "{:?}",
            state.names
        );
        // A town sends its share of that army, not of the simulator's.
        let share = we_sim::polity::muster_size(f.army, c.population / 10, f.population);
        assert!(
            (f64::from(share) - f.army as f64 / 10.0).abs() <= 1.0,
            "{share} of {}",
            f.army
        );
    }
    assert!(known > 0);
}

/// country-facts 19: a year without rain takes the harvest of the country, and the next year has less in store.
#[test]
fn a_drought_of_the_sky_is_the_drought_of_the_country() {
    let cfg = small_cfg();
    let d = derive(WorldSeed(1), &GenesisSpec::default(), &cfg).unwrap();
    let country = d
        .map
        .as_ref()
        .unwrap()
        .settlement(d.home.as_ref().unwrap().city_id)
        .unwrap()
        .country_id
        .unwrap();
    let dry_year = d.year.floor() as i64 + 1;
    let under = |sky: RainBut| {
        polity_of(
            &d,
            &cfg,
            d.counts.clone(),
            Surroundings {
                weather: Arc::new(sky),
                ..around(&d)
            },
        )
    };
    let (wet, dry) = (under(RainBut(None)), under(RainBut(Some(dry_year))));
    let input = dry
        .in_year(dry_year, |w| dry.input_of(w, dry_year))
        .unwrap();
    assert!(
        input
            .provinces
            .values()
            .all(|p| p.harvest <= 1.0 && p.harvest == p.harvest_weather),
        "{input:?}"
    );
    assert!(
        input.provinces.values().any(|p| p.harvest < 0.5),
        "{input:?}"
    );
    let usual = wet
        .in_year(dry_year, |w| wet.input_of(w, dry_year))
        .unwrap();
    assert!(
        usual
            .provinces
            .values()
            .all(|p| *p == we_contracts::polity::ProvinceInput::default()),
        "{usual:?}"
    );
    assert_eq!(
        dry.facts(country, dry_year),
        wet.facts(country, dry_year),
        "the harvest comes at the end of the year"
    );
    let food = |p: &MapPolity| p.facts(country, dry_year + 1).unwrap().food_months.unwrap();
    assert!(
        food(&dry) < food(&wet),
        "{} against {}",
        food(&dry),
        food(&wet)
    );
}

/// country-facts 18: an eruption that darkens the sky takes harvests, food and people of the home country, and the grain of
/// the town is no cheaper for it.
#[test]
fn a_volcanic_winter_is_felt_in_the_town() {
    use we_hazards::cataclysm::{ForcedEventSpec, Kind};
    let cfg = small_cfg();
    let d = derive(WorldSeed(1), &GenesisSpec::default(), &cfg).unwrap();
    let (or, _) = oracles(WorldSeed(1), &d.world_spec, &cfg, &d, Epoch::new(d.start()));
    let quiet = or.cataclysm.clone().expect("a schedule");
    let home = d.home.as_ref().unwrap();
    let mut spec = ForcedEventSpec::new(Kind::Volcano, 1.2)
        .num("vei", 8.0)
        .at(home.point.lat, home.point.lon);
    spec.scale = Some(5);
    let mut dark = we_hazards::cataclysm::CataclysmWorld::from_state(quiet.state()).unwrap();
    dark.force(spec).unwrap();
    let under = |c: Arc<we_hazards::cataclysm::CataclysmWorld>| {
        polity_of(
            &d,
            &cfg,
            d.counts.clone(),
            Surroundings {
                weather: Arc::new(RainBut(None)),
                cataclysm: Some(c),
                ..around(&d)
            },
        )
    };
    let (bright, dark) = (under(quiet), under(Arc::new(dark)));
    let country = d
        .map
        .as_ref()
        .unwrap()
        .settlement(home.city_id)
        .unwrap()
        .country_id
        .unwrap();
    let y0 = d.year.floor() as i64;
    let (mut less_food, mut dearer, mut fewer) = (false, false, false);
    for year in y0..=y0 + 5 {
        let (Ok(a), Ok(b)) = (bright.facts(country, year), dark.facts(country, year)) else {
            break;
        };
        less_food |= b.food_months < a.food_months;
        fewer |= b.population < a.population;
        let (pa, pb) = (
            bright.site_grain(home.city_id, year).unwrap(),
            dark.site_grain(home.city_id, year).unwrap(),
        );
        assert!(pb >= pa, "{year}: {pb:?} against {pa:?}");
        dearer |= pb > pa;
    }
    assert!(
        less_food && dearer && fewer,
        "food {less_food}, price {dearer}, people {fewer}"
    );
}

/// country-facts 21: what the running world tells of a year changes the years after it, and taking it back takes that back.
#[test]
fn a_battle_and_a_fine_reach_the_history() {
    use we_sim::polity::{OutsideYear, WarTally};
    let cfg = small_cfg();
    let d = derive(WorldSeed(1), &GenesisSpec::default(), &cfg).unwrap();
    let calm = || Surroundings {
        weather: Arc::new(RainBut(None)),
        ..around(&d)
    };
    let [plain, told, fined] = [(); 3].map(|()| polity_of(&d, &cfg, d.counts.clone(), calm()));
    let year = d.year.floor() as i64;
    let countries = &d.counts.as_ref().unwrap().countries;
    let armed = countries.iter().map(|c| c.country_id).find(|c| {
        plain.facts(*c, year).is_ok_and(|f| f.army > 10) && plain.facts(*c, year + 1).is_ok()
    });
    let ours = armed.expect("a country with an army");
    let other = countries
        .iter()
        .map(|c| c.country_id)
        .find(|c| *c != ours)
        .expect("a second country");
    let army = plain.facts(ours, year).unwrap().army;
    let tally = WarTally {
        score_ppm: 0,
        losses: BTreeMap::from([(ours, army / 2)]),
    };
    let key = format!("{}-{}", ours.0.min(other.0), ours.0.max(other.0));
    let rows = BTreeMap::from([(
        year,
        OutsideYear {
            wars: BTreeMap::from([(key, tally)]),
            fines_milli: BTreeMap::from([(ours, 50_000)]),
            ..OutsideYear::default()
        },
    )]);
    told.hear(&rows);
    assert_eq!(
        told.facts(ours, year),
        plain.facts(ours, year),
        "the year itself is over only at its end"
    );
    let (a, b) = (
        plain.facts(ours, year + 1).unwrap(),
        told.facts(ours, year + 1).unwrap(),
    );
    assert!(b.army < a.army, "{} against {}", b.army, a.army);
    // The fine alone: fallen men gather no dues, so a battle takes from the barns what a fine brings in.
    fined.hear(&BTreeMap::from([(
        year,
        OutsideYear {
            fines_milli: BTreeMap::from([(ours, 50_000)]),
            ..OutsideYear::default()
        },
    )]));
    let f = fined.facts(ours, year + 1).unwrap();
    let treasury = |f: &PolityFacts| f.state.as_ref().unwrap().treasury;
    assert!(
        treasury(&f) > treasury(&a),
        "{} against {}",
        treasury(&f),
        treasury(&a)
    );
    // Heard twice, and asked in any order: the same.
    told.hear(&rows);
    for y in [year + 1, year, year + 1] {
        let want = if y == year {
            plain.facts(ours, y).unwrap()
        } else {
            b.clone()
        };
        assert_eq!(told.facts(ours, y), Ok(want), "{y}");
    }
    told.hear(&BTreeMap::new());
    assert_eq!(told.facts(ours, year + 1), Ok(a), "taken back");
}

#[test]
fn the_clock_starts_at_the_ceiling_minute_of_the_year() {
    let d = Derived {
        names: world_names(),
        model: None,
        society: None,
        map: None,
        home: None,
        year: 1.5,
        attempts: 0,
        prov_lang: Vec::new(),
        counts: None,
        world_spec: GenesisSpec::default(),
        species: None,
        head_sex: None,
        head_age: None,
        head_body: None,
    };
    assert_eq!(d.start().minute().0, 788_400);
    let d = Derived {
        year: 0.000_001,
        ..d
    };
    assert_eq!(d.start().minute().0, 1);
}

#[test]
fn relation_keys_map_onto_the_world_relations() {
    assert_eq!(relation_of("mother"), Relation::Mother);
    assert_eq!(relation_of("neighbour"), Relation::Neighbor);
    assert_eq!(relation_of("colleague"), Relation::Colleague);
    assert_eq!(relation_of("anything_else"), Relation::Acquaintance);
}

/// The ground of the bare plain.
fn plain() -> BTreeSet<Ground> {
    BTreeSet::from([Ground::Field, Ground::Pasture, Ground::Wood, Ground::Game])
}

/// Generation `generation` of a neolithic village at the bare site: it fills the site from `base` persons up to `want`.
fn village(generation: u32, at: Instant, base: u32, want: u32) -> RosterEpoch {
    let place = JobPlace {
        tier: 0,
        rank: 0,
        urban_share: 0.0,
        reasons: Vec::new(),
        ground: plain(),
    };
    RosterEpoch {
        site: BARE_SITE,
        home: true,
        generation,
        at,
        base,
        want,
        place,
        species: Vec::new(),
        lead: None,
        food_months: None,
    }
}

/// The roster of `epoch` with humans of every species.
fn planned(seed: WorldSeed, epoch: RosterEpoch) -> Roster {
    Roster::plan(seed, epoch, &|_| PersonKind::human()).unwrap()
}

/// Which generation fills which places since when.
fn who_when(e: &RosterEpoch) -> (u32, Instant, u32, u32) {
    (e.generation, e.at, e.base, e.want)
}

#[test]
fn roster_positions_and_windows() {
    let r = planned(WorldSeed(3), village(0, Instant::ZERO, 1, 2000));
    assert_eq!(r.position("genesis.hh.0.head"), 1);
    assert_eq!(r.position("genesis.hh.41.child.2"), 42);
    assert_eq!(r.position("genesis.head"), 0);
    assert_eq!(r.position("genesis.kin.7"), 0);
    assert_eq!(r.position("genesis.hh.x.head"), 0);
    assert_eq!(r.position("gen.1.hh.0.head"), 0, "a later generation");
    assert_eq!(r.persons(), 1999);
    let n = r.households.len();
    let w = RESIDENT_WINDOW as usize;
    assert_eq!(
        r.near(&BTreeSet::from([0]), RESIDENT_WINDOW),
        (0..w).collect::<Vec<_>>()
    );
    assert_eq!(
        r.near(&BTreeSet::from([0]), KIN_WINDOW),
        (0..KIN_WINDOW as usize).collect::<Vec<_>>()
    );
    assert_eq!(
        r.near(&BTreeSet::from([100]), RESIDENT_WINDOW),
        (100 - w - 1..100 + w).collect::<Vec<_>>()
    );
    assert_eq!(
        r.near(&BTreeSet::from([n as u32]), RESIDENT_WINDOW),
        (n - w - 1..n).collect::<Vec<_>>()
    );
    assert!(r.near(&BTreeSet::new(), RESIDENT_WINDOW).is_empty());
    // Only the last household is cut to fit, and each household draws the same people as
    // its plan says.
    for (i, h) in r.households.iter().enumerate() {
        assert_eq!(r.members(i).unwrap().len() as u32, h.size);
        assert!(h.size >= 1);
    }
    // In another settlement of the world the same household numbers are other people, by key and by draw.
    let there = planned(
        WorldSeed(3),
        RosterEpoch {
            site: SiteId {
                cell: we_core::id::CellId(7),
                nth: 2,
            },
            home: false,
            ..village(0, Instant::ZERO, 1, 2000)
        },
    );
    assert_eq!(there.position("genesis.at.7-2.hh.4.partner"), 5);
    assert_eq!(
        (
            there.position("genesis.hh.4.partner"),
            r.position("genesis.at.7-2.hh.4.partner")
        ),
        (0, 0)
    );
    assert_ne!(
        there.members(0).unwrap()[0].age,
        r.members(0).unwrap()[0].age
    );
}

/// goldens:G6: from the industrial level on generation 0 keeps the natural keys and the draws the residents of genesis
/// always had (stream: seed, domain, household number).
#[test]
fn generation_zero_are_the_residents_of_genesis() {
    let seed = WorldSeed(3);
    let mut epoch = village(0, Instant::ZERO, 1, 300);
    epoch.place.tier = TechTier::Industrial.index() as u8;
    let r = planned(seed, epoch);
    for i in 0..r.households.len() {
        let people = r.members(i).unwrap();
        let key = format!("genesis.hh.{i}.");
        assert!(
            people.iter().all(|p| p.natural.starts_with(&key)),
            "{people:?}"
        );
        assert_eq!(people[0].natural, format!("{key}head"));
        let s = we_core::rng::Stream::root(seed)
            .domain(DOMAIN_GENESIS)
            .sub(i as u32);
        assert_eq!(
            people[0].age,
            Some(head_age(s.unit("age"))),
            "household {i}"
        );
    }
}

/// Before the machines the houses of a roster are those of lived generations: a longer roster begins with the same houses, a parent
/// who lives in another house is known by his own key, and the hands go to the trades by the demand of the place.
#[test]
fn neighbours_are_kin_of_the_lived_generations() {
    let seed = WorldSeed(5);
    let (short, long) = (
        planned(seed, village(0, Instant::ZERO, 1, 250)),
        planned(seed, village(0, Instant::ZERO, 1, 900)),
    );
    for i in 0..short.households.len() - 1 {
        assert_eq!(short.members(i).unwrap(), long.members(i).unwrap(), "{i}");
    }
    let mut house: BTreeMap<PersonId, usize> = BTreeMap::new();
    let rows: Vec<Vec<PersonInit>> = (0..long.households.len())
        .map(|i| long.members(i).unwrap())
        .collect();
    for (i, p) in rows
        .iter()
        .enumerate()
        .flat_map(|(i, r)| r.iter().map(move |p| (i, p)))
    {
        house.insert(we_sim::det::person_id(seed, &p.natural), i);
    }
    let mut near = 0;
    for (i, p) in rows
        .iter()
        .enumerate()
        .flat_map(|(i, r)| r.iter().map(move |p| (i, p)))
    {
        let up = p.mother.and_then(|m| house.get(&m));
        near += usize::from(up.is_some_and(|h| *h != i));
    }
    assert!(near > 20, "{near} have a mother in another house");
    let mut hands: BTreeMap<&str, f64> = BTreeMap::new();
    for t in rows
        .iter()
        .flatten()
        .filter_map(|p| p.occupation.as_deref())
    {
        *hands.entry(t).or_insert(0.0) += 1.0;
    }
    let (all, asked): (f64, f64) = (hands.values().sum(), long.jobs[0].iter().map(|j| j.1).sum());
    for (job, weight) in &long.jobs[0] {
        let has = hands.get(job.occupation.as_str()).copied().unwrap_or(0.0);
        let want = weight / asked * all;
        assert!(
            (has - want).abs() < 10.0,
            "{}: {has} of {want}",
            job.occupation
        );
    }
}

/// goldens:G6: after a millennium everybody of genesis is dead; the next generation fills the
/// settlement to the asked number with other people of the same age rules, and the one after it
/// fills the places of those who have died since.
#[test]
fn later_generations_fill_the_settlement_again() {
    let cfg = EngineConfig::bare();
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 200;
    let seed = WorldSeed(8);
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (mut st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let first = planned(seed, first_epochs(&spec, &cfg, &d, &st, &or).remove(0));
    let pass = |st: &mut WorldState, years: i64| {
        st.now = st
            .now
            .saturating_add(Span::minutes(years * we_core::time::MINUTES_PER_YEAR));
        let now = st.now;
        we_sim::life::settle_deaths(st, &or, now);
        now
    };

    let far = pass(&mut st, 1000);
    assert!(st.residents(BARE_SITE).is_empty());
    let epoch = next_epoch(&first.epoch, &spec, &cfg, &d, &st, far, &or).unwrap();
    assert_eq!(who_when(&epoch), (1, far, 0, 200));
    let second = planned(seed, epoch);
    assert_eq!(second.persons(), 200);
    let mut late = st.clone();
    materialise_all(&mut st, &or, &second);
    let living = st.residents(BARE_SITE);
    assert_eq!(living.len(), 200);
    let of_genesis: BTreeSet<PersonId> = (0..first.households.len())
        .flat_map(|i| first.members(i).unwrap())
        .map(|p| we_sim::det::person_id(seed, &p.natural))
        .collect();
    for pid in &living {
        let core = &st.people.get(*pid).unwrap().core;
        assert!(
            !of_genesis.contains(pid) && core.natural.starts_with("gen.1.hh."),
            "{}",
            core.natural
        );
        assert!(second.position(&core.natural) > 0);
        assert_eq!(first.position(&core.natural), 0, "{}", core.natural);
        let age = core.age_years(far);
        let (lo, hi) = match core.relation {
            Some(Relation::Head) => (we_society::village::KEEPS_HOUSE_Y, 110.0),
            _ => (0.0, 110.0),
        };
        assert!(
            age > lo - 0.01 && age < hi + 0.01,
            "{}: {age}",
            core.natural
        );
    }
    assert_eq!(
        second.position("genesis.hh.0.head"),
        0,
        "a resident of the generation before"
    );
    // Not the people of genesis under other keys: the draws are others too.
    for i in 0..first.households.len().min(second.households.len()) {
        assert_ne!(
            first.members(i).unwrap()[0].age,
            second.members(i).unwrap()[0].age,
            "household {i}"
        );
    }

    // Thirty years on: who is first observed only now was born and dies as if observed at once.
    let later = pass(&mut st, 30);
    let mut seen = 0;
    for i in 0..10 {
        for pid in
            materialise_household(&mut late, &or, &second, i, later, &mut Vec::new()).unwrap()
        {
            let (x, y) = (
                &st.people.get(pid).unwrap().core,
                &late.people.get(pid).unwrap().core,
            );
            assert_eq!(
                (x.born, x.dies, x.alive),
                (y.born, y.dies, true),
                "{}",
                x.natural
            );
            seen += 1;
        }
    }
    assert!(seen > 0);

    // The survivors stay; the generation after them takes the free places only.
    let left = st.residents(BARE_SITE).len() as u32;
    assert!(left > 0 && left < 200, "{left}");
    let epoch = next_epoch(&second.epoch, &spec, &cfg, &d, &st, later, &or).unwrap();
    assert_eq!(who_when(&epoch), (2, later, left, 200));
    let third = planned(seed, epoch);
    assert_eq!(third.persons() + left, 200);
    assert_eq!(third.position("gen.2.hh.4.partner"), 5);
    for other in [
        "gen.1.hh.4.partner",
        "gen.21.hh.4.partner",
        "genesis.hh.4.partner",
    ] {
        assert_eq!(third.position(other), 0, "{other}");
    }
    materialise_all(&mut st, &or, &third);
    assert_eq!(st.residents(BARE_SITE).len(), 200);
    // Nobody is missing: the next generation would be empty.
    let full = planned(
        seed,
        next_epoch(&third.epoch, &spec, &cfg, &d, &st, later, &or).unwrap(),
    );
    assert!(full.households.is_empty());
}

#[test]
fn a_resident_first_observed_late_keeps_its_genesis_birth_and_span() {
    let cfg = EngineConfig::bare();
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 2000;
    let seed = WorldSeed(8);
    let d = derive(seed, &spec, &cfg).unwrap();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let start = d.start();
    let epoch = first_epochs(&spec, &cfg, &d, &st, &or).remove(0);
    // A bare genesis household is the head alone; the residents near it do not count.
    assert_eq!(who_when(&epoch), (0, start, 1, 2000));
    let r = planned(seed, epoch);
    let i = RESIDENT_WINDOW as usize;
    let mut early = st.clone();
    let mut ev = Vec::new();
    let a = materialise_household(&mut early, &or, &r, i, start, &mut ev).unwrap();
    assert_eq!(a.len() as u32, r.households[i].size);
    // Idempotent.
    assert!(
        materialise_household(&mut early, &or, &r, i, start, &mut ev)
            .unwrap()
            .is_empty()
    );
    let later = start.saturating_add(Span::minutes(5 * we_core::time::MINUTES_PER_YEAR));
    let mut late = st.clone();
    let b = materialise_household(&mut late, &or, &r, i, later, &mut ev).unwrap();
    for pid in &b {
        let (x, y) = (
            early.people.get(*pid).unwrap(),
            late.people.get(*pid).unwrap(),
        );
        assert_eq!(
            (x.core.born, x.core.dies),
            (y.core.born, y.core.dies),
            "{pid:?}"
        );
        assert_eq!(y.ext.trail.first().map(|t| t.1), Some(y.core.born));
        assert!((y.core.age_years(later) - x.core.age_years(start) - 5.0).abs() < 0.01);
    }
    // Residents whose span ended unobserved are not created; the others are.
    let far = start.saturating_add(Span::minutes(60 * we_core::time::MINUTES_PER_YEAR));
    let mut old = st.clone();
    let mut seen_dead = 0;
    for j in RESIDENT_WINDOW as usize..r.households.len().min(RESIDENT_WINDOW as usize + 40) {
        let mut probe = st.clone();
        let all = materialise_household(&mut probe, &or, &r, j, start, &mut ev).unwrap();
        let got = materialise_household(&mut old, &or, &r, j, far, &mut ev).unwrap();
        for pid in &all {
            let dies = probe.people.get(*pid).unwrap().core.dies;
            assert_eq!(got.contains(pid), dies > far, "{pid:?}");
            if dies <= far {
                seen_dead += 1;
            }
        }
    }
    assert!(seen_dead > 0);
}

/// A names service that can name hardly anybody: one syllable of at most two phonemes in one
/// attempt.
fn tight_names() -> Arc<NameService> {
    let tight = we_names::NamesSettings {
        max_syllables: 1,
        max_phonemes: 2,
        attempts: 1,
        ..Default::default()
    };
    Arc::new(NameService::new(tight).unwrap())
}

/// A genesis person the names service cannot name is reported, not left unnamed in silence.
#[test]
fn an_unnameable_genesis_person_is_a_gap() {
    let cfg = EngineConfig::bare();
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 7;
    let seed = WorldSeed(5);
    let mut d = derive(seed, &spec, &cfg).unwrap();
    d.names = tight_names();
    let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
    let (st, events, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
    let mut unnamed = 0;
    for (pid, p) in st.people.iter() {
        let code = format!("{}:{pid:?}:", we_sim::vital::NAME_GAP);
        let gap = events
            .iter()
            .any(|e| matches!(e, SimEvent::Gap { code: c } if c.starts_with(&code)));
        assert_eq!(p.core.name.is_none(), gap, "{pid:?}: {:?}", p.core.name);
        unnamed += usize::from(gap);
    }
    assert!(unnamed > 0, "the settings are too tight for names");
}

/// The same holds for residents materialised after genesis: the gap goes through
/// [`settle_new`] and the engine into the event record.
#[test]
fn an_unnameable_resident_materialised_later_is_a_logged_gap() {
    use we_core::event::GapReported;
    use we_core::id::EventSeq;
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 2000;
    let store = we_core::record::MemStore::new();
    let mut e =
        crate::engine::Engine::genesis(WorldSeed(92), &spec, EngineConfig::bare(), store).unwrap();
    let before: BTreeSet<PersonId> = e.st.people.keys().collect();
    let head = e.head();
    e.or.names = tight_names();
    // Controlling the last materialised household brings in the households after it.
    let who = we_sim::det::person_id(
        e.st.seed,
        &format!("genesis.hh.{}.head", RESIDENT_WINDOW - 1),
    );
    e.attach(who, crate::control::ControlMode::External)
        .unwrap();
    e.commit(false, false).unwrap();
    // The record keeps a gap as `core.gap`, with the code and its subject apart
    // (`we_sim::events::to_event`), not as a `sim.event` row.
    let mut gaps = Vec::new();
    for (_, ev) in e.god().events(EventSeq(head.0 + 1), e.head()).unwrap() {
        if let Some(g) = ev.decode::<GapReported>().unwrap() {
            if g.code == we_sim::vital::NAME_GAP {
                gaps.push(g.subject.expect("a name gap says who has no name"));
            }
        }
    }
    let mut unnamed = 0;
    for (pid, p) in e.st.people.iter().filter(|(id, _)| !before.contains(id)) {
        let subject = format!("{pid:?}:");
        let n = gaps.iter().filter(|s| s.starts_with(&subject)).count();
        assert_eq!(
            n,
            usize::from(p.core.name.is_none()),
            "{pid:?}: {:?} {gaps:?}",
            p.core.name
        );
        unnamed += n;
    }
    assert!(unnamed > 0, "somebody new cannot be named");
}

/// A target provider whose star map cannot be read; counts how often it is asked.
#[derive(Debug)]
struct BrokenSky(Arc<std::sync::atomic::AtomicU32>);

/// What was asked of a target provider, and what it answered.
type Asked = Arc<Mutex<Vec<(CivWorld, Vec<we_society::civ::chronicle::SpaceTarget>)>>>;

/// Another provider, with a note of every question.
#[derive(Debug)]
struct Recorded(Arc<dyn TargetProvider>, Asked);

mod world_setup;
use world_setup::*;

mod species_and_households;
use species_and_households::*;
