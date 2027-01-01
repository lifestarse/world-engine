//! The full genesis chain (cosmos -> planet -> life -> society -> persons) on a coarse planet,
//! with determinism goldens. Blessing the golden: see `check_golden` in tests/common
//! (WE_BLESS=1, WE_BLESS_ONLY, WE_BLESS_REASON; logged in BLESS_LOG.md).
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use std::collections::BTreeMap;
use we_contracts::genesis::GenesisSpec;
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_core::sched::Lod;
use we_core::time::Span;
use we_cosmos::assembly::PlanetMaterialized;
use we_world::{Engine, WorldEvent};

fn full(seed: u64, persons: u32) -> Engine<MemStore> {
    Engine::genesis(WorldSeed(seed), &spec(persons), full_cfg(), MemStore::new())
        .expect("full genesis")
}

#[test]
fn full_genesis_builds_a_home_in_a_country_and_is_deterministic() {
    // The making itself is on trial: twice from nothing.
    we_core::kept::reckon_all();
    let mut e = full(1, 8);
    let info = e.info().clone();
    assert!(info.attempts >= 1 && info.year > 0.0);
    let g = e.god();
    let home = g.site(info.home_site).expect("home site");
    assert_eq!(home.lod, Lod::Active);
    assert!(home.polity.is_some(), "the home lies in a country (w1 3.2)");
    assert!(g.state().people.len() >= 8);
    assert!(
        g.oracles().model.is_some()
            && g.oracles().weather.is_some()
            && g.oracles().polity.is_some()
            && g.oracles().roads.is_some()
    );
    // The clock starts at ceil(year * 525600) minutes.
    assert_eq!(
        g.state().epoch.origin.minute().0,
        (info.year * 525_600.0).ceil() as i64
    );
    // The planet record and the start are in the log.
    assert_eq!(g.events_of::<PlanetMaterialized>().unwrap().len(), 1);
    assert!(matches!(
        g.events_of::<WorldEvent>().unwrap().first(),
        Some(WorldEvent::Started { .. })
    ));
    // The head knows where home is.
    let head = info.head.unwrap();
    let mem = g
        .state()
        .knowledge
        .memory(we_core::id::ActorId::Person(head))
        .expect("memory");
    assert!(mem.records.keys().any(|k| k.as_str() == "home.city"));
    let fp0 = fingerprint_of(&e);

    // Same inputs, same world; and it lives on the same way.
    let mut f = full(1, 8);
    assert_eq!(fingerprint_of(&f), fp0);
    e.advance(Span::hours(30)).unwrap();
    f.advance(Span::hours(13)).unwrap();
    f.advance(Span::hours(17)).unwrap();
    assert_eq!(fingerprint_of(&e), fingerprint_of(&f));
    let fp1 = fingerprint_of(&e);

    // Golden fingerprints: a change here is a determinism break or a deliberate model change.
    let got = serde_json::json!({ "seed": 1, "persons": 8, "subdiv": 2, "genesis": fp0.hex(), "after_30h": fp1.hex(), "year": info.year });
    // A missing golden is a failure; a bless needs WE_BLESS=1, WE_BLESS_ONLY and a reason.
    check_golden(
        "full_genesis_builds_a_home_in_a_country_and_is_deterministic",
        "genesis.json",
        &got,
    );

    // A save reopens against the re-derived planet.
    e.close().unwrap();
    let again = Engine::open(e.into_store(), None).expect("reopen");
    assert_eq!(fingerprint_of(&again), fp1);
}

#[test]
fn another_seed_is_another_world() {
    let a = full(2, 3);
    let b = full(3, 3);
    assert_ne!(fingerprint_of(&a), fingerprint_of(&b));
    assert!(a.god().oracles().model.is_some());
}

#[test]
fn polity_facts_come_from_the_polity_simulator() {
    // C2: army, wars, allies, law and food of a country and the guards of a settlement are read from the
    // we-society polity simulator of the genesis world, not left at empty values.
    use we_sim::oracles::PolityUnavailable;
    let mut e = full(1, 3);
    let info = e.info().clone();
    e.advance(Span::hours(72)).unwrap();
    let g = e.god();
    let home = g
        .site(info.home_site)
        .expect("home site")
        .polity
        .expect("home country");
    let polity = g.oracles().polity.clone().expect("polity oracle");
    let y0 = info.year.floor() as i64;
    assert_eq!(
        polity.facts(home, y0 - 1),
        Err(PolityUnavailable::BeforeHome),
        "the simulator does not run before the home year"
    );
    let f0 = polity.facts(home, y0).expect("facts at the home year");
    assert_eq!(f0.polity, home);
    assert!(f0.population > 0);
    assert!(f0.law.is_some(), "law code of the state");
    assert!(f0.land.is_some(), "land law of the state");
    assert!(
        f0.food_months.is_some_and(|m| m.is_finite() && m > 0.0),
        "food stock: {:?}",
        f0.food_months
    );
    let later = polity.facts(home, y0 + 5).expect("facts five years on");
    assert!(later.army > 0, "the state keeps an army: {later:?}");
    for f in [&f0, &later] {
        assert!(!f.wars.contains(&home) && !f.allies.contains(&home));
        assert!(f.wars.is_disjoint(&f.allies));
    }
    // Wars name map countries: the enemy of a war reports the war back. Which country fights, and
    // when, is a matter of the map (one without a neighbour never does), so every country of the
    // genesis map is asked, year by year: going back would rebuild the simulator. A country whose
    // capital no living state holds in a year has no facts then.
    const WAR_YEARS: i64 = 300;
    let d = we_world::genesis::derive(WorldSeed(1), &spec(3), &full_cfg()).expect("derive");
    let map = d.map.expect("a genesis map");
    // The guards of a settlement are its own (s04 B.5: at most 8 per 1000 townspeople, rounded down), so
    // a place with fewer than 125 of them has none, whatever the army; the home keeps those of its place,
    // not of its country.
    let guards: Vec<u64> = map
        .settlements
        .iter()
        .map(|s| {
            let n = polity
                .site_guard(s.settlement_id, y0)
                .expect("a settlement of the genesis map");
            assert!(
                n * 125 <= s.population,
                "{:?}: {n} guards of {} people",
                s.settlement_id,
                s.population
            );
            n
        })
        .collect();
    assert!(guards.iter().any(|n| *n > 0), "{guards:?}");
    let now = g
        .site(info.home_site)
        .and_then(|s| s.polity_now.clone())
        .expect("the facts of the first days");
    assert_eq!(
        Ok(u64::from(now.guard)),
        polity.site_guard(info.home_site, now.year)
    );
    let countries: Vec<_> = map.countries.iter().map(|c| c.country_id).collect();
    assert!(
        countries.contains(&home),
        "{home:?} is not a country of the genesis map: {countries:?}"
    );
    let (year, country, war) = (y0..y0 + WAR_YEARS)
        .find_map(|y| {
            countries.iter().find_map(|c| {
                let f = polity.facts(*c, y).ok()?;
                (!f.wars.is_empty()).then_some((y, *c, f))
            })
        })
        .unwrap_or_else(|| panic!("no war between map countries within {WAR_YEARS} years (seed 1, countries {countries:?})"));
    assert_eq!(war.polity, country);
    assert!(
        !war.wars.contains(&country) && war.wars.is_disjoint(&war.allies),
        "{country:?} in {year}: {war:?}"
    );
    for enemy in &war.wars {
        let theirs = polity
            .facts(*enemy, year)
            .expect("the enemy is a map country");
        assert!(
            theirs.wars.contains(&country),
            "{enemy:?} against {country:?} in {year}: {theirs:?}"
        );
    }
    // Asking for an earlier year again rebuilds the simulator: same answer as the first time.
    assert_eq!(polity.facts(home, y0), Ok(f0));
}

/// Whether somebody whom a genesis home knows works, by what its record says of him. Of whom it tells no age it is the word for him. Kin come
/// out of the lived generations (we-society `village`) and work by their age: who keeps a house always, else who is neither a child nor old. None =
/// the record does not tell it: somebody has to mind a small child, or he is about to change over, for a family is told by up to a year off.
fn works(
    home: &we_contracts::world::HomeSetup,
    year: f64,
    k: &we_contracts::world::KnownPerson,
) -> Option<bool> {
    use we_society::village::{KEEPS_HOUSE_Y, OLD_Y};
    let Some(age) = k.age_years.map(|a| a / year) else {
        let word = k.relation.as_str();
        return Some(we_society::household::known_person_works(word));
    };
    let of_kin = || home.houses.iter().flat_map(|h| &h.members);
    let heads = of_kin().filter(|m| m.relation.as_str() == "head");
    let mut heads = heads.map(|m| m.person_id).chain(home.holder);
    if heads.any(|id| id == k.person_id) {
        return Some(true);
    }
    if age < KEEPS_HOUSE_Y - 1.0 || age > OLD_Y + 1.0 {
        return Some(false);
    }
    let known = home.people.iter().map(|c| (c.mother, c.age_years));
    let mut all = known.chain(of_kin().map(|m| (m.mother, Some(m.age_years))));
    let small = |a: f64| a / year < 4.0;
    let nurses = all.any(|(m, a)| m == Some(k.person_id) && a.is_some_and(small));
    let grown = age > KEEPS_HOUSE_Y + 1.0 && age < OLD_Y - 1.0;
    (grown && !nurses).then_some(true)
}

/// truth:T3: the known people of the genesis home carry the society's occupation into the world
/// (the head has the home's occupation; kin that grew up in it and live here the same, for a trade is learned at home; friend, neighbour and
/// landlord their own; colleague and boss one of the head's workplace; children and the old none). So in every world.
#[test]
fn known_people_of_the_home_keep_their_occupations() {
    use we_contracts::genesis::TechTier;
    let tiers = [
        TechTier::Medieval,
        TechTier::Neolithic,
        TechTier::Industrial,
    ];
    let worlds = (1..=9).zip(tiers.into_iter().cycle());
    // How many were met of the kin (by their age on record) and of the others, here and elsewhere, who work and who do not.
    let mut met: BTreeMap<(bool, bool, Option<bool>), usize> = BTreeMap::new();
    std::thread::scope(|s| {
        let all: Vec<_> = worlds
            .map(|(seed, tier)| s.spawn(move || known_people(seed, tier)))
            .collect();
        for of in all.into_iter().flat_map(|t| t.join().unwrap()) {
            *met.entry(of).or_default() += 1;
        }
    });
    for seen in [
        (true, true, Some(true)),
        (true, true, Some(false)),
        (true, false, Some(true)),
        (false, true, Some(true)),
    ] {
        assert!(met.contains_key(&seen), "{seen:?} was never met: {met:?}");
    }
}

/// Looks at everybody whom the home of one world knows: whether he is kin with an age on record, whether he lives here, whether he works.
fn known_people(
    seed: u64,
    tier: we_contracts::genesis::TechTier,
) -> Vec<(bool, bool, Option<bool>)> {
    let asked = GenesisSpec {
        tech: Some(tier),
        ..spec(3)
    };
    let d = we_world::genesis::derive(WorldSeed(seed), &asked, &full_cfg()).expect("derive");
    let year = d.kind().years(we_sim::life::work_age_y(tier)) / we_society::village::KEEPS_HOUSE_Y;
    let home = d.home.expect("a planet world has a home");
    let e = Engine::genesis(WorldSeed(seed), &asked, full_cfg(), MemStore::new());
    let e = e.expect("full genesis");
    let st = e.god().state();
    let of = |natural: &str| {
        let mut all = st.people.iter().map(|(_, p)| p);
        all.find(|p| p.core.natural == natural)
    };
    let place = |p: &we_sim::state::Person| p.econ.job.as_ref().and_then(|j| j.place);
    // A parent who holds the home has the name of his kinship.
    let top = match home.holder {
        Some(holder) => of(&format!("genesis.kin.{}", holder.0)),
        None => of("genesis.head"),
    };
    let top = top.expect("who keeps the home is in the world");
    assert_eq!(
        top.core.occupation.as_deref(),
        Some(home.occupation.as_str()),
        "seed {seed}: who keeps the home earns its living"
    );
    assert!(place(top).is_some(), "seed {seed}: he has a workplace");
    let mut met = Vec::new();
    for k in &home.people {
        let word = k.relation.as_str();
        let who = format!("seed {seed} {tier:?}: {word} of {:?}", k.age_years);
        let occupation = k.occupation.as_ref().map(|o| o.as_str());
        let works = works(&home, year, k);
        if let Some(works) = works {
            assert_eq!(occupation.is_some(), works, "{who}: {occupation:?}");
        }
        let (kin, here) = (k.age_years.is_some(), k.settlement_id == home.city_id);
        if kin && here && occupation.is_some() {
            assert_eq!(occupation, Some(home.occupation.as_str()), "{who}");
        }
        let Some(p) = of(&format!("genesis.kin.{}", k.person_id.0)) else {
            // Of a drawn family only who would be older than anybody gets is not there.
            let elder = ["mother", "father", "grandmother", "grandfather"].contains(&word);
            assert!(elder && !kin, "{who} is not in the world");
            continue;
        };
        assert_eq!(p.core.occupation.as_deref(), occupation, "{who}");
        if matches!(word, "colleague" | "boss") {
            assert_eq!(place(p), place(top), "{who} works where the head does");
        }
        met.push((kin, here, works));
    }
    met
}

/// REQ-COSMOS-10 and stubs:S16: the cataclysm schedule of a planet world has its regions peopled
/// from the genesis map and the tech epochs of the society's timeline.
#[test]
fn the_cataclysm_input_carries_the_map_population_and_the_tech_timeline() {
    use we_contracts::genesis::TechTier;
    use we_world::genesis::{derive, oracles, region_population, tech_epoch, TECH_HORIZON_YEARS};
    let cfg = full_cfg();
    let s = spec(3);
    let d = derive(WorldSeed(1), &s, &cfg).expect("full genesis");
    let (or, gaps) = oracles(
        WorldSeed(1),
        &s,
        &cfg,
        &d,
        we_core::time::Epoch::new(d.start()),
    );
    // s05 8.10: the names of the map and those of the simulation come from one service, the one
    // whose hash the snapshot stores.
    let society = d.society.as_ref().expect("a society engine");
    assert!(std::sync::Arc::ptr_eq(&or.names, society.names()));
    assert!(
        !gaps.iter().any(
            |g| g.starts_with("world.cataclysm.input") || g.starts_with("world.cataclysm.tech")
        ),
        "{gaps:?}"
    );
    let state = or.cataclysm.as_ref().expect("a cataclysm schedule").state();
    let map = d.map.as_ref().expect("a genesis map");
    let model = d.model.as_ref().expect("a planet model");
    // Every region holds the persons of the map's settlements on its landmass.
    let (by_id, off_land) = region_population(&model.planet, map);
    let listed: f64 = state.planet.regions.iter().map(|r| r.population).sum();
    assert!(listed > 0.0, "the regions are peopled");
    for r in &state.planet.regions {
        assert_eq!(
            r.population,
            by_id.get(&r.id).copied().unwrap_or(0.0),
            "region {}",
            r.id
        );
    }
    let unlisted: f64 = by_id
        .iter()
        .filter(|(id, _)| !state.planet.regions.iter().any(|r| &r.id == *id))
        .map(|(_, p)| p)
        .sum();
    assert_eq!(
        listed + unlisted + off_land as f64,
        map.settlements
            .iter()
            .map(|s| s.population as f64)
            .sum::<f64>()
    );
    assert_eq!(
        unlisted > 0.0,
        gaps.iter()
            .any(|g| g.starts_with("world.cataclysm.population.unlisted")),
        "{gaps:?}"
    );
    assert_eq!(
        off_land > 0,
        gaps.iter()
            .any(|g| g.starts_with("world.cataclysm.population.off_land")),
        "{gaps:?}"
    );
    // The default (Fixed Medieval) world: one epoch from the start over the horizon, at the tier's numbers.
    assert_eq!(s.tier(), TechTier::Medieval);
    assert_eq!(state.tech.len(), 1, "{:?}", state.tech);
    let e = &state.tech[0];
    assert_eq!(e.t0, 0.0);
    assert!((e.t1 - TECH_HORIZON_YEARS as f64).abs() < 2.0, "{}", e.t1);
    assert_eq!(*e, tech_epoch(TechTier::Medieval, e.t0, e.t1));
}

/// stubs:S16: a Modern world's schedule has technogenic tiers; a Medieval one has none.
#[test]
fn a_modern_world_has_technogenic_cataclysms() {
    use we_contracts::genesis::TechTier;
    use we_hazards::cataclysm::Kind;
    let mut s = spec(3);
    s.tech = Some(TechTier::Modern);
    let e = Engine::genesis(WorldSeed(1), &s, full_cfg(), MemStore::new()).expect("modern genesis");
    let w = e
        .god()
        .oracles()
        .cataclysm
        .clone()
        .expect("a cataclysm schedule");
    let state = w.state();
    assert!(
        state
            .tech
            .iter()
            .all(|t| t.warheads > 0 && t.reactors > 0 && t.telescopes),
        "{:?}",
        state.tech
    );
    let tiers = |st: &we_hazards::cataclysm::CataclysmState| {
        let w = we_hazards::cataclysm::CataclysmWorld::from_state(st.clone()).expect("a schedule");
        w.tiers().to_vec()
    };
    let kinds: Vec<Kind> = tiers(&state)
        .iter()
        .filter(|t| t.tech_window.is_some())
        .map(|t| t.kind)
        .collect();
    assert!(
        kinds.contains(&Kind::NuclearWar) && kinds.contains(&Kind::ReactorAccident),
        "{kinds:?}"
    );
    let medieval = full(1, 3);
    let m = medieval
        .god()
        .oracles()
        .cataclysm
        .clone()
        .expect("a cataclysm schedule");
    assert!(tiers(&m.state()).iter().all(|t| t.tech_window.is_none()));
}
