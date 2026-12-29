//! Scenes, pass 4: addressed speech and NPC answers, pending items, free acts inside a scene,
//! the per-viewer outcomes of the moment log, signs and the near/far split of the observation.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use std::collections::BTreeMap;
use we_contracts::control::{Choice, EntityRef, Frame, Intent, Speech, SpeechContent, SpeechTo};
use we_contracts::keys::{SceneKey, SideId, VerbKey};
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
        .bound_for(ActorId::Person(cast[0]))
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
        content: None,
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

/// What came of a request to somebody ten metres away in the street: how far he is after the moment he acts in, and
/// the act and the words of his answer. `sides`: the two stand on different sides.
fn asked(content: Option<SpeechContent>, sides: bool) -> (f64, SpeechAct, String) {
    let mut e = bare(71, 4);
    e.run_until_decision(Span::hours(11)).unwrap();
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let home = e.god().person(p[0]).unwrap().core.site;
    let mut cast = vec![
        lead(p[0], Xy::new(2.0, 5.0)),
        lead(p[1], Xy::new(12.0, 5.0)),
    ];
    if sides {
        cast[0].side = Some(SideId(1));
        cast[1].side = Some(SideId(2));
    }
    let spec = SceneSpec {
        key: SceneKey::new("t.come").unwrap(),
        kind: SceneKind::Daily,
        place: e.god().places(home).unwrap().street,
        start: e.now(),
        step: Span::minutes(1),
        cast,
        ends: vec![],
        max_moments: 6,
        beats: vec![],
    };
    let id = e.open_scene(spec).unwrap();
    let apart = |e: &Engine<MemStore>| {
        let actors = &e.god().scene(id).expect("the scene is open").scene.actors;
        let at = |q: PersonId| {
            actors[&ActorId::Person(q)]
                .pos
                .expect("a place in the arena")
        };
        at(p[0]).dist(at(p[1]))
    };
    assert!(
        (apart(&e) - 10.0).abs() < 0.5,
        "seated {} m apart",
        apart(&e)
    );
    assert_eq!(
        e.run_until_decision(Span::minutes(5)).unwrap().stopped,
        StopReason::NeedDecision
    );
    let obs = e.observe(c).unwrap();
    let him = obs
        .seen
        .iter()
        .find(|s| s.kind == EntityKind::Person)
        .map(|s| s.who)
        .expect("the other is seen");
    let mut request = say(SpeechAct::Request, "Come here.", Some(him));
    if let Some(s) = request.speech.as_mut() {
        s.volume = Volume::Loud;
        s.content = content;
    }
    let issues = e.submit(c, request).unwrap();
    assert!(issues.is_empty(), "{issues:?}");
    for _ in 0..3 {
        e.run_until_decision(Span::minutes(5)).unwrap();
        let obs = e.observe(c).unwrap();
        let said = obs.heard.iter().find(|h| h.to_me && h.from == Some(him));
        if let Some((act, text)) = said.and_then(|h| Some((h.act?, h.text.as_ref()?.0.clone()))) {
            return (apart(&e), act, text);
        }
        e.submit(c, Intent::wait()).unwrap();
    }
    panic!("he never answered");
}

/// Words that ask for an act are carried out by who hears them: he walks up and says so. From the other side he does
/// not. Words that name no act are asked about.
#[test]
fn come_here_brings_him_and_words_without_an_act_are_asked_about() {
    let come = || SpeechContent::Ask {
        verb: VerbKey::new("approach").unwrap(),
        target: Some(EntityRef::Me),
    };
    let (apart, act, text) = asked(Some(come()), false);
    assert_eq!((act, text.as_str()), (SpeechAct::Agreement, "Very well."));
    // The near distance of w2 3.6: twelve feet.
    assert!(apart <= 3.66, "he stands {apart} m away");

    let (apart, act, text) = asked(Some(come()), true);
    assert_eq!((act, text.as_str()), (SpeechAct::Refusal, "No."));
    assert!(
        apart > 3.66,
        "he does not come over for the other side: {apart} m"
    );

    let (_, act, text) = asked(None, false);
    assert_eq!((act, text.as_str()), (SpeechAct::Question, "What is it?"));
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
        topic: None,
        due_days: None,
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
