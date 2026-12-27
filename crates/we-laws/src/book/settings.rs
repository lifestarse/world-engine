//! What holds for the whole world: constants, cycles, words, motions, paths.
use crate::error::Result;
use crate::expr::Expr;
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// A free word: a number that a thing or a link may give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub dim: Dim,
    pub meaning: String,
}

/// Which state is the speed of a place, and which quantity is its inertia.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Motion {
    pub speed: String,
    /// `m` (the mass of the node) or a word.
    pub inertia: String,
}

/// What a moved kg brings with it, such as height.
#[derive(Clone, Debug, PartialEq)]
pub struct WithMass {
    /// One of [`Settings::fields`].
    pub store: String,
    /// J per kg, from the giver `a` and the taker `b`.
    pub energy: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub world: BTreeMap<String, Quantity>,
    /// Length of each cycle in whole ms.
    pub cycles: BTreeMap<String, i64>,
    /// Stores of energy that every node may have and that may be negative, such as height.
    pub fields: BTreeSet<String>,
    pub motions: BTreeMap<String, Motion>,
    pub with_mass: Vec<WithMass>,
    /// The ways by which something is exchanged; None: a law need not name one.
    pub paths: Option<BTreeSet<String>>,
    pub words: BTreeMap<String, Word>,
    /// False: in this world cold may warm the hot.
    pub law_of_heat: bool,
}

/// Words that the kernel works out itself; a book that explains one of them would never be read, so it is
/// refused: `"T" is worked out by the kernel; choose another word`.
pub const FIXED_NODE: [&str; 9] = [
    "T", "m", "C", "heat", "gas", "gaskg", "age", "count", "aboard",
];
/// The same for links.
pub const FIXED_LINK: [&str; 2] = ["far", "age"];

impl Settings {
    /// Reads the keys `world cycles fields motions with_mass paths words law_of_heat` of a merged book. The rows
    /// are read one by one; each fault is put into `faults` with its row (`word x`, `world x`, `motion x`, `cycle x`)
    /// and the row is left out.
    ///
    /// Refused: a word that is [`FIXED_NODE`] or [`FIXED_LINK`], has a dot, or has another form than `[unit, meaning]`; an
    /// empty meaning; a world constant or a cycle with a dot in its name; one name as constant and cycle; a
    /// cycle that is no whole number of ms above 0; a motion whose speed or place has no word, whose speed is not its place per second, or
    /// whose inertia is neither `m` nor a word (keys: speed inertia); a `with_mass` row whose store is no
    /// field (keys: store energy). The unit of its energy is checked in [`super::verify::with_mass`].
    /// A non-empty `shapes` is `not_yet("shapes (things made during play)")`.
    pub fn read(
        units: &Units,
        book: &Map<String, Value>,
        faults: &mut Vec<(String, crate::LawsError)>,
    ) -> Settings {
        todo!("task book: {units:?} {book:?} {}", faults.len())
    }

    /// The word `name`, or `no word "x" in the book; add it to "words" with its unit and meaning`.
    pub fn word(&self, name: &str) -> Result<&Word> {
        todo!("task book: {name}")
    }
}
