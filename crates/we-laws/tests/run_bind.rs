//! Which law acts where, what the others lack, and what is stepped together, through the public interface.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::collections::BTreeSet;
use we_laws::book::Act;
use we_laws::expr::code::Op;
use we_laws::expr::run::{Env, Stop};
use we_laws::expr::{run, Code};
use we_laws::run::bind::{Asleep, Binding, Bound, Gate, Load, Pulse, What};
use we_laws::run::gauge::{Gauge, Reader};
use we_laws::run::place::Places;
use we_laws::run::store::{Owner, SlotId, Stores};
use we_laws::thing::Thing;
use we_laws::{check, Book, Sources};

/// A book with these laws, in this order.
fn sources(laws: &[Value]) -> Sources {
    texts(&rows(laws))
}

fn texts(book: &Value) -> Sources {
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s
}

/// The rows of a book with these laws.
fn rows(laws: &[Value]) -> Value {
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
        "carriers": {
            "hum": {"sends": {"v": "m s^-1"}, "speed": "w.c"},
            "rays": {"sends": {"P": "W", "eta": "1"}, "speed": "w.c", "carries": "energy"},
            // Nobody can send it, but it can be heard.
            "tide": {"sends": {"E": "1"}, "feel": {"loud": "E/(r/1 m)", "low": "loud/2"}}
        },
        "laws": laws,
    });
    if !laws.iter().any(|l| l["id"] == "boils") {
        v["reactions"] = json!([]);
    }
    v
}

fn book(rows: &Value) -> Book {
    let c = check(&texts(rows), false);
    assert!(c.book.is_some(), "{:?}", c.first_fault());
    c.book.unwrap()
}

/// A load: its flow, kg, the speeds of both sides and their heats.
type LoadTold<'a> = (usize, f64, [Option<&'a str>; 2], [&'a str; 2]);

/// A bound world. The stores stand at the instant 5 s after its start.
struct Site {
    places: Places,
    stores: Stores,
    book: Book,
    binding: Binding,
}

fn try_bind(laws: &[Value], thing: &Value) -> Result<Site, String> {
    bind_in(book(&rows(laws)), thing)
}

fn bind_in(book: Book, thing: &Value) -> Result<Site, String> {
    let (mut places, mut stores) = (Places::default(), Stores::default());
    let thing = Thing::read(&book, "x", thing).unwrap();
    places.add(&book, &mut stores, "x", &thing, 0).unwrap();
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
        let mut all = self.binding.asleep.values();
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
    /// Every flow of a law: its rate and what it does.
    fn flows(&self, key: &str) -> Vec<(f64, String)> {
        let told = |what: &What| match what {
            What::Pair { from, to, .. } => format!("{} -> {}", self.name(*from), self.name(*to)),
            What::Turn { .. } => "turn".to_string(),
            What::State { slot, .. } => format!("state {}", self.name(*slot)),
            What::Push { speed, .. } => format!("push {}", self.name(*speed)),
            What::Follow { speed } => format!("follow {}", self.name(*speed)),
            What::Work { store, gives: true } => format!("out of {}", self.name(*store)),
            What::Work { store, .. } => format!("into {}", self.name(*store)),
            What::Way { place, .. } => format!("way {}", self.name(*place)),
        };
        let flows = self.law(key).flows.iter();
        flows
            .map(|f| (self.value(&f.rate), told(&f.what)))
            .collect()
    }
    /// These are all flows of the law, in this order.
    fn does(&self, key: &str, want: &[(f64, &str)]) {
        let have = self.flows(key);
        let same = |((x, a), (y, b)): (&(f64, String), &(f64, &str))| {
            a == b && (x - y).abs() <= 1e-9 * y.abs().max(1.0)
        };
        let all = have.len() == want.len() && have.iter().zip(want).all(same);
        assert!(all, "{key}\n{have:#?}\nis not\n{want:#?}");
    }
    /// Every note of heat: its flow, is the temperature of the giver known, that of the taker, is it free of the second law.
    fn passes(&self, key: &str) -> Vec<(usize, bool, bool, bool)> {
        let heat = self.law(key).heat.iter();
        heat.map(|h| (h.flow, h.from.is_some(), h.to.is_some(), h.free))
            .collect()
    }
    fn lifts(&self, key: &str) -> Vec<f64> {
        let lifts = self.law(key).lifts.iter();
        lifts.map(|c| self.value(c)).collect()
    }
    fn loads(&self, key: &str) -> Vec<LoadTold<'_>> {
        let loads = self.law(key).loads.iter();
        let one = |l: &Load| {
            let speeds = [l.from.speed, l.to.speed].map(|s| s.map(|s| self.name(s)));
            let heats = [l.from.heat, l.to.heat].map(|s| self.name(s));
            (l.flow, l.kg, speeds, heats)
        };
        loads.map(one).collect()
    }
    /// The names of the nodes of each island.
    fn islands(&self) -> Vec<Vec<&str>> {
        let names = |i: usize| {
            let nodes = self.binding.islands.get(i).unwrap().nodes.iter();
            nodes.map(String::as_str).collect()
        };
        (0..self.binding.islands.len()).map(names).collect()
    }
    fn moving(&self, island: usize) -> Vec<&str> {
        let i = self.binding.islands.get(island).unwrap();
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
        self.binding.gauges.get(n).unwrap().read(self)
    }
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * b.abs().max(1.0), "{a} is not {b}");
}

/// 2 kg at 398.15 K, 100 K above the zero of heat contents.
fn hot() -> Value {
    json!({"stuff": {"ore": "2 kg"}, "T": "398.15 K", "state": {"mark": "1"}})
}

/// The same, moving along x; it has no word but its speed.
fn runs(speed: &str) -> Value {
    json!({"stuff": {"ore": "2 kg"}, "T": "398.15 K", "state": {"vx": speed}})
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
        "again and warms both move heat between x.n and x.o by the path \"touch\"; one of them must go, or, if both flows are real, one needs another path, a new name under \"paths\" (they are again@x.n>x.o/x#0 and warms@x.n>x.o/x#0)",
    );
    other["path"] = json!("rays");
    assert_eq!(bind(&[warms("touch"), other], &thing).keys().len(), 2);
    // One law over two links between the same nodes is no doubled way.
    let mut twice = thing;
    twice["links"] = json!([link("n", "o"), link("n", "o")]);
    assert_eq!(bind(&[warms("touch")], &twice).keys().len(), 2);
}

#[test]
fn two_laws_over_two_links_between_the_same_nodes_are_refused_too() {
    let mut leaks = json!({
        "id": "leaks", "on": ["a", "b"], "path": "touch",
        "do": [{"energy": "l.open*5 W", "from": "a", "to": "b"}]
    });
    let mut thing = two(hot(), hot());
    thing["links"] = json!([
        {"a": "n", "b": "o", "par": {"k": "2 W K^-1"}}, {"a": "n", "b": "o", "par": {"open": "1"}}
    ]);
    let want = "leaks and warms both move heat between x.n and x.o by the path \"touch\"; one of them must go, or, if both flows are real, one needs another path, a new name under \"paths\" (they are leaks@x.n>x.o/x#1 and warms@x.n>x.o/x#0)";
    refused(&[warms("touch"), leaks.clone()], &thing, want);
    // It takes the place of the other only at the same link.
    leaks["instead_of"] = json!("warms");
    refused(&[warms("touch"), leaks.clone()], &thing, want);
    leaks["path"] = json!("rays");
    let s = bind(&[warms("touch"), leaks], &thing);
    assert_eq!(s.keys(), ["leaks@x.n>x.o/x#1", "warms@x.n>x.o/x#0"]);
}

#[test]
fn a_store_of_energy_is_no_state_that_a_law_may_raise() {
    let fills = json!({"id": "fills", "on": ["a"], "do": [{"state": "a.held", "by": "1 W"}]});
    let thing = |node: Value| json!({"nodes": {"n": node}});
    refused(
        std::slice::from_ref(&fills),
        &thing(json!({"energy": {"held": "100 J"}})),
        "fills: a.held is conserved or follows from what is conserved; use energy, move or turn with a giver and a taker",
    );
    let s = bind(std::slice::from_ref(&fills), &thing(json!({})));
    assert_eq!(s.lacks("fills", "x.n"), ["a.held"]);
    let s = bind(&[fills], &thing(json!({"state": {"held": "5 J"}})));
    assert_eq!(s.keys(), ["fills@x.n"]);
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
    let on = json!(["a", "b"]);
    let sets = marks(
        "sets",
        json!({"on": on, "do": [{"state": "b.mark", "by": "1 s^-1"}]}),
    );
    let mut thing = two(hot(), hot());
    thing["nodes"]["o"]["outside"] = json!(true);
    let want = "sets: x.o.mark is outside; nothing changes it";
    refused(std::slice::from_ref(&sets), &thing, want);
    let quiet = marks("quiet", json!({"on": on, "instead_of": ["sets"]}));
    let s = bind(&[sets, quiet], &thing);
    assert_eq!(s.keys(), ["quiet@x.n>x.o/x#0"]);
    let because = s.asleep("sets", "x.n").because.as_deref();
    assert_eq!(because, Some("quiet takes its place"));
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
fn a_push_binds_only_where_something_moves() {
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
fn a_push_pays_its_work_and_pushes_back() {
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
fn who_pays_a_push_takes_its_heat_if_nobody_else_is_named() {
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
fn every_copy_of_a_force_holds_its_choice_and_the_choice_is_looked_for_once() {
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
fn a_send_has_its_values_in_the_order_of_their_names_and_its_energy_goes_under_way() {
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
fn a_send_tells_every_word_it_lacks() {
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
fn a_law_that_only_sends_acts_and_what_it_sends_counts_as_read() {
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

#[test]
fn a_node_hears_a_carrier_with_all_its_values_once_a_law_reads_one() {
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
fn an_outside_node_hears_nothing() {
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
fn many_neighbours_are_made_to_hear_in_one_round() {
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
fn slides(amount: &str, by: Option<&str>) -> Value {
    let mut act = json!({"move": amount, "of": "ore", "from": "a", "to": "b"});
    if let Some(by) = by {
        act["by"] = json!(by);
    }
    json!({"id": "slides", "on": ["a", "b"], "do": [act]})
}

const SLIDES: &str = "slides@x.n>x.o/x#0";

/// Two nodes at these heights; the first has something to pay with.
fn slope(n: &str, o: &str) -> Value {
    let mut thing = two(hot(), hot());
    thing["nodes"]["n"]["par"] = json!({"z": n});
    thing["nodes"]["n"]["energy"] = json!({"held": "1000 J"});
    thing["nodes"]["o"]["par"] = json!({"z": o});
    thing
}

/// 0.3 kg/s with 100 K above the zero of heat contents, and the work of 2 m.
const KG: (f64, &str) = (0.3, "x.n.kg.ore -> x.o.kg.ore");
const WARM: (f64, &str) = (3e4, "x.n.H -> x.o.H");
const WORK: f64 = 0.3 * 9.8 * 2.0;

#[test]
fn what_falls_warms_where_it_lands_and_what_is_lifted_unpaid_is_told() {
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
fn a_payer_lifts_what_goes_up() {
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
fn mass_takes_its_motion_along() {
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
fn each_kind_of_a_tag_is_a_load_of_its_own() {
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
fn the_outside_stands_still() {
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
fn a_gas_that_goes_to_another_node_takes_its_motion_along() {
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
fn an_inertia_that_changes_has_a_payer_for_every_motion_it_carries() {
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

#[test]
fn what_has_a_speed_changes_its_place_in_its_own_island() {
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
        assert_eq!(
            because,
            Some("no node inside has a part in it that can change")
        );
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
