//! Which nodes are stepped together, and in which order their equations are solved (second half of `bind`, `order` of
//! kernel.py).
use super::super::gauge::Warmth;
use super::super::motion::movers;
use super::super::place::Places;
use super::super::store::{Owner, SlotId, StoreRow, Stores};
use super::ways::Ways;
use super::{Bound, Island, Pulse, Seat};
use crate::book::Book;
use crate::error::Result;
use std::collections::{BTreeMap, BTreeSet};

/// From this many neighbours on a store does not make them neighbours of each other: they nearly are already, and it would only
/// cost time. The order is a matter of speed, not of the result.
const MOST_JOINED: usize = 60;

/// Joins all nodes that one law names in [`Bound::nodes`]. An outside node joins nobody.
pub fn islands(
    book: &Book,
    places: &Places,
    stores: &Stores,
    laws: &[Bound],
) -> Result<(Vec<Island>, Vec<Option<Seat>>)> {
    let (mut islands, home) = groups(places, laws);
    let of_node = |n: &str| home.get(n).copied();

    let mut seats = vec![None; stores.len()];
    for (s, row) in stores.by_name() {
        let Owner::Node(owner) = &row.owner else {
            continue;
        };
        let island = of_node(owner).filter(|_| !row.fixed);
        let Some((island, at)) = island.and_then(|i| Some((i, islands.get_mut(i)?))) else {
            continue;
        };
        let place = at.slots.len();
        at.slots.push(s);
        if let Some(seat) = usize::try_from(s.0).ok().and_then(|n| seats.get_mut(n)) {
            *seat = Some(Seat { island, place });
        }
    }
    let seat = |s: SlotId| -> Option<Seat> { *seats.get(usize::try_from(s.0).ok()?)? };

    for (i, law) in laws.iter().enumerate() {
        let island = law.nodes.first().and_then(|n| of_node(n));
        if let Some(at) = island.and_then(|n| islands.get_mut(n)) {
            at.laws.push(i);
            at.longest_ms = [at.longest_ms, law.longest_ms].into_iter().flatten().min();
        }
    }
    for at in &mut islands {
        let here = at.laws.iter().filter_map(|i| laws.get(*i));
        let near = nearness(stores, here.filter(|l| l.pulse == Pulse::Running));
        for name in order(&near) {
            at.moving
                .extend(stores.find(&name).and_then(seat).map(|s| s.place));
        }
        let nodes = at.nodes.iter().filter_map(|n| places.nodes.get(n));
        let warmth = nodes.map(|n| Warmth::of(book, n));
        at.warmth = warmth.filter(Warmth::can_hold_heat).collect();
        for n in at.nodes.iter().filter_map(|n| places.nodes.get(n)) {
            at.movers.extend(movers(book, n)?);
        }
    }
    Ok((islands, seats))
}

/// The islands with their nodes alone, sorted by name, and the number of the island of each node.
fn groups<'a>(places: &'a Places, laws: &'a [Bound]) -> (Vec<Island>, BTreeMap<&'a str, usize>) {
    let inside = places.nodes.values().filter(|n| !n.outside);
    let mut beside: BTreeMap<&str, BTreeSet<&str>> =
        inside.map(|n| (n.name.as_str(), BTreeSet::new())).collect();
    for law in laws {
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
            laws: Vec::new(),
            slots: Vec::new(),
            moving: Vec::new(),
            warmth: Vec::new(),
            movers: Vec::new(),
            longest_ms: None,
            ways: Ways::default(),
        });
    }
    (islands, home)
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
