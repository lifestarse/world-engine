//! The five things of the design under the shipped laws: a camp fire, a charge, a dam, a body from space and a device that breaks a planet. They are data
//! only (`laws/things.json`): nothing here changes a shipped row, and the kernel knows none of them (`no_names.rs`). A charge is an amount of
//! energy in joules.
//!
//! Each is compared with what the prototype got of it (`five.*` in `tests/data/run`), and the blocks of the design (`tests/data/*_block.json`)
//! give the same bits as the shipped files. Then what happens more than once: a charge that is filled again, gates, a clock, and a jar
//! that must feel a quake only once.
#![allow(clippy::unwrap_used)]

mod common;

use common::case::{data, Case, Run};
use common::{first_difference, Plan};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use we_laws::run::Ms;
use we_laws::{check, Quantity, Sources, World};

const HOUR: Ms = 3_600_000;

/// A file from this directory of the repository, as text.
fn read(dir: &str, name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(dir)
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn shipped(name: &str) -> String {
    read("../../laws", name)
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// The instants at which a law was done.
fn dates(run: &Run, law: &str) -> Vec<Ms> {
    let of_it = run.events.iter().filter(|e| e.done && e.law == law);
    of_it.map(|e| e.at_ms).collect()
}

fn read_value(run: &Run, at: Ms, node: &str, word: &str) -> f64 {
    let key = (at, node.to_string(), word.to_string());
    run.values[&key].unwrap_or_else(|| panic!("{node} {word} has no value at {at} ms"))
}

// ---- against the prototype ----

/// Runs the shipped thing under the shipped book and compares it with a case of the prototype. `held`: what the case has in the device
/// instead of what the shipped one has.
fn is_as_in(id: &str, thing: &str, held: Option<&str>) {
    let mut own = json_of(&shipped("things.json"))[thing].take();
    if let Some(held) = held {
        let there = &mut own["nodes"]["device"]["energy"]["held"];
        assert!(there.is_string() && *there != held, "{there}");
        *there = json!(held);
    }
    let mut row = data(id);
    let place = row["place"].as_array().unwrap();
    assert_eq!(place.len(), 1);
    // The case is about this very thing.
    assert_eq!(place[0]["thing"], own, "{id}");
    row["book"] = json_of(&shipped("book.json"));
    let case = Case::of(row, None).unwrap();
    let mut faults = Vec::new();
    for tight in [false, true] {
        let run = case.run(&Plan {
            tight,
            ..Plan::default()
        });
        faults.extend(case.compare(&run, tight));
    }
    assert!(faults.is_empty(), "\n{}\n", faults.join("\n"));
}

#[test]
fn the_camp_fire_burns_down_as_in_the_prototype() {
    is_as_in("five.camp_fire", "camp_fire", None);
}

#[test]
fn the_charge_is_set_free_as_in_the_prototype() {
    is_as_in("five.charge", "charge", None);
}

#[test]
fn the_dam_wears_away_as_in_the_prototype() {
    is_as_in("five.dam", "dam", None);
}

#[test]
fn the_body_from_space_comes_apart_as_in_the_prototype() {
    is_as_in("five.stone", "stone", None);
}

#[test]
fn the_planet_flies_apart_as_in_the_prototype() {
    is_as_in("five.breaker_6e32", "breaker", None);
}

#[test]
fn with_less_energy_the_planet_only_gets_warm() {
    is_as_in("five.breaker_1e30", "breaker", Some("1e30 J"));
}

// ---- the blocks of the design ----

/// A world with one thing of these files in it, called x.
fn world_of(files: &[(&str, String)], thing: &str) -> World {
    let mut sources = Sources::default();
    for (name, text) in files {
        sources.add(name, text).unwrap();
    }
    let checked = check(&sources, false);
    assert!(checked.ok(), "{:?}", checked.first_fault());
    let mut world = World::new(Arc::new(checked.book.unwrap()), World::TOLERANCE).unwrap();
    world.place("x", &checked.things[thing]).unwrap();
    world
}

/// The library and the shipped book, and a third file.
fn with_the_book(name: &'static str, text: String) -> [(&'static str, String); 3] {
    [
        ("library.json", shipped("library.json")),
        ("book.json", shipped("book.json")),
        (name, text),
    ]
}

fn give(world: &mut World, node: &str, store: &str, amount: &str) {
    let amount = Quantity::parse(&world.book().units, amount).unwrap();
    world.give(node, store, &amount).unwrap();
}

#[test]
fn the_camp_fire_block_gives_the_same_bits_as_the_shipped_files() {
    let burnt = |files: &[(&str, String)]| {
        let mut world = world_of(files, "camp_fire");
        world.run_to(HOUR).unwrap();
        assert!(world.books().unwrap().is_zero());
        assert_eq!(world.gaps().count(), 0);
        // Of the 5 kg.
        let wood = world.get("x.bed", "kg.dry_wood").unwrap().unwrap();
        assert!(wood.value < 1.0, "{} kg are left", wood.value);
        world.save().unwrap()
    };
    let block = || read("tests/data", "camp_fire_block.json");
    let once = burnt(&with_the_book("things.json", shipped("things.json")));
    // It says again what the shipped book says.
    let again = burnt(&with_the_book("block", block()));
    assert_eq!(first_difference(&once, &again), None);

    // It has all that a fire needs, so it runs with nothing but the formulas. That is another book with fewer laws; all else is the same.
    let alone = burnt(&[
        ("library.json", shipped("library.json")),
        ("block", block()),
    ]);
    let but_the_book = |text: &str| {
        let mut all = json_of(text);
        for key in ["book", "laws"] {
            assert!(all.as_object_mut().unwrap().remove(key).is_some());
        }
        all.to_string()
    };
    assert_ne!(json_of(&once)["book"], json_of(&alone)["book"]);
    let differs = first_difference(&but_the_book(&once), &but_the_book(&alone));
    assert_eq!(differs, None);
}

#[test]
fn the_release_block_gives_the_same_bits_as_the_shipped_files() {
    let set_free = |files: &[(&str, String)]| {
        let mut world = world_of(files, "charge");
        world.run_to(500).unwrap();
        give(&mut world, "x.keg", "H", "1485000 J");
        world.run_to(4000).unwrap();
        assert!(world.books().unwrap().is_zero());
        let laws: Vec<&str> = world.events().iter().map(|e| e.law.as_str()).collect();
        assert_eq!(laws, ["heat.opens", "release"]);
        world.save().unwrap()
    };
    let once = set_free(&with_the_book("things.json", shipped("things.json")));
    let block = read("tests/data", "release_block.json");
    let again = set_free(&with_the_book("block", block));
    assert_eq!(first_difference(&once, &again), None);
}

// ---- more than once ----

#[test]
fn a_charge_that_is_filled_again_does_its_work_again() {
    let files = with_the_book("things.json", shipped("things.json"));
    let mut world = world_of(&files, "charge");
    world.run_to(500).unwrap();
    // The warmth that opens it. It stays warm, so later it opens as soon as there is something in it.
    give(&mut world, "x.keg", "H", "1485000 J");
    let filled = [500, 2000, 3500];
    for (n, at) in filled.into_iter().enumerate() {
        world.run_to(at).unwrap();
        if n > 0 {
            give(&mut world, "x.keg", "held", "3e7 J");
        }
        world.run_to(at + 1000).unwrap();
        let held = world.get("x.keg", "held").unwrap().unwrap();
        assert_eq!(held.value, 0.0);
        // Half of the 3e7 J goes into the blast each time.
        let seen = world.look(at + 1000).unwrap().seen(10.0).unwrap();
        let blast = seen.iter().find(|s| s.carrier == "air_blast").unwrap();
        assert_eq!(blast.sent_at_ms, Some(at));
        assert_eq!(blast.sent[0].1.value, 1.5e7);
        let rows = world.account();
        let row = rows
            .iter()
            .find(|r| r.name == "~out.E.under way/air_blast")
            .unwrap();
        let want = 1.5e7 * (n as f64 + 1.0);
        assert!((row.amount - want).abs() < 1e-6, "{} J", row.amount);
    }
    let done: Vec<(Ms, &str)> = world
        .events()
        .iter()
        .filter(|e| e.done)
        .map(|e| (e.at_ms, e.law.as_str()))
        .collect();
    let want: Vec<(Ms, &str)> = filled
        .into_iter()
        .flat_map(|at| [(at, "heat.opens"), (at, "release")])
        .collect();
    assert_eq!(done, want);
    assert_eq!(world.gaps().count(), 0);
    assert!(world.books().unwrap().is_zero());
}

/// Both runs of a case: at the tolerances 0.1 and 0.001.
fn runs(id: &str) -> [Run; 2] {
    let case = Case::load(id).unwrap();
    [false, true].map(|tight| {
        case.run(&Plan {
            tight,
            ..Plan::default()
        })
    })
}

#[test]
fn gates_open_a_second_time() {
    for run in runs("attack.gates") {
        // The guard goes at 2 s, comes back at 3 s and goes again at 4 s.
        assert_eq!(dates(&run, "gates.open"), [2000, 4000]);
        assert_eq!(read_value(&run, 3100, "x.city", "taken"), 1.0);
        assert_eq!(read_value(&run, 4100, "x.city", "taken"), 2.0);
    }
}

#[test]
fn a_clock_that_strikes_25_times_in_a_day_is_heard_25_times() {
    for run in runs("attack.clock") {
        let strikes: Vec<Ms> = (0..=24).map(|hour| hour * HOUR).collect();
        // 340 m at 340 m/s.
        let heard: Vec<Ms> = strikes.iter().map(|t| t + 1000).collect();
        assert_eq!(dates(&run, "strikes"), strikes);
        assert_eq!(dates(&run, "hears"), heard);
        assert_eq!(read_value(&run, run.end_ms, "x.man", "counted"), 25.0);
    }
}

#[test]
fn a_quake_drops_one_ball_of_the_jar() {
    for run in runs("attack.quake_jar") {
        // 200 km at 6 km/s, after 1 s.
        assert_eq!(dates(&run, "ball.drops"), [34_334]);
        assert_eq!(read_value(&run, 34_000, "x.jar", "dropped"), 0.0);
        assert_eq!(read_value(&run, run.end_ms, "x.jar", "dropped"), 1.0);
    }
}
