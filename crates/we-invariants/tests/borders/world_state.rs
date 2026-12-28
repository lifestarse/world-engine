//! we-world and all that writes into its state while it lives: closed books of money, goods, people and things.
use crate::common::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_contracts::effect::Party;
use we_core::time::{Instant, Span};
use we_invariants::known::unknown;
use we_invariants::none;
use we_mind::events::{MindEvent, Transfer};
use we_mind::person::exchange::What;
use we_sim::{SimEvent, WorldState};

const DAYS: i64 = 14;

/// What was found in lives of some days, asked after each day.
#[derive(Default)]
struct Lives {
    books: Vec<String>,
    people: Vec<String>,
    things: Vec<String>,
    food: Vec<String>,
    outside: BTreeSet<String>,
}

fn life(seed: u64) -> Lives {
    let mut e = bare(seed, 16);
    let (first, had) = (living(e.god().state()), things(e.god().state()));
    let start = sim_rows(&e).len();
    let mut out = Lives::default();
    for day in 1..=DAYS {
        e.advance(Span::std_days(1)).unwrap();
        let st = e.god().state();
        let rows = sim_rows(&e);
        let mut r = roll(&rows);
        // The people of the first moment have their rows too.
        r.came.retain(|p| !first.contains(p));
        for (to, from) in [
            (&mut out.books, faults_of_books(st)),
            (&mut out.people, faults_of_people(&first, st, &r)),
            (&mut out.things, lost_things(st)),
        ] {
            let told = from.into_iter();
            to.extend(told.map(|f| format!("seed {seed}, day {day}: {f}")));
        }
    }
    let rows = sim_rows(&e).split_off(start);
    let st = e.god().state();
    out.food = free_food(st, &rows);
    out.outside = outside_flows(&rows);
    out.outside
        .extend(changed_things(&had, &things(st), made_things(&rows)));
    out
}

/// Things that are there now and were not made by a booked act, and things that are gone.
fn changed_things<K: Ord>(
    was: &BTreeMap<K, String>,
    is: &BTreeMap<K, String>,
    mut made: BTreeMap<String, usize>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (_, name) in is.iter().filter(|(i, _)| !was.contains_key(i)) {
        match made.get_mut(name) {
            Some(n) if *n > 0 => *n -= 1,
            _ => {
                out.insert(format!("thing {name}: appears"));
            }
        }
    }
    for (_, name) in was.iter().filter(|(i, _)| !is.contains_key(i)) {
        out.insert(format!("thing {name}: is used up"));
    }
    out
}

/// The moments in which food came from outside for nothing. The purse and the pantry are those of the household, so
/// the payer may be another member: everybody of one moment is counted together.
fn free_food(st: &WorldState, rows: &[(Instant, SimEvent)]) -> Vec<String> {
    let fed_by_work = |p| {
        let job = st.people.get(p).and_then(|p| p.econ.job.as_ref());
        job.is_some_and(|j| j.food > 0)
    };
    // Coins, groceries and portions that came from outside at an instant.
    let mut deals: BTreeMap<_, (i64, i64, i64)> = BTreeMap::new();
    let mut paid_in_kind = BTreeSet::new();
    for (at, row) in rows {
        let SimEvent::Mind(MindEvent::Transfer(Transfer {
            from,
            to,
            what,
            amount,
        })) = row
        else {
            continue;
        };
        let (who, sign) = match (from, to) {
            (Party::World, Party::Person(p)) => (p, 1),
            (Party::Person(p), Party::World) => (p, -1),
            _ => continue,
        };
        let deal = deals.entry(at).or_default();
        match what {
            What::Cash => deal.0 += sign * amount,
            What::Good(g) if g.as_str() == "groceries" => {
                deal.1 += sign * amount;
                if sign > 0 && fed_by_work(*who) {
                    paid_in_kind.insert(at);
                }
            }
            What::Good(g) if g.as_str() == "portion" => deal.2 += sign * amount,
            What::Good(_) => {}
        }
    }
    deals
        .into_iter()
        .filter(|(at, (coins, groceries, portions))| {
            // One unit of groceries is three portions.
            *coins >= 0 && 3 * groceries + portions > 0 && !paid_in_kind.contains(at)
        })
        .map(|(at, d)| format!("at {at:?} there is food for nothing: {d:?}"))
        .collect()
}

/// The lives of three towns, once for all tests here.
fn lives() -> &'static Lives {
    static RUNS: OnceLock<Lives> = OnceLock::new();
    RUNS.get_or_init(|| {
        let runs = [1, 2, 3].map(|seed| std::thread::spawn(move || life(seed)));
        let mut all = Lives::default();
        for l in runs.map(|r| r.join().unwrap()) {
            all.books.extend(l.books);
            all.people.extend(l.people);
            all.things.extend(l.things);
            all.food.extend(l.food);
            all.outside.extend(l.outside);
        }
        all
    })
}

#[test]
fn money_and_goods_are_moved_and_not_made() {
    none("money and goods", &lives().books);
}

#[test]
fn nobody_comes_or_goes_without_a_row() {
    none("people", &lives().people);
}

#[test]
fn every_thing_is_somewhere_and_weighs_something() {
    none("things", &lives().things);
}

/// Food from outside has its price at that moment: coins, what it is cooked of, or work.
#[test]
fn food_from_outside_has_its_price() {
    none("food for nothing", &lives().food);
}

/// All that comes from outside or goes there has a line with a reason in `we_invariants::known`.
#[test]
fn what_comes_from_outside_is_known() {
    let seen = &lives().outside;
    let buys = "cash: person > world";
    assert!(seen.contains(buys), "nobody buys anything: {seen:?}");
    none("not in the list of known sources and sinks", &unknown(seen));
}
