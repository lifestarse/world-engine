//! The worked examples of the formulas.
use super::library::{Formula, Library};
use crate::error::LawsError;

/// Runs every worked example of `f` (end of `check` in check.py): `example 1: computed 2, source says 3` if it is off by
/// more than its tolerance, relative to the larger of |out| and 1e-300.
///
/// The examples belong to the constants of the row itself. For a library in which the world replaced a constant
/// of `f`, or of a formula it calls, they say nothing: use a library built with an empty world.
pub fn faults(lib: &Library, f: &Formula) -> Vec<LawsError> {
    todo!("task formula: {} {}", lib.len(), f.row.id)
}
