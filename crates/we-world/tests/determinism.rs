//! Determinism and life signs of the whole engine (integration round 1): the same seed gives the
//! same world, the same log and the same state hash after the same simulated time, another seed
//! gives another world; and the world lives: people eat, drink, sleep, work and talk, the weather
//! changes, people have birthdays, children are born and people die.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use std::collections::BTreeMap;
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_core::time::Span;
use we_sim::SimEvent;
use we_world::{Engine, StopReason};

fn full(seed: u64, persons: u32) -> Engine<MemStore> {
    Engine::genesis(WorldSeed(seed), &spec(persons), full_cfg(), MemStore::new()).expect("full genesis")
}

fn sim_events(e: &Engine<MemStore>) -> Vec<SimEvent> {
    e.god().events_of::<SimEvent>().unwrap()
}

fn alive(e: &Engine<MemStore>) -> usize {
    e.god().state().people.values().filter(|p| p.core.alive).count()
}

/// Finished actions by verb.
fn verbs(ev: &[SimEvent]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for e in ev {
        if let SimEvent::Action { verb, done: true, .. } = e {
            *out.entry(verb.as_str().to_string()).or_insert(0) += 1;
        }
    }
    out
}

#[test]
fn same_seed_gives_the_same_state_hash_and_another_seed_another_on_a_planet() {
    let (mut a, mut b, mut c) = (full(42, 12), full(42, 12), full(43, 12));
    assert_eq!(fingerprint_of(&a), fingerprint_of(&b), "genesis is a function of the seed");
    assert_ne!(fingerprint_of(&a), fingerprint_of(&c), "another seed is another world");
    assert_eq!(a.info(), b.info());
    for e in [&mut a, &mut b, &mut c] {
        let r = e.advance(Span::std_days(4)).unwrap();
        assert_eq!(r.stopped, StopReason::BudgetSpent);
    }
    assert_eq!(a.now(), b.now());
    assert_eq!(fingerprint_of(&a), fingerprint_of(&b), "two runs of one seed end in the same state");
    assert_ne!(fingerprint_of(&a), fingerprint_of(&c));
    assert_ne!(fingerprint_of(&a), we_core::canon::Hash128::ZERO);
    // Not only the state: the logs are the same row for row.
    let (la, lb) = (sim_events(&a), sim_events(&b));
    assert!(!la.is_empty());
    assert_eq!(la.len(), lb.len());
    assert!(la == lb, "the event logs of two runs of one seed differ");
    // And the run goes on the same way after a long skip (Background tier, daily pipeline).
    for e in [&mut a, &mut b] {
        e.advance(Span::std_days(45)).unwrap();
    }
    assert_eq!(fingerprint_of(&a), fingerprint_of(&b), "a long skip is deterministic too");
    // Every row carries the instant it happened at, not the end of the call that produced it:
    // the 45 skipped days are spread over the log, and the log never goes back in time.
    let rows = a.god().events(we_core::id::EventSeq(1), we_core::id::EventSeq(u64::MAX)).unwrap();
    assert!(rows.windows(2).all(|w| w[0].1.at <= w[1].1.at), "the log goes back in time");
    let days: std::collections::BTreeSet<i64> = rows.iter().map(|(_, e)| e.at.minute().0.div_euclid(1440)).collect();
    assert!(days.len() >= 40, "events of {} distinct days in 49", days.len());
}

#[test]
fn the_world_lives_people_eat_work_sleep_talk_and_the_weather_changes() {
    let mut e = full(42, 24);
    let before = alive(&e);
    assert_eq!(before, 24);
    // Everybody has a sex, a name and a household; several people have work.
    {
        let g = e.god();
        let people = &g.state().people;
        assert!(people.values().all(|p| p.core.sex.is_some() && p.core.name.is_some()));
        assert!(people.values().filter(|p| p.core.occupation.is_some()).count() >= 4);
    }
    let r = e.advance(Span::std_days(10)).unwrap();
    assert_eq!(r.stopped, StopReason::BudgetSpent);
    let ev = sim_events(&e);
    let v = verbs(&ev);
    for verb in ["eat", "drink", "sleep", "talk", "work"] {
        assert!(v.get(verb).copied().unwrap_or(0) > 0, "nobody did `{verb}` in ten days: {v:?}");
    }
    let weather = ev.iter().filter(|e| matches!(e, SimEvent::Weather { .. })).count();
    assert!(weather >= 1, "no weather report in ten days");
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Mind(_))), "no mind event in ten days");
    // Nobody is killed by ordinary life at home: the home is a livable place.
    assert!(!e.god().harsh_home());
    assert_eq!(alive(&e), before, "somebody died in ten ordinary days: {:?}", ev.iter().filter(|e| matches!(e, SimEvent::PersonDied { .. })).collect::<Vec<_>>());
}

/// One seed of `people_age_are_born_and_die_over_a_year`: the per-seed invariants are checked
/// here; the counts and the model's expectation are summed over all seeds by the caller.
struct LifeRun {
    seed: u64,
    born: usize,
    died: usize,
    due_deaths: usize,
    /// Expected births under at most one birth per mother in the window (`sum 1 - e^-rT`).
    births_lo: f64,
    /// Expected births without the birth interval (`sum r T`).
    births_hi: f64,
}

fn life_run(seed: u64) -> LifeRun {
    use we_contracts::scales::Sex;
    use we_core::time::MINUTES_PER_YEAR;
    use we_sim::vital::{partner_of, BIRTHS_PER_WOMAN_YEAR, BIRTH_GAP_DAYS, FERTILE_FROM_Y, FERTILE_TO_Y};
    let mut e = bare(seed, LIFE_PERSONS);
    let before = alive(&e);
    let (t0, t1) = {
        let now = e.now().minute().0;
        (now, now + LIFE_DAYS * we_core::time::STD_DAY_MINUTES)
    };
    let yr = MINUTES_PER_YEAR as f64;
    let (mut births_lo, mut births_hi) = (0.0, 0.0);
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
            let Some(f) = partner_of(st, id) else { continue };
            let born = p.core.born.minute().0;
            let last_child = st.people.values().filter(|c| c.core.mother == Some(id)).map(|c| c.core.born.minute().0).max();
            let from = [Some(t0), Some(born + (FERTILE_FROM_Y * yr).ceil() as i64), last_child.map(|b| b + BIRTH_GAP_DAYS * 1440)].into_iter().flatten().max().unwrap();
            let dies_f = st.people.get(f).map_or(t1, |x| x.core.dies.minute().0);
            let to = [t1, born + (FERTILE_TO_Y * yr).floor() as i64, p.core.dies.minute().0, dies_f].into_iter().min().unwrap();
            let years = (to - from).max(0) as f64 / yr;
            births_hi += BIRTHS_PER_WOMAN_YEAR * years;
            births_lo += 1.0 - we_core::math::exp(-BIRTHS_PER_WOMAN_YEAR * years);
        }
    }
    e.advance(Span::std_days(LIFE_DAYS)).unwrap();
    assert_eq!(e.now().minute().0, t1, "seed {seed}: the advance did not end at the window end");
    let ev = sim_events(&e);
    let born = ev.iter().filter(|e| matches!(e, SimEvent::PersonBorn { .. })).count();
    let birthdays = ev.iter().filter(|e| matches!(e, SimEvent::Birthday { .. })).count();
    let deaths: Vec<(we_core::id::PersonId, i64, String)> = ev
        .iter()
        .filter_map(|x| match x {
            SimEvent::PersonDied { who, at, cause } => Some((*who, at.minute().0, cause.clone())),
            _ => None,
        })
        .collect();
    let died = deaths.len();
    println!(
        "seed {seed}: born {born} (expected {births_lo:.2}..{births_hi:.2}), died {died} (due {}), birthdays {birthdays}, alive {before} -> {}",
        due.len(),
        alive(&e)
    );
    assert!(birthdays >= before / 2, "seed {seed}: people do not age: {birthdays} birthdays of {before} people in {LIFE_DAYS} days");
    assert_eq!(alive(&e), before + born - died, "seed {seed}");
    // Life goes on: the settlement is not dying out.
    assert!(alive(&e) * 10 >= before * 8, "seed {seed}: {} of {before} left after {LIFE_DAYS} days", alive(&e));
    let g = e.god();
    // Every death due in the window happened, at its scheduled instant, of old age; any other
    // death has a cause and leaves the person dead; nobody died twice.
    let lifespan: BTreeMap<we_core::id::PersonId, i64> = deaths.iter().filter(|d| d.2 == "lifespan").map(|d| (d.0, d.1)).collect();
    for (who, at) in &due {
        assert_eq!(lifespan.get(who), Some(at), "seed {seed}: {who:?} was due to die at minute {at} and did not");
    }
    let mut seen = std::collections::BTreeSet::new();
    for (who, at, cause) in &deaths {
        assert!(seen.insert(*who), "seed {seed}: {who:?} died twice");
        assert!(!cause.is_empty(), "seed {seed}: a death without a cause");
        assert!((t0..=t1).contains(at), "seed {seed}: {who:?} died at {at}, outside the window");
        let p = g.person(*who).expect("the dead stay in the registry");
        assert!(!p.core.alive, "seed {seed}: {who:?} died ({cause}) but is alive");
        if cause == "lifespan" {
            assert_eq!(p.core.dies.minute().0, *at, "seed {seed}: {who:?} died of old age before the scheduled instant");
        }
    }
    // The living are not overdue (w1 3.4 invariant: alive == dies > now, violent deaths aside).
    for (id, p) in g.state().people.iter() {
        if p.core.alive {
            assert!(p.core.dies.minute().0 > e.now().minute().0, "seed {seed}: {id:?} is alive past the scheduled death");
        }
    }
    // A newborn is a member of its mother's household and has a name.
    for x in &ev {
        if let SimEvent::PersonBorn { who, mother, .. } = x {
            let (child, mum) = (g.person(*who).expect("child"), g.person(*mother).expect("mother"));
            assert_eq!(child.core.mother, Some(*mother));
            assert_eq!(child.core.site, mum.core.site);
        }
    }
    LifeRun { seed, born, died, due_deaths: due.len(), births_lo, births_hi }
}

#[test]
fn people_age_are_born_and_die_over_a_year() {
    // Every seed of the fixed set runs in its own thread (about two minutes in all).
    let runs: Vec<LifeRun> = std::thread::scope(|s| {
        let hs: Vec<_> = LIFE_SEEDS.iter().map(|&seed| s.spawn(move || life_run(seed))).collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p))).collect()
    });
    let born: usize = runs.iter().map(|r| r.born).sum();
    let died: usize = runs.iter().map(|r| r.died).sum();
    let due: usize = runs.iter().map(|r| r.due_deaths).sum();
    let (lo, hi): (f64, f64) = (runs.iter().map(|r| r.births_lo).sum(), runs.iter().map(|r| r.births_hi).sum());
    // Births are a Poisson-like count of the summed exposure: 3 sigma below the expectation with
    // the birth interval, 3 sigma above the expectation without it (variance <= mean).
    let (floor, ceil) = (lo - 3.0 * lo.sqrt(), hi + 3.0 * hi.sqrt());
    println!("{} seeds: born {born} (band {floor:.1}..{ceil:.1}, expected {lo:.1}..{hi:.1}), died {died} (due {due})", runs.len());
    assert!(floor >= 1.0, "the seed set gives too little exposure for a birth-rate check: expected {lo:.1}");
    assert!(
        (floor..=ceil).contains(&(born as f64)),
        "{born} births over {} seeds of {LIFE_PERSONS} people in {LIFE_DAYS} days, outside {floor:.1}..={ceil:.1} \
         (rate {BR} per partnered woman-year)",
        runs.len(),
        BR = we_sim::vital::BIRTHS_PER_WOMAN_YEAR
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
    let mut by_species: BTreeMap<Option<we_contracts::keys::SpeciesId>, Vec<(f64, usize)>> = BTreeMap::new();
    for x in &c {
        let k = we_world::LIFE_STAGES.iter().position(|s| *s == x.life_stage).expect("a known life stage");
        assert_eq!(e.god().life_stage(x.person), Some(x.life_stage.as_str()));
        by_species.entry(x.species).or_default().push((x.age_years, k));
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
