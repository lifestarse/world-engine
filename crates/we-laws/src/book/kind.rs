//! Kinds: anything that is kept.
use crate::error::Result;
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The smallest amount the ledger knows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Grain {
    /// 2^-100 kg: kinds counted in kg.
    Mass,
    /// 2^-64 of its unit: joules and all other kinds.
    Fine,
}

impl Grain {
    /// Grains in one unit.
    pub fn per_unit(self) -> f64 {
        match self {
            Grain::Mass => 1_267_650_600_228_229_401_496_703_205_376.0,
            Grain::Fine => 18_446_744_073_709_551_616.0,
        }
    }
    /// The most that one store can hold: 2^191 - 1 grains. A larger amount is refused by name.
    pub fn most(self) -> f64 {
        we_core::math::powi(2.0, 191) / self.per_unit()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Kind {
    pub id: String,
    /// What it is counted in.
    pub dim: Dim,
    pub grain: Grain,
    /// kg of one unit; 1 for a kind counted in kg, 0 for one without mass.
    pub kg: f64,
    /// What one unit consists of; shares of the mass for a kind counted in kg. May be negative (a debt).
    pub of: BTreeMap<String, f64>,
    /// Energy content of one unit at 298.15 K, J (`h_` of kernel.py: for other kinds times `kg`).
    pub h: f64,
    /// J per K and unit (`c_`). 0: it holds no heat.
    pub c_p: f64,
    pub gas: bool,
    /// kg per mol; there for every gas.
    pub molar: Option<f64>,
    /// The smallest amount that matters, in its unit.
    pub notice: Option<f64>,
    pub tags: BTreeSet<String>,
}

/// Keys of a kind that are no tags. A tag must have another name: a tag `gas` is meant by the key.
pub const KEYS: [&str; 12] = [
    "of", "h", "c_p", "gas", "M", "unit", "whole", "kg", "notice", "src", "source", "tags",
];

impl Kind {
    /// Reads one kind (the loop over `s.sub` in `World.__init__`). Each name in the list `tags` is a tag and also a key that may be
    /// given (`"money": 1`), as in the prototype; a tag that is a word of [`KEYS`] is refused.
    ///
    /// Refused: `its composition adds up to 0.900` (kg kinds, off by more than 1e-3); a missing `of`; a heat content above
    /// c^2, if `light` (the `c` of the world) is given: `holds 1e+18 J/kg, more than its mass is worth (8.99e+16 J/kg)`;
    /// `h` not in J kg^-1, `c_p` not in J kg^-1 K^-1 or negative, `M` not in kg mol^-1 or not above 0, `kg` not in kg or negative,
    /// `notice` not in its unit or not above 0; a gas without `M`, or one not counted in kg; a name with a dot, or one
    /// that is a word of `words` (a store and a state of one name: `is also a word`).
    /// `whole: true` is `not_yet("whole (counted kinds)")`.
    ///
    /// The prototype checks none of the units of h, c_p and M; a wrong one would be read silently.
    pub fn read(
        units: &Units,
        words: &BTreeMap<String, super::Word>,
        light: Option<&Quantity>,
        id: &str,
        v: &Value,
    ) -> Result<Kind> {
        todo!("task book: {units:?} {} {light:?} {id} {v}", words.len())
    }
}
