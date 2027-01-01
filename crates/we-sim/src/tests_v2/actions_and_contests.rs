//! Tests of talk, rent, sleep, effort, contests, meals, body weight, roads to roles, the NPC view, flight home and a refused background day.

use super::*;
use std::collections::BTreeMap;
use we_contracts::effect::{FactRef, FoodAt, KnowSource};
use we_contracts::keys::FactId;
use we_contracts::scales::MemorySource;
use we_mind::events::MindEvent;
use we_mind::person::exchange::What;

/// What is said about the well.
fn well(water: bool) -> FactRef {
    FactRef {
        fact: FactId::new("well.water").expect("a fact"),
        value: we_contracts::simple::SimpleValue::of(&serde_json::json!(water)).expect("simple"),
        topic: None,
    }
}

/// `who` sees that there is water in the well. Who lies says something else than he knows.
fn sees_the_well(st: &mut WorldState, or: &WorldOracles, who: PersonId) {
    let now = st.now;
    crate::effects::apply_effects(
        st,
        or,
        &[Effect::Learn {
            who,
            fact: well(true),
            source: KnowSource {
                kind: MemorySource::Seen,
                from: None,
            },
        }],
        None,
        now,
    )
    .expect("he has seen the well");
}

/// life:WB-01: a body fed by the off-screen ration keeps its weight within 2 kg over 365
/// standard days, on short, standard and long local days, resting or lightly active.
#[test]
pub(super) fn wb01_a_fed_adult_keeps_its_weight_over_a_standard_year() {
    use we_body::body::{Body, BodyAction, StepCtx};
    let or = WorldOracles::bare();
    for day_min in [1130u32, 1440, 1706] {
        for met in [None, Some(1.3)] {
            let ctx = StepCtx {
                day_min: f64::from(day_min),
                local_min: 0.0,
            };
            let seed = we_core::id::WorldSeed(3);
            let pid = PersonId(1);
            let prof = we_body::profile::make_profile(
                seed,
                pid,
                30.0,
                Some(we_contracts::scales::Sex::Male),
                None,
                false,
                &we_body::profile::PopulationParams::default(),
                &[],
                &or.body,
            )
            .expect("profile");
            let mut b = Body::new(
                ActorId::Person(pid),
                seed,
                prof,
                Instant::at_minute(0),
                &ctx,
                &or.body,
            )
            .expect("body");
            let kg0 = b.needs.reserves.kg;
            let days = (365.0 * 1440.0 / f64::from(day_min)).ceil() as i64;
            let env = we_contracts::body::BodyEnv::default();
            for _ in 0..days {
                crate::daily::ration(
                    &mut b,
                    &or.cfg,
                    &or.body,
                    f64::from(day_min),
                    met,
                    None,
                    f64::from(day_min),
                );
                let mut sink = Vec::new();
                b.step(
                    f64::from(day_min) * 60.0,
                    &env,
                    &BodyAction {
                        met,
                        ..BodyAction::default()
                    },
                    &ctx,
                    &or.body,
                    &mut sink,
                );
                assert!(b.vit.alive, "day_min {day_min} met {met:?}");
            }
            let kg = b.needs.reserves.kg;
            assert!(
                (kg - kg0).abs() <= 2.0,
                "day_min {day_min} met {met:?}: {kg0:.1} -> {kg:.1} kg"
            );
        }
    }
}

pub(super) fn place(st: &mut WorldState, or: &WorldOracles, pid: PersonId, at: PlaceId) {
    let now = st.now;
    crate::effects::apply_effects(
        st,
        or,
        &[Effect::Move {
            who: ActorId::Person(pid),
            to: Location {
                place: at,
                pos: None,
            },
        }],
        None,
        now,
    )
    .expect("move");
}

/// stubs:S11 + F12: a talk logs its tie changes, and a kin tie starts from its kin base.
#[test]
pub(super) fn s11_talk_logs_tie_changes_from_the_kin_base() {
    let or = oracles(false);
    let (mut st, ids) = world(21, &or);
    let (head, mother) = (ids[0], ids[1]);
    // No tie stored yet between the two (as for kin met for the first time).
    for (a, b) in [(head, mother), (mother, head)] {
        if let Some(row) = st.ties.0.get_mut(&a) {
            row.remove(&b);
        }
    }
    let r = we_contracts::actions::ActionRequest {
        target: Some(we_contracts::actions::TargetRef::Actor(ActorId::Person(
            mother,
        ))),
        ..req(head, "talk")
    };
    let (out, ev) = action::run(&mut st, &or, &mut NoExecutor, &r, None);
    assert!(out.done, "{:?}", out.verdict);
    let changes: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            SimEvent::Mind(we_mind::events::MindEvent::TieChanged(t)) => Some(t.change),
            _ => None,
        })
        .collect();
    assert!(
        changes.iter().any(|c| c.a == head && c.b == mother),
        "{changes:?}"
    );
    assert!(
        changes.iter().any(|c| c.a == mother && c.b == head),
        "{changes:?}"
    );
    // The head-mother kin base is (35, 35) (`kin_bases_cover_household_kin_only`): +2 close from it.
    let close = st.ties.get(head, mother).expect("tie").close;
    assert_eq!(close, 37);
}

/// stubs:S11 (the same ordering for rent): a refused batch leaves no state change of the handler.
#[test]
pub(super) fn s11_rent_is_not_marked_paid_when_the_payment_fails() {
    let or = oracles(false);
    let (mut st, ids) = world(22, &or);
    let me = ids[2];
    let today = st.clock_of(me).local(st.now).day;
    {
        let p = st.people.get_mut(me).expect("me");
        p.econ.wallet.cash = Money(10_000);
        // A landlord no store knows: the router refuses the payment.
        p.econ.home = Some(we_mind::person::money::Home {
            place: None,
            housing: we_mind::person::money::Housing::Rented,
            rent: Money(50),
            paid_to: LocalDay(today.0 - 3),
            landlord: Party::Person(PersonId(987_654_321)),
        });
    }
    let before = st.people.get(me).expect("me").econ.home.clone();
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(me, "pay_rent"), None);
    assert!(!out.done, "the payment to an unknown landlord fails");
    assert_eq!(
        st.people.get(me).expect("me").econ.home,
        before,
        "rent not marked paid"
    );
}

/// spec-mind-perc:F2: sleep makes the hours of the day last and reports the gains.
#[test]
pub(super) fn f2_sleep_grows_marked_skills() {
    let or = oracles(false);
    let (mut st, ids) = world(23, &or);
    let me = ids[3];
    use we_core::scale::SkillId;
    let marked = [
        SkillId::CRAFT,
        SkillId::ATTENTION,
        SkillId::STEALTH,
        SkillId::DECEPTION,
        SkillId::INSIGHT,
        SkillId::WRESTLING,
    ];
    let hours = marked.map(|s| (s, 400.0));
    st.people.get_mut(me).expect("me").mind.today.extend(hours);
    let (out, ev) = action::run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), None);
    assert!(out.done, "{:?}", out.verdict);
    let p = st.people.get(me).expect("me");
    assert!(p.mind.today.is_empty(), "the hours of the day are kept");
    let gains: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            SimEvent::Mind(we_mind::events::MindEvent::SkillGained(g)) => Some((g.skill, g.gain)),
            _ => None,
        })
        .collect();
    assert!(!gains.is_empty(), "six practised skills, none grew");
    for (s, g) in gains {
        assert!(g > 0 && p.mind.hours.contains_key(&s));
    }
}

/// spec-world:WSPEC-02: a contest verb is decided by its p6 contest rule; a lie that is seen
/// through is not done, and the listener remembers it.
#[test]
pub(super) fn wspec02_a_lie_seen_through_is_not_done() {
    let or = oracles(false);
    let (mut st, ids) = world(24, &or);
    let (me, other) = (ids[2], ids[1]);
    sees_the_well(&mut st, &or, me);
    let (mut lost, mut remembered) = (0, 0);
    for i in 0..6 {
        // Each try is the first lie this listener hears.
        st.marks.lies.clear();
        let mut r = with_args(
            req(me, "lie"),
            serde_json::json!({"plausibility": -40, "evidence": 40, "claim": well(false)}),
        );
        r.versus = Some(ActorId::Person(other));
        r.key = format!("lie{i}");
        let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &r, None);
        assert!(out.n > 0);
        if !out.done {
            lost += 1;
            assert_eq!(
                out.verdict.reason.as_ref().map(|c| c.as_str()),
                Some("seen_through")
            );
            remembered += usize::from(st.marks.lies.iter().any(|l| !l.believed));
        }
    }
    assert!(
        lost >= 5,
        "an implausible lie against all the evidence was believed {} of 6 times",
        6 - lost
    );
    assert_eq!(remembered, lost, "each lie seen through is recorded");
}

/// The check record, the degrees and the consequence (effects, failure reason) of one contest action,
/// next to the contest recomputed from the same sheets and the same dice key.
pub(super) fn contest_matches_its_record(
    st: &mut WorldState,
    or: &WorldOracles,
    verb: &str,
    me: PersonId,
    other: PersonId,
    key: String,
) -> (Option<we_core::scale::Degree>, bool) {
    use we_checks::resolve::{act_key, Role};
    use we_checks::{DiceScope, DiceSource};
    // Non-zero and unequal: a lie that drops or swaps them is not the contest recomputed below.
    let (plausibility, evidence) = (15.0, 30.0);
    // Only a lie has arguments; those of another verb would be refused.
    let args = if verb == "lie" {
        serde_json::json!({"plausibility": plausibility, "evidence": evidence, "claim": well(false)})
    } else {
        serde_json::json!({})
    };
    let mut r = with_args(req(me, verb), args);
    r.versus = Some(ActorId::Person(other));
    r.key = key;
    // Each try is the first lie this listener hears.
    st.marks.lies.clear();
    let start = st.now.max(Instant::at_minute(
        st.people.get(me).expect("me").plan.busy_until,
    ));
    // The sheets are those of bodies that have lived up to the act, as the act reads them.
    crate::daily::ready_to_act(st, or, me, start);
    crate::daily::catch_up_person(st, or, other, start);
    let mine = action::sheet_of(st, or, me, start)
        .expect("my sheet")
        .expect("a body");
    let theirs = action::sheet_of(st, or, other, start)
        .expect("their sheet")
        .expect("a body");
    let (out, ev) = action::run(st, or, &mut NoExecutor, &r, None);
    assert!(out.n > 0, "{verb}: {:?}", out.verdict);
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let roll = act_key(out.n, Role::Actor).expect("a numbered action");
    let (own, versus, won) = match verb {
        "hide" => {
            let c = or
                .judge
                .stealth_vs_attention(&mine, &theirs, &dice, &roll, None, false, None, None)
                .expect("hide");
            assert!(c.seek.is_none(), "passive attention does not roll");
            (Some(c.hide.degree()), None, !c.detected)
        }
        "lie" => {
            let c = or
                .judge
                .lie_vs_insight(&mine, &theirs, &dice, &roll, plausibility, evidence)
                .expect("lie");
            assert!(c.barrier.is_none(), "{:?}", c.barrier);
            (
                c.lie.map(|x| x.degree()),
                c.probe.map(|x| x.degree()),
                c.believed,
            )
        }
        "wrestle" => {
            let c = or
                .judge
                .force_vs_force(&mine, &theirs, &dice, &roll)
                .expect("wrestle");
            assert_eq!(c.auto, c.a_check.is_none());
            (
                c.a_check.map(|x| x.degree()),
                c.b_check.map(|x| x.degree()),
                c.a_wins,
            )
        }
        _ => panic!("not a contest verb: {verb}"),
    };
    let check = out.check.as_ref().expect("check record");
    let recorded = |k: &str| check.get(k).and_then(|v| v.get().as_i64());
    let n = out.n;
    assert_eq!(
        check.get("won").and_then(|v| v.get().as_bool()),
        Some(won),
        "{verb} {n}: won"
    );
    assert_eq!(out.done, won, "{verb} {n}: {:?}", out.verdict);
    // What the contest did: the effects and the reason of a loss. A lost hide ends the hidden mark and
    // a listener knows it was lied to; a lost wrestle leaves no effect.
    let (me, other) = (ActorId::Person(me), ActorId::Person(other));
    let (effect, lost_reason) = match verb {
        "hide" => (
            Some(Effect::Hidden {
                who: me,
                from: Some(other),
                hidden: won,
            }),
            "detected",
        ),
        "lie" => (
            Some(Effect::Lie {
                speaker: me,
                listener: other,
                believed: won,
                claim: well(false),
            }),
            "seen_through",
        ),
        "wrestle" => (
            won.then_some(Effect::Grab {
                who: me,
                target: other,
                on: true,
            }),
            "overpowered",
        ),
        _ => panic!("not a contest verb: {verb}"),
    };
    // The pipeline adds one Time effect to every action.
    let did: Vec<&Effect> = out
        .effects
        .iter()
        .filter(|e| !matches!(e, Effect::Time { .. }))
        .collect();
    assert_eq!(
        did,
        effect.iter().collect::<Vec<_>>(),
        "{verb} {n}: effects, won {won}"
    );
    assert_eq!(
        out.verdict.reason.as_ref().map(|c| c.as_str()),
        (!won).then_some(lost_reason),
        "{verb} {n}: reason"
    );
    assert_eq!(out.degree, own, "{verb} {n}: degree");
    assert_eq!(
        recorded("degree"),
        own.map(|d| i64::from(d.value())),
        "{verb} {n}: recorded degree"
    );
    assert_eq!(check.contains_key("degree"), own.is_some());
    assert_eq!(
        recorded("versus_degree"),
        versus.map(|d| i64::from(d.value())),
        "{verb} {n}: versus degree"
    );
    assert_eq!(check.contains_key("versus_degree"), versus.is_some());
    let logged = ev.iter().find_map(|e| match e {
        SimEvent::Action {
            n: k,
            degree,
            check,
            versus,
            ..
        } if *k == n => Some((*degree, check.clone(), *versus)),
        _ => None,
    });
    assert_eq!(
        logged,
        Some((own, out.check.clone(), Some(other))),
        "{verb} {n}: logged degree, record and opponent"
    );
    (own, won)
}

/// C6 / stubs:S19: the record of a contest verb (won, both degrees) is the contest that decided it
/// (w1 3.7.1 step 5), not a second, independent opposed roll, and its effects and failure reason
/// follow from that contest.
#[test]
pub(super) fn c6_a_contest_verb_records_the_contest_that_decided_it() {
    use we_core::scale::SkillId;
    let or = oracles(false);
    let (mut st, ids) = world(27, &or);
    let (me, other) = (ids[2], ids[1]);
    crate::tests::skilled(
        &mut st,
        me,
        &[
            (SkillId::STEALTH, 60),
            (SkillId::DECEPTION, 60),
            (SkillId::WRESTLING, 50),
        ],
    );
    crate::tests::skilled(
        &mut st,
        other,
        &[
            (SkillId::ATTENTION, 40),
            (SkillId::INSIGHT, 40),
            (SkillId::WRESTLING, 50),
        ],
    );
    sees_the_well(&mut st, &or, me);
    for verb in ["lie", "wrestle", "hide"] {
        let mut wins = 0;
        for i in 0..60 {
            let (own, won) =
                contest_matches_its_record(&mut st, &or, verb, me, other, format!("{verb}{i}"));
            assert!(own.is_some(), "{verb}: two adults roll");
            wins += usize::from(won);
        }
        assert!(
            wins > 0 && wins < 60,
            "{verb}: both outcomes occur: {wins} of 60 won"
        );
    }
}

/// C6: a force contest decided by physics (p6 3.13, ratio of 8 or more) has no degrees to record.
#[test]
pub(super) fn c6_a_force_contest_without_dice_records_no_degree() {
    let or = oracles(false);
    let (mut st, ids) = world(28, &or);
    let mut init = crate::state::PersonInit::new("baby", site_a());
    init.age = Some(0.5);
    let (baby, _) = st.add_person(&or, init).expect("baby");
    let (own, won) = contest_matches_its_record(
        &mut st,
        &or,
        "wrestle",
        ids[2],
        baby,
        "grab_baby".to_string(),
    );
    assert_eq!(own, None, "no dice were rolled");
    assert!(won, "an adult holds a baby");
}

/// C6: a lie to a listener who cannot understand it is no contest (p6 3.13 speech barrier): the action
/// fails, and its record names the skill but neither a degree nor a winner.
#[test]
pub(super) fn c6_a_lie_that_is_not_understood_records_no_contest() {
    use we_checks::contests::{speech_barrier, Barrier};
    let or = oracles(false);
    let (mut st, ids) = world(29, &or);
    let me = ids[2];
    let mut init = crate::state::PersonInit::new("baby", site_a());
    init.age = Some(0.5);
    let (baby, _) = st.add_person(&or, init).expect("baby");
    let mine = action::sheet_of(&st, &or, me, st.now)
        .expect("my sheet")
        .expect("a body");
    let theirs = action::sheet_of(&st, &or, baby, st.now)
        .expect("the baby's sheet")
        .expect("a body");
    assert_eq!(
        speech_barrier(&mine, &theirs),
        Some(Barrier::ListenerCannotUnderstand)
    );
    sees_the_well(&mut st, &or, me);
    let mut r = with_args(
        req(me, "lie"),
        serde_json::json!({"plausibility": 40, "evidence": 0, "claim": well(false)}),
    );
    r.versus = Some(ActorId::Person(baby));
    let (out, ev) = action::run(&mut st, &or, &mut NoExecutor, &r, None);
    assert!(out.n > 0, "the lie was told: {:?}", out.verdict);
    assert!(!out.done);
    assert_eq!(
        out.verdict.reason.as_ref().map(|c| c.as_str()),
        Some("not_understood")
    );
    assert_eq!(out.degree, None, "no dice were rolled");
    let check = out.check.as_ref().expect("check record");
    assert_eq!(
        check.keys().map(String::as_str).collect::<Vec<_>>(),
        ["skill"],
        "no degree and no winner"
    );
    assert!(out.effects.is_empty(), "{:?}", out.effects);
    assert!(
        st.marks.lies.is_empty(),
        "a lie that was not understood is not remembered"
    );
    assert!(
        ev.iter().any(
            |e| matches!(e, SimEvent::Action { n, done: false, degree: None, .. } if *n == out.n)
        ),
        "{ev:?}"
    );
}

/// life:WB-02 (a): an on-screen NPC with no food and no money is not fed for free. In a village where nobody has either, he
/// goes hungry.
#[test]
pub(super) fn wb02_an_onscreen_npc_without_food_or_money_goes_hungry() {
    let or = oracles(true);
    let (mut st, ids) = world(25, &or);
    let me = ids[3];
    // Food lies in the larder; what stands in the stock are his clothes.
    for pid in st.residents(site_a()) {
        let p = st.people.get_mut(pid).expect("p");
        p.econ.wallet.cash = Money(0);
        p.econ.larder = Default::default();
        p.econ.job = None;
    }
    let kg0 = st
        .people
        .get(me)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .needs
        .reserves
        .kg;
    let ev =
        crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 8).expect("advance");
    let acted = ev.iter().filter(|e| matches!(e, SimEvent::Action { actor, done: true, .. } if *actor == ActorId::Person(me))).count();
    assert!(acted > 0, "the NPC lived on screen");
    let ate = ev.iter().any(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(me) && verb.as_str() == "eat"));
    assert!(!ate, "nothing to eat");
    let b = st
        .people
        .get(me)
        .and_then(|p| p.body.as_ref())
        .expect("body");
    assert!(
        b.needs.reserves.kg < kg0 - 0.3,
        "{kg0:.2} -> {:.2} kg",
        b.needs.reserves.kg
    );
}

/// life:WB-02 (a): who has no food and no money lives by those of his settlement who have more than they need, and they pay
/// for it: all he eats came to him out of a larder or off the stall, and all he spends was given to him.
#[test]
pub(super) fn wb02_what_the_poor_eats_was_given_and_paid_for() {
    let or = oracles(true);
    let (mut st, ids) = world(25, &or);
    let me = ids[3];
    {
        let p = st.people.get_mut(me).expect("me");
        p.econ.wallet.cash = Money(0);
        p.econ.larder = Default::default();
        p.econ.job = None;
    }
    let ev =
        crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 8).expect("advance");
    let own = Party::Person(me);
    // Grams he got and ate, by food; coin given to him and spent.
    let mut food: BTreeMap<_, (i64, i64)> = BTreeMap::new();
    let (mut given, mut spent, mut bought) = (0, 0, false);
    for e in &ev {
        match e {
            SimEvent::Applied { effect, .. } => {
                let Effect::Food {
                    from,
                    to,
                    spec,
                    grams,
                } = &**effect
                else {
                    continue;
                };
                let row = food.entry(spec.clone()).or_default();
                if *to == FoodAt::Of(own) {
                    row.0 += i64::from(*grams);
                    bought |= matches!(from, FoodAt::Market(_));
                    assert!(matches!(from, FoodAt::Market(_) | FoodAt::Of(_)), "{e:?}");
                } else if *from == FoodAt::Of(own) {
                    row.1 += i64::from(*grams);
                }
            }
            SimEvent::Mind(MindEvent::Transfer(t)) if t.what == What::Cash => {
                if t.to == own {
                    assert!(matches!(t.from, Party::Person(_)), "{t:?}");
                    given += t.amount;
                } else if t.from == own {
                    spent += t.amount;
                }
            }
            _ => {}
        }
    }
    let ate: i64 = food.values().map(|g| g.1).sum();
    assert!(ate > 0, "nobody gave him anything");
    for (spec, (got, eaten)) in &food {
        assert!(
            eaten <= got,
            "{spec:?}: ate {eaten} g of {got} g he was given"
        );
    }
    assert!(!bought || spent > 0, "food off the stall for nothing");
    assert_eq!(
        st.people.get(me).expect("me").econ.wallet.cash.0,
        given - spent
    );
}

/// life:WB-02 (b): a dependent with nothing of its own eats from the household purse.
#[test]
pub(super) fn wb02_a_dependent_eats_from_the_household_purse() {
    let or = oracles(true);
    let (mut st, ids) = world(26, &or);
    let (head, child) = (ids[0], ids[4]);
    let home = PlaceId(900);
    for (pid, cash) in [(head, 50_000), (child, 0)] {
        let p = st.people.get_mut(pid).expect("p");
        p.ext.home = Some(home);
        p.econ.wallet.cash = Money(cash);
        if pid == child {
            p.core.relation = Some(Relation::Son);
            p.core.head = Some(head);
            p.econ.stock = Default::default();
            p.econ.job = None;
        }
    }
    place(&mut st, &or, head, home);
    place(&mut st, &or, child, home);
    assert_eq!(crate::household::purse_head(&st, child), Some(head));
    assert_eq!(st.people.get(child).expect("c").control, ControlKind::Npc);
    let ev =
        crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 6).expect("advance");
    let meals = ev.iter().filter(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(child) && verb.as_str() == "eat")).count();
    assert!(meals > 0, "the dependent never ate");
    assert!(st.people.get(child).expect("c").econ.wallet.cash.0 >= 0);
}

/// spec-world:WSPEC-06: a role pays the road to where it is done before its request runs.
#[test]
pub(super) fn wspec06_roles_pay_their_road() {
    use we_mind::agency::schedule::Role;
    struct Road(f64);
    impl crate::oracles::RoadOracle for Road {
        fn road_minutes(
            &self,
            _: SiteId,
            _: PlaceId,
            _: PlaceId,
            _: &crate::oracles::WalkPace,
        ) -> Option<f64> {
            Some(self.0)
        }
    }
    let mut or = oracles(false);
    or.roads = Some(Arc::new(Road(17.4)));
    let (mut st, ids) = world(27, &or);
    let me = ids[0];
    let (home, work) = (PlaceId(71), PlaceId(70));
    st.people.get_mut(me).expect("me").ext.home = Some(home);
    st.people
        .get_mut(me)
        .and_then(|p| p.econ.job.as_mut())
        .expect("a cook has a job")
        .place = Some(work);
    place(&mut st, &or, me, home);
    assert_eq!(
        crate::agents::role_road_minutes(&st, &or, me, Role::Work, st.now),
        18
    );
    assert_eq!(
        crate::agents::role_road_minutes(&st, &or, me, Role::Sleep, st.now),
        0,
        "already home"
    );
    place(&mut st, &or, me, work);
    assert_eq!(
        crate::agents::role_road_minutes(&st, &or, me, Role::Work, st.now),
        0,
        "already at work"
    );
    assert_eq!(
        crate::agents::role_road_minutes(&st, &or, me, Role::Sleep, st.now),
        18
    );
    assert_eq!(
        crate::agents::role_road_minutes(&st, &or, me, Role::Drink, st.now),
        0,
        "drinks where it stands"
    );
}

/// spec-mind-perc:F3 + F4: the NPC view has personality, decayed fear and how it regards its partners.
#[test]
pub(super) fn f3_f4_the_npc_view_has_traits_decayed_fear_and_closeness() {
    let or = oracles(false);
    let (mut st, ids) = world(28, &or);
    let me = ids[0];
    let pm = st.now.minute().0;
    st.people.get_mut(me).expect("me").mind.fear = we_mind::mind::morale::FearAnchor {
        m: pm - 600,
        v: 80.0,
    };
    let actors = crate::agents::actors(&st, None);
    let v = crate::agents::agent_view(&st, &or, &actors, me, pm);
    assert_eq!(v.traits, Some(st.traits(me)));
    assert!(
        v.fear < 1.0,
        "an hour-old fear has decayed (half-life 10 min): {}",
        v.fear
    );
    let fresh = we_mind::mind::morale::FearAnchor { m: pm, v: 80.0 };
    st.people.get_mut(me).expect("me").mind.fear = fresh;
    assert_eq!(
        crate::agents::agent_view(&st, &or, &actors, me, pm).fear,
        80.0
    );
    let stored = st.ties.get(me, ids[1]).expect("genesis tie").close;
    // No grudge, no fear and no memory in a fresh world: the regard is the closeness.
    assert_eq!(
        v.partner_value.get(&ids[1]),
        Some(&i16::from(stored)),
        "closeness to the mother"
    );
    assert_eq!(
        crate::agents::regard(&st, &or, me, ids[1], pm),
        Some(i16::from(stored))
    );
    assert_eq!(
        v.partner_value.len(),
        actors.len()
            - 1
            - actors
                .iter()
                .filter(|a| st.people.get(**a).map(|p| p.core.site) != Some(site_a()))
                .count()
    );
}

/// spec-mind-perc:F4: a frightened NPC away from home flees home.
#[test]
pub(super) fn f4_a_frightened_npc_flees_home() {
    let or = oracles(false);
    let (mut st, ids) = world(29, &or);
    let me = ids[2];
    let (home, street) = (PlaceId(81), PlaceId(80));
    st.people.get_mut(me).expect("me").ext.home = Some(home);
    place(&mut st, &or, me, street);
    let pm = st.now.minute().0;
    {
        let p = st.people.get_mut(me).expect("me");
        p.mind.fear = we_mind::mind::morale::FearAnchor { m: pm, v: 90.0 };
        p.plan.busy_until = pm;
    }
    let now = st.now;
    let (_, ev) = crate::agents::run_npcs(&mut st, &or, &mut NoExecutor, now, 8);
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(me) && verb.as_str() == "flee")), "{ev:?}");
    assert_eq!(st.whereabouts.bound_for(ActorId::Person(me)), Some(home));
}

/// life:WB-01: an action reports the effort it cost.
#[test]
pub(super) fn wb01_actions_report_their_effort() {
    let or = oracles(false);
    let (mut st, ids) = world(30, &or);
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(ids[0], "rest"), None);
    assert!(out.done);
    assert!(out.cost.effort_kcal > 0, "{:?}", out.cost);
}

/// stubs:S14: a background day whose payments are refused leaves the person's books as they were.
#[test]
pub(super) fn s14_refused_background_day_is_rolled_back() {
    let or = oracles(false);
    let (mut st, ids) = world(31, &or);
    let me = ids[5];
    let d = st.clock_of(me).local(st.now).day;
    {
        let p = st.people.get_mut(me).expect("me");
        assert!(p.econ.job.is_some());
        p.econ.wallet.cash = Money(100_000);
        p.econ.home = Some(we_mind::person::money::Home {
            place: None,
            housing: we_mind::person::money::Housing::Rented,
            rent: Money(50),
            paid_to: LocalDay(d.0 - 5),
            landlord: Party::Person(PersonId(987_654_321)),
        });
    }
    let larder = we_contracts::effect::FoodAt::Of(Party::Person(me));
    crate::larder::stock(&mut st, larder, &[("portion", 20.0)]);
    let before = st.people.get(me).expect("me").econ.clone();
    let at = st
        .sites
        .get(site_b())
        .expect("b")
        .clock(st.epoch)
        .day_start(LocalDay(d.0 + 1));
    // The table is laid before the day is paid, as in the pipeline.
    crate::daily::DailySystem::Table.run(&mut st, &or, site_b(), LocalDay(d.0 + 1), at);
    let ev = crate::daily::DailySystem::Economy.run(&mut st, &or, site_b(), LocalDay(d.0 + 1), at);
    assert!(
        ev.iter()
            .any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.daily.economy"))),
        "{ev:?}"
    );
    // His meals are paid by themselves: he ate them from his larder (food-land-stocks-13, -14).
    let mut after = st.people.get(me).expect("me").econ.clone();
    assert!(
        after.larder.kcal(false) < before.larder.kcal(false),
        "his meals stay eaten"
    );
    after.larder = before.larder.clone();
    assert_eq!(after, before, "rent not marked paid, no money moved");
}

/// A request of `a` to talk to `b`.
fn talk_to(a: PersonId, b: PersonId) -> we_contracts::actions::ActionRequest {
    we_contracts::actions::ActionRequest {
        target: Some(we_contracts::actions::TargetRef::Actor(ActorId::Person(b))),
        ..req(a, "talk")
    }
}

/// A watched talk reaches both sides alike: the ties, the need to talk, the memory, the acquaintance and the news.
#[test]
pub(super) fn a_watched_talk_reaches_both() {
    use we_perception::knowledge::refs::{target_key, PersonRef};
    use we_perception::knowledge::{Learn, Value};
    let mut or = oracles(false);
    // The first fact in rank always passes, as it is.
    or.cfg.rumor = we_perception::RumorConfig {
        w_close: 0.0,
        w_importance: 1.0,
        w_novelty: 0.0,
        w_talk: 0.0,
        distort: 0.0,
        ..Default::default()
    };
    let (mut st, ids) = world(21, &or);
    let (a, b) = (ids[2], ids[3]);
    assert!(
        st.ties.get(a, b).is_none() && st.ties.get(b, a).is_none(),
        "strangers"
    );
    let (fact, now) = (FactId::new("town.bridge").expect("key"), st.now);
    st.knowledge
        .learn(
            ActorId::Person(a),
            Learn::new(fact.clone(), Value::text("broken"), now)
                .with_conf(0.9)
                .with_imp(1.0),
        )
        .expect("learnt");
    let key =
        target_key(&fact, &PersonRef::actor(ActorId::Person(a))).expect("a key that may be told");

    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &talk_to(a, b), None);
    assert!(out.done, "{:?}", out.verdict);
    let end = now.minute().0 + i64::from(out.cost.minutes);
    assert_eq!(out.cost.minutes, 30);
    for (x, y) in [(a, b), (b, a)] {
        assert_eq!(
            st.ties.get(x, y).map(|t| (t.close, t.trust)),
            Some((2, 1)),
            "{x:?} to {y:?}"
        );
        let p = st.people.get(x).expect("p");
        assert_eq!(p.ext.last_talk, end, "{x:?}");
        let last = p.mind.events.last().expect("a memory");
        assert_eq!((last.kind.as_str(), last.who), ("talk", Some(y)), "{x:?}");
        assert!(crate::acquaintance::knows(&st, x, y), "{x:?} knows {y:?}");
    }
    let first = |who: PersonId| {
        st.knowledge
            .memory(ActorId::Person(who))
            .and_then(|m| m.records.get(&key))
            .and_then(|r| r.first())
    };
    // 0.9 x 0.7 for one hop x (1 + 100) / 200 for the trust after the talk.
    let heard = first(b).expect("the news reached him");
    assert_eq!(
        (&heard.value, heard.source),
        (&Value::text("broken"), MemorySource::Heard)
    );
    assert!((heard.conf - 0.31815).abs() < 1e-6, "{}", heard.conf);
    assert!(first(a).is_none(), "he does not hear it from himself");
}

/// Nobody talks across the town or to a sleeper, and a refused talk changes nothing.
#[test]
pub(super) fn nobody_talks_to_a_sleeper_or_across_the_town() {
    use we_core::time::Span;
    let or = oracles(false);
    let (mut st, ids) = world(21, &or);
    let (a, b) = (ids[2], ids[3]);
    let (here, there) = (PlaceId(71), PlaceId(72));
    for p in [a, b] {
        place(&mut st, &or, p, here);
    }
    let start = st.clone();
    let refused = |st: &mut WorldState, at: Instant, code: &str| {
        let before = st.fingerprint().expect("fp");
        let (out, ev) = action::run(st, &or, &mut NoExecutor, &talk_to(a, b), Some(at));
        assert!(!out.done && out.n == 0, "{code}: {:?}", out.verdict);
        assert_eq!(out.code().map(|c| c.as_str()), Some(code));
        assert!(ev.is_empty(), "{ev:?}");
        assert_eq!(
            st.fingerprint().expect("fp"),
            before,
            "{code}: nothing changed"
        );
    };
    let t0 = st.now;
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &talk_to(a, b), None);
    assert!(out.done, "both are here: {:?}", out.verdict);

    let mut st = start.clone();
    place(&mut st, &or, b, there);
    refused(&mut st, t0, "target.away");

    let mut st = start;
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(b, "sleep"), Some(t0));
    assert!(out.done, "{:?}", out.verdict);
    refused(
        &mut st,
        t0.saturating_add(Span::minutes(60)),
        "target.asleep",
    );
    let up = t0.saturating_add(Span::minutes(i64::from(out.cost.minutes) + 1));
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &talk_to(a, b), Some(up));
    assert!(out.done, "he is up again: {:?}", out.verdict);
}

/// Watched work teaches as work off screen does: its hours go to the skills of the trade, and the next night makes them last.
#[test]
pub(super) fn watched_work_teaches() {
    use we_core::time::Span;
    let or = oracles(false);
    let (mut st, ids) = world(21, &or);
    let me = ids[0];
    let trade = we_mind::mind::occupations::OccupationTable::builtin()
        .get("cook")
        .and_then(|r| r.skills.first())
        .copied()
        .expect("a cook has a skill");
    let clock = st.clock_of(me);
    // The morning of tomorrow, when his shift begins.
    let day = LocalDay(clock.local(st.now).day.0 + 1);
    let start = clock.day_start(day).saturating_add(Span::minutes(540));
    {
        let p = st.people.get_mut(me).expect("me");
        p.mind.today.clear();
        let job = p.econ.job.as_mut().expect("a job");
        job.shift = Some(we_mind::person::work::Shift {
            start: 540,
            end: 1020,
        });
    }
    let today = |st: &WorldState| {
        st.people
            .get(me)
            .expect("me")
            .mind
            .today
            .get(&trade)
            .copied()
    };
    let hour = |verb: &str| with_args(req(me, verb), serde_json::json!({"minutes": 60}));

    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &hour("work"), Some(start));
    assert!(out.done, "{:?}", out.verdict);
    let one = today(&st).expect("an hour of work");
    assert!(one > 0.0 && one <= 1.0, "{one}");
    let kept = |st: &WorldState| {
        let mind = &st.people.get(me).expect("me").mind;
        mind.hours.get(&trade).map_or(0.0, |s| s.h)
    };
    let before = kept(&st);
    let tired = Some(Instant::at_minute(
        st.people.get(me).expect("me").plan.busy_until,
    ));
    // A whole night: an hour of sleep would keep an eighth of it.
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), tired);
    assert!(out.done, "{:?}", out.verdict);
    assert!(
        (kept(&st) - before - one).abs() < 0.1,
        "less what an hour forgets"
    );
    assert_eq!(today(&st), None);
}
