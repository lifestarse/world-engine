//! Opens, indexes and stamps the record, queues and commits rows, handles snapshots, checkpoints and branches, and verifies the log.

use super::*;

impl<S: EventStore> Record<S> {
    pub(super) fn writable(&self) -> Result<(), StoreError> {
        match &self.read_only {
            Some(r) => Err(StoreError::ReadOnly(r.clone())),
            None => Ok(()),
        }
    }

    pub(super) fn last_pending_at(&self) -> Instant {
        self.pending.last().map_or(self.index.last_at, |(at, _)| *at)
    }

    pub(super) fn commit_rows(&mut self, built: Built, snapshot: Option<&SnapshotWrite>) -> Result<Head, StoreError> {
        if built.rows.is_empty() {
            return Ok(self.head);
        }
        let head = match self.store.append(&built.rows, snapshot) {
            Ok(head) => head,
            Err(e) => {
                self.take_back(built);
                return Err(e);
            }
        };
        for r in &built.rows {
            self.index.note(r);
        }
        self.head = head;
        Ok(head)
    }

    /// Rows that were not written wait again as before.
    fn take_back(&mut self, built: Built) {
        let waited = built.rows.into_iter().skip(built.before).take(built.waited);
        self.pending = waited.map(|r| (r.at, r.body)).collect();
    }

    /// Commit pending rows; optionally store a snapshot in the same atomic write (its `Snapshot` mark
    /// is the last row, dated like the last pending row). On failure seq, head and pending are
    /// restored exactly (nothing in memory moved).
    pub fn commit(&mut self, snapshot: Option<SnapshotWrite>) -> Result<Head, StoreError> {
        self.writable()?;
        let extra = snapshot
            .as_ref()
            .map(|s| (self.last_pending_at(), RowBody::Snapshot { hash: hash128(&s.bytes), kept: s.keep }));
        let built = self.build_rows(extra)?;
        self.commit_rows(built, snapshot.as_ref())
    }

    /// Commit pending rows plus a history checkpoint of `scope` at `year`; returns the seq of its mark.
    pub fn checkpoint(&mut self, scope: Scope, year: i64, at: Instant, bytes: &[u8]) -> Result<EventSeq, StoreError> {
        self.writable()?;
        let built = self.build_rows(Some((at, RowBody::Checkpoint { scope, year, hash: hash128(bytes) })))?;
        let seq = built.rows.last().map_or(self.head.seq, |r| r.seq);
        if let Err(e) = self.store.put_checkpoint(seq, bytes) {
            self.take_back(built);
            return Err(e);
        }
        self.commit_rows(built, None)?;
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

    /// Open over a store: indexes the log and checks the anchor (problems make the record read-only).
    pub fn open(store: S) -> Result<Record<S>, StoreError> {
        let mut r = Record { head: Head::EMPTY, store, pending: Vec::new(), read_only: None, index: Index::default() };
        r.rebuild()?;
        r.read_only = r.check_anchor();
        Ok(r)
    }

    pub(super) fn rebuild(&mut self) -> Result<(), StoreError> {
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

    pub(super) fn check_anchor(&self) -> Option<String> {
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

    /// Rows that a commit writes: manifest (first commit of a stamped store), pending, extra. The pending ones go into them, for a
    /// long skip has gigabytes of them; if the commit fails they go back (`take_back`). On an error here nothing moved.
    pub(super) fn build_rows(&mut self, extra: Option<(Instant, RowBody)>) -> Result<Built, StoreError> {
        if self.pending.is_empty() && extra.is_none() {
            return Ok(Built::default());
        }
        let mut manifest = None;
        let has_manifest = self.pending.iter().any(|(_, b)| matches!(b, RowBody::Manifest(_)));
        if self.head.seq.0 == 0 && !has_manifest && self.index.manifest.is_none() {
            if let Some(v) = self.store.manifest()? {
                manifest = Some((Instant::ZERO, RowBody::Manifest(v)));
            }
        }
        let mut links = Vec::with_capacity(self.pending.len() + 2);
        let mut last = self.head;
        for (at, body) in manifest.iter().chain(&self.pending).chain(&extra) {
            let seq = last.seq.next();
            last = Head { seq, hash: Row::link(last.hash, seq, *at, body)? };
            links.push(last);
        }
        let (before, waited) = (usize::from(manifest.is_some()), self.pending.len());
        let bodies = manifest.into_iter().chain(std::mem::take(&mut self.pending)).chain(extra);
        let rows = bodies.zip(links).map(|((at, body), Head { seq, hash })| Row { seq, at, body, hash }).collect();
        Ok(Built { rows, before, waited })
    }
}

impl Index {
    pub(super) fn note(&mut self, r: &Row) {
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
