use super::*;
use crate::ports::LocalExecutor;
use crate::tests::{oracles, req, state_diff, with_args, world};
use we_mind::person::ties::TieAxis;
use we_mind::person::verbs::verb;

fn later(at: Instant, min: i64) -> Instant {
    at.saturating_add(Span::minutes(min))
}

/// He begins it now.
fn begins(st: &mut WorldState, or: &WorldOracles, r: &ActionRequest) -> Outcome {
    let now = st.now;
    let (out, _) = run_after_road(st, or, &mut LocalExecutor, r, Some(now), 0, true);
    assert!(out.done, "{}: {:?}", r.verb.as_str(), out.verdict);
    out
}

/// He begins `whole` and is called away after `k` minutes, against who begins `short`, which lasts just so long.
fn cut_and_short(
    st: &WorldState,
    or: &WorldOracles,
    whole: &ActionRequest,
    short: &ActionRequest,
    k: i64,
) -> [WorldState; 2] {
    let who = whole.actor.person().expect("somebody");
    let end = later(st.now, k);
    [(whole, true), (short, false)].map(|(r, cut)| {
        let mut st = st.clone();
        begins(&mut st, or, r);
        if cut {
            st.break_off(who, end);
        }
        let over = settle(&mut st, or, end);
        assert_eq!(over.len(), 1);
        assert_eq!((over[0].who, over[0].at), (who, end));
        st
    })
}

/// A place of the day at which he can do it.
fn when_open(st: &WorldState, or: &WorldOracles, r: &ActionRequest) -> WorldState {
    let mut st = st.clone();
    for _ in 0..48 {
        if judge(&st, or, r).ok {
            return st;
        }
        st.now = later(st.now, 30);
    }
    panic!("{} is never possible", r.verb.as_str());
}

fn for_minutes(who: PersonId, v: &str, m: u32) -> ActionRequest {
    with_args(req(who, v), serde_json::json!({ "minutes": m }))
}

fn mood(st: &WorldState, who: PersonId, at: Instant) -> i32 {
    let p = st.people.get(who).expect("he");
    let t = we_mind::mind::mood::temper(&p.mind.nature);
    i32::from(
        p.mind
            .mood_at(t, at.minute().0, &we_mind::MindConfig::default().mood)
            .0,
    )
}

#[test]
fn a_rest_broken_off_is_a_short_rest() {
    let or = oracles(false);
    let (st, ids) = world(41, &or);
    let me = ids[0];
    let (long, short) = (for_minutes(me, "rest", 60), for_minutes(me, "rest", 20));
    let [cut, short] = cut_and_short(&st, &or, &long, &short, 20);
    assert_eq!(state_diff(&cut, &short), Vec::<String>::new());
    let gain = |x: &WorldState| mood(x, me, later(st.now, 20)) - mood(&st, me, later(st.now, 20));
    let mut whole = st.clone();
    begins(&mut whole, &or, &long);
    assert_eq!(gain(&whole), 0, "nothing in advance");
    settle(&mut whole, &or, later(st.now, 60));
    assert!(gain(&cut) > 0 && gain(&cut) < gain(&whole));
}

#[test]
fn a_shift_broken_off_is_a_short_shift() {
    let or = oracles(false);
    let (st, ids) = world(41, &or);
    let worker = |p: &&PersonId| st.people.get(**p).is_some_and(|p| p.econ.job.is_some());
    let me = *ids.iter().find(worker).expect("a worker");
    let (long, short) = (for_minutes(me, "work", 120), for_minutes(me, "work", 30));
    let st = when_open(&st, &or, &long);
    let [cut, short] = cut_and_short(&st, &or, &long, &short, 30);
    assert_eq!(state_diff(&cut, &short), Vec::<String>::new());
    let owed = |x: &WorldState| {
        let job = x.people.get(me).expect("me").econ.job.as_ref();
        job.expect("a job").owed_s
    };
    assert_eq!(owed(&cut) - owed(&st), 1800.0);
}

/// A lesson sinks in while he sleeps: a quarter of the night keeps a quarter of the day, the rest waits.
#[test]
fn a_sleep_broken_off_keeps_its_share_of_the_day() {
    let or = oracles(false);
    let (mut st, ids) = world(41, &or);
    let me = ids[0];
    let mind = &mut st.people.get_mut(me).expect("me").mind;
    mind.today.insert(SkillId::ATTENTION, 4.0);
    let day_min = st.clock_of(me).day_minutes();
    let age = crate::life::human_age(&or, &st.people.get(me).expect("me").core, st.now);
    let night = we_mind::agency::schedule::sleep_len(day_min, age);
    let quarter = i64::from(night / 4);
    let (long, short) = (
        for_minutes(me, "sleep", night),
        for_minutes(me, "sleep", night / 4),
    );
    let [cut, short] = cut_and_short(&st, &or, &long, &short, quarter);
    let of = |x: &WorldState| {
        let p = x.people.get(me).expect("me");
        let left = p.mind.today.get(&SkillId::ATTENTION).copied();
        (
            left,
            p.mind.hours.clone(),
            p.ext.woke,
            p.ext.met_min,
            p.ext.met_cover_min,
        )
    };
    assert_eq!(of(&cut), of(&short));
    let left = of(&cut).0.expect("the rest of the day");
    assert!((left - 3.0).abs() < 0.05, "{left}");
}

/// Seed 47 of the quakes: she left after a minute and had the mood and the ties of the whole talk.
#[test]
fn a_talk_gives_both_what_they_talked() {
    let or = oracles(false);
    let (mut st, ids) = world(41, &or);
    let (a, b) = (ids[0], ids[3]);
    // They have not met for a day.
    for row in st.ties.0.values_mut() {
        for tie in row.values_mut() {
            tie.last_m -= 1440;
        }
    }
    let mut talk = req(a, "talk");
    talk.target = Some(TargetRef::Actor(ActorId::Person(b)));
    let after = |k: i64| {
        let mut x = st.clone();
        begins(&mut x, &or, &talk);
        x.break_off(a, later(st.now, k));
        settle(&mut x, &or, later(st.now, 30));
        let end = later(st.now, 30);
        let close = |p, q| {
            let bases = crate::kin::pair_bases(&x, p, q);
            let now = end.minute().0;
            let of = |s: &WorldState| {
                i32::from(
                    s.ties
                        .value(p, q, TieAxis::Close, now, &bases, 1440, &or.mind.ties),
                )
            };
            of(&x) - of(&st)
        };
        let need = |p| {
            let of = |s: &WorldState| s.people.get(p).expect("p").ext.last_talk;
            of(&x) - of(&st)
        };
        let felt = |p| mood(&x, p, end) - mood(&st, p, end);
        (
            [close(a, b), close(b, a)],
            [felt(a), felt(b)],
            [need(a), need(b)],
        )
    };
    let (whole, half, minute, none) = (after(30), after(15), after(1), after(0));
    assert_eq!((whole.0, half.0, minute.0), ([2, 2], [1, 1], [0, 0]));
    for i in 0..2 {
        assert!(
            whole.1[i] > half.1[i] && half.1[i] > 0,
            "{whole:?} {half:?}"
        );
        assert!(minute.1[i] <= 1 && minute.2[i] <= whole.2[i] / 30 + 1);
        assert!(half.2[i] * 2 <= whole.2[i] + 1);
    }
    assert_eq!(none, ([0, 0], [0, 0], [0, 0]));
}

/// Whoever is left standing turns to something else at that minute, and has no more of the talk than the other.
#[test]
fn who_is_left_alone_talks_no_longer() {
    let or = oracles(false);
    let (mut st, ids) = world(41, &or);
    let (a, b) = (ids[0], ids[3]);
    let mut talk = req(a, "talk");
    talk.target = Some(TargetRef::Actor(ActorId::Person(b)));
    begins(&mut st, &or, &talk);
    let p = st.people.get_mut(a).expect("a");
    p.plan.busy_until = later(st.now, 30).minute().0;
    let at = later(st.now, 6);
    st.end_contacts(ActorId::Person(b), at);
    assert_eq!(st.people.get(a).expect("a").plan.busy_until, at.minute().0);
    assert_eq!(st.fallen, [(a, at)], "the queue asks him anew");
    let over = settle(&mut st, &or, at);
    assert_eq!(over.len(), 1);
    assert!(st.doings.is_empty());
}

/// He eats what he had time for; the rest of the plate goes back, and no grain is lost on the way.
#[test]
fn a_meal_broken_off_leaves_the_rest_in_the_larder() {
    let or = oracles(false);
    let (mut st, ids) = world(41, &or);
    let me = ids[0];
    let mine = FoodAt::Of(Party::Person(me));
    crate::larder::stock(&mut st, mine, &[("bread", 2.0)]);
    let b = st.people.get_mut(me).and_then(|p| p.body.as_mut());
    b.expect("a body").needs.reserves.store_kcal -= 900.0;
    let store = |x: &WorldState| x.people.get(me).expect("me").econ.larder.kg();
    let gut = |x: &WorldState| {
        let b = x.people.get(me).and_then(|p| p.body.as_ref());
        b.expect("a body").needs.reserves.gut_kcal
    };
    let all = |x: &WorldState| store(x) + x.doings.food_kg() + x.matter_out.kg();
    let before = all(&st);
    let after = |k: i64| {
        let mut x = st.clone();
        begins(&mut x, &or, &req(me, "eat"));
        assert!(store(&x) < store(&st), "nobody else eats from his plate");
        assert_eq!(gut(&x), gut(&st), "nothing eaten in advance");
        // What the ground takes up is in no lump of this world.
        assert!((all(&x) - before).abs() < 1e-9);
        x.break_off(me, later(st.now, k));
        settle(&mut x, &or, later(st.now, 30));
        assert!(x.doings.is_empty());
        (store(&st) - store(&x), gut(&x) - gut(&st))
    };
    let (whole, third, none) = (after(30), after(10), after(0));
    assert!(whole.0 > 0.1 && whole.1 > 100.0, "{whole:?}");
    assert!(
        (third.0 * 3.0 - whole.0).abs() < 1e-6,
        "{third:?} {whole:?}"
    );
    assert!((third.1 * 3.0 - whole.1).abs() < 3.0, "{third:?} {whole:?}");
    assert!(none.0.abs() < 1e-9 && none.1 == 0.0);
}

/// What changes hands at the counter changes hands at the end: who is called away before has his coin and no bread.
#[test]
fn a_purchase_broken_off_costs_and_gives_nothing() {
    let or = oracles(false);
    let (mut st, ids) = world(41, &or);
    let me = ids[0];
    let site = st.people.get(me).expect("me").core.site;
    crate::larder::stock(&mut st, FoodAt::Market(site), &[("bread", 50.0)]);
    st.people.get_mut(me).expect("me").econ.wallet.cash = Money(100_000);
    let buy = with_args(
        req(me, "buy"),
        serde_json::json!({"good": "bread", "count": 2}),
    );
    let st = when_open(&st, &or, &buy);
    let have = |x: &WorldState| {
        let e = &x.people.get(me).expect("me").econ;
        (e.wallet.cash, e.larder.kg())
    };
    let after = |k: i64| {
        let mut x = st.clone();
        begins(&mut x, &or, &buy);
        assert_eq!(have(&x), have(&st));
        x.break_off(me, later(st.now, k));
        settle(&mut x, &or, later(st.now, 20));
        have(&x)
    };
    assert_eq!(after(19), have(&st));
    let (cash, kg) = after(20);
    assert!(cash < have(&st).0 && kg > have(&st).1);
}

/// Whoever drives him from outside calls him away before the end: he has lived what he lived till then.
#[test]
fn a_driven_person_called_away_has_only_his_minutes() {
    let or = oracles(false);
    let (st, ids) = world(41, &or);
    let me = ids[0];
    let end = later(st.now, 60);
    let after = |freed: i64| {
        let mut x = st.clone();
        begins(&mut x, &or, &for_minutes(me, "rest", 60));
        let p = x.people.get_mut(me).expect("me");
        p.control = ControlKind::External(we_contracts::keys::ControllerId(1));
        p.plan.busy_until = later(st.now, freed).minute().0;
        heed(&mut x);
        settle(&mut x, &or, end);
        mood(&x, me, end) - mood(&st, me, end)
    };
    let (whole, part, none) = (after(60), after(20), after(0));
    assert!(whole > part && part > 0 && none == 0, "{whole} {part}");
}

/// People who leave each other in the middle of a talk do so at the same minute, and keep the same, however time is cut.
#[test]
fn what_is_broken_off_is_the_same_however_time_is_cut() {
    let or = oracles(true);
    let (start, _) = world(33, &or);
    let total = 3 * 1440;
    let [(one, a), (days, b), (odd, c)] = [total, 1440, 397].map(|piece| {
        let (mut st, mut cuts, mut left) = (start.clone(), Vec::new(), total);
        while left > 0 {
            let ev = crate::daily::advance_minutes(
                &mut st,
                &or,
                &mut crate::action::NoExecutor,
                piece.min(left),
            );
            let cut = |e: &SimEvent| matches!(e, SimEvent::LeftOff { whole: false, .. });
            cuts.extend(ev.expect("advance").into_iter().filter(cut));
            left -= piece;
        }
        (st, cuts)
    });
    assert!(!a.is_empty(), "nobody was called away");
    assert_eq!((&a, &a), (&b, &c));
    assert_eq!(state_diff(&one, &days), Vec::<String>::new());
    assert_eq!(state_diff(&one, &odd), Vec::<String>::new());
}

/// One act at a time: what he begins ends what he was at, and who dies has what he lived.
#[test]
fn a_new_act_and_death_end_the_old_one() {
    let or = oracles(false);
    let (mut st, ids) = world(41, &or);
    let (me, start) = (ids[0], st.now);
    begins(&mut st, &or, &for_minutes(me, "rest", 60));
    st.now = later(start, 10);
    begins(&mut st, &or, &req(me, "wash"));
    assert_eq!(
        st.people.get(me).expect("me").ext.met_min,
        13 * 10 + 20 * 20
    );
    let at = later(start, 15);
    let ev = crate::life::apply_deaths_at(&mut st, &or, &[(me, "test".to_string(), at)]);
    let left = ev.iter().find_map(|(t, e)| match e {
        SimEvent::LeftOff {
            verb, whole, at, ..
        } => Some((verb.as_str().to_string(), *whole, *at == *t)),
        _ => None,
    });
    assert_eq!(left, Some((verb::WASH.to_string(), false, true)));
    assert!(st.doings.is_empty());
}
