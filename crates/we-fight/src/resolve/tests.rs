use super::*;
use crate::kernel::{actor_of as kernel_actor, KernelPorts, WaterZone, FAINT_CORE_C, HEAT_FAINT_C};
use crate::stub::{fight_state, StubPorts};
use we_contracts::body::Wound;
use we_contracts::keys::{SideId, WoundId};
use we_contracts::scales::{BodyPart, TargetKind, WoundKind};
use we_core::geo::Xy;
use we_core::id::{PersonId, WorldSeed};
use we_core::rng::Stream;
use we_core::time::Instant;

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

/// Fighters 1, 2, ... at the points, each on its own side, in 20 C water where there is any.
fn state(at: &[(f64, f64)]) -> FightState {
    let rows: Vec<_> = (1u64..)
        .zip(at)
        .map(|(n, (x, y))| (p(n), Xy::new(*x, *y), SideId(n)))
        .collect();
    let mut st = fight_state(&rows);
    st.env.body.water_c = Some(20.0);
    st
}

fn go_seed(
    st: &FightState,
    moves: &[(ActorId, MoveKind, Option<ActorId>)],
    ports: &dyn FightPorts,
    seed: u64,
) -> MomentResult {
    let mv = |(a, k, t): &(ActorId, MoveKind, Option<ActorId>)| {
        let kind = if t.is_some() {
            TargetKind::Enemy
        } else {
            TargetKind::None
        };
        (
            *a,
            Move {
                actor: *a,
                key: k.move_key(),
                target: t.map(TargetRef::Actor),
                target_kind: kind,
            },
        )
    };
    let ctx = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
    resolve_moment(st, &moves.iter().map(mv).collect(), &ctx, ports).expect("resolves")
}

fn go(
    st: &FightState,
    moves: &[(ActorId, MoveKind, Option<ActorId>)],
    ports: &dyn FightPorts,
) -> MomentResult {
    go_seed(st, moves, ports, 7)
}

fn place(kind: FightPlaceKind, r_m: f64, drop_m: Option<f64>) -> FightPlace {
    FightPlace {
        pos: Xy::new(0.0, 0.0),
        r_m,
        kind,
        beyond: None,
        drop_m,
        line: None,
        line_side: None,
        surface: None,
    }
}

fn count(r: &MomentResult, code: Code, a: ActorId) -> usize {
    r.events
        .iter()
        .filter(|e| e.code.as_str() == code.key() && e.actor == Some(a))
        .count()
}

fn pool(x: f64, depth_m: f64) -> WaterZone {
    WaterZone {
        center: Xy::new(x, 0.0),
        r_m: 3.0,
        depth_m,
        flow_m_s: Xy::new(0.0, 0.0),
        undirected_ms: None,
    }
}

/// Dead for the contract, out of the fight, reported once.
fn assert_dead_once(r: &MomentResult, a: ActorId, ports: &dyn FightPorts) {
    assert_eq!(count(r, Code::Died, a), 1, "{:?}", r.events);
    assert!(r.state.has_status(a, FightStatus::Dead) && r.state.has_status(a, FightStatus::Out));
    assert!(!r.state.active().contains(&a));
    assert_eq!(
        r.state.active_sides().len(),
        1,
        "the dead do not keep the fight going"
    );
    assert_eq!(count(&go(&r.state, &[], ports), Code::Died, a), 0);
}

#[test]
fn a_mortal_wound_sets_the_death_statuses() {
    let st = state(&[(0.0, 0.0), (0.5, 0.0)]);
    let ports = StubPorts {
        wound_severity: 5,
        blind: [p(2)].into(),
        ..StubPorts::default()
    };
    let r = go(&st, &[(p(1), MoveKind::Strike, Some(p(2)))], &ports);
    assert_eq!(count(&r, Code::Hit, p(1)), 1);
    assert_dead_once(&r, p(2), &ports);
    assert!(
        r.fell_late.is_empty(),
        "the fear phase saw this death: {:?}",
        r.fell_late
    );
}

#[test]
fn a_mortal_free_strike_is_reported_in_its_own_moment() {
    // The blow falls in phase 9, after the shock phase; the next moment starts with a dead sheet.
    let st = state(&[(0.0, 0.0), (0.5, 0.0)]);
    let ports = StubPorts {
        wound_severity: 5,
        ..StubPorts::default()
    };
    let r = go(&st, &[(p(1), MoveKind::Retreat, Some(p(2)))], &ports);
    assert_eq!(count(&r, Code::FreeStrike, p(2)), 1);
    assert_dead_once(&r, p(1), &ports);
    // the fear phase was over: the death is handed on to the next moment, and to that one only
    assert_eq!(r.fell_late, [p(1)].into());
    assert!(go(&r.state, &[], &ports).fell_late.is_empty());
}

#[test]
fn every_gap_of_a_refused_sheet_names_its_fighter() {
    let ports = KernelPorts::new();
    let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    for s in st.bodies.values_mut() {
        s.mass_kg = f64::NAN;
        // a wounded sheet: the shock save and the fear rule read it too
        s.blood_lost_l = 0.5;
    }
    let r = go(&st, &[], &ports);
    let gaps: Vec<Option<ActorId>> = r
        .events
        .iter()
        .filter(|e| e.code.as_str() == Code::Gap.key())
        .map(|e| e.actor)
        .collect();
    // the forced, the shock, the body-env and the fear phase each ask about each of the two
    for a in [p(1), p(2)] {
        assert_eq!(
            gaps.iter().filter(|g| **g == Some(a)).count(),
            4,
            "{:?}",
            r.events
        );
    }
    assert!(
        !gaps.contains(&None),
        "a gap without a name: {:?}",
        r.events
    );
}

#[test]
fn bleeding_to_death_is_reported_in_the_moment_it_happens() {
    let ports = KernelPorts::new();
    let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    let s = st.bodies.get_mut(&p(1)).unwrap();
    // 10 ml short of half the blood, losing about 30 ml in a 3 s moment
    s.blood_lost_l =
        0.5 * we_checks::body_ref::blood_volume_l(&kernel_actor(s).unwrap().body) - 0.01;
    let mut w = Wound::new(
        WoundId(1),
        Some(BodyPart::LeftArm),
        WoundKind::Cut,
        3,
        Instant::at_minute(0),
    );
    w.bleed_ml_min = 600.0;
    s.wounds.push(w);
    assert_ne!(
        ports.vital_status(&st.bodies[&p(1)]).value(),
        Some(VitalStatus::Dead)
    );
    let r = go(&st, &[], &ports);
    assert_dead_once(&r, p(1), &ports);
    let died = r
        .events
        .iter()
        .find(|e| e.code.as_str() == Code::Died.key())
        .unwrap();
    assert_eq!(died.data.get()["cause"], json!("blood_loss"));
}

#[test]
fn an_unconscious_body_lies_for_the_body_port() {
    let ports = StubPorts::default();
    let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
    let cx = Cx {
        p: &ports,
        ctx: &ctx,
        m: 0,
    };
    let st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    assert_eq!(posture_of(&cx, &st, p(1)), Posture::Stand);
    let mut by_status = st.clone();
    by_status
        .status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Fainted);
    assert_eq!(posture_of(&cx, &by_status, p(1)), Posture::LieDown);
    // "ko" is how the stub's vital status reads unconscious
    for c in [cond::PRONE, cond::UNCONSCIOUS, "ko"] {
        let mut lying = st.clone();
        lying.bodies.get_mut(&p(1)).unwrap().conditions.insert(
            ck(c),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
        assert_eq!(posture_of(&cx, &lying, p(1)), Posture::LieDown, "{c}");
    }
}

#[test]
fn a_body_that_sank_fainted_comes_up_awake_in_shallow_water() {
    let ports = KernelPorts::new().with_water(pool(0.0, 0.5));
    let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    // the faint is only a status, as from the world body: it lies all the same, so 0.5 m covers its face
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Fainted);
    let mut r = go(&st, &[], &ports);
    assert!(
        r.state.has_status(p(1), FightStatus::Under),
        "{:?}",
        r.events
    );
    assert_eq!(r.state.bodies[&p(1)].body.breath_held_s, Some(3.0));
    // a trace of blood loss calls for a shock save, which holds: it wakes in water it can stand in
    r.state.bodies.get_mut(&p(1)).unwrap().blood_lost_l = 0.01;
    let r = go(&r.state, &[], &ports);
    assert!(!r.state.has_status(p(1), FightStatus::Fainted));
    assert_eq!(count(&r, Code::Surfaced, p(1)), 1, "{:?}", r.events);
    assert!(!r.state.has_status(p(1), FightStatus::Under));
    assert!(r.state.bodies[&p(1)].body.breath_held_s.is_none());
}

#[test]
fn a_fainted_body_brought_into_shallows_stops_drowning() {
    let ports = KernelPorts::new()
        .with_water(pool(0.0, 2.0))
        .with_water(pool(10.0, 0.2));
    let mut st = state(&[(0.0, 0.0), (30.0, 0.0)]);
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Fainted);
    let mut r = go(&st, &[], &ports);
    r = go(&r.state, &[], &ports);
    assert!(r.state.has_status(p(1), FightStatus::Under));
    assert_eq!(r.state.bodies[&p(1)].body.breath_held_s, Some(6.0));
    r.state.arena.pos.insert(p(1), Xy::new(10.0, 0.0));
    let r = go(&r.state, &[], &ports);
    assert_eq!(count(&r, Code::Surfaced, p(1)), 1, "{:?}", r.events);
    assert!(
        !r.state.has_status(p(1), FightStatus::Under)
            && r.state.has_status(p(1), FightStatus::Fainted)
    );
    assert!(r.state.bodies[&p(1)].body.breath_held_s.is_none());
}

#[test]
fn standing_up_ends_a_shove_under_only_where_the_head_stands_out() {
    for (depth, out) in [(0.5, true), (2.5, false)] {
        let ports = KernelPorts::new().with_water(pool(0.0, depth));
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.status
            .entry(p(1))
            .or_default()
            .insert(FightStatus::Under);
        st.bodies.get_mut(&p(1)).unwrap().conditions.insert(
            ck(cond::PRONE),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
        // lying there awake it stays under
        assert!(
            go(&st, &[], &ports)
                .state
                .has_status(p(1), FightStatus::Under),
            "{depth} m"
        );
        let r = go(&st, &[(p(1), MoveKind::Stand, None)], &ports);
        assert_eq!(count(&r, Code::StoodUp, p(1)), 1);
        assert_eq!(
            count(&r, Code::Surfaced, p(1)),
            usize::from(out),
            "{depth} m: {:?}",
            r.events
        );
        assert_eq!(
            r.state.has_status(p(1), FightStatus::Under),
            !out,
            "{depth} m"
        );
    }
}

#[test]
fn water_of_the_body_env_alone_lets_a_fighter_surface() {
    // no water map: the whole scene stands in the water of the body env, for the moves' gate too
    let ports = KernelPorts::new();
    for (depth, k) in [(2.5, MoveKind::Float), (0.5, MoveKind::Stand)] {
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.env.body.depth_m = Some(depth);
        st.status
            .entry(p(1))
            .or_default()
            .insert(FightStatus::Under);
        if k == MoveKind::Stand {
            st.bodies.get_mut(&p(1)).unwrap().conditions.insert(
                ck(cond::PRONE),
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
        }
        let r = go(&st, &[(p(1), k, None)], &ports);
        assert_eq!(count(&r, Code::NoOption, p(1)), 0, "{k:?}: {:?}", r.events);
        assert_eq!(count(&r, Code::Surfaced, p(1)), 1, "{k:?}: {:?}", r.events);
        let r = go(&r.state, &[], &ports);
        assert!(
            !r.state.has_status(p(1), FightStatus::Under)
                && r.state.bodies[&p(1)].body.breath_held_s.is_none(),
            "{k:?}"
        );
    }
}

#[test]
fn a_held_shock_save_does_not_wake_a_choked_out_captive() {
    let ports = KernelPorts::new();
    let mut st = state(&[(0.0, 0.0), (0.5, 0.0)]);
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Fainted);
    st.grabbed.insert(
        p(2),
        Grab {
            target: p(1),
            what: GrabWhat::Body,
            item: None,
        },
    );
    let s = st.bodies.get_mut(&p(1)).unwrap();
    for k in [cond::FAINTED, cond::PRONE] {
        s.conditions.insert(
            ck(k),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    }
    // a trace of blood loss calls for a shock save, which holds
    s.blood_lost_l = 0.01;
    s.body.breath_held_s = Some(20.0);
    s.body.choke_out_s = Some(0.0);
    let r = go(&st, &[(p(2), MoveKind::Keep, Some(p(1)))], &ports);
    assert_eq!(count(&r, Code::Choked, p(2)), 1, "{:?}", r.events);
    assert!(r.state.has_status(p(1), FightStatus::Fainted));
    assert_eq!(
        (count(&r, Code::Shock, p(1)), count(&r, Code::Fainted, p(1))),
        (0, 0),
        "{:?}",
        r.events
    );
}

#[test]
fn a_held_shock_save_does_not_wake_a_fighter_who_fainted_under_water() {
    let ports = KernelPorts::new().with_water(pool(0.0, 2.5));
    let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Under);
    let s = st.bodies.get_mut(&p(1)).unwrap();
    // a trace of blood loss calls for a shock save every moment, which holds
    s.blood_lost_l = 0.01;
    // one moment short of the hypoxic faint: a 60 s breath and 30 s past it
    s.body.breath_held_s = Some(87.0);
    let mut r = go(&st, &[], &ports);
    assert_eq!(count(&r, Code::Fainted, p(1)), 1, "{:?}", r.events);
    for i in 0..30 {
        assert!(
            r.state.bodies[&p(1)].blood_lost_l > 0.0
                && !r.state.has_status(p(1), FightStatus::Drowned),
            "moment {i}"
        );
        r = go(&r.state, &[], &ports);
        assert!(r.state.has_status(p(1), FightStatus::Fainted), "moment {i}");
        assert_eq!(
            (count(&r, Code::Shock, p(1)), count(&r, Code::Fainted, p(1))),
            (0, 0),
            "moment {i}: {:?}",
            r.events
        );
    }
    // out from 90 s on, it drowns at 180 s, as without the wound
    assert!(
        r.state.has_status(p(1), FightStatus::Drowned),
        "{:?}",
        r.events
    );
}

#[test]
fn a_held_shock_save_ends_a_faint_only_when_nothing_else_keeps_the_body_out() {
    // the stub's shock save holds; it reads the body before the body step of the moment
    let ports = StubPorts::default();
    let core = |c: f64| BodyState {
        core_c: Some(c),
        ..BodyState::default()
    };
    let breath = |s: f64| BodyState {
        breath_held_s: Some(s),
        ..BodyState::default()
    };
    let cases = [
        (BodyState::default(), true),
        (core(HEAT_FAINT_C), false),
        (core(HEAT_FAINT_C - 0.1), true),
        (core(FAINT_CORE_C), true),
        (core(FAINT_CORE_C - 0.1), false),
        (breath(HYPOXIC_FAINT_S - 1.0), true),
        (breath(HYPOXIC_FAINT_S), false),
    ];
    for (body, wakes) in cases {
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.status
            .entry(p(1))
            .or_default()
            .insert(FightStatus::Fainted);
        let s = st.bodies.get_mut(&p(1)).unwrap();
        s.blood_lost_l = 0.01;
        s.body = body.clone();
        let r = go(&st, &[], &ports);
        assert_eq!(
            r.state.has_status(p(1), FightStatus::Fainted),
            !wakes,
            "{body:?}"
        );
        assert_eq!(
            count(&r, Code::Shock, p(1)),
            usize::from(wakes),
            "{body:?}: {:?}",
            r.events
        );
    }
}

#[test]
fn a_held_shock_save_does_not_wake_a_body_its_blood_loss_keeps_out() {
    let ports = KernelPorts::new();
    let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    // fainted while still awake, then 42 % of the blood and no open wound: unconscious, while about one shock
    // save in ten still holds
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Fainted);
    let s = st.bodies.get_mut(&p(1)).unwrap();
    s.blood_lost_l = 0.42 * we_checks::body_ref::blood_volume_l(&kernel_actor(s).unwrap().body);
    assert_eq!(
        ports.vital_status(&st.bodies[&p(1)]).value(),
        Some(VitalStatus::Unconscious)
    );
    let mut held_while_out = 0;
    for seed in 0..4 {
        let ctx = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
        let (mut now, mut collapsed) = (st.clone(), 0);
        for i in 0..100 {
            let was_out = now.has_status(p(1), FightStatus::Fainted);
            // the save this moment makes, by its own key
            let cx = Cx {
                p: &ports,
                ctx: &ctx,
                m: now.moment,
            };
            let save = ports
                .save_shock(&now.bodies[&p(1)], cx.key(("shock", now.moment, p(1))))
                .value();
            held_while_out += usize::from(was_out && save == Some(ShockEffect::Holds));
            let r = go_seed(&now, &[], &ports, seed);
            collapsed += count(&r, Code::Collapsed, p(1));
            assert_eq!(
                count(&r, Code::Shock, p(1)),
                0,
                "seed {seed}, moment {i}: {:?}",
                r.events
            );
            assert!(
                !was_out || r.state.has_status(p(1), FightStatus::Fainted),
                "seed {seed}, moment {i}"
            );
            now = r.state;
        }
        assert_eq!(
            collapsed, 0,
            "seed {seed}: his fall was told when he fainted"
        );
    }
    assert!(held_while_out > 0, "no save held: the test shows nothing");
}

#[test]
fn a_body_out_without_a_faint_tells_no_fall_by_a_failed_shock_save() {
    let ports = KernelPorts::new();
    // blood share, `unconscious` condition, out before the first moment
    let cases = [
        (0.45, false, true),
        (0.10, true, true),
        (0.35, true, true),
        (0.35, false, false),
    ];
    for (share, cond_out, out) in cases {
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        let s = st.bodies.get_mut(&p(1)).unwrap();
        s.blood_lost_l =
            share * we_checks::body_ref::blood_volume_l(&kernel_actor(s).unwrap().body);
        if cond_out {
            s.conditions.insert(
                ck(cond::UNCONSCIOUS),
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
        }
        let (mut failed, mut falls) = (0, 0);
        for seed in 0..10 {
            let ctx = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
            let mut now = st.clone();
            for i in 0..30 {
                let cx = Cx {
                    p: &ports,
                    ctx: &ctx,
                    m: now.moment,
                };
                let save = ports
                    .save_shock(&now.bodies[&p(1)], cx.key(("shock", now.moment, p(1))))
                    .value();
                failed += usize::from(matches!(
                    save,
                    Some(ShockEffect::Faint | ShockEffect::Collapse)
                ));
                let r = go_seed(&now, &[], &ports, seed);
                falls += fallen(&r.events).len();
                assert!(
                    !out || count(&r, Code::Shock, p(1)) == 0,
                    "share {share}, seed {seed}, moment {i}: {:?}",
                    r.events
                );
                now = r.state;
            }
        }
        assert!(
            failed > 0,
            "share {share}: no save failed, the test shows nothing"
        );
        assert_eq!(
            falls == 0,
            out,
            "share {share}, unconscious {cond_out}: {falls} falls"
        );
    }
}

#[test]
fn a_held_shock_save_ends_the_shock_faint_of_a_world_body() {
    // the sync gives an unconscious world body the `unconscious` condition, in a faint from shock too
    let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Fainted);
    let s = st.bodies.get_mut(&p(1)).unwrap();
    s.blood_lost_l = 0.01;
    for c in [cond::FAINTED, cond::UNCONSCIOUS] {
        s.conditions.insert(
            ck(c),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    }
    let r = go(&st, &[], &StubPorts::default());
    assert_eq!(count(&r, Code::Shock, p(1)), 1, "{:?}", r.events);
    assert!(!fainted(&r.state, p(1)));
}

#[test]
fn a_grab_of_another_body_tells_the_world_the_old_hold_ended() {
    // 2 has no strength to break free by itself
    let ports = StubPorts {
        grip_kg: [(p(2), 0.0)].into(),
        ..StubPorts::default()
    };
    let mut st = state(&[(0.0, 0.0), (0.5, 0.0), (0.0, 0.5)]);
    st.gear.insert(
        p(1),
        Gear {
            hands: vec![None, None],
            worn: vec![],
            carried: vec![],
        },
    );
    st.grabbed.insert(
        p(1),
        Grab {
            target: p(2),
            what: GrabWhat::Body,
            item: None,
        },
    );
    let grabs = |target: u64| -> Vec<Effect> {
        let r = go(&st, &[(p(1), MoveKind::Grab, Some(p(target)))], &ports);
        assert_eq!(
            r.state.grabbed.get(&p(1)).map(|g| g.target),
            Some(p(target)),
            "{:?}",
            r.events
        );
        r.effects
            .into_iter()
            .filter(|e| matches!(e, Effect::Grab { .. }))
            .collect()
    };
    let of = |target: u64, on: bool| Effect::Grab {
        who: p(1),
        target: p(target),
        on,
    };
    assert_eq!(grabs(3), vec![of(2, false), of(3, true)]);
    // a new grab of the same body ends nothing
    assert_eq!(grabs(2), vec![of(2, true)]);
}

#[test]
fn no_move_brings_up_a_head_the_world_body_holds_under() {
    for (depth, k) in [(2.5, MoveKind::Float), (0.5, MoveKind::Stand)] {
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.status
            .entry(p(1))
            .or_default()
            .insert(FightStatus::Under);
        if k == MoveKind::Stand {
            st.bodies.get_mut(&p(1)).unwrap().conditions.insert(
                ck(cond::PRONE),
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
        }
        let ports = || KernelPorts::new().with_water(pool(0.0, depth));
        for (ports, up) in [(ports(), 1), (ports().with_water_breath_elsewhere(p(1)), 0)] {
            let r = go(&st, &[(p(1), k, None)], &ports);
            assert_eq!(count(&r, Code::NoOption, p(1)), 0, "{k:?}: {:?}", r.events);
            assert_eq!(count(&r, Code::Surfaced, p(1)), up, "{k:?}: {:?}", r.events);
            assert_eq!(
                r.state.has_status(p(1), FightStatus::Under),
                up == 0,
                "{k:?}"
            );
        }
    }
}

#[test]
fn one_who_is_out_already_does_not_faint_again() {
    for (eff, code) in [
        (ShockEffect::Faint, Code::Fainted),
        (ShockEffect::Collapse, Code::Collapsed),
    ] {
        // the shock save fails in every moment
        let ports = StubPorts {
            shock: [(p(1), eff)].into(),
            ..StubPorts::default()
        };
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.bodies.get_mut(&p(1)).unwrap().blood_lost_l = 0.01;
        let mut r = go(&st, &[], &ports);
        assert_eq!(count(&r, code, p(1)), 1, "{:?}", r.events);
        for i in 0..3 {
            r = go(&r.state, &[], &ports);
            assert!(r.state.has_status(p(1), FightStatus::Fainted), "moment {i}");
            assert_eq!(count(&r, code, p(1)), 0, "moment {i}: {:?}", r.events);
        }
    }
}

#[test]
fn a_death_after_the_fear_phase_counts_for_one_who_had_collapsed_before_it() {
    let ports = KernelPorts::new();
    let mut st = state(&[(0.0, 0.0), (0.5, 0.0)]);
    // 35 % of the blood: conscious, but the shock save mostly fails (phase 5)
    let s = st.bodies.get_mut(&p(1)).unwrap();
    s.blood_lost_l = 0.35 * we_checks::body_ref::blood_volume_l(&kernel_actor(s).unwrap().body);
    // wherever the shove takes him he goes off the edge (phase 9), and a fall on the head kills
    st.arena
        .places
        .insert(ZoneId(1), place(FightPlaceKind::Edge, 50.0, Some(20.0)));
    let (mut died, mut lived) = (0, 0);
    for seed in 0..400 {
        let r = go_seed(&st, &[(p(2), MoveKind::Shove, Some(p(1)))], &ports, seed);
        if count(&r, Code::Collapsed, p(1)) == 0 {
            continue;
        }
        if count(&r, Code::Died, p(1)) == 1 {
            died += 1;
            assert_eq!(r.fell_late, [p(1)].into(), "seed {seed}: {:?}", r.events);
        } else {
            lived += 1;
            assert!(
                r.fell_late.is_empty(),
                "seed {seed}: the fear phase saw the collapse: {:?}",
                r.events
            );
        }
    }
    assert!(died > 0 && lived > 0, "died {died}, lived {lived}");
}

#[test]
fn a_water_place_of_unknown_depth_is_a_gap_of_the_body_step() {
    let ports = KernelPorts::new();
    let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    st.arena
        .places
        .insert(ZoneId(7), place(FightPlaceKind::Water, 1.0, None));
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Fainted);
    let gaps = |r: &MomentResult| -> Vec<(Option<ActorId>, serde_json::Value)> {
        r.events
            .iter()
            .filter(|e| e.data.get().get("what") == Some(&json!("fight.water.depth_m")))
            .map(|e| (e.actor, e.data.get()["about"].clone()))
            .collect()
    };
    // only for the one who lies in the water, in every moment
    let mut r = go(&st, &[], &ports);
    assert_eq!(gaps(&r), vec![(Some(p(1)), json!(ZoneId(7).to_string()))]);
    r = go(&r.state, &[], &ports);
    assert_eq!(gaps(&r).len(), 1, "{:?}", r.events);
    // who was under when he came there is still under, with the breath he held
    let mut under = st.clone();
    under
        .status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Under);
    let body = &mut under.bodies.get_mut(&p(1)).unwrap().body;
    (body.immersed_s, body.breath_held_s) = (Some(9.0), Some(6.0));
    let r = go(&under, &[], &ports);
    assert!(
        r.state.has_status(p(1), FightStatus::Under) && count(&r, Code::Surfaced, p(1)) == 0,
        "{:?}",
        r.events
    );
    assert_eq!(r.state.bodies[&p(1)].body, under.bodies[&p(1)].body);
    // a depth from the body env or from the water map is no gap, and he sinks
    let mut deep = st.clone();
    deep.env.body.depth_m = Some(2.5);
    for (st, ports) in [
        (&deep, KernelPorts::new()),
        (&st, KernelPorts::new().with_water(pool(0.0, 2.5))),
    ] {
        let r = go(st, &[], &ports);
        assert!(gaps(&r).is_empty(), "{:?}", r.events);
        assert!(
            r.state.has_status(p(1), FightStatus::Under),
            "{:?}",
            r.events
        );
    }
}

#[test]
fn a_diver_who_came_up_by_a_move_dives_with_a_new_breath() {
    let ports = KernelPorts::new().with_water(pool(0.0, 2.5));
    let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Under);
    let body = &mut st.bodies.get_mut(&p(1)).unwrap().body;
    body.breath_held_s = Some(27.0);
    body.aspirated = true;
    body.sank_unconscious = true;
    let r = go(&st, &[(p(1), MoveKind::Float, None)], &ports);
    assert_eq!(count(&r, Code::Surfaced, p(1)), 1, "{:?}", r.events);
    let up = &r.state.bodies[&p(1)].body;
    assert!(
        up.breath_held_s.is_none() && !up.aspirated && !up.sank_unconscious,
        "{up:?}"
    );
    // the ops tell the same
    let mut replayed = st.clone();
    crate::ops::apply(&mut replayed, &r.ops, &ports);
    assert_eq!(replayed.bodies, r.state.bodies);
    let r = go(&r.state, &[(p(1), MoveKind::Dive, None)], &ports);
    assert_eq!(count(&r, Code::Dived, p(1)), 1, "{:?}", r.events);
    let down = &r.state.bodies[&p(1)].body;
    assert!(
        down.breath_held_s == Some(3.0) && !down.sank_unconscious,
        "{down:?}"
    );
    assert_eq!(count(&r, Code::Aspirated, p(1)), 0, "{:?}", r.events);
}

#[test]
fn a_float_move_brings_a_diver_up() {
    let ports = KernelPorts::new().with_water(pool(0.0, 2.5));
    let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
    st.status
        .entry(p(1))
        .or_default()
        .insert(FightStatus::Under);
    // without a move the diver stays down
    let idle = go(&st, &[], &ports);
    assert_eq!(count(&idle, Code::Surfaced, p(1)), 0);
    assert!(idle.state.has_status(p(1), FightStatus::Under));
    let r = go(&st, &[(p(1), MoveKind::Float, None)], &ports);
    assert_eq!(count(&r, Code::Surfaced, p(1)), 1, "{:?}", r.events);
    assert!(!r.state.has_status(p(1), FightStatus::Under));
    let r = go(&r.state, &[], &ports);
    assert!(
        r.state.bodies[&p(1)].body.breath_held_s.is_none(),
        "it breathes again"
    );
}
