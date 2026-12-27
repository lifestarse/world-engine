use super::*;
use crate::canon::to_canon_bytes;
use crate::event::EventPayload;

#[derive(Serialize, Deserialize)]
struct Note {
    text: String,
}
impl EventPayload for Note {
    const KIND: &'static str = "test.note";
}

fn versions() -> Versions {
    Versions {
        format: 1,
        engine: "test".into(),
        rng: 1,
        data: Hash128::ZERO,
    }
}
fn note(m: i64, t: &str) -> Event {
    Event::new(
        Instant::at_minute(m),
        Scope::World,
        &Note { text: t.into() },
    )
    .unwrap()
}
fn rec() -> Record<MemStore> {
    let mut r = Record::open(MemStore::with_manifest(versions())).unwrap();
    r.stamp(versions()).unwrap();
    r
}

#[test]
fn note_commit_verify() {
    let mut r = rec();
    r.add_events([note(1, "x")]);
    assert_eq!(r.pending(), 1);
    let h = r.commit(None).unwrap();
    assert_eq!(h.seq, EventSeq(2));
    assert_eq!(r.pending(), 0);
    let v = r.verify();
    assert!(v.ok, "{v:?}");
    assert_eq!(v.rows, 2);
    assert_eq!(r.versions().unwrap(), Some(versions()));
    // empty commit is a no-op
    assert_eq!(r.commit(None).unwrap(), h);
}

#[test]
fn chain_link_is_canonical() {
    let body = RowBody::Seal {
        at: Instant::at_minute(3),
    };
    let h1 = Row::link(Hash128::ZERO, EventSeq(1), Instant::ZERO, &body).unwrap();
    let bytes = to_canon_bytes(&Hashed {
        seq: EventSeq(1),
        at: Instant::ZERO,
        body: &body,
    })
    .unwrap();
    assert_eq!(
        String::from_utf8(bytes.clone()).unwrap(),
        "{\"at\":{\"minute\":0},\"body\":{\"seal\":{\"at\":{\"minute\":3}}},\"seq\":1}"
    );
    assert_eq!(h1, hash128_chain(Hash128::ZERO, &bytes));
}

#[test]
fn commit_failure_restores_everything() {
    let mut r = rec();
    r.add_events([note(1, "a"), note(2, "b")]);
    let before = r.head();
    r.store_mut().fail_next_appends(1);
    assert!(matches!(r.commit(None), Err(StoreError::Io(_))));
    assert_eq!(r.head(), before);
    assert_eq!(r.pending(), 2);
    r.commit(None).unwrap();
    assert_eq!(r.head().seq, EventSeq(3));
    assert!(r.verify().ok);
}

#[test]
fn anchor_failure_after_commit_lags_then_catches_up() {
    let mut r = rec();
    r.store_mut().fail_next_anchor_writes(1);
    r.add_events([note(1, "a")]);
    r.commit(None).unwrap();
    assert!(r.anchor_lag().is_some());
    assert_eq!(r.head().seq, EventSeq(2));
    r.add_events([note(2, "b")]);
    r.commit(None).unwrap();
    assert!(r.anchor_lag().is_none());
    assert!(r.verify().ok);
}

#[test]
fn snapshots_and_rewind() {
    let mut r = rec();
    r.add_events([note(1, "a")]);
    r.commit(Some(SnapshotWrite {
        bytes: b"{\"s\":1}".to_vec(),
        keep: true,
    }))
    .unwrap();
    let kept = r.head().seq;
    assert_eq!(kept, EventSeq(3));
    assert_eq!(r.save_points().unwrap(), vec![kept]);
    r.add_events([note(2, "b"), note(3, "c")]);
    r.commit(Some(SnapshotWrite {
        bytes: b"{\"s\":2}".to_vec(),
        keep: false,
    }))
    .unwrap();
    assert_eq!(r.load_snapshot().unwrap().unwrap(), b"{\"s\":2}".to_vec());
    let abandoned = r.head().seq;
    let bytes = r.rewind(kept, Instant::at_minute(4)).unwrap();
    assert_eq!(bytes, b"{\"s\":1}".to_vec());
    assert_eq!(r.head().seq.0, abandoned.0 + 2, "branch + snapshot rows");
    assert_eq!(r.load_snapshot().unwrap().unwrap(), bytes);
    assert!(r.on_line(kept).unwrap());
    assert!(!r.on_line(EventSeq(kept.0 + 1)).unwrap());
    assert!(!r.on_line(abandoned).unwrap());
    assert!(
        !r.on_line(EventSeq(abandoned.0 + 1)).unwrap(),
        "the branch row itself"
    );
    assert!(r.on_line(r.head().seq).unwrap());
    let live: Vec<u64> = r
        .live_rows(EventSeq(1))
        .unwrap()
        .iter()
        .map(|x| x.seq.0)
        .collect();
    assert_eq!(live, vec![1, 2, 3, abandoned.0 + 2]);
    assert!(matches!(
        r.rewind(EventSeq(2), Instant::ZERO),
        Err(StoreError::NotKept(_))
    ));
    assert!(r.verify().ok, "{:?}", r.verify());
}

#[test]
fn return_to_abandoned_branch() {
    let mut r = rec();
    r.commit(Some(SnapshotWrite {
        bytes: b"1".to_vec(),
        keep: true,
    }))
    .unwrap();
    let p1 = r.head().seq; // 2
    r.add_events([note(1, "x")]);
    r.commit(Some(SnapshotWrite {
        bytes: b"2".to_vec(),
        keep: true,
    }))
    .unwrap();
    let p2 = r.head().seq; // 4
    r.rewind(p1, Instant::ZERO).unwrap(); // 5, 6
    assert!(!r.on_line(p2).unwrap());
    r.rewind(p2, Instant::ZERO).unwrap(); // 7, 8
    assert!(r.on_line(p2).unwrap());
    assert!(r.on_line(EventSeq(3)).unwrap());
    assert!(!r.on_line(EventSeq(5)).unwrap());
    assert!(!r.on_line(EventSeq(6)).unwrap());
    assert!(r.on_line(EventSeq(8)).unwrap());
    assert!(r.verify().ok);
}

#[test]
fn forgery_is_detected() {
    let mut r = rec();
    r.add_events([note(1, "a")]);
    r.commit(Some(SnapshotWrite {
        bytes: b"{\"s\":1}".to_vec(),
        keep: true,
    }))
    .unwrap();
    r.add_events([note(2, "b")]);
    r.commit(None).unwrap();
    assert!(r.verify().ok);
    // edited row text
    let mut t = Record::open(r.store().clone()).unwrap();
    t.store_mut().tamper_row(EventSeq(2), |row| {
        if let RowBody::Event(e) = &mut row.body {
            e.body = serde_json::json!({"text": "forged"});
        }
    });
    let v = t.verify();
    assert!(
        !v.ok
            && v.problems.contains(&VerifyProblem::ChainBroken)
            && v.first_bad == Some(EventSeq(2))
    );
    // kept snapshot replaced / deleted
    let mut t = Record::open(r.store().clone()).unwrap();
    t.store_mut().tamper_kept(EventSeq(3), Some(b"{}".to_vec()));
    assert!(t.verify().problems.contains(&VerifyProblem::SnapshotHash));
    let mut t = Record::open(r.store().clone()).unwrap();
    t.store_mut().tamper_kept(EventSeq(3), None);
    assert!(t.verify().problems.contains(&VerifyProblem::KeptMissing));
    // current snapshot forged together with its mark: mark is chained
    let mut t = Record::open(r.store().clone()).unwrap();
    t.store_mut().tamper_current(Some(b"{}".to_vec()));
    t.store_mut().tamper_row(EventSeq(3), |row| {
        row.body = RowBody::Snapshot {
            hash: hash128(b"{}"),
            kept: true,
        }
    });
    assert!(!t.verify().ok);
    // manifest changed / missing
    let mut t = Record::open(r.store().clone()).unwrap();
    t.store_mut().set_manifest(Some(Versions {
        format: 2,
        ..versions()
    }));
    assert!(t
        .verify()
        .problems
        .contains(&VerifyProblem::ManifestMismatch));
    assert!(matches!(
        t.versions(),
        Err(StoreError::VersionMismatch { .. })
    ));
    let mut t = Record::open(r.store().clone()).unwrap();
    t.store_mut().set_manifest(None);
    assert!(t
        .verify()
        .problems
        .contains(&VerifyProblem::ManifestMissing));
    assert_eq!(t.versions(), Err(StoreError::ManifestMissing));
}

#[test]
fn anchor_problems_make_read_only() {
    let mut r = rec();
    r.add_events([note(1, "a"), note(2, "b")]);
    r.commit(None).unwrap();
    let mut s = r.store().clone();
    s.set_anchor_malformed();
    let t = Record::open(s).unwrap();
    assert_eq!(t.read_only_reason(), Some("anchor unreadable"));
    assert!(t
        .verify()
        .problems
        .contains(&VerifyProblem::AnchorMalformed));
    let mut s = r.store().clone();
    s.truncate(EventSeq(2));
    let mut t = Record::open(s).unwrap();
    assert!(t.read_only_reason().unwrap().contains("rolled back"));
    t.add_events([note(3, "c")]);
    assert!(matches!(t.commit(None), Err(StoreError::ReadOnly(_))));
    let mut s = r.store().clone();
    s.set_anchor(Some(Head {
        seq: EventSeq(2),
        hash: Hash128([7; 16]),
    }));
    let t = Record::open(s).unwrap();
    assert_eq!(t.read_only_reason(), Some("log does not match anchor"));
    assert!(t.verify().problems.contains(&VerifyProblem::AnchorMismatch));
    let mut s = r.store().clone();
    s.set_anchor(Some(Head {
        seq: EventSeq(0),
        hash: Hash128([1; 16]),
    }));
    assert!(Record::open(s).unwrap().read_only_reason().is_some());
    let mut s = r.store().clone();
    s.set_anchor(None);
    assert!(Record::open(s).unwrap().read_only_reason().is_some());
    // an anchor that lags behind is fine
    let mut s = r.store().clone();
    s.set_anchor(Some(Head {
        seq: EventSeq(1),
        hash: r.rows(EventSeq(1), EventSeq(1)).unwrap()[0].hash,
    }));
    assert_eq!(Record::open(s).unwrap().read_only_reason(), None);
}

#[test]
fn stale_writer_is_refused_and_keeps_counters() {
    let shared = Shared::new(MemStore::with_manifest(versions()));
    let mut a = Record::open(shared.clone()).unwrap();
    a.stamp(versions()).unwrap();
    let mut b = Record::open(shared.clone()).unwrap();
    a.add_events([note(1, "a")]);
    a.commit(None).unwrap();
    b.add_events([note(1, "b")]);
    let before = b.head();
    assert!(matches!(b.commit(None), Err(StoreError::StaleSeq { .. })));
    assert_eq!(b.head(), before);
    assert_eq!(b.pending(), 1);
    b.refresh().unwrap();
    b.commit(None).unwrap();
    assert_eq!(a.refresh().unwrap().seq, EventSeq(3));
    assert!(a.verify().ok);
}

#[test]
fn stamp_rules() {
    let mut r = Record::open(MemStore::new()).unwrap();
    r.stamp(versions()).unwrap();
    assert!(r.stamp(versions()).is_err());
    let mut r2 = Record::open(MemStore::with_manifest(versions())).unwrap();
    assert!(matches!(
        r2.stamp(Versions {
            format: 9,
            ..versions()
        }),
        Err(StoreError::VersionMismatch { .. })
    ));
    // auto-manifest: the first commit of a store created with a manifest starts with it
    r2.add_events([note(1, "x")]);
    r2.commit(None).unwrap();
    assert!(matches!(
        r2.rows(EventSeq(1), EventSeq(1)).unwrap()[0].body,
        RowBody::Manifest(_)
    ));
    assert!(r2.verify().ok);
}

#[test]
fn checkpoints_keyed_by_seq_and_branch_aware() {
    let mut r = rec();
    r.commit(Some(SnapshotWrite {
        bytes: b"p".to_vec(),
        keep: true,
    }))
    .unwrap();
    let p = r.head().seq;
    let s1 = r
        .checkpoint(Scope::World, 10, Instant::ZERO, b"y10")
        .unwrap();
    r.checkpoint(Scope::World, 20, Instant::ZERO, b"y20")
        .unwrap();
    assert_eq!(
        r.checkpoint_state(Scope::World, 15).unwrap().unwrap(),
        (10, s1, b"y10".to_vec())
    );
    assert_eq!(r.checkpoint_state(Scope::World, 25).unwrap().unwrap().0, 20);
    assert!(r.checkpoint_state(Scope::World, 5).unwrap().is_none());
    r.rewind(p, Instant::ZERO).unwrap();
    assert!(
        r.checkpoint_state(Scope::World, 25).unwrap().is_none(),
        "abandoned branch"
    );
    // the same year can be checkpointed again on the new branch (fixes s02 7.2)
    let s3 = r
        .checkpoint(Scope::World, 10, Instant::ZERO, b"y10b")
        .unwrap();
    assert_eq!(
        r.checkpoint_state(Scope::World, 10).unwrap().unwrap(),
        (10, s3, b"y10b".to_vec())
    );
    assert!(r.verify().ok);
    let mut t = Record::open(r.store().clone()).unwrap();
    t.store_mut().tamper_checkpoint(s3, Some(b"zz".to_vec()));
    assert!(!t.verify().ok);
    assert_eq!(r.checkpoints().len(), 3);
}

#[test]
fn store_validates_chain() {
    let mut s = MemStore::new();
    let r1 = Row::chained(
        Hash128::ZERO,
        EventSeq(1),
        Instant::ZERO,
        RowBody::Seal { at: Instant::ZERO },
    )
    .unwrap();
    let mut bad = r1.clone();
    bad.hash = Hash128([9; 16]);
    assert!(matches!(
        s.append(&[bad], None),
        Err(StoreError::ChainBroken(_))
    ));
    let r2 = Row::chained(
        r1.hash,
        EventSeq(2),
        Instant::ZERO,
        RowBody::Seal { at: Instant::ZERO },
    )
    .unwrap();
    assert!(matches!(
        s.append(std::slice::from_ref(&r2), None),
        Err(StoreError::StaleSeq { .. })
    ));
    s.append(&[r1, r2], None).unwrap();
    assert_eq!(s.head().seq, EventSeq(2));
    let snap = Row::chained(
        s.head().hash,
        EventSeq(3),
        Instant::ZERO,
        RowBody::Snapshot {
            hash: hash128(b"a"),
            kept: true,
        },
    )
    .unwrap();
    assert!(s
        .append(
            std::slice::from_ref(&snap),
            Some(&SnapshotWrite {
                bytes: b"b".to_vec(),
                keep: true
            })
        )
        .is_err());
    s.append(
        &[snap],
        Some(&SnapshotWrite {
            bytes: b"a".to_vec(),
            keep: true,
        }),
    )
    .unwrap();
    assert_eq!(s.kept_seqs().unwrap(), vec![EventSeq(3)]);
}

/// Rows after the mark of a snapshot that was not renamed (an earlier build went on after a failed
/// rename): the pending file is still the committed one, whether the rows end in the same log segment
/// or in a later one.
#[test]
fn a_committed_pending_snapshot_survives_later_rows() {
    for later in [1, SEGMENT_ROWS as i64] {
        let d = std::env::temp_dir().join(format!(
            "we-core-record-{}-pending-{later}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        let (path, pending) = (d.join("snapshot.json"), d.join("snapshot.json.pending"));
        let (first, second) = (b"{\"s\":1}".to_vec(), b"{\"s\":2}".to_vec());
        {
            let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
            r.commit(Some(SnapshotWrite {
                bytes: first.clone(),
                keep: false,
            }))
            .unwrap();
            r.add_events([note(1, "a")]);
            r.commit(Some(SnapshotWrite {
                bytes: second.clone(),
                keep: false,
            }))
            .unwrap();
            r.add_events((0..later).map(|m| note(2 + m, "b")));
            r.commit(None).unwrap();
        }
        std::fs::rename(&path, &pending).unwrap();
        std::fs::write(&path, &first).unwrap();
        let ro = Record::open(DirStore::open_read_only(&d).unwrap()).unwrap();
        assert_eq!(ro.load_snapshot().unwrap(), Some(second.clone()));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            first,
            "a read-only open repairs nothing"
        );
        assert_eq!(std::fs::read(&pending).unwrap(), second);
        let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
        assert_eq!(r.load_snapshot().unwrap(), Some(second.clone()));
        assert_eq!(std::fs::read(&path).unwrap(), second);
        assert!(!pending.exists());
        assert!(r.verify().ok, "{:?}", r.verify());
        drop(r);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

/// A store on disk whose last commit is durable but could not rename its snapshot `{"s":2}`: a
/// directory stands in place of `snapshot.json`.
fn with_failed_rename(name: &str) -> (PathBuf, Record<DirStore>) {
    let d = std::env::temp_dir().join(format!("we-core-record-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let mut r = Record::open(DirStore::create(&d, &versions()).unwrap()).unwrap();
    r.commit(Some(SnapshotWrite {
        bytes: b"{\"s\":1}".to_vec(),
        keep: false,
    }))
    .unwrap();
    std::fs::remove_file(d.join("snapshot.json")).unwrap();
    std::fs::create_dir(d.join("snapshot.json")).unwrap();
    r.add_events([note(1, "a")]);
    r.commit(Some(SnapshotWrite {
        bytes: b"{\"s\":2}".to_vec(),
        keep: false,
    }))
    .unwrap();
    assert!(
        r.anchor_lag()
            .is_some_and(|l| l.contains("snapshot rename pending")),
        "{:?}",
        r.anchor_lag()
    );
    assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
    (d, r)
}

/// A read-only open did not live through the failed write: it reads the lag from the files.
#[test]
fn a_read_only_open_reads_the_lag_from_the_files() {
    let lag = |d: &Path| {
        let r = Record::open(DirStore::open_read_only(d).unwrap()).unwrap();
        assert_eq!(r.read_only_reason(), None);
        assert!(r.verify().ok, "a lag is no damage: {:?}", r.verify());
        r.anchor_lag()
    };
    let (d, r) = with_failed_rename("lag-in-files");
    assert_eq!(lag(&d), Some("snapshot rename pending".to_string()));
    std::fs::remove_dir(d.join("snapshot.json")).unwrap();
    drop(r);
    // A writable open finishes the rename.
    let mut r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    assert_eq!(lag(&d), None);
    // A directory in place of the temporary file of the anchor: the old anchor stays.
    let blocked = d.join("head.anchor.tmp");
    std::fs::create_dir(&blocked).unwrap();
    let old = r.head().seq;
    r.add_events([note(2, "b")]);
    r.commit(None).unwrap();
    let live = r.anchor_lag().expect("the anchor could not be written");
    assert!(live.starts_with("anchor not written: "), "{live}");
    assert_eq!(
        lag(&d),
        Some(format!(
            "anchor at row {}, head at row {}",
            old.0,
            r.head().seq.0
        ))
    );
    std::fs::remove_dir(&blocked).unwrap();
    r.add_events([note(3, "c")]);
    r.commit(None).unwrap();
    assert_eq!((r.anchor_lag(), lag(&d)), (None, None));
    // A pending file that cannot be read is named, and the log still opens.
    std::fs::create_dir(d.join("snapshot.json.pending")).unwrap();
    let ro = DirStore::open_read_only(&d).unwrap();
    assert!(
        ro.anchor_lag()
            .is_some_and(|l| l.starts_with("pending snapshot unreadable: ")),
        "{:?}",
        ro.anchor_lag()
    );
    drop(r);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_failed_snapshot_rename_is_finished_before_rows_without_a_snapshot() {
    let (d, mut r) = with_failed_rename("rename-rows");
    // While the rename cannot be finished the commit is refused and nothing moves.
    let before = r.head();
    r.add_events([note(2, "b")]);
    assert!(matches!(r.commit(None), Err(StoreError::Io(_))));
    assert_eq!(
        (r.head(), r.store().head(), r.pending()),
        (before, before, 1)
    );
    assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
    std::fs::remove_dir(d.join("snapshot.json")).unwrap();
    r.commit(None).unwrap();
    assert_eq!(r.anchor_lag(), None);
    assert!(!d.join("snapshot.json.pending").exists());
    drop(r);
    let r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    assert_eq!(r.head().seq, before.seq.next());
    assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
    assert!(r.verify().ok, "{:?}", r.verify());
    drop(r);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_failed_snapshot_rename_survives_a_failed_commit_of_the_next_snapshot() {
    let (d, mut r) = with_failed_rename("rename-snapshot");
    std::fs::remove_dir(d.join("snapshot.json")).unwrap();
    // The next commit fails after its own pending snapshot is written: `kept` is not a directory.
    let kept = d.join("kept");
    std::fs::remove_dir(&kept).unwrap();
    std::fs::write(&kept, b"").unwrap();
    let before = r.head();
    r.add_events([note(2, "b")]);
    assert!(matches!(
        r.commit(Some(SnapshotWrite {
            bytes: b"{\"s\":3}".to_vec(),
            keep: true
        })),
        Err(StoreError::Io(_))
    ));
    assert_eq!(r.head(), before);
    assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
    drop(r);
    std::fs::remove_file(&kept).unwrap();
    let mut r = Record::open(DirStore::open(&d).unwrap()).unwrap();
    assert_eq!(r.head(), before);
    assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":2}".to_vec()));
    r.add_events([note(2, "b")]);
    r.commit(Some(SnapshotWrite {
        bytes: b"{\"s\":3}".to_vec(),
        keep: true,
    }))
    .unwrap();
    assert_eq!(r.load_snapshot().unwrap(), Some(b"{\"s\":3}".to_vec()));
    assert!(r.verify().ok, "{:?}", r.verify());
    drop(r);
    std::fs::remove_dir_all(&d).unwrap();
}
