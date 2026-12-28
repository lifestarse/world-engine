//! Tests of friction, motion carried by mass, inertia, lifting, place edges, unknowns, step length and what is sent, with a check for bands.

use super::*;

#[test]
pub(super) fn a_constant_friction_ends_within_a_ms_of_rest() {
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
pub(super) fn mass_takes_its_speed_along() {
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
pub(super) fn a_moving_tank_that_runs_dry_gives_all_its_motion() {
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

pub(super) fn turner(moi: &str, om: &str, held: &str) -> Value {
    one(json!({
        "stuff": {"k1": "1 kg"}, "energy": {"held": held}, "state": {"moi": moi, "om": om},
        "par": {"slim": "0.1 kg m^2 s^-1"}
    }))
}

#[test]
pub(super) fn what_draws_in_turns_faster_and_pays_for_it() {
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
pub(super) fn an_inertia_stays_above_zero() {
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
pub(super) fn what_is_lifted_needs_somebody_who_pays() {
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
pub(super) fn the_edge_of_a_place_is_found_to_the_ms() {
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
pub(super) fn slices_change_no_bit_of_motion() {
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
pub(super) fn what_is_only_read_is_no_unknown() {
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
pub(super) fn swing() -> Scene {
    let laws = json!([{"id": "swings", "on": ["a"], "do": [
        {"state": "a.x", "by": "a.k*a.y"},
        {"state": "a.y", "by": "-a.k*a.x"}
    ]}]);
    let thing = one(json!({"state": {"x": "1", "y": "0"}, "par": {"k": "1000 s^-1"}}));
    Scene::new(laws, &thing)
}

#[test]
pub(super) fn after_too_many_steps_in_a_day_none_is_below_1_s() {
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
pub(super) fn an_input_cuts_a_step_and_not_the_next_one() {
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

pub(super) fn holds(v: Val, x: f64) -> bool {
    match v {
        Val::Still(y) => x.to_bits() == y.to_bits(),
        Val::Line(l) => l.lo() <= x && x <= l.hi(),
    }
}

// ---- what is sent ----

#[test]
pub(super) fn what_an_event_sends_is_worked_out_from_the_stores_before_it() {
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
pub(super) fn sending(v: &str, when: &str) -> Ahead {
    let laws = json!([
        {"id": "sounds", "on": ["a"], "num": {"s1": "1 s"}, "when": when, "do": [{"send": "hum", "with": {"v": v}}]},
        {"id": "falls", "on": ["a"], "do": [{"state": "a.x", "by": "-a.up"}]}
    ]);
    let thing = one(json!({"state": {"x": "1"}, "par": {"up": "0.001 s^-1"}}));
    Scene::new(laws, &thing).advance(pace(0, 1 << 20), None)
}

#[test]
pub(super) fn a_step_is_short_while_what_is_sent_changes_fast() {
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
pub(super) fn a_step_ends_where_a_row_that_sends_starts_stops_or_jumps() {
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
