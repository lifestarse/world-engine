//! A house with a hearth under the shipped laws only (`laws/house.json`), alone, under constant air: the wood burns, its heat goes into the bed, the room, the
//! walls and up the chimney.
//!
//! The numbers do not come from the kernel. The temperatures of the first hour come from an energy balance of bed and room with explicit steps
//! of 0.02 s, written apart from it: the burning rate of `fire.wood_pile_burning`, 16.38 MJ/kg from the heats of the kinds, rays
//! 0.36 m^2 * 5.670e-8 * (T1^4 - T2^4). The cooling after it is the closed form [`COOLS_S`].
#![allow(clippy::unwrap_used)]

mod common;

use common::first_difference;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use we_core::math;
use we_laws::run::Ms;
use we_laws::thing::Thing;
use we_laws::{check, Book, Sources, World};

const MINUTE: Ms = 60_000;
const HOUR: Ms = 60 * MINUTE;

/// How far a temperature may lie from the number worked out by hand, K.
const NEAR_K: f64 = 0.05;

/// The time in which the room comes e-fold nearer to the air outside: 46*1040 + 14*918 + 4000*800 + about 340 J/K (bed) over
/// 150 + 10*(20+h)/(30+h) W/K, with h about 1.9 W/K for the rays between bed and room.
const COOLS_S: f64 = 20_787.0;

fn shipped(name: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../laws");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

/// The shipped book, and the shipped house under each of these airs, K.
struct Houses {
    book: Arc<Book>,
    things: Vec<Thing>,
}

fn houses(outside_k: &[f64], with_rock: bool) -> Houses {
    let file: Value = serde_json::from_str(&shipped("house.json")).unwrap();
    let mut all = serde_json::Map::new();
    for (i, t) in outside_k.iter().enumerate() {
        let mut house = file["hearth_house"].clone();
        house["nodes"]["here"]["T"] = json!(format!("{t} K"));
        if !with_rock {
            let stuff = house["nodes"]["bed"]["stuff"].as_object_mut().unwrap();
            assert!(stuff.remove("rock").is_some());
        }
        all.insert(format!("h{i}"), house);
    }
    let mut s = Sources::default();
    s.add("library.json", &shipped("library.json")).unwrap();
    s.add("book.json", &shipped("book.json")).unwrap();
    s.add("houses", &Value::Object(all).to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let things = (0..outside_k.len()).map(|i| c.things[&format!("h{i}")].clone());
    Houses {
        things: things.collect(),
        book: Arc::new(c.book.unwrap()),
    }
}

impl Houses {
    /// A world with the house number i in it, called x.
    fn world(&self, i: usize) -> World {
        let mut w = World::new(Arc::clone(&self.book), World::TOLERANCE).unwrap();
        w.place("x", &self.things[i]).unwrap();
        w
    }
}

fn house(outside_k: f64) -> World {
    houses(&[outside_k], true).world(0)
}

fn read(w: &World, node: &str, word: &str) -> f64 {
    let value = w.get(node, word).unwrap();
    value
        .unwrap_or_else(|| panic!("{node} has no {word}"))
        .value
}

fn near(got: f64, want: f64, by: f64, what: &str) {
    assert!((got - want).abs() <= by, "{what}: {got}, not {want}");
}

/// No gap, and the books are 0 to the last grain.
fn is_sound(w: &World, what: &str) {
    let gaps: Vec<_> = w.gaps().collect();
    assert!(gaps.is_empty(), "{what}: {gaps:?}");
    assert!(w.books().unwrap().is_zero(), "{what}");
}

#[test]
fn the_file_holds_one_house_and_no_fault() {
    let mut s = Sources::default();
    for name in ["library.json", "book.json", "things.json", "house.json"] {
        s.add(name, &shipped(name)).unwrap();
    }
    assert!(s.changed().is_empty(), "{:?}", s.changed());
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let of_it = c.rows.iter().filter(|r| r.file == "house.json");
    let rows: Vec<(&str, &str)> = of_it.map(|r| (r.sort, r.id.as_str())).collect();
    assert_eq!(rows, [("thing", "hearth_house")]);
}

#[test]
fn the_fire_warms_the_room_as_worked_out_by_hand() {
    let by_hand: [(f64, &[(Ms, f64)]); 3] = [
        (235.15, &[(30, 296.69), (60, 291.59)]),
        (
            278.15,
            &[(30, 300.35), (60, 298.51), (120, 295.27), (720, 281.18)],
        ),
        (315.15, &[(30, 303.50), (60, 304.46)]),
    ];
    for (outside, readings) in by_hand {
        let mut w = house(outside);
        for &(minutes, want) in readings {
            w.run_to(minutes * MINUTE).unwrap();
            let what = format!("{outside} K outside, after {minutes} min");
            near(read(&w, "x.room", "T"), want, NEAR_K, &what);
        }
        is_sound(&w, &format!("{outside} K outside"));
    }
}

#[test]
fn the_wood_is_gone_after_29_minutes() {
    let mut w = house(278.15);
    let mut second = 0;
    while read(&w, "x.bed", "kg.dry_wood") > 0.0 {
        second += 1;
        assert!(second <= 3600, "it still burns after an hour");
        w.run_to(second * 1000).unwrap();
    }
    assert!((second - 29 * 60).abs() <= 20, "gone after {second} s");
}

#[test]
fn the_room_cools_by_the_closed_form() {
    for outside in [235.15, 278.15, 315.15] {
        let mut w = house(outside);
        w.run_to(HOUR).unwrap();
        let above = read(&w, "x.room", "T") - outside;
        for hours in [2, 6, 12] {
            w.run_to(hours * HOUR).unwrap();
            let since_s = (hours - 1) as f64 * 3600.0;
            let want = outside + above * math::exp(-since_s / COOLS_S);
            let what = format!("{outside} K outside, after {hours} h");
            near(read(&w, "x.room", "T"), want, NEAR_K, &what);
        }
    }
}

#[test]
fn at_no_air_outside_is_anything_untold() {
    let outside: Vec<f64> = (0..81).map(|i| 235.15 + f64::from(i)).collect();
    let all = houses(&outside, true);
    for (i, t) in outside.iter().enumerate() {
        let mut w = all.world(i);
        for minute in 1..=120 {
            w.run_to(minute * MINUTE).unwrap();
            // It has one at every reading, also when the wood is gone.
            let seen = w.look(minute * MINUTE).unwrap();
            assert!(read(&seen, "x.bed", "T") > 0.0);
            if minute >= 30 {
                let wood = read(&seen, "x.bed", "kg.dry_wood");
                assert_eq!(wood, 0.0, "{t} K outside, after {minute} min");
            }
        }
        is_sound(&w, &format!("{t} K outside"));
    }
}

#[test]
fn the_fire_takes_its_air_from_outside_and_gives_its_smoke_there() {
    let w = house(278.15).look(HOUR).unwrap();
    // 5 kg of wood times 1.185, 1.629 and 0.556.
    let account = w.account();
    for (kind, want) in [
        ("oxygen", -5.925),
        ("carbon_dioxide", 8.145),
        ("steam", 2.780),
    ] {
        let end = format!("here.kg.{kind}");
        let mut rows = account.iter().filter(|r| r.name.ends_with(&end));
        let row = rows.next().unwrap_or_else(|| panic!("{account:?}"));
        assert!(rows.next().is_none(), "{account:?}");
        near(row.amount, want, 1e-9, kind);
    }
    // The air of the room is no food of the fire.
    assert_eq!(read(&w, "x.room", "kg.oxygen"), 14.0);
}

#[test]
fn slices_and_a_save_in_the_middle_of_the_fire_change_no_bit() {
    let start = || house(278.15);
    let mut once = start();
    once.run_to(2 * HOUR).unwrap();
    let once = once.save().unwrap();

    let mut sliced = start();
    for at in [
        1, 777, 61_003, 599_999, 1_333_337, 1_748_077, 1_755_001, 4_000_001,
    ] {
        sliced.run_to(at).unwrap();
    }
    sliced.run_to(2 * HOUR).unwrap();
    assert_eq!(first_difference(&once, &sliced.save().unwrap()), None);

    let mut saved = start();
    saved.run_to(10 * MINUTE + 1).unwrap();
    let wood = read(&saved, "x.bed", "kg.dry_wood");
    assert!(wood > 0.5 && wood < 4.5, "not the middle: {wood} kg");
    let book = Arc::new(saved.book().clone());
    let mut opened = World::load(book, &saved.save().unwrap()).unwrap();
    opened.run_to(2 * HOUR).unwrap();
    assert_eq!(first_difference(&once, &opened.save().unwrap()), None);
}

/// Without the rock the last crumb of wood is all that holds heat in the bed. Whether the kernel tells a gap there is left open.
#[test]
fn without_the_rock_the_books_close_too() {
    let mut w = houses(&[254.15], false).world(0);
    w.run_to(HOUR).unwrap();
    assert!(w.books().unwrap().is_zero());
    near(read(&w, "x.room", "T"), 294.65, 0.5, "after 1 h");
}
