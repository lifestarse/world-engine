//! Carriers: what travels, how fast, and what is felt at a distance.
use crate::error::Result;
use crate::expr::Expr;
use crate::formula::Library;
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq)]
pub struct Carrier {
    pub id: String,
    pub sends: BTreeMap<String, Dim>,
    pub num: BTreeMap<String, Quantity>,
    /// The range of what is sent within which `feel` is true; outside it there is a named gap.
    pub within: BTreeMap<String, (f64, f64)>,
    /// m s^-1; None: nothing is said, and a law that sends it is refused.
    pub speed: Option<Expr>,
    /// What is felt at distance `r`, in an order in which each uses only what stands before it.
    pub feel: Vec<(String, Expr, Dim)>,
    pub carries_energy: bool,
    /// Sent values that add up over a group and through a door.
    pub adds: BTreeSet<String>,
    /// Of several signals the strongest counts, not the sum.
    pub joins_max: bool,
    /// Relative change after which a lasting signal is told anew; 0.1.
    pub step: f64,
    /// Felt values below which nothing is felt.
    pub least: BTreeMap<String, f64>,
    /// The share that a link lets through.
    pub pass: Option<Expr>,
    /// Words of the sender `a.`, the hearer `b.` and the room `m.` that speed and feel use.
    pub reads: BTreeMap<String, Dim>,
}

impl Carrier {
    /// Reads one carrier (`feelfn` and `mentions` of kernel.py). Keys: sends num within speed feel carries adds joins step least pass src
    /// source reads; `for` of the prototype is read by nobody and therefore refused.
    ///
    /// In `speed` and `feel` the names are what is sent, `r` (m), `dx dy dz` (m), the numbers, the words in `reads` and, in `feel`,
    /// the other felt values. Without `feel` what is sent is felt.
    ///
    /// Refused: a speed that is not in m s^-1; `carries` other than `energy`; `joins` other than `max`; a name in `adds` or `within` that is not
    /// sent, or in `least` that is not felt; a range that is not `[lo, hi]`; a `step` not between 0 and 1; a felt value called
    /// `says`, `from` or `back`; one name with two meanings; a word in `reads` that does not start with `a.`, `b.` or `m.`, is
    /// not in `words`, or has another unit there; a `pass` that reads anything but words of the link `l.` and the ends `a.` `b.`, or is no plain number.
    /// All messages start with `carrier <id>`.
    pub fn read(
        units: &Units,
        lib: &Library,
        words: &BTreeMap<String, super::Word>,
        id: &str,
        v: &Value,
    ) -> Result<Carrier> {
        todo!(
            "task book: {units:?} {} {} {id} {v}",
            lib.len(),
            words.len()
        )
    }

    /// The unit of a felt value.
    pub fn felt(&self, name: &str) -> Option<&Dim> {
        self.feel
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, _, d)| d)
    }
}
