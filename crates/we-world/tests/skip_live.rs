//! Skip and live runs of the same span end in comparable household economies (integration v3,
//! life:WB-12). Off screen the dependents of a household (members who share the head's purse)
//! used to have no economy day at all: during a long skip their cash and larder stayed frozen,
//! while a live run of the same span emptied them.
mod common;

use common::bare;
use we_core::id::PersonId;
use we_core::record::MemStore;
use we_core::time::Span;
use we_mind::person::money::{good, goods};
use we_world::Engine;

const SEED: u64 = 42;
const PERSONS: u32 = 9;
const DAYS: i64 = 40;

/// Own cash and own food (groceries and portions) of every jobless purse member, by person (a
/// working member is paid, so its cash is no measure of what the household eats).
fn dependents(e: &Engine<MemStore>) -> Vec<(PersonId, i64, i64)> {
    let st = e.god().state();
    let (gro, por) = (good(goods::GROCERIES), good(goods::PORTION));
    st.people
        .iter()
        .filter(|(id, p)| p.core.alive && p.econ.job.is_none() && we_sim::household::purse_head(st, *id).is_some())
        .map(|(id, p)| {
            let food = i64::from(p.econ.stock.count(&gro)) + i64::from(p.econ.stock.count(&por));
            (id, p.econ.wallet.cash.0, food)
        })
        .collect()
}

/// Share of the dependents whose own cash or own food is below what they held at the start.
fn spent_share(start: &[(PersonId, i64, i64)], end: &[(PersonId, i64, i64)]) -> f64 {
    let spent = start
        .iter()
        .filter(|(id, c0, f0)| {
            end.iter()
                .find(|(j, ..)| j == id)
                .is_some_and(|(_, c, f)| c < c0 || f < f0)
        })
        .count();
    spent as f64 / start.len() as f64
}

#[test]
fn dependents_live_a_background_economy_during_a_skip_as_they_do_live() {
    // Live: day-sized steps keep the home site Active (no long skip).
    let mut live = bare(SEED, PERSONS);
    let start = dependents(&live);
    assert!(start.len() >= 2, "the reference household has dependents: {start:?}");
    for _ in 0..DAYS {
        live.advance(Span::std_days(1)).unwrap();
    }
    // Skip: one advance beyond the skip threshold demotes every site for the whole span.
    let mut skip = bare(SEED, PERSONS);
    assert_eq!(dependents(&skip), start);
    skip.advance(Span::std_days(DAYS)).unwrap();
    let (live_end, skip_end) = (dependents(&live), dependents(&skip));
    let (live_share, skip_share) = (spent_share(&start, &live_end), spent_share(&start, &skip_end));
    println!("start {start:?}\nlive  {live_end:?} ({live_share:.2})\nskip  {skip_end:?} ({skip_share:.2})");
    // Live, the household eats its dependents' stock and cash.
    assert!(live_share >= 0.5, "live dependents spend: {live_share}");
    // A skip of the same span spends them too: same direction, comparable breadth.
    assert!(skip_share >= 0.5, "skipped dependents spend as live ones do: {skip_share}");
    assert!((live_share - skip_share).abs() <= 0.5, "live {live_share} vs skip {skip_share}");
    // The dependents' food and cash together fall in both runs.
    let total = |v: &[(PersonId, i64, i64)]| v.iter().map(|(_, c, f)| (*c, *f)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let (t0, tl, ts) = (total(&start), total(&live_end), total(&skip_end));
    assert!(ts.0 < t0.0 && ts.1 <= t0.1, "skip leaves the dependents' purse frozen: {t0:?} -> {ts:?}");
    assert!(tl.0 < t0.0, "live: {t0:?} -> {tl:?}");
}
