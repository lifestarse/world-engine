//! `laws/GUIDE.md` says what is true: its files are accepted, its tables of keys are whole, its names have the units that it gives, its
//! numbers come out, and every refusal in it is really given for the input beside it.
//!
//! The parts to look at stand behind a mark in the text, such as `<!-- file: cup.json -->` or `<!-- keys: law -->`.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use we_laws::run::Why;
use we_laws::{check, Checked, LawsError, Quantity, Sources, World};

fn read(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../laws")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn guide() -> String {
    read("GUIDE.md")
}

fn shipped() -> Sources {
    let mut s = Sources::default();
    for name in ["library.json", "book.json", "things.json"] {
        s.add(name, &read(name)).unwrap();
    }
    s
}

/// The files that the guide shows, with their names.
fn files(guide: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lines = guide.lines();
    while let Some(line) = lines.next() {
        let name = line.strip_prefix("<!-- file: ");
        let Some(name) = name.and_then(|x| x.strip_suffix(" -->")) else {
            continue;
        };
        assert_eq!(lines.next(), Some("```json"), "{name}");
        let text: Vec<&str> = lines.by_ref().take_while(|l| *l != "```").collect();
        out.push((name.to_string(), text.join("\n")));
    }
    out
}

fn file(guide: &str, name: &str) -> String {
    let all = files(guide);
    let found = all.into_iter().find(|(n, _)| n == name);
    found.unwrap_or_else(|| panic!("no file {name}")).1
}

/// The rows of the table behind a mark, each as its cells, without the head.
fn table(guide: &str, mark: &str) -> Vec<Vec<String>> {
    let mark = format!("<!-- {mark} -->");
    let behind = guide.lines().skip_while(|l| *l != mark).skip(1);
    let rows: Vec<Vec<String>> = behind
        .take_while(|l| l.starts_with('|'))
        .skip(2)
        .map(|l| {
            let inner = l.trim_matches('|').split(" | ");
            inner.map(|c| c.trim().to_string()).collect()
        })
        .collect();
    assert!(!rows.is_empty(), "nothing behind {mark}");
    rows
}

/// What stands between backquotes.
fn quoted(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

fn faults(c: &Checked) -> Vec<String> {
    let rows = c.rows.iter();
    rows.flat_map(|r| r.faults.iter().map(ToString::to_string))
        .collect()
}

// ---- files ----

#[test]
fn every_file_of_the_guide_is_accepted_and_its_things_can_be_placed() {
    let guide = guide();
    let base = shipped();
    let all = files(&guide);
    let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "pan.json",
            "formula.json",
            "rust.json",
            "cart.json",
            "slope.json",
            "water.json",
            "mars.json",
            "cup.json"
        ]
    );
    for (name, text) in &all {
        let mut s = base.clone();
        s.add(name, text).unwrap_or_else(|e| panic!("{name}: {e}"));
        let c = check(&s, true);
        assert_eq!(faults(&c), Vec::<String>::new(), "{name}");
        let own: Vec<_> = c.rows.iter().filter(|r| r.file == *name).collect();
        assert!(!own.is_empty(), "{name}");
        assert!(own.iter().all(|r| r.notes.is_empty()), "{name}: {own:?}");
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        for r in own.iter().filter(|r| r.sort == "thing") {
            w.place(&r.id, &c.things[&r.id])
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    // All JSON of more than a line is such a file.
    assert_eq!(guide.matches("```json").count(), all.len());
}

#[test]
fn the_smaller_examples_do_what_their_laws_say() {
    let guide = guide();
    for (name, thing, law) in [
        ("pan.json", "guide_pan", "carried.by.air"),
        ("rust.json", "guide_gate", "guide.iron.rusts"),
        ("cart.json", "guide_cart", "guide.pulls"),
        ("cart.json", "guide_cart", "guide.rubs"),
        ("slope.json", "guide_slides", "guide.slope.pulls"),
        ("slope.json", "guide_stays", "guide.ground.rubs"),
        ("water.json", "guide_stone", "fall"),
        ("water.json", "guide_stone", "guide.lands"),
        ("water.json", "guide_mill", "guide.wheel.turns"),
    ] {
        let mut s = shipped();
        s.add(name, &file(&guide, name)).unwrap();
        let c = check(&s, false);
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place(thing, &c.things[thing]).unwrap();
        assert!(w.wakes(thing).laws.contains(law), "{name}: {law}");
        w.run_to(10_000).unwrap();
        assert!(w.look(10_000).unwrap().books().unwrap().is_zero(), "{name}");
    }
}

// ---- the full example ----

/// "30 s" in ms.
fn instant(text: &str) -> i64 {
    let s = text.strip_suffix(" s").unwrap();
    (s.parse::<f64>().unwrap() * 1000.0).round() as i64
}

fn cup() -> World {
    let mut s = shipped();
    s.add("cup.json", &file(&guide(), "cup.json")).unwrap();
    let c = check(&s, false);
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    w.place("guide_cup", &c.things["guide_cup"]).unwrap();
    w
}

fn near(got: f64, want: f64, within: f64, what: &str) {
    assert!((got - want).abs() <= within, "{what}: {got}, not {want}");
}

#[test]
fn the_full_example_gives_the_numbers_of_the_guide() {
    let guide = guide();
    let mut w = cup();
    for row in table(&guide, "numbers") {
        let [at, node, word, value, within] = row.as_slice() else {
            panic!("{row:?}");
        };
        let (node, word) = (quoted(node)[0], quoted(word)[0]);
        w.run_to(instant(at)).unwrap();
        let got = w.get(node, word).unwrap().unwrap();
        let want = Quantity::parse(&w.book().units, value).unwrap();
        assert_eq!(got.dim, want.dim, "{row:?}");
        near(
            got.value,
            want.value,
            within.parse().unwrap(),
            &format!("{row:?}"),
        );
    }

    let rows = table(&guide, "events");
    let events = w.events();
    assert_eq!(events.len(), rows.len(), "{events:?}");
    for (e, row) in events.iter().zip(&rows) {
        let [law, node, at, within] = row.as_slice() else {
            panic!("{row:?}");
        };
        assert_eq!(
            (e.law.as_str(), e.node.as_str()),
            (quoted(law)[0], quoted(node)[0])
        );
        assert!(e.done, "{e:?}");
        let within = 1000.0 * within.parse::<f64>().unwrap();
        near(e.at_ms as f64, instant(at) as f64, within, law);
    }
    assert_eq!(events[1].at_ms - events[0].at_ms, 100);

    assert_eq!(w.gaps().count(), 0, "{:?}", w.gaps().collect::<Vec<_>>());
    assert!(w.books().unwrap().is_zero());
    let account = w.account();
    let way = account
        .iter()
        .find(|a| a.name == "~out.E.under way/guide_click");
    near(way.unwrap().amount, 4.99966, 0.00001, "under way");
    for said in [
        "4.99966 J",
        "~out.E.under way/guide_click",
        "11.56 and takes 30 ms",
    ] {
        assert!(guide.contains(said), "{said}");
    }
}

#[test]
fn the_full_example_is_seen_from_ten_metres_as_the_guide_says() {
    let mut w = cup();
    w.run_to(60_000).unwrap();
    let seen = w.look(60_000).unwrap().seen(10.0).unwrap();
    let [hum] = seen.as_slice() else {
        panic!("{seen:?}");
    };
    assert_eq!(
        (hum.carrier.as_str(), hum.delay_ms),
        ("guide_hum", Some(30))
    );
    assert_eq!((hum.sent_at_ms, hum.faint), (None, false));
    near(hum.felt[0].1.value, 11.56, 1e-9, "hum");
}

#[test]
fn the_law_that_sleeps_in_the_full_example_lacks_what_the_guide_says() {
    let w = cup();
    let lacks: Vec<BTreeSet<String>> = w
        .why("guide_cup", "radiate")
        .unwrap()
        .into_iter()
        .map(|place| match place {
            Why::Sleeps { lacks, .. } => lacks.into_iter().collect(),
            Why::Acts { key, .. } => panic!("{key} acts"),
        })
        .collect();
    let want: BTreeSet<String> = ["a.lid", "l.view"].map(String::from).into();
    assert_eq!(lacks, [want]);
}

/// Runs a file of the guide and compares with the table behind `mark`.
fn numbers_come_out(name: &str, mark: &str) {
    let guide = guide();
    let mut s = shipped();
    s.add(name, &file(&guide, name)).unwrap();
    let c = check(&s, false);
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    for r in c
        .rows
        .iter()
        .filter(|r| r.file == name && r.sort == "thing")
    {
        w.place(&r.id, &c.things[&r.id]).unwrap();
    }
    for row in table(&guide, mark) {
        let [at, node, word, value, within] = row.as_slice() else {
            panic!("{row:?}");
        };
        let (node, word) = (quoted(node)[0], quoted(word)[0]);
        w.run_to(instant(at)).unwrap();
        let got = w.get(node, word).unwrap().unwrap();
        let want = Quantity::parse(&w.book().units, value).unwrap();
        assert_eq!(got.dim, want.dim, "{row:?}");
        near(
            got.value,
            want.value,
            within.parse().unwrap(),
            &format!("{row:?}"),
        );
    }
    assert_eq!(w.gaps().count(), 0, "{:?}", w.gaps().collect::<Vec<_>>());
    assert!(w.books().unwrap().is_zero());
}

#[test]
fn dry_friction_slows_and_holds_as_the_guide_says() {
    numbers_come_out("slope.json", "numbers: slope.json");
}

#[test]
fn what_falls_pays_with_its_height_as_the_guide_says() {
    numbers_come_out("water.json", "numbers: water.json");
}

#[test]
fn a_stone_falls_on_another_world_as_the_guide_says() {
    numbers_come_out("mars.json", "numbers: mars.json");
}

/// Three nodes with nothing in them lack every word that a law needs.
#[test]
fn the_table_of_shipped_laws_names_every_law_with_all_its_words() {
    let c = check(&shipped(), false);
    let mut s = shipped();
    let bare = json!({"guide_bare": {
        "nodes": {"p": {}, "q": {}, "s": {}}, "links": [{"a": "p", "b": "q", "c": "s"}]
    }});
    s.add("bare", &bare.to_string()).unwrap();
    let things = check(&s, false).things;
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    w.place("guide_bare", &things["guide_bare"]).unwrap();
    let rows = table(&guide(), "shipped laws");
    let named: BTreeSet<&str> = rows.iter().map(|r| quoted(&r[0])[0]).collect();
    assert_eq!(named.len(), rows.len());
    assert!(w.book().laws.keys().map(String::as_str).eq(named));
    for row in &rows {
        let id = quoted(&row[0])[0];
        let law = &w.book().laws[id];
        assert_eq!(
            law.path.as_deref(),
            quoted(&row[3]).first().copied(),
            "{id}"
        );
        assert_eq!(
            law.timing == we_laws::book::Timing::Event,
            row[1].starts_with("Event: "),
            "{id}"
        );
        let want: BTreeSet<&str> = quoted(&row[2]).into_iter().collect();
        let places = w.why("guide_bare", id).unwrap();
        assert!(!places.is_empty(), "{id}");
        for place in &places {
            let Why::Sleeps { lacks, .. } = place else {
                panic!("{id}: {place:?}");
            };
            // A law of many reactions has a place for each of its fuels; the row names one of them for all of one tag.
            let kinds = &w.book().kinds;
            let kind = |word: &str| word.strip_prefix("a.kg.").and_then(|k| kinds.get(k));
            let named = |word: &'_ str| {
                let own = kind(word).filter(|_| places.len() > 1 && !want.contains(word))?;
                let alike = |w: &&&str| kind(w).is_some_and(|k| !k.tags.is_disjoint(&own.tags));
                want.iter().find(alike).map(|w| w.to_string())
            };
            let lacks: BTreeSet<String> = lacks
                .iter()
                .map(|word| named(word).unwrap_or(word.clone()))
                .collect();
            let lacks: BTreeSet<&str> = lacks.iter().map(String::as_str).collect();
            assert_eq!(lacks, want, "{id}");
        }
    }
}

#[test]
fn the_table_of_shipped_carriers_is_that_of_the_book() {
    let book = check(&shipped(), false).book.unwrap();
    // "`P` W, `eta` lm W^-1" as names and what stands behind each.
    let pairs = |cell: &str| -> Vec<(String, String)> {
        let parts = cell.split(", ").filter(|p| *p != "none");
        parts
            .map(|p| {
                let (name, rest) = p.trim_start_matches('`').split_once("` ").unwrap();
                (name.to_string(), rest.to_string())
            })
            .collect()
    };
    let dim = |unit: &str| book.units.parse(unit).unwrap();
    let number = |x: &str| x.parse::<f64>().unwrap();
    let rows = table(&guide(), "shipped carriers");
    let named: BTreeSet<&str> = rows.iter().map(|r| quoted(&r[0])[0]).collect();
    assert_eq!(named.len(), rows.len());
    assert!(book.carriers.keys().map(String::as_str).eq(named));
    for row in &rows {
        let c = &book.carriers[quoted(&row[0])[0]];
        let sends: Vec<_> = pairs(&row[1])
            .into_iter()
            .map(|(n, u)| (n, dim(&u)))
            .collect();
        assert!(
            sends.len() == c.sends.len() && sends.iter().all(|(n, d)| c.sends.get(n) == Some(d)),
            "{row:?}"
        );
        let felt = pairs(&row[2]);
        assert!(
            felt.len() == c.feel.len() && felt.iter().all(|(n, u)| c.felt(n) == Some(&dim(u))),
            "{row:?}"
        );
        let least = pairs(&row[3]);
        assert!(
            least.len() == c.least.len()
                && least
                    .iter()
                    .all(|(n, x)| c.least.get(n) == Some(&number(x))),
            "{row:?}"
        );
        let within = pairs(&row[4]);
        let range = |x: &str| {
            x.split_once(" to ")
                .map(|(lo, hi)| (number(lo), number(hi)))
        };
        assert!(
            within.len() == c.within.len()
                && within
                    .iter()
                    .all(|(n, x)| c.within.get(n).copied() == range(x)),
            "{row:?}"
        );
        assert_eq!(
            (number(&row[5]), row[6] == "yes"),
            (c.step, c.carries_energy),
            "{row:?}"
        );
    }
}

// ---- keys ----

/// A file in which a row of this sort has the key "colour", which nobody knows.
fn with_a_wrong_key(sort: &str) -> Value {
    let colour = json!({"id": "x", "colour": 1});
    let action = |key: &str| {
        let act = json!({key: "a.x", "colour": 1});
        json!({"laws": [{"id": "x", "on": ["a"], "event": true, "do": [act]}]})
    };
    let node = |n: Value| json!({"t": {"nodes": {"n": n}}});
    match sort {
        "bundle" => json!({"things": {}, "colour": 1}),
        "library" => json!({"formulas": [], "colour": 1}),
        "book" => json!({"kinds": {}, "colour": 1}),
        "formula" => json!([colour]),
        "group" => json!({"formulas": [], "groups": [{"quantity": "x", "colour": 1}]}),
        "kind" => json!({"kinds": {"xx": {"colour": 1}}}),
        "check" => json!({"checks": [colour]}),
        "reaction" => json!({"reactions": [colour]}),
        "law" => json!({"laws": [colour]}),
        "carrier" => json!({"carriers": {"xx": {"colour": 1}}}),
        "motion" => json!({"motions": {"x": {"colour": 1}}}),
        "with_mass" => json!({"with_mass": [{"store": "x", "colour": 1}]}),
        "thing" => json!({"t": {"nodes": {"n": {}}, "colour": 1}}),
        "node" => node(json!({"colour": 1})),
        "link" => json!({"t": {"nodes": {"n": {}}, "links": [{"colour": 1}]}}),
        "state value" => node(json!({"state": {"x": {"colour": 1}}})),
        "energy" | "move" | "turn" | "state" | "push" | "send" => action(sort),
        other => panic!("the guide has keys of {other}"),
    }
}

/// The keys that the kernel knows in a row of this sort, as its refusal lists them.
fn known(sort: &str) -> BTreeSet<String> {
    let mut s = Sources::default();
    let told = match s.add("f", &with_a_wrong_key(sort).to_string()) {
        Err(e) => vec![e.to_string()],
        Ok(_) => faults(&check(&s, false)),
    };
    let list = told
        .iter()
        .find_map(|t| Some(t.split_once("does not know \"colour\"; it knows ")?.1));
    let list = list.unwrap_or_else(|| panic!("{sort}: {told:?}"));
    list.split(", ").map(str::to_string).collect()
}

#[test]
fn the_guide_names_every_key_and_no_other() {
    let guide = guide();
    let marks = guide.lines().filter_map(|l| l.strip_prefix("<!-- keys: "));
    let sorts: Vec<&str> = marks.map(|m| m.strip_suffix(" -->").unwrap()).collect();
    assert_eq!(sorts.len(), 22, "{sorts:?}");
    assert_eq!(sorts.iter().collect::<BTreeSet<_>>().len(), sorts.len());
    for sort in sorts {
        let rows = table(&guide, &format!("keys: {sort}"));
        let named: Vec<String> = rows
            .iter()
            .flat_map(|r| quoted(&r[0]))
            .map(str::to_string)
            .collect();
        let once: BTreeSet<String> = named.iter().cloned().collect();
        assert_eq!(once.len(), named.len(), "{sort}: {named:?}");
        assert_eq!(once, known(sort), "{sort}");
    }
}

#[test]
fn a_formula_may_have_all_the_smaller_keys_that_the_guide_names() {
    let mut rows: Value = serde_json::from_str(&file(&guide(), "formula.json")).unwrap();
    let f = &mut rows[0];
    f["expr"] = json!("k*V/Q");
    f["const"] = json!({"k": {"value": 1, "unit": "1", "source": "s", "note": "n"}});
    f["source"] =
        json!([{"title": "t", "year": 2026, "url": "u", "doi": "d", "where": "w", "note": "n"}]);
    f["examples"][0]["rel_tol"] = json!(0.001);
    let mut s = Sources::default();
    s.add("f", &rows.to_string()).unwrap();
    assert_eq!(faults(&check(&s, true)), Vec::<String>::new());
}

// ---- names ----

#[test]
fn a_law_can_read_every_name_in_its_unit() {
    let mut ids = Vec::new();
    let mut laws = Vec::new();
    for (i, row) in table(&guide(), "names").iter().enumerate() {
        let name = quoted(&row[0])[0];
        let (when, by) = match quoted(&row[1]).first() {
            None => (name.to_string(), "1".to_string()),
            Some(&"1") => ("a.lit>0".to_string(), format!("0*({name})")),
            Some(unit) => ("a.lit>0".to_string(), format!("0*({name})/(1 {unit})")),
        };
        let id = format!("guide.reads{i}");
        laws.push(json!({
            "id": id, "on": {"a": "", "b": "", "c": "", "r": "", "o": "a.owner"}, "event": true,
            "when": when, "do": [{"state": "a.lit", "by": by}]
        }));
        ids.push(id);
    }
    assert!(laws.len() > 25, "{}", laws.len());
    let book = json!({
        "laws": laws,
        "reactions": [{
            "id": "guide turns", "turn": {"water": -1, "steam": 1}, "num": {"T_b": "373.15 K"}, "by": ids
        }]
    });
    let mut s = shipped();
    s.add("names", &book.to_string()).unwrap();
    assert_eq!(faults(&check(&s, false)), Vec::<String>::new());
}

// ---- refusals ----

/// `into` with those keys of `given` that it has not.
fn filled(mut into: Value, given: Value) -> Value {
    let row: &mut Map<String, Value> = into.as_object_mut().unwrap();
    for (key, v) in given.as_object().unwrap() {
        row.entry(key.clone()).or_insert_with(|| v.clone());
    }
    into
}

/// The file that a cell such as `law {"on": ["b"]}` means; `n` makes its names its own.
fn written_out(cell: &str, n: usize) -> (String, Value) {
    let (sort, text) = cell.split_once(' ').unwrap();
    let given: Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("{cell}: {e}"));
    let (id, name) = (format!("guide.case{n}"), format!("guide_case{n}"));
    let adds = json!([{"state": "a.lit", "by": "1"}]);
    let file = match sort {
        "file" => given,
        "law" => {
            let mut row = filled(given, json!({"id": id, "on": ["a"], "do": adds}));
            if row.get("every").is_none() {
                row = filled(row, json!({"event": true}));
            }
            json!({"laws": [row]})
        }
        "do" => json!({"laws": [{
            "id": id, "on": ["a", "b"], "event": true, "when": "l.touch>0", "path": "touch", "do": [given]
        }]}),
        "carrier" => {
            let row = filled(given, json!({"sends": {"P": "W"}, "speed": "340 m s^-1"}));
            json!({"carriers": {name: row}})
        }
        "kind" => json!({"kinds": {name: filled(given, json!({"of": {"rock": 1}}))}}),
        "reaction" => json!({
            "reactions": [filled(given, json!({"id": id, "by": [id]}))],
            "laws": [{"id": id, "on": ["a", "r"], "do": [{"turn": "left/(1 s)"}]}]
        }),
        "node" => json!({name: {"nodes": {"n": given}}}),
        "link" => json!({name: {
            "nodes": {"p": {}, "q": {}}, "links": [filled(given, json!({"a": "p", "b": "q"}))]
        }}),
        other => panic!("{other} in {cell}"),
    };
    (sort.to_string(), file)
}

/// Checks the inputs of a table and hands over the faults of each. Inputs that cannot disturb each other are checked together: things are read
/// only if the book has no fault, and what one row lacks must not be the fault of another.
fn told(rows: &[Vec<String>]) -> Vec<Vec<LawsError>> {
    let base = shipped();
    let mut out: Vec<Vec<LawsError>> = vec![Vec::new(); rows.len()];
    let written: Vec<(String, Value)> = rows
        .iter()
        .enumerate()
        .map(|(n, r)| written_out(quoted(&r[0])[0], n))
        .collect();
    for group in [
        &["law", "do"][..],
        &["carrier", "kind", "reaction"],
        &["node", "link"],
    ] {
        let mut s = base.clone();
        for (n, (sort, file)) in written.iter().enumerate() {
            if group.contains(&sort.as_str()) {
                s.add(&format!("case {n}"), &file.to_string()).unwrap();
            }
        }
        for r in check(&s, false).rows {
            let n = r
                .file
                .strip_prefix("case ")
                .map(|n| n.parse::<usize>().unwrap());
            // A shipped row that uses what a case spoils has a fault too; it says nothing here.
            if let Some(n) = n {
                out[n].extend(r.faults);
            }
        }
    }
    for (n, (sort, file)) in written.iter().enumerate() {
        if sort == "file" {
            let mut s = base.clone();
            out[n] = match s.add("case", &file.to_string()) {
                Err(e) => vec![e],
                Ok(_) => check(&s, false)
                    .rows
                    .into_iter()
                    .flat_map(|r| r.faults)
                    .collect(),
            };
        }
    }
    out
}

#[test]
fn every_refusal_of_the_guide_is_given_for_its_input() {
    let rows = table(&guide(), "refused");
    assert!(rows.len() > 90, "{}", rows.len());
    let mut wrong = Vec::new();
    for (row, faults) in rows.iter().zip(told(&rows)) {
        assert_eq!(row.len(), 3, "{row:?}");
        let texts: Vec<String> = faults.iter().map(ToString::to_string).collect();
        let want = quoted(&row[1])[0];
        if !texts.iter().any(|t| t.contains(want)) {
            wrong.push(format!("{}\n  wants {want}\n  gives {texts:?}", row[0]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn what_is_not_in_this_build_yet_is_refused_by_the_name_in_the_guide() {
    let rows = table(&guide(), "not yet");
    assert!(rows.len() > 25, "{}", rows.len());
    let mut wrong = Vec::new();
    for (row, faults) in rows.iter().zip(told(&rows)) {
        assert_eq!(row.len(), 3, "{row:?}");
        let want = quoted(&row[1])[0];
        let named = |e: &LawsError| matches!(e, LawsError::NotYet { what, .. } if what == want);
        if !faults.iter().any(named) {
            wrong.push(format!("{}\n  wants {want}\n  gives {faults:?}", row[0]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
