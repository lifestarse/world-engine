//! Attacks on the running world: random small books, stores that are nearly empty, amounts that no ledger holds, conditions that
//! flicker, and what this build must refuse by name. What the cases of the prototype cover already is in `run_cases.rs`.
//!
//! The numbers were worked out by hand. The same rows were run with the prototype kernel.py, which agrees where nothing else is said.
#![allow(clippy::unwrap_used)]

#[path = "../common/mod.rs"]
mod common;

use common::case::{Case, Run};
use common::Plan;
use proptest::prelude::*;
use serde_json::{json, Value};
use std::sync::Arc;
use we_laws::run::{Ms, Why, World};
use we_laws::thing::Thing;
use we_laws::{check, Book, LawsError, Quantity, Sources};

const MINUTE: Ms = 60_000;

/// The book of the small worlds here, with these laws.
fn book_with(laws: Value, reactions: Value) -> Value {
    json!({
        "world": {"T_air": "300 K", "c": "299792458 m s^-1", "g": "9.8 m s^-2"},
        "motions": {"x": {"speed": "vx", "inertia": "m"}},
        "with_mass": [{"store": "height", "energy": "w.g*(a.z-b.z)"}],
        "fields": ["height"],
        "words": {
            "x": ["m", "place along x"],
            "vx": ["m s^-1", "speed along x"],
            "z": ["m", "height"],
            "mark": ["1", "for the tests"],
            "other": ["1", "for the tests"],
            "last": ["1", "for the tests"],
            "damp": ["1", "how wet it is"],
            "up": ["s^-1", "how fast a mark rises"],
            "lead": ["W K^-1", "heat that passes for each degree"],
            "loose": ["s^-1", "share that trickles in a second"],
            "gate": ["1", "share that is spilled"],
            "pump": ["kg s^-1", "what is pumped"],
            "full": ["kg", "from here on nothing more is pumped"],
            "many": ["kg", "from here on it spills"],
            "lot": ["kg", "what is paid on a date"],
            "limit": ["K", "from here on it burns"],
            "k": ["s^-1", "share that goes in a second"],
            "held": ["J", "what is stored"],
            "drain": ["W", "what is drawn out"]
        },
        "kinds": {
            "ore": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "sand": {"of": {"e": 1}, "c_p": "800 J kg^-1 K^-1"},
            "ash": {"of": {"e": 1}, "h": "-2e5 J kg^-1", "c_p": "700 J kg^-1 K^-1"},
            "smoke": {"of": {"e": 1}, "h": "1e4 J kg^-1", "c_p": "1100 J kg^-1 K^-1"},
            "bulk": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1", "notice": "1 kg"},
            "money": {"unit": "coin", "of": {"coin": 1}}
        },
        "carriers": {"hum": {"sends": {"v": "m s^-1"}, "speed": "w.c"}},
        "reactions": reactions,
        "laws": laws
    })
}

fn checked(book: &Value, thing: &Value) -> (Arc<Book>, Thing) {
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &json!({ "t": thing }).to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    (Arc::new(c.book.unwrap()), c.things["t"].clone())
}

/// A world with the thing `t` in it.
fn world_of(book: &Value, thing: &Value) -> World {
    let (book, thing) = checked(book, thing);
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("t", &thing).unwrap();
    w
}

fn world(laws: Value, thing: &Value) -> World {
    world_of(&book_with(laws, json!([])), thing)
}

/// A thing with the one node `a`.
fn one(node: Value) -> Value {
    json!({"nodes": {"a": node}})
}

fn value(w: &World, node: &str, word: &str) -> f64 {
    let q = w.get(node, word).unwrap();
    q.unwrap_or_else(|| panic!("{node} {word} has no value"))
        .value
}

fn near(got: f64, want: f64, off: f64) {
    assert!(
        (got - want).abs() <= off,
        "{got:e} is not {want:e} +- {off:e}"
    );
}

fn closes(w: &World) {
    let off = w.books().unwrap();
    assert!(off.is_zero(), "{off:?}");
}

fn events(w: &World) -> Vec<(Ms, &str, bool)> {
    let all = w.events().iter();
    all.map(|e| (e.at_ms, e.law.as_str(), e.done)).collect()
}

fn gaps(w: &World) -> Vec<String> {
    let all = w.gaps();
    all.map(|g| format!("{} {}: {}", g.note.at, g.note.sort, g.note.text))
        .collect()
}

/// The kinds and the stores with the lower limit 0 that hold less than 0 grains.
fn below_zero(w: &World) -> Vec<String> {
    let all: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    let mut out = Vec::new();
    for (name, row) in all["stores"].as_object().unwrap() {
        let limited = row["sort"] == "kind" || row["lo"] == "0000000000000000";
        let grains = row["grains"].as_str();
        if limited && grains.is_some_and(|g| g.starts_with('-')) {
            out.push(format!("{name}: {row}"));
        }
    }
    out
}

// ---- random small books ----

/// Every sort of row that this part has: flows that hover, run dry and fade, a reaction, dates, an event, and a way outside.
fn some_laws() -> Vec<Value> {
    let sand = |amount: &str| json!({"move": amount, "of": "sand", "from": "a", "to": "b"});
    let counts = json!({"state": "a.mark", "by": "1"});
    vec![
        json!({"id": "burns", "on": ["a", "r"], "when": "a.T>a.limit", "do": [{"turn": "a.k*left"}]}),
        json!({"id": "draws", "on": ["a"], "do": [{"energy": "a.drain", "from": "a.held", "to": "a"}]}),
        json!({"id": "leaks", "on": ["a", "b"], "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]}),
        json!({"id": "pays", "on": ["a", "b"], "every": "7 s", "at": "3 s", "do": [sand("l.lot"), counts.clone()]}),
        json!({"id": "pumps", "on": ["a", "b"], "when": "b.kg.sand<l.full", "do": [sand("l.pump")]}),
        json!({"id": "spills", "on": ["a", "b"], "event": true, "when": "a.kg.sand>a.many",
               "do": [sand("l.gate*a.kg.sand"), counts]}),
        json!({"id": "trickles", "on": ["a", "b"], "when": "a.T>b.T", "do": [sand("l.loose*a.kg.sand")]}),
        json!({"id": "vents", "on": ["a"], "outside": "the wind takes it", "when": "a.kg.smoke>0.01 kg",
               "do": [{"move": "a.k*a.kg.smoke", "of": "smoke", "from": "a", "to": "w"}]}),
    ]
}

fn some_node() -> impl Strategy<Value = Value> {
    let sand = prop_oneof![1 => Just(0.0), 2 => 1e-6..10.0_f64];
    // Without ore and sand a node is empty until something comes.
    let ore = prop_oneof![1 => Just(0.0), 4 => 0.1..5.0_f64];
    let held = prop_oneof![Just(0.0), 1.0..1e5_f64];
    let own = (200.0..900.0_f64, 1e-3..0.5_f64, 0.0..5e3_f64, 0.5..8.0_f64);
    (sand, ore, 200.0..900.0_f64, held, own).prop_map(|(sand, ore, t, held, own)| {
        let (limit, k, drain, many) = own;
        let mut node = json!({
            "stuff": {"sand": format!("{sand} kg"), "ore": format!("{ore} kg")},
            "energy": {"held": format!("{held} J")},
            "state": {"mark": "0"},
            "par": {
                "limit": format!("{limit} K"), "k": format!("{k} s^-1"),
                "drain": format!("{drain} W"), "many": format!("{many} kg")
            }
        });
        // Something empty has no temperature to give.
        if sand > 0.0 || ore > 0.0 {
            node["T"] = json!(format!("{t} K"));
        }
        node
    })
}

/// The numbers of a link, or none: then it is not there.
fn some_link() -> impl Strategy<Value = Option<Value>> {
    let flows = (0.0..500.0_f64, 0.0..1.0_f64, 0.0..1.0_f64);
    let amounts = (0.0..1.0_f64, 0.0..5.0_f64, 0.0..3.0_f64);
    let par = (flows, amounts).prop_map(|((lead, loose, gate), (pump, full, lot))| {
        json!({
            "lead": format!("{lead} W K^-1"), "loose": format!("{loose} s^-1"), "gate": format!("{gate}"),
            "pump": format!("{pump} kg s^-1"), "full": format!("{full} kg"), "lot": format!("{lot} kg")
        })
    });
    prop::option::weighted(0.7, par)
}

/// Matter goes one way only, from the first nodes to the last ones, so that no event can start itself again for ever.
const ENDS: [(&str, &str); 6] = [
    ("n0", "n1"),
    ("n1", "n2"),
    ("n2", "n3"),
    ("n0", "n2"),
    ("n1", "o"),
    ("n3", "o"),
];

fn some_thing() -> impl Strategy<Value = Value> {
    let nodes = prop::collection::vec(some_node(), 4);
    let links = prop::collection::vec(some_link(), ENDS.len());
    (nodes, links).prop_map(|(nodes, links)| {
        let mut thing = json!({
            "nodes": {"o": {"outside": true, "stuff": {"ore": "1e6 kg", "sand": "1e6 kg"}}}
        });
        for (i, node) in nodes.into_iter().enumerate() {
            thing["nodes"][format!("n{i}")] = node;
        }
        let links = ENDS.iter().zip(links);
        let links = links.filter_map(|((a, b), par)| Some(json!({"a": a, "b": b, "par": par?})));
        thing["links"] = links.collect();
        thing
    })
}

fn some_book() -> impl Strategy<Value = Value> {
    let all = some_laws();
    let most = all.len();
    prop::sample::subsequence(all, 1..=most).prop_map(|laws| {
        let burns = laws.iter().any(|l| l["id"] == "burns");
        let reactions = match burns {
            true => json!([{
                "id": "slow fire", "by": ["burns"], "turn": {"sand": -1, "ash": 0.7, "smoke": 0.3}
            }]),
            false => json!([]),
        };
        book_with(Value::Array(laws), reactions)
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// At most 40 s of each world.
    #[test]
    fn random_books_close_and_no_store_falls_below_0(
        book in some_book(),
        thing in some_thing(),
        waits in prop::collection::vec(0..5000_i64, 1..=8),
    ) {
        let mut w = world_of(&book, &thing);
        let mut whole = w.clone();
        let mut at = 0;
        for wait in waits {
            at += wait;
            w.run_to(at).unwrap();
            let seen = w.look(at).unwrap();
            for w in [&w, &seen] {
                let off = w.books().unwrap();
                prop_assert!(off.is_zero(), "at {} ms: {:?}", at, off);
                prop_assert_eq!(below_zero(w), Vec::<String>::new(), "at {} ms", at);
            }
            for node in ["t.n0", "t.n1", "t.n2", "t.n3"] {
                if let Some(t) = seen.get(node, "T").unwrap() {
                    prop_assert!(t.value > 0.0, "at {} ms {} has {} K", at, node, t.value);
                }
            }
        }
        whole.run_to(at).unwrap();
        prop_assert_eq!(whole.save().unwrap(), w.save().unwrap());
        prop_assert_eq!(whole.events(), w.events());
    }
}

// ---- a fire in a shut room ----

fn case(id: &str) -> Run {
    let run = Case::load(id).unwrap().run(&Plan::default());
    assert_eq!(run.faults, Vec::<String>::new());
    run
}

#[test]
fn a_fire_in_a_shut_room_dies_and_with_a_leak_it_hovers() {
    let (shut, leaky) = (case("regress.shut_room"), case("regress.leaky_room"));
    let read = |run: &Run, minutes: Ms, node: &str, word: &str| {
        run.values[&(minutes * MINUTE, node.to_string(), word.to_string())].unwrap()
    };
    let wood = |run: &Run, minutes| read(run, minutes, "x.bed", "kg.dry_wood");
    let air = |run: &Run, minutes| read(run, minutes, "x.here", "kg.oxygen");

    // Shut: after 20 minutes nothing burns any more, with most of the wood and of the oxygen still there.
    for minutes in [40, 80] {
        near(wood(&shut, minutes), wood(&shut, 20), 1e-9);
        near(air(&shut, minutes), air(&shut, 20), 1e-9);
    }
    assert!(wood(&shut, 80) > 3.0 && air(&shut, 80) > 2.5);
    // A leak: it goes out too, but fresh air comes in, and later it burns on.
    near(wood(&leaky, 40), wood(&leaky, 20), 1e-9);
    assert!(air(&leaky, 40) > air(&leaky, 20) + 0.1);
    assert!(wood(&leaky, 80) < wood(&leaky, 40) - 0.1);
    // At the limit it burns only in part and still says its whole power. That is told once.
    for run in [&shut, &leaky] {
        let unpaid = run.last.gaps().filter(|g| g.note.sort == "unpaid");
        let unpaid: Vec<(&str, &str)> = unpaid
            .map(|g| (g.note.at.as_str(), g.note.text.as_str()))
            .collect();
        let [(at, text)] = unpaid[..] else {
            panic!("{unpaid:?}");
        };
        assert!(at.starts_with("burn@"), "{at}");
        let want = "says more than it sends: it acts only in part, near a threshold, an empty store or 0 K";
        assert_eq!(text, want);
    }

    // From then on it takes the oxygen just as fast as it comes, at the limit of its air, and in few steps.
    let mut w = leaky.last;
    let share = |w: &World| value(w, "x.here", "kg.oxygen") / value(w, "x.here", "gaskg");
    let (first, before) = (share(&w), wood_left(&w));
    for minutes in 81..=100 {
        w.run_to(minutes * MINUTE).unwrap();
        near(share(&w), first, 1e-3);
        closes(&w);
    }
    assert!(wood_left(&w) < before - 0.05);
    assert!(w.work().0 < 1000, "{} steps", w.work().0);
}

fn wood_left(w: &World) -> f64 {
    value(w, "x.bed", "kg.dry_wood")
}

// ---- nearly nothing ----

#[test]
fn a_store_with_a_billionth_of_a_thousandth_of_its_scale_runs_dry() {
    // What matters of this kind is 1 kg, and 1e-12 kg of it is there.
    let pumps = json!([{"id": "pumps", "on": ["a", "b"], "do": [
        {"move": "l.pump", "of": "bulk", "from": "a", "to": "b"}
    ]}]);
    let thing = json!({
        "nodes": {"a": {"stuff": {"bulk": "1e-12 kg"}, "T": "350 K"}, "b": {"stuff": {"ore": "1 kg"}}},
        "links": [{"a": "a", "b": "b", "par": {"pump": "0.1 kg s^-1"}}]
    });
    let mut w = world(pumps, &thing);
    let all = value(&w, "t.a", "kg.bulk");
    assert!(all > 0.0);
    for at in [1, 10, 100, 1000, 10_000, 60_000] {
        w.run_to(at).unwrap();
        assert_eq!(below_zero(&w), Vec::<String>::new());
        closes(&w);
    }
    assert_eq!(value(&w, "t.a", "kg.bulk"), 0.0);
    assert_eq!(value(&w, "t.b", "kg.bulk"), all);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    assert!(w.work().0 < 100, "{} steps", w.work().0);

    // Energy: 1e-12 J where 1 J matters.
    let draws = json!([{"id": "draws", "on": ["a"], "do": [{"energy": "a.drain", "from": "a.held", "to": "a"}]}]);
    let node =
        json!({"stuff": {"ore": "1 kg"}, "energy": {"held": "1e-12 J"}, "par": {"drain": "1 W"}});
    let mut w = world(draws, &one(node));
    let mut before = value(&w, "t.a", "held");
    for at in [1, 10, 100, 1000, 10_000, 60_000] {
        w.run_to(at).unwrap();
        let left = value(&w, "t.a", "held");
        assert!((0.0..=before).contains(&left), "{left:e} after {before:e}");
        before = left;
        closes(&w);
    }
    assert!(before < 1e-15, "{before:e}");
    assert!(w.work().0 < 100, "{} steps", w.work().0);
}

/// Here the prototype is wrong: it leaves -2.9 J in the empty tank, and what comes into it later can then be colder than 0 K.
#[test]
fn a_tank_that_ran_dry_owes_no_heat() {
    let laws = json!([
        {"id": "leaks", "on": ["a", "b"], "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]},
        {"id": "pumps", "on": ["a", "b"], "do": [{"move": "l.pump", "of": "ore", "from": "a", "to": "b"}]}
    ]);
    let thing = json!({
        "nodes": {
            "a": {"stuff": {"ore": "1 kg"}, "T": "600 K"},
            "b": {"stuff": {"ore": "5 kg"}, "T": "300 K"}
        },
        "links": [{"a": "a", "b": "b", "par": {"pump": "0.1 kg s^-1", "lead": "20 W K^-1"}}]
    });
    let mut w = world(laws, &thing);
    w.run_to(MINUTE).unwrap();
    assert_eq!(value(&w, "t.a", "kg.ore"), 0.0);
    assert_eq!(w.get("t.a", "T").unwrap(), None);
    // 6 kg with the heat of 1 kg at 600 K and 5 kg at 300 K.
    near(value(&w, "t.b", "T"), 350.0, 1e-3);
    assert_eq!(value(&w, "t.a", "heat"), 0.0);
    closes(&w);

    // So what comes into it later has its own temperature, that of the air.
    let more = Quantity::parse(&w.book().units, "1e-3 kg").unwrap();
    w.give("t.a", "ore", &more).unwrap();
    w.check_kept().unwrap();
    near(value(&w, "t.a", "T"), 300.0, 1e-6);
    w.run_to(2 * MINUTE).unwrap();
    assert_eq!(value(&w, "t.a", "heat"), 0.0);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);
}

// ---- more than the ledger holds ----

fn is_ledger(e: &LawsError) -> bool {
    matches!(e, LawsError::Ledger { .. })
}

#[test]
fn too_much_for_the_ledger_changes_nothing() {
    let grows = json!({"id": "grows", "on": ["a"], "do": [{"state": "a.mark", "by": "a.up"}]});
    let bursts = json!({
        "id": "bursts", "on": ["a"], "event": true, "outside": "for the test", "when": "a.mark>1",
        "do": [{"energy": "1e39 J", "from": "w", "to": "a"}, {"state": "a.other", "by": "1"}]
    });
    let node = |mark: &str| {
        one(json!({
            "stuff": {"ore": "1 kg"}, "state": {"mark": mark, "other": "0"}, "par": {"up": "0.1 s^-1"}
        }))
    };

    // Due at once: not one bit is changed.
    let mut w = world(json!([grows, bursts]), &node("2"));
    let text = w.save().unwrap();
    for _ in 0..2 {
        assert!(is_ledger(&w.run_to(1000).unwrap_err()));
        assert_eq!(w.save().unwrap(), text);
        assert!(w.events().is_empty());
    }

    // Due after 10 s: the world stands there, where the last good step left it.
    let mut w = world(json!([grows, bursts]), &node("0"));
    w.run_to(5000).unwrap();
    let first = w.run_to(20_000).unwrap_err();
    assert!(is_ledger(&first), "{first}");
    assert!((9_990..=10_010).contains(&w.now_ms()), "{}", w.now_ms());
    near(value(&w, "t.a", "mark"), 1.0, 1e-3);
    assert_eq!(value(&w, "t.a", "other"), 0.0);
    near(value(&w, "t.a", "T"), 300.0, 1e-9);
    assert!(w.events().is_empty());
    closes(&w);
    let text = w.save().unwrap();
    assert_eq!(w.run_to(20_000).unwrap_err(), first);
    assert_eq!(w.save().unwrap(), text);
    let mut again = World::load(Arc::new(w.book().clone()), &text).unwrap();
    assert_eq!(again.run_to(20_000).unwrap_err(), first);
}

#[test]
fn a_flood_of_energy_ends_at_the_ledger_and_not_beyond() {
    let floods = json!([{"id": "floods", "on": ["a"], "outside": "for the test", "do": [
        {"energy": "1e37 W", "from": "w", "to": "a"}
    ]}]);
    let mut w = world(floods, &one(json!({"stuff": {"ore": "1 kg"}})));
    // 2^127 J are reached after 17,014.1 ms. A step that would end beyond is cut, so the world comes to the last ms that fits.
    let e = w.run_to(20_000).unwrap_err();
    assert!(is_ledger(&e), "{e}");
    assert_eq!(w.now_ms(), 17_014);
    let heat = 1e34 * w.now_ms() as f64;
    near(value(&w, "t.a", "heat"), heat, 1e-9 * heat);
    closes(&w);
    let text = w.save().unwrap();
    assert!(World::load(Arc::new(w.book().clone()), &text).is_ok());
}

#[test]
fn what_is_given_must_fit_with_what_is_there() {
    let rests = json!([{"id": "rests", "on": ["a"], "when": "a.damp>0", "do": [{"state": "a.mark", "by": "1 s^-1"}]}]);
    let mut w = world(rests, &one(json!({"stuff": {"ore": "1 kg"}})));
    let much = Quantity::parse(&w.book().units, "1e38 J").unwrap();
    w.give("t.a", "H", &much).unwrap();
    closes(&w);
    let text = w.save().unwrap();
    let e = w.give("t.a", "H", &much).unwrap_err();
    assert!(is_ledger(&e), "{e}");
    assert_eq!(w.save().unwrap(), text);
}

// ---- conditions that flicker ----

#[test]
fn two_events_that_undo_each_other_happen_once_in_each_ms() {
    let laws = json!([
        {"id": "down", "on": ["a"], "event": true, "when": "a.mark>=1", "do": [
            {"state": "a.mark", "by": "-1"}, {"state": "a.other", "by": "1"}
        ]},
        {"id": "up", "on": ["a"], "event": true, "when": "a.mark<=0", "do": [{"state": "a.mark", "by": "1"}]}
    ]);
    // (The prototype forgets to arm an event whose condition ended by another event; there all is over after the first ms.)
    let mut w = world(laws, &one(json!({"state": {"mark": "0", "other": "0"}})));
    let mut sliced = w.clone();
    w.run_to(100).unwrap();
    let want: Vec<(Ms, &str, bool)> = (0..=100)
        .flat_map(|ms| [(ms, "up", true), (ms, "down", true)])
        .collect();
    assert_eq!(events(&w), want);
    assert_eq!(
        (value(&w, "t.a", "mark"), value(&w, "t.a", "other")),
        (0.0, 101.0)
    );
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));

    // Opened in every third ms: it remembers what has happened in this one.
    let mut count = 0;
    for ms in 0..=100 {
        sliced.run_to(ms).unwrap();
        if ms % 3 == 0 {
            count += sliced.events().len();
            sliced = World::load(Arc::new(sliced.book().clone()), &sliced.save().unwrap()).unwrap();
        }
    }
    assert_eq!(count + sliced.events().len(), 202);
    assert_eq!(sliced.save().unwrap(), w.save().unwrap());
}

/// 1 kg x 9.80665 m/s^2 x 100 m.
const HUNDRED_METRES: f64 = 980.665;

mod cold_that_warms_the_hot_stands_still_unl;
use cold_that_warms_the_hot_stands_still_unl::*;

mod mass_moves_between_two_heights_or_where;
use mass_moves_between_two_heights_or_where::*;
