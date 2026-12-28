//! Tests of outrun sound, odd values, ranges, energy sent and taken, outside nodes and missing words, with helpers for reopening and wind.

use super::*;

/// Either the one who sounds or the one who hears goes east at 20 m/s, twice as fast as the sound, and only what is heard makes the
/// steps short. The way between them is `start` + 20 m/s t.
pub(super) fn runner(start: f64, sender_runs: bool) -> World {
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
pub(super) fn who_outruns_the_sound_hears_what_was_sent_long_ago() {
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
pub(super) fn huge_tiny_and_negative_values_come_as_they_are_sent() {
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
pub(super) fn nothing_is_nothing_with_either_sign() {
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
pub(super) fn values_of_both_signs_add_up_to_nothing() {
    let nodes = json!({"p": sounder(0.0, "2"), "q": hearer(34.0), "r": sounder(68.0, "-2")});
    let mut w = world(&hum(), &json!([sounds(), hears(0.5)]), &nodes);
    assert_eq!(felt(&mut w, 10_000), 0.0);
    // Both are still there: when one stops, the other is heard.
    w.set("t.r", "loud", &Quantity::plain(0.0)).unwrap();
    assert_eq!([13_399, 13_400].map(|t| felt(&mut w, t)), [0.0, 2.0]);
}

#[test]
pub(super) fn a_sum_that_no_number_holds_is_refused_and_stays_so() {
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
pub(super) fn a_value_without_a_number_for_some_time_is_silence_and_a_gap() {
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
pub(super) fn a_range_that_is_left_and_entered_again_is_heard_to_end_and_to_begin() {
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

pub(super) fn rays() -> Value {
    json!({"rays": {"sends": {"E": "J"}, "speed": "10 m s^-1", "carries": "energy"}})
}

/// A flash of `load` at 5 s out of a store of 10 J.
pub(super) fn flashes(load: &str) -> (Value, Value) {
    let law = json!({"id": "flashes", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [
        {"send": "rays", "with": {"E": "a.load"}, "energy": "a.load", "from": "a.held"}
    ]});
    let node = at(
        0.0,
        json!({"par": {"load": load}, "energy": {"held": "10 J"}}),
    );
    (law, node)
}

pub(super) fn takes(amount: &str, when: &str) -> Value {
    json!({"id": "takes", "on": ["a"], "event": true, "when": when, "do": [
        {"energy": amount, "from": "rays", "to": "a.held"}
    ]})
}

/// Who takes, with a number of its own so that the one who flashes does not.
pub(super) fn taker(x: f64, gain: &str) -> Value {
    at(x, json!({"par": {"gain": gain}, "energy": {"held": "0 J"}}))
}

#[test]
pub(super) fn an_empty_store_sends_nothing() {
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
pub(super) fn energy_that_a_beam_out_of_an_empty_store_never_had_is_told_of() {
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
pub(super) fn heat_that_is_not_there_is_not_sent() {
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
pub(super) fn a_row_sends_no_more_than_it_sets_free_and_finds() {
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
pub(super) fn two_who_together_take_more_than_was_sent_are_told_of() {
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
pub(super) fn what_is_taken_before_anything_was_sent_is_told_of() {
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
pub(super) fn who_is_outside_hears_nothing_and_the_law_says_what_it_lacks() {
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
pub(super) fn who_is_outside_sends_only_through_a_link() {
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
pub(super) fn a_carrier_that_nobody_can_send_is_refused_or_is_silent() {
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
pub(super) fn a_word_that_a_carrier_reads_and_nobody_has_is_a_gap() {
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
pub(super) fn again(w: &World) -> World {
    World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap()
}

/// How much wind is felt with the hum at `t.q` at an instant.
pub(super) fn blown(w: &mut World, t: Ms) -> f64 {
    w.run_to(t).unwrap();
    get(w, "t.q", "gets.hum.blown")
}
