use super::*;
use crate::actor::{tests::*, vital_status, VitalStatus};
use crate::dice::DiceScope;
use we_core::id::WorldSeed;

fn src(n: u64) -> DiceSource {
    DiceSource::new(WorldSeed(n), DiceScope::Fight)
}
fn cat() -> Catalog {
    Catalog::standard()
}
fn fighter(n: u64, skill: SkillId, level: u8) -> Actor {
    adult(n).with_skill(skill, level).unwrap()
}
/// Attack until a hit (aimed), return the record.
fn hit_on(
    j: &Judge,
    att: &Actor,
    def: &Actor,
    w: &Weapon,
    aim: BodyPart,
    armor: &[ArmorLayer],
    seed: u64,
) -> AttackRecord {
    for i in 0..1000u64 {
        let opts = AttackOpts {
            aim: Some(aim),
            armor: armor.to_vec(),
            distance_m: Some(if w.is_ranged() { 5.0 } else { 0.5 }),
            ..AttackOpts::default()
        };
        let r = j
            .attack(att, def, w, &src(seed), &RollKey::new(("h", i)), &opts)
            .unwrap();
        if r.hit() {
            return r;
        }
    }
    panic!("no hit");
}

#[test]
fn energies() {
    let c = cat();
    let p = c.weapon("pistol_9mm").unwrap();
    assert!((kinetic_energy_j(p.mass_kg, p.speed_m_s) - 518.4).abs() < 1e-9);
    let a = c.weapon("longbow_arrow").unwrap();
    assert!((kinetic_energy_j(a.mass_kg, a.speed_m_s) - 90.75).abs() < 1e-9);
    assert!(
        (c.weapon("shield_bash").unwrap().speed_m_s - 8.0 * (2.5f64 / 7.5).sqrt()).abs() < 0.005
    );
}

#[test]
fn bandage_bleed_factor_has_the_severity_five_floor() {
    assert_eq!(bandage_bleed_factor(4, Degree::Critical), 0.1);
    assert_eq!(bandage_bleed_factor(5, Degree::Critical), 0.5);
    assert_eq!(bandage_bleed_factor(5, Degree::Failure), 0.7);
    for severity in [4, 5] {
        assert_eq!(bandage_bleed_factor(severity, Degree::Impossible), 1.0);
    }
}

#[test]
fn hit_and_damage_are_separate_and_frozen() {
    // p6 6.29
    let j = Judge::standard();
    let c = cat();
    let sword = c.weapon("sword").unwrap();
    let att = fighter(1, SkillId::MELEE, 100);
    let def = adult(2);
    let rec = hit_on(&j, &att, &def, sword, BodyPart::Chest, &[], 1);
    assert_eq!(rec.part(), Some(BodyPart::Chest));
    let d1 = j
        .resolve_damage(&rec, &att, &def, sword, &src(1), Some(&[]))
        .unwrap();
    if let Some(w) = d1.wound() {
        assert_eq!(w.part, BodyPart::Chest);
    }
    // stronger attacker body or a tiny defender body afterwards changes nothing
    let strong = Actor {
        body: crate::body_ref::make_body(25.0, 1.0, &[], &Default::default()).unwrap(),
        ..att.clone()
    };
    let tiny = Actor {
        body: crate::body_ref::Body::reference(2.0).unwrap(),
        ..def.clone()
    };
    let d2 = j
        .resolve_damage(&rec, &strong, &tiny, sword, &src(1), None)
        .unwrap();
    assert_eq!(d1, d2);
    // A record cannot be deserialized at all (compile_fail doc test in the module docs); a damaged
    // engine store is refused on load (corruption check, not a MAC).
    let mut ledger = AttackLedger::new();
    assert!(ledger.insert(rec.clone()).unwrap());
    assert!(!ledger.insert(rec.clone()).unwrap());
    let mut v = serde_json::to_value(&ledger).unwrap();
    v[0]["core"]["impact_speed_m_s"] = serde_json::json!(500.0);
    assert!(serde_json::from_value::<AttackLedger>(v).is_err());
    // weapon swap, even same name with other stats
    let mut fake = sword.clone();
    fake.mass_kg = 5.0;
    assert_eq!(
        j.resolve_damage(&rec, &att, &def, &fake, &src(1), None),
        Err(CheckError::Mismatch("weapon"))
    );
    assert_eq!(
        j.resolve_damage(&rec, &att, &def, c.weapon("axe").unwrap(), &src(1), None),
        Err(CheckError::Mismatch("weapon"))
    );
    // armour mismatch, other exchange
    let mail = c.armor_layer("mail").unwrap().clone();
    assert_eq!(
        j.resolve_damage(&rec, &att, &def, sword, &src(1), Some(&[mail])),
        Err(CheckError::Mismatch("armor"))
    );
    assert_eq!(
        j.resolve_damage(&rec, &def, &att, sword, &src(1), None),
        Err(CheckError::Mismatch("attacker"))
    );
    // round trip of the engine's ledger keeps the record; damage by id equals damage by record
    let back: AttackLedger =
        serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
    assert_eq!(back, ledger);
    assert_eq!(
        j.resolve_damage_by_id(&back, rec.id(), &att, &def, sword, &src(1), None)
            .unwrap(),
        d1
    );
    assert_eq!(
        j.resolve_damage_by_id(
            &AttackLedger::new(),
            rec.id(),
            &att,
            &def,
            sword,
            &src(1),
            None
        ),
        Err(CheckError::Mismatch("attack id"))
    );
}

#[test]
fn ledger_refuses_forged_miss_turned_hit() {
    // The reviewer's probe: a genuine OutOfReach miss edited into a neck hit at 60 m/s with its digest
    // recomputed. Records have no Deserialize; the ledger loader refuses an edited core.
    let j = Judge::standard();
    let c = cat();
    let sword = c.weapon("sword").unwrap();
    let (att, def) = (fighter(1, SkillId::MELEE, 50), adult(2));
    let mut ledger = AttackLedger::new();
    let opts = AttackOpts {
        distance_m: Some(5.0),
        ..AttackOpts::default()
    };
    let id = j
        .attack_logged(
            &mut ledger,
            &att,
            &def,
            sword,
            &src(1),
            &RollKey::new("far"),
            &opts,
        )
        .unwrap();
    assert_eq!(
        ledger.get(id).unwrap().reason(),
        Some(AttackReason::OutOfReach)
    );
    let mut v = serde_json::to_value(&ledger).unwrap();
    v[0]["core"]["hit"] = serde_json::json!(true);
    v[0]["core"]["part"] = serde_json::json!("neck");
    v[0]["core"]["impact_speed_m_s"] = serde_json::json!(60.0);
    assert!(serde_json::from_value::<AttackLedger>(v.clone()).is_err());
    // a duplicate id is refused too
    let dup = serde_json::json!([v[0].clone(), v[0].clone()]);
    assert!(serde_json::from_value::<AttackLedger>(dup).is_err());
    // the genuine miss resolves to no wound
    let d = j
        .resolve_damage_by_id(&ledger, id, &att, &def, sword, &src(1), None)
        .unwrap();
    assert!(d.wound().is_none());
}

/// Exhaustive reference of `expected_damage`: every spread x vessel x vital face.
fn brute_expected(j: &Judge, inp: &DamageInput<'_>) -> [f64; 6] {
    let mut p = [0.0; 6];
    for s in 1..=100u8 {
        for e in 1..=100u8 {
            for v in 1..=100u8 {
                p[usize::from(damage_calc(&j.rules, inp, s, e, v).severity)] += 1e-6;
            }
        }
    }
    p
}

#[test]
fn expected_damage_matches_exhaustive_enumeration() {
    let j = Judge::standard();
    let c = cat();
    // The reviewer's loaded pierce weapon (~3 kJ) to the head: both dice matter.
    let mut slug = c.weapon("pistol_9mm").unwrap().clone();
    slug.kind = DamageKind::Pierce;
    slug.mass_kg = 0.03;
    slug.speed_m_s = 450.0;
    let sword = c.weapon("sword").unwrap();
    let mace = c.weapon("mace").unwrap();
    for (w, part, speed) in [
        (&slug, BodyPart::Head, 450.0),
        (sword, BodyPart::Neck, sword.speed_m_s),
        (mace, BodyPart::Head, mace.speed_m_s * 2.0),
    ] {
        let inp = DamageInput {
            weapon: w,
            part,
            impact_speed_m_s: speed,
            target_mass_kg: 66.7,
            attacker_mass_kg: 66.7,
            degree: Degree::Success,
            armor: &[],
        };
        let fast = j.expected_damage(&inp);
        let slow = brute_expected(&j, &inp);
        let sum: f64 = fast.severity_p.iter().sum();
        assert!((sum - 1.0).abs() < 1e-9);
        for k in 0..6 {
            assert!(
                (fast.severity_p[k] - slow[k]).abs() < 1e-9,
                "{} {part:?} sev {k}: {} vs {}",
                w.name,
                fast.severity_p[k],
                slow[k]
            );
        }
    }
}

#[test]
fn armour_cases() {
    // p6 6.30-6.32
    let j = Judge::standard();
    let c = cat();
    let plate = c.armor_layer("plate_2mm").unwrap().clone();
    let mail = c.armor_layer("mail").unwrap().clone();
    let gambeson = c.armor_layer("gambeson").unwrap().clone();
    let def = adult(2);
    let calc = |w: &Weapon, part, armor: &[ArmorLayer], speed: f64, s: u8| {
        damage_calc(
            &j.rules,
            &DamageInput {
                weapon: w,
                part,
                impact_speed_m_s: speed,
                target_mass_kg: def.body.mass_kg,
                attacker_mass_kg: 66.6667,
                degree: Degree::Success,
                armor,
            },
            s,
            50,
            50,
        )
    };
    let arrow = c.weapon("longbow_arrow").unwrap();
    let pistol = c.weapon("pistol_9mm").unwrap();
    for s in [1u8, 50, 100] {
        let a = calc(
            arrow,
            BodyPart::Chest,
            std::slice::from_ref(&plate),
            55.0,
            s,
        );
        assert!(a.severity == 0 || a.kind == DamageKind::Blunt);
        let p = calc(
            pistol,
            BodyPart::Chest,
            std::slice::from_ref(&plate),
            359.0,
            s,
        );
        assert_eq!(p.kind, DamageKind::Pierce);
        // plate on the chest does not protect a leg
        let leg_with = calc(
            pistol,
            BodyPart::LeftLeg,
            std::slice::from_ref(&plate),
            359.0,
            s,
        );
        let leg_without = calc(pistol, BodyPart::LeftLeg, &[], 359.0, s);
        assert_eq!(leg_with.net_j, leg_without.net_j);
    }
    let fist = c.weapon("fist").unwrap();
    let sword = c.weapon("sword").unwrap();
    let f = calc(fist, BodyPart::Chest, std::slice::from_ref(&mail), 8.0, 50);
    let s = calc(
        sword,
        BodyPart::Chest,
        std::slice::from_ref(&mail),
        12.0,
        50,
    );
    assert!((f.net_j - f.energy_j * 0.25).abs() < 1e-9);
    assert!((s.net_j - s.energy_j * 0.25).abs() < 1e-9);
    assert!(f.net_j < s.net_j);
    let g = calc(
        fist,
        BodyPart::Chest,
        std::slice::from_ref(&gambeson),
        8.0,
        50,
    );
    assert!((g.net_j - (g.energy_j - 25.0).max(0.25 * g.energy_j)).abs() < 1e-9);
}

#[test]
fn striker_wound() {
    // p6 6.33
    let j = Judge::standard();
    let c = cat();
    let mail = c.armor_layer("mail").unwrap().clone();
    let att = fighter(1, SkillId::MELEE, 100);
    let def = adult(2);
    let fist = c.weapon("fist").unwrap();
    let rec = hit_on(
        &j,
        &att,
        &def,
        fist,
        BodyPart::Chest,
        std::slice::from_ref(&mail),
        2,
    );
    let d = j
        .resolve_damage(&rec, &att, &def, fist, &src(2), None)
        .unwrap();
    let sw = d.striker_wound().expect("hand bruise");
    assert_eq!((sw.part, sw.kind), (BodyPart::RightArm, DamageKind::Blunt));
    let e = d.energy_j() * 0.75;
    assert_eq!(
        sw.severity,
        grade(injury_ratio(
            e,
            BodyPart::RightArm,
            DamageKind::Blunt,
            1.0,
            att.body.mass_kg
        ))
    );
    let a1 = apply_striker_wound(&att, &d).unwrap();
    assert_eq!(apply_striker_wound(&a1, &d).unwrap(), a1);
    assert!(apply_striker_wound(&def, &d).is_err());
    // none bare-handed against no armour, none with a mace, none on a miss
    let bare = hit_on(&j, &att, &def, fist, BodyPart::Chest, &[], 3);
    assert!(j
        .resolve_damage(&bare, &att, &def, fist, &src(3), None)
        .unwrap()
        .striker_wound()
        .is_none());
    let mace = c.weapon("mace").unwrap();
    let m = hit_on(
        &j,
        &att,
        &def,
        mace,
        BodyPart::Chest,
        std::slice::from_ref(&mail),
        4,
    );
    assert!(j
        .resolve_damage(&m, &att, &def, mace, &src(4), None)
        .unwrap()
        .striker_wound()
        .is_none());
    let miss = j
        .attack(
            &att,
            &def,
            fist,
            &src(5),
            &RollKey::new("far"),
            &AttackOpts {
                distance_m: Some(3.0),
                armor: vec![mail],
                ..AttackOpts::default()
            },
        )
        .unwrap();
    assert_eq!(miss.reason(), Some(AttackReason::OutOfReach));
    let dm = j
        .resolve_damage(&miss, &att, &def, fist, &src(5), None)
        .unwrap();
    assert!(dm.striker_wound().is_none() && dm.wound().is_none());
}

#[test]
fn bleeding_rules() {
    // p6 6.34 (rule parts) and 6.20
    assert_eq!(
        wound_bleed_ml_min(2, DamageKind::Blunt, BodyPart::Chest),
        0.0
    );
    assert_eq!(
        wound_bleed_ml_min(4, DamageKind::Blunt, BodyPart::Chest),
        60.0 * 0.15
    );
    assert_eq!(
        wound_bleed_ml_min(3, DamageKind::Blunt, BodyPart::Head),
        15.0 * 0.15
    );
    assert_eq!(wound_bleed_ml_min(2, DamageKind::Cut, BodyPart::Chest), 3.0);
    assert_eq!(
        wound_bleed_ml_min(3, DamageKind::Pierce, BodyPart::Neck),
        21.0
    );
    let mut a = adult(1);
    a.wounds.push(Wound {
        id: <WoundId as crate::ids::WoundIds>::derived(1u64),
        part: BodyPart::Chest,
        kind: DamageKind::Cut,
        severity: 3,
        bleed_ml_min: 40.0,
        age_s: 0.0,
    });
    let one = advance_bleeding(&a, 600.0).unwrap();
    let expect = 40.0 / 60.0 * 900.0 * (1.0 - math::exp(-600.0 / 900.0)) / 1000.0;
    assert!((one.blood_lost_l - expect).abs() < 1e-9);
    let two = advance_bleeding(&advance_bleeding(&a, 250.0).unwrap(), 350.0).unwrap();
    assert!((one.blood_lost_l - two.blood_lost_l).abs() < 1e-9);
    assert!(advance_bleeding(&a, f64::NAN).is_err());
    assert!(advance_bleeding(&a, -1.0).is_err());
    // a never-clotting wound bleeds linearly and blood loss is capped
    a.wounds[0].severity = 5;
    a.wounds[0].bleed_ml_min = 800.0;
    let long = advance_bleeding(&a, 36_000.0).unwrap();
    assert_eq!(long.blood_lost_l, blood_volume_l(&a.body));
    assert_eq!(vital_status(&long), VitalStatus::Dead);
}

/// we-body request 4: a tourniquet on a limb stops that wound's bleeding (the wound still ages);
/// on the trunk the flag changes nothing.
#[test]
fn tourniquet_stops_limb_bleeding() {
    let care = crate::actor::WoundCare {
        healed: 0.0,
        tourniquet: true,
    };
    let mut a = adult(1);
    let leg = <WoundId as crate::ids::WoundIds>::derived(1u64);
    let chest = <WoundId as crate::ids::WoundIds>::derived(2u64);
    a.wounds.push(Wound {
        id: leg,
        part: BodyPart::LeftLeg,
        kind: DamageKind::Cut,
        severity: 4,
        bleed_ml_min: 60.0,
        age_s: 0.0,
    });
    a.wounds.push(Wound {
        id: chest,
        part: BodyPart::Chest,
        kind: DamageKind::Cut,
        severity: 3,
        bleed_ml_min: 40.0,
        age_s: 0.0,
    });
    let free = advance_bleeding(&a, 300.0).unwrap();
    let both = wound_loss_ml(&a.wounds[0], 300.0) + wound_loss_ml(&a.wounds[1], 300.0);
    assert!((free.blood_lost_l - both / 1000.0).abs() < 1e-12);
    a.wound_care.insert(leg, care);
    let tq = advance_bleeding(&a, 300.0).unwrap();
    assert!((tq.blood_lost_l - wound_loss_ml(&a.wounds[1], 300.0) / 1000.0).abs() < 1e-12);
    assert!(tq.blood_lost_l < free.blood_lost_l);
    assert_eq!(tq.wounds[0].age_s, 300.0);
    a.wound_care.clear();
    a.wound_care.insert(chest, care);
    assert_eq!(
        advance_bleeding(&a, 300.0).unwrap().blood_lost_l,
        free.blood_lost_l
    );
}

#[test]
fn closed_bruise_and_split_skin() {
    // p6 6.34
    let j = Judge::standard();
    let c = cat();
    let club = c.weapon("club").unwrap();
    for deg in [Degree::Success, Degree::Critical] {
        for s in [1u8, 50, 100] {
            let inp = DamageInput {
                weapon: club,
                part: BodyPart::Chest,
                impact_speed_m_s: 12.0,
                target_mass_kg: 66.6667,
                attacker_mass_kg: 66.6667,
                degree: deg,
                armor: &[],
            };
            let d = damage_calc(&j.rules, &inp, s, 50, 50);
            assert_eq!(d.kind, DamageKind::Blunt);
            if d.severity < 4 {
                assert_eq!(wound_bleed_ml_min(d.severity, d.kind, BodyPart::Chest), 0.0);
            }
            let fast = DamageInput {
                impact_speed_m_s: 25.0,
                ..inp.clone()
            };
            let d = damage_calc(&j.rules, &fast, s, 50, 50);
            assert!(d.severity >= 4);
            assert_eq!(
                wound_bleed_ml_min(d.severity, d.kind, BodyPart::Chest),
                math::round_to(BLEED_ML_MIN[usize::from(d.severity)] * 0.15, 3)
            );
        }
    }
}

#[test]
fn child_strikes_slower() {
    // p6 6.35
    let club = cat().weapon("club").unwrap().clone();
    let kid = Actor::new(pid(1), crate::body_ref::Body::reference(6.0).unwrap());
    assert!(strike_speed(&kid, &club) < 0.6 * strike_speed(&adult(2), &club));
}

#[test]
fn hit_location() {
    // p6 6.36
    let j = Judge::standard();
    let c = cat();
    let fist = c.weapon("fist").unwrap();
    let def = adult(9);
    let a1 = fighter(1, SkillId::MELEE, 100);
    let a2 = fighter(2, SkillId::MELEE, 100);
    let (mut hits, mut heads, mut same, mut both) = (0, 0, 0, 0);
    for i in 0..6000u64 {
        let k = RollKey::new(("loc", i));
        let r1 = j
            .attack(&a1, &def, fist, &src(7), &k, &AttackOpts::default())
            .unwrap();
        let r2 = j
            .attack(&a2, &def, fist, &src(7), &k, &AttackOpts::default())
            .unwrap();
        if r1.hit() {
            hits += 1;
            if r1.part() == Some(BodyPart::Head) {
                heads += 1;
            }
        }
        if r1.hit() && r2.hit() {
            both += 1;
            if r1.part() == r2.part() {
                same += 1;
            }
        }
    }
    assert!(hits > 3000);
    let share = f64::from(heads) / f64::from(hits);
    assert!((share - 0.09).abs() < 0.02, "{share}");
    assert!(f64::from(same) / f64::from(both) < 0.5);
}

#[test]
fn reach_and_range() {
    // p6 6.37
    let j = Judge::standard();
    let c = cat();
    let att = fighter(1, SkillId::FIREARMS, 100)
        .with_skill(SkillId::ARCHERY, 100)
        .unwrap()
        .with_skill(SkillId::MELEE, 50)
        .unwrap();
    let def = adult(2);
    let at = |w: &str, d: Option<f64>| {
        j.attack(
            &att,
            &def,
            c.weapon(w).unwrap(),
            &src(8),
            &RollKey::new(w),
            &AttackOpts {
                distance_m: d,
                ..AttackOpts::default()
            },
        )
        .unwrap()
    };
    assert_eq!(
        at("fist", Some(3.0)).reason(),
        Some(AttackReason::OutOfReach)
    );
    assert_eq!(
        at("pistol_9mm", Some(1000.0)).reason(),
        Some(AttackReason::OutOfRange)
    );
    assert_eq!(
        at("pistol_9mm", Some(1e6)).reason(),
        Some(AttackReason::OutOfRange)
    );
    assert_eq!(
        at("longbow_arrow", Some(1e5)).reason(),
        Some(AttackReason::OutOfRange)
    );
    for w in c.weapons.keys() {
        let r = at(w, None);
        assert!(
            !matches!(
                r.reason(),
                Some(AttackReason::OutOfReach | AttackReason::OutOfRange)
            ),
            "{w}"
        );
    }
    assert!(
        at("pistol_9mm", Some(150.0)).impact_speed_m_s()
            < 0.8 * at("pistol_9mm", Some(5.0)).impact_speed_m_s()
    );
    assert!(j
        .attack(
            &att,
            &def,
            c.weapon("fist").unwrap(),
            &src(8),
            &RollKey::new(1u64),
            &AttackOpts {
                distance_m: Some(f64::NAN),
                ..AttackOpts::default()
            }
        )
        .is_err());
}

#[test]
fn one_hit_then_an_hour() {
    // p6 6.38
    let j = Judge::standard();
    let c = cat();
    let att = fighter(1, SkillId::MELEE, 100)
        .with_skill(SkillId::FIREARMS, 100)
        .unwrap()
        .with_skill(SkillId::ARCHERY, 100)
        .unwrap();
    let def = adult(2);
    let mut pistol_kills = 0;
    for name in ["pistol_9mm", "longbow_arrow", "sword", "spear", "knife"] {
        let w = c.weapon(name).unwrap();
        let (mut n, mut dead) = (0, 0);
        for i in 0..400u64 {
            let rec = j
                .attack(
                    &att,
                    &def,
                    w,
                    &src(9),
                    &RollKey::new((name, i)),
                    &AttackOpts {
                        distance_m: Some(if w.is_ranged() { 5.0 } else { 0.5 }),
                        ..AttackOpts::default()
                    },
                )
                .unwrap();
            if !rec.hit() {
                continue;
            }
            n += 1;
            let d = j
                .resolve_damage(&rec, &att, &def, w, &src(9), None)
                .unwrap();
            let after = advance_bleeding(&apply_damage(&def, &d).unwrap(), 3600.0).unwrap();
            if vital_status(&after) == VitalStatus::Dead {
                dead += 1;
            }
        }
        assert!(n > 100);
        let share = f64::from(dead) / f64::from(n);
        assert!(share < 0.35, "{name} {share}");
        if name == "pistol_9mm" {
            pistol_kills = dead;
            assert!(share > 0.05, "{share}");
        }
    }
    assert!(pistol_kills > 0);
    // fist to neck never > 4, to arm never > 2; arrow vs helmet monotone in speed
    let fist = c.weapon("fist").unwrap();
    let helmet = c.armor_layer("helmet").unwrap().clone();
    let arrow = c.weapon("longbow_arrow").unwrap();
    for s in 1..=100u8 {
        for deg in [Degree::Success, Degree::Great, Degree::Critical] {
            let neck = damage_calc(
                &j.rules,
                &DamageInput {
                    weapon: fist,
                    part: BodyPart::Neck,
                    impact_speed_m_s: 8.1,
                    target_mass_kg: 66.6667,
                    attacker_mass_kg: 66.6667,
                    degree: deg,
                    armor: &[],
                },
                s,
                s,
                s,
            );
            assert!(neck.severity <= 4);
            let arm = damage_calc(
                &j.rules,
                &DamageInput {
                    weapon: fist,
                    part: BodyPart::LeftArm,
                    impact_speed_m_s: 8.1,
                    target_mass_kg: 66.6667,
                    attacker_mass_kg: 66.6667,
                    degree: deg,
                    armor: &[],
                },
                s,
                s,
                s,
            );
            assert!(arm.severity <= 2);
        }
        let mut last = 0;
        for v in 40..90 {
            let d = damage_calc(
                &j.rules,
                &DamageInput {
                    weapon: arrow,
                    part: BodyPart::Head,
                    impact_speed_m_s: f64::from(v),
                    target_mass_kg: 66.6667,
                    attacker_mass_kg: 66.6667,
                    degree: Degree::Success,
                    armor: std::slice::from_ref(&helmet),
                },
                s,
                100,
                100,
            );
            assert!(d.severity >= last);
            last = d.severity;
        }
    }
}

#[test]
fn blunt_cap_fix() {
    // fix p6 7.1: a mace to the neck never gives severity 5 under the improved rules
    let j = Judge::standard();
    let p = Judge::python_parity();
    let mace = cat().weapon("mace").unwrap().clone();
    let inp = DamageInput {
        weapon: &mace,
        part: BodyPart::Neck,
        impact_speed_m_s: 15.6,
        target_mass_kg: 66.6667,
        attacker_mass_kg: 66.6667,
        degree: Degree::Critical,
        armor: &[],
    };
    let (mut new5, mut old5) = (0, 0);
    for s in 1..=100u8 {
        if damage_calc(&j.rules, &inp, s, 1, 1).severity == 5 {
            new5 += 1;
        }
        if damage_calc(&p.rules, &inp, s, 1, 1).severity == 5 {
            old5 += 1;
        }
    }
    assert_eq!(new5, 0);
    assert!(old5 > 0);
}

#[test]
fn defence_disadvantage_weakens_the_defenders_roll() {
    let j = Judge::standard();
    let c = cat();
    let att = fighter(1, SkillId::MELEE, 60);
    let def = fighter(2, SkillId::PARRY, 70);
    let sword = c.weapon("sword").unwrap();
    let (mut plain, mut flank) = (0, 0);
    for i in 0..400u64 {
        let k = RollKey::new(("flank", i));
        let base = AttackOpts {
            defense: Defense::Parry,
            ..AttackOpts::default()
        };
        let a = j.attack(&att, &def, sword, &src(3), &k, &base).unwrap();
        let b = j
            .attack(
                &att,
                &def,
                sword,
                &src(3),
                &k,
                &AttackOpts {
                    defense_disadvantage: 2,
                    ..base.clone()
                },
            )
            .unwrap();
        // The attacker's own roll is untouched; only the defence gets worse.
        assert_eq!(
            a.attack_check().map(|x| x.degree()),
            b.attack_check().map(|x| x.degree())
        );
        if a.attack_check().is_some_and(|x| x.success()) {
            assert!(b.defense_check().is_some(), "the record keeps the defence");
        }
        plain += u32::from(a.hit());
        flank += u32::from(b.hit());
    }
    assert!(flank > plain, "hits {plain} -> {flank}");
}

#[test]
fn missile_defence() {
    // p6 6.39
    let j = Judge::standard();
    let c = cat();
    let shooter = fighter(1, SkillId::FIREARMS, 100)
        .with_skill(SkillId::ARCHERY, 100)
        .unwrap();
    let def = fighter(2, SkillId::DODGE, 60);
    let pistol = c.weapon("pistol_9mm").unwrap();
    let arrow = c.weapon("longbow_arrow").unwrap();
    let mut saw_block = false;
    for i in 0..200u64 {
        let k = RollKey::new(("m", i));
        let r = j
            .attack(
                &shooter,
                &def,
                pistol,
                &src(10),
                &k,
                &AttackOpts {
                    distance_m: Some(1.0),
                    defense: Defense::Dodge,
                    ..AttackOpts::default()
                },
            )
            .unwrap();
        if r.attack_check().is_some_and(|a| a.success()) {
            assert_eq!(r.reason(), Some(AttackReason::TooFastToReact));
            assert!(r.hit() && r.defense_check().is_none());
            saw_block = true;
            let ant = j
                .attack(
                    &shooter,
                    &def,
                    pistol,
                    &src(10),
                    &k,
                    &AttackOpts {
                        distance_m: Some(1.0),
                        defense: Defense::Dodge,
                        anticipated: true,
                        ..AttackOpts::default()
                    },
                )
                .unwrap();
            assert!(ant.defense_check().is_some());
            let ar = j
                .attack(
                    &shooter,
                    &def,
                    arrow,
                    &src(10),
                    &k,
                    &AttackOpts {
                        distance_m: Some(50.0),
                        defense: Defense::Dodge,
                        ..AttackOpts::default()
                    },
                )
                .unwrap();
            if ar.attack_check().is_some_and(|a| a.success()) {
                assert!(ar.defense_check().is_some());
            }
            let parry = j
                .attack(
                    &shooter,
                    &def,
                    arrow,
                    &src(10),
                    &k,
                    &AttackOpts {
                        distance_m: Some(50.0),
                        defense: Defense::Parry,
                        ..AttackOpts::default()
                    },
                )
                .unwrap();
            if parry.attack_check().is_some_and(|a| a.success()) {
                assert_eq!(parry.reason(), Some(AttackReason::CannotParryMissile));
            }
        }
    }
    assert!(saw_block);
}

#[test]
fn movement_and_turns() {
    // p6 6.40, 6.42
    let a = adult(1);
    let t = start_turn(&a, DEFAULT_ROUND_S).unwrap();
    assert_eq!((t.action, t.reaction, t.move_m), (1, 1, 21.9));
    let t2 = spend(&t, Budget::Move, 5.0).unwrap();
    assert_eq!(t2.move_m, 16.9);
    let t3 = spend(&t, Budget::Action, 1.0).unwrap();
    assert_eq!(
        spend(&t3, Budget::Action, 1.0),
        Err(CheckError::NotEnough(Budget::Action))
    );
    assert!(spend(&t, Budget::Move, f64::NAN).is_err());
    let grabbed = add_condition(&a, Condition::Grabbed, None, 1).unwrap();
    assert_eq!(effective_speed(&grabbed), 0.0);
    let prone = add_condition(&a, Condition::Prone, None, 1).unwrap();
    assert!(effective_speed(&prone) < effective_speed(&a));
    let ex = add_condition(&a, Condition::Exhausted, None, 5).unwrap();
    assert_eq!(start_turn(&ex, 3.0).unwrap().action, 0);
    // stand up
    let pt = start_turn(&prone, 3.0).unwrap();
    let (up, ut) = stand_up(&prone, &pt, 3.0).unwrap();
    assert!(!up.has(Condition::Prone));
    assert_eq!(ut.move_m, 10.95);
    let spent = spend(&pt, Budget::Move, pt.move_m).unwrap();
    assert_eq!(stand_up(&prone, &spent, 3.0).unwrap().1.move_m, 0.0);
    let held = add_condition(&prone, Condition::Grabbed, None, 1).unwrap();
    assert!(stand_up(&held, &pt, 3.0).unwrap().0.has(Condition::Prone));
    let mut legless = prone.clone();
    for part in [BodyPart::LeftLeg, BodyPart::RightLeg] {
        legless.wounds.push(Wound {
            id: <WoundId as crate::ids::WoundIds>::derived(part),
            part,
            kind: DamageKind::Cut,
            severity: 5,
            bleed_ml_min: 0.0,
            age_s: 0.0,
        });
    }
    assert!(stand_up(&legless, &pt, 3.0)
        .unwrap()
        .0
        .has(Condition::Prone));
    legless.wounds.pop();
    assert!(!stand_up(&legless, &pt, 3.0)
        .unwrap()
        .0
        .has(Condition::Prone));
    // we-body request 4: tourniquets on both legs (minor cuts) leave no working leg either.
    let mut tq = prone.clone();
    for part in [BodyPart::LeftLeg, BodyPart::RightLeg] {
        let id = <WoundId as crate::ids::WoundIds>::derived((part, 9u8));
        tq.wounds.push(Wound {
            id,
            part,
            kind: DamageKind::Cut,
            severity: 1,
            bleed_ml_min: 0.0,
            age_s: 0.0,
        });
        tq.wound_care.insert(
            id,
            crate::actor::WoundCare {
                healed: 0.0,
                tourniquet: true,
            },
        );
    }
    assert!(stand_up(&tq, &pt, 3.0).unwrap().0.has(Condition::Prone));
    tq.wound_care.clear();
    assert!(!stand_up(&tq, &pt, 3.0).unwrap().0.has(Condition::Prone));
}

#[test]
fn initiative_order_free() {
    let s = src(11);
    let (a, b, c) = (adult(0), adult(1), adult(2));
    let k = RollKey::new("round");
    let r1 = roll_initiative(&[&a, &b, &c], &s, &k);
    let r2 = roll_initiative(&[&c, &a, &b], &s, &k);
    assert_eq!(r1, r2);
    assert!(r1.windows(2).all(|w| w[0].time_ms <= w[1].time_ms));
    let mut dead = adult(3);
    dead.blood_lost_l = blood_volume_l(&dead.body);
    let r3 = roll_initiative(&[&dead, &a], &s, &k);
    assert!(!r3[1].can_act && r3[1].id == dead.id);
}

#[test]
fn apply_damage_idempotent_and_prone() {
    let j = Judge::standard();
    let c = cat();
    let att = fighter(1, SkillId::MELEE, 100);
    let def = adult(2);
    let axe = c.weapon("axe").unwrap();
    for seed in 0..40u64 {
        let rec = hit_on(&j, &att, &def, axe, BodyPart::LeftLeg, &[], 20 + seed);
        let d = j
            .resolve_damage(&rec, &att, &def, axe, &src(20 + seed), None)
            .unwrap();
        let once = apply_damage(&def, &d).unwrap();
        assert_eq!(apply_damage(&once, &d).unwrap(), once);
        if let Some(w) = d.wound() {
            assert_eq!(once.has(Condition::Prone), w.severity >= 3);
        }
        assert!(apply_damage(&att, &d).is_err());
    }
}

#[test]
fn expected_damage_is_a_distribution() {
    let j = Judge::standard();
    let c = cat();
    let sword = c.weapon("sword").unwrap();
    let e = j.expected_damage(&DamageInput {
        weapon: sword,
        part: BodyPart::Chest,
        impact_speed_m_s: 12.0,
        target_mass_kg: 66.6667,
        attacker_mass_kg: 66.6667,
        degree: Degree::Success,
        armor: &[],
    });
    let total: f64 = e.severity_p.iter().sum();
    assert!((total - 1.0).abs() < 1e-9);
    assert!(
        (e.mean_energy_j - kinetic_energy_j(2.0, 12.0)).abs() < 0.01 * kinetic_energy_j(2.0, 12.0)
    );
}

#[test]
fn catalog_load() {
    let mut c = Catalog::standard();
    c.load_json(r#"{"weapons":[{"name":"sling_stone","skill":1,"kind":"blunt","mass_kg":0.05,"speed_m_s":30,"contact_cm2":5,"powered":"body","range_m":30,"drag_per_m":0.002}]}"#).unwrap();
    assert!(c.weapon("sling_stone").unwrap().is_ranged());
    assert!(c.load_json(r#"{"weapons":[{"name":"","skill":1,"kind":"blunt","mass_kg":1,"speed_m_s":1,"contact_cm2":1,"powered":"body"}]}"#).is_err());
    assert!(c.load_json("{").is_err());
    assert!(c.weapon("nope").is_err());
}
