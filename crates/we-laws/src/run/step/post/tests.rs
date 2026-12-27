use super::super::super::place::Pace;
use super::super::super::T0;
use super::super::advance;
use super::super::eval::temperature;
use super::*;
use crate::{check, Quantity, Sources, World};
use serde_json::{json, Value};
use std::sync::Arc;

/// A world with these things, under their own names.
fn world(laws: Value, things: &Value) -> World {
    reacting(laws, json!([]), things)
}

fn reacting(laws: Value, reactions: Value, things: &Value) -> World {
    let book = json!({
        "world": {"T_air": "300 K", "c": "299792458 m s^-1"},
        "cycles": {"round": "40 s"},
        "words": {
            "held": ["J", "what is stored"],
            "drain": ["W", "what is drawn in"],
            "pump": ["kg s^-1", "what is pumped"],
            "lead": ["W K^-1", "heat that passes for each degree"],
            "mark": ["1", "for the tests"],
            "x": ["1", "a number"],
            "p": ["m", "a place"],
            "u": ["m s^-1", "its speed"]
        },
        "motions": {"p": {"speed": "u", "inertia": "m"}},
        // Only the first one can have a temperature.
        "kinds": {
            "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "k2": {"of": {"e": 1}, "h": "1e4 J kg^-1"},
            "k3": {"of": {"e": 1}},
            "k4": {"of": {"e": 1}}
        },
        "carriers": {"rays": {"sends": {"P": "W"}, "speed": "w.c", "carries": "energy"}},
        "reactions": reactions,
        "laws": laws
    });
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    for (id, thing) in &c.things {
        w.place(id, thing).unwrap();
    }
    w
}

fn get(w: &World, node: &str, word: &str) -> f64 {
    w.get(node, word).unwrap().unwrap().value
}

fn gaps(w: &World) -> Vec<&str> {
    w.gaps().map(|g| g.note.text.as_str()).collect()
}

/// 301 J leave the heat of `a` at once, after `given` was added to it.
fn grabbed(to: &str, stuff: Value, given: Option<&str>) -> World {
    let act = if to == "rays" {
        json!({"send": "rays", "with": {"P": "0 W"}, "energy": "lot", "from": "a"})
    } else {
        json!({"energy": "lot", "from": "a", "to": to})
    };
    let laws = json!([{
        "id": "grabs", "on": ["a"], "event": true, "makes_work": "for the test", "num": {"lot": "301 J"},
        "do": [act]
    }]);
    let node = json!({"stuff": stuff, "energy": {"held": "0 J"}});
    let mut w = world(laws, &json!({"t": {"nodes": {"a": node}}}));
    if let Some(given) = given {
        let given = Quantity::parse(&w.book().units, given).unwrap();
        w.give("t.a", "H", &given).unwrap();
    }
    w.run_to(10_000).unwrap();
    assert!(w.books().unwrap().is_zero());
    assert_eq!(w.events().len(), 1);
    w
}

#[test]
fn an_event_takes_no_heat_that_a_node_without_a_temperature_does_not_have() {
    // Nothing at all, stuff whose H is all its own energy content, and stuff that could hold heat but has run out.
    for stuff in [json!({}), json!({"k2": "1 kg"}), json!({"k1": "0 kg"})] {
        for to in ["a.held", "rays"] {
            let w = grabbed(to, stuff.clone(), None);
            assert!(!w.events()[0].done, "{stuff} {to}");
            assert_eq!(gaps(&w), ["not done: too little of t.a.H"]);
            assert_eq!(get(&w, "t.a", "heat"), 0.0);
            assert_eq!(get(&w, "t.a", "held"), 0.0);
        }
    }
}

/// 2 kg are braked at once into `held`, and the same event sends `lot` from there into heat.
fn braked(speed: f64, held: &str, lot: &str) -> World {
    let laws = json!([{
        "id": "brakes", "on": ["a"], "event": true, "do": [
            {"push": "-a.m*a.u", "along": "p", "to": "a.held"},
            {"energy": lot, "from": "a.held", "to": "a"}
        ]
    }]);
    let node = json!({
        "stuff": {"k1": "2 kg"}, "energy": {"held": held}, "state": {"u": format!("{speed} m s^-1")}
    });
    let mut w = world(laws, &json!({"t": {"nodes": {"a": node}}}));
    w.run_to(1000).unwrap();
    assert!(w.books().unwrap().is_zero());
    assert_eq!(w.events().len(), 1);
    w
}

#[test]
fn an_event_spends_what_its_own_push_brings() {
    // All of it, whatever the rounding, out of a store that was empty.
    for speed in [3.0, 0.7, -1.1, 12.345, 333.3] {
        let w = braked(speed, "0 J", "0.5*a.m*a.u^2");
        assert!(w.events()[0].done, "{speed}: {:?}", gaps(&w));
        assert!(gaps(&w).is_empty(), "{speed}: {:?}", gaps(&w));
        assert!(get(&w, "t.a", "u").abs() < 1e-9 * speed.abs(), "{speed}");
        let left = get(&w, "t.a", "held");
        assert!(
            (0.0..1e-9 * speed * speed).contains(&left),
            "{speed}: {left}"
        );
    }
    // 9 J come in; what was there before may go too.
    let w = braked(3.0, "1 J", "0.5*a.m*a.u^2*(19/18)");
    assert!(w.events()[0].done, "{:?}", gaps(&w));
    assert!((get(&w, "t.a", "held") - 0.5).abs() < 1e-9);
}

#[test]
fn an_event_spends_no_more_than_its_own_push_brings() {
    let w = braked(3.0, "0 J", "0.5*a.m*a.u^2*(19/18)");
    assert!(!w.events()[0].done);
    assert_eq!(gaps(&w), ["not done: too little of t.a.E.held"]);
    assert_eq!(get(&w, "t.a", "u"), 3.0);
    assert_eq!(get(&w, "t.a", "held"), 0.0);
}

#[test]
fn an_event_may_take_the_heat_that_was_left_in_such_a_node() {
    for to in ["a.held", "rays"] {
        for (given, left) in [("301 J", 0.0), ("500 J", 199.0)] {
            let w = grabbed(to, json!({"k2": "1 kg"}), Some(given));
            assert!(w.events()[0].done, "{given} {to}");
            assert!(gaps(&w).is_empty());
            assert!((get(&w, "t.a", "heat") - left).abs() < 1e-9);
        }
    }
    assert!(!grabbed("rays", json!({"k2": "1 kg"}), Some("300 J")).events()[0].done);
}

#[test]
fn an_event_may_move_stuff_without_a_temperature() {
    let laws = json!([{
        "id": "tips", "on": ["a", "b"], "event": true, "when": "l.x>0.5", "num": {"lot": "1 kg"},
        "do": [{"move": "lot", "of": "k2", "from": "a", "to": "b"}]
    }]);
    let link = json!({"a": "a", "b": "b", "par": {"x": "1"}});
    let thing = json!({"nodes": {"a": {"stuff": {"k2": "1 kg"}}, "b": {}}, "links": [link]});
    let mut w = world(laws, &json!({ "t": thing }));
    w.run_to(1000).unwrap();
    assert!(w.events()[0].done, "{:?}", gaps(&w));
    assert_eq!(get(&w, "t.b", "kg.k2"), 1.0);
    assert_eq!(get(&w, "t.a", "heat"), 0.0);
    assert_eq!(get(&w, "t.b", "heat"), 0.0);
}

#[test]
fn an_event_changes_a_state_by_the_whole_amount() {
    let laws = json!([{
        "id": "tips", "on": ["a", "b"], "event": true, "when": "l.x>0.5 and a.age>1 s",
        "do": [{"move": "a.kg.k3", "of": "k3", "from": "a", "to": "b"}, {"state": "a.mark", "by": "1"}]
    }]);
    let link = json!({"a": "a", "b": "b", "par": {"x": "1"}});
    let a = json!({"stuff": {"k3": "1 kg"}, "state": {"mark": "0"}});
    let mut w = world(
        laws,
        &json!({"t": {"nodes": {"a": a, "b": {}}, "links": [link]}}),
    );
    // Now the nearest f64 is a few grains more than there is, and the move is cut by them.
    let more = Quantity::parse(&w.book().units, "1.665e-16 kg").unwrap();
    w.give("t.a", "k3", &more).unwrap();
    assert_eq!(get(&w, "t.a", "kg.k3"), 1.0 + f64::EPSILON);
    w.run_to(2000).unwrap();
    assert!(w.events()[0].done, "{:?}", gaps(&w));
    assert_eq!(get(&w, "t.a", "kg.k3"), 0.0);
    assert_eq!(get(&w, "t.a", "mark"), 1.0);
    assert!(w.books().unwrap().is_zero());
}

#[test]
fn a_push_with_an_empty_store_brings_to_rest_whatever_the_rounding() {
    let laws = json!([{"id": "pulls", "on": ["a", "b"], "num": {"force": "100 N"}, "do": [
        {"push": "force", "along": "p", "by": "a.held", "against": "b"}
    ]}]);
    let mut out_of_heat = 0;
    for i in 0..100 {
        let v = 3.0 + 0.0371 * f64::from(i);
        let a = json!({
            "stuff": {"k1": "100 kg"}, "energy": {"held": "0 J"}, "state": {"u": format!("{v} m s^-1")}
        });
        let b =
            json!({"stuff": {"k1": "300 kg"}, "state": {"u": format!("{} m s^-1", v + 2e-8)}});
        let thing = json!({"nodes": {"a": a, "b": b}, "links": [{"a": "a", "b": "b"}]});
        let w = world(laws.clone(), &json!({ "t": thing }));
        let ctx = w.ctx();
        let isl = w.binding.islands.get(0).unwrap();
        let start: Vec<f64> = isl.slots.iter().map(|s| w.stores.value(*s)).collect();
        // 1 ms of the push; it brakes for a tiny part of that and would then drive.
        let amount = |what: &What| match what {
            What::Push { .. } => 1e-3,
            What::Follow { .. } => -1e-3 / 3.0,
            _ => 0.0,
        };
        let flows = isl.laws.iter().map(|l| &w.binding.law(*l).unwrap().flows);
        let amounts: Vec<Vec<f64>> = flows
            .map(|flows| flows.iter().map(|f| amount(&f.what)).collect())
            .collect();
        let running = Manner::Running { length_s: 0.001 };
        let p = post(&ctx, 0, &isl.laws, &amounts, &start, running).unwrap();

        let at = |name: &str| level(&ctx, &p.values, w.stores.find(name).unwrap());
        assert_eq!(at("t.a.u"), at("t.b.u"), "{v}");
        assert!((at("t.a.u") - v).abs() < 2e-8, "{v}");
        // No more than the rounding of some 1e3 J.
        assert!((0.0..1e-10).contains(&at("t.a.E.held")), "{v}");
        // What the stores get is what motion has lost, to the grain.
        let mut sum = Grains::ZERO;
        for m in &isl.movers {
            let kg = if m.node == "t.a" { 100.0 } else { 300.0 };
            let energy = |values: &[f64]| m.energy(kg, level(&ctx, values, m.speed)).unwrap();
            sum = sum.plus(energy(&p.values)).unwrap();
            sum = sum.minus(energy(&start)).unwrap();
        }
        for (s, x) in &p.moved {
            sum = sum.plus(*x).unwrap();
            let is_heat = isl.movers.iter().any(|m| m.heat == *s);
            out_of_heat += u32::from(is_heat && x.is_negative());
        }
        assert!(sum.is_zero(), "{v}: {sum} grains too many");
    }
    assert!(out_of_heat > 0);
}

/// The amounts are those of one stage: the heat of meeting is 8 W at the start and would be -8 W with the speed that `b` gets.
#[test]
fn heat_of_meeting_below_0_does_not_keep_an_empty_node_empty() {
    let laws = json!([
        {"id": "pumps", "on": ["a", "b"], "do": [{"move": "l.pump", "of": "k1", "from": "a", "to": "b"}]}
    ]);
    let a = json!({"stuff": {"k1": "100 kg"}, "T": "300 K", "state": {"u": "4 m s^-1"}});
    let b = json!({"stuff": {"k1": "0 kg"}, "state": {"u": "0 m s^-1"}});
    let link = json!({"a": "a", "b": "b", "par": {"pump": "1 kg s^-1"}});
    let w = world(
        laws,
        &json!({"t": {"nodes": {"a": a, "b": b}, "links": [link]}}),
    );
    let ctx = w.ctx();
    let isl = w.binding.islands.get(0).unwrap();
    let start: Vec<f64> = isl.slots.iter().map(|s| w.stores.value(*s)).collect();
    let into_b = w.stores.find("t.b.H").unwrap();
    let mut below = 0;
    let mut amount = |what: &What| match what {
        What::Pair { grain, .. } if *grain == Grain::Mass => 1e-3,
        What::Pair { .. } => 300.0 - T0,
        What::Work { store, .. } if *store == into_b => {
            below += 1;
            -8e-3
        }
        _ => 0.0,
    };
    let flows = &w.binding.law(isl.laws[0]).unwrap().flows;
    let amounts = [flows.iter().map(|f| amount(&f.what)).collect::<Vec<f64>>()];
    assert_eq!(below, 1);
    for manner in [Manner::Running { length_s: 0.001 }, ROUGH] {
        let p = post(&ctx, 0, &isl.laws, &amounts, &start, manner).unwrap();
        let at = |name: &str| level(&ctx, &p.values, w.stores.find(name).unwrap());
        assert!((at("t.b.kg.k1") - 1e-3).abs() < 1e-12, "{manner:?}");
        assert!((at("t.b.u") - 4.0).abs() < 1e-9, "{manner:?}");
        let warm = isl.warmth.iter().find(|n| n.node == "t.b").unwrap();
        let t = temperature(&ctx, &p.values, warm).unwrap();
        assert!((t - 300.0).abs() < 1e-3, "{manner:?}: {t}");
        assert!(!p.ran_dry && p.short.is_empty() && p.gaps.is_empty());
    }
}

/// A tank `a` that is pumped into `b`, and heat passes between them.
fn tank(a: Value, b: Value, lead: &str) -> World {
    let laws = json!([
        {"id": "leaks", "on": ["a", "b"], "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]},
        {"id": "pumps", "on": ["a", "b"], "do": [{"move": "l.pump", "of": "k1", "from": "a", "to": "b"}]}
    ]);
    let link = json!({"a": "a", "b": "b", "par": {"pump": "0.1 kg s^-1", "lead": lead}});
    world(
        laws,
        &json!({"t": {"nodes": {"a": a, "b": b}, "links": [link]}}),
    )
}

const ROUGH: Manner = Manner::Rough { length_s: 0.001 };

#[test]
fn a_rough_step_leaves_no_node_at_0_k() {
    let full = |t: &str| json!({"stuff": {"k1": "1 kg"}, "T": t});
    let w = tank(full("400 K"), full("300 K"), "1 W K^-1");
    let ctx = w.ctx();
    let isl = w.binding.islands.get(0).unwrap();
    let start: Vec<f64> = isl.slots.iter().map(|s| w.stores.value(*s)).collect();
    let a = isl.warmth.iter().find(|n| n.node == "t.a").unwrap();
    // Half a kg goes with its heat, and so many J pass.
    let left = |joules: f64, manner: Manner| {
        let amounts = [vec![joules], vec![0.5, 500.0 * (400.0 - T0)]];
        let p = post(&ctx, 0, &isl.laws, &amounts, &start, manner).unwrap();
        let kg = level(&ctx, &p.values, a.kinds[0].0);
        (kg, temperature(&ctx, &p.values, a).unwrap())
    };
    // Only half of the heat passes, because half of the tank stays: 200 kJ less 5 kJ in 500 J/K.
    let (kg, t) = left(1e4, ROUGH);
    assert!(
        (kg - 0.5).abs() < 1e-12 && (t - 390.0).abs() < 1e-6,
        "{kg} {t}"
    );
    // 200 kJ go with the stuff and 500 kJ would pass, but 400 kJ are there: 4/7 of both.
    let (kg, t) = left(1e6, ROUGH);
    assert!((kg - (1.0 - 2.0 / 7.0)).abs() < 1e-6, "{kg}");
    assert!(t > 0.0 && t < 1e-3, "{t}");
    // The plain way sees only the heat that passes.
    assert!(left(1e6, Manner::Running { length_s: 0.001 }).1 < 0.0);
}

#[test]
fn a_tank_that_empties_in_a_few_ms_does_not_get_stuck() {
    for b in ["100 K", "350 K", "900 K"] {
        for lead in ["1 W K^-1", "20 W K^-1", "300 W K^-1"] {
            let full = |kg: &str, t: &str| json!({"stuff": {"k1": kg}, "T": t});
            let mut w = tank(full("1 kg", "300 K"), full("5 kg", b), lead);
            let lots = ["1e-5 kg", "1e-4 kg", "3e-4 kg", "1e-3 kg", "2e-3 kg"];
            for (minutes, lot) in (1..).zip(lots) {
                w.run_to(60_000 * minutes).unwrap();
                let lot = Quantity::parse(&w.book().units, lot).unwrap();
                w.give("t.a", "k1", &lot).unwrap();
            }
            w.run_to(400_000).unwrap();
            assert!(gaps(&w).is_empty(), "{b} {lead}: {:?}", gaps(&w));
            assert_eq!(get(&w, "t.a", "kg.k1"), 0.0, "{b} {lead}");
            assert_eq!(get(&w, "t.a", "heat"), 0.0, "{b} {lead}");
            assert!(w.books().unwrap().is_zero());
        }
    }
}

#[test]
fn only_what_is_whole_counts_as_whole() {
    for x in [1e-10, -1e-10, 0.999_999_999_9, 1.0 + f64::EPSILON, 0.5] {
        assert_eq!(whole(x, 1.0), None, "{x}");
    }
    assert_eq!(whole(-3.0, 1.0), Some(-3));
    // 0.07*100 is 7.000000000000001 in f64.
    assert_eq!(whole(0.07, 100.0), Some(7));
    assert_eq!(whole(-0.29, 100.0), Some(-29));
    for x in [1e-10, 1e-16, 0.070_000_000_01] {
        for factor in FACTORS {
            assert_eq!(whole(x, factor), None, "{x} {factor}");
        }
    }
}

/// 1000 kg turn at once in a node with 2000 kg of k1 and 1 kg of k4.
fn turned(turn: Value) -> World {
    let laws = json!([{
        "id": "turns", "on": ["a", "r"], "event": true, "num": {"lot": "1000 kg"}, "do": [{"turn": "lot"}]
    }]);
    let reactions = json!([{"id": "r1", "by": ["turns"], "turn": turn}]);
    let node = json!({"stuff": {"k1": "2000 kg", "k3": "0 kg", "k4": "1 kg"}});
    let mut w = reacting(laws, reactions, &json!({"t": {"nodes": {"a": node}}}));
    w.run_to(1000).unwrap();
    assert!(w.events()[0].done, "{:?}", gaps(&w));
    assert!(w.books().unwrap().is_zero());
    // The rest of the mass may have gone here.
    assert!((get(&w, "t.a", "kg.k1") - 1000.0).abs() < 1e-11);
    w
}

#[test]
fn a_trace_in_a_reaction_is_made_and_used_up() {
    for (turn, k3, k4) in [
        (
            json!({"k1": -1, "k3": 0.999_999_999_9, "k4": 1e-10}),
            999.999_999_9,
            1e-7,
        ),
        (
            json!({"k1": -1, "k3": 1.000_000_000_1, "k4": -1e-10}),
            1_000.000_000_1,
            -1e-7,
        ),
    ] {
        let w = turned(turn);
        let (made, trace) = (get(&w, "t.a", "kg.k3"), get(&w, "t.a", "kg.k4") - 1.0);
        assert!((made - k3).abs() < 1e-11, "{made} not {k3}");
        assert!((trace - k4).abs() < 1e-14, "{trace} not {k4}");
    }
}

const ACCOUNT: &str = "~out.E.given/fills";

/// Two things that nothing joins, filled with 2e35 W each from one account. The clock that `v` reads keeps its steps at 20 s or
/// less; those of `u` grow.
fn two_on_one_account() -> World {
    let laws = json!([
        {"id": "fills", "on": ["a"], "outside": "for the test", "do": [{"energy": "a.drain", "from": "w", "to": "a.held"}]},
        {"id": "never", "on": ["a"], "event": true, "when": "w.round>a.x", "do": [{"state": "a.x", "by": "1"}]}
    ]);
    let node = json!({"energy": {"held": "0 J"}, "par": {"drain": "2e35 W"}});
    let mut slow = node.clone();
    slow["state"] = json!({"x": "2"});
    world(
        laws,
        &json!({"u": {"nodes": {"a": node}}, "v": {"nodes": {"a": slow}}}),
    )
}

#[test]
fn what_others_booked_does_not_change_a_step() {
    let mut w = two_on_one_account();
    let pace = Pace {
        step_ms: 100_000,
        ..w.pace(0).unwrap()
    };
    let step = |w: &World| advance(&w.ctx(), 0, pace, &w.memory, None).unwrap();
    let free = step(&w);
    assert_eq!(free.pace.at_ms, 100_000);
    // 2e37 J more do not fit.
    let account = w.stores.find(ACCOUNT).unwrap();
    let booked = Grains::from_amount(-1.7e38, Grain::Fine).unwrap();
    w.stores.levels.booked.insert(account, booked);
    assert_eq!(step(&w), free);
}

#[test]
fn a_full_account_stops_a_reopened_world_at_the_same_step() {
    let end = |mut w: World| {
        let e = w.run_to(2_000_000).unwrap_err();
        assert!(
            matches!(&e, LawsError::Ledger { store, .. } if store == ACCOUNT),
            "{e}"
        );
        assert!(w.books().unwrap().is_zero());
        (e, w.now_ms(), w.save().unwrap())
    };
    let through = end(two_on_one_account());
    for at_ms in [100_000, 300_000, 400_000] {
        let mut w = two_on_one_account();
        w.run_to(at_ms).unwrap();
        let again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
        assert_eq!(end(again), through, "opened at {at_ms} ms");
        assert_eq!(end(w), through, "sliced at {at_ms} ms");
    }
}
