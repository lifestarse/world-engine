//! Nodes, links and references (`add`, `add_node`, `add_link`, `stuff`, `store`, `notice`, `state`, `temp` of
//! kernel.py).
//!
//! [`Places`] notes what it replaces ([`super::kept`]), and it keeps three lists beside the nodes, so that nobody has to walk over all of them:
//! which links are at a node, who names it, and who hears a carrier. Every write goes through its methods, which keep the lists right.
use super::host::Rooms;
use super::kept::{Kept, Undo};
use super::motion;
use super::step::DAY_MS;
use super::store::{Owner, SlotId, Sort, StoreRow, Stores};
use super::{Ms, T0};
use crate::book::{Book, Grain, Kind};
use crate::error::{LawsError, Result};
use crate::thing::{good_name, warmth, LinkRow, NodeRow, StateRow, Thing, LEAST_CAPACITY};
use std::collections::BTreeMap;

/// The length that the first step of a new node or island tries, ms.
pub(super) const FIRST_STEP_MS: Ms = 1024;
/// The end of the name of the store that holds the heat of a node; under it heat is given too. No state may have it.
pub(super) const HEAT: &str = "H";

/// Where the stepping of a node stands ([`Places::paces`]). All nodes of an island have the same.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Pace {
    /// The end of the last step that was taken.
    pub at_ms: Ms,
    /// The length that the next step tries first; 1024 at the start.
    pub step_ms: Ms,
    /// The day (of 86,400,000 ms) to which `steps` belongs.
    pub day: i64,
    /// Steps tried in that day, for the budget.
    pub steps: u32,
}

/// Where an outside node of a hosted world stands ([`super::host`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    /// The name that the host gave it.
    pub name: String,
    /// The store of the temperature that is told of it.
    pub t: SlotId,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// `thing.node`.
    pub name: String,
    pub outside: bool,
    /// Every outside node of a hosted world has one, and nobody else.
    pub room: Option<Room>,
    /// By kind. A kind that a law can bring here has a store too, with nothing in it.
    pub stuff: BTreeMap<String, SlotId>,
    pub heat: SlotId,
    pub energy: BTreeMap<String, SlotId>,
    pub state: BTreeMap<String, SlotId>,
    /// Values in the unit of the word.
    pub par: BTreeMap<String, f64>,
    /// What it hears: by carrier, then by name of what is felt, a state `<node>.gets.<carrier>.<felt>`. Made when a law reads one of
    /// them here; only an arrival changes them ([`super::signal`]).
    pub gets: BTreeMap<String, BTreeMap<String, SlotId>>,
    /// Full names (`thing.node`) where the reference names a node of the same thing.
    pub refs: BTreeMap<String, String>,
    pub born_ms: Ms,
    /// Age at `born_ms`, s.
    pub age_s: f64,
    /// Mass when it was placed, kg: what counts as little hangs on it (`tot`).
    pub mass0: f64,
    /// Heat capacity when it was placed, J/K: below 1e-9 of it a node is empty (`c0`).
    pub capacity0: f64,
}

impl Node {
    /// Each name under a reference, with the name of this node.
    fn named_by_it(&self) -> Vec<(String, String)> {
        let whom = self.refs.values();
        whom.map(|w| (w.clone(), self.name.clone())).collect()
    }
    /// Each carrier that it hears, with the name of this node.
    fn heard_by_it(&self) -> Vec<(String, String)> {
        let carriers = self.gets.keys();
        carriers.map(|c| (c.clone(), self.name.clone())).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// `thing#0`.
    pub name: String,
    /// Full names of nodes.
    pub a: String,
    pub b: String,
    pub c: Option<String>,
    pub par: BTreeMap<String, f64>,
    pub state: BTreeMap<String, SlotId>,
    pub born_ms: Ms,
}

impl Link {
    /// The node at the end `a`, `b` or `c`.
    pub fn end(&self, letter: &str) -> Option<&str> {
        match letter {
            "a" => Some(&self.a),
            "b" => Some(&self.b),
            "c" => self.c.as_deref(),
            _ => None,
        }
    }

    /// Each end, with the name of this link.
    fn at_its_ends(&self) -> Vec<(String, String)> {
        let ends = ["a", "b", "c"].into_iter().filter_map(|l| self.end(l));
        ends.map(|n| (n.to_string(), self.name.clone())).collect()
    }
}

/// Pairs of names. Sorted, so all with the same first name stand together, in the order of the second.
type Pairs = Kept<(String, String), ()>;

/// The nodes and links of a world. Read the maps as you like, but write only through the methods.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    pub nodes: Kept<String, Node>,
    pub links: Kept<String, Link>,
    /// One for each node, also for an outside one, where it stays as it is.
    pub paces: Kept<String, Pace>,
    /// A node and a link at it.
    at: Pairs,
    /// A name and a node that has it under a reference, also if nothing with that name is there.
    named: Pairs,
    /// A carrier and a node that hears it.
    hear: Pairs,
}

impl Undo for Places {
    /// Nodes, links, paces and the three lists.
    type Mark = [usize; 6];
    fn mark(&self) -> [usize; 6] {
        [
            self.nodes.mark(),
            self.links.mark(),
            self.paces.mark(),
            self.at.mark(),
            self.named.mark(),
            self.hear.mark(),
        ]
    }
    fn back(&mut self, [nodes, links, paces, at, named, hear]: [usize; 6]) {
        self.nodes.back(nodes);
        self.links.back(links);
        self.paces.back(paces);
        self.at.back(at);
        self.named.back(named);
        self.hear.back(hear);
    }
    fn settle(&mut self) {
        self.nodes.settle();
        self.links.settle();
        self.paces.settle();
        self.at.settle();
        self.named.settle();
        self.hear.settle();
    }
    fn is_settled(&self) -> bool {
        self.nodes.is_settled()
            && self.links.is_settled()
            && self.paces.is_settled()
            && self.at.is_settled()
            && self.named.is_settled()
            && self.hear.is_settled()
    }
}

impl Places {
    /// Puts a thing into the world under the name `id` (which may differ from `thing.id`). Stores: each kind of
    /// `stuff` (lower limit 0), the heat of all stuff at the temperature of the node or else `T_air`
    /// (sum of amount x (h + c_p x (T - T0)), summed by name of the kind, scale 1), each energy (scale max(1, |x|/1000), lower
    /// limit 0; none for a field), each state (scale, min, max of its row).
    ///
    /// Where a reference or an end names a node of the thing itself, also as `thing.id` and a node, the node placed now is meant.
    ///
    /// Refused, and then nothing has changed: a name that is there already, or that could not be the name of a thing; a link or an end
    /// `other.node` to a node that is not there; a link with one node at both ends; a state called `H`, the name of the heat; a state
    /// on a link whose ends are all outside; more than the ledger holds; a T that nothing in the node can have (`warmth`).
    ///
    /// A node with the speed of a motion as a state can move: its place is a state too (`movable`, lines 369-373), taken from the numbers of
    /// the node or else 0. Refused: such a node without its inertia or with one that is not above 0; a node without mass that has a speed
    /// other than 0 where the mass is the inertia (at speed 0 it may stand there empty); an outside node with a speed other than 0; such a node
    /// whose place has a min or max.
    pub fn add(
        &mut self,
        book: &Book,
        stores: &mut Stores,
        id: &str,
        thing: &Thing,
        now: Ms,
    ) -> Result<()> {
        self.add_in(book, stores, id, thing, now, None)
    }

    /// [`Places::add`], in a hosted world with the rooms of the outside nodes. There an outside node stands at the T of its room, whatever its text says,
    /// and a node inside that can hold heat must give a T.
    pub(super) fn add_in(
        &mut self,
        book: &Book,
        stores: &mut Stores,
        id: &str,
        thing: &Thing,
        now: Ms,
        rooms: Option<&Rooms>,
    ) -> Result<()> {
        let at = format!("thing {id}");
        good_name(id).map_err(|e| e.at(&at))?;
        let prefix = format!("{id}.");
        let next = self.nodes.range(prefix.clone()..).next();
        if next.is_some_and(|(name, _)| name.starts_with(&prefix)) {
            return Err(LawsError::why("is there already; choose another name").at(&at));
        }

        let before = (self.mark(), stores.mark());
        let done = self.put_thing(book, stores, id, thing, now, rooms);
        if done.is_err() {
            self.back(before.0);
            stores.back(before.1);
        }
        done
    }

    /// All nodes of a thing and then its links. On an error some may be there already.
    fn put_thing(
        &mut self,
        book: &Book,
        stores: &mut Stores,
        id: &str,
        thing: &Thing,
        now: Ms,
        rooms: Option<&Rooms>,
    ) -> Result<()> {
        let pace = Pace {
            at_ms: now,
            step_ms: FIRST_STEP_MS,
            day: now.div_euclid(DAY_MS),
            steps: 0,
        };
        for (name, row) in &thing.nodes {
            let full = format!("{id}.{name}");
            let mut node = new_node(book, stores, &full, row, now, rooms)?;
            for (word, whom) in &row.refs {
                let whom = own(id, thing, whom).unwrap_or_else(|| whom.clone());
                node.refs.insert(word.clone(), whom);
            }
            self.put_node(node, pace);
        }
        for (i, row) in thing.links.iter().enumerate() {
            let name = format!("{id}#{i}");
            let end = |x: &str| {
                let full = own(id, thing, x).unwrap_or_else(|| x.to_string());
                match self.nodes.get(&full) {
                    Some(node) => Ok((full, node.outside)),
                    None => Err(LawsError::why(format!("link to unknown node {x}")).at(&name)),
                }
            };
            let ends = Ends {
                a: end(&row.a)?,
                b: end(&row.b)?,
                c: row.c.as_deref().map(end).transpose()?,
            };
            let link = new_link(stores, &name, row, ends, now)?;
            self.put_link(link);
        }
        Ok(())
    }

    /// Puts a node in, in the place of one with the same name.
    pub fn put_node(&mut self, node: Node, pace: Pace) {
        let was = self.nodes.get(&node.name);
        let was = was.map(|n| (n.named_by_it(), n.heard_by_it()));
        let (named, heard) = was.unwrap_or_default();
        relist(&mut self.named, &named, node.named_by_it());
        relist(&mut self.hear, &heard, node.heard_by_it());
        self.paces.insert(node.name.clone(), pace);
        self.nodes.insert(node.name.clone(), node);
    }

    /// Puts a link in, in the place of one with the same name.
    pub fn put_link(&mut self, link: Link) {
        let was = self.links.get(&link.name).map(Link::at_its_ends);
        relist(&mut self.at, &was.unwrap_or_default(), link.at_its_ends());
        self.links.insert(link.name.clone(), link);
    }

    /// Says where the stepping of a node stands. A node that is not there is an error.
    pub fn set_pace(&mut self, node: &str, pace: Pace) -> Result<()> {
        let done = self.paces.change(&node.to_string(), |p| *p = pace);
        done.ok_or_else(|| no_node(node))
    }

    /// The store of a kind in a node, made with nothing in it if it is not there (`stuff`).
    pub fn stuff(
        &mut self,
        book: &Book,
        stores: &mut Stores,
        node: &str,
        kind: &str,
    ) -> Result<SlotId> {
        let n = self.node(node)?;
        if let Some(s) = n.stuff.get(kind) {
            return Ok(*s);
        }
        let row = kind_row(node, n.outside, known(book, node, kind)?, 0.0, n.mass0);
        let s = stores.open(row, 0.0)?;
        self.change_node(node, |n| {
            n.stuff.insert(kind.to_string(), s);
        })?;
        Ok(s)
    }

    /// The store of a field (such as height) in a node, made with nothing in it if it is not there (`store`).
    pub fn field(
        &mut self,
        book: &Book,
        stores: &mut Stores,
        node: &str,
        field: &str,
    ) -> Result<SlotId> {
        let n = self.node(node)?;
        if let Some(s) = n.energy.get(field) {
            return Ok(*s);
        }
        if !book.settings.fields.contains(field) {
            let why = format!("\"{field}\" is not among the \"fields\" of the book");
            return Err(LawsError::why(why).at(node));
        }
        let s = stores.open(energy_row(book, node, n.outside, field, 0.0), 0.0)?;
        self.change_node(node, |n| {
            n.energy.insert(field.to_string(), s);
        })?;
        Ok(s)
    }

    /// Makes a node hear a carrier: one state for each value that is felt, 0 at first (line 495 of kernel.py). A node that hears it already stays as
    /// it is. An outside node hears nothing, because nothing changes it.
    pub fn ear(
        &mut self,
        book: &Book,
        stores: &mut Stores,
        node: &str,
        carrier: &str,
    ) -> Result<()> {
        let Some(c) = book.carriers.get(carrier) else {
            return Err(LawsError::why(format!("unknown carrier {carrier}")).at(node));
        };
        let n = self.node(node)?;
        if n.outside {
            let why = format!("is outside; nothing changes it, so it cannot hear {carrier}");
            return Err(LawsError::why(why).at(node));
        }
        if n.gets.contains_key(carrier) {
            return Ok(());
        }
        let mut words = BTreeMap::new();
        for (felt, _, _) in &c.feel {
            let row = StoreRow {
                name: format!("{node}.gets.{carrier}.{felt}"),
                sort: Sort::State,
                owner: Owner::Node(node.to_string()),
                scale: 1.0,
                lo: None,
                hi: None,
                fixed: false,
            };
            words.insert(felt.clone(), stores.open(row, 0.0)?);
        }
        self.change_node(node, |n| {
            n.gets.insert(carrier.to_string(), words);
        })?;
        let pair = (carrier.to_string(), node.to_string());
        self.hear.insert_new(pair, ());
        Ok(())
    }

    /// Makes a node deaf for a carrier. Its stores stay and are found again by [`Places::ear`]. Who does not hear it stays as he is.
    pub fn deafen(&mut self, node: &str, carrier: &str) -> Result<()> {
        if !self.node(node)?.gets.contains_key(carrier) {
            return Ok(());
        }
        self.change_node(node, |n| {
            n.gets.remove(carrier);
        })?;
        self.hear.remove(&(carrier.to_string(), node.to_string()));
        Ok(())
    }

    fn node(&self, node: &str) -> Result<&Node> {
        self.nodes.get(node).ok_or_else(|| no_node(node))
    }

    /// Changes a node, but not what it names or hears: for that the lists must change too.
    fn change_node(&mut self, node: &str, how: impl FnOnce(&mut Node)) -> Result<()> {
        let done = self.nodes.change(&node.to_string(), how);
        done.ok_or_else(|| no_node(node))
    }

    /// The temperature of a node, K. None: it holds nothing that has a heat capacity (at most 1e-9 of what it had, `temp`).
    /// The same formula as [`super::gauge::Gauge::Temperature`]; what was told, if the node stands in a room.
    pub fn temperature(&self, book: &Book, stores: &Stores, node: &str) -> Option<f64> {
        let n = self.nodes.get(node)?;
        if let Some(room) = &n.room {
            return Some(stores.value(room.t));
        }
        let (mut capacity, mut content) = (0.0, 0.0);
        for (kind, s) in &n.stuff {
            let (k, x) = (book.kinds.get(kind)?, stores.value(*s));
            capacity += x.max(0.0) * k.c_p;
            content += x * k.h;
        }
        let heat = stores.value(n.heat) - content;
        (capacity > 1e-9 * n.capacity0 + LEAST_CAPACITY).then(|| T0 + heat / capacity)
    }

    /// The links at a node, sorted by name (`links_of`).
    pub fn links_of<'a>(&'a self, node: &'a str) -> impl Iterator<Item = &'a Link> + 'a {
        seconds(&self.at, node).filter_map(move |link| self.links.get(link))
    }

    /// The nodes that have this name under a reference, sorted by name. Nothing with the name need be there.
    pub fn naming<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        seconds(&self.named, name).filter_map(move |node| self.nodes.get(node))
    }

    /// The nodes that hear a carrier, sorted by name.
    pub fn hearers<'a>(&'a self, carrier: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        seconds(&self.hear, carrier).filter_map(move |node| self.nodes.get(node))
    }
}

/// The second names of all pairs with this first one, sorted.
fn seconds<'a>(pairs: &'a Pairs, first: &'a str) -> impl Iterator<Item = &'a String> + 'a {
    let from = pairs.range((first.to_string(), String::new())..);
    let its = from.take_while(move |((one, _), ())| one == first);
    its.map(|((_, second), ())| second)
}

/// Takes the pairs that were out and puts those in that are.
fn relist(pairs: &mut Pairs, was: &[(String, String)], is: Vec<(String, String)>) {
    for pair in was.iter().filter(|p| !is.contains(p)) {
        pairs.remove(pair);
    }
    for pair in is {
        pairs.insert_new(pair, ());
    }
}

fn no_node(node: &str) -> LawsError {
    LawsError::why(format!("there is no node {node}"))
}

/// What counts as little of a kind (`notice`): what the kind says; else for kg kinds 1e-4 of the mass of the node, for
/// others 1e-3 of the amount or of 1; and if there is something, at most 1e-3 of it, so that a trace among tons is no
/// crumb.
pub fn notice(kind: &Kind, amount: f64, mass0: f64) -> f64 {
    if let Some(x) = kind.notice {
        return x;
    }
    let little = match kind.grain {
        Grain::Mass => 1e-4 * mass0.max(1e-9),
        Grain::Fine => 1e-3 * amount.max(1.0),
    };
    if amount > 0.0 {
        little.min(1e-3 * amount)
    } else {
        little
    }
}

/// The full name of a node of the thing that is being placed as `id`. None: the name means no node of it.
fn own(id: &str, thing: &Thing, name: &str) -> Option<String> {
    let node = match name.split_once('.') {
        None => name,
        Some((of, node)) if of == thing.id => node,
        Some(_) => return None,
    };
    let known = thing.nodes.contains_key(node);
    known.then(|| format!("{id}.{node}"))
}

fn known<'a>(book: &'a Book, at: &str, kind: &str) -> Result<&'a Kind> {
    book.kinds
        .get(kind)
        .ok_or_else(|| LawsError::why(format!("unknown kind {kind}; describe it first")).at(at))
}

/// A node without its references. `rooms`: see [`Places::add_in`].
fn new_node(
    book: &Book,
    stores: &mut Stores,
    name: &str,
    row: &NodeRow,
    now: Ms,
    rooms: Option<&Rooms>,
) -> Result<Node> {
    if row.state.contains_key(HEAT) {
        return Err(LawsError::why(format!("{HEAT} is a store, not a state")).at(name));
    }
    let mut mass0 = 0.0;
    for (kind, amount) in &row.stuff {
        mass0 += amount * known(book, name, kind)?.kg;
    }
    let mut stuff = BTreeMap::new();
    let mut held = Vec::new();
    // From what the ledger holds, not from what was written: so the two fit each other.
    let mut capacity0 = 0.0;
    for (kind, amount) in &row.stuff {
        let k = known(book, name, kind)?;
        let s = stores.open(kind_row(name, row.outside, k, *amount, mass0), *amount)?;
        let x = stores.value(s);
        capacity0 += x * k.c_p;
        held.push((k, x));
        stuff.insert(kind.clone(), s);
    }
    let warm = capacity0 > LEAST_CAPACITY;
    let room = rooms.and_then(|r| r.get(name));
    let given = match room {
        // What holds nothing has no use for it here; a law reads it from the room.
        Some(room) => warm.then(|| stores.value(room.t)),
        None if rooms.is_some() && warm && row.temperature.is_none() => {
            let why = "give it a T; in a hosted world the T_air of the book would be a guess";
            return Err(LawsError::why(why).at(name));
        }
        None => row.temperature,
    };
    let t = warmth(book, name, given, capacity0)?;
    let mut heat = 0.0;
    for (k, x) in held {
        heat += x * (k.h + k.c_p * (t - T0));
    }
    let heat = stores.open(
        StoreRow {
            name: format!("{name}.{HEAT}"),
            sort: Sort::Energy,
            owner: Owner::Node(name.to_string()),
            scale: 1.0,
            lo: None,
            hi: None,
            fixed: row.outside,
        },
        heat,
    )?;
    let mut energy = BTreeMap::new();
    for (word, x) in &row.energy {
        let s = stores.open(energy_row(book, name, row.outside, word, *x), *x)?;
        energy.insert(word.clone(), s);
    }
    let mut state = BTreeMap::new();
    for (word, x) in &row.state {
        state.insert(word.clone(), open_state(stores, name, name, word, x)?);
    }
    let mut node = Node {
        name: name.to_string(),
        outside: row.outside,
        room: room.cloned(),
        stuff,
        heat,
        energy,
        state,
        par: row.par.clone(),
        gets: BTreeMap::new(),
        refs: BTreeMap::new(),
        born_ms: now,
        age_s: row.age,
        mass0,
        capacity0,
    };
    movable(book, stores, &mut node)?;
    Ok(node)
}

/// What has a speed has a place that can change (`movable`). A change of a place in m counts from 1 m on, of any other from 0.01.
fn movable(book: &Book, stores: &mut Stores, node: &mut Node) -> Result<()> {
    let metre = book.units.parse("m")?;
    for (place, m) in &book.settings.motions {
        let moves = !node.outside && node.state.contains_key(&m.speed);
        if !moves || node.state.contains_key(place) {
            continue;
        }
        let long = book.settings.word(place)?.dim == metre;
        let row = StateRow {
            value: node.par.remove(place).unwrap_or(0.0),
            scale: if long { 1.0 } else { 0.01 },
            min: None,
            max: None,
        };
        let slot = open_state(stores, &node.name, &node.name, place, &row)?;
        node.state.insert(place.clone(), slot);
    }
    motion::check(book, stores, node)?;
    motion::no_empty_flight(book, stores, node)
}

/// The ends of a link: the full name of each node, and whether it is outside.
struct Ends {
    a: (String, bool),
    b: (String, bool),
    c: Option<(String, bool)>,
}

fn new_link(stores: &mut Stores, name: &str, row: &LinkRow, ends: Ends, now: Ms) -> Result<Link> {
    let Ends { a, b, c } = ends;
    if a.0 == b.0 {
        return Err(LawsError::why(format!("has {} at both ends", a.0)).at(name));
    }
    let inside = [Some(&a), Some(&b), c.as_ref()]
        .into_iter()
        .flatten()
        .find(|end| !end.1);
    let mut state = BTreeMap::new();
    for (word, x) in &row.state {
        let Some((owner, _)) = inside else {
            let why = format!(
                "has the state {word}, but all its ends are outside, where nothing changes"
            );
            return Err(LawsError::why(why).at(name));
        };
        state.insert(word.clone(), open_state(stores, name, owner, word, x)?);
    }
    Ok(Link {
        name: name.to_string(),
        a: a.0,
        b: b.0,
        c: c.map(|end| end.0),
        par: row.par.clone(),
        state,
        born_ms: now,
    })
}

/// The state `word` of the node or link `of`, stepped with the node `owner`.
fn open_state(
    stores: &mut Stores,
    of: &str,
    owner: &str,
    word: &str,
    x: &StateRow,
) -> Result<SlotId> {
    let row = StoreRow {
        name: format!("{of}.{word}"),
        sort: Sort::State,
        owner: Owner::Node(owner.to_string()),
        scale: x.scale,
        lo: x.min,
        hi: x.max,
        fixed: false,
    };
    stores.open(row, x.value)
}

fn kind_row(node: &str, outside: bool, kind: &Kind, amount: f64, mass0: f64) -> StoreRow {
    StoreRow {
        name: format!("{node}.kg.{}", kind.id),
        sort: Sort::Kind(kind.grain),
        owner: Owner::Node(node.to_string()),
        scale: notice(kind, amount, mass0),
        lo: Some(0.0),
        hi: None,
        fixed: outside,
    }
}

fn energy_row(book: &Book, node: &str, outside: bool, word: &str, amount: f64) -> StoreRow {
    let field = book.settings.fields.contains(word);
    StoreRow {
        name: format!("{node}.E.{word}"),
        sort: Sort::Energy,
        owner: Owner::Node(node.to_string()),
        scale: (amount.abs() * 1e-3).max(1.0),
        lo: (!field).then_some(0.0),
        hi: None,
        fixed: outside,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, Sources};
    use serde_json::json;

    fn book(world: serde_json::Value) -> Book {
        let text = json!({
            "world": world,
            "kinds": {
                "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
                "k2": {"of": {"e": 1}, "h": "-5 J kg^-1"}
            }
        });
        let mut s = Sources::default();
        s.add("book", &text.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.book.is_some(), "{:?}", c.first_fault());
        c.book.unwrap()
    }

    /// The heat and the temperature of a node with this stuff, placed alone.
    fn placed(book: &Book, stuff: &[(&str, f64)], t: Option<f64>) -> Result<(f64, Option<f64>)> {
        let node = NodeRow {
            stuff: stuff.iter().map(|(k, x)| (k.to_string(), *x)).collect(),
            temperature: t,
            outside: true,
            ..NodeRow::default()
        };
        let thing = Thing {
            id: "x".to_string(),
            nodes: BTreeMap::from([("n".to_string(), node)]),
            links: Vec::new(),
        };
        let (mut places, mut stores) = (Places::default(), Stores::default());
        let done = places.add(book, &mut stores, "x", &thing, 0);
        if done.is_err() {
            assert_eq!((&places, stores.len()), (&Places::default(), 0));
        }
        done?;
        let heat = stores.value(places.nodes["x.n"].heat);
        Ok((heat, places.temperature(book, &stores, "x.n")))
    }

    #[test]
    fn a_thing_that_is_refused_for_its_last_link_leaves_no_trace_in_the_lists() {
        let b = book(json!({"T_air": "300 K"}));
        let node = |whom: &str| NodeRow {
            stuff: BTreeMap::from([("k1".to_string(), 1.0)]),
            refs: BTreeMap::from([("lord".to_string(), whom.to_string())]),
            ..NodeRow::default()
        };
        let link = |to: &str| LinkRow {
            a: "n".to_string(),
            b: to.to_string(),
            c: None,
            par: BTreeMap::new(),
            state: BTreeMap::new(),
        };
        let mut thing = Thing {
            id: "x".to_string(),
            nodes: BTreeMap::from([("n".to_string(), node("y.n")), ("o".to_string(), node("n"))]),
            links: vec![link("o")],
        };
        let (mut places, mut stores) = (Places::default(), Stores::default());
        places.add(&b, &mut stores, "x", &thing, 0).unwrap();
        let names =
            |all: Vec<&Node>| -> Vec<String> { all.into_iter().map(|n| n.name.clone()).collect() };
        // Nobody with this name is there yet.
        assert_eq!(names(places.naming("y.n").collect()), ["x.n"]);
        assert_eq!(names(places.naming("x.n").collect()), ["x.o"]);

        let before = (places.clone(), stores.clone());
        let marks = (places.mark(), stores.mark());
        thing.links = vec![link("o"), link("x.o"), link("z.n")];
        let e = places.add(&b, &mut stores, "y", &thing, 0).unwrap_err();
        assert_eq!(e.to_string(), "y#2: link to unknown node z.n");
        assert!((&places, &stores) == (&before.0, &before.1));
        assert_eq!((places.mark(), stores.mark()), marks);

        thing.links.pop();
        // It was written as x, so x.o would be its own node here.
        thing.id = "y".to_string();
        places.add(&b, &mut stores, "y", &thing, 0).unwrap();
        let of =
            |node: &str| -> Vec<String> { places.links_of(node).map(|l| l.name.clone()).collect() };
        assert_eq!(
            (of("x.o"), of("y.n")),
            (
                vec!["x#0".to_string(), "y#1".to_string()],
                vec!["y#0".to_string(), "y#1".to_string()]
            )
        );
        assert_eq!(names(places.naming("y.n").collect()), ["x.n", "y.n", "y.o"]);
        assert!(places.set_pace("z.n", places.paces["x.n"]).is_err());
    }

    #[test]
    fn a_t_that_nothing_can_have_is_refused() {
        let b = book(json!({"T_air": "300 K"}));
        let nothing: [&[(&str, f64)]; 3] = [&[], &[("k2", 2.0)], &[("k1", 0.0)]];
        for stuff in nothing {
            let e = placed(&b, stuff, Some(290.0)).unwrap_err();
            assert_eq!(
                e.to_string(),
                "x.n: has a T, but holds nothing that can have a temperature; give it stuff with c_p"
            );
            assert_eq!(placed(&b, stuff, None).unwrap().1, None);
        }
        let (_, t) = placed(&b, &[("k1", 1.0), ("k2", 2.0)], Some(290.0)).unwrap();
        assert!((t.unwrap() - 290.0).abs() < 1e-9);
    }

    #[test]
    fn only_what_can_have_a_temperature_needs_the_air_of_the_world() {
        let b = book(json!({}));
        assert_eq!(placed(&b, &[], None), Ok((0.0, None)));
        assert_eq!(placed(&b, &[("k2", 2.0)], None), Ok((-10.0, None)));
        assert_eq!(
            placed(&b, &[("k1", 1.0)], None).unwrap_err().to_string(),
            "x.n: give it a T; the world has no T_air"
        );
    }
}
