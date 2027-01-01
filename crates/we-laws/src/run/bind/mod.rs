//! Which law acts where (`bind`, `build`, `places`, `missing`, `order` of kernel.py).
//!
//! A binding is kept, and it hangs on the rows, the places and which stores there are, on no amount. If a node comes or gets a new sort of store, only
//! the laws are bound anew that stand there or looked there ([`Binding::change`]); all others stay as they are, and so do the islands that
//! none of this touches. What is kept is what [`Binding::make`] would bind from nothing ([`Binding::differs`]). Every change is noted
//! ([`super::kept`]), so it can be taken back. The world does this: it binds a change once to learn whom it touches, takes it back, brings
//! these to now by the laws of before, and binds it again (`World::bring_touched`, `World::bind_touched`).
//!
//! What is kept of a place: what came of each law there by itself, also of those that sleep or are refused, because another law decides whether they
//! count, and that one may come or go later ([`Lists`]).
//!
//! | File | Job |
//! |---|---|
//! | this one | the binding, and how it changes |
//! | `bound` | what a bound law is, and an island |
//! | `sites` | what comes of each law at each place by itself |
//! | `judge` | which of them act, sleep or are refused |
//! | `lists` | what is known beside the laws; back to an earlier moment |
//! | `molds` | what came of the laws for a thing alone in its world, for the next one of its sort |
//! | `compare` | in what two bindings differ |
//! | [`build`], `acts`, `conditions`, `push`, `draft` | one law at one place becomes code |
//! | [`islands`], [`ways`], [`scope`] | who is stepped together, who hears whom, what a name means |

mod acts;
mod bound;
pub mod build;
mod compare;
mod conditions;
mod draft;
pub mod islands;
mod judge;
mod lists;
mod molds;
mod push;
pub mod scope;
mod sites;
#[cfg(test)]
mod tests;
pub mod ways;

pub use bound::{
    Asleep, Bound, Flow, Gate, HeatPass, Island, Leaf, Load, LoadEnd, Part, Pulse, Seat, Send,
    Site, Spin, What,
};
pub use lists::Marks;
pub use molds::Molds;

use super::kept::{Kept, List, Undo};
use super::place::Places;
use super::signal::Wave;
use super::store::{SlotId, Stores};
use super::table::Table;
use super::world::GapNote;
use crate::book::Book;
use crate::error::Result;
use lists::Lists;
use scope::Gauges;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Everything that is bound. Laws, islands and gauges have numbers that stay while they are there and mean nothing else ([`super::table`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Binding {
    pub gauges: Gauges,
    /// By key.
    pub laws: Table<Arc<Bound>>,
    /// By law and site.
    pub asleep: Kept<(String, Site), Asleep>,
    /// By first node. Every node that is not outside is in one.
    pub islands: Table<Island>,
    /// By [`SlotId`]; None for fixed stores, and for what a node heard before it was made deaf.
    pub seats: List<Option<Seat>>,
    /// Every carrier of the book that has a speed, by name. It hangs on the book alone: the first [`Binding::change`] fills it, and it is not taken
    /// back.
    pub waves: BTreeMap<String, Wave>,
    pub(super) lists: Lists,
}

/// What a [`Binding::change`] did, for the world that steps by it. Islands are named by their first node, because their numbers may have
/// gone to others.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    /// Islands of before that are gone, or whose step reads something else now. A law that keeps its key and does something else counts.
    pub old: BTreeSet<String>,
    /// Islands that are new, or whose step reads something else now.
    pub new: BTreeSet<String>,
    /// The numbers whose law came or went, sorted: what is remembered under them begins anew. A law that keeps its key keeps its number and what it
    /// remembers.
    pub laws: Vec<usize>,
    /// Those of `new` that have the same nodes as before.
    pub same_nodes: BTreeSet<String>,
    /// Node and carrier that is heard there only since now.
    pub ears: BTreeSet<(String, String)>,
    /// Those of the laws that sleep with gaps since now ([`Asleep::gaps`]).
    pub gaps: Vec<GapNote>,
}

impl Binding {
    /// Binds every law at every place where its letters fit, from nothing: a [`Binding::change`] of a binding without laws that touches every node. The
    /// numbers of laws and islands are 0, 1, 2 in the order of keys and of first nodes.
    pub fn make(book: &Book, places: &mut Places, stores: &mut Stores) -> Result<Binding> {
        let (made, _) = Binding::make_all(book, places, stores)?;
        Ok(made)
    }

    /// [`Binding::make`], and what it did: every law and every island is new.
    pub(super) fn make_all(
        book: &Book,
        places: &mut Places,
        stores: &mut Stores,
    ) -> Result<(Binding, Change)> {
        let all = places.nodes.keys().cloned().collect();
        let mut made = Binding::default();
        let change = made.change(book, places, stores, &all)?;
        made.settle();
        Ok((made, change))
    }

    /// Binds the laws anew that a change of the world can have touched. `touched`: every node that is new and every node that got a new sort of store.
    /// New links are found here. **On an error the caller goes back to its marks of the binding, the places and the stores;** until
    /// then nothing of them may be used.
    ///
    /// **Who is bound anew:** the laws at the touched nodes and at their links; at the ends of new links; at the nodes that a new node names, and at those
    /// that name it; and every law that looked at such a node from elsewhere, or looked for it when it was not there.
    ///
    /// Rounds: a law that can bring a kind to a node, or that reads a field or what arrives, needs stores there. The builder tells what is
    /// wanted; the stores are made with nothing in them, and the laws that those nodes touch are built again, until a round wants nothing (more
    /// than 60 rounds is an error). At last `instead_of`, doubled ways, islands.
    ///
    /// `instead_of` takes the other law away where this one has every word it needs, at the same nodes and link. (The prototype asks for
    /// the same reaction too; here a law without a reaction takes the place of the other for all its reactions.) A law that gives way still
    /// takes others away: if z stands instead of y and y instead of x, only z acts. All three tell the same thing, so x beside z
    /// would count it twice. Nobody takes a place elsewhere, so only the places are judged again at which something came out differently.
    ///
    /// Refused:
    /// * two laws that move the same thing between the same two nodes by the same `path`:
    ///   `<law> and <law> both move heat between x.n and x.o by the path "p"; one of them must go, or ...` (what: `heat` or the kind or tag).
    ///   Links do not count here: over two links it may be one flow told twice or two real ones, and only another path says which;
    /// * laws that take each other's place in a circle where they meet: none of them would act, and nothing tells which one should:
    ///   `x and y take each other's place at x.n`. If a law outside the circle takes the place of one of them, that one acts;
    /// * everything that [`build::law`] refuses, unless another law takes the place of the refused one.
    pub fn change(
        &mut self,
        book: &Book,
        places: &mut Places,
        stores: &mut Stores,
        touched: &BTreeSet<String>,
    ) -> Result<Change> {
        self.change_by(book, places, stores, touched, None)
    }

    /// [`Binding::change`]. `like`: what came of the laws for a thing of the same sort, which is not worked out again.
    fn change_by(
        &mut self,
        book: &Book,
        places: &mut Places,
        stores: &mut Stores,
        touched: &BTreeSet<String>,
        like: Option<&molds::Like>,
    ) -> Result<Change> {
        let mut change = Change::default();
        let mut nodes = touched.clone();
        nodes.extend(self.note_links(places));
        nodes.retain(|n| places.nodes.contains_key(n));
        let judged = self.rounds(book, places, stores, &mut nodes, &mut change.ears, like)?;

        let verdict = self.judge(book, &judged)?;
        let mut news = self.settle_sleep(book, verdict, &mut change.gaps);
        for node in nodes.iter().filter_map(|n| places.nodes.get(n)) {
            for bound in push::ways(book, node, &mut self.gauges)? {
                let old = self.laws.named(&bound.key);
                if old.is_some_and(|old| **old == bound) {
                    continue;
                }
                let held = old.map(|old| old.gauges.clone()).unwrap_or_default();
                self.gauges.hold(&bound.gauges);
                self.gauges.let_go(&held);
                news.come(Arc::new(bound), Vec::new());
            }
        }
        let put = self.put_laws(stores, news, &mut nodes, &mut change.laws)?;
        if self.waves.is_empty() {
            self.waves = Wave::all(book)?;
        }

        let region = self.regroup(book, places, stores, &nodes, &put.laws)?;
        let mut before = region.before;
        for (name, island) in self.refill(places, &region.nodes, &nodes, put.carriers) {
            // What an island in the region was before is known already, and a new one was nothing.
            if !region.nodes.contains(&name) {
                before.insert(name, island);
            }
        }
        self.compare(&before, &region.nodes, &put.laws, &mut change);
        self.gauges.sweep()?;
        Ok(change)
    }

    /// The law with this number.
    pub fn law(&self, number: usize) -> Option<&Bound> {
        let law = self.laws.get(number)?;
        Some(law)
    }

    /// The number of the island of a node. None: it is outside, or was never bound.
    pub fn home(&self, node: &str) -> Option<usize> {
        self.lists.home.get(node).copied().flatten()
    }

    /// Where a store stands.
    fn seat(&self, slot: SlotId) -> Option<Seat> {
        let place = usize::try_from(slot.0).ok()?;
        self.seats.get(place).copied().flatten()
    }

    /// The first nodes of the islands with a law that can book on this account.
    pub fn bookers(&self, slot: SlotId) -> BTreeSet<String> {
        let all = self.lists.books.range((slot, String::new())..);
        let its = all.take_while(|((of, _), ())| *of == slot);
        let first = its.filter_map(|((_, key), ())| {
            let node = self.laws.named(key)?.nodes.first()?;
            self.islands.get(self.home(node)?)?.nodes.first()
        });
        first.cloned().collect()
    }
}
