//! The table "Refusals, each with its reason" of the design (section 5), row by row, through the front door only:
//! the shipped files and one small file for each case go through [`Sources`] and [`check`].
//!
//! Many cases are checked at once. That shows two things more: a refused row does not hide the fault of another
//! file, and no shipped row is blamed for it.
//!
//! Two rows of the table are missing here, because they need things that act:
//! * the same exchange in two laws, "one of them must go": the laws must be bound to nodes (laws-run, commit 2);
//! * cold that warms the hot, "would make heat run uphill": it is found while running (laws-run, commit 3).
//!
//! The end of the file holds what branch 2 (laws-living) brings: each of it is refused by its name.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::path::Path;
use we_laws::source::FileKind;
use we_laws::{check, Checked, LawsError, Sources};

const PUT: &str = "where a thing stands is changed by {\"put\":\"a\",\"in\":...,\"at\":...}, so that height and motion are booked";

/// One small file, and what must be said about one of its rows.
struct Case {
    file: Value,
    sort: &'static str,
    id: &'static str,
    text: String,
}

fn case(sort: &'static str, id: &'static str, file: Value, text: &str) -> Case {
    Case {
        file,
        sort,
        id,
        text: text.to_string(),
    }
}

/// A law in a file of its own, with the words and kinds of `more`; the refusal begins with the id of the law.
fn law_with(id: &'static str, more: Value, row: Value, why: &str) -> Case {
    let mut row = row;
    row["id"] = json!(id);
    let mut file = more;
    file["laws"] = json!([row]);
    case("law", id, file, &format!("{id}: {why}"))
}

fn law(id: &'static str, row: Value, why: &str) -> Case {
    law_with(id, json!({}), row, why)
}

/// A thing with one node in a file of its own; the refusal begins with the place of the node.
fn node(id: &'static str, row: Value, why: &str) -> Case {
    let file = json!({ id: { "nodes": { "n": row } } });
    case("thing", id, file, &format!("{id}.n: {why}"))
}

fn shipped(s: &mut Sources, name: &str) -> FileKind {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../laws")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    s.add(name, &text).unwrap()
}

/// Checks the shipped files together with all cases.
fn checked(cases: &[Case]) -> Checked {
    let mut s = Sources::default();
    assert_eq!(shipped(&mut s, "library.json"), FileKind::Library);
    assert_eq!(shipped(&mut s, "book.json"), FileKind::Book);
    assert_eq!(shipped(&mut s, "things.json"), FileKind::Things);
    for c in cases {
        let name = format!("{} {}", c.sort, c.id);
        s.add(&name, &c.file.to_string())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    check(&s, false)
}

/// Each case has its one fault with exactly its text. The other rows of its file have none, unless they stand on
/// the refused row. No shipped row has a fault, but for the things when there is no book.
fn refused(cases: &[Case]) -> Checked {
    let c = checked(cases);
    assert!(!c.ok());
    for r in &c.rows {
        let texts: Vec<String> = r.faults.iter().map(ToString::to_string).collect();
        let row = format!("{} {} of {}", r.sort, r.id, r.file);
        if let Some(case) = cases.iter().find(|x| x.sort == r.sort && x.id == r.id) {
            assert_eq!(texts, [case.text.as_str()], "{row}");
            continue;
        }
        let told_elsewhere = |t: &String| t.contains(": cannot be checked: ");
        let own_file = cases
            .iter()
            .any(|x| r.file == format!("{} {}", x.sort, x.id));
        let may_wait = own_file || (r.sort == "thing" && c.book.is_none());
        assert!(
            texts.is_empty() || (may_wait && texts.iter().all(told_elsewhere)),
            "{row}: {texts:?}"
        );
    }
    for x in cases {
        assert!(
            c.rows.iter().any(|r| r.sort == x.sort && r.id == x.id),
            "{} {} has no verdict",
            x.sort,
            x.id
        );
    }
    c
}

/// As [`refused`], and each of the cases is a feature of a later branch, not a mistake.
fn later(cases: &[Case]) {
    let c = refused(cases);
    for x in cases {
        assert!(x.text.ends_with(" is not in this build yet"), "{}", x.text);
        let row = c.rows.iter().find(|r| r.sort == x.sort && r.id == x.id);
        let faults = &row.unwrap().faults;
        assert!(
            matches!(faults.as_slice(), [LawsError::NotYet { .. }]),
            "{}: {faults:?}",
            x.id
        );
    }
}

/// A kind that is counted, and not in kg.
fn coins() -> Value {
    json!({"kinds": {"coin_": {"unit": "coin", "of": {"coin": 1}}}})
}

#[test]
fn the_rows_of_a_book_are_refused_with_the_reasons_of_the_design() {
    let c = refused(&[
        // Firewood with too much heat.
        case(
            "kind",
            "firewood",
            json!({"kinds": {"firewood": {"of": {"C": 0.5, "H": 0.06, "O": 0.44}, "h": "-0.49e6 J kg^-1"}}}),
            "firewood: its h gives 2.44e+07 J/kg when burned, its elements allow about 2e+07",
        ),
        // 1e18 J in one kg.
        case(
            "kind",
            "hot_iron",
            json!({"kinds": {"hot_iron": {"of": {"Fe": 1}, "h": "1e18 J kg^-1"}}}),
            "kind hot_iron: holds 1e+18 J/kg, more than its mass is worth (8.99e+16 J/kg)",
        ),
        // Heat into a spring.
        law_with(
            "winds.a.spring",
            json!({"words": {"spring": ["J", "what a wound spring holds"]}}),
            json!({"on": ["a", "b"], "path": "work",
                "do": [{"energy": "l.draught*(a.T-b.T)", "from": "a", "to": "b.spring"}]}),
            "turns heat of a into b.spring; say under \"makes_work\" by what (an expanding gas, a cell)",
        ),
        // Coins from nowhere.
        law_with(
            "mints",
            coins(),
            json!({"on": ["a"], "every": "1 s", "path": "hand",
                "do": [{"move": "1 coin", "of": "coin_", "from": "w", "to": "a"}]}),
            "makes or ends coin_; say why under \"outside\"",
        ),
        // Radium into lead, unexplained.
        case(
            "reaction",
            "decay of radium",
            json!({
                "kinds": {"radium": {"of": {"Ra": 1}}, "lead": {"of": {"Pb": 1}}},
                "reactions": [{"id": "decay of radium", "turn": {"radium": -1, "lead": 1}, "by": ["decays"]}],
                "laws": [{"id": "decays", "on": ["a", "r"], "do": [{"turn": "left/a.spread"}]}]
            }),
            "decay of radium: does not keep: Pb +1, Ra -1",
        ),
        // A word nobody explained.
        law(
            "reads.odd",
            json!({"on": ["a"], "event": true, "when": "a.odd>0", "do": [{"state": "a.lit", "by": "1"}]}),
            "no word \"odd\" in the book; add it to \"words\" with its unit and meaning",
        ),
        // Changing a place by set or state.
        law(
            "place.by.set",
            json!({"on": ["a", "b"], "event": true, "do": [{"set": "a.in", "to": "b"}]}),
            PUT,
        ),
        law(
            "place.by.state",
            json!({"on": ["a"], "event": true, "do": [{"state": "a.in", "by": "1"}]}),
            PUT,
        ),
        // The place along an axis is a number, so the reason is another one, as in the prototype.
        law(
            "axis.by.state",
            json!({"on": ["a"], "event": true, "do": [{"state": "a.x", "by": "1 m"}]}),
            "a.x is motion; only a push changes it",
        ),
        // Coins counted in kg.
        law_with(
            "pays.in.kg",
            coins(),
            json!({"on": ["a", "b"], "event": true, "when": "l.touch>0", "path": "hand",
                "do": [{"move": "5 kg", "of": "coin_", "from": "a", "to": "b"}]}),
            "5 kg has unit kg, needs coin",
        ),
        // a.m>5 s
        law(
            "weighs.time",
            json!({"on": ["a"], "event": true, "when": "a.m>5 s", "do": [{"state": "a.lit", "by": "1"}]}),
            "compares kg with s",
        ),
        // Below the table: energy without a giver.
        law(
            "gives.for.nothing",
            json!({"on": ["a"], "do": [{"energy": "1 W", "to": "a"}]}),
            "energy needs a giver and a taker",
        ),
        // A wrong unit inside a call.
        law(
            "calls.wrong",
            json!({"on": ["a", "b"], "path": "rays", "do": [{
                "energy": "heat.radiation_exchange(T1=a.m,T2=b.T,A1=a.lid,A2=a.lid,e1=0.9,e2=0.9,F12=l.view)",
                "from": "a", "to": "b"
            }]}),
            "heat.radiation_exchange: T1 is kg, needs K",
        ),
        // A law that reads nothing of its link.
        law(
            "from.anywhere",
            json!({"on": ["a", "b"], "path": "air", "do": [{"energy": "1 W", "from": "a", "to": "b"}]}),
            "acts between two things but reads nothing of what joins them",
        ),
        // An unknown kind.
        law(
            "moves.gold",
            json!({"on": ["a", "b"], "event": true, "when": "l.touch>0", "path": "hand",
                "do": [{"move": "1 kg", "of": "gold", "from": "a", "to": "b"}]}),
            "unknown kind gold",
        ),
    ]);
    assert!(c.book.is_none() && c.things.is_empty());
}

#[test]
fn things_are_refused_with_the_reasons_of_the_design() {
    let ledger =
        |what: &str, most: &str| format!("{what} is more than the ledger can hold ({most})");
    let purse = json!({"book": coins(), "things": {"purse": {"nodes": {"n": {"stuff": {"coin_": "5 kg"}}}}}});
    let c = refused(&[
        // Persons as a plain number.
        case(
            "thing",
            "village",
            json!({
                "book": {
                    "kinds": {"people": {"unit": "person", "of": {"person": 1}}},
                    "words": {"folk": ["person", "how many people live here"]}
                },
                "things": {"village": {"nodes": {"n": {"state": {"folk": "1000 person"}}}}}
            }),
            "village.n: folk counts something that is kept; describe a kind and put it under stuff, \
             or say \"about\": true if it only speaks of them",
        ),
        node(
            "oddity",
            json!({"par": {"odd": "1"}}),
            "no word \"odd\" in the book; add it to \"words\" with its unit and meaning",
        ),
        case("thing", "purse", purse, "purse.n: coin_: 5 kg has unit kg, needs coin"),
        // An unknown key.
        case(
            "thing",
            "painted",
            json!({"painted": {"nodes": {"n": {"colour": "red"}}}}),
            "node painted.n: the kernel does not know \"colour\"; \
             it knows stuff, energy, state, par, ref, outside, T, age",
        ),
        // Below the table: an unknown kind, more than the ledger holds.
        node(
            "ring",
            json!({"stuff": {"gold": "1 kg"}}),
            "unknown kind gold; describe it first",
        ),
        node(
            "giant",
            json!({"stuff": {"rock": "1e30 kg"}}),
            &ledger("rock: 1e+30", "2.48e+27"),
        ),
        node(
            "hoard",
            json!({"energy": {"held": "1e40 J"}}),
            &ledger("held: 1e+40", "1.7e+38"),
        ),
    ]);
    // The book is not at fault, and the shipped things are read.
    assert!(c.book.is_some());
    assert_eq!(c.things.len(), 5);
}

#[test]
fn an_unknown_key_is_refused_in_every_sort_of_row() {
    let act = json!({"state": "a.lit", "by": "1", "colour": 1});
    let files = [
        (
            "formula",
            "t.painted",
            json!([{"id": "t.painted", "colour": 1}]),
        ),
        (
            "group",
            "paint",
            json!({"formulas": [], "groups": [{"quantity": "paint", "colour": 1}]}),
        ),
        ("kind", "paint", json!({"kinds": {"paint": {"colour": 1}}})),
        (
            "check",
            "paints",
            json!({"checks": [{"id": "paints", "colour": 1}]}),
        ),
        (
            "reaction",
            "paints",
            json!({"reactions": [{"id": "paints", "colour": 1}]}),
        ),
        (
            "law",
            "paints",
            json!({"laws": [{"id": "paints", "colour": 1}]}),
        ),
        (
            "law",
            "paints.once",
            json!({"laws": [{"id": "paints.once", "on": ["a"], "event": true, "do": [act]}]}),
        ),
        (
            "carrier",
            "paint_smell",
            json!({"carriers": {"paint_smell": {"colour": 1}}}),
        ),
        (
            "motion",
            "depth",
            json!({"motions": {"depth": {"colour": 1}}}),
        ),
        (
            "with_mass",
            "sunk",
            json!({"fields": ["sunk"], "with_mass": [{"store": "sunk", "colour": 1}]}),
        ),
    ];
    let cases: Vec<Case> = files
        .into_iter()
        .map(|(sort, id, file)| case(sort, id, file, ""))
        .collect();
    let c = checked(&cases);
    for x in &cases {
        let row = c.rows.iter().find(|r| r.sort == x.sort && r.id == x.id);
        let texts: Vec<String> = row
            .unwrap()
            .faults
            .iter()
            .map(ToString::to_string)
            .collect();
        let [text] = texts.as_slice() else {
            panic!("{} {}: {texts:?}", x.sort, x.id)
        };
        let want = "the kernel does not know \"colour\"; it knows ";
        assert!(text.contains(want), "{} {}: {text}", x.sort, x.id);
    }
}

#[test]
fn a_carrier_that_runs_with_time_is_refused() {
    let row = |speed: &str| json!({"carriers": {"tide": {"sends": {"P": "W"}, "speed": speed}}});
    refused(&[case(
        "carrier",
        "tide",
        row("w.c*(1+w.day)"),
        "carrier tide: speed: reads w.day, which runs with time; send it as a value",
    )]);
}

#[test]
fn what_branch_2_brings_to_a_book_is_refused_by_name() {
    let gap = |what: &str| format!("{what} is not in this build yet");
    let timed = |id: &'static str, key: &str| {
        let mut row = json!({"on": ["a"], "do": [{"state": "a.lit", "by": "1"}]});
        row[key] = json!("2 m");
        law(id, row, &gap(key))
    };
    let does = |id: &'static str, act: Value, what: &str| {
        law(
            id,
            json!({"on": ["a", "b"], "event": true, "do": [act]}),
            &gap(what),
        )
    };
    later(&[
        case(
            "kind",
            "well",
            json!({"kinds": {"well": {"unit": "person", "whole": true, "of": {"person": 1}}}}),
            &gap("kind well: whole (counted kinds)"),
        ),
        timed("t.near", "near"),
        timed("t.rate", "rate"),
        timed("t.ask", "ask"),
        timed("t.choices", "choices"),
        does(
            "t.draw",
            json!({"state": "a.lit", "by": "draw()"}),
            "draw()",
        ),
        does(
            "t.pace",
            json!({"state": "a.time_rate", "by": "1"}),
            "time_rate other than 1",
        ),
        does("t.make", json!({"make": "heap", "by": "a.held"}), "make"),
        does("t.join", json!({"join": {"a": "a", "b": "b"}}), "join"),
        does("t.cut", json!({"cut": "l"}), "cut"),
        does("t.end", json!({"end": "a", "into": "b"}), "end"),
        does("t.set", json!({"set": "a.lord", "to": "b"}), "set"),
        does("t.split", json!({"split": "a", "n": "1"}), "split"),
        does(
            "t.put",
            json!({"put": "a", "in": "b", "at": {"x": "b.x+1 m"}, "by": "a.held"}),
            "put",
        ),
        does(
            "t.parcel",
            json!({"send": "light", "with": {"P": "1 W", "eta": "a.lumens"}, "to": "a.lord"}),
            "send to one receiver (to)",
        ),
        law(
            "t.count",
            json!({"on": ["a"], "event": true, "when": "a.count>1", "do": [{"state": "a.lit", "by": "1"}]}),
            &gap("count (groups)"),
        ),
        case(
            "shape",
            "heap",
            json!({"shapes": {"heap": {"par": {"size": "1 m"}}}}),
            &gap("shapes: shapes (things made during play)"),
        ),
    ]);
}

#[test]
fn what_branch_2_brings_to_a_thing_is_refused_by_name() {
    later(&[
        node(
            "herd",
            json!({"count": 80, "stuff": {"rock": "1 kg"}}),
            "count (groups) is not in this build yet",
        ),
        node(
            "guest",
            json!({"in": "hall"}),
            "in (rooms) is not in this build yet",
        ),
    ]);
}
