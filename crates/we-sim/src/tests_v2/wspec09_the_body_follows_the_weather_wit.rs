use super::*;

/// spec-mind-perc:F2: the growth of a background day's sleep is reported.
#[test]
pub(in super::super) fn f2_background_sleep_reports_skill_gains() {
    use we_core::scale::SkillId;
    let or = oracles(false);
    let (mut st, ids) = world(32, &or);
    let me = ids[6];
    st.people.get_mut(me).expect("me").mind.marks.extend([
        SkillId::CRAFT,
        SkillId::ATTENTION,
        SkillId::STEALTH,
        SkillId::DECEPTION,
        SkillId::INSIGHT,
        SkillId::WRESTLING,
    ]);
    let d = st.clock_of(me).local(st.now).day;
    let at = st
        .sites
        .get(site_b())
        .expect("b")
        .clock(st.epoch)
        .day_start(LocalDay(d.0 + 1));
    let ev = crate::daily::DailySystem::Economy.run(&mut st, &or, site_b(), LocalDay(d.0 + 1), at);
    let gains: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            SimEvent::Mind(we_mind::events::MindEvent::SkillGained(g)) if g.pid == me => {
                Some((g.skill, g.gain))
            }
            _ => None,
        })
        .collect();
    assert!(!gains.is_empty(), "{ev:?}");
    let p = st.people.get(me).expect("me");
    assert!(p.mind.marks.is_empty());
    for (s, _) in gains {
        assert!(p.mind.learned.contains_key(&s));
    }
}

/// A local workday of `pid`'s job on or after `from`.
pub(in super::super) fn workday_from(st: &WorldState, pid: PersonId, from: LocalDay) -> LocalDay {
    let cal = crate::time::week_calendar(st.seed);
    let wd = st
        .people
        .get(pid)
        .and_then(|p| p.econ.job.as_ref())
        .expect("job")
        .workdays;
    (from.0..from.0 + 14)
        .map(LocalDay)
        .find(|d| cal.is_workday(*d, wd))
        .expect("a workday in two weeks")
}

/// spec-world:WSPEC-10: a person with no place events is not judged (an externally driven
/// worker whose job has no workplace used to be fined as absent every workday).
#[test]
pub(in super::super) fn wspec10_no_place_events_means_not_judged() {
    let or = oracles(false);
    let (mut st, ids) = world(33, &or);
    let me = ids[0];
    st.set_control(
        me,
        ControlKind::External(we_contracts::keys::ControllerId(1)),
    )
    .expect("control");
    assert!(st
        .people
        .get(me)
        .and_then(|p| p.econ.job.as_ref())
        .is_some_and(|j| j.place.is_none()));
    let day = workday_from(&st, me, st.clock_of(me).local(st.now).day);
    let strikes0 = st
        .people
        .get(me)
        .and_then(|p| p.econ.job.as_ref())
        .map(|j| j.strikes);
    let at = day_end(&st, site_a(), day.0);
    let ev = crate::work::judge_day(&mut st, &or, site_a(), day, at);
    assert!(
        !ev.iter()
            .any(|e| matches!(e, SimEvent::Attendance { who, .. } if *who == me)),
        "{ev:?}"
    );
    assert!(ev.iter().any(
        |e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.work.no_place_events"))
    ));
    assert_eq!(
        st.people
            .get(me)
            .and_then(|p| p.econ.job.as_ref())
            .map(|j| j.strikes),
        strikes0
    );
}

/// stubs:S8: the part of a fine the worker cannot pay is owed (an obligation to a boss who is a
/// person) and every work incident is in the journal.
#[test]
pub(in super::super) fn s8_an_unpaid_fine_is_owed_and_logged() {
    let or = oracles(false);
    let (mut st, ids) = world(34, &or);
    let (me, boss) = (ids[0], ids[1]);
    let (home, work) = (PlaceId(61), PlaceId(60));
    {
        let p = st.people.get_mut(me).expect("me");
        p.ext.home = Some(home);
        p.econ.wallet.cash = Money(0);
        let j = p.econ.job.as_mut().expect("job");
        j.place = Some(work);
        j.hirer = Party::Person(boss);
    }
    place(&mut st, &or, me, home);
    let day = workday_from(&st, me, st.clock_of(me).local(st.now).day);
    let at = day_end(&st, site_a(), day.0);
    let ev = crate::work::judge_day(&mut st, &or, site_a(), day, at);
    assert!(
        ev.iter()
            .any(|e| matches!(e, SimEvent::Attendance { who, arrived: None, .. } if *who == me)),
        "{ev:?}"
    );
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(w)) if matches!(w.event, we_mind::person::work::WorkEvent::Absent { .. }))), "{ev:?}");
    let short = ev.iter().find_map(|e| match e {
        SimEvent::FineUnpaid { who, to, amount } if *who == me && *to == Party::Person(boss) => {
            Some(amount.0)
        }
        _ => None,
    });
    let short = short.expect("the absent worker with no cash owes the fine");
    assert!(short > 0);
    let owed: i64 = st
        .obligations
        .open_of(me)
        .iter()
        .filter(|o| o.debtor == me && o.creditor == boss)
        .map(|o| i64::from(o.amount))
        .sum();
    assert_eq!(owed, short);
}

/// stubs:S13: verbs with no local consequence are not reported as done.
#[test]
pub(in super::super) fn s13_turn_knock_ring_look_out_are_not_silent_successes() {
    let or = oracles(false);
    let (mut st, ids) = world(35, &or);
    let me = ids[2];
    let mut ex = crate::ports::LocalExecutor;
    for verb in ["turn", "knock", "ring", "look_out"] {
        let mut r = req(me, verb);
        if verb != "turn" {
            r.target = Some(we_contracts::actions::TargetRef::Door(
                we_contracts::keys::DoorId(5),
            ));
        }
        let (out, _) = action::run(&mut st, &or, &mut ex, &r, None);
        assert!(!out.done, "{verb} succeeded with no consequence");
        assert!(out.effects.is_empty(), "{verb}");
    }
    // A door verb with a local consequence still works.
    let mut r = req(me, "open");
    r.target = Some(we_contracts::actions::TargetRef::Door(
        we_contracts::keys::DoorId(5),
    ));
    assert!(action::run(&mut st, &or, &mut ex, &r, None).0.done);
}

/// spec-world:WSPEC-08: soldiers get the gear rows of the site's muster, by index; without a
/// muster model there is a gap and no kit (no stand-in spear).
#[test]
pub(in super::super) fn wspec08_enlisted_kit_comes_from_the_muster() {
    use we_contracts::keys::PolityId;
    let or = oracles(false);
    let (mut st, ids) = world(36, &or);
    let enemy = PolityId(7);
    let soldiers = [ids[0], ids[2]];
    let d = st.clock_of(ids[0]).local(st.now).day;
    let draft = |st: &mut WorldState| {
        for p in soldiers {
            st.society
                .drafted
                .insert(p, crate::law::Drafted { day: d, enemy });
            let x = st.people.get_mut(p).expect("p");
            x.ext.squad = None;
            x.econ.stock = Default::default();
        }
    };
    // No country facts: gap, no kit.
    draft(&mut st);
    let now = st.now;
    let ev = crate::polity::enlist(&mut st, site_a(), now);
    assert!(
        ev.iter().any(
            |e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.polity.no_muster"))
        ),
        "{ev:?}"
    );
    for p in soldiers {
        let x = st.people.get(p).expect("p");
        assert_eq!(x.ext.squad.as_ref().map(|m| m.kit), Some(false));
        assert!(
            x.econ.stock.0.is_empty(),
            "no stand-in kit: {:?}",
            x.econ.stock
        );
    }
    // With the site's country facts: soldier i gets muster row i.
    st.sites.get_mut(site_a()).expect("a").polity_now = Some(crate::polity::PolityNow {
        year: 0,
        polity: PolityId(1),
        wars: [enemy].into_iter().collect(),
        allies: Default::default(),
        army: 100,
        conscription: we_contracts::world_acts::LevyWay::Levy,
        guard: 0,
        since: Default::default(),
    });
    draft(&mut st);
    crate::polity::enlist(&mut st, site_a(), now);
    let rows = crate::polity::muster_gear(&st, site_a(), soldiers.len()).expect("muster");
    assert!(
        rows.iter().any(|r| !r.is_empty()),
        "the levy is armed: {rows:?}"
    );
    let mut sorted = soldiers;
    sorted.sort();
    for (i, p) in sorted.iter().enumerate() {
        let x = st.people.get(*p).expect("p");
        let want = crate::polity::things_of(&rows[i]);
        let mut got: Vec<String> = x
            .econ
            .stock
            .0
            .iter()
            .flat_map(|(g, n)| std::iter::repeat_n(g.as_str().to_string(), *n as usize))
            .collect();
        let mut want_sorted = want.clone();
        want_sorted.sort();
        got.sort();
        assert_eq!(got, want_sorted, "soldier {i}");
        assert_eq!(
            x.ext.squad.as_ref().map(|m| m.kit),
            Some(!rows[i].is_empty())
        );
    }
}

/// life:WB-01 (on screen): an NPC who lives by its own meals and drinks keeps its weight over 90
/// days (it eats until sated instead of laying every meal on top of a full store down as fat).
#[test]
pub(in super::super) fn wb01_an_onscreen_npc_keeps_its_weight_on_its_own_meals() {
    let or = oracles(true);
    let (mut st, ids) = world(40, &or);
    let me = ids[0];
    let kg0 = st
        .people
        .get(me)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .needs
        .reserves
        .kg;
    let mut meals = 0;
    for _ in 0..90 {
        let ev =
            crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440).expect("advance");
        meals += ev.iter().filter(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(me) && verb.as_str() == "eat")).count();
        let p = st.people.get(me).expect("p");
        assert!(
            p.core.alive,
            "{:?}",
            p.body.as_ref().map(|b| b.vit.death_cause)
        );
    }
    assert!(meals > 90, "it ate on screen: {meals}");
    let kg = st
        .people
        .get(me)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .needs
        .reserves
        .kg;
    assert!((kg - kg0).abs() <= 1.0, "{kg0:.2} -> {kg:.2} kg in 90 days");
}

/// spec-world:WSPEC-04: a case's steps are the society chain (`we_society::law::consequences`),
/// recomputed at intake with the tellers and the settlement (guard, area of the local people), not
/// a fixed 30 min / 90 min table; every teller (the witness and the living victim) learns the report.
#[test]
pub(in super::super) fn wspec04_law_steps_come_from_the_society_chain() {
    use crate::law::{LawStepKind, RawCase};
    use we_contracts::keys::PolityId;
    use we_core::time::Span;
    let or = oracles(false);
    let (mut st, ids) = world(44, &or);
    let (a, b, c) = (ids[0], ids[2], ids[3]);
    let raw = |st: &WorldState| RawCase {
        at: st.now,
        kind: we_contracts::effect::OffenceKind::Stole,
        actor: a,
        victim: Some(b),
        witnesses: vec![c],
        victim_alive: true,
        actor_left: false,
        self_defence: false,
        at_war_with_victim: false,
    };
    // No guard: a rumour only (nobody walks to a guard, nobody is detained).
    let r = raw(&st);
    crate::law::record_offence(&mut st, r).expect("an offence");
    crate::law::take_new(&mut st);
    let kinds: Vec<LawStepKind> = st.society.cases[0].steps.iter().map(|s| s.kind).collect();
    assert_eq!(
        kinds,
        vec![LawStepKind::Rumor],
        "{:?}",
        st.society.cases[0].steps
    );
    // Ten guards: the report walks the Clark-Evans distance in the settled area of the residents.
    let guard = 10u32;
    st.sites.get_mut(site_a()).expect("a").polity_now = Some(crate::polity::PolityNow {
        year: 0,
        polity: PolityId(1),
        wars: Default::default(),
        allies: Default::default(),
        army: 0,
        conscription: we_contracts::world_acts::LevyWay::Levy,
        guard,
        since: Default::default(),
    });
    let r = raw(&st);
    crate::law::record_offence(&mut st, r).expect("an offence");
    crate::law::take_new(&mut st);
    let case = st.society.cases[1].clone();
    let area_m2 =
        we_environ::consts::settlement_area_km2(st.residents(site_a()).len() as f64) * 1.0e6;
    let walk_min = 0.5 / (f64::from(guard) / area_m2).sqrt() / 1.4 / 60.0;
    let secs = |m: f64| Span::seconds((we_core::math::round_to(m, 1) * 60.0).round() as i64);
    let after = |k: LawStepKind| {
        case.steps
            .iter()
            .find(|s| s.kind == k)
            .and_then(|s| s.after)
    };
    assert_eq!(
        after(LawStepKind::Report),
        Some(secs(walk_min)),
        "{:?}",
        case.steps
    );
    assert_eq!(after(LawStepKind::Guard), Some(secs(2.0 * walk_min)));
    // Recomputed with actor_left = true: a search starts with the guard.
    assert_eq!(after(LawStepKind::Search), Some(secs(2.0 * walk_min)));
    assert_ne!(after(LawStepKind::Report), Some(Span::minutes(30)));
    assert!(case
        .steps
        .iter()
        .any(|s| s.kind == LawStepKind::Court && s.after.is_none()));
    // The report reaches the guard: both tellers learn it, and the actor (still here) is detained.
    let at = st.now + Span::minutes(5);
    let day = st.clock_of(a).local(at).day;
    let ev = crate::law::step(&mut st, &or, site_a(), day, at);
    assert!(
        ev.iter()
            .any(|e| matches!(e, SimEvent::Law { case: 2, step } if step == "report")),
        "{ev:?}"
    );
    let fact = we_contracts::keys::FactId::new("law.case2.reported").expect("fact");
    for t in [b, c] {
        assert!(
            st.knowledge.belief(ActorId::Person(t), &fact, at).is_some(),
            "teller {t:?} learned the report"
        );
    }
    assert!(st.knowledge.belief(ActorId::Person(a), &fact, at).is_none());
    assert!(st.society.cases[1].held, "detained by the guard");
}

/// The first local day from `from` on which `mother` draws a birth (the birth dice of
/// `vital::births`), so a test can run that day.
pub(in super::super) fn birth_day(st: &WorldState, mother: PersonId, from: i64) -> i64 {
    let day_min = st.sites.get(site_a()).expect("a").day_min;
    let p_day = crate::vital::BIRTHS_PER_WOMAN_YEAR * f64::from(day_min)
        / we_core::time::MINUTES_PER_YEAR as f64;
    (from..from + 200_000)
        .find(|d| {
            crate::det::stream(st.seed, crate::det::D_VITAL)
                .sub(mother)
                .sub(*d)
                .unit("birth")
                < p_day
        })
        .expect("a birth day")
}

/// spec-mind-perc:F10 and requests:REQ-LINKS-11 (births): a newborn is named through the kin-aware
/// `NameService::person_name` (a patronymic from the real father's given name, the father's line as
/// surname, shared with the father) and its body inherits from the recorded parents.
#[test]
pub(in super::super) fn f10_a_newborn_is_named_and_built_from_its_parents() {
    use we_names::{ParentName, PartRole, SurnameRule};
    let or = oracles(false);
    let (mut st, ids) = world(46, &or);
    let (father, mother) = (ids[0], ids[1]);
    // A language with patrilineal surnames and patronymics from the father.
    let k = (0..400u32)
        .find(|k| {
            or.names
                .language(we_names::LanguageId::base(st.seed, *k))
                .is_ok_and(|l| {
                    l.convention.surname == SurnameRule::Patrilineal
                        && l.convention.patronymic == ParentName::Father
                })
        })
        .expect("such a language");
    st.sites.get_mut(site_a()).expect("a").name_lang = Some(k);
    for (p, sex, rel) in [
        (father, we_contracts::scales::Sex::Male, Relation::Head),
        (mother, we_contracts::scales::Sex::Female, Relation::Wife),
    ] {
        let x = st.people.get_mut(p).expect("p");
        x.core.sex = Some(sex);
        x.core.relation = Some(rel);
        x.core.head = if p == father { None } else { Some(father) };
    }
    assert_eq!(crate::vital::partner_of(&st, mother), Some(father));
    let d = birth_day(&st, mother, first_day(&st, site_a()));
    let at = day_end(&st, site_a(), d);
    let ev = crate::vital::births(&mut st, &or, site_a(), LocalDay(d), at);
    let (child, sex) = ev
        .iter()
        .find_map(|e| match e {
            SimEvent::PersonBorn {
                who,
                mother: m,
                sex,
                ..
            } if *m == mother => Some((*who, *sex)),
            _ => None,
        })
        .expect("a birth");
    let c = st.people.get(child).expect("child").clone();
    assert_eq!((c.core.mother, c.core.father), (Some(mother), Some(father)));
    // Heredity: the profile is the one made with the parents, not the parentless one.
    let prof = &c.body.as_ref().expect("body").profile;
    let with = we_body::profile::make_profile(
        st.seed,
        child,
        0.0,
        Some(sex),
        None,
        false,
        &we_body::profile::PopulationParams::default(),
        &[mother, father],
        &or.body,
    )
    .expect("profile");
    let without = we_body::profile::make_profile(
        st.seed,
        child,
        0.0,
        Some(sex),
        None,
        false,
        &we_body::profile::PopulationParams::default(),
        &[],
        &or.body,
    )
    .expect("profile");
    assert_eq!(prof.cm, with.cm);
    assert_ne!(prof.cm, without.cm, "the parents shape the body");
    // The name: a patronymic and the father's family name.
    let rec = crate::vital::name_record(&st, &or, site_a(), child, sex).expect("a name");
    assert_eq!(c.core.name.as_deref(), Some(rec.display()));
    let part = |r: &we_names::NameRecord, role: PartRole| {
        r.draft
            .parts
            .iter()
            .find(|p| p.role == role)
            .map(|p| p.draft.display.clone())
    };
    assert!(
        part(&rec, PartRole::Patronymic).is_some(),
        "a patronymic: {:?}",
        rec.draft.parts
    );
    let dad =
        crate::vital::name_record(&st, &or, site_a(), father, we_contracts::scales::Sex::Male)
            .expect("a name");
    let lexeme = |r: &we_names::NameRecord| {
        r.draft
            .parts
            .iter()
            .find(|p| p.role == PartRole::Family)
            .map(|p| {
                p.draft
                    .lexeme
                    .as_ref()
                    .map_or(p.draft.display.clone(), |l| l.display.clone())
            })
    };
    assert!(
        lexeme(&rec).is_some() && lexeme(&rec) == lexeme(&dad),
        "the father's line: {:?} / {:?}",
        rec.draft.parts,
        dad.draft.parts
    );
    let other = crate::vital::name_record(
        &st,
        &or,
        site_a(),
        ids[2],
        st.people.get(ids[2]).and_then(|p| p.core.sex).expect("sex"),
    )
    .expect("a name");
    assert_ne!(
        lexeme(&other),
        lexeme(&rec),
        "an unrelated neighbour has another line"
    );
}

impl crate::oracles::WeatherOracle for HotHours {
    fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<crate::oracles::WeatherSample> {
        let air_c = if at >= self.from && at < self.to {
            self.hot
        } else {
            self.base
        };
        Some(crate::oracles::WeatherSample {
            air_c,
            rh: 0.5,
            wind_m_s: 1.0,
            cloud: 0.3,
            precip_mm_h: 0.0,
            snow_mm_h: 0.0,
            fog: false,
        })
    }
}

/// spec-world:WSPEC-09: the daily body tick lives the day in slices of at most an hour, each in
/// the dwelling's air of its own outside sample, so weather between the four quarter-day samples
/// reaches the body (it used to be one step in the day's mean room).
#[test]
pub(in super::super) fn wspec09_the_body_follows_the_weather_within_the_day() {
    use we_core::time::Span;
    let probe = oracles(false);
    let (st0, ids) = world(48, &probe);
    let d = first_day(&st0, site_a()) + 1;
    let at = day_end(&st0, site_a(), d);
    let day_min = st0.sites.get(site_a()).expect("a").day_min;
    let start = at.saturating_add(Span::minutes(-i64::from(day_min)));
    // A hot afternoon from the second to the sixth hour of the day: no quarter-day sample in it.
    let (from, to) = (
        start.saturating_add(Span::minutes(60)),
        start.saturating_add(Span::minutes(300)),
    );
    let run = |hot: f64| {
        let mut or = oracles(false);
        or.weather = Some(Arc::new(HotHours {
            base: 16.0,
            hot,
            from,
            to,
        }));
        let (mut st, _) = world(48, &or);
        for (_, p) in st.people.iter_mut() {
            p.cursor = start;
        }
        crate::daily::DailySystem::Bodies.run(&mut st, &or, site_a(), LocalDay(d), at);
        let wx = or.weather.clone().expect("wx");
        let s = st.sites.get(site_a()).expect("a");
        let slices =
            crate::sky::shelter_slices(wx.as_ref(), s.lat, s.lon, day_min, at).expect("slices");
        let b = st
            .people
            .get(ids[0])
            .and_then(|p| p.body.clone())
            .expect("body");
        (b, slices)
    };
    let (calm, calm_slices) = run(16.0);
    let (hot, hot_slices) = run(40.0);
    // Slices of at most an hour, end to end over the local day.
    assert_eq!(hot_slices.first().map(|s| s.from), Some(start));
    assert_eq!(hot_slices.last().map(|s| s.to), Some(at));
    assert!(hot_slices.windows(2).all(|w| w[0].to == w[1].from));
    assert!(hot_slices
        .iter()
        .all(|s| s.to.since(s.from) <= Span::minutes(crate::sky::SLICE_MIN)));
    // The room warms in the hot hours, less than the outside air (the house lags it), and cools after.
    let air = |s: &crate::sky::RoomSlice| s.env.air_c.expect("air");
    let peak = hot_slices.iter().map(air).fold(f64::MIN, f64::max);
    assert!(calm_slices.iter().all(|s| (air(s) - 16.0).abs() < 1e-9));
    assert!(peak > 18.0 && peak < 40.0, "room peak {peak}");
    assert!(air(hot_slices.last().expect("last")) < peak);
    // Same quarter-day samples, so the day's mean room is the same: only the slices differ.
    let mean = |hot: f64| {
        let w = HotHours {
            base: 16.0,
            hot,
            from,
            to,
        };
        crate::sky::shelter_at(&w, 45.0, 10.0, day_min, at).and_then(|e| e.air_c)
    };
    assert_eq!(mean(16.0), mean(40.0));
    // The body lived the hot hours: at the end of the day the room is still warmer than on the
    // calm day, and the person is dressed lighter for it (one step in the mean room dressed both
    // alike, `dress_clo` of the same 16 C).
    let end = air(hot_slices.last().expect("last"));
    assert!(end > 16.5, "the house still holds the heat: {end}");
    let (cc, ch) = (calm.clothing.clo, hot.clothing.clo);
    assert!(
        (cc - crate::sky::dress_clo(16.0, 1.0, crate::sky::INDOOR_WIND_M_S)).abs() < 1e-9,
        "calm {cc}"
    );
    assert!(
        ch < cc - 0.01,
        "clothing calm {cc:.3} clo, after the hot hours {ch:.3} clo"
    );
}

/// life:WB-12 (a): the purse split counts what the member receives earlier in the same batch as
/// its own. A background day buys groceries (paid from the head), then cooks them: the cooked
/// groceries leave the member, who holds them, not the head, who never had them.
#[test]
pub(in super::super) fn wb12_the_purse_split_counts_goods_received_in_the_batch() {
    let or = oracles(false);
    let (mut st, ids) = world(41, &or);
    let (head, child) = (ids[0], ids[4]);
    let home = PlaceId(900);
    for pid in [head, child] {
        place(&mut st, &or, pid, home);
        let p = st.people.get_mut(pid).expect("p");
        p.ext.home = Some(home);
        p.econ.stock = Default::default();
        p.econ.wallet.cash = Money(if pid == head { 1000 } else { 0 });
        if pid == child {
            p.core.relation = Some(Relation::Son);
            p.core.head = Some(head);
        }
    }
    assert_eq!(crate::household::purse_head(&st, child), Some(head));
    let gro = we_mind::person::money::good(we_mind::person::money::goods::GROCERIES);
    let me = Party::Person(child);
    let fx = vec![
        Effect::Money {
            from: me,
            to: Party::World,
            amount: Money(10),
        },
        Effect::Thing {
            from: Party::World,
            to: me,
            good: gro.clone(),
            count: 2,
        },
        Effect::Thing {
            from: me,
            to: Party::World,
            good: gro.clone(),
            count: 2,
        },
    ];
    let out = crate::household::pay_from_purse(&st, child, fx);
    assert_eq!(
        out,
        vec![
            Effect::Money {
                from: Party::Person(head),
                to: Party::World,
                amount: Money(10)
            },
            Effect::Thing {
                from: Party::World,
                to: me,
                good: gro.clone(),
                count: 2
            },
            Effect::Thing {
                from: me,
                to: Party::World,
                good: gro,
                count: 2
            },
        ]
    );
    let now = st.now;
    crate::effects::apply_effects(&mut st, &or, &out, None, now)
        .expect("the split batch is payable");
    assert_eq!(st.people.get(head).expect("h").econ.wallet.cash, Money(990));
}

/// life:WB-12 (b): off screen a jobless dependent lives the closed-form background day as a
/// worker does: it eats its own larder, then the household's purse. Its economy used to stay
/// frozen through every skip and fold.
#[test]
pub(in super::super) fn wb12_a_jobless_dependent_lives_a_background_economy_off_screen() {
    use we_core::sched::Lod;
    use we_mind::person::money::{good, goods};
    let or = oracles(true);
    let (mut st, ids) = world(42, &or);
    let (head, child) = (ids[0], ids[4]);
    let home = PlaceId(900);
    for pid in [head, child] {
        place(&mut st, &or, pid, home);
        let p = st.people.get_mut(pid).expect("p");
        p.ext.home = Some(home);
        if pid == child {
            p.core.relation = Some(Relation::Son);
            p.core.head = Some(head);
            p.econ.job = None;
            p.econ.wallet.cash = Money(0);
        } else {
            // A head without income: its cash only falls, by what the household eats.
            p.econ.job = None;
            p.econ.dues.clear();
            p.econ.wallet.cash = Money(50_000);
        }
    }
    st.sites.get_mut(site_a()).expect("site").lod = Lod::Background;
    assert_eq!(crate::household::purse_head(&st, child), Some(head));
    let food = |st: &WorldState, pid: PersonId| {
        let s = &st.people.get(pid).expect("p").econ.stock;
        s.count(&good(goods::GROCERIES)) + s.count(&good(goods::PORTION))
    };
    let (child_food0, head_cash0) = (
        food(&st, child),
        st.people.get(head).expect("h").econ.wallet.cash.0,
    );
    assert!(
        child_food0 > 0,
        "a dependent starts with a larder of its own"
    );
    let ev =
        crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 10).expect("advance");
    let days: Vec<u32> = ev
        .iter()
        .filter_map(|e| match e {
            SimEvent::Background { who, meals, .. } if *who == child => Some(*meals),
            _ => None,
        })
        .collect();
    assert!(
        days.len() >= 9,
        "the dependent lives a background day each day: {days:?}"
    );
    assert!(
        days.iter().all(|m| *m == 3),
        "fed from its larder, then the purse: {days:?}"
    );
    assert!(
        !ev.iter()
            .any(|e| matches!(e, SimEvent::Gap { code } if code.contains("economy"))),
        "every day's batch is payable"
    );
    // Its own larder (8 meals) cannot feed it for 10 days: the rest came from the purse.
    assert!(
        food(&st, child) <= child_food0,
        "the dependent's larder is eaten, never refilled for free"
    );
    assert!(
        st.people.get(head).expect("h").econ.wallet.cash.0 < head_cash0,
        "the head's purse pays the dependent's groceries"
    );
    assert_eq!(st.people.get(child).expect("c").econ.wallet.cash, Money(0));
}
