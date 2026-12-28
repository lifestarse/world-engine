//! Tests of which nodes hear a carrier, who pays for lifted mass, the motion that mass takes along, and changing inertia.

use super::*;

#[test]
pub(super) fn a_node_hears_a_carrier_with_all_its_values_once_a_law_reads_one() {
    let one = marks("one", json!({"when": "a.gets.tide.loud>1"}));
    let two = marks(
        "two",
        json!({"do": [{"state": "a.mark", "by": "(a.gets.tide.loud+1)*1 s^-1"}]}),
    );
    let thing = json!({"nodes": {"n": hot()}});
    let s = bind(&[one, two], &thing);
    assert_eq!(s.keys(), ["one@x.n", "two@x.n"]);
    let hears = &s.places.nodes["x.n"].gets;
    let carriers: Vec<&String> = hears.keys().collect();
    assert_eq!(carriers, ["tide"]);
    let slots = s.names(hears["tide"].values());
    let want = BTreeSet::from(["x.n.gets.tide.loud", "x.n.gets.tide.low"]);
    assert_eq!(slots, want);

    // Both laws read the same gauge, which says 0 until something arrives.
    let loud = hears["tide"]["loud"];
    let read = s.binding.gauges.iter();
    assert_eq!(read.filter(|g| **g == Gauge::Level(loud)).count(), 1);
    for key in ["one@x.n", "two@x.n"] {
        assert!(s.law(key).reads.contains(&loud), "{key}");
    }
    s.does("two@x.n", &[(1.0, "state x.n.mark")]);
    assert!(!s.binding.waves.contains_key("tide"));
}

#[test]
pub(super) fn an_outside_node_hears_nothing() {
    let when = "b.gets.hum.v>1 m s^-1 and a.gets.hum.v>1 m s^-1 and a.damp>0";
    let hears = marks("hears", json!({"on": ["a", "b"], "when": when}));
    let mut thing = two(hot(), hot());
    thing["nodes"]["o"]["outside"] = json!(true);
    let s = bind(&[hears], &thing);
    assert_eq!(s.lacks("hears", "x.n"), ["a.damp", "b.gets.hum.v"]);
    // A law that sleeps makes nobody hear.
    assert!(s.places.nodes.values().all(|n| n.gets.is_empty()));
}

/// More neighbours than there are rounds.
#[test]
pub(super) fn many_neighbours_are_made_to_hear_in_one_round() {
    let law = marks("joins", json!({"when": "sum(b.gets.hum.v)>1 m s^-1"}));
    let mut nodes = serde_json::Map::new();
    let mut links = Vec::new();
    nodes.insert("mid".into(), hot());
    for i in 0..70 {
        let name = format!("p{i}");
        links.push(link("mid", &name));
        nodes.insert(name, hot());
    }
    let s = bind(&[law], &json!({"nodes": nodes, "links": links}));
    let law = s.law("joins@x.mid");
    let heard = law.reads.iter().filter(|x| s.name(**x).contains(".gets."));
    assert_eq!((heard.count(), law.nodes.len()), (70, 71));
}

/// Ore goes from a to b; `by` pays if it is lifted.
pub(super) fn slides(amount: &str, by: Option<&str>) -> Value {
    let mut act = json!({"move": amount, "of": "ore", "from": "a", "to": "b"});
    if let Some(by) = by {
        act["by"] = json!(by);
    }
    json!({"id": "slides", "on": ["a", "b"], "do": [act]})
}

/// Two nodes at these heights; the first has something to pay with.
pub(super) fn slope(n: &str, o: &str) -> Value {
    let mut thing = two(hot(), hot());
    thing["nodes"]["n"]["par"] = json!({"z": n});
    thing["nodes"]["n"]["energy"] = json!({"held": "1000 J"});
    thing["nodes"]["o"]["par"] = json!({"z": o});
    thing
}

#[test]
pub(super) fn what_falls_warms_where_it_lands_and_what_is_lifted_unpaid_is_told() {
    let ahead = [slides("l.open*0.3 kg s^-1", None)];
    let mut thing = slope("3 m", "1 m");
    let falls = [
        KG,
        WARM,
        (WORK, "x.n.E.height -> x.o.H"),
        (0.0, "x.o.E.height -> x.n.H"),
    ];
    let s = bind(&ahead, &thing);
    s.does(SLIDES, &falls);
    assert_eq!(s.lifts(SLIDES), [0.0, 0.0]);
    let passes = [(2, false, true, true), (3, false, true, true)];
    assert_eq!(s.passes(SLIDES), passes);
    assert!(s.law(SLIDES).loads.is_empty());

    // Upward, and nobody pays: the row holds what is lifted, by the way on and by the way back.
    let s = bind(&ahead, &slope("1 m", "3 m"));
    assert!(s.flows(SLIDES)[2..].iter().all(|(x, _)| *x == 0.0));
    let lifts = s.lifts(SLIDES);
    near(lifts[0], WORK);
    assert_eq!(lifts[1..], [0.0]);
    let s = bind(&[slides("-l.open*0.3 kg s^-1", None)], &thing);
    let lifts = s.lifts(SLIDES);
    assert_eq!(lifts[0], 0.0);
    near(lifts[1], WORK);

    // The field of an outside node is an account.
    thing["nodes"]["o"]["outside"] = json!(true);
    let s = bind(&ahead, &thing);
    let names: Vec<String> = s.flows(SLIDES).into_iter().map(|(_, what)| what).collect();
    assert_eq!(
        names[2..],
        ["x.n.E.height -> x.o.H", "~out.E.height -> x.n.H"]
    );
    assert_eq!(s.islands(), [["x.n"]]);

    // Where only one node has a height, nobody knows what to count: the law sleeps, says so, and makes no store.
    thing["nodes"]["o"] = hot();
    let s = bind(&ahead, &thing);
    assert_eq!(s.lacks("slides", "x.n"), ["b.z"]);
    let [gap] = s.asleep("slides", "x.n").gaps.as_slice() else {
        panic!("{:?}", s.binding.asleep);
    };
    assert_eq!(
        (gap.at.as_str(), gap.sort.as_str()),
        (SLIDES, "no word x.o z")
    );
    assert_eq!(s.stores.find("x.n.E.height"), None);

    // Where neither has one, there are no heights here: nothing is counted, nothing is lacking and no store of a height is made.
    thing["nodes"]["n"] = hot();
    let s = bind(&ahead, &thing);
    s.does(SLIDES, &[KG, WARM]);
    assert!(s.lifts(SLIDES).is_empty() && s.binding.asleep.is_empty());
    assert_eq!(s.stores.find("x.n.E.height"), None);
}

#[test]
pub(super) fn a_payer_lifts_what_goes_up() {
    let paid = |amount: &str| slides(amount, Some("a.held"));
    let s = bind(&[paid("l.open*0.3 kg s^-1")], &slope("1 m", "3 m"));
    // What is lifted is counted for the place where the mass was.
    let on = [
        KG,
        WARM,
        (0.0, "x.n.E.height -> x.o.H"),
        (WORK, "x.n.E.held -> x.n.E.height"),
        (0.0, "x.o.E.height -> x.n.H"),
        (0.0, "x.n.E.held -> x.o.E.height"),
    ];
    s.does(SLIDES, &on);
    assert!(s.lifts(SLIDES).is_empty());
    assert!(s.names(&s.law(SLIDES).stock).contains("x.n.E.held"));

    let s = bind(&[paid("-l.open*0.3 kg s^-1")], &slope("3 m", "1 m"));
    let back = [
        (-KG.0, KG.1),
        (-WARM.0, WARM.1),
        (0.0, "x.n.E.height -> x.o.H"),
        (0.0, "x.n.E.held -> x.n.E.height"),
        (0.0, "x.o.E.height -> x.n.H"),
        (WORK, "x.n.E.held -> x.o.E.height"),
    ];
    s.does(SLIDES, &back);

    // The payer is asked for even where nothing is lifted.
    let mut thing = slope("1 m", "3 m");
    thing["nodes"]["n"]["energy"] = json!({});
    let s = bind(&[paid("l.open*0.3 kg s^-1")], &thing);
    assert_eq!(s.lacks("slides", "x.n"), ["a.held"]);

    // Heat pays only if the law says by what: else the second law looks at it.
    let mut hot = slides("l.open*0.3 kg s^-1", Some("a"));
    for free in [false, true] {
        let s = bind(std::slice::from_ref(&hot), &thing);
        assert_eq!(s.flows(SLIDES)[3].1, "x.n.H -> x.n.E.height");
        let passes = [
            (2, false, true, true),
            (3, true, false, free),
            (4, false, true, true),
            (5, true, false, free),
        ];
        assert_eq!(s.passes(SLIDES), passes);
        hot["makes_work"] = json!("a gas that expands");
    }
}

#[test]
pub(super) fn mass_takes_its_motion_along() {
    let ahead = [slides("l.open*0.3 kg s^-1", None)];
    let mut thing = two(runs("3 m s^-1"), runs("1 m s^-1"));
    let both = [Some("x.n.vx"), Some("x.o.vx")];
    let heats = ["x.n.H", "x.o.H"];
    let s = bind(&ahead, &thing);
    // 0.3 kg/s with 2 m/s more than the 2 kg to which they come.
    let on = [
        KG,
        WARM,
        (0.3, "follow x.o.vx"),
        (0.6, "into x.o.H"),
        (0.0, "follow x.n.vx"),
        (0.0, "into x.n.H"),
    ];
    s.does(SLIDES, &on);
    assert_eq!(s.loads(SLIDES), [(0, 1.0, both, heats)]);
    let passes = [(3, false, true, true), (5, false, true, true)];
    assert_eq!(s.passes(SLIDES), passes);

    let s = bind(&[slides("-l.open*0.3 kg s^-1", None)], &thing);
    let back = [
        (-KG.0, KG.1),
        (-WARM.0, WARM.1),
        (0.0, "follow x.o.vx"),
        (0.0, "into x.o.H"),
        (-0.3, "follow x.n.vx"),
        (0.6, "into x.n.H"),
    ];
    s.does(SLIDES, &back);

    // One stands still: it only gets warm.
    thing["nodes"]["o"] = hot();
    let s = bind(&ahead, &thing);
    let still = [
        KG,
        WARM,
        (0.5 * 0.3 * 9.0, "into x.o.H"),
        (0.0, "follow x.n.vx"),
        (0.0, "into x.n.H"),
    ];
    s.does(SLIDES, &still);
    assert_eq!(s.loads(SLIDES), [(0, 1.0, [both[0], None], heats)]);

    // An empty node does not stop the law.
    thing["nodes"]["o"] = json!({"state": {"vx": "0 m s^-1"}});
    let s = bind(&ahead, &thing);
    near(s.flows(SLIDES)[2].0, 0.3 * 3.0 / 1e-9);
}

#[test]
pub(super) fn each_kind_of_a_tag_is_a_load_of_its_own() {
    let mut act = slides("l.open*0.3 kg s^-1", None);
    act["do"][0]["of"] = json!("solid");
    let mut thing = two(runs("3 m s^-1"), runs("1 m s^-1"));
    thing["nodes"]["n"]["stuff"] = json!({"ore": "2 kg", "clay": "1 kg"});
    let s = bind(&[act], &thing);
    let flows = s.flows(SLIDES);
    assert_eq!(flows.len(), 12);
    for (kind, kg, first) in [("clay", 0.1, 0), ("ore", 0.2, 6)] {
        let what = format!("x.n.kg.{kind} -> x.o.kg.{kind}");
        assert_eq!(flows[first].1, what);
        // Its heat stands at once behind it.
        assert_eq!(flows[first + 1].1, WARM.1);
        near(flows[first + 2].0, kg * 2.0 / 2.0);
        near(flows[first + 3].0, 0.5 * kg * 4.0);
    }
    let loads: Vec<usize> = s.loads(SLIDES).iter().map(|l| l.0).collect();
    assert_eq!(loads, [0, 6]);
}

#[test]
pub(super) fn the_outside_stands_still() {
    let rains = |from: &str, to: &str| {
        json!({
            "id": "rains", "on": ["a"], "outside": "it falls from the sky",
            "do": [{"move": "0.5 kg s^-1", "of": "ore", "from": from, "to": to}]
        })
    };
    let thing = json!({"nodes": {"n": runs("3 m s^-1")}});
    let (key, given) = ("rains@x.n", "~out.E.given/rains");
    let s = bind(&[rains("w", "a")], &thing);
    let on = [
        (0.5, "~out.M.given/rains/ore -> x.n.kg.ore"),
        (5e4, "~out.E.given/rains -> x.n.H"),
        (-0.75, "follow x.n.vx"),
        (2.25, "into x.n.H"),
        (0.0, "into ~out.E.given/rains"),
    ];
    s.does(key, &on);
    let load = (0, 1.0, [None, Some("x.n.vx")], [given, "x.n.H"]);
    assert_eq!(s.loads(key), [load]);
    let s = bind(&[rains("a", "w")], &thing);
    let off = [
        (0.5, "x.n.kg.ore -> ~out.M.given/rains/ore"),
        (5e4, "x.n.H -> ~out.E.given/rains"),
        (2.25, "into ~out.E.given/rains"),
        (0.0, "follow x.n.vx"),
        (0.0, "into x.n.H"),
    ];
    s.does(key, &off);
    let load = (0, 1.0, [Some("x.n.vx"), None], ["x.n.H", given]);
    assert_eq!(s.loads(key), [load]);
}

#[test]
pub(super) fn a_gas_that_goes_to_another_node_takes_its_motion_along() {
    let boils = json!({
        "id": "boils", "on": ["a", "b", "r"],
        "do": [{"turn": "l.open*left/4 s", "gas": "b"}]
    });
    let s = bind(&[boils], &two(runs("3 m s^-1"), json!({})));
    let key = "boils@x.n>x.o/x#0:ore to fume";
    let want = [
        (0.5, "turn"),
        (3e5, "x.n.H -> x.o.H"),
        (2.25, "into x.o.H"),
        (0.0, "follow x.n.vx"),
        (0.0, "into x.n.H"),
    ];
    s.does(key, &want);
    let load = (0, 1.0, [Some("x.n.vx"), None], ["x.n.H", "x.o.H"]);
    assert_eq!(s.loads(key), [load]);
}

#[test]
pub(super) fn an_inertia_that_changes_has_a_payer_for_every_motion_it_carries() {
    let grows = |pays: &str| {
        let act = json!({"state": "a.I", "by": "4 kg m^2 s^-1", "pays": pays});
        json!({"id": "grows", "on": ["a"], "do": [act]})
    };
    let turning = |law: Value| {
        let mut v = rows(&[law]);
        for (word, unit) in [
            ("turned", "1"),
            ("spin", "s^-1"),
            ("tilt", "1"),
            ("tips", "s^-1"),
            ("I", "kg m^2"),
        ] {
            v["words"][word] = json!([unit, "for the tests"]);
        }
        v["motions"]["turned"] = json!({"speed": "spin", "inertia": "I"});
        v["motions"]["tilt"] = json!({"speed": "tips", "inertia": "I"});
        book(&v)
    };
    let mut n = hot();
    n["energy"] = json!({"held": "1000 J"});
    n["state"] = json!({"I": "2 kg m^2", "spin": "3 s^-1", "tips": "1 s^-1"});
    let mut thing = json!({"nodes": {"n": n}});
    let key = "grows@x.n";
    let s = bind_in(turning(grows("a.held")), &thing).unwrap();
    // I v stays, so 0.5 I v^2 gets less while I grows: the payer gets it.
    let want = [
        (-2.0, "follow x.n.tips"),
        (-2.0, "out of x.n.E.held"),
        (-6.0, "follow x.n.spin"),
        (-18.0, "out of x.n.E.held"),
        (4.0, "state x.n.I"),
    ];
    s.does(key, &want);
    let What::State { spins, .. } = &s.law(key).flows[4].what else {
        panic!("no state");
    };
    let spins: Vec<_> = spins
        .iter()
        .map(|x| (s.name(x.speed), s.name(x.pays)))
        .collect();
    let held = "x.n.E.held";
    assert_eq!(spins, [("x.n.tips", held), ("x.n.spin", held)]);
    assert!(s.passes(key).is_empty());
    let s = bind_in(turning(grows("a")), &thing).unwrap();
    let passes = [(1, true, false, false), (3, true, false, false)];
    assert_eq!(s.passes(key), passes);

    // Without a payer: `check` refuses it for every place, and the binding would too.
    let mut book = turning(grows("a.held"));
    for act in &mut book.laws.get_mut("grows").unwrap().acts {
        if let Act::State { pays, .. } = act {
            *pays = None;
        }
    }
    let e = bind_in(book.clone(), &thing).err().unwrap();
    assert_eq!(
        e,
        "grows: a.I is the inertia of a motion; say with \"pays\" which store gives or takes the work of changing it"
    );
    // Where nothing turns nobody has to pay.
    thing["nodes"]["n"]["state"] = json!({"I": "2 kg m^2"});
    let s = bind_in(book, &thing).unwrap();
    s.does(key, &[(4.0, "state x.n.I")]);
}
