//! Tests of when conditions, events and dates take effect, and of pushes, their payers and braking, with a curve to check crossings.

use super::*;

#[test]
pub(super) fn a_law_that_can_act_only_from_the_middle_of_a_step_is_not_slept_through() {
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
pub(super) fn the_top_of_a_throw_is_found() {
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

impl Curve {
    /// The law `seen` is an event with the condition `when`.
    pub(super) fn new(when: &str, first: f64, end: f64, length_ms: Ms) -> Curve {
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
    pub(super) fn found(&self) -> ((Ms, bool), (Ms, bool)) {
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
pub(super) fn a_threshold_crossed_and_crossed_back_inside_one_step_is_found() {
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

#[test]
pub(super) fn an_event_can_happen_again_when_its_condition_has_ended() {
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
pub(super) fn an_event_whose_condition_stays_happens_once() {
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
pub(super) fn an_event_with_too_little_does_nothing_at_all() {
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
pub(super) fn a_law_with_dates_happens_on_each_if_its_condition_holds_then() {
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
pub(super) fn motion(w: &World, node: &str, kg: f64) -> f64 {
    let u = get(w, node, "u");
    0.5 * kg * u * u
}

/// A row for `a`, and beside the push whatever else it says.
pub(super) fn pushes(push: Value) -> Value {
    json!([{"id": "pushes", "on": ["a"], "do": [push]}])
}

pub(super) fn runner(kg: &str, u: &str, held: &str) -> Value {
    one(json!({
        "stuff": {"k1": kg}, "energy": {"held": held}, "state": {"u": u, "x": "0"},
        "par": {"pull": "10 kg m s^-2", "drag": "0.5 kg s^-1"}
    }))
}

#[test]
pub(super) fn a_constant_force_moves_as_the_closed_formula_says() {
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
pub(super) fn a_store_pays_for_a_push_what_the_speed_gains() {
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
pub(super) fn braking_goes_into_heat() {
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
pub(super) fn pair(a: Value, b: Value, par: Value) -> Value {
    json!({"nodes": {"a": a, "b": b}, "links": [{"a": "a", "b": "b", "par": par}]})
}

#[test]
pub(super) fn a_push_against_another_keeps_the_sum_of_momentum() {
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
pub(super) fn an_event_stops_something_and_keeps_its_energy() {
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
pub(super) fn an_event_that_its_payer_cannot_pay_does_nothing() {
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
pub(super) fn a_payer_that_runs_out_stops_the_push_and_not_the_speed() {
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
pub(super) fn heat_brakes_and_does_not_drive() {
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
