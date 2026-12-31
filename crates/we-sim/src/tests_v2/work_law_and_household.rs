//! Tests of work fines, law steps, soldier kit, newborns, household purses, sleep gains, body weight, weather and verbs without effect.

use super::*;

/// spec-mind-perc:F2: the growth of a background day's sleep is reported.
#[test]
pub(super) fn f2_background_sleep_reports_skill_gains() {
    use we_core::scale::SkillId;
    let or = oracles(false);
    let (mut st, ids) = world(32, &or);
    let me = ids[6];
    let practised = [
        SkillId::CRAFT,
        SkillId::ATTENTION,
        SkillId::STEALTH,
        SkillId::DECEPTION,
        SkillId::INSIGHT,
        SkillId::WRESTLING,
    ];
    st.people
        .get_mut(me)
        .expect("me")
        .mind
        .today
        .extend(practised.map(|s| (s, 400.0)));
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
    assert!(p.mind.today.is_empty());
    for (s, _) in gains {
        assert!(p.mind.hours.contains_key(&s));
    }
}

/// spec-world:WSPEC-10: a person with no place events is not judged (an externally driven
/// worker whose job has no workplace used to be fined as absent every workday).
#[test]
pub(super) fn wspec10_no_place_events_means_not_judged() {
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
    let day = st.clock_of(me).local(st.now).day;
    let strikes0 = st
        .people
        .get(me)
        .and_then(|p| p.econ.job.as_ref())
        .map(|j| j.strikes);
    let ev = crate::work::judge_day(&mut st, &or, site_a(), day);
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

/// Who did not come is told of in the journal and pays nothing for it: hours he did not work are not owed to him.
#[test]
pub(super) fn s8_an_absence_is_logged_and_costs_its_hours() {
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
    let day = st.clock_of(me).local(st.now).day;
    let ev = crate::work::judge_day(&mut st, &or, site_a(), day);
    assert!(
        ev.iter()
            .any(|e| matches!(e, SimEvent::Attendance { who, arrived: None, .. } if *who == me)),
        "{ev:?}"
    );
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(w)) if matches!(w.event, we_mind::person::work::WorkEvent::Absent { .. }))), "{ev:?}");
    assert!(st.obligations.open_of(me).is_empty());
    let job = st.people.get(me).and_then(|p| p.econ.job.as_ref());
    assert_eq!(job.expect("job").owed_s, 0.0);
}

/// stubs:S13: verbs with no local consequence are not reported as done.
#[test]
pub(super) fn s13_turn_knock_ring_look_out_are_not_silent_successes() {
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
    // A door verb with a local consequence still works. An untouched door is open, so it is closed first.
    for verb in ["close", "open"] {
        let mut r = req(me, verb);
        r.target = Some(we_contracts::actions::TargetRef::Door(
            we_contracts::keys::DoorId(5),
        ));
        let (out, _) = action::run(&mut st, &or, &mut ex, &r, None);
        assert!(out.done, "{verb}: {:?}", out.verdict);
    }
}

/// spec-world:WSPEC-08: soldiers get the gear rows of the site's muster, by index; without a
/// muster model there is a gap and no kit (no stand-in spear).
#[test]
pub(super) fn wspec08_enlisted_kit_comes_from_the_muster() {
    use we_contracts::keys::PolityId;
    let or = oracles(false);
    let (mut st, ids) = world(36, &or);
    let enemy = PolityId(7);
    let soldiers = [ids[0], ids[2]];
    let d = st.clock_of(ids[0]).local(st.now).day;
    let draft = |st: &mut WorldState| {
        for p in soldiers {
            st.society.drafted.insert(
                p,
                crate::law::Drafted {
                    day: d,
                    enemy,
                    country: PolityId(1),
                    site: site_a(),
                },
            );
            let x = st.people.get_mut(p).expect("p");
            x.ext.squad = None;
            x.ext.issued = None;
            x.econ.stock = Default::default();
        }
    };
    // No country facts: gap, no kit.
    draft(&mut st);
    let now = st.now;
    let ev = crate::polity::enlist(&mut st, &or, site_a(), now);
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
        war_year: None,
        food_months: None,
        state: None,
    });
    draft(&mut st);
    crate::polity::enlist(&mut st, &or, site_a(), now);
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
pub(super) fn wb01_an_onscreen_npc_keeps_its_weight_on_its_own_meals() {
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
pub(super) fn wspec04_law_steps_come_from_the_society_chain() {
    use crate::law::{LawStepKind, RawCase};
    use we_contracts::keys::PolityId;
    use we_core::time::Span;
    let or = oracles(false);
    let (mut st, ids) = world(44, &or);
    let (a, b, c) = (ids[0], ids[2], ids[3]);
    let raw = |st: &WorldState| RawCase {
        witnesses: vec![c],
        ..RawCase::new(
            st.now,
            we_contracts::effect::OffenceKind::Stole,
            a,
            Some(b),
            site_a(),
        )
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
    // Ten guards: the report walks the Clark-Evans distance in the settled area of all its people, named or not.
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
        war_year: None,
        food_months: None,
        state: None,
    });
    let r = raw(&st);
    crate::law::record_offence(&mut st, r).expect("an offence");
    crate::law::take_new(&mut st);
    let case = st.society.cases[1].clone();
    let area_m2 = we_environ::consts::settlement_area_km2(
        st.sites.get(site_a()).expect("a").population as f64,
    ) * 1.0e6;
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
    // The report reaches the guard: both tellers know the deed as told, and the actor (still here) is detained and
    // knows it.
    let at = st.now + Span::minutes(5);
    let day = st.clock_of(a).local(at).day;
    let ev = crate::law::step(&mut st, &or, site_a(), day, at);
    assert!(
        ev.iter()
            .any(|e| matches!(e, SimEvent::Law { case: 2, step } if step == "report")),
        "{ev:?}"
    );
    let fact = we_contracts::keys::FactId::new(crate::law::deed_key(&case.raw)).expect("fact");
    for t in [b, c] {
        assert!(
            st.knowledge.belief(ActorId::Person(t), &fact, at).is_some(),
            "teller {t:?} learned the report"
        );
    }
    // The report goes to the guard and the guard comes back: not a minute before that is he held.
    let comes = case.raw.at + after(LawStepKind::Guard).expect("a way");
    crate::law::step(&mut st, &or, site_a(), day, comes + Span::minutes(-1));
    assert!(!st.society.cases[1].held, "the guard is on his way");
    let at = comes;
    crate::law::step(&mut st, &or, site_a(), day, at);
    let slug = we_perception::knowledge::PersonRef::actor(ActorId::Person(a)).slug();
    let custody = we_contracts::keys::FactId::new(format!("about.{slug}.custody")).expect("fact");
    assert_eq!(
        st.knowledge
            .belief(ActorId::Person(a), &custody, at)
            .map(|b| b.value.clone()),
        Some(we_perception::knowledge::Value::text("held"))
    );
    assert!(st.society.cases[1].held, "detained by the guard");
}

/// The money of a sentence comes out of the purse the offender lives from, his own cash first: a compensation goes to
/// the victim or to his next of kin, a fine and what nobody is left to take go to the country.
#[test]
pub(super) fn a_wergild_is_paid_from_the_purse_to_the_victim_or_his_kin() {
    use crate::law::{LawCase, RawCase};
    use we_contracts::effect::OffenceKind;
    use we_contracts::keys::PolityId;
    use we_mind::events::MindEvent;
    use we_society::culture::LawCode;
    enum Victim {
        Alive,
        DeadWithSon,
        DeadAlone,
        Father,
    }
    let mut or = oracles(false);
    or.cfg.fine_permille = Some(100);
    let country = Party::Polity(PolityId(1));
    // (victim, code, the son's cash, the father's, that of the third man, what the country gets)
    let rows: [(Victim, LawCode, i64, i64, i64, &[i64]); 5] = [
        (Victim::Alive, LawCode::Custom, 0, 918, 107, &[]),
        (Victim::DeadWithSon, LawCode::Custom, 0, 918, 107, &[]),
        (Victim::DeadAlone, LawCode::Custom, 0, 918, 5, &[20, 82]),
        (Victim::Alive, LawCode::Written, 0, 918, 5, &[20, 82]),
        (Victim::Father, LawCode::Custom, 18, 1002, 5, &[]),
    ];
    for (n, (victim, code, son_cash, father_cash, third_cash, to_country)) in
        rows.into_iter().enumerate()
    {
        let (mut st, ids) = world(47, &or);
        let (father, third, dead, son) = (ids[0], ids[2], ids[3], ids[4]);
        let now = st.now;
        let today = st.clock_of(son).local(now).day;
        {
            let s = st.sites.get_mut(site_a()).expect("a");
            s.law_code = Some(code);
            s.polity = Some(PolityId(1));
        }
        let home = PlaceId(900);
        for (pid, cash) in [(father, 1000), (son, 20), (third, 5)] {
            let p = st.people.get_mut(pid).expect("p");
            p.econ.wallet.cash = Money(cash);
            if pid != third {
                p.ext.home = Some(home);
            }
        }
        {
            let p = st.people.get_mut(son).expect("son");
            p.core.relation = Some(Relation::Son);
            p.core.head = Some(father);
        }
        let who = match victim {
            Victim::Alive => third,
            Victim::Father => father,
            Victim::DeadWithSon | Victim::DeadAlone => {
                let p = st.people.get_mut(dead).expect("dead");
                (p.core.alive, p.core.head, p.core.relation) = (false, None, None);
                if matches!(victim, Victim::DeadWithSon) {
                    let p = st.people.get_mut(third).expect("his son");
                    (p.core.head, p.core.relation) = (Some(dead), Some(Relation::Son));
                }
                dead
            }
        };
        if matches!(victim, Victim::DeadAlone) {
            assert_eq!(
                crate::kin::next_of_kin(&st, dead, Some(son)),
                None,
                "nobody is his kin"
            );
        }
        assert_eq!(crate::household::purse_head(&st, son), Some(father));
        let raw = RawCase::new(now, OffenceKind::Wounded, son, Some(who), site_a());
        st.society.cases.push(LawCase {
            held: true,
            held_day: Some(LocalDay(today.0 - 1)),
            ..LawCase::new(1, raw, Vec::new())
        });
        st.society
            .captives
            .insert(son, crate::law::law_custody(son, now));

        let ev = crate::law::step(&mut st, &or, site_a(), today, now);
        let cash = |p: PersonId| st.people.get(p).expect("p").econ.wallet.cash.0;
        assert_eq!(
            (cash(son), cash(father), cash(third)),
            (son_cash, father_cash, third_cash),
            "row {n}: {ev:?}"
        );
        let mut got: Vec<i64> = ev
            .iter()
            .filter_map(|e| match e {
                SimEvent::Mind(MindEvent::Transfer(t)) if t.to == country => Some(t.amount),
                _ => None,
            })
            .collect();
        got.sort_unstable();
        assert_eq!(got, to_country, "row {n}: {ev:?}");
        let case = &st.society.cases[0];
        assert!(case.closed, "row {n}");
        assert_eq!(
            case.fine,
            Some(Money(if matches!(victim, Victim::Father) {
                2
            } else {
                102
            })),
            "row {n}"
        );
        assert!(!crate::law::in_custody(&st, son), "row {n}: he is free");
    }
}

/// spec-mind-perc:F10 and requests:REQ-LINKS-11 (births): a newborn is named through the kin-aware
/// `NameService::person_name` (a patronymic from the real father's given name, the father's line as
/// surname, shared with the father) and its body inherits from the recorded parents.
#[test]
pub(super) fn f10_a_newborn_is_named_and_built_from_its_parents() {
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
    let d = first_day(&st, site_a());
    let at = day_end(&st, site_a(), d);
    let conceived = at.saturating_add(we_core::time::Span::std_days(-280));
    st.people.get_mut(mother).expect("mother").ext.maternity =
        Some(crate::state::Maternity::Pregnant {
            father,
            conceived,
            due: at,
        });
    let ev = crate::vital::births(&mut st, &or, site_a(), at);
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
    let people = crate::life::population_of(
        st.seed,
        st.sites.get(site_a()).expect("a"),
        &crate::life::PersonKind::human(),
        None,
    );
    let with = we_body::profile::make_profile(
        st.seed,
        child,
        0.0,
        Some(sex),
        None,
        false,
        &people,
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
        &people,
        &[],
        &or.body,
    )
    .expect("profile");
    assert_eq!(prof.cm, with.cm);
    assert_ne!(prof.cm, without.cm, "the parents shape the body");
    // The name: a patronymic and the father's family name.
    let rec = crate::vital::name_record(&st, &or, site_a(), child, sex)
        .expect("a name")
        .1;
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
            .expect("a name")
            .1;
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
    .expect("a name")
    .1;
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
pub(super) fn wspec09_the_body_follows_the_weather_within_the_day() {
    use we_core::time::Span;
    let probe = oracles(false);
    let (st0, ids) = world(48, &probe);
    let d = first_day(&st0, site_a()) + 1;
    let at = day_end(&st0, site_a(), d);
    let len = st0.sites.get(site_a()).expect("a").local_day.len;
    let start = at.saturating_add(-len);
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
        // The body he dresses in the morning.
        let morning = (st.people.get(ids[0]))
            .and_then(|p| p.body.clone())
            .expect("body");
        crate::daily::DailySystem::Bodies.run(&mut st, &or, site_a(), LocalDay(d), at);
        let s = st.sites.get(site_a()).expect("a");
        let slices =
            crate::sky::shelter_slices(&or, s.lat, s.lon, len, at - len, at, crate::sky::HEARTH)
                .expect("slices");
        let b = st
            .people
            .get(ids[0])
            .and_then(|p| p.body.clone())
            .expect("body");
        (b, slices, morning)
    };
    let (calm, calm_slices, morning) = run(16.0);
    let (hot, hot_slices, _) = run(40.0);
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
        let mut or = oracles(false);
        or.weather = Some(Arc::new(HotHours {
            base: 16.0,
            hot,
            from,
            to,
        }));
        crate::sky::shelter_at(&or, 45.0, 10.0, len, at, crate::sky::HEARTH).and_then(|e| e.air_c)
    };
    assert_eq!(mean(16.0), mean(40.0));
    // The body lived the hot hours: at the end of the day the room is still warmer than on the
    // calm day, and the person is dressed lighter for it (one step in the mean room dressed both
    // alike, for the same 16 C).
    let end = air(hot_slices.last().expect("last"));
    assert!(end > 16.5, "the house still holds the heat: {end}");
    let (cc, ch) = (calm.clothing.clo, hot.clothing.clo);
    // Dressed for the 16 C of the room by his own flesh and the heat it makes at rest (`clothes::asks`), which the books of
    // his body change within the day (`needs`).
    let dressed = |b: &we_body::body::Body| {
        let wind = crate::sky::INDOOR_WIND_M_S;
        crate::sky::clo_for(&b.shell(), 16.0, b.heat_w_m2(1.0), wind, 1.0)
    };
    let (a, z) = (dressed(&morning), dressed(&calm));
    assert!(
        (a - z).abs() < 0.1,
        "one day changes him little: {a} to {z}"
    );
    assert!((a.min(z)..=a.max(z)).contains(&cc), "calm {cc}, {a} to {z}");
    assert!(
        ch < cc - 0.01,
        "clothing calm {cc:.3} clo, after the hot hours {ch:.3} clo"
    );
}

/// life:WB-12 (a): the purse split counts what the member receives earlier in the same batch as
/// its own. Who buys soap (paid from the head) and uses it up uses his own, not that of the head, who
/// never had it.
#[test]
pub(super) fn wb12_the_purse_split_counts_goods_received_in_the_batch() {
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
    let gro = we_mind::person::money::good(we_mind::person::money::goods::SOAP);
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
pub(super) fn wb12_a_jobless_dependent_lives_a_background_economy_off_screen() {
    use we_core::sched::Lod;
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
    // Eight portions of its own.
    let larder = we_contracts::effect::FoodAt::Of(Party::Person(child));
    crate::larder::stock(&mut st, larder, &[("portion", 3.2)]);
    let food = crate::larder::kcal_in;
    let (child_food0, head_cash0) = (
        food(&st, child),
        st.people.get(head).expect("h").econ.wallet.cash.0,
    );
    assert!(
        child_food0 > 0.0,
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
    // It makes up what it was owed at the start by more meals, and then eats as often as its body asks for.
    assert!(
        days.iter().all(|m| *m >= 3) && days.iter().skip(4).all(|m| *m == 3),
        "fed from its larder, then the purse: {days:?}"
    );
    assert!(
        !ev.iter()
            .any(|e| matches!(e, SimEvent::Gap { code } if code.contains("economy"))),
        "every day's batch is payable"
    );
    // Its own larder (8 meals) cannot feed it for 10 days: the rest came from the purse.
    assert!(
        food(&st, child) < child_food0,
        "the dependent's larder is eaten, never refilled for free"
    );
    assert!(
        st.people.get(head).expect("h").econ.wallet.cash.0 < head_cash0,
        "the head's purse pays the dependent's groceries"
    );
    assert_eq!(st.people.get(child).expect("c").econ.wallet.cash, Money(0));
}
