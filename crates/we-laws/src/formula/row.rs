//! One formula as it is written in a file.
use crate::error::Result;
use crate::expr::Expr;
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use serde_json::Value;

/// How much a row is worth (summary of the library; `decided` is only for laws).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Law,
    Fit,
    Model,
    Estimate,
    Decided,
}

impl Status {
    pub const ALL: [(&'static str, Status); 5] = [
        ("law", Status::Law),
        ("fit", Status::Fit),
        ("model", Status::Model),
        ("estimate", Status::Estimate),
        ("decided", Status::Decided),
    ];
    pub fn named(name: &str) -> Option<Status> {
        Status::ALL
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, s)| *s)
    }
    pub fn name(self) -> &'static str {
        Status::ALL
            .iter()
            .find(|(_, s)| *s == self)
            .map_or("?", |(n, _)| n)
    }
}

/// One input with its range; a side that is not given is infinite.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub name: String,
    pub unit: String,
    pub dim: Dim,
    pub min: f64,
    pub max: f64,
    pub desc: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Constant {
    pub name: String,
    pub value: Quantity,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Example {
    /// In the order of [`FormulaRow::inputs`].
    pub inputs: Vec<f64>,
    pub out: f64,
    /// 0.02 if the file does not say (check.py).
    pub rel_tol: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormulaRow {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub expr: Expr,
    /// Sorted by name, so that the order of keys means nothing.
    pub inputs: Vec<Input>,
    pub consts: Vec<Constant>,
    pub out_name: String,
    pub out_unit: String,
    pub out: Dim,
    /// Where it holds, in words.
    pub valid: String,
    /// Title and year of each source, as one text each: `Hatton et al., ... (2019)`.
    pub sources: Vec<String>,
    pub examples: Vec<Example>,
    /// The kept formula, if this row is an alias (`same_as`).
    pub same_as: Option<String>,
}

/// The keys of a formula. The first twelve must be there; `const` is needed only if there are constants; the
/// rest is told to people and read by nobody.
pub const KEYS: [&str; 29] = [
    "id",
    "science",
    "title",
    "kind",
    "status",
    "expr",
    "in",
    "out",
    "valid",
    "source",
    "examples",
    "used_for",
    "const",
    "area",
    "error",
    "as_of",
    "changes",
    "symbols",
    "same_quantity_as",
    "own_expr",
    "same_as",
    "join_check",
    "aliases",
    "params",
    "narrowed",
    "groups",
    "note",
    "presets",
    "period_values",
];

impl FormulaRow {
    /// Reads one row and refuses what check.py `check` refuses without computing: `missing <key>`,
    /// `kind must be value or rate`, `status must be law, fit, model or estimate`, `no source`,
    /// `source without year`, `no worked example`, `never used: <name>` (an input or constant),
    /// `example <i>: inputs differ from in`, `example <i>: <name> outside its own range`; besides an unknown
    /// key at every level (known: [`KEYS`]; an input: unit desc min max; a constant: value
    /// unit source note; out: name unit; a source: title year url doi where note as_of year_note; an example:
    /// in out source rel_tol), a range whose min is above its max, one name as input and constant, a name
    /// with a dot, and an input or constant named like a function of the language.
    ///
    /// All errors carry the id of the row.
    pub fn read(units: &Units, v: &Value) -> Result<FormulaRow> {
        todo!("task formula: {units:?} {v}")
    }
}

/// Formulas that give one quantity by different models; `prefer` is the default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub quantity: String,
    pub members: Vec<String>,
    pub prefer: String,
    pub why: String,
}

impl Group {
    /// Keys: quantity members prefer why. `prefer` must be one of the members.
    pub fn read(v: &Value) -> Result<Group> {
        todo!("task formula: {v}")
    }
}
