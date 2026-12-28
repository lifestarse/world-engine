//! Tests of mass moved between heights, pushes that are no number, too large or against oneself, payers that run short, and mass in a ring.

use super::*;

/// This test asked until 2026-12-27 that the mass moves where only one height is known, and is told as not counted. The owner decided otherwise
/// (DECISIONS.md, entry 74, "Binding", point 2): mass never changes its height without a booking, so there it stands still, with a gap.
#[test]
pub(super) fn mass_moves_between_two_heights_or_where_none_is_known() {
    let mut book = book_with(
        json!([{"id": "slides", "on": ["a", "b"], "do": [
            {"move": "l.gate*1 kg s^-1", "of": "grit", "from": "a", "to": "b"}
        ]}]),
        json!([]),
    );
    for kind in ["ore", "sand"] {
        book["kinds"][kind]["tags"] = json!(["grit"]);
    }
    for (n, o, without) in [
        (None, Some("100 m"), Some(("n", "a.z"))),
        (Some("100 m"), None, Some(("o", "b.z"))),
        (Some("3 m"), Some("1 m"), None),
        // Neither node knows of heights.
        (None, None, None),
    ] {
        let mut thing = joined(json!({}));
        thing["nodes"]["n"]["stuff"]["sand"] = json!("2 kg");
        for (node, z) in [("n", n), ("o", o)] {
            thing["nodes"][node]["par"] = z.map_or(json!({}), |z| json!({ "z": z }));
        }
        let mut w = world_of(&book, &thing);
        w.run_to(1000).unwrap();
        closes(&w);
        let left = value(&w, "t.n", "kg.ore") + value(&w, "t.n", "kg.sand");
        let all = w.why("t", "slides").unwrap();
        let Some((node, word)) = without else {
            near(left, 3.0, 1e-4);
            assert!(matches!(all[..], [Why::Acts { .. }]), "{all:?}");
            assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
            continue;
        };
        assert_eq!(left, 4.0);
        assert!(
            matches!(&all[..], [Why::Sleeps { lacks, because: None, .. }] if *lacks == [word]),
            "{all:?}"
        );
        // Two kinds would move, and it is told once, from the start.
        assert_eq!(gaps(&w), [unknown_height("slides", node)]);
        assert!(w.gaps().all(|g| g.first_ms == 0));
    }
}

/// 1 kg goes at 0.5 s from `n` to `o`, once in the time that is looked at, on a planet with 9.80665 m/s^2.
pub(super) fn one_kg(mut law: Value, n: &str, o: &str) -> World {
    law["on"] = json!(["a", "b"]);
    law["at"] = json!("0.5 s");
    law["every"] = json!("1000 s");
    let mut book = book_with(json!([law]), json!([]));
    book["world"]["g"] = json!("9.80665 m s^-2");
    let node =
        |z: &str| json!({"stuff": {"ore": "2 kg"}, "energy": {"held": "5000 J"}, "par": {"z": z}});
    let thing = json!({
        "nodes": {"n": node(n), "o": node(o)},
        "links": [{"a": "n", "b": "o", "par": {"lot": "1 kg"}}]
    });
    let mut w = world_of(&book, &thing);
    w.run_to(1000).unwrap();
    assert_eq!(value(&w, "t.o", "kg.ore"), 3.0);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);
    w
}

#[test]
pub(super) fn a_kg_that_goes_up_a_hundred_metres_costs_its_payer_980_665_joules() {
    let law = json!({"id": "lifts", "do": [
        {"move": "l.lot", "of": "ore", "from": "a", "to": "b", "by": "a.held"}
    ]});
    let w = one_kg(law, "0 m", "100 m");
    near(value(&w, "t.n", "held"), 5000.0 - HUNDRED_METRES, 1e-9);
    near(value(&w, "t.n", "height"), HUNDRED_METRES, 1e-9);
    for node in ["t.n", "t.o"] {
        near(value(&w, node, "T"), 300.0, 1e-9);
    }
}

/// The kernel books the fall once, as heat where the mass lands; a law takes its share out of that heat. Nothing is counted twice.
#[test]
pub(super) fn a_law_shares_out_a_fall_that_is_booked_once() {
    let falls = json!({"move": "l.lot", "of": "ore", "from": "a", "to": "b"});
    let works = json!({"energy": "0.8*l.lot*w.g*(a.z-b.z)", "from": "b", "to": "b.held"});
    for (share, acts) in [(0.0, json!([falls])), (0.8, json!([falls, works]))] {
        let law = json!({"id": "falls", "makes_work": "for the test", "do": acts});
        let w = one_kg(law, "100 m", "0 m");
        near(value(&w, "t.n", "height"), -HUNDRED_METRES, 1e-9);
        near(
            value(&w, "t.o", "held"),
            5000.0 + share * HUNDRED_METRES,
            1e-9,
        );
        // 3 kg with 1000 J/(kg K) hold the rest.
        let heat = 3000.0 * (value(&w, "t.o", "T") - 300.0);
        near(heat, (1.0 - share) * HUNDRED_METRES, 1e-6);
        near(value(&w, "t.n", "held"), 5000.0, 1e-9);
        near(value(&w, "t.n", "T"), 300.0, 1e-9);
    }
}

/// Moves ore from `n`, which has no height, to `o`, which has one, and counts besides.
pub(super) fn slides_and_counts() -> Value {
    json!({"id": "slides", "on": ["a", "b"], "do": [
        {"state": "a.mark", "by": "1 s^-1"},
        {"move": "l.gate*1 kg s^-1", "of": "ore", "from": "a", "to": "b"}
    ]})
}

#[test]
pub(super) fn a_law_that_must_not_move_mass_does_nothing_and_is_told_if_nobody_stands_in_for_it() {
    let after = |laws: Value, par: Value| {
        let mut w = world(laws, &joined(par));
        w.run_to(2000).unwrap();
        closes(&w);
        assert_eq!(value(&w, "t.o", "kg.ore"), 2.0);
        w
    };
    // Not one of its actions is done.
    let w = after(json!([slides_and_counts()]), json!({}));
    assert_eq!(value(&w, "t.n", "mark"), 0.0);
    assert_eq!(gaps(&w), [unknown_height("slides", "n")]);

    // It lacks another word too, so it is not meant for this place: `why` lists both, and there is no gap.
    let mut wet = slides_and_counts();
    wet["when"] = json!("a.damp>0");
    let w = after(json!([wet]), json!({}));
    let all = w.why("t", "slides").unwrap();
    assert!(
        matches!(&all[..], [Why::Sleeps { lacks, .. }] if *lacks == ["a.damp", "a.z"]),
        "{all:?}"
    );
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));

    // Another law stands in its place.
    let counts = json!({"id": "counts", "on": ["a", "b"], "instead_of": ["slides"], "do": [
        {"state": "a.mark", "by": "1 s^-1"}
    ]});
    let w = after(json!([slides_and_counts(), counts]), json!({}));
    near(value(&w, "t.n", "mark"), 2.0, 1e-9);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
}

#[test]
pub(super) fn a_height_that_is_not_known_leaves_the_same_bits_however_the_world_is_run() {
    let counts = json!({"id": "counts", "on": ["a"], "do": [{"state": "a.mark", "by": "1 s^-1"}]});
    let thing = joined(json!({}));
    let mut once = world(json!([slides_and_counts(), counts]), &thing);
    once.run_to(3000).unwrap();
    let bits = once.save().unwrap();
    near(value(&once, "t.n", "mark"), 3.0, 1e-9);
    assert_eq!(gaps(&once), [unknown_height("slides", "n")]);

    // The rows in another order, in slices, with looks, and saved and opened on the way.
    let mut w = world(json!([counts, slides_and_counts()]), &thing);
    for at in [0, 1, 700, 1500, 2999] {
        w.run_to(at).unwrap();
        w.look(3000).unwrap();
        w = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
    }
    w.run_to(3000).unwrap();
    assert_eq!(w.save().unwrap(), bits);
    assert!(w.gaps().eq(once.gaps()));
    closes(&w);
}

// ---- motion ----

pub(super) fn moving(ore: &str, vx: &str) -> Value {
    json!({"stuff": {"ore": ore}, "state": {"vx": vx}})
}

/// The energy of motion, J.
pub(super) fn motion(w: &World, node: &str) -> f64 {
    let v = value(w, node, "vx");
    0.5 * value(w, node, "m") * v * v
}

/// A push of this force that the outside pays.
pub(super) fn pushed(force: &str) -> Value {
    json!({"id": "pushes", "on": ["a"], "outside": "for the test", "do": [{"push": force, "by": "w"}]})
}

#[test]
pub(super) fn a_force_that_is_no_number_pushes_nothing_and_is_told() {
    let counts = json!({"id": "counts", "on": ["a"], "do": [{"state": "a.last", "by": "1 s^-1"}]});
    let mut node = moving("2 kg", "3 m s^-1");
    for word in ["mark", "last"] {
        node["state"][word] = json!("0");
    }
    // The root of something below 0, a division by 0, more than any f64.
    for force in [
        "1 N*sqrt(-1-a.mark^2)",
        "(1 N)/a.mark",
        "1 N*exp(1000+a.mark)",
    ] {
        let mut w = world(json!([pushed(force), counts]), &one(node.clone()));
        w.run_to(4000).unwrap();
        assert_eq!(value(&w, "t.a", "vx"), 3.0, "{force}");
        near(value(&w, "t.a", "x"), 12.0, 1e-9);
        // The others go on.
        near(value(&w, "t.a", "last"), 4.0, 1e-9);
        let told = gaps(&w);
        let start = "pushes@t.a math: cannot be computed: ";
        assert!(
            matches!(&told[..], [one] if one.starts_with(start)),
            "{force}: {told:?}"
        );
        closes(&w);
    }
}

#[test]
pub(super) fn a_force_that_no_ledger_holds_changes_nothing() {
    let mut w = world(json!([pushed("1e25 N")]), &one(moving("1 kg", "3 m s^-1")));
    let text = w.save().unwrap();
    for _ in 0..2 {
        // 1e22 m/s after 1 ms would be 5e43 J.
        let e = w.run_to(1000).unwrap_err();
        assert!(is_ledger(&e), "{e}");
        assert_eq!((w.now_ms(), w.save().unwrap() == text), (0, true));
        closes(&w);
    }
}

#[test]
pub(super) fn a_speed_stops_growing_where_the_ledger_ends() {
    // 0.5 x 1 kg x v^2 reaches 2^127 J at 2^64 m/s, 446.7 ms from the start.
    let node = one(moving("1 kg", "1.8e19 m s^-1"));
    let mut w = world(json!([pushed("1e18 N")]), &node);
    let first = w.run_to(1000).unwrap_err();
    assert!(is_ledger(&first), "{first}");
    assert!((440..=446).contains(&w.now_ms()), "{} ms", w.now_ms());
    let v = 1.8e19 + 1e15 * w.now_ms() as f64;
    near(value(&w, "t.a", "vx"), v, 1e-9 * v);
    closes(&w);
    let text = w.save().unwrap();
    assert_eq!(w.run_to(1000).unwrap_err(), first);
    assert_eq!(w.save().unwrap(), text);
    let mut again = World::load(Arc::new(w.book().clone()), &text).unwrap();
    assert_eq!(again.run_to(1000).unwrap_err(), first);
}

#[test]
pub(super) fn two_who_draw_from_one_nearly_empty_payer_share_it() {
    let pulls = |id: &str, sign: &str, gate: &str| {
        json!({"id": id, "on": ["a", "b"], "when": gate, "do": [
            {"push": format!("{sign}l.gate*5 N"), "by": "b.held"}
        ]})
    };
    // One law at two places, and two laws of which each has its own.
    let books = [
        json!([pulls("draws", "", "l.gate>0")]),
        json!([
            pulls("draws", "", "l.gate>0 and a.mark<0.5"),
            pulls("tugs", "-", "l.gate>0 and a.mark>0.5")
        ]),
    ];
    let mut q = moving("1 kg", "0 m s^-1");
    q["state"]["mark"] = json!("1");
    let mut p = moving("1 kg", "0 m s^-1");
    p["state"]["mark"] = json!("0");
    let thing = json!({
        "nodes": {"p": p, "q": q, "s": {"stuff": {"ore": "1 kg"}, "energy": {"held": "1e-6 J"}}},
        "links": [
            {"a": "p", "b": "s", "par": {"gate": "1"}},
            {"a": "q", "b": "s", "par": {"gate": "1"}}
        ]
    });
    for laws in books {
        let mut w = world(laws, &thing);
        let mut before = 1e-6;
        for at in [1, 2, 10, 100, 1000, 10_000, 60_000] {
            w.run_to(at).unwrap();
            assert_eq!(below_zero(&w), Vec::<String>::new());
            let left = value(&w, "t.s", "held");
            assert!((0.0..=before).contains(&left), "{left:e} after {before:e}");
            let (p, q) = (motion(&w, "t.p"), motion(&w, "t.q"));
            near(p, q, 1e-15);
            near(p + q + left, 1e-6, 1e-15);
            closes(&w);
            before = left;
        }
        // They did get some of it: with 5 N both would have 25 J after the first second.
        assert!(before < 5e-7, "{before:e} J are left");
        near(value(&w, "t.s", "T"), 300.0, 1e-9);
    }
}

#[test]
pub(super) fn a_push_against_itself_does_nothing() {
    let laws = json!([{"id": "pulls.its.hair", "on": ["a"], "do": [
        {"push": "50 N", "by": "a.held", "against": "a"}
    ]}]);
    let mut node = moving("2 kg", "3 m s^-1");
    node["energy"] = json!({"held": "1000 J"});
    let mut w = world(laws, &one(node));
    for at in [1, 1000, 60_000] {
        w.run_to(at).unwrap();
        assert_eq!(value(&w, "t.a", "vx"), 3.0);
        assert_eq!(value(&w, "t.a", "held"), 1000.0);
        near(value(&w, "t.a", "T"), 300.0, 1e-9);
        near(value(&w, "t.a", "x"), 0.003 * at as f64, 1e-9);
        closes(&w);
    }
}

#[test]
pub(super) fn an_event_whose_payer_is_short_for_all_of_it_does_nothing_of_it() {
    // The push takes 100 J and the heat 30 J. Each alone could be paid out of 110 J.
    let laws = json!([{"id": "hurls", "on": ["a"], "event": true, "num": {"kick": "20 N s", "heat": "30 J"}, "do": [
        {"push": "kick", "by": "a.held"},
        {"energy": "heat", "from": "a.held", "to": "a"},
        {"state": "a.mark", "by": "1"}
    ]}]);
    let run = |held: &str| {
        let mut node = moving("2 kg", "0 m s^-1");
        node["energy"] = json!({ "held": held });
        node["state"]["mark"] = json!("0");
        let mut w = world(laws.clone(), &one(node));
        w.run_to(1000).unwrap();
        closes(&w);
        w
    };
    let w = run("110 J");
    let now = ["vx", "x", "mark", "held"].map(|word| value(&w, "t.a", word));
    assert_eq!(now, [0.0, 0.0, 0.0, 110.0]);
    near(value(&w, "t.a", "T"), 300.0, 1e-9);
    assert_eq!(events(&w), [(0, "hurls", false)]);
    let told = ["hurls@t.a not done: not done: too little of t.a.E.held"];
    assert_eq!(gaps(&w), told);

    // To the last joule it is done.
    let w = run("130 J");
    let now = ["vx", "mark", "held"].map(|word| value(&w, "t.a", word));
    assert_eq!(now, [10.0, 1.0, 0.0]);
    near(value(&w, "t.a", "T"), 300.015, 1e-9);
    assert_eq!(events(&w), [(0, "hurls", true)]);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
}

/// Mass that goes round between things that move only evens out their speeds. However long the steps get, it must never make motion out of heat.
#[test]
pub(super) fn mass_that_goes_in_a_ring_never_makes_motion() {
    let laws = json!([{"id": "passes", "on": ["a", "b"], "do": [
        {"move": "l.pump", "of": "ore", "from": "a", "to": "b"}
    ]}]);
    let link = |a: &str, b: &str| json!({"a": a, "b": b, "par": {"pump": "0.2 kg s^-1"}});
    let mut thing = json!({
        "nodes": {
            "p": moving("4 kg", "9 m s^-1"), "q": moving("2 kg", "-6 m s^-1"), "r": moving("3 kg", "1 m s^-1")
        },
        "links": [link("p", "q"), link("q", "r"), link("r", "p")]
    });
    thing["nodes"]["p"]["T"] = json!("350 K");
    let nodes = ["t.p", "t.q", "t.r"];
    let sum = |w: &World, of: &dyn Fn(&str) -> f64| -> f64 {
        assert!(gaps(w).is_empty(), "{:?}", gaps(w));
        nodes.iter().map(|n| of(n)).sum()
    };
    let mut w = world(laws, &thing);
    let mut before = 199.5;
    near(sum(&w, &|n| motion(&w, n)), before, 1e-9);
    for s in [1, 5, 10, 30, 60, 100, 200, 300, 1000, 10_000] {
        w.run_to(s * 1000).unwrap();
        closes(&w);
        let seen = w.look(s * 1000).unwrap();
        let momentum = sum(&seen, &|n| value(&seen, n, "m") * value(&seen, n, "vx"));
        near(momentum, 27.0, 1e-6);
        let now = sum(&seen, &|n| motion(&seen, n));
        assert!(now <= before + 1e-6, "{now} J after {before} J, at {s} s");
        // The heat of 4 kg at 350 K and 5 kg at 300 K, and what the motion has lost.
        let heat = sum(&seen, &|n| {
            1000.0 * value(&seen, n, "m") * (value(&seen, n, "T") - 300.0)
        });
        near(heat, 200_000.0 + 199.5 - now, 1e-5);
        before = now;
    }
    // All go with the mean speed: 0.5 x 9 kg x (3 m/s)^2.
    near(before, 40.5, 1e-3);
}
