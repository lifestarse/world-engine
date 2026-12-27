//! Files put together: what each file holds, and one set of rows out of several files (`merged` of five.py).
use crate::error::Result;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use we_core::canon::Hash128;

/// What a file turned out to be, by its form.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// A list of formulas.
    Formulas,
    /// An object with `formulas`, and perhaps `about`, `aliases` and `groups`.
    Library,
    /// An object with only keys of a book ([`BOOK_KEYS`]).
    Book,
    /// An object whose values all have `nodes`.
    Things,
    /// An object with only `book`, `things`, `law`, `carrier` and `thing` (the blocks of the design): a book, things by name, one law, carriers by
    /// name, things by name.
    Bundle,
}

/// The keys of a book.
pub const BOOK_KEYS: [&str; 15] = [
    "units",
    "kinds",
    "fields",
    "motions",
    "with_mass",
    "reactions",
    "laws",
    "carriers",
    "checks",
    "cycles",
    "shapes",
    "words",
    "paths",
    "world",
    "law_of_heat",
];

/// One row with the file it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Sourced {
    pub file: String,
    pub value: Value,
}

/// All rows of all files, sorted by id, not yet checked.
#[derive(Clone, Debug, Default)]
pub struct Sources {
    pub(crate) formulas: BTreeMap<String, Sourced>,
    pub(crate) groups: BTreeMap<String, Sourced>,
    /// Rows of the book by their key in the book (`kinds`, `laws`, ...), then by id or name. Settings that have no names
    /// (`fields`, `paths`, `law_of_heat`) stand under an empty name.
    pub(crate) book: BTreeMap<String, BTreeMap<String, Sourced>>,
    pub(crate) things: BTreeMap<String, Sourced>,
    /// Settings that a later file changed: `world g: 3.71 m s^-2 instead of 9.80665 m s^-2`.
    pub(crate) changed: Vec<String>,
}

impl Sources {
    /// Adds the text of one file. It is read strictly ([`crate::json::parse`]); a file that is none of [`FileKind`] is refused, with its unknown keys
    /// if it looks like a book.
    ///
    /// * The same row twice (equal JSON) is one row, and the later file names it. So a file may repeat what the shipped book has, and
    ///   its own rows are still listed under its own name.
    /// * Two different rows with one id are refused: `<sort> <id>: is also in <file>, with other content; choose another id`.
    ///   Nothing is replaced silently.
    /// * `world`, `cycles` and `law_of_heat` are settings: a later file changes them, and [`Sources::changed`] says so. `fields` and `paths` are
    ///   united. `motions` and `with_mass` (named by its store) are rows.
    /// * A row in a list without a text as `id` is refused, with its place in the list. `units` of a book are names with a meaning.
    ///
    /// On an error nothing of the file is taken.
    pub fn add(&mut self, file: &str, text: &str) -> Result<FileKind> {
        todo!("task thing: {file} {text}")
    }

    pub fn changed(&self) -> &[String] {
        &self.changed
    }

    /// Hash of all rows but the things, over canonical JSON (`we_core::canon`). The order of files, rows and keys does not
    /// matter, nor in which file a row stood; `by` of a reaction, `fields`, `paths` and `tags` count as sets.
    pub fn hash(&self) -> Result<Hash128> {
        todo!("task thing")
    }

    /// One key of the book as an object of its rows, for [`crate::book::Settings::read`]: `fields` and `paths` as lists, `law_of_heat` as it is.
    pub(crate) fn settings(&self) -> Map<String, Value> {
        todo!("task thing")
    }
}
