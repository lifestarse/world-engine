//! Tests of how people enter a scene: body, sleep, wounds, deaths on the way, custody and skills, and of saving a running long act.

use super::*;
use crate::config::EngineConfig;
use crate::control::ControlMode;
use crate::engine::StopReason;
use we_contracts::control::{Choice, EntityRef, Frame, Intent};
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::{ClassId, ControllerId};
use we_contracts::scales::{PlaceKind, Role};
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_core::scale::SkillId;
use we_links::population::ActorError;

/// A bare world of five and its living people; everybody is at the place of the first.
fn world() -> (Engine<MemStore>, Vec<PersonId>) {
    world_of(61, 5)
}

fn world_of(seed: u64, persons: u32) -> (Engine<MemStore>, Vec<PersonId>) {
    let mut s: GenesisSpec = serde_json::from_str("{}").unwrap();
    s.persons = persons;
    let mut e =
        Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new()).unwrap();
    let p: Vec<PersonId> =
        e.st.people
            .iter()
            .filter(|(_, x)| x.core.alive && x.body.is_some())
            .map(|(p, _)| p)
            .collect();
    let place = e.st.whereabouts.bound_for(ActorId::Person(p[0])).unwrap();
    for x in &p {
        crate::engine::put(&mut e.st, ActorId::Person(*x), place);
    }
    (e, p)
}

fn open(e: &mut Engine<MemStore>, cast: &[PersonId]) -> Result<SceneId, SceneError> {
    let place =
        e.st.whereabouts
            .bound_for(ActorId::Person(cast[0]))
            .unwrap();
    e.open_scene(SceneSpec {
        key: SceneKey::new("t.load").unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.st.now,
        step: Span::seconds(60),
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
        ends: Vec::new(),
        max_moments: 20,
        beats: Vec::new(),
    })
}

/// Asleep, in pain `pain` (0..100), short of water, with an occupation.
fn sleeper(e: &mut Engine<MemStore>, who: PersonId, pain: f64) {
    let ctx = e.st.step_ctx(who, e.st.now);
    let p = e.st.people.get_mut(who).unwrap();
    p.core.occupation = Some("clerk".into());
    let b = p.body.as_mut().unwrap();
    b.fall_asleep(None, None, &ctx, &mut Vec::new());
    assert!(b.asleep());
    b.pain = pain;
    let r = &mut b.needs.reserves;
    r.water_def_ml = 0.5 * we_body::needs::LETHAL_TBW_FRAC * r.tbw0_l * 1000.0;
}

#[test]
fn a_newcomer_enters_as_the_body_is_and_as_the_cast_does() {
    // Pain above and below what the thirst alone hurts.
    for pain in [60.0, 0.0] {
        let read = |admitted: bool| {
            let (mut e, p) = world();
            sleeper(&mut e, p[2], pain);
            let id = if admitted {
                let id = open(&mut e, &p[..2]).unwrap();
                e.admit(id, p[2]).unwrap();
                id
            } else {
                open(&mut e, &p[..3]).unwrap()
            };
            e.scenes[&id].scene.actors[&ActorId::Person(p[2])].clone()
        };
        let (new, cast) = (read(true), read(false));
        assert!(new.asleep, "a sleeper is admitted asleep");
        assert!(!new.able());
        assert_eq!(new.job.as_deref(), Some("clerk"));
        let needs = new.needs.as_ref().expect("the needs of the body");
        assert!(needs.thirst > 0.0);
        let noted = we_links::body::needs_pain(needs);
        assert!(noted > 0.0);
        assert_eq!(new.pain, (pain / 100.0).max(noted));
        let view = |a: &SceneActor| {
            serde_json::to_value((
                (a.asleep, a.pain, &a.needs, &a.job, a.posture),
                (a.alive, a.unconscious, &a.sheet, &a.langs),
            ))
            .unwrap()
        };
        assert_eq!(view(&new), view(&cast), "one loader for both ways in");
    }
}

/// The sleep phase and the alcohol of a sleeper come from his body, for the cast and for a
/// newcomer alike: they decide what wakes him.
#[test]
fn a_sleeper_brings_his_sleep_phase_and_his_drink() {
    for slept_min in [30.0, 180.0] {
        for admitted in [false, true] {
            let (mut e, p) = world();
            sleeper(&mut e, p[2], 0.0);
            let b = e.st.people.get_mut(p[2]).unwrap().body.as_mut().unwrap();
            b.needs.sleep.since -= slept_min;
            b.intox.bac_g_l = 1.5;
            let id = if admitted {
                let id = open(&mut e, &p[..2]).unwrap();
                e.admit(id, p[2]).unwrap();
                id
            } else {
                open(&mut e, &p[..3]).unwrap()
            };
            let s = &e.scenes[&id].scene;
            let a = ActorId::Person(p[2]);
            assert_eq!(s.actors[&a].bac_g_l, 1.5, "admitted {admitted}");
            let got = s.body.asleep_min.get(&a).copied().expect("a sleep phase");
            assert!((got - slept_min).abs() < 1e-6, "admitted {admitted}: {got}");
            assert!(
                !s.body.asleep_min.contains_key(&ActorId::Person(p[0])),
                "awake: no phase"
            );
        }
    }
}

/// Who falls asleep during the scene gets his phase from the body at the next body step.
#[test]
fn one_who_falls_asleep_in_the_scene_gets_a_sleep_phase() {
    let (mut e, p) = world();
    let id = open(&mut e, &p[..3]).unwrap();
    let a = ActorId::Person(p[2]);
    assert!(!e.scenes[&id].scene.body.asleep_min.contains_key(&a));
    let ctx = e.st.step_ctx(p[2], e.st.now);
    let b = e.st.people.get_mut(p[2]).unwrap().body.as_mut().unwrap();
    b.fall_asleep(None, None, &ctx, &mut Vec::new());
    e.run_until_decision(Span::seconds(30)).unwrap();
    let s = &e.scenes[&id].scene;
    assert_eq!(s.moment, 1);
    assert!(s.actors[&a].asleep);
    // He fell asleep at the very start of the scene.
    let got = s.body.asleep_min.get(&a).copied().expect("a sleep phase");
    assert!(got.abs() < 1e-6, "{got}");
}

#[test]
fn a_newcomers_old_wounds_are_not_fresh_ones() {
    use we_links::scene::SceneEventKind::{FearPanic, FearShaken};
    let (mut e, p) = world();
    let (who, now) = (p[2], e.st.now);
    let old = we_body::types::Wound::new(
        we_core::id::WoundId(7),
        we_core::scale::BodyPart::LeftLeg,
        we_contracts::scales::WoundKind::Cut,
        4,
        0.0,
        now,
    );
    let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
    b.wounds = vec![old];
    let id = open(&mut e, &p[..2]).unwrap();
    e.admit(id, who).unwrap();
    let actor = ActorId::Person(who);
    let s = &e.scenes[&id].scene;
    assert_eq!(s.actors[&actor].sheet.wounds.len(), 1);
    assert_eq!(
        s.body.seen.get(&actor),
        Some(&1),
        "the fear step knows the wound"
    );
    assert!(s.society.start_wounds[&actor].contains(&we_core::id::WoundId(7)));
    e.run_until_decision(Span::seconds(30)).unwrap();
    let s = &e.scenes[&id].scene;
    assert_eq!(s.moment, 1);
    assert_eq!(
        s.actors[&actor].fear,
        we_contracts::scales::FearState::Steady
    );
    assert!(!s
        .events
        .iter()
        .any(|x| x.actor == Some(actor) && matches!(x.kind, FearPanic | FearShaken)));
}

#[test]
fn a_bound_captive_is_admitted_bound_and_stays_a_captive() {
    use we_contracts::scales::Posture;
    let (mut e, p) = world();
    let (captor, actor) = (ActorId::Person(p[0]), ActorId::Person(p[2]));
    let now = e.st.now;
    let held = bound_by(captor, p[2], now);
    e.st.society.captives.insert(p[2], held.clone());
    let b = e.st.people.get_mut(p[2]).unwrap().body.as_mut().unwrap();
    b.posture = Posture::Stand;
    let id = open(&mut e, &p[..2]).unwrap();
    e.admit(id, p[2]).unwrap();
    let x = &e.scenes[&id].scene.actors[&actor];
    assert!(x.bound);
    assert_eq!(x.posture, Posture::Sit);
    // The body tick, whose posture the scene copy takes, does not put him on his feet.
    e.run_until_decision(Span::seconds(30)).unwrap();
    let s = &e.scenes[&id].scene;
    assert_eq!(s.moment, 1);
    assert!(s.actors[&actor].bound);
    assert_eq!(s.actors[&actor].posture, Posture::Sit);
    assert_eq!(
        e.st.people
            .get(p[2])
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .posture,
        Posture::Sit
    );
    // The end of the scene does not take him for one released in it.
    e.close_scene(id, "test", None).unwrap();
    assert_eq!(e.st.society.captives.get(&p[2]), Some(&held));
}

/// The record of `who`, whom `captor` holds bound since `at`.
fn bound_by(captor: ActorId, who: PersonId, at: Instant) -> we_sim::law::Captive {
    use we_sim::law::{accept, bind, surrender, Captor};
    let by = Captor::Actor(captor);
    let held = accept(by, surrender(who, by, at), at).unwrap();
    bind(held).unwrap()
}

/// Minutes of the acts of `who` in the event log.
fn acted(e: &Engine<MemStore>, who: PersonId) -> Vec<i64> {
    let evs = e.god().events_of::<we_sim::SimEvent>().unwrap();
    evs.into_iter()
        .filter_map(|ev| match ev {
            we_sim::SimEvent::Action { actor, start, .. } if actor == ActorId::Person(who) => {
                Some(start.minute().0)
            }
            _ => None,
        })
        .collect()
}

/// The start of the local day `days` after today, where `who` lives.
fn midnight(e: &Engine<MemStore>, who: PersonId, days: i64) -> Instant {
    let clock = e.st.clock_of(who);
    let today = clock.local(e.st.now).day;
    clock.day_start(we_core::time::LocalDay(today.0 + days))
}

/// Who was taken in a scene stays with his captor after it, over the midnight too, and does nothing of his
/// own. The death of the captor sets him free, and the next scene has him unbound.
#[test]
fn one_taken_in_a_scene_does_not_go_home_after_it() {
    use we_sim::law::in_custody;
    let (mut e, p) = world();
    let (captor, taken) = (p[0], p[2]);
    let me = ActorId::Person(taken);
    let home = e.st.people.get(captor).unwrap().ext.home.expect("a home");
    for who in [captor, taken] {
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), home));
    }
    let id = open(&mut e, &[captor, taken]).unwrap();
    let rec = bound_by(ActorId::Person(captor), taken, e.st.now);
    let s = &mut e.scenes.get_mut(&id).unwrap().scene;
    s.society.captives.insert(me, rec);
    e.close_scene(id, "test", None).unwrap();
    assert!(
        in_custody(&e.st, taken),
        "the world has the record of the scene"
    );

    let day = midnight(&e, taken, 1);
    e.advance(day.saturating_add(Span::hours(1)) - e.st.now)
        .unwrap();
    assert!(in_custody(&e.st, taken));
    assert_eq!(e.st.whereabouts.bound_for(me), Some(home));
    assert_eq!(
        acted(&e, taken),
        Vec::<i64>::new(),
        "a captive does nothing of his own"
    );

    let now = e.st.now;
    let rows = [(captor, "test".to_string())];
    let evs = we_sim::life::apply_deaths(&mut e.st, &e.or, &rows, now);
    e.log_sim(evs);
    let free_from = midnight(&e, taken, 1);
    e.advance(free_from.saturating_add(Span::std_days(1)) - e.st.now)
        .unwrap();
    assert!(!in_custody(&e.st, taken));
    let rec = &e.st.society.captives[&taken];
    assert_eq!(rec.ended_by, "release:captor_dead");
    let acts = acted(&e, taken);
    assert!(
        acts.iter().any(|m| *m >= free_from.minute().0),
        "free, he acts again: {acts:?}"
    );

    let place = e.st.whereabouts.bound_for(me).unwrap();
    assert!(crate::engine::put(&mut e.st, ActorId::Person(p[1]), place));
    let id = open(&mut e, &[taken, p[1]]).unwrap();
    let s = &e.scenes[&id].scene;
    assert!(!s.actors[&me].bound && !we_links::society::is_captive(s, me));
}

/// DECISIONS 66: a prisoner two days in custody comes into a scene, as its cast or later, and is freed at its end.
/// He was fed and slept in prison: neither the scene nor the release leaves him the hunger of the custody.
#[test]
fn a_prisoner_freed_in_a_scene_does_not_bring_the_hunger_of_the_custody() {
    use we_contracts::effect::OffenceKind;
    use we_core::time::LocalDay;
    use we_sim::law::{in_custody, law_custody, LawCase, LawStep, LawStepKind, RawCase, Sentence};
    for admitted in [false, true] {
        let (mut e, p) = world();
        let me = p[2];
        let now = e.st.now;
        let arrest = now - Span::std_days(2);
        let today = e.st.clock_of(me).local(now).day;
        let x = e.st.people.get_mut(me).unwrap();
        let site = x.core.site;
        x.plan.busy_until = arrest.minute().0;
        let old = arrest.minute().0 - 60;
        (
            x.ext.last_meal,
            x.ext.last_drink,
            x.ext.woke,
            x.ext.last_wash,
            x.ext.last_talk,
        ) = (old, old, old, old, old);
        let acts_from = x.ext.acts_from;
        e.st.society.captives.insert(me, law_custody(me, arrest));
        let raw = RawCase::new(arrest, OffenceKind::Stole, me, Some(p[0]), site);
        let steps = vec![LawStep {
            kind: LawStepKind::Rumor,
            after: None,
        }];
        e.st.society.cases.push(LawCase {
            held: true,
            held_day: Some(LocalDay(today.0 - 2)),
            sentence: Some(Sentence::Prison),
            release_day: Some(today),
            ..LawCase::new(1, raw, steps)
        });

        let id = if admitted {
            let id = open(&mut e, &p[..2]).unwrap();
            e.admit(id, me).unwrap();
            id
        } else {
            open(&mut e, &p[..3]).unwrap()
        };
        e.close_scene(id, "test", None).unwrap();
        assert!(
            !in_custody(&e.st, me) && e.st.society.cases[0].closed,
            "admitted {admitted}: released"
        );
        let x = e.st.people.get(me).unwrap();
        assert_eq!(x.plan.busy_until, now.minute().0, "admitted {admitted}");
        let fed = now.minute().0 - 60;
        assert_eq!(
            [
                x.ext.last_meal,
                x.ext.last_drink,
                x.ext.woke,
                x.ext.last_wash,
                x.ext.last_talk
            ],
            [fed; 5],
            "admitted {admitted}"
        );
        assert_eq!(
            x.ext.acts_from, acts_from,
            "admitted {admitted}: he decided for himself up to the arrest"
        );
    }
}

/// `who` fell asleep `lag` ago and his body was not stepped since. He is slept out: once awake
/// he does not doze off again by himself.
fn slept_out(e: &mut Engine<MemStore>, who: PersonId, lag: Span) {
    let from = e.st.now - lag;
    let ctx = e.st.step_ctx(who, from);
    let p = e.st.people.get_mut(who).unwrap();
    p.cursor = from;
    let b = p.body.as_mut().unwrap();
    (b.epoch, b.t_s) = (from, 0.0);
    b.needs.sleep = we_body::needs::SleepAnchor::awake(b.now_min(), 0.1);
    b.fall_asleep(None, None, &ctx, &mut Vec::new());
    assert!(b.asleep());
}

#[test]
fn a_sleeper_woken_in_the_scene_is_awake_in_his_body() {
    type Rouse = fn(&mut Scene, ActorId, ActorId);
    let words: Rouse = |s, by, _| {
        s.perception.spoke.insert(by, Volume::Shout);
    };
    let hand: Rouse = |s, by, on| s.touch.touches.push((by, on));
    let left: Rouse = |_, _, _| {};
    for (rouse, cause) in [(words, Some("sound")), (hand, Some("forced")), (left, None)] {
        let (mut e, p) = world();
        slept_out(&mut e, p[2], Span::ZERO);
        let id = open(&mut e, &p[..3]).unwrap();
        let (by, on) = (ActorId::Person(p[0]), ActorId::Person(p[2]));
        rouse(&mut e.scenes.get_mut(&id).unwrap().scene, by, on);
        e.run_until_decision(Span::seconds(30)).unwrap();
        let s = &e.scenes[&id].scene;
        assert_eq!(s.moment, 1);
        let b = e.st.people.get(p[2]).unwrap().body.as_ref().unwrap();
        assert_eq!(b.asleep(), cause.is_none(), "{cause:?}: the body");
        assert_eq!(
            s.actors[&on].asleep,
            cause.is_none(),
            "{cause:?}: the scene copy"
        );
        let woke: Vec<String> = e
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::BodyEvent {
                    actor, kind, cause, ..
                } if actor == on && kind == "woke" => cause,
                _ => None,
            })
            .collect();
        assert_eq!(
            woke,
            cause.map(String::from).into_iter().collect::<Vec<_>>()
        );
    }
}

/// The daily layer leaves a body at its last step: it is brought up to the opening once, and
/// woken at the moment.
#[test]
fn a_sleeper_whose_body_lags_is_caught_up_once_and_woken_at_the_moment() {
    let (mut e, p) = world();
    let at = e.st.now;
    // Just into his second sleep cycle: as light a sleep as at its start.
    let lag = Span::minutes(92);
    slept_out(&mut e, p[2], lag);
    let id = open(&mut e, &p[..3]).unwrap();
    let body = |e: &Engine<MemStore>| e.st.people.get(p[2]).unwrap().body.clone().unwrap();
    assert_eq!(body(&e).now(), at, "the open brings him up to its instant");
    assert!(body(&e).asleep());
    let s = &mut e.scenes.get_mut(&id).unwrap().scene;
    s.perception
        .spoke
        .insert(ActorId::Person(p[0]), Volume::Shout);
    e.run_until_decision(Span::seconds(30)).unwrap();
    assert_eq!(e.scenes[&id].scene.moment, 1);
    // The lag and the moment, each lived once.
    let end = at + Span::seconds(60);
    assert_eq!(e.st.people.get(p[2]).unwrap().cursor, end);
    let b = body(&e);
    assert_eq!(b.now(), end);
    // Awake since the instant of the moment, not since the last step of his body.
    assert!(!b.asleep());
    let since = b.needs.sleep.since;
    let want = at.total_ms() as f64 / 60_000.0;
    assert!(
        !b.needs.sleep.asleep && (since - want).abs() < 1e-5,
        "{since} for {want}"
    );
}

/// Outside scenes a body is stepped once a day. Who enters a scene enters as he is at that
/// minute, cast and newcomer alike: one whose sleep is over is awake, one who went to bed an
/// hour ago is an hour asleep, and what he drank is in his blood.
#[test]
fn a_body_behind_the_clock_enters_the_scene_as_it_is_now() {
    use we_contracts::effect::Effect;
    use we_contracts::scales::NeedKey;
    let entered = |lag: i64, admitted: bool, fx: &dyn Fn(PersonId) -> Vec<Effect>| {
        let (mut e, p) = world();
        let (who, at) = (p[2], e.st.now);
        let from = at - Span::minutes(lag);
        let x = e.st.people.get_mut(who).unwrap();
        x.cursor = from;
        let b = x.body.as_mut().unwrap();
        (b.epoch, b.t_s) = (from, 0.0);
        b.needs.sleep = we_body::needs::SleepAnchor::awake(b.now_min(), 0.1);
        we_sim::apply_effects(&mut e.st, &e.or, &fx(who), None, from).unwrap();
        let id = if admitted {
            let id = open(&mut e, &p[..2]).unwrap();
            e.admit(id, who).unwrap();
            id
        } else {
            open(&mut e, &p[..3]).unwrap()
        };
        assert_eq!(e.st.people.get(who).unwrap().cursor, at);
        let s = &e.scenes[&id].scene;
        let a = ActorId::Person(who);
        (s.actors[&a].clone(), s.body.asleep_min.get(&a).copied())
    };
    let sleep = |m: i32| {
        move |who| {
            vec![Effect::Need {
                who,
                need: NeedKey::Sleep,
                delta: m,
            }]
        }
    };
    let drink = |who| {
        vec![Effect::Intox {
            who: ActorId::Person(who),
            ethanol_g: 60.0,
        }]
    };
    for admitted in [false, true] {
        // Asleep from 11:30 for nine hours, the scene at 21:00.
        let (x, phase) = entered(570, admitted, &sleep(540));
        assert!(
            !x.asleep && phase.is_none(),
            "admitted {admitted}: {phase:?}"
        );
        let (x, phase) = entered(60, admitted, &sleep(480));
        let phase = phase.expect("a sleep phase");
        assert!(
            x.asleep && (phase - 60.0).abs() < 1e-3,
            "admitted {admitted}: {phase}"
        );
        let (x, _) = entered(60, admitted, &drink);
        assert!(x.bac_g_l > 0.0, "admitted {admitted}");
    }
}

/// `who` was last stepped ten hours ago, awake and with a fresh wound that kills within them:
/// alive in the books, he does not live to this minute.
fn dying(e: &mut Engine<MemStore>, who: PersonId) {
    let from = e.st.now - Span::hours(10);
    let p = e.st.people.get_mut(who).unwrap();
    p.cursor = from;
    // He acted that day, so he is not fed as an off-screen person (w1 3.15 e).
    p.ext.onscreen = Some(from);
    let b = p.body.as_mut().unwrap();
    (b.epoch, b.t_s) = (from, 0.0);
    b.needs.sleep = we_body::needs::SleepAnchor::awake(b.now_min(), 0.1);
    // Severity 5 does not clot: 30 l in ten hours.
    b.wounds = vec![we_body::types::Wound::new(
        we_core::id::WoundId(7),
        we_core::scale::BodyPart::LeftLeg,
        we_contracts::scales::WoundKind::Cut,
        5,
        50.0,
        from,
    )];
    assert!(p.core.alive && b.vit.alive);
}

/// The body of a neighbour stands at its last daily step, inside his sleep: whether he is up is
/// asked of the instant of the moment, also when a fold has left the clock of his body more than a year
/// behind the world's.
#[test]
fn a_neighbour_is_awake_by_the_clock_of_the_moment() {
    let (mut e, p) = world();
    let id = open(&mut e, &p[..2]).unwrap();
    let (site, place) = (e.scenes[&id].site, e.scenes[&id].spec.place);
    assert_eq!(
        e.awake_next_door(&e.scenes[&id], e.st.now),
        0,
        "all are at the scene place"
    );
    let next = e.graphs[&site].neighbours(place)[0].0;
    assert!(crate::engine::put(&mut e.st, ActorId::Person(p[2]), next));
    let at = e.st.now;
    let from = at - Span::hours(6);
    let folded = from - Span::std_days(400);
    for (epoch, left_min, up) in [
        (from, -30.0, true),
        (from, 30.0, false),
        (folded, -30.0, true),
        (folded, 30.0, false),
    ] {
        let x = e.st.people.get_mut(p[2]).unwrap();
        x.cursor = from;
        let b = x.body.as_mut().unwrap();
        (b.epoch, b.t_s) = (epoch, 0.0);
        b.needs.sleep = we_body::needs::SleepAnchor {
            asleep: true,
            since: b.now_min() - 60.0,
            s0: 0.5,
            until: b.now_min() + 360.0 + left_min,
            q: None,
        };
        assert!(b.asleep());
        assert_eq!(
            e.awake_next_door(&e.scenes[&id], at) > 0,
            up,
            "{left_min} min of sleep left, body clock from {epoch:?}"
        );
    }
}

#[test]
fn one_who_dies_on_the_way_to_the_open_is_not_cast() {
    use we_core::id::EventSeq;
    let (mut e, p) = world();
    let at = e.st.now;
    dying(&mut e, p[2]);
    // The dying body is in the snapshot; the request is replayed from the log.
    e.close().unwrap();
    let got = open(&mut e, &p[..3]);
    assert!(matches!(got, Err(SceneError::Spec(_))), "{got:?}");
    assert!(e.scenes.is_empty());
    assert!(p
        .iter()
        .all(|x| e.st.people.get(*x).unwrap().scene_held.is_none()));
    let core = &e.st.people.get(p[2]).unwrap().core;
    assert!(!core.alive, "his death stands");
    // At his own minute, inside the ten hours since his last step (death-birth-kin-body-death-at-step-end).
    assert!(
        core.dies > at.saturating_add(Span::hours(-10)) && core.dies < at,
        "{:?}",
        core.dies
    );
    e.commit(false, false).unwrap();
    let deaths = e.god().deaths(EventSeq(1), EventSeq(u64::MAX)).unwrap();
    assert_eq!(deaths, vec![p[2]]);
    let print = e.fingerprint().unwrap();
    let mut again = Engine::open(e.into_store(), None).unwrap();
    assert!(!again.st.people.get(p[2]).unwrap().core.alive);
    assert_eq!(again.fingerprint().unwrap(), print);
    // The living get their scene.
    open(&mut again, &p[..2]).unwrap();
}

#[test]
fn one_who_dies_on_the_way_in_is_not_admitted_and_his_death_stands() {
    use we_core::id::EventSeq;
    let (mut e, p) = world();
    let id = open(&mut e, &p[..2]).unwrap();
    dying(&mut e, p[2]);
    // The dying body is in the snapshot; the request is replayed from the log.
    e.close().unwrap();
    let got = e.admit(id, p[2]);
    assert!(matches!(got, Err(SceneError::Spec(_))), "{got:?}");
    let him = e.st.people.get(p[2]).unwrap();
    assert!(!him.core.alive && him.scene_held.is_none());
    assert!(!e.scenes[&id]
        .scene
        .actors
        .contains_key(&ActorId::Person(p[2])));
    // Asked again, he does not die again.
    assert!(e.admit(id, p[2]).is_err());
    let deaths = e.god().deaths(EventSeq(1), EventSeq(u64::MAX)).unwrap();
    assert_eq!(deaths, vec![p[2]]);
    let print = e.fingerprint().unwrap();
    let again = Engine::open(e.into_store(), None).unwrap();
    assert!(!again.st.people.get(p[2]).unwrap().core.alive);
    assert_eq!(again.fingerprint().unwrap(), print);
}

#[test]
fn a_visitor_who_dies_on_the_way_in_does_not_enter() {
    let (mut e, p) = world();
    let id = open(&mut e, &p[..2]).unwrap();
    dying(&mut e, p[2]);
    let a = ActorId::Person(p[2]);
    let run = e.scenes.get_mut(&id).unwrap();
    run.scene.door_open = true;
    // He comes to the place only now; the others there are known to the scene.
    assert!(run.world_seen.remove(&a));
    e.arrivals(id);
    let run = &e.scenes[&id];
    assert!(run.world_seen.contains(&a), "he was tried");
    assert!(!run.scene.actors.contains_key(&a));
    assert!(!run.visitors.contains(&a) && !run.greet.contains(&a));
    assert!(e.st.people.get(p[2]).unwrap().scene_held.is_none());
    assert!(e
        .st
        .gaps
        .seen()
        .any(|(c, _)| c.as_str() == "world.scene.visitor"));
    e.commit(false, false).unwrap();
    let log = e.god().events_of::<WorldEvent>().unwrap();
    assert!(!log.iter().any(|w| matches!(
        w,
        WorldEvent::ActorAdmitted { actor, .. } | WorldEvent::Visitor { actor, .. } if *actor == a
    )));
}

/// Who wakes at the perceive point owes the decision of this very moment: his body is awake
/// before he is asked, and he feels that he woke.
#[test]
fn a_controlled_sleeper_is_awake_and_knows_it_when_he_is_asked() {
    let (mut e, p) = world();
    let c = e.attach(p[2], ControlMode::External).unwrap();
    slept_out(&mut e, p[2], Span::ZERO);
    let id = open(&mut e, &p[..3]).unwrap();
    let s = &mut e.scenes.get_mut(&id).unwrap().scene;
    s.perception
        .spoke
        .insert(ActorId::Person(p[0]), Volume::Shout);
    let r = e.run_until_decision(Span::seconds(30)).unwrap();
    assert_eq!((r.stopped, r.waiting), (StopReason::NeedDecision, vec![c]));
    assert_eq!(e.scenes[&id].scene.moment, 0, "nothing is resolved yet");
    assert!(!e
        .st
        .people
        .get(p[2])
        .unwrap()
        .body
        .as_ref()
        .unwrap()
        .asleep());
    let woke = FeltItem {
        kind: FeltKind::Other,
        from: None,
        part: None,
        strength: None,
        bearing: None,
    };
    assert_eq!(e.observe(c).unwrap().felt, vec![woke]);
}

/// Who sleeps from exhaustion is busy until that sleep ends. Woken in a scene he is not: he is asked
/// as soon as the scene lets him go.
#[test]
fn who_is_woken_from_his_exhaustion_is_asked_when_the_scene_lets_him_go() {
    let (mut e, p) = world();
    let c = e.attach(p[2], ControlMode::External).unwrap();
    slept_out(&mut e, p[2], Span::ZERO);
    let now = e.st.now.minute().0;
    assert!(
        e.run_until_decision(Span::ZERO).unwrap().waiting.is_empty(),
        "asked asleep"
    );
    let busy = |e: &Engine<MemStore>| e.st.people.get(p[2]).unwrap().plan.busy_until;
    assert!(busy(&e) > now + 60, "busy until {} at {now}", busy(&e));

    let id = open(&mut e, &p[..3]).unwrap();
    let s = &mut e.scenes.get_mut(&id).unwrap().scene;
    s.perception
        .spoke
        .insert(ActorId::Person(p[0]), Volume::Shout);
    assert_eq!(
        e.run_until_decision(Span::seconds(30)).unwrap().waiting,
        vec![c]
    );
    e.close_scene(id, "test", None).unwrap();
    assert!(!e
        .st
        .people
        .get(p[2])
        .unwrap()
        .body
        .as_ref()
        .unwrap()
        .asleep());
    assert_eq!(busy(&e), now);
    assert_eq!(e.waiting(), vec![c]);
}

/// Refused for the stored skills of `who`, not as a bad scene spec: the request is sound.
fn refused_for_skills<T: core::fmt::Debug>(r: Result<T, SceneError>, who: PersonId) {
    match r {
        Err(SceneError::Actor(ActorError::Skills(p, _))) => assert_eq!(p, who),
        other => panic!("not refused for the skills: {other:?}"),
    }
}

#[test]
fn a_person_whose_skills_cannot_be_read_is_refused_not_unskilled() {
    let (mut e, p) = world();
    let now = e.st.now.minute().0;
    let mind = &mut e.st.people.get_mut(p[2]).unwrap().mind;
    mind.set_level(SkillId(u16::MAX), 50, now);
    // Cast at the open: no scene, nobody is held.
    refused_for_skills(open(&mut e, &p[..3]), p[2]);
    assert!(e.scenes.is_empty());
    assert!(p
        .iter()
        .all(|x| e.st.people.get(*x).unwrap().scene_held.is_none()));
    // Admitted later: the scene goes on without him.
    let id = open(&mut e, &p[..2]).unwrap();
    refused_for_skills(e.admit(id, p[2]), p[2]);
    assert_eq!(e.scenes[&id].scene.actors.len(), 2);
    assert!(e.st.people.get(p[2]).unwrap().scene_held.is_none());
}

/// An open scene in which a controlled person has begun to sweep himself down: 90 s of work
/// in a 60 s step, so the act is still running (tests/long_acts.rs).
fn sweeping() -> (Engine<MemStore>, ControllerId, SceneId, ActorId) {
    let (mut e, p) = world_of(63, 4);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let id = open(&mut e, &p[..2]).unwrap();
    assert_eq!(
        e.run_until_decision(Span::minutes(5)).unwrap().waiting,
        vec![c]
    );
    let sweep = Frame {
        class: ClassId::new("sweep").unwrap(),
        roles: [(Role::Patient, EntityRef::Me)].into_iter().collect(),
        amount: None,
        topic: None,
        due_days: None,
    };
    e.submit(
        c,
        Intent {
            choice: Choice::Free(sweep),
            ..Intent::wait()
        },
    )
    .unwrap();
    let me = ActorId::Person(p[0]);
    assert!(e.scenes[&id].busy.contains_key(&me), "the act runs on");
    (e, c, id, me)
}

#[test]
fn a_long_act_survives_a_save_and_goes_on_to_its_end() {
    let finish = |e: &mut Engine<MemStore>, c: ControllerId, id: SceneId| {
        let mut moments = 0;
        while !e.scenes[&id].busy.is_empty() {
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
        assert!(moments > 0);
    };
    let (mut e, c, id, me) = sweeping();
    let busy = e.scenes[&id].busy.clone();
    let print = e.fingerprint().unwrap();
    e.close().unwrap();
    let mut again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(again.scenes[&id].busy, busy);
    assert_eq!(again.fingerprint().unwrap(), print);
    finish(&mut again, c, id);
    let ends: Vec<String> = again
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .iter()
        .filter_map(|w| match w {
            WorldEvent::LongAct { actor, end, .. } if *actor == me => Some(end.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(ends, vec!["done".to_string()]);
    // The same world, never saved in between, ends the act the same way.
    let (mut straight, c, id, _) = sweeping();
    finish(&mut straight, c, id);
    assert_eq!(
        again.fingerprint().unwrap(),
        straight.fingerprint().unwrap()
    );
}

#[test]
fn a_running_act_in_the_old_saved_form_is_refused() {
    let (e, _, id, _) = sweeping();
    let run = &e.scenes[&id];
    let read =
        |v: &serde_json::Value| canon::from_json_bytes::<SceneRun>(&canon::value_bytes(v).unwrap());
    let mut saved = canon::to_value(run).unwrap();
    assert_eq!(read(&saved).unwrap().busy, run.busy);
    // Before, the value was the verb with the seconds left.
    let verb = saved["busy"][0][1].take();
    assert!(verb.is_string(), "{verb}");
    saved["busy"][0][1] = serde_json::json!([verb, 30.0]);
    let err = read(&saved).unwrap_err().to_string();
    assert!(err.contains("expected a string"), "{err}");
}

/// `hunter_at` looks at the kinds that hunt only: it finds whom a look at all of them finds.
#[test]
fn the_beast_that_goes_for_people_is_the_first_of_all_in_sight() {
    let (mut e, p) = world();
    crate::dispatch::tests::wheat_country(&mut e, p[0]);
    let site = e.st.people.get(p[0]).unwrap().core.site;
    let given = &we_contracts::animals::table().given;
    let stock = |kind: &str| we_contracts::animals::WildStock {
        per_km2: 40.0,
        full_km2: 40.0,
        young_a_day: 0.0,
        stray_km: 1.0,
        card: given[kind],
    };
    let wild = e.st.sites.get_mut(site).unwrap().wild.as_mut().unwrap();
    for kind in ["rodent", "ungulate", "predator"] {
        wild.fauna.insert(kind.into(), stock(kind));
    }
    // Big enough to take people.
    wild.fauna.get_mut("predator").unwrap().card.kg = 150.0;
    let open: Vec<PlaceId> = (e.graphs[&site].graph.places.iter())
        .filter(|p| matches!(p.kind, PlaceKind::Field | PlaceKind::Forest))
        .map(|p| p.id)
        .collect();
    assert!(!open.is_empty());
    let (mut found, mut others) = (0, 0);
    for _ in 0..600 {
        e.st.now = e.st.now + Span::minutes(60);
        for place in &open {
            let all = e.beasts_at(site, *place);
            let first = all.iter().find(|m| m.attacks()).map(|m| m.id);
            assert_eq!(e.hunter_at(site, *place).map(|m| m.id), first);
            found += usize::from(first.is_some());
            others += usize::from(first.is_none() && !all.is_empty());
        }
    }
    assert!(found > 3 && others > 3, "{found} {others}");
}
