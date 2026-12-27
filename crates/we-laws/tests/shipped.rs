//! The shipped library, book and things, and the blocks of the design, are accepted.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;
use we_laws::source::FileKind;
use we_laws::{check, Checked, Sources};

fn shipped(name: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../laws");
    fs::read_to_string(dir.join(name)).unwrap()
}

fn block(name: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    fs::read_to_string(dir.join(name)).unwrap()
}

fn sources(files: &[(&str, String)]) -> Sources {
    let mut s = Sources::default();
    for (name, text) in files {
        s.add(name, text).unwrap();
    }
    s
}

/// All faults, one in a line.
fn faults(c: &Checked) -> String {
    let mut out = String::new();
    for r in &c.rows {
        for e in &r.faults {
            out.push_str(&format!("{} {} {}: {e}\n", r.file, r.sort, r.id));
        }
    }
    out
}

#[test]
fn the_shipped_files_have_no_fault_and_every_example_is_right() {
    let mut s = Sources::default();
    for (name, kind) in [
        ("library.json", FileKind::Library),
        ("book.json", FileKind::Book),
        ("things.json", FileKind::Things),
    ] {
        assert_eq!(s.add(name, &shipped(name)).unwrap(), kind, "{name}");
    }
    assert!(s.changed().is_empty(), "{:?}", s.changed());
    let c = check(&s, true);
    assert_eq!(faults(&c), "");
    assert!(c.ok());
    assert!(c.first_fault().is_none());
    // The one example that was not run is told with the reason.
    let formulas = c.rows.iter().filter(|r| r.sort == "formula");
    let notes: Vec<(&str, &str)> = formulas
        .flat_map(|r| r.notes.iter().map(|n| (r.id.as_str(), n.as_str())))
        .collect();
    let gap =
        "example 2 was not run: climate.sunlight_daily: lat = 1.571 is outside -1.5707..1.5707";
    assert_eq!(notes, [("insolation.daily_mean", gap)]);
    // What a link lets through is asked only between rooms; each carrier that says it is told so.
    let carriers = c.rows.iter().filter(|r| r.sort == "carrier");
    let mut held_back = Vec::new();
    for r in carriers {
        for note in &r.notes {
            assert!(
                note.starts_with("pass acts only between rooms, which are not in this build yet; ")
            );
            held_back.push(r.id.as_str());
        }
    }
    assert_eq!(held_back, ["light", "radiant_heat"]);
    let count = |sort: &str| c.rows.iter().filter(|r| r.sort == sort).count();
    assert_eq!(
        (
            count("formula"),
            count("group"),
            count("law"),
            count("thing")
        ),
        (621, 19, 20, 5)
    );
    let book = c.book.as_ref().unwrap();
    assert_eq!((book.library.len(), book.laws.len()), (621, 20));
    assert_eq!(book.hash, s.hash().unwrap());
    assert_eq!(c.things.len(), 5);
}

#[test]
fn the_camp_fire_of_the_design_needs_nothing_but_the_formulas() {
    let s = sources(&[
        ("library.json", shipped("library.json")),
        ("camp", block("camp_fire_block.json")),
    ]);
    let c = check(&s, false);
    assert_eq!(faults(&c), "");
    assert_eq!(c.things.len(), 1);
    let thing = c.things.values().next().unwrap();
    assert_eq!((thing.nodes.len(), thing.links.len()), (2, 1));
}

#[test]
fn the_blocks_of_the_design_say_the_same_as_the_shipped_book() {
    let base = || {
        sources(&[
            ("library.json", shipped("library.json")),
            ("book.json", shipped("book.json")),
        ])
    };
    let alone = base().hash().unwrap();
    for name in ["camp_fire_block.json", "release_block.json"] {
        let mut s = base();
        assert_eq!(s.add(name, &block(name)).unwrap(), FileKind::Bundle);
        assert!(s.changed().is_empty(), "{name}: {:?}", s.changed());
        assert_eq!(s.hash().unwrap(), alone, "{name}");
        let c = check(&s, false);
        assert_eq!(faults(&c), "", "{name}");
        // What the block repeats is still listed as its own.
        assert!(c.rows.iter().any(|r| r.file == name && r.sort == "law"));
        assert_eq!(c.things.len(), 1);
    }
}
