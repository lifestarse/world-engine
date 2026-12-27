//! The rows of a book, but for the laws: settings, kinds, tests on kinds, reactions and carriers. The shipped
//! ones are all accepted, and each fault is refused with its reason.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_laws::book::plausible::Plausible;
use we_laws::book::{Carrier, Grain, Kind, Reaction, Settings};
use we_laws::formula::FormulaRow;
use we_laws::{check, Library, Quantity, Sources, Units, World};

fn shipped(name: &str) -> Value {
    let path = format!("{}/../../laws/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    we_laws::json::parse(name, &text).unwrap()
}

fn library(units: &Units, world: &BTreeMap<String, Quantity>) -> Library {
    let v = shipped("library.json");
    let rows = ["formulas", "aliases"]
        .iter()
        .flat_map(|k| v[*k].as_array().unwrap())
        .map(|r| FormulaRow::read(units, r).unwrap())
        .collect();
    let (lib, faults) = Library::build(units, rows, Vec::new(), world);
    assert!(faults.is_empty(), "{faults:?}");
    lib
}

fn object(v: &Value) -> &Map<String, Value> {
    v.as_object().unwrap()
}

fn settings(units: &Units, book: &Value) -> (Settings, Vec<String>) {
    let mut faults = Vec::new();
    let s = Settings::read(units, object(book), &mut faults);
    for (row, e) in &faults {
        let text = e.to_string();
        assert!(text.starts_with(row.as_str()), "{row}: {text}");
    }
    (s, faults.iter().map(|(_, e)| e.to_string()).collect())
}

fn kind_with(units: &Units, words: &Value, id: &str, v: &Value) -> Result<Kind, String> {
    let (s, faults) = settings(units, &json!({ "words": words }));
    assert!(faults.is_empty(), "{faults:?}");
    let light = Quantity::parse(units, "299792458 m s^-1").unwrap();
    Kind::read(units, &s.words, Some(&light), id, v).map_err(|e| e.to_string())
}

fn kind(id: &str, v: Value) -> Result<Kind, String> {
    kind_with(&Units::default(), &json!({}), id, &v)
}

fn has(text: &str, part: &str) {
    assert!(text.contains(part), "\"{text}\" does not say \"{part}\"");
}

#[test]
fn every_shipped_row_is_accepted() {
    let units = Units::default();
    let book = shipped("book.json");
    let (s, faults) = settings(&units, &book);
    assert!(faults.is_empty(), "{faults:?}");
    assert_eq!(s.world.len(), object(&book["world"]).len());
    assert_eq!(s.words.len(), object(&book["words"]).len());
    assert_eq!(s.motions.len(), object(&book["motions"]).len());
    assert_eq!(s.with_mass.len(), 1);
    assert_eq!(s.cycles["day"], 86_400_000);
    assert!(s.law_of_heat);

    let lib = library(&units, &s.world);
    let light = s.world.get("c");
    let mut kinds = BTreeMap::new();
    for (id, v) in object(&book["kinds"]) {
        let k = Kind::read(&units, &s.words, light, id, v).unwrap();
        kinds.insert(id.clone(), k);
    }
    for v in book["checks"].as_array().unwrap() {
        let p = Plausible::read(&units, v).unwrap();
        for k in kinds.values() {
            p.test(&units, &lib, k).unwrap();
        }
        // It is really tested, and nothing is unknown about it.
        assert_eq!(p.test(&units, &lib, &kinds["dry_wood"]), Ok(None));
    }
    let laws: BTreeSet<String> = book["laws"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap().to_string())
        .collect();
    for v in book["reactions"].as_array().unwrap() {
        Reaction::read(&units, &kinds, &laws, v).unwrap();
    }
    for (id, v) in object(&book["carriers"]) {
        let c = Carrier::read(&units, &lib, &s.names(), id, v).unwrap();
        assert_eq!(c.reads_no_cycle(&s.cycles), Ok(()), "{id}");
    }
}

#[test]
fn a_setting_with_a_fault_is_named_and_left_out() {
    let units = Units::default();
    for (book, want) in [
        (
            json!({"words": {"T": ["K", "warmth"]}}),
            "word T: \"T\" is worked out by the kernel; choose another word",
        ),
        (
            json!({"words": {"far": ["m", "way"]}}),
            "\"far\" is worked out by the kernel",
        ),
        (
            json!({"words": {"a.b": ["m", "way"]}}),
            "word a.b: a name must not be empty or have a dot",
        ),
        (
            json!({"words": {"w": "m"}}),
            "word w: must be [unit, meaning]",
        ),
        (json!({"words": {"w": ["m"]}}), "must be [unit, meaning]"),
        (json!({"words": {"w": ["m", " "]}}), "say what it means"),
        (
            json!({"words": {"w": ["feet", "way"]}}),
            "unknown unit \"feet\"",
        ),
        (json!({"words": []}), "words: must be an object with keys"),
        (
            json!({"world": {"x.y": "1 m"}}),
            "world x.y: a name must not",
        ),
        (
            json!({"world": {"x": "big"}}),
            "world x: \"big\" is not a number with a unit",
        ),
        (
            json!({"world": {"d": "1 m"}, "cycles": {"d": "1 s"}}),
            "cycle d: is also a constant",
        ),
        (
            json!({"cycles": {"d": "0.0005 s"}}),
            "cycle d: must be a whole number of ms",
        ),
        (
            json!({"cycles": {"d": "1.0005 s"}}),
            "must be a whole number of ms",
        ),
        (
            json!({"cycles": {"d": "-1 s"}}),
            "must be a whole number of ms",
        ),
        (json!({"cycles": {"d": "1 m"}}), "1 has unit m, needs s"),
        (
            json!({"fields": "height"}),
            "fields: must be a list of texts",
        ),
        (
            json!({"fields": ["heat"]}),
            "fields: \"heat\" is worked out by the kernel",
        ),
        (json!({"paths": [1]}), "paths: must be a list of texts"),
        (
            json!({"law_of_heat": "no"}),
            "law_of_heat: must be true or false",
        ),
        (
            json!({"with_mass": [{"store": "height", "energy": "1 J kg^-1"}]}),
            "with_mass height: \"height\" is not among",
        ),
        (
            json!({"fields": ["height"], "with_mass": [{"store": "height", "energy": "1", "colour": 1}]}),
            "does not know \"colour\"; it knows store, energy",
        ),
        (
            json!({"shapes": {"ball": {}}}),
            "shapes (things made during play) is not in this build yet",
        ),
    ] {
        let (_, faults) = settings(&units, &book);
        assert_eq!(faults.len(), 1, "{book}: {faults:?}");
        has(&faults[0], want);
    }
    let (s, faults) = settings(
        &units,
        &json!({"cycles": {"beat": "1.001 s"}, "shapes": {}, "law_of_heat": false,
                "world": {"g": "3.71 m s^-2", "bad": "x"}}),
    );
    assert_eq!(faults.len(), 1);
    assert_eq!((s.cycles["beat"], s.law_of_heat), (1001, false));
    assert_eq!((s.world.len(), s.paths), (1, None));
}

#[test]
fn a_motion_needs_a_place_its_speed_and_an_inertia() {
    let units = Units::default();
    let words = json!({"x": ["m", "place"], "vx": ["m s^-1", "speed"], "turned": ["1", "angle"],
                       "spin": ["s^-1", "speed of turning"], "I": ["kg m^2", "inertia"]});
    let read = |motions: Value| settings(&units, &json!({"words": words, "motions": motions}));
    let (s, faults) = read(json!({"x": {"speed": "vx", "inertia": "m"},
                                  "turned": {"speed": "spin", "inertia": "I"}}));
    assert!(faults.is_empty(), "{faults:?}");
    assert_eq!(s.motions["turned"].inertia, "I");
    for (motions, want) in [
        (
            json!({"y": {"speed": "vx", "inertia": "m"}}),
            "motion y: no word \"y\" in the book; add it to \"words\" with its unit and meaning",
        ),
        (
            json!({"x": {"speed": "vy", "inertia": "m"}}),
            "no word \"vy\" in the book",
        ),
        (
            json!({"x": {"speed": "spin", "inertia": "m"}}),
            "its speed spin has unit s^-1, needs m s^-1",
        ),
        (
            json!({"x": {"speed": "vx", "inertia": "M"}}),
            "no word \"M\" in the book",
        ),
        (
            json!({"x": {"speed": "vx", "inertia": "I"}}),
            "must be an energy",
        ),
        (
            json!({"x": {"speed": "time_rate", "inertia": "m"}}),
            "motion x: time_rate other than 1 is not in this build yet",
        ),
        (
            json!({"time_rate": {"speed": "vx", "inertia": "m"}}),
            "motion time_rate: time_rate other than 1 is not in this build yet",
        ),
        (json!({"x": {"speed": "vx"}}), "missing inertia"),
        (
            json!({"x": {"speed": "vx", "inertia": "m", "by": 1}}),
            "does not know \"by\"; it knows speed, inertia",
        ),
    ] {
        let (s, faults) = read(motions);
        assert_eq!((faults.len(), s.motions.len()), (1, 0), "{faults:?}");
        has(&faults[0], want);
    }
}

#[test]
fn two_motions_cannot_share_a_speed() {
    let units = Units::default();
    let words = json!({"x": ["m", "place"], "y": ["m", "other place"], "vx": ["m s^-1", "speed"]});
    let motion = json!({"speed": "vx", "inertia": "m"});
    let (s, faults) = settings(
        &units,
        &json!({"words": words, "motions": {"x": motion, "y": motion}}),
    );
    assert_eq!(faults, ["motion y: vx is already the speed of x"]);
    let kept: Vec<&str> = s.motions.keys().map(String::as_str).collect();
    assert_eq!(kept, ["x"]);
}

#[test]
fn a_kind_keeps_its_numbers_per_unit() {
    let units = Units::with_own(["head".to_string()]).unwrap();
    let words = json!({});
    let cow = json!({"unit": "head", "kg": "500 kg", "of": {"head": 1}, "h": "-2 J kg^-1",
                     "c_p": "3 J kg^-1 K^-1", "notice": "0.5 head"});
    let k = kind_with(&units, &words, "cow", &cow).unwrap();
    assert_eq!(
        (k.kg, k.h, k.c_p, k.notice),
        (500.0, -1000.0, 1500.0, Some(0.5))
    );
    assert_eq!(
        (k.grain, k.dim),
        (Grain::Fine, units.parse("head").unwrap())
    );

    // A debt is less than nothing of what is owed.
    let debt = kind("debt", json!({"unit": "coin", "of": {"coin": -1}})).unwrap();
    assert_eq!((debt.of["coin"], debt.kg), (-1.0, 0.0));

    let gold = kind(
        "gold",
        json!({"of": {"Au": 1}, "tags": ["money"], "money": 1}),
    )
    .unwrap();
    assert!(gold.tags.contains("money"));
    assert_eq!((gold.kg, gold.grain), (1.0, Grain::Mass));
}

#[test]
fn a_kind_with_a_fault_is_refused_with_the_reason() {
    for (v, want) in [
        (json!({"of": {"C": 1}, "h": "1e18 J kg^-1"}), "kind x: holds 1e+18 J/kg, more than its mass is worth (8.99e+16 J/kg)"),
        (json!({"of": {"C": 1}, "h": "-1e18 J kg^-1"}), "holds -1e+18 J/kg, more than its mass is worth"),
        (json!({"of": {"C": 0.5, "H": 0.4}}), "kind x: its composition adds up to 0.900"),
        (json!({"of": {}}), "its composition adds up to 0.000"),
        (json!({}), "kind x: missing of"),
        (json!({"of": {"C": "1"}}), "of: C must be a number"),
        (json!({"of": {"mass": 1}}), "mass is always kept"),
        (json!({"of": {"C": 1}, "colour": "red"}), "kind x: the kernel does not know \"colour\"; it knows of, h, c_p, gas, M, unit, whole, kg, notice"),
        (json!({"of": {"C": 1}, "h": "5 J"}), "h: 5 has unit kg m^2 s^-2, needs"),
        (json!({"of": {"C": 1}, "c_p": "5 J kg^-1"}), "c_p: 5 has unit"),
        (json!({"of": {"C": 1}, "c_p": "-5 J kg^-1 K^-1"}), "c_p is negative"),
        (json!({"of": {"C": 1}, "M": "1 kg"}), "M: 1 has unit kg, needs"),
        (json!({"of": {"C": 1}, "M": "0 kg mol^-1"}), "M must be above 0"),
        (json!({"of": {"C": 1}, "gas": true}), "a gas needs \"M\""),
        (json!({"of": {"C": 1}, "gas": true, "unit": "mol", "M": "1 kg mol^-1"}), "a gas must be counted in kg"),
        (json!({"of": {"C": 1}, "notice": "1 s"}), "notice: 1 has unit s, needs kg"),
        (json!({"of": {"C": 1}, "notice": "0 kg"}), "notice must be above 0"),
        (json!({"of": {"C": 1}, "kg": "2 kg"}), "only for a kind that is not counted in kg"),
        (json!({"of": {"coin": 1}, "unit": "coin", "kg": "-1 kg"}), "\"kg\" is negative"),
        (json!({"of": {"coin": 1}, "unit": "coin", "h": "5 J kg^-1"}), "h and c_p are per kg, but it has no mass"),
        (json!({"of": {"coin": 1}, "unit": "coin", "c_p": "5 J kg^-1 K^-1"}), "but it has no mass"),
        (json!({"of": {"C": 1}, "tags": ["gas"]}), "\"gas\" is a key and cannot be a tag"),
        (json!({"of": {"C": 1}, "tags": ["dear"], "dear": 0}), "is also denied"),
        (json!({"of": {"person": 1}, "unit": "person", "whole": true}), "kind x: whole (counted kinds) is not in this build yet"),
        (json!([]), "kind x: must be an object with keys"),
    ] {
        has(&kind("x", v).unwrap_err(), want);
    }
    has(&kind("x.y", json!({"of": {"C": 1}})).unwrap_err(), "a dot");
    has(
        &kind("x/y", json!({"of": {"C": 1}})).unwrap_err(),
        "kind x/y: the name of a kind must not have a /",
    );
    has(
        &kind("gas", json!({"of": {"C": 1}})).unwrap_err(),
        "means all gases",
    );
    let units = Units::default();
    let words = json!({"x": ["m", "place"]});
    let e = kind_with(&units, &words, "x", &json!({"of": {"C": 1}})).unwrap_err();
    has(&e, "kind x: is also a word");
}

/// The test on kinds of the shipped book.
fn shipped_test(units: &Units) -> Plausible {
    Plausible::read(units, &shipped("book.json")["checks"][0]).unwrap()
}

#[test]
fn firewood_with_too_much_heat_is_refused() {
    let units = Units::default();
    let lib = library(&units, &BTreeMap::new());
    let p = shipped_test(&units);
    let wood = |h: &str| {
        let of = json!({"C": 0.5, "H": 0.06, "O": 0.44});
        kind("firewood", json!({"of": of, "h": h})).unwrap()
    };
    let e = p.test(&units, &lib, &wood("-0.49e6 J kg^-1")).unwrap_err();
    assert_eq!(
        e.to_string(),
        "firewood: its h gives 2.44e+07 J/kg when burned, its elements allow about 2e+07"
    );
    assert_eq!(p.test(&units, &lib, &wood("-5e6 J kg^-1")), Ok(None));

    // Another element, or another unit: the test does not concern it.
    let iron = kind(
        "iron",
        json!({"of": {"C": 0.5, "Fe": 0.5}, "h": "9e9 J kg^-1"}),
    )
    .unwrap();
    assert_eq!(p.test(&units, &lib, &iron), Ok(None));
    let heads = kind("heads", json!({"of": {"C": 1}, "unit": "person"})).unwrap();
    assert_eq!(p.test(&units, &lib, &heads), Ok(None));
}

#[test]
fn what_no_formula_knows_is_a_note_and_not_a_fault() {
    let units = Units::default();
    let lib = library(&units, &BTreeMap::new());
    let p = shipped_test(&units);
    // More oxygen than the formula was measured for.
    let odd = kind("odd", json!({"of": {"C": 0.3, "O": 0.7}})).unwrap();
    let note = p.test(&units, &lib, &odd).unwrap().unwrap();
    has(&note, "tells nothing about odd: fuel.heating_value: ");
    has(&note, "is outside");
    // Without carbon the test does not apply, whatever else is unknown.
    let water = kind("water", json!({"of": {"H": 0.1119, "O": 0.8881}})).unwrap();
    assert_eq!(p.test(&units, &lib, &water), Ok(None));
}

fn check_row() -> Value {
    json!({"id": "t", "on": "kind", "shares": ["C", "H"], "num": {"half": 0.5}, "let": {"b": "a+a", "a": "k.C*half"},
           "when": "k.H<0.5", "needs": "b>0.7", "says": "has %(b)s, or %(a)s twice"})
}

#[test]
fn a_test_on_kinds_is_read_strictly() {
    let units = Units::default();
    let lib = library(&units, &BTreeMap::new());
    let part = kind("x", json!({"of": {"C": 0.6, "H": 0.4}})).unwrap();
    let e = Plausible::read(&units, &check_row())
        .unwrap()
        .test(&units, &lib, &part)
        .unwrap_err();
    assert_eq!(e.to_string(), "x: has 0.6, or 0.3 twice");

    for (key, v, want) in [
        ("on", json!("law"), "check t: \"on\" must be \"kind\""),
        ("says", json!("has %(c)s"), "there is no let called \"c\""),
        (
            "says",
            json!("has 5 % of it"),
            "after % there must be (name)s",
        ),
        (
            "colour",
            json!(1),
            "does not know \"colour\"; it knows id, on, shares",
        ),
        ("shares", json!(["C", "C"]), "C is given twice"),
        ("shares", json!(["h"]), "k.h is no share"),
        ("num", json!({"a": 1}), "\"a\" has two meanings"),
        ("num", json!({"pi": 3}), "\"pi\" cannot be a name"),
        ("let", json!({"a": "b", "b": "a"}), "worked out from itself"),
    ] {
        let mut row = check_row();
        row[key] = v;
        has(
            &Plausible::read(&units, &row).unwrap_err().to_string(),
            want,
        );
    }
    for (key, v, want) in [
        ("needs", "b>1 kg", "x: check t: needs: compares 1 with kg"),
        ("needs", "b", "b is no condition"),
        ("when", "k.Fe>0", "\"k.Fe\" means nothing here; known are"),
        ("needs", "b/(k.C-k.C)>1", "x: check t: "),
    ] {
        let mut row = check_row();
        row[key] = json!(v);
        let p = Plausible::read(&units, &row).unwrap();
        has(&p.test(&units, &lib, &part).unwrap_err().to_string(), want);
    }
}

fn metals() -> BTreeMap<String, Kind> {
    let rows = [
        ("radium", json!({"of": {"Ra": 1}, "h": "10 J kg^-1"})),
        ("lead", json!({"of": {"Pb": 1}, "h": "4 J kg^-1"})),
        (
            "coin_",
            json!({"of": {"coin": 1}, "unit": "coin", "kg": "0.01 kg"}),
        ),
    ];
    rows.into_iter()
        .map(|(id, v)| (id.to_string(), kind(id, v).unwrap()))
        .collect()
}

fn reaction(v: &Value) -> Result<Reaction, String> {
    let laws = BTreeSet::from(["decays".to_string()]);
    Reaction::read(&Units::default(), &metals(), &laws, v).map_err(|e| e.to_string())
}

#[test]
fn a_reaction_keeps_its_elements_or_says_what_it_keeps() {
    let turn = json!({"radium": -1, "lead": 1});
    let e = reaction(&json!({"id": "decay", "turn": turn, "by": ["decays"]})).unwrap_err();
    assert_eq!(e, "decay: does not keep: Pb +1, Ra -1");

    let r = reaction(
        &json!({"id": "decay", "turn": turn, "by": ["decays"], "keeps": [],
                             "num": {"half": "5e10 s"}, "reverse": 1}),
    )
    .unwrap();
    assert_eq!(
        (r.keeps.as_ref().map(BTreeSet::len), r.reverse),
        (Some(0), true)
    );
    assert_eq!(r.num["half"].value, 5e10);
    assert_eq!(r.heat(&metals()), 6.0);

    // Mass is kept always, and small amounts are looked at as closely as large ones.
    for (turn, want) in [
        (
            json!({"radium": -1, "lead": 1.2}),
            "does not keep: mass +0.2",
        ),
        (
            json!({"radium": -1, "coin_": 1}),
            "does not keep: mass -0.99",
        ),
    ] {
        let v = json!({"id": "decay", "turn": turn, "by": ["decays"], "keeps": []});
        has(&reaction(&v).unwrap_err(), want);
    }
    let v = json!({"id": "decay", "turn": {"radium": -1e-3, "lead": 1e-3}, "by": ["decays"]});
    has(
        &reaction(&v).unwrap_err(),
        "does not keep: Pb +0.001, Ra -0.001",
    );
}

#[test]
fn a_reaction_with_a_fault_is_refused_with_the_reason() {
    let turn = json!({"radium": -1, "lead": 1});
    for (v, want) in [
        (
            json!({"id": "d", "turn": turn}),
            "reaction d: say with \"by\" which laws drive it",
        ),
        (
            json!({"id": "d", "turn": turn, "by": ["x", "decays"]}),
            "which laws drive it (decays, x)",
        ),
        (
            json!({"id": "d", "turn": {"tin": -1}, "by": ["decays"]}),
            "reaction d: unknown kind tin",
        ),
        (
            json!({"id": "d", "turn": {"lead": 1}, "by": ["decays"]}),
            "nothing is used up",
        ),
        (
            json!({"id": "d", "turn": {"radium": -1, "lead": 0}, "by": ["decays"]}),
            "the amount of lead is 0",
        ),
        (
            json!({"id": "d", "by": ["decays"]}),
            "reaction d: missing turn",
        ),
        (
            json!({"id": "d", "turn": turn, "by": ["decays"], "keeps": ["Au"]}),
            "none of its kinds consists of Au",
        ),
        (
            json!({"id": "d", "turn": turn, "by": ["decays"], "speed": 1}),
            "reaction d: the kernel does not know \"speed\"; it knows id, by, turn, num",
        ),
        (json!({"turn": turn}), "reaction: missing id"),
    ] {
        has(&reaction(&v).unwrap_err(), want);
    }
}

/// Reads a carrier in a world with one constant and two words.
fn carrier(v: Value) -> Result<Carrier, String> {
    let units = Units::default();
    let book = json!({"world": {"c": "3e8 m s^-1"}, "cycles": {"day": "86400 s"},
                      "words": {"ux": ["m s^-1", "speed of the air"], "view": ["1", "share of the view"]}});
    let (s, faults) = settings(&units, &book);
    assert!(faults.is_empty(), "{faults:?}");
    let (lib, _) = Library::build(&units, Vec::new(), Vec::new(), &s.world);
    Carrier::read(&units, &lib, &s.names(), "wave", &v).map_err(|e| e.to_string())
}

#[test]
fn a_carrier_is_read_with_the_units_of_what_is_felt() {
    let units = Units::default();
    // "all" stands first by name and uses the two others.
    let c = carrier(json!({"sends": {"P": "W"}, "num": {"k": 2}, "speed": "w.c",
        "feel": {"all": "half+flux", "half": "flux/k", "flux": "P/(4*pi*r^2)"},
        "within": {"P": [1, 1e25]}, "carries": "energy", "adds": ["P"], "joins": "max", "step": 0.2,
        "least": {"flux": 0.5}, "pass": "l.view*a.view"}))
    .unwrap();
    let order: Vec<&str> = c.feel.iter().map(|(n, _, _)| n.as_str()).collect();
    assert_eq!(order, ["flux", "half", "all"]);
    assert_eq!(c.felt("all"), Some(&units.parse("W m^-2").unwrap()));
    assert_eq!(c.felt("P"), None);
    assert_eq!((c.carries_energy, c.joins_max, c.step), (true, true, 0.2));
    assert_eq!((c.within["P"], c.least["flux"]), ((1.0, 1e25), 0.5));
    assert!(c.pass.is_some() && c.adds.contains("P"));

    let wind = carrier(
        json!({"sends": {"smell": "1"}, "reads": {"b.ux": "m s^-1"}, "speed": "b.ux*dx/r"}),
    );
    let wind = wind.unwrap();
    assert_eq!(wind.reads["b.ux"], units.parse("m s^-1").unwrap());
    // Without "feel" what is sent is felt.
    assert_eq!(wind.felt("smell"), Some(&units.parse("1").unwrap()));
    assert_eq!(
        (wind.step, wind.carries_energy, wind.joins_max),
        (0.1, false, false)
    );

    // With "feel" a sent value can be handed on as it is, and others may use it.
    let both = carrier(json!({"sends": {"P": "W", "eta": "1"}, "speed": "w.c",
        "feel": {"all": "P*eta", "P": "P", "eta": "(eta)"}, "least": {"P": 1}}))
    .unwrap();
    let order: Vec<&str> = both.feel.iter().map(|(n, _, _)| n.as_str()).collect();
    assert_eq!(order, ["P", "eta", "all"]);
    for name in ["P", "all"] {
        assert_eq!(both.felt(name), Some(&units.parse("W").unwrap()), "{name}");
    }

    // Also words of what is outside around the two.
    let through = carrier(json!({"sends": {"smell": "1"}, "reads": {"m.ux": "m s^-1"},
        "speed": "m.ux", "feel": {"near": "smell*m.ux/w.c"}}))
    .unwrap();
    let reads: Vec<&str> = through.reads.keys().map(String::as_str).collect();
    assert_eq!(reads, ["m.ux"]);

    // It may say no speed; a law that sends it is refused then.
    assert_eq!(carrier(json!({"sends": {"P": "W"}})).unwrap().speed, None);
}

/// What `t.q` feels of `t.p`, looked at every `every` ms until `until`, without repetitions. The hum goes at 1e6 m/s and has this `step`.
/// A node with `up` grows quieter by that share in a second; one with `vx` goes east.
fn felt_with(step: f64, p: &Value, q: &Value, every: usize, until: i64) -> Vec<f64> {
    let book = json!({
        "words": {
            "x": ["m", "east"], "y": ["m", "north"], "z": ["m", "up"],
            "vx": ["m s^-1", "how fast it goes east"], "loud": ["1", "how loud it is"],
            "up": ["s^-1", "share that goes in a second"], "hits": ["1", "how often it was heard"]
        },
        "carriers": {"hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "feel": {"near": "v*(10 m/r)"}, "step": step}},
        "laws": [
            {"id": "sounds", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
            {"id": "fades", "on": ["a"], "do": [{"state": "a.loud", "by": "-a.up*a.loud"}]},
            {"id": "moves", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
            {"id": "hears", "on": ["a"], "event": true, "when": "a.gets.hum.near>100", "do": [{"state": "a.hits", "by": "1"}]}
        ]
    });
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    let things = json!({"t": {"nodes": {"p": p, "q": q}}});
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    let mut all = Vec::new();
    for t in (100..=until).step_by(every) {
        w.run_to(t).unwrap();
        let x = w.get("t.q", "gets.hum.near").unwrap().unwrap().value;
        if all.last() != Some(&x) {
            all.push(x);
        }
    }
    assert_eq!(w.gaps().count(), 0);
    all
}

#[test]
fn the_step_of_a_carrier_says_when_what_lasts_is_told_anew() {
    let p = json!({"par": {"x": "0 m", "y": "0 m", "z": "0 m", "up": "0.01 s^-1"}, "state": {"loud": "1"}});
    let q = json!({"par": {"x": "10 m", "y": "0 m", "z": "0 m"}, "state": {"hits": "0"}});
    for step in [0.02, 0.4] {
        let all = felt_with(step, &p, &q, 1_000, 1_000_000);
        assert_eq!(all[0], 1.0);
        assert!(all.len() > 1, "{all:?}");
        for pair in all.windows(2) {
            // Counted against the larger of the two. A step may change it by 2.5 times the step more.
            let size = pair[0].abs().max(pair[1].abs());
            let change = (pair[0] - pair[1]).abs();
            assert!(change > step * size, "{pair:?} with {step}");
            assert!(change < 3.51 * step * size, "{pair:?} with {step}");
        }
    }
}

#[test]
fn the_step_of_a_carrier_says_when_a_walker_is_told_anew() {
    let p = json!({"par": {"x": "0 m", "y": "0 m", "z": "0 m"}, "state": {"loud": "1"}});
    let q = json!({"par": {"y": "0 m", "z": "0 m", "vx": "1 m s^-1"}, "state": {"x": "10 m", "hits": "0"}});
    for step in [0.02, 0.4] {
        let all = felt_with(step, &p, &q, 100, 200_000);
        assert_eq!(all[0], 1.0);
        assert!(all.len() > 2, "{all:?}");
        // One step takes him 2.5 times the step further, but never more than a quarter of the way.
        let most = (1.0 + step) * (1.0 + (2.5 * step).min(0.25));
        for pair in all.windows(2) {
            // It is felt as 10 m / r, so this is how many times as far away he is.
            let further = pair[0] / pair[1];
            assert!(
                further > (1.0 + step) * (1.0 - 1e-9),
                "{pair:?} with {step}"
            );
            assert!(further < most * 1.001, "{pair:?} with {step}");
        }
    }
}

#[test]
fn a_carrier_with_a_fault_is_refused_with_the_reason() {
    for (key, v, want) in [
        (
            "speed",
            json!("r"),
            "carrier wave: speed: r has unit m, needs m s^-1",
        ),
        ("speed", json!("w.g"), "\"w.g\" means nothing here"),
        (
            "speed",
            json!("flux*1 m"),
            "speed: \"flux\" means nothing here",
        ),
        ("feel", json!({"flux": "P+r"}), "flux: adds"),
        (
            "feel",
            json!({"flux": "P>1 W"}),
            "flux is a condition, not a number",
        ),
        (
            "feel",
            json!({"flux": "x", "x": "flux"}),
            "worked out from itself",
        ),
        ("feel", json!({"P": "P/2"}), "\"P\" has two meanings"),
        ("feel", json!({"P": "r"}), "\"P\" has two meanings"),
        ("feel", json!({"r": "r"}), "\"r\" has two meanings"),
        (
            "feel",
            json!({"says": "P"}),
            "\"says\" is told by the kernel",
        ),
        (
            "feel",
            json!({"flux": "a.ux"}),
            "\"a.ux\" means nothing here",
        ),
        ("num", json!({"r": 1}), "\"r\" has two meanings"),
        ("num", json!({"pi": 3}), "\"pi\" cannot be a name"),
        ("carries", json!("mass"), "can only carry \"energy\""),
        ("joins", json!("sum"), "only \"max\" is known"),
        ("adds", json!(["Q"]), "adds: Q is not sent"),
        ("within", json!({"Q": [1, 2]}), "within: Q is not sent"),
        ("within", json!({"P": [2, 1]}), "within: P must be [lo, hi]"),
        ("within", json!({"P": [1]}), "within: P must be [lo, hi]"),
        ("least", json!({"P": 1}), "least: P is not felt"),
        (
            "least",
            json!({"flux": "1 W"}),
            "least: flux must be a number",
        ),
        ("step", json!(0), "step must lie between 0 and 1"),
        ("step", json!(1), "step must lie between 0 and 1"),
        (
            "pass",
            json!("l.shut"),
            "carrier wave: pass: no word \"shut\" in the book",
        ),
        ("pass", json!("r"), "pass: r: only words of the link"),
        ("pass", json!("m.view"), "only words of the link"),
        ("pass", json!("l.ux"), "l.ux has unit m s^-1, needs 1"),
        (
            "reads",
            json!({"c.ux": "m s^-1"}),
            "reads: c.ux must be a word of a. (sender)",
        ),
        (
            "reads",
            json!({"m.ux": "m"}),
            "reads: m.ux is m, the book says m s^-1 (speed of the air)",
        ),
        (
            "reads",
            json!({"m.ux.uy": "m s^-1"}),
            "reads: m.ux.uy must be a word of a. (sender), b. (hearer) or m. (what is outside around them)",
        ),
        (
            "reads",
            json!({"a.odd": "1"}),
            "no word \"odd\" in the book",
        ),
        (
            "reads",
            json!({"a.ux": "m"}),
            "reads: a.ux is m, the book says m s^-1 (speed of the air)",
        ),
        (
            "for",
            json!("x"),
            "carrier wave: the kernel does not know \"for\"; it knows sends, num",
        ),
    ] {
        let mut row = json!({"sends": {"P": "W"}, "speed": "w.c", "feel": {"flux": "P/r^2"}});
        row[key] = v;
        has(&carrier(row).unwrap_err(), want);
    }
    for row in [
        json!({"sends": {}, "speed": "w.c"}),
        json!({"speed": "w.c"}),
    ] {
        let want = "carrier wave: sends nothing, so nobody could hear it";
        has(&carrier(row).unwrap_err(), want);
    }
}

#[test]
fn a_carrier_does_not_run_with_a_cycle() {
    let cycles = BTreeMap::from([("day".to_string(), 86_400_000)]);
    for (row, want) in [
        (
            json!({"sends": {"P": "W"}, "speed": "w.c*(1+w.day)"}),
            "speed: reads w.day, which runs with time; send it as a value",
        ),
        (
            json!({"sends": {"P": "W"}, "speed": "w.c", "feel": {"flux": "P*max(0,w.day)"}}),
            "flux: reads w.day, which runs with time; send it as a value",
        ),
    ] {
        let e = carrier(row).unwrap().reads_no_cycle(&cycles).unwrap_err();
        assert_eq!(e.to_string(), want);
    }
    // A constant of the world stands still.
    let still = carrier(json!({"sends": {"P": "W"}, "speed": "w.c"})).unwrap();
    assert_eq!(still.reads_no_cycle(&cycles), Ok(()));
}
