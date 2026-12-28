//! Tests of signals without a speed, a place or a number, energy under way and who takes it, and runs that give the same bits however cut.

use super::*;

#[test]
pub(super) fn without_a_speed_it_never_arrives() {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "reads": {"a.wind": "m s^-1"}, "speed": "a.wind"}});
    let mut p = sounder(0.0, "1");
    p["par"]["wind"] = json!("0 m s^-1");
    let nodes = json!({"p": p, "q": hearer(34.0)});
    let mut w = world(carriers, json!([sounds(), hears()]), nodes);
    w.run_to(1_000_000_000).unwrap();
    assert!(w.events().is_empty());
    assert_eq!(on_the_way(&w), 0);
    no_gaps(&w);
}

#[test]
pub(super) fn who_has_no_place_is_not_heard_and_hears_nothing() {
    let nowhere = json!({"state": {"loud": "1"}});
    let deaf = json!({"state": {"hits": "0"}});
    for (p, q, lacks) in [
        (sounder(0.0, "1"), deaf, "t.q"),
        (nowhere, hearer(34.0), "t.p"),
    ] {
        let nodes = json!({"p": p, "q": q});
        let mut w = world(hum(), json!([sounds(), hears()]), nodes);
        w.run_to(10_000).unwrap();
        let gap = format!(
            "carrier hum no place {lacks}: {lacks} has no x, y, z, so nothing can come from it or to it"
        );
        assert_eq!(gaps(&w), [gap]);
        assert!(w.events().is_empty());
    }
}

// ---- energy ----

/// A flash of 4 J out of a store of 10 J, 34 m away from who takes `share` of what arrives.
pub(super) fn flash(share: &str) -> World {
    let carriers =
        json!({"rays": {"sends": {"E": "J"}, "speed": "10 m s^-1", "carries": "energy"}});
    let laws = json!([
        {"id": "flashes", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [
            {"send": "rays", "with": {"E": "a.load"}, "energy": "a.load", "from": "a.held"}
        ]},
        {"id": "takes", "on": ["a"], "event": true, "when": "a.gets.rays.E>0 J", "do": [
            {"energy": format!("{share}*a.gets.rays.E"), "from": "rays", "to": "a.held"}
        ]}
    ]);
    let nodes = json!({
        "p": at(0.0, json!({"par": {"load": "4 J"}, "energy": {"held": "10 J"}})),
        "q": at(34.0, json!({"energy": {"held": "0 J"}}))
    });
    world(carriers, laws, nodes)
}

#[test]
pub(super) fn energy_waits_under_way_until_somebody_takes_it() {
    let mut w = flash("1");
    for (t, sender, way, taker) in [
        (4_999, 10.0, 0.0, 0.0),
        (5_000, 6.0, 4.0, 0.0),
        (8_399, 6.0, 4.0, 0.0),
        (8_400, 6.0, 0.0, 4.0),
        (100_000, 6.0, 0.0, 4.0),
    ] {
        w.run_to(t).unwrap();
        let got = [
            get(&w, "t.p", "held"),
            account(&w, UNDER_WAY),
            get(&w, "t.q", "held"),
        ];
        assert_eq!(got, [sender, way, taker], "at {t} ms");
        closes(&w);
    }
    no_gaps(&w);
}

#[test]
pub(super) fn a_row_whose_value_has_no_number_gives_nothing_and_begins_at_its_ms() {
    // tone rises from -1 by 0.1 in a second, so what is sent has a number from 10 s on.
    let carriers =
        json!({"rays": {"sends": {"P": "W"}, "speed": "10 m s^-1", "carries": "energy"}});
    let laws = json!([
        {"id": "shines", "on": ["a"], "do": [
            {"send": "rays", "with": {"P": "(1+sqrt(a.tone))*1 W"}, "energy": "1 W", "from": "a.held"}
        ]},
        {"id": "rises", "on": ["a"], "do": [{"state": "a.tone", "by": "a.up"}]},
        {"id": "sees", "on": ["a"], "event": true, "when": "a.gets.rays.P>0.5 W", "do": [{"state": "a.hits", "by": "1"}]}
    ]);
    let p = at(
        0.0,
        json!({"state": {"tone": "-1"}, "par": {"up": "0.1 s^-1"}, "energy": {"held": "10 J"}}),
    );
    let mut w = world(carriers, laws, json!({"p": p, "q": hearer(34.0)}));
    w.run_to(9_000).unwrap();
    let there = w.look(9_000).unwrap();
    assert_eq!(get(&there, "t.p", "held"), 10.0);
    assert_eq!(account(&there, UNDER_WAY), 0.0);
    let told = gaps(&there);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("shines@t.p math: "), "{told:?}");

    w.run_to(14_000).unwrap();
    let seen = dates(&w, "sees");
    assert!(
        matches!(seen[..], [t] if (13_400..=13_402).contains(&t)),
        "{seen:?}"
    );
    let there = w.look(14_000).unwrap();
    let held = get(&there, "t.p", "held");
    // Near its end a store gives a little less: at 10 J 1 %.
    assert!((held - 6.0).abs() < 0.1, "{held}");
    closes(&there);
}

#[test]
pub(super) fn to_take_more_than_was_sent_is_a_gap() {
    let mut w = flash("2");
    w.run_to(100_000).unwrap();
    assert_eq!(get(&w, "t.q", "held"), 8.0);
    assert_eq!(account(&w, UNDER_WAY), -4.0);
    let first: Vec<Ms> = w.gaps().map(|g| g.first_ms).collect();
    assert_eq!(first, [8_400]);
    let gap = format!("{UNDER_WAY} overdrawn: more was taken from it than was sent");
    assert_eq!(gaps(&w), [gap]);
    closes(&w);
}

/// 1 W for as long as it runs, and one 10 m away who takes this share of what arrives. The two are stepped apart.
pub(super) fn beam(share: &str, tol: f64) -> World {
    let carriers =
        json!({"rays": {"sends": {"P": "W"}, "speed": "10 m s^-1", "carries": "energy"}});
    let laws = json!([
        {"id": "shines", "on": ["a"], "do": [
            {"send": "rays", "with": {"P": "a.loud*1 W"}, "energy": "a.loud*1 W", "from": "a.held"}
        ]},
        {"id": "warms", "on": ["a"], "do": [{"energy": "a.gain*a.gets.rays.P", "from": "rays", "to": "a.held"}]}
    ]);
    let nodes = json!({
        "p": at(0.0, json!({"par": {"loud": "1"}, "energy": {"held": "1e6 J"}})),
        "q": at(10.0, json!({"par": {"gain": share}, "energy": {"held": "0 J"}}))
    });
    let c = checked(&carriers, &laws, &json!({"t": {"nodes": nodes}}));
    let mut w = World::new(Arc::new(c.book.clone().unwrap()), tol).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    w
}

#[test]
pub(super) fn who_takes_less_than_a_beam_brings_is_no_gap_however_the_steps_lie() {
    for tol in [World::TOLERANCE, 0.001] {
        let mut once = beam("0.9", tol);
        once.run_to(100_000).unwrap();
        let end = once.look(100_000).unwrap();
        no_gaps(&once);
        no_gaps(&end);
        // 99 s of it have arrived.
        let taken = get(&end, "t.q", "held");
        assert!((taken - 89.1).abs() < 0.01, "{taken}");
        closes(&end);
        for at_ms in [999, 1_000, 1_001, 1_500, 5_000, 40_000] {
            let mut w = beam("0.9", tol);
            w.run_to(at_ms).unwrap();
            no_gaps(&w.look(at_ms).unwrap());
            let mut again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
            no_gaps(&again.look(at_ms + 1).unwrap());
            again.run_to(100_000).unwrap();
            assert_eq!(again.save().unwrap(), once.save().unwrap(), "{at_ms} ms");
        }
    }
}

#[test]
pub(super) fn who_takes_more_than_a_beam_brings_is_told_of_when_it_is_too_much() {
    // 1.1 W from 1 s on against 1 W from the start: too much from 11 s on.
    for tol in [World::TOLERANCE, 0.001] {
        let w = beam("1.1", tol);
        no_gaps(&w.look(10_900).unwrap());
        let end = w.look(100_000).unwrap();
        let gap = format!("{UNDER_WAY} overdrawn: more was taken from it than was sent");
        assert_eq!(gaps(&end), [gap]);
        assert!(end.gaps().all(|g| g.first_ms >= 11_000));
        closes(&end);
    }
}

// ---- the same bits ----

/// A sound that fades and stops, calls into it, a node that sends on what it hears, a walker, and flashes with energy.
pub(super) fn crowd(turned: bool) -> (Checked, World) {
    let carriers = json!({
        "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v*(30 m/(r+1 m))"}},
        "ring": {"sends": {"v": "1"}, "speed": "7 m s^-1"},
        "rays": {"sends": {"E": "J"}, "speed": "1000 m s^-1", "carries": "energy"}
    });
    let mut laws = vec![
        json!({"id": "fades", "on": ["a"], "do": [{"state": "a.loud", "by": "-a.up*a.loud"}]}),
        json!({"id": "sounds", "on": ["a"], "when": "a.loud>0.3 and sin(2*pi*w.round)>-0.5", "do": [
            {"send": "hum", "with": {"v": "a.loud*(2+sin(2*pi*w.round))"}}
        ]}),
        json!({"id": "calls", "on": ["a"], "every": "7 s", "at": "3 s", "do": [{"send": "hum", "with": {"v": "a.tone"}}]}),
        json!({"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>4", "do": [{"state": "a.hits", "by": "1"}]}),
        json!({"id": "relays", "on": ["a"], "do": [{"send": "ring", "with": {"v": "a.gets.hum.near*a.gain"}}]}),
        json!({"id": "answers", "on": ["a"], "event": true, "when": "a.gets.ring.v>1", "do": [{"state": "a.ends", "by": "1"}]}),
        json!({"id": "walks", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]}),
        json!({"id": "flashes", "on": ["a"], "every": "11 s", "at": "2 s", "do": [
            {"send": "rays", "with": {"E": "a.load"}, "energy": "a.load", "from": "a.held"}
        ]}),
        json!({"id": "takes", "on": ["a"], "event": true, "when": "a.gets.rays.E>0 J", "do": [
            {"energy": "0.3*a.gets.rays.E", "from": "rays", "to": "a.held"}
        ]}),
    ];
    if turned {
        laws.reverse();
    }
    let nodes = json!({
        "p": at(0.0, json!({"state": {"loud": "1"}, "par": {"up": "0.02 s^-1", "tone": "5"}})),
        "q": at(34.0, json!({"par": {"gain": "3"}, "state": {"hits": "0"}})),
        "r": {
            "state": {"x": "20 m", "ends": "0", "hits": "0"}, "energy": {"held": "0 J"},
            "par": {"y": "3 m", "z": "0 m", "vx": "0.7 m s^-1"}
        },
        "s": at(50.0, json!({"par": {"load": "0.1 J"}, "energy": {"held": "10 J"}}))
    });
    let c = checked(
        &carriers,
        &Value::from(laws),
        &json!({"t": {"nodes": nodes}}),
    );
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    (c, w)
}

#[test]
pub(super) fn slices_looks_openings_and_another_order_of_rows_change_no_bit() {
    let (_, mut once) = crowd(false);
    once.run_to(END_MS).unwrap();
    closes(&once);
    for (law, least) in [
        ("calls", 10),
        ("hears", 10),
        ("answers", 1),
        ("flashes", 5),
        ("takes", 5),
    ] {
        let n = dates(&once, law).len();
        assert!(n >= least, "{law}: {n}");
    }
    let want = once.save().unwrap();

    for turned in [false, true] {
        let (_, mut sliced) = crowd(turned);
        for t in STOPS {
            sliced.run_to(t).unwrap();
            let seen = sliced.look(t + 5_000).unwrap();
            closes(&seen);
            closes(&sliced);
        }
        sliced.run_to(END_MS).unwrap();
        assert_eq!(sliced.save().unwrap(), want, "turned: {turned}");
        assert_eq!(sliced.events(), once.events());

        let (c, mut opened) = crowd(turned);
        let book = Arc::new(c.book.unwrap());
        for t in STOPS {
            opened.run_to(t).unwrap();
            let text = opened.save().unwrap();
            opened = World::load(Arc::clone(&book), &text).unwrap();
            assert_eq!(opened.save().unwrap(), text, "at {t} ms");
        }
        opened.run_to(END_MS).unwrap();
        assert_eq!(opened.save().unwrap(), want, "turned: {turned}");
    }
}

#[test]
pub(super) fn a_look_tells_nobody_anything() {
    let (_, mut w) = crowd(false);
    w.run_to(4_000).unwrap();
    let (before, work) = (w.save().unwrap(), w.work());
    w.look(50_000).unwrap();
    assert_eq!((w.save().unwrap(), w.work()), (before, work));
}
