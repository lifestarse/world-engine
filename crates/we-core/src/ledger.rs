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
    Conflict { entity: LedgerId, expected: u64, actual: u64 },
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
                if *n >= 0 && !path.is_empty() && path.iter().all(|p| matches!(p, Natural::Int(_))) =>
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
    let Value::Object(m) = doc else { return Err(LedgerError::BadAddress) };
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
                self.rejected.push(RejectedRow { seq, error: e.clone() });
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
                    return Err(LedgerError::Malformed("an entity cannot be merged into itself"));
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
            return Err(LedgerError::Conflict { entity: eid, expected: r.expect, actual: got.rev });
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

    /// Mutation half of an identity row; `check_identity` has passed.
    fn identify(&mut self, seq: EventSeq, r: &IdentityRow) {
        let key: NameKey = (r.kind, r.scope, r.natural.clone());
        if let Some(target) = r.alias_of {
            let t = self.resolve(target);
            if let Some(old) = r.merged {
                let o = self.resolve(old);
                self.entities.remove(&o);
                self.born.remove(&o);
                self.merged.insert(o, t);
                for v in self.merged.values_mut().chain(self.ids.values_mut()) {
                    if *v == o {
                        *v = t;
                    }
                }
            }
            self.ids.insert(key, t);
            return;
        }
        let doc = r.doc.clone().unwrap_or_else(|| Value::Object(Default::default()));
        let born = canon::to_canon_bytes(&doc).unwrap_or_default();
        if r.kind == EntityKind::Address && doc.get("name").is_some() {
            if let Some(p) = r.scope {
                self.tokens.insert(p, seq);
            }
        }
        self.ids.insert(key, r.id);
        self.born.insert(r.id, born);
        self.entities.insert(
            r.id,
            Entity { id: r.id, kind: r.kind, natural: r.natural.clone(), scope: r.scope, doc, rev: 0, at: r.at },
        );
    }

    /// Mutation half of an edit row; `check_edit` has passed.
    fn edited(&mut self, seq: EventSeq, r: &EditRow, eid: LedgerId, doc: Value) {
        let digest = edit_digest(eid, r.expect, &r.patch);
        self.keys.insert(r.key.clone(), (digest, seq));
        let Some(got) = self.entities.get_mut(&eid) else { return };
        if !canon_eq(&doc, &got.doc) {
            if got.kind == EntityKind::Address && doc.get("name") != got.doc.get("name") {
                if let Some(p) = got.scope {
                    self.tokens.insert(p, seq);
                }
            }
            got.doc = doc;
            got.rev += 1;
            got.at = r.at;
        }
    }

    fn rolled(&mut self, seq: EventSeq, r: &RollupRow) {
        self.keys.insert(r.key.clone(), (rollup_digest(&r.scope, r.n, r.start, r.end), seq));
        let e = self.rollups.entry(r.scope).or_insert(Rollup { events: 0, start: r.start, end: r.end });
        e.events = e.events.saturating_add(r.n);
        e.start = e.start.min(r.start);
        e.end = e.end.max(r.end);
    }

    pub fn entity(&self, id: LedgerId) -> Option<&Entity> {
        self.entities.get(&self.resolve(id))
    }
    /// Follows merges.
    pub fn resolve(&self, id: LedgerId) -> LedgerId {
        let mut cur = id;
        for _ in 0..64 {
            match self.merged.get(&cur) {
                Some(n) if *n != cur => cur = *n,
                _ => break,
            }
        }
        cur
    }
    /// The id issued for a natural key, if any (follows aliases and merges).
    pub fn known(&self, kind: EntityKind, natural: &Natural, scope: Option<PlanetId>) -> Option<LedgerId> {
        self.ids.get(&(kind, scope, natural.clone())).map(|i| self.resolve(*i))
    }
    pub fn sealed(&self) -> Instant {
        self.sealed
    }
    /// Seq of the seal row in force (0 if never sealed).
    pub fn seal_seq(&self) -> EventSeq {
        self.seal_seq
    }
    pub fn rollup(&self, scope: &Scope) -> Option<&Rollup> {
        self.rollups.get(scope)
    }
    /// Last row that renamed an address on this planet (0 if none).
    pub fn map_token(&self, scope: PlanetId) -> EventSeq {
        self.tokens.get(&scope).copied().unwrap_or(EventSeq(0))
    }
    /// Every entity, by id.
    pub fn entities(&self) -> impl Iterator<Item = &Entity> {
        self.entities.values()
    }
    /// Address entities of a planet.
    pub fn places(&self, scope: PlanetId) -> impl Iterator<Item = &Entity> {
        self.entities.values().filter(move |e| e.kind == EntityKind::Address && e.scope == Some(scope))
    }
    pub fn is_stamped(&self) -> bool {
        self.stamped
    }
    /// Seq of the last ledger row applied.
    pub fn loaded(&self) -> EventSeq {
        self.loaded
    }
    /// Stored result of an idempotency key: (content digest, seq).
    pub fn key(&self, key: &str) -> Option<(Hash128, EventSeq)> {
        self.keys.get(key).copied()
    }
    /// Binds a world snapshot to the ledger state: ZERO for an empty ledger, else the hash of the
    /// canonical [entities, ids, rollups, sealed].
    pub fn digest(&self) -> Hash128 {
        if self.entities.is_empty() && self.rollups.is_empty() && self.sealed == Instant::ZERO {
            return Hash128::ZERO;
        }
        let ids: Vec<(&EntityKind, &Option<PlanetId>, &Natural, &LedgerId)> =
            self.ids.iter().map(|((k, s, n), i)| (k, s, n, i)).collect();
        let entities: Vec<&Entity> = self.entities.values().collect();
        let rollups: Vec<(&Scope, &Rollup)> = self.rollups.iter().collect();
        digest_of(&(entities, ids, rollups, self.sealed))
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

fn row_at(row: &RowBody) -> Instant {
    match row {
        RowBody::Identity(r) => r.at,
        RowBody::Edit(r) => r.at,
        RowBody::Rollup(r) => r.end,
        RowBody::Seal { at } => *at,
        RowBody::Event(e) => e.at,
        _ => Instant::ZERO,
    }
}

/// Validating writer: every check happens before a row is produced; the caller commits, then applies.
#[derive(Clone, Debug)]
pub struct Ledger {
    stream: Stream,
    state: LedgerState,
    versions_known: bool,
    scanned: EventSeq,
}

/// Replay live rows up to `upto`. Fails only if the store cannot be read; refused ledger rows are
/// skipped and listed in `rejected`.
fn rebuild<S: EventStore>(record: &Record<S>, upto: EventSeq) -> Result<LedgerState, LedgerError> {
    let mut st = LedgerState::default();
    record.each_live_row_at(EventSeq(1), upto, |row| {
        st.replay(row.seq, &row.body);
        Ok::<(), LedgerError>(())
    })?;
    Ok(st)
}

/// The permanent id the ledger gives (or would give) a formula entity: `derive_id` over
/// `root.domain(LEDGER_ID_DOMAIN)` with key `(scope raw id, natural)`, typed by kind. `root` is
/// `Stream::root(world seed)`. Generators that derive ids of promotable entities (residents, items,
/// settlements) must derive them through this function (or the typed helpers below), so that a
/// promoted entity keeps its generated id (ARCHITECTURE.md 6.1).
pub fn ledger_formula_id(root: Stream, kind: EntityKind, natural: &Natural, scope: Option<PlanetId>) -> LedgerId {
    let s = root.domain(LEDGER_ID_DOMAIN);
    let key = (scope.map(|p| p.0), natural);
    LedgerId(match kind {
        EntityKind::Person => derive_id::<PersonId>(s, key).0,
        EntityKind::Thing => derive_id::<ItemId>(s, key).0,
        EntityKind::Address => derive_id::<PlaceId>(s, key).0,
    })
}

/// `ledger_formula_id` for a person, as a `PersonId`.
pub fn person_formula_id(root: Stream, natural: &Natural, scope: Option<PlanetId>) -> PersonId {
    PersonId(ledger_formula_id(root, EntityKind::Person, natural, scope).0)
}

/// `ledger_formula_id` for a thing, as an `ItemId`.
pub fn item_formula_id(root: Stream, natural: &Natural, scope: Option<PlanetId>) -> ItemId {
    ItemId(ledger_formula_id(root, EntityKind::Thing, natural, scope).0)
}

/// `ledger_formula_id` for an address (scope required by the ledger), as a `PlaceId`.
pub fn place_formula_id(root: Stream, natural: &Natural, scope: PlanetId) -> PlaceId {
    PlaceId(ledger_formula_id(root, EntityKind::Address, natural, Some(scope)).0)
}

impl Ledger {
    /// Verify the record, then reduce its live rows.
    pub fn load<S: EventStore>(seed: WorldSeed, record: &Record<S>) -> Result<Ledger, LedgerError> {
        let rep = record.verify();
        if !rep.ok {
            return Err(LedgerError::Chain(rep.first_bad.unwrap_or(EventSeq(0))));
        }
        let state = rebuild(record, record.head().seq)?;
        let versions_known = state.stamped || matches!(record.versions(), Ok(Some(_)));
        Ok(Ledger { stream: Stream::root(seed), state, versions_known, scanned: record.head().seq })
    }

    /// The ledger as it was when the log ended at `seq` (preview a rollback before writing it).
    pub fn at_point<S: EventStore>(record: &Record<S>, seq: EventSeq) -> Result<LedgerState, LedgerError> {
        rebuild(record, seq)
    }

    /// Catch up with rows committed since the last load/sync (incremental; full rebuild after a branch).
    pub fn sync<S: EventStore>(&mut self, record: &Record<S>) -> Result<(), LedgerError> {
        let head = record.head().seq;
        if head == self.scanned {
            return Ok(());
        }
        if head < self.scanned {
            self.state = rebuild(record, head)?;
        } else {
            let rows = record.rows(self.scanned.next(), head)?;
            if rows.iter().any(|r| matches!(r.body, RowBody::Branch { .. })) {
                self.state = rebuild(record, head)?;
            } else {
                for r in &rows {
                    self.state.replay(r.seq, &r.body);
                }
            }
        }
        if self.state.stamped {
            self.versions_known = true;
        }
        self.scanned = head;
        Ok(())
    }

    pub fn state(&self) -> &LedgerState {
        &self.state
    }

    fn formula_id(&self, kind: EntityKind, natural: &Natural, scope: Option<PlanetId>) -> LedgerId {
        ledger_formula_id(self.stream, kind, natural, scope)
    }

    /// The id a natural key has (issued) or would get (formula). Writes nothing:
    /// "the nameless mass stays a formula".
    pub fn peek(&self, kind: EntityKind, natural: &Natural, scope: Option<PlanetId>) -> Result<LedgerId, LedgerError> {
        natural.validate()?;
        Ok(self.state.known(kind, natural, scope).unwrap_or_else(|| self.formula_id(kind, natural, scope)))
    }

    fn need_versions(&self) -> Result<(), LedgerError> {
        if self.versions_known {
            Ok(())
        } else {
            Err(LedgerError::NoVersions)
        }
    }

    /// Promote a formula entity into a remembered one, or alias a key to an existing entity.
    /// `doc` = `Value::Null` means "no document".
    pub fn prepare_promote(
        &self,
        kind: EntityKind,
        natural: Natural,
        scope: Option<PlanetId>,
        doc: Value,
        same_as: Option<LedgerId>,
        at: Instant,
    ) -> Result<Prepared, LedgerError> {
        natural.validate()?;
        self.need_versions()?;
        let st = &self.state;
        let known = st.known(kind, &natural, scope);
        if let Some(same) = same_as {
            if kind == EntityKind::Address {
                return Err(LedgerError::BadAddress);
            }
            let target = st.resolve(same);
            let t = st.entities.get(&target).ok_or(LedgerError::NoEntity(same))?;
            if t.kind != kind {
                return Err(LedgerError::BadNatural);
            }
            if known == Some(target) {
                return Ok(Prepared::Known(target));
            }
            if at < st.sealed {
                return Err(LedgerError::Sealed(st.sealed));
            }
            let mut merged = None;
            if let Some(k) = known {
                if let Some(e) = st.entities.get(&k) {
                    if has_history(e) {
                        return Err(LedgerError::HasHistory(k));
                    }
                }
                merged = Some(k);
            }
            let id = self.formula_id(kind, &natural, scope);
            return Ok(Prepared::Write(RowBody::Identity(IdentityRow {
                id,
                kind,
                natural,
                scope,
                doc: None,
                alias_of: Some(target),
                merged,
                at,
            })));
        }
        let doc = match doc {
            Value::Null => None,
            Value::Object(m) => Some(Value::Object(m)),
            _ => return Err(LedgerError::BadDoc),
        };
        if let Some(k) = known {
            if let Some(d) = &doc {
                let c = canon::to_canon_bytes(d).map_err(|_| LedgerError::BadDoc)?;
                let born_same = st.born.get(&k).is_some_and(|b| *b == c);
                let now_same = st.entities.get(&k).is_some_and(|e| canon_eq(&e.doc, d));
                if !(born_same || now_same) {
                    return Err(LedgerError::IdCollision(k));
                }
            }
            return Ok(Prepared::Known(k));
        }
        if at < st.sealed {
            return Err(LedgerError::Sealed(st.sealed));
        }
        if kind == EntityKind::Address {
            check_address_key(&natural, scope)?;
            check_address_doc(doc.as_ref().unwrap_or(&Value::Object(Default::default())))?;
        }
        let id = self.formula_id(kind, &natural, scope);
        if st.entities.contains_key(&id) || st.merged.contains_key(&id) {
            return Err(LedgerError::IdCollision(id));
        }
        Ok(Prepared::Write(RowBody::Identity(IdentityRow {
            id,
            kind,
            natural,
            scope,
            doc: Some(doc.unwrap_or_else(|| Value::Object(Default::default()))),
            alias_of: None,
            merged: None,
            at,
        })))
    }

    /// An exact edit with optimistic revision `expected_rev` and idempotency `key`.
    pub fn prepare_edit(
        &self,
        key: &str,
        entity: LedgerId,
        expected_rev: u64,
        patch: Vec<PatchOp>,
        at: Instant,
    ) -> Result<Prepared, LedgerError> {
        if key.is_empty() {
            return Err(LedgerError::KeyReused(String::new()));
        }
        self.need_versions()?;
        let st = &self.state;
        let eid = st.resolve(entity);
        let digest = edit_digest(eid, expected_rev, &patch);
        if let Some((d, seq)) = st.keys.get(key) {
            return if *d == digest {
                Ok(Prepared::Repeat(EditResult { seq: *seq, applied: false, rev: None }))
            } else {
                Err(LedgerError::KeyReused(key.to_string()))
            };
        }
        if at < st.sealed {
            return Err(LedgerError::Sealed(st.sealed));
        }
        let got = st.entities.get(&eid).ok_or(LedgerError::NoEntity(eid))?;
        if got.rev != expected_rev {
            return Err(LedgerError::Conflict { entity: eid, expected: expected_rev, actual: got.rev });
        }
        if at < got.at {
            return Err(LedgerError::NotMonotonic);
        }
        let mut doc = got.doc.clone();
        patch::apply(&mut doc, &patch)?;
        if got.kind == EntityKind::Address {
            check_address_doc(&doc)?;
        }
        Ok(Prepared::Write(RowBody::Edit(EditRow { key: key.to_string(), entity: eid, expect: expected_rev, patch, at })))
    }

    /// Roll up `n > 0` changes in `scope` over [start, end] (far from any observer).
    pub fn prepare_fold(&self, key: &str, scope: Scope, n: u64, start: Instant, end: Instant) -> Result<Prepared, LedgerError> {
        if key.is_empty() {
            return Err(LedgerError::KeyReused(String::new()));
        }
        if n == 0 || end < start {
            return Err(LedgerError::NotMonotonic);
        }
        self.need_versions()?;
        let st = &self.state;
        let digest = rollup_digest(&scope, n, start, end);
        if let Some((d, seq)) = st.keys.get(key) {
            return if *d == digest {
                Ok(Prepared::Repeat(EditResult { seq: *seq, applied: false, rev: None }))
            } else {
                Err(LedgerError::KeyReused(key.to_string()))
            };
        }
        if start < st.sealed {
            return Err(LedgerError::Sealed(st.sealed));
        }
        Ok(Prepared::Write(RowBody::Rollup(RollupRow { key: key.to_string(), scope, n, start, end })))
    }

    /// Move the sealed boundary forward to `at`.
    pub fn prepare_seal(&self, at: Instant) -> Result<Prepared, LedgerError> {
        self.need_versions()?;
        if at < self.state.sealed {
            return Err(LedgerError::NotMonotonic);
        }
        Ok(Prepared::Write(RowBody::Seal { at }))
    }

    /// May the world roll back to the kept point `to`? Refused across the sealed boundary.
    pub fn check_branch(&self, to: EventSeq) -> Result<(), LedgerError> {
        if to < self.state.seal_seq {
            return Err(LedgerError::Sealed(self.state.sealed));
        }
        Ok(())
    }

    /// Apply a row that has just been committed at `seq`. A `Branch` row cannot be applied
    /// incrementally: it returns `Chain(seq)` and the ledger must be reloaded (or `sync`ed). A row
    /// the reducer refuses is skipped exactly as replay would skip it (listed in `rejected`), the
    /// ledger stays in step with the log, and the reason is returned.
    pub fn committed(&mut self, seq: EventSeq, row: &RowBody) -> Result<EditResult, LedgerError> {
        if let RowBody::Branch { .. } = row {
            return Err(LedgerError::Chain(seq));
        }
        if let Some(e) = self.state.replay(seq, row) {
            self.scanned = self.scanned.max(seq);
            return Err(e);
        }
        if self.state.stamped {
            self.versions_known = true;
        }
        self.scanned = self.scanned.max(seq);
        let rev = match row {
            RowBody::Edit(r) => self.state.entity(r.entity).map(|e| e.rev),
            RowBody::Identity(_) => Some(0),
            _ => None,
        };
        Ok(EditResult { seq, applied: true, rev })
    }

    /// Check `body` against the state the log will have just before it: the synced state plus the
    /// ledger rows already pending in the record (on a scratch copy when there are any).
    fn check_against_pending<S: EventStore>(&self, record: &Record<S>, body: &RowBody) -> Result<(), LedgerError> {
        let pending = record.pending_rows();
        let base = record.head().seq.0.saturating_add(1); // a manifest row may come first
        let seq = EventSeq(base.saturating_add(pending.len() as u64 + 1));
        if !pending.iter().any(|(_, b)| b.is_ledger()) {
            return self.state.check(seq, body);
        }
        let mut st = self.state.clone();
        for (i, (_, b)) in pending.iter().enumerate() {
            st.apply(EventSeq(base.saturating_add(i as u64 + 1)), b)?;
        }
        st.check(seq, body)
    }

    /// Commit a prepared row (together with any rows pending in the record) and apply it.
    ///
    /// Refreshes the record and syncs first, then re-checks the row against that state: a row is
    /// committed only if replay will accept it. An idempotent repeat that another writer committed
    /// in the meantime returns its stored result (`applied: false`); a promotion of a key another
    /// writer promoted with the same document returns the known id. If the commit fails the row is
    /// taken back out of the record's pending queue (nothing stale is left to be written later).
    pub fn write<S: EventStore>(&mut self, record: &mut Record<S>, p: Prepared) -> Result<Written, crate::error::CoreError> {
        match p {
            Prepared::Known(id) => Ok(Written { result: EditResult { seq: EventSeq(0), applied: false, rev: None }, id: Some(id) }),
            Prepared::Repeat(r) => Ok(Written { result: r, id: None }),
            Prepared::Write(body) => {
                record.refresh()?;
                self.sync(record)?;
                let id = match &body {
                    RowBody::Identity(r) => Some(r.alias_of.map_or(r.id, |t| self.state.resolve(t))),
                    RowBody::Edit(r) => Some(self.state.resolve(r.entity)),
                    _ => None,
                };
                // Idempotency against rows another writer committed since prepare.
                let keyed = match &body {
                    RowBody::Edit(r) => Some((r.key.as_str(), edit_digest(self.state.resolve(r.entity), r.expect, &r.patch))),
                    RowBody::Rollup(r) => Some((r.key.as_str(), rollup_digest(&r.scope, r.n, r.start, r.end))),
                    _ => None,
                };
                if let Some((key, digest)) = keyed {
                    if let Some((d, seq)) = self.state.key(key) {
                        if d == digest {
                            return Ok(Written { result: EditResult { seq, applied: false, rev: None }, id });
                        }
                        return Err(LedgerError::KeyReused(key.to_string()).into());
                    }
                }
                if let RowBody::Identity(r) = &body {
                    if r.alias_of.is_none() {
                        if let Some(k) = self.state.known(r.kind, &r.natural, r.scope) {
                            let doc = r.doc.clone().unwrap_or_else(|| Value::Object(Default::default()));
                            let same = canon::to_canon_bytes(&doc)
                                .ok()
                                .is_some_and(|c| self.state.born.get(&k).is_some_and(|b| *b == c));
                            if same {
                                return Ok(Written { result: EditResult { seq: EventSeq(0), applied: false, rev: None }, id: Some(k) });
                            }
                        }
                    } else if self.state.known(r.kind, &r.natural, r.scope) == id {
                        return Ok(Written { result: EditResult { seq: EventSeq(0), applied: false, rev: None }, id });
                    }
                }
                self.check_against_pending(record, &body)?;
                record.add(row_at(&body), body.clone());
                let head = match record.commit(None) {
                    Ok(h) => h,
                    Err(e) => {
                        record.take_last_pending();
                        return Err(e.into());
                    }
                };
                self.sync(record)?;
                let rev = match (&body, id) {
                    (RowBody::Edit(_), Some(i)) => self.state.entity(i).map(|e| e.rev),
                    (RowBody::Identity(_), Some(i)) => self.state.entity(i).map(|e| e.rev),
                    _ => None,
                };
                Ok(Written { result: EditResult { seq: head.seq, applied: true, rev }, id })
            }
        }
    }
}

