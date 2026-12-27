use super::super::super::bind::Binding;
use super::super::super::place::Places;
use super::super::super::signal::Signals;
use super::super::super::store::Stores;
use super::*;
use crate::thing::Thing;
use crate::{check, Book, Sources, World};
use serde_json::{json, Value};
use std::sync::Arc;

/// A book with these laws, and the thing `t` with the one node `a`.
fn checked(laws: Value, node: Value) -> (Book, Thing) {
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {"x": ["1", "a number"], "y": ["1", "another number"]},
        "kinds": {
            "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "k2": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}
        },
        "reactions": [{"id": "r1", "by": ["turns"], "turn": {"k1": -1, "k2": 1}}],
        "laws": laws
    });
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    let things = json!({"t": {"nodes": {"a": node}}});
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    (c.book.unwrap(), c.things["t"].clone())
}

/// A law that a reaction names, so that every book here has one. At `a.x` below -1e9 it would act.
fn turns() -> Value {
    json!({"id": "turns", "on": ["a", "r"], "when": "a.x<-1e9", "do": [{"turn": "0 kg s^-1"}]})
}

/// A world with one law more than [`turns`], after `until` ms.
fn world(law: Value, node: Value, tol: f64, until: Ms) -> World {
    ran(json!([turns(), law]), node, tol, until)
}

fn ran(laws: Value, node: Value, tol: f64, until: Ms) -> World {
    let (book, thing) = checked(laws, node);
    let mut w = World::new(Arc::new(book), tol).unwrap();
    w.place("t", &thing).unwrap();
    w.look(until).unwrap()
}

fn told(w: &World) -> Vec<String> {
    let all = w.gaps().map(|g| &g.note);
    all.map(|n| format!("{} {}: {}", n.at, n.sort, n.text))
        .collect()
}

fn get(w: &World, word: &str) -> f64 {
    w.get("t.a", word).unwrap().unwrap().value
}

fn done(w: &World) -> Vec<bool> {
    w.events().iter().map(|e| e.done).collect()
}

/// The gaps, and what the event has added to `y`, after 10 s with this condition.
fn after(when: &str, x: &str) -> (Vec<String>, f64) {
    let adds = json!({"id": "adds", "on": ["a"], "event": true, "when": when, "do": [{"state": "a.y", "by": "1"}]});
    let node = json!({"stuff": {"k1": "0 kg"}, "state": {"x": x, "y": "0"}});
    let w = world(adds, node, World::TOLERANCE, 10_000);
    (told(&w), get(&w, "y"))
}

fn at<'a>(ctx: &'a Ctx<'a>, values: &'a [f64]) -> Point<'a> {
    Point {
        ctx,
        values,
        at_ms: 0,
    }
}

#[test]
fn a_rate_keeps_the_sides_on_which_the_step_began() {
    let law = json!({"id": "picks", "on": ["a"], "do": [
        {"state": "a.x", "by": "-if(a.x>1, if(a.y>1, 3 s^-1, 5 s^-1), 7 s^-1)"},
        {"state": "a.y", "by": "a.x*if(a.y>1, 11 s^-1, 13 s^-1)"}
    ]});
    let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "2", "y": "0"}});
    let (book, thing) = checked(json!([turns(), law]), node);
    let (mut places, mut stores) = (Places::default(), Stores::default());
    places.add(&book, &mut stores, "t", &thing, 0).unwrap();
    let binding = Binding::make(&book, &mut places, &mut stores).unwrap();
    let ctx = Ctx {
        book: &book,
        binding: &binding,
        stores: &stores,
        signals: &Signals::default(),
        tol: World::TOLERANCE,
    };
    let law = binding.laws.iter().find(|l| l.law == "picks").unwrap();
    let slots = &binding.islands.get(0).unwrap().slots;
    let point = |x: f64, y: f64| -> Vec<f64> {
        let mut values: Vec<f64> = slots.iter().map(|s| stores.value(*s)).collect();
        for (name, v) in [("t.a.x", x), ("t.a.y", y)] {
            let slot = stores.find(name).unwrap();
            values[seat(&ctx, slot).unwrap().place] = v;
        }
        values
    };
    let (first, later) = (point(2.0, 0.0), point(0.5, 2.0));
    let mut stack = Vec::new();
    let start = flags(&at(&ctx, &first), law, &mut stack);
    assert_eq!(start.sides, Some(vec![true, false, false]));
    let held = rates(&at(&ctx, &later), law, &start, &mut stack);
    assert_eq!(held, Ok(vec![-5.0, 6.5]));
    // A step that begins there takes the other sides.
    let start = flags(&at(&ctx, &later), law, &mut stack);
    assert_eq!(start.sides, Some(vec![false, true]));
    let fresh = rates(&at(&ctx, &later), law, &start, &mut stack);
    assert_eq!(fresh, Ok(vec![-7.0, 5.5]));
}

/// The rates of a law of this book at the thing `t` of the one node `a`, if these words of it have these values.
fn rates_of(book: &Value, node: &Value, law: &str, words: &[(&str, f64)]) -> Vec<f64> {
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    let things = json!({"t": {"nodes": {"a": node}}});
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let (book, thing) = (c.book.unwrap(), c.things["t"].clone());
    let (mut places, mut stores) = (Places::default(), Stores::default());
    places.add(&book, &mut stores, "t", &thing, 0).unwrap();
    let binding = Binding::make(&book, &mut places, &mut stores).unwrap();
    let ctx = Ctx {
        book: &book,
        binding: &binding,
        stores: &stores,
        signals: &Signals::default(),
        tol: World::TOLERANCE,
    };
    let mut laws = binding.laws.numbered();
    let (_, place, law) = laws.find(|(_, _, l)| l.law == law).unwrap();
    let island = binding.islands.iter().find(|i| i.laws.contains(&place));
    let slots = island.unwrap().slots.iter();
    let mut values: Vec<f64> = slots.map(|s| stores.value(*s)).collect();
    for (word, x) in words {
        let slot = stores.find(&format!("t.a.{word}")).unwrap();
        values[seat(&ctx, slot).unwrap().place] = *x;
    }
    let mut stack = Vec::new();
    let start = flags(&at(&ctx, &values), law, &mut stack);
    rates(&at(&ctx, &values), law, &start, &mut stack).unwrap()
}

/// The rate of a push of 5 N on 1 kg at this speed. `by` pays: a store that is nearly empty, or the heat of a node at 0.5 K.
fn pushed_at(force: &str, by: &str, speed: f64) -> f64 {
    let book = json!({
        "world": {"T_air": "300 K"},
        "motions": {"x": {"speed": "vx", "inertia": "m"}},
        "words": {
            "x": ["m", "place"], "vx": ["m s^-1", "speed"], "held": ["J", "what is stored"]
        },
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [{"id": "pushes", "on": ["a"], "makes_work": "for the test", "do": [
            {"push": force, "along": "x", "by": by, "to": "a"}
        ]}]
    });
    let node = json!({
        "T": "0.5 K", "stuff": {"k1": "1 kg"}, "energy": {"held": "1e-6 J"},
        "state": {"x": "0 m", "vx": "0 m s^-1"}
    });
    rates_of(&book, &node, "pushes", &[("vx", speed)])[0]
}

#[test]
fn a_push_from_rest_fades_as_one_that_drives() {
    for by in ["a.held", "a"] {
        for (force, sign) in [("5 N", 1.0), ("-5 N", -1.0)] {
            let rest = pushed_at(force, by, 0.0);
            assert!(
                rest * sign > 0.0 && rest.abs() < 4.0,
                "{by} {force}: {rest}"
            );
            assert_eq!(rest, pushed_at(force, by, sign * 1e-9), "{by} {force}");
            // One that brakes takes nothing from its payer.
            assert_eq!(pushed_at(force, by, -sign * 1e-9), sign * 5.0);
        }
    }
    for sign in [1.0, -1.0] {
        // So little is no speed any more.
        let force = if sign > 0.0 { "5 N" } else { "-5 N" };
        let rest = pushed_at(force, "a.held", 0.0);
        for speed in [5e-324, -5e-324, -1e-310] {
            assert_eq!(pushed_at(force, "a.held", sign * speed), rest);
        }
    }
}

#[test]
fn what_a_row_brings_to_a_store_pays_for_what_it_takes() {
    // f is 1/2 where 0.01 J are left, because the scale of the store is 1 J.
    let at = |takes: &str, brings: &str, held: f64| {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {"held": ["J", "what is stored"], "deep": ["J", "what is stored elsewhere"]},
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [{"id": "turns_over", "on": ["a"], "do": [
                {"energy": takes, "from": "a.held", "to": "a.deep"},
                {"energy": brings, "from": "a.deep", "to": "a.held"}
            ]}]
        });
        let node = json!({"stuff": {"k1": "1 kg"}, "energy": {"held": "1 J", "deep": "1e6 J"}});
        rates_of(&book, &node, "turns_over", &[("E.held", held)])
    };
    let near = |got: Vec<f64>, want: [f64; 2]| {
        assert_eq!(got.len(), 2);
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() < 1e-6, "{got:?} is not {want:?}");
        }
    };
    near(at("3 W", "0 W", 0.01), [1.5, 0.0]);
    // It needs only 2 of its 3 W from the store: 1/2 x 3 / 2.
    near(at("3 W", "1 W", 0.01), [2.25, 0.75]);
    near(at("3 W", "2.9 W", 0.01), [3.0, 2.9]);
    near(at("3 W", "3 W", 0.0), [3.0, 3.0]);
    near(at("3 W", "4 W", 0.0), [3.0, 4.0]);
    // One that needs something gets nothing from an empty store.
    near(at("3 W", "1 W", 0.0), [0.0, 0.0]);
}

/// Two bodies of 1 kg with a spring of 2 N/m that starts slack, with nothing in its store. One moves with 1 m/s.
#[test]
fn a_spring_that_starts_slack_is_filled_by_the_push_that_brakes() {
    let book = json!({
        "world": {"T_air": "300 K"},
        "motions": {"x": {"speed": "vx", "inertia": "m"}},
        "words": {
            "x": ["m", "place"], "vx": ["m s^-1", "speed"], "wound": ["J", "energy in the spring"],
            "stiff": ["kg s^-2", "force for each metre"]
        },
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [{"id": "springs", "on": ["a", "b"], "let": {"S": "l.stiff*(b.x-a.x)"}, "do": [
            {"push": "S", "along": "x", "of": "a", "by": "a.wound"},
            {"push": "-S", "along": "x", "of": "b", "by": "a.wound"}
        ]}]
    });
    let body = |v: &str| json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0 m", "vx": v}});
    let mut a = body("0 m s^-1");
    a["energy"] = json!({"wound": "0 J"});
    let link = json!({"a": "a", "b": "b", "par": {"stiff": "2 kg s^-2"}});
    let thing = json!({"nodes": {"a": a, "b": body("1 m s^-1")}, "links": [link]});
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &json!({"t": thing}).to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let book = Arc::new(c.book.unwrap());
    for (tol, off) in [(World::TOLERANCE, 5e-3), (0.001, 5e-4)] {
        let mut w = World::new(book.clone(), tol).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        for ms in [500, 1000] {
            w.run_to(ms).unwrap();
            // Beside their common 0.5 m/s they swing with sqrt(2 x 2 N/m / 1 kg) = 2 in a second.
            let turned = 2.0 * seconds(ms);
            let v = 0.5 * (1.0 - math::cos(turned));
            let wound = 0.25 * math::powi(math::sin(turned), 2);
            let of = |node: &str, word: &str| w.get(node, word).unwrap().unwrap().value;
            for (got, want) in [
                (of("t.a", "vx"), v),
                (of("t.b", "vx"), 1.0 - v),
                (of("t.a", "wound"), wound),
            ] {
                assert!(
                    (got - want).abs() < off,
                    "{ms} ms at {tol}: {got} not {want}"
                );
            }
        }
        assert!(w.books().unwrap().is_zero());
        assert_eq!(told(&w), Vec::<String>::new());
    }
}

#[test]
fn a_ramp_does_not_become_a_jump_beside_0() {
    // The scale of both states is 1e-3, so the ramp is at least 1e-7 wide for each.
    let part = |when: &str, x: f64, y: f64| {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {"x": ["1", "a number"], "y": ["1", "another number"], "rose": ["1", "what is changed"]},
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [
                {"id": "adds", "on": ["a"], "when": when, "do": [{"state": "a.rose", "by": "1 s^-1"}]},
                // Only what a running row changes needs a width.
                {"id": "stirs", "on": ["a"], "do": [
                    {"state": "a.x", "by": "1 s^-1"}, {"state": "a.y", "by": "1 s^-1"}
                ]}
            ]
        });
        let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0", "y": "0", "rose": "0"}});
        rates_of(&book, &node, "adds", &[("x", x), ("y", y)])[0]
    };
    for (when, x, y, want) in [
        ("a.x>0", 0.0, 0.0, 0.0),
        ("a.x>0", 2.5e-8, 0.0, 0.25),
        ("a.x>0", 1e-6, 0.0, 1.0),
        ("a.x<0", -2.5e-8, 0.0, 0.25),
        ("a.x>a.y", 5e-8, 0.0, 0.25),
        // The half that holds more counts.
        ("a.x>0 or a.y>0", 2.5e-8, 7.5e-8, 0.75),
        ("a.x>0 and a.y>0", 2.5e-8, 7.5e-8, 0.25),
        // Far from 0 it is a thousandth of the size of both sides, as ever.
        ("a.x>1", 1.001, 0.0, 0.001 / 0.002001),
        // This one switches.
        ("a.x>=0", 0.0, 0.0, 1.0),
    ] {
        let got = part(when, x, y);
        assert!(
            (got - want).abs() < 1e-6,
            "{when} at {x}, {y}: {got} not {want}"
        );
    }
}

#[test]
fn a_small_threshold_does_not_hold_a_row_back() {
    // The scale of the store is 1 J and that of what is heard 1, a million times these thresholds.
    let part = |when: &str, word: &str, x: f64| {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "held": ["J", "what is stored"], "deep": ["J", "what is stored elsewhere"],
                "rose": ["1", "what is changed"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v"}}},
            "laws": [
                {"id": "adds", "on": ["a"], "when": when, "do": [{"state": "a.rose", "by": "1 s^-1"}]},
                {"id": "drains", "on": ["a"], "do": [{"energy": "1 W", "from": "a.held", "to": "a.deep"}]}
            ]
        });
        let node = json!({
            "stuff": {"k1": "1 kg"}, "energy": {"held": "0 J", "deep": "0 J"}, "state": {"rose": "0"}
        });
        rates_of(&book, &node, "adds", &[(word, x)])[0]
    };
    let (heard, held) = ("gets.hum.near", "E.held");
    for (when, word, x, want) in [
        ("a.gets.hum.near>1e-6", heard, 5e-6, 1.0),
        // It only jumps when something arrives, so beside 0 it needs no width either.
        ("a.gets.hum.near>0", heard, 1e-9, 1.0),
        ("a.gets.hum.near>1e-6", heard, 1.001e-6, 0.001 / 0.002001),
        ("a.held>1e-6 J", held, 1e-5, 1.0),
        ("1e-6 J<a.held", held, 1e-5, 1.0),
        ("a.held<1e-6 J", held, 5e-7, 1.0),
        // The band is a tenth of the threshold wide.
        ("a.held>1e-6 J", held, 1.025e-6, 0.25),
        ("a.held<1e-6 J", held, 0.975e-6, 0.25),
        // It is the number that is compared with, whatever stands on the other side.
        ("a.held/a.m>1e-6 J kg^-1", held, 1e-5, 1.0),
        // Beside 0 it is 1e-4 of the scale of the store.
        ("a.held>0 J", held, 2.5e-5, 0.25),
    ] {
        let got = part(when, word, x);
        assert!((got - want).abs() < 1e-6, "{when} at {x}: {got} not {want}");
    }
}

/// 100 t lose 20 kW and freeze a little below 273.15 K. The first grain of ice makes the other half of the condition true.
#[test]
fn a_row_with_two_ways_to_hold_freezes_at_once_whichever_stands_first() {
    for when in ["a.T<r.T_f or a.kg.k2>0 kg", "a.kg.k2>0 kg or a.T<r.T_f"] {
        let book = json!({
            "world": {"T_air": "300 K"},
            "kinds": {
                "k1": {"of": {"e": 1}, "c_p": "4000 J kg^-1 K^-1"},
                "k2": {"of": {"e": 1}, "h": "-3.34e5 J kg^-1", "c_p": "4000 J kg^-1 K^-1"}
            },
            "reactions": [{
                "id": "r1", "by": ["freezes"], "turn": {"k1": -1, "k2": 1}, "reverse": true,
                "num": {"T_f": "273.15 K", "film": "5e5 W K^-1"}
            }],
            "laws": [
                {"id": "freezes", "on": ["a", "r"], "when": when, "do": [{"turn": "r.film*(r.T_f-a.T)/q"}]},
                {"id": "cools", "on": ["a"], "outside": "for the test", "makes_work": "for the test", "do": [
                    {"energy": "20000 W", "from": "a", "to": "w"}
                ]}
            ]
        });
        for start in ["273.2 K", "273.149 K", "273.1 K"] {
            let mut s = Sources::default();
            s.add("book", &book.to_string()).unwrap();
            let node = json!({"T": start, "stuff": {"k1": "100000 kg"}});
            let things = json!({"t": {"nodes": {"a": node}}});
            s.add("things", &things.to_string()).unwrap();
            let c = check(&s, false);
            assert!(c.ok(), "{:?}", c.first_fault());
            let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
            w.place("t", &c.things["t"]).unwrap();
            let first = get(&w, "T");
            w.run_to(10_000_000).unwrap();
            // 20 kW go through the film at 0.04 K. What was lost comes out of the ice but for what cooled the whole.
            let last = 273.15 - 0.04;
            let ice = (2e8 - 4e8 * (first - last)) / 3.34e5;
            let (t, got) = (get(&w, "T"), get(&w, "kg.k2"));
            assert!((t - last).abs() < 0.02, "{when} from {start}: {t} K");
            assert!(
                (got - ice).abs() < 25.0,
                "{when} from {start}: {got} kg not {ice}"
            );
            assert_eq!(told(&w), Vec::<String>::new());
        }
    }
}

/// If the sides were asked for again beside the threshold, the slope there would be a jump over nearly nothing, and x would stand still.
#[test]
fn a_store_that_falls_slowly_through_the_threshold_of_an_if_goes_on() {
    let law = json!({"id": "falls", "on": ["a"], "do": [
        {"state": "a.x", "by": "-if(a.x>1, 0.001 s^-1, 0.0001 s^-1)"}
    ]});
    let until = 9_937_100;
    for tol in [World::TOLERANCE, 0.001] {
        for x in [1.9371, 1.5, 1.2345, 1.0] {
            let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": x.to_string()}});
            let w = world(law.clone(), node, tol, until);
            // 0.001 in a second down to 1, then a tenth of that.
            let slow = seconds(until) - (x - 1.0) / 0.001;
            let (got, want) = (get(&w, "x"), 1.0 - 0.0001 * slow);
            // A change so near the end of a step that it costs less than a state may be off (its scale is 1e-3) may be passed over;
            // one that is not is placed to the ms.
            let off = tol * (1e-3 + 1e-3 * x) + 0.001 * 0.001;
            assert!((got - want).abs() <= off, "{x} at {tol}: {got} not {want}");
            assert!(w.work().0 < 60, "{x} at {tol}: {} steps", w.work().0);
            assert_eq!(told(&w), Vec::<String>::new());
        }
    }
}

#[test]
fn a_reaction_that_would_run_backwards_is_a_gap_and_nothing_turns() {
    let laws = json!([{"id": "turns", "on": ["a", "r"], "do": [{"turn": "-1e-9 kg s^-1"}]}]);
    let node = json!({"stuff": {"k1": "1 kg", "k2": "1 kg"}});
    let w = ran(laws, node, World::TOLERANCE, 10_000);
    let want = "turns@t.a:r1 backwards: would run its reaction backwards";
    assert_eq!(told(&w), [want]);
    assert_eq!((get(&w, "kg.k1"), get(&w, "kg.k2")), (1.0, 1.0));
}

#[test]
fn an_event_that_would_pass_the_most_of_a_state_does_nothing() {
    let jumps = |by: &str| {
        let law = json!({"id": "jumps", "on": ["a"], "event": true, "when": "a.x<1.5", "do": [
            {"state": "a.x", "by": by}, {"state": "a.y", "by": "1"}
        ]});
        let x = json!({"value": "0", "max": 2});
        let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": x, "y": "0"}});
        world(law, node, World::TOLERANCE, 10_000)
    };
    let w = jumps("3");
    assert_eq!(
        told(&w),
        ["jumps@t.a not done: not done: t.a.x would be 3, above its max 2"]
    );
    assert_eq!((get(&w, "x"), get(&w, "y")), (0.0, 0.0));
    assert_eq!(done(&w), [false]);
    // Just as much as fits.
    let w = jumps("2");
    assert_eq!(told(&w), Vec::<String>::new());
    assert_eq!((get(&w, "x"), get(&w, "y")), (2.0, 1.0));
    assert_eq!(done(&w), [true]);
}

#[test]
fn a_rate_that_cannot_be_computed_is_a_gap_and_changes_nothing() {
    let law = json!({"id": "adds", "on": ["a"], "do": [{"state": "a.x", "by": "1 s^-1/a.x"}]});
    let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0"}});
    let w = world(law, node, World::TOLERANCE, 10_000);
    let want = "adds@t.a math: cannot be computed: a division by zero";
    assert_eq!(told(&w), [want]);
    assert_eq!(get(&w, "x"), 0.0);
}

#[test]
fn an_event_that_reads_the_temperature_of_something_empty_is_not_done() {
    let law = json!({"id": "adds", "on": ["a"], "event": true, "do": [{"state": "a.x", "by": "a.T/1 K"}]});
    let node = json!({"stuff": {"k1": "0 kg"}, "state": {"x": "0"}});
    let w = world(law, node, World::TOLERANCE, 10_000);
    let want = "adds@t.a not done: not done: it reads the temperature of something empty";
    assert_eq!(told(&w), [want]);
    assert_eq!((get(&w, "x"), done(&w)), (0.0, vec![false]));
}

/// The rate itself has a value, but twice as much is more than an f64 holds, so no step has an answer, however short.
#[test]
fn what_cannot_be_stepped_stands_still_and_says_so() {
    let law =
        json!({"id": "bursts", "on": ["a"], "do": [{"state": "a.x", "by": "1e308 s^-1"}]});
    let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0"}});
    let w = world(law, node, World::TOLERANCE, 3);
    assert_eq!(told(&w), ["t.a stuck: cannot be stepped"]);
    assert_eq!((w.now_ms(), get(&w, "x")), (3, 0.0));
}

#[test]
fn a_condition_that_cannot_be_computed_is_a_gap() {
    let gap = |why: &str| vec![format!("adds@t.a math: cannot be computed: {why}")];
    let by_zero = "a division by zero";
    assert_eq!(after("1/a.x>0.5", "0"), (gap(by_zero), 0.0));
    assert_eq!(after("sqrt(a.x)>0.5", "-1"), (gap("sqrt"), 0.0));
    // The same condition where it has a value.
    assert_eq!(after("1/a.x>0.5", "4"), (vec![], 0.0));
    assert_eq!(after("1/a.x>0.5", "1"), (vec![], 1.0));
    // The other side decides, so the law acts and nothing is missing.
    assert_eq!(after("1/a.x>0.5 or a.x<1", "0"), (vec![], 1.0));
}

#[test]
fn an_if_without_a_value_is_a_gap_only_while_the_law_acts() {
    let after = |when: &str| {
        let law = json!({"id": "adds", "on": ["a"], "when": when, "do": [
            {"state": "a.y", "by": "if(1/a.x>0.5, 1 s^-1, 2 s^-1)"}
        ]});
        let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0", "y": "0"}});
        let w = world(law, node, World::TOLERANCE, 10_000);
        (told(&w), get(&w, "y"))
    };
    let gap = "adds@t.a math: cannot be computed: a division by zero".to_string();
    assert_eq!(after("a.x>1"), (vec![], 0.0));
    assert_eq!(after("a.x<1"), (vec![gap.clone()], 0.0));
    // The condition itself has none.
    assert_eq!(after("1/a.x>1"), (vec![gap], 0.0));
}

#[test]
fn the_temperature_of_something_empty_is_no_gap_but_hides_none() {
    assert_eq!(after("a.T>1 K", "0"), (vec![], 0.0));
    let (told, y) = after("a.T>1 K and 1/a.x>0.5", "0");
    assert_eq!((told.len(), y), (1, 0.0), "{told:?}");
}
