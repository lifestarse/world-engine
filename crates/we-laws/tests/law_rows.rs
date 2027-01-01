//! Laws: every shipped row is accepted, and every refusal is told by its text.
#![allow(clippy::unwrap_used)]
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_core::canon::Hash128;
use we_laws::book::law::in_order;
use we_laws::book::{
    verify, Act, Book, Carrier, End, Kind, Law, Reaction, Settings, Timing, WithMass, Word,
};
use we_laws::expr::Expr;
use we_laws::formula::{FormulaRow, Group, Library};
use we_laws::{json as strict, LawsError, Units};

fn shipped(name: &str) -> Value {
    let path = format!("{}/../../laws/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    strict::parse(name, &text).unwrap()
}

fn rows<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn named<'a>(v: &'a Value, key: &str) -> Vec<(&'a String, &'a Value)> {
    v.get(key)
        .and_then(Value::as_object)
        .map(|m| m.iter().collect())
        .unwrap_or_default()
}

/// The shipped library.
/// The shipped library, and a formula that calls the one that uses `floor`.
fn library(units: &Units, settings: &Settings) -> Library {
    let v = shipped("library.json");
    let floors = rows(&v, "formulas").iter();
    let mut calls = floors
        .clone()
        .find(|r| r["id"] == "math.bisection_steps")
        .unwrap()
        .clone();
    calls["id"] = json!("math.one_step_more_");
    calls["expr"] = json!("1+math.bisection_steps(L=L,e=e)");
    let formulas = floors.chain(rows(&v, "aliases")).chain([&calls]);
    let formulas = formulas
        .map(|r| FormulaRow::read(units, r).unwrap())
        .collect();
    let groups = rows(&v, "groups").iter().map(|g| Group::read(g).unwrap());
    let (lib, faults) = Library::build(units, formulas, groups.collect(), &settings.world);
    assert!(faults.is_empty(), "{faults:?}");
    lib
}

/// The shipped book, and what the tests add to it: a kind that is no mass, two kinds with one tag, words and carriers.
fn book() -> &'static Book {
    static BOOK: OnceLock<Book> = OnceLock::new();
    BOOK.get_or_init(|| {
        let v = shipped("book.json");
        let units = Units::default();
        let keys = [
            "world",
            "cycles",
            "fields",
            "motions",
            "with_mass",
            "paths",
            "words",
            "law_of_heat",
        ];
        let mut part: Map<String, Value> = Map::new();
        for k in keys {
            if let Some(x) = v.get(k) {
                part.insert(k.to_string(), x.clone());
            }
        }
        let mut faults = Vec::new();
        let mut settings = Settings::read(&units, &part, &mut faults);
        assert!(faults.is_empty(), "{faults:?}");
        for (name, unit) in [
            ("spring", "J"),
            ("mark", "1"),
            ("pull", "N"),
            ("per_s", "s^-1"),
        ] {
            let word = Word {
                dim: units.parse(unit).unwrap(),
                meaning: "for the tests".into(),
            };
            settings.words.insert(name.into(), word);
        }
        let library = library(&units, &settings);

        let light = settings.world.get("c");
        let more = json!({
            "coin_": {"unit": "coin", "of": {"coin": 1}, "tags": ["counted"]},
            "sheep_": {"unit": "person", "of": {"sheep": 1}, "tags": ["counted", "alone"]},
        });
        let mut kinds = BTreeMap::new();
        for (id, k) in named(&v, "kinds")
            .into_iter()
            .chain(more.as_object().unwrap())
        {
            let kind = Kind::read(&units, &settings.words, light, id, k).unwrap();
            kinds.insert(id.clone(), kind);
        }
        let ids: BTreeSet<String> = rows(&v, "laws").iter().map(id_of).collect();
        let mut reactions = BTreeMap::new();
        for r in rows(&v, "reactions") {
            let r = Reaction::read(&units, &kinds, &ids, r).unwrap();
            reactions.insert(r.id.clone(), r);
        }
        let more = json!({
            "hum_": {"sends": {"v": "m s^-1"}, "speed": "w.c"},
            "still_": {"sends": {"v": "m s^-1"}},
        });
        let mut carriers = BTreeMap::new();
        for (id, c) in named(&v, "carriers")
            .into_iter()
            .chain(more.as_object().unwrap())
        {
            let c = Carrier::read(&units, &library, &settings.names(), id, c).unwrap();
            carriers.insert(id.clone(), c);
        }
        let mut book = Book {
            units,
            library,
            settings,
            kinds,
            reactions,
            carriers,
            laws: BTreeMap::new(),
            hash: Hash128([0; 16]),
            meanings: Default::default(),
            molds: Default::default(),
        };
        for l in rows(&v, "laws") {
            let l = read(&book, l).unwrap();
            book.laws.insert(l.id.clone(), l);
        }
        book
    })
}

fn id_of(row: &Value) -> String {
    row.get("id").and_then(Value::as_str).unwrap().to_string()
}

fn read(book: &Book, v: &Value) -> Result<Law, LawsError> {
    let carriers: Vec<&str> = book.carriers.keys().map(String::as_str).collect();
    Law::read(&book.units, &book.settings, &carriers, v)
}

/// Reads and checks a law.
fn accept(v: &Value) -> Result<Law, LawsError> {
    let law = read(book(), v)?;
    verify::law(book(), &law)?;
    Ok(law)
}

fn good(v: Value) -> Law {
    accept(&v).unwrap_or_else(|e| panic!("{v}: {e}"))
}

/// The whole text of the refusal.
fn refused(v: Value, text: &str) {
    match accept(&v) {
        Ok(_) => panic!("accepted: {v}"),
        Err(e) => assert_eq!(e.to_string(), text, "{v}"),
    }
}

fn not_yet(v: Value, what: &str) {
    match accept(&v) {
        Err(LawsError::NotYet { at, what: w }) => {
            assert_eq!((at.as_str(), w.as_str()), ("t", what))
        }
        other => panic!("{v}: {other:?}"),
    }
}

/// `base` with the keys of `more` on top.
fn with(base: Value, more: Value) -> Value {
    let mut out = base.as_object().unwrap().clone();
    out.extend(more.as_object().unwrap().clone());
    Value::Object(out)
}
/// Runs all the time on one node and changes `a.mark`.
fn one(more: Value) -> Value {
    let base = json!({"id": "t", "on": ["a"], "do": [{"state": "a.mark", "by": "a.per_s"}]});
    with(base, more)
}
/// An event between the ends of a link, with a path.
fn two(more: Value) -> Value {
    let base =
        json!({"id": "t", "on": ["a", "b"], "event": true, "when": "l.touch>0", "path": "hand"});
    with(base, more)
}
fn does(act: Value) -> Value {
    one(json!({"do": [act]}))
}
fn does_two(act: Value) -> Value {
    two(json!({"do": [act]}))
}

#[test]
fn every_shipped_law_is_accepted() {
    let laws = &book().laws;
    assert_eq!(laws.len(), 53);
    for law in laws.values() {
        verify::law(book(), law).unwrap_or_else(|e| panic!("{e}"));
        assert!(law.notes.is_empty(), "{}: {:?}", law.id, law.notes);
        assert!(law.status.is_some(), "{}", law.id);
    }
    verify::with_mass(&book().units, &book().library, &book().settings).unwrap();
}

/// The same value with the keys of all its objects written backwards.
fn backwards(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let one = |k: &&String| format!("{}:{}", json!(k), backwards(&v[k.as_str()]));
            let all: Vec<String> = keys.iter().rev().map(one).collect();
            format!("{{{}}}", all.join(","))
        }
        Value::Array(a) => {
            let all: Vec<String> = a.iter().map(backwards).collect();
            format!("[{}]", all.join(","))
        }
        other => other.to_string(),
    }
}

#[test]
fn the_order_of_keys_means_nothing() {
    for row in rows(&shipped("book.json"), "laws") {
        let again = strict::parse("backwards", &backwards(row)).unwrap();
        assert_eq!(read(book(), &again).unwrap(), book().laws[&id_of(row)]);
    }
    let a = good(one(json!({"on": ["a", "b"], "when": "l.touch>0"})));
    let b = good(one(json!({"on": ["b", "a"], "when": "l.touch>0"})));
    assert_eq!(a, b);
}

#[test]
fn lets_stand_in_an_order_in_which_they_can_be_worked_out() {
    let of = |v: &[(&str, &str)]| {
        let lets = v
            .iter()
            .map(|(k, e)| (k.to_string(), Expr::parse(e).unwrap()));
        in_order(lets.collect())
    };
    let sorted = of(&[
        ("a1", "z1+m1"),
        ("b1", "1"),
        ("m1", "z1*2"),
        ("z1", "a.mark"),
    ])
    .unwrap();
    let names: Vec<&str> = sorted.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["b1", "z1", "m1", "a1"]);
    // The circle is u1 and v1; a1 only hangs on it.
    let e = of(&[("a1", "u1"), ("u1", "v1"), ("v1", "u1")]).unwrap_err();
    assert_eq!(e.to_string(), "u1 is worked out from itself");
    refused(
        one(json!({"let": {"x1": "x1+1"}})),
        "t: x1 is worked out from itself",
    );
}

#[test]
fn the_form_of_a_row_is_checked() {
    refused(
        one(json!({"colour": 1})),
        "law t: the kernel does not know \"colour\"; it knows id, on, num, let, when, event, every, at, do, status, source, path, makes_work, outside, note, instead_of",
    );
    refused(
        one(json!({"do": []})),
        "t: does nothing; say what under \"do\"",
    );
    let act = json!({"state": "a.mark", "by": "a.per_s"});
    good(one(json!({"do": vec![act.clone(); 16]})));
    refused(
        one(json!({"do": vec![act; 17]})),
        "t: has 17 actions, at most 16",
    );
    refused(
        one(json!({"status": "sure"})),
        "t: status must be law, fit, model, estimate or decided",
    );
    refused(
        one(json!({"makes_work": " "})),
        "t: makes_work says nothing",
    );
    refused(one(json!({"outside": ""})), "t: outside says nothing");
    refused(one(json!({"path": ""})), "t: path says nothing");
    refused(
        one(json!({"event": true, "every": "1 s"})),
        "t: say \"event\" or \"every\", not both",
    );
    refused(one(json!({"at": "1 s"})), "t: \"at\" needs \"every\"");
    refused(
        one(json!({"every": "0 s", "do": [{"state": "a.mark", "by": 1}]})),
        "t: \"every\" must be at least 0.001 s",
    );
}

#[test]
fn letters_and_references_are_checked() {
    refused(
        one(json!({"on": []})),
        "t: on needs a, the thing it acts on",
    );
    refused(
        one(json!({"on": ["a", "c"]})),
        "t: on has c, the third end of a link, but no b",
    );
    refused(one(json!({"on": ["a", "a"]})), "t: on names a twice");
    refused(one(json!({"on": ["a", "x.y"]})), "t: \"x.y\" is no letter");
    refused(
        one(json!({"on": ["a", "l"]})),
        "t: l has a meaning of its own; choose another letter",
    );
    refused(
        one(json!({"on": ["a", "k"]})),
        "t: say where k is found, by a reference such as {\"k\":\"a.x\"}",
    );
    refused(
        one(json!({"on": {"a": null, "b": "a.home"}})),
        "t: b is no reference; choose another letter for it",
    );
    refused(
        one(json!({"on": {"a": null, "k": "home"}})),
        "t: k: \"home\" is no reference; write a letter, a dot and a name, such as a.x",
    );
    refused(
        one(json!({"on": {"a": null, "k": "f.home"}})),
        "t: k: f.home starts at f, which is not on the row",
    );
    refused(
        one(json!({"on": {"a": null, "k": "f.x", "f": "k.x"}})),
        "t: f is found from itself",
    );
    not_yet(
        one(json!({"on": {"a": null, "k": "a.room"}})),
        "room (rooms)",
    );
}

#[test]
fn names_of_numbers_and_lets_must_be_free() {
    let own =
        |n: &str| format!("t: {n} has a meaning of its own; give the number or let another name");
    for n in ["a", "w", "l", "left", "q"] {
        refused(one(json!({"num": {n: "1 K"}})), &own(n));
        refused(one(json!({"let": {n: "1"}})), &own(n));
    }
    refused(
        one(json!({"num": {"k": 1}, "let": {"k": "2"}})),
        "t: k is both a number and a let",
    );
    refused(
        one(json!({"num": {"pi": 3}})),
        "t: \"pi\" cannot be a name in an expression; use letters, digits and _",
    );
}

#[test]
fn a_draw_in_a_condition_is_refused_and_any_other_is_for_later() {
    let thrown = "t: draw() in a condition would be thrown at every instant; give the row a \"rate\", or a date with \"every\"";
    refused(one(json!({"when": "draw()<0.1"})), thrown);
    refused(one(json!({"when": "draw(1)<0.1", "event": true})), thrown);
    refused(
        one(json!({"let": {"d": "draw()"}, "when": "d<0.1"})),
        thrown,
    );
    not_yet(one(json!({"when": "draw()<0.1", "every": "1 s"})), "draw()");
    let by = json!([{"state": "a.mark", "by": "draw()"}]);
    not_yet(one(json!({"event": true, "do": by})), "draw()");
}

#[test]
fn what_joins_two_things_and_the_path_must_be_said() {
    let heat = json!([{"energy": "5 W", "from": "a", "to": "b"}]);
    refused(
        json!({"id": "t", "on": ["a", "b"], "path": "air", "do": heat.clone()}),
        "t: acts between two things but reads nothing of what joins them",
    );
    let which = "t: say with \"path\" which way it goes, one of air, flame, flow, glow, hand, layer, mouth, pores, push, rays, touch, work";
    let row = json!({"id": "t", "on": ["a", "b"], "when": "l.touch>0", "do": heat});
    refused(row.clone(), which);
    refused(with(row.clone(), json!({"path": "sea"})), which);
    good(with(row, json!({"path": "air"})));
    // Within one node nothing goes anywhere.
    let own = json!([{"energy": "a.spring*a.per_s", "from": "a.spring", "to": "a"}]);
    good(one(json!({"do": own})));
}

#[test]
fn actions_are_read_strictly() {
    refused(
        does(json!({"by": "1", "x": 2})),
        "t: unknown action [by, x]",
    );
    refused(
        does(json!({"state": "a.mark", "turn": "1"})),
        "t: unknown action [state, turn]",
    );
    refused(
        does(json!({"state": "a.mark", "by": "1", "from": "a"})),
        "t state: the kernel does not know \"from\"; it knows state, by, pays",
    );
    refused(
        does(json!({"energy": "1 W", "from": "a"})),
        "t: energy needs a giver and a taker",
    );
    refused(
        does(json!({"move": "1 kg", "of": "water", "from": "a"})),
        "t: a move needs \"of\" (which kind), a giver and a taker",
    );
    refused(
        does(json!({"push": "a.pull"})),
        "t: a push needs \"by\" (who pays for its work) or \"to\" (who takes the heat)",
    );
    refused(
        does_two(json!({"move": "1 kg", "of": "water", "from": "radiant_heat", "to": "a"})),
        "t: a load of radiant_heat is handed over when it arrives; no row can take it on the way",
    );
    refused(
        does_two(json!({"move": "1 kg", "of": "water", "from": "a.spring", "to": "b"})),
        "t: a kind is moved from node to node; a.spring holds only energy",
    );
    refused(
        does(json!({"state": "w.g", "by": "1"})),
        "t: the world row cannot be changed by a law; put the quantity in a node of the place",
    );
    refused(
        does(json!({"send": "hum_", "with": {"v": "w.c"}, "from": "a"})),
        "t: \"from\" says who gives the energy; say how much (\"energy\")",
    );
    refused(
        does(json!({"energy": "1 W", "from": "a.b.c", "to": "a"})),
        "t: \"a.b.c\" gives and takes nothing; write a letter, a letter with a store such as a.x, a carrier or w",
    );
}

#[test]
fn a_place_is_changed_neither_by_set_nor_by_state() {
    let put = "t: where a thing stands is changed by {\"put\":\"a\",\"in\":...,\"at\":...}, so that height and motion are booked";
    refused(does(json!({"set": "a.in", "to": "b"})), put);
    refused(does(json!({"state": "a.in", "by": "1"})), put);
    refused(
        does(json!({"state": "a.x", "by": "1 m s^-1"})),
        "t: a.x is motion; only a push changes it",
    );
    refused(
        does(json!({"state": "a.vx", "by": "1 m s^-2"})),
        "t: a.vx is motion; only a push changes it",
    );
}

#[test]
fn what_is_kept_is_no_state() {
    for x in [
        "T", "m", "C", "heat", "gas", "kg.water", "n.water", "height", "water",
    ] {
        refused(
            does(json!({"state": format!("a.{x}"), "by": "1"})),
            &format!("t: a.{x} is conserved or follows from what is conserved; use energy, move or turn with a giver and a taker"),
        );
    }
    refused(
        one(json!({"on": ["a", "b"], "do": [{"state": "l.far", "by": "1"}]})),
        "t: l.far is worked out by the kernel",
    );
    refused(
        does(json!({"state": "l.touch", "by": "1"})),
        "t: l.touch needs a link: a row with b in \"on\"",
    );
}

#[test]
fn units_are_checked_everywhere() {
    refused(one(json!({"when": "a.m>5 s"})), "t: compares kg with s");
    refused(one(json!({"when": "a.m"})), "t: a.m is no condition");
    refused(one(json!({"let": {"x1": "a.m+a.T"}})), "t: adds kg to K");
    refused(
        does_two(json!({"move": "5 kg", "of": "coin_", "from": "a", "to": "b"})),
        "t: 5 kg has unit kg, needs coin",
    );
    good(does_two(
        json!({"move": "5 coin", "of": "coin_", "from": "a", "to": "b"}),
    ));
    // The same amount all the time is an amount per second.
    let coins =
        json!({"event": false, "do": [{"move": "5 coin", "of": "coin_", "from": "a", "to": "b"}]});
    refused(two(coins), "t: 5 coin has unit coin, needs s^-1 coin");
    refused(
        does(json!({"push": "a.m*w.g*(1 s)", "by": "a.spring"})),
        "t: a.m*w.g*(1 s) has unit kg m s^-1, needs kg m s^-2",
    );
    good(one(
        json!({"event": true, "do": [{"push": "a.m*w.g*(1 s)", "by": "a.spring"}]}),
    ));
    refused(
        does(json!({"state": "a.mark", "by": "1"})),
        "t: 1 has unit 1, needs s^-1",
    );
    refused(one(json!({"every": "5 m"})), "t: 5 m has unit m, needs s");
    refused(
        does(json!({"send": "hum_", "with": {"v": "1 m"}})),
        "t: 1 m has unit m, needs m s^-1",
    );
}

#[test]
fn every_name_must_mean_something() {
    refused(
        one(json!({"when": "a.odd>0"})),
        "t: no word \"odd\" in the book; add it to \"words\" with its unit and meaning",
    );
    refused(one(json!({"when": "b.T>1 K"})), "t: b is not on the row");
    refused(
        one(json!({"when": "l.touch>0"})),
        "t: l.touch needs a link: a row with b in \"on\", or sum()",
    );
    refused(
        one(json!({"when": "r.T_b>0 K"})),
        "t: r.T_b needs r in \"on\"",
    );
    refused(
        one(json!({"when": "w.odd>0"})),
        "t: no constant or cycle \"odd\" in the book",
    );
    refused(
        one(json!({"when": "odd>0"})),
        "t: unknown name \"odd\"; it is no number and no let of this row",
    );
    refused(
        one(json!({"when": "left>0 kg"})),
        "t: unknown name \"left\"; it is no number and no let of this row",
    );
    refused(one(json!({"when": "a.kg.odd>0 kg"})), "t: unknown kind odd");
    refused(
        one(json!({"when": "a.gets.odd.v>0"})),
        "t: unknown carrier odd",
    );
    refused(
        one(json!({"when": "a.gets.hum_.odd>0"})),
        "t: \"odd\" is not felt of hum_; it gives v",
    );
    refused(
        one(json!({"when": "a.kg.counted>0 coin"})),
        "t: the kinds with the tag counted are counted in person and coin; name one kind",
    );
    good(one(
        json!({"when": "a.kg.alone>1 person and a.n.gas>0 kg and a.age>1 s and w.day<0.5"}),
    ));
    good(one(
        json!({"when": "a.gets.hum_.v>0.1*w.c and a.height>0 J and a.C>0 J K^-1"}),
    ));
}

#[test]
fn energy_and_kinds_come_from_somewhere() {
    let outside = "t: energy from or to the outside needs a reason under \"outside\"";
    let gift = json!({"path": "hand", "do": [{"energy": "5 W", "from": "w", "to": "a"}]});
    refused(one(gift.clone()), outside);
    good(with(one(gift), json!({"outside": "a hand that turns it"})));
    let coins = json!({"event": true, "path": "hand", "do": [{"move": "5 coin", "of": "coin_", "from": "w", "to": "a"}]});
    refused(
        one(coins.clone()),
        "t: makes or ends coin_; say why under \"outside\"",
    );
    good(with(one(coins), json!({"outside": "the mint"})));
    let any = json!({"event": true, "path": "hand", "outside": "x", "do": [{"move": "5 kg", "of": "gas", "from": "w", "to": "a"}]});
    refused(
        one(any),
        "t: says only the tag gas of what comes from the outside; name the kind",
    );
    let round = json!({"path": "hand", "outside": "x", "do": [{"move": "5 kg", "of": "water", "from": "w", "to": "w"}]});
    refused(one(round), "t: moves water from the outside to the outside");
    refused(
        does_two(json!({"move": "1 kg", "of": "odd", "from": "a", "to": "b"})),
        "t: unknown kind odd",
    );
    refused(
        does_two(json!({"energy": "1 J", "from": "a.mark", "to": "b"})),
        "t: a.mark is no store of energy; its unit is not J",
    );
    refused(
        does_two(json!({"energy": "1 J", "from": "a", "to": "k"})),
        "t: k is not on the row",
    );
}

#[test]
fn heat_becomes_work_only_by_something() {
    let row = does_two(json!({"energy": "5 J", "from": "a", "to": "b.spring"}));
    refused(
        row.clone(),
        "t: turns heat of a into b.spring; say under \"makes_work\" by what (an expanding gas, a cell)",
    );
    let law = good(with(row, json!({"makes_work": "a cell"})));
    assert_eq!(law.makes_work.as_deref(), Some("a cell"));
    good(does_two(
        json!({"energy": "5 J", "from": "a.spring", "to": "b.spring"}),
    ));
}

#[test]
fn energy_under_way_is_taken_only_as_it_arrives() {
    let takes = |amount: &str, from: &str| {
        one(json!({"path": "rays", "do": [{"energy": amount, "from": from, "to": "a"}]}))
    };
    refused(
        takes("5 W", "radiant_heat"),
        "t: takes energy from radiant_heat without reading how much of it arrived (a.gets.radiant_heat...)",
    );
    good(takes("a.catch*a.gets.radiant_heat.flux", "radiant_heat"));
    refused(takes("5 W", "hum_"), "t: hum_ carries no energy");
}

#[test]
fn what_is_sent_must_fit_the_carrier() {
    refused(does(json!({"send": "odd"})), "t: unknown carrier odd");
    refused(
        does(json!({"send": "still_", "with": {"v": "w.c"}})),
        "t: still_ has no speed, so it would never arrive",
    );
    refused(does(json!({"send": "light"})), "t: light sends P, eta");
    refused(
        does(json!({"send": "radiant_heat", "with": {"P": "5 W"}})),
        "t: radiant_heat carries energy; say how much (\"energy\") and out of which store (\"from\")",
    );
    refused(
        does(json!({"send": "hum_", "with": {"v": "w.c"}, "energy": "5 W"})),
        "t: hum_ carries no energy",
    );
    let law = good(does(
        json!({"send": "radiant_heat", "with": {"P": "5 W"}, "energy": "5 W"}),
    ));
    let [Act::Send {
        energy: Some((_, from)),
        ..
    }] = law.acts.as_slice()
    else {
        panic!("{law:?}")
    };
    assert_eq!(*from, End::Node("a".into()));
}

#[test]
fn motion_is_pushed_and_its_inertia_is_paid() {
    refused(
        does(json!({"push": "a.pull", "along": "odd", "by": "a.spring"})),
        "t: no motion \"odd\" in the book",
    );
    refused(
        does(json!({"state": "a.I", "by": "1 kg m^2 s^-1"})),
        "t: a.I is the inertia of a motion; say with \"pays\" which store gives or takes the work of changing it",
    );
    good(does(
        json!({"state": "a.I", "by": "1 kg m^2 s^-1", "pays": "a.spring"}),
    ));
    refused(
        does(json!({"state": "a.mark", "by": "a.per_s", "pays": "a.spring"})),
        "t: a.mark is no inertia of a motion; nobody has to pay for its change (\"pays\")",
    );
}

#[test]
fn a_drive_and_a_brake_in_one_push_are_noted() {
    let note =
        ["one push holds a drive and a brake; only their difference is paid. Write two rows"];
    let push = |f: &str| does(json!({"push": f, "by": "a.spring"}));
    assert_eq!(good(push("a.pull-a.m*a.per_s*a.vx")).notes, note);
    let hidden = json!({"let": {"brake": "a.m*a.per_s*a.vx"}, "do": [{"push": "a.pull-brake", "by": "a.spring"}]});
    assert_eq!(good(one(hidden)).notes, note);
    // Another speed than that of the push is no brake, and neither is a product.
    assert!(good(push("a.pull-a.m*a.per_s*a.vz")).notes.is_empty());
    assert!(good(push("-a.m*a.per_s*a.vx")).notes.is_empty());
}

#[test]
fn reactions_and_their_laws_name_each_other() {
    let turn = json!([{"turn": "left*a.per_s"}]);
    refused(
        one(json!({"do": [{"turn": "1 kg s^-1"}]})),
        "t: turn needs r in \"on\"",
    );
    refused(
        one(json!({"on": ["a", "r"], "do": turn.clone()})),
        "t: no reaction names it under \"by\"",
    );
    refused(
        one(json!({"id": "boil"})),
        "boil: reaction boiling water names it under \"by\", but it has no r in \"on\"",
    );
    let boils = |more: Value| {
        with(
            json!({"id": "boil", "on": ["a", "r"], "do": turn.clone()}),
            more,
        )
    };
    good(boils(json!({"when": "a.T>r.T_b and q<0 J kg^-1"})));
    refused(
        boils(json!({"do": [{"turn": "left"}]})),
        "boil: left has unit kg, needs kg s^-1",
    );
    refused(
        boils(json!({"when": "r.odd>0"})),
        "boil: reaction boiling water has no number \"odd\"",
    );
    refused(
        boils(json!({"do": [{"turn": "left*a.per_s", "gas": "b"}]})),
        "boil: b is not on the row",
    );
}

#[test]
fn a_reaction_of_gases_alone_has_nothing_left() {
    let mut book = book().clone();
    let turn = BTreeMap::from([("oxygen".to_string(), -1.0), ("nitrogen".to_string(), 1.0)]);
    let gases = Reaction {
        id: "gases".into(),
        turn,
        by: BTreeSet::from(["t".to_string()]),
        num: BTreeMap::new(),
        keeps: Some(BTreeSet::new()),
        reverse: false,
    };
    book.reactions.insert(gases.id.clone(), gases);
    let row = |amount: &str| one(json!({"on": ["a", "r"], "do": [{"turn": amount}]}));
    let law = read(&book, &row("a.gaskg*a.per_s")).unwrap();
    verify::law(&book, &law).unwrap();
    let law = read(&book, &row("left*a.per_s")).unwrap();
    assert_eq!(
        verify::law(&book, &law).unwrap_err().to_string(),
        "t: left: reaction gases uses up only gases; read their amounts instead"
    );
}

#[test]
fn the_heat_of_a_reaction_is_told_per_unit_of_what_is_used_up() {
    let mut book = book().clone();
    let swap = Reaction {
        id: "swap".into(),
        turn: BTreeMap::from([("coin_".to_string(), -1.0), ("sheep_".to_string(), 1.0)]),
        by: BTreeSet::from(["t".to_string()]),
        num: BTreeMap::new(),
        keeps: Some(BTreeSet::new()),
        reverse: false,
    };
    book.reactions.insert(swap.id.clone(), swap);
    let told = |when: &str| {
        let row = json!({"on": ["a", "r"], "when": when, "do": [{"turn": "left*a.per_s"}]});
        let law = read(&book, &one(row)).unwrap();
        verify::law(&book, &law).map_err(|e| e.to_string())
    };
    told("q<1 J coin^-1 and left>1 coin").unwrap();
    assert_eq!(
        told("q<1 J kg^-1").unwrap_err(),
        "t: compares kg m^2 s^-2 coin^-1 with m^2 s^-2"
    );
}

#[test]
fn a_row_may_take_the_place_of_another() {
    let law = good(one(json!({"instead_of": "river"})));
    assert_eq!(law.instead_of, ["river"]);
    let law = good(one(json!({"instead_of": ["river", "burn"]})));
    assert_eq!(law.instead_of, ["burn", "river"]);
    refused(
        one(json!({"instead_of": "odd"})),
        "t: instead_of: no law \"odd\" in the book",
    );
    refused(
        one(json!({"instead_of": "t"})),
        "t: instead_of names the law itself",
    );
}

#[test]
fn a_third_partner_is_found_by_a_reference() {
    let law = good(json!({
        "id": "t", "on": {"a": null, "k": "a.home", "f": "k.owner"}, "event": true, "path": "hand",
        "when": "a.kg.coin_>=5 coin and known(k.guard) and same(f, a.friend)",
        "do": [{"move": "5 coin", "of": "coin_", "from": "a", "to": "k"}]
    }));
    assert_eq!(law.on["k"].as_deref(), Some("a.home"));
    assert!(!law.reacts);
    refused(
        one(json!({"when": "same(a.home)"})),
        "t: same needs 2 letters or references such as a.x",
    );
    refused(
        one(json!({"when": "known(a.m+a.m)"})),
        "t: known compares letters or references such as a.x, not numbers",
    );
    refused(
        one(json!({"when": "known(k.home)"})),
        "t: k is not on the row",
    );
}

#[test]
fn neighbours_are_summed_over_links() {
    good(one(json!({"when": "sum(b.mark*l.touch)>=a.mark"})));
    good(one(
        json!({"when": "most(b.T, a.T)>a.T and least(b.T)<a.T"}),
    ));
    refused(
        one(json!({"when": "most(b.T, a.m)>a.T"})),
        "t: most of different units",
    );
    refused(
        one(json!({"when": "sum(b.T)>a.m"})),
        "t: compares K with kg",
    );
    // The neighbour is known only inside.
    refused(
        one(json!({"when": "sum(b.mark)>b.mark"})),
        "t: b is not on the row",
    );
    refused(
        one(json!({"when": "sum(b.T>a.T)>1"})),
        "t: sum of a condition; write if(..., 1, 0)",
    );
    good(one(json!({"when": "sum(if(b.T>a.T, 1, 0))>1"})));
    // How many neighbours there are is not known yet, so this is no date step below 1 ms.
    good(one(
        json!({"every": "sum(0.0005 s)", "do": [{"state": "a.mark", "by": 1}]}),
    ));
}

#[test]
fn a_running_row_may_choose_but_not_jump() {
    good(does(
        json!({"state": "a.mark", "by": "if(a.T>5 K, a.per_s, 0*a.per_s)"}),
    ));
    refused(
        does(json!({"state": "a.mark", "by": "floor(a.mark)*a.per_s"})),
        "t: floor() jumps; count with a state and an event row",
    );
    // The same inside a formula, and inside one that this one calls.
    for id in ["math.bisection_steps", "math.one_step_more_"] {
        let steps = format!("{id}(L=1+a.mark,e=0.1)");
        refused(
            does(json!({"state": "a.mark", "by": format!("{steps}*a.per_s")})),
            &format!("t: {id} uses floor(), which jumps; count with a state and an event row"),
        );
        good(one(
            json!({"event": true, "do": [{"state": "a.mark", "by": steps}]}),
        ));
    }
    let counts = json!([{"state": "a.mark", "by": "floor(a.mark)"}]);
    good(one(json!({"event": true, "do": counts.clone()})));
    let law = good(one(json!({"every": "3600 s", "at": "60 s", "do": counts})));
    assert!(matches!(law.timing, Timing::Every { at: Some(_), .. }));
    good(one(json!({"when": "a.m>5 kg and a.m<=1e3 kg"})));
}

#[test]
fn what_the_next_branch_brings_is_refused_by_name() {
    for key in ["near", "rate", "ask", "choices"] {
        not_yet(one(json!({key: "1"})), key);
    }
    for act in ["make", "join", "cut", "end", "set", "split", "put"] {
        not_yet(does(json!({act: "a"})), act);
    }
    for (key, what) in [
        ("to", "send to one receiver (to)"),
        ("far", "send over a given way (far)"),
        ("of", "send a load (of)"),
        ("amount", "send a load (amount)"),
        ("says", "send a message (says)"),
    ] {
        not_yet(does(json!({"send": "hum_", key: "a"})), what);
        // The same in an event between two, on a date, with energy, and before anything else that is wrong with it.
        not_yet(
            does_two(json!({"send": "hum_", "with": {"v": "w.c"}, key: "b"})),
            what,
        );
        let dated = json!([{"send": "hum_", "with": {"v": "w.c"}, key: "a"}]);
        not_yet(one(json!({"every": "1 s", "do": dated})), what);
        not_yet(
            does(
                json!({"send": "radiant_heat", "with": {"P": "5 W"}, "energy": "5 W", "from": "a", key: "a"}),
            ),
            what,
        );
        not_yet(does(json!({"send": "odd", key: "a", "odd": 1})), what);
    }
    for (when, what) in [
        ("a.count>1", "count (groups)"),
        ("a.aboard>1 kg", "aboard (rooms)"),
        ("a.in>1", "in (rooms)"),
        ("known(a.gets.hum_.from)", "the reference gets.hum_.from"),
        ("a.gets.hum_.says>1", "gets.hum_.says"),
        ("a.gets.hum_.from>1", "gets.hum_.from"),
        ("a.gets.hum_.back>1", "gets.hum_.back"),
        ("same(a.room, a.home)", "room (rooms)"),
        ("sum(b.mark, b.room)>1", "sum with a second input"),
        ("known(a.room)", "room (rooms)"),
        ("most(b.T, b.room)>5 K", "room (rooms)"),
        (
            "same(a.gets.hum_.from, a.home)",
            "the reference gets.hum_.from",
        ),
    ] {
        not_yet(one(json!({"when": when})), what);
    }
    // Not only in a condition.
    for word in ["says", "from", "back"] {
        let (read, what) = (format!("a.gets.hum_.{word}"), format!("gets.hum_.{word}"));
        not_yet(does(json!({"send": "hum_", "with": {"v": read}})), &what);
        not_yet(
            does(json!({"state": "a.mark", "by": format!("{read}*a.per_s")})),
            &what,
        );
        not_yet(one(json!({"let": {"d": read}, "when": "d>1"})), &what);
    }
    not_yet(
        one(json!({"on": {"a": null, "k": "a.gets.hum_.from"}})),
        "the reference gets.hum_.from",
    );
    not_yet(one(json!({"near": "2 m", "odd": 1})), "near");
}

#[test]
fn the_energy_that_goes_with_mass_is_checked() {
    let check = |energy: &str| {
        let mut s = book().settings.clone();
        s.with_mass = vec![WithMass {
            store: "height".into(),
            energy: Expr::parse(energy).unwrap(),
        }];
        verify::with_mass(&book().units, &book().library, &s).map_err(|e| e.to_string())
    };
    check("w.g*(a.z-b.z)").unwrap();
    assert_eq!(
        check("w.g").unwrap_err(),
        "with_mass height: energy: w.g has unit m s^-2, needs m^2 s^-2"
    );
    // What the kernel works out for a node is not read here, only words.
    let e = check("w.g*a.T").unwrap_err();
    assert!(
        e.starts_with("with_mass height: energy: \"a.T\" means nothing here"),
        "{e}"
    );
}
