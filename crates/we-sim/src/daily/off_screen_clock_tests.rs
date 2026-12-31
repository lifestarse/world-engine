//! Tests of the personal clocks of people off screen: who returns, is born or dies in a skip, and whom a scene holds.

use super::*;
use crate::action::{NoExecutor, FLEE};
use crate::tests::{oracles, site_a, site_b, world};
use std::collections::BTreeMap;
use we_core::time::Span;

/// Minutes from the last meal, drink, sleep, wash and talk of the living to their personal clock.
fn needs(st: &WorldState) -> BTreeMap<PersonId, [i64; 5]> {
    let age = |p: &crate::state::Person| {
        [
            p.ext.last_meal,
            p.ext.last_drink,
            p.ext.woke,
            p.ext.last_wash,
            p.ext.last_talk,
        ]
        .map(|m| p.plan.busy_until - m)
    };
    st.people
        .iter()
        .filter(|(_, p)| p.core.alive)
        .map(|(id, p)| (id, age(p)))
        .collect()
}

/// A day in focus, then a skip in the given steps with every site at `lod`. With `dies` the lifespan
/// of that person ends so many minutes into the skip.
fn skipped(
    or: &WorldOracles,
    lod: Lod,
    steps: &[i64],
    dies: Option<(PersonId, i64)>,
) -> (WorldState, BTreeMap<PersonId, [i64; 5]>) {
    let (mut st, _) = world(44, or);
    // Only who can pay his food comes back without hunger.
    for (_, p) in st.people.iter_mut() {
        p.econ.wallet.cash = we_core::units::Money(100_000);
    }
    advance_minutes(&mut st, or, &mut NoExecutor, 1440).expect("a day in focus");
    let before = needs(&st);
    if let Some((pid, m)) = dies {
        let at = st.now.saturating_add(Span::minutes(m));
        st.people.get_mut(pid).expect("p").core.dies = at;
    }
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, lod).expect("lod");
    }
    for m in steps {
        advance_minutes(&mut st, or, &mut NoExecutor, *m).expect("skip");
    }
    (st, before)
}

/// The personal clocks go along with a skip, with and without a fold in it. A panic of
/// its last night is then no reason to flee in the hours before it, none of which is lived again.
#[test]
fn who_returns_to_focus_acts_from_the_present_on() {
    for lod in [Lod::Background, Lod::Statistical] {
        for max_catchup_days in [5, 400] {
            let case = format!("{lod:?}, fold beyond {max_catchup_days} days");
            let mut or = oracles(true);
            or.cfg.max_catchup_days = max_catchup_days;
            let (mut st, before) = skipped(&or, lod, &[1440 * 40], None);
            let back = st.now;
            let after = needs(&st);
            assert!(
                after.keys().any(|pid| before.contains_key(pid)),
                "{case}: somebody lives through the skip"
            );
            for (pid, ages) in &after {
                let p = st.people.get(*pid).expect("p");
                assert_eq!(p.plan.busy_until, back.minute().0, "{case}: {pid:?}");
                // a child born in the skip has no needs from before it
                if let Some(old) = before.get(pid) {
                    assert_eq!(ages, old, "{case}: {pid:?} was fed and slept off screen");
                }
                assert!(
                    st.agenda
                        .iter()
                        .any(|w| (w.0, w.1, w.2) == (back, crate::state::PHASE_WAKE, pid.0)),
                    "{case}: {pid:?} wakes at the clock"
                );
            }

            st.set_site_lod(site_a(), Lod::Active).expect("lod");
            let residents = st.residents(site_a());
            // a day ago: long gone by now, at its full strength on any older personal clock
            let night = back.saturating_add(Span::minutes(-1440));
            crate::hazards::frighten(
                &mut st,
                &or,
                night,
                "test",
                residents.iter().map(|p| (*p, 100.0)),
            );
            for pid in &residents {
                let fear = st
                    .people
                    .get(*pid)
                    .expect("p")
                    .mind
                    .fear
                    .at(night.minute().0, &or.mind.morale);
                assert!(
                    fear >= or.mind.morale.flee_threshold,
                    "{case}: {pid:?} {fear}"
                );
            }
            let ev = advance_minutes(&mut st, &or, &mut NoExecutor, 1440).expect("advance");
            let mut acted = 0;
            for e in &ev {
                let SimEvent::Action {
                    actor, verb, start, ..
                } = e
                else {
                    continue;
                };
                assert!(
                    *start >= back,
                    "{case}: {actor:?} starts {verb:?} at {start:?}, before the return at {back:?}"
                );
                assert_ne!(
                    verb.as_str(),
                    FLEE,
                    "{case}: {actor:?} flees from a danger of yesterday"
                );
                acted += 1;
            }
            assert!(acted > 0, "{case}: life goes on");
        }
    }
}

/// Who is held by a scene of a site out of focus is not fed off screen meanwhile (`bodies`), so
/// neither the clock nor the needs move.
#[test]
fn a_person_held_by_a_scene_does_not_pass_the_hours_off_screen() {
    let or = oracles(true);
    let (mut st, ids) = world(44, &or);
    let (held, free) = (ids[0], ids[1]);
    st.set_site_lod(site_a(), Lod::Background).expect("lod");
    st.people.get_mut(held).expect("p").scene_held = Some(we_core::id::SceneId(1));
    let clock = |st: &WorldState, pid: PersonId| {
        let p = st.people.get(pid).expect("p");
        (p.plan.busy_until, p.ext.last_meal, p.ext.woke)
    };
    let before = clock(&st, held);
    advance_minutes(&mut st, &or, &mut NoExecutor, 120).expect("advance");
    assert_eq!(clock(&st, held), before);
    assert_eq!(clock(&st, free).0, st.now.minute().0);
}

/// A child born in a far skip does not act out the days between its birth and the clock.
#[test]
fn a_child_born_in_a_skip_acts_from_the_present_on() {
    use crate::state::{Maternity, Relation};
    use we_contracts::scales::Sex;
    let or = oracles(true);
    // the same world without NPC turns shows the clock a child starts from
    let mut still = oracles(true);
    still.cfg.step_limit = 0;
    for seed in 1..=3 {
        let (mut st, ids) = world(seed, &or);
        for (_, p) in st.people.iter_mut() {
            p.econ.wallet.cash = we_core::units::Money(100_000);
        }
        let (father, mother) = (ids[0], ids[1]);
        for (pid, sex, relation, head) in [
            (father, Sex::Male, Relation::Head, None),
            (mother, Sex::Female, Relation::Wife, Some(father)),
        ] {
            let core = &mut st.people.get_mut(pid).expect("parent").core;
            (core.sex, core.relation, core.head, core.dies) =
                (Some(sex), Some(relation), head, Instant::MAX);
        }
        let clock = st.sites.get(site_a()).expect("a").clock(st.epoch);
        let day = clock.local(st.now).day.0 + 20;
        let due = clock.day_start(LocalDay(day));
        st.people.get_mut(mother).expect("mother").ext.maternity = Some(Maternity::Pregnant {
            father,
            conceived: due.saturating_add(Span::minutes(-280 * 1440)),
            due,
        });
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, Lod::Statistical).expect("lod");
        }
        // the skip ends in the middle of the fourth day after the birth
        let back = clock
            .day_start(LocalDay(day + 4))
            .saturating_add(Span::minutes(600));
        let ev = advance(&mut st, &or, &mut NoExecutor, back).expect("skip");
        let child = ev
            .iter()
            .find_map(|e| match e {
                SimEvent::PersonBorn { who, mother: m, .. } if *m == mother => Some(*who),
                _ => None,
            })
            .expect("a birth in the skip");
        st.set_site_lod(site_a(), Lod::Active).expect("lod");

        let mut quiet = st.clone();
        let ev = advance_minutes(&mut quiet, &still, &mut NoExecutor, 60).expect("advance");
        assert!(
            !ev.iter().any(|e| matches!(e, SimEvent::PersonBorn { .. })),
            "seed {seed}: nobody is born twice"
        );
        let p = quiet.people.get(child).expect("child");
        assert!(p.core.alive && p.core.born < back, "seed {seed}");
        // A small child has no turns of its own: its clock goes with the world's (`pass_unwatched`).
        assert_eq!(
            p.plan.busy_until,
            quiet.now.minute().0,
            "seed {seed}: the clock of the child"
        );
        assert_eq!(
            needs(&quiet)[&child],
            [0; 5],
            "seed {seed}: fed and slept off screen since the birth"
        );
        assert!(
            quiet
                .agenda
                .iter()
                .any(|w| (w.0, w.1, w.2) == (quiet.now, crate::state::PHASE_WAKE, child.0)),
            "seed {seed}: it wakes at the clock"
        );

        let ev = advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
        for e in &ev {
            let SimEvent::Action {
                actor, verb, start, ..
            } = e
            else {
                continue;
            };
            assert!(*start >= back, "seed {seed}: {actor:?} starts {verb:?} at {start:?}, before the return at {back:?}");
        }
    }
}

/// The clocks of the people off screen do not depend on how the skip is split (w1 6.1).
#[test]
fn a_split_skip_brings_the_same_people_back() {
    let or = oracles(true);
    for lod in [Lod::Background, Lod::Statistical] {
        let run = |steps: &[i64]| {
            let (mut st, _) = skipped(&or, lod, steps, None);
            st.set_site_lod(site_a(), Lod::Active).expect("lod");
            advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
            st.fingerprint().expect("fp")
        };
        assert_eq!(
            run(&[1440 * 20]),
            run(&[1440 * 5 + 77, 1440 * 15 - 77]),
            "{lod:?}"
        );
    }
}

/// Nor do those of a person who dies in the skip, here ten minutes after the split point: the
/// clock, the needs and the wake-up stop at the death, in a slice as in a fold.
#[test]
fn a_split_skip_leaves_the_same_dead_behind() {
    let who = world(44, &oracles(true)).1[2];
    let (split, dies) = (1440 * 5 + 77, 1440 * 5 + 87);
    for lod in [Lod::Background, Lod::Statistical] {
        for max_catchup_days in [5, 400] {
            let case = format!("{lod:?}, fold beyond {max_catchup_days} days");
            let mut or = oracles(true);
            or.cfg.max_catchup_days = max_catchup_days;
            let run = |steps: &[i64]| {
                let (st, _) = skipped(&or, lod, steps, Some((who, dies)));
                let p = st.people.get(who).expect("p");
                let death = p.core.dies;
                assert!(!p.core.alive, "{case}");
                assert_eq!(
                    st.now.since(death).as_minutes_floor(),
                    1440 * 20 - dies,
                    "{case}: dead of the lifespan"
                );
                // no daily boundary moves the clock between the split point and the death
                let cut = death.saturating_add(Span::minutes(split - dies));
                assert!(
                    st.sites.values().all(|s| s
                        .clock(st.epoch)
                        .days_between(cut, death)
                        .next()
                        .is_none()),
                    "{case}"
                );
                assert_eq!(p.plan.busy_until, death.minute().0, "{case}");
                let x = &p.ext;
                let wakes: Vec<Instant> = st
                    .agenda
                    .iter()
                    .filter(|w| (w.1, w.2) == (crate::state::PHASE_WAKE, who.0))
                    .map(|w| w.0)
                    .collect();
                assert_eq!(wakes, [death], "{case}");
                (
                    [x.last_meal, x.last_drink, x.woke, x.last_wash, x.last_talk],
                    st.fingerprint().expect("fp"),
                )
            };
            let (whole, parts) = (run(&[1440 * 20]), run(&[split, 1440 * 20 - split]));
            assert_eq!(whole.0, parts.0, "{case}");
            // How many days are folded depends on the split (a fold steps only the bodies of the
            // hurt and the ill), so the whole state is compared without one.
            if max_catchup_days == 400 {
                assert_eq!(whole.1, parts.1, "{case}");
            }
        }
    }
}
