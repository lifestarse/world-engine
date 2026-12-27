//! A world as text and back (`save`, `load` of kernel.py).
//!
//! JSON with sorted keys, so equal worlds give equal bytes. It holds everything a step reads: the instant, the tolerance, nodes
//! with their clocks and paces, links, references, every number of a thing, every store with its name, sort, scale, limits and
//! grains, the booked amounts, what each event remembers (by key), the sum of what was placed, the gaps told so far, and the hash of the
//! book. Only the look-ahead and the list of events are left out. f64 stand as the 16 hex digits of their bits, grains as decimal text.
//!
//! Every word is saved with its unit; if the book now gives it another one, the save is refused. The same for the unit of a kind,
//! and for its kg, its shares, h and c_p: with another number there would be mass or warmth from nowhere. The same for the motions of the
//! book whose speed some node has: a place and a speed are saved as states, and their energy hangs on which inertia belongs to them.
use super::books::{kept, kind_of};
use super::grains::Grains;
use super::motion;
use super::place::{Link, Node, Pace, Places};
use super::step::{Memory, LONGEST_MS};
use super::store::{Owner, Sort, StoreRow, Stores};
use super::world::{GapNote, GapRow, World};
use super::{Ms, Totals, MAX_MS};
use crate::book::settings::Motion;
use crate::book::{Book, Kind};
use crate::error::{LawsError, Result};
use crate::json::{self, Row};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_core::canon::to_canon_string;

/// The number of the form; another one is refused. 2: with `motions`.
pub const FORMAT: u32 = 2;

const KEYS: [&str; 16] = [
    "format", "book", "laws", "now_ms", "tol", "kinds", "words", "fields", "motions", "nodes",
    "links", "stores", "memory", "placed", "gaps", "about",
];
/// What the text is, for whoever opens the file.
const ABOUT: &str = "a world of we-laws";
const KIND_KEYS: [&str; 5] = ["unit", "kg", "h", "c_p", "of"];
const MOTION_KEYS: [&str; 2] = ["speed", "inertia"];
const NODE_KEYS: [&str; 11] = [
    "outside",
    "stuff",
    "energy",
    "state",
    "par",
    "refs",
    "born_ms",
    "age_s",
    "mass0",
    "capacity0",
    "pace",
];
const PACE_KEYS: [&str; 4] = ["at_ms", "step_ms", "day", "steps"];
const LINK_KEYS: [&str; 6] = ["a", "b", "c", "par", "state", "born_ms"];
const STORE_KEYS: [&str; 7] = ["sort", "scale", "lo", "hi", "value", "grains", "booked"];
const TOTAL_KEYS: [&str; 3] = ["joules", "kg", "parts"];
const GAP_KEYS: [&str; 4] = ["at", "sort", "text", "first_ms"];

// ---- to text ----

pub fn save(world: &World) -> Result<String> {
    let book = &*world.book;
    let mut kinds: BTreeSet<&str> = BTreeSet::new();
    let mut words: BTreeSet<&str> = BTreeSet::new();
    let mut fields: BTreeSet<&str> = BTreeSet::new();

    let mut nodes = Map::new();
    for (name, n) in &world.places.nodes {
        kinds.extend(n.stuff.keys().map(String::as_str));
        words.extend(n.par.keys().chain(n.state.keys()).map(String::as_str));
        for e in n.energy.keys() {
            match book.settings.fields.contains(e) {
                true => fields.insert(e),
                false => words.insert(e),
            };
        }
        nodes.insert(name.clone(), node_json(n));
    }
    let mut links = Map::new();
    for (name, l) in &world.places.links {
        words.extend(l.par.keys().chain(l.state.keys()).map(String::as_str));
        let row = json!({
            "a": l.a, "b": l.b, "c": l.c, "par": numbers(&l.par),
            "state": names(&l.state), "born_ms": l.born_ms,
        });
        links.insert(name.clone(), row);
    }

    let mut stores = Map::new();
    for (slot, row) in world.stores.by_name() {
        if row.owner == Owner::Account && row.sort != Sort::Energy {
            let kind = kind_of(book, &row.name)
                .ok_or_else(|| LawsError::why("holds an unknown kind").at(&row.name))?;
            kinds.insert(&kind.id);
        }
        let levels = &world.stores.levels;
        let place = usize::try_from(slot.0).ok();
        let grains = place.and_then(|i| levels.grains.get(i));
        let grains = grains.filter(|_| row.sort != Sort::State);
        let booked = levels.booked.get(&slot).filter(|g| !g.is_zero());
        let row_json = json!({
            "sort": sort_name(row.sort),
            "scale": hex(row.scale),
            "lo": row.lo.map(hex),
            "hi": row.hi.map(hex),
            "value": hex(world.stores.value(slot)),
            "grains": grains.map(Grains::to_string),
            "booked": booked.map(Grains::to_string),
        });
        stores.insert(row.name.clone(), row_json);
    }

    let mut of_kinds = Map::new();
    for id in kinds {
        let k = book
            .kinds
            .get(id)
            .ok_or_else(|| LawsError::why(format!("there is no kind {id} in the book")))?;
        of_kinds.insert(id.to_string(), kind_json(book, k));
    }
    let mut of_words = Map::new();
    for w in words {
        let unit = book.units.show(&book.settings.word(w)?.dim);
        of_words.insert(w.to_string(), Value::String(unit));
    }

    let mut moving = Map::new();
    for (place, m) in motions(book, &world.places) {
        let row = json!({"speed": m.speed, "inertia": m.inertia});
        moving.insert(place.to_string(), row);
    }

    let mut memory = Map::new();
    for (law, m) in world.binding.laws.iter().zip(&world.memory) {
        if *m != Memory::default() {
            let row = json!({"spent": m.spent, "fired_ms": m.fired_ms});
            memory.insert(law.key.clone(), row);
        }
    }
    let gaps: Vec<Value> = world
        .gaps
        .values()
        .map(|g| {
            json!({
                "at": g.note.at, "sort": g.note.sort, "text": g.note.text, "first_ms": g.first_ms,
            })
        })
        .collect();
    let parts = world.placed.parts.iter();
    let parts: BTreeMap<&String, String> = parts.map(|(k, g)| (k, g.to_string())).collect();

    let all = json!({
        "about": ABOUT,
        "format": FORMAT,
        "book": book.hash.hex(),
        "laws": book.laws.keys().collect::<Vec<_>>(),
        "now_ms": world.now_ms,
        "tol": hex(world.tol),
        "kinds": of_kinds,
        "words": of_words,
        "fields": fields,
        "motions": moving,
        "nodes": nodes,
        "links": links,
        "stores": stores,
        "memory": memory,
        "placed": {
            "joules": world.placed.joules.to_string(),
            "kg": world.placed.kg.to_string(),
            "parts": parts,
        },
        "gaps": gaps,
    });
    to_canon_string(&all).map_err(|e| LawsError::why(format!("the world cannot be saved: {e}")))
}

/// The motions of the book whose speed is a state of some node, by place. An outside node counts too: it stands still only as long as this is
/// a speed.
fn motions<'a>(book: &'a Book, places: &Places) -> BTreeMap<&'a str, &'a Motion> {
    let has = |speed: &str| places.nodes.values().any(|n| n.state.contains_key(speed));
    let all = book.settings.motions.iter();
    let there = all.filter(|(_, m)| has(&m.speed));
    there.map(|(place, m)| (place.as_str(), m)).collect()
}

fn node_json(n: &Node) -> Value {
    json!({
        "outside": n.outside,
        "stuff": names(&n.stuff),
        "energy": names(&n.energy),
        "state": names(&n.state),
        "par": numbers(&n.par),
        "refs": n.refs,
        "born_ms": n.born_ms,
        "age_s": hex(n.age_s),
        "mass0": hex(n.mass0),
        "capacity0": hex(n.capacity0),
        "pace": {
            "at_ms": n.pace.at_ms, "step_ms": n.pace.step_ms, "day": n.pace.day, "steps": n.pace.steps,
        },
    })
}

fn kind_json(book: &Book, k: &Kind) -> Value {
    json!({
        "unit": book.units.show(&k.dim),
        "kg": hex(k.kg),
        "h": hex(k.h),
        "c_p": hex(k.c_p),
        "of": numbers(&k.of),
    })
}

fn sort_name(s: Sort) -> &'static str {
    match s {
        Sort::Kind(_) => "kind",
        Sort::Energy => "energy",
        Sort::State => "state",
    }
}

fn names<T>(m: &BTreeMap<String, T>) -> Vec<&String> {
    m.keys().collect()
}

fn numbers(m: &BTreeMap<String, f64>) -> Value {
    let all = m.iter().map(|(k, x)| (k.clone(), Value::String(hex(*x))));
    Value::Object(all.collect())
}

fn hex(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}

// ---- from text ----

/// Opens a save with a book that may have grown since: new rows act from now on ([`World::book_changed`] is then true). A kind, field
/// or word that the save needs and the book lacks is refused by name. Unknown keys, a missing key or a number of wrong form are
/// [`crate::LawsError::Save`]; so is a save whose parts do not fit each other (a store without its node, grains and value that differ).
/// A book by which a saved speed moves another place, or has another inertia, or is no speed at all, is refused: the energy of motion would
/// change from nowhere. So is one that makes a speed of what was only a state.
///
/// With another book the islands are first brought to now by the laws that the old book had too (by id), then all laws are
/// bound. A row that was edited so that it joins nodes which were stepped apart acts from now on as well. A share that only one of
/// the two books keeps to the grain ([`Totals`]) is counted anew from now on.
pub fn load(book: Arc<Book>, text: &str) -> Result<World> {
    let saved = Saved::read(&book, text).map_err(bad)?;
    if saved.same_book {
        saved.open(book)
    } else {
        saved.open_with_other(book)
    }
}

/// Every fault of the text itself is a fault of the save.
fn bad(e: LawsError) -> LawsError {
    match e {
        LawsError::Save(_) => e,
        other => LawsError::Save(other.to_string()),
    }
}

fn wrong<T>(why: String) -> Result<T> {
    Err(LawsError::Save(why))
}

/// A save that was read and fits the kinds and words of the book; no law is bound yet.
struct Saved {
    same_book: bool,
    laws: BTreeSet<String>,
    now_ms: Ms,
    tol: f64,
    places: Places,
    stores: Stores,
    memory: BTreeMap<String, Memory>,
    placed: Totals,
    gaps: BTreeMap<(String, String), GapRow>,
}

impl Saved {
    fn read(book: &Book, text: &str) -> Result<Saved> {
        let v = json::parse("its text", text)?;
        let format = v.get("format");
        if format.and_then(Value::as_u64) != Some(u64::from(FORMAT)) {
            let is = format.map_or("no number".to_string(), Value::to_string);
            return wrong(format!("its format is {is}, this build reads {FORMAT}"));
        }
        let row = exact("the save", &v, &KEYS)?;
        if row.str("about")? != ABOUT {
            return wrong(format!("it is not {ABOUT}"));
        }
        let hash = row.str("book")?;
        let now_ms = instant(&row, "now_ms", MAX_MS)?;
        check_kinds(book, &row)?;
        let words = check_words(book, &row)?;

        let mut made = Reader {
            words,
            now_ms,
            expected: BTreeMap::new(),
        };
        made.expect_stores(&row)?;
        let stores = made.stores(book, &row)?;
        let places = made.places(&row, &stores)?;
        check_motions(book, &places, &row)?;
        for node in places.nodes.values() {
            motion::check(book, &stores, node)?;
        }
        Ok(Saved {
            same_book: hash == book.hash.hex(),
            laws: row.texts("laws")?.into_iter().collect(),
            now_ms,
            tol: bits(&row, "tol")?,
            places,
            stores,
            memory: memory(&row, now_ms)?,
            placed: placed(&row)?,
            gaps: gaps(&row, now_ms)?,
        })
    }

    /// The world without its laws.
    fn world(self, book: Arc<Book>) -> Result<(World, BTreeMap<String, Memory>)> {
        let mut world = World::new(book, self.tol).map_err(bad)?;
        world.now_ms = self.now_ms;
        world.places = self.places;
        world.stores = self.stores;
        world.placed = self.placed;
        world.gaps = self.gaps;
        Ok((world, self.memory))
    }

    fn open(self, book: Arc<Book>) -> Result<World> {
        let (mut world, memory) = self.world(book)?;
        let stores = world.stores.len();
        world.bind(memory.clone())?;
        if world.stores.len() != stores {
            return wrong("a store that a law needs is missing".into());
        }
        let known: BTreeSet<&str> = world.binding.laws.iter().map(|l| l.key.as_str()).collect();
        if let Some(key) = memory.keys().find(|k| !known.contains(k.as_str())) {
            return wrong(format!("it remembers {key}, but no law has this key"));
        }
        for island in &world.binding.islands {
            if !one_pace(&world.places, &island.nodes) {
                let all = island.nodes.join(", ");
                return wrong(format!("{all} are stepped together, but stand apart"));
            }
        }
        balanced(world)
    }

    fn open_with_other(self, book: Arc<Book>) -> Result<World> {
        let mut past = (*book).clone();
        past.laws.retain(|id, _| self.laws.contains(id));
        let (start, memory) = self.world(Arc::clone(&book))?;
        // The binding of the old book, as far as the new one can tell it.
        let mut world = loop {
            let mut trial = start.clone();
            trial.book = Arc::new(past.clone());
            trial.bind(memory.clone())?;
            let joins: BTreeSet<String> = trial
                .binding
                .laws
                .iter()
                .filter(|l| !one_pace(&trial.places, &l.nodes))
                .map(|l| l.law.clone())
                .collect();
            if joins.is_empty() {
                break trial;
            }
            past.laws.retain(|id, _| !joins.contains(id));
        };
        world.bring_all()?;
        world.book = book;
        world.book_changed = true;
        world.rebind(memory)?;

        let there = world.totals()?;
        let kept = kept(&world.book);
        let mut parts = world.placed.parts.clone();
        parts.retain(|part, _| kept.contains(part.as_str()));
        for (part, x) in there.parts {
            parts.entry(part).or_insert(x);
        }
        world.placed.parts = parts;
        balanced(world)
    }
}

/// A world whose books close; a save that was changed by hand is found here at the latest.
fn balanced(world: World) -> Result<World> {
    let off = world.books()?;
    if off.is_zero() {
        return Ok(world);
    }
    let parts = off.parts.iter().map(|(k, g)| format!(", {k} {g}"));
    let parts: String = parts.collect();
    wrong(format!(
        "its books do not close: J {}, kg {}{parts} grains",
        off.joules, off.kg
    ))
}

/// Do all these nodes stand at the same instant with the same step?
fn one_pace<'a>(places: &Places, nodes: impl IntoIterator<Item = &'a String>) -> bool {
    let mut paces = nodes
        .into_iter()
        .filter_map(|n| places.nodes.get(n))
        .map(|n| n.pace);
    match paces.next() {
        Some(first) => paces.all(|p| p == first),
        None => true,
    }
}

/// What the name of a store must stand for.
struct Expected {
    sort: Sort,
    owner: Owner,
    fixed: bool,
}

struct Reader {
    words: BTreeSet<String>,
    now_ms: Ms,
    /// By name; taken out when the store is read.
    expected: BTreeMap<String, Expected>,
}

impl Reader {
    fn expect(&mut self, name: String, sort: Sort, owner: Owner, fixed: bool) -> Result<()> {
        let row = Expected { sort, owner, fixed };
        match self.expected.insert(name.clone(), row) {
            None => Ok(()),
            Some(_) => wrong(format!("{name} is named twice")),
        }
    }

    /// Every store that nodes and links speak of. The grain of a kind is filled in when its store is read.
    fn expect_stores(&mut self, top: &Row<'_>) -> Result<()> {
        let mut outside = BTreeMap::new();
        for (name, v) in top.pairs("nodes")? {
            let row = exact(name, v, &NODE_KEYS)?;
            match name.split_once('.') {
                Some((a, b)) if !a.is_empty() && !b.is_empty() && !name.starts_with('~') => {}
                _ => return wrong(format!("\"{name}\" is no name of a node")),
            }
            let fixed = row.flag("outside")?;
            outside.insert(name, fixed);
            let own = || Owner::Node(name.to_string());
            self.expect(format!("{name}.H"), Sort::Energy, own(), fixed)?;
            for kind in row.texts("stuff")? {
                let grain = crate::book::Grain::Fine;
                self.expect(format!("{name}.kg.{kind}"), Sort::Kind(grain), own(), fixed)?;
            }
            for e in row.texts("energy")? {
                self.expect(format!("{name}.E.{e}"), Sort::Energy, own(), fixed)?;
            }
            for s in row.texts("state")? {
                self.expect(format!("{name}.{s}"), Sort::State, own(), false)?;
            }
        }
        for (name, v) in top.pairs("links")? {
            let row = exact(name, v, &LINK_KEYS)?;
            let mut owner = None;
            for end in [Some(row.str("a")?), Some(row.str("b")?), end_c(&row)?]
                .into_iter()
                .flatten()
            {
                match outside.get(end) {
                    None => return wrong(format!("{name} is a link to unknown node {end}")),
                    Some(false) if owner.is_none() => owner = Some(end.to_string()),
                    Some(_) => {}
                }
            }
            for s in row.texts("state")? {
                let Some(owner) = owner.clone() else {
                    return wrong(format!("{name} has a state, but all its ends are outside"));
                };
                self.expect(
                    format!("{name}.{s}"),
                    Sort::State,
                    Owner::Node(owner),
                    false,
                )?;
            }
        }
        Ok(())
    }

    fn stores(&mut self, book: &Book, top: &Row<'_>) -> Result<Stores> {
        let mut out = Stores::default();
        for (name, v) in top.pairs("stores")? {
            let row = exact(name, v, &STORE_KEYS)?;
            let expected = match self.expected.remove(name) {
                Some(e) => e,
                None if name.starts_with("~out.") => Expected {
                    sort: if name.starts_with("~out.E.") {
                        Sort::Energy
                    } else {
                        Sort::Kind(crate::book::Grain::Fine)
                    },
                    owner: Owner::Account,
                    fixed: true,
                },
                None => return wrong(format!("{name} is a store of nothing that is there")),
            };
            let Expected { sort, owner, fixed } = expected;
            let sort = match sort {
                Sort::Kind(_) => match kind_of(book, name) {
                    Some(k) => Sort::Kind(k.grain),
                    None => return wrong(format!("{name} holds a kind that is not in the book")),
                },
                other => other,
            };
            if row.str("sort")? != sort_name(sort) {
                return wrong(format!(
                    "{name} must be a store of sort {}",
                    sort_name(sort)
                ));
            }
            let value = bits(&row, "value")?;
            let scale = bits(&row, "scale")?;
            if !(scale > 0.0) {
                return wrong(format!("the scale of {name} must be above 0"));
            }
            let (lo, hi) = (opt_bits(&row, "lo")?, opt_bits(&row, "hi")?);
            if lo.is_some_and(|m| value < m) || hi.is_some_and(|m| value > m) {
                return wrong(format!("{name} is outside its own range"));
            }
            let grains = opt_grains(&row, "grains")?;
            let booked = opt_grains(&row, "booked")?;
            let grains = match (grains, sort) {
                (None, Sort::State) => Grains::ZERO,
                (Some(g), Sort::Kind(_) | Sort::Energy) => g,
                _ => return wrong(format!("{name}: a state has no grains, all else has")),
            };
            let slot = out.restore(
                StoreRow {
                    name: name.to_string(),
                    sort,
                    owner,
                    scale,
                    lo,
                    hi,
                    fixed,
                },
                grains,
                value,
            )?;
            if out.value(slot).to_bits() != value.to_bits() {
                return wrong(format!("the value of {name} is not that of its grains"));
            }
            if let Some(x) = booked {
                if !fixed {
                    return wrong(format!(
                        "{name} is not outside, but something is booked on it"
                    ));
                }
                out.shift(slot, x)?;
            }
        }
        match self.expected.keys().next() {
            Some(name) => wrong(format!("the store {name} is missing")),
            None => Ok(out),
        }
    }

    fn places(&self, top: &Row<'_>, stores: &Stores) -> Result<Places> {
        let slots = |row: &Row<'_>, key: &str, before: &str| -> Result<BTreeMap<_, _>> {
            let mut out = BTreeMap::new();
            for short in row.texts(key)? {
                let name = format!("{before}{short}");
                let Some(slot) = stores.find(&name) else {
                    return wrong(format!("the store {name} is missing"));
                };
                out.insert(short, slot);
            }
            Ok(out)
        };
        let mut out = Places::default();
        for (name, v) in top.pairs("nodes")? {
            let row = exact(name, v, &NODE_KEYS)?;
            let Some(heat) = stores.find(&format!("{name}.H")) else {
                return wrong(format!("the store {name}.H is missing"));
            };
            let node = Node {
                name: name.to_string(),
                outside: row.flag("outside")?,
                stuff: slots(&row, "stuff", &format!("{name}.kg."))?,
                heat,
                energy: slots(&row, "energy", &format!("{name}.E."))?,
                state: slots(&row, "state", &format!("{name}."))?,
                par: floats(&row, "par")?,
                gets: BTreeMap::new(),
                refs: refs(&row)?,
                born_ms: instant(&row, "born_ms", self.now_ms)?,
                age_s: bits(&row, "age_s")?,
                mass0: bits(&row, "mass0")?,
                capacity0: bits(&row, "capacity0")?,
                pace: pace(name, &row, self.now_ms)?,
            };
            let words = node.par.keys().chain(node.state.keys());
            self.explained(name, words)?;
            self.explained(name, node.energy.keys())?;
            out.nodes.insert(name.to_string(), node);
        }
        for (name, v) in top.pairs("links")? {
            let row = exact(name, v, &LINK_KEYS)?;
            let link = Link {
                name: name.to_string(),
                a: row.str("a")?.to_string(),
                b: row.str("b")?.to_string(),
                c: end_c(&row)?.map(str::to_string),
                par: floats(&row, "par")?,
                state: slots(&row, "state", &format!("{name}."))?,
                born_ms: instant(&row, "born_ms", self.now_ms)?,
            };
            if link.a == link.b {
                return wrong(format!("{name} has {} at both ends", link.a));
            }
            self.explained(name, link.par.keys().chain(link.state.keys()))?;
            out.links.insert(name.to_string(), link);
        }
        Ok(out)
    }

    /// Every word must stand in the save with its unit, else nobody would have compared it with the book.
    fn explained<'a>(&self, at: &str, words: impl Iterator<Item = &'a String>) -> Result<()> {
        for w in words {
            if !self.words.contains(w) {
                return wrong(format!("{at} has the word {w}, whose unit is not told"));
            }
        }
        Ok(())
    }
}

/// An object with exactly these keys.
fn exact<'a>(at: &'a str, v: &'a Value, keys: &[&str]) -> Result<Row<'a>> {
    let row = Row::new(at, v, keys)?;
    for key in keys {
        row.need(key)?;
    }
    Ok(row)
}

/// The kinds of the save are those of the book, in every number that stores hang on.
fn check_kinds(book: &Book, top: &Row<'_>) -> Result<()> {
    for (id, v) in top.pairs("kinds")? {
        let at = format!("kind {id}");
        let row = exact(&at, v, &KIND_KEYS)?;
        let Some(k) = book.kinds.get(id) else {
            return wrong(format!("it needs the kind {id}, which is not in the book"));
        };
        let (was, is) = (row.str("unit")?, book.units.show(&k.dim));
        if was != is {
            return wrong(format!(
                "the kind {id} was counted in {was}, the book says {is}"
            ));
        }
        let old = [
            ("kg", bits(&row, "kg")?, k.kg),
            ("h", bits(&row, "h")?, k.h),
            ("c_p", bits(&row, "c_p")?, k.c_p),
        ];
        if let Some((key, was, is)) = old.iter().find(|(_, a, b)| a.to_bits() != b.to_bits()) {
            return wrong(format!(
                "{key} of one unit of the kind {id} was {was}, the book says {is}"
            ));
        }
        if floats(&row, "of")? != k.of {
            return wrong(format!(
                "the kind {id} was made of other parts than the book says"
            ));
        }
    }
    Ok(())
}

/// The words of the save have the units of the book. Gives all names that a node or link may use.
fn check_words(book: &Book, top: &Row<'_>) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for (name, v) in top.pairs("words")? {
        let Some(was) = v.as_str() else {
            return wrong(format!("the unit of the word {name} must be a text"));
        };
        let is = book.units.show(&book.settings.word(name)?.dim);
        if was != is {
            return wrong(format!("the word {name} was in {was}, the book says {is}"));
        }
        out.insert(name.to_string());
    }
    for name in top.texts("fields")? {
        if !book.settings.fields.contains(&name) {
            return wrong(format!(
                "it needs the field {name}, which is not in the book"
            ));
        }
        out.insert(name);
    }
    Ok(out)
}

/// The speeds of the save move the same places with the same inertia as in the book.
fn check_motions(book: &Book, places: &Places, top: &Row<'_>) -> Result<()> {
    let is = motions(book, places);
    let mut was = BTreeMap::new();
    for (place, v) in top.pairs("motions")? {
        let at = format!("motion {place}");
        let row = exact(&at, v, &MOTION_KEYS)?;
        let m = Motion {
            speed: row.str("speed")?.to_string(),
            inertia: row.str("inertia")?.to_string(),
        };
        was.insert(place, m);
    }
    let tell = |m: Option<&Motion>| match m {
        Some(m) => format!("with the speed {} and the inertia {}", m.speed, m.inertia),
        None => "not at all".to_string(),
    };
    for place in was.keys().chain(is.keys()) {
        let (old, new) = (was.get(place), is.get(place).copied());
        if old != new {
            return wrong(format!(
                "its nodes move along {place} {}, by the book {}; the energy of motion would not be the same",
                tell(old),
                tell(new)
            ));
        }
    }
    Ok(())
}

fn refs(row: &Row<'_>) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (name, v) in row.pairs("refs")? {
        let Some(to) = v.as_str() else {
            return Err(row.fault(format!("the reference {name} must be a text")));
        };
        out.insert(name.to_string(), to.to_string());
    }
    Ok(out)
}

fn end_c<'a>(row: &Row<'a>) -> Result<Option<&'a str>> {
    match row.need("c")? {
        Value::Null => Ok(None),
        _ => row.opt_str("c"),
    }
}

fn pace(node: &str, row: &Row<'_>, now: Ms) -> Result<Pace> {
    let row = exact(node, row.need("pace")?, &PACE_KEYS)?;
    let step_ms = instant(&row, "step_ms", LONGEST_MS)?;
    if step_ms == 0 {
        return Err(row.fault("step_ms must be above 0"));
    }
    let steps = instant(&row, "steps", i64::from(u32::MAX))?;
    Ok(Pace {
        at_ms: instant(&row, "at_ms", now)?,
        step_ms,
        day: instant(&row, "day", MAX_MS)?,
        steps: u32::try_from(steps).map_err(|_| row.fault("steps is too large"))?,
    })
}

fn memory(top: &Row<'_>, now: Ms) -> Result<BTreeMap<String, Memory>> {
    let mut out = BTreeMap::new();
    for (key, v) in top.pairs("memory")? {
        let row = exact(key, v, &["spent", "fired_ms"])?;
        let fired_ms = match row.need("fired_ms")? {
            Value::Null => None,
            _ => Some(instant(&row, "fired_ms", now)?),
        };
        let spent = row.flag("spent")?;
        out.insert(key.to_string(), Memory { spent, fired_ms });
    }
    Ok(out)
}

fn placed(top: &Row<'_>) -> Result<Totals> {
    let row = exact("placed", top.need("placed")?, &TOTAL_KEYS)?;
    let mut parts: BTreeMap<String, Grains> = BTreeMap::new();
    for (part, v) in row.pairs("parts")? {
        let Some(text) = v.as_str() else {
            return Err(row.fault(format!("the sum of {part} must be a text")));
        };
        parts.insert(part.to_string(), text.parse()?);
    }
    Ok(Totals {
        joules: row.str("joules")?.parse()?,
        kg: row.str("kg")?.parse()?,
        parts,
    })
}

fn gaps(top: &Row<'_>, now: Ms) -> Result<BTreeMap<(String, String), GapRow>> {
    let mut out = BTreeMap::new();
    for v in top.list("gaps")? {
        let row = exact("a gap", v, &GAP_KEYS)?;
        let note = GapNote {
            at: row.str("at")?.to_string(),
            sort: row.str("sort")?.to_string(),
            text: row.str("text")?.to_string(),
        };
        let first_ms = instant(&row, "first_ms", now)?;
        let key = (note.at.clone(), note.sort.clone());
        if out.insert(key, GapRow { first_ms, note }).is_some() {
            return Err(row.fault("the same gap stands there twice"));
        }
    }
    Ok(out)
}

/// A whole number from 0 to `most`.
fn instant(row: &Row<'_>, key: &str, most: i64) -> Result<i64> {
    row.need(key)?
        .as_i64()
        .filter(|x| (0..=most).contains(x))
        .ok_or_else(|| row.fault(format!("{key} must be a whole number from 0 to {most}")))
}

fn bits(row: &Row<'_>, key: &str) -> Result<f64> {
    from_hex(row.str(key)?).ok_or_else(|| broken(row, key))
}

fn opt_bits(row: &Row<'_>, key: &str) -> Result<Option<f64>> {
    match row.need(key)? {
        Value::Null => Ok(None),
        _ => bits(row, key).map(Some),
    }
}

fn opt_grains(row: &Row<'_>, key: &str) -> Result<Option<Grains>> {
    match row.need(key)? {
        Value::Null => Ok(None),
        _ => row.str(key)?.parse::<Grains>().map(Some),
    }
}

fn floats(row: &Row<'_>, key: &str) -> Result<BTreeMap<String, f64>> {
    let mut out = BTreeMap::new();
    for (name, v) in row.pairs(key)? {
        let x = v.as_str().and_then(from_hex);
        out.insert(name.to_string(), x.ok_or_else(|| broken(row, name))?);
    }
    Ok(out)
}

fn broken(row: &Row<'_>, key: &str) -> LawsError {
    row.fault(format!(
        "{key} must be the 16 hex digits of a finite number"
    ))
}

/// Reads what [`hex`] writes and nothing else.
fn from_hex(text: &str) -> Option<f64> {
    let digit = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if text.len() != 16 || !text.bytes().all(digit) {
        return None;
    }
    let x = f64::from_bits(u64::from_str_radix(text, 16).ok()?);
    x.is_finite().then_some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bits_of_a_number_come_back() {
        for x in [0.0, -0.0, 1.5, -2.5e-300, f64::MAX, f64::MIN_POSITIVE] {
            assert_eq!(from_hex(&hex(x)).map(f64::to_bits), Some(x.to_bits()));
        }
        assert_eq!(hex(1.0), "3ff0000000000000");
        for text in [
            "",
            "3ff",
            "3FF0000000000000",
            "+ff0000000000000",
            "7ff0000000000000",
            "7ff8000000000000",
            "3ff00000000000000",
        ] {
            assert_eq!(from_hex(text), None, "{text}");
        }
    }

    #[test]
    fn a_row_has_exactly_its_keys() {
        let v = json!({"a": 1, "b": 5});
        assert!(exact("x", &v, &["a", "b"]).is_ok());
        assert!(exact("x", &v, &["a"]).is_err());
        assert!(exact("x", &v, &["a", "b", "c"]).is_err());
        let row = exact("x", &v, &["a", "b"]).unwrap();
        assert_eq!(instant(&row, "b", 5).unwrap(), 5);
        assert!(instant(&row, "b", 4).is_err());
    }
}
