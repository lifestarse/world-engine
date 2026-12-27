//! In what two bindings differ.
use super::{Binding, Change, Island};
use std::collections::{BTreeMap, BTreeSet};

impl Binding {
    /// Tells which islands are new, are gone or read something else now. `before` holds those that may have changed, `nodes` are those that were put
    /// together anew, and `put` are the numbers of the laws that came or do something else.
    pub(super) fn compare(
        &self,
        before: &BTreeMap<String, Island>,
        nodes: &BTreeSet<String>,
        put: &BTreeSet<usize>,
        change: &mut Change,
    ) {
        for (name, old) in before {
            let new = self.islands.named(name);
            if let Some(new) = new {
                if same_step(old, new) && new.laws.iter().all(|l| !put.contains(l)) {
                    continue;
                }
                if new.nodes == old.nodes {
                    change.same_nodes.insert(name.clone());
                }
                change.new.insert(name.clone());
            }
            change.old.insert(name.clone());
        }
        let islands: BTreeSet<usize> = nodes.iter().filter_map(|n| self.home(n)).collect();
        let islands = islands.into_iter().filter_map(|i| self.islands.get(i));
        let names = islands.filter_map(|i| i.nodes.first());
        let new = names.filter(|n| !before.contains_key(*n));
        change.new.extend(new.cloned());
    }

    /// The first thing that is bound here in another way than in `other`; None: the same laws act at the same places, the same others sleep for the
    /// same reasons, and the same nodes are stepped together ([`super::super::World::check_kept`]). Numbers of laws, islands and gauges do not count: laws are
    /// compared by key, islands by first node, gauges by what they read.
    pub fn differs(&self, other: &Binding) -> Option<String> {
        self.other_law(other)
            .map(|key| format!("the law {key}"))
            .or_else(|| {
                let (law, site) = first_other(&self.asleep, &other.asleep)?;
                Some(format!("the sleep of {law} at {site:?}"))
            })
            .or_else(|| {
                let island = first_other(&self.plain_islands(), &other.plain_islands())?;
                Some(format!("the island {island}"))
            })
            .or_else(|| {
                let node = first_other(&self.plain_homes(), &other.plain_homes())?;
                Some(format!("the island of {node}"))
            })
            .or_else(|| {
                let (one, two) = (&self.lists, &other.lists);
                let rest = [
                    (
                        self.plain_seats() != other.plain_seats(),
                        "the seats of the stores",
                    ),
                    (self.waves != other.waves, "the carriers"),
                    (one.links != two.links, "the links"),
                    (one.watch != two.watch, "who looks at whom"),
                    (one.ways != two.ways, "what moves by a path"),
                    (one.taken != two.taken, "who moves it by a path"),
                    (one.sends != two.sends, "who sends"),
                    (one.books != two.books, "who books on an account"),
                ];
                let (_, what) = rest.into_iter().find(|(differ, _)| *differ)?;
                Some(what.to_string())
            })
    }

    /// The key of the first law that is not the same in both.
    fn other_law(&self, other: &Binding) -> Option<String> {
        let keys = |b: &Binding| -> Vec<String> { b.laws.iter().map(|l| l.key.clone()).collect() };
        let mut all: BTreeSet<String> = keys(self).into_iter().collect();
        all.extend(keys(other));
        all.into_iter().find(|key| {
            let (one, two) = (self.laws.named(key), other.laws.named(key));
            let (Some(one), Some(two)) = (one, two) else {
                return true;
            };
            let read = one.gauges.iter().map(|n| self.gauges.get(*n));
            let same = read.eq(two.gauges.iter().map(|n| other.gauges.get(*n)));
            let same = same && matches!((one.plain(), two.plain()), (Ok(a), Ok(b)) if a == b);
            !same
        })
    }

    /// The islands by first node, without the numbers of their laws, and the keys of these.
    fn plain_islands(&self) -> BTreeMap<String, (Island, Vec<String>)> {
        let mut out = BTreeMap::new();
        for (name, _, island) in self.islands.numbered() {
            let laws = island.laws.iter().filter_map(|l| self.law(*l));
            let keys = laws.map(|l| l.key.clone()).collect();
            let mut island = island.clone();
            island.laws.clear();
            out.insert(name.to_string(), (island, keys));
        }
        out
    }

    /// The first node of an island.
    fn first_node(&self, island: usize) -> Option<&str> {
        self.islands.get(island)?.nodes.first().map(String::as_str)
    }

    /// Each node and the first node of its island.
    fn plain_homes(&self) -> BTreeMap<String, Option<&str>> {
        let all = self.lists.home.iter();
        all.map(|(node, island)| (node.clone(), island.and_then(|i| self.first_node(i))))
            .collect()
    }

    /// By store: the first node of its island and its place there. Stores that have no seat are left out: how many of them were opened since is of no
    /// interest.
    fn plain_seats(&self) -> Vec<(usize, Option<&str>, usize)> {
        let all = self.seats.iter().enumerate();
        all.filter_map(|(slot, seat)| {
            let seat = (*seat)?;
            Some((slot, self.first_node(seat.island), seat.place))
        })
        .collect()
    }
}

/// Would a step of both read the same, but for what their laws are, and does what it tells go by the same paths? Who goes beside, which places are told
/// elsewhere, and routes that came or went, a step does not ask.
fn same_step(one: &Island, other: &Island) -> bool {
    if other.ways.reads_elsewhere(&one.ways) {
        return false;
    }
    let read = |island: &Island| -> Island {
        let mut out = island.clone();
        out.ways.beside.clear();
        out.ways.places.clear();
        out.ways.outside.clear();
        out
    };
    read(one) == read(other)
}

/// The first key under which two maps do not hold the same.
fn first_other<K: Ord + Clone, V: PartialEq>(
    one: &BTreeMap<K, V>,
    other: &BTreeMap<K, V>,
) -> Option<K> {
    let mut keys = one.keys().chain(other.keys());
    keys.find(|key| one.get(*key) != other.get(*key)).cloned()
}
