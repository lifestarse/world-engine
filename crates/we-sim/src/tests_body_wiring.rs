//! The body model wired into the world layer: bodies age with their persons (life:WB-07) and a wound
//! outside the schema is a gap of the world (requests:REQ-SIM-29). Each test fails without its fix.
use crate::action::NoExecutor;
use crate::daily::{advance_minutes, catch_up, fold_timed, wound_row_gap, WOUND_ROW_GAP};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::{Creature, PersonInit, WorldState};
use crate::tests::{oracles, site_a, world};
use we_body::body::Body;
use we_body::types::Wound;
use we_checks::WoundId;
use we_contracts::scales::WoundKind;
use we_core::id::{ActorId, CreatureId, PersonId, SceneId};
use we_core::scale::BodyPart;
use we_core::sched::Lod;
use we_core::time::{Instant, Span};

const DAY: i64 = 1440;

/// The shared test world with site A off screen: everybody can pay for his food and is fed, watered and rested by the
/// daily tick, so only the body wiring is under test (no actions).
fn quiet_world(seed: u64, or: &WorldOracles) -> (WorldState, Vec<PersonId>) {
    let (mut st, ids) = world(seed, or);
    st.set_site_lod(site_a(), Lod::Background).expect("lod");
    for (_, p) in st.people.iter_mut() {
        p.econ.wallet.cash = we_core::units::Money(1_000_000);
    }
    (st, ids)
}

fn body(st: &WorldState, pid: PersonId) -> &Body {
    st.people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("body")
}

/// The end of the last local day the pipeline settled at site A.
fn last_boundary(st: &WorldState) -> Instant {
    st.site(site_a()).expect("site").daily_done
}

/// The body and its reserves are exactly as old as the person was at `at`.
fn assert_body_age(st: &WorldState, pid: PersonId, at: Instant) {
    let p = st.person(pid).expect("person");
    assert!(
        p.core.alive,
        "{:?} died: {:?}",
        p.core.natural,
        body(st, pid).vit.death_cause
    );
    let want = p.core.age_years(at);
    let b = body(st, pid);
    assert!(
        (b.profile.age - want).abs() < 1e-9,
        "profile age {} vs identity age {want}",
        b.profile.age
    );
    assert!(
        (b.needs.reserves.age - want).abs() < 1e-9,
        "reserves age {} vs identity age {want}",
        b.needs.reserves.age
    );
}

fn wound(id: u64, severity: u8, now: Instant) -> Wound {
    let mut w = Wound::new(
        WoundId(id),
        BodyPart::LeftArm,
        WoundKind::Blunt,
        1,
        0.0,
        now,
    );
    // `Wound::new` clamps the severity; a stored row can carry any value.
    w.severity = severity;
    w
}

fn gaps_of(ev: &[SimEvent], code: &str) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match e {
            SimEvent::Gap { code: c } if c.split(':').next() == Some(code) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn wb07_a_child_ages_and_grows_day_by_day() {
    let or = oracles(false);
    let (mut st, ids) = quiet_world(61, &or);
    let child = ids[4];
    let (age0, cm0, r_cm0) = (
        body(&st, child).profile.age,
        body(&st, child).profile.cm,
        body(&st, child).needs.reserves.cm,
    );
    advance_minutes(&mut st, &or, &mut NoExecutor, DAY * 120).expect("advance");
    assert_body_age(&st, child, last_boundary(&st));
    let b = body(&st, child);
    assert!(b.profile.age > age0 + 0.3, "{age0} -> {}", b.profile.age);
    assert!(
        b.profile.cm > cm0 + 1.0,
        "about 5 cm a year: {cm0} -> {}",
        b.profile.cm
    );
    assert!(
        b.needs.reserves.cm > r_cm0 + 1.0,
        "{r_cm0} -> {}",
        b.needs.reserves.cm
    );
    assert!(b.vit.alive);
}

#[test]
fn wb07_an_adult_ages_without_growing() {
    let or = oracles(false);
    let (mut st, ids) = quiet_world(62, &or);
    let adult = ids[2];
    let (age0, cm0) = (body(&st, adult).profile.age, body(&st, adult).profile.cm);
    advance_minutes(&mut st, &or, &mut NoExecutor, DAY * 30).expect("advance");
    assert_body_age(&st, adult, last_boundary(&st));
    assert!(body(&st, adult).profile.age > age0);
    assert_eq!(body(&st, adult).profile.cm, cm0);
    assert_eq!(body(&st, adult).needs.reserves.cm, cm0);
}

#[test]
fn wb07_a_newborn_lives_and_grows() {
    let or = oracles(false);
    let (mut st, _) = quiet_world(63, &or);
    let mut init = PersonInit::new("newborn", site_a());
    init.age = Some(0.0);
    let (baby, _) = st.add_person(&or, init).expect("newborn");
    st.people.get_mut(baby).expect("baby").econ.wallet.cash = we_core::units::Money(1_000_000);
    let cm0 = body(&st, baby).profile.cm;
    advance_minutes(&mut st, &or, &mut NoExecutor, DAY * 60).expect("advance");
    assert_body_age(&st, baby, last_boundary(&st));
    assert!(
        body(&st, baby).profile.cm > cm0 + 2.0,
        "{cm0} -> {}",
        body(&st, baby).profile.cm
    );
}

#[test]
fn wb07_folded_days_age_the_body() {
    // The fold itself, before any daily tick could catch up: with no catch-up days it reaches its end.
    let mut or = oracles(false);
    or.cfg.max_catchup_days = 0;
    let (mut st, ids) = quiet_world(64, &or);
    let (child, held) = (ids[4], ids[3]);
    st.people.get_mut(held).expect("held").scene_held = Some(SceneId(1));
    let (cm0, held_age) = (body(&st, child).profile.cm, body(&st, held).profile.age);
    let to = st.now.saturating_add(Span::minutes(DAY * 100));
    assert!(!fold_timed(&mut st, &or, to).is_empty());
    // Bodies age at midnights, in a fold as in the days that are lived.
    assert!(last_boundary(&st) <= to);
    assert_body_age(&st, child, last_boundary(&st));
    assert!(body(&st, child).profile.cm > cm0);
    assert_eq!(
        body(&st, held).profile.age,
        held_age,
        "a scene owns the body it holds"
    );

    // The days a catch-up skips (here all of them).
    let (mut st, ids) = quiet_world(64, &or);
    let until = st.now.saturating_add(Span::minutes(DAY * 30));
    let ev = catch_up(&mut st, &or, until);
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Rollup { .. })));
    assert!(
        !ev.iter().any(|e| matches!(e, SimEvent::Background { .. })),
        "no day was lived in full"
    );
    assert_body_age(&st, ids[4], last_boundary(&st));

    // The fold inside an advance. With no catch-up days the fold reaches the end of the call, so no
    // daily tick runs after it: a later tick would set the same absolute age and hide a fold that
    // aged nobody. The end is past the last boundary, and the hours after it are the next midnight's.
    let (mut st, ids) = quiet_world(64, &or);
    let (until, cm0) = (
        st.now.saturating_add(Span::minutes(DAY * 60 + 300)),
        body(&st, ids[4]).profile.cm,
    );
    let ev = advance_minutes(&mut st, &or, &mut NoExecutor, DAY * 60 + 300).expect("advance");
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Rollup { .. })));
    assert_eq!(st.now, until);
    assert!(last_boundary(&st) < until, "the end is inside a day");
    assert_body_age(&st, ids[4], last_boundary(&st));
    assert!(body(&st, ids[4]).profile.cm > cm0);
}

#[test]
fn wb07_a_person_released_by_a_scene_catches_up() {
    let or = oracles(false);
    let (mut st, ids) = quiet_world(65, &or);
    let child = ids[4];
    let age0 = body(&st, child).profile.age;
    st.people.get_mut(child).expect("child").scene_held = Some(SceneId(1));
    advance_minutes(&mut st, &or, &mut NoExecutor, DAY * 2).expect("advance");
    assert_eq!(body(&st, child).profile.age, age0);
    st.people.get_mut(child).expect("child").scene_held = None;
    advance_minutes(&mut st, &or, &mut NoExecutor, DAY).expect("advance");
    assert_body_age(&st, child, last_boundary(&st));
}

#[test]
fn wb07_a_body_that_cannot_age_is_one_gap() {
    let or = oracles(false);
    let (mut st, ids) = quiet_world(66, &or);
    let who = ids[2];
    // Outside the -1..=1 the physical body accepts: `grow_to` refuses it every day.
    st.people
        .get_mut(who)
        .and_then(|p| p.body.as_mut())
        .expect("body")
        .profile
        .fitness = 2.0;
    let ev = advance_minutes(&mut st, &or, &mut NoExecutor, DAY * 5).expect("advance");
    assert_eq!(
        gaps_of(&ev, "sim.body.age"),
        vec![format!("sim.body.age:{who:?}:fitness")]
    );
}

#[test]
fn req_sim_29_an_unfit_wound_is_one_gap_of_the_world() {
    let or = oracles(false);
    let (mut st, ids) = quiet_world(67, &or);
    let (hurt, fine) = (ids[0], ids[2]);
    let now = st.now;
    st.people
        .get_mut(hurt)
        .and_then(|p| p.body.as_mut())
        .expect("body")
        .wounds
        .extend([wound(9, 9, now), wound(5, 1, now), wound(3, 9, now)]);
    st.people
        .get_mut(fine)
        .and_then(|p| p.body.as_mut())
        .expect("body")
        .wounds
        .push(wound(4, 1, now));
    assert_eq!(
        wound_row_gap(ActorId::Person(hurt), body(&st, hurt)),
        None,
        "not reported before the body stepped"
    );
    let ev = advance_minutes(&mut st, &or, &mut NoExecutor, DAY * 5).expect("advance");
    // One gap over all the days, naming the person and only the unfit wounds, in id order.
    let want = format!(
        "{WOUND_ROW_GAP}:{:?}:{},{}",
        ActorId::Person(hurt),
        WoundId(3),
        WoundId(9)
    );
    assert_eq!(gaps_of(&ev, "sim.body.wound_row"), vec![want]);
    assert_eq!(wound_row_gap(ActorId::Person(fine), body(&st, fine)), None);
}

#[test]
fn req_sim_29_an_unfit_wound_of_a_creature_is_one_gap() {
    let or = oracles(false);
    let (mut st, ids) = quiet_world(68, &or);
    let mut b = body(&st, ids[0]).clone();
    let age0 = b.profile.age;
    b.wounds.push(wound(7, 9, st.now));
    let id = CreatureId(77);
    st.creatures.insert(
        id,
        Creature {
            id,
            species: None,
            site: site_a(),
            alive: true,
            body: Some(b),
            cursor: None,
            name: String::new(),
        },
    );
    let ev = advance_minutes(&mut st, &or, &mut NoExecutor, DAY * 3).expect("advance");
    let want = format!("{WOUND_ROW_GAP}:{:?}:{}", ActorId::Creature(id), WoundId(7));
    assert_eq!(gaps_of(&ev, "sim.body.wound_row"), vec![want]);
    let c = st
        .creatures
        .get(id)
        .and_then(|c| c.body.as_ref())
        .expect("creature body");
    assert_eq!(
        c.profile.age, age0,
        "a creature has no identity age to follow"
    );
}
