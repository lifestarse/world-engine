//! Skip and live runs of the same span end in comparable household economies (integration v3,
//! life:WB-12). Off screen the dependents of a household (members who share the head's purse)
//! used to have no economy day at all: during a long skip their cash and larder stayed frozen,
//! while a live run of the same span emptied them. The same holds for the ties, the weather and the
//! hazards of the span: a skip has the talks, the sky and the disasters of a live run.
mod common;

use common::{bare, fingerprint_of, full_cfg, spec};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::Party;
use we_core::id::{EventSeq, PersonId, WorldSeed};
use we_core::record::MemStore;
use we_core::time::{Instant, LocalDay, Span};
use we_mind::events::{MindEvent, TieChanged};
use we_mind::person::exchange::What;
use we_mind::person::ties::{TieAxis, TieBases};
use we_mind::person::verbs::verb;
use we_sim::SimEvent;
use we_world::{ControlMode, Engine, EngineConfig, WorldEvent};

const SEED: u64 = 42;
const PERSONS: u32 = 9;
const DAYS: i64 = 40;

/// A house that lives on one purse: the head and everybody who shares his purse at the start.
type House = BTreeSet<PersonId>;

/// The house of every jobless purse member, by person. The purse and the larder are one, so what a member has on
/// itself says nothing of what it lives on.
fn dependents(e: &Engine<MemStore>) -> BTreeMap<PersonId, House> {
    let st = e.god().state();
    let head = |id| we_sim::household::purse_head(st, id);
    let shares = |h| {
        let all = st.people.iter().map(|(id, _)| id);
        all.filter(|id| *id == h || head(*id) == Some(h)).collect()
    };
    let jobless = |id: &PersonId| st.people.get(*id).is_some_and(|p| p.econ.job.is_none());
    let ids = st.people.iter().map(|(id, _)| id).filter(jobless);
    ids.filter_map(|id| Some((id, shares(head(id)?)))).collect()
}

/// The cash and the food (kcal) a house holds together.
fn held(e: &Engine<MemStore>, house: &House) -> (i64, i64) {
    let econ = |id: &PersonId| &e.god().person(*id).expect("one of the house").econ;
    let food = |id| econ(id).larder.kcal(false).round() as i64;
    let cash = house.iter().map(|id| econ(id).wallet.cash.0).sum();
    (cash, house.iter().map(food).sum())
}

/// The money that came into the purse of a house from others and what the house paid others, by the log.
fn turnover(e: &Engine<MemStore>, house: &House) -> (i64, i64) {
    let ours = |p: Party| matches!(p, Party::Person(id) if house.contains(&id));
    let (mut got, mut paid) = (0, 0);
    for (_, ev) in sim_rows(e) {
        if let SimEvent::Mind(MindEvent::Transfer(t)) = ev {
            if t.what == What::Cash && ours(t.from) != ours(t.to) {
                *(if ours(t.to) { &mut got } else { &mut paid }) += t.amount;
            }
        }
    }
    (got, paid)
}

/// How the house of one dependent lived through a run.
struct Lived {
    /// The money it paid others in the run. What is left at the end says as much of its wages as of its living.
    paid: i64,
    /// It paid others, and its larder is not what it was.
    moved: bool,
}

/// The houses of the dependents `of` in the world `e`, which began as `start`.
fn houses(
    start: &Engine<MemStore>,
    e: &Engine<MemStore>,
    of: &BTreeMap<PersonId, House>,
) -> Vec<Lived> {
    of.iter()
        .map(|(id, house)| {
            let (cash0, food0) = held(start, house);
            let ((cash, food), (got, paid)) = (held(e, house), turnover(e, house));
            println!("{id:?}: cash {cash0} + {got} - {paid} = {cash}, food {food0} -> {food}");
            assert_eq!(cash0 + got - paid, cash, "the books of the house of {id:?}");
            Lived {
                paid,
                moved: paid > 0 && food != food0,
            }
        })
        .collect()
}

/// Live against skipped: most dependents live on a purse and a larder that move, as many in both runs, and each house
/// pays as much; both but for `tolerance` (a share).
fn assert_houses_live_alike(live: &[Lived], skip: &[Lived], tolerance: f64) {
    let moved = |v: &[Lived]| v.iter().filter(|h| h.moved).count() as f64 / v.len() as f64;
    let (l, s) = (moved(live), moved(skip));
    assert!(
        l >= 0.5 && s >= 0.5 && (l - s).abs() <= tolerance,
        "dependents whose house lives: {l} live, {s} skipped"
    );
    for (l, s) in live.iter().zip(skip) {
        assert!(l.paid > 0, "a lived house buys nothing");
        let apart = (l.paid - s.paid).abs() as f64 / l.paid as f64;
        assert!(
            apart <= tolerance,
            "a house pays {} live, {} skipped",
            l.paid,
            s.paid
        );
    }
}

#[test]
fn dependents_live_a_background_economy_during_a_skip_as_they_do_live() {
    // Live: day-sized steps keep the home site Active (no long skip).
    let (start, mut live) = (bare(SEED, PERSONS), bare(SEED, PERSONS));
    let of = dependents(&start);
    assert!(
        of.len() >= 2,
        "the reference household has dependents: {of:?}"
    );
    for _ in 0..DAYS {
        live.advance(Span::std_days(1)).unwrap();
    }
    // Skip: one advance beyond the skip threshold demotes every site for the whole span.
    let mut skip = bare(SEED, PERSONS);
    assert_eq!(dependents(&skip), of);
    skip.advance(Span::std_days(DAYS)).unwrap();
    // A skip of the same span spends the purse too: same direction, comparable breadth.
    assert_houses_live_alike(
        &houses(&start, &live, &of),
        &houses(&start, &skip, &of),
        0.5,
    );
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

/// A world of `cfg` in which an advance of `days` days is a long skip and one of a day is not.
fn skip_world(seed: u64, persons: u32, cfg: EngineConfig, days: i64) -> Engine<MemStore> {
    let cfg = EngineConfig {
        skip_threshold_days: days - 1,
        ..cfg
    };
    Engine::genesis(WorldSeed(seed), &spec(persons), cfg, MemStore::new()).expect("genesis")
}

/// One world after `days` days, twice: lived in steps of a day, and skipped in one advance.
fn lived_and_skipped(
    days: i64,
    make: &dyn Fn() -> Engine<MemStore>,
) -> (Engine<MemStore>, Engine<MemStore>) {
    let (mut live, mut skip) = (make(), make());
    assert_eq!(
        fingerprint_of(&live),
        fingerprint_of(&skip),
        "both runs start from one world"
    );
    let end = live.now().saturating_add(Span::std_days(days));
    for _ in 0..days {
        live.advance(Span::std_days(1)).expect("a day");
    }
    skip.advance(Span::std_days(days)).expect("a skip");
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
    // Live and skipped: the house of every dependent.
    let (mut lived, mut skipped) = (Vec::new(), Vec::new());
    for seed in SEEDS {
        let make = || skip_world(seed, PERSONS, EngineConfig::bare(), MONTH);
        let start = make();
        let (live, skip) = lived_and_skipped(MONTH, &make);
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
            // sides. Who lives alone and shares no workplace has nobody to talk to, and a child so small that others tend it
            // has no turns of its own.
            let talked: BTreeSet<PersonId> = changes.iter().map(|(_, who)| *who).collect();
            for pid in &ids {
                let lives = [&live, &skip]
                    .iter()
                    .all(|e| e.god().person(*pid).is_some_and(|p| p.core.alive));
                let small = e
                    .god()
                    .person(*pid)
                    .is_some_and(|p| we_sim::life::tended(e.god().oracles(), &p.core, e.now()));
                if !lives || small || !company(&start, &ids, *pid) {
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

        let of = dependents(&start);
        lived.extend(houses(&start, &live, &of));
        skipped.extend(houses(&start, &skip, &of));
    }
    assert!(
        accompanied > 0,
        "nobody has company, the test shows nothing"
    );
    println!("{people} people, {pairs} pairs [live, skip]: tie changes {first:?} in {FIRST_DAYS} days, {month:?} in {MONTH}, closeness {gained:?}");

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

    // The purse of a house is one, and a month is far longer than its stock of food, so every house buys in both runs. Its
    // food at the end is no measure of how much: it swings by a purchase shortly before the end. Up to a third may differ
    // by the meals, the ways and the wages of the month.
    assert!(lived.len() >= 2, "the reference household has dependents");
    assert_houses_live_alike(&lived, &skipped, 1.0 / 3.0);
}

/// life:WB-12: skipped days have the weather and the hazards of lived ones. Of the seeds 1 to 14 only 14 has all three in its
/// first month, and at once: a cataclysm with its food price from the first day, a local hazard that damages places on the third.
#[test]
fn a_skipped_month_has_the_weather_and_hazards_of_a_lived_one() {
    const FEW_DAYS: i64 = 5;
    for (seed, needs) in [(14, ["event", "place_damaged", "cataclysm_price"])] {
        let (live, skip) =
            lived_and_skipped(FEW_DAYS, &|| skip_world(seed, 8, full_cfg(), FEW_DAYS));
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
    // More than the 5 years of a far skip, and some weeks of a year that no yearly step covers.
    const FAR_DAYS: i64 = 1850;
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
