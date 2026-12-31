//! The kernel knows no row of the shipped files: none of their names stands in its source, neither in the code
//! nor in a comment or a unit test. There is no list of exceptions (`from_design.py` of the prototype).
//!
//! The same holds for what the shipped carriers send and let feel, and for the rows that the cases of the prototype bring along
//! (`tests/data/run`). There, names of up to four letters are left out, and the everyday words of [`EVERYDAY`].
#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Names of rows that are words of plain English, or words with which the kernel speaks of itself (a grain is the smallest amount of the
/// ledger, the speed is a key of a motion and of a carrier, outside is a key of a node, a clock is what runs with time alone, a node hears a
/// carrier, a law turns stuff, a row has a fault). In the source they mean that and no row. They are let through in every file alike.
const EVERYDAY: [&str; 21] = [
    "arrives", "brake", "clock", "closes", "counts", "drain", "fault", "field", "floats", "grain",
    "hears", "joins", "lasts", "opens", "outside", "pulls", "rises", "speed", "spring", "stops",
    "turns",
];

fn read(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap()
}

fn shipped(name: &str) -> Value {
    let laws = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../laws");
    read(&laws.join(name))
}

/// The names of the rows under `key`: the keys of an object, or the text under `id` of each row of a list.
fn names(v: &Value, key: &str, id: &str) -> Vec<String> {
    let found: Vec<String> = match &v[key] {
        Value::Object(rows) => rows.keys().cloned().collect(),
        Value::Array(rows) => rows
            .iter()
            .map(|r| r[id].as_str().unwrap().to_string())
            .collect(),
        other => panic!("{key}: {other}"),
    };
    assert!(!found.is_empty(), "{key}");
    found
}

/// The kind that is called as a type of the language is. In the source that word is the type, never the kind.
const TYPE: &str = "char";

fn all_names() -> BTreeSet<String> {
    let (book, library, things) = (
        shipped("book.json"),
        shipped("library.json"),
        shipped("things.json"),
    );
    let mut all = BTreeSet::new();
    for key in ["kinds", "carriers", "laws", "reactions", "checks"] {
        all.extend(names(&book, key, "id"));
    }
    for (key, id) in [
        ("formulas", "id"),
        ("aliases", "id"),
        ("groups", "quantity"),
    ] {
        all.extend(names(&library, key, id));
    }
    for (thing, row) in things.as_object().unwrap() {
        all.insert(thing.clone());
        // Shorter names of nodes are everyday words or letters with a number.
        let nodes = names(row, "nodes", "id");
        all.extend(nodes.into_iter().filter(|n| is_long(n)));
    }
    assert!(all.remove(TYPE), "{TYPE} is no name of a row any more");
    all
}

fn is_long(name: &str) -> bool {
    name.chars().count() > 4
}

/// The names under `key`, or none if the key is not there.
fn names_if_any(v: &Value, key: &str) -> Vec<String> {
    match &v[key] {
        Value::Null => Vec::new(),
        Value::Object(rows) if rows.is_empty() => Vec::new(),
        Value::Array(rows) if rows.is_empty() => Vec::new(),
        _ => names(v, key, "id"),
    }
}

/// What the carriers of a book send, and what is felt of them.
fn sent_and_felt(book: &Value) -> BTreeSet<String> {
    let carriers = book["carriers"].as_object();
    let carriers = carriers.into_iter().flat_map(|all| all.values());
    carriers
        .flat_map(|c| ["sends", "feel"].map(|key| names_if_any(c, key)))
        .flatten()
        .collect()
}

/// The names of the rows that the cases bring along: their books, and the things that they place.
fn names_of_the_cases() -> BTreeSet<String> {
    let mut paths = Vec::new();
    files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/run"),
        &mut paths,
    );
    assert!(paths.len() > 70, "{paths:?}");
    let mut all = BTreeSet::new();
    for path in &paths {
        let case = read(path);
        let book = &case["book"];
        for key in ["kinds", "carriers", "laws", "reactions", "checks"] {
            all.extend(names_if_any(book, key));
        }
        all.extend(sent_and_felt(book));
        for placed in case["place"].as_array().into_iter().flatten() {
            all.extend(names_if_any(&placed["thing"], "nodes"));
        }
    }
    all
}

/// Every file below `dir`, whatever its ending.
fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// The lines (from 1) in which `name` stands as a whole word: no letter, digit or `_` beside it. A dot beside it
/// does not hide it: a name at the end of a sentence counts, and so does one behind `a.kg.`.
fn lines(text: &str, name: &str) -> Vec<usize> {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    text.lines()
        .enumerate()
        .filter(|(_, line)| {
            line.match_indices(name).any(|(i, _)| {
                !line[..i].ends_with(part) && !line[i + name.len()..].starts_with(part)
            })
        })
        .map(|(n, _)| n + 1)
        .collect()
}

/// Every place in the source of the kernel at which one of these names stands.
fn found_in_the_source(all: &BTreeSet<String>) -> Vec<String> {
    let mut sources = Vec::new();
    files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut sources,
    );
    sources.sort();
    assert!(sources.len() > 20, "{sources:?}");
    let mut found = Vec::new();
    for path in &sources {
        let text = fs::read_to_string(path).unwrap();
        for name in all.iter().filter(|n| text.contains(n.as_str())) {
            for line in lines(&text, name) {
                found.push(format!("{}:{line}: {name}", path.display()));
            }
        }
    }
    found
}

#[test]
fn no_name_of_the_shipped_files_stands_in_the_source_of_the_kernel() {
    let all = all_names();
    assert!(all.len() > 650, "only {} names", all.len());
    let found = found_in_the_source(&all);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn nothing_that_is_sent_or_felt_and_no_row_of_a_case_stands_there_either() {
    let mut all = sent_and_felt(&shipped("book.json"));
    assert!(
        all.contains("exposure") && all.contains("strength"),
        "{all:?}"
    );
    all.extend(names_of_the_cases());
    all.retain(|n| is_long(n));
    assert!(all.len() > 120, "only {} names", all.len());
    // Each word that is let through is one of these names: the list holds nothing that is not needed.
    for word in EVERYDAY {
        assert!(all.remove(word), "{word} is no name of a row any more");
    }
    let found = found_in_the_source(&all);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_search_finds_a_name_where_there_is_one() {
    let text = "a.kg.gold>0\n// Made of gold.\nmarigold\ngold_leaf\ngold2\n";
    assert_eq!(lines(text, "gold"), [1, 2]);
    assert_eq!(lines("x.y(a=1)", "x.y"), [1]);
    assert!(lines("", "gold").is_empty());
}
