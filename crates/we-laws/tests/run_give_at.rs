//! Something comes into a node from outside with a temperature of its own (`World::give_at`), and the three hearths of `laws/hearths.json`, whose beds get their
//! wood in this way.
//!
//! The numbers are worked out by hand from the rows of the shipped book: a kind brings `h + c_p * (T - 298.15 K)` for each kg.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use we_laws::run::Ms;
use we_laws::thing::Thing;
use we_laws::{check, Book, Quantity, Sources, World};

const MINUTE: Ms = 60_000;
const HOUR: Ms = 60 * MINUTE;
/// The account of the energy that a hand gives. As every account of the outside it tells what came out there, so what was given stands with a minus.
const HAND: &str = "~out.E.given/hand";
/// The room of the log house at the start, K.
const INSIDE_K: f64 = 287.15;
/// 5 kg of firewood with 20 % water on its dry mass.
const DRY: &str = "4.1667 kg";
const WET: &str = "0.8333 kg";

fn shipped(name: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../laws");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

/// The shipped book and this thing.
fn checked(thing: &Value) -> (Arc<Book>, Thing) {
    let mut s = Sources::default();
    s.add("library.json", &shipped("library.json")).unwrap();
    s.add("book.json", &shipped("book.json")).unwrap();
    s.add("things", &json!({"x": thing}).to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    (Arc::new(c.book.unwrap()), c.things["x"].clone())
}

/// A world with this thing in it, called x.
fn world(thing: &Value) -> World {
    let (book, thing) = checked(thing);
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    w
}

/// 1 kg of iron at 1000 K, and a tub with nothing in it. No law acts on them.
fn hot_iron() -> Value {
    json!({"nodes": {"lump": {"stuff": {"iron": "1 kg"}, "T": "1000 K"}, "tub": {}}})
}

/// The log house, 0 C outside and 14 C inside, with this hearth and no wood in its bed: 40 m2 and 2.14 m high, 116.37 W/K, 10.055 MJ/K.
fn log_house(hearth: &str) -> Value {
    let file: Value = serde_json::from_str(&shipped("hearths.json")).unwrap();
    let mut house = file[hearth].clone();
    let inside = json!(format!("{INSIDE_K} K"));
    house["nodes"]["bed"]["stuff"] = json!({"rock": "0.5 kg"});
    house["nodes"]["bed"]["T"] = inside.clone();
    house["nodes"]["room"] = json!({
        "stuff": {"nitrogen": "78.8 kg", "oxygen": "23.9 kg", "soil": "12438 kg"},
        "T": inside
    });
    house["nodes"]["here"]["T"] = json!("273.15 K");
    let walls = &mut house["links"][2];
    assert_eq!((&walls["a"], &walls["b"]), (&json!("room"), &json!("here")));
    walls["par"]["draught"] = json!("116.37 W K^-1");
    house
}

fn q(w: &World, text: &str) -> Quantity {
    Quantity::parse(&w.book().units, text).unwrap()
}

fn give_at(w: &mut World, node: &str, kind: &str, amount: &str, kelvin: f64) {
    let amount = q(w, amount);
    w.give_at(node, kind, &amount, kelvin).unwrap();
}

/// One load of firewood at the temperature of the room.
fn feed(w: &mut World) {
    give_at(w, "x.bed", "dry_wood", DRY, INSIDE_K);
    give_at(w, "x.bed", "water", WET, INSIDE_K);
}

fn read(w: &World, node: &str, word: &str) -> f64 {
    let value = w.get(node, word).unwrap();
    value
        .unwrap_or_else(|| panic!("{node} has no {word}"))
        .value
}

fn account(w: &World, name: &str) -> f64 {
    let rows = w.account();
    let row = rows.iter().find(|r| r.name == name);
    row.map_or(0.0, |r| r.amount)
}

/// What the hand has given so far, J.
fn given(w: &World) -> f64 {
    -account(w, HAND)
}

fn near(got: f64, want: f64, by: f64, what: &str) {
    assert!((got - want).abs() <= by, "{what}: {got}, not {want}");
}

/// No gap, the books are 0 to the last grain, and what is kept is what a new binding would make.
fn is_sound(w: &World, what: &str) {
    let gaps: Vec<_> = w.gaps().collect();
    assert!(gaps.is_empty(), "{what}: {gaps:?}");
    assert!(w.books().unwrap().is_zero(), "{what}: {:?}", w.books());
    w.check_kept().unwrap();
}

// ---- the gift ----

#[test]
fn cold_iron_on_hot_iron_meets_it_half_way() {
    let mut w = world(&hot_iron());
    give_at(&mut w, "x.lump", "iron", "1 kg", 300.0);
    near(read(&w, "x.lump", "T"), 650.0, 0.001, "T");
    assert_eq!(read(&w, "x.lump", "kg.iron"), 2.0);
    // 450 J/(kg K) times 1.85 K.
    near(given(&w), 832.5, 1e-6, "J from the hand");
    assert_eq!(account(&w, "~out.M.given/hand/iron"), -1.0);
    is_sound(&w, "iron");
}

#[test]
fn a_gift_at_the_temperature_of_the_node_is_an_ordinary_gift() {
    let (mut own, mut same) = (world(&hot_iron()), world(&hot_iron()));
    let t = read(&own, "x.lump", "T");
    give_at(&mut own, "x.lump", "iron", "0.7 kg", t);
    let some = q(&same, "0.7 kg");
    same.give("x.lump", "iron", &some).unwrap();
    near(read(&own, "x.lump", "T"), 1000.0, 1e-9, "T");
    near(given(&own), given(&same), 1e-6, "J from the hand");
    is_sound(&own, "with its own T");
    is_sound(&same, "with that of the node");
}

#[test]
fn what_comes_into_an_empty_node_keeps_its_temperature() {
    let mut w = world(&hot_iron());
    // The T_air of the book is another one.
    give_at(&mut w, "x.tub", "water", "2 kg", 350.0);
    near(read(&w, "x.tub", "T"), 350.0, 1e-6, "T");
    near(
        given(&w),
        2.0 * (-15.866e6 + 4181.0 * 51.85),
        1.0,
        "J from the hand",
    );
    is_sound(&w, "tub");
}

#[test]
fn a_hosted_world_has_nothing_to_guess_when_the_temperature_is_said() {
    let (book, thing) = checked(&hot_iron());
    let mut w = World::hosted(book, World::TOLERANCE).unwrap();
    w.place_in("x", &thing, &std::collections::BTreeMap::new())
        .unwrap();
    let one = q(&w, "1 kg");
    assert!(w.give("x.tub", "iron", &one).is_err());
    w.give_at("x.tub", "iron", &one, 280.0).unwrap();
    near(read(&w, "x.tub", "T"), 280.0, 1e-6, "T");
    is_sound(&w, "hosted");
}

#[test]
fn a_log_brings_the_same_heat_into_a_cold_and_a_burning_bed() {
    // 4.1667 kg * (-5.65e6 - 1500 * 11) J/kg.
    let log = -23.6106e6;
    let mut w = world(&log_house("stove"));
    give_at(&mut w, "x.bed", "dry_wood", DRY, INSIDE_K);
    near(given(&w), log, 100.0, "J into the cold bed");
    near(read(&w, "x.bed", "T"), INSIDE_K, 1e-6, "T of the cold bed");

    w.run_to(10 * MINUTE).unwrap();
    let (hot, before) = (read(&w, "x.bed", "T"), given(&w));
    assert!(hot > 800.0, "the bed has only {hot} K");
    give_at(&mut w, "x.bed", "dry_wood", DRY, INSIDE_K);
    near(given(&w) - before, log, 100.0, "J into the hot bed");
    let mixed = read(&w, "x.bed", "T");
    assert!(
        mixed > INSIDE_K && mixed < hot - 100.0,
        "{hot} K became {mixed} K"
    );
    is_sound(&w, "after the second log");
}

#[test]
fn a_refused_gift_leaves_the_world_as_it_was() {
    let mut w = world(&log_house("range"));
    feed(&mut w);
    w.run_to(10 * MINUTE + 1).unwrap();
    let text = w.save().unwrap();
    for (node, kind, amount, kelvin, says) in [
        ("x.shelf", "dry_wood", "1 kg", 300.0, "no place \"x.shelf\""),
        ("x.bed", "H", "5 J", 300.0, "\"H\" is no kind of the book"),
        ("x.bed", "lit", "1", 300.0, "\"lit\" is no kind of the book"),
        ("x.bed", "straw", "1 kg", 300.0, "\"straw\" is no kind of"),
        ("x.bed", "dry_wood", "5 J", 300.0, "needs kg"),
        (
            "x.bed",
            "dry_wood",
            "-1 kg",
            300.0,
            "what is taken has the T",
        ),
        ("x.bed", "iron", "-1 kg", 300.0, "what is taken has the T"),
        ("x.bed", "dry_wood", "1e300 kg", 300.0, "ledger"),
        // The store is made and the mass is paid before the heat is found to be too much.
        ("x.bed", "iron", "1 kg", 1e300, "ledger"),
        ("x.bed", "dry_wood", "1 kg", 0.0, "a T of 0 K cannot be"),
        ("x.bed", "dry_wood", "1 kg", -0.0, "a T of -0 K cannot be"),
        ("x.bed", "dry_wood", "1 kg", -5.0, "a T of -5 K cannot be"),
        ("x.bed", "dry_wood", "1 kg", f64::NAN, "a T of NaN K"),
        ("x.bed", "dry_wood", "1 kg", f64::INFINITY, "a T of inf K"),
        (
            "x.bed",
            "dry_wood",
            "1 kg",
            f64::NEG_INFINITY,
            "a T of -inf K",
        ),
    ] {
        let what = format!("{amount} of {kind} at {kelvin} K into {node}");
        let amount = q(&w, amount);
        let e = w.give_at(node, kind, &amount, kelvin).unwrap_err();
        assert!(e.to_string().contains(says), "{what}: {e}");
        assert!(w.save().unwrap() == text, "{what}");
        w.check_kept().unwrap();
    }
    // It goes on as if nobody had asked.
    let mut other = world(&log_house("range"));
    feed(&mut other);
    for w in [&mut w, &mut other] {
        w.run_to(HOUR).unwrap();
    }
    assert!(w.save().unwrap() == other.save().unwrap());
}

/// Wood at the start, and the same again into the burning bed. `between` is called before each run to an instant, `after` after each gift.
fn story(mut between: impl FnMut(&mut World, Ms), mut after: impl FnMut(World) -> World) -> String {
    let mut w = world(&log_house("open_hearth"));
    feed(&mut w);
    w = after(w);
    for until in [10 * MINUTE + 1, 2 * HOUR] {
        between(&mut w, until);
        w.run_to(until).unwrap();
        if until < HOUR {
            let wood = read(&w, "x.bed", "kg.dry_wood");
            assert!(wood > 0.5 && wood < 4.0, "not the middle: {wood} kg");
            feed(&mut w);
            w = after(w);
        }
    }
    is_sound(&w, "two loads");
    assert_eq!(read(&w, "x.bed", "kg.dry_wood"), 0.0);
    w.save().unwrap()
}

#[test]
fn slices_and_a_save_just_after_the_gift_change_no_bit() {
    let once = story(|_, _| {}, |w| w);
    let sliced = story(
        |w, until| {
            for at in [
                1, 777, 61_003, 599_999, 600_002, 1_333_337, 1_755_001, 4_000_001,
            ] {
                if at > w.now_ms() && at < until {
                    w.run_to(at).unwrap();
                }
            }
        },
        |w| w,
    );
    assert!(once == sliced, "slices");
    let mut opened = 0;
    let saved = story(
        |_, _| {},
        |w| {
            opened += 1;
            let text = w.save().unwrap();
            let again = World::load(Arc::new(w.book().clone()), &text).unwrap();
            assert!(again.save().unwrap() == text, "opened {opened}");
            again
        },
    );
    assert_eq!(opened, 2);
    assert!(once == saved, "saved and opened");
}

// ---- the three hearths ----

#[test]
fn the_file_holds_three_hearths_and_no_fault() {
    let mut s = Sources::default();
    for name in [
        "library.json",
        "book.json",
        "things.json",
        "house.json",
        "hearths.json",
    ] {
        s.add(name, &shipped(name)).unwrap();
    }
    assert!(s.changed().is_empty(), "{:?}", s.changed());
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let of_it = c.rows.iter().filter(|r| r.file == "hearths.json");
    let mut rows: Vec<(&str, &str)> = of_it.map(|r| (r.sort, r.id.as_str())).collect();
    rows.sort_unstable();
    let thing = |id| ("thing", id);
    assert_eq!(rows, ["open_hearth", "range", "stove"].map(thing));

    // The stove is the shipped house, and only the links of the bed tell the others from it.
    let house: Value = serde_json::from_str(&shipped("house.json")).unwrap();
    let file: Value = serde_json::from_str(&shipped("hearths.json")).unwrap();
    let house = &house["hearth_house"];
    assert_eq!(file["stove"], *house);
    for id in ["range", "open_hearth"] {
        assert_eq!(file[id]["nodes"], house["nodes"], "{id}");
        assert_eq!(file[id]["links"][2], house["links"][2], "{id}");
        // Of all rays of the bed none is sent twice.
        let links = &c.things[id].links;
        let views = links[0].par["view"] + links[1].par["view"];
        near(views, 1.0, 1e-12, id);
    }
}

#[test]
fn each_hearth_gives_its_share_of_the_fire_to_a_log_house() {
    // Share * 68.25 MJ / 10.055 MJ/K, with the shares 0.70, 0.40 and 0.30. The 68.25 MJ are what 5 kg of moist wood give.
    for (hearth, want) in [("stove", 4.75), ("range", 2.72), ("open_hearth", 2.04)] {
        let mut without = world(&log_house(hearth));
        let mut fed = world(&log_house(hearth));
        feed(&mut fed);
        for w in [&mut without, &mut fed] {
            w.run_to(30 * MINUTE).unwrap();
            is_sound(w, hearth);
        }
        assert_eq!(read(&fed, "x.bed", "kg.dry_wood"), 0.0, "{hearth}");
        let warmer = read(&fed, "x.room", "T") - read(&without, "x.room", "T");
        near(warmer, want, 0.2, hearth);
    }
}
