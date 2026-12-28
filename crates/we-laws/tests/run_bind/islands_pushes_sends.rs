//! Tests of how islands are joined and solved, what a push pays and pushes back, what a law sends, and the heat a gas takes along.

use super::*;

#[test]
pub(super) fn a_gas_that_goes_to_another_node_takes_its_heat_out_of_the_first() {
    let boils = json!({
        "id": "boils", "on": ["a", "b", "r"],
        "do": [{"turn": "l.open*left/4 s", "gas": "b"}]
    });
    let s = bind(&[boils], &two(hot(), json!({})));
    let key = "boils@x.n>x.o/x#0:ore to fume";
    let law = s.law(key);
    assert_eq!(law.flows.len(), 2);
    near(s.value(&law.flows[0].rate), 0.5);
    let What::Turn { parts, reverse } = &law.flows[0].what else {
        panic!("{law:?}");
    };
    let parts: Vec<_> = parts.iter().map(|p| (s.name(p.slot), p.n, p.kg)).collect();
    assert_eq!(
        parts,
        [("x.o.kg.fume", 1.0, 1.0), ("x.n.kg.ore", -1.0, 1.0)]
    );
    assert!(!reverse);
    // Made in n at 100 K above the zero.
    let (rate, from, to) = s.pair(key, 1);
    near(rate, 0.5 * (5e5 + 1000.0 * 100.0));
    assert_eq!((from, to), ("x.n.H", "x.o.H"));
    assert_eq!(s.names(&law.eats), BTreeSet::from(["x.n.kg.ore"]));
}

#[test]
pub(super) fn laws_join_islands_and_an_outside_node_does_not() {
    let mut thing = json!({
        "nodes": {"n": hot(), "o": hot(), "p": hot(), "q": hot(), "out": hot()},
        "links": [link("n", "o"), link("o", "out"), link("p", "out")]
    });
    thing["nodes"]["out"]["outside"] = json!(true);
    let s = bind(&[warms("touch")], &thing);
    assert_eq!(s.islands(), [vec!["x.n", "x.o"], vec!["x.p"], vec!["x.q"]]);
    let laws: Vec<&[usize]> = s
        .binding
        .islands
        .iter()
        .map(|i| i.laws.as_slice())
        .collect();
    assert_eq!(laws, [&[0, 1][..], &[2], &[]]);

    // Each store that can change has its seat; those of the outside have none.
    for (slot, row) in s.stores.by_name() {
        let seat = s.binding.seats[slot.0 as usize];
        assert_eq!(
            seat.is_none(),
            row.owner == Owner::Node("x.out".into()),
            "{row:?}"
        );
        if let Some(seat) = seat {
            let island = s.binding.islands.get(seat.island).unwrap();
            assert_eq!(island.slots[seat.place], slot);
        }
    }
    let first = s.binding.islands.get(0).unwrap();
    let slots: Vec<&str> = first.slots.iter().map(|x| s.name(*x)).collect();
    let want = [
        "x.n.H",
        "x.n.kg.ore",
        "x.n.mark",
        "x.o.H",
        "x.o.kg.ore",
        "x.o.mark",
    ];
    assert_eq!(slots, want);
    assert_eq!(first.warmth.len(), 2);
    assert_eq!(s.moving(0), ["x.n.H", "x.o.H"]);
    assert!(s.moving(2).is_empty());
    // The temperature of the outside stands in the code as a number.
    let out = s.law("warms@x.o>x.out/x#1").heat[0].to.as_ref().unwrap();
    assert_eq!(out.ops().len(), 1);
    near(s.value(out), 398.15);
}

#[test]
pub(super) fn the_equations_of_a_chain_and_a_star_are_solved_from_the_ends() {
    let nodes = |names: [&str; 4]| -> serde_json::Map<String, Value> {
        names.into_iter().map(|n| (n.to_string(), hot())).collect()
    };
    let chain = json!({
        "nodes": nodes(["n0", "n1", "n2", "n3"]),
        "links": [link("n2", "n1"), link("n0", "n1"), link("n2", "n3")]
    });
    let s = bind(&[warms("touch")], &chain);
    assert_eq!(s.moving(0), ["x.n0.H", "x.n1.H", "x.n2.H", "x.n3.H"]);
    let star = json!({
        "nodes": nodes(["mid", "p0", "p1", "p2"]),
        "links": [link("mid", "p0"), link("p1", "mid"), link("mid", "p2")]
    });
    let s = bind(&[warms("touch")], &star);
    assert_eq!(s.moving(0), ["x.p0.H", "x.p1.H", "x.mid.H", "x.p2.H"]);
}

#[test]
pub(super) fn a_push_binds_only_where_something_moves() {
    let pushes = json!({"id": "pushes", "on": ["a"], "do": [{"push": "1 N", "to": "a"}]});
    let laws = [pushes, marks("alone", json!({}))];
    let s = bind(
        &laws,
        &json!({"nodes": {"n": hot(), "o": runs("3 m s^-1")}}),
    );
    let want = ["alone@x.n", "pushes@x.o", "~moves@x.o.x"];
    assert_eq!(s.keys(), want);
    assert_eq!(s.lacks("pushes", "x.n"), ["a.vx"]);
    s.does("~moves@x.o.x", &[(3.0, "way x.o.x")]);

    // All that is lacking is told, not only the first.
    let pushes = json!({
        "id": "pushes", "on": ["a", "b"],
        "do": [{"push": "l.open*a.damp*1 N", "of": "b", "by": "a.held", "against": "a"}]
    });
    let mut thing = two(runs("3 m s^-1"), runs("0 m s^-1"));
    // An outside node never moves, whatever speed is said of it.
    thing["nodes"]["o"]["outside"] = json!(true);
    let s = bind(&[pushes], &thing);
    assert_eq!(s.lacks("pushes", "x.n"), ["a.damp", "a.held", "b.vx"]);
}

#[test]
pub(super) fn a_push_pays_its_work_and_pushes_back() {
    let pushes = |force: &str| {
        json!({
            "id": "pushes", "on": ["a", "b"],
            "do": [{"push": force, "along": "x", "by": "a.held", "to": "b", "against": "b"}]
        })
    };
    let mut n = runs("3 m s^-1");
    n["energy"] = json!({"held": "1000 J"});
    let mut o = runs("1 m s^-1");
    o["stuff"]["ore"] = json!("4 kg");
    let mut thing = two(n, o);
    let key = "pushes@x.n>x.o/x#0";
    // Force 6 N on 2 kg and on 4 kg; they part with 2 m/s.
    let s = bind(&[pushes("l.open*6 N")], &thing);
    let ahead = [
        (3.0, "push x.n.vx"),
        (-1.5, "follow x.o.vx"),
        (12.0, "out of x.n.E.held"),
        (0.0, "into x.o.H"),
    ];
    s.does(key, &ahead);
    let law = s.law(key);
    let What::Push {
        other,
        by,
        to,
        from_heat,
        ..
    } = &law.flows[0].what
    else {
        panic!("{law:?}");
    };
    assert_eq!(other.map(|x| s.name(x)), Some("x.o.vx"));
    let ends = (s.name(*by), s.name(*to), *from_heat);
    assert_eq!(ends, ("x.n.E.held", "x.o.H", false));
    assert!(law.flows.iter().all(|f| !f.fade));
    assert_eq!(s.passes(key), [(3, false, true, true)]);
    // What pays can run out, and all that is read or changed joins the island.
    assert_eq!(s.names(&law.stock), BTreeSet::from(["x.n.E.held"]));
    let reads = s.names(&law.reads);
    for name in ["x.n.vx", "x.o.vx", "x.n.kg.ore", "x.o.kg.ore", "x.n.E.held"] {
        assert!(reads.contains(name), "{name}: {reads:?}");
    }
    assert_eq!(s.islands(), [["x.n", "x.o"]]);

    let s = bind(&[pushes("-l.open*6 N")], &thing);
    let brakes = [
        (-3.0, "push x.n.vx"),
        (1.5, "follow x.o.vx"),
        (0.0, "out of x.n.E.held"),
        (12.0, "into x.o.H"),
    ];
    s.does(key, &brakes);

    // Against what stands still or is outside there is nobody who gets the push the other way.
    let still = [
        (3.0, "push x.n.vx"),
        (18.0, "out of x.n.E.held"),
        (0.0, "into x.o.H"),
    ];
    thing["nodes"]["o"] = hot();
    let s = bind(&[pushes("l.open*6 N")], &thing);
    s.does(key, &still);
    // Outside, with a speed of 0 and with nothing that has a temperature.
    for o in [runs("0 m s^-1"), json!({})] {
        thing["nodes"]["o"] = o;
        thing["nodes"]["o"]["outside"] = json!(true);
        let s = bind(&[pushes("l.open*6 N")], &thing);
        s.does(key, &still);
        let What::Push { other, .. } = s.law(key).flows[0].what else {
            panic!("no push");
        };
        assert_eq!(other, None);
        assert_eq!(s.islands(), [["x.n"]]);
    }
}

#[test]
pub(super) fn who_pays_a_push_takes_its_heat_if_nobody_else_is_named() {
    let pushes = |act: Value| json!({"id": "pushes", "on": ["a"], "do": [act]});
    let mut n = runs("3 m s^-1");
    n["energy"] = json!({"held": "1000 J"});
    let thing = json!({"nodes": {"n": n}});
    let key = "pushes@x.n";
    let s = bind(&[pushes(json!({"push": "6 N", "by": "a.held"}))], &thing);
    let want = [
        (3.0, "push x.n.vx"),
        (18.0, "out of x.n.E.held"),
        (0.0, "into x.n.E.held"),
    ];
    s.does(key, &want);
    assert!(s.passes(key).is_empty());

    // Heat of a node does no work of itself: nothing comes out of it.
    let rubs = pushes(json!({"push": "-6 N", "to": "a"}));
    let from_heat =
        |s: &Site| matches!(s.law(key).flows[0].what, What::Push { from_heat, .. } if from_heat);
    let s = bind(std::slice::from_ref(&rubs), &thing);
    s.does(key, &[(-3.0, "push x.n.vx"), (18.0, "into x.n.H")]);
    assert!(from_heat(&s));
    assert_eq!(s.passes(key), [(1, false, true, true)]);
    let mut works = rubs;
    works["makes_work"] = json!("a gas that expands");
    let s = bind(&[works], &thing);
    let want = [
        (-3.0, "push x.n.vx"),
        (0.0, "out of x.n.H"),
        (18.0, "into x.n.H"),
    ];
    s.does(key, &want);
    assert!(!from_heat(&s));
    let passes = [(1, true, false, true), (2, false, true, true)];
    assert_eq!(s.passes(key), passes);
}

#[test]
pub(super) fn every_copy_of_a_force_holds_its_choice_and_the_choice_is_looked_for_once() {
    let act = json!({"push": "if(a.mark>0, 6 N, 2 N)", "by": "a.held"});
    let mut n = runs("3 m s^-1");
    n["energy"] = json!({"held": "1000 J"});
    n["state"]["mark"] = json!("1");
    let pushes = json!({"id": "pushes", "on": ["a"], "do": [act]});
    let s = bind(&[pushes], &json!({"nodes": {"n": n}}));
    let law = s.law("pushes@x.n");
    assert_eq!((law.ifs.len(), law.leaves.len()), (1, 1));
    let chooses = |c: &Code| {
        let skips = c.ops().iter().filter(|op| matches!(op, Op::SkipIfNot(_)));
        skips.count()
    };
    assert!(law.flows.iter().all(|f| chooses(&f.rate) == 1));

    // An energy of what is moved may hold one too, and it is looked for once for each way.
    let mut v = rows(&[slides("l.open*0.3 kg s^-1", None)]);
    v["with_mass"][0]["energy"] = json!("if(a.z>b.z, w.g*(a.z-b.z), 0 J kg^-1)");
    let s = bind_in(book(&v), &slope("3 m", "1 m")).unwrap();
    let law = s.law(SLIDES);
    assert_eq!((law.ifs.len(), law.leaves.len()), (2, 2));
    near(s.flows(SLIDES)[2].0, 0.3 * 9.8 * 2.0);
}

#[test]
pub(super) fn a_send_has_its_values_in_the_order_of_their_names_and_its_energy_goes_under_way() {
    let calls = json!({"id": "calls", "on": ["a"], "do": [
        {"state": "a.mark", "by": "1 s^-1"},
        {"send": "rays", "with": {"eta": "a.mark/4", "P": "a.mark*3 W"}, "energy": "a.mark*2 W", "from": "a"},
        {"send": "hum", "with": {"v": "if(a.T>300 K, 5 m s^-1, 1 m s^-1)"}},
        {"send": "rays", "with": {"P": "1 W", "eta": "1"}, "energy": "7 W", "from": "a.held"}
    ]});
    let mut n = hot();
    n["energy"] = json!({"held": "100 J"});
    let s = bind(&[calls], &json!({"nodes": {"n": n}}));
    let key = "calls@x.n";
    s.does(
        key,
        &[
            (1.0, "state x.n.mark"),
            (2.0, "x.n.H -> ~out.E.under way/rays"),
            (7.0, "x.n.E.held -> ~out.E.under way/rays"),
        ],
    );
    // Only heat is a matter of the second law, and what is sent is free of it.
    assert_eq!(s.passes(key), [(1, true, false, true)]);
    let law = s.law(key);
    assert!(law.heat[0].sent);

    let sends: Vec<(&str, Vec<f64>)> = law
        .sends
        .iter()
        .map(|x| {
            let values = x.with.iter().map(|c| s.value(c)).collect();
            (x.carrier.as_str(), values)
        })
        .collect();
    let want = [
        ("rays", vec![3.0, 0.25]),
        ("hum", vec![5.0]),
        ("rays", vec![1.0, 1.0]),
    ];
    assert_eq!(sends, want);
    assert_eq!(law.emitter(2), "calls@x.n!2");
    // A choice in what is sent is looked for.
    assert_eq!((law.ifs.len(), law.leaves.len()), (1, 1));

    // Every carrier with a speed is made ready.
    let waves: Vec<&String> = s.binding.waves.keys().collect();
    assert_eq!(waves, ["hum", "rays"]);
    let names: Vec<&str> = s.binding.waves["rays"]
        .sends
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, ["P", "eta"]);
}

#[test]
pub(super) fn a_send_tells_every_word_it_lacks() {
    let calls = json!({"id": "calls", "on": ["a"], "do": [
        {"send": "rays", "with": {"eta": "a.open", "P": "a.damp*3 W"}, "energy": "a.wait*2 W s^-1", "from": "a.held"}
    ]});
    let s = bind(&[calls], &json!({"nodes": {"n": hot()}}));
    assert!(s.keys().is_empty());
    let want = ["a.damp", "a.held", "a.open", "a.wait"];
    assert_eq!(s.lacks("calls", "x.n"), want);
    // Nothing is opened for a law that sleeps.
    assert_eq!(s.stores.find("~out.E.under way/rays"), None);
}

#[test]
pub(super) fn a_law_that_only_sends_acts_and_what_it_sends_counts_as_read() {
    let calls = |v: &str, more: Value| {
        let act = json!({"send": "hum", "with": {"v": v}});
        let mut law = json!({"id": "calls", "on": ["a", "b"], "do": [act]});
        for (k, v) in more.as_object().unwrap() {
            law[k] = v.clone();
        }
        law
    };
    let key = "calls@x.n>x.o/x#0";
    let cycle = "l.open*b.mark*w.day*2 m s^-1";
    let mut thing = two(hot(), hot());
    let s = bind(&[calls(cycle, json!({}))], &thing);
    let law = s.law(key);
    assert!(law.flows.is_empty() && law.heat.is_empty());
    assert_eq!(s.names(&law.reads), BTreeSet::from(["x.o.mark"]));
    assert!(law.reads_time);
    // Like a rate that reads the cycle: a sixteenth of it.
    assert_eq!(law.longest_ms, Some(5_400_000));
    assert_eq!(s.islands(), [["x.n", "x.o"]]);

    // An event sends once, so only its condition is followed.
    let once = calls(cycle, json!({"event": true, "when": "w.day>0.1"}));
    let s = bind(&[once], &thing);
    assert_eq!(s.law(key).longest_ms, Some(43_200_000));

    // Out of an outside node something is sent only if a node inside has a part in it.
    thing["nodes"]["n"]["outside"] = json!(true);
    let s = bind(&[calls(cycle, json!({}))], &thing);
    assert_eq!(s.law(key).nodes, BTreeSet::from(["x.o".to_string()]));
    // What is constant is no such part, also if it belongs to the node inside.
    thing["nodes"]["o"]["par"] = json!({"open": "2"});
    for v in ["l.open*2 m s^-1", "b.open*2 m s^-1"] {
        let s = bind(&[calls(v, json!({}))], &thing);
        assert!(s.keys().is_empty(), "{v}");
        let because = s.asleep("calls", "x.n").because.as_deref();
        assert_eq!(
            because,
            Some("no node inside has a part in it that can change"),
            "{v}"
        );
    }
}
