//! Which nodes are stepped together, and in which order their equations are solved (second half of `bind`, `order` of
//! kernel.py).
use super::super::gauge::Warmth;
use super::super::motion::movers;
use super::super::place::Places;
use super::super::store::{Owner, SlotId, StoreRow, Stores};
use super::{Binding, Bound, Island, Pulse, Seat};
use crate::book::Book;
use crate::error::Result;
use std::collections::{BTreeMap, BTreeSet};

/// From this many neighbours on a store does not make them neighbours of each other: they nearly are already, and it would only
/// cost time. The order is a matter of speed, not of the result.
const MOST_JOINED: usize = 60;

/// A part of the world whose islands were put together anew.
pub(super) struct Region {
    /// All nodes of it. None is outside.
    pub nodes: BTreeSet<String>,
    /// The islands that it was before, by first node.
    pub before: BTreeMap<String, Island>,
}

impl Binding {
    /// Puts the islands of these nodes together anew: all nodes of the islands in which they were, with the laws of these and the laws `put`. So islands may
    /// join and split, and none that has nothing to do with it is looked at. For that `touched` must hold all nodes of each law
    /// that came, went or changed. An island that comes out as it was keeps its row, a new one has no [`Island::ways`] yet.
    pub(super) fn regroup(
        &mut self,
        book: &Book,
        places: &Places,
        stores: &Stores,
        touched: &BTreeSet<String>,
        put: &BTreeSet<usize>,
    ) -> Result<Region> {
        let mut nodes = BTreeSet::new();
        let mut before: BTreeMap<String, Island> = BTreeMap::new();
        let mut numbers = put.clone();
        for name in touched {
            let Some(node) = places.nodes.get(name) else {
                continue;
            };
            if node.outside {
                self.lists.home.insert_new(name.clone(), None);
                continue;
            }
            nodes.insert(name.clone());
            let island = self.home(name).and_then(|i| self.islands.get(i));
            let Some((first, island)) = island.and_then(|i| Some((i.nodes.first()?, i))) else {
                continue;
            };
            if !before.contains_key(first) {
                nodes.extend(island.nodes.iter().cloned());
                numbers.extend(&island.laws);
                before.insert(first.clone(), island.clone());
            }
        }

        // The number of a law that went may be free, or that of one that came, and then it is in `put` too.
        let laws = numbers.iter().filter_map(|n| Some((*n, self.law(*n)?)));
        let laws: BTreeMap<&str, (usize, &Bound)> =
            laws.map(|(n, l)| (l.key.as_str(), (n, l))).collect();
        let laws: Vec<(usize, &Bound)> = laws.into_values().collect();
        let mut made = groups(&nodes, &laws);
        for island in &mut made {
            self.fill(book, places, stores, island)?;
        }

        let first: BTreeSet<&String> = made.iter().filter_map(|i| i.nodes.first()).collect();
        for name in before.keys().filter(|name| !first.contains(name)) {
            self.islands.remove(name);
        }
        while self.seats.len() < stores.len() {
            self.seats.push(None);
        }
        // What a node hears no more belongs to no island.
        let kept: BTreeSet<SlotId> = made.iter().flat_map(|i| &i.slots).copied().collect();
        let old = before.values().flat_map(|i| &i.slots);
        for slot in old.filter(|s| !kept.contains(s)) {
            if let Ok(slot) = usize::try_from(slot.0) {
                self.seats.set(slot, None);
            }
        }
        for mut island in made {
            let Some(name) = island.nodes.first().cloned() else {
                continue;
            };
            let old = before.get(&name);
            if let Some(old) = old {
                island.ways = old.ways.clone();
            }
            let known = self.islands.number(&name).filter(|_| old == Some(&island));
            let number = known.unwrap_or_else(|| self.islands.put(&name, island));
            self.sit(number);
        }
        Ok(Region { nodes, before })
    }

    /// Fills in all that an island has beside its nodes and laws, but for its ways.
    fn fill(&self, book: &Book, places: &Places, stores: &Stores, at: &mut Island) -> Result<()> {
        at.slots = slots(places, stores, &at.nodes);
        let seats = at.slots.iter().enumerate();
        let seats: BTreeMap<SlotId, usize> = seats.map(|(place, s)| (*s, place)).collect();
        let here = at.laws.iter().filter_map(|l| self.law(*l));
        at.longest_ms = here.clone().filter_map(|l| l.longest_ms).min();
        let near = nearness(stores, here.filter(|l| l.pulse == Pulse::Running));
        for name in order(&near) {
            let place = stores.find(&name).and_then(|s| seats.get(&s));
            at.moving.extend(place);
        }
        for node in at.nodes.iter().filter_map(|n| places.nodes.get(n)) {
            let warmth = Warmth::of(book, node);
            if warmth.can_hold_heat() {
                at.warmth.push(warmth);
            }
            at.movers.extend(movers(book, node)?);
        }
        Ok(())
    }

    /// Tells the nodes and stores of an island where they are. What is told already is not written again.
    fn sit(&mut self, island: usize) {
        let Some(row) = self.islands.get(island) else {
            return;
        };
        for node in &row.nodes {
            if self.lists.home.get(node) != Some(&Some(island)) {
                self.lists.home.insert(node.clone(), Some(island));
            }
        }
        for (place, slot) in row.slots.iter().enumerate() {
            let seat = Some(Seat { island, place });
            let Ok(slot) = usize::try_from(slot.0) else {
                continue;
            };
            if self.seats.get(slot) != Some(&seat) {
                self.seats.set(slot, seat);
            }
        }
    }
}

/// The stores of these nodes that can change, by name of the store. The state of a link belongs to one of its ends ([`Owner`]).
fn slots(places: &Places, stores: &Stores, nodes: &[String]) -> Vec<SlotId> {
    let mut all: BTreeMap<&str, SlotId> = BTreeMap::new();
    for node in nodes.iter().filter_map(|n| places.nodes.get(n)) {
        let own = node.stuff.values().chain(std::iter::once(&node.heat));
        let own = own.chain(node.energy.values()).chain(node.state.values());
        let own = own.chain(node.gets.values().flat_map(|words| words.values()));
        let links = places.links_of(&node.name);
        for s in own.chain(links.flat_map(|l| l.state.values())) {
            let Some(row) = stores.row(*s) else {
                continue;
            };
            let its = matches!(&row.owner, Owner::Node(n) if *n == node.name);
            if its && !row.fixed {
                all.insert(row.name.as_str(), *s);
            }
        }
    }
    all.into_values().collect()
}

/// Joins all nodes that one law names in [`Bound::nodes`]. Gives the islands sorted by first node, with nothing but their nodes and laws; these
/// stand in the order in which they are given here.
fn groups(nodes: &BTreeSet<String>, laws: &[(usize, &Bound)]) -> Vec<Island> {
    let mut beside: BTreeMap<&str, BTreeSet<&str>> = nodes
        .iter()
        .map(|n| (n.as_str(), BTreeSet::new()))
        .collect();
    for (_, law) in laws {
        // A chain through the first of them is enough.
        let Some(first) = law.nodes.first() else {
            continue;
        };
        for other in &law.nodes {
            for (one, two) in [(first, other), (other, first)] {
                if let Some(b) = beside.get_mut(one.as_str()) {
                    b.insert(two);
                }
            }
        }
    }
    let mut islands = Vec::new();
    let mut home: BTreeMap<&str, usize> = BTreeMap::new();
    for start in beside.keys() {
        if home.contains_key(start) {
            continue;
        }
        let mut nodes = BTreeSet::new();
        let mut todo = vec![*start];
        while let Some(n) = todo.pop() {
            if nodes.insert(n) {
                todo.extend(beside.get(n).into_iter().flatten());
            }
        }
        for n in &nodes {
            home.insert(*n, islands.len());
        }
        islands.push(Island {
            nodes: nodes.into_iter().map(str::to_string).collect(),
            ..Island::default()
        });
    }
    for (number, law) in laws {
        let island = law.nodes.first().and_then(|n| home.get(n.as_str()));
        if let Some(at) = island.and_then(|i| islands.get_mut(*i)) {
            at.laws.push(*number);
        }
    }
    islands
}

/// For each store that these laws change, by name: what the laws read that change it.
fn nearness<'a>(
    stores: &Stores,
    laws: impl Iterator<Item = &'a Bound>,
) -> BTreeMap<String, BTreeSet<String>> {
    let changes = |r: &&StoreRow| !r.fixed;
    let mut near: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for law in laws {
        let read = law.reads.iter().filter_map(|s| stores.row(*s));
        let read: BTreeSet<&String> = read.filter(changes).map(|r| &r.name).collect();
        let touched: BTreeSet<SlotId> = law.flows.iter().flat_map(|f| f.what.slots()).collect();
        for row in touched.iter().filter_map(|s| stores.row(*s)) {
            if changes(&row) {
                let all = near.entry(row.name.clone()).or_default();
                all.extend(read.iter().map(|n| (*n).clone()));
            }
        }
    }
    near
}

/// An order of elimination: the store with the fewest neighbours first, at equal numbers the first by name; its
/// neighbours become neighbours of each other (`order`; from 60 neighbours on this is left out). `near` holds for each store, by name, the stores that
/// the rates reaching it read; those that are no key of it do not count. The result hangs on names only.
pub fn order(near: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
    let mut beside: BTreeMap<&str, BTreeSet<&str>> = near
        .keys()
        .map(|name| (name.as_str(), BTreeSet::new()))
        .collect();
    for (name, read) in near {
        for other in read.iter().filter(|r| *r != name && near.contains_key(*r)) {
            for (one, two) in [(name, other), (other, name)] {
                if let Some(b) = beside.get_mut(one.as_str()) {
                    b.insert(two);
                }
            }
        }
    }
    let mut waiting: BTreeSet<(usize, &str)> = beside.iter().map(|(n, b)| (b.len(), *n)).collect();
    let mut out = Vec::new();
    while let Some((_, next)) = waiting.pop_first() {
        out.push(next.to_string());
        let around = beside.remove(next).unwrap_or_default();
        for n in &around {
            let Some(b) = beside.get_mut(n) else {
                continue;
            };
            waiting.remove(&(b.len(), *n));
            b.remove(next);
            if around.len() < MOST_JOINED {
                b.extend(around.iter().copied().filter(|x| x != n));
            }
            waiting.insert((b.len(), *n));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(rows: &[(&str, &[&str])]) -> BTreeMap<String, BTreeSet<String>> {
        let names = |v: &[&str]| v.iter().map(|n| (*n).to_string()).collect();
        rows.iter()
            .map(|(name, read)| ((*name).to_string(), names(read)))
            .collect()
    }

    #[test]
    fn a_chain_is_solved_from_its_ends() {
        // Said from one side only; it counts for both.
        let chain = near(&[("a", &["b"]), ("b", &["c"]), ("c", &["d"]), ("d", &["d"])]);
        assert_eq!(order(&chain), ["a", "b", "c", "d"]);
        let chain = near(&[("a", &["d"]), ("b", &["c"]), ("c", &["d"]), ("d", &[])]);
        assert_eq!(order(&chain), ["a", "b", "c", "d"]);
        // b has fewer neighbours than a, and then c has.
        let chain = near(&[("a", &["c", "d"]), ("b", &["c"]), ("c", &[]), ("d", &[])]);
        assert_eq!(order(&chain), ["b", "c", "a", "d"]);
    }

    #[test]
    fn the_middle_of_a_star_comes_when_one_point_is_left() {
        let star = near(&[
            ("a", &["b", "c", "d", "e", "stranger"]),
            ("b", &[]),
            ("c", &[]),
            ("d", &[]),
            ("e", &[]),
        ]);
        assert_eq!(order(&star), ["b", "c", "d", "a", "e"]);
    }

    #[test]
    fn each_store_comes_once_however_many_are_joined() {
        let names: Vec<String> = (0..80).map(|i| format!("n{i:02}")).collect();
        let all: BTreeSet<String> = names.iter().cloned().collect();
        let every = names.iter().map(|n| (n.clone(), all.clone())).collect();
        assert_eq!(order(&every), names);
        assert!(order(&BTreeMap::new()).is_empty());
    }
}
