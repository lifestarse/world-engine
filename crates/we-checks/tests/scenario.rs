//! The integration scenario of p6 3.19 "person": notice a wave, run for high ground, survive the hazard,
//! then a cold night; with the contracts "same seed same digest", "query order does not matter",
//! "JSON round trip gives the same results", "inputs not mutated".
#![allow(clippy::unwrap_used)]

use we_checks::actor::Actor;
use we_checks::body_ref::Body;
use we_checks::cold::{cold_state, ColdExposure, ColdState};
use we_checks::resolve::{roll_d100, Env, D100};
use we_checks::*;
use we_core::canon::{Fingerprint, Hash128};
use we_core::id::{ActorId, PersonId, WorldSeed};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Outcome {
    noticed: bool,
    ran: bool,
    hazard: D100,
    cold: ColdState,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Weather {
    lux: f64,
    wind_ms: f64,
    rain_mm: f64,
    tide_m: f64,
    air_c: f64,
}

fn person(n: u64) -> Actor {
    Actor::new(ActorId::Person(PersonId(n)), Body::reference(20.0 + n as f64).unwrap())
        .with_skill(SkillId::ATTENTION, (n * 7 % 80) as u8)
        .unwrap()
        .with_skill(SkillId::ATHLETICS, (n * 13 % 90) as u8)
        .unwrap()
}

/// \[NEW\] risk of a wave of `wave_m` at a site `elev_m` above the water (minus tide), reached or not.
fn risk(wave_m: f64, elev_m: f64, tide_m: f64, reached: bool) -> f64 {
    let free = elev_m - tide_m - wave_m;
    let base = if free > 0.0 { 0.002 } else { (0.2 + 0.1 * -free).min(0.95) };
    if reached { base * 0.3 } else { base }
}

fn run(j: &Judge, src: &DiceSource, p: &Actor, w: &Weather) -> Outcome {
    let key = RollKey::new(("scenario", p.id));
    let env = Env::lit(w.lux);
    let notice = j.check(p, SkillId::ATTENTION, src, &key.sub("wave_notice"), &CheckCtx::default().with_env(env.clone())).unwrap();
    let noticed = notice.success();
    let difficulty = if noticed { Difficulty::Average } else { Difficulty::Hard };
    let m = -(25.0f64.min(1.5 * w.wind_ms + 3.0 * w.rain_mm)).trunc();
    let run = j.check(p, SkillId::ATHLETICS, src, &key.sub("reach_high_ground"), &CheckCtx::at(difficulty).with_env(env).with_modifier(m)).unwrap();
    let ran = run.success();
    let (elev, wave) = if p.id.person().unwrap().0.is_multiple_of(2) { (45.0, 6.0) } else { (4.0, 6.0) };
    let lives = (100.0 * (1.0 - risk(wave, elev, w.tide_m, ran))).round().clamp(1.0, 99.0) as u8;
    let hazard = roll_d100(lives, src, &key.sub("wave"), 0, 0).unwrap();
    let wet = !ran || w.rain_mm > 0.0;
    let exposure = ColdExposure { wet, ..ColdExposure::air(w.air_c, w.wind_ms, 0.6, 12.0) };
    let cold = cold_state(&p.body, &exposure, true).unwrap();
    Outcome { noticed, ran, hazard, cold }
}

fn digest(outs: &[(u64, Outcome)]) -> Hash128 {
    outs.fingerprint()
}

fn weather() -> Weather {
    Weather { lux: 40.0, wind_ms: 9.0, rain_mm: 2.0, tide_m: 1.2, air_c: 4.0 }
}

#[test]
fn same_seed_same_digest_order_free() {
    let j = Judge::standard();
    let w = weather();
    let people: Vec<Actor> = (0..40).map(person).collect();
    let src = DiceSource::new(WorldSeed(77), DiceScope::Hazard);
    let fwd: Vec<(u64, Outcome)> = people.iter().map(|p| (p.id.person().unwrap().0, run(&j, &src, p, &w))).collect();
    let mut back: Vec<(u64, Outcome)> = people.iter().rev().map(|p| (p.id.person().unwrap().0, run(&j, &src, p, &w))).collect();
    back.sort_by_key(|(id, _)| *id);
    assert_eq!(digest(&fwd), digest(&back));
    let again = DiceSource::new(WorldSeed(77), DiceScope::Hazard);
    let fresh: Vec<(u64, Outcome)> = people.iter().map(|p| (p.id.person().unwrap().0, run(&j, &again, p, &w))).collect();
    assert_eq!(digest(&fwd), digest(&fresh));
    let other = DiceSource::new(WorldSeed(78), DiceScope::Hazard);
    let diff: Vec<(u64, Outcome)> = people.iter().map(|p| (p.id.person().unwrap().0, run(&j, &other, p, &w))).collect();
    assert_ne!(digest(&fwd), digest(&diff));
    // the high site survives more than the low one
    let alive = |par: u64| fwd.iter().filter(|(id, o)| id % 2 == par && o.hazard.success).count();
    assert!(alive(0) >= alive(1));
}

#[test]
fn json_round_trip_same_results_inputs_untouched() {
    let j = Judge::standard();
    let w = weather();
    let src = DiceSource::new(WorldSeed(5), DiceScope::Hazard);
    for n in 0..10 {
        let p = person(n);
        let before = p.clone();
        let o1 = run(&j, &src, &p, &w);
        assert_eq!(p, before);
        let p2: Actor = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        let j2: Judge = serde_json::from_str(&serde_json::to_string(&j).unwrap()).unwrap();
        let s2: DiceSource = serde_json::from_str(&serde_json::to_string(&src).unwrap()).unwrap();
        let w2: Weather = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(run(&j2, &s2, &p2, &w2), o1);
        let o_back: Outcome = serde_json::from_str(&serde_json::to_string(&o1).unwrap()).unwrap();
        assert_eq!(o_back, o1);
    }
}
