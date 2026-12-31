use super::*;
use crate::profile::{make_profile, Occupation, PopulationParams};
use we_contracts::scales::AidKind;
use we_core::id::{ActorId, PersonId};
use we_core::scale::Degree;
use we_core::units::G0;

fn body(seed: u64, pid: u64) -> Body {
    let p = BodyParams::default();
    let prof = make_profile(
        WorldSeed(seed),
        PersonId(seed * 100 + pid),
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
        ActorId::Person(PersonId(seed * 100 + pid)),
        WorldSeed(seed),
        prof,
        Instant::at_minute(10_000),
        &StepCtx::default(),
        &p,
    )
    .unwrap()
}

fn land() -> we_contracts::body::BodyEnv {
    we_contracts::body::BodyEnv {
        air_c: Some(20.0),
        water_c: Some(15.0),
        rh: Some(0.5),
        wind_m_s: Some(1.0),
        depth_m: Some(0.0),
        gravity_ms2: Some(G0),
        pressure_hpa: Some(1013.25),
        heat_w_m2: Some(0.0),
        ..we_contracts::body::BodyEnv::default()
    }
}

fn cut(b: &mut Body, id: u64, part: BodyPart, sev: u8, bleed: f64) -> WoundId {
    let w = Wound::new(WoundId(id), part, WoundKind::Cut, sev, bleed, b.now());
    let wid = w.id;
    b.add_wound(w, &mut Vec::new());
    wid
}

#[test]
fn tourniquet_release_verb_safe_window_and_closes_wound() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    // 1. release verb clears tourniquet on all wounds of the limb.
    let mut b = body(21, 1);
    let w1 = cut(&mut b, 1, BodyPart::LeftLeg, 2, 50.0);
    cut(&mut b, 2, BodyPart::LeftLeg, 3, 80.0);
    assert!(b.aid(AidKind::Tourniquet, Some(w1), Degree::Success));
    assert!(b
        .wounds
        .iter()
        .filter(|w| w.part == BodyPart::LeftLeg)
        .all(|w| w.tourniquet_s.is_some()));
    assert!(b.aid(AidKind::ReleaseTourniquet, Some(w1), Degree::Success));
    assert!(
        b.wounds.iter().all(|w| w.tourniquet_s.is_none()),
        "release_tourniquet removes tourniquet on the limb"
    );

    // 2. A fully healed wound held open only by its tourniquet closes once released.
    for w in &mut b.wounds {
        w.healed = 1.0;
    }
    b.aid(AidKind::Tourniquet, Some(w1), Degree::Success);
    b.step(
        60.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    assert_eq!(b.wounds.len(), 2, "tourniquet holds healed wounds open");
    assert!(b.aid(AidKind::ReleaseTourniquet, Some(w1), Degree::Success));
    b.step(
        60.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    assert!(
        b.wounds.is_empty(),
        "released healed wounds close and leave the body"
    );

    // 3. Nobody takes a tourniquet off by the clock: whoever cares for it does once nothing would run behind it any
    // more; left on, the limb dies at TQ_LOSS_S.
    let mut d = body(22, 1);
    let wid = cut(&mut d, 9, BodyPart::LeftLeg, 2, 30.0);
    d.aid(AidKind::Tourniquet, Some(wid), Degree::Success);
    assert_eq!(d.idle_tourniquet(), None, "it holds the blood back");
    d.step(
        3.0 * 3600.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    assert!(d.wounds.iter().all(|w| w.tourniquet_s.is_some()));
    assert_eq!(
        d.idle_tourniquet(),
        Some(wid),
        "the wound has clotted behind it"
    );
    let mut left_on = d.clone();
    assert!(d.aid(AidKind::ReleaseTourniquet, Some(wid), Degree::Success));
    d.step(
        21.0 * 3600.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    assert!(d.lost_parts.is_empty());
    let mut ev = Vec::new();
    left_on.step(
        21.0 * 3600.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut ev,
    );
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e.kind, BodyEventKind::LimbLost { .. }))
            .count(),
        1
    );
    assert_eq!(left_on.lost_parts, [BodyPart::LeftLeg]);
}

#[test]
fn limb_lost_event_records_lasting_loss_and_closes_wound_once() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(23, 1);
    let wid = cut(&mut b, 10, BodyPart::LeftLeg, 3, 40.0);
    // One second before the 6 h loss line; Blood::step crosses it inside this 1 s body step.
    b.wounds
        .iter_mut()
        .find(|w| w.id == wid)
        .unwrap()
        .tourniquet_s = Some(crate::bleeding::TQ_LOSS_S - 0.5);
    b.wounds.iter_mut().find(|w| w.id == wid).unwrap().limb_told = 1;
    let mut ev = Vec::new();
    let (mut sw, mut ins, mut cold) = (0.0, None, 0.0);
    b.fast_step(
        1.0,
        b.t_s,
        1.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut ev,
        &mut sw,
        &mut ins,
        &mut cold,
    );
    assert_eq!(
        ev.iter()
            .filter(
                |e| matches!(e.kind, BodyEventKind::LimbLost { part } if part == BodyPart::LeftLeg)
            )
            .count(),
        1,
        "LimbLost told once"
    );
    assert!(
        b.lost_parts.contains(&BodyPart::LeftLeg),
        "lasting loss recorded on body"
    );
    let w = b.wounds.iter().find(|w| w.id == wid).unwrap();
    assert_eq!(w.bleed_ml_min, 0.0, "wound of lost limb closed");
    assert!(w.tourniquet_s.is_none());
    assert_eq!(
        b.caps(&ctx, &p).speed,
        0.0,
        "lost leg gives speed 0 (cannot walk)"
    );

    // Later steps never emit a second LimbLost.
    let mut ev2 = Vec::new();
    b.step(3600.0, &land(), &BodyAction::default(), &ctx, &p, &mut ev2);
    assert!(
        !ev2.iter()
            .any(|e| matches!(e.kind, BodyEventKind::LimbLost { .. })),
        "LimbLost not repeated"
    );

    let mut arm = body(24, 1);
    arm.lost_parts.push(BodyPart::LeftArm);
    arm.lost_parts.push(BodyPart::RightArm);
    assert_eq!(
        arm.caps(&ctx, &p).strength,
        0.0,
        "two lost arms give no arm strength"
    );
}

#[test]
fn alcohol_fed_flag_decided_from_gut_energy() {
    let mut fast = body(25, 1);
    assert_eq!(fast.needs.reserves.gut_kcal, 0.0);
    fast.alcohol(60.0, true);
    assert_eq!(fast.intox.gut.len(), 1);
    assert!(
        (fast.intox.gut[0].g - 60.0 * crate::intox::F_FASTED).abs() < 1e-9,
        "fasted pool F = 1.0 -> 60 g"
    );
    assert!(
        (fast.intox.gut[0].ka - crate::intox::KA_FASTED).abs() < 1e-12,
        "fasted ka 0.07"
    );

    let mut fed = body(26, 1);
    fed.eat(500.0, 0.0);
    fed.alcohol(60.0, false);
    assert!(
        (fed.intox.gut[0].g - 60.0 * crate::intox::F_FED).abs() < 1e-9,
        "fed pool F = 0.8 -> 48 g"
    );
    assert!(
        (fed.intox.gut[0].ka - crate::intox::KA_FED).abs() < 1e-12,
        "fed ka 0.025"
    );
}

#[test]
fn repeat_bandage_no_gain_and_clean_on_success_only() {
    let mut b = body(27, 1);
    let wid = cut(&mut b, 40, BodyPart::LeftArm, 4, 200.0);
    assert!(b.aid(AidKind::Bandage, Some(wid), Degree::Success));
    let after_first = b.wounds[0].bleed_ml_min;
    assert_eq!(
        after_first,
        200.0 * crate::bleeding::bandage_bleed_factor(4, Degree::Success)
    );
    assert!(b.aid(AidKind::Bandage, Some(wid), Degree::Success));
    assert_eq!(
        b.wounds[0].bleed_ml_min, after_first,
        "second bandage gives no further bleed reduction"
    );
}
