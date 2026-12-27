//! Signals: what is sent, when it arrives, what is felt, and the energy that is under way.
//!
//! The books are small and made here. The numbers were worked out by hand: a distance divided by a speed, in whole ms.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::sync::Arc;
use we_core::math;
use we_laws::run::Ms;
use we_laws::{check, Checked, Quantity, Sources, World};

/// A book with these carriers and laws, and these things.
fn checked(carriers: &Value, laws: &Value, things: &Value) -> Checked {
    let book = json!({
        "world": {"T_air": "300 K"},
        "cycles": {"round": "100 s"},
        "words": {
            "x": ["m", "east"],
            "y": ["m", "north"],
            "z": ["m", "up"],
            "vx": ["m s^-1", "how fast it goes east"],
            "wind": ["m s^-1", "how fast the air goes"],
            "loud": ["1", "how loud it is all the time"],
            "tone": ["1", "how loud a call is"],
            "gain": ["1", "how much louder it is sent on"],
            "up": ["s^-1", "share that goes in a second"],
            "hits": ["1", "how often something was heard"],
            "ends": ["1", "how often something else was heard"],
            "load": ["J", "what is sent away"],
            "held": ["J", "what is stored"]
        },
        "carriers": carriers,
        "laws": laws
    });
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    c
}

fn empty(c: &Checked) -> World {
    World::new(Arc::new(c.book.clone().unwrap()), World::TOLERANCE).unwrap()
}

/// A world with one thing `t` of these nodes, placed at 0 ms.
fn world(carriers: Value, laws: Value, nodes: Value) -> World {
    let c = checked(&carriers, &laws, &json!({"t": {"nodes": nodes}}));
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    w
}

/// 10 m/s, and what is sent is felt.
fn hum() -> Value {
    json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}})
}

/// A node that stands still so many m to the east.
fn at(x: f64, mut node: Value) -> Value {
    for (axis, far) in [("x", x), ("y", 0.0), ("z", 0.0)] {
        node["par"][axis] = json!(format!("{far} m"));
    }
    node
}

/// Calls once, 5 s after the start.
fn calls() -> Value {
    json!({"id": "calls", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [{"send": "hum", "with": {"v": "a.tone"}}]})
}

fn caller(x: f64) -> Value {
    at(x, json!({"par": {"tone": "1"}}))
}

/// Sounds all the time.
fn sounds() -> Value {
    json!({"id": "sounds", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]})
}

fn sounder(x: f64, loud: &str) -> Value {
    at(x, json!({"state": {"loud": loud}}))
}

/// Counts what it hears.
fn hears() -> Value {
    json!({"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5", "do": [{"state": "a.hits", "by": "1"}]})
}

fn hearer(x: f64) -> Value {
    at(x, json!({"state": {"hits": "0"}}))
}

fn get(w: &World, node: &str, word: &str) -> f64 {
    let q = w.get(node, word).unwrap();
    q.unwrap_or_else(|| panic!("{node} {word} has no value"))
        .value
}

/// The instants at which a law did something.
fn dates(w: &World, law: &str) -> Vec<Ms> {
    let events = w.events().iter().filter(|e| e.law == law);
    events
        .map(|e| {
            assert!(e.done, "{e:?}");
            e.at_ms
        })
        .collect()
}

fn gaps(w: &World) -> Vec<String> {
    let all = w.gaps();
    all.map(|g| format!("{} {}: {}", g.note.at, g.note.sort, g.note.text))
        .collect()
}

fn no_gaps(w: &World) {
    assert_eq!(gaps(w), Vec::<String>::new());
}

fn closes(w: &World) {
    let off = w.books().unwrap();
    assert!(off.is_zero(), "at {} ms: {off:?}", w.now_ms());
}

/// What the outside account of this name holds.
fn account(w: &World, name: &str) -> f64 {
    let rows = w.account();
    let row = rows.iter().find(|r| r.name == name);
    row.map_or(0.0, |r| r.amount)
}

/// How many signals are on their way.
fn on_the_way(w: &World) -> usize {
    let saved: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    saved["signals"]["way"].as_array().unwrap().len()
}

// ---- pulses ----

#[test]
fn a_pulse_arrives_at_its_exact_ms_and_is_felt_once() {
    // 34 m at 10 m/s are 3.4 s.
    let nodes = json!({"p": caller(0.0), "q": hearer(34.0)});
    let mut w = world(hum(), json!([calls(), hears()]), nodes);
    w.run_to(8_399).unwrap();
    assert_eq!(dates(&w, "calls"), [5_000]);
    assert!(dates(&w, "hears").is_empty());
    w.run_to(8_400).unwrap();
    assert_eq!(dates(&w, "hears"), [8_400]);
    // It is over at once.
    assert_eq!(get(&w, "t.q", "gets.hum.v"), 0.0);
    w.run_to(1_000_000).unwrap();
    assert_eq!(dates(&w, "hears"), [8_400]);
    assert_eq!(get(&w, "t.q", "hits"), 1.0);
    no_gaps(&w);
}

#[test]
fn a_pulse_of_nothing_is_not_sent() {
    for (tone, sent) in [("0", 0), ("1", 1)] {
        let p = at(0.0, json!({"par": {"tone": tone}}));
        let nodes = json!({"p": p, "q": hearer(34.0)});
        let mut w = world(hum(), json!([calls(), hears()]), nodes);
        w.run_to(6_000).unwrap();
        assert_eq!(dates(&w, "calls"), [5_000]);
        assert_eq!(on_the_way(&w), sent, "{tone}");
    }
}

#[test]
fn two_pulses_in_one_ms_are_two_events() {
    let nodes = json!({"p": caller(0.0), "q": hearer(34.0), "r": caller(68.0)});
    let mut w = world(hum(), json!([calls(), hears()]), nodes);
    w.run_to(20_000).unwrap();
    assert_eq!(dates(&w, "hears"), [8_400, 8_400]);
    assert_eq!(get(&w, "t.q", "hits"), 2.0);
}

#[test]
fn a_pulse_is_heard_in_the_ms_in_which_something_else_set_off_the_same_event() {
    let carriers = json!({
        "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
        "bell": {"sends": {"v": "1"}, "speed": "10 m s^-1"}
    });
    let laws = json!([
        calls(),
        {"id": "rings", "on": ["a"], "do": [{"send": "bell", "with": {"v": "a.loud"}}]},
        {"id": "hears", "on": ["a"], "event": true, "when": "(a.gets.bell.v>0.5 and a.hits<0.5) or a.gets.hum.v>0.5",
         "do": [{"state": "a.hits", "by": "1"}]}
    ]);
    // Both arrive at 8.4 s, in the order of the carriers: first the bell sets off the event, then the hum does.
    // The bell lasts and takes 8.4 s for 84 m; the call at 5 s takes 3.4 s for 34 m.
    let nodes = json!({"p": caller(0.0), "q": hearer(34.0), "r": sounder(118.0, "1")});
    let mut w = world(carriers, laws, nodes);
    w.run_to(8_399).unwrap();
    assert!(dates(&w, "hears").is_empty());
    w.run_to(20_000).unwrap();
    assert_eq!(dates(&w, "hears"), [8_400, 8_400]);
    assert_eq!(get(&w, "t.q", "hits"), 2.0);
    no_gaps(&w);
}

#[test]
fn an_event_sets_off_the_next_one_through_its_own_pulse() {
    let carriers = json!({
        "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
        "ring": {"sends": {"v": "1"}, "speed": "10 m s^-1"}
    });
    let laws = json!([
        calls(),
        {"id": "echoes", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5", "do": [{"send": "ring", "with": {"v": "a.gets.hum.v*a.gain"}}]},
        {"id": "answers", "on": ["a"], "event": true, "when": "a.gets.ring.v>2.5", "do": [{"state": "a.ends", "by": "1"}]}
    ]);
    let nodes = json!({
        "p": caller(0.0),
        "q": at(34.0, json!({"par": {"gain": "3"}})),
        "r": at(54.0, json!({"state": {"ends": "0"}}))
    });
    let mut w = world(carriers, laws, nodes);
    w.run_to(100_000).unwrap();
    assert_eq!(dates(&w, "echoes"), [8_400]);
    assert_eq!(dates(&w, "answers"), [10_400]);
    no_gaps(&w);
}

#[test]
fn a_pulse_that_was_sent_before_there_was_a_hearer_is_not_heard() {
    let laws = json!([
        {"id": "calls", "on": ["a"], "every": "10 s", "at": "5 s", "do": [{"send": "hum", "with": {"v": "a.tone"}}]},
        hears()
    ]);
    let things = json!({"s": {"nodes": {"p": caller(0.0)}}, "t": {"nodes": {"q": hearer(34.0)}}});
    let c = checked(&hum(), &laws, &things);
    let mut w = empty(&c);
    w.place("s", &c.things["s"]).unwrap();
    w.run_to(6_000).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(20_000).unwrap();
    // The call at 5 s would have come at 8.4 s.
    assert_eq!(dates(&w, "hears"), [18_400]);
}

#[test]
fn what_arrives_at_one_ms_comes_in_the_order_of_nodes_and_carriers() {
    let carriers = json!({
        "alpha": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
        "beta": {"sends": {"v": "1"}, "speed": "10 m s^-1"}
    });
    // The names of the laws and the order of the sends say the opposite.
    let laws = json!([
        {"id": "calls", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [
            {"send": "beta", "with": {"v": "a.tone"}}, {"send": "alpha", "with": {"v": "a.tone"}}
        ]},
        {"id": "z_first", "on": ["a"], "event": true, "when": "a.gets.alpha.v>0.5", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "a_second", "on": ["a"], "event": true, "when": "a.gets.beta.v>0.5", "do": [{"state": "a.hits", "by": "1"}]}
    ]);
    let nodes = json!({"p": caller(0.0), "q": hearer(34.0), "r": hearer(-34.0)});
    let mut w = world(carriers, laws, nodes);
    w.run_to(20_000).unwrap();
    let heard = w.events().iter().filter(|e| e.law != "calls");
    let heard: Vec<(Ms, &str, &str)> = heard
        .map(|e| (e.at_ms, e.node.as_str(), e.law.as_str()))
        .collect();
    let want = [
        (8_400, "t.q", "z_first"),
        (8_400, "t.q", "a_second"),
        (8_400, "t.r", "z_first"),
        (8_400, "t.r", "a_second"),
    ];
    assert_eq!(heard, want);
}

// ---- lasting signals ----

#[test]
fn a_lasting_signal_starts_when_its_sender_is_placed() {
    let nodes = json!({"p": sounder(0.0, "2"), "q": hearer(34.0)});
    let c = checked(
        &hum(),
        &json!([sounds(), hears()]),
        &json!({"t": {"nodes": nodes}}),
    );
    for placed in [0, 7_000] {
        let mut w = empty(&c);
        w.run_to(placed).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        w.run_to(placed + 3_399).unwrap();
        assert_eq!(get(&w, "t.q", "gets.hum.v"), 0.0);
        w.run_to(placed + 3_400).unwrap();
        assert_eq!(get(&w, "t.q", "gets.hum.v"), 2.0);
        w.run_to(placed + 1_000_000).unwrap();
        assert_eq!(get(&w, "t.q", "gets.hum.v"), 2.0);
        assert_eq!(dates(&w, "hears"), [placed + 3_400]);
        no_gaps(&w);
    }
}

/// What is felt at `t.q` every second until `until`, without repetitions.
fn told(w: &mut World, word: &str, until: Ms) -> Vec<f64> {
    let mut all = Vec::new();
    for t in (1_000..=until).step_by(1_000) {
        w.run_to(t).unwrap();
        let x = get(w, "t.q", word);
        if all.last() != Some(&x) {
            all.push(x);
        }
    }
    all
}

#[test]
fn it_is_told_anew_at_every_tenth_until_it_has_faded_away() {
    let fades =
        json!({"id": "fades", "on": ["a"], "do": [{"state": "a.loud", "by": "-a.up*a.loud"}]});
    let fading = at(
        0.0,
        json!({"state": {"loud": "1"}, "par": {"up": "0.01 s^-1"}}),
    );
    let nodes = json!({"p": fading, "q": hearer(0.01)});
    let mut w = world(hum(), json!([sounds(), fades, hears()]), nodes);
    let all = told(&mut w, "gets.hum.v", 1_000_000);
    assert_eq!(all[0], 1.0);
    for pair in all.windows(2) {
        // A step may change it by 25 % more.
        let size = pair[0];
        let change = pair[0] - pair[1];
        assert!(change > 0.1 * size, "{pair:?}");
        assert!(change < 0.351 * size, "{pair:?}");
    }
    let small = all.iter().filter(|x| **x < 0.1).count();
    // After 1000 s it is at e^-10.
    assert!(small > 10, "{all:?}");
    // Only what is below 1e-9 of the peak, which is 1, is counted against that. What is left stays so, on either side of 0.
    w.run_to(10_000_000).unwrap();
    let last = get(&w, "t.q", "gets.hum.v");
    assert!(last.abs() <= 1.1e-10, "{last}");
}

#[test]
fn what_changes_fast_makes_steps_short() {
    // No store moves; only the clock says how loud it is.
    let law = json!({"id": "sounds", "on": ["a"], "num": {"s1": "1 s"}, "do": [{"send": "hum", "with": {"v": "a.loud+a.age/s1"}}]});
    let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(0.01)});
    let mut w = world(hum(), json!([law, hears()]), nodes);
    for t in (10..=1_000).step_by(10) {
        w.run_to(t * 1_000).unwrap();
        // Up to 10 % is not told, and a step may change it by 25 %.
        let share = get(&w, "t.q", "gets.hum.v") / (1.0 + t as f64);
        assert!((0.67..=1.0).contains(&share), "{share} at {t} s");
    }
    assert!(w.work().0 < 500, "{} steps", w.work().0);
}

#[test]
fn it_stops_when_its_row_rests() {
    let laws = json!([
        {"id": "sounds", "on": ["a"], "when": "a.loud>0.5", "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
        {"id": "sinks", "on": ["a"], "do": [{"state": "a.loud", "by": "-a.up"}]},
        hears(),
        {"id": "hush", "on": ["a"], "event": true, "when": "a.gets.hum.v<0.1 and a.hits>0.5", "do": [{"state": "a.hits", "by": "1"}]}
    ]);
    let sinking = at(
        0.0,
        json!({"state": {"loud": "1.5"}, "par": {"up": "0.1 s^-1"}}),
    );
    let mut w = world(hum(), laws, json!({"p": sinking, "q": hearer(34.0)}));
    w.run_to(100_000).unwrap();
    assert_eq!(dates(&w, "hears"), [3_400]);
    // It is at 0.5 after 10 s, and nothing is left of the sound 3.4 s later.
    let [end] = dates(&w, "hush")[..] else {
        panic!("{:?}", w.events());
    };
    assert!((13_400..=13_402).contains(&end), "{end}");
    assert_eq!(get(&w, "t.q", "gets.hum.v"), 0.0);
    no_gaps(&w);
}

#[test]
fn a_gate_that_opens_twice_is_heard_twice() {
    // Open from 0 s to 50 s and from 100 s to 150 s.
    let laws = json!([
        {"id": "sounds", "on": ["a"], "when": "sin(2*pi*w.round)>0", "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
        hears()
    ]);
    let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(34.0)});
    let mut w = world(hum(), laws, nodes);
    let felt = |w: &World| get(w, "t.q", "gets.hum.v");
    for (t, want) in [
        (50_000, 1.0),
        (55_000, 0.0),
        (100_000, 0.0),
        (105_000, 1.0),
        (155_000, 0.0),
    ] {
        w.run_to(t).unwrap();
        assert_eq!(felt(&w), want, "at {t} ms");
    }
    let [one, two] = dates(&w, "hears")[..] else {
        panic!("{:?}", w.events());
    };
    assert!((3_400..=3_402).contains(&one), "{one}");
    assert!((103_400..=103_402).contains(&two), "{two}");
}

#[test]
fn who_comes_later_hears_what_lasts() {
    let things =
        json!({"s": {"nodes": {"p": sounder(0.0, "1")}}, "t": {"nodes": {"q": hearer(34.0)}}});
    let c = checked(&hum(), &json!([sounds(), hears()]), &things);
    let mut w = empty(&c);
    w.place("s", &c.things["s"]).unwrap();
    w.run_to(50_000).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(1_000_000).unwrap();
    assert_eq!(dates(&w, "hears"), [53_400]);
    assert_eq!(get(&w, "t.q", "gets.hum.v"), 1.0);
}

#[test]
fn who_comes_later_is_told_how_things_are_now_and_not_at_the_last_step() {
    // What p holds goes down by 1 J in a second, and the carrier reads it. Another one has heard p all the time, 100 km away.
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "reads": {"a.held": "J"}, "num": {"j1": "1 J"}, "speed": "10 m s^-1",
        "feel": {"v": "v", "left": "v*a.held/j1"}
    }});
    let loses = json!({"id": "loses", "on": ["a"], "do": [{"energy": "1 W", "from": "a.held", "to": "a.load"}]});
    let mut p = sounder(0.0, "1");
    p["energy"] = json!({"held": "1e6 J", "load": "0 J"});
    let things = json!({
        "s": {"nodes": {"p": p, "r": hearer(100_000.0)}},
        "t": {"nodes": {"q": hearer(100.0)}}
    });
    let c = checked(&carriers, &json!([sounds(), hears(), loses]), &things);
    let run = |opens: bool| {
        let mut w = empty(&c);
        w.place("s", &c.things["s"]).unwrap();
        w.run_to(500_500).unwrap();
        if opens {
            w.look(600_000).unwrap();
            w = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
        }
        w.place("t", &c.things["t"]).unwrap();
        w.run_to(510_499).unwrap();
        assert_eq!(get(&w, "t.q", "gets.hum.left"), 0.0);
        w.run_to(510_500).unwrap();
        w
    };
    let w = run(false);
    let left = get(&w, "t.q", "gets.hum.left");
    // A store fades by its law: with 1e6 J, of which 0.01 of the scale is 10 J, a share of 1e-5 of the 500.5 J stays.
    let held = 1e6 - 500.5 * (1.0 - 1e-5);
    assert!((left - held).abs() < 1e-5, "{left}");
    assert_eq!(run(true).save().unwrap(), w.save().unwrap());
    no_gaps(&w);
    closes(&w);
}

#[test]
fn several_add_up_or_the_strongest_counts() {
    let carriers = json!({
        "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
        "shine": {"sends": {"v": "1"}, "speed": "10 m s^-1", "joins": "max"}
    });
    let laws = json!([
        {"id": "sounds", "on": ["a"], "do": [
            {"send": "hum", "with": {"v": "a.loud"}}, {"send": "shine", "with": {"v": "a.loud"}}
        ]},
        hears(),
        {"id": "sees", "on": ["a"], "event": true, "when": "a.gets.shine.v>0.5", "do": [{"state": "a.hits", "by": "1"}]}
    ]);
    let nodes = json!({"p": sounder(0.0, "2"), "q": hearer(34.0), "r": sounder(64.0, "3")});
    let mut w = world(carriers, laws, nodes);
    let felt = |w: &World| ["hum", "shine"].map(|c| get(w, "t.q", &format!("gets.{c}.v")));
    // The louder one is 30 m away.
    w.run_to(3_000).unwrap();
    assert_eq!(felt(&w), [3.0, 3.0]);
    w.run_to(3_400).unwrap();
    assert_eq!(felt(&w), [5.0, 3.0]);
    w.set("t.r", "loud", &Quantity::plain(0.0)).unwrap();
    w.run_to(6_400).unwrap();
    assert_eq!(felt(&w), [2.0, 2.0]);
}

#[test]
fn news_overtakes_older_news() {
    // The louder, the faster.
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "num": {"v0": "1 m s^-1"}, "speed": "v*v0"}});
    let run = |first: &str, set_ms: Ms, second: f64| {
        let nodes = json!({"p": sounder(0.0, first), "q": hearer(10.0)});
        let mut w = world(carriers.clone(), json!([sounds(), hears()]), nodes);
        w.run_to(set_ms).unwrap();
        w.set("t.p", "loud", &Quantity::plain(second)).unwrap();
        w
    };
    let felt = |w: &mut World, t: Ms| {
        w.run_to(t).unwrap();
        get(w, "t.q", "gets.hum.v")
    };
    // The first would come at 10 s, the second comes at 2 s and stays.
    let mut w = run("1", 1_000, 10.0);
    let all = [1_999, 2_000, 9_999, 10_000, 100_000].map(|t| felt(&mut w, t));
    assert_eq!(all, [0.0, 10.0, 10.0, 10.0, 10.0]);
    // Older news that comes earlier is heard until then.
    let mut w = run("10", 500, 1.0);
    let all = [999, 1_000, 10_499, 10_500, 100_000].map(|t| felt(&mut w, t));
    assert_eq!(all, [0.0, 10.0, 10.0, 1.0, 1.0]);
}

const UNDER_WAY: &str = "~out.E.under way/rays";

const END_MS: Ms = 120_000;

/// Instants at which something is sent or arrives, the ms beside them, and others.
const STOPS: [Ms; 14] = [
    0, 1, 1_999, 2_000, 2_032, 3_000, 3_001, 6_399, 6_400, 11_257, 24_000, 58_334, 80_123, 119_999,
];

mod who_goes_by_hears_somebody_who_was_put_i;
use who_goes_by_hears_somebody_who_was_put_i::*;

mod crowd;
use crowd::*;
