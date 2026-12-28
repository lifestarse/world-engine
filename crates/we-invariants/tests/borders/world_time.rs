//! we-world and time: one seed is one world, however its time is cut and whether it was saved in between.
use crate::common::*;
use we_core::time::Span;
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

/// The same over a skip, which has a path of its own.
#[test]
fn one_seed_is_one_world_after_a_skip() {
    let run = || {
        std::thread::spawn(|| {
            let mut e = bare(33, 10);
            e.advance(Span::std_days(200)).unwrap();
            (hash(&e), sim_rows(&e))
        })
    };
    let (a, b) = (run(), run());
    let (a, b) = (a.join().unwrap(), b.join().unwrap());
    assert_eq!(a.0, b.0);
    assert!(a.1 == b.1, "the logs differ");
}
