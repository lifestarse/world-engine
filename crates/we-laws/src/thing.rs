//! Described things: nodes and links, as they are placed (`add`, `add_node`, `add_link`, `state`, `word` of kernel.py).
use crate::book::Book;
use crate::error::Result;
use serde_json::Value;
use std::collections::BTreeMap;

/// Most nodes of one thing (design.md, section 6).
pub const MAX_NODES: usize = 200;

/// A plain number that is not kept.
#[derive(Clone, Debug, PartialEq)]
pub struct StateRow {
    pub value: f64,
    /// The change that matters for the length of a step; 0.001.
    pub scale: f64,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

/// All values are in the units of the book.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeRow {
    pub stuff: BTreeMap<String, f64>,
    /// Named stores, J.
    pub energy: BTreeMap<String, f64>,
    pub state: BTreeMap<String, StateRow>,
    pub par: BTreeMap<String, f64>,
    /// A node of this thing, a node elsewhere (`thing.node`), or a text that names nobody here.
    pub refs: BTreeMap<String, String>,
    /// So large that nothing changes it.
    pub outside: bool,
    /// K; None: the `T_air` of the world.
    pub temperature: Option<f64>,
    /// Seconds at the start.
    pub age: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkRow {
    /// Nodes of this thing, or `thing.node`.
    pub a: String,
    pub b: String,
    pub c: Option<String>,
    pub par: BTreeMap<String, f64>,
    pub state: BTreeMap<String, StateRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thing {
    pub id: String,
    pub nodes: BTreeMap<String, NodeRow>,
    pub links: Vec<LinkRow>,
}

impl Thing {
    /// Reads one thing. Keys: thing: nodes links; node: stuff energy state par ref outside T age; link: a b c par state; a state that is an object:
    /// value scale min max about. Messages start with `thing <id>`, `node <id>.<node>` or `link <id>#<n>` (from 0) for unknown keys and with
    /// `<id>.<node>` or `<id>#<n>` for all others.
    ///
    /// Not in this build: `count` (`count (groups)`), `in` (`in (rooms)`), the word `time_rate` other than 1.
    ///
    /// Refused:
    /// * no node; more than [`MAX_NODES`]; a name with a dot, `#`, `~`, `/`, `>`, `@` or a blank;
    /// * `unknown kind x; describe it first`; `5 kg has unit kg, needs coin` for stuff in a wrong unit; `less than nothing of x`;
    ///   more than the ledger holds ([`crate::book::Grain::most`]): `x: 1e+30 is more than the ledger can hold (2.48e+27)`, for energies and for the
    ///   heat of all stuff too;
    /// * a word that the book does not explain ([`crate::book::Settings::word`]), or in another unit: `x is kg, the book says m (meaning)`; an energy whose word is not in J and is no field;
    ///   one word twice in a node (as par and state, say);
    /// * `x is a store, not a state` (a kind, or a word that the kernel works out);
    /// * a state in the unit of a kind that is not counted in kg, without `"about": true`: `x counts something that is kept; describe a kind and put it
    ///   under stuff, or say "about": true if it only speaks of them`;
    /// * a state outside its own min and max, a scale not above 0; a negative T or age; no T where the world has no `T_air`;
    /// * a node that has the speed of a motion both as state and as number, or whose place is outside while it moves;
    /// * `link to unknown node x` (an end with a dot is let through here: only a world can tell); a link without `b`; one node at both ends; a reference called
    ///   `says` or `from`.
    pub fn read(book: &Book, id: &str, v: &Value) -> Result<Thing> {
        todo!("task thing: {} {id} {v}", book.kinds.len())
    }
}
