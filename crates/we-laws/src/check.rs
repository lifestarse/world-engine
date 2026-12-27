//! A verdict for every row of a set of files.
use crate::book::Book;
use crate::error::LawsError;
use crate::source::Sources;
use crate::thing::Thing;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct RowReport {
    pub file: String,
    /// `formula`, `group`, `kind`, `law`, `thing` and so on: the key in the book without its plural s; `setting` for the others.
    pub sort: &'static str,
    pub id: String,
    /// Empty: the row is accepted.
    pub faults: Vec<LawsError>,
    /// Allowed, but worth a look.
    pub notes: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Checked {
    /// One entry for each row, sorted by file, sort and id.
    pub rows: Vec<RowReport>,
    /// Only if no row of the formulas and of the book has a fault.
    pub book: Option<Book>,
    /// The things without a fault; empty without a book.
    pub things: BTreeMap<String, Thing>,
}

impl Checked {
    pub fn ok(&self) -> bool {
        self.rows.iter().all(|r| r.faults.is_empty())
    }
    /// The first fault, for callers that want a book or nothing.
    pub fn first_fault(&self) -> Option<&LawsError> {
        self.rows.iter().find_map(|r| r.faults.first())
    }
}

/// Reads and checks everything. Order: units; formulas (with their worked examples if `examples`; these run in a second library whose
/// world is empty, see [`crate::formula::examples::faults`]); settings; kinds; tests on kinds; reactions; carriers; laws; things.
///
/// All faults are found, not only the first. A row that stands on a refused row is told its own fault only: while a kind is
/// refused, a law that names it is reported as `cannot be checked: kind x is refused`, not as reading an unknown kind; the same for formulas, reactions
/// and carriers. Things are read only if the book is accepted; else each says `cannot be checked: the book has faults`.
pub fn check(sources: &Sources, examples: bool) -> Checked {
    todo!("task thing: {} {examples}", sources.formulas.len())
}
