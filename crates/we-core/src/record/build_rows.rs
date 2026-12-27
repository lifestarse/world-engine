use super::*;

impl DirStore {
    pub(in super::super) fn write_anchor(&self, h: Head) -> Result<(), StoreError> {
        let a = AnchorFile {
            seq: h.seq.0,
            head: h.hash.hex(),
        };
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

    fn append(
        &mut self,
        rows: &[Row],
        snapshot: Option<&SnapshotWrite>,
    ) -> Result<Head, StoreError> {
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
                    buf.extend_from_slice(&commit_line(Head {
                        seq: last.seq,
                        hash: last.hash,
                    }));
                }
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map_err(io_err)?;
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
        self.head = Head {
            seq: last.seq,
            hash: last.hash,
        };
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
            out.extend(
                scan.rows
                    .into_iter()
                    .filter(|r| r.seq >= from && r.seq <= to),
            );
        }
        if out.len() as u64 != to.0 - from.0 + 1 {
            return Err(StoreError::Corrupt(format!(
                "rows {from}..={to} incomplete"
            )));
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
            if let Some(s) = name
                .strip_suffix(".json")
                .and_then(|s| s.parse::<u64>().ok())
            {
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
                    return Err(StoreError::Corrupt(format!(
                        "checkpoint at {seq} already exists"
                    )));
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
        let Some(b) = read_opt(&self.anchor_path())? else {
            return Ok(None);
        };
        let a: AnchorFile = serde_json::from_slice(&b)
            .map_err(|_| StoreError::Corrupt("anchor malformed".into()))?;
        let hash = Hash128::from_hex(&a.head)
            .ok_or_else(|| StoreError::Corrupt("anchor malformed".into()))?;
        Ok(Some(Head {
            seq: EventSeq(a.seq),
            hash,
        }))
    }
    fn manifest(&self) -> Result<Option<Versions>, StoreError> {
        match read_opt(&self.manifest_path())? {
            None => Ok(None),
            Some(b) => serde_json::from_slice(&b)
                .map(Some)
                .map_err(|e| StoreError::Corrupt(format!("manifest: {e}"))),
        }
    }
    fn anchor_lag(&self) -> Option<String> {
        self.anchor_lag.clone()
    }
}

impl Index {
    pub(in super::super) fn note(&mut self, r: &Row) {
        self.last_at = r.at;
        match &r.body {
            RowBody::Branch { to } => self.branches.push((r.seq, *to)),
            RowBody::Snapshot { hash, kept } => {
                self.last_snapshot = Some((r.seq, *hash));
                if *kept {
                    self.kept.insert(r.seq, *hash);
                }
            }
            RowBody::Checkpoint { scope, year, hash } => self.checkpoints.push(CheckpointMark {
                seq: r.seq,
                scope: *scope,
                year: *year,
                hash: *hash,
            }),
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

impl<S: EventStore> Record<S> {
    /// Open over a store: indexes the log and checks the anchor (problems make the record read-only).
    pub fn open(store: S) -> Result<Record<S>, StoreError> {
        let mut r = Record {
            head: Head::EMPTY,
            store,
            pending: Vec::new(),
            read_only: None,
            index: Index::default(),
        };
        r.rebuild()?;
        r.read_only = r.check_anchor();
        Ok(r)
    }

    pub(in super::super) fn rebuild(&mut self) -> Result<(), StoreError> {
        let head = self.store.head();
        let mut index = Index::default();
        let mut next = EventSeq(1);
        while next <= head.seq {
            let to = EventSeq((next.0 + SCAN_CHUNK - 1).min(head.seq.0));
            for row in self.store.rows(next, to)? {
                if row.seq != next {
                    return Err(StoreError::Corrupt(format!(
                        "expected row {next}, found {}",
                        row.seq
                    )));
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

    pub(in super::super) fn check_anchor(&self) -> Option<String> {
        match self.store.anchor() {
            Err(_) => Some("anchor unreadable".into()),
            Ok(None) => Some("anchor missing".into()),
            Ok(Some(a)) => {
                if a.seq > self.head.seq {
                    return Some("log rolled back (fewer rows than anchor)".into());
                }
                if a.seq.0 == 0 {
                    return if a.hash == Hash128::ZERO {
                        None
                    } else {
                        Some("anchor unreadable".into())
                    };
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
    pub(in super::super) fn build_rows(
        &self,
        extra: Option<(Instant, RowBody)>,
    ) -> Result<Vec<Row>, StoreError> {
        if self.pending.is_empty() && extra.is_none() {
            return Ok(Vec::new());
        }
        let mut bodies: Vec<(Instant, RowBody)> = Vec::with_capacity(self.pending.len() + 2);
        let has_manifest = self
            .pending
            .iter()
            .any(|(_, b)| matches!(b, RowBody::Manifest(_)));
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
}
