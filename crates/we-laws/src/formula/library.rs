//! All formulas of a book, compiled.
use super::row::{FormulaRow, Group, Status};
use crate::error::{LawsError, Result};
use crate::expr::{Code, Stop};
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use std::collections::BTreeMap;

/// The place of a formula in its [`Library`]. Never saved: a save names formulas by id.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FormulaId(pub u32);

/// What a caller must give and what comes back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub inputs: Vec<(String, Dim)>,
    pub out: Dim,
}

/// The range of one input.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Limit {
    pub lo: f64,
    pub hi: f64,
}

#[derive(Clone, Debug)]
pub struct Formula {
    pub row: FormulaRow,
    pub signature: Signature,
    pub limits: Vec<Limit>,
    pub code: Code,
    /// Operations with those of all called formulas counted in.
    pub cost: usize,
}

/// The answer of [`Library::calc`].
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub id: String,
    pub title: String,
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub status: Status,
    pub valid: String,
    /// `M: 1e-17..inf kg` for each input.
    pub ranges: Vec<String>,
    pub sources: Vec<String>,
    /// The kept formula behind an alias.
    pub same_as: Option<String>,
    /// For a member of a group: the quantity, the preferred formula and why.
    pub group: Option<Group>,
    /// Constants of the formula that the world replaced: `g = 3.71`.
    pub world: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Library {
    /// Sorted by id.
    formulas: Vec<Formula>,
    groups: Vec<Group>,
    /// Names and new values of the constants the world replaced, by formula id.
    replaced: BTreeMap<String, Vec<(String, f64)>>,
}

impl Library {
    /// Compiles all rows (`lang.load`, `World.__init__`: the loop over `LIB`). A row that is refused is left out
    /// and named in the second part of the result, and so is every row that calls it.
    ///
    /// * A constant whose name and unit are also in `world` takes the value of the world.
    /// * Formulas may call formulas (an alias calls the kept one). A circle is refused: `calls itself`. A cost above
    ///   `expr::code::MAX_COST` is refused.
    /// * The unit of the result must be the declared one: `unit is m, declared s`. Two rows with one id are the
    ///   caller's fault ([`crate::Sources`] refuses them earlier); here the second is refused too.
    /// * The members of a group must exist; else the group is refused, under `group <quantity>`.
    pub fn build(
        units: &Units,
        rows: Vec<FormulaRow>,
        groups: Vec<Group>,
        world: &BTreeMap<String, Quantity>,
    ) -> (Library, Vec<(String, LawsError)>) {
        todo!(
            "task formula: {units:?} {} {} {world:?}",
            rows.len(),
            groups.len()
        )
    }

    pub fn len(&self) -> usize {
        self.formulas.len()
    }
    pub fn is_empty(&self) -> bool {
        self.formulas.is_empty()
    }
    pub fn formulas(&self) -> &[Formula] {
        &self.formulas
    }
    /// The formula with this id.
    pub fn find(&self, id: &str) -> Option<(FormulaId, &Formula)> {
        let i = self
            .formulas
            .binary_search_by(|f| f.row.id.as_str().cmp(id))
            .ok()?;
        Some((FormulaId(u32::try_from(i).ok()?), self.formulas.get(i)?))
    }
    /// The formula at a place; None only for a place of another library.
    pub fn at(&self, id: FormulaId) -> Option<&Formula> {
        self.formulas.get(usize::try_from(id.0).ok()?)
    }

    /// A [`Stop`] in words: a [`crate::Gap`] for a range, `cannot be computed: <operation>` else.
    pub fn explain(&self, stop: Stop) -> LawsError {
        todo!("task formula: {stop:?}")
    }

    /// `we laws calc`: the value of one formula for inputs with units.
    ///
    /// Inputs that are missing, unknown or in a wrong unit are refused with the list of what is needed; an unknown
    /// id names up to five ids that contain a part of it. A value outside a range is a gap. A plain number is taken
    /// only for an input whose unit is 1: `M needs a unit: kg`.
    pub fn calc(
        &self,
        units: &Units,
        id: &str,
        given: &BTreeMap<String, Quantity>,
    ) -> Result<Answer> {
        todo!("task formula: {units:?} {id} {given:?}")
    }
}
