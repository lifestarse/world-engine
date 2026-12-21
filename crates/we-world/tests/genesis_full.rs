//! The full genesis chain (cosmos -> planet -> life -> society -> persons) on a coarse planet,
//! with determinism goldens. Blessing the golden: see `check_golden` in tests/common
//! (WE_BLESS=1, WE_BLESS_ONLY, WE_BLESS_REASON; logged in BLESS_LOG.md).
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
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
    assert!(mem.records.keys().any(|k| k.as_str() == "home.settlement"));
    let fp0 = e.fingerprint();

    // Same inputs, same world; and it lives on the same way.
    let mut f = full(1, 8);
    assert_eq!(f.fingerprint(), fp0);
    e.advance(Span::hours(30)).unwrap();
    f.advance(Span::hours(13)).unwrap();
    f.advance(Span::hours(17)).unwrap();
    assert_eq!(e.fingerprint(), f.fingerprint());
    let fp1 = e.fingerprint();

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
    assert_eq!(again.fingerprint(), fp1);
}

#[test]
fn another_seed_is_another_world() {
    let a = full(2, 3);
    let b = full(3, 3);
    assert_ne!(a.fingerprint(), b.fingerprint());
    assert!(a.god().oracles().model.is_some());
}

#[test]
fn polity_facts_come_from_the_polity_simulator() {
    // C2: army, guard, wars, allies, law and food are read from the we-society polity simulator of
    // the genesis world, not left at empty values.
    let e = full(1, 3);
    let g = e.god();
    let info = e.info().clone();
    let home = g.site(info.home_site).expect("home site").polity.expect("home country");
    let polity = g.oracles().polity.clone().expect("polity oracle");
    let y0 = info.year.floor() as i64;
    assert_eq!(polity.facts(home, y0 - 1), None, "the simulator does not run before the home year");
    let f0 = polity.facts(home, y0).expect("facts at the home year");
    assert_eq!(f0.polity, home);
    assert!(f0.population > 0);
    assert!(f0.law.is_some(), "law code of the state");
    assert!(f0.food_months.is_some_and(|m| m.is_finite() && m > 0.0), "food stock: {:?}", f0.food_months);
    let later = polity.facts(home, y0 + 5).expect("facts five years on");
    assert!(later.army > 0, "the state keeps an army: {later:?}");
    assert!(later.guard > 0, "the guard is a share of the army: {later:?}");
    for f in [&f0, &later] {
        assert!(!f.wars.contains(&home) && !f.allies.contains(&home));
        assert!(f.wars.is_disjoint(&f.allies));
    }
    // Wars and allies name map countries: the enemy of a war reports the war back.
    let (year, war) = (y0..y0 + 60)
        .find_map(|y| polity.facts(home, y).filter(|f| !f.wars.is_empty()).map(|f| (y, f)))
        .expect("the home country fights a war within 60 years (seed 1)");
    for enemy in &war.wars {
        let theirs = polity.facts(*enemy, year).expect("the enemy is a map country");
        assert!(theirs.wars.contains(&home), "{enemy:?} in {year}: {theirs:?}");
    }
    // Asking for an earlier year again rebuilds the simulator: same answer as the first time.
    assert_eq!(polity.facts(home, y0), Some(f0));
}
