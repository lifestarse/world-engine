//! Frozen dice vectors of this engine (ARCHITECTURE.md 12 #1: the Python SHA-256 goldens are
//! regenerated here). Changing any of these is an RNG_VERSION / save-format change.
#![allow(clippy::unwrap_used)]

use we_checks::actor::Actor;
use we_checks::body_ref::Body;
use we_checks::combat::roll_initiative;
use we_checks::resolve::roll_d100;
use we_checks::*;
use we_core::id::{ActorId, PersonId, WorldSeed};

fn src() -> DiceSource {
    DiceSource::new(WorldSeed(12345), DiceScope::Test)
}
fn pid(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

fn vectors() -> Vec<Vec<i64>> {
    let s = src();
    let d100: Vec<i64> = (0..10u64).map(|i| i64::from(s.roll(&RollKey::new(("u", i)), 100))).collect();
    let d6: Vec<i64> = (0..10u64).map(|i| i64::from(s.roll(&RollKey::new(("u", i)), 6))).collect();
    let adv = roll_d100(50, &s, &RollKey::new("z"), 2, 0).unwrap();
    let mut adv_v: Vec<i64> = adv.rolls.iter().map(|&r| i64::from(r)).collect();
    adv_v.push(i64::from(adv.roll));
    adv_v.push(i64::from(adv.degree.value()));
    adv_v.push(i64::from(adv.margin));
    let j = Judge::standard();
    let a = Actor::new(pid(1), Body::reference(30.0).unwrap()).with_skill(SkillId::MELEE, 50).unwrap();
    let c = j.check(&a, SkillId::MELEE, &s, &RollKey::new("x"), &CheckCtx::default()).unwrap();
    let mut chk: Vec<i64> = vec![i64::from(c.plan.target)];
    chk.extend(c.rolls().iter().map(|&r| i64::from(r)));
    chk.push(i64::from(c.degree().value()));
    let anatomy = TopicId::named("anatomy");
    let r = Actor::new(pid(2), Body::reference(35.0).unwrap()).with_knowledge(anatomy, 100).unwrap();
    let rc = j.recall(&r, anatomy, &s, &RollKey::new("r"), Difficulty::Average).unwrap();
    let mut rec: Vec<i64> = vec![i64::from(rc.target.unwrap())];
    rec.extend(rc.d100.as_ref().unwrap().rolls.iter().map(|&r| i64::from(r)));
    let actors: Vec<Actor> = (0..3).map(|n| Actor::new(pid(n), Body::reference(30.0).unwrap())).collect();
    let refs: Vec<&Actor> = actors.iter().collect();
    let ini = roll_initiative(&refs, &s, &RollKey::new("round"));
    let ini_v: Vec<i64> = ini.iter().flat_map(|row| [row.id.person().unwrap().0 as i64, i64::from(row.die)]).collect();
    vec![d100, d6, adv_v, chk, rec, ini_v]
}

#[test]
fn frozen_vectors() {
    let got = vectors();
    let want: Vec<Vec<i64>> = GOLDEN.iter().map(|v| v.to_vec()).collect();
    assert_eq!(got, want, "regenerated vectors: {got:?}");
}

#[test]
fn rng_independent_values_of_the_spec() {
    // p6 3.1 rows that do not depend on the hash: targets of the check and recall vectors.
    let got = vectors();
    assert_eq!(got[3][0], 55);
    assert_eq!(got[4][0], 95);
    assert_eq!(got[2].len(), 3 + 3);
}

/// Regenerated 2026-12-19 with RNG_VERSION 1.
const GOLDEN: &[&[i64]] = &[
    // roll("u", 0..10) d100
    &[11, 37, 15, 82, 7, 33, 58, 55, 26, 52],
    // roll("u", 0..10) d6
    &[4, 4, 6, 3, 2, 2, 1, 5, 6, 6],
    // roll_d100(50, "z", adv 2): rolls, roll, degree, margin
    &[93, 57, 87, 57, -1, -7],
    // adult 30 melee 50 check "x": target, rolls, degree
    &[55, 57, -1],
    // age 35 anatomy 100 recall "r": target, rolls
    &[95, 92],
    // initiative of p0, p1, p2 adults 30, "round": (id, die) in order
    &[1, 7, 0, 20, 2, 55],
];
