use super::*;
use crate::violence::*;

fn facts_with(patient: VPatient) -> VFacts {
    let mut x = VFacts::new(VActor::person(p(1)));
    x.timing = Timing::of(&Hands(1.0), p(1));
    x.patient = Some(patient);
    x
}

/// REQ-SOC-6 (DECISIONS 64): the seconds come from the body of the actor and hold its slowness once;
/// only the rounds, equal for every body, follow the tempo. An untimed body gives a gap.
#[test]
fn the_seconds_of_violence_are_those_of_the_actors_body() {
    let secs = |c: VCls, hands: f64, pace: f64| {
        let mut x = facts_with(VPatient::person(p(2), 0.5));
        x.timing = Timing::of(&Hands(hands), p(1));
        x.actor.pace = pace;
        cost(&VFrame::new(c, p(1), Some(Ent::Actor(p(2)))), &x)
            .unwrap()
            .seconds
    };
    for c in VCls::ALL {
        let (sound, slow_hands, slow_pace) =
            (secs(*c, 1.0, 1.0), secs(*c, 2.0, 1.0), secs(*c, 1.0, 0.5));
        let (by_hands, by_pace) = match class(*c).work.0 {
            WorkUnit::Manual | WorkUnit::Door => (2.0, 1.0),
            WorkUnit::Round => (1.0, 2.0),
            WorkUnit::Step => (1.0, 1.0),
        };
        assert!(
            (slow_hands - by_hands * sound).abs() < 0.02
                && (slow_pace - by_pace * sound).abs() < 0.02,
            "{}: {sound} {slow_hands} {slow_pace}",
            c.key()
        );
    }
    // each unit asks the port for its own act
    assert_eq!(
        Timing::of(&Hands(2.5), p(1)),
        Timing {
            manual_s: Some(2.5),
            close_door_s: Some(5.0),
            key_in_lock_s: Some(7.5),
            round_s: Some(we_contracts::fight::ROUND_S),
            step_s: Some(0.6)
        }
    );
    let mut x = facts_with(VPatient::person(p(2), 0.5));
    x.timing = Timing::of(&Hands(1.0), p(2));
    assert_eq!(
        x.timing,
        Timing::default(),
        "the port does not know this body"
    );
    for c in VCls::ALL {
        assert_eq!(
            cost(&VFrame::new(*c, p(1), Some(Ent::Actor(p(2)))), &x)
                .unwrap_err()
                .what,
            "timing",
            "{}",
            c.key()
        );
    }
}

#[test]
fn table_validates_and_every_class_native_or_delegate() {
    validate().unwrap();
    for c in VCls::ALL {
        let k = class(*c);
        assert!(k.native || !k.delegate.is_empty(), "{}", c.key());
    }
    assert!(VCls::ALL.len() >= 22);
}

#[test]
fn bind_without_rope_unconscious_victim_no_cord() {
    let mut v = VPatient::person(p(2), 0.5);
    v.conscious = false;
    let x = facts_with(v);
    let r = judge(&VFrame::new(VCls::Bind, p(1), Some(Ent::Actor(p(2)))), &x);
    assert!(!r.ok);
    assert_eq!(r.refusal.unwrap().reason, VReason::NoCord);
}

#[test]
fn bind_with_rope_asleep_victim_confined() {
    let mut v = VPatient::person(p(2), 0.5);
    v.asleep = true;
    let mut x = facts_with(v);
    x.actor
        .held
        .push(Thing::new(Ent::Item(ItemId(9))).with(ThingProp::Cordage));
    let r = judge(&VFrame::new(VCls::Bind, p(1), Some(Ent::Actor(p(2)))), &x);
    assert!(r.ok, "{r:?}");
    assert_eq!(r.quals.first().map(|q| q.kind), Some(Offence::Confined));
}

#[test]
fn attack_in_fight_compiles_to_fight_strike() {
    let mut x = facts_with(VPatient::person(p(2), 1.0));
    x.fight = true;
    let r = judge(&VFrame::new(VCls::Attack, p(1), Some(Ent::Actor(p(2)))), &x);
    let d = r.delegate.expect("delegate");
    assert_eq!(d.to, Subsystem::Fight);
    assert_eq!(d.verb, "strike");
    assert!(d.fight.is_some());
}

#[test]
fn choke_dead_patient_refused() {
    let mut v = VPatient::person(p(2), 0.5);
    v.alive = false;
    v.conscious = false;
    let x = facts_with(v);
    let r = judge(&VFrame::new(VCls::Choke, p(1), Some(Ent::Actor(p(2)))), &x);
    assert_eq!(r.refusal.map(|r| r.reason), Some(VReason::PatientDead));
}

#[test]
fn torture_unconscious_patient_numb() {
    let mut v = VPatient::person(p(2), 0.5);
    v.conscious = false;
    v.bound = true;
    let x = facts_with(v);
    let r = judge(
        &VFrame::new(VCls::Torture, p(1), Some(Ent::Actor(p(2)))),
        &x,
    );
    assert_eq!(r.refusal.map(|r| r.reason), Some(VReason::PatientNumb));
}

#[test]
fn poison_needs_toxin() {
    let x = facts_with(VPatient::person(p(2), 0.5));
    let r = judge(&VFrame::new(VCls::Poison, p(1), Some(Ent::Actor(p(2)))), &x);
    assert_eq!(r.refusal.map(|r| r.reason), Some(VReason::NoPoison));
}

#[test]
fn resisting_bind_costs_more_than_calm() {
    let mut calm = VPatient::person(p(2), 0.5);
    calm.asleep = true;
    let mut x = facts_with(calm);
    x.actor
        .held
        .push(Thing::new(Ent::Item(ItemId(9))).with(ThingProp::Cordage));
    let f = VFrame::new(VCls::Bind, p(1), Some(Ent::Actor(p(2))));
    let c1 = cost(&f, &x).unwrap();
    let mut y = x.clone();
    if let Some(pp) = y.patient.as_mut() {
        pp.asleep = false;
    }
    let c2 = cost(&f, &y).unwrap();
    assert!(c2.seconds > c1.seconds, "{c1:?} {c2:?}");
}

#[test]
fn break_barrier_strength_threshold() {
    // break_force is the pushing force of one roll; spread stays symmetric about mean = eff x 4.
    let mean: f64 = (1..=1000)
        .map(|r| break_force(500.0, 1.0, f64::from(r)))
        .sum::<f64>()
        / 1000.0;
    assert!(
        (mean - 500.0 * KICK_MULT).abs() < 1e-6 * mean.max(1.0),
        "mean {mean}"
    );
}

#[test]
fn executor_determinism() {
    let mut v = VPatient::person(p(2), 0.5);
    v.in_fight = false;
    let x = facts_with(v);
    let f = VFrame::new(VCls::Beat, p(1), Some(Ent::Actor(p(2))));
    let phys = JudgePhysics::new(WorldSeed(42))
        .with_sheet(p(1), 30.0, &[(SkillId::MELEE, 50)])
        .with_sheet(p(2), 30.0, &[]);
    let blows = SimpleBlows { dice: Some(&phys) };
    let kit = VKit {
        phys: &phys,
        body: &blows,
        roll: rc("violence", "beat"),
    };
    let a = run(&f, &x, &kit);
    let b = run(&f, &x, &kit);
    assert_eq!(a, b);
}
