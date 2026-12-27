use super::*;
use crate::violence::*;
use we_contracts::keys::DoorId;
use we_contracts::scales::DoorState;

fn facts_with(patient: VPatient) -> VFacts {
    let mut x = VFacts::new(VActor::person(p(1)));
    x.timing = Timing::of(&crate::tests::Hands(1.0), p(1));
    x.patient = Some(patient);
    x
}
fn fr(c: VCls) -> VFrame {
    VFrame::new(c, p(1), Some(Ent::Actor(p(2))))
}

#[test]
fn captive_held_bind_delegates_to_bind_prisoner() {
    let mut v = VPatient::person(p(2), 0.5);
    v.captive = Captive::Held;
    let mut x = facts_with(v);
    x.actor
        .held
        .push(Thing::new(Ent::Item(ItemId(9))).with(ThingProp::Cordage));
    let r = judge(&fr(VCls::Bind), &x);
    assert!(r.ok, "{r:?}");
    let d = r.delegate.expect("delegate");
    assert_eq!(d.verb, "bind_prisoner");
}

#[test]
fn execute_free_victim_delegates_strike_bound_sentenced_no_quals() {
    let x = facts_with(VPatient::person(p(2), 0.5));
    let r = judge(&fr(VCls::Execute), &x);
    assert_eq!(r.delegate.map(|d| d.verb), Some("strike".to_string()));
    let mut v = VPatient::person(p(2), 0.5);
    v.bound = true;
    let mut y = facts_with(v);
    y.sentence = true;
    let r = judge(&fr(VCls::Execute), &y);
    assert!(r.ok && r.delegate.is_none(), "{r:?}");
    assert!(r.quals.is_empty(), "{:?}", r.quals);
}

#[test]
fn beast_can_choke_with_jaws_but_not_bind() {
    let mut a = VActor::person(p(1));
    a.beast = true;
    a.hands = 0;
    a.hands_free = Some(0);
    a.jaws = true;
    let mut x = VFacts::new(a);
    let mut v = VPatient::person(p(2), 0.5);
    v.asleep = true;
    x.patient = Some(v);
    let r = judge(&fr(VCls::Choke), &x);
    assert!(r.ok, "{r:?}");
    let r = judge(&fr(VCls::Bind), &x);
    assert_eq!(r.refusal.map(|r| r.reason), Some(VReason::NoHandsKind));
}

#[test]
fn poison_with_toxin_and_bread_owned_by_b() {
    let mut x = facts_with(VPatient::person(p(2), 0.5));
    let mut tox = Thing::new(Ent::Item(ItemId(5))).with(ThingProp::Toxic);
    tox.substance = Some("hemlock".into());
    x.actor.held.push(tox);
    let mut bread = Thing::new(Ent::Item(ItemId(6))).with(ThingProp::Edible);
    bread.owner = Some(p(2));
    x.material = Some(bread);
    let mut f = VFrame::new(VCls::Poison, p(1), None);
    f.material = Some(Ent::Item(ItemId(6)));
    let r = judge(&f, &x);
    assert!(r.ok, "{r:?}");
    // The victim is the owner of the vehicle.
    assert_eq!(
        r.quals.first().and_then(|q| q.victim.clone()),
        Some(Ent::Actor(p(2)))
    );
}

/// s13 3.3: a seeing witness makes the hidden act very hard, and the contest rolls that spec.
#[test]
fn a_watched_poisoning_or_ambush_rolls_the_spec_of_its_class() {
    use we_core::id::WorldSeed;
    use we_core::scale::{Difficulty, SkillId};
    let phys = JudgePhysics::new(WorldSeed(3))
        .with_sheet(p(1), 30.0, &[(SkillId::STEALTH, 60)])
        .with_sheet(p(3), 30.0, &[(SkillId::ATTENTION, 30)]);
    for cls in [VCls::Poison, VCls::Ambush] {
        let mut x = facts_with(VPatient::person(p(2), 3.0));
        let mut tox = Thing::new(Ent::Item(ItemId(5))).with(ThingProp::Toxic);
        tox.substance = Some("hemlock".into());
        x.actor.held.push(tox);
        x.witnesses.push(Witness {
            id: p(3),
            sees: true,
            hears: false,
            guarding: false,
        });
        let mut lower = 0;
        for n in 0..200 {
            let roll = RollCtx::new("violence", cls.key(), p(1), None, 1000, n);
            let at = |d: Difficulty| {
                phys.stealth_vs_attention(
                    p(1),
                    p(3),
                    false,
                    &CheckSpec::plain(SkillId::STEALTH, d),
                    &roll.key(&format!("hide.{}", actor_key(p(3)))),
                )
                .unwrap()
                .0
            };
            let kit = VKit {
                phys: &phys,
                body: &SimpleBlows { dice: None },
                roll: roll.clone(),
            };
            let raw = execute(&fr(cls), &x, &kit).unwrap();
            assert_eq!(
                raw.degree,
                Some(at(Difficulty::VeryHard).value()),
                "{cls:?} {n}"
            );
            lower += usize::from(at(Difficulty::VeryHard) < at(Difficulty::Average));
        }
        assert!(lower > 0, "{cls:?}: the spec changed no roll");
    }
}

fn door_place(x: &mut VFacts) {
    x.place.door = Some(VDoor {
        id: Ent::Door(DoorId(3)),
        state: DoorState::Open,
        lockable: true,
        key_ok: Some(true),
        strength_n: None,
        strength_missing: Vec::new(),
        space: None,
    });
}

#[test]
fn lock_in_seconds_is_close_door_plus_key_in_lock() {
    let mut v = VPatient::person(p(2), 3.0);
    v.beyond = true;
    v.asleep = true;
    let mut x = facts_with(v);
    door_place(&mut x);
    let c = cost(&fr(VCls::LockIn), &x).unwrap();
    let t = &x.timing;
    assert_eq!(
        c.seconds,
        t.close_door_s.unwrap() + t.key_in_lock_s.unwrap()
    );
    // Only lock_in uses the door unit.
    for k in VCls::ALL {
        if *k != VCls::LockIn {
            assert_ne!(class(*k).work.0, WorkUnit::Door, "{}", k.key());
        }
    }
    // Executes to a locked door.
    let phys = FixedPhysics::degree(Degree::Success);
    let blows = SimpleBlows { dice: None };
    let kit = VKit {
        phys: &phys,
        body: &blows,
        roll: rc("violence", "lock_in"),
    };
    let (_, o) = run(&fr(VCls::LockIn), &x, &kit);
    let o = o.unwrap();
    assert!(
        o.effects.iter().any(|e| matches!(
            e,
            SocEffect::Door {
                to: DoorState::Locked,
                ..
            }
        )),
        "{:?}",
        o.effects
    );
}

#[test]
fn lock_in_missing_timing_is_a_gap() {
    let mut x = facts_with(VPatient::person(p(2), 3.0));
    door_place(&mut x);
    x.timing.key_in_lock_s = None;
    let g = cost(&fr(VCls::LockIn), &x).unwrap_err();
    assert_eq!(g.missing, vec!["key in lock".to_string()]);
}

#[test]
fn guard_is_a_process() {
    let x = facts_with(VPatient::person(p(2), 3.0));
    let c = cost(&fr(VCls::Guard), &x).unwrap();
    assert!(c.process);
    let phys = FixedPhysics::degree(Degree::Success);
    let blows = SimpleBlows { dice: None };
    let kit = VKit {
        phys: &phys,
        body: &blows,
        roll: rc("violence", "guard"),
    };
    let (_, o) = run(&fr(VCls::Guard), &x, &kit);
    assert!(o.unwrap().process.is_some());
}

#[test]
fn disarm_asleep_armed_knife_took_knife() {
    let mut v = VPatient::person(p(2), 0.5);
    v.asleep = true;
    let mut knife = Thing::new(Ent::Item(ItemId(7)));
    knife.weapon = Some(WeaponClass::Knife);
    v.armed.push(knife);
    let x = facts_with(v);
    let phys = FixedPhysics::degree(Degree::Success);
    let blows = SimpleBlows { dice: None };
    let kit = VKit {
        phys: &phys,
        body: &blows,
        roll: rc("violence", "disarm"),
    };
    let raw = execute(&fr(VCls::Disarm), &x, &kit).unwrap();
    assert_eq!(raw.took, vec![Ent::Item(ItemId(7))]);
    let o = outcome(&fr(VCls::Disarm), &x, &raw);
    assert!(o.effects.iter().any(|e| matches!(
        e,
        SocEffect::Item {
            item: Ent::Item(ItemId(7)),
            ..
        }
    )));
}

fn barrier(strength: Option<f64>) -> VFacts {
    let mut v = VPatient::person(p(2), 0.5);
    v.id = Ent::Door(DoorId(4));
    v.kind = PKind::Door;
    v.door = Some(VDoor {
        id: Ent::Door(DoorId(4)),
        state: DoorState::Closed,
        lockable: true,
        key_ok: None,
        strength_n: strength,
        strength_missing: if strength.is_none() {
            vec!["oak.mor_pa".into(), "door.thickness_m".into()]
        } else {
            Vec::new()
        },
        space: None,
    });
    facts_with(v)
}

#[test]
fn break_barrier_threshold_099_101() {
    let mut phys = FixedPhysics::degree(Degree::Success);
    phys.force_n.insert(p(1), 500.0);
    phys.dies.insert(1000, 500);
    let fforce = break_force(500.0, 1.0, 500.0);
    let blows = SimpleBlows { dice: None };
    let f = VFrame::new(VCls::BreakBarrier, p(1), Some(Ent::Door(DoorId(4))));
    let kit = VKit {
        phys: &phys,
        body: &blows,
        roll: rc("violence", "break_barrier"),
    };
    let raw = execute(&f, &barrier(Some(fforce * 0.99)), &kit).unwrap();
    assert_eq!(raw.ok, Some(true));
    assert_eq!(raw.door_to, Some(DoorState::Open));
    let raw = execute(&f, &barrier(Some(fforce * 1.01)), &kit).unwrap();
    assert_eq!(raw.ok, Some(false));
    assert_eq!(raw.door_to, None);
}

#[test]
fn break_barrier_missing_strength_exact_gap() {
    let mut phys = FixedPhysics::degree(Degree::Success);
    phys.force_n.insert(p(1), 500.0);
    let blows = SimpleBlows { dice: None };
    let f = VFrame::new(VCls::BreakBarrier, p(1), Some(Ent::Door(DoorId(4))));
    let kit = VKit {
        phys: &phys,
        body: &blows,
        roll: rc("violence", "break_barrier"),
    };
    let g = execute(&f, &barrier(None), &kit).unwrap_err();
    assert_eq!(
        g,
        Gap {
            what: "strength_unset".into(),
            missing: vec!["oak.mor_pa".into(), "door.thickness_m".into()]
        }
    );
    let (_, o) = run(&f, &barrier(None), &kit);
    assert_eq!(o.unwrap().result, "gap");
}

#[test]
fn shove_spread_mean_and_sd_exact() {
    let eff = 750.0;
    let xs: Vec<f64> = (1..=1000)
        .map(|r| break_force(eff, 1.0, f64::from(r)))
        .collect();
    let n = xs.len() as f64;
    let mean = xs.iter().sum::<f64>() / n;
    let var = xs.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / n;
    let sd = var.sqrt();
    assert!((mean - eff * 4.0).abs() < 1e-6, "mean {mean}");
    let want = BREAK_SD_N / BREAK_MEAN_N * (1.0 - 1.0 / (1000.0f64 * 1000.0)).sqrt();
    assert!(
        (sd / mean - want).abs() < 1e-9,
        "sd/mean {} want {want}",
        sd / mean
    );
}

#[test]
fn self_wound_on_armour_is_actor_effect_not_wounded_offence() {
    let mut v = VPatient::person(p(2), 0.5);
    v.armour = true;
    v.in_fight = false;
    let x = facts_with(v.clone());
    let mut phys = FixedPhysics::degree(Degree::Success);
    phys.dies.insert(6, 1); // weak blow: no patient wound through armour
    let blows = SimpleBlows { dice: Some(&phys) };
    let kit = VKit {
        phys: &phys,
        body: &blows,
        roll: rc("violence", "beat"),
    };
    let (_, o) = run(&fr(VCls::Beat), &x, &kit);
    let o = o.unwrap();
    let actor_wounds = o
        .effects
        .iter()
        .filter(|e| matches!(e, SocEffect::Wound { who: Ent::Actor(a), .. } if *a == p(1)))
        .count();
    assert_eq!(actor_wounds, 1, "{:?}", o.effects);
    assert!(
        o.law.iter().all(|l| l.kind != Offence::Wounded),
        "{:?}",
        o.law
    );
    // No armour: no self-wound.
    v.armour = false;
    let y = facts_with(v);
    let (_, o) = run(&fr(VCls::Beat), &y, &kit);
    let o = o.unwrap();
    assert!(!o
        .effects
        .iter()
        .any(|e| matches!(e, SocEffect::Wound { who: Ent::Actor(a), .. } if *a == p(1))));
}
