//! we-world and time: one seed is one world, however its time is cut and whether it was saved in between.
use crate::common::*;
use we_core::id::ActorId;
use we_core::time::{Instant, Span};
use we_invariants::apart::{apart, first_apart, together, Lived};
use we_invariants::known::{CUT, SAVED, STAMPED};
use we_world::{Engine, EngineConfig};

const HOURS: i64 = 60;
const DAY: i64 = 1440;

/// The midnights of a world after `from`, and the end `span` later.
fn midnights(from: Instant, span: Span) -> Vec<Instant> {
    let end = from.saturating_add(span);
    let first = from.minute().0.div_euclid(DAY) + 1;
    (first..)
        .map(|d| Instant::at_minute(d * DAY))
        .take_while(|t| *t < end)
        .chain([end])
        .collect()
}

/// Runs a world up to `until` in pieces of so many minutes, one after the other and then from the first again.
fn in_pieces(e: &mut World, until: Instant, pieces: &[i64]) {
    for piece in pieces.iter().cycle() {
        let left = until.since(e.now());
        if left <= Span::ZERO {
            break;
        }
        e.advance(Span::minutes(*piece).min(left)).unwrap();
    }
}

/// A town of ten, lived in such pieces.
fn town(seed: u64, pieces: &'static [i64]) -> impl Fn(Instant) -> Lived {
    move |until| {
        let mut e = bare(seed, 10);
        in_pieces(&mut e, until, pieces);
        lived(&e)
    }
}

const WHOLE: &[i64] = &[i64::MAX / 60_000];

fn hours(seed: u64) -> Vec<Instant> {
    midnights(bare(seed, 10).now(), Span::hours(HOURS))
}

#[test]
fn one_seed_is_one_world() {
    let at = hours(31);
    together(
        "two runs of one seed",
        first_apart(&at, town(31, WHOLE), town(31, WHOLE), &[]),
    );
    let end = at[at.len() - 1];
    let other = town(32, WHOLE)(end);
    assert_ne!(
        town(31, WHOLE)(end).state["fingerprint"],
        other.state["fingerprint"],
        "another seed"
    );
}

#[test]
fn odd_slices_end_in_the_same_world() {
    let (whole, odd) = (town(31, WHOLE), town(31, &[7, 411, 1, 1439, 73]));
    let found = first_apart(
        &hours(31),
        |t| whole(t).unstamped(STAMPED),
        |t| odd(t).unstamped(STAMPED),
        CUT,
    );
    together("odd slices", found);
}

/// The store as it lies there now, as a program that was killed leaves it.
fn killed(e: &World) -> World {
    Engine::open(e.record().store().clone(), None).unwrap()
}

/// What may differ of a world that was saved on its way.
fn cut_and_saved() -> Vec<(&'static str, &'static str)> {
    [CUT, SAVED].concat()
}

/// A town without a planet: closed and opened, and opened from the log alone.
#[test]
fn a_saved_town_goes_on_as_if_it_had_not_been_saved() {
    for closed in [true, false] {
        let saved = |until: Instant| {
            let mut e = bare(31, 10);
            let save = e.now().saturating_add(Span::hours(29));
            in_pieces(&mut e, until.min(save), WHOLE);
            if until > save {
                if closed {
                    e.close().unwrap();
                }
                let was = hash(&e);
                e = killed(&e);
                assert_eq!(hash(&e), was, "closed: {closed}");
                in_pieces(&mut e, until, WHOLE);
            }
            lived(&e)
        };
        together(
            &format!("closed: {closed}"),
            first_apart(&hours(31), town(31, WHOLE), saved, &cut_and_saved()),
        );
    }
}

/// A small town on a planet, with its weather and its countries, saved at any moment of its days: opened as a killed program leaves
/// it and as a closed one does.
#[test]
fn a_saved_world_goes_on_as_if_it_had_not_been_saved() {
    let cfg = EngineConfig {
        cosmos_subdiv: 2,
        tech: Default::default(),
        ..EngineConfig::default()
    };
    // The twin: nobody ever saves it or opens it.
    let mut twin = made(42, 8, cfg);
    let day = twin.now().minute().0.div_euclid(DAY) + 1;
    let at = |h: i64| Instant::at_minute(day * DAY + h * 60);
    let on_the_way = |e: &World| {
        let st = e.god().state();
        let walks = |p| {
            st.whereabouts
                .walk_at(ActorId::Person(p), e.now())
                .is_some()
        };
        st.people.keys().any(walks)
    };
    let at_something = |e: &World| !e.god().state().doings.is_empty();
    let until = |e: &mut World, what: &str, is: &dyn Fn(&World) -> bool| {
        let end = e.now().saturating_add(Span::hours(24));
        while !is(e) {
            assert!(e.now() < end, "nobody is {what} in a whole day");
            e.advance(Span::minutes(1)).unwrap();
        }
    };
    let checks = std::thread::scope(|s| {
        let mut checks = Vec::new();
        for moment in [
            "midnight",
            "midday",
            "somebody walks",
            "somebody is at something",
            "after a skip",
        ] {
            match moment {
                "midnight" => in_pieces(&mut twin, at(0), WHOLE),
                "midday" => in_pieces(&mut twin, at(12), WHOLE),
                "somebody walks" => until(&mut twin, "on the way", &on_the_way),
                "somebody is at something" => {
                    until(&mut twin, "at something and nobody on the way", &|e| {
                        at_something(e) && !on_the_way(e)
                    })
                }
                _ => {
                    twin.advance(Span::std_days(31)).unwrap();
                }
            };
            let (store, was) = (twin.record().store().clone(), lived(&twin));
            twin.advance(Span::hours(1)).unwrap();
            let then = lived(&twin);
            let check = s.spawn(move || {
                let same = |e: &World, as_twin: &Lived, when: &str| {
                    together(
                        &format!("{moment}, {when}"),
                        apart(as_twin, &lived(e), SAVED),
                    );
                };
                let mut killed_one = Engine::open(store, None).unwrap();
                same(&killed_one, &was, "opened from the log");
                killed_one.close().unwrap();
                let mut closed_one = killed(&killed_one);
                same(&closed_one, &was, "closed and opened");
                for (e, how) in [
                    (&mut killed_one, "from the log"),
                    (&mut closed_one, "closed"),
                ] {
                    e.advance(Span::hours(1)).unwrap();
                    same(e, &then, &format!("an hour later, {how}"));
                }
            });
            checks.push(check);
        }
        checks.into_iter().map(|c| c.join()).collect::<Vec<_>>()
    });
    for check in checks {
        check.unwrap_or_else(|why| std::panic::resume_unwind(why));
    }
}

/// 200 days of one town, skipped in two ways.
fn skipped(a: &'static [i64], b: &'static [i64]) -> Option<we_invariants::apart::Apart> {
    /// Shorter than this is lived and not skipped (`skip_threshold_days`), and that is another question.
    const SKIP: i64 = 30;
    let last = |pieces: &[i64], day: i64| {
        let mut left = day;
        for p in pieces {
            if left <= *p {
                break;
            }
            left -= p;
        }
        left
    };
    let from = bare(33, 10).now();
    let after = |d: i64| from.saturating_add(Span::std_days(d));
    let at: Vec<Instant> = (1..=200)
        .filter(|d| last(a, *d) > SKIP && last(b, *d) > SKIP)
        .map(after)
        .collect();
    let way = |pieces: &'static [i64]| {
        move |until: Instant| {
            let mut e = bare(33, 10);
            for days in pieces {
                let left = until.since(e.now());
                if left > Span::ZERO {
                    e.advance(Span::std_days(*days).min(left)).unwrap();
                }
            }
            lived(&e)
        }
    };
    first_apart(&at, way(a), way(b), if a == b { &[] } else { CUT })
}

/// The same over a skip, which has a path of its own.
#[test]
fn one_seed_is_one_world_after_a_skip() {
    together("two runs of one seed", skipped(&[200], &[200]));
}

/// Pieces of more than `skip_threshold_days`: a shorter one is lived and not skipped.
#[test]
fn odd_skips_end_in_the_same_world() {
    together("other pieces", skipped(&[90, 110], &[45, 77, 78]));
}

/// Apart from the test above, so that a fault of the undivided skip hides nothing else. At the end of each skip the
/// living lose their trail and the dead do not, so one dead before the cut has none and one after it has.
#[test]
fn a_whole_skip_ends_in_the_world_of_its_pieces() {
    together("one piece and two", skipped(&[200], &[90, 110]));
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
