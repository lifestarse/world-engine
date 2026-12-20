//! The full genesis chain (cosmos -> planet -> life -> society -> persons) on a coarse planet,
//! with determinism goldens. Set WE_BLESS=1 to rewrite the golden file.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use std::path::PathBuf;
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

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/genesis.json")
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
    e.advance(Span::hours(30));
    f.advance(Span::hours(13));
    f.advance(Span::hours(17));
    assert_eq!(e.fingerprint(), f.fingerprint());
    let fp1 = e.fingerprint();

    // Golden fingerprints: a change here is a determinism break or a deliberate model change.
    let got = serde_json::json!({ "seed": 1, "persons": 8, "subdiv": 2, "genesis": fp0.hex(), "after_30h": fp1.hex(), "year": info.year });
    let path = golden_path();
    if std::env::var("WE_BLESS").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
    }
    // A missing golden is a failure, never a silent pass.
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("golden {path:?} missing ({e}); run with WE_BLESS=1 once"));
    let want: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(got, want, "golden mismatch (WE_BLESS=1 to accept)");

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
