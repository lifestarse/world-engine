//! A world that is driven by a host: what the outside is like is told while the world runs.
//!
//! In an ordinary world everything of an outside node is a number of its text and never changes. In a hosted one ([`World::hosted`]) each outside
//! node stands in a room, and the temperature of the air there is told ([`World::tell`]) and may change. A room is only a name that the host
//! chooses; the kernel asks nothing of it. The told value is one store for each room, a fixed state that belongs to no node, so it joins no
//! islands. Whoever reads the temperature of an outside node reads that store ([`Gauge::Told`]).
//!
//! What is told is no flow: nothing is booked when it changes, and the heat that an outside node would hold is not known.
use super::gauge::Gauge;
use super::open::{bits_of, exact, wrong};
use super::place::{Places, Room};
use super::save::hex;
use super::store::{Owner, SlotId, Sort, StoreRow, Stores};
use super::world::World;
use crate::book::Book;
use crate::error::{LawsError, Result};
use crate::thing::Thing;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The key of a hosted world in its text.
pub(super) const HOST: &str = "host";
const HOST_KEYS: [&str; 2] = ["rooms", "nodes"];
/// The beginning of the name of the store of a told temperature; the name of the room follows. No node can be called so.
const TOLD: &str = "~room.T/";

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
        if !self.hosted {
            let why = "nobody can tell this world what its outside is like; it is not hosted";
            return Err(LawsError::why(why).at(&named(room)));
        }
        possible(room, kelvin)?;
        let Some(slot) = told(&self.stores, room) else {
            return self.deed(|w| open_room(&mut w.stores, room, kelvin).map(drop));
        };
        if self.stores.value(slot).to_bits() == kelvin.to_bits() {
            return Ok(());
        }
        let readers = self.readers(slot);
        self.deed(|w| {
            for island in w.homes(&readers)? {
                w.bring(island)?;
            }
            w.stores.set_state(slot, kelvin)?;
            for island in w.homes(&readers)? {
                w.ask_senders(island)?;
            }
            Ok(())
        })
    }

    /// Puts a thing into a hosted world, as [`World::place`] does in an ordinary one. `rooms` gives for each outside node of the thing, by its name
    /// in the thing, the room in which it stands. That room must have been told.
    ///
    /// **Of all numbers of the place only the temperature of the air is told in this build.** The stuff of an outside node and its other
    /// numbers are those of its text, and what a law reads of the world (`w.`, such as gravity, or a `T_air` that it names itself) is that of the
    /// book. A T that the text gives to an outside node does not count here.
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
        self.put(id, thing, Some(&rooms))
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

    /// The first nodes of the islands with a law that reads this store.
    fn readers(&self, slot: SlotId) -> BTreeSet<String> {
        let laws = self.binding.laws.iter();
        let laws = laws.filter(|law| law.reads.contains(&slot));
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

/// The store of the temperature that was told of a room.
fn told(stores: &Stores, room: &str) -> Option<SlotId> {
    stores.find(&format!("{TOLD}{room}"))
}

/// Makes the store of a room that nobody told of before.
fn open_room(stores: &mut Stores, room: &str, kelvin: f64) -> Result<SlotId> {
    let row = StoreRow {
        name: format!("{TOLD}{room}"),
        sort: Sort::State,
        owner: Owner::Room,
        scale: 1.0,
        lo: None,
        hi: None,
        fixed: true,
    };
    stores.open(row, kelvin)
}

/// What stands under [`HOST`]: each room with its told T, also one in which nothing stands, and for each outside node the name of its room.
pub(super) fn to_json(world: &World) -> Value {
    let mut rooms = Map::new();
    for (slot, row) in world.stores.by_name() {
        if let Some(room) = row.name.strip_prefix(TOLD) {
            let t = hex(world.stores.value(slot));
            rooms.insert(room.to_string(), Value::String(t));
        }
    }
    let mut nodes = Map::new();
    for (name, node) in &world.places.nodes {
        if let Some(room) = &node.room {
            nodes.insert(name.clone(), Value::String(room.name.clone()));
        }
    }
    json!({"rooms": rooms, "nodes": nodes})
}

/// Makes the stores of the rooms again and gives the room of each node. Whether these are the outside nodes only [`fits`] can say.
pub(super) fn read(v: &Value, stores: &mut Stores) -> Result<Rooms> {
    let row = exact(HOST, v, &HOST_KEYS)?;
    for (room, v) in row.pairs("rooms")? {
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

/// In a hosted world every outside node has a room, and nobody else.
pub(super) fn fits(rooms: &Rooms, places: &Places) -> Result<()> {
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
