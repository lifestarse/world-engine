//! Scenes: opening, the moment loop, controllers inside a scene, closing and fold-back.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_contracts::control::{Intent, ObservationDetail, Speech, TickMode};
use we_contracts::keys::{SceneKey, SideId};
use we_contracts::perception::SpeechText;
use we_contracts::scales::{CastTier, MoveClass, SceneKind, SpeechAct, Volume};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::id::{ActorId, PersonId, PlaceId};
use we_core::record::MemStore;
use we_core::time::Span;
use we_world::{BodyFilter, ControlMode, Engine, SceneError, StopReason, WorldEvent};

fn role(p: PersonId, side: Option<u64>) -> CastRole {
    CastRole {
        actor: ActorId::Person(p),
        tier: CastTier::Lead,
        side: side.map(SideId),
        group: None,
        at_m: None,
        face_deg: None,
    }
}

fn spec_for(
    e: &Engine<MemStore>,
    key: &str,
    kind: SceneKind,
    cast: Vec<CastRole>,
    step_s: i64,
    max: u32,
) -> SceneSpec {
    let first = cast[0].actor.person().unwrap();
    let place = e
        .god()
        .state()
        .whereabouts
        .bound_for(ActorId::Person(first))
        .unwrap();
    SceneSpec {
        key: SceneKey::new(key).unwrap(),
        kind,
        place,
        start: e.now(),
        step: Span::seconds(step_s),
        cast,
        ends: vec![],
        max_moments: max,
        beats: vec![],
    }
}

/// Does the actor of a person in a scene carry the person's own job and monthly income (w2 3.9)?
fn has_standing(e: &Engine<MemStore>, id: we_core::id::SceneId, p: PersonId) -> bool {
    let person = e.god().person(p).unwrap();
    let actor = &e.god().scene(id).unwrap().scene.actors[&ActorId::Person(p)];
    actor.income == Some(person.econ.income.0 as f64) && actor.job == person.core.occupation
}

fn people(e: &Engine<MemStore>) -> Vec<PersonId> {
    e.candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .collect()
}

#[test]
fn a_daily_scene_runs_its_moments_and_gives_the_cast_back() {
    let mut e = bare(61, 4);
    let p = people(&e);
    let spec = spec_for(
        &e,
        "t.talk",
        SceneKind::Daily,
        vec![role(p[0], None), role(p[1], None)],
        60,
        5,
    );
    let id = e.open_scene(spec).unwrap();
    assert_eq!(e.open_scenes(), vec![id]);
    assert!(e
        .god()
        .person(p[0])
        .is_some_and(|x| x.scene_held == Some(id)));
    let run = e.god().scene(id).unwrap();
    assert_eq!(run.scene.actors.len(), 2);
    assert!(run.scene.actors.values().all(|a| a.pos.is_some()));
    assert!(p[..2].iter().all(|x| has_standing(&e, id, *x)));
    let r = e.run_until_decision(Span::minutes(20)).unwrap();
    assert_eq!(r.stopped, StopReason::BudgetSpent);
    assert!(e.open_scenes().is_empty());
    assert!(e.god().state().scenes.is_empty());
    assert!(p
        .iter()
        .all(|x| e.god().person(*x).is_some_and(|q| q.scene_held.is_none())));
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    let moments = evs
        .iter()
        .filter(|w| matches!(w, WorldEvent::MomentResolved { .. }))
        .count();
    assert!((1..=5).contains(&moments), "moments {moments}");
    assert_eq!(
        evs.iter()
            .filter(|w| matches!(w, WorldEvent::ActorSeated { .. }))
            .count(),
        2
    );
    assert!(evs
        .iter()
        .any(|w| matches!(w, WorldEvent::SceneClosed { scene, .. } if *scene == id)));
    // Same seed, same scene.
    let mut f = bare(61, 4);
    let q = people(&f);
    let spec = spec_for(
        &f,
        "t.talk",
        SceneKind::Daily,
        vec![role(q[0], None), role(q[1], None)],
        60,
        5,
    );
    f.open_scene(spec).unwrap();
    f.run_until_decision(Span::minutes(20)).unwrap();
    assert_eq!(fingerprint_of(&e), fingerprint_of(&f));
}

#[test]
fn scene_specs_are_checked() {
    let mut e = bare(62, 3);
    let p = people(&e);
    let good = spec_for(&e, "t.one", SceneKind::Daily, vec![role(p[0], None)], 60, 3);
    let mut empty = good.clone();
    empty.cast.clear();
    assert!(matches!(e.open_scene(empty), Err(SceneError::Spec(_))));
    let mut nowhere = good.clone();
    nowhere.place = PlaceId(12345);
    assert_eq!(
        e.open_scene(nowhere),
        Err(SceneError::NoPlace(PlaceId(12345)))
    );
    let mut ghost = good.clone();
    ghost.cast = vec![role(PersonId(77), None)];
    assert!(matches!(e.open_scene(ghost), Err(SceneError::Spec(_))));
    let id = e.open_scene(good.clone()).unwrap();
    assert_eq!(
        e.open_scene(good.clone()),
        Err(SceneError::Held(ActorId::Person(p[0])))
    );
    e.run_until_decision(Span::minutes(10)).unwrap();
    assert!(!e.open_scenes().contains(&id));
    // The clock moved: the old start is in the past now.
    assert_eq!(e.open_scene(good), Err(SceneError::StartBeforeClock));
}

#[test]
fn a_controller_inside_a_scene_decides_every_moment() {
    let mut e = bare(63, 4);
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let spec = spec_for(
        &e,
        "t.meet",
        SceneKind::Daily,
        vec![role(p[0], None), role(p[1], None)],
        60,
        8,
    );
    let id = e.open_scene(spec).unwrap();
    let t0 = e.now();
    let r = e.run_until_decision(Span::minutes(30)).unwrap();
    assert_eq!(r.stopped, StopReason::NeedDecision);
    assert_eq!(e.now(), t0);
    let obs = e.observe(c).unwrap();
    assert!(matches!(obs.tick.mode, TickMode::Scene { .. }));
    assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
    assert!(obs.boundary_leaks(ObservationDetail::Coarse).is_empty());
    assert_eq!(obs.menu.last().map(|m| m.verb.as_str()), Some("wait"));
    assert!(obs.menu.len() <= we_contracts::scene::CAN_MAX);
    // Speak and wait: the moment resolves, the clock can reach the next one.
    let mut say = Intent::wait();
    say.speech = Some(Speech {
        act: SpeechAct::Greeting,
        text: Some(SpeechText("hello".into())),
        volume: Volume::Normal,
        to: None,
        lang: None,
        about: None,
        content: None,
    });
    e.submit(c, say).unwrap();
    let r = e.run_until_decision(Span::minutes(30)).unwrap();
    assert_eq!(r.stopped, StopReason::NeedDecision);
    assert_eq!(e.now(), t0.saturating_add(Span::minutes(1)));
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(evs
        .iter()
        .any(|w| matches!(w, WorldEvent::Utterance { scene, .. } if *scene == id)));
    assert!(evs
        .iter()
        .any(|w| matches!(w, WorldEvent::MomentResolved { scene, i: 0, .. } if *scene == id)));
    // Leave through an exit: the person is free again and somewhere else.
    let obs = e.observe(c).unwrap();
    let here = e
        .god()
        .state()
        .whereabouts
        .bound_for(ActorId::Person(p[0]))
        .unwrap();
    let leave = obs
        .menu
        .iter()
        .find(|m| m.class == MoveClass::Leave && m.target.is_some())
        .expect("an exit");
    e.submit(c, Intent::pick(leave.id)).unwrap();
    assert!(e.god().person(p[0]).is_some_and(|x| x.scene_held.is_none()));
    assert_ne!(
        e.god()
            .state()
            .whereabouts
            .bound_for(ActorId::Person(p[0]))
            .unwrap(),
        here
    );
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(evs.iter().any(
        |w| matches!(w, WorldEvent::ActorLeft { actor, .. } if *actor == ActorId::Person(p[0]))
    ));
    e.run_until_decision(Span::minutes(30)).unwrap();
    assert!(e.open_scenes().is_empty());
}

#[test]
fn a_fight_scene_is_deterministic_and_ends() {
    let run = || {
        let mut e = bare(64, 4);
        let p = people(&e);
        let spec = spec_for(
            &e,
            "t.fight",
            SceneKind::Fight,
            vec![role(p[0], Some(1)), role(p[1], Some(2))],
            3,
            40,
        );
        let id = e.open_scene(spec).unwrap();
        let r = e.run_until_decision(Span::minutes(5)).unwrap();
        assert_eq!(r.stopped, StopReason::BudgetSpent);
        assert!(
            e.open_scenes().is_empty(),
            "the fight scene must end within its cap"
        );
        let evs = e.god().events_of::<WorldEvent>().unwrap();
        let closed = evs.iter().find_map(|w| match w {
            WorldEvent::SceneClosed {
                scene,
                end,
                moments,
                ..
            } if *scene == id => Some((end.clone(), *moments)),
            _ => None,
        });
        let (end, moments) = closed.expect("closed");
        assert!((1..=40).contains(&moments), "{end} after {moments}");
        (fingerprint_of(&e), end, moments)
    };
    assert_eq!(run(), run());
}

/// A2 / spec-world:WSPEC-01: a fighter nobody controls takes the s10 default FightController
/// moves (w3 4 "missing actors = NPC policy", ARCHITECTURE 9.5). The controlled person only waits,
/// so every fight row by the NPC comes from the default rules: it closes in and strikes.
#[test]
fn an_npc_opponent_closes_in_and_strikes_in_a_fight() {
    use we_contracts::actions::TargetRef;
    use we_contracts::scales::IntentSource;
    let mut e = bare(64, 4);
    let p = people(&e);
    let (me, npc) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let spec = spec_for(
        &e,
        "t.npc_fight",
        SceneKind::Fight,
        vec![role(p[0], Some(1)), role(p[1], Some(2))],
        3,
        40,
    );
    let id = e.open_scene(spec).unwrap();
    let mut npc_verbs: Vec<String> = Vec::new();
    let mut seen = 0;
    for _ in 0..60 {
        let r = e.run_until_decision(Span::minutes(3)).unwrap();
        if let Some(run) = e.god().scene(id) {
            for m in &run.log[seen..] {
                for i in m.intents.iter().filter(|i| i.actor == npc) {
                    assert_eq!(i.source, IntentSource::Npc);
                    if matches!(i.verb.as_str(), "approach" | "strike") {
                        assert_eq!(i.target, Some(TargetRef::Actor(me)), "{i:?}");
                    }
                    npc_verbs.push(i.verb.as_str().to_string());
                }
            }
            seen = run.log.len();
        }
        if r.stopped != StopReason::NeedDecision || !e.open_scenes().contains(&id) {
            break;
        }
        e.submit(c, Intent::wait()).unwrap();
    }
    assert!(
        npc_verbs.iter().any(|v| v == "approach"),
        "the NPC closes in: {npc_verbs:?}"
    );
    assert!(
        npc_verbs.iter().any(|v| v == "strike"),
        "the NPC strikes: {npc_verbs:?}"
    );
}

#[test]
fn a_long_skip_closes_open_scenes() {
    let mut e = bare(65, 3);
    let p = people(&e);
    let mut spec = spec_for(
        &e,
        "t.long",
        SceneKind::Daily,
        vec![role(p[0], None), role(p[1], None)],
        60,
        100_000,
    );
    spec.ends = vec![we_contracts::scene::EndRule {
        kind: we_contracts::scales::EndKind::Moments,
        arg: Some(we_contracts::simple::IntOrStr::Int(100_000)),
        min_moments: 0,
    }];
    e.open_scene(spec).unwrap();
    e.run_until_decision(Span::std_days(31)).unwrap();
    assert!(e.open_scenes().is_empty());
    assert!(e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .iter()
        .any(|w| matches!(w, WorldEvent::SceneClosed { end, .. } if end == "skip")));
}

#[test]
fn two_controllers_talk_and_a_third_person_is_admitted() {
    let mut e = bare(66, 5);
    let p = people(&e);
    let ca = e.attach(p[0], ControlMode::External).unwrap();
    let cb = e.attach(p[1], ControlMode::External).unwrap();
    let spec = spec_for(
        &e,
        "t.pair",
        SceneKind::Daily,
        vec![role(p[0], None), role(p[1], None)],
        60,
        6,
    );
    let id = e.open_scene(spec).unwrap();
    assert_eq!(
        e.run_until_decision(Span::minutes(5)).unwrap().waiting,
        vec![ca, cb]
    );
    let mut hello = Intent::wait();
    hello.speech = Some(Speech {
        act: SpeechAct::Greeting,
        text: Some(SpeechText("good evening".into())),
        volume: Volume::Normal,
        to: None,
        lang: None,
        about: None,
        content: None,
    });
    e.submit(ca, hello).unwrap();
    // The moment waits for the second controller.
    assert_eq!(e.waiting(), vec![cb]);
    assert!(e.god().scene(id).is_some_and(|r| r.scene.moment == 0));
    e.submit(cb, Intent::wait()).unwrap();
    assert!(e.god().scene(id).is_some_and(|r| r.scene.moment == 1));
    e.run_until_decision(Span::minutes(1)).unwrap();
    let obs = e.observe(cb).unwrap();
    let heard = obs
        .heard
        .iter()
        .find(|h| h.text.as_ref().is_some_and(|t| t.0 == "good evening"))
        .expect("heard the greeting");
    assert!(
        matches!(heard.from, Some(we_contracts::control::EntityRef::Known(_))),
        "{:?}",
        heard.from
    );
    assert_eq!(heard.act, Some(SpeechAct::Greeting));
    assert!(obs.id_leaks().is_empty());
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(evs
        .iter()
        .any(|w| matches!(w, WorldEvent::Introduced { scene, .. } if *scene == id)));
    // A third person comes in.
    e.admit(id, p[2]).unwrap();
    assert_eq!(
        e.admit(id, p[2]),
        Err(SceneError::Held(ActorId::Person(p[2])))
    );
    assert!(e.god().scene(id).is_some_and(|r| r.scene.actors.len() == 3));
    assert!(has_standing(&e, id, p[2]));
    assert!(e
        .god()
        .person(p[2])
        .is_some_and(|x| x.scene_held == Some(id)));
    // The run with two controllers and an admission replays from the log.
    e.submit(ca, Intent::wait()).unwrap();
    e.submit(cb, Intent::wait()).unwrap();
    let (fp, now) = (fingerprint_of(&e), e.now());
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!((fingerprint_of(&again), again.now()), (fp, now));
}

/// A link that rejects the scene at one point from a given moment on (w2 3.1 link errors).
struct Rejects {
    /// Perception runs at every scene point (before_inputs, sense, perceive, resolve, end).
    link: we_links::LinkId,
    point: we_links::Point,
    from_moment: u32,
}

impl we_links::Link for Rejects {
    fn id(&self) -> we_links::LinkId {
        self.link
    }
    fn before_inputs(&self, s: &mut we_links::Scene) -> Result<(), String> {
        self.check(we_links::Point::BeforeInputs, s)
    }
    fn sense(&self, s: &mut we_links::Scene, _p: &mut we_links::Percepts) -> Result<(), String> {
        self.check(we_links::Point::Perceive, s)
    }
    fn resolve(
        &self,
        s: &mut we_links::Scene,
        _m: &we_links::Moves,
    ) -> Result<Vec<we_links::SceneEvent>, String> {
        self.check(we_links::Point::Resolve, s).map(|()| Vec::new())
    }
    fn scene_end(
        &self,
        s: &mut we_links::Scene,
        _w: &mut we_links::LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> Result<(), String> {
        self.check(we_links::Point::SceneEnd, s)
    }
}

impl Rejects {
    fn check(&self, at: we_links::Point, s: &we_links::Scene) -> Result<(), String> {
        if at == self.point && s.moment >= self.from_moment {
            Err(format!("rejects moment {}", s.moment))
        } else {
            Ok(())
        }
    }
}

/// Runs a two-person daily scene of 5 moments on a registry of rejecting links.
fn run_rejected(
    rejecting: &[we_links::LinkId],
    point: we_links::Point,
    from_moment: u32,
) -> (
    Engine<MemStore>,
    we_core::id::SceneId,
    we_world::StepReport,
    Vec<PersonId>,
) {
    let links = rejecting
        .iter()
        .map(|&link| {
            Box::new(Rejects {
                link,
                point,
                from_moment,
            }) as Box<dyn we_links::Link>
        })
        .collect();
    let reg = we_links::LinkRegistry::build(links).unwrap();
    let mut e = bare(61, 4);
    e.set_links(Box::leak(Box::new(reg)));
    let p = people(&e);
    let spec = spec_for(
        &e,
        "t.reject",
        SceneKind::Daily,
        vec![role(p[0], None), role(p[1], None)],
        60,
        5,
    );
    let id = e.open_scene(spec).unwrap();
    let r = e.run_until_decision(Span::minutes(20)).unwrap();
    (e, id, r, p)
}

fn scene_rows(e: &Engine<MemStore>, id: we_core::id::SceneId) -> Vec<WorldEvent> {
    e.god()
        .events_of::<WorldEvent>()
        .unwrap()
        .into_iter()
        .filter(|w| w.scene() == Some(id))
        .collect()
}

/// The logged gaps whose code starts with one of `prefixes`, as `code:subject`, in log order. A gap
/// is in the log as a `core.gap` row, not as a `SimEvent` (we-sim `to_event`).
fn logged_gaps(e: &Engine<MemStore>, prefixes: &[&str]) -> Vec<String> {
    e.god()
        .events_of::<we_core::event::GapReported>()
        .unwrap()
        .into_iter()
        .filter(|g| prefixes.iter().any(|p| g.code.starts_with(p)))
        .map(|g| match g.subject {
            Some(about) => format!("{}:{about}", g.code),
            None => g.code,
        })
        .collect()
}

/// The gaps of a scene that failed: those of the engine and those of the end point of the links.
fn scene_gaps(e: &Engine<MemStore>) -> Vec<String> {
    logged_gaps(e, &["world.scene.", "scene_end"])
}

/// A link that misses an input in every moment and another one at the end of the scene.
struct Misses;

impl we_links::Link for Misses {
    fn id(&self) -> we_links::LinkId {
        we_links::LinkId::Perception
    }
    fn resolve(
        &self,
        s: &mut we_links::Scene,
        _m: &we_links::Moves,
    ) -> Result<Vec<we_links::SceneEvent>, String> {
        s.gap(self.id(), "test.moment", "x");
        Ok(Vec::new())
    }
    fn scene_end(
        &self,
        s: &mut we_links::Scene,
        _w: &mut we_links::LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> Result<(), String> {
        s.gap(self.id(), "test.end", "x");
        Ok(())
    }
}

/// What a link misses inside a scene is a gap of the world: logged once, after the moment it was
/// met in or at the end, and not lost with the scene.
#[test]
fn the_missing_inputs_of_a_scene_are_gaps_of_the_world() {
    let world = || {
        let reg = we_links::LinkRegistry::build(vec![Box::new(Misses)]).unwrap();
        let mut e = bare(61, 4);
        e.set_links(Box::leak(Box::new(reg)));
        let p = people(&e);
        let cast = vec![role(p[0], None), role(p[1], None)];
        let spec = spec_for(&e, "t.misses", SceneKind::Daily, cast, 60, 5);
        (e, spec, p)
    };
    let logged = |e: &Engine<MemStore>| logged_gaps(e, &["test."]);
    // One moment by hand: the scene is still open.
    let (mut e, spec, p) = world();
    let who = e.attach(p[0], ControlMode::External).unwrap();
    let id = e.open_scene(spec).unwrap();
    assert_eq!(
        e.run_until_decision(Span::minutes(5)).unwrap().waiting,
        vec![who]
    );
    assert!(logged(&e).is_empty());
    e.submit(who, Intent::wait()).unwrap();
    assert!(e.god().scene(id).is_some_and(|r| r.scene.moment >= 1));
    assert_eq!(logged(&e), ["test.moment:Perception: x"]);
    // A whole scene: every moment misses the same input, the world says so once.
    let (mut e, spec, _) = world();
    e.open_scene(spec).unwrap();
    e.run_until_decision(Span::minutes(20)).unwrap();
    assert!(e.open_scenes().is_empty());
    assert_eq!(
        logged(&e),
        ["test.moment:Perception: x", "test.end:Perception: x"]
    );
}

#[test]
fn a_link_error_fails_the_scene_loudly() {
    use we_links::{LinkId, Point};
    // Control: the same registry without a rejection ends the scene by its own rule.
    let (e, id, r, _) = run_rejected(&[LinkId::Perception], Point::Resolve, u32::MAX);
    assert!(r.failed.is_empty());
    let rows = scene_rows(&e, id);
    assert!(!rows
        .iter()
        .any(|w| matches!(w, WorldEvent::SceneFailed { .. })));
    assert!(rows.iter().any(
        |w| matches!(w, WorldEvent::SceneClosed { end, .. } if end != we_world::SCENE_FAILED)
    ));
    for (point, from, resolved) in [
        // resolve of moment 1 fails: moment 0 stands, moment 1 is not resolved on empty events.
        (Point::Resolve, 1, 1),
        // before_inputs / perceive of moment 0: the scene never resolves a moment.
        (Point::BeforeInputs, 0, 0),
        (Point::Perceive, 0, 0),
    ] {
        let (e, id, r, p) = run_rejected(&[LinkId::Perception], point, from);
        let rows = scene_rows(&e, id);
        let failed: Vec<&WorldEvent> = rows
            .iter()
            .filter(|w| matches!(w, WorldEvent::SceneFailed { .. }))
            .collect();
        assert_eq!(
            failed,
            vec![&WorldEvent::SceneFailed {
                scene: id,
                link: LinkId::Perception,
                point,
                error: format!("rejects moment {from}"),
            }],
            "{point:?}"
        );
        let moments = rows
            .iter()
            .filter(|w| matches!(w, WorldEvent::MomentResolved { .. }))
            .count();
        assert_eq!(moments, resolved, "{point:?}");
        // The scene closed at once with the failed end, after the failure row.
        let closed: Vec<(usize, &str, u32)> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, w)| match w {
                WorldEvent::SceneClosed { end, moments, .. } => Some((i, end.as_str(), *moments)),
                _ => None,
            })
            .collect();
        assert_eq!(closed.len(), 1, "{point:?}");
        assert_eq!(closed[0].1, we_world::SCENE_FAILED, "{point:?}");
        assert_eq!(closed[0].2, from, "{point:?}");
        let at_fail = rows
            .iter()
            .position(|w| matches!(w, WorldEvent::SceneFailed { .. }))
            .unwrap();
        assert!(at_fail < closed[0].0);
        // Surfaced in the step report, not as a gap.
        assert_eq!(
            r.failed,
            vec![we_world::SceneFailure {
                scene: id,
                link: LinkId::Perception,
                point,
                error: format!("rejects moment {from}"),
            }]
        );
        assert_eq!(scene_gaps(&e), Vec::<String>::new(), "{point:?}");
        // The cast is back in the world.
        assert!(e.open_scenes().is_empty());
        assert!(p
            .iter()
            .all(|x| e.god().person(*x).is_some_and(|q| q.scene_held.is_none())));
        // A failure is reported once.
        let mut e = e;
        assert!(e
            .run_until_decision(Span::minutes(5))
            .unwrap()
            .failed
            .is_empty());
    }
}

#[test]
fn a_failing_scene_end_fails_the_scene_but_releases_the_cast() {
    use we_links::{LinkId, Point};
    // Two links fail at the end with the same text: the scene fails with the first one.
    let (e, id, r, p) = run_rejected(&[LinkId::Perception, LinkId::Touch], Point::SceneEnd, 0);
    let rows = scene_rows(&e, id);
    // Every moment ran; the end point failed.
    let moments = rows
        .iter()
        .filter(|w| matches!(w, WorldEvent::MomentResolved { .. }))
        .count();
    assert!(moments >= 1);
    let failed: Vec<&WorldEvent> = rows
        .iter()
        .filter(|w| matches!(w, WorldEvent::SceneFailed { .. }))
        .collect();
    assert_eq!(failed.len(), 1);
    assert!(matches!(
        failed[0],
        WorldEvent::SceneFailed {
            link: LinkId::Perception,
            point: Point::SceneEnd,
            ..
        }
    ));
    assert!(rows.iter().any(|w| matches!(
        w,
        WorldEvent::SceneClosed { end, fight_reason: None, .. } if end == we_world::SCENE_FAILED
    )));
    assert_eq!(r.failed.len(), 1);
    assert_eq!(r.failed[0].point, Point::SceneEnd);
    // Every failing link is a gap that names it (w2 3.1 "string per error in gaps"): only the first
    // error is in `SceneFailed`.
    let why = &r.failed[0].error;
    assert!(why.starts_with("rejects moment "), "{why}");
    assert_eq!(
        scene_gaps(&e),
        [
            format!("scene_end:Perception: {why}"),
            format!("scene_end:Touch: {why}")
        ]
    );
    assert!(e.open_scenes().is_empty());
    assert!(e.god().state().scenes.is_empty());
    assert!(p
        .iter()
        .all(|x| e.god().person(*x).is_some_and(|q| q.scene_held.is_none())));
}
