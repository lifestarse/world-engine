use super::*;

impl Ledger {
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
            let t = st
                .entities
                .get(&target)
                .ok_or(LedgerError::NoEntity(same))?;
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
                Ok(Prepared::Repeat(EditResult {
                    seq: *seq,
                    applied: false,
                    rev: None,
                }))
            } else {
                Err(LedgerError::KeyReused(key.to_string()))
            };
        }
        if at < st.sealed {
            return Err(LedgerError::Sealed(st.sealed));
        }
        let got = st.entities.get(&eid).ok_or(LedgerError::NoEntity(eid))?;
        if got.rev != expected_rev {
            return Err(LedgerError::Conflict {
                entity: eid,
                expected: expected_rev,
                actual: got.rev,
            });
        }
        if at < got.at {
            return Err(LedgerError::NotMonotonic);
        }
        let mut doc = got.doc.clone();
        patch::apply(&mut doc, &patch)?;
        if got.kind == EntityKind::Address {
            check_address_doc(&doc)?;
        }
        Ok(Prepared::Write(RowBody::Edit(EditRow {
            key: key.to_string(),
            entity: eid,
            expect: expected_rev,
            patch,
            at,
        })))
    }

    /// Roll up `n > 0` changes in `scope` over [start, end] (far from any observer).
    pub fn prepare_fold(
        &self,
        key: &str,
        scope: Scope,
        n: u64,
        start: Instant,
        end: Instant,
    ) -> Result<Prepared, LedgerError> {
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
                Ok(Prepared::Repeat(EditResult {
                    seq: *seq,
                    applied: false,
                    rev: None,
                }))
            } else {
                Err(LedgerError::KeyReused(key.to_string()))
            };
        }
        if start < st.sealed {
            return Err(LedgerError::Sealed(st.sealed));
        }
        Ok(Prepared::Write(RowBody::Rollup(RollupRow {
            key: key.to_string(),
            scope,
            n,
            start,
            end,
        })))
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
        Ok(EditResult {
            seq,
            applied: true,
            rev,
        })
    }

    /// Check `body` against the state the log will have just before it: the synced state plus the
    /// ledger rows already pending in the record (on a scratch copy when there are any).
    pub(in super::super) fn check_against_pending<S: EventStore>(
        &self,
        record: &Record<S>,
        body: &RowBody,
    ) -> Result<(), LedgerError> {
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
    pub fn write<S: EventStore>(
        &mut self,
        record: &mut Record<S>,
        p: Prepared,
    ) -> Result<Written, crate::error::CoreError> {
        match p {
            Prepared::Known(id) => Ok(Written {
                result: EditResult {
                    seq: EventSeq(0),
                    applied: false,
                    rev: None,
                },
                id: Some(id),
            }),
            Prepared::Repeat(r) => Ok(Written {
                result: r,
                id: None,
            }),
            Prepared::Write(body) => {
                record.refresh()?;
                self.sync(record)?;
                let id = match &body {
                    RowBody::Identity(r) => {
                        Some(r.alias_of.map_or(r.id, |t| self.state.resolve(t)))
                    }
                    RowBody::Edit(r) => Some(self.state.resolve(r.entity)),
                    _ => None,
                };
                // Idempotency against rows another writer committed since prepare.
                let keyed = match &body {
                    RowBody::Edit(r) => Some((
                        r.key.as_str(),
                        edit_digest(self.state.resolve(r.entity), r.expect, &r.patch),
                    )),
                    RowBody::Rollup(r) => {
                        Some((r.key.as_str(), rollup_digest(&r.scope, r.n, r.start, r.end)))
                    }
                    _ => None,
                };
                if let Some((key, digest)) = keyed {
                    if let Some((d, seq)) = self.state.key(key) {
                        if d == digest {
                            return Ok(Written {
                                result: EditResult {
                                    seq,
                                    applied: false,
                                    rev: None,
                                },
                                id,
                            });
                        }
                        return Err(LedgerError::KeyReused(key.to_string()).into());
                    }
                }
                if let RowBody::Identity(r) = &body {
                    if r.alias_of.is_none() {
                        if let Some(k) = self.state.known(r.kind, &r.natural, r.scope) {
                            let doc = r
                                .doc
                                .clone()
                                .unwrap_or_else(|| Value::Object(Default::default()));
                            let same = canon::to_canon_bytes(&doc)
                                .ok()
                                .is_some_and(|c| self.state.born.get(&k).is_some_and(|b| *b == c));
                            if same {
                                return Ok(Written {
                                    result: EditResult {
                                        seq: EventSeq(0),
                                        applied: false,
                                        rev: None,
                                    },
                                    id: Some(k),
                                });
                            }
                        }
                    } else if self.state.known(r.kind, &r.natural, r.scope) == id {
                        return Ok(Written {
                            result: EditResult {
                                seq: EventSeq(0),
                                applied: false,
                                rev: None,
                            },
                            id,
                        });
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
                Ok(Written {
                    result: EditResult {
                        seq: head.seq,
                        applied: true,
                        rev,
                    },
                    id,
                })
            }
        }
    }
}
