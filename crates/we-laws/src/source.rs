//! Files put together: what each file holds, and one set of rows out of several files (`merged` of five.py).
use crate::error::{LawsError, Result};
use crate::json::{parse, Row};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use we_core::canon::{hash128, to_canon_bytes, Hash128};

/// What a file turned out to be, by its form.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// A list of formulas.
    Formulas,
    /// An object with `formulas`, and perhaps `about`, `aliases` and `groups`.
    Library,
    /// An object with only keys of a book ([`BOOK_KEYS`]).
    Book,
    /// An object whose values all have `nodes`.
    Things,
    /// An object with only `book`, `things`, `law`, `carrier` and `thing` (the blocks of the design): a book, things by name, one law, carriers by
    /// name, things by name.
    Bundle,
}

/// The keys of a book.
pub const BOOK_KEYS: [&str; 15] = [
    "units",
    "kinds",
    "fields",
    "motions",
    "with_mass",
    "reactions",
    "laws",
    "carriers",
    "checks",
    "cycles",
    "shapes",
    "words",
    "paths",
    "world",
    "law_of_heat",
];

const LIBRARY_KEYS: [&str; 4] = ["formulas", "aliases", "groups", "about"];
const BUNDLE_KEYS: [&str; 5] = ["book", "things", "law", "carrier", "thing"];
/// What [`crate::book::Settings::read`] reads.
const SETTING_KEYS: [&str; 9] = [
    "world",
    "cycles",
    "fields",
    "motions",
    "with_mass",
    "paths",
    "words",
    "law_of_heat",
    "shapes",
];

/// What a setting is while no file names it, as in [`crate::book::Settings::read`]; None: there is no such setting then.
fn unsaid(key: &str) -> Option<Value> {
    match key {
        "law_of_heat" => Some(Value::Bool(true)),
        _ => None,
    }
}

/// How the rows of one key of a book are written.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Form {
    /// An object: the name is the key.
    Named,
    /// A list of objects: the name stands under this key.
    Listed(&'static str),
    /// A set of texts without names of their own.
    Texts,
    /// One value.
    One,
}

fn form(key: &str) -> Form {
    match key {
        "reactions" | "laws" | "checks" => Form::Listed("id"),
        "with_mass" => Form::Listed("store"),
        "fields" | "paths" => Form::Texts,
        "law_of_heat" => Form::One,
        _ => Form::Named,
    }
}

/// What a row under this key of a book is called in messages and reports.
pub(crate) fn sort(key: &str) -> &'static str {
    match key {
        "units" => "unit",
        "kinds" => "kind",
        "motions" => "motion",
        "with_mass" => "with_mass",
        "reactions" => "reaction",
        "laws" => "law",
        "carriers" => "carrier",
        "checks" => "check",
        "cycles" => "cycle",
        "shapes" => "shape",
        "words" => "word",
        "world" => "world",
        _ => "setting",
    }
}

/// One row with the file it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Sourced {
    pub file: String,
    pub value: Value,
}

/// All rows of all files, sorted by id, not yet checked.
#[derive(Clone, Debug, Default)]
pub struct Sources {
    pub(crate) formulas: BTreeMap<String, Sourced>,
    pub(crate) groups: BTreeMap<String, Sourced>,
    /// Rows of the book by their key in the book (`kinds`, `laws`, ...), then by id or name. Settings that have no names
    /// (`fields`, `paths`, `law_of_heat`) stand under an empty name.
    pub(crate) book: BTreeMap<String, BTreeMap<String, Sourced>>,
    pub(crate) things: BTreeMap<String, Sourced>,
    /// Settings that a later file changed: `world g: 3.71 m s^-2 instead of 9.80665 m s^-2`. A setting with a default
    /// (`law_of_heat`) is also here if the first file that names it differs from the default.
    pub(crate) changed: Vec<String>,
}

impl Sources {
    /// Adds the text of one file. It is read strictly ([`crate::json::parse`]); a file that is none of [`FileKind`] is refused, with its unknown keys
    /// if it looks like a book.
    ///
    /// * The same row twice (equal JSON) is one row, and the later file names it. So a file may repeat what the shipped book has, and
    ///   its own rows are still listed under its own name.
    /// * Two different rows with one id are refused: `<sort> <id>: is also in <file>, with other content; choose another id`.
    ///   Nothing is replaced silently.
    /// * `world`, `cycles` and `law_of_heat` are settings: a later file changes them, and [`Sources::changed`] says so; for `law_of_heat`
    ///   also when no earlier file named it and it is not the default. `fields` and `paths` are united.
    ///   `motions` and `with_mass` (named by its store) are rows.
    /// * A row in a list without a text as `id` is refused, with its place in the list. `units` of a book are names with a meaning.
    ///
    /// On an error nothing of the file is taken.
    pub fn add(&mut self, file: &str, text: &str) -> Result<FileKind> {
        let v = parse(file, text)?;
        let mut next = self.clone();
        let kind = kind_of(file, &v)?;
        match kind {
            FileKind::Formulas => next.formula_list(file, "the list", &v)?,
            FileKind::Library => next.library(file, &v)?,
            FileKind::Book => next.book(file, &v)?,
            FileKind::Things => next.thing_rows(file, "the file", &v)?,
            FileKind::Bundle => next.bundle(file, &v)?,
        }
        *self = next;
        Ok(kind)
    }

    fn formula_list(&mut self, file: &str, list: &str, v: &Value) -> Result<()> {
        for (id, row) in listed(file, list, "id", v)? {
            put(&mut self.formulas, "formula", id, file, row)?;
        }
        Ok(())
    }

    fn library(&mut self, file: &str, v: &Value) -> Result<()> {
        let row = Row::new(file, v, &LIBRARY_KEYS)?;
        for key in ["formulas", "aliases"] {
            if let Some(list) = row.get(key) {
                self.formula_list(file, key, list)?;
            }
        }
        if let Some(list) = row.get("groups") {
            for (id, group) in listed(file, "groups", "quantity", list)? {
                put(&mut self.groups, "group", id, file, group)?;
            }
        }
        Ok(())
    }

    fn book(&mut self, file: &str, v: &Value) -> Result<()> {
        for (key, value) in Row::new(file, v, &BOOK_KEYS)?.entries() {
            self.book_key(file, key, value)?;
        }
        Ok(())
    }

    fn book_key(&mut self, file: &str, key: &str, value: &Value) -> Result<()> {
        let rows = match form(key) {
            Form::Named => named(file, key, value)?,
            Form::Listed(id) => listed(file, key, id, value)?,
            Form::Texts => return self.unite(file, key, value),
            Form::One => {
                self.change(key, "", key, file, value);
                return Ok(());
            }
        };
        for (id, row) in rows {
            if matches!(key, "world" | "cycles") {
                self.change(key, id, &format!("{} {id}", sort(key)), file, row);
            } else {
                let place = self.book.entry(key.to_string()).or_default();
                put(place, sort(key), id, file, row)?;
            }
        }
        Ok(())
    }

    /// A setting: the later file wins, and it is said. Where no earlier file names it, its default is the old value.
    fn change(&mut self, key: &str, id: &str, what: &str, file: &str, value: &Value) {
        let new = Sourced {
            file: file.to_string(),
            value: value.clone(),
        };
        let place = self.book.entry(key.to_string()).or_default();
        let old = place.insert(id.to_string(), new).map(|r| r.value);
        if let Some(old) = old.or_else(|| unsaid(key)) {
            if old != *value {
                self.changed.push(format!(
                    "{what}: {} instead of {}",
                    plain(value),
                    plain(&old)
                ));
            }
        }
    }

    /// A set of texts: what any file names is in it.
    fn unite(&mut self, file: &str, key: &str, value: &Value) -> Result<()> {
        let bad = || LawsError::why(format!("{key} must be a list of texts")).at(file);
        let place = self.book.entry(key.to_string()).or_default();
        let mut all: BTreeSet<&str> = BTreeSet::new();
        for list in place.get("").map(|r| &r.value).into_iter().chain([value]) {
            for x in list.as_array().ok_or_else(bad)? {
                all.insert(x.as_str().filter(|x| !x.is_empty()).ok_or_else(bad)?);
            }
        }
        let new = Sourced {
            file: file.to_string(),
            value: all.into_iter().map(Value::from).collect(),
        };
        place.insert(String::new(), new);
        Ok(())
    }

    /// `list` says in messages where the things stand.
    fn thing_rows(&mut self, file: &str, list: &str, v: &Value) -> Result<()> {
        for (id, thing) in named(file, list, v)? {
            put(&mut self.things, "thing", id, file, thing)?;
        }
        Ok(())
    }

    fn bundle(&mut self, file: &str, v: &Value) -> Result<()> {
        for (key, value) in Row::new(file, v, &BUNDLE_KEYS)?.entries() {
            match key {
                "book" => self.book(file, value)?,
                "law" => {
                    let one = Value::Array(vec![value.clone()]);
                    self.book_key(file, "laws", &one)?;
                }
                "carrier" => self.book_key(file, "carriers", value)?,
                _ => self.thing_rows(file, key, value)?,
            }
        }
        Ok(())
    }

    pub fn changed(&self) -> &[String] {
        &self.changed
    }

    /// Hash of all rows but the things, over canonical JSON (`we_core::canon`). The order of files, rows and keys does not
    /// matter, nor in which file a row stood. These lists count as sets: `fields`, `paths`, `tags` of a kind, `by` and `keeps` of a
    /// reaction, `on` and `instead_of` of a law, `adds` of a carrier, `shares` of a check.
    pub fn hash(&self) -> Result<Hash128> {
        let mut book = Map::new();
        for (key, rows) in &self.book {
            if !rows.is_empty() {
                book.insert(key.clone(), object(rows));
            }
        }
        let mut all = Map::new();
        all.insert("formulas".into(), object(&self.formulas));
        all.insert("groups".into(), object(&self.groups));
        all.insert("book".into(), Value::Object(book));
        match to_canon_bytes(&Value::Object(all)) {
            Ok(bytes) => Ok(hash128(&bytes)),
            Err(e) => Err(LawsError::why(format!("the book has no hash: {e}"))),
        }
    }

    /// The settings in the form of a book, for [`crate::book::Settings::read`]: `with_mass`, `fields` and `paths` as lists, `law_of_heat` as it
    /// is, the others as objects.
    pub(crate) fn settings(&self) -> Map<String, Value> {
        let mut out = Map::new();
        for key in SETTING_KEYS {
            let Some(rows) = self.book.get(key) else {
                continue;
            };
            let value = match form(key) {
                Form::Named => object(rows),
                Form::Listed(_) => rows.values().map(|r| r.value.clone()).collect(),
                Form::Texts | Form::One => match rows.get("") {
                    Some(r) => r.value.clone(),
                    None => continue,
                },
            };
            out.insert(key.to_string(), value);
        }
        out
    }
}

fn kind_of(file: &str, v: &Value) -> Result<FileKind> {
    if v.is_array() {
        return Ok(FileKind::Formulas);
    }
    let entries = Row::free(file, v)?.entries();
    let fault = |why: &str| LawsError::why(why).at(file);
    if entries.is_empty() {
        return Err(fault("is empty"));
    }
    let any = |known: &[&str]| entries.iter().any(|(k, _)| known.contains(k));
    let all = |known: &[&str]| entries.iter().all(|(k, _)| known.contains(k));
    if any(&["formulas"]) {
        return Ok(FileKind::Library);
    }
    let bare = entries.iter().find(|(_, x)| x.get("nodes").is_none());
    let book = all(&BOOK_KEYS);
    let bundle = all(&BUNDLE_KEYS);
    match bare {
        None if book || bundle => Err(fault(
            "can be read as things and as a book; a thing must not be called like a key of a book",
        )),
        None => Ok(FileKind::Things),
        Some(_) if book => Ok(FileKind::Book),
        Some(_) if bundle => Ok(FileKind::Bundle),
        Some(_) if any(&BOOK_KEYS) => refuse_unknown(file, v, &BOOK_KEYS),
        Some(_) if any(&BUNDLE_KEYS) => refuse_unknown(file, v, &BUNDLE_KEYS),
        Some((name, _)) => Err(fault(&format!(
            "is no list of formulas, no library and no book, and no file of things either, because \"{name}\" has no nodes"
        ))),
    }
}

/// For a file with some known keys and some unknown ones: names an unknown one.
fn refuse_unknown(file: &str, v: &Value, known: &[&str]) -> Result<FileKind> {
    Row::new(file, v, known)?;
    Err(LawsError::why("is no file of a known form").at(file))
}

/// The rows of an object, by name.
fn named<'a>(file: &str, key: &str, v: &'a Value) -> Result<Vec<(&'a str, &'a Value)>> {
    match v {
        Value::Object(map) => Ok(map.iter().map(|(k, x)| (k.as_str(), x)).collect()),
        _ => Err(LawsError::why(format!("{key} must be an object with names")).at(file)),
    }
}

/// The rows of a list, by the text under `id`.
fn listed<'a>(file: &str, list: &str, id: &str, v: &'a Value) -> Result<Vec<(&'a str, &'a Value)>> {
    let Some(items) = v.as_array() else {
        return Err(LawsError::why(format!("{list} must be a list")).at(file));
    };
    let one = |(i, x): (usize, &'a Value)| match x.get(id).and_then(Value::as_str) {
        Some(name) => Ok((name, x)),
        None => Err(LawsError::why(format!(
            "row {} of {list} has no text under \"{id}\"",
            i + 1
        ))
        .at(file)),
    };
    items.iter().enumerate().map(one).collect()
}

/// Adds one row; the same row again only changes the file that is named.
fn put(
    rows: &mut BTreeMap<String, Sourced>,
    sort: &str,
    id: &str,
    file: &str,
    value: &Value,
) -> Result<()> {
    if id.is_empty() {
        return Err(LawsError::why(format!("a {sort} without a name")).at(file));
    }
    let value = with_sets_sorted(sort, value);
    if let Some(old) = rows.get(id).filter(|old| old.value != value) {
        return Err(LawsError::why(format!(
            "is also in {}, with other content; choose another id",
            old.file
        ))
        .at(&format!("{sort} {id}")));
    }
    let row = Sourced {
        file: file.to_string(),
        value,
    };
    rows.insert(id.to_string(), row);
    Ok(())
}

/// What the reader of a row makes of a text that stands twice in a list that means a set.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Twice {
    /// It counts once.
    Once,
    /// It refuses the row, so both must stay for it to see.
    Refused,
}

/// The keys of a row whose lists mean a set for the reader of the row.
fn sets(sort: &str) -> &'static [(&'static str, Twice)] {
    match sort {
        "kind" => &[("tags", Twice::Once)],
        "reaction" => &[("by", Twice::Once), ("keeps", Twice::Once)],
        "law" => &[("instead_of", Twice::Once), ("on", Twice::Refused)],
        "carrier" => &[("adds", Twice::Once)],
        "check" => &[("shares", Twice::Refused)],
        _ => &[],
    }
}

/// The lists in a row that mean a set ([`sets`]) in one order.
fn with_sets_sorted(sort: &str, value: &Value) -> Value {
    let mut out = value.clone();
    for (key, twice) in sets(sort) {
        let Some(Value::Array(list)) = out.get_mut(*key) else {
            continue;
        };
        if list.iter().all(Value::is_string) {
            list.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            if *twice == Twice::Once {
                list.dedup();
            }
        }
    }
    out
}

fn object(rows: &BTreeMap<String, Sourced>) -> Value {
    let one = |(k, r): (&String, &Sourced)| (k.clone(), r.value.clone());
    Value::Object(rows.iter().map(one).collect())
}

/// A value in a message: a text without its quotes.
fn plain(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Settings;
    use crate::unit::Units;

    fn of(files: &[&str]) -> Sources {
        let mut s = Sources::default();
        for text in files {
            s.add("f", text).unwrap();
        }
        s
    }

    #[test]
    fn a_setting_that_leaves_its_default_is_said_without_an_older_row() {
        let off = r#"{"law_of_heat": false}"#;
        let on = r#"{"law_of_heat": true}"#;
        let bundle = r#"{"book": {"law_of_heat": false}}"#;
        let said = "law_of_heat: false instead of true";
        assert_eq!(of(&[off]).changed(), [said]);
        assert_eq!(of(&[bundle]).changed(), [said]);
        assert_eq!(of(&[r#"{"paths": ["p"]}"#, off]).changed(), [said]);
        // Said once, and not again by a file that repeats it.
        assert_eq!(of(&[off, off]).changed(), [said]);
        assert!(of(&[on]).changed().is_empty());
        assert_eq!(of(&[on, off]).changed(), [said]);
    }

    #[test]
    fn the_order_in_a_list_that_means_a_set_does_not_matter() {
        // Each row has one such list of three texts; %s is that list.
        for row in [
            r#"{"kinds": {"k": {"tags": %s}}}"#,
            r#"{"reactions": [{"id": "r", "by": %s}]}"#,
            r#"{"reactions": [{"id": "r", "keeps": %s}]}"#,
            r#"{"laws": [{"id": "l", "on": %s}]}"#,
            r#"{"laws": [{"id": "l", "instead_of": %s}]}"#,
            r#"{"carriers": {"c": {"adds": %s}}}"#,
            r#"{"checks": [{"id": "p", "shares": %s}]}"#,
        ] {
            let with = |list: &str| row.replace("%s", list);
            let (one, two) = (with(r#"["a", "b", "c"]"#), with(r#"["c", "a", "b"]"#));
            let hash = |files: &[&str]| of(files).hash().unwrap();
            assert_eq!(hash(&[&one]), hash(&[&two]), "{row}");
            // It is the same row, so it may come again.
            assert_eq!(hash(&[&one, &two]), hash(&[&one]), "{row}");
            assert_ne!(hash(&[&one]), hash(&[&with(r#"["a", "b"]"#)]), "{row}");
        }
        // The order of actions means something.
        let acts = |list: &str| format!(r#"{{"laws": [{{"id": "l", "do": {list}}}]}}"#);
        let (one, two) = (acts(r#"["a", "b"]"#), acts(r#"["b", "a"]"#));
        assert_ne!(of(&[&one]).hash().unwrap(), of(&[&two]).hash().unwrap());
    }

    #[test]
    fn a_text_given_twice_stays_where_the_reader_refuses_it() {
        let row = |v: &str| parse("f", v).unwrap();
        let sorted = |sort: &str, v: &str| with_sets_sorted(sort, &row(v));
        assert_eq!(
            sorted(
                "law",
                r#"{"on": ["b", "a", "b"], "instead_of": ["y", "x", "y"]}"#
            ),
            row(r#"{"on": ["a", "b", "b"], "instead_of": ["x", "y"]}"#)
        );
        assert_eq!(
            sorted("check", r#"{"on": "kind", "shares": ["b", "a", "b"]}"#),
            row(r#"{"on": "kind", "shares": ["a", "b", "b"]}"#)
        );
        // References by letter and one id as a text stay as they are.
        let free = r#"{"on": {"b": null, "a": null}, "instead_of": "x"}"#;
        assert_eq!(sorted("law", free), row(free));
    }

    #[test]
    fn the_default_is_the_one_that_the_settings_use() {
        let mut faults = Vec::new();
        let none = Settings::read(&Units::default(), &Map::new(), &mut faults);
        assert!(faults.is_empty());
        assert_eq!(unsaid("law_of_heat"), Some(Value::Bool(none.law_of_heat)));
    }
}
