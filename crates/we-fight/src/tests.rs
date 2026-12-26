//! Spec test cases of s10 8 (Fight 29-38) plus invariants and determinism.

use crate::catalog::MoveKind;
use crate::codes::{Code, ForcedVerb};
use crate::controller::{choose_moves, DefaultController, FightController};
use crate::ctx::{Cx, FightCtx};
use crate::kernel::KernelPorts;
use crate::ops::{apply, cond, ck, Op};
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
    let mut w = we_contracts::body::Wound::new(WoundId(1), Some(BodyPart::LeftArm), WoundKind::Cut, 2, we_core::time::Instant::at_minute(0));
    w.bleed_ml_min = 40.0;
    st.bodies.get_mut(&a).unwrap().wounds.push(w);
}

/// `fight_state` of persons at points (x, y) on sides.
fn state(rows: &[(u64, f64, f64, u64)]) -> FightState {
    fight_state(&rows.iter().map(|(n, x, y, s)| (p(*n), Xy::new(*x, *y), SideId(*s))).collect::<Vec<_>>())
}

/// The place of a body-environment step with nothing but the body env.
fn pe(e: &BodyEnv) -> PlaceEnv {
    PlaceEnv { body_env: e.clone(), ..PlaceEnv::default() }
}

fn place(st: &mut FightState, z: u64, x: f64, y: f64, r: f64, kind: FightPlaceKind) -> ZoneId {
    let id = ZoneId(z);
    st.arena.places.insert(id, FightPlace { pos: Xy::new(x, y), r_m: r, kind, beyond: None, drop_m: None, line: None, line_side: None, surface: None });
    id
}

/// The state with a 0.25 m body radius on the arena.
fn with_r(mut st: FightState) -> FightState {
    st.arena.body_r_m = Some(0.25);
    st
}

fn mv(a: ActorId, k: MoveKind, t: Option<TargetRef>, kind: TargetKind) -> (ActorId, Move) {
    (a, Move { actor: a, key: k.move_key(), target: t, target_kind: kind })
}

fn at(a: ActorId) -> Option<TargetRef> {
    Some(TargetRef::Actor(a))
}

fn ctx<'a>() -> FightCtx<'a> {
    FightCtx::new(Stream::root(WorldSeed(7)), 3.0)
}

fn run(st: &FightState, moves: Vec<(ActorId, Move)>, ports: &StubPorts, c: &FightCtx<'_>) -> MomentResult {
    resolve_moment(st, &moves.into_iter().collect(), c, ports).expect("resolves")
}

fn has(r: &MomentResult, code: Code, actor: Option<ActorId>) -> usize {
    r.events.iter().filter(|e| e.code.as_str() == code.key() && (actor.is_none() || e.actor == actor)).count()
}

fn cx<'a>(ports: &'a StubPorts, c: &'a FightCtx<'a>, m: u32) -> Cx<'a> {
    Cx { p: ports, ctx: c, m }
}

#[test]
fn mutual_rear_strikes_both_land() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(1), p(2)), RelRaw::Rear);
    ports.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy), mv(p(2), MoveKind::Strike, at(p(1)), TargetKind::Enemy)], &ports, &c);
    assert_eq!(r.state.bodies[&p(1)].wounds.len(), 1);
    assert_eq!(r.state.bodies[&p(2)].wounds.len(), 1);
    assert_eq!(r.state.moment, 1);
    assert_eq!(r.state.time_s, 3.0);
    assert_eq!(has(&r, Code::Hit, None), 2);
    assert_eq!(r.effects.iter().filter(|e| matches!(e, Effect::Wound { .. })).count(), 2);
    // rear, unnoticed: no defense, aware false
    let hit = r.events.iter().find(|e| e.code.as_str() == "hit").unwrap();
    assert_eq!(hit.data.get()["aware"], serde_json::json!(false));
    assert!(hit.data.get()["defense"].is_null());
}

/// REQ-BODY-10: the world's body gets the wound under the id it has on the fight's sheet.
#[test]
fn a_wound_effect_carries_the_id_of_the_wound_on_the_sheet() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let ports = StubPorts { sectors: [((p(2), p(1)), RelRaw::Rear)].into(), ..StubPorts::default() };
    let r = run(&st, vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)], &ports, &ctx());
    let on_sheet: Vec<Option<WoundId>> = r.state.bodies[&p(2)].wounds.iter().map(|w| Some(w.id)).collect();
    let sent: Vec<Option<WoundId>> = r.effects.iter().filter_map(|e| match e { Effect::Wound { who, wound } if *who == p(2) => Some(wound.id), _ => None }).collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent, on_sheet);
}

#[test]
fn unconscious_chooser_no_hit() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st.bodies.get_mut(&p(1)).unwrap().conditions.insert(ck("ko"), SheetCondition { level: 1, until_s: None });
    let ports = StubPorts::default();
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)], &ports, &c);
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
    let r = run(&st, vec![mv(p(1), MoveKind::Step, t.clone(), TargetKind::Place), mv(p(2), MoveKind::Step, t, TargetKind::Place)], &ports, &c);
    assert_eq!(has(&r, Code::Step, None), 1);
    assert_eq!(has(&r, Code::StepLost, None), 1);
}

#[test]
fn same_seed_same_result_and_order_free() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2), (3, 0.0, 0.6, 1)]);
    let ports = StubPorts::default();
    let c = ctx();
    let a = vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy), mv(p(2), MoveKind::Strike, at(p(3)), TargetKind::Enemy), mv(p(3), MoveKind::Hold, None, TargetKind::None)];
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
    ports.morale.insert(p(1), MoraleResult { effect: FearState::Panic, until_s: Some(9.0) });
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Hold, None, TargetKind::None)], &ports, &c);
    assert_eq!(has(&r, Code::Panic, Some(p(1))), 1);
    assert!(r.state.has_status(p(1), FightStatus::Panic));
    let r2 = run(&r.state, vec![mv(p(1), MoveKind::Hold, None, TargetKind::None)], &ports, &c);
    let f = r2.events.iter().find(|e| e.code.as_str() == "forced" && e.actor == Some(p(1))).expect("forced flee");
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
    let flee = mv(p(1), MoveKind::Flee, Some(TargetRef::Zone(exit)), TargetKind::Place);
    // chased -> never fled
    let c = ctx().with_percepts(&blind);
    let r = run(&st, vec![flee.clone(), mv(p(2), MoveKind::Strike, at(p(1)), TargetKind::Enemy)], &ports, &c);
    assert!(!r.state.has_status(p(1), FightStatus::Fled));
    // unchased and unseen -> fled in the first moment, but not Out (exit far)
    let r = run(&st, vec![flee.clone()], &ports, &c);
    assert!(r.state.has_status(p(1), FightStatus::Fled));
    assert!(!r.state.has_status(p(1), FightStatus::Out));
    // unchased but seen -> not fled
    let c2 = ctx().with_percepts(&seen);
    let r = run(&st, vec![flee.clone()], &ports, &c2);
    assert!(!r.state.has_status(p(1), FightStatus::Fled));
    // exit within reach -> fled and out
    let mut st2 = st.clone();
    st2.arena.places.get_mut(&exit).unwrap().pos = Xy::new(-5.0, 0.0);
    let r = run(&st2, vec![flee], &ports, &c2);
    assert!(r.state.has_status(p(1), FightStatus::Fled) && r.state.has_status(p(1), FightStatus::Out));
    // the leaver was in reach of p2 -> a free strike
    assert_eq!(has(&r, Code::FreeStrike, Some(p(2))), 1);
}

#[test]
fn escape_rule_without_percepts_uses_attention() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 10.0, 0.0, 2)]);
    let exit = place(&mut st, 1, -200.0, 0.0, 1.0, FightPlaceKind::Exit);
    let mut ports = StubPorts::default();
    let c = ctx();
    let flee = mv(p(1), MoveKind::Flee, Some(TargetRef::Zone(exit)), TargetKind::Place);
    let r = run(&st, vec![flee.clone()], &ports, &c);
    assert!(!r.state.has_status(p(1), FightStatus::Fled), "seen by attention");
    ports.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let r = run(&st, vec![flee], &ports, &c);
    assert!(r.state.has_status(p(1), FightStatus::Fled), "behind the enemy: unseen");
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
    b.insert(p(2), TurnBudget { action: 1, reaction: 0, move_m: 1.0 });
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
    st3.items.insert(ItemId(5), FightItem { kind: FightItemKind::Weapon, weapon: Some(WeaponKey::new("sword").unwrap()), mass_kg: 2.0, width_m: None, pos: None, wet_mass_kg: None, consumed: true });
    st3.gear.get_mut(&p(2)).unwrap().hands[0] = Some(ItemId(5));
    let out = crate::strike::strike(&cxx, &st3, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(out.last().unwrap().code(), Some(Code::Parried));
}

#[test]
fn shove_three_on_one() {
    let st = state(&[(1, -0.5, 0.0, 1), (2, -0.5, 0.3, 1), (3, -0.5, -0.3, 1), (9, 0.0, 0.0, 2)]);
    let ports = StubPorts { fixed_roll: Some(1), ..StubPorts::default() };
    let c = ctx();
    let moves: Vec<_> = [1, 2, 3].iter().map(|n| mv(p(*n), MoveKind::Shove, at(p(9)), TargetKind::Enemy)).collect();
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
    let r = run(&st1, vec![mv(p(1), MoveKind::Shove, at(p(9)), TargetKind::Enemy)], &weak, &c);
    assert_eq!(has(&r, Code::PushHeld, None), 1);
    assert_eq!(r.state.arena.pos[&p(9)], Xy::new(0.0, 0.0));
}

#[test]
fn shove_into_water_and_off_edge() {
    let mut st = state(&[(1, -0.5, 0.0, 1), (2, -0.5, 0.3, 1), (3, -0.5, -0.3, 1), (9, 0.0, 0.0, 2)]);
    place(&mut st, 1, 5.7, 0.0, 3.0, FightPlaceKind::Water);
    let ports = StubPorts { fixed_roll: Some(1), water_x_min: Some(3.0), ..StubPorts::default() };
    let c = ctx();
    let moves: Vec<_> = [1, 2, 3].iter().map(|n| mv(p(*n), MoveKind::Shove, at(p(9)), TargetKind::Enemy)).collect();
    let r = run(&st, moves.clone(), &ports, &c);
    assert_eq!(has(&r, Code::IntoWater, Some(p(9))), 1);
    assert!(r.state.has_status(p(9), FightStatus::Under));
    // edge with a drop
    let mut st2 = state(&[(1, -0.5, 0.0, 1), (2, -0.5, 0.3, 1), (3, -0.5, -0.3, 1), (9, 0.0, 0.0, 2)]);
    let z = place(&mut st2, 2, 5.7, 0.0, 3.0, FightPlaceKind::Edge);
    st2.arena.places.get_mut(&z).unwrap().drop_m = Some(4.0);
    st2.arena.places.get_mut(&z).unwrap().beyond = Some(Xy::new(12.0, 0.0));
    let ports2 = StubPorts { fixed_roll: Some(1), ..StubPorts::default() };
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
    let moves: Vec<_> = [1, 2, 3].iter().map(|n| mv(p(*n), MoveKind::Shove, at(p(9)), TargetKind::Enemy)).collect();
    let ports = StubPorts { fixed_roll: Some(1), ..StubPorts::default() };
    let c = ctx();
    let landed_on = |surface: Option<Surface>| {
        let mut st = state(&[(1, -0.5, 0.0, 1), (2, -0.5, 0.3, 1), (3, -0.5, -0.3, 1), (9, 0.0, 0.0, 2)]);
        let z = place(&mut st, 2, 5.7, 0.0, 3.0, FightPlaceKind::Edge);
        let pl = st.arena.places.get_mut(&z).unwrap();
        pl.drop_m = Some(4.0);
        pl.beyond = Some(Xy::new(12.0, 0.0));
        pl.surface = surface;
        let r = run(&st, moves.clone(), &ports, &c);
        let e = r.events.iter().find(|e| e.code.as_str() == "off_edge").expect("off edge");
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
    assert!(out[0].ops.contains(&Op::Status(p(3), FightStatus::Holding, true)));
    // cover: e(0,0) c(2,1) w(2,0) -> c to y = 0, x < 2
    let r = run(&st, vec![mv(p(2), MoveKind::Cover, at(p(3)), TargetKind::AllyUp)], &ports, &c);
    let pc = r.state.arena.pos[&p(2)];
    assert!(pc.y.abs() < 1e-9 && pc.x < 2.0, "{pc:?}");
    assert_eq!(r.state.covers.get(&p(3)), Some(&p(2)));
    // the enemy steps up to fist reach of the ward, with the coverer still on the line
    let mut st3 = r.state.clone();
    st3.arena.pos.insert(p(1), Xy::new(1.4, 0.0));
    let blow = mv(p(1), MoveKind::Strike, at(p(3)), TargetKind::Enemy);
    let struck = |r: &MomentResult| r.events.iter().find(|e| e.code.as_str() == Code::Dodged.key() && e.actor == Some(p(1))).expect("a dodged blow").target.clone();
    // a cover lives one moment: not renewed, it is gone and the blow goes to the ward
    let r2 = run(&st3, vec![blow.clone()], &ports, &c);
    assert_eq!(has(&r2, Code::CoverTaken, None), 0);
    assert_eq!(struck(&r2), at(p(3)));
    assert!(r2.state.covers.is_empty(), "{:?}", r2.state.covers);
    // renewed, the cover takes the blow in the same moment (share 1)
    let r3 = run(&st3, vec![blow, mv(p(2), MoveKind::Cover, at(p(3)), TargetKind::AllyUp)], &ports, &c);
    assert_eq!(has(&r3, Code::CoverTaken, Some(p(2))), 1);
    assert_eq!(struck(&r3), at(p(2)));
    // the strike itself against a standing cover, the coverer without a reaction
    let cxx = cx(&ports, &c, 1);
    let mut nb = BTreeMap::new();
    nb.insert(p(2), TurnBudget { action: 1, reaction: 0, move_m: 0.0 });
    let out = crate::strike::strike(&cxx, &st3, p(1), p(3), &mut nb, false);
    assert_eq!(out[0].code(), Some(Code::CoverTaken));
}

#[test]
fn rescue_drag_and_aid() {
    let mut st = state(&[(1, 2.0, 0.5, 1), (2, 2.0, -0.5, 1), (3, 2.0, 0.0, 1), (9, 40.0, 0.0, 2)]);
    st.bodies.get_mut(&p(3)).unwrap().conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
    place(&mut st, 1, 0.0, 0.0, 0.5, FightPlaceKind::Ground);
    let ports = StubPorts { water_x_min: Some(1.0), ..StubPorts::default() };
    let c = ctx();
    let moves = vec![mv(p(1), MoveKind::Drag, at(p(3)), TargetKind::AllyDown), mv(p(2), MoveKind::Drag, at(p(3)), TargetKind::AllyDown)];
    let r = run(&st, moves, &ports, &c);
    assert_eq!(has(&r, Code::Dragged, None), 1, "{:?}", r.events.iter().map(|e| e.code.as_str()).collect::<Vec<_>>());
    assert_eq!(r.state.arena.pos[&p(3)], Xy::new(0.0, 0.0));
    assert_eq!(r.state.carried.len(), 2);
    // three carriers -> three assist/redundant events
    let mut st3 = st.clone();
    st3.bodies.insert(p(4), sheet(p(4)));
    st3.sides.insert(p(4), SideId(1));
    st3.arena.pos.insert(p(4), Xy::new(2.5, 0.0));
    st3.gear.insert(p(4), Gear { hands: vec![None, None], worn: vec![], carried: vec![] });
    let moves: Vec<_> = [1, 2, 4].iter().map(|n| mv(p(*n), MoveKind::Drag, at(p(3)), TargetKind::AllyDown)).collect();
    let r = run(&st3, moves, &ports, &c);
    assert_eq!(has(&r, Code::DragAssist, None) + has(&r, Code::DragRedundant, None), 3);
    // a far carrier fails
    let cxx = cx(&ports, &c, 0);
    let out = crate::rescue::drag(&cxx, &st, &[p(9)], p(3), ZoneId(1), &mut BTreeMap::new());
    assert_eq!(out[0].code(), Some(Code::DragFailed));
    // bandage needs the item; the consumed bandage disappears onto the wound
    let r = run(&st, vec![mv(p(1), MoveKind::Bandage, at(p(3)), TargetKind::AllyDown)], &ports, &c);
    assert_eq!(has(&r, Code::NoOption, Some(p(1))), 1);
    let mut st4 = st.clone();
    st4.items.insert(ItemId(1), FightItem { kind: FightItemKind::Bandage, weapon: None, mass_kg: 0.1, width_m: None, pos: None, wet_mass_kg: None, consumed: true });
    st4.gear.get_mut(&p(1)).unwrap().carried.push(ItemId(1));
    cut_arm(&mut st4, p(3));
    let r = run(&st4, vec![mv(p(1), MoveKind::Bandage, at(p(3)), TargetKind::AllyDown)], &ports, &c);
    assert_eq!(has(&r, Code::Aided, Some(p(1))), 1);
    assert!(!r.state.items.contains_key(&ItemId(1)));
}

#[test]
fn grapple_cases() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st.items.insert(ItemId(7), FightItem { kind: FightItemKind::Thing, weapon: None, mass_kg: 1.0, width_m: None, pos: Some(Xy::new(0.3, 0.0)), wet_mass_kg: None, consumed: true });
    let ports = StubPorts::default();
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Grab, Some(TargetRef::Item(ItemId(7))), TargetKind::Item)], &ports, &c);
    assert!(r.state.gear[&p(1)].hands.contains(&Some(ItemId(7))));
    assert!(r.state.items[&ItemId(7)].pos.is_none());
    // wrest it back
    let r2 = run(&r.state, vec![mv(p(2), MoveKind::Wrest, Some(TargetRef::Item(ItemId(7))), TargetKind::Item)], &ports, &c);
    assert!(r2.state.gear[&p(2)].hands.contains(&Some(ItemId(7))), "{:?}", r2.events.iter().map(|e| e.code.as_str()).collect::<Vec<_>>());
    // helpless body grabbed without contest
    let mut st2 = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st2.bodies.get_mut(&p(2)).unwrap().conditions.insert(ck("ko"), SheetCondition { level: 1, until_s: None });
    let r = run(&st2, vec![mv(p(1), MoveKind::Grab, at(p(2)), TargetKind::Enemy)], &ports, &c);
    assert_eq!(r.state.grabbed.get(&p(1)).map(|g| g.target), Some(p(2)));
    assert!(r.effects.contains(&Effect::Grab { who: p(1), target: p(2), on: true }));
    assert!(r.state.has_status(p(2), FightStatus::Grabbed), "a body hold sets FightStatus::Grabbed");
    let mut released = r.state.clone();
    apply(&mut released, &[Op::Release(p(1), p(2))], &ports);
    assert!(!released.has_status(p(2), FightStatus::Grabbed), "the last hold ends the Grabbed status");
    // escape from an unconscious holder -> released
    let mut st3 = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st3.grabbed.insert(p(1), Grab { target: p(2), what: GrabWhat::Body, item: None });
    st3.bodies.get_mut(&p(2)).unwrap().conditions.insert(ck(cond::GRABBED), SheetCondition { level: 1, until_s: None });
    st3.bodies.get_mut(&p(1)).unwrap().conditions.insert(ck("ko"), SheetCondition { level: 1, until_s: None });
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
    let r = run(&st, vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)], &ports, &c);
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
    let f = r2.events.iter().find(|e| e.code.as_str() == "forced").unwrap();
    assert_eq!(f.data.get()["verb"], serde_json::json!("collapse"));
}

#[test]
fn outcome_table() {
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
    assert_eq!(end(outcome(&cxx, &s, None)), (FightEndReason::Fled, Some(SideId(1))));
    s.status.entry(p(2)).or_default().insert(FightStatus::Out);
    assert_eq!(end(outcome(&cxx, &s, None)), (FightEndReason::Fled, Some(SideId(1))), "fled + out is a retreat");
    let mut s = st.clone();
    s.status.entry(p(2)).or_default().insert(FightStatus::Surrendered);
    assert_eq!(end(outcome(&cxx, &s, None)), (FightEndReason::Won, Some(SideId(1))));
    let mut s = st.clone();
    for a in [p(1), p(2)] {
        s.bodies.get_mut(&a).unwrap().conditions.insert(ck(cond::FAINTED), SheetCondition { level: 1, until_s: None });
    }
    assert_eq!(end(outcome(&cxx, &s, Some(2))), (FightEndReason::BothOut, None));
    assert_eq!(end(outcome(&cxx, &s, Some(0))), (FightEndReason::Parted, None));
    // zone taken
    let mut s = st.clone();
    let z = place(&mut s, 3, 0.0, 0.0, 0.3, FightPlaceKind::Ground);
    s.zones.insert(ZoneId(10), ZoneHold { holder: Some(SideId(2)), places: vec![z] });
    match outcome(&cxx, &s, None) {
        Some(FightOutcome::ZoneTaken(t)) => assert_eq!(t.holder, SideId(1)),
        o => panic!("{o:?}"),
    }
}

#[test]
fn approach_cases() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 1.5, 0.0, 2)]));
    let out = crate::movement::approach(&cxx, &st, p(1), p(2), &mut BTreeMap::new());
    let Op::Pos(_, to) = out[0].ops[0] else { panic!() };
    assert!((to.x - 1.0).abs() < 1e-9, "ends 0.5 m from the enemy: {to:?}");
    let st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 0.4, 0.0, 2)]));
    let out = crate::movement::approach(&cxx, &st, p(1), p(2), &mut BTreeMap::new());
    assert_eq!(out[0].code(), Some(Code::NoOption));
    // from 100 m moves exactly L = speed * step
    let fast = StubPorts { move_speed: Some(5.0), ..StubPorts::default() };
    let cxf = cx(&fast, &c, 0);
    let st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 100.0, 0.0, 2)]));
    let out = crate::movement::approach(&cxf, &st, p(1), p(2), &mut BTreeMap::new());
    let Op::Pos(_, to) = out[0].ops[0] else { panic!() };
    assert!((to.x - 15.0).abs() < 1e-9);
    // 10 m case: no locomotion port -> turn budget 21.9, closes by min(L, 10 - 2r)
    let st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 10.0, 0.0, 2)]));
    let out = crate::movement::approach(&cxx, &st, p(1), p(2), &mut BTreeMap::new());
    let Op::Pos(_, to) = out[0].ops[0] else { panic!() };
    assert!((to.x - 9.5).abs() < 1e-9);
    // approach is offered only beyond reach, never to the prone
    let mut st = with_r(state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]));
    let opts = crate::options::options(&cxx, &st, p(1));
    assert!(opts.iter().any(|o| o.key == MoveKind::Approach));
    st.bodies.get_mut(&p(1)).unwrap().conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
    let opts = crate::options::options(&cxx, &st, p(1));
    assert!(!opts.iter().any(|o| o.key == MoveKind::Approach));
    assert!(opts.iter().any(|o| o.key == MoveKind::Stand));
}

#[test]
fn fill_target_rules() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2), (3, 0.0, 0.5, 2)]);
    let (_, ev) = crate::options::fill_target(&cxx, &st, mv(p(1), MoveKind::Strike, None, TargetKind::None).1);
    assert_eq!(ev.unwrap().code(), Some(Code::TargetBad), "two enemies in reach: ambiguous");
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let (m, ev) = crate::options::fill_target(&cxx, &st, mv(p(1), MoveKind::Strike, None, TargetKind::None).1);
    assert_eq!(ev.unwrap().code(), Some(Code::TargetFilled));
    assert_eq!(m.target, at(p(2)));
    let (_, ev) = crate::options::fill_target(&cxx, &st, mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Place).1);
    assert_eq!(ev.unwrap().code(), Some(Code::TargetBad), "kind not allowed");
    let (m, ev) = crate::options::fill_target(&cxx, &st, mv(p(1), MoveKind::Hold, None, TargetKind::None).1);
    assert!(ev.is_none());
    assert_eq!(m.key.as_str(), "hold");
}

#[test]
fn breach_gives_rear_strike() {
    let mut st = state(&[(1, 0.0, -3.0, 1), (2, -0.4, 0.0, 2), (3, 0.4, 0.0, 2)]);
    let z = place(&mut st, 1, 0.0, 0.0, 0.2, FightPlaceKind::Gap);
    st.arena.places.get_mut(&z).unwrap().beyond = Some(Xy::new(0.0, 0.4));
    let ports = StubPorts::default();
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Breach, Some(TargetRef::Zone(z)), TargetKind::Place)], &ports, &c);
    assert_eq!(has(&r, Code::Breach, Some(p(1))), 1);
    assert_eq!(r.state.rear[&p(1)].of, vec![p(2), p(3)]);
    let r2 = run(&r.state, vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)], &ports, &c);
    let hit = r2.events.iter().find(|e| e.code.as_str() == "hit").expect("rear strike lands");
    assert_eq!(hit.data.get()["side"], serde_json::json!("rear"));
}

#[test]
fn water_swept_float_and_drowned() {
    let st = state(&[(1, 5.0, 0.0, 1), (2, -20.0, 0.0, 2)]);
    let ports = StubPorts { water_x_min: Some(1.0), flow: Xy::new(2.0, 0.0), ..StubPorts::default() };
    let c = ctx();
    let r = run(&st, vec![], &ports, &c);
    assert_eq!(has(&r, Code::Swept, Some(p(1))), 1);
    assert!((r.state.arena.pos[&p(1)].x - 11.0).abs() < 1e-9);
    // still water: float sets afloat; idle in deep water drowns
    let still = StubPorts { water_x_min: Some(1.0), drown_depth_m: Some(1.0), ..StubPorts::default() };
    let r = run(&st, vec![mv(p(1), MoveKind::Float, None, TargetKind::None)], &still, &c);
    assert!(r.state.has_status(p(1), FightStatus::Afloat));
    assert!(!r.state.has_status(p(1), FightStatus::Drowned), "floating keeps breathing (effort above swim MET)");
    let r = run(&st, vec![], &still, &c);
    assert!(r.state.has_status(p(1), FightStatus::Drowned));
    let cxx = cx(&still, &c, 1);
    assert!(matches!(outcome(&cxx, &r.state, None), Some(FightOutcome::End(e)) if e.reason == FightEndReason::Won && e.losses.drowned == vec![p(1)]));
}

#[test]
fn gaps_deduplicated() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2), (3, 9.0, 0.0, 2)]);
    let ports = StubPorts { morale_gap: true, env_gap: true, ..StubPorts::default() };
    let c = ctx();
    let r = run(&st, vec![], &ports, &c);
    assert_eq!(has(&r, Code::Gap, None), 2, "one per missing port per moment");
}

#[test]
fn ops_replay_reproduces_state() {
    let mut st = state(&[(1, -0.5, 0.0, 1), (2, -0.5, 0.3, 1), (3, 0.0, 0.0, 2), (4, 0.0, 3.0, 2)]);
    let exit = place(&mut st, 1, 0.0, 10.0, 1.0, FightPlaceKind::Exit);
    let ports = StubPorts { fixed_roll: Some(1), ..StubPorts::default() };
    let c = ctx();
    let r = run(&st, vec![
        mv(p(1), MoveKind::Shove, at(p(3)), TargetKind::Enemy),
        mv(p(2), MoveKind::Strike, at(p(3)), TargetKind::Enemy),
        mv(p(4), MoveKind::Flee, Some(TargetRef::Zone(exit)), TargetKind::Place),
    ], &ports, &c);
    let mut replay = st.clone();
    replay.turns.clear();
    apply(&mut replay, &r.ops, &ports);
    replay.moment = r.state.moment;
    replay.time_s = r.state.time_s;
    replay.turns.clear();
    assert_eq!(replay, r.state);
}

#[test]
fn beast_hunts_with_natural_weapon() {
    let mut st = state(&[(1, 0.0, 0.0, 1)]);
    let wolf = ActorId::Creature(CreatureId(9));
    st.bodies.insert(wolf, sheet(wolf));
    st.sides.insert(wolf, SideId(5));
    st.arena.pos.insert(wolf, Xy::new(6.0, 0.0));
    let eats: BTreeSet<DietItem> = [DietItem::Sapient].into_iter().collect();
    st.info.insert(wolf, CombatantInfo { kind: CombatantKind::Beast, width_m: Some(0.4), species: None, natural_weapons: vec![WeaponKey::new("teeth").unwrap()], buoyancy_n: None, hungry: true, eats, species_card: None });
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(1), wolf), RelRaw::Rear);
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    assert_eq!(crate::strike::choose_prey(&cxx, &st, wolf), Some(p(1)));
    let m = DefaultController.choose(&cxx, &st, wolf).unwrap();
    let r = run(&st, vec![(wolf, m)], &ports, &c);
    assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 1);
    assert_eq!(r.state.bodies[&p(1)].wounds.len(), 1, "{:?}", r.events.iter().map(|e| e.code.as_str()).collect::<Vec<_>>());
}

/// REQ-FIGHT-2: hunger and diet are the fighter's own info (s10 2.8 FighterInfo), carried by the state.
#[test]
fn beast_hunger_and_diet_come_from_the_fighter_info() {
    let mut st = state(&[(1, 0.0, 0.0, 1)]);
    let wolf = ActorId::Creature(CreatureId(9));
    st.bodies.insert(wolf, sheet(wolf));
    st.sides.insert(wolf, SideId(5));
    st.arena.pos.insert(wolf, Xy::new(6.0, 0.0));
    let eats: BTreeSet<DietItem> = [DietItem::Sapient].into_iter().collect();
    st.info.insert(wolf, CombatantInfo { kind: CombatantKind::Beast, width_m: Some(0.4), species: None, natural_weapons: vec![WeaponKey::new("teeth").unwrap()], buoyancy_n: None, hungry: true, eats, species_card: None });
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(1), wolf), RelRaw::Rear);
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    // the drive survives the state's wire form
    let back: FightState = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
    assert_eq!(back, st);
    assert_eq!(crate::strike::choose_prey(&cxx, &back, wolf), Some(p(1)));
    // the same strike order of the hungry wolf is a beast attack that closes in
    let r = run(&st, vec![mv(wolf, MoveKind::Strike, at(p(1)), TargetKind::Enemy)], &ports, &c);
    assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 1);
    // a sated wolf does not hunt, and its strike at 6 m is a plain strike out of reach
    let mut sated = st.clone();
    sated.info.get_mut(&wolf).unwrap().hungry = false;
    assert_eq!(crate::strike::choose_prey(&cxx, &sated, wolf), None);
    let r = run(&sated, vec![mv(wolf, MoveKind::Strike, at(p(1)), TargetKind::Enemy)], &ports, &c);
    assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 0);
    assert_eq!(r.state.arena.pos[&wolf], st.arena.pos[&wolf], "a sated beast does not close in: {:?}", r.events.iter().map(|e| e.code.as_str()).collect::<Vec<_>>());
    assert!(r.state.bodies[&p(1)].wounds.is_empty());
    // a hungry wolf that eats only deer leaves the person alone
    let mut picky = st.clone();
    picky.info.get_mut(&wolf).unwrap().eats = [DietItem::Species(SpeciesId::of_fauna(WorldSeed(1), "deer"))].into_iter().collect();
    assert_eq!(crate::strike::choose_prey(&cxx, &picky, wolf), None);
    // neither its own choice nor an order makes it run at him
    let own = DefaultController.choose(&cxx, &picky, wolf).unwrap();
    assert_eq!(own.key.as_str(), "hold");
    for order in [(wolf, own), mv(wolf, MoveKind::Strike, at(p(1)), TargetKind::Enemy)] {
        let r = run(&picky, vec![order], &ports, &c);
        assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 0);
        assert_eq!(r.state.arena.pos[&wolf], picky.arena.pos[&wolf]);
        assert!(r.state.bodies[&p(1)].wounds.is_empty());
    }
    // in its reach it bites as a person strikes: a plain strike, not a hunt
    picky.arena.pos.insert(wolf, Xy::new(0.4, 0.0));
    let r = run(&picky, vec![mv(wolf, MoveKind::Strike, at(p(1)), TargetKind::Enemy)], &ports, &c);
    assert_eq!(has(&r, Code::BeastAttack, Some(wolf)), 0);
    assert_eq!(r.state.bodies[&p(1)].wounds.len(), 1);
}

#[test]
fn default_controller_rules() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let st = state(&[(1, 0.0, 0.0, 1), (2, 10.0, 0.0, 2)]);
    let m = DefaultController.choose(&cxx, &st, p(1)).unwrap();
    assert_eq!(m.key.as_str(), "approach");
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    assert_eq!(DefaultController.choose(&cxx, &st, p(1)).unwrap().key.as_str(), "strike");
    // alone, wounded, two enemies -> surrender
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2), (3, 0.0, 0.5, 2)]);
    let r = run(&st, vec![mv(p(2), MoveKind::Strike, at(p(1)), TargetKind::Enemy)], &StubPorts { sectors: [((p(1), p(2)), RelRaw::Rear)].into_iter().collect(), ..StubPorts::default() }, &c);
    st.bodies = r.state.bodies.clone();
    assert_eq!(DefaultController.choose(&cxx, &st, p(1)).unwrap().key.as_str(), "surrender");
    // a prone fighter stands
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    st.bodies.get_mut(&p(1)).unwrap().conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
    assert_eq!(DefaultController.choose(&cxx, &st, p(1)).unwrap().key.as_str(), "stand");
    let r = run(&st, vec![mv(p(1), MoveKind::Stand, None, TargetKind::None)], &ports, &c);
    assert!(!crate::predicates::prone(&r.state, p(1)));
    assert!(r.effects.contains(&Effect::Posture { who: p(1), to: Posture::Stand }));
}

fn kernel_fight(seed: u64) -> (Vec<FightEvent>, Option<FightOutcome>, u32) {
    let ports = KernelPorts::new();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 4.0, 0.0, 2)]);
    for a in [p(1), p(2)] {
        st.bodies.get_mut(&a).unwrap().skills.insert(SkillId::MELEE, 40);
    }
    st.arena.facing.insert(p(1), Compass::new(90.0));
    st.arena.facing.insert(p(2), Compass::new(270.0));
    let c = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
    let mut all = Vec::new();
    for m in 0..40 {
        let cxx = Cx { p: &ports, ctx: &c, m };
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
fn kernel_fight_is_deterministic_and_lands_blows() {
    let (a, oa, ma) = kernel_fight(11);
    let (b, ob, mb) = kernel_fight(11);
    assert_eq!(a, b);
    assert_eq!(oa, ob);
    assert_eq!(ma, mb);
    assert!(a.iter().any(|e| e.code.as_str() == "approach"));
    let blows = a.iter().filter(|e| matches!(e.code.as_str(), "hit" | "miss" | "dodged" | "parried")).count();
    assert!(blows > 0, "{:?}", a.iter().map(|e| e.code.as_str()).collect::<Vec<_>>());
    let (c, _, _) = kernel_fight(12);
    assert_ne!(a, c, "another seed gives another fight");
}

#[test]
fn kernel_strike_uses_checks_kernel() {
    let ports = KernelPorts::new();
    let a = sheet(p(1));
    let d = sheet(p(2));
    let spec = StrikeSpec { weapon: WeaponKey::new("sword").unwrap(), defense: None, anticipated: false, advantage: 0, disadvantage: 0, defense_disadvantage: 0, armor: vec![], distance_m: 1.0 };
    let mut hits = 0;
    for i in 0..30u64 {
        let r = ports.strike_wound(&a, &d, &spec, Stream::root(WorldSeed(i)), &FightEnv { lux: 500.0, footing: Footing::Good, situation: None, body: BodyEnv::default(), blow_db: None, ambient_db: None }).value().unwrap();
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
fn kernel_strike_logs_every_attack() {
    let ports = KernelPorts::new();
    let (a, d) = (sheet(p(1)), sheet(p(2)));
    let spec = StrikeSpec { weapon: WeaponKey::new("sword").unwrap(), defense: None, anticipated: false, advantage: 0, disadvantage: 0, defense_disadvantage: 0, armor: vec![], distance_m: 1.0 };
    let env = FightEnv { lux: 500.0, footing: Footing::Good, situation: None, body: BodyEnv::default(), blow_db: None, ambient_db: None };
    let mut results = Vec::new();
    for i in 0..30u64 {
        results.push(ports.strike_wound(&a, &d, &spec, Stream::root(WorldSeed(i)), &env).value().unwrap());
    }
    let ledger = ports.take_attacks();
    assert_eq!(ledger.len(), results.len(), "one record per strike");
    assert!(ports.attacks.borrow().is_empty(), "take_attacks empties the ports' ledger");
    let hits = ledger.iter().filter(|r| r.hit()).count();
    assert_eq!(hits, results.iter().filter(|r| r.hit).count());
    assert!(hits > 0);
    for rec in ledger.iter() {
        assert!(rec.verify());
        assert_eq!((rec.attacker(), rec.defender()), (p(1), p(2)));
    }
    // the same strike again is the same record: the ledger keeps one
    ports.strike_wound(&a, &d, &spec, Stream::root(WorldSeed(0)), &env).value().unwrap();
    ports.strike_wound(&a, &d, &spec, Stream::root(WorldSeed(0)), &env).value().unwrap();
    assert_eq!(ports.take_attacks().len(), 1);
    let back: we_checks::combat::AttackLedger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
    assert_eq!(back, ledger);
}

#[test]
fn public_view_and_facts() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)], &ports, &c);
    let hit = r.events.iter().find(|e| e.code.as_str() == "hit").unwrap();
    assert!(crate::view::public_view(hit).data.is_null());
    let w = r.events.iter().find(|e| e.code.as_str() == "wound").unwrap();
    assert_eq!(crate::view::raw_facts(w).unwrap().severity, Some(2));
    assert!(crate::view::raw_facts(r.events.iter().find(|e| e.code.as_str() == "chosen").unwrap()).is_none());
}


// ---- pass 2: ranged weapons, wet mass, world moves, body-environment events, kernel water and proptests

fn bow_state() -> (FightState, StubPorts) {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 30.0, 0.0, 2)]);
    let mut ports = StubPorts::default();
    let bow = WeaponRecord { key: WeaponKey::new("bow").unwrap(), skill: SkillId::ARCHERY, mass_kg: 0.06, speed_m_s: 55.0, contact_cm2: 0.3, reach_m: 220.0, range_m: Some(60.0), kind: WoundKind::Pierce };
    ports.weapons.insert(bow.key.clone(), bow.clone());
    st.items.insert(ItemId(5), FightItem { kind: FightItemKind::Weapon, weapon: Some(bow.key.clone()), mass_kg: 1.0, width_m: None, pos: None, wet_mass_kg: None, consumed: true });
    st.gear.get_mut(&p(1)).unwrap().hands[0] = Some(ItemId(5));
    (st, ports)
}

/// The same bow record without its missile range: a melee weapon of 220 m reach.
fn as_melee(ports: &StubPorts) -> StubPorts {
    let mut melee = ports.clone();
    melee.weapons.get_mut(&WeaponKey::new("bow").unwrap()).unwrap().range_m = None;
    melee
}

#[test]
fn ranged_strike_at_distance_and_point_blank() {
    let (st, ports) = bow_state();
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)], &ports, &c);
    assert_eq!(has(&r, Code::OutOfReach, Some(p(1))), 0, "{:?}", r.events.iter().map(|e| e.code.as_str()).collect::<Vec<_>>());
    let hit = r.events.iter().find(|e| matches!(e.code.as_str(), "hit" | "miss" | "dodged" | "parried")).expect("a shot");
    let d = hit.data.get();
    assert_eq!(d["point_blank"], serde_json::json!(false));
    assert_eq!(d["ranged"]["range_m"], serde_json::json!(60.0));
    // within arm reach the shot is point blank
    let mut close = st.clone();
    close.arena.pos.insert(p(2), Xy::new(0.5, 0.0));
    let r = run(&close, vec![mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)], &ports, &c);
    let hit = r.events.iter().find(|e| matches!(e.code.as_str(), "hit" | "miss" | "dodged" | "parried")).expect("a shot");
    assert_eq!(hit.data.get()["point_blank"], serde_json::json!(true));
    // without range_m the same record is melee: 30 m is still within its 220 m reach_m
    let cxx = cx(&ports, &c, 0);
    assert!(crate::predicates::wields_ranged(&cxx, &st, p(1)));
    assert!((crate::predicates::melee_reach(&cxx, &st, p(1)).value().unwrap() - 0.7).abs() < 1e-9);
    let melee = as_melee(&ports);
    let cxp = cx(&melee, &c, 0);
    assert!(!crate::predicates::wields_ranged(&cxp, &st, p(1)));
    assert!((crate::predicates::melee_reach(&cxp, &st, p(1)).value().unwrap() - 220.0).abs() < 1e-9);
}

#[test]
fn ranged_wielder_gets_no_free_strike() {
    let (mut st, ports) = bow_state();
    st.arena.pos.insert(p(2), Xy::new(5.0, 0.0));
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let evs = crate::strike::free_strikes(&cxx, &st, p(2), &mut BTreeMap::new());
    assert!(evs.is_empty(), "a bow does not threaten 5 m around its holder");
    let melee = as_melee(&ports);
    let cxp = cx(&melee, &c, 0);
    let evs = crate::strike::free_strikes(&cxp, &st, p(2), &mut BTreeMap::new());
    assert!(!evs.is_empty(), "as melee its 220 m reach would threaten");
}

/// REQ-FIGHT-8: the kernel's weapon record carries the catalogue row's skill, contact area and missile range.
#[test]
fn kernel_weapon_record_carries_the_catalogue_row() {
    let k = KernelPorts::new();
    let row = k.catalog.weapon("longbow_arrow").expect("longbow in the standard catalogue").clone();
    let bow = k.weapon(&WeaponKey::new("longbow_arrow").unwrap()).value().unwrap();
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
fn wet_mass_weighs_in_water_only() {
    let mut st = state(&[(1, 2.0, 0.0, 1), (3, 2.0, 0.5, 1)]);
    st.items.insert(ItemId(7), FightItem { kind: FightItemKind::Thing, weapon: None, mass_kg: 2.0, width_m: None, pos: None, wet_mass_kg: Some(5.0), consumed: true });
    st.gear.get_mut(&p(3)).unwrap().carried.push(ItemId(7));
    let body = st.bodies[&p(3)].mass_kg;
    let c = ctx();
    let dry = StubPorts::default();
    let l = crate::rescue::load_of(&cx(&dry, &c, 0), &st, p(3));
    assert!((l.mass_kg - (body + 2.0)).abs() < 1e-9);
    let wet = StubPorts { water_x_min: Some(1.0), ..StubPorts::default() };
    let l = crate::rescue::load_of(&cx(&wet, &c, 0), &st, p(3));
    assert!((l.mass_kg - (body + 5.0)).abs() < 1e-9);
    assert_eq!(l.medium, Medium::Water);
}

#[test]
fn world_place_emits_moves() {
    let bare = with_r(state(&[(1, 0.0, 0.0, 1), (2, 10.0, 0.0, 2)]));
    let ports = StubPorts::default();
    let place = we_contracts::keys::PlaceId(42);
    let mut st = bare.clone();
    st.arena.place = Some(place);
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Approach, at(p(2)), TargetKind::Enemy)], &ports, &c);
    let to = r.state.arena.pos[&p(1)];
    assert!(r.effects.iter().any(|e| matches!(e, Effect::Move { who, to: l } if *who == p(1) && l.place == place && l.pos == Some(to))), "{:?}", r.effects);
    // without a world place there is no Move effect
    let r = run(&bare, vec![mv(p(1), MoveKind::Approach, at(p(2)), TargetKind::Enemy)], &ports, &ctx());
    assert!(!r.effects.iter().any(|e| matches!(e, Effect::Move { .. })));
}

#[test]
fn kernel_water_and_cold_shock() {
    let k = KernelPorts::new()
        .with_water(crate::kernel::WaterZone { center: Xy::new(10.0, 0.0), r_m: 3.0, depth_m: 1.0, flow_m_s: Xy::new(0.5, 0.0), undirected_ms: None })
        .with_water(crate::kernel::WaterZone { center: Xy::new(11.0, 0.0), r_m: 1.0, depth_m: 2.5, flow_m_s: Xy::new(0.0, 0.0), undirected_ms: None });
    let env = FightEnv { lux: 500.0, footing: Footing::Good, situation: None, body: BodyEnv::default(), blow_db: None, ambient_db: None };
    assert!(k.water_at(&env, Xy::new(0.0, 0.0)).is_none());
    assert_eq!(k.water_at(&env, Xy::new(8.0, 0.0)).unwrap().depth_m, 1.0);
    assert_eq!(k.water_at(&env, Xy::new(11.0, 0.0)).unwrap().depth_m, 2.5, "the deepest disc wins");
    // the kernel has no swim model: an unknown swim speed instead of a guess
    let w = FightWater { depth_m: 2.5, flow_m_s: Xy::new(0.5, 0.0), undirected_ms: None };
    assert_eq!(k.swim_speed_m_s(&sheet(p(1)), &w).gap(), Some(&we_core::gap::Gap::new("fight.swim_speed")));
    let s = sheet(p(1));
    let cold = BodyEnv { water_c: Some(8.0), depth_m: Some(1.0), ..BodyEnv::default() };
    let r1 = k.env_advance(&s, &pe(&cold), 3.0, Stream::root(WorldSeed(1)), 3.0).value().unwrap();
    assert!(r1.events.iter().any(|e| e.kind == BodyEnvEventKind::ColdShock));
    let r2 = k.env_advance(&r1.sheet, &pe(&cold), 3.0, Stream::root(WorldSeed(1)), 3.0).value().unwrap();
    assert!(r2.events.is_empty(), "cold shock only on entry: {:?}", r2.events);
    let land = BodyEnv { depth_m: Some(0.0), ..BodyEnv::default() };
    let r3 = k.env_advance(&r2.sheet, &pe(&land), 3.0, Stream::root(WorldSeed(1)), 3.0).value().unwrap();
    assert!(r3.events.iter().any(|e| e.kind == BodyEnvEventKind::OutOfWater));
    // warm water: no shock
    let warm = BodyEnv { water_c: Some(25.0), depth_m: Some(1.0), ..BodyEnv::default() };
    assert!(k.env_advance(&s, &pe(&warm), 3.0, Stream::root(WorldSeed(1)), 3.0).value().unwrap().events.is_empty());
    // a long step in icy water reaches hypothermia
    let icy = BodyEnv { water_c: Some(0.0), depth_m: Some(1.0), ..BodyEnv::default() };
    let r = k.env_advance(&s, &pe(&icy), 3.0 * 3600.0, Stream::root(WorldSeed(1)), 3.0).value().unwrap();
    assert!(r.events.iter().any(|e| e.kind == BodyEnvEventKind::Hypothermia));
}

#[test]
fn kernel_cooling_builds_up_across_moments() {
    let k = KernelPorts::new();
    let icy = BodyEnv { water_c: Some(2.0), depth_m: Some(1.0), ..BodyEnv::default() };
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
    let mild = BodyEnv { water_c: Some(20.0), ..icy.clone() };
    let late = k.env_advance(&sheet(p(1)), &pe(&mild), 600.0, rng, 1.0).value().unwrap().sheet;
    let late = k.env_advance(&late, &pe(&icy), 6.0, rng, 1.0).value().unwrap();
    let numb: Vec<f64> = late.events.iter().filter(|e| e.kind == BodyEnvEventKind::HandsNumb).map(|e| e.at_s).collect();
    assert_eq!((numb, late.sheet.body.hands_numb_at_s), (vec![0.0], Some(600.0)));
    let carried = s.body.core_c.expect("core carried");
    let one = k.env_advance(&sheet(p(1)), &pe(&icy), 3600.0, rng, 1.0).value().unwrap();
    let whole = one.sheet.body.core_c.unwrap();
    assert!(carried < 37.0 && (carried - whole).abs() < 0.5, "carried {carried} vs one step {whole}");
    // the shivering reserve is carried too: an hour uses about a quarter of it, a reset one would read about 1
    let (left, left_whole) = (s.body.shiver_reserve.expect("reserve carried"), one.sheet.body.shiver_reserve.unwrap());
    assert!((left - left_whole).abs() < 1e-3 && left < 0.76, "reserve {left} vs one step {left_whole}");
    assert!(s.body.immersed_s.is_some_and(|t| (t - 3600.0).abs() < 1e-6));
    // hands go numb once, after 300 + 60 * 2 = 420 s, whatever the length of the step
    for body in [&s.body, &one.sheet.body] {
        assert!(body.hands_numb_at_s.is_some_and(|t| (t - 420.0).abs() < 1e-6), "{body:?}");
    }
    assert_eq!(codes.iter().filter(|k| **k == BodyEnvEventKind::HandsNumb).count(), 1);
    assert_eq!(codes.iter().filter(|k| **k == BodyEnvEventKind::ColdShock).count(), 1);
    // hypothermia fires on the crossing only
    assert!(codes.iter().filter(|k| **k == BodyEnvEventKind::Hypothermia).count() <= 1);
    // leaving the water clears immersion and numbness; the cold core stays and warms on land
    let land = BodyEnv { air_c: Some(25.0), depth_m: Some(0.0), ..BodyEnv::default() };
    let r = k.env_advance(&s, &pe(&land), 600.0, rng, 1.0).value().unwrap();
    assert!(r.events.iter().any(|e| e.kind == BodyEnvEventKind::OutOfWater));
    assert!(r.sheet.body.immersed_s.is_none());
    assert!(r.sheet.body.hands_numb_at_s.is_none());
    let warmed = r.sheet.body.core_c.unwrap_or(37.0);
    assert!(warmed >= carried, "{warmed} >= {carried}");
    // warm air on a normal body leaves no memo: neither a condition nor a carried body state
    let r = k.env_advance(&sheet(p(1)), &pe(&land), 6.0, rng, 1.0).value().unwrap();
    assert!(r.sheet.conditions.is_empty(), "{:?}", r.sheet.conditions);
    assert!(r.sheet.body.is_default(), "{:?}", r.sheet.body);
}

#[test]
fn kernel_breath_hold_aspirate_faint_drown() {
    use crate::kernel::breath_hold_s;
    let k = KernelPorts::new();
    let warm = BodyEnv { water_c: Some(20.0), depth_m: Some(2.5), ..BodyEnv::default() };
    let rng = Stream::root(WorldSeed(1));
    assert_eq!(breath_hold_s(false, 1.0, false), 60.0);
    assert_eq!(breath_hold_s(true, 1.0, false), 15.0);
    assert_eq!(breath_hold_s(false, 8.0, false), 30.0);
    assert_eq!(breath_hold_s(false, 1.0, true), 0.0);
    let mut s = sheet(p(1));
    let mut seen: Vec<(u32, BodyEnvEventKind)> = Vec::new();
    let under = PlaceEnv { airway: Airway::Water, statuses: [FightStatus::Under].into_iter().collect(), ..pe(&warm) };
    for i in 0..100u32 {
        let r = k.env_advance(&s, &under, 3.0, rng, 1.0).value().unwrap();
        assert!(r.sheet.conditions.is_empty(), "no memo conditions: {:?}", r.sheet.conditions);
        seen.extend(r.events.iter().map(|e| (i, e.kind)));
        s = r.sheet;
        if r.events.iter().any(|e| e.kind == BodyEnvEventKind::Drowned) {
            break;
        }
    }
    let first = |k: BodyEnvEventKind| seen.iter().find(|x| x.1 == k).map(|x| x.0);
    assert_eq!(first(BodyEnvEventKind::Aspirate), Some(19), "60 s hold in 3 s steps");
    assert_eq!(first(BodyEnvEventKind::Faint), Some(29));
    assert_eq!(first(BodyEnvEventKind::Drowned), Some(79));
    // surfacing resets the held breath
    let r = k.env_advance(&sheet(p(1)), &pe(&warm), 3.0, rng, 1.0).value().unwrap();
    assert!(r.sheet.body.breath_held_s.is_none());
    let r = k.env_advance(&sheet(p(1)), &under, 3.0, rng, 1.0).value().unwrap();
    assert!(r.sheet.body.breath_held_s.is_some());
    let r = k.env_advance(&r.sheet, &pe(&warm), 3.0, rng, 1.0).value().unwrap();
    assert!(r.sheet.body.breath_held_s.is_none(), "head above: breath back");
    // an unconscious (Fainted) body lying in water sinks face down and breathes it in at once
    let fainted = PlaceEnv { statuses: [FightStatus::Fainted].into_iter().collect(), posture: Posture::LieDown, ..pe(&warm) };
    let r = k.env_advance(&sheet(p(1)), &fainted, 3.0, rng, 1.0).value().unwrap();
    assert!(r.events.iter().any(|e| e.kind == BodyEnvEventKind::Aspirate));
    assert!(r.events.iter().any(|e| e.kind == BodyEnvEventKind::Under), "the port reports the sinking: {:?}", r.events);
    // the port reads the posture of the place: 0.8 m covers the face of a lying body, not of one kept upright
    for (posture, depth, sinks) in [(Posture::LieDown, 0.8, true), (Posture::Stand, 0.8, false), (Posture::LieDown, 0.2, false), (Posture::Stand, 1.7, true)] {
        let place = PlaceEnv { posture, body_env: BodyEnv { depth_m: Some(depth), ..warm.clone() }, ..fainted.clone() };
        let r = k.env_advance(&sheet(p(1)), &place, 3.0, rng, 1.0).value().unwrap();
        assert_eq!(r.events.iter().any(|e| e.kind == BodyEnvEventKind::Under), sinks, "{posture:?} in {depth} m: {:?}", r.events);
    }
    // out of the water a body that was Under surfaces
    let land = BodyEnv { depth_m: Some(0.0), ..BodyEnv::default() };
    let was_under = PlaceEnv { statuses: [FightStatus::Under].into_iter().collect(), ..pe(&land) };
    let r = k.env_advance(&sheet(p(1)), &was_under, 3.0, rng, 1.0).value().unwrap();
    assert!(r.events.iter().any(|e| e.kind == BodyEnvEventKind::Surfaced), "{:?}", r.events);
}

#[test]
fn kernel_fight_under_water_drowns_over_moments() {
    let ports = KernelPorts::new()
        .with_water(crate::kernel::WaterZone { center: Xy::new(10.0, 0.0), r_m: 5.0, depth_m: 2.5, flow_m_s: Xy::new(0.0, 0.0), undirected_ms: None });
    let mut st = state(&[(1, 10.0, 0.0, 1), (2, -20.0, 0.0, 2)]);
    st.env.body.water_c = Some(20.0);
    st.env.body.air_c = Some(20.0);
    st.status.entry(p(1)).or_default().insert(FightStatus::Under);
    let c = ctx();
    let mut codes: Vec<(u32, String)> = Vec::new();
    for i in 0..100u32 {
        let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).expect("resolves");
        codes.extend(r.events.iter().filter(|e| e.actor == Some(p(1))).map(|e| (i, e.code.as_str().to_string())));
        assert!(!r.state.bodies[&p(1)].conditions.keys().any(|k| k.as_str() == "head_under"));
        st = r.state;
        st.moment += 1;
        if st.has_status(p(1), FightStatus::Drowned) {
            break;
        }
    }
    let first = |c: &str| codes.iter().find(|x| x.1 == c).map(|x| x.0);
    assert!(first("aspirated").is_some(), "{codes:?}");
    assert!(first("fainted").is_some());
    assert!(first("aspirated") < first("fainted") && first("fainted") < first("drowned"));
    assert!(st.has_status(p(1), FightStatus::Drowned));
    // the dry foe is untouched by the water
    assert!(st.bodies[&p(2)].body.immersed_s.is_none());
    assert!(st.bodies[&p(1)].body.immersed_s.is_some() && st.bodies[&p(1)].body.breath_held_s.is_some(), "the water body state rides on the sheet");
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
        fall_wound(&self, sheet: &ActorSheet, height_m: f64, surface: Surface, rng: Stream) -> we_core::gap::Known<Option<we_contracts::body::Wound>>;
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
    fn morale(&self, state: &FightState, actor: ActorId, events: &[FightEvent], rng: Stream) -> we_core::gap::Known<MoraleResult> {
        self.calls.borrow_mut().push(MoraleCall { actor, key: rng.key(), codes: events.iter().map(|e| e.code.as_str().to_string()).collect() });
        self.inner.morale(state, actor, events, rng)
    }
}

/// DECISIONS.md 58: below the swim depth the feet hold up to depth x flow = 1.2 m2/s at 70 kg.
#[test]
fn the_current_takes_who_loses_his_footing() {
    use crate::forced::forced_for;
    let ports = StubPorts { swim_speed: 0.0, ..StubPorts::default() };
    // (depth m, flow m/s, mass kg, swept without a swim stroke)
    for (depth_m, flow, mass_kg, swept) in [(0.2, 0.1, 70.0, false), (1.0, 1.1, 70.0, false), (1.0, 1.3, 70.0, true), (1.0, 1.1, 50.0, true), (1.4, 0.1, 70.0, true)] {
        let mut st = state(&[(1, 5.0, 0.0, 1), (2, -20.0, 0.0, 2)]);
        st.env.body = BodyEnv { depth_m: Some(depth_m), flow_ms: Some(flow), flow_to: Some(we_core::units::Compass::new(90.0)), ..BodyEnv::default() };
        st.bodies.get_mut(&p(1)).unwrap().mass_kg = mass_kg;
        let c = ctx();
        let cx = Cx { p: &ports, ctx: &c, m: 0 };
        let forced = forced_for(&cx, &st, p(1), None).value().expect("a known answer");
        assert_eq!(forced.map(|f| f.cause), swept.then_some(ForcedCause::Swept), "{depth_m} m at {flow} m/s, {mass_kg} kg");
    }
}

/// The care of a wound counts in the kernel: a tied leg carries nobody, a healed one runs.
#[test]
fn a_tied_leg_carries_nobody_and_a_healed_one_runs() {
    use we_contracts::body::Wound;
    let k = KernelPorts::new();
    let cut = Wound::new(we_contracts::keys::WoundId(1), Some(BodyPart::LeftLeg), WoundKind::Cut, 2, we_core::time::Instant::at_minute(0));
    let moves = |wounds: Vec<Wound>| {
        let s = ActorSheet { wounds, ..sheet(p(1)) };
        let mut v: Vec<f64> = [MoveMode::Walk, MoveMode::Run, MoveMode::Sprint].iter().map(|m| k.move_speed_m_s(&s, *m).value().expect("a known speed")).collect();
        v.push(k.start_turn(&s, 6.0).value().expect("a turn").move_m);
        v
    };
    let well = moves(vec![]);
    let hurt = moves(vec![cut.clone()]);
    assert!(hurt[2] > 0.0 && hurt[2] < well[2], "{hurt:?} vs {well:?}");
    assert_eq!(moves(vec![Wound { tourniquet_s: Some(0.0), ..cut.clone() }]), [0.0; 4]);
    assert_eq!(moves(vec![Wound { healed: 1.0, ..cut }]), well);
}

#[test]
fn resolver_gives_morale_the_moments_events_and_a_stream_per_actor_and_moment() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut inner = StubPorts::default();
    inner.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let ports = MoraleProbe { inner, calls: std::cell::RefCell::default() };
    let c = ctx();
    // moment 0: an unnoticed blow lands; moment 1: nobody does anything
    let strike = [mv(p(1), MoveKind::Strike, at(p(2)), TargetKind::Enemy)].into_iter().collect();
    let r = resolve_moment(&st, &strike, &c, &ports).expect("resolves");
    let first = ports.calls.take();
    resolve_moment(&r.state, &BTreeMap::new(), &c, &ports).expect("resolves");
    let second = ports.calls.take();
    for calls in [&first, &second] {
        let mut who: Vec<ActorId> = calls.iter().map(|x| x.actor).collect();
        who.sort();
        assert_eq!(who, vec![p(1), p(2)], "one fear check each");
    }
    let hit = |x: &MoraleCall| x.codes.iter().any(|k| k == Code::Hit.key());
    assert!(first.iter().all(hit), "the blow of this moment is in the events");
    assert!(!second.iter().any(hit), "the blow of the last moment is not");
    let keys: std::collections::BTreeSet<_> = first.iter().chain(&second).map(|x| x.key).collect();
    assert_eq!(keys.len(), 4, "every fighter rolls its own fear, anew every moment");
}

#[test]
fn body_env_events_reach_the_fight() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let both = |k: BodyEnvEventKind| StubPorts { env_events: [p(1), p(2)].into_iter().map(|a| (a, vec![k])).collect(), ..StubPorts::default() };
    let ports = both(BodyEnvEventKind::HandsNumb);
    let c = ctx();
    let r = resolve_moment(&st, &[mv(p(1), MoveKind::Grab, at(p(2)), TargetKind::Enemy)].into_iter().collect(), &c, &ports).unwrap();
    assert!(r.events.iter().any(|e| e.code.as_str() == "hands_numb" && e.actor == Some(p(1))));
    assert!(!r.state.grabbed.contains_key(&p(1)), "numb hands let go");
    st.moment = 1;
    let ports = both(BodyEnvEventKind::ColdShock);
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).unwrap();
    assert_eq!(r.events.iter().filter(|e| e.code.as_str() == "cold_shock").count(), 2);
    let ports = both(BodyEnvEventKind::Hypothermia);
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).unwrap();
    assert_eq!(r.events.iter().filter(|e| e.code.as_str() == "body_strain").count(), 2);
}

#[test]
fn kernel_heat_balance_and_heatstroke() {
    use crate::kernel::{heat_balance, HEATSTROKE_C};
    // cool still air at rest: the body loses heat; hot humid air at fight effort: it stores heat
    let rest = heat_balance(1.0, 15.0, 0.5, 0.0, 0.0, 1.0, 1.8).unwrap();
    assert!(rest.storage < 0.0, "{rest:?}");
    let hot = heat_balance(8.0, 45.0, 0.6, 0.0, 0.0, 1.0, 1.8).unwrap();
    assert!(hot.storage > 0.0 && hot.dry < 0.0, "{hot:?}");
    let sun = heat_balance(8.0, 45.0, 0.6, 0.0, 200.0, 1.0, 1.8).unwrap();
    assert!((sun.storage - hot.storage - 200.0).abs() < 1e-9 || sun.evap > hot.evap, "radiant heat adds load");
    assert!(heat_balance(f64::NAN, 30.0, 0.5, 0.0, 0.0, 1.0, 1.8).is_none());

    let k = KernelPorts::new();
    let rng = Stream::root(WorldSeed(1));
    let furnace = BodyEnv { air_c: Some(45.0), rh: Some(0.6), depth_m: Some(0.0), ..BodyEnv::default() };
    let mut s = sheet(p(1));
    let mut seen: Vec<(u32, BodyEnvEventKind)> = Vec::new();
    let mut cores = Vec::new();
    for i in 0..400u32 {
        let r = k.env_advance(&s, &pe(&furnace), 60.0, rng, 8.0).value().unwrap();
        seen.extend(r.events.iter().map(|e| (i, e.kind)));
        for e in &r.events {
            assert!(e.at_s >= 0.0 && e.at_s <= 60.0);
            assert_eq!(e.cause.as_ref().map(|c| c.as_str()), Some("heatstroke"));
        }
        s = r.sheet;
        cores.push(s.body.core_c.unwrap_or(37.0));
        if r.events.iter().any(|e| e.kind == BodyEnvEventKind::Death) {
            break;
        }
    }
    assert!(cores.windows(2).all(|w| w[1] >= w[0]), "core only rises in the furnace");
    let first = |k: BodyEnvEventKind| seen.iter().find(|x| x.1 == k).map(|x| x.0);
    let count = |k: BodyEnvEventKind| seen.iter().filter(|x| x.1 == k).count();
    assert!(first(BodyEnvEventKind::Heatstroke) < first(BodyEnvEventKind::Faint), "{seen:?}");
    assert!(first(BodyEnvEventKind::Faint) < first(BodyEnvEventKind::Death));
    assert_eq!((count(BodyEnvEventKind::Heatstroke), count(BodyEnvEventKind::Faint), count(BodyEnvEventKind::Death)), (1, 1, 1));

    // an overheated body cools back in cool air at rest, and the memo goes once it is normal
    let mut s = sheet(p(1));
    for _ in 0..10 {
        s = k.env_advance(&s, &pe(&furnace), 60.0, rng, 8.0).value().unwrap().sheet;
    }
    let hot_core = s.body.core_c.unwrap();
    assert!(hot_core > 37.5 && hot_core < HEATSTROKE_C + 3.0, "{hot_core}");
    let shade = BodyEnv { air_c: Some(15.0), rh: Some(0.5), wind_m_s: Some(2.0), depth_m: Some(0.0), ..BodyEnv::default() };
    let r = k.env_advance(&s, &pe(&shade), 60.0, rng, 1.0).value().unwrap();
    assert!(r.sheet.body.core_c.unwrap_or(37.0) < hot_core);
    let r = k.env_advance(&s, &pe(&shade), 6.0 * 3600.0, rng, 1.0).value().unwrap();
    assert!(r.sheet.body.core_c.is_none(), "back to normal: {:?}", r.sheet.body);
    // no humidity: the warm-core branch is skipped (no sweat model), nothing is invented
    let dry_unknown = BodyEnv { air_c: Some(45.0), depth_m: Some(0.0), ..BodyEnv::default() };
    let r = k.env_advance(&sheet(p(1)), &pe(&dry_unknown), 3600.0, rng, 8.0).value().unwrap();
    assert!(!r.events.iter().any(|e| e.kind == BodyEnvEventKind::Heatstroke));
}

/// The strain, the faint and the death of a body cooling in icy water are all named as in
/// `we_body::DeathCause`.
#[test]
fn kernel_cold_events_name_hypothermia() {
    let k = KernelPorts::new();
    let rng = Stream::root(WorldSeed(1));
    let ice = BodyEnv { water_c: Some(0.0), depth_m: Some(1.0), ..BodyEnv::default() };
    let of_cold = [BodyEnvEventKind::Hypothermia, BodyEnvEventKind::Faint, BodyEnvEventKind::Death];
    let mut s = sheet(p(1));
    let mut seen = Vec::new();
    for _ in 0..100u32 {
        let r = k.env_advance(&s, &pe(&ice), 600.0, rng, 1.0).value().unwrap();
        for e in r.events.iter().filter(|e| of_cold.contains(&e.kind)) {
            assert_eq!(e.cause.as_ref().map(|c| c.as_str()), Some("hypothermia"), "{e:?}");
            seen.push(e.kind);
        }
        s = r.sheet;
        if seen.contains(&BodyEnvEventKind::Death) {
            break;
        }
    }
    assert_eq!(seen, of_cold, "each once, in the order of a falling core");
}

#[test]
fn kernel_choke_faint_wake_and_death() {
    let choke = |e: &BodyEnv| PlaceEnv { airway: Airway::Compressed, ..pe(e) };
    let k = KernelPorts::new();
    let rng = Stream::root(WorldSeed(1));
    let land = BodyEnv { air_c: Some(20.0), depth_m: Some(0.0), ..BodyEnv::default() };
    let mut s = sheet(p(1));
    let mut faint_at = None;
    for i in 0..10u32 {
        let r = k.env_advance(&s, &choke(&land), 3.0, rng, 8.0).value().unwrap();
        assert!(r.sheet.conditions.is_empty(), "no memo conditions: {:?}", r.sheet.conditions);
        if let Some(e) = r.events.iter().find(|e| e.kind == BodyEnvEventKind::Faint) {
            assert_eq!(e.cause.as_ref().map(|c| c.as_str()), Some("asphyxia"));
            faint_at = faint_at.or(Some(i));
        }
        s = r.sheet;
        if faint_at.is_some() {
            break;
        }
    }
    assert_eq!(faint_at, Some(4), "15 s of compression in 3 s steps");
    assert!(s.body.choke_out_s.is_some());
    // the resolver marks the faint; released, the body comes to after 20 s
    s.conditions.insert(ck(cond::FAINTED), SheetCondition { level: 1, until_s: None });
    let mut woke_at = None;
    for i in 0..20u32 {
        let r = k.env_advance(&s, &pe(&land), 3.0, rng, 1.0).value().unwrap();
        assert!(r.sheet.body.breath_held_s.is_none(), "breath back once released");
        s = r.sheet;
        if r.events.iter().any(|e| e.kind == BodyEnvEventKind::Woke) {
            woke_at = Some(i);
            break;
        }
    }
    assert_eq!(woke_at, Some(6), "3 s steps reach 20 s on the 7th");
    assert!(s.body.choke_out_s.is_none());
    // a choke held for four minutes kills, once
    let mut s = sheet(p(1));
    let mut deaths = Vec::new();
    for i in 0..100u32 {
        let r = k.env_advance(&s, &choke(&land), 3.0, rng, 8.0).value().unwrap();
        deaths.extend(r.events.iter().filter(|e| e.kind == BodyEnvEventKind::Death).map(|_| i));
        s = r.sheet;
    }
    assert_eq!(deaths, vec![79]);
    // a fainted body with the neck compressed in deep water sinks: the head-under rule applies instead of
    // the choke, so it drowns and does not also die of the choke when the breath clock passes CHOKE_DEATH_S
    let warm = BodyEnv { water_c: Some(20.0), depth_m: Some(2.0), ..BodyEnv::default() };
    let sunk = PlaceEnv { airway: Airway::Compressed, statuses: [FightStatus::Fainted].into_iter().collect(), posture: Posture::LieDown, ..pe(&warm) };
    let mut s = sheet(p(1));
    let mut kinds = Vec::new();
    for i in 0..90u32 {
        let r = k.env_advance(&s, &sunk, 3.0, rng, 1.0).value().unwrap();
        if i == 0 {
            assert_eq!(r.sheet.body.breath_held_s, Some(3.0), "the breath clock runs once");
            for kind in [BodyEnvEventKind::Under, BodyEnvEventKind::Aspirate] {
                assert!(r.events.iter().any(|e| e.kind == kind), "{kind:?}: {:?}", r.events);
            }
        }
        assert!(r.events.iter().all(|e| e.cause.is_none()), "no asphyxia by the choke: {:?}", r.events);
        assert!(r.sheet.body.choke_out_s.is_none());
        kinds.extend(r.events.iter().map(|e| e.kind));
        s = r.sheet;
    }
    assert!(s.body.breath_held_s.unwrap() > crate::kernel::CHOKE_DEATH_S);
    assert!(kinds.contains(&BodyEnvEventKind::Drowned) && !kinds.contains(&BodyEnvEventKind::Death), "{kinds:?}");
}

#[test]
fn fight_choke_on_a_pinned_captive() {
    let ports = KernelPorts::new();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st.env.body.air_c = Some(20.0);
    let c = ctx();
    let pin = |st: &mut FightState| {
        st.grabbed.insert(p(1), Grab { target: p(2), what: GrabWhat::Body, item: None });
        let b = st.bodies.get_mut(&p(2)).unwrap();
        b.conditions.insert(ck(cond::GRABBED), SheetCondition { level: 1, until_s: None });
        b.conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
    };
    // without a keep there is no choke
    pin(&mut st);
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).unwrap();
    assert!(!r.events.iter().any(|e| e.code.as_str() == "choked"));
    let mut codes: Vec<(u32, String, serde_json::Value)> = Vec::new();
    for i in 0..120u32 {
        if !st.grabbed.contains_key(&p(1)) {
            pin(&mut st);
        }
        let moves: BTreeMap<ActorId, Move> = [mv(p(1), MoveKind::Keep, at(p(2)), TargetKind::Enemy)].into_iter().collect();
        let r = resolve_moment(&st, &moves, &c, &ports).expect("resolves");
        codes.extend(r.events.iter().filter(|e| e.actor == Some(p(2)) || e.code.as_str() == "choked").map(|e| (i, e.code.as_str().to_string(), e.data.get().clone())));
        assert!(!r.state.bodies[&p(2)].conditions.keys().any(|k| k.as_str() == "airway_shut"));
        st = r.state;
        if st.has_status(p(2), FightStatus::Dead) {
            break;
        }
    }
    let first = |c: &str| codes.iter().find(|x| x.1 == c).map(|x| x.0);
    assert!(first("choked").is_some(), "{codes:?}");
    let faint = codes.iter().find(|x| x.1 == "fainted").expect("choked out");
    assert_eq!(faint.2["cause"], serde_json::json!("asphyxia"));
    assert!(st.has_status(p(2), FightStatus::Fainted) && st.has_status(p(2), FightStatus::Dead), "native statuses");
    let died = codes.iter().find(|x| x.1 == "died").expect("a held choke kills");
    assert!(died.0 > faint.0);
    let cx = Cx { p: &ports, ctx: &c, m: st.moment };
    assert!(!crate::predicates::alive(&cx, &st, p(2)), "the death sticks");
    assert_eq!(codes.iter().filter(|x| x.1 == "died").count(), 1);
}

#[test]
fn body_env_death_sticks_over_later_moments() {
    // A body-port death (here: stub Death event once) is reported once; later moments keep it dead and
    // losses count it as killed.
    let st0 = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    ports.env_events.insert(p(2), vec![BodyEnvEventKind::Death]);
    let c = ctx();
    let mut st = st0;
    let mut died = 0;
    for _ in 0..6 {
        let r = run(&st, vec![], &ports, &c);
        died += has(&r, Code::Died, Some(p(2)));
        for e in r.events.iter().filter(|e| e.code.as_str() == "died" && e.actor == Some(p(2))) {
            assert!(e.data.get().get("cause").is_none(), "the port gave no cause: {e:?}");
        }
        st = r.state;
        ports.env_events.clear();
    }
    assert_eq!(died, 1);
    let cxx = cx(&ports, &c, st.moment);
    assert!(!crate::predicates::alive(&cxx, &st, p(2)));
    let l = crate::outcome::losses(&cxx, &st);
    assert_eq!(l.killed, vec![p(2)]);
    assert!(l.wounded.is_empty());
    // the death is the contract status, not a sheet condition
    assert!(st.has_status(p(2), FightStatus::Dead));
    assert!(st.bodies[&p(2)].conditions.is_empty(), "{:?}", st.bodies[&p(2)].conditions);
}

#[test]
fn choke_death_is_reported_once_over_more_moments() {
    let ports = KernelPorts::new();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    st.env.body.air_c = Some(20.0);
    let c = ctx();
    let mut died = 0;
    let mut after = 0;
    for _ in 0..140u32 {
        if let std::collections::btree_map::Entry::Vacant(v) = st.grabbed.entry(p(1)) {
            v.insert(Grab { target: p(2), what: GrabWhat::Body, item: None });
            let b = st.bodies.get_mut(&p(2)).unwrap();
            b.conditions.insert(ck(cond::GRABBED), SheetCondition { level: 1, until_s: None });
            b.conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
        }
        let moves: BTreeMap<ActorId, Move> = [mv(p(1), MoveKind::Keep, at(p(2)), TargetKind::Enemy)].into_iter().collect();
        let r = resolve_moment(&st, &moves, &c, &ports).expect("resolves");
        died += r.events.iter().filter(|e| e.code.as_str() == "died" && e.actor == Some(p(2))).count();
        st = r.state;
        if st.has_status(p(2), FightStatus::Dead) {
            after += 1;
            if after > 5 {
                break;
            }
        }
    }
    assert!(after > 5, "the choke killed and five more moments ran");
    assert_eq!(died, 1);
    let cxx = Cx { p: &ports, ctx: &c, m: st.moment };
    assert_eq!(crate::outcome::losses(&cxx, &st).killed, vec![p(2)]);
}

#[test]
fn unchased_leaver_keeps_going_until_out() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let exit = place(&mut st, 1, -60.0, 0.0, 1.0, FightPlaceKind::Exit);
    let ports = StubPorts::default();
    let blind = |_: ActorId, _: ActorId| false;
    let c = ctx().with_percepts(&blind);
    let flee = mv(p(1), MoveKind::Flee, Some(TargetRef::Zone(exit)), TargetKind::Place);
    let mut fled_events = 0;
    let mut out_at = None;
    for i in 0..12 {
        let r = run(&st, vec![flee.clone()], &ports, &c);
        fled_events += has(&r, Code::Fled, Some(p(1)));
        st = r.state;
        if i == 0 {
            assert!(st.has_status(p(1), FightStatus::Fled) && !st.has_status(p(1), FightStatus::Out));
        }
        if st.has_status(p(1), FightStatus::Out) {
            out_at = Some(i);
            break;
        }
    }
    assert!(out_at.is_some_and(|i| i > 0), "reaches the exit later: {out_at:?} at {:?}", st.arena.pos[&p(1)]);
    assert!(st.arena.pos[&p(1)].dist(Xy::new(-60.0, 0.0)) <= 1.0 + 1e-9);
    assert_eq!(fled_events, 2, "fled once unchased, once at the exit");
}

#[test]
fn dead_shock_save_kills_a_fainted_body() {
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    {
        let b = st.bodies.get_mut(&p(1)).unwrap();
        b.blood_lost_l = 1.5;
        b.conditions.insert(ck(cond::FAINTED), SheetCondition { level: 1, until_s: None });
        b.conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
    }
    let mut ports = StubPorts::default();
    ports.shock.insert(p(1), ShockEffect::Dead);
    let c = ctx();
    let r = run(&st, vec![], &ports, &c);
    assert_eq!(has(&r, Code::Died, Some(p(1))), 1);
    assert_eq!(has(&r, Code::Shock, Some(p(1))), 0, "no recovery");
    let b = &r.state.bodies[&p(1)];
    assert!(!b.conditions.keys().any(|k| k.as_str() == "dead"), "the death is a status, not a condition");
    assert!(b.conditions.contains_key(&ck(cond::FAINTED)), "the faint is not cleared");
    assert!(r.state.has_status(p(1), FightStatus::Out));
    // The contract statuses carry the faint and the death too (requests/we-fight.md 1, 15).
    assert!(r.state.has_status(p(1), FightStatus::Dead));
    assert!(!r.state.active().contains(&p(1)));
    let r2 = run(&r.state, vec![], &ports, &c);
    assert_eq!(has(&r2, Code::Died, None), 0);
}

#[test]
fn cold_shock_costs_the_reaction_for_free_strikes() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    let c = ctx();
    let retreat = mv(p(1), MoveKind::Retreat, at(p(2)), TargetKind::Enemy);
    let r = run(&st, vec![retreat.clone()], &ports, &c);
    assert_eq!(has(&r, Code::FreeStrike, Some(p(2))), 1, "control: the free strike happens");
    ports.env_events.insert(p(2), vec![BodyEnvEventKind::ColdShock]);
    let r = run(&st, vec![retreat], &ports, &c);
    assert_eq!(has(&r, Code::ColdShock, Some(p(2))), 1);
    assert_eq!(has(&r, Code::FreeStrike, Some(p(2))), 0, "gasping: no reaction left");
    assert!(r.ops.iter().any(|o| matches!(o, Op::Turn(a, t) if *a == p(2) && t.reaction == 0)));
}

/// A free strike is its own exchange: the attacker's strike and his free strike at the same leaver in one
/// moment are two records of the attack ledger with their own dice (they once shared the strike key).
#[test]
fn free_strike_is_its_own_exchange() {
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let moves: BTreeMap<ActorId, Move> = [mv(p(2), MoveKind::Strike, at(p(1)), TargetKind::Enemy), mv(p(1), MoveKind::Retreat, at(p(2)), TargetKind::Enemy)].into_iter().collect();
    let mut left = 0;
    for seed in 0..20u64 {
        let ports = KernelPorts::new();
        let c = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
        let r = resolve_moment(&st, &moves, &c, &ports).expect("resolves");
        let codes: Vec<&str> = r.events.iter().map(|e| e.code.as_str()).collect();
        // a free strike that lands has its own code, one that does not is a miss
        let blows = r.events.iter().filter(|e| e.actor == Some(p(2)) && matches!(e.code.as_str(), "hit" | "free_strike" | "miss" | "dodged" | "parried")).count();
        // who got away was struck at twice; only a blow that put him out keeps him from leaving
        if has(&r, Code::Retreat, Some(p(1))) == 1 {
            left += 1;
            assert_eq!(blows, 2, "seed {seed}: {codes:?}");
        }
        let ledger = ports.take_attacks();
        assert_eq!(ledger.len(), blows, "seed {seed}: every blow is an exchange: {codes:?}");
        let keys: BTreeSet<_> = ledger.iter().map(|x| x.key()).collect();
        assert_eq!(keys.len(), blows, "seed {seed}");
    }
    assert!(left > 0, "nobody left: the test shows nothing");
}

#[test]
fn breach_needs_an_enemy_line() {
    let mut st = state(&[(1, 0.0, -3.0, 1), (2, -5.0, 0.0, 2), (3, 0.4, 0.0, 1)]);
    let z = place(&mut st, 1, 0.0, 0.0, 0.2, FightPlaceKind::Gap);
    st.arena.places.get_mut(&z).unwrap().beyond = Some(Xy::new(0.0, 0.4));
    let ports = StubPorts::default();
    let c = ctx();
    let br = mv(p(1), MoveKind::Breach, Some(TargetRef::Zone(z)), TargetKind::Place);
    let r = run(&st, vec![br.clone()], &ports, &c);
    let e = r.events.iter().find(|e| e.code.as_str() == "breach_blocked").expect("blocked");
    assert_eq!(e.data.get()["why"], serde_json::json!("not_enemy_line"));
    // a line segment: members are the enemies along it, not every enemy near the end point
    let mut st2 = state(&[(1, 0.0, -3.0, 1), (2, -1.0, 0.0, 2), (4, 0.3, 0.6, 2)]);
    let z = place(&mut st2, 1, 0.0, 0.0, 0.2, FightPlaceKind::Gap);
    let pl = st2.arena.places.get_mut(&z).unwrap();
    pl.beyond = Some(Xy::new(0.0, 0.4));
    pl.line = Some((Xy::new(-2.0, 0.0), Xy::new(-0.5, 0.0)));
    let r = run(&st2, vec![mv(p(1), MoveKind::Breach, Some(TargetRef::Zone(z)), TargetKind::Place)], &ports, &c);
    assert_eq!(has(&r, Code::Breach, Some(p(1))), 1);
    assert!(r.state.rear[&p(1)].of.is_empty() || !r.state.rear[&p(1)].of.contains(&p(4)), "p4 is not on the line");
    // FightPlace.line_side: the line belongs to a side; enemies of another side are no line members
    let mut st3 = st2.clone();
    st3.sides.insert(p(5), SideId(3));
    st3.arena.places.get_mut(&z).unwrap().line_side = Some(SideId(3));
    let r = run(&st3, vec![mv(p(1), MoveKind::Breach, Some(TargetRef::Zone(z)), TargetKind::Place)], &ports, &c);
    let e = r.events.iter().find(|e| e.code.as_str() == "breach_blocked").expect("blocked: side 3 holds no line here");
    assert_eq!(e.data.get()["why"], serde_json::json!("not_enemy_line"));
    st3.arena.places.get_mut(&z).unwrap().line_side = Some(SideId(2));
    let r = run(&st3, vec![mv(p(1), MoveKind::Breach, Some(TargetRef::Zone(z)), TargetKind::Place)], &ports, &c);
    assert_eq!(has(&r, Code::Breach, Some(p(1))), 1, "side 2 holds the line");
}

#[test]
fn shove_down_target_is_automatic_and_stored_as_forced() {
    let mut st = state(&[(1, -0.5, 0.0, 1), (9, 0.0, 0.0, 2)]);
    st.bodies.get_mut(&p(9)).unwrap().conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
    let mut ports = StubPorts { fixed_roll: Some(1), ..StubPorts::default() };
    ports.grip_kg.insert(p(1), 30.0);
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Shove, at(p(9)), TargetKind::Enemy)], &ports, &c);
    assert_eq!(has(&r, Code::PushHeld, None), 0, "a prone body cannot hold");
    assert_eq!(has(&r, Code::Pushed, Some(p(9))), 1);
    let f = r.state.forced.get(&p(9)).expect("pushed is a stored forced move");
    assert_eq!(f.verb.as_str(), "pushed");
    assert_eq!(f.cause, ForcedCause::Pushed);
    assert!(r.effects.iter().any(|e| matches!(e, Effect::Forced { who, cause: ForcedCause::Pushed } if *who == p(9))));
    // the next forced phase recomputes and clears it
    let r2 = run(&r.state, vec![], &ports, &c);
    assert!(!r2.state.forced.contains_key(&p(9)));
}

#[test]
fn reusable_aid_item_stays() {
    let mut st = state(&[(1, 2.0, 0.5, 1), (3, 2.0, 0.0, 1), (9, 40.0, 0.0, 2)]);
    st.items.insert(ItemId(1), FightItem { kind: FightItemKind::Tourniquet, weapon: None, mass_kg: 0.1, width_m: None, pos: None, wet_mass_kg: None, consumed: false });
    st.gear.get_mut(&p(1)).unwrap().carried.push(ItemId(1));
    cut_arm(&mut st, p(3));
    let ports = StubPorts::default();
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Tourniquet, at(p(3)), TargetKind::AllyDown)], &ports, &c);
    assert_eq!(has(&r, Code::Aided, Some(p(1))), 1);
    assert!(r.state.items.contains_key(&ItemId(1)));
    let c2 = ctx();
    st.items.get_mut(&ItemId(1)).unwrap().consumed = true;
    let r = run(&st, vec![mv(p(1), MoveKind::Tourniquet, at(p(3)), TargetKind::AllyDown)], &ports, &c2);
    assert!(!r.state.items.contains_key(&ItemId(1)));
}

/// A helper (1) beside a downed ally (3) with the given bleeding wounds; the items are in the helper's gear.
fn beside_a_downed_ally(items: &[FightItemKind], wounds: &[(u64, BodyPart, WoundKind, f64)]) -> FightState {
    use we_contracts::body::Wound;
    let mut st = state(&[(1, 0.0, 0.5, 1), (3, 0.0, 0.0, 1), (9, 40.0, 0.0, 2)]);
    for (n, kind) in (1u64..).zip(items) {
        st.items.insert(ItemId(n), FightItem { kind: *kind, weapon: None, mass_kg: 0.1, width_m: None, pos: None, wet_mass_kg: None, consumed: true });
        st.gear.get_mut(&p(1)).unwrap().carried.push(ItemId(n));
    }
    let patient = st.bodies.get_mut(&p(3)).unwrap();
    patient.conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
    patient.wounds = wounds
        .iter()
        .map(|(id, part, kind, bleed_ml_min)| Wound { bleed_ml_min: *bleed_ml_min, ..Wound::new(we_contracts::keys::WoundId(*id), Some(*part), *kind, 2, we_core::time::Instant::at_minute(0)) })
        .collect();
    st
}

/// The effects of a tourniquet name the wounds of the tied limb, so the world ties no other limb.
#[test]
fn a_tourniquet_reports_only_the_wounds_of_the_tied_limb() {
    let ports = KernelPorts::new();
    let c = ctx();
    let aided = |wounds: &[(u64, BodyPart, WoundKind, f64)]| {
        let st = beside_a_downed_ally(&[FightItemKind::Tourniquet], wounds);
        let r = resolve_moment(&st, &[mv(p(1), MoveKind::Tourniquet, at(p(3)), TargetKind::AllyDown)].into_iter().collect(), &c, &ports).expect("resolves");
        r.effects.iter().filter_map(|e| if let Effect::Aid { who, wound, kind, .. } = e { Some((*who, wound.0, *kind)) } else { None }).collect::<Vec<_>>()
    };
    let chest = (3, BodyPart::Chest, WoundKind::Cut, 5.0);
    let bruise = (4, BodyPart::RightLeg, WoundKind::Blunt, 0.0);
    let got = aided(&[(1, BodyPart::RightArm, WoundKind::Cut, 8.0), (2, BodyPart::LeftArm, WoundKind::Cut, 20.0), chest, bruise]);
    assert_eq!(got, [(p(3), 2, AidKind::Tourniquet)]);
    assert!(aided(&[chest, bruise]).is_empty(), "no limb to tie");
}

/// With both items at hand a chest gets the bandage and a bleeding arm the tourniquet.
#[test]
fn a_helper_ties_only_a_limb_that_bleeds() {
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
    assert_eq!(chosen(&[chest, (2, BodyPart::LeftArm, WoundKind::Cut, 8.0)]), "tourniquet");
}

/// The default helper chooses an aid only when it has a wound to treat.
#[test]
fn the_default_helper_chooses_no_aid_without_a_wound_to_treat() {
    let ports = StubPorts::default();
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 1), (3, 10.0, 0.0, 2)]);
    st.bodies.get_mut(&p(2)).unwrap().conditions.insert(ck(cond::FAINTED), SheetCondition { level: 1, until_s: None });
    cut_arm(&mut st, p(2));
    for (n, kind) in [(1, FightItemKind::Bandage), (2, FightItemKind::Tourniquet)] {
        st.items.insert(ItemId(n), FightItem { kind, weapon: None, mass_kg: 0.1, width_m: None, pos: None, wet_mass_kg: None, consumed: true });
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
fn aid_state() -> FightState {
    let mut st = state(&[(1, 2.0, 0.5, 1), (3, 2.0, 0.0, 1), (9, 40.0, 0.0, 2)]);
    st.items.insert(ItemId(1), FightItem { kind: FightItemKind::Bandage, weapon: None, mass_kg: 0.1, width_m: None, pos: None, wet_mass_kg: None, consumed: true });
    st.gear.get_mut(&p(1)).unwrap().carried.push(ItemId(1));
    cut_arm(&mut st, p(3));
    st
}

/// The Aid effects of a moment: who, which wound, the degree.
fn aids(effects: &[Effect]) -> Vec<(ActorId, WoundId, Degree)> {
    effects.iter().filter_map(|e| match e { Effect::Aid { who, wound, degree, .. } => Some((*who, *wound, *degree)), _ => None }).collect()
}

/// REQ-BODY-10: the world's body gets the degree the port rolled, and the fight's sheet follows the port on
/// a failed aid too, so that both have the same bleeding.
#[test]
fn the_degree_of_an_aid_reaches_the_effect_and_the_sheet() {
    let st = aid_state();
    let c = ctx();
    let bandage = |ports: &StubPorts| run(&st, vec![mv(p(1), MoveKind::Bandage, at(p(3)), TargetKind::AllyUp)], ports, &c);
    let bleed = |r: &MomentResult| r.state.bodies[&p(3)].wounds[0].bleed_ml_min;
    for (done, degree, code) in [(true, Degree::Great, Code::Aided), (false, Degree::Failure, Code::AidFailed)] {
        let r = bandage(&StubPorts { aid_check: Some((done, Some(degree))), ..StubPorts::default() });
        assert_eq!(has(&r, code, Some(p(1))), 1, "{degree:?}");
        assert_eq!(aids(&r.effects), vec![(p(3), WoundId(1), degree)]);
        assert_eq!(bleed(&r), 20.0, "{degree:?}");
        assert!(!r.state.items.contains_key(&ItemId(1)), "{degree:?}: the bandage is on the wound");
    }
    // an aid done without a check is a success
    let r = bandage(&StubPorts::default());
    assert_eq!(aids(&r.effects), vec![(p(3), WoundId(1), Degree::Success)]);
    assert_eq!(bleed(&r), 0.0);
    // a failed aid that changed a wound and gives no degree is a gap, not a guess
    let r = bandage(&StubPorts { aid_check: Some((false, None)), ..StubPorts::default() });
    assert_eq!(has(&r, Code::Gap, Some(p(1))), 1);
    assert!(aids(&r.effects).is_empty());
    assert_eq!(bleed(&r), 40.0);
    assert!(r.state.items.contains_key(&ItemId(1)), "nothing was done with it");
}

/// A death by the body port or a shock shows only in the status, which the aid port does not get.
#[test]
fn the_dead_get_no_aid() {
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
fn the_kernel_aid_gives_the_degree_it_rolled() {
    let k = KernelPorts::new();
    let st = aid_state();
    let mut seen = BTreeSet::new();
    for i in 0..40u64 {
        let r = k.aid(&st.bodies[&p(1)], &st.bodies[&p(3)], AidKind::Bandage, Stream::root(WorldSeed(i))).value().unwrap();
        let degree = r.degree.expect("the kernel rolls a check");
        assert_eq!(degree.is_success(), r.done);
        seen.insert(degree);
    }
    assert!(seen.len() > 1, "{seen:?}");
}

/// REQ-FIGHT-2: the species card answers the `species can run` and `can swim` needs of the catalogue (s10 5.2).
#[test]
fn the_species_card_refuses_moves_the_body_cannot_do() {
    use crate::options::{gate, GateReason};
    let k = KernelPorts::new();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    st.env.body.depth_m = Some(1.5);
    let c = ctx();
    let cxx = Cx { p: &k, ctx: &c, m: 0 };
    let moves = [MoveKind::Flee, MoveKind::Float, MoveKind::Dive, MoveKind::Hold];
    for (card, allowed) in [
        (None, [true, true, true, true]),
        (Some(SpeciesCard { run: true, swim: true }), [true, true, true, true]),
        (Some(SpeciesCard { run: false, swim: true }), [false, true, true, true]),
        (Some(SpeciesCard { run: true, swim: false }), [true, false, false, true]),
    ] {
        let info = st.info.get_mut(&p(1)).unwrap();
        info.species = Some(SpeciesId(9));
        info.species_card = card;
        for (m, ok) in moves.iter().zip(allowed) {
            assert_eq!(gate(&cxx, &st, p(1), *m), if ok { Ok(()) } else { Err(GateReason::Species) }, "{card:?} {m:?}");
        }
    }
    let info = &st.info[&p(1)];
    let (can, why) = k.species_can(info, &MoveKind::Float.move_key(), 30.0);
    assert!(!can);
    assert_eq!(why.map(|w| w.as_str().to_string()).as_deref(), Some("species.cannot_swim"));
}

#[test]
fn reaction_order_uses_the_healthy_baseline() {
    let ports = KernelPorts::new();
    let c = ctx();
    let st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    let cxx = Cx { p: &ports, ctx: &c, m: 0 };
    // a healthy body of any age reacts at the base time against its own baseline
    let mut old = st.clone();
    old.bodies.get_mut(&p(2)).unwrap().age_years = 70.0;
    let r = crate::predicates::reaction_ms(&cxx, &old, p(2));
    assert!((r - c.params.base_reaction_ms).abs() < 1e-6, "{r}");
    // blood loss slows it
    let mut hurt = st.clone();
    hurt.bodies.get_mut(&p(1)).unwrap().blood_lost_l = 2.0;
    assert!(crate::predicates::reaction_ms(&cxx, &hurt, p(1)) >= crate::predicates::reaction_ms(&cxx, &hurt, p(2)));
}

mod props {
    use super::*;
    use proptest::prelude::*;

    fn moves_for(st: &FightState, kinds: &[u8]) -> Vec<(ActorId, Move)> {
        let ids: Vec<ActorId> = st.bodies.keys().copied().collect();
        ids.iter()
            .zip(kinds)
            .map(|(a, k)| {
                let foe = ids.iter().copied().find(|b| st.sides.get(b) != st.sides.get(a)).unwrap();
                match k % 5 {
                    0 => mv(*a, MoveKind::Strike, at(foe), TargetKind::Enemy),
                    1 => mv(*a, MoveKind::Shove, at(foe), TargetKind::Enemy),
                    2 => mv(*a, MoveKind::Grab, at(foe), TargetKind::Enemy),
                    3 => mv(*a, MoveKind::Approach, at(foe), TargetKind::Enemy),
                    _ => mv(*a, MoveKind::Hold, None, TargetKind::None),
                }
            })
            .collect()
    }

    fn arena(xs: &[(f64, f64)]) -> FightState {
        let rows: Vec<(u64, f64, f64, u64)> = xs.iter().enumerate().map(|(i, (x, y))| (i as u64 + 1, *x, *y, (i % 2) as u64 + 1)).collect();
        state(&rows)
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 48, .. ProptestConfig::default() })]

        /// Same seed and inputs give the same moment; input order of moves never matters; replaying the
        /// ops on the start state reproduces the end state; positions stay finite.
        #[test]
        fn moment_is_deterministic_order_free_and_replayable(
            seed in 0u64..1000,
            xs in proptest::collection::vec((-3.0f64..3.0, -3.0f64..3.0), 2..5),
            kinds in proptest::collection::vec(0u8..5, 4),
        ) {
            let st = with_r(arena(&xs));
            let ports = StubPorts::default();
            let c = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
            let moves = moves_for(&st, &kinds);
            let a = run(&st, moves.clone(), &ports, &c);
            let mut rev = moves.clone();
            rev.reverse();
            let b = run(&st, rev, &ports, &c);
            prop_assert_eq!(&a.events, &b.events);
            prop_assert_eq!(&a.state, &b.state);
            prop_assert_eq!(&a.effects, &b.effects);
            for p in a.state.arena.pos.values() {
                prop_assert!(p.x.is_finite() && p.y.is_finite());
            }
            let mut replay = st.clone();
            apply(&mut replay, &a.ops, &ports);
            replay.moment = a.state.moment;
            replay.time_s = a.state.time_s;
            replay.turns.clone_from(&a.state.turns);
            prop_assert_eq!(replay, a.state.clone());
            prop_assert_eq!(a.state.moment, st.moment + 1);
        }

        /// Kernel-backed fights are deterministic per seed and never leave negative blood loss.
        #[test]
        fn kernel_moment_deterministic(seed in 0u64..500, d in 0.3f64..3.0) {
            let ports = KernelPorts::new();
            let st = arena(&[(0.0, 0.0), (d, 0.0)]);
            let c = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
            let cxx = Cx { p: &ports, ctx: &c, m: 0 };
            let moves = choose_moves(&cxx, &st, &BTreeMap::new());
            let a = resolve_moment(&st, &moves, &c, &ports).unwrap();
            let b = resolve_moment(&st, &moves, &c, &ports).unwrap();
            prop_assert_eq!(&a.events, &b.events);
            prop_assert_eq!(&a.state, &b.state);
            for s in a.state.bodies.values() {
                prop_assert!(s.blood_lost_l >= 0.0 && s.blood_lost_l.is_finite());
            }
        }
    }
}

#[test]
fn retreat_walks_its_budget_straight_away_from_the_enemy() {
    // goldens:G4: a scene retreat was seen moving 0 m. The resolver itself moves the full walk
    // budget (s10 5.8: L = move_speed * step_s, straight away from the enemy); the 0 m came from the
    // scene clamping a fighter seated in an arena corner back onto the arena (w2 3.11 resolve).
    let st = state(&[(1, 1.0, 1.0, 1), (2, 4.0, 5.0, 2)]);
    let mut ports = StubPorts::default();
    ports.move_speed = Some(1.2);
    let c = ctx();
    let r = run(&st, vec![mv(p(1), MoveKind::Retreat, at(p(2)), TargetKind::Enemy)], &ports, &c);
    let e = r.events.iter().find(|e| e.code.as_str() == "retreat").expect("a retreat event");
    let to = r.state.arena.pos[&p(1)];
    let moved = Xy::new(1.0, 1.0).dist(to);
    assert!((moved - 3.6).abs() < 1e-9, "moved {moved} m, not 1.2 m/s * 3 s");
    assert!((e.data.get()["moved_m"].as_f64().unwrap() - moved).abs() < 1e-9, "the event tells the real distance");
    // straight away: the enemy, the start and the end point are on one line, the end farther off
    assert!((to.x - (1.0 - 0.6 * 3.6)).abs() < 1e-9 && (to.y - (1.0 - 0.8 * 3.6)).abs() < 1e-9, "{to:?}");
    assert_eq!(r.state.arena.pos[&p(2)], Xy::new(4.0, 5.0));
}

#[test]
fn a_loud_rear_blow_is_noticed_and_a_silent_one_is_not() {
    // s10 5.5 step 4 (SPEC5-03): a rear attacker is an occluded signal, not "always unaware".
    let st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2)]);
    let mut ports = StubPorts::default();
    ports.sectors.insert((p(2), p(1)), RelRaw::Rear);
    let c = ctx();
    let cxx = cx(&ports, &c, 0);
    let silent = crate::strike::strike(&cxx, &st, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(silent[0].code(), Some(Code::Hit));
    assert_eq!(silent[0].event.data.get()["aware"], serde_json::json!(false), "no blow sound: unseen and unheard");
    let mut loud = st.clone();
    loud.env.blow_db = Some(80.0);
    let out = crate::strike::strike(&cxx, &loud, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(out.last().unwrap().code(), Some(Code::Dodged), "heard from behind: a dodge");
    // a loud background masks the same blow
    loud.env.ambient_db = Some(90.0);
    let out = crate::strike::strike(&cxx, &loud, p(1), p(2), &mut BTreeMap::new(), false);
    assert_eq!(out[0].event.data.get()["aware"], serde_json::json!(false));

    // the kernel port: the same occluded signal, silent vs loud
    let k = KernelPorts::new();
    let obs = sheet(p(2));
    let env = st.env.clone();
    let quiet = FightSignal { distance_m: 0.5, size_m: 1.75, occluded: true, source_db: None, ambient_db: None };
    assert!(!k.passive_attention(&obs, &quiet, &env).value().unwrap().possible);
    let blow = FightSignal { source_db: Some(80.0), ..quiet.clone() };
    assert!(k.passive_attention(&obs, &blow, &env).value().unwrap().possible);
    // the background masks it there too: the blow is 86 dB at 0.5 m and is heard down to 6 dB under the noise
    let in_noise = |db: f64| k.passive_attention(&obs, &FightSignal { ambient_db: Some(db), ..blow.clone() }, &env).value().unwrap().possible;
    assert!(in_noise(90.0), "4 dB under the noise: still heard");
    assert!(!in_noise(100.0), "14 dB under the noise: masked");
    let seen = FightSignal { occluded: false, ..quiet.clone() };
    assert!(k.passive_attention(&obs, &seen, &env).value().unwrap().possible);
    // the size is the other's height: at 200 m a 5 cm shape is below the eye's resolution, a person is not
    let far_small = FightSignal { distance_m: 200.0, size_m: 0.05, occluded: false, source_db: None, ambient_db: None };
    let far_tall = FightSignal { size_m: 1.75, ..far_small.clone() };
    assert!(!k.passive_attention(&obs, &far_small, &env).value().unwrap().possible);
    assert!(k.passive_attention(&obs, &far_tall, &env).value().unwrap().possible);
    // the resolver hands the fight's own background to the kernel port
    let cxk = Cx { p: &k, ctx: &c, m: 0 };
    let hears = |st: &FightState| crate::strike::noticed(&cxk, st, p(2), p(1), true, Some(80.0)).value().unwrap();
    assert!(hears(&st));
    loud.env.ambient_db = Some(100.0);
    assert!(!hears(&loud), "masked by the fight's background");
    // the resolver fills that size in from the other's sheet, not from the observer's or a fixed one
    let mut far = state(&[(1, 0.0, 0.0, 1), (2, 200.0, 0.0, 2)]);
    let sees = |st: &FightState, a: ActorId, b: ActorId| crate::strike::noticed(&cxk, st, a, b, false, None).value().unwrap();
    assert!(sees(&far, p(2), p(1)));
    far.bodies.get_mut(&p(1)).unwrap().height_m = 0.05;
    assert!(!sees(&far, p(2), p(1)), "too small to see at 200 m");
}

#[test]
fn kernel_morale_reads_the_moments_events_and_its_stream() {
    // requests/we-fight.md item 6: the port gets the moment's events and a stream.
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 1), (3, 1.0, 0.0, 2)]);
    st.moment = 3;
    let k = KernelPorts::new();
    let died = FightEvent { code: we_contracts::actions::CodeKey::new("died").unwrap(), actor: Some(p(2)), target: None, forced: true, part: None, sound: None, moment: 3, data: we_contracts::simple::SimpleValue::NULL };
    let (mut calm, mut afraid) = (0, 0);
    for i in 0..200u64 {
        let rng = Stream::root(WorldSeed(i));
        // one on one, nobody hurt: no fear at all
        assert_eq!(k.morale(&st, p(1), &[], rng).value().unwrap().effect, FearState::Steady);
        match k.morale(&st, p(1), std::slice::from_ref(&died), rng).value().unwrap().effect {
            FearState::Steady => calm += 1,
            _ => afraid += 1,
        }
    }
    assert!(afraid > 0 && calm > 0, "an ally dying this moment frightens some draws: {afraid} / {calm}");
    // deterministic in the stream
    let rng = Stream::root(WorldSeed(5));
    assert_eq!(k.morale(&st, p(1), std::slice::from_ref(&died), rng), k.morale(&st, p(1), std::slice::from_ref(&died), rng));
}

#[test]
fn fainted_body_in_water_sinks_under_and_surfaces_out_of_it() {
    // requests/we-fight.md item 5: the body port sees statuses and posture and reports Under / Surfaced.
    // 0.8 m covers the face of a lying body only, so the sinking depends on the posture the resolver gives.
    let ports = KernelPorts::new().with_water(crate::kernel::WaterZone { center: Xy::new(10.0, 0.0), r_m: 3.0, depth_m: 0.8, flow_m_s: Xy::new(0.0, 0.0), undirected_ms: None });
    let mut st = state(&[(1, 10.0, 0.0, 1), (2, -20.0, 0.0, 2)]);
    st.env.body.water_c = Some(20.0);
    st.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
    st.bodies.get_mut(&p(1)).unwrap().conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
    let c = ctx();
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert!(r.state.has_status(p(1), FightStatus::Under), "{:?}", r.events);
    assert!(r.events.iter().any(|e| e.code.as_str() == "under" && e.actor == Some(p(1))));
    assert!(r.events.iter().any(|e| e.code.as_str() == "aspirated" && e.actor == Some(p(1))));
    // pulled onto land, it surfaces through the body port
    let mut st = r.state;
    st.arena.pos.insert(p(1), Xy::new(0.0, 0.0));
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert!(r.events.iter().any(|e| e.code.as_str() == "surfaced" && e.actor == Some(p(1))), "{:?}", r.events);
    assert!(!r.state.has_status(p(1), FightStatus::Under));
    assert!(r.state.bodies[&p(1)].body.breath_held_s.is_none() && r.state.bodies[&p(1)].body.immersed_s.is_none());
}

#[test]
fn kernel_morale_counts_the_dead_of_earlier_moments() {
    // A death by cold, heat or choking, a drowning and a faint of an earlier moment are only a status:
    // no event of this moment, no sheet condition and no wound shows them.
    let k = KernelPorts::new();
    let afraid = |st: &FightState| (0..200u64).filter(|i| k.morale(st, p(1), &[], Stream::root(WorldSeed(*i))).value().unwrap().effect != FearState::Steady).count();
    for gone in [FightStatus::Dead, FightStatus::Drowned, FightStatus::Fainted] {
        // two against one, nobody down: no fear; the ally down: fear on some draws, not on all
        let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 1), (3, 1.0, 0.0, 2)]);
        assert_eq!(afraid(&st), 0);
        st.status.entry(p(2)).or_default().insert(gone);
        let n = afraid(&st);
        assert!(n > 0 && n < 200, "an ally {gone:?} frightens some draws: {n}");
        // one against two: outnumbered; with one foe down it is one against one again
        let mut st = state(&[(1, 0.0, 0.0, 1), (2, 0.5, 0.0, 2), (3, 1.0, 0.0, 2)]);
        assert!(afraid(&st) > 0, "outnumbered");
        st.status.entry(p(2)).or_default().insert(gone);
        assert_eq!(afraid(&st), 0, "a foe {gone:?} does not outnumber anyone");
    }
}

#[test]
fn forced_move_reads_the_fainted_and_dead_statuses() {
    let c = ctx();
    // a faint carried by the status alone: the legs give way
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    let ports = StubPorts::default();
    assert_eq!(crate::forced::forced_for(&cx(&ports, &c, 0), &st, p(1), None).value().unwrap(), None);
    st.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
    let f = crate::forced::forced_for(&cx(&ports, &c, 0), &st, p(1), None).value().unwrap().expect("a forced move");
    assert_eq!((crate::forced::verb_of(&f), f.cause), (Some(ForcedVerb::Collapse), ForcedCause::Shock));

    // a current sweeps a body that cannot act, but a dead one (by status alone) has no forced move
    let river = StubPorts { water_x_min: Some(-1.0), flow: Xy::new(1.0, 0.0), swim_speed: 0.5, ..StubPorts::default() };
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 2)]);
    let f = crate::forced::forced_for(&cx(&river, &c, 0), &st, p(1), None).value().unwrap().expect("swept");
    assert_eq!(f.cause, ForcedCause::Swept);
    st.status.entry(p(1)).or_default().insert(FightStatus::Dead);
    assert_eq!(crate::forced::forced_for(&cx(&river, &c, 0), &st, p(1), None).value().unwrap(), None);
}

#[test]
fn water_of_the_body_env_alone_counts_for_a_shove_a_drag_and_the_current() {
    let ports = KernelPorts::new();
    let c = ctx();
    let cxk = Cx { p: &ports, ctx: &c, m: 0 };
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 5.0, 0.0, 1)]);
    place(&mut st, 1, 0.0, 0.0, 1.0, FightPlaceKind::Water);
    let ground = place(&mut st, 2, 8.0, 0.0, 1.0, FightPlaceKind::Ground);
    st.status.entry(p(2)).or_default().insert(FightStatus::Under);
    let under = |st: &FightState| crate::shove::landing(&cxk, st, p(1), Xy::new(0.0, 0.0)).iter().any(|e| e.code() == Some(Code::Under));
    assert!(!under(&st), "no water anywhere");
    st.env.body.depth_m = Some(2.5);
    assert!(under(&st), "shoved into 2.5 m");
    // no place is dry, so there is nowhere to drag a body to, and a drag does not bring its head up
    assert_eq!(crate::rescue::drag_dest(&cxk, &st, p(2)), None);
    st.arena.pos.insert(p(1), Xy::new(5.5, 0.0));
    st.arena.places.get_mut(&ground).unwrap().r_m = 10.0;
    let out = crate::rescue::drag(&cxk, &st, &[p(1)], p(2), ground, &mut BTreeMap::new());
    assert!(!out.iter().any(|e| e.code() == Some(Code::Dragged)), "{:?}", out.iter().map(|e| e.code()).collect::<Vec<_>>());
    // the flow goes where the env says: 90 degrees = east
    st.env.body.flow_ms = Some(2.0);
    st.env.body.flow_to = Some(Compass::new(90.0));
    let w = crate::options::water_here(&cxk, &st, Xy::new(0.0, 0.0)).expect("water");
    assert!((w.flow_m_s.x - 2.0).abs() < 1e-9 && w.flow_m_s.y.abs() < 1e-9, "{w:?}");
}

#[test]
fn water_of_the_body_env_alone_keeps_a_diver_under() {
    // The whole scene lies in water: only the body env carries the depth, the ports have no water map.
    let ports = KernelPorts::new();
    let c = ctx();
    let mut st = state(&[(1, 0.0, 0.0, 1), (2, 20.0, 0.0, 2)]);
    st.env.body.water_c = Some(20.0);
    st.env.body.depth_m = Some(2.5);
    st.status.entry(p(1)).or_default().insert(FightStatus::Under);
    let surfaced = |r: &MomentResult| has(r, Code::Surfaced, Some(p(1)));
    let r = resolve_moment(&st, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert!(r.state.has_status(p(1), FightStatus::Under), "{:?}", r.events);
    assert_eq!(surfaced(&r), 0, "{:?}", r.events);
    assert_eq!(r.state.bodies[&p(1)].body.breath_held_s, Some(3.0));
    // the breath runs on over the next moment
    let r = resolve_moment(&r.state, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert_eq!(r.state.bodies[&p(1)].body.breath_held_s, Some(6.0));
    // a float move is open in that water too, and brings the head up
    let float = [mv(p(1), MoveKind::Float, None, TargetKind::None)].into_iter().collect();
    let up = resolve_moment(&r.state, &float, &c, &ports).expect("resolves");
    assert_eq!((has(&up, Code::NoOption, None), surfaced(&up)), (0, 1), "{:?}", up.events);
    assert!(!up.state.has_status(p(1), FightStatus::Under));
    let next = resolve_moment(&up.state, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert!(next.state.bodies[&p(1)].body.breath_held_s.is_none(), "it breathes again");
    // no depth in the env and no water map: dry land, so the head comes up
    let mut dry = r.state;
    dry.env.body.depth_m = None;
    let r = resolve_moment(&dry, &BTreeMap::new(), &c, &ports).expect("resolves");
    assert_eq!(surfaced(&r), 1, "{:?}", r.events);
    assert!(!r.state.has_status(p(1), FightStatus::Under));
    assert!(r.state.bodies[&p(1)].body.breath_held_s.is_none());
}
