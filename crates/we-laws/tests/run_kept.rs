//! What a change leaves alone: laws that nothing touched stay bound, islands that nothing touched keep their step, and what fails leaves no trace.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use we_laws::run::Ms;
use we_laws::{check, Checked, Quantity, Sources, World};

const MINUTE: Ms = 60_000;
const HOUR: Ms = 60 * MINUTE;

/// * `warms`, `warms.too`: heat over a link, by one path; both at one link are refused;
/// * `walks`: a number that grows by 1 a second, unless the node has a lord: then `obeys` stands there instead, by as much as the lord says;
/// * `serves`: a number of the lord that grows by the weights of all who name him;
/// * `calls`, `hears`: a pulse at 5 s, and who counts it; `sounds`: what lasts;
/// * `wails`, `heeds`: what lasts and goes with the wind of the first outside node that is linked to the hearer;
/// * `dries`: a reaction, for nodes that hold what it uses up.
fn book() -> Value {
    json!({
        "world": {"T_air": "300 K"},
        "words": {
            "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
            "lead": ["W K^-1", "heat that passes per degree"],
            "wire": ["W K^-1", "the same by another row"],
            "steps": ["1", "how far it got"], "order": ["s^-1", "steps in a second"],
            "weight": ["s^-1", "what it counts for"], "served": ["1", "what was done for him"],
            "tone": ["1", "how loud a call is"], "loud": ["1", "how loud it is all the time"],
            "hits": ["1", "calls that were heard"], "told": ["1", "calls that were sent"],
            "soak": ["s^-1", "share that dries in a second"],
            "shrill": ["1", "how loud it is in the wind"], "heed": ["1", "how often that was heard"],
            "wind": ["m s^-1", "how fast the air goes"]
        },
        "kinds": {
            "ore": {"of": {"ore": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "mud": {"of": {"sand": 1}, "c_p": "2000 J kg^-1 K^-1"},
            "sand": {"of": {"sand": 1}, "c_p": "800 J kg^-1 K^-1"}
        },
        "paths": ["touch"],
        "reactions": [{"id": "drying", "turn": {"mud": -1, "sand": 1}, "by": ["dries"]}],
        "carriers": {
            "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
            "wail": {"sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "speed": "m.wind"}
        },
        "laws": [
            {"id": "warms", "on": ["a", "b"], "path": "touch",
             "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]},
            {"id": "warms.too", "on": ["a", "b"], "path": "touch",
             "do": [{"energy": "l.wire*(a.T-b.T)", "from": "a", "to": "b"}]},
            {"id": "walks", "on": ["a"], "do": [{"state": "a.steps", "by": "1 s^-1"}]},
            {"id": "obeys", "on": {"a": null, "king": "a.lord"}, "instead_of": ["walks"],
             "do": [{"state": "a.steps", "by": "king.order"}]},
            {"id": "serves", "on": ["a"], "do": [{"state": "a.served", "by": "sum(b.weight, b.lord)"}]},
            {"id": "calls", "on": ["a"], "every": "10000 s", "at": "5 s",
             "do": [{"state": "a.told", "by": "1"}, {"send": "hum", "with": {"v": "a.tone"}}]},
            {"id": "sounds", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
            {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5",
             "do": [{"state": "a.hits", "by": "1"}]},
            {"id": "wails", "on": ["a"], "do": [{"send": "wail", "with": {"v": "a.shrill"}}]},
            {"id": "heeds", "on": ["a"], "event": true, "when": "a.gets.wail.v>0.5",
             "do": [{"state": "a.heed", "by": "1"}]},
            {"id": "dries", "on": ["a", "r"], "do": [{"turn": "a.soak*left"}]}
        ]
    })
}

fn checked(things: &Value) -> Checked {
    let mut s = Sources::default();
    s.add("book", &book().to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    c
}

fn empty(c: &Checked) -> World {
    World::new(Arc::new(c.book.clone().unwrap()), World::TOLERANCE).unwrap()
}

fn get(w: &World, node: &str, word: &str) -> f64 {
    let q = w.get(node, word).unwrap();
    q.unwrap_or_else(|| panic!("{node} {word} has no value"))
        .value
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * b.abs().max(1.0), "{a} is not {b}");
}

/// A hot node and a cold one with a link.
fn pair(hot: &str) -> Value {
    json!({
        "nodes": {
            "hot": {"stuff": {"ore": "2 kg"}, "T": hot},
            "cold": {"stuff": {"ore": "1 kg"}, "T": "290 K"}
        },
        "links": [{"a": "hot", "b": "cold", "par": {"lead": "2 W K^-1"}}]
    })
}

/// Somebody at a place on the line.
fn at(x: f64, mut node: Value) -> Value {
    for (axis, far) in [("x", x), ("y", 0.0), ("z", 0.0)] {
        node["par"][axis] = json!(format!("{far} m"));
    }
    json!({ "nodes": {"n": node} })
}

#[test]
fn what_is_kept_is_what_would_be_bound_anew() {
    let follower = |weight: &str| {
        json!({"nodes": {"n": {
            "ref": {"lord": "king.n"}, "par": {"weight": weight}, "state": {"steps": "0"}
        }}})
    };
    let c = checked(&json!({
        "one": follower("2 s^-1"),
        "two": follower("5 s^-1"),
        "king": {"nodes": {"n": {"par": {"order": "3 s^-1"}, "state": {"served": "0"}}}},
        "pair": pair("500 K"),
        "lid": {
            "nodes": {"n": {"stuff": {"ore": "1 kg"}, "T": "400 K", "par": {"soak": "0.001 s^-1"}}},
            "links": [{"a": "n", "b": "pair.cold", "par": {"wire": "1 W K^-1"}}]
        },
        "bell": at(0.0, json!({"state": {"loud": "1"}})),
        "ear": at(50.0, json!({"state": {"hits": "0"}}))
    }));
    let mut w = empty(&c);
    let place = |w: &mut World, id: &str| {
        w.place(id, &c.things[id]).unwrap();
        w.check_kept().unwrap();
    };

    // His lord is nobody yet, so he walks on his own.
    place(&mut w, "one");
    place(&mut w, "pair");
    w.run_to(10_000).unwrap();
    near(get(&w.look(10_000).unwrap(), "one.n", "steps"), 10.0);

    // Nothing but the new node changes, and yet a law wakes at a node that was there, takes the place of another, and joins the two.
    place(&mut w, "king");
    w.run_to(20_000).unwrap();
    let seen = w.look(20_000).unwrap();
    near(get(&seen, "one.n", "steps"), 10.0 + 3.0 * 10.0);
    near(get(&seen, "king.n", "served"), 2.0 * 10.0);

    // One more in the sum of the lord.
    place(&mut w, "two");
    w.run_to(30_000).unwrap();
    let seen = w.look(30_000).unwrap();
    near(get(&seen, "king.n", "served"), 20.0 + (2.0 + 5.0) * 10.0);
    near(get(&seen, "two.n", "steps"), 3.0 * 10.0);

    // A link to a node that was there: two islands become one.
    place(&mut w, "lid");
    // A sound, and somebody who hears it 5 s later: nobody heard it before.
    place(&mut w, "bell");
    place(&mut w, "ear");
    let since = w.now_ms();
    w.run_to(since + 6_000).unwrap();
    assert_eq!(get(&w, "ear.n", "hits"), 1.0);

    // A kind that the node did not have: its warmth and mass read one store more, and a reaction finds what it needs.
    let some = Quantity::parse(&w.book().units, "1 kg").unwrap();
    w.give("lid.n", "mud", &some).unwrap();
    w.check_kept().unwrap();
    near(get(&w, "lid.n", "m"), 2.0);
    let given = w.now_ms();
    w.run_to(given + 1_000_000).unwrap();
    let seen = w.look(given + 1_000_000).unwrap();
    let left = get(&seen, "lid.n", "kg.mud");
    // e^-1 of it is left after 1000 s.
    assert!((left - 0.367_879_441).abs() < 0.02, "{left}");
    assert!((left + get(&seen, "lid.n", "kg.sand") - 1.0).abs() < 1e-12);

    w.check_kept().unwrap();
    let opened = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
    opened.check_kept().unwrap();
    assert!(w.books().unwrap().is_zero());
}

#[test]
fn who_is_not_touched_keeps_his_step() {
    let c = checked(&json!({"pair": pair("500 K"), "other": pair("700 K")}));
    let mut alone = empty(&c);
    alone.place("pair", &c.things["pair"]).unwrap();
    let mut beside = alone.clone();
    for w in [&mut alone, &mut beside] {
        w.run_to(333_333).unwrap();
    }
    // Neither a new thing nor a new sort of store somewhere else ends the step that waits here.
    beside.place("other", &c.things["other"]).unwrap();
    beside.run_to(444_444).unwrap();
    let some = Quantity::parse(&beside.book().units, "1 kg").unwrap();
    beside.give("other.hot", "sand", &some).unwrap();
    beside.check_kept().unwrap();
    for w in [&mut alone, &mut beside] {
        w.run_to(HOUR).unwrap();
        *w = w.look(HOUR).unwrap();
    }
    for node in ["pair.hot", "pair.cold"] {
        let (a, b) = (get(&alone, node, "T"), get(&beside, node, "T"));
        assert_eq!(a.to_bits(), b.to_bits(), "{node}: {a} and {b}");
    }
}

#[test]
fn what_is_refused_leaves_no_trace() {
    let twice = json!({
        "nodes": {"n": {"stuff": {"ore": "1 kg"}, "T": "400 K"}},
        "links": [{"a": "n", "b": "pair.cold", "par": {"wire": "1 W K^-1", "lead": "1 W K^-1"}}]
    });
    let c = checked(&json!({"pair": pair("500 K"), "twice": twice}));
    let mut w = empty(&c);
    w.place("pair", &c.things["pair"]).unwrap();
    w.run_to(333_333).unwrap();
    let mut other = w.clone();

    let before = w.save().unwrap();
    let e = w
        .place("twice", &c.things["twice"])
        .unwrap_err()
        .to_string();
    assert!(e.contains("both move heat between"), "{e}");
    // More than is there. That is found only after the island was brought to now, and that is taken back too.
    let less = Quantity::parse(&w.book().units, "-5 kg").unwrap();
    assert!(w.give("pair.hot", "ore", &less).is_err());
    assert_eq!(w.save().unwrap(), before);
    w.check_kept().unwrap();
    for w in [&mut w, &mut other] {
        w.run_to(HOUR).unwrap();
    }
    assert_eq!(w.save().unwrap(), other.save().unwrap());
    assert_eq!(w.work(), other.work());
}

/// The instant at which a node stands: the end of the last step that was taken.
fn stands(w: &World, node: &str) -> Ms {
    let saved: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    saved["nodes"][node]["pace"]["at_ms"].as_i64().unwrap()
}

/// Something hot that sounds, with a link to the cold node of the pair.
fn horn() -> Value {
    let node = json!({"stuff": {"ore": "1 kg"}, "T": "400 K", "state": {"loud": "1"}});
    let mut horn = at(0.0, node);
    horn["links"] = json!([{"a": "n", "b": "pair.cold", "par": {"wire": "1 W K^-1"}}]);
    horn
}

#[test]
fn what_is_refused_after_others_were_brought_leaves_no_trace() {
    let c = checked(&json!({
        "pair": pair("500 K"),
        "ear": at(50.0, json!({"state": {"hits": "0"}})),
        "horn": horn()
    }));
    let mut fine = empty(&c);
    for id in ["pair", "ear"] {
        fine.place(id, &c.things[id]).unwrap();
    }
    fine.run_to(333_333).unwrap();
    // No signal can have a number any more. That the ear cannot be told is found last of all.
    let mut saved: Value = serde_json::from_str(&fine.save().unwrap()).unwrap();
    saved["signals"]["next"] = json!(u64::MAX);
    let mut w = World::load(Arc::new(fine.book().clone()), &saved.to_string()).unwrap();
    w.run_to(333_334).unwrap();
    let mut other = w.clone();

    let before = w.save().unwrap();
    for _ in 0..2 {
        let e = w.place("horn", &c.things["horn"]).unwrap_err().to_string();
        assert!(e.contains("too many signals"), "{e}");
        assert_eq!(w.save().unwrap(), before);
        assert_eq!(w.work(), other.work());
        w.check_kept().unwrap();
    }
    for w in [&mut w, &mut other] {
        w.run_to(HOUR).unwrap();
        w.check_kept().unwrap();
    }
    assert_eq!(w.save().unwrap(), other.save().unwrap());
    assert_eq!(w.work(), other.work());

    // With numbers left it can be placed. The pair was in a step and is brought to now; the ear only hears of it later and keeps its step.
    let (hot, ear) = (stands(&fine, "pair.hot"), stands(&fine, "ear.n"));
    assert!(hot < 333_333 && ear < 333_333, "{hot} {ear}");
    fine.place("horn", &c.things["horn"]).unwrap();
    fine.check_kept().unwrap();
    assert_eq!(stands(&fine, "pair.hot"), 333_333);
    assert_eq!(stands(&fine, "ear.n"), ear);
    fine.run_to(333_333 + 6_000).unwrap();
    assert_eq!(get(&fine, "ear.n", "hits"), 1.0);
    assert!(fine.books().unwrap().is_zero());
}

/// Things that come while a world runs, and a new sort of store; before each run on to an instant `between` may do something else.
fn arrivals(c: &Checked, mut between: impl FnMut(&mut World, Ms)) -> World {
    let mut w = empty(c);
    for id in ["pair", "one"] {
        w.place(id, &c.things[id]).unwrap();
    }
    let mut until = 0;
    for id in ["ear", "lid", "king", "horn", "two", "bell"] {
        until += 123_457;
        between(&mut w, until);
        w.run_to(until).unwrap();
        w.place(id, &c.things[id]).unwrap();
        w.check_kept().unwrap();
        // While what was just sent is on its way, and those who were there are in their steps.
        until += 1_501;
        between(&mut w, until);
        w.run_to(until).unwrap();
        if id == "king" {
            let some = Quantity::parse(&w.book().units, "1 kg").unwrap();
            w.give("lid.n", "mud", &some).unwrap();
            w.check_kept().unwrap();
        }
    }
    between(&mut w, HOUR);
    w.run_to(HOUR).unwrap();
    w.check_kept().unwrap();
    w
}

/// Everything that the tests with arrivals place. A breeze goes before a gale by name, and both before the air of the whistle, which goes as fast as
/// the breeze.
fn guests() -> Checked {
    let air = |wind: &str| json!({"outside": true, "par": {"wind": wind}});
    let blows = |wind: &str| json!({"nodes": {"air": air(wind)}, "links": [{"a": "air", "b": "whistle.ear"}]});
    let mut whistle = at(0.0, json!({"state": {"shrill": "1"}}));
    whistle["nodes"]["ear"] = at(34.0, json!({"state": {"heed": "0"}}))["nodes"]["n"].clone();
    whistle["nodes"]["air"] = air("5 m s^-1");
    whistle["links"] = json!([{"a": "air", "b": "ear"}]);
    let follower = |weight: &str| {
        json!({"nodes": {"n": {
            "ref": {"lord": "king.n"}, "par": {"weight": weight}, "state": {"steps": "0"}
        }}})
    };
    checked(&json!({
        "pair": pair("500 K"),
        "one": follower("2 s^-1"),
        "two": follower("5 s^-1"),
        "king": {"nodes": {"n": {"par": {"order": "3 s^-1"}, "state": {"served": "0"}}}},
        "lid": {
            "nodes": {"n": {"stuff": {"ore": "1 kg"}, "T": "400 K", "par": {"soak": "0.001 s^-1"}}},
            "links": [{"a": "n", "b": "pair.cold", "par": {"wire": "1 W K^-1"}}]
        },
        "whistle": whistle,
        "gale": blows("50 m s^-1"),
        "breeze": blows("5 m s^-1"),
        "horn": horn(),
        "bell": at(120.0, json!({"state": {"loud": "2"}})),
        "ear": at(50.0, json!({"state": {"hits": "0"}}))
    }))
}

#[test]
fn slices_looks_and_openings_change_no_bit_of_a_world_to_which_things_come() {
    let c = guests();
    let once = arrivals(&c, |_, _| {});
    let want = once.save().unwrap();
    let cuts = |w: &World, until: Ms| -> Vec<Ms> {
        let from = w.now_ms();
        (1..8).map(|i| from + (until - from) * i / 8).collect()
    };
    let sliced = arrivals(&c, |w, until| {
        for cut in cuts(w, until) {
            w.run_to(cut).unwrap();
        }
    });
    assert_eq!(sliced.save().unwrap(), want);
    assert_eq!(sliced.events(), once.events());
    let looked = arrivals(&c, |w, until| {
        w.look(until + 777).unwrap();
        for cut in cuts(w, until) {
            w.run_to(cut).unwrap();
            w.look(cut).unwrap();
        }
    });
    assert_eq!(looked.save().unwrap(), want);
    let opened = arrivals(&c, |w, until| {
        for cut in cuts(w, until) {
            w.run_to(cut).unwrap();
            *w = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
            w.check_kept().unwrap();
        }
    });
    assert_eq!(opened.save().unwrap(), want);
    assert!(once.books().unwrap().is_zero());
}

#[test]
fn two_things_that_come_at_one_instant_may_come_in_either_order() {
    let c = guests();
    for pair in [
        ["one", "king"],
        ["one", "two"],
        ["bell", "ear"],
        ["lid", "horn"],
        ["horn", "ear"],
        ["gale", "breeze"],
    ] {
        let [mut w, mut other] = [pair, [pair[1], pair[0]]].map(|ids| {
            let mut w = empty(&c);
            for id in ["pair", "whistle"] {
                w.place(id, &c.things[id]).unwrap();
            }
            w.run_to(333_333).unwrap();
            for id in ids {
                w.place(id, &c.things[id]).unwrap();
                w.check_kept().unwrap();
            }
            w
        });
        for until in [333_333, 400_000, HOUR] {
            for w in [&mut w, &mut other] {
                w.run_to(until).unwrap();
            }
            // The save has every value, and with the paces also the islands.
            assert_eq!(w.save().unwrap(), other.save().unwrap(), "{pair:?} {until}");
            for id in pair {
                assert_eq!(w.wakes(id), other.wakes(id), "{pair:?} {id}");
                for law in w.book().laws.keys() {
                    let (one, two) = (w.why(id, law).unwrap(), other.why(id, law).unwrap());
                    assert_eq!(one, two, "{pair:?} {id} {law}");
                }
            }
        }
    }
}

#[test]
fn a_step_whose_news_cannot_be_told_has_not_happened() {
    let c = checked(&json!({
        "bell": at(0.0, json!({"par": {"tone": "1"}, "state": {"told": "0"}})),
        "ear": at(50.0, json!({"state": {"hits": "0"}}))
    }));
    let mut w = empty(&c);
    for id in ["bell", "ear"] {
        w.place(id, &c.things[id]).unwrap();
    }
    // The last number that a signal can have is used up, so the call at 5 s finds none. The state that the same event changes, its
    // memory and the list of events must be as before it.
    let mut saved: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    saved["signals"]["next"] = json!(u64::MAX);
    let book = Arc::new(w.book().clone());
    let mut w = World::load(Arc::clone(&book), &saved.to_string()).unwrap();
    let e = w.run_to(10_000).unwrap_err().to_string();
    assert!(e.contains("too many signals"), "{e}");
    assert_eq!(w.now_ms(), 5_000);
    assert_eq!(get(&w, "bell.n", "told"), 0.0);
    assert!(w.events().is_empty());
    assert!(w.seen(17.0).unwrap().is_empty());

    // So the same error comes again, here and after an opening, and nothing is any different.
    let text = w.save().unwrap();
    let mut again = World::load(book, &text).unwrap();
    for w in [&mut w, &mut again] {
        assert_eq!(w.run_to(10_000).unwrap_err().to_string(), e);
        assert_eq!(w.save().unwrap(), text);
    }

    // With numbers left the same event happens, once.
    let mut saved: Value = serde_json::from_str(&text).unwrap();
    saved["signals"]["next"] = json!(0);
    let mut w = World::load(Arc::new(w.book().clone()), &saved.to_string()).unwrap();
    w.run_to(20_000).unwrap();
    assert_eq!(get(&w, "bell.n", "told"), 1.0);
    let events: Vec<(Ms, &str)> = w
        .events()
        .iter()
        .map(|e| (e.at_ms, e.law.as_str()))
        .collect();
    assert_eq!(events, [(5_000, "calls"), (10_000, "hears")]);
}

/// A pair that exchanges heat, a walker, a bell and an ear, beside `idle` nodes in which nothing happens.
fn crowd(idle: usize) -> World {
    let mut things = json!({
        "busy": pair("500 K"),
        "walker": {"nodes": {"n": {"state": {"steps": "0"}}}},
        "bell": at(0.0, json!({"state": {"loud": "1"}})),
        "ear": at(50.0, json!({"state": {"hits": "0"}}))
    });
    // No thing may have more than 200 nodes.
    for first in (0..idle).step_by(200) {
        let nodes: serde_json::Map<String, Value> = (first..idle.min(first + 200))
            .map(|i| {
                (
                    format!("n{i}"),
                    json!({"stuff": {"ore": "1 kg"}, "T": "300 K"}),
                )
            })
            .collect();
        things[format!("idle{first}")] = json!({ "nodes": nodes });
    }
    let c = checked(&things);
    let mut w = empty(&c);
    for (id, thing) in &c.things {
        w.place(id, thing).unwrap();
    }
    w
}

/// The time does not come from the library but from here, and only a ratio is asked for: with a cost for each idle node it would be near 100.
#[test]
fn a_step_costs_the_same_beside_a_hundred_and_ten_thousand_idle_nodes() {
    let run = |idle: usize| -> (Vec<u64>, Duration) {
        let mut w = crowd(idle);
        // A step of somebody idle is 8 times as long as the one before, so the n-th ends at 1024 ms x (8^n - 1)/7: the fifth at 1.33 h and the
        // sixth at 10.65 h. None ends in the hour that is measured.
        w.run_to(5 * HOUR).unwrap();
        let mut steps = Vec::new();
        let mut least = Duration::MAX;
        for i in 1..=60 {
            let before = w.work().0;
            let some = Quantity::parse(&w.book().units, "1e3 J").unwrap();
            let began = Instant::now();
            // Something that starts short steps again, a hand and the run.
            w.give("busy.hot", "H", &some).unwrap();
            w.run_to(5 * HOUR + i * MINUTE).unwrap();
            least = least.min(began.elapsed());
            steps.push(w.work().0 - before);
        }
        assert!(w.books().unwrap().is_zero());
        (steps, least)
    };
    let (few, fast) = run(100);
    let (many, slow) = run(10_000);
    assert_eq!(few, many);
    assert!(few.iter().sum::<u64>() >= 60, "{few:?}");
    assert!(
        slow < fast * 10,
        "{slow:?} beside ten thousand, {fast:?} beside a hundred"
    );
}
