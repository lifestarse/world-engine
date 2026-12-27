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

const SLIDES: &str = "slides@x.n>x.o/x#0";

/// 0.3 kg/s with 100 K above the zero of heat contents, and the work of 2 m.
const KG: (f64, &str) = (0.3, "x.n.kg.ore -> x.o.kg.ore");
const WARM: (f64, &str) = (3e4, "x.n.H -> x.o.H");
const WORK: f64 = 0.3 * 9.8 * 2.0;

mod a_push_pays_its_work_and_pushes_back;

mod an_inertia_that_changes_has_a_payer_for;
use an_inertia_that_changes_has_a_payer_for::*;

mod a_condition_is_taken_apart_and_finds_its;
