//! Save points, rollback, reopening a save and replay of logged inputs.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_contracts::control::Intent;
use we_contracts::scales::MoveClass;
use we_core::id::EventSeq;
use we_core::record::MemStore;
use we_core::time::Span;
use we_world::{ControlMode, Engine, LoadError, RollbackError, StopReason, WorldEvent};

#[test]
fn rollback_returns_to_the_save_point_and_the_future_repeats() {
    let mut e = bare(71, 5);
    e.run_until_decision(Span::hours(5));
    let fp0 = e.fingerprint();
    let t0 = e.now();
    let sp = e.save_point().unwrap();
    assert_eq!(e.save_points().unwrap(), vec![sp]);
    e.run_until_decision(Span::hours(7));
    let fp1 = e.fingerprint();
    assert_ne!(fp0, fp1);
    e.rollback(sp).unwrap();
    assert_eq!(e.now(), t0);
    assert_eq!(e.fingerprint(), fp0);
    e.run_until_decision(Span::hours(7));
    assert_eq!(e.fingerprint(), fp1);
    // Only save points are rollback targets; a failed rollback changes nothing.
    assert!(matches!(
        e.rollback(EventSeq(2)),
        Err(RollbackError::NotKept(_))
    ));
    assert_eq!(e.fingerprint(), fp1);
    assert!(e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .iter()
        .any(|w| matches!(w, WorldEvent::RolledBack { .. })));
    assert!(
        e.record().verify().problems.is_empty(),
        "{:?}",
        e.record().verify().problems
    );
}

#[test]
fn a_closed_world_reopens_identical() {
    let mut e = bare(72, 5);
    e.run_until_decision(Span::hours(9));
    e.close().unwrap();
    let (fp, now) = (e.fingerprint(), e.now());
    let mut again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((again.fingerprint(), again.now()), (fp, now));
    // Both continue the same way.
    let mut fresh = bare(72, 5);
    fresh.run_until_decision(Span::hours(9));
    fresh.run_until_decision(Span::hours(4));
    again.run_until_decision(Span::hours(4));
    assert_eq!(again.fingerprint(), fresh.fingerprint());
}

#[test]
fn an_unclosed_world_is_replayed_from_its_log() {
    let mut e = bare(73, 5);
    let who = e.info().head.unwrap();
    e.run_until_decision(Span::hours(2));
    let c = e.attach(who, ControlMode::External).unwrap();
    for i in 0..5 {
        let r = e.run_until_decision(Span::hours(3));
        if r.stopped != StopReason::NeedDecision {
            continue;
        }
        let obs = e.observe(c).unwrap();
        let go = obs
            .menu
            .iter()
            .find(|m| m.class == MoveClass::Leave && m.target.is_some())
            .map(|m| m.id);
        match (i % 2, go) {
            (0, Some(id)) => e.submit(c, Intent::pick(id)).unwrap(),
            _ => e.submit(c, Intent::wait()).unwrap(),
        };
    }
    e.set_autopilot(c, true).unwrap();
    e.run_until_decision(Span::hours(2));
    let home = e.info().home_site;
    e.watch(home, true);
    let (fp, now) = (e.fingerprint(), e.now());
    // No close: the only snapshot is the genesis one; everything after it is replayed.
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(again.now(), now);
    assert_eq!(again.fingerprint(), fp);
    assert!(again
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .iter()
        .any(|w| matches!(w, WorldEvent::Resumed { .. })));
}

#[test]
fn a_planned_scene_survives_reopening() {
    let mut e = bare(61, 5);
    let who = e.info().head.unwrap();
    // Up to 09:00 of the first day, then open the day-plan scene of the hour.
    e.run_until_decision(Span::hours(9));
    let id = e.open_planned(who).unwrap();
    assert!(id.is_some(), "the head has a planned scene at 09:00");
    e.run_until_decision(Span::minutes(1));
    let open: Vec<_> = e.god().open_scenes();
    assert!(!open.is_empty());
    let fp = e.fingerprint();
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(again.god().open_scenes(), open);
    assert_eq!(again.fingerprint(), fp);
}

#[test]
fn an_empty_store_is_not_a_save() {
    assert!(matches!(
        Engine::open(MemStore::new(), None),
        Err(LoadError::Empty)
    ));
}

#[test]
fn snapshots_follow_the_row_policy() {
    let cfg = we_world::EngineConfig {
        snapshot_every_rows: 10,
        ..we_world::EngineConfig::bare()
    };
    let mut e =
        Engine::genesis(we_core::id::WorldSeed(74), &spec(4), cfg, MemStore::new()).unwrap();
    e.run_until_decision(Span::hours(26));
    let (fp, now) = (e.fingerprint(), e.now());
    // The periodic snapshot is recent: reopening needs only a short replay and lands on the same world.
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((again.fingerprint(), again.now()), (fp, now));
}

/// A store that counts the rows it hands out, to see how much of the log a load reads.
struct Counting {
    inner: MemStore,
    read: std::cell::Cell<u64>,
}

impl we_core::record::EventStore for Counting {
    fn head(&self) -> we_core::record::Head {
        self.inner.head()
    }
    fn append(
        &mut self,
        rows: &[we_core::record::Row],
        snapshot: Option<&we_core::record::SnapshotWrite>,
    ) -> Result<we_core::record::Head, we_core::record::StoreError> {
        self.inner.append(rows, snapshot)
    }
    fn rows(&self, from: EventSeq, to: EventSeq) -> Result<Vec<we_core::record::Row>, we_core::record::StoreError> {
        let rows = self.inner.rows(from, to)?;
        self.read.set(self.read.get() + rows.len() as u64);
        Ok(rows)
    }
    fn current_snapshot(&self) -> Result<Option<Vec<u8>>, we_core::record::StoreError> {
        self.inner.current_snapshot()
    }
    fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, we_core::record::StoreError> {
        self.inner.kept_snapshot(seq)
    }
    fn kept_seqs(&self) -> Result<Vec<EventSeq>, we_core::record::StoreError> {
        self.inner.kept_seqs()
    }
    fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), we_core::record::StoreError> {
        self.inner.put_checkpoint(seq, bytes)
    }
    fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, we_core::record::StoreError> {
        self.inner.checkpoint(seq)
    }
    fn anchor(&self) -> Result<Option<we_core::record::Head>, we_core::record::StoreError> {
        self.inner.anchor()
    }
    fn manifest(&self) -> Result<Option<we_core::canon::Versions>, we_core::record::StoreError> {
        self.inner.manifest()
    }
}

#[test]
fn opening_a_closed_world_reads_its_log_once_and_replays_nothing() {
    // requests/_world_cli_findings.json truth:T6: the load re-read the whole log (and kept a copy
    // of every row in memory) to find the replay cut; only the rows after the snapshot mark are needed.
    let mut e = bare(75, 5);
    e.run_until_decision(Span::hours(30));
    e.close().unwrap();
    let (fp, now) = (e.fingerprint(), e.now());
    let store = Counting { inner: e.into_store(), read: std::cell::Cell::new(0) };
    let head = we_core::record::EventStore::head(&store).seq.0;
    assert!(head > 100, "the log is too short to tell one read from two: {head} rows");
    let again = Engine::open(store, None).unwrap();
    assert_eq!((again.fingerprint(), again.now()), (fp, now));
    let read = again.record().store().read.get();
    // Record::open indexes the log once (and reads the anchor row); nothing after the mark.
    assert!(read <= head + 1, "opening a closed world of {head} rows read {read} rows");
}

#[test]
fn a_planet_record_that_does_not_decode_is_drift_naming_the_row() {
    // A malformed planet record used to be skipped like any other row ("no planet record").
    use we_core::record::RowBody;
    let mut e = Engine::genesis(we_core::id::WorldSeed(76), &spec(4), full_cfg(), MemStore::new()).unwrap();
    e.close().unwrap();
    let head = e.record().head().seq;
    let seq = e
        .record()
        .rows(EventSeq(1), head)
        .unwrap()
        .into_iter()
        .find(|r| matches!(&r.body, RowBody::Event(ev) if ev.is::<we_cosmos::assembly::PlanetMaterialized>()))
        .expect("a planet world logs its planet record")
        .seq;
    let mut store = e.into_store();
    store.tamper_row(seq, |row| {
        if let RowBody::Event(ev) = &mut row.body {
            ev.body = serde_json::json!("not a planet");
        }
    });
    match Engine::open(store, None) {
        Err(LoadError::Drift(m)) => assert!(m.contains(&format!("planet record row {}", seq.0)), "{m}"),
        other => panic!("expected drift, got {:?}", other.map(|_| ())),
    }
}
