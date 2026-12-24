//! Movement (s10 5.8): approach, breach, withdraw, flee, retreat with free strikes, the escape rule, being
//! swept, and contested steps to places.

use crate::codes::{Code, Sound};
use crate::ctx::Cx;
use crate::defense::gap_ev;
use crate::ops::{apply, Ev, Op};
use crate::options::in_water;
use crate::predicates::*;
use crate::strike::{free_strikes, noticed};
use crate::turns::{move_budget, spend_move, Budgets};
use serde_json::json;
use std::collections::BTreeMap;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::keys::ZoneId;
use we_contracts::scales::{FightPlaceKind, FightStatus, MoveMode, RelSide};
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;

/// The escape rule: Fled iff nobody chases AND no able enemy (not fled, captive or surrendered) perceives the
/// leaver. Distance is never the criterion. With no percept oracle, passive attention decides, the leaver
/// being occluded when it is in the enemy's rear (fix s10 9 #12).
pub fn escaped(cx: &Cx, st: &FightState, leaver: ActorId, chasers: &[ActorId]) -> Known<bool> {
    if !chasers.is_empty() {
        return Known::Value(false);
    }
    for e in enemies(st, leaver) {
        if !able(cx, st, e) || out_of_it(st, e) {
            continue;
        }
        let rear = if cx.ctx.percepts.is_some() {
            false
        } else {
            match rel_side(cx, st, e, leaver) {
                Known::Value(s) => s == RelSide::Rear,
                Known::Gap(g) => return Known::Gap(g),
            }
        };
        match noticed(cx, st, e, leaver, rear, None) {
            Known::Value(true) => return Known::Value(false),
            Known::Value(false) => {}
            Known::Gap(g) => return Known::Gap(g),
        }
    }
    Known::Value(true)
}

fn fled_ev(cx: &Cx, who: ActorId, out: bool, how: &str) -> Ev {
    let mut e = Ev::new(Code::Fled, cx.m).actor(who).data(json!({"out": out, "how": how})).op(Op::Status(who, FightStatus::Fled, true));
    if out {
        e = e.op(Op::Status(who, FightStatus::Out, true));
    }
    e
}

fn after_escape_rule(cx: &Cx, st: &FightState, who: ActorId, chasers: &[ActorId], how: &str, out: &mut Vec<Ev>) {
    if st.has_status(who, FightStatus::Fled) {
        return; // already fled: no second fled event before it reaches the exit
    }
    match escaped(cx, st, who, chasers) {
        Known::Value(true) => out.push(fled_ev(cx, who, false, how)),
        Known::Value(false) => {}
        Known::Gap(g) => out.push(gap_ev(cx, &g, None)),
    }
}

/// Run free strikes against a leaver and return (events, state after them, leaver still able).
fn leave(cx: &Cx, st: &FightState, who: ActorId, b: &mut Budgets) -> (Vec<Ev>, FightState, bool) {
    let evs = free_strikes(cx, st, who, b);
    let mut cur = st.clone();
    for e in &evs {
        apply(&mut cur, &e.ops, cx.p);
    }
    let ok = able(cx, &cur, who);
    (evs, cur, ok)
}

fn move_ev(cx: &Cx, who: ActorId, key: &str, target: Option<TargetRef>, to: Xy, moved: f64, sound: Sound) -> Ev {
    Ev::new(Code::Retreat, cx.m).actor(who).target(target).sound(Some(sound)).data(json!({"move": key, "moved_m": moved})).op(Op::Pos(who, to)).op(Op::Rear(who, None))
}

/// Move toward a place; at an exit: Fled + Out; else the escape rule.
#[allow(clippy::too_many_arguments)]
pub fn withdraw(cx: &Cx, st: &FightState, who: ActorId, place: ZoneId, mode: MoveMode, b: &mut Budgets, chasers: &[ActorId], key: &str) -> Vec<Ev> {
    let (mut out, cur, ok) = leave(cx, st, who, b);
    if !ok {
        return out;
    }
    let Some(pl) = cur.arena.places.get(&place).cloned() else {
        out.push(Ev::new(Code::NoOption, cx.m).actor(who).data(json!({"key": key, "why": "no_place"})));
        return out;
    };
    let Some(p0) = pos(&cur, who) else {
        out.push(gap_ev(cx, &Gap::new("fight.position").about(who), Some(who)));
        return out;
    };
    let l = match move_budget(cx, &cur, b, who, mode) {
        Known::Value(l) => l,
        Known::Gap(g) => {
            out.push(gap_ev(cx, &g, Some(who)));
            return out;
        }
    };
    let to = toward(p0, pl.pos, l);
    let moved = p0.dist(to);
    spend_move(cx, &cur, b, who, moved);
    let snd = if mode == MoveMode::Walk { Sound::Steps } else { Sound::Running };
    out.push(move_ev(cx, who, key, Some(TargetRef::Zone(place)), to, moved, snd));
    let mut after = cur.clone();
    after.arena.pos.insert(who, to);
    if pl.kind == FightPlaceKind::Exit && to.dist(pl.pos) <= pl.r_m.max(1e-9) {
        out.push(fled_ev(cx, who, true, key));
    } else {
        after_escape_rule(cx, &after, who, chasers, key, &mut out);
    }
    out
}

/// Nearest exit (ties by dice).
pub fn nearest_exit(cx: &Cx, st: &FightState, who: ActorId) -> Option<ZoneId> {
    let p0 = pos(st, who)?;
    let mut rows: Vec<(f64, u32, ZoneId)> = st
        .arena
        .places
        .iter()
        .filter(|(_, pl)| pl.kind == FightPlaceKind::Exit)
        .map(|(z, pl)| (p0.dist(pl.pos), cx.d100(("exit", cx.m, who, *z)), *z))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    rows.first().map(|r| r.2)
}

/// Flee: to the given place or the nearest exit; with none, run away from the nearest able enemy.
pub fn flee(cx: &Cx, st: &FightState, who: ActorId, place: Option<ZoneId>, b: &mut Budgets, chasers: &[ActorId]) -> Vec<Ev> {
    if let Some(z) = place.or_else(|| nearest_exit(cx, st, who)) {
        return withdraw(cx, st, who, z, MoveMode::Run, b, chasers, "flee");
    }
    let (mut out, cur, ok) = leave(cx, st, who, b);
    if !ok {
        return out;
    }
    let Some(e) = crate::defense::nearest_enemy(cx, &cur, who, "flee_from") else {
        after_escape_rule(cx, &cur, who, chasers, "flee", &mut out);
        return out;
    };
    away(cx, &cur, who, e, MoveMode::Run, b, chasers, "flee", out)
}

#[allow(clippy::too_many_arguments)]
fn away(cx: &Cx, cur: &FightState, who: ActorId, from: ActorId, mode: MoveMode, b: &mut Budgets, chasers: &[ActorId], key: &str, mut out: Vec<Ev>) -> Vec<Ev> {
    let (Some(p0), Some(pe)) = (pos(cur, who), pos(cur, from)) else {
        out.push(gap_ev(cx, &Gap::new("fight.position").about(who), Some(who)));
        return out;
    };
    let l = match move_budget(cx, cur, b, who, mode) {
        Known::Value(l) => l,
        Known::Gap(g) => {
            out.push(gap_ev(cx, &g, Some(who)));
            return out;
        }
    };
    let (ux, uy) = unit(pe, p0);
    let to = Xy::new(p0.x + ux * l, p0.y + uy * l);
    spend_move(cx, cur, b, who, l);
    let snd = if mode == MoveMode::Walk { Sound::Steps } else { Sound::Running };
    out.push(move_ev(cx, who, key, Some(TargetRef::Actor(from)), to, l, snd));
    let mut after = cur.clone();
    after.arena.pos.insert(who, to);
    after_escape_rule(cx, &after, who, chasers, key, &mut out);
    out
}

/// Retreat: walk straight away from an enemy (coincident: +x), free strikes first, then the escape rule.
pub fn retreat(cx: &Cx, st: &FightState, who: ActorId, enemy: ActorId, b: &mut Budgets, chasers: &[ActorId]) -> Vec<Ev> {
    let (out, cur, ok) = leave(cx, st, who, b);
    if !ok {
        return out;
    }
    away(cx, &cur, who, enemy, MoveMode::Walk, b, chasers, "retreat", out)
}

/// Approach an enemy: stop at 2 body radii (else arm reach).
pub fn approach(cx: &Cx, st: &FightState, who: ActorId, enemy: ActorId, b: &mut Budgets) -> Vec<Ev> {
    let m = cx.m;
    let stop = match st.arena.body_r_m {
        Some(r) => 2.0 * r,
        None => match arm_reach(cx, st, who) {
            Known::Value(r) => r,
            Known::Gap(g) => return vec![gap_ev(cx, &g, Some(who))],
        },
    };
    let d = match dist(cx, st, who, enemy) {
        Known::Value(d) => d,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(who))],
    };
    if d <= stop + 1e-12 {
        return vec![Ev::new(Code::NoOption, m).actor(who).on(enemy).data(json!({"key": "approach", "why": "adjacent"}))];
    }
    let l = match move_budget(cx, st, b, who, MoveMode::Run) {
        Known::Value(l) => l,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(who))],
    };
    let (Some(p0), Some(pe)) = (pos(st, who), pos(st, enemy)) else {
        return vec![gap_ev(cx, &Gap::new("fight.position").about(who), Some(who))];
    };
    let walk = l.min(d - stop).max(0.0);
    let to = toward(p0, pe, walk);
    spend_move(cx, st, b, who, walk);
    let face = to.bearing_to(pe).unwrap_or_else(|| facing(st, who));
    vec![Ev::new(Code::Approach, m).actor(who).on(enemy).sound(Some(Sound::Running)).data(json!({"moved_m": walk, "left_m": d - stop - walk})).op(Op::Pos(who, to)).op(Op::Facing(who, face))]
}

/// Distance from a point to a segment.
pub fn seg_dist(p: Xy, a: Xy, b: Xy) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l2 = dx * dx + dy * dy;
    if l2 <= 1e-18 {
        return p.dist(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0);
    p.dist(Xy::new(a.x + t * dx, a.y + t * dy))
}

/// Members of the enemy line a gap belongs to (s10 5.8 'gap of an enemy line'): able enemies of the breacher,
/// still in the fight, of the line's side when `FightPlace.line_side` names one, standing within their own
/// engagement reach of the line segment (or, with no segment, of the gap's rim). A gap nobody of the enemy
/// side flanks is no enemy line.
pub fn line_members(cx: &Cx, st: &FightState, who: ActorId, pl: &FightPlace) -> Vec<ActorId> {
    enemies(st, who)
        .into_iter()
        .filter(|e| able(cx, st, *e) && !out_of_it(st, *e))
        .filter(|e| pl.line_side.is_none_or(|s| st.sides.get(e) == Some(&s)))
        .filter(|e| {
            let Some(q) = pos(st, *e) else { return false };
            let r = melee_reach(cx, st, *e).value().unwrap_or(0.0);
            match pl.line {
                Some((a, b)) => seg_dist(q, a, b) <= r + 1e-9,
                None => q.dist(pl.pos) <= pl.r_m + r + 1e-9,
            }
        })
        .collect()
}

/// Breach through a gap of an enemy line; rear contact with line members within reach of the end point.
pub fn breach(cx: &Cx, st: &FightState, who: ActorId, place: ZoneId, b: &mut Budgets) -> Vec<Ev> {
    let m = cx.m;
    let tz = Some(TargetRef::Zone(place));
    let Some(pl) = st.arena.places.get(&place) else {
        return vec![Ev::new(Code::BreachBlocked, m).actor(who).target(tz).data(json!({"why": "no_place"}))];
    };
    if pl.kind != FightPlaceKind::Gap {
        return vec![Ev::new(Code::BreachBlocked, m).actor(who).target(tz).data(json!({"why": "not_gap"}))];
    }
    let occupied = st.bodies.keys().any(|x| *x != who && alive(cx, st, *x) && !st.has_status(*x, FightStatus::Out) && pos(st, *x).is_some_and(|q| q.dist(pl.pos) <= pl.r_m));
    if occupied {
        return vec![Ev::new(Code::BreachBlocked, m).actor(who).target(tz).data(json!({"why": "occupied"}))];
    }
    let Some(p0) = pos(st, who) else { return vec![gap_ev(cx, &Gap::new("fight.position").about(who), Some(who))] };
    let end = pl.beyond.unwrap_or(pl.pos);
    let path = p0.dist(pl.pos) + pl.pos.dist(end);
    let l = match move_budget(cx, st, b, who, MoveMode::Run) {
        Known::Value(l) => l,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(who))],
    };
    if path > l + 1e-9 {
        return vec![Ev::new(Code::BreachBlocked, m).actor(who).target(tz).data(json!({"why": "too_far", "path_m": path, "budget_m": l}))];
    }
    let members = line_members(cx, st, who, pl);
    if members.is_empty() {
        return vec![Ev::new(Code::BreachBlocked, m).actor(who).target(tz).data(json!({"why": "not_enemy_line"}))];
    }
    let my_reach = melee_reach(cx, st, who).value().unwrap_or(0.0);
    let of: Vec<ActorId> = members.into_iter().filter(|e| pos(st, *e).is_some_and(|q| q.dist(end) <= my_reach + 1e-9)).collect();
    let facing_map: BTreeMap<ActorId, we_core::units::Compass> = of.iter().map(|e| (*e, facing(st, *e))).collect();
    spend_move(cx, st, b, who, path);
    let rear = RearInfo { of: of.clone(), facing: facing_map };
    vec![Ev::new(Code::Breach, m).actor(who).target(tz).sound(Some(Sound::Running)).data(json!({"path_m": path, "behind": of.len()})).op(Op::Pos(who, end)).op(Op::Rear(who, Some(rear)))]
}

/// Swept by water: position += flow * step_s.
pub fn swept(cx: &Cx, st: &FightState, who: ActorId) -> Vec<Ev> {
    let Some(p0) = pos(st, who) else { return vec![] };
    let Some(w) = in_water(cx, st, who) else { return vec![] };
    let s = cx.ctx.step_s;
    let to = Xy::new(p0.x + w.flow_m_s.x * s, p0.y + w.flow_m_s.y * s);
    vec![Ev::new(Code::Swept, cx.m).actor(who).forced().sound(Some(Sound::Splash)).data(json!({"depth_m": w.depth_m, "flow": [w.flow_m_s.x, w.flow_m_s.y]})).op(Op::Pos(who, to))]
}

/// Contested steps and swims to places: per place the best (reaction, dice) moves, others lose the step.
pub fn settle_steps(cx: &Cx, st: &FightState, wants: &BTreeMap<ActorId, ZoneId>, swim: &[ActorId], b: &mut Budgets) -> Vec<Ev> {
    let m = cx.m;
    let mut out = Vec::new();
    let mut bids: BTreeMap<ZoneId, Vec<(f64, u32, ActorId)>> = BTreeMap::new();
    for (who, z) in wants {
        let tz = Some(TargetRef::Zone(*z));
        let Some(pl) = st.arena.places.get(z) else {
            out.push(Ev::new(Code::NoOption, m).actor(*who).target(tz).data(json!({"why": "no_place"})));
            continue;
        };
        let Some(p0) = pos(st, *who) else { continue };
        let is_swim = swim.contains(who);
        let l = if is_swim {
            match (st.bodies.get(who), in_water(cx, st, *who)) {
                (Some(s), Some(w)) => cx.p.swim_speed_m_s(s, &w).map(|v| v * cx.ctx.step_s),
                _ => Known::Value(0.0),
            }
        } else {
            move_budget(cx, st, b, *who, MoveMode::Run)
        };
        let l = match l {
            Known::Value(l) => l,
            Known::Gap(g) => {
                out.push(gap_ev(cx, &g, Some(*who)));
                continue;
            }
        };
        if p0.dist(pl.pos) > l + 1e-9 {
            out.push(Ev::new(Code::NoOption, m).actor(*who).target(tz).data(json!({"why": "too_far"})));
            continue;
        }
        let occupied = st.bodies.keys().any(|x| x != who && !wants.contains_key(x) && able(cx, st, *x) && pos(st, *x).is_some_and(|q| q.dist(pl.pos) <= pl.r_m));
        if occupied {
            out.push(Ev::new(Code::StepLost, m).actor(*who).target(tz).data(json!({"why": "occupied"})));
            continue;
        }
        bids.entry(*z).or_default().push((reaction_ms(cx, st, *who), cx.d100(("place", m, *z, *who)), *who));
    }
    for (z, mut rows) in bids {
        rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let Some(pl) = st.arena.places.get(&z) else { continue };
        let winner = rows[0].2;
        let p0 = pos(st, winner).unwrap_or(pl.pos);
        let moved = p0.dist(pl.pos);
        spend_move(cx, st, b, winner, moved);
        let (code, snd) = if swim.contains(&winner) { (Code::Swam, Sound::Splash) } else { (Code::Step, Sound::Steps) };
        out.push(Ev::new(code, m).actor(winner).target(Some(TargetRef::Zone(z))).sound(Some(snd)).data(json!({"moved_m": moved})).op(Op::Pos(winner, pl.pos)).op(Op::Rear(winner, None)));
        for r in rows.iter().skip(1) {
            out.push(Ev::new(Code::StepLost, m).actor(r.2).target(Some(TargetRef::Zone(z))).data(json!({"why": "winner", "winner": serde_json::to_value(winner).unwrap_or_default()})));
        }
    }
    out
}
