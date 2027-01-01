//! How long things take over a fire, in thick and in thin air.

use super::*;
use crate::dispatch::tests::tell_laws;
use crate::Engine;
use we_core::record::MemStore;

/// The shipped laws of matter, and the air of a room at so many bar.
fn kitchen() -> (KernelMatter, impl Fn(f64) -> RoomAir) {
    let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 1;
    let bare = crate::config::EngineConfig::bare();
    let seed = we_core::id::WorldSeed(7);
    let mut e = Engine::genesis(seed, &spec, bare, MemStore::new()).unwrap();
    tell_laws(&mut e);
    let site = e.st.sites.iter().next().unwrap().0;
    let here = we_sim::sky::room_air(&e.st, &e.or, site, None, e.st.now).unwrap();
    let (book, lump) = e.matter_book().unwrap();
    (KernelMatter::new(book, lump), move |bar| RoomAir {
        place: here.place.at_pressure(bar),
        ..here
    })
}

/// One piece of a food as it is sold, at the warmth of the room.
fn piece(spec: &str, air: &RoomAir) -> Lot {
    let kg = makeup::of(spec).unwrap().unit_kg.unwrap();
    let lump = Lump::of_spec(spec, kg, Some(air.kelvin), Instant::at_minute(0)).unwrap();
    Lot {
        spec: we_contracts::keys::SpecKey::new(spec).unwrap(),
        pieces: 1.0,
        lump,
        along_h: None,
    }
}

/// So hot is what the larder calls done (`we_sim::larder`).
const DONE_K: f64 = 353.15;

/// So many seconds until one piece is done, as the larder asks.
fn done_in(k: &KernelMatter, air: &RoomAir, spec: &str, way: &str) -> Option<f64> {
    k.time_to(&piece(spec, air), way, air, DONE_K)
}

/// Water boils at 349 K under 0.4 bar. No fire makes it hotter, so nobody looks for the time of it until it is all steam, where
/// the laws would work on the last drop for minutes.
#[test]
fn water_never_gets_hotter_than_it_boils() {
    let (k, at) = kitchen();
    let (thin, thick) = (at(0.4), at(1.0));
    for way in ["boil", "bake", "roast", "fry"] {
        assert_eq!(done_in(&k, &thin, "water", way), None, "{way}");
        let warm = k.time_to(&piece("water", &thin), way, &thin, 345.0);
        assert!(warm.is_some(), "{way}");
    }
    let mut stale = piece("water", &thin);
    let germs = Grain::from_kg(1e-9).unwrap();
    stale.lump.stuff.insert(GERMS.into(), germs);
    let never = k.time_to(&stale, "bake", &thin, DONE_K);
    assert_eq!(never, None);
    // What has more than water in it dries and gets hotter yet.
    assert_eq!(done_in(&k, &thin, "meat", "boil"), None);
    assert_eq!(done_in(&k, &thin, "meat", "bake"), Some(10_740.0));
    for (spec, way, seconds) in [
        ("water", "boil", 315.0),
        ("water", "bake", 1545.0),
        ("water", "fry", 2415.0),
        ("meat", "boil", 1185.0),
        ("meat", "bake", 1237.5),
        ("meat", "fry", 1897.5),
    ] {
        let found = done_in(&k, &thick, spec, way);
        assert_eq!(found, Some(seconds), "{spec} {way}");
    }
}
