use super::super::Lists;
use super::*;
use crate::quantity::Quantity;
use crate::{check, Checked, Sources};
use serde_json::{json, Value};

/// A world with the nodes p and q of one thing t. The hum goes at 10 m/s.
fn world(hum: &Value, laws: &Value, p: &Value, q: &Value) -> World {
    let mut carrier = json!({"speed": "10 m s^-1"});
    for (key, v) in hum.as_object().unwrap() {
        carrier[key] = v.clone();
    }
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {
            "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
            "vx": ["m s^-1", "how fast it goes east"],
            "loud": ["1", "how loud it is"], "odd": ["1", "a number that may have no root"],
            "away": ["1", "how far away it was heard, in m"],
            "held": ["J", "what is stored"]
        },
        "carriers": {"hum": carrier},
        "laws": laws
    });
    let things = json!({"t": {"nodes": {"p": p, "q": q}}});
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    w
}

fn get(w: &World, node: &str, word: &str) -> f64 {
    w.get(node, word).unwrap().unwrap().value
}

#[test]
fn a_row_that_the_kernel_stops_sends_nothing_while_it_lasts() {
    // Its value has a number all the time; what else it does has none while odd is below 0.
    let laws = json!([
        {"id": "m1", "on": ["a"], "do": [
            {"send": "hum", "with": {"P": "a.loud*1 W"}, "energy": "a.loud*1 W", "from": "a.held"},
            {"state": "a.away", "by": "sqrt(a.odd)*1 s^-1"}
        ]},
        {"id": "m2", "on": ["a"], "event": true, "when": "a.gets.hum.P>5 W", "do": [{"state": "a.vx", "by": "1 m s^-1"}]}
    ]);
    let p = json!({
        "par": {"x": "0 m", "y": "0 m", "z": "0 m", "loud": "10"},
        "state": {"odd": "1", "away": "0"}, "energy": {"held": "1e6 J"}
    });
    let q = json!({"par": {"x": "34 m", "y": "0 m", "z": "0 m"}, "state": {"vx": "0 m s^-1"}});
    let hum = json!({"sends": {"P": "W"}, "carries": "energy"});
    let mut w = world(&hum, &laws, &p, &q);
    let heard = |w: &mut World, t: Ms| {
        w.run_to(t).unwrap();
        get(w, "t.q", "gets.hum.P")
    };
    assert_eq!(heard(&mut w, 10_000), 10.0);
    assert_eq!(w.gaps().count(), 0);

    w.set("t.p", "odd", &Quantity::plain(-1.0)).unwrap();
    let held = get(&w, "t.p", "held");
    // Silence takes 3.4 s like the sound.
    assert_eq!([13_399, 13_400].map(|t| heard(&mut w, t)), [10.0, 0.0]);
    w = w.look(20_000).unwrap();
    assert_eq!(get(&w, "t.p", "held"), held);
    let sorts: Vec<&str> = w.gaps().map(|g| g.note.sort.as_str()).collect();
    assert_eq!(sorts, ["math"]);

    w.set("t.p", "odd", &Quantity::plain(1.0)).unwrap();
    assert_eq!([23_399, 23_400].map(|t| heard(&mut w, t)), [0.0, 10.0]);
    assert!(w.books().unwrap().is_zero());
}

/// p stands at 0 m, q goes east from there at 1 m/s and keeps how far away it heard something. Its steps grow long.
fn walker(sends: &Value) -> World {
    let laws = json!([
        sends,
        {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
        {"id": "m3", "on": ["a"], "event": true, "when": "a.gets.hum.near>1.5", "do": [{"state": "a.away", "by": "a.gets.hum.way"}]}
    ]);
    let p = json!({"par": {"x": "0 m", "y": "0 m", "z": "0 m"}, "state": {"loud": "1"}});
    let q = json!({"par": {"y": "0 m", "z": "0 m", "vx": "1 m s^-1"}, "state": {"x": "0 m", "away": "0"}});
    let hum = json!({"sends": {"v": "1"}, "num": {"r1": "1 m"}, "feel": {"near": "v", "way": "r/r1"}});
    world(&hum, &laws, &p, &q)
}

/// What q sent off by a hum of 500 s: when it was heard, and how far away.
fn heard_at_500_m(w: &World) {
    let events = w.events().iter().filter(|e| e.law == "m3");
    let at: Vec<Ms> = events.map(|e| e.at_ms).collect();
    assert!(
        matches!(at[..], [t] if (549_999..=550_002).contains(&t)),
        "{at:?}"
    );
    let far = get(w, "t.q", "away");
    assert!((far - 500.0).abs() < 0.01, "{far}");
    assert_eq!(w.gaps().count(), 0);
}

#[test]
fn a_pulse_finds_a_walker_where_he_is_when_it_is_sent() {
    let calls = json!({"id": "m1", "on": ["a"], "every": "10000 s", "at": "500 s", "do": [{"send": "hum", "with": {"v": "2*a.loud"}}]});
    let start = walker(&calls);
    let mut once = start.clone();
    once.run_to(499_999).unwrap();
    // The step in which he is began long before.
    let q = once.island_of("t.q").unwrap();
    assert!(once.pace(q).unwrap().at_ms < 400_000);
    once.run_to(700_000).unwrap();
    heard_at_500_m(&once);
    let want = once.save().unwrap();

    for t in [80_000, 499_999, 500_000, 500_001] {
        let mut w = start.clone();
        w.run_to(t).unwrap();
        w.look(t + 1_000).unwrap();
        let mut again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
        for w in [&mut w, &mut again] {
            w.run_to(700_000).unwrap();
            assert_eq!(w.save().unwrap(), want, "{t} ms");
        }
    }
}

#[test]
fn who_comes_fast_and_stops_ahead_of_a_slow_sender_hears_him_pass() {
    // p hums and goes east at 1 m/s. q comes towards him at 100 m/s and stops at 2000 m, when p is at 980 m in steps that had grown long.
    let laws = json!([
        {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
        {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
        {"id": "m3", "on": ["a"], "do": [{"state": "a.x", "by": "a.odd*1 m s^-1"}]},
        {"id": "m4", "on": ["a"], "event": true, "when": "a.x<2000 m", "do": [{"state": "a.odd", "by": "100"}]},
        {"id": "m5", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.away", "by": "a.gets.hum.way"}]}
    ]);
    let p = json!({"par": {"y": "0 m", "z": "0 m", "vx": "1 m s^-1", "loud": "1"}, "state": {"x": "0 m"}});
    let q = json!({"par": {"y": "0 m", "z": "0 m"}, "state": {"x": "100000 m", "odd": "-100", "away": "0"}});
    let hum = json!({
        "speed": "1000 m s^-1", "sends": {"v": "1"}, "num": {"r1": "1 m"},
        "feel": {"near": "v*(10 m/(r+1 m))", "way": "r/r1"}
    });
    let start = world(&hum, &laws, &p, &q);
    let mut once = start.clone();
    once.run_to(981_000).unwrap();
    assert_eq!(once.events().iter().filter(|e| e.law == "m4").count(), 1);
    // The two are about 1020 m apart.
    let most = once.signals.strides["t.p"];
    assert!(most < 550.0, "{most}");

    once.run_to(2_400_000).unwrap();
    // It is felt as more than 0.5 within 19 m, and told a tenth and then a quarter of the way later at the most.
    let heard = once.events().iter().filter(|e| e.law == "m5");
    let heard: Vec<Ms> = heard.map(|e| e.at_ms).collect();
    assert!(
        matches!(heard[..], [t] if (1_979_000..=1_988_000).contains(&t)),
        "{heard:?}"
    );
    let far = get(&once, "t.q", "away");
    assert!((12.5..=19.0).contains(&far), "{far}");
    assert_eq!(once.gaps().count(), 0);
    let want = once.save().unwrap();

    for t in [300_000, 979_999, 980_001, 1_500_000, 1_983_000] {
        let mut w = start.clone();
        w.run_to(t).unwrap();
        w.look(t + 1_000).unwrap();
        let mut again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
        for w in [&mut w, &mut again] {
            w.run_to(2_400_000).unwrap();
            assert_eq!(w.save().unwrap(), want, "{t} ms");
        }
    }
}

#[test]
fn news_of_what_lasts_finds_a_walker_where_he_is_when_it_is_sent() {
    let sounds =
        json!({"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]});
    let mut w = walker(&sounds);
    w.run_to(500_000).unwrap();
    w.set("t.p", "loud", &Quantity::plain(2.0)).unwrap();
    w.run_to(551_000).unwrap();
    heard_at_500_m(&w);
}

/// A node that stands still so many m to the east.
fn at(x: f64, mut node: Value) -> Value {
    for (axis, far) in [("x", x), ("y", 0.0), ("z", 0.0)] {
        node["par"][axis] = json!(format!("{far} m"));
    }
    node
}

/// A node that goes east from there at 1 m/s.
fn goes(x: f64, mut node: Value) -> Value {
    node["state"]["x"] = json!(format!("{x} m"));
    node["par"] = json!({"y": "0 m", "z": "0 m", "vx": "1 m s^-1"});
    node
}

/// An empty world under this book, and the things.
fn empty(book: &Value, things: &Value) -> (World, Checked) {
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let book = Arc::new(c.book.clone().unwrap());
    (World::new(book, World::TOLERANCE).unwrap(), c)
}

/// The nodes of these names in the thing t: p sounds and hears, q hears, r sounds and goes, s hears and goes, u sounds. From o, which is outside, a
/// law sends over a link to u. As soon as u can hold k1, both laws that sound there give way to others. The thing v, which is not placed,
/// sounds.
fn crowd(names: &[&str]) -> (World, Checked) {
    let book = json!({
        "words": {
            "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
            "vx": ["m s^-1", "how fast it goes east"],
            "loud": ["1", "how loud it is"], "tone": ["1", "how loud it is outside"],
            "hits": ["1", "how often it was heard"], "leak": ["s^-1", "share that goes in a second"]
        },
        "kinds": {"k1": {"of": {"e": 1}}},
        "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}},
        "laws": [
            {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
            {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
            {"id": "m3", "on": ["a"], "event": true, "when": "a.gets.hum.v>1000", "do": [{"state": "a.hits", "by": "1"}]},
            {"id": "m5", "on": ["a", "b"], "do": [{"send": "hum", "with": {"v": "a.tone*b.loud"}}]},
            {"id": "m6", "on": ["a", "b"], "instead_of": ["m5"], "outside": "for the test", "do": [
                {"move": "l.leak*b.kg.k1", "of": "k1", "from": "b", "to": "w"}
            ]},
            {"id": "m9", "on": ["a"], "instead_of": ["m1"], "outside": "for the test", "do": [
                {"move": "0.001 s^-1*a.kg.k1", "of": "k1", "from": "a", "to": "w"}
            ]}
        ]
    });
    let all = json!({
        "p": at(0.0, json!({"state": {"loud": "1", "hits": "0"}})),
        "q": at(50.0, json!({"state": {"hits": "0"}})),
        "r": goes(1_000.0, json!({"state": {"loud": "1"}})),
        "s": goes(-5_000.0, json!({"state": {"hits": "0"}})),
        "u": at(200.0, json!({"state": {"loud": "1"}})),
        "o": at(300.0, json!({"outside": true, "par": {"tone": "2"}}))
    });
    let mut nodes = json!({});
    for name in names {
        nodes[*name] = all[*name].clone();
    }
    let v = at(-100.0, json!({"state": {"loud": "1"}}));
    let things = json!({
        "t": {"nodes": nodes, "links": [{"a": "o", "b": "u", "par": {"leak": "0.001 s^-1"}}]},
        "v": {"nodes": {"n": v}}
    });
    let (mut w, c) = empty(&book, &things);
    w.place("t", &c.things["t"]).unwrap();
    (w, c)
}

/// The lists beside the signals are those that would be made from nothing.
fn check_lists(w: &World) {
    let s = &w.signals;
    let (senders, hearers) = (&s.senders_before, &s.hearers_before);
    let lists = Lists::of(&w.places, &s.air, &s.way, senders, hearers);
    assert_eq!(s.lists, lists);
}

/// Exactly those who go by somebody have a stride.
fn check_strides(w: &World) {
    let goers = w.binding.islands.iter().flat_map(|i| &i.ways.goers);
    let goers: BTreeSet<&String> = goers.map(|g| &g.node).collect();
    assert_eq!(w.signals.strides.keys().collect::<BTreeSet<_>>(), goers);
}

#[test]
fn only_those_are_looked_at_whom_a_pass_over_all_would_find() {
    let (mut w, _) = crowd(&["p", "q", "r", "s", "u", "o"]);
    // Four who sound, and three who hear; p does not hear himself.
    assert_eq!(w.signals.heard.len(), 11);
    for t in [0, 10_000, 100_000, 300_000] {
        w.run_to(t).unwrap();
        check_lists(&w);
        for island in w.all_islands() {
            let island = w.binding.islands.get(island).unwrap();
            let all = w.signals.heard.keys().filter(|(emitter, hearer, _)| {
                let from = &w.signals.air[emitter].from;
                island.nodes.contains(from) || island.nodes.contains(hearer)
            });
            let all: BTreeSet<Told> = all.cloned().collect();
            assert_eq!(w.told_here(island), all, "{:?} at {t} ms", island.nodes);
        }
    }

    // u can hold k1 now.
    w.bring_all().unwrap();
    let book = Arc::clone(&w.book);
    w.places.stuff(&book, &mut w.stores, "t.u", "k1").unwrap();
    let touched = BTreeSet::from(["t.u".to_string()]);
    let binding = Arc::make_mut(&mut w.binding);
    let change = binding
        .change(&book, &mut w.places, &mut w.stores, &touched)
        .unwrap();
    let air = w.signals.air.iter();
    let gone = air.filter(|(emitter, air)| !still_sends(&w.binding, emitter, air));
    let gone: BTreeSet<String> = gone.map(|(emitter, _)| emitter.clone()).collect();
    let want = ["m1@t.u!0", "m5@t.o>t.u/t#0!0"].map(str::to_string);
    assert_eq!(gone, BTreeSet::from(want));
    assert_eq!(w.gone(&w.binding, &change), gone);

    w.bound_anew(&change).unwrap();
    check_lists(&w);
    check_strides(&w);
    assert_eq!(w.signals.heard.len(), 5);
    for emitter in &gone {
        assert!(!w.signals.air.contains_key(emitter));
        let ends = w.signals.way.iter();
        let ends = ends.filter(|(_, a)| a.emitter == *emitter && silent(&a.felt));
        let ends: BTreeSet<&str> = ends.map(|(due, _)| due.node.as_str()).collect();
        assert_eq!(ends, BTreeSet::from(["t.p", "t.q", "t.s"]));
    }
    // All of it is noted.
    let (before, mark) = (w.signals.clone(), w.signals.mark());
    w.hush("m1@t.p!0", &mut Then::at(w.now_ms)).unwrap();
    assert_ne!(w.signals, before);
    w.signals.back(mark);
    assert_eq!(w.signals, before);
}

#[test]
fn what_is_taken_back_at_one_instant_leaves_no_trace_in_the_numbers_and_lists() {
    let (mut w, _) = crowd(&["p", "q", "r", "s", "u", "o"]);
    w.run_to(300_000).unwrap();
    let set = |w: &mut World, louds: &[(&str, f64)]| {
        for (node, loud) in louds {
            w.set(node, "loud", &Quantity::plain(*loud)).unwrap();
            check_lists(w);
            check_strides(w);
        }
    };
    let mut other = w.clone();
    set(&mut w, &[("t.p", 1.0), ("t.u", 3.0)]);
    // The numbers of what u sends come after those of p, until these are free again.
    set(&mut other, &[("t.p", 5.0), ("t.u", 3.0)]);
    assert_eq!(other.signals.next, w.signals.next + 2);
    set(&mut other, &[("t.p", 0.0), ("t.p", 1.0)]);
    assert_eq!(other.signals, w.signals);
    for w in [&mut w, &mut other] {
        assert!(!w.signals.senders_before.is_empty() && !w.signals.hearers_before.is_empty());
        w.run_to(300_001).unwrap();
        assert!(w.signals.senders_before.is_empty() && w.signals.hearers_before.is_empty());
        check_lists(w);
    }
    assert_eq!(other.save().unwrap(), w.save().unwrap());
}

#[test]
fn a_new_hearer_is_told_where_a_sender_in_a_long_step_is_now() {
    // What p holds goes down by 1 J in a second, and m goes 1 m. r, far away, has heard both all the time.
    let book = json!({
        "words": {
            "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
            "vx": ["m s^-1", "how fast it goes east"],
            "loud": ["1", "how loud it is"], "hits": ["1", "how often it was heard"],
            "held": ["J", "what is stored"], "spent": ["J", "what is stored elsewhere"]
        },
        "carriers": {"hum": {
            "sends": {"v": "1"}, "reads": {"a.held": "J"}, "num": {"j1": "1 J"}, "speed": "10 m s^-1",
            "feel": {"near": "v", "left": "v*a.held/j1"}
        }},
        "laws": [
            {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
            {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
            {"id": "m3", "on": ["a"], "do": [{"energy": "1 W", "from": "a.held", "to": "a.spent"}]},
            {"id": "m4", "on": ["a"], "event": true, "when": "a.gets.hum.near>1000", "do": [{"state": "a.hits", "by": "1"}]}
        ]
    });
    let p = json!({"state": {"loud": "1"}, "energy": {"held": "1e6 J", "spent": "0 J"}});
    let m = json!({"state": {"loud": "1"}, "energy": {"held": "5 J"}});
    let hears = || json!({"state": {"hits": "0"}});
    let things = json!({
        "t": {"nodes": {"p": at(0.0, p), "m": goes(0.0, m), "r": at(100_000.0, hears())}},
        "u": {"nodes": {"q": at(100.0, hears())}}
    });
    let (mut w, c) = empty(&book, &things);
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(500_500).unwrap();
    for node in ["t.p", "t.m"] {
        let island = w.island_of(node).unwrap();
        assert!(w.pace(island).unwrap().at_ms < 500_000, "{node}");
    }
    w.place("u", &c.things["u"]).unwrap();
    check_lists(&w);
    check_strides(&w);
    let path = |from: &str| {
        let told = [&format!("m1@{from}!0"), "u.q", "hum"].map(str::to_string);
        w.signals.heard[&told.into()].path.clone().unwrap()
    };
    let (p, m) = (path("t.p"), path("t.m"));
    assert_eq!(p.to_m, [100.0, 0.0, 0.0]);
    // A store fades by its law: with 1e6 J, of which 0.01 of the scale is 10 J, a share of 1e-5 of the 500.5 J stays.
    let held = 1e6 - 500.5 * (1.0 - 1e-5);
    assert!((p.words[0] - held).abs() < 1e-5, "{p:?}");
    assert!((m.to_m[0] + 400.5).abs() < 1e-6, "{m:?}");
    assert_eq!(m.words, [5.0]);
}

#[test]
fn who_moves_gets_a_stride_when_something_can_come_through() {
    // As long as nobody has a link to something outside nothing comes to q, and he may go as far as he likes in one step.
    let book = json!({
        "words": {
            "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
            "vx": ["m s^-1", "how fast it goes east"], "wind": ["m s^-1", "how fast the air goes"],
            "loud": ["1", "how loud it is"], "hits": ["1", "how often it was heard"]
        },
        "carriers": {"hum": {"sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "speed": "m.wind"}},
        "laws": [
            {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
            {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
            {"id": "m4", "on": ["a"], "event": true, "when": "a.gets.hum.v>1000", "do": [{"state": "a.hits", "by": "1"}]}
        ]
    });
    let things = json!({
        "t": {"nodes": {
            "p": at(0.0, json!({"state": {"loud": "1"}})),
            "q": goes(1_000.0, json!({"state": {"hits": "0"}}))
        }},
        "u": {
            "nodes": {"o": {"outside": true, "par": {"wind": "10 m s^-1"}}},
            "links": [{"a": "o", "b": "t.p"}]
        }
    });
    let (mut w, c) = empty(&book, &things);
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(500_000).unwrap();
    assert_eq!(w.signals.strides["t.q"], f64::MAX);
    // The link is that of p, who stands still.
    w.place("u", &c.things["u"]).unwrap();
    w.check_kept().unwrap();
    check_strides(&w);
    // A quarter of the 1500 m.
    let most = w.signals.strides["t.q"];
    assert!((most - 375.0).abs() < 1e-6, "{most}");
}

#[test]
fn strides_after_a_change_are_those_of_an_opened_world() {
    let (mut w, c) = crowd(&["s", "u", "o"]);
    let check_opened = |w: &mut World, goers: &[&str]| {
        check_lists(w);
        check_strides(w);
        let strides = w.signals.strides.keys().map(String::as_str);
        assert_eq!(strides.collect::<Vec<_>>(), goers);
        let mut opened = World::load(Arc::clone(&w.book), &w.save().unwrap()).unwrap();
        assert_eq!(opened.signals, w.signals);
        let later = w.now_ms + 50_000;
        for w in [&mut opened, &mut *w] {
            w.run_to(later).unwrap();
        }
        assert_eq!(opened.save().unwrap(), w.save().unwrap());
    };
    check_opened(&mut w, &["t.s"]);
    // Nobody sounds any more, so s goes by nobody.
    let some = Quantity::parse(&w.book.units, "1 kg").unwrap();
    w.give("t.u", "k1", &some).unwrap();
    check_opened(&mut w, &[]);
    w.place("v", &c.things["v"]).unwrap();
    check_opened(&mut w, &["t.s"]);
}
