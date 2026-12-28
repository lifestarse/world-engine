//! Tests of bound conditions, dates, sums, references, own motion, outside nodes, the length limit and the order of rows.

use super::*;

#[test]
pub(super) fn what_has_a_speed_changes_its_place_in_its_own_island() {
    let pushes = json!({"id": "pushes", "on": ["a"], "do": [{"push": "6 N", "by": "a.held"}]});
    let stands = marks("stands", json!({"instead_of": "pushes"}));
    let mut n = runs("3 m s^-1");
    n["energy"] = json!({"held": "1000 J"});
    n["state"]["mark"] = json!("1");
    let thing = json!({"nodes": {"n": n, "o": runs("-2 m s^-1")}});
    let s = bind(&[pushes, stands], &thing);
    // No law takes the place of the motion itself.
    let want = ["stands@x.n", "~moves@x.n.x", "~moves@x.o.x"];
    assert_eq!(s.keys(), want);
    s.does("~moves@x.o.x", &[(-2.0, "way x.o.x")]);
    assert_eq!(
        s.names(&s.law("~moves@x.o.x").reads),
        BTreeSet::from(["x.o.vx"])
    );
    assert_eq!(s.islands(), [["x.n"], ["x.o"]]);
    let islands: Vec<_> = s.binding.islands.iter().collect();
    assert_eq!(
        (&islands[0].laws[..], &islands[1].laws[..]),
        (&[0, 1][..], &[2][..])
    );
    assert_eq!(s.moving(1), ["x.o.x"]);
    let movers: Vec<&str> = islands[1].movers.iter().map(|m| s.name(m.speed)).collect();
    assert_eq!(movers, ["x.o.vx"]);
}

#[test]
pub(super) fn nothing_changes_what_is_outside() {
    let law = json!({"id": "sets", "on": ["a", "b"], "do": [{"state": "b.mark", "by": "1 s^-1"}]});
    let laws = [law, warms("touch")];
    let mut thing = two(hot(), hot());
    thing["nodes"]["o"]["outside"] = json!(true);
    refused(
        &laws,
        &thing,
        "sets: x.o.mark is outside; nothing changes it",
    );
    // Between two outside nodes there is nobody to complain.
    thing["nodes"]["n"]["outside"] = json!(true);
    let s = bind(&laws, &thing);
    assert!(s.keys().is_empty() && s.islands().is_empty());
    for law in ["sets", "warms"] {
        let because = s.asleep(law, "x.n").because.as_deref();
        assert_eq!(
            because,
            Some("no node inside has a part in it that can change")
        );
    }
}

#[test]
pub(super) fn an_outside_node_without_heat_capacity_has_no_temperature() {
    let thing = two(hot(), json!({"outside": true}));
    let s = bind(&[warms("touch")], &thing);
    assert_eq!(s.lacks("warms", "x.n"), ["b.T"]);
}

#[test]
pub(super) fn dates_are_whole_milliseconds_that_never_change() {
    let rings = |every: &str, at: &str| {
        let event = json!({"every": every, "at": at, "do": [{"state": "a.mark", "by": "1"}]});
        marks("rings", event)
    };
    let mut thing = json!({"nodes": {"n": hot()}});
    thing["nodes"]["n"]["par"] = json!({"wait": "2.5003 s"});
    let s = bind(&[rings("2*a.wait", "a.wait")], &thing);
    let want = Pulse::Dated {
        every_ms: 5001,
        first_ms: 2500,
    };
    assert_eq!(s.law("rings@x.n").pulse, want);
    for (every, at, why) in [
        (
            "a.wait+0*a.age",
            "0 s",
            "every reads something that can change",
        ),
        ("1 s", "a.age", "at reads something that can change"),
        ("a.wait-a.wait", "0 s", "\"every\" must be at least 0.001 s"),
        (
            "1 s",
            "-1*a.wait",
            "\"at\" lies before the start of the world",
        ),
        (
            "1e300*a.wait",
            "0 s",
            "\"every\" is later than the last instant that can be reached",
        ),
        (
            "a.wait/(a.wait-a.wait)*1 s",
            "0 s",
            "every: cannot be computed: a division by zero",
        ),
    ] {
        refused(&[rings(every, at)], &thing, &format!("rings: {why}"));
    }
}

#[test]
pub(super) fn a_sum_goes_over_links_and_leaves_out_who_lacks_the_word() {
    let law = marks(
        "joins",
        json!({
            "let": {"s": "sum(b.mark*l.open)", "m": "most(b.mark, 7)", "d": "least(b.mark, 0)"},
            "do": [{"state": "a.mark", "by": "(s+10*m+100*d)*1 s^-1"}]
        }),
    );
    let mut thing = json!({
        "nodes": {"n": hot(), "o": hot(), "p": hot(), "q": {}, "r": hot()},
        "links": [link("n", "o"), link("p", "n"), link("n", "q")]
    });
    thing["nodes"]["p"]["state"]["mark"] = json!("5");
    let s = bind(&[law], &thing);
    let rate = |n: &str| s.value(&s.law(&format!("joins@x.{n}")).flows[0].rate);
    assert_eq!(rate("n"), 1.0 + 5.0 + 70.0);
    assert_eq!(rate("o"), 1.0 + 70.0);
    // Nobody: the sum is 0, the others give their second input.
    assert_eq!(rate("r"), 70.0);
    assert_eq!(s.lacks("joins", "x.q"), ["a.mark"]);
    // Who is summed over is stepped together.
    assert_eq!(s.islands()[0], ["x.n", "x.o", "x.p"]);

    // What the row itself lacks makes no silent 0.
    let law = marks("joins", json!({"when": "sum(b.mark*a.damp)>1"}));
    let s = bind(&[law], &thing);
    assert_eq!(s.lacks("joins", "x.n"), ["a.damp"]);
    let law = marks("joins", json!({"when": "most(b.mark)>1"}));
    let s = bind(&[law], &thing);
    assert_eq!(s.lacks("joins", "x.r"), ["most: no neighbour has b.mark"]);
}

#[test]
pub(super) fn a_sum_goes_over_those_who_name_me() {
    let counts = marks(
        "counts",
        json!({
            "let": {"n": "sum(1, b.lord)", "far": "most(b.x, b.lord)"},
            "do": [{"state": "a.mark", "by": "(n+far/1 m)*1 s^-1"}]
        }),
    );
    let serf = |x: &str| json!({"par": {"x": x}, "ref": {"lord": "king"}});
    let thing = json!({"nodes": {"king": hot(), "v0": serf("3 m"), "v1": serf("8 m")}});
    let s = bind(std::slice::from_ref(&counts), &thing);
    assert_eq!(s.keys(), ["counts@x.king"]);
    assert_eq!(s.value(&s.law("counts@x.king").flows[0].rate), 10.0);
    let want = ["a.mark", "most: no neighbour has b.x"];
    assert_eq!(s.lacks("counts", "x.v0"), want);

    // There is a distance, but no link that has words.
    let fault = |when: &str| {
        let laws = [marks("counts", json!({"when": when}))];
        let fault = check(&sources(&laws), false)
            .first_fault()
            .map(|e| e.to_string());
        fault.unwrap_or_default()
    };
    assert_eq!(fault("sum(l.far, b.lord)>1 m"), "");
    assert_eq!(
        fault("sum(l.open, b.lord)>1"),
        "counts: l.open: who names a has no link to it; only l.far can be read"
    );
    assert_eq!(
        fault("most(b.mark, b.room)>1"),
        "counts: room (rooms) is not in this build yet"
    );
}

#[test]
pub(super) fn references_are_compared_when_a_law_is_bound() {
    let law = |when: &str| json!({"id": "bows", "on": ["a", "b"], "when": when, "do": [{"state": "a.mark", "by": "1 s^-1"}]});
    let mut thing = two(hot(), hot());
    thing["nodes"]["n"]["ref"] = json!({"lord": "o", "god": "nobody"});
    for (when, want) in [
        ("same(a.lord, b)", true),
        ("same(a.lord, a)", false),
        ("known(a.lord)", true),
        ("known(a.god)", false),
        ("same(a.god, a.god)", false),
        ("known(b.lord)", false),
    ] {
        let s = bind(&[law(when)], &thing);
        assert_eq!(s.law("bows@x.n>x.o/x#0").when, Gate::Fixed(want), "{when}");
    }
}

#[test]
pub(super) fn a_condition_is_taken_apart_and_finds_its_ramps_and_cycles() {
    let law = marks(
        "acts",
        json!({
            "let": {
                "warm": "a.T>300 K or a.mark>=1",
                "f": "if(warm, 1, 2)",
                "unused": "if(a.mark>3, 1, 2)"
            },
            "when": "warm and w.day<0.5 and a.age>1 s",
            "do": [{"state": "a.mark", "by": "f*1 s^-1"}]
        }),
    );
    let thing = json!({"nodes": {"n": hot()}});
    let s = bind(&[law], &thing);
    let l = s.law("acts@x.n");
    let or = |a, b| Gate::Or(vec![Gate::Leaf(a), Gate::Leaf(b)]);
    assert_eq!(
        l.when,
        Gate::And(vec![or(0, 1), Gate::Leaf(2), Gate::Leaf(3)])
    );
    assert_eq!(l.ifs, [or(4, 5)]);
    let of = |f: fn(&we_laws::run::bind::Leaf) -> bool| -> Vec<bool> {
        l.leaves.iter().map(f).collect()
    };
    assert_eq!(of(|x| x.ramp), [true, false, false, false, false, false]);
    assert_eq!(of(|x| x.strict), [true, false, true, true, true, false]);
    assert_eq!(of(|x| x.below), [false, false, true, false, false, false]);
    near(s.value(&l.leaves[0].margin), 98.15);
    near(s.value(&l.leaves[0].size), 698.15);
    assert!(l.reads_time);
    assert_eq!(l.longest_ms, Some(43_200_000));
    assert_eq!(
        s.binding.islands.get(0).unwrap().longest_ms,
        Some(43_200_000)
    );

    // A rate that follows the cycle needs shorter steps.
    let law = marks(
        "acts",
        json!({"do": [{"state": "a.mark", "by": "w.day*1 s^-1"}]}),
    );
    let s = bind(&[law], &thing);
    assert_eq!(s.law("acts@x.n").longest_ms, Some(5_400_000));
}

#[test]
pub(super) fn what_becomes_too_long_at_a_place_is_refused_with_the_reason() {
    let law = marks("joins", json!({"when": "sum(b.mark*b.mark+b.mark)>1"}));
    let mut nodes = serde_json::Map::new();
    let mut links = Vec::new();
    nodes.insert("mid".into(), hot());
    for i in 0..199 {
        let name = format!("p{i}");
        links.push(link("mid", &name));
        nodes.insert(name, hot());
    }
    let thing = json!({"nodes": nodes, "links": links});
    let want = "joins: is too long: 1193 operations, at most 1000";
    refused(&[law], &thing, want);

    // A force that still fits becomes too long together with the speed at which it works.
    let mut thing = thing;
    thing["links"].as_array_mut().unwrap().truncate(166);
    thing["nodes"]["mid"]["state"]["vx"] = json!("1 m s^-1");
    thing["nodes"]["mid"]["energy"] = json!({"held": "1 J"});
    let act = json!({"push": "sum(b.mark*b.mark+b.mark)*6 N", "by": "a.held"});
    let pushes = json!({"id": "pushes", "on": ["a"], "do": [act]});
    let want = "pushes: is too long: 1001 operations, at most 1000";
    refused(&[pushes], &thing, want);
}

#[test]
pub(super) fn the_order_of_rows_changes_nothing() {
    let slides = json!({
        "id": "slides", "on": ["a", "b"], "path": "touch",
        "do": [{"move": "l.open*0.3 kg s^-1", "of": "solid", "from": "a", "to": "b"}]
    });
    let boils = json!({
        "id": "boils", "on": ["a", "b", "r"],
        "do": [{"turn": "l.open*left/4 s", "gas": "b"}]
    });
    let damp = marks("damp", json!({"when": "a.damp>0"}));
    let pushes = json!({
        "id": "pushes", "on": ["a", "b"],
        "do": [{"push": "l.open*6 N", "by": "a.held", "to": "b", "against": "b"}]
    });
    let calls = json!({"id": "calls", "on": ["a"], "do": [
        {"send": "rays", "with": {"P": "a.mark*1 W", "eta": "1"}, "energy": "a.mark*1 W", "from": "a"},
        {"send": "hum", "with": {"v": "a.vx"}}
    ]});
    let hears = marks(
        "hears",
        json!({"when": "a.gets.hum.v>1 m s^-1 or a.gets.tide.low>1"}),
    );
    let mut laws = vec![
        calls,
        hears,
        warms("touch"),
        slides,
        marks("alone", json!({})),
        damp,
        boils,
        pushes,
    ];
    let mut thing = slope("3 m", "1 m");
    for (node, speed) in [("n", "3 m s^-1"), ("o", "1 m s^-1")] {
        thing["nodes"][node]["state"]["vx"] = json!(speed);
    }
    let first = bind(&laws, &thing);
    for _ in 0..laws.len() {
        laws.rotate_left(1);
        let again = bind(&laws, &thing);
        assert!(first.binding == again.binding);
        assert!(first.stores == again.stores && first.places == again.places);
    }
}
