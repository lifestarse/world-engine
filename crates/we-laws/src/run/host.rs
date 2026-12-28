//! A world that is driven by a host: what the outside is like is told while the world runs.
//!
//! In an ordinary world everything of an outside node is a number of its text and never changes. In a hosted one ([`World::hosted`]) each outside
//! node stands in a room, and what lies around there is told and may change: the temperature alone ([`World::tell`]), or also stuff and
//! words ([`World::tell_around`]). A room is only a name that the host chooses; the kernel asks nothing of it. Each told number is one store of
//! the room, a fixed state that belongs to no node, so it joins no islands. Whoever reads such a number of an outside node reads that store
//! ([`Gauge::Told`], [`Gauge::OfRoom`]).
//!
//! An outside node in a room whose stuff was told has a store of its own for each of these kinds, for what a law takes from it or brings to it is
//! booked there. How much there is, only the room says.
//!
//! What is told is no flow: nothing is booked when it changes, and the heat that an outside node would hold is not known.
use super::gauge::Gauge;
use super::open::{bits, bits_of, exact, wrong};
use super::place::{Node, Places, Room};
use super::save::hex;
use super::store::{Owner, SlotId, Sort, StoreRow, Stores};
use super::world::World;
use crate::book::scope::AXES;
use crate::book::settings::PACE;
use crate::book::Book;
use crate::error::{LawsError, Result};
use crate::json::Row;
use crate::quantity::Quantity;
use crate::text::g;
use crate::thing::Thing;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The key of a hosted world in its text.
pub(super) const HOST: &str = "host";
const HOST_KEYS: [&str; 2] = ["rooms", "nodes"];
/// The keys of a room of which more than its T was told.
const ROOM_KEYS: [&str; 3] = ["T", "stuff", "words"];
/// The beginning of the names of all that is told. No node can be called so.
const ROOM: &str = "~room.";
/// The beginning of the name of the store of a told temperature; the name of the room follows.
const TOLD: &str = "~room.T/";
/// The same of an amount and of a word; the kind or the word follows, then `/` and the name of the room.
const STUFF: &str = "~room.kg.";
const WORDS: &str = "~room.w.";

/// What lies around in a room. `stuff`: kg of each kind (or its own unit), only their ratios matter. `words`: values of outside words.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Around {
    pub kelvin: f64,
    pub stuff: BTreeMap<String, Quantity>,
    pub words: BTreeMap<String, Quantity>,
}

/// The room of each outside node, by its full name.
pub(super) type Rooms = BTreeMap<String, Room>;

impl World {
    /// An empty world whose outside is told by a host. `tol` as in [`World::new`].
    pub fn hosted(book: Arc<Book>, tol: f64) -> Result<World> {
        let mut world = World::new(book, tol)?;
        world.hosted = true;
        Ok(world)
    }

    /// The temperature of the air in a room is `kelvin` from now on. A room that was never told of is known after this.
    ///
    /// The same bits as before change nothing at all. Else each island with a law that reads this value is brought to now under the old one, and
    /// then asked what it sends under the new one, as after [`World::set`]; every other island keeps the step in which it is. Nothing is booked.
    ///
    /// Refused, with the world as it was: a world that is not hosted; a temperature that is not finite or not above 0.
    pub fn tell(&mut self, room: &str, kelvin: f64) -> Result<()> {
        self.can_be_told(room)?;
        possible(room, kelvin)?;
        match told(&self.stores, room) {
            Some(slot) => self.change_told(&[(slot, kelvin)]),
            None => self.deed(|w| open_room(&mut w.stores, room, kelvin).map(drop)),
        }
    }

    /// What lies around in a room is this from now on: its temperature, how much there is of each kind, and the values of words. For the rest it is
    /// as with [`World::tell`], which changes the temperature alone: only the islands with a law that reads a changed value come to now, and nothing
    /// is booked.
    ///
    /// In a room of which stuff was told, the stuff that the text gives to an outside node does not count. A room of which none was told has that of the
    /// text; so who wants to say that there is nothing tells a kind with 0. A word that is not told keeps the value of the text.
    ///
    /// **Which kinds and words a room has is fixed when it is first told**, also by [`World::tell`]: laws are bound to them.
    ///
    /// Refused, with the world as it was: what [`World::tell`] refuses; other kinds or words than at first; an unknown kind or word; another unit;
    /// a number that is not finite; less than nothing of a kind. Of the words also those that say where something is or how fast it moves, or
    /// that a carrier reads, for these are read from the text elsewhere; and another pace of time than 1.
    pub fn tell_around(&mut self, room: &str, around: &Around) -> Result<()> {
        self.can_be_told(room)?;
        possible(room, around.kelvin)?;
        let all = self.numbers(around).map_err(|e| e.at(&named(room)))?;
        let Some(t) = told(&self.stores, room) else {
            return self.deed(|w| {
                open_room(&mut w.stores, room, around.kelvin)?;
                for (start, what, x) in all {
                    open_told(&mut w.stores, name_of(start, what, room), x)?;
                }
                Ok(())
            });
        };
        let mut slots = vec![(t, around.kelvin)];
        for (start, what, x) in &all {
            let slot = self.stores.find(&name_of(start, what, room));
            slots.extend(slot.map(|slot| (slot, *x)));
        }
        // One is its T.
        let known = all_told(&self.stores).filter(|(_, of, _)| *of == room);
        if slots.len() != all.len() + 1 || known.count() != slots.len() {
            let why = "other kinds or words are told of it than at first; that set cannot change";
            return Err(LawsError::why(why).at(&named(room)));
        }
        self.change_told(&slots)
    }

    fn can_be_told(&self, room: &str) -> Result<()> {
        if self.hosted {
            return Ok(());
        }
        let why = "nobody can tell this world what its outside is like; it is not hosted";
        Err(LawsError::why(why).at(&named(room)))
    }

    /// The stuff and the words, each with the beginning of the name of its store, in the units of the book.
    fn numbers<'a>(&self, around: &'a Around) -> Result<Vec<(&'static str, &'a str, f64)>> {
        let book = &self.book;
        let mut out = Vec::new();
        for (id, q) in &around.stuff {
            let Some(kind) = book.kinds.get(id) else {
                let why = format!("unknown kind {id}; describe it first");
                return Err(LawsError::why(why));
            };
            let x = q.in_unit(&book.units, &kind.dim)?;
            enough(id, x)?;
            // -0 is 0.
            out.push((STUFF, id.as_str(), x + 0.0));
        }
        for (word, q) in &around.words {
            let x = q.in_unit(&book.units, &book.settings.word(word)?.dim)?;
            tellable(book, word, x)?;
            out.push((WORDS, word.as_str(), x));
        }
        Ok(out)
    }

    /// Gives stores of rooms these values from now on.
    fn change_told(&mut self, all: &[(SlotId, f64)]) -> Result<()> {
        let is_new = |(s, x): &&(SlotId, f64)| self.stores.value(*s).to_bits() != x.to_bits();
        let news: BTreeMap<SlotId, f64> = all.iter().filter(is_new).copied().collect();
        if news.is_empty() {
            return Ok(());
        }
        let readers = self.readers(&news);
        self.deed(|w| {
            for island in w.homes(&readers)? {
                w.bring(island)?;
            }
            for (slot, x) in &news {
                w.stores.set_state(*slot, *x)?;
            }
            for island in w.homes(&readers)? {
                w.ask_senders(island)?;
            }
            Ok(())
        })
    }

    /// Puts a thing into a hosted world, as [`World::place`] does in an ordinary one. `rooms` gives for each outside node of the thing, by its name
    /// in the thing, the room in which it stands. That room must have been told.
    ///
    /// A T that the text gives to an outside node does not count here, nor does its stuff if stuff was told of the room, nor a word that was told
    /// ([`World::tell_around`]). All its other numbers are those of its text, and what a law reads of the world (`w.`, such as gravity, or a
    /// `T_air` that it names itself) is that of the book.
    ///
    /// Refused, with the world as it was: a world that is not hosted; an outside node without a room; a room for a node that is not outside or not
    /// there; a room that was not told yet; a node inside that can hold heat and has no T, for the `T_air` of the book would be a guess; a law that
    /// would read the heat of an outside node; and whatever [`World::place`] refuses.
    pub fn place_in(
        &mut self,
        id: &str,
        thing: &Thing,
        rooms: &BTreeMap<String, String>,
    ) -> Result<()> {
        if !self.hosted {
            let why = "this world is not hosted, so it has no rooms; use place";
            return Err(LawsError::why(why).at(&format!("thing {id}")));
        }
        let rooms = self.rooms_of(id, thing, rooms)?;
        let with_told = self.with_told(id, thing, &rooms);
        self.put(id, with_told.as_ref().unwrap_or(thing), Some(&rooms))
    }

    /// The thing with the told stuff of the rooms in its outside nodes. None: no stuff was told of any of them.
    fn with_told(&self, id: &str, thing: &Thing, rooms: &Rooms) -> Option<Thing> {
        let start = format!("{id}.");
        let mut out: Option<Thing> = None;
        for (node, room) in rooms {
            let mut stuff = BTreeMap::new();
            for (what, of, slot) in all_told(&self.stores) {
                if let (Telling::Kind(kind), true) = (what, of == room.name) {
                    stuff.insert(kind.to_string(), self.stores.value(slot));
                }
            }
            let Some(name) = node.strip_prefix(start.as_str()) else {
                continue;
            };
            if stuff.is_empty() {
                continue;
            }
            let made = out.get_or_insert_with(|| thing.clone());
            if let Some(row) = made.nodes.get_mut(name) {
                row.stuff = stuff;
            }
        }
        out
    }

    /// The room of each outside node of a thing that is to be placed.
    fn rooms_of(&self, id: &str, thing: &Thing, rooms: &BTreeMap<String, String>) -> Result<Rooms> {
        for node in rooms.keys() {
            let at = format!("{id}.{node}");
            match thing.nodes.get(node) {
                None => return Err(LawsError::why("has a room, but is no node").at(&at)),
                Some(n) if !n.outside => {
                    return Err(LawsError::why("has a room, but is not outside").at(&at));
                }
                Some(_) => {}
            }
        }
        let mut out = Rooms::new();
        for (node, _) in thing.nodes.iter().filter(|(_, n)| n.outside) {
            let at = format!("{id}.{node}");
            let Some(name) = rooms.get(node) else {
                let why = "is outside, and nobody says in which room it stands";
                return Err(LawsError::why(why).at(&at));
            };
            let Some(t) = told(&self.stores, name) else {
                let why = format!("stands in {}, whose T was not told yet", named(name));
                return Err(LawsError::why(why).at(&at));
            };
            let name = name.clone();
            out.insert(at, Room { name, t });
        }
        Ok(out)
    }

    /// The first nodes of the islands with a law that reads one of these stores.
    fn readers(&self, slots: &BTreeMap<SlotId, f64>) -> BTreeSet<String> {
        let laws = self.binding.laws.iter();
        let laws = laws.filter(|law| slots.keys().any(|slot| law.reads.contains(slot)));
        laws.filter_map(|law| law.nodes.first().cloned()).collect()
    }
}

/// How a room is called in a message.
fn named(room: &str) -> String {
    format!("the room \"{room}\"")
}

fn possible(room: &str, kelvin: f64) -> Result<()> {
    if kelvin.is_finite() && kelvin > 0.0 {
        return Ok(());
    }
    let why = format!("a T of {kelvin} K cannot be; it must be finite and above 0");
    Err(LawsError::why(why).at(&named(room)))
}

/// An amount of a kind that can be.
fn enough(kind: &str, x: f64) -> Result<()> {
    if x.is_finite() && x >= 0.0 {
        return Ok(());
    }
    let why = format!(
        "{} of {kind} cannot be; it must be finite and not below 0",
        g(x, 6)
    );
    Err(LawsError::why(why))
}

/// May this word be told, and with this value? The paths of signals and the pushes read their words from the text of a node, not from the room; a
/// told one would not be seen there.
fn tellable(book: &Book, word: &str, x: f64) -> Result<()> {
    if !x.is_finite() {
        return Err(LawsError::why(format!("{word}: {x} is no finite number")));
    }
    if word.contains('/') {
        return Err(LawsError::why(format!(
            "{word} has a / in its name, so no law can read it"
        )));
    }
    if word == PACE && x != 1.0 {
        return Err(LawsError::not_yet(format!("{PACE} other than 1")));
    }
    let mut motions = book.settings.motions.iter();
    let moves = motions.any(|(place, m)| place == word || m.speed == word);
    let mut heard = book.carriers.values().flat_map(|c| c.reads.keys());
    let heard = heard.any(|name| name.split_once('.').is_some_and(|(_, w)| w == word));
    if moves || heard || AXES.contains(&word) {
        let what = "telling a word that says where something is, how fast it moves, or what a carrier meets";
        return Err(LawsError::not_yet(format!("{what} ({word})")));
    }
    Ok(())
}

/// What the store of a room tells.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Telling<'a> {
    T,
    Kind(&'a str),
    Word(&'a str),
}

/// What a store with this name tells, and the room.
fn telling(name: &str) -> Option<(Telling<'_>, &str)> {
    if let Some(room) = name.strip_prefix(TOLD) {
        return Some((Telling::T, room));
    }
    if let Some((kind, room)) = name.strip_prefix(STUFF).and_then(|x| x.split_once('/')) {
        return Some((Telling::Kind(kind), room));
    }
    let (word, room) = name.strip_prefix(WORDS)?.split_once('/')?;
    Some((Telling::Word(word), room))
}

/// All that is told: what, of which room, and its store. By name of the store.
pub(super) fn all_told(stores: &Stores) -> impl Iterator<Item = (Telling<'_>, &str, SlotId)> + '_ {
    stores.starting(ROOM).filter_map(|(name, slot)| {
        let (what, room) = telling(name)?;
        Some((what, room, slot))
    })
}

/// The name of the store of a kind or a word of a room.
fn name_of(start: &str, what: &str, room: &str) -> String {
    format!("{start}{what}/{room}")
}

/// By kind the stores in which stands what lies around an outside node. None: no stuff was told of its room, or it has none; then its own stuff counts.
pub(super) fn told_stuff(stores: &Stores, node: &Node) -> Option<BTreeMap<String, SlotId>> {
    let room = node.room.as_ref()?;
    // It has a store of its own for every told kind ([`World::place_in`], [`fits`]).
    let told = node.stuff.keys().filter_map(|kind| {
        let slot = stores.find(&name_of(STUFF, kind, &room.name))?;
        Some((kind.clone(), slot))
    });
    let told: BTreeMap<String, SlotId> = told.collect();
    (!told.is_empty()).then_some(told)
}

/// The store of a word that was told of the room of an outside node.
pub(super) fn told_word(stores: &Stores, node: &Node, word: &str) -> Option<SlotId> {
    let room = node.room.as_ref()?;
    stores.find(&name_of(WORDS, word, &room.name))
}

/// The store of the temperature that was told of a room.
fn told(stores: &Stores, room: &str) -> Option<SlotId> {
    stores.find(&format!("{TOLD}{room}"))
}

/// Makes the store of a room that nobody told of before.
fn open_room(stores: &mut Stores, room: &str, kelvin: f64) -> Result<SlotId> {
    open_told(stores, format!("{TOLD}{room}"), kelvin)
}

fn open_told(stores: &mut Stores, name: String, x: f64) -> Result<SlotId> {
    let row = StoreRow {
        name,
        sort: Sort::State,
        owner: Owner::Room,
        scale: 1.0,
        lo: None,
        hi: None,
        fixed: true,
    };
    stores.open(row, x)
}

/// What stands under [`HOST`]: each room with its told T, also one in which nothing stands, and for each outside node the name of its room.
///
/// A room of which only the T was told is that number. Any other is an object with `T`, `stuff` and `words`; of the last two one that is empty is left out.
pub(super) fn to_json(world: &World) -> Value {
    let mut all: BTreeMap<&str, (Value, Map<String, Value>, Map<String, Value>)> = BTreeMap::new();
    for (what, room, slot) in all_told(&world.stores) {
        let x = Value::String(hex(world.stores.value(slot)));
        let (t, stuff, words) = all.entry(room).or_default();
        match what {
            Telling::T => *t = x,
            Telling::Kind(kind) => {
                stuff.insert(kind.to_string(), x);
            }
            Telling::Word(word) => {
                words.insert(word.to_string(), x);
            }
        }
    }
    let mut rooms = Map::new();
    for (room, (t, stuff, words)) in all {
        let mut row = Map::new();
        for (key, part) in [("stuff", stuff), ("words", words)] {
            if !part.is_empty() {
                row.insert(key.to_string(), Value::Object(part));
            }
        }
        let row = if row.is_empty() {
            t
        } else {
            row.insert("T".to_string(), t);
            Value::Object(row)
        };
        rooms.insert(room.to_string(), row);
    }
    let mut nodes = Map::new();
    for (name, node) in &world.places.nodes {
        if let Some(room) = &node.room {
            nodes.insert(name.clone(), Value::String(room.name.clone()));
        }
    }
    json!({"rooms": rooms, "nodes": nodes})
}

/// Makes the stores of the rooms again and gives the room of each node. Whether these are the outside nodes only [`fits`] can say. `kinds` and
/// `words` are those whose units stand in the save and were compared with the book.
pub(super) fn read(
    v: &Value,
    book: &Book,
    (kinds, words): (&BTreeSet<&str>, &BTreeSet<String>),
    stores: &mut Stores,
) -> Result<Rooms> {
    let row = exact(HOST, v, &HOST_KEYS)?;
    for (room, v) in row.pairs("rooms")? {
        if v.is_object() {
            let at = named(room);
            let row = Row::new(&at, v, &ROOM_KEYS)?;
            let kelvin = bits(&row, "T")?;
            possible(room, kelvin)?;
            open_room(stores, room, kelvin)?;
            for (kind, x) in told_numbers(&row, "stuff")? {
                if !kinds.contains(kind) {
                    return wrong(format!("{at} has the kind {kind}, whose unit is not told"));
                }
                enough(kind, x).map_err(|e| e.at(&at))?;
                open_told(stores, name_of(STUFF, kind, room), x)?;
            }
            for (word, x) in told_numbers(&row, "words")? {
                if !words.contains(word) {
                    return wrong(format!("{at} has the word {word}, whose unit is not told"));
                }
                tellable(book, word, x).map_err(|e| e.at(&at))?;
                open_told(stores, name_of(WORDS, word, room), x)?;
            }
            if !(row.has("stuff") || row.has("words")) {
                return wrong(format!("{at} has only a T; then it must be that number"));
            }
            continue;
        }
        let Some(kelvin) = bits_of(v) else {
            return wrong(format!(
                "{} has no T; it must be the 16 hex digits of a finite number",
                named(room)
            ));
        };
        possible(room, kelvin)?;
        open_room(stores, room, kelvin)?;
    }
    let mut out = Rooms::new();
    for (node, v) in row.pairs("nodes")? {
        let Some(name) = v.as_str() else {
            return wrong(format!("the room of {node} must be a text"));
        };
        let Some(t) = told(stores, name) else {
            return wrong(format!(
                "{node} stands in {}, which is not listed",
                named(name)
            ));
        };
        let name = name.to_string();
        out.insert(node.to_string(), Room { name, t });
    }
    Ok(out)
}

/// The numbers under a key of a room, which is left out if there are none.
fn told_numbers<'a>(row: &Row<'a>, key: &str) -> Result<Vec<(&'a str, f64)>> {
    let mut out = Vec::new();
    for (name, v) in row.pairs(key)? {
        let Some(x) = bits_of(v) else {
            let why = format!("{name} must be the 16 hex digits of a finite number");
            return Err(row.fault(why));
        };
        out.push((name, x));
    }
    if row.has(key) && out.is_empty() {
        return Err(row.fault(format!("{key} is empty; then it must not be there")));
    }
    Ok(out)
}

/// In a hosted world every outside node has a room, and nobody else. It has a store for each kind that was told of the room.
pub(super) fn fits(rooms: &Rooms, places: &Places, stores: &Stores) -> Result<()> {
    let mut kinds: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (what, room, _) in all_told(stores) {
        if let Telling::Kind(kind) = what {
            kinds.entry(room).or_default().push(kind);
        }
    }
    for (name, room) in rooms {
        let told = kinds.get(room.name.as_str()).into_iter().flatten();
        let has = |kind: &str| {
            places
                .nodes
                .get(name)
                .is_none_or(|n| n.stuff.contains_key(kind))
        };
        if let Some(kind) = told.copied().find(|kind| !has(kind)) {
            return wrong(format!(
                "{name} has no store for {kind}, which was told of {}",
                named(&room.name)
            ));
        }
    }
    for name in rooms.keys() {
        match places.nodes.get(name) {
            None => return wrong(format!("{name} has a room, but is no node")),
            Some(n) if !n.outside => {
                return wrong(format!("{name} has a room, but is not outside"));
            }
            Some(_) => {}
        }
    }
    let mut outside = places.nodes.values().filter(|n| n.outside);
    match outside.find(|n| n.room.is_none()) {
        Some(n) => wrong(format!("{} is outside, but has no room", n.name)),
        None => Ok(()),
    }
}

impl Room {
    /// The temperature that is told here.
    pub(super) fn gauge(&self) -> Gauge {
        Gauge::Told(self.t)
    }
}
