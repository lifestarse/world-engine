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
    Snapshot { hash: Hash128, kept: bool },
    /// Mark of a history checkpoint (bytes stored under the seq of this row).
    Checkpoint { scope: Scope, year: i64, hash: Hash128 },
    Identity(crate::ledger::IdentityRow),
    Edit(crate::ledger::EditRow),
    Rollup(crate::ledger::RollupRow),
    Seal { at: Instant },
    /// Rollback: continue from a kept snapshot.
    Branch { to: EventSeq },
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
        matches!(self, RowBody::Identity(_) | RowBody::Edit(_) | RowBody::Rollup(_) | RowBody::Seal { .. })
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
    pub fn link(prev: Hash128, seq: EventSeq, at: Instant, body: &RowBody) -> Result<Hash128, CanonError> {
        let bytes = canon::to_canon_bytes(&Hashed { seq, at, body })?;
        Ok(hash128_chain(prev, &bytes))
    }
    /// A row chained to `prev`.
    pub fn chained(prev: Hash128, seq: EventSeq, at: Instant, body: RowBody) -> Result<Row, CanonError> {
        let hash = Row::link(prev, seq, at, &body)?;
        Ok(Row { seq, at, body, hash })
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
    pub const EMPTY: Head = Head { seq: EventSeq(0), hash: Hash128::ZERO };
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
    fn append(&mut self, rows: &[Row], snapshot: Option<&SnapshotWrite>) -> Result<Head, StoreError>;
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
}

/// Checks every store performs before writing anything.
fn validate_append(head: Head, rows: &[Row], snapshot: Option<&SnapshotWrite>) -> Result<(), StoreError> {
    let Some(first) = rows.first() else {
        return if snapshot.is_some() {
            Err(StoreError::Corrupt("snapshot without its mark row".into()))
        } else {
            Ok(())
        };
    };
    if first.seq != head.seq.next() {
        return Err(StoreError::StaleSeq { expected: head.seq.next(), got: first.seq });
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
            Some(RowBody::Snapshot { hash, kept }) if *hash == hash128(&s.bytes) && *kept == s.keep => {}
            _ => return Err(StoreError::Corrupt("snapshot does not match its mark row".into())),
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
        MemStore { manifest: Some(v), ..MemStore::default() }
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
        self.rows.last().map_or(Head::EMPTY, |r| Head { seq: r.seq, hash: r.hash })
    }
    fn append(&mut self, rows: &[Row], snapshot: Option<&SnapshotWrite>) -> Result<Head, StoreError> {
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
        Ok(self.rows.iter().filter(|r| r.seq >= from && r.seq <= to_inclusive).cloned().collect())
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
                    return Err(StoreError::Corrupt(format!("checkpoint at {seq} already exists")));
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

impl<S: EventStore> EventStore for Shared<S> {
    fn head(&self) -> Head {
        self.0.borrow().head()
    }
    fn append(&mut self, rows: &[Row], snapshot: Option<&SnapshotWrite>) -> Result<Head, StoreError> {
        self.0.borrow_mut().append(rows, snapshot)
    }
    fn rows(&self, from: EventSeq, to: EventSeq) -> Result<Vec<Row>, StoreError> {
        self.0.borrow().rows(from, to)
    }
    fn current_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.borrow().current_snapshot()
    }
    fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.borrow().kept_snapshot(seq)
    }
    fn kept_seqs(&self) -> Result<Vec<EventSeq>, StoreError> {
        self.0.borrow().kept_seqs()
    }
    fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), StoreError> {
        self.0.borrow_mut().put_checkpoint(seq, bytes)
    }
    fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.borrow().checkpoint(seq)
    }
    fn anchor(&self) -> Result<Option<Head>, StoreError> {
        self.0.borrow().anchor()
    }
    fn manifest(&self) -> Result<Option<Versions>, StoreError> {
        self.0.borrow().manifest()
    }
    fn anchor_lag(&self) -> Option<String> {
        self.0.borrow().anchor_lag()
    }
}

// ------------------------------------------------------------------------------------- DirStore

/// Rows per log segment file: segment k holds seqs `k * SEGMENT_ROWS + 1 ..= (k + 1) * SEGMENT_ROWS`.
pub const SEGMENT_ROWS: u64 = 4096;

fn io_err(e: impl core::fmt::Display) -> StoreError {
    StoreError::Io(e.to_string())
}

fn seg_of(seq: EventSeq) -> u64 {
    (seq.0.max(1) - 1) / SEGMENT_ROWS
}

/// Write `path.tmp`, fsync it, rename over `path`, then fsync the directory (best effort).
fn put_file(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let tmp = path.with_extension(format!(
        "{}tmp",
        path.extension().map(|e| format!("{}.", e.to_string_lossy())).unwrap_or_default()
    ));
    {
        let mut f = std::fs::File::create(&tmp).map_err(io_err)?;
        f.write_all(bytes).map_err(io_err)?;
        f.sync_all().map_err(io_err)?;
    }
    rename_synced(&tmp, path)
}

/// Rename `from` over `to`, then fsync the directory (best effort).
fn rename_synced(from: &Path, to: &Path) -> Result<(), StoreError> {
    std::fs::rename(from, to).map_err(io_err)?;
    if let Some(dir) = to.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

fn read_opt(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(e)),
    }
}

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
}

/// One parsed segment: its complete rows and its last commit marker (the seq it names and the byte
/// offset just after the marker line). A torn last line is ignored here and truncated on repair.
struct SegScan {
    rows: Vec<Row>,
    last_commit: Option<(EventSeq, u64)>,
}

const COMMIT_PREFIX: &[u8] = b"#commit ";

fn commit_line(h: Head) -> Vec<u8> {
    format!("#commit {} {}\n", h.seq.0, h.hash.hex()).into_bytes()
}

impl DirStore {
    fn log_dir(&self) -> PathBuf {
        self.dir.join("log")
    }
    fn segment_path(&self, k: u64) -> PathBuf {
        self.log_dir().join(format!("{k:06}.jsonl"))
    }
    fn anchor_path(&self) -> PathBuf {
        self.dir.join("head.anchor")
    }
    fn snapshot_path(&self) -> PathBuf {
        self.dir.join("snapshot.json")
    }
    fn snapshot_tmp(&self) -> PathBuf {
        self.dir.join("snapshot.json.pending")
    }
    fn kept_path(&self, seq: EventSeq) -> PathBuf {
        self.dir.join("kept").join(format!("{:020}.json", seq.0))
    }
    fn checkpoint_path(&self, seq: EventSeq) -> PathBuf {
        self.dir.join("checkpoints").join(format!("{:020}.json", seq.0))
    }
    fn manifest_path(&self) -> PathBuf {
        self.dir.join("manifest.json")
    }
    fn lock_path(dir: &Path) -> PathBuf {
        dir.join("lock")
    }

    /// Take the writer lock: an exclusive OS advisory lock on `lock` (never deleted, so two
    /// processes can never lock two different files). The pid is written in for diagnostics.
    /// Where the filesystem has no advisory locks, falls back to the pid recorded in the file: a
    /// lock whose process no longer exists (checked on Linux via /proc) is taken over.
    fn acquire(dir: &Path) -> Result<std::fs::File, StoreError> {
        let path = Self::lock_path(dir);
        let mut f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(io_err)?;
        match f.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(StoreError::Locked),
            Err(std::fs::TryLockError::Error(e)) => {
                if e.kind() != std::io::ErrorKind::Unsupported {
                    return Err(io_err(e));
                }
                // No advisory locks here: fall back to the recorded pid.
                let mut text = String::new();
                let _ = std::io::Read::read_to_string(&mut f, &mut text);
                if let Some(pid) = text.lines().find_map(|l| l.strip_prefix("pid ")).and_then(|p| p.trim().parse::<u32>().ok()) {
                    let alive = Path::new("/proc").is_dir() && Path::new(&format!("/proc/{pid}")).exists();
                    if alive && pid != std::process::id() {
                        return Err(StoreError::Locked);
                    }
                    if alive {
                        return Err(StoreError::Locked); // this process already holds it
                    }
                }
            }
        }
        f.set_len(0).map_err(io_err)?;
        let _ = f.write_all(format!("we-core DirStore writer\npid {}\n", std::process::id()).as_bytes());
        let _ = f.sync_all();
        Ok(f)
    }

    /// For tools: clear the lock file if no live writer holds it. With OS locks a crashed writer
    /// never needs this (the OS released its lock); a live writer's lock is never broken
    /// (`Locked`).
    pub fn break_lock(dir: &Path) -> Result<(), StoreError> {
        let path = Self::lock_path(dir);
        let f = match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io_err(e)),
        };
        match f.try_lock() {
            Ok(()) => {
                f.set_len(0).map_err(io_err)?;
                let _ = f.unlock();
                Ok(())
            }
            Err(std::fs::TryLockError::WouldBlock) => Err(StoreError::Locked),
            Err(std::fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Unsupported => {
                f.set_len(0).map_err(io_err)?;
                Ok(())
            }
            Err(std::fs::TryLockError::Error(e)) => Err(io_err(e)),
        }
    }

    /// Create a new store; refuses a directory that already holds one.
    pub fn create(dir: &Path, versions: &Versions) -> Result<DirStore, StoreError> {
        std::fs::create_dir_all(dir).map_err(io_err)?;
        if dir.join("manifest.json").exists() || dir.join("log").exists() {
            return Err(StoreError::Io(format!("a store already exists in {}", dir.display())));
        }
        for sub in ["log", "kept", "checkpoints"] {
            std::fs::create_dir_all(dir.join(sub)).map_err(io_err)?;
        }
        let lock = Self::acquire(dir)?;
        let s = DirStore { dir: dir.to_path_buf(), head: Head::EMPTY, read_only: false, lock: Some(lock), anchor_lag: None };
        put_file(&s.manifest_path(), &canon::to_canon_bytes(versions)?)?;
        s.write_anchor(Head::EMPTY)?;
        Ok(s)
    }

    /// Open an existing store for writing (takes the lock, repairs an interrupted commit).
    pub fn open(dir: &Path) -> Result<DirStore, StoreError> {
        if !dir.join("log").is_dir() {
            return Err(StoreError::Io(format!("no store in {}", dir.display())));
        }
        let lock = Self::acquire(dir)?;
        let mut s = DirStore { dir: dir.to_path_buf(), head: Head::EMPTY, read_only: false, lock: Some(lock), anchor_lag: None };
        match s.recover() {
            Ok(()) => Ok(s),
            Err(e) => Err(e), // Drop releases the lock
        }
    }

    /// Open without the lock and without repairs; every write is refused. `anchor_lag` is read from the
    /// files. Beside a live writer it can be a commit that is just being finished.
    pub fn open_read_only(dir: &Path) -> Result<DirStore, StoreError> {
        if !dir.join("log").is_dir() {
            return Err(StoreError::Io(format!("no store in {}", dir.display())));
        }
        let mut s = DirStore { dir: dir.to_path_buf(), head: Head::EMPTY, read_only: true, lock: None, anchor_lag: None };
        s.head = s.scan_head(false)?;
        s.anchor_lag = s.lag_in_files();
        Ok(s)
    }

    /// What the last durable commit left undone, as the files show it. A missing or malformed anchor is no
    /// lag but damage: `Record::open` and `Record::verify` report it.
    fn lag_in_files(&self) -> Option<String> {
        let mut lag: Vec<String> = Vec::new();
        match self.committed_pending() {
            Ok(Some(_)) => lag.push("snapshot rename pending".into()),
            Ok(None) => {}
            Err(e) => lag.push(format!("pending snapshot unreadable: {e}")),
        }
        if let Ok(Some(a)) = self.anchor() {
            if a.seq < self.head.seq {
                lag.push(format!("anchor at row {}, head at row {}", a.seq.0, self.head.seq.0));
            }
        }
        (!lag.is_empty()).then(|| lag.join("; "))
    }

    fn segments(&self) -> Result<Vec<u64>, StoreError> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(self.log_dir()).map_err(io_err)? {
            let e = e.map_err(io_err)?;
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(stem) = name.strip_suffix(".jsonl") {
                if let Ok(k) = stem.parse::<u64>() {
                    out.push(k);
                }
            }
        }
        out.sort_unstable();
        Ok(out)
    }

    /// Parse a segment: its complete rows and its last commit marker.
    /// Marker lines must name the row just before them (seq and hash), else the segment is corrupt.
    fn read_segment(&self, k: u64) -> Result<SegScan, StoreError> {
        let Some(bytes) = read_opt(&self.segment_path(k))? else {
            return Ok(SegScan { rows: Vec::new(), last_commit: None });
        };
        let complete = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        let mut rows: Vec<Row> = Vec::new();
        let mut last_commit = None;
        let mut offset = 0usize;
        for (i, line) in bytes[..complete].split(|&b| b == b'\n').enumerate() {
            let end = offset + line.len() + 1;
            if offset >= complete {
                break;
            }
            offset = end;
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix(COMMIT_PREFIX) {
                let text = core::str::from_utf8(rest).map_err(|_| StoreError::Corrupt(format!("segment {k} line {}: bad commit marker", i + 1)))?;
                let mut parts = text.split(' ');
                let seq = parts.next().and_then(|s| s.parse::<u64>().ok());
                let hash = parts.next().and_then(Hash128::from_hex);
                let last = rows.last();
                match (seq, hash, last) {
                    (Some(s), Some(h), Some(r)) if r.seq.0 == s && r.hash == h && parts.next().is_none() => {
                        last_commit = Some((EventSeq(s), end as u64));
                    }
                    _ => return Err(StoreError::Corrupt(format!("segment {k} line {}: commit marker does not match its row", i + 1))),
                }
                continue;
            }
            let row: Row = serde_json::from_slice(line)
                .map_err(|e| StoreError::Corrupt(format!("segment {k} line {}: {e}", i + 1)))?;
            let want = EventSeq(k * SEGMENT_ROWS + rows.len() as u64 + 1);
            if row.seq != want {
                return Err(StoreError::Corrupt(format!("segment {k}: expected {want}, found {}", row.seq)));
            }
            rows.push(row);
        }
        Ok(SegScan { rows, last_commit })
    }

    /// The committed head: the row named by the last commit marker of the log. With `repair`,
    /// everything after that marker is removed (torn tail, complete rows of an uncommitted batch,
    /// later segments), so the files hold exactly the committed log.
    fn scan_head(&self, repair: bool) -> Result<Head, StoreError> {
        let segs = self.segments()?;
        if segs.iter().enumerate().any(|(i, &s)| s != i as u64) {
            return Err(StoreError::Corrupt("missing log segment".into()));
        }
        let mut drop_after: Vec<u64> = Vec::new();
        let mut found: Option<(u64, Head, u64)> = None;
        for &k in segs.iter().rev() {
            let scan = self.read_segment(k)?;
            if let Some((seq, end)) = scan.last_commit {
                let row = scan
                    .rows
                    .iter()
                    .find(|r| r.seq == seq)
                    .cloned()
                    .ok_or_else(|| StoreError::Corrupt(format!("segment {k}: commit marker names a missing row")))?;
                found = Some((k, Head { seq: row.seq, hash: row.hash }, end));
                break;
            }
            drop_after.push(k);
        }
        if repair {
            if let Some((k, _, end)) = found {
                let path = self.segment_path(k);
                let len = std::fs::metadata(&path).map_err(io_err)?.len();
                if len > end {
                    let f = std::fs::OpenOptions::new().write(true).open(&path).map_err(io_err)?;
                    f.set_len(end).map_err(io_err)?;
                    f.sync_all().map_err(io_err)?;
                }
            }
            for k in drop_after {
                std::fs::remove_file(self.segment_path(k)).map_err(io_err)?;
            }
        }
        Ok(found.map_or(Head::EMPTY, |(_, h, _)| h))
    }

    fn recover(&mut self) -> Result<(), StoreError> {
        self.head = self.scan_head(true)?;
        self.finish_pending_rename()?;
        // What is still pending now is the orphan of a commit that never happened.
        let tmp = self.snapshot_tmp();
        if tmp.exists() {
            std::fs::remove_file(&tmp).map_err(io_err)?;
        }
        for sub in ["kept", "checkpoints"] {
            let d = self.dir.join(sub);
            std::fs::create_dir_all(&d).map_err(io_err)?;
            for e in std::fs::read_dir(&d).map_err(io_err)? {
                let e = e.map_err(io_err)?;
                let name = e.file_name().to_string_lossy().to_string();
                let seq = name.strip_suffix(".json").and_then(|s| s.parse::<u64>().ok());
                match seq {
                    Some(s) if s <= self.head.seq.0 => {}
                    _ => std::fs::remove_file(e.path()).map_err(io_err)?,
                }
            }
        }
        // Catch the anchor up if a previous anchor write failed after a durable commit.
        if let Ok(Some(a)) = self.anchor() {
            if a.seq < self.head.seq {
                if let Err(e) = self.write_anchor(self.head) {
                    self.anchor_lag = Some(format!("anchor not written: {e}"));
                }
            }
        }
        Ok(())
    }

    /// The bytes of the pending snapshot if it is committed: the last `Snapshot` mark of the log names it,
    /// only the rename to `snapshot.json` is missing. Rows may follow the mark in a store written by a build
    /// that went on after a failed rename. None without a pending file, and for an orphan of a commit that
    /// never happened.
    fn committed_pending(&self) -> Result<Option<Vec<u8>>, StoreError> {
        let Some(bytes) = read_opt(&self.snapshot_tmp())? else { return Ok(None) };
        for k in (0..=seg_of(self.head.seq)).rev() {
            let rows = self.rows(EventSeq(k * SEGMENT_ROWS + 1), EventSeq((k + 1) * SEGMENT_ROWS))?;
            let mark = rows.iter().rev().find_map(|r| match &r.body {
                RowBody::Snapshot { hash, .. } => Some(*hash),
                _ => None,
            });
            if let Some(hash) = mark {
                return Ok((hash == hash128(&bytes)).then_some(bytes));
            }
        }
        Ok(None)
    }

    /// Finish the rename of the last committed snapshot if it is still missing. Needed before the log moves
    /// on: until then the pending file is the only current snapshot, and the next one is written to the
    /// same file.
    fn finish_pending_rename(&self) -> Result<(), StoreError> {
        if self.committed_pending()?.is_some() {
            rename_synced(&self.snapshot_tmp(), &self.snapshot_path())?;
        }
        Ok(())
    }

    fn write_anchor(&self, h: Head) -> Result<(), StoreError> {
        let a = AnchorFile { seq: h.seq.0, head: h.hash.hex() };
        put_file(&self.anchor_path(), &canon::to_canon_bytes(&a)?)
    }

    /// Directory of this store.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for DirStore {
    fn drop(&mut self) {
        // The lock file stays; closing it releases the OS lock. Clear the pid for the fallback.
        if let Some(f) = self.lock.take() {
            let _ = f.set_len(0);
            let _ = f.unlock();
        }
    }
}

impl EventStore for DirStore {
    fn head(&self) -> Head {
        self.head
    }

    fn append(&mut self, rows: &[Row], snapshot: Option<&SnapshotWrite>) -> Result<Head, StoreError> {
        if self.read_only {
            return Err(StoreError::ReadOnly("store opened read-only".into()));
        }
        validate_append(self.head, rows, snapshot)?;
        if rows.is_empty() {
            return Ok(self.head);
        }
        let manifest_row = manifest_rows(rows);
        if let (Some(v), Some(m)) = (manifest_row, self.manifest()?) {
            if *v != m {
                return Err(StoreError::VersionMismatch { found: m });
            }
        }
        self.finish_pending_rename()?;
        let last_seq = rows[rows.len() - 1].seq;
        let mut undo_files: Vec<PathBuf> = Vec::new();
        let mut undo_lens: Vec<(PathBuf, Option<u64>)> = Vec::new();
        let result = (|| -> Result<(), StoreError> {
            if let Some(s) = snapshot {
                let tmp = self.snapshot_tmp();
                undo_files.push(tmp.clone());
                let mut f = std::fs::File::create(&tmp).map_err(io_err)?;
                f.write_all(&s.bytes).map_err(io_err)?;
                f.sync_all().map_err(io_err)?;
                if s.keep {
                    let p = self.kept_path(last_seq);
                    undo_files.push(p.clone());
                    put_file(&p, &s.bytes)?;
                }
            }
            let mut i = 0;
            while i < rows.len() {
                let k = seg_of(rows[i].seq);
                let path = self.segment_path(k);
                let orig = std::fs::metadata(&path).ok().map(|m| m.len());
                undo_lens.push((path.clone(), orig));
                let mut buf = Vec::new();
                while i < rows.len() && seg_of(rows[i].seq) == k {
                    buf.extend_from_slice(&canon::to_canon_bytes(&rows[i])?);
                    buf.push(b'\n');
                    i += 1;
                }
                if i == rows.len() {
                    // The commit point of the whole batch: written with (and after) its last row.
                    let last = &rows[rows.len() - 1];
                    buf.extend_from_slice(&commit_line(Head { seq: last.seq, hash: last.hash }));
                }
                let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(io_err)?;
                f.write_all(&buf).map_err(io_err)?;
                f.sync_all().map_err(io_err)?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            for (p, len) in undo_lens.iter().rev() {
                match len {
                    Some(l) => {
                        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(p) {
                            let _ = f.set_len(*l);
                        }
                    }
                    None => {
                        let _ = std::fs::remove_file(p);
                    }
                }
            }
            for p in &undo_files {
                let _ = std::fs::remove_file(p);
            }
            return Err(e);
        }
        // Rows are durable: the commit happened. What fails from here on is reported as lag.
        let mut lag: Vec<String> = Vec::new();
        if snapshot.is_some() {
            if let Err(e) = std::fs::rename(self.snapshot_tmp(), self.snapshot_path()) {
                // The next append, or recover() on the next open, finishes the rename.
                lag.push(format!("snapshot rename pending: {e}"));
            }
        }
        if let Some(v) = manifest_row {
            if !self.manifest_path().exists() {
                if let Ok(b) = canon::to_canon_bytes(v) {
                    let _ = put_file(&self.manifest_path(), &b);
                }
            }
        }
        let last = &rows[rows.len() - 1];
        self.head = Head { seq: last.seq, hash: last.hash };
        if let Err(e) = self.write_anchor(self.head) {
            lag.push(format!("anchor not written: {e}"));
        }
        self.anchor_lag = (!lag.is_empty()).then(|| lag.join("; "));
        Ok(self.head)
    }

    fn rows(&self, from: EventSeq, to_inclusive: EventSeq) -> Result<Vec<Row>, StoreError> {
        let from = from.max(EventSeq(1));
        let to = to_inclusive.min(self.head.seq);
        if from > to {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity((to.0 - from.0 + 1).min(1 << 16) as usize);
        for k in seg_of(from)..=seg_of(to) {
            let scan = self.read_segment(k)?;
            out.extend(scan.rows.into_iter().filter(|r| r.seq >= from && r.seq <= to));
        }
        if out.len() as u64 != to.0 - from.0 + 1 {
            return Err(StoreError::Corrupt(format!("rows {from}..={to} incomplete")));
        }
        Ok(out)
    }
    /// `snapshot.json`, or the committed snapshot whose rename was interrupted: a read-only store does not
    /// finish the rename (`recover`), so it reads the pending file.
    fn current_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError> {
        match self.committed_pending()? {
            Some(bytes) => Ok(Some(bytes)),
            None => read_opt(&self.snapshot_path()),
        }
    }
    fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        if seq > self.head.seq {
            return Ok(None);
        }
        read_opt(&self.kept_path(seq))
    }
    fn kept_seqs(&self) -> Result<Vec<EventSeq>, StoreError> {
        let mut out = BTreeSet::new();
        let entries = match std::fs::read_dir(self.dir.join("kept")) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err(e)),
        };
        for e in entries {
            let e = e.map_err(io_err)?;
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(s) = name.strip_suffix(".json").and_then(|s| s.parse::<u64>().ok()) {
                if s <= self.head.seq.0 {
                    out.insert(EventSeq(s));
                }
            }
        }
        Ok(out.into_iter().collect())
    }
    fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), StoreError> {
        if self.read_only {
            return Err(StoreError::ReadOnly("store opened read-only".into()));
        }
        let p = self.checkpoint_path(seq);
        if seq <= self.head.seq {
            if let Some(old) = read_opt(&p)? {
                if old != bytes {
                    return Err(StoreError::Corrupt(format!("checkpoint at {seq} already exists")));
                }
                return Ok(());
            }
        }
        put_file(&p, bytes)
    }
    fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        if seq > self.head.seq {
            return Ok(None);
        }
        read_opt(&self.checkpoint_path(seq))
    }
    fn anchor(&self) -> Result<Option<Head>, StoreError> {
        let Some(b) = read_opt(&self.anchor_path())? else { return Ok(None) };
        let a: AnchorFile = serde_json::from_slice(&b).map_err(|_| StoreError::Corrupt("anchor malformed".into()))?;
        let hash = Hash128::from_hex(&a.head).ok_or_else(|| StoreError::Corrupt("anchor malformed".into()))?;
        Ok(Some(Head { seq: EventSeq(a.seq), hash }))
    }
    fn manifest(&self) -> Result<Option<Versions>, StoreError> {
        match read_opt(&self.manifest_path())? {
            None => Ok(None),
            Some(b) => serde_json::from_slice(&b).map(Some).map_err(|e| StoreError::Corrupt(format!("manifest: {e}"))),
        }
    }
    fn anchor_lag(&self) -> Option<String> {
        self.anchor_lag.clone()
    }
}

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

impl Index {
    fn note(&mut self, r: &Row) {
        self.last_at = r.at;
        match &r.body {
            RowBody::Branch { to } => self.branches.push((r.seq, *to)),
            RowBody::Snapshot { hash, kept } => {
                self.last_snapshot = Some((r.seq, *hash));
                if *kept {
                    self.kept.insert(r.seq, *hash);
                }
            }
            RowBody::Checkpoint { scope, year, hash } => {
                self.checkpoints.push(CheckpointMark { seq: r.seq, scope: *scope, year: *year, hash: *hash })
            }
            RowBody::Seal { at } => self.seals.push((r.seq, *at)),
            RowBody::Manifest(v) => {
                if self.manifest.is_none() {
                    self.manifest = Some(v.clone());
                }
            }
            RowBody::Event(_) | RowBody::Identity(_) | RowBody::Edit(_) | RowBody::Rollup(_) => {}
        }
        if r.body.is_ledger() {
            self.ledger_seq = r.seq;
        }
    }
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

/// The record: pending rows, chain hashing, commit, snapshots, branches, verification (s02 3.2).
#[derive(Debug)]
pub struct Record<S: EventStore> {
    store: S,
    head: Head,
    pending: Vec<(Instant, RowBody)>,
    read_only: Option<String>,
    index: Index,
}

impl<S: EventStore> Record<S> {
    /// Open over a store: indexes the log and checks the anchor (problems make the record read-only).
    pub fn open(store: S) -> Result<Record<S>, StoreError> {
        let mut r = Record { head: Head::EMPTY, store, pending: Vec::new(), read_only: None, index: Index::default() };
        r.rebuild()?;
        r.read_only = r.check_anchor();
        Ok(r)
    }

    fn rebuild(&mut self) -> Result<(), StoreError> {
        let head = self.store.head();
        let mut index = Index::default();
        let mut next = EventSeq(1);
        while next <= head.seq {
            let to = EventSeq((next.0 + SCAN_CHUNK - 1).min(head.seq.0));
            for row in self.store.rows(next, to)? {
                if row.seq != next {
                    return Err(StoreError::Corrupt(format!("expected row {next}, found {}", row.seq)));
                }
                index.note(&row);
                next = next.next();
            }
            if next <= to {
                return Err(StoreError::Corrupt(format!("rows missing after {next}")));
            }
        }
        self.index = index;
        self.head = head;
        Ok(())
    }

    fn check_anchor(&self) -> Option<String> {
        match self.store.anchor() {
            Err(_) => Some("anchor unreadable".into()),
            Ok(None) => Some("anchor missing".into()),
            Ok(Some(a)) => {
                if a.seq > self.head.seq {
                    return Some("log rolled back (fewer rows than anchor)".into());
                }
                if a.seq.0 == 0 {
                    return if a.hash == Hash128::ZERO { None } else { Some("anchor unreadable".into()) };
                }
                match self.store.rows(a.seq, a.seq) {
                    Ok(rows) if rows.first().is_some_and(|r| r.hash == a.hash) => None,
                    _ => Some("log does not match anchor".into()),
                }
            }
        }
    }

    pub fn head(&self) -> Head {
        self.head
    }
    pub fn read_only_reason(&self) -> Option<&str> {
        self.read_only.as_deref()
    }
    /// The underlying store.
    pub fn store(&self) -> &S {
        &self.store
    }
    /// Mutable access to the store, for tools and tests; call `refresh` afterwards.
    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }
    pub fn into_store(self) -> S {
        self.store
    }
    /// Failure to write the anchor or to put the snapshot in place after a durable commit, if any (catches
    /// up on the next write). Over a read-only `DirStore`: the same state, read from the files.
    pub fn anchor_lag(&self) -> Option<String> {
        self.store.anchor_lag()
    }
    /// Seq of the last ledger row (identity, edit, rollup, seal) in the log.
    pub fn ledger_seq(&self) -> EventSeq {
        self.index.ledger_seq
    }
    /// Instant of the last committed row (ZERO for an empty log).
    pub fn last_at(&self) -> Instant {
        self.index.last_at
    }

    /// Re-read the head from the store (another writer may have appended). Pending rows are kept.
    pub fn refresh(&mut self) -> Result<Head, StoreError> {
        let h = self.store.head();
        if h != self.head {
            if h.seq > self.head.seq {
                let rows = self.store.rows(self.head.seq.next(), h.seq)?;
                let mut prev = self.head.hash;
                for r in &rows {
                    if !r.check(prev) {
                        return Err(StoreError::ChainBroken(r.seq));
                    }
                    prev = r.hash;
                }
                for r in &rows {
                    self.index.note(r);
                }
                self.head = h;
            } else {
                self.rebuild()?;
            }
        }
        Ok(self.head)
    }

    /// Queue a row (not yet durable).
    pub fn add(&mut self, at: Instant, body: RowBody) {
        self.pending.push((at, body));
    }
    /// Queue events as rows, in order.
    pub fn add_events(&mut self, events: impl IntoIterator<Item = Event>) {
        for e in events {
            self.pending.push((e.at, RowBody::Event(e)));
        }
    }
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
    /// The queued rows, in order (not yet durable).
    pub fn pending_rows(&self) -> &[(Instant, RowBody)] {
        &self.pending
    }
    /// Take the last queued row back out (e.g. after its commit failed). Returns it.
    pub fn take_last_pending(&mut self) -> Option<(Instant, RowBody)> {
        self.pending.pop()
    }
    /// Drop every queued row.
    pub fn clear_pending(&mut self) {
        self.pending.clear();
    }

    /// Rows that a commit would write: manifest (first commit of a stamped store), pending, extra.
    fn build_rows(&self, extra: Option<(Instant, RowBody)>) -> Result<Vec<Row>, StoreError> {
        if self.pending.is_empty() && extra.is_none() {
            return Ok(Vec::new());
        }
        let mut bodies: Vec<(Instant, RowBody)> = Vec::with_capacity(self.pending.len() + 2);
        let has_manifest = self.pending.iter().any(|(_, b)| matches!(b, RowBody::Manifest(_)));
        if self.head.seq.0 == 0 && !has_manifest && self.index.manifest.is_none() {
            if let Some(v) = self.store.manifest()? {
                bodies.push((Instant::ZERO, RowBody::Manifest(v)));
            }
        }
        bodies.extend(self.pending.iter().cloned());
        if let Some(e) = extra {
            bodies.push(e);
        }
        let mut rows = Vec::with_capacity(bodies.len());
        let mut prev = self.head.hash;
        let mut seq = self.head.seq;
        for (at, body) in bodies {
            seq = seq.next();
            let row = Row::chained(prev, seq, at, body)?;
            prev = row.hash;
            rows.push(row);
        }
        Ok(rows)
    }

    fn writable(&self) -> Result<(), StoreError> {
        match &self.read_only {
            Some(r) => Err(StoreError::ReadOnly(r.clone())),
            None => Ok(()),
        }
    }

    fn last_pending_at(&self) -> Instant {
        self.pending.last().map_or(self.index.last_at, |(at, _)| *at)
    }

    fn commit_rows(&mut self, rows: Vec<Row>, snapshot: Option<&SnapshotWrite>) -> Result<Head, StoreError> {
        if rows.is_empty() {
            return Ok(self.head);
        }
        let head = self.store.append(&rows, snapshot)?;
        for r in &rows {
            self.index.note(r);
        }
        self.pending.clear();
        self.head = head;
        Ok(head)
    }

    /// Commit pending rows; optionally store a snapshot in the same atomic write (its `Snapshot` mark
    /// is the last row, dated like the last pending row). On failure seq, head and pending are
    /// restored exactly (nothing in memory moved).
    pub fn commit(&mut self, snapshot: Option<SnapshotWrite>) -> Result<Head, StoreError> {
        self.writable()?;
        let extra = snapshot
            .as_ref()
            .map(|s| (self.last_pending_at(), RowBody::Snapshot { hash: hash128(&s.bytes), kept: s.keep }));
        let rows = self.build_rows(extra)?;
        self.commit_rows(rows, snapshot.as_ref())
    }

    /// Commit pending rows plus a history checkpoint of `scope` at `year`; returns the seq of its mark.
    pub fn checkpoint(&mut self, scope: Scope, year: i64, at: Instant, bytes: &[u8]) -> Result<EventSeq, StoreError> {
        self.writable()?;
        let rows = self.build_rows(Some((at, RowBody::Checkpoint { scope, year, hash: hash128(bytes) })))?;
        let seq = rows.last().map_or(self.head.seq, |r| r.seq);
        self.store.put_checkpoint(seq, bytes)?;
        self.commit_rows(rows, None)?;
        Ok(seq)
    }

    /// The live checkpoint of `scope` with the greatest year <= `year` (latest seq on ties):
    /// `(year, seq, bytes)`, hash-checked.
    pub fn checkpoint_state(&self, scope: Scope, year: i64) -> Result<Option<(i64, EventSeq, Vec<u8>)>, StoreError> {
        let mut best: Option<&CheckpointMark> = None;
        for m in &self.index.checkpoints {
            if m.scope == scope
                && m.year <= year
                && self.on_line_at(m.seq, self.head.seq)
                && best.is_none_or(|b| (m.year, m.seq) > (b.year, b.seq))
            {
                best = Some(m);
            }
        }
        let Some(m) = best else { return Ok(None) };
        let bytes = self.store.checkpoint(m.seq)?.ok_or_else(|| StoreError::Corrupt(format!("checkpoint {} missing", m.seq)))?;
        if hash128(&bytes) != m.hash {
            return Err(StoreError::Corrupt(format!("checkpoint {} hash mismatch", m.seq)));
        }
        Ok(Some((m.year, m.seq, bytes)))
    }

    /// Checkpoint marks in the log (all branches).
    pub fn checkpoints(&self) -> &[CheckpointMark] {
        &self.index.checkpoints
    }

    /// The current snapshot, checked against the last `Snapshot` mark.
    pub fn load_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError> {
        let bytes = self.store.current_snapshot()?;
        match (bytes, self.index.last_snapshot) {
            (None, None) => Ok(None),
            (None, Some(_)) => Err(StoreError::Corrupt("snapshot declared but missing".into())),
            (Some(_), None) => Err(StoreError::Corrupt("snapshot without a mark".into())),
            (Some(b), Some((_, h))) => {
                if hash128(&b) == h {
                    Ok(Some(b))
                } else {
                    Err(StoreError::Corrupt("snapshot does not match its mark".into()))
                }
            }
        }
    }

    /// Seq of the last `Snapshot` mark: the mark of the current snapshot (None before the first).
    /// Rows after it are what a load replays.
    pub fn last_snapshot_seq(&self) -> Option<EventSeq> {
        self.index.last_snapshot.map(|(seq, _)| seq)
    }

    /// Bytes of a kept snapshot, checked against its mark.
    pub fn kept_snapshot(&self, seq: EventSeq) -> Result<Vec<u8>, StoreError> {
        let Some(mark) = self.index.kept.get(&seq) else { return Err(StoreError::NotKept(seq)) };
        let bytes = self.store.kept_snapshot(seq)?.ok_or(StoreError::NotKept(seq))?;
        if hash128(&bytes) != *mark {
            return Err(StoreError::Corrupt(format!("kept snapshot {seq} does not match its mark")));
        }
        Ok(bytes)
    }

    /// Seqs of the kept snapshots (save points), ascending.
    pub fn save_points(&self) -> Result<Vec<EventSeq>, StoreError> {
        self.store.kept_seqs()
    }

    /// Seq of the latest `Seal` row on the live line (0 if none).
    pub fn seal_seq(&self) -> EventSeq {
        self.index
            .seals
            .iter()
            .rev()
            .find(|(s, _)| self.on_line_at(*s, self.head.seq))
            .map_or(EventSeq(0), |(s, _)| *s)
    }

    /// Rollback: append `Branch{to}` + `Snapshot` rows; returns the kept snapshot bytes. Rows pending
    /// before the call are committed first, on the old line. Refused across the sealed boundary.
    pub fn rewind(&mut self, to: EventSeq, at: Instant) -> Result<Vec<u8>, StoreError> {
        self.writable()?;
        let bytes = self.kept_snapshot(to)?;
        if to < self.seal_seq() {
            return Err(StoreError::BeforeSeal);
        }
        let n = self.pending.len();
        self.pending.push((at, RowBody::Branch { to }));
        match self.commit(Some(SnapshotWrite { bytes: bytes.clone(), keep: false })) {
            Ok(_) => Ok(bytes),
            Err(e) => {
                self.pending.truncate(n);
                Err(e)
            }
        }
    }

    /// Is row `seq` on the line that was live when the log ended at `head`? (s02 3.2 on_line.)
    pub fn on_line_at(&self, seq: EventSeq, head: EventSeq) -> bool {
        if seq.0 == 0 {
            return true;
        }
        if seq > head {
            return false;
        }
        let mut limit = head;
        for &(at, to) in self.index.branches.iter().rev() {
            if at > limit {
                continue; // branch made on an already-abandoned segment
            }
            if seq > at {
                return true;
            }
            limit = to;
            if seq > limit {
                return false; // seq in (to, at]: abandoned by this branch
            }
        }
        true
    }

    /// Is row `seq` on the live branch?
    pub fn on_line(&self, seq: EventSeq) -> Result<bool, StoreError> {
        Ok(self.on_line_at(seq, self.head.seq))
    }

    /// Visit every row with seq in [from, upto] that was live at `upto`, in seq order, in chunks.
    pub fn each_live_row_at<E>(
        &self,
        from: EventSeq,
        upto: EventSeq,
        mut f: impl FnMut(&Row) -> Result<(), E>,
    ) -> Result<(), E>
    where
        E: From<StoreError>,
    {
        let upto = upto.min(self.head.seq);
        let mut next = from.max(EventSeq(1));
        while next <= upto {
            let to = EventSeq((next.0 + SCAN_CHUNK - 1).min(upto.0));
            for row in self.store.rows(next, to)? {
                if self.on_line_at(row.seq, upto) {
                    f(&row)?;
                }
            }
            next = to.next();
        }
        Ok(())
    }

    /// Rows from `from` to the head that are on the live branch.
    pub fn live_rows(&self, from: EventSeq) -> Result<Vec<Row>, StoreError> {
        let mut out = Vec::new();
        self.each_live_row_at(from, self.head.seq, |r| {
            out.push(r.clone());
            Ok::<(), StoreError>(())
        })?;
        Ok(out)
    }

    /// Committed rows in [from, to] regardless of branch.
    pub fn rows(&self, from: EventSeq, to: EventSeq) -> Result<Vec<Row>, StoreError> {
        self.store.rows(from, to)
    }

    /// Write the version manifest as row 1. Only while the log is empty.
    pub fn stamp(&mut self, versions: Versions) -> Result<(), StoreError> {
        self.writable()?;
        if self.head.seq.0 != 0 || !self.pending.is_empty() {
            return Err(StoreError::StaleSeq { expected: EventSeq(0), got: self.head.seq });
        }
        if let Some(m) = self.store.manifest()? {
            if m != versions {
                return Err(StoreError::VersionMismatch { found: m });
            }
        }
        self.pending.push((Instant::ZERO, RowBody::Manifest(versions)));
        match self.commit(None) {
            Ok(_) => Ok(()),
            Err(e) => {
                self.pending.clear();
                Err(e)
            }
        }
    }

    /// The versions of this log: the manifest row, checked against the store's manifest
    /// (missing store manifest is a distinct error, fixes s02 7.11); else the store's manifest.
    pub fn versions(&self) -> Result<Option<Versions>, StoreError> {
        match &self.index.manifest {
            Some(v) => match self.store.manifest()? {
                Some(m) if m != *v => Err(StoreError::VersionMismatch { found: m }),
                Some(_) => Ok(Some(v.clone())),
                None => Err(StoreError::ManifestMissing),
            },
            None => self.store.manifest(),
        }
    }

    /// Full integrity check: chain, anchor, current and kept snapshots, checkpoints, branch targets,
    /// manifest. Reads only.
    pub fn verify(&self) -> VerifyReport {
        let mut problems = BTreeSet::new();
        let mut first_bad = None;
        let head = self.store.head();
        let mut prev = Hash128::ZERO;
        let mut n: u64 = 0;
        let mut hashes_at_anchor: Option<Hash128> = None;
        let anchor = self.store.anchor();
        let anchor_seq = match &anchor {
            Ok(Some(a)) => Some(a.seq),
            _ => None,
        };
        let mut marks_kept: BTreeMap<EventSeq, Hash128> = BTreeMap::new();
        let mut last_snap: Option<Hash128> = None;
        let mut cps: Vec<(EventSeq, Hash128)> = Vec::new();
        let mut manifest_row: Option<Versions> = None;
        let mut next = EventSeq(1);
        'scan: while next <= head.seq {
            let to = EventSeq((next.0 + SCAN_CHUNK - 1).min(head.seq.0));
            let rows = match self.store.rows(next, to) {
                Ok(r) => r,
                Err(_) => {
                    problems.insert(VerifyProblem::ChainBroken);
                    first_bad = Some(next);
                    break 'scan;
                }
            };
            for r in rows {
                if r.seq != next || !r.check(prev) {
                    problems.insert(VerifyProblem::ChainBroken);
                    first_bad = Some(next);
                    break 'scan;
                }
                match &r.body {
                    RowBody::Snapshot { hash, kept } => {
                        last_snap = Some(*hash);
                        if *kept {
                            marks_kept.insert(r.seq, *hash);
                        }
                    }
                    RowBody::Checkpoint { hash, .. } => cps.push((r.seq, *hash)),
                    RowBody::Branch { to } => {
                        if !(marks_kept.contains_key(to) && *to < r.seq) {
                            problems.insert(VerifyProblem::BranchTarget);
                            first_bad.get_or_insert(r.seq);
                        }
                    }
                    RowBody::Manifest(v) if manifest_row.is_none() => manifest_row = Some(v.clone()),
                    _ => {}
                }
                if Some(r.seq) == anchor_seq {
                    hashes_at_anchor = Some(r.hash);
                }
                prev = r.hash;
                n += 1;
                next = next.next();
            }
            if next <= to {
                problems.insert(VerifyProblem::ChainBroken);
                first_bad = Some(next);
                break 'scan;
            }
        }
        match anchor {
            Err(_) | Ok(None) => {
                problems.insert(VerifyProblem::AnchorMalformed);
            }
            Ok(Some(a)) => {
                if a.seq.0 == 0 {
                    if a.hash != Hash128::ZERO {
                        problems.insert(VerifyProblem::AnchorMalformed);
                    }
                } else if a.seq > head.seq || hashes_at_anchor != Some(a.hash) {
                    problems.insert(VerifyProblem::AnchorMismatch);
                }
            }
        }
        match (self.store.current_snapshot(), last_snap) {
            (Ok(None), None) => {}
            (Ok(Some(b)), Some(h)) if hash128(&b) == h => {}
            _ => {
                problems.insert(VerifyProblem::SnapshotHash);
            }
        }
        match self.store.kept_seqs() {
            Ok(seqs) => {
                let stored: BTreeSet<EventSeq> = seqs.into_iter().collect();
                for (seq, h) in &marks_kept {
                    match self.store.kept_snapshot(*seq) {
                        Ok(Some(b)) if hash128(&b) == *h => {}
                        Ok(None) => {
                            problems.insert(VerifyProblem::KeptMissing);
                        }
                        _ => {
                            problems.insert(VerifyProblem::SnapshotHash);
                        }
                    }
                }
                if stored.iter().any(|s| !marks_kept.contains_key(s)) {
                    problems.insert(VerifyProblem::SnapshotHash);
                }
            }
            Err(_) => {
                problems.insert(VerifyProblem::KeptMissing);
            }
        }
        for (seq, h) in &cps {
            match self.store.checkpoint(*seq) {
                Ok(Some(b)) if hash128(&b) == *h => {}
                Ok(None) => {
                    problems.insert(VerifyProblem::KeptMissing);
                }
                _ => {
                    problems.insert(VerifyProblem::SnapshotHash);
                }
            }
        }
        match (manifest_row, self.store.manifest()) {
            (Some(row), Ok(Some(m))) if row != m => {
                problems.insert(VerifyProblem::ManifestMismatch);
            }
            (Some(_), Ok(None)) => {
                problems.insert(VerifyProblem::ManifestMissing);
            }
            (None, Ok(Some(_))) if n > 0 => {
                problems.insert(VerifyProblem::ManifestMismatch);
            }
            (_, Err(_)) => {
                problems.insert(VerifyProblem::ManifestMismatch);
            }
            _ => {}
        }
        let problems: Vec<VerifyProblem> = problems.into_iter().collect();
        VerifyReport { ok: problems.is_empty(), rows: n, first_bad, problems }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canon::to_canon_bytes;
    use crate::event::EventPayload;

    #[derive(Serialize, Deserialize)]
    struct Note {
        text: String,
    }
    impl EventPayload for Note {
        const KIND: &'static str = "test.note";
    }

    fn versions() -> Versions {
        Versions { format: 1, engine: "test".into(), rng: 1, data: Hash128::ZERO }
    }
    fn note(m: i64, t: &str) -> Event {
        Event::new(Instant::at_minute(m), Scope::World, &Note { text: t.into() }).unwrap()
    }
    fn rec() -> Record<MemStore> {
        let mut r = Record::open(MemStore::with_manifest(versions())).unwrap();
        r.stamp(versions()).unwrap();
        r
    }

    #[test]
    fn note_commit_verify() {
        let mut r = rec();
        r.add_events([note(1, "x")]);
        assert_eq!(r.pending(), 1);
        let h = r.commit(None).unwrap();
        assert_eq!(h.seq, EventSeq(2));
        assert_eq!(r.pending(), 0);
        let v = r.verify();
        assert!(v.ok, "{v:?}");
        assert_eq!(v.rows, 2);
        assert_eq!(r.versions().unwrap(), Some(versions()));
        // empty commit is a no-op
        assert_eq!(r.commit(None).unwrap(), h);
    }

    #[test]
    fn chain_link_is_canonical() {
        let body = RowBody::Seal { at: Instant::at_minute(3) };
        let h1 = Row::link(Hash128::ZERO, EventSeq(1), Instant::ZERO, &body).unwrap();
        let bytes = to_canon_bytes(&Hashed { seq: EventSeq(1), at: Instant::ZERO, body: &body }).unwrap();
        assert_eq!(String::from_utf8(bytes.clone()).unwrap(), "{\"at\":{\"minute\":0},\"body\":{\"seal\":{\"at\":{\"minute\":3}}},\"seq\":1}");
        assert_eq!(h1, hash128_chain(Hash128::ZERO, &bytes));
    }

    #[test]
    fn commit_failure_restores_everything() {
        let mut r = rec();
        r.add_events([note(1, "a"), note(2, "b")]);
        let before = r.head();
        r.store_mut().fail_next_appends(1);
        assert!(matches!(r.commit(None), Err(StoreError::Io(_))));
        assert_eq!(r.head(), before);
        assert_eq!(r.pending(), 2);
        r.commit(None).unwrap();
        assert_eq!(r.head().seq, EventSeq(3));
        assert!(r.verify().ok);
    }

    #[test]
    fn anchor_failure_after_commit_lags_then_catches_up() {
        let mut r = rec();
        r.store_mut().fail_next_anchor_writes(1);
        r.add_events([note(1, "a")]);
        r.commit(None).unwrap();
        assert!(r.anchor_lag().is_some());
        assert_eq!(r.head().seq, EventSeq(2));
        r.add_events([note(2, "b")]);
        r.commit(None).unwrap();
        assert!(r.anchor_lag().is_none());
        assert!(r.verify().ok);
    }

    #[test]
    fn snapshots_and_rewind() {
        let mut r = rec();
        r.add_events([note(1, "a")]);
        r.commit(Some(SnapshotWrite { bytes: b"{\"s\":1}".to_vec(), keep: true })).unwrap();
        let kept = r.head().seq;
        assert_eq!(kept, EventSeq(3));
        assert_eq!(r.save_points().unwrap(), vec![kept]);
        r.add_events([note(2, "b"), note(3, "c")]);
        r.commit(Some(SnapshotWrite { bytes: b"{\"s\":2}".to_vec(), keep: false })).unwrap();
        assert_eq!(r.load_snapshot().unwrap().unwrap(), b"{\"s\":2}".to_vec());
        let abandoned = r.head().seq;
        let bytes = r.rewind(kept, Instant::at_minute(4)).unwrap();
        assert_eq!(bytes, b"{\"s\":1}".to_vec());
        assert_eq!(r.head().seq.0, abandoned.0 + 2, "branch + snapshot rows");
        assert_eq!(r.load_snapshot().unwrap().unwrap(), bytes);
        assert!(r.on_line(kept).unwrap());
        assert!(!r.on_line(EventSeq(kept.0 + 1)).unwrap());
        assert!(!r.on_line(abandoned).unwrap());
        assert!(!r.on_line(EventSeq(abandoned.0 + 1)).unwrap(), "the branch row itself");
        assert!(r.on_line(r.head().seq).unwrap());
        let live: Vec<u64> = r.live_rows(EventSeq(1)).unwrap().iter().map(|x| x.seq.0).collect();
        assert_eq!(live, vec![1, 2, 3, abandoned.0 + 2]);
        assert!(matches!(r.rewind(EventSeq(2), Instant::ZERO), Err(StoreError::NotKept(_))));
        assert!(r.verify().ok, "{:?}", r.verify());
    }

    #[test]
    fn return_to_abandoned_branch() {
        let mut r = rec();
        r.commit(Some(SnapshotWrite { bytes: b"1".to_vec(), keep: true })).unwrap();
        let p1 = r.head().seq; // 2
        r.add_events([note(1, "x")]);
        r.commit(Some(SnapshotWrite { bytes: b"2".to_vec(), keep: true })).unwrap();
        let p2 = r.head().seq; // 4
        r.rewind(p1, Instant::ZERO).unwrap(); // 5, 6
        assert!(!r.on_line(p2).unwrap());
        r.rewind(p2, Instant::ZERO).unwrap(); // 7, 8
        assert!(r.on_line(p2).unwrap());
        assert!(r.on_line(EventSeq(3)).unwrap());
        assert!(!r.on_line(EventSeq(5)).unwrap());
        assert!(!r.on_line(EventSeq(6)).unwrap());
        assert!(r.on_line(EventSeq(8)).unwrap());
        assert!(r.verify().ok);
    }

    #[test]
    fn forgery_is_detected() {
        let mut r = rec();
        r.add_events([note(1, "a")]);
        r.commit(Some(SnapshotWrite { bytes: b"{\"s\":1}".to_vec(), keep: true })).unwrap();
        r.add_events([note(2, "b")]);
        r.commit(None).unwrap();
        assert!(r.verify().ok);
        // edited row text
        let mut t = Record::open(r.store().clone()).unwrap();
        t.store_mut().tamper_row(EventSeq(2), |row| {
            if let RowBody::Event(e) = &mut row.body {
                e.body = serde_json::json!({"text": "forged"});
            }
        });
        let v = t.verify();
        assert!(!v.ok && v.problems.contains(&VerifyProblem::ChainBroken) && v.first_bad == Some(EventSeq(2)));
        // kept snapshot replaced / deleted
        let mut t = Record::open(r.store().clone()).unwrap();
        t.store_mut().tamper_kept(EventSeq(3), Some(b"{}".to_vec()));
        assert!(t.verify().problems.contains(&VerifyProblem::SnapshotHash));
        let mut t = Record::open(r.store().clone()).unwrap();
        t.store_mut().tamper_kept(EventSeq(3), None);
        assert!(t.verify().problems.contains(&VerifyProblem::KeptMissing));
        // current snapshot forged together with its mark: mark is chained
        let mut t = Record::open(r.store().clone()).unwrap();
        t.store_mut().tamper_current(Some(b"{}".to_vec()));
        t.store_mut().tamper_row(EventSeq(3), |row| row.body = RowBody::Snapshot { hash: hash128(b"{}"), kept: true });
        assert!(!t.verify().ok);
        // manifest changed / missing
        let mut t = Record::open(r.store().clone()).unwrap();
        t.store_mut().set_manifest(Some(Versions { format: 2, ..versions() }));
        assert!(t.verify().problems.contains(&VerifyProblem::ManifestMismatch));
        assert!(matches!(t.versions(), Err(StoreError::VersionMismatch { .. })));
        let mut t = Record::open(r.store().clone()).unwrap();
        t.store_mut().set_manifest(None);
        assert!(t.verify().problems.contains(&VerifyProblem::ManifestMissing));
        assert_eq!(t.versions(), Err(StoreError::ManifestMissing));
    }

    #[test]
    fn anchor_problems_make_read_only() {
        let mut r = rec();
        r.add_events([note(1, "a"), note(2, "b")]);
        r.commit(None).unwrap();
        let mut s = r.store().clone();
        s.set_anchor_malformed();
        let t = Record::open(s).unwrap();
        assert_eq!(t.read_only_reason(), Some("anchor unreadable"));
        assert!(t.verify().problems.contains(&VerifyProblem::AnchorMalformed));
        let mut s = r.store().clone();
        s.truncate(EventSeq(2));
        let mut t = Record::open(s).unwrap();
        assert!(t.read_only_reason().unwrap().contains("rolled back"));
        t.add_events([note(3, "c")]);
        assert!(matches!(t.commit(None), Err(StoreError::ReadOnly(_))));
        let mut s = r.store().clone();
        s.set_anchor(Some(Head { seq: EventSeq(2), hash: Hash128([7; 16]) }));
        let t = Record::open(s).unwrap();
        assert_eq!(t.read_only_reason(), Some("log does not match anchor"));
        assert!(t.verify().problems.contains(&VerifyProblem::AnchorMismatch));
        let mut s = r.store().clone();
        s.set_anchor(Some(Head { seq: EventSeq(0), hash: Hash128([1; 16]) }));
        assert!(Record::open(s).unwrap().read_only_reason().is_some());
        let mut s = r.store().clone();
        s.set_anchor(None);
        assert!(Record::open(s).unwrap().read_only_reason().is_some());
        // an anchor that lags behind is fine
        let mut s = r.store().clone();
        s.set_anchor(Some(Head { seq: EventSeq(1), hash: r.rows(EventSeq(1), EventSeq(1)).unwrap()[0].hash }));
        assert_eq!(Record::open(s).unwrap().read_only_reason(), None);
    }

    #[test]
    fn stale_writer_is_refused_and_keeps_counters() {
        let shared = Shared::new(MemStore::with_manifest(versions()));
        let mut a = Record::open(shared.clone()).unwrap();
        a.stamp(versions()).unwrap();
        let mut b = Record::open(shared.clone()).unwrap();
        a.add_events([note(1, "a")]);
        a.commit(None).unwrap();
        b.add_events([note(1, "b")]);
        let before = b.head();
        assert!(matches!(b.commit(None), Err(StoreError::StaleSeq { .. })));
        assert_eq!(b.head(), before);
        assert_eq!(b.pending(), 1);
        b.refresh().unwrap();
        b.commit(None).unwrap();
        assert_eq!(a.refresh().unwrap().seq, EventSeq(3));
        assert!(a.verify().ok);
    }

    #[test]
    fn stamp_rules() {
        let mut r = Record::open(MemStore::new()).unwrap();
        r.stamp(versions()).unwrap();
        assert!(r.stamp(versions()).is_err());
        let mut r2 = Record::open(MemStore::with_manifest(versions())).unwrap();
        assert!(matches!(r2.stamp(Versions { format: 9, ..versions() }), Err(StoreError::VersionMismatch { .. })));
        // auto-manifest: the first commit of a store created with a manifest starts with it
        r2.add_events([note(1, "x")]);
        r2.commit(None).unwrap();
        assert!(matches!(r2.rows(EventSeq(1), EventSeq(1)).unwrap()[0].body, RowBody::Manifest(_)));
        assert!(r2.verify().ok);
    }

    #[test]
    fn checkpoints_keyed_by_seq_and_branch_aware() {
        let mut r = rec();
        r.commit(Some(SnapshotWrite { bytes: b"p".to_vec(), keep: true })).unwrap();
        let p = r.head().seq;
        let s1 = r.checkpoint(Scope::World, 10, Instant::ZERO, b"y10").unwrap();
        r.checkpoint(Scope::World, 20, Instant::ZERO, b"y20").unwrap();
        assert_eq!(r.checkpoint_state(Scope::World, 15).unwrap().unwrap(), (10, s1, b"y10".to_vec()));
        assert_eq!(r.checkpoint_state(Scope::World, 25).unwrap().unwrap().0, 20);
        assert!(r.checkpoint_state(Scope::World, 5).unwrap().is_none());
        r.rewind(p, Instant::ZERO).unwrap();
        assert!(r.checkpoint_state(Scope::World, 25).unwrap().is_none(), "abandoned branch");
        // the same year can be checkpointed again on the new branch (fixes s02 7.2)
        let s3 = r.checkpoint(Scope::World, 10, Instant::ZERO, b"y10b").unwrap();
        assert_eq!(r.checkpoint_state(Scope::World, 10).unwrap().unwrap(), (10, s3, b"y10b".to_vec()));
        assert!(r.verify().ok);
        let mut t = Record::open(r.store().clone()).unwrap();
        t.store_mut().tamper_checkpoint(s3, Some(b"zz".to_vec()));
        assert!(!t.verify().ok);
        assert_eq!(r.checkpoints().len(), 3);
    }

    #[test]
    fn store_validates_chain() {
        let mut s = MemStore::new();
        let r1 = Row::chained(Hash128::ZERO, EventSeq(1), Instant::ZERO, RowBody::Seal { at: Instant::ZERO }).unwrap();
        let mut bad = r1.clone();
        bad.hash = Hash128([9; 16]);
        assert!(matches!(s.append(&[bad], None), Err(StoreError::ChainBroken(_))));
        let r2 = Row::chained(r1.hash, EventSeq(2), Instant::ZERO, RowBody::Seal { at: Instant::ZERO }).unwrap();
        assert!(matches!(s.append(std::slice::from_ref(&r2), None), Err(StoreError::StaleSeq { .. })));
        s.append(&[r1, r2], None).unwrap();
        assert_eq!(s.head().seq, EventSeq(2));
        let snap = Row::chained(s.head().hash, EventSeq(3), Instant::ZERO, RowBody::Snapshot { hash: hash128(b"a"), kept: true }).unwrap();
        assert!(s.append(std::slice::from_ref(&snap), Some(&SnapshotWrite { bytes: b"b".to_vec(), keep: true })).is_err());
        s.append(&[snap], Some(&SnapshotWrite { bytes: b"a".to_vec(), keep: true })).unwrap();
        assert_eq!(s.kept_seqs().unwrap(), vec![EventSeq(3)]);
    }

    /// Rows after the mark of a snapshot that was not renamed (an earlier build went on after a failed
    /// rename): the pending file is still the committed one, whether the rows end in the same log segment
    /// or in a later one.
    #[test]
    fn a_committed_pending_snapshot_survives_later_rows() {
        for later in [1, SEGMENT_ROWS as i64] {
            let d = std::env::temp_dir().join(format!("we-core-record-{}-pending-{later}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            let (path, pending) = (d.join("snapshot.json"), d.join("snapshot.json.pending"));
            let (first, second) = (b"{\"s\":1}".to_vec(), b"{\"s\":2}".to_vec());
            {
                let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
                r.commit(Some(SnapshotWrite { bytes: first.clone(), keep: false })).unwrap();
                r.add_events([note(1, "a")]);
                r.commit(Some(SnapshotWrite { bytes: second.clone(), keep: false })).unwrap();
                r.add_events((0..later).map(|m| note(2 + m, "b")));
                r.commit(None).unwrap();
            }
            std::fs::rename(&path, &pending).unwrap();
            std::fs::write(&path, &first).unwrap();
            let ro = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
            assert_eq!(ro.load_snapshot().unwrap(), Some(second.clone()));
            assert_eq!(std::fs::read(&path).unwrap(), first, "a read-only open repairs nothing");
            assert_eq!(std::fs::read(&pending).unwrap(), second);
            let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
            assert_eq!(r.load_snapshot().unwrap(), Some(second.clone()));
            assert_eq!(std::fs::read(&path).unwrap(), second);
            assert!(!pending.exists());
            assert!(r.verify().ok, "{:?}", r.verify());
            drop(r);
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    /// A store on disk whose last commit is durable but could not rename its snapshot `{"s":2}`: a
    /// directory stands in place of `snapshot.json`.
    fn with_failed_rename(name: &str) -> (PathBuf, Record<DirStore>) {
        let d = std::env::temp_dir().join(format!("we-core-record-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
        r.commit(Some(SnapshotWrite { bytes: b"{\"s\":1}".to_vec(), keep: false })).unwrap();
        std::fs::remove_file(d.join("snapshot.json")).unwrap();
        std::fs::create_dir(d.join("snapshot.json")).unwrap();
        r.add_events([note(1, "a")]);
        r.commit(Some(SnapshotWrite { bytes: b"{\"s\":2}".to_vec(), keep: false })).unwrap();
        assert!(r.anchor_lag().is_some_and(|l| l.contains("snapshot rename pending")), "{:?}", r.anchor_lag());
        assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
        (d, r)
    }

    /// A read-only open did not live through the failed write: it reads the lag from the files.
    #[test]
    fn a_read_only_open_reads_the_lag_from_the_files() {
        let lag = |d: &Path| {
            let r = Record::open(DirStore::open_read_only(d).unwrap()).unwrap();
            assert_eq!(r.read_only_reason(), None);
            assert!(r.verify().ok, "a lag is no damage: {:?}", r.verify());
            r.anchor_lag()
        };
        let (d, r) = with_failed_rename("lag-in-files");
        assert_eq!(lag(&d), Some("snapshot rename pending".to_string()));
        std::fs::remove_dir(d.join("snapshot.json")).unwrap();
        drop(r);
        // A writable open finishes the rename.
        let mut r = Record::open(DirStore::open(&d).unwrap()).unwrap();
        assert_eq!(lag(&d), None);
        // A directory in place of the temporary file of the anchor: the old anchor stays.
        let blocked = d.join("head.anchor.tmp");
        std::fs::create_dir(&blocked).unwrap();
        let old = r.head().seq;
        r.add_events([note(2, "b")]);
        r.commit(None).unwrap();
        let live = r.anchor_lag().expect("the anchor could not be written");
        assert!(live.starts_with("anchor not written: "), "{live}");
        assert_eq!(lag(&d), Some(format!("anchor at row {}, head at row {}", old.0, r.head().seq.0)));
        std::fs::remove_dir(&blocked).unwrap();
        r.add_events([note(3, "c")]);
        r.commit(None).unwrap();
        assert_eq!((r.anchor_lag(), lag(&d)), (None, None));
        // A pending file that cannot be read is named, and the log still opens.
        std::fs::create_dir(d.join("snapshot.json.pending")).unwrap();
        let ro = DirStore::open_read_only(&d).unwrap();
        assert!(ro.anchor_lag().is_some_and(|l| l.starts_with("pending snapshot unreadable: ")), "{:?}", ro.anchor_lag());
        drop(r);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failed_snapshot_rename_is_finished_before_rows_without_a_snapshot() {
        let (d, mut r) = with_failed_rename("rename-rows");
        // While the rename cannot be finished the commit is refused and nothing moves.
        let before = r.head();
        r.add_events([note(2, "b")]);
        assert!(matches!(r.commit(None), Err(StoreError::Io(_))));
        assert_eq!((r.head(), r.store().head(), r.pending()), (before, before, 1));
        assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
        std::fs::remove_dir(d.join("snapshot.json")).unwrap();
        r.commit(None).unwrap();
        assert_eq!(r.anchor_lag(), None);
        assert!(!d.join("snapshot.json.pending").exists());
        drop(r);
        let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
        assert_eq!(r.head().seq, before.seq.next());
        assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
        assert!(r.verify().ok, "{:?}", r.verify());
        drop(r);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failed_snapshot_rename_survives_a_failed_commit_of_the_next_snapshot() {
        let (d, mut r) = with_failed_rename("rename-snapshot");
        std::fs::remove_dir(d.join("snapshot.json")).unwrap();
        // The next commit fails after its own pending snapshot is written: `kept` is not a directory.
        let kept = d.join("kept");
        std::fs::remove_dir(&kept).unwrap();
        std::fs::write(&kept, b"").unwrap();
        let before = r.head();
        r.add_events([note(2, "b")]);
        assert!(matches!(r.commit(Some(SnapshotWrite { bytes: b"{\"s\":3}".to_vec(), keep: true })), Err(StoreError::Io(_))));
        assert_eq!(r.head(), before);
        assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
        drop(r);
        std::fs::remove_file(&kept).unwrap();
        let mut r = Record::open(DirStore::open(&d).unwrap()).unwrap();
        assert_eq!(r.head(), before);
        assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
        r.add_events([note(2, "b")]);
        r.commit(Some(SnapshotWrite { bytes: b"{\"s\":3}".to_vec(), keep: true })).unwrap();
        assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":3}".to_vec()));
        assert!(r.verify().ok, "{:?}", r.verify());
        drop(r);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
