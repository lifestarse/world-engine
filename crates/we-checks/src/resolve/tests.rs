use super::*;
use crate::actor::{add_condition, tests::*, with_body, DamageKind, Wound};
use crate::body_ref::Body;
use crate::dice::DiceScope;
use crate::ids::WoundId;
use we_core::id::WorldSeed;
use we_core::scale::BodyPart;

fn src() -> DiceSource {
    DiceSource::new(WorldSeed(12345), DiceScope::Test)
}
fn judge() -> Judge {
    Judge::standard()
}
fn aged(age: f64) -> Actor {
    Actor::new(pid(9), Body::reference(age).unwrap())
}

#[test]
fn degree_table() {
    // p6 6.4
    let mut counts = std::collections::BTreeMap::new();
    for r in 1..=100u8 {
        *counts.entry(degree_of(r, 50).value()).or_insert(0) += 1;
    }
    assert_eq!(counts[&3], 5);
    assert_eq!(counts[&2], 11);
    assert_eq!(counts[&1], 34);
    assert_eq!(counts[&-1], 39);
    assert_eq!(counts[&-2], 10);
    assert_eq!(counts[&-3], 1);
    assert_eq!(degree_of(1, 1), Degree::Critical);
    assert_eq!(degree_of(100, 99), Degree::Fumble);
    // -4 is never rolled (we-core Degree docs): every face of every target gives Fumble or better.
    for target in 1..=99u8 {
        for roll in 1..=100u8 {
            assert_ne!(
                degree_of(roll, target),
                Degree::Impossible,
                "roll {roll} target {target}"
            );
        }
    }
    for t in 1..=99u8 {
        let ok = (1..=100u8)
            .filter(|&r| degree_of(r, t).is_success())
            .count();
        assert_eq!(ok, usize::from(t));
    }
}

#[test]
fn advantage_rules() {
    // p6 3.3 / 6.5
    for (t, n, p) in [
        (50, 1, 0.75),
        (50, -1, 0.25),
        (50, 2, 0.875),
        (50, -2, 0.125),
        (50, 5, 0.875),
    ] {
        assert!((success_probability(t, n) - p).abs() < 1e-12);
    }
    let s = src();
    let trials = 40_000u64;
    for (net, p) in [(1, 0.75), (-1, 0.25), (2, 0.875), (-2, 0.125)] {
        let (adv, dis) = if net > 0 { (net, 0) } else { (0, -net) };
        let ok = (0..trials)
            .filter(|&i| {
                roll_d100(50, &s, &RollKey::new(("adv", i)), adv, dis)
                    .unwrap()
                    .success
            })
            .count();
        assert!((ok as f64 / trials as f64 - p).abs() < 0.012, "net {net}");
    }
    for i in 0..500u64 {
        let k = RollKey::new(("cmp", i));
        let plain = roll_d100(50, &s, &k, 0, 0).unwrap();
        assert!(roll_d100(50, &s, &k, 1, 0).unwrap().roll <= plain.roll);
        assert!(roll_d100(50, &s, &k, 0, 1).unwrap().roll >= plain.roll);
        assert_eq!(roll_d100(50, &s, &k, 1, 1).unwrap(), plain);
    }
    assert!(roll_d100(0, &s, &RollKey::new(1u64), 0, 0).is_err());
    assert!(roll_d100(100, &s, &RollKey::new(1u64), 0, 0).is_err());
}

#[test]
fn worked_targets() {
    let j = judge();
    // adult 30, melee 50 -> cap .9976, target 55
    let a = adult(1).with_skill(SkillId::MELEE, 50).unwrap();
    let p = j
        .compute_target(&a, SkillId::MELEE, &CheckCtx::default())
        .unwrap();
    assert_eq!(p.target, 55);
    assert!((p.capacity - 0.9976).abs() < 5e-5);
    // age 16, climbing 0, hard -> cap .9239, target 3
    let p = j
        .compute_target(
            &aged(16.0),
            SkillId::CLIMBING,
            &CheckCtx::at(Difficulty::Hard),
        )
        .unwrap();
    assert!((p.capacity - 0.9239).abs() < 5e-5, "{}", p.capacity);
    assert_eq!(p.target, 3);
    // age 4, melee 100, routine -> cap .3322, target 38
    let kid = aged(4.0).with_skill(SkillId::MELEE, 100).unwrap();
    let p = j
        .compute_target(&kid, SkillId::MELEE, &CheckCtx::at(Difficulty::Routine))
        .unwrap();
    assert!((p.capacity - 0.3322).abs() < 5e-5, "{}", p.capacity);
    assert_eq!(p.target, 38);
    // p6 6.9: routine boosts a weak body by < 30
    let base = j
        .compute_target(&kid, SkillId::MELEE, &CheckCtx::default())
        .unwrap()
        .target;
    assert!(38 - base < 30);
    // adult melee 100 at .25 lx on ice -> env -64.03, target 21
    let m = adult(1).with_skill(SkillId::MELEE, 100).unwrap();
    let env = Env {
        lux: Some(0.25),
        footing: Footing::Ice,
        situation: 0.0,
    };
    let p = j
        .compute_target(&m, SkillId::MELEE, &CheckCtx::default().with_env(env))
        .unwrap();
    assert!(
        (p.mods.environment + 64.03).abs() < 0.005,
        "{}",
        p.mods.environment
    );
    assert_eq!(p.target, 21);
    assert!((light_modifier(0.25) + 39.03).abs() < 0.005);
    assert_eq!(light_modifier(10.0), -15.0);
    assert_eq!(light_modifier(1.0), -30.0);
    assert_eq!(light_modifier(0.01), -60.0);
    assert!(is_day(100.0) && !is_day(99.0));
}

#[test]
fn master_in_baby_body() {
    // p6 6.7
    let j = judge();
    let anatomy = TopicId::named("anatomy");
    let master = Actor::new(pid(1), Body::reference(35.0).unwrap())
        .with_skill(SkillId::MELEE, 100)
        .unwrap()
        .with_skill(SkillId::SURGERY, 100)
        .unwrap()
        .with_skill(SkillId::PERSUASION, 95)
        .unwrap()
        .with_knowledge(anatomy, 100)
        .unwrap();
    let baby = with_body(&master, Body::reference(0.2).unwrap());
    assert_eq!(knows(&baby, TopicId::of_skill(SkillId::MELEE)), 100);
    let tool = Tool::new(0.0, &[SkillId::SURGERY]);
    for s in [SkillId::MELEE, SkillId::SURGERY, SkillId::PERSUASION] {
        let ctx = CheckCtx::at(Difficulty::Routine)
            .with_dice(2, 0)
            .with_tool(tool.clone());
        let r = j.check(&baby, s, &src(), &RollKey::new("m"), &ctx).unwrap();
        assert_eq!(r.degree(), Degree::Impossible);
        assert!(r.rolls().is_empty() && r.margin().is_none());
    }
    let r1 = j
        .recall(
            &master,
            anatomy,
            &src(),
            &RollKey::new("r"),
            Difficulty::Average,
        )
        .unwrap();
    let r2 = j
        .recall(
            &baby,
            anatomy,
            &src(),
            &RollKey::new("r"),
            Difficulty::Average,
        )
        .unwrap();
    assert_eq!(r1.target, Some(95));
    assert_eq!(r2.target, Some(95));
    // p6 6.12: head wound severity 4 -> recall target < 30
    let mut hurt = master.clone();
    hurt.wounds.push(Wound {
        id: <WoundId as crate::ids::WoundIds>::derived(1u64),
        part: BodyPart::Head,
        kind: DamageKind::Blunt,
        severity: 4,
        bleed_ml_min: 0.0,
        age_s: 0.0,
    });
    let r3 = j
        .recall(
            &hurt,
            anatomy,
            &src(),
            &RollKey::new("r"),
            Difficulty::Average,
        )
        .unwrap();
    assert!(r3.target.unwrap() < 30);
    // unknown topic is impossible
    assert!(
        !j.recall(
            &master,
            TopicId::named("nothing"),
            &src(),
            &RollKey::new("r"),
            Difficulty::Average
        )
        .unwrap()
        .possible
    );
}

#[test]
fn child_master_between() {
    // p6 6.8
    let j = judge();
    let t = |a: &Actor| {
        j.compute_target(a, SkillId::MELEE, &CheckCtx::default())
            .unwrap()
            .target
    };
    let child_master = aged(8.0).with_skill(SkillId::MELEE, 100).unwrap();
    let adult_master = adult(1).with_skill(SkillId::MELEE, 100).unwrap();
    assert!(t(&child_master) < t(&adult_master));
    assert!(t(&child_master) > t(&aged(8.0)));
}

#[test]
fn tool_gate_and_quality() {
    // p6 6.10
    let j = judge();
    let a = adult(1).with_skill(SkillId::LOCKPICKING, 60).unwrap();
    let plan = |tool: Option<Tool>| {
        let ctx = CheckCtx {
            tool,
            ..CheckCtx::default()
        };
        j.compute_target(&a, SkillId::LOCKPICKING, &ctx).unwrap()
    };
    assert_eq!(plan(None).reasons, vec![ImpossibleReason::NoTool]);
    assert!(!plan(Some(Tool::new(10.0, &[SkillId::SURGERY]))).possible);
    assert!(
        plan(Some(Tool::new(-10.0, &[SkillId::LOCKPICKING]))).target
            < plan(Some(Tool::new(15.0, &[SkillId::LOCKPICKING]))).target
    );
}

#[test]
fn arm_wounds_lower_melee_not_memory() {
    // p6 6.11 (python rules: no pain)
    let j = Judge::python_parity();
    let mut a = adult(1).with_skill(SkillId::MELEE, 80).unwrap();
    let before = j
        .compute_target(&a, SkillId::MELEE, &CheckCtx::default())
        .unwrap()
        .target;
    for part in [BodyPart::LeftArm, BodyPart::RightArm] {
        a.wounds.push(Wound {
            id: <WoundId as crate::ids::WoundIds>::derived(part),
            part,
            kind: DamageKind::Cut,
            severity: 4,
            bleed_ml_min: 0.0,
            age_s: 0.0,
        });
    }
    assert!(
        j.compute_target(&a, SkillId::MELEE, &CheckCtx::default())
            .unwrap()
            .target
            < before
    );
    assert_eq!(knows(&a, TopicId::of_skill(SkillId::MELEE)), 80);
    // pain makes it worse still under the improved rules
    let with_pain = judge()
        .compute_target(&a, SkillId::MELEE, &CheckCtx::default())
        .unwrap();
    assert_eq!(with_pain.mods.pain, -30.0);
}

#[test]
fn conditions_in_checks() {
    // p6 6.40
    let j = judge();
    let a = adult(1)
        .with_skill(SkillId::MELEE, 50)
        .unwrap()
        .with_skill(SkillId::DODGE, 50)
        .unwrap();
    let t = |x: &Actor, s| j.compute_target(x, s, &CheckCtx::default()).unwrap();
    let blind = add_condition(&a, Condition::Blinded, None, 1).unwrap();
    assert!(t(&blind, SkillId::DODGE).target < t(&a, SkillId::DODGE).target);
    let prone = add_condition(&a, Condition::Prone, None, 1).unwrap();
    assert!(t(&prone, SkillId::MELEE).target < t(&a, SkillId::MELEE).target);
    assert_eq!(t(&prone, SkillId::MELEE).disadvantage, 1);
    assert!(t(&prone, SkillId::STEALTH).target > t(&a, SkillId::STEALTH).target);
    let ex = add_condition(&a, Condition::Exhausted, None, 5).unwrap();
    assert_eq!(
        t(&ex, SkillId::MELEE).reasons,
        vec![ImpossibleReason::Collapsed]
    );
    assert!(t(&ex, SkillId::COMPOSURE).possible);
    let grab = add_condition(&a, Condition::Grabbed, None, 1).unwrap();
    assert_eq!(t(&grab, SkillId::WRESTLING).mods.conditions, 0.0);
    assert_eq!(t(&grab, SkillId::MELEE).mods.conditions, -20.0);
}

#[test]
fn non_finite_rejected() {
    // p6 6.43
    let j = judge();
    let a = adult(1);
    assert!(j
        .compute_target(
            &a,
            SkillId::MELEE,
            &CheckCtx::default().with_modifier(f64::NAN)
        )
        .is_err());
    let env = Env {
        situation: f64::INFINITY,
        ..Env::default()
    };
    assert!(j
        .compute_target(&a, SkillId::MELEE, &CheckCtx::default().with_env(env))
        .is_err());
    assert!(j
        .compute_target(&a, SkillId(999), &CheckCtx::default())
        .is_err());
}

#[test]
fn opposed_rules() {
    // p6 6.21: tie -> defender; margin +1 wins
    let mk = |n, deg: Degree, m: i32| OpRoll(pid(n), deg, Some(m));
    let o = opposed(&mk(1, Degree::Success, 5), &mk(2, Degree::Success, 5), true);
    assert!(!o.active_won);
    assert_eq!(o.winner, pid(2));
    assert!(opposed(&mk(1, Degree::Success, 6), &mk(2, Degree::Success, 5), true).active_won);
    assert!(!opposed(&mk(1, Degree::Failure, 6), &mk(2, Degree::Fumble, 5), true).active_won);
    assert!(opposed(&mk(1, Degree::Failure, 6), &mk(2, Degree::Fumble, 5), false).active_won);
    let imp = OpRoll(pid(2), Degree::Impossible, None);
    assert!(opposed(&mk(1, Degree::Success, -40), &imp, true).active_won);
    assert_eq!(
        opposed(&mk(1, Degree::Critical, 0), &imp, true).degree_gap,
        7
    );
}

struct OpRoll(ActorId, Degree, Option<i32>);
impl Rolled for OpRoll {
    fn actor(&self) -> ActorId {
        self.0
    }
    fn degree(&self) -> Degree {
        self.1
    }
    fn margin(&self) -> Option<i32> {
        self.2
    }
}

#[test]
fn check_determinism_and_key_structure() {
    let j = judge();
    let a = adult(1).with_skill(SkillId::MELEE, 50).unwrap();
    let k = RollKey::new("x");
    let r1 = j
        .check(&a, SkillId::MELEE, &src(), &k, &CheckCtx::default())
        .unwrap();
    let r2 = j
        .check(&a, SkillId::MELEE, &src(), &k, &CheckCtx::default())
        .unwrap();
    assert_eq!(r1, r2);
    let j1 = serde_json::to_string(&r1).unwrap();
    assert_eq!(serde_json::from_str::<CheckResult>(&j1).unwrap(), r1);
}

#[test]
fn bridge() {
    // p6 6.48 / 6.49
    assert_eq!(
        act_key(2, Role::Actor).unwrap(),
        RollKey::new(("act", 2u64, "a"))
    );
    assert!(act_key(0, Role::Actor).is_err());
    let j = judge();
    let ex = add_condition(&adult(1), Condition::Exhausted, None, 5).unwrap();
    let spec = CheckSpec::new(SkillId::CLIMBING, Difficulty::Average);
    let r = j
        .check(
            &ex,
            spec.skill,
            &src(),
            &act_key(3, Role::Actor).unwrap(),
            &spec.ctx(None),
        )
        .unwrap();
    assert!(r.plan.reasons.contains(&ImpossibleReason::Collapsed));
    assert!(r.rolls().is_empty() && r.degree() == Degree::Impossible && r.d100.is_none());
    assert_eq!(spec.harder(2).difficulty, Difficulty::VeryHard);
    assert_eq!(spec.harder(-9).difficulty, Difficulty::Routine);
}

#[test]
fn expected_assisted_task_practice() {
    let j = judge();
    let a = adult(1).with_skill(SkillId::CRAFT, 50).unwrap();
    let p = j
        .expected_success(&a, SkillId::CRAFT, &CheckCtx::default())
        .unwrap();
    let t = j
        .compute_target(&a, SkillId::CRAFT, &CheckCtx::default())
        .unwrap()
        .target;
    assert!((p - f64::from(t) / 100.0).abs() < 1e-12);
    // assisted: helpers never lower the chance; same key, same outcome
    let h = adult(2).with_skill(SkillId::CRAFT, 90).unwrap();
    let mut helped = 0;
    let mut plain = 0;
    for i in 0..2000u64 {
        let k = RollKey::new(("lift", i));
        let r = j
            .assisted_check(&a, &[&h], SkillId::CRAFT, &src(), &k, &CheckCtx::default())
            .unwrap();
        if r.result.success() {
            helped += 1;
        }
        if j.check(&a, SkillId::CRAFT, &src(), &k, &CheckCtx::default())
            .unwrap()
            .success()
        {
            plain += 1;
        }
    }
    assert!(helped > plain);
    // extended task
    let spec = TaskSpec {
        successes_needed: 5,
        failures_allowed: 3,
    };
    let st = j
        .run_task(
            &a,
            SkillId::CRAFT,
            &src(),
            &RollKey::new("chair"),
            &CheckCtx::default(),
            &spec,
            100,
        )
        .unwrap();
    assert_ne!(st.status(&spec), TaskStatus::Ongoing);
    assert_eq!(
        st,
        j.run_task(
            &a,
            SkillId::CRAFT,
            &src(),
            &RollKey::new("chair"),
            &CheckCtx::default(),
            &spec,
            100
        )
        .unwrap()
    );
    // practice: diminishing returns, failures teach more than successes
    let g0 = practice_gain(0, Degree::Success, 10.0).unwrap();
    let g80 = practice_gain(80, Degree::Success, 10.0).unwrap();
    assert!(g0 > g80 && g80 > 0.0);
    assert!(
        practice_gain(50, Degree::Failure, 1.0).unwrap()
            > practice_gain(50, Degree::Success, 1.0).unwrap()
    );
    assert!(practice_gain(50, Degree::Success, -1.0).is_err());
    let mut m = Memory::default();
    assert_eq!(apply_practice(&mut m, SkillId::CRAFT, 1.5).unwrap(), 1);
    assert_eq!(m.progress[&SkillId::CRAFT], 500);
    assert_eq!(apply_practice(&mut m, SkillId::CRAFT, 0.5).unwrap(), 2);
    assert!(!m.progress.contains_key(&SkillId::CRAFT));
    assert_eq!(apply_practice(&mut m, SkillId::CRAFT, 500.0).unwrap(), 100);
    assert_eq!(apply_practice(&mut m, SkillId::CRAFT, -1000.0).unwrap(), 0);
    assert_eq!(disuse_decay(100, 30.0).unwrap(), 0.0);
    assert!(disuse_decay(100, 455.0).unwrap() > 2.9);
}

#[test]
fn assisted_helpers_use_leaders_tool_and_environment() {
    // A tool skill: helpers get the leader's tool, so they can help at all.
    let j = judge();
    let picks = Tool::new(10.0, &[SkillId::LOCKPICKING]);
    let ctx = CheckCtx {
        tool: Some(picks),
        ..CheckCtx::default()
    };
    let a = adult(1).with_skill(SkillId::LOCKPICKING, 50).unwrap();
    let h = adult(2).with_skill(SkillId::LOCKPICKING, 95).unwrap();
    let helper_target = j.compute_target(&h, SkillId::LOCKPICKING, &ctx).unwrap();
    assert!(helper_target.possible);
    let mut assisted = 0;
    for i in 0..300u64 {
        let r = j
            .assisted_check(
                &a,
                &[&h],
                SkillId::LOCKPICKING,
                &src(),
                &RollKey::new(("lock", i)),
                &ctx,
            )
            .unwrap();
        assert!(r.helpers[0].plan.possible);
        assert_eq!(r.helpers[0].plan.target, helper_target.target);
        if r.assisted {
            assisted += 1;
        }
    }
    assert!(assisted > 150, "assisted {assisted}/300");
    // Darkness and footing hit the helpers too.
    let dark = CheckCtx::default().with_env(Env {
        lux: Some(0.01),
        footing: Footing::Poor,
        situation: 0.0,
    });
    let ha = adult(3).with_skill(SkillId::ATHLETICS, 60).unwrap();
    let lit_t = j
        .compute_target(&ha, SkillId::ATHLETICS, &CheckCtx::default())
        .unwrap()
        .target;
    let dark_t = j
        .compute_target(&ha, SkillId::ATHLETICS, &dark)
        .unwrap()
        .target;
    assert!(dark_t < lit_t);
    let r = j
        .assisted_check(
            &a,
            &[&ha],
            SkillId::ATHLETICS,
            &src(),
            &RollKey::new("dark"),
            &dark,
        )
        .unwrap();
    assert_eq!(r.helpers[0].plan.target, dark_t);
    // The leader's own modifier and advantages do not pass to helpers.
    let boosted = CheckCtx {
        modifier: 30.0,
        advantage: 2,
        ..dark.clone()
    };
    let r = j
        .assisted_check(
            &a,
            &[&ha],
            SkillId::ATHLETICS,
            &src(),
            &RollKey::new("dark"),
            &boosted,
        )
        .unwrap();
    assert_eq!(r.helpers[0].plan.target, dark_t);
    assert_eq!(r.helpers[0].plan.advantage, 0);
}

#[test]
fn huge_advantage_counts_saturate() {
    let j = judge();
    let a = adult(1).with_skill(SkillId::ATHLETICS, 50).unwrap();
    let prone = add_condition(&a, Condition::Prone, None, 1).unwrap();
    for (adv, dis) in [
        (0, u32::MAX),
        (u32::MAX, 0),
        (u32::MAX, u32::MAX),
        (i32::MAX as u32, 0),
    ] {
        let ctx = CheckCtx::default().with_dice(adv, dis);
        let p = j.compute_target(&prone, SkillId::ATHLETICS, &ctx).unwrap();
        assert!(
            p.advantage <= MAX_ADV_COUNT as i32 + 2 && p.disadvantage <= MAX_ADV_COUNT as i32 + 2
        );
        let r = j
            .check(
                &prone,
                SkillId::ATHLETICS,
                &src(),
                &RollKey::new("sat"),
                &ctx,
            )
            .unwrap();
        let net = r.d100.as_ref().unwrap().net_advantage;
        if dis == u32::MAX && adv == 0 {
            assert_eq!(net, -2, "huge disadvantage must stay a penalty");
        }
        if adv == u32::MAX && dis == 0 {
            assert_eq!(net, 2);
        }
    }
    let plan = CheckPlan {
        advantage: i32::MIN,
        disadvantage: i32::MAX,
        ..CheckPlan::impossible(Vec::new(), 0)
    };
    assert_eq!(plan.net(), -2);
}

#[test]
fn practice_huge_gain_saturates() {
    let mut m = Memory::default();
    m.skills.insert(SkillId::CRAFT, 50);
    assert_eq!(apply_practice(&mut m, SkillId::CRAFT, 1e19).unwrap(), 100);
    assert_eq!(apply_practice(&mut m, SkillId::CRAFT, -1e19).unwrap(), 0);
    assert!(apply_practice(&mut m, SkillId::CRAFT, f64::NAN).is_err());
    assert!(apply_practice(&mut m, SkillId::CRAFT, f64::INFINITY).is_err());
}
