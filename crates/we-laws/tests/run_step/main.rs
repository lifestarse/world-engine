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

/// One step in which x runs along a curve.
struct Curve {
    scene: Scene,
    end: f64,
    first: f64,
    length_ms: Ms,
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

mod found;
use found::*;

mod what_an_event_sends_is_worked_out_from_t;
use what_an_event_sends_is_worked_out_from_t::*;
