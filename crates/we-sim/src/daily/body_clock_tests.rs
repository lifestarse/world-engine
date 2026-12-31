//! Tests of a person's sleep, food, drink, effort and wound ids between daily ticks, and of the facts of his own life he keeps.

use super::*;
use crate::action::{self, NoExecutor};
use crate::ports::LocalExecutor;
use crate::tests::{oracles, req, site_a, world};
use we_core::id::ActorId;
use we_core::time::Span;

fn body(st: &WorldState, pid: PersonId) -> &Body {
    st.people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("a body")
}

/// The daily tick of the bodies of site a at the midnight `at`, as the pipeline runs it.
fn tick(st: &mut WorldState, or: &WorldOracles, at: Instant) {
    let day = st
        .sites
        .get(site_a())
        .expect("a site")
        .clock(st.epoch)
        .local(at)
        .day;
    DailySystem::Bodies.run(st, or, site_a(), day, at);
}

/// Ten hours after the last step of every body.
fn evening(or: &WorldOracles) -> (WorldState, PersonId) {
    let (mut st, ids) = world(41, or);
    st.now = st.now.saturating_add(Span::hours(10));
    (st, ids[3])
}

/// A sleep runs from the start of its act, not from the last daily step of the body.
#[test]
fn a_sleep_begins_when_he_goes_to_bed() {
    let or = oracles(true);
    let (mut st, me) = evening(&or);
    let bed = st.now;
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), None);
    assert!(out.done, "{:?}", out.verdict);
    let b = body(&st, me);
    let anchor = &b.needs.sleep;
    assert!(
        anchor.asleep && (anchor.since - bed.minute().0 as f64).abs() < 1e-3,
        "{anchor:?}"
    );
    let p = st.people.get(me).expect("me");
    assert_eq!(p.cursor, bed);
    assert_eq!(p.ext.woke, bed.minute().0 + i64::from(out.cost.minutes));
    // Two hours on he sleeps; the effort of the rest of the night is not spent yet.
    let left = p.ext.met_cover_min - 120;
    catch_up_person(&mut st, &or, me, bed.saturating_add(Span::hours(2)));
    assert!(body(&st, me).asleep());
    assert_eq!(st.people.get(me).expect("me").ext.met_cover_min, left);
}

/// What is drunk in the evening is in the blood an hour later: it was not burnt off by a
/// step over the whole day before it.
#[test]
fn a_drink_enters_the_blood_when_it_is_drunk() {
    let or = oracles(true);
    let (mut st, me) = evening(&or);
    st.items.create(
        &mut st.ids,
        we_contracts::scales::ItemKind::Food,
        we_contracts::keys::SpecKey::new("mead").expect("spec"),
        1.0,
        we_contracts::scales::ItemSize::Medium,
        we_contracts::items::ItemAt::Person {
            slot: we_contracts::scales::PersonSlot::Bag,
            holder: ActorId::Person(me),
        },
        Some(ActorId::Person(me)),
    );
    let drink = req(me, "drink_alcohol");
    let at = st.now;
    let (out, _) = action::run(&mut st, &or, &mut LocalExecutor, &drink, None);
    assert!(out.done, "{:?}", out.verdict);
    assert_eq!(
        st.people.get(me).expect("me").cursor,
        at,
        "the body stands at the first sip"
    );
    catch_up_person(&mut st, &or, me, at.saturating_add(Span::hours(1)));
    assert!(body(&st, me).intox.bac_g_l > 0.0);
}

/// Who has not acted for more than a day has eaten, drunk and slept by the evening he enters a
/// scene (w1 3.15 e), with one night a day however often he is brought up; who acted that day has
/// lived by his acts and is given nothing.
#[test]
fn an_idle_person_is_brought_up_fed_and_slept_once_a_day() {
    let or = oracles(true);
    // He lives to a midnight by the daily ticks and is then brought up to the hours of `stops`.
    let lived = |acted: bool, stops: &[i64]| {
        let (mut st, ids) = world(46, &or);
        let me = ids[3];
        let clock = st.sites.get(site_a()).expect("a site").clock(st.epoch);
        let today = clock.local(st.now).day.0;
        for n in 1..=3 {
            tick(&mut st, &or, clock.day_start(LocalDay(today + n)));
        }
        let night = clock.day_start(LocalDay(today + 3));
        if acted {
            st.people.get_mut(me).expect("me").ext.onscreen =
                Some(night.saturating_add(Span::hours(10)));
        }
        for h in stops {
            catch_up_person(&mut st, &or, me, night.saturating_add(Span::hours(*h)));
        }
        (st, me, night)
    };
    let view = |st: &WorldState, me: PersonId| {
        let b = body(st, me);
        b.needs_view(&st.step_ctx(me, b.now()), &or.body)
    };
    // One night, from midnight.
    let one_night = |st: &WorldState, me: PersonId, night: Instant| {
        let s = &body(st, me).needs.sleep;
        assert!(
            s.asleep && (s.since - night.total_ms() as f64 / 60_000.0).abs() < 1e-3,
            "{s:?}"
        );
    };
    for stops in [&[21][..], &[12, 21][..]] {
        let (mut st, me, night) = lived(false, stops);
        let v = view(&st, me);
        assert!(
            !v.asleep && v.sleep_level == 0 && v.water_level == 0,
            "{stops:?}: {v:?}"
        );
        one_night(&st, me, night);
        // Nor does the tick that ends the day give a second one.
        tick(&mut st, &or, night.saturating_add(Span::hours(24)));
        one_night(&st, me, night);
    }
    let (st, me, night) = lived(true, &[21]);
    assert!(view(&st, me).water_level > 0, "nobody gave him to drink");
    assert!(
        (body(&st, me).needs.sleep.since - night.total_ms() as f64 / 60_000.0).abs() > 1.0,
        "nor put him to bed"
    );
}

/// Who is driven by a controller is asked at the instant he is brought up to, and at midnight after a
/// daily tick: he has slept, but his night is over by then. Whom nobody asks sleeps it out.
#[test]
fn a_driven_person_is_awake_when_he_is_asked() {
    let or = oracles(true);
    for driven in [true, false] {
        let (mut st, ids) = world(47, &or);
        let me = ids[3];
        let clock = st.sites.get(site_a()).expect("a site").clock(st.epoch);
        let today = clock.local(st.now).day.0;
        let midnight = |n: i64| clock.day_start(LocalDay(today + n));
        for n in 1..=3 {
            tick(&mut st, &or, midnight(n));
        }
        if driven {
            st.set_control(
                me,
                ControlKind::External(we_contracts::keys::ControllerId(1)),
            )
            .expect("me");
        }
        catch_up_person(&mut st, &or, me, midnight(3).saturating_add(Span::hours(6)));
        assert_eq!(body(&st, me).asleep(), !driven);
        let s = &body(&st, me).needs.sleep;
        assert!(
            s.asleep && (s.since - midnight(3).total_ms() as f64 / 60_000.0).abs() < 1e-3,
            "he slept that night: {s:?}"
        );
        // A tick that finds him in the evening, up since before the last midnight, puts a driven person
        // to bed only until its end.
        if driven {
            catch_up_person(
                &mut st,
                &or,
                me,
                midnight(3).saturating_add(Span::hours(20)),
            );
            let p = st.people.get_mut(me).expect("me");
            let b = p.body.as_mut().expect("a body");
            b.needs.sleep = we_body::needs::SleepAnchor::awake(b.now_min() - 21.0 * 60.0, 0.2);
            tick(&mut st, &or, midnight(4));
            let b = body(&st, me);
            assert!(b.needs.sleep.asleep && !b.asleep(), "{:?}", b.needs.sleep);
        }
    }
}

/// Three days lived by the daily ticks: the world, one person, and the minute `m` after the last.
fn after_three_days(
    seed: u64,
    or: &WorldOracles,
) -> (WorldState, PersonId, impl Fn(i64) -> Instant) {
    let (mut st, ids) = world(seed, or);
    let clock = st.sites.get(site_a()).expect("a site").clock(st.epoch);
    let today = clock.local(st.now).day.0;
    for n in 1..=3 {
        tick(&mut st, or, clock.day_start(LocalDay(today + n)));
    }
    let night = clock.day_start(LocalDay(today + 3));
    (st, ids[3], move |m| night.saturating_add(Span::minutes(m)))
}

/// He waits from minute `from` to minute `to`, `step` minutes at a time, with the daily tick at every
/// midnight, and is awake whenever he is asked.
fn waits(
    st: &mut WorldState,
    or: &WorldOracles,
    me: PersonId,
    at: &dyn Fn(i64) -> Instant,
    (from, to, step): (i64, i64, i64),
) {
    let mut m = from;
    while m < to {
        let next = (m + step).min(to);
        for midnight in (m + 1..=next).filter(|x| x % 1440 == 0) {
            tick(st, or, at(midnight));
        }
        m = next;
        bring_to_decision(st, or, me, at(m));
        assert!(
            !body(st, me).asleep(),
            "asked asleep at minute {m}, waiting {step}"
        );
    }
}

fn sleep_level(st: &WorldState, or: &WorldOracles, me: PersonId) -> u8 {
    let b = body(st, me);
    b.needs_view(&st.step_ctx(me, b.now()), &or.body)
        .sleep_level
}

fn slept_min(st: &WorldState, me: PersonId) -> f64 {
    let s = &body(st, me).needs.sleep;
    if s.asleep {
        s.until - s.since
    } else {
        0.0
    }
}

/// What somebody of his age sleeps of a day of 24 hours, minutes: eight hours at eighteen, and less with the years.
fn night(st: &WorldState, me: PersonId) -> f64 {
    we_body::sleep::sleep_need_min(body(st, me).profile.age, 1440.0)
}

/// He is busy to the minute his sleep ends in.
fn asked_when_awake(st: &WorldState, me: PersonId) {
    let p = st.people.get(me).expect("me");
    let over = p.plan.busy_until as f64 - body(st, me).needs.sleep.until;
    assert!(
        (-1e-3..1.0 + 1e-3).contains(&over),
        "busy until {}: {:?}",
        p.plan.busy_until,
        body(st, me).needs.sleep
    );
}

/// Who only waits, half an hour or an hour at a time, sleeps his whole night between the times he
/// is asked, every day: it used to end with the first wait after midnight.
#[test]
fn who_waits_in_short_steps_sleeps_his_whole_night() {
    let or = oracles(true);
    for step in [30, 45, 60] {
        let (mut st, me, at) = after_three_days(48, &or);
        st.set_control(
            me,
            ControlKind::External(we_contracts::keys::ControllerId(1)),
        )
        .expect("me");
        for day in 0..4 {
            // The night of his age as the day began: the next midnight makes him a day older.
            let want = night(&st, me);
            for half in [(0, 720), (720, 1440)] {
                waits(
                    &mut st,
                    &or,
                    me,
                    &at,
                    (day * 1440 + half.0, day * 1440 + half.1, step),
                );
                let slept = slept_min(&st, me);
                assert!(
                    (slept - want).abs() < 1e-3,
                    "day {day}, waiting {step}: {slept} of {want}"
                );
                assert_eq!(sleep_level(&st, &or, me), 0, "day {day}, waiting {step}");
            }
        }
    }
}

/// The parts of a night make one sleep whose pressure is that of the parts.
#[test]
fn a_night_slept_on_keeps_the_pressure() {
    let or = oracles(true);
    let (mut st, me, _) = after_three_days(49, &or);
    let b = st
        .people
        .get_mut(me)
        .and_then(|p| p.body.as_mut())
        .expect("a body");
    let now = b.now_min();
    let s = we_body::needs::s_wake(we_body::needs::s_sleep(0.6, 100.0), 30.0);
    b.needs.sleep = we_body::needs::SleepAnchor {
        asleep: true,
        since: now - 130.0,
        s0: 0.6,
        until: now - 30.0,
        q: None,
    };
    assert!((slept_past(b, now - 131.0) - 100.0).abs() < 1e-6);
    assert_eq!(slept_past(b, now - 30.0), 0.0, "a sleep of the day before");
    assert!(sleep_on(
        b,
        100.0,
        50.0,
        &StepCtx {
            day_min: 1440.0,
            local_min: 0.0
        },
        &mut Vec::new()
    ));
    let anchor = &b.needs.sleep;
    assert!(
        b.asleep() && (anchor.until - anchor.since - 150.0).abs() < 1e-6,
        "{anchor:?}"
    );
    assert!((anchor.s_at(now) - s).abs() < 1e-9);
    assert!((anchor.s_at(now + 50.0) - we_body::needs::s_sleep(s, 50.0)).abs() < 1e-9);
}

/// Who acted in the morning lives by his acts for a day. The night he missed so begins when he is
/// fed again, not at the next midnight.
#[test]
fn a_missed_night_is_slept_when_he_lives_off_screen_again() {
    let or = oracles(true);
    let (mut st, me, at) = after_three_days(50, &or);
    st.set_control(
        me,
        ControlKind::External(we_contracts::keys::ControllerId(1)),
    )
    .expect("me");
    waits(&mut st, &or, me, &at, (0, 481, 481));
    assert!((slept_min(&st, me) - night(&st, me)).abs() < 1e-3);
    st.people.get_mut(me).expect("me").ext.onscreen = Some(at(481));
    waits(&mut st, &or, me, &at, (481, 1440 + 481, 30));
    assert!(
        body(&st, me).needs.sleep.until < at(1440).minute().0 as f64,
        "nobody put him to bed"
    );
    waits(&mut st, &or, me, &at, (1440 + 481, 1440 + 1081, 30));
    assert!(
        (slept_min(&st, me) - night(&st, me)).abs() < 1e-3,
        "{:?}",
        body(&st, me).needs.sleep
    );
    assert_eq!(sleep_level(&st, &or, me), 0);
}

/// A fresh body woke at 07:00 local (we-body `Needs::start`). Who is driven from noon on has missed no
/// night: he waits awake until midnight, over the daily tick too and however his waits are cut, and
/// sleeps then. Who is driven from three in the morning is up since the day before, and sleeps between
/// his waits at once.
#[test]
fn a_fresh_person_driven_by_day_stays_up_until_midnight() {
    let or = oracles(true);
    let fresh = |hour: i64| {
        let (mut st, _) = world(52, &or);
        let clock = st.sites.get(site_a()).expect("a site").clock(st.epoch);
        let night = clock.day_start(LocalDay(clock.local(st.now).day.0 + 1));
        st.now = night.saturating_add(Span::hours(hour));
        let mut init = crate::state::PersonInit::new("fresh", site_a());
        init.age = Some(30.0);
        let (me, _) = st.add_person(&or, init).expect("a person");
        st.set_control(
            me,
            ControlKind::External(we_contracts::keys::ControllerId(1)),
        )
        .expect("me");
        assert_eq!(st.people.get(me).expect("me").cursor, st.now);
        (st, me, move |m: i64| night.saturating_add(Span::minutes(m)))
    };
    for step in [30, 60, 720] {
        let (mut st, me, at) = fresh(12);
        for (from, to) in [(720, 1380), (1380, 1440)] {
            waits(&mut st, &or, me, &at, (from, to, step));
            let s = &body(&st, me).needs.sleep;
            assert!(
                !s.asleep && (s.since - at(420).total_ms() as f64 / 60_000.0).abs() < 1e-3,
                "minute {to}, waiting {step}: {s:?}"
            );
        }
        waits(&mut st, &or, me, &at, (1440, 1440 + 720, step));
        assert!(
            (slept_min(&st, me) - night(&st, me)).abs() < 1e-3,
            "waiting {step}: {:?}",
            body(&st, me).needs.sleep
        );

        let (mut st, me, at) = fresh(3);
        waits(&mut st, &or, me, &at, (180, 780, step));
        assert!(
            (slept_min(&st, me) - night(&st, me)).abs() < 1e-3,
            "waiting {step}: {:?}",
            body(&st, me).needs.sleep
        );
    }
    // One wait from noon till two in the morning: he has slept since midnight, to a minute before.
    let (mut st, me, at) = fresh(12);
    waits(&mut st, &or, me, &at, (720, 1440 + 120, 840));
    let s = &body(&st, me).needs.sleep;
    assert!(
        (s.since - at(1440).total_ms() as f64 / 60_000.0).abs() < 1e-3,
        "{s:?}"
    );
    assert!((slept_min(&st, me) - 119.0).abs() < 1e-3, "{s:?}");
}

/// He was brought to the clock as a bystander nobody drove, asleep for the whole night, and is taken
/// by a controller at that very instant: he is awake when he is asked, and sleeps the rest between
/// his waits. A sleep he chose himself runs on and he is asked at its end, and so does that of who is
/// not asked.
#[test]
fn a_bystander_taken_in_his_night_is_awake_when_he_is_asked() {
    let or = oracles(true);
    let taken = |busy: i64, chosen: i64, driven: bool| {
        let (mut st, me, at) = after_three_days(51, &or);
        bring_to_decision(&mut st, &or, me, at(180));
        assert!(body(&st, me).asleep(), "nobody drives him");
        if driven {
            st.set_control(
                me,
                ControlKind::External(we_contracts::keys::ControllerId(1)),
            )
            .expect("me");
        }
        let p = st.people.get_mut(me).expect("me");
        p.plan.busy_until = at(busy).minute().0;
        p.ext.woke = at(chosen).minute().0;
        bring_to_decision(&mut st, &or, me, at(180));
        assert_eq!(st.people.get(me).expect("me").cursor, at(180));
        (st, me, at)
    };
    // The minute his night ends in: it is as long as his age asks.
    let up = {
        let (st, me, _) = after_three_days(51, &or);
        night(&st, me).ceil() as i64
    };
    for (busy, chosen, driven) in [(up, 0, true), (0, up, true), (0, 0, false)] {
        let (st, me, _) = taken(busy, chosen, driven);
        assert!(
            body(&st, me).asleep(),
            "busy {busy}, chosen {chosen}, driven {driven}"
        );
        if driven {
            asked_when_awake(&st, me);
        }
    }
    let (mut st, me, at) = taken(180, 0, true);
    assert!(!body(&st, me).asleep());
    assert!(
        (slept_min(&st, me) - 180.0).abs() < 1e-3,
        "{:?}",
        body(&st, me).needs.sleep
    );
    waits(&mut st, &or, me, &at, (180, 720, 30));
    assert!(
        (slept_min(&st, me) - night(&st, me)).abs() < 1e-3,
        "{:?}",
        body(&st, me).needs.sleep
    );
}

/// The end of a sleep that the rounding of the body's clock puts just after the minute he is asked in is
/// no sleep to be waited out: he is awake, and is not held a minute longer.
#[test]
fn the_rounding_of_a_sleep_holds_nobody() {
    let or = oracles(true);
    let (mut st, me, at) = after_three_days(53, &or);
    st.set_control(
        me,
        ControlKind::External(we_contracts::keys::ControllerId(1)),
    )
    .expect("me");
    waits(&mut st, &or, me, &at, (0, 481, 481));
    let b = st
        .people
        .get_mut(me)
        .and_then(|p| p.body.as_mut())
        .expect("a body");
    let now = b.now_min();
    b.needs.sleep = we_body::needs::SleepAnchor {
        asleep: true,
        since: now - 480.0,
        s0: 0.5,
        until: now + 1e-6,
        q: None,
    };
    assert!(b.asleep());
    let busy = st.people.get(me).expect("me").plan.busy_until;
    bring_to_decision(&mut st, &or, me, at(481));
    assert!(!body(&st, me).asleep());
    assert_eq!(st.people.get(me).expect("me").plan.busy_until, busy);
}

/// Who acts day and night gets no off-screen night, and falls asleep from exhaustion (s06 3.21). That
/// sleep is not the night that is broken off when he is asked: it runs its eight hours, whether his body
/// rolled it in the step that brings him to the instant or a scene left him in it, and he is busy, so
/// not asked, until it is over.
#[test]
fn who_falls_asleep_from_exhaustion_sleeps_on_when_he_is_asked() {
    let or = oracles(true);
    // He has lived a night, and acts from the morning on.
    let acting = || {
        let (mut st, me, at) = after_three_days(53, &or);
        st.set_control(
            me,
            ControlKind::External(we_contracts::keys::ControllerId(1)),
        )
        .expect("me");
        waits(&mut st, &or, me, &at, (0, 481, 481));
        st.people.get_mut(me).expect("me").ext.onscreen = Some(at(481));
        (st, me, at)
    };

    let (mut st, me, at) = acting();
    let b = st
        .people
        .get_mut(me)
        .and_then(|p| p.body.as_mut())
        .expect("a body");
    // Lying, with a pressure that puts him to sleep in more than every second hour.
    b.posture = we_contracts::scales::Posture::LieDown;
    b.needs.sleep = we_body::needs::SleepAnchor::awake(b.now_min(), 0.99);
    let mut m = 481;
    while !body(&st, me).asleep() {
        m += 60;
        assert!(m <= 481 + 12 * 60, "he never falls asleep");
        bring_to_decision(&mut st, &or, me, at(m));
    }
    let doze = body(&st, me).needs.sleep.clone();
    // The dice fall at the full hours of the body, however he is brought up to the minute he is asked.
    let since = at(m).minute().0 as f64 - doze.since;
    assert!(
        (0.0..60.0).contains(&since),
        "asleep since the last hour: {doze:?}"
    );
    for later in [0, 60, 240] {
        bring_to_decision(&mut st, &or, me, at(m + later));
        assert!(body(&st, me).asleep(), "{later} minutes on");
        assert_eq!(body(&st, me).needs.sleep, doze);
        asked_when_awake(&st, me);
    }
    bring_to_decision(&mut st, &or, me, at(m + 481));
    assert!(!body(&st, me).asleep());
    assert!(
        (slept_min(&st, me) - night(&st, me)).abs() < 1e-3,
        "{:?}",
        body(&st, me).needs.sleep
    );

    // Dozed off in a scene that let him go at this instant.
    let (mut st, me, at) = acting();
    let ctx = st.step_ctx(me, at(481));
    let b = st
        .people
        .get_mut(me)
        .and_then(|p| p.body.as_mut())
        .expect("a body");
    b.fall_asleep(None, None, &ctx, &mut Vec::new());
    for m in [481, 541] {
        bring_to_decision(&mut st, &or, me, at(m));
        assert!(body(&st, me).asleep(), "minute {m}");
        asked_when_awake(&st, me);
    }
}

/// A body already at the instant is not stepped, and keeps its logged effort.
#[test]
fn a_body_at_the_instant_loses_no_logged_effort() {
    let or = oracles(true);
    let (mut st, ids) = world(42, &or);
    let (me, now) = (ids[3], st.now);
    let p = st.people.get_mut(me).expect("me");
    (p.ext.met_min, p.ext.met_cover_min) = (400, 10);
    assert!(catch_up_person(&mut st, &or, me, now).is_empty());
    tick(&mut st, &or, now);
    let ext = &st.people.get(me).expect("me").ext;
    assert_eq!((ext.met_min, ext.met_cover_min), (400, 10));
}

#[test]
fn the_effort_past_the_span_is_kept_for_the_next_step() {
    let mut ext = crate::state::PlanExt {
        met_min: 4800,
        met_cover_min: 480,
        ..Default::default()
    };
    assert_eq!(take_met(&mut ext, 120.0), Some(1.0));
    assert_eq!((ext.met_min, ext.met_cover_min), (3600, 360));
    // The rest of the night and then rest.
    assert_eq!(take_met(&mut ext, 1440.0), Some(1.0));
    assert_eq!((ext.met_min, ext.met_cover_min), (0, 0));
}

/// A healed wound leaves its number free, but the next wound does not take that of another.
#[test]
fn a_new_wound_takes_no_id_in_use() {
    let or = oracles(false);
    let (mut st, ids) = world(43, &or);
    let b = st
        .people
        .get_mut(ids[3])
        .and_then(|p| p.body.as_mut())
        .expect("a body");
    b.wounds.clear();
    let cut = WoundSpec {
        id: None,
        part: Some(we_core::scale::BodyPart::LeftArm),
        kind: WoundKind::Cut,
        severity: 1,
        bleed_ml_min: 0.0,
        dirty_water: false,
    };
    assert!(wound_body(b, &cut) && wound_body(b, &cut));
    let second = b.wounds[1].id;
    b.wounds.remove(0);
    assert!(wound_body(b, &cut));
    assert_eq!(b.wounds.len(), 2);
    assert!(b.wounds[0].id == second && b.wounds[1].id != second);
    // The last number there is: the new wound gets a free one.
    b.wounds[1].id = we_checks::WoundId(u64::MAX);
    assert!(wound_body(b, &cut));
    assert_eq!(b.wounds.len(), 3);
}

fn known(
    st: &WorldState,
    pid: PersonId,
    key: &str,
    at: Instant,
) -> Option<we_perception::knowledge::Value> {
    let fact = we_contracts::keys::FactId::new(key).expect("a fact key");
    st.knowledge
        .belief(ActorId::Person(pid), &fact, at)
        .map(|b| b.value)
}

/// Nobody forgets where he lives and what he does while he lives so, and he learns of a change
/// by living it.
#[test]
fn who_lives_his_life_does_not_forget_it() {
    use we_perception::knowledge::{seed::SEED_CONF, Learn, Value};
    let or = oracles(false);
    let (mut st, ids) = world(44, &or);
    let (me, start) = (ids[2], st.now);
    let who = ActorId::Person(me);
    crate::homes::assign(&mut st);
    let p = st.people.get(me).expect("me");
    let address = p.ext.address.as_ref().expect("a home").to_string();
    let job = p.core.occupation.clone().expect("a trade");
    let home = we_contracts::keys::FactId::new("home.address").expect("key");
    st.knowledge
        .learn(
            who,
            Learn::new(home, Value::text(address.clone()), start)
                .with_conf(SEED_CONF)
                .with_imp(0.85),
        )
        .expect("seeded");
    let day = |n: i64| start.saturating_add(Span::std_days(n));
    let mut last = 0;
    while last < 20 * 365 {
        last += OWN_LIFE_REHEARSE_DAYS;
        assert!(own_life(&mut st, site_a(), day(last)).is_empty());
        st.knowledge.forget_tick(day(last), None);
    }
    let same = |st: &WorldState, key: &str, want: &str, n: i64| {
        known(st, me, key, day(n)).is_some_and(|v| v.same(&Value::text(want)))
    };
    assert!(same(&st, "home.address", &address, last));
    assert!(same(&st, "work.occupation", &job, last));
    // Another trade is known the day it is lived.
    st.people.get_mut(me).expect("me").core.occupation = Some("miller".into());
    own_life(&mut st, site_a(), day(last + 1));
    assert!(same(&st, "work.occupation", "miller", last + 1));
    // The former one, rehearsed for twenty years, does not come back the day after.
    assert!(
        same(&st, "work.occupation", "miller", last + 2)
            && same(&st, "work.occupation", "miller", last + 20)
    );
    for n in 2..=61 {
        own_life(&mut st, site_a(), day(last + n));
    }
    let trade = we_contracts::keys::FactId::new("work.occupation").expect("key");
    let learnt = st.knowledge.memory(who).expect("a mind").records[&trade]
        .iter()
        .filter(|r| r.value.same(&Value::text("miller")))
        .count();
    assert_eq!(learnt, 1, "learnt once, then only kept up");
    // After twenty years nobody simulated, one day brings the present value back.
    let late = last + 20 * 365;
    own_life(&mut st, site_a(), day(late));
    assert!(
        same(&st, "home.address", &address, late) && same(&st, "work.occupation", "miller", late)
    );
}

/// Who was never told his address by the seeding does not begin to know it here.
#[test]
fn a_home_fact_nobody_seeded_is_not_begun() {
    let or = oracles(false);
    let (mut st, ids) = world(45, &or);
    crate::homes::assign(&mut st);
    let at = st.now.saturating_add(Span::std_days(1));
    own_life(&mut st, site_a(), at);
    assert_eq!(known(&st, ids[2], "home.address", at), None);
}
