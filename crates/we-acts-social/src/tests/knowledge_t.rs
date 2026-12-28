//! Tests of knowledge acts: class count, grades, refusals of learning and sky time, estimate buckets and repeatable runs.

use super::*;
use crate::knowledge::*;

#[test]
fn taxonomy_has_26_classes() {
    assert_eq!(KCls::ALL.len(), 26);
}

#[test]
fn grade_partial_and_rough() {
    assert_eq!(grade(Some(1), 0.3), KGrade::Partial);
    assert_eq!(grade(Some(1), 0.7), KGrade::Rough);
    assert_eq!(grade(Some(2), 1.0), KGrade::Ok);
}

#[test]
fn learn_without_skill_what_skill() {
    let x = KFacts::human(p(1));
    let v = judge(&KFrame::new(KCls::Learn, p(1)), &x);
    assert_eq!(v.refusal.map(|r| r.reason), Some(KReason::WhatSkill));
}

#[test]
fn no_sky_time_by_sky() {
    let mut x = KFacts::human(p(1));
    x.sky = Some(KSky { sun: false, stars: false, cloud: 1.0 });
    let v = judge(&KFrame::new(KCls::TimeBySky, p(1)), &x);
    assert!(!v.ok());
}

#[test]
fn bucket_monotone_and_deterministic() {
    let a = bucket(Scale::WeightHand, 5.0, 0);
    let b = bucket(Scale::WeightHand, 50.0, 0);
    assert!(b >= a);
    assert_eq!(bucket(Scale::WeightHand, 5.0, 0), a);
}

#[test]
fn run_deterministic() {
    let x = KFacts::human(p(1));
    let f = KFrame::new(KCls::TimeBySky, p(1));
    let phys = JudgePhysics::new(WorldSeed(5)).with_sheet(p(1), 30.0, &[(SkillId::ATTENTION, 40)]);
    let a = run(&f, &x, &phys, &rc("knowledge", "time_by_sky"), 1.0);
    let b = run(&f, &x, &phys, &rc("knowledge", "time_by_sky"), 1.0);
    assert_eq!(a, b);
}
