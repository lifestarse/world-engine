//! we-world and long skips: a town is still a town after a hundred years, and its books still close.
use crate::common::*;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use we_core::time::{Instant, Span};
use we_invariants::known::unknown;
use we_invariants::{none, within};
use we_sim::SimEvent;

/// Fewer do not find spouses among themselves for a century.
const PERSONS: u32 = 40;

/// What a hundred years made of a town.
struct Century {
    seed: u64,
    now: Instant,
    /// Residents and people of the site before and after.
    start: (usize, u64),
    end: (usize, u64),
    /// Residents at the end who are not newcomers of the skip.
    natives: usize,
    oldest: f64,
    rows: Vec<(Instant, SimEvent)>,
    faults_of_people: Vec<String>,
    faults_of_books: Vec<String>,
    /// What came from outside or went there on the whole, and things that appeared or are gone.
    outside: BTreeSet<String>,
    hash: Result<(), String>,
}

fn century(seed: u64) -> Century {
    let mut e = bare(seed, PERSONS);
    let home = e.info().home_site;
    let size = |e: &World| {
        let st = e.god().state();
        let site = st.sites.get(home).unwrap();
        (st.residents(home).len(), site.population)
    };
    let (start, first) = (size(&e), living(e.god().state()));
    let (owned, had) = (money_and_goods(e.god().state()), things(e.god().state()));
    e.advance(Span::years(100).unwrap()).unwrap();
    let (now, st, rows) = (e.now(), e.god().state(), sim_rows(&e));
    let mut r = roll(&rows);
    r.came.retain(|p| !first.contains(p));
    let mut books = faults_of_books(st);
    books.extend(lost_things(st));
    let mut outside = net_of_outside(&owned, &money_and_goods(st));
    outside.extend(
        changed_things(&had, &things(st), made_things(&rows))
            .into_iter()
            .filter(|flow| !is_tool_flow(flow)),
    );
    books.extend(uncounted_tools(st));
    let alive = st.people.values().filter(|p| p.core.alive);
    Century {
        seed,
        now,
        start,
        end: size(&e),
        natives: st
            .residents(home)
            .iter()
            .filter(|p| !r.came.contains(p))
            .count(),
        oldest: alive.map(|p| p.core.age_years(now)).fold(0.0, f64::max),
        faults_of_people: faults_of_people(&first, st, &r),
        faults_of_books: books,
        outside,
        hash: e.fingerprint().map(|_| ()).map_err(|e| e.to_string()),
        rows,
    }
}

/// A hundred years in one skip, once for all tests here. One town by default; the others only when the slow tests are
/// asked for.
fn centuries() -> &'static Century {
    static RUN: OnceLock<Option<Century>> = OnceLock::new();
    // A century that fails or hangs does so once and not again for each test.
    RUN.get_or_init(|| std::panic::catch_unwind(|| within("a century", 240, || century(1))).ok())
        .as_ref()
        .expect("the century came to no end: its panic is told once above")
}

#[test]
fn a_town_neither_dies_out_nor_bursts_in_a_century() {
    a_town_neither_dies_out_nor_bursts_in_a_century_holds(centuries());
}

fn a_town_neither_dies_out_nor_bursts_in_a_century_holds(c: &Century) {
    println!("seed {}: {:?} -> {:?}", c.seed, c.start, c.end);
    for (what, was, is) in [
        ("residents", c.start.0 as f64, c.end.0 as f64),
        ("people", c.start.1 as f64, c.end.1 as f64),
    ] {
        assert!(
            is > 0.4 * was && is < 2.5 * was,
            "seed {}: {was} {what} became {is}",
            c.seed
        );
    }
}

/// Newcomers fill the empty places after a long skip; without them there must still be a town.
#[test]
fn a_town_lives_on_by_its_own_children() {
    a_town_lives_on_by_its_own_children_holds(centuries());
}

fn a_town_lives_on_by_its_own_children_holds(c: &Century) {
    println!("seed {}: {} natives of {}", c.seed, c.natives, c.end.0);
    assert!(
        4 * c.natives >= c.start.0,
        "seed {}: of {} residents {} are left by their descendants",
        c.seed,
        c.start.0,
        c.natives
    );
}

/// Children are born all through the century, and the old die.
#[test]
fn generations_follow_each_other() {
    generations_follow_each_other_holds(centuries());
}

fn generations_follow_each_other_holds(c: &Century) {
    let r = roll(&c.rows);
    println!(
        "seed {}: {} born, {} came, {} died, oldest {}",
        c.seed,
        r.born.len(),
        r.came.len(),
        r.died.len(),
        c.oldest
    );
    // A pair that replaces itself has two children in thirty years.
    assert!(
        r.born.len() >= c.start.0 / 2,
        "seed {}: only {} births",
        c.seed,
        r.born.len()
    );
    let start = c.now.saturating_add(Span(-Span::years(100).unwrap().0));
    let third = |t: Instant| 3 * t.since(start).0 / Span::years(100).unwrap().0;
    for n in 0..3 {
        let born = c
            .rows
            .iter()
            .filter(|(t, e)| matches!(e, SimEvent::PersonBorn { .. }) && third(*t) == n);
        assert!(
            born.count() > 0,
            "seed {}: nobody is born in third {n} of the century",
            c.seed
        );
    }
    assert!(
        c.oldest < 115.0,
        "seed {}: somebody is {} years old",
        c.seed,
        c.oldest
    );
}

#[test]
fn nobody_comes_or_goes_without_a_row_in_a_skip() {
    nobody_comes_or_goes_without_a_row_in_a_skip_holds(centuries());
}

fn nobody_comes_or_goes_without_a_row_in_a_skip_holds(c: &Century) {
    none(&format!("seed {}", c.seed), &c.faults_of_people);
}

#[test]
fn a_skip_makes_no_money_and_no_goods() {
    a_skip_makes_no_money_and_no_goods_holds(centuries());
}

fn a_skip_makes_no_money_and_no_goods_holds(c: &Century) {
    none(&format!("seed {}", c.seed), &c.faults_of_books);
}

/// The folded days log no payments; what the outside gave in all of them has its line too.
#[test]
fn what_a_skip_takes_from_outside_is_known() {
    what_a_skip_takes_from_outside_is_known_holds(centuries());
}

fn what_a_skip_takes_from_outside_is_known_holds(c: &Century) {
    println!("seed {}: {:?}", c.seed, c.outside);
    none(
        &format!(
            "seed {}: not in the list of known sources and sinks",
            c.seed
        ),
        &unknown(&c.outside),
    );
}

/// The state after a century is still numbers.
#[test]
fn a_century_leaves_no_nan() {
    a_century_leaves_no_nan_holds(centuries());
}

fn a_century_leaves_no_nan_holds(c: &Century) {
    assert_eq!(c.hash, Ok(()), "seed {}", c.seed);
}

/// Months in the background: the households live their closed-form days, which a century does not have.
#[test]
fn months_in_the_background_keep_the_books() {
    let mut e = bare(33, 10);
    let first = living(e.god().state());
    let (owned, had) = (money_and_goods(e.god().state()), things(e.god().state()));
    e.advance(Span::std_days(200)).unwrap();
    let (st, rows) = (e.god().state(), sim_rows(&e));
    let mut r = roll(&rows);
    r.came.retain(|p| !first.contains(p));
    none("books", &faults_of_books(st));
    none("people", &faults_of_people(&first, st, &r));
    none("things", &[lost_things(st), uncounted_tools(st)].concat());
    let mut outside = net_of_outside(&owned, &money_and_goods(st));
    outside.extend(
        changed_things(&had, &things(st), made_things(&rows))
            .into_iter()
            .filter(|flow| !is_tool_flow(flow)),
    );
    none(
        "not in the list of known sources and sinks",
        &unknown(&outside),
    );
}

/// The same of more towns.
#[test]
#[ignore = "three more centuries, 40 s: cargo test -p we-invariants --test borders -- --ignored"]
fn a_century_of_other_towns() {
    let runs = [2, 3, 4]
        .map(|seed| std::thread::spawn(move || within("a century", 400, move || century(seed))));
    for c in runs.map(|r| r.join().unwrap()) {
        a_town_neither_dies_out_nor_bursts_in_a_century_holds(&c);
        a_town_lives_on_by_its_own_children_holds(&c);
        generations_follow_each_other_holds(&c);
        nobody_comes_or_goes_without_a_row_in_a_skip_holds(&c);
        a_skip_makes_no_money_and_no_goods_holds(&c);
        what_a_skip_takes_from_outside_is_known_holds(&c);
        a_century_leaves_no_nan_holds(&c);
    }
}
