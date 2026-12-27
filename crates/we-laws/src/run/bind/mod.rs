//! Which law acts where (`bind`, `build`, `places`, `missing`, `order` of kernel.py).
//!
//! A binding is built whole, from the rows and the places alone, and does not change while the world runs. Only putting a
//! new thing in makes a new one. (To build only what a change touched comes with branch 2.)

pub mod build;
pub mod islands;
pub mod scope;

use super::gauge::{Gauge, Warmth};
use super::place::Places;
use super::store::{SlotId, Stores};
use super::Ms;
use crate::book::{Book, Grain};
use crate::error::Result;
use crate::expr::code::Code;
use std::collections::BTreeSet;

/// One comparison of a condition.
#[derive(Clone, Debug, PartialEq)]
pub struct Leaf {
    /// Left side minus right side.
    pub margin: Code,
    /// |left| + |right|: the ramp of a running row is 1e-3 of it wide.
    pub size: Code,
    /// `<` and `<=`: true where the margin is below 0.
    pub below: bool,
    /// `<` and `>`: on the threshold itself it is false, and a running row rises over a ramp. `<=` and `>=` switch.
    pub strict: bool,
    /// Has a ramp: strict, in the `when` of a running row, and it reads a store (one that reads only time has none).
    pub ramp: bool,
}

/// A condition over the leaves of its law. A leaf that cannot be worked out is false, and a value outside a range is told
/// as a gap; the other leaves count all the same.
#[derive(Clone, Debug, PartialEq)]
pub enum Gate {
    /// No condition, or one that is settled at this place (`same`, `known`).
    Fixed(bool),
    Leaf(usize),
    And(Vec<Gate>),
    Or(Vec<Gate>),
}

/// One of the kinds in a turn.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub slot: SlotId,
    /// Units per unit of turnover; negative: used up.
    pub n: f64,
    pub grain: Grain,
    /// kg of one unit.
    pub kg: f64,
}

/// What a flow does with its amount. The parts to come add pushes (force, payer, taker, against whom), motion and, in
/// branch 2, counted kinds.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// The same number of grains leaves one store and enters the other (`two`). A negative amount flows back.
    Pair {
        from: SlotId,
        to: SlotId,
        grain: Grain,
    },
    /// A reaction. Without `reverse` a negative amount stops the row: `would run its reaction backwards`.
    Turn {
        parts: Vec<Part>,
        reverse: bool,
    },
    State {
        slot: SlotId,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    /// Per second in a running row, else the whole amount.
    pub rate: Code,
    /// The row fades when the giver is nearly empty, and crumbs go with the last gulp. True for every pair but the parts of
    /// a move by tag, and for a turn. (Energy always fades, but leaves no crumbs: see [`super::step::eval`].)
    pub fade: bool,
    pub what: What,
}

/// Energy that leaves or enters heat, for the second law and the end at 0 K.
#[derive(Clone, Debug, PartialEq)]
pub struct HeatPass {
    /// Place in [`Bound::flows`].
    pub flow: usize,
    /// The temperature of the giver and of the taker, if that end is the heat of a node.
    pub from: Option<Code>,
    pub to: Option<Code>,
    /// Not held to the second law: the row says `makes_work`, or the energy goes to a carrier.
    pub free: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Pulse {
    Running,
    /// Once each time its condition becomes true.
    Event,
    /// At `first_ms`, then every `every_ms`, if its condition holds then.
    Dated {
        every_ms: Ms,
        first_ms: Ms,
    },
}

/// Where a law acts. Names of nodes and of the link.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site {
    pub a: String,
    pub b: Option<String>,
    pub c: Option<String>,
    pub link: Option<String>,
    pub reaction: Option<String>,
}

impl Site {
    /// `<law>@a>b>c/link:reaction`, with only the ends that are in `on` of the law: the key of the prototype.
    pub fn key(&self, law: &crate::book::Law) -> String {
        let _ = law;
        todo!("task bind")
    }
}

/// A law at a place where it has every word it needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Bound {
    pub key: String,
    pub law: String,
    pub site: Site,
    pub pulse: Pulse,
    pub leaves: Vec<Leaf>,
    pub when: Gate,
    /// The conditions of every `if` that a rate or a let used by one contains, for each neighbour of a `sum` too; a change of one
    /// is looked for like a change of `when`. Those inside formulas of the library are not in it.
    pub ifs: Vec<Gate>,
    pub flows: Vec<Flow>,
    pub heat: Vec<HeatPass>,
    /// What a turn that cannot run backwards uses up (not outside, running rows only): without it the row rests.
    pub eats: Vec<SlotId>,
    /// The givers and takers near whose end the row fades: kinds, and stores of energy that have a lower limit.
    pub stock: BTreeSet<SlotId>,
    /// All stores that rates, conditions, ifs, temperatures, `eats` and (running rows) energies in `stock` read.
    pub reads: BTreeSet<SlotId>,
    /// Does anything in it read a clock?
    pub reads_time: bool,
    /// The longest step it allows: 1/16 of a cycle that a rate reads, 1/2 of one that only a condition reads.
    pub longest_ms: Option<Ms>,
    /// Nodes that must be stepped together with it (none of them outside).
    pub nodes: BTreeSet<String>,
}

/// A law that does not act at a place where its letters fit.
#[derive(Clone, Debug, PartialEq)]
pub struct Asleep {
    pub law: String,
    pub site: Site,
    /// Every word it lacks here, as it stands in the law (`missing`), sorted. For a reaction also the kinds it would use up.
    pub lacks: Vec<String>,
    /// Another reason: `<other law> takes its place`, `everything it touches is outside`.
    pub because: Option<String>,
}

/// What is stepped together. Nobody else reads or changes its stores.
#[derive(Clone, Debug, PartialEq)]
pub struct Island {
    /// Sorted; the first gives the island its name.
    pub nodes: Vec<String>,
    /// Places in [`Binding::laws`], in the order of their keys.
    pub laws: Vec<usize>,
    /// Every store that can change here, by name of the store. The numbers of a step stand in this order.
    pub slots: Vec<SlotId>,
    /// Places in `slots` of what running rows change, in the order in which the equations are solved
    /// ([`islands::order`]).
    pub moving: Vec<usize>,
    /// One for each node with something that holds heat.
    pub warmth: Vec<Warmth>,
    /// The least [`Bound::longest_ms`].
    pub longest_ms: Option<Ms>,
}

/// Where a store stands: number of the island, place in its `slots`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Seat {
    pub island: usize,
    pub place: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Binding {
    pub gauges: Vec<Gauge>,
    /// Sorted by key.
    pub laws: Vec<Bound>,
    /// Sorted by law and site.
    pub asleep: Vec<Asleep>,
    /// Sorted by name. Every node that is not outside is in one.
    pub islands: Vec<Island>,
    /// By [`SlotId`]; None for fixed stores.
    pub seats: Vec<Option<Seat>>,
}

impl Binding {
    /// Binds every law at every place where its letters fit.
    ///
    /// Rounds: a law that can bring a kind to a node, or that reads a field, needs a store there. The builder tells what is
    /// wanted; the stores are made with nothing in them and all is built again, until a round wants nothing (more
    /// than 60 rounds is an error). At last `instead_of`, doubled ways, islands.
    ///
    /// Refused:
    /// * two laws that move the same thing between the same two nodes by the same `path`:
    ///   `<law> and <law> both move heat between x.n and x.o by the path "p"; one of them must go` (what: `heat` or the kind or tag);
    /// * everything that [`build::law`] refuses.
    pub fn make(book: &Book, places: &mut Places, stores: &mut Stores) -> Result<Binding> {
        let _ = (book, places, stores);
        todo!("task bind")
    }
}
