//! Runs whose every bit was recorded: a change that only makes the kernel faster must not move one.
//!
//! `tests/data/prints.json` was written by the build of commit a6a75c9 (`we laws run`), before laws were kept from one binding to the next. For each
//! case of the prototype that this build runs, without the inputs and openings of the case, and for the shipped things placed together
//! (`shipped`), it holds the last instant, how many words, events and gaps are told there, and a digest of all of them.
//!
//! The digest is `hash128` over lines of text, each with a line end: `<node or link> <word> <the 16 hex digits of its f64, or none>`, nodes before links, all
//! by name; then `<ms> <law> <node> <done>` for each event; then `<first ms> <at> <sort> <text>` for each gap.
//!
//! A commit that means to move bits says so, shows that every case stays in its band (`run_cases`), and writes the file anew.
#![allow(clippy::unwrap_used)]

mod common;

use common::case::{data, Case};
use common::Plan;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use we_core::canon::hash128;
use we_laws::{check, Sources, World};

/// The entry of the shipped things.
const SHIPPED: &str = "shipped";

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn prints() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/prints.json");
    serde_json::from_str(&read(&path)).unwrap()
}

/// A world as it is told, in the form of an entry of the file.
fn print(w: &World) -> Value {
    let mut lines = Vec::new();
    let places = w.places();
    for name in places.nodes.keys().chain(places.links.keys()) {
        let mut words = w.words(name).unwrap();
        words.sort();
        for word in words {
            let now = w.get(name, &word).unwrap();
            let bits = now.map_or("none".to_string(), |q| {
                format!("{:016x}", q.value.to_bits())
            });
            lines.push(format!("{name} {word} {bits}"));
        }
    }
    let words = lines.len();
    for e in w.events() {
        lines.push(format!("{} {} {} {}", e.at_ms, e.law, e.node, e.done));
    }
    for g in w.gaps() {
        let n = &g.note;
        lines.push(format!("{} {} {} {}", g.first_ms, n.at, n.sort, n.text));
    }
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    json!({
        "at_ms": w.now_ms(),
        "words": words,
        "events": w.events().len(),
        "gaps": w.gaps().count(),
        "hash": hash128(text.as_bytes()).hex(),
    })
}

/// A case without what a hand does in it, run to an instant.
fn alone(id: &str, at_ms: &Value) -> World {
    let mut row = data(id);
    for key in ["inputs", "reopen"] {
        row[key] = json!([]);
    }
    row["read"]["signals"] = json!([]);
    row["read"]["at_ms"] = json!([at_ms]);
    let case = Case::of(row, None).unwrap_or_else(|e| panic!("{id}: {e}"));
    case.run(&Plan::default()).last
}

#[test]
fn every_case_runs_to_the_recorded_bits() {
    let prints = prints();
    let mut faults = Vec::new();
    let mut runs = 0;
    for (id, want) in prints.as_object().unwrap() {
        if id != SHIPPED {
            let got = print(&alone(id, &want["at_ms"]));
            if got != *want {
                faults.push(format!("{id}: {got} was {want}"));
            }
            runs += 1;
        }
    }
    assert_eq!(runs, 84);
    assert!(faults.is_empty(), "{faults:#?}");
}

#[test]
fn the_shipped_things_in_one_world_run_to_the_recorded_bits() {
    let laws: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../laws");
    let mut s = Sources::default();
    for name in ["library.json", "book.json", "things.json"] {
        s.add(name, &read(&laws.join(name))).unwrap();
    }
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    for (id, thing) in &c.things {
        w.place(id, thing).unwrap();
    }
    let want = &prints()[SHIPPED];
    let until = want["at_ms"].as_i64().unwrap();
    w.run_to(until).unwrap();
    assert_eq!(print(&w.look(until).unwrap()), *want);
}
