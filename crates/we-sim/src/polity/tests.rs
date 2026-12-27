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

/// Facts of a country at war with the given ones.
fn facts(polity: PolityId, wars: &[PolityId]) -> crate::oracles::PolityFacts {
    crate::oracles::PolityFacts {
        polity,
        population: 10_000,
        army: 400,
        wars: wars.iter().copied().collect(),
        allies: Default::default(),
        conscription: LevyWay::Levy,
        law: None,
        land: None,
        food_months: None,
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
    let mut timeline = crate::society::PolityTimeline::new();
    for (year, polity, wars) in rows {
        timeline.insert(*year, facts(*polity, wars));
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
    refresh_year(st, or, crate::tests::site_a(), day, at, 365)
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
        enlist(&mut st, site, at);
        assert!(
            men.iter()
                .all(|p| st.people.get(*p).expect("p").ext.squad.is_some()),
            "{case}"
        );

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
            assert!(
                p.ext.squad.is_none() && p.plan.where_ == WhereLabel::Home,
                "{case}: {pid:?} left the old army"
            );
            let want = its_wars.first().map(|e| Drafted { day, enemy: *e });
            assert_eq!(
                st.society.drafted.get(&pid).copied(),
                want,
                "{case}: {pid:?}"
            );
        }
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
        enlist(st, site, at);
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
            at,
            kind: we_contracts::effect::OffenceKind::Stole,
            actor: ids[0],
            victim: Some(ids[2]),
            witnesses: vec![ids[3]],
            victim_alive: true,
            actor_left: false,
            self_defence: false,
            at_war_with_victim: false,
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
    assert!((loss_over(0.0005, 365) - (1.0 - left)).abs() < 1e-12);
    assert!((loss_over(0.0005, 1) - 0.0005).abs() < 1e-15);
    assert_eq!(
        [
            loss_over(1.0, 0),
            loss_over(1.0, 9),
            loss_over(2.0, 9),
            loss_over(0.0, 9),
            loss_over(f64::NAN, 9)
        ],
        [0.0, 1.0, 1.0, 0.0, 0.0]
    );
}

/// Soldiers fall in the year of their muster already, at the step, and nobody else does.
#[test]
fn the_yearly_step_takes_the_casualties_of_its_days() {
    let or = history(&[(1, PolityId(1), &[PolityId(2)])], &[], 1.0);
    let (day, at) = step_of(&men().0, 1);
    for (days, fall) in [(0, false), (365, true)] {
        let (mut st, men) = men();
        let ev = refresh_year(&mut st, &or, crate::tests::site_a(), day, at, days);
        let dead: Vec<PersonId> = ev
            .iter()
            .filter_map(|e| match e {
                SimEvent::PersonDied { who, at: t, cause } if *t == at && cause == "war" => {
                    Some(*who)
                }
                _ => None,
            })
            .collect();
        let drafted: Vec<PersonId> = st.society.drafted.keys().copied().collect();
        assert!(men.iter().all(|p| drafted.contains(p)));
        assert_eq!(dead, if fall { drafted } else { Vec::new() }, "{days} days");
        for pid in &dead {
            let p = st.people.get(*pid).expect("p");
            assert_eq!(
                (p.core.alive, p.core.dies, p.plan.busy_until),
                (false, at, at.minute().0),
                "{pid:?}"
            );
        }
    }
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
