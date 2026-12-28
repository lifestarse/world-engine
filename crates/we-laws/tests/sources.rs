//! Files put together: forms, repeats, changed settings, the hash, and the verdict for each row.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use we_laws::source::FileKind;
use we_laws::{check, Checked, Sources, World};

fn shipped(name: &str) -> Value {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../laws");
    serde_json::from_str(&fs::read_to_string(dir.join(name)).unwrap()).unwrap()
}

fn of(files: &[&Value]) -> Sources {
    let mut s = Sources::default();
    for (i, v) in files.iter().enumerate() {
        s.add(&format!("f{i}"), &v.to_string()).unwrap();
    }
    s
}

fn hash(files: &[&Value]) -> String {
    of(files).hash().unwrap().hex()
}

/// The refusal of the second file, after the first was taken.
fn refused(first: &Value, second: &Value) -> String {
    let mut s = of(&[first]);
    s.add("later", &second.to_string()).unwrap_err().to_string()
}

fn faults(c: &Checked, sort: &str, id: &str) -> Vec<String> {
    let row = c.rows.iter().find(|r| r.sort == sort && r.id == id);
    row.unwrap()
        .faults
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// A few rows of every sort. The formulas are real ones, cut to those that call no other.
fn small() -> (Value, Value) {
    let library = shipped("library.json");
    let rows: Vec<Value> = library["formulas"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| !f["expr"].as_str().unwrap().contains('.'))
        .take(3)
        .cloned()
        .collect();
    assert_eq!(rows.len(), 3);
    let mut book = shipped("book.json");
    book["kinds"]["rock"]["tags"] = json!(["hard", "grey"]);
    (Value::Array(rows), book)
}

#[test]
fn each_form_of_a_file_is_known() {
    let mut s = Sources::default();
    let (formulas, book) = small();
    let node = json!({"nodes": {"n": {}}});
    for (v, kind) in [
        (formulas.clone(), FileKind::Formulas),
        (json!({"about": 1, "formulas": formulas}), FileKind::Library),
        (book, FileKind::Book),
        (json!({"one": node, "two": node}), FileKind::Things),
        (
            json!({"thing": {"three": node}, "book": {}}),
            FileKind::Bundle,
        ),
        (
            json!({"law": {"id": "l"}, "carrier": {"c": {}}}),
            FileKind::Bundle,
        ),
    ] {
        assert_eq!(s.add("f", &v.to_string()).unwrap(), kind);
    }
}

#[test]
fn a_file_of_no_known_form_is_refused() {
    let node = json!({"nodes": {"n": {}}});
    for (v, want) in [
        (json!({}), "later: is empty"),
        (json!(5), "later: must be an object with keys"),
        (
            json!({"kinds": {}, "colour": 1}),
            "later: the kernel does not know \"colour\"; it knows units, kinds",
        ),
        (
            json!({"law": {"id": "l"}, "colour": 1}),
            "later: the kernel does not know \"colour\"; it knows book, things",
        ),
        (
            json!({"one": node, "two": 1}),
            "because \"two\" has no nodes",
        ),
        (
            json!({"world": node}),
            "can be read as things and as a book",
        ),
        (
            json!({"formulas": [], "laws": []}),
            "the kernel does not know \"laws\"; it knows formulas, aliases, groups, about",
        ),
        (
            json!({"laws": [{"id": "l"}, {"do": []}]}),
            "later: row 2 of laws has no text under \"id\"",
        ),
        (
            json!([{"id": 5}]),
            "later: row 1 of the list has no text under \"id\"",
        ),
        (
            json!({"with_mass": [{"energy": "1"}]}),
            "row 1 of with_mass has no text under \"store\"",
        ),
        (json!({"kinds": {"": {}}}), "later: a kind without a name"),
        (json!({"laws": {}}), "later: laws must be a list"),
        (
            json!({"kinds": []}),
            "later: kinds must be an object with names",
        ),
        (
            json!({"paths": "air"}),
            "later: paths must be a list of texts",
        ),
        (
            json!({"fields": [1]}),
            "later: fields must be a list of texts",
        ),
    ] {
        let e = refused(&json!({"world": {}}), &v);
        assert!(e.contains(want), "{v}: {e}");
    }
    let e = Sources::default().add("f", r#"{"world":{"g":1,"g":2}}"#);
    let e = e.unwrap_err().to_string();
    assert!(e.starts_with("f: the key \"g\" is given twice"), "{e}");
}

#[test]
fn an_equal_row_may_come_again_and_a_different_one_may_not() {
    let a = json!({"kinds": {"k": {"of": {"x": 1}, "tags": ["p", "q"]}},
        "laws": [{"id": "l", "do": []}], "reactions": [{"id": "r", "by": ["l", "m"]}]});
    let b = json!({"kinds": {"k": {"tags": ["q", "p"], "of": {"x": 1}}},
        "laws": [{"do": [], "id": "l"}], "reactions": [{"id": "r", "by": ["m", "l"]}]});
    let s = of(&[&a, &b]);
    assert!(s.changed().is_empty());
    assert_eq!(s.hash().unwrap(), of(&[&a]).hash().unwrap());
    // The later file names the row.
    let c = check(&s, false);
    assert_eq!(c.rows.len(), 3);
    assert!(c.rows.iter().all(|r| r.file == "f1"));

    for (v, want) in [
        (json!({"kinds": {"k": {"of": {"x": 2}}}}), "kind k"),
        (json!({"law": {"id": "l", "do": [1]}}), "law l"),
        (
            json!({"reactions": [{"id": "r", "by": ["l"]}]}),
            "reaction r",
        ),
    ] {
        assert_eq!(
            refused(&a, &v),
            format!("{want}: is also in f0, with other content; choose another id")
        );
    }
    let one = json!({"t": {"nodes": {"n": {}}}});
    let two = json!({"t": {"nodes": {"m": {}}}});
    assert!(refused(&one, &two).starts_with("thing t: is also in f0"));
    let twice = json!({"laws": [{"id": "l"}, {"id": "l", "do": []}]});
    assert!(refused(&one, &twice).starts_with("law l: is also in later"));
    let formula = json!([{"id": "x.y", "expr": "1"}]);
    let other = json!([{"id": "x.y", "expr": "2"}]);
    assert!(refused(&formula, &other).starts_with("formula x.y: is also in f0"));
    let group = json!({"formulas": [], "groups": [{"quantity": "q", "why": "1"}]});
    let other = json!({"formulas": [], "groups": [{"quantity": "q", "why": "2"}]});
    assert!(refused(&group, &other).starts_with("group q: is also in f0"));
}

#[test]
fn a_changed_setting_is_said() {
    let a = json!({"world": {"g": "9.80665 m s^-2", "c": "3e8 m s^-1"}, "cycles": {"day": "86400 s"},
        "law_of_heat": true, "paths": ["air"], "fields": ["height"]});
    let b = json!({"world": {"g": "3.71 m s^-2", "c": "3e8 m s^-1"}, "cycles": {"day": "88775 s"},
        "law_of_heat": false, "paths": ["work", "air"]});
    let s = of(&[&a, &b]);
    let mut changed = s.changed().to_vec();
    changed.sort();
    assert_eq!(
        changed,
        [
            "cycle day: 88775 s instead of 86400 s",
            "law_of_heat: false instead of true",
            "world g: 3.71 m s^-2 instead of 9.80665 m s^-2",
        ]
    );
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let settings = c.book.unwrap().settings;
    assert_eq!(settings.world["g"].value, 3.71);
    assert_eq!(settings.cycles["day"], 88_775_000);
    assert!(!settings.law_of_heat);
    assert_eq!(
        settings.paths.unwrap().into_iter().collect::<Vec<_>>(),
        ["air", "work"]
    );
    assert!(settings.fields.contains("height"));
}

/// The shipped `world` and `cycles` are those of Earth; a file of a scenario gives another world, and what runs there runs by it.
#[test]
fn a_scenario_file_gives_another_world() {
    let stone = json!({"fallen": {"nodes": {"it": {
        "stuff": {"rock": "1 kg"}, "energy": {"height": "0 J"}, "state": {"z": "100 m", "vz": "0 m s^-1"}
    }}}});
    let mars = json!({
        "world": {"g": "3.71 m s^-2", "T_air": "210 K", "p_air": "610 Pa"},
        "cycles": {"day": "88775 s"}
    });
    let shipped = [
        shipped("library.json"),
        shipped("book.json"),
        shipped("things.json"),
    ];
    let runs = |files: &[&Value]| {
        let s = of(files);
        let mut changed = s.changed().to_vec();
        changed.sort();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let book = Arc::new(c.book.unwrap());
        let mut w = World::new(book.clone(), World::TOLERANCE).unwrap();
        w.place("fallen", &c.things["fallen"]).unwrap();
        w.run_to(2000).unwrap();
        let get = |word: &str| w.get("fallen.it", word).unwrap().unwrap().value;
        (changed, book, [get("z"), get("vz"), get("T")])
    };
    let base = [&shipped[0], &shipped[1], &shipped[2], &stone];
    let (changed, earth, on_earth) = runs(&base);
    assert!(changed.is_empty(), "{changed:?}");
    let mut with_mars = base.to_vec();
    with_mars.push(&mars);
    let (changed, other, on_mars) = runs(&with_mars);
    assert_eq!(
        changed,
        [
            "cycle day: 88775 s instead of 86400 s",
            "world T_air: 210 K instead of 288.15 K",
            "world g: 3.71 m s^-2 instead of 9.80665 m s^-2",
            "world p_air: 610 Pa instead of 101325 Pa",
        ]
    );
    // A fall of 2 s: z = 100 m - g t^2 / 2, vz = -g t.
    for (got, g, t_air) in [(on_earth, 9.80665, 288.15), (on_mars, 3.71, 210.0)] {
        assert!((got[0] - (100.0 - 2.0 * g)).abs() < 0.05, "{got:?}");
        assert!((got[1] + 2.0 * g).abs() < 0.02, "{got:?}");
        assert!((got[2] - t_air).abs() < 0.01, "{got:?}");
    }
    // What the file does not name stays as it was, and so do the laws.
    let (a, b) = (&earth.settings, &other.settings);
    assert_eq!((b.world["g"].value, b.cycles["day"]), (3.71, 88_775_000));
    assert_eq!(b.cycles["year"], a.cycles["year"]);
    for name in ["c", "G", "rho_w", "R_planet"] {
        assert_eq!(a.world[name].value, b.world[name].value, "{name}");
    }
    assert!(earth.laws.keys().eq(other.laws.keys()));
    assert_ne!(earth.hash, other.hash);
}

#[test]
fn a_world_constant_says_which_formulas_it_changes() {
    let row = |id: &str, value: f64, unit: &str| {
        json!({
            "id": id, "science": "tests", "title": "Way", "kind": "value", "status": "law", "expr": "k*t",
            "in": {"t": {"unit": "1", "desc": "made up"}},
            "const": {"k": {"value": value, "unit": unit, "source": "made up"}},
            "out": {"name": "way", "unit": unit}, "valid": "in tests",
            "source": [{"title": "Tests", "year": 2026}],
            "examples": [{"in": {"t": 1}, "out": value}], "used_for": "tests"
        })
    };
    let formulas = json!([
        row("t.second", 5.0, "1"),
        row("t.first", 3.0, "1"),
        row("t.other_unit", 3.0, "m"),
        row("t.equal", 2.0, "1"),
    ]);
    let book = json!({"world": {"k": "2", "nobody": "4"}});
    let c = check(&of(&[&formulas, &book]), true);
    assert!(c.ok(), "{:?}", c.first_fault());
    let notes = |sort: &str, id: &str| {
        let row = c.rows.iter().find(|r| r.sort == sort && r.id == id);
        row.unwrap().notes.clone()
    };
    assert_eq!(
        notes("world", "k"),
        ["replaces the constant k of these formulas: t.first, t.second"]
    );
    assert_eq!(notes("world", "nobody"), [""; 0]);
    assert_eq!(notes("formula", "t.first"), [""; 0]);
}

#[test]
fn a_failed_file_leaves_no_trace() {
    let a = json!({"world": {"g": "9.8 m s^-2"}, "laws": [{"id": "l", "do": []}]});
    let bad = json!({"book": {"world": {"g": "1 m s^-2"}, "paths": ["air"], "kinds": {"new": {}}},
        "carrier": {"new": {}}, "law": {"id": "l", "do": [1]}});
    let mut s = of(&[&a]);
    let before = format!("{s:?}");
    assert!(s.add("later", &bad.to_string()).is_err());
    assert_eq!(format!("{s:?}"), before);
}

/// JSON text with the keys of every object, the rows of every list of rows and every set in reverse order.
fn backwards(key: &str, v: &Value) -> String {
    let rows = [
        "laws",
        "reactions",
        "checks",
        "by",
        "tags",
        "fields",
        "paths",
        "formulas",
        "keeps",
        "on",
        "instead_of",
        "adds",
        "shares",
    ];
    match v {
        Value::Array(a) => {
            let mut items: Vec<String> = a.iter().map(|x| backwards("", x)).collect();
            if rows.contains(&key) {
                items.reverse();
            }
            format!("[{}]", items.join(","))
        }
        Value::Object(m) => {
            let one = |(k, x): (&String, &Value)| format!("{}:{}", json!(k), backwards(k, x));
            let mut items: Vec<String> = m.iter().map(one).collect();
            items.reverse();
            format!("{{{}}}", items.join(","))
        }
        other => other.to_string(),
    }
}

#[test]
fn the_order_of_rows_keys_and_files_does_not_change_the_hash() {
    let (formulas, mut book) = small();
    // Every list whose order says nothing has two entries somewhere. Nobody reads the rows here.
    book["reactions"][0]["keeps"] = json!(["Fe", "O"]);
    book["laws"][0]["instead_of"] = json!(["one", "two"]);
    book["carriers"]["light"]["adds"] = json!(["P", "eta"]);
    let want = hash(&[&formulas, &book]);

    let mut s = Sources::default();
    s.add("b", &backwards("", &book)).unwrap();
    s.add("a", &backwards("formulas", &formulas)).unwrap();
    assert_eq!(s.hash().unwrap().hex(), want);

    // Each key of the book in a file of its own.
    let mut s = Sources::default();
    for (k, v) in book.as_object().unwrap().iter().rev() {
        s.add(k, &json!({k.as_str(): v}).to_string()).unwrap();
    }
    s.add("z", &json!({"formulas": formulas}).to_string())
        .unwrap();
    assert_eq!(s.hash().unwrap().hex(), want);
}

/// Adds the path of every number, and of every text with a digit in it.
fn numbers(v: &Value, path: &str, out: &mut Vec<String>) {
    match v {
        Value::Number(_) => out.push(path.to_string()),
        Value::String(s) if s.contains(|c: char| c.is_ascii_digit()) => out.push(path.to_string()),
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                numbers(x, &format!("{path}/{i}"), out);
            }
        }
        Value::Object(m) => {
            for (k, x) in m {
                let k = k.replace('~', "~0").replace('/', "~1");
                numbers(x, &format!("{path}/{k}"), out);
            }
        }
        _ => {}
    }
}

/// Another number at this place.
fn turn(v: &mut Value) {
    if let Some(x) = v.as_f64() {
        *v = json!(x + 1.0 + x.abs());
        return;
    }
    let text = v.as_str().unwrap().to_string();
    let at = text.find(|c: char| c.is_ascii_digit()).unwrap();
    let digit = text[at..=at].parse::<u32>().unwrap();
    *v = json!(format!(
        "{}{}{}",
        &text[..at],
        (digit + 1) % 10,
        &text[at + 1..]
    ));
}

#[test]
fn every_changed_number_changes_the_hash_and_a_changed_thing_does_not() {
    let (formulas, book) = small();
    let formulas = json!({"formulas": formulas,
        "groups": [{"quantity": "q", "members": ["x.y"], "prefer": "x.y", "why": "1 reason"}]});
    let want = hash(&[&formulas, &book]);
    for file in 0..2 {
        let mut paths = Vec::new();
        numbers([&formulas, &book][file], "", &mut paths);
        assert!(paths.len() > 20, "{}", paths.len());
        for p in paths {
            let mut both = [formulas.clone(), book.clone()];
            turn(both[file].pointer_mut(&p).unwrap());
            assert_ne!(hash(&[&both[0], &both[1]]), want, "{p}");
        }
    }

    let mut things = shipped("things.json");
    assert_eq!(hash(&[&formulas, &book, &things]), want);
    let one = things.as_object_mut().unwrap().values_mut().next().unwrap();
    one["nodes"]["here"]["outside"] = json!(false);
    assert_eq!(hash(&[&formulas, &book, &things]), want);
}

/// A book with one link law on two kinds, and formulas.
fn standing() -> Value {
    json!({
        "world": {"T_air": "288.15 K", "g": "9.8 m s^-2"},
        "words": {"held": ["J", "what is stored"], "size": ["m", "how long it is"], "span": ["m", "how wide it is"]},
        "kinds": {
            "good": {"of": {"x": 1}}, "bad": {"of": {"x": 1}},
            "mix": {"of": {"x": 1}}
        },
        "reactions": [{"id": "turns", "turn": {"bad": -1, "mix": 1}, "by": ["reacts"]}],
        "laws": [
            {"id": "reads", "on": ["a"], "when": "a.kg.bad>1 kg", "event": true, "do": [{"state": "a.size", "by": "1 m"}]},
            {"id": "reacts", "on": ["a", "r"], "do": [{"turn": "left/(10 s)"}]},
            {"id": "stands", "on": ["a"], "when": "a.kg.good>1 kg", "event": true, "do": [{"state": "a.size", "by": "1 m"}]}
        ]
    })
}

#[test]
fn a_row_that_stands_on_a_refused_one_says_so() {
    let good = check(&of(&[&standing()]), false);
    assert!(good.ok(), "{:?}", good.first_fault());

    let mut v = standing();
    v["kinds"]["bad"]["of"] = json!({"x": 0.5});
    let things = json!({"t": {"nodes": {"n": {"colour": 1}}}});
    let c = check(&of(&[&v, &things]), false);
    assert!(!c.ok());
    assert!(c.book.is_none() && c.things.is_empty());
    let kind = faults(&c, "kind", "bad");
    assert_eq!(kind.len(), 1);
    assert!(
        kind[0].contains("its composition adds up to 0.500"),
        "{kind:?}"
    );
    assert_eq!(
        faults(&c, "law", "reads"),
        ["law reads: cannot be checked: kind bad is refused"]
    );
    assert_eq!(
        faults(&c, "reaction", "turns"),
        ["reaction turns: cannot be checked: kind bad is refused"]
    );
    assert_eq!(
        faults(&c, "law", "reacts"),
        ["law reacts: cannot be checked: reaction turns is refused"]
    );
    assert!(faults(&c, "law", "stands").is_empty());
    assert_eq!(
        faults(&c, "thing", "t"),
        ["thing t: cannot be checked: the book has faults"]
    );
    // Sorted by file, sort and id.
    let order: Vec<_> = c.rows.iter().map(|r| (&r.file, r.sort, &r.id)).collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
}

#[test]
fn a_tag_must_not_be_called_like_a_kind() {
    let kinds = |tag: &str| {
        let first = json!({"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1", "tags": [tag]});
        json!({"kinds": {"k1": first, "k2": {"of": {"e": 1}}}})
    };
    let c = check(&of(&[&kinds("k2")]), false);
    let want = "kind k1: the tag k2 is also a kind; choose another name";
    assert_eq!(faults(&c, "kind", "k1"), [want]);
    let c = check(&of(&[&kinds("loose")]), false);
    assert!(c.ok(), "{:?}", c.first_fault());
}

#[test]
fn a_row_keeps_its_own_fault_beside_a_refused_one() {
    let mut v = standing();
    v["kinds"]["bad"]["of"] = json!({"x": 0.5});
    v["laws"][0]["colour"] = json!(1);
    v["kinds"]["mix"]["shade"] = json!(1);
    let c = check(&of(&[&v]), false);
    let own = faults(&c, "law", "reads");
    assert!(own[0].contains("does not know \"colour\""), "{own:?}");
    let own = faults(&c, "kind", "mix");
    assert!(own[0].contains("does not know \"shade\""), "{own:?}");
}

#[test]
fn a_refused_word_constant_or_unit_is_named_by_those_who_use_it() {
    let mut v = standing();
    v["words"]["size"] = json!(["m", ""]);
    let c = check(&of(&[&v]), false);
    assert_eq!(faults(&c, "word", "size").len(), 1);
    for law in ["reads", "stands"] {
        assert_eq!(
            faults(&c, "law", law),
            [format!(
                "law {law}: cannot be checked: word size is refused"
            )]
        );
    }

    let mut v = standing();
    v["world"]["g"] = json!("9.8 kg s^-2 x");
    v["laws"][2]["when"] = json!("a.size>w.g*(1 s^2)");
    let c = check(&of(&[&v]), false);
    assert_eq!(faults(&c, "world", "g").len(), 1);
    assert_eq!(
        faults(&c, "law", "stands"),
        ["law stands: cannot be checked: world g is refused"]
    );

    let mut v = standing();
    v["units"] = json!({"sheaf": "a bound bundle", "J": "a new joule", "crate": ""});
    v["kinds"]["bad"] = json!({"unit": "crate", "of": {"x": 1}});
    v["kinds"]["good"] = json!({"unit": "sheaf", "of": {"x": 1}});
    let c = check(&of(&[&v]), false);
    assert_eq!(
        faults(&c, "unit", "J"),
        ["unit J: the unit \"J\" exists already"]
    );
    assert_eq!(
        faults(&c, "unit", "crate"),
        ["unit crate: needs a meaning, as a text"]
    );
    assert!(faults(&c, "unit", "sheaf").is_empty());
    assert!(faults(&c, "kind", "good").is_empty());
    assert_eq!(
        faults(&c, "kind", "bad"),
        ["kind bad: cannot be checked: unit crate is refused"]
    );
}

#[test]
fn a_refused_formula_is_named_by_its_callers_and_all_faults_are_found() {
    let row = |id: &str, expr: &str, out: f64| {
        json!({"id": id, "science": "test", "title": "t", "kind": "value", "status": "law", "expr": expr,
            "in": {"A": {"unit": "m", "desc": "a length"}}, "out": {"name": "B", "unit": "m"},
            "valid": "always", "source": [{"title": "made for this test", "year": 2026}],
            "examples": [{"in": {"A": 2.0}, "out": out}], "used_for": "test"})
    };
    let good = json!([row("t.one", "2*A", 4.0), row("t.two", "t.one(A=A)", 4.0)]);
    let c = check(&of(&[&good]), true);
    assert!(c.ok(), "{:?}", c.first_fault());

    let bad = json!([
        row("t.one", "A*A", 4.0),
        row("t.two", "t.one(A=A)", 4.0),
        row("t.wrong", "2*A", 5.0)
    ]);
    let c = check(&of(&[&bad]), true);
    assert_eq!(faults(&c, "formula", "t.one").len(), 1);
    assert_eq!(
        faults(&c, "formula", "t.two"),
        ["formula t.two: cannot be checked: formula t.one is refused"]
    );
    let wrong = faults(&c, "formula", "t.wrong");
    assert!(wrong[0].contains("computed 4, source says 5"), "{wrong:?}");
    // Without the examples only the units speak.
    let c = check(&of(&[&bad]), false);
    assert!(faults(&c, "formula", "t.wrong").is_empty());
}

#[test]
fn things_made_during_play_are_a_named_gap() {
    let mut v = standing();
    v["shapes"] = json!({"heap": {"par": {}}});
    let c = check(&of(&[&v]), false);
    let e = faults(&c, "shape", "heap");
    assert!(e[0].contains("is not in this build yet"), "{e:?}");
}
