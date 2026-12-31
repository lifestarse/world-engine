//! The record: an append-only, hash-chained event log with snapshots, kept save points, history
//! checkpoints, a version manifest and branches (ARCHITECTURE.md 5.5, spec s02 3.2).
//!
//! * Chain: `hash = BLAKE2b-128(prev_hash || canonical_json({seq, at, body}))`, genesis prev = zeros.
//! * A head anchor is stored outside the log (tmp file, fsync, rename) and only moves forward.
//! * Snapshots are hashed over their uncompressed canonical JSON bytes (fixes s02 7.3, 7.4).
//! * Rollback appends a `Branch` row and a `Snapshot` row; nothing is ever deleted; `on_line(seq)`
//!   tells whether a row belongs to the live branch.
//! * Checkpoints are keyed by the seq of their row, i.e. `(scope, year, seq)`, so a new branch can
//!   checkpoint a year an abandoned branch already used (fixes s02 7.2).

use crate::canon::{self, hash128, hash128_chain, CanonError, Hash128, Versions};
use crate::event::{Event, Scope};
use crate::id::EventSeq;
use crate::time::Instant;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Everything that can be a row of the log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowBody {
    /// Domain events of all crates.
    Event(Event),
    /// Mark of a stored world snapshot.
    Snapshot {
        hash: Hash128,
        kept: bool,
    },
    /// Mark of a history checkpoint (bytes stored under the seq of this row).
    Checkpoint {
        scope: Scope,
        year: i64,
        hash: Hash128,
    },
    Identity(crate::ledger::IdentityRow),
    Edit(crate::ledger::EditRow),
    Rollup(crate::ledger::RollupRow),
    Seal {
        at: Instant,
    },
    /// Rollback: continue from a kept snapshot.
    Branch {
        to: EventSeq,
    },
    Manifest(Versions),
}

impl RowBody {
    /// The snake_case tag of the variant.
    pub fn tag(&self) -> &'static str {
        match self {
            RowBody::Event(_) => "event",
            RowBody::Snapshot { .. } => "snapshot",
            RowBody::Checkpoint { .. } => "checkpoint",
            RowBody::Identity(_) => "identity",
            RowBody::Edit(_) => "edit",
            RowBody::Rollup(_) => "rollup",
            RowBody::Seal { .. } => "seal",
            RowBody::Branch { .. } => "branch",
            RowBody::Manifest(_) => "manifest",
        }
    }
    /// Rows the ledger reduces over (identity, edit, rollup, seal).
    pub fn is_ledger(&self) -> bool {
        matches!(
            self,
            RowBody::Identity(_) | RowBody::Edit(_) | RowBody::Rollup(_) | RowBody::Seal { .. }
        )
    }
}

/// One committed row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub seq: EventSeq,
    pub at: Instant,
    pub body: RowBody,
    pub hash: Hash128,
}

#[derive(Serialize)]
struct Hashed<'a> {
    seq: EventSeq,
    at: Instant,
    body: &'a RowBody,
}

impl Row {
    /// Chain link of a row: `BLAKE2b-128(prev || canon({seq, at, body}))`.
    pub fn link(
        prev: Hash128,
        seq: EventSeq,
        at: Instant,
        body: &RowBody,
    ) -> Result<Hash128, CanonError> {
        let bytes = canon::to_canon_bytes(&Hashed { seq, at, body })?;
        Ok(hash128_chain(prev, &bytes))
    }
    /// A row chained to `prev`.
    pub fn chained(
        prev: Hash128,
        seq: EventSeq,
        at: Instant,
        body: RowBody,
    ) -> Result<Row, CanonError> {
        let hash = Row::link(prev, seq, at, &body)?;
        Ok(Row {
            seq,
            at,
            body,
            hash,
        })
    }
    /// Does this row chain correctly to `prev`?
    pub fn check(&self, prev: Hash128) -> bool {
        Row::link(prev, self.seq, self.at, &self.body).is_ok_and(|h| h == self.hash)
    }
}

/// Last committed row: seq 0 + ZERO for an empty log.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Head {
    pub seq: EventSeq,
    pub hash: Hash128,
}

impl Head {
    pub const EMPTY: Head = Head {
        seq: EventSeq(0),
        hash: Hash128::ZERO,
    };
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum StoreError {
    #[error("io: {0}")]
    Io(String),
    #[error("corrupt store: {0}")]
    Corrupt(String),
    #[error("chain broken at {0}")]
    ChainBroken(EventSeq),
    #[error("stale seq: expected {expected}, got {got}")]
    StaleSeq { expected: EventSeq, got: EventSeq },
    #[error("read-only: {0}")]
    ReadOnly(String),
    #[error("store is locked by another writer")]
    Locked,
    #[error("{0} is not a kept save point")]
    NotKept(EventSeq),
    #[error("rollback across the sealed boundary is impossible")]
    BeforeSeal,
    #[error("manifest missing")]
    ManifestMissing,
    #[error("version mismatch: store has {found:?}")]
    VersionMismatch { found: Versions },
}

impl From<CanonError> for StoreError {
    fn from(e: CanonError) -> StoreError {
        StoreError::Corrupt(e.to_string())
    }
}

/// A snapshot written in the same atomic commit as rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotWrite {
    /// Canonical JSON bytes of the state.
    pub bytes: Vec<u8>,
    /// Keep as an immutable save point (rollback target).
    pub keep: bool,
}

/// Storage backend. Implementations must make append atomic (rows + optional snapshot in one commit)
/// and must refuse UPDATE/DELETE semantics by construction.
pub trait EventStore {
    fn head(&self) -> Head;
    /// Append rows chained to the current head. If `snapshot` is given, the last row must be its
    /// `Snapshot` mark; the bytes become the current snapshot (and a kept one under that row's seq).
    fn append(
        &mut self,
        rows: &[Row],
        snapshot: Option<&SnapshotWrite>,
    ) -> Result<Head, StoreError>;
    /// Rows with seq in [from, to_inclusive], clamped to the log.
    fn rows(&self, from: EventSeq, to_inclusive: EventSeq) -> Result<Vec<Row>, StoreError>;
    /// Canonical JSON bytes of the current snapshot.
    fn current_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError>;
    fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError>;
    fn kept_seqs(&self) -> Result<Vec<EventSeq>, StoreError>;
    /// Insert-once for seqs already in the log; a seq above the head (not yet referenced) may be overwritten.
    fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), StoreError>;
    fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError>;
    /// External head anchor. Err(Corrupt) if it exists but is malformed.
    fn anchor(&self) -> Result<Option<Head>, StoreError>;
    fn manifest(&self) -> Result<Option<Versions>, StoreError>;
    /// Set when the anchor could not be written, or the current snapshot not put in place, after a durable
    /// commit; both catch up on the next write. A store that is opened read-only says what its files show.
    fn anchor_lag(&self) -> Option<String> {
        None
    }
    /// On: the next appends return when their rows are written to the log, and the sync goes on behind: a killed program
    /// loses none of them, a machine that loses its power can lose the last. Off, as every store begins: an append returns
    /// when its rows and all before them are durable.
    fn write_behind(&mut self, _on: bool) {}
}

/// Checks every store performs before writing anything.
fn validate_append(
    head: Head,
    rows: &[Row],
    snapshot: Option<&SnapshotWrite>,
) -> Result<(), StoreError> {
    let Some(first) = rows.first() else {
        return if snapshot.is_some() {
            Err(StoreError::Corrupt("snapshot without its mark row".into()))
        } else {
            Ok(())
        };
    };
    if first.seq != head.seq.next() {
        return Err(StoreError::StaleSeq {
            expected: head.seq.next(),
            got: first.seq,
        });
    }
    let mut prev = head.hash;
    let mut seq = head.seq;
    for r in rows {
        seq = seq.next();
        if r.seq != seq || !r.check(prev) {
            return Err(StoreError::ChainBroken(r.seq));
        }
        if matches!(r.body, RowBody::Manifest(_)) && r.seq != EventSeq(1) {
            return Err(StoreError::Corrupt("manifest row only as row 1".into()));
        }
        prev = r.hash;
    }
    if let Some(s) = snapshot {
        match rows.last().map(|r| &r.body) {
            Some(RowBody::Snapshot { hash, kept })
                if *hash == hash128(&s.bytes) && *kept == s.keep => {}
            _ => {
                return Err(StoreError::Corrupt(
                    "snapshot does not match its mark row".into(),
                ))
            }
        }
    }
    Ok(())
}

fn manifest_rows(rows: &[Row]) -> Option<&Versions> {
    rows.iter().find_map(|r| match &r.body {
        RowBody::Manifest(v) => Some(v),
        _ => None,
    })
}

// ------------------------------------------------------------------------------------- MemStore

#[derive(Clone, Debug, PartialEq, Default)]
enum AnchorState {
    #[default]
    Empty,
    Head(Head),
    Malformed,
    Missing,
}

/// Volatile store for tests and headless runs. Includes fault-injection and tampering hooks
/// (for tests of commit failure and verification).
#[derive(Clone, Debug, Default)]
pub struct MemStore {
    rows: Vec<Row>,
    current: Option<Vec<u8>>,
    kept: BTreeMap<EventSeq, Vec<u8>>,
    checkpoints: BTreeMap<EventSeq, Vec<u8>>,
    anchor: AnchorState,
    manifest: Option<Versions>,
    fail_appends: u32,
    fail_anchor: u32,
    anchor_lag: Option<String>,
}

impl MemStore {
    pub fn new() -> MemStore {
        MemStore::default()
    }
    /// A store created with a manifest (like `DirStore::create`).
    pub fn with_manifest(v: Versions) -> MemStore {
        MemStore {
            manifest: Some(v),
            ..MemStore::default()
        }
    }
    /// The next `n` appends fail with `Io` before writing anything.
    pub fn fail_next_appends(&mut self, n: u32) {
        self.fail_appends = n;
    }
    /// The next `n` anchor writes fail after the rows are durable.
    pub fn fail_next_anchor_writes(&mut self, n: u32) {
        self.fail_anchor = n;
    }
    /// Tamper with a committed row (tests of verification).
    pub fn tamper_row(&mut self, seq: EventSeq, f: impl FnOnce(&mut Row)) {
        if let Some(r) = self.rows.iter_mut().find(|r| r.seq == seq) {
            f(r);
        }
    }
    pub fn tamper_kept(&mut self, seq: EventSeq, bytes: Option<Vec<u8>>) {
        match bytes {
            Some(b) => {
                self.kept.insert(seq, b);
            }
            None => {
                self.kept.remove(&seq);
            }
        }
    }
    pub fn tamper_current(&mut self, bytes: Option<Vec<u8>>) {
        self.current = bytes;
    }
    pub fn tamper_checkpoint(&mut self, seq: EventSeq, bytes: Option<Vec<u8>>) {
        match bytes {
            Some(b) => {
                self.checkpoints.insert(seq, b);
            }
            None => {
                self.checkpoints.remove(&seq);
            }
        }
    }
    pub fn set_anchor(&mut self, a: Option<Head>) {
        self.anchor = a.map_or(AnchorState::Missing, AnchorState::Head);
    }
    pub fn set_anchor_malformed(&mut self) {
        self.anchor = AnchorState::Malformed;
    }
    pub fn set_manifest(&mut self, v: Option<Versions>) {
        self.manifest = v;
    }
    /// Drop rows above `seq` (simulates a log rolled back behind the anchor's back).
    pub fn truncate(&mut self, seq: EventSeq) {
        self.rows.retain(|r| r.seq <= seq);
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl EventStore for MemStore {
    fn head(&self) -> Head {
        self.rows.last().map_or(Head::EMPTY, |r| Head {
            seq: r.seq,
            hash: r.hash,
        })
    }
    fn append(
        &mut self,
        rows: &[Row],
        snapshot: Option<&SnapshotWrite>,
    ) -> Result<Head, StoreError> {
        if self.fail_appends > 0 {
            self.fail_appends -= 1;
            return Err(StoreError::Io("injected append failure".into()));
        }
        validate_append(self.head(), rows, snapshot)?;
        if let (Some(v), Some(m)) = (manifest_rows(rows), &self.manifest) {
            if v != m {
                return Err(StoreError::VersionMismatch { found: m.clone() });
            }
        }
        if rows.is_empty() {
            return Ok(self.head());
        }
        if let Some(v) = manifest_rows(rows) {
            self.manifest = Some(v.clone());
        }
        self.rows.extend_from_slice(rows);
        if let (Some(s), Some(last)) = (snapshot, rows.last()) {
            self.current = Some(s.bytes.clone());
            if s.keep {
                self.kept.insert(last.seq, s.bytes.clone());
            }
        }
        let head = self.head();
        if self.fail_anchor > 0 {
            self.fail_anchor -= 1;
            self.anchor_lag = Some("injected anchor write failure".into());
        } else if matches!(self.anchor, AnchorState::Empty | AnchorState::Head(_)) {
            self.anchor = AnchorState::Head(head);
            self.anchor_lag = None;
        }
        Ok(head)
    }
    fn rows(&self, from: EventSeq, to_inclusive: EventSeq) -> Result<Vec<Row>, StoreError> {
        // The rows stand in the order of their numbers, and a log is read in many pieces.
        let first = self.rows.partition_point(|r| r.seq < from);
        let end = self.rows.partition_point(|r| r.seq <= to_inclusive);
        Ok(self
            .rows
            .get(first..end)
            .map_or_else(Vec::new, <[Row]>::to_vec))
    }
    fn current_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.current.clone())
    }
    fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.kept.get(&seq).cloned())
    }
    fn kept_seqs(&self) -> Result<Vec<EventSeq>, StoreError> {
        Ok(self.kept.keys().copied().collect())
    }
    fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), StoreError> {
        if seq <= self.head().seq {
            if let Some(old) = self.checkpoints.get(&seq) {
                if old.as_slice() != bytes {
                    return Err(StoreError::Corrupt(format!(
                        "checkpoint at {seq} already exists"
                    )));
                }
                return Ok(());
            }
        }
        self.checkpoints.insert(seq, bytes.to_vec());
        Ok(())
    }
    fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.checkpoints.get(&seq).cloned())
    }
    fn anchor(&self) -> Result<Option<Head>, StoreError> {
        match &self.anchor {
            AnchorState::Empty => Ok(Some(Head::EMPTY)),
            AnchorState::Head(h) => Ok(Some(*h)),
            AnchorState::Missing => Ok(None),
            AnchorState::Malformed => Err(StoreError::Corrupt("anchor malformed".into())),
        }
    }
    fn manifest(&self) -> Result<Option<Versions>, StoreError> {
        Ok(self.manifest.clone())
    }
    fn anchor_lag(&self) -> Option<String> {
        self.anchor_lag.clone()
    }
}

/// A store shared by several `Record`s in one thread (tests of concurrent writers, read views).
#[derive(Debug, Default)]
pub struct Shared<S>(pub Rc<RefCell<S>>);

impl<S> Clone for Shared<S> {
    fn clone(&self) -> Self {
        Shared(Rc::clone(&self.0))
    }
}

impl<S> Shared<S> {
    pub fn new(s: S) -> Shared<S> {
        Shared(Rc::new(RefCell::new(s)))
    }
}

// ------------------------------------------------------------------------------------- DirStore

/// Rows per log segment file: segment k holds seqs `k * SEGMENT_ROWS + 1 ..= (k + 1) * SEGMENT_ROWS`.
pub const SEGMENT_ROWS: u64 = 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnchorFile {
    seq: u64,
    head: String,
}

/// Durable store: a directory with `log/NNNNNN.jsonl` segments (one canonical JSON row per line),
/// `head.anchor`, `snapshot.json`, `kept/<seq>.json`, `checkpoints/<seq>.json`, `manifest.json`.
/// Anchor and manifest are written tmp + fsync + rename. A second writer on the same directory is
/// refused: the `lock` file holds an OS advisory lock (flock / LockFileEx) for the life of the
/// writer, released by the OS when the process dies, so a crash never needs a manual `break_lock`.
///
/// **Atomic commits.** Every `append` ends with a commit marker line `#commit <seq> <hash>` after
/// its last row (in that row's segment), written and fsynced with the rows. Recovery and every open
/// take the last marker as the head: complete rows after it (a batch whose final flush never
/// happened, whole or in part, across segments too) are not part of the log and are truncated on
/// the next writable open, so a multi-row transaction is all or nothing.
///
/// Commit order: snapshot files, rows + marker (fsync), snapshot rename, anchor; an interrupted
/// commit is repaired on the next writable open (uncommitted suffix truncated, orphans removed). A
/// snapshot rename that failed is finished before the next append touches any file, and that append is
/// refused while it cannot be, so the pending file of a commit is never overwritten by the next one.
#[derive(Debug)]
pub struct DirStore {
    dir: PathBuf,
    head: Head,
    read_only: bool,
    /// The open, OS-locked lock file of a writer (None when read-only).
    lock: Option<std::fs::File>,
    anchor_lag: Option<String>,
    /// Read-only stores: the anchor as it was before the log was scanned. The writer makes rows durable before it
    /// moves the anchor, so this one is never ahead of the head that was found after it.
    anchor_read: Option<Head>,
    /// Whether appends leave the sync to `behind` (`write_behind`).
    ahead_of_disk: bool,
    behind: Option<behind::Behind>,
}

/// One parsed segment: its complete rows and its last commit marker (the seq it names and the byte
/// offset just after the marker line). A torn last line is ignored here and truncated on repair.
struct SegScan {
    rows: Vec<Row>,
    last_commit: Option<(EventSeq, u64)>,
}

const COMMIT_PREFIX: &[u8] = b"#commit ";

// --------------------------------------------------------------------------------------- Record

/// A checkpoint mark found in the log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckpointMark {
    pub seq: EventSeq,
    pub scope: Scope,
    pub year: i64,
    pub hash: Hash128,
}

#[derive(Clone, Debug, Default)]
struct Index {
    /// (seq of the Branch row, its target), ascending.
    branches: Vec<(EventSeq, EventSeq)>,
    last_snapshot: Option<(EventSeq, Hash128)>,
    kept: BTreeMap<EventSeq, Hash128>,
    checkpoints: Vec<CheckpointMark>,
    seals: Vec<(EventSeq, Instant)>,
    manifest: Option<Versions>,
    ledger_seq: EventSeq,
    last_at: Instant,
}

/// Result of `Record::verify`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerifyReport {
    pub ok: bool,
    /// Rows that chained correctly.
    pub rows: u64,
    pub first_bad: Option<EventSeq>,
    pub problems: Vec<VerifyProblem>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifyProblem {
    ChainBroken,
    AnchorMismatch,
    AnchorMalformed,
    SnapshotHash,
    KeptMissing,
    BranchTarget,
    ManifestMismatch,
    ManifestMissing,
}

/// Rows read per store call while scanning.
const SCAN_CHUNK: u64 = SEGMENT_ROWS;

/// The rows of a commit that is not written yet: so many before the pending ones, and so many pending ones.
#[derive(Default)]
struct Built {
    rows: Vec<Row>,
    before: usize,
    waited: usize,
}

/// The record: pending rows, chain hashing, commit, snapshots, branches, verification (s02 3.2).
#[derive(Debug)]
pub struct Record<S: EventStore> {
    store: S,
    head: Head,
    pending: Vec<(Instant, RowBody)>,
    read_only: Option<String>,
    index: Index,
}

#[cfg(test)]
mod tests;

mod store_files;

mod behind;
use store_files::*;

mod durable_store;

mod log_operations;
