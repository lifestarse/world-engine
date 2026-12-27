//! The front door of a running world (`add`, `run`, `take`, `sync`, `look`, `give`, `get`, `wakes`, `whynot` of
//! kernel.py).
use super::bind::Binding;
use super::books::{AccountRow, Totals};
use super::place::Places;
use super::step::{Ahead, Memory};
use super::store::Stores;
use super::Ms;
use crate::book::Book;
use crate::error::Result;
use crate::quantity::Quantity;
use crate::thing::Thing;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Something the kernel cannot do right, told by a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GapNote {
    /// The key of the law at its place, or the name of an island (its first node).
    pub at: String,
    /// What sort of gap: `range <formula>.<input>`, `math`, `backwards`, `uphill`, `not done`, `stuck`, `budget`. Without
    /// numbers, so that a gap that comes again with another value is the same one.
    pub sort: String,
    pub text: String,
}

/// A gap as the world keeps it: told once for each `at` and `sort`, with its first text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GapRow {
    pub first_ms: Ms,
    pub note: GapNote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub at_ms: Ms,
    pub key: String,
    pub law: String,
    /// The node of the letter `a`.
    pub node: String,
    /// False: due, but not done; a gap says why.
    pub done: bool,
}

/// What a thing sets going (`wakes`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wakes {
    /// Laws that have every word they need at one of its nodes.
    pub laws: BTreeSet<String>,
    /// Events among them that would happen at once. Dated rows are not in it.
    pub at_once: BTreeSet<String>,
}

/// The answer to: why does this law do nothing here?
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// It has every word. `now`: its condition holds at this instant. `text` is the condition as it is written, empty without one.
    Acts {
        key: String,
        now: bool,
        text: String,
    },
    Sleeps {
        key: String,
        lacks: Vec<String>,
        because: Option<String>,
    },
}

/// A world of placed things under one book. To clone it is cheap enough for a look.
#[derive(Clone, Debug)]
pub struct World {
    pub(super) book: Arc<Book>,
    pub(super) tol: f64,
    pub(super) now_ms: Ms,
    pub(super) places: Places,
    pub(super) stores: Stores,
    pub(super) binding: Arc<Binding>,
    /// By place in [`Binding::laws`].
    pub(super) memory: Vec<Memory>,
    /// The sum of all that was placed; [`World::books`] compares with it.
    pub(super) placed: Totals,
    /// By `at` and `sort`.
    pub(super) gaps: BTreeMap<(String, String), GapRow>,
    pub(super) events: Vec<Event>,
    pub(super) book_changed: bool,
    /// Finished steps that wait, by end and then by number of the island. Never saved, never compared.
    pub(super) ahead: BTreeMap<(Ms, usize), Ahead>,
    pub(super) steps: u64,
    pub(super) calls: u64,
}

impl World {
    /// The tolerance of an ordinary run.
    pub const TOLERANCE: f64 = 0.1;

    /// An empty world. `tol` must be above 0 and at most 1.
    pub fn new(book: Arc<Book>, tol: f64) -> Result<World> {
        let _ = (book, tol);
        todo!("task world")
    }

    /// Puts a thing into the world now, under the name `id`. Everything in it is booked as placed. All islands are first brought to this
    /// instant; then all laws are bound anew. Events that wait keep what they remember, by key. On an error the world is as it was before.
    pub fn place(&mut self, id: &str, thing: &Thing) -> Result<()> {
        let _ = (id, thing);
        todo!("task world")
    }

    /// Runs to the instant `until` (never backwards; at most [`super::MAX_MS`]). Steps are taken in the order of their ends, at equal ends in the order of
    /// islands. A step that would pass `until` waits, so slicing changes no bit (`run`). On an error the world stands where the last good step left it.
    pub fn run_to(&mut self, until: Ms) -> Result<()> {
        let _ = until;
        todo!("task world")
    }

    /// A copy brought exactly to `at` (now or later). This world does not change, not even its look-ahead or its count of steps (`look`).
    pub fn look(&self, at: Ms) -> Result<World> {
        let _ = at;
        todo!("task world")
    }

    /// What `thing.node` has under a word at this instant: `T`, `m`, `heat`, `age`, `kg.<kind>`, a state, a store, a number. None: it has no value now
    /// (the temperature of something empty). An unknown node or word is an error that names what there is (`get`). If the island stands
    /// before this instant, a look answers.
    pub fn get(&self, node: &str, word: &str) -> Result<Option<Quantity>> {
        let _ = (node, word);
        todo!("task world")
    }

    /// All words of a node that change: `T`, kinds, stores, states, in this order, each group by name.
    pub fn words(&self, node: &str) -> Result<Vec<String>> {
        let _ = node;
        todo!("task world")
    }

    /// Gives something from outside, or takes it (negative): joules to `H` (the heat) or a store, or an amount of a kind, which brings
    /// its heat at the temperature of the node, else of `T_air`. Booked on `~out.E.given/hand` and `~out.M.given/hand/<kind>` (`give`). The island is
    /// first brought exactly to now and its look-ahead dropped. More than is there is refused.
    pub fn give(&mut self, node: &str, store: &str, amount: &Quantity) -> Result<()> {
        let _ = (node, store, amount);
        todo!("task world")
    }

    /// Sets a state from outside, such as a hand on a switch; within its limits.
    pub fn set(&mut self, node: &str, state: &str, value: &Quantity) -> Result<()> {
        let _ = (node, state, value);
        todo!("task world")
    }

    /// What the things whose name is `id` set going.
    pub fn wakes(&self, id: &str) -> Wakes {
        let _ = id;
        todo!("task world")
    }

    /// Why a law does or does not act, for each place at the thing `id` where its letters fit. Empty: they fit nowhere there. An unknown
    /// thing or law is an error (`whynot`).
    pub fn why(&self, id: &str, law: &str) -> Result<Vec<Why>> {
        let _ = (id, law);
        todo!("task world")
    }

    /// What there is now minus what was placed: zero in every number, always.
    pub fn books(&self) -> Result<Totals> {
        Totals::of(&self.book, &self.places, &self.stores)?.minus(&self.placed)
    }
    /// What the outside gave and took.
    pub fn account(&self) -> Vec<AccountRow> {
        super::books::account(&self.book, &self.stores)
    }
    pub fn now_ms(&self) -> Ms {
        self.now_ms
    }
    pub fn book(&self) -> &Book {
        &self.book
    }
    pub fn places(&self) -> &Places {
        &self.places
    }
    /// The events since the world was made or opened, in the order in which they happened.
    pub fn events(&self) -> &[Event] {
        &self.events
    }
    /// All gaps so far, by key and sort.
    pub fn gaps(&self) -> impl Iterator<Item = &GapRow> + '_ {
        self.gaps.values()
    }
    /// It was opened with another book than it was saved with.
    pub fn book_changed(&self) -> bool {
        self.book_changed
    }
    /// Steps taken and laws worked out since it was made or opened, for measuring only.
    pub fn work(&self) -> (u64, u64) {
        (self.steps, self.calls)
    }
}
