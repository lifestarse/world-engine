//! What changes no number must change no bit: slices, looks, saving and opening, the order of rows, keys and things, and other
//! things in the same world. One run of each case is compared with all of these, one by one and together.
//!
//! What is compared: the world as text (every store with its bits and its grains, the accounts, what each event remembers, the
//! gaps, what is under way), the same once more with all nodes brought to the end, all events, every value that the case reads, and what is
//! felt at a distance where the case asks for it.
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
use we_laws::run::{Event, Ms, World};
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
        if let Some(looks) = row["read"]["signals"].as_array_mut() {
            looks.retain(|s| s["at_ms"].as_f64().unwrap() < until as f64);
        }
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
    assert!(once.seen == other.seen, "{what}: what is felt far away");
    let mut pairs = once.events.iter().zip(&other.events);
    let first = pairs.find(|(a, b)| a != b);
    assert_eq!(first, None, "{what}: an event");
    assert_eq!(once.events.len(), other.events.len(), "{what}: events");
}

fn same_bits(id: &str, until: Option<Ms>) {
    same_bits_of(row_of(id, until), Dice(id.len() as u64));
}

fn same_bits_of(row: Value, mut dice: Dice) {
    let case = case_of(&row, None);
    let once = case.run(&Plan::default());
    assert_eq!(once.faults, Vec::<String>::new());
    let books = once.last.books().unwrap();
    assert!(books.is_zero(), "{books:?}");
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
    a_dam_breaks = "five.dam", None;
    a_cart = "attack.cart", None;
    a_balloon = "a.balloon", None;
    a_camp_fire = "five.camp_fire", None;
    a_charge = "five.charge", None;
    a_clock_that_strikes = "attack.clock", None;
    a_jar_that_feels_a_quake = "attack.quake_jar", None;
    who_walks_to_a_fire = "attack.walk_to_fire", None;
    two_who_are_warmed_by_a_fire = "attack.warming", None;
    a_bell = "derived.bell", None;
    a_scent_in_the_wind = "derived.wind", None;
    a_scent_without_wind = "life.scent_still", None;
    a_ring_that_sends_on = "people.relay_mirror", None;
}

/// Everything that moves at once: three carts in a row; the first is pulled, grips the second, pours sand into it and draws its arms in until its store
/// is short; the second pours into the third and lifts what it pours. Every 7 s some sand is thrown back.
fn carts() -> Value {
    let book = json!({
        "world": {"T_air": "300 K", "g": "9.8 m s^-2"},
        "motions": {"x": {"speed": "vx", "inertia": "m"}, "turned": {"speed": "spin", "inertia": "I"}},
        "with_mass": [{"store": "height", "energy": "w.g*(a.z-b.z)"}],
        "fields": ["height"],
        "words": {
            "x": ["m", "place"], "vx": ["m s^-1", "speed"], "z": ["m", "height"],
            "turned": ["1", "how far it has turned"], "spin": ["s^-1", "how fast it turns"],
            "I": ["kg m^2", "what resists turning"], "slim": ["kg m^2 s^-1", "how fast it draws in"],
            "held": ["J", "what is stored"], "pull": ["N", "a steady force"],
            "grip": ["kg s^-1", "force for each m/s"], "pump": ["kg s^-1", "what is poured"], "lot": ["kg", "what is thrown"]
        },
        "kinds": {
            "ore": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}, "sand": {"of": {"e": 1}, "c_p": "800 J kg^-1 K^-1"}
        },
        "reactions": [],
        "laws": [
            {"id": "pulls", "on": ["a"], "do": [{"push": "a.pull", "by": "a.held"}]},
            {"id": "grips", "on": ["a", "b"], "do": [{"push": "-l.grip*(a.vx-b.vx)", "to": "b", "against": "b"}]},
            {"id": "pours", "on": ["a", "b"], "do": [
                {"move": "l.pump", "of": "sand", "from": "a", "to": "b", "by": "a.held"}
            ]},
            {"id": "draws", "on": ["a"], "do": [{"state": "a.I", "by": "-a.slim*a.I/(1 kg m^2)", "pays": "a.held"}]},
            {"id": "throws", "on": ["a", "b"], "every": "7 s", "at": "7 s", "do": [
                {"move": "l.lot", "of": "sand", "from": "b", "to": "a", "by": "b.held"}
            ]}
        ]
    });
    let thing = json!({
        "nodes": {
            "p": {
                "stuff": {"ore": "10 kg", "sand": "5 kg"}, "energy": {"held": "900 J"}, "T": "350 K",
                "par": {"z": "0 m", "pull": "8 N", "slim": "0.05 kg m^2 s^-1"},
                "state": {"vx": "2 m s^-1", "I": "3 kg m^2", "spin": "1.5 s^-1"}
            },
            "q": {
                "stuff": {"ore": "7 kg", "sand": "2 kg"}, "energy": {"held": "400 J"},
                "par": {"z": "0.5 m"}, "state": {"vx": "-1 m s^-1"}
            },
            "r": {
                "stuff": {"ore": "4 kg"}, "energy": {"held": "50 J"},
                "par": {"z": "1.5 m"}, "state": {"vx": "0.3 m s^-1"}
            }
        },
        "links": [
            {"a": "p", "b": "q", "par": {"grip": "1.7 kg s^-1", "pump": "0.03 kg s^-1", "lot": "0.1 kg"}},
            {"a": "q", "b": "r", "par": {"grip": "0.9 kg s^-1", "pump": "0.05 kg s^-1"}}
        ]
    });
    let mut values = Vec::new();
    for at in [5000, 20_000, 40_000] {
        for (node, word, unit) in [
            ("x.p", "vx", "m s^-1"),
            ("x.p", "I", "kg m^2"),
            ("x.p", "held", "J"),
            ("x.q", "x", "m"),
            ("x.r", "T", "K"),
        ] {
            values.push(json!({"at_ms": at, "node": node, "word": word, "unit": unit}));
        }
    }
    json!({
        "id": "carts", "book": book, "place": [{"as": "x", "thing": thing}],
        "read": {"at_ms": [5000, 20_000, 40_000]}, "expected": {"values": values}
    })
}

#[test]
fn carts_that_pull_grip_pour_and_turn() {
    let row = carts();
    let once = case_of(&row, None).run(&Plan::default());
    // Each of the laws does something.
    let value = |at: Ms, node: &str, word: &str| {
        once.values[&(at, node.to_string(), word.to_string())].unwrap()
    };
    let (first, last) = (value(5000, "x.p", "I"), value(40_000, "x.p", "I"));
    assert!(last < first && first < 3.0, "{first} and {last} kg m^2");
    assert!(value(40_000, "x.p", "held") < 900.0);
    let thrown = once.events.iter().filter(|e| e.law == "throws" && e.done);
    assert_eq!(thrown.count(), 5);
    same_bits_of(row, Dice(5));
}

/// Signals: a sound that fades and comes and goes with a clock, calls into it, who sends on what he hears, and a walker who hears that.
fn choir() -> Value {
    let book = json!({
        "world": {"T_air": "300 K"},
        "cycles": {"round": "100 s"},
        "motions": {},
        "words": {
            "x": ["m", "east"], "y": ["m", "north"], "z": ["m", "up"], "vx": ["m s^-1", "how fast it goes east"],
            "loud": ["1", "how loud it is all the time"], "tone": ["1", "how loud a call is"],
            "gain": ["1", "how much louder it is sent on"], "up": ["s^-1", "share that goes in a second"],
            "hits": ["1", "how often a call was heard"], "ends": ["1", "how often a ring was heard"]
        },
        "carriers": {
            "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v*(30 m/(r+1 m))"}},
            "ring": {"sends": {"v": "1"}, "speed": "7 m s^-1"}
        },
        "laws": [
            {"id": "fades", "on": ["a"], "do": [{"state": "a.loud", "by": "-a.up*a.loud"}]},
            {"id": "sounds", "on": ["a"], "when": "a.loud>0.3 and sin(2*pi*w.round)>-0.5", "do": [
                {"send": "hum", "with": {"v": "a.loud*(2+sin(2*pi*w.round))"}}
            ]},
            {"id": "calls", "on": ["a"], "every": "7 s", "at": "3 s", "do": [{"send": "hum", "with": {"v": "a.tone"}}]},
            {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>4", "do": [{"state": "a.hits", "by": "1"}]},
            {"id": "relays", "on": ["a"], "do": [{"send": "ring", "with": {"v": "a.gets.hum.near*a.gain"}}]},
            {"id": "answers", "on": ["a"], "event": true, "when": "a.gets.ring.v>1", "do": [{"state": "a.ends", "by": "1"}]},
            {"id": "walks", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]}
        ]
    });
    let thing = json!({"nodes": {
        "p": {
            "par": {"x": "0 m", "y": "0 m", "z": "0 m", "up": "0.02 s^-1", "tone": "5"},
            "state": {"loud": "1"}
        },
        "q": {"par": {"x": "34 m", "y": "0 m", "z": "0 m", "gain": "3"}, "state": {"hits": "0"}},
        "r": {"par": {"y": "3 m", "z": "0 m", "vx": "0.7 m s^-1"}, "state": {"x": "20 m", "ends": "0"}}
    }});
    let at_ms = [6399, 6400, 50_000, 120_000];
    let mut values = Vec::new();
    for at in at_ms {
        for (node, word, unit) in [
            ("x.p", "loud", "1"),
            ("x.q", "hits", "1"),
            ("x.q", "gets.hum.near", "1"),
            ("x.r", "gets.ring.v", "1"),
            ("x.r", "x", "m"),
        ] {
            values.push(json!({"at_ms": at, "node": node, "word": word, "unit": unit}));
        }
    }
    json!({
        "id": "choir", "book": book, "place": [{"as": "x", "thing": thing}],
        "read": {"at_ms": at_ms}, "expected": {"values": values}
    })
}

#[test]
fn who_sounds_calls_and_sends_on_what_he_hears() {
    let row = choir();
    let once = case_of(&row, None).run(&Plan::default());
    let times = |law: &str| -> Vec<Ms> {
        let all = once.events.iter().filter(|e| e.law == law && e.done);
        all.map(|e| e.at_ms).collect()
    };
    assert_eq!(times("calls").len(), 17);
    // 34 m at 10 m/s are 3.4 s; the sound that lasts is never so loud alone.
    assert_eq!(times("hears").first(), Some(&6400));
    assert!(!times("answers").is_empty());
    same_bits_of(row, Dice(9));
}

/// It is saved and opened while a signal is on its way, 1 ms before that comes, and at the very ms. It comes once, and not a ms later.
#[test]
fn what_is_under_way_when_it_is_opened_comes_at_its_ms() {
    for (id, on_the_way, law, comes) in [
        ("attack.clock", 500, "hears", 1000),
        ("derived.bell", 1020, "hears", 1050),
        ("attack.quake_jar", 20_000, "ball.drops", 34_334),
        ("derived.wind", 40_000, "takes.fright", 66_667),
        ("life.scent_still", 20_000, "smells", 33_334),
    ] {
        for at in [on_the_way, comes - 1] {
            let there = case_of(&row_of(id, Some(at)), None).run(&Plan::default());
            assert_eq!(there.end_ms, at, "{id}");
            let saved: Value = serde_json::from_str(&there.bits).unwrap();
            let way = saved["signals"]["way"].as_array().unwrap();
            assert!(!way.is_empty(), "{id}: nothing is on its way at {at} ms");
        }
        let case = case_of(&row_of(id, None), None);
        let once = case.run(&Plan::default());
        let first = once.events.iter().find(|e| e.law == law && e.done);
        assert_eq!(first.map(|e| e.at_ms), Some(comes), "{id}");
        let one = |opens: Vec<Ms>| Plan {
            opens,
            ..Plan::default()
        };
        for at in [on_the_way, comes - 1, comes] {
            let opened = case.run(&one(vec![at]));
            same(&format!("{id} opened at {at} ms"), &once, &opened);
        }
        let often = case.run(&one(vec![on_the_way, on_the_way + 1, comes - 1, comes]));
        same(&format!("{id} opened four times"), &once, &often);
    }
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

/// The thing with its links in the opposite order. Links are named by their place in the list.
fn links_turned(thing: &Value) -> Value {
    let mut turned = thing.clone();
    turned["links"].as_array_mut().unwrap().reverse();
    turned
}

/// A save of a world with [`links_turned`], with the names that the links have in the other one. There are at most ten of them.
fn with_old_names(bits: &str, links: usize) -> String {
    assert!((1..=10).contains(&links));
    let mut text = bits.to_string();
    for i in 0..links {
        text = text.replace(&format!("x#{i}"), &format!("x%{}", links - 1 - i));
    }
    text.replace("x%", "x#")
}

/// Nodes, their keys and the links in another order.
fn order_of_parts(row: &Value) {
    let once = case_of(row, None).run(&Plan::default());
    assert_eq!(once.faults, Vec::<String>::new());
    let book = Arc::new(once.last.book().clone());
    let thing = &row["place"][0]["thing"];
    let links = thing["links"].as_array().unwrap().len();
    let turned = links_turned(thing);
    for seed in 1..=2 {
        let text = shuffled(&turned, seed);
        let other = Thing::read(&book, "x", &parse("x", &text).unwrap()).unwrap();
        let mut w = World::new(Arc::clone(&book), World::TOLERANCE).unwrap();
        w.place("x", &other).unwrap();
        w.run_to(once.end_ms).unwrap();
        assert!(w.books().unwrap().is_zero());
        // The names stand in another order in the text now, so the texts are compared as JSON.
        let read = |t: &str| serde_json::from_str::<Value>(t).unwrap();
        let bits = with_old_names(&w.save().unwrap(), links);
        assert!(
            read(&once.bits) == read(&bits),
            "{:?}",
            first_difference(&once.bits, &bits)
        );
        let told = |all: &[Event]| -> Vec<(Ms, String, String, bool)> {
            let all = all.iter();
            all.map(|e| (e.at_ms, e.law.clone(), e.node.clone(), e.done))
                .collect()
        };
        assert_eq!(told(&once.events), told(w.events()));
    }
}

#[test]
fn the_order_of_nodes_and_links_changes_no_bit_of_motion() {
    order_of_parts(&carts());
    for id in ["five.dam", "five.stone", "a.rocket"] {
        order_of_parts(&row_of(id, None));
    }
}
