//! Tests of aid to the wounded, morale, water from the body environment, noticing a rear blow, reaction order, and single move rules.

use super::*;

#[test]
pub(super) fn breach_needs_an_enemy_line() {
    let mut st = state(&[(1, 0.0, -3.0, 1), (2, -5.0, 0.0, 2), (3, 0.4, 0.0, 1)]);
    let z = place(&mut st, 1, 0.0, 0.0, 0.2, FightPlaceKind::Gap);
    st.arena.places.get_mut(&z).unwrap().beyond = Some(Xy::new(0.0, 0.4));
    let ports = StubPorts::default();
    let c = ctx();
    let br = mv(
        p(1),
        MoveKind::Breach,
        Some(TargetRef::Zone(z)),
        TargetKind::Place,
    );
    let r = run(&st, vec![br.clone()], &ports, &c);
    let e = r
        .events
        .iter()
        .find(|e| e.code.as_str() == "breach_blocked")
        .expect("blocked");
    assert_eq!(e.data.get()["why"], serde_json::json!("not_enemy_line"));
    // a line segment: members are the enemies along it, not every enemy near the end point
    let mut st2 = state(&[(1, 0.0, -3.0, 1), (2, -1.0, 0.0, 2), (4, 0.3, 0.6, 2)]);
    let z = place(&mut st2, 1, 0.0, 0.0, 0.2, FightPlaceKind::Gap);
    let pl = st2.arena.places.get_mut(&z).unwrap();
    pl.beyond = Some(Xy::new(0.0, 0.4));
    pl.line = Some((Xy::new(-2.0, 0.0), Xy::new(-0.5, 0.0)));
    let r = run(
        &st2,
        vec![mv(
            p(1),
            MoveKind::Breach,
            Some(TargetRef::Zone(z)),
            TargetKind::Place,
        )],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::Breach, Some(p(1))), 1);
    assert!(
        r.state.rear[&p(1)].of.is_empty() || !r.state.rear[&p(1)].of.contains(&p(4)),
        "p4 is not on the line"
    );
    // FightPlace.line_side: the line belongs to a side; enemies of another side are no line members
    let mut st3 = st2.clone();
    st3.sides.insert(p(5), SideId(3));
    st3.arena.places.get_mut(&z).unwrap().line_side = Some(SideId(3));
    let r = run(
        &st3,
        vec![mv(
            p(1),
            MoveKind::Breach,
            Some(TargetRef::Zone(z)),
            TargetKind::Place,
        )],
        &ports,
        &c,
    );
    let e = r
        .events
        .iter()
        .find(|e| e.code.as_str() == "breach_blocked")
        .expect("blocked: side 3 holds no line here");
    assert_eq!(e.data.get()["why"], serde_json::json!("not_enemy_line"));
    st3.arena.places.get_mut(&z).unwrap().line_side = Some(SideId(2));
    let r = run(
        &st3,
        vec![mv(
            p(1),
            MoveKind::Breach,
            Some(TargetRef::Zone(z)),
            TargetKind::Place,
        )],
        &ports,
        &c,
    );
    assert_eq!(
        has(&r, Code::Breach, Some(p(1))),
        1,
        "side 2 holds the line"
    );
}

#[test]
pub(super) fn shove_down_target_is_automatic_and_stored_as_forced() {
    let mut st = state(&[(1, -0.5, 0.0, 1), (9, 0.0, 0.0, 2)]);
    st.bodies.get_mut(&p(9)).unwrap().conditions.insert(
        ck(cond::PRONE),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let mut ports = StubPorts {
        fixed_roll: Some(1),
        ..StubPorts::default()
    };
    ports.grip_kg.insert(p(1), 30.0);
    let c = ctx();
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Shove, at(p(9)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::PushHeld, None), 0, "a prone body cannot hold");
    assert_eq!(has(&r, Code::Pushed, Some(p(9))), 1);
    let f = r
        .state
        .forced
        .get(&p(9))
        .expect("pushed is a stored forced move");
    assert_eq!(f.verb.as_str(), "pushed");
    assert_eq!(f.cause, ForcedCause::Pushed);
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, Effect::Forced { who, cause: ForcedCause::Pushed } if *who == p(9))));
    // the next forced phase recomputes and clears it
    let r2 = run(&r.state, vec![], &ports, &c);
    assert!(!r2.state.forced.contains_key(&p(9)));
}

#[test]
pub(super) fn reusable_aid_item_stays() {
    let mut st = state(&[(1, 2.0, 0.5, 1), (3, 2.0, 0.0, 1), (9, 40.0, 0.0, 2)]);
    st.items.insert(
        ItemId(1),
        FightItem {
            kind: FightItemKind::Tourniquet,
            weapon: None,
            mass_kg: 0.1,
            width_m: None,
            pos: None,
            wet_mass_kg: None,
            consumed: false,
            sharp: false,
            edge: 1.0,
        },
    );
    st.gear.get_mut(&p(1)).unwrap().carried.push(ItemId(1));
    cut_arm(&mut st, p(3));
    let ports = StubPorts::default();
    let c = ctx();
    let r = run(
        &st,
        vec![mv(
            p(1),
            MoveKind::Tourniquet,
            at(p(3)),
            TargetKind::AllyDown,
        )],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::Aided, Some(p(1))), 1);
    assert!(r.state.items.contains_key(&ItemId(1)));
    let c2 = ctx();
    st.items.get_mut(&ItemId(1)).unwrap().consumed = true;
    let r = run(
        &st,
        vec![mv(
            p(1),
            MoveKind::Tourniquet,
            at(p(3)),
            TargetKind::AllyDown,
        )],
        &ports,
        &c2,
    );
    assert!(!r.state.items.contains_key(&ItemId(1)));
}

/// A helper (1) beside a downed ally (3) with the given bleeding wounds; the items are in the helper's gear.
pub(super) fn beside_a_downed_ally(
    items: &[FightItemKind],
    wounds: &[(u64, BodyPart, WoundKind, f64)],
) -> FightState {
    use we_contracts::body::Wound;
    let mut st = state(&[(1, 0.0, 0.5, 1), (3, 0.0, 0.0, 1), (9, 40.0, 0.0, 2)]);
    for (n, kind) in (1u64..).zip(items) {
        st.items.insert(
            ItemId(n),
            FightItem {
                kind: *kind,
                weapon: None,
                mass_kg: 0.1,
                width_m: None,
                pos: None,
                wet_mass_kg: None,
                consumed: true,
                sharp: false,
                edge: 1.0,
            },
        );
        st.gear.get_mut(&p(1)).unwrap().carried.push(ItemId(n));
    }
    let patient = st.bodies.get_mut(&p(3)).unwrap();
    patient.conditions.insert(
        ck(cond::PRONE),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    patient.wounds = wounds
        .iter()
        .map(|(id, part, kind, bleed_ml_min)| Wound {
            bleed_ml_min: *bleed_ml_min,
            ..Wound::new(
                we_contracts::keys::WoundId(*id),
                Some(*part),
                *kind,
                2,
                we_core::time::Instant::at_minute(0),
            )
        })
        .collect();
    st
}

/// The effects of a tourniquet name the wounds of the tied limb, so the world ties no other limb.
#[test]
pub(super) fn a_tourniquet_reports_only_the_wounds_of_the_tied_limb() {
    let ports = KernelPorts::new();
    let c = ctx();
    let aided = |wounds: &[(u64, BodyPart, WoundKind, f64)]| -> (Vec<(we_core::id::ActorId, u64, AidKind)>, String) {
        let mut cur = beside_a_downed_ally(&[FightItemKind::Tourniquet], wounds);
        // Keep uninvolved enemies far away so the helper's hands and patient survive the aid seconds.
        for (k, xy) in cur.arena.pos.iter_mut() {
            if *k != p(1) && *k != p(3) {
                *xy = we_core::geo::Xy::new(100.0, 100.0);
            }
        }
        let first: std::collections::BTreeMap<_, _> = [mv(p(1), MoveKind::Tourniquet, at(p(3)), TargetKind::AllyDown)].into_iter().collect();
        for m in 0..15 {
            // This test checks which wounds a tourniquet reports, not morale: keep helper and patient in place.
            cur.forced.clear();
            for a in [p(1), p(3)] {
                cur.status.remove(&a);
                if let Some(s) = cur.bodies.get_mut(&a) {
                    s.conditions.remove(&ck(cond::FAINTED));
                }
            }
            cur.arena.pos.insert(p(1), Xy::new(0.0, 0.5));
            cur.arena.pos.insert(p(3), Xy::new(0.0, 0.0));
            let mv_in: std::collections::BTreeMap<_, _> = if m == 0 { first.clone() } else { std::collections::BTreeMap::new() };
            let r = resolve_moment(&cur, &mv_in, &c, &ports).expect("resolves");
            let aids: Vec<_> = r.effects.iter().filter_map(|e| if let Effect::Aid { who, wound, kind, .. } = e { Some((*who, wound.0, *kind)) } else { None }).collect();
            cur = r.state;
            if !aids.is_empty() {
                return (aids, String::new());
            }
        }
        (Vec::new(), String::new())
    };
    let chest = (3, BodyPart::Chest, WoundKind::Cut, 5.0);
    let bruise = (4, BodyPart::RightLeg, WoundKind::Blunt, 0.0);
    let got = aided(&[
        (1, BodyPart::RightArm, WoundKind::Cut, 8.0),
        (2, BodyPart::LeftArm, WoundKind::Cut, 20.0),
        chest,
        bruise,
    ]);
    assert_eq!(got.0, [(p(3), 2, AidKind::Tourniquet)], "diag: {}", got.1);
    assert!(aided(&[chest, bruise]).0.is_empty(), "no limb to tie");
}

#[test]
pub(super) fn a_helper_ties_only_a_limb_that_bleeds() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let chosen = |wounds: &[(u64, BodyPart, WoundKind, f64)]| {
        let st = beside_a_downed_ally(&[FightItemKind::Tourniquet, FightItemKind::Bandage], wounds);
        let m = DefaultController.choose(&cxx, &st, p(1)).expect("a move");
        assert_eq!(m.target, at(p(3)));
        m.key.as_str().to_string()
    };
    let chest = (1, BodyPart::Chest, WoundKind::Cut, 30.0);
    assert_eq!(chosen(&[chest]), "bandage");
    assert_eq!(
        chosen(&[chest, (2, BodyPart::LeftArm, WoundKind::Cut, 8.0)]),
        "tourniquet"
    );
}

/// The default helper chooses an aid only when it has a wound to treat.
#[test]
pub(super) fn the_default_helper_chooses_no_aid_without_a_wound_to_treat() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 1), (3, 10.0, 0.0, 2)]);
    st.bodies.get_mut(&p(2)).unwrap().conditions.insert(
        ck(cond::FAINTED),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    cut_arm(&mut st, p(2));
    for (n, kind) in [(1, FightItemKind::Bandage), (2, FightItemKind::Tourniquet)] {
        st.items.insert(
            ItemId(n),
            FightItem {
                kind,
                weapon: None,
                mass_kg: 0.1,
                width_m: None,
                pos: None,
                wet_mass_kg: None,
                consumed: true,
                sharp: false,
                edge: 1.0,
            },
        );
        st.gear.get_mut(&p(1)).unwrap().carried.push(ItemId(n));
    }
    let choice = |st: &FightState| DefaultController.choose(&cxx, st, p(1)).unwrap().key;
    assert_eq!(choice(&st).as_str(), "tourniquet");
    // a chest wound takes no tourniquet
    let mut chest = st.clone();
    chest.bodies.get_mut(&p(2)).unwrap().wounds[0].part = Some(BodyPart::Chest);
    assert_eq!(choice(&chest).as_str(), "bandage");
    // a limb under a tourniquet keeps its rate on the sheet, but needs no more aid
    let mut tied = st.clone();
    tied.bodies.get_mut(&p(2)).unwrap().wounds[0].tourniquet_s = Some(0.0);
    assert_eq!(choice(&tied).as_str(), "drag");
}

/// Person 1 holds a bandage beside person 3, who bleeds 40 ml/min from one wound; person 9 is a far enemy.
pub(super) fn aid_state() -> FightState {
    let mut st = state(&[(1, 2.0, 0.5, 1), (3, 2.0, 0.0, 1), (9, 40.0, 0.0, 2)]);
    st.items.insert(
        ItemId(1),
        FightItem {
            kind: FightItemKind::Bandage,
            weapon: None,
            mass_kg: 0.1,
            width_m: None,
            pos: None,
            wet_mass_kg: None,
            consumed: true,
            sharp: false,
            edge: 1.0,
        },
    );
    st.gear.get_mut(&p(1)).unwrap().carried.push(ItemId(1));
    cut_arm(&mut st, p(3));
    st
}

/// The Aid effects of a moment: who, which wound, the degree.
pub(super) fn aids(effects: &[Effect]) -> Vec<(ActorId, WoundId, Degree)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Aid {
                who, wound, degree, ..
            } => Some((*who, *wound, *degree)),
            _ => None,
        })
        .collect()
}

/// REQ-BODY-10: the world's body gets the degree the port rolled, and the fight's sheet follows the port on
/// a failed aid too, so that both have the same bleeding.
#[test]
pub(super) fn the_degree_of_an_aid_reaches_the_effect_and_the_sheet() {
    let st = aid_state();
    let c = ctx();
    let bandage = |ports: &StubPorts| {
        run(
            &st,
            vec![mv(p(1), MoveKind::Bandage, at(p(3)), TargetKind::AllyUp)],
            ports,
            &c,
        )
    };
    let bleed = |r: &MomentResult| r.state.bodies[&p(3)].wounds[0].bleed_ml_min;
    for (done, degree, code) in [
        (true, Degree::Great, Code::Aided),
        (false, Degree::Failure, Code::AidFailed),
    ] {
        let r = bandage(&StubPorts {
            aid_check: Some((done, Some(degree))),
            ..StubPorts::default()
        });
        assert_eq!(has(&r, code, Some(p(1))), 1, "{degree:?}");
        assert_eq!(aids(&r.effects), vec![(p(3), WoundId(1), degree)]);
        assert_eq!(bleed(&r), 20.0, "{degree:?}");
        assert!(
            !r.state.items.contains_key(&ItemId(1)),
            "{degree:?}: the bandage is on the wound"
        );
    }
    // an aid done without a check is a success
    let r = bandage(&StubPorts::default());
    assert_eq!(aids(&r.effects), vec![(p(3), WoundId(1), Degree::Success)]);
    assert_eq!(bleed(&r), 0.0);
    // a failed aid that changed a wound and gives no degree is a gap, not a guess
    let r = bandage(&StubPorts {
        aid_check: Some((false, None)),
        ..StubPorts::default()
    });
    assert_eq!(has(&r, Code::Gap, Some(p(1))), 1);
    assert!(aids(&r.effects).is_empty());
    assert_eq!(bleed(&r), 40.0);
    assert!(
        r.state.items.contains_key(&ItemId(1)),
        "nothing was done with it"
    );
}

/// A death by the body port or a shock shows only in the status, which the aid port does not get.
#[test]
pub(super) fn the_dead_get_no_aid() {
    let mut st = aid_state();
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let (ev, eff) = crate::rescue::aid(&cxx, &st, p(1), p(3), AidKind::Bandage);
    assert_eq!((ev[0].code(), eff.len()), (Some(Code::Aided), 1));
    st.status.entry(p(3)).or_default().insert(FightStatus::Dead);
    let (ev, eff) = crate::rescue::aid(&cxx, &st, p(1), p(3), AidKind::Bandage);
    assert_eq!(ev[0].code(), Some(Code::AidFailed));
    assert!(eff.is_empty());
}

#[test]
pub(super) fn the_kernel_aid_gives_the_degree_it_rolled() {
    let k = KernelPorts::new();
    let st = aid_state();
    let mut seen = BTreeSet::new();
    for i in 0..40u64 {
        let r = k
            .aid(
                &st.bodies[&p(1)],
                &st.bodies[&p(3)],
                AidKind::Bandage,
                Stream::root(WorldSeed(i)),
            )
            .value()
            .unwrap();
        let degree = r.degree.expect("the kernel rolls a check");
        assert_eq!(degree.is_success(), r.done);
        seen.insert(degree);
    }
    assert!(seen.len() > 1, "{seen:?}");
}

/// A drop hurts by its energy m g h: the severity steps are heights at standard gravity.
#[test]
pub(super) fn a_drop_hurts_by_the_gravity_of_the_place() {
    let (k, st) = (KernelPorts::new(), aid_state());
    let sev = |h: f64, g: f64| {
        k.fall_wound(
            &st.bodies[&p(1)],
            h,
            g,
            Surface::Dry,
            Stream::root(WorldSeed(1)),
        )
        .value()
        .unwrap()
        .map(|w| w.severity)
    };
    let g0 = we_core::units::G0;
    assert_eq!((sev(2.0, g0), sev(4.0, g0)), (Some(1), Some(2)));
    assert_eq!(
        (sev(2.0, 2.0 * g0), sev(2.0, 1.62)),
        (Some(2), None),
        "as 4 m, and as 0.33 m, at standard gravity"
    );
}

/// REQ-FIGHT-2: the species card answers the `species can run` and `can swim` needs of the catalogue (s10 5.2).
#[test]
pub(super) fn the_species_card_refuses_moves_the_body_cannot_do() {
    use crate::options::{gate, GateReason};
    let k = KernelPorts::new();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    st.env.body.depth_m = Some(1.5);
    let c = ctx();
    let cxx = Cx {
        p: &k,
        ctx: &c,
        m: 0,
    };
    let moves = [
        MoveKind::Flee,
        MoveKind::Float,
        MoveKind::Dive,
        MoveKind::Hold,
    ];
    for (card, allowed) in [
        (None, [true, true, true, true]),
        (
            Some(SpeciesCard {
                run: true,
                swim: true,
            }),
            [true, true, true, true],
        ),
        (
            Some(SpeciesCard {
                run: false,
                swim: true,
            }),
            [false, true, true, true],
        ),
        (
            Some(SpeciesCard {
                run: true,
                swim: false,
            }),
            [true, false, false, true],
        ),
    ] {
        let info = st.info.get_mut(&p(1)).unwrap();
        info.species = Some(SpeciesId(9));
        info.species_card = card;
        for (m, ok) in moves.iter().zip(allowed) {
            assert_eq!(
                gate(&cxx, &st, p(1), *m),
                if ok { Ok(()) } else { Err(GateReason::Species) },
                "{card:?} {m:?}"
            );
        }
    }
    let info = &st.info[&p(1)];
    let (can, why) = k.species_can(info, &MoveKind::Float.move_key(), 30.0);
    assert!(!can);
    assert_eq!(
        why.map(|w| w.as_str().to_string()).as_deref(),
        Some("species.cannot_swim")
    );
}

#[test]
pub(super) fn reaction_order_uses_the_healthy_baseline() {
    let ports = KernelPorts::new();
    let c = ctx();
    let st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    let cxx = Cx {
        p: &ports,
        ctx: &c,
        m: 0,
    };
    // a healthy body of any age reacts at the base time against its own baseline
    let mut old = st.clone();
    old.bodies.get_mut(&p(2)).unwrap().age_years = 70.0;
    let r = crate::predicates::reaction_ms(&cxx, &old, p(2));
    assert!((r - c.params.base_reaction_ms).abs() < 1e-6, "{r}");
    // blood loss slows it
    let mut hurt = st.clone();
    hurt.bodies.get_mut(&p(1)).unwrap().blood_lost_l = 2.0;
    assert!(
        crate::predicates::reaction_ms(&cxx, &hurt, p(1))
            >= crate::predicates::reaction_ms(&cxx, &hurt, p(2))
    );
}

#[test]
pub(super) fn retreat_walks_its_budget_straight_away_from_the_enemy() {
    // goldens:G4: a scene retreat was seen moving 0 m. The resolver itself moves the full walk
    // budget (s10 5.8: L = move_speed * step_s, straight away from the enemy); the 0 m came from the
    // scene clamping a fighter seated in an arena corner back onto the arena (w2 3.11 resolve).
    let st = state(&[(1, 1.0, 1.0, 1), (2, 4.0, 5.0, 2)]);
    let mut ports = StubPorts::default();
    ports.move_speed = Some(1.2);
    let c = ctx();
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Retreat, at(p(2)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    let e = r
        .events
        .iter()
        .find(|e| e.code.as_str() == "retreat")
        .expect("a retreat event");
    let to = r.state.arena.pos[&p(1)];
    let moved = Xy::new(1.0, 1.0).dist(to);
    assert!(
        (moved - 3.6).abs() < 1e-9,
        "moved {moved} m, not 1.2 m/s * 3 s"
    );
    assert!(
        (e.data.get()["moved_m"].as_f64().unwrap() - moved).abs() < 1e-9,
        "the event tells the real distance"
    );
    // straight away: the enemy, the start and the end point are on one line, the end farther off
    assert!(
        (to.x - (1.0 - 0.6 * 3.6)).abs() < 1e-9 && (to.y - (1.0 - 0.8 * 3.6)).abs() < 1e-9,
        "{to:?}"
    );
    assert_eq!(r.state.arena.pos[&p(2)], Xy::new(4.0, 5.0));
}

#[test]
pub(super) fn a_loud_rear_blow_is_noticed_and_a_silent_one_is_not() {
    // s10 5.5 step 4 (SPEC5-03): a rear attacker is an occluded signal, not "always unaware".
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let silent = crate::strike::strike(&cxx, &st, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(silent[0].code(), Some(Code::Hit));
    assert_eq!(
        silent[0].event.data.get()["aware"],
        serde_json::json!(false),
        "no blow sound: unseen and unheard"
    );
    let mut loud = st.clone();
    loud.env.blow_db = Some(80.0);
    let out = crate::strike::strike(&cxx, &loud, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(
        out.last().unwrap().code(),
        Some(Code::Dodged),
        "heard from behind: a dodge"
    );
    // a loud background masks the same blow
    loud.env.ambient_db = Some(90.0);
    let out = crate::strike::strike(&cxx, &loud, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(out[0].event.data.get()["aware"], serde_json::json!(false));

    // the kernel port: the same occluded signal, silent vs loud
    let k = KernelPorts::new();
    let obs = sheet(p(2));
    let env = st.env.clone();
    let quiet = FightSignal {
        distance_m: 0.5,
        size_m: 1.75,
        occluded: true,
        source_db: None,
        ambient_db: None,
    };
    assert!(
        !k.passive_attention(&obs, &quiet, &env)
            .value()
            .unwrap()
            .possible
    );
    let blow = FightSignal {
        source_db: Some(80.0),
        ..quiet.clone()
    };
    assert!(
        k.passive_attention(&obs, &blow, &env)
            .value()
            .unwrap()
            .possible
    );
    // the background masks it there too: the blow is 86 dB at 0.5 m and is heard down to 6 dB under the noise
    let in_noise = |db: f64| {
        k.passive_attention(
            &obs,
            &FightSignal {
                ambient_db: Some(db),
                ..blow.clone()
            },
            &env,
        )
        .value()
        .unwrap()
        .possible
    };
    assert!(in_noise(90.0), "4 dB under the noise: still heard");
    assert!(!in_noise(100.0), "14 dB under the noise: masked");
    let seen = FightSignal {
        occluded: false,
        ..quiet.clone()
    };
    assert!(
        k.passive_attention(&obs, &seen, &env)
            .value()
            .unwrap()
            .possible
    );
    // the size is the other's height: at 200 m a 5 cm shape is below the eye's resolution, a person is not
    let far_small = FightSignal {
        distance_m: 200.0,
        size_m: 0.05,
        occluded: false,
        source_db: None,
        ambient_db: None,
    };
    let far_tall = FightSignal {
        size_m: 1.75,
        ..far_small.clone()
    };
    assert!(
        !k.passive_attention(&obs, &far_small, &env)
            .value()
            .unwrap()
            .possible
    );
    assert!(
        k.passive_attention(&obs, &far_tall, &env)
            .value()
            .unwrap()
            .possible
    );
    // the resolver hands the fight's own background to the kernel port
    let cxk = Cx {
        p: &k,
        ctx: &c,
        m: 0,
    };
    let hears = |st: &FightState| {
        crate::strike::noticed(&cxk, st, p(2), p(1), true, Some(80.0))
            .value()
            .unwrap()
    };
    assert!(hears(&st));
    loud.env.ambient_db = Some(100.0);
    assert!(!hears(&loud), "masked by the fight's background");
    // the resolver fills that size in from the other's sheet, not from the observer's or a fixed one
    let mut far = state(&[(1, 0.0, 0.0, 1), (2, 200.0, 0.0, 2)]);
    let sees = |st: &FightState, a: ActorId, b: ActorId| {
        crate::strike::noticed(&cxk, st, a, b, false, None)
            .value()
            .unwrap()
    };
    assert!(sees(&far, p(2), p(1)));
    far.bodies.get_mut(&p(1)).unwrap().height_m = 0.05;
    assert!(!sees(&far, p(2), p(1)), "too small to see at 200 m");
}

#[test]
pub(super) fn kernel_morale_reads_the_moments_events_and_its_stream() {
    // requests/we-fight.md item 6: the port gets the moment's events and a stream.
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 1), (3, 1.0, 0.0, 2)]);
    st.moment = 3;
    let k = KernelPorts::new();
    let died = FightEvent {
        code: we_contracts::actions::CodeKey::new("died").unwrap(),
        actor: Some(p(2)),
        target: None,
        forced: true,
        part: None,
        sound: None,
        moment: 3,
        data: we_contracts::simple::SimpleValue::NULL,
    };
    let (mut calm, mut afraid) = (0, 0);
    for i in 0..200u64 {
        let rng = Stream::root(WorldSeed(i));
        // one on one, nobody hurt: no fear at all
        assert_eq!(
            k.morale(&st, p(1), &[], rng).value().unwrap().effect,
            FearState::Steady
        );
        match k
            .morale(&st, p(1), std::slice::from_ref(&died), rng)
            .value()
            .unwrap()
            .effect
        {
            FearState::Steady => calm += 1,
            _ => afraid += 1,
        }
    }
    assert!(
        afraid > 0 && calm > 0,
        "an ally dying this moment frightens some draws: {afraid} / {calm}"
    );
    // deterministic in the stream
    let rng = Stream::root(WorldSeed(5));
    assert_eq!(
        k.morale(&st, p(1), std::slice::from_ref(&died), rng),
        k.morale(&st, p(1), std::slice::from_ref(&died), rng)
    );
}

#[test]
pub(super) fn fainted_body_in_water_sinks_under_and_surfaces_out_of_it() {
    // requests/we-fight.md item 5: the body port sees statuses and posture and reports Under / Surfaced.
    // 0.8 m covers the face of a lying body only, so the sinking depends on the posture the resolver gives.
    let ports = KernelPorts::new().with_water(crate::kernel::WaterZone {
        center: Xy::new(10.0, 0.0),
        r_m: 3.0,
        depth_m: 0.8,
        flow_m_s: Xy::new(0.0, 0.0),
        undirected_ms: None,
    });
    let mut st = state(&[(1, 10.0, 0.0, 1), (2, -20.0, 0.0, 2)]);
    st.env.body.water_c = Some(20.0);
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Fainted);
    st.bodies.get_mut(&p(1)).unwrap().conditions.insert(
        ck(cond::PRONE),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let c = ctx();
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert!(
        r.state.has_status(p(1), FightStatus::Under),
        "{:?}",
        r.events
    );
    assert!(r
        .events
        .iter()
        .any(|e| e.code.as_str() == "under" && e.actor == Some(p(1))));
    assert!(r
        .events
        .iter()
        .any(|e| e.code.as_str() == "aspirated" && e.actor == Some(p(1))));
    // pulled onto land, it surfaces through the body port
    let mut st = r.state;
    st.arena.pos.insert(p(1), Xy::new(0.0, 0.0));
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert!(
        r.events
            .iter()
            .any(|e| e.code.as_str() == "surfaced" && e.actor == Some(p(1))),
        "{:?}",
        r.events
    );
    assert!(!r.state.has_status(p(1), FightStatus::Under));
    assert!(
        r.state.bodies[&p(1)].body.breath_held_s.is_none()
            && r.state.bodies[&p(1)].body.immersed_s.is_none()
    );
}

#[test]
pub(super) fn kernel_morale_counts_the_dead_of_earlier_moments() {
    // A death by cold, heat or choking, a drowning and a faint of an earlier moment are only a status:
    // no event of this moment, no sheet condition and no wound shows them.
    let k = KernelPorts::new();
    let afraid = |st: &FightState| {
        (0..200u64)
            .filter(|i| {
                k.morale(st, p(1), &[], Stream::root(WorldSeed(*i)))
                    .value()
                    .unwrap()
                    .effect
                    != FearState::Steady
            })
            .count()
    };
    for gone in [
        FightStatus::Dead,
        FightStatus::Drowned,
        FightStatus::Fainted,
    ] {
        // two against one, nobody down: no fear; the ally down: fear on some draws, not on all
        let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 1), (3, 1.0, 0.0, 2)]);
        assert_eq!(afraid(&st), 0);
        st.status.entry(p(2)).or_default().insert(gone);
        let n = afraid(&st);
        assert!(
            n > 0 && n < 200,
            "an ally {gone:?} frightens some draws: {n}"
        );
        // one against two: outnumbered; with one foe down it is one against one again
        let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2), (3, 1.0, 0.0, 2)]);
        assert!(afraid(&st) > 0, "outnumbered");
        st.status.entry(p(2)).or_default().insert(gone);
        assert_eq!(afraid(&st), 0, "a foe {gone:?} does not outnumber anyone");
    }
}

#[test]
pub(super) fn forced_move_reads_the_fainted_and_dead_statuses() {
    let c = ctx();
    // a faint carried by the status alone: the legs give way
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    let ports = StubPorts::default();
    assert_eq!(
        crate::forced::forced_for(&cx(&ports, &c, 0), &st, p(1), None)
            .value()
            .unwrap(),
        None
    );
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Fainted);
    let f = crate::forced::forced_for(&cx(&ports, &c, 0), &st, p(1), None)
        .value()
        .unwrap()
        .expect("a forced move");
    assert_eq!(
        (crate::forced::verb_of(&f), f.cause),
        (Some(ForcedVerb::Collapse), ForcedCause::Shock)
    );

    // a current sweeps a body that cannot act, but a dead one (by status alone) has no forced move
    let river = StubPorts {
        water_x_min: Some(-1.0),
        flow: Xy::new(1.0, 0.0),
        swim_speed: 0.5,
        ..StubPorts::default()
    };
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    let f = crate::forced::forced_for(&cx(&river, &c, 0), &st, p(1), None)
        .value()
        .unwrap()
        .expect("swept");
    assert_eq!(f.cause, ForcedCause::Swept);
    st.status.entry(p(1)).or_default().insert(FightStatus::Dead);
    assert_eq!(
        crate::forced::forced_for(&cx(&river, &c, 0), &st, p(1), None)
            .value()
            .unwrap(),
        None
    );
}

#[test]
pub(super) fn water_of_the_body_env_alone_counts_for_a_shove_a_drag_and_the_current() {
    let ports = KernelPorts::new();
    let c = ctx();
    let cxk = Cx {
        p: &ports,
        ctx: &c,
        m: 0,
    };
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 1)]);
    place(&mut st, 1, 0.0, 0.0, 1.0, FightPlaceKind::Water);
    let ground = place(&mut st, 2, 8.0, 0.0, 1.0, FightPlaceKind::Ground);
    st.status
        .entry(p(2))
        .or_default()
        .insert(FightStatus::Under);
    let under = |st: &FightState| {
        crate::shove::landing(&cxk, st, p(1), Xy::new(0.0, 0.0))
            .iter()
            .any(|e| e.code() == Some(Code::Under))
    };
    assert!(!under(&st), "no water anywhere");
    st.env.body.depth_m = Some(2.5);
    assert!(under(&st), "shoved into 2.5 m");
    // no place is dry, so there is nowhere to drag a body to, and a drag does not bring its head up
    assert_eq!(crate::rescue::drag_dest(&cxk, &st, p(2)), None);
    st.arena.pos.insert(p(1), Xy::new(5.5, 0.0));
    st.arena.places.get_mut(&ground).unwrap().r_m = 10.0;
    let out = crate::rescue::drag(&cxk, &st, &[p(1)], p(2), ground, &mut BTreeMap::new());
    assert!(
        !out.iter().any(|e| e.code() == Some(Code::Dragged)),
        "{:?}",
        out.iter().map(|e| e.code()).collect::<Vec<_>>()
    );
    // the flow goes where the env says: 90 degrees = east
    st.env.body.flow_ms = Some(2.0);
    st.env.body.flow_to = Some(Compass::new(90.0));
    let w = crate::options::water_here(&cxk, &st, Xy::new(0.0, 0.0)).expect("water");
    assert!(
        (w.flow_m_s.x - 2.0).abs() < 1e-9 && w.flow_m_s.y.abs() < 1e-9,
        "{w:?}"
    );
}

#[test]
pub(super) fn water_of_the_body_env_alone_keeps_a_diver_under() {
    // The whole scene lies in water: only the body env carries the depth, the ports have no water map.
    let ports = KernelPorts::new();
    let c = ctx();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 20.0, 0.0, 2)]);
    st.env.body.water_c = Some(20.0);
    st.env.body.depth_m = Some(2.5);
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Under);
    let surfaced = |r: &MomentResult| has(r, Code::Surfaced, Some(p(1)));
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert!(
        r.state.has_status(p(1), FightStatus::Under),
        "{:?}",
        r.events
    );
    assert_eq!(surfaced(&r), 0, "{:?}", r.events);
    assert_eq!(r.state.bodies[&p(1)].body.breath_held_s, Some(3.0));
    // the breath runs on over the next moment
    let r = resolve_moment(&r.state, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert_eq!(r.state.bodies[&p(1)].body.breath_held_s, Some(6.0));
    // a float move is open in that water too, and brings the head up
    let float = [mv(p(1), MoveKind::Float, None, TargetKind::None)]
        .into_iter()
        .collect();
    let up = resolve_moment(&r.state, &float, &c, &ports).expect("resolves");
    assert_eq!(
        (has(&up, Code::NoOption, None), surfaced(&up)),
        (0, 1),
        "{:?}",
        up.events
    );
    assert!(!up.state.has_status(p(1), FightStatus::Under));
    let next = resolve_moment(&up.state, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert!(
        next.state.bodies[&p(1)].body.breath_held_s.is_none(),
        "it breathes again"
    );
    // no depth in the env and no water map: dry land, so the head comes up
    let mut dry = r.state;
    dry.env.body.depth_m = None;
    let r = resolve_moment(&dry, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert_eq!(surfaced(&r), 1, "{:?}", r.events);
    assert!(!r.state.has_status(p(1), FightStatus::Under));
    assert!(r.state.bodies[&p(1)].body.breath_held_s.is_none());
}

#[cfg(test)]
mod aid_duration_tests {
    use super::*;
    use crate::catalog::MoveKind;
    use crate::ctx::FightCtx;
    use crate::kernel::KernelPorts;
    use crate::options::GateReason;
    use crate::resolve::resolve_moment;
    use crate::stub::{fight_state, ROUND_S};
    use std::collections::BTreeMap;
    use we_contracts::body::Wound;
    use we_contracts::effect::Effect;
    use we_contracts::fight::FightItem;
    use we_contracts::fight::{FightPorts, Move};
    use we_contracts::keys::{DurationKey, ItemId, SideId, WoundId};
    use we_contracts::scales::AidKind;
    use we_contracts::scales::{FightItemKind, TargetKind, WoundKind};
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    fn state_with_bandage() -> FightState {
        let mut st = fight_state(&[
            (p(1), Xy::new(0.0, 0.0), SideId(1)),
            (p(2), Xy::new(0.5, 0.0), SideId(1)),
        ]);
        let item = ItemId(77);
        st.items.insert(
            item,
            FightItem {
                kind: FightItemKind::Bandage,
                weapon: None,
                mass_kg: 0.1,
                width_m: None,
                pos: None,
                wet_mass_kg: None,
                consumed: true,
                sharp: false,
                edge: 1.0,
            },
        );
        if let Some(g) = st.gear.get_mut(&p(1)) {
            g.carried.push(item);
        }
        let mut w = Wound::new(
            WoundId(5),
            Some(we_core::scale::BodyPart::LeftArm),
            WoundKind::Cut,
            3,
            we_core::time::Instant::at_minute(0),
        );
        w.bleed_ml_min = 60.0;
        st.bodies.get_mut(&p(2)).unwrap().wounds.push(w);
        st
    }

    fn bandage_move() -> BTreeMap<ActorId, Move> {
        [(
            p(1),
            Move {
                actor: p(1),
                key: MoveKind::Bandage.move_key(),
                target: Some(TargetRef::Actor(p(2))),
                target_kind: TargetKind::AllyUp,
            },
        )]
        .into_iter()
        .collect()
    }

    #[test]
    fn kernel_duration_matches_body_seconds() {
        let ports = KernelPorts::new();
        let sh = fight_state(&[(p(1), Xy::new(0.0, 0.0), SideId(1))]).bodies[&p(1)].clone();
        assert!(
            (ports
                .duration_s(&DurationKey::new("bandage").unwrap(), &sh)
                .value()
                .unwrap()
                - 60.0)
                .abs()
                < 1e-9
        );
        assert!(
            (ports
                .duration_s(&DurationKey::new("tourniquet").unwrap(), &sh)
                .value()
                .unwrap()
                - 30.0)
                .abs()
                < 1e-9
        );
    }

    #[test]
    fn fight_bandage_lasts_seconds_with_busy_hands_and_applies_at_end() {
        let ports = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(19)), ROUND_S);
        let mut st = state_with_bandage();
        let moves = bandage_move();
        let bleed0 = st.bodies[&p(2)].wounds[0].bleed_ml_min;

        // 60 s of work at ROUND_S = 3 s moments -> completes on moment 20.
        let expected_moments = (60.0 / ROUND_S).ceil() as usize;
        for m in 1..=expected_moments {
            let r = resolve_moment(&st, &moves, &ctx, &ports).expect("resolves");
            if m < expected_moments {
                assert!(
                    r.state.aid_work.contains_key(&p(1)),
                    "moment {m}: aid still in progress"
                );
                assert!(
                    !r.effects.iter().any(|e| matches!(
                        e,
                        Effect::Aid {
                            kind: AidKind::Bandage,
                            ..
                        }
                    )),
                    "moment {m}: no bandage Aid effect before completion"
                );
                assert_eq!(
                    r.state.bodies[&p(2)]
                        .wounds
                        .iter()
                        .find(|w| w.id == WoundId(5))
                        .unwrap()
                        .bleed_ml_min,
                    bleed0,
                    "moment {m}: stored bleed rate unchanged until degree applied"
                );
                assert_eq!(
                    crate::options::gate(
                        &crate::ctx::Cx {
                            p: &ports,
                            ctx: &ctx,
                            m: r.state.moment
                        },
                        &r.state,
                        p(1),
                        MoveKind::Bandage
                    ),
                    Err(GateReason::Hands),
                    "hands busy during aid"
                );
            } else {
                assert!(
                    r.state.aid_work.is_empty(),
                    "aid finished after its seconds"
                );
                assert!(r.effects.iter().any(|e| matches!(e, Effect::Aid { kind: AidKind::Bandage, who, .. } if *who == p(2))), "bandage Aid effect applied once at the end");
                assert!(
                    !r.state.items.contains_key(&ItemId(77)),
                    "bandage item used up at the end"
                );
            }
            st = r.state;
        }
    }
}
