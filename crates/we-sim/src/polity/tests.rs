//! Tests of country facts at a site: laws, owners, wars, musters, ranks, gear, casualties, stances, guards, tasks and gaps.

use super::*;

#[test]
fn enlist_ranks_follow_we_society() {
    use we_society::culture::Rank as R;
    assert_eq!(rank_of(R::Private), Rank::Private);
    assert_eq!(rank_of(R::Ten), Rank::Sergeant);
    assert_eq!(rank_of(R::Hundred), Rank::Captain);
    let (_, lo, hi) = levy_rule(LevyWay::Levy);
    assert!(lo >= 10.0 && hi > lo);
}

/// The site takes the laws of its country from the facts; facts that do not know a law keep the
/// one known before.
#[test]
fn a_refresh_brings_the_laws_of_the_country_to_the_site() {
    use we_society::culture::{LandLaw, LawCode};
    let site = crate::tests::site_a();
    let (mut st, _) = crate::tests::world(11, &WorldOracles::bare());
    st.sites.get_mut(site).expect("site").polity = Some(PolityId(7));
    let at = st.now;
    for (law, land) in [
        (Some(LawCode::Written), Some(LandLaw::Feudal)),
        (None, None),
    ] {
        let mut t = crate::society::PolityTimeline::new();
        t.insert(
            at.year(),
            crate::oracles::PolityFacts {
                polity: PolityId(7),
                population: 10_000,
                army: 0,
                wars: BTreeSet::new(),
                allies: BTreeSet::new(),
                conscription: LevyWay::Levy,
                law,
                land,
                food_months: None,
                state: None,
            },
        );
        t.insert_guard(at.year(), site, 0);
        let mut or = WorldOracles::bare();
        or.polity = Some(std::sync::Arc::new(t));
        refresh(&mut st, &or, site, LocalDay(0), at);
        let s = st.sites.get(site).expect("site");
        assert!(s.polity_now.is_some());
        assert_eq!(
            (s.law_code, s.land_law),
            (Some(LawCode::Written), Some(LandLaw::Feudal))
        );
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn gear_to_things() {
    // w1 3.22.5 tests.
    assert_eq!(
        things_of(&s(&["iron:sword", "armour"])),
        s(&["sword", "mail", "helmet", "shield_round"])
    );
    assert_eq!(things_of(&s(&["iron:bow"])), s(&["bow"]));
    assert_eq!(things_of(&s(&["bronze:whatsit"])), s(&["whatsit"]));
}

#[test]
fn stance_order() {
    let c1 = PolityId(1);
    let c2 = PolityId(2);
    let base = |c: Option<PolityId>| Allegiance {
        polity: c,
        ..Allegiance::default()
    };
    let mut a = base(Some(c1));
    let mut b = base(Some(c2));
    assert_eq!(stance_between(&a, &b), Stance::Stranger);
    assert_eq!(stance_between(&a, &base(None)), Stance::Unknown);
    assert_eq!(stance_between(&a, &base(Some(c1))), Stance::Own);
    a.squad_enemy = Some(c2);
    assert_eq!(stance_between(&a, &b), Stance::Enemy);
    a.squad_enemy = None;
    b.wars.insert(c1);
    assert_eq!(stance_between(&a, &b), Stance::Enemy);
    b.wars.clear();
    a.allies.insert(c2);
    assert_eq!(stance_between(&a, &b), Stance::Own);
    a.unit = Some("2:0".into());
    b.unit = Some("2:0".into());
    b.wars.insert(c1);
    assert_eq!(stance_between(&a, &b), Stance::Own);
}

#[test]
fn muster_is_proportional() {
    assert_eq!(muster_size(1000, 2000, 100_000), 20);
    assert_eq!(muster_size(1000, 2000, 0), 0);
    assert_eq!((UNIT_SIZE, COMPANY), (10, 100));
}

/// Facts of a country at war with the given ones. All its people are its army, so every eligible man serves.
fn facts(polity: PolityId, wars: &[PolityId]) -> crate::oracles::PolityFacts {
    crate::oracles::PolityFacts {
        polity,
        population: 10_000,
        army: 10_000,
        wars: wars.iter().copied().collect(),
        allies: Default::default(),
        conscription: LevyWay::Levy,
        law: None,
        land: None,
        food_months: None,
        state: None,
    }
}

/// Oracles whose country (of site a) is at war or at peace.
fn country(at_war: bool) -> WorldOracles {
    let enemies = [PolityId(2)];
    let mut t = crate::society::PolityTimeline::new();
    t.insert(
        0,
        facts(PolityId(1), if at_war { &enemies[..] } else { &[] }),
    );
    t.insert_guard(0, crate::tests::site_a(), 0);
    let mut or = crate::tests::oracles(true);
    // nobody falls: the test follows the soldiers home
    or.cfg.war_loss_per_day = 0.0;
    or.polity = Some(std::sync::Arc::new(t));
    or
}

/// A world at the local midnight of site a that made soldiers of two of its people.
fn mustered() -> (WorldState, Vec<PersonId>) {
    use crate::tests::{site_a, world};
    let or = country(true);
    let (mut st, ids) = world(44, &or);
    st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
    for pid in [ids[0], ids[2]] {
        st.people.get_mut(pid).expect("p").core.sex = Some(Sex::Male);
    }
    let now = st.now;
    let midnight = st
        .sites
        .get(site_a())
        .expect("a")
        .clock(st.epoch)
        .days_between(now, now + we_core::time::Span::minutes(1440))
        .next()
        .expect("a midnight within a day")
        .1;
    crate::daily::advance(&mut st, &or, &mut crate::action::NoExecutor, midnight)
        .expect("a day in focus");
    let soldiers: Vec<PersonId> = st.society.drafted.keys().copied().collect();
    assert!(
        soldiers.contains(&ids[0]) && soldiers.contains(&ids[2]),
        "{soldiers:?}"
    );
    assert!(soldiers
        .iter()
        .all(|p| st.people.get(*p).is_some_and(|x| x.ext.squad.is_some())));
    (st, soldiers)
}

/// Minutes from the last meal, drink, sleep, wash and talk to the personal clock.
fn needs(st: &WorldState, pid: PersonId) -> [i64; 5] {
    let p = st.people.get(pid).expect("p");
    [
        p.ext.last_meal,
        p.ext.last_drink,
        p.ext.woke,
        p.ext.last_wash,
        p.ext.last_talk,
    ]
    .map(|m| p.plan.busy_until - m)
}

/// The war ends at the next local midnight. Who is discharged there was fed and slept off screen
/// until then, on an Active site and out of focus, so nobody comes home with the hunger of the
/// service.
#[test]
fn a_discharged_soldier_brings_no_hunger_home() {
    use we_core::sched::Lod;
    for lod in [Lod::Active, Lod::Background] {
        let (mut st, soldiers) = mustered();
        st.set_site_lod(crate::tests::site_a(), lod).expect("lod");
        let before: Vec<[i64; 5]> = soldiers.iter().map(|p| needs(&st, *p)).collect();
        let ev = crate::daily::advance_minutes(
            &mut st,
            &country(false),
            &mut crate::action::NoExecutor,
            1440,
        )
        .expect("advance");
        assert!(
            ev.iter().any(|e| matches!(e, SimEvent::WarEnded { .. })),
            "{lod:?}: the war ends"
        );
        assert!(st.society.drafted.is_empty(), "{lod:?}");
        let now = st.now.minute().0;
        for (pid, old) in soldiers.iter().zip(&before) {
            let p = st.people.get(*pid).expect("p");
            assert!(p.core.alive && p.ext.squad.is_none(), "{lod:?}: {pid:?}");
            assert_eq!(
                (p.plan.where_, p.plan.busy_until),
                (WhereLabel::Home, now),
                "{lod:?}: {pid:?}"
            );
            assert_eq!(
                needs(&st, *pid),
                *old,
                "{lod:?}: {pid:?} was fed and slept as a soldier"
            );
            assert!(
                st.agenda
                    .iter()
                    .any(|w| (w.0, w.1, w.2) == (st.now, crate::state::PHASE_WAKE, pid.0)),
                "{lod:?}: {pid:?} wakes at the clock"
            );
        }
    }
}

/// The people a war gives back in a skip do not depend on how the skip is split (w1 6.1). The cut
/// lies inside the last slice before the discharge.
#[test]
fn a_split_skip_discharges_the_same_soldiers() {
    use we_core::sched::Lod;
    let run = |steps: &[i64]| {
        let (mut st, _) = mustered();
        let or = country(false);
        let site = crate::tests::site_a();
        st.set_site_lod(site, Lod::Background).expect("lod");
        for m in steps {
            crate::daily::advance_minutes(&mut st, &or, &mut crate::action::NoExecutor, *m)
                .expect("skip");
        }
        assert!(st.society.drafted.is_empty(), "the war ended in the skip");
        st.set_site_lod(site, Lod::Active).expect("lod");
        crate::daily::advance_minutes(&mut st, &or, &mut crate::action::NoExecutor, 600)
            .expect("back in focus");
        st.fingerprint().expect("fp")
    };
    assert_eq!(run(&[2880]), run(&[1200, 1680]));
}

/// A timeline that also knows who owns the sites in the listed years.
struct Owned {
    timeline: crate::society::PolityTimeline,
    owners: BTreeMap<i64, PolityId>,
}
impl crate::oracles::PolityOracle for Owned {
    fn facts(
        &self,
        polity: PolityId,
        year: i64,
    ) -> Result<crate::oracles::PolityFacts, PolityUnavailable> {
        crate::oracles::PolityOracle::facts(&self.timeline, polity, year)
    }
    fn site_guard(&self, _site: SiteId, _year: i64) -> Result<u64, PolityUnavailable> {
        Ok(0)
    }
    fn site_polity(&self, _site: SiteId, year: i64) -> Result<Option<PolityId>, PolityUnavailable> {
        Ok(self.owners.get(&year).copied())
    }
}

/// Oracles of (year, country, its wars) rows and (year, owner of the sites) rows.
fn history(
    rows: &[(i64, PolityId, &[PolityId])],
    owners: &[(i64, PolityId)],
    war_loss_per_day: f64,
) -> WorldOracles {
    told(
        rows.iter()
            .map(|(year, polity, wars)| (*year, facts(*polity, wars)))
            .collect(),
        owners,
        war_loss_per_day,
    )
}

/// The same with whole facts.
fn told(
    rows: Vec<(i64, PolityFacts)>,
    owners: &[(i64, PolityId)],
    war_loss_per_day: f64,
) -> WorldOracles {
    let mut timeline = crate::society::PolityTimeline::new();
    for (year, f) in rows {
        timeline.insert(year, f);
    }
    let mut or = crate::tests::oracles(false);
    or.cfg.war_loss_per_day = war_loss_per_day;
    or.polity = Some(std::sync::Arc::new(Owned {
        timeline,
        owners: owners.iter().copied().collect(),
    }));
    or
}

/// The test world with site a in country 1 and two men of an age to serve among its people.
fn men() -> (WorldState, [PersonId; 2]) {
    let (mut st, ids) = crate::tests::world(44, &crate::tests::oracles(false));
    st.sites.get_mut(crate::tests::site_a()).expect("a").polity = Some(PolityId(1));
    for pid in [ids[0], ids[2]] {
        let core = &mut st.people.get_mut(pid).expect("p").core;
        core.sex = Some(Sex::Male);
        core.dies = Instant::at_minute(50 * we_core::time::MINUTES_PER_YEAR);
    }
    (st, [ids[0], ids[2]])
}

/// The local midnight in the first weeks of a timeline year at which the tests run the yearly step.
fn step_of(st: &WorldState, year: i64) -> (LocalDay, Instant) {
    let clock = st
        .sites
        .get(crate::tests::site_a())
        .expect("a")
        .clock(st.epoch);
    let day = clock
        .local(Instant::at_minute(
            year * we_core::time::MINUTES_PER_YEAR + 20_000,
        ))
        .day;
    let at = clock.day_start(day);
    assert_eq!(at.year(), year);
    (day, at)
}

/// The yearly step of site a in the given year.
fn year_step(st: &mut WorldState, or: &WorldOracles, year: i64) -> Vec<SimEvent> {
    let (day, at) = step_of(st, year);
    refresh_year(
        st,
        or,
        crate::tests::site_a(),
        LocalDay(day.0 - 364),
        day,
        at,
    )
    .into_iter()
    .map(|(_, e)| e)
    .collect()
}

/// Declarations (true) and ends (false) of wars, in the order of the events.
fn wars(ev: &[SimEvent]) -> Vec<(bool, PolityId)> {
    ev.iter()
        .filter_map(|e| match e {
            SimEvent::WarDeclared { enemy, .. } => Some((true, *enemy)),
            SimEvent::WarEnded { enemy, .. } => Some((false, *enemy)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_war_of_some_years_is_declared_once_and_ended_once() {
    let (home, enemy) = (PolityId(1), PolityId(2));
    let or = history(
        &[
            (0, home, &[]),
            (1, home, &[enemy]),
            (2, home, &[enemy]),
            (3, home, &[]),
        ],
        &[],
        0.0,
    );
    let (mut st, men) = men();
    let mut seen = Vec::new();
    for year in 0..4 {
        let ev = year_step(&mut st, &or, year);
        seen.push(wars(&ev));
        let serves = year == 1 || year == 2;
        assert!(
            men.iter()
                .all(|p| st.society.drafted.contains_key(p) == serves),
            "year {year}"
        );
        assert_eq!(
            st.sites
                .get(crate::tests::site_a())
                .expect("a")
                .polity_now
                .as_ref()
                .map(|n| n.year),
            Some(year)
        );
    }
    assert_eq!(
        seen,
        [vec![], vec![(true, enemy)], vec![], vec![(false, enemy)]]
    );
    assert!(st.society.drafted.is_empty());
}

/// Country 1 dies in its war with country 2. Whoever takes the site, the soldiers of that war are
/// released: under the old enemy, and under a third country with a war of its own against it.
#[test]
fn a_site_whose_country_ended_follows_the_new_owner() {
    let (dead, enemy, heir) = (PolityId(1), PolityId(2), PolityId(3));
    let site = crate::tests::site_a();
    for (owner, its_wars) in [(enemy, vec![]), (heir, vec![]), (heir, vec![enemy])] {
        let case = format!("{owner:?} at war with {its_wars:?}");
        let or = history(
            &[(1, dead, &[enemy]), (2, owner, &its_wars)],
            &[(1, dead), (2, owner)],
            0.0,
        );
        let (mut st, men) = men();
        assert_eq!(wars(&year_step(&mut st, &or, 1)), [(true, enemy)], "{case}");
        let at = step_of(&st, 1).1;
        enlist(&mut st, &or, site, at);
        assert!(
            men.iter()
                .all(|p| st.people.get(*p).expect("p").ext.squad.is_some()),
            "{case}"
        );
        let issued = issued(&st);

        let ev = year_step(&mut st, &or, 2);
        let mut want = vec![(false, enemy)];
        want.extend(its_wars.iter().map(|e| (true, *e)));
        assert_eq!(wars(&ev), want, "{case}");
        assert!(
            !ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })),
            "{case}: {ev:?}"
        );
        let day = step_of(&st, 2).0;
        let s = st.sites.get(site).expect("a");
        assert_eq!(s.polity, Some(owner), "{case}");
        let now = s.polity_now.as_ref().expect("facts");
        assert_eq!((now.year, now.polity), (2, owner), "{case}");
        assert_eq!(
            now.since,
            its_wars
                .iter()
                .map(|e| (*e, day))
                .collect::<BTreeMap<_, _>>(),
            "{case}: a new war has a new date"
        );
        for pid in men {
            let p = st.people.get(pid).expect("p");
            // The step enlists who is drafted in it.
            let serves = !its_wars.is_empty();
            assert_eq!(
                (p.ext.squad.is_some(), p.plan.where_),
                (
                    serves,
                    if serves {
                        WhereLabel::Squad
                    } else {
                        WhereLabel::Home
                    }
                ),
                "{case}: {pid:?}"
            );
            let want = its_wars.first().map(|e| Drafted {
                day,
                enemy: *e,
                country: owner,
                site,
            });
            assert_eq!(
                st.society.drafted.get(&pid).copied(),
                want,
                "{case}: {pid:?}"
            );
        }
        // The kit goes back to the country that gave it.
        assert_eq!(store(&st, Party::Polity(dead)), issued, "{case}");
    }
}

/// The same on simulated days: the first refresh in the new year reads its owner, without a yearly step.
#[test]
fn the_first_refresh_of_a_year_follows_the_owner() {
    use we_core::sched::Lod;
    let (dead, enemy, heir) = (PolityId(1), PolityId(2), PolityId(3));
    let site = crate::tests::site_a();
    let or = history(
        &[(1, dead, &[enemy]), (2, heir, &[])],
        &[(1, dead), (2, heir)],
        0.0,
    );
    let (mut st, men) = men();
    st.set_site_lod(site, Lod::Active).expect("lod");
    let clock = st.sites.get(site).expect("a").clock(st.epoch);
    let new_year = Instant::at_minute(2 * we_core::time::MINUTES_PER_YEAR);
    let last = clock
        .local(new_year.saturating_add(we_core::time::Span::ms(-1)))
        .day;
    let step = |st: &mut WorldState, k: i64, year: i64| {
        let day = LocalDay(last.0 + k);
        let at = clock.day_start(day);
        assert_eq!(at.year(), year);
        let ev = refresh(st, &or, site, day, at);
        assert!(
            !ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })),
            "{ev:?}"
        );
        enlist(st, &or, site, at);
        wars(&ev)
    };
    assert_eq!(step(&mut st, 0, 1), [(true, enemy)]);
    assert!(men
        .iter()
        .all(|p| st.people.get(*p).expect("p").ext.squad.is_some()));

    assert_eq!(step(&mut st, 1, 2), [(false, enemy)]);
    let s = st.sites.get(site).expect("a");
    assert_eq!(s.polity, Some(heir));
    assert_eq!(
        s.polity_now.as_ref().map(|n| (n.year, n.polity)),
        Some((2, heir))
    );
    assert!(st.society.drafted.is_empty(), "the soldiers are released");
    for pid in men {
        let p = st.people.get(pid).expect("p");
        assert!(
            p.ext.squad.is_none() && p.plan.where_ == WhereLabel::Home,
            "{pid:?} left the old army"
        );
    }
    assert!(
        step(&mut st, 2, 2).is_empty(),
        "nothing new on the next day"
    );
}

/// An oracle that knows no owners leaves the site where it is, and the dead country is a gap.
#[test]
fn a_site_of_unknown_owner_keeps_its_polity() {
    let (home, enemy) = (PolityId(1), PolityId(2));
    let or = history(&[(1, home, &[enemy])], &[], 0.0);
    let (mut st, _) = men();
    year_step(&mut st, &or, 1);
    let ev = year_step(&mut st, &or, 2);
    assert!(
        matches!(&ev[..], [SimEvent::Gap { code }] if code.starts_with("sim.polity.unavailable")),
        "{ev:?}"
    );
    assert_eq!(
        st.sites.get(crate::tests::site_a()).expect("a").polity,
        Some(home)
    );
}

/// The codes of the gaps among the events.
fn gaps(ev: &[SimEvent]) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match e {
            SimEvent::Gap { code } => Some(code.clone()),
            _ => None,
        })
        .collect()
}

/// far-skip-rollup#15: however many years a skip has without facts, the log says from which year on, why,
/// and until when; a second loss is told like the first.
#[test]
fn years_without_facts_are_one_range_with_their_reason() {
    let (home, site) = (PolityId(1), crate::tests::site_a());
    let or = history(&[(1, home, &[]), (5, home, &[]), (7, home, &[])], &[], 0.0);
    let (mut st, _) = men();
    let seen: Vec<Vec<String>> = (1..8).map(|y| gaps(&year_step(&mut st, &or, y))).collect();
    let lost = |y: i64| {
        vec![format!(
            "sim.polity.unavailable:{home:?} from {y}: nothing is recorded for the year"
        )]
    };
    let found = |from: i64, to: i64| {
        vec![format!(
            "sim.polity.years_unavailable:{site:?}:{home:?}:{from}..{to}"
        )]
    };
    assert_eq!(
        seen,
        [
            vec![],
            lost(2),
            vec![],
            vec![],
            found(2, 5),
            lost(6),
            found(6, 7)
        ]
    );
    assert_eq!(st.sites.get(site).expect("a").polity_lost, None);
}

/// An oracle whose society refuses every question.
struct Refused(we_contracts::polity::SocietyFault);
impl crate::oracles::PolityOracle for Refused {
    fn facts(
        &self,
        _polity: PolityId,
        _year: i64,
    ) -> Result<crate::oracles::PolityFacts, PolityUnavailable> {
        Err(self.0.clone().into())
    }
    fn site_guard(&self, _site: SiteId, _year: i64) -> Result<u64, PolityUnavailable> {
        Err(self.0.clone().into())
    }
    fn site_polity(
        &self,
        _site: SiteId,
        _year: i64,
    ) -> Result<Option<PolityId>, PolityUnavailable> {
        Err(self.0.clone().into())
    }
}

/// society-port-planet#2, #16: the gaps name the fault of the society, on the first day only.
#[test]
fn a_fault_of_the_society_is_named_in_the_gap() {
    let site = crate::tests::site_a();
    let fault =
        we_contracts::polity::SocietyFault::HistoryUnavailable("no chronicle for the epoch".into());
    let mut or = crate::tests::oracles(false);
    or.polity = Some(std::sync::Arc::new(Refused(fault.clone())));
    let (mut st, _) = men();
    let (day, at) = step_of(&st, 1);
    let want = [
        format!("sim.polity.owner_unavailable:{site:?}: {fault}"),
        format!("sim.polity.unavailable:{:?} from 1: {fault}", PolityId(1)),
    ];
    assert_eq!(gaps(&refresh(&mut st, &or, site, day, at)), want);
    assert!(
        refresh(&mut st, &or, site, LocalDay(day.0 + 1), at).is_empty(),
        "the next day adds nothing"
    );
    // A world without an oracle says so.
    or.polity = None;
    let ev = gaps(&refresh(&mut st, &or, site, day, at));
    assert_eq!(
        ev.last().map(String::as_str),
        Some(
            format!(
                "sim.polity.unavailable:{:?} from 1: the world has no polity oracle",
                PolityId(1)
            )
            .as_str()
        )
    );
}

/// society-port-planet#24: the guard of the settlement decides what follows an offence, not the army of
/// its country: a village without one spreads a rumour, a town with one detains the offender.
#[test]
fn an_offence_meets_the_guard_of_its_settlement() {
    use crate::law::{LawStepKind, RawCase};
    let site = crate::tests::site_a();
    for (guard, detains) in [(0, false), (6, true)] {
        let (mut st, ids) = crate::tests::world(44, &crate::tests::oracles(false));
        st.sites.get_mut(site).expect("a").polity = Some(PolityId(1));
        let (day, at) = step_of(&st, 1);
        let mut t = crate::society::PolityTimeline::new();
        t.insert(
            1,
            crate::oracles::PolityFacts {
                army: 100_000,
                ..facts(PolityId(1), &[])
            },
        );
        t.insert_guard(1, site, guard);
        let mut or = crate::tests::oracles(false);
        or.polity = Some(std::sync::Arc::new(t));
        assert!(gaps(&refresh(&mut st, &or, site, day, at)).is_empty());
        assert_eq!(
            st.sites
                .get(site)
                .expect("a")
                .polity_now
                .as_ref()
                .map(|n| u64::from(n.guard)),
            Some(guard)
        );
        let raw = RawCase {
            witnesses: vec![ids[3]],
            ..RawCase::new(
                at,
                we_contracts::effect::OffenceKind::Stole,
                ids[0],
                Some(ids[2]),
                site,
            )
        };
        crate::law::record_offence(&mut st, raw).expect("an offence");
        crate::law::take_new(&mut st);
        let kinds: Vec<LawStepKind> = st.society.cases[0].steps.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds.contains(&LawStepKind::Guard),
            detains,
            "{guard} guards: {kinds:?}"
        );
        assert_eq!(
            kinds == [LawStepKind::Rumor],
            !detains,
            "{guard} guards: {kinds:?}"
        );
    }
}

/// A settlement whose guards are unknown is a gap and keeps those it last had.
#[test]
fn unknown_guards_are_a_gap() {
    let site = crate::tests::site_a();
    let mut t = crate::society::PolityTimeline::new();
    for year in [1, 2] {
        t.insert(year, facts(PolityId(1), &[]));
    }
    t.insert_guard(1, site, 9);
    let mut or = crate::tests::oracles(false);
    or.polity = Some(std::sync::Arc::new(t));
    let (mut st, _) = men();
    for (year, want) in [
        (1, vec![]),
        (
            2,
            vec![format!(
                "sim.polity.guard_unavailable:{site:?}: nothing is recorded for the year"
            )],
        ),
    ] {
        assert_eq!(gaps(&year_step(&mut st, &or, year)), want);
        assert_eq!(
            st.sites
                .get(site)
                .expect("a")
                .polity_now
                .as_ref()
                .map(|n| (n.year, n.guard)),
            Some((year, 9))
        );
    }
}

#[test]
fn the_loss_of_many_days_is_the_loss_of_each() {
    let mut left = 1.0;
    for _ in 0..365 {
        left *= 1.0 - 0.0005;
    }
    assert!((loss_over(0.0005, 365.0) - (1.0 - left)).abs() < 1e-12);
    assert_eq!(loss_over(0.0005, 1.0), 0.0005);
    assert_eq!(
        [
            loss_over(1.0, 0.0),
            loss_over(1.0, 9.0),
            loss_over(2.0, 9.0),
            loss_over(0.0, 9.0),
            loss_over(f64::NAN, 9.0)
        ],
        [0.0, 1.0, 1.0, 0.0, 0.0]
    );
}

/// Gives site a a local day of that many minutes.
fn set_day(st: &mut WorldState, day_min: u32) {
    let s = st.sites.get_mut(crate::tests::site_a()).expect("a");
    s.local_day = crate::time::SiteDay::unit(day_min, s.lon);
}

/// A war takes its share of the time, not of the sunrises: ten days of 36 h are fifteen of 24 h.
#[test]
fn the_loss_of_a_day_goes_by_the_length_of_the_local_day() {
    let site = crate::tests::site_a();
    let (mut st, _) = men();
    assert_eq!(std_days(&st, site, 365), 365.0);
    set_day(&mut st, 2160);
    assert_eq!(std_days(&st, site, 10), 15.0);
    assert!(
        (loss_over(0.0005, std_days(&st, site, 1)) - (1.0 - 0.9995f64.powf(1.5))).abs() < 1e-12
    );
    set_day(&mut st, 720);
    assert!(loss_over(0.0005, std_days(&st, site, 1)) < 0.0005);
}

/// Soldiers fall in the year of their muster already, inside the days of the step, and nobody else does.
#[test]
fn the_yearly_step_takes_the_casualties_of_its_days() {
    let or = history(&[(1, PolityId(1), &[PolityId(2)])], &[], 1.0);
    let site = crate::tests::site_a();
    let (day, at) = step_of(&men().0, 1);
    for (days, fall) in [(0i64, false), (365, true)] {
        let (mut st, men) = men();
        let from = st
            .sites
            .get(site)
            .expect("a")
            .clock(st.epoch)
            .day_start(LocalDay(day.0 - days));
        let ev = refresh_year(&mut st, &or, site, LocalDay(day.0 + 1 - days), day, at);
        assert!(
            ev.windows(2).all(|w| w[0].0 <= w[1].0),
            "the rows are in the order of time"
        );
        let mut dead: Vec<PersonId> = Vec::new();
        for (t, e) in &ev {
            if let SimEvent::PersonDied {
                who,
                at: died,
                cause,
            } = e
            {
                assert!(
                    cause == "war" && t == died && from < *died && *died <= at,
                    "{who:?}: {cause} {died:?}"
                );
                let p = st.people.get(*who).expect("p");
                assert_eq!(
                    (p.core.alive, p.core.dies, p.plan.busy_until),
                    (false, *died, died.minute().0),
                    "{who:?}"
                );
                dead.push(*who);
            }
        }
        dead.sort();
        let drafted: Vec<PersonId> = {
            let set: BTreeSet<PersonId> = ev
                .iter()
                .filter_map(|(_, e)| {
                    if let SimEvent::Drafted { who, .. } = e {
                        Some(*who)
                    } else {
                        None
                    }
                })
                .collect();
            set.into_iter().collect()
        };
        assert!(men.iter().all(|p| drafted.contains(p)));
        assert_eq!(
            st.society.drafted.is_empty(),
            fall,
            "the dead leave the army"
        );
        assert_eq!(dead, if fall { drafted } else { Vec::new() }, "{days} days");
    }
}

/// Two stretches of one year are two draws.
#[test]
fn two_stretches_of_a_year_have_their_own_losses() {
    // A loss of 1 - 0.5^(1/180) a day is one of a half in 180 days.
    let or = history(
        &[(1, PolityId(1), &[PolityId(2)])],
        &[],
        1.0 - 0.5f64.powf(1.0 / 180.0),
    );
    let site = crate::tests::site_a();
    let (mut st, _) = men();
    let (day, at) = step_of(&st, 1);
    refresh(&mut st, &or, site, day, at);
    let mut differ = 0;
    for seed in 0..64 {
        st.seed = we_core::id::WorldSeed(seed);
        let dead = |first: i64| {
            casualties_of_span(&st, &or, site, LocalDay(first), 180)
                .into_iter()
                .map(|(p, _, _)| p)
                .collect::<Vec<_>>()
        };
        differ += usize::from(dead(day.0) != dead(day.0 + 180));
        assert_eq!(dead(day.0), dead(day.0), "a pure function");
    }
    assert!(differ > 0);
}

#[test]
fn a_fall_has_the_day_of_its_roll() {
    let (from, to) = (Instant::at_minute(0), Instant::at_minute(400 * 1440));
    // Half of the men are gone after ln 2 / -ln(1 - p) days.
    assert_eq!(fall_instant(0.5, 0.5, from, to), Instant::at_minute(1440));
    assert_eq!(fall_instant(0.75, 0.5, from, to), Instant::at_minute(2880));
    assert_eq!(fall_instant(0.3, 1.0, from, to), Instant::at_minute(1));
    assert_eq!(fall_instant(0.999_999, 0.0005, from, to), to);
}

#[test]
fn equal_states_have_equal_years() {
    let (home, enemy) = (PolityId(1), PolityId(2));
    let or = history(
        &[(1, home, &[enemy]), (2, home, &[enemy]), (3, enemy, &[])],
        &[(3, enemy)],
        0.002,
    );
    let run = || {
        let (mut st, _) = men();
        let ev: Vec<SimEvent> = (1..4).flat_map(|y| year_step(&mut st, &or, y)).collect();
        (ev, st.fingerprint().expect("fp"))
    };
    assert_eq!(run(), run());
}

#[test]
fn tasks() {
    assert_eq!(
        common_task(&[Some("war:2".into()), None, Some("war:2".into())]),
        Some("war:2".to_string())
    );
    assert_eq!(
        common_task(&[Some("war:2".into()), Some("war:3".into())]),
        None
    );
}

/// All that the soldiers hold of their countries.
fn issued(st: &WorldState) -> BTreeMap<GoodId, u32> {
    let mut out = BTreeMap::new();
    for (_, p) in st.people.iter() {
        for (g, n) in p.ext.issued.iter().flat_map(|k| &k.goods) {
            *out.entry(g.clone()).or_insert(0) += n;
        }
    }
    out
}

/// The goods in the store of a party.
fn store(st: &WorldState, of: Party) -> BTreeMap<GoodId, u32> {
    st.accounts
        .goods
        .get(&of)
        .map(|s| s.0.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .collect()
}

fn good(name: &str) -> GoodId {
    GoodId::new(name).expect("good")
}

/// A man of 30 of site a, who lives long.
fn add_man(st: &mut WorldState, or: &WorldOracles, key: &str) -> PersonId {
    let mut init = crate::state::PersonInit::new(key, crate::tests::site_a());
    (init.age, init.sex) = (Some(30.0), Some(Sex::Male));
    let pid = st.add_person(or, init).expect("a man").0;
    st.people.get_mut(pid).expect("p").core.dies =
        Instant::at_minute(50 * we_core::time::MINUTES_PER_YEAR);
    pid
}

#[test]
fn the_draft_takes_the_share_of_the_settlement() {
    let rule = levy_rule_of(LevyWay::Levy);
    let size = muster_size(100, 300, 10_000);
    assert_eq!(size, 3);
    let p = draft_share(&rule, size, 300);
    assert!((p - 0.040083).abs() < 1e-6, "{p}");
    assert_eq!(
        [
            draft_share(&rule, 0, 300),
            draft_share(&rule, 3, 0),
            draft_share(&rule, 300, 300)
        ],
        [0.0, 0.0, 1.0]
    );
    let number =
        |year: i64, n: u64| draft_number(we_core::id::WorldSeed(5), PolityId(1), year, PersonId(n));
    let taken = (0..10_000).filter(|n| number(1, *n) < p).count();
    assert!((340..=460).contains(&taken), "{taken}");
    assert_eq!(number(1, 7), number(1, 7));
    assert_ne!(number(1, 7), number(2, 7));
}

#[test]
fn who_comes_of_age_or_is_met_later_serves_too() {
    let (home, enemy) = (PolityId(1), PolityId(2));
    let wars: &[PolityId] = &[enemy];
    let or = history(
        &[
            (1, home, wars),
            (2, home, wars),
            (3, home, wars),
            (4, home, wars),
        ],
        &[],
        0.0,
    );
    let (mut st, men) = men();
    let boy = crate::tests::world(44, &or).1[4];
    let first = step_of(&st, 1).1;
    {
        let core = &mut st.people.get_mut(boy).expect("boy").core;
        core.sex = Some(Sex::Male);
        core.born = Instant::at_minute(
            first.minute().0 - (14.5 * we_core::time::MINUTES_PER_YEAR as f64) as i64,
        );
        core.dies = Instant::at_minute(50 * we_core::time::MINUTES_PER_YEAR);
    }
    let mut mustered = 0;
    let mut step = |st: &mut WorldState, year: i64| {
        mustered += year_step(st, &or, year)
            .iter()
            .filter(|e| matches!(e, SimEvent::Mustered { .. }))
            .count()
    };
    let squads = |st: &WorldState| {
        men.map(|p| {
            st.people
                .get(p)
                .expect("p")
                .ext
                .squad
                .clone()
                .map(|m| (m.unit, m.rank))
        })
    };
    step(&mut st, 1);
    let old = squads(&st);
    assert!(old.iter().all(Option::is_some) && !st.society.drafted.contains_key(&boy));
    let late = add_man(&mut st, &or, "late");
    step(&mut st, 2);
    assert!(
        st.people.get(late).expect("p").ext.squad.is_some()
            && !st.society.drafted.contains_key(&boy)
    );
    step(&mut st, 3);
    assert!(
        st.people.get(boy).expect("boy").ext.squad.is_some(),
        "he is 16.5 now"
    );
    assert_eq!(squads(&st), old);
    assert_eq!(mustered, 1);
}

#[test]
fn the_day_of_observation_does_not_decide() {
    let half = |year: i64, wars: &[PolityId]| {
        (
            year,
            PolityFacts {
                army: 1250,
                ..facts(PolityId(1), wars)
            },
        )
    };
    let or = told(
        vec![half(1, &[PolityId(2)]), half(2, &[PolityId(2)])],
        &[],
        0.0,
    );
    assert!(
        (draft_share(
            &levy_rule_of(LevyWay::Levy),
            muster_size(1250, 900, 10_000),
            900
        ) - 0.498_813)
            .abs()
            < 1e-5
    );
    let serve = |before: bool| {
        let (mut st, _) = men();
        let add = |st: &mut WorldState| {
            (0..40)
                .map(|i| add_man(st, &or, &format!("m{i}")))
                .collect::<Vec<_>>()
        };
        let early = before.then(|| add(&mut st));
        year_step(&mut st, &or, 1);
        let ids = early.unwrap_or_else(|| add(&mut st));
        year_step(&mut st, &or, 2);
        ids.into_iter()
            .filter(|p| st.society.drafted.contains_key(p))
            .collect::<Vec<_>>()
    };
    let some = serve(true);
    assert!(!some.is_empty() && some.len() < 40, "{}", some.len());
    assert_eq!(some, serve(false));
}

#[test]
fn a_second_war_keeps_the_soldiers_and_gives_no_second_kit() {
    let (home, a, b) = (PolityId(1), PolityId(2), PolityId(3));
    let or = history(
        &[
            (1, home, &[a, b]),
            (2, home, &[b]),
            (3, home, &[]),
            (4, home, &[a]),
        ],
        &[],
        0.0,
    );
    let (mut st, men) = men();
    let stocks = |st: &WorldState| {
        men.map(|p| {
            (
                st.people.get(p).expect("p").econ.stock.clone(),
                crate::gear::gear_kg(st, p),
            )
        })
    };
    let service = |st: &WorldState| {
        men.map(|p| {
            st.people
                .get(p)
                .expect("p")
                .ext
                .squad
                .as_ref()
                .map(|m| (m.enemy, m.unit.clone()))
        })
    };
    let civil = stocks(&st);
    year_step(&mut st, &or, 1);
    let (armed, goods, made) = (stocks(&st), issued(&st), st.accounts.world_goods.clone());
    assert!(!goods.is_empty());
    assert_eq!(service(&st), [(); 2].map(|_| Some((a, "2:0".to_string()))));
    let serving: Vec<PersonId> = st.society.drafted.keys().copied().collect();

    let ev = year_step(&mut st, &or, 2);
    assert_eq!(wars(&ev), [(false, a)]);
    assert_eq!(service(&st), [(); 2].map(|_| Some((b, "3:0".to_string()))));
    assert_eq!(
        st.society.drafted.keys().copied().collect::<Vec<_>>(),
        serving
    );
    assert_eq!(
        (stocks(&st), issued(&st)),
        (armed.clone(), goods.clone()),
        "no second kit"
    );

    year_step(&mut st, &or, 3);
    assert!(st.society.drafted.is_empty() && service(&st).iter().all(Option::is_none));
    assert_eq!(stocks(&st), civil);
    assert_eq!(store(&st, Party::Polity(home)), goods);

    year_step(&mut st, &or, 4);
    assert_eq!((stocks(&st), issued(&st)), (armed, goods), "one kit again");
    assert_eq!(
        st.accounts.world_goods, made,
        "out of the store of the country"
    );
}

#[test]
fn a_thing_he_owns_is_not_issued() {
    let or = crate::tests::oracles(false);
    let (mut st, [man, _]) = men();
    let at = st.now;
    st.people
        .get_mut(man)
        .expect("p")
        .econ
        .stock
        .0
        .insert(good("spear"), 1);
    crate::gear::materialize_items(&mut st, man);
    let before = st.people.get(man).expect("p").econ.stock.clone();
    issue_kit(
        &mut st,
        &or,
        man,
        Party::Polity(PolityId(1)),
        &things_of(&s(&["iron:spear"])),
        at,
    );
    let kit = st
        .people
        .get(man)
        .expect("p")
        .ext
        .issued
        .clone()
        .expect("a kit");
    assert_eq!(
        kit,
        IssuedKit {
            owner: Party::Polity(PolityId(1)),
            goods: [(good("shield_round"), 1)].into()
        }
    );
    // Asked twice he gets nothing more.
    assert!(issue_kit(
        &mut st,
        &or,
        man,
        Party::Polity(PolityId(1)),
        &things_of(&s(&["iron:sword"])),
        at
    )
    .is_empty());
    return_kit(&mut st, &or, man, at);
    let p = st.people.get(man).expect("p");
    assert_eq!((p.econ.stock.clone(), p.ext.issued.clone()), (before, None));
}

#[test]
fn a_boar_spear_is_a_spear() {
    use we_contracts::items::ItemAt;
    assert_eq!(
        things_of(&s(&["iron:boar_spear"])),
        s(&["spear", "shield_round"])
    );
    let or = crate::tests::oracles(false);
    let (mut st, [man, _]) = men();
    let at = st.now;
    let bare = crate::gear::gear_kg(&st, man);
    let ev = issue_kit(
        &mut st,
        &or,
        man,
        Party::World,
        &things_of(&s(&["iron:boar_spear"])),
        at,
    );
    assert!(gaps(&ev).is_empty(), "{ev:?}");
    for thing in ["spear", "shield_round"] {
        let n = st.items.iter().filter(|i| i.spec.as_str() == thing && matches!(&i.at, ItemAt::Person { holder, .. } if *holder == ActorId::Person(man))).count();
        assert_eq!(n, 1, "{thing}");
    }
    assert!((crate::gear::gear_kg(&st, man) - bare - 6.5).abs() < 1e-9);
}

#[test]
fn a_prisoner_is_no_soldier() {
    use crate::law::{accept, arrest, surrender, Captor};
    let or = history(
        &[
            (1, PolityId(1), &[PolityId(2)]),
            (2, PolityId(1), &[PolityId(2)]),
        ],
        &[],
        1.0,
    );
    let (mut st, [prisoner, soldier]) = men();
    let site = crate::tests::site_a();
    let (day, at) = step_of(&st, 1);
    let taken = accept(Captor::Law, surrender(prisoner, Captor::Law, at), at).expect("held");
    st.society.captives.insert(prisoner, taken);
    refresh(&mut st, &or, site, day, at);
    enlist(&mut st, &or, site, at);
    let p = st.people.get(prisoner).expect("p");
    assert!(
        !st.society.drafted.contains_key(&prisoner)
            && p.ext.squad.is_none()
            && p.ext.issued.is_none()
    );
    let fallen: Vec<PersonId> = casualties(&st, &or, site, day)
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    assert!(
        fallen.contains(&soldier) && !fallen.contains(&prisoner),
        "{fallen:?}"
    );
    // Free again he is asked like everybody else.
    st.society.captives.remove(&prisoner);
    refresh(&mut st, &or, site, LocalDay(day.0 + 1), at);
    assert!(st.society.drafted.contains_key(&prisoner));
    // The guard takes a soldier out of the army at once.
    let given = st
        .people
        .get(soldier)
        .expect("p")
        .ext
        .issued
        .clone()
        .expect("a kit")
        .goods;
    arrest(&mut st, &or, soldier, at);
    let p = st.people.get(soldier).expect("p");
    assert!(
        in_custody(&st, soldier)
            && p.ext.squad.is_none()
            && p.ext.issued.is_none()
            && !st.society.drafted.contains_key(&soldier)
    );
    assert_eq!(
        store(&st, Party::Polity(PolityId(1))),
        given.into_iter().filter(|(_, n)| *n > 0).collect()
    );
    assert!(!casualties(&st, &or, site, day)
        .iter()
        .any(|(p, _)| *p == soldier));
}

#[test]
fn the_kit_is_in_the_hands_on_the_day_of_the_muster() {
    let (st, soldiers) = mustered();
    for pid in soldiers {
        let p = st.people.get(pid).expect("p");
        let kit = p.ext.issued.as_ref().expect("a kit");
        assert!(
            p.ext.squad.as_ref().is_some_and(|m| m.kit) && kit.owner == Party::Polity(PolityId(1)),
            "{pid:?}"
        );
        for (g, n) in &kit.goods {
            let Some(row) = crate::gear::spec(g.as_str()) else {
                continue;
            };
            let has = st
                .items
                .on(ActorId::Person(pid))
                .into_iter()
                .filter(|i| crate::gear::spec(i.spec.as_str()).is_some_and(|x| x.key == row.key))
                .count();
            assert!(has >= *n as usize, "{pid:?}: {g}");
        }
        assert!(crate::gear::gear_kg(&st, pid) > 0.0, "{pid:?}");
    }
}

#[test]
fn a_soldier_held_by_a_scene_is_discharged_after_it() {
    let home = PolityId(1);
    let or = history(&[(1, home, &[PolityId(2)]), (2, home, &[])], &[], 0.0);
    let (mut st, [held, free]) = men();
    let site = crate::tests::site_a();
    year_step(&mut st, &or, 1);
    let (day, at) = step_of(&st, 2);
    let p = st.people.get_mut(held).expect("p");
    (p.scene_held, p.held_since) = (Some(we_core::id::SceneId(4)), Some(at));
    refresh(&mut st, &or, site, day, at);
    let serves = |st: &WorldState, pid: PersonId| {
        let p = st.people.get(pid).expect("p");
        (
            p.ext.squad.is_some(),
            p.ext.issued.is_some(),
            st.society.drafted.contains_key(&pid),
        )
    };
    assert_eq!(
        (serves(&st, held), serves(&st, free)),
        ((true, true, true), (false, false, false))
    );
    let p = st.people.get_mut(held).expect("p");
    (p.scene_held, p.held_since) = (None, None);
    refresh(&mut st, &or, site, LocalDay(day.0 + 1), at);
    assert_eq!(serves(&st, held), (false, false, false));
    assert_eq!(
        st.people.get(held).expect("p").plan.where_,
        WhereLabel::Home
    );
}

#[test]
fn nobody_rolls_for_who_is_lived_on_screen() {
    let or = history(&[(1, PolityId(1), &[PolityId(2)])], &[], 1.0);
    let (mut st, [hero, other]) = men();
    let site = crate::tests::site_a();
    let (day, at) = step_of(&st, 1);
    refresh(&mut st, &or, site, day, at);
    enlist(&mut st, &or, site, at);
    st.people.get_mut(hero).expect("p").control =
        crate::state::ControlKind::External(we_contracts::keys::ControllerId(1));
    let daily: Vec<PersonId> = casualties(&st, &or, site, day)
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    let far: Vec<PersonId> = casualties_of_span(&st, &or, site, day, 30)
        .into_iter()
        .map(|(p, _, _)| p)
        .collect();
    for fallen in [daily, far] {
        assert!(
            fallen.contains(&other) && !fallen.contains(&hero),
            "{fallen:?}"
        );
    }
}

#[test]
fn the_ranks_a_controller_reads() {
    assert_eq!(
        [Rank::Private, Rank::Sergeant, Rank::Captain].map(Rank::view),
        [
            ServiceRank::Private,
            ServiceRank::Sergeant,
            ServiceRank::Captain
        ]
    );
}

/// A guest belongs to the country of his home, and neither side of the war can draft him where he is.
#[test]
fn a_visitor_is_no_subject() {
    use crate::tests::{site_a, site_b};
    let (mut st, ids) = crate::tests::world(44, &crate::tests::oracles(false));
    let (guest, native) = (ids[0], ids[5]);
    let (mine, theirs) = (PolityId(1), PolityId(2));
    for (site, polity) in [(site_a(), mine), (site_b(), theirs)] {
        st.sites.get_mut(site).expect("site").polity = Some(polity);
    }
    for pid in [guest, native] {
        st.people.get_mut(pid).expect("p").core.sex = Some(Sex::Male);
    }
    let left = crate::state::LeftHome {
        site: site_a(),
        since: LocalDay(0),
        address: None,
        home: None,
        displaced: None,
        job: None,
        lease: None,
    };
    let p = st.people.get_mut(guest).expect("p");
    (p.core.site, p.ext.left) = (site_b(), Some(left));
    let mut t = crate::society::PolityTimeline::new();
    t.insert(0, facts(mine, &[theirs]));
    t.insert(0, facts(theirs, &[mine]));
    for site in [site_a(), site_b()] {
        t.insert_guard(0, site, 0);
    }
    let mut or = crate::tests::oracles(false);
    or.polity = Some(std::sync::Arc::new(t));
    let at = st.now;
    refresh(&mut st, &or, site_b(), LocalDay(7), at);
    refresh(&mut st, &or, site_a(), LocalDay(7), at);
    assert!(st.society.drafted.contains_key(&native) && !st.society.drafted.contains_key(&guest));
    assert_eq!(allegiance(&st, guest).polity, Some(mine));
    assert_eq!(stance(&st, guest, native), Stance::Enemy);
    assert_eq!(
        polity_relation(&st, theirs, mine),
        Some(we_contracts::scales::SideRelationKind::Enemy)
    );
    let p = st.people.get_mut(guest).expect("p");
    (p.core.site, p.ext.left) = (site_a(), None);
    refresh(&mut st, &or, site_a(), LocalDay(8), at);
    assert_eq!(
        st.society.drafted.get(&guest).map(|d| (d.country, d.site)),
        Some((mine, site_a()))
    );
}

/// The province of a site as the simulation gives it.
fn province(year: i64, iron_price: f64) -> crate::oracles::SiteSociety {
    crate::oracles::SiteSociety {
        year,
        iron_price,
        goods: [1.0; 4],
        faith: 0,
        faith_kind: "sky_cult".into(),
    }
}

#[test]
fn iron_makes_armour() {
    let site = crate::tests::site_a();
    let armours = |way: LevyWay, price: Option<f64>| {
        let (mut st, _) = men();
        let (day, at) = step_of(&st, 1);
        let or = {
            let mut or = crate::tests::oracles(false);
            let mut t = crate::society::PolityTimeline::new();
            t.insert(
                1,
                PolityFacts {
                    conscription: way,
                    ..facts(PolityId(1), &[])
                },
            );
            or.polity = Some(std::sync::Arc::new(t));
            or
        };
        refresh(&mut st, &or, site, day, at);
        let s = st.sites.get_mut(site).expect("a");
        s.set_tech(we_contracts::genesis::TechTier::Iron);
        s.society = price.map(|p| province(1, p));
        let rows = muster_gear(&st, site, 50).expect("rows");
        rows.iter()
            .filter(|r| r.iter().any(|g| g.contains(we_society::muster::ARMOR)))
            .count()
    };
    assert_eq!(
        [
            armours(LevyWay::Feudal, Some(9.0)),
            armours(LevyWay::Standing, Some(9.0))
        ],
        [4, 22]
    );
    assert_eq!(
        [
            armours(LevyWay::Feudal, Some(18.0)),
            armours(LevyWay::Standing, Some(18.0))
        ],
        [2, 11]
    );
    assert_eq!(
        [
            armours(LevyWay::Feudal, None),
            armours(LevyWay::Standing, None)
        ],
        [0, 0]
    );
}

#[test]
fn the_king_is_dead() {
    let (home, site) = (PolityId(1), crate::tests::site_a());
    let ruled = |year: i64, figure: u32, name: &str| {
        let ruler = crate::oracles::RulerFacts {
            figure,
            since: year,
            sex: Sex::Male,
            name: Some(name.into()),
            house: 4,
            house_name: Some("Vel".into()),
        };
        let state = StateFacts {
            names: BTreeMap::new(),
            ruler,
            faith: 0,
            faith_kind: "sky_cult".into(),
            tax: 0.12,
            treasury: 0.0,
            stability: 0.5,
        };
        (
            year,
            PolityFacts {
                state: Some(state),
                ..facts(home, &[])
            },
        )
    };
    let or = told(
        vec![ruled(0, 1, "Ana"), ruled(1, 2, "Ivo"), ruled(2, 2, "Ivo")],
        &[],
        0.0,
    );
    let believes = |st: &WorldState, pid: PersonId, key: &str, at: Instant| {
        let fact = FactId::new(format!("polity.c1.{key}")).expect("fact");
        st.knowledge
            .belief(ActorId::Person(pid), &fact, at)
            .map(|b| b.record.value)
    };
    let changes = |ev: &[SimEvent]| {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::RulerChanged {
                    figure,
                    name,
                    new_house,
                    ..
                } => Some((*figure, name.clone(), *new_house)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (mut st, _) = men();
    assert!(changes(&year_step(&mut st, &or, 0)).is_empty());
    assert_eq!(
        changes(&year_step(&mut st, &or, 1)),
        [(2, Some("Ivo".to_string()), false)]
    );
    let (day, at) = step_of(&st, 1);
    for pid in st.residents(site) {
        assert_eq!(
            believes(&st, pid, "ruler", at),
            Some(Value::text("Ivo")),
            "{pid:?}"
        );
        assert_eq!(
            believes(&st, pid, "tax", at),
            Some(Value::text("12%")),
            "{pid:?}"
        );
    }
    let new = add_man(&mut st, &or, "newcomer");
    assert!(changes(&refresh(&mut st, &or, site, LocalDay(day.0 + 1), at)).is_empty());
    assert_eq!(believes(&st, new, "ruler", at), None);
    assert!(changes(&year_step(&mut st, &or, 2)).is_empty());
    assert_eq!(
        believes(&st, new, "ruler", step_of(&st, 2).1),
        Some(Value::text("Ivo"))
    );
}

#[test]
fn a_battle_shrinks_the_army_at_once() {
    let (home, enemy, site) = (PolityId(1), PolityId(2), crate::tests::site_a());
    let or = told(
        vec![(
            1,
            PolityFacts {
                army: 400,
                ..facts(home, &[enemy])
            },
        )],
        &[],
        0.0,
    );
    let (mut st, _) = men();
    st.sites.get_mut(site).expect("a").population = 1000;
    let (day, at) = step_of(&st, 1);
    apply_engagement(&mut st, enemy, home, 250_000, 7, 40, at);
    let row = st.society.outside.get(&1).expect("the year");
    assert_eq!((row.lost(home), row.lost(enemy)), (40, 7));
    // Kept under the lower number, with the score in its favour.
    assert_eq!(
        row.pairs()
            .map(|(a, b, t)| (a, b, t.score_ppm))
            .collect::<Vec<_>>(),
        [(home, enemy, -250_000)]
    );
    let ev = refresh(&mut st, &or, site, day, at);
    assert_eq!(
        st.sites
            .get(site)
            .expect("a")
            .polity_now
            .as_ref()
            .map(|n| n.army),
        Some(360)
    );
    assert!(
        ev.iter()
            .any(|e| matches!(e, SimEvent::Mustered { size: 36, .. })),
        "{ev:?}"
    );
    // 360 of ours and an army of 640 that the oracle knows.
    let or = told(
        vec![(
            1,
            PolityFacts {
                army: 640,
                ..facts(enemy, &[home])
            },
        )],
        &[],
        0.0,
    );
    assert_eq!(
        skirmish_weight(&st, Some(&or), home, enemy, 100, at),
        Some(0.1)
    );
    assert_eq!(skirmish_weight(&st, None, home, enemy, 100, at), None);
}

#[test]
fn a_fine_is_booked_for_the_treasury() {
    let site = crate::tests::site_a();
    let or = crate::tests::oracles(false);
    let (mut st, _) = men();
    for i in 0..45 {
        add_man(&mut st, &or, &format!("r{i}"));
    }
    assert_eq!(st.residents(site).len(), 50);
    let s = st.sites.get_mut(site).expect("a");
    (s.population, s.ref_income) = (1000, Money(3000));
    let at = st.now;
    let person = Party::Person(st.residents(site)[0]);
    for to in [person, Party::World] {
        assert!(book_fine(&mut st, to, site, Money(3000), at).is_none());
    }
    assert!(st.society.outside.is_empty());
    assert!(book_fine(&mut st, Party::Polity(PolityId(1)), site, Money(3000), at).is_none());
    let row = st.society.outside.get(&at.year()).expect("the year");
    assert_eq!(row.fines_milli, [(PolityId(1), 1667)].into());
    st.sites.get_mut(site).expect("a").ref_income = Money(0);
    assert_eq!(
        gaps(
            &book_fine(&mut st, Party::Polity(PolityId(1)), site, Money(5), at)
                .into_iter()
                .collect::<Vec<_>>()
        )
        .len(),
        1
    );
}

/// The site takes the tier and the townspeople of the year; a refusal is a gap and changes nothing.
#[test]
fn the_place_follows_the_map_of_the_year() {
    use crate::oracles::{SiteSeat, SiteYear};
    use we_contracts::genesis::TechTier;
    struct Map;
    impl crate::oracles::PolityOracle for Map {
        fn facts(&self, _polity: PolityId, _year: i64) -> Result<PolityFacts, PolityUnavailable> {
            Err(PolityUnavailable::NotRecorded)
        }
        fn site_guard(&self, _site: SiteId, _year: i64) -> Result<u64, PolityUnavailable> {
            Ok(0)
        }
        fn site_year(
            &self,
            _site: SiteId,
            year: i64,
        ) -> Result<Option<SiteYear>, PolityUnavailable> {
            let seat = SiteSeat {
                people: 1000,
                urban: 600,
                species: Vec::new(),
                reasons: Vec::new(),
            };
            match year {
                1 => Ok(Some(SiteYear {
                    tech: TechTier::Industrial,
                    seat: Some(seat),
                })),
                2 => Ok(Some(SiteYear {
                    tech: TechTier::Industrial,
                    seat: None,
                })),
                3 => Err(PolityUnavailable::NotRecorded),
                _ => Ok(None),
            }
        }
        fn site_society(
            &self,
            _site: SiteId,
            year: i64,
        ) -> Result<Option<crate::oracles::SiteSociety>, PolityUnavailable> {
            if year == 3 {
                Err(PolityUnavailable::NotRecorded)
            } else {
                Ok(Some(province(year, 9.0)))
            }
        }
    }
    let site = crate::tests::site_a();
    let mut or = crate::tests::oracles(false);
    or.polity = Some(std::sync::Arc::new(Map));
    let (mut st, _) = men();
    // A place without a country is asked too.
    st.sites.get_mut(site).expect("a").polity = None;
    for (year, share, society, lost) in [(1, 0.6, 1, 0), (2, 0.0, 2, 0), (3, 0.0, 2, 2)] {
        let (day, at) = step_of(&st, year);
        let ev = refresh(&mut st, &or, site, day, at);
        let s = st.sites.get(site).expect("a");
        assert_eq!(
            (s.tech, s.urban_share, s.society.as_ref().map(|x| x.year)),
            (TechTier::Industrial, share, Some(society)),
            "{year}"
        );
        assert_eq!(gaps(&ev).len(), lost, "{year}: {ev:?}");
    }
}

/// The camp is the open field of the settlement, and the soldier goes home from it.
#[test]
fn a_soldier_goes_to_the_camp_and_home() {
    use we_contracts::scales::{Light, PlaceKind};
    use we_contracts::space::PlaceGraph;
    let site = crate::tests::site_a();
    let home = PlaceId(71);
    let mut field = crate::tests::spot(PlaceId(70), PlaceKind::Field, Light::Outdoor);
    field.key = MUSTER_PLACE_KEY.to_string();
    let (mut st, men) = men();
    let graph = PlaceGraph {
        seed: st.seed,
        settlement: site,
        places: vec![
            crate::tests::spot(home, PlaceKind::Room, Light::Indoor),
            field,
        ],
        links: Vec::new(),
        doors: Vec::new(),
        home: None,
        work: None,
    };
    assert_eq!(muster_place(Some(&graph)), Some(PlaceId(70)));
    let mut or = history(
        &[(1, PolityId(1), &[PolityId(2)]), (2, PolityId(1), &[])],
        &[],
        0.0,
    );
    or.roads = Some(std::sync::Arc::new(crate::oracles::GraphRoads {
        graphs: [(site, graph)].into_iter().collect(),
        opts: Default::default(),
    }));
    for pid in men {
        st.people.get_mut(pid).expect("p").ext.home = Some(home);
        st.whereabouts
            .relocate(ActorId::Person(pid), home, None, st.now);
    }
    let places = |st: &WorldState| men.map(|p| st.whereabouts.place_of(ActorId::Person(p)));
    year_step(&mut st, &or, 1);
    assert_eq!(places(&st), [Some(PlaceId(70)); 2]);
    year_step(&mut st, &or, 2);
    assert_eq!(places(&st), [Some(home); 2]);
    assert_eq!(muster_place(None), None);
    let since = |rows: &[(u32, i64)]| {
        rows.iter()
            .map(|(e, d)| (PolityId(*e), LocalDay(*d)))
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(
        service_enemy(&since(&[(2, 9), (3, 4), (5, 4)])),
        Some(PolityId(3))
    );
    assert_eq!(service_enemy(&since(&[])), None);
}
