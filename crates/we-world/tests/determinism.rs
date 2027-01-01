//! Determinism and life signs of the whole engine (integration round 1): the same seed gives the
//! same world, the same log and the same state hash after the same simulated time, another seed
//! gives another world; and the world lives: people eat, drink, sleep, work and talk, the weather
//! changes, people have birthdays, children are born and people die. A far skip (goldens:G6) is as
//! deterministic, and the rows of its years are in time order.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use std::collections::{BTreeMap, BTreeSet};
use we_core::canon::Hash128;
use we_core::id::{EventSeq, PolityId, SiteId, WorldSeed};
use we_core::record::MemStore;
use we_core::time::{Instant, Span};
use we_sim::SimEvent;
use we_world::{Engine, StopReason, WorldEvent};

fn full(seed: u64, persons: u32) -> Engine<MemStore> {
    Engine::genesis(WorldSeed(seed), &spec(persons), full_cfg(), MemStore::new())
        .expect("full genesis")
}

fn sim_events(e: &Engine<MemStore>) -> Vec<SimEvent> {
    e.god().events_of::<SimEvent>().unwrap()
}

/// The world-layer rows logged after `seq`, each with its instant, in log order.
fn rows_after(e: &Engine<MemStore>, seq: EventSeq) -> Vec<(Instant, SimEvent)> {
    let rows = e
        .god()
        .events(EventSeq(seq.0 + 1), EventSeq(u64::MAX))
        .unwrap();
    rows.iter()
        .filter_map(|(_, ev)| Some((ev.at, ev.decode::<SimEvent>().unwrap()?)))
        .collect()
}

/// Wars the home settlement knows of.
fn wars_of(e: &Engine<MemStore>, site: SiteId) -> BTreeSet<PolityId> {
    e.god()
        .site(site)
        .unwrap()
        .polity_now
        .as_ref()
        .map(|p| p.wars.clone())
        .unwrap_or_default()
}

fn alive(e: &Engine<MemStore>) -> usize {
    e.god()
        .state()
        .people
        .values()
        .filter(|p| p.core.alive)
        .count()
}

/// Finished actions by verb.
fn verbs(ev: &[SimEvent]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for e in ev {
        if let SimEvent::Action {
            verb, done: true, ..
        } = e
        {
            *out.entry(verb.as_str().to_string()).or_insert(0) += 1;
        }
    }
    out
}

#[test]
fn same_seed_gives_the_same_state_hash_and_another_seed_another_on_a_planet() {
    let (mut a, mut b, mut c) = (full(42, 12), full(42, 12), full(43, 12));
    assert_eq!(
        fingerprint_of(&a),
        fingerprint_of(&b),
        "genesis is a function of the seed"
    );
    assert_ne!(
        fingerprint_of(&a),
        fingerprint_of(&c),
        "another seed is another world"
    );
    assert_eq!(a.info(), b.info());
    for e in [&mut a, &mut b, &mut c] {
        let r = e.advance(Span::std_days(2)).unwrap();
        assert_eq!(r.stopped, StopReason::BudgetSpent);
    }
    assert_eq!(a.now(), b.now());
    assert_eq!(
        fingerprint_of(&a),
        fingerprint_of(&b),
        "two runs of one seed end in the same state"
    );
    assert_ne!(fingerprint_of(&a), fingerprint_of(&c));
    assert_ne!(fingerprint_of(&a), we_core::canon::Hash128::ZERO);
    // Not only the state: the logs are the same row for row.
    let (la, lb) = (sim_events(&a), sim_events(&b));
    assert!(!la.is_empty());
    assert_eq!(la.len(), lb.len());
    assert!(la == lb, "the event logs of two runs of one seed differ");
    // And the run goes on the same way after a long skip (Background tier, daily pipeline).
    for e in [&mut a, &mut b] {
        e.advance(Span::std_days(31)).unwrap();
    }
    assert_eq!(
        fingerprint_of(&a),
        fingerprint_of(&b),
        "a long skip is deterministic too"
    );
    // Every row carries the instant it happened at, not the end of the call that produced it:
    // the 31 skipped days are spread over the log, and the log never goes back in time.
    let rows = a
        .god()
        .events(we_core::id::EventSeq(1), we_core::id::EventSeq(u64::MAX))
        .unwrap();
    assert!(
        rows.windows(2).all(|w| w[0].1.at <= w[1].1.at),
        "the log goes back in time"
    );
    let days: std::collections::BTreeSet<i64> = rows
        .iter()
        .map(|(_, e)| e.at.minute().0.div_euclid(1440))
        .collect();
    assert!(
        days.len() >= 28,
        "events of {} distinct days in 33",
        days.len()
    );
}

/// goldens:G6: two runs of one seed through the same far skip end in the same world with the same log, the
/// new generation of residents included, and go on the same way. Another seed gives another world.
#[test]
fn a_far_skip_of_the_same_world_ends_in_the_same_world() {
    let (mut a, mut b, mut c) = (bare(95, 8), bare(95, 8), bare(96, 8));
    let start = a.head();
    for e in [&mut a, &mut b, &mut c] {
        let r = e.advance(Span::years(30).unwrap()).unwrap();
        assert_eq!(r.stopped, StopReason::BudgetSpent);
        assert!(e
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .iter()
            .any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. })));
        assert_eq!(e.roster().epoch.generation, 1);
        assert!(alive(e) > 0, "nobody lives after the skip");
    }
    assert_eq!(a.now(), b.now());
    assert_eq!(a.roster(), b.roster());
    assert_eq!(
        fingerprint_of(&a),
        fingerprint_of(&b),
        "two far skips of one seed end in the same state"
    );
    assert_ne!(fingerprint_of(&a), fingerprint_of(&c));
    assert!(
        rows_after(&a, start) == rows_after(&b, start),
        "the logs of two far skips of one seed differ"
    );
    let back = a.head();
    for e in [&mut a, &mut b] {
        e.advance(Span::std_days(2)).unwrap();
    }
    assert_eq!(
        fingerprint_of(&a),
        fingerprint_of(&b),
        "the newcomers of two far skips live differently"
    );
    let lived = rows_after(&a, back);
    assert!(
        lived
            .iter()
            .any(|(_, e)| matches!(e, SimEvent::Action { done: true, .. })),
        "the newcomers do nothing"
    );
    assert!(
        lived == rows_after(&b, back),
        "the logs after two far skips of one seed differ"
    );
}

/// Planet seed of the far skip of `the_yearly_rows_of_a_far_skip_are_in_time_order`: its home country has
/// neighbours to fight. The home country of seed 1 borders no other country and has no war.
const FAR_SEED: u64 = 2;

/// Years of that far skip: the home country of `FAR_SEED` is at war from year 26.
const FAR_YEARS: i64 = 80;

/// What a far skip of a planet world logged.
struct FarRun {
    home: SiteId,
    from: Instant,
    to: Instant,
    /// Wars of the home before and after the skip.
    wars: (BTreeSet<PolityId>, BTreeSet<PolityId>),
    rows: Vec<(Instant, SimEvent)>,
    fingerprint: Hash128,
}

fn far_run() -> FarRun {
    let mut e = full(FAR_SEED, 3);
    let (home, from, start) = (e.info().home_site, e.now(), e.head());
    let before = wars_of(&e, home);
    let r = e.advance(Span::years(FAR_YEARS).unwrap()).unwrap();
    assert_eq!(r.stopped, StopReason::BudgetSpent);
    FarRun {
        home,
        from,
        to: e.now(),
        wars: (before, wars_of(&e, home)),
        rows: rows_after(&e, start),
        fingerprint: fingerprint_of(&e),
    }
}

/// goldens:G6 (ARCHITECTURE.md 7.2): on a planet every Statistical site is settled year by year. The
/// rollups, wars and cataclysms of all sites stand in the log in time order. The home has one Rollup and
/// one RolledUp row per timeline year; a war begins and ends at the step of a year, never twice in a row,
/// and the war rows add up to the wars the site knows of at the end.
#[test]
fn the_yearly_rows_of_a_far_skip_are_in_time_order() {
    let (run, twin) = std::thread::scope(|s| {
        let (a, b) = (s.spawn(far_run), s.spawn(far_run));
        let done =
            |r: std::thread::Result<FarRun>| r.unwrap_or_else(|p| std::panic::resume_unwind(p));
        (done(a.join()), done(b.join()))
    });
    assert_eq!(
        run.fingerprint, twin.fingerprint,
        "two far skips of one planet end in the same state"
    );
    assert!(
        run.rows == twin.rows,
        "the logs of two far skips of one planet differ"
    );

    let yearly: Vec<(Instant, &SimEvent)> = run
        .rows
        .iter()
        .filter(|(_, e)| match e {
            SimEvent::Rollup { .. }
            | SimEvent::RolledUp { .. }
            | SimEvent::WarDeclared { .. }
            | SimEvent::WarEnded { .. } => true,
            SimEvent::Hazard { kind, .. } => kind.starts_with("cataclysm"),
            _ => false,
        })
        .map(|(t, e)| (*t, e))
        .collect();
    for w in yearly.windows(2) {
        assert!(w[0].0 <= w[1].0, "the log goes back in time: {w:?}");
    }
    assert!(
        yearly.iter().all(|(t, _)| run.from <= *t && *t <= run.to),
        "a row outside the skip"
    );

    // The days of the last, unfinished year are settled one by one after the yearly steps.
    let home: Vec<(Instant, &SimEvent)> = yearly
        .into_iter()
        .filter(|(_, e)| e.site() == Some(run.home))
        .collect();
    let steps = home.iter().filter(|(t, _)| t.year() < run.to.year());
    let years: Vec<i64> = steps
        .clone()
        .filter(|(_, e)| matches!(e, SimEvent::Rollup { .. }))
        .map(|(t, _)| t.year())
        .collect();
    // A year of many short local days is settled in equal parts (`we_sim::daily`), so each year has as many steps as the others.
    let mut of_year: BTreeMap<i64, usize> = BTreeMap::new();
    for year in &years {
        *of_year.entry(*year).or_default() += 1;
    }
    assert!(
        of_year.keys().copied().eq(run.from.year()..run.to.year()),
        "a step in every timeline year: {of_year:?}"
    );
    let parts = of_year.values().next().copied();
    assert!(
        of_year.values().all(|n| Some(*n) == parts),
        "as many steps in one year as in another: {of_year:?}"
    );
    assert_eq!(
        steps
            .clone()
            .filter(|(_, e)| matches!(e, SimEvent::RolledUp { .. }))
            .count(),
        years.len()
    );
    let onsets = steps
        .filter(|(_, e)| matches!(e, SimEvent::Hazard { kind, .. } if kind == "cataclysm"))
        .count();
    assert!(
        onsets > 0,
        "no cataclysm reaches the home in {FAR_YEARS} years"
    );

    let (mut open, after) = run.wars;
    let mut declared = 0;
    for (i, (t, e)) in home.iter().enumerate() {
        match e {
            SimEvent::Rollup { .. } => {
                let next = home.get(i + 1);
                assert!(
                    next.is_some_and(|(u, x)| u == t && matches!(x, SimEvent::RolledUp { .. })),
                    "{t:?}: {next:?}"
                );
                continue;
            }
            SimEvent::WarDeclared { enemy, .. } => {
                declared += 1;
                assert!(
                    open.insert(*enemy),
                    "{t:?}: the war with {enemy:?} is on already"
                );
            }
            SimEvent::WarEnded { enemy, .. } => {
                assert!(open.remove(enemy), "{t:?}: no war with {enemy:?} to end")
            }
            _ => continue,
        }
        if t.year() < run.to.year() {
            let step = home[i..]
                .iter()
                .find(|(_, x)| matches!(x, SimEvent::Rollup { .. }))
                .map(|(u, _)| *u);
            assert_eq!(step, Some(*t), "a war row stands at the step of its year");
        }
    }
    assert!(
        declared > 0,
        "the home country fights no war in {FAR_YEARS} years"
    );
    assert_eq!(open, after, "the war rows add up to the wars of the site");
}

#[test]
fn the_world_lives_people_eat_work_sleep_talk_and_the_weather_changes() {
    // Kin of the first household may live anywhere or nowhere; the nearest settlement is asked for.
    let asked = we_contracts::genesis::GenesisSpec {
        active_settlements: 2,
        ..spec(24)
    };
    let mut e = Engine::genesis(WorldSeed(42), &asked, full_cfg(), MemStore::new()).unwrap();
    let before = alive(&e);
    let home = e.info().home_site;
    let at_home = e
        .god()
        .state()
        .people
        .values()
        .filter(|p| p.core.alive && p.core.site == home)
        .count();
    assert_eq!(at_home, 24);
    assert!(before > at_home, "the other settlements have people too");
    // Everybody has a sex, a name and a household; several people have work.
    {
        let g = e.god();
        let people = &g.state().people;
        assert!(people
            .values()
            .all(|p| p.core.sex.is_some() && p.core.name.is_some()));
        assert!(
            people
                .values()
                .filter(|p| p.core.occupation.is_some())
                .count()
                >= 4
        );
    }
    let r = e.advance(Span::std_days(10)).unwrap();
    assert_eq!(r.stopped, StopReason::BudgetSpent);
    let ev = sim_events(&e);
    let v = verbs(&ev);
    for verb in ["eat", "drink", "sleep", "talk", "work"] {
        assert!(
            v.get(verb).copied().unwrap_or(0) > 0,
            "nobody did `{verb}` in ten days: {v:?}"
        );
    }
    let weather = ev
        .iter()
        .filter(|e| matches!(e, SimEvent::Weather { .. }))
        .count();
    assert!(weather >= 1, "no weather report in ten days");
    assert!(
        ev.iter().any(|e| matches!(e, SimEvent::Mind(_))),
        "no mind event in ten days"
    );
    // Nobody is killed by ordinary life at home: the home is a livable place.
    assert_eq!(
        alive(&e),
        before,
        "somebody died in ten ordinary days: {:?}",
        ev.iter()
            .filter(|e| matches!(e, SimEvent::PersonDied { .. }))
            .collect::<Vec<_>>()
    );
}

/// One seed of `people_age_are_born_and_die_over_a_year`: the per-seed invariants are checked
/// here; the counts and the model's expectation are summed over all seeds by the caller.
struct LifeRun {
    seed: u64,
    born: usize,
    died: usize,
    due_deaths: usize,
    /// Births that are certain: the pregnancies due in the window whose mother lives to the day.
    births_lo: f64,
    /// The birth rate over the fertile years of the window, and one birth more for each woman with child at its start.
    births_hi: f64,
    /// Births per partnered fertile woman-year of the home.
    rate: f64,
}

fn life_run(seed: u64, days: i64) -> LifeRun {
    use we_contracts::scales::Sex;
    use we_core::time::MINUTES_PER_YEAR;
    use we_sim::state::Maternity;
    use we_sim::vital::{partner_of, FERTILE_FROM_Y, FERTILE_TO_Y, NURSING_DAYS};
    let mut e = bare(seed, LIFE_PERSONS);
    let before = alive(&e);
    let first: BTreeSet<_> = e.god().state().people.iter().map(|(id, _)| id).collect();
    let (t0, t1) = {
        let now = e.now().minute().0;
        (now, now + days * we_core::time::STD_DAY_MINUTES)
    };
    let yr = MINUTES_PER_YEAR as f64;
    let (mut births_lo, mut births_hi) = (0.0, 0.0);
    let rate = we_sim::life::birth_rate(e.god().site(e.info().home_site).expect("home").tech);
    // The model's due deaths (w1 3.4: everybody dies at the scheduled instant) and the birth
    // exposure of every partnered woman (we-sim vital.rs), both from the state at genesis.
    let mut due: BTreeMap<we_core::id::PersonId, i64> = BTreeMap::new();
    {
        let st = e.god().state();
        for (id, p) in st.people.iter() {
            if !p.core.alive {
                continue;
            }
            if p.core.dies.minute().0 <= t1 {
                due.insert(id, p.core.dies.minute().0);
            }
            if p.core.sex != Some(Sex::Female) || p.body.is_none() {
                continue;
            }
            if let Some(Maternity::Pregnant { due, .. }) = &p.ext.maternity {
                births_hi += 1.0;
                if due.minute().0 <= t1 && *due < p.core.dies {
                    births_lo += 1.0;
                }
            }
            let Some(f) = partner_of(st, id) else {
                continue;
            };
            let born = p.core.born.minute().0;
            let last_child = st
                .people
                .values()
                .filter(|c| c.core.mother == Some(id))
                .map(|c| c.core.born.minute().0)
                .max();
            let from = [
                Some(t0),
                Some(born + (FERTILE_FROM_Y * yr).ceil() as i64),
                last_child.map(|b| b + NURSING_DAYS * 1440),
            ]
            .into_iter()
            .flatten()
            .max()
            .unwrap();
            let dies_f = st.people.get(f).map_or(t1, |x| x.core.dies.minute().0);
            let to = [
                t1,
                born + (FERTILE_TO_Y * yr).floor() as i64,
                p.core.dies.minute().0,
                dies_f,
            ]
            .into_iter()
            .min()
            .unwrap();
            let years = (to - from).max(0) as f64 / yr;
            births_hi += rate * years;
        }
    }
    e.advance(Span::std_days(days)).unwrap();
    assert_eq!(
        e.now().minute().0,
        t1,
        "seed {seed}: the advance did not end at the window end"
    );
    let ev = sim_events(&e);
    let born = ev
        .iter()
        .filter(|e| matches!(e, SimEvent::PersonBorn { .. }))
        .count();
    let birthdays = ev
        .iter()
        .filter(|e| matches!(e, SimEvent::Birthday { .. }))
        .count();
    let deaths: Vec<(we_core::id::PersonId, i64, String)> = ev
        .iter()
        .filter_map(|x| match x {
            SimEvent::PersonDied { who, at, cause } => Some((*who, at.minute().0, cause.clone())),
            _ => None,
        })
        .collect();
    let died = deaths.len();
    // Who finds no partner among the followed weds somebody of the other townspeople (`vital::wed_from_town`): from then on he
    // is followed too. He was counted in the settlement before.
    let now: BTreeSet<_> = e.god().state().people.iter().map(|(id, _)| id).collect();
    let children = ev.iter().filter_map(|x| match x {
        SimEvent::PersonBorn { who, .. } => Some(*who),
        _ => None,
    });
    let children: BTreeSet<_> = children.collect();
    let came: BTreeSet<_> = now.difference(&first).copied().collect();
    let came: BTreeSet<_> = came.difference(&children).copied().collect();
    let wed = |who| {
        let with = |x: &SimEvent| matches!(x, SimEvent::Wed { a, b, .. } if *a == who || *b == who);
        ev.iter().any(with)
    };
    for who in &came {
        let natural = &e.god().person(*who).unwrap().core.natural;
        let rows = ev
            .iter()
            .filter(|x| matches!(x, SimEvent::Materialised { who: w, .. } if w == who));
        assert!(
            natural.starts_with("town.") && wed(*who) && rows.count() == 1,
            "seed {seed}: {natural} came from nowhere"
        );
    }
    let people = e.god().site(e.info().home_site).unwrap().population;
    assert!(
        people >= alive(&e) as u64,
        "seed {seed}: more followed than there are"
    );
    let came = came.len();
    println!(
        "seed {seed}: born {born} (expected {births_lo:.2}..{births_hi:.2}), died {died} (due {}), wed from the town {came}, birthdays {birthdays}, alive {before} -> {}",
        due.len(),
        alive(&e)
    );
    assert!(
        (birthdays * 800) as i64 >= before as i64 * days,
        "seed {seed}: people do not age: {birthdays} birthdays of {before} people in {days} days"
    );
    assert_eq!(alive(&e), before + born + came - died, "seed {seed}");
    // Life goes on: the settlement is not dying out.
    assert!(
        alive(&e) * 10 >= before * 8,
        "seed {seed}: {} of {before} left after {days} days",
        alive(&e)
    );
    let g = e.god();
    // Whoever was due to die in the window died at that instant, or before it of something else than old age; any other
    // death has a cause and leaves the person dead; nobody died twice.
    for (who, at) in &due {
        let died = deaths.iter().find(|d| d.0 == *who);
        assert!(
            died.is_some_and(|(_, t, cause)| t == at || (t < at && cause != "old_age")),
            "seed {seed}: {who:?} was due to die at minute {at}: {died:?}"
        );
    }
    let mut seen = std::collections::BTreeSet::new();
    for (who, at, cause) in &deaths {
        assert!(seen.insert(*who), "seed {seed}: {who:?} died twice");
        assert!(!cause.is_empty(), "seed {seed}: a death without a cause");
        assert!(
            (t0..=t1).contains(at),
            "seed {seed}: {who:?} died at {at}, outside the window"
        );
        let p = g.person(*who).expect("the dead stay in the registry");
        assert!(
            !p.core.alive,
            "seed {seed}: {who:?} died ({cause}) but is alive"
        );
        if cause == "old_age" {
            assert_eq!(
                p.core.dies.minute().0,
                *at,
                "seed {seed}: {who:?} died of old age before the scheduled instant"
            );
        }
    }
    // The living are not overdue (w1 3.4 invariant: alive == dies > now, violent deaths aside).
    for (id, p) in g.state().people.iter() {
        if p.core.alive {
            assert!(
                p.core.dies.minute().0 > e.now().minute().0,
                "seed {seed}: {id:?} is alive past the scheduled death"
            );
        }
    }
    // A newborn is a member of its mother's household and has a name.
    for x in &ev {
        if let SimEvent::PersonBorn { who, mother, .. } = x {
            let (child, mum) = (
                g.person(*who).expect("child"),
                g.person(*mother).expect("mother"),
            );
            assert_eq!(child.core.mother, Some(*mother));
            assert_eq!(child.core.site, mum.core.site);
        }
    }
    LifeRun {
        seed,
        born,
        died,
        due_deaths: due.len(),
        births_lo,
        births_hi,
        rate,
    }
}

/// Births and deaths of a month come at their instants: a small part of what [`people_age_are_born_and_die_over_a_year`] asks of
/// eight worlds over a year. The seed is pinned: a child and a death are due in its first weeks.
#[test]
fn a_birth_and_a_death_come_at_their_instants() {
    let run = life_run(148, 31);
    assert!(
        run.births_lo >= 1.0 && run.due_deaths >= 1,
        "pin another seed"
    );
    assert!(run.born >= 1 && run.died >= run.due_deaths);
}

#[test]
fn people_age_are_born_and_die_over_a_year() {
    // Every seed of the fixed set runs in its own thread, a few at a time: the log of a year of one world takes a
    // gigabyte of memory.
    let some = |seeds: &[u64]| -> Vec<LifeRun> {
        std::thread::scope(|s| {
            let hs: Vec<_> = seeds
                .iter()
                .map(|&seed| s.spawn(move || life_run(seed, LIFE_DAYS)))
                .collect();
            hs.into_iter()
                .map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
                .collect()
        })
    };
    let runs: Vec<LifeRun> = LIFE_SEEDS.chunks(3).flat_map(some).collect();
    let born: usize = runs.iter().map(|r| r.born).sum();
    let died: usize = runs.iter().map(|r| r.died).sum();
    let due: usize = runs.iter().map(|r| r.due_deaths).sum();
    let (lo, hi): (f64, f64) = (
        runs.iter().map(|r| r.births_lo).sum(),
        runs.iter().map(|r| r.births_hi).sum(),
    );
    // Below stand the children on their way at the start; an illness can take the mother or the child, so 3 sigma
    // less. Above stands the birth rate of the exposure, 3 sigma more (variance <= mean).
    let (floor, ceil) = (lo - 3.0 * lo.sqrt(), hi + 3.0 * hi.sqrt());
    println!("{} seeds: born {born} (band {floor:.1}..{ceil:.1}, expected {lo:.1}..{hi:.1}), died {died} (due {due})", runs.len());
    assert!(
        lo >= 1.0,
        "nobody is with child at the start: the seed set says nothing about births"
    );
    assert!(born >= 1, "no child is born");
    assert!(
        (floor..=ceil).contains(&(born as f64)),
        "{born} births over {} seeds of {LIFE_PERSONS} people in {LIFE_DAYS} days, outside {floor:.1}..={ceil:.1} \
         (rate {BR} per partnered woman-year)",
        runs.len(),
        BR = runs[0].rate
    );
    // The death checks of the seeds are not vacuous: the window holds due deaths.
    assert!(due >= 1, "no death is due in any seed: the death checks say nothing; widen the window or the seed set");
    assert!(died >= due);
    for r in &runs {
        assert!(r.died >= r.due_deaths, "seed {}", r.seed);
    }
}

#[test]
fn candidates_and_the_god_view_give_the_same_life_stage() {
    let e = full(42, 12);
    let c = e.candidates(&we_world::BodyFilter::default());
    assert!(!c.is_empty());
    let mut by_species: BTreeMap<Option<we_contracts::keys::SpeciesId>, Vec<(f64, usize)>> =
        BTreeMap::new();
    for x in &c {
        let k = we_world::LIFE_STAGES
            .iter()
            .position(|s| *s == x.life_stage)
            .expect("a known life stage");
        assert_eq!(e.god().life_stage(x.person), Some(x.life_stage.as_str()));
        by_species
            .entry(x.species)
            .or_default()
            .push((x.age_years, k));
    }
    // Within one species the stage never goes down with age.
    for rows in by_species.values_mut() {
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(rows.windows(2).all(|w| w[0].1 <= w[1].1), "{rows:?}");
    }
}

/// The fixed seed set of `people_age_are_born_and_die_over_a_year` (not chosen by outcome).
const LIFE_SEEDS: [u64; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
const LIFE_PERSONS: u32 = 40;
const LIFE_DAYS: i64 = 400;
