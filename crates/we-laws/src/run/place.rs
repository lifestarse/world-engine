//! Nodes, links and references (`add`, `add_node`, `add_link`, `stuff`, `store`, `notice`, `state`, `temp` of
//! kernel.py).
use super::store::{SlotId, Stores};
use super::Ms;
use crate::book::Book;
use crate::error::Result;
use crate::thing::Thing;
use std::collections::BTreeMap;

/// Where the stepping of a node stands. All nodes of an island have the same.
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

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// `thing.node`.
    pub name: String,
    pub outside: bool,
    /// By kind. A kind that a law can bring here has a store too, with nothing in it.
    pub stuff: BTreeMap<String, SlotId>,
    pub heat: SlotId,
    pub energy: BTreeMap<String, SlotId>,
    pub state: BTreeMap<String, SlotId>,
    /// Values in the unit of the word.
    pub par: BTreeMap<String, f64>,
    /// Full names (`thing.node`) where the reference names a node of the same thing.
    pub refs: BTreeMap<String, String>,
    pub born_ms: Ms,
    /// Age at `born_ms`, s.
    pub age_s: f64,
    /// Mass when it was placed, kg: what counts as little hangs on it (`tot`).
    pub mass0: f64,
    /// Heat capacity when it was placed, J/K: below 1e-9 of it a node is empty (`c0`).
    pub capacity0: f64,
    pub pace: Pace,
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
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    pub nodes: BTreeMap<String, Node>,
    pub links: BTreeMap<String, Link>,
}

impl Places {
    /// Puts a thing into the world under the name `id` (which may differ from `thing.id`). Stores: each kind of
    /// `stuff` (lower limit 0), the heat of all stuff at the temperature of the node or else `T_air`
    /// (sum of amount x (h + c_p x (T - T0)), summed by name of the kind, scale 1), each energy (scale max(1, |x|/1000), lower
    /// limit 0; none for a field), each state (scale, min, max of its row).
    ///
    /// Refused, and then nothing has changed: a name that is there already, or that could not be the name of a thing; a link or an end
    /// `other.node` to a node that is not there; a state on a link whose ends are all outside; more than the ledger holds. A node
    /// with the speed of a motion as a state is `not_yet("motion (x.n.<speed>)")` in this part.
    pub fn add(
        &mut self,
        book: &Book,
        stores: &mut Stores,
        id: &str,
        thing: &Thing,
        now: Ms,
    ) -> Result<()> {
        let _ = (book, stores, id, thing, now);
        todo!("task places")
    }

    /// The store of a kind in a node, made with nothing in it if it is not there (`stuff`).
    pub fn stuff(
        &mut self,
        book: &Book,
        stores: &mut Stores,
        node: &str,
        kind: &str,
    ) -> Result<SlotId> {
        let _ = (book, stores, node, kind);
        todo!("task places")
    }

    /// The store of a field (such as height) in a node, made with nothing in it if it is not there (`store`).
    pub fn field(
        &mut self,
        book: &Book,
        stores: &mut Stores,
        node: &str,
        field: &str,
    ) -> Result<SlotId> {
        let _ = (book, stores, node, field);
        todo!("task places")
    }

    /// The temperature of a node, K. None: it holds nothing that has a heat capacity (at most 1e-9 of what it had, `temp`).
    /// The same formula as [`super::gauge::Gauge::Temperature`].
    pub fn temperature(&self, book: &Book, stores: &Stores, node: &str) -> Option<f64> {
        let _ = (book, stores, node);
        todo!("task places")
    }

    /// The links at a node, sorted by name (`links_of`).
    pub fn links_of<'a>(&'a self, node: &'a str) -> impl Iterator<Item = &'a Link> + 'a {
        self.links
            .values()
            .filter(move |l| l.a == node || l.b == node || l.c.as_deref() == Some(node))
    }
}

/// What counts as little of a kind (`notice`): what the kind says; else for kg kinds 1e-4 of the mass of the node, for
/// others 1e-3 of the amount or of 1; and if there is something, at most 1e-3 of it, so that a trace among tons is no
/// crumb.
pub fn notice(kind: &crate::book::Kind, amount: f64, mass0: f64) -> f64 {
    let _ = (kind, amount, mass0);
    todo!("task places")
}
