//! Attempts to make the kernel wrong silently with signals. Whatever the books say: the right number, a refusal, or a gap with a name; the
//! books close, nothing panics, and a run comes to its end.
//!
//! The numbers were worked out by hand: a distance divided by a speed, in whole ms.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::sync::Arc;
use we_laws::run::{Ms, Why, MAX_MS};
use we_laws::{check, Checked, Quantity, Sources, World};

/// A book with these carriers and laws, and these things.
fn sources(carriers: &Value, laws: &Value, things: &Value) -> Checked {
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {
            "x": ["m", "east"],
            "y": ["m", "north"],
            "z": ["m", "up"],
            "vx": ["m s^-1", "how fast it goes east"],
            "wind": ["m s^-1", "how fast the air goes"],
            "loud": ["1", "how loud it is all the time"],
            "tone": ["1", "how loud a call is"],
            "gain": ["1", "how much louder it is sent on"],
            "sway": ["1", "a number that nothing changes"],
            "hits": ["1", "how often something was heard"],
            "ends": ["1", "what was heard last"],
            "load": ["J", "what is sent away"],
            "held": ["J", "what is stored"],
            "drain": ["W", "what is sent away in a second"]
        },
        "kinds": {
            "ore": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "ash": {"of": {"e": 1}, "h": "-2e5 J kg^-1", "c_p": "1000 J kg^-1 K^-1"}
        },
        "reactions": [{"id": "r1", "by": ["turns"], "turn": {"ore": -1, "ash": 1}}],
        "carriers": carriers,
        "laws": laws
    });
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    check(&s, false)
}

/// The same for the thing `t` with these nodes and links.
fn thing(carriers: &Value, laws: &Value, t: &Value) -> Checked {
    // The one reaction needs its law.
    let mut laws = laws.as_array().unwrap().clone();
    if laws.iter().all(|l| l["id"] != "turns") {
        laws.push(json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]}));
    }
    let c = sources(carriers, &Value::from(laws), &json!({ "t": t }));
    assert!(c.ok(), "{:?}", c.first_fault());
    c
}

fn empty(c: &Checked) -> World {
    World::new(Arc::new(c.book.clone().unwrap()), World::TOLERANCE).unwrap()
}

/// A world with the thing `t`, placed at 0 ms.
fn placed(carriers: &Value, laws: &Value, t: &Value) -> World {
    let c = thing(carriers, laws, t);
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    w
}

fn world(carriers: &Value, laws: &Value, nodes: &Value) -> World {
    placed(carriers, laws, &json!({ "nodes": nodes }))
}

/// The save of a world, opened with another book.
fn opened(w: &World, carriers: &Value, laws: &Value) -> Result<World, String> {
    let c = thing(carriers, laws, &json!({"nodes": {"p": {}}}));
    let text = w.save().unwrap();
    World::load(Arc::new(c.book.unwrap()), &text).map_err(|e| e.to_string())
}

/// 10 m/s, and what is sent is felt.
fn hum() -> Value {
    json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}})
}

/// What is sent is felt; for a speed that is written down here.
fn hum_with(speed: &str) -> Value {
    json!({"hum": {"sends": {"v": "1"}, "speed": speed}})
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

/// Counts what is louder than this.
fn hears(least: f64) -> Value {
    json!({"id": "hears", "on": ["a"], "event": true, "when": format!("a.gets.hum.v>{least}"), "do": [{"state": "a.hits", "by": "1"}]})
}

fn hearer(x: f64) -> Value {
    at(x, json!({"state": {"hits": "0"}}))
}

fn get(w: &World, node: &str, word: &str) -> f64 {
    let q = w.get(node, word).unwrap();
    q.unwrap_or_else(|| panic!("{node} {word} has no value"))
        .value
}

/// What is felt of the hum at `t.q` at an instant.
fn felt(w: &mut World, t: Ms) -> f64 {
    w.run_to(t).unwrap();
    get(w, "t.q", "gets.hum.v")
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

/// How many signals are on their way.
fn on_the_way(w: &World) -> usize {
    let saved: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    saved["signals"]["way"].as_array().unwrap().len()
}

const UNDER_WAY: &str = "~out.E.under way/rays";

/// The energy of the rays that nobody has taken.
fn under_way(w: &World) -> f64 {
    let rows = w.account();
    let row = rows.iter().find(|r| r.name == UNDER_WAY);
    row.map_or(0.0, |r| r.amount)
}

fn overdrawn() -> String {
    format!("{UNDER_WAY} overdrawn: more was taken from it than was sent")
}

fn near(got: f64, want: f64, off: f64) {
    assert!((got - want).abs() <= off, "{got} is not {want} +- {off}");
}

// ---- pulses that set each other off ----

/// Answers each pulse with one that is `gain` times as loud, and counts it.
fn answers() -> Value {
    json!({"id": "answers", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5", "do": [
        {"send": "hum", "with": {"v": "a.gain*a.gets.hum.v"}}, {"state": "a.hits", "by": "1"}
    ]})
}

/// Two that answer each other, so far apart. `t.p` begins at 5 s.
fn talk(far: f64, gain: &str) -> World {
    let node = |x: f64| at(x, json!({"par": {"gain": gain}, "state": {"hits": "0"}}));
    let mut p = node(0.0);
    p["par"]["tone"] = json!("1");
    let nodes = json!({"p": p, "q": node(far)});
    world(&hum(), &json!([calls(), answers()]), &nodes)
}

#[test]
fn two_that_answer_each_other_do_so_once_for_each_way() {
    let mut w = talk(10.0, "1");
    w.run_to(100_000).unwrap();
    let want: Vec<Ms> = (6..=100).map(|s| s * 1_000).collect();
    assert_eq!(dates(&w, "answers"), want);
    assert_eq!(
        (get(&w, "t.q", "hits"), get(&w, "t.p", "hits")),
        (48.0, 47.0)
    );
    assert_eq!(on_the_way(&w), 1);
    no_gaps(&w);
}

#[test]
fn two_at_one_place_that_answer_each_other_do_so_once_in_a_ms() {
    let mut w = talk(0.0, "1");
    w.run_to(7_000).unwrap();
    let want: Vec<Ms> = (5_001..=7_000).collect();
    assert_eq!(dates(&w, "answers"), want);
    let nodes = w.events().iter().filter(|e| e.law == "answers");
    let mut in_turn = nodes.zip(["t.q", "t.p"].into_iter().cycle());
    assert!(in_turn.all(|(e, node)| e.node == node));
    assert_eq!(on_the_way(&w), 1);
    no_gaps(&w);
}

#[test]
fn answers_that_grow_end_with_a_gap_where_no_number_is_left() {
    // The answer number n is 2^n loud. The 1024th would be more than f64 can hold.
    let mut w = talk(0.0, "2");
    w.run_to(7_000).unwrap();
    let all = w.events().iter().filter(|e| e.law == "answers");
    let done: Vec<bool> = all.map(|e| e.done).collect();
    assert_eq!(done.len(), 1024);
    assert!(done[..1023].iter().all(|d| *d) && !done[1023]);
    let told = gaps(&w);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].starts_with("answers@t.p math: cannot be computed"),
        "{told:?}"
    );
    assert_eq!(on_the_way(&w), 0);
    closes(&w);
}

#[test]
fn nobody_hears_himself() {
    let mut q = hearer(34.0);
    q["par"]["gain"] = json!("1");
    let nodes = json!({"p": caller(0.0), "q": q});
    let mut w = world(&hum(), &json!([calls(), answers()]), &nodes);
    w.run_to(1_000_000).unwrap();
    assert_eq!(dates(&w, "answers"), [8_400]);
    assert_eq!(on_the_way(&w), 0);
    no_gaps(&w);
}

#[test]
fn a_condition_that_stays_true_through_many_pulses_is_one_event() {
    let calls = json!({"id": "calls", "on": ["a"], "every": "10 s", "at": "5 s", "do": [{"send": "hum", "with": {"v": "a.tone"}}]});
    // The sound is 2 loud and each call one more.
    let run = |least: f64| {
        let mut p = sounder(0.0, "2");
        p["par"]["tone"] = json!("1");
        let nodes = json!({"p": p, "q": hearer(34.0)});
        let mut w = world(&hum(), &json!([sounds(), calls, hears(least)]), &nodes);
        w.run_to(100_000).unwrap();
        no_gaps(&w);
        assert_eq!(get(&w, "t.q", "gets.hum.v"), 2.0);
        dates(&w, "hears")
    };
    assert_eq!(run(0.5), [3_400]);
    let each: Vec<Ms> = (0..10).map(|n| 8_400 + n * 10_000).collect();
    assert_eq!(run(2.5), each);
}

#[test]
fn one_pulse_sets_off_a_thousand_events_and_no_more() {
    // Each law acts at each link of the one who hears.
    let run = |laws: usize, links: usize| {
        let mut rows = vec![calls()];
        rows.extend((0..laws).map(|n| {
            json!({"id": format!("wide{n:02}"), "on": ["a", "b"], "event": true, "when": "a.gets.hum.v>0.5",
                "do": [{"state": "b.hits", "by": "1"}]})
        }));
        let mut nodes = json!({"p": caller(0.0), "q": at(34.0, json!({}))});
        let mut ends = Vec::new();
        for n in 0..links {
            let name = format!("n{n:03}");
            nodes[&name] = json!({"state": {"hits": "0"}});
            ends.push(json!({"a": "q", "b": name}));
        }
        let t = json!({"nodes": nodes, "links": ends});
        let mut w = placed(&hum(), &Value::from(rows), &t);
        w.run_to(20_000).unwrap();
        let hits = (0..links).map(|n| get(&w, &format!("t.n{n:03}"), "hits"));
        let hits: f64 = hits.sum();
        let events = w.events().iter().filter(|e| e.law != "calls");
        let events: Vec<(Ms, bool)> = events.map(|e| (e.at_ms, e.done)).collect();
        assert!(events.iter().all(|e| *e == (8_400, true)));
        assert_eq!(hits, events.len() as f64);
        (events.len(), gaps(&w))
    };
    assert_eq!(run(10, 100), (1000, Vec::new()));
    let gap = "t.n000 endless: one signal sets off more than 1000 events; the rest does not happen";
    assert_eq!(run(11, 91), (1000, vec![gap.to_string()]));
}

#[test]
fn pulses_that_double_at_every_hop_stop_the_world_with_a_reason() {
    // Each of the three answers what it hears from the two others: 2, 4, 8 and so on are on their way, twice as many
    // after each ms, and 2^17 are too many.
    let node = || at(0.0, json!({"par": {"gain": "1"}, "state": {"hits": "0"}}));
    let mut p = node();
    p["par"]["tone"] = json!("1");
    let nodes = json!({"p": p, "q": node(), "r": node()});
    let mut w = world(&hum(), &json!([calls(), answers()]), &nodes);
    w.run_to(5_010).unwrap();
    assert_eq!(on_the_way(&w), 2048);
    no_gaps(&w);
    for _ in 0..2 {
        let e = w.run_to(10_000).unwrap_err().to_string();
        assert!(
            e.starts_with("more than 100000 signals are on their way at 5016 ms"),
            "{e}"
        );
        assert_eq!(w.now_ms(), 5_016);
        closes(&w);
    }
}

// ---- lasting signals that feed themselves ----

/// Two that send on what they hear, 10 m apart. `t.p` sounds by itself too.
fn mirrors(gain: &str) -> World {
    let law = json!({"id": "mirrors", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud+a.gain*a.gets.hum.v"}}]});
    let node = |x: f64, loud: &str| at(x, json!({"par": {"gain": gain}, "state": {"loud": loud}}));
    let nodes = json!({"p": node(0.0, "1"), "q": node(10.0, "0")});
    world(&hum(), &json!([law]), &nodes)
}

#[test]
fn two_mirrors_come_to_rest_when_the_news_is_less_than_a_tenth() {
    // p sends 1, then 1.25; the next would be 1.3125, which is no news.
    let mut w = mirrors("0.5");
    for (t, at_q, at_p) in [
        (999, 0.0, 0.0),
        (1_000, 1.0, 0.0),
        (2_000, 1.0, 0.5),
        (3_000, 1.25, 0.5),
        (4_000, 1.25, 0.625),
        (1_000_000, 1.25, 0.625),
    ] {
        assert_eq!(felt(&mut w, t), at_q, "at {t} ms");
        assert_eq!(get(&w, "t.p", "gets.hum.v"), at_p, "at {t} ms");
    }
    assert_eq!(on_the_way(&w), 0);
    no_gaps(&w);
}

#[test]
fn mirrors_that_make_it_louder_end_with_a_gap_where_no_number_is_left() {
    // Four times as loud every 2 s: after about 1024 s no f64 can hold it. Then they are silent and begin anew.
    let mut w = mirrors("2");
    w.run_to(900_000).unwrap();
    assert!(get(&w, "t.q", "gets.hum.v") > 1e200);
    no_gaps(&w);
    w.run_to(1_100_000).unwrap();
    let told = gaps(&w);
    assert!(!told.is_empty());
    for gap in &told {
        assert!(gap.contains(" math: cannot be computed"), "{gap}");
    }
    assert!(on_the_way(&w) <= 2);
    closes(&w);
}

#[test]
fn a_ring_that_never_rests_keeps_to_its_budget_and_says_so() {
    // p sounds until it hears its own sound from q, then it is silent until that has ended, and so on; every way takes 1 ms.
    let laws = json!([
        {"id": "flips", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud*if(a.gets.hum.v<0.5, 1, 0)"}}]},
        {"id": "relays", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.gain*a.gets.hum.v"}}]}
    ]);
    let nodes = json!({"p": sounder(0.0, "1"), "q": at(0.0, json!({"par": {"gain": "1"}}))});
    let w = world(&hum(), &laws, &nodes);
    let right = |w: &mut World| {
        for t in (0..400).chain(996..1_000) {
            w.run_to(t).unwrap();
            let want = if t % 4 >= 2 { 1.0 } else { 0.0 };
            assert_eq!(get(w, "t.p", "gets.hum.v"), want, "at {t} ms");
        }
        closes(w);
    };
    let mut free = w.clone();
    right(&mut free);
    no_gaps(&free);

    // 200,000 steps would take a while, so the save says that they were used up this day. What arrives still arrives at its ms.
    let mut save: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    for node in ["t.p", "t.q"] {
        assert_eq!(save["nodes"][node]["pace"]["steps"], 0);
        save["nodes"][node]["pace"]["steps"] = json!(200_001);
    }
    let mut held = World::load(Arc::new(w.book().clone()), &save.to_string()).unwrap();
    right(&mut held);
    let told = ["t.p", "t.q"]
        .map(|n| format!("{n} budget: needs more than 200000 steps in a day; held at 1 s"));
    assert_eq!(gaps(&held), told);
}

// ---- near, far and fast ----

#[test]
fn at_one_place_a_signal_takes_1_ms_and_is_felt_as_1_mm_away() {
    let carriers = |feel: &str| json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"v2": feel}}});
    let law = json!({"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.v2>0.5", "do": [{"state": "a.hits", "by": "1"}]});
    let run = |feel: &str, loud: &str| {
        let nodes = json!({"p": sounder(7.0, loud), "q": hearer(7.0)});
        let mut w = world(&carriers(feel), &json!([sounds(), law]), &nodes);
        w.run_to(0).unwrap();
        assert_eq!(get(&w, "t.q", "gets.hum.v2"), 0.0);
        w.run_to(1).unwrap();
        w
    };
    let w = run("v*(1 m/r)^2", "1");
    near(get(&w, "t.q", "gets.hum.v2"), 1e6, 1e-3);
    no_gaps(&w);
    // There is no direction either.
    let w = run("v+dx/r", "3");
    assert_eq!(get(&w, "t.q", "gets.hum.v2"), 3.0);
    no_gaps(&w);
    // So near that no number holds it: a gap, and nothing is felt.
    let w = run("v*(1 m/r)^2", "1e308");
    assert_eq!(get(&w, "t.q", "gets.hum.v2"), 0.0);
    let told = gaps(&w);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].starts_with("carrier hum math v2 t.p t.q: v2: cannot be computed"),
        "{told:?}"
    );
}

#[test]
fn as_far_as_a_number_goes_it_comes_late_or_never_or_is_a_gap() {
    let run = |far: f64, speed: &str| {
        let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(far)});
        world(&hum_with(speed), &json!([sounds(), hears(0.5)]), &nodes)
    };
    let mut w = run(1e30, "1e30 m s^-1");
    assert_eq!([999, 1_000].map(|t| felt(&mut w, t)), [0.0, 1.0]);
    no_gaps(&w);
    // 10^32 ms: after the last instant that a world can reach.
    let mut w = run(1e30, "10 m s^-1");
    assert_eq!(felt(&mut w, 1_000_000), 0.0);
    assert_eq!(on_the_way(&w), 0);
    no_gaps(&w);
    // The square of the distance is more than f64 can hold.
    let mut w = run(1e200, "10 m s^-1");
    assert_eq!(felt(&mut w, 1_000_000), 0.0);
    let gap = "carrier hum distance t.p t.q: the distance from t.p to t.q is no finite number";
    assert_eq!(gaps(&w), [gap]);
}

#[test]
fn what_would_come_after_the_last_instant_never_comes() {
    // 10^18 ms are still before it, 10^19 are not.
    for (speed, way) in [("1e-9 m s^-1", 1), ("1e-10 m s^-1", 0)] {
        let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(1e6)});
        let mut w = world(&hum_with(speed), &json!([sounds(), hears(0.5)]), &nodes);
        assert_eq!(felt(&mut w, 1_000_000), 0.0);
        assert_eq!(on_the_way(&w), way, "{speed}");
        no_gaps(&w);
    }
    // Sent 1 s before the end: 3.4 s are too long.
    let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(34.0), "r": hearer(5.0)});
    let c = thing(
        &hum(),
        &json!([sounds(), hears(0.5)]),
        &json!({ "nodes": nodes }),
    );
    let mut w = empty(&c);
    w.run_to(MAX_MS - 1_000).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    let text = w.save().unwrap();
    let mut again = World::load(Arc::new(w.book().clone()), &text).unwrap();
    for w in [&mut w, &mut again] {
        w.run_to(MAX_MS).unwrap();
        assert_eq!(dates(w, "hears"), [MAX_MS - 500]);
        assert_eq!(get(w, "t.r", "gets.hum.v"), 1.0);
        assert_eq!(get(w, "t.q", "gets.hum.v"), 0.0);
        assert_eq!(on_the_way(w), 1);
        no_gaps(w);
        closes(w);
    }
}

#[test]
fn a_speed_that_ends_on_the_way_lets_nobody_hear_beyond() {
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "num": {"v0": "10 m s^-1", "reach": "50 m"}, "speed": "v0*(1-r/reach)"
    }});
    let nodes = |far: f64| json!({"p": sounder(0.0, "1"), "q": hearer(far)});
    // The integral of dr / speed is -5 s ln(1 - 34/50) = 5.69717 s.
    let laws = json!([sounds(), hears(0.5)]);
    let mut w = world(&carriers, &laws, &nodes(34.0));
    w.run_to(100_000).unwrap();
    assert_eq!(dates(&w, "hears"), [5_698]);
    for far in [50.0, 60.0, 1e30] {
        let mut w = world(&carriers, &laws, &nodes(far));
        assert_eq!(felt(&mut w, 1_000_000_000), 0.0);
        assert_eq!(on_the_way(&w), 0);
        no_gaps(&w);
    }
}

mod a_word_that_a_carrier_reads_and_nobody_h;
use a_word_that_a_carrier_reads_and_nobody_h::*;

mod a_law_that_sends_another_carrier_is_hear;
use a_law_that_sends_another_carrier_is_hear::*;
