//! Long acts in a scene (s11 3.10, 8.6; w3 3.12 step 4): an act longer than the scene step runs
//! as a process of the acts store, advances every moment, finishes or is broken off, and the acts
//! store stays bounded across world days (s11 8.9).
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_contracts::control::{Choice, EntityRef, Frame, Intent};
use we_contracts::keys::{ClassId, ControllerId, SceneKey};
use we_contracts::scales::{CastTier, Role, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::id::{ActorId, PersonId, SceneId};
use we_core::record::MemStore;
use we_core::time::Span;
use we_world::{BodyFilter, ControlMode, Engine, StopReason, WorldEvent};

fn role(p: PersonId) -> CastRole {
    CastRole {
        actor: ActorId::Person(p),
        tier: CastTier::Lead,
        side: None,
        group: None,
        at_m: None,
        face_deg: None,
    }
}

/// A two-person daily scene with one external controller, open and waiting for his first move.
fn scene(seed: u64, max: u32) -> (Engine<MemStore>, ControllerId, PersonId, SceneId) {
    let mut e = bare(seed, 4);
    let p: Vec<PersonId> = e
        .candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .collect();
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let place = e
        .god()
        .state()
        .whereabouts
        .bound_for(ActorId::Person(p[0]))
        .unwrap();
    let spec = SceneSpec {
        key: SceneKey::new("t.long_act").unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.now(),
        step: Span::seconds(60),
        cast: vec![role(p[0]), role(p[1])],
        ends: vec![],
        max_moments: max,
        beats: vec![],
    };
    let id = e.open_scene(spec).unwrap();
    assert_eq!(
        e.run_until_decision(Span::minutes(5)).unwrap().waiting,
        vec![c]
    );
    (e, c, p[0], id)
}

/// Sweep oneself down: remove_substance (30 s) at work 3 = 90 work-seconds, longer than the
/// 60 s step, with no precondition beyond hands and reach.
fn sweep() -> Intent {
    Intent {
        choice: Choice::Free(Frame {
            class: ClassId::new("sweep").unwrap(),
            roles: [(Role::Patient, EntityRef::Me)].into_iter().collect(),
            amount: None,
            topic: None,
            due_days: None,
        }),
        ..Intent::wait()
    }
}

fn going(e: &Engine<MemStore>, p: PersonId) -> usize {
    e.god()
        .state()
        .acts
        .procs_of(None, Some(ActorId::Person(p)), true)
        .len()
}

fn long_act_ends(e: &Engine<MemStore>, p: PersonId) -> Vec<String> {
    e.god()
        .events_of::<WorldEvent>()
        .unwrap()
        .iter()
        .filter_map(|w| match w {
            WorldEvent::LongAct { actor, end, .. } if *actor == ActorId::Person(p) => {
                Some(end.clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_long_act_in_a_scene_advances_each_moment_and_finishes() {
    let (mut e, c, p, id) = scene(63, 10);
    e.submit(c, sweep()).unwrap();
    assert_eq!(
        going(&e, p),
        1,
        "a 90 s act in a 60 s step runs on as a process"
    );
    assert!(long_act_ends(&e, p).is_empty());
    let mut moments = 1;
    while going(&e, p) > 0 {
        assert!(moments < 8, "the long act never finished");
        e.run_until_decision(Span::minutes(5)).unwrap();
        e.submit(
            c,
            Intent {
                choice: Choice::Continue,
                ..Intent::wait()
            },
        )
        .unwrap();
        moments += 1;
    }
    assert!(moments >= 2);
    assert_eq!(long_act_ends(&e, p), vec!["done".to_string()]);
    let acts = &e.god().state().acts;
    // The finished process is swept; its log row carries the effects committed at its end.
    assert!(acts.processes.is_empty(), "{:?}", acts.processes.keys());
    let row = acts
        .log
        .iter()
        .rev()
        .find(|r| r.actor == ActorId::Person(p) && r.process.is_some())
        .expect("the long act's log row");
    assert!(
        !row.effects.is_empty(),
        "the deferred effects were committed"
    );
    assert!(e.god().scene(id).is_some());
}

#[test]
fn choosing_something_else_breaks_off_a_long_act() {
    let (mut e, c, p, _) = scene(63, 10);
    e.submit(c, sweep()).unwrap();
    assert_eq!(going(&e, p), 1);
    e.run_until_decision(Span::minutes(5)).unwrap();
    e.submit(c, Intent::wait()).unwrap();
    assert_eq!(going(&e, p), 0);
    assert_eq!(long_act_ends(&e, p), vec!["stopped".to_string()]);
    assert!(e.god().state().acts.processes.is_empty());
}

#[test]
fn a_long_act_ends_with_its_scene_and_the_day_closes_the_acts_log() {
    // One moment only: the scene closes while the act is still going.
    let (mut e, c, p, id) = scene(63, 1);
    e.submit(c, sweep()).unwrap();
    e.detach(c).unwrap();
    e.run_until_decision(Span::minutes(5)).unwrap();
    assert!(e.god().scene(id).is_none(), "the scene closed");
    assert_eq!(
        going(&e, p),
        0,
        "no clock advances a long act outside its scene"
    );
    assert_eq!(long_act_ends(&e, p), vec!["stopped".to_string()]);
    assert!(!e.god().state().acts.log.is_empty());
    let r = e.run_until_decision(Span::std_days(1)).unwrap();
    assert_eq!(r.stopped, StopReason::BudgetSpent);
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(
        evs.iter()
            .any(|w| matches!(w, WorldEvent::ActsDay { acts, .. } if *acts > 0)),
        "the day's acts are summed at the day boundary"
    );
    assert!(
        e.god().state().acts.log.is_empty(),
        "the day boundary takes the closed day's rows out of the acts log"
    );
}

#[test]
fn leaving_by_an_exit_breaks_off_a_long_act() {
    let (mut e, c, p, _) = scene(63, 10);
    e.submit(c, sweep()).unwrap();
    assert_eq!(going(&e, p), 1);
    e.run_until_decision(Span::minutes(5)).unwrap();
    let leave = e
        .observe(c)
        .unwrap()
        .menu
        .iter()
        .find(|m| m.class == we_contracts::scales::MoveClass::Leave && m.target.is_some())
        .expect("an exit")
        .id;
    e.submit(c, Intent::pick(leave)).unwrap();
    assert!(
        e.god().person(p).is_some_and(|x| x.scene_held.is_none()),
        "he left"
    );
    assert_eq!(going(&e, p), 0, "no long act runs on behind a leaver");
    assert_eq!(long_act_ends(&e, p), vec!["stopped".to_string()]);
    assert!(e.god().state().acts.processes.is_empty());
}
