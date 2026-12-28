//! Tests of contests and plain checks, and of requests refused, failed or reported as gaps, such as bad args, shortages and roads.

use super::*;
use crate::tests::{oracles, req, with_args, world};
use we_contracts::effect::KnowSource;
use we_contracts::keys::FactId;
use we_contracts::scales::MemorySource;

/// A contest request of `me` against `other` with the given args.
fn against(me: PersonId, other: PersonId, verb: &str, args: serde_json::Value) -> ActionRequest {
    let mut r = with_args(req(me, verb), args);
    r.versus = Some(ActorId::Person(other));
    r
}

/// What is said about the well: `me` of `contest_world` has seen that there is water in it.
fn well(water: bool) -> FactRef {
    FactRef {
        fact: FactId::new("well.water").expect("a fact"),
        value: SimpleValue::of(&serde_json::json!(water)).expect("simple"),
        topic: None,
    }
}

/// The args a contest verb cannot do without: a lie says something.
fn needed(verb: &str) -> serde_json::Value {
    if verb == "lie" {
        serde_json::json!({ "claim": well(false) })
    } else {
        serde_json::json!({})
    }
}

/// Brings the bodies of both to the minute of their next contest, as `run` does before it rolls.
fn at_the_hour(st: &mut WorldState, or: &WorldOracles, r: &ActionRequest) {
    let start = facts_of(st, or, r, entry(r.verb.as_str()), None).start;
    crate::daily::ready_to_act(st, or, r.actor.person().expect("a person"), start);
    if let Some(v) = person_of(r.versus) {
        crate::daily::catch_up_person(st, or, v, start);
    }
}

fn contest_world(seed: u64, or: &WorldOracles) -> (WorldState, PersonId, PersonId) {
    let (mut st, ids) = world(seed, or);
    let (me, other) = (ids[2], ids[1]);
    st.people.get_mut(me).expect("me").mind.learned.extend([
        (SkillId::STEALTH, 60),
        (SkillId::DECEPTION, 60),
        (SkillId::WRESTLING, 50),
    ]);
    st.people
        .get_mut(other)
        .expect("other")
        .mind
        .learned
        .extend([
            (SkillId::ATTENTION, 40),
            (SkillId::INSIGHT, 40),
            (SkillId::WRESTLING, 50),
        ]);
    let now = st.now;
    let seen = Effect::Learn {
        who: me,
        fact: well(true),
        source: KnowSource {
            kind: MemorySource::Seen,
            from: None,
        },
    };
    apply_effects(&mut st, or, &[seen], None, now).expect("he has seen the well");
    (st, me, other)
}

/// w1 3.7.4: a contest without the contest handler, and that handler without a contest, are
/// catalogue errors.
#[test]
fn a_contest_and_its_handler_go_together() {
    let unhandled = CatalogEntry {
        handler: Handler::None,
        ..contest(
            "hide",
            SkillId::STEALTH,
            Contest::StealthVsAttention,
            SkillId::ATTENTION,
        )
    };
    let uncontested = e("lie", Handler::ContestAfter);
    assert_eq!(
        errors_in(&[unhandled, uncontested]),
        [
            "contest and handler disagree hide",
            "contest and handler disagree lie"
        ]
    );
}

/// w1 7.10 / 8.7: difficulty, modifier, advantages and tool of the verdict's CheckSpec reach the
/// actor's own check of every contest.
#[test]
fn a_contest_rolls_under_the_check_spec_of_its_verdict() {
    let or = oracles(false);
    let (st, me, other) = contest_world(41, &or);
    for verb in ["hide", "lie", "wrestle"] {
        let r = against(me, other, verb, needed(verb));
        let row = entry(verb).expect("row");
        let j = facts_of(&st, &or, &r, Some(row), None);
        let base = verdict_of(&j, Some(row)).check.expect("spec");
        let args = j.contest.clone().expect("args");
        let tool =
            |quality: f64| SimpleValue::of(&Tool::new(quality, &[base.skill])).expect("tool");
        let wins = |spec: &CheckSpec| {
            (1..=60)
                .filter(|n| {
                    contest_after(&st, &or, *n, &args, spec, &r, &j)
                        .expect("contest")
                        .won
                        == Some(true)
                })
                .count()
        };
        let pairs = [
            (
                "difficulty",
                CheckSpec {
                    difficulty: Difficulty::Routine,
                    ..base.clone()
                },
                CheckSpec {
                    difficulty: Difficulty::Extreme,
                    ..base.clone()
                },
            ),
            (
                "modifier",
                CheckSpec {
                    modifier: 40,
                    ..base.clone()
                },
                CheckSpec {
                    modifier: -40,
                    ..base.clone()
                },
            ),
            (
                "advantage",
                CheckSpec {
                    advantage: 2,
                    ..base.clone()
                },
                CheckSpec {
                    disadvantage: 2,
                    ..base.clone()
                },
            ),
            (
                "tool",
                CheckSpec {
                    tool: tool(25.0),
                    ..base.clone()
                },
                CheckSpec {
                    tool: tool(-25.0),
                    ..base.clone()
                },
            ),
        ];
        for (what, easy, hard) in pairs {
            let (e, h) = (wins(&easy), wins(&hard));
            assert!(
                e > h,
                "{verb}: {what} does not reach the contest ({e} and {h} of 60 won)"
            );
        }
    }
}

/// A tool that is no `Tool` record is an error, not a check without a tool.
#[test]
fn a_malformed_tool_of_a_check_spec_is_an_error() {
    let spec = CheckSpec::new(SkillId::CRAFT);
    assert_eq!(check_ctx(&spec).expect("no tool").tool, None);
    let good = Tool::new(15.0, &[SkillId::CRAFT]);
    let named = CheckSpec {
        tool: SimpleValue::of(&good).expect("tool"),
        ..spec.clone()
    };
    assert_eq!(check_ctx(&named).expect("a tool").tool, Some(good));
    for broken in [
        SimpleValue::text("a good knife"),
        SimpleValue::of(&serde_json::json!({"quality": 15.0})).expect("simple"),
    ] {
        let r = check_ctx(&CheckSpec {
            tool: broken,
            ..spec.clone()
        });
        assert!(
            matches!(
                r,
                Err(SimError::BadInput {
                    what: "check.tool",
                    ..
                })
            ),
            "{r:?}"
        );
    }
}

/// w1 3.7.1 step 5: `active` makes the observer search, and the record carries its roll.
#[test]
fn an_active_observer_rolls_its_search() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(42, &or);
    for _ in 0..20 {
        let r = against(me, other, "hide", serde_json::json!({"active": true}));
        at_the_hour(&mut st, &or, &r);
        let j = facts_of(&st, &or, &r, entry("hide"), None);
        let (mine, theirs) = (
            j.sheet.expect("mine"),
            sheet_of(&st, &or, other, j.start)
                .expect("theirs")
                .expect("a body"),
        );
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
        let key = act_key(out.n, Role::Actor).expect("key");
        let c = or
            .judge
            .stealth_vs_attention(
                &mine,
                &theirs,
                &DiceSource::new(st.seed, DiceScope::Act),
                &key,
                None,
                true,
                None,
                None,
            )
            .expect("contest");
        let seek = c.seek.expect("an active search rolls").degree();
        let check = out.check.clone().expect("record");
        assert_eq!(
            check.get("versus_degree").and_then(|v| v.get().as_i64()),
            Some(i64::from(seek.value()))
        );
        assert_eq!(out.done, !c.detected);
        // The logged row carries the same record (w1 3.7.1 step 10).
        assert!(
            matches!(ev.first(), Some(SimEvent::Action { check: Some(logged), versus, .. }) if *logged == check && *versus == r.versus),
            "{ev:?}"
        );
    }
}

/// w1 3.7.1 step 5: `plausibility` reaches the liar's check and `evidence` the listener's.
#[test]
fn the_args_of_a_lie_reach_the_contest() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(46, &or);
    for (plausibility, evidence) in [(15.0, 0.0), (0.0, 30.0)] {
        let mut changed = 0;
        for _ in 0..40 {
            let r = against(
                me,
                other,
                "lie",
                serde_json::json!({"plausibility": plausibility, "evidence": evidence, "claim": well(false)}),
            );
            // Caught lies weigh too: here only the args count.
            st.marks.lies.clear();
            at_the_hour(&mut st, &or, &r);
            let j = facts_of(&st, &or, &r, entry("lie"), None);
            let (mine, theirs) = (
                j.sheet.expect("mine"),
                sheet_of(&st, &or, other, j.start)
                    .expect("theirs")
                    .expect("a body"),
            );
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &r, None);
            let key = act_key(out.n, Role::Actor).expect("key");
            let dice = DiceSource::new(st.seed, DiceScope::Act);
            let degrees = |p: f64, e: f64| {
                let c = or
                    .judge
                    .lie_vs_insight(&mine, &theirs, &dice, &key, p, e)
                    .expect("contest");
                (
                    c.lie.expect("the liar rolls").degree(),
                    c.probe.expect("the listener rolls").degree(),
                    c.believed,
                )
            };
            let (lie, probe, believed) = degrees(plausibility, evidence);
            let check = out.check.as_ref().expect("record");
            assert_eq!(out.degree, Some(lie));
            assert_eq!(
                check.get("versus_degree").and_then(|v| v.get().as_i64()),
                Some(i64::from(probe.value()))
            );
            assert_eq!(
                check.get("won").and_then(|v| v.get().as_bool()),
                Some(believed)
            );
            let plain = degrees(0.0, 0.0);
            changed += usize::from((plain.0, plain.1) != (lie, probe));
        }
        assert!(
            changed > 0,
            "plausibility {plausibility}, evidence {evidence}: no roll of 40 shows them"
        );
    }
}

/// The hidden mark follows the last contest: an observer that detects the hider ends the mark an
/// earlier hide left.
#[test]
fn a_detected_hider_is_not_hidden_any_more() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(47, &or);
    let (a, b) = (ActorId::Person(me), ActorId::Person(other));
    let mut found_again = 0;
    for _ in 0..60 {
        let before = st.marks.hidden_from(a, b);
        let (out, _) = run(
            &mut st,
            &or,
            &mut NoExecutor,
            &against(me, other, "hide", serde_json::json!({})),
            None,
        );
        assert!(out.n > 0, "{:?}", out.verdict);
        assert_eq!(st.marks.hidden_from(a, b), out.done, "action {}", out.n);
        found_again += usize::from(before && !out.done);
    }
    assert!(found_again > 0, "a hidden actor was detected at least once");
}

/// The same for an actor hidden from everyone: the observer that detects it sees it.
#[test]
fn a_detected_hider_is_not_hidden_from_its_finder_by_a_mark_for_everyone() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(47, &or);
    let (a, b) = (ActorId::Person(me), ActorId::Person(other));
    let mut found = 0;
    for _ in 0..60 {
        let at = st.now;
        apply_effects(
            &mut st,
            &or,
            &[Effect::Hidden {
                who: a,
                from: None,
                hidden: true,
            }],
            None,
            at,
        )
        .expect("hide from everyone");
        assert!(st.marks.hidden_from(a, b));
        let (out, _) = run(
            &mut st,
            &or,
            &mut NoExecutor,
            &against(me, other, "hide", serde_json::json!({})),
            None,
        );
        assert!(out.n > 0, "{:?}", out.verdict);
        assert_eq!(st.marks.hidden_from(a, b), out.done, "action {}", out.n);
        found += usize::from(!out.done);
    }
    assert!(found > 0, "the actor was detected at least once");
}

/// Going somewhere while on the way is an ordinary failure with its own reason, not an engine
/// error: no gap, and the journey goes on.
#[test]
fn a_traveller_cannot_go_to_a_place_and_that_is_no_gap() {
    use we_contracts::scales::TravelMode;
    use we_contracts::space::Transit;
    use we_core::id::PlaceId;
    let or = oracles(false);
    let (mut st, ids) = world(50, &or);
    let me = ids[2];
    let who = ActorId::Person(me);
    let (from, to, elsewhere) = (PlaceId(9001), PlaceId(9002), PlaceId(9003));
    st.whereabouts.remove(who);
    st.whereabouts.place(who, from, None, None).expect("placed");
    let depart = st.now;
    let arrive = depart.saturating_add(Span::minutes(30));
    apply_effects(
        &mut st,
        &or,
        &[Effect::Transit {
            who,
            transit: Transit {
                frm: from,
                to,
                depart,
                arrive,
                mode: TravelMode::Foot,
            },
        }],
        None,
        depart,
    )
    .expect("transit");
    let gaps = st.gaps.len();
    let go = |place: PlaceId| {
        let mut r = req(me, "go_to_place");
        r.target = Some(TargetRef::Place(place));
        r
    };
    for place in [elsewhere, from, to] {
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &go(place), None);
        assert!(
            !out.done && out.n > 0 && out.effects.is_empty(),
            "{place:?}: {out:?}"
        );
        assert_eq!(
            out.verdict.reason.as_ref().map(|c| c.as_str()),
            Some("travelling"),
            "{place:?}"
        );
        assert!(
            !ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })),
            "{place:?}: {ev:?}"
        );
    }
    assert_eq!(st.gaps.len(), gaps);
    assert_eq!(
        st.whereabouts
            .where_is(who)
            .and_then(|w| w.transit.as_ref())
            .map(|t| t.to),
        Some(to)
    );
    // Arrived: the same request works again.
    st.whereabouts.settle(arrive);
    let (here, _) = run(&mut st, &or, &mut NoExecutor, &go(to), None);
    assert_eq!(
        here.verdict.reason.as_ref().map(|c| c.as_str()),
        Some("already_here")
    );
    let (gone, _) = run(&mut st, &or, &mut NoExecutor, &go(elsewhere), None);
    assert!(gone.done, "{:?}", gone.verdict);
    assert_eq!(st.whereabouts.place_of(who), Some(elsewhere));
}

/// The dead keep their body but are no opponent: the judge refuses the contest, nothing is rolled
/// and no trace is left on them.
#[test]
fn a_dead_person_is_no_opponent() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(48, &or);
    let at = st.now;
    crate::life::apply_deaths(&mut st, &or, &[(other, "test".to_string())], at);
    assert!(st
        .people
        .get(other)
        .is_some_and(|p| !p.core.alive && p.body.is_some()));
    for verb in ["hide", "lie", "wrestle"] {
        let (out, ev) = run(
            &mut st,
            &or,
            &mut NoExecutor,
            &against(me, other, verb, needed(verb)),
            None,
        );
        assert_eq!(
            out.verdict.code.as_ref().map(|c| c.as_str()),
            Some("versus.sheet"),
            "{verb}"
        );
        assert!(
            !out.done && out.n == 0 && out.check.is_none() && ev.is_empty(),
            "{verb}: {ev:?}"
        );
    }
    assert_eq!(st.act.n, 0);
    assert!(st.marks.lies.is_empty() && st.marks.grabs.is_empty() && st.marks.hidden.is_empty());
}

/// An accepted action whose check or contest cannot be rolled is not done: a stable reason, no
/// degree, no effects, and the text of the error as a gap. The judge lets no such request through,
/// so the tool of an accepted verdict is broken here.
#[test]
fn an_action_that_cannot_be_rolled_is_not_done() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(49, &or);
    let cases = [
        (
            "check",
            serde_json::json!({"skill": "attention"}),
            "check.error",
        ),
        ("hide", serde_json::json!({}), "contest.error"),
        ("lie", needed("lie"), "contest.error"),
        ("wrestle", serde_json::json!({}), "contest.error"),
    ];
    for (verb, args, reason) in cases {
        let mut r = with_args(req(me, verb), args);
        r.versus = (verb != "check").then_some(ActorId::Person(other));
        let row = entry(verb).expect("row");
        let judged = facts_of(&st, &or, &r, Some(row), None);
        let mut verdict = verdict_of(&judged, Some(row));
        assert!(verdict.ok, "{verb}: {verdict:?}");
        verdict.check.as_mut().expect("spec").tool =
            SimpleValue::of(&serde_json::json!({"quality": "x"})).expect("tool");
        let (out, ev) = carry_out(
            &mut st,
            &or,
            &mut NoExecutor,
            &r,
            Accepted {
                pid: me,
                entry: row,
                judged,
                verdict,
                road: Span::ZERO,
                species_gap: None,
            },
        );
        assert!(!out.done && out.n > 0, "{verb}");
        assert_eq!(
            out.verdict.reason.as_ref().map(|c| c.as_str()),
            Some(reason),
            "{verb}"
        );
        assert_eq!(out.degree, None, "{verb}");
        assert_eq!(
            out.check
                .as_ref()
                .map(|c| c.keys().map(String::as_str).collect::<Vec<_>>()),
            Some(vec!["skill"]),
            "{verb}"
        );
        assert!(out.effects.is_empty(), "{verb}: {:?}", out.effects);
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.handler:") && code.contains(reason))), "{verb}: {ev:?}");
    }
    assert!(st.marks.lies.is_empty() && st.marks.grabs.is_empty() && st.marks.hidden.is_empty());
}

/// w1 3.7.1 step 5: a hider that gives no signal cannot be noticed; without `signal` the
/// observer's attention alone counts.
#[test]
fn the_signal_of_a_hider_reaches_the_contest() {
    let or = oracles(false);
    let (st, me, other) = contest_world(43, &or);
    let lost = |args: serde_json::Value| {
        let r = against(me, other, "hide", args);
        let j = facts_of(&st, &or, &r, entry("hide"), None);
        let spec = verdict_of(&j, entry("hide")).check.expect("spec");
        let args = j.contest.clone().expect("args");
        (1..=60)
            .filter(|n| {
                contest_after(&st, &or, *n, &args, &spec, &r, &j)
                    .expect("contest")
                    .won
                    == Some(false)
            })
            .count()
    };
    assert_eq!(
        lost(serde_json::json!({"signal": {"distance_m": 5.0, "size_m": 1.7, "occluded": true}})),
        0
    );
    assert!(lost(serde_json::json!({})) > 0);
}

/// Malformed contest args are refused by the judge: no number, no roll, no default in their place
/// (DECISIONS.md 32).
#[test]
fn malformed_contest_args_are_refused() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(44, &or);
    let cases = [
        ("hide", serde_json::json!({"active": "yes"})),
        ("hide", serde_json::json!({"signal": 5})),
        ("hide", serde_json::json!({"signal": {"distance_m": -1.0}})),
        (
            "lie",
            serde_json::json!({"plausibility": "high", "claim": well(false)}),
        ),
        (
            "lie",
            serde_json::json!({"evidence": [1], "claim": well(false)}),
        ),
        // A lie says something, and it says it against what he remembers himself.
        ("lie", serde_json::json!({})),
        ("lie", serde_json::json!({"claim": "the well is dry"})),
        ("lie", serde_json::json!({"claim": well(true)})),
        (
            "lie",
            serde_json::json!({"claim": {"fact": "mill.burnt", "value": true}}),
        ),
        // Not an object.
        ("lie", serde_json::json!("plausibility=30")),
        ("lie", serde_json::json!([30, 0])),
        ("hide", serde_json::json!(true)),
        ("wrestle", serde_json::json!(5)),
        // A key the contest does not have.
        (
            "lie",
            serde_json::json!({"plausability": 30, "claim": well(false)}),
        ),
        ("hide", serde_json::json!({"plausibility": 30})),
        ("wrestle", serde_json::json!({"active": true})),
        // A forced move is named by the request, not by its args.
        ("wrestle", serde_json::json!({"forced": true})),
    ];
    for (verb, args) in cases {
        let r = against(me, other, verb, args);
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
        assert_eq!(
            out.verdict.code.as_ref().map(|c| c.as_str()),
            Some("args.value"),
            "{verb}: {:?}",
            r.args
        );
        assert!(!out.done && out.n == 0 && ev.is_empty());
    }
    assert_eq!(st.act.n, 0);
}

/// p6 3.18 / w1 3.7.1 step 5: a plain check rolls under `key_of(n, "a")`.
#[test]
fn a_plain_check_rolls_under_the_act_key() {
    let or = oracles(false);
    let (mut st, ids) = world(45, &or);
    let me = ids[0];
    for _ in 0..12 {
        let mut r = with_args(req(me, "check"), serde_json::json!({"skill": "attention"}));
        r.target = Some(TargetRef::Actor(ActorId::Person(ids[1])));
        r.versus = Some(ActorId::Person(ids[1]));
        at_the_hour(
            &mut st,
            &or,
            &with_args(req(me, "check"), serde_json::json!({"skill": "attention"})),
        );
        let sheet = facts_of(&st, &or, &r, entry("check"), None)
            .sheet
            .expect("sheet");
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
        // The row names the target of the request, and an opponent only for a contest.
        assert!(
            matches!(ev.first(), Some(SimEvent::Action { target, versus: None, .. }) if *target == r.target),
            "{ev:?}"
        );
        let key = act_key(out.n, Role::Actor).expect("key");
        let want = or
            .judge
            .check(
                &sheet,
                SkillId::ATTENTION,
                &DiceSource::new(st.seed, DiceScope::Act),
                &key,
                &CheckCtx::default(),
            )
            .expect("check");
        assert_eq!(out.degree, Some(want.degree()));
    }
}

/// w1 3.7.1 step 6: a refused effect batch says so in the verdict, and its text is a gap.
#[test]
fn a_refused_batch_names_its_reason_and_reports_the_text() {
    use we_mind::person::money::{Home, Housing};
    let or = oracles(false);
    let (mut st, ids) = world(22, &or);
    let me = ids[2];
    let today = st.clock_of(me).local(st.now).day;
    {
        let p = st.people.get_mut(me).expect("me");
        p.econ.wallet.cash = Money(10_000);
        // A landlord no store knows: the router refuses the payment.
        p.econ.home = Some(Home {
            place: None,
            housing: Housing::Rented,
            rent: Money(50),
            paid_to: we_core::time::LocalDay(today.0 - 3),
            landlord: Party::Person(PersonId(987_654_321)),
        });
    }
    let (out, ev) = run(&mut st, &or, &mut NoExecutor, &req(me, "pay_rent"), None);
    assert_eq!(
        out.verdict.code.as_ref().map(|c| c.as_str()),
        Some("handler.pay_rent")
    );
    assert_eq!(
        out.verdict.reason.as_ref().map(|c| c.as_str()),
        Some("effects.refused")
    );
    assert!(
        ev.iter().any(
            |e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.effects:"))
        ),
        "{ev:?}"
    );
    // The same failure with another text (another landlord) is the same gap: the saved list of
    // gaps does not grow with every new id or amount.
    let gaps = st.gaps.len();
    if let Some(h) = st.people.get_mut(me).and_then(|p| p.econ.home.as_mut()) {
        h.landlord = Party::Person(PersonId(987_654_322));
    }
    let (out, ev) = run(&mut st, &or, &mut NoExecutor, &req(me, "pay_rent"), None);
    assert_eq!(
        out.verdict.reason.as_ref().map(|c| c.as_str()),
        Some("effects.refused")
    );
    assert!(
        !ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })),
        "{ev:?}"
    );
    assert_eq!(st.gaps.len(), gaps);
}

/// Too little money or too few things is an ordinary refusal with its own reason, not a gap.
#[test]
fn a_shortage_is_a_refusal_and_not_a_gap() {
    use we_mind::person::money::{goods, Stock};
    let or = oracles(false);
    let (mut st, ids) = world(23, &or);
    let (me, other) = (ids[2], ids[1]);
    for pid in [me, other] {
        // Nobody is placed, so the pair counts as being together (w1 3.29).
        st.whereabouts.remove(ActorId::Person(pid));
    }
    {
        let p = st.people.get_mut(me).expect("me");
        p.econ.wallet.cash = Money(37);
        p.econ.stock = Stock::default();
    }
    let gaps = st.gaps.len();
    let cases = [
        ("money", 500, "cost.money"),
        ("money", 501, "cost.money"),
        ("money", 502, "cost.money"),
        (goods::GROCERIES, 3, "cost.things"),
    ];
    for (what, amount, reason) in cases {
        let mut r = with_args(
            req(me, "give"),
            serde_json::json!({"what": what, "amount": amount}),
        );
        r.target = Some(TargetRef::Actor(ActorId::Person(other)));
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
        assert!(
            !out.done && out.n > 0 && out.effects.is_empty(),
            "{what} {amount}: {out:?}"
        );
        assert_eq!(
            out.verdict.reason.as_ref().map(|c| c.as_str()),
            Some(reason),
            "{what} {amount}"
        );
        assert!(
            !ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })),
            "{what} {amount}: {ev:?}"
        );
    }
    assert_eq!(st.gaps.len(), gaps);
    assert_eq!(st.people.get(me).expect("me").econ.wallet.cash, Money(37));
}

/// The reason of a refused batch is the error the router gave: a batch refused for its item is an
/// engine error, also when its transfer could not be paid either.
#[test]
fn a_batch_refused_for_its_item_is_no_shortage_of_money() {
    struct Batch(Vec<Effect>);
    impl ActExecutor for Batch {
        fn execute(
            &mut self,
            _st: &mut WorldState,
            _or: &WorldOracles,
            _call: &PortCall<'_>,
        ) -> HookResult {
            HookResult {
                ok: true,
                effects: self.0.clone(),
                time: None,
                event: SimpleValue::NULL,
                reason: None,
                money: Money::ZERO,
                things: Vec::new(),
            }
        }
    }
    let or = oracles(false);
    let (mut st, ids) = world(51, &or);
    let me = ids[2];
    st.people.get_mut(me).expect("me").econ.wallet.cash = Money(37);
    let unpaid = Effect::Money {
        from: Party::Person(me),
        to: Party::Person(ids[1]),
        amount: Money(500),
    };
    let stale = Effect::ItemHidden {
        item: we_core::id::ItemId(987_654_321),
        hidden: true,
    };
    let is_gap = |e: &SimEvent| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.effects:") && code.contains("no item"));
    for (effects, reason, gap) in [
        (vec![unpaid.clone(), stale], "effects.refused", true),
        (vec![unpaid], "cost.money", false),
    ] {
        let (out, ev) = run(&mut st, &or, &mut Batch(effects), &req(me, "kneel"), None);
        assert!(!out.done && out.n > 0 && out.effects.is_empty(), "{out:?}");
        assert_eq!(
            out.verdict.reason.as_ref().map(|c| c.as_str()),
            Some(reason)
        );
        assert_eq!(ev.iter().any(is_gap), gap, "{reason}: {ev:?}");
    }
    assert_eq!(st.people.get(me).expect("me").econ.wallet.cash, Money(37));
}

/// w1 3.29: only a missing amount is 1 (and a missing thing money); a malformed one moves nothing.
#[test]
fn malformed_args_of_an_exchange_move_nothing() {
    let or = oracles(false);
    let (mut st, ids) = world(52, &or);
    let (me, other) = (ids[2], ids[1]);
    for pid in [me, other] {
        st.whereabouts.remove(ActorId::Person(pid));
        let econ = &mut st.people.get_mut(pid).expect("person").econ;
        econ.wallet.cash = Money(1000);
        econ.stock = we_mind::person::money::Stock::start();
    }
    let groceries = we_mind::person::money::goods::GROCERIES;
    let deal = |verb: &str, args: serde_json::Value| {
        let mut r = with_args(req(me, verb), args);
        r.target = Some(TargetRef::Actor(ActorId::Person(other)));
        r
    };
    let econs =
        |st: &WorldState| [me, other].map(|p| st.people.get(p).expect("person").econ.clone());
    let before = econs(&st);
    let cases = [
        (
            "give",
            serde_json::json!({"what": "money", "amount": "500"}),
            "args.amount",
        ),
        (
            "give",
            serde_json::json!({"what": "money", "amount": 2.5}),
            "args.amount",
        ),
        (
            "give",
            serde_json::json!({"what": 5, "amount": 3}),
            "args.what",
        ),
        ("give", serde_json::json!(500), "args.amount"),
        (
            "sell",
            serde_json::json!({"what": groceries, "amount": "2", "price": 5}),
            "args.amount",
        ),
        (
            "buy_from",
            serde_json::json!({"what": groceries, "amount": [2], "price": 5}),
            "args.amount",
        ),
    ];
    for (verb, args, reason) in cases {
        let r = deal(verb, args);
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &r, None);
        assert!(
            !out.done && out.effects.is_empty(),
            "{verb} {:?}: {out:?}",
            r.args
        );
        assert_eq!(
            out.verdict.reason.as_ref().map(|c| c.as_str()),
            Some(reason),
            "{verb} {:?}",
            r.args
        );
        assert_eq!(econs(&st), before, "{verb} {:?}", r.args);
    }
    // Not named (or null): one coin.
    for (args, left) in [
        (serde_json::json!({}), 999),
        (serde_json::json!({"what": null, "amount": null}), 998),
    ] {
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &deal("give", args), None);
        assert!(out.done, "{:?}", out.verdict);
        assert_eq!(st.people.get(me).expect("me").econ.wallet.cash, Money(left));
    }
}

/// A site id out of range is an unknown place, not the site its low bits name.
#[test]
fn a_site_id_out_of_range_is_an_unknown_place() {
    let or = oracles(false);
    let (mut st, ids) = world(53, &or);
    let me = ids[2];
    let (home, there) = (crate::tests::site_a(), crate::tests::site_b());
    let (cell, nth) = (u64::from(there.cell.0), u64::from(there.nth));
    for (cell, nth) in [((1 << 32) + cell, nth), (cell, (1 << 16) + nth)] {
        let r = with_args(
            req(me, "travel"),
            serde_json::json!({"cell": cell, "nth": nth}),
        );
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &r, None);
        assert_eq!(
            out.verdict.code.as_ref().map(|c| c.as_str()),
            Some("place.unknown"),
            "{cell} {nth}"
        );
        assert_eq!(
            st.people.get(me).expect("me").core.site,
            home,
            "{cell} {nth}"
        );
    }
}

/// w1 3.21.5: a malformed or negative road is an error and no route a refusal; a road that is not
/// named comes from the world, and an unknown one is reported.
#[test]
fn going_to_a_place_takes_a_real_road() {
    use we_core::id::PlaceId;
    struct Road(Option<f64>);
    impl crate::oracles::RoadOracle for Road {
        fn road_minutes(
            &self,
            _site: SiteId,
            _from: PlaceId,
            _to: PlaceId,
            _pace: &WalkPace,
        ) -> Option<f64> {
            self.0
        }
    }
    let (from, to) = (PlaceId(9001), PlaceId(9002));
    // The road the world knows, the args, and the minutes taken or the reason of the failure.
    let cases = [
        (
            Some(17.4),
            serde_json::json!({"road_min": 12.5}),
            Err("args.road_min"),
        ),
        (
            Some(17.4),
            serde_json::json!({"road_min": "40"}),
            Err("args.road_min"),
        ),
        (
            Some(17.4),
            serde_json::json!({"road_min": -30}),
            Err("args.road_min"),
        ),
        (Some(17.4), serde_json::json!({"road_min": 40}), Ok(40)),
        (Some(17.4), serde_json::json!({}), Ok(18)),
        (Some(17.4), serde_json::json!({"road_min": null}), Ok(18)),
        (
            Some(f64::INFINITY),
            serde_json::json!({}),
            Err("place.no_road"),
        ),
        (None, serde_json::json!({}), Ok(0)),
    ];
    for (road, args, want) in cases {
        let mut or = oracles(false);
        or.roads = Some(std::sync::Arc::new(Road(road)));
        let (mut st, ids) = world(54, &or);
        let who = ActorId::Person(ids[2]);
        st.whereabouts.remove(who);
        st.whereabouts.place(who, from, None, None).expect("placed");
        let mut r = with_args(req(ids[2], "go_to_place"), args);
        r.target = Some(TargetRef::Place(to));
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
        let got = if out.done {
            Ok(out.cost.minutes)
        } else {
            Err(out.verdict.reason.as_ref().map_or("", |c| c.as_str()))
        };
        assert_eq!(got, want, "{road:?} {:?}", r.args);
        assert_eq!(
            st.whereabouts.place_of(who),
            Some(if want.is_ok() { to } else { from }),
            "{road:?} {:?}",
            r.args
        );
        let unknown = ev
            .iter()
            .any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.road:")));
        assert_eq!(unknown, road.is_none(), "{road:?} {:?}: {ev:?}", r.args);
    }
}

/// A person whose stored data make no sheet is refused, and the reason is reported once with its
/// name: as the actor, as the opponent and in the turns of the scheduler. A person without a body is
/// refused too, but that is no fault to report.
#[test]
fn a_person_whose_sheet_cannot_be_made_is_a_gap() {
    let or = oracles(false);
    let bad_world = || {
        let (mut st, ids) = world(55, &or);
        st.people
            .get_mut(ids[0])
            .expect("bad")
            .econ
            .job
            .as_mut()
            .expect("a cook has a job")
            .years = Some(-1.0);
        (st, ids[0], ids[2])
    };
    let gaps = |ev: &[SimEvent], who: PersonId| {
        ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with(&format!("sim.action.sheet:{who:?}:")))).count()
    };
    let (mut st, bad, good) = bad_world();
    for (verb, news) in [("eat", 1), ("sleep", 0)] {
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &req(bad, verb), None);
        assert_eq!(
            out.verdict.code.as_ref().map(|c| c.as_str()),
            Some("actor.sheet"),
            "{verb}"
        );
        assert_eq!(
            (out.n, gaps(&ev, bad), ev.len()),
            (0, news, news),
            "{verb}: {ev:?}"
        );
    }
    let (mut st, ..) = bad_world();
    let (out, ev) = run(
        &mut st,
        &or,
        &mut NoExecutor,
        &against(good, bad, "hide", serde_json::json!({})),
        None,
    );
    assert_eq!(
        out.verdict.code.as_ref().map(|c| c.as_str()),
        Some("versus.sheet")
    );
    assert_eq!((gaps(&ev, bad), ev.len()), (1, 1), "{ev:?}");
    let (mut st, ..) = bad_world();
    let clock = st.now.saturating_add(Span::minutes(1440));
    let (_, ev) = crate::agents::run_npcs(&mut st, &or, &mut NoExecutor, clock, 1000);
    assert_eq!(gaps(&ev, bad), 1, "{ev:?}");
    // No body: refused without a gap.
    st.people.get_mut(good).expect("good").body = None;
    let (out, ev) = run(&mut st, &or, &mut NoExecutor, &req(good, "wait"), None);
    assert_eq!(
        out.verdict.code.as_ref().map(|c| c.as_str()),
        Some("actor.sheet")
    );
    assert!(ev.is_empty(), "{ev:?}");
}

/// Sets the blood alcohol of a person, g/L.
fn drunk(st: &mut WorldState, who: PersonId, bac: f64) {
    st.people
        .get_mut(who)
        .and_then(|p| p.body.as_mut())
        .expect("body")
        .intox
        .bac_g_l = bac;
}

/// The target of a skill of the body as it stands.
fn target(st: &WorldState, or: &WorldOracles, who: PersonId, skill: SkillId) -> f64 {
    let sheet = sheet_of(st, or, who, st.now)
        .expect("a sheet")
        .expect("a body");
    f64::from(
        or.judge
            .compute_target(&sheet, skill, &CheckCtx::default())
            .expect("a target")
            .target,
    )
}

/// Drink reaches the roll: at 2.5 g/L cognition is 0.70, so a liar has sqrt(0.70) of his capacity and a
/// listener 0.70^0.8 of his.
#[test]
fn a_drunk_lies_worse_and_hears_worse() {
    let or = oracles(false);
    let (st, me, other) = contest_world(61, &or);
    for (who, skill, share) in [
        (me, SkillId::DECEPTION, 0.8367),
        (other, SkillId::INSIGHT, 0.7518),
    ] {
        let sober = target(&st, &or, who, skill);
        let mut st = st.clone();
        drunk(&mut st, who, 2.5);
        let after = target(&st, &or, who, skill);
        assert!(
            (after - sober * share).abs() <= 1.5,
            "{who:?}: {sober} -> {after}"
        );
    }
    let believed = |st: &WorldState| {
        let r = against(me, other, "lie", needed("lie"));
        let j = facts_of(st, &or, &r, entry("lie"), None);
        let spec = verdict_of(&j, entry("lie")).check.expect("spec");
        let args = j.contest.clone().expect("args");
        (1..=200)
            .filter(|n| {
                contest_after(st, &or, *n, &args, &spec, &r, &j)
                    .expect("contest")
                    .won
                    == Some(true)
            })
            .count()
    };
    let sober = believed(&st);
    let mut dull = st.clone();
    drunk(&mut dull, other, 2.5);
    assert!(
        believed(&dull) > sober,
        "the drunk listener believes more often"
    );
    let mut thick = st;
    drunk(&mut thick, me, 2.5);
    assert!(
        believed(&thick) < sober,
        "the drunk liar is believed less often"
    );
}

/// A contest rolls with the bodies of its own minute, not of the last midnight; the act stays the first
/// event, and a request refused at once lives no hour.
#[test]
fn a_contest_rolls_with_the_body_of_its_hour() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(62, &or);
    drunk(&mut st, me, 2.0);
    let noon = st.now.saturating_add(Span::minutes(720));
    let bac = |st: &WorldState| {
        st.people
            .get(me)
            .and_then(|p| p.body.as_ref())
            .expect("body")
            .intox
            .bac_g_l
    };
    let mut refused = st.clone();
    let before = refused.people.get(me).expect("me").cursor;
    let (out, _) = run(
        &mut refused,
        &or,
        &mut NoExecutor,
        &against(me, other, "hide", serde_json::json!({"active": "yes"})),
        Some(noon),
    );
    assert_eq!(out.n, 0);
    assert_eq!(
        (refused.people.get(me).expect("me").cursor, bac(&refused)),
        (before, 2.0)
    );
    let mut stepped = st.clone();
    crate::daily::catch_up_person(&mut stepped, &or, me, noon);
    let (out, ev) = run(
        &mut st,
        &or,
        &mut NoExecutor,
        &against(me, other, "hide", serde_json::json!({})),
        Some(noon),
    );
    assert!(out.n > 0, "{:?}", out.verdict);
    assert!(
        matches!(ev.first(), Some(SimEvent::Action { .. })),
        "{ev:?}"
    );
    assert!(bac(&st) < 2.0, "twelve hours sober him up");
    assert_eq!(bac(&st), bac(&stepped));
}

/// The claim of a lie is part of its effect, and every lie the listener caught before makes the next one harder.
#[test]
fn a_lie_carries_its_claim_and_is_remembered() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(63, &or);
    let r = against(me, other, "lie", needed("lie"));
    let evidence = |st: &WorldState| match facts_of(st, &or, &r, entry("lie"), None).contest {
        Some(ContestArgs::Lie { evidence, .. }) => evidence,
        other => panic!("{other:?}"),
    };
    let mut caught = 0;
    for _ in 0..40 {
        assert_eq!(evidence(&st), 8.0 * f64::from(caught));
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &r, None);
        assert!(out.effects.iter().any(|e| matches!(e, Effect::Lie { believed, claim, .. } if *believed == out.done && *claim == well(false))), "{out:?}");
        caught += i32::from(!out.done);
        if caught == 3 {
            break;
        }
    }
    assert!(caught > 0, "nobody was caught in 40 lies");
}

/// Who is held goes nowhere until the holder lets go.
#[test]
fn who_is_held_goes_nowhere() {
    let or = oracles(false);
    let (mut st, me, other) = contest_world(64, &or);
    let (here, there, now) = (PlaceId(9001), PlaceId(9002), st.now);
    for p in [me, other] {
        st.whereabouts.remove(ActorId::Person(p));
        st.whereabouts
            .place(ActorId::Person(p), here, None, None)
            .expect("placed");
    }
    let grab = Effect::Grab {
        who: ActorId::Person(other),
        target: ActorId::Person(me),
        on: true,
    };
    apply_effects(&mut st, &or, &[grab], None, now).expect("held");
    let mut go = req(me, GO_TO_PLACE);
    go.target = Some(TargetRef::Place(there));
    let code =
        |st: &WorldState, r: &ActionRequest| judge(st, &or, r).code.map(|c| c.as_str().to_string());
    assert_eq!(code(&st, &go).as_deref(), Some("body.held"));
    let (out, _) = run(&mut st, &or, &mut NoExecutor, &go, Some(now));
    assert!(!out.done && out.n == 0);
    assert_eq!(st.whereabouts.place_of(ActorId::Person(me)), Some(here));
    assert!(judge(&st, &or, &req(me, "wait")).ok, "he can stay");
    let mut release = req(other, "release");
    release.target = Some(TargetRef::Actor(ActorId::Person(me)));
    let (out, _) = run(
        &mut st,
        &or,
        &mut crate::ports::LocalExecutor,
        &release,
        Some(now),
    );
    assert!(out.done, "{:?}", out.verdict);
    let (out, _) = run(&mut st, &or, &mut NoExecutor, &go, Some(now));
    assert!(out.done, "{:?}", out.verdict);
}

/// Two people who stand nowhere in particular, each with 1000 coins and 20 groceries.
fn traders(seed: u64, or: &WorldOracles) -> (WorldState, PersonId, PersonId) {
    let (mut st, ids) = world(seed, or);
    let (me, other) = (ids[2], ids[1]);
    for pid in [me, other] {
        st.whereabouts.remove(ActorId::Person(pid));
        let econ = &mut st.people.get_mut(pid).expect("person").econ;
        econ.wallet.cash = Money(1000);
        econ.stock.0.insert(
            GoodId::new(we_mind::person::money::goods::GROCERIES).expect("good"),
            20,
        );
    }
    (st, me, other)
}

fn trade(
    st: &mut WorldState,
    or: &WorldOracles,
    me: PersonId,
    other: PersonId,
    verb: &str,
    args: serde_json::Value,
    at: Instant,
) -> Result<(), String> {
    let mut r = with_args(req(me, verb), args);
    r.target = Some(TargetRef::Actor(ActorId::Person(other)));
    let (out, _) = run(st, or, &mut NoExecutor, &r, Some(at));
    assert_eq!(out.done, !out.effects.is_empty(), "{out:?}");
    if out.done {
        Ok(())
    } else {
        Err(out
            .verdict
            .reason
            .map_or(String::new(), |c| c.as_str().to_string()))
    }
}

/// An engine-run neighbour knows the price of the day: he sells at his ask and buys at the fair price, and an
/// absurd offer moves nothing.
#[test]
fn a_neighbour_trades_at_the_price_of_the_day() {
    use we_mind::person::exchange::{market_dice, price_at};
    let or = oracles(false);
    let (st, me, other) = traders(65, &or);
    let (what, now) = (we_mind::person::money::goods::GROCERIES, st.now);
    let good = GoodId::new(what).expect("good");
    let site = st.people.get(me).expect("me").core.site;
    let unit = we_mind::person::money::unit_price(
        &good,
        crate::prices::site_prices(&st, &or, site, now).expect("prices"),
    )
    .expect("a price");
    let dice = market_dice(
        st.seed,
        crate::hazards::place_id(st.seed, site, "market"),
        &good,
        st.clock_of(other).local(now).day.0,
    );
    let skill = |who: PersonId| {
        sheet_of(&st, &or, who, now)
            .expect("sheet")
            .expect("body")
            .skill(SkillId::PERSUASION)
    };
    let quote = |seller: PersonId, buyer: PersonId| {
        price_at(
            &std::collections::BTreeMap::from([(good.clone(), unit.0 as f64)]),
            &good,
            skill(seller),
            skill(buyer),
            dice,
            5.0,
        )
        .expect("a quote")
    };
    let (he_sells, he_buys) = (quote(other, me), quote(me, other));
    assert!(
        he_sells.floor.0 > 1 && he_buys.ask.0 < 1000,
        "{he_sells:?} {he_buys:?}"
    );
    let of = |st: &WorldState, who: PersonId| {
        let e = &st.people.get(who).expect("person").econ;
        (e.wallet.cash.0, e.stock.0.get(&good).copied().unwrap_or(0))
    };
    let args = |price: i64| serde_json::json!({"what": what, "amount": 5, "price": price});
    for (verb, price, no) in [
        ("buy_from", he_sells.floor.0 - 1, "trade.too_low"),
        ("sell", he_buys.ask.0 + 1, "trade.too_high"),
    ] {
        let mut st = st.clone();
        assert_eq!(
            trade(&mut st, &or, me, other, verb, args(price), now),
            Err(no.to_string())
        );
        assert_eq!(
            (of(&st, me), of(&st, other)),
            ((1000, 20), (1000, 20)),
            "{verb}"
        );
    }
    for (verb, price, coins, things) in [
        ("buy_from", he_sells.ask.0, -1, 1),
        ("sell", he_buys.fair.0, 1, -1),
    ] {
        let mut st = st.clone();
        assert_eq!(
            trade(&mut st, &or, me, other, verb, args(price), now),
            Ok(())
        );
        let mine = (1000 + coins * price, (20 + 5 * things) as u32);
        let his = (1000 - coins * price, (20 - 5 * things) as u32);
        assert_eq!((of(&st, me), of(&st, other)), (mine, his), "{verb}");
    }
    let mut st = st;
    let odd = serde_json::json!({"what": "moonstone", "amount": 1, "price": 5});
    assert_eq!(
        trade(&mut st, &or, me, other, "buy_from", odd, now),
        Err("trade.no_price".to_string())
    );
}

/// Two controlled people agree by the mirrored act within the hour, and the very sword changes hands, broken as
/// it is.
#[test]
fn controlled_people_trade_by_offer_and_answer() {
    use we_contracts::keys::ControllerId;
    use we_contracts::scales::ItemState;
    let or = oracles(false);
    let (mut st, me, other) = traders(66, &or);
    for (i, pid) in [me, other].into_iter().enumerate() {
        st.people.get_mut(pid).expect("person").control =
            ControlKind::External(ControllerId(i as u64 + 1));
    }
    st.people
        .get_mut(me)
        .expect("me")
        .econ
        .stock
        .0
        .insert(GoodId::new("sword").expect("good"), 1);
    crate::gear::materialize_items(&mut st, me);
    let sword = st
        .items
        .on(ActorId::Person(me))
        .into_iter()
        .find(|i| i.spec.as_str() == "sword")
        .expect("a sword")
        .id;
    st.items.get_mut(sword).expect("the sword").state = ItemState::Broken;
    let (now, args) = (
        st.now,
        serde_json::json!({"what": "sword", "amount": 1, "price": 30}),
    );
    assert_eq!(
        trade(&mut st, &or, me, other, "sell", args.clone(), now),
        Err("trade.offered".to_string())
    );
    // An answer after the hour is only a new offer.
    let mut late = st.clone();
    let after = now.saturating_add(Span::minutes(OFFER_MIN + 1));
    assert_eq!(
        trade(&mut late, &or, other, me, "buy_from", args.clone(), after),
        Err("trade.offered".to_string())
    );
    // Another price is no answer.
    let mut other_price = st.clone();
    let less = serde_json::json!({"what": "sword", "amount": 1, "price": 29});
    assert_eq!(
        trade(&mut other_price, &or, other, me, "buy_from", less, now),
        Err("trade.offered".to_string())
    );
    assert_eq!(
        trade(&mut st, &or, other, me, "buy_from", args, now),
        Ok(())
    );
    let it = st.items.get(sword).expect("the sword");
    assert_eq!(
        (st.items.holder_of(sword), it.owner, it.state),
        (
            Some(ActorId::Person(other)),
            Some(ActorId::Person(other)),
            ItemState::Broken
        )
    );
    assert_eq!(
        [me, other].map(|p| st.people.get(p).expect("person").econ.wallet.cash),
        [Money(1030), Money(970)]
    );
    assert!(st.trade_offers.is_empty());
}

/// Nobody opens a new portion while the plate still holds a meal.
#[test]
fn the_rest_of_a_portion_stays_on_the_plate() {
    let or = oracles(false);
    let (mut st, ids) = world(67, &or);
    let me = ids[2];
    let now = st.now;
    let r = req(me, verbs::verb::EAT);
    st.people.get_mut(me).expect("me").econ.stock.0.insert(
        GoodId::new(we_mind::person::money::goods::PORTION).expect("good"),
        3,
    );
    let plan = facts_of(&st, &or, &r, entry(verbs::verb::EAT), Some(now))
        .plan
        .expect("a plan");
    let k = plan
        .needs
        .iter()
        .find_map(|n| match n {
            verbs::NeedGain::Kcal(k) => Some(*k),
            _ => None,
        })
        .expect("a meal feeds");
    let room = crate::effects::meal_room_kcal(&st, &or, me, now)
        .expect("a body")
        .floor() as i32;
    let eaten = k.min(room);
    let portions = |st: &WorldState| {
        st.people
            .get(me)
            .expect("me")
            .econ
            .stock
            .0
            .values()
            .sum::<u32>()
    };
    for (plate, used, left) in [(10_000, 0, 10_000 - eaten), (0, 1, k - eaten)] {
        let mut st = st.clone();
        st.people.get_mut(me).expect("me").ext.plate_kcal = plate;
        let before = portions(&st);
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &r, Some(now));
        if eaten <= 0 {
            assert_eq!(
                out.verdict.reason.as_ref().map(|c| c.as_str()),
                Some("sated")
            );
            assert_eq!(
                (portions(&st), st.people.get(me).expect("me").ext.plate_kcal),
                (before, plate)
            );
            continue;
        }
        assert!(out.done, "{:?}", out.verdict);
        assert_eq!(
            (
                before - portions(&st),
                st.people.get(me).expect("me").ext.plate_kcal
            ),
            (used, left)
        );
    }
}

/// Every refusal of the judge has a reason a person can be told, and a handler's own reason goes before the
/// code of the verdict.
#[test]
fn every_refusal_has_a_reason_for_the_actor() {
    use RefusalCode as C;
    let all = [
        C::KeyRepeat,
        C::ActorUnknown,
        C::ActorDead,
        C::VerbUnknown,
        C::TargetUnknown,
        C::ActorSheet,
        C::ArgsSkill,
        C::ArgsDifficulty,
        C::ArgsValue,
        C::VersusNone,
        C::VersusSheet,
        C::BodySenseless,
        C::BodyNeeds,
        C::BodyUsing,
        C::BodyImpossible,
        C::BodyHeld,
        C::PlaceUnknown,
        C::PlaceNoRoad,
        C::TargetAway,
        C::TargetAsleep,
        C::AlreadyHere,
        C::Travelling,
        C::LawCustody,
        C::LawService,
        C::ActorEcon,
        C::BodyExhausted,
        C::CostMoney,
        C::CostThings,
        C::PlaceClosed,
        C::Hidden,
    ];
    for c in all {
        assert!(matches!(refuse_reason(&c.verdict()), Ok(Some(_))), "{c}");
    }
    let mut v = C::ArgsValue.verdict();
    v.code = CodeKey::new("handler.take").ok();
    v.reason = CodeKey::new("item.no_such").ok();
    assert_eq!(refuse_reason(&v), Ok(Some(RefuseReason::ThingNone)));
    v.reason = None;
    assert_eq!(refuse_reason(&v), Err("handler.take".to_string()));
}
