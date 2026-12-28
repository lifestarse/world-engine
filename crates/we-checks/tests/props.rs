//! Property tests of the judge kernel's invariants.
#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use we_checks::actor::{Actor, DamageKind, Wound};
use we_checks::body_ref::{make_body, BodyOverrides};
use we_checks::cold::{cold_state, ColdExposure};
use we_checks::combat::advance_bleeding;
use we_checks::resolve::{degree_of, opposed, roll_d100, Env, Footing};
use we_checks::*;
use we_core::id::{ActorId, PersonId, WorldSeed};

fn src(seed: u64) -> DiceSource {
    DiceSource::new(WorldSeed(seed), DiceScope::Test)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn success_faces_equal_target(t in 1u8..=99) {
        let n = (1..=100u8).filter(|&r| degree_of(r, t).is_success()).count();
        prop_assert_eq!(n, usize::from(t));
    }

    #[test]
    fn advantage_never_hurts(t in 1u8..=99, k in any::<u64>(), seed in any::<u64>(), a in 0i32..4) {
        let s = src(seed);
        let key = RollKey::new(k);
        let plain = roll_d100(t, &s, &key, 0, 0).unwrap();
        let adv = roll_d100(t, &s, &key, a, 0).unwrap();
        let dis = roll_d100(t, &s, &key, 0, a).unwrap();
        prop_assert!(adv.roll <= plain.roll);
        prop_assert!(dis.roll >= plain.roll);
        prop_assert!(adv.degree.value() >= plain.degree.value());
        prop_assert!(dis.degree.value() <= plain.degree.value());
    }

    #[test]
    fn targets_in_range(age in 0.0f64..120.0, fit in -1.0f64..1.0, level in 0u8..=100, skill in 0u16..28,
                        modifier in -200.0f64..200.0, lux in proptest::option::of(0.0f64..1e5), d in 0usize..6) {
        let j = Judge::standard();
        let body = make_body(age, fit, &[], &BodyOverrides::new()).unwrap();
        let a = Actor::new(ActorId::Person(PersonId(1)), body).with_skill(SkillId(skill), level).unwrap();
        let ctx = CheckCtx {
            difficulty: Difficulty::ALL[d],
            env: Some(Env { lux, footing: Footing::Poor, situation: 5.0 }),
            modifier,
            tool: Some(we_checks::resolve::Tool::new(10.0, &[SkillId(skill)])),
            ..CheckCtx::default()
        };
        let p = j.compute_target(&a, SkillId(skill), &ctx).unwrap();
        if p.possible {
            prop_assert!((1..=99).contains(&p.target));
            prop_assert!(p.capacity > 0.0 && p.capacity <= 1.15);
        } else {
            prop_assert!(!p.reasons.is_empty());
        }
    }

    #[test]
    fn bleeding_composes(sev in 1u8..=5, rate in 0.0f64..800.0, t1 in 0.0f64..5000.0, t2 in 0.0f64..5000.0) {
        let mut a = Actor::new(ActorId::Person(PersonId(1)), make_body(30.0, 0.0, &[], &BodyOverrides::new()).unwrap());
        a.wounds.push(Wound { id: <WoundId as we_checks::WoundIds>::derived(1u64), part: BodyPart::LeftLeg, kind: DamageKind::Cut, severity: sev, bleed_ml_min: rate, age_s: 0.0 });
        let one = advance_bleeding(&a, t1 + t2).unwrap();
        let two = advance_bleeding(&advance_bleeding(&a, t1).unwrap(), t2).unwrap();
        prop_assert!((one.blood_lost_l - two.blood_lost_l).abs() < 1e-9);
    }

    #[test]
    fn cooling_composes(air in -40.0f64..10.0, wind in 0.0f64..15.0, clo in 0.0f64..2.0, h1 in 0.0f64..20.0, h2 in 0.0f64..20.0, water in any::<bool>(), rewarming in any::<bool>(), p_rel in 0.05f64..5.0) {
        let b = make_body(30.0, 0.0, &[], &BodyOverrides::new()).unwrap();
        let mk = |h| ColdExposure { in_water: water, ..ColdExposure::air(air, wind, clo, h) }.with_pressure(p_rel);
        let whole = cold_state(&b, &mk(h1 + h2), rewarming).unwrap();
        let first = cold_state(&b, &mk(h1), rewarming).unwrap();
        let second = cold_state(&b, &mk(h2).from_state(&first), rewarming).unwrap();
        prop_assert!((whole.core_c - second.core_c).abs() < 1e-6);
        prop_assert!(whole.core_c <= 37.0 + 1e-9);
        // thinner air never cools more
        let thin = cold_state(&b, &mk(h1 + h2).with_pressure(p_rel / 2.0), rewarming).unwrap();
        prop_assert!(thin.core_c >= whole.core_c - 1e-9);
    }

    #[test]
    fn opposed_has_one_winner(seed in any::<u64>(), k in any::<u64>(), la in 0u8..=100, lb in 0u8..=100) {
        let j = Judge::standard();
        let mk = |n, l| Actor::new(ActorId::Person(PersonId(n)), make_body(30.0, 0.0, &[], &BodyOverrides::new()).unwrap()).with_skill(SkillId::MELEE, l).unwrap();
        let (a, b) = (mk(1, la), mk(2, lb));
        let ca = j.check(&a, SkillId::MELEE, &src(seed), &RollKey::new(("a", k)), &CheckCtx::default()).unwrap();
        let cb = j.check(&b, SkillId::MELEE, &src(seed), &RollKey::new(("b", k)), &CheckCtx::default()).unwrap();
        let o = opposed(&ca, &cb, true);
        prop_assert!(o.winner != o.loser);
        prop_assert_eq!(o.active_won, o.winner == a.id);
        if o.active_won { prop_assert!(ca.success()); }
    }
}
