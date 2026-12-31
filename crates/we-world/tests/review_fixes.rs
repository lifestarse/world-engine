//! Regression tests of the review pass: day-plan scenes replay, decisions of other scenes
//! survive a close, repeated NPC lines, NPC-policy speech, text-less speech, the menu floor,
//! failed journal commits (requests/_external-review.md B3) and the act registry built once per
//! engine.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_contracts::control::{EntityRef, Intent, Observation, Speech, SpeechTo};
use we_contracts::keys::{ControllerId, SceneKey};
use we_contracts::perception::SpeechText;
use we_contracts::scales::{CastTier, EntityKind, MoveClass, SceneKind, SpeechAct, Volume};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::geo::Xy;
use we_core::id::{ActorId, PersonId, SceneId, WorldSeed};
use we_core::record::{MemStore, Shared};
use we_core::time::Span;
use we_world::{
    AttachError, BodyFilter, ControlError, ControlMode, Engine, EngineConfig, EngineError,
    NpcPolicy, RollbackError, StopReason, WorldEvent,
};

fn lead(p: PersonId, at: Xy) -> CastRole {
    CastRole {
        actor: ActorId::Person(p),
        tier: CastTier::Lead,
        side: None,
        group: None,
        at_m: Some(at),
        face_deg: None,
    }
}

fn people(e: &Engine<MemStore>) -> Vec<PersonId> {
    e.candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .collect()
}

/// Opens a talk where `cast[0]` is, the members in a row 1 m apart: at an outdoor workplace the seating rule puts strangers
/// too far apart to understand each other (w3 3.3).
fn open_talk(e: &mut Engine<MemStore>, key: &str, cast: &[PersonId], max: u32) -> SceneId {
    let place = e
        .god()
        .state()
        .whereabouts
        .bound_for(ActorId::Person(cast[0]))
        .unwrap();
    e.open_scene(SceneSpec {
        key: SceneKey::new(key).unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.now(),
        step: Span::seconds(30),
        cast: cast
            .iter()
            .enumerate()
            .map(|(i, p)| lead(*p, Xy::new(2.0 + i as f64, 2.0)))
            .collect(),
        ends: vec![],
        max_moments: max,
        beats: vec![],
    })
    .unwrap()
}

fn speech(act: SpeechAct, text: Option<&str>, to: Option<EntityRef>) -> Intent {
    let mut i = Intent::wait();
    i.speech = Some(Speech {
        act,
        text: text.map(|t| SpeechText(t.into())),
        volume: Volume::Normal,
        to: to.map(SpeechTo::One),
        lang: None,
        about: None,
        content: None,
    });
    i
}

fn utterances_of(e: &Engine<MemStore>, scene: SceneId, who: PersonId) -> usize {
    e.god()
        .events_of::<WorldEvent>()
        .unwrap()
        .iter()
        .filter(|w| {
            matches!(w, WorldEvent::Utterance { scene: s, speaker, .. }
                if *s == scene && *speaker == ActorId::Person(who))
        })
        .count()
}

/// The first moment of a talk of two, seen by one of them under a menu of at least `can_min` and at most `can_max` rows.
fn talk_menu(can_min: usize, can_max: usize) -> (Engine<MemStore>, ControllerId, Observation) {
    let mut cfg = EngineConfig::bare();
    (cfg.scene.can_min, cfg.scene.can_max) = (can_min, can_max);
    let mut e = Engine::genesis(WorldSeed(71), &spec(4), cfg, MemStore::new()).unwrap();
    e.run_until_decision(Span::hours(11)).unwrap();
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    open_talk(&mut e, "t.menu", &[p[0], p[1]], 6);
    assert_eq!(
        e.run_until_decision(Span::minutes(5)).unwrap().stopped,
        StopReason::NeedDecision
    );
    let obs = e.observe(c).unwrap();
    assert_eq!(obs.menu.last().map(|m| m.verb.as_str()), Some("wait"));
    (e, c, obs)
}

#[test]
fn a_two_person_talk_menu_has_at_least_can_min_rows() {
    // People carry things they can draw, so the menu is longer than the default floor: the floor is raised to the cap.
    let most = we_contracts::scene::CAN_MAX;
    let (e, _, obs) = talk_menu(most, most);
    assert!(obs.menu.len() >= e.config().scene.can_min, "{:?}", obs.menu);
    assert!(obs.menu.len() <= most, "{:?}", obs.menu);
    // What they wear and could take off fills that menu, so nothing pads it. A floor above all their rows is padded.
    let (mut e, c, obs) = talk_menu(8 * most, 8 * most);
    // A padding row is a safe verb and leaves the moment idle.
    let pad = obs
        .menu
        .iter()
        .find(|m| matches!(m.verb.as_str(), "look_around" | "listen" | "be_silent"));
    assert!(pad.is_some(), "{:?}", obs.menu);
    e.submit(c, Intent::pick(pad.unwrap().id)).unwrap();
}

#[test]
fn an_npc_answers_every_question_even_with_the_same_line() {
    let mut e = bare(71, 4);
    e.run_until_decision(Span::hours(11)).unwrap();
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let id = open_talk(&mut e, "t.ask", &[p[0], p[1]], 20);
    assert_eq!(
        e.run_until_decision(Span::minutes(5)).unwrap().stopped,
        StopReason::NeedDecision
    );
    let him = e
        .observe(c)
        .unwrap()
        .seen
        .iter()
        .find(|s| s.kind == EntityKind::Person)
        .map(|s| s.who)
        .unwrap();
    for q in [
        "Where is the well",
        "Who owns the mill",
        "When is the market",
    ] {
        e.submit(c, speech(SpeechAct::Question, Some(q), Some(him)))
            .unwrap();
        e.run_until_decision(Span::minutes(5)).unwrap();
        e.submit(c, Intent::wait()).unwrap();
        e.run_until_decision(Span::minutes(5)).unwrap();
    }
    // Three questions, three answers (all "I do not know."): a line said in another moment is
    // not a simultaneous duplicate.
    assert!(
        utterances_of(&e, id, p[1]) >= 3,
        "{}",
        utterances_of(&e, id, p[1])
    );
}

#[test]
fn speech_without_words_is_voiced_by_the_act_line() {
    let mut e = bare(71, 4);
    e.run_until_decision(Span::hours(11)).unwrap();
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let id = open_talk(&mut e, "t.mute", &[p[0], p[1]], 6);
    assert_eq!(
        e.run_until_decision(Span::minutes(5)).unwrap().stopped,
        StopReason::NeedDecision
    );
    e.submit(c, speech(SpeechAct::Greeting, None, None))
        .unwrap();
    e.run_until_decision(Span::minutes(5)).unwrap();
    assert_eq!(utterances_of(&e, id, p[0]), 1);
}

#[test]
fn the_npc_policy_as_a_controller_speaks() {
    let mut e = bare(71, 4);
    e.run_until_decision(Span::hours(11)).unwrap();
    let p = people(&e);
    // A talker who speaks at any urge (this cold, uneasy body would otherwise keep quiet).
    let mut pol = NpcPolicy::new(1.0);
    pol.weights.speak_at = 0.0;
    e.attach(p[0], ControlMode::Scripted(Box::new(pol)))
        .unwrap();
    let id = open_talk(&mut e, "t.policy", &[p[0], p[1]], 6);
    e.run_until_decision(Span::minutes(10)).unwrap();
    assert!(utterances_of(&e, id, p[0]) >= 1);
    // The average talker is the default.
    assert_eq!(NpcPolicy::default().talkative, 0.5);
}

#[test]
fn closing_one_scene_keeps_the_decisions_given_in_another() {
    let mut e = bare(75, 6);
    e.run_until_decision(Span::hours(11)).unwrap();
    let p = people(&e);
    assert!(p.len() >= 4);
    let c0 = e.attach(p[0], ControlMode::External).unwrap();
    let c2 = e.attach(p[2], ControlMode::External).unwrap();
    open_talk(&mut e, "t.a", &[p[0], p[1]], 10);
    let b = open_talk(&mut e, "t.b", &[p[2], p[3]], 10);
    assert_eq!(
        e.run_until_decision(Span::minutes(5)).unwrap().stopped,
        StopReason::NeedDecision
    );
    let w = e.waiting();
    assert!(w.contains(&c0) && w.contains(&c2), "{w:?}");
    e.submit(c2, Intent::wait()).unwrap();
    assert!(!e.waiting().contains(&c2));
    let leave = e
        .observe(c0)
        .unwrap()
        .menu
        .iter()
        .find(|m| m.class == MoveClass::Leave && m.target.is_some())
        .map(|m| m.id)
        .expect("an exit");
    e.submit(c0, Intent::pick(leave)).unwrap();
    // Scene A closed with its lead gone; c2's decision for scene B still stands.
    assert!(e.god().scene(b).is_some());
    assert!(!e.waiting().contains(&c2), "{:?}", e.waiting());
}

#[test]
fn a_day_plan_scene_replays_from_the_log() {
    let mut e = bare(61, 5);
    let who = e.info().head.unwrap();
    e.run_until_decision(Span::hours(9)).unwrap();
    assert!(e.open_planned(who).unwrap().is_some());
    e.run_until_decision(Span::minutes(1)).unwrap();
    let (open, fp) = (e.god().open_scenes(), fingerprint_of(&e));
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(again.god().open_scenes(), open);
    assert_eq!(fingerprint_of(&again), fp);
}

/// A bare world on a memory store the test keeps a handle to (to make its appends fail).
fn shared_world(seed: u64, persons: u32) -> (Engine<Shared<MemStore>>, Shared<MemStore>) {
    let store = Shared::new(MemStore::new());
    let e = Engine::genesis(
        WorldSeed(seed),
        &spec(persons),
        EngineConfig::bare(),
        store.clone(),
    )
    .unwrap();
    (e, store)
}

#[test]
fn a_failed_journal_commit_fails_advance_and_refuses_inputs_until_a_commit_succeeds() {
    let (mut e, store) = shared_world(42, 4);
    e.advance(Span::hours(1)).unwrap();
    let head = e.head();
    store.0.borrow_mut().fail_next_appends(2);
    let err = e.advance(Span::hours(1)).unwrap_err();
    assert!(matches!(err, EngineError::Commit(_)), "{err:?}");
    assert!(e.degraded().is_some());
    assert_eq!(e.head(), head, "nothing of the failed step is durable");
    assert!(e.record().pending() > 0, "its rows are kept for a retry");
    // The next input retries the commit first; the store still fails: the input is refused and
    // changes nothing.
    let (now, fp) = (e.now(), fingerprint_of(&e));
    let who = e.info().head.unwrap();
    let refused = e.attach(who, ControlMode::External);
    assert!(
        matches!(refused, Err(AttachError::Commit(_))),
        "{refused:?}"
    );
    assert_eq!((e.now(), fingerprint_of(&e)), (now, fp));
    assert!(e.degraded().is_some());
    // The store works again: the next input commits the kept rows first, then runs.
    e.advance(Span::hours(1)).unwrap();
    assert!(e.degraded().is_none());
    assert_eq!(e.record().pending(), 0);
    assert!(e.head() > head);
    // Everything is durable: the reopened save is the same world.
    e.close().unwrap();
    let fp = fingerprint_of(&e);
    drop(e);
    let copy = store.0.borrow().clone();
    let again = Engine::open(copy, None).unwrap();
    assert_eq!(fingerprint_of(&again), fp);
}

#[test]
fn a_failed_journal_commit_fails_submit() {
    let (mut e, store) = shared_world(42, 4);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let r = e.run_until_decision(Span::hours(2)).unwrap();
    assert_eq!(r.waiting, vec![c]);
    let head = e.head();
    store.0.borrow_mut().fail_next_appends(2);
    let err = e.submit(c, Intent::wait()).unwrap_err();
    assert!(matches!(err, ControlError::Commit(_)), "{err:?}");
    assert!(e.degraded().is_some());
    assert_eq!(e.head(), head, "the submitted intent is not durable");
    // Refused while degraded (the retry fails too).
    let refused = e.defer(c);
    assert!(
        matches!(refused, Err(ControlError::Commit(_))),
        "{refused:?}"
    );
    // The store works again: the next input commits the kept rows first, then runs.
    e.run_until_decision(Span::hours(1)).unwrap();
    assert!(e.degraded().is_none());
    assert!(e.head() > head);
    let intents = e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .into_iter()
        .filter(|w| matches!(w, WorldEvent::IntentSubmitted { controller, .. } if *controller == c))
        .count();
    assert_eq!(intents, 1);
}

#[test]
fn a_rollback_is_refused_while_a_failed_commit_cannot_be_retried() {
    let (mut e, store) = shared_world(42, 4);
    e.advance(Span::hours(1)).unwrap();
    let sp = e.save_point().unwrap();
    store.0.borrow_mut().fail_next_appends(2);
    assert!(matches!(
        e.advance(Span::hours(1)),
        Err(EngineError::Commit(_))
    ));
    let (now, fp) = (e.now(), fingerprint_of(&e));
    let refused = e.rollback(sp);
    assert!(
        matches!(refused, Err(RollbackError::Commit(_))),
        "{refused:?}"
    );
    assert_eq!(
        (e.now(), fingerprint_of(&e)),
        (now, fp),
        "a refused rollback changes nothing"
    );
    // The store works again: the kept rows are committed first, then the world goes back.
    e.rollback(sp).unwrap();
    assert!(e.degraded().is_none());
    assert_eq!(e.record().pending(), 0);
}

#[test]
fn a_read_only_engine_advances_in_memory_without_a_commit_error() {
    let mut e = bare(42, 4);
    e.close().unwrap();
    let mut ro = Engine::open_read_only(e.into_store(), None).unwrap();
    let t0 = ro.now();
    let r = ro.advance(Span::hours(1)).unwrap();
    assert_eq!(r.now, t0.saturating_add(Span::hours(1)));
    assert!(
        ro.degraded().is_none(),
        "nothing is committed by design: not degraded"
    );
    assert!(ro.close().is_err(), "an explicit commit is still refused");
}

/// The act registry is a cache of the engine (spec-acts ACTS-10): free acts give the same world
/// whether the registry lives through the whole run or is rebuilt by opening the save in between.
#[test]
fn free_acts_give_the_same_world_across_a_reopen() {
    use we_contracts::control::{Choice, Frame};
    let free = |e: &mut Engine<MemStore>, c, i: usize| {
        let obs = e.observe(c).unwrap();
        assert!(obs.classes.len() > 12, "{}", obs.classes.len());
        let class = obs.classes[i % obs.classes.len()].clone();
        e.submit(
            c,
            Intent {
                choice: Choice::Free(Frame {
                    class,
                    roles: Default::default(),
                    amount: None,
                    topic: None,
                    due_days: None,
                }),
                ..Intent::wait()
            },
        )
        .unwrap();
        e.run_until_decision(Span::std_days(1)).unwrap();
    };
    let start = || {
        let mut e = bare(52, 3);
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        (e, c)
    };
    let (mut one, c1) = start();
    for i in 0..6 {
        free(&mut one, c1, i * 7);
    }
    let (mut two, c2) = start();
    for i in 0..3 {
        free(&mut two, c2, i * 7);
    }
    let mut two = Engine::open(two.into_store(), None).unwrap();
    for i in 3..6 {
        free(&mut two, c2, i * 7);
    }
    let acts = |e: &Engine<MemStore>| {
        e.god()
            .events_of::<WorldEvent>()
            .unwrap()
            .iter()
            .filter(|w| matches!(w, WorldEvent::FamilyAct { .. }))
            .count()
    };
    assert_eq!(acts(&one), 6);
    assert_eq!(acts(&two), 6);
    assert_eq!(one.god().state().acts, two.god().state().acts);
    assert_eq!(fingerprint_of(&one), fingerprint_of(&two));
}
