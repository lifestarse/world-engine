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

/// Either the one who sounds or the one who hears goes east at 20 m/s, twice as fast as the sound, and only what is heard makes the
/// steps short. The way between them is `start` + 20 m/s t.
fn runner(start: f64, sender_runs: bool) -> World {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v*(10 m/r)"}}});
    let laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "moves", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]}
    ]);
    let runs = |mut node: Value| {
        node["par"].as_object_mut().unwrap().remove("x");
        node["par"]["vx"] = json!("20 m s^-1");
        node["state"]["x"] = json!(format!("{start} m"));
        node
    };
    let (mut p, mut q) = (sounder(0.0, "1"), hearer(0.0));
    if sender_runs {
        p = runs(p);
    } else {
        q = runs(q);
    }
    world(&carriers, &laws, &json!({"p": p, "q": q}))
}

#[test]
fn who_outruns_the_sound_hears_what_was_sent_long_ago() {
    for (start, sender_runs) in [(10.0, false), (10.0, true), (-50.0, false), (-50.0, true)] {
        let mut w = runner(start, sender_runs);
        let heard = |w: &mut World, t: Ms| {
            w.run_to(t).unwrap();
            get(w, "t.q", "gets.hum.near")
        };
        // At a start of -50 m the two meet at 2.5 s, and no sound comes to one place before that.
        let first = if start < 0.0 { 2_499 } else { 999 };
        assert_eq!(heard(&mut w, first), 0.0);
        for t in 10..=60 {
            let near = heard(&mut w, t * 1_000);
            assert!(near > 0.0 && near.is_finite(), "{near} at {t} s");
            // What was sent at s from r = start + 20 s comes at s + r/10. It was told anew after a tenth of the way and one step of a quarter:
            // 1.1 x 1.25.
            let sent = (t as f64 - start / 10.0) / 3.0;
            let (r, told) = (start + 20.0 * sent, 10.0 / near);
            assert!(
                told <= r + 0.1 && r <= 1.375 * told + 0.1,
                "{told} m, {r} m at {t} s"
            );
        }
        assert_eq!(dates(&w, "hears").len(), 1);
        no_gaps(&w);
        closes(&w);
    }
}

// ---- odd values ----

#[test]
fn huge_tiny_and_negative_values_come_as_they_are_sent() {
    for loud in ["1e308", "-1e308", "5e-324", "-2", "0.1"] {
        let nodes = json!({"p": sounder(0.0, loud), "q": hearer(34.0)});
        let mut w = world(&hum(), &json!([sounds(), hears(0.5)]), &nodes);
        let want: f64 = loud.parse().unwrap();
        assert_eq!(
            [3_399, 3_400, 100_000].map(|t| felt(&mut w, t)),
            [0.0, want, want]
        );
        assert_eq!(dates(&w, "hears").len(), usize::from(want > 0.5));
        no_gaps(&w);
    }
}

#[test]
fn nothing_is_nothing_with_either_sign() {
    for nothing in ["0", "-0", "-0.0"] {
        let mut p = sounder(0.0, nothing);
        p["par"]["tone"] = json!(nothing);
        let nodes = json!({"p": p, "q": hearer(34.0)});
        let laws = json!([calls(), sounds(), hears(-1.0)]);
        let mut w = world(&hum(), &laws, &nodes);
        w.run_to(6_000).unwrap();
        assert_eq!(on_the_way(&w), 0);
        assert_eq!(get(&w, "t.q", "gets.hum.v").to_bits(), 0.0_f64.to_bits());
        // Silence is above -1 from the start, and that is one event.
        w.run_to(100_000).unwrap();
        assert_eq!(dates(&w, "hears"), [0]);
        no_gaps(&w);
    }
}

#[test]
fn values_of_both_signs_add_up_to_nothing() {
    let nodes = json!({"p": sounder(0.0, "2"), "q": hearer(34.0), "r": sounder(68.0, "-2")});
    let mut w = world(&hum(), &json!([sounds(), hears(0.5)]), &nodes);
    assert_eq!(felt(&mut w, 10_000), 0.0);
    // Both are still there: when one stops, the other is heard.
    w.set("t.r", "loud", &Quantity::plain(0.0)).unwrap();
    assert_eq!([13_399, 13_400].map(|t| felt(&mut w, t)), [0.0, 2.0]);
}

#[test]
fn a_sum_that_no_number_holds_is_refused_and_stays_so() {
    let nodes = json!({"p": sounder(0.0, "1e308"), "q": hearer(34.0), "r": sounder(84.0, "1e308")});
    let mut w = world(&hum(), &json!([sounds(), hears(0.5)]), &nodes);
    assert_eq!(felt(&mut w, 4_999), 1e308);
    for _ in 0..2 {
        let e = w.run_to(10_000).unwrap_err().to_string();
        assert!(e.contains("is no finite number"), "{e}");
        assert!(w.now_ms() <= 5_000);
        closes(&w);
    }
}

#[test]
fn a_value_without_a_number_for_some_time_is_silence_and_a_gap() {
    let sounds = json!({"id": "sounds", "on": ["a"], "do": [{"send": "hum", "with": {"v": "sqrt(a.loud)"}}]});
    let nodes = json!({"p": sounder(0.0, "4"), "q": hearer(34.0)});
    let mut w = world(&hum(), &json!([sounds, hears(0.5)]), &nodes);
    assert_eq!(felt(&mut w, 10_000), 2.0);
    no_gaps(&w);
    w.set("t.p", "loud", &Quantity::plain(-1.0)).unwrap();
    assert_eq!([13_399, 13_400].map(|t| felt(&mut w, t)), [2.0, 0.0]);
    assert_eq!(felt(&mut w, 20_000), 0.0);
    w.set("t.p", "loud", &Quantity::plain(9.0)).unwrap();
    assert_eq!([23_399, 23_400].map(|t| felt(&mut w, t)), [0.0, 3.0]);
    assert_eq!(dates(&w, "hears"), [3_400, 23_400]);
    let told = gaps(&w);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("sounds@t.p math: "), "{told:?}");
}

#[test]
fn a_range_that_is_left_and_entered_again_is_heard_to_end_and_to_begin() {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "within": {"v": [0.5, 10]}}});
    let nodes = json!({"p": sounder(0.0, "5"), "q": hearer(34.0)});
    let mut w = world(&carriers, &json!([sounds(), hears(0.5)]), &nodes);
    assert_eq!(felt(&mut w, 10_000), 5.0);
    no_gaps(&w);
    for (n, (loud, before, after)) in [
        (20.0, 5.0, 0.0),
        (5.0, 0.0, 5.0),
        (0.1, 5.0, 0.0),
        (-5.0, 0.0, 0.0),
        (6.0, 0.0, 6.0),
    ]
    .into_iter()
    .enumerate()
    {
        let now = 10_000 * (n as Ms + 1);
        w.run_to(now).unwrap();
        w.set("t.p", "loud", &Quantity::plain(loud)).unwrap();
        assert_eq!(felt(&mut w, now + 3_399), before, "{loud}");
        assert_eq!(felt(&mut w, now + 3_400), after, "{loud}");
    }
    assert_eq!(dates(&w, "hears"), [3_400, 23_400, 53_400]);
    // Told once, with the first value that was outside.
    let gap = "carrier hum range v t.p: hum: v = 20 is outside 0.5..10, sent by t.p";
    assert_eq!(gaps(&w), [gap]);
}

// ---- energy ----

fn rays() -> Value {
    json!({"rays": {"sends": {"E": "J"}, "speed": "10 m s^-1", "carries": "energy"}})
}

/// A flash of `load` at 5 s out of a store of 10 J.
fn flashes(load: &str) -> (Value, Value) {
    let law = json!({"id": "flashes", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [
        {"send": "rays", "with": {"E": "a.load"}, "energy": "a.load", "from": "a.held"}
    ]});
    let node = at(
        0.0,
        json!({"par": {"load": load}, "energy": {"held": "10 J"}}),
    );
    (law, node)
}

fn takes(amount: &str, when: &str) -> Value {
    json!({"id": "takes", "on": ["a"], "event": true, "when": when, "do": [
        {"energy": amount, "from": "rays", "to": "a.held"}
    ]})
}

/// Who takes, with a number of its own so that the one who flashes does not.
fn taker(x: f64, gain: &str) -> Value {
    at(x, json!({"par": {"gain": gain}, "energy": {"held": "0 J"}}))
}

#[test]
fn an_empty_store_sends_nothing() {
    let (flash, p) = flashes("10.5 J");
    let nodes = json!({"p": p, "q": taker(34.0, "1")});
    let laws = json!([flash, takes("a.gain*a.gets.rays.E", "a.gets.rays.E>0 J")]);
    let mut w = world(&rays(), &laws, &nodes);
    w.run_to(100_000).unwrap();
    let events: Vec<(&str, bool)> = w
        .events()
        .iter()
        .map(|e| (e.law.as_str(), e.done))
        .collect();
    assert_eq!(events, [("flashes", false)]);
    assert_eq!((get(&w, "t.p", "held"), under_way(&w)), (10.0, 0.0));
    assert_eq!(on_the_way(&w), 0);
    let gap = "flashes@t.p not done: not done: too little of t.p.E.held";
    assert_eq!(gaps(&w), [gap]);
    closes(&w);
}

#[test]
fn energy_that_a_beam_out_of_an_empty_store_never_had_is_told_of() {
    // 1 W out of 10 J. What the row says in "with" is still 1 W when the store is empty. That is told, and so is that somebody takes it.
    let carriers =
        json!({"rays": {"sends": {"P": "W"}, "speed": "10 m s^-1", "carries": "energy"}});
    let laws = json!([
        {"id": "shines", "on": ["a"], "do": [
            {"send": "rays", "with": {"P": "a.drain"}, "energy": "a.drain", "from": "a.held"}
        ]},
        {"id": "warms", "on": ["a"], "do": [{"energy": "a.gain*a.gets.rays.P", "from": "rays", "to": "a.held"}]}
    ]);
    let p = at(
        0.0,
        json!({"par": {"drain": "1 W"}, "energy": {"held": "10 J"}}),
    );
    let nodes = json!({"p": p, "q": taker(10.0, "1")});
    let mut w = world(&carriers, &laws, &nodes);
    w.run_to(100_000).unwrap();
    let w = w.look(100_000).unwrap();
    let (left, taken) = (get(&w, "t.p", "held"), get(&w, "t.q", "held"));
    assert!((0.0..0.1).contains(&left), "{left}");
    near(taken, 99.0, 0.1);
    near(under_way(&w), 10.0 - left - taken, 1e-6);
    let unpaid = "shines@t.p unpaid: says more than it sends: it acts only in part, near a threshold, an empty store or 0 K";
    assert_eq!(gaps(&w), [unpaid.to_string(), overdrawn()]);
    closes(&w);

    // Without a taker it is told as well, and not before the store runs out.
    let mut alone = world(&carriers, &laws, &json!({ "p": nodes["p"] }));
    alone.run_to(5_000).unwrap();
    no_gaps(&alone.look(5_000).unwrap());
    alone.run_to(100_000).unwrap();
    assert_eq!(gaps(&alone.look(100_000).unwrap()), [unpaid]);
}

#[test]
fn heat_that_is_not_there_is_not_sent() {
    // 1 kg at 300 K holds 3e5 J above 0 K.
    let run = |load: &str| {
        let law = json!({"id": "flashes", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [
            {"send": "rays", "with": {"E": "a.load"}, "energy": "a.load", "from": "a"}
        ]});
        let p = at(
            0.0,
            json!({"stuff": {"ore": "1 kg"}, "T": "300 K", "par": {"load": load}}),
        );
        let laws = json!([law, takes("a.gain*a.gets.rays.E", "a.gets.rays.E>0 J")]);
        let nodes = json!({"p": p, "q": taker(34.0, "1")});
        let mut w = world(&rays(), &laws, &nodes);
        w.run_to(6_000).unwrap();
        closes(&w);
        w
    };
    let w = run("2.9e5 J");
    near(get(&w, "t.p", "T"), 10.0, 1e-6);
    assert_eq!((under_way(&w), on_the_way(&w)), (2.9e5, 1));
    no_gaps(&w);
    let w = run("3.1e5 J");
    near(get(&w, "t.p", "T"), 300.0, 1e-9);
    assert_eq!((under_way(&w), on_the_way(&w)), (0.0, 0));
    let gap = "flashes@t.p not done: not done: too little of t.p.H";
    assert_eq!(gaps(&w), [gap]);
}

#[test]
fn a_row_sends_no_more_than_it_sets_free_and_finds() {
    // At 50 K it holds 5e4 J above 0 K, and 2e5 J come free.
    let run = |load: &str| {
        let law = json!({"id": "turns", "on": ["a", "r"], "event": true, "do": [
            {"turn": "left"}, {"send": "rays", "with": {"E": "a.load"}, "energy": "a.load", "from": "a"}
        ]});
        let p = at(
            0.0,
            json!({"stuff": {"ore": "1 kg"}, "T": "50 K", "par": {"load": load}}),
        );
        let laws = json!([law, takes("a.gain*a.gets.rays.E", "a.gets.rays.E>0 J")]);
        let nodes = json!({"p": p, "q": taker(34.0, "1")});
        let mut w = world(&rays(), &laws, &nodes);
        w.run_to(10_000).unwrap();
        closes(&w);
        w
    };
    let w = run("1e5 J");
    assert_eq!(get(&w, "t.p", "kg.ore"), 0.0);
    near(get(&w, "t.p", "T"), 150.0, 1e-6);
    assert_eq!(get(&w, "t.q", "held"), 1e5);
    no_gaps(&w);
    let w = run("2.6e5 J");
    assert_eq!(get(&w, "t.p", "kg.ore"), 1.0);
    assert_eq!((get(&w, "t.q", "held"), on_the_way(&w)), (0.0, 0));
    let gap = "turns@t.p:r1 not done: not done: too little of t.p.H";
    assert_eq!(gaps(&w), [gap]);
}

#[test]
fn two_who_together_take_more_than_was_sent_are_told_of() {
    for (gain, left) in [("0.5", 0.0), ("0.75", -2.0)] {
        let (flash, p) = flashes("4 J");
        let laws = json!([flash, takes("a.gain*a.gets.rays.E", "a.gets.rays.E>0 J")]);
        let nodes = json!({"p": p, "q": taker(34.0, gain), "r": taker(68.0, gain)});
        let mut w = world(&rays(), &laws, &nodes);
        w.run_to(11_799).unwrap();
        assert!(under_way(&w) > 0.0);
        no_gaps(&w);
        w.run_to(100_000).unwrap();
        assert_eq!(dates(&w, "takes"), [8_400, 11_800]);
        assert_eq!(under_way(&w), left);
        let first: Vec<Ms> = w.gaps().map(|g| g.first_ms).collect();
        if left < 0.0 {
            assert_eq!((gaps(&w), first), (vec![overdrawn()], vec![11_800]));
        } else {
            no_gaps(&w);
        }
        closes(&w);
    }
}

#[test]
fn what_is_taken_before_anything_was_sent_is_told_of() {
    let (flash, p) = flashes("4 J");
    let laws = json!([
        flash,
        takes("a.gain*(1 J+a.gets.rays.E)", "a.gets.rays.E<1 J")
    ]);
    let nodes = json!({"p": p, "q": taker(34.0, "1")});
    let mut w = world(&rays(), &laws, &nodes);
    w.run_to(1_000).unwrap();
    assert_eq!(dates(&w, "takes"), [0]);
    assert_eq!((get(&w, "t.q", "held"), under_way(&w)), (1.0, -1.0));
    let first: Vec<Ms> = w.gaps().map(|g| g.first_ms).collect();
    assert_eq!((gaps(&w), first), (vec![overdrawn()], vec![0]));
    closes(&w);
}

// ---- outside, and words that are not there ----

#[test]
fn who_is_outside_hears_nothing_and_the_law_says_what_it_lacks() {
    let mut q = hearer(34.0);
    q["outside"] = json!(true);
    let nodes = json!({"p": sounder(0.0, "1"), "q": q});
    let mut w = world(&hum(), &json!([sounds(), hears(0.5)]), &nodes);
    w.run_to(100_000).unwrap();
    assert!(w.events().is_empty());
    assert_eq!(on_the_way(&w), 0);
    let e = w.get("t.q", "gets.hum.v").unwrap_err().to_string();
    assert!(e.contains("has no \"gets.hum.v\""), "{e}");
    no_gaps(&w);

    // At a link the law has a place, and it sleeps there.
    let hears = json!({"id": "hears", "on": ["a", "b"], "event": true, "when": "a.gets.hum.v>0.5", "do": [{"state": "b.ends", "by": "1"}]});
    let q = at(34.0, json!({"outside": true}));
    let t = json!({
        "nodes": {"p": sounder(0.0, "1"), "q": q, "r": {"state": {"ends": "0"}}},
        "links": [{"a": "q", "b": "r"}]
    });
    let mut w = placed(&hum(), &json!([sounds(), hears]), &t);
    w.run_to(100_000).unwrap();
    assert_eq!(get(&w, "t.r", "ends"), 0.0);
    let why = w.why("t", "hears").unwrap();
    let [Why::Sleeps { lacks, .. }] = why.as_slice() else {
        panic!("{why:?}");
    };
    assert_eq!(lacks.len(), 1, "{lacks:?}");
    assert!(lacks[0].contains("gets.hum.v"), "{lacks:?}");
}

#[test]
fn who_is_outside_sends_only_through_a_link() {
    let p = at(0.0, json!({"outside": true, "par": {"loud": "2"}}));
    let nodes = json!({"p": p, "q": hearer(34.0)});
    // A law on a node alone has no place outside.
    let alone = json!([sounds(), hears(0.5)]);
    let mut w = world(&hum(), &alone, &nodes);
    assert_eq!(felt(&mut w, 100_000), 0.0);
    assert_eq!(w.why("t", "sounds").unwrap().len(), 1);
    assert!(matches!(
        w.why("t", "sounds").unwrap()[0],
        Why::Sleeps { .. }
    ));
    no_gaps(&w);

    // Over a link too it sleeps, and says why, as long as nothing that can change at the other end has a part in it.
    let mut sounds =
        json!({"id": "sounds", "on": ["a", "b"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]});
    let t = json!({"nodes": nodes, "links": [{"a": "p", "b": "q"}]});
    let mut w = placed(&hum(), &json!([sounds, hears(0.5)]), &t);
    assert_eq!(felt(&mut w, 100_000), 0.0);
    let why = w.why("t", "sounds").unwrap();
    let [Why::Sleeps { lacks, because, .. }] = why.as_slice() else {
        panic!("{why:?}");
    };
    assert!(lacks.is_empty(), "{lacks:?}");
    let want = "no node inside has a part in it that can change";
    assert_eq!(because.as_deref(), Some(want));

    sounds["when"] = json!("b.hits<5");
    let mut w = placed(&hum(), &json!([sounds, hears(0.5)]), &t);
    assert_eq!([3_399, 3_400].map(|t| felt(&mut w, t)), [0.0, 2.0]);
    assert_eq!(dates(&w, "hears"), [3_400]);
    no_gaps(&w);
    closes(&w);
}

#[test]
fn a_carrier_that_nobody_can_send_is_refused_or_is_silent() {
    let carriers = json!({"hum": {"sends": {"v": "1"}}});
    let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(34.0)});
    let mut w = world(&carriers, &json!([hears(0.5)]), &nodes);
    assert_eq!(felt(&mut w, 100_000), 0.0);
    assert!(w.events().is_empty());

    let turns = json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]});
    let c = sources(
        &carriers,
        &json!([sounds(), hears(0.5), turns]),
        &json!({"t": {"nodes": nodes}}),
    );
    assert!(!c.ok());
    let fault = format!("{:?}", c.first_fault());
    assert!(
        fault.contains("hum has no speed, so it would never arrive"),
        "{fault}"
    );
}

#[test]
fn a_word_that_a_carrier_reads_and_nobody_has_is_a_gap() {
    let run = |word: &str, links: Value| {
        let mut reads = json!({});
        reads[word] = json!("m s^-1");
        let carriers = json!({"hum": {"sends": {"v": "1"}, "reads": reads, "speed": word}});
        let t = json!({
            "nodes": {
                "p": sounder(0.0, "1"), "q": hearer(34.0),
                "calm": {"outside": true}, "open": {"outside": true, "par": {"wind": "5 m s^-1"}}
            },
            "links": links
        });
        let mut w = placed(&carriers, &json!([sounds(), hears(0.5)]), &t);
        w.run_to(100_000).unwrap();
        (dates(&w, "hears"), gaps(&w))
    };
    let lacks = |what: &str, text: &str| {
        let gap = format!("carrier hum no word {what}: {text}");
        (Vec::new(), vec![gap])
    };
    let none = json!([]);
    assert_eq!(
        run("a.wind", none.clone()),
        lacks("t.p wind", "reads a.wind, which t.p has not")
    );
    assert_eq!(
        run("b.wind", none.clone()),
        lacks("t.q wind", "reads b.wind, which t.q has not")
    );
    assert_eq!(
        run("m.wind", none),
        lacks(
            "t.p t.q m.wind",
            "reads m.wind, but neither t.p nor t.q has a link to something outside"
        )
    );
    assert_eq!(
        run("m.wind", json!([{"a": "q", "b": "calm"}])),
        lacks("t.calm wind", "reads m.wind, which t.calm has not")
    );
    // With the word at the sender's or the hearer's outside: 34 m at 5 m/s.
    for end in ["p", "q"] {
        let there = run("m.wind", json!([{"a": end, "b": "open"}]));
        assert_eq!(there, (vec![6_800], Vec::new()));
    }
}

// ---- a path that becomes another one while the world runs ----

/// The save, opened again.
fn again(w: &World) -> World {
    World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap()
}

/// How much wind is felt with the hum at `t.q` at an instant.
fn blown(w: &mut World, t: Ms) -> f64 {
    w.run_to(t).unwrap();
    get(w, "t.q", "gets.hum.blown")
}

#[test]
fn who_is_linked_to_something_outside_later_is_heard_from_then_on() {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "speed": "m.wind"}});
    let open = json!({"open": {"outside": true, "par": {"wind": "5 m s^-1"}}});
    let turns = json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]});
    for end in ["t.p", "t.q"] {
        let things = json!({
            "t": {"nodes": {"p": sounder(0.0, "1"), "q": hearer(34.0)}},
            "u": {"nodes": open, "links": [{"a": "open", "b": end}]}
        });
        let c = sources(&carriers, &json!([sounds(), hears(0.5), turns]), &things);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = empty(&c);
        w.place("t", &c.things["t"]).unwrap();
        // Both are in the middle of long steps then.
        w.run_to(100_000).unwrap();
        let mut two = [again(&w), w];
        for w in &mut two {
            assert_eq!(gaps(w).len(), 1);
            w.place("u", &c.things["u"]).unwrap();
            w.check_kept().unwrap();
            // 34 m at 5 m/s.
            assert_eq!([106_799, 106_800].map(|t| felt(w, t)), [0.0, 1.0]);
            assert_eq!(dates(w, "hears"), [106_800]);
        }
        assert_eq!(two[0].save().unwrap(), two[1].save().unwrap());
        closes(&two[0]);
    }
}

#[test]
fn a_link_that_leads_to_another_wind_is_felt_at_once() {
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "num": {"w1": "1 m s^-1"},
        "speed": "m.wind", "feel": {"v": "v", "blown": "v*m.wind/w1"}
    }});
    let air = |wind: &str| json!({"outside": true, "par": {"wind": wind}});
    let turns = json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]});
    let link = json!([{"a": "air", "b": "t.q"}]);
    let things = json!({
        "t": {
            "nodes": {"p": sounder(0.0, "1"), "q": hearer(34.0), "air": air("5 m s^-1")},
            "links": link
        },
        "s": {"nodes": {"air": air("50 m s^-1")}, "links": link},
        "u": {"nodes": {"air": air("0.5 m s^-1")}, "links": link}
    });
    let c = sources(&carriers, &json!([sounds(), hears(0.5), turns]), &things);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    assert_eq!([6_799, 6_800].map(|t| blown(&mut w, t)), [0.0, 5.0]);
    w.run_to(100_000).unwrap();
    // Of the links of a node the first by name counts: this one comes last and changes nothing.
    w.place("u", &c.things["u"]).unwrap();
    assert_eq!(blown(&mut w, 200_000), 5.0);
    // And this one first.
    w.place("s", &c.things["s"]).unwrap();
    w.check_kept().unwrap();
    assert_eq!([200_679, 200_680].map(|t| blown(&mut w, t)), [5.0, 50.0]);
    no_gaps(&w);
}

#[test]
fn a_link_of_somebody_outside_changes_the_way_to_all_who_hear_him() {
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "num": {"w1": "1 m s^-1"},
        "speed": "m.wind", "feel": {"v": "v", "blown": "v*m.wind/w1"}
    }});
    // p is outside and sends because of r. q has no link, so what counts is the outside of p: himself, until a link that comes before leads elsewhere.
    let sounds = json!({"id": "sounds", "on": ["a", "b"], "when": "b.sway>0.5", "do": [{"send": "hum", "with": {"v": "a.loud"}}]});
    let turns = json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]});
    let p = json!({"outside": true, "par": {"loud": "1", "wind": "5 m s^-1"}});
    let r = json!({"state": {"sway": "1"}});
    let things = json!({
        "t": {
            "nodes": {"p": at(0.0, p), "q": hearer(34.0), "r": at(9.0, r)},
            "links": [{"a": "p", "b": "r"}]
        },
        "s": {
            "nodes": {"air": {"outside": true, "par": {"wind": "50 m s^-1"}}},
            "links": [{"a": "air", "b": "t.p"}]
        }
    });
    let c = sources(&carriers, &json!([sounds, hears(0.5), turns]), &things);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    assert_eq!([6_799, 6_800].map(|t| blown(&mut w, t)), [0.0, 5.0]);
    w.run_to(100_000).unwrap();
    w.place("s", &c.things["s"]).unwrap();
    w.check_kept().unwrap();
    assert_eq!([100_679, 100_680].map(|t| blown(&mut w, t)), [5.0, 50.0]);
    no_gaps(&w);
}

// ---- more than one thing at one ms ----

/// How it sounds at `t.q`, 34 m from `t.p`, goes with the air of the first outside node that is linked to q. In t that goes at 5 m/s, and
/// at 100000 ms the news that p is twice as loud is on its way for 3 s. Each of the other things brings an air that comes before: the later in the
/// alphabet, the later by name.
fn airs() -> (Checked, World) {
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "num": {"w1": "1 m s^-1"},
        "speed": "m.wind", "feel": {"v": "v", "blown": "v*m.wind/w1"}
    }});
    let air = |wind: &str| json!({"outside": true, "par": {"wind": wind}});
    let link = json!([{"a": "air", "b": "t.q"}]);
    let turns = json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]});
    let things = json!({
        "t": {
            "nodes": {"p": sounder(0.0, "1"), "q": hearer(34.0), "air": air("5 m s^-1")},
            "links": link
        },
        "f": {"nodes": {"air": air("50 m s^-1")}, "links": link},
        "e": {"nodes": {"air": air("20 m s^-1")}, "links": link},
        "d": {"nodes": {"air": air("5 m s^-1")}, "links": link}
    });
    let c = sources(&carriers, &json!([sounds(), hears(0.5), turns]), &things);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(97_000).unwrap();
    w.set("t.p", "loud", &Quantity::plain(2.0)).unwrap();
    w.run_to(100_000).unwrap();
    (c, w)
}

/// What is felt just before and at each of these instants.
fn steps_of(w: &mut World, at: &[Ms]) -> Vec<[f64; 2]> {
    let one = |t: &Ms| [t - 1, *t].map(|t| blown(w, t));
    at.iter().map(one).collect()
}

#[test]
fn a_wind_that_lasted_no_time_is_not_felt() {
    let (c, w) = airs();
    // The last by name first: each thing but d brings another wind for no time.
    for (ids, at, want) in [
        // Nothing has changed in the end, so the news of before comes at its ms, 97 s and 34 m at 5 m/s.
        (
            "fd",
            vec![100_680, 103_800, 106_800],
            [[5.0, 5.0], [5.0, 10.0], [10.0, 10.0]],
        ),
        (
            "fed",
            vec![100_680, 103_800, 106_800],
            [[5.0, 5.0], [5.0, 10.0], [10.0, 10.0]],
        ),
        // 34 m at 20 m/s. It overtakes the news of before.
        (
            "fe",
            vec![100_680, 101_700, 103_800],
            [[5.0, 5.0], [5.0, 40.0], [40.0, 40.0]],
        ),
    ] {
        let place = |order: &str, reopened: bool| {
            let mut w = w.clone();
            for id in order.chars().map(String::from) {
                w.place(&id, &c.things[&id]).unwrap();
                w.check_kept().unwrap();
                if reopened {
                    w = again(&w);
                }
            }
            w
        };
        let back: String = ids.chars().rev().collect();
        let mut all = [place(ids, false), place(ids, true), place(&back, false)];
        for w in &mut all {
            assert_eq!(steps_of(w, &at), want, "{ids}");
        }
        let [one, opened, other] = &all;
        assert_eq!(one.save().unwrap(), opened.save().unwrap(), "{ids}");
        assert_eq!(one.save().unwrap(), other.save().unwrap(), "{ids}");
        // At the instant itself too.
        let [one, other] = [ids, &back].map(|order| place(order, false).save().unwrap());
        assert_eq!(one, other, "{ids}");
        no_gaps(&all[0]);
    }
}

#[test]
fn what_a_hand_takes_back_at_the_same_ms_was_never_told() {
    // The louder, the faster: 34 m at 2 m/s, at 34 m/s and at 1 m/s.
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "num": {"v0": "1 m s^-1"}, "speed": "v*v0"}});
    let nodes = json!({"p": sounder(0.0, "2"), "q": hearer(34.0)});
    let mut start = world(&carriers, &json!([sounds(), hears(0.5)]), &nodes);
    start.run_to(10_000).unwrap();
    let set = |louds: &[f64], reopened: bool| {
        let mut w = start.clone();
        for loud in louds {
            w.set("t.p", "loud", &Quantity::plain(*loud)).unwrap();
            if reopened {
                w = again(&w);
            }
        }
        w
    };
    let saved = |w: &World| w.save().unwrap();
    // As loud as before: the news under way since the start, which the shout had overtaken, comes at its ms.
    let once = set(&[2.0], false);
    for reopened in [false, true] {
        let mut w = set(&[34.0, 2.0], reopened);
        assert_eq!(saved(&w), saved(&once));
        let all = [10_999, 11_000, 16_999, 17_000].map(|t| felt(&mut w, t));
        assert_eq!(all, [0.0, 0.0, 0.0, 2.0]);
    }
    // Softer, silent, and off by less than is told anew.
    for last in [1.0, 0.0, 2.01] {
        let mut want = set(&[last], false);
        let mut all = [
            set(&[34.0, last], false),
            set(&[0.0, 34.0, last], true),
            set(&[last, 0.0, last], false),
        ];
        for w in &all {
            assert_eq!(saved(w), saved(&want), "{last}");
        }
        want.run_to(100_000).unwrap();
        for w in &mut all {
            w.run_to(100_000).unwrap();
            assert_eq!(saved(w), saved(&want), "{last}");
        }
    }
    // An instant later it has lasted, and was heard.
    let mut w = set(&[34.0], false);
    w.run_to(10_001).unwrap();
    w.set("t.p", "loud", &Quantity::plain(2.0)).unwrap();
    let all = [10_999, 11_000, 27_000, 27_001].map(|t| felt(&mut w, t));
    assert_eq!(all, [0.0, 34.0, 34.0, 2.0]);
}

#[test]
fn a_silence_goes_by_the_last_wind_of_its_ms() {
    let (c, start) = airs();
    let hush = |w: &mut World| w.set("t.p", "loud", &Quantity::plain(0.0)).unwrap();
    let mut first = start.clone();
    hush(&mut first);
    first.place("f", &c.things["f"]).unwrap();
    let mut last = start;
    last.place("f", &c.things["f"]).unwrap();
    hush(&mut last);
    assert_eq!(first.save().unwrap(), last.save().unwrap());
    for w in [&mut first, &mut last] {
        assert_eq!(steps_of(w, &[100_680, 103_800]), [[5.0, 0.0], [0.0, 0.0]]);
    }
    assert_eq!(first.save().unwrap(), last.save().unwrap());
}

#[test]
fn a_carrier_cannot_read_what_a_node_may_get_later() {
    // Only a field can come to a node that is there, and no carrier may read one. So what it reads at a node is there from the start.
    for word in ["a.depth", "b.depth", "m.depth"] {
        let mut hum = json!({"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"v": "v"}});
        hum["reads"][word] = json!("J");
        let mut s = Sources::default();
        let book = json!({"fields": ["depth"], "carriers": {"hum": hum}});
        s.add("book", &book.to_string()).unwrap();
        let c = check(&s, false);
        let fault = format!("{:?}", c.first_fault());
        assert!(!c.ok() && fault.contains("carrier hum"), "{fault}");
        assert!(
            fault.contains("no word \\\"depth\\\" in the book"),
            "{fault}"
        );
    }
    let mut w = world(
        &hum(),
        &json!([]),
        &json!({"p": {"par": {"wind": "1 m s^-1"}}}),
    );
    let some = Quantity::parse(&w.book().units, "3 J").unwrap();
    assert!(w.give("t.p", "held", &some).is_err());
}

// ---- in one ms ----

#[test]
fn what_is_sent_in_the_ms_of_an_arrival_does_not_know_of_it() {
    // The call comes to q at 8 s, and q sends at 8 s what it has counted so far, and 1.
    let laws = json!([
        calls(),
        hears(0.5),
        {"id": "replies", "on": ["a"], "every": "10000 s", "at": "8 s", "do": [{"send": "hum", "with": {"v": "a.hits+1"}}]},
        {"id": "notes", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5", "do": [{"state": "a.ends", "by": "a.gets.hum.v"}]}
    ]);
    let mut p = caller(0.0);
    p["state"]["ends"] = json!("0");
    let nodes = json!({"p": p, "q": hearer(30.0)});
    let mut w = world(&hum(), &laws, &nodes);
    w.run_to(20_000).unwrap();
    let events: Vec<(Ms, &str)> = w
        .events()
        .iter()
        .map(|e| (e.at_ms, e.law.as_str()))
        .collect();
    let want = [
        (5_000, "calls"),
        (8_000, "replies"),
        (8_000, "hears"),
        (11_000, "notes"),
    ];
    assert_eq!(events, want);
    assert_eq!((get(&w, "t.p", "ends"), get(&w, "t.q", "hits")), (1.0, 1.0));
    no_gaps(&w);
}

#[test]
fn an_input_or_an_opening_at_the_ms_of_an_arrival_loses_and_doubles_nothing() {
    let nodes = json!({"p": caller(0.0), "q": hearer(34.0)});
    let start = world(&hum(), &json!([calls(), hears(0.5)]), &nodes);
    // The ms before, the ms itself, and the one after it.
    for (t, hits) in [(8_399, 11.0), (8_400, 10.0), (8_401, 10.0)] {
        let mut w = start.clone();
        w.run_to(t).unwrap();
        w.set("t.q", "hits", &Quantity::plain(10.0)).unwrap();
        w.run_to(20_000).unwrap();
        assert_eq!(get(&w, "t.q", "hits"), hits, "input at {t} ms");
        assert_eq!(dates(&w, "hears"), [8_400]);
    }
    let mut once = start.clone();
    once.run_to(20_000).unwrap();
    let want = once.save().unwrap();
    for t in [4_999, 5_000, 5_001, 8_399, 8_400, 8_401] {
        let mut w = start.clone();
        w.run_to(t).unwrap();
        let text = w.save().unwrap();
        let mut again = World::load(Arc::new(w.book().clone()), &text).unwrap();
        assert_eq!(again.save().unwrap(), text, "at {t} ms");
        again.run_to(20_000).unwrap();
        assert_eq!(again.save().unwrap(), want, "opened at {t} ms");
        assert_eq!(dates(&w, "hears").len() + dates(&again, "hears").len(), 1);
    }
}

#[test]
fn a_world_that_stopped_at_an_arrival_and_was_mended_by_hand_goes_on_and_opens() {
    // p calls and begins to sound at 5 s, so both come to q at 5.5 s, the call first. What q takes in then is more than the ledger can hold.
    let laws = json!([
        {"id": "calls", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [
            {"send": "hum", "with": {"v": "a.tone"}}, {"state": "a.loud", "by": "1"}
        ]},
        sounds(),
        {"id": "fills", "on": ["a"], "event": true, "outside": "for the test", "when": "a.gets.hum.v>1.5", "do": [
            {"energy": "a.load", "from": "w", "to": "a.held"}, {"state": "a.hits", "by": "1"}
        ]}
    ]);
    let p = at(0.0, json!({"par": {"tone": "2"}, "state": {"loud": "0"}}));
    let q = at(
        5.0,
        json!({"state": {"load": "2e38 J", "hits": "0"}, "energy": {"held": "0 J"}}),
    );
    let mut w = world(&hum(), &laws, &json!({"p": p, "q": q}));
    let e = w.run_to(5_500).unwrap_err().to_string();
    assert!(e.contains("more than the ledger can hold"), "{e}");
    assert_eq!((w.now_ms(), on_the_way(&w)), (5_500, 2));
    let mut all = [w.clone(), again(&w)];
    for w in &mut all {
        let none = Quantity::parse(&w.book().units, "0 J").unwrap();
        w.set("t.q", "load", &none).unwrap();
        w.run_to(5_500).unwrap();
        assert_eq!((get(w, "t.q", "hits"), on_the_way(w)), (1.0, 0));
        assert_eq!(get(w, "t.q", "gets.hum.v"), 1.0);
        let mut opened = again(w);
        for w in [&mut opened, &mut *w] {
            w.run_to(20_000).unwrap();
            closes(w);
        }
        assert_eq!(opened.save().unwrap(), w.save().unwrap());
    }
    assert_eq!(all[0].save().unwrap(), all[1].save().unwrap());
}

// ---- another book ----

/// One that sounds and calls every 10 s, and one 34 m away.
fn pair() -> Value {
    let mut p = sounder(0.0, "2");
    p["par"]["tone"] = json!("1");
    json!({"p": p, "q": hearer(34.0)})
}

fn calls_often() -> Value {
    json!({"id": "calls", "on": ["a"], "every": "10 s", "at": "5 s", "do": [{"send": "hum", "with": {"v": "a.tone"}}]})
}

#[test]
fn a_book_that_has_grown_by_a_hearer_or_a_sender_lets_it_begin_at_the_opening() {
    // The call of 45 s is under way at 48 s; who begins to hear then does not hear it, but all that lasts.
    let mut w = world(&hum(), &json!([sounds(), calls_often()]), &pair());
    w.run_to(48_000).unwrap();
    let laws = json!([sounds(), calls_often(), hears(0.5)]);
    let mut grown = opened(&w, &hum(), &laws).unwrap();
    assert!(grown.book_changed());
    assert_eq!([51_399, 51_400].map(|t| felt(&mut grown, t)), [0.0, 2.0]);
    assert_eq!(dates(&grown, "hears"), [51_400]);
    no_gaps(&grown);

    let mut w = world(&hum(), &json!([hears(0.5)]), &pair());
    w.run_to(48_000).unwrap();
    let mut grown = opened(&w, &hum(), &json!([sounds(), hears(0.5)])).unwrap();
    assert_eq!([51_399, 51_400].map(|t| felt(&mut grown, t)), [0.0, 2.0]);
    assert_eq!(dates(&grown, "hears"), [51_400]);
    no_gaps(&grown);
}

#[test]
fn a_law_that_is_gone_is_heard_to_stop_and_its_pulse_still_comes() {
    let laws = json!([sounds(), calls_often(), hears(2.5)]);
    let mut w = world(&hum(), &laws, &pair());
    w.run_to(6_000).unwrap();
    let mut less = opened(&w, &hum(), &json!([hears(2.5)])).unwrap();
    assert_eq!(
        [8_400, 9_399, 9_400, 100_000].map(|t| felt(&mut less, t)),
        [2.0, 2.0, 0.0, 0.0]
    );
    assert_eq!(dates(&less, "hears"), [8_400]);
    assert_eq!(on_the_way(&less), 0);
    no_gaps(&less);
    closes(&less);
}

#[test]
fn a_law_that_sends_another_carrier_is_heard_by_it_until_it_ends_and_wherever_it_goes() {
    // Both go at 10 m/s, and q, 40 m away, hears both. What is felt of the wail hangs on the distance.
    let carriers = json!({
        "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
        "wail": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v*(10 m/r)"}}
    });
    let laws = |carrier: &str| {
        json!([
            {"id": "sounds", "on": ["a"], "do": [{"send": carrier, "with": {"v": "a.loud"}}]},
            hears(0.5),
            {"id": "winces", "on": ["a"], "event": true, "when": "a.gets.wail.near>1000", "do": [{"state": "a.hits", "by": "1"}]}
        ])
    };
    let p = json!({"par": {"y": "0 m", "z": "0 m"}, "state": {"loud": "2", "x": "0 m"}});
    let mut w = world(&carriers, &laws("hum"), &json!({"p": p, "q": hearer(40.0)}));
    w.run_to(10_000).unwrap();
    let both = |w: &mut World, t: Ms| {
        w.run_to(t).unwrap();
        ["gets.hum.v", "gets.wail.near"].map(|word| get(w, "t.q", word))
    };
    let hush = |w: &mut World| w.set("t.p", "loud", &Quantity::plain(0.0)).unwrap();
    let other = opened(&w, &carriers, &laws("wail")).unwrap();
    for mut other in [again(&other), other.clone()] {
        assert_eq!(both(&mut other, 13_999), [2.0, 0.0]);
        assert_eq!(both(&mut other, 14_000), [0.0, 0.5]);
        other.run_to(20_000).unwrap();

        let mut ends = other.clone();
        hush(&mut ends);
        assert_eq!(both(&mut ends, 23_999), [0.0, 0.5]);
        assert_eq!(both(&mut ends, 24_000), [0.0, 0.0]);

        // 20 m from q.
        let mut goes = other;
        let x = Quantity::parse(&goes.book().units, "20 m").unwrap();
        goes.set("t.p", "x", &x).unwrap();
        assert_eq!(both(&mut goes, 21_999), [0.0, 0.5]);
        assert_eq!(both(&mut goes, 22_000), [0.0, 1.0]);
        hush(&mut goes);
        assert_eq!(both(&mut goes, 23_999), [0.0, 1.0]);
        assert_eq!(both(&mut goes, 24_000), [0.0, 0.0]);
        for w in [&ends, &goes] {
            assert_eq!(on_the_way(w), 0);
            no_gaps(w);
        }
    }

    // The first book again at the same ms: the wail was never sent, and the hum has not ended.
    let mut back = opened(&other, &carriers, &laws("hum")).unwrap();
    assert_eq!(on_the_way(&back), 0);
    assert_eq!(both(&mut back, 20_000), [2.0, 0.0]);
    hush(&mut back);
    assert_eq!(both(&mut back, 23_999), [2.0, 0.0]);
    assert_eq!(both(&mut back, 24_000), [0.0, 0.0]);
    no_gaps(&back);
}

#[test]
fn a_carrier_that_has_changed_is_taken_as_it_is_now_or_refused_by_name() {
    let laws = json!([calls_often(), hears(0.5)]);
    let mut w = world(&hum(), &laws, &pair());
    w.run_to(6_000).unwrap();
    // What is under way comes when it was to come. The next call goes twice as fast.
    let mut fast = opened(&w, &hum_with("20 m s^-1"), &laws).unwrap();
    fast.run_to(20_000).unwrap();
    assert_eq!(dates(&fast, "hears"), [8_400, 16_700]);

    let turned = json!({"hum": {"sends": {"v": "m"}, "speed": "10 m s^-1"}});
    let e = opened(&w, &turned, &json!([])).unwrap_err();
    assert!(
        e.contains("the carrier hum had other names or units"),
        "{e}"
    );
    let still = json!({"hum": {"sends": {"v": "1"}}});
    let e = opened(&w, &still, &json!([hears(0.5)])).unwrap_err();
    assert!(e.contains("carrier hum") && e.contains("no speed"), "{e}");
    let e = opened(&w, &json!({}), &json!([])).unwrap_err();
    assert!(
        e.contains("it needs the carrier hum, which is not in the book"),
        "{e}"
    );
}
