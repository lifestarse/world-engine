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
    e.run_until_decision(Span::hours(5)).unwrap();
    let fp0 = fingerprint_of(&e);
    let t0 = e.now();
    let sp = e.save_point().unwrap();
    assert_eq!(e.save_points().unwrap(), vec![sp]);
    e.run_until_decision(Span::hours(7)).unwrap();
    let fp1 = fingerprint_of(&e);
    assert_ne!(fp0, fp1);
    e.rollback(sp).unwrap();
    assert_eq!(e.now(), t0);
    assert_eq!(fingerprint_of(&e), fp0);
    e.run_until_decision(Span::hours(7)).unwrap();
    assert_eq!(fingerprint_of(&e), fp1);
    // Only save points are rollback targets; a failed rollback changes nothing.
    assert!(matches!(
        e.rollback(EventSeq(2)),
        Err(RollbackError::NotKept(_))
    ));
    assert_eq!(fingerprint_of(&e), fp1);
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
    e.run_until_decision(Span::hours(9)).unwrap();
    e.close().unwrap();
    let (fp, now) = (fingerprint_of(&e), e.now());
    let mut again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((fingerprint_of(&again), again.now()), (fp, now));
    // Both continue the same way.
    let mut fresh = bare(72, 5);
    fresh.run_until_decision(Span::hours(9)).unwrap();
    fresh.run_until_decision(Span::hours(4)).unwrap();
    again.run_until_decision(Span::hours(4)).unwrap();
    assert_eq!(fingerprint_of(&again), fingerprint_of(&fresh));
}

#[test]
fn an_unclosed_world_is_replayed_from_its_log() {
    let mut e = bare(73, 5);
    let who = e.info().head.unwrap();
    e.run_until_decision(Span::hours(2)).unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    for i in 0..5 {
        let r = e.run_until_decision(Span::hours(3)).unwrap();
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
    e.run_until_decision(Span::hours(2)).unwrap();
    let home = e.info().home_site;
    e.watch(home, true).unwrap();
    let (fp, now) = (fingerprint_of(&e), e.now());
    // No close: the only snapshot is the genesis one; everything after it is replayed.
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(again.now(), now);
    assert_eq!(fingerprint_of(&again), fp);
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
    e.run_until_decision(Span::hours(9)).unwrap();
    let id = e.open_planned(who).unwrap();
    assert!(id.is_some(), "the head has a planned scene at 09:00");
    e.run_until_decision(Span::minutes(1)).unwrap();
    let open: Vec<_> = e.god().open_scenes();
    assert!(!open.is_empty());
    let fp = fingerprint_of(&e);
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(again.god().open_scenes(), open);
    assert_eq!(fingerprint_of(&again), fp);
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
    e.run_until_decision(Span::hours(26)).unwrap();
    let (fp, now) = (fingerprint_of(&e), e.now());
    // The periodic snapshot is recent: reopening needs only a short replay and lands on the same world.
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((fingerprint_of(&again), again.now()), (fp, now));
}
