//! A book of laws described to a world: saved, opened, rolled back and refused.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use we_core::canon::{self, Hash128};
use we_core::event::{Event, Scope};
use we_core::id::{CellId, EventSeq, SiteId, WorldSeed};
use we_core::record::{EventStore, MemStore, Record, RowBody, SnapshotWrite};
use we_core::time::Span;
use we_laws::Sources;
use we_world::described::LawsSeen;
use we_world::engine::SNAPSHOT_FORMAT;
use we_world::{Engine, EngineConfig, EngineError, LawFile, LoadError, RollbackError, WorldEvent};

fn law_file(name: &str, text: impl Into<String>) -> LawFile {
    LawFile {
        name: name.into(),
        text: text.into(),
    }
}

fn shipped_file(name: &str) -> LawFile {
    let path = repo_root().join("laws").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    law_file(name, text)
}

fn shipped() -> Vec<LawFile> {
    ["library.json", "book.json", "things.json"]
        .map(shipped_file)
        .to_vec()
}

/// A small book. Another `t_air` makes another book.
fn small(t_air: &str) -> Vec<LawFile> {
    let book = json!({
        "world": {"T_air": t_air},
        "kinds": {"ore": {"of": {"ore": 1}, "c_p": "450 J kg^-1 K^-1"}}
    });
    vec![law_file("small.json", book.to_string())]
}

/// The hash of the book, read without a world.
fn hash_of(files: &[LawFile]) -> Hash128 {
    let mut s = Sources::default();
    for f in files {
        s.add(&f.name, &f.text).unwrap();
    }
    s.hash().unwrap()
}

fn book_of<S: EventStore>(e: &Engine<S>) -> Option<Hash128> {
    e.described().map(|d| d.book.hash)
}

/// The current snapshot of a world that was just closed.
fn snapshot<S: EventStore>(e: &Engine<S>) -> Value {
    canon::from_json_bytes(&e.record().load_snapshot().unwrap().unwrap()).unwrap()
}

/// What must be equal in a world and in its save that was opened.
fn face<S: EventStore>(
    e: &Engine<S>,
) -> (
    Hash128,
    we_core::time::Instant,
    Option<Hash128>,
    Option<EventSeq>,
) {
    (
        fingerprint_of(e),
        e.now(),
        book_of(e),
        e.described().map(|d| d.row),
    )
}

fn hours<S: EventStore>(e: &mut Engine<S>, n: i64) {
    e.run_until_decision(Span::hours(n)).unwrap();
}

#[test]
fn a_world_without_a_description_has_no_key() {
    let mut e = bare(301, 4);
    hours(&mut e, 1);
    e.close().unwrap();
    assert!(e.described().is_none());
    let snap = snapshot(&e);
    assert!(snap.get("described").is_none());
    assert_eq!(snap["format"], json!(SNAPSHOT_FORMAT));
    let again = Engine::open(e.into_store(), None).unwrap();
    assert!(again.described().is_none());
}

#[test]
fn the_shipped_laws_come_back_from_the_snapshot_and_from_the_log() {
    let files = shipped();
    let mut e = bare(302, 4);
    hours(&mut e, 1);
    let before = fingerprint_of(&e);
    e.describe(&files).unwrap();
    assert_ne!(
        fingerprint_of(&e),
        before,
        "the description is part of the world"
    );
    assert_eq!(book_of(&e), Some(hash_of(&files)));
    let d = e.described().unwrap();
    assert!(!d.things.is_empty());
    assert!(d.worlds.is_empty());
    let row = d.row;
    let rows = e.record().rows(row, row).unwrap();
    let RowBody::Event(ev) = &rows[0].body else {
        panic!("no event in the row of the description");
    };
    let written = ev.decode::<WorldEvent>().unwrap();
    assert_eq!(
        written,
        Some(WorldEvent::LawsDescribed {
            files: files.clone()
        })
    );

    hours(&mut e, 3);
    let ran_on = face(&e);
    // Not closed: the only snapshot is that of genesis.
    let log = e.record().store().clone();
    assert!(log_snapshot(&log).get("described").is_none());
    e.close().unwrap();
    let snap = snapshot(&e);
    assert_eq!(snap["described"]["row"], json!(row.0));
    assert!(snap["described"].get("worlds").is_none());
    let closed = e.into_store();

    assert_eq!(
        face(&Engine::open_read_only(closed.clone(), None).unwrap()),
        ran_on
    );
    assert_eq!(
        face(&Engine::open_read_only(log.clone(), None).unwrap()),
        ran_on
    );
    let mut from_snapshot = Engine::open(closed, None).unwrap();
    let mut from_log = Engine::open(log, None).unwrap();
    assert_eq!(face(&from_snapshot), ran_on);
    assert_eq!(face(&from_log), ran_on);
    hours(&mut from_snapshot, 2);
    hours(&mut from_log, 2);
    assert_eq!(face(&from_snapshot), face(&from_log));
}

fn log_snapshot(store: &MemStore) -> Value {
    canon::from_json_bytes(&store.current_snapshot().unwrap().unwrap()).unwrap()
}

#[test]
fn a_rollback_gives_the_book_of_that_time() {
    let (first, second) = (small("288.15 K"), small("300 K"));
    assert_ne!(hash_of(&first), hash_of(&second));
    let mut e = bare(303, 4);
    hours(&mut e, 1);
    let none = e.save_point().unwrap();
    let at_none = face(&e);
    e.describe(&first).unwrap();
    hours(&mut e, 1);
    let one = e.save_point().unwrap();
    let at_one = face(&e);
    e.describe(&second).unwrap();
    hours(&mut e, 1);
    assert_eq!(book_of(&e), Some(hash_of(&second)));

    e.rollback(one).unwrap();
    assert_eq!(face(&e), at_one);
    assert_eq!(book_of(&e), Some(hash_of(&first)));
    goes_on(&mut e, &second);

    e.rollback(none).unwrap();
    assert_eq!(face(&e), at_none);
    assert!(e.described().is_none());
    e.close().unwrap();
    assert!(snapshot(&e).get("described").is_none());
    goes_on(&mut e, &first);
}

/// Describes, runs, and opens the save from the log and from the snapshot.
fn goes_on(e: &mut Engine<MemStore>, files: &[LawFile]) {
    e.describe(files).unwrap();
    hours(e, 2);
    let ran_on = face(e);
    assert_eq!(ran_on.2, Some(hash_of(files)));
    assert_eq!(
        face(&Engine::open(e.record().store().clone(), None).unwrap()),
        ran_on
    );
    e.close().unwrap();
    assert_eq!(
        face(&Engine::open(e.record().store().clone(), None).unwrap()),
        ran_on
    );
}

/// Changes the text of the first file in the row of a description.
fn put_text(store: &mut MemStore, row: EventSeq, files: &[LawFile]) {
    store.tamper_row(row, |r| {
        let RowBody::Event(ev) = &mut r.body else {
            panic!("no event in the row of the description");
        };
        let text = ev
            .body
            .pointer_mut("/laws_described/files/0/text")
            .expect("the text of the file");
        *text = json!(files[0].text);
    });
}

/// Opening is refused, and the reason names the row.
fn refused_open(store: MemStore, row: u64, why: &str) {
    match Engine::open(store, None).map(|_| ()) {
        Err(LoadError::Snapshot(m)) => {
            assert!(m.contains(&format!("row {row}:")) && m.contains(why), "{m}");
        }
        other => panic!("expected a refused snapshot, got {other:?}"),
    }
}

/// A rollback is refused, the reason names the row, and nothing is changed.
fn refused_rollback(e: &mut Engine<MemStore>, to: EventSeq, row: u64, why: &str) {
    let (head, pending, was) = (e.record().head(), e.record().pending(), face(e));
    match e.rollback(to) {
        Err(RollbackError::Snapshot(m)) => {
            assert!(m.contains(&format!("row {row}:")) && m.contains(why), "{m}");
        }
        other => panic!("expected a refused snapshot, got {other:?}"),
    }
    assert_eq!(
        (e.record().head(), e.record().pending(), face(e)),
        (head, pending, was)
    );
}

#[test]
fn a_row_that_holds_another_text_is_refused() {
    let mut e = bare(304, 4);
    e.describe(&small("288.15 K")).unwrap();
    let first = e.described().unwrap().row;
    let sp = e.save_point().unwrap();
    e.close().unwrap();
    let mut store = e.record().store().clone();
    put_text(&mut store, first, &small("300 K"));
    refused_open(store, first.0, "hash");

    // The world runs under a second description, so the save opens; the save point needs the first one.
    e.describe(&small("310 K")).unwrap();
    e.close().unwrap();
    let mut store = e.into_store();
    put_text(&mut store, first, &small("300 K"));
    let mut e = Engine::open(store, None).unwrap();
    refused_rollback(&mut e, sp, first.0, "hash");
    hours(&mut e, 1);
}

/// Only a thing differs: the hash of the book does not see it.
#[test]
fn a_row_with_another_thing_is_refused() {
    let with = |kg: &str| {
        let thing = json!({"lump": {"nodes": {"n": {"stuff": {"ore": kg}, "T": "290 K"}}}});
        let mut files = vec![law_file("things.json", thing.to_string())];
        files.extend(small("288.15 K"));
        files
    };
    let (one, two) = (with("1 kg"), with("2 kg"));
    assert_eq!(hash_of(&one), hash_of(&two));
    let mut e = bare(305, 4);
    e.describe(&one).unwrap();
    let row = e.described().unwrap().row;
    e.close().unwrap();
    let mut store = e.into_store();
    put_text(&mut store, row, &two);
    refused_open(store, row.0, "hash");
}

/// Writes the current snapshot of a closed save again with another row number in it: once as a save point, whose
/// number is returned, and as the current one only if `current`.
fn renumbered(store: MemStore, row: u64, current: bool) -> (MemStore, EventSeq) {
    rewritten(store, current, |v| v["described"]["row"] = json!(row))
}

/// `renumbered` with any change.
fn rewritten(
    store: MemStore,
    current: bool,
    change: impl FnOnce(&mut Value),
) -> (MemStore, EventSeq) {
    let mut r = Record::open(store).unwrap();
    let good = r.load_snapshot().unwrap().unwrap();
    let mut v: Value = canon::from_json_bytes(&good).unwrap();
    change(&mut v);
    let bytes = canon::to_canon_bytes(&v).unwrap();
    let kept = r
        .commit(Some(SnapshotWrite { bytes, keep: true }))
        .unwrap()
        .seq;
    if !current {
        r.commit(Some(SnapshotWrite {
            bytes: good,
            keep: false,
        }))
        .unwrap();
    }
    (r.into_store(), kept)
}

#[test]
fn a_number_that_names_another_row_is_refused() {
    let mut e = bare(306, 4);
    e.describe(&small("288.15 K")).unwrap();
    let first = e.described().unwrap().row.0;
    e.describe(&small("300 K")).unwrap();
    e.close().unwrap();
    let store = e.into_store();
    let cases = [
        // The first description, a row of genesis, no row at all.
        (first, "hash"),
        (2, "describes no laws"),
        (1_000_000, "not on the line"),
    ];
    for (row, why) in cases {
        refused_open(renumbered(store.clone(), row, true).0, row, why);
        let (saved, kept) = renumbered(store.clone(), row, false);
        let mut e = Engine::open(saved, None).unwrap();
        refused_rollback(&mut e, kept, row, why);
    }
}

fn odd_law() -> LawFile {
    let file = json!({
        "words": {"mark": ["1", "a count"], "per_s": ["s^-1", "counts in a second"]},
        "laws": [{"id": "t", "on": ["a"], "when": "a.kg.odd>0 kg", "do": [{"state": "a.mark", "by": "a.per_s"}]}]
    });
    law_file("odd.json", file.to_string())
}

#[test]
fn a_description_with_a_fault_changes_nothing() {
    let mut files = small("288.15 K");
    files.push(odd_law());
    let mut s = Sources::default();
    for f in &files {
        s.add(&f.name, &f.text).unwrap();
    }
    let words = we_laws::check(&s, false).first_fault().unwrap().to_string();
    assert_eq!(words, "t: unknown kind odd");
    // A file of things that is read first does not hide the fault behind "the book has faults".
    let thing = json!({"lump": {"nodes": {"n": {"stuff": {"ore": "1 kg"}, "T": "290 K"}}}});
    files.insert(0, law_file("a_thing.json", thing.to_string()));

    let mut e = bare(307, 4);
    for described in [false, true] {
        if described {
            e.describe(&small("300 K")).unwrap();
        }
        let (head, pending, was) = (e.record().head(), e.record().pending(), face(&e));
        for (bad, why) in [
            (files.clone(), words.as_str()),
            (vec![law_file("x.json", "{")], "x.json"),
            (Vec::new(), "no file is given"),
        ] {
            match e.describe(&bad) {
                Err(EngineError::Laws(m)) => assert!(m.contains(why), "{m}"),
                other => panic!("expected refused laws, got {other:?}"),
            }
            assert_eq!(
                (e.record().head(), e.record().pending(), face(&e)),
                (head, pending, was)
            );
        }
    }
}

#[test]
fn a_logged_description_that_is_refused_fails_the_replay_with_its_row() {
    let mut e = bare(308, 4);
    hours(&mut e, 1);
    let at = e.now();
    let seq = e.record().head().seq.0 + 1;
    let bad = WorldEvent::LawsDescribed {
        files: vec![odd_law()],
    };
    let mut r = Record::open(e.into_store()).unwrap();
    r.add_events([Event::new(at, Scope::World, &bad).unwrap()]);
    r.commit(None).unwrap();
    match Engine::open(r.into_store(), None).map(|_| ()) {
        Err(LoadError::Replay(m)) => {
            assert!(
                m.starts_with(&format!("row {seq}: describe:")) && m.contains("unknown kind odd"),
                "{m}"
            );
        }
        other => panic!("expected a replay error, got {other:?}"),
    }
}

// ---- placed things ----

/// Iron of 1 kg that gives 0.2 W/K to the air, and things that cannot be placed.
fn irons() -> LawFile {
    let bar = |x: Value| {
        let mut bar = json!({"stuff": {"ore": "1 kg"}, "T": "373.15 K"});
        for (key, value) in x.as_object().unwrap() {
            bar[key] = value.clone();
        }
        bar
    };
    let out = json!({"outside": true, "stuff": {"ore": "1e6 kg"}, "T": "250 K"});
    let link = json!([{"a": "bar", "b": "out", "par": {"lead": "0.2 W K^-1"}}]);
    let file = json!({
        "book": {
            "world": {"T_air": "400 K"},
            "words": {"lead": ["W K^-1", "heat that passes per degree"]},
            "kinds": {"ore": {"of": {"ore": 1}, "c_p": "450 J kg^-1 K^-1"}},
            "laws": [{"id": "leaks", "on": ["a", "b"],
                      "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]}]
        },
        "things": {
            "iron": {"nodes": {"bar": bar(json!({})), "out": out}, "links": link},
            "linked": {
                "nodes": {"bar": bar(json!({})), "out": out},
                "links": [{"a": "bar", "b": "iron.bar", "par": {"lead": "0.2 W K^-1"}}]
            },
            "named": {"nodes": {"bar": bar(json!({"ref": {"lord": "iron.bar"}})), "out": out}},
            "untold": {"nodes": {"bar": {"stuff": {"ore": "1 kg"}}, "out": out}, "links": link}
        }
    });
    law_file("irons.json", file.to_string())
}

fn outdoors(node: &str, key: &str) -> BTreeMap<String, String> {
    BTreeMap::from([(node.to_string(), key.to_string())])
}

/// The key of a home of the home settlement.
fn a_home(e: &Engine<MemStore>) -> String {
    let places = e.god().places(e.info().home_site).unwrap();
    let mut homes = places.keys.keys().filter(|k| k.starts_with("home."));
    homes.next().unwrap().clone()
}

/// Puts an iron into a home, with its outside in the street.
fn put_iron(e: &mut Engine<MemStore>, id: &str) {
    let (site, home) = (e.info().home_site, a_home(e));
    e.place_described(site, id, "iron", &home, &outdoors("out", "street"))
        .unwrap();
}

fn seen(e: &Engine<MemStore>) -> BTreeMap<String, LawsSeen> {
    e.laws_seen(e.info().home_site).unwrap()
}

fn kelvin(s: &LawsSeen, node: &str) -> f64 {
    s.nodes[node]["T"].as_ref().unwrap().value
}

fn minutes(e: &mut Engine<MemStore>, n: i64) {
    e.run_until_decision(Span::minutes(n)).unwrap();
}

/// The numbers are those of we-laws tests/run_house.rs, worked out apart from the kernel.
#[test]
fn a_hearth_in_a_home_warms_its_room() {
    let mut cfg = EngineConfig::bare();
    cfg.bare_weather.as_mut().unwrap().air_c = 5.0;
    let mut e = Engine::genesis(WorldSeed(309), &spec(4), cfg, MemStore::new()).unwrap();
    let mut files = shipped();
    files.push(shipped_file("house.json"));
    e.describe(&files).unwrap();
    let (site, home) = (e.info().home_site, a_home(&e));
    e.place_described(
        site,
        "fire",
        "hearth_house",
        &home,
        &outdoors("here", "street"),
    )
    .unwrap();
    for (wait, room) in [(0, 283.15), (30, 300.35), (30, 298.51)] {
        minutes(&mut e, wait);
        let before = fingerprint_of(&e);
        let all = seen(&e);
        assert_eq!(fingerprint_of(&e), before, "to look changes nothing");
        let s = &all["fire"];
        let got = kelvin(s, "fire.room");
        assert!((got - room).abs() <= 0.05, "{got} is not {room}");
        let here = kelvin(s, "fire.here");
        assert!((here - 278.15).abs() <= 1e-9, "{here}");
        assert!(s.books.as_ref().unwrap().is_zero(), "{:?}", s.books);
        assert!(
            s.gaps.is_empty() && s.unread.is_empty(),
            "{:?} {:?}",
            s.gaps,
            s.unread
        );
        assert_eq!((s.at, &s.halted), (e.now(), &None));
        assert_eq!((s.thing.as_str(), &s.place), ("hearth_house", &home));
    }
}

#[test]
fn a_placed_thing_comes_back_from_the_snapshot_and_from_the_log() {
    let mut e = bare(310, 4);
    e.describe(&[irons()]).unwrap();
    minutes(&mut e, 7);
    put_iron(&mut e, "x");
    minutes(&mut e, 10);
    let (was, saw) = (face(&e), seen(&e));
    assert!(kelvin(&saw["x"], "x.bar") < 360.0);
    // Not closed: the only snapshot is that of genesis.
    let log = e.record().store().clone();
    assert!(log_snapshot(&log).get("described").is_none());
    e.close().unwrap();
    let closed = e.record().store().clone();
    assert_eq!(snapshot(&e)["described"]["worlds"][0]["id"], json!("x"));
    minutes(&mut e, 120);
    let (later, saw_later) = (face(&e), seen(&e));
    for store in [closed, log] {
        let looked = Engine::open_read_only(store.clone(), None).unwrap();
        assert_eq!((face(&looked), seen(&looked)), (was, saw.clone()));
        let mut again = Engine::open(store, None).unwrap();
        assert_eq!((face(&again), seen(&again)), (was, saw.clone()));
        minutes(&mut again, 120);
        assert_eq!((face(&again), seen(&again)), (later, saw_later.clone()));
    }
}

#[test]
fn a_rollback_between_two_placings_leaves_the_first() {
    let mut e = bare(311, 4);
    e.describe(&[irons()]).unwrap();
    put_iron(&mut e, "first");
    minutes(&mut e, 30);
    let point = e.save_point().unwrap();
    let (was, saw) = (face(&e), seen(&e));
    put_iron(&mut e, "second");
    minutes(&mut e, 30);
    let ids: Vec<String> = seen(&e).into_keys().collect();
    assert_eq!(ids, ["first", "second"]);

    e.rollback(point).unwrap();
    assert_eq!((face(&e), seen(&e)), (was, saw));
    put_iron(&mut e, "second");
    minutes(&mut e, 30);
    let went_on = (face(&e), seen(&e));
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((face(&again), seen(&again)), went_on);
}

#[test]
fn a_law_world_that_was_changed_by_hand_is_refused() {
    let mut e = bare(312, 4);
    e.describe(&[irons()]).unwrap();
    put_iron(&mut e, "x");
    e.close().unwrap();
    let row = e.described().unwrap().row.0;
    let store = e.into_store();
    // The text of the kernel world: more heat in the bar, and another book.
    let cases = [
        ("/stores/x.bar.H/grains", json!("1"), "law world x in"),
        (
            "/book",
            json!("0123456789abcdef0123456789abcdef"),
            "another book",
        ),
    ];
    for (path, value, why) in cases {
        let change = |v: &mut Value| {
            let text = &mut v["described"]["worlds"][0]["world"];
            let mut world: Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
            let old = world.pointer_mut(path).unwrap();
            assert_ne!(*old, value);
            *old = value.clone();
            *text = json!(world.to_string());
        };
        refused_open(rewritten(store.clone(), true, change).0, row, why);
        let (saved, kept) = rewritten(store.clone(), false, change);
        let mut e = Engine::open(saved, None).unwrap();
        let saw = seen(&e);
        refused_rollback(&mut e, kept, row, why);
        assert_eq!(seen(&e), saw);
    }
}

#[test]
fn a_placing_that_is_refused_changes_nothing() {
    let mut e = bare(313, 4);
    let (site, home) = (e.info().home_site, a_home(&e));
    let home = home.as_str();
    let nowhere = SiteId {
        cell: CellId(site.cell.0 + 1),
        nth: site.nth,
    };
    let street = outdoors("out", "street");
    let mut two = street.clone();
    two.extend(outdoors("bar", "street"));
    let mut three = street.clone();
    three.extend(outdoors("lid", "street"));
    let none = BTreeMap::new();
    let refused =
        |e: &mut Engine<MemStore>,
         (site, id, thing, place, out): (SiteId, &str, &str, &str, &BTreeMap<String, String>),
         why: &str| {
            let (head, pending, was) = (e.record().head(), e.record().pending(), face(e));
            let saw = seen(e);
            match e.place_described(site, id, thing, place, out) {
                Err(EngineError::Laws(m)) => assert!(m.contains(why), "{m} does not say: {why}"),
                other => panic!("expected a refusal with {why}, got {other:?}"),
            }
            assert_eq!(
                (e.record().head(), e.record().pending(), face(e)),
                (head, pending, was)
            );
            assert_eq!(seen(e), saw);
        };
    refused(
        &mut e,
        (site, "y", "iron", home, &street),
        "no laws are described",
    );
    e.describe(&[irons()]).unwrap();
    put_iron(&mut e, "x");
    minutes(&mut e, 10);
    let (in_home, in_water) = (outdoors("out", home), outdoors("out", "water"));
    let in_moon = outdoors("out", "moon");
    for (what, why) in [
        ((nowhere, "y", "iron", home, &street), "no settlement"),
        ((site, "y", "gold", home, &street), "no thing gold"),
        (
            (site, "y", "iron", "home.none", &street),
            "no place home.none",
        ),
        ((site, "x", "iron", home, &street), "x is placed in"),
        ((site, "y", "iron", home, &none), "iron.out is outside"),
        ((site, "y", "iron", home, &in_home), "under a roof"),
        ((site, "y", "iron", home, &in_water), "in water"),
        ((site, "y", "iron", home, &in_moon), "no place moon"),
        ((site, "y", "iron", home, &two), "iron.bar is not outside"),
        ((site, "y", "iron", home, &three), "no node lid"),
        ((site, "y", "linked", home, &street), "a link to iron.bar"),
        ((site, "y", "named", home, &street), "the lord iron.bar"),
        // The kernel: a name with a dot, and a T that would be a guess.
        ((site, "y.z", "iron", home, &street), "y.z"),
        ((site, "y", "untold", home, &street), "would be a guess"),
    ] {
        refused(&mut e, what, why);
    }

    // Other laws cannot take the place of those under which something stands.
    let (head, was, saw) = (e.record().head(), face(&e), seen(&e));
    match e.describe(&small("288.15 K")) {
        Err(EngineError::Laws(m)) => assert!(m.contains("x is placed in"), "{m}"),
        other => panic!("expected refused laws, got {other:?}"),
    }
    assert_eq!((e.record().head(), face(&e), seen(&e)), (head, was, saw));
    let missing = e.laws_seen(nowhere).unwrap_err().to_string();
    assert!(missing.contains("no settlement"), "{missing}");
}

#[test]
fn a_placed_thing_changes_nothing_else_in_the_world() {
    let mut bytes = Vec::new();
    for (described, placed) in [(false, false), (true, false), (true, true)] {
        let mut e = bare(314, 4);
        if described {
            e.describe(&[irons()]).unwrap();
        }
        if placed {
            put_iron(&mut e, "x");
        }
        hours(&mut e, 30);
        e.close().unwrap();
        let mut snap = snapshot(&e);
        let key = snap.as_object_mut().unwrap().remove("described");
        assert_eq!(key.is_some(), described);
        assert_eq!(key.is_some_and(|k| k.get("worlds").is_some()), placed);
        bytes.push(canon::to_canon_bytes(&snap).unwrap());
    }
    assert!(bytes[0] == bytes[1] && bytes[1] == bytes[2]);
}

#[test]
fn a_logged_placing_that_is_refused_fails_the_replay_with_its_row() {
    let mut e = bare(315, 4);
    e.describe(&[irons()]).unwrap();
    let (at, site) = (e.now(), e.info().home_site);
    let seq = e.record().head().seq.0 + 1;
    let bad = WorldEvent::ThingPlaced {
        site,
        id: "x".into(),
        thing: "gold".into(),
        place: "street".into(),
        outdoors: BTreeMap::new(),
    };
    let mut r = Record::open(e.into_store()).unwrap();
    r.add_events([Event::new(at, Scope::World, &bad).unwrap()]);
    r.commit(None).unwrap();
    match Engine::open(r.into_store(), None).map(|_| ()) {
        Err(LoadError::Replay(m)) => {
            assert!(
                m.starts_with(&format!("row {seq}: place:")) && m.contains("no thing gold"),
                "{m}"
            );
        }
        other => panic!("expected a replay error, got {other:?}"),
    }
}
