//! The stepper: its method against closed solutions, stores that run dry, conditions, events and dates.
//!
//! The books are small and made here. What the numbers should be was worked out by hand; the same rows were run with the
//! prototype kernel.py too, which gives them within the same distances.
#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use serde_json::{json, Value};
use std::f64::consts::PI;
use std::sync::Arc;
use we_core::math;
use we_laws::expr::line::Val;
use we_laws::run::bind::Binding;
use we_laws::run::gauge::Reader;
use we_laws::run::place::{Pace, Places};
use we_laws::run::signal::Signals;
use we_laws::run::step::eval::{flags, Flags, Point};
use we_laws::run::step::locate::locate;
use we_laws::run::step::solve::{solve, Span};
use we_laws::run::step::stretch::Course;
use we_laws::run::step::{advance, Ahead, Ctx, Memory, Pulsed, BUDGET, DAY_MS};
use we_laws::run::store::{SlotId, Stores};
use we_laws::run::Ms;
use we_laws::{check, Book, Checked, Sources, World};

const TIGHT: f64 = 0.001;

fn checked(laws: Value, reactions: Value, thing: &Value) -> Checked {
    let book = json!({
        "world": {"T_air": "300 K", "c": "299792458 m s^-1", "g": "10 m s^-2"},
        "fields": ["height"],
        "motions": {"p": {"speed": "u", "inertia": "m"}, "ang": {"speed": "om", "inertia": "moi"}},
        "with_mass": [{"store": "height", "energy": "w.g*(a.z-b.z)"}],
        "cycles": {"round": "1000 s"},
        "words": {
            "x": ["1", "a number"],
            "y": ["1", "another number"],
            "up": ["s^-1", "how fast x rises"],
            "k": ["s^-1", "share that goes in a second"],
            "z": ["m", "height"],
            "v": ["m s^-1", "speed upward"],
            "fall": ["m s^-2", "how fast the speed falls"],
            "held": ["J", "what is stored"],
            "drain": ["W", "what is drawn out"],
            "cond": ["W K^-1", "heat that passes for each degree"],
            "pump": ["kg s^-1", "what is pumped"],
            "p": ["m", "a place on a way"],
            "u": ["m s^-1", "how fast it goes on it"],
            "pull": ["kg m s^-2", "a force"],
            "drag": ["kg s^-1", "force for each m/s"],
            "ang": ["1", "how far it has turned"],
            "om": ["s^-1", "how fast it turns"],
            "moi": ["kg m^2", "what resists turning"],
            "slim": ["kg m^2 s^-1", "how fast that gets less"]
        },
        "kinds": {
            "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "k2": {"of": {"e": 1}, "h": "-2e5 J kg^-1", "c_p": "1000 J kg^-1 K^-1"},
            "k3": {"of": {"e": 1}, "c_p": "500 J kg^-1 K^-1"},
            "k4": {"of": {"e": 1}, "h": "1e4 J kg^-1", "c_p": "2000 J kg^-1 K^-1"},
            "pair": {"unit": "coin", "kg": "2 kg", "of": {"coin": 2}},
            "single": {"unit": "coin", "kg": "1 kg", "of": {"coin": 1}}
        },
        "carriers": {
            "rays": {"sends": {"P": "W"}, "speed": "w.c", "carries": "energy"},
            "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}
        },
        "reactions": reactions,
        "laws": laws
    });
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &json!({ "t": thing }).to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    c
}

/// A world with the thing `t` in it.
fn reacting(laws: Value, reactions: Value, thing: &Value, tol: f64) -> World {
    let c = checked(laws, reactions, thing);
    let mut w = World::new(Arc::new(c.book.unwrap()), tol).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    w
}

fn world(laws: Value, thing: &Value, tol: f64) -> World {
    reacting(laws, json!([]), thing, tol)
}

/// A thing with the one node `a`.
fn one(node: Value) -> Value {
    json!({"nodes": {"a": node}})
}

fn get(w: &World, node: &str, word: &str) -> f64 {
    let q = w.get(&format!("t.{node}"), word).unwrap();
    q.unwrap_or_else(|| panic!("{node} {word} has no value"))
        .value
}

fn near(got: f64, want: f64, off: f64) {
    assert!((got - want).abs() <= off, "{got} is not {want} +- {off}");
}

fn dates(w: &World) -> Vec<Ms> {
    w.events().iter().map(|e| e.at_ms).collect()
}

fn gaps(w: &World) -> Vec<String> {
    let all = w.gaps();
    all.map(|g| format!("{} {}: {}", g.note.at, g.note.sort, g.note.text))
        .collect()
}

fn closes(w: &World) {
    let off = w.books().unwrap();
    assert!(off.is_zero(), "{off:?}");
}

/// What a step reads, without a world around it.
struct Scene {
    book: Book,
    stores: Stores,
    signals: Signals,
    binding: Binding,
}

impl Scene {
    fn new(laws: Value, thing: &Value) -> Scene {
        let c = checked(laws, json!([]), thing);
        let book = c.book.unwrap();
        let (mut places, mut stores) = (Places::default(), Stores::default());
        places
            .add(&book, &mut stores, "t", &c.things["t"], 0)
            .unwrap();
        let binding = Binding::make(&book, &mut places, &mut stores).unwrap();
        assert_eq!(binding.islands.len(), 1);
        Scene {
            book,
            stores,
            signals: Signals::default(),
            binding,
        }
    }
    fn ctx(&self) -> Ctx<'_> {
        Ctx {
            book: &self.book,
            binding: &self.binding,
            stores: &self.stores,
            signals: &self.signals,
            tol: World::TOLERANCE,
        }
    }
    fn slot(&self, name: &str) -> SlotId {
        self.stores.find(name).unwrap()
    }
    fn place(&self, name: &str) -> usize {
        let slot = self.slot(name);
        let slots = &self.binding.islands.get(0).unwrap().slots;
        slots.iter().position(|s| *s == slot).unwrap()
    }
    fn start(&self) -> Vec<f64> {
        let slots = &self.binding.islands.get(0).unwrap().slots;
        slots.iter().map(|s| self.stores.value(*s)).collect()
    }
    fn advance(&self, pace: Pace, limit: Option<Ms>) -> Ahead {
        let memory = vec![Memory::default(); self.binding.laws.len()];
        advance(&self.ctx(), 0, pace, &memory, limit).unwrap()
    }
}

fn pace(at_ms: Ms, step_ms: Ms) -> Pace {
    Pace {
        at_ms,
        step_ms,
        day: at_ms.div_euclid(DAY_MS),
        steps: 0,
    }
}

// ---- the method ----

#[test]
fn what_halves_in_100_s_is_an_eighth_after_300_s() {
    let laws = || json!([{"id": "fades", "on": ["a"], "do": [{"state": "a.x", "by": "-a.k*a.x"}]}]);
    let k = format!("{} s^-1", math::ln(2.0) / 100.0);
    let thing = one(json!({"state": {"x": "1"}, "par": {"k": k}}));
    for (tol, off) in [(World::TOLERANCE, 1e-4), (TIGHT, 1e-6)] {
        let mut w = world(laws(), &thing, tol);
        w.run_to(300_000).unwrap();
        near(get(&w, "a", "x"), 0.125, off);
    }
}

fn exchange() -> Value {
    json!([{"id": "passes", "on": ["a", "b"], "do": [{"energy": "l.cond*(a.T-b.T)", "from": "a", "to": "b"}]}])
}

fn two_bodies(cond: &str) -> Value {
    json!({
        "nodes": {"a": {"stuff": {"k1": "1 kg"}, "T": "400 K"}, "b": {"stuff": {"k1": "2 kg"}, "T": "300 K"}},
        "links": [{"a": "a", "b": "b", "par": {"cond": cond}}]
    })
}

#[test]
fn two_bodies_meet_as_the_closed_solution_says() {
    // The difference dies out with G (1/C1 + 1/C2) = 5 W/K (1/1000 + 1/2000) K/J.
    let left = 100.0 * math::exp(-5.0 * (1.0 / 1000.0 + 1.0 / 2000.0) * 200.0);
    let middle = 1000.0 / 3.0;
    for (tol, off) in [(World::TOLERANCE, 0.05), (TIGHT, 5e-4)] {
        let mut w = world(exchange(), &two_bodies("5 W K^-1"), tol);
        w.run_to(200_000).unwrap();
        near(get(&w, "a", "T"), middle + left * 2.0 / 3.0, off);
        near(get(&w, "b", "T"), middle - left / 3.0, off);
        closes(&w);
    }
}

#[test]
fn a_stiff_pair_takes_few_steps() {
    // It evens out in less than 1 ms.
    let mut w = world(exchange(), &two_bodies("1e6 W K^-1"), World::TOLERANCE);
    w.run_to(3_600_000).unwrap();
    near(get(&w, "a", "T"), 1000.0 / 3.0, 1e-3);
    near(get(&w, "b", "T"), 1000.0 / 3.0, 1e-3);
    assert!(w.work().0 < 100, "{} steps", w.work().0);
    closes(&w);
}

/// The value of `x` after `steps` equal steps that fill `until`.
fn in_equal_steps(scene: &Scene, until: Ms, steps: Ms) -> f64 {
    let ctx = scene.ctx();
    let mut values = scene.start();
    let x = scene.place("t.a.x");
    let length = until / steps;
    for i in 0..steps {
        let point = Point {
            ctx: &ctx,
            values: &values,
            at_ms: i * length,
        };
        let now = flags(&point, scene.binding.law(0).unwrap(), &mut Vec::new());
        let span = Span {
            start: &values,
            start_ms: i * length,
            length_ms: length,
            last: false,
            rough: false,
        };
        let trial = solve(&ctx, 0, &[(0, &now)], span, &mut 0).unwrap();
        assert!(trial.gaps.is_empty());
        values[x] += trial.amounts[0][0];
    }
    values[x]
}

#[test]
fn half_the_step_makes_a_quarter_of_the_error() {
    let cases = [
        // x' = -k x^2, a curved rate.
        ("-a.k*a.x*a.x", 0.5),
        // x' = k (t - x), a rate that reads the clock.
        ("a.k*(a.age/s1-a.x)", 101.0 * math::exp(-1.0)),
    ];
    for (rate, want) in cases {
        let laws = json!([{"id": "l", "on": ["a"], "num": {"s1": "1 s"}, "do": [{"state": "a.x", "by": rate}]}]);
        let scene = Scene::new(
            laws,
            &one(json!({"state": {"x": "1"}, "par": {"k": "0.01 s^-1"}})),
        );
        let off: Vec<f64> = [10, 20, 40]
            .iter()
            .map(|n| (in_equal_steps(&scene, 100_000, *n) - want).abs())
            .collect();
        for pair in off.windows(2) {
            let ratio = pair[0] / pair[1];
            assert!((3.5..4.5).contains(&ratio), "{rate}: {off:?}");
        }
    }
}

#[test]
fn a_cycle_is_followed_and_its_night_is_found() {
    let laws = json!([
        {"id": "sways", "on": ["a"], "do": [{"state": "a.x", "by": "a.up*sin(2*pi*w.round)"}]},
        {"id": "night", "on": ["a"], "event": true, "when": "sin(2*pi*w.round)<0", "do": [{"state": "a.y", "by": "1"}]}
    ]);
    let thing = one(json!({"state": {"x": "0", "y": "0"}, "par": {"up": "0.1 s^-1"}}));
    let mut w = world(laws, &thing, World::TOLERANCE);
    // Two whole rounds give nothing, the half one after them 100 / pi.
    w.run_to(2_500_000).unwrap();
    near(get(&w, "a", "x"), 100.0 / PI, 0.02);
    assert_eq!(dates(&w), [500_001, 1_500_001]);
    assert_eq!(get(&w, "a", "y"), 2.0);
}

// ---- never more than is there ----

fn pump() -> Value {
    json!([{"id": "pumps", "on": ["a", "b"], "do": [{"move": "l.pump", "of": "k1", "from": "a", "to": "b"}]}])
}

#[test]
fn a_tank_that_runs_dry_is_empty_to_the_last_grain() {
    let thing = json!({
        "nodes": {"a": {"stuff": {"k1": "5 kg"}, "T": "350 K"}, "b": {"stuff": {"k1": "1 kg"}}},
        "links": [{"a": "a", "b": "b", "par": {"pump": "0.1 kg s^-1"}}]
    });
    for tol in [World::TOLERANCE, TIGHT] {
        let mut w = world(pump(), &thing, tol);
        w.run_to(40_000).unwrap();
        near(get(&w, "a", "kg.k1"), 1.0, 1e-3);
        w.run_to(60_000).unwrap();
        assert_eq!(get(&w, "a", "kg.k1"), 0.0);
        assert_eq!(get(&w, "b", "kg.k1"), 6.0);
        // 5 kg at 350 K and 1 kg at 300 K.
        near(get(&w, "b", "T"), 300.0 + 250.0 / 6.0, 1e-6);
        assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
        closes(&w);
    }
}

#[test]
fn two_takers_share_what_is_there_as_they_ask_for_it() {
    let thing = json!({
        "nodes": {"a": {"stuff": {"k1": "5 kg"}, "T": "350 K"}, "b": {"stuff": {"k1": "1 kg"}}, "c": {}},
        "links": [
            {"a": "a", "b": "b", "par": {"pump": "0.3 kg s^-1"}},
            {"a": "a", "b": "c", "par": {"pump": "0.1 kg s^-1"}}
        ]
    });
    let mut w = world(pump(), &thing, World::TOLERANCE);
    w.run_to(60_000).unwrap();
    assert_eq!(get(&w, "a", "kg.k1"), 0.0);
    near(get(&w, "b", "kg.k1"), 1.0 + 5.0 * 0.75, 1e-9);
    near(get(&w, "c", "kg.k1"), 5.0 * 0.25, 1e-9);
    closes(&w);
}

#[test]
fn heat_can_be_taken_down_to_0_k_and_not_below() {
    // 1 J/K at 300 K, and 10 W are drawn out for 100 s.
    let laws = json!([{"id": "draws", "on": ["a"], "makes_work": "for the test", "do": [{"energy": "a.drain", "from": "a", "to": "a.held"}]}]);
    let thing = one(
        json!({"stuff": {"k1": "0.001 kg"}, "energy": {"held": "0 J"}, "par": {"drain": "10 W"}}),
    );
    let mut w = world(laws, &thing, World::TOLERANCE);
    for s in 1..=100 {
        w.run_to(s * 1000).unwrap();
        assert!(get(&w, "a", "T") > 0.0, "after {s} s");
    }
    assert!(get(&w, "a", "T") < 0.01);
    near(get(&w, "a", "held"), 300.0, 0.01);
    closes(&w);
}

#[test]
fn an_event_that_would_cool_below_0_k_does_nothing() {
    let laws = json!([{"id": "grabs", "on": ["a"], "event": true, "makes_work": "for the test", "num": {"lot": "301 J"}, "do": [
        {"energy": "lot", "from": "a", "to": "a.held"}
    ]}]);
    let thing = one(json!({"stuff": {"k1": "0.001 kg"}, "energy": {"held": "0 J"}}));
    let mut w = world(laws, &thing, World::TOLERANCE);
    w.run_to(10_000).unwrap();
    assert_eq!(get(&w, "a", "held"), 0.0);
    near(get(&w, "a", "T"), 300.0, 1e-9);
    let told = ["grabs@t.a not done: not done: too little of t.a.H"];
    assert_eq!(gaps(&w), told);
    closes(&w);
}

fn turns(rate: &str) -> Value {
    json!([{"id": "turns", "on": ["a", "r"], "do": [{"turn": rate}]}])
}

/// k1 becomes k2 and sets 2e5 J/kg free; a part of that goes to the carrier.
fn flares() -> Value {
    json!([{"id": "r1", "by": ["turns"], "turn": {"k1": -1, "k2": 1}}])
}

#[test]
fn what_a_reaction_sets_free_can_be_sent_away_until_it_is_used_up() {
    let laws = json!([{"id": "turns", "on": ["a", "r"], "do": [
        {"turn": "a.k*left"}, {"send": "rays", "with": {"P": "0 W"}, "energy": "0.3*a.k*left*q", "from": "a"}
    ]}]);
    let thing = one(json!({"stuff": {"k1": "1 kg"}, "par": {"k": "0.01 s^-1"}}));
    for tol in [World::TOLERANCE, TIGHT] {
        let mut w = reacting(laws.clone(), flares(), &thing, tol);
        for s in 1..=100 {
            w.run_to(s * 50_000).unwrap();
            assert!(get(&w, "a", "T") > 299.0, "after {} s", s * 50);
        }
        near(get(&w, "a", "kg.k2"), 1.0, 1e-6);
        near(get(&w, "a", "T"), 300.0 + 0.7 * 200.0, 0.5);
        assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
        closes(&w);
    }
}

#[test]
fn an_event_may_send_what_it_sets_free_and_not_more() {
    // The node holds 50 kJ above 0 K, and 200 kJ come free.
    let thing = one(json!({"stuff": {"k1": "1 kg"}, "T": "50 K"}));
    let run = |lot: &str| {
        let laws = json!([{"id": "turns", "on": ["a", "r"], "event": true, "num": {"lot": lot}, "do": [
            {"turn": "left"}, {"send": "rays", "with": {"P": "0 W"}, "energy": "lot", "from": "a"}
        ]}]);
        let mut w = reacting(laws, flares(), &thing, World::TOLERANCE);
        w.run_to(10_000).unwrap();
        closes(&w);
        w
    };
    let w = run("1e5 J");
    assert_eq!(get(&w, "a", "kg.k1"), 0.0);
    near(get(&w, "a", "T"), 150.0, 1e-9);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));

    let w = run("2.6e5 J");
    assert_eq!(get(&w, "a", "kg.k1"), 1.0);
    near(get(&w, "a", "T"), 50.0, 1e-9);
    let told = ["turns@t.a:r1 not done: not done: too little of t.a.H"];
    assert_eq!(gaps(&w), told);
}

#[test]
fn a_reaction_with_odd_numbers_keeps_every_grain() {
    let turn = json!([{"id": "r1", "by": ["turns"], "turn": {"k1": -1, "k2": -1.185, "k3": 1.629, "k4": 0.556}}]);
    let thing = one(json!({"stuff": {"k1": "3 kg", "k2": "4 kg"}, "par": {"k": "0.01 s^-1"}}));
    let mut w = reacting(turns("a.k*left"), turn, &thing, World::TOLERANCE);
    for s in [1, 10, 100, 1000] {
        w.run_to(s * 1000).unwrap();
        closes(&w);
    }
    let used = 3.0 - get(&w, "a", "kg.k1");
    assert!(used > 2.9, "{used}");
    near(get(&w, "a", "kg.k2"), 4.0 - 1.185 * used, 1e-9);
    near(get(&w, "a", "kg.k3"), 1.629 * used, 1e-9);
    near(get(&w, "a", "kg.k4"), 0.556 * used, 1e-9);
}

#[test]
fn a_reaction_of_counted_kinds_keeps_every_grain() {
    for numbers in [
        json!({"pair": -1, "single": 2}),
        json!({"pair": -0.3, "single": 0.6}),
    ] {
        let turn = json!([{"id": "r1", "by": ["turns"], "turn": numbers}]);
        let thing = one(json!({"stuff": {"pair": "7 coin"}, "par": {"k": "0.013 s^-1"}}));
        let mut w = reacting(turns("a.k*left"), turn, &thing, World::TOLERANCE);
        for s in 1..=50 {
            w.run_to(s * 1000).unwrap();
            closes(&w);
        }
        let (pairs, singles) = (get(&w, "a", "kg.pair"), get(&w, "a", "kg.single"));
        assert!(singles > 1.0);
        near(2.0 * pairs + singles, 14.0, 1e-12);
    }
}

#[test]
fn a_law_that_can_act_only_from_the_middle_of_a_step_is_not_slept_through() {
    // Until b is filled it has no temperature, so nothing passes from it to c. Then 1 W/K flows in and 1 W/K out.
    let laws = json!([
        {"id": "passes", "on": ["a", "b"], "do": [{"energy": "l.cond*(a.T-b.T)", "from": "a", "to": "b"}]},
        {"id": "pumps", "on": ["a", "b"], "when": "w.round>0.5", "do": [{"move": "l.pump", "of": "k1", "from": "a", "to": "b"}]}
    ]);
    let thing = json!({
        "nodes": {
            "a": {"stuff": {"k1": "5 kg"}, "T": "400 K"}, "b": {},
            "c": {"outside": true, "stuff": {"k1": "1e6 kg"}, "T": "300 K"}
        },
        "links": [
            {"a": "a", "b": "b", "par": {"pump": "0.001 kg s^-1"}},
            {"a": "b", "b": "c", "par": {"cond": "1 W K^-1"}}
        ]
    });
    for tol in [World::TOLERANCE, TIGHT] {
        let mut w = world(laws.clone(), &thing, tol);
        w.run_to(499_000).unwrap();
        assert!(w.get("t.b", "T").unwrap().is_none());
        w.run_to(900_000).unwrap();
        near(get(&w, "b", "T"), 350.0, 0.2);
        assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
        closes(&w);
    }
}

// ---- conditions, events and dates ----

#[test]
fn the_top_of_a_throw_is_found() {
    let laws = json!([
        {"id": "flies", "on": ["a"], "do": [{"state": "a.z", "by": "a.v"}, {"state": "a.v", "by": "-a.fall"}]},
        {"id": "top", "on": ["a"], "event": true, "num": {"high": "4.999 m"}, "when": "a.z>high", "do": [{"state": "a.x", "by": "1"}]}
    ]);
    let thing = one(
        json!({"state": {"x": "0", "z": "0 m", "v": "10 m s^-1"}, "par": {"fall": "10 m s^-2"}}),
    );
    for tol in [World::TOLERANCE, TIGHT] {
        let mut w = world(laws.clone(), &thing, tol);
        w.run_to(3000).unwrap();
        // 5 m after 1 s; above 4.999 m for 14 ms on each side.
        assert_eq!(dates(&w).len(), 1);
        near(dates(&w)[0] as f64, 986.0, 2.0);
        near(get(&w, "a", "z"), -15.0, 1e-6);
    }
}

/// One step in which x runs along a curve.
struct Curve {
    scene: Scene,
    end: f64,
    first: f64,
    length_ms: Ms,
}

impl Curve {
    /// The law `seen` is an event with the condition `when`.
    fn new(when: &str, first: f64, end: f64, length_ms: Ms) -> Curve {
        let laws = json!([
            {"id": "seen", "on": ["a"], "event": true, "when": when, "do": [{"state": "a.y", "by": "1"}]},
            {"id": "slides", "on": ["a"], "do": [{"state": "a.x", "by": "a.up"}]}
        ]);
        let state = json!({"x": {"value": "0", "scale": 10}, "y": "0"});
        let thing = one(json!({"state": state, "par": {"up": "1 s^-1"}}));
        Curve {
            scene: Scene::new(laws, &thing),
            end,
            first,
            length_ms,
        }
    }

    /// Where the step must end, whether the event is armed again, and what a look at every ms says about the same.
    fn found(&self) -> ((Ms, bool), (Ms, bool)) {
        let ctx = self.scene.ctx();
        let x = self.scene.place("t.a.x");
        let start = self.scene.start();
        let (mut end, mut first) = (start.clone(), vec![0.0; start.len()]);
        (end[x], first[x]) = (self.end, self.first);
        let course = Course {
            ctx: &ctx,
            island: 0,
            start_ms: 7,
            length_ms: self.length_ms,
            start: &start,
            end: &end,
            first: &first,
        };
        let at = |ms: Ms| -> Vec<Flags> {
            let values = course.at(ms);
            let point = Point {
                ctx: &ctx,
                values: &values,
                at_ms: 7 + ms,
            };
            let laws = self.scene.binding.laws.iter();
            laws.map(|law| flags(&point, law, &mut Vec::new()))
                .collect()
        };
        let laws = &self.scene.binding.laws;
        let event = laws.iter().position(|l| l.law == "seen").unwrap();
        let before = at(0);
        let got = locate(&course, &before);

        let on = |ms: Ms| at(ms)[event].on;
        let mut ended = !on(0);
        let armed_at = (0..=self.length_ms).find(|ms| !on(*ms));
        let mut want = self.length_ms;
        for ms in 1..=self.length_ms {
            if on(ms) && ended {
                want = ms;
                break;
            }
            ended |= !on(ms);
        }
        let armed = on(0) && armed_at.is_some_and(|ms| ms <= want);
        ((got.end_ms, !got.armed.is_empty()), (want, armed))
    }
}

#[test]
fn a_threshold_crossed_and_crossed_back_inside_one_step_is_found() {
    // x = 4 s (1 - s): 0 at both ends and 1 in the middle, above 0.9999 for 1 % of the step.
    let (got, want) = Curve::new("a.x>0.9999", 4.0, 0.0, 10_000).found();
    assert_eq!(got, want);
    near(got.0 as f64, 4950.0, 2.0);
    // Just not reached.
    let (got, want) = Curve::new("a.x>1.0001", 4.0, 0.0, 10_000).found();
    assert_eq!((got, want), ((10_000, false), (10_000, false)));
    // True at both ends: it must end first, and comes again on the way down.
    let (got, want) = Curve::new("a.x<0.5", 4.0, 0.0, 10_000).found();
    assert_eq!(got, want);
    assert!(got.1 && got.0 > 5000 && got.0 < 10_000, "{got:?}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn the_first_change_is_that_of_a_look_at_every_ms(
        limit in -3.0..3.0_f64,
        first in -20.0..20.0_f64,
        end in -4.0..4.0_f64,
        length_ms in 1..1500_i64,
        above in any::<bool>(),
    ) {
        let sign = if above { ">" } else { "<=" };
        let when = format!("a.x{sign}({limit})");
        let (got, want) = Curve::new(&when, first, end, length_ms).found();
        prop_assert_eq!(got, want);
    }
}

#[test]
fn an_event_can_happen_again_when_its_condition_has_ended() {
    let laws = json!([
        {"id": "rises", "on": ["a"], "do": [{"state": "a.x", "by": "a.up"}]},
        {"id": "back", "on": ["a"], "event": true, "when": "a.x>1", "do": [{"state": "a.x", "by": "-1"}]}
    ]);
    let thing = one(json!({"state": {"x": "0"}, "par": {"up": "0.1 s^-1"}}));
    let mut w = world(laws, &thing, World::TOLERANCE);
    w.run_to(35_000).unwrap();
    let got = dates(&w);
    assert_eq!(got.len(), 3, "{got:?}");
    for (ms, want) in got.iter().zip([10_000.0, 20_000.0, 30_000.0]) {
        near(*ms as f64, want, 4.0);
    }
    near(get(&w, "a", "x"), 0.5, 1e-6);
}

#[test]
fn an_event_whose_condition_stays_happens_once() {
    let laws = json!([
        {"id": "rises", "on": ["a"], "do": [{"state": "a.x", "by": "a.up"}]},
        {"id": "marks", "on": ["a"], "event": true, "when": "a.x>1", "do": [{"state": "a.y", "by": "1"}]}
    ]);
    let thing = one(json!({"state": {"x": "0", "y": "0"}, "par": {"up": "0.1 s^-1"}}));
    let mut w = world(laws, &thing, World::TOLERANCE);
    w.run_to(100_000).unwrap();
    assert_eq!((dates(&w).len(), get(&w, "a", "y")), (1, 1.0));
}

#[test]
fn an_event_with_too_little_does_nothing_at_all() {
    let laws = json!([
        {"id": "rises", "on": ["a"], "do": [{"state": "a.x", "by": "a.up"}]},
        {"id": "takes", "on": ["a"], "event": true, "num": {"lot": "10 J"}, "when": "a.x>1", "do": [
            {"energy": "lot", "from": "a.held", "to": "a"},
            {"state": "a.y", "by": "1"}
        ]}
    ]);
    let thing = one(json!({
        "stuff": {"k1": "1 kg"}, "energy": {"held": "5 J"}, "state": {"x": "0", "y": "0"}, "par": {"up": "0.1 s^-1"}
    }));
    let mut w = world(laws, &thing, World::TOLERANCE);
    w.run_to(35_000).unwrap();
    assert_eq!((get(&w, "a", "held"), get(&w, "a", "y")), (5.0, 0.0));
    let told = ["takes@t.a not done: not done: too little of t.a.E.held"];
    assert_eq!(gaps(&w), told);
    // It was due once, and does not come again every ms.
    let events: Vec<bool> = w.events().iter().map(|e| e.done).collect();
    assert_eq!(events, [false]);
    closes(&w);
}

#[test]
fn a_law_with_dates_happens_on_each_if_its_condition_holds_then() {
    let laws = json!([
        {"id": "rings", "on": ["a"], "every": "10 s", "at": "5 s", "do": [{"state": "a.x", "by": "1"}]},
        {"id": "third", "on": ["a"], "every": "10 s", "at": "5 s", "when": "a.x>2", "do": [{"state": "a.y", "by": "1"}]}
    ]);
    let thing = one(json!({"state": {"x": "0", "y": "0"}}));
    let mut w = world(laws, &thing, World::TOLERANCE);
    w.run_to(36_000).unwrap();
    let of = |law: &str| -> Vec<Ms> {
        let own = w.events().iter().filter(|e| e.law == law);
        own.map(|e| e.at_ms).collect()
    };
    assert_eq!(of("rings"), [5000, 15_000, 25_000, 35_000]);
    assert_eq!(of("third"), [25_000, 35_000]);
    assert_eq!((get(&w, "a", "x"), get(&w, "a", "y")), (4.0, 2.0));
}

// ---- motion ----

/// What a speed holds, J.
fn motion(w: &World, node: &str, kg: f64) -> f64 {
    let u = get(w, node, "u");
    0.5 * kg * u * u
}

/// A row for `a`, and beside the push whatever else it says.
fn pushes(push: Value) -> Value {
    json!([{"id": "pushes", "on": ["a"], "do": [push]}])
}

fn runner(kg: &str, u: &str, held: &str) -> Value {
    one(json!({
        "stuff": {"k1": kg}, "energy": {"held": held}, "state": {"u": u, "x": "0"},
        "par": {"pull": "10 kg m s^-2", "drag": "0.5 kg s^-1"}
    }))
}

#[test]
fn a_constant_force_moves_as_the_closed_formula_says() {
    let laws = json!([{"id": "pushes", "on": ["a"], "outside": "for the test", "do": [{"push": "a.pull", "along": "p", "by": "w"}]}]);
    for tol in [World::TOLERANCE, TIGHT] {
        let mut w = world(laws.clone(), &runner("2 kg", "1 m s^-1", "0 J"), tol);
        for s in [1, 7, 60] {
            w.run_to(s * 1000).unwrap();
            let t = s as f64;
            let seen = w.look(s * 1000).unwrap();
            near(get(&seen, "a", "u"), 1.0 + 5.0 * t, 1e-9 * t);
            near(get(&seen, "a", "p"), t + 2.5 * t * t, 1e-9 * t * t);
            closes(&seen);
        }
        assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    }
}

#[test]
fn a_store_pays_for_a_push_what_the_speed_gains() {
    let mut w = world(
        pushes(json!({"push": "a.pull", "along": "p", "by": "a.held"})),
        &runner("2 kg", "0 m s^-1", "1000 J"),
        World::TOLERANCE,
    );
    for s in 1..=5 {
        w.run_to(s * 1000).unwrap();
        closes(&w);
        near(1000.0 - get(&w, "a", "held"), motion(&w, "a", 2.0), 1e-9);
    }
    let end = w.look(5000).unwrap();
    near(get(&end, "a", "u"), 25.0, 0.01);
    // Nothing of it became heat.
    near(get(&end, "a", "T"), 300.0, 1e-9);
}

#[test]
fn braking_goes_into_heat() {
    for (tol, off) in [(World::TOLERANCE, 0.05), (TIGHT, 5e-4)] {
        let mut w = world(
            pushes(json!({"push": "-a.drag*a.u", "along": "p", "to": "a"})),
            &runner("1 kg", "10 m s^-1", "0 J"),
            tol,
        );
        w.run_to(4000).unwrap();
        let end = w.look(4000).unwrap();
        near(get(&end, "a", "u"), 10.0 * math::exp(-2.0), off);
        let warm = 1000.0 * (get(&end, "a", "T") - 300.0);
        near(warm, 50.0 - motion(&end, "a", 1.0), 1e-6);
        assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
        closes(&end);
    }
}

/// `a` and `b` with one link.
fn pair(a: Value, b: Value, par: Value) -> Value {
    json!({"nodes": {"a": a, "b": b}, "links": [{"a": "a", "b": "b", "par": par}]})
}

#[test]
fn a_push_against_another_keeps_the_sum_of_momentum() {
    let laws = json!([{"id": "pushes", "on": ["a", "b"], "do": [
        {"push": "l.pull-l.drag*(a.u-b.u)", "along": "p", "by": "a.held", "to": "b", "against": "b"}
    ]}]);
    let thing = pair(
        json!({"stuff": {"k1": "1 kg"}, "energy": {"held": "1e4 J"}, "state": {"u": "3 m s^-1"}}),
        json!({"stuff": {"k1": "4 kg"}, "state": {"u": "-1 m s^-1"}}),
        json!({"pull": "10 kg m s^-2", "drag": "0.5 kg s^-1"}),
    );
    let mut w = world(laws, &thing, World::TOLERANCE);
    for s in 1..=20 {
        w.run_to(s * 1000).unwrap();
        near(get(&w, "a", "u") + 4.0 * get(&w, "b", "u"), -1.0, 1e-9);
        closes(&w);
    }
    assert!(get(&w, "a", "u") > 10.0);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
}

#[test]
fn an_event_stops_something_and_keeps_its_energy() {
    let laws = json!([{"id": "stops", "on": ["a"], "event": true, "do": [
        {"push": "-a.m*a.u", "along": "p", "to": "a.held"}
    ]}]);
    let mut w = world(laws, &runner("2 kg", "7 m s^-1", "1 J"), World::TOLERANCE);
    w.run_to(1000).unwrap();
    assert!(w.events()[0].done, "{:?}", gaps(&w));
    near(get(&w, "a", "u"), 0.0, 1e-12);
    near(get(&w, "a", "held"), 50.0, 1e-9);
    closes(&w);
}

#[test]
fn an_event_that_its_payer_cannot_pay_does_nothing() {
    // 0.5 x 2 kg x (10 m/s)^2 = 100 J. At the start it stands, so force times speed says 0.
    let hurls = |held: &str| {
        let laws = json!([{"id": "hurls", "on": ["a"], "event": true, "num": {"kick": "20 kg m s^-1"}, "do": [
            {"push": "kick", "along": "p", "by": "a.held"}, {"state": "a.x", "by": "1"}
        ]}]);
        let mut w = world(laws, &runner("2 kg", "0 m s^-1", held), World::TOLERANCE);
        w.run_to(1000).unwrap();
        closes(&w);
        w
    };
    let w = hurls("101 J");
    assert_eq!((get(&w, "a", "u"), get(&w, "a", "x")), (10.0, 1.0));
    near(get(&w, "a", "held"), 1.0, 1e-9);
    let w = hurls("99 J");
    assert_eq!((get(&w, "a", "u"), get(&w, "a", "x")), (0.0, 0.0));
    assert_eq!(get(&w, "a", "held"), 99.0);
    let told = ["hurls@t.a not done: not done: too little of t.a.E.held"];
    assert_eq!(gaps(&w), told);
}

#[test]
fn a_payer_that_runs_out_stops_the_push_and_not_the_speed() {
    for tol in [World::TOLERANCE, TIGHT] {
        let mut w = world(
            pushes(json!({"push": "a.pull", "along": "p", "by": "a.held"})),
            &runner("1 kg", "0 m s^-1", "50 J"),
            tol,
        );
        let mut before = 0.0;
        for ms in 1..=400 {
            w.run_to(ms * 50).unwrap();
            let u = get(&w, "a", "u");
            assert!(u >= before - 1e-6, "{u} after {before} at {} ms", ms * 50);
            assert!(get(&w, "a", "held") >= 0.0);
            near(50.0 - get(&w, "a", "held"), motion(&w, "a", 1.0), 1e-9);
            closes(&w);
            before = u;
        }
        // All of it is in the speed.
        near(before, 10.0, 0.01);
    }
}

#[test]
fn heat_brakes_and_does_not_drive() {
    let mut w = world(
        pushes(json!({"push": "a.pull", "along": "p", "to": "a"})),
        &runner("1 kg", "10 m s^-1", "0 J"),
        World::TOLERANCE,
    );
    w.run_to(5000).unwrap();
    assert_eq!(get(&w, "a", "u"), 10.0);
    let told = ["pushes@t.a motion: would make motion out of heat"];
    assert_eq!(gaps(&w), told);
    closes(&w);

    // An event that would throw it back harder than it came.
    let laws = json!([{"id": "stops", "on": ["a"], "event": true, "do": [
        {"push": "-3*a.m*a.u", "along": "p", "to": "a"}
    ]}]);
    let mut w = world(laws, &runner("1 kg", "10 m s^-1", "0 J"), World::TOLERANCE);
    w.run_to(1000).unwrap();
    assert_eq!((get(&w, "a", "u"), w.events()[0].done), (10.0, false));
    let told = ["stops@t.a motion: would make motion out of heat"];
    assert_eq!(gaps(&w), told);
    closes(&w);
}

#[test]
fn a_constant_friction_ends_within_a_ms_of_rest() {
    let laws = json!([{"id": "rubs", "on": ["a"], "when": "a.u>0*a.u", "do": [
        {"push": "-a.pull", "along": "p", "to": "a"}
    ]}]);
    let mut w = world(laws, &runner("1 kg", "3 m s^-1", "0 J"), World::TOLERANCE);
    w.run_to(2000).unwrap();
    let end = w.look(2000).unwrap();
    // 10 m/s^2 in 1 ms, and then it is off.
    assert!(get(&end, "a", "u").abs() < 0.011, "{}", get(&end, "a", "u"));
    near(get(&end, "a", "p"), 0.45, 0.02);
    closes(&end);
}

#[test]
fn mass_takes_its_speed_along() {
    let par = json!({"pump": "0.1 kg s^-1"});
    let a = json!({"stuff": {"k1": "10 kg"}, "state": {"u": "2 m s^-1"}});
    let run = |b: Value| {
        let mut w = world(pump(), &pair(a.clone(), b, par.clone()), World::TOLERANCE);
        w.run_to(10_000).unwrap();
        let end = w.look(10_000).unwrap();
        assert!(gaps(&end).is_empty(), "{:?}", gaps(&end));
        // The rest of it goes on as it went.
        assert_eq!(get(&end, "a", "u"), 2.0);
        closes(&end);
        end
    };
    // To something else that moves: 1 kg with 2 m/s to 10 kg at rest.
    let w = run(json!({"stuff": {"k1": "10 kg"}, "state": {"u": "0 m s^-1"}}));
    let moved = get(&w, "b", "kg.k1") - 10.0;
    near(moved, 1.0, 1e-3);
    near(get(&w, "b", "u"), 2.0 * moved / (10.0 + moved), 1e-9);
    let warm = 2.0 * moved - motion(&w, "b", 10.0 + moved);
    near(
        1000.0 * (10.0 + moved) * (get(&w, "b", "T") - 300.0),
        warm,
        1e-2,
    );
    // To something that stands: all of it is heat.
    let w = run(json!({"stuff": {"k1": "10 kg"}}));
    let moved = get(&w, "b", "kg.k1") - 10.0;
    near(
        1000.0 * (10.0 + moved) * (get(&w, "b", "T") - 300.0),
        2.0 * moved,
        1e-2,
    );
    // To the outside.
    run(json!({"outside": true, "stuff": {"k1": "10 kg"}}));
}

#[test]
fn a_moving_tank_that_runs_dry_gives_all_its_motion() {
    let thing = pair(
        json!({"stuff": {"k1": "2 kg"}, "T": "350 K", "state": {"u": "5 m s^-1"}}),
        json!({"stuff": {"k1": "3 kg"}, "state": {"u": "0 m s^-1"}}),
        json!({"pump": "0.1 kg s^-1"}),
    );
    let mut w = world(pump(), &thing, World::TOLERANCE);
    w.run_to(60_000).unwrap();
    assert_eq!(get(&w, "a", "kg.k1"), 0.0);
    assert_eq!(get(&w, "a", "u"), 5.0);
    near(get(&w, "b", "u"), 2.0, 1e-9);
    // Two at 350 K and three at 300 K, and 25 J - 10 J from the meeting.
    near(get(&w, "b", "T"), 320.0 + 15.0 / 5000.0, 1e-6);
    closes(&w);
}

fn turner(moi: &str, om: &str, held: &str) -> Value {
    one(json!({
        "stuff": {"k1": "1 kg"}, "energy": {"held": held}, "state": {"moi": moi, "om": om},
        "par": {"slim": "0.1 kg m^2 s^-1"}
    }))
}

#[test]
fn what_draws_in_turns_faster_and_pays_for_it() {
    let laws = json!([{"id": "draws", "on": ["a"], "do": [{"state": "a.moi", "by": "-a.slim", "pays": "a.held"}]}]);
    let mut w = world(
        laws,
        &turner("2 kg m^2", "3 s^-1", "100 J"),
        World::TOLERANCE,
    );
    w.run_to(10_000).unwrap();
    let end = w.look(10_000).unwrap();
    let (moi, om) = (get(&end, "a", "moi"), get(&end, "a", "om"));
    near(moi, 1.0, 1e-2);
    near(moi * om, 6.0, 1e-9);
    near(
        get(&end, "a", "held"),
        100.0 - (0.5 * moi * om * om - 9.0),
        1e-9,
    );
    assert!(gaps(&end).is_empty(), "{:?}", gaps(&end));
    closes(&end);
}

#[test]
fn an_inertia_stays_above_zero() {
    let laws = |by: &str, event: bool| {
        let act = json!({"state": "a.moi", "by": by, "pays": "a.held"});
        let mut law = json!({"id": "draws", "on": ["a"], "do": [act]});
        if event {
            law["event"] = json!(true);
        }
        json!([law])
    };
    let told = "draws@t.a inertia: an inertia must stay above zero".to_string();
    // It would be 0 after 2 s.
    let mut w = world(
        laws("-a.slim", false),
        &turner("0.2 kg m^2", "0 s^-1", "100 J"),
        World::TOLERANCE,
    );
    w.run_to(2100).unwrap();
    assert!(get(&w, "a", "moi") > 0.0);
    assert!(gaps(&w).contains(&told), "{:?}", gaps(&w));
    closes(&w);

    let mut w = world(
        laws("-a.moi", true),
        &turner("2 kg m^2", "3 s^-1", "100 J"),
        World::TOLERANCE,
    );
    w.run_to(1000).unwrap();
    assert_eq!((get(&w, "a", "moi"), get(&w, "a", "om")), (2.0, 3.0));
    assert_eq!((gaps(&w), w.events()[0].done), (vec![told], false));
    closes(&w);
}

#[test]
fn what_is_lifted_needs_somebody_who_pays() {
    let run = |by: Option<&str>| {
        let mut act = json!({"move": "l.pump", "of": "k1", "from": "a", "to": "b"});
        if let Some(by) = by {
            act["by"] = json!(by);
        }
        let laws = json!([{"id": "pumps", "on": ["a", "b"], "do": [act]}]);
        let thing = pair(
            json!({"stuff": {"k1": "5 kg"}, "energy": {"held": "1e4 J"}, "par": {"z": "0 m"}}),
            json!({"stuff": {"k1": "1 kg"}, "par": {"z": "20 m"}}),
            json!({"pump": "0.1 kg s^-1"}),
        );
        let mut w = world(laws, &thing, World::TOLERANCE);
        w.run_to(10_000).unwrap();
        closes(&w);
        w.look(10_000).unwrap()
    };
    let w = run(None);
    assert_eq!(get(&w, "a", "kg.k1"), 5.0);
    let told =
        ["pumps@t.a>t.b/t#0 lift: lifts mass and nobody pays for it; say \"by\" in the move"];
    assert_eq!(gaps(&w), told);
    let w = run(Some("a.held"));
    let moved = 5.0 - get(&w, "a", "kg.k1");
    near(moved, 1.0, 1e-2);
    // 10 m/s^2 x 20 m.
    near(1e4 - get(&w, "a", "held"), 200.0 * moved, 1e-6);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
}

#[test]
fn the_edge_of_a_place_is_found_to_the_ms() {
    // 2.5 m/s^2 x t^2 = 10 m after 2 s.
    let laws = json!([
        {"id": "pushes", "on": ["a"], "outside": "for the test", "do": [{"push": "a.pull", "along": "p", "by": "w"}]},
        {"id": "marks", "on": ["a"], "event": true, "num": {"far": "10 m"}, "when": "a.p>far", "do": [{"state": "a.x", "by": "1"}]}
    ]);
    for tol in [World::TOLERANCE, TIGHT] {
        let mut w = world(laws.clone(), &runner("2 kg", "0 m s^-1", "0 J"), tol);
        w.run_to(3000).unwrap();
        assert_eq!(dates(&w).len(), 1);
        near(dates(&w)[0] as f64, 2001.0, 1.0);
    }
}

#[test]
fn slices_change_no_bit_of_motion() {
    let make = || {
        let laws = json!([
            {"id": "pushes", "on": ["a", "b"], "do": [
                {"push": "l.pull-l.drag*(a.u-b.u)", "along": "p", "by": "a.held", "to": "b", "against": "b"}
            ]},
            {"id": "pumps", "on": ["a", "b"], "do": [{"move": "l.pump", "of": "k1", "from": "a", "to": "b"}]}
        ]);
        let thing = pair(
            json!({"stuff": {"k1": "3 kg"}, "energy": {"held": "200 J"}, "state": {"u": "3 m s^-1"}}),
            json!({"stuff": {"k1": "4 kg"}, "state": {"u": "-1 m s^-1"}}),
            json!({"pull": "10 kg m s^-2", "drag": "0.5 kg s^-1", "pump": "0.1 kg s^-1"}),
        );
        world(laws, &thing, World::TOLERANCE)
    };
    let mut whole = make();
    whole.run_to(20_000).unwrap();
    closes(&whole);
    let mut sliced = make();
    for ms in (0..=20_000).step_by(617).chain([20_000]) {
        sliced.run_to(ms).unwrap();
        closes(&sliced.look(ms + 5).unwrap());
    }
    assert_eq!(whole.save().unwrap(), sliced.save().unwrap());
}

#[test]
fn what_is_only_read_is_no_unknown() {
    let scene = Scene::new(
        json!([{"id": "rises", "on": ["a"], "do": [{"state": "a.x", "by": "a.k*a.y*(a.T/a.T)"}]}]),
        &one(
            json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0", "y": "1"}, "par": {"k": "1 s^-1"}}),
        ),
    );
    let island = scene.binding.islands.get(0).unwrap();
    assert_eq!(island.moving, [scene.place("t.a.x")]);
    assert!(island.slots.len() > 3);
}

// ---- the length of a step ----

/// Something that swings a thousand times faster than a second.
fn swing() -> Scene {
    let laws = json!([{"id": "swings", "on": ["a"], "do": [
        {"state": "a.x", "by": "a.k*a.y"},
        {"state": "a.y", "by": "-a.k*a.x"}
    ]}]);
    let thing = one(json!({"state": {"x": "1", "y": "0"}, "par": {"k": "1000 s^-1"}}));
    Scene::new(laws, &thing)
}

#[test]
fn after_too_many_steps_in_a_day_none_is_below_1_s() {
    let scene = swing();
    let mut busy = pace(5000, 100);
    busy.steps = BUDGET;
    let step = scene.advance(busy, None);
    assert!(step.pace.at_ms < 6000 && step.gaps.is_empty(), "{step:?}");
    busy.steps = BUDGET + 1;
    let step = scene.advance(busy, None);
    assert_eq!(step.pace.at_ms, 6000);
    assert!(step.pace.steps > BUDGET + 1);
    let told: Vec<&str> = step.gaps.iter().map(|g| g.text.as_str()).collect();
    assert_eq!(told, ["needs more than 200000 steps in a day; held at 1 s"]);
    assert_eq!(
        (step.gaps[0].at.as_str(), step.gaps[0].sort.as_str()),
        ("t.a", "budget")
    );
    // An input comes first.
    assert_eq!(scene.advance(busy, Some(5300)).pace.at_ms, 5300);
    // The next day begins at 0.
    busy.at_ms = DAY_MS;
    let step = scene.advance(busy, None);
    assert!(step.pace.at_ms < DAY_MS + 1000 && step.gaps.is_empty());
    assert_eq!(step.pace.day, 1);
    assert!(step.pace.steps < 100);
}

#[test]
fn an_input_cuts_a_step_and_not_the_next_one() {
    let laws = json!([{"id": "rises", "on": ["a"], "do": [{"state": "a.x", "by": "a.up"}]}]);
    let scene = Scene::new(
        laws,
        &one(json!({"state": {"x": "0"}, "par": {"up": "0.1 s^-1"}})),
    );
    let whole = scene.advance(pace(0, 50_000), None);
    assert_eq!(whole.pace.at_ms, 50_000);
    assert_eq!(whole.pace.step_ms, 400_000);
    let cut = scene.advance(pace(0, 50_000), Some(3));
    assert_eq!((cut.pace.at_ms, cut.pace.step_ms), (3, 50_000));
    // At the limit nothing is left to do.
    let none = scene.advance(pace(3, 50_000), Some(3));
    assert_eq!((none.pace, none.fired), (pace(3, 50_000), None));
    assert_eq!(none.values, scene.start());
    // Nothing of an earlier call is kept.
    assert_eq!(whole, scene.advance(pace(0, 50_000), None));
}

// ---- bands ----

fn holds(v: Val, x: f64) -> bool {
    match v {
        Val::Still(y) => x.to_bits() == y.to_bits(),
        Val::Line(l) => l.lo() <= x && x <= l.hi(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn a_band_holds_every_ms_of_the_course(
        start in prop_oneof![Just(0.0), -1e9..1e9_f64, -1.0..1.0_f64],
        change in prop_oneof![Just(0.0), -1e9..1e9_f64, -1.0..1.0_f64, -1e-9..1e-9_f64],
        first in prop_oneof![Just(0.0), -1e9..1e9_f64, -2.0..2.0_f64],
        length_ms in 1..3_000_000_i64,
        start_ms in 0..(40 * DAY_MS),
        ends in (0.0..=1.0_f64, 0.0..=1.0_f64),
    ) {
        let scene = swing();
        let ctx = scene.ctx();
        let (x, slot) = (scene.place("t.a.x"), scene.slot("t.a.x"));
        let mut from = scene.start();
        from[x] = start;
        let (mut to, mut slope) = (from.clone(), vec![0.0; from.len()]);
        to[x] = start + change;
        slope[x] = first;
        let course = Course {
            ctx: &ctx, island: 0, start_ms, length_ms, start: &from, end: &to, first: &slope,
        };
        prop_assert_eq!(course.at(0)[x].to_bits(), from[x].to_bits());
        prop_assert_eq!(course.at(length_ms)[x].to_bits(), to[x].to_bits());

        let ms = |share: f64| (share * length_ms as f64) as Ms;
        let (a, b) = (ms(ends.0.min(ends.1)), ms(ends.0.max(ends.1)));
        let band = course.stretch(a, b);
        let level = band.level(slot).unwrap();
        let (since, phase) = (band.since(5).unwrap(), band.phase(1_000_000).unwrap());
        let step = ((b - a) / 300).max(1);
        let looked = (0..=300).map(|i| a + i * step).take_while(|m| *m <= b);
        for m in looked.chain([b]) {
            let values = course.at(m);
            let point = Point { ctx: &ctx, values: &values, at_ms: start_ms + m };
            prop_assert!(holds(level, values[x]), "{} ms: {:?} {}", m, level, values[x]);
            let now = Reader::since(&point, 5).unwrap();
            prop_assert!(holds(since, now), "{} ms: {:?} {}", m, since, now);
            let now = Reader::phase(&point, 1_000_000).unwrap();
            prop_assert!(holds(phase, now), "{} ms: {:?} {}", m, phase, now);
        }
    }
}

// ---- what is sent ----

#[test]
fn what_an_event_sends_is_worked_out_from_the_stores_before_it() {
    let flash = |power: &str| {
        json!([{"id": "flash", "on": ["a"], "event": true, "when": "a.y>0", "do": [
            {"state": "a.x", "by": "1"},
            {"send": "hum", "with": {"v": "a.x*3"}},
            {"send": "rays", "with": {"P": power}, "energy": "5 J", "from": "a.held"}
        ]}])
    };
    let node = |x: &str, held: &str| {
        one(json!({"state": {"x": x, "y": "1"}, "par": {"drain": "2 W"}, "energy": {"held": held}}))
    };
    let fired = |power: &str, x: &str, held: &str| {
        let scene = Scene::new(flash(power), &node(x, held));
        let step = scene.advance(pace(0, 1024), None);
        assert_eq!(step.pace.at_ms, 0);
        let same = step.values == scene.start() && step.moved.is_empty();
        let gaps: Vec<String> = step.gaps.iter().map(|g| g.sort.clone()).collect();
        (step.fired.unwrap().done, same, step.pulses, gaps)
    };
    let pulses = vec![
        Pulsed {
            send: 0,
            sent: vec![6.0],
        },
        Pulsed {
            send: 1,
            sent: vec![4.0],
        },
    ];
    let power = "a.drain*sqrt(a.x+2)";
    let done = (true, false, pulses, Vec::new());
    assert_eq!(fired(power, "2", "8 J"), done);
    // Too little is there for it, or one of its values has no number: then nothing is done and nothing sent.
    let not = |sort: &str| (false, true, Vec::new(), vec![sort.to_string()]);
    assert_eq!(fired(power, "2", "3 J"), not("not done"));
    assert_eq!(fired(power, "-3", "8 J"), not("math"));
}

/// The end of the first step beside a row that sends `v`. The first try is 2^20 ms long, and x falls from 1 by 0.001 in a second.
fn sending(v: &str, when: &str) -> Ahead {
    let laws = json!([
        {"id": "sounds", "on": ["a"], "num": {"s1": "1 s"}, "when": when, "do": [{"send": "hum", "with": {"v": v}}]},
        {"id": "falls", "on": ["a"], "do": [{"state": "a.x", "by": "-a.up"}]}
    ]);
    let thing = one(json!({"state": {"x": "1"}, "par": {"up": "0.001 s^-1"}}));
    Scene::new(laws, &thing).advance(pace(0, 1 << 20), None)
}

#[test]
fn a_step_is_short_while_what_is_sent_changes_fast() {
    let still = sending("2", "a.x>-9");
    assert_eq!(still.pace.at_ms, 1 << 20);
    // It hangs on a clock alone. From 1 it may grow by a quarter of what it is then: up to 333 ms.
    let grows = sending("1+a.age/s1", "a.x>-9");
    assert_eq!((grows.pace.at_ms, grows.pace.step_ms), (256, 512));
    // Ten times as slow.
    let slow = sending("1+0.1*a.age/s1", "a.x>-9");
    assert_eq!(slow.pace.at_ms, 2048);
}

#[test]
fn a_step_ends_where_a_row_that_sends_starts_stops_or_jumps() {
    // x is 0.5 after 500 s. The row changes no store, so nothing else would end the step there.
    for (v, when) in [
        ("1", "a.x>0.5"),
        ("1", "a.x<0.5"),
        ("if(a.x>0.5, 1, 2)", "a.x>-9"),
    ] {
        let step = sending(v, when);
        let end = step.pace.at_ms;
        assert!((499_999..=500_001).contains(&end), "{v} when {when}: {end}");
        // That does not make the next one short.
        assert!(step.pace.step_ms >= 1 << 20, "{v} when {when}");
    }
    // A jump that nobody would be told of ends no step.
    let step = sending("if(a.x>0.5, 1, 1.01)", "a.x>-9");
    assert_eq!(step.pace.at_ms, 1 << 20);
}
