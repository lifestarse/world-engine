//! Tests of a resting body over days indoors and outside, with our clothing compared to ISO 7730 clothing.

use super::*;
use we_body::body::{Body, BodyAction, StepCtx};
use we_body::params::BodyParams;
use we_body::thermal::{step_thermal, ThermalIn, ThermalState};
use we_contracts::body::Clothing;
use we_core::id::PersonId;

/// ISO 7730:2005 (Fanger) PMV, the Annex D algorithm: air = mean radiant `ta` C, air speed
/// `vel` m/s, relative humidity `rh` (0..1), `met`, `clo`, no external work.
fn iso7730_pmv(ta: f64, vel: f64, rh: f64, met: f64, clo: f64) -> f64 {
    let tr = ta;
    // Pa; ISO 7730 writes RH * 10 * exp(..) with RH in per cent.
    let pa = rh * 1000.0 * (16.6536 - 4030.183 / (ta + 235.0)).exp();
    let icl = 0.155 * clo;
    let m = met * 58.15;
    let mw = m;
    let fcl = if icl <= 0.078 {
        1.0 + 1.29 * icl
    } else {
        1.05 + 0.645 * icl
    };
    let hcf = 12.1 * vel.sqrt();
    let (taa, tra) = (ta + 273.0, tr + 273.0);
    let tcla = taa + (35.5 - ta) / (3.5 * icl + 0.1);
    let (p1, p2) = (icl * fcl, icl * fcl * 3.96);
    let (p3, p4) = (p1 * 100.0, p1 * taa);
    let p5 = 308.7 - 0.028 * mw + p2 * (tra / 100.0).powi(4);
    let (mut xn, mut xf) = (tcla / 100.0, tcla / 50.0);
    let mut hc = hcf;
    let mut n = 0;
    while (xn - xf).abs() > 0.00015 {
        xf = (xf + xn) / 2.0;
        hc = hcf.max(2.38 * (100.0 * xf - taa).abs().powf(0.25));
        xn = (p5 + p4 * hc - p2 * xf.powi(4)) / (100.0 + p3 * hc);
        n += 1;
        assert!(n < 1000, "PMV iteration does not converge");
    }
    let tcl = 100.0 * xn - 273.0;
    let hl1 = 3.05e-3 * (5733.0 - 6.99 * mw - pa);
    let hl2 = if mw > 58.15 { 0.42 * (mw - 58.15) } else { 0.0 };
    let hl3 = 1.7e-5 * m * (5867.0 - pa);
    let hl4 = 0.0014 * m * (34.0 - ta);
    let hl5 = 3.96 * fcl * (xn.powi(4) - (tra / 100.0).powi(4));
    let hl6 = fcl * hc * (tcl - ta);
    (0.303 * (-0.036 * m).exp() + 0.028) * (mw - hl1 - hl2 - hl3 - hl4 - hl5 - hl6)
}

/// ISO 7730 comfort clothing: the clo at which PMV = 0 (bisection; PMV grows with clo).
fn iso7730_clo(ta: f64, vel: f64, rh: f64, met: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, CLO_MAX);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if iso7730_pmv(ta, vel, rh, met, mid) < 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// One measured run.
#[derive(Debug)]
struct Lived {
    alive: bool,
    core_c: f64,
    /// Mean sweat per day of the s06 3.9 thermal step at rest, litres.
    sweat_l_day: f64,
}

/// What `days` local days of 1440 min in a constant `env` do to a resting 30-year-old man
/// dressed `clo` around the clock: life and core from the whole body (rations as the daily
/// tick gives them), sweat from the same body's thermal step (1 met, set point 37 C).
fn live(env: &BodyEnv, clo: f64, days: u32) -> Lived {
    let or = crate::oracles::WorldOracles::bare();
    let params = BodyParams::default();
    let mut b = man(&params);
    b.clothing.clo = clo;
    b.clothing.worn = clo > 0.0;
    let ctx = DAY;
    let (mut th, mut cl) = (
        ThermalState::default(),
        Clothing {
            clo,
            worn: clo > 0.0,
            ..Clothing::default()
        },
    );
    let inp = ThermalIn {
        in_water: false,
        water_share: 0.0,
        air_c: env.air_c,
        water_c: None,
        wind: env.wind_m_s.unwrap_or(0.0),
        rh: env.rh,
        heat_w_m2: 0.0,
        met: 1.0,
        own_w_m2: None,
        extra_heat_w: 0.0,
        t_set: 37.0,
        heat_loss: 1.0,
        endurance: 1.0,
        p_rel: env
            .pressure_hpa
            .map_or(1.0, |p| p / we_checks::cold::P_REF_HPA),
        shift_c: 0.0,
        shell: we_checks::cold::Shell::default(),
    };
    let mut sweat_ml = 0.0;
    for _ in 0..days {
        let mut sink = Vec::new();
        crate::daily::ration(&mut b, &or.cfg, &params, 1440.0, None, None, 1440.0);
        b.fall_asleep(None, None, &ctx, &mut sink);
        for _ in 0..24 {
            b.step(
                3600.0,
                env,
                &BodyAction::default(),
                &ctx,
                &params,
                &mut sink,
            );
            sweat_ml += step_thermal(&mut th, &mut cl, &b.phys, 3600.0, &inp, &params).sweat_ml;
            if !b.vit.alive {
                return Lived {
                    alive: false,
                    core_c: b.thermal.core_c,
                    sweat_l_day: sweat_ml / 1000.0 / f64::from(days),
                };
            }
        }
    }
    Lived {
        alive: true,
        core_c: b.thermal.core_c,
        sweat_l_day: sweat_ml / 1000.0 / f64::from(days),
    }
}

/// The day of the bodies here.
const DAY: StepCtx = StepCtx {
    day_min: 1440.0,
    local_min: 0.0,
};

/// A 30-year-old man.
fn man(params: &BodyParams) -> Body {
    let seed = we_core::id::WorldSeed(0);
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
        params,
    )
    .expect("profile");
    Body::new(
        we_core::id::ActorId::Person(pid),
        seed,
        prof,
        Instant::at_minute(0),
        &DAY,
        params,
    )
    .expect("body")
}

fn room_env(air_c: f64, rh: f64) -> BodyEnv {
    BodyEnv {
        air_c: Some(air_c),
        rh: Some(rh),
        wind_m_s: Some(INDOOR_WIND_M_S),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    }
}

fn outside_env(air_c: f64, wind: f64) -> BodyEnv {
    BodyEnv {
        air_c: Some(air_c),
        rh: Some(0.8),
        wind_m_s: Some(wind),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    }
}

/// The PMV code reproduces the ISO 7730:2005 Annex D Table D.1 first row (22 C air and
/// radiant, 0.1 m/s, 60 % rh, 1.2 met, 0.5 clo -> PMV -0.75).
#[test]
fn the_iso7730_reference_is_the_standard() {
    let pmv = iso7730_pmv(22.0, 0.1, 0.6, 1.2, 0.5);
    assert!((pmv + 0.75).abs() < 0.02, "PMV {pmv}");
}

/// DECISIONS.md 21 (a): `dress_clo` is the body model's own thermoneutral clothing, not the
/// ISO 7730 comfort clothing. In a 14 C (HEARTH_C) and a 21 C room a resting adult dressed by
/// `dress_clo` holds 37 C and does not sweat; dressed by ISO 7730 (PMV = 0) the same body sweats
/// a quarter to a third of a litre a day, because that clothing
/// lies above the comfort band of the body (0.55 to 2.2-2.6 clo at 14 C, 0 to 0.9-1.3 clo at 21 C, by
/// humidity; `dress_clo` is its lower edge). Above it any heat that cannot leave through tissue,
/// clothing and air is sweated, no more than evaporates and runs off (`thermal::sweat_w`).
#[test]
fn dress_clo_keeps_a_resting_body_neutral_where_iso7730_clothing_makes_it_sweat() {
    let mut iso_sweat = Vec::new();
    for (air, rh) in [
        (HEARTH_C, 0.2),
        (HEARTH_C, 0.5),
        (HEARTH_C, 0.8),
        (21.0, 0.5),
    ] {
        let env = room_env(air, rh);
        let ours = dress_clo(
            &we_checks::cold::Shell::default(),
            air,
            1.0,
            INDOOR_WIND_M_S,
            1.0,
        );
        let a = live(&env, ours, 3);
        assert!(
            a.alive && (a.core_c - 37.0).abs() < 1e-6 && a.sweat_l_day == 0.0,
            "dress_clo {ours} clo at {air} C rh {rh}: {a:?}"
        );
        let iso = iso7730_clo(air, INDOOR_WIND_M_S, rh, 1.0);
        let b = live(&env, iso, 3);
        eprintln!(
            "{air} C rh {rh}: dress_clo {ours:.3} clo -> {a:?}; ISO 7730 {iso:.3} clo -> {b:?}"
        );
        iso_sweat.push((air, rh, iso, b));
    }
    // Measured (DECISIONS.md 21): ISO 7730 asks 2.6-3.0 clo at 14 C and 1.4 clo at 21 C at rest;
    // the body sweats 0.23 (14 C, rh 0.2) to 0.33 (14 C, rh 0.8) litres a day in them.
    for (air, rh, iso, b) in &iso_sweat {
        let want = if *air == HEARTH_C {
            2.5..=3.1
        } else {
            1.3..=1.6
        };
        assert!(want.contains(iso), "ISO 7730 clo at {air} C rh {rh}: {iso}");
        assert!(
            (0.1..1.0).contains(&b.sweat_l_day),
            "ISO 7730 clothing at {air} C rh {rh}: {b:?}"
        );
    }
}

/// Who has clothes puts on so much that the heat he makes anyway is enough: he does not eat against the cold with a shirt in
/// his bag, and does not sweat in them. Who has none pays with food.
#[test]
fn who_has_clothes_does_not_eat_against_the_cold() {
    use crate::clothes::{dress_from, Skin, Wardrobe};
    let params = BodyParams::default();
    let day = |air_c: f64, met: f64, has: &Wardrobe| {
        let (mut b, env) = (man(&params), room_env(air_c, 0.4));
        let act = BodyAction {
            met: Some(met),
            ..BodyAction::default()
        };
        for _ in 0..24 {
            let skin = Skin::of(&b, &env);
            dress_from(&mut b.clothing, has, &env, Some(met), &skin, false);
            b.step(3600.0, &env, &act, &DAY, &params, &mut Vec::new());
        }
        let r = &b.needs.reserves;
        (r.cold_kcal_day, r.book.sweat_kg, b.thermal.core_c)
    };
    for (air_c, met) in [(14.0, 1.0), (5.0, 1.0), (5.0, 1.6), (-5.0, 1.6)] {
        let (cold, sweat, core) = day(air_c, met, &Wardrobe::whole());
        assert!(
            cold < 1.0 && sweat < 1e-9 && (core - 37.0).abs() < 1e-6,
            "{air_c} C at {met} MET: {cold} kcal, {sweat} kg of sweat, {core} C"
        );
    }
    let (cold, ..) = day(14.0, 1.0, &Wardrobe::default());
    assert!(cold > 100.0, "naked at 14 C: {cold} kcal");
}

/// DECISIONS.md 21 (b): w1 3.15 step 2 / 3.27 literally give the daily body tick the one
/// outside sample (no indoor climate). A winter day of -10 C and 4 m/s wind kills a resting
/// adult in 2 clo within three days, and -40 C kills even in the heaviest clothing (CLO_MAX);
/// the sheltered day (hearth floor HEARTH_C, still air, `dress_clo`) does not.
#[test]
fn the_literal_outside_sample_kills_in_winter_and_the_sheltered_day_does_not() {
    let m10 = live(&outside_env(-10.0, 4.0), 2.0, 3);
    assert!(!m10.alive, "outside at -10 C in 2 clo: {m10:?}");
    let m40 = live(&outside_env(-40.0, 4.0), CLO_MAX, 3);
    assert!(!m40.alive, "outside at -40 C in {CLO_MAX} clo: {m40:?}");
    let room = live(
        &room_env(HEARTH_C, 0.2),
        dress_clo(
            &we_checks::cold::Shell::default(),
            HEARTH_C,
            1.0,
            INDOOR_WIND_M_S,
            1.0,
        ),
        3,
    );
    assert!(
        room.alive && (room.core_c - 37.0).abs() < 1e-6 && room.sweat_l_day == 0.0,
        "sheltered: {room:?}"
    );
}
