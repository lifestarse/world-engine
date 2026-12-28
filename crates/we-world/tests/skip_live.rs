//! Skip and live runs of the same span end in comparable household economies (integration v3,
//! life:WB-12). Off screen the dependents of a household (members who share the head's purse)
//! used to have no economy day at all: during a long skip their cash and larder stayed frozen,
//! while a live run of the same span emptied them. The same holds for the ties, the weather and the
//! hazards of the span: a skip has the talks, the sky and the disasters of a live run.
mod common;

use common::{bare, fingerprint_of, full_cfg, spec};
use std::collections::{BTreeMap, BTreeSet};
use we_core::id::{EventSeq, PersonId, WorldSeed};
use we_core::record::MemStore;
use we_core::time::{Instant, LocalDay, Span};
use we_mind::events::{MindEvent, TieChanged};
use we_mind::person::money::{good, goods};
use we_mind::person::ties::{TieAxis, TieBases};
use we_mind::person::verbs::verb;
use we_sim::SimEvent;
use we_world::{ControlMode, Engine, EngineConfig, WorldEvent};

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
        .filter(|(id, p)| {
            p.core.alive && p.econ.job.is_none() && we_sim::household::purse_head(st, *id).is_some()
        })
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
    assert!(
        start.len() >= 2,
        "the reference household has dependents: {start:?}"
    );
    for _ in 0..DAYS {
        live.advance(Span::std_days(1)).unwrap();
    }
    // Skip: one advance beyond the skip threshold demotes every site for the whole span.
    let mut skip = bare(SEED, PERSONS);
    assert_eq!(dependents(&skip), start);
    skip.advance(Span::std_days(DAYS)).unwrap();
    let (live_end, skip_end) = (dependents(&live), dependents(&skip));
    let (live_share, skip_share) = (
        spent_share(&start, &live_end),
        spent_share(&start, &skip_end),
    );
    println!("start {start:?}\nlive  {live_end:?} ({live_share:.2})\nskip  {skip_end:?} ({skip_share:.2})");
    // Live, the household eats its dependents' stock and cash.
    assert!(live_share >= 0.5, "live dependents spend: {live_share}");
    // A skip of the same span spends them too: same direction, comparable breadth.
    assert!(
        skip_share >= 0.5,
        "skipped dependents spend as live ones do: {skip_share}"
    );
    assert!(
        (live_share - skip_share).abs() <= 0.5,
        "live {live_share} vs skip {skip_share}"
    );
    // The dependents' food and cash together fall in both runs.
    let total = |v: &[(PersonId, i64, i64)]| {
        v.iter()
            .map(|(_, c, f)| (*c, *f))
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    };
    let (t0, tl, ts) = (total(&start), total(&live_end), total(&skip_end));
    assert!(
        ts.0 < t0.0 && ts.1 <= t0.1,
        "skip leaves the dependents' purse frozen: {t0:?} -> {ts:?}"
    );
    assert!(tl.0 < t0.0, "live: {t0:?} -> {tl:?}");
}

/// The span of the comparisons below, standard days. It is not over the default `skip_threshold_days`
/// (30, and only more than the threshold is a skip), so their worlds have a lower threshold.
const MONTH: i64 = 30;
/// The first days of the month, counted on their own: closeness and trust end at 100, so a wrong number of
/// talks a day shows before the ties of the talkative are full and hides in the month.
const FIRST_DAYS: i64 = 5;
/// Worlds of the comparison of ties and money: the household of the test above and three more, so that
/// the sums are over some thirty people and not over the habits of one family.
const SEEDS: std::ops::Range<u64> = SEED..SEED + 4;

/// A world of `cfg` in which an advance of `MONTH` days is a long skip and one of a day is not.
fn month_world(seed: u64, persons: u32, cfg: EngineConfig) -> Engine<MemStore> {
    let cfg = EngineConfig {
        skip_threshold_days: MONTH - 1,
        ..cfg
    };
    Engine::genesis(WorldSeed(seed), &spec(persons), cfg, MemStore::new()).expect("genesis")
}

/// One world after `MONTH` days, twice: lived in steps of a day, and skipped in one advance.
fn lived_and_skipped(make: &dyn Fn() -> Engine<MemStore>) -> (Engine<MemStore>, Engine<MemStore>) {
    let (mut live, mut skip) = (make(), make());
    assert_eq!(
        fingerprint_of(&live),
        fingerprint_of(&skip),
        "both runs start from one world"
    );
    let end = live.now().saturating_add(Span::std_days(MONTH));
    for _ in 0..MONTH {
        live.advance(Span::std_days(1)).expect("a day");
    }
    skip.advance(Span::std_days(MONTH)).expect("a skip");
    assert_eq!((live.now(), skip.now()), (end, end));
    // The skips of a run, each with its `far`: this one is a skip in Background, not a far one.
    let skips = |e: &Engine<MemStore>| -> Vec<bool> {
        let rows = e.god().events_of::<WorldEvent>().expect("world events");
        rows.iter()
            .filter_map(|w| {
                if let WorldEvent::LongSkip { far, .. } = w {
                    Some(*far)
                } else {
                    None
                }
            })
            .collect()
    };
    assert_eq!((skips(&live), skips(&skip)), (vec![], vec![false]));
    (live, skip)
}

/// The world-state events of the log with their instants, in record order.
fn sim_rows(e: &Engine<MemStore>) -> Vec<(Instant, SimEvent)> {
    let rows = e
        .god()
        .events(EventSeq(1), EventSeq(u64::MAX))
        .expect("rows");
    rows.into_iter()
        .filter_map(|(_, ev)| {
            ev.decode::<SimEvent>()
                .expect("a sim event")
                .map(|s| (ev.at, s))
        })
        .collect()
}

/// The tie changes with the cause talk: when, and whose tie it is.
fn talk_changes(e: &Engine<MemStore>) -> Vec<(Instant, PersonId)> {
    sim_rows(e)
        .into_iter()
        .filter_map(|(at, ev)| match ev {
            SimEvent::Mind(MindEvent::TieChanged(TieChanged { change, cause }))
                if cause == verb::TALK =>
            {
                Some((at, change.a))
            }
            _ => None,
        })
        .collect()
}

/// The closeness of all ordered pairs of `ids` together; a pair without a tie has its kin base.
fn closeness(e: &Engine<MemStore>, ids: &[PersonId]) -> i64 {
    let st = e.god().state();
    let bases = we_sim::kin::bases_among(st, ids);
    let mut sum = 0;
    for a in ids {
        for b in ids.iter().filter(|b| *b != a) {
            sum += i64::from(
                st.ties
                    .get(*a, *b)
                    .map_or_else(|| bases.base(*a, *b, TieAxis::Close), |t| t.close),
            );
        }
    }
    sum
}

/// Does somebody else of `ids` live or work where `who` does?
fn company(e: &Engine<MemStore>, ids: &[PersonId], who: PersonId) -> bool {
    let of = |pid: PersonId| {
        let p = e.god().person(pid).expect("a resident");
        (p.ext.home, p.econ.job.as_ref().and_then(|j| j.place))
    };
    let (home, work) = of(who);
    ids.iter().filter(|b| **b != who).any(|b| {
        let (h, w) = of(*b);
        (home.is_some() && h == home) || (work.is_some() && w == work)
    })
}

/// life:WB-12: a skipped month brings people as close as a lived one, by as many talks, and spends the
/// purse of the dependents as well.
#[test]
fn a_skipped_month_talks_and_spends_like_a_lived_one() {
    // Live and skipped: tie changes in the first days and in the month, and gained closeness.
    let (mut first, mut month, mut gained) = ([0usize; 2], [0usize; 2], [0i64; 2]);
    let (mut people, mut pairs, mut accompanied) = (0usize, 0usize, 0usize);
    // Live and skipped: dependents who spent, and their cash and food at the end; at the start.
    let (mut spent, mut left) = ([0.0f64; 2], [(0i64, 0i64); 2]);
    let (mut members, mut had) = (0usize, (0i64, 0i64));
    let total = |v: &[(PersonId, i64, i64)]| {
        v.iter()
            .fold((0i64, 0i64), |a, (_, c, f)| (a.0 + c, a.1 + f))
    };
    for seed in SEEDS {
        let make = || month_world(seed, PERSONS, EngineConfig::bare());
        let start = make();
        let (live, skip) = lived_and_skipped(&make);
        let home = start.info().home_site;
        let ids = start.god().state().residents(home);
        assert!(ids.len() >= 2, "seed {seed}: somebody to talk to");
        people += ids.len();
        pairs += ids.len() * (ids.len() - 1);

        // Off screen the talks of a day are lived when the day ends, so both runs are counted up to a
        // local midnight: the hours after the last one are lived in the live run only.
        let clock = start
            .god()
            .site(home)
            .expect("home")
            .clock(start.god().state().epoch);
        let early = clock.day_start(LocalDay(clock.local(start.now()).day.0 + FIRST_DAYS));
        let settled = [&live, &skip].map(|e| e.god().site(home).expect("home").daily_done);
        assert_eq!(
            settled[0], settled[1],
            "seed {seed}: both runs settled the same days"
        );
        let close0 = closeness(&start, &ids);
        for (i, e) in [&live, &skip].into_iter().enumerate() {
            let changes: Vec<(Instant, PersonId)> = talk_changes(e)
                .into_iter()
                .filter(|(at, _)| *at <= settled[i])
                .collect();
            first[i] += changes.iter().filter(|(at, _)| *at <= early).count();
            month[i] += changes.len();
            gained[i] += closeness(e, &ids) - close0;
            // Nobody with company is left out: the need to talk is full after at most a day, and a talk moves both
            // sides. Who lives alone and shares no workplace has nobody to talk to.
            let talked: BTreeSet<PersonId> = changes.iter().map(|(_, who)| *who).collect();
            for pid in &ids {
                let lives = [&live, &skip]
                    .iter()
                    .all(|e| e.god().person(*pid).is_some_and(|p| p.core.alive));
                if !lives || !company(&start, &ids, *pid) {
                    continue;
                }
                accompanied += 1;
                assert!(
                    talked.contains(pid),
                    "seed {seed}, {}: no talk of {pid:?} in a month",
                    ["live", "skip"][i]
                );
            }
        }

        let d0 = dependents(&start);
        if !d0.is_empty() {
            members += d0.len();
            let t = total(&d0);
            had = (had.0 + t.0, had.1 + t.1);
            for (i, e) in [&live, &skip].into_iter().enumerate() {
                let d = dependents(e);
                spent[i] += spent_share(&d0, &d) * d0.len() as f64;
                let t = total(&d);
                left[i] = (left[i].0 + t.0, left[i].1 + t.1);
            }
        }
    }
    assert!(
        accompanied > 0,
        "nobody has company, the test shows nothing"
    );
    println!("{people} people, {pairs} pairs [live, skip]: tie changes {first:?} in {FIRST_DAYS} days, {month:?} in {MONTH}, closeness {gained:?}");
    println!(
        "{members} dependents [live, skip]: spent {spent:?}, cash and food {had:?} -> {left:?}"
    );

    // One rule decides who talks when and what a talk does, on screen and off screen, so the expected
    // numbers are equal. The runs differ by the needs: off screen everybody is fed and rested in time, on
    // screen meals, ways and an empty purse move the free hours. That moves a talk over the edge of a day,
    // and people who talk only when the need asks for it have two or three talks a day: one of them more
    // or less is a factor of 1.5. A rule of its own for the skip lies outside: one that counts only the
    // need gives the talkative one or two talks a day in place of four to ten.
    const TALKS: f64 = 1.5;
    let per = |n: [f64; 2], of: usize| n.map(|x| x / of as f64);
    for (what, [l, s]) in [
        (
            "tie changes per person in the first days",
            per(first.map(|n| n as f64), people),
        ),
        (
            "tie changes per person in the month",
            per(month.map(|n| n as f64), people),
        ),
        (
            "mean change of closeness of a pair",
            per(gained.map(|n| n as f64), pairs),
        ),
    ] {
        assert!(l > 0.0 && s > 0.0, "{what}: {l} live, {s} skipped");
        assert!(
            (1.0 / TALKS..=TALKS).contains(&(s / l)),
            "{what}: {l} live, {s} skipped"
        );
    }

    // A dependent eats its own stock first (a few days of food), then its own cash, and only then from the
    // purse of the head. A month is far longer than its stock, so most have less at the end in both runs;
    // up to a third may differ by who holds the last purchase of the household when the month ends.
    // The sum of all moves by its cash. Its food at the end is no measure: it counts pieces, one piece of
    // groceries cooks into three portions, and what a member buys is its own also when the head pays, so
    // a purchase shortly before the end leaves more pieces than the month began with.
    assert!(members >= 2, "the reference household has dependents");
    let [live_share, skip_share] = per(spent, members);
    assert!(
        live_share >= 0.5 && skip_share >= 0.5,
        "dependents who spend: {live_share} live, {skip_share} skipped"
    );
    assert!(
        (live_share - skip_share).abs() <= 1.0 / 3.0,
        "dependents who spend: {live_share} live, {skip_share} skipped"
    );
    for (run, (cash, food)) in ["live", "skip"].into_iter().zip(left) {
        assert!(
            cash < had.0,
            "{run}: the purse of the dependents is frozen: {had:?} -> ({cash}, {food})"
        );
    }
}

/// life:WB-12: a skipped month has the weather and the hazards of the lived one. The worlds and what
/// happens in their first month are those of the d1 and d30 windows of `golden_matrix.rs`: seed 1 has local
/// hazards, seed 2 a cataclysm with its food price.
#[test]
fn a_skipped_month_has_the_weather_and_hazards_of_a_lived_one() {
    for (seed, needs) in [
        (1, ["event", "place_damaged"]),
        (2, ["cataclysm", "cataclysm_price"]),
    ] {
        let (live, skip) = lived_and_skipped(&|| month_world(seed, 8, full_cfg()));
        let (live, skip) = (sim_rows(&live), sim_rows(&skip));

        // The weather of a day is read from the planet and the schedule of the cataclysms is fixed at
        // genesis. Nobody's life enters either of them, so the rows are not only as many: they are the same,
        // each at the end of its own day.
        let sky = |rows: &[(Instant, SimEvent)]| -> Vec<(Instant, SimEvent)> {
            rows.iter()
                .filter(|(_, e)| matches!(e, SimEvent::Weather { .. }))
                .cloned()
                .collect()
        };
        let fate = |rows: &[(Instant, SimEvent)]| -> Vec<(Instant, SimEvent)> {
            rows.iter().filter(|(_, e)| matches!(e, SimEvent::Hazard { kind, .. } if kind.starts_with("cataclysm"))).cloned().collect()
        };
        assert!(
            !sky(&skip).is_empty(),
            "seed {seed}: no weather in the skip"
        );
        assert_eq!(sky(&skip), sky(&live), "seed {seed}: weather");
        assert_eq!(fate(&skip), fate(&live), "seed {seed}: cataclysms");

        // Hazard rows by kind, live and skipped.
        let mut kinds: BTreeMap<String, [usize; 2]> = BTreeMap::new();
        for (i, rows) in [&live, &skip].into_iter().enumerate() {
            for (_, e) in rows {
                if let SimEvent::Hazard { kind, .. } = e {
                    kinds.entry(kind.clone()).or_default()[i] += 1;
                }
            }
        }
        println!(
            "seed {seed}: {} weather rows, hazard rows [live, skip] {kinds:?}",
            sky(&skip).len()
        );
        for kind in needs {
            assert!(
                kinds.get(kind).is_some_and(|n| n[1] > 0),
                "seed {seed}: no {kind} in the skip: {kinds:?}"
            );
        }
        // The local hazards draw the same dice for the same day and the same home in both runs. Only a home
        // or a resident that one run alone has (somebody died, was born or moved) can add or take rows. The
        // eight people live in a few homes, so that is at most half of the rows of a kind, and one row more
        // where there are too few to halve. A kind that one run has never lacks in the other.
        for (kind, &[l, s]) in &kinds {
            assert!(
                l > 0 && s > 0,
                "seed {seed}: {kind} in one run only: {kinds:?}"
            );
            assert!(
                l.abs_diff(s) <= 1 + l.max(s) / 2,
                "seed {seed}: {kind}: {l} live, {s} skipped"
            );
        }
    }
}

/// The days a far skip left unlived at a dormant site are settled when an observer comes. If he comes by
/// taking a person, that person has lived those days like everybody there: he talked and was talked to, as
/// in the same world with an observer who takes nobody.
#[test]
fn who_is_taken_after_a_far_skip_has_lived_the_missed_days() {
    // More than the 5 years of a far skip, and most of a year that no yearly step covers.
    const FAR_DAYS: i64 = 2100;
    let dormant = || {
        let mut e = bare(SEED, PERSONS);
        let first = e
            .god()
            .state()
            .people
            .values()
            .next()
            .expect("a resident")
            .core
            .site;
        e.watch(first, false).expect("nobody watches");
        e.advance(Span::std_days(FAR_DAYS)).expect("a far skip");
        let far = e
            .god()
            .events_of::<WorldEvent>()
            .expect("rows")
            .iter()
            .any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. }));
        assert!(far, "the set-up");
        (e, first)
    };
    // The talks of these people before now.
    let talks = |e: &Engine<MemStore>, ids: &[PersonId]| -> Vec<(Instant, PersonId)> {
        talk_changes(e)
            .into_iter()
            .filter(|(at, a)| *at < e.now() && ids.contains(a))
            .collect()
    };
    let (mut watched, home) = dormant();
    let ids: Vec<PersonId> = watched
        .god()
        .state()
        .people
        .iter()
        .filter(|(_, p)| p.core.alive)
        .map(|(id, _)| id)
        .collect();
    let before = talks(&watched, &ids);
    watched.watch(home, true).expect("an observer");
    watched
        .run_until_decision(Span::ZERO)
        .expect("the settled days are committed");
    let lived = talks(&watched, &ids);
    assert!(lived.len() > before.len(), "the missed days have talks");
    let who = lived[before.len()..]
        .iter()
        .map(|(_, a)| *a)
        .find(|a| {
            watched
                .god()
                .state()
                .people
                .get(*a)
                .is_some_and(|p| p.core.alive)
        })
        .expect("somebody who talked and lives");

    let (mut taken, _) = dormant();
    taken
        .attach(who, ControlMode::External)
        .expect("he can be taken");
    taken
        .run_until_decision(Span::ZERO)
        .expect("the settled days are committed");
    assert_eq!(talks(&taken, &ids), lived, "the talks of the missed days");
    assert_eq!(
        closeness(&taken, &ids),
        closeness(&watched, &ids),
        "the ties"
    );
}
