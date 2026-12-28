//! A book of laws that is described to a world \[NEW\] (DECISIONS.md 81): the texts of its files stand in one row of the log, the
//! snapshot names that row, and the book itself is derived from it at every opening and rollback.
//!
//! Nothing can be placed under the book yet, so no law acts in the world.
use crate::engine::Engine;
use crate::error::{EngineError, LoadError, RollbackError};
use crate::events::WorldEvent;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use we_core::canon::{hash128, to_canon_bytes, Hash128};
use we_core::id::EventSeq;
use we_core::record::{EventStore, Record, RowBody, StoreError};
use we_laws::run::save;
use we_laws::thing::Thing;
use we_laws::{Book, LawsError, Sources, World};

/// One file of a description, as its author wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LawFile {
    /// Only for messages; no file is opened.
    pub name: String,
    pub text: String,
}

/// What is described to a world: the accepted book, the things it can place, and the law worlds that run under it.
#[derive(Clone, Debug)]
pub struct Described {
    /// The row of the log that holds the texts.
    pub row: EventSeq,
    /// Hash of the files, with their names and in their order.
    pub files: Hash128,
    pub book: Arc<Book>,
    pub things: BTreeMap<String, Thing>,
    /// One law world for each home or placed thing, under a name of its own: the kernel cannot take a thing out again, and a
    /// fault then stops one of them only. Empty in this build.
    pub worlds: BTreeMap<String, World>,
}

/// `Described` in a snapshot (key "described", absent while nothing is described).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DescribedKey {
    row: EventSeq,
    /// The hash of the book says nothing about the things and the names of the files; this one does.
    files: Hash128,
    book: Hash128,
    /// Each law world as the kernel saves it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    worlds: BTreeMap<String, String>,
}

impl Described {
    /// Puts the files together in their order and checks them. The worked examples of the formulas are tested by `we laws check` and
    /// not here. `row` is the row that holds the files.
    fn read(row: EventSeq, files: &[LawFile]) -> Result<Described, LawsError> {
        if files.is_empty() {
            return Err(LawsError::why("no file is given, so nothing is described"));
        }
        let mut sources = Sources::default();
        for f in files {
            sources.add(&f.name, &f.text)?;
        }
        let checked = we_laws::check(&sources, false);
        // Without a book each thing only says that the book has faults; the fault itself is told instead.
        let no_book = checked.book.is_none();
        let mut rows = checked
            .rows
            .iter()
            .filter(|r| !(no_book && r.sort == "thing"));
        if let Some(fault) = rows.find_map(|r| r.faults.first()) {
            return Err(fault.clone());
        }
        let Some(book) = checked.book else {
            return Err(LawsError::why("the book is not accepted"));
        };
        Ok(Described {
            row,
            files: hash_of(files)?,
            book: Arc::new(book),
            things: checked.things,
            worlds: BTreeMap::new(),
        })
    }

    /// What the snapshot holds of it.
    pub(crate) fn key(&self) -> Result<DescribedKey, LawsError> {
        let mut worlds = BTreeMap::new();
        for (name, w) in &self.worlds {
            worlds.insert(name.clone(), save::save(w).map_err(|e| e.at(name))?);
        }
        Ok(DescribedKey {
            row: self.row,
            files: self.files,
            book: self.book.hash,
            worlds,
        })
    }

    /// The description that `key` stands for, from the files of its row.
    fn restore(key: &DescribedKey, files: &[LawFile]) -> Result<Described, String> {
        let found = hash_of(files).map_err(|e| e.to_string())?;
        if found != key.files {
            return Err(format!(
                "its files have the hash {found}, those described have {}",
                key.files
            ));
        }
        let mut d = Described::read(key.row, files).map_err(|e| e.to_string())?;
        if d.book.hash != key.book {
            return Err(format!(
                "its book has the hash {}, the one described has {}",
                d.book.hash, key.book
            ));
        }
        for (name, text) in &key.worlds {
            let w =
                save::load(d.book.clone(), text).map_err(|e| format!("law world {name}: {e}"))?;
            d.worlds.insert(name.clone(), w);
        }
        Ok(d)
    }

    /// The description of a snapshot whose mark is the row `mark`; None without a key. The record is only read, so a refusal leaves
    /// it as it is.
    pub(crate) fn of_snapshot<S: EventStore>(
        record: &Record<S>,
        key: Option<&DescribedKey>,
        mark: EventSeq,
    ) -> Result<Option<Described>, DescribedRefusal> {
        let Some(key) = key else {
            return Ok(None);
        };
        let wrong = |why: String| DescribedRefusal::Row { row: key.row, why };
        // A row after the snapshot, or on a line that was left by a rollback, is not the one that it means.
        let row = match record.on_line_at(key.row, mark) {
            true => record.rows(key.row, key.row)?.into_iter().next(),
            false => None,
        };
        let Some(row) = row else {
            return Err(wrong("is not on the line of this snapshot".into()));
        };
        let event = match &row.body {
            RowBody::Event(ev) => ev
                .decode::<WorldEvent>()
                .map_err(|e| wrong(e.to_string()))?,
            _ => None,
        };
        let Some(WorldEvent::LawsDescribed { files }) = event else {
            return Err(wrong("describes no laws".into()));
        };
        Described::restore(key, &files).map(Some).map_err(wrong)
    }
}

fn hash_of(files: &[LawFile]) -> Result<Hash128, LawsError> {
    match to_canon_bytes(files) {
        Ok(bytes) => Ok(hash128(&bytes)),
        Err(e) => Err(LawsError::why(format!("the files have no hash: {e}"))),
    }
}

/// Why the description of a snapshot is refused; `open` and `rollback` report it as their own error.
#[derive(Debug)]
pub(crate) enum DescribedRefusal {
    Store(StoreError),
    /// The row that the snapshot names is not the one that was described.
    Row {
        row: EventSeq,
        why: String,
    },
}

impl From<StoreError> for DescribedRefusal {
    fn from(e: StoreError) -> DescribedRefusal {
        DescribedRefusal::Store(e)
    }
}

fn refused_row(row: EventSeq, why: &str) -> String {
    format!("the laws described in row {}: {why}", row.0)
}

impl From<DescribedRefusal> for LoadError {
    fn from(r: DescribedRefusal) -> LoadError {
        match r {
            DescribedRefusal::Store(e) => LoadError::Store(e),
            DescribedRefusal::Row { row, why } => LoadError::Snapshot(refused_row(row, &why)),
        }
    }
}

impl From<DescribedRefusal> for RollbackError {
    fn from(r: DescribedRefusal) -> RollbackError {
        match r {
            DescribedRefusal::Store(e) => RollbackError::Store(e),
            DescribedRefusal::Row { row, why } => RollbackError::Snapshot(refused_row(row, &why)),
        }
    }
}

impl<S: EventStore> Engine<S> {
    /// Describes a book of laws to the world: the files are put together in their order, checked (`we_laws::check`) and kept whole in one
    /// row of the log. A second description takes the place of the first.
    ///
    /// `EngineError::Laws` says the first fault; then the world, the record and its pending rows are as before.
    /// `EngineError::Commit` as for every input: when an earlier commit still cannot be retried, nothing was changed.
    pub fn describe(&mut self, files: &[LawFile]) -> Result<(), EngineError> {
        self.refuse_if_degraded().map_err(EngineError::Commit)?;
        // The number that the row gets: it stands behind the pending ones, and a failed commit keeps their order.
        let row = EventSeq(self.record.head().seq.0 + self.record.pending() as u64 + 1);
        self.describe_as(row, files)?;
        self.emit(WorldEvent::LawsDescribed {
            files: files.to_vec(),
        });
        self.commit_input().map_err(EngineError::Commit)
    }

    /// `describe` without the log, for a replay too: `row` is the row that holds the files.
    pub(crate) fn describe_as(
        &mut self,
        row: EventSeq,
        files: &[LawFile],
    ) -> Result<(), EngineError> {
        let described =
            Described::read(row, files).map_err(|e| EngineError::Laws(e.to_string()))?;
        self.described = Some(described);
        Ok(())
    }

    /// What is described to this world; None while nothing is.
    pub fn described(&self) -> Option<&Described> {
        self.described.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(t_air: &str) -> Vec<LawFile> {
        let text = format!(r#"{{"world": {{"T_air": "{t_air}"}}}}"#);
        vec![LawFile {
            name: "book".into(),
            text,
        }]
    }

    #[test]
    fn a_law_world_goes_through_the_key_and_back() {
        let files = files("288.15 K");
        let mut d = Described::read(EventSeq(7), &files).unwrap();
        let empty = serde_json::to_value(d.key().unwrap()).unwrap();
        assert!(empty.get("worlds").is_none(), "{empty}");

        let mut w = World::hosted(d.book.clone(), World::TOLERANCE).unwrap();
        w.tell("kitchen", 287.15).unwrap();
        d.worlds.insert("home".into(), w);
        let key = d.key().unwrap();
        let text = serde_json::to_string(&key).unwrap();
        let read: DescribedKey = serde_json::from_str(&text).unwrap();
        assert_eq!(read, key);
        let back = Described::restore(&read, &files).unwrap();
        assert_eq!(back.worlds.len(), 1);
        assert_eq!(back.key().unwrap(), key);
    }

    #[test]
    fn a_key_with_another_hash_is_refused() {
        let old = files("288.15 K");
        let key = Described::read(EventSeq(7), &old).unwrap().key().unwrap();
        let e = Described::restore(&key, &files("300 K")).unwrap_err();
        assert!(e.starts_with("its files have the hash"), "{e}");
        let key = DescribedKey {
            book: Hash128::ZERO,
            ..key
        };
        let e = Described::restore(&key, &old).unwrap_err();
        assert!(e.starts_with("its book has the hash"), "{e}");
    }
}
