//! A verdict for every row of a set of files.
use crate::book::plausible::Plausible;
use crate::book::{verify, Book, Carrier, Grain, Kind, Law, Reaction, Settings};
use crate::error::LawsError;
use crate::formula::{examples, FormulaRow, Group, Library};
use crate::source::{sort, Sources};
use crate::thing::Thing;
use crate::unit::Units;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use we_core::canon::Hash128;

#[derive(Clone, Debug, PartialEq)]
pub struct RowReport {
    pub file: String,
    /// `formula`, `group`, `kind`, `law`, `thing` and so on: the key in the book without its plural s; `setting` for the others.
    pub sort: &'static str,
    pub id: String,
    /// Empty: the row is accepted.
    pub faults: Vec<LawsError>,
    /// Allowed, but worth a look.
    pub notes: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Checked {
    /// One entry for each row, sorted by file, sort and id.
    pub rows: Vec<RowReport>,
    /// Only if no row of the formulas and of the book has a fault.
    pub book: Option<Book>,
    /// The things without a fault; empty without a book.
    pub things: BTreeMap<String, Thing>,
}

impl Checked {
    pub fn ok(&self) -> bool {
        self.rows.iter().all(|r| r.faults.is_empty())
    }
    /// The first fault, for callers that want a book or nothing.
    pub fn first_fault(&self) -> Option<&LawsError> {
        self.rows.iter().find_map(|r| r.faults.first())
    }
}

/// Reads and checks everything. Order: units; settings; formulas (with their worked examples if `examples`; these run in a second library whose
/// world is empty, see [`crate::formula::examples::judge`]; an example of an alias that the kept formula does not reach is a note); kinds; tests on kinds; reactions; carriers; laws; things.
///
/// All faults are found, not only the first. A row that stands on a refused row is told its own fault only: while a kind is
/// refused, a law that names it is reported as `cannot be checked: kind x is refused`, not as reading an unknown kind; the same for formulas, reactions
/// and carriers. Things are read only if the book is accepted; else each says `cannot be checked: the book has faults`.
///
/// A link to a node that another thing of these files lacks is a fault; one to a thing in none of the files is a note. Nothing is placed here. What only a
/// place can tell, such as two laws that move the same thing by the same path between the same nodes, is refused by [`crate::World::place`].
pub fn check(sources: &Sources, examples: bool) -> Checked {
    let mut desk = Desk::new(sources);
    let units = desk.units();
    let settings = desk.settings(&units);
    let library = desk.formulas(&units, &settings, examples);
    let kinds = desk.kinds(&units, &settings, &library);
    let reactions = desk.reactions(&units, &kinds);
    let carriers = desk.carriers(&units, &settings, &library);
    let laws = desk.laws(&units, &settings);
    let hash = sources.hash().unwrap_or_else(|e| {
        desk.fault("setting", "hash", e);
        Hash128::ZERO
    });
    let book = Book {
        units,
        library,
        settings,
        kinds,
        reactions,
        carriers,
        laws,
        hash,
        meanings: Default::default(),
        molds: Default::default(),
    };
    desk.verify(&book);

    let accepted = desk.rows.values().all(|r| r.faults.is_empty());
    let mut things = BTreeMap::new();
    for (id, row) in &sources.things {
        if !accepted {
            let e = LawsError::why("cannot be checked: the book has faults");
            desk.fault("thing", id, e);
            continue;
        }
        match Thing::read(&book, id, &row.value) {
            Ok(thing) => {
                things.insert(id.clone(), thing);
            }
            Err(e) => desk.fault("thing", id, e),
        }
    }
    // Whether an end in another thing is there can be told only when all things are read.
    let mut far = Vec::new();
    for (id, thing) in &things {
        for (link, other, node) in thing.far_ends() {
            let verdict = match things.get(other) {
                Some(t) if t.nodes.contains_key(node) => continue,
                Some(_) => {
                    Err(LawsError::why(format!("link to unknown node {other}.{node}")).at(&link))
                }
                None if sources.things.contains_key(other) => {
                    Err(cannot(&format!("thing {other}")).at(&link))
                }
                None => Ok(format!(
                    "{link}: no thing {other} in these files, so nobody has looked for its node {node}"
                )),
            };
            far.push((id.clone(), verdict));
        }
    }
    for (id, verdict) in far {
        match verdict {
            Ok(note) => desk.report("thing", &id).notes.push(note),
            Err(e) => {
                desk.fault("thing", &id, e);
                things.remove(&id);
            }
        }
    }
    let mut rows: Vec<RowReport> = desk.rows.into_values().collect();
    rows.sort_by(|a, b| (&a.file, a.sort, &a.id).cmp(&(&b.file, b.sort, &b.id)));
    Checked {
        rows,
        book: accepted.then_some(book),
        things,
    }
}

/// A row, or a name that a row uses: sort and name.
type Key = (&'static str, String);

/// The reports while they are being written.
struct Desk<'a> {
    sources: &'a Sources,
    rows: BTreeMap<Key, RowReport>,
    /// Names that stand for nothing because their row was refused, each with that row: "kind x".
    refused: BTreeMap<Key, String>,
}

impl<'a> Desk<'a> {
    fn new(sources: &'a Sources) -> Desk<'a> {
        let mut rows = BTreeMap::new();
        let mut row = |sort: &'static str, id: &str, file: &str| {
            let report = RowReport {
                file: file.to_string(),
                sort,
                id: id.to_string(),
                faults: Vec::new(),
                notes: Vec::new(),
            };
            rows.insert((sort, id.to_string()), report);
        };
        for (id, r) in &sources.formulas {
            row("formula", id, &r.file);
        }
        for (id, r) in &sources.groups {
            row("group", id, &r.file);
        }
        for (key, part) in &sources.book {
            for (id, r) in part {
                row(sort(key), if id.is_empty() { key } else { id }, &r.file);
            }
        }
        for (id, r) in &sources.things {
            row("thing", id, &r.file);
        }
        Desk {
            sources,
            rows,
            refused: BTreeMap::new(),
        }
    }

    /// The rows under one key of the book.
    fn part(&self, key: &str) -> Vec<(&'a str, &'a Value)> {
        let sources: &'a Sources = self.sources;
        let rows = sources.book.get(key).into_iter().flatten();
        rows.map(|(id, r)| (id.as_str(), &r.value)).collect()
    }

    fn report(&mut self, sort: &'static str, id: &str) -> &mut RowReport {
        let key = (sort, id.to_string());
        self.rows.entry(key).or_insert_with(|| RowReport {
            file: String::new(),
            sort,
            id: id.to_string(),
            faults: Vec::new(),
            notes: Vec::new(),
        })
    }

    /// Writes down a fault. From now on the names of this row stand for nothing.
    fn fault(&mut self, sort: &'static str, id: &str, e: LawsError) {
        let row = format!("{sort} {id}");
        let e = e.at(&row);
        let faults = &mut self.report(sort, id).faults;
        if !faults.contains(&e) {
            faults.push(e);
        }
        if sort == "kind" {
            for tag in self.tags_of(id) {
                self.refused.insert((sort, tag), row.clone());
            }
        }
        self.refused.insert((sort, id.to_string()), row);
    }

    /// By what other names laws may mean this kind.
    fn tags_of(&self, kind: &str) -> Vec<String> {
        let row = self.sources.book.get("kinds").and_then(|k| k.get(kind));
        let Some(row) = row else {
            return Vec::new();
        };
        let list = row.value.get("tags").and_then(Value::as_array);
        let tags = list.into_iter().flatten().filter_map(Value::as_str);
        let gas = row.value.get("gas").map(|_| "gas");
        tags.chain(gas).map(str::to_string).collect()
    }

    /// The refused rows on which this one stands.
    fn stands_on(&self, sort: &'static str, id: &str, v: &Value) -> Vec<(Key, String)> {
        let mut used = uses(sort, id, v);
        used.remove(&(sort, id.to_string()));
        let found = used.into_iter().filter_map(|key| {
            let row = self.refused.get(&key)?.clone();
            Some((key, row))
        });
        found.collect()
    }

    /// Writes down a fault, unless it only says that a refused row is missing: then that row is named.
    fn judge(&mut self, sort: &'static str, id: &str, v: &Value, e: LawsError) {
        let text = e.to_string();
        let missing = self
            .stands_on(sort, id, v)
            .into_iter()
            .find(|((_, name), _)| mentions(&text, name))
            .map(|(_, row)| row);
        let unit = || {
            let mut units = self.refused.iter().filter(|((s, _), _)| *s == "unit");
            let hit = units.find(|((_, name), _)| mentions(&text, name))?;
            Some(hit.1.clone())
        };
        let cause = match missing {
            None if text.contains("unknown unit") => unit(),
            other => other,
        };
        self.fault(sort, id, cause.map_or(e, |row| cannot(&row)));
    }

    /// True if the row stands on a refused one; then that is written down.
    fn blocked(&mut self, sort: &'static str, id: &str, v: &Value) -> bool {
        match self.stands_on(sort, id, v).into_iter().next() {
            Some((_, row)) => {
                self.fault(sort, id, cannot(&row));
                true
            }
            None => false,
        }
    }

    fn units(&mut self) -> Units {
        let mut good: Vec<String> = Vec::new();
        for (name, meaning) in self.part("units") {
            if meaning.as_str().is_none_or(|m| m.trim().is_empty()) {
                let e = LawsError::why("needs a meaning, as a text");
                self.fault("unit", name, e);
                continue;
            }
            let more = good.iter().cloned().chain([name.to_string()]);
            match Units::with_own(more) {
                Ok(_) => good.push(name.to_string()),
                Err(e) => self.fault("unit", name, e),
            }
        }
        Units::with_own(good).unwrap_or_else(|e| {
            self.fault("setting", "units", e);
            Units::default()
        })
    }

    fn settings(&mut self, units: &Units) -> Settings {
        let mut faults = Vec::new();
        let settings = Settings::read(units, &self.sources.settings(), &mut faults);
        let mut placed = Vec::new();
        for (row, e) in faults {
            for (sort, id) in self.meant(&row) {
                self.fault_name(sort, &id);
                placed.push((sort, id, e.clone()));
            }
        }
        for (sort, id, e) in placed {
            let v = self.raw(sort, &id);
            self.judge(sort, &id, &v, e);
        }
        settings
    }

    /// Marks a row as refused before its reason is known, so that the order of faults means nothing.
    fn fault_name(&mut self, sort: &'static str, id: &str) {
        let row = format!("{sort} {id}");
        self.refused.insert((sort, id.to_string()), row);
    }

    /// The rows meant by "word x", by "fields", or by the key of a whole part of the book.
    fn meant(&self, row: &str) -> Vec<Key> {
        let (first, rest) = row.split_once(' ').unwrap_or((row, ""));
        let one = |(s, id): &&Key| (*s == first && id == rest) || (*s == "setting" && id == row);
        let exact: Vec<Key> = self.rows.keys().filter(one).cloned().collect();
        if !exact.is_empty() {
            return exact;
        }
        let part = sort(row);
        let all = |(s, _): &&Key| part != "setting" && *s == part;
        let all: Vec<Key> = self.rows.keys().filter(all).cloned().collect();
        if all.is_empty() {
            vec![("setting", row.to_string())]
        } else {
            all
        }
    }

    /// The JSON of a row of the settings.
    fn raw(&self, of: &str, id: &str) -> Value {
        let mut parts = self.sources.book.iter().filter(|(k, _)| sort(k) == of);
        parts
            .find_map(|(_, rows)| rows.get(id))
            .map_or(Value::Null, |r| r.value.clone())
    }

    fn formulas(&mut self, units: &Units, settings: &Settings, examples: bool) -> Library {
        let sources = self.sources;
        let mut rows = Vec::new();
        for (id, r) in &sources.formulas {
            match FormulaRow::read(units, &r.value) {
                Ok(row) => rows.push(row),
                Err(e) => self.judge("formula", id, &r.value, e),
            }
        }
        let mut groups = Vec::new();
        for (id, r) in &sources.groups {
            match Group::read(&r.value) {
                Ok(group) => groups.push(group),
                Err(e) => self.fault("group", id, e),
            }
        }
        let plain =
            examples.then(|| Library::build(units, rows.clone(), groups.clone(), &BTreeMap::new()));
        let (library, refused) = Library::build(units, rows, groups, &settings.world);
        self.left_out(refused);
        if let Some((plain, refused)) = plain {
            self.left_out(refused);
            for f in plain.formulas() {
                let verdict = examples::judge(&plain, f);
                for e in verdict.faults {
                    self.fault("formula", &f.row.id, e);
                }
                if !verdict.gaps.is_empty() {
                    self.report("formula", &f.row.id).notes.extend(verdict.gaps);
                }
            }
        }
        for name in settings.world.keys() {
            let ids = library.replaced_by(name);
            if !ids.is_empty() {
                let ids = ids.join(", ");
                let note = format!("replaces the constant {name} of these formulas: {ids}");
                self.report("world", name).notes.push(note);
            }
        }
        library
    }

    /// The formulas and groups that a library did not take.
    fn left_out(&mut self, refused: Vec<(String, LawsError)>) {
        let sources = self.sources;
        let mut named: Vec<(&'static str, String, LawsError)> = Vec::new();
        for (row, e) in refused {
            let group = row.strip_prefix("group ");
            let group = group.filter(|g| sources.groups.contains_key(*g));
            named.push(match group {
                Some(g) => ("group", g.to_string(), e),
                None => ("formula", row, e),
            });
        }
        // In a circle each row would only point at the next one, so its own fault is told.
        let circle = |e: &LawsError| e.to_string().contains("calls itself");
        for (sort, id, _) in &named {
            self.fault_name(sort, id);
        }
        for (sort, id, e) in named {
            let rows = match sort {
                "group" => &sources.groups,
                _ => &sources.formulas,
            };
            match rows.get(&id) {
                Some(r) if !circle(&e) => self.judge(sort, &id, &r.value, e),
                _ => self.fault(sort, &id, e),
            }
        }
    }

    fn kinds(
        &mut self,
        units: &Units,
        settings: &Settings,
        library: &Library,
    ) -> BTreeMap<String, Kind> {
        let light_speed = settings.world.get("c");
        let mut kinds = BTreeMap::new();
        // Refused kinds count too, so that the order of the rows means nothing.
        let ids: BTreeSet<&str> = self.part("kinds").into_iter().map(|(id, _)| id).collect();
        for (id, v) in self.part("kinds") {
            match Kind::read(units, &settings.words, light_speed, id, v) {
                Ok(kind) if kind.tags.iter().any(|t| ids.contains(t.as_str())) => {
                    let both = kind.tags.iter().filter(|t| ids.contains(t.as_str()));
                    let both: Vec<&str> = both.map(String::as_str).collect();
                    let why = format!(
                        "the tag {} is also a kind; choose another name",
                        both.join(", ")
                    );
                    self.fault("kind", id, LawsError::why(why));
                }
                Ok(kind) => {
                    kinds.insert(id.to_string(), kind);
                }
                Err(e) => self.judge("kind", id, v, e),
            }
        }
        let mut failed = BTreeSet::new();
        for (id, v) in self.part("checks") {
            let test = match Plausible::read(units, v) {
                Ok(test) => test,
                Err(e) => {
                    self.judge("check", id, v, e);
                    continue;
                }
            };
            if self.blocked("check", id, v) {
                continue;
            }
            let concerns =
                |k: &Kind| k.grain == Grain::Mass && k.of.keys().all(|x| test.shares.contains(x));
            if !kinds.values().any(concerns) {
                let note = "concerns no kind of this book, so its expressions were not worked out";
                self.report("check", id).notes.push(note.to_string());
            }
            // A fault of the test itself names the test, else the kind has failed it.
            let own = format!("check {id}: ");
            for (name, kind) in &kinds {
                match test.test(units, library, kind) {
                    Ok(None) => {}
                    Ok(Some(note)) => self.report("kind", name).notes.push(note),
                    Err(LawsError::Refused { at, why }) => match why.strip_prefix(&own) {
                        Some(why) => self.fault("check", id, LawsError::why(why)),
                        None => {
                            failed.insert(name.clone());
                            self.fault("kind", name, LawsError::Refused { at, why });
                        }
                    },
                    Err(e) => self.fault("check", id, e),
                }
            }
        }
        kinds.retain(|name, _| !failed.contains(name));
        kinds
    }

    fn reactions(
        &mut self,
        units: &Units,
        kinds: &BTreeMap<String, Kind>,
    ) -> BTreeMap<String, Reaction> {
        let laws: BTreeSet<String> = self
            .part("laws")
            .into_iter()
            .map(|(id, _)| id.to_string())
            .collect();
        let mut out = BTreeMap::new();
        for (id, v) in self.part("reactions") {
            match Reaction::read(units, kinds, &laws, v) {
                Ok(reaction) => {
                    out.insert(id.to_string(), reaction);
                }
                Err(e) => self.judge("reaction", id, v, e),
            }
        }
        out
    }

    fn carriers(
        &mut self,
        units: &Units,
        settings: &Settings,
        library: &Library,
    ) -> BTreeMap<String, Carrier> {
        let names = settings.names();
        let mut out = BTreeMap::new();
        for (id, v) in self.part("carriers") {
            match Carrier::read(units, library, &names, id, v) {
                Ok(carrier) => {
                    if let Err(e) = carrier.reads_no_cycle(&settings.cycles) {
                        self.fault("carrier", id, e);
                        continue;
                    }
                    if carrier.pass.is_some() {
                        self.report("carrier", id).notes.push(PASS.to_string());
                    }
                    out.insert(id.to_string(), carrier);
                }
                Err(e) => self.judge("carrier", id, v, e),
            }
        }
        out
    }

    fn laws(&mut self, units: &Units, settings: &Settings) -> BTreeMap<String, Law> {
        let carriers: Vec<&str> = self
            .part("carriers")
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let mut out = BTreeMap::new();
        for (id, v) in self.part("laws") {
            match Law::read(units, settings, &carriers, v) {
                Ok(law) => {
                    let notes = &mut self.report("law", id).notes;
                    notes.extend(law.notes.iter().cloned());
                    out.insert(id.to_string(), law);
                }
                Err(e) => self.judge("law", id, v, e),
            }
        }
        out
    }

    /// What needs the whole book: `with_mass` and the laws.
    fn verify(&mut self, book: &Book) {
        for one in &book.settings.with_mass {
            let v = self.raw("with_mass", &one.store);
            if self.blocked("with_mass", &one.store, &v) {
                continue;
            }
            // One row at a time, so that each gets its own fault.
            let mut settings = book.settings.clone();
            settings.with_mass = vec![one.clone()];
            if let Err(e) = verify::with_mass(&book.units, &book.library, &settings) {
                self.fault("with_mass", &one.store, e);
            }
        }
        let mut found = Vec::new();
        for (id, v) in self.part("laws") {
            let Some(law) = book.laws.get(id) else {
                continue;
            };
            let on = self.stands_on("law", id, v).into_iter().next();
            let cause = on.map(|(_, row)| row).or_else(|| self.reaction_of(id));
            match cause {
                Some(row) => found.push((id, cannot(&row))),
                None => {
                    if let Err(e) = verify::law(book, law) {
                        found.push((id, e));
                    }
                }
            }
        }
        // Written down at the end: a law that fails here can still be read by the others.
        for (id, e) in found {
            self.fault("law", id, e);
        }
    }

    /// A refused reaction that names this law.
    fn reaction_of(&self, law: &str) -> Option<String> {
        let names = |v: &Value| {
            let by = v.get("by").and_then(Value::as_array);
            by.into_iter().flatten().any(|x| x.as_str() == Some(law))
        };
        self.part("reactions")
            .into_iter()
            .filter(|(_, v)| names(v))
            .find_map(|(id, _)| self.refused.get(&("reaction", id.to_string())).cloned())
    }
}

/// The note of a carrier with `pass`.
const PASS: &str = "pass acts only between rooms, which are not in this build yet; until then everything stands in one open space and nothing is held back";

fn cannot(row: &str) -> LawsError {
    LawsError::why(format!("cannot be checked: {row} is refused"))
}

/// Whether `name` stands in `text` as a word of its own.
fn mentions(text: &str, name: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    !name.is_empty()
        && text.match_indices(name).any(|(i, _)| {
            let before = text.get(..i).and_then(|t| t.chars().next_back());
            let after = text.get(i + name.len()..).and_then(|t| t.chars().next());
            !before.is_some_and(part) && !after.is_some_and(part)
        })
}

/// The names of other rows that a row uses, as far as its sort can use them.
fn uses(sort: &str, id: &str, v: &Value) -> BTreeSet<Key> {
    let mut out = BTreeSet::new();
    let sorts: &[&str] = match sort {
        "formula" => {
            if let Some(expr) = v.get("expr").and_then(Value::as_str) {
                in_expression(expr, &mut out);
            }
            &["formula"]
        }
        "motion" => {
            let texts = ["speed", "inertia"].map(|k| v.get(k).and_then(Value::as_str));
            for word in texts.into_iter().flatten().chain([id]) {
                out.insert(("word", word.to_string()));
            }
            &["word"]
        }
        "group" | "check" => {
            walk("", v, &mut out);
            &["formula"]
        }
        "reaction" => {
            walk("", v, &mut out);
            &["kind"]
        }
        "carrier" | "with_mass" => {
            walk("", v, &mut out);
            &["formula", "word", "world", "cycle"]
        }
        "law" => {
            walk("", v, &mut out);
            &[
                "carrier", "cycle", "formula", "kind", "law", "motion", "word", "world",
            ]
        }
        _ => &[],
    };
    out.retain(|(s, _)| sorts.contains(s));
    out
}

/// Collects names from a value that stands under `key`.
fn walk(key: &str, v: &Value, out: &mut BTreeSet<Key>) {
    match v {
        Value::String(text) => {
            let whole = match key {
                // Told to people, or letters of the row itself.
                "id" | "note" | "source" | "src" | "status" | "outside" | "makes_work" | "says"
                | "on" | "path" => return,
                "members" | "prefer" => Some("formula"),
                "instead_of" => Some("law"),
                "send" => Some("carrier"),
                "along" => Some("motion"),
                "of" => Some("kind"),
                _ => None,
            };
            if let Some(sort) = whole {
                out.insert((sort, text.clone()));
                return;
            }
            if matches!(key, "from" | "to") {
                out.insert(("carrier", text.clone()));
            }
            in_expression(text, out);
        }
        Value::Array(items) => items.iter().for_each(|x| walk(key, x, out)),
        Value::Object(map) => {
            // Under these the keys are names chosen by the writer.
            let free = matches!(
                key,
                "let" | "num" | "with" | "feel" | "sends" | "within" | "least" | "turn" | "reads"
            );
            for (k, x) in map {
                match key {
                    "on" => continue,
                    "turn" => {
                        out.insert(("kind", k.clone()));
                    }
                    "reads" => in_expression(k, out),
                    _ => {}
                }
                walk(if free { "" } else { k }, x, out);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Collects names from an expression: `f.x(...)`, `w.x`, `a.kg.x`, `a.gets.x.y`, `a.x`.
fn in_expression(text: &str, out: &mut BTreeSet<Key>) {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    let mut rest = text;
    while let Some(start) = rest.find(part) {
        let from = rest.get(start..).unwrap_or("");
        let end = from.find(|c: char| !part(c)).unwrap_or(from.len());
        let (name, after) = from.split_at(end);
        rest = after;
        if name.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            continue;
        }
        if after.trim_start().starts_with('(') {
            out.insert(("formula", name.to_string()));
            continue;
        }
        let parts: Vec<&str> = name.split('.').collect();
        match parts.as_slice() {
            ["w", x] => {
                out.insert(("world", (*x).to_string()));
                out.insert(("cycle", (*x).to_string()));
            }
            [_, "kg" | "n", x] => {
                out.insert(("kind", (*x).to_string()));
            }
            [_, "gets", x, ..] => {
                out.insert(("carrier", (*x).to_string()));
            }
            [_, x] => {
                out.insert(("word", (*x).to_string()));
            }
            _ => {}
        }
    }
}
