//! Tests of opening saves, rolling back to save points and committing snapshots, with refusals and store failures.

use super::*;
use we_contracts::genesis::GenesisSpec;
use we_core::canon::{self, Versions};
use we_core::id::WorldSeed;
use we_core::record::{Head, MemStore, SnapshotWrite};
use we_core::time::Span;

fn bare(seed: u64) -> Engine<MemStore> {
    let mut s: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
    s.persons = 4;
    Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new())
        .expect("bare genesis")
}

/// Rolls back to `to`, which must be refused before anything is written: the record head, the
/// pending rows and the in-memory world stay as they were.
fn refused_rollback(e: &mut Engine<MemStore>, to: EventSeq) -> RollbackError {
    let (head, pending) = (e.record.head(), e.record.pending());
    let fp = e.fingerprint().expect("fingerprint");
    let err = e.rollback(to).expect_err("the save point is refused");
    assert_eq!(
        e.record.head(),
        head,
        "a refused rollback does not rewind the record"
    );
    assert_eq!(
        e.record.pending(),
        pending,
        "a refused rollback commits no pending row"
    );
    assert_eq!(
        e.fingerprint().expect("fingerprint"),
        fp,
        "a refused rollback keeps the world"
    );
    err
}

/// A store that fails one append, after `fail_after` more successful ones; `for_good`: and all that follow.
struct FailsLater {
    inner: MemStore,
    fail_after: Option<u32>,
    for_good: bool,
}

impl EventStore for FailsLater {
    fn head(&self) -> Head {
        self.inner.head()
    }
    fn append(
        &mut self,
        rows: &[Row],
        snapshot: Option<&SnapshotWrite>,
    ) -> Result<Head, StoreError> {
        let left = self.fail_after;
        self.fail_after = left.and_then(|n| n.checked_sub(1));
        if left == Some(0) {
            self.fail_after = self.for_good.then_some(0);
            return Err(StoreError::Io("injected append failure".into()));
        }
        self.inner.append(rows, snapshot)
    }
    fn rows(&self, from: EventSeq, to: EventSeq) -> Result<Vec<Row>, StoreError> {
        self.inner.rows(from, to)
    }
    fn current_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.current_snapshot()
    }
    fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.kept_snapshot(seq)
    }
    fn kept_seqs(&self) -> Result<Vec<EventSeq>, StoreError> {
        self.inner.kept_seqs()
    }
    fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), StoreError> {
        self.inner.put_checkpoint(seq, bytes)
    }
    fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.checkpoint(seq)
    }
    fn anchor(&self) -> Result<Option<Head>, StoreError> {
        self.inner.anchor()
    }
    fn manifest(&self) -> Result<Option<Versions>, StoreError> {
        self.inner.manifest()
    }
}

/// A store that cannot take the `Resumed` row is a failure of the store, not a damaged save.
#[test]
fn a_store_failure_while_opening_is_not_a_failed_replay() {
    let mut e = bare(16);
    e.close().expect("close");
    let store = FailsLater {
        inner: e.into_store(),
        fail_after: Some(0),
        for_good: false,
    };
    match Engine::open(store, None) {
        Err(LoadError::Store(StoreError::Io(m))) => assert!(m.contains("injected"), "{m}"),
        Err(other) => panic!("expected the error of the store, got {other:?}"),
        Ok(_) => panic!("the Resumed row was not committed"),
    }
}

/// An engine with `cfg` after a rollback to a save point of the bare configuration: the rewind is
/// appended, the `RolledBack` row with the snapshot of the engine's configuration is not.
fn failed_rollback_commit(cfg: &EngineConfig) -> Engine<FailsLater> {
    let mut e = bare(15);
    let sp = e.save_point().expect("save point");
    e.close().expect("close");
    let store = FailsLater {
        inner: e.into_store(),
        fail_after: None,
        for_good: false,
    };
    let mut e = Engine::open(store, Some(cfg.clone())).expect("open with another configuration");

    e.record.store_mut().fail_after = Some(1);
    match e.rollback(sp) {
        Err(RollbackError::Commit(m)) => assert!(m.contains("injected"), "{m}"),
        other => panic!("expected a failed commit after the rewind, got {other:?}"),
    }
    assert!(e.degraded().is_some());
    assert!(
        e.record.pending() > 0,
        "the RolledBack row waits for the retry"
    );
    e
}

/// The step whose commit fails has been lived in memory and is refused in the answer. From then on the world stands: it is
/// never more than this one step ahead of its log, and the log opens where the last answer that was good left it.
#[test]
fn a_store_that_fails_for_good_stops_the_world_one_refused_step_ahead_of_its_log() {
    let mut e = bare(15);
    e.close().expect("close");
    let store = FailsLater {
        inner: e.into_store(),
        fail_after: None,
        for_good: true,
    };
    let mut e = Engine::open(store, None).expect("open");
    e.go_live();
    let answered = e.step(Span::minutes(1)).expect("step").now;
    let logged = e.fingerprint().expect("fingerprint");
    e.record.store_mut().fail_after = Some(0);
    let mut stands = None;
    for _ in 0..3 {
        match e.step(Span::minutes(1)) {
            Err(EngineError::Commit(m)) => assert!(m.contains("injected"), "{m}"),
            other => panic!("expected a failed commit, got {other:?}"),
        }
        assert!(e.degraded().is_some());
        assert_eq!(e.now(), answered + Span::minutes(1));
        let fp = e.fingerprint().expect("fingerprint");
        assert_eq!(
            *stands.get_or_insert(fp),
            fp,
            "a refused step moves nothing"
        );
    }
    let who = e.st.people.iter().next().expect("somebody").0;
    assert!(matches!(
        e.attach(who, crate::control::ControlMode::External),
        Err(crate::error::AttachError::Commit(_))
    ));
    assert!(matches!(e.close(), Err(EngineError::Store(_))));
    let again = Engine::open(e.into_store().inner, None).expect("reopen");
    assert_eq!(
        (again.now(), again.fingerprint().expect("fingerprint")),
        (answered, logged)
    );
}

/// The retry before the next input must write the snapshot of the engine's configuration too:
/// without it the rows that follow are replayed under the configuration of the save point.
#[test]
fn the_retry_of_a_failed_rollback_commit_stores_the_config_of_the_engine() {
    let mut cfg = EngineConfig::bare();
    cfg.sim.war_loss_per_day = 0.0;
    let mut e = failed_rollback_commit(&cfg);

    // The store works again: the next input commits the kept row first, then runs.
    e.advance(Span::hours(72)).expect("advance");
    assert!(e.degraded().is_none());
    // Left without `close`: the save holds only what the retry and the run committed.
    let (fp, now) = (e.fingerprint().expect("fingerprint"), e.now());
    let again = Engine::open(e.into_store(), None).expect("reopen");
    assert_eq!(again.config(), &cfg);
    assert_eq!(
        (again.fingerprint().expect("fingerprint"), again.now()),
        (fp, now)
    );
}

/// The largest row limit (`--save-every` takes any u64) leaves no room above the count of a due
/// snapshot: the rows logged while it waits must not overflow it.
#[test]
fn a_due_snapshot_with_the_largest_row_limit_does_not_overflow_the_row_count() {
    let mut cfg = EngineConfig::bare();
    cfg.snapshot_every_rows = u64::MAX;
    let mut e = failed_rollback_commit(&cfg);
    // `save_point` logs its row before the commit that retries the failed one.
    let sp = e.save_point().expect("save point");
    assert!(e.degraded().is_none());
    assert!(e.save_points().expect("save points").contains(&sp));
    let again = Engine::open(e.into_store(), None).expect("reopen");
    assert_eq!(again.config(), &cfg);
}

/// The names generator is compared before the world is derived (seconds for a planet). The
/// stored configuration here cannot be derived from, so an open that derives first reports
/// that instead, as it does for a save of this build's generator.
#[test]
fn another_names_generator_is_refused_before_the_world_is_derived() {
    let open_edited = |names: Option<Hash128>| {
        let mut e = bare(13);
        let mut v: serde_json::Value =
            canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
        v["cfg"]["cosmos_subdiv"] = 0.into();
        if let Some(h) = names {
            v["names_generator"] = serde_json::to_value(h).expect("hash");
        }
        let bytes = serde_json::to_vec(&v).expect("bytes");
        e.record
            .commit(Some(SnapshotWrite { bytes, keep: false }))
            .expect("the record takes any snapshot bytes");
        Engine::open(e.into_store(), None)
            .map(|_| ())
            .expect_err("refused")
    };
    match open_edited(None) {
        LoadError::Genesis(GenesisError::Config(m)) => assert!(m.contains("cosmos_subdiv"), "{m}"),
        other => panic!("expected a refused configuration, got {other:?}"),
    }
    let engine = genesis::world_names()
        .generator_hash()
        .expect("names generator hash");
    match open_edited(Some(Hash128::ZERO)) {
        LoadError::NamesGenerator { save, engine: g } => {
            assert_eq!((save, g), (Hash128::ZERO, engine))
        }
        other => panic!("expected a names generator mismatch, got {other:?}"),
    }
}

/// The home and the genesis year of the save must be the derived ones, or the roster and the
/// clock would belong to another world than the state. A changed `sim` (it decides which homes
/// are livable) is named as the reason; under the saved one the build has drifted.
#[test]
fn a_save_whose_home_or_year_is_derived_differently_is_refused() {
    let open_moved = |moves: fn(&mut genesis::GenesisInfo), over: Option<EngineConfig>| {
        let mut e = bare(16);
        moves(&mut e.info);
        let bytes = e.snapshot_bytes().expect("snapshot");
        e.record
            .commit(Some(SnapshotWrite { bytes, keep: false }))
            .expect("the record takes any snapshot bytes");
        Engine::open(e.into_store(), over).map(|_| ())
    };
    let mut sim = EngineConfig::bare();
    sim.sim.max_catchup_days = 10;
    let mut other = EngineConfig::bare();
    other.snapshot_every_rows += 1;

    open_moved(|_| {}, Some(sim.clone())).expect("a sim override that moves nothing is taken");
    let moves: [fn(&mut genesis::GenesisInfo); 2] =
        [|i| i.home_site.nth += 1, |i| i.year += 2000.0];
    for m in moves {
        match open_moved(m, Some(sim.clone())) {
            Err(LoadError::WorldKeys(m)) => assert!(m.starts_with("sim (home "), "{m}"),
            r => panic!("expected a refused override, got {r:?}"),
        }
        for over in [None, Some(other.clone())] {
            match open_moved(m, over) {
                Err(LoadError::Drift(m)) => assert!(m.starts_with("home "), "{m}"),
                r => panic!("expected drift, got {r:?}"),
            }
        }
    }
}

/// A healthy store whose save point is of an older snapshot format (its scene lacks fields this
/// format requires): the rollback names the format and changes nothing, the open is a version
/// mismatch. Neither reports the first missing field.
#[test]
fn an_older_save_point_is_refused_by_its_format_on_rollback_and_open() {
    let mut e = bare(7);
    let mut old: serde_json::Value =
        canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
    old["format"] = serde_json::json!(3);
    old["scenes"] = serde_json::json!([{ "id": 1 }]);
    let bytes = serde_json::to_vec(&old).expect("bytes");
    let seq = e
        .record
        .commit(Some(SnapshotWrite { bytes, keep: true }))
        .expect("the record takes any snapshot bytes")
        .seq;
    match refused_rollback(&mut e, seq) {
        RollbackError::VersionMismatch { save, .. } => assert_eq!(save, "snapshot format 3"),
        other => panic!("expected a version mismatch, got {other:?}"),
    }
    match Engine::open(e.into_store(), None).map(|_| ()) {
        Err(LoadError::VersionMismatch { save, .. }) => assert_eq!(save, "snapshot format 3"),
        other => panic!("expected a version mismatch, got {other:?}"),
    }
}

/// A rollback keeps a healthy save point of another format apart from a damaged one, as a load
/// does (ARCHITECTURE.md 10.3: exit 3, not 2).
#[test]
fn a_rollback_refusal_keeps_the_format_mismatch_apart() {
    let other = SnapshotRefusal::Version {
        save: "snapshot format 3".into(),
        engine: format!("snapshot format {SNAPSHOT_FORMAT}"),
    };
    match RollbackError::from(other) {
        RollbackError::VersionMismatch { save, engine } => {
            assert_eq!(save, "snapshot format 3");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        e => panic!("expected a version mismatch, got {e:?}"),
    }
    match RollbackError::from(SnapshotRefusal::Unreadable("missing field".into())) {
        RollbackError::Snapshot(d) => assert_eq!(d, "missing field"),
        e => panic!("expected a snapshot error, got {e:?}"),
    }
}

/// A save point of another snapshot format is a version mismatch, as on open, and it is
/// refused before the record is rewound (ARCHITECTURE.md 10.2).
#[test]
fn a_save_point_of_another_snapshot_format_is_not_restored() {
    let mut e = bare(11);
    let sp = e.save_point().expect("save point");
    let mut v: serde_json::Value =
        canon::from_json_bytes(&e.record.kept_snapshot(sp).expect("kept bytes")).expect("json");
    v.as_object_mut()
        .expect("object")
        .insert("format".into(), (SNAPSHOT_FORMAT - 1).into());
    let bytes = serde_json::to_vec(&v).expect("bytes");
    let old = e
        .record
        .commit(Some(SnapshotWrite { bytes, keep: true }))
        .expect("the record takes any snapshot bytes")
        .seq;
    match refused_rollback(&mut e, old) {
        RollbackError::VersionMismatch { save, engine } => {
            assert_eq!(save, format!("snapshot format {}", SNAPSHOT_FORMAT - 1));
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {other:?}"),
    }
    e.rollback(sp)
        .expect("the save point of this format still restores");
}

/// A read-only engine writes nothing, whatever its store allows: `MemStore` takes every append,
/// so the engine itself has to refuse before the rewind.
#[test]
fn a_read_only_engine_refuses_a_rollback_before_the_rewind() {
    let mut e = bare(14);
    let sp = e.save_point().expect("save point");
    e.advance(Span::hours(1)).expect("advance");
    e.close().expect("close");
    let mut ro = Engine::open_read_only(e.into_store(), None).expect("read-only open");
    ro.advance(Span::hours(1))
        .expect("a read-only engine advances in memory");
    assert!(
        ro.record.pending() > 0,
        "the in-memory run left rows a rewind would commit"
    );
    match refused_rollback(&mut ro, sp) {
        RollbackError::Store(StoreError::ReadOnly(m)) => assert!(m.contains("read-only"), "{m}"),
        other => panic!("expected a read-only refusal, got {other:?}"),
    }
}

/// A save point of the same seed but another genesis spec is another world: it is refused
/// before the record is rewound, not by the load that follows the rewind.
#[test]
fn a_save_point_of_another_genesis_spec_is_not_restored() {
    let mut e = bare(12);
    let sp = e.save_point().expect("save point");
    e.spec.persons += 1;
    match refused_rollback(&mut e, sp) {
        RollbackError::Snapshot(m) => assert!(m.contains("another world"), "{m}"),
        other => panic!("expected a refused snapshot, got {other:?}"),
    }
}
