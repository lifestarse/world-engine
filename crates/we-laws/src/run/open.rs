//! A world from its text (`load` of kernel.py). [`super::save`] writes it and says what stands in it.
//!
//! Nothing of the text is taken on trust: whatever does not fit the book, or another part of the text, is refused with a reason.
use super::books::{kept, kind_of};
use super::grains::Grains;
use super::host::{self, Rooms};
use super::motion;
use super::place::{Link, Node, Pace, Places};
use super::save::{
    motions, sort_name, ABOUT, FORMAT, GAP_KEYS, KEYS, KIND_KEYS, LINK_KEYS, MOTION_KEYS,
    NODE_KEYS, PACE_KEYS, STORE_KEYS, TOTAL_KEYS,
};
use super::save_signals;
use super::signal::Signals;
use super::step::{Memory, LONGEST_MS};
use super::store::{Owner, Sort, StoreRow, Stores};
use super::world::{GapNote, GapRow, World};
use super::{Ms, Totals, MAX_MS};
use crate::book::settings::Motion;
use crate::book::{Book, Carrier};
use crate::error::{LawsError, Result};
use crate::json::{self, Row};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Opens a save with a book that may have grown since: new rows act from now on ([`World::book_changed`] is then true). A kind, field
/// or word that the save needs and the book lacks is refused by name. Unknown keys, a missing key or a number of wrong form are
/// [`crate::LawsError::Save`]; so is a save whose parts do not fit each other (a store without its node, grains and value that differ).
/// A book by which a saved speed moves another place, or has another inertia, or is no speed at all, is refused: the energy of motion would
/// change from nowhere. So is one that makes a speed of what was only a state, and one with other names or units in a carrier that somebody
/// hears or that is on its way.
///
/// Opening with the same book tells nobody anything: what is on its way stays there, and the run goes on with the same bits.
///
/// With another book the islands are first brought to now by the laws that the old book had too (by id), then all laws are
/// bound. A row that was edited so that it joins nodes which were stepped apart acts from now on as well. So does one that now sends something
/// else: what it sent before is heard to stop. A share that only one of
/// the two books keeps to the grain ([`Totals`]) is counted anew from now on.
///
/// The text of a hosted world gives a hosted world with the same rooms ([`super::host`]).
///
/// Another pace of time than 1 in it is refused as in [`World::set`].
pub fn load(book: Arc<Book>, text: &str) -> Result<World> {
    let saved = Saved::read(&book, text).map_err(bad)?;
    let mut world = if saved.same_book {
        saved.open(book)?
    } else {
        saved.open_with_other(book)?
    };
    world.all_even()?;
    world.settle();
    Ok(world)
}

/// Every fault of the text itself is a fault of the save.
fn bad(e: LawsError) -> LawsError {
    match e {
        LawsError::Save(_) => e,
        other => LawsError::Save(other.to_string()),
    }
}

pub(super) fn wrong<T>(why: String) -> Result<T> {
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
    signals: Signals,
    memory: BTreeMap<String, Memory>,
    placed: Totals,
    gaps: BTreeMap<(String, String), GapRow>,
    hosted: bool,
}

impl Saved {
    fn read(book: &Book, text: &str) -> Result<Saved> {
        let v = json::parse("its text", text)?;
        let format = v.get("format");
        if format.and_then(Value::as_u64) != Some(u64::from(FORMAT)) {
            let is = format.map_or("no number".to_string(), Value::to_string);
            return wrong(format!("its format is {is}, this build reads {FORMAT}"));
        }
        let told = v.get(host::HOST);
        let mut keys = KEYS.to_vec();
        keys.extend(told.map(|_| host::HOST));
        let row = exact("the save", &v, &keys)?;
        if row.str("about")? != ABOUT {
            return wrong(format!("it is not {ABOUT}"));
        }
        let hash = row.str("book")?;
        let now_ms = instant(&row, "now_ms", MAX_MS)?;
        check_kinds(book, &row)?;
        let words = check_words(book, &row)?;
        let carriers = save_signals::check_carriers(book, &row)?;

        let mut made = Reader {
            words,
            carriers,
            now_ms,
            expected: BTreeMap::new(),
        };
        made.expect_stores(book, &row)?;
        let mut stores = made.stores(book, &row)?;
        let kinds = row.pairs("kinds")?.into_iter().map(|(id, _)| id);
        let known = (&kinds.collect::<BTreeSet<&str>>(), &made.words);
        let rooms = told.map(|v| host::read(v, book, known, &mut stores));
        let rooms = rooms.transpose()?;
        let places = made.places(book, &row, &stores, rooms.as_ref())?;
        if let Some(rooms) = &rooms {
            host::fits(rooms, &places, &stores)?;
        }
        check_motions(book, &places, &row)?;
        for node in places.nodes.values() {
            motion::check(book, &stores, node)?;
        }
        let signals = row.need("signals")?;
        let signals = save_signals::read(book, &made.carriers, &places, now_ms, signals)?;
        Ok(Saved {
            same_book: hash == book.hash.hex(),
            laws: row.texts("laws")?.into_iter().collect(),
            now_ms,
            tol: bits(&row, "tol")?,
            places,
            stores,
            signals,
            memory: memory(&row, now_ms)?,
            placed: placed(&row)?,
            gaps: gaps(&row, now_ms)?,
            hosted: rooms.is_some(),
        })
    }

    /// The world without its laws.
    fn world(self, book: Arc<Book>) -> Result<(World, BTreeMap<String, Memory>)> {
        let mut world = World::new(book, self.tol).map_err(bad)?;
        world.now_ms = self.now_ms;
        world.places = self.places;
        world.stores = self.stores;
        world.signals = self.signals;
        world.placed = self.placed;
        world.gaps = self.gaps.into();
        world.hosted = self.hosted;
        Ok((world, self.memory))
    }

    fn open(self, book: Arc<Book>) -> Result<World> {
        let (mut world, memory) = self.world(book)?;
        let stores = world.stores.len();
        world.bind(memory.clone())?;
        if world.stores.len() != stores {
            return wrong("a store that a law needs is missing".into());
        }
        let laws = &world.binding.laws;
        if let Some(key) = memory.keys().find(|k| laws.named(k).is_none()) {
            return wrong(format!("it remembers {key}, but no law has this key"));
        }
        save_signals::check_bound(&world)?;
        for island in world.binding.islands.iter() {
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
                .chain(save_signals::changed(&trial.binding, &trial.signals))
                .collect();
            if joins.is_empty() {
                break trial;
            }
            past.laws.retain(|id, _| !joins.contains(id));
        };
        world.bring_all()?;
        world.book = book;
        world.book_changed = true;
        save_signals::forget_new_ears(&mut world.places, &start.places)?;
        save_signals::set_words(&mut world)?;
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
    let mut paces = nodes.into_iter().filter_map(|n| places.paces.get(n));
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
    /// The carriers whose names and units were compared with the book.
    carriers: BTreeSet<String>,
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
    fn expect_stores(&mut self, book: &Book, top: &Row<'_>) -> Result<()> {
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
            for id in row.texts("gets")? {
                if fixed {
                    return wrong(format!("{name} is outside, so it cannot hear {id}"));
                }
                for felt in save_signals::felt(self.carrier(book, name, &id)?) {
                    let store = format!("{name}.gets.{id}.{felt}");
                    self.expect(store, Sort::State, own(), false)?;
                }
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

    /// A carrier that `node` hears.
    fn carrier<'a>(&self, book: &'a Book, node: &str, id: &str) -> Result<&'a Carrier> {
        let told = book.carriers.get(id).filter(|_| self.carriers.contains(id));
        told.ok_or_else(|| {
            LawsError::Save(format!(
                "{node} hears the carrier {id}, whose units are not told"
            ))
        })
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

    fn places(
        &self,
        book: &Book,
        top: &Row<'_>,
        stores: &Stores,
        rooms: Option<&Rooms>,
    ) -> Result<Places> {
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
            let mut gets = BTreeMap::new();
            for id in row.texts("gets")? {
                let mut words = BTreeMap::new();
                for felt in save_signals::felt(self.carrier(book, name, &id)?) {
                    let store = format!("{name}.gets.{id}.{felt}");
                    let Some(slot) = stores.find(&store) else {
                        return wrong(format!("the store {store} is missing"));
                    };
                    let free = |r: &StoreRow| r.lo.is_none() && r.hi.is_none() && r.scale == 1.0;
                    if !stores.row(slot).is_some_and(free) {
                        return wrong(format!("{store} arrives; it has no limits and the scale 1"));
                    }
                    words.insert(felt.clone(), slot);
                }
                if gets.insert(id.clone(), words).is_some() {
                    return wrong(format!("{name} hears {id} twice"));
                }
            }
            let node = Node {
                name: name.to_string(),
                outside: row.flag("outside")?,
                room: rooms.and_then(|r| r.get(name)).cloned(),
                stuff: slots(&row, "stuff", &format!("{name}.kg."))?,
                heat,
                energy: slots(&row, "energy", &format!("{name}.E."))?,
                state: slots(&row, "state", &format!("{name}."))?,
                par: floats(&row, "par")?,
                gets,
                refs: refs(&row)?,
                born_ms: instant(&row, "born_ms", self.now_ms)?,
                age_s: bits(&row, "age_s")?,
                mass0: bits(&row, "mass0")?,
                capacity0: bits(&row, "capacity0")?,
            };
            let pace = pace(name, &row, self.now_ms)?;
            let words = node.par.keys().chain(node.state.keys());
            self.explained(name, words)?;
            self.explained(name, node.energy.keys())?;
            out.put_node(node, pace);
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
            out.put_link(link);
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
pub(super) fn exact<'a>(at: &'a str, v: &'a Value, keys: &[&str]) -> Result<Row<'a>> {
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
pub(super) fn instant(row: &Row<'_>, key: &str, most: i64) -> Result<i64> {
    row.need(key)?
        .as_i64()
        .filter(|x| (0..=most).contains(x))
        .ok_or_else(|| row.fault(format!("{key} must be a whole number from 0 to {most}")))
}

pub(super) fn bits(row: &Row<'_>, key: &str) -> Result<f64> {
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
        let x = bits_of(v);
        out.insert(name.to_string(), x.ok_or_else(|| broken(row, name))?);
    }
    Ok(out)
}

fn broken(row: &Row<'_>, key: &str) -> LawsError {
    row.fault(format!(
        "{key} must be the 16 hex digits of a finite number"
    ))
}

/// A finite number from its bits.
pub(super) fn bits_of(v: &Value) -> Option<f64> {
    v.as_str().and_then(from_hex)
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
    use super::super::save::hex;
    use super::*;
    use serde_json::json;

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
