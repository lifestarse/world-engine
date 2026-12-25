//! Test support: a store with injected read failures.
use std::cell::Cell;
use we_core::canon::Versions;
use we_core::id::EventSeq;
use we_core::record::{EventStore, Head, MemStore, Row, SnapshotWrite, StoreError};

/// A store whose log and list of kept snapshots cannot be read while `broken` is set;
/// writing still works.
#[derive(Default)]
pub struct Unreadable {
    inner: MemStore,
    pub broken: Cell<bool>,
}

impl Unreadable {
    fn check(&self) -> Result<(), StoreError> {
        if self.broken.get() {
            return Err(StoreError::Io("injected read failure".into()));
        }
        Ok(())
    }
}

impl EventStore for Unreadable {
    fn head(&self) -> Head {
        self.inner.head()
    }
    fn append(
        &mut self,
        rows: &[Row],
        snapshot: Option<&SnapshotWrite>,
    ) -> Result<Head, StoreError> {
        self.inner.append(rows, snapshot)
    }
    fn rows(&self, from: EventSeq, to: EventSeq) -> Result<Vec<Row>, StoreError> {
        self.check()?;
        self.inner.rows(from, to)
    }
    fn current_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.current_snapshot()
    }
    fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.kept_snapshot(seq)
    }
    fn kept_seqs(&self) -> Result<Vec<EventSeq>, StoreError> {
        self.check()?;
        self.inner.kept_seqs()
    }
    fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), StoreError> {
        self.inner.put_checkpoint(seq, bytes)
    }
    fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.checkpoint(seq)
    }
    fn anchor(&self) -> Result<Option<Head>, StoreError> {
        self.inner.anchor()
    }
    fn manifest(&self) -> Result<Option<Versions>, StoreError> {
        self.inner.manifest()
    }
}
