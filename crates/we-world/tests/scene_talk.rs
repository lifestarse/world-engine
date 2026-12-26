//! Scenes, pass 4: addressed speech and NPC answers, pending items, free acts inside a scene,
//! the per-viewer outcomes of the moment log, signs and the near/far split of the observation.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use std::collections::BTreeMap;
use we_contracts::control::{Choice, EntityRef, Frame, Intent, Speech, SpeechTo};
use we_contracts::keys::SceneKey;
use we_contracts::perception::SpeechText;
use we_contracts::scales::{CastTier, EntityKind, PendingKind, SceneKind, SpeechAct, Volume};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::geo::Xy;
use we_core::id::{ActorId, PersonId, SceneId};
use we_core::record::MemStore;
use we_core::time::Span;
use we_world::{BodyFilter, ControlMode, Engine, StopReason, WorldEvent};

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

/// Opens a talk where `cast[0]` is, the members in a row 1 m apart. That place may be an outdoor
/// workplace, where the seating rule puts strangers as far apart as they still see each other
/// (w3 3.3): too far to understand a question said at normal volume.
fn open_talk(e: &mut Engine<MemStore>, cast: &[PersonId], max: u32) -> SceneId {
    let place = e
        .god()
        .state()
        .whereabouts
        .place_of(ActorId::Person(cast[0]))
        .unwrap();
    let spec = SceneSpec {
        key: SceneKey::new("t.talk4").unwrap(),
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
    };
    e.open_scene(spec).unwrap()
}

fn say(act: SpeechAct, text: &str, to: Option<EntityRef>) -> Intent {
    let mut i = Intent::wait();
    i.speech = Some(Speech {
        act,
        text: Some(SpeechText(text.into())),
        volume: Volume::Normal,
        to: to.map(SpeechTo::One),
        lang: None,
        about: None,
    });
    i
}

#[test]
fn an_npc_answers_a_question_addressed_to_him() {
    let mut e = bare(71, 4);
    e.run_until_decision(Span::hours(11)).unwrap();
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let id = open_talk(&mut e, &[p[0], p[1]], 12);
    assert_eq!(
        e.run_until_decision(Span::minutes(10)).unwrap().stopped,
        StopReason::NeedDecision
    );
    let obs = e.observe(c).unwrap();
    let him = obs
        .seen
        .iter()
        .find(|s| s.kind == EntityKind::Person)
        .map(|s| s.who)
        .unwrap_or_else(|| {
            panic!(
                "the other is seen: {:?} {:?} {:?}",
                obs.seen, obs.place.light, obs.time
            )
        });
    e.submit(c, say(SpeechAct::Question, "Where is the well", Some(him)))
        .unwrap();
    // Within the next two moments the NPC answers, to the asker.
    let mut answered = false;
    for _ in 0..2 {
        e.run_until_decision(Span::minutes(10)).unwrap();
        let obs = e.observe(c).unwrap();
        answered |= obs
            .heard
            .iter()
            .any(|h| h.act == Some(SpeechAct::Answer) && h.to_me && h.from == Some(him));
        if answered {
            break;
        }
        e.submit(c, Intent::wait()).unwrap();
    }
    assert!(answered, "the NPC answered");
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(evs.iter().any(|w| matches!(w,
        WorldEvent::Utterance { scene, speaker, .. } if *scene == id && *speaker == ActorId::Person(p[1]))));
}

#[test]
fn a_question_to_a_controller_is_pending_for_him() {
    let mut e = bare(72, 4);
    e.run_until_decision(Span::hours(11)).unwrap();
    let p = people(&e);
    let c0 = e.attach(p[0], ControlMode::External).unwrap();
    let c1 = e.attach(p[1], ControlMode::External).unwrap();
    open_talk(&mut e, &[p[0], p[1]], 12);
    e.run_until_decision(Span::minutes(10)).unwrap();
    let obs0 = e.observe(c0).unwrap();
    let him = obs0
        .seen
        .iter()
        .find(|s| s.kind == EntityKind::Person)
        .map(|s| s.who)
        .unwrap();
    e.submit(c0, say(SpeechAct::Question, "Are you well", Some(him)))
        .unwrap();
    e.submit(c1, Intent::wait()).unwrap();
    e.run_until_decision(Span::minutes(10)).unwrap();
    let obs1 = e.observe(c1).unwrap();
    assert!(
        obs1.pending
            .iter()
            .any(|x| x.kind == PendingKind::Question && x.text.is_some()),
        "{:?}",
        obs1.pending
    );
    assert!(obs1.id_leaks().is_empty());
    // The asker has nothing pending.
    assert!(e.observe(c0).unwrap().pending.is_empty());
}

#[test]
fn a_free_act_runs_inside_a_scene_and_the_log_has_per_viewer_outcomes() {
    let mut e = bare(73, 4);
    e.run_until_decision(Span::hours(11)).unwrap();
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let id = open_talk(&mut e, &[p[0], p[1]], 12);
    e.run_until_decision(Span::minutes(10)).unwrap();
    let obs = e.observe(c).unwrap();
    assert!(
        !obs.classes.is_empty(),
        "free classes are offered in a scene"
    );
    // Signs and the near/far split.
    for s in obs.seen.iter().filter(|s| s.kind == EntityKind::Person) {
        assert!(
            !s.signs.is_empty(),
            "a seen body shows at least its posture"
        );
        assert!(obs.place.near.contains(&s.who) || obs.place.far.contains(&s.who));
    }
    let frame = Frame {
        class: obs.classes[0].clone(),
        roles: BTreeMap::new(),
        amount: None,
    };
    let mut i = Intent::wait();
    i.choice = Choice::Free(frame);
    e.submit(c, i).unwrap();
    e.run_until_decision(Span::minutes(10)).unwrap();
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(
        evs.iter().any(
            |w| matches!(w, WorldEvent::FamilyAct { actor, .. } if *actor == ActorId::Person(p[0]))
        ),
        "the free act went through the dispatcher"
    );
    let obs = e.observe(c).unwrap();
    assert_eq!(obs.results.len(), 1);
    let run = e.god().scene(id).unwrap();
    let m0 = run
        .log
        .iter()
        .rev()
        .find(|m| !m.outcomes.is_empty())
        .expect("a logged moment with an outcome");
    let seen = m0.seen_outcomes.as_ref().expect("per-viewer outcomes");
    let mine = seen.get(&ActorId::Person(p[0])).expect("own outcome");
    assert!(!mine.is_empty() && mine.len() <= m0.outcomes.len());
    assert!(m0.intents.iter().any(|i| i.actor == ActorId::Person(p[0])));
}

#[test]
fn scenes_with_npc_speech_stay_deterministic() {
    let run = || {
        let mut e = bare(74, 5);
        let p = people(&e);
        let c = e.attach(p[0], ControlMode::External).unwrap();
        open_talk(&mut e, &[p[0], p[1], p[2]], 8);
        for _ in 0..8 {
            if e.run_until_decision(Span::minutes(5)).unwrap().stopped != StopReason::NeedDecision {
                break;
            }
            let obs = e.observe(c).unwrap();
            let to = obs.seen.first().map(|s| s.who);
            e.submit(c, say(SpeechAct::Greeting, "Good morning", to))
                .unwrap();
        }
        e.run_until_decision(Span::minutes(30)).unwrap();
        fingerprint_of(&e)
    };
    assert_eq!(run(), run());
}
