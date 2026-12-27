//! Every refusal of a thing, by its text.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use we_laws::thing::{Thing, MAX_NODES};
use we_laws::{check, Sources};

fn book() -> Value {
    json!({
        "world": {"T_air": "288.15 K"},
        "fields": ["height"],
        "motions": {"x": {"speed": "vx", "inertia": "m"}},
        "words": {
            "x": ["m", "place along x"],
            "vx": ["m s^-1", "speed along x"],
            "size": ["m", "how long it is"],
            "held": ["J", "what is stored"],
            "crowd": ["person", "how many are said to be here"],
            "time_rate": ["1", "how fast time runs"]
        },
        "kinds": {
            "rock": {"of": {"rock": 1}, "h": "0 J kg^-1", "c_p": "1000 J kg^-1 K^-1"},
            "folk": {"unit": "person", "of": {"person": 1}},
            "money": {"unit": "coin", "of": {"coin": 1}}
        }
    })
}

fn read_in(book: &Value, thing: &Value) -> Result<Thing, String> {
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &json!({"x": thing}).to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.book.is_some(), "{:?}", c.first_fault());
    match c.first_fault() {
        Some(e) => Err(e.to_string()),
        None => Ok(c.things["x"].clone()),
    }
}

fn read(thing: &Value) -> Result<Thing, String> {
    read_in(&book(), thing)
}

/// A thing with the node `n` as given, and a second, empty one.
fn with(node: Value) -> Value {
    json!({"nodes": {"n": node, "o": {}}})
}

fn refused(node: Value, want: &str) {
    let e = read(&with(node.clone())).unwrap_err();
    assert_eq!(e, want, "{node}");
}

#[test]
fn a_thing_is_read_with_all_its_parts() {
    let mut v = with(json!({
        "stuff": {"rock": "5 kg", "money": "3 coin"}, "energy": {"held": "7 J", "height": "-2 J"},
        "par": {"size": "2 m"}, "ref": {"k": "o", "far_off": "other.n", "says_so": "nobody"},
        "state": {"x": {"value": "1 m", "scale": 0.5, "min": "0 m", "max": "1 m"}, "vx": "-1 m s^-1"},
        "T": "300 K", "age": "60 s"
    }));
    v["nodes"]["o"] = json!({"outside": true});
    v["links"] = json!([{"a": "n", "b": "o", "c": "other.n", "par": {"size": "1 m"}, "state": {"held": "1 J"}}]);
    let t = read(&v).unwrap();
    let n = &t.nodes["n"];
    assert_eq!((n.stuff["rock"], n.stuff["money"]), (5.0, 3.0));
    assert_eq!((n.energy["held"], n.energy["height"]), (7.0, -2.0));
    assert_eq!(
        (n.par["size"], n.temperature, n.age),
        (2.0, Some(300.0), 60.0)
    );
    assert_eq!((n.state["x"].scale, n.state["x"].max), (0.5, Some(1.0)));
    assert_eq!((n.state["vx"].scale, n.state["vx"].min), (1e-3, None));
    assert_eq!(n.refs["far_off"], "other.n");
    assert!(!n.outside && t.nodes["o"].outside);
    assert_eq!(t.nodes["o"].temperature, None);
    let l = &t.links[0];
    assert_eq!((l.a.as_str(), l.c.as_deref()), ("n", Some("other.n")));
    assert_eq!((l.par["size"], l.state["held"].value), (1.0, 1.0));
}

#[test]
fn unknown_keys_are_named_at_every_level() {
    let known = "it knows stuff, energy, state, par, ref, outside, T, age";
    refused(
        json!({"colour": "red"}),
        &format!("node x.n: the kernel does not know \"colour\"; {known}"),
    );
    let mut v = with(json!({}));
    v["colour"] = json!(1);
    let e = read(&v).unwrap_err();
    assert_eq!(
        e,
        "thing x: the kernel does not know \"colour\"; it knows nodes, links"
    );
    let mut v = with(json!({}));
    v["links"] = json!([{"a": "n", "b": "o", "colour": 1}]);
    let e = read(&v).unwrap_err();
    assert_eq!(
        e,
        "link x#0: the kernel does not know \"colour\"; it knows a, b, c, par, state"
    );
    refused(
        json!({"state": {"size": {"value": "1 m", "colour": 1}}}),
        "state size of x.n: the kernel does not know \"colour\"; it knows value, scale, min, max, about",
    );
}

#[test]
fn what_comes_later_is_refused_by_name() {
    refused(
        json!({"count": 3}),
        "x.n: count (groups) is not in this build yet",
    );
    refused(
        json!({"in": "o"}),
        "x.n: in (rooms) is not in this build yet",
    );
    let want = "x.n: time_rate other than 1 is not in this build yet";
    refused(json!({"par": {"time_rate": "0.5"}}), want);
    refused(json!({"state": {"time_rate": {"value": "2"}}}), want);
    assert!(read(&with(json!({"par": {"time_rate": "1"}}))).is_ok());
}

#[test]
fn nodes_need_a_name_and_there_are_not_too_many() {
    assert_eq!(
        read(&json!({"nodes": {}})).unwrap_err(),
        "thing x: has no node"
    );
    for name in ["a.b", "a#", "a~", "a/b", "a>b", "a@b", "a b", ""] {
        let e = read(&json!({"nodes": {name: {}}})).unwrap_err();
        assert_eq!(
            e,
            format!("x.{name}: \"{name}\" cannot be a name; leave out blanks and . # ~ / > @")
        );
    }
    let many = |n: usize| {
        let nodes: serde_json::Map<String, Value> =
            (0..n).map(|i| (format!("n{i}"), json!({}))).collect();
        read(&json!({ "nodes": nodes }))
    };
    assert_eq!(many(MAX_NODES).unwrap().nodes.len(), MAX_NODES);
    assert_eq!(
        many(MAX_NODES + 1).unwrap_err(),
        "thing x: has 201 nodes; 200 is the most"
    );

    let mut s = Sources::default();
    s.add("book", &book().to_string()).unwrap();
    s.add("things", &json!({"a b": {"nodes": {"n": {}}}}).to_string())
        .unwrap();
    let e = check(&s, false).first_fault().unwrap().to_string();
    assert!(e.starts_with("thing a b: \"a b\" cannot be a name"), "{e}");
}

#[test]
fn stuff_must_be_known_in_its_unit_and_within_the_ledger() {
    refused(
        json!({"stuff": {"cheese": "1 kg"}}),
        "x.n: unknown kind cheese; describe it first",
    );
    refused(
        json!({"stuff": {"money": "5 kg"}}),
        "x.n: money: 5 kg has unit kg, needs coin",
    );
    refused(
        json!({"stuff": {"rock": "-1 kg"}}),
        "x.n: less than nothing of rock",
    );
    refused(
        json!({"stuff": {"rock": "1e30 kg"}}),
        "x.n: rock: 1e+30 is more than the ledger can hold (2.48e+27)",
    );
    refused(
        json!({"energy": {"held": "1e39 J"}}),
        "x.n: held: 1e+39 is more than the ledger can hold (1.7e+38)",
    );
    refused(
        json!({"stuff": {"rock": "1e25 kg"}, "T": "1e12 K"}),
        "x.n: heat: 1e+40 is more than the ledger can hold (1.7e+38)",
    );
}

#[test]
fn a_word_must_be_explained_and_given_once_in_its_unit() {
    let odd = "x.n: no word \"odd\" in the book; add it to \"words\" with its unit and meaning";
    refused(json!({"par": {"odd": "1"}}), odd);
    refused(json!({"state": {"odd": "1"}}), odd);
    refused(json!({"energy": {"odd": "1 J"}}), odd);
    refused(
        json!({"par": {"size": "1 kg"}}),
        "x.n: size is kg, the book says m (how long it is)",
    );
    refused(
        json!({"par": {"size": "big"}}),
        "x.n: size: \"big\" is not a number with a unit; a text belongs in ref",
    );
    refused(
        json!({"energy": {"size": "1 m"}}),
        "x.n: size is m in the book; a store of energy is in J",
    );
    refused(
        json!({"energy": {"held": "-1 J"}}),
        "x.n: less than nothing of held",
    );
    refused(
        json!({"energy": {"height": "1 m"}}),
        "x.n: height: 1 m has unit m, needs kg m^2 s^-2",
    );
    refused(
        json!({"par": {"size": "1 m"}, "state": {"size": "1 m"}}),
        "x.n: size is given under par and under state; one of them must go",
    );
    refused(
        json!({"par": {"vx": "1 m s^-1"}, "state": {"vx": "1 m s^-1"}}),
        "x.n: vx is given under par and under state; one of them must go",
    );
    refused(
        json!({"par": {"T": "300 K"}}),
        "x.n: \"T\" is worked out by the kernel; it cannot be given",
    );
}

#[test]
fn what_is_kept_is_no_state() {
    for (name, value) in [
        ("rock", "1 kg"),
        ("heat", "1 J"),
        ("T", "1 K"),
        ("height", "1 J"),
    ] {
        refused(
            json!({"state": {name: value}}),
            &format!("x.n: {name} is a store, not a state"),
        );
    }
    refused(
        json!({"state": {"crowd": "1000 person"}}),
        "x.n: crowd counts something that is kept; describe a kind and put it under stuff, or say \
         \"about\": true if it only speaks of them",
    );
    let rumour = json!({"state": {"crowd": {"value": "1000 person", "about": true}}});
    assert_eq!(
        read(&with(rumour)).unwrap().nodes["n"].state["crowd"].value,
        1000.0
    );
}

#[test]
fn a_state_stays_inside_its_own_range() {
    let size = |rest: Value| {
        let mut v = json!({"value": "2 m"});
        for (k, x) in rest.as_object().unwrap() {
            v[k.as_str()] = x.clone();
        }
        json!({"state": {"size": v}})
    };
    refused(
        size(json!({"max": "1 m"})),
        "x.n: size = 2 is outside its own range -inf..1",
    );
    refused(
        size(json!({"min": "3 m"})),
        "x.n: size = 2 is outside its own range 3..inf",
    );
    refused(
        size(json!({"min": 0})),
        "x.n: min of size: 0 has unit 1, needs m",
    );
    refused(
        size(json!({"scale": 0})),
        "x.n: the scale of size must be above 0",
    );
    refused(size(json!({"scale": "1 m"})), "x.n: scale must be a number");
    refused(
        json!({"state": {"size": {"scale": 1}}}),
        "x.n: missing value",
    );
}

#[test]
fn temperature_and_age_are_not_negative() {
    refused(json!({"T": "-1 K"}), "x.n: T is below 0");
    refused(json!({"T": "20"}), "x.n: T: 20 has unit 1, needs K");
    refused(json!({"age": "-1 s"}), "x.n: age is below 0");
    let mut airless = book();
    airless["world"] = json!({});
    let mut node = json!({"stuff": {"rock": "1 kg"}});
    let e = read_in(&airless, &json!({"nodes": {"n": node}})).unwrap_err();
    assert_eq!(e, "x.n: give it a T; the world has no T_air");
    node["T"] = json!("3 K");
    assert!(read_in(&airless, &json!({"nodes": {"n": node}})).is_ok());
    // What holds nothing needs none.
    assert!(read_in(&airless, &json!({"nodes": {"n": {}}})).is_ok());
}

#[test]
fn a_t_that_would_be_lost_is_refused() {
    for node in [
        json!({"T": "290 K"}),
        json!({"outside": true, "T": "290 K"}),
        json!({"stuff": {"money": "3 coin"}, "T": "290 K"}),
        json!({"stuff": {"rock": "0 kg"}, "T": "290 K"}),
    ] {
        refused(
            node,
            "x.n: has a T, but holds nothing that can have a temperature; give it stuff with c_p",
        );
    }
}

#[test]
fn what_is_outside_does_not_move() {
    refused(
        json!({"outside": true, "state": {"vx": "1 m s^-1"}}),
        "x.n: is outside and has a speed vx other than 0; nothing can push what nothing changes",
    );
    // Standing still may be said.
    let still = read(&with(json!({"outside": true, "state": {"vx": "0 m s^-1"}}))).unwrap();
    assert_eq!(still.nodes["n"].state["vx"].value, 0.0);
    assert!(read(&with(json!({"outside": true, "par": {"x": "1 m"}}))).is_ok());
}

#[test]
fn references_are_texts_with_a_free_name() {
    for name in ["says", "from"] {
        refused(
            json!({"ref": {name: "o"}}),
            &format!("x.n: a reference must not be called {name}; signals use that word"),
        );
    }
    refused(
        json!({"ref": {"k": 5}}),
        "x.n: k: a reference must be a text",
    );
}

#[test]
fn a_link_joins_two_nodes_that_are_there() {
    let link = |l: Value| {
        let mut v = with(json!({}));
        v["links"] = json!([{"a": "n", "b": "o"}, l]);
        read(&v)
    };
    for (l, want) in [
        (json!({"a": "n", "b": "p"}), "x#1: link to unknown node p"),
        (
            json!({"a": "n", "b": "x.p"}),
            "x#1: link to unknown node x.p",
        ),
        (json!({"a": "n", "b": "y."}), "x#1: link to unknown node y."),
        (
            json!({"a": "n", "b": "o", "c": "p"}),
            "x#1: link to unknown node p",
        ),
        (json!({"a": "n"}), "x#1: a link needs two ends, a and b"),
        (json!({"b": "n"}), "x#1: a link needs two ends, a and b"),
        (json!({"a": "n", "b": "n"}), "x#1: has n at both ends"),
        (json!({"a": "n", "b": "x.n"}), "x#1: has n at both ends"),
        (json!({"a": "n", "b": 5}), "x#1: b must be a text"),
        (
            json!({"a": "n", "b": "o", "par": {"odd": "1"}}),
            "x#1: no word \"odd\" in the book; add it to \"words\" with its unit and meaning",
        ),
        (
            json!({"a": "n", "b": "o", "par": {"far": "1 m"}}),
            "x#1: \"far\" is worked out by the kernel; it cannot be given",
        ),
        (
            json!({"a": "n", "b": "o", "state": {"age": "1 s"}}),
            "x#1: age is a store, not a state",
        ),
    ] {
        assert_eq!(link(l).unwrap_err(), want);
    }
    // Whether another thing has this node is told by `check`, when all files are read.
    assert_eq!(
        link(json!({"a": "n", "b": "y.p"})).unwrap().links[1].b,
        "y.p"
    );
}

#[test]
fn a_link_to_another_thing_is_looked_for_when_all_files_are_read() {
    let to = |b: &str| json!({"nodes": {"n": {}}, "links": [{"a": "n", "b": b}]});
    let sound = json!({"nodes": {"n": {}}});
    let broken = json!({"nodes": {"n": {"stuff": {"dust": "1 kg"}}}});
    for (far, y, fault, note) in [
        ("y.n", &sound, None, None),
        ("y.p", &sound, Some("x#0: link to unknown node y.p"), None),
        (
            "z.n",
            &sound,
            None,
            Some("x#0: no thing z in these files, so nobody has looked for its node n"),
        ),
        (
            "y.n",
            &broken,
            Some("x#0: cannot be checked: thing y is refused"),
            None,
        ),
    ] {
        let mut s = Sources::default();
        s.add("book", &book().to_string()).unwrap();
        s.add("things", &json!({"x": to(far), "y": y}).to_string())
            .unwrap();
        let c = check(&s, false);
        let x = c.rows.iter().find(|r| r.sort == "thing" && r.id == "x");
        let x = x.unwrap();
        let faults: Vec<String> = x.faults.iter().map(ToString::to_string).collect();
        assert_eq!(faults, Vec::from_iter(fault), "{far}");
        assert_eq!(x.notes, Vec::from_iter(note), "{far}");
        assert_eq!(c.things.contains_key("x"), fault.is_none(), "{far}");
    }
}
