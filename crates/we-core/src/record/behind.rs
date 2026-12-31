//! The way of written rows to the disk behind the answers: a thread that syncs the log and then moves the anchor. The rows
//! are in their files before the append returns, so a killed program loses none of them.

use super::store_files::{io_err, write_anchor_at};
use super::{Head, StoreError};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

/// What is still to be brought to the disk, and what went wrong on the way.
#[derive(Debug, Default)]
struct Due {
    /// Segments with rows that are written and not synced, in the order of the log.
    files: Vec<(PathBuf, File)>,
    /// The head after those rows; the anchor follows it.
    head: Option<Head>,
    /// The thread syncs what it took.
    busy: bool,
    done: bool,
    /// Rows that may not be on the disk. For good: a second sync of the same file can say that all is well though the first
    /// has lost its pages, so nothing is synced and the anchor stays until the store is opened again and reads its log.
    failed: Option<String>,
    /// The anchor stayed behind.
    lag: Option<String>,
}

#[derive(Debug)]
struct Desk {
    due: Mutex<Due>,
    changed: Condvar,
    /// How a file is brought to the disk; a test puts a disk that fails in its place.
    sync: Sync,
}

type Sync = fn(&File) -> std::io::Result<()>;

impl Desk {
    fn due(&self) -> MutexGuard<'_, Due> {
        self.due.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, due: MutexGuard<'a, Due>) -> MutexGuard<'a, Due> {
        self.changed
            .wait(due)
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// While the disk is slow the rows of many appends gather and go down together.
    fn work(&self, anchor: &Path) {
        let mut due = self.due();
        loop {
            if due.files.is_empty() {
                if due.done {
                    return;
                }
                due = self.wait(due);
                continue;
            }
            let (files, head) = (std::mem::take(&mut due.files), due.head.take());
            if due.failed.is_some() {
                // They were answered for before the failure was known; they stand in the log behind the lost ones.
                self.changed.notify_all();
                continue;
            }
            due.busy = true;
            drop(due);
            let synced = files
                .iter()
                .try_for_each(|(_, f)| (self.sync)(f).map_err(io_err));
            // The anchor never passes rows that are not on the disk.
            let moved = match (&synced, head) {
                (Ok(()), Some(head)) => write_anchor_at(anchor, head),
                _ => Ok(()),
            };
            due = self.due();
            if let Err(e) = synced {
                due.failed = Some(e.to_string());
            }
            due.lag = moved.err().map(|e| format!("anchor not written: {e}"));
            due.busy = false;
            self.changed.notify_all();
        }
    }
}

/// The thread and its desk. Dropped, it brings down what is due first.
#[derive(Debug)]
pub(super) struct Behind {
    desk: Arc<Desk>,
    thread: Option<JoinHandle<()>>,
}

impl Behind {
    /// None: no thread is to be had, and who writes syncs himself.
    pub(super) fn new(anchor: PathBuf, sync: Sync) -> Option<Behind> {
        let desk = Arc::new(Desk {
            due: Mutex::default(),
            changed: Condvar::new(),
            sync,
        });
        let own = desk.clone();
        let thread = std::thread::Builder::new().name("disk".into());
        let thread = thread.spawn(move || own.work(&anchor)).ok()?;
        Some(Behind {
            desk,
            thread: Some(thread),
        })
    }

    /// The segments an append has written to, and the head after it.
    pub(super) fn give(&self, files: Vec<(PathBuf, File)>, head: Head) {
        let mut due = self.desk.due();
        for (path, file) in files {
            if due.files.last().is_none_or(|(last, _)| *last != path) {
                due.files.push((path, file));
            }
        }
        due.head = Some(head);
        self.desk.changed.notify_all();
    }

    /// Waits until nothing is due; what is missing on the disk then.
    pub(super) fn settle(&self) -> Option<String> {
        let mut due = self.desk.due();
        while due.busy || !due.files.is_empty() {
            due = self.desk.wait(due);
        }
        due.failed.clone().map(lost).or_else(|| due.lag.clone())
    }

    /// Who appended has written the anchor himself.
    pub(super) fn caught_up(&self) {
        self.desk.due().lag = None;
    }

    /// Err, from then on: rows that were answered for did not get to the disk.
    pub(super) fn check(&self) -> Result<(), StoreError> {
        match self.desk.due().failed.clone() {
            Some(e) => Err(StoreError::Io(lost(e))),
            None => Ok(()),
        }
    }
}

fn lost(why: String) -> String {
    format!("earlier rows may not be on the disk, nothing is written until the store is opened again: {why}")
}

impl Drop for Behind {
    fn drop(&mut self) {
        self.desk.due().done = true;
        self.desk.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::canon::{Hash128, Versions};
    use crate::record::{DirStore, EventStore, Record, RowBody};
    use crate::time::Instant;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};

    fn seal(r: &mut Record<DirStore>, minute: i64) {
        let at = Instant::at_minute(minute);
        r.add(at, RowBody::Seal { at });
        r.commit(None).unwrap();
    }

    fn stamped(name: &str) -> (PathBuf, Record<DirStore>) {
        let dir = std::env::temp_dir().join(format!("we-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let versions = Versions {
            format: 1,
            engine: "test".into(),
            rng: 1,
            data: Hash128::ZERO,
        };
        let mut r = Record::open(DirStore::create(&dir, &versions).unwrap()).unwrap();
        r.stamp(versions).unwrap();
        (dir, r)
    }

    static ASKED: AtomicU32 = AtomicU32::new(0);
    static HELD: AtomicBool = AtomicBool::new(true);

    /// Loses the rows of the first sync and says that all is well ever after, as Linux does.
    fn fails_once(_: &std::fs::File) -> std::io::Result<()> {
        let before = ASKED.fetch_add(1, SeqCst);
        while HELD.load(SeqCst) {
            std::thread::yield_now();
        }
        match before {
            0 => Err(std::io::Error::other("injected sync failure")),
            _ => Ok(()),
        }
    }

    #[test]
    fn a_failed_sync_is_final_until_the_store_is_opened_again() {
        let (dir, mut r) = stamped("behind-fails");
        let good = r.head();
        let anchor = dir.join("head.anchor");
        r.store_mut().behind = super::Behind::new(anchor, fails_once);
        r.store_mut().write_behind(true);
        seal(&mut r, 1);
        while ASKED.load(SeqCst) == 0 {
            std::thread::yield_now();
        }
        // Answered while the sync before it has not failed yet: its rows come to the thread after the failure.
        seal(&mut r, 2);
        let answered = r.head();
        HELD.store(false, SeqCst);
        let left = || DirStore::open_read_only(&dir).unwrap().anchor().unwrap();
        // Waits for the thread.
        let lag = r.anchor_lag();
        assert_eq!(left(), Some(good), "the anchor passed rows that were lost");
        assert!(lag.is_some_and(|l| l.contains("injected")));
        // Steps and inputs, each time again, and the rows wait.
        for (n, step) in [true, false, true, false].into_iter().enumerate() {
            r.store_mut().write_behind(step);
            let at = Instant::at_minute(3);
            r.add(at, RowBody::Seal { at });
            let e = r.commit(None).unwrap_err();
            assert!(e.to_string().contains("injected"), "{e}");
            assert_eq!((r.head(), r.pending()), (answered, n + 1));
            assert_eq!(left(), Some(good));
        }
        assert_eq!(ASKED.load(SeqCst), 1, "nothing is synced over lost rows");
        drop(r);
        assert_eq!(left(), Some(good));
        // Opened again it reads the log, as after a break, and writes the rows anew before the anchor passes them.
        let (log, old) = (dir.join("log/000000.jsonl"), dir.join("old"));
        std::fs::hard_link(&log, &old).unwrap();
        let mut r = Record::open(DirStore::open(&dir).unwrap()).unwrap();
        assert_eq!((r.head(), left()), (answered, Some(answered)));
        assert!(r.verify().ok, "{:?}", r.verify());
        r.store_mut().write_behind(true);
        seal(&mut r, 3);
        assert_eq!(r.anchor_lag(), None);
        assert_eq!(left(), Some(r.head()));
        let len = |p| std::fs::metadata(p).unwrap().len();
        assert!(len(&old) < len(&log), "the log is a new file");
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_answered_step_outlives_the_program_and_an_input_the_machine() {
        let (dir, mut r) = stamped("behind");
        // What another program finds the moment the append has returned is what is left when this one is killed.
        let left = || DirStore::open_read_only(&dir).unwrap();
        for m in 0..200 {
            r.store_mut().write_behind(true);
            seal(&mut r, m);
            assert_eq!(left().head(), r.head(), "step {m}");
        }
        // An input waits for the disk: the anchor is moved only after the rows before it are synced.
        r.store_mut().write_behind(false);
        seal(&mut r, 200);
        assert_eq!(left().anchor().unwrap(), Some(r.head()));
        assert_eq!(r.anchor_lag(), None);
        r.store_mut().write_behind(true);
        seal(&mut r, 201);
        let head = r.head();
        drop(r);
        let r = Record::open(DirStore::open(&dir).unwrap()).unwrap();
        assert_eq!((r.head(), r.store().anchor().unwrap()), (head, Some(head)));
        assert!(r.verify().ok);
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
