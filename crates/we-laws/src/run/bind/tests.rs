use super::super::gauge::Gauge;
use super::*;
use crate::{check, Sources};
use serde_json::{json, Value};

/// A law that changes a word which the node has, instead of these others.
fn law(id: &str, instead_of: &[&str]) -> Value {
    json!({"id": id, "on": ["a"], "do": [{"state": "a.x", "by": "1 s^-1"}], "instead_of": instead_of})
}

/// The same for nodes that have `y` too. The one here has not.
fn elsewhere(id: &str, instead_of: &[&str]) -> Value {
    let mut row = law(id, instead_of);
    row["when"] = json!("a.y>0");
    row
}

/// Who acts at the one node, and who does not and why.
fn bound(laws: &[Value]) -> std::result::Result<(Vec<String>, Vec<String>), String> {
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {"x": ["1", "a number"], "y": ["1", "another number"]},
        "laws": laws
    });
    let things = json!({"t": {"nodes": {"a": {"state": {"x": "0"}}}}});
    let mut sources = Sources::default();
    sources.add("book", &book.to_string()).unwrap();
    sources.add("things", &things.to_string()).unwrap();
    let c = check(&sources, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let book = c.book.unwrap();
    let (mut places, mut stores) = (Places::default(), Stores::default());
    places
        .add(&book, &mut stores, "t", &c.things["t"], 0)
        .unwrap();
    let made = Binding::make(&book, &mut places, &mut stores).map_err(|e| e.to_string())?;
    let why = |a: &Asleep| {
        let because = a.because.clone();
        format!("{}: {}", a.law, because.unwrap_or(a.lacks.join(" ")))
    };
    let acts = made.laws.iter().map(|l| l.law.clone()).collect();
    Ok((acts, made.asleep.values().map(why).collect()))
}

fn only(laws: &[Value], acts: &str, asleep: &[&str]) {
    let (awake, others) = bound(laws).unwrap();
    assert_eq!(awake, [acts]);
    assert_eq!(others, asleep);
}

#[test]
fn a_law_that_gives_way_still_takes_the_place_of_others() {
    let row = [law("w1", &[]), law("w2", &["w1"]), law("w3", &["w2"])];
    let gone = ["w1: w3 takes its place", "w2: w3 takes its place"];
    only(&row, "w3", &gone);
    // Where the last one lacks a word it takes no place.
    let row = [law("w1", &[]), law("w2", &["w1"]), elsewhere("w3", &["w2"])];
    only(&row, "w2", &["w1: w2 takes its place", "w3: a.y"]);
}

#[test]
fn laws_that_take_each_others_place_are_refused_where_they_meet() {
    let want = Err("w1 and w2 take each other's place at t.a".to_string());
    let two = [law("w1", &["w2"]), law("w2", &["w1"])];
    assert_eq!(bound(&two), want);
    // One that only stands behind the circle is not named.
    let behind = [law("w0", &[]), law("w1", &["w0", "w2"]), law("w2", &["w1"])];
    assert_eq!(bound(&behind), want);
    let three = [law("w1", &["w2"]), law("w2", &["w3"]), law("w3", &["w1"])];
    let all = "w1 and w2 and w3 take each other's place at t.a";
    assert_eq!(bound(&three), Err(all.to_string()));
    // No circle where one of them cannot act.
    let one = [law("w1", &["w2"]), elsewhere("w2", &["w1"])];
    only(&one, "w1", &["w2: a.y"]);
    // Somebody else takes the place of one of them, and so of both.
    let settled = [law("w1", &["w2"]), law("w2", &["w1"]), law("w3", &["w1"])];
    let gone = ["w1: w3 takes its place", "w2: w3 takes its place"];
    only(&settled, "w3", &gone);
}

/// A world of places without time, to which things are added one by one.
struct Scene {
    book: Book,
    things: BTreeMap<String, crate::thing::Thing>,
    places: Places,
    stores: Stores,
    binding: Binding,
}

impl Scene {
    fn new(laws: &Value, things: &Value) -> Scene {
        let kind = json!({"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"});
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "x": ["1", "a number"], "y": ["1", "another number"], "z": ["1", "a third"],
                "k": ["W K^-1", "heat that goes"], "j": ["W K^-1", "the same again"]
            },
            "kinds": {"k1": kind, "k2": kind, "k3": kind},
            "paths": ["p"],
            "laws": laws
        });
        Scene::of(&book, things)
    }

    fn of(book: &Value, things: &Value) -> Scene {
        let mut sources = Sources::default();
        sources.add("book", &book.to_string()).unwrap();
        sources.add("things", &things.to_string()).unwrap();
        let c = check(&sources, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        Scene {
            book: c.book.unwrap(),
            things: c.things,
            places: Places::default(),
            stores: Stores::default(),
            binding: Binding::default(),
        }
    }

    fn change(&mut self, touched: &BTreeSet<String>) -> Result<Change> {
        let (places, stores) = (&mut self.places, &mut self.stores);
        let done = self.binding.change(&self.book, places, stores, touched);
        if done.is_ok() {
            self.is_as_bound_anew();
        }
        done
    }

    fn add(&mut self, id: &str) -> Result<Change> {
        let thing = &self.things[id];
        self.places
            .add(&self.book, &mut self.stores, id, thing, 0)
            .unwrap();
        let new = thing.nodes.keys().map(|n| format!("{id}.{n}")).collect();
        self.change(&new)
    }

    /// A new sort of store in a node.
    fn brings(&mut self, node: &str, kind: &str) -> Change {
        self.places
            .stuff(&self.book, &mut self.stores, node, kind)
            .unwrap();
        self.change(&set(&[node])).unwrap()
    }

    fn is_as_bound_anew(&self) {
        let (mut places, mut stores) = (self.places.clone(), self.stores.clone());
        let made = Binding::make(&self.book, &mut places, &mut stores).unwrap();
        assert_eq!(self.binding.differs(&made), None);
        assert_eq!(made.differs(&self.binding), None);
        assert!(places == self.places && stores == self.stores);
    }

    fn keys(&self) -> Vec<&str> {
        self.binding.laws.iter().map(|l| l.key.as_str()).collect()
    }

    fn islands(&self) -> Vec<Vec<&str>> {
        let all = self.binding.islands.iter();
        all.map(|i| i.nodes.iter().map(String::as_str).collect())
            .collect()
    }
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_string()).collect()
}

/// A law by which the node that `a` names as its lord changes `x`, instead of these others. `b`: with this end too, of which it reads only a number.
fn led(id: &str, instead_of: &[&str], b: bool) -> Value {
    let mut row = json!({"id": id, "on": {"a": null, "top": "a.lord"}, "instead_of": instead_of,
        "do": [{"state": "a.x", "by": "top.y*1 s^-1"}]});
    if b {
        row["on"]["b"] = Value::Null;
        row["do"][0]["by"] = json!("top.y*b.z*1 s^-1");
    }
    row
}

#[test]
fn a_node_that_comes_later_wakes_the_law_that_looked_for_it_and_this_can_be_undone() {
    let things = json!({
        "one": {"nodes": {"n": {"ref": {"lord": "top.n"}, "state": {"x": "0"}}}},
        "top": {"nodes": {"n": {"state": {"y": "2"}}}}
    });
    let mut s = Scene::new(&json!([law("w1", &[]), led("w2", &["w1"], false)]), &things);
    let first = s.add("one").unwrap();
    assert_eq!((first.old, first.new), (set(&[]), set(&["one.n"])));
    assert_eq!(s.keys(), ["w1@one.n"]);

    let before = (s.binding.clone(), s.places.clone(), s.stores.clone());
    let marks = (s.binding.mark(), s.places.mark(), s.stores.mark());
    let change = s.add("top").unwrap();
    assert_eq!(s.keys(), ["w2@one.n"]);
    assert_eq!(s.islands(), [["one.n", "top.n"]]);
    assert_eq!(
        (&change.old, &change.new),
        (&set(&["one.n"]), &set(&["one.n"]))
    );
    assert!(change.same_nodes.is_empty());
    // The one took the number of the other, so what was remembered under it is void.
    assert_eq!(change.laws, [0]);
    let mut because = s
        .binding
        .asleep
        .values()
        .filter_map(|a| a.because.as_deref());
    assert_eq!(because.next(), Some("w2 takes its place"));
    assert!(s.binding.differs(&before.0).is_some());

    s.binding.back(marks.0);
    s.places.back(marks.1);
    s.stores.back(marks.2);
    assert_eq!(s.binding.differs(&before.0), None);
    // The numbers are the old ones too.
    assert!((&s.binding, &s.places, &s.stores) == (&before.0, &before.1, &before.2));
    assert_eq!(s.add("top").unwrap(), change);
}

#[test]
fn a_node_with_one_store_more_has_new_gauges_and_the_old_numbers_are_used_again() {
    let mut row = law("w1", &[]);
    row["when"] = json!("a.T>1 K");
    let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0"}});
    let mut s = Scene::new(&json!([row]), &json!({"t": {"nodes": {"n": node}}}));
    s.add("t").unwrap();
    // The number of the temperature, and how many kinds it adds up.
    let reads = |s: &Scene| -> (u32, usize) {
        let [n] = s.binding.law(0).unwrap().gauges[..] else {
            panic!("{:?}", s.binding.law(0));
        };
        let Some(Gauge::Temperature(w)) = s.binding.gauges.get(n) else {
            panic!("{:?}", s.binding.gauges);
        };
        (n, w.kinds.len())
    };
    assert_eq!(reads(&s), (0, 1));
    let change = s.brings("t.n", "k2");
    assert_eq!(reads(&s), (1, 2));
    assert_eq!(s.binding.gauges.get(0), None);
    // It is the same law, so it remembers what it did; but a step reads something else.
    let all = set(&["t.n"]);
    assert!(change.laws.is_empty());
    assert_eq!((&change.old, &change.new), (&all, &all));
    assert_eq!(change.same_nodes, all);
    s.brings("t.n", "k3");
    assert_eq!(reads(&s), (0, 3));
    assert_eq!(s.binding.gauges.iter().count(), 1);

    // Where nothing changed nothing is told.
    assert_eq!(s.change(&all), Ok(Change::default()));
}

#[test]
fn islands_join_and_split_and_their_numbers_are_used_again() {
    let ties = json!({"id": "w1", "on": ["a", "b"], "do": [{"state": "a.x", "by": "b.x*1 s^-1"}]});
    let things = json!({
        "pair": {
            "nodes": {
                "n": {"ref": {"lord": "top.n"}, "state": {"x": "0"}},
                "o": {"state": {"x": "1"}, "par": {"z": "1"}}
            },
            "links": [{"a": "n", "b": "o"}]
        },
        "top": {"nodes": {"n": {"state": {"x": "0", "y": "2"}}}},
        "tie": {"nodes": {"n": {}}, "links": [{"a": "pair.o", "b": "top.n"}]}
    });
    let mut s = Scene::new(&json!([ties, led("w2", &["w1"], true)]), &things);
    s.add("pair").unwrap();
    assert_eq!(s.islands(), [["pair.n", "pair.o"]]);

    // Another law acts there now, and it reads nothing of the second node that can change.
    let change = s.add("top").unwrap();
    assert_eq!(s.keys(), ["w2@pair.n>pair.o/pair#0"]);
    assert_eq!(s.islands(), [vec!["pair.n", "top.n"], vec!["pair.o"]]);
    assert_eq!(change.old, set(&["pair.n"]));
    assert_eq!(change.new, set(&["pair.n", "pair.o"]));
    assert_eq!(s.binding.islands.number("pair.o"), Some(1));

    // A link between two old nodes, of which only the new thing tells.
    let change = s.add("tie").unwrap();
    assert_eq!(
        s.islands(),
        [vec!["pair.n", "pair.o", "top.n"], vec!["tie.n"]]
    );
    assert_eq!(change.old, set(&["pair.n", "pair.o"]));
    assert_eq!(change.new, set(&["pair.n", "tie.n"]));
    assert_eq!(s.binding.islands.number("tie.n"), Some(1));
    assert_eq!(s.binding.home("pair.o"), Some(0));
    assert_eq!(s.binding.home("nobody.n"), None);
}

#[test]
fn a_way_that_a_later_link_doubles_is_refused() {
    let passes = |id: &str, word: &str| {
        json!({"id": id, "on": ["a", "b"], "path": "p",
            "do": [{"energy": format!("l.{word}*(a.T-b.T)"), "from": "a", "to": "b"}]})
    };
    let node = json!({"stuff": {"k1": "1 kg"}});
    let things = json!({
        "two": {
            "nodes": {"n": node, "o": node},
            "links": [{"a": "n", "b": "o", "par": {"k": "1 W K^-1"}}]
        },
        "tie": {
            "nodes": {"n": {}},
            "links": [{"a": "two.o", "b": "two.n", "par": {"j": "1 W K^-1"}}]
        }
    });
    let mut s = Scene::new(&json!([passes("w1", "k"), passes("w2", "j")]), &things);
    s.add("two").unwrap();
    let before = s.binding.clone();
    let mark = s.binding.mark();
    let e = s.add("tie").unwrap_err().to_string();
    assert_eq!(
        e,
        "w1 and w2 both move heat between two.n and two.o by the path \"p\"; one of them must go, or, if both flows are real, one needs another path, a new name under \"paths\" (they are w1@two.n>two.o/two#0 and w2@two.o>two.n/tie#0)"
    );
    s.binding.back(mark);
    assert!(s.binding == before);
}

#[test]
fn who_can_book_on_an_account_is_known() {
    let mut row = law("w1", &[]);
    row["outside"] = json!("for the test");
    row["path"] = json!("p");
    row["do"] = json!([{"energy": "a.x*1 W", "from": "w", "to": "a"}]);
    let with = |x: Value| json!({"nodes": {"n": {"stuff": {"k1": "1 kg"}, "state": x}}});
    let things = json!({"one": with(json!({"x": "1"})), "two": with(json!({"x": "1"})), "not": with(json!({}))});
    let mut s = Scene::new(&json!([row]), &things);
    for id in ["one", "two", "not"] {
        s.add(id).unwrap();
    }
    let account = s.stores.find("~out.E.given/w1").unwrap();
    assert_eq!(s.binding.bookers(account), set(&["one.n", "two.n"]));
    let heat = s.stores.find("one.n.H").unwrap();
    assert!(s.binding.bookers(heat).is_empty());
}

#[test]
fn what_a_node_hears_no_more_has_no_seat() {
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {"got": ["1", "how often"]},
        "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}},
        "laws": [{"id": "w1", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5",
            "do": [{"state": "a.got", "by": "1"}]}]
    });
    let things = json!({"t": {"nodes": {"n": {"state": {"got": "0"}}}}});
    let mut s = Scene::of(&book, &things);
    s.add("t").unwrap();
    let ear = s.places.nodes["t.n"].gets["hum"].values().copied().next();
    let ear = ear.unwrap();
    assert!(s.binding.seat(ear).is_some());

    s.places.deafen("t.n", "hum").unwrap();
    let (nodes, laws) = (set(&["t.n"]), BTreeSet::new());
    s.binding
        .regroup(&s.book, &s.places, &s.stores, &nodes, &laws)
        .unwrap();
    assert_eq!(s.binding.seat(ear), None);
    // All others stand where the island has them.
    let got = s.places.nodes["t.n"].state["got"];
    let seat = s.binding.seat(got).unwrap();
    let island = s.binding.islands.get(seat.island).unwrap();
    assert_eq!(island.slots[seat.place], got);
    assert!(!island.slots.contains(&ear));
}

#[test]
fn who_goes_beside_somebody_does_not_end_his_step() {
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {
            "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
            "vx": ["m s^-1", "speed"], "tone": ["1", "what is sent"], "got": ["1", "how often"]
        },
        "motions": {"x": {"speed": "vx", "inertia": "m"}},
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}},
        "laws": [
            {"id": "w1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.tone"}}]},
            {"id": "w2", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5",
             "do": [{"state": "a.got", "by": "1"}]}
        ]
    });
    let at = |x: &str, state: Value| {
        let par = json!({"x": x, "y": "0 m", "z": "0 m"});
        json!({"nodes": {"n": {"stuff": {"k1": "1 kg"}, "par": par, "state": state}}})
    };
    let things = json!({
        "sends": at("0 m", json!({"tone": "1"})),
        "near": at("5 m", json!({"got": "0"})),
        "runs": at("9 m", json!({"got": "0", "vx": "1 m s^-1"}))
    });
    let mut s = Scene::of(&book, &things);
    s.add("sends").unwrap();
    // Two that stand still need know nothing of each other.
    let change = s.add("near").unwrap();
    assert_eq!((change.old, change.new), (set(&[]), set(&["near.n"])));
    let pair = ("near.n".to_string(), "hum".to_string());
    assert_eq!(change.ears, BTreeSet::from([pair]));

    let change = s.add("runs").unwrap();
    assert_eq!((change.old, change.new), (set(&[]), set(&["runs.n"])));
    let ways = |name: &str| &s.binding.islands.named(name).unwrap().ways;
    assert_eq!(ways("sends.n").beside, set(&["runs.n"]));
    assert!(ways("near.n").beside.is_empty());
    let [goer] = ways("runs.n").goers.as_slice() else {
        panic!("{:?}", ways("runs.n"));
    };
    assert_eq!((goer.node.as_str(), goer.routes.len()), ("runs.n", 1));
}

#[test]
fn who_reads_something_else_of_the_outside_is_changed_and_nobody_beside() {
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {
            "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
            "wind": ["m s^-1", "how fast the air goes"],
            "tone": ["1", "what is sent"], "got": ["1", "how often"]
        },
        "carriers": {"hum": {"sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "speed": "m.wind"}},
        "laws": [
            {"id": "w1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.tone"}}]},
            {"id": "w2", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5",
             "do": [{"state": "a.got", "by": "1"}]}
        ]
    });
    let at =
        |x: &str, state: Value| json!({"par": {"x": x, "y": "0 m", "z": "0 m"}, "state": state});
    let air = json!({"outside": true, "par": {"wind": "5 m s^-1"}});
    let things = json!({
        "sends": {"nodes": {"n": at("0 m", json!({"tone": "1"}))}},
        "near": {"nodes": {"n": at("5 m", json!({"got": "0"}))}},
        "far": {"nodes": {"n": at("9 m", json!({"got": "0"})), "o": air}, "links": [{"a": "n", "b": "o"}]},
        "open": {"nodes": {"o": air}, "links": [{"a": "o", "b": "near.n"}]},
        "more": {"nodes": {"o": air}, "links": [{"a": "o", "b": "near.n"}]},
        "next": {"nodes": {"o": air}, "links": [{"a": "o", "b": "near.n"}]}
    });
    let mut s = Scene::of(&book, &things);
    for id in ["sends", "near"] {
        s.add(id).unwrap();
    }
    // One more who hears, by an outside of his own, makes no way of the others another one.
    let change = s.add("far").unwrap();
    assert_eq!((change.old, change.new), (set(&[]), set(&["far.n"])));

    // No law acts on the link, and yet something can come through to the one who is linked now.
    let both = set(&["near.n", "sends.n"]);
    let change = s.add("open").unwrap();
    assert!(change.laws.is_empty());
    assert_eq!((&change.old, &change.new), (&both, &both));
    assert_eq!(change.same_nodes, both);
    // A link that comes before the other one leads to another node. It counts also with the same wind, whatever was linked in between.
    let change = s.add("more").unwrap();
    assert_eq!((change.old, change.new), (both.clone(), both));
    // One that comes after it changes nothing.
    let change = s.add("next").unwrap();
    assert_eq!((change.old, change.new), (set(&[]), set(&[])));
}
