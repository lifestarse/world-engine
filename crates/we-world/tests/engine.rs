//! Master loop: determinism, step-size independence, tiers, the god view.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_core::record::MemStore;
use we_core::sched::Lod;
use we_core::time::Span;
use we_world::{Engine, StopReason, WorldEvent};

#[test]
fn bare_genesis_creates_the_household_and_a_first_snapshot() {
    let e = bare(7, 6);
    let g = e.god();
    assert_eq!(g.state().people.len(), 6);
    let home = e.info().home_site;
    assert_eq!(g.site(home).map(|s| s.lod), Some(Lod::Active));
    assert_eq!(g.watched(), vec![home]);
    let head = e.info().head.expect("head");
    assert!(g
        .person(head)
        .is_some_and(|p| p.core.alive && p.body.is_some()));
    // Everybody stands in a place of the derived graph, at home.
    let graph = g.places(home).expect("graph");
    for (pid, p) in g.state().people.iter() {
        let here = g
            .state()
            .whereabouts
            .place_of(we_core::id::ActorId::Person(pid))
            .expect("placed");
        assert!(graph.place(here).is_some());
        assert_eq!(p.ext.home, graph.home_of.get(&pid).copied());
    }
    assert!(e.record().load_snapshot().unwrap().is_some());
    let started: Vec<WorldEvent> = g.events_of::<WorldEvent>().unwrap();
    assert!(matches!(
        started.first(),
        Some(WorldEvent::Started { persons: 6, .. })
    ));
}

#[test]
fn same_seed_same_world_other_seed_other_world() {
    let (mut a, mut b, mut c) = (bare(11, 8), bare(11, 8), bare(12, 8));
    assert_eq!(fingerprint_of(&a), fingerprint_of(&b));
    assert_ne!(fingerprint_of(&a), fingerprint_of(&c));
    for e in [&mut a, &mut b, &mut c] {
        let r = e.advance(Span::std_days(3)).unwrap();
        assert_eq!(r.stopped, StopReason::BudgetSpent);
    }
    assert_eq!(a.now(), b.now());
    assert_eq!(fingerprint_of(&a), fingerprint_of(&b));
    assert_ne!(fingerprint_of(&a), fingerprint_of(&c));
    assert_ne!(fingerprint_of(&a), we_core::canon::Hash128::ZERO);
}

#[test]
fn advance_is_step_size_independent() {
    let mut whole = bare(21, 10);
    let mut hours = bare(21, 10);
    let mut odd = bare(21, 10);
    let mut steps = bare(21, 10);
    let total = Span::std_days(2);
    whole.advance(total).unwrap();
    for _ in 0..48 {
        hours.advance(Span::hours(1)).unwrap();
    }
    // 2 days = 2880 min = 7 * 411 + 3.
    for _ in 0..7 {
        odd.advance(Span::minutes(411)).unwrap();
    }
    odd.advance(Span::minutes(3)).unwrap();
    let target = whole.now();
    let mut guard = 0;
    while steps.now() < target {
        let left = target.since(steps.now());
        steps.step(left).unwrap();
        guard += 1;
        assert!(guard < 10_000);
    }
    assert_eq!(whole.now(), hours.now());
    assert_eq!(fingerprint_of(&whole), fingerprint_of(&hours));
    assert_eq!(fingerprint_of(&whole), fingerprint_of(&odd));
    assert_eq!(fingerprint_of(&whole), fingerprint_of(&steps));
}

#[test]
fn advance_moves_the_clock_and_logs_events() {
    let mut e = bare(5, 5);
    let t0 = e.now();
    let r = e.advance(Span::hours(30)).unwrap();
    assert_eq!(r.now, t0.saturating_add(Span::hours(30)));
    assert!(r.events > 0);
    assert!(r.waiting.is_empty());
    // A zero or negative span does nothing.
    let fp = fingerprint_of(&e);
    let r = e.advance(Span::ZERO).unwrap();
    assert_eq!((r.now, r.events), (e.now(), 0));
    e.advance(Span::minutes(-5)).unwrap();
    assert_eq!(fingerprint_of(&e), fp);
}

#[test]
fn watch_points_drive_the_tiers() {
    let mut e = bare(9, 4);
    let home = e.info().home_site;
    e.watch(home, false).unwrap();
    assert_eq!(e.god().site(home).map(|s| s.lod), Some(Lod::Background));
    e.watch(home, true).unwrap();
    assert_eq!(e.god().site(home).map(|s| s.lod), Some(Lod::Active));
    // Unknown sites are ignored.
    e.watch(
        we_core::id::SiteId {
            cell: we_core::id::CellId(999),
            nth: 3,
        },
        true,
    ).unwrap();
    assert_eq!(e.god().watched(), vec![home]);
}

#[test]
fn links_daily_runs_on_the_settlement_local_day() {
    // spec-world:WSPEC-12, w1 7.4: the links daily belongs to the settlement's own local day (its
    // solar clock with the longitude phase), not to the standard 1440-minute UTC day. The bare
    // home lies at 10 E: its local midnight comes 40 minutes before the UTC one.
    let mut e = bare(41, 4);
    let home = e.info().home_site;
    let clock = {
        let g = e.god();
        g.site(home).unwrap().clock(g.state().epoch)
    };
    let first = clock.local(e.now()).day;
    assert_eq!(e.god().links().last_daily, None);
    let (mut local_only, mut crossings) = (0, 0);
    for _ in 0..(3 * 24 * 6) {
        let before = e.now();
        e.advance(Span::minutes(10)).unwrap();
        let now = e.now();
        let today = clock.local(now).day;
        let last = e.god().links().last_daily;
        if today == first {
            assert_eq!(last, None, "no local day began yet at {now:?}");
        } else {
            assert_eq!(last, Some(today.0), "links day = local day at {now:?}");
        }
        if clock.days_between(before, now).next().is_some() {
            crossings += 1;
            let utc = |t: we_core::time::Instant| t.minute().0.div_euclid(1440);
            if utc(before) == utc(now) {
                local_only += 1;
            }
        }
    }
    // Every local midnight ran one links day, in slices that did not reach the UTC midnight.
    assert_eq!(crossings, 3);
    assert_eq!(local_only, 3, "the test must separate local and UTC midnights");
    assert_eq!(e.god().links().days_done, 3);
}

#[test]
fn a_long_skip_demotes_and_promotes_again() {
    let mut e = bare(31, 6);
    let home = e.info().home_site;
    let r = e.advance(Span::std_days(45)).unwrap();
    assert_eq!(r.stopped, StopReason::BudgetSpent);
    assert_eq!(e.god().site(home).map(|s| s.lod), Some(Lod::Active));
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(evs
        .iter()
        .any(|w| matches!(w, WorldEvent::LongSkip { far: false, .. })));
    assert!(evs.iter().any(|w| matches!(
        w,
        WorldEvent::SiteLod {
            lod: Lod::Background,
            ..
        }
    )));
    // Deterministic.
    let mut f = bare(31, 6);
    f.advance(Span::std_days(45)).unwrap();
    assert_eq!(fingerprint_of(&e), fingerprint_of(&f));
}

#[test]
fn genesis_refuses_a_used_store_and_a_bad_config() {
    let e = bare(3, 2);
    let store = e.into_store();
    let again = Engine::genesis(
        we_core::id::WorldSeed(3),
        &spec(2),
        we_world::EngineConfig::bare(),
        store,
    );
    assert!(matches!(again, Err(we_world::GenesisError::NotEmpty)));
    let bad = we_world::EngineConfig {
        cosmos_subdiv: 9,
        ..we_world::EngineConfig::bare()
    };
    assert!(matches!(
        Engine::genesis(we_core::id::WorldSeed(3), &spec(2), bad, MemStore::new()),
        Err(we_world::GenesisError::Config(_))
    ));
}
