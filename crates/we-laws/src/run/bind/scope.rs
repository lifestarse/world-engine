//! What the names in a law stand for at one place (`World.read`, `World.refer`, the calls in `World.tr` of kernel.py).
//! The table of names is that of [`crate::book::scope::LawScope`]; the units come out the same.
use super::super::gauge::Gauge;
use super::super::place::Places;
use super::super::store::Stores;
use super::Site;
use crate::book::{Book, Law, Reaction};
use crate::error::Result;
use crate::expr::{Named, Node, Scope};
use crate::formula::{FormulaId, Signature};
use crate::unit::Units;
use std::collections::BTreeMap;

/// A store that must be made before a law can be bound.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Want {
    Kind { node: String, kind: String },
    Field { node: String, field: String },
}

/// The gauges of a binding. The same word of the same node is the same gauge.
#[derive(Clone, Debug, Default)]
pub struct Gauges {
    pub list: Vec<Gauge>,
    /// By `<node or link> <word>`.
    named: BTreeMap<String, u32>,
}

impl Gauges {
    /// The number of the gauge called `name`; it is made if it is not there.
    pub fn number(&mut self, name: &str, make: impl FnOnce() -> Gauge) -> Result<u32> {
        let _ = (name, make);
        todo!("task bind")
    }
}

/// The names of one law at one place.
///
/// * Everything kept in an outside node, every `par` and every constant is an `Op::Const`. The rest is `Op::Slot(n)`,
///   n a number of [`Gauges`].
/// * A word that the place does not have is put into `lacks` with the letter it was asked with, and the name is an error;
///   the builder sees `lacks` and lets the law sleep. An error with empty `lacks` and `wants` is a real refusal.
/// * `a.T` and `a.C` of an outside node without heat capacity: `T` is lacking.
/// * `a.kg.<kind>` that the node does not hold is 0; a tag nobody there has is 0.
/// * `l.far` needs x, y and z of both ends; they may be states or numbers.
/// * `sum(x)`, `most(x)`, `least(x)` go over the links at `a` in the order of their names; `b` is the other end (a or b of the
///   link, not c), `l` the link. A neighbour that lacks a word of `x` is left out, and its words are not lacking. No neighbour: `sum`
///   is 0; `most` and `least` give the second input, or lack `<call>: no neighbour has <x>`.
/// * `same` and `known` are settled here: references do not change in this build. A reference that names no node here is unknown.
/// * `a.gets.<carrier>.<felt>` is `not_yet("gets (signals that arrive)")` in this part.
pub struct PlaceScope<'a> {
    pub book: &'a Book,
    pub places: &'a Places,
    pub stores: &'a Stores,
    pub law: &'a Law,
    pub reaction: Option<&'a Reaction>,
    pub site: &'a Site,
    /// The node of each letter of `on` (but `r`), references followed.
    pub letters: BTreeMap<String, String>,
    pub gauges: &'a mut Gauges,
    /// Lets already worked out, in order.
    pub lets: Vec<(String, Named)>,
    pub lacks: Vec<String>,
    pub wants: Vec<Want>,
}

impl PlaceScope<'_> {
    /// Finds the node of every letter that is a reference (first lines of `build`), then works out the lets. A
    /// reference to a node that is not here is lacking.
    pub fn prepare(&mut self) -> Result<()> {
        todo!("task bind")
    }
}

impl Scope for PlaceScope<'_> {
    fn name(&mut self, name: &str) -> Result<Named> {
        let _ = name;
        todo!("task bind")
    }
    fn call(&mut self, name: &str, plain: &[Node]) -> Result<Option<Named>> {
        let _ = (name, plain);
        todo!("task bind")
    }
    fn formula(&self, id: &str) -> Option<(FormulaId, &Signature)> {
        self.book.library.find(id).map(|(i, f)| (i, &f.signature))
    }
    fn units(&self) -> &Units {
        &self.book.units
    }
    fn may_jump(&self) -> bool {
        self.law.timing != crate::book::Timing::Running
    }
}
