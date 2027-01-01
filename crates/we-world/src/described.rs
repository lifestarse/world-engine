//! A book of laws that is described to a world \[NEW\] (DECISIONS.md 105): the texts of its files stand in one row of the log, the
//! snapshot names that row, and the book itself is derived from it at every opening and rollback.
//!
//! A thing that is placed under the book gets a law world of its own (`LawWorld`). The weather of the world is told to it row by row
//! (`LawWorld::bring`). In this build nothing drives these worlds with the clock: they stand at the instant of the placing, and
//! `Engine::laws_seen` brings a copy to now.
//!
//! The matter of the world runs under the same book: each lump is laid down as the described thing `lump`, in a law world that lives only
//! while the lump is brought to an instant (`crate::matter`). A book without that thing is the gap `world.matter.no_book`.
use crate::engine::Engine;
use crate::error::{EngineError, LoadError, RollbackError};
use crate::events::WorldEvent;
use crate::matter::port::KernelMatter;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError};
use we_core::canon::{hash128, to_canon_bytes, Hash128};
use we_core::id::{EventSeq, SiteId};
use we_core::record::{EventStore, Record, RowBody, StoreError};
use we_core::time::{Instant, Span};
use we_laws::run::{AccountRow, GapRow, Totals};
use we_laws::thing::Thing;
use we_laws::{Book, LawsError, Quantity, Sources, World};
use we_sim::oracles::{AirRow, MatterOracle};
use we_sim::{SiteState, WeatherOracle, WorldOracles};

/// The tolerance of the law worlds. At the ordinary one of the kernel (`World::TOLERANCE`, 0.1) the steps alone are 0.012 K off when 1 kg of
/// iron cools for an hour. The method is of second order, so half of it halves the error for about 1.4 times the steps.
pub(crate) const TOLERANCE: f64 = 0.05;
/// The described thing as which fires are laid down.
const FIRE: &str = "fire";
/// 0 C in K.
const ZERO_C_K: f64 = 273.15;

/// One file of a description, as its author wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LawFile {
    /// Only for messages; no file is opened.
    pub name: String,
    pub text: String,
}

/// What is described to a world: the accepted book, the things it can place, and the law worlds that run under it.
#[derive(Clone, Debug)]
pub struct Described {
    /// The row of the log that holds the texts.
    pub row: EventSeq,
    /// Hash of the files, with their names and in their order.
    pub files: Hash128,
    pub book: Arc<Book>,
    pub things: BTreeMap<String, Thing>,
    /// The thing `fire`, as which everything that burns is laid down (`crate::matter::fire`). None: the files have no such thing.
    pub fire: Option<Thing>,
    /// The pieces of the fires run beforehand under this book (`crate::ahead`).
    pub(crate) foreseen: Arc<crate::matter::fire::Foreseen>,
    /// One law world for each home or placed thing, by its settlement and its name there: the kernel cannot take a thing out again, and a
    /// fault then stops one of them only.
    pub worlds: BTreeMap<(SiteId, String), LawWorld>,
}

/// A law world that stands still for good: from `at` on it is not known how it would go on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Halted {
    pub at: Instant,
    pub why: String,
}

/// One placed thing in a kernel world of its own.
#[derive(Clone, Debug)]
pub struct LawWorld {
    /// The name of the described thing.
    pub thing: String,
    /// The key of the place where it stands.
    pub place: String,
    /// For each outside node of the thing the key of the open place where it lies. These keys are the rooms of the kernel.
    pub outdoors: BTreeMap<String, String>,
    /// The instant of the placing: 0 ms in the kernel.
    pub origin: Instant,
    /// The end of the row of weather that was told last; None: that row has no end, or nothing of the thing is outside.
    pub told_until: Option<Instant>,
    pub halted: Option<Halted>,
    pub world: World,
}

/// The air of one settlement, by the weather of the world.
pub(crate) struct Air<'a> {
    weather: Option<&'a dyn WeatherOracle>,
    lat: f64,
    lon: f64,
}

impl<'a> Air<'a> {
    pub(crate) fn of(or: &'a WorldOracles, site: &SiteState) -> Air<'a> {
        Air {
            weather: or.weather.as_deref(),
            lat: site.lat,
            lon: site.lon,
        }
    }

    /// The row that holds at an instant. A row that does not end after it would never be left, so it counts as unknown weather.
    fn row(&self, at: Instant) -> Result<AirRow, LawsError> {
        self.weather
            .and_then(|w| w.air_row(self.lat, self.lon, at))
            .filter(|row| row.until.is_none_or(|until| until > at))
            .ok_or_else(|| LawsError::why(format!("the weather at {at} is unknown")))
    }
}

impl LawWorld {
    /// The instant at which it stands.
    pub fn now(&self) -> Instant {
        self.origin + Span(self.world.now_ms())
    }

    /// Runs it to `target`. Each row of the weather is told at its own first instant, however far the target lies, so the result does not
    /// hang on how the time is cut. If the weather is unknown or the kernel reports an error, it halts where it stands, and stays there.
    /// It never goes back: for a target before its instant nothing happens.
    pub(crate) fn bring(&mut self, air: &Air<'_>, target: Instant) {
        if self.halted.is_some() || target < self.now() {
            return;
        }
        if let Err(e) = self.run_on(air, target) {
            self.halted = Some(Halted {
                at: self.now(),
                why: e.to_string(),
            });
        }
    }

    fn run_on(&mut self, air: &Air<'_>, target: Instant) -> Result<(), LawsError> {
        while let Some(end) = self.told_until.filter(|until| *until <= target) {
            self.world.run_to(end.since(self.origin).0)?;
            self.tell(&air.row(end)?)?;
        }
        self.world.run_to(target.since(self.origin).0)
    }

    /// Tells all open places the air of a row.
    fn tell(&mut self, row: &AirRow) -> Result<(), LawsError> {
        for room in self.outdoors.values() {
            self.world.tell(room, row.air_c + ZERO_C_K)?;
        }
        self.told_until = row.until;
        Ok(())
    }

    /// What there is to see of it now.
    fn seen(&self, air: &Air<'_>, now: Instant) -> LawsSeen {
        let mut at_now = self.clone();
        at_now.bring(air, now);
        // A world that an error of the kernel halted cannot be looked at as a whole; then its nodes are read as they stand.
        let world = match at_now.world.look(at_now.world.now_ms()) {
            Ok(look) => look,
            Err(_) => at_now.world.clone(),
        };
        let mut nodes = BTreeMap::new();
        let mut unread = BTreeMap::new();
        for node in world.places().nodes.keys() {
            let mut values = BTreeMap::new();
            for word in world.words(node).unwrap_or_default() {
                match world.get(node, &word) {
                    Ok(value) => {
                        values.insert(word, value);
                    }
                    Err(e) => {
                        unread.insert(format!("{node}.{word}"), e.to_string());
                    }
                }
            }
            nodes.insert(node.clone(), values);
        }
        LawsSeen {
            thing: self.thing.clone(),
            place: self.place.clone(),
            at: at_now.now(),
            halted: at_now.halted,
            nodes,
            unread,
            gaps: world.gaps().cloned().collect(),
            outside: world.account(),
            books: world.books().map_err(|e| e.to_string()),
        }
    }

    fn key(&self, site: SiteId, id: &str) -> Result<WorldKey, LawsError> {
        Ok(WorldKey {
            site,
            id: id.to_string(),
            thing: self.thing.clone(),
            place: self.place.clone(),
            outdoors: self.outdoors.clone(),
            origin: self.origin,
            told_until: self.told_until,
            halted: self.halted.clone(),
            world: self
                .world
                .save()
                .map_err(|e| e.at(&format!("law world {id}")))?,
        })
    }

    /// The law world of a key, under the book of its description. What does not fit together was changed by hand.
    fn restore(key: &WorldKey, d: &Described) -> Result<LawWorld, String> {
        if !d.things.contains_key(&key.thing) {
            return Err(format!("no thing {} is described", key.thing));
        }
        let world = World::load(d.book.clone(), &key.world).map_err(|e| e.to_string())?;
        if world.book_changed() {
            return Err("it was saved under another book".into());
        }
        for (node, open) in &key.outdoors {
            let full = format!("{}.{node}", key.id);
            let room = world
                .places()
                .nodes
                .get(&full)
                .and_then(|n| n.room.as_ref());
            if room.is_none_or(|r| r.name != *open) {
                return Err(format!("{full} does not stand in {open}"));
            }
        }
        let w = LawWorld {
            thing: key.thing.clone(),
            place: key.place.clone(),
            outdoors: key.outdoors.clone(),
            origin: key.origin,
            told_until: key.told_until,
            halted: key.halted.clone(),
            world,
        };
        // Who is brought to the end of a row is told the next one there.
        if w.halted.is_none() && w.told_until.is_some_and(|until| until <= w.now()) {
            return Err("it stands beyond the weather that it was told".into());
        }
        Ok(w)
    }
}

/// What `Engine::laws_seen` tells of one law world.
#[derive(Clone, Debug, PartialEq)]
pub struct LawsSeen {
    pub thing: String,
    pub place: String,
    /// The instant that is seen: now, or that of the halt.
    pub at: Instant,
    pub halted: Option<Halted>,
    /// Each node by its full name (`id.node`), with its words (`World::words`) and their values. None: it has no such value now, as the temperature
    /// of something empty.
    pub nodes: BTreeMap<String, BTreeMap<String, Option<Quantity>>>,
    /// Words (`id.node.word`) that could not be read, with the reason. Only a halted world can have such.
    pub unread: BTreeMap<String, String>,
    pub gaps: Vec<GapRow>,
    /// What the outside gave and took.
    pub outside: Vec<AccountRow>,
    /// What there is minus what was placed: always 0.
    pub books: Result<Totals, String>,
}

/// `LawWorld` in a snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorldKey {
    site: SiteId,
    id: String,
    thing: String,
    place: String,
    outdoors: BTreeMap<String, String>,
    origin: Instant,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    told_until: Option<Instant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    halted: Option<Halted>,
    /// As the kernel saves it.
    world: String,
}

/// `Described` in a snapshot (key "described", absent while nothing is described).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DescribedKey {
    row: EventSeq,
    /// The hash of the book says nothing about the things and the names of the files; this one does.
    files: Hash128,
    book: Hash128,
    /// In the order of settlement and name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    worlds: Vec<WorldKey>,
}

impl Described {
    /// Puts the files together in their order and checks them. The worked examples of the formulas are tested by `we laws check` and
    /// not here. `row` is the row that holds the files.
    fn read(row: EventSeq, files: &[LawFile]) -> Result<Described, LawsError> {
        if files.is_empty() {
            return Err(LawsError::why("no file is given, so nothing is described"));
        }
        let mut sources = Sources::default();
        for f in files {
            sources.add(&f.name, &f.text)?;
        }
        let checked = we_laws::check(&sources, false);
        // Without a book each thing only says that the book has faults; the fault itself is told instead.
        let no_book = checked.book.is_none();
        let mut rows = checked
            .rows
            .iter()
            .filter(|r| !(no_book && r.sort == "thing"));
        if let Some(fault) = rows.find_map(|r| r.faults.first()) {
            return Err(fault.clone());
        }
        let Some(book) = checked.book else {
            return Err(LawsError::why("the book is not accepted"));
        };
        Ok(Described {
            row,
            files: hash_of(files)?,
            book: Arc::new(book),
            fire: checked.things.get(FIRE).cloned(),
            things: checked.things,
            foreseen: Arc::default(),
            worlds: BTreeMap::new(),
        })
    }

    /// What the snapshot holds of it.
    pub(crate) fn key(&self) -> Result<DescribedKey, LawsError> {
        let worlds = self.worlds.iter();
        let worlds = worlds.map(|((site, id), w)| w.key(*site, id));
        let worlds = worlds.collect::<Result<_, _>>()?;
        Ok(DescribedKey {
            row: self.row,
            files: self.files,
            book: self.book.hash,
            worlds,
        })
    }

    /// The description that `key` stands for, from the files of its row.
    fn restore(key: &DescribedKey, files: &[LawFile]) -> Result<Described, String> {
        let found = hash_of(files).map_err(|e| e.to_string())?;
        if found != key.files {
            return Err(format!(
                "its files have the hash {found}, those described have {}",
                key.files
            ));
        }
        let mut d = Described::read(key.row, files).map_err(|e| e.to_string())?;
        if d.book.hash != key.book {
            return Err(format!(
                "its book has the hash {}, the one described has {}",
                d.book.hash, key.book
            ));
        }
        for k in &key.worlds {
            let wrong = |why: String| format!("law world {} in {}: {why}", k.id, k.site);
            let w = LawWorld::restore(k, &d).map_err(wrong)?;
            if d.worlds.insert((k.site, k.id.clone()), w).is_some() {
                return Err(wrong("is there twice".into()));
            }
        }
        Ok(d)
    }

    /// The description of a snapshot whose mark is the row `mark`; None without a key. The record is only read, so a refusal leaves
    /// it as it is.
    pub(crate) fn of_snapshot<S: EventStore>(
        record: &Record<S>,
        key: Option<&DescribedKey>,
        mark: EventSeq,
    ) -> Result<Option<Described>, DescribedRefusal> {
        let Some(key) = key else {
            return Ok(None);
        };
        let wrong = |why: String| DescribedRefusal::Row { row: key.row, why };
        // A row after the snapshot, or on a line that was left by a rollback, is not the one that it means.
        let row = match record.on_line_at(key.row, mark) {
            true => record.rows(key.row, key.row)?.into_iter().next(),
            false => None,
        };
        let Some(row) = row else {
            return Err(wrong("is not on the line of this snapshot".into()));
        };
        let event = match &row.body {
            RowBody::Event(ev) => ev
                .decode::<WorldEvent>()
                .map_err(|e| wrong(e.to_string()))?,
            _ => None,
        };
        let Some(WorldEvent::LawsDescribed { files }) = event else {
            return Err(wrong("describes no laws".into()));
        };
        Described::restore(key, &files).map(Some).map_err(wrong)
    }
}

/// The first place where a thing refers to something that is not a node of itself. It would stand alone in its world, so there is nothing
/// that it could mean.
fn refers_away(thing: &Thing) -> Option<String> {
    if let Some((link, other, node)) = thing.far_ends().into_iter().next() {
        return Some(format!("{link} is a link to {other}.{node}"));
    }
    let own = |whom: &str| match whom.split_once('.') {
        None => thing.nodes.contains_key(whom),
        Some((of, node)) => of == thing.id && thing.nodes.contains_key(node),
    };
    thing.nodes.iter().find_map(|(node, row)| {
        let (word, whom) = row.refs.iter().find(|(_, whom)| !own(whom))?;
        Some(format!("{}.{node} has the {word} {whom}", thing.id))
    })
}

fn hash_of(files: &[LawFile]) -> Result<Hash128, LawsError> {
    match to_canon_bytes(files) {
        Ok(bytes) => Ok(hash128(&bytes)),
        Err(e) => Err(LawsError::why(format!("the files have no hash: {e}"))),
    }
}

/// Why the description of a snapshot is refused; `open` and `rollback` report it as their own error.
#[derive(Debug)]
pub(crate) enum DescribedRefusal {
    Store(StoreError),
    /// The row that the snapshot names is not the one that was described.
    Row {
        row: EventSeq,
        why: String,
    },
}

impl From<StoreError> for DescribedRefusal {
    fn from(e: StoreError) -> DescribedRefusal {
        DescribedRefusal::Store(e)
    }
}

fn refused_row(row: EventSeq, why: &str) -> String {
    format!("the laws described in row {}: {why}", row.0)
}

impl From<DescribedRefusal> for LoadError {
    fn from(r: DescribedRefusal) -> LoadError {
        match r {
            DescribedRefusal::Store(e) => LoadError::Store(e),
            DescribedRefusal::Row { row, why } => LoadError::Snapshot(refused_row(row, &why)),
        }
    }
}

impl From<DescribedRefusal> for RollbackError {
    fn from(r: DescribedRefusal) -> RollbackError {
        match r {
            DescribedRefusal::Store(e) => RollbackError::Store(e),
            DescribedRefusal::Row { row, why } => RollbackError::Snapshot(refused_row(row, &why)),
        }
    }
}

impl<S: EventStore> Engine<S> {
    /// Describes a book of laws to the world: the files are put together in their order, checked (`we_laws::check`) and kept whole in one
    /// row of the log. A second description takes the place of the first; it is refused while a thing is placed under the first.
    ///
    /// `EngineError::Laws` says the first fault; then the world, the record and its pending rows are as before.
    /// `EngineError::Commit` as for every input: when an earlier commit still cannot be retried, nothing was changed.
    pub fn describe(&mut self, files: &[LawFile]) -> Result<(), EngineError> {
        self.refuse_if_degraded().map_err(EngineError::Commit)?;
        // The number that the row gets: it stands behind the pending ones, and a failed commit keeps their order.
        let row = EventSeq(self.record.head().seq.0 + self.record.pending() as u64 + 1);
        self.describe_as(row, files)?;
        self.emit(WorldEvent::LawsDescribed {
            files: files.to_vec(),
        });
        self.commit_input().map_err(EngineError::Commit)
    }

    /// `describe` without the log, for a replay too: `row` is the row that holds the files.
    pub(crate) fn describe_as(
        &mut self,
        row: EventSeq,
        files: &[LawFile],
    ) -> Result<(), EngineError> {
        let mut placed = self.described.iter().flat_map(|d| d.worlds.keys());
        if let Some((site, id)) = placed.next() {
            return Err(EngineError::Laws(format!(
                "{id} is placed in {site} under the laws that are described; others cannot take their place"
            )));
        }
        let described =
            Described::read(row, files).map_err(|e| EngineError::Laws(e.to_string()))?;
        self.described = Some(described);
        self.or.matter = self.matter_port();
        // What was worked out under other laws.
        *self.seen.get_mut().unwrap_or_else(PoisonError::into_inner) = Default::default();
        Ok(())
    }

    /// The laws of matter for the food of larders and stalls. None = no book with the thing `lump` is described.
    pub(crate) fn matter_port(&self) -> Option<Arc<dyn MatterOracle>> {
        let (book, lump) = self.matter_book()?;
        Some(Arc::new(KernelMatter::new(book, lump)))
    }

    /// Puts a described thing into a place of a settlement, now. It gets a law world of its own, and `id` is its name in the settlement.
    ///
    /// `thing` is the name of the thing in the files of `describe`. `place` is the key of a place of the settlement (`home.<address>`,
    /// `SiteGraph::keys`). `outdoors` gives for each outside node of the thing, by its name in the thing, the key of the open place where it lies:
    /// `street`, `market`, `field` or an open workplace.
    ///
    /// **Of the place only the temperature of the air is told**, in the open places and row by row of the weather. A law that reads g, the pressure
    /// or the density of the air of the book still takes the constants of the book. People do not feel the thing yet, and nothing but tests calls
    /// this function in this build.
    ///
    /// `EngineError::Laws` says what is wrong, in the words of the kernel where that refuses; then the world, the record and its pending rows are
    /// as before. `EngineError::Commit` as for every input.
    pub fn place_described(
        &mut self,
        site: SiteId,
        id: &str,
        thing: &str,
        place: &str,
        outdoors: &BTreeMap<String, String>,
    ) -> Result<(), EngineError> {
        self.refuse_if_degraded().map_err(EngineError::Commit)?;
        self.place_described_as(site, id, thing, place, outdoors)?;
        self.emit(WorldEvent::ThingPlaced {
            site,
            id: id.to_string(),
            thing: thing.to_string(),
            place: place.to_string(),
            outdoors: outdoors.clone(),
        });
        self.commit_input().map_err(EngineError::Commit)
    }

    /// `place_described` without the log, for a replay too.
    pub(crate) fn place_described_as(
        &mut self,
        site: SiteId,
        id: &str,
        thing: &str,
        place: &str,
        outdoors: &BTreeMap<String, String>,
    ) -> Result<(), EngineError> {
        let w = self
            .law_world(site, id, thing, place, outdoors)
            .map_err(|e| EngineError::Laws(e.to_string()))?;
        if let Some(d) = self.described.as_mut() {
            d.worlds.insert((site, id.to_string()), w);
        }
        Ok(())
    }

    /// The law world that a placing now would make. Changes nothing.
    fn law_world(
        &self,
        site: SiteId,
        id: &str,
        thing: &str,
        place: &str,
        outdoors: &BTreeMap<String, String>,
    ) -> Result<LawWorld, LawsError> {
        let refused = |why: String| Err(LawsError::why(why));
        if self.ended {
            return refused("the world has ended; nothing can be placed".into());
        }
        let Some(d) = self.described.as_ref() else {
            return refused("no laws are described to this world; describe them first".into());
        };
        let Some(s) = self.st.sites.get(site) else {
            return refused(format!("there is no settlement {site}"));
        };
        let Some(what) = d.things.get(thing) else {
            return refused(format!("no thing {thing} is described"));
        };
        let known = |key: &str| {
            let graph = self.graphs.get(&site);
            graph.is_some_and(|g| g.keys.contains_key(key))
        };
        if !known(place) {
            return refused(format!("{site} has no place {place}"));
        }
        if d.worlds.contains_key(&(site, id.to_string())) {
            return refused(format!(
                "{id} is placed in {site} already; choose another name"
            ));
        }
        if let Some(where_to) = refers_away(what) {
            return refused(format!(
                "{thing} refers to another thing, and each stands in a world of its own: {where_to}"
            ));
        }
        for node in outdoors.keys() {
            match what.nodes.get(node) {
                None => {
                    return refused(format!(
                        "{thing} has no node {node} that could lie outdoors"
                    ))
                }
                Some(n) if !n.outside => {
                    return refused(format!(
                        "{thing}.{node} is not outside, so it lies in no open place"
                    ))
                }
                Some(_) => {}
            }
        }
        for (node, _) in what.nodes.iter().filter(|(_, n)| n.outside) {
            let Some(key) = outdoors.get(node) else {
                return refused(format!(
                    "{thing}.{node} is outside; say in which open place it lies"
                ));
            };
            if key == "water" {
                return refused(format!(
                    "{thing}.{node} cannot lie in water: only the temperature of the air is told"
                ));
            }
            if !known(key) {
                return refused(format!("{site} has no place {key} for {thing}.{node}"));
            }
            if !crate::places::open_keys().any(|open| open == *key) {
                return refused(format!(
                    "{thing}.{node} is outside, but {key} is under a roof"
                ));
            }
        }
        let mut w = LawWorld {
            thing: thing.to_string(),
            place: place.to_string(),
            outdoors: outdoors.clone(),
            origin: self.st.now,
            told_until: None,
            halted: None,
            world: World::hosted(d.book.clone(), TOLERANCE)?,
        };
        // Without anything outside it asks nothing of the weather.
        if !outdoors.is_empty() {
            w.tell(&Air::of(&self.or, s).row(self.st.now)?)?;
        }
        w.world.place_in(id, what, outdoors)?;
        Ok(w)
    }

    /// What is placed in a settlement under the described laws, by name, as it is now. It is read from copies that are brought to now, so nothing in
    /// the world changes, and it does not matter when somebody looks. A thing that halts on the way is told as it stood then, with the reason.
    ///
    /// `EngineError::Laws` if there is no such settlement.
    pub fn laws_seen(&self, site: SiteId) -> Result<BTreeMap<String, LawsSeen>, EngineError> {
        let Some(s) = self.st.sites.get(site) else {
            return Err(EngineError::Laws(format!("there is no settlement {site}")));
        };
        let air = Air::of(&self.or, s);
        let all = self.described.iter().flat_map(|d| &d.worlds);
        let here = all.filter(|((of, _), _)| *of == site);
        Ok(here
            .map(|((_, id), w)| (id.clone(), w.seen(&air, self.st.now)))
            .collect())
    }

    /// What is described to this world; None while nothing is.
    pub fn described(&self) -> Option<&Described> {
        self.described.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::record::MemStore;

    fn files(t_air: &str) -> Vec<LawFile> {
        let text = format!(r#"{{"world": {{"T_air": "{t_air}"}}}}"#);
        vec![LawFile {
            name: "book".into(),
            text,
        }]
    }

    /// The hours of this weather begin at minute 36. The air has 10.0 C until `turn` and 5.0 C from then on; from `end` on nothing is known.
    struct Turns {
        turn: Instant,
        end: Option<Instant>,
        /// A row that ends where it is asked for.
        stuck: bool,
    }

    impl Turns {
        fn new(turn: Instant) -> Turns {
            Turns {
                turn,
                end: None,
                stuck: false,
            }
        }
    }

    impl WeatherOracle for Turns {
        fn at(&self, _: f64, _: f64, at: Instant) -> Option<we_sim::WeatherSample> {
            let calm = crate::config::EngineConfig::bare().bare_weather?;
            let air_c = if at < self.turn { 10.0 } else { 5.0 };
            let known = self.end.is_none_or(|end| at < end);
            known.then_some(we_sim::WeatherSample { air_c, ..calm })
        }
        fn hazard_hours(
            &self,
            _: f64,
            _: f64,
            _: Instant,
            hours: u32,
        ) -> Option<Vec<we_hazards::local::HazardHour>> {
            let hour = we_hazards::local::HazardHour::calm(10.0, 60.0);
            Some(vec![hour; hours as usize])
        }
        fn month_climate(
            &self,
            _: f64,
            _: f64,
            _: Instant,
        ) -> Option<we_hazards::local::MonthClimate> {
            Some(we_hazards::local::MonthClimate::default())
        }
        fn air_row(&self, lat: f64, lon: f64, at: Instant) -> Option<AirRow> {
            let air_c = self.at(lat, lon, at)?.air_c;
            let from = Instant::at_minute((at.minute().0 - 36).div_euclid(60) * 60 + 36);
            let until = if self.stuck {
                at
            } else {
                from + Span::hours(1)
            };
            Some(AirRow {
                air_c,
                from,
                until: Some(until),
            })
        }
    }

    /// Iron of 1 kg and 450 J/(kg K) that gives 0.2 W/K to the air, and a fuse that asks for more than the ledger holds after 500 s.
    fn iron_and_fuse() -> Vec<LawFile> {
        let text = r#"{
            "book": {
                "world": {"T_air": "400 K"},
                "words": {
                    "lead": ["W K^-1", "heat that passes per degree"],
                    "mark": ["1", "a count"],
                    "up": ["s^-1", "counts in a second"]
                },
                "kinds": {"ore": {"of": {"ore": 1}, "c_p": "450 J kg^-1 K^-1"}},
                "laws": [
                    {"id": "leaks", "on": ["a", "b"], "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]},
                    {"id": "grows", "on": ["a"], "do": [{"state": "a.mark", "by": "a.up"}]},
                    {"id": "bursts", "on": ["a"], "event": true, "outside": "for the test", "when": "a.mark>1",
                     "do": [{"energy": "1e39 J", "from": "w", "to": "a"}]}
                ]
            },
            "things": {
                "iron": {
                    "nodes": {
                        "bar": {"stuff": {"ore": "1 kg"}, "T": "373.15 K"},
                        "out": {"outside": true, "stuff": {"ore": "1e6 kg"}, "T": "250 K"}
                    },
                    "links": [{"a": "bar", "b": "out", "par": {"lead": "0.2 W K^-1"}}]
                },
                "fuse": {"nodes": {"n": {
                    "stuff": {"ore": "1 kg"}, "T": "300 K", "state": {"mark": "0"}, "par": {"up": "0.002 s^-1"}
                }}}
            }
        }"#;
        vec![LawFile {
            name: "iron.json".into(),
            text: text.into(),
        }]
    }

    fn in_street() -> BTreeMap<String, String> {
        BTreeMap::from([("out".to_string(), "street".to_string())])
    }

    /// A bare world at minute 20 of an hour, with iron and fuse described and the air turning at the next minute 36.
    fn at_twenty_past() -> Engine<MemStore> {
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 4;
        let cfg = crate::config::EngineConfig::bare();
        let seed = we_core::id::WorldSeed(311);
        let mut e = Engine::genesis(seed, &spec, cfg, MemStore::new()).unwrap();
        let past = e.now().minute().0.rem_euclid(60);
        e.advance(Span::minutes((20 - past).rem_euclid(60)))
            .unwrap();
        assert_eq!(e.now().minute().0.rem_euclid(60), 20);
        e.or.weather = Some(Arc::new(Turns::new(e.now() + Span::minutes(16))));
        e.describe(&iron_and_fuse()).unwrap();
        e
    }

    fn put(e: &mut Engine<MemStore>, id: &str, thing: &str) {
        let site = e.info.home_site;
        let out = if thing == "iron" {
            in_street()
        } else {
            BTreeMap::new()
        };
        e.place_described(site, id, thing, "street", &out).unwrap();
    }

    fn seen(e: &Engine<MemStore>, id: &str) -> LawsSeen {
        let mut all = e.laws_seen(e.info.home_site).unwrap();
        all.remove(id).unwrap()
    }

    fn temperature(s: &LawsSeen, node: &str) -> f64 {
        s.nodes[node]["T"].as_ref().unwrap().value
    }

    fn near(got: f64, want: f64) {
        assert!((got - want).abs() <= 0.01, "{got} is not {want}");
    }

    /// A copy of a law world of the home settlement that is brought to these instants one after the other.
    fn brought(e: &Engine<MemStore>, id: &str, minutes: &[i64]) -> LawWorld {
        let site = e.info.home_site;
        let air = Air::of(&e.or, e.st.sites.get(site).unwrap());
        let mut w = e.described.as_ref().unwrap().worlds[&(site, id.to_string())].clone();
        for m in minutes {
            let target = w.origin + Span::minutes(*m);
            w.bring(&air, target);
        }
        w
    }

    /// By hand: 283.15 + 90 exp(-960/2250), then 278.15 + 63.741 exp(-3600/2250).
    #[test]
    fn each_row_of_the_weather_is_told_at_its_own_instant() {
        let mut e = at_twenty_past();
        put(&mut e, "x", "iron");
        let start = seen(&e, "x");
        assert_eq!(temperature(&start, "x.bar"), 373.15);
        assert_eq!(temperature(&start, "x.out"), 10.0 + ZERO_C_K);
        e.advance(Span::minutes(16)).unwrap();
        let turn = seen(&e, "x");
        near(temperature(&turn, "x.bar"), 341.89);
        assert_eq!(temperature(&turn, "x.out"), 5.0 + ZERO_C_K);
        e.advance(Span::minutes(60)).unwrap();
        let last = seen(&e, "x");
        near(temperature(&last, "x.bar"), 291.02);
        assert_eq!((last.at, last.halted), (e.now(), None));

        // At once, or with stops before, at and after the ends of rows.
        let at_once = brought(&e, "x", &[76]);
        let sliced = brought(&e, "x", &[0, 1, 15, 16, 16, 17, 40, 75, 76]);
        assert_eq!(at_once.world.save().unwrap(), sliced.world.save().unwrap());
        assert_eq!(at_once.told_until, sliced.told_until);
        // The third row begins at the target itself and is told.
        assert_eq!(at_once.told_until, Some(e.now() + Span::hours(1)));
        // It never goes back.
        let later = brought(&e, "x", &[76, 10]);
        assert_eq!(later.now(), e.now());
        assert_eq!(later.halted, None);
    }

    #[test]
    fn unknown_weather_halts_a_thing_where_it_stands() {
        let mut e = at_twenty_past();
        let turn = e.now() + Span::minutes(16);
        put(&mut e, "x", "iron");
        put(&mut e, "alone", "fuse");
        let end = turn + Span::hours(1);
        e.or.weather = Some(Arc::new(Turns {
            end: Some(end),
            ..Turns::new(turn)
        }));
        let site = e.info.home_site;
        let halted = brought(&e, "x", &[200]);
        let why = halted.halted.clone().unwrap();
        assert_eq!((why.at, halted.now()), (end, end));
        assert!(why.why.contains("the weather at"), "{}", why.why);
        let text = halted.world.save().unwrap();
        // It stays there, also when the weather is known again.
        e.or.weather = Some(Arc::new(Turns::new(turn)));
        let air = Air::of(&e.or, e.st.sites.get(site).unwrap());
        let mut again = halted.clone();
        again.bring(&air, end + Span::hours(5));
        assert_eq!(again.halted, halted.halted);
        assert_eq!(again.world.save().unwrap(), text);
        // The iron is seen as it stood then.
        let s = again.seen(&air, end + Span::hours(5));
        near(temperature(&s, "x.bar"), 291.02);
        assert_eq!((s.at, s.unread.len()), (end, 0));

        // A row that never ends is unknown weather too, and no endless loop.
        e.or.weather = Some(Arc::new(Turns {
            stuck: true,
            ..Turns::new(turn)
        }));
        assert_eq!(brought(&e, "x", &[200]).halted.unwrap().at, turn);
        // Who has nothing outside does not ask for the weather.
        e.or.weather = None;
        assert_eq!(brought(&e, "alone", &[5]).halted, None);

        // A halted world goes through a save.
        let d = e.described.as_mut().unwrap();
        d.worlds.insert((site, "x".into()), halted);
        let key = d.key().unwrap();
        let back = Described::restore(&key, &iron_and_fuse()).unwrap();
        assert_eq!(back.worlds[&(site, "x".to_string())].halted, Some(why));
        assert_eq!(back.key().unwrap(), key);
    }

    /// The fuse asks for more than the ledger holds; the iron beside it does not notice.
    #[test]
    fn one_thing_halts_and_the_other_goes_on_as_if_alone() {
        let (mut both, mut one) = (at_twenty_past(), at_twenty_past());
        put(&mut both, "fuse", "fuse");
        put(&mut both, "x", "iron");
        put(&mut one, "x", "iron");
        let placed = both.now();
        for minutes in [5, 15, 100] {
            both.advance(Span::minutes(minutes)).unwrap();
            one.advance(Span::minutes(minutes)).unwrap();
            assert_eq!(seen(&both, "x"), seen(&one, "x"));
        }
        let (a, b) = (brought(&both, "x", &[120]), brought(&one, "x", &[120]));
        assert_eq!(a.world.save().unwrap(), b.world.save().unwrap());
        assert_eq!(a.halted, None);

        let fuse = seen(&both, "fuse");
        let halted = fuse.halted.clone().unwrap();
        assert!(halted.why.contains("ledger"), "{}", halted.why);
        let after_ms = halted.at.since(placed).0;
        assert!((499_000..=501_000).contains(&after_ms), "{after_ms}");
        assert_eq!(fuse.at, halted.at);
        near(temperature(&fuse, "fuse.n"), 300.0);
        assert!(fuse.books.unwrap().is_zero());
    }

    /// Refusals that need another weather or the end of the world; the others are in tests/described.rs.
    #[test]
    fn without_weather_or_after_the_end_nothing_is_placed() {
        let mut e = at_twenty_past();
        put(&mut e, "first", "iron");
        let site = e.info.home_site;
        let turn = e.now() + Span::minutes(16);
        let gone = Turns {
            end: Some(e.now()),
            ..Turns::new(turn)
        };
        let stuck = Turns {
            stuck: true,
            ..Turns::new(turn)
        };
        let good = e.or.weather.clone();
        let cases: [(Option<Arc<dyn WeatherOracle>>, bool, &str); 4] = [
            (None, false, "the weather at"),
            (Some(Arc::new(gone)), false, "the weather at"),
            (Some(Arc::new(stuck)), false, "the weather at"),
            (good.clone(), true, "the world has ended"),
        ];
        for (weather, ended, why) in cases {
            e.or.weather = weather;
            e.ended = ended;
            let state = |e: &Engine<MemStore>| {
                let fingerprint = e.fingerprint().unwrap();
                (fingerprint, e.record.head(), e.record.pending())
            };
            let (was, saw) = (state(&e), e.laws_seen(site).unwrap());
            match e.place_described(site, "x", "iron", "street", &in_street()) {
                Err(EngineError::Laws(m)) => assert!(m.contains(why), "{m}"),
                other => panic!("expected a refusal, got {other:?}"),
            }
            assert_eq!(state(&e), was);
            assert_eq!(e.laws_seen(site).unwrap(), saw);
        }
        e.or.weather = good;
        e.ended = false;
        put(&mut e, "x", "iron");
    }

    #[test]
    fn a_law_world_goes_through_the_key_and_back() {
        let mut e = at_twenty_past();
        let empty = serde_json::to_value(e.described().unwrap().key().unwrap()).unwrap();
        assert!(empty.get("worlds").is_none(), "{empty}");

        put(&mut e, "x", "iron");
        put(&mut e, "fuse", "fuse");
        let key = e.described().unwrap().key().unwrap();
        let bytes = to_canon_bytes(&key).unwrap();
        let read: DescribedKey = we_core::canon::from_json_bytes(&bytes).unwrap();
        assert_eq!(read, key);
        let back = Described::restore(&read, &iron_and_fuse()).unwrap();
        assert_eq!(back.worlds.len(), 2);
        assert_eq!(back.key().unwrap(), key);

        // What does not fit together is refused. The fuse comes before the iron.
        let changed: [(fn(&mut DescribedKey), &str); 5] = [
            (|k| k.worlds[1].thing = "lead".into(), "no thing lead"),
            (|k| k.worlds[1].id = "y".into(), "y.out does not stand"),
            (
                |k| *k.worlds[1].outdoors.get_mut("out").unwrap() = "field".into(),
                "x.out does not stand in field",
            ),
            (
                |k| k.worlds[1].told_until = Some(k.worlds[1].origin),
                "beyond the weather",
            ),
            (|k| k.worlds.push(k.worlds[0].clone()), "twice"),
        ];
        for (change, why) in changed {
            let mut key = key.clone();
            change(&mut key);
            let e = Described::restore(&key, &iron_and_fuse()).unwrap_err();
            assert!(e.starts_with("law world ") && e.contains(why), "{e}");
        }
    }

    #[test]
    fn a_key_with_another_hash_is_refused() {
        let old = files("288.15 K");
        let key = Described::read(EventSeq(7), &old).unwrap().key().unwrap();
        let e = Described::restore(&key, &files("300 K")).unwrap_err();
        assert!(e.starts_with("its files have the hash"), "{e}");
        let key = DescribedKey {
            book: Hash128::ZERO,
            ..key
        };
        let e = Described::restore(&key, &old).unwrap_err();
        assert!(e.starts_with("its book has the hash"), "{e}");
    }
}
