//! Attacks on the running world: random small books, stores that are nearly empty, amounts that no ledger holds, conditions that
//! flicker, and what this build must refuse by name. What the cases of the prototype cover already is in `run_cases.rs`.
//!
//! The numbers were worked out by hand. The same rows were run with the prototype kernel.py, which agrees where nothing else is said.
#![allow(clippy::unwrap_used)]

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

/// A pump that switches hard at a mark, against a hole: it goes on and off every ms and never comes to rest.
#[test]
fn a_pump_that_never_stops_keeps_to_its_budget_and_says_so() {
    let laws = json!([
        {"id": "fills", "on": ["a", "b"], "when": "a.kg.ore<=l.full", "do": [
            {"move": "l.pump", "of": "ore", "from": "b", "to": "a"}
        ]},
        {"id": "loses", "on": ["a", "b"], "do": [{"move": "l.k*a.kg.ore", "of": "ore", "from": "a", "to": "b"}]}
    ]);
    let thing = json!({
        "nodes": {"a": {"stuff": {"ore": "0.5 kg"}, "T": "320 K"}, "b": {"stuff": {"ore": "100 kg"}}},
        "links": [{"a": "a", "b": "b", "par": {"full": "1 kg", "pump": "0.1 kg s^-1", "k": "0.01 s^-1"}}]
    });
    let w = world(laws, &thing);
    // 200,000 steps would take a while. So the save says that most of them were used up this day.
    let mut save: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    for node in ["t.a", "t.b"] {
        assert_eq!(save["nodes"][node]["pace"]["steps"], 0);
        save["nodes"][node]["pace"]["steps"] = json!(198_000);
    }
    let mut w = World::load(Arc::new(w.book().clone()), &save.to_string()).unwrap();
    // It is full after 5.5 s; then it switches.
    w.run_to(6000).unwrap();
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    let used = w.work().0;
    assert!(used > 50, "{used} steps");
    near(value(&w, "t.a", "kg.ore"), 1.0, 1e-3);

    w.run_to(10 * MINUTE).unwrap();
    let told = ["t.a budget: needs more than 200000 steps in a day; held at 1 s"];
    assert_eq!(gaps(&w), told);
    let used = w.work().0;
    assert!((2000..6000).contains(&used), "{used} steps");
    // In steps of 1 s it overshoots by what the pump gives in one, and by no more.
    let level = value(&w, "t.a", "kg.ore");
    assert!((0.97..=1.11).contains(&level), "{level}");
    assert_eq!(below_zero(&w), Vec::<String>::new());
    closes(&w);
}

// ---- in one ms ----

#[test]
fn an_event_starts_another_in_the_same_ms() {
    // By name the last comes first, so each has to be looked at again after the one before it.
    let laws = json!([
        {"id": "grows", "on": ["a"], "do": [{"state": "a.mark", "by": "a.up"}]},
        {"id": "c.first", "on": ["a"], "event": true, "when": "a.mark>1", "do": [{"state": "a.other", "by": "1"}]},
        {"id": "b.second", "on": ["a"], "event": true, "when": "a.other>0.5", "do": [
            {"energy": "a.held", "from": "a.held", "to": "a"}
        ]},
        {"id": "a.third", "on": ["a"], "event": true, "when": "a.T>301 K", "do": [{"state": "a.last", "by": "1"}]}
    ]);
    let mut w = world(
        laws,
        &one(json!({
            "stuff": {"ore": "1 kg"}, "energy": {"held": "2e4 J"},
            "state": {"mark": "0", "other": "0", "last": "0"}, "par": {"up": "0.1 s^-1"}
        })),
    );
    w.run_to(20_000).unwrap();
    let at = w.events()[0].at_ms;
    assert!((9_998..=10_004).contains(&at), "{at}");
    let want = ["c.first", "b.second", "a.third"].map(|law| (at, law, true));
    assert_eq!(events(&w), want);
    near(value(&w, "t.a", "T"), 320.0, 1e-9);
    assert_eq!(
        (value(&w, "t.a", "held"), value(&w, "t.a", "last")),
        (0.0, 1.0)
    );
    closes(&w);
}

/// Section 16 of the design: rows due in the same ms act one after another, each seeing what the last one did.
#[test]
fn rows_with_one_date_act_in_the_order_of_their_names() {
    let climbs = |id: &str, when: &str| {
        json!({"id": id, "on": ["a", "b"], "every": "10 s", "at": "10 s", "when": when, "do": [
            {"move": "a.kg.ore", "of": "ore", "from": "a", "to": "b"}
        ]})
    };
    let thing = json!({
        "nodes": {
            "p": {"stuff": {"ore": "3 kg"}}, "q": {"stuff": {"ore": "0 kg"}}, "r": {"stuff": {"ore": "0 kg"}}
        },
        "links": [{"a": "p", "b": "q", "par": {"gate": "1"}}, {"a": "q", "b": "r", "par": {"gate": "2"}}]
    });
    let run = |lower: &str, upper: &str| {
        let laws = json!([climbs(lower, "l.gate<1.5"), climbs(upper, "l.gate>1.5")]);
        let mut w = world(laws, &thing);
        w.run_to(10_000).unwrap();
        closes(&w);
        ["t.p", "t.q", "t.r"].map(|n| value(&w, n, "kg.ore"))
    };
    // From below all climb to the top at once; from above each climbs one step.
    assert_eq!(run("step.1", "step.2"), [0.0, 0.0, 3.0]);
    assert_eq!(run("step.2", "step.1"), [0.0, 3.0, 0.0]);
}

#[test]
fn a_tax_is_taken_wholly_or_not_at_all() {
    let laws = json!([{"id": "tax", "on": {"a": null, "k": "a.ruler"}, "every": "10 s", "at": "10 s", "do": [
        {"move": "5 coin", "of": "money", "from": "a", "to": "k"}
    ]}]);
    let thing = json!({"nodes": {
        "v": {"stuff": {"money": "12 coin"}, "ref": {"ruler": "r"}}, "r": {"stuff": {"money": "0 coin"}}
    }});
    let mut w = world(laws, &thing);
    w.run_to(45_000).unwrap();
    let have = |node| value(&w, node, "kg.money");
    assert_eq!((have("t.v"), have("t.r")), (2.0, 10.0));
    let want = [
        (10_000, true),
        (20_000, true),
        (30_000, false),
        (40_000, false),
    ];
    assert_eq!(events(&w), want.map(|(at, done)| (at, "tax", done)));
    assert_eq!(
        gaps(&w),
        ["tax@t.v not done: not done: too little of t.v.kg.money"]
    );
    closes(&w);
}

// ---- what is refused ----

#[test]
fn cold_that_warms_the_hot_stands_still_unless_the_book_allows_it() {
    let laws = json!([{"id": "frost", "on": ["a", "b"], "do": [
        {"energy": "l.lead*(b.T-a.T)", "from": "a", "to": "b"}
    ]}]);
    let thing = json!({
        "nodes": {"p": {"stuff": {"ore": "1 kg"}, "T": "280 K"}, "q": {"stuff": {"ore": "1 kg"}, "T": "300 K"}},
        "links": [{"a": "p", "b": "q", "par": {"lead": "1 W K^-1"}}]
    });
    let mut book = book_with(laws, json!([]));
    let mut w = world_of(&book, &thing);
    w.run_to(100_000).unwrap();
    near(value(&w, "t.p", "T"), 280.0, 1e-9);
    near(value(&w, "t.q", "T"), 300.0, 1e-9);
    let told =
        "frost@t.p>t.q/t#0 uphill: would make heat run uphill without enough work to pay for it";
    assert_eq!(gaps(&w), [told]);

    book["law_of_heat"] = json!(false);
    let mut w = world_of(&book, &thing);
    w.run_to(100_000).unwrap();
    // The difference grows with exp(2 t / 1000 s).
    let apart = 10.0 * we_core::math::exp(0.2);
    near(value(&w, "t.p", "T"), 290.0 - apart, 0.02);
    near(value(&w, "t.q", "T"), 290.0 + apart, 0.02);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);

    // One law alone may do it if it says by what. It does the same as in a book without the rule.
    let free = ["t.p", "t.q"].map(|n| value(&w, n, "T"));
    book["law_of_heat"] = json!(true);
    book["laws"][0]["makes_work"] = json!("for the test");
    let mut w = world_of(&book, &thing);
    w.run_to(100_000).unwrap();
    near(value(&w, "t.p", "T"), free[0], 1e-9);
    near(value(&w, "t.q", "T"), free[1], 1e-9);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);

    // A book without the rule lets heat go where it likes, but not become motion.
    let drives = json!([{"id": "drives", "on": ["a"], "do": [{"push": "1 N", "to": "a"}]}]);
    let mut book = book_with(drives, json!([]));
    book["law_of_heat"] = json!(false);
    let mut w = world_of(&book, &one(moving("1 kg", "1 m s^-1")));
    w.run_to(5000).unwrap();
    assert_eq!(value(&w, "t.a", "vx"), 1.0);
    near(value(&w, "t.a", "T"), 300.0, 1e-9);
    let told = ["drives@t.a motion: would make motion out of heat"];
    assert_eq!(gaps(&w), told);
    closes(&w);
}

#[test]
fn two_laws_on_one_path_are_refused_and_the_world_stays_as_it_was() {
    let warms = |id: &str, path: &str| {
        json!({"id": id, "on": ["a", "b"], "path": path, "do": [
            {"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}
        ]})
    };
    let pair = json!({
        "nodes": {"p": {"stuff": {"ore": "1 kg"}, "T": "400 K"}, "q": {"stuff": {"ore": "1 kg"}}},
        "links": [{"a": "p", "b": "q", "par": {"lead": "1 W K^-1"}}]
    });
    let alone = one(json!({"stuff": {"ore": "1 kg"}}));
    let both = |path: &str| {
        let laws = json!([warms("warms", "touch"), warms("again", path)]);
        let (book, pair) = checked(&book_with(laws, json!([])), &pair);
        let alone = Thing::read(&book, "t", &alone).unwrap();
        let mut w = World::new(book, World::TOLERANCE).unwrap();
        w.place("t", &alone).unwrap();
        w.run_to(1500).unwrap();
        let text = w.save().unwrap();
        let placed = w.place("u", &pair).map_err(|e| e.to_string());
        w.check_kept().unwrap();
        (placed, w.save().unwrap() == text)
    };
    let (placed, unchanged) = both("touch");
    let why = "again and warms both move heat between u.p and u.q by the path \"touch\"; one of them must go";
    assert!(placed.unwrap_err().contains(why));
    assert!(unchanged);
    assert_eq!(both("rays"), (Ok(()), false));
}

/// Places a thing without the word that the law needs, and then one with it: there the law acts, and `now` says whether its
/// condition holds. Nothing that the others do is changed by it.
fn acts_only_where_it_lacks_nothing(
    law: Value,
    without: Value,
    lacks: &str,
    with: Value,
    now: bool,
) -> World {
    let id = law["id"].as_str().unwrap().to_string();
    let counts = json!({"id": "counts", "on": ["a"], "do": [{"state": "a.mark", "by": "1 s^-1"}]});
    let (book, without) = checked(&book_with(json!([law, counts]), json!([])), &without);
    let with = Thing::read(&book, "u", &with).unwrap();
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("t", &without).unwrap();
    assert!(!w.wakes("t").laws.contains(&id), "{id}");
    let why = format!("{:?}", w.why("t", &id).unwrap());
    assert!(why.contains(lacks), "{id}: {why}");
    w.run_to(2000).unwrap();
    near(value(&w, "t.n", "mark"), 2.0, 1e-9);

    w.place("u", &with).unwrap();
    w.check_kept().unwrap();
    assert!(w.wakes("u").laws.contains(&id), "{id}");
    let key = format!("{id}@u.n");
    let why = w.why("u", &id).unwrap();
    let acts = |x: &Why| matches!(x, Why::Acts { key: k, now: n, .. } if *k == key && *n == now);
    assert!(why.iter().any(acts), "{why:?}");
    w.run_to(4000).unwrap();
    near(value(&w, "t.n", "mark"), 4.0, 1e-9);
    near(value(&w, "u.n", "mark"), 2.0, 1e-9);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);
    w
}

/// A thing with the node `n`, which has the words of `par`, and the node `o`, joined.
fn joined(par: Value) -> Value {
    json!({
        "nodes": {
            "n": {"stuff": {"ore": "2 kg"}, "state": {"mark": "0"}, "par": par},
            "o": {"stuff": {"ore": "2 kg"}, "par": {"z": "1 m"}}
        },
        "links": [{"a": "n", "b": "o", "par": {"gate": "1"}}]
    })
}

#[test]
fn a_law_that_sends_acts_only_where_it_lacks_nothing() {
    let law = json!({"id": "calls", "on": ["a"], "when": "a.damp>0", "do": [
        {"send": "hum", "with": {"v": "1 m s^-1"}}
    ]});
    let with = joined(json!({"damp": "1"}));
    acts_only_where_it_lacks_nothing(law, joined(json!({})), "a.damp", with, true);
}

#[test]
fn a_law_that_hears_acts_only_where_it_lacks_nothing() {
    let law = json!({"id": "hears", "on": ["a"], "when": "a.damp>0 and a.gets.hum.v>1 m s^-1", "do": [
        {"state": "a.mark", "by": "1 s^-1"}
    ]});
    let with = joined(json!({"damp": "1"}));
    let w = acts_only_where_it_lacks_nothing(law, joined(json!({})), "a.damp", with, false);

    // Nobody sends, so nothing is heard; and only where the law acts there is a word for it.
    let word = "gets.hum.v";
    let heard = w.get("u.n", word).unwrap().unwrap();
    let unit = w.book().units.parse("m s^-1").unwrap();
    assert_eq!((heard.value, heard.dim), (0.0, unit));
    let words = w.words("u.n").unwrap();
    assert_eq!(words.last().map(String::as_str), Some(word), "{words:?}");
    assert!(!w.words("t.n").unwrap().iter().any(|x| x == word));
    for (node, asked) in [("t.n", word), ("u.n", "gets.hum.w"), ("u.n", "gets.hum")] {
        let e = w.get(node, asked).unwrap_err().to_string();
        let start = format!("has no \"{asked}\"; there is T");
        assert!(e.contains(&start), "{e}");
        assert_eq!(e.ends_with(word), node == "u.n", "{e}");
    }
}

#[test]
fn a_push_acts_only_where_something_moves() {
    let law = json!({"id": "pushes", "on": ["a"], "outside": "for the test", "do": [{"push": "1 N", "by": "w"}]});
    let mut thing = joined(json!({}));
    thing["nodes"]["n"]["state"]["vx"] = json!("3 m s^-1");
    let mut w = world(json!([law]), &thing);
    let why = w.why("t", "pushes").unwrap();
    let acts: Vec<&Why> = why
        .iter()
        .filter(|x| matches!(x, Why::Acts { .. }))
        .collect();
    assert!(
        matches!(acts[..], [Why::Acts { key, now: true, .. }] if key == "pushes@t.n"),
        "{why:?}"
    );
    let sleeps = |x: &Why| matches!(x, Why::Sleeps { key, lacks, .. } if key == "pushes@t.o" && *lacks == ["a.vx"]);
    assert!(why.len() == 2 && why.iter().any(sleeps), "{why:?}");

    // 1 N on 2 kg.
    w.run_to(2000).unwrap();
    near(value(&w, "t.n", "vx"), 4.0, 1e-9);
    near(value(&w, "t.n", "x"), 7.0, 1e-9);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);
}

#[test]
fn what_moves_up_needs_a_payer_and_what_moves_down_does_not() {
    let law = json!({"id": "slides", "on": ["a", "b"], "when": "a.damp>0", "do": [
        {"move": "l.gate*1 kg s^-1", "of": "ore", "from": "a", "to": "b"}
    ]});
    let after = |law: &Value, par: Value| {
        let mut w = world(json!([law]), &joined(par));
        w.run_to(1500).unwrap();
        closes(&w);
        w
    };
    // Down by 2 m: what the height loses is heat where it lands.
    let w = after(&law, json!({"damp": "1", "z": "3 m"}));
    let moved = value(&w, "t.o", "kg.ore") - 2.0;
    near(moved, 1.5, 1e-4);
    near(value(&w, "t.n", "height"), -moved * 9.8 * 2.0, 1e-6);
    let warm = 1000.0 * (2.0 + moved) * (value(&w, "t.o", "T") - 300.0);
    near(warm, moved * 9.8 * 2.0, 1e-3);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));

    // Up by 1 m and nobody pays: it stands still and says so.
    let up = json!({"damp": "1", "z": "0 m"});
    let w = after(&law, up.clone());
    assert_eq!(value(&w, "t.o", "kg.ore"), 2.0);
    assert_eq!(value(&w, "t.n", "height"), 0.0);
    let told = "slides@t.n>t.o/t#0 lift: lifts mass and nobody pays for it; say \"by\" in the move";
    assert_eq!(gaps(&w), [told]);

    // With somebody who pays it goes up.
    let mut paid = law.clone();
    paid["do"][0]["by"] = json!("w");
    paid["outside"] = json!("for the test");
    let w = after(&paid, up);
    let moved = value(&w, "t.o", "kg.ore") - 2.0;
    near(moved, 1.5, 1e-4);
    near(value(&w, "t.n", "height"), moved * 9.8, 1e-6);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));

    // Where only one height is known nobody knows whether it goes up, so it stands still too. (Until the decision of 2026-12-27 it moved: see
    // `mass_moves_between_two_heights_or_where_none_is_known`.)
    let w = after(&law, json!({"damp": "1"}));
    assert_eq!(value(&w, "t.o", "kg.ore"), 2.0);
    assert_eq!(gaps(&w), [unknown_height("slides", "n")]);
}

/// The gap of a law that would move mass between `t.n` and `t.o`, of which this one has no `z`.
fn unknown_height(law: &str, node: &str) -> String {
    format!(
        "{law}@t.n>t.o/t#0 no word t.{node} z: does nothing: it moves mass between t.n and t.o, and its height cannot be counted, because t.{node} has no z"
    )
}

/// This test asked until 2026-12-27 that the mass moves where only one height is known, and is told as not counted. The owner decided otherwise
/// (DECISIONS.md, entry 74, "Binding", point 2): mass never changes its height without a booking, so there it stands still, with a gap.
#[test]
fn mass_moves_between_two_heights_or_where_none_is_known() {
    let mut book = book_with(
        json!([{"id": "slides", "on": ["a", "b"], "do": [
            {"move": "l.gate*1 kg s^-1", "of": "grit", "from": "a", "to": "b"}
        ]}]),
        json!([]),
    );
    for kind in ["ore", "sand"] {
        book["kinds"][kind]["tags"] = json!(["grit"]);
    }
    for (n, o, without) in [
        (None, Some("100 m"), Some(("n", "a.z"))),
        (Some("100 m"), None, Some(("o", "b.z"))),
        (Some("3 m"), Some("1 m"), None),
        // Neither node knows of heights.
        (None, None, None),
    ] {
        let mut thing = joined(json!({}));
        thing["nodes"]["n"]["stuff"]["sand"] = json!("2 kg");
        for (node, z) in [("n", n), ("o", o)] {
            thing["nodes"][node]["par"] = z.map_or(json!({}), |z| json!({ "z": z }));
        }
        let mut w = world_of(&book, &thing);
        w.run_to(1000).unwrap();
        closes(&w);
        let left = value(&w, "t.n", "kg.ore") + value(&w, "t.n", "kg.sand");
        let all = w.why("t", "slides").unwrap();
        let Some((node, word)) = without else {
            near(left, 3.0, 1e-4);
            assert!(matches!(all[..], [Why::Acts { .. }]), "{all:?}");
            assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
            continue;
        };
        assert_eq!(left, 4.0);
        assert!(
            matches!(&all[..], [Why::Sleeps { lacks, because: None, .. }] if *lacks == [word]),
            "{all:?}"
        );
        // Two kinds would move, and it is told once, from the start.
        assert_eq!(gaps(&w), [unknown_height("slides", node)]);
        assert!(w.gaps().all(|g| g.first_ms == 0));
    }
}

/// 1 kg goes at 0.5 s from `n` to `o`, once in the time that is looked at, on a planet with 9.80665 m/s^2.
fn one_kg(mut law: Value, n: &str, o: &str) -> World {
    law["on"] = json!(["a", "b"]);
    law["at"] = json!("0.5 s");
    law["every"] = json!("1000 s");
    let mut book = book_with(json!([law]), json!([]));
    book["world"]["g"] = json!("9.80665 m s^-2");
    let node =
        |z: &str| json!({"stuff": {"ore": "2 kg"}, "energy": {"held": "5000 J"}, "par": {"z": z}});
    let thing = json!({
        "nodes": {"n": node(n), "o": node(o)},
        "links": [{"a": "n", "b": "o", "par": {"lot": "1 kg"}}]
    });
    let mut w = world_of(&book, &thing);
    w.run_to(1000).unwrap();
    assert_eq!(value(&w, "t.o", "kg.ore"), 3.0);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);
    w
}

/// 1 kg x 9.80665 m/s^2 x 100 m.
const HUNDRED_METRES: f64 = 980.665;

#[test]
fn a_kg_that_goes_up_a_hundred_metres_costs_its_payer_980_665_joules() {
    let law = json!({"id": "lifts", "do": [
        {"move": "l.lot", "of": "ore", "from": "a", "to": "b", "by": "a.held"}
    ]});
    let w = one_kg(law, "0 m", "100 m");
    near(value(&w, "t.n", "held"), 5000.0 - HUNDRED_METRES, 1e-9);
    near(value(&w, "t.n", "height"), HUNDRED_METRES, 1e-9);
    for node in ["t.n", "t.o"] {
        near(value(&w, node, "T"), 300.0, 1e-9);
    }
}

/// The kernel books the fall once, as heat where the mass lands; a law takes its share out of that heat. Nothing is counted twice.
#[test]
fn a_law_shares_out_a_fall_that_is_booked_once() {
    let falls = json!({"move": "l.lot", "of": "ore", "from": "a", "to": "b"});
    let works = json!({"energy": "0.8*l.lot*w.g*(a.z-b.z)", "from": "b", "to": "b.held"});
    for (share, acts) in [(0.0, json!([falls])), (0.8, json!([falls, works]))] {
        let law = json!({"id": "falls", "makes_work": "for the test", "do": acts});
        let w = one_kg(law, "100 m", "0 m");
        near(value(&w, "t.n", "height"), -HUNDRED_METRES, 1e-9);
        near(
            value(&w, "t.o", "held"),
            5000.0 + share * HUNDRED_METRES,
            1e-9,
        );
        // 3 kg with 1000 J/(kg K) hold the rest.
        let heat = 3000.0 * (value(&w, "t.o", "T") - 300.0);
        near(heat, (1.0 - share) * HUNDRED_METRES, 1e-6);
        near(value(&w, "t.n", "held"), 5000.0, 1e-9);
        near(value(&w, "t.n", "T"), 300.0, 1e-9);
    }
}

/// Moves ore from `n`, which has no height, to `o`, which has one, and counts besides.
fn slides_and_counts() -> Value {
    json!({"id": "slides", "on": ["a", "b"], "do": [
        {"state": "a.mark", "by": "1 s^-1"},
        {"move": "l.gate*1 kg s^-1", "of": "ore", "from": "a", "to": "b"}
    ]})
}

#[test]
fn a_law_that_must_not_move_mass_does_nothing_and_is_told_if_nobody_stands_in_for_it() {
    let after = |laws: Value, par: Value| {
        let mut w = world(laws, &joined(par));
        w.run_to(2000).unwrap();
        closes(&w);
        assert_eq!(value(&w, "t.o", "kg.ore"), 2.0);
        w
    };
    // Not one of its actions is done.
    let w = after(json!([slides_and_counts()]), json!({}));
    assert_eq!(value(&w, "t.n", "mark"), 0.0);
    assert_eq!(gaps(&w), [unknown_height("slides", "n")]);

    // It lacks another word too, so it is not meant for this place: `why` lists both, and there is no gap.
    let mut wet = slides_and_counts();
    wet["when"] = json!("a.damp>0");
    let w = after(json!([wet]), json!({}));
    let all = w.why("t", "slides").unwrap();
    assert!(
        matches!(&all[..], [Why::Sleeps { lacks, .. }] if *lacks == ["a.damp", "a.z"]),
        "{all:?}"
    );
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));

    // Another law stands in its place.
    let counts = json!({"id": "counts", "on": ["a", "b"], "instead_of": ["slides"], "do": [
        {"state": "a.mark", "by": "1 s^-1"}
    ]});
    let w = after(json!([slides_and_counts(), counts]), json!({}));
    near(value(&w, "t.n", "mark"), 2.0, 1e-9);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
}

#[test]
fn a_height_that_is_not_known_leaves_the_same_bits_however_the_world_is_run() {
    let counts = json!({"id": "counts", "on": ["a"], "do": [{"state": "a.mark", "by": "1 s^-1"}]});
    let thing = joined(json!({}));
    let mut once = world(json!([slides_and_counts(), counts]), &thing);
    once.run_to(3000).unwrap();
    let bits = once.save().unwrap();
    near(value(&once, "t.n", "mark"), 3.0, 1e-9);
    assert_eq!(gaps(&once), [unknown_height("slides", "n")]);

    // The rows in another order, in slices, with looks, and saved and opened on the way.
    let mut w = world(json!([counts, slides_and_counts()]), &thing);
    for at in [0, 1, 700, 1500, 2999] {
        w.run_to(at).unwrap();
        w.look(3000).unwrap();
        w = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
    }
    w.run_to(3000).unwrap();
    assert_eq!(w.save().unwrap(), bits);
    assert!(w.gaps().eq(once.gaps()));
    closes(&w);
}

// ---- motion ----

fn moving(ore: &str, vx: &str) -> Value {
    json!({"stuff": {"ore": ore}, "state": {"vx": vx}})
}

/// The energy of motion, J.
fn motion(w: &World, node: &str) -> f64 {
    let v = value(w, node, "vx");
    0.5 * value(w, node, "m") * v * v
}

/// A push of this force that the outside pays.
fn pushed(force: &str) -> Value {
    json!({"id": "pushes", "on": ["a"], "outside": "for the test", "do": [{"push": force, "by": "w"}]})
}

#[test]
fn a_force_that_is_no_number_pushes_nothing_and_is_told() {
    let counts = json!({"id": "counts", "on": ["a"], "do": [{"state": "a.last", "by": "1 s^-1"}]});
    let mut node = moving("2 kg", "3 m s^-1");
    for word in ["mark", "last"] {
        node["state"][word] = json!("0");
    }
    // The root of something below 0, a division by 0, more than any f64.
    for force in [
        "1 N*sqrt(-1-a.mark^2)",
        "(1 N)/a.mark",
        "1 N*exp(1000+a.mark)",
    ] {
        let mut w = world(json!([pushed(force), counts]), &one(node.clone()));
        w.run_to(4000).unwrap();
        assert_eq!(value(&w, "t.a", "vx"), 3.0, "{force}");
        near(value(&w, "t.a", "x"), 12.0, 1e-9);
        // The others go on.
        near(value(&w, "t.a", "last"), 4.0, 1e-9);
        let told = gaps(&w);
        let start = "pushes@t.a math: cannot be computed: ";
        assert!(
            matches!(&told[..], [one] if one.starts_with(start)),
            "{force}: {told:?}"
        );
        closes(&w);
    }
}

#[test]
fn a_force_that_no_ledger_holds_changes_nothing() {
    let mut w = world(json!([pushed("1e25 N")]), &one(moving("1 kg", "3 m s^-1")));
    let text = w.save().unwrap();
    for _ in 0..2 {
        // 1e22 m/s after 1 ms would be 5e43 J.
        let e = w.run_to(1000).unwrap_err();
        assert!(is_ledger(&e), "{e}");
        assert_eq!((w.now_ms(), w.save().unwrap() == text), (0, true));
        closes(&w);
    }
}

#[test]
fn a_speed_stops_growing_where_the_ledger_ends() {
    // 0.5 x 1 kg x v^2 reaches 2^127 J at 2^64 m/s, 446.7 ms from the start.
    let node = one(moving("1 kg", "1.8e19 m s^-1"));
    let mut w = world(json!([pushed("1e18 N")]), &node);
    let first = w.run_to(1000).unwrap_err();
    assert!(is_ledger(&first), "{first}");
    assert!((440..=446).contains(&w.now_ms()), "{} ms", w.now_ms());
    let v = 1.8e19 + 1e15 * w.now_ms() as f64;
    near(value(&w, "t.a", "vx"), v, 1e-9 * v);
    closes(&w);
    let text = w.save().unwrap();
    assert_eq!(w.run_to(1000).unwrap_err(), first);
    assert_eq!(w.save().unwrap(), text);
    let mut again = World::load(Arc::new(w.book().clone()), &text).unwrap();
    assert_eq!(again.run_to(1000).unwrap_err(), first);
}

#[test]
fn two_who_draw_from_one_nearly_empty_payer_share_it() {
    let pulls = |id: &str, sign: &str, gate: &str| {
        json!({"id": id, "on": ["a", "b"], "when": gate, "do": [
            {"push": format!("{sign}l.gate*5 N"), "by": "b.held"}
        ]})
    };
    // One law at two places, and two laws of which each has its own.
    let books = [
        json!([pulls("draws", "", "l.gate>0")]),
        json!([
            pulls("draws", "", "l.gate>0 and a.mark<0.5"),
            pulls("tugs", "-", "l.gate>0 and a.mark>0.5")
        ]),
    ];
    let mut q = moving("1 kg", "0 m s^-1");
    q["state"]["mark"] = json!("1");
    let mut p = moving("1 kg", "0 m s^-1");
    p["state"]["mark"] = json!("0");
    let thing = json!({
        "nodes": {"p": p, "q": q, "s": {"stuff": {"ore": "1 kg"}, "energy": {"held": "1e-6 J"}}},
        "links": [
            {"a": "p", "b": "s", "par": {"gate": "1"}},
            {"a": "q", "b": "s", "par": {"gate": "1"}}
        ]
    });
    for laws in books {
        let mut w = world(laws, &thing);
        let mut before = 1e-6;
        for at in [1, 2, 10, 100, 1000, 10_000, 60_000] {
            w.run_to(at).unwrap();
            assert_eq!(below_zero(&w), Vec::<String>::new());
            let left = value(&w, "t.s", "held");
            assert!((0.0..=before).contains(&left), "{left:e} after {before:e}");
            let (p, q) = (motion(&w, "t.p"), motion(&w, "t.q"));
            near(p, q, 1e-15);
            near(p + q + left, 1e-6, 1e-15);
            closes(&w);
            before = left;
        }
        // They did get some of it: with 5 N both would have 25 J after the first second.
        assert!(before < 5e-7, "{before:e} J are left");
        near(value(&w, "t.s", "T"), 300.0, 1e-9);
    }
}

#[test]
fn a_push_against_itself_does_nothing() {
    let laws = json!([{"id": "pulls.its.hair", "on": ["a"], "do": [
        {"push": "50 N", "by": "a.held", "against": "a"}
    ]}]);
    let mut node = moving("2 kg", "3 m s^-1");
    node["energy"] = json!({"held": "1000 J"});
    let mut w = world(laws, &one(node));
    for at in [1, 1000, 60_000] {
        w.run_to(at).unwrap();
        assert_eq!(value(&w, "t.a", "vx"), 3.0);
        assert_eq!(value(&w, "t.a", "held"), 1000.0);
        near(value(&w, "t.a", "T"), 300.0, 1e-9);
        near(value(&w, "t.a", "x"), 0.003 * at as f64, 1e-9);
        closes(&w);
    }
}

#[test]
fn an_event_whose_payer_is_short_for_all_of_it_does_nothing_of_it() {
    // The push takes 100 J and the heat 30 J. Each alone could be paid out of 110 J.
    let laws = json!([{"id": "hurls", "on": ["a"], "event": true, "num": {"kick": "20 N s", "heat": "30 J"}, "do": [
        {"push": "kick", "by": "a.held"},
        {"energy": "heat", "from": "a.held", "to": "a"},
        {"state": "a.mark", "by": "1"}
    ]}]);
    let run = |held: &str| {
        let mut node = moving("2 kg", "0 m s^-1");
        node["energy"] = json!({ "held": held });
        node["state"]["mark"] = json!("0");
        let mut w = world(laws.clone(), &one(node));
        w.run_to(1000).unwrap();
        closes(&w);
        w
    };
    let w = run("110 J");
    let now = ["vx", "x", "mark", "held"].map(|word| value(&w, "t.a", word));
    assert_eq!(now, [0.0, 0.0, 0.0, 110.0]);
    near(value(&w, "t.a", "T"), 300.0, 1e-9);
    assert_eq!(events(&w), [(0, "hurls", false)]);
    let told = ["hurls@t.a not done: not done: too little of t.a.E.held"];
    assert_eq!(gaps(&w), told);

    // To the last joule it is done.
    let w = run("130 J");
    let now = ["vx", "mark", "held"].map(|word| value(&w, "t.a", word));
    assert_eq!(now, [10.0, 1.0, 0.0]);
    near(value(&w, "t.a", "T"), 300.015, 1e-9);
    assert_eq!(events(&w), [(0, "hurls", true)]);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
}

/// Mass that goes round between things that move only evens out their speeds. However long the steps get, it must never make motion out of heat.
#[test]
fn mass_that_goes_in_a_ring_never_makes_motion() {
    let laws = json!([{"id": "passes", "on": ["a", "b"], "do": [
        {"move": "l.pump", "of": "ore", "from": "a", "to": "b"}
    ]}]);
    let link = |a: &str, b: &str| json!({"a": a, "b": b, "par": {"pump": "0.2 kg s^-1"}});
    let mut thing = json!({
        "nodes": {
            "p": moving("4 kg", "9 m s^-1"), "q": moving("2 kg", "-6 m s^-1"), "r": moving("3 kg", "1 m s^-1")
        },
        "links": [link("p", "q"), link("q", "r"), link("r", "p")]
    });
    thing["nodes"]["p"]["T"] = json!("350 K");
    let nodes = ["t.p", "t.q", "t.r"];
    let sum = |w: &World, of: &dyn Fn(&str) -> f64| -> f64 {
        assert!(gaps(w).is_empty(), "{:?}", gaps(w));
        nodes.iter().map(|n| of(n)).sum()
    };
    let mut w = world(laws, &thing);
    let mut before = 199.5;
    near(sum(&w, &|n| motion(&w, n)), before, 1e-9);
    for s in [1, 5, 10, 30, 60, 100, 200, 300, 1000, 10_000] {
        w.run_to(s * 1000).unwrap();
        closes(&w);
        let seen = w.look(s * 1000).unwrap();
        let momentum = sum(&seen, &|n| value(&seen, n, "m") * value(&seen, n, "vx"));
        near(momentum, 27.0, 1e-6);
        let now = sum(&seen, &|n| motion(&seen, n));
        assert!(now <= before + 1e-6, "{now} J after {before} J, at {s} s");
        // The heat of 4 kg at 350 K and 5 kg at 300 K, and what the motion has lost.
        let heat = sum(&seen, &|n| {
            1000.0 * value(&seen, n, "m") * (value(&seen, n, "T") - 300.0)
        });
        near(heat, 200_000.0 + 199.5 - now, 1e-5);
        before = now;
    }
    // All go with the mean speed: 0.5 x 9 kg x (3 m/s)^2.
    near(before, 40.5, 1e-3);
}
