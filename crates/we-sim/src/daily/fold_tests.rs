//! Tests of long skips: folded and missed days, statistical years, and their payments, wounds, ties, wars and population.

use super::*;
use crate::action::NoExecutor;
use crate::oracles::{PolityFacts, PolityUnavailable, WeatherOracle, WeatherSample};
use crate::tests::{oracles, site_a, site_b, stormy_world, world, Stormy};
use std::sync::Arc;
use we_contracts::keys::PolityId;

/// The storms of `Stormy` with rain on every third day.
struct Rainy;
/// The one rule of that rain, for the samples as for the hourly rows.
fn wet(t: Instant) -> bool {
    t.minute().0.div_euclid(1440) % 3 == 0
}
impl WeatherOracle for Rainy {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Stormy.at(lat, lon, at).map(|w| WeatherSample {
            precip_mm_h: if wet(at) { 1.0 } else { 0.0 },
            ..w
        })
    }
    fn hazard_hours(
        &self,
        lat: f64,
        lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        let mut rows = Stormy.hazard_hours(lat, lon, start, hours)?;
        for (h, r) in (0i64..).zip(rows.iter_mut()) {
            if wet(start.saturating_add(Span::minutes(60 * h))) {
                (r.rain_mm, r.precip_mm) = (1.0, 1.0);
            }
        }
        Some(rows)
    }
    fn month_climate(
        &self,
        lat: f64,
        lon: f64,
        at: Instant,
    ) -> Option<we_hazards::local::MonthClimate> {
        Stormy.month_climate(lat, lon, at)
    }
}

/// A year of a country at war with `enemy`, or at peace.
fn facts(polity: PolityId, enemy: Option<PolityId>) -> PolityFacts {
    PolityFacts {
        polity,
        population: 10_000,
        army: 400,
        wars: enemy.into_iter().collect(),
        allies: Default::default(),
        conscription: we_contracts::world_acts::LevyWay::Levy,
        law: None,
        land: None,
        food_months: None,
        state: None,
    }
}

/// Nobody falls ill by himself or from the water: the healthy are left alone.
fn no_first_cases(or: &mut WorldOracles) {
    or.body
        .illnesses
        .values_mut()
        .for_each(|s| s.cases_per_year = 0.0);
    or.cfg.foul_days_per_year = 0.0;
}

/// Everybody can pay the food of all the days of a test.
fn rich(st: &mut WorldState) {
    for (_, p) in st.people.iter_mut() {
        p.econ.wallet.cash = we_core::units::Money(100_000_000);
    }
}

/// Oracles in whose years 0 to 5 country 1 is at war with country 2 in year 1 only; nobody falls.
fn one_war(max_catchup_days: u32) -> WorldOracles {
    let mut history = crate::society::PolityTimeline::new();
    for year in 0..=5 {
        history.insert(year, facts(PolityId(1), (year == 1).then_some(PolityId(2))));
        history.insert_guard(year, site_a(), 0);
    }
    let mut or = oracles(true);
    or.cfg.max_catchup_days = max_catchup_days;
    or.cfg.war_loss_per_day = 0.0;
    or.polity = Some(Arc::new(history));
    or
}

/// A world of Statistical sites, site a in country 1, after an advance in the given steps.
fn far(or: &WorldOracles, steps: &[i64]) -> (WorldState, Vec<(Instant, SimEvent)>) {
    let (mut st, _) = world(44, or);
    st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, Lod::Statistical).expect("lod");
    }
    let mut ev = Vec::new();
    for m in steps {
        let until = st.now.saturating_add(Span::minutes(*m));
        ev.extend(advance_timed(&mut st, or, &mut NoExecutor, until).expect("advance"));
    }
    (st, ev)
}

/// goldens:G6 (ARCHITECTURE.md 7.2): a Statistical site is rolled up year by year. The rows follow each
/// other without a hole, the population grows, the war of its country begins and ends in its years,
/// and nobody acts.
#[test]
fn a_statistical_site_is_rolled_up_by_the_year() {
    let or = one_war(400);
    let (st, ev) = far(&or, &[3 * MINUTES_PER_YEAR + 100 * 1440]);
    for site in [site_a(), site_b()] {
        let rows: Vec<(Instant, LocalDay, LocalDay)> = ev
            .iter()
            .filter_map(|(t, e)| match e {
                SimEvent::Rollup { site: s, from, to } if *s == site => Some((*t, *from, *to)),
                _ => None,
            })
            .collect();
        assert_eq!(
            rows.iter().map(|(t, ..)| t.year()).collect::<Vec<_>>(),
            [0, 1, 2],
            "{site:?}"
        );
        assert!(
            rows.windows(2).all(|w| w[1].1 .0 == w[0].2 .0 + 1),
            "{site:?}: {rows:?}"
        );
        let s = st.sites.get(site).expect("site");
        assert_eq!(s.daily_done, rows[2].0, "{site:?}");
        // the last midnight of the year
        assert_eq!(
            s.clock(st.epoch)
                .day_start(LocalDay(rows[2].2 .0 + 1))
                .year(),
            3,
            "{site:?}"
        );
        let pops: Vec<(u64, u64)> = ev
            .iter()
            .filter_map(|(_, e)| match e {
                SimEvent::RolledUp {
                    site: s,
                    population,
                    net_cash: 0,
                    ..
                } if *s == site => Some(*population),
                _ => None,
            })
            .collect();
        assert_eq!(pops.len(), 3, "{site:?}");
        assert!(
            pops.windows(2).all(|w| w[0].1 == w[1].0) && pops[2].1 > pops[0].0,
            "{site:?}: {pops:?}"
        );
        assert_eq!(s.population, pops[2].1, "{site:?}");
    }
    let wars: Vec<(i64, bool)> = ev
        .iter()
        .filter_map(|(t, e)| match e {
            SimEvent::WarDeclared { .. } => Some((t.year(), true)),
            SimEvent::WarEnded { .. } => Some((t.year(), false)),
            _ => None,
        })
        .collect();
    assert_eq!(wars, [(1, true), (2, false)]);
    assert!(
        !ev.iter()
            .any(|(_, e)| matches!(e, SimEvent::Action { .. } | SimEvent::Background { .. })),
        "nobody lives a day"
    );
    assert!(
        ev.windows(2).all(|w| w[0].0 <= w[1].0),
        "the rows never go back in time"
    );
}

/// Before the first year of a Statistical site ends nothing is settled: its days stay missed.
#[test]
fn a_statistical_site_waits_for_the_end_of_the_year() {
    let or = one_war(5);
    let start = world(44, &or).0;
    let (st, ev) = far(&or, &[100 * 1440]);
    assert!(!ev
        .iter()
        .any(|(_, e)| matches!(e, SimEvent::Rollup { .. } | SimEvent::RolledUp { .. })));
    for site in [site_a(), site_b()] {
        let (was, is) = (
            start.sites.get(site).expect("site"),
            st.sites.get(site).expect("site"),
        );
        assert_eq!(
            (is.daily_done, is.population),
            (was.daily_done, was.population),
            "{site:?}"
        );
    }
    assert_eq!(
        st.now,
        start.now.saturating_add(Span::minutes(100 * 1440)),
        "the clock moved"
    );
}

/// The years of a Statistical site do not depend on how a skip is split, with and without a fold in
/// it (w1 6.1), and neither does the first day back in focus.
#[test]
fn a_split_far_skip_has_the_same_years() {
    for max_catchup_days in [5, 400] {
        let or = one_war(max_catchup_days);
        let whole = 3 * MINUTES_PER_YEAR + 100 * 1440;
        let run = |steps: &[i64]| {
            let (mut st, ev) = far(&or, steps);
            let skipped = st.fingerprint().expect("fp");
            st.set_site_lod(site_a(), Lod::Active).expect("lod");
            advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
            (ev, skipped, st.fingerprint().expect("fp"))
        };
        assert_eq!(
            run(&[whole]),
            run(&[500 * 1440 + 77, whole - 500 * 1440 - 77]),
            "fold beyond {max_catchup_days} days"
        );
    }
}

/// life:WB-12: the days a site missed while it was Statistical were lived off screen, although it is
/// Active when they are settled: everybody has its background days, and nobody is judged, fined or
/// given a strike for not arriving at work on them.
#[test]
fn missed_days_are_lived_off_screen() {
    use we_core::id::{ActorId, PlaceId};
    let or = oracles(true);
    // A worker who is somewhere, back in focus after ten missed days.
    let back = |workplace: Option<PlaceId>| {
        let (mut st, _) = far(&or, &[10 * 1440]);
        let job =
            |st: &WorldState, pid: PersonId| st.people.get(pid).and_then(|p| p.econ.job.clone());
        let me = st
            .residents(site_a())
            .into_iter()
            .find(|p| job(&st, *p).is_some_and(|j| j.employed() && j.shift.is_some()))
            .expect("a worker with a shift");
        st.people
            .get_mut(me)
            .and_then(|p| p.econ.job.as_mut())
            .expect("job")
            .place = workplace;
        let (now, home) = (
            st.now,
            we_contracts::effect::Location {
                place: PlaceId(61),
                pos: None,
            },
        );
        apply_effects(
            &mut st,
            &or,
            &[we_contracts::effect::Effect::Move {
                who: ActorId::Person(me),
                to: home,
            }],
            None,
            now,
        )
        .expect("move");
        assert!(st.whereabouts.where_is(ActorId::Person(me)).is_some());
        st.set_site_lod(site_a(), Lod::Active).expect("lod");
        (st, me)
    };
    let (mut st, me) = back(Some(PlaceId(60)));
    let ev = advance_minutes(&mut st, &or, &mut NoExecutor, 1).expect("advance");
    assert!(
        ev.iter()
            .any(|e| matches!(e, SimEvent::Background { who, worked: true, .. } if *who == me)),
        "a workday was missed"
    );
    assert!(
        !ev.iter().any(|e| matches!(
            e,
            SimEvent::Attendance { .. }
                | SimEvent::FineUnpaid { .. }
                | SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(_))
        )),
        "{ev:?}"
    );
    assert_eq!(
        st.people
            .get(me)
            .and_then(|p| p.econ.job.as_ref())
            .expect("job")
            .strikes,
        0
    );
    // Its cash is that of a worker who has no workplace to arrive at, whom nobody judges.
    let cash = |workplace: Option<PlaceId>| {
        let (mut st, me) = back(workplace);
        assert!(!settle_missed(&mut st, &or).is_empty());
        st.people.get(me).expect("me").econ.wallet.cash
    };
    assert_eq!(cash(Some(PlaceId(60))), cash(None));
    let residents = st.residents(site_a());
    assert!(!residents.is_empty());
    for pid in residents {
        let days = ev
            .iter()
            .filter(|e| matches!(e, SimEvent::Background { who, .. } if *who == pid))
            .count();
        assert!((9..=11).contains(&days), "{pid:?}: {days} background days");
    }
}

/// DECISIONS 60: a Statistical year moves no cash, and its wages, pensions and rents are not made up for
/// at the return: the missed days bring only their own.
#[test]
fn nobody_is_paid_for_the_years_of_a_far_skip() {
    use we_core::units::Money;
    use we_mind::person::money::{Due, Home, Housing, IncomeKind, MONTH_DAYS};
    // Every payment has this size, far above the price of the food of the missed days.
    const EACH: i64 = 10_000_000;
    let or = oracles(true);
    let (mut st, ids) = world(44, &or);
    let me = ids[2];
    let until = st
        .now
        .saturating_add(Span::minutes(3 * MINUTES_PER_YEAR + 100 * 1440));
    let today = st.clock_of(me).local(st.now).day.0;
    {
        let p = st.people.get_mut(me).expect("me");
        // Nobody marries him: a wedding would take his lease.
        p.core.sex = None;
        p.core.dies = until.saturating_add(Span::minutes(MINUTES_PER_YEAR));
        p.econ.wallet.cash = Money(100 * EACH);
        let job = p.econ.job.as_mut().expect("job");
        job.wage = Money(EACH);
        job.period_days = 30;
        job.paid_to = LocalDay(today - 10);
        p.econ.dues = vec![Due {
            kind: IncomeKind::Pension,
            day: LocalDay(today + 5),
            amount: Money(EACH),
            payer: Party::World,
        }];
        p.econ.home = Some(Home {
            place: None,
            housing: Housing::Rented,
            rent: Money(EACH),
            paid_to: LocalDay(today + 12),
            landlord: Party::World,
        });
    }
    // The days of the next wage, pension and rent.
    let next = |st: &WorldState| {
        let e = &st.people.get(me).expect("me").econ;
        [
            e.job.as_ref().expect("job").paid_to.0 + 30,
            e.dues[0].day.0,
            e.home.as_ref().expect("home").paid_to.0,
        ]
    };
    let cash = |st: &WorldState| st.people.get(me).expect("me").econ.wallet.cash.0;
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, Lod::Statistical).expect("lod");
    }
    let start = next(&st);
    advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance");
    assert_eq!(cash(&st), 100 * EACH, "a Statistical year moves no cash");
    let s = st.sites.get(site_a()).expect("a");
    let first = s.clock(st.epoch).local(s.daily_done).day.0;
    let before = next(&st);
    // What falls on the last midnight of the year lapses with it.
    assert!(
        before.iter().all(|d| (first + 1..first + 31).contains(d)),
        "{before:?}: the year ended at the start of day {first}"
    );
    assert!(
        before.iter().zip(start).all(|(d, s)| (d - s) % 30 == 0),
        "everybody keeps the day of the month"
    );

    st.set_site_lod(site_a(), Lod::Active).expect("lod");
    settle_missed(&mut st, &or);
    let after = next(&st);
    let paid: Vec<i64> = after
        .iter()
        .zip(before)
        .map(|(a, b)| (a - b) / MONTH_DAYS)
        .collect();
    assert!(
        paid.iter().all(|n| (3..=4).contains(n)),
        "{paid:?} payments in about 107 missed days"
    );
    let due = (paid[0] + paid[1] - paid[2]) * EACH;
    let gain = cash(&st) - 100 * EACH;
    assert!(
        (due - EACH / 10..=due).contains(&gain),
        "gained {gain}, due {due} less the food"
    );
}

/// life:WB-12: a folded day has the talks, the weather and the hazards of the same day run by the full
/// pipeline, also where a local day is no whole number of minutes.
#[test]
fn folded_days_have_the_ties_weather_and_hazards_of_simulated_ones() {
    for len in [Span::minutes(1440), Span::ms(85_364_280)] {
        folded_days_are_simulated_days(len);
    }
}

fn folded_days_are_simulated_days(len: Span) {
    let run = |max_catchup_days: u32| {
        let (mut st, mut or) = stormy_world(44);
        or.weather = Some(Arc::new(Rainy));
        or.cfg.max_catchup_days = max_catchup_days;
        rich(&mut st);
        for site in [site_a(), site_b()] {
            st.sites.get_mut(site).expect("site").local_day.len = len;
            st.set_site_lod(site, Lod::Background).expect("lod");
        }
        let until = st.now.saturating_add(Span::std_days(60));
        let folded = fold_timed(&mut st, &or, until);
        let ties = st.ties.clone();
        let mut ev = folded.clone();
        ev.extend(advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"));
        (st, folded, ties, ev)
    };
    let rows = |ev: &[(Instant, SimEvent)]| {
        ev.iter()
            .filter(|(_, e)| matches!(e, SimEvent::Weather { .. } | SimEvent::Hazard { .. }))
            .cloned()
            .collect::<Vec<_>>()
    };
    let (short, folded, ties, ev) = run(5);
    let (long, none, no_ties, ev_long) = run(400);
    assert!(
        none.is_empty() && no_ties != ties,
        "only one run folds, and people talk in its fold"
    );
    for (kind, n) in [
        ("sim.rolled_up", 2),
        ("sim.weather", 10),
        ("sim.hazard", 10),
    ] {
        let found = folded.iter().filter(|(_, e)| e.kind() == kind).count();
        assert!(found >= n, "{found} rows of {kind} in the fold");
    }
    assert!(
        !folded.iter().any(|(_, e)| matches!(
            e,
            SimEvent::Background { .. } | SimEvent::Mind(we_mind::events::MindEvent::TieChanged(_))
        )),
        "the daily reports are folded away"
    );
    assert_eq!(rows(&ev), rows(&ev_long));
    assert_eq!(short.ties, long.ties);
}

/// Who is hurt lives the folded days in the body and heals; the healthy skip them.
#[test]
fn a_wound_heals_in_a_fold() {
    let mut or = oracles(true);
    or.cfg.max_catchup_days = 5;
    no_first_cases(&mut or);
    let (mut st, ids) = world(44, &or);
    rich(&mut st);
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, Lod::Background).expect("lod");
    }
    let (hurt, well) = (ids[2], ids[1]);
    let cut = WoundSpec {
        id: None,
        part: Some(we_core::scale::BodyPart::LeftArm),
        kind: WoundKind::Cut,
        severity: 1,
        bleed_ml_min: 0.0,
        dirty_water: false,
    };
    assert!(wound_body(
        st.people
            .get_mut(hurt)
            .and_then(|p| p.body.as_mut())
            .expect("body"),
        &cut
    ));
    let clock = |st: &WorldState, pid: PersonId| {
        st.people
            .get(pid)
            .and_then(|p| p.body.as_ref())
            .expect("body")
            .now()
    };
    let (hurt0, well0) = (clock(&st, hurt), clock(&st, well));
    let until = st.now.saturating_add(Span::std_days(60));
    assert!(!fold_timed(&mut st, &or, until).is_empty());
    assert!(st
        .people
        .get(hurt)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .wounds
        .iter()
        .all(|w| w.healed > 0.0));
    assert!(
        clock(&st, hurt).since(hurt0) >= Span::std_days(1),
        "the hurt body lived the days"
    );
    assert_eq!(clock(&st, well), well0, "the healthy body did not");
    assert_eq!(
        st.people.get(well).expect("p").cursor,
        st.sites.get(site_a()).expect("a").daily_done
    );
}

/// An illness runs its course in a fold: who fell ill before a long skip is not still ill after it.
#[test]
fn an_illness_passes_in_a_fold() {
    let mut or = oracles(true);
    or.cfg.max_catchup_days = 5;
    no_first_cases(&mut or);
    let (mut st, ids) = world(44, &or);
    rich(&mut st);
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, Lod::Background).expect("lod");
    }
    let sick = ids[2];
    let cold = we_body::types::IllnessId::named("common_cold");
    assert!(or.body.illnesses.contains_key(&cold));
    let b = st
        .people
        .get_mut(sick)
        .and_then(|p| p.body.as_mut())
        .expect("body");
    let since = b.now_min();
    b.illnesses.push(we_body::illness::Illness {
        id: cold,
        since,
        days: 7,
        severe: false,
    });
    let until = st.now.saturating_add(Span::std_days(60));
    assert!(!fold_timed(&mut st, &or, until).is_empty());
    let p = st.people.get(sick).expect("p");
    let b = p.body.as_ref().expect("body");
    assert!(p.core.alive && b.illnesses.is_empty(), "{:?}", b.illnesses);
    assert!(b.immune.contains_key(&cold), "it recovered");
}

/// The test world with both sites at `lod`, and at site a (one with a dressed cut, one with a cold, one
/// well). Nobody dies of age.
fn unwell(or: &WorldOracles, lod: Lod) -> (WorldState, [PersonId; 3]) {
    let (mut st, ids) = world(44, or);
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, lod).expect("lod");
    }
    rich(&mut st);
    for (_, p) in st.people.iter_mut() {
        p.core.dies = Instant::MAX;
    }
    let (hurt, sick, well) = (ids[1], ids[2], ids[0]);
    let cut = WoundSpec {
        id: None,
        part: Some(we_core::scale::BodyPart::LeftArm),
        kind: WoundKind::Cut,
        severity: 1,
        bleed_ml_min: 0.0,
        dirty_water: false,
    };
    let b = st
        .people
        .get_mut(hurt)
        .and_then(|p| p.body.as_mut())
        .expect("body");
    assert!(wound_body(b, &cut));
    for w in &mut b.wounds {
        // no sepsis: the test is about the days, not about its dice
        w.treated = we_contracts::scales::Treatment::Surgical;
    }
    let b = st
        .people
        .get_mut(sick)
        .and_then(|p| p.body.as_mut())
        .expect("body");
    let since = b.now_min();
    b.illnesses.push(we_body::illness::Illness {
        id: we_body::types::IllnessId::named("common_cold"),
        since,
        days: 7,
        severe: false,
    });
    (st, [hurt, sick, well])
}

/// The wound of `unwell` healed and the cold passed since `before`, in the days they took and no more; the
/// healthy body lived none of them. The cursors of all three stand at `at`.
fn assert_well_again(
    before: &WorldState,
    st: &WorldState,
    [hurt, sick, well]: [PersonId; 3],
    at: Instant,
) {
    for pid in [hurt, sick, well] {
        let p = st.people.get(pid).expect("p");
        let b = p.body.as_ref().expect("body");
        assert!(
            p.core.alive && b.wounds.is_empty() && b.illnesses.is_empty(),
            "{pid:?}: {:?} {:?}",
            b.wounds,
            b.illnesses
        );
        assert_eq!(p.cursor, at, "{pid:?}");
        let lived = b.now().since(
            before
                .people
                .get(pid)
                .and_then(|p| p.body.as_ref())
                .expect("body")
                .now(),
        );
        if pid == well {
            assert_eq!(lived, Span::ms(0), "the healthy body rested");
        } else {
            assert!(
                lived >= Span::std_days(1) && lived < Span::std_days(50),
                "{pid:?} lived {lived:?}"
            );
        }
    }
}

/// Wounds and illnesses from before a far skip are over when it ends, also right after the end of a year,
/// when next to no missed days are left to live them in.
#[test]
fn wounds_and_illnesses_pass_in_a_statistical_year() {
    let or = oracles(true);
    let (mut st, who) = unwell(&or, Lod::Statistical);
    let before = st.clone();
    advance(
        &mut st,
        &or,
        &mut NoExecutor,
        Instant::at_minute(MINUTES_PER_YEAR + 2 * 1440),
    )
    .expect("skip");
    let done = st.sites.get(site_a()).expect("a").daily_done;
    assert_eq!(done.year(), 0, "one yearly step and nothing after it");
    assert_well_again(&before, &st, who, done);
}

/// The hurt and the ill of a Statistical site live their days between the deaths of its other people, in a
/// fold as in slices: who dies of a wound does so before a natural death that would come later, the
/// clocks of the dead stop at their deaths, and no body cursor depends on where the skip is split.
#[test]
fn a_split_far_skip_has_the_same_wounds_and_illnesses() {
    const DAY: i64 = 1440;
    let whole = 3 * MINUTES_PER_YEAR + 100 * DAY;
    for max_catchup_days in [5, 400] {
        let mut or = one_war(max_catchup_days);
        // an infection never clears, and sepsis kills on its first day
        or.body
            .infection_clear_p
            .values_mut()
            .for_each(|p| *p = 0.0);
        or.body.cfg.sepsis_death_day = 1.0;
        let run = |steps: &[i64]| {
            let (mut st, ids) = world(44, &or);
            let start = st.now;
            for site in [site_a(), site_b()] {
                st.set_site_lod(site, Lod::Statistical).expect("lod");
            }
            for (_, p) in st.people.iter_mut() {
                p.core.dies = start.saturating_add(Span::minutes(50 * MINUTES_PER_YEAR));
            }
            // At site a a healthy person (0) and an ill one (3) die of age while others are unwell, and the
            // hurt one (1) would later. At site b the only ill person (5) does, then a healthy one (7).
            for (k, minutes) in [
                (0, 5 * DAY + 222),
                (1, 200 * DAY + 333),
                (3, 3 * DAY + 333),
                (5, 3 * DAY + 444),
                (7, 20 * DAY + 111),
            ] {
                st.people.get_mut(ids[k]).expect("p").core.dies =
                    start.saturating_add(Span::minutes(minutes));
            }
            let cut = WoundSpec {
                id: None,
                part: Some(we_core::scale::BodyPart::LeftArm),
                kind: WoundKind::Cut,
                severity: 3,
                bleed_ml_min: 0.0,
                dirty_water: false,
            };
            let b = st
                .people
                .get_mut(ids[1])
                .and_then(|p| p.body.as_mut())
                .expect("body");
            assert!(wound_body(b, &cut));
            for w in &mut b.wounds {
                (w.infected, w.infected_day) = (true, Some(4));
            }
            for k in [2, 3, 5] {
                let b = st
                    .people
                    .get_mut(ids[k])
                    .and_then(|p| p.body.as_mut())
                    .expect("body");
                let since = b.now_min();
                b.illnesses.push(we_body::illness::Illness {
                    id: we_body::types::IllnessId::named("common_cold"),
                    since,
                    days: 7,
                    severe: false,
                });
            }
            let mut ev = Vec::new();
            for m in steps {
                let until = st.now.saturating_add(Span::minutes(*m));
                ev.extend(advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"));
            }
            let skipped = st.clone();
            st.set_site_lod(site_a(), Lod::Active).expect("lod");
            advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
            (start, ids, skipped, ev, st.fingerprint().expect("fp"))
        };
        let (start, ids, st, ev, back) = run(&[whole]);
        let case = format!("fold beyond {max_catchup_days} days");
        let person = |k: usize| st.people.get(ids[k]).expect("p");
        let cause = |k: usize| {
            ev.iter().find_map(|(_, e)| match e {
                SimEvent::PersonDied { who, cause, .. } if *who == ids[k] => Some(cause.as_str()),
                _ => None,
            })
        };
        assert_eq!([0, 3, 5, 7].map(cause), [Some("lifespan"); 4], "{case}");
        assert!(
            cause(1).is_some_and(|c| c != "lifespan"),
            "{case}: {:?}",
            cause(1)
        );
        assert!(
            person(1).core.dies < start.saturating_add(Span::minutes(20 * DAY)),
            "{case}: the wound kills in its days"
        );
        for k in [0, 1, 3, 5, 7] {
            assert_eq!(
                person(k).plan.busy_until,
                person(k).core.dies.minute().0,
                "{case}: the clock of {k} stops at the death"
            );
        }
        // the healthy rest day by day as long as somebody at the site is unwell, and no longer
        for (healthy, last) in [(0, 0), (7, 5)] {
            let clock = st
                .sites
                .get(person(healthy).core.site)
                .expect("site")
                .clock(st.epoch);
            assert_eq!(
                person(healthy).cursor,
                clock.day_start(clock.local(person(last).core.dies).day),
                "{case}: {healthy}"
            );
        }
        assert!(
            person(2).core.alive && person(2).body.as_ref().expect("body").illnesses.is_empty(),
            "{case}: the cold passed"
        );
        // split among these days, and long after them
        for split in [4 * DAY + 77, 500 * DAY + 77] {
            let (_, _, st2, ev2, back2) = run(&[split, whole - split]);
            assert_eq!(ev, ev2, "{case}, split at {split}");
            assert_eq!(
                st.fingerprint().expect("fp"),
                st2.fingerprint().expect("fp"),
                "{case}, split at {split}"
            );
            assert_eq!(
                back, back2,
                "{case}, split at {split}: the first day back in focus"
            );
        }
    }
}

/// So they are in the sampled days of a very long fold.
#[test]
fn wounds_and_illnesses_pass_in_the_sampled_days_of_a_fold() {
    let or = oracles(true);
    let (mut st, who) = unwell(&or, Lod::Background);
    let before = st.clone();
    let s = st.sites.get(site_a()).expect("a");
    let clock = s.clock(st.epoch);
    let first = LocalDay(clock.local(s.daily_done).day.0 + 1);
    let at = clock.day_start(LocalDay(first.0 + 59));
    sampled_days(&mut st, &or, site_a(), first, 60, at);
    assert_well_again(&before, &st, who, at);
}

/// The sampled days pay each wage, pension and rent that falls due in them once, beside the food. The next of each falls due after these days.
#[test]
fn the_sampled_part_of_a_fold_pays_its_paydays_once() {
    use we_core::units::Money;
    use we_mind::person::money::{Due, Home, Housing, IncomeKind};
    const CASH: i64 = 1_000_000;
    let or = oracles(true);
    // Cash after 70 sampled days with (or without) a job, a pension and a rent, and the days of their next.
    let run = |periodic: bool| -> (i64, Option<[i64; 3]>) {
        let (mut st, ids) = world(44, &or);
        let s = st.sites.get(site_a()).expect("a");
        let clock = s.clock(st.epoch);
        let today = clock.local(s.daily_done).day.0;
        let p = st.people.get_mut(ids[2]).expect("p");
        p.core.dies = Instant::MAX;
        let econ = &mut p.econ;
        econ.wallet.cash = Money(CASH);
        econ.stock = Default::default();
        if periodic {
            let job = econ.job.as_mut().expect("job");
            (job.wage, job.period_days, job.paid_to) = (Money(9000), 30, LocalDay(today - 10));
            econ.dues = vec![Due {
                kind: IncomeKind::Pension,
                day: LocalDay(today + 5),
                amount: Money(700),
                payer: Party::World,
            }];
            econ.home = Some(Home {
                place: None,
                housing: Housing::Rented,
                rent: Money(300),
                paid_to: LocalDay(today + 12),
                landlord: Party::World,
            });
        } else {
            (econ.job, econ.dues, econ.home) = (None, Vec::new(), None);
        }
        sampled_days(
            &mut st,
            &or,
            site_a(),
            LocalDay(today + 1),
            70,
            clock.day_start(LocalDay(today + 70)),
        );
        let econ = &st.people.get(ids[2]).expect("p").econ;
        let next = econ.job.as_ref().zip(econ.home.as_ref()).map(|(j, h)| {
            [
                j.paid_to.0 + 30 - today,
                econ.dues[0].day.0 - today,
                h.paid_to.0 - today,
            ]
        });
        (econ.wallet.cash.0, next)
    };
    let (fed, _) = run(false);
    let (paid, next) = run(true);
    assert!(fed < CASH, "the food of the days is paid");
    // wages of the days 20 and 50, pensions of 5, 35 and 65, rents of 12 and 42
    assert_eq!(
        paid - fed,
        2 * 9000 + 3 * 700 - 2 * 300,
        "the payments, besides the same food"
    );
    // the day today + 70 itself is lived after the fold
    assert_eq!(next, Some([80, 95, 72]));
}

/// What cannot be paid in the sampled days stays owed, as on any other day: a rent above the purse, and an
/// income whose payer the books refuse, which is reported.
#[test]
fn the_sampled_part_of_a_fold_leaves_unpaid_dues_owed() {
    use we_core::units::Money;
    use we_mind::person::money::{Due, Home, Housing, IncomeKind};
    let or = oracles(true);
    let (mut st, ids) = world(44, &or);
    let s = st.sites.get(site_a()).expect("a");
    let clock = s.clock(st.epoch);
    let today = clock.local(s.daily_done).day.0;
    let nobody = Party::Person(PersonId(987_654_321));
    let p = st.people.get_mut(ids[3]).expect("p");
    p.core.dies = Instant::MAX;
    p.econ.wallet.cash = Money(0);
    // He does not starve of it: the larder lasts.
    p.econ.stock.0.insert(
        we_mind::person::money::good(we_mind::person::money::goods::PORTION),
        1000,
    );
    p.econ.job = None;
    p.econ.dues = vec![Due {
        kind: IncomeKind::Pension,
        day: LocalDay(today + 5),
        amount: Money(700),
        payer: nobody,
    }];
    p.econ.home = Some(Home {
        place: None,
        housing: Housing::Rented,
        rent: Money(300),
        paid_to: LocalDay(today + 12),
        landlord: Party::World,
    });
    let (ev, _) = sampled_days(
        &mut st,
        &or,
        site_a(),
        LocalDay(today + 1),
        70,
        clock.day_start(LocalDay(today + 70)),
    );
    let econ = &st.people.get(ids[3]).expect("p").econ;
    assert_eq!(econ.wallet.cash, Money(0));
    assert_eq!(
        econ.dues[0].day,
        LocalDay(today + 5),
        "the pension is still due"
    );
    assert_eq!(
        econ.home.as_ref().expect("home").paid_to,
        LocalDay(today + 12),
        "the rent is still owed"
    );
    assert!(
        ev.iter().any(
            |(_, e)| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.rollup.economy:"))
        ),
        "{ev:?}"
    );
}

/// s07 3.11: a fold runs the daily decay of ties on each of its days, and a grudge or a respect fades in it
/// by its half-life all the same.
#[test]
fn ties_fade_in_a_fold_by_their_half_lives() {
    use we_contracts::scales::TieScale;
    use we_mind::person::ties::{Tie, TieAxis};
    let mut or = oracles(true);
    or.cfg.max_catchup_days = 5;
    no_first_cases(&mut or);
    let (mut st, ids) = world(44, &or);
    rich(&mut st);
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, Lod::Background).expect("lod");
    }
    let m = st.now.minute().0;
    let mut tie = Tie::new(0, 0, m);
    tie.sparse.insert(TieScale::Grudge, (60, m));
    tie.sparse.insert(TieScale::Respect, (60, m));
    st.ties.insert(ids[0], ids[2], tie);
    let before = st.ties.clone();
    let bases = crate::kin::kin_bases(&st, site_a());
    let until = st.now.saturating_add(Span::std_days(330));
    assert!(!fold_timed(&mut st, &or, until).is_empty());
    let now = st.now.minute().0;
    assert!(now - m > 300 * 1440, "the fold is long");
    let value = |book: &we_mind::TieBook, axis: TieAxis| {
        book.value(ids[0], ids[2], axis, now, &bases, 1440, &or.mind.ties)
    };
    for axis in [TieAxis::Grudge, TieAxis::Respect] {
        assert_eq!(value(&st.ties, axis), value(&before, axis), "{axis:?}");
    }
    assert_eq!(
        value(&st.ties, TieAxis::Grudge),
        0,
        "more than ten half-lives"
    );
    assert!(
        value(&st.ties, TieAxis::Respect) < 10,
        "more than three half-lives"
    );
}

/// Country 1 owns the sites in year 0; from year 1 on it is gone and country 3 owns them.
struct Heir(crate::society::PolityTimeline);
impl crate::oracles::PolityOracle for Heir {
    fn facts(&self, polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable> {
        crate::oracles::PolityOracle::facts(&self.0, polity, year)
    }
    fn site_guard(&self, _site: SiteId, _year: i64) -> Result<u64, PolityUnavailable> {
        Ok(0)
    }
    fn site_polity(&self, _site: SiteId, year: i64) -> Result<Option<PolityId>, PolityUnavailable> {
        Ok(Some(if year == 0 { PolityId(1) } else { PolityId(3) }))
    }
}

/// w1 8.10: the days a site missed in a far skip, and those of a site out of focus, take the owner of their
/// year too: the war of the country that died in the new year ends and its soldiers come home.
#[test]
fn simulated_days_follow_the_owner_of_their_year() {
    let mut history = crate::society::PolityTimeline::new();
    // The army is the whole people: every man who can serve does.
    let all = |f: PolityFacts| PolityFacts {
        army: f.population,
        ..f
    };
    history.insert(0, all(facts(PolityId(1), Some(PolityId(2)))));
    history.insert(1, all(facts(PolityId(3), None)));
    let mut or = oracles(true);
    or.cfg.war_loss_per_day = 0.0;
    or.polity = Some(Arc::new(Heir(history)));
    for lod in [Lod::Statistical, Lod::Background] {
        let (mut st, ids) = world(44, &or);
        rich(&mut st);
        st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
        for (_, p) in st.people.iter_mut() {
            p.core.dies = Instant::MAX;
        }
        let men = [ids[0], ids[2]];
        for pid in men {
            st.people.get_mut(pid).expect("p").core.sex = Some(we_contracts::scales::Sex::Male);
        }
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, lod).expect("lod");
        }
        let mut ev = advance_timed(
            &mut st,
            &or,
            &mut NoExecutor,
            Instant::at_minute(MINUTES_PER_YEAR + 3 * 1440),
        )
        .expect("skip");
        if lod == Lod::Statistical {
            assert!(
                men.iter().all(|p| st.society.drafted.contains_key(p)),
                "soldiers of the last yearly step"
            );
            st.set_site_lod(site_a(), Lod::Active).expect("lod");
            ev.extend(settle_missed(&mut st, &or));
        }
        let wars: Vec<(i64, bool)> = ev
            .iter()
            .filter_map(|(t, e)| match e {
                SimEvent::WarDeclared { site, enemy }
                    if *site == site_a() && *enemy == PolityId(2) =>
                {
                    Some((t.year(), true))
                }
                SimEvent::WarEnded { site, enemy }
                    if *site == site_a() && *enemy == PolityId(2) =>
                {
                    Some((t.year(), false))
                }
                _ => None,
            })
            .collect();
        assert_eq!(wars, [(0, true), (1, false)], "{lod:?}");
        let s = st.sites.get(site_a()).expect("a");
        assert_eq!(s.polity, Some(PolityId(3)), "{lod:?}");
        assert_eq!(
            s.polity_now.as_ref().map(|n| (n.year, n.polity)),
            Some((1, PolityId(3))),
            "{lod:?}"
        );
        for pid in men {
            assert!(
                !st.society.drafted.contains_key(&pid),
                "{lod:?}: {pid:?} is released"
            );
            assert!(
                st.people.get(pid).expect("p").ext.squad.is_none(),
                "{lod:?}: {pid:?} left the old army"
            );
        }
    }
}

/// The people of site a in years 0 to 3, beside another history; nothing is recorded after them.
struct Census(Arc<dyn crate::oracles::PolityOracle>);
const PEOPLE: [u64; 4] = [900, 2000, 300, 5000];
impl crate::oracles::PolityOracle for Census {
    fn facts(&self, polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable> {
        self.0.facts(polity, year)
    }
    fn site_guard(&self, site: SiteId, year: i64) -> Result<u64, PolityUnavailable> {
        self.0.site_guard(site, year)
    }
    fn site_people(&self, site: SiteId, year: i64) -> Result<Option<u64>, PolityUnavailable> {
        if site != site_a() {
            return Ok(None);
        }
        usize::try_from(year)
            .ok()
            .and_then(|y| PEOPLE.get(y))
            .map(|n| Some(*n))
            .ok_or(PolityUnavailable::NotRecorded)
    }
}

fn counted(max_catchup_days: u32) -> WorldOracles {
    let mut or = one_war(max_catchup_days);
    or.polity = Some(Arc::new(Census(or.polity.take().expect("a history"))));
    or
}

/// far-skip-rollup#0, DECISIONS 66: a settlement has the people its country's history counts there, not a
/// growth of its own, and a muster takes its share of them in the same year.
#[test]
fn a_settlement_has_the_people_of_its_year() {
    let or = counted(400);
    let (_, ev) = far(&or, &[3 * MINUTES_PER_YEAR + 100 * 1440]);
    let rows = |site: SiteId| -> Vec<(u64, u64)> {
        ev.iter()
            .filter_map(|(_, e)| match e {
                SimEvent::RolledUp {
                    site: s,
                    population,
                    ..
                } if *s == site => Some(*population),
                _ => None,
            })
            .collect()
    };
    let ends: Vec<u64> = rows(site_a()).iter().map(|r| r.1).collect();
    assert_eq!(ends.len(), 3);
    for (n, counted) in ends.iter().zip(PEOPLE) {
        // the count of the year and the growth of at most one year
        assert!(
            (counted..=counted + counted / 500 + 1).contains(n),
            "{ends:?}"
        );
    }
    let sizes: Vec<u32> = ev
        .iter()
        .filter_map(|(_, e)| match e {
            SimEvent::Mustered { site, size, .. } if *site == site_a() => Some(*size),
            _ => None,
        })
        .collect();
    assert_eq!(
        sizes,
        [80],
        "400 soldiers of 10 000 people, 2002 of them here"
    );
    // Where nobody counts, the closed growth goes on.
    let b = rows(site_b());
    assert!(
        b.windows(2).all(|w| w[0].1 == w[1].0 && w[1].1 > w[0].1),
        "{b:?}"
    );
}

/// The count of a year does not depend on the level of detail of the skip or on how it is split. A year whose count is
/// refused is a gap, told once, and the settlement grows on from the last count.
#[test]
fn the_people_of_a_year_do_not_depend_on_the_skip() {
    let or = counted(5);
    let whole = 3 * MINUTES_PER_YEAR + 100 * 1440;
    let run = |lod: Lod, steps: &[i64]| {
        let (mut st, _) = world(44, &or);
        st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, lod).expect("lod");
        }
        for m in steps {
            let until = st.now.saturating_add(Span::minutes(*m));
            advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance");
        }
        st.set_site_lod(site_a(), Lod::Active).expect("lod");
        settle_missed(&mut st, &or);
        st
    };
    let people = |st: &WorldState| {
        st.sites
            .get(site_a())
            .map(|s| (s.population, s.pop_anchor))
            .expect("a")
    };
    let mut st = run(Lod::Statistical, &[whole]);
    assert_eq!(people(&st).0, 5001, "a hundred days after a count of 5000");
    let cut = 500 * 1440 + 77;
    for (lod, steps) in [
        (Lod::Statistical, vec![cut, whole - cut]),
        (Lod::Background, vec![whole]),
        (Lod::Background, vec![cut, whole - cut]),
    ] {
        assert_eq!(people(&run(lod, &steps)), people(&st), "{lod:?} {steps:?}");
    }

    let later = Instant::at_minute(4 * MINUTES_PER_YEAR + 1440);
    let gap = grow_population(&mut st, &or, site_a(), later);
    assert!(
        matches!(&gap, Some(SimEvent::Gap { code }) if code.starts_with("sim.population.unavailable") && code.ends_with("nothing is recorded for the year")),
        "{gap:?}"
    );
    assert_eq!(
        grow_population(&mut st, &or, site_a(), later),
        None,
        "told once"
    );
    assert_eq!(people(&st).0, 5005, "a year of growth from the last count");
}

// ---- what a fold may not leave out

/// A world of the given level of detail whose people can pay their food and die of no age, with nobody falling ill.
fn lasting(or: &WorldOracles, seed: u64, lod: Lod) -> (WorldState, Vec<PersonId>) {
    let (mut st, ids) = world(seed, or);
    rich(&mut st);
    for (_, p) in st.people.iter_mut() {
        p.core.dies = Instant::MAX;
    }
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, lod).expect("lod");
    }
    (st, ids)
}

fn go(st: &mut WorldState, or: &WorldOracles, steps: &[i64]) -> Vec<(Instant, SimEvent)> {
    let mut ev = Vec::new();
    for m in steps {
        let until = st.now.saturating_add(Span::minutes(*m));
        ev.extend(advance_timed(st, or, &mut NoExecutor, until).expect("advance"));
    }
    ev
}

/// Only `pid` is left alive, without a household, a job, incomes, a rent or a larder.
fn alone(st: &mut WorldState, pid: PersonId, cash: i64) {
    for (id, p) in st.people.iter_mut() {
        p.core.alive = id == pid;
    }
    let p = st.people.get_mut(pid).expect("p");
    (p.core.dies, p.core.head, p.core.relation) = (Instant::MAX, None, None);
    p.econ.wallet.cash = we_core::units::Money(cash);
    p.econ.stock = Default::default();
    (p.econ.job, p.econ.dues, p.econ.home) = (None, Vec::new(), None);
}

/// A war inside a fold drafts, kills and ends as day by day.
#[test]
fn a_war_inside_a_fold_drafts_and_kills_as_day_by_day() {
    let mut history = crate::society::PolityTimeline::new();
    for year in 0..=5 {
        let f = facts(PolityId(1), (1..=2).contains(&year).then_some(PolityId(2)));
        history.insert(
            year,
            PolityFacts {
                army: f.population,
                ..f
            },
        );
        history.insert_guard(year, site_a(), 0);
    }
    let history: Arc<dyn crate::oracles::PolityOracle> = Arc::new(history);
    let mut fell = false;
    for seed in 1..=20 {
        let run = |max_catchup_days: u32| {
            let mut or = oracles(true);
            no_first_cases(&mut or);
            or.cfg.max_catchup_days = max_catchup_days;
            or.cfg.war_loss_per_day = 0.0005;
            or.polity = Some(history.clone());
            let (mut st, ids) = lasting(&or, seed, Lod::Background);
            st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
            for pid in [ids[0], ids[2]] {
                st.people.get_mut(pid).expect("p").core.sex = Some(we_contracts::scales::Sex::Male);
            }
            let ev = go(&mut st, &or, &[4 * MINUTES_PER_YEAR]);
            ev.into_iter()
                .filter(|(_, e)| match e {
                    SimEvent::WarDeclared { .. }
                    | SimEvent::WarEnded { .. }
                    | SimEvent::Drafted { .. } => true,
                    SimEvent::PersonDied { cause, .. } => cause == "war",
                    _ => false,
                })
                .collect::<Vec<_>>()
        };
        let (folded, daily) = (run(5), run(2000));
        assert_eq!(folded, daily, "seed {seed}");
        assert!(
            folded
                .iter()
                .any(|(_, e)| matches!(e, SimEvent::Drafted { .. })),
            "seed {seed}: {folded:?}"
        );
        if folded
            .iter()
            .any(|(_, e)| matches!(e, SimEvent::PersonDied { .. }))
        {
            fell = true;
            break;
        }
    }
    assert!(
        fell,
        "three men in ten fall in two years of war: somebody does in twenty worlds"
    );
}

/// A sentence ends on its day inside a fold, and the wage of the days in prison is not earned.
#[test]
fn a_sentence_ends_inside_a_fold() {
    use crate::law::{law_custody, LawCase, RawCase, Sentence};
    let paid_to = |st: &WorldState, pid: PersonId| {
        st.people
            .get(pid)
            .and_then(|p| p.econ.job.as_ref())
            .expect("job")
            .paid_to
            .0
    };
    let run = |max_catchup_days: u32, held: bool| {
        let mut or = oracles(true);
        no_first_cases(&mut or);
        or.cfg.max_catchup_days = max_catchup_days;
        let (mut st, ids) = lasting(&or, 44, Lod::Background);
        let (me, now) = (ids[2], st.now);
        let today = st.clock_of(me).local(now).day;
        {
            let job = st
                .people
                .get_mut(me)
                .and_then(|p| p.econ.job.as_mut())
                .expect("job");
            // The next payday lies after all the days of the test: only custody moves the date.
            (job.period_days, job.paid_to) = (1000, today);
        }
        if held {
            let mut case = LawCase::new(
                1,
                RawCase::new(
                    now,
                    we_contracts::effect::OffenceKind::Stole,
                    me,
                    Some(ids[0]),
                    site_a(),
                ),
                Vec::new(),
            );
            (case.held, case.held_day) = (true, Some(today));
            (case.sentence, case.release_day) =
                (Some(Sentence::Prison), Some(LocalDay(today.0 + 31)));
            st.society.cases.push(case);
            st.society.captives.insert(me, law_custody(me, now));
        }
        go(&mut st, &or, &[60 * 1440]);
        (
            crate::law::in_custody(&st, me),
            st.society.captives.get(&me).and_then(|c| c.until),
            paid_to(&st, me) - today.0,
        )
    };
    for max_catchup_days in [5, 400] {
        let (held, until, moved) = run(max_catchup_days, true);
        let (_, none, free) = run(max_catchup_days, false);
        assert!(
            !held && none.is_none(),
            "{max_catchup_days}: he is free again"
        );
        let start = world(44, &oracles(true)).0;
        let clock = start.sites.get(site_a()).expect("a").clock(start.epoch);
        let release = clock.day_start(LocalDay(clock.local(start.now).day.0 + 31));
        assert_eq!(
            until,
            Some(release),
            "{max_catchup_days}: on the day of his release"
        );
        assert!(
            (30..=31).contains(&(moved - free)),
            "{max_catchup_days}: {moved} days without a wage, {free} without the arrest"
        );
    }
}

/// A couple has the same children however the time passes, and none after the father's death.
#[test]
fn a_couple_has_the_same_children_however_time_passes() {
    use crate::state::Relation;
    use we_contracts::scales::Sex;
    let year = MINUTES_PER_YEAR;
    let mut any = 0;
    for seed in [44, 45] {
        for widowed in [false, true] {
            let run = |lod: Lod, max_catchup_days: u32, steps: &[i64]| {
                let mut or = oracles(true);
                no_first_cases(&mut or);
                or.cfg.max_catchup_days = max_catchup_days;
                let (mut st, ids) = lasting(&or, seed, lod);
                let start = st.now;
                for (k, sex, relation, head, age) in [
                    (0, Sex::Male, Relation::Head, None, 25),
                    (1, Sex::Female, Relation::Wife, Some(ids[0]), 20),
                ] {
                    let core = &mut st.people.get_mut(ids[k]).expect("p").core;
                    (core.sex, core.relation, core.head) = (Some(sex), Some(relation), head);
                    core.born = start.saturating_add(Span::minutes(-age * year));
                }
                let dies = start.saturating_add(Span::minutes(3 * year));
                if widowed {
                    st.people.get_mut(ids[0]).expect("father").core.dies = dies;
                }
                go(&mut st, &or, steps);
                let of: Vec<(String, Instant)> = st
                    .people
                    .values()
                    .filter(|p| {
                        p.core.mother == Some(ids[1])
                            && p.core.father == Some(ids[0])
                            && p.core.natural.starts_with("born.")
                    })
                    .map(|p| (p.core.natural.clone(), p.core.born))
                    .collect();
                for p in st
                    .people
                    .values()
                    .filter(|p| p.core.alive && p.core.natural.starts_with("born."))
                {
                    assert_eq!(
                        p.plan.busy_until,
                        st.now.minute().0,
                        "the clock of a child stands at the end of the skip"
                    );
                }
                if widowed {
                    let last = dies.saturating_add(Span::minutes(285 * 1440));
                    assert!(
                        of.iter().all(|(_, born)| *born <= last),
                        "{of:?}: conceived after the death of the father"
                    );
                }
                of
            };
            let whole = 8 * year;
            let daily = run(Lod::Background, 4000, &[whole]);
            assert_eq!(
                run(Lod::Background, 5, &[whole]),
                daily,
                "seed {seed}: a fold"
            );
            assert_eq!(
                run(Lod::Statistical, 400, &[whole]),
                daily,
                "seed {seed}: a far skip"
            );
            assert_eq!(
                run(
                    Lod::Statistical,
                    400,
                    &[1000 * 1440 + 77, whole - 1000 * 1440 - 77]
                ),
                daily,
                "seed {seed}: a far skip cut in two"
            );
            any += daily.len();
        }
    }
    assert!(any > 0, "about one child in 1550 days of marriage");
}

/// Local hazards come in a far skip too, and are never more than a month behind where somebody lives.
#[test]
fn a_far_skip_has_local_hazards() {
    let (mut st, or) = stormy_world(44);
    for (_, p) in st.people.iter_mut() {
        p.core.dies = Instant::MAX;
    }
    for site in [site_a(), site_b()] {
        st.set_site_lod(site, Lod::Statistical).expect("lod");
    }
    let ev = go(&mut st, &or, &[10 * MINUTES_PER_YEAR]);
    let years: std::collections::BTreeSet<i64> = ev
        .iter()
        .filter(|(_, e)| matches!(e, SimEvent::Hazard { .. }))
        .map(|(t, _)| t.year())
        .collect();
    assert!(years.len() >= 3, "storms of many years: {years:?}");
    for (id, s) in st
        .sites
        .iter()
        .filter(|(id, _)| !st.residents(*id).is_empty())
    {
        let today = s.clock(st.epoch).local(st.now).day.0;
        let drawn = s.hazards.drawn().expect("the ledger runs");
        assert!(
            today - drawn <= SPAN_HAZARD_DAYS + 1,
            "{id:?}: drawn up to {drawn}, today is {today}"
        );
    }
}

/// No day is lived twice: what a far skip had of births and birthdays does not come again when the days of its last year
/// are settled.
#[test]
fn the_last_year_of_a_skip_is_not_lived_twice() {
    let mut or = oracles(true);
    no_first_cases(&mut or);
    let (mut st, _) = lasting(&or, 44, Lod::Statistical);
    let mut ev = go(&mut st, &or, &[3 * MINUTES_PER_YEAR + 200 * 1440]);
    let back = st.now;
    st.set_site_lod(site_a(), Lod::Active).expect("lod");
    let missed = settle_missed(&mut st, &or);
    let vital = |e: &SimEvent| {
        matches!(
            e,
            SimEvent::Conceived { .. }
                | SimEvent::PersonBorn { .. }
                | SimEvent::Birthday { .. }
                | SimEvent::Wed { .. }
        )
    };
    assert!(
        !missed.iter().any(|(t, e)| *t <= back && vital(e)),
        "{missed:?}"
    );
    ev.extend(missed);
    let rows: Vec<String> = ev
        .iter()
        .filter(|(_, e)| vital(e))
        .map(|r| format!("{r:?}"))
        .collect();
    assert!(!rows.is_empty(), "three years have birthdays");
    let once: std::collections::BTreeSet<&String> = rows.iter().collect();
    assert_eq!(once.len(), rows.len(), "{rows:?}");
}

/// The sampled part of a fold runs in windows of its years: a war of the second year kills nobody in the first.
#[test]
fn sampled_windows_have_the_wars_of_their_years() {
    let mut history = crate::society::PolityTimeline::new();
    for year in 0..=5 {
        let f = facts(PolityId(1), (year == 1).then_some(PolityId(2)));
        history.insert(
            year,
            PolityFacts {
                army: f.population,
                ..f
            },
        );
        history.insert_guard(year, site_a(), 0);
    }
    let mut or = oracles(true);
    no_first_cases(&mut or);
    or.cfg.war_loss_per_day = 1.0;
    or.polity = Some(Arc::new(history));
    let (mut st, ids) = lasting(&or, 44, Lod::Background);
    st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
    for pid in [ids[0], ids[2]] {
        st.people.get_mut(pid).expect("p").core.sex = Some(we_contracts::scales::Sex::Male);
    }
    let s = st.sites.get(site_a()).expect("a");
    let clock = s.clock(st.epoch);
    let first = LocalDay(clock.local(s.daily_done).day.0 + 1);
    let at = clock.day_start(LocalDay(first.0 + 799));
    let (ev, _) = sampled_days(&mut st, &or, site_a(), first, 800, at);
    let fallen: Vec<(i64, PersonId)> = ev
        .iter()
        .filter_map(|(t, e)| match e {
            SimEvent::PersonDied { who, cause, .. } if cause == "war" => Some((t.year(), *who)),
            _ => None,
        })
        .collect();
    assert!(
        !fallen.is_empty() && fallen.iter().all(|(year, _)| *year == 1),
        "{fallen:?}"
    );
    assert_eq!(
        st.sites.get(site_a()).expect("a").daily_done,
        at,
        "the windows reach the end"
    );
    assert!(
        ev.windows(2).all(|w| w[0].0 <= w[1].0),
        "the rows never go back in time"
    );
}

/// The people of a site fall with a cataclysm and come back, and its musters with them.
#[test]
fn the_people_of_a_site_fall_with_a_cataclysm_and_come_back() {
    let or = oracles(false);
    let (mut st, _) = world(44, &or);
    let now = st.now;
    let years = |y: f64| now.saturating_add(Span::minutes((y * MINUTES_PER_YEAR as f64) as i64));
    let start = we_hazards::cataclysm::years_of(&st.epoch, now);
    let s = st.sites.get_mut(site_a()).expect("a");
    (s.population, s.pop_anchor, s.pop_since) = (1000, None, Some(now));
    // Integrated hazard 0.5 behind a roof that keeps out three tenths of it.
    s.losses.insert(
        "test.node".to_string(),
        crate::state::NodeLoss { start, toll: 0.35 },
    );
    let mut people = |t: Instant| {
        assert_eq!(people_at(&st, &or, site_a(), t), {
            grow_population(&mut st, &or, site_a(), t);
            st.sites.get(site_a()).map(|s| s.population)
        });
        st.sites.get(site_a()).expect("a").population
    };
    assert_eq!(people(now), 705, "1000 * e^-0.35");
    let ten = people(years(10.0));
    assert!(
        (868..=870).contains(&ten),
        "1000 * e^-0.15 * e^0.01 = 869: {ten}"
    );
    let whole = people(years(18.0));
    assert!(
        (1017..=1019).contains(&whole),
        "nothing is missing any more: {whole}"
    );
}

#[test]
fn a_muster_counts_the_people_a_cataclysm_left() {
    let sizes = |toll: f64| {
        let mut history = crate::society::PolityTimeline::new();
        for year in 0..=1 {
            history.insert(year, facts(PolityId(1), Some(PolityId(2))));
            history.insert_guard(year, site_a(), 0);
        }
        let mut or = oracles(true);
        or.polity = Some(Arc::new(history));
        let (mut st, _) = lasting(&or, 44, Lod::Background);
        let start = we_hazards::cataclysm::years_of(&st.epoch, st.now);
        let s = st.sites.get_mut(site_a()).expect("a");
        (s.polity, s.population, s.pop_anchor) = (Some(PolityId(1)), 1000, None);
        s.losses.insert(
            "test.node".to_string(),
            crate::state::NodeLoss { start, toll },
        );
        go(&mut st, &or, &[2 * 1440])
            .into_iter()
            .filter_map(|(_, e)| match e {
                SimEvent::Mustered { site, size, .. } if site == site_a() => Some(size),
                _ => None,
            })
            .collect::<Vec<u32>>()
    };
    assert_eq!(sizes(0.0), [40], "400 of 10 000, 1000 of them here");
    assert_eq!(sizes(0.35), [28], "705 are left here: 28.2");
}

/// The split of a far skip does not move a birth, a marriage or a death.
#[test]
fn the_split_of_a_skip_does_not_move_a_birth() {
    let mut or = oracles(true);
    or.cfg.max_catchup_days = 100;
    let whole = 3 * MINUTES_PER_YEAR;
    let run = |step: i64| {
        let (mut st, ids) = world(46, &or);
        // Thirty people more, men and women of the age to marry.
        for i in 0..30 {
            let mut init = crate::state::PersonInit::new(format!("more{i}"), site_a());
            init.age = Some(18.0 + f64::from(i));
            st.add_person(&or, init).expect("person");
        }
        assert!(!ids.is_empty());
        crate::homes::assign(&mut st);
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, Lod::Statistical).expect("lod");
        }
        let mut steps = vec![step; usize::try_from(whole / step).expect("steps")];
        steps.push(whole % step);
        let ev = go(&mut st, &or, &steps);
        let rows: Vec<(Instant, SimEvent)> = ev
            .into_iter()
            .filter(|(_, e)| {
                matches!(
                    e,
                    SimEvent::Conceived { .. }
                        | SimEvent::PersonBorn { .. }
                        | SimEvent::Wed { .. }
                        | SimEvent::CameOfAge { .. }
                        | SimEvent::PersonDied { .. }
                )
            })
            .collect();
        (rows, st.fingerprint().expect("fp"))
    };
    let one = run(whole);
    assert!(
        !one.0.is_empty(),
        "something happens to forty people in three years"
    );
    for step in [200 * 1440, 7 * 1440 + 77] {
        let cut = run(step);
        assert_eq!(one.0, cut.0, "steps of {step} minutes");
        assert_eq!(one.1, cut.1, "steps of {step} minutes");
    }
}

/// A settlement lasts: over the generations of a far skip it neither dies out nor explodes, and its women bear the
/// children of the life table.
#[test]
fn a_settlement_lasts() {
    use we_contracts::{genesis::TechTier, scales::Sex};
    /// The births, the married woman-years and the yearly growth of a village over 80 years, after 20 in which its first
    /// generation pairs up.
    fn village(tech: TechTier, seed: u64) -> (u32, f64, f64) {
        const YEARS: u32 = 80;
        let mut or = oracles(false);
        no_first_cases(&mut or);
        let mut st = WorldState::new(we_core::id::WorldSeed(seed), Instant::at_minute(10_000));
        let mut a = crate::state::SiteState::new(site_a(), 45.0, 10.0, st.now, 1440);
        a.lod = Lod::Statistical;
        a.set_tech(tech);
        st.add_site(a);
        for i in 0..300u32 {
            let mut init = crate::state::PersonInit::new(format!("p{i}"), site_a());
            init.age = Some(f64::from(i * 7 % 60));
            st.add_person(&or, init).expect("person");
        }
        crate::homes::assign(&mut st);
        go(&mut st, &or, &[20 * MINUTES_PER_YEAR]);
        let n0 = st.residents(site_a()).len() as f64;
        let (mut births, mut wives) = (0, 0.0);
        for _ in 0..YEARS {
            let ev = go(&mut st, &or, &[MINUTES_PER_YEAR]);
            births += ev
                .iter()
                .filter(|(_, e)| matches!(e, SimEvent::PersonBorn { .. }))
                .count() as u32;
            let fertile = |p: &Person| {
                p.core.alive
                    && p.core.sex == Some(Sex::Female)
                    && (16.0..45.0).contains(&p.core.age_years(st.now))
            };
            wives += st
                .people
                .iter()
                .filter(|(id, p)| fertile(p) && crate::vital::partner_of(&st, *id).is_some())
                .count() as f64;
        }
        let n1 = st.residents(site_a()).len() as f64;
        (births, wives, we_core::math::ln(n1 / n0) / f64::from(YEARS))
    }
    const SEEDS: u64 = 4;
    for (tech, rate) in [(TechTier::Medieval, 0.242), (TechTier::Modern, 0.120)] {
        let (mut births, mut wives, mut growth) = (0u32, 0.0f64, 0.0f64);
        let runs: Vec<_> = (1..=SEEDS)
            .map(|seed| std::thread::spawn(move || village(tech, seed)))
            .collect();
        for run in runs {
            let (b, w, g) = run.join().expect("a village");
            (births, wives, growth) = (births + b, wives + w, growth + g / SEEDS as f64);
        }
        let per = f64::from(births) / wives;
        println!("{tech:?}: {per} births per married woman and year, {growth} a year");
        assert!(
            (per / rate - 1.0).abs() < 0.15,
            "{tech:?}: {per} births per married woman and year, {rate} in the table"
        );
        assert!(
            (-0.004..=0.006).contains(&growth),
            "{tech:?}: {growth} a year"
        );
    }
}

/// The estate of a head who dies in the skip goes the same way on every path.
#[test]
fn the_same_estate_on_every_path() {
    let run = |max_catchup_days: u32, steps: &[i64]| {
        let mut or = oracles(true);
        no_first_cases(&mut or);
        or.cfg.max_catchup_days = max_catchup_days;
        let (mut st, ids) = lasting(&or, 44, Lod::Background);
        let (head, wife) = (ids[0], ids[1]);
        {
            let core = &mut st.people.get_mut(wife).expect("wife").core;
            (core.sex, core.relation) = (
                Some(we_contracts::scales::Sex::Female),
                Some(crate::state::Relation::Wife),
            );
            st.people.get_mut(head).expect("head").core.sex = Some(we_contracts::scales::Sex::Male);
        }
        // One roof: what makes them one household.
        for x in [head, wife] {
            st.people.get_mut(x).expect("p").ext.home = Some(we_core::id::PlaceId(61));
        }
        st.people.get_mut(head).expect("head").core.dies =
            st.now.saturating_add(Span::minutes(3 * 1440 + 100));
        go(&mut st, &or, steps);
        assert!(!st.people.get(head).expect("head").core.alive);
        let p = st.people.get(wife).expect("wife");
        let fact = crate::estate::death_fact(head).expect("fact");
        let knows = st
            .knowledge
            .belief(ActorId::Person(wife), &fact, st.now)
            .is_some();
        assert!(knows, "she knows of it");
        assert_eq!(
            st.people.get(head).expect("head").econ.wallet.cash.0,
            0,
            "the dead own nothing"
        );
        (
            p.econ.wallet.cash,
            p.core.relation,
            p.core.head,
            p.core.succeeded,
            p.mind.events.clone(),
        )
    };
    let whole = 10 * 1440;
    let daily = run(400, &[whole]);
    assert_eq!(
        daily.1,
        Some(crate::state::Relation::Head),
        "she is the head now"
    );
    assert!(daily.0 .0 > 100_000_000, "she has his money: {:?}", daily.0);
    assert_eq!(run(0, &[whole]), daily, "one fold");
    assert_eq!(
        run(0, &[5 * 1440, 5 * 1440]),
        daily,
        "a fold cut at the fifth day"
    );
}

// ---- food and work off screen

fn kg(st: &WorldState, pid: PersonId) -> f64 {
    st.people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .needs
        .reserves
        .kg
}

fn groceries(st: &WorldState, or: &WorldOracles) -> i64 {
    use we_mind::person::money::{good, goods, unit_price};
    unit_price(
        &good(goods::GROCERIES),
        crate::prices::site_prices(st, or, site_a(), st.now).expect("prices"),
    )
    .expect("a price")
    .0
}

/// Who has nothing goes hungry off screen, day by day as in a fold, and who can pay does not.
#[test]
fn hunger_off_screen_reaches_the_body() {
    let run = |max_catchup_days: u32, trips: i64| {
        let mut or = oracles(true);
        no_first_cases(&mut or);
        or.cfg.max_catchup_days = max_catchup_days;
        let (mut st, ids) = world(44, &or);
        let me = ids[2];
        let cash = trips * 2 * groceries(&st, &or);
        alone(&mut st, me, cash);
        st.set_site_lod(site_a(), Lod::Background).expect("lod");
        let kg0 = kg(&st, me);
        let days = go(&mut st, &or, &[30 * 1440]);
        let meals: u32 = days
            .iter()
            .filter_map(|(_, e)| match e {
                SimEvent::Background { who, meals, .. } if *who == me => Some(*meals),
                _ => None,
            })
            .sum();
        let p = st.people.get(me).expect("p");
        (
            kg0 - kg(&st, me),
            p.core.alive,
            p.econ.wallet.cash.0,
            meals,
            p.body.as_ref().expect("body").needs.reserves.bmr(),
        )
    };
    let (daily, folded) = (run(400, 0), run(0, 0));
    assert!(daily.1 && folded.1, "thirty days are survived");
    assert_eq!(daily.3, 0, "no meal at all");
    assert!(daily.0 >= 28.0 * daily.4 / 7700.0, "lost {} kg", daily.0);
    assert!(
        (daily.0 - folded.0).abs() < 0.1,
        "{} kg day by day, {} in a fold",
        daily.0,
        folded.0
    );
    // Ninety portions are thirty groceries, bought two at a time.
    let fed = run(400, 16);
    assert!(
        fed.0.abs() < 1.0 && fed.3 >= 87,
        "fed: {} kg less after {} meals",
        fed.0,
        fed.3
    );
}

/// A grown body eats three portions a day of 24 hours, and as many more as a longer day asks.
#[test]
fn a_long_day_has_more_meals() {
    let or = oracles(true);
    let (st, ids) = world(44, &or);
    let p = st.people.get(ids[2]).expect("p");
    let b = p.body.as_ref().expect("body");
    for day_min in [1440, 2880, 4320] {
        let need = b
            .needs
            .reserves
            .spend_kcal(day_min as f64, 1.0, b.extra_kcal_day);
        let n = meals_due(p, day_min);
        assert!(
            n >= 3 && f64::from(n) * 700.0 >= need,
            "{day_min}: {n} meals for {need} kcal"
        );
        assert!(
            n == 3 || f64::from(n - 1) * 700.0 < need,
            "{day_min}: {n} meals for {need} kcal"
        );
    }
}

/// A day cut at eight in the evening has no second supper, and no hunger.
#[test]
fn a_day_cut_at_eight_in_the_evening_has_no_second_supper() {
    use we_mind::person::money::{good, goods};
    let mut or = oracles(true);
    no_first_cases(&mut or);
    let (mut st, ids) = world(44, &or);
    let me = ids[2];
    alone(&mut st, me, 500);
    let portions = |st: &WorldState| {
        st.people
            .get(me)
            .expect("p")
            .econ
            .stock
            .count(&good(goods::PORTION))
    };
    st.people
        .get_mut(me)
        .expect("p")
        .econ
        .stock
        .0
        .insert(good(goods::PORTION), 6);
    let clock = st.sites.get(site_a()).expect("a").clock(st.epoch);
    let day = LocalDay(clock.local(st.now).day.0 + 1);
    let midnight = clock.day_start(day);
    // Up to eight in the evening somebody else decides for him and lets him stand.
    st.set_control(
        me,
        ControlKind::External(we_contracts::keys::ControllerId(1)),
    )
    .expect("control");
    let eve = midnight.saturating_add(Span::minutes(20 * 60));
    advance_timed(&mut st, &or, &mut NoExecutor, eve).expect("the day");
    {
        let p = st.people.get_mut(me).expect("p");
        p.ext.off = Default::default();
        (p.ext.onscreen, p.ext.acts_from) = (Some(eve), midnight);
        p.plan.busy_until = eve.minute().0;
        p.ext.last_meal = eve.minute().0 - 60;
        p.ext.off.settle(midnight.minute().0);
    }
    st.people
        .get_mut(me)
        .expect("p")
        .econ
        .stock
        .0
        .insert(good(goods::PORTION), 6);
    let cash = st.people.get(me).expect("p").econ.wallet.cash;
    st.set_control(me, ControlKind::Npc).expect("control");
    st.set_site_lod(site_a(), Lod::Background).expect("lod");
    let next = clock.day_start(LocalDay(day.0 + 1));
    let ev = advance_timed(
        &mut st,
        &or,
        &mut NoExecutor,
        next.saturating_add(Span::minutes(1)),
    )
    .expect("the night");
    assert!(ev.iter().any(|(_, e)| matches!(e, SimEvent::Background { who, worked: false, meals: 0, .. } if *who == me)), "{ev:?}");
    assert_eq!(
        (
            portions(&st),
            st.people.get(me).expect("p").econ.wallet.cash
        ),
        (6, cash),
        "nothing was eaten after supper"
    );
    advance_timed(
        &mut st,
        &or,
        &mut NoExecutor,
        next.saturating_add(Span::minutes(1441)),
    )
    .expect("a day");
    assert_eq!(portions(&st), 3, "the next day has its three meals");
}

/// A prisoner works nothing and eats the bread of the law; the captive of a man eats from that man's purse.
#[test]
fn a_prisoner_works_nothing_and_eats_the_bread_of_the_law() {
    use crate::law::{law_custody, Captive, Captor};
    use we_mind::person::money::{good, goods};
    for by_law in [true, false] {
        let mut or = oracles(true);
        no_first_cases(&mut or);
        let (mut st, ids) = lasting(&or, 44, Lod::Background);
        st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
        // The neighbour lives by himself; the captor is another household.
        let (me, boss) = (ids[2], ids[0]);
        let now = st.now;
        {
            let p = st.people.get_mut(me).expect("p");
            p.econ.wallet.cash = we_core::units::Money(500);
            p.econ.stock = Default::default();
            p.econ.stock.0.insert(good(goods::PORTION), 2);
            (p.econ.dues, p.econ.home) = (Vec::new(), None);
            let job = p.econ.job.as_mut().expect("job");
            job.period_days = 1000;
        }
        let paid_to = |st: &WorldState| {
            st.people
                .get(me)
                .and_then(|p| p.econ.job.as_ref())
                .expect("job")
                .paid_to
                .0
        };
        let before = paid_to(&st);
        let rec = if by_law {
            law_custody(me, now)
        } else {
            Captive {
                captor: Captor::Actor(ActorId::Person(boss)),
                ..law_custody(me, now)
            }
        };
        if !by_law {
            // He is kept in the house of his captor.
            let house = we_core::id::PlaceId(61);
            st.people.get_mut(boss).expect("boss").ext.home = Some(house);
            st.whereabouts
                .relocate(ActorId::Person(me), house, None, now);
        }
        st.society.captives.insert(me, rec);
        let state0 = st.accounts.balance(Party::Polity(PolityId(1))).0;
        let mut ev = go(&mut st, &or, &[10 * 1440]);
        ev.retain(|(_, e)| matches!(e, SimEvent::Background { who, .. } if *who == me));
        assert_eq!(ev.len(), 10, "by law {by_law}");
        assert!(
            ev.iter()
                .all(|(_, e)| matches!(e, SimEvent::Background { worked: false, .. })),
            "by law {by_law}: {ev:?}"
        );
        let p = st.people.get(me).expect("p");
        assert_eq!(
            p.econ.stock.count(&good(goods::PORTION)),
            2,
            "by law {by_law}: his own larder is untouched"
        );
        assert_eq!(p.econ.wallet.cash.0, 500, "by law {by_law}: and his purse");
        assert!(
            (9..=10).contains(&(paid_to(&st) - before)),
            "by law {by_law}: no work, no wage"
        );
        let paid = state0 - st.accounts.balance(Party::Polity(PolityId(1))).0;
        assert_eq!(paid > 0, by_law, "by law {by_law}: the country paid {paid}");
    }
}

/// Want is felt on a watched day as on one off screen.
#[test]
fn want_is_felt_on_a_watched_day() {
    use we_mind::person::money::{Home, Housing};
    for lod in [Lod::Active, Lod::Background] {
        let mut or = oracles(true);
        no_first_cases(&mut or);
        let (mut st, ids) = world(44, &or);
        let me = ids[3];
        alone(&mut st, me, 0);
        let today = st.clock_of(me).local(st.now).day.0;
        st.people.get_mut(me).expect("p").econ.home = Some(Home {
            place: None,
            housing: Housing::Rented,
            rent: we_core::units::Money(300),
            paid_to: LocalDay(today - 5),
            landlord: Party::World,
        });
        st.set_site_lod(site_a(), lod).expect("lod");
        go(&mut st, &or, &[7 * 1440]);
        let felt = |kind: &str| {
            st.people
                .get(me)
                .expect("p")
                .mind
                .events
                .iter()
                .filter(|e| e.kind.as_str() == kind)
                .count()
        };
        assert!(felt("hunger") > 0, "{lod:?}: hunger");
        assert!(felt("rent_missed") > 0, "{lod:?}: the rent");
    }
}

/// A long stretch eats the larder once and buys the rest, two groceries at a time.
#[test]
fn a_long_stretch_eats_the_larder_once() {
    use we_mind::person::money::{good, goods};
    let or = oracles(true);
    let (mut st, ids) = world(44, &or);
    let me = ids[2];
    alone(&mut st, me, 1_000_000);
    st.people
        .get_mut(me)
        .expect("p")
        .econ
        .stock
        .0
        .insert(good(goods::PORTION), 6);
    assert_eq!(meals_due(st.people.get(me).expect("p"), 1440), 3);
    let unit = groceries(&st, &or);
    let clock = st.sites.get(site_a()).expect("a").clock(st.epoch);
    let first = LocalDay(clock.local(st.now).day.0 + 1);
    let to = clock.day_start(LocalDay(first.0 + 359));
    sampled_economy(&mut st, &or, site_a(), first, 360, to, &Default::default());
    let p = st.people.get(me).expect("p");
    // 1080 portions, 6 of them there: 358 groceries, 179 purchases.
    assert_eq!(1_000_000 - p.econ.wallet.cash.0, 179 * 2 * unit);
    assert_eq!(
        (
            p.econ.stock.count(&good(goods::PORTION)),
            p.econ.stock.count(&good(goods::GROCERIES))
        ),
        (0, 0)
    );
    assert_eq!(p.ext.off.short, 0);
}

/// Who runs out of money in a long stretch starves in it; who can pay does not live one day of it in his body.
#[test]
fn a_long_stretch_without_money_starves() {
    let or = oracles(true);
    for (trips, lives) in [(10, false), (100, true)] {
        let (mut st, ids) = world(44, &or);
        let me = ids[2];
        let cash = trips * 2 * groceries(&st, &or);
        alone(&mut st, me, cash);
        st.set_site_lod(site_a(), Lod::Background).expect("lod");
        let clock = st.sites.get(site_a()).expect("a").clock(st.epoch);
        let first = LocalDay(clock.local(st.now).day.0 + 1);
        let at = clock.day_start(LocalDay(first.0 + 199));
        let body0 = st
            .people
            .get(me)
            .and_then(|p| p.body.as_ref())
            .expect("body")
            .now();
        let (ev, _) = sampled_days(&mut st, &or, site_a(), first, 200, at);
        let p = st.people.get(me).expect("p");
        assert_eq!(p.core.alive, lives, "{trips} purchases");
        if lives {
            assert_eq!(p.ext.off.short, 0);
            assert_eq!(
                p.body.as_ref().expect("body").now(),
                body0,
                "no day of the body"
            );
        } else {
            let cause = ev.iter().find_map(|(t, e)| match e {
                SimEvent::PersonDied { who, cause, .. } if *who == me => {
                    Some((*t <= at, cause.clone()))
                }
                _ => None,
            });
            assert_eq!(cause, Some((true, "starvation".to_string())));
        }
    }
}

/// The first cases of an illness fall on the same people and days in a fold as day by day.
#[test]
fn folded_or_daily_the_same_first_cases() {
    let run = |max_catchup_days: u32, steps: &[i64]| {
        let mut or = oracles(true);
        or.cfg.max_catchup_days = max_catchup_days;
        or.cfg.foul_days_per_year = 0.0;
        // No contacts: each case is one of its own.
        or.body
            .illnesses
            .values_mut()
            .for_each(|s| s.virulence = 0.0);
        let (mut st, _) = lasting(&or, 44, Lod::Background);
        go(&mut st, &or, steps)
            .into_iter()
            .filter_map(|(t, e)| match e {
                SimEvent::FellIll { who, illness } if illness == "common_cold" => Some((t, who)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let whole = 300 * 1440;
    let daily = run(400, &[whole]);
    assert!(!daily.is_empty(), "eight people have a cold in 300 days");
    assert_eq!(run(5, &[whole]), daily);
    assert_eq!(run(5, &[100 * 1440 + 77, whole - 100 * 1440 - 77]), daily);
}

/// Who bleeds to death does so at his own minute, not at the midnight that settles the day.
#[test]
fn dead_at_his_own_minute() {
    let mut or = oracles(true);
    no_first_cases(&mut or);
    let (mut st, ids) = lasting(&or, 44, Lod::Background);
    let me = ids[2];
    let clock = st.sites.get(site_a()).expect("a").clock(st.epoch);
    let start = clock.day_start(LocalDay(clock.local(st.now).day.0 + 1));
    advance_timed(&mut st, &or, &mut NoExecutor, start).expect("to midnight");
    let cut = WoundSpec {
        id: None,
        part: Some(we_core::scale::BodyPart::LeftLeg),
        kind: WoundKind::Cut,
        severity: 5,
        bleed_ml_min: 60.0,
        dirty_water: false,
    };
    assert!(wound_body(
        st.people
            .get_mut(me)
            .and_then(|p| p.body.as_mut())
            .expect("body"),
        &cut
    ));
    let ev = go(&mut st, &or, &[1440]);
    let (t, at) = ev
        .iter()
        .find_map(|(t, e)| match e {
            SimEvent::PersonDied { who, at, .. } if *who == me => Some((*t, *at)),
            _ => None,
        })
        .expect("he bleeds to death");
    let p = st.people.get(me).expect("p");
    assert_eq!((t, p.core.dies), (at, at));
    assert!(
        at > start && at < start.saturating_add(Span::minutes(1440)),
        "{at:?}"
    );
}
