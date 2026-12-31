//! Tests of body steps, blood loss, heat, drowning, illness, fights, sleep, alcohol, growth, food, water, speech, movement, holds and timing.

use super::*;
use crate::profile::{make_profile, Occupation, PopulationParams};
use we_contracts::body::BodyEnv;
use we_core::id::PersonId;
use we_core::units::G0;

fn body(seed: u64) -> Body {
    let p = BodyParams::default();
    let prof = make_profile(
        WorldSeed(seed),
        PersonId(1),
        30.0,
        Some(Sex::Male),
        Some(Occupation::Peasant),
        true,
        &PopulationParams::default(),
        &[],
        &p,
    )
    .unwrap();
    Body::new(
        ActorId::Person(PersonId(1)),
        WorldSeed(seed),
        prof,
        Instant::at_minute(10_000),
        &StepCtx::default(),
        &p,
    )
    .unwrap()
}

fn land() -> BodyEnv {
    BodyEnv {
        air_c: Some(20.0),
        rh: Some(0.5),
        wind_m_s: Some(1.0),
        depth_m: Some(0.0),
        gravity_ms2: Some(G0),
        pressure_hpa: Some(1013.25),
        ..BodyEnv::default()
    }
}

#[test]
fn a_body_lives_by_the_gravity_and_the_air_of_its_place() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    // the same frost and wind take less heat in thin air
    let core = |hpa: f64| {
        let mut b = body(2);
        let env = BodyEnv {
            air_c: Some(-15.0),
            wind_m_s: Some(8.0),
            pressure_hpa: Some(hpa),
            ..land()
        };
        b.step(
            3.0 * 3600.0,
            &env,
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        b.thermal.core_c
    };
    // the shivering reserve tells nothing here: a body too cold to shiver keeps what it has left of it
    let (thin, sea) = (core(300.0), core(1013.25));
    assert!(thin > sea, "{thin} {sea}");
    // the reference values and unknown ones give the same body, only the gap differs
    let run = |env: &BodyEnv| {
        let mut b = body(2);
        b.step(
            600.0,
            env,
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        (b.thermal.clone(), b.gaps.contains(&DataGap::Pressure))
    };
    let (known, unknown) = (
        run(&land()),
        run(&BodyEnv {
            gravity_ms2: None,
            pressure_hpa: None,
            ..land()
        }),
    );
    assert_eq!(known.0, unknown.0);
    assert_eq!((known.1, unknown.1), (false, true));
    // a body lifts and falls by the gravity of the place
    let b = body(2);
    assert!(
        (b.hold_limits(G0 / 2.0, &ctx, &p).carry_kg - 2.0 * b.hold_limits(G0, &ctx, &p).carry_kg)
            .abs()
            < 1e-9
    );
    let fall = |g: f64| {
        body(2)
            .fall(6.0, crate::injury::FallSurface::Soil, g, &mut Vec::new())
            .energy_j
    };
    assert!((fall(G0 / 2.0) * 2.0 - fall(G0)).abs() < 1e-9);
}

#[test]
fn calm_day_alive_and_caps_match_sheet() {
    let p = BodyParams::default();
    let mut b = body(1);
    let mut out = Vec::new();
    let ctx = StepCtx::default();
    b.eat(2500.0, 500.0);
    b.drink(2000.0, false, false, &p);
    b.step(3600.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
    assert!(b.vit.alive);
    let caps = b.caps(&ctx, &p);
    let sheet = b.actor_sheet(&ctx, &p);
    let c2 = we_checks::actor::capacities(&sheet);
    assert!((caps.strength - c2.strength).abs() < 1e-9);
    assert!((caps.cognition - c2.cognition).abs() < 1e-9);
}

#[test]
fn wounds_in_clean_water_stay_clean() {
    let p = BodyParams::default();
    for (clean, want) in [(Some(true), false), (Some(false), true), (None, true)] {
        let mut b = body(3);
        let mut out = Vec::new();
        b.add_wound(
            Wound::new(
                WoundId(9),
                BodyPart::LeftLeg,
                WoundKind::Cut,
                1,
                0.0,
                b.now(),
            ),
            &mut out,
        );
        let env = BodyEnv {
            air_c: Some(20.0),
            water_c: Some(20.0),
            depth_m: Some(1.0),
            rh: Some(0.5),
            water_clean: clean,
            ..BodyEnv::default()
        };
        b.step(
            30.0,
            &env,
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut out,
        );
        assert_eq!(b.wounds[0].dirty_water, want, "water_clean {clean:?}");
    }
}

#[test]
fn blood_restores_after_clotting_wound() {
    let p = BodyParams::default();
    let mut b = body(3);
    let mut out = Vec::new();
    b.eat(2500.0, 500.0);
    b.drink(2000.0, false, false, &p);
    let w = Wound::new(
        WoundId(9),
        BodyPart::LeftLeg,
        WoundKind::Cut,
        3,
        60.0,
        b.now(),
    );
    b.add_wound(w, &mut out);
    // tau 900 s: 60 ml/min falls below BLEED_ACTIVE_ML_MIN after ~2.75 h
    b.step(
        4.0 * 3600.0,
        &land(),
        &BodyAction::default(),
        &StepCtx::default(),
        &p,
        &mut out,
    );
    assert!(
        !b.is_acute(&land()),
        "a clotted wound must not keep acute sub-steps"
    );
    let l0 = b.blood.lost_l;
    assert!(l0 > 0.1);
    b.step(
        24.0 * 3600.0,
        &land(),
        &BodyAction::default(),
        &StepCtx::default(),
        &p,
        &mut out,
    );
    assert!(b.blood.lost_l < l0 * 0.5, "{} -> {}", l0, b.blood.lost_l);
}

#[test]
fn blood_loss_keeps_other_cause_down_and_faints_by_state() {
    let p = BodyParams::default();
    let v = body(4).blood_volume_l();
    // already out from alcohol, BAC back to 0: the blood loss keeps it down
    let mut b = body(4);
    let mut out = Vec::new();
    b.vit.loc_cause = Some(LocCause::Alcohol);
    b.blood.lost_l = 0.45 * v;
    b.step(
        60.0,
        &land(),
        &BodyAction::default(),
        &StepCtx::default(),
        &p,
        &mut out,
    );
    assert!(b.vit.unconscious(), "{out:?}");
    assert!(!out.iter().any(|e| e.kind == BodyEventKind::Woke));
    // conscious with a loss past the faint threshold (no crossing this step): faints
    let mut b = body(4);
    let mut out = Vec::new();
    b.blood.lost_l = 0.42 * v;
    b.step(
        60.0,
        &land(),
        &BodyAction::default(),
        &StepCtx::default(),
        &p,
        &mut out,
    );
    assert_eq!(b.vit.loc_cause, Some(LocCause::BloodLoss));
    assert!(b.posture.is_lying());
}

#[test]
fn a_fight_faint_and_wake_go_through_the_body_events() {
    let mut b = body(6);
    let mut out = Vec::new();
    assert!(b.faint_from_fight(LocCause::Shock, &mut out));
    assert_eq!(b.vit.loc_cause, Some(LocCause::Shock));
    assert!(b.vit.unconscious_s > 0.0);
    assert!(out.iter().any(|e| e.kind == BodyEventKind::Faint));
    assert!(
        !b.faint_from_fight(LocCause::Asphyxia, &mut out),
        "already out"
    );
    assert_eq!(b.vit.loc_cause, Some(LocCause::Shock));
    assert!(b.wake_from_fight(&mut out));
    assert!(b.vit.conscious());
    assert!(out
        .iter()
        .any(|e| e.kind == BodyEventKind::Woke && e.cause == Some(Cause::Shock)));
    // a faint of another cause is not ended by the fight
    b.vit.loc_cause = Some(LocCause::Alcohol);
    assert!(!b.wake_from_fight(&mut out));
    assert_eq!(b.vit.loc_cause, Some(LocCause::Alcohol));
}

#[test]
fn the_fight_does_not_wake_a_body_its_blood_loss_keeps_down() {
    let p = BodyParams::default();
    for cause in [LocCause::Asphyxia, LocCause::Shock] {
        let mut b = body(6);
        let mut out = Vec::new();
        assert!(b.faint_from_fight(cause, &mut out));
        b.blood.lost_l = 0.45 * b.blood_volume_l();
        assert!(!b.wake_from_fight(&mut out), "{cause:?}");
        assert_eq!(b.vit.loc_cause, Some(LocCause::BloodLoss), "{cause:?}");
        // one faint and no waking, in the body's own step too
        b.step(
            6.0,
            &land(),
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut out,
        );
        assert!(b.vit.alive && b.vit.unconscious(), "{cause:?}: {out:?}");
        assert!(
            !out.iter().any(|e| e.kind == BodyEventKind::Woke),
            "{cause:?}: {out:?}"
        );
        assert_eq!(
            out.iter()
                .filter(|e| e.kind == BodyEventKind::Faint)
                .count(),
            1,
            "{cause:?}: {out:?}"
        );
        // he comes to when the blood is back
        b.blood.lost_l = 0.0;
        b.step(
            6.0,
            &land(),
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut out,
        );
        assert!(b.vit.conscious(), "{cause:?}: {out:?}");
    }
    // a dead body is not woken
    let mut b = body(6);
    let mut out = Vec::new();
    assert!(b.faint_from_fight(LocCause::Asphyxia, &mut out));
    assert!(b.die_from_fight(DeathCause::Asphyxia, &mut out));
    assert!(!b.wake_from_fight(&mut out));
    assert_eq!(b.vit.loc_cause, Some(LocCause::Asphyxia));
}

#[test]
fn a_choke_faint_and_a_death_in_the_fight_go_through_the_body_events() {
    let mut b = body(6);
    let mut out = Vec::new();
    assert!(b.faint_from_fight(LocCause::Asphyxia, &mut out));
    assert_eq!(b.vit.loc_cause, Some(LocCause::Asphyxia));
    assert!(b.vit.unconscious_s > 0.0);
    assert!(b.wake_from_fight(&mut out));
    assert!(b.vit.conscious());
    assert!(out
        .iter()
        .any(|e| e.kind == BodyEventKind::Woke && e.cause == Some(Cause::Breathing)));
    assert!(b.die_from_fight(DeathCause::Asphyxia, &mut out));
    assert!(!b.vit.alive);
    assert_eq!(b.vit.death_cause, Some(DeathCause::Asphyxia));
    assert!(
        !b.die_from_fight(DeathCause::BloodLoss, &mut out),
        "one death"
    );
    assert_eq!(b.vit.death_cause, Some(DeathCause::Asphyxia));
    assert_eq!(
        out.iter()
            .filter(|e| e.kind == BodyEventKind::Death)
            .count(),
        1
    );
}

#[test]
fn a_wake_from_a_choke_settles_the_hypoxia_debt() {
    let p = BodyParams::default();
    let mut b = body(6);
    let mut out = Vec::new();
    let run = |b: &mut Body, out: &mut Vec<BodyEvent>, choked: bool, steps: usize| {
        for _ in 0..steps {
            if choked {
                b.compress_chest(0.0, 5.0);
            }
            b.step(
                5.0,
                &land(),
                &BodyAction::default(),
                &StepCtx::default(),
                &p,
                out,
            );
        }
    };
    let count = |out: &[BodyEvent], k: BodyEventKind| out.iter().filter(|e| e.kind == k).count();
    // 45 s of choke, then the fight's 20 s of free breathing: 10 s of the debt are repaid
    run(&mut b, &mut out, true, 9);
    assert_eq!(b.vit.loc_cause, Some(LocCause::Asphyxia));
    run(&mut b, &mut out, false, 4);
    assert!(
        (b.asph.hypoxia_s - 35.0).abs() < 1e-6,
        "{}",
        b.asph.hypoxia_s
    );
    assert!(!b.vit.conscious());
    assert_eq!(b.airway, AirwayState::Gasping);
    assert!(b.wake_from_fight(&mut out));
    assert!(b.vit.conscious());
    assert_eq!(b.asph.hypoxia_s, 0.0);
    run(&mut b, &mut out, false, 1);
    assert_eq!(b.airway, AirwayState::Normal);
    // a second choke puts him out at the body's own line, not before it and not never
    run(&mut b, &mut out, true, 5);
    assert!(b.vit.conscious());
    run(&mut b, &mut out, true, 2);
    assert_eq!(b.vit.loc_cause, Some(LocCause::Asphyxia));
    assert_eq!(count(&out, BodyEventKind::Faint), 2);
    assert_eq!(count(&out, BodyEventKind::Woke), 1);
}

#[test]
fn a_step_with_the_head_put_under_ends_with_the_next_step() {
    let p = BodyParams::default();
    let mut b = body(6);
    b.profile.swim = 60.0;
    let mut out = Vec::new();
    let env = BodyEnv {
        air_c: Some(20.0),
        water_c: Some(28.0),
        depth_m: Some(3.0),
        rh: Some(0.5),
        ..BodyEnv::default()
    };
    let under = BodyAction {
        head_under: true,
        ..BodyAction::default()
    };
    for (act, head) in [
        (&under, HeadPos::Under),
        (&BodyAction::default(), HeadPos::Above),
    ] {
        b.step(3.0, &env, act, &StepCtx::default(), &p, &mut out);
        assert_eq!(b.water.head, head);
    }
    // on land there is nothing to be under
    b.step(3.0, &land(), &under, &StepCtx::default(), &p, &mut out);
    assert!(!b.water.diving && b.water.head == HeadPos::Above);
}

#[test]
fn heat_exhaustion_lowers_endurance_and_cognition() {
    let p = BodyParams::default();
    let mut b = body(5);
    let mut out = Vec::new();
    b.on_thermal(ThermalSignal::HeatExhaustion, 0.0, &p, &mut out);
    let m = b
        .mods
        .iter()
        .find(|m| m.name == ModName::HeatExhaustion)
        .unwrap()
        .mult;
    assert_eq!(m.endurance, 0.8);
    assert_eq!(m.cognition, 0.95);
    assert_eq!(m.strength, 1.0);
    assert_eq!(m.speed, 1.0);
}

#[test]
fn exhaustion_level_scales_strength_speed_endurance() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(6);
    let l0 = b.exhausted_level(&ctx, &p);
    let m0 = b.state_mult(&ctx, &p);
    b.thermal.core_c = 34.5;
    assert_eq!(b.exhausted_level(&ctx, &p), l0 + 1);
    let m1 = b.state_mult(&ctx, &p);
    let k = (1.0 - 0.15 * f64::from(l0 + 1)) / (1.0 - 0.15 * f64::from(l0));
    assert!((m1.speed / m0.speed - k).abs() < 1e-9);
    assert!((m1.endurance / m0.endurance - k).abs() < 1e-9);
}

#[test]
fn sleeping_met_is_one() {
    let mut b = body(7);
    let mut out = Vec::new();
    b.fall_asleep(Some(480.0), None, &StepCtx::default(), &mut out);
    if b.asleep() {
        assert_eq!(b.step_met(&BodyAction::default()), 1.0);
    }
}

#[test]
fn alcohol_events_independent_of_step_length() {
    let p = BodyParams::default();
    let run = |n: usize, dt: f64| {
        let mut b = body(8);
        let mut out = Vec::new();
        b.eat(2500.0, 500.0);
        b.drink(2000.0, false, false, &p);
        b.alcohol(300.0, false);
        for _ in 0..n {
            b.step(
                dt,
                &land(),
                &BodyAction::default(),
                &StepCtx::default(),
                &p,
                &mut out,
            );
        }
        out
    };
    let a = run(1, 21_600.0);
    let c = run(360, 60.0);
    let faint = |o: &Vec<BodyEvent>| {
        o.iter()
            .find(|e| e.kind == BodyEventKind::Faint)
            .map(|e| e.at)
    };
    assert_eq!(faint(&a).is_some(), faint(&c).is_some());
    if let (Some(x), Some(y)) = (faint(&a), faint(&c)) {
        assert_eq!(x, y);
        assert!(a.iter().any(|e| e.kind == BodyEventKind::Prone));
    }
    let kinds = |o: &Vec<BodyEvent>| o.iter().filter(|e| e.kind == BodyEventKind::Vomit).count();
    assert_eq!(kinds(&a), kinds(&c));
}

#[test]
fn bleeding_out_once() {
    let p = BodyParams::default();
    let mut b = body(2);
    let mut out = Vec::new();
    let w = Wound::new(
        WoundId(7),
        BodyPart::LeftLeg,
        WoundKind::Cut,
        5,
        500.0,
        b.now(),
    );
    b.add_wound(w, &mut out);
    for _ in 0..30 {
        b.step(
            60.0,
            &land(),
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut out,
        );
    }
    let deaths = out
        .iter()
        .filter(|e| e.kind == BodyEventKind::Death)
        .count();
    let faints = out
        .iter()
        .filter(|e| e.kind == BodyEventKind::Faint)
        .count();
    assert_eq!(deaths, 1, "{out:?}");
    assert_eq!(faints, 1);
    let fa = out
        .iter()
        .find(|e| e.kind == BodyEventKind::Faint)
        .unwrap()
        .at;
    let de = out
        .iter()
        .find(|e| e.kind == BodyEventKind::Death)
        .unwrap()
        .at;
    assert!(fa < de);
}

#[test]
fn tourniquet_saves() {
    let p = BodyParams::default();
    let mut b = body(2);
    let mut out = Vec::new();
    let w = Wound::new(
        WoundId(7),
        BodyPart::LeftLeg,
        WoundKind::Cut,
        5,
        500.0,
        b.now(),
    );
    b.add_wound(w, &mut out);
    b.step(
        60.0,
        &land(),
        &BodyAction::default(),
        &StepCtx::default(),
        &p,
        &mut out,
    );
    assert!(b.aid(
        we_contracts::scales::AidKind::Tourniquet,
        Some(WoundId(7)),
        we_core::scale::Degree::Success
    ));
    for _ in 0..30 {
        b.step(
            60.0,
            &land(),
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut out,
        );
    }
    assert!(b.vit.alive);
    assert_eq!(b.caps(&StepCtx::default(), &p).speed, 0.0);
}

#[test]
fn deterministic() {
    let p = BodyParams::default();
    let run = || {
        let mut b = body(9);
        let mut out = Vec::new();
        let env = BodyEnv {
            air_c: Some(10.0),
            water_c: Some(12.0),
            depth_m: Some(3.0),
            rh: Some(0.8),
            ..BodyEnv::default()
        };
        for _ in 0..120 {
            b.step(
                3.0,
                &env,
                &BodyAction {
                    swim: SwimMode::Swim,
                    ..BodyAction::default()
                },
                &StepCtx::default(),
                &p,
                &mut out,
            );
        }
        (
            serde_json::to_string(&b).unwrap(),
            serde_json::to_string(&out).unwrap(),
        )
    };
    assert_eq!(run(), run());
}

#[test]
fn step_splitting_land() {
    let p = BodyParams::default();
    let env = BodyEnv {
        air_c: Some(-5.0),
        rh: Some(0.5),
        wind_m_s: Some(3.0),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let mut a = body(3);
    a.clothing.clo = 1.5;
    a.clothing.worn = true;
    let mut b = a.clone();
    let (mut oa, mut ob) = (Vec::new(), Vec::new());
    a.step(
        6.0 * 3600.0,
        &env,
        &BodyAction::default(),
        &StepCtx::default(),
        &p,
        &mut oa,
    );
    for _ in 0..36 {
        b.step(
            600.0,
            &env,
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut ob,
        );
    }
    assert!(
        (a.thermal.core_c - b.thermal.core_c).abs() < 0.05,
        "{} {}",
        a.thermal.core_c,
        b.thermal.core_c
    );
    assert!((a.needs.reserves.store_kcal - b.needs.reserves.store_kcal).abs() < 1.0);
    // the water deficit floors at zero (excess is urine), so a split step differs by a few ml in 6 h
    assert!(
        (a.needs.reserves.water_def_ml - b.needs.reserves.water_def_ml).abs() < 10.0,
        "{} {} {:?}",
        a.needs.reserves.water_def_ml,
        b.needs.reserves.water_def_ml,
        (a.needs.reserves.gut_ml, a.thermal.core_c, b.thermal.core_c)
    );
}

#[test]
fn drowning_non_swimmer() {
    let p = BodyParams::default();
    let mut b = body(4);
    b.profile.swim = 0.0;
    b.clothing.armor.push(we_contracts::body::SubmergedMass {
        kg: 20.0,
        density_kg_m3: 7800.0,
    });
    let env = BodyEnv {
        air_c: Some(20.0),
        water_c: Some(18.0),
        depth_m: Some(5.0),
        rh: Some(0.5),
        ..BodyEnv::default()
    };
    let mut out = Vec::new();
    for _ in 0..200 {
        b.step(
            3.0,
            &env,
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut out,
        );
    }
    assert!(out.iter().any(|e| e.kind == BodyEventKind::Aspirate));
    assert!(out.iter().any(|e| e.kind == BodyEventKind::Faint));
    assert!(!b.vit.alive);
    assert!(
        out.iter()
            .filter(|e| e.kind == BodyEventKind::Death)
            .count()
            <= 1
    );
}

#[test]
fn sleep_cycle_events() {
    let p = BodyParams::default();
    let mut b = body(5);
    let ctx = StepCtx::default();
    let mut out = Vec::new();
    b.fall_asleep(Some(60.0), None, &ctx, &mut out);
    assert!(b.asleep());
    b.step(
        30.0 * 60.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut out,
    );
    assert!(b.asleep());
    b.step(
        40.0 * 60.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut out,
    );
    assert!(!b.asleep());
    assert!(out.iter().any(|e| e.kind == BodyEventKind::Woke));
    assert!(b.woke.is_some());
}

#[test]
fn strike_and_illness() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut a = body(7);
    let mut d = body(8);
    d.id = ActorId::Person(PersonId(2));
    let cat = we_checks::combat::Catalog::standard();
    let sword = cat.weapon("sword").unwrap().clone();
    let (mut oa, mut od) = (Vec::new(), Vec::new());
    let mut hits = 0;
    for i in 0..20u64 {
        let r = strike(
            &mut a,
            &mut d,
            &sword,
            &we_checks::combat::AttackOpts::default(),
            1,
            &ctx,
            &p,
            &RollKey::new(("t", i)),
            &mut oa,
            &mut od,
        )
        .unwrap();
        if r.hit {
            hits += 1;
        }
    }
    assert!(hits > 0);
    assert!(!d.wounds.is_empty() || !d.vit.alive);
    let cold = IllnessId::named("common_cold");
    let mut sick = 0;
    for s in 0..20u64 {
        let mut b = body(100 + s);
        let mut out = Vec::new();
        b.step_daily(
            &[(cold, 10)],
            &land(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut out,
        );
        if !b.illnesses.is_empty() {
            sick += 1;
            for _ in 0..14 {
                b.eat(2500.0, 500.0);
                b.drink(2500.0, false, false, &p);
                b.step_daily(&[], &land(), &BodyAction::default(), &ctx, &p, &mut out);
            }
            assert!(b.vit.alive);
            assert!(b.illnesses.is_empty(), "the cold passes");
            assert!(out
                .iter()
                .any(|e| matches!(e.kind, BodyEventKind::Recovered { .. })));
            assert!(!b.expose(cold, 0.1, &p), "safe after recovery");
        }
    }
    assert!(sick > 0);
}

#[test]
fn speech_and_mover() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let b = body(11);
    let s = b.speech_budget(10.0, we_contracts::scales::Volume::Normal, &ctx, &p);
    assert!(s.syllables > 0);
    let mv = b.mover_view(0.0, &ctx, &p);
    let v = crate::locomotion::speed_ms(
        &mv,
        crate::locomotion::Gait::Walk,
        &crate::locomotion::MoveEnv::default(),
        &p,
    );
    assert!(v > 0.8 && v < 2.0, "{v}");
}

#[test]
fn spent_effort_slows_a_mover_once() {
    use crate::locomotion::{speed_ms, sprint_ms, swim_speed, Gait, MoveEnv, MoverView};
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut rested = body(11);
    rested.profile.swim = 45.0;
    let mut spent = rested.clone();
    spent.effort.w_bal_j = 0.0;
    // an empty W' also adds one Exhausted level (s06 3.27)
    let level = rested.exhausted_level(&ctx, &p);
    assert_eq!(spent.exhausted_level(&ctx, &p), level + 1);
    let exhausted = (1.0 - 0.15 * f64::from(level + 1)) / (1.0 - 0.15 * f64::from(level));
    let effort = exertion::effort_mods(0.0, &p).speed;
    assert!(effort < 1.0);
    let (a, b) = (
        rested.mover_view(0.0, &ctx, &p),
        spent.mover_view(0.0, &ctx, &p),
    );
    let check = |what: &str, share: f64, f: &dyn Fn(&MoverView) -> f64| {
        let (r, s) = (f(&a), f(&b));
        assert!(
            r > 0.0 && (s / r - share).abs() < 1e-9,
            "{what}: {s} of {r}, not {share}"
        );
    };
    let flat = MoveEnv::default();
    for gait in [Gait::Walk, Gait::Run, Gait::Sprint] {
        check(&format!("{gait:?}"), effort * exhausted, &|v| {
            speed_ms(v, gait, &flat, &p)
        });
    }
    check("swim", effort * exhausted, &|v| swim_speed(v, &p));
    check("crawl", effort * exhausted, &|v| {
        speed_ms(
            &MoverView {
                lying: true,
                ..v.clone()
            },
            Gait::Walk,
            &flat,
            &p,
        )
    });
    // where the water sets the pace, the legs do not matter and the effort still does (s06 3.6)
    let wade = MoveEnv {
        depth_m: 1.0,
        ..MoveEnv::default()
    };
    check("wade", effort, &|v| speed_ms(v, Gait::Walk, &wade, &p));
    // the force of the hands holds the effort once too (s06 3.5)
    let force = |b: &Body| b.timing_view(0.0, &flat, 240.0, &ctx, &p).max_force_n;
    let share = exertion::effort_mods(0.0, &p).strength * exhausted;
    let (r, s) = (force(&rested), force(&spent));
    assert!(
        r > 0.0 && (s / r - share).abs() < 1e-9,
        "force: {s} of {r}, not {share}"
    );
    // the split keeps the capacity whole, and a dash runs at it
    for (body, view) in [(&rested, &a), (&spent, &b)] {
        let caps = body.caps(&ctx, &p);
        assert!((view.speed_cap * view.effort_speed - caps.speed).abs() < 1e-12);
        assert_eq!(view.strength, caps.strength);
        let dash = body.timing_view(0.0, &flat, 240.0, &ctx, &p).sprint_ms;
        assert!(
            (dash
                - sprint_ms(&MoverView {
                    speed_cap: caps.speed,
                    ..view.clone()
                }))
            .abs()
                < 1e-9,
            "{dash}"
        );
    }
}

#[test]
fn alcohol_coma_and_vomit() {
    let p = BodyParams::default();
    let mut b = body(6);
    let mut out = Vec::new();
    b.alcohol(250.0, false);
    b.step(
        120.0 * 60.0,
        &land(),
        &BodyAction::default(),
        &StepCtx::default(),
        &p,
        &mut out,
    );
    // the one lethal roll per episode fires when the potential peak reaches 3.5 (it may end the run first)
    assert!(
        out.iter().any(|e| e.kind == BodyEventKind::Vomit) || !b.vit.alive,
        "{out:?}"
    );
    assert!(b.vit.unconscious() || !b.vit.alive);
}

// ---------------------------------------------------------------- integration v2 (T1, WB-07, WB-08, SIM-29)

use crate::needs::EARTH_DAY_MIN;

/// An illness lasts its standard days, however long the day of the planet is: recovery and the end of the
/// immunity come at the same minute.
#[test]
fn an_illness_does_not_follow_the_day_of_the_planet() {
    let p = BodyParams::default();
    let cold = IllnessId::named("common_cold");
    for day_min in [720.0, 1440.0, 2880.0] {
        let mut b = person(4, 35.0, Sex::Male, day_min);
        let since = b.now_min();
        b.illnesses.push(crate::illness::Illness {
            id: cold,
            since,
            days: 7,
            severe: false,
        });
        let mut out = Vec::new();
        for d in 0..18 {
            assert!(b.vit.alive, "{day_min} day {d}");
            live_day(&mut b, day_min, &BodyAction::default(), true, &p);
            let sick = b.now_min() < since + 9.0 * EARTH_DAY_MIN;
            assert_eq!(!b.illnesses.is_empty(), sick, "{day_min} day {d}");
            out.push(sick);
        }
        assert!(out.contains(&false), "{day_min}: it passes");
        assert_eq!(
            b.immune.get(&cold),
            Some(&Some(since + (9.0 + 365.0) * EARTH_DAY_MIN)),
            "{day_min}"
        );
    }
}

fn person(seed: u64, age: f64, sex: Sex, day_min: f64) -> Body {
    let p = BodyParams::default();
    let ctx = StepCtx {
        day_min,
        local_min: 0.0,
    };
    let prof = make_profile(
        WorldSeed(seed),
        PersonId(7),
        age,
        Some(sex),
        Some(Occupation::Peasant),
        true,
        &PopulationParams::default(),
        &[],
        &p,
    )
    .unwrap();
    let mut b = Body::new(
        ActorId::Person(PersonId(7)),
        WorldSeed(seed),
        prof,
        Instant::at_minute(10_000),
        &ctx,
        &p,
    )
    .unwrap();
    b.clothing.clo = 1.0;
    b.clothing.worn = true;
    b
}

/// One local day as the daily tick lives it: the day's ration (what the body spends and the
/// water norm turns over, per Earth minute, what the air has cost it of late, plus what it owes), then one step over the day.
fn live_day(b: &mut Body, day_min: f64, act: &BodyAction, sleep: bool, p: &BodyParams) {
    let ctx = StepCtx {
        day_min,
        local_min: 0.0,
    };
    let mut out = Vec::new();
    if sleep {
        b.fall_asleep(None, None, &ctx, &mut out);
    }
    let r = &b.needs.reserves;
    let grows = (b.besides_kcal_day(day_min) + r.cold_kcal_day) * day_min / EARTH_DAY_MIN;
    let kcal = b.spend_kcal(day_min, act) + grows + r.owed_kcal();
    let ml = r.water_norm_ml_day * day_min / EARTH_DAY_MIN + (r.water_def_ml - r.gut_ml).max(0.0);
    b.eat(kcal, 0.0);
    b.drink(ml, false, false, p);
    b.step(day_min * 60.0, &land(), act, &ctx, p, &mut out);
}

#[test]
fn spend_kcal_is_the_ledger_debit_per_earth_minute() {
    let p = BodyParams::default();
    for day_min in [1130.0, 1440.0, 1706.0] {
        let mut b = person(4, 35.0, Sex::Male, day_min);
        // a full store, so the half day's spend comes out of it and no tissue is burned
        let cap = b.needs.reserves.food_cap(day_min, &p);
        b.needs.reserves.store_kcal = cap;
        b.needs.reserves.gut_kcal = 0.0;
        let r0 = b.needs.reserves.clone();
        let mut r = r0.clone();
        let loss = StepLosses {
            met: 1.6,
            ..StepLosses::default()
        };
        r.step(day_min / 2.0, &loss, day_min, &p);
        let spent = r0.spend_kcal(day_min / 2.0, 1.6, 0.0);
        assert!(spent < cap);
        assert!(
            (cap - r.store_kcal - spent).abs() < 1e-6,
            "{day_min}: {} vs {spent}",
            cap - r.store_kcal
        );
        assert_eq!((r.kg, r.fat_kg), (r0.kg, r0.fat_kg));
        // per Earth minute: a local day of 1130 min spends 1130/1440 of an Earth day's BMR at rest
        assert!(
            (r0.spend_kcal(day_min, 1.0, 0.0) - r0.bmr() * day_min / EARTH_DAY_MIN).abs() < 1e-9
        );
    }
}

#[test]
fn fed_its_spend_a_body_keeps_its_weight_for_a_year() {
    let p = BodyParams::default();
    for day_min in [1130.0, 1706.0] {
        // an adult awake at a light activity, and one put to sleep each day as off screen
        for (sleep, met) in [(false, Some(1.5)), (true, None)] {
            let mut b = person(5, 40.0, Sex::Female, day_min);
            let kg0 = b.needs.reserves.kg;
            let act = BodyAction {
                met,
                ..BodyAction::default()
            };
            for d in 0..365 {
                live_day(&mut b, day_min, &act, sleep, &p);
                let kg = b.needs.reserves.kg;
                assert!(b.vit.alive, "{day_min} day {d}");
                assert!(
                    (kg / kg0 - 1.0).abs() <= 0.10,
                    "{day_min} sleep={sleep} day {d}: {kg} vs {kg0}"
                );
                // the physical body carries the ledger's mass
                assert_eq!(b.phys.mass_kg, kg);
                assert_eq!(b.profile.kg, kg);
            }
        }
    }
}

#[test]
fn a_fed_toddler_grows_along_its_curve() {
    let p = BodyParams::default();
    for day_min in [1130.0, 1706.0] {
        let mut b = person(6, 2.2, Sex::Female, day_min);
        let prof0 = b.profile.clone();
        let age0 = b.profile.age;
        let act = BodyAction::default();
        let mut minutes = 0.0;
        for _ in 0..365 {
            live_day(&mut b, day_min, &act, true, &p);
            minutes += day_min;
            b.grow_to(age0 + minutes / (365.25 * EARTH_DAY_MIN))
                .unwrap();
        }
        let want = prof0.grow(b.profile.age).unwrap();
        let kg = b.needs.reserves.kg;
        assert!(
            (kg / want.kg - 1.0).abs() <= 0.10,
            "{day_min}: {kg} vs curve {}",
            want.kg
        );
        // The growth of the last day is still due.
        assert!((b.needs.reserves.cm - want.cm).abs() < 0.1);
        assert!(b.needs.reserves.cm > prof0.cm);
    }
}

#[test]
fn grow_to_ages_the_reserves_and_the_physical_body() {
    // a two-year-old one year on: taller, heavier, a higher BMR and water norm
    let mut kid = person(8, 2.0, Sex::Male, 1440.0);
    let r0 = kid.needs.reserves.clone();
    let (bmr0, cm0) = (r0.bmr(), kid.profile.cm);
    kid.grow_to(3.0).unwrap();
    assert_eq!(kid.needs.reserves.kg, r0.kg, "age alone adds no tissue");
    let kid = built(kid);
    let r = &kid.needs.reserves;
    assert_eq!(r.age, 3.0);
    assert_eq!(kid.profile.age, 3.0);
    assert!(
        kid.profile.cm > cm0 && r.cm == kid.profile.cm,
        "{} {}",
        cm0,
        kid.profile.cm
    );
    assert!((kid.phys.height_m - r.cm / 100.0).abs() < 1e-9);
    assert!(r.kg > r0.kg && r.kg0 > r0.kg0 && r.lean_kg > r0.lean_kg && r.lean0_kg > r0.lean0_kg);
    assert_eq!(kid.phys.mass_kg, r.kg);
    assert!(r.bmr() != bmr0 && r.bmr() > bmr0, "{} {}", bmr0, r.bmr());
    assert!(r.water_norm_ml_day > r0.water_norm_ml_day);
    // the store keeps its state (ageing is not a meal)
    assert_eq!(r.store_kcal, r0.store_kcal);
    assert_eq!(r.water_def_ml, r0.water_def_ml);
    // an adult a year on: same mass and height (energy balance alone moves the mass), BMR 5 kcal lower
    let mut man = person(9, 47.57, Sex::Male, 1440.0);
    let a0 = man.needs.reserves.clone();
    man.grow_to(48.57).unwrap();
    let a = &man.needs.reserves;
    assert_eq!(a.age, 48.57);
    assert_eq!((a.kg, a.cm, a.kg0), (a0.kg, a0.cm, a0.kg0));
    assert!((a0.bmr() - a.bmr() - 5.0).abs() < 1e-9);
    assert_eq!(man.phys.mass_kg, a.kg);
    assert_eq!(man.profile.kg, a.kg);
}

/// The child has eaten until it has grown all it was due.
fn built(mut b: Body) -> Body {
    for _ in 0..10_000 {
        if b.needs.reserves.due.kg() < 1e-9 {
            break;
        }
        b.pass_rested(1440.0);
    }
    // The norms follow the mass at the next birthday.
    let age = b.profile.age;
    b.grow_to(age).unwrap();
    b
}

/// The masses and the height a child has grown to.
fn build(b: &Body) -> [(&'static str, f64); 4] {
    let r = &b.needs.reserves;
    [
        ("cm", b.profile.cm),
        ("reserves cm", r.cm),
        ("kg", r.kg),
        ("kg0", r.kg0),
    ]
}

fn assert_same_build(a: &Body, b: &Body, tol: f64, what: &str) {
    for ((name, x), (_, y)) in build(a).into_iter().zip(build(b)) {
        assert!((x - y).abs() < tol, "{what}: {name} {x} vs {y}");
    }
}

#[test]
fn growth_ends_at_20_also_inside_one_call() {
    for sex in [Sex::Male, Sex::Female] {
        let start = person(8, 15.0, sex, 1440.0);
        let mut one = start.clone();
        one.grow_to(35.0).unwrap();
        let one = built(one);
        let mut two = start.clone();
        two.grow_to(20.0).unwrap();
        let mut two = built(two);
        let at_20 = two.clone();
        two.grow_to(35.0).unwrap();
        assert_eq!((one.profile.age, one.needs.reserves.age), (35.0, 35.0));
        assert_same_build(&one, &two, 1e-9, "15 to 35 against 15 to 20 to 35");
        assert_same_build(&one, &at_20, 1e-9, "35 against 20");
        assert!((one.needs.reserves.bmr() - two.needs.reserves.bmr()).abs() < 1e-9);
        assert!(at_20.needs.reserves.kg > start.needs.reserves.kg);
    }
}

#[test]
fn growth_tissue_follows_the_curve_whatever_the_step() {
    for sex in [Sex::Male, Sex::Female] {
        let start = person(8, 10.0, sex, 1440.0);
        // The share of fat changes its formula at 16, so only the whole of the growth is free of the step.
        let daily = |mut b: Body| {
            for d in 1..=3650_u32 {
                b.grow_to(10.0 + f64::from(d) / 365.0).unwrap();
            }
            built(b)
        };
        let mut one = start.clone();
        one.grow_to(20.0).unwrap();
        let one = built(one);
        let many = daily(start.clone());
        assert_same_build(&one, &many, 1e-6, "one call against daily calls");
        // the same person generated at 20
        let adult = person(8, 20.0, sex, 1440.0);
        assert_same_build(&many, &adult, 1e-6, "grown against generated");
        // a deficit of the ledger is neither healed nor deepened by growth
        let mut thin = start.clone();
        let r = &mut thin.needs.reserves;
        r.fat_kg -= 1.0;
        r.lean_kg -= 0.5;
        r.kg = r.fat_kg + r.lean_kg;
        let mut thin_one = thin.clone();
        thin_one.grow_to(20.0).unwrap();
        let thin_one = built(thin_one);
        let thin_many = daily(thin);
        assert_same_build(
            &thin_one,
            &thin_many,
            1e-6,
            "thin: one call against daily calls",
        );
        let r = &thin_many.needs.reserves;
        assert!(
            (r.kg0 - r.kg - 1.5).abs() < 1e-3 && (r.lean0_kg - r.lean_kg - 0.5).abs() < 1e-3,
            "{r:?}"
        );
    }
}

#[test]
fn growth_takes_no_more_fat_than_the_body_has() {
    // the adult formula gives a boy less fat than the child one: at 16 his curve sheds some
    let mut boy = person(8, 15.9, Sex::Male, 1440.0);
    let r = &mut boy.needs.reserves;
    r.lean_kg = r.kg - 0.5;
    r.fat_kg = r.kg - r.lean_kg;
    let kg = r.kg;
    let dk = boy.profile.grow(16.1).unwrap().kg - kg;
    assert!(dk > 0.0);
    boy.grow_to(16.1).unwrap();
    let boy = built(boy);
    let r = &boy.needs.reserves;
    assert!((r.fat_kg - 0.5).abs() < 1e-3, "{}", r.fat_kg);
    assert!((r.kg0 - (kg + dk)).abs() < 1e-3, "{} vs {}", r.kg0, kg + dk);
    assert_eq!(boy.phys.mass_kg, r.kg);
}

#[test]
fn a_refused_grow_to_changes_nothing() {
    let mut kid = person(8, 2.0, Sex::Male, 1440.0);
    kid.sync_mass();
    kid.profile.fitness = 2.0; // outside the -1..=1 the physical body accepts
    let (reserves, profile) = (kid.needs.reserves.clone(), kid.profile.clone());
    for _ in 0..3 {
        assert!(kid.grow_to(3.0).is_err());
        assert_eq!(kid.needs.reserves, reserves, "no growth without its age");
        assert_eq!(kid.profile, profile);
    }
    kid.profile.fitness = 0.0;
    kid.grow_to(3.0).unwrap();
    assert_eq!((kid.profile.age, kid.needs.reserves.age), (3.0, 3.0));
    assert!(built(kid).needs.reserves.kg > reserves.kg);
}

#[test]
fn watered_at_the_norm_nobody_stays_dry_or_thirsty() {
    let p = BodyParams::default();
    for day_min in [1130.0, 1706.0] {
        for (age, sex) in [(35.0, Sex::Male), (30.0, Sex::Female), (2.2, Sex::Female)] {
            let mut b = person(10, age, sex, day_min);
            let act = BodyAction::default();
            for d in 0..30 {
                live_day(&mut b, day_min, &act, true, &p);
                let r = &b.needs.reserves;
                let pct = r.dehydration_pct();
                assert!(
                    pct < 1.0,
                    "{day_min} age {age} day {d}: {pct} % ({} ml)",
                    r.water_def_ml
                );
                let ctx = StepCtx {
                    day_min,
                    local_min: 0.0,
                };
                let nv = b.needs_view(&ctx, &p);
                assert_eq!(
                    (nv.water_level, nv.felt_water_level, nv.food_level),
                    (0, 0, 0),
                    "{day_min} age {age} day {d}"
                );
                if age < 14.0 {
                    assert_eq!(b.pain, 0.0, "{day_min} toddler day {d}");
                }
            }
        }
    }
}

#[test]
fn a_toddler_gets_a_childs_water_norm() {
    let b = person(11, 2.2, Sex::Female, 1440.0);
    let r = &b.needs.reserves;
    assert!(
        r.water_norm_ml_day < 0.7 * crate::needs::water_norm_ml_day(Some(Sex::Female)),
        "{}",
        r.water_norm_ml_day
    );
    assert_eq!(
        r.water_norm_ml_day,
        crate::needs::holliday_segar_ml_day(r.kg)
    );
}

#[test]
fn a_wound_outside_the_schema_neither_bleeds_nor_heals() {
    let p = BodyParams::default();
    let mut b = body(12);
    let mut out = Vec::new();
    let now = b.now();
    let mut bad = Wound::new(WoundId(1), BodyPart::LeftArm, WoundKind::Cut, 2, 30.0, now);
    bad.severity = 9; // outside 0..=5
    b.wounds.push(bad.clone());
    b.add_wound(
        Wound::new(
            WoundId(2),
            BodyPart::RightLeg,
            WoundKind::Blunt,
            1,
            0.0,
            now,
        ),
        &mut out,
    );
    b.step(
        3.0 * 1440.0 * 60.0,
        &land(),
        &BodyAction::default(),
        &StepCtx::default(),
        &p,
        &mut out,
    );
    assert!(b.gaps.contains(&DataGap::WoundRow));
    let last = b.wounds.last().unwrap();
    assert_eq!(last, &bad, "unchanged and after the valid ones");
    assert_eq!(b.blood.lost_l, 0.0, "the unfit wound did not bleed");
    assert!(
        b.wounds
            .iter()
            .filter(|w| w.id == WoundId(2))
            .all(|w| w.healed > 0.0)
            || !b.wounds.iter().any(|w| w.id == WoundId(2))
    );
    // a clean body has no gap
    let mut c = body(12);
    c.step(
        60.0,
        &land(),
        &BodyAction::default(),
        &StepCtx::default(),
        &p,
        &mut out,
    );
    assert!(!c.gaps.contains(&DataGap::WoundRow));
    assert!(Wound::new(WoundId(3), BodyPart::Head, WoundKind::Cut, 5, 1.0, now).fits_schema());
    let mut h = Wound::new(WoundId(3), BodyPart::Head, WoundKind::Cut, 1, 1.0, now);
    h.healed = 1.5;
    assert!(!h.fits_schema());
}

#[test]
fn timing_view_times_actions_of_this_body() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let b = body(13);
    let env = crate::locomotion::MoveEnv::default();
    let v = b.timing_view(0.0, &env, 240.0, &ctx, &p);
    assert!(v.walk_ms > 0.8 && v.sprint_ms > v.walk_ms);
    let door = crate::timing::action_seconds(&crate::timing::ActionKind::DoorOpen, &v, &p);
    assert!(door.is_finite() && door > 0.0);
}

#[test]
fn hold_limits_are_those_of_the_carry_plan() {
    use crate::locomotion::{carry_plan, MoveEnv};
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let rested = body(13);
    let mut hurt = rested.clone();
    hurt.wounds = vec![Wound::new(
        WoundId(1),
        BodyPart::RightArm,
        WoundKind::Cut,
        3,
        0.0,
        hurt.now(),
    )];
    let mut spent = rested.clone();
    spent.effort.w_bal_j = 0.0;
    let env = MoveEnv::default();
    for b in [&rested, &hurt, &spent] {
        let lim = b.hold_limits(G0, &ctx, &p);
        let v = b.timing_view(0.0, &env, 240.0, &ctx, &p);
        assert_eq!(lim.hands, 2);
        for kg in [0.5, 10.0, 0.99 * lim.carry_kg, 1.01 * lim.carry_kg, 500.0] {
            let plan = carry_plan(&v.mover, v.max_force_n, kg, &env, 10.0, G0, &p);
            assert_eq!(plan.limit_kg, lim.carry_kg);
            assert_eq!(plan.possible, lim.load_ok(kg), "{kg} kg of {lim:?}");
            assert_eq!(
                plan.possible,
                lim.can_hold(kg, 0.0, 0),
                "{kg} kg in both hands of {lim:?}"
            );
        }
    }
    let full = rested.hold_limits(G0, &ctx, &p);
    assert!(full.can_hold(5.0, 0.0, 1) && !full.can_hold(5.0, 0.0, 2));
    for (what, b) in [("wounded", &hurt), ("spent", &spent)] {
        let less = b.hold_limits(G0, &ctx, &p);
        assert!(
            less.carry_kg < full.carry_kg && less.one_hand_kg < full.one_hand_kg,
            "{what}: {less:?} of {full:?}"
        );
        let kg = 0.99 * full.carry_kg;
        assert!(
            full.can_hold(kg, 0.0, 0) && !less.can_hold(kg, 0.0, 0),
            "{what}"
        );
    }
}

#[test]
fn an_arm_that_is_out_has_no_hand_and_the_senseless_hold_nothing() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut sound = body(13);
    sound.profile.old_wounds.clear();
    let full = sound.hold_limits(G0, &ctx, &p);
    let cut = |part: BodyPart, id: u64, severity: u8| {
        Wound::new(
            WoundId(id),
            part,
            WoundKind::Cut,
            severity,
            0.0,
            sound.now(),
        )
    };
    let mut tied = cut(BodyPart::LeftArm, 1, 1);
    tied.tourniquet_s = Some(0.0);
    let mut lost = cut(BodyPart::LeftArm, 1, 3);
    lost.limb_told = 2;
    for w in [cut(BodyPart::LeftArm, 1, 5), tied, lost] {
        let mut b = sound.clone();
        b.wounds = vec![w];
        let one = b.hold_limits(G0, &ctx, &p);
        assert_eq!((one.hands, b.hands_work()), (1, [true, false]));
        assert!(
            (one.one_hand_kg - full.one_hand_kg).abs() < 1e-9,
            "the sound hand is as strong: {one:?} of {full:?}"
        );
        assert!(one.can_hold(5.0, 0.0, 0) && !one.can_hold(5.0, 0.0, 1));
        b.wounds.push(cut(BodyPart::RightArm, 2, 5));
        assert!(
            !b.hold_limits(G0, &ctx, &p).can_hold(0.1, 0.0, 0),
            "both arms out"
        );
    }
    // a leg is not a hand
    let mut lame = sound.clone();
    lame.wounds = vec![cut(BodyPart::LeftLeg, 1, 5)];
    assert_eq!(lame.hold_limits(G0, &ctx, &p), full);

    let mut out = sound.clone();
    out.vit.loc_cause = Some(LocCause::Shock);
    let mut dead = sound.clone();
    dead.vit.alive = false;
    for b in [&out, &dead] {
        let lim = b.hold_limits(G0, &ctx, &p);
        assert_eq!(lim.hands, 0);
        assert!(!lim.can_hold(0.1, 0.0, 0) && !lim.load_ok(0.1), "{lim:?}");
    }
}

#[test]
fn exhausted_counts_once_and_a_healed_leg_carries() {
    use we_checks::actor::{capacities, Capacities, Condition};
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(13);
    b.thermal.core_c = 34.5;
    b.effort.w_bal_j = 0.0;
    let mut healed = b.clone();
    let mut leg = Wound::new(
        WoundId(1),
        BodyPart::LeftLeg,
        WoundKind::Cut,
        5,
        0.0,
        b.now(),
    );
    leg.healed = 0.8;
    healed.wounds = vec![leg];
    let ten = |c: &Capacities| {
        [
            c.strength,
            c.speed,
            c.reaction,
            c.agility,
            c.fine,
            c.endurance,
            c.speech,
            c.cognition,
            c.vision,
            c.hearing,
        ]
    };
    for x in [&b, &healed] {
        assert_eq!(x.exhausted_level(&ctx, &p), 2);
        let sheet = x.actor_sheet(&ctx, &p);
        let (of_sheet, own) = (capacities(&sheet), x.caps(&ctx, &p));
        for (i, (a, c)) in ten(&of_sheet).into_iter().zip(ten(&own)).enumerate() {
            assert!((a - c).abs() < 1e-9, "capacity {i}: {a} vs {c}");
        }
        assert!(own.speed > 0.0);
        // the condition is on the sheet: its share of the speed is the one of level 2, taken once
        let mut rested = sheet.clone();
        rested.conditions.remove(&Condition::Exhausted);
        assert!((of_sheet.speed / capacities(&rested).speed - 0.70).abs() < 1e-9);
        let skills = we_checks::SkillRegistry::standard();
        let melee = skills.get(we_core::scale::SkillId::MELEE).unwrap();
        assert_eq!(we_checks::resolve::condition_mods(&sheet, melee).0, -20.0);
    }
    // awake or asleep, the waking capacities are the same
    let awake = healed.waking_caps(&ctx, &p);
    assert_eq!(awake, healed.caps(&ctx, &p));
    healed.vit.loc_cause = Some(LocCause::Shock);
    assert_eq!(healed.caps(&ctx, &p).speed, 0.0);
    assert_eq!(healed.waking_caps(&ctx, &p), awake);
}

/// Bread of 'spoiled' kind eaten now: 6 h to the first sign, a day of it, 800 ml.
fn bad_bread(b: &Body) -> FoodPoisoning {
    FoodPoisoning {
        from_min: b.now_min(),
        onset_min: 360.0,
        duration_min: 1440.0,
        fluid_ml: 800.0,
        severe: false,
        spoiled: true,
        food: "bread".into(),
        told: false,
    }
}

#[test]
fn a_poisoning_runs_its_course() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let t0 = body(14).now_min();
    let ill = IllnessId::named(FOOD_POISONING);
    let own = |out: &[BodyEvent]| -> Vec<(BodyEventKind, f64)> {
        out.iter()
            .filter(|e| e.cause == Some(Cause::Poison))
            .map(|e| (e.kind, e.at_s / 60.0))
            .collect()
    };
    let mut b = body(14);
    assert!(b.eat_poison(bad_bread(&b)));
    let mut out = Vec::new();
    b.step(
        359.0 * 60.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut out,
    );
    assert!(own(&out).is_empty() && !b.poisonings[0].told);
    b.step(
        361.0 * 60.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut out,
    );
    assert_eq!(
        own(&out),
        [
            (BodyEventKind::FellIll { id: ill }, 360.0),
            (BodyEventKind::Vomit, 360.0)
        ]
    );
    // it weakens like one mild illness, and it is no illness that others could catch
    let mut twin = b.clone();
    twin.poisonings.clear();
    assert!((b.caps(&ctx, &p).endurance / twin.caps(&ctx, &p).endurance - 0.7).abs() < 1e-9);
    assert!(b.illnesses.is_empty());
    b.poisonings.push(FoodPoisoning {
        onset_min: 0.0,
        ..bad_bread(&b)
    });
    assert!(
        (b.caps(&ctx, &p).endurance / twin.caps(&ctx, &p).endurance - 0.7).abs() < 1e-9,
        "two bad meals weaken like one"
    );
    b.poisonings.pop();
    b.step(
        1080.0 * 60.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut out,
    );
    assert_eq!(
        own(&out).last(),
        Some(&(BodyEventKind::Recovered { id: ill }, 1800.0))
    );
    assert!(b.poisonings.is_empty());
    // the water it takes does not depend on the length of the steps
    let run = |n: usize| {
        let mut b = body(14);
        assert!(b.eat_poison(bad_bread(&b)));
        let mut out = Vec::new();
        let dt = 1800.0 / n as f64;
        let ml: f64 = (0..n)
            .map(|i| b.poison_step(t0 + dt * i as f64, t0 + dt * (i + 1) as f64, &mut out))
            .sum();
        assert!(b.poisonings.is_empty());
        (ml, out.iter().map(|e| (e.kind, e.at)).collect::<Vec<_>>())
    };
    let (one, many) = (run(1), run(30));
    assert!(
        (one.0 - 800.0).abs() < 1e-6 && (many.0 - 800.0).abs() < 1e-6,
        "{} {}",
        one.0,
        many.0
    );
    assert_eq!(one.1, many.1);
    let mut half = body(14);
    half.eat_poison(bad_bread(&half));
    assert!((half.poison_step(t0, t0 + 720.0, &mut Vec::new()) - 200.0).abs() < 1e-9);
}

#[test]
fn a_poisoning_dries_the_body_that_is_stepped() {
    let p = BodyParams::default();
    let run = |poisoned: bool| {
        let mut b = body(14);
        if poisoned {
            b.eat_poison(FoodPoisoning {
                onset_min: 0.0,
                duration_min: 60.0,
                ..bad_bread(&b)
            });
        }
        b.step(
            3600.0,
            &land(),
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut Vec::new(),
        );
        b.needs.reserves.water_def_ml
    };
    // a sickness takes the same share of the water of every body, and the kidneys of the drier one hold a little back
    let whole = crate::needs::tbw_l(70.0, 175.0, 30.0, Some(Sex::Male));
    let due = 800.0 * body(14).needs.reserves.tbw0_l / whole;
    let lost = run(true) - run(false);
    assert!(
        due < 800.0 && (due - 20.0..=due).contains(&lost),
        "{due} {} {}",
        run(true),
        run(false)
    );
}

#[test]
fn vomiting_in_time_cuts_the_course() {
    let mut b = body(14);
    assert!(!b.cut_poison(0.5) && b.latest_poisoning().is_none());
    let meal = bad_bread(&b);
    for bad in [
        FoodPoisoning {
            duration_min: 0.0,
            ..meal.clone()
        },
        FoodPoisoning {
            onset_min: -1.0,
            ..meal.clone()
        },
        FoodPoisoning {
            fluid_ml: f64::NAN,
            ..meal.clone()
        },
    ] {
        assert!(!b.eat_poison(bad));
    }
    assert!(b.poisonings.is_empty());
    let earlier = FoodPoisoning {
        from_min: meal.from_min - 60.0,
        food: "milk".into(),
        ..meal.clone()
    };
    assert!(b.eat_poison(meal) && b.eat_poison(earlier.clone()));
    assert!(b.cut_poison(0.5));
    let c = b.latest_poisoning().unwrap();
    assert_eq!(
        (c.food.as_str(), c.fluid_ml, c.duration_min),
        ("bread", 400.0, 720.0)
    );
    assert!(
        (c.fluid_ml / c.duration_min - 0.5556).abs() < 1e-4,
        "the rate stays"
    );
    assert!(b.cut_poison(1.0));
    assert_eq!(b.poisonings, [earlier], "only the last meal comes up");
    assert!(b.cut_poison(1.0) && !b.cut_poison(1.0));
}

#[test]
fn one_foul_day_is_one_roll() {
    let p = BodyParams::default();
    let mut caught = 0;
    for day in 0..=200 {
        let first = body(15).expose_water(day, 1440.0, &p);
        caught += u32::from(first.is_some());
        let mut b = body(15);
        assert_eq!(b.drink_on(200.0, false, Some(day), 1440.0, &p), first);
        for _ in 0..10 {
            // the same dice again: who escaped escapes, who fell ill is ill already
            assert_eq!(b.expose_water(day, 1440.0, &p), None);
        }
        assert_eq!(b.illnesses.len(), usize::from(first.is_some()));
    }
    assert!((1..200).contains(&caught), "{caught}");
    assert_eq!(body(15).drink_on(200.0, false, None, 1440.0, &p), None);
}

#[test]
fn immunity_runs_while_a_body_rests() {
    let mut b = body(16);
    let (cold, fever) = (
        IllnessId::named("common_cold"),
        IllnessId::named("pandemic_fever"),
    );
    let now = b.now_min();
    b.immune.insert(cold, Some(now + 365.0 * 1440.0));
    b.immune.insert(fever, None);
    b.pass_rested(364.0 * 1440.0);
    b.pass_rested(-1440.0);
    assert!(b.immune.contains_key(&cold));
    b.pass_rested(1440.0);
    assert_eq!(
        b.immune.keys().copied().collect::<Vec<_>>(),
        [fever],
        "lifelong immunity stays"
    );
    assert_eq!(b.now_min(), now);
}

/// The safety runs out day by day: just after the illness nobody catches it again, half a year later some do.
#[test]
fn the_safety_of_a_body_wears_off() {
    let p = BodyParams::default();
    let cold = IllnessId::named("common_cold");
    let caught = |left_days: f64| {
        (0..300u64)
            .filter(|s| {
                let mut b = body(1000 + s);
                let until = b.now_min() + left_days * 1440.0;
                b.immune.insert(cold, Some(until));
                b.expose(cold, 10.0, &p)
            })
            .count()
    };
    let (fresh, half, old) = (caught(365.0), caught(182.5), caught(0.0));
    assert_eq!(fresh, 0);
    assert!(0 < half && half < old, "{half} {old}");
}

#[test]
fn a_given_illness_asks_no_save() {
    let p = BodyParams::default();
    let fever = IllnessId::named("pandemic_fever");
    let mut b = body(17);
    assert!(b.fall_ill(fever, Some(true), 5, 1440.0, &p));
    assert!(b.illnesses.len() == 1 && b.illnesses[0].severe && b.illnesses[0].id == fever);
    assert!(
        !b.fall_ill(fever, Some(false), 6, 1440.0, &p),
        "he has it already"
    );
    assert!((crate::illness::daily_death_p(&p.illnesses[&fever], 10) - 0.2589).abs() < 1e-4);
    b.illnesses.clear();
    b.immune.insert(fever, None);
    assert!(!b.fall_ill(fever, Some(true), 7, 1440.0, &p));
    let mut dead = body(17);
    dead.vit.alive = false;
    assert!(!dead.fall_ill(fever, Some(true), 5, 1440.0, &p));
    assert!(!body(17).fall_ill(IllnessId::named("no_such_row"), None, 5, 1440.0, &p));
    // without a word on how bad it is the dice of the day decide, and he is ill in any case
    let cold = IllnessId::named("common_cold");
    let (mut x, mut y) = (body(17), body(17));
    assert!(x.fall_ill(cold, None, 5, 1440.0, &p) && y.fall_ill(cold, None, 5, 1440.0, &p));
    assert_eq!(x.illnesses, y.illnesses);
}

#[test]
fn a_course_is_open_until_it_ends() {
    let p = BodyParams::default();
    let sound = body(18);
    assert!(!sound.course_open(&p));
    let mut b = sound.clone();
    b.eat_poison(bad_bread(&b));
    assert!(b.course_open(&p));
    let mut b = sound.clone();
    b.fall_ill(IllnessId::named("common_cold"), None, 1, 1440.0, &p);
    assert!(b.course_open(&p));
    let mut b = sound.clone();
    b.wounds = vec![Wound::new(
        WoundId(1),
        BodyPart::LeftArm,
        WoundKind::Cut,
        1,
        0.0,
        b.now(),
    )];
    assert!(b.course_open(&p));
    let mut b = sound.clone();
    b.vit.loc_cause = Some(LocCause::Shock);
    assert!(b.course_open(&p));
    let mut b = sound.clone();
    b.alcohol(40.0, true);
    assert!(b.course_open(&p));
}

#[test]
fn a_signal_needs_no_breath() {
    use we_contracts::scales::Volume;
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(19);
    b.profile.old_wounds.clear();
    let dry = b.speech_budget(10.0, Volume::Normal, &ctx, &p);
    assert!(dry.syllables > 0);
    b.water.in_water = true;
    b.water.head = HeadPos::Under;
    assert_eq!(b.speech_budget(10.0, Volume::Normal, &ctx, &p).syllables, 0);
    assert_eq!(
        b.signal_budget(10.0, Volume::Normal, &p).syllables,
        dry.syllables
    );
    b.vit.loc_cause = Some(LocCause::Shock);
    assert_eq!(b.signal_budget(10.0, Volume::Normal, &p).syllables, 0);
}

#[test]
fn a_posture_is_taken_awake_and_out_of_the_water() {
    let mut b = body(20);
    assert!(b.take_posture(Posture::Sit) && b.posture == Posture::Sit);
    b.water.in_water = true;
    b.lie_down_forced();
    assert!(!b.take_posture(Posture::Stand) && b.posture == Posture::Sit);
    b.water.in_water = false;
    b.lie_down_forced();
    assert_eq!(b.posture, Posture::LieDown);
    b.vit.loc_cause = Some(LocCause::Shock);
    assert!(!b.take_posture(Posture::Stand) && b.posture == Posture::LieDown);
}

#[test]
fn a_small_species_keeps_its_scale_as_it_grows() {
    let p = BodyParams::default();
    let k = 5.0 / 70.0;
    let of = |age: f64, mass_k: f64| {
        let pop = PopulationParams {
            mass_k,
            ..PopulationParams::default()
        };
        let prof = make_profile(
            WorldSeed(21),
            PersonId(1),
            age,
            Some(Sex::Male),
            None,
            true,
            &pop,
            &[],
            &p,
        )
        .unwrap();
        Body::new(
            ActorId::Person(PersonId(1)),
            WorldSeed(21),
            prof,
            Instant::at_minute(10_000),
            &StepCtx::default(),
            &p,
        )
        .unwrap()
    };
    let f = we_core::math::powf(k, 0.75);
    let same = |small: &Body, man: &Body| {
        let (s, m) = (&small.needs.reserves, &man.needs.reserves);
        for (what, a, b, share) in [
            ("kg", s.kg, m.kg, k),
            ("body water", s.tbw0_l, m.tbw0_l, k),
            ("bmr", s.bmr(), m.bmr(), f),
            ("norm", s.water_norm_ml_day, m.water_norm_ml_day, f),
            ("urine", s.min_urine_ml_day(), m.min_urine_ml_day(), f),
        ] {
            assert!((a / b - share).abs() < 1e-9, "{what}: {a} of {b}");
        }
    };
    let (mut small, mut man) = (of(10.0, k), of(10.0, 1.0));
    same(&small, &man);
    small.grow_to(15.0).unwrap();
    man.grow_to(15.0).unwrap();
    same(&small, &man);
    // the pace of the species reaches the view of a mover
    small.profile.pace = 0.5;
    assert_eq!(small.mover_view(0.0, &StepCtx::default(), &p).pace, 0.5);
}

#[test]
fn numb_hands_are_slower_at_hand_work_only() {
    use crate::timing::{action_seconds, item_seconds, ActionKind};
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let warm = body(13);
    let mut numb = warm.clone();
    numb.thermal.hand_exposure = 1.0;
    let view =
        |b: &Body| b.timing_view(0.0, &crate::locomotion::MoveEnv::default(), 240.0, &ctx, &p);
    let (w, n) = (view(&warm), view(&numb));
    // the cold counts once: it is in the fine motor capacity
    let share = thermal::hand_function(1.0, numb.thermal.shiver)
        / thermal::hand_function(warm.thermal.hand_exposure, warm.thermal.shiver);
    assert!(
        (n.fine_hands / w.fine_hands - share).abs() < 1e-9,
        "{} {}",
        n.fine_hands,
        w.fine_hands
    );
    for key in ["take", "put", "draw:belt", "search:place"] {
        let (a, b) = (
            item_seconds(key, &w, &p).unwrap(),
            item_seconds(key, &n, &p).unwrap(),
        );
        assert!(b > 2.0 * a, "{key}: {b} vs {a}");
    }
    assert!(
        action_seconds(&ActionKind::DoorOpen, &n, &p)
            > action_seconds(&ActionKind::DoorOpen, &w, &p)
    );
    let step = ActionKind::Step { n: 1 };
    assert_eq!(action_seconds(&step, &n, &p), action_seconds(&step, &w, &p));
}

#[test]
fn the_ground_slows_a_timed_step_but_not_a_door() {
    use crate::locomotion::{Ground, MoveEnv};
    use crate::timing::ActionKind;
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let b = body(13);
    let secs = |kind: &ActionKind, load_kg: f64, env: &MoveEnv| {
        crate::timing::action_seconds(kind, &b.timing_view(load_kg, env, 240.0, &ctx, &p), &p)
    };
    let step = ActionKind::Step { n: 1 };
    let flat = MoveEnv {
        slope: 0.0,
        ground: Ground::Dirt,
        depth_m: 0.0,
        lux: None,
        load_kg: 0.0,
    };
    let hill = MoveEnv {
        slope: 0.3,
        ..flat.clone()
    };
    let ice = MoveEnv {
        ground: Ground::Ice,
        ..flat.clone()
    };
    let mud = MoveEnv {
        ground: Ground::Mud,
        ..flat.clone()
    };
    let base = secs(&step, 0.0, &flat);
    assert!(base.is_finite() && base > 0.0);
    assert_eq!(base, secs(&step, 0.0, &MoveEnv::default()));
    for env in [&hill, &ice] {
        let s = secs(&step, 0.0, env);
        assert!(s.is_finite() && s > base, "{env:?}: {s} vs {base}");
    }
    // mud with a load: slower than the default ground, and slower than the same load on dirt
    let (on_mud, on_dirt) = (secs(&step, 20.0, &mud), secs(&step, 20.0, &flat));
    assert!(
        on_mud.is_finite() && on_mud > on_dirt && on_dirt > base,
        "{on_mud} {on_dirt} {base}"
    );
    // a door is hand work: the same time everywhere
    let door = secs(&ActionKind::DoorOpen, 0.0, &flat);
    for (load_kg, env) in [(0.0, &hill), (0.0, &ice), (20.0, &mud)] {
        assert_eq!(secs(&ActionKind::DoorOpen, load_kg, env), door, "{env:?}");
    }
    // a load counts once, in either place; the sprint speed and the rise time ignore the ground
    let carried = b.timing_view(20.0, &flat, 240.0, &ctx, &p);
    let extra = b.timing_view(
        0.0,
        &MoveEnv {
            load_kg: 20.0,
            ..flat.clone()
        },
        240.0,
        &ctx,
        &p,
    );
    assert!(
        (carried.walk_ms - extra.walk_ms).abs() < 1e-9,
        "{} {}",
        carried.walk_ms,
        extra.walk_ms
    );
    let steep = b.timing_view(20.0, &hill, 240.0, &ctx, &p);
    assert_eq!(
        (steep.sprint_ms, steep.rise_s),
        (carried.sprint_ms, carried.rise_s)
    );
}

#[test]
fn the_physical_body_follows_the_ledger_mass() {
    let p = BodyParams::default();
    let day_min = 1440.0;
    let ctx = StepCtx {
        day_min,
        local_min: 0.0,
    };
    let mut b = person(14, 35.0, Sex::Male, day_min);
    let kg0 = b.needs.reserves.kg;
    let w0 = b.effort.w0_j;
    let mut out = Vec::new();
    // five days on water alone: the ledger burns tissue, and the checks body, the profile and the
    // effort state carry the mass the ledger has left
    for _ in 0..5 {
        let r = &b.needs.reserves;
        let ml =
            r.water_norm_ml_day * day_min / EARTH_DAY_MIN + (r.water_def_ml - r.gut_ml).max(0.0);
        b.drink(ml, false, false, &p);
        b.step(
            day_min * 60.0,
            &land(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut out,
        );
    }
    assert!(b.vit.alive);
    let kg = b.needs.reserves.kg;
    assert!(kg < kg0 - 0.5, "{kg} vs {kg0}");
    assert_eq!(b.phys.mass_kg, kg);
    assert_eq!(b.profile.kg, kg);
    assert_eq!(b.effort.mass_kg, kg);
    assert!((b.effort.w0_j - w0 * kg / kg0).abs() < 1e-6 * w0);
    let ff = b.needs.reserves.fat_kg / kg;
    assert!((b.profile.fat_frac - ff.clamp(0.03, 0.6)).abs() < 1e-12);
}

#[test]
fn thirst_pain_follows_the_felt_thirst() {
    let p = BodyParams::default();
    let day_min = 1440.0;
    let ctx = StepCtx {
        day_min,
        local_min: 0.0,
    };
    let mut dry = person(15, 35.0, Sex::Male, day_min);
    dry.needs.reserves.water_def_ml = 0.04 * dry.needs.reserves.kg0 * 1000.0;
    let mut drank = dry.clone();
    let def = drank.needs.reserves.water_def_ml;
    drank.drink(def, false, false, &p);
    let mut out = Vec::new();
    dry.step(60.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
    drank.step(60.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
    let nd = dry.needs_view(&ctx, &p);
    let nk = drank.needs_view(&ctx, &p);
    // the water is still in the gut: the body is as dry as before, but the drinker feels no thirst
    assert!(
        nd.water_level > 0 && nd.felt_water_level == nd.water_level,
        "{nd:?}"
    );
    assert_eq!(nk.water_level, nd.water_level, "{nk:?}");
    assert_eq!(nk.felt_water_level, 0, "{nk:?}");
    assert!(dry.pain > 0.0);
    assert!(drank.pain < dry.pain, "{} vs {}", drank.pain, dry.pain);
}
