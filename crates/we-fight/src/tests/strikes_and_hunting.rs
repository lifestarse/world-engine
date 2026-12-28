//! Tests of strikes, hunting beasts, approach, targets, default moves, outcomes, replay, gaps, public facts, water and cooling.

use super::*;

#[test]
pub(super) fn outcome_table() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    assert_eq!(outcome(&cxx, &st, None), None);
    let mut s = st.clone();
    s.status.entry(p(2)).or_default().insert(FightStatus::Panic);
    assert_eq!(outcome(&cxx, &s, None), None, "panic alone keeps the side");
    s.status.entry(p(2)).or_default().insert(FightStatus::Fled);
    let end = |o: Option<FightOutcome>| match o {
        Some(FightOutcome::End(e)) => (e.reason, e.holder),
        o => panic!("{o:?}"),
    };
    assert_eq!(
        end(outcome(&cxx, &s, None)),
        (FightEndReason::Fled, Some(SideId(1)))
    );
    s.status.entry(p(2)).or_default().insert(FightStatus::Out);
    assert_eq!(
        end(outcome(&cxx, &s, None)),
        (FightEndReason::Fled, Some(SideId(1))),
        "fled + out is a retreat"
    );
    let mut s = st.clone();
    s.status
        .entry(p(2))
        .or_default()
        .insert(FightStatus::Surrendered);
    assert_eq!(
        end(outcome(&cxx, &s, None)),
        (FightEndReason::Won, Some(SideId(1)))
    );
    let mut s = st.clone();
    for a in [p(1), p(2)] {
        s.bodies.get_mut(&a).unwrap().conditions.insert(
            ck(cond::FAINTED),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    }
    assert_eq!(
        end(outcome(&cxx, &s, Some(2))),
        (FightEndReason::BothOut, None)
    );
    assert_eq!(
        end(outcome(&cxx, &s, Some(0))),
        (FightEndReason::Parted, None)
    );
    // zone taken
    let mut s = st.clone();
    let z = place(&mut s, 3, 0.0, 0.0, 0.3, FightPlaceKind::Ground);
    s.zones.insert(
        ZoneId(10),
        ZoneHold {
            holder: Some(SideId(2)),
            places: vec![z],
        },
    );
    match outcome(&cxx, &s, None) {
        Some(FightOutcome::ZoneTaken(t)) => assert_eq!(t.holder, SideId(1)),
        o => panic!("{o:?}"),
    }
}

#[test]
pub(super) fn approach_cases() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 1.5, 0.0, 2)]));
    let out = crate::movement::approach(&cxx, &st, p(1), p(2), &mut BTreeMap::new());
    let Op::Pos(_, to) = out[0].ops[0] else {
        panic!()
    };
    assert!(
        (to.x - 1.0).abs() < 1e-9,
        "ends 0.5 m from the enemy: {to:?}"
    );
    let st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 0.4, 0.0, 2)]));
    let out = crate::movement::approach(&cxx, &st, p(1), p(2), &mut BTreeMap::new());
    assert_eq!(out[0].code(), Some(Code::NoOption));
    // from 100 m moves exactly L = speed * step
    let fast = StubPorts {
        move_speed: Some(5.0),
        ..StubPorts::default()
    };
    let cxf = cx(&fast, &c, 0);
    let st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 100.0, 0.0, 2)]));
    let out = crate::movement::approach(&cxf, &st, p(1), p(2), &mut BTreeMap::new());
    let Op::Pos(_, to) = out[0].ops[0] else {
        panic!()
    };
    assert!((to.x - 15.0).abs() < 1e-9);
    // 10 m case: no locomotion port -> turn budget 21.9, closes by min(L, 10 - 2r)
    let st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 10.0, 0.0, 2)]));
    let out = crate::movement::approach(&cxx, &st, p(1), p(2), &mut BTreeMap::new());
    let Op::Pos(_, to) = out[0].ops[0] else {
        panic!()
    };
    assert!((to.x - 9.5).abs() < 1e-9);
    // approach is offered only beyond reach, never to the prone
    let mut st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]));
    let opts = crate::options::options(&cxx, &st, p(1));
    assert!(opts.iter().any(|o| o.key == MoveKind::Approach));
    st.bodies.get_mut(&p(1)).unwrap().conditions.insert(
        ck(cond::PRONE),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let opts = crate::options::options(&cxx, &st, p(1));
    assert!(!opts.iter().any(|o| o.key == MoveKind::Approach));
    assert!(opts.iter().any(|o| o.key == MoveKind::Stand));
}

#[test]
pub(super) fn fill_target_rules() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2), (3, 0.0, 0.5, 2)]);
    let (_, ev) = crate::options::fill_target(
        &cxx,
        &st,
        mv(p(1), MoveKind::Strike, None, TargetKind::None).1,
    );
    assert_eq!(
        ev.unwrap().code(),
        Some(Code::TargetBad),
        "two enemies in reach: ambiguous"
    );
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let (m, ev) = crate::options::fill_target(
        &cxx,
        &st,
        mv(p(1), MoveKind::Strike, None, TargetKind::None).1,
    );
    assert_eq!(ev.unwrap().code(), Some(Code::TargetFilled));
    assert_eq!(m.target, at(p(2)));
    let (_, ev) = crate::options::fill_target(
        &cxx,
        &st,
        mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Place).1,
    );
    assert_eq!(
        ev.unwrap().code(),
        Some(Code::TargetBad),
        "kind not allowed"
    );
    let (m, ev) = crate::options::fill_target(
        &cxx,
        &st,
        mv(p(1), MoveKind::Hold, None, TargetKind::None).1,
    );
    assert!(ev.is_none());
    assert_eq!(m.key.as_str(), "hold");
}

#[test]
pub(super) fn breach_gives_rear_strike() {
    let mut st = state(&[(1, 0.0, -3.0, 1), (2, -0.4, 0.0, 2), (3, 0.4, 0.0, 2)]);
    let z = place(&mut st, 1, 0.0, 0.0, 0.2, FightPlaceKind::Gap);
    st.arena.places.get_mut(&z).unwrap().beyond = Some(Xy::new(0.0, 0.4));
    let ports = StubPorts::default();
    let c = ctx();
    let r = run(
        &st,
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
    assert_eq!(r.state.rear[&p(1)].of, vec![p(2), p(3)]);
    let r2 = run(
        &r.state,
        vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    let hit = r2
        .events
        .iter()
        .find(|e| e.code.as_str() == "hit")
        .expect("rear strike lands");
    assert_eq!(hit.data.get()["side"], serde_json::json!("rear"));
}

#[test]
pub(super) fn water_swept_float_and_drowned() {
    let st = state(&[(1, 5.0, 0.0, 1), (2, -20.0, 0.0, 2)]);
    let ports = StubPorts {
        water_x_min: Some(1.0),
        flow: Xy::new(2.0, 0.0),
        ..StubPorts::default()
    };
    let c = ctx();
    let r = run(&st, vec![], &ports, &c);
    assert_eq!(has(&r, Code::Swept, Some(p(1))), 1);
    assert!((r.state.arena.pos[&p(1)].x - 11.0).abs() < 1e-9);
    // still water: float sets afloat; idle in deep water drowns
    let still = StubPorts {
        water_x_min: Some(1.0),
        drown_depth_m: Some(1.0),
        ..StubPorts::default()
    };
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Float, None, TargetKind::None)],
        &still,
        &c,
    );
    assert!(r.state.has_status(p(1), FightStatus::Afloat));
    assert!(
        !r.state.has_status(p(1), FightStatus::Drowned),
        "floating keeps breathing (effort above swim MET)"
    );
    let r = run(&st, vec![], &still, &c);
    assert!(r.state.has_status(p(1), FightStatus::Drowned));
    let cxx = cx(&still, &c, 1);
    assert!(
        matches!(outcome(&cxx, &r.state, None), Some(FightOutcome::End(e)) if e.reason == FightEndReason::Won && e.losses.drowned == vec![p(1)])
    );
}

#[test]
pub(super) fn gaps_deduplicated() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2), (3, 9.0, 0.0, 2)]);
    let ports = StubPorts {
        morale_gap: true,
        env_gap: true,
        ..StubPorts::default()
    };
    let c = ctx();
    let r = run(&st, vec![], &ports, &c);
    assert_eq!(
        has(&r, Code::Gap, None),
        2,
        "one per missing port per moment"
    );
}

#[test]
pub(super) fn ops_replay_reproduces_state() {
    let mut st = state(&[
        (1, -0.5, 0.0, 1),
        (2, -0.5, 0.3, 1),
        (3, 0.0, 0.0, 2),
        (4, 0.0, 3.0, 2),
    ]);
    let exit = place(&mut st, 1, 0.0, 10.0, 1.0, FightPlaceKind::Exit);
    let ports = StubPorts {
        fixed_roll: Some(1),
        ..StubPorts::default()
    };
    let c = ctx();
    let r = run(
        &st,
        vec![
            mv(p(1), MoveKind::Shove, at(p(3)), TargetKind::Enemy),
            mv(p(2), MoveKind::Strike, at(p(3)), TargetKind::Enemy),
            mv(
                p(4),
                MoveKind::Flee,
                Some(TargetRef::Zone(exit)),
                TargetKind::Place,
            ),
        ],
        &ports,
        &c,
    );
    let mut replay = st.clone();
    replay.turns.clear();
    apply(&mut replay, &r.ops, &ports);
    replay.moment = r.state.moment;
    replay.time_s = r.state.time_s;
    replay.turns.clear();
    assert_eq!(replay, r.state);
}

#[test]
pub(super) fn beast_hunts_with_natural_weapon() {
    let mut st = state(&[(1, 0.0, 0.0, 1)]);
    let wolf = ActorId::Creature(CreatureId(9));
    st.bodies.insert(wolf, sheet(wolf));
    st.sides.insert(wolf, SideId(5));
    st.arena.pos.insert(wolf, Xy::new(6.0, 0.0));
    let eats: BTreeSet<DietItem> = [DietItem::Sapient].into_iter().collect();
    st.info.insert(
        wolf,
        CombatantInfo {
            kind: CombatantKind::Beast,
            width_m: Some(0.4),
            species: None,
            natural_weapons: vec![WeaponKey::new("teeth").unwrap()],
            buoyancy_n: None,
            hungry: true,
            eats,
            species_card: None,
        },
    );
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(1), wolf), RelRaw::Rear);
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    assert_eq!(crate::strike::choose_prey(&cxx, &st, wolf), Some(p(1)));
    let m = DefaultController.choose(&cxx, &st, wolf).unwrap();
    let r = run(&st, vec![(wolf, m)], &ports, &c);
    assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 1);
    assert_eq!(
        r.state.bodies[&p(1)].wounds.len(),
        1,
        "{:?}",
        r.events.iter().map(|e| e.code.as_str()).collect::<Vec<_>>()
    );
}

/// REQ-FIGHT-2: hunger and diet are the fighter's own info (s10 2.8 FighterInfo), carried by the state.
#[test]
pub(super) fn beast_hunger_and_diet_come_from_the_fighter_info() {
    let mut st = state(&[(1, 0.0, 0.0, 1)]);
    let wolf = ActorId::Creature(CreatureId(9));
    st.bodies.insert(wolf, sheet(wolf));
    st.sides.insert(wolf, SideId(5));
    st.arena.pos.insert(wolf, Xy::new(6.0, 0.0));
    let eats: BTreeSet<DietItem> = [DietItem::Sapient].into_iter().collect();
    st.info.insert(
        wolf,
        CombatantInfo {
            kind: CombatantKind::Beast,
            width_m: Some(0.4),
            species: None,
            natural_weapons: vec![WeaponKey::new("teeth").unwrap()],
            buoyancy_n: None,
            hungry: true,
            eats,
            species_card: None,
        },
    );
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(1), wolf), RelRaw::Rear);
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    // the drive survives the state's wire form
    let back: FightState = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
    assert_eq!(back, st);
    assert_eq!(crate::strike::choose_prey(&cxx, &back, wolf), Some(p(1)));
    // the same strike order of the hungry wolf is a beast attack that closes in
    let r = run(
        &st,
        vec![mv(wolf, MoveKind::Strike, at(p(1)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 1);
    // a sated wolf does not hunt, and its strike at 6 m is a plain strike out of reach
    let mut sated = st.clone();
    sated.info.get_mut(&wolf).unwrap().hungry = false;
    assert_eq!(crate::strike::choose_prey(&cxx, &sated, wolf), None);
    let r = run(
        &sated,
        vec![mv(wolf, MoveKind::Strike, at(p(1)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 0);
    assert_eq!(
        r.state.arena.pos[&wolf],
        st.arena.pos[&wolf],
        "a sated beast does not close in: {:?}",
        r.events.iter().map(|e| e.code.as_str()).collect::<Vec<_>>()
    );
    assert!(r.state.bodies[&p(1)].wounds.is_empty());
    // a hungry wolf that eats only deer leaves the person alone
    let mut picky = st.clone();
    picky.info.get_mut(&wolf).unwrap().eats =
        [DietItem::Species(SpeciesId::of_fauna(WorldSeed(1), "deer"))]
            .into_iter()
            .collect();
    assert_eq!(crate::strike::choose_prey(&cxx, &picky, wolf), None);
    // neither its own choice nor an order makes it run at him
    let own = DefaultController.choose(&cxx, &picky, wolf).unwrap();
    assert_eq!(own.key.as_str(), "hold");
    for order in [
        (wolf, own),
        mv(wolf, MoveKind::Strike, at(p(1)), TargetKind::Enemy),
    ] {
        let r = run(&picky, vec![order], &ports, &c);
        assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 0);
        assert_eq!(r.state.arena.pos[&wolf], picky.arena.pos[&wolf]);
        assert!(r.state.bodies[&p(1)].wounds.is_empty());
    }
    // in its reach it bites as a person strikes: a plain strike, not a hunt
    picky.arena.pos.insert(wolf, Xy::new(0.4, 0.0));
    let r = run(
        &picky,
        vec![mv(wolf, MoveKind::Strike, at(p(1)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 0);
    assert_eq!(r.state.bodies[&p(1)].wounds.len(), 1);
}

#[test]
pub(super) fn default_controller_rules() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let st = state(&[(1, 0.0, 0.0, 1), (2, 10.0, 0.0, 2)]);
    let m = DefaultController.choose(&cxx, &st, p(1)).unwrap();
    assert_eq!(m.key.as_str(), "approach");
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    assert_eq!(
        DefaultController
            .choose(&cxx, &st, p(1))
            .unwrap()
            .key
            .as_str(),
        "strike"
    );
    // alone, wounded, two enemies -> surrender
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2), (3, 0.0, 0.5, 2)]);
    let r = run(
        &st,
        vec![mv(p(2), MoveKind::Strike, at(p(1)), TargetKind::Enemy)],
        &StubPorts {
            sectors: [((p(1), p(2)), RelRaw::Rear)].into_iter().collect(),
            ..StubPorts::default()
        },
        &c,
    );
    st.bodies = r.state.bodies.clone();
    assert_eq!(
        DefaultController
            .choose(&cxx, &st, p(1))
            .unwrap()
            .key
            .as_str(),
        "surrender"
    );
    // a prone fighter stands
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    st.bodies.get_mut(&p(1)).unwrap().conditions.insert(
        ck(cond::PRONE),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    assert_eq!(
        DefaultController
            .choose(&cxx, &st, p(1))
            .unwrap()
            .key
            .as_str(),
        "stand"
    );
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Stand, None, TargetKind::None)],
        &ports,
        &c,
    );
    assert!(!crate::predicates::prone(&r.state, p(1)));
    assert!(r.effects.contains(&Effect::Posture {
        who: p(1),
        to: Posture::Stand
    }));
}

pub(super) fn kernel_fight(seed: u64) -> (Vec<FightEvent>, Option<FightOutcome>, u32) {
    let ports = KernelPorts::new();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 4.0, 0.0, 2)]);
    for a in [p(1), p(2)] {
        st.bodies
            .get_mut(&a)
            .unwrap()
            .skills
            .insert(SkillId::MELEE, 40);
    }
    st.arena.facing.insert(p(1), Compass::new(90.0));
    st.arena.facing.insert(p(2), Compass::new(270.0));
    let c = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
    let mut all = Vec::new();
    for m in 0..40 {
        let cxx = Cx {
            p: &ports,
            ctx: &c,
            m,
        };
        if let Some(o) = outcome(&cxx, &st, None) {
            return (all, Some(o), m);
        }
        let moves = choose_moves(&cxx, &st, &BTreeMap::new());
        let r = resolve_moment(&st, &moves, &c, &ports).unwrap();
        all.extend(r.events);
        st = r.state;
    }
    (all, None, 40)
}

#[test]
pub(super) fn kernel_fight_is_deterministic_and_lands_blows() {
    let (a, oa, ma) = kernel_fight(11);
    let (b, ob, mb) = kernel_fight(11);
    assert_eq!(a, b);
    assert_eq!(oa, ob);
    assert_eq!(ma, mb);
    assert!(a.iter().any(|e| e.code.as_str() == "approach"));
    let blows = a
        .iter()
        .filter(|e| matches!(e.code.as_str(), "hit" | "miss" | "dodged" | "parried"))
        .count();
    assert!(
        blows > 0,
        "{:?}",
        a.iter().map(|e| e.code.as_str()).collect::<Vec<_>>()
    );
    let (c, _, _) = kernel_fight(12);
    assert_ne!(a, c, "another seed gives another fight");
}

#[test]
pub(super) fn kernel_strike_uses_checks_kernel() {
    let ports = KernelPorts::new();
    let a = sheet(p(1));
    let d = sheet(p(2));
    let spec = StrikeSpec {
        weapon: WeaponKey::new("sword").unwrap(),
        defense: None,
        anticipated: false,
        advantage: 0,
        disadvantage: 0,
        defense_disadvantage: 0,
        armor: vec![],
        distance_m: 1.0,
        sharp: false,
    };
    let mut hits = 0;
    for i in 0..30u64 {
        let r = ports
            .strike_wound(
                &a,
                &d,
                &spec,
                Stream::root(WorldSeed(i)),
                &FightEnv {
                    lux: 500.0,
                    footing: Footing::Good,
                    situation: None,
                    body: BodyEnv::default(),
                    blow_db: None,
                    ambient_db: None,
                    gravity: we_core::units::G0,
                },
            )
            .value()
            .unwrap();
        if r.hit {
            hits += 1;
            assert!(r.part.is_some());
            assert_eq!(r.sheet.wounds.len(), usize::from(r.wound.is_some()));
        }
    }
    assert!(hits > 0 && hits < 30, "{hits}");
}

/// REQ-CHECKS-4-LEDGER (p6 8.1): every kernel strike is logged in the ports' attack ledger and its damage
/// is resolved by id from it; the records leave the ports through `take_attacks` and survive the wire.
#[test]
pub(super) fn kernel_strike_logs_every_attack() {
    let ports = KernelPorts::new();
    let (a, d) = (sheet(p(1)), sheet(p(2)));
    let spec = StrikeSpec {
        weapon: WeaponKey::new("sword").unwrap(),
        defense: None,
        anticipated: false,
        advantage: 0,
        disadvantage: 0,
        defense_disadvantage: 0,
        armor: vec![],
        distance_m: 1.0,
        sharp: false,
    };
    let env = FightEnv {
        lux: 500.0,
        footing: Footing::Good,
        situation: None,
        body: BodyEnv::default(),
        blow_db: None,
        ambient_db: None,
        gravity: we_core::units::G0,
    };
    let mut results = Vec::new();
    for i in 0..30u64 {
        results.push(
            ports
                .strike_wound(&a, &d, &spec, Stream::root(WorldSeed(i)), &env)
                .value()
                .unwrap(),
        );
    }
    let ledger = ports.take_attacks();
    assert_eq!(ledger.len(), results.len(), "one record per strike");
    assert!(
        ports.attacks.borrow().is_empty(),
        "take_attacks empties the ports' ledger"
    );
    let hits = ledger.iter().filter(|r| r.hit()).count();
    assert_eq!(hits, results.iter().filter(|r| r.hit).count());
    assert!(hits > 0);
    for rec in ledger.iter() {
        assert!(rec.verify());
        assert_eq!((rec.attacker(), rec.defender()), (p(1), p(2)));
    }
    // the same strike again is the same record: the ledger keeps one
    ports
        .strike_wound(&a, &d, &spec, Stream::root(WorldSeed(0)), &env)
        .value()
        .unwrap();
    ports
        .strike_wound(&a, &d, &spec, Stream::root(WorldSeed(0)), &env)
        .value()
        .unwrap();
    assert_eq!(ports.take_attacks().len(), 1);
    let back: we_checks::combat::AttackLedger =
        serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
    assert_eq!(back, ledger);
}

#[test]
pub(super) fn public_view_and_facts() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let c = ctx();
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    let hit = r.events.iter().find(|e| e.code.as_str() == "hit").unwrap();
    assert!(crate::view::public_view(hit).data.is_null());
    let w = r
        .events
        .iter()
        .find(|e| e.code.as_str() == "wound")
        .unwrap();
    assert_eq!(crate::view::raw_facts(w).unwrap().severity, Some(2));
    assert!(crate::view::raw_facts(
        r.events
            .iter()
            .find(|e| e.code.as_str() == "chosen")
            .unwrap()
    )
    .is_none());
}

// ---- pass 2: ranged weapons, wet mass, world moves, body-environment events, kernel water and proptests

pub(super) fn bow_state() -> (FightState, StubPorts) {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 30.0, 0.0, 2)]);
    let mut ports = StubPorts::default();
    let bow = WeaponRecord {
        key: WeaponKey::new("bow").unwrap(),
        skill: SkillId::ARCHERY,
        mass_kg: 0.06,
        speed_m_s: 55.0,
        contact_cm2: 0.3,
        reach_m: 220.0,
        range_m: Some(60.0),
        kind: WoundKind::Pierce,
    };
    ports.weapons.insert(bow.key.clone(), bow.clone());
    st.items.insert(
        ItemId(5),
        FightItem {
            kind: FightItemKind::Weapon,
            weapon: Some(bow.key.clone()),
            mass_kg: 1.0,
            width_m: None,
            pos: None,
            wet_mass_kg: None,
            consumed: true,
            sharp: false,
        },
    );
    st.gear.get_mut(&p(1)).unwrap().hands[0] = Some(ItemId(5));
    (st, ports)
}

/// The same bow record without its missile range: a melee weapon of 220 m reach.
pub(super) fn as_melee(ports: &StubPorts) -> StubPorts {
    let mut melee = ports.clone();
    melee
        .weapons
        .get_mut(&WeaponKey::new("bow").unwrap())
        .unwrap()
        .range_m = None;
    melee
}

#[test]
pub(super) fn ranged_strike_at_distance_and_point_blank() {
    let (st, ports) = bow_state();
    let c = ctx();
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    assert_eq!(
        has(&r, Code::OutOfReach, Some(p(1))),
        0,
        "{:?}",
        r.events.iter().map(|e| e.code.as_str()).collect::<Vec<_>>()
    );
    let hit = r
        .events
        .iter()
        .find(|e| matches!(e.code.as_str(), "hit" | "miss" | "dodged" | "parried"))
        .expect("a shot");
    let d = hit.data.get();
    assert_eq!(d["point_blank"], serde_json::json!(false));
    assert_eq!(d["ranged"]["range_m"], serde_json::json!(60.0));
    // within arm reach the shot is point blank
    let mut close = st.clone();
    close.arena.pos.insert(p(2), Xy::new(0.5, 0.0));
    let r = run(
        &close,
        vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    let hit = r
        .events
        .iter()
        .find(|e| matches!(e.code.as_str(), "hit" | "miss" | "dodged" | "parried"))
        .expect("a shot");
    assert_eq!(hit.data.get()["point_blank"], serde_json::json!(true));
    // without range_m the same record is melee: 30 m is still within its 220 m reach_m
    let cxx = cx(&ports, &c, 0);
    assert!(crate::predicates::wields_ranged(&cxx, &st, p(1)));
    assert!(
        (crate::predicates::melee_reach(&cxx, &st, p(1))
            .value()
            .unwrap()
            - 0.7)
            .abs()
            < 1e-9
    );
    let melee = as_melee(&ports);
    let cxp = cx(&melee, &c, 0);
    assert!(!crate::predicates::wields_ranged(&cxp, &st, p(1)));
    assert!(
        (crate::predicates::melee_reach(&cxp, &st, p(1))
            .value()
            .unwrap()
            - 220.0)
            .abs()
            < 1e-9
    );
}

#[test]
pub(super) fn ranged_wielder_gets_no_free_strike() {
    let (mut st, ports) = bow_state();
    st.arena.pos.insert(p(2), Xy::new(5.0, 0.0));
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let evs = crate::strike::free_strikes(&cxx, &st, p(2), &mut BTreeMap::new());
    assert!(
        evs.is_empty(),
        "a bow does not threaten 5 m around its holder"
    );
    let melee = as_melee(&ports);
    let cxp = cx(&melee, &c, 0);
    let evs = crate::strike::free_strikes(&cxp, &st, p(2), &mut BTreeMap::new());
    assert!(!evs.is_empty(), "as melee its 220 m reach would threaten");
}

/// REQ-FIGHT-8: the kernel's weapon record carries the catalogue row's skill, contact area and missile range.
#[test]
pub(super) fn kernel_weapon_record_carries_the_catalogue_row() {
    let k = KernelPorts::new();
    let row = k
        .catalog
        .weapon("longbow_arrow")
        .expect("longbow in the standard catalogue")
        .clone();
    let bow = k
        .weapon(&WeaponKey::new("longbow_arrow").unwrap())
        .value()
        .unwrap();
    assert_eq!(bow.range_m, row.range_m);
    assert!(bow.range_m.is_some_and(|r| r > 0.0 && bow.reach_m >= r));
    assert!((bow.reach_m - row.max_range().unwrap()).abs() < 1e-9);
    assert_eq!(bow.skill, row.skill);
    assert!((bow.contact_cm2 - row.contact_cm2).abs() < 1e-12);
    let sword_row = k.catalog.weapon("sword").unwrap().clone();
    let sword = k.weapon(&WeaponKey::new("sword").unwrap()).value().unwrap();
    assert_eq!(sword.range_m, None);
    assert!(!sword.is_ranged());
    assert_eq!(sword.skill, sword_row.skill);
    assert!((sword.contact_cm2 - sword_row.contact_cm2).abs() < 1e-12);
}

#[test]
pub(super) fn wet_mass_weighs_in_water_only() {
    let mut st = state(&[(1, 2.0, 0.0, 1), (3, 2.0, 0.5, 1)]);
    st.items.insert(
        ItemId(7),
        FightItem {
            kind: FightItemKind::Thing,
            weapon: None,
            mass_kg: 2.0,
            width_m: None,
            pos: None,
            wet_mass_kg: Some(5.0),
            consumed: true,
            sharp: false,
        },
    );
    st.gear.get_mut(&p(3)).unwrap().carried.push(ItemId(7));
    let body = st.bodies[&p(3)].mass_kg;
    let c = ctx();
    let dry = StubPorts::default();
    let l = crate::rescue::load_of(&cx(&dry, &c, 0), &st, p(3));
    assert!((l.mass_kg - (body + 2.0)).abs() < 1e-9);
    let wet = StubPorts {
        water_x_min: Some(1.0),
        ..StubPorts::default()
    };
    let l = crate::rescue::load_of(&cx(&wet, &c, 0), &st, p(3));
    assert!((l.mass_kg - (body + 5.0)).abs() < 1e-9);
    assert_eq!(l.medium, Medium::Water);
}

#[test]
pub(super) fn world_place_emits_moves() {
    let bare = with_r(state(&[(1, 0.0, 0.0, 1), (2, 10.0, 0.0, 2)]));
    let ports = StubPorts::default();
    let place = we_contracts::keys::PlaceId(42);
    let mut st = bare.clone();
    st.arena.place = Some(place);
    let c = ctx();
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Approach, at(p(2)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    let to = r.state.arena.pos[&p(1)];
    assert!(r.effects.iter().any(|e| matches!(e, Effect::Move { who, to: l } if *who == p(1) && l.place == place && l.pos == Some(to))), "{:?}", r.effects);
    // without a world place there is no Move effect
    let r = run(
        &bare,
        vec![mv(p(1), MoveKind::Approach, at(p(2)), TargetKind::Enemy)],
        &ports,
        &ctx(),
    );
    assert!(!r.effects.iter().any(|e| matches!(e, Effect::Move { .. })));
}

#[test]
pub(super) fn kernel_water_and_cold_shock() {
    let k = KernelPorts::new()
        .with_water(crate::kernel::WaterZone {
            center: Xy::new(10.0, 0.0),
            r_m: 3.0,
            depth_m: 1.0,
            flow_m_s: Xy::new(0.5, 0.0),
            undirected_ms: None,
        })
        .with_water(crate::kernel::WaterZone {
            center: Xy::new(11.0, 0.0),
            r_m: 1.0,
            depth_m: 2.5,
            flow_m_s: Xy::new(0.0, 0.0),
            undirected_ms: None,
        });
    let env = FightEnv {
        lux: 500.0,
        footing: Footing::Good,
        situation: None,
        body: BodyEnv::default(),
        blow_db: None,
        ambient_db: None,
        gravity: we_core::units::G0,
    };
    assert!(k.water_at(&env, Xy::new(0.0, 0.0)).is_none());
    assert_eq!(k.water_at(&env, Xy::new(8.0, 0.0)).unwrap().depth_m, 1.0);
    assert_eq!(
        k.water_at(&env, Xy::new(11.0, 0.0)).unwrap().depth_m,
        2.5,
        "the deepest disc wins"
    );
    // the kernel has no swim model: an unknown swim speed instead of a guess
    let w = FightWater {
        depth_m: 2.5,
        flow_m_s: Xy::new(0.5, 0.0),
        undirected_ms: None,
    };
    assert_eq!(
        k.swim_speed_m_s(&sheet(p(1)), &w).gap(),
        Some(&we_core::gap::Gap::new("fight.swim_speed"))
    );
    let s = sheet(p(1));
    let cold = BodyEnv {
        water_c: Some(8.0),
        depth_m: Some(1.0),
        ..BodyEnv::default()
    };
    let r1 = k
        .env_advance(&s, &pe(&cold), 3.0, Stream::root(WorldSeed(1)), 3.0)
        .value()
        .unwrap();
    assert!(r1
        .events
        .iter()
        .any(|e| e.kind == BodyEnvEventKind::ColdShock));
    let r2 = k
        .env_advance(&r1.sheet, &pe(&cold), 3.0, Stream::root(WorldSeed(1)), 3.0)
        .value()
        .unwrap();
    assert!(
        r2.events.is_empty(),
        "cold shock only on entry: {:?}",
        r2.events
    );
    let land = BodyEnv {
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let r3 = k
        .env_advance(&r2.sheet, &pe(&land), 3.0, Stream::root(WorldSeed(1)), 3.0)
        .value()
        .unwrap();
    assert!(r3
        .events
        .iter()
        .any(|e| e.kind == BodyEnvEventKind::OutOfWater));
    // warm water: no shock
    let warm = BodyEnv {
        water_c: Some(25.0),
        depth_m: Some(1.0),
        ..BodyEnv::default()
    };
    assert!(k
        .env_advance(&s, &pe(&warm), 3.0, Stream::root(WorldSeed(1)), 3.0)
        .value()
        .unwrap()
        .events
        .is_empty());
    // a long step in icy water reaches hypothermia
    let icy = BodyEnv {
        water_c: Some(0.0),
        depth_m: Some(1.0),
        ..BodyEnv::default()
    };
    let r = k
        .env_advance(&s, &pe(&icy), 3.0 * 3600.0, Stream::root(WorldSeed(1)), 3.0)
        .value()
        .unwrap();
    assert!(r
        .events
        .iter()
        .any(|e| e.kind == BodyEnvEventKind::Hypothermia));
}

#[test]
pub(super) fn kernel_cooling_builds_up_across_moments() {
    let k = KernelPorts::new();
    let icy = BodyEnv {
        water_c: Some(2.0),
        depth_m: Some(1.0),
        ..BodyEnv::default()
    };
    let rng = Stream::root(WorldSeed(1));
    // 600 steps of 6 s = one hour, carried, against one 1-hour step.
    let mut s = sheet(p(1));
    let mut codes = Vec::new();
    for _ in 0..600 {
        let r = k.env_advance(&s, &pe(&icy), 6.0, rng, 1.0).value().unwrap();
        codes.extend(r.events.iter().map(|e| e.kind));
        s = r.sheet;
    }
    // water that turns cold only after the hands' time is over numbs them at once
    let mild = BodyEnv {
        water_c: Some(20.0),
        ..icy.clone()
    };
    let late = k
        .env_advance(&sheet(p(1)), &pe(&mild), 600.0, rng, 1.0)
        .value()
        .unwrap()
        .sheet;
    let late = k
        .env_advance(&late, &pe(&icy), 6.0, rng, 1.0)
        .value()
        .unwrap();
    let numb: Vec<f64> = late
        .events
        .iter()
        .filter(|e| e.kind == BodyEnvEventKind::HandsNumb)
        .map(|e| e.at_s)
        .collect();
    assert_eq!(
        (numb, late.sheet.body.hands_numb_at_s),
        (vec![0.0], Some(600.0))
    );
    let carried = s.body.core_c.expect("core carried");
    let one = k
        .env_advance(&sheet(p(1)), &pe(&icy), 3600.0, rng, 1.0)
        .value()
        .unwrap();
    let whole = one.sheet.body.core_c.unwrap();
    assert!(
        carried < 37.0 && (carried - whole).abs() < 0.5,
        "carried {carried} vs one step {whole}"
    );
    // the shivering reserve is carried too: an hour uses about a quarter of it, a reset one would read about 1
    let (left, left_whole) = (
        s.body.shiver_reserve.expect("reserve carried"),
        one.sheet.body.shiver_reserve.unwrap(),
    );
    assert!(
        (left - left_whole).abs() < 1e-3 && left < 0.76,
        "reserve {left} vs one step {left_whole}"
    );
    assert!(s.body.immersed_s.is_some_and(|t| (t - 3600.0).abs() < 1e-6));
    // hands go numb once, after 300 + 60 * 2 = 420 s, whatever the length of the step
    for body in [&s.body, &one.sheet.body] {
        assert!(
            body.hands_numb_at_s
                .is_some_and(|t| (t - 420.0).abs() < 1e-6),
            "{body:?}"
        );
    }
    assert_eq!(
        codes
            .iter()
            .filter(|k| **k == BodyEnvEventKind::HandsNumb)
            .count(),
        1
    );
    assert_eq!(
        codes
            .iter()
            .filter(|k| **k == BodyEnvEventKind::ColdShock)
            .count(),
        1
    );
    // hypothermia fires on the crossing only
    assert!(
        codes
            .iter()
            .filter(|k| **k == BodyEnvEventKind::Hypothermia)
            .count()
            <= 1
    );
    // leaving the water clears immersion and numbness; the cold core stays and warms on land
    let land = BodyEnv {
        air_c: Some(25.0),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let r = k
        .env_advance(&s, &pe(&land), 600.0, rng, 1.0)
        .value()
        .unwrap();
    assert!(r
        .events
        .iter()
        .any(|e| e.kind == BodyEnvEventKind::OutOfWater));
    assert!(r.sheet.body.immersed_s.is_none());
    assert!(r.sheet.body.hands_numb_at_s.is_none());
    let warmed = r.sheet.body.core_c.unwrap_or(37.0);
    assert!(warmed >= carried, "{warmed} >= {carried}");
    // warm air on a normal body leaves no memo: neither a condition nor a carried body state
    let r = k
        .env_advance(&sheet(p(1)), &pe(&land), 6.0, rng, 1.0)
        .value()
        .unwrap();
    assert!(r.sheet.conditions.is_empty(), "{:?}", r.sheet.conditions);
    assert!(r.sheet.body.is_default(), "{:?}", r.sheet.body);
}
