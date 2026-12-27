//! Stores, nodes, links and references of a running world, through the public interface.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use we_laws::book::Grain;
use we_laws::run::grains::Grains;
use we_laws::run::place::{notice, Places};
use we_laws::run::store::{Owner, SlotId, Sort, StoreRow, Stores};
use we_laws::run::Totals;
use we_laws::thing::Thing;
use we_laws::{check, Book, LawsError, Sources};

const NOW: i64 = 3 * 86_400_000 + 5;

fn book() -> Book {
    let v = json!({
        "world": {"T_air": "288.15 K"},
        "fields": ["height"],
        "motions": {
            "x": {"speed": "vx", "inertia": "m"},
            "turned": {"speed": "spin", "inertia": "I"}
        },
        "words": {
            "x": ["m", "place along x"],
            "vx": ["m s^-1", "speed along x"],
            "turned": ["1", "angle"],
            "spin": ["s^-1", "speed of turning"],
            "I": ["kg m^2", "what resists a turn"],
            "size": ["m", "how long it is"],
            "held": ["J", "what is stored"],
            "open": ["1", "how far it is open"],
            "H": ["1", "a word with an unlucky name"]
        },
        "kinds": {
            "ore": {"of": {"ore": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "brine": {"of": {"brine": 1}, "h": "-2e6 J kg^-1", "c_p": "4000 J kg^-1 K^-1"},
            "dust": {"of": {"dust": 1}, "notice": "0.5 kg"},
            "money": {"unit": "coin", "of": {"coin": 1}}
        }
    });
    let mut s = Sources::default();
    s.add("book", &v.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.book.is_some(), "{:?}", c.first_fault());
    c.book.unwrap()
}

/// The book, places and stores of a world.
struct Site {
    book: Book,
    places: Places,
    stores: Stores,
}

impl Site {
    fn new() -> Site {
        Site {
            book: book(),
            places: Places::default(),
            stores: Stores::default(),
        }
    }
    fn thing(&self, id: &str, v: &Value) -> Thing {
        Thing::read(&self.book, id, v).unwrap()
    }
    fn add(&mut self, id: &str, thing: &Thing) -> Result<(), LawsError> {
        self.places
            .add(&self.book, &mut self.stores, id, thing, NOW)
    }
    fn put(&mut self, id: &str, v: &Value) {
        let thing = self.thing(id, v);
        self.add(id, &thing).unwrap();
    }
    /// Refused with this text, and nothing has changed.
    fn refused(&mut self, id: &str, thing: &Thing, want: &str) {
        let before = (self.places.clone(), self.stores.clone());
        let e = self.add(id, thing).unwrap_err();
        assert_eq!(e.to_string(), want);
        assert!(before == (self.places.clone(), self.stores.clone()));
    }
    fn slot(&self, name: &str) -> SlotId {
        self.stores.find(name).unwrap_or_else(|| panic!("{name}"))
    }
    fn row(&self, name: &str) -> &StoreRow {
        self.stores.row(self.slot(name)).unwrap()
    }
    fn value(&self, name: &str) -> f64 {
        self.stores.value(self.slot(name))
    }
    fn warmth(&self, node: &str) -> Option<f64> {
        self.places.temperature(&self.book, &self.stores, node)
    }
}

fn row(name: &str, sort: Sort, fixed: bool) -> StoreRow {
    StoreRow {
        name: name.to_string(),
        sort,
        owner: Owner::Node("x.n".into()),
        scale: 1.0,
        lo: None,
        hi: None,
        fixed,
    }
}

fn grains(text: &str) -> Grains {
    text.parse().unwrap()
}

fn near(a: f64, b: f64, off: f64) {
    assert!((a - b).abs() <= off, "{a} is not {b}");
}

#[test]
fn a_store_holds_the_amount_of_its_grains() {
    let mut s = Stores::default();
    assert!(s.is_empty());
    let mass = Sort::Kind(Grain::Mass);
    let a = s.open(row("x.n.kg.ore", mass, false), 0.1).unwrap();
    let small = s.open(row("x.n.H", Sort::Energy, false), 1e-19).unwrap();
    let state = s.open(row("x.n.open", Sort::State, false), 0.1).unwrap();
    assert_eq!((s.len(), s.is_empty()), (3, false));
    assert_eq!(s.value(a), 0.1);
    // Two grains, which is not what was asked for.
    assert_eq!(s.value(small), 1.0842021724855044e-19);
    assert_eq!((s.value(state), s.levels.grains[2]), (0.1, Grains::ZERO));

    s.shift(small, grains("-1")).unwrap();
    assert_eq!(s.value(small), 5.421010862427522e-20);
    s.shift(small, grains("-1")).unwrap();
    assert_eq!(s.value(small), 0.0);
    let names: Vec<&str> = s.by_name().map(|(_, r)| r.name.as_str()).collect();
    assert_eq!(names, ["x.n.H", "x.n.kg.ore", "x.n.open"]);
}

#[test]
fn a_store_that_is_there_is_given_unchanged() {
    let mut s = Stores::default();
    let a = s.open(row("x.n.H", Sort::Energy, false), 5.0).unwrap();
    let before = s.clone();
    let mut again = row("x.n.H", Sort::Energy, false);
    again.scale = 7.0;
    assert_eq!(s.open(again, 9.0), Ok(a));
    let e = s.open(row("x.n.H", Sort::State, false), 0.0).unwrap_err();
    assert_eq!(
        e.to_string(),
        "x.n.H: this name already means another store"
    );
    assert_eq!(s, before);
}

#[test]
fn a_fixed_store_books_and_keeps_its_value() {
    let mut s = Stores::default();
    let out = s.open(row("x.o.H", Sort::Energy, true), 5.0).unwrap();
    s.shift(out, grains("7")).unwrap();
    s.shift(out, grains("-10")).unwrap();
    assert_eq!(s.value(out), 5.0);
    assert_eq!(
        s.levels.grains[0],
        Grains::of("", 5.0, Grain::Fine).unwrap()
    );
    assert_eq!(s.levels.booked[&out], grains("-3"));

    let joules = s.energy_account("~out.E.given/hand").unwrap();
    let kind = s
        .kind_account("~out.M.given/hand/ore", Grain::Mass)
        .unwrap();
    assert_eq!(s.energy_account("~out.E.given/hand"), Ok(joules));
    assert_eq!(
        s.kind_account("~out.M.given/hand/ore", Grain::Mass),
        Ok(kind)
    );
    assert!(s.kind_account("~out.E.given/hand", Grain::Mass).is_err());
    let r = s.row(kind).unwrap();
    assert_eq!((&r.owner, r.fixed), (&Owner::Account, true));
    s.shift(kind, grains("-4")).unwrap();
    assert_eq!((s.value(kind), s.levels.booked[&kind]), (0.0, grains("-4")));
}

#[test]
fn on_an_error_no_store_has_changed() {
    let most = grains("3138550867693340381917894711603833208051177722232017256447");
    let mut s = Stores::default();
    let full = s.open(row("x.n.H", Sort::Energy, false), 1.0).unwrap();
    let out = s.open(row("x.o.H", Sort::Energy, true), 1.0).unwrap();
    let state = s.open(row("x.n.open", Sort::State, false), 1.0).unwrap();
    s.shift(out, most).unwrap();
    let before = s.clone();
    for (slot, name) in [(full, "x.n.H"), (out, "x.o.H")] {
        let e = s.shift(slot, most).unwrap_err();
        assert!(matches!(&e, LawsError::Ledger { store, .. } if store == name));
        assert!(e
            .to_string()
            .ends_with("is more than the ledger can hold (1.7e+38)"));
    }
    let e = s.open(row("x.m.H", Sort::Energy, false), 1e39).unwrap_err();
    assert_eq!(
        e.to_string(),
        "x.m.H: 1e+39 is more than the ledger can hold (1.7e+38)"
    );
    assert!(s
        .open(row("x.m.open", Sort::State, false), f64::NAN)
        .is_err());
    let e = s.shift(state, grains("1")).unwrap_err();
    assert_eq!(e.to_string(), "x.n.open: is a state; it is set, not moved");
    let e = s.set_state(full, 2.0).unwrap_err();
    assert_eq!(e.to_string(), "x.n.H: is a store; it is moved, not set");
    assert!(s.set_state(state, f64::INFINITY).is_err());
    let nowhere = SlotId(99);
    assert!(s.shift(nowhere, most).is_err() && s.set_state(nowhere, 1.0).is_err());
    assert!(s.value(nowhere).is_nan() && s.row(nowhere).is_none());
    assert_eq!(s, before);
    s.set_state(state, 0.25).unwrap();
    assert_eq!(s.value(state), 0.25);
}

#[test]
fn a_save_gives_back_the_same_grains() {
    let mut s = Stores::default();
    let n = grains("123456789012345678901234567890");
    let a = s
        .restore(row("x.n.H", Sort::Energy, false), n, 0.0)
        .unwrap();
    let b = s
        .restore(row("x.n.open", Sort::State, false), Grains::ZERO, 0.3)
        .unwrap();
    assert_eq!(*s.levels.grains, [n, Grains::ZERO]);
    assert_eq!((s.value(a), s.value(b)), (n.amount(Grain::Fine), 0.3));
    let before = s.clone();
    for (r, g, x) in [
        (row("x.n.H", Sort::Energy, false), n, 0.0),
        (row("x.n.a", Sort::State, false), n, 0.0),
        (row("x.n.a", Sort::State, false), Grains::ZERO, f64::NAN),
    ] {
        assert!(matches!(s.restore(r, g, x), Err(LawsError::Save(_))));
    }
    assert_eq!(s, before);
}

#[test]
fn a_placed_node_has_its_stores_and_its_heat() {
    let mut w = Site::new();
    w.put(
        "x",
        &json!({"nodes": {
            "n": {
                "stuff": {"ore": "5 kg", "brine": "2 kg", "money": "3000 coin"},
                "energy": {"held": "7000 J", "height": "-2 J"},
                "state": {"open": {"value": "0.5", "scale": 0.25, "min": "0", "max": "1"}},
                "par": {"size": "2 m"}, "T": "300 K", "age": "60 s"
            },
            "o": {"outside": true, "stuff": {"ore": "1e9 kg"}, "energy": {"held": "1 J"}, "state": {"open": "1"}}
        }}),
    );
    let n = &w.places.nodes["x.n"];
    assert_eq!((n.name.as_str(), n.outside, n.age_s), ("x.n", false, 60.0));
    assert_eq!((n.mass0, n.capacity0, n.par["size"]), (7.0, 13000.0, 2.0));
    let pace = &w.places.paces["x.n"];
    assert_eq!((n.born_ms, pace.at_ms), (NOW, NOW));
    assert_eq!((pace.step_ms, pace.day, pace.steps), (1024, 3, 0));

    // brine first: 2 x (-2e6 + 4000 x 1.85) + 5 x 1000 x 1.85
    near(w.value("x.n.H"), -4e6 + 14_800.0 + 9_250.0, 1e-6);
    near(w.warmth("x.n").unwrap(), 300.0, 1e-9);
    near(w.warmth("x.o").unwrap(), 288.15, 1e-9);
    assert_eq!(w.warmth("x.nobody"), None);

    let r = w.row("x.n.H");
    assert_eq!((r.sort, r.scale, r.lo), (Sort::Energy, 1.0, None));
    assert_eq!(r.owner, Owner::Node("x.n".into()));
    let r = w.row("x.n.kg.ore");
    assert_eq!((r.sort, r.lo), (Sort::Kind(Grain::Mass), Some(0.0)));
    assert_eq!(r.scale, 1e-4 * 7.0);
    let r = w.row("x.n.kg.money");
    assert_eq!((r.sort, r.scale), (Sort::Kind(Grain::Fine), 3.0));
    let r = w.row("x.n.E.held");
    assert_eq!((r.scale, r.lo), (7.0, Some(0.0)));
    let r = w.row("x.n.E.height");
    assert_eq!((r.scale, r.lo), (1.0, None));
    let r = w.row("x.n.open");
    assert_eq!(
        (r.sort, r.scale, r.lo, r.hi),
        (Sort::State, 0.25, Some(0.0), Some(1.0))
    );
    for (name, fixed) in [
        ("x.n.H", false),
        ("x.n.kg.ore", false),
        ("x.n.E.held", false),
        ("x.o.H", true),
        ("x.o.kg.ore", true),
        ("x.o.E.held", true),
        ("x.o.open", false),
    ] {
        assert_eq!(w.row(name).fixed, fixed, "{name}");
    }
}

#[test]
fn an_empty_node_has_no_temperature() {
    let mut w = Site::new();
    w.put(
        "x",
        &json!({"nodes": {"n": {}, "p": {"stuff": {"money": "3 coin"}}, "q": {"stuff": {"ore": "1 kg"}}}}),
    );
    assert_eq!((w.warmth("x.n"), w.warmth("x.p")), (None, None));
    near(w.warmth("x.q").unwrap(), 288.15, 1e-9);
    // What is left of it holds less than a billionth of the heat that the whole held.
    let s = w.slot("x.q.kg.ore");
    let gone = Grains::from_amount(-(1.0 - 1e-10), Grain::Mass).unwrap();
    w.stores.shift(s, gone).unwrap();
    assert!(w.stores.value(s) > 0.0);
    assert_eq!(w.warmth("x.q"), None);
}

#[test]
fn a_trace_beside_tons_is_no_crumb() {
    let book = book();
    let (ore, dust, money) = (
        &book.kinds["ore"],
        &book.kinds["dust"],
        &book.kinds["money"],
    );
    assert_eq!(notice(ore, 1e6, 1e6), 1e-4 * 1e6);
    assert_eq!(notice(ore, 1e-3, 1e6), 1e-3 * 1e-3);
    // Nothing there, and a node with nothing in it.
    assert_eq!(notice(ore, 0.0, 1e6), 1e-4 * 1e6);
    assert_eq!(notice(ore, 0.0, 0.0), 1e-4 * 1e-9);
    // What the kind says goes before all.
    assert_eq!(notice(dust, 1e-3, 1e6), 0.5);
    assert_eq!(notice(money, 5000.0, 0.0), 1e-3 * 5000.0);
    assert_eq!(notice(money, 0.5, 0.0), 1e-3 * 0.5);
    assert_eq!(notice(money, 0.0, 0.0), 1e-3);

    let mut w = Site::new();
    w.put(
        "x",
        &json!({"nodes": {"n": {"stuff": {"ore": "1e6 kg", "brine": "0.001 kg"}}}}),
    );
    assert_eq!(w.row("x.n.kg.brine").scale, 1e-3 * 1e-3);
}

#[test]
fn links_and_references_get_full_names() {
    let mut w = Site::new();
    w.put("far", &json!({"nodes": {"n": {}}}));
    // It was written as "x" and is placed as "y": its own nodes are meant, however it calls them.
    let v = json!({
        "nodes": {
            "n": {"ref": {"k": "o", "me": "x.n", "other": "far.n", "who": "nobody", "gone": "z.n"}},
            "o": {"outside": true}, "p": {"outside": true}
        },
        "links": [
            {"a": "o", "b": "n", "c": "p", "par": {"size": "1 m"}, "state": {"open": "0.5"}},
            {"a": "x.n", "b": "far.n"},
            {"a": "o", "b": "p", "c": "n", "state": {"open": "1"}}
        ]
    });
    let thing = w.thing("x", &v);
    w.add("y", &thing).unwrap();
    let refs = &w.places.nodes["y.n"].refs;
    for (word, whom) in [
        ("k", "y.o"),
        ("me", "y.n"),
        ("other", "far.n"),
        ("who", "nobody"),
        ("gone", "z.n"),
    ] {
        assert_eq!(refs[word], whom);
    }
    let l = &w.places.links["y#0"];
    assert_eq!(
        (l.name.as_str(), l.par["size"], l.born_ms),
        ("y#0", 1.0, NOW)
    );
    assert_eq!(
        (l.end("a"), l.end("b"), l.end("c"), l.end("d")),
        (Some("y.o"), Some("y.n"), Some("y.p"), None)
    );
    assert_eq!(l.state["open"], w.slot("y#0.open"));
    assert_eq!(w.value("y#0.open"), 0.5);
    // The first end that is not outside steps it, be it a, b or c.
    for name in ["y#0.open", "y#2.open"] {
        assert_eq!(w.row(name).owner, Owner::Node("y.n".into()), "{name}");
    }
    let of = |node| -> Vec<&str> { w.places.links_of(node).map(|l| l.name.as_str()).collect() };
    assert_eq!(of("y.n"), ["y#0", "y#1", "y#2"]);
    assert_eq!(of("far.n"), ["y#1"]);
}

#[test]
fn what_cannot_be_placed_leaves_no_trace() {
    let mut w = Site::new();
    w.put("x", &json!({"nodes": {"n": {"stuff": {"ore": "1 kg"}}}}));
    // Names that only begin alike are other things.
    w.put("xy", &json!({"nodes": {"n": {}}}));

    let plain = w.thing(
        "t",
        &json!({"nodes": {"a": {"stuff": {"ore": "1 kg"}}, "b": {}}}),
    );
    w.refused(
        "x",
        &plain,
        "thing x: is there already; choose another name",
    );
    w.refused(
        "a.b",
        &plain,
        "thing a.b: \"a.b\" cannot be a name; leave out blanks and . # ~ / > @",
    );

    let both = |link: Value, outside: bool| {
        json!({
            "nodes": {
                "a": {"stuff": {"ore": "1 kg"}, "outside": outside},
                "b": {"outside": outside}
            },
            "links": [{"a": "a", "b": "b"}, link]
        })
    };
    let t = w.thing("t", &both(json!({"a": "a", "b": "none.n"}), false));
    w.refused("t", &t, "t#1: link to unknown node none.n");
    let t = w.thing("t", &both(json!({"a": "a", "b": "b", "c": "x.o"}), false));
    w.refused("t", &t, "t#1: link to unknown node x.o");
    // As "u" both ends are the same node.
    let t = w.thing("t", &both(json!({"a": "a", "b": "u.a"}), false));
    w.refused("u", &t, "u#1: has u.a at both ends");
    let t = w.thing(
        "t",
        &both(json!({"a": "a", "b": "b", "state": {"open": "1"}}), true),
    );
    w.refused(
        "t",
        &t,
        "t#1: has the state open, but all its ends are outside, where nothing changes",
    );

    for (n, want) in [
        (
            json!({"state": {"vx": "1 m s^-1"}}),
            "t.n: without any mass it cannot have the speed vx = 1",
        ),
        (
            json!({"stuff": {"ore": "1 kg"}, "state": {"spin": "0 s^-1"}}),
            "t.n: has the speed spin, but not its inertia I",
        ),
        (
            json!({"state": {"spin": "0 s^-1"}, "par": {"I": "0 kg m^2"}}),
            "t.n: its inertia I is 0; it must be above 0",
        ),
        (
            json!({"state": {"spin": "1 s^-1", "I": "-2 kg m^2"}}),
            "t.n: its inertia I is -2; it must be above 0",
        ),
    ] {
        let t = w.thing("t", &json!({"nodes": {"a": {}, "n": n}}));
        w.refused("t", &t, want);
    }
    let t = w.thing(
        "t",
        &json!({"nodes": {"a": {}, "n": {"state": {"H": "1"}}}}),
    );
    w.refused("t", &t, "t.n: H is a store, not a state");

    // Reading refuses these already; a thing made by a program meets the same border.
    let still = json!({"outside": true, "stuff": {"ore": "1 kg"}, "state": {"vx": "0 m s^-1"}});
    let mut t = w.thing("t", &json!({"nodes": {"a": {}, "n": still}}));
    let n = t.nodes.get_mut("n").unwrap();
    n.state.get_mut("vx").unwrap().value = 1.0;
    w.refused(
        "t",
        &t,
        "t.n: is outside and has the speed vx; nothing moves it",
    );
    let mut t = plain.clone();
    let b = t.nodes.get_mut("b").unwrap();
    b.stuff.insert("ore".into(), 1e30);
    w.refused(
        "t",
        &t,
        "t.b.kg.ore: 1e+30 is more than the ledger can hold (2.48e+27)",
    );
    let mut t = plain.clone();
    let b = t.nodes.get_mut("b").unwrap();
    b.stuff.insert("ore".into(), 1e25);
    b.temperature = Some(1e12);
    w.refused(
        "t",
        &t,
        "t.b.H: 1e+40 is more than the ledger can hold (1.7e+38)",
    );
    let mut t = plain.clone();
    let b = t.nodes.get_mut("b").unwrap();
    b.stuff.insert("cheese".into(), 1.0);
    w.refused("t", &t, "t.b: unknown kind cheese; describe it first");

    w.add("t", &plain).unwrap();
    assert!(w.places.nodes.contains_key("t.b"));
}

#[test]
fn what_has_a_speed_has_a_place_and_energy_of_motion() {
    let placed = |v: &str, spin: &str| {
        let mut w = Site::new();
        w.put(
            "x",
            &json!({"nodes": {
                "n": {"stuff": {"ore": "2 kg"}, "state": {"vx": v}, "par": {"x": "5 m", "size": "1 m"}},
                "p": {"stuff": {"ore": "1 kg"}, "state": {"vx": "0 m s^-1", "x": {"value": "7 m", "scale": 0.5}}},
                "wheel": {"state": {"spin": spin}, "par": {"I": "4 kg m^2"}},
                "empty": {"state": {"vx": "0 m s^-1"}},
                "o": {"outside": true, "state": {"vx": "0 m s^-1"}, "par": {"x": "9 m"}}
            }}),
        );
        w
    };
    let w = placed("3 m s^-1", "2 s^-1");
    // Taken from the numbers, left as it was given, or 0. Metres count from 1 on, all else from 0.01.
    for (name, value, scale) in [
        ("x.n.x", 5.0, 1.0),
        ("x.p.x", 7.0, 0.5),
        ("x.empty.x", 0.0, 1.0),
        ("x.wheel.turned", 0.0, 0.01),
    ] {
        let r = w.row(name);
        assert_eq!((r.sort, r.scale), (Sort::State, scale), "{name}");
        assert_eq!((r.lo, r.hi, r.fixed), (None, None, false), "{name}");
        assert_eq!(w.value(name), value, "{name}");
    }
    let n = &w.places.nodes["x.n"];
    assert_eq!(n.state["x"], w.slot("x.n.x"));
    let par: Vec<&str> = n.par.keys().map(String::as_str).collect();
    assert_eq!(par, ["size"]);
    // What is outside never moves; its place stays a number.
    assert_eq!(w.places.nodes["x.o"].par["x"], 9.0);
    assert_eq!(w.stores.find("x.o.x"), None);

    let sum = |w: &Site| Totals::of(&w.book, &w.places, &w.stores).unwrap();
    let still = placed("0 m s^-1", "0 s^-1");
    let more = sum(&w).minus(&sum(&still)).unwrap();
    // 0.5 x 2 x 3^2 and 0.5 x 4 x 2^2.
    assert_eq!(more.joules, Grains::of("", 17.0, Grain::Fine).unwrap());
    assert!(more.kg.is_zero() && more.parts.is_empty());
}

#[test]
fn a_store_that_a_law_needs_is_made_empty_and_once() {
    let mut w = Site::new();
    w.put(
        "x",
        &json!({"nodes": {"n": {"stuff": {"ore": "10 kg"}}, "o": {"outside": true}}}),
    );
    let Site {
        book,
        places,
        stores,
    } = &mut w;
    let there = places.stuff(book, stores, "x.n", "ore").unwrap();
    assert_eq!(stores.value(there), 10.0);
    let heat = places.temperature(book, stores, "x.n");
    let new = places.stuff(book, stores, "x.n", "brine").unwrap();
    assert_eq!(places.stuff(book, stores, "x.n", "brine"), Ok(new));
    assert_eq!(places.nodes["x.n"].stuff["brine"], new);
    let r = stores.row(new).unwrap();
    assert_eq!(
        (stores.value(new), r.scale, r.fixed),
        (0.0, 1e-4 * 10.0, false)
    );
    assert_eq!(places.temperature(book, stores, "x.n"), heat);

    let up = places.field(book, stores, "x.n", "height").unwrap();
    assert_eq!(places.field(book, stores, "x.n", "height"), Ok(up));
    let r = stores.row(up).unwrap();
    assert_eq!(
        (r.name.as_str(), r.lo, r.scale),
        ("x.n.E.height", None, 1.0)
    );
    let out = places.field(book, stores, "x.o", "height").unwrap();
    assert!(stores.row(out).unwrap().fixed);

    let count = stores.len();
    for (e, want) in [
        (
            places.stuff(book, stores, "x.n", "cheese"),
            "x.n: unknown kind cheese; describe it first",
        ),
        (
            places.stuff(book, stores, "x.z", "ore"),
            "there is no node x.z",
        ),
        (
            places.field(book, stores, "x.n", "held"),
            "x.n: \"held\" is not among the \"fields\" of the book",
        ),
    ] {
        assert_eq!(e.unwrap_err().to_string(), want);
    }
    assert_eq!(stores.len(), count);
}
