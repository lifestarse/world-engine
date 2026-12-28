//! we-body and what it is fed: a body gains what it eats, less what it spends, and drinks what it holds.
use we_body::body::{Body, BodyAction, StepCtx};
use we_body::needs::{Reserves, StepLosses, FAT_KCAL_PER_KG, LEAN_KCAL_PER_KG};
use we_body::params::BodyParams;
use we_body::profile::{make_profile, Occupation, PopulationParams};
use we_body::types::BodyEventKind;
use we_contracts::body::BodyEnv;
use we_contracts::scales::{HeadPos, Sex};
use we_core::canon::to_canon_string;
use we_core::id::{ActorId, PersonId, WorldSeed};
use we_core::time::Instant;
use we_invariants::{below_zero, none, Dice};

/// All energy a body holds, kcal: in the gut, in the store, in fat and in lean tissue. A store below zero is tissue
/// that has already been burned.
pub fn energy(r: &Reserves) -> f64 {
    r.gut_kcal + r.store_kcal.max(0.0) + FAT_KCAL_PER_KG * r.fat_kg + LEAN_KCAL_PER_KG * r.lean_kg
}

#[test]
fn a_body_gains_what_it_eats_less_what_it_spends() {
    let p = BodyParams::default();
    for (seed, meal) in [(1, 0.0), (2, 300.0), (3, 700.0), (4, 2500.0)] {
        let mut d = Dice(seed);
        let mut r = Reserves::new(70.0, 172.0, 30.0, Some(Sex::Male), 0.18);
        // Ten days in steps of 10 minutes, the longest the reserves take in one piece.
        for step in 0..1440 {
            if step % 48 == 0 {
                let was = energy(&r);
                r.eat(meal, 0.0);
                assert!(
                    (energy(&r) - was - meal).abs() < 1e-6,
                    "a meal of {meal} kcal"
                );
            }
            // More than is lost, so that only food can kill.
            r.drink(60.0, false);
            let loss = StepLosses {
                met: d.real(1.0, 6.0),
                ..StepLosses::default()
            };
            let (was, spent) = (energy(&r), r.spend_kcal(10.0, loss.met, 0.0));
            let (_, death) = r.step(10.0, &loss, 1440.0, &p);
            assert!(spent > 0.0);
            let is = energy(&r);
            assert!(
                (was - spent - is).abs() < 1e-3,
                "step {step}, {meal} kcal: {was} - {spent} became {is}"
            );
            assert!(
                r.fat_kg >= 0.0 && r.lean_kg > 0.0 && r.gut_kcal >= 0.0,
                "{r:?}"
            );
            assert!((r.kg - r.fat_kg - r.lean_kg).abs() < 1e-9, "{r:?}");
            if death.is_some() {
                break;
            }
        }
    }
}

#[test]
fn a_body_holds_the_water_it_drinks() {
    let p = BodyParams::default();
    let mut d = Dice(9);
    let mut r = Reserves::new(60.0, 165.0, 40.0, Some(Sex::Female), 0.25);
    let mut full = 0;
    for step in 0..2000 {
        if d.below(12) == 0 {
            r.drink(d.real(100.0, 700.0), false);
        }
        let loss = StepLosses {
            met: 1.0,
            sweat_ml: d.real(0.0, 15.0),
            ..StepLosses::default()
        };
        let out = r.norm_water_ml(10.0) + loss.sweat_ml;
        let (def, gut) = (r.water_def_ml, r.gut_ml);
        r.step(10.0, &loss, 1440.0, &p);
        let into = gut - r.gut_ml;
        assert!(
            into >= 0.0 && r.gut_ml >= 0.0 && r.water_def_ml >= 0.0,
            "{r:?}"
        );
        let want = def + out - into;
        // What is drunk above the need leaves as urine.
        full += usize::from(want < 0.0);
        assert!(
            (r.water_def_ml - want.max(0.0)).abs() < 1e-6,
            "step {step}: {} for {want}",
            r.water_def_ml
        );
    }
    assert!(full < 2000);
}

const AMOUNTS: [&str; 9] = [
    "kg",
    "fat_kg",
    "lean_kg",
    "gut_kcal",
    "gut_ml",
    "water_def_ml",
    "lost_l",
    "water_norm_ml_day",
    "tbw0_l",
];

/// Six hours without shelter on worlds nobody can live on: he may die, once, and all his numbers stay numbers.
#[test]
fn a_body_stands_or_falls_on_any_planet() {
    let p = BodyParams::default();
    for (g, hpa) in [
        (0.5, 0.0),
        (1.6, 0.0),
        (3.7, 6.0),
        (9.8, 1013.0),
        (25.0, 9e4),
    ] {
        for air in [-150.0, -20.0, 25.0, 70.0, 400.0] {
            for day_min in [120.0, 1440.0, 60_000.0] {
                let ctx = StepCtx {
                    day_min,
                    local_min: day_min / 2.0,
                };
                let me = PersonId(1);
                let prof = make_profile(
                    WorldSeed(4),
                    me,
                    30.0,
                    None,
                    Some(Occupation::Peasant),
                    true,
                    &PopulationParams::default(),
                    &[],
                    &p,
                )
                .unwrap();
                let mut b = Body::new(
                    ActorId::Person(me),
                    WorldSeed(4),
                    prof,
                    Instant::at_minute(10_000),
                    &ctx,
                    &p,
                )
                .unwrap();
                let env = BodyEnv {
                    air_c: Some(air),
                    rh: Some(0.4),
                    wind_m_s: Some(5.0),
                    gravity_ms2: Some(g),
                    pressure_hpa: Some(hpa),
                    ..BodyEnv::default()
                };
                let mut out = Vec::new();
                for _ in 0..12 {
                    b.step(1800.0, &env, &BodyAction::default(), &ctx, &p, &mut out);
                }
                let at = format!("g {g}, {hpa} hPa, {air} C, a day of {day_min} min");
                assert!(to_canon_string(&b).is_ok(), "{at}: a number is NaN");
                none(
                    &at,
                    &below_zero(&serde_json::to_value(&b).unwrap(), &AMOUNTS),
                );
                let deaths = out
                    .iter()
                    .filter(|e| e.kind == BodyEventKind::Death)
                    .count();
                assert!(deaths <= 1, "{at}: he dies {deaths} times");
            }
        }
    }
}

/// The air and the weight of the place reach the body: thin air takes less heat, and in water the weight counts.
#[test]
fn a_body_feels_the_place_it_is_in() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let me = PersonId(1);
    let after = |env: BodyEnv| {
        let prof = make_profile(
            WorldSeed(4),
            me,
            30.0,
            None,
            Some(Occupation::Peasant),
            true,
            &PopulationParams::default(),
            &[],
            &p,
        )
        .unwrap();
        let start = Instant::at_minute(10_000);
        let mut b = Body::new(ActorId::Person(me), WorldSeed(4), prof, start, &ctx, &p).unwrap();
        for _ in 0..12 {
            b.step(
                600.0,
                &env,
                &BodyAction::default(),
                &ctx,
                &p,
                &mut Vec::new(),
            );
        }
        b
    };
    let cold = |hpa: f64| BodyEnv {
        air_c: Some(-10.0),
        rh: Some(0.4),
        wind_m_s: Some(6.0),
        gravity_ms2: Some(9.8),
        pressure_hpa: Some(hpa),
        ..BodyEnv::default()
    };
    let (thin, thick) = (after(cold(100.0)), after(cold(1013.0)));
    assert!(
        thin.thermal.core_c > thick.thermal.core_c,
        "core {} C in thin air, {} C in thick air",
        thin.thermal.core_c,
        thick.thermal.core_c
    );
}

/// Work costs food: a MET is a kcal for each kg and hour, whatever else the body spends.
#[test]
fn a_body_pays_for_its_effort() {
    let r = Reserves::new(70.0, 172.0, 30.0, Some(Sex::Male), 0.18);
    let hour = |met: f64| r.spend_kcal(60.0, met, 0.0);
    let work = hour(5.0) - hour(1.0);
    assert!(hour(1.0) > 0.0);
    assert!(
        (work / (4.0 * r.kg) - 1.0).abs() < 0.2,
        "an hour of 5 MET costs {work} kcal more than one of rest"
    );
}

/// Half the weight, twice the load; and a stream piles up higher against him who stands in it.
#[test]
fn a_body_feels_the_weight_of_the_place_it_is_in() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let me = PersonId(1);
    let prof = make_profile(
        WorldSeed(4),
        me,
        30.0,
        None,
        Some(Occupation::Peasant),
        true,
        &PopulationParams::default(),
        &[],
        &p,
    )
    .unwrap();
    let start = Instant::at_minute(10_000);
    let b = Body::new(ActorId::Person(me), WorldSeed(4), prof, start, &ctx, &p).unwrap();
    let kg = |g: f64| b.hold_limits(g, &ctx, &p);
    for (half, whole) in [
        (kg(4.9).one_hand_kg, kg(9.8).one_hand_kg),
        (kg(4.9).carry_kg, kg(9.8).carry_kg),
    ] {
        assert!(whole > 0.0 && (half / whole - 2.0).abs() < 1e-6);
    }
    let in_stream = |g: f64| {
        let mut b = b.clone();
        let env = BodyEnv {
            air_c: Some(25.0),
            water_c: Some(25.0),
            rh: Some(0.5),
            // With what a stream of 1 m/s piles up under 1.6 m/s2 the water stands at his mouth.
            depth_m: Some(0.0091 * b.profile.cm - 1.0 / 3.2),
            flow_ms: Some(1.0),
            gravity_ms2: Some(g),
            pressure_hpa: Some(1013.0),
            ..BodyEnv::default()
        };
        for _ in 0..30 {
            b.step(1.0, &env, &BodyAction::default(), &ctx, &p, &mut Vec::new());
        }
        b.water.head
    };
    assert_eq!(in_stream(9.8), HeadPos::Above);
    assert_eq!(in_stream(1.6), HeadPos::MouthIn);
}
