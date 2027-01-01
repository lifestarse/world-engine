//! Controller sessions: attach, observe, submit, wait, defer, autopilot, scripted controllers,
//! and the no-leak guarantee of observations.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_contracts::control::{
    Choice, Controller, Decision, Intent, IntentIssue, MoveId, Observation, ObservationDetail,
    Speech, TickMode,
};
use we_contracts::perception::SpeechText;
use we_contracts::scales::{MoveClass, PlaceKind, SpeechAct, Volume};
use we_core::time::Span;
use we_world::{AttachError, BodyFilter, ControlError, ControlMode, StopReason, WorldEvent};

#[test]
fn candidates_are_living_uncontrolled_bodies() {
    let mut e = bare(41, 5);
    let all = e.candidates(&BodyFilter::default());
    assert_eq!(all.len(), 5);
    assert!(all.windows(2).all(|w| w[0].person < w[1].person));
    assert_eq!(
        e.candidates(&BodyFilter {
            limit: 2,
            ..BodyFilter::default()
        })
        .len(),
        2
    );
    assert!(e
        .candidates(&BodyFilter {
            min_age: Some(5000.0),
            ..BodyFilter::default()
        })
        .is_empty());
    let who = all[1].person;
    let c = e.attach(who, ControlMode::External).unwrap();
    assert_eq!(e.candidates(&BodyFilter::default()).len(), 4);
    assert_eq!(
        e.attach(who, ControlMode::External),
        Err(AttachError::Taken(who, c))
    );
    assert_eq!(
        e.attach(we_core::id::PersonId(1), ControlMode::External),
        Err(AttachError::UnknownPerson(we_core::id::PersonId(1)))
    );
    e.detach(c).unwrap();
    assert_eq!(e.candidates(&BodyFilter::default()).len(), 5);
    assert!(matches!(e.detach(c), Err(ControlError::NotAttached(x)) if x == c));
}

#[test]
fn advance_defers_a_silent_controller_and_runs_to_the_end() {
    let mut e = bare(42, 4);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let t0 = e.now();
    let r = e.advance(Span::hours(6)).unwrap();
    assert_eq!(r.stopped, StopReason::BudgetSpent);
    assert_eq!(e.now(), t0.saturating_add(Span::hours(6)));
    assert!(r.deferred >= 1, "{r:?}");
    let deferred = e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .into_iter()
        .filter(|w| matches!(w, WorldEvent::Deferred { controller, .. } if *controller == c))
        .count();
    assert!(deferred as u64 >= r.deferred);
}

#[test]
fn an_external_controller_stops_the_clock_until_it_decides() {
    let mut e = bare(42, 4);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let t0 = e.now();
    let r = e.run_until_decision(Span::hours(2)).unwrap();
    assert_eq!(r.stopped, StopReason::NeedDecision);
    assert_eq!(r.waiting, vec![c]);
    assert_eq!(e.now(), t0);
    let obs = e.observe(c).unwrap();
    assert_eq!(obs.tick.mode, TickMode::Daily);
    assert!(obs.menu.len() >= 2, "menu: {:?}", obs.menu);
    assert!(obs.menu.len() <= we_contracts::scene::CAN_MAX);
    assert_eq!(obs.menu.last().map(|m| m.verb.as_str()), Some("wait"));
    assert!(obs
        .menu
        .iter()
        .enumerate()
        .all(|(i, m)| m.id == MoveId(i as u16)));
    // Looking twice changes nothing.
    let fp = fingerprint_of(&e);
    assert_eq!(e.observe(c).unwrap(), obs);
    assert_eq!(fingerprint_of(&e), fp);
    // Wait: the person is busy for the default slot and the clock runs again.
    let issues = e.submit(c, Intent::wait()).unwrap();
    assert!(issues.is_empty(), "{issues:?}");
    assert!(e.waiting().is_empty());
    let r = e.run_until_decision(Span::hours(2)).unwrap();
    assert_eq!(r.stopped, StopReason::NeedDecision);
    assert_eq!(e.now(), t0.saturating_add(Span::minutes(30)));
    assert_eq!(e.observe(c).unwrap().tick.n, 1);
    // An intent outside a decision point is stale.
    e.wait(c, Span::hours(1)).unwrap();
    assert_eq!(
        e.submit(c, Intent::wait()).unwrap(),
        vec![IntentIssue::Stale]
    );
}

#[test]
fn menu_moves_run_world_actions_and_go_changes_the_place() {
    let mut e = bare(43, 4);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let obs = e.observe(c).unwrap();
    let here0 = e
        .god()
        .state()
        .whereabouts
        .bound_for(we_core::id::ActorId::Person(who))
        .unwrap();
    let go = obs
        .menu
        .iter()
        .find(|m| m.class == MoveClass::Leave)
        .expect("an exit is offered");
    assert!(go.target.is_some());
    let issues = e.submit(c, Intent::pick(go.id)).unwrap();
    assert!(issues.is_empty(), "{issues:?}");
    let here1 = e
        .god()
        .state()
        .whereabouts
        .bound_for(we_core::id::ActorId::Person(who))
        .unwrap();
    assert_ne!(here0, here1);
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(evs
        .iter()
        .any(|w| matches!(w, WorldEvent::IntentSubmitted { tick: 0, .. })));
    assert!(evs
        .iter()
        .any(|w| matches!(w, WorldEvent::Acted { done: true, .. })));
    // The result is shown at the next decision point.
    e.run_until_decision(Span::hours(3)).unwrap();
    let obs = e.observe(c).unwrap();
    assert_eq!(obs.results.len(), 1);
    assert_eq!(obs.results[0].verb.as_str(), "go");
    // A move that is not on the menu is normalized to a safe choice and reported.
    let issues = e.submit(c, Intent::pick(MoveId(999))).unwrap();
    assert!(issues.contains(&IntentIssue::NoMove), "{issues:?}");
}

#[test]
fn observations_never_leak_ids_or_numbers() {
    let mut e = bare(44, 9);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    for _ in 0..4 {
        let obs = e.observe(c).unwrap();
        assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
        assert!(
            obs.boundary_leaks(ObservationDetail::Coarse).is_empty(),
            "{:?}",
            obs.boundary_leaks(ObservationDetail::Coarse)
        );
        assert!(obs.numeric.is_none());
        // No world id appears anywhere in the serialized observation.
        let text = serde_json::to_string(&obs).unwrap();
        for (pid, _) in e.god().state().people.iter() {
            assert!(
                !text.contains(&pid.0.to_string()),
                "person id in observation"
            );
        }
        let go = obs
            .menu
            .iter()
            .find(|m| m.class == MoveClass::Leave)
            .map(|m| m.id);
        e.submit(c, go.map_or_else(Intent::wait, Intent::pick))
            .unwrap();
        e.run_until_decision(Span::hours(2)).unwrap();
    }
    // Housemates are known by name, strangers are not named.
    let obs = e.observe(c).unwrap();
    for s in &obs.seen {
        match s.who {
            we_contracts::control::EntityRef::Stranger(_) => assert!(s.name.is_none()),
            we_contracts::control::EntityRef::Known(h) => {
                assert_eq!(obs.knowledge.names.get(&h), s.name.as_ref())
            }
            _ => {}
        }
    }
}

#[test]
fn speech_reaches_the_people_at_the_same_place() {
    let mut e = bare(45, 3);
    let ids: Vec<_> = e
        .candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .collect();
    // Two controllers in the same dwelling: put the second next to the first.
    let (a, b) = (ids[0], ids[1]);
    let ca = e.attach(a, ControlMode::External).unwrap();
    let cb = e.attach(b, ControlMode::External).unwrap();
    let place = |e: &we_world::Engine<we_core::record::MemStore>, p| {
        e.god()
            .state()
            .whereabouts
            .bound_for(we_core::id::ActorId::Person(p))
            .unwrap()
    };
    if place(&e, a) != place(&e, b) {
        // Each walks out of his house and then to the market.
        let market = |e: &we_world::Engine<_>, c| {
            let map = e.map(c).unwrap();
            let on = |p: &we_world::observe::map::MapPlace| p.kind == Some(PlaceKind::Market);
            map.places.iter().find(|p| on(p)).unwrap().place
        };
        for to_market in [false, true] {
            for c in [ca, cb] {
                let obs = e.observe(c).unwrap();
                let to = market(&e, c);
                let row = |m: &&we_contracts::control::MenuItem| {
                    m.class == MoveClass::Leave && (!to_market || (to.is_some() && m.target == to))
                };
                let go = obs.menu.iter().find(row).unwrap().id;
                e.submit(c, Intent::pick(go)).unwrap();
            }
            for _ in 0..60 {
                if e.waiting().len() == 2 {
                    break;
                }
                e.run_until_decision(Span::hours(1)).unwrap();
            }
        }
    }
    assert_eq!(place(&e, a), place(&e, b));
    let mut say = Intent::wait();
    say.speech = Some(Speech {
        act: SpeechAct::Greeting,
        text: Some(SpeechText("good day".into())),
        volume: Volume::Normal,
        to: None,
        lang: None,
        about: None,
        content: None,
    });
    let issues = e.submit(ca, say).unwrap();
    assert!(!issues.contains(&IntentIssue::IdText));
    let obs = e.observe(cb).unwrap();
    assert!(
        obs.heard
            .iter()
            .any(|h| h.text.as_ref().is_some_and(|t| t.0 == "good day")),
        "{:?}",
        obs.heard
    );
    assert!(e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .iter()
        .any(|w| matches!(w, WorldEvent::Said { listeners, .. } if *listeners >= 1)));
}

/// Walks out when it can, else waits; counts its turns.
struct Walker(std::rc::Rc<std::cell::Cell<u32>>);
impl Controller for Walker {
    fn decide(&mut self, obs: &Observation) -> Decision {
        self.0.set(self.0.get() + 1);
        match self.0.get() % 3 {
            0 => Decision::Defer,
            1 => Decision::Wait(Span::minutes(45)),
            _ => Decision::Act(Intent {
                choice: Choice::Move(obs.menu[0].id),
                ..Intent::wait()
            }),
        }
    }
}

#[test]
fn a_scripted_controller_never_blocks_and_is_deterministic() {
    let run = || {
        let mut e = bare(46, 4);
        let who = e.info().head.unwrap();
        let turns = std::rc::Rc::new(std::cell::Cell::new(0));
        e.attach(who, ControlMode::Scripted(Box::new(Walker(turns.clone()))))
            .unwrap();
        let r = e.run_until_decision(Span::hours(12)).unwrap();
        assert_eq!(r.stopped, StopReason::BudgetSpent);
        assert!(e.waiting().is_empty());
        assert!(turns.get() >= 3, "turns {}", turns.get());
        let evs = e.god().events_of::<WorldEvent>().unwrap();
        assert!(evs.iter().any(|w| matches!(w, WorldEvent::Deferred { .. })));
        assert!(evs
            .iter()
            .any(|w| matches!(w, WorldEvent::Waited { minutes: 45, .. })));
        assert!(evs
            .iter()
            .any(|w| matches!(w, WorldEvent::IntentSubmitted { .. })));
        (fingerprint_of(&e), turns.get())
    };
    assert_eq!(run(), run());
}

#[test]
fn autopilot_lets_the_npc_policy_drive() {
    let mut e = bare(47, 4);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    e.set_autopilot(c, true).unwrap();
    let r = e.run_until_decision(Span::hours(5)).unwrap();
    assert_eq!(r.stopped, StopReason::BudgetSpent);
    e.set_autopilot(c, false).unwrap();
    let r = e.run_until_decision(Span::std_days(2)).unwrap();
    assert_eq!(r.stopped, StopReason::NeedDecision);
    assert_eq!(r.waiting, vec![c]);
}

#[test]
fn the_npc_policy_answers_needs_and_never_blocks() {
    use we_contracts::scales::{Band4, NeedKey};
    use we_world::NpcPolicy;
    let mut e = bare(48, 5);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let mut obs = e.observe(c).unwrap();
    let policy = NpcPolicy::new(0.5);
    // Content: waiting is the best choice.
    obs.me.needs.clear();
    assert_eq!(policy.choose(&obs).map(|m| m.verb.as_str()), Some("wait"));
    // A need raises the row that answers it above waiting, when such a row is offered.
    for (need, verbs) in [
        (NeedKey::Hunger, ["eat", "cook"]),
        (NeedKey::Thirst, ["drink", "drink"]),
        (NeedKey::Sleep, ["sleep", "rest"]),
    ] {
        let mut o = obs.clone();
        o.me.needs.insert(need, Band4::Severe);
        if o.menu.iter().any(|m| verbs.contains(&m.verb.as_str())) {
            let pick = policy.choose(&o).unwrap();
            assert!(
                verbs.contains(&pick.verb.as_str()),
                "{need:?} -> {}",
                pick.verb.as_str()
            );
        }
    }
    // Equal observations, equal decisions.
    let (mut p1, mut p2) = (NpcPolicy::new(0.5), NpcPolicy::new(0.5));
    assert_eq!(
        format!("{:?}", p1.decide(&obs)),
        format!("{:?}", p2.decide(&obs))
    );
    e.detach(c).unwrap();
    // As a scripted controller it drives a person through a morning without stopping the clock.
    let run = |seed| {
        let mut e = bare(seed, 5);
        let who = e.info().head.unwrap();
        e.attach(who, ControlMode::Scripted(Box::new(NpcPolicy::new(0.7))))
            .unwrap();
        let r = e.run_until_decision(Span::hours(6)).unwrap();
        assert_eq!(r.stopped, StopReason::BudgetSpent);
        fingerprint_of(&e)
    };
    assert_eq!(run(49), run(49));
}

#[test]
fn a_free_act_goes_through_the_family_dispatcher() {
    use we_contracts::control::Frame;
    let mut e = bare(50, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let obs = e.observe(c).unwrap();
    assert!(
        obs.classes.len() > 12,
        "free act classes are offered: {}",
        obs.classes.len()
    );
    assert!(obs.id_leaks().is_empty());
    let class = obs.classes[0].clone();
    let intent = Intent {
        choice: Choice::Free(Frame {
            class: class.clone(),
            roles: Default::default(),
            amount: None,
            topic: None,
            due_days: None,
        }),
        ..Intent::wait()
    };
    let issues = e.submit(c, intent).unwrap();
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    let act = evs.iter().find_map(|w| match w {
        WorldEvent::FamilyAct {
            class: k,
            family,
            done,
            ..
        } => Some((k.clone(), family.clone(), *done)),
        _ => None,
    });
    let (k, family, _done) = act.unwrap_or_else(|| panic!("no family act; issues {issues:?}"));
    assert_eq!(k, class.as_str());
    assert!(!family.is_empty());
    // The person is busy afterwards and the outcome is shown at the next decision point.
    assert!(e.waiting().is_empty());
    e.run_until_decision(Span::std_days(1)).unwrap();
    let obs = e.observe(c).unwrap();
    assert_eq!(obs.results.len(), 1);
    assert_eq!(obs.results[0].verb.as_str(), class.as_str());
}
