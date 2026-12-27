use super::*;

impl LedgerState {
    /// Mutation half of an identity row; `check_identity` has passed.
    pub(in super::super) fn identify(&mut self, seq: EventSeq, r: &IdentityRow) {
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
        let doc = r
            .doc
            .clone()
            .unwrap_or_else(|| Value::Object(Default::default()));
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
            Entity {
                id: r.id,
                kind: r.kind,
                natural: r.natural.clone(),
                scope: r.scope,
                doc,
                rev: 0,
                at: r.at,
            },
        );
    }

    /// Mutation half of an edit row; `check_edit` has passed.
    pub(in super::super) fn edited(
        &mut self,
        seq: EventSeq,
        r: &EditRow,
        eid: LedgerId,
        doc: Value,
    ) {
        let digest = edit_digest(eid, r.expect, &r.patch);
        self.keys.insert(r.key.clone(), (digest, seq));
        let Some(got) = self.entities.get_mut(&eid) else {
            return;
        };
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

    pub(in super::super) fn rolled(&mut self, seq: EventSeq, r: &RollupRow) {
        self.keys.insert(
            r.key.clone(),
            (rollup_digest(&r.scope, r.n, r.start, r.end), seq),
        );
        let e = self.rollups.entry(r.scope).or_insert(Rollup {
            events: 0,
            start: r.start,
            end: r.end,
        });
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
    pub fn known(
        &self,
        kind: EntityKind,
        natural: &Natural,
        scope: Option<PlanetId>,
    ) -> Option<LedgerId> {
        self.ids
            .get(&(kind, scope, natural.clone()))
            .map(|i| self.resolve(*i))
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
        self.entities
            .values()
            .filter(move |e| e.kind == EntityKind::Address && e.scope == Some(scope))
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

pub(in super::super) fn row_at(row: &RowBody) -> Instant {
    match row {
        RowBody::Identity(r) => r.at,
        RowBody::Edit(r) => r.at,
        RowBody::Rollup(r) => r.end,
        RowBody::Seal { at } => *at,
        RowBody::Event(e) => e.at,
        _ => Instant::ZERO,
    }
}

/// Replay live rows up to `upto`. Fails only if the store cannot be read; refused ledger rows are
/// skipped and listed in `rejected`.
pub(in super::super) fn rebuild<S: EventStore>(
    record: &Record<S>,
    upto: EventSeq,
) -> Result<LedgerState, LedgerError> {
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
pub fn ledger_formula_id(
    root: Stream,
    kind: EntityKind,
    natural: &Natural,
    scope: Option<PlanetId>,
) -> LedgerId {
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
        Ok(Ledger {
            stream: Stream::root(seed),
            state,
            versions_known,
            scanned: record.head().seq,
        })
    }

    /// The ledger as it was when the log ended at `seq` (preview a rollback before writing it).
    pub fn at_point<S: EventStore>(
        record: &Record<S>,
        seq: EventSeq,
    ) -> Result<LedgerState, LedgerError> {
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
            if rows
                .iter()
                .any(|r| matches!(r.body, RowBody::Branch { .. }))
            {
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

    pub(in super::super) fn formula_id(
        &self,
        kind: EntityKind,
        natural: &Natural,
        scope: Option<PlanetId>,
    ) -> LedgerId {
        ledger_formula_id(self.stream, kind, natural, scope)
    }

    /// The id a natural key has (issued) or would get (formula). Writes nothing:
    /// "the nameless mass stays a formula".
    pub fn peek(
        &self,
        kind: EntityKind,
        natural: &Natural,
        scope: Option<PlanetId>,
    ) -> Result<LedgerId, LedgerError> {
        natural.validate()?;
        Ok(self
            .state
            .known(kind, natural, scope)
            .unwrap_or_else(|| self.formula_id(kind, natural, scope)))
    }

    pub(in super::super) fn need_versions(&self) -> Result<(), LedgerError> {
        if self.versions_known {
            Ok(())
        } else {
            Err(LedgerError::NoVersions)
        }
    }
}
