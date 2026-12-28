//! The durable directory store: round trips, reopen, lock, crash repair, verification.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use we_core::canon::{Hash128, Versions};
use we_core::event::{Event, EventPayload, Scope};
use we_core::id::{EventSeq, WorldSeed};
use we_core::ledger::{EntityKind, Ledger, Natural};
use we_core::record::{
    DirStore, EventStore, Record, RowBody, SnapshotWrite, StoreError, VerifyProblem, SEGMENT_ROWS,
};
use we_core::time::Instant;

#[derive(serde::Serialize, serde::Deserialize)]
struct Tick {
    n: u64,
}
impl EventPayload for Tick {
    const KIND: &'static str = "test.tick";
}

fn dir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("we-core-dirstore")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn versions() -> Versions {
    Versions::current(Hash128::ZERO)
}

fn tick(n: u64) -> Event {
    Event::new(Instant::at_minute(n as i64), Scope::World, &Tick { n }).unwrap()
}

#[test]
fn create_write_reopen_verify() {
    let d = dir("basic");
    {
        let store = DirStore::create(&d, &versions()).unwrap();
        assert!(matches!(DirStore::open(&d), Err(StoreError::Locked)));
        let mut r = Record::open(store).unwrap();
        assert_eq!(r.read_only_reason(), None);
        r.add_events((0..10).map(tick));
        r.commit(Some(SnapshotWrite {
            bytes: b"{\"a\":1}".to_vec(),
            keep: true,
        }))
        .unwrap();
        assert_eq!(
            r.head().seq,
            EventSeq(12),
            "manifest + 10 events + snapshot"
        );
        assert!(r.verify().ok, "{:?}", r.verify());
    }
    assert!(
        DirStore::create(&d, &versions()).is_err(),
        "refuses an existing store"
    );
    let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    assert_eq!(r.head().seq, EventSeq(12));
    assert_eq!(r.load_snapshot().unwrap().unwrap(), b"{\"a\":1}".to_vec());
    assert_eq!(r.save_points().unwrap(), vec![EventSeq(12)]);
    assert_eq!(r.versions().unwrap(), Some(versions()));
    assert!(r.verify().ok);
    let ro = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
    assert_eq!(ro.head(), r.head());
}

#[test]
fn many_segments_and_ledger_round_trip() {
    let d = dir("segments");
    let n = SEGMENT_ROWS * 2 + 17;
    {
        let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
        for chunk in 0..n / 1000 + 1 {
            let lo = chunk * 1000;
            let hi = ((chunk + 1) * 1000).min(n);
            r.add_events((lo..hi).map(tick));
            r.commit(None).unwrap();
        }
        let mut l = Ledger::load(WorldSeed(1), &r).unwrap();
        let p = l
            .prepare_promote(
                EntityKind::Person,
                Natural::list(["mass".into(), Natural::Int(1)]),
                None,
                serde_json::json!({"hp": 1}),
                None,
                Instant::ZERO,
            )
            .unwrap();
        l.write(&mut r, p).unwrap();
    }
    let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    assert_eq!(r.head().seq.0, n + 2);
    let rows = r
        .rows(EventSeq(SEGMENT_ROWS - 2), EventSeq(SEGMENT_ROWS + 3))
        .unwrap();
    assert_eq!(
        rows.iter().map(|x| x.seq.0).collect::<Vec<_>>(),
        (SEGMENT_ROWS - 2..=SEGMENT_ROWS + 3).collect::<Vec<_>>()
    );
    assert!(r.verify().ok);
    let l = Ledger::load(WorldSeed(1), &r).unwrap();
    assert_eq!(l.state().entities().count(), 1);
}

#[test]
fn torn_tail_and_orphans_are_repaired() {
    let d = dir("torn");
    {
        let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
        r.add_events((0..3).map(tick));
        r.commit(None).unwrap();
    }
    // simulate a crash mid-write: half a line at the end, an orphan kept file and a pending snapshot
    let seg = d.join("log").join("000000.jsonl");
    let mut bytes = std::fs::read(&seg).unwrap();
    bytes.extend_from_slice(b"{\"seq\":5,\"at\":");
    std::fs::write(&seg, bytes).unwrap();
    std::fs::write(d.join("kept").join(format!("{:020}.json", 99)), b"{}").unwrap();
    std::fs::write(d.join("snapshot.json.pending"), b"{}").unwrap();
    let mut r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    assert_eq!(r.head().seq, EventSeq(4));
    assert!(r.verify().ok, "{:?}", r.verify());
    assert!(!d.join("snapshot.json.pending").exists());
    r.add_events([tick(9)]);
    r.commit(None).unwrap();
    assert!(r.verify().ok);
}

/// A crash between the durable rows and the rename of the snapshot: a read-only open reads the committed
/// snapshot, as a writable open would after its repair, and changes no file.
#[test]
fn a_read_only_open_reads_a_committed_snapshot_that_was_not_renamed() {
    let d = dir("pending-read-only");
    let (path, pending) = (d.join("snapshot.json"), d.join("snapshot.json.pending"));
    let (first, second) = (b"{\"s\":1}".to_vec(), b"{\"s\":2}".to_vec());
    {
        let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
        r.commit(Some(SnapshotWrite {
            bytes: first.clone(),
            keep: false,
        }))
        .unwrap();
        r.add_events([tick(1)]);
        r.commit(Some(SnapshotWrite {
            bytes: second.clone(),
            keep: false,
        }))
        .unwrap();
    }
    std::fs::rename(&path, &pending).unwrap();
    std::fs::write(&path, &first).unwrap();
    let ro = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
    assert_eq!(ro.load_snapshot().unwrap(), Some(second.clone()));
    assert!(ro.verify().ok, "{:?}", ro.verify());
    assert_eq!(std::fs::read(&path).unwrap(), first, "nothing is repaired");
    assert_eq!(std::fs::read(&pending).unwrap(), second);
    drop(ro);
    // A pending file that is not what the last snapshot mark names belongs to no commit.
    std::fs::write(&path, &second).unwrap();
    std::fs::write(&pending, b"{\"s\":3}").unwrap();
    let ro = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
    assert_eq!(ro.load_snapshot().unwrap(), Some(second));
    assert_eq!(std::fs::read(&pending).unwrap(), b"{\"s\":3}".to_vec());
}

/// A `kept` directory that cannot be listed is an error, not a store without save points.
#[test]
fn an_unreadable_kept_directory_is_an_error() {
    let d = dir("kept-unreadable");
    drop(DirStore::create(&d, &versions()).unwrap());
    let kept = d.join("kept");
    std::fs::remove_dir(&kept).unwrap();
    let ro = DirStore::open_read_only(&d).unwrap();
    assert_eq!(
        ro.kept_seqs().unwrap(),
        Vec::new(),
        "no directory: no save points"
    );
    std::fs::write(&kept, b"").unwrap();
    assert!(matches!(ro.kept_seqs(), Err(StoreError::Io(_))));
}

#[test]
fn tampering_is_detected() {
    let d = dir("tamper");
    {
        let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
        r.add_events((0..3).map(tick));
        r.commit(Some(SnapshotWrite {
            bytes: b"{\"k\":1}".to_vec(),
            keep: true,
        }))
        .unwrap();
    }
    // change one row's text
    let seg = d.join("log").join("000000.jsonl");
    let text = std::fs::read_to_string(&seg).unwrap();
    std::fs::write(&seg, text.replacen("{\"n\":1}", "{\"n\":7}", 1)).unwrap();
    let r = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
    let v = r.verify();
    assert!(
        !v.ok && v.problems.contains(&VerifyProblem::ChainBroken),
        "{v:?}"
    );
    std::fs::write(&seg, text).unwrap();
    // kept snapshot replaced
    let kept = d.join("kept").join(format!("{:020}.json", 5));
    std::fs::write(&kept, b"{\"k\":2}").unwrap();
    let r = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
    assert!(r.verify().problems.contains(&VerifyProblem::SnapshotHash));
    std::fs::write(&kept, b"{\"k\":1}").unwrap();
    // manifest file changed
    let m = d.join("manifest.json");
    let mt = std::fs::read_to_string(&m).unwrap();
    std::fs::write(&m, mt.replace("\"format\":1", "\"format\":2")).unwrap();
    let r = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
    assert!(r
        .verify()
        .problems
        .contains(&VerifyProblem::ManifestMismatch));
    std::fs::write(&m, &mt).unwrap();
    // malformed anchors
    let a = d.join("head.anchor");
    let good = std::fs::read(&a).unwrap();
    for bad in [
        "{}",
        "[]",
        "5",
        "null",
        "\"x\"",
        "{\"seq\":1}",
        "{\"head\":\"00\"}",
        "{\"seq\":0}",
    ] {
        std::fs::write(&a, bad).unwrap();
        let r = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
        assert!(r.read_only_reason().is_some(), "{bad}");
        assert!(!r.verify().ok, "{bad}");
    }
    std::fs::write(&a, good).unwrap();
    let r = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
    assert!(r.verify().ok);
    let mut ro = r;
    ro.add_events([tick(1)]);
    assert!(ro.commit(None).is_err(), "read-only store refuses writes");
}

/// A reader opens the store, then the writer commits: the reader's record is that of its own moment.
#[test]
fn a_commit_during_a_read_only_check_is_no_damage() {
    let d = dir("read-beside-writer");
    let mut w = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
    w.add_events((0..3).map(tick));
    w.commit(None).unwrap();
    let ro = DirStore::open_read_only(&d).unwrap();
    w.add_events([tick(3)]);
    w.commit(None).unwrap();
    assert_eq!(w.head().seq, EventSeq(5));
    let r = Record::open(ro).unwrap();
    assert_eq!(r.head().seq, EventSeq(4));
    assert_eq!(r.read_only_reason(), None);
    let v = r.verify();
    assert!(v.ok && v.rows == 4, "{v:?}");
    // An anchor beyond the log is damage still.
    let path = d.join("head.anchor");
    let text = std::fs::read_to_string(&path).unwrap();
    let ahead = text.replacen("\"seq\":5", "\"seq\":9", 1);
    assert_ne!(ahead, text);
    std::fs::write(&path, ahead).unwrap();
    let r = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
    assert!(r.verify().problems.contains(&VerifyProblem::AnchorMismatch));
}

#[test]
fn rewind_on_disk() {
    let d = dir("rewind");
    let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
    r.commit(Some(SnapshotWrite {
        bytes: b"{\"s\":0}".to_vec(),
        keep: true,
    }))
    .unwrap();
    let p = r.head().seq;
    r.add_events((0..5).map(tick));
    r.commit(Some(SnapshotWrite {
        bytes: b"{\"s\":1}".to_vec(),
        keep: false,
    }))
    .unwrap();
    let bytes = r.rewind(p, Instant::at_minute(10)).unwrap();
    assert_eq!(bytes, b"{\"s\":0}".to_vec());
    drop(r);
    let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    assert_eq!(r.load_snapshot().unwrap().unwrap(), b"{\"s\":0}".to_vec());
    assert!(!r.on_line(EventSeq(p.0 + 1)).unwrap());
    assert!(matches!(
        r.rows(r.head().seq, r.head().seq).unwrap()[0].body,
        RowBody::Snapshot { kept: false, .. }
    ));
    assert!(r.verify().ok);
    assert!(r.store().anchor().unwrap().is_some());
}

fn without_last_lines(bytes: &[u8], n: usize) -> Vec<u8> {
    let mut ends: Vec<usize> = bytes
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == b'\n')
        .map(|(i, _)| i + 1)
        .collect();
    for _ in 0..n {
        ends.pop();
    }
    bytes[..ends.last().copied().unwrap_or(0)].to_vec()
}

/// Review regression: a batch whose final flush (and anchor write) never happened is rolled back
/// whole, whichever suffix of its complete lines reached the disk.
#[test]
fn an_uncommitted_batch_is_rolled_back_whole() {
    let d = dir("atomic");
    let anchor_before;
    let committed;
    let seg = d.join("log").join("000000.jsonl");
    {
        let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
        r.add_events((0..3).map(tick));
        r.commit(None).unwrap();
        assert_eq!(r.head().seq, EventSeq(4));
        anchor_before = std::fs::read(d.join("head.anchor")).unwrap();
        committed = std::fs::read(&seg).unwrap();
        r.add_events((10..13).map(tick));
        r.commit(None).unwrap();
        assert_eq!(r.head().seq, EventSeq(7));
    }
    let full = std::fs::read(&seg).unwrap();
    assert_eq!(
        without_last_lines(&full, 4),
        committed,
        "3 rows + 1 commit marker per batch"
    );
    for lost in 1..=3 {
        std::fs::write(&seg, without_last_lines(&full, lost)).unwrap();
        std::fs::write(d.join("head.anchor"), &anchor_before).unwrap();
        let ro = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
        assert_eq!(
            ro.head().seq,
            EventSeq(4),
            "read-only view ignores the uncommitted rows ({lost})"
        );
        drop(ro);
        let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
        assert_eq!(r.head().seq, EventSeq(4), "lost {lost} line(s)");
        assert_eq!(r.read_only_reason(), None);
        assert!(r.verify().ok, "{:?}", r.verify());
        drop(r);
        assert_eq!(
            std::fs::read(&seg).unwrap(),
            committed,
            "files repaired to the committed prefix"
        );
    }
    // the store keeps working after the rollback
    let mut r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    r.add_events([tick(20)]);
    r.commit(None).unwrap();
    drop(r);
    let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    assert_eq!(r.head().seq, EventSeq(5));
    assert!(r.verify().ok);
}

/// A batch that spans a segment boundary is also all or nothing.
#[test]
fn a_batch_across_segments_is_rolled_back_whole() {
    let d = dir("atomic-segments");
    let anchor_before;
    let first = SEGMENT_ROWS - 5;
    {
        let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
        r.add_events((0..first).map(tick));
        r.commit(None).unwrap();
        anchor_before = std::fs::read(d.join("head.anchor")).unwrap();
        r.add_events((0..20).map(tick));
        r.commit(None).unwrap();
        assert_eq!(r.head().seq.0, first + 21);
    }
    let seg1 = d.join("log").join("000001.jsonl");
    assert!(seg1.exists());
    let s1 = std::fs::read(&seg1).unwrap();
    std::fs::write(&seg1, without_last_lines(&s1, 1)).unwrap(); // the marker never reached the disk
    std::fs::write(d.join("head.anchor"), &anchor_before).unwrap();
    let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    assert_eq!(r.head().seq.0, first + 1, "manifest + first batch only");
    assert!(r.verify().ok, "{:?}", r.verify());
    assert!(!seg1.exists(), "the uncommitted segment is removed");
    drop(r);
    let mut r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    r.add_events((0..10).map(tick));
    r.commit(None).unwrap();
    assert_eq!(r.head().seq.0, first + 11);
    assert!(r.verify().ok);
}

/// The writer lock is an OS lock: a crashed writer's leftover lock file does not block the next
/// open, a live writer's lock is never broken, and the lock file is never deleted.
#[test]
fn a_crashed_writer_does_not_need_break_lock() {
    let d = dir("lock");
    drop(DirStore::create(&d, &versions()).unwrap());
    assert!(d.join("lock").exists());
    // what a killed process leaves behind: the file, no OS lock
    std::fs::write(d.join("lock"), b"we-core DirStore writer\npid 999999999\n").unwrap();
    let s = DirStore::open(&d).unwrap();
    assert!(matches!(DirStore::open(&d), Err(StoreError::Locked)));
    assert!(
        matches!(DirStore::break_lock(&d), Err(StoreError::Locked)),
        "a live writer is never broken"
    );
    assert!(DirStore::open_read_only(&d).is_ok(), "readers need no lock");
    drop(s);
    DirStore::break_lock(&d).unwrap();
    let s = DirStore::open(&d).unwrap();
    drop(s);
    assert!(DirStore::open(&d).is_ok());
}
