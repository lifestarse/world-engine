//! What a binding must know to change only in part, and how it goes back to what it was.
use super::super::kept::{Kept, Undo};
use super::super::store::{SlotId, Stores};
use super::build::Way;
use super::sites::Raw;
use super::{Binding, Bound};
use std::collections::BTreeMap;

/// Where the answer for a law stands: the text of [`Site::place`], the law, the reaction. So all laws at one place stand together.
pub(super) type At = (String, String, Option<String>);

/// What a binding must know to change only in part. Only this module and those below it write here.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::run) struct Lists {
    /// Every node that was bound, and the number of its island; None: it is outside.
    pub(super) home: Kept<String, Option<usize>>,
    /// Every link that was bound.
    pub(super) links: Kept<String, ()>,
    pub(super) sites: Kept<At, Raw>,
    /// A node, there or not, and a law that looked at it from elsewhere.
    pub(super) watch: Kept<(String, At), ()>,
    /// What each law that acts moves by a path, by key; not those that move nothing by one.
    pub(super) ways: Kept<String, Vec<Way>>,
    /// Who moves it: by key the law, and the place of the way in its list.
    pub(super) taken: Kept<Way, BTreeMap<String, (String, usize)>>,
    /// Carrier, node and key of each running law that sends.
    pub(super) sends: Kept<(String, String, String), ()>,
    /// A fixed store and the key of a law that can book on it.
    pub(super) books: Kept<(SlotId, String), ()>,
}

impl Undo for Lists {
    /// In the order of the fields.
    type Mark = [usize; 8];
    fn mark(&self) -> [usize; 8] {
        [
            self.home.mark(),
            self.links.mark(),
            self.sites.mark(),
            self.watch.mark(),
            self.ways.mark(),
            self.taken.mark(),
            self.sends.mark(),
            self.books.mark(),
        ]
    }
    fn back(&mut self, [home, links, sites, watch, ways, taken, sends, books]: [usize; 8]) {
        self.home.back(home);
        self.links.back(links);
        self.sites.back(sites);
        self.watch.back(watch);
        self.ways.back(ways);
        self.taken.back(taken);
        self.sends.back(sends);
        self.books.back(books);
    }
    fn settle(&mut self) {
        self.home.settle();
        self.links.settle();
        self.sites.settle();
        self.watch.settle();
        self.ways.settle();
        self.taken.settle();
        self.sends.settle();
        self.books.settle();
    }
    fn is_settled(&self) -> bool {
        self.home.is_settled()
            && self.links.is_settled()
            && self.sites.is_settled()
            && self.watch.is_settled()
            && self.ways.is_settled()
            && self.taken.is_settled()
            && self.sends.is_settled()
            && self.books.is_settled()
    }
}

/// A moment of a [`Binding`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Marks {
    gauges: [usize; 4],
    laws: [usize; 3],
    asleep: usize,
    islands: [usize; 3],
    seats: usize,
    lists: [usize; 8],
}

impl Undo for Binding {
    type Mark = Marks;
    fn mark(&self) -> Marks {
        Marks {
            gauges: self.gauges.mark(),
            laws: self.laws.mark(),
            asleep: self.asleep.mark(),
            islands: self.islands.mark(),
            seats: self.seats.mark(),
            lists: self.lists.mark(),
        }
    }
    fn back(&mut self, to: Marks) {
        self.gauges.back(to.gauges);
        self.laws.back(to.laws);
        self.asleep.back(to.asleep);
        self.islands.back(to.islands);
        self.seats.back(to.seats);
        self.lists.back(to.lists);
    }
    fn settle(&mut self) {
        self.gauges.settle();
        self.laws.settle();
        self.asleep.settle();
        self.islands.settle();
        self.seats.settle();
        self.lists.settle();
    }
    fn is_settled(&self) -> bool {
        self.gauges.is_settled()
            && self.laws.is_settled()
            && self.asleep.is_settled()
            && self.islands.is_settled()
            && self.seats.is_settled()
            && self.lists.is_settled()
    }
}

impl Binding {
    /// Takes a law out of the lists beside the laws.
    pub(super) fn unlist(&mut self, law: &Bound) {
        for carrier in law.sounds() {
            let row = (carrier.clone(), law.site.a.clone(), law.key.clone());
            self.lists.sends.remove(&row);
        }
        for slot in law.books() {
            self.lists.books.remove(&(slot, law.key.clone()));
        }
        let ways = self.lists.ways.get(&law.key).cloned();
        for way in ways.into_iter().flatten() {
            let mut who = self.lists.taken.get(&way).cloned().unwrap_or_default();
            who.remove(&law.key);
            if who.is_empty() {
                self.lists.taken.remove(&way);
            } else {
                self.lists.taken.insert(way, who);
            }
        }
        self.lists.ways.remove(&law.key);
    }

    /// Puts a law into the lists beside the laws.
    pub(super) fn list(&mut self, stores: &Stores, law: &Bound, ways: &[Way]) {
        for carrier in law.sounds() {
            let row = (carrier.clone(), law.site.a.clone(), law.key.clone());
            self.lists.sends.insert_new(row, ());
        }
        for slot in law.books() {
            if stores.row(slot).is_some_and(|r| r.fixed) {
                self.lists.books.insert((slot, law.key.clone()), ());
            }
        }
        for (place, way) in ways.iter().enumerate() {
            let mut who = self.lists.taken.get(way).cloned().unwrap_or_default();
            let me = (law.law.clone(), place);
            who.entry(law.key.clone()).or_insert(me);
            self.lists.taken.insert(way.clone(), who);
        }
        if !ways.is_empty() {
            self.lists.ways.insert(law.key.clone(), ways.to_vec());
        }
    }

    /// The nodes from which running laws send a carrier, sorted; one stands there once for each such law.
    pub(super) fn senders<'a>(&'a self, carrier: &'a str) -> impl Iterator<Item = &'a String> + 'a {
        let first = (carrier.to_string(), String::new(), String::new());
        let its = self.lists.sends.range(first..);
        let its = its.take_while(move |((of, _, _), ())| of == carrier);
        its.map(|((_, node, _), ())| node)
    }

    /// Does a running law send this carrier from this node?
    pub(super) fn sends_from(&self, carrier: &str, node: &str) -> bool {
        let first = (carrier.to_string(), node.to_string(), String::new());
        let next = self.lists.sends.range(first..).next();
        next.is_some_and(|((of, from, _), ())| of == carrier && from == node)
    }
}
