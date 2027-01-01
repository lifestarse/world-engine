//! Tests of who is asked and awake, what a controller hears and sees of results, scripted order and life stages.

use super::*;
use crate::config::EngineConfig;
use we_contracts::genesis::{GenesisSpec, TechTier};
use we_contracts::keys::SceneKey;
use we_contracts::scales::{CastTier, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_cosmos::life::service::timing_of;

/// Leaves the scene by the first exit, then answers `then`.
struct Script {
    leave: bool,
    then: Decision,
}

impl Controller for Script {
    fn decide(&mut self, obs: &Observation) -> Decision {
        if std::mem::take(&mut self.leave) {
            return Decision::Act(Intent::pick(first_exit(obs)));
        }
        self.then.clone()
    }
}

fn first_exit(obs: &Observation) -> MoveId {
    obs.menu
        .iter()
        .find(|m| m.verb.as_str() == "leave" && m.target.is_some())
        .map(|m| m.id)
        .expect("an exit")
}

/// A world whose head is free, at a place with an exit; nobody is controlled.
fn world() -> (Engine<MemStore>, PersonId) {
    let mut spec: we_contracts::genesis::GenesisSpec =
        serde_json::from_str("{}").expect("default genesis spec");
    spec.persons = 6;
    let mut e = Engine::genesis(WorldSeed(85), &spec, EngineConfig::bare(), MemStore::new())
        .expect("bare genesis");
    let head = e.info().head.expect("a head");
    e.run_until_decision(Span::hours(8)).expect("run");
    let c = e.attach(head, ControlMode::External).expect("attach");
    e.run_until_decision(Span::hours(1)).expect("run");
    assert_eq!(e.waiting(), vec![c]);
    e.detach(c).expect("detach");
    (e, head)
}

/// Opens a scene of `who` alone, at his place, whose first moment is due now.
fn open_alone(e: &mut Engine<MemStore>, who: PersonId) {
    let actor = ActorId::Person(who);
    let place = e.st.whereabouts.bound_for(actor).expect("a placed person");
    e.open_scene(SceneSpec {
        key: SceneKey::new("t.alone").expect("key"),
        kind: SceneKind::Daily,
        place,
        start: e.now(),
        step: Span::seconds(30),
        cast: vec![CastRole {
            actor,
            tier: CastTier::Lead,
            side: None,
            group: None,
            at_m: None,
            face_deg: None,
        }],
        ends: vec![],
        max_moments: 20,
        beats: vec![],
    })
    .expect("scene");
}

fn body(e: &Engine<MemStore>, who: PersonId) -> &we_body::body::Body {
    e.st.people
        .get(who)
        .and_then(|p| p.body.as_ref())
        .expect("a body")
}

/// `who` sleeps from now for `minutes` and does nothing for `busy` minutes.
fn to_bed(e: &mut Engine<MemStore>, who: PersonId, minutes: i32, busy: i64) {
    use we_contracts::effect::Effect;
    use we_contracts::scales::NeedKey;
    let now = e.now();
    let fx = [Effect::Need {
        who,
        need: NeedKey::Sleep,
        delta: minutes,
    }];
    we_sim::apply_effects(&mut e.st, &e.or, &fx, None, now).expect("to bed");
    assert!(body(e, who).asleep(), "{who:?}");
    e.busy(who, busy);
}

/// Outside scenes the bodies stand at their last daily step, inside the sleep. Who is asked after
/// the night feels, sees and speaks by the bodies of this minute, his own and those around him.
#[test]
fn who_is_asked_after_a_night_finds_the_bodies_at_the_clock() {
    use we_contracts::body::VisibleSign;
    let (mut e, head) = world();
    let other = e
        .candidates(&BodyFilter::default())
        .into_iter()
        .map(|x| x.person)
        .find(|p| *p != head)
        .expect("a second person");
    let c = e.attach(head, ControlMode::External).expect("attach");
    let place =
        e.st.whereabouts
            .bound_for(ActorId::Person(head))
            .expect("a placed person");
    // He is asked at noon, when there is light to see by.
    let day = e.st.clock_of(head).local(e.now());
    let noon = i64::from(day.day_minutes) / 2;
    let mut busy = noon - i64::from(day.minute);
    while busy < 490 {
        busy += i64::from(day.day_minutes);
    }
    to_bed(&mut e, head, 480, busy);
    to_bed(&mut e, other, 420, 5_000);
    // He acted this day, so no off-screen night is added to the one he had (w1 3.15 e).
    e.st.people.get_mut(other).expect("the other").ext.onscreen = Some(e.st.now);
    e.run_until_decision(Span::std_days(3)).expect("run");
    assert_eq!(e.waiting(), vec![c]);
    // Whoever comes to stand there is brought to the clock by the next run at the latest.
    assert!(crate::engine::put(&mut e.st, ActorId::Person(other), place));
    e.run_until_decision(Span::ZERO).expect("run");

    let now = e.now();
    for who in [head, other] {
        assert_eq!(
            e.st.people.get(who).expect("a person").cursor,
            now,
            "{who:?}"
        );
        assert!(!body(&e, who).asleep(), "{who:?}");
    }
    assert!(e.voice(ActorId::Person(head), 60.0, Volume::Normal).0 > 0);
    let obs = e.observe(c).expect("observation");
    assert!(
        obs.me.speech_syllables.is_some_and(|n| n > 0),
        "{:?}",
        obs.me
    );
    assert!(!obs.seen.is_empty());
    for x in &obs.seen {
        assert!(!x.signs.contains(&VisibleSign::Asleep), "{x:?}");
    }
    // Nothing is left to bring up: a second run changes nothing.
    let fp = e.fingerprint().expect("fingerprint");
    e.run_until_decision(Span::ZERO).expect("run");
    assert_eq!(e.fingerprint().expect("fingerprint"), fp);
}

/// A body taken after its sleep was over is awake at the first look, without a run between, and
/// who only waits is awake whenever he is asked, through the nights too; both live and on replay.
#[test]
fn a_taken_body_is_awake_whenever_it_is_asked() {
    let (mut e, head) = world();
    to_bed(&mut e, head, 60, 600);
    e.run_until_decision(Span::hours(2)).expect("run");
    let now = e.now().minute().0;
    let p = e.st.people.get_mut(head).expect("the head");
    let old = std::mem::replace(&mut p.plan.busy_until, now);
    e.st.schedule_wake(head, Some(old));
    // No input frees him: the snapshot of `close` keeps it.
    e.close().expect("snapshot");
    assert!(e.st.people.get(head).expect("the head").cursor < e.now());

    let c = e.attach(head, ControlMode::External).expect("attach");
    assert_eq!(e.st.people.get(head).expect("the head").cursor, e.now());
    assert!(!body(&e, head).asleep());
    let obs = e.observe(c).expect("observation");
    assert!(
        obs.me.speech_syllables.is_some_and(|n| n > 0),
        "{:?}",
        obs.me
    );

    // He waits till ten in the evening and then for eight hours, on two days.
    let t = e.st.clock_of(head).local(e.now());
    let day = i64::from(t.day_minutes);
    let evening = (day - 120 - i64::from(t.minute)).rem_euclid(day).max(1);
    for minutes in [evening, 480, day - 480, 480] {
        e.wait(c, Span::minutes(minutes)).expect("wait");
        e.run_until_decision(Span::std_days(2)).expect("run");
        assert_eq!(e.waiting(), vec![c]);
        assert!(!body(&e, head).asleep(), "asked asleep at {:?}", e.now());
    }
    let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
    let again = Engine::open(e.into_store(), None).expect("the save opens");
    assert_eq!(
        (again.fingerprint().expect("fingerprint"), again.now()),
        (fp, at)
    );
}

/// Who has fallen asleep from exhaustion decides nothing until that sleep ends: he is not asked, and
/// what is submitted for him is stale and moves nobody. Live and on replay.
#[test]
fn who_sleeps_from_exhaustion_is_not_asked_and_does_not_walk() {
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    let obs = e.observe(c).expect("observation");
    let go = obs
        .menu
        .iter()
        .find(|m| m.verb.as_str() == "go" && m.target.is_some());
    let go = go.expect("an exit").id;
    let from = e.now();
    let ctx = e.st.step_ctx(head, from);
    let p = e.st.people.get_mut(head).expect("the head");
    // He acted just now, so no off-screen night is given.
    p.ext.onscreen = Some(from);
    // The body gives a sleep from exhaustion the length his age needs.
    p.body
        .as_mut()
        .expect("a body")
        .fall_asleep(None, None, &ctx, &mut Vec::new());
    // No input does this: the snapshot of `close` keeps it.
    e.close().expect("snapshot");

    let r = e.run_until_decision(Span::ZERO).expect("run");
    assert!(r.waiting.is_empty(), "asked asleep");
    assert!(body(&e, head).asleep());
    let state = |e: &Engine<MemStore>| {
        let p = e.st.people.get(head).expect("the head");
        let place = e.st.whereabouts.bound_for(ActorId::Person(head));
        (
            place,
            p.ext.met_min,
            p.ext.met_cover_min,
            p.ext.onscreen,
            p.plan.busy_until,
        )
    };
    let before = state(&e);
    let issues = e.submit(c, Intent::pick(go)).expect("submit");
    assert_eq!(issues, vec![IntentIssue::Stale]);
    assert_eq!(state(&e), before);

    e.run_until_decision(Span::std_days(2)).expect("run");
    assert_eq!(e.waiting(), vec![c]);
    assert!(!body(&e, head).asleep());
    let day_min = f64::from(e.st.clock_of(head).local(from).day_minutes);
    let need = we_body::sleep::sleep_need_min(body(&e, head).profile.age, day_min).floor() as i64;
    let slept = e.now().minute().0 - from.minute().0;
    assert!(
        (need..=need + 1).contains(&slept),
        "asked after {slept} minutes, not {need}"
    );
    let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
    let again = Engine::open(e.into_store(), None).expect("the save opens");
    assert_eq!(
        (again.fingerprint().expect("fingerprint"), again.now()),
        (fp, at)
    );
}

/// Two of one place are taken one after the other in the night. The first look brings the second to
/// the clock as a bystander, asleep; taken at that same instant, he too is awake when he is asked.
#[test]
fn two_of_one_house_taken_at_night_are_both_awake() {
    let mut spec: we_contracts::genesis::GenesisSpec =
        serde_json::from_str("{}").expect("default genesis spec");
    spec.persons = 6;
    let mut e = Engine::genesis(WorldSeed(85), &spec, EngineConfig::bare(), MemStore::new())
        .expect("bare genesis");
    let (head, home) = (e.info().head.expect("a head"), e.info().home_site);
    // Unwatched, the site is Background: nobody acts there, and everybody sleeps the off-screen night.
    e.watch(home, false).expect("unwatch");
    let second = e
        .candidates(&BodyFilter {
            site: Some(home),
            ..BodyFilter::default()
        })
        .into_iter()
        .map(|x| x.person)
        .find(|p| *p != head)
        .expect("a second person");
    // Three in the morning, local time, of a later day.
    let t = e.st.clock_of(head).local(e.now());
    let day = i64::from(t.day_minutes);
    let to_three = (180 - i64::from(t.minute)).rem_euclid(day) + day;
    e.run_until_decision(Span::minutes(to_three)).expect("run");
    assert_eq!(e.st.clock_of(head).local(e.now()).minute, 180);
    // No input puts him there: the snapshot of `close` keeps it.
    let place =
        e.st.whereabouts
            .bound_for(ActorId::Person(head))
            .expect("a placed person");
    assert!(crate::engine::put(
        &mut e.st,
        ActorId::Person(second),
        place
    ));
    e.close().expect("snapshot");
    for who in [head, second] {
        assert!(
            e.st.people.get(who).expect("a person").cursor < e.now(),
            "{who:?}"
        );
    }

    let c1 = e.attach(head, ControlMode::External).expect("attach");
    assert!(!body(&e, head).asleep());
    assert!(body(&e, second).asleep(), "nobody drives him yet");
    assert_eq!(e.st.people.get(second).expect("the second").cursor, e.now());

    let c2 = e.attach(second, ControlMode::External).expect("attach");
    assert!(!body(&e, second).asleep());
    assert_eq!(e.waiting(), vec![c1, c2]);
    let obs = e.observe(c2).expect("observation");
    assert!(
        obs.me.speech_syllables.is_some_and(|n| n > 0),
        "{:?}",
        obs.me
    );

    // The run commits the rows since the snapshot.
    e.run_until_decision(Span::ZERO).expect("run");
    let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
    let again = Engine::open(e.into_store(), None).expect("the save opens");
    assert_eq!(
        (again.fingerprint().expect("fingerprint"), again.now()),
        (fp, at)
    );
}

/// A walk he chooses in the middle of his night is an act: he does not sleep over the road, nor over
/// the wait after it. The place graphs have no road of many minutes and are derived again on replay,
/// so the long road is walked live and the real one is replayed too.
#[test]
fn who_walks_in_his_night_does_not_sleep_on_the_road() {
    struct Road(f64);
    impl we_sim::oracles::RoadOracle for Road {
        fn road_minutes(
            &self,
            _: SiteId,
            _: PlaceId,
            _: PlaceId,
            _: &we_sim::oracles::WalkPace,
        ) -> Option<f64> {
            Some(self.0)
        }
    }
    for long in [true, false] {
        let (mut e, head) = world();
        // He has not acted for a day. No input does this: the snapshot of `close` keeps it.
        e.st.people.get_mut(head).expect("the head").ext.onscreen = None;
        e.close().expect("snapshot");
        let c = e.attach(head, ControlMode::External).expect("attach");
        assert_eq!(e.waiting(), vec![c]);
        // He waits till ten in the evening, and from there till two in the morning.
        let t = e.st.clock_of(head).local(e.now());
        let day = i64::from(t.day_minutes);
        let evening = (day - 120 - i64::from(t.minute)).rem_euclid(day).max(1);
        for minutes in [evening, 240] {
            e.wait(c, Span::minutes(minutes)).expect("wait");
            e.run_until_decision(Span::std_days(2)).expect("run");
            assert_eq!(e.waiting(), vec![c]);
        }
        assert_eq!(e.st.clock_of(head).local(e.now()).minute, 120);
        let night = body(&e, head).needs.sleep.clone();
        let slept = night.until - night.since;
        assert!(
            night.asleep && slept > 60.0 && slept < 180.0,
            "part of a night: {night:?}"
        );

        if long {
            e.or.roads = Some(std::sync::Arc::new(Road(30.0)));
        }
        let from = e.now();
        let obs = e.observe(c).expect("observation");
        let go = obs
            .menu
            .iter()
            .find(|m| m.verb.as_str() == "go" && m.target.is_some());
        e.submit(c, Intent::pick(go.expect("an exit").id))
            .expect("submit");
        let p = e.st.people.get(head).expect("the head");
        assert!(
            p.ext.met_min > 0 && p.ext.met_cover_min > 0,
            "the effort is logged"
        );
        let arrives = p.plan.busy_until;
        let road = Span::minutes(arrives - from.minute().0);
        assert_eq!(
            p.ext.onscreen,
            Some(from.saturating_add(road)),
            "on screen until he arrives"
        );
        assert!(
            !long || arrives == from.minute().0 + 30,
            "he left at {from:?}, busy till {arrives}"
        );
        e.run_until_decision(Span::std_days(1)).expect("run");
        assert_eq!(e.waiting(), vec![c]);
        assert_eq!(e.now().minute().0, arrives);
        assert_eq!(e.st.people.get(head).expect("the head").cursor, e.now());
        assert!(!body(&e, head).asleep());
        assert_eq!(body(&e, head).needs.sleep, night, "he slept on the road");

        e.wait(c, Span::hours(1)).expect("wait");
        e.run_until_decision(Span::std_days(1)).expect("run");
        assert!(!body(&e, head).asleep());
        assert_eq!(
            body(&e, head).needs.sleep,
            night,
            "he lives by his acts now"
        );
        if !long {
            let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
            let again = Engine::open(e.into_store(), None).expect("the save opens");
            assert_eq!(
                (again.fingerprint().expect("fingerprint"), again.now()),
                (fp, at)
            );
        }
    }
}

/// Words said with a move are heard where the speaker sets out, not where the move takes him.
#[test]
fn who_speaks_and_goes_is_heard_where_he_sets_out() {
    use we_contracts::control::Speech;
    use we_contracts::scales::SpeechAct;
    let (mut e, head) = world();
    let from =
        e.st.whereabouts
            .bound_for(ActorId::Person(head))
            .expect("a placed person");
    let other = e
        .candidates(&BodyFilter::default())
        .into_iter()
        .map(|x| x.person)
        .find(|p| *p != head)
        .expect("a second person");
    let c = e.attach(head, ControlMode::External).expect("attach");
    let listener = e.attach(other, ControlMode::External).expect("attach");
    assert!(crate::engine::put(&mut e.st, ActorId::Person(other), from));

    let obs = e.observe(c).expect("observation");
    let go = obs
        .menu
        .iter()
        .find(|m| m.verb.as_str() == "go" && m.target.is_some());
    let speech = Speech {
        act: SpeechAct::Farewell,
        text: Some(SpeechText("good day".into())),
        volume: Volume::Normal,
        to: None,
        lang: None,
        about: None,
        content: None,
    };
    let intent = Intent {
        speech: Some(speech),
        ..Intent::pick(go.expect("an exit").id)
    };
    e.submit(c, intent).expect("submit");

    assert_ne!(
        e.st.whereabouts.bound_for(ActorId::Person(head)),
        Some(from),
        "he went"
    );
    let heard = &e.sessions[&listener].inbox.heard;
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!(heard[0].from, Some(ActorId::Person(head)));
    assert_eq!(heard[0].item.text, Some(SpeechText("good day".into())));
    let log = e.god().events_of::<WorldEvent>().expect("log");
    let said: Vec<PlaceId> = log
        .iter()
        .filter_map(|w| match w {
            WorldEvent::Said { speaker, place, .. } if *speaker == head => Some(*place),
            _ => None,
        })
        .collect();
    assert_eq!(said, vec![from]);
}

/// Words that came after his last look are not lost by the answer he gives without looking again: he
/// hears them at his next look, once. Live and on replay.
#[test]
fn words_said_after_the_look_of_a_listener_reach_him() {
    use we_contracts::control::Speech;
    use we_contracts::scales::SpeechAct;
    type Answer = fn(&mut Engine<MemStore>, ControllerId);
    let answers: [(&str, Answer); 3] = [
        ("submit", |e, c| {
            drop(e.submit(c, Intent::wait()).expect("submit"))
        }),
        ("wait", |e, c| e.wait(c, Span::minutes(10)).expect("wait")),
        ("defer", |e, c| e.defer(c).expect("defer")),
    ];
    for (how, answer) in answers {
        let (mut e, head) = world();
        let from =
            e.st.whereabouts
                .bound_for(ActorId::Person(head))
                .expect("a placed person");
        let other = e
            .candidates(&BodyFilter::default())
            .into_iter()
            .map(|x| x.person)
            .find(|p| *p != head)
            .expect("a second person");
        let c = e.attach(head, ControlMode::External).expect("attach");
        let listener = e.attach(other, ControlMode::External).expect("attach");
        // The second stands beside the first, asked at the same instant; the save starts from there.
        assert!(crate::engine::put(&mut e.st, ActorId::Person(other), from));
        e.st.people
            .get_mut(other)
            .expect("the second")
            .plan
            .busy_until = e.now().minute().0;
        e.save_point().expect("a save point");
        assert_eq!(
            e.waiting(),
            vec![c, listener],
            "{how}: both are asked at one instant"
        );

        assert!(
            e.observe(listener).expect("observation").heard.is_empty(),
            "{how}"
        );
        let speech = Speech {
            act: SpeechAct::Farewell,
            text: Some(SpeechText("good day".into())),
            volume: Volume::Normal,
            to: None,
            lang: None,
            about: None,
            content: None,
        };
        e.submit(
            c,
            Intent {
                speech: Some(speech),
                ..Intent::wait()
            },
        )
        .expect("submit");
        answer(&mut e, listener);

        let mut heard = Vec::new();
        for _ in 0..2 {
            for _ in 0..50 {
                let r = e.run_until_decision(Span::std_days(1)).expect("run");
                if r.waiting.contains(&listener) {
                    break;
                }
                e.wait(c, Span::hours(1)).expect("wait");
            }
            heard.push(e.observe(listener).expect("observation").heard.len());
            e.wait(listener, Span::minutes(10)).expect("wait");
        }
        assert_eq!(heard, [1, 0], "{how}: heard once");
        e.run_until_decision(Span::ZERO).expect("run");
        let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
        let again = Engine::open(e.into_store(), None).expect("the save opens");
        assert_eq!(
            (again.fingerprint().expect("fingerprint"), again.now()),
            (fp, at),
            "{how}"
        );
    }
}

/// The result of an act is shown at the next decision and not again after a wait, a deferral or a
/// time on the autopilot. Live and on replay.
#[test]
fn a_result_is_not_shown_again_after_a_wait_or_habit() {
    type Hand = fn(&mut Engine<MemStore>, ControllerId);
    let hands: [(&str, Hand); 3] = [
        ("wait", |e, c| e.wait(c, Span::minutes(10)).expect("wait")),
        ("defer", |e, c| e.defer(c).expect("defer")),
        ("autopilot", |e, c| {
            e.set_autopilot(c, true).expect("on");
            e.run_until_decision(Span::hours(1)).expect("run");
            e.set_autopilot(c, false).expect("off");
        }),
    ];
    for (how, hand) in hands {
        let (mut e, head) = world();
        let c = e.attach(head, ControlMode::External).expect("attach");
        let obs = e.observe(c).expect("observation");
        let go = obs
            .menu
            .iter()
            .find(|m| m.verb.as_str() == "go" && m.target.is_some());
        e.submit(c, Intent::pick(go.expect("an exit").id))
            .expect("submit");
        e.run_until_decision(Span::std_days(1)).expect("run");
        assert_eq!(e.waiting(), vec![c], "{how}");
        assert_eq!(
            e.observe(c).expect("observation").results.len(),
            1,
            "{how}: told once"
        );

        hand(&mut e, c);
        e.run_until_decision(Span::std_days(2)).expect("run");
        assert_eq!(e.waiting(), vec![c], "{how}");
        let results = e.observe(c).expect("observation").results;
        assert!(results.is_empty(), "{how}: {results:?}");

        e.run_until_decision(Span::ZERO).expect("run");
        let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
        let again = Engine::open(e.into_store(), None).expect("the save opens");
        assert_eq!(
            (again.fingerprint().expect("fingerprint"), again.now()),
            (fp, at),
            "{how}"
        );
    }
}

/// What the controller was not shown yet outlives the deferrals of `advance`: the refused walk is told at
/// his next look, once.
#[test]
fn a_result_nobody_saw_outlives_an_advance() {
    use we_contracts::control::Frame;
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    let walk = Frame {
        class: we_contracts::keys::ClassId::new("motion.walk").unwrap(),
        roles: Default::default(),
        amount: None,
        topic: None,
        due_days: None,
    };
    e.submit(
        c,
        Intent {
            choice: Choice::Free(walk),
            ..Intent::wait()
        },
    )
    .expect("submit");
    let deferred = e.advance(Span::minutes(90)).expect("advance").deferred;
    assert!(deferred > 0, "the set-up: a deferral on the way");
    e.run_until_decision(Span::std_days(1)).expect("run");
    assert_eq!(e.waiting(), vec![c]);
    let results = e.observe(c).expect("observation").results;
    assert!(
        matches!(&results[..], [r] if r.verb.as_str() == "motion.walk"),
        "{results:?}"
    );

    e.advance(Span::minutes(90)).expect("advance");
    e.run_until_decision(Span::std_days(1)).expect("run");
    let results = e.observe(c).expect("observation").results;
    assert!(results.is_empty(), "{results:?}");
    e.run_until_decision(Span::ZERO).expect("run");
    let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
    let again = Engine::open(e.into_store(), None).expect("the save opens");
    assert_eq!(
        (again.fingerprint().expect("fingerprint"), again.now()),
        (fp, at)
    );
}

/// A moment that brings the person nothing new does not repeat what the moment before it brought.
#[test]
fn a_quiet_moment_does_not_repeat_the_last_result() {
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    open_alone(&mut e, head);
    e.run_until_decision(Span::ZERO).expect("run");
    let obs = e.observe(c).expect("observation");
    let draw = obs
        .menu
        .iter()
        .find(|m| m.verb.as_str() == "draw")
        .expect("something of his to take in the hand");
    e.submit(c, Intent::pick(draw.id)).expect("submit");
    e.run_until_decision(Span::minutes(1)).expect("run");
    assert_eq!(e.waiting(), vec![c]);
    assert_eq!(
        e.observe(c).expect("observation").results.len(),
        1,
        "told once"
    );

    e.submit(c, Intent::wait()).expect("submit");
    e.run_until_decision(Span::minutes(1)).expect("run");
    assert_eq!(e.waiting(), vec![c]);
    assert_eq!(e.scenes.len(), 1, "still in the scene");
    let results = e.observe(c).expect("observation").results;
    assert!(results.is_empty(), "{results:?}");
}

/// Two scripted controllers due at one instant: the first leaves his scene to the place where
/// the second stands. The second looks after the first has set out (he walks, so he is not there yet), live and on
/// replay.
#[test]
fn a_scripted_controller_looks_after_the_decision_before_his_has_settled() {
    // Where the exit leads: a dry run of the same world.
    let (mut dry, head) = world();
    let c = dry.attach(head, ControlMode::External).expect("attach");
    open_alone(&mut dry, head);
    dry.run_until_decision(Span::ZERO).expect("run");
    let id = first_exit(&dry.observe(c).expect("observation"));
    let to = match dry.sessions[&c]
        .menu
        .iter()
        .find(|m| m.id == id)
        .map(|m| &m.kind)
    {
        Some(MenuKind::Leave { to }) => *to,
        other => panic!("the exit row is {other:?}"),
    };

    for then in [Decision::Defer, Decision::Wait(Span::minutes(90))] {
        let (mut e, first) = world();
        let second = e
            .candidates(&BodyFilter::default())
            .into_iter()
            .map(|x| x.person)
            .find(|p| *p != first)
            .expect("a second person");
        // He stands there, free now. No input does this: the snapshot of `close` keeps it.
        assert!(crate::engine::put(&mut e.st, ActorId::Person(second), to));
        let now = e.st.now.minute().0;
        let p = e.st.people.get_mut(second).expect("the second person");
        let old = std::mem::replace(&mut p.plan.busy_until, now);
        e.st.schedule_wake(second, Some(old));
        e.close().expect("snapshot");

        let script = |leave| {
            Box::new(Script {
                leave,
                then: then.clone(),
            })
        };
        let c1 = e
            .attach(first, ControlMode::Scripted(script(true)))
            .expect("attach");
        let c2 = e
            .attach(second, ControlMode::Scripted(script(false)))
            .expect("attach");
        open_alone(&mut e, first);
        e.run_until_decision(Span::ZERO).expect("run");

        assert_eq!(e.st.whereabouts.bound_for(ActorId::Person(first)), Some(to));
        let log = e.god().events_of::<WorldEvent>().expect("log");
        let left = log.iter().position(
            |w| matches!(w, WorldEvent::ActorLeft { actor, .. } if *actor == ActorId::Person(first)),
        );
        let looked = log
            .iter()
            .position(|w| matches!(w, WorldEvent::Observed { controller } if *controller == c2));
        assert!(
            left.is_some() && looked.is_some() && left < looked,
            "{then:?}: the second looked before the first had left: {left:?} {looked:?}"
        );
        let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
        let mut again = Engine::open(e.into_store(), None).expect("the save opens");
        // Reopened sessions have lost their in-process controllers; that mark is state.
        again.reattach(c1, script(false)).expect("reattach");
        again.reattach(c2, script(false)).expect("reattach");
        assert_eq!(
            (again.fingerprint().expect("fingerprint"), again.now()),
            (fp, at),
            "{then:?}"
        );
    }
}

/// The stages change exactly at 12, 18 and 55 standard years.
#[test]
fn life_stages_cover_the_line() {
    for (age, want) in [
        (0.0, "child"),
        (11.9, "child"),
        (12.0, "teen"),
        (15.0, "teen"),
        (17.9, "teen"),
        (18.0, "adult"),
        (30.0, "adult"),
        (54.9, "adult"),
        (55.0, "elder"),
        (75.0, "elder"),
    ] {
        assert_eq!(life_stage(&PersonKind::human(), age), want, "age {age}");
    }
}

/// Persons of a native species live by its own timing, and so does their life stage: in a world led by a
/// species that is not adult at 40, nobody of 40 is told to be an adult.
#[test]
fn people_of_a_native_species_have_the_life_stages_of_their_own_timing() {
    // The Neolithic needs no fire: a spec every species can meet.
    let spec = GenesisSpec {
        persons: 40,
        tech: Some(TechTier::Neolithic),
        ..GenesisSpec::default()
    };
    let cfg = EngineConfig {
        cosmos_subdiv: 2,
        tech: Default::default(),
        ..EngineConfig::default()
    };
    // The seed is pinned: a search builds a world per seed and took most of an hour.
    let seed = WorldSeed(74);
    let e = Engine::genesis(seed, &spec, cfg, MemStore::new()).unwrap();
    let head = e.st.people.get(e.info().head.unwrap()).unwrap();
    let id = head.core.species.unwrap();
    let model = e.or.model.clone().unwrap();
    let bio = model.biosphere.as_ref().unwrap();
    let timing = timing_of(bio.species(id).unwrap());
    let at_40 = LIFE_STAGES[timing.stage_index(40.0).min(3)];
    assert_ne!(
        at_40, "adult",
        "the lead species of {seed:?} is adult at 40: pin a seed where it is not"
    );
    let kind = we_sim::life::kind_or_human(&e.or, Some(id));
    assert_eq!(life_stage(&kind, 40.0), at_40);
    let people = e.candidates(&BodyFilter::default());
    assert!(!people.is_empty());
    let mut moved = 0;
    for x in &people {
        // A household of the roster is of one of the species counted in its settlement, that of genesis of the lead one.
        let natural = &e.st.people.get(x.person).unwrap().core.natural;
        if !natural.contains(".hh.") {
            assert_eq!(x.species, Some(id), "{natural}");
        }
        let own = x
            .species
            .and_then(|s| bio.species(s))
            .expect("a species of this planet");
        let want = LIFE_STAGES[timing_of(own).stage_index(x.age_years).min(3)];
        assert_eq!(x.life_stage, want, "{x:?}");
        moved += usize::from(life_stage(&PersonKind::human(), x.age_years) != want);
    }
    // Not vacuous: the human timing would give some of these people another stage.
    assert!(
        moved > 0,
        "{timing:?} agrees with the human timing on all of {people:?}"
    );
    // The head of a household with children at home is an adult of his kind.
    let heads: Vec<&Embodiable> = people
        .iter()
        .filter(|x| {
            let natural = &e.st.people.get(x.person).unwrap().core.natural;
            natural.strip_suffix(".head").is_some_and(|hh| {
                let kid = format!("{hh}.child.");
                e.st.people
                    .iter()
                    .any(|(_, p)| p.core.natural.starts_with(&kid))
            })
        })
        .collect();
    assert!(
        heads
            .iter()
            .all(|x| matches!(x.life_stage.as_str(), "adult" | "elder")),
        "{heads:?}"
    );
}

// ---- who decides, and when an input is durable -------------------------------------------------

/// The record gives the same world as the one that wrote it. Nothing is closed first: every input is durable
/// when it returns.
fn same_from_the_record(e: Engine<MemStore>, what: &str) {
    let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
    let again = Engine::open(e.into_store(), None).expect("the save opens");
    assert_eq!(
        (again.fingerprint().expect("fingerprint"), again.now()),
        (fp, at),
        "{what}"
    );
}

/// The world rows so far, also those that wait for their commit: the inner functions called here end with none.
fn rows(e: &Engine<MemStore>) -> Vec<WorldEvent> {
    use we_core::record::RowBody;
    let mut out = e.god().events_of::<WorldEvent>().expect("log");
    out.extend(e.record.pending_rows().iter().filter_map(|(_, b)| match b {
        RowBody::Event(ev) => ev.decode::<WorldEvent>().expect("a row"),
        _ => None,
    }));
    out
}

fn long_skips(e: &Engine<MemStore>) -> usize {
    rows(e)
        .iter()
        .filter(|w| matches!(w, WorldEvent::LongSkip { .. }))
        .count()
}

fn busy_until(e: &Engine<MemStore>, who: PersonId) -> i64 {
    e.st.people.get(who).expect("a person").plan.busy_until
}

/// `who` is awake, rested and has slept long ago enough to stay so.
fn awake(e: &mut Engine<MemStore>, who: PersonId) {
    let b =
        e.st.people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .expect("a body");
    let now = b.now_min();
    b.needs.sleep = we_body::needs::SleepAnchor::awake(now, 0.1);
}

/// Puts `here` at `place`, awake, and everybody else to the field, where no talk of the houses is heard.
fn only_at(e: &mut Engine<MemStore>, place: PlaceId, here: &[PersonId]) {
    let all: Vec<PersonId> = e.st.people.iter().map(|(p, _)| p).collect();
    let field = home_graph(e, here[0]).keys["field"];
    for p in all {
        let to = if here.contains(&p) { place } else { field };
        assert!(crate::engine::put(&mut e.st, ActorId::Person(p), to));
    }
    for p in here {
        awake(e, *p);
    }
}

fn home_graph(e: &Engine<MemStore>, who: PersonId) -> &crate::places::SiteGraph {
    &e.graphs[&e.st.people.get(who).expect("a person").core.site]
}

/// People of the world other than `who`, by id.
fn others(e: &Engine<MemStore>, who: PersonId) -> Vec<PersonId> {
    crate::scene::fixture::people(e)
        .into_iter()
        .filter(|p| *p != who)
        .collect()
}

/// Forty days from a decision point he deferred: he is asked again after his hour, and no skip was opened.
#[test]
fn a_deferral_does_not_open_the_long_skip() {
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    let from = e.now();
    e.defer(c).expect("defer");
    e.run_until_decision(Span::std_days(40)).expect("run");
    let gone = e.now().since(from).as_minutes_floor();
    assert!((60..24 * 60).contains(&gone), "asked after {gone} minutes");
    assert_eq!(e.waiting(), vec![c]);
    assert_eq!(long_skips(&e), 0);
    same_from_the_record(e, "a deferral");
}

/// One gate for all: whoever is asked, waits or is deferred lives the days; only a standing autopilot
/// opens the skip.
#[test]
fn only_a_standing_autopilot_opens_the_long_skip() {
    type Before = fn(&mut Engine<MemStore>, ControllerId);
    let cases: [(&str, Before, usize); 4] = [
        ("free", |_, _| {}, 0),
        (
            "waiting",
            |e, c| e.wait(c, Span::minutes(1)).expect("wait"),
            0,
        ),
        ("deferred", |e, c| e.defer(c).expect("defer"), 0),
        ("autopilot", |e, c| e.set_autopilot(c, true).expect("on"), 1),
    ];
    for (how, before, skips) in cases {
        let (mut e, head) = world();
        // Two days are a long skip already: only the gate is asked here.
        e.cfg.skip_threshold_days = 1;
        // Nobody dies of age in these days.
        e.st.people.get_mut(head).expect("the head").core.dies = Instant::MAX;
        e.save_point().expect("a save point");
        let c = e.attach(head, ControlMode::External).expect("attach");
        let from = e.now();
        before(&mut e, c);
        let r = e.advance(Span::std_days(2)).expect("advance");
        assert_eq!(long_skips(&e), skips, "{how}");
        if e.st.people.get(head).expect("the head").core.alive {
            assert_eq!(e.now().since(from).as_minutes_floor(), 2 * 1440, "{how}");
            assert_eq!(r.deferred > 0, skips == 0, "{how}");
        }
        same_from_the_record(e, how);
    }
}

/// On the autopilot nobody is asked, so nobody can answer: `wait` and `defer` are refused and change nothing.
#[test]
fn a_deferral_leaves_the_autopilot_alone() {
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    e.set_autopilot(c, true).expect("on");
    let before = rows(&e).len();
    assert!(matches!(e.defer(c), Err(ControlError::OnAutopilot(_))));
    assert!(matches!(
        e.wait(c, Span::minutes(5)),
        Err(ControlError::OnAutopilot(_))
    ));
    assert_eq!(rows(&e).len(), before);
    assert_eq!(e.sessions()[0].mode, SessionMode::Autopilot);
    let from = e.now();
    e.run_until_decision(Span::hours(3)).expect("run");
    assert_eq!(e.now().since(from), Span::hours(3));
    assert!(e.sessions[&c].autopilot);
    same_from_the_record(e, "autopilot");
}

/// Who was not asked cannot answer; a wait is not shortened by a second one.
#[test]
fn who_is_not_asked_does_not_answer() {
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    let from = e.now().minute().0;
    e.wait(c, Span::minutes(360)).expect("wait");
    let (before, tick) = (rows(&e).len(), e.sessions[&c].tick);
    assert!(matches!(
        e.wait(c, Span::minutes(5)),
        Err(ControlError::NotAsked(_))
    ));
    assert!(matches!(e.defer(c), Err(ControlError::NotAsked(_))));
    assert_eq!(
        (busy_until(&e, head), e.sessions[&c].tick),
        (from + 360, tick)
    );
    assert_eq!(rows(&e).len(), before);
    e.run_until_decision(Span::std_days(1)).expect("run");
    assert_eq!((e.waiting(), e.now().minute().0), (vec![c], from + 360));

    e.st.people.get_mut(head).expect("the head").core.alive = false;
    assert!(matches!(
        e.wait(c, Span::minutes(5)),
        Err(ControlError::Died(_))
    ));
    assert!(matches!(e.defer(c), Err(ControlError::Died(_))));
}

/// Every input is in the record when it returns: the world opened from the store is the world that was left.
#[test]
fn an_input_is_durable_when_it_returns() {
    type Input = fn(&mut Engine<MemStore>, ControllerId);
    let inputs: [(&str, Input); 5] = [
        ("attach", |_, _| {}),
        ("wait", |e, c| e.wait(c, Span::minutes(480)).expect("wait")),
        ("defer", |e, c| e.defer(c).expect("defer")),
        ("autopilot", |e, c| e.set_autopilot(c, true).expect("on")),
        ("detach", |e, c| e.detach(c).expect("detach")),
    ];
    for (how, input) in inputs {
        let (mut e, head) = world();
        let c = e.attach(head, ControlMode::External).expect("attach");
        let from = e.now().minute().0;
        input(&mut e, c);
        assert_eq!(e.record.pending(), 0, "{how}: rows wait for a commit");
        let fp = e.fingerprint().expect("fingerprint");
        let again = Engine::open(e.into_store(), None).expect("the save opens");
        assert_eq!(again.fingerprint().expect("fingerprint"), fp, "{how}");
        assert_eq!(
            again.person_of(c),
            (how != "detach").then_some(head),
            "{how}"
        );
        if how == "wait" {
            assert_eq!(busy_until(&again, head), from + 480);
        }
    }
}

/// Every open session is listed with who decides for its person now.
#[test]
fn the_sessions_tell_who_decides() {
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    let mode = |e: &Engine<MemStore>| {
        let all = e.sessions();
        assert_eq!((all.len(), all[0].controller, all[0].person), (1, c, head));
        (all[0].mode, all[0].died)
    };
    assert_eq!(mode(&e), (SessionMode::External, false));
    e.defer(c).expect("defer");
    assert_eq!(mode(&e), (SessionMode::Deferred, false));
    e.set_autopilot(c, true).expect("on");
    assert_eq!(mode(&e), (SessionMode::Autopilot, false));
    e.set_autopilot(c, false).expect("off");
    let then = Decision::Wait(Span::hours(1));
    e.reattach(c, Box::new(Script { leave: false, then }))
        .expect("reattach");
    assert_eq!(mode(&e), (SessionMode::Scripted, false));
    e.st.people.get_mut(head).expect("the head").core.alive = false;
    assert_eq!(mode(&e), (SessionMode::Scripted, true));
    e.detach(c).expect("detach");
    assert!(e.sessions().is_empty());
}

/// Who has fainted decides nothing until he comes to: no question, no answer, no word and no step.
#[test]
fn the_unconscious_are_not_asked() {
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    let b =
        e.st.people
            .get_mut(head)
            .and_then(|p| p.body.as_mut())
            .expect("a body");
    b.vit.loc_cause = Some(we_body::types::LocCause::Shock);
    b.vit.unconscious_s = 0.0;
    e.save_point().expect("a save point");
    let (from, before) = (e.now(), rows(&e).len());
    let place = e.st.whereabouts.bound_for(ActorId::Person(head));

    assert!(e.waiting().is_empty());
    assert_eq!(
        e.submit(c, Intent::wait()).expect("submit"),
        vec![IntentIssue::Stale]
    );
    assert!(matches!(
        e.wait(c, Span::minutes(5)),
        Err(ControlError::NotAsked(_))
    ));
    assert_eq!(rows(&e).len(), before, "nothing was done or said");
    assert_eq!(e.st.whereabouts.bound_for(ActorId::Person(head)), place);

    // A shock without a loss of blood is over in seconds, and the clock is looked at every minute.
    e.run_until_decision(Span::hours(1)).expect("run");
    assert_eq!(e.waiting(), vec![c]);
    assert_eq!(e.now().since(from), Span::minutes(1));
    same_from_the_record(e, "a faint");
}

/// A prisoner is offered no way out and gets none by asking: by the menu, by a row put there by hand and by
/// a free act. Set free, he walks.
#[test]
fn a_prisoner_does_not_walk_out() {
    use we_contracts::control::{EntityRef, Frame, Handle};
    use we_contracts::keys::ClassId;
    use we_contracts::scales::Role;
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    let now = e.now();
    let home = home_graph(&e, head).home_of[&head];
    let to = home_graph(&e, head).way_off(home).expect("a street");
    assert!(crate::engine::put(&mut e.st, ActorId::Person(head), home));
    e.st.society
        .captives
        .insert(head, we_sim::law::law_custody(head, now));
    e.save_point().expect("a save point");
    let goes = |e: &mut Engine<MemStore>| {
        let obs = e.observe(c).expect("observation");
        (
            obs.menu.iter().any(|m| m.verb.as_str() == "go"),
            obs.me.custody.is_some(),
        )
    };
    assert_eq!(goes(&mut e), (false, true));

    let s = e.sessions.get_mut(&c).expect("the session");
    let place = EntityRef::Place(Handle(s.handle(HKey::Place(to))));
    s.menu = vec![MenuEntry {
        id: MoveId(77),
        kind: MenuKind::Go { to },
    }];
    let walk = Frame {
        class: ClassId::new("motion.walk").expect("class"),
        roles: [(Role::Destination, place)].into_iter().collect(),
        amount: None,
        topic: None,
        due_days: None,
    };
    for intent in [
        Intent::pick(MoveId(77)),
        Intent {
            choice: Choice::Free(walk),
            ..Intent::wait()
        },
    ] {
        e.apply_intent(c, &intent, &[]);
        let last = e.sessions[&c].inbox.results.last().expect("a result");
        assert_eq!(
            (last.feel, last.refusal),
            (Feel::Refused, Some(RefuseReason::LawCustody)),
            "{intent:?}"
        );
        assert_eq!(
            e.st.whereabouts.bound_for(ActorId::Person(head)),
            Some(home)
        );
        assert_eq!(busy_until(&e, head), now.minute().0 + 1);
    }

    let held = e.st.society.captives.remove(&head).expect("the captive");
    let free = we_sim::law::release(held, "test", now).expect("released");
    e.st.society.captives.insert(head, free);
    e.st.people.get_mut(head).expect("the head").plan.busy_until = now.minute().0;
    assert_eq!(goes(&mut e), (true, false));
    let obs = e.observe(c).expect("observation");
    let go = obs
        .menu
        .iter()
        .find(|m| m.verb.as_str() == "go")
        .expect("a way out")
        .id;
    e.submit(c, Intent::pick(go)).expect("submit");
    assert_eq!(e.st.whereabouts.bound_for(ActorId::Person(head)), Some(to));
}

/// Who is held fast by another goes nowhere, feels the hand, and is told why; let go, he may leave.
#[test]
fn who_is_held_fast_does_not_go() {
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let (home, street) = {
        let g = home_graph(&e, head);
        (g.home_of[&head], g.street)
    };
    only_at(&mut e, home, &[head, other]);
    let c = e.attach(head, ControlMode::External).expect("attach");
    let (me, holder) = (ActorId::Person(head), ActorId::Person(other));
    e.st.marks.grabs.insert((holder, me));
    assert_eq!(
        we_sim::marks::held_fast(&e.st, head, e.st.now),
        Some(holder)
    );
    let obs = e.observe(c).expect("observation");
    assert!(!obs.menu.iter().any(|m| m.verb.as_str() == "go"));
    let grab = obs
        .felt
        .iter()
        .find(|f| f.kind == we_contracts::scales::FeltKind::Grab);
    assert!(grab.expect("he feels the hand").from.is_some());

    e.sessions.get_mut(&c).expect("the session").menu = vec![MenuEntry {
        id: MoveId(77),
        kind: MenuKind::Go { to: street },
    }];
    e.apply_intent(c, &Intent::pick(MoveId(77)), &[]);
    let last = e.sessions[&c].inbox.results.last().expect("a result");
    assert_eq!(
        (last.feel, last.refusal),
        (Feel::Refused, Some(RefuseReason::BodyHeld))
    );
    assert_eq!(e.st.whereabouts.bound_for(me), Some(home));

    let now = e.st.now;
    e.st.end_contacts(holder, now);
    let from = e.now();
    let minutes = e.set_out(head, street, from).expect("the way is free");
    assert_eq!(e.st.whereabouts.bound_for(me), Some(street));
    assert_eq!(busy_until(&e, head), from.minute().0 + minutes);
}

/// Who is held by a session is not offered to another, whoever decides for him now.
#[test]
fn the_taken_are_not_offered() {
    let (mut e, head) = world();
    let count = |e: &Engine<MemStore>| e.candidates(&BodyFilter::default()).len();
    let n = count(&e);
    let c = e.attach(head, ControlMode::External).expect("attach");
    assert_eq!(count(&e), n - 1);
    e.defer(c).expect("defer");
    assert_eq!(count(&e), n - 1, "deferred");
    e.set_autopilot(c, true).expect("on");
    assert_eq!(count(&e), n - 1, "autopilot");
    e.detach(c).expect("detach");
    assert_eq!(count(&e), n);
}

fn heard_row(text: &str, at: Instant) -> crate::scene::HeardRaw {
    use we_contracts::scales::HearLevel;
    crate::scene::HeardRaw {
        from: None,
        item: we_contracts::control::HeardItem {
            from: None,
            level: HearLevel::Words,
            act: None,
            text: Some(SpeechText(text.into())),
            lang: None,
            sound: None,
            bearing: None,
            volume: None,
            to_me: false,
            ago_min: None,
            channel: None,
        },
        at,
    }
}

/// What a moment brings joins what he was not shown yet, and an inbox keeps its newest rows.
#[test]
fn an_inbox_keeps_what_was_not_shown() {
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    let at = e.now();
    let of = |texts: &[String]| Inbox {
        heard: texts.iter().map(|t| heard_row(t, at)).collect(),
        ..Inbox::default()
    };
    let texts = |s: &Session| -> Vec<String> {
        s.inbox
            .heard
            .iter()
            .map(|h| h.item.text.clone().expect("words").0)
            .collect()
    };
    let many = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
    let new = e.sessions[&c].clone();

    let mut s = new.clone();
    s.deliver(of(&["a".into()]));
    s.shown = [1, 0, 0];
    s.deliver(of(&["b".into(), "c".into()]));
    assert_eq!(texts(&s), ["a", "b", "c"]);
    s.decided();
    assert_eq!(texts(&s), ["b", "c"]);

    let mut s = new.clone();
    s.deliver(of(&many(40)));
    assert_eq!(
        (s.inbox.heard.len(), texts(&s)[0].as_str()),
        (INBOX_KEPT, "8")
    );

    let mut s = new;
    s.deliver(of(&many(5)));
    s.shown = [5, 0, 0];
    s.deliver(of(&many(40)));
    assert_eq!((s.inbox.heard.len(), s.shown[0]), (INBOX_KEPT, 0));
}

/// The time he lived without his controller is told once, with what he did and what it cost him.
#[test]
fn time_lived_by_habit_is_told() {
    use we_contracts::scales::CostClass;
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    let coins = |e: &Engine<MemStore>| e.st.people.get(head).expect("the head").econ.wallet.cash.0;
    let (from, had) = (e.now(), coins(&e));
    assert!(
        e.observe(c).expect("observation").lived.is_none(),
        "nothing to tell yet"
    );
    e.advance(Span::hours(3)).expect("advance");
    e.run_until_decision(Span::std_days(1)).expect("run");
    let lived = e
        .observe(c)
        .expect("observation")
        .lived
        .expect("an account");
    let gone = e.now().since(from).as_minutes_floor() as f64;
    assert_eq!(lived.took, crate::stage::cost_class(gone));
    assert_eq!(lived.coins, coins(&e) - had);
    let mut acts: BTreeMap<VerbKey, u32> = BTreeMap::new();
    for ev in e.god().events_of::<SimEvent>().expect("log") {
        if let SimEvent::Action {
            actor,
            verb,
            done: true,
            start,
            ..
        } = ev
        {
            if actor == ActorId::Person(head) && start >= from {
                *acts.entry(verb).or_insert(0) += 1;
            }
        }
    }
    let told: BTreeMap<VerbKey, u32> = lived
        .acts
        .iter()
        .map(|a| (a.verb.clone(), a.times))
        .collect();
    assert_eq!(told, acts);
    assert_eq!(
        e.observe(c).expect("observation").lived,
        Some(lived),
        "the same at one point"
    );

    e.wait(c, Span::minutes(10)).expect("wait");
    e.run_until_decision(Span::std_days(1)).expect("run");
    let gone = e.observe(c).expect("observation").lived;
    assert!(
        gone.is_none_or(|l| l.slept.is_some() && l.acts.is_empty()),
        "told once"
    );

    e.set_autopilot(c, true).expect("on");
    e.run_until_decision(Span::std_days(2)).expect("run");
    e.set_autopilot(c, false).expect("off");
    e.run_until_decision(Span::std_days(1)).expect("run");
    if e.waiting() == [c] {
        let lived = e
            .observe(c)
            .expect("observation")
            .lived
            .expect("an account");
        assert!(
            lived.took >= CostClass::Hours && !lived.acts.is_empty(),
            "{lived:?}"
        );
    }
    same_from_the_record(e, "the account");
}

// ---- what comes back of an intent --------------------------------------------------------------

/// A verb its handler refuses says why, and the reason is no gap.
#[test]
fn a_refused_verb_tells_its_reason() {
    let (mut e, head) = world();
    let c = e.attach(head, ControlMode::External).expect("attach");
    e.sessions.get_mut(&c).expect("the session").menu = vec![MenuEntry {
        id: MoveId(77),
        kind: MenuKind::World {
            verb: "take".into(),
            target: None,
        },
    }];
    e.apply_intent(c, &Intent::pick(MoveId(77)), &[]);
    let results = &e.sessions[&c].inbox.results;
    assert_eq!(results.len(), 1);
    assert_eq!(
        (
            results[0].verb.as_str(),
            results[0].feel,
            results[0].refusal
        ),
        ("take", Feel::Refused, Some(RefuseReason::ThingNone))
    );
    assert!(!e
        .st
        .gaps
        .seen()
        .any(|(k, _)| k.as_str() == "world.control.refusal_code"));
}

/// A choice nobody offered becomes a wait, and he is told so; a wait he chose himself has no row.
#[test]
fn a_choice_that_became_a_wait_is_told() {
    for (intent, told) in [(Intent::pick(MoveId(999)), true), (Intent::wait(), false)] {
        let (mut e, head) = world();
        let c = e.attach(head, ControlMode::External).expect("attach");
        let from = e.now().minute().0;
        e.submit(c, intent).expect("submit");
        assert_eq!(
            busy_until(&e, head),
            from + i64::from(e.cfg.scene.wait_min.max(1))
        );
        let results = &e.sessions[&c].inbox.results;
        if told {
            assert_eq!(results.len(), 1);
            assert_eq!(
                (results[0].verb.as_str(), results[0].feel),
                ("wait", Feel::Refused)
            );
            assert_eq!(results[0].issues, vec![IntentIssue::NoMove]);
        } else {
            assert!(results.is_empty(), "{results:?}");
        }
        same_from_the_record(e, "a wait");
    }
}

/// A gesture outside a scene is seen by who stands there, in its minute and not later.
#[test]
fn a_nod_is_seen_in_its_minute() {
    use we_contracts::control::Gesture;
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let street = home_graph(&e, head).street;
    only_at(&mut e, street, &[head, other]);
    e.or.bare_lux = Some(10_000.0);
    let c = e.attach(head, ControlMode::External).expect("attach");
    let d = e.attach(other, ControlMode::External).expect("attach");
    let nod = Gesture {
        kind: GestureKind::Nod,
        toward: None,
    };
    e.apply_intent(
        c,
        &Intent {
            gesture: Some(nod),
            ..Intent::wait()
        },
        &[],
    );
    let made: Vec<GestureKind> = e.st.marks.signals.iter().map(|s| s.gesture).collect();
    assert_eq!(made, vec![GestureKind::Nod]);
    let seen = |e: &mut Engine<MemStore>| {
        let mut s = e.sessions[&d].clone();
        let obs = e.build_observation(&mut s).expect("observation");
        obs.seen.iter().find_map(|x| x.gesture)
    };
    assert_eq!(seen(&mut e), Some(GestureKind::Nod));
    e.st.now = e.st.now.saturating_add(Span::minutes(2));
    assert_eq!(seen(&mut e), None);
}

/// What the world does to him or his country is told once, in its order, and only to him it concerns.
#[test]
fn news_are_told_once_to_whom_they_concern() {
    use we_contracts::effect::Party;
    use we_mind::events::{MindEvent, WorkIncident};
    use we_mind::person::work::WorkEvent;
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let c = e.attach(head, ControlMode::External).expect("attach");
    let d = e.attach(other, ControlMode::External).expect("attach");
    let (at, boss) = (e.now(), Party::Person(other));
    let work = |event| SimEvent::Mind(MindEvent::WorkIncident(WorkIncident { event }));
    let evs = [
        work(WorkEvent::Late {
            who: head,
            hirer: boss,
            minutes: 60,
        }),
        work(WorkEvent::Displeasure {
            boss,
            who: head,
            minutes: 60,
        }),
        work(WorkEvent::Warning {
            who: head,
            strikes: 1,
        }),
    ];
    e.note_news(evs.iter().map(|x| (at, x)));
    let news = e.observe(c).expect("observation").news;
    assert!(news.iter().all(|n| n.days_ago == 0));
    let what: Vec<NewsKind> = news.into_iter().map(|n| n.what).collect();
    assert_eq!(
        what,
        vec![
            NewsKind::WorkLate { minutes: 60 },
            NewsKind::WorkWarned { strikes: 1 },
        ]
    );
    assert!(
        e.sessions[&d].news.is_empty(),
        "the boss is told nothing of it"
    );
    e.wait(c, Span::minutes(10)).expect("wait");
    assert!(e.sessions[&c].news.is_empty(), "told once");

    // A war concerns everybody of the settlement; the oldest news go when nobody looks.
    let site = e.st.people.get(head).expect("the head").core.site;
    let war = SimEvent::WarEnded {
        site,
        enemy: we_contracts::keys::PolityId(7),
    };
    e.note_news(std::iter::repeat_n((at, &war), 40));
    for x in [c, d] {
        assert_eq!(e.sessions[&x].news.len(), NEWS_MAX);
        assert!(e.sessions[&x]
            .news
            .iter()
            .all(|n| n.what == NewsKind::WarEnded));
    }
}

// ---- words outside a scene ---------------------------------------------------------------------

/// The lines said so far: speaker and listeners.
fn said(e: &Engine<MemStore>) -> Vec<(PersonId, u32)> {
    rows(e)
        .iter()
        .filter_map(|w| match w {
            WorldEvent::Said {
                speaker, listeners, ..
            } => Some((*speaker, *listeners)),
            _ => None,
        })
        .collect()
}

fn to_him(who: PersonId) -> we_contracts::scene::Addressee {
    we_contracts::scene::Addressee::Person(ActorId::Person(who))
}

/// An engine-run person who is asked answers at once, and the wait of the asker lasts a minute, not the
/// whole wait.
#[test]
fn who_is_asked_answers_and_the_wait_is_short() {
    use we_contracts::scales::{HearLevel, SpeechAct};
    let (mut e, head) = world();
    let wife = others(&e, head)[0];
    let home = home_graph(&e, head).home_of[&head];
    only_at(&mut e, home, &[head, wife]);
    let c = e.attach(head, ControlMode::External).expect("attach");
    awake(&mut e, wife);
    let from = e.now().minute().0;
    let text = SpeechText("where is the bread".into());
    e.say_daily(
        head,
        &text,
        Volume::Normal,
        SpeechAct::Question,
        Some(&to_him(wife)),
        None,
    );
    assert_eq!(said(&e), vec![(head, 1), (wife, 1)]);
    let heard = &e.sessions[&c].inbox.heard;
    assert_eq!(heard.len(), 1, "{heard:?}");
    let item = &heard[0].item;
    assert_eq!(
        (item.level, item.act, item.to_me),
        (HearLevel::Words, Some(SpeechAct::Answer), true)
    );

    e.apply_intent(c, &Intent::wait(), &[]);
    assert_eq!(busy_until(&e, head), from + 1);
    // A wait nobody spoke into lasts as long as it is.
    let later = e.st.now.saturating_add(Span::minutes(1));
    e.st.now = later;
    assert_eq!(e.begin_wait(c, 480), 480);
    assert!(e.sessions[&c].waiting);
}

/// A whisper reaches the one it is for; what she says aloud the neighbour hears too.
#[test]
fn a_whisper_stays_private() {
    use we_contracts::scales::SpeechAct;
    let (mut e, head) = world();
    // She has the best ears: who hears worse does not make out a whisper in the open.
    let mut rest = others(&e, head);
    let at = e.st.now;
    rest.sort_by(|a, b| {
        let loss = |p: PersonId| {
            we_sim::senses::person_senses(&e.st, &e.or, p, at, true)
                .and_then(|s| s.hearing_loss_db)
                .expect("ears")
        };
        loss(*a).total_cmp(&loss(*b))
    });
    let (wife, neighbour) = (rest[0], rest[1]);
    let street = home_graph(&e, head).street;
    only_at(&mut e, street, &[head, wife, neighbour]);
    let n = e.attach(neighbour, ControlMode::External).expect("attach");
    awake(&mut e, wife);
    let text = SpeechText("come later".into());
    e.say_daily(
        head,
        &text,
        Volume::Whisper,
        SpeechAct::Question,
        Some(&to_him(wife)),
        None,
    );
    assert_eq!(said(&e), vec![(head, 1), (wife, 2)]);
    let heard = &e.sessions[&n].inbox.heard;
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!(heard[0].from, Some(ActorId::Person(wife)));
    assert!(!heard[0].item.to_me);
}

/// The dead, the unconscious and the sleeper a whisper cannot wake hear nothing.
#[test]
fn who_cannot_hear_is_no_listener() {
    use we_contracts::scales::SpeechAct;
    let (mut e, head) = world();
    let home = home_graph(&e, head).home_of[&head];
    let rest = others(&e, head);
    let (dead, faint, listener) = (rest[0], rest[1], rest[2]);
    only_at(&mut e, home, &[head, dead, faint, listener]);
    e.st.people.get_mut(dead).expect("a person").core.alive = false;
    let b =
        e.st.people
            .get_mut(faint)
            .and_then(|p| p.body.as_mut())
            .expect("a body");
    b.vit.loc_cause = Some(we_body::types::LocCause::Shock);
    let text = SpeechText("good day".into());
    e.say_daily(
        head,
        &text,
        Volume::Normal,
        SpeechAct::Statement,
        None,
        None,
    );
    assert_eq!(said(&e), vec![(head, 1)]);

    to_bed(&mut e, listener, 400, 400);
    e.say_daily(
        head,
        &text,
        Volume::Whisper,
        SpeechAct::Statement,
        Some(&to_him(listener)),
        None,
    );
    assert_eq!(said(&e).last(), Some(&(head, 0)));
    assert!(body(&e, listener).asleep());
}

/// Words meant for him end a wait; words to nobody and an act of work go on.
#[test]
fn words_meant_for_him_end_his_wait() {
    use we_contracts::scales::SpeechAct;
    for (named, works) in [(true, false), (false, false), (true, true)] {
        let (mut e, head) = world();
        let other = others(&e, head)[0];
        let home = home_graph(&e, head).home_of[&head];
        only_at(&mut e, home, &[head, other]);
        let c = e.attach(head, ControlMode::External).expect("attach");
        let from = e.now().minute().0;
        if works {
            e.busy(head, 480);
        } else {
            e.wait(c, Span::minutes(480)).expect("wait");
        }
        let to = named.then(|| to_him(head));
        let text = SpeechText("are you there".into());
        e.say_daily(
            other,
            &text,
            Volume::Normal,
            SpeechAct::Question,
            to.as_ref(),
            None,
        );
        let ended = named && !works;
        assert_eq!(
            busy_until(&e, head),
            from + if ended { 0 } else { 480 },
            "{named} {works}"
        );
        assert_eq!(e.waiting() == [c], ended);
        assert_eq!(e.sessions[&c].inbox.heard.len(), 1);
        assert_eq!(e.sessions[&c].inbox.heard[0].item.to_me, named);
    }
}

/// Who lies dead is seen, pale and still, and is no company to talk to.
#[test]
fn the_dead_are_seen_and_not_greeted() {
    use we_contracts::body::VisibleSign;
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let street = home_graph(&e, head).street;
    only_at(&mut e, street, &[head, other]);
    e.or.bare_lux = Some(10_000.0);
    let c = e.attach(head, ControlMode::External).expect("attach");
    let p = e.st.people.get_mut(other).expect("a person");
    p.core.alive = false;
    p.body.as_mut().expect("a body").vit.alive = false;
    let obs = e.observe(c).expect("observation");
    assert_eq!(obs.seen.len(), 1, "{:?}", obs.seen);
    let signs = &obs.seen[0].signs;
    assert!(
        signs.contains(&VisibleSign::Still) && signs.contains(&VisibleSign::Pale),
        "{signs:?}"
    );
    if let Decision::Act(i) = crate::policy::NpcPolicy::new(1.0).decide(&obs) {
        assert!(i.speech.is_none(), "{i:?}");
    }
}

/// Who hides from one is not in his sight and in that of others; his own voice gives him away.
#[test]
fn a_hidden_person_is_not_seen_until_he_speaks() {
    use we_contracts::scales::SpeechAct;
    let (mut e, head) = world();
    let (hider, third) = (others(&e, head)[0], others(&e, head)[1]);
    let street = home_graph(&e, head).street;
    only_at(&mut e, street, &[head, hider, third]);
    e.or.bare_lux = Some(10_000.0);
    let c = e.attach(head, ControlMode::External).expect("attach");
    let d = e.attach(third, ControlMode::External).expect("attach");
    let (me, hid) = (ActorId::Person(head), ActorId::Person(hider));
    // He has stood there for a minute, and hides now.
    e.st.now = e.st.now.saturating_add(Span::minutes(1));
    let now = e.st.now;
    e.st.marks.set_hidden(hid, Some(me), true);
    e.st.marks.hidden_since.insert(hid, now);
    let sees = |e: &mut Engine<MemStore>, x: ControllerId| {
        let mut s = e.sessions[&x].clone();
        let obs = e.build_observation(&mut s).expect("observation");
        let h = we_contracts::control::Handle(s.handle(HKey::Actor(hid)));
        obs.seen.iter().any(|p| p.who.handle() == Some(h))
    };
    assert_eq!((sees(&mut e, c), sees(&mut e, d)), (false, true));
    let text = SpeechText("here I am".into());
    e.say_daily(
        hider,
        &text,
        Volume::Normal,
        SpeechAct::Statement,
        None,
        None,
    );
    assert!(sees(&mut e, c));
}

/// Rain is heard under a roof, once, for as long as it falls; snow and dry weather are silent.
#[test]
fn rain_is_heard_at_home() {
    use we_contracts::scales::SoundKind;
    let rain = |air_c: f64, rain_mm_h: f64, snow_mm_h: f64| {
        let (mut e, head) = world();
        let home = home_graph(&e, head).home_of[&head];
        only_at(&mut e, home, &[head]);
        e.or.weather = Some(std::sync::Arc::new(crate::genesis::ConstWeather(
            we_sim::oracles::WeatherSample {
                air_c,
                rh: 0.8,
                wind_m_s: 1.0,
                cloud: 1.0,
                precip_mm_h: rain_mm_h + snow_mm_h,
                snow_mm_h,
                fog: false,
            },
        )));
        let c = e.attach(head, ControlMode::External).expect("attach");
        awake(&mut e, head);
        let heard = e.observe(c).expect("observation").heard;
        heard
            .iter()
            .filter(|h| h.sound == Some(SoundKind::Rain))
            .count()
    };
    assert_eq!(rain(10.0, 2.0, 0.0), 1);
    assert_eq!(rain(10.0, 0.0, 0.0), 0);
    assert_eq!(rain(-10.0, 0.0, 2.0), 0);
}

/// An insult is a deed: one case names the speaker, and the insulted one says so.
#[test]
fn an_insult_is_a_deed() {
    use we_contracts::effect::OffenceKind;
    use we_contracts::scales::SpeechAct;
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let home = home_graph(&e, head).home_of[&head];
    only_at(&mut e, home, &[head, other]);
    let c = e.attach(head, ControlMode::External).expect("attach");
    awake(&mut e, other);
    let cases = |e: &Engine<MemStore>| {
        let all = e.st.society.cases.iter();
        all.filter(|x| x.raw.kind == OffenceKind::Insulted && x.raw.actor == head)
            .count()
    };
    let before = cases(&e);
    let text = SpeechText("you are a coward".into());
    e.say_daily(
        head,
        &text,
        Volume::Normal,
        SpeechAct::Insult,
        Some(&to_him(other)),
        None,
    );
    // The law takes the new deeds up in its next pass.
    we_sim::law::take_new(&mut e.st);
    assert_eq!(cases(&e), before + 1);
    let heard = &e.sessions[&c].inbox.heard;
    assert_eq!(
        heard.last().and_then(|h| h.item.act),
        Some(SpeechAct::Refusal)
    );
}

/// Asked to leave for the street he says yes and goes; asked for an act of the arena he refuses; asked for
/// nothing one could do he asks back.
#[test]
fn what_is_asked_in_words_is_done_or_refused() {
    use we_contracts::scales::SpeechAct;
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let (home, street) = {
        let g = home_graph(&e, head);
        (g.home_of[&head], g.street)
    };
    let fire = AskedAct::Link {
        action: ActionId::FireSet,
        target: Target::House,
    };
    let here = AskedAct::Link {
        action: ActionId::Approach,
        target: Target::Actor(ActorId::Person(head)),
    };
    let c = e.attach(head, ControlMode::External).expect("attach");
    for (ask, answer, goes) in [
        (
            Some(AskedAct::Leave { to: street }),
            SpeechAct::Agreement,
            true,
        ),
        (Some(here), SpeechAct::Agreement, false),
        (Some(fire), SpeechAct::Refusal, false),
        (None, SpeechAct::Question, false),
    ] {
        only_at(&mut e, home, &[head, other]);
        let what = ask.clone().map(SaidWhat::Ask);
        let text = SpeechText("please do it".into());
        let to = to_him(other);
        e.say_daily(
            head,
            &text,
            Volume::Normal,
            SpeechAct::Request,
            Some(&to),
            what.as_ref(),
        );
        let heard = &e.sessions[&c].inbox.heard;
        assert_eq!(
            heard.last().and_then(|h| h.item.act),
            Some(answer),
            "{ask:?}"
        );
        let at = e.st.whereabouts.bound_for(ActorId::Person(other));
        assert_eq!(at, Some(if goes { street } else { home }), "{ask:?}");
    }
}

/// A claim of something he does not remember means nothing: the words are said, and he is told that their
/// content was not used.
#[test]
fn a_claim_he_does_not_remember_is_unused() {
    use we_contracts::control::{FactValue, Speech, SpeechContent};
    use we_contracts::keys::TopicKey;
    use we_contracts::scales::SpeechAct;
    let (mut e, head) = world();
    let home = home_graph(&e, head).home_of[&head];
    only_at(&mut e, home, &[head]);
    let c = e.attach(head, ControlMode::External).expect("attach");
    let content = SpeechContent::Claim {
        key: TopicKey::new("moon.cheese").expect("key"),
        value: FactValue::Flag(true),
    };
    let speech = Speech {
        act: SpeechAct::Statement,
        text: Some(SpeechText("the moon is cheese".into())),
        volume: Volume::Normal,
        to: None,
        lang: None,
        about: None,
        content: Some(content),
    };
    e.apply_intent(
        c,
        &Intent {
            speech: Some(speech),
            ..Intent::wait()
        },
        &[],
    );
    assert_eq!(said(&e), vec![(head, 0)]);
    let r = &e.sessions[&c].inbox.results;
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(
        (r[0].verb.as_str(), r[0].refusal),
        ("speak", Some(RefuseReason::Unclear))
    );
    assert_eq!(r[0].issues, vec![IntentIssue::ContentUnused]);
}

/// A lie reaches the other as hearsay under the name of the liar, or not at all; the truth goes with the
/// words.
#[test]
fn a_claim_arrives_as_hearsay() {
    use we_contracts::keys::FactId;
    use we_contracts::scales::SpeechAct;
    use we_contracts::simple::SimpleValue;
    use we_perception::knowledge::{Learn, Value};
    for truth in [true, false] {
        let (mut e, head) = world();
        let other = others(&e, head)[0];
        let home = home_graph(&e, head).home_of[&head];
        only_at(&mut e, home, &[head, other]);
        let well = FactId::new("well.water").expect("key");
        let now = e.now();
        e.st.knowledge
            .learn(
                ActorId::Person(head),
                Learn::new(well.clone(), Value::Bool(true), now),
            )
            .expect("he knows it");
        let claim = FactRef {
            fact: well,
            value: SimpleValue::flag(truth),
            topic: None,
        };
        assert_eq!(e.is_lie(head, &claim, now), !truth);
        let text = SpeechText("the well has water".into());
        let what = SaidWhat::Claim(claim);
        let to = to_him(other);
        e.say_daily(
            head,
            &text,
            Volume::Normal,
            SpeechAct::Statement,
            Some(&to),
            Some(&what),
        );
        let learnt: Vec<Value> =
            e.st.knowledge
                .beliefs(ActorId::Person(other), e.now())
                .into_iter()
                .filter(|(k, _)| k.as_str().ends_with(".well.water"))
                .map(|(_, b)| b.value)
                .collect();
        if truth {
            assert_eq!(learnt, vec![Value::Bool(true)]);
        } else {
            // Believed or seen through, by the roll of the world.
            let caught = e.st.marks.lies.iter().any(|l| !l.believed);
            assert_eq!(
                learnt,
                if caught {
                    vec![]
                } else {
                    vec![Value::Bool(false)]
                }
            );
        }
    }
}

/// What another offers him waits for his answer: who, what thing and at what price.
#[test]
fn an_open_offer_is_pending() {
    use crate::dispatch::{Ask, Offer};
    use we_acts_social::things::{XCls, XEnt, XFrame};
    use we_contracts::keys::ClassId;
    use we_contracts::scales::PendingKind;
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let home = home_graph(&e, head).home_of[&head];
    only_at(&mut e, home, &[head, other]);
    let c = e.attach(head, ControlMode::External).expect("attach");
    let coat = ItemId(4_242);
    let mut f = XFrame::new(XCls::Sell, ActorId::Person(other));
    f.patient = vec![XEnt::Item(coat)];
    f.recipient = vec![ActorId::Person(head)];
    f.amount = Some(25);
    let offer = Offer {
        id: 1,
        from: ActorId::Person(other),
        to: ActorId::Person(head),
        cls: ClassId::new("things_exchange.sell").expect("class"),
        ask: Ask::Things(f),
        made: e.now(),
    };
    e.acts_ext.offers.insert(1, offer);
    let obs = e.observe(c).expect("observation");
    assert_eq!(obs.pending.len(), 1, "{:?}", obs.pending);
    let row = &obs.pending[0];
    assert_eq!(row.kind, PendingKind::Offer);
    assert_eq!(row.text, Some(SpeechText("25".into())));
    let h = row.about.and_then(|a| a.handle()).expect("the thing");
    assert_eq!(e.sessions[&c].resolve(h.0), Some(HKey::Item(coat)));
}

/// The door of a room is worked from the menu: shut, locked and opened again; the exit shows its state.
#[test]
fn a_door_is_worked_from_the_menu() {
    use we_contracts::scales::DoorState;
    let (mut e, head) = world();
    let home = home_graph(&e, head).home_of[&head];
    only_at(&mut e, home, &[head]);
    let c = e.attach(head, ControlMode::External).expect("attach");
    let door = we_sim::marks::door_of(home);
    for (verb, after) in [
        ("close", DoorState::Closed),
        ("lock", DoorState::Locked),
        ("unlock", DoorState::Closed),
        ("open", DoorState::Open),
    ] {
        let mut s = e.sessions[&c].clone();
        e.build_observation(&mut s).expect("observation");
        // The rows may be cut from the menu by the cap: the kind is what is tested here.
        let kind = MenuKind::Door {
            verb: verb.into(),
            place: home,
        };
        s.menu = vec![MenuEntry {
            id: MoveId(77),
            kind,
        }];
        e.sessions.insert(c, s);
        e.apply_intent(c, &Intent::pick(MoveId(77)), &[]);
        assert_eq!(e.st.marks.door_now(door), after, "{verb}");
        let results = &e.sessions[&c].inbox.results;
        assert_eq!(
            results.last().map(|r| (r.verb.as_str(), r.feel)),
            Some((verb, Feel::Done))
        );
        let place = {
            let mut s = e.sessions[&c].clone();
            e.build_observation(&mut s).expect("observation").place
        };
        assert!(
            place.exits.iter().any(|x| x.door == Some(after)),
            "{verb}: {:?}",
            place.exits
        );
    }
}

/// What a neighbour says stays in the memory of who heard it, as sure as he trusts the speaker, and is shown
/// under the speaker's handle; a sleeper keeps nothing.
#[test]
fn what_was_said_is_remembered_as_heard() {
    use we_contracts::control::FactValue;
    use we_contracts::scales::{Band3, MemorySource, SpeechAct};
    use we_mind::person::ties::{NoBases, TieAxis};
    use we_sim::acquaintance::{known_to, trust01};
    for (trusted, asleep, sure) in [
        (true, false, Some(Band3::Mid)),
        (false, false, Some(Band3::Low)),
        (true, true, None),
    ] {
        let mut e = crate::scene::fixture::bare(87, 40, |_| {});
        let head = e.info().head.expect("a head");
        let rest = others(&e, head);
        let teller = rest
            .into_iter()
            .find(|p| !known_to(&e.st, head).contains(p))
            .expect("a stranger");
        let home = home_graph(&e, head).home_of[&head];
        only_at(&mut e, home, &[head, teller]);
        let c = e.attach(head, ControlMode::External).expect("attach");
        awake(&mut e, head);
        let now = e.now().minute().0;
        if trusted {
            for _ in 0..4 {
                e.st.ties.shift_scale(
                    head,
                    teller,
                    TieAxis::Trust,
                    10,
                    now,
                    &NoBases,
                    1440,
                    &e.or.mind.ties,
                );
            }
        }
        // (40 + 100) / 200, and a stranger's half.
        let share = trust01(&e.st, &e.or, head, teller, now);
        assert!(
            (share - if trusted { 0.7 } else { 0.5 }).abs() < 1e-9,
            "{share}"
        );
        if asleep {
            to_bed(&mut e, head, 400, 400);
        }
        let text = SpeechText("the bridge is closed".into());
        let volume = if asleep {
            Volume::Whisper
        } else {
            Volume::Normal
        };
        e.say_daily(
            teller,
            &text,
            volume,
            SpeechAct::Statement,
            Some(&to_him(head)),
            None,
        );
        let mut s = e.sessions[&c].clone();
        // The memory outlives the words themselves.
        s.inbox.heard.clear();
        let obs = e.build_observation(&mut s).expect("observation");
        let h = s.handle(HKey::Actor(ActorId::Person(teller)));
        let said = FactValue::Text("the bridge is closed".into());
        let fact = obs.knowledge.facts.iter().find(|f| f.value == said);
        assert_eq!(
            fact.map(|f| f.confidence),
            sure,
            "{:?}",
            obs.knowledge.facts
        );
        if let Some(f) = fact {
            assert_eq!(f.source, MemorySource::Heard);
            assert!(
                f.key.as_str().starts_with(&format!("heard.n{h}.")),
                "{:?}",
                f.key
            );
        }
        assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
    }
}

/// Words said to nobody are read when his wait is over, with their age.
#[test]
fn words_to_nobody_wait_for_the_end_of_his_wait() {
    use we_contracts::scales::SpeechAct;
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let home = home_graph(&e, head).home_of[&head];
    only_at(&mut e, home, &[head, other]);
    let c = e.attach(head, ControlMode::External).expect("attach");
    let from = e.now();
    e.wait(c, Span::minutes(90)).expect("wait");
    let text = SpeechText("what a day".into());
    e.say_daily(
        other,
        &text,
        Volume::Normal,
        SpeechAct::Statement,
        None,
        None,
    );
    e.run_until_decision(Span::std_days(1)).expect("run");
    assert_eq!(e.waiting(), vec![c]);
    let heard = e.observe(c).expect("observation").heard;
    let row = heard
        .iter()
        .find(|h| h.text.as_ref() == Some(&text))
        .expect("the words");
    // Somebody who comes in may end it before its time.
    let ago = u32::try_from(e.now().since(from).as_minutes_floor()).ok();
    assert_eq!((row.ago_min, row.to_me), (ago, false));
}

/// A shout is understood in the street through the shut door of a house, a talk is not, whether he bleeds or not.
#[test]
fn a_shout_is_heard_in_the_street() {
    use we_contracts::scales::{HearLevel, SpeechAct};
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let g = home_graph(&e, head);
    let home = g.home_of[&head];
    let street = g.way_off(home).expect("a street");
    let door = g
        .graph
        .links
        .iter()
        .filter(|l| l.other(street) == Some(home));
    let door = door.filter_map(|l| l.door_id).next().expect("a door");
    only_at(&mut e, home, &[head]);
    crate::engine::put(&mut e.st, ActorId::Person(other), street);
    e.st.marks
        .set_door(door, we_contracts::scales::DoorState::Closed);
    let c = e.attach(other, ControlMode::External).expect("attach");
    let text = SpeechText("come out".into());
    let mut heard = |volume| {
        e.sessions
            .get_mut(&c)
            .expect("a session")
            .inbox
            .heard
            .clear();
        e.say_daily(head, &text, volume, SpeechAct::Statement, None, None);
        let heard = &e.sessions[&c].inbox.heard;
        heard.iter().any(|h| h.item.level == HearLevel::Words)
    };
    assert!(!heard(Volume::Normal));
    assert!(heard(Volume::Shout));
}

/// Who comes into the room ends the wait of the one who sits in it, and he is told of him.
#[test]
fn who_comes_in_ends_a_wait() {
    let (mut e, head) = world();
    let other = others(&e, head)[0];
    let g = home_graph(&e, head);
    let home = g.home_of[&head];
    only_at(&mut e, home, &[head]);
    let c = e.attach(head, ControlMode::External).expect("attach");
    awake(&mut e, other);
    e.begin_wait(c, 480);
    let before = e.company();
    crate::engine::put(&mut e.st, ActorId::Person(other), home);
    e.comings(before);
    let s = &e.sessions[&c];
    assert!(!s.waiting);
    assert!(s
        .news
        .iter()
        .any(|r| matches!(r.what, NewsKind::Came { .. })));
}

/// A house on fire lights the dark street in front of it until it is out, and no room behind walls.
#[test]
fn a_burning_house_lights_the_street() {
    use we_contracts::scales::LightView;
    use we_hazards::local::BurningPlace;
    let mut e = crate::scene::fixture::bare(43, 4, |c| c.bare_lux = Some(0.0));
    let head = e.info().head.expect("a head");
    let c = e.attach(head, ControlMode::External).expect("attach");
    let site = e.st.people.get(head).expect("the head").core.site;
    let (house, before) = {
        let g = home_graph(&e, head);
        let house = g.home_of[&head];
        // The open place the house stands at, else the street with a door to it.
        let open = g
            .neighbours(house)
            .into_iter()
            .map(|(p, _)| p)
            .find(|p| !g.indoors(*p));
        (house, open.expect("a house at an open place"))
    };
    let g = &mut e.graphs.get_mut(&site).expect("the graph").graph;
    for l in &mut g.links {
        if l.other(before) == Some(house) {
            l.length_m = Some(20.0);
        }
    }
    // A house of 100 m2.
    for p in g.places.iter_mut().filter(|p| p.id == house) {
        p.area_m2 = Some(100.0);
    }
    e.graphs_changed();
    assert!(crate::engine::put(&mut e.st, ActorId::Person(head), before));
    awake(&mut e, head);
    let light = |e: &mut Engine<MemStore>| {
        let mut s = e.sessions[&c].clone();
        e.build_observation(&mut s)
            .expect("observation")
            .place
            .light
    };
    assert_eq!(
        (e.lux_at(site, Some(before)), light(&mut e)),
        (Some(0.0), LightView::Dark)
    );
    let epoch = e.st.epoch;
    let now = e.st.now;
    let s = e.st.sites.get_mut(site).expect("the site");
    let at = s.ledger_minute(epoch, now);
    s.hazards.burning.insert(
        house,
        BurningPlace {
            fuel: we_environ::fire::fuel::Fuel::Timber,
            moisture_pct: 10.0,
            day: at.div_euclid(1440),
            until: at + 60,
        },
    );
    // 1.765 MW of flame are 23 020 cd: at 20 m 57.6 lx.
    let lux = e.lux_at(site, Some(before)).expect("a known light");
    assert!((lux - 57.6).abs() < 1.0, "{lux} lx");
    assert_eq!(light(&mut e), LightView::HalfShade);
    e.st.now = now.saturating_add(Span::minutes(61));
    assert_eq!(
        (e.lux_at(site, Some(before)), light(&mut e)),
        (Some(0.0), LightView::Dark)
    );
}
