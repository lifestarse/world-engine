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
    assert_eq!(a.fingerprint(), b.fingerprint(), "genesis is a function of the seed");
    assert_ne!(a.fingerprint(), c.fingerprint(), "another seed is another world");
    assert_eq!(a.info(), b.info());
    for e in [&mut a, &mut b, &mut c] {
        let r = e.advance(Span::std_days(4));
        assert_eq!(r.stopped, StopReason::BudgetSpent);
    }
    assert_eq!(a.now(), b.now());
    assert_eq!(a.fingerprint(), b.fingerprint(), "two runs of one seed end in the same state");
    assert_ne!(a.fingerprint(), c.fingerprint());
    assert_ne!(a.fingerprint(), we_core::canon::Hash128::ZERO);
    // Not only the state: the logs are the same row for row.
    let (la, lb) = (sim_events(&a), sim_events(&b));
    assert!(!la.is_empty());
    assert_eq!(la.len(), lb.len());
    assert!(la == lb, "the event logs of two runs of one seed differ");
    // And the run goes on the same way after a long skip (Background tier, daily pipeline).
    for e in [&mut a, &mut b] {
        e.advance(Span::std_days(45));
    }
    assert_eq!(a.fingerprint(), b.fingerprint(), "a long skip is deterministic too");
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
    let r = e.advance(Span::std_days(10));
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

#[test]
fn people_age_are_born_and_die_over_a_year() {
    let mut e = bare(LIFE_SEED, 40);
    let before = alive(&e);
    e.advance(Span::std_days(400));
    let ev = sim_events(&e);
    let born = ev.iter().filter(|e| matches!(e, SimEvent::PersonBorn { .. })).count();
    let died = ev.iter().filter(|e| matches!(e, SimEvent::PersonDied { .. })).count();
    let birthdays = ev.iter().filter(|e| matches!(e, SimEvent::Birthday { .. })).count();
    println!("seed {LIFE_SEED}: born {born}, died {died}, birthdays {birthdays}, alive {before} -> {}", alive(&e));
    assert!(birthdays >= before / 2, "people do not age: {birthdays} birthdays of {before} people in 400 days");
    assert!(born >= 1, "nobody was born in 400 days");
    assert!(died >= 1, "nobody died in 400 days");
    assert_eq!(alive(&e), before + born - died);
    // Life goes on: the settlement is not dying out.
    assert!(alive(&e) * 10 >= before * 8, "{} of {before} left after 400 days", alive(&e));
    // A newborn is a member of its mother's household and has a name.
    let g = e.god();
    for x in &ev {
        if let SimEvent::PersonBorn { who, mother, .. } = x {
            let (child, mum) = (g.person(*who).expect("child"), g.person(*mother).expect("mother"));
            assert_eq!(child.core.mother, Some(*mother));
            assert_eq!(child.core.site, mum.core.site);
        }
    }
}

#[test]
fn candidates_carry_the_life_stage_of_their_own_species() {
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

/// The seed of `people_age_are_born_and_die_over_a_year`: any seed gives birthdays; this one has
/// both a birth and a death within the 400 days (births and deaths are keyed draws of the seed).
const LIFE_SEED: u64 = 5;
