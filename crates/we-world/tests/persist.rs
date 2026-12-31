//! Save points, rollback, reopening a save and replay of logged inputs.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_contracts::control::{Controller, Decision, Intent, Observation};
use we_contracts::effect::TraceKind;
use we_contracts::keys::{ControllerId, SceneKey, TraceKey};
use we_contracts::scales::MoveClass;
use we_contracts::scales::{CastTier, Channel, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_contracts::simple::SimpleValue;
use we_core::canon;
use we_core::event::{Audience, Event, Scope};
use we_core::id::{ActorId, EventSeq};
use we_core::record::{MemStore, Record, SnapshotWrite};
use we_core::time::Span;
use we_world::engine::SNAPSHOT_FORMAT;
use we_world::{
    ControlMode, Engine, EngineConfig, GenesisError, LoadError, RollbackError, SceneError,
    StopReason, WorldEvent,
};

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

/// Appends rows to a closed save, as a damaged or foreign writer would; the hash chain stays valid.
fn append(store: MemStore, events: Vec<Event>) -> MemStore {
    let mut r = Record::open(store).unwrap();
    r.add_events(events);
    r.commit(None).unwrap();
    r.into_store()
}

/// Replaces the current snapshot of a closed save by an edited copy; the record stays valid.
fn rewrite_snapshot(store: MemStore, change: impl FnOnce(&mut serde_json::Value)) -> MemStore {
    let mut r = Record::open(store).unwrap();
    let bytes = r
        .load_snapshot()
        .unwrap()
        .expect("a closed save has a snapshot");
    let mut v: serde_json::Value = canon::from_json_bytes(&bytes).unwrap();
    change(&mut v);
    let bytes = canon::to_canon_bytes(&v).unwrap();
    r.commit(Some(SnapshotWrite { bytes, keep: false }))
        .unwrap();
    r.into_store()
}

/// Opening `store` is a version mismatch that names snapshot format `format` and that of this build.
fn refused_as_format(format: u32, store: MemStore) {
    match Engine::open(store, None) {
        Err(LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, format!("snapshot format {format}"));
            assert_eq!(
                engine,
                format!("snapshot format {}", we_world::engine::SNAPSHOT_FORMAT)
            );
        }
        other => panic!("expected the format refusal, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn a_format_3_save_is_refused_by_its_format() {
    let mut e = bare(85, 4);
    e.run_until_decision(Span::hours(2)).unwrap();
    e.close().unwrap();
    let by = ActorId::Person(e.info().head.unwrap());
    let place = e.god().state().whereabouts.bound_for(by).unwrap();
    let mut traces = we_acts::TraceStore::default();
    traces.add(
        place,
        TraceKind::Stain,
        TraceKey::from(TraceKind::Stain),
        Channel::Sight,
        by,
        e.now(),
        we_acts::FamilyId::core(),
        None,
        SimpleValue::default(),
    );
    let traces = canon::to_value(&traces).unwrap();
    let base = e.into_store();
    // A save of this build's format with a trace opens after the same rewrite.
    let now = rewrite_snapshot(base.clone(), |v| {
        v["state"]["acts"]["traces"] = traces.clone()
    });
    let again = Engine::open(now, None).unwrap();
    assert_eq!(again.god().state().acts.traces.len(), 1);

    // Every field still decodes: only the number refuses it.
    refused_as_format(
        3,
        rewrite_snapshot(base.clone(), |v| v["format"] = serde_json::json!(3)),
    );
    // A damaged snapshot of this build's format is no version mismatch.
    let damaged = Engine::open(
        rewrite_snapshot(base.clone(), |v| v["state"] = serde_json::json!("damaged")),
        None,
    )
    .map(|_| ());
    assert!(
        matches!(damaged, Err(LoadError::Snapshot(_))),
        "{damaged:?}"
    );
    // As format 3 wrote a trace, without its key and sense: the format is named, not the missing field.
    refused_as_format(
        3,
        rewrite_snapshot(base, |v| {
            v["format"] = serde_json::json!(3);
            let mut old = traces.clone();
            for list in old["by_place"].as_object_mut().unwrap().values_mut() {
                for field in ["key", "channel"] {
                    list[0]
                        .as_object_mut()
                        .unwrap()
                        .remove(field)
                        .expect("a trace has its key and sense");
                }
            }
            v["state"]["acts"]["traces"] = old;
        }),
    );
}

/// Format 11 is the layout before the land store, the element store and the doer and place of a
/// deferred port call. The number is written out, so the test stays about that layout when the format moves on.
#[test]
fn a_format_11_save_is_refused_by_its_format() {
    use we_acts_material::elements::{self, PortCall};
    use we_acts_material::route::{Deferred, ResidueRouter};
    use we_acts_material::MatEffect;
    let mut e = bare(87, 4);
    e.run_until_decision(Span::hours(2)).unwrap();
    e.close().unwrap();
    let me = ActorId::Person(e.info().head.unwrap());
    let place = e.god().state().whereabouts.bound_for(me).unwrap();
    let (plain, now) = (e.fingerprint().unwrap(), e.now());
    let base = e.into_store();
    // Nobody worked the land or lit a fire, so this save has no field that format 11 did not have:
    // only the number can say that its log was made under other effect rules.
    refused_as_format(
        11,
        rewrite_snapshot(base.clone(), |v| v["format"] = serde_json::json!(11)),
    );

    // The end of a long fanning, still held back.
    let call = PortCall {
        family: we_acts_material::common::ELEMENTS.into(),
        port: "fire.fan".into(),
        cls: "el.fan".into(),
        actor: me,
        place: Some(we_contracts::actions::TargetRef::Place(place)),
        n: 0,
        primitive: "exert_force".into(),
        roles: Default::default(),
        manner: None,
        amount: None,
        topic: None,
        check: None,
        degree: None,
        grade: None,
        seconds: None,
        open: false,
        method: None,
        tool: None,
        met: "light".into(),
        met_detail: None,
        physics: elements::data().world.physics.clone(),
    };
    let held = Deferred {
        due_s: we_world::dispatch::clock_s(now) + 3600.0,
        seq: 1,
        k: 0,
        actor: me,
        class: we_contracts::keys::ClassId::new("el.fan").unwrap(),
        attend: true,
        effects: vec![MatEffect::Port(Box::new(call))],
    };
    let router = canon::to_value(&ResidueRouter { queue: vec![held] }).unwrap();
    // In this build's format the save opens with the call in it.
    let ours = rewrite_snapshot(base.clone(), |v| v["acts_ext"]["router"] = router.clone());
    let again = Engine::open(ours, None).unwrap();
    assert_ne!(
        again.fingerprint().unwrap(),
        plain,
        "the held call is part of the world"
    );
    // As format 11 wrote it, without its doer and place: the format is named, not the missing field.
    let mut old = router;
    let call = old
        .pointer_mut("/queue/0/effects/0/port")
        .and_then(|c| c.as_object_mut())
        .expect("the held call");
    for field in ["actor", "place"] {
        call.remove(field).expect("a call has its doer and place");
    }
    let undecodable = rewrite_snapshot(base.clone(), |v| v["acts_ext"]["router"] = old.clone());
    let undecodable = Engine::open(undecodable, None).map(|_| ());
    assert!(
        matches!(undecodable, Err(LoadError::Snapshot(_))),
        "{undecodable:?}"
    );
    refused_as_format(
        11,
        rewrite_snapshot(base, |v| {
            v["format"] = serde_json::json!(11);
            v["acts_ext"]["router"] = old;
        }),
    );
}

fn replay_error(r: Result<Engine<MemStore>, LoadError>) -> String {
    match r {
        Err(LoadError::Replay(m)) => m,
        Err(e) => panic!("expected a replay error, got {e}"),
        Ok(_) => panic!("expected a replay error, the save opened"),
    }
}

#[test]
fn a_world_row_that_does_not_decode_fails_the_open() {
    let mut e = bare(75, 4);
    e.run_until_decision(Span::hours(2)).unwrap();
    let at = e.now();
    let seq = e.record().head().seq.0 + 1;
    // A row of this crate's kind whose body is no world event.
    let bad = Event {
        at,
        scope: Scope::World,
        kind: "world.event".into(),
        audience: Audience::Engine,
        actor: None,
        place: None,
        cause: None,
        body: serde_json::json!({ "no_such_event": { "x": 1 } }),
    };
    // A row of another crate's kind is not read by the world and does not matter.
    let foreign = Event {
        kind: "elsewhere.event".into(),
        body: serde_json::json!({ "anything": true }),
        ..bad.clone()
    };
    let store = append(e.into_store(), vec![foreign, bad]);
    let m = replay_error(Engine::open(store, None));
    assert!(m.starts_with(&format!("row {}:", seq + 1)), "{m}");
}

#[test]
fn a_logged_input_that_no_longer_applies_fails_the_open() {
    let mut e = bare(76, 4);
    let who = e.info().head.unwrap();
    e.run_until_decision(Span::hours(2)).unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    // Commits the attachment (a zero span runs nothing).
    e.run_until_decision(Span::ZERO).unwrap();
    let at = e.now();
    let seq = e.record().head().seq.0 + 1;
    // A second attachment of a person who is already driven cannot be re-applied.
    let twice = WorldEvent::Attached {
        controller: ControllerId(c.0 + 1),
        person: who,
    };
    let store = append(
        e.into_store(),
        vec![Event::new(at, Scope::World, &twice).unwrap()],
    );
    let m = replay_error(Engine::open(store, None));
    assert!(m.starts_with(&format!("row {seq}: attach:")), "{m}");
    assert!(m.contains("already driven"), "{m}");
}

#[test]
fn a_session_input_without_a_session_fails_the_open() {
    let mut e = bare(77, 4);
    e.run_until_decision(Span::hours(1)).unwrap();
    let at = e.now();
    let seq = e.record().head().seq.0 + 1;
    let ghost = WorldEvent::Autopilot {
        controller: ControllerId(99),
        on: true,
    };
    let store = append(
        e.into_store(),
        vec![Event::new(at, Scope::World, &ghost).unwrap()],
    );
    let m = replay_error(Engine::open(store, None));
    assert!(m.starts_with(&format!("row {seq}: autopilot:")), "{m}");
}

fn spec_at(e: &Engine<MemStore>, start: we_core::time::Instant) -> SceneSpec {
    let who = e.info().head.unwrap();
    let place = e
        .god()
        .state()
        .whereabouts
        .bound_for(ActorId::Person(who))
        .unwrap();
    SceneSpec {
        key: SceneKey::new("t.request").unwrap(),
        kind: SceneKind::Daily,
        place,
        start,
        step: Span::seconds(60),
        cast: vec![CastRole {
            actor: ActorId::Person(who),
            tier: CastTier::Lead,
            side: None,
            group: None,
            at_m: None,
            face_deg: None,
        }],
        ends: vec![],
        max_moments: 3,
        beats: vec![],
    }
}

#[test]
fn a_scene_request_that_failed_when_logged_replays_as_a_failure() {
    let mut e = bare(78, 4);
    let t0 = e.now();
    e.run_until_decision(Span::hours(1)).unwrap();
    // Logged, refused: the scene would start before the clock.
    let early = spec_at(&e, t0);
    assert_eq!(e.open_scene(early), Err(SceneError::StartBeforeClock));
    let ok = spec_at(&e, e.now());
    let id = e.open_scene(ok).unwrap();
    // Runs the scene a minute, which commits both requests.
    e.run_until_decision(Span::minutes(1)).unwrap();
    let (fp, now) = (e.fingerprint().unwrap(), e.now());
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((again.fingerprint().unwrap(), again.now()), (fp, now));
    assert_eq!(again.god().open_scenes(), vec![id]);
}

#[test]
fn a_scene_request_whose_outcome_differs_on_replay_fails_the_open() {
    let mut e = bare(79, 4);
    let t0 = e.now();
    e.run_until_decision(Span::hours(1)).unwrap();
    let at = e.now();
    let seq = e.record().head().seq.0 + 1;
    // The log claims that a request which cannot succeed opened a scene.
    let early = spec_at(&e, t0);
    let site = e.info().home_site;
    let rows = vec![
        WorldEvent::SceneRequested {
            spec: Box::new(early.clone()),
        },
        WorldEvent::SceneOpened {
            scene: we_core::id::SceneId(1 << 40),
            key: early.key.as_str().to_string(),
            kind: early.kind,
            site,
            place: early.place,
            cast: early.cast.iter().map(|c| c.actor).collect(),
            auto: None,
        },
    ];
    let rows = rows
        .iter()
        .map(|w| Event::new(at, Scope::World, w).unwrap())
        .collect();
    let m = replay_error(Engine::open(append(e.into_store(), rows), None));
    assert!(
        m.starts_with(&format!("row {seq}: scene request failed on replay")),
        "{m}"
    );
}

#[test]
fn an_admission_by_the_visitor_upkeep_is_not_replayed_as_an_input() {
    let mut e = bare(80, 4);
    let who = e.info().head.unwrap();
    e.run_until_decision(Span::hours(1)).unwrap();
    let at = e.now();
    let seq = e.record().head().seq.0 + 1;
    let scene = we_core::id::SceneId(1 << 40);
    let actor = ActorId::Person(who);
    let admitted = WorldEvent::ActorAdmitted {
        scene,
        actor,
        door: false,
    };
    let row = |w: &WorldEvent| Event::new(at, Scope::World, w).unwrap();
    let base = e.into_store();
    // Followed by the visitor's "in" row of the same instant: regenerated by the run, skipped.
    let visitor = WorldEvent::Visitor {
        scene,
        actor,
        state: "in".into(),
        waited: 0,
    };
    let store = append(base.clone(), vec![row(&admitted), row(&visitor)]);
    assert!(Engine::open(store, None).is_ok());
    // Alone it is an `Engine::admit` call, re-applied: the scene does not exist.
    let store = append(base, vec![row(&admitted)]);
    let m = replay_error(Engine::open(store, None));
    assert!(m.starts_with(&format!("row {seq}: admit:")), "{m}");
}

/// The head of a world at 08:30 of the first day, driven by a controller who has to decide,
/// and the id of the first exit of his menu.
fn at_the_first_exit(
    seed: u64,
) -> (
    Engine<MemStore>,
    ControllerId,
    we_contracts::control::MoveId,
) {
    let mut e = bare(seed, 6);
    let who = e.info().head.unwrap();
    e.run_until_decision(Span::hours(8)).unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    assert_eq!(
        e.run_until_decision(Span::hours(1)).unwrap().stopped,
        StopReason::NeedDecision
    );
    let go = e
        .observe(c)
        .unwrap()
        .menu
        .iter()
        .find(|m| m.verb.as_str() == "go" && m.target.is_some())
        .map(|m| m.id)
        .expect("an exit");
    (e, c, go)
}

/// What an observation left in the session (handles, menu) is replayed when the controller then
/// defers or waits. The state is compared before any later intent: the replay of an intent looks
/// by itself and would hide a lost observation.
#[test]
fn an_observation_answered_with_defer_or_wait_is_replayed() {
    for wait in [false, true] {
        let (mut e, c, _) = at_the_first_exit(85);
        if wait {
            e.wait(c, Span::minutes(90)).unwrap();
        } else {
            e.defer(c).unwrap();
        }
        // Commits the answer and stops before the next decision.
        assert_eq!(
            e.run_until_decision(Span::minutes(1)).unwrap().stopped,
            StopReason::BudgetSpent
        );
        let log = e.god().events_of::<WorldEvent>().unwrap();
        assert!(
            log.iter()
                .any(|w| matches!(w, WorldEvent::Observed { controller } if *controller == c)),
            "wait: {wait}: the observation is not in the log"
        );
        let (fp, now) = (fingerprint_of(&e), e.now());
        let mut e = Engine::open(e.into_store(), None).unwrap();
        assert_eq!((fingerprint_of(&e), e.now()), (fp, now), "wait: {wait}");

        // The reopened world goes on to an intent and is replayed once more.
        assert_eq!(
            e.run_until_decision(Span::hours(3)).unwrap().stopped,
            StopReason::NeedDecision
        );
        let go = e
            .observe(c)
            .unwrap()
            .menu
            .iter()
            .find(|m| m.verb.as_str() == "go" && m.target.is_some())
            .map(|m| m.id)
            .expect("an exit");
        e.submit(c, Intent::pick(go)).unwrap();
        assert_eq!(
            e.run_until_decision(Span::hours(3)).unwrap().stopped,
            StopReason::NeedDecision
        );
        // The look is an input and in the store when it returns, so the fingerprint is taken after it: the replay looks too.
        let next = e.observe(c).unwrap();
        let (fp, now) = (fingerprint_of(&e), e.now());
        let mut again = Engine::open(e.into_store(), None).unwrap();
        assert_eq!(
            (fingerprint_of(&again), again.now()),
            (fp, now),
            "wait: {wait}"
        );
        assert_eq!(again.observe(c).unwrap(), next, "wait: {wait}");
    }
}

/// The same for an in-process controller, whose answers are logged by another path.
#[test]
fn an_observation_of_a_scripted_controller_is_replayed() {
    struct Always(Decision);
    impl Controller for Always {
        fn decide(&mut self, obs: &Observation) -> Decision {
            assert!(!obs.menu.is_empty());
            self.0.clone()
        }
    }
    // A walk to nowhere is refused: every answer but the first follows a result he was shown.
    let walk = we_contracts::control::Frame {
        class: we_contracts::keys::ClassId::new("motion.walk").unwrap(),
        roles: Default::default(),
        amount: None,
        topic: None,
        due_days: None,
    };
    let walk = Decision::Act(Intent {
        choice: we_contracts::control::Choice::Free(walk),
        ..Intent::wait()
    });
    for decision in [Decision::Defer, Decision::Wait(Span::minutes(90)), walk] {
        let mut e = bare(85, 6);
        let who = e.info().head.unwrap();
        e.run_until_decision(Span::hours(8)).unwrap();
        let c = e
            .attach(
                who,
                ControlMode::Scripted(Box::new(Always(decision.clone()))),
            )
            .unwrap();
        e.run_until_decision(Span::hours(3)).unwrap();
        assert!(e
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .iter()
            .any(|w| matches!(w, WorldEvent::Observed { controller } if *controller == c)));
        let (fp, now) = (fingerprint_of(&e), e.now());
        let mut again = Engine::open(e.into_store(), None).unwrap();
        // A reopened session has lost its in-process controller; that mark is part of the state.
        again
            .reattach(c, Box::new(Always(decision.clone())))
            .unwrap();
        assert_eq!(
            (fingerprint_of(&again), again.now()),
            (fp, now),
            "{decision:?}"
        );
    }
}

#[test]
fn a_save_in_which_the_visitor_upkeep_admitted_someone_reopens_identical() {
    let seed = 84;
    // Where the exit leads: a dry run of the same world.
    let (mut dry, c, go) = at_the_first_exit(seed);
    let who = dry.info().head.unwrap();
    let from = dry
        .god()
        .state()
        .whereabouts
        .bound_for(ActorId::Person(who));
    dry.submit(c, Intent::pick(go)).unwrap();
    dry.run_until_decision(Span::minutes(1)).unwrap();
    let dest = dry
        .god()
        .state()
        .whereabouts
        .bound_for(ActorId::Person(who))
        .unwrap();
    assert_ne!(Some(dest), from, "the exit moved nobody");
    // A scene at that place with somebody else, then the head walks in: the visitor upkeep
    // admits him (the scene has no door).
    let (mut e, c, go) = at_the_first_exit(seed);
    let host = e
        .god()
        .state()
        .people
        .iter()
        .map(|(p, _)| p)
        .find(|p| *p != who)
        .unwrap();
    let mut s = spec_at(&e, e.now());
    s.place = dest;
    s.cast[0].actor = ActorId::Person(host);
    s.max_moments = 30;
    let id = e.open_scene(s).unwrap();
    e.submit(c, Intent::pick(go)).unwrap();
    for _ in 0..5 {
        if e.run_until_decision(Span::minutes(1)).unwrap().stopped == StopReason::NeedDecision {
            e.submit(c, Intent::wait()).unwrap();
        }
    }
    let log = e.god().events_of::<WorldEvent>().unwrap();
    let head = ActorId::Person(who);
    let admitted = log.iter().position(|w| {
        matches!(w, WorldEvent::ActorAdmitted { scene, actor, .. } if *scene == id && *actor == head)
    });
    let came_in = log.iter().position(|w| {
        matches!(w, WorldEvent::Visitor { scene, actor, state, .. } if *scene == id && *actor == head && state == "in")
    });
    assert!(
        matches!((admitted, came_in), (Some(a), Some(v)) if a < v),
        "the upkeep did not admit the head: {admitted:?} {came_in:?}"
    );
    let (fp, now, open) = (e.fingerprint().unwrap(), e.now(), e.god().open_scenes());
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((again.fingerprint().unwrap(), again.now()), (fp, now));
    assert_eq!(again.god().open_scenes(), open);
}

/// A world with a scene just opened at the clock, whose first moment is due now.
fn scene_due_now(seed: u64) -> Engine<MemStore> {
    let mut e = bare(seed, 4);
    e.run_until_decision(Span::hours(1)).unwrap();
    e.open_scene(spec_at(&e, e.now())).unwrap();
    e
}

/// Up to format 9 the refusal counts of a scene were keyed by the hearer alone (DECISIONS.md 41). The
/// manifest stamp does not hold the snapshot format, so the number inside the snapshot refuses such
/// a save: another version (ARCHITECTURE.md 10.2, exit 3 of the CLI), not damage.
#[test]
fn a_save_with_the_old_refusal_counts_is_a_version_mismatch() {
    let mut e = scene_due_now(85);
    let who = ActorId::Person(e.info().head.unwrap());
    e.close().unwrap();
    let fp = fingerprint_of(&e);
    let store = e.into_store();
    // The rewriting itself breaks nothing: the same snapshot under a new mark opens.
    let same = Engine::open(rewrite_snapshot(store.clone(), |_| {}), None).unwrap();
    assert_eq!(fingerprint_of(&same), fp);
    let old_counts = |v: &mut serde_json::Value| {
        let refusals = &mut v["scenes"][0]["scene"]["society"]["refusals"];
        assert!(
            refusals.is_array(),
            "no open scene in the snapshot: {refusals}"
        );
        *refusals = serde_json::json!([[who, 2]]);
    };
    // Under this build's format number the old counts are damage: they do not parse.
    match Engine::open(rewrite_snapshot(store.clone(), old_counts), None) {
        Err(LoadError::Snapshot(_)) => {}
        other => panic!("expected a snapshot error, got {:?}", other.map(|_| ())),
    }
    let refused = |store: MemStore| match Engine::open(store, None) {
        Err(LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, "snapshot format 9");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
    };
    // A format-9 save that still parses must not go on under another society.
    refused(rewrite_snapshot(store.clone(), |v| v["format"] = 9.into()));
    // One with the old counts does not parse as today's scene: the error still names the format.
    refused(rewrite_snapshot(store, |v| {
        v["format"] = 9.into();
        old_counts(v);
    }));
}

/// Rollback checks the format of the save point as open checks that of the current snapshot, and
/// before the world or the record is touched.
#[test]
fn a_save_point_of_another_snapshot_format_is_not_restored() {
    let mut e = bare(86, 4);
    e.run_until_decision(Span::hours(2)).unwrap();
    e.close().unwrap();
    let mut r = Record::open(e.into_store()).unwrap();
    let good = r
        .load_snapshot()
        .unwrap()
        .expect("a closed world has a snapshot");
    let mut v: serde_json::Value = serde_json::from_slice(&good).unwrap();
    v["format"] = 4.into();
    let old = we_core::canon::value_bytes(&v).unwrap();
    // A save point of the old format, then the current snapshot of this build.
    r.commit(Some(SnapshotWrite {
        bytes: old,
        keep: true,
    }))
    .unwrap();
    r.commit(Some(SnapshotWrite {
        bytes: good,
        keep: false,
    }))
    .unwrap();
    let mut e = Engine::open(r.into_store(), None).unwrap();
    let points = e.save_points().unwrap();
    assert_eq!(points.len(), 1, "{points:?}");
    e.run_until_decision(Span::hours(1)).unwrap();
    let (fp, now, head) = (fingerprint_of(&e), e.now(), e.head());
    match e.rollback(points[0]) {
        Err(RollbackError::VersionMismatch { save, engine }) => {
            assert_eq!(save, "snapshot format 4");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {other:?}"),
    }
    assert_eq!(
        (fingerprint_of(&e), e.now(), e.head()),
        (fp, now, head),
        "a refused rollback changes nothing"
    );
}

#[test]
fn a_run_that_does_not_move_the_clock_at_the_last_instant_is_replayed() {
    let mut e = scene_due_now(81);
    let (t, fp0) = (e.now(), e.fingerprint().unwrap());
    // The due moment runs; the clock stays.
    e.step(Span::ZERO).unwrap();
    assert_eq!(e.now(), t);
    assert_ne!(
        e.fingerprint().unwrap(),
        fp0,
        "the zero-time run changed nothing"
    );
    let fp = e.fingerprint().unwrap();
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((again.fingerprint().unwrap(), again.now()), (fp, t));
}

#[test]
fn a_run_that_does_not_move_the_clock_is_replayed_before_the_next_input() {
    let mut e = scene_due_now(82);
    let t = e.now();
    e.run_until_decision(Span::ZERO).unwrap();
    assert_eq!(e.now(), t);
    // An input of the same instant after the run: replayed after the run, not before it.
    let home = e.info().home_site;
    e.watch(home, true).unwrap();
    e.step(Span::ZERO).unwrap();
    let fp = e.fingerprint().unwrap();
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((again.fingerprint().unwrap(), again.now()), (fp, t));
}

#[test]
fn a_logged_run_that_the_replay_cannot_finish_fails_the_open() {
    let mut e = bare(83, 4);
    e.run_until_decision(Span::hours(1)).unwrap();
    let at = e.now();
    let seq = e.record().head().seq.0 + 1;
    // A run logged as ending before the instant the world is already at.
    let back = WorldEvent::Advanced {
        to: we_core::time::Instant::at_minute(at.minute().0 - 30),
    };
    let store = append(
        e.into_store(),
        vec![Event::new(at, Scope::World, &back).unwrap()],
    );
    let m = replay_error(Engine::open(store, None));
    assert!(m.starts_with(&format!("row {seq}: run to")), "{m}");
}

/// The bare configuration with another daily rule (no genesis-defining key).
fn bloodless_cfg() -> EngineConfig {
    let mut cfg = EngineConfig::bare();
    assert!(
        cfg.sim.war_loss_per_day > 0.0,
        "a war of the bare configuration kills"
    );
    cfg.sim.war_loss_per_day = 0.0;
    cfg
}

/// Drops `e` without `close` and opens its store with the stored configuration: the world must be
/// the one that was left, so the rows after the change of configuration are replayed under it.
fn assert_reopens_under_its_own_config(e: Engine<MemStore>, want: &EngineConfig) {
    assert_eq!(e.config(), want);
    let (fp, now) = (fingerprint_of(&e), e.now());
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(again.config(), want);
    assert_eq!((fingerprint_of(&again), again.now()), (fp, now));
}

#[test]
fn a_changed_config_is_stored_when_the_save_is_opened_with_it() {
    let mut e = bare(85, 4);
    e.close().unwrap();
    let cfg = bloodless_cfg();
    let mut e = Engine::open(e.into_store(), Some(cfg.clone())).unwrap();
    e.advance(Span::hours(72)).unwrap();
    assert_reopens_under_its_own_config(e, &cfg);
}

#[test]
fn a_rollback_to_a_save_point_of_another_config_stores_the_config_of_the_engine() {
    let mut e = bare(86, 4);
    let sp = e.save_point().unwrap();
    e.close().unwrap();
    let cfg = bloodless_cfg();
    let mut e = Engine::open(e.into_store(), Some(cfg.clone())).unwrap();
    e.rollback(sp).unwrap();
    e.advance(Span::hours(72)).unwrap();
    assert_reopens_under_its_own_config(e, &cfg);
}

/// DECISIONS.md 70: a save cannot be opened with law numbers that this build does not read, neither its own nor
/// those of an override.
#[test]
fn a_save_with_other_laws_is_refused_at_open() {
    let mut e = bare(87, 4);
    e.close().unwrap();
    let store = e.into_store();
    let refused = |store: MemStore, over: Option<EngineConfig>| {
        Engine::open(store, over).map(|_| ()).unwrap_err()
    };

    let own = rewrite_snapshot(store.clone(), |v| {
        v["cfg"]["world_laws"] = serde_json::json!({"numbers": {"point_load": 1.2}})
    });
    match refused(own, None) {
        LoadError::Genesis(GenesisError::Config(m)) => assert_eq!(
            m,
            "world_laws.numbers.point_load: not read by this build yet"
        ),
        other => panic!("expected a refused configuration, got {other:?}"),
    }

    let mut over = EngineConfig::bare();
    over.world_laws
        .numbers
        .insert(we_contracts::laws::Num::PointLoad, 1.2);
    match refused(store, Some(over)) {
        LoadError::WorldKeys(m) => assert_eq!(m, "world_laws"),
        other => panic!("expected a refused override, got {other:?}"),
    }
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
    fn rows(
        &self,
        from: EventSeq,
        to: EventSeq,
    ) -> Result<Vec<we_core::record::Row>, we_core::record::StoreError> {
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
    fn put_checkpoint(
        &mut self,
        seq: EventSeq,
        bytes: &[u8],
    ) -> Result<(), we_core::record::StoreError> {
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
    e.run_until_decision(Span::hours(30)).unwrap();
    e.close().unwrap();
    let (fp, now) = (fingerprint_of(&e), e.now());
    let store = Counting {
        inner: e.into_store(),
        read: std::cell::Cell::new(0),
    };
    let head = we_core::record::EventStore::head(&store).seq.0;
    assert!(
        head > 100,
        "the log is too short to tell one read from two: {head} rows"
    );
    let again = Engine::open(store, None).unwrap();
    assert_eq!((fingerprint_of(&again), again.now()), (fp, now));
    let read = again.record().store().read.get();
    // Record::open indexes the log once (and reads the anchor row); nothing after the mark.
    assert!(
        read <= head + 1,
        "opening a closed world of {head} rows read {read} rows"
    );
}

#[test]
fn a_planet_record_that_does_not_decode_is_drift_naming_the_row() {
    // A malformed planet record used to be skipped like any other row ("no planet record").
    use we_core::record::RowBody;
    let mut e = Engine::genesis(
        we_core::id::WorldSeed(1),
        &spec(3),
        full_cfg(),
        MemStore::new(),
    )
    .unwrap();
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
        Err(LoadError::Drift(m)) => {
            assert!(m.contains(&format!("planet record row {}", seq.0)), "{m}")
        }
        other => panic!("expected drift, got {:?}", other.map(|_| ())),
    }
}
