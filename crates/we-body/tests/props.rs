//! Property tests of the body: determinism, single death, step splitting, conservation bounds.
#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use we_body::body::{Body, BodyAction, StepCtx};
use we_body::params::BodyParams;
use we_body::profile::{make_profile, Occupation, PopulationParams};
use we_body::types::{BodyEventKind, Wound};
use we_checks::ids::WoundId;
use we_contracts::body::BodyEnv;
use we_contracts::scales::WoundKind;
use we_core::id::{ActorId, PersonId, WorldSeed};
use we_core::scale::BodyPart;
use we_core::time::Instant;

fn body(seed: u64, age: f64) -> Body {
    let p = BodyParams::default();
    let prof = make_profile(WorldSeed(seed), PersonId(1), age, None, Some(Occupation::Peasant), true, &PopulationParams::default(), &[], &p).unwrap();
    Body::new(ActorId::Person(PersonId(1)), WorldSeed(seed), prof, Instant::at_minute(10_000), &StepCtx::default(), &p).unwrap()
}

fn env(air: f64, water: bool) -> BodyEnv {
    BodyEnv { air_c: Some(air), rh: Some(0.5), wind_m_s: Some(1.0), water_c: water.then_some(air), depth_m: Some(if water { 3.0 } else { 0.0 }), ..BodyEnv::default() }
}

const PARTS: [BodyPart; 6] = [BodyPart::Head, BodyPart::Chest, BodyPart::LeftArm, BodyPart::RightArm, BodyPart::LeftLeg, BodyPart::RightLeg];

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    #[test]
    fn same_seed_same_output(seed in 0u64..1000, age in 18.0f64..70.0, air in -10.0f64..35.0, water: bool, steps in proptest::collection::vec(1.0f64..120.0, 1..12)) {
        let p = BodyParams::default();
        let run = || {
            let mut b = body(seed, age);
            let mut out = Vec::new();
            for &dt in &steps {
                b.step(dt, &env(air, water), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
            }
            (serde_json::to_string(&b).unwrap(), serde_json::to_string(&out).unwrap())
        };
        prop_assert_eq!(run(), run());
    }

    #[test]
    fn at_most_one_death_and_blood_bounded(seed in 0u64..1000, part in 0usize..6, sev in 1u8..=4, bleed in 0.0f64..800.0, dt in 5.0f64..600.0, n in 1usize..30) {
        let p = BodyParams::default();
        let mut b = body(seed, 30.0);
        let now = b.now();
        let mut out = Vec::new();
        b.add_wound(Wound::new(WoundId(1), PARTS[part], WoundKind::Cut, sev, bleed, now), &mut out);
        for _ in 0..n {
            b.step(dt, &env(20.0, false), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        }
        prop_assert!(out.iter().filter(|e| e.kind == BodyEventKind::Death).count() <= 1);
        prop_assert!(b.blood.lost_l <= b.blood_volume_l() + 1e-9);
        prop_assert!(b.blood.lost_l >= 0.0);
        prop_assert!(out.windows(2).all(|w| w[0].at <= w[1].at));
    }

    #[test]
    fn calm_step_splitting(seed in 0u64..1000, hours in 1.0f64..8.0, n in 2usize..10, air in 10.0f64..34.0) {
        let p = BodyParams::default();
        let e = env(air, false);
        let mut a = body(seed, 35.0);
        let mut b = a.clone();
        a.step(hours * 3600.0, &e, &BodyAction::default(), &StepCtx::default(), &p, &mut Vec::new());
        for _ in 0..n {
            b.step(hours * 3600.0 / n as f64, &e, &BodyAction::default(), &StepCtx::default(), &p, &mut Vec::new());
        }
        prop_assert!((a.t_s - b.t_s).abs() < 1e-6);
        // In the cold the body burns food to keep warm, and hunger leaves it less against the cold: that turns once a step, so
        // there a long step and short ones agree to a hundredth of what was burnt.
        let (ra, rb) = (&a.needs.reserves, &b.needs.reserves);
        let cold = ra.cold_kcal_day > 0.0 || rb.cold_kcal_day > 0.0;
        let (off_c, off_kcal) = if cold { (0.25, 0.01 * ra.book.heat_kcal) } else { (0.05, 2.0) };
        prop_assert!((a.thermal.core_c - b.thermal.core_c).abs() < off_c, "{} {}", a.thermal.core_c, b.thermal.core_c);
        prop_assert!((ra.store_kcal - rb.store_kcal).abs() < off_kcal, "{} {}", ra.store_kcal, rb.store_kcal);
        prop_assert!((a.needs.reserves.water_def_ml - b.needs.reserves.water_def_ml).abs() < 15.0);
        prop_assert!(a.needs.reserves.water_def_ml >= 0.0 && b.needs.reserves.water_def_ml >= 0.0);
    }
}
