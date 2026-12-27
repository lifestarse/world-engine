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
    let place = e.st.whereabouts.place_of(actor).expect("a placed person");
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
            .place_of(ActorId::Person(head))
            .expect("a placed person");
    to_bed(&mut e, head, 480, 490);
    to_bed(&mut e, other, 420, 5_000);
    // He acted this day, so no off-screen night is added to the one he had (w1 3.15 e).
    e.st.people.get_mut(other).expect("the other").ext.onscreen = Some(e.st.now);
    e.run_until_decision(Span::std_days(1)).expect("run");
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
    assert!(e.speech_budget(head, 60.0, Volume::Normal) > 0);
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
    // Eight 24ths of a day, as the body gives a sleep from exhaustion (s06 3.21).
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
        let place = e.st.whereabouts.place_of(ActorId::Person(head));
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
    let third = i64::from(e.st.clock_of(head).local(from).day_minutes) / 3;
    let slept = e.now().minute().0 - from.minute().0;
    assert!(
        (third..=third + 1).contains(&slept),
        "asked after {slept} minutes, not {third}"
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
            .place_of(ActorId::Person(head))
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
            .place_of(ActorId::Person(head))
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
    };
    let intent = Intent {
        speech: Some(speech),
        ..Intent::pick(go.expect("an exit").id)
    };
    e.submit(c, intent).expect("submit");

    assert_ne!(
        e.st.whereabouts.place_of(ActorId::Person(head)),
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
                .place_of(ActorId::Person(head))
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
    let palm = obs
        .menu
        .iter()
        .find(|m| m.verb.as_str() == "show_palm")
        .expect("a link action");
    e.submit(c, Intent::pick(palm.id)).expect("submit");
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
/// the second stands. The second looks after the first has arrived, live and on replay.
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

        assert_eq!(e.st.whereabouts.place_of(ActorId::Person(first)), Some(to));
        let log = e.god().events_of::<WorldEvent>().expect("log");
        assert!(log
            .iter()
            .any(|w| matches!(w, WorldEvent::Observed { controller } if *controller == c2)));
        assert!(
            e.sessions[&c2]
                .handles
                .contains_key(&HKey::Actor(ActorId::Person(first))),
            "{then:?}: the second looked before the first arrived"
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
        assert_eq!(life_stage(age), want, "age {age}");
    }
}

/// Persons of a native species get human ages, so their life stage is read on the human timing:
/// in a world led by a species that is not adult at 40, a person of 40 is still an adult.
#[test]
fn people_of_a_native_species_have_the_life_stage_of_the_model_that_gave_their_age() {
    // The Neolithic needs no fire: a spec every species can meet.
    let spec = GenesisSpec {
        persons: 40,
        tech: TechTier::Neolithic,
        ..GenesisSpec::default()
    };
    let cfg = EngineConfig {
        cosmos_subdiv: 2,
        ..EngineConfig::default()
    };
    // The seed is pinned: a search builds a world per seed and took most of an hour.
    let seed = WorldSeed(44);
    let d = crate::genesis::derive(seed, &spec, &cfg).unwrap();
    let id = d.species.unwrap();
    let timing = timing_of(
        d.model
            .as_ref()
            .unwrap()
            .biosphere
            .as_ref()
            .unwrap()
            .species(id)
            .unwrap(),
    );
    let at_40 = LIFE_STAGES[timing.stage_index(40.0)];
    assert_ne!(
        at_40, "adult",
        "the lead species of {seed:?} is adult at 40: pin a seed where it is not"
    );
    let e = Engine::genesis(seed, &spec, cfg, MemStore::new()).unwrap();
    let people = e.candidates(&BodyFilter::default());
    let mut moved = 0;
    for x in &people {
        assert_eq!(x.species, Some(id));
        let want = match x.age_years {
            a if a < 12.0 => "child",
            a if a < 18.0 => "teen",
            a if a < 55.0 => "adult",
            _ => "elder",
        };
        assert_eq!(x.life_stage, want, "{x:?}");
        moved += usize::from(LIFE_STAGES[timing.stage_index(x.age_years)] != want);
    }
    // Not vacuous: the timing of the species would give some of these people another stage.
    assert!(
        moved > 0,
        "{timing:?} agrees with the human timing on all of {people:?}"
    );
    // The head of a household with children at home, aged 30 to 50, is an adult.
    let heads: Vec<&Embodiable> = people
        .iter()
        .filter(|x| {
            let natural = &e.st.people.get(x.person).unwrap().core.natural;
            natural.strip_suffix(".head").is_some_and(|hh| {
                let kid = format!("{hh}.child.");
                e.st.people
                    .iter()
                    .any(|(_, p)| p.core.natural.starts_with(&kid))
            }) && (30.0..=50.0).contains(&x.age_years)
        })
        .collect();
    assert!(!heads.is_empty(), "no parent of 30 to 50 among {people:?}");
    assert!(heads.iter().all(|x| x.life_stage == "adult"), "{heads:?}");
}
