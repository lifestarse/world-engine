use super::*;
use crate::action::NoExecutor;
use crate::oracles::{PolityFacts, PolityUnavailable, WeatherOracle, WeatherSample};
use crate::tests::{oracles, site_a, site_b, stormy_world, world, Stormy};
use std::sync::Arc;
use we_contracts::keys::PolityId;

/// The storms of `Stormy` with rain on every third day.
struct Rainy;
impl WeatherOracle for Rainy {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        let wet = at.minute().0.div_euclid(1440) % 3 == 0;
        Stormy.at(lat, lon, at).map(|w| WeatherSample {
            precip_mm_h: if wet { 1.0 } else { 0.0 },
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
        Stormy.hazard_hours(lat, lon, start, hours)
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
    assert!(
        before.iter().all(|d| (first..first + 30).contains(d)),
        "{before:?}: the first missed day is {first}"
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
/// pipeline.
#[test]
fn folded_days_have_the_ties_weather_and_hazards_of_simulated_ones() {
    let run = |max_catchup_days: u32| {
        let (mut st, mut or) = stormy_world(44);
        or.weather = Some(Arc::new(Rainy));
        or.cfg.max_catchup_days = max_catchup_days;
        for site in [site_a(), site_b()] {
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
    let (mut st, ids) = world(44, &or);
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
    let (mut st, ids) = world(44, &or);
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

/// The sampled days pay each wage, pension and rent that falls due in them once, whether or not its day is
/// in the sampled week, and only the food is scaled. The next of each falls due after these days.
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
    let (mut st, ids) = world(44, &or);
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
    history.insert(0, facts(PolityId(1), Some(PolityId(2))));
    history.insert(1, facts(PolityId(3), None));
    let mut or = oracles(true);
    or.cfg.war_loss_per_day = 0.0;
    or.polity = Some(Arc::new(Heir(history)));
    for lod in [Lod::Statistical, Lod::Background] {
        let (mut st, ids) = world(44, &or);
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
