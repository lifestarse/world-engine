use super::*;

/// Chokes the captive until the fight puts him out. A captive who breaks free first is held
/// again; the hold starts with the breath held for 14 s, so one whole moment of it is enough.
pub(in super::super) fn choke_out(
    e: &mut Engine<MemStore>,
    run: &mut SceneRun,
    h: PersonId,
    c: PersonId,
) {
    use we_contracts::fight::{Grab, SheetCondition};
    let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
    run.scene.actors.get_mut(&ha).unwrap().sheet.mass_kg = 110.0;
    run.scene.actors.get_mut(&ca).unwrap().sheet.mass_kg = 45.0;
    for _ in 0..20 {
        let f = run.scene.fight.as_mut().unwrap();
        f.grabbed.entry(ha).or_insert(Grab {
            target: ca,
            what: we_contracts::scales::GrabWhat::Body,
            item: None,
        });
        let s = &mut run.scene.actors.get_mut(&ca).unwrap().sheet;
        for k in ["grabbed", "prone"] {
            let k = we_contracts::keys::ConditionKey::new(k).unwrap();
            s.conditions.insert(
                k,
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
        }
        s.body.breath_held_s = Some(14.0);
        let rows = fight_moment(e, run, &choke_moves(ha, ca), c, &land());
        if has_row(&rows, Code::Fainted, ca) {
            return;
        }
    }
    panic!("the choke never put the captive out");
}

#[test]
pub(in super::super) fn a_choked_out_captive_stays_out_until_after_the_release() {
    let (mut e, mut run, h, c) = duel(7);
    let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
    choke_out(&mut e, &mut run, h, c);
    assert_eq!(vit(&e, c).loc_cause, Some(LocCause::Asphyxia));
    // Sixty seconds more, three times the shock timer of the body.
    for i in 0..10 {
        let rows = fight_moment(&mut e, &mut run, &choke_moves(ha, ca), c, &land());
        assert!(has_row(&rows, Code::Choked, ha), "moment {i}: {rows:?}");
        assert!(!has_row(&rows, Code::Fainted, ca), "one faint, moment {i}");
        assert!(status(&run, ca, FightStatus::Fainted), "moment {i}");
        assert_eq!(vit(&e, c).loc_cause, Some(LocCause::Asphyxia));
    }
    // The neck is free: he comes to 20 s later, in the fight and in the world at once.
    run.scene.fight.as_mut().unwrap().grabbed.remove(&ha);
    for i in 0..3 {
        let rows = fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &land());
        assert!(!has_row(&rows, Code::Woke, ca), "moment {i}");
        assert!(status(&run, ca, FightStatus::Fainted), "moment {i}");
        assert!(!vit(&e, c).conscious(), "moment {i}");
    }
    let rows = fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &land());
    assert!(has_row(&rows, Code::Woke, ca), "{rows:?}");
    assert!(vit(&e, c).conscious());
    assert!(!status(&run, ca, FightStatus::Fainted));
}

#[test]
pub(in super::super) fn a_woke_row_does_not_wake_a_body_its_blood_loss_keeps_down() {
    let (mut e, mut run, h, c) = duel(7);
    let ca = ActorId::Person(c);
    choke_out(&mut e, &mut run, h, c);
    assert_eq!(vit(&e, c).loc_cause, Some(LocCause::Asphyxia));
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    b.blood.lost_l = 0.45 * b.blood_volume_l();
    let sheet = run.scene.fight.as_mut().unwrap().bodies.get_mut(&ca);
    let conds = &mut sheet.unwrap().conditions;
    conds.retain(|k, _| k.as_str() != faint::FAINTED);
    let id = run.id;
    let woke = [FightRow::new(Code::Woke.key(), Some(ca), None)];
    e.body_faint(&mut run, id, &woke, &[ca].into());
    assert_eq!(vit(&e, c).loc_cause, Some(LocCause::BloodLoss));
    assert!(run.scene.actors[&ca].unconscious);
    let at = run.next_time();
    e.sync_fight_sheets(&mut run, at);
    let conds = &run.scene.fight.as_ref().unwrap().bodies[&ca].conditions;
    let out = conds.keys().any(|k| k.as_str() == "unconscious");
    assert!(out, "out in the fight too: {conds:?}");
    e.commit(false, false).unwrap();
    let told = e.god().events_of::<WorldEvent>().unwrap();
    assert!(!told
        .iter()
        .any(|w| matches!(w, WorldEvent::Fainted { woke: true, .. })));
}

#[test]
pub(in super::super) fn what_becomes_of_a_fighter_who_left_is_no_loss_of_the_fight() {
    let (mut e, mut run, _, c) = duel(7);
    let ca = ActorId::Person(c);
    run.scene.actors.remove(&ca);
    let f = run.scene.fight.as_mut().unwrap();
    f.status.entry(ca).or_default().insert(FightStatus::Fled);
    let (sheet, flags) = (f.bodies[&ca].clone(), f.status[&ca].clone());
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    b.blood.lost_l = 0.45 * b.blood_volume_l();
    b.water.in_water = true;
    b.water.head = HeadPos::Under;
    assert!(b.die_from_fight(we_body::types::DeathCause::Drowning, &mut Vec::new()));
    let at = run.next_time();
    e.sync_fight_sheets(&mut run, at);
    let f = run.scene.fight.as_ref().unwrap();
    assert_eq!((&f.bodies[&ca], &f.status[&ca]), (&sheet, &flags));
    let l = we_links::fight::with_cx(&run.scene, we_fight::outcome::losses).unwrap();
    assert!(l.fled.contains(&ca));
    assert!(!l.killed.contains(&ca) && !l.drowned.contains(&ca));
}

#[test]
pub(in super::super) fn a_choke_holds_the_shock_timer_of_a_body_already_out() {
    let (mut e, mut run, h, c) = duel(7);
    let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
    let id = run.id;
    let none = BTreeSet::new();
    e.body_faint(
        &mut run,
        id,
        &[FightRow::new(Code::Fainted.key(), Some(ca), None)],
        &none,
    );
    assert_eq!(vit(&e, c).loc_cause, Some(LocCause::Shock));
    let choked = [FightRow::new(Code::Choked.key(), Some(ha), Some(ca))];
    for i in 0..10 {
        e.body_faint(&mut run, id, &choked, &none);
        step_body(&mut e, &run, c, &land(), 6.0, None);
        assert!(!vit(&e, c).conscious(), "moment {i}");
    }
    // The neck is free: the shock timer runs again.
    step_body(&mut e, &run, c, &land(), 6.0, None);
    assert!(!vit(&e, c).conscious());
    step_body(&mut e, &run, c, &land(), 24.0, None);
    assert!(vit(&e, c).conscious());
}

#[test]
pub(in super::super) fn only_the_world_body_drowns_a_person_under_water() {
    let (mut e, mut run, _, c) = duel(7);
    let ca = ActorId::Person(c);
    // Water too light to bear him up; he cannot swim but holds his breath long.
    let water = we_contracts::body::BodyEnv {
        air_c: Some(20.0),
        water_c: Some(28.0),
        depth_m: Some(2.5),
        water_density: Some(950.0),
        ..Default::default()
    };
    run.scene.fight.as_mut().unwrap().env.body = water.clone();
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    b.profile.swim = 0.0;
    b.profile.apnea_trained = 1.0;
    // A breath clock left on the sheet (a choke on the shore) ends with the first moment in water.
    let s = &mut run.scene.actors.get_mut(&ca).unwrap().sheet;
    s.body.breath_held_s = Some(14.0);
    s.body.sank_unconscious = true;
    let (mut under, mut out) = (0, false);
    for i in 0..200 {
        let rows = fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &water);
        for code in [Code::Fainted, Code::Drowned] {
            assert!(!has_row(&rows, code, ca), "moment {i}: {rows:?}");
        }
        under += u32::from(status(&run, ca, FightStatus::Under));
        let s = &run.scene.actors[&ca].sheet.body;
        assert!(
            s.breath_held_s.is_none() && !s.sank_unconscious,
            "moment {i}"
        );
        let v = vit(&e, c);
        if v.loc_cause.is_some() {
            out = true;
            assert_eq!(v.loc_cause, Some(LocCause::Drowning), "moment {i}");
        }
        // Drowned in the fight when, and only when, the body drowned.
        assert_eq!(
            status(&run, ca, FightStatus::Drowned),
            !v.alive,
            "moment {i}"
        );
        if !v.alive {
            assert!(out && under > 1, "under {under}");
            return;
        }
    }
    panic!("the body never drowned: under {under}, out {out}");
}

/// The fight does not tell that a head came up which the world body keeps under.
#[test]
pub(in super::super) fn a_float_does_not_surface_a_body_that_sank_by_itself() {
    let (mut e, mut run, _, c) = duel(7);
    let ca = ActorId::Person(c);
    let water = we_contracts::body::BodyEnv {
        air_c: Some(20.0),
        water_c: Some(28.0),
        depth_m: Some(2.5),
        water_density: Some(950.0),
        ..Default::default()
    };
    run.scene.fight.as_mut().unwrap().env.body = water.clone();
    e.st.people
        .get_mut(c)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .profile
        .swim = 0.0;
    let rec = we_links::MoveRec {
        fight: Some("float".into()),
        ..Default::default()
    };
    let float: we_links::Moves = [(ca, rec)].into();
    let mut sunk = 0;
    for i in 0..200 {
        let b = body_of(&e, c);
        let under = b.water.head == HeadPos::Under;
        sunk += u32::from(under && b.vit.conscious());
        if !b.vit.alive {
            break;
        }
        let rows = fight_moment(&mut e, &mut run, &float, c, &water);
        assert!(
            !(under && has_row(&rows, Code::Surfaced, ca)),
            "moment {i}: {rows:?}"
        );
    }
    assert!(sunk > 0, "he never sank awake");
}

/// The fight has no row for a fighter whom his world body drowns: his side fears that fall in the
/// next moment, and in that one only.
#[test]
pub(in super::super) fn a_comrade_drowned_by_his_world_body_frightens_his_side() {
    use we_links::fight::{FightLink, ScenePorts};
    use we_links::Link;
    let water = we_contracts::body::BodyEnv {
        air_c: Some(20.0),
        water_c: Some(28.0),
        depth_m: Some(2.5),
        water_density: Some(950.0),
        ..Default::default()
    };
    // The moments in which the first person is afraid while the `nth` one drowns. The water is
    // the drowning body's alone, so nobody fears it for itself.
    let afraid = |seed: u64, nth: usize| {
        let mut e = bare(seed, 4, |_| {});
        let p = people(&e);
        let cast = [(p[0], Some(1)), (p[1], Some(1)), (p[2], Some(2))];
        let id = open(&mut e, SceneKind::Fight, &cast);
        let mut run = e.scenes.remove(&id).unwrap();
        run.scene.env = None;
        e.st.people
            .get_mut(p[nth])
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .profile
            .swim = 0.0;
        let (watcher, sinks) = (ActorId::Person(p[0]), ActorId::Person(p[nth]));
        let none = we_links::Moves::new();
        let mut moments = 0;
        let mut told = 0;
        for i in 0..200 {
            let rows = fight_moment(&mut e, &mut run, &none, p[nth], &water);
            for code in [Code::Fainted, Code::Died, Code::Drowned] {
                assert!(!has_row(&rows, code, sinks), "moment {i}: {rows:?}");
            }
            let fears = [Code::Panic, Code::Shaken];
            moments += usize::from(fears.into_iter().any(|k| has_row(&rows, k, watcher)));
            if told > 0 {
                assert!(
                    ScenePorts::of(&run.scene).fell.is_empty(),
                    "a fall counts once"
                );
                return moments;
            }
            FightLink.before_inputs(&mut run.scene).unwrap();
            if !vit(&e, p[nth]).alive {
                assert_eq!(ScenePorts::of(&run.scene).fell, BTreeSet::from([sinks]));
                told += 1;
            }
        }
        panic!("the body never drowned (seed {seed})");
    };
    assert!((0..20).map(|seed| afraid(seed, 1)).sum::<usize>() > 0);
    assert_eq!(
        (0..4).map(|seed| afraid(seed, 2)).sum::<usize>(),
        0,
        "a foe"
    );
}

/// A duel in deep, calm, warm water; the second fighter swims well and holds his breath long.
pub(in super::super) fn deep_water_duel() -> (
    Engine<MemStore>,
    SceneRun,
    PersonId,
    we_contracts::body::BodyEnv,
) {
    let (mut e, mut run, _, c) = duel(7);
    let water = we_contracts::body::BodyEnv {
        air_c: Some(20.0),
        water_c: Some(28.0),
        depth_m: Some(2.5),
        ..Default::default()
    };
    run.scene.fight.as_mut().unwrap().env.body = water.clone();
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    b.profile.swim = 100.0;
    b.profile.apnea_trained = 1.0;
    (e, run, c, water)
}

pub(in super::super) fn body_of(e: &Engine<MemStore>, p: PersonId) -> &Body {
    e.st.people.get(p).unwrap().body.as_ref().unwrap()
}

#[test]
pub(in super::super) fn a_dive_takes_the_world_body_under_until_he_floats_up() {
    let (mut e, mut run, c, water) = deep_water_duel();
    let ca = ActorId::Person(c);
    let go = |key: &str| -> we_links::Moves {
        let rec = we_links::MoveRec {
            fight: Some(key.into()),
            ..Default::default()
        };
        [(ca, rec)].into()
    };
    let rows = fight_moment(&mut e, &mut run, &go("dive"), c, &water);
    assert!(has_row(&rows, Code::Dived, ca), "{rows:?}");
    let held = body_of(&e, c).water.held_s;
    assert_eq!(body_of(&e, c).water.head, HeadPos::Under);
    assert!(held > 0.0, "the body holds its breath");
    assert!(status(&run, ca, FightStatus::Under), "the sync keeps it");
    // He stays down, on the same breath, until he moves up.
    fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &water);
    assert!(body_of(&e, c).water.held_s > held);
    assert!(status(&run, ca, FightStatus::Under));
    let rows = fight_moment(&mut e, &mut run, &go("float"), c, &water);
    // The fight lets him float and says nothing of his head: that is the body's (it came up).
    assert!(has_row(&rows, Code::Afloat, ca), "{rows:?}");
    assert!(!has_row(&rows, Code::Surfaced, ca), "{rows:?}");
    assert_eq!(body_of(&e, c).water.head, HeadPos::Above);
    assert_eq!(body_of(&e, c).water.held_s, 0.0);
    assert!(!status(&run, ca, FightStatus::Under));
}

#[test]
pub(in super::super) fn a_swimmer_shoved_under_comes_up_when_his_breath_runs_out() {
    let (mut e, mut run, c, water) = deep_water_duel();
    let ca = ActorId::Person(c);
    // What the landing of a shove into deep water does.
    let f = run.scene.fight.as_mut().unwrap();
    f.status.entry(ca).or_default().insert(FightStatus::Under);
    let none = we_links::Moves::new();
    let mut under = 0;
    for i in 0..20 {
        fight_moment(&mut e, &mut run, &none, c, &water);
        let b = body_of(&e, c);
        assert!(b.vit.conscious() && !b.water.aspirated, "moment {i}");
        let down = b.water.head == HeadPos::Under;
        assert_eq!(status(&run, ca, FightStatus::Under), down, "moment {i}");
        assert!(!down || under == i, "once up he stays up, moment {i}");
        under += i32::from(down);
    }
    assert!(under > 0 && under < 20, "under for {under} moments");
    // A body that sank by itself is not held down as a diver.
    let f = run.scene.fight.as_mut().unwrap();
    f.status.entry(ca).or_default().insert(FightStatus::Under);
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    assert!(put_under(&run.scene, ca, b, None));
    // A shove that lands in the moment of his float still puts him under; the next float ends it.
    assert!(put_under(&run.scene, ca, b, Some("float")));
    b.water.head = HeadPos::Under;
    assert!(!put_under(&run.scene, ca, b, None));
    b.water.diving = true;
    assert!(put_under(&run.scene, ca, b, None));
    assert!(!put_under(&run.scene, ca, b, Some("float")));
}

#[test]
pub(in super::super) fn a_choked_out_body_comes_to_by_itself_after_the_fight() {
    let (mut e, mut run, h, c) = duel(7);
    let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
    choke_out(&mut e, &mut run, h, c);
    for _ in 0..3 {
        fight_moment(&mut e, &mut run, &choke_moves(ha, ca), c, &land());
    }
    // No fight any more, so no `woke` row: the body repays its oxygen debt.
    run.scene.fight = None;
    step_body(&mut e, &run, c, &land(), 6.0, None);
    assert!(!vit(&e, c).conscious());
    step_body(&mut e, &run, c, &land(), 120.0, None);
    assert!(vit(&e, c).conscious());
}

#[test]
pub(in super::super) fn a_body_held_up_in_deep_water_is_neither_sunk_nor_drowned_by_the_fight() {
    let (mut e, mut run, h, c) = duel(7);
    let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
    let water = we_contracts::body::BodyEnv {
        air_c: Some(20.0),
        water_c: Some(28.0),
        depth_m: Some(2.5),
        ..Default::default()
    };
    run.scene.fight.as_mut().unwrap().env.body = water.clone();
    // He is in the water, awake, before anyone holds him: only a body in water can be held.
    step_body(&mut e, &run, c, &water, 1.0, None);
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    assert!(b.water.in_water && b.vit.conscious() && !b.water.aspirated);
    // Out for a cause that does not pass by itself here (no oxygen debt to repay).
    b.vit.loc_cause = Some(LocCause::Asphyxia);
    let at = run.next_time();
    e.sync_fight_sheets(&mut run, at);
    // More than the 180 s after which the fight's own breath clock drowns a fighter.
    for i in 0..35 {
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        b.hold_in_water(Some(ha));
        let rows = fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &water);
        let b = e.st.people.get(c).unwrap().body.as_ref().unwrap();
        assert!(b.water.in_water && b.water.head == HeadPos::Above);
        assert!(b.vit.alive && !b.vit.conscious());
        for code in [Code::Under, Code::Aspirated, Code::Drowned] {
            assert!(!has_row(&rows, code, ca), "moment {i}: {rows:?}");
        }
        assert!(!status(&run, ca, FightStatus::Under), "moment {i}");
        assert!(!status(&run, ca, FightStatus::Drowned), "moment {i}");
        assert!(run.scene.actors[&ca].alive, "moment {i}");
    }
}
