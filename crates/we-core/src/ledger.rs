//! The ledger on top of the record (s02 3.3, ARCHITECTURE.md 5.5): what generators cannot re-derive.
//!
//! * **Permanent ids** for promoted entities: `derive_id` over (kind, scope, natural key); the raw id
//!   equals the matching `PersonId` / `ItemId` / `PlaceId` (a promoted person keeps its derived id).
//! * **Aliases and merges**: another natural key resolves to an existing entity; an empty entity
//!   registered under that key is merged into the target forever.
//! * **Exact edits** as 4-op JSON patches with optimistic revisions and idempotency keys.
//! * A forward-only **seal** of the past, and **rollups** for regions simulated coarsely.
//!
//! `LedgerState` is a pure reducer over live ledger rows (incremental apply; full rebuild only after a
//! branch, fixes s02 7.9). `Ledger` validates everything before a row is produced ("all checks
//! before write" is structural): `prepare_*` returns a row, the caller commits it, then `committed`.
//!
//! **A durable row never makes the log unloadable.** `LedgerState::apply` checks a row completely
//! (`check`) before it changes anything, so a refused row leaves the state untouched. `Ledger::write`
//! refreshes and syncs, then re-checks the prepared row against the synced state (plus any ledger
//! rows pending in the record) and commits only if that passes; a failed commit takes the row back
//! out of the record's pending queue. Replay (`load`, `sync`, `at_point`) is total: a committed row
//! that the reducer refuses anyway (written around the ledger, or by an older build) is skipped
//! deterministically and listed in `LedgerState::rejected`, never an error.

use crate::canon::patch::{self, PatchOp};
use crate::canon::{self, hash128, Hash128};
use crate::event::Scope;
use crate::id::{derive_id, EventSeq, ItemId, PersonId, PlaceId, PlanetId, RawId, WorldSeed};
use crate::record::{EventStore, Record, RowBody, StoreError};
use crate::rng::{Domain, KeyHasher, KeyPart, Stream};
use crate::time::Instant;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// RNG domain of permanent ledger ids.
pub const LEDGER_ID_DOMAIN: Domain = Domain("core.ledger.id");

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Person,
    Thing,
    Address,
}

impl EntityKind {
    /// Text tag of the matching id type: "p", "t", "a".
    pub fn tag(self) -> &'static str {
        match self {
            EntityKind::Person => PersonId::TAG,
            EntityKind::Thing => ItemId::TAG,
            EntityKind::Address => PlaceId::TAG,
        }
    }
}

/// Natural key of a formula-generated entity: non-empty strings, integers, non-empty nested lists.
/// JSON: `3`, `"mass"`, `["mass", 3, 17]` (floats, bools, nulls are rejected on read).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Natural {
    Int(i64),
    Str(String),
    List(Vec<Natural>),
}

impl Natural {
    /// Non-empty strings and lists all the way down.
    pub fn validate(&self) -> Result<(), LedgerError> {
        match self {
            Natural::Int(_) => Ok(()),
            Natural::Str(s) if !s.is_empty() => Ok(()),
            Natural::List(xs) if !xs.is_empty() => xs.iter().try_for_each(Natural::validate),
            _ => Err(LedgerError::BadNatural),
        }
    }
    pub fn list(xs: impl IntoIterator<Item = Natural>) -> Natural {
        Natural::List(xs.into_iter().collect())
    }
}

impl From<i64> for Natural {
    fn from(v: i64) -> Natural {
        Natural::Int(v)
    }
}
impl From<&str> for Natural {
    fn from(v: &str) -> Natural {
        Natural::Str(v.to_string())
    }
}
impl From<String> for Natural {
    fn from(v: String) -> Natural {
        Natural::Str(v)
    }
}
impl From<Vec<Natural>> for Natural {
    fn from(v: Vec<Natural>) -> Natural {
        Natural::List(v)
    }
}

impl KeyPart for Natural {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(crate::rng::tag::NATURAL);
        match self {
            Natural::Int(i) => h.sint(*i),
            Natural::Str(s) => h.str(s),
            Natural::List(xs) => xs.as_slice().absorb(h),
        }
    }
}

/// Permanent ledger id. Text form `l_<16 hex>`; `text(kind)` gives the id-type form (`p_...`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LedgerId(pub u64);

impl LedgerId {
    pub fn text(self, kind: EntityKind) -> String {
        crate::id::id_text(kind.tag(), self.0)
    }
}

impl core::fmt::Display for LedgerId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "l_{:016x}", self.0)
    }
}

impl KeyPart for LedgerId {
    fn absorb(&self, h: &mut KeyHasher) {
        h.id("l", self.0)
    }
}

/// A promoted entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entity {
    pub id: LedgerId,
    pub kind: EntityKind,
    pub natural: Natural,
    /// Required for Address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<PlanetId>,
    /// An object; overrides on top of the generated entity.
    pub doc: Value,
    /// +1 per edit that changed doc.
    pub rev: u64,
    pub at: Instant,
}

/// Promotion (`alias_of` none) or alias (`alias_of` = target; `merged` = an empty entity folded into it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityRow {
    pub id: LedgerId,
    pub kind: EntityKind,
    pub natural: Natural,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<PlanetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_of: Option<LedgerId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged: Option<LedgerId>,
    pub at: Instant,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditRow {
    pub key: String,
    pub entity: LedgerId,
    pub expect: u64,
    pub patch: Vec<PatchOp>,
    pub at: Instant,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollupRow {
    pub key: String,
    pub scope: Scope,
    pub n: u64,
    pub start: Instant,
    pub end: Instant,
}

/// "n changes happened in this scope between start and end".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rollup {
    pub events: u64,
    pub start: Instant,
    pub end: Instant,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditResult {
    pub seq: EventSeq,
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum LedgerError {
    #[error("revision conflict on {entity}: expected {expected}, actual {actual}")]
    Conflict {
        entity: LedgerId,
        expected: u64,
        actual: u64,
    },
    #[error("the past is sealed up to {0}")]
    Sealed(Instant),
    #[error("idempotency key {0:?} reused with different content")]
    KeyReused(String),
    #[error("no entity {0}")]
    NoEntity(LedgerId),
    #[error("id {0} already issued (collision or another document: use an edit)")]
    IdCollision(LedgerId),
    #[error("bad natural key")]
    BadNatural,
    #[error(transparent)]
    BadPatch(#[from] patch::PatchError),
    #[error("bad address key or document")]
    BadAddress,
    #[error("{0} already has history and cannot be merged")]
    HasHistory(LedgerId),
    #[error("not monotonic (time or sequence moved backwards)")]
    NotMonotonic,
    #[error("no format/engine versions: stamp the record first")]
    NoVersions,
    #[error("chain failed verification at {0} (or the ledger must be reloaded)")]
    Chain(EventSeq),
    /// \[NEW\] The document of a promotion is not a JSON object.
    #[error("entity document must be an object")]
    BadDoc,
    /// \[NEW\] The record store failed while the ledger was reading it.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// \[NEW\] A ledger row whose fields contradict each other (e.g. `merged` without `alias_of`).
    #[error("malformed ledger row: {0}")]
    Malformed(&'static str),
}

/// \[NEW\] A committed ledger row that replay refused and skipped (the state is as if it were absent).
#[derive(Clone, Debug, PartialEq)]
pub struct RejectedRow {
    pub seq: EventSeq,
    pub error: LedgerError,
}

type NameKey = (EntityKind, Option<PlanetId>, Natural);

/// Pure state of the ledger; rebuilt by reducing live rows, updated incrementally afterwards.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct LedgerState {
    ids: BTreeMap<NameKey, LedgerId>,
    entities: BTreeMap<LedgerId, Entity>,
    born: BTreeMap<LedgerId, Vec<u8>>,
    merged: BTreeMap<LedgerId, LedgerId>,
    keys: BTreeMap<String, (Hash128, EventSeq)>,
    tokens: BTreeMap<PlanetId, EventSeq>,
    rollups: BTreeMap<Scope, Rollup>,
    sealed: Instant,
    seal_seq: EventSeq,
    stamped: bool,
    loaded: EventSeq,
    rejected: Vec<RejectedRow>,
}

fn digest_of<T: Serialize>(v: &T) -> Hash128 {
    canon::to_canon_bytes(v).map_or(Hash128::ZERO, |b| hash128(&b))
}

fn edit_digest(entity: LedgerId, expect: u64, patch: &[PatchOp]) -> Hash128 {
    digest_of(&(entity, expect, patch))
}

fn rollup_digest(scope: &Scope, n: u64, start: Instant, end: Instant) -> Hash128 {
    digest_of(&(scope, n, start, end))
}

fn canon_eq(a: &Value, b: &Value) -> bool {
    canon::to_canon_bytes(a).ok() == canon::to_canon_bytes(b).ok()
}

/// Address natural key: `[[planet path ints...], settlement_no >= 0]`.
fn check_address_key(natural: &Natural, scope: Option<PlanetId>) -> Result<(), LedgerError> {
    if scope.is_none() {
        return Err(LedgerError::BadAddress);
    }
    match natural {
        Natural::List(xs) if xs.len() == 2 => match (&xs[0], &xs[1]) {
            (Natural::List(path), Natural::Int(n))
                if *n >= 0
                    && !path.is_empty()
                    && path.iter().all(|p| matches!(p, Natural::Int(_))) =>
            {
                Ok(())
            }
            _ => Err(LedgerError::BadAddress),
        },
        _ => Err(LedgerError::BadAddress),
    }
}

/// Address doc: keys subset of {name, note}; name a non-empty string. Formula fields can never be overridden.
fn check_address_doc(doc: &Value) -> Result<(), LedgerError> {
    let Value::Object(m) = doc else {
        return Err(LedgerError::BadAddress);
    };
    for (k, v) in m {
        match k.as_str() {
            "name" => {
                if !v.as_str().is_some_and(|s| !s.is_empty()) {
                    return Err(LedgerError::BadAddress);
                }
            }
            "note" => {}
            _ => return Err(LedgerError::BadAddress),
        }
    }
    Ok(())
}

fn has_history(e: &Entity) -> bool {
    e.rev > 0 || e.doc.as_object().is_some_and(|m| !m.is_empty())
}

impl LedgerState {
    /// Reduce one row (in seq order, live rows only). Non-ledger rows are ignored, except that a
    /// `Manifest` marks the state as stamped. Atomic: the row is fully checked first (`check`), so
    /// on `Err` the state is unchanged.
    pub fn apply(&mut self, seq: EventSeq, row: &RowBody) -> Result<(), LedgerError> {
        if let RowBody::Manifest(_) = row {
            self.stamped = true;
            return Ok(());
        }
        if !row.is_ledger() {
            return Ok(());
        }
        match row {
            RowBody::Identity(r) => {
                self.check(seq, row)?;
                self.identify(seq, r)
            }
            RowBody::Edit(r) => {
                if self.loaded.0 > 0 && seq <= self.loaded {
                    return Err(LedgerError::NotMonotonic);
                }
                let (eid, doc) = self.check_edit(r)?;
                self.edited(seq, r, eid, doc)
            }
            RowBody::Rollup(r) => {
                self.check(seq, row)?;
                self.rolled(seq, r)
            }
            RowBody::Seal { at } => {
                self.check(seq, row)?;
                self.sealed = *at;
                self.seal_seq = seq;
            }
            _ => {}
        }
        self.loaded = seq;
        Ok(())
    }

    /// Replay one committed row: `apply`, or, if the reducer refuses it, skip it, record it in
    /// `rejected` and return the reason. Never leaves the state half-modified; never fails a load.
    pub fn replay(&mut self, seq: EventSeq, row: &RowBody) -> Option<LedgerError> {
        match self.apply(seq, row) {
            Ok(()) => None,
            Err(e) => {
                if seq > self.loaded {
                    self.loaded = seq;
                }
                self.rejected.push(RejectedRow {
                    seq,
                    error: e.clone(),
                });
                Some(e)
            }
        }
    }

    /// Committed ledger rows that replay skipped, in seq order.
    pub fn rejected(&self) -> &[RejectedRow] {
        &self.rejected
    }

    /// Every check `apply` makes, without changing anything. A row that passes here applies.
    pub fn check(&self, seq: EventSeq, row: &RowBody) -> Result<(), LedgerError> {
        if !row.is_ledger() {
            return Ok(());
        }
        if self.loaded.0 > 0 && seq <= self.loaded {
            return Err(LedgerError::NotMonotonic);
        }
        match row {
            RowBody::Identity(r) => self.check_identity(r),
            RowBody::Edit(r) => self.check_edit(r).map(|_| ()),
            RowBody::Rollup(r) => {
                if r.key.is_empty() {
                    return Err(LedgerError::KeyReused(String::new()));
                }
                if self.keys.contains_key(&r.key) {
                    return Err(LedgerError::KeyReused(r.key.clone()));
                }
                if r.n == 0 || r.end < r.start {
                    return Err(LedgerError::NotMonotonic);
                }
                if r.start < self.sealed {
                    return Err(LedgerError::Sealed(self.sealed));
                }
                Ok(())
            }
            RowBody::Seal { at } => {
                if *at < self.sealed {
                    return Err(LedgerError::NotMonotonic);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn check_identity(&self, r: &IdentityRow) -> Result<(), LedgerError> {
        r.natural.validate()?;
        if r.at < self.sealed {
            return Err(LedgerError::Sealed(self.sealed));
        }
        if let Some(target) = r.alias_of {
            if r.kind == EntityKind::Address {
                return Err(LedgerError::BadAddress);
            }
            if r.doc.is_some() {
                return Err(LedgerError::Malformed("an alias row carries no document"));
            }
            let t = self.resolve(target);
            let te = self.entities.get(&t).ok_or(LedgerError::NoEntity(target))?;
            if te.kind != r.kind {
                return Err(LedgerError::BadNatural);
            }
            if let Some(old) = r.merged {
                let o = self.resolve(old);
                if o == t {
                    return Err(LedgerError::Malformed(
                        "an entity cannot be merged into itself",
                    ));
                }
                let oe = self.entities.get(&o).ok_or(LedgerError::NoEntity(old))?;
                if oe.kind != r.kind {
                    return Err(LedgerError::BadNatural);
                }
                if has_history(oe) {
                    return Err(LedgerError::HasHistory(o));
                }
            }
            return Ok(());
        }
        if r.merged.is_some() {
            return Err(LedgerError::Malformed("merged without alias_of"));
        }
        if self.entities.contains_key(&r.id) || self.merged.contains_key(&r.id) {
            return Err(LedgerError::IdCollision(r.id));
        }
        if let Some(k) = self.known(r.kind, &r.natural, r.scope) {
            return Err(LedgerError::IdCollision(k));
        }
        let empty = Value::Object(Default::default());
        let doc = r.doc.as_ref().unwrap_or(&empty);
        if !doc.is_object() {
            return Err(LedgerError::BadDoc);
        }
        canon::to_canon_bytes(doc).map_err(|_| LedgerError::BadDoc)?;
        if r.kind == EntityKind::Address {
            check_address_key(&r.natural, r.scope)?;
            check_address_doc(doc)?;
        }
        Ok(())
    }

    /// Checks an edit; returns (resolved entity, patched document).
    fn check_edit(&self, r: &EditRow) -> Result<(LedgerId, Value), LedgerError> {
        if r.key.is_empty() {
            return Err(LedgerError::KeyReused(String::new()));
        }
        if self.keys.contains_key(&r.key) {
            return Err(LedgerError::KeyReused(r.key.clone()));
        }
        if r.at < self.sealed {
            return Err(LedgerError::Sealed(self.sealed));
        }
        let eid = self.resolve(r.entity);
        let got = self.entities.get(&eid).ok_or(LedgerError::NoEntity(eid))?;
        if got.rev != r.expect {
            return Err(LedgerError::Conflict {
                entity: eid,
                expected: r.expect,
                actual: got.rev,
            });
        }
        if r.at < got.at {
            return Err(LedgerError::NotMonotonic);
        }
        let mut doc = got.doc.clone();
        patch::apply(&mut doc, &r.patch)?;
        if got.kind == EntityKind::Address {
            check_address_doc(&doc)?;
        }
        canon::to_canon_bytes(&doc).map_err(|_| LedgerError::BadDoc)?;
        Ok((eid, doc))
    }
}

/// A validated row ready to be added to the record, or the stored result of an idempotent repeat,
/// or the id already issued for a key (nothing to write).
#[derive(Clone, Debug, PartialEq)]
pub enum Prepared {
    Write(RowBody),
    Repeat(EditResult),
    Known(LedgerId),
}

/// Outcome of `Ledger::write`.
#[derive(Clone, Debug, PartialEq)]
pub struct Written {
    pub result: EditResult,
    /// The entity concerned (promotions, aliases, known keys, edits).
    pub id: Option<LedgerId>,
}

/// Validating writer: every check happens before a row is produced; the caller commits, then applies.
#[derive(Clone, Debug)]
pub struct Ledger {
    stream: Stream,
    state: LedgerState,
    versions_known: bool,
    scanned: EventSeq,
}

mod identify;
pub use identify::*;

mod prepare_promote;
