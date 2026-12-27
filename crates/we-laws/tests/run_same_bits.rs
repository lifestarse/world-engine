//! What changes no number must change no bit: slices, looks, saving and opening, the order of rows, keys and things, and other
//! things in the same world. One run of each case is compared with all of these, one by one and together.
//!
//! What is compared: the world as text (every store with its bits and its grains, the accounts, what each event remembers, the
//! gaps), the same once more with all nodes brought to the end, all events, and every value that the case reads.
//!
//! The bucket that tips every hundred seconds runs one day here, not its five; all other cases run their whole time.
#![allow(clippy::unwrap_used)]

mod common;

use common::case::{data, Case, Run};
use common::{first_difference, shuffled, Plan};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use we_laws::json::parse;
use we_laws::run::grains::Grains;
use we_laws::run::{Ms, World};
use we_laws::thing::Thing;

const MINUTE: Ms = 60_000;
const DAY: Ms = 86_400_000;

/// Whole numbers that look like chance, the same for the same seed (splitmix64).
struct Dice(u64);

impl Dice {
    fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Instants from 0 to the end.
    fn instants(&mut self, n: usize, end: Ms) -> Vec<Ms> {
        let all = end as u64 + 1;
        (0..n).map(|_| (self.draw() % all) as Ms).collect()
    }

    /// The ends of 300 slices, among them some of 0 ms and of 1 ms.
    fn slices(&mut self, end: Ms) -> Vec<Ms> {
        let mut out = self.instants(240, end);
        for t in self.instants(20, end) {
            out.extend([t, t, t + 1]);
        }
        out
    }
}

/// A case; with `until` only its time up to there.
fn row_of(id: &str, until: Option<Ms>) -> Value {
    let mut row = data(id);
    if let Some(until) = until {
        let at = row["read"]["at_ms"].as_array_mut().unwrap();
        at.retain(|t| t.as_f64().unwrap() < until as f64);
        at.push(json!(until));
    }
    row
}

fn case_of(row: &Value, shuffle: Option<u64>) -> Case {
    Case::of(row.clone(), shuffle).unwrap()
}

/// Fails with the first thing that differs.
fn same(what: &str, once: &Run, other: &Run) {
    assert_eq!(other.faults, Vec::<String>::new(), "{what}");
    assert_eq!(once.end_ms, other.end_ms, "{what}");
    let differs = first_difference(&once.bits, &other.bits);
    assert_eq!(differs, None, "{what}");
    let at_end = |r: &Run| r.last.save().unwrap();
    let differs = first_difference(&at_end(once), &at_end(other));
    assert_eq!(differs, None, "{what}, all nodes at the end");
    assert!(once.last.gaps().eq(other.last.gaps()), "{what}: the gaps");
    assert_eq!(once.last.account(), other.last.account(), "{what}");
    assert!(once.values == other.values, "{what}: the values");
    let mut pairs = once.events.iter().zip(&other.events);
    let first = pairs.find(|(a, b)| a != b);
    assert_eq!(first, None, "{what}: an event");
    assert_eq!(once.events.len(), other.events.len(), "{what}: events");
}

fn same_bits(id: &str, until: Option<Ms>) {
    let mut dice = Dice(id.len() as u64);
    let row = row_of(id, until);
    let case = case_of(&row, None);
    let once = case.run(&Plan::default());
    assert_eq!(once.faults, Vec::<String>::new());
    let end = once.end_ms;

    let sliced = Plan {
        slices: dice.slices(end),
        ..Plan::default()
    };
    assert_eq!(sliced.slices.len(), 300);
    same("300 slices", &once, &case.run(&sliced));

    let opened = Plan {
        opens: dice.instants(12, end),
        ..Plan::default()
    };
    same("opened 12 times", &once, &case.run(&opened));

    // Every instant that is read is looked at, and the looks of a plan go on to the end of the run.
    let mut looked = row;
    let at = looked["read"]["at_ms"].as_array_mut().unwrap();
    at.extend(dice.instants(40, end).into_iter().map(Value::from));
    let looks = Plan {
        looks: dice.instants(5, end),
        ..Plan::default()
    };
    let seen = case_of(&looked, None).run(&looks);
    same("looks near and far", &once, &seen);

    let mixed = case_of(&looked, Some(dice.draw()));
    let other = mixed.run(&Plan::default());
    same("rows and keys in another order", &once, &other);

    // Now all at once; it is opened at the very ms of some events too, and cut 1 ms after them.
    let events: Vec<Ms> = once.events.iter().map(|e| e.at_ms).collect();
    let some = events.iter().step_by(events.len() / 4 + 1);
    let mut all = Plan {
        slices: dice.slices(end),
        looks: dice.instants(5, end),
        opens: dice.instants(12, end),
        ..Plan::default()
    };
    for t in some {
        all.opens.push(*t);
        all.slices.extend([*t, t + 1]);
    }
    same("all of it together", &once, &mixed.run(&all));

    // What was opened is saved with the same bytes.
    let book = Arc::new(once.last.book().clone());
    let again = World::load(book, &once.bits).unwrap();
    assert_eq!(again.save().unwrap(), once.bits);
}

macro_rules! same_bits {
    ($($name:ident = $id:literal, $until:expr;)*) => {
        $(
            #[test]
            fn $name() {
                same_bits($id, $until);
            }
        )*
    };
}

same_bits! {
    a_shut_room = "regress.shut_room", None;
    a_leaky_room = "regress.leaky_room", None;
    a_closed_pot = "regress.closed_pot", None;
    day_and_night = "attack.day_and_night", None;
    gates = "attack.gates", None;
    a_crowd = "attack.crowd", None;
    a_tipping_bucket = "time.tipping_bucket", Some(DAY);
    sixty_rooms_and_a_bucket = "time.sixty_rooms_and_bucket", None;
    a_short_illness = "life.short_illness", None;
    a_rocket = "a.rocket", None;
    a_ship = "attack.ship", None;
    two_bodies_meet = "attack.two_bodies_meet", None;
    a_stone_from_the_sky = "five.stone", None;
    a_runner_whose_food_ends = "life.runner_food_ends", None;
    a_ball_bounces = "time.ball_bounces", None;
    a_skater = "time.skater", None;
}

// ---- several things in one world ----

/// The case with these things in place of its own, placed in this order.
fn with_things(row: &Value, things: &[(&str, &Value)]) -> Run {
    let mut row = row.clone();
    let place = things.iter().map(|(id, t)| json!({"as": id, "thing": t}));
    row["place"] = place.collect();
    // The case reads the words of its own thing, which may not be there now.
    row["expected"]["values"] = json!([]);
    let run = case_of(&row, None).run(&Plan::default());
    assert_eq!(run.faults, Vec::<String>::new());
    run
}

/// Is it the name of a node, link or store of this thing, or the key of a law that acts on it?
fn is_of(name: &str, thing: &str) -> bool {
    let rest = name.split_once('@').map_or(name, |(_, place)| place);
    let rest = rest.strip_prefix(thing);
    rest.is_some_and(|r| r.starts_with(['.', '#']))
}

/// All that a save says of one thing.
fn part_of(bits: &str, thing: &str) -> BTreeMap<String, Value> {
    let all: Value = serde_json::from_str(bits).unwrap();
    let mut out = BTreeMap::new();
    for group in ["nodes", "links", "stores", "memory"] {
        for (name, v) in all[group].as_object().unwrap() {
            if is_of(name, thing) {
                out.insert(format!("{group} {name}"), v.clone());
            }
        }
    }
    for gap in all["gaps"].as_array().unwrap() {
        if is_of(gap["at"].as_str().unwrap(), thing) {
            out.insert(format!("gap {} {}", gap["at"], gap["sort"]), gap.clone());
        }
    }
    out
}

/// The grains booked on each account of the outside and of what is under way.
fn accounts(bits: &str) -> BTreeMap<String, Grains> {
    let all: Value = serde_json::from_str(bits).unwrap();
    let stores = all["stores"].as_object().unwrap().iter();
    let accounts = stores.filter(|(name, _)| name.starts_with('~'));
    let booked = accounts.filter_map(|(name, v)| Some((name, v["booked"].as_str()?)));
    booked
        .map(|(name, grains)| (name.clone(), grains.parse().unwrap()))
        .collect()
}

/// Two things that nothing joins: each has the bits that it has alone, whichever is placed first. `node` is one of the first
/// thing's nodes.
fn apart(row: &Value, node: &str, change: impl Fn(&mut Value)) {
    let x = row["place"][0]["thing"].clone();
    let mut y = x.clone();
    change(&mut y);
    let alone = [("x", &x), ("y", &y)].map(|one| (one.0, with_things(row, &[one])));
    let both = with_things(row, &[("x", &x), ("y", &y)]);
    let turned = with_things(row, &[("y", &y), ("x", &x)]);
    same("the other one is placed first", &both, &turned);

    let mut sum: BTreeMap<String, Grains> = BTreeMap::new();
    for (id, run) in &alone {
        let own = part_of(&run.bits, id);
        assert!(own.len() > 3, "{own:?}");
        assert_eq!(own, part_of(&both.bits, id), "{id}");
        let events = both.events.iter().filter(|e| is_of(&e.node, id));
        assert!(run.events.iter().eq(events), "the events of {id}");
        for (name, grains) in accounts(&run.bits) {
            let all = sum.entry(name).or_default();
            *all = all.plus(grains).unwrap();
        }
    }
    assert_eq!(accounts(&both.bits), sum);
    // They do go at their own paces.
    let pace = |id: &str| {
        let own = part_of(&both.bits, id);
        own[&format!("nodes {id}.{node}")]["pace"].clone()
    };
    assert_ne!(pace("x"), pace("y"));
}

#[test]
fn two_rooms_with_a_fire_do_not_feel_each_other() {
    let row = row_of("regress.leaky_room", None);
    apart(&row, "bed", |y| {
        y["nodes"]["bed"]["stuff"]["dry_wood"] = json!("4 kg");
    });
}

#[test]
fn two_buckets_do_not_feel_each_other() {
    let row = row_of("time.tipping_bucket", Some(600 * MINUTE));
    apart(&row, "bucket", |y| {
        y["links"][0]["par"]["tap"] = json!("0.017 kg s^-1");
    });
}

#[test]
fn the_order_of_the_keys_of_a_thing_changes_no_bit() {
    let row = row_of("regress.leaky_room", Some(20 * MINUTE));
    let once = case_of(&row, None).run(&Plan::default());
    let book = Arc::new(once.last.book().clone());
    let thing = &row["place"][0]["thing"];
    let mut texts = vec![thing.to_string()];
    for seed in 1..=3 {
        let text = shuffled(thing, seed);
        assert!(!texts.contains(&text));
        let thing = Thing::read(&book, "x", &parse("x", &text).unwrap()).unwrap();
        let mut w = World::new(Arc::clone(&book), World::TOLERANCE).unwrap();
        w.place("x", &thing).unwrap();
        w.run_to(once.end_ms).unwrap();
        assert_eq!(first_difference(&once.bits, &w.save().unwrap()), None);
        assert_eq!(once.events, w.events());
        texts.push(text);
    }
}
