//! we-world and time: one seed is one world, however its time is cut and whether it was saved in between.
use crate::common::*;
use std::thread::JoinHandle;
use we_core::canon::Hash128;
use we_core::time::{Instant, Span};
use we_sim::SimEvent;
use we_world::Engine;

const HOURS: i64 = 60;

fn whole(seed: u64) -> World {
    let mut e = bare(seed, 10);
    e.advance(Span::hours(HOURS)).unwrap();
    e
}

#[test]
fn one_seed_is_one_world() {
    let run = |seed| {
        std::thread::spawn(move || {
            let e = whole(seed);
            (hash(&e), sim_rows(&e))
        })
    };
    let (a, b, c) = (run(31), run(31), run(32));
    let (a, b, c) = (a.join().unwrap(), b.join().unwrap(), c.join().unwrap());
    assert_eq!(a.0, b.0, "two runs of one seed");
    assert!(a.1 == b.1, "two logs of one seed");
    assert_ne!(a.0, c.0, "another seed");
}

#[test]
fn odd_slices_end_in_the_same_world() {
    let mut e = bare(31, 10);
    let end = whole(31);
    let mut i = 0;
    while e.now() < end.now() {
        let left = end.now().since(e.now());
        e.advance(Span::minutes([7, 411, 1, 1439, 73][i % 5]).min(left))
            .unwrap();
        i += 1;
    }
    assert_eq!(hash(&e), hash(&end));
}

/// Closed and opened, and opened from the log alone.
#[test]
fn a_saved_world_goes_on_as_if_it_had_not_been_saved() {
    let end = hash(&whole(31));
    for closed in [true, false] {
        let mut e = bare(31, 10);
        e.advance(Span::hours(29)).unwrap();
        if closed {
            e.close().unwrap();
        }
        let was = hash(&e);
        let mut e = Engine::open(e.into_store(), None).unwrap();
        assert_eq!(hash(&e), was, "closed: {closed}");
        e.advance(Span::hours(HOURS - 29)).unwrap();
        assert_eq!(hash(&e), end, "closed: {closed}");
    }
}

/// The same 200 days of one town, skipped in the given pieces.
fn skipped(pieces: &'static [i64]) -> JoinHandle<(Hash128, Vec<(Instant, SimEvent)>)> {
    std::thread::spawn(move || {
        let mut e = bare(33, 10);
        for days in pieces {
            e.advance(Span::std_days(*days)).unwrap();
        }
        (hash(&e), sim_rows(&e))
    })
}

/// The same over a skip, which has a path of its own.
#[test]
fn one_seed_is_one_world_after_a_skip() {
    let (a, b) = (skipped(&[200]), skipped(&[200]));
    let (a, b) = (a.join().unwrap(), b.join().unwrap());
    assert_eq!(a.0, b.0);
    assert!(a.1 == b.1, "the logs differ");
}

/// The log without who is in focus: each skip takes everybody out of it at its start and back at its end.
fn lived(rows: Vec<(Instant, SimEvent)>) -> Vec<(Instant, SimEvent)> {
    rows.into_iter()
        .filter(|(_, e)| !matches!(e, SimEvent::LodChanged { .. }))
        .collect()
}

/// Pieces of more than `skip_threshold_days`: a shorter one is lived and not skipped.
#[test]
fn odd_skips_end_in_the_same_world() {
    let (a, b) = (skipped(&[90, 110]), skipped(&[45, 77, 78]));
    let (a, b) = (a.join().unwrap(), b.join().unwrap());
    assert!(lived(a.1) == lived(b.1), "the logs differ");
    assert_eq!(a.0, b.0);
}

/// Apart from the test above, so that a fault of the undivided skip hides nothing else. At the end of each skip the
/// living lose their trail and the dead do not, so one dead before the cut has none and one after it has.
#[test]
fn a_whole_skip_ends_in_the_world_of_its_pieces() {
    let (a, b) = (skipped(&[200]), skipped(&[90, 110]));
    let (a, b) = (a.join().unwrap(), b.join().unwrap());
    assert!(lived(a.1) == lived(b.1), "the logs differ");
    assert_eq!(a.0, b.0, "one log and two states");
}

/// Years in one skip, with the births, deaths and newcomers of them: twice the same, and the same after a save.
#[test]
fn years_are_one_world_and_can_be_saved() {
    let run = |saved: bool| {
        std::thread::spawn(move || {
            let mut e = bare(33, 24);
            e.advance(Span::years(12).unwrap()).unwrap();
            let (years, rows) = (hash(&e), sim_rows(&e));
            if saved {
                e.close().unwrap();
                e = Engine::open(e.into_store(), None).unwrap();
                assert_eq!(hash(&e), years, "opened again");
            }
            e.advance(Span::std_days(3)).unwrap();
            (years, rows, hash(&e))
        })
    };
    let (a, b) = (run(false), run(true));
    let (a, b) = (a.join().unwrap(), b.join().unwrap());
    let r = roll(&a.1);
    assert!(!r.born.is_empty() && !r.died.is_empty(), "a quiet time");
    assert_eq!(a.0, b.0, "two runs of one seed");
    assert!(a.1 == b.1, "two logs of one seed");
    assert_eq!(a.2, b.2, "three days after the save");
}
