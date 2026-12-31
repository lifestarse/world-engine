//! The directory store's appends with undo, its reads, checkpoint and anchor writing, its path, and the release of its lock.

use super::*;

impl DirStore {
    pub(super) fn write_anchor(&self, h: Head) -> Result<(), StoreError> {
        write_anchor_at(&self.anchor_path(), h)?;
        if let Some(behind) = &self.behind {
            behind.caught_up();
        }
        Ok(())
    }

    /// Waits until the disk has all rows that were written; the lag of the anchor after them.
    fn on_disk(&self) -> Option<String> {
        self.behind.as_ref().and_then(behind::Behind::settle)
    }

    /// Directory of this store.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for DirStore {
    fn drop(&mut self) {
        // The last rows go down before anybody else may open the store.
        self.behind = None;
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
        // Snapshots and manifests are waited for: their files are put in place by the rows that name them.
        let mut waits = !self.ahead_of_disk || snapshot.is_some() || manifest_row.is_some();
        if !waits && self.behind.is_none() {
            self.behind = behind::Behind::new(self.anchor_path(), std::fs::File::sync_all);
            waits = self.behind.is_none();
        }
        if waits {
            self.on_disk();
        }
        self.behind.as_ref().map_or(Ok(()), behind::Behind::check)?;
        self.finish_pending_rename()?;
        let last_seq = rows[rows.len() - 1].seq;
        let mut undo_files: Vec<PathBuf> = Vec::new();
        let mut undo_lens: Vec<(PathBuf, Option<u64>)> = Vec::new();
        let mut unsynced = Vec::new();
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
                if waits {
                    f.sync_all().map_err(io_err)?;
                } else {
                    unsynced.push((path, f));
                }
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
        // Rows are durable, or on their way: the commit happened. What fails from here on is reported as lag.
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
        match &self.behind {
            Some(behind) if !waits => behind.give(unsynced, self.head),
            _ => {
                if let Err(e) = self.write_anchor(self.head) {
                    lag.push(format!("anchor not written: {e}"));
                }
            }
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
        if let Some(a) = self.anchor_read {
            return Ok(Some(a));
        }
        self.on_disk();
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
        let late = self.on_disk();
        self.anchor_lag.clone().or(late)
    }
    fn write_behind(&mut self, on: bool) {
        self.ahead_of_disk = on;
    }
}

pub(super) fn commit_line(h: Head) -> Vec<u8> {
    format!("#commit {} {}\n", h.seq.0, h.hash.hex()).into_bytes()
}
