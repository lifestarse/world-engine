//! Tests of relayed signals, hearers and senders that move, signals too faint or out of range, and gaps told one by one.

use super::*;

#[test]
pub(super) fn a_node_that_sends_on_what_it_hears_is_heard() {
    let carriers = json!({
        "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
        "ring": {"sends": {"v": "1"}, "speed": "10 m s^-1"}
    });
    let laws = json!([
        sounds(),
        {"id": "relays", "on": ["a"], "do": [{"send": "ring", "with": {"v": "a.gets.hum.v*a.gain"}}]},
        {"id": "answers", "on": ["a"], "event": true, "when": "a.gets.ring.v>0.5", "do": [{"state": "a.ends", "by": "1"}]}
    ]);
    let nodes = json!({
        "p": sounder(0.0, "2"),
        "q": at(34.0, json!({"par": {"gain": "3"}})),
        "r": at(54.0, json!({"state": {"ends": "0"}}))
    });
    let mut w = world(carriers, laws, nodes);
    let felt = |w: &mut World, t: Ms| {
        w.run_to(t).unwrap();
        get(w, "t.r", "gets.ring.v")
    };
    assert_eq!([5_399, 5_400].map(|t| felt(&mut w, t)), [0.0, 6.0]);
    w.run_to(10_000).unwrap();
    w.set("t.p", "loud", &Quantity::plain(0.0)).unwrap();
    assert_eq!([15_399, 15_400].map(|t| felt(&mut w, t)), [6.0, 0.0]);
    assert_eq!(dates(&w, "answers"), [5_400]);
}

// ---- how far, and which way ----

/// `t.q` moves as `moves` says and hears `feel` from the origin. Only what it hears keeps its steps short: none may change the way by more than
/// a quarter, which is 2.5 times the `step` of the carrier.
pub(super) fn walker(moves: Value, feel: &str, y: &str) -> World {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "feel": {"near": feel}}});
    let laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>100", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "moves", "on": ["a"], "do": moves}
    ]);
    let q = json!({
        "state": {"x": "10 m", "y": y, "hits": "0"},
        "par": {"z": "0 m", "vx": "1 m s^-1", "up": "0.05 s^-1"}
    });
    world(carriers, laws, json!({"p": sounder(0.0, "1"), "q": q}))
}

#[test]
pub(super) fn who_walks_away_is_told_anew_by_the_distance() {
    let mut w = walker(json!([{"state": "a.x", "by": "a.vx"}]), "v*(10 m/r)", "0 m");
    let mut all = Vec::new();
    for t in 1..=50 {
        w.run_to(t * 1_000).unwrap();
        let felt = get(&w, "t.q", "gets.hum.near");
        // He was told at most a tenth of the way and one step ago: 1.1 x 1.25.
        let share = felt / (10.0 / (10.0 + t as f64));
        assert!((0.999..1.38).contains(&share), "{share} at {t} s");
        if all.last() != Some(&felt) {
            all.push(felt);
        }
    }
    // Six times as far, by a factor of 1.1 to 1.375 at a time.
    assert!((5..=20).contains(&all.len()), "{all:?}");
    no_gaps(&w);
}

#[test]
pub(super) fn who_walks_around_is_told_anew_by_the_direction() {
    let circle = json!([
        {"state": "a.x", "by": "-a.up*a.y"},
        {"state": "a.y", "by": "a.up*a.x"}
    ]);
    let mut w = walker(circle, "v*dx/r", "0 m");
    let mut all = Vec::new();
    for t in 1..=120 {
        w.run_to(t * 1_000).unwrap();
        // Where he is now, and not at the end of his last step.
        let now = w.look(t * 1_000).unwrap();
        let (x, y) = (get(&now, "t.q", "x"), get(&now, "t.q", "y"));
        let r = math::sqrt(x * x + y * y);
        assert!((r - 10.0).abs() < 0.5, "{r} m at {t} s");
        let felt = get(&w, "t.q", "gets.hum.near");
        // Turned by a tenth and by one step of a quarter since.
        assert!((felt - x / r).abs() < 0.38, "{felt} at {t} s: {x} of {r} m");
        if all.last() != Some(&felt) {
            all.push(felt);
        }
    }
    // 6 rad, 0.1 to 0.35 at a time.
    assert!((15..=70).contains(&all.len()), "{all:?}");
    no_gaps(&w);
}

/// `t.p` sounds at the origin and `t.q` hears 5 km to the west of it and 1 m to the side. Each goes east at its speed in m/s; one with
/// the speed 0 has no speed at all. Nothing else happens, so nothing else makes a step short.
pub(super) fn passers(p_speed: f64, q_speed: f64) -> World {
    let carriers = json!({"hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "feel": {"near": "v*(10 m/r)"}}});
    let laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "moves", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]}
    ]);
    let goes = |mut node: Value, speed: f64| {
        if speed != 0.0 {
            let x = node["par"].as_object_mut().unwrap().remove("x").unwrap();
            node["state"]["x"] = x;
            node["par"]["vx"] = json!(format!("{speed} m s^-1"));
        }
        node
    };
    let mut q = hearer(-5_000.0);
    q["par"]["y"] = json!("1 m");
    let nodes = json!({"p": goes(sounder(0.0, "1"), p_speed), "q": goes(q, q_speed)});
    world(carriers, laws, nodes)
}

#[test]
pub(super) fn who_passes_after_a_long_quiet_time_is_heard() {
    // He is felt as more than 0.5 within 20 m, and must be told of before the two meet.
    for (p_speed, q_speed, near_ms, meet_ms) in [
        (0.0, 1.0, 4_980_000, 5_000_000),
        (-1.0, 0.0, 4_980_000, 5_000_000),
        (-1.0, 1.0, 2_490_000, 2_500_000),
    ] {
        let mut w = passers(p_speed, q_speed);
        w.run_to(10_000_000).unwrap();
        let heard = dates(&w, "hears");
        let [once] = heard[..] else {
            panic!("{heard:?} at {p_speed} and {q_speed} m/s");
        };
        assert!((near_ms..meet_ms).contains(&once), "{once}");
        // Afterwards he is far away again, and is felt so: told at most a tenth of the way and one step of each ago.
        let far = (q_speed - p_speed) * 10_000.0 - 5_000.0;
        let share = get(&w, "t.q", "gets.hum.near") / (10.0 / far);
        assert!((0.999..1.8).contains(&share), "{share}");
        assert!(w.work().0 < 1_000, "{} steps", w.work().0);
        no_gaps(&w);
    }
}

#[test]
pub(super) fn who_goes_by_hears_somebody_who_was_put_in_his_way_at_once() {
    // t.p stands 1000 km away, so t.q makes long steps. At 1000 s an event or a hand puts it 500 m before him.
    let carriers = json!({"hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "feel": {"near": "v*(10 m/r)"}}});
    let mut laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "moves", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]}
    ]);
    let nodes = json!({
        "p": {"state": {"loud": "1", "x": "1e6 m"}, "par": {"y": "0 m", "z": "0 m"}},
        "q": {"state": {"hits": "0", "x": "-5000 m"}, "par": {"y": "1 m", "z": "0 m", "vx": "1 m s^-1"}}
    });
    let check_heard = |w: &World| {
        let heard = dates(w, "hears");
        let [once] = heard[..] else {
            panic!("{heard:?}");
        };
        assert!((1_480_000..1_500_000).contains(&once), "{once}");
        no_gaps(w);
    };

    let mut by_hand = world(carriers.clone(), laws.clone(), nodes.clone());
    by_hand.run_to(1_000_000).unwrap();
    let place = Quantity {
        value: -3_500.0,
        dim: by_hand.book().units.parse("m").unwrap(),
    };
    by_hand.set("t.p", "x", &place).unwrap();
    by_hand.run_to(10_000_000).unwrap();
    check_heard(&by_hand);

    let jumps = json!({"id": "jumps", "on": ["a"], "every": "100000 s", "at": "1000 s", "when": "a.loud>0", "do": [{"state": "a.x", "by": "-1003500 m"}]});
    laws.as_array_mut().unwrap().push(jumps);
    let start = world(carriers, laws, nodes);
    let mut once = start.clone();
    once.run_to(10_000_000).unwrap();
    check_heard(&once);
    let want = once.save().unwrap();
    for t in [999_999, 1_000_000, 1_000_001, 1_300_000] {
        let mut w = start.clone();
        w.run_to(t).unwrap();
        w.look(t + 600_000).unwrap();
        let mut again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
        for w in [&mut w, &mut again] {
            w.run_to(10_000_000).unwrap();
            assert_eq!(w.save().unwrap(), want, "{t} ms");
        }
    }
}

#[test]
pub(super) fn two_who_go_together_do_not_make_steps_short() {
    // One law moves both, so they are stepped together; the way between them stays 10 m.
    let carriers = json!({"hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "feel": {"near": "v*(10 m/r)"}}});
    let laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.hits", "by": "1"}]},
        {"id": "moves", "on": ["a", "b"], "do": [{"state": "a.x", "by": "a.vx"}, {"state": "b.x", "by": "a.vx"}]}
    ]);
    let p = json!({"state": {"loud": "1", "x": "0 m"}, "par": {"y": "0 m", "z": "0 m", "vx": "1 m s^-1"}});
    let q = json!({"state": {"hits": "0", "x": "10 m"}, "par": {"y": "0 m", "z": "0 m"}});
    let t = json!({"nodes": {"p": p, "q": q}, "links": [{"a": "p", "b": "q"}]});
    let c = checked(&carriers, &laws, &json!({ "t": t }));
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(10_000_000).unwrap();
    assert!((get(&w, "t.q", "gets.hum.near") - 1.0).abs() < 1e-6);
    assert!(w.work().0 < 100, "{} steps", w.work().0);
    no_gaps(&w);
}

#[test]
pub(super) fn slices_looks_and_openings_change_no_bit_of_two_who_pass_each_other() {
    // The two are stepped apart, and the way between them hangs on both.
    let mut once = passers(-1.0, 1.7);
    once.run_to(4_000_000).unwrap();
    let want = once.save().unwrap();
    let (mut sliced, mut opened) = (passers(-1.0, 1.7), passers(-1.0, 1.7));
    let book = Arc::new(opened.book().clone());
    // They meet at about 1852 s.
    for t in (0..4_000_000).step_by(37_037) {
        sliced.run_to(t).unwrap();
        sliced.look(t + 50_000).unwrap();
        opened.run_to(t).unwrap();
        opened = World::load(Arc::clone(&book), &opened.save().unwrap()).unwrap();
    }
    sliced.run_to(4_000_000).unwrap();
    opened.run_to(4_000_000).unwrap();
    assert_eq!(sliced.save().unwrap(), want);
    assert_eq!(opened.save().unwrap(), want);
}

#[test]
pub(super) fn what_is_too_faint_is_nothing() {
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v*(10 m/r)^2"}, "least": {"near": 0.5}
    }});
    let laws = json!([
        sounds(),
        {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.1", "do": [{"state": "a.hits", "by": "1"}]}
    ]);
    let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(10.0), "r": hearer(20.0)});
    let mut w = world(carriers, laws, nodes);
    w.run_to(100_000).unwrap();
    assert_eq!(get(&w, "t.q", "gets.hum.near"), 1.0);
    assert_eq!(get(&w, "t.r", "gets.hum.near"), 0.0);
    // Louder: a quarter of 4 comes to the far one. Then it is too faint for him again, after the 2 s that it takes.
    w.set("t.p", "loud", &Quantity::plain(4.0)).unwrap();
    w.run_to(102_000).unwrap();
    assert_eq!(get(&w, "t.r", "gets.hum.near"), 1.0);
    w.set("t.p", "loud", &Quantity::plain(1.0)).unwrap();
    w.run_to(103_999).unwrap();
    assert_eq!(get(&w, "t.r", "gets.hum.near"), 1.0);
    w.run_to(104_000).unwrap();
    assert_eq!(get(&w, "t.r", "gets.hum.near"), 0.0);
    no_gaps(&w);
}

#[test]
pub(super) fn what_is_outside_its_range_is_not_heard_and_a_gap() {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "within": {"v": [0.5, 10]}}});
    let nodes = json!({"p": sounder(0.0, "20"), "q": hearer(34.0)});
    let mut w = world(carriers, json!([sounds(), hears()]), nodes);
    w.run_to(10_000).unwrap();
    let gap = "carrier hum range v t.p: hum: v = 20 is outside 0.5..10, sent by t.p";
    assert_eq!(gaps(&w), [gap]);
    assert_eq!(get(&w, "t.q", "gets.hum.v"), 0.0);
    // Within it all is well, and silence is never outside.
    w.set("t.p", "loud", &Quantity::plain(5.0)).unwrap();
    w.run_to(20_000).unwrap();
    assert_eq!(get(&w, "t.q", "gets.hum.v"), 5.0);
    w.set("t.p", "loud", &Quantity::plain(0.0)).unwrap();
    w.run_to(30_000).unwrap();
    assert_eq!(get(&w, "t.q", "gets.hum.v"), 0.0);
    assert_eq!(gaps(&w), [gap]);
}

#[test]
pub(super) fn a_gap_of_one_hides_none_of_another() {
    // Two who send outside the range, and one who would hear both.
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "within": {"v": [0.5, 10]}}});
    let nodes = json!({"p": sounder(0.0, "20"), "q": hearer(34.0), "r": sounder(50.0, "30")});
    let mut w = world(carriers, json!([sounds(), hears()]), nodes);
    w.run_to(10_000).unwrap();
    let want = [("t.p", 20), ("t.r", 30)].map(|(from, v)| {
        format!("carrier hum range v {from}: hum: v = {v} is outside 0.5..10, sent by {from}")
    });
    assert_eq!(gaps(&w), want);

    // Two hearers without a place.
    let deaf = json!({"state": {"hits": "0"}});
    let nodes = json!({"p": sounder(0.0, "1"), "q": deaf.clone(), "r": deaf});
    let mut w = world(hum(), json!([sounds(), hears()]), nodes);
    w.run_to(10_000).unwrap();
    let want = ["t.q", "t.r"].map(|n| {
        format!(
            "carrier hum no place {n}: {n} has no x, y, z, so nothing can come from it or to it"
        )
    });
    assert_eq!(gaps(&w), want);

    // What is felt has no number, at each of two distances.
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "sqrt(v-2)"}}});
    let hears = json!({"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.hits", "by": "1"}]});
    let nodes = json!({"p": sounder(0.0, "1"), "q": hearer(10.0), "r": hearer(20.0)});
    let mut w = world(carriers, json!([sounds(), hears]), nodes);
    w.run_to(10_000).unwrap();
    let sorts: Vec<&str> = w.gaps().map(|g| g.note.sort.as_str()).collect();
    assert_eq!(sorts, ["math near t.p t.q", "math near t.p t.r"]);
}
