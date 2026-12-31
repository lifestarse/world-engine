//! File paths, locking, opening, segment reading and repair of the directory store, and the shared store wrapper.

use super::*;

impl<S: EventStore> EventStore for Shared<S> {
    fn head(&self) -> Head {
        self.0.borrow().head()
    }
    fn append(
        &mut self,
        rows: &[Row],
        snapshot: Option<&SnapshotWrite>,
    ) -> Result<Head, StoreError> {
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
    fn write_behind(&mut self, on: bool) {
        self.0.borrow_mut().write_behind(on);
    }
}

pub(super) fn io_err(e: impl core::fmt::Display) -> StoreError {
    StoreError::Io(e.to_string())
}

pub(super) fn seg_of(seq: EventSeq) -> u64 {
    (seq.0.max(1) - 1) / SEGMENT_ROWS
}

/// Write `path.tmp`, fsync it, rename over `path`, then fsync the directory (best effort).
pub(super) fn put_file(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let tmp = path.with_extension(format!(
        "{}tmp",
        path.extension()
            .map(|e| format!("{}.", e.to_string_lossy()))
            .unwrap_or_default()
    ));
    {
        let mut f = std::fs::File::create(&tmp).map_err(io_err)?;
        f.write_all(bytes).map_err(io_err)?;
        f.sync_all().map_err(io_err)?;
    }
    rename_synced(&tmp, path)
}

/// Writes the anchor file.
pub(super) fn write_anchor_at(path: &Path, h: Head) -> Result<(), StoreError> {
    let a = AnchorFile {
        seq: h.seq.0,
        head: h.hash.hex(),
    };
    put_file(path, &canon::to_canon_bytes(&a)?)
}

/// Rename `from` over `to`, then fsync the directory (best effort).
pub(super) fn rename_synced(from: &Path, to: &Path) -> Result<(), StoreError> {
    std::fs::rename(from, to).map_err(io_err)?;
    if let Some(dir) = to.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

pub(super) fn read_opt(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(e)),
    }
}

impl DirStore {
    pub(super) fn log_dir(&self) -> PathBuf {
        self.dir.join("log")
    }

    pub(super) fn segment_path(&self, k: u64) -> PathBuf {
        self.log_dir().join(format!("{k:06}.jsonl"))
    }

    pub(super) fn anchor_path(&self) -> PathBuf {
        self.dir.join("head.anchor")
    }

    pub(super) fn snapshot_path(&self) -> PathBuf {
        self.dir.join("snapshot.json")
    }

    pub(super) fn snapshot_tmp(&self) -> PathBuf {
        self.dir.join("snapshot.json.pending")
    }

    pub(super) fn kept_path(&self, seq: EventSeq) -> PathBuf {
        self.dir.join("kept").join(format!("{:020}.json", seq.0))
    }

    pub(super) fn checkpoint_path(&self, seq: EventSeq) -> PathBuf {
        self.dir
            .join("checkpoints")
            .join(format!("{:020}.json", seq.0))
    }

    pub(super) fn manifest_path(&self) -> PathBuf {
        self.dir.join("manifest.json")
    }

    pub(super) fn lock_path(dir: &Path) -> PathBuf {
        dir.join("lock")
    }

    /// Take the writer lock: an exclusive OS advisory lock on `lock` (never deleted, so two
    /// processes can never lock two different files). The pid is written in for diagnostics.
    /// Where the filesystem has no advisory locks, falls back to the pid recorded in the file: a
    /// lock whose process no longer exists (checked on Linux via /proc) is taken over.
    pub(super) fn acquire(dir: &Path) -> Result<std::fs::File, StoreError> {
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
                if let Some(pid) = text
                    .lines()
                    .find_map(|l| l.strip_prefix("pid "))
                    .and_then(|p| p.trim().parse::<u32>().ok())
                {
                    let alive =
                        Path::new("/proc").is_dir() && Path::new(&format!("/proc/{pid}")).exists();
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
        let _ = f
            .write_all(format!("we-core DirStore writer\npid {}\n", std::process::id()).as_bytes());
        let _ = f.sync_all();
        Ok(f)
    }

    /// For tools: clear the lock file if no live writer holds it. With OS locks a crashed writer
    /// never needs this (the OS released its lock); a live writer's lock is never broken
    /// (`Locked`).
    pub fn break_lock(dir: &Path) -> Result<(), StoreError> {
        let path = Self::lock_path(dir);
        let f = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
        {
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
            return Err(StoreError::Io(format!(
                "a store already exists in {}",
                dir.display()
            )));
        }
        for sub in ["log", "kept", "checkpoints"] {
            std::fs::create_dir_all(dir.join(sub)).map_err(io_err)?;
        }
        let lock = Self::acquire(dir)?;
        let s = DirStore {
            dir: dir.to_path_buf(),
            head: Head::EMPTY,
            read_only: false,
            lock: Some(lock),
            anchor_lag: None,
            anchor_read: None,
            ahead_of_disk: false,
            behind: None,
        };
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
        let mut s = DirStore {
            dir: dir.to_path_buf(),
            head: Head::EMPTY,
            read_only: false,
            lock: Some(lock),
            anchor_lag: None,
            anchor_read: None,
            ahead_of_disk: false,
            behind: None,
        };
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
        let mut s = DirStore {
            dir: dir.to_path_buf(),
            head: Head::EMPTY,
            read_only: true,
            lock: None,
            anchor_lag: None,
            anchor_read: None,
            ahead_of_disk: false,
            behind: None,
        };
        // Before the log: a commit that ends in between moves the head past this anchor, never the anchor past the
        // head. A missing or malformed anchor stays None here and is reported by whoever asks for it.
        s.anchor_read = s.anchor().ok().flatten();
        s.head = s.scan_head(false)?;
        s.anchor_lag = s.lag_in_files();
        Ok(s)
    }

    /// What the last durable commit left undone, as the files show it. A missing or malformed anchor is no
    /// lag but damage: `Record::open` and `Record::verify` report it.
    pub(super) fn lag_in_files(&self) -> Option<String> {
        let mut lag: Vec<String> = Vec::new();
        match self.committed_pending() {
            Ok(Some(_)) => lag.push("snapshot rename pending".into()),
            Ok(None) => {}
            Err(e) => lag.push(format!("pending snapshot unreadable: {e}")),
        }
        if let Ok(Some(a)) = self.anchor() {
            if a.seq < self.head.seq {
                lag.push(format!(
                    "anchor at row {}, head at row {}",
                    a.seq.0, self.head.seq.0
                ));
            }
        }
        (!lag.is_empty()).then(|| lag.join("; "))
    }

    pub(super) fn segments(&self) -> Result<Vec<u64>, StoreError> {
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
    pub(super) fn read_segment(&self, k: u64) -> Result<SegScan, StoreError> {
        let Some(bytes) = read_opt(&self.segment_path(k))? else {
            return Ok(SegScan {
                rows: Vec::new(),
                last_commit: None,
            });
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
                let text = core::str::from_utf8(rest).map_err(|_| {
                    StoreError::Corrupt(format!("segment {k} line {}: bad commit marker", i + 1))
                })?;
                let mut parts = text.split(' ');
                let seq = parts.next().and_then(|s| s.parse::<u64>().ok());
                let hash = parts.next().and_then(Hash128::from_hex);
                let last = rows.last();
                match (seq, hash, last) {
                    (Some(s), Some(h), Some(r))
                        if r.seq.0 == s && r.hash == h && parts.next().is_none() =>
                    {
                        last_commit = Some((EventSeq(s), end as u64));
                    }
                    _ => {
                        return Err(StoreError::Corrupt(format!(
                            "segment {k} line {}: commit marker does not match its row",
                            i + 1
                        )))
                    }
                }
                continue;
            }
            let row: Row = serde_json::from_slice(line)
                .map_err(|e| StoreError::Corrupt(format!("segment {k} line {}: {e}", i + 1)))?;
            let want = EventSeq(k * SEGMENT_ROWS + rows.len() as u64 + 1);
            if row.seq != want {
                return Err(StoreError::Corrupt(format!(
                    "segment {k}: expected {want}, found {}",
                    row.seq
                )));
            }
            rows.push(row);
        }
        Ok(SegScan { rows, last_commit })
    }

    /// The committed head: the row named by the last commit marker of the log. With `repair`,
    /// everything after that marker is removed (torn tail, complete rows of an uncommitted batch,
    /// later segments), so the files hold exactly the committed log.
    pub(super) fn scan_head(&self, repair: bool) -> Result<Head, StoreError> {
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
                    .ok_or_else(|| {
                        StoreError::Corrupt(format!(
                            "segment {k}: commit marker names a missing row"
                        ))
                    })?;
                found = Some((
                    k,
                    Head {
                        seq: row.seq,
                        hash: row.hash,
                    },
                    end,
                ));
                break;
            }
            drop_after.push(k);
        }
        if repair {
            if let Some((k, _, end)) = found {
                let path = self.segment_path(k);
                let len = std::fs::metadata(&path).map_err(io_err)?.len();
                if len > end {
                    let f = std::fs::OpenOptions::new()
                        .write(true)
                        .open(&path)
                        .map_err(io_err)?;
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

    pub(super) fn recover(&mut self) -> Result<(), StoreError> {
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
                let seq = name
                    .strip_suffix(".json")
                    .and_then(|s| s.parse::<u64>().ok());
                match seq {
                    Some(s) if s <= self.head.seq.0 => {}
                    _ => std::fs::remove_file(e.path()).map_err(io_err)?,
                }
            }
        }
        // Catch the anchor up if a previous anchor write failed after a durable commit.
        if let Ok(Some(a)) = self.anchor() {
            if a.seq < self.head.seq {
                // Nobody knows whether the disk has the rows behind the anchor: a sync that failed says so only once. What
                // was read of them is written anew.
                for k in seg_of(a.seq)..=seg_of(self.head.seq) {
                    let path = self.segment_path(k);
                    put_file(&path, &std::fs::read(&path).map_err(io_err)?)?;
                }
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
    pub(super) fn committed_pending(&self) -> Result<Option<Vec<u8>>, StoreError> {
        let Some(bytes) = read_opt(&self.snapshot_tmp())? else {
            return Ok(None);
        };
        for k in (0..=seg_of(self.head.seq)).rev() {
            let rows = self.rows(
                EventSeq(k * SEGMENT_ROWS + 1),
                EventSeq((k + 1) * SEGMENT_ROWS),
            )?;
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
    pub(super) fn finish_pending_rename(&self) -> Result<(), StoreError> {
        if self.committed_pending()?.is_some() {
            rename_synced(&self.snapshot_tmp(), &self.snapshot_path())?;
        }
        Ok(())
    }
}
