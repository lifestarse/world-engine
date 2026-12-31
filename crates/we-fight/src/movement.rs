//! Movement (s10 5.8): approach, breach, withdraw, flee, retreat with free strikes, the escape rule, being
//! swept, and contested steps to places.

use crate::codes::{Code, Sound};
use crate::ctx::Cx;
use crate::defense::gap_ev;
use crate::ops::{apply, Ev, Op};
use crate::options::in_water;
use crate::predicates::*;
use crate::strike::{able_notices, free_strikes_on_way, strike};
use crate::turns::{budget, move_budget, spend_move, Budgets};
use serde_json::json;
use std::collections::BTreeMap;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::keys::ZoneId;
use we_contracts::scales::{FightPlaceKind, FightStatus, MoveMode, RelSide};
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;

/// The escape rule on open ground: he has got `moved_m` metres away in this moment, and no able enemy (not fled, captive
/// or surrendered) who perceives him goes after him or could get at him in the next moment; one in panic himself, or
/// without a quarrel with him, goes after nobody. Between walls nobody has escaped who is still inside: only an exit
/// lets him out. With no percept oracle, passive attention decides, the leaver being occluded when it is in the
/// enemy's rear (fix s10 9 #12).
pub fn escaped(
    cx: &Cx,
    st: &FightState,
    leaver: ActorId,
    chasers: &[ActorId],
    moved_m: f64,
) -> Known<bool> {
    if cx.ctx.walls_m.is_some()
        || !(moved_m > 0.0)
        || prone(st, leaver)
        || st.has_status(leaver, FightStatus::Frozen)
    {
        return Known::Value(false);
    }
    for e in enemies(st, leaver) {
        let after_him = chasers.contains(&e);
        if !able(cx, st, e)
            || out_of_it(st, e)
            || (!after_him
                && (st.has_status(e, FightStatus::Panic)
                    || !cx.ctx.bonds.foe(st, e, leaver)
                    || !can_get_at(cx, st, e, leaver)))
        {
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
        match able_notices(cx, st, e, leaver, rear, None) {
            Known::Value(true) => return Known::Value(false),
            Known::Value(false) => {}
            Known::Gap(g) => return Known::Gap(g),
        }
    }
    Known::Value(true)
}

fn fled_ev(cx: &Cx, who: ActorId, out: bool, how: &str) -> Ev {
    let mut e = Ev::new(Code::Fled, cx.m)
        .actor(who)
        .data(json!({"out": out, "how": how}))
        .op(Op::Status(who, FightStatus::Fled, true));
    if out {
        e = e.op(Op::Status(who, FightStatus::Out, true));
    }
    e
}

fn after_escape_rule(
    cx: &Cx,
    st: &FightState,
    who: ActorId,
    chasers: &[ActorId],
    moved_m: f64,
    how: &str,
    out: &mut Vec<Ev>,
) {
    if st.has_status(who, FightStatus::Fled) {
        return; // already fled: no second fled event before it reaches the exit
    }
    match escaped(cx, st, who, chasers, moved_m) {
        Known::Value(true) => out.push(fled_ev(cx, who, false, how)),
        Known::Value(false) => {}
        Known::Gap(g) => out.push(gap_ev(cx, &g, None)),
    }
}

/// Directions a man between walls looks for a way out in. // [NEW] numerical, not a rate
const WAYS: u32 = 16;

/// \[NEW\] Where one who runs or walks `l` metres from `from` comes to: straight away on open ground; between walls
/// along the way that takes him farthest from that enemy and past no other body. None = cornered: no way brings him
/// even the width of a body farther off.
pub fn way_from(cx: &Cx, st: &FightState, who: ActorId, from: ActorId, l: f64) -> Option<Xy> {
    let (p0, pe) = (pos(st, who)?, pos(st, from)?);
    let (ux, uy) = unit(pe, p0);
    let straight = Xy::new(p0.x + ux * l, p0.y + uy * l);
    let Some(side) = cx.ctx.walls_m else {
        return (l > 0.0).then_some(straight);
    };
    let inside = |p: Xy| Xy::new(p.x.max(0.0).min(side), p.y.max(0.0).min(side));
    let r = st.arena.body_r_m.unwrap_or(0.0);
    let bodies: Vec<Xy> = st
        .bodies
        .keys()
        .filter(|a| **a != who)
        .filter_map(|a| pos(st, *a))
        .collect();
    let free = |to: Xy| {
        bodies
            .iter()
            .all(|q| seg_dist(*q, p0, to) >= (2.0 * r).min(p0.dist(*q)) - 1e-9)
    };
    let around = (0..WAYS).map(|i| {
        let t = 2.0 * std::f64::consts::PI * f64::from(i) / f64::from(WAYS);
        Xy::new(
            p0.x + l * we_core::math::cos(t),
            p0.y + l * we_core::math::sin(t),
        )
    });
    let mut best: Option<(f64, Xy)> = None;
    for to in std::iter::once(straight).chain(around).map(inside) {
        let d = to.dist(pe);
        if d > p0.dist(pe) + r.max(1e-9) && free(to) && best.is_none_or(|(b, _)| d > b + 1e-9) {
            best = Some((d, to));
        }
    }
    best.map(|(_, to)| to)
}

/// \[NEW\] He can get out of reach of whoever menaces him by his own running: he is on his feet, nobody holds him and his
/// legs carry him, and either no foe who can get at him now is faster, or he is out of an exit before one catches him.
/// Between walls with no exit left to him nobody gets away from a foe who menaces him.
pub fn can_get_away(cx: &Cx, st: &FightState, who: ActorId) -> bool {
    if !able(cx, st, who) || prone(st, who) || held(st, who) || legs_fail(st, who) {
        return false;
    }
    let run_ms = |a: ActorId| {
        st.bodies
            .get(&a)
            .and_then(|s| cx.p.move_speed_m_s(s, MoveMode::Run).value())
    };
    // an unknown speed bars nobody from running
    let Some(mine) = run_ms(who) else { return true };
    if mine <= 0.0 {
        return false;
    }
    let after: Vec<ActorId> = st
        .bodies
        .keys()
        .copied()
        .filter(|e| menaces(cx, st, *e, who))
        .collect();
    // when the first of them has run him down, s; None = nobody does
    let caught_s = after
        .iter()
        .filter_map(|e| {
            let gain = run_ms(*e)? - mine;
            (gain > 1e-9).then(|| dist(cx, st, *e, who).value().unwrap_or(0.0) / gain)
        })
        .reduce(f64::min);
    let out_s = nearest_exit(cx, st, who).and_then(|z| {
        let way_m = pos(st, who)?.dist(st.arena.places.get(&z)?.pos);
        Some(way_m / mine + cx.ctx.exit_cost(who, z)?)
    });
    match (out_s, caught_s) {
        (Some(_), None) => true,
        (Some(out), Some(caught)) => out <= caught.max(cx.ctx.step_s),
        (None, Some(_)) => false,
        (None, None) => after.is_empty() || cx.ctx.walls_m.is_none(),
    }
}

/// Run free strikes against a leaver on his way to `to` and return (events, state after them, leaver still able).
fn leave(
    cx: &Cx,
    st: &FightState,
    who: ActorId,
    to: Option<Xy>,
    b: &mut Budgets,
) -> (Vec<Ev>, FightState, bool) {
    let mut evs = free_strikes_on_way(cx, st, who, to, b);
    let mut cur = st.clone();
    for e in &evs {
        apply(&mut cur, &e.ops, cx.p);
    }
    let felled = prone(&cur, who) && !prone(st, who);
    let ok = able(cx, &cur, who) && !felled;
    if felled {
        evs.push(
            Ev::new(Code::Fell, cx.m)
                .actor(who)
                .forced()
                .sound(Some(Sound::Fall)),
        );
    }
    if !ok {
        evs.push(
            Ev::new(Code::NoOption, cx.m)
                .actor(who)
                .data(json!({"key": "leave", "why": if felled { "fell" } else { "not_able" }})),
        );
    }
    (evs, cur, ok)
}

fn move_ev(
    cx: &Cx,
    who: ActorId,
    key: &str,
    target: Option<TargetRef>,
    to: Xy,
    moved: f64,
    sound: Sound,
) -> Ev {
    Ev::new(Code::Retreat, cx.m)
        .actor(who)
        .target(target)
        .sound(Some(sound))
        .data(json!({"move": key, "moved_m": moved}))
        .op(Op::Pos(who, to))
        .op(Op::Rear(who, None))
}

/// Move toward a place; through an exit: Fled + Out; else the escape rule. An exit takes the way to it and the time its door
/// needs (`FightCtx::exit_s`): who has not enough of the moment left stands at it and goes on in the next one.
#[allow(clippy::too_many_arguments)]
pub fn withdraw(
    cx: &Cx,
    st: &FightState,
    who: ActorId,
    place: ZoneId,
    mode: MoveMode,
    b: &mut Budgets,
    chasers: &[ActorId],
    key: &str,
) -> Vec<Ev> {
    let goal = st.arena.places.get(&place).map(|pl| pl.pos);
    let (mut out, cur, ok) = leave(cx, st, who, goal, b);
    if !ok {
        return out;
    }
    let Some(pl) = cur.arena.places.get(&place).cloned() else {
        out.push(
            Ev::new(Code::NoOption, cx.m)
                .actor(who)
                .data(json!({"key": key, "why": "no_place"})),
        );
        return out;
    };
    let Some(p0) = pos(&cur, who) else {
        out.push(gap_ev(
            cx,
            &Gap::new("fight.position").about(who),
            Some(who),
        ));
        return out;
    };
    let is_exit = pl.kind == FightPlaceKind::Exit;
    let cost_s = if is_exit {
        cx.ctx.exit_cost(who, place)
    } else {
        Some(0.0)
    };
    let Some(cost_s) = cost_s else {
        out.push(
            Ev::new(Code::NoOption, cx.m)
                .actor(who)
                .target(Some(TargetRef::Zone(place)))
                .data(json!({"key": key, "why": "door_locked"})),
        );
        return out;
    };
    let l = match move_budget(cx, &cur, b, who, mode) {
        Known::Value(l) => l,
        Known::Gap(g) => {
            out.push(gap_ev(cx, &g, Some(who)));
            return out;
        }
    };
    let rim = pl.r_m.max(1e-9);
    let at_it = p0.dist(pl.pos) <= rim;
    let to = toward(p0, pl.pos, l);
    let moved = p0.dist(to);
    // What is left of the moment at the exit; who stood at it already has the whole of it for the door.
    let step_s = cx.ctx.step_s;
    let left_s = if at_it || l <= 0.0 {
        step_s
    } else {
        step_s * (1.0 - moved / l)
    };
    spend_move(cx, &cur, b, who, moved);
    let snd = if mode == MoveMode::Walk {
        Sound::Steps
    } else {
        Sound::Running
    };
    out.push(move_ev(
        cx,
        who,
        key,
        Some(TargetRef::Zone(place)),
        to,
        moved,
        snd,
    ));
    let mut after = cur.clone();
    after.arena.pos.insert(who, to);
    if is_exit && to.dist(pl.pos) <= rim && left_s + 1e-9 >= cost_s.min(step_s) {
        out.push(fled_ev(cx, who, true, key));
    } else {
        after_escape_rule(cx, &after, who, chasers, moved, key, &mut out);
    }
    out
}

/// Nearest exit (ties by dice) that is not shut to him; between walls, one no able enemy stands in the way to.
pub fn nearest_exit(cx: &Cx, st: &FightState, who: ActorId) -> Option<ZoneId> {
    let p0 = pos(st, who)?;
    let r = st.arena.body_r_m.unwrap_or(0.0);
    let foes: Vec<Xy> = if cx.ctx.walls_m.is_some() {
        enemies(st, who)
            .into_iter()
            .filter(|e| able(cx, st, *e) && !out_of_it(st, *e))
            .filter_map(|e| pos(st, e))
            .collect()
    } else {
        Vec::new()
    };
    let mut rows: Vec<(f64, u32, ZoneId)> = st
        .arena
        .places
        .iter()
        .filter(|(z, pl)| {
            pl.kind == FightPlaceKind::Exit
                && cx.ctx.exit_cost(who, **z).is_some()
                && foes.iter().all(|q| seg_dist(*q, p0, pl.pos) >= 2.0 * r)
        })
        .map(|(z, pl)| (p0.dist(pl.pos), cx.d100(("exit", cx.m, who, *z)), *z))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    rows.first().map(|r| r.2)
}

/// Flee: to the given place or the nearest exit; with none, run away from the nearest able enemy.
pub fn flee(
    cx: &Cx,
    st: &FightState,
    who: ActorId,
    place: Option<ZoneId>,
    b: &mut Budgets,
    chasers: &[ActorId],
) -> Vec<Ev> {
    if let Some(z) = place.or_else(|| nearest_exit(cx, st, who)) {
        return withdraw(cx, st, who, z, MoveMode::Run, b, chasers, "flee");
    }
    let Some(e) = crate::defense::nearest_enemy(cx, st, who, "flee_from") else {
        // Nobody of the other side is left to run from.
        return if cx.ctx.walls_m.is_none() && !st.has_status(who, FightStatus::Fled) {
            vec![fled_ev(cx, who, false, "flee")]
        } else {
            Vec::new()
        };
    };
    away(cx, st, who, e, MoveMode::Run, b, chasers, "flee")
}

#[allow(clippy::too_many_arguments)]
fn away(
    cx: &Cx,
    st: &FightState,
    who: ActorId,
    from: ActorId,
    mode: MoveMode,
    b: &mut Budgets,
    chasers: &[ActorId],
    key: &str,
) -> Vec<Ev> {
    if pos(st, who).is_none() || pos(st, from).is_none() {
        return vec![gap_ev(
            cx,
            &Gap::new("fight.position").about(who),
            Some(who),
        )];
    }
    let l = match move_budget(cx, st, b, who, mode) {
        Known::Value(l) => l,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(who))],
    };
    // Who cannot get away does not turn his back either.
    let Some(to) = way_from(cx, st, who, from, l) else {
        return vec![Ev::new(Code::NoOption, cx.m)
            .actor(who)
            .data(json!({"key": "leave", "why": "cornered"}))];
    };
    let (mut out, cur, ok) = leave(cx, st, who, Some(to), b);
    if !ok {
        return out;
    }
    // A wound on the way makes the legs slower.
    let l = match move_budget(cx, &cur, b, who, mode) {
        Known::Value(l) => l,
        Known::Gap(g) => {
            out.push(gap_ev(cx, &g, Some(who)));
            return out;
        }
    };
    let Some(p0) = pos(&cur, who) else {
        return out;
    };
    let to = toward(p0, to, l);
    let l = p0.dist(to);
    spend_move(cx, &cur, b, who, l);
    let snd = if mode == MoveMode::Walk {
        Sound::Steps
    } else {
        Sound::Running
    };
    out.push(move_ev(
        cx,
        who,
        key,
        Some(TargetRef::Actor(from)),
        to,
        l,
        snd,
    ));
    let mut after = cur.clone();
    after.arena.pos.insert(who, to);
    after_escape_rule(cx, &after, who, chasers, l, key, &mut out);
    out
}

/// Retreat: walk straight away from an enemy (coincident: +x), free strikes first, then the escape rule.
pub fn retreat(
    cx: &Cx,
    st: &FightState,
    who: ActorId,
    enemy: ActorId,
    b: &mut Budgets,
    chasers: &[ActorId],
) -> Vec<Ev> {
    away(cx, st, who, enemy, MoveMode::Walk, b, chasers, "retreat")
}

/// Approach an enemy: stop where the weapon in hand reaches him, but not nearer than 2 body radii. An enemy on his guard
/// who reaches farther strikes at who comes in.
pub fn approach(
    cx: &Cx,
    st: &FightState,
    who: ActorId,
    enemy: ActorId,
    b: &mut Budgets,
) -> Vec<Ev> {
    let m = cx.m;
    let stop = match st.arena.body_r_m {
        Some(r) => (2.0 * r).max(melee_reach(cx, st, who).value().unwrap_or(0.0)),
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
        // The other came to him in the same moment: they stand face to face, as he wanted.
        let face = pos(st, who)
            .zip(pos(st, enemy))
            .and_then(|(a, b)| a.bearing_to(b))
            .unwrap_or_else(|| facing(st, who));
        return vec![Ev::new(Code::Approach, m)
            .actor(who)
            .on(enemy)
            .data(json!({"moved_m": 0.0, "left_m": 0.0}))
            .op(Op::Facing(who, face))];
    }
    let l = match move_budget(cx, st, b, who, MoveMode::Run) {
        Known::Value(l) => l,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(who))],
    };
    let (Some(p0), Some(pe)) = (pos(st, who), pos(st, enemy)) else {
        return vec![gap_ev(
            cx,
            &Gap::new("fight.position").about(who),
            Some(who),
        )];
    };
    let walk = l.min(d - stop).max(0.0);
    let to = toward(p0, pe, walk);
    spend_move(cx, st, b, who, walk);
    let face = to.bearing_to(pe).unwrap_or_else(|| facing(st, who));
    let mut out = vec![Ev::new(Code::Approach, m)
        .actor(who)
        .on(enemy)
        .sound(Some(Sound::Running))
        .data(json!({"moved_m": walk, "left_m": d - stop - walk}))
        .op(Op::Pos(who, to))
        .op(Op::Facing(who, face))];
    let mut cur = st.clone();
    for e in &out {
        apply(&mut cur, &e.ops, cx.p);
    }
    let on_guard: Vec<ActorId> = enemies(st, who)
        .into_iter()
        .filter(|e| {
            st.has_status(*e, FightStatus::Holding)
                && able(cx, st, *e)
                && !out_of_it(st, *e)
                && cx.ctx.bonds.foe(st, *e, who)
                && !spares(cx, st, *e, who)
        })
        .filter(|e| {
            let Some(r) = melee_reach(cx, st, *e).value() else {
                return false;
            };
            let far = |s: &FightState| dist(cx, s, *e, who).value();
            r > stop + 1e-9
                && far(st).is_some_and(|d| d > r + 1e-9)
                && far(&cur).is_some_and(|d| d <= r + 1e-9)
                && able_notices(cx, st, *e, who, false, None).value() == Some(true)
        })
        .collect();
    for e in order(cx, st, on_guard, "on_guard") {
        if !able(cx, &cur, who) {
            break;
        }
        let ready = match budget(cx, st, b, e) {
            Known::Value(t) => cx.p.spend(t, TurnSpend::Reaction, 1.0),
            Known::Gap(_) => false,
        };
        if ready {
            let evs = strike(cx, &cur, e, who, b, false);
            for x in &evs {
                apply(&mut cur, &x.ops, cx.p);
            }
            out.extend(evs);
        }
    }
    out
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
/// side flanks is no enemy line. The second list holds the enemies whose reach is unknown and who do not stand
/// on the line itself: nobody can tell whether they belong to it.
pub fn line_members(
    cx: &Cx,
    st: &FightState,
    who: ActorId,
    pl: &FightPlace,
) -> (Vec<ActorId>, Vec<(ActorId, Gap)>) {
    let (mut members, mut unknown) = (Vec::new(), Vec::new());
    for e in enemies(st, who) {
        if !able(cx, st, e)
            || out_of_it(st, e)
            || pl.line_side.is_some_and(|s| st.sides.get(&e) != Some(&s))
        {
            continue;
        }
        let Some(q) = pos(st, e) else { continue };
        let d = match pl.line {
            Some((a, b)) => seg_dist(q, a, b),
            None => q.dist(pl.pos) - pl.r_m,
        };
        if d <= 1e-9 {
            members.push(e); // on the line: a member whatever its reach
            continue;
        }
        match melee_reach(cx, st, e) {
            Known::Value(r) if d <= r + 1e-9 => members.push(e),
            Known::Value(_) => {}
            Known::Gap(g) => unknown.push((e, g)),
        }
    }
    (members, unknown)
}

/// Breach through a gap of an enemy line; rear contact with line members within reach of the end point. An
/// unknown reach is a gap event: of an enemy, it leaves that enemy out of the line; of the breacher (or of
/// every enemy that could form the line), there is no breach.
pub fn breach(cx: &Cx, st: &FightState, who: ActorId, place: ZoneId, b: &mut Budgets) -> Vec<Ev> {
    let m = cx.m;
    let tz = Some(TargetRef::Zone(place));
    let Some(pl) = st.arena.places.get(&place) else {
        return vec![Ev::new(Code::BreachBlocked, m)
            .actor(who)
            .target(tz)
            .data(json!({"why": "no_place"}))];
    };
    if pl.kind != FightPlaceKind::Gap {
        return vec![Ev::new(Code::BreachBlocked, m)
            .actor(who)
            .target(tz)
            .data(json!({"why": "not_gap"}))];
    }
    let occupied = st.bodies.keys().any(|x| {
        *x != who
            && alive(cx, st, *x)
            && !st.has_status(*x, FightStatus::Out)
            && pos(st, *x).is_some_and(|q| q.dist(pl.pos) <= pl.r_m)
    });
    if occupied {
        return vec![Ev::new(Code::BreachBlocked, m)
            .actor(who)
            .target(tz)
            .data(json!({"why": "occupied"}))];
    }
    let Some(p0) = pos(st, who) else {
        return vec![gap_ev(
            cx,
            &Gap::new("fight.position").about(who),
            Some(who),
        )];
    };
    let end = pl.beyond.unwrap_or(pl.pos);
    let path = p0.dist(pl.pos) + pl.pos.dist(end);
    let l = match move_budget(cx, st, b, who, MoveMode::Run) {
        Known::Value(l) => l,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(who))],
    };
    if path > l + 1e-9 {
        return vec![Ev::new(Code::BreachBlocked, m)
            .actor(who)
            .target(tz)
            .data(json!({"why": "too_far", "path_m": path, "budget_m": l}))];
    }
    let (members, unknown) = line_members(cx, st, who, pl);
    let mut out: Vec<Ev> = unknown
        .iter()
        .map(|(e, g)| gap_ev(cx, g, Some(*e)))
        .collect();
    if members.is_empty() {
        if !out.is_empty() {
            return out; // the line is unknown, not absent
        }
        return vec![Ev::new(Code::BreachBlocked, m)
            .actor(who)
            .target(tz)
            .data(json!({"why": "not_enemy_line"}))];
    }
    let my_reach = match melee_reach(cx, st, who) {
        Known::Value(r) => r,
        Known::Gap(g) => {
            out.push(gap_ev(cx, &g, Some(who)));
            return out;
        }
    };
    let of: Vec<ActorId> = members
        .into_iter()
        .filter(|e| pos(st, *e).is_some_and(|q| q.dist(end) <= my_reach + 1e-9))
        .collect();
    let facing_map: BTreeMap<ActorId, we_core::units::Compass> =
        of.iter().map(|e| (*e, facing(st, *e))).collect();
    spend_move(cx, st, b, who, path);
    let rear = RearInfo {
        of: of.clone(),
        facing: facing_map,
    };
    out.push(
        Ev::new(Code::Breach, m)
            .actor(who)
            .target(tz)
            .sound(Some(Sound::Running))
            .data(json!({"path_m": path, "behind": of.len()}))
            .op(Op::Pos(who, end))
            .op(Op::Rear(who, Some(rear))),
    );
    out
}

/// Swept by water: position += flow * step_s.
pub fn swept(cx: &Cx, st: &FightState, who: ActorId) -> Vec<Ev> {
    let Some(p0) = pos(st, who) else {
        return vec![];
    };
    let Some(w) = in_water(cx, st, who) else {
        return vec![];
    };
    let s = cx.ctx.step_s;
    let to = Xy::new(p0.x + w.flow_m_s.x * s, p0.y + w.flow_m_s.y * s);
    vec![Ev::new(Code::Swept, cx.m)
        .actor(who)
        .forced()
        .sound(Some(Sound::Splash))
        .data(json!({"depth_m": w.depth_m, "flow": [w.flow_m_s.x, w.flow_m_s.y]}))
        .op(Op::Pos(who, to))]
}

/// Contested steps and swims to places: per place the best (reaction, dice) moves, others lose the step.
pub fn settle_steps(
    cx: &Cx,
    st: &FightState,
    wants: &BTreeMap<ActorId, ZoneId>,
    swim: &[ActorId],
    b: &mut Budgets,
) -> Vec<Ev> {
    let m = cx.m;
    let mut out = Vec::new();
    let mut bids: BTreeMap<ZoneId, Vec<(f64, u32, ActorId)>> = BTreeMap::new();
    for (who, z) in wants {
        let tz = Some(TargetRef::Zone(*z));
        let Some(pl) = st.arena.places.get(z) else {
            out.push(
                Ev::new(Code::NoOption, m)
                    .actor(*who)
                    .target(tz)
                    .data(json!({"why": "no_place"})),
            );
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
            out.push(
                Ev::new(Code::NoOption, m)
                    .actor(*who)
                    .target(tz)
                    .data(json!({"why": "too_far"})),
            );
            continue;
        }
        let occupied = st.bodies.keys().any(|x| {
            x != who
                && !wants.contains_key(x)
                && able(cx, st, *x)
                && pos(st, *x).is_some_and(|q| q.dist(pl.pos) <= pl.r_m)
        });
        if occupied {
            out.push(
                Ev::new(Code::StepLost, m)
                    .actor(*who)
                    .target(tz)
                    .data(json!({"why": "occupied"})),
            );
            continue;
        }
        bids.entry(*z).or_default().push((
            reaction_ms(cx, st, *who),
            cx.d100(("place", m, *z, *who)),
            *who,
        ));
    }
    for (z, mut rows) in bids {
        rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let Some(pl) = st.arena.places.get(&z) else {
            continue;
        };
        let winner = rows[0].2;
        let p0 = pos(st, winner).unwrap_or(pl.pos);
        let moved = p0.dist(pl.pos);
        spend_move(cx, st, b, winner, moved);
        let (code, snd) = if swim.contains(&winner) {
            (Code::Swam, Sound::Splash)
        } else {
            (Code::Step, Sound::Steps)
        };
        out.push(
            Ev::new(code, m)
                .actor(winner)
                .target(Some(TargetRef::Zone(z)))
                .sound(Some(snd))
                .data(json!({"moved_m": moved}))
                .op(Op::Pos(winner, pl.pos))
                .op(Op::Rear(winner, None)),
        );
        for r in rows.iter().skip(1) {
            out.push(Ev::new(Code::StepLost, m).actor(r.2).target(Some(TargetRef::Zone(z))).data(json!({"why": "winner", "winner": serde_json::to_value(winner).unwrap_or_default()})));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::FightCtx;
    use crate::stub::{fight_state, StubPorts};
    use we_contracts::keys::{ItemId, SideId, WeaponKey};
    use we_contracts::scales::FightItemKind;
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;

    const GAP: ZoneId = ZoneId(1);

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    /// Fighter 1 south of a gap flanked by the enemies 2 and 3; those in 'odd' hold a weapon the catalogue
    /// does not know.
    fn state(odd: &[u64]) -> FightState {
        let at = [
            (p(1), Xy::new(0.0, -3.0), SideId(1)),
            (p(2), Xy::new(-0.4, 0.0), SideId(2)),
            (p(3), Xy::new(0.4, 0.0), SideId(2)),
        ];
        let gap = FightPlace {
            pos: Xy::new(0.0, 0.0),
            r_m: 0.2,
            kind: FightPlaceKind::Gap,
            beyond: Some(Xy::new(0.0, 0.4)),
            drop_m: None,
            line: None,
            line_side: None,
            surface: None,
        };
        let odd_item = FightItem {
            kind: FightItemKind::Weapon,
            weapon: Some(WeaponKey::new("no_such_weapon").unwrap()),
            mass_kg: 1.0,
            width_m: None,
            pos: None,
            wet_mass_kg: None,
            consumed: false,
            sharp: false,
            edge: 1.0,
        };
        let mut st = fight_state(&at);
        st.arena.places.insert(GAP, gap);
        for n in odd {
            st.items.insert(ItemId(*n), odd_item.clone());
            st.gear.insert(
                p(*n),
                Gear {
                    hands: vec![Some(ItemId(*n)), None],
                    worn: vec![],
                    carried: vec![],
                },
            );
        }
        st
    }

    /// The breach of fighter 1: (code, actor) of every event, and who it got behind (None = it did not move).
    fn breached(st: &FightState) -> (Vec<(Code, ActorId)>, Option<Vec<ActorId>>) {
        let ports = StubPorts::default();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let evs = breach(
            &Cx {
                p: &ports,
                ctx: &ctx,
                m: 0,
            },
            st,
            p(1),
            GAP,
            &mut Budgets::new(),
        );
        let behind = evs.iter().flat_map(|e| &e.ops).find_map(|o| match o {
            Op::Rear(_, Some(r)) => Some(r.of.clone()),
            _ => None,
        });
        (
            evs.iter()
                .map(|e| (e.code().unwrap(), e.event.actor.unwrap()))
                .collect(),
            behind,
        )
    }

    #[test]
    fn an_unknown_reach_in_a_breach_is_a_gap_not_zero_metres() {
        // control: both flank the gap
        assert_eq!(
            breached(&state(&[])),
            (vec![(Code::Breach, p(1))], Some(vec![p(2), p(3)]))
        );
        // nobody knows how far the flanking enemies reach: a gap each, not "no enemy line"
        assert_eq!(
            breached(&state(&[2, 3])),
            (vec![(Code::Gap, p(2)), (Code::Gap, p(3))], None)
        );
        // one known member makes the line; the other is reported and left out
        assert_eq!(
            breached(&state(&[2])),
            (
                vec![(Code::Gap, p(2)), (Code::Breach, p(1))],
                Some(vec![p(3)])
            )
        );
        // the breacher's own reach decides the rear contact: unknown, it does not go through without one
        assert_eq!(breached(&state(&[1])), (vec![(Code::Gap, p(1))], None));
    }

    #[test]
    fn an_enemy_on_the_line_is_a_member_whatever_its_reach() {
        let mut st = state(&[2]);
        st.arena.places.get_mut(&GAP).unwrap().line =
            Some((Xy::new(-2.0, 0.0), Xy::new(-0.2, 0.0)));
        assert_eq!(
            breached(&st),
            (vec![(Code::Breach, p(1))], Some(vec![p(2), p(3)]))
        );
    }
}
