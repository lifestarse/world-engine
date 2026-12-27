use super::*;
use crate::stub::sheet;
use we_core::id::{PersonId, WorldSeed};

fn wound(id: u64, part: BodyPart, kind: WoundKind, severity: u8, bleed_ml_min: f64) -> Wound {
    Wound {
        bleed_ml_min,
        ..Wound::new(
            WoundId(id),
            Some(part),
            kind,
            severity,
            Instant::at_minute(0),
        )
    }
}

/// The tourniquet of a skilled helper, over the dice of 50 seeds.
fn ties(k: &KernelPorts, patient: &ActorSheet) -> Vec<AidResult> {
    let mut helper = sheet(ActorId::Person(PersonId(1)));
    helper.skills.insert(SkillId::SURGERY, 100);
    (0..50)
        .map(|n| {
            k.aid(
                &helper,
                patient,
                AidKind::Tourniquet,
                Stream::root(WorldSeed(n)),
            )
            .value()
            .expect("a known result")
        })
        .collect()
}

/// s06 3.13: a tourniquet goes on one limb, the one that bleeds most, and leaves the others free.
#[test]
fn a_tourniquet_ties_only_the_limb_that_bleeds_most() {
    let k = KernelPorts::new();
    let pace = |s: &ActorSheet| {
        let mut v = [MoveMode::Walk, MoveMode::Run, MoveMode::Sprint]
            .map(|m| k.move_speed_m_s(s, m).value().expect("a known speed"))
            .to_vec();
        v.push(k.start_turn(s, 6.0).value().expect("a turn").move_m);
        v
    };
    let tied = |s: &ActorSheet| {
        s.wounds
            .iter()
            .filter(|w| w.tourniquet_s.is_some())
            .map(|w| w.id.0)
            .collect::<Vec<_>>()
    };
    let mut patient = sheet(ActorId::Person(PersonId(2)));
    patient.wounds = vec![
        wound(1, BodyPart::RightLeg, WoundKind::Blunt, 1, 0.0),
        wound(2, BodyPart::RightArm, WoundKind::Cut, 2, 8.0),
        wound(3, BodyPart::LeftArm, WoundKind::Cut, 2, 20.0),
        wound(4, BodyPart::LeftArm, WoundKind::Cut, 1, 2.0),
        wound(5, BodyPart::Chest, WoundKind::Cut, 2, 30.0),
    ];
    let before = pace(&patient);
    assert!(before.iter().all(|v| *v > 0.0), "{before:?}");

    let first = ties(&k, &patient)
        .into_iter()
        .find(|r| r.done)
        .expect("a master ties it")
        .sheet;
    assert_eq!(tied(&first), [3, 4], "the whole left arm and nothing else");
    assert_eq!(
        first
            .wounds
            .iter()
            .map(|w| w.bleed_ml_min)
            .collect::<Vec<_>>(),
        [0.0, 8.0, 0.0, 0.0, 30.0]
    );
    assert_eq!(pace(&first), before, "a tied arm costs no step");
    assert!(
        k.effective_force_n(&first).value().expect("a known force") > 0.0,
        "the other arm still pulls"
    );

    // a fresh cut on the tied arm: tied too, and the timer of the old ones keeps running
    let mut again = first.clone();
    for w in again.wounds.iter_mut().filter(|w| w.tourniquet_s.is_some()) {
        w.tourniquet_s = Some(40.0);
    }
    again
        .wounds
        .push(wound(6, BodyPart::LeftArm, WoundKind::Cut, 2, 15.0));
    let second = ties(&k, &again)
        .into_iter()
        .find(|r| r.done)
        .expect("a master ties it")
        .sheet;
    assert_eq!(
        second
            .wounds
            .iter()
            .map(|w| w.tourniquet_s)
            .collect::<Vec<_>>(),
        [None, None, Some(40.0), Some(40.0), None, Some(0.0)]
    );
}

/// A bruised leg and a bleeding chest give a tourniquet nothing to do, whatever the dice.
#[test]
fn a_tourniquet_needs_a_limb_that_bleeds() {
    let k = KernelPorts::new();
    let mut patient = sheet(ActorId::Person(PersonId(2)));
    patient.wounds = vec![
        wound(1, BodyPart::RightLeg, WoundKind::Blunt, 1, 0.0),
        wound(2, BodyPart::Chest, WoundKind::Cut, 2, 30.0),
    ];
    for r in ties(&k, &patient) {
        assert!(!r.done);
        assert_eq!(r.reason.as_ref().map(|c| c.as_str()), Some("aid.no_wound"));
        assert_eq!(r.sheet, patient);
    }
}
