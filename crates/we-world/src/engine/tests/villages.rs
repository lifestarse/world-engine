//! \[NEW\] The villages follow from the seed and the planet: a world that is read back or rolled back gives newcomers the same
//! addresses as one that was never closed.

use super::*;
use std::sync::Arc;
use we_contracts::scales::PlaceKind;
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

/// Who walks is on the stretch of his road he has come to, place by place as far as the ways are long: who stands there meets
/// him then and not before, and the crossing sees only those whose road leads over it. A world read back in the middle of the
/// walk has him there too.
#[test]
fn a_walker_is_on_the_stretch_he_has_come_to() {
    let mut e = bare(74, 12);
    let site = e.info.home_site;
    let g = e.graphs[&site].graph.clone();
    let street = |p: &PlaceId| g.place(*p).expect("a place").kind == PlaceKind::Street;
    let homes: BTreeSet<PlaceId> = e.graphs[&site].home_of.values().copied().collect();
    let way = |a: PlaceId, b: PlaceId| we_space::route::route(&g, a, b, &Default::default());
    let pairs = homes
        .iter()
        .flat_map(|a| homes.iter().map(move |b| (*a, *b)));
    let (from, to) = pairs
        .max_by_key(|(a, b)| way(*a, *b).places.len())
        .expect("homes");
    let road = way(from, to);
    assert!(road.places.iter().filter(|p| street(p)).count() > 2);
    let who = e.st.residents(site)[0];
    assert!(put(&mut e.st, ActorId::Person(who), from));
    let (left, all) = (e.st.now, road.metres.expect("measured"));
    // A metre in a second.
    let at = |m: f64| left.saturating_add(Span::ms((m * 1000.0).round() as i64));
    e.st.whereabouts
        .walk(ActorId::Person(who), to, None, left, at(all));
    let mut far = 0.0;
    let mut came = Vec::new();
    for (link, next) in road.links.iter().zip(&road.places[1..]) {
        far += g.links[*link].length_m.expect("measured");
        if street(next) {
            came.push((at(far), *next));
        }
    }
    let here = |e: &Engine<MemStore>, t| we_sim::agents::where_at(&e.st, who, t);
    for two in came.windows(2) {
        let ((t, place), (then, _)) = (two[0], two[1]);
        for t in [t, then.saturating_add(Span(-2))] {
            assert_eq!(here(&e, t), Some(place));
            assert!(we_sim::agents::people_at(&e.st, place, t).contains(&who));
        }
    }
    assert_eq!(here(&e, left), Some(came[0].1), "at his own door");
    assert_eq!(here(&e, at(all)), Some(to));
    let half = came[came.len() / 2];
    e.st.now = half.0;
    e.save_point().expect("a save point");
    e.close().expect("close");
    let again = Engine::open(e.into_store(), None).expect("open");
    assert_eq!(here(&again, half.0), Some(half.1));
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
