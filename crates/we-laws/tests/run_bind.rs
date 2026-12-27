//! Which law acts where, what the others lack, and what is stepped together, through the public interface.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::collections::BTreeSet;
use we_laws::expr::run::{Env, Stop};
use we_laws::expr::{run, Code};
use we_laws::run::bind::{Asleep, Binding, Bound, Gate, Pulse, What};
use we_laws::run::gauge::Reader;
use we_laws::run::place::Places;
use we_laws::run::store::{Owner, SlotId, Sort, StoreRow, Stores};
use we_laws::thing::Thing;
use we_laws::{check, Book, Sources};

/// A book with these laws, in this order.
fn sources(laws: &[Value]) -> Sources {
    let mut v = json!({
        "world": {"T_air": "288.15 K", "c": "299792458 m s^-1", "g": "9.8 m s^-2"},
        "cycles": {"day": "86400 s"},
        "fields": ["height"],
        "motions": {"x": {"speed": "vx", "inertia": "m"}},
        "with_mass": [{"store": "height", "energy": "w.g*(a.z-b.z)"}],
        "words": {
            "x": ["m", "place along x"],
            "y": ["m", "place along y"],
            "z": ["m", "height"],
            "vx": ["m s^-1", "speed along x"],
            "held": ["J", "what is stored"],
            "open": ["1", "how far it is open"],
            "k": ["W K^-1", "heat that goes through per degree"],
            "mark": ["1", "for the tests"],
            "damp": ["1", "how wet it is"],
            "wait": ["s", "time between two dates"]
        },
        "kinds": {
            "ore": {"of": {"ore": 1}, "c_p": "1000 J kg^-1 K^-1", "tags": ["solid"]},
            "clay": {"of": {"clay": 1}, "c_p": "500 J kg^-1 K^-1", "tags": ["solid"]},
            "resin": {"of": {"resin": 1}, "h": "-1e6 J kg^-1"},
            "fume": {
                "of": {"ore": 1}, "h": "5e5 J kg^-1", "c_p": "1000 J kg^-1 K^-1",
                "gas": true, "M": "0.05 kg mol^-1"
            }
        },
        "reactions": [
            {"id": "ore to fume", "turn": {"ore": -1, "fume": 1}, "by": ["boils"]}
        ],
        "carriers": {"hum": {"sends": {"v": "m s^-1"}, "speed": "w.c"}},
        "laws": laws,
    });
    if !laws.iter().any(|l| l["id"] == "boils") {
        v["reactions"] = json!([]);
    }
    let mut s = Sources::default();
    s.add("book", &v.to_string()).unwrap();
    s
}

fn book(laws: &[Value]) -> Book {
    let c = check(&sources(laws), false);
    assert!(c.book.is_some(), "{:?}", c.first_fault());
    c.book.unwrap()
}

/// A bound world. The stores stand at the instant 5 s after its start.
struct Site {
    places: Places,
    stores: Stores,
    book: Book,
    binding: Binding,
}

fn placed(laws: &[Value], thing: &Value) -> (Book, Places, Stores) {
    let book = book(laws);
    let (mut places, mut stores) = (Places::default(), Stores::default());
    let thing = Thing::read(&book, "x", thing).unwrap();
    places.add(&book, &mut stores, "x", &thing, 0).unwrap();
    (book, places, stores)
}

fn try_bind(laws: &[Value], thing: &Value) -> Result<Site, String> {
    let (book, mut places, mut stores) = placed(laws, thing);
    let binding = Binding::make(&book, &mut places, &mut stores).map_err(|e| e.to_string())?;
    Ok(Site {
        places,
        stores,
        book,
        binding,
    })
}

fn bind(laws: &[Value], thing: &Value) -> Site {
    try_bind(laws, thing).unwrap()
}

fn refused(laws: &[Value], thing: &Value, want: &str) {
    match try_bind(laws, thing) {
        Ok(s) => panic!("bound: {:?}", s.keys()),
        Err(e) => assert_eq!(e, want),
    }
}

impl Site {
    fn keys(&self) -> Vec<&str> {
        self.binding.laws.iter().map(|l| l.key.as_str()).collect()
    }
    fn law(&self, key: &str) -> &Bound {
        let found = self.binding.laws.iter().find(|l| l.key == key);
        found.unwrap_or_else(|| panic!("{key} is not among {:?}", self.keys()))
    }
    fn asleep(&self, law: &str, a: &str) -> &Asleep {
        let mut all = self.binding.asleep.iter();
        all.find(|s| s.law == law && s.site.a == a)
            .unwrap_or_else(|| panic!("{law} at {a}: {:?}", self.binding.asleep))
    }
    fn lacks(&self, law: &str, a: &str) -> &[String] {
        &self.asleep(law, a).lacks
    }
    fn name(&self, s: SlotId) -> &str {
        &self.stores.row(s).unwrap().name
    }
    fn names<'a>(&self, all: impl IntoIterator<Item = &'a SlotId>) -> BTreeSet<&str> {
        all.into_iter().map(|s| self.name(*s)).collect()
    }
    fn value(&self, code: &Code) -> f64 {
        run(&self.book.library, code, self, &[], &mut Vec::new()).unwrap()
    }
    /// The rate of a flow and the names of its two ends.
    fn pair(&self, key: &str, flow: usize) -> (f64, &str, &str) {
        let f = &self.law(key).flows[flow];
        let What::Pair { from, to, .. } = &f.what else {
            panic!("{f:?}");
        };
        (self.value(&f.rate), self.name(*from), self.name(*to))
    }
    /// The names of the nodes of each island.
    fn islands(&self) -> Vec<Vec<&str>> {
        let names = |i: usize| {
            let nodes = self.binding.islands[i].nodes.iter();
            nodes.map(String::as_str).collect()
        };
        (0..self.binding.islands.len()).map(names).collect()
    }
    fn moving(&self, island: usize) -> Vec<&str> {
        let i = &self.binding.islands[island];
        i.moving.iter().map(|p| self.name(i.slots[*p])).collect()
    }
}

impl Reader<f64> for Site {
    fn level(&self, s: SlotId) -> Result<f64, Stop> {
        Ok(self.stores.value(s))
    }
    fn since(&self, born_ms: i64) -> Result<f64, Stop> {
        Ok((5000 - born_ms) as f64 / 1000.0)
    }
    fn phase(&self, length_ms: i64) -> Result<f64, Stop> {
        Ok((5000 % length_ms) as f64 / length_ms as f64)
    }
}

impl Env<f64> for Site {
    fn slot(&self, n: u32) -> Result<f64, Stop> {
        self.binding.gauges[n as usize].read(self)
    }
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * b.abs().max(1.0), "{a} is not {b}");
}

/// 2 kg at 398.15 K, 100 K above the zero of heat contents.
fn hot() -> Value {
    json!({"stuff": {"ore": "2 kg"}, "T": "398.15 K", "state": {"mark": "1"}})
}

fn warms(path: &str) -> Value {
    json!({
        "id": "warms", "on": ["a", "b"], "path": path,
        "do": [{"energy": "l.k*(a.T-b.T)", "from": "a", "to": "b"}]
    })
}

/// A running row on one node that raises `a.mark`, with more keys.
fn marks(id: &str, more: Value) -> Value {
    let mut law = json!({"id": id, "on": ["a"], "do": [{"state": "a.mark", "by": "1 s^-1"}]});
    for (k, v) in more.as_object().unwrap() {
        law[k] = v.clone();
    }
    law
}

fn link(a: &str, b: &str) -> Value {
    json!({"a": a, "b": b, "par": {"k": "2 W K^-1", "open": "1"}})
}

fn two(n: Value, o: Value) -> Value {
    json!({"nodes": {"n": n, "o": o}, "links": [link("n", "o")]})
}

#[test]
fn a_law_comes_to_every_place_where_its_letters_fit() {
    let three = json!({
        "id": "three", "on": ["a", "b", "c"], "do": [{"state": "c.mark", "by": "a.mark*1 s^-1"}]
    });
    let boils = json!({
        "id": "boils", "on": ["a", "r"], "do": [{"turn": "a.mark*0.5 kg s^-1"}]
    });
    let laws = [marks("alone", json!({})), warms("touch"), three, boils];
    let mut thing = json!({
        "nodes": {"n": hot(), "o": hot(), "p": hot(), "out": hot()},
        "links": [link("o", "n"), link("p", "out")]
    });
    thing["nodes"]["out"]["outside"] = json!(true);
    thing["links"][1]["c"] = json!("n");
    let s = bind(&laws, &thing);
    assert_eq!(
        s.keys(),
        [
            "alone@x.n",
            "alone@x.o",
            "alone@x.p",
            "boils@x.n:ore to fume",
            "boils@x.o:ore to fume",
            "boils@x.p:ore to fume",
            "three@x.p>x.out>x.n/x#1",
            "warms@x.o>x.n/x#0",
            "warms@x.p>x.out/x#1",
        ]
    );
    assert!(s.binding.asleep.is_empty(), "{:?}", s.binding.asleep);
    // The product had no store; the reaction asked for it.
    assert_eq!(s.stores.value(s.stores.find("x.n.kg.fume").unwrap()), 0.0);
}

#[test]
fn a_sleeping_law_tells_every_word_it_lacks() {
    let law = json!({
        "id": "much", "on": {"a": null, "b": null, "king": "a.lord"},
        "let": {"u": "a.damp*2", "v": "u+a.mark"},
        "when": "l.open>v and a.damp>1 and king.mark>0",
        "do": [
            {"energy": "l.k*(a.T-b.T)", "from": "a.held", "to": "b"},
            {"state": "b.mark", "by": "1 s^-1"},
            {"move": "l.open*1 kg s^-1", "of": "clay", "from": "a", "to": "b"}
        ]
    });
    let mut thing = two(hot(), json!({"stuff": {"ore": "1 kg"}}));
    thing["links"][0]["par"] = json!({});
    let s = bind(std::slice::from_ref(&law), &thing);
    assert!(s.keys().is_empty());
    let want = [
        "a.damp",
        "a.held",
        "a.kg.clay",
        "a.lord",
        "b.mark",
        "l.k",
        "l.open",
    ];
    assert_eq!(s.lacks("much", "x.n"), want);
    assert_eq!(s.asleep("much", "x.n").because, None);
    // What a sleeping law would need besides is not made.
    assert_eq!(s.stores.find("x.o.kg.clay"), None);

    // What a reaction uses up is lacking too, and the distance lacks the places.
    let boils = json!({
        "id": "boils", "on": ["a", "b", "r"],
        "do": [{"turn": "left/(l.far/1 m)/1 s", "gas": "b"}]
    });
    let mut thing = two(json!({"par": {"x": "0 m", "y": "0 m"}}), hot());
    thing["nodes"]["o"]["par"] = json!({"x": "3 m", "y": "4 m", "z": "0 m"});
    let s = bind(&[boils], &thing);
    assert_eq!(s.lacks("boils", "x.n"), ["a.kg.ore", "a.z"]);
}

#[test]
fn two_laws_with_one_way_are_refused() {
    let mut other = warms("touch");
    other["id"] = json!("again");
    // The other way round is the same way.
    other["do"][0] = json!({"energy": "l.k*(b.T-a.T)", "from": "b", "to": "a"});
    let thing = two(hot(), hot());
    refused(
        &[warms("touch"), other.clone()],
        &thing,
        "again and warms both move heat between x.n and x.o by the path \"touch\"; one of them must go",
    );
    other["path"] = json!("rays");
    assert_eq!(bind(&[warms("touch"), other], &thing).keys().len(), 2);
    // One law over two links between the same nodes is no doubled way.
    let mut twice = thing;
    twice["links"] = json!([link("n", "o"), link("n", "o")]);
    assert_eq!(bind(&[warms("touch")], &twice).keys().len(), 2);
}

#[test]
fn a_law_takes_the_place_of_another_only_where_it_can_act() {
    let dries = marks("dries", json!({}));
    let wets = marks("wets", json!({"when": "a.damp>0", "instead_of": "dries"}));
    let mut thing = two(hot(), hot());
    thing["nodes"]["n"]["par"] = json!({"damp": "1"});
    let s = bind(&[dries, wets], &thing);
    assert_eq!(s.keys(), ["dries@x.o", "wets@x.n"]);
    let gone = s.asleep("dries", "x.n");
    assert_eq!(gone.because.as_deref(), Some("wets takes its place"));
    assert!(gone.lacks.is_empty());
    assert_eq!(s.lacks("wets", "x.o"), ["a.damp"]);
}

#[test]
fn a_law_that_is_replaced_cannot_be_refused() {
    let calls = marks(
        "calls",
        json!({"do": [{"send": "hum", "with": {"v": "1 m s^-1"}}]}),
    );
    let thing = json!({"nodes": {"n": hot()}});
    let want = "calls: send is not in this build yet";
    refused(std::slice::from_ref(&calls), &thing, want);
    let quiet = marks("quiet", json!({"instead_of": ["calls"]}));
    let s = bind(&[calls, quiet], &thing);
    assert_eq!(s.keys(), ["quiet@x.n"]);
}

#[test]
fn the_kinds_of_a_tag_share_a_move_and_take_their_heat_along() {
    let slides = json!({
        "id": "slides", "on": ["a", "b"],
        "do": [{"move": "l.open*0.3 kg s^-1", "of": "solid", "from": "a", "to": "b"}]
    });
    let mut n = hot();
    n["stuff"] = json!({"ore": "2 kg", "clay": "1 kg"});
    let s = bind(&[slides], &two(n, json!({})));
    let key = "slides@x.n>x.o/x#0";
    let want = [
        (0.1, "x.n.kg.clay", "x.o.kg.clay", false),
        (0.1 * 500.0 * 100.0, "x.n.H", "x.o.H", true),
        (0.2, "x.n.kg.ore", "x.o.kg.ore", false),
        (0.2 * 1000.0 * 100.0, "x.n.H", "x.o.H", true),
    ];
    let law = s.law(key);
    assert_eq!(law.flows.len(), want.len());
    for (i, (rate, from, to, fade)) in want.into_iter().enumerate() {
        let (x, a, b) = s.pair(key, i);
        near(x, rate);
        assert_eq!((a, b, law.flows[i].fade), (from, to, fade), "{i}");
    }
    let stock = ["x.n.kg.clay", "x.n.kg.ore", "x.o.kg.clay", "x.o.kg.ore"];
    assert_eq!(s.names(&law.stock), BTreeSet::from(stock));
}

#[test]
fn what_comes_from_the_outside_brings_its_heat() {
    // Resin has a heat of formation and no heat capacity; clay comes at the temperature of the taker.
    let rains = json!({
        "id": "rains", "on": ["a"], "outside": "it falls from the sky",
        "do": [
            {"move": "0.5 kg s^-1", "of": "resin", "from": "w", "to": "a"},
            {"move": "0.5 kg s^-1", "of": "clay", "from": "w", "to": "a"},
            {"energy": "3 W", "from": "a", "to": "w"}
        ]
    });
    let s = bind(&[rains], &json!({"nodes": {"n": hot()}}));
    let key = "rains@x.n";
    let given = "~out.E.given/rains";
    assert_eq!(
        s.pair(key, 0),
        (0.5, "~out.M.given/rains/resin", "x.n.kg.resin")
    );
    assert_eq!(s.pair(key, 1), (-5e5, given, "x.n.H"));
    assert_eq!(
        s.pair(key, 2),
        (0.5, "~out.M.given/rains/clay", "x.n.kg.clay")
    );
    let (rate, from, to) = s.pair(key, 3);
    near(rate, 0.5 * 500.0 * 100.0);
    assert_eq!((from, to), (given, "x.n.H"));
    assert_eq!(s.pair(key, 4), (3.0, "x.n.H", given));
    // Accounts never run empty.
    let law = s.law(key);
    let stock = ["x.n.kg.clay", "x.n.kg.resin"];
    assert_eq!(s.names(&law.stock), BTreeSet::from(stock));
    assert!(law.heat.len() == 1 && law.heat[0].flow == 4);
    assert!(law.heat[0].from.is_some() && law.heat[0].to.is_none());
}

#[test]
fn a_gas_that_goes_to_another_node_takes_its_heat_out_of_the_first() {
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
fn laws_join_islands_and_an_outside_node_does_not() {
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
            assert_eq!(s.binding.islands[seat.island].slots[seat.place], slot);
        }
    }
    let first = &s.binding.islands[0];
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
fn the_equations_of_a_chain_and_a_star_are_solved_from_the_ends() {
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
fn a_push_is_refused_by_name_only_where_something_moves() {
    let pushes = json!({"id": "pushes", "on": ["a"], "do": [{"push": "1 N", "to": "a"}]});
    let laws = [pushes, marks("alone", json!({}))];
    let thing = json!({"nodes": {"n": hot()}});
    let s = bind(&laws, &thing);
    assert_eq!(s.keys(), ["alone@x.n"]);
    assert_eq!(s.lacks("pushes", "x.n"), ["a.vx"]);

    // Nothing that moves can be placed yet, so the speed is put in by hand.
    let (book, mut places, mut stores) = placed(&laws, &thing);
    let row = StoreRow {
        name: "x.n.vx".into(),
        sort: Sort::State,
        owner: Owner::Node("x.n".into()),
        scale: 1e-3,
        lo: None,
        hi: None,
        fixed: false,
    };
    let speed = stores.open(row, 0.0).unwrap();
    let node = places.nodes.get_mut("x.n").unwrap();
    node.state.insert("vx".into(), speed);
    let e = Binding::make(&book, &mut places, &mut stores).unwrap_err();
    assert_eq!(e.to_string(), "pushes: push is not in this build yet");
}

#[test]
fn what_arrives_is_refused_by_name_where_nothing_else_is_lacking() {
    let hears = |when: &str| marks("hears", json!({"when": when}));
    let thing = json!({"nodes": {"n": hot()}});
    refused(
        &[hears("a.gets.hum.v>1 m s^-1")],
        &thing,
        "hears: gets (signals that arrive) is not in this build yet",
    );
    // The missing word stands behind the refused one and is found all the same.
    let s = bind(&[hears("a.gets.hum.v>1 m s^-1 and a.damp>0")], &thing);
    assert_eq!(s.lacks("hears", "x.n"), ["a.damp"]);
}

#[test]
fn a_move_that_lifts_is_refused_by_name() {
    let slides = json!({
        "id": "slides", "on": ["a", "b"],
        "do": [{"move": "l.open*0.3 kg s^-1", "of": "ore", "from": "a", "to": "b"}]
    });
    let laws = [slides];
    let mut thing = two(hot(), hot());
    thing["nodes"]["n"]["par"] = json!({"z": "3 m"});
    // Only one height is known.
    assert_eq!(bind(&laws, &thing).keys(), ["slides@x.n>x.o/x#0"]);
    thing["nodes"]["o"]["par"] = json!({"z": "1 m"});
    let want = "slides: height (with_mass) is not in this build yet";
    refused(&laws, &thing, want);
}

#[test]
fn nothing_changes_what_is_outside() {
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
        assert_eq!(because, Some("everything it touches is outside"));
    }
}

#[test]
fn an_outside_node_without_heat_capacity_has_no_temperature() {
    let thing = two(hot(), json!({"outside": true}));
    let s = bind(&[warms("touch")], &thing);
    assert_eq!(s.lacks("warms", "x.n"), ["b.T"]);
}

#[test]
fn dates_are_whole_milliseconds_that_never_change() {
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
fn a_sum_goes_over_links_and_leaves_out_who_lacks_the_word() {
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
fn a_sum_goes_over_those_who_name_me() {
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
fn references_are_compared_when_a_law_is_bound() {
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
fn a_condition_is_taken_apart_and_finds_its_ramps_and_cycles() {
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
    assert_eq!(s.binding.islands[0].longest_ms, Some(43_200_000));

    // A rate that follows the cycle needs shorter steps.
    let law = marks(
        "acts",
        json!({"do": [{"state": "a.mark", "by": "w.day*1 s^-1"}]}),
    );
    let s = bind(&[law], &thing);
    assert_eq!(s.law("acts@x.n").longest_ms, Some(5_400_000));
}

#[test]
fn what_becomes_too_long_at_a_place_is_refused_with_the_reason() {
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
}

#[test]
fn the_order_of_rows_changes_nothing() {
    let slides = json!({
        "id": "slides", "on": ["a", "b"], "path": "touch",
        "do": [{"move": "l.open*0.3 kg s^-1", "of": "solid", "from": "a", "to": "b"}]
    });
    let boils = json!({
        "id": "boils", "on": ["a", "b", "r"],
        "do": [{"turn": "l.open*left/4 s", "gas": "b"}]
    });
    let damp = marks("damp", json!({"when": "a.damp>0"}));
    let mut laws = vec![
        warms("touch"),
        slides,
        marks("alone", json!({})),
        damp,
        boils,
    ];
    let thing = two(hot(), hot());
    let first = bind(&laws, &thing);
    for _ in 0..laws.len() {
        laws.rotate_left(1);
        let again = bind(&laws, &thing);
        assert!(first.binding == again.binding);
        assert!(first.stores == again.stores && first.places == again.places);
    }
}
