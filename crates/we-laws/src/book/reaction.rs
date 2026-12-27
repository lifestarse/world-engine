//! Reactions and changes of phase.
use super::Kind;
use crate::error::Result;
use crate::quantity::Quantity;
use crate::unit::Units;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq)]
pub struct Reaction {
    pub id: String,
    /// Units of each kind for one unit of turnover; negative: used up.
    pub turn: BTreeMap<String, f64>,
    /// The laws that drive it.
    pub by: BTreeSet<String>,
    pub num: BTreeMap<String, Quantity>,
    /// What is kept when elements change; None: every element.
    pub keeps: Option<BTreeSet<String>>,
    /// It may run backwards.
    pub reverse: bool,
}

impl Reaction {
    /// Reads one reaction (the loop over `s.react` in `World.__init__`). Keys: id by turn num keeps reverse src source.
    /// Messages start with `reaction <id>`, except the balance, which starts with the id alone.
    ///
    /// Refused: no `by`, or a law in it that is not among `laws`: `say with "by" which laws drive it (x, y)`;
    /// `unknown kind x`; nothing used up; an amount of 0; an unbalanced element (off by more than 2e-3, and named in `keeps` if that is given)
    /// or mass (off by more than 2e-3 of the largest part): `does not keep: Pb +1, Ra -1, mass +0.2`, sorted by name.
    pub fn read(
        units: &Units,
        kinds: &BTreeMap<String, Kind>,
        laws: &BTreeSet<String>,
        v: &Value,
    ) -> Result<Reaction> {
        todo!("task book: {units:?} {} {} {v}", kinds.len(), laws.len())
    }

    /// Energy content used up per unit of turnover, J (`q` of a law: minus the sum of turn times h).
    pub fn heat(&self, kinds: &BTreeMap<String, Kind>) -> f64 {
        todo!("task book: {}", kinds.len())
    }
}
