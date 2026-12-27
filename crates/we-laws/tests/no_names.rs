//! The kernel knows no row of the shipped files: none of their names stands in its source, neither in the code
//! nor in a comment or a unit test. There is no list of exceptions (`from_design.py` of the prototype).
#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn shipped(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../laws")
        .join(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap()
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
        all.extend(nodes.into_iter().filter(|n| n.chars().count() > 4));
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

#[test]
fn no_name_of_the_shipped_files_stands_in_the_source_of_the_kernel() {
    let all = all_names();
    assert!(all.len() > 650, "only {} names", all.len());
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
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_search_finds_a_name_where_there_is_one() {
    let text = "a.kg.gold>0\n// Made of gold.\nmarigold\ngold_leaf\ngold2\n";
    assert_eq!(lines(text, "gold"), [1, 2]);
    assert_eq!(lines("x.y(a=1)", "x.y"), [1]);
    assert!(lines("", "gold").is_empty());
}
