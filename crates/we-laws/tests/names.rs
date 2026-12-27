//! The kernel knows no row of the shipped files: none of their names stands in its source.
#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn shipped(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../laws")
        .join(name);
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// The names under `key`: the keys of an object, or the text under `id` of each row of a list.
fn names(v: &Value, key: &str, id: &str) -> Vec<String> {
    let found: Vec<String> = match &v[key] {
        Value::Object(m) => m.keys().cloned().collect(),
        Value::Array(a) => a
            .iter()
            .map(|r| r[id].as_str().unwrap().to_string())
            .collect(),
        other => panic!("{key}: {other}"),
    };
    assert!(!found.is_empty(), "{key}");
    found
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Does `name` stand in `text` as a word of its own?
fn says(text: &str, name: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name)
        .any(|(i, _)| !text[..i].ends_with(part) && !text[i + name.len()..].starts_with(part))
}

#[test]
fn no_name_of_a_shipped_row_stands_in_the_source() {
    let (book, library) = (shipped("book.json"), shipped("library.json"));
    let mut all: BTreeSet<String> = BTreeSet::new();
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
    all.extend(shipped("things.json").as_object().unwrap().keys().cloned());

    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    files.sort();
    assert!(files.len() > 20, "{files:?}");
    let mut found = Vec::new();
    for path in &files {
        let text = fs::read_to_string(path).unwrap();
        for name in all.iter().filter(|n| says(&text, n)) {
            found.push(format!("{}: {name}", path.display()));
        }
    }
    assert!(found.is_empty(), "{found:#?}");
    // The search itself finds a name where there is one.
    assert!(says("a.kg.x1>0", "x1") && !says("max10", "x1") && !says("x12", "x1"));
}
