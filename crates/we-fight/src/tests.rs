//! Spec test cases of s10 8 (Fight 29-38) plus invariants and determinism.

use crate::catalog::MoveKind;
use crate::codes::{Code, ForcedVerb};
use crate::controller::{choose_moves, DefaultController, FightController};
use crate::ctx::{Cx, FightCtx};
use crate::kernel::KernelPorts;
use crate::ops::{apply, ck, cond, Op};
use crate::outcome::outcome;
use crate::resolve::{resolve_moment, MomentResult};
use crate::stub::{fight_state, sheet, StubPorts};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::TargetRef;
use we_contracts::body::BodyEnv;
use we_contracts::effect::Effect;
use we_contracts::fight::*;
use we_contracts::keys::{ItemId, SideId, SpeciesId, WeaponKey, WoundId, ZoneId};
use we_contracts::scales::*;
use we_core::geo::Xy;
use we_core::id::{ActorId, CreatureId, PersonId, WorldSeed};
use we_core::rng::Stream;
use we_core::units::Compass;

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

/// A cut on the left arm of a fighter, bleeding 40 ml/min.
fn cut_arm(st: &mut FightState, a: ActorId) {
    let mut w = we_contracts::body::Wound::new(
        WoundId(1),
        Some(BodyPart::LeftArm),
        WoundKind::Cut,
        2,
        we_core::time::Instant::at_minute(0),
    );
    w.bleed_ml_min = 40.0;
    st.bodies.get_mut(&a).unwrap().wounds.push(w);
}

/// `fight_state` of persons at points (x, y) on sides.
fn state(rows: &[(u64, f64, f64, u64)]) -> FightState {
    fight_state(
        &rows
            .iter()
            .map(|(n, x, y, s)| (p(*n), Xy::new(*x, *y), SideId(*s)))
            .collect::<Vec<_>>(),
    )
}

/// The place of a body-environment step with nothing but the body env.
fn pe(e: &BodyEnv) -> PlaceEnv {
    PlaceEnv {
        body_env: e.clone(),
        ..PlaceEnv::default()
    }
}

fn place(st: &mut FightState, z: u64, x: f64, y: f64, r: f64, kind: FightPlaceKind) -> ZoneId {
    let id = ZoneId(z);
    st.arena.places.insert(
        id,
        FightPlace {
            pos: Xy::new(x, y),
            r_m: r,
            kind,
            beyond: None,
            drop_m: None,
            line: None,
            line_side: None,
            surface: None,
        },
    );
    id
}

/// The state with a 0.25 m body radius on the arena.
fn with_r(mut st: FightState) -> FightState {
    st.arena.body_r_m = Some(0.25);
    st
}

fn mv(a: ActorId, k: MoveKind, t: Option<TargetRef>, kind: TargetKind) -> (ActorId, Move) {
    (
        a,
        Move {
            actor: a,
            key: k.move_key(),
            target: t,
            target_kind: kind,
        },
    )
}

fn at(a: ActorId) -> Option<TargetRef> {
    Some(TargetRef::Actor(a))
}

fn ctx<'a>() -> FightCtx<'a> {
    FightCtx::new(Stream::root(WorldSeed(7)), 3.0)
}

fn run(
    st: &FightState,
    moves: Vec<(ActorId, Move)>,
    ports: &StubPorts,
    c: &FightCtx<'_>,
) -> MomentResult {
    resolve_moment(st, &moves.into_iter().collect(), c, ports).expect("resolves")
}

fn has(r: &MomentResult, code: Code, actor: Option<ActorId>) -> usize {
    r.events
        .iter()
        .filter(|e| e.code.as_str() == code.key() && (actor.is_none() || e.actor == actor))
        .count()
}

fn cx<'a>(ports: &'a StubPorts, c: &'a FightCtx<'a>, m: u32) -> Cx<'a> {
    Cx {
        p: ports,
        ctx: c,
        m,
    }
}

#[test]
fn mutual_rear_strikes_both_land() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(1), p(2)), RelRaw::Rear);
    ports.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let c = ctx();
    let r = run(
        &st,
        vec![
            mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy),
            mv(p(2), MoveKind::Strike, at(p(1)), TargetKind::Enemy),
        ],
        &ports,
        &c,
    );
    assert_eq!(r.state.bodies[&p(1)].wounds.len(), 1);
    assert_eq!(r.state.bodies[&p(2)].wounds.len(), 1);
    assert_eq!(r.state.moment, 1);
    assert_eq!(r.state.time_s, 3.0);
    assert_eq!(has(&r, Code::Hit, None), 2);
    assert_eq!(
        r.effects
            .iter()
            .filter(|e| matches!(e, Effect::Wound { .. }))
            .count(),
        2
    );
    // rear, unnoticed: no defense, aware false
    let hit = r.events.iter().find(|e| e.code.as_str() == "hit").unwrap();
    assert_eq!(hit.data.get()["aware"], serde_json::json!(false));
    assert!(hit.data.get()["defense"].is_null());
}

/// REQ-BODY-10: the world's body gets the wound under the id it has on the fight's sheet.
#[test]
fn a_wound_effect_carries_the_id_of_the_wound_on_the_sheet() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let ports = StubPorts {
        sectors: [((p(2), p(1)), RelRaw::Rear)].into(),
        ..StubPorts::default()
    };
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)],
        &ports,
        &ctx(),
    );
    let on_sheet: Vec<Option<WoundId>> = r.state.bodies[&p(2)]
        .wounds
        .iter()
        .map(|w| Some(w.id))
        .collect();
    let sent: Vec<Option<WoundId>> = r
        .effects
        .iter()
        .filter_map(|e| match e {
            Effect::Wound { who, wound } if *who == p(2) => Some(wound.id),
            _ => None,
        })
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent, on_sheet);
}

#[test]
fn unconscious_chooser_no_hit() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st.bodies.get_mut(&p(1)).unwrap().conditions.insert(
        ck("ko"),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let ports = StubPorts::default();
    let c = ctx();
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::Chosen, Some(p(1))), 1);
    assert_eq!(has(&r, Code::Forced, Some(p(1))), 1);
    assert_eq!(has(&r, Code::Hit, None), 0);
    assert!(r.state.bodies[&p(2)].wounds.is_empty());
}

#[test]
fn two_on_one_place() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.0, 2.0, 1), (9, 50.0, 50.0, 2)]);
    let z = place(&mut st, 1, 0.0, 1.0, 0.3, FightPlaceKind::Ground);
    let ports = StubPorts::default();
    let c = ctx();
    let t = Some(TargetRef::Zone(z));
    let r = run(
        &st,
        vec![
            mv(p(1), MoveKind::Step, t.clone(), TargetKind::Place),
            mv(p(2), MoveKind::Step, t, TargetKind::Place),
        ],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::Step, None), 1);
    assert_eq!(has(&r, Code::StepLost, None), 1);
}

#[test]
fn same_seed_same_result_and_order_free() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2), (3, 0.0, 0.6, 1)]);
    let ports = StubPorts::default();
    let c = ctx();
    let a = vec![
        mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy),
        mv(p(2), MoveKind::Strike, at(p(3)), TargetKind::Enemy),
        mv(p(3), MoveKind::Hold, None, TargetKind::None),
    ];
    let mut b = a.clone();
    b.reverse();
    let r1 = run(&st, a, &ports, &c);
    let r2 = run(&st, b, &ports, &c);
    assert_eq!(r1, r2);
}

#[test]
fn fear_panic_forces_flee_next_moment() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    place(&mut st, 1, -100.0, 0.0, 1.0, FightPlaceKind::Exit);
    let mut ports = StubPorts::default();
    ports.morale.insert(
        p(1),
        MoraleResult {
            effect: FearState::Panic,
            until_s: Some(9.0),
        },
    );
    let c = ctx();
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Hold, None, TargetKind::None)],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::Panic, Some(p(1))), 1);
    assert!(r.state.has_status(p(1), FightStatus::Panic));
    let r2 = run(
        &r.state,
        vec![mv(p(1), MoveKind::Hold, None, TargetKind::None)],
        &ports,
        &c,
    );
    let f = r2
        .events
        .iter()
        .find(|e| e.code.as_str() == "forced" && e.actor == Some(p(1)))
        .expect("forced flee");
    assert_eq!(f.data.get()["verb"], serde_json::json!("flee"));
    assert!(r2.state.arena.pos[&p(1)].x < 0.0, "ran toward the exit");
}

#[test]
fn escape_rule_matrix() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let exit = place(&mut st, 1, -200.0, 0.0, 1.0, FightPlaceKind::Exit);
    let ports = StubPorts::default();
    let blind = |_: ActorId, _: ActorId| false;
    let seen = |_: ActorId, _: ActorId| true;
    let flee = mv(
        p(1),
        MoveKind::Flee,
        Some(TargetRef::Zone(exit)),
        TargetKind::Place,
    );
    // gone after by one who has him in view -> not fled
    let c2 = ctx().with_percepts(&seen);
    let r = run(
        &st,
        vec![
            flee.clone(),
            mv(p(2), MoveKind::Strike, at(p(1)), TargetKind::Enemy),
        ],
        &ports,
        &c2,
    );
    assert!(!r.state.has_status(p(1), FightStatus::Fled));
    // unchased and unseen -> fled in the first moment, but not Out (exit far)
    let c = ctx().with_percepts(&blind);
    let r = run(&st, vec![flee.clone()], &ports, &c);
    assert!(r.state.has_status(p(1), FightStatus::Fled));
    assert!(!r.state.has_status(p(1), FightStatus::Out));
    // unchased but seen -> not fled
    let r = run(&st, vec![flee.clone()], &ports, &c2);
    assert!(!r.state.has_status(p(1), FightStatus::Fled));
    // exit within reach -> fled and out
    let mut st2 = st.clone();
    st2.arena.places.get_mut(&exit).unwrap().pos = Xy::new(-5.0, 0.0);
    let r = run(&st2, vec![flee], &ports, &c2);
    assert!(
        r.state.has_status(p(1), FightStatus::Fled) && r.state.has_status(p(1), FightStatus::Out)
    );
    // the leaver was in reach of p2 -> a free strike
    assert_eq!(has(&r, Code::FreeStrike, Some(p(2))), 1);
}

#[test]
fn escape_rule_without_percepts_uses_attention() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 10.0, 0.0, 2)]);
    let exit = place(&mut st, 1, -200.0, 0.0, 1.0, FightPlaceKind::Exit);
    let mut ports = StubPorts::default();
    let c = ctx();
    let flee = mv(
        p(1),
        MoveKind::Flee,
        Some(TargetRef::Zone(exit)),
        TargetKind::Place,
    );
    let r = run(&st, vec![flee.clone()], &ports, &c);
    assert!(
        !r.state.has_status(p(1), FightStatus::Fled),
        "seen by attention"
    );
    ports.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let r = run(&st, vec![flee], &ports, &c);
    assert!(
        r.state.has_status(p(1), FightStatus::Fled),
        "behind the enemy: unseen"
    );
    assert_eq!(has(&r, Code::Gap, None), 0);
}

#[test]
fn strike_cases() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 3.0, 0.0, 2)]);
    let ports = StubPorts::default();
    let c = ctx();
    let s = &st;
    let cxx = cx(&ports, &c, 0);
    let mut b = BTreeMap::new();
    let out = crate::strike::strike(&cxx, s, p(1), p(2), &mut b, false);
    assert_eq!(out[0].code(), Some(Code::OutOfReach));
    // front, noticed -> dodge, no hit
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let out = crate::strike::strike(&cxx, &st, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(out.last().unwrap().code(), Some(Code::Dodged));
    // no reaction left -> hit
    let mut b = BTreeMap::new();
    b.insert(
        p(2),
        TurnBudget {
            action: 1,
            reaction: 0,
            move_m: 1.0,
        },
    );
    let out = crate::strike::strike(&cxx, &st, p(1), p(2), &mut b, false);
    assert_eq!(out[0].code(), Some(Code::Hit));
    // percept predicate overrides attention: unseen in front -> no defense
    let blind = |_: ActorId, _: ActorId| false;
    let c2 = ctx().with_percepts(&blind);
    let cx2 = cx(&ports, &c2, 0);
    let out = crate::strike::strike(&cx2, &st, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(out[0].code(), Some(Code::Hit));
    assert_eq!(out[0].event.data.get()["aware"], serde_json::json!(false));
    // deterministic per dice
    let again = crate::strike::strike(&cx2, &st, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(out, again);
    // a sword in hand gives a parry
    let mut st3 = st.clone();
    st3.items.insert(
        ItemId(5),
        FightItem {
            kind: FightItemKind::Weapon,
            weapon: Some(WeaponKey::new("sword").unwrap()),
            mass_kg: 2.0,
            width_m: None,
            pos: None,
            wet_mass_kg: None,
            consumed: true,
            sharp: false,
            edge: 1.0,
        },
    );
    st3.gear.get_mut(&p(2)).unwrap().hands[0] = Some(ItemId(5));
    let out = crate::strike::strike(&cxx, &st3, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(out.last().unwrap().code(), Some(Code::Parried));
}

#[test]
fn shove_three_on_one() {
    let st = state(&[
        (1, -0.5, 0.0, 1),
        (2, -0.5, 0.3, 1),
        (3, -0.5, -0.3, 1),
        (9, 0.0, 0.0, 2),
    ]);
    let ports = StubPorts {
        fixed_roll: Some(1),
        ..StubPorts::default()
    };
    let c = ctx();
    let moves: Vec<_> = [1, 2, 3]
        .iter()
        .map(|n| mv(p(*n), MoveKind::Shove, at(p(9)), TargetKind::Enemy))
        .collect();
    let r = run(&st, moves.clone(), &ports, &c);
    let x = r.state.arena.pos[&p(9)].x;
    let fa = 3.0 * 41.0 * crate::stub::G;
    let ft = 41.0 * crate::stub::G;
    let expect = crate::shove::displacement(fa - ft, 70.0, 1.0);
    assert!((x - expect).abs() < 1e-9, "{x} vs {expect}");
    assert_eq!(has(&r, Code::Pushed, Some(p(9))), 1);
    // order of pushers irrelevant
    let mut rev = moves.clone();
    rev.reverse();
    assert_eq!(run(&st, rev, &ports, &c).state, r.state);
    // one on one with equal force: held (no movement)
    let st1 = state(&[(1, -0.5, 0.0, 1), (9, 0.0, 0.0, 2)]);
    let mut weak = StubPorts::default();
    weak.grip_kg.insert(p(1), 30.0);
    let r = run(
        &st1,
        vec![mv(p(1), MoveKind::Shove, at(p(9)), TargetKind::Enemy)],
        &weak,
        &c,
    );
    assert_eq!(has(&r, Code::PushHeld, None), 1);
    assert_eq!(r.state.arena.pos[&p(9)], Xy::new(0.0, 0.0));
}

#[test]
fn shove_into_water_and_off_edge() {
    let mut st = state(&[
        (1, -0.5, 0.0, 1),
        (2, -0.5, 0.3, 1),
        (3, -0.5, -0.3, 1),
        (9, 0.0, 0.0, 2),
    ]);
    place(&mut st, 1, 5.7, 0.0, 3.0, FightPlaceKind::Water);
    let ports = StubPorts {
        fixed_roll: Some(1),
        water_x_min: Some(3.0),
        ..StubPorts::default()
    };
    let c = ctx();
    let moves: Vec<_> = [1, 2, 3]
        .iter()
        .map(|n| mv(p(*n), MoveKind::Shove, at(p(9)), TargetKind::Enemy))
        .collect();
    let r = run(&st, moves.clone(), &ports, &c);
    assert_eq!(has(&r, Code::IntoWater, Some(p(9))), 1);
    assert!(r.state.has_status(p(9), FightStatus::Under));
    // edge with a drop
    let mut st2 = state(&[
        (1, -0.5, 0.0, 1),
        (2, -0.5, 0.3, 1),
        (3, -0.5, -0.3, 1),
        (9, 0.0, 0.0, 2),
    ]);
    let z = place(&mut st2, 2, 5.7, 0.0, 3.0, FightPlaceKind::Edge);
    st2.arena.places.get_mut(&z).unwrap().drop_m = Some(4.0);
    st2.arena.places.get_mut(&z).unwrap().beyond = Some(Xy::new(12.0, 0.0));
    let ports2 = StubPorts {
        fixed_roll: Some(1),
        ..StubPorts::default()
    };
    let r = run(&st2, moves, &ports2, &c);
    assert_eq!(has(&r, Code::OffEdge, Some(p(9))), 1);
    assert_eq!(r.state.arena.pos[&p(9)], Xy::new(12.0, 0.0));
    assert!(crate::predicates::prone(&r.state, p(9)));
    assert_eq!(r.state.bodies[&p(9)].wounds.len(), 1);
}

/// FightPlace.surface (requests/we-fight.md item 3, round 4): an edge fall lands on the place's own
/// surface, and a place without one lands on dry ground.
#[test]
fn edge_fall_lands_on_the_place_surface() {
    let moves: Vec<_> = [1, 2, 3]
        .iter()
        .map(|n| mv(p(*n), MoveKind::Shove, at(p(9)), TargetKind::Enemy))
        .collect();
    let ports = StubPorts {
        fixed_roll: Some(1),
        ..StubPorts::default()
    };
    let c = ctx();
    let landed_on = |surface: Option<Surface>| {
        let mut st = state(&[
            (1, -0.5, 0.0, 1),
            (2, -0.5, 0.3, 1),
            (3, -0.5, -0.3, 1),
            (9, 0.0, 0.0, 2),
        ]);
        let z = place(&mut st, 2, 5.7, 0.0, 3.0, FightPlaceKind::Edge);
        let pl = st.arena.places.get_mut(&z).unwrap();
        pl.drop_m = Some(4.0);
        pl.beyond = Some(Xy::new(12.0, 0.0));
        pl.surface = surface;
        let r = run(&st, moves.clone(), &ports, &c);
        let e = r
            .events
            .iter()
            .find(|e| e.code.as_str() == "off_edge")
            .expect("off edge");
        e.data.get()["surface"].clone()
    };
    assert_eq!(landed_on(Some(Surface::Snow)), serde_json::json!("snow"));
    assert_eq!(landed_on(None), serde_json::json!("dry"));
}

#[test]
fn hold_and_cover() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 2.0, 1.0, 2), (3, 2.0, 0.0, 2)]);
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let mut b = BTreeMap::new();
    let out = crate::defense::hold(&cxx, &st, p(3), &mut b);
    assert_eq!(b[&p(3)].reaction, 2);
    assert_eq!(b[&p(3)].action, 0);
    assert!(out[0]
        .ops
        .contains(&Op::Status(p(3), FightStatus::Holding, true)));
    // cover: e(0,0) c(2,1) w(2,0) -> c to y = 0, x < 2
    let r = run(
        &st,
        vec![mv(p(2), MoveKind::Cover, at(p(3)), TargetKind::AllyUp)],
        &ports,
        &c,
    );
    let pc = r.state.arena.pos[&p(2)];
    assert!(pc.y.abs() < 1e-9 && pc.x < 2.0, "{pc:?}");
    assert_eq!(r.state.covers.get(&p(3)), Some(&p(2)));
    // the enemy steps up to fist reach of the ward, with the coverer still on the line
    let mut st3 = r.state.clone();
    st3.arena.pos.insert(p(1), Xy::new(1.4, 0.0));
    let blow = mv(p(1), MoveKind::Strike, at(p(3)), TargetKind::Enemy);
    let struck = |r: &MomentResult| {
        r.events
            .iter()
            .find(|e| e.code.as_str() == Code::Dodged.key() && e.actor == Some(p(1)))
            .expect("a dodged blow")
            .target
            .clone()
    };
    // a cover lives one moment: not renewed, it is gone and the blow goes to the ward
    let r2 = run(&st3, vec![blow.clone()], &ports, &c);
    assert_eq!(has(&r2, Code::CoverTaken, None), 0);
    assert_eq!(struck(&r2), at(p(3)));
    assert!(r2.state.covers.is_empty(), "{:?}", r2.state.covers);
    // renewed, the cover takes the blow in the same moment (share 1)
    let r3 = run(
        &st3,
        vec![
            blow,
            mv(p(2), MoveKind::Cover, at(p(3)), TargetKind::AllyUp),
        ],
        &ports,
        &c,
    );
    assert_eq!(has(&r3, Code::CoverTaken, Some(p(2))), 1);
    assert_eq!(struck(&r3), at(p(2)));
    // the strike itself against a standing cover, the coverer without a reaction
    let cxx = cx(&ports, &c, 1);
    let mut nb = BTreeMap::new();
    nb.insert(
        p(2),
        TurnBudget {
            action: 1,
            reaction: 0,
            move_m: 0.0,
        },
    );
    let out = crate::strike::strike(&cxx, &st3, p(1), p(3), &mut nb, false);
    assert_eq!(out[0].code(), Some(Code::CoverTaken));
}

#[test]
fn rescue_drag_and_aid() {
    let mut st = state(&[
        (1, 2.0, 0.5, 1),
        (2, 2.0, -0.5, 1),
        (3, 2.0, 0.0, 1),
        (9, 40.0, 0.0, 2),
    ]);
    st.bodies.get_mut(&p(3)).unwrap().conditions.insert(
        ck(cond::PRONE),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    place(&mut st, 1, 0.0, 0.0, 0.5, FightPlaceKind::Ground);
    let ports = StubPorts {
        water_x_min: Some(1.0),
        ..StubPorts::default()
    };
    let c = ctx();
    let moves = vec![
        mv(p(1), MoveKind::Drag, at(p(3)), TargetKind::AllyDown),
        mv(p(2), MoveKind::Drag, at(p(3)), TargetKind::AllyDown),
    ];
    let r = run(&st, moves, &ports, &c);
    assert_eq!(
        has(&r, Code::Dragged, None),
        1,
        "{:?}",
        r.events.iter().map(|e| e.code.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(r.state.arena.pos[&p(3)], Xy::new(0.0, 0.0));
    assert_eq!(r.state.carried.len(), 2);
    // three carriers -> three assist/redundant events
    let mut st3 = st.clone();
    st3.bodies.insert(p(4), sheet(p(4)));
    st3.sides.insert(p(4), SideId(1));
    st3.arena.pos.insert(p(4), Xy::new(2.5, 0.0));
    st3.gear.insert(
        p(4),
        Gear {
            hands: vec![None, None],
            worn: vec![],
            carried: vec![],
        },
    );
    let moves: Vec<_> = [1, 2, 4]
        .iter()
        .map(|n| mv(p(*n), MoveKind::Drag, at(p(3)), TargetKind::AllyDown))
        .collect();
    let r = run(&st3, moves, &ports, &c);
    assert_eq!(
        has(&r, Code::DragAssist, None) + has(&r, Code::DragRedundant, None),
        3
    );
    // a far carrier fails
    let cxx = cx(&ports, &c, 0);
    let out = crate::rescue::drag(&cxx, &st, &[p(9)], p(3), ZoneId(1), &mut BTreeMap::new());
    assert_eq!(out[0].code(), Some(Code::DragFailed));
    // bandage needs the item; the consumed bandage disappears onto the wound
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Bandage, at(p(3)), TargetKind::AllyDown)],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::NoOption, Some(p(1))), 1);
    let mut st4 = st.clone();
    st4.items.insert(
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
    st4.gear.get_mut(&p(1)).unwrap().carried.push(ItemId(1));
    cut_arm(&mut st4, p(3));
    let r = run(
        &st4,
        vec![mv(p(1), MoveKind::Bandage, at(p(3)), TargetKind::AllyDown)],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::Aided, Some(p(1))), 1);
    assert!(!r.state.items.contains_key(&ItemId(1)));
}

#[test]
fn grapple_cases() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st.items.insert(
        ItemId(7),
        FightItem {
            kind: FightItemKind::Thing,
            weapon: None,
            mass_kg: 1.0,
            width_m: None,
            pos: Some(Xy::new(0.3, 0.0)),
            wet_mass_kg: None,
            consumed: true,
            sharp: false,
            edge: 1.0,
        },
    );
    let ports = StubPorts::default();
    let c = ctx();
    let r = run(
        &st,
        vec![mv(
            p(1),
            MoveKind::Grab,
            Some(TargetRef::Item(ItemId(7))),
            TargetKind::Item,
        )],
        &ports,
        &c,
    );
    assert!(r.state.gear[&p(1)].hands.contains(&Some(ItemId(7))));
    assert!(r.state.items[&ItemId(7)].pos.is_none());
    // wrest it back
    let r2 = run(
        &r.state,
        vec![mv(
            p(2),
            MoveKind::Wrest,
            Some(TargetRef::Item(ItemId(7))),
            TargetKind::Item,
        )],
        &ports,
        &c,
    );
    assert!(
        r2.state.gear[&p(2)].hands.contains(&Some(ItemId(7))),
        "{:?}",
        r2.events
            .iter()
            .map(|e| e.code.as_str())
            .collect::<Vec<_>>()
    );
    // helpless body grabbed without contest
    let mut st2 = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st2.bodies.get_mut(&p(2)).unwrap().conditions.insert(
        ck("ko"),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let r = run(
        &st2,
        vec![mv(p(1), MoveKind::Grab, at(p(2)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    assert_eq!(r.state.grabbed.get(&p(1)).map(|g| g.target), Some(p(2)));
    assert!(r.effects.contains(&Effect::Grab {
        who: p(1),
        target: p(2),
        on: true
    }));
    assert!(
        r.state.has_status(p(2), FightStatus::Grabbed),
        "a body hold sets FightStatus::Grabbed"
    );
    let mut released = r.state.clone();
    apply(&mut released, &[Op::Release(p(1), p(2))], &ports);
    assert!(
        !released.has_status(p(2), FightStatus::Grabbed),
        "the last hold ends the Grabbed status"
    );
    // escape from an unconscious holder -> released
    let mut st3 = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st3.grabbed.insert(
        p(1),
        Grab {
            target: p(2),
            what: GrabWhat::Body,
            item: None,
        },
    );
    st3.bodies.get_mut(&p(2)).unwrap().conditions.insert(
        ck(cond::GRABBED),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    st3.bodies.get_mut(&p(1)).unwrap().conditions.insert(
        ck("ko"),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let r = run(&st3, vec![], &ports, &c);
    assert!(r.state.grabbed.is_empty());
    assert_eq!(has(&r, Code::Released, Some(p(2))), 1);
    // release_far
    let mut st4 = st3.clone();
    st4.bodies.get_mut(&p(1)).unwrap().conditions.clear();
    st4.arena.pos.insert(p(2), Xy::new(5.0, 0.0));
    let cxx = cx(&ports, &c, 0);
    assert_eq!(crate::grapple::release_far(&cxx, &st4).len(), 1);
}

#[test]
fn fainted_side_stops() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    ports.shock.insert(p(2), ShockEffect::Faint);
    ports.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let c = ctx();
    let r = run(
        &st,
        vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)],
        &ports,
        &c,
    );
    assert_eq!(has(&r, Code::Fainted, Some(p(2))), 1);
    let cxx = cx(&ports, &c, 1);
    assert!(!crate::predicates::able(&cxx, &r.state, p(2)));
    match outcome(&cxx, &r.state, None) {
        Some(FightOutcome::End(e)) => {
            assert_eq!(e.reason, FightEndReason::Won);
            assert_eq!(e.holder, Some(SideId(1)));
        }
        o => panic!("{o:?}"),
    }
    // the faint becomes a forced collapse next moment
    let r2 = run(&r.state, vec![], &ports, &c);
    let f = r2
        .events
        .iter()
        .find(|e| e.code.as_str() == "forced")
        .unwrap();
    assert_eq!(f.data.get()["verb"], serde_json::json!("collapse"));
}

/// One call of the morale port: whose, with which stream, on which events.
struct MoraleCall {
    actor: ActorId,
    key: we_core::rng::Key128,
    codes: Vec<String>,
}

/// Ports wrapper that records what the resolver hands to the morale port.
struct MoraleProbe {
    inner: StubPorts,
    calls: std::cell::RefCell<Vec<MoraleCall>>,
}

macro_rules! delegate {
    ($($name:ident(&self $(, $a:ident: $t:ty)*) -> $r:ty;)*) => {
        $(fn $name(&self $(, $a: $t)*) -> $r { self.inner.$name($($a),*) })*
    };
}

impl FightPorts for MoraleProbe {
    delegate! {
        check(&self, sheet: &ActorSheet, skill: SkillId, rng: Stream, difficulty: Difficulty, tool: &we_contracts::simple::SimpleValue, env: &FightEnv, advantage: u32, disadvantage: u32, modifier: i32) -> we_core::gap::Known<CheckResult>;
        opposed(&self, active: &CheckResult, passive: &CheckResult) -> we_core::gap::Known<OpposedResult>;
        force_vs_force(&self, a: &ActorSheet, b: &ActorSheet, rng: Stream) -> we_core::gap::Known<ForceContest>;
        save_shock(&self, sheet: &ActorSheet, rng: Stream) -> we_core::gap::Known<ShockEffect>;
        capacities(&self, sheet: &ActorSheet) -> we_core::gap::Known<Capacities>;
        vital_status(&self, sheet: &ActorSheet) -> we_core::gap::Known<VitalStatus>;
        passive_attention(&self, observer: &ActorSheet, signal: &FightSignal, env: &FightEnv) -> we_core::gap::Known<AttentionResult>;
        effective_force_n(&self, sheet: &ActorSheet) -> we_core::gap::Known<f64>;
        start_turn(&self, sheet: &ActorSheet, round_s: f64) -> we_core::gap::Known<TurnBudget>;
        spend(&self, turn: &mut TurnBudget, what: TurnSpend, amount: f64) -> bool;
        stand_up(&self, sheet: &mut ActorSheet, turn: &mut TurnBudget, round_s: f64) -> we_core::gap::Known<()>;
        add_condition(&self, sheet: &mut ActorSheet, name: &we_contracts::keys::ConditionKey, until_s: Option<f64>, level: u8) -> ();
        remove_condition(&self, sheet: &mut ActorSheet, name: &we_contracts::keys::ConditionKey) -> ();
        weapon(&self, key: &WeaponKey) -> we_core::gap::Known<WeaponRecord>;
        strike_wound(&self, attacker: &ActorSheet, defender: &ActorSheet, spec: &StrikeSpec, rng: Stream, env: &FightEnv) -> we_core::gap::Known<StrikeResult>;
        aid(&self, helper: &ActorSheet, patient: &ActorSheet, kind: AidKind, rng: Stream) -> we_core::gap::Known<AidResult>;
        fall_wound(&self, sheet: &ActorSheet, height_m: f64, gravity_ms2: f64, surface: Surface, rng: Stream) -> we_core::gap::Known<Option<we_contracts::body::Wound>>;
        step_seconds(&self, kind: SceneKind) -> f64;
        duration_s(&self, key: &we_contracts::keys::DurationKey, sheet: &ActorSheet) -> we_core::gap::Known<f64>;
        drag_plan(&self, carriers: &[ActorSheet], load: &DragLoad, env: &FightEnv) -> we_core::gap::Known<DragResult>;
        hold(&self, sheet: &ActorSheet, what: &HoldWhat) -> we_core::gap::Known<f64>;
        water_at(&self, env: &FightEnv, pos: we_core::geo::Xy) -> Option<FightWater>;
        swim_speed_m_s(&self, sheet: &ActorSheet, w: &FightWater) -> we_core::gap::Known<f64>;
        head_under(&self, sheet: &ActorSheet, w: &FightWater, posture: Posture) -> we_core::gap::Known<bool>;
        move_speed_m_s(&self, sheet: &ActorSheet, mode: MoveMode) -> we_core::gap::Known<f64>;
        rel_angle(&self, arena: &FightArena, observer: ActorId, other: ActorId) -> Option<RelRaw>;
        distance(&self, arena: &FightArena, a: ActorId, b: ActorId) -> Option<f64>;
        env_advance(&self, sheet: &ActorSheet, place: &PlaceEnv, seconds: f64, rng: Stream, effort_met: f64) -> we_core::gap::Known<EnvStepResult>;
        species_can(&self, info: &CombatantInfo, action: &we_contracts::keys::MoveKey, age_years: f64) -> (bool, Option<we_contracts::actions::CodeKey>);
        natural_weapons(&self, info: &CombatantInfo, sheet: &ActorSheet) -> Vec<WeaponRecord>;
    }
    fn morale(
        &self,
        state: &FightState,
        actor: ActorId,
        events: &[FightEvent],
        rng: Stream,
    ) -> we_core::gap::Known<MoraleResult> {
        self.calls.borrow_mut().push(MoraleCall {
            actor,
            key: rng.key(),
            codes: events.iter().map(|e| e.code.as_str().to_string()).collect(),
        });
        self.inner.morale(state, actor, events, rng)
    }
}

mod props;

mod strikes_and_hunting;

mod choking_heat_and_drowning;

mod aid_morale_and_water;
