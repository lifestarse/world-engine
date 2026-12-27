//! From a sender to a hearer.
use super::super::place::Places;
use super::super::store::Stores;
use super::super::world::GapNote;
use super::Wave;

/// Where a hearer stands, seen from a sender, and what the carrier reads there.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    /// The distance, m.
    pub r_m: f64,
    /// From the sender to the hearer along x, y and z, m.
    pub to_m: [f64; 3],
    /// The words of [`Wave::reads`], in that order.
    pub words: Vec<f64>,
}

impl Path {
    /// The path between two nodes, from the stores as they are (`dist`, `extra`: lines 1684-1696 and 1737-1738 of kernel.py).
    ///
    /// * x, y and z of each node are a state or a number of it. If one is lacking there is no path: the gap `no place` at `carrier <id>`,
    ///   `<node> has no <words>, so nothing can come from <from> to <to>`. (The prototype says nothing.)
    /// * A word `a.` is that of the sender, `b.` that of the hearer: a state, a store or a number. A word `m.` is that of the first outside node
    ///   that a link joins to the hearer, else to the sender: links by name, ends in the order a, b, c.
    /// * A word that is not there: no path, and the gap `no word` at `carrier <id>`, `reads <word>, which <node> has not`; for `m.` without such a node
    ///   `reads <word>, but neither <from> nor <to> has a link to something outside`. (The prototype takes 0 and says nothing.)
    pub fn between(
        places: &Places,
        stores: &Stores,
        wave: &Wave,
        from: &str,
        to: &str,
    ) -> Result<Path, GapNote> {
        let _ = (places, stores, wave, from, to);
        todo!("task: carriers")
    }

    /// Has so much changed since `old` that a lasting signal must be told anew (line 1464 of kernel.py)? With s the `step` of the carrier: the distance
    /// or the direction by more than s x max(old distance, 0.1 m), or a word by more than s of the larger of its two values.
    pub fn is_other_than(&self, old: &Path, step: f64) -> bool {
        let _ = (self, old, step);
        todo!("task: carriers")
    }
}
