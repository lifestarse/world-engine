//! \[NEW\] The villages follow from the seed and the planet: a world that is read back or rolled back gives newcomers the same
//! addresses as one that was never closed.

use super::*;
use std::sync::Arc;
use we_contracts::space::Address;
use we_sim::PersonInit;

/// A family of the country moves into the home settlement.
fn family_comes(e: &mut Engine<MemStore>, name: &str) -> Address {
    let site = e.info.home_site;
    let mut init = PersonInit::new(name, site);
    init.age = Some(33.0);
    init.in_town = Some(false);
    let (who, _) = e.st.add_person(&e.or, init).expect("a newcomer");
    let gaps = we_sim::homes::assign_new(&mut e.st, &BTreeSet::from([who]));
    assert_eq!(gaps, vec![]);
    let p = e.st.people.get(who).expect("the newcomer");
    p.ext.address.expect("an address")
}

#[test]
fn a_world_read_back_gives_newcomers_the_same_addresses() {
    let mut spec: GenesisSpec = serde_json::from_str("{}").expect("spec");
    spec.persons = 6;
    let cfg = EngineConfig {
        cosmos_subdiv: 2,
        ..EngineConfig::default()
    };
    let mut e = Engine::genesis(WorldSeed(1), &spec, cfg, MemStore::new()).expect("a world");
    let site = e.info.home_site;
    let village = Arc::clone(&e.st.villages[&site]);
    assert!(village.ground.real, "the ground is that of the planet");
    assert!(village.ground.elev_m.is_some());

    // The plan is no part of the world that is saved.
    let mut without = e.st.clone();
    without.villages = Default::default();
    let bytes =
        |st: &WorldState| we_core::canon::to_canon_bytes(st).expect("the state as it is saved");
    assert_eq!(bytes(&without), bytes(&e.st));

    let point = e.save_point().expect("a save point");
    let names: Vec<String> = (0..12).map(|i| format!("comes.{i}")).collect();
    let come = |e: &mut Engine<MemStore>| -> Vec<Address> {
        names.iter().map(|n| family_comes(e, n)).collect()
    };
    let there = come(&mut e);
    let lots: BTreeSet<_> = there
        .iter()
        .map(|a| village.lot(a).expect("a lot of the village").cell)
        .collect();
    assert_eq!(lots.len(), there.len(), "two on one lot");

    e.rollback(point).expect("a rollback");
    assert_eq!(*e.st.villages[&site], *village);
    assert_eq!(come(&mut e), there, "after a rollback");

    e.rollback(point).expect("a rollback");
    e.close().expect("close");
    let mut again = Engine::open(e.into_store(), None).expect("open");
    assert_eq!(*again.st.villages[&site], *village);
    assert_eq!(come(&mut again), there, "after it was read back");
}
