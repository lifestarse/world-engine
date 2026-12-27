//! Which nodes are stepped together, and in which order their equations are solved (second half of `bind`, `order` of
//! kernel.py).
use super::super::place::Places;
use super::super::store::Stores;
use super::{Bound, Gauge, Island, Seat};
use std::collections::{BTreeMap, BTreeSet};

/// Joins all nodes that one law names in [`Bound::nodes`]. An outside node joins nobody.
pub fn islands(
    places: &Places,
    stores: &Stores,
    gauges: &[Gauge],
    laws: &[Bound],
) -> (Vec<Island>, Vec<Option<Seat>>) {
    let _ = (places, stores, gauges, laws);
    todo!("task bind")
}

/// An order of elimination: the store with the fewest neighbours first, at equal numbers the first by name; its
/// neighbours become neighbours of each other (`order`; from 60 neighbours on this is left out). `near` holds for each store, by name, the stores that
/// the rates reaching it read. The result hangs on names only.
pub fn order(near: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
    let _ = near;
    todo!("task bind")
}
