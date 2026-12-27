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

#[test]
fn a_node_that_sends_on_what_it_hears_is_heard() {
    let carriers = json!({
        "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
        "ring": {"sends": {"v": "1"}, "speed": "10 m s^-1"}
    });
    let laws = json!([
        sounds(),
        {"id": "relays", "on": ["a"], "do": [{"send": "ring", "with": {"v": "a.gets.hum.v*a.gain"}}]},
        {"id": "answers", "on": ["a"], "event": true, "when": "a.gets.ring.v>0.5", "do": [{"state": "a.ends", "by": "1"}]}
    ]);
    let nodes = json!({
        "p": sounder(0.0, "2"),
        "q": at(34.0, json!({"par": {"gain": "3"}})),
        "r": at(54.0, json!({"state": {"ends": "0"}}))
    });
    let mut w = world(carriers, laws, nodes);
    let felt = |w: &mut World, t: Ms| {
        w.run_to(t).unwrap();
        get(w, "t.r", "gets.ring.v")
    };
    assert_eq!([5_399, 5_400].map(|t| felt(&mut w, t)), [0.0, 6.0]);
    w.run_to(10_000).unwrap();
    w.set("t.p", "loud", &Quantity::plain(0.0)).unwrap();
    assert_eq!([15_399, 15_400].map(|t| felt(&mut w, t)), [6.0, 0.0]);
    assert_eq!(dates(&w, "answers"), [5_400]);
}

// ---- how far, and which way ----

/// `t.q` moves as `moves` says and hears `feel` from the origin. Only what it hears keeps its steps short: none may change the way by more than
/// a quarter, which is 2.5 times the `step` of the carrier.
fn walker(moves: Value, feel: &str, y: &str) -> World {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "feel": {"near": feel}}});
    let laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>100", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "moves", "on": ["a"], "do": moves}
    ]);
    let q = json!({
        "state": {"x": "10 m", "y": y, "hits": "0"},
        "par": {"z": "0 m", "vx": "1 m s^-1", "up": "0.05 s^-1"}
    });
    world(carriers, laws, json!({"p": sounder(0.0, "1"), "q": q}))
}

#[test]
fn who_walks_away_is_told_anew_by_the_distance() {
    let mut w = walker(json!([{"state": "a.x", "by": "a.vx"}]), "v*(10 m/r)", "0 m");
    let mut all = Vec::new();
    for t in 1..=50 {
        w.run_to(t * 1_000).unwrap();
        let felt = get(&w, "t.q", "gets.hum.near");
        // He was told at most a tenth of the way and one step ago: 1.1 x 1.25.
        let share = felt / (10.0 / (10.0 + t as f64));
        assert!((0.999..1.38).contains(&share), "{share} at {t} s");
        if all.last() != Some(&felt) {
            all.push(felt);
        }
    }
    // Six times as far, by a factor of 1.1 to 1.375 at a time.
    assert!((5..=20).contains(&all.len()), "{all:?}");
    no_gaps(&w);
}

#[test]
fn who_walks_around_is_told_anew_by_the_direction() {
    let circle = json!([
        {"state": "a.x", "by": "-a.up*a.y"},
        {"state": "a.y", "by": "a.up*a.x"}
    ]);
    let mut w = walker(circle, "v*dx/r", "0 m");
    let mut all = Vec::new();
    for t in 1..=120 {
        w.run_to(t * 1_000).unwrap();
        // Where he is now, and not at the end of his last step.
        let now = w.look(t * 1_000).unwrap();
        let (x, y) = (get(&now, "t.q", "x"), get(&now, "t.q", "y"));
        let r = math::sqrt(x * x + y * y);
        assert!((r - 10.0).abs() < 0.5, "{r} m at {t} s");
        let felt = get(&w, "t.q", "gets.hum.near");
        // Turned by a tenth and by one step of a quarter since.
        assert!((felt - x / r).abs() < 0.38, "{felt} at {t} s: {x} of {r} m");
        if all.last() != Some(&felt) {
            all.push(felt);
        }
    }
    // 6 rad, 0.1 to 0.35 at a time.
    assert!((15..=70).contains(&all.len()), "{all:?}");
    no_gaps(&w);
}

/// `t.p` sounds at the origin and `t.q` hears 5 km to the west of it and 1 m to the side. Each goes east at its speed in m/s; one with
/// the speed 0 has no speed at all. Nothing else happens, so nothing else makes a step short.
fn passers(p_speed: f64, q_speed: f64) -> World {
    let carriers = json!({"hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "feel": {"near": "v*(10 m/r)"}}});
    let laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "moves", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]}
    ]);
    let goes = |mut node: Value, speed: f64| {
        if speed != 0.0 {
            let x = node["par"].as_object_mut().unwrap().remove("x").unwrap();
            node["state"]["x"] = x;
            node["par"]["vx"] = json!(format!("{speed} m s^-1"));
        }
        node
    };
    let mut q = hearer(-5_000.0);
    q["par"]["y"] = json!("1 m");
    let nodes = json!({"p": goes(sounder(0.0, "1"), p_speed), "q": goes(q, q_speed)});
    world(carriers, laws, nodes)
}

#[test]
fn who_passes_after_a_long_quiet_time_is_heard() {
    // He is felt as more than 0.5 within 20 m, and must be told of before the two meet.
    for (p_speed, q_speed, near_ms, meet_ms) in [
        (0.0, 1.0, 4_980_000, 5_000_000),
        (-1.0, 0.0, 4_980_000, 5_000_000),
        (-1.0, 1.0, 2_490_000, 2_500_000),
    ] {
        let mut w = passers(p_speed, q_speed);
        w.run_to(10_000_000).unwrap();
        let heard = dates(&w, "hears");
        let [once] = heard[..] else {
            panic!("{heard:?} at {p_speed} and {q_speed} m/s");
        };
        assert!((near_ms..meet_ms).contains(&once), "{once}");
        // Afterwards he is far away again, and is felt so: told at most a tenth of the way and one step of each ago.
        let far = (q_speed - p_speed) * 10_000.0 - 5_000.0;
        let share = get(&w, "t.q", "gets.hum.near") / (10.0 / far);
        assert!((0.999..1.8).contains(&share), "{share}");
        assert!(w.work().0 < 1_000, "{} steps", w.work().0);
        no_gaps(&w);
    }
}

#[test]
fn who_goes_by_hears_somebody_who_was_put_in_his_way_at_once() {
    // t.p stands 1000 km away, so t.q makes long steps. At 1000 s an event or a hand puts it 500 m before him.
    let carriers = json!({"hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "feel": {"near": "v*(10 m/r)"}}});
    let mut laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "moves", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]}
    ]);
    let nodes = json!({
        "p": {"state": {"loud": "1", "x": "1e6 m"}, "par": {"y": "0 m", "z": "0 m"}},
        "q": {"state": {"hits": "0", "x": "-5000 m"}, "par": {"y": "1 m", "z": "0 m", "vx": "1 m s^-1"}}
    });
    let check_heard = |w: &World| {
        let heard = dates(w, "hears");
        let [once] = heard[..] else {
            panic!("{heard:?}");
        };
        assert!((1_480_000..1_500_000).contains(&once), "{once}");
        no_gaps(w);
    };

    let mut by_hand = world(carriers.clone(), laws.clone(), nodes.clone());
    by_hand.run_to(1_000_000).unwrap();
    let place = Quantity {
        value: -3_500.0,
        dim: by_hand.book().units.parse("m").unwrap(),
    };
    by_hand.set("t.p", "x", &place).unwrap();
    by_hand.run_to(10_000_000).unwrap();
    check_heard(&by_hand);

    let jumps = json!({"id": "jumps", "on": ["a"], "every": "100000 s", "at": "1000 s", "when": "a.loud>0", "do": [{"state": "a.x", "by": "-1003500 m"}]});
    laws.as_array_mut().unwrap().push(jumps);
    let start = world(carriers, laws, nodes);
    let mut once = start.clone();
    once.run_to(10_000_000).unwrap();
    check_heard(&once);
    let want = once.save().unwrap();
    for t in [999_999, 1_000_000, 1_000_001, 1_300_000] {
        let mut w = start.clone();
        w.run_to(t).unwrap();
        w.look(t + 600_000).unwrap();
        let mut again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
        for w in [&mut w, &mut again] {
            w.run_to(10_000_000).unwrap();
            assert_eq!(w.save().unwrap(), want, "{t} ms");
        }
    }
}

#[test]
fn two_who_go_together_do_not_make_steps_short() {
    // One law moves both, so they are stepped together; the way between them stays 10 m.
    let carriers = json!({"hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "feel": {"near": "v*(10 m/r)"}}});
    let laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "moves", "on": ["a", "b"], "do": [{"state": "a.x", "by": "a.vx"}, {"state": "b.x", "by": "a.vx"}]}
    ]);
    let p = json!({"state": {"loud": "1", "x": "0 m"}, "par": {"y": "0 m", "z": "0 m", "vx": "1 m s^-1"}});
    let q = json!({"state": {"hits": "0", "x": "10 m"}, "par": {"y": "0 m", "z": "0 m"}});
    let t = json!({"nodes": {"p": p, "q": q}, "links": [{"a": "p", "b": "q"}]});
    let c = checked(&carriers, &laws, &json!({ "t": t }));
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(10_000_000).unwrap();
    assert!((get(&w, "t.q", "gets.hum.near") - 1.0).abs() < 1e-6);
    assert!(w.work().0 < 100, "{} steps", w.work().0);
    no_gaps(&w);
}

#[test]
fn slices_looks_and_openings_change_no_bit_of_two_who_pass_each_other() {
    // The two are stepped apart, and the way between them hangs on both.
    let mut once = passers(-1.0, 1.7);
    once.run_to(4_000_000).unwrap();
    let want = once.save().unwrap();
    let (mut sliced, mut opened) = (passers(-1.0, 1.7), passers(-1.0, 1.7));
    let book = Arc::new(opened.book().clone());
    // They meet at about 1852 s.
    for t in (0..4_000_000).step_by(37_037) {
        sliced.run_to(t).unwrap();
        sliced.look(t + 50_000).unwrap();
        opened.run_to(t).unwrap();
        opened = World::load(Arc::clone(&book), &opened.save().unwrap()).unwrap();
    }
    sliced.run_to(4_000_000).unwrap();
    opened.run_to(4_000_000).unwrap();
    assert_eq!(sliced.save().unwrap(), want);
    assert_eq!(opened.save().unwrap(), want);
}

#[test]
fn what_is_too_faint_is_nothing() {
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v*(10 m/r)^2"}, "least": {"near": 0.5}
    }});
    let laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.1", "do": [{"state": "a.hits", "by": "1"}]}
    ]);
    let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(10.0), "r": hearer(20.0)});
    let mut w = world(carriers, laws, nodes);
    w.run_to(100_000).unwrap();
    assert_eq!(get(&w, "t.q", "gets.hum.near"), 1.0);
    assert_eq!(get(&w, "t.r", "gets.hum.near"), 0.0);
    // Louder: a quarter of 4 comes to the far one. Then it is too faint for him again, after the 2 s that it takes.
    w.set("t.p", "loud", &Quantity::plain(4.0)).unwrap();
    w.run_to(102_000).unwrap();
    assert_eq!(get(&w, "t.r", "gets.hum.near"), 1.0);
    w.set("t.p", "loud", &Quantity::plain(1.0)).unwrap();
    w.run_to(103_999).unwrap();
    assert_eq!(get(&w, "t.r", "gets.hum.near"), 1.0);
    w.run_to(104_000).unwrap();
    assert_eq!(get(&w, "t.r", "gets.hum.near"), 0.0);
    no_gaps(&w);
}

#[test]
fn what_is_outside_its_range_is_not_heard_and_a_gap() {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "within": {"v": [0.5, 10]}}});
    let nodes = json!({"p": sounder(0.0, "20"), "q": hearer(34.0)});
    let mut w = world(carriers, json!([sounds(), hears()]), nodes);
    w.run_to(10_000).unwrap();
    let gap = "carrier hum range v t.p: hum: v = 20 is outside 0.5..10, sent by t.p";
    assert_eq!(gaps(&w), [gap]);
    assert_eq!(get(&w, "t.q", "gets.hum.v"), 0.0);
    // Within it all is well, and silence is never outside.
    w.set("t.p", "loud", &Quantity::plain(5.0)).unwrap();
    w.run_to(20_000).unwrap();
    assert_eq!(get(&w, "t.q", "gets.hum.v"), 5.0);
    w.set("t.p", "loud", &Quantity::plain(0.0)).unwrap();
    w.run_to(30_000).unwrap();
    assert_eq!(get(&w, "t.q", "gets.hum.v"), 0.0);
    assert_eq!(gaps(&w), [gap]);
}

#[test]
fn a_gap_of_one_hides_none_of_another() {
    // Two who send outside the range, and one who would hear both.
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "within": {"v": [0.5, 10]}}});
    let nodes = json!({"p": sounder(0.0, "20"), "q": hearer(34.0), "r": sounder(50.0, "30")});
    let mut w = world(carriers, json!([sounds(), hears()]), nodes);
    w.run_to(10_000).unwrap();
    let want = [("t.p", 20), ("t.r", 30)].map(|(from, v)| {
        format!("carrier hum range v {from}: hum: v = {v} is outside 0.5..10, sent by {from}")
    });
    assert_eq!(gaps(&w), want);

    // Two hearers without a place.
    let deaf = json!({"state": {"hits": "0"}});
    let nodes = json!({"p": sounder(0.0, "1"), "q": deaf.clone(), "r": deaf});
    let mut w = world(hum(), json!([sounds(), hears()]), nodes);
    w.run_to(10_000).unwrap();
    let want = ["t.q", "t.r"].map(|n| {
        format!(
            "carrier hum no place {n}: {n} has no x, y, z, so nothing can come from it or to it"
        )
    });
    assert_eq!(gaps(&w), want);

    // What is felt has no number, at each of two distances.
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "sqrt(v-2)"}}});
    let hears = json!({"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.hits", "by": "1"}]});
    let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(10.0), "r": hearer(20.0)});
    let mut w = world(carriers, json!([sounds(), hears]), nodes);
    w.run_to(10_000).unwrap();
    let sorts: Vec<&str> = w.gaps().map(|g| g.note.sort.as_str()).collect();
    assert_eq!(sorts, ["math near t.p t.q", "math near t.p t.r"]);
}

#[test]
fn without_a_speed_it_never_arrives() {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "reads": {"a.wind": "m s^-1"}, "speed": "a.wind"}});
    let mut p = sounder(0.0, "1");
    p["par"]["wind"] = json!("0 m s^-1");
    let nodes = json!({"p": p, "q": hearer(34.0)});
    let mut w = world(carriers, json!([sounds(), hears()]), nodes);
    w.run_to(1_000_000_000).unwrap();
    assert!(w.events().is_empty());
    assert_eq!(on_the_way(&w), 0);
    no_gaps(&w);
}

#[test]
fn who_has_no_place_is_not_heard_and_hears_nothing() {
    let nowhere = json!({"state": {"loud": "1"}});
    let deaf = json!({"state": {"hits": "0"}});
    for (p, q, lacks) in [
        (sounder(0.0, "1"), deaf, "t.q"),
        (nowhere, hearer(34.0), "t.p"),
    ] {
        let nodes = json!({"p": p, "q": q});
        let mut w = world(hum(), json!([sounds(), hears()]), nodes);
        w.run_to(10_000).unwrap();
        let gap = format!(
            "carrier hum no place {lacks}: {lacks} has no x, y, z, so nothing can come from it or to it"
        );
        assert_eq!(gaps(&w), [gap]);
        assert!(w.events().is_empty());
    }
}

// ---- energy ----

/// A flash of 4 J out of a store of 10 J, 34 m away from who takes `share` of what arrives.
fn flash(share: &str) -> World {
    let carriers =
        json!({"rays": {"sends": {"E": "J"}, "speed": "10 m s^-1", "carries": "energy"}});
    let laws = json!([
        {"id": "flashes", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [
            {"send": "rays", "with": {"E": "a.load"}, "energy": "a.load", "from": "a.held"}
        ]},
        {"id": "takes", "on": ["a"], "event": true, "when": "a.gets.rays.E>0 J", "do": [
            {"energy": format!("{share}*a.gets.rays.E"), "from": "rays", "to": "a.held"}
        ]}
    ]);
    let nodes = json!({
        "p": at(0.0, json!({"par": {"load": "4 J"}, "energy": {"held": "10 J"}})),
        "q": at(34.0, json!({"energy": {"held": "0 J"}}))
    });
    world(carriers, laws, nodes)
}

const UNDER_WAY: &str = "~out.E.under way/rays";

#[test]
fn energy_waits_under_way_until_somebody_takes_it() {
    let mut w = flash("1");
    for (t, sender, way, taker) in [
        (4_999, 10.0, 0.0, 0.0),
        (5_000, 6.0, 4.0, 0.0),
        (8_399, 6.0, 4.0, 0.0),
        (8_400, 6.0, 0.0, 4.0),
        (100_000, 6.0, 0.0, 4.0),
    ] {
        w.run_to(t).unwrap();
        let got = [
            get(&w, "t.p", "held"),
            account(&w, UNDER_WAY),
            get(&w, "t.q", "held"),
        ];
        assert_eq!(got, [sender, way, taker], "at {t} ms");
        closes(&w);
    }
    no_gaps(&w);
}

#[test]
fn a_row_whose_value_has_no_number_gives_nothing_and_begins_at_its_ms() {
    // tone rises from -1 by 0.1 in a second, so what is sent has a number from 10 s on.
    let carriers =
        json!({"rays": {"sends": {"P": "W"}, "speed": "10 m s^-1", "carries": "energy"}});
    let laws = json!([
        {"id": "shines", "on": ["a"], "do": [
            {"send": "rays", "with": {"P": "(1+sqrt(a.tone))*1 W"}, "energy": "1 W", "from": "a.held"}
        ]},
        {"id": "rises", "on": ["a"], "do": [{"state": "a.tone", "by": "a.up"}]},
        {"id": "sees", "on": ["a"], "event": true, "when": "a.gets.rays.P>0.5 W", "do": [{"state": "a.hits", "by": "1"}]}
    ]);
    let p = at(
        0.0,
        json!({"state": {"tone": "-1"}, "par": {"up": "0.1 s^-1"}, "energy": {"held": "10 J"}}),
    );
    let mut w = world(carriers, laws, json!({"p": p, "q": hearer(34.0)}));
    w.run_to(9_000).unwrap();
    let there = w.look(9_000).unwrap();
    assert_eq!(get(&there, "t.p", "held"), 10.0);
    assert_eq!(account(&there, UNDER_WAY), 0.0);
    let told = gaps(&there);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("shines@t.p math: "), "{told:?}");

    w.run_to(14_000).unwrap();
    let seen = dates(&w, "sees");
    assert!(
        matches!(seen[..], [t] if (13_400..=13_402).contains(&t)),
        "{seen:?}"
    );
    let there = w.look(14_000).unwrap();
    let held = get(&there, "t.p", "held");
    // Near its end a store gives a little less: at 10 J 1 %.
    assert!((held - 6.0).abs() < 0.1, "{held}");
    closes(&there);
}

#[test]
fn to_take_more_than_was_sent_is_a_gap() {
    let mut w = flash("2");
    w.run_to(100_000).unwrap();
    assert_eq!(get(&w, "t.q", "held"), 8.0);
    assert_eq!(account(&w, UNDER_WAY), -4.0);
    let first: Vec<Ms> = w.gaps().map(|g| g.first_ms).collect();
    assert_eq!(first, [8_400]);
    let gap = format!("{UNDER_WAY} overdrawn: more was taken from it than was sent");
    assert_eq!(gaps(&w), [gap]);
    closes(&w);
}

/// 1 W for as long as it runs, and one 10 m away who takes this share of what arrives. The two are stepped apart.
fn beam(share: &str, tol: f64) -> World {
    let carriers =
        json!({"rays": {"sends": {"P": "W"}, "speed": "10 m s^-1", "carries": "energy"}});
    let laws = json!([
        {"id": "shines", "on": ["a"], "do": [
            {"send": "rays", "with": {"P": "a.loud*1 W"}, "energy": "a.loud*1 W", "from": "a.held"}
        ]},
        {"id": "warms", "on": ["a"], "do": [{"energy": "a.gain*a.gets.rays.P", "from": "rays", "to": "a.held"}]}
    ]);
    let nodes = json!({
        "p": at(0.0, json!({"par": {"loud": "1"}, "energy": {"held": "1e6 J"}})),
        "q": at(10.0, json!({"par": {"gain": share}, "energy": {"held": "0 J"}}))
    });
    let c = checked(&carriers, &laws, &json!({"t": {"nodes": nodes}}));
    let mut w = World::new(Arc::new(c.book.clone().unwrap()), tol).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    w
}

#[test]
fn who_takes_less_than_a_beam_brings_is_no_gap_however_the_steps_lie() {
    for tol in [World::TOLERANCE, 0.001] {
        let mut once = beam("0.9", tol);
        once.run_to(100_000).unwrap();
        let end = once.look(100_000).unwrap();
        no_gaps(&once);
        no_gaps(&end);
        // 99 s of it have arrived.
        let taken = get(&end, "t.q", "held");
        assert!((taken - 89.1).abs() < 0.01, "{taken}");
        closes(&end);
        for at_ms in [999, 1_000, 1_001, 1_500, 5_000, 40_000] {
            let mut w = beam("0.9", tol);
            w.run_to(at_ms).unwrap();
            no_gaps(&w.look(at_ms).unwrap());
            let mut again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
            no_gaps(&again.look(at_ms + 1).unwrap());
            again.run_to(100_000).unwrap();
            assert_eq!(again.save().unwrap(), once.save().unwrap(), "{at_ms} ms");
        }
    }
}

#[test]
fn who_takes_more_than_a_beam_brings_is_told_of_when_it_is_too_much() {
    // 1.1 W from 1 s on against 1 W from the start: too much from 11 s on.
    for tol in [World::TOLERANCE, 0.001] {
        let w = beam("1.1", tol);
        no_gaps(&w.look(10_900).unwrap());
        let end = w.look(100_000).unwrap();
        let gap = format!("{UNDER_WAY} overdrawn: more was taken from it than was sent");
        assert_eq!(gaps(&end), [gap]);
        assert!(end.gaps().all(|g| g.first_ms >= 11_000));
        closes(&end);
    }
}

// ---- the same bits ----

/// A sound that fades and stops, calls into it, a node that sends on what it hears, a walker, and flashes with energy.
fn crowd(turned: bool) -> (Checked, World) {
    let carriers = json!({
        "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v*(30 m/(r+1 m))"}},
        "ring": {"sends": {"v": "1"}, "speed": "7 m s^-1"},
        "rays": {"sends": {"E": "J"}, "speed": "1000 m s^-1", "carries": "energy"}
    });
    let mut laws = vec![
        json!({"id": "fades", "on": ["a"], "do": [{"state": "a.loud", "by": "-a.up*a.loud"}]}),
        json!({"id": "sounds", "on": ["a"], "when": "a.loud>0.3 and sin(2*pi*w.round)>-0.5", "do": [
            {"send": "hum", "with": {"v": "a.loud*(2+sin(2*pi*w.round))"}}
        ]}),
        json!({"id": "calls", "on": ["a"], "every": "7 s", "at": "3 s", "do": [{"send": "hum", "with": {"v": "a.tone"}}]}),
        json!({"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>4", "do": [{"state": "a.hits", "by": "1"}]}),
        json!({"id": "relays", "on": ["a"], "do": [{"send": "ring", "with": {"v": "a.gets.hum.near*a.gain"}}]}),
        json!({"id": "answers", "on": ["a"], "event": true, "when": "a.gets.ring.v>1", "do": [{"state": "a.ends", "by": "1"}]}),
        json!({"id": "walks", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]}),
        json!({"id": "flashes", "on": ["a"], "every": "11 s", "at": "2 s", "do": [
            {"send": "rays", "with": {"E": "a.load"}, "energy": "a.load", "from": "a.held"}
        ]}),
        json!({"id": "takes", "on": ["a"], "event": true, "when": "a.gets.rays.E>0 J", "do": [
            {"energy": "0.3*a.gets.rays.E", "from": "rays", "to": "a.held"}
        ]}),
    ];
    if turned {
        laws.reverse();
    }
    let nodes = json!({
        "p": at(0.0, json!({"state": {"loud": "1"}, "par": {"up": "0.02 s^-1", "tone": "5"}})),
        "q": at(34.0, json!({"par": {"gain": "3"}, "state": {"hits": "0"}})),
        "r": {
            "state": {"x": "20 m", "ends": "0", "hits": "0"}, "energy": {"held": "0 J"},
            "par": {"y": "3 m", "z": "0 m", "vx": "0.7 m s^-1"}
        },
        "s": at(50.0, json!({"par": {"load": "0.1 J"}, "energy": {"held": "10 J"}}))
    });
    let c = checked(
        &carriers,
        &Value::from(laws),
        &json!({"t": {"nodes": nodes}}),
    );
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    (c, w)
}

const END_MS: Ms = 120_000;

/// Instants at which something is sent or arrives, the ms beside them, and others.
const STOPS: [Ms; 14] = [
    0, 1, 1_999, 2_000, 2_032, 3_000, 3_001, 6_399, 6_400, 11_257, 24_000, 58_334, 80_123, 119_999,
];

#[test]
fn slices_looks_openings_and_another_order_of_rows_change_no_bit() {
    let (_, mut once) = crowd(false);
    once.run_to(END_MS).unwrap();
    closes(&once);
    for (law, least) in [
        ("calls", 10),
        ("hears", 10),
        ("answers", 1),
        ("flashes", 5),
        ("takes", 5),
    ] {
        let n = dates(&once, law).len();
        assert!(n >= least, "{law}: {n}");
    }
    let want = once.save().unwrap();

    for turned in [false, true] {
        let (_, mut sliced) = crowd(turned);
        for t in STOPS {
            sliced.run_to(t).unwrap();
            let seen = sliced.look(t + 5_000).unwrap();
            closes(&seen);
            closes(&sliced);
        }
        sliced.run_to(END_MS).unwrap();
        assert_eq!(sliced.save().unwrap(), want, "turned: {turned}");
        assert_eq!(sliced.events(), once.events());

        let (c, mut opened) = crowd(turned);
        let book = Arc::new(c.book.unwrap());
        for t in STOPS {
            opened.run_to(t).unwrap();
            let text = opened.save().unwrap();
            opened = World::load(Arc::clone(&book), &text).unwrap();
            assert_eq!(opened.save().unwrap(), text, "at {t} ms");
        }
        opened.run_to(END_MS).unwrap();
        assert_eq!(opened.save().unwrap(), want, "turned: {turned}");
    }
}

#[test]
fn a_look_tells_nobody_anything() {
    let (_, mut w) = crowd(false);
    w.run_to(4_000).unwrap();
    let (before, work) = (w.save().unwrap(), w.work());
    w.look(50_000).unwrap();
    assert_eq!((w.save().unwrap(), w.work()), (before, work));
}
