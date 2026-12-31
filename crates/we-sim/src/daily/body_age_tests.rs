//! Tests of how bodies age in folds, in the Statistical tier and in days caught up later, with deaths, split skips and refused ages.

use super::*;
use crate::tests::{oracles, world};
use we_core::time::{Span, MINUTES_PER_YEAR};

fn body(st: &WorldState, pid: PersonId) -> &Body {
    st.people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("body")
}

/// Weight of what is left of a dead person, kg: his body lies there as matter.
fn left_kg(st: &WorldState, pid: PersonId) -> f64 {
    let p = st.people.get(pid).expect("person");
    assert!(
        !p.core.alive && p.body.is_none(),
        "the dead have no body that lives"
    );
    let item = crate::remains::remains_of(st, pid);
    // Who had no place to stand lies at none that anybody knows.
    let stray = || {
        let his = |l: &we_contracts::lump::Lump| l.was.as_ref().and_then(|w| w.person) == Some(pid);
        st.strays.iter().map(|s| &s.lump).find(|l| his(l))
    };
    let lump = item
        .and_then(|i| st.items.get(i)?.lump.as_ref())
        .or_else(stray);
    lump.expect("his remains")
        .stuff
        .values()
        .map(|g| g.kg())
        .sum()
}

fn age_gaps(ev: &[SimEvent]) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match e {
            SimEvent::Gap { code } if code.starts_with(BODY_AGE_GAP) => Some(code.clone()),
            _ => None,
        })
        .collect()
}

/// The fold of every site up to `to`: with no catch-up days nothing is left for the slices of an advance.
fn fold_to(st: &mut WorldState, to: Instant) -> Vec<SimEvent> {
    let mut or = oracles(false);
    or.cfg.max_catchup_days = 0;
    // Nobody falls ill: a course of an illness would move the weight.
    or.body
        .illnesses
        .values_mut()
        .for_each(|s| (s.contagion, s.herd_leap, s.wild_leap) = (0.0, 0.0, 0.0));
    fold_timed(st, &or, to)
        .into_iter()
        .map(|(_, e)| e)
        .collect()
}

/// Only `pid` is left alive: the days of a fold of decades are cheap to live, and the others do not matter
/// to its body. It can pay its food all its life.
fn alone(st: &mut WorldState, pid: PersonId) {
    for (id, p) in st.people.iter_mut() {
        p.core.alive = id == pid;
        p.econ.wallet.cash = we_core::units::Money(1_000_000_000);
    }
}

#[test]
fn a_child_folded_past_the_end_of_growth_does_not_depend_on_the_split() {
    let or = oracles(false);
    let years = |y: i64| Span::minutes(y * MINUTES_PER_YEAR);
    // Somebody of 17, sure to live through the fold: three years of growth, and four after it.
    let start = || {
        let (mut st, _) = world(71, &or);
        let mut init = crate::state::PersonInit::new("child".to_string(), crate::tests::site_a());
        init.age = Some(17.0);
        let child = st.add_person(&or, init).expect("person").0;
        alone(&mut st, child);
        let core = &mut st.people.get_mut(child).expect("child").core;
        core.dies = core.born.saturating_add(years(90));
        let born = core.born;
        (st, child, born)
    };
    let (mut one, child, born) = start();
    fold_to(&mut one, born.saturating_add(years(24)));
    let (mut two, _, _) = start();
    fold_to(&mut two, born.saturating_add(years(20)));
    // Bodies age at midnights: the skip that ends on the birthday leaves the day it falls in to the next one, and two days
    // later the growth is over.
    let day = 1.0 / (MINUTES_PER_YEAR as f64 / 1440.0);
    let age = body(&two, child).profile.age;
    assert!(20.0 - day < age && age <= 20.0, "{age}");
    fold_to(
        &mut two,
        born.saturating_add(years(20))
            .saturating_add(Span::std_days(3)),
    );
    let grown = body(&two, child).clone();
    fold_to(&mut two, born.saturating_add(years(24)));
    let (a, b) = (body(&one, child), body(&two, child));
    assert_eq!(a.profile.age, b.profile.age);
    assert!(24.0 - day < a.profile.age && a.profile.age <= 24.0);
    let (ra, rb, rg) = (&a.needs.reserves, &b.needs.reserves, &grown.needs.reserves);
    for (what, one, two, at_20) in [
        ("cm", a.profile.cm, b.profile.cm, grown.profile.cm),
        ("reserves cm", ra.cm, rb.cm, rg.cm),
        ("kg", ra.kg, rb.kg, rg.kg),
        ("kg0", ra.kg0, rb.kg0, rg.kg0),
        ("lean0", ra.lean0_kg, rb.lean0_kg, rg.lean0_kg),
        ("fat", ra.fat_kg, rb.fat_kg, rg.fat_kg),
    ] {
        assert!(
            (one - two).abs() < 1e-9,
            "{what}: {one} in one fold, {two} in two"
        );
        assert!(
            (one - at_20).abs() < 1e-9,
            "{what}: growth ended at 20 with {at_20}, now {one}"
        );
    }
}

#[test]
fn a_body_a_fold_cannot_age_is_a_gap() {
    let mut or = oracles(false);
    or.cfg.max_catchup_days = 0;
    // Outside the -1..=1 the physical body accepts: `grow_to` refuses it.
    let start = || {
        let (mut st, ids) = world(72, &or);
        st.people
            .get_mut(ids[2])
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .profile
            .fitness = 2.0;
        let to = st.now.saturating_add(Span::std_days(30));
        (st, vec![format!("{BODY_AGE_GAP}:{:?}:fitness", ids[2])], to)
    };
    let (mut st, want, to) = start();
    assert_eq!(age_gaps(&fold_to(&mut st, to)), want, "fold");
    let (mut st, want, to) = start();
    assert_eq!(
        age_gaps(&catch_up(&mut st, &or, to)),
        want,
        "the skipped days of a catch-up"
    );
}

#[test]
fn nobody_ages_past_the_death_inside_skipped_days() {
    let mut or = oracles(false);
    or.cfg.max_catchup_days = 0;
    for path in ["catch_up", "fold"] {
        let (mut st, ids) = world(73, &or);
        let who = ids[2];
        let dies = st.now.saturating_add(Span::std_days(3));
        st.people.get_mut(who).expect("person").core.dies = dies;
        let until = st.now.saturating_add(Span::std_days(30));
        let kg0 = body(&st, who).needs.reserves.kg;
        if path == "fold" {
            fold_to(&mut st, until);
        } else {
            catch_up(&mut st, &or, until);
        }
        let core = &st.people.get(who).expect("person").core;
        assert!(!core.alive, "{path}");
        assert_eq!(core.dies, dies, "{path}");
        // A body that had gone on to the thirtieth day without a bite would be lighter by kilograms.
        let kg = left_kg(&st, who);
        assert!(
            (kg - kg0).abs() < 3.0,
            "{path}: {kg0} kg alive, {kg} kg dead"
        );
    }
}

#[test]
fn a_child_who_dies_inside_a_fold_leaves_the_body_of_its_death_whatever_the_split() {
    let or = oracles(false);
    let years = |y: i64| Span::minutes(y * MINUTES_PER_YEAR);
    // The 8-year-old of the shared world dies at 19; the folds end at the given ages.
    let fold = |ends: &[i64]| {
        let (mut st, ids) = world(74, &or);
        alone(&mut st, ids[4]);
        let core = &mut st.people.get_mut(ids[4]).expect("child").core;
        let born = core.born;
        core.dies = born.saturating_add(years(19));
        let kg0 = body(&st, ids[4]).needs.reserves.kg;
        for &y in ends {
            fold_to(&mut st, born.saturating_add(years(y)));
        }
        let core = &st.people.get(ids[4]).expect("child").core;
        assert_eq!(
            (core.alive, core.dies),
            (false, born.saturating_add(years(19)))
        );
        let kg = left_kg(&st, ids[4]);
        assert!(kg > 1.5 * kg0, "grew up before the death: {kg0} -> {kg} kg");
        kg
    };
    let (one, two) = (fold(&[21]), fold(&[14, 21]));
    assert!(
        (one - two).abs() < 1e-9,
        "kg: {one} in one fold, {two} in two"
    );
}

/// The shared world with every site in the Statistical tier, as in a far skip.
fn statistical_world(seed: u64, or: &WorldOracles) -> (WorldState, Vec<PersonId>) {
    let (mut st, ids) = world(seed, or);
    let sites: Vec<SiteId> = st.sites.keys().collect();
    for s in sites {
        st.set_site_lod(s, Lod::Statistical).expect("lod");
    }
    (st, ids)
}

fn day_start_of(st: &WorldState, pid: PersonId, at: Instant) -> Instant {
    let clock = st.clock_of(pid);
    clock.day_start(clock.local(at).day)
}

#[test]
fn a_far_skip_ages_the_statistical_sites_to_its_last_day() {
    let or = oracles(false);
    // Six years and a part of a day: a fold to the grid, then a tail of one to two blocks of
    // `max_catchup_days` in which no daily pipeline runs.
    let total = 6 * MINUTES_PER_YEAR + 300;
    let skip = |parts: &[i64]| {
        let (mut st, ids) = statistical_world(76, &or);
        let child = ids[4];
        let core = &mut st.people.get_mut(child).expect("child").core;
        core.dies = core
            .born
            .saturating_add(Span::minutes(90 * MINUTES_PER_YEAR));
        let cm0 = body(&st, child).profile.cm;
        for &m in parts {
            advance_minutes(&mut st, &or, &mut crate::action::NoExecutor, m).expect("advance");
        }
        let want = st
            .people
            .get(child)
            .expect("child")
            .core
            .age_years(day_start_of(&st, child, st.now));
        let b = body(&st, child).clone();
        assert!(want > 13.9, "the child is about 14: {want}");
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
        assert!(
            b.profile.cm > cm0 + 10.0,
            "grew up: {cm0} -> {}",
            b.profile.cm
        );
        b
    };
    let (one, two) = (
        skip(&[total]),
        skip(&[1000 * 1440 + 77, total - 1000 * 1440 - 77]),
    );
    assert!(
        (one.profile.cm - two.profile.cm).abs() < 1e-9,
        "cm: {} in one skip, {} in two",
        one.profile.cm,
        two.profile.cm
    );
    assert!(
        (one.needs.reserves.kg - two.needs.reserves.kg).abs() < 1e-9,
        "kg: {} in one skip, {} in two",
        one.needs.reserves.kg,
        two.needs.reserves.kg
    );
}

#[test]
fn the_statistical_tier_does_not_depend_on_how_an_advance_is_cut() {
    // Shorter than a block: no fold runs. Exact fingerprints, not a tolerance (ARCHITECTURE.md 7.2).
    let or = oracles(false);
    let total = 60 * 1440;
    // Every site Statistical, or the first one Active beside a Statistical one of another longitude.
    let run = |active: bool, parts: &[i64]| {
        let (mut st, ids) = statistical_world(79, &or);
        if active {
            st.set_site_lod(crate::tests::site_a(), Lod::Active)
                .expect("lod");
        }
        // Nobody goes hungry at the site that is lived: the test is about age.
        for (_, p) in st.people.iter_mut() {
            p.econ.wallet.cash = we_core::units::Money(1_000_000_000);
        }
        let start = st.now;
        let unfit = ids[5];
        let child = &mut st.people.get_mut(ids[4]).expect("child").core;
        child.dies = child
            .born
            .saturating_add(Span::minutes(90 * MINUTES_PER_YEAR));
        // A death inside the span cuts the advance too, and a body that refuses its age is a gap.
        st.people.get_mut(ids[2]).expect("person").core.dies =
            start.saturating_add(Span::minutes(3 * 1440 + 100));
        st.people
            .get_mut(unfit)
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .profile
            .fitness = 2.0;
        let (age0, mut gaps) = (body(&st, ids[4]).profile.age, Vec::new());
        for &m in parts {
            let until = st.now.saturating_add(Span::minutes(m));
            let ev = advance_timed(&mut st, &or, &mut crate::action::NoExecutor, until)
                .expect("advance");
            assert!(
                ev.windows(2).all(|w| w[0].0 <= w[1].0),
                "stamps never decrease"
            );
            gaps.extend(
                ev.into_iter()
                    .filter(|(_, e)| !age_gaps(core::slice::from_ref(e)).is_empty()),
            );
        }
        // Told once, at the first day start of the site.
        let clock = st.clock_of(unfit);
        let first_day = clock.day_start(LocalDay(clock.local(start).day.0 + 1));
        assert_eq!(
            gaps,
            vec![(
                first_day,
                SimEvent::Gap {
                    code: format!("{BODY_AGE_GAP}:{unfit:?}:fitness")
                }
            )]
        );
        assert_eq!(st.now, start.saturating_add(Span::minutes(total)));
        assert!(body(&st, ids[4]).profile.age > age0, "the child aged");
        assert!(!st.people.get(ids[2]).expect("person").core.alive);
        let bodies: Vec<Option<Body>> = ids
            .iter()
            .map(|id| st.people.get(*id).and_then(|p| p.body.clone()))
            .collect();
        (bodies, st.fingerprint().expect("fp"))
    };
    let mut small = vec![977; (total / 977) as usize];
    small.push(total % 977);
    for active in [false, true] {
        let one = run(active, &[total]);
        for parts in [
            vec![30 * 1440, 30 * 1440],
            vec![1000, 7777, total - 8777],
            small.clone(),
        ] {
            let cut = run(active, &parts);
            assert_eq!(
                one.0,
                cut.0,
                "bodies, {} calls, active={active}",
                parts.len()
            );
            assert_eq!(
                one.1,
                cut.1,
                "fingerprint, {} calls, active={active}",
                parts.len()
            );
        }
    }
}

#[test]
fn the_statistical_tier_ages_to_the_last_day_before_a_death_and_reports_a_refusal() {
    // Shorter than a block: no fold runs, so only the Statistical tier ages anybody.
    let or = oracles(false);
    let (mut st, ids) = statistical_world(77, &or);
    let (who, unfit) = (ids[2], ids[0]);
    let dies = st.now.saturating_add(Span::minutes(3 * 1440 + 100));
    st.people.get_mut(who).expect("person").core.dies = dies;
    st.people
        .get_mut(unfit)
        .and_then(|p| p.body.as_mut())
        .expect("body")
        .profile
        .fitness = 2.0;
    let kg0 = body(&st, who).needs.reserves.kg;
    let ev =
        advance_minutes(&mut st, &or, &mut crate::action::NoExecutor, 30 * 1440).expect("advance");
    assert_eq!(
        age_gaps(&ev),
        vec![format!("{BODY_AGE_GAP}:{unfit:?}:fitness")]
    );
    let core = &st.people.get(who).expect("person").core;
    assert_eq!((core.alive, core.dies), (false, dies));
    let kg = left_kg(&st, who);
    assert!((kg - kg0).abs() < 3.0, "{kg0} kg alive, {kg} kg dead");
}

#[test]
fn a_day_caught_up_later_makes_nobody_younger() {
    let or = oracles(false);
    let (mut st, ids) = world(78, &or);
    let p = st.people.get_mut(ids[4]).expect("child");
    p.core.dies = p
        .core
        .born
        .saturating_add(Span::minutes(90 * MINUTES_PER_YEAR));
    let at = |half_years: i64| {
        p.core
            .born
            .saturating_add(Span::minutes(half_years * MINUTES_PER_YEAR / 2))
    };
    let (late, early) = (at(41), at(39));
    age_body(p, &WorldOracles::bare(), late).expect("20.5 years");
    let grown = p.body.clone();
    assert_eq!(grown.as_ref().map(|b| b.profile.age), Some(20.5));
    age_body(p, &WorldOracles::bare(), early).expect("19.5 years");
    assert_eq!(p.body, grown);
}
