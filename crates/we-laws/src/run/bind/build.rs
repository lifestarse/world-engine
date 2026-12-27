//! One law at one place (`build`, `places`, `missing` of kernel.py).
use super::super::place::Places;
use super::super::store::Stores;
use super::scope::{Gauges, Want};
use super::{Asleep, Bound, Site};
use crate::book::{Book, Law, Reaction};
use crate::error::Result;

/// What moves between two nodes by a path, to find laws that do the same: nodes in the order of their names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Way {
    pub one: String,
    pub other: String,
    /// `heat`, a kind or a tag.
    pub what: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Built {
    /// It acts here.
    Awake {
        bound: Box<Bound>,
        ways: Vec<Way>,
    },
    Asleep(Asleep),
    /// These stores must be there first.
    Wants(Vec<Want>),
}

/// The places where the letters of a law fit, in the order of names (`places`): each node that is not outside for a law on `a`
/// alone; else each link, which must have `c` if the law has. With `r`: once for each reaction that names the law.
pub fn sites(book: &Book, places: &Places, law: &Law) -> Vec<Site> {
    let _ = (book, places, law);
    todo!("task bind")
}

/// Binds one law at one place.
///
/// **Flows**, in the order of `do`:
/// * energy: one pair. Ends: a letter is the heat of the node; `a.store` an energy or a field of it (a field that is not there yet is
///   wanted); `w` the account `~out.E.given/<law>`; a carrier the account `~out.E.under way/<carrier>`. With a [`super::HeatPass`].
/// * move: a pair for the kind, and at once a pair of heat with rate x (h + c_p (T - T0)), T of the giver, or of the taker if the giver is
///   the outside; for every kind that has h or c_p. (The prototype forgets the heat of a kind with h and without c_p.) The taker's store of the kind
///   is wanted if it is not there; the giver must have it, else it is lacking. A tag: every kind in the giver that has it, each with its
///   share max(x, 0) / (sum + 1e-30).
/// * turn: one turn; gases belong to the letter `gas`, all else to `a`; stores of products are wanted. If gases belong to another node, a pair of heat
///   from `a` to it: rate x sum of n (h + c_p (T - T0)) over those gases, T of `a` for what is made and of the gas node for what is used up.
/// * state: of a node or of the link. A state of an outside node cannot be changed: refused with `x.n is outside; nothing changes it`.
///
/// **Refused by name in this part**, but only where the law has all its words, so that a law that sleeps harms nobody: `push`; `send`; a move between two nodes for
/// which the energy of a `with_mass` row can be worked out: `height (with_mass)`; `gets.`.
///
/// **Dates**: `every` and `at` must come out as constants, else a save would change them: `every reads something that can change`. At least 1 ms.
///
/// A law all of whose nodes are outside sleeps with `everything it touches is outside`. If a word is lacking, all words that it lacks are listed
/// (`missing`): every name of `exprs` that cannot be read, the stores of its ends, the kinds of its reaction.
pub fn law(
    book: &Book,
    places: &Places,
    stores: &mut Stores,
    gauges: &mut Gauges,
    law: &Law,
    reaction: Option<&Reaction>,
    site: &Site,
) -> Result<Built> {
    let _ = (book, places, stores, gauges, law, reaction, site);
    todo!("task bind")
}
