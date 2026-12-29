//! Tests that logged looks, decisions and deferrals replay in the live order, and that a forged look fails the open.

use super::*;
use crate::control::{BodyFilter, ControlMode, MenuKind};
use we_contracts::control::{Controller, Decision, Intent, MoveId, Observation};
use we_contracts::keys::{ControllerId, SceneKey};
use we_contracts::scales::{CastTier, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::event::{Event, Scope};
use we_core::id::{ActorId, PersonId, PlaceId, SceneId, WorldSeed};
use we_core::record::MemStore;
use we_core::time::Span;

fn world(seed: u64, persons: u32, hours: i64) -> Engine<MemStore> {
    let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = persons;
    let mut e = Engine::genesis(
        WorldSeed(seed),
        &spec,
        EngineConfig::bare(),
        MemStore::new(),
    )
    .unwrap();
    e.run_until_decision(Span::hours(hours)).unwrap();
    e
}

/// Opens a scene of `cast` at the clock, at the place of its first member.
fn open_now(e: &mut Engine<MemStore>, cast: &[PersonId]) {
    let place = e.st.whereabouts.bound_for(ActorId::Person(cast[0])).unwrap();
    open_at(e, place, cast);
}

/// Opens a scene of `cast` at `place`, whose first moment is due now.
fn open_at(e: &mut Engine<MemStore>, place: PlaceId, cast: &[PersonId]) -> SceneId {
    e.open_scene(SceneSpec {
        key: SceneKey::new("t.now").unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.now(),
        step: Span::seconds(30),
        cast: cast
            .iter()
            .map(|p| CastRole {
                actor: ActorId::Person(*p),
                tier: CastTier::Lead,
                side: None,
                group: None,
                at_m: None,
                face_deg: None,
            })
            .collect(),
        ends: vec![],
        max_moments: 20,
        beats: vec![],
    })
    .unwrap()
}

/// Uncontrolled persons who are awake at the clock: in a scene a controller of theirs owes a
/// decision. Outside scenes a body stands at its last daily step, inside the night, so it is
/// read from a copy of the world brought to the clock, as a scene that opens brings its cast.
fn awake(e: &Engine<MemStore>) -> Vec<PersonId> {
    let mut st = e.st.clone();
    e.candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .filter(|p| {
            we_sim::daily::catch_up_person(&mut st, &e.or, *p, e.now());
            let p = st.people.get(*p).unwrap();
            p.core.alive && p.body.as_ref().is_some_and(|b| !b.asleep())
        })
        .collect()
}

/// The first exit on the menu of `c`, at his decision point, and where it leads.
fn first_exit(e: &mut Engine<MemStore>, c: ControllerId) -> (MoveId, PlaceId) {
    e.observe(c).unwrap();
    e.sessions[&c]
        .menu
        .iter()
        .find_map(|m| match &m.kind {
            MenuKind::Go { to } | MenuKind::Leave { to } => Some((m.id, *to)),
            _ => None,
        })
        .expect("an exit")
}

/// Who came to the scene after its open: at its door, and let in.
fn arrived(e: &Engine<MemStore>, id: SceneId) -> (Vec<ActorId>, Vec<ActorId>) {
    let run = &e.scenes[&id];
    (
        run.at_door.keys().copied().collect(),
        run.visitors.iter().copied().collect(),
    )
}

/// Where the first row that `want` accepts stands in the log.
fn row_of(e: &Engine<MemStore>, want: impl Fn(&WorldEvent) -> bool) -> usize {
    e.god()
        .events_of::<WorldEvent>()
        .unwrap()
        .iter()
        .position(want)
        .expect("the row")
}

/// The head of a world in the daily mode, attached and at a decision point.
fn head_to_decide(seed: u64) -> (Engine<MemStore>, PersonId, ControllerId) {
    let mut e = world(seed, 6, 8);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    e.run_until_decision(Span::hours(1)).unwrap();
    assert_eq!(e.waiting(), vec![c]);
    (e, who, c)
}

/// Answers `then`, after a first menu pick when `pick` is set.
struct Script {
    pick: bool,
    then: Decision,
}

impl Controller for Script {
    fn decide(&mut self, obs: &Observation) -> Decision {
        if std::mem::take(&mut self.pick) {
            // The safe verbs only pad a short menu; `wait` closes every menu and changes nothing either.
            let safe = |v: &str| v == "wait" || crate::observe::SAFE_VERBS.contains(&v);
            let row = obs
                .menu
                .iter()
                .find(|m| safe(m.verb.as_str()))
                .unwrap_or_else(|| {
                    panic!(
                        "a safe verb, menu: {:?}",
                        obs.menu.iter().map(|m| m.verb.as_str()).collect::<Vec<_>>()
                    )
                });
            return Decision::Act(Intent::pick(row.id));
        }
        self.then.clone()
    }
}

/// The first moment of a scene opened at the clock is made ready by the run that asks the
/// controller; its `Advanced` row follows the decision in the log.
#[test]
fn a_scripted_decision_in_a_scene_opened_at_the_clock_is_replayed() {
    let wait = Decision::Wait(Span::minutes(1));
    for (pick, then) in [
        (false, wait.clone()),
        (false, Decision::Defer),
        (true, wait),
    ] {
        // The first moment alone, then several.
        for span in [Span::ZERO, Span::minutes(5)] {
            let case = format!("pick {pick}, {then:?}, {span:?}");
            let script = |pick| {
                Box::new(Script {
                    pick,
                    then: then.clone(),
                })
            };
            let mut e = world(71, 4, 11);
            let p: Vec<PersonId> = e
                .candidates(&BodyFilter::default())
                .into_iter()
                .map(|c| c.person)
                .collect();
            let c = e.attach(p[0], ControlMode::Scripted(script(pick))).unwrap();
            open_now(&mut e, &p[..2]);
            e.run_until_decision(span).unwrap();
            // The decision is the next input after the scene request.
            let log = e.god().events_of::<WorldEvent>().unwrap();
            let next = log
                .iter()
                .filter(|w| w.is_input())
                .skip_while(|w| !matches!(w, WorldEvent::SceneRequested { .. }))
                .nth(1);
            assert!(
                match next {
                    Some(WorldEvent::Observed { controller }) => !pick && *controller == c,
                    Some(WorldEvent::IntentSubmitted { controller, .. }) =>
                        pick && *controller == c,
                    _ => false,
                },
                "{case}: {next:?}"
            );
            let (fp, now) = (e.fingerprint().unwrap(), e.now());
            let mut again =
                Engine::open(e.into_store(), None).unwrap_or_else(|x| panic!("{case}: {x}"));
            // A reopened session has lost its in-process controller; that mark is state.
            again.reattach(c, script(false)).unwrap();
            assert_eq!(
                (again.fingerprint().unwrap(), again.now()),
                (fp, now),
                "{case}"
            );
        }
    }
}

/// Two outside controllers owe a decision at one instant, the first in the later scene:
/// `advance` defers them one by one and settles after each, as the replay does.
#[test]
fn deferrals_in_two_scenes_due_at_one_instant_are_replayed() {
    let mut e = world(71, 6, 11);
    let p: Vec<PersonId> = e
        .candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .collect();
    let c0 = e.attach(p[0], ControlMode::External).unwrap();
    let c1 = e.attach(p[1], ControlMode::External).unwrap();
    assert!(c0 < c1);
    open_now(&mut e, &[p[1]]);
    open_now(&mut e, &[p[0]]);
    let r = e.advance(Span::minutes(2)).unwrap();
    assert!(r.deferred >= 2, "{}", r.deferred);
    let log = e.god().events_of::<WorldEvent>().unwrap();
    let deferred = |c: ControllerId| {
        log.iter()
            .position(|w| matches!(w, WorldEvent::Deferred { controller, .. } if *controller == c))
            .unwrap()
    };
    let between = &log[deferred(c0)..deferred(c1)];
    assert!(
        between
            .iter()
            .any(|w| matches!(w, WorldEvent::MomentResolved { .. })),
        "{between:?}"
    );
    let (fp, now) = (e.fingerprint().unwrap(), e.now());
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((again.fingerprint().unwrap(), again.now()), (fp, now));
}

/// An outside controller who looks at his decision point does not run the due moment of a
/// scene that others have just opened; neither does the replay of that look.
#[test]
fn replaying_a_look_runs_no_due_moment_of_another_scene() {
    let (mut e, who, c) = head_to_decide(85);
    let other = e
        .candidates(&BodyFilter::default())
        .into_iter()
        .map(|x| x.person)
        .find(|p| *p != who)
        .unwrap();
    open_now(&mut e, &[other]);
    e.observe(c).unwrap();
    e.commit_input().unwrap();
    let log = e.god().events_of::<WorldEvent>().unwrap();
    assert!(matches!(log.last(), Some(WorldEvent::Observed { controller }) if *controller == c));
    let moments = |e: &Engine<MemStore>| -> Vec<(bool, u32)> {
        e.scenes
            .values()
            .map(|r| (r.ready, r.scene.moment))
            .collect()
    };
    assert_eq!(moments(&e), [(false, 0)]);
    let fp = e.fingerprint().unwrap();
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(moments(&again), [(false, 0)]);
    assert_eq!(again.fingerprint().unwrap(), fp);
}

/// An in-process controller in the daily mode is asked after the due moment of a scene that
/// others have just opened; the replay of his look finds that moment resolved too.
#[test]
fn replaying_a_scripted_look_runs_the_moments_resolved_before_it() {
    let (mut e, who, c) = head_to_decide(85);
    let then = Decision::Wait(Span::minutes(1));
    e.reattach(c, Box::new(Script { pick: false, then }))
        .unwrap();
    let other = e
        .candidates(&BodyFilter::default())
        .into_iter()
        .map(|x| x.person)
        .find(|p| *p != who)
        .unwrap();
    open_now(&mut e, &[other]);
    e.run_until_decision(Span::ZERO).unwrap();
    let moments = |e: &Engine<MemStore>| -> Vec<(bool, u32)> {
        e.scenes
            .values()
            .map(|r| (r.ready, r.scene.moment))
            .collect()
    };
    let live = moments(&e);
    assert_ne!(live, [(false, 0)], "the first moment is resolved");
    let rows = e.god().events(EventSeq(1), EventSeq(u64::MAX)).unwrap();
    let find = |want: &dyn Fn(&WorldEvent) -> bool| -> EventSeq {
        rows.iter()
            .rev()
            .find(|(_, ev)| ev.decode::<WorldEvent>().unwrap().is_some_and(|w| want(&w)))
            .map(|(seq, _)| *seq)
            .unwrap()
    };
    let look = find(&|w| matches!(w, WorldEvent::Observed { controller } if *controller == c));
    assert!(find(&|w| matches!(w, WorldEvent::MomentResolved { .. })) < look);
    // The log up to the look alone: nothing after it can run the moment.
    let mut store = e.into_store();
    store.truncate(look);
    let head = store.head();
    store.set_anchor(Some(head));
    let again = Engine::open(store, None).unwrap();
    assert_eq!(moments(&again), live);
}

/// Takes the first exit when `go` is set, then waits.
struct Walk {
    go: bool,
}

impl Controller for Walk {
    fn decide(&mut self, obs: &Observation) -> Decision {
        if std::mem::take(&mut self.go) {
            let exit = obs
                .menu
                .iter()
                .find(|m| m.verb.as_str() == "go" && m.target.is_some());
            return Decision::Act(Intent::pick(exit.expect("an exit").id));
        }
        Decision::Wait(Span::minutes(1))
    }
}

/// The due moment of a scene that waits for its outside controller is made ready before an
/// in-process controller is asked: who walks to its place then is not there in that moment,
/// live and on replay.
#[test]
fn a_moment_made_ready_before_a_scripted_walk_is_replayed_before_it() {
    let (mut e, who, c) = head_to_decide(85);
    let (_, to) = first_exit(&mut e, c);
    let host = awake(&e)[0];
    let c2 = e.attach(host, ControlMode::External).unwrap();
    let id = open_at(&mut e, to, &[host]);
    e.reattach(c, Box::new(Walk { go: true })).unwrap();
    e.run_until_decision(Span::ZERO).unwrap();

    assert_eq!(e.waiting(), vec![c2]);
    assert_eq!(e.st.whereabouts.bound_for(ActorId::Person(who)), Some(to));
    let ready = row_of(
        &e,
        |w| matches!(w, WorldEvent::MomentReady { scene, i: 0 } if *scene == id),
    );
    let walk = row_of(
        &e,
        |w| matches!(w, WorldEvent::IntentSubmitted { controller, .. } if *controller == c),
    );
    assert!(ready < walk, "ready {ready}, walk {walk}");
    assert_eq!(arrived(&e, id), (vec![], vec![]));

    let fp = e.fingerprint().unwrap();
    let mut again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(arrived(&again, id), (vec![], vec![]));
    // A reopened session has lost its in-process controller; that mark is state.
    again.reattach(c, Box::new(Walk { go: false })).unwrap();
    assert_eq!(again.fingerprint().unwrap(), fp);
}

/// `advance` makes the due moments of two scenes ready before it defers the first of their
/// controllers: who leaves the one scene for the place of the other is not there in its first
/// moment, live and on replay.
#[test]
fn moments_made_ready_before_a_deferral_are_replayed_before_it() {
    let (mut e, who, c) = head_to_decide(85);
    let others = awake(&e);
    let (keeper, host) = (others[0], others[1]);
    let c1 = e.attach(keeper, ControlMode::External).unwrap();
    let c2 = e.attach(host, ControlMode::External).unwrap();
    // The first scene waits for the keeper alone: the head has chosen to leave it.
    open_now(&mut e, &[who, keeper]);
    e.run_until_decision(Span::ZERO).unwrap();
    let (go, to) = first_exit(&mut e, c);
    e.submit(c, Intent::pick(go)).unwrap();
    assert!(
        e.sessions[&c].pending.is_some(),
        "the moment waits for the keeper"
    );
    let id = open_at(&mut e, to, &[host]);
    e.advance(Span::ZERO).unwrap();

    assert_eq!(e.st.whereabouts.bound_for(ActorId::Person(who)), Some(to));
    let deferred = |c: ControllerId| {
        row_of(
            &e,
            |w| matches!(w, WorldEvent::Deferred { controller, .. } if *controller == c),
        )
    };
    let ready = row_of(
        &e,
        |w| matches!(w, WorldEvent::MomentReady { scene, i: 0 } if *scene == id),
    );
    let (first, second) = (deferred(c1), deferred(c2));
    assert!(ready < first && first < second, "{ready} {first} {second}");
    assert_eq!(e.scenes[&id].scene.moment, 1);
    assert_eq!(arrived(&e, id), (vec![], vec![]));

    let fp = e.fingerprint().unwrap();
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(arrived(&again, id), (vec![], vec![]));
    assert_eq!(again.fingerprint().unwrap(), fp);
}

/// Opens the save of `e` with a forged `Observed` row of `c` at its end; the replay error
/// without its row prefix.
fn refused_look(mut e: Engine<MemStore>, c: ControllerId) -> String {
    e.commit_input().unwrap();
    let at = e.now();
    let seq = e.record.head().seq.0 + 1;
    let mut r = Record::open(e.into_store()).unwrap();
    r.add_events([Event::new(at, Scope::World, &WorldEvent::Observed { controller: c }).unwrap()]);
    r.commit(None).unwrap();
    match Engine::open(r.into_store(), None) {
        Err(LoadError::Replay(m)) => m
            .strip_prefix(&format!("row {seq}: "))
            .unwrap_or_else(|| panic!("not row {seq}: {m}"))
            .to_string(),
        Err(x) => panic!("expected a replay error, got {x}"),
        Ok(_) => panic!("expected a replay error, the save opened"),
    }
}

#[test]
fn a_logged_look_away_from_a_decision_point_fails_the_open() {
    let (mut e, _, c) = head_to_decide(85);
    e.set_autopilot(c, true).unwrap();
    let none = format!("observe: controller {c:?} has no decision to make");
    assert_eq!(refused_look(e, c), none, "on autopilot");
    let (mut e, _, c) = head_to_decide(85);
    e.wait(c, Span::minutes(90)).unwrap();
    assert_eq!(refused_look(e, c), none, "busy");
    let ghost = ControllerId(99);
    let (e, _, _) = head_to_decide(85);
    assert_eq!(
        refused_look(e, ghost),
        format!("observe: controller {ghost:?} is not attached")
    );
}
