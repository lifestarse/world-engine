//! Shove and formation press (s10 5.7): summed forces, force contest, physical displacement, landing
//! outcomes (edge fall, water, footing).

use crate::codes::{Code, Sound};
use crate::ctx::Cx;
use crate::defense::gap_ev;
use crate::ops::{cond, ck, Ev, Op};
use crate::options::water_here;
use crate::predicates::*;
use crate::turns::{budget, Budgets};
use serde_json::json;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::keys::DurationKey;
use we_contracts::scales::{Difficulty, FightPlaceKind, FightStatus, Posture, SkillId, Surface};
use we_contracts::simple::SimpleValue;
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;

/// Force ratio at or above which physics decides without dice (p6 force_vs_force).
pub const FORCE_AUTO_RATIO: f64 = 8.0;

/// Distance covered from rest under a constant net force: x = 0.5 F/M t^2 (0 for F <= 0 or M <= 0).
pub fn displacement(net_n: f64, mass_kg: f64, t_s: f64) -> f64 {
    if net_n <= 0.0 || mass_kg <= 0.0 {
        return 0.0;
    }
    0.5 * net_n / mass_kg * t_s * t_s
}

/// Force against force with given forces (p6 rule): either side down -> automatic; ratio >= 8:1 or a force
/// <= 0 -> the stronger wins without dice; else opposed wrestling checks with +-clamp(15 log2(Fa/Fb), -45, 45).
/// When both forces are the sheets' own effective forces the 'force_vs_force' port decides.
pub fn contest(cx: &Cx, st: &FightState, a: ActorId, fa: f64, b: ActorId, fb: f64, key: we_core::rng::Stream) -> Known<bool> {
    let (Some(sa), Some(sb)) = (st.bodies.get(&a), st.bodies.get(&b)) else { return Known::Gap(Gap::new("fight.no_sheet")) };
    // p6: either side down (unable, prone or Under) -> automatic; both down -> nobody gives way.
    let (da, db) = (down(cx, st, a), down(cx, st, b));
    if da || db {
        return Known::Value(!da && db);
    }
    let own = matches!((cx.p.effective_force_n(sa).value(), cx.p.effective_force_n(sb).value()), (Some(x), Some(y)) if (x - fa).abs() < 1e-9 && (y - fb).abs() < 1e-9);
    if own {
        return cx.p.force_vs_force(sa, sb, key).map(|r| r.a_wins);
    }
    if fa <= 0.0 || fb <= 0.0 || fa.max(fb) / fa.min(fb) >= FORCE_AUTO_RATIO {
        return Known::Value(fa > fb);
    }
    let shift = math::clamp(15.0 * math::log2(fa / fb), -45.0, 45.0);
    let shift_i = shift.round() as i32;
    let ca = cx.p.check(sa, SkillId::WRESTLING, key.sub("a"), Difficulty::Average, &SimpleValue::NULL, &st.env, 0, 0, shift_i);
    let cb = cx.p.check(sb, SkillId::WRESTLING, key.sub("b"), Difficulty::Average, &SimpleValue::NULL, &st.env, 0, 0, -shift_i);
    match ca.zip(cb) {
        Known::Value((x, y)) => cx.p.opposed(&x, &y).map(|o| o.active_won),
        Known::Gap(g) => Known::Gap(g),
    }
}

/// The push chain of a formation from a lead: the lead, then whoever is behind, until nobody (cycle-safe).
pub fn push_chain(cx: &Cx, f: &Formation, lead: ActorId) -> Vec<ActorId> {
    let mut out = vec![lead];
    let mut cur = lead;
    while let Some(next) = cx.p.push_chain(f, cur) {
        if out.contains(&next) {
            break;
        }
        out.push(next);
        cur = next;
    }
    out
}

fn force(cx: &Cx, st: &FightState, a: ActorId) -> Known<f64> {
    if !able(cx, st, a) {
        return Known::Value(0.0);
    }
    match st.bodies.get(&a) {
        Some(s) => cx.p.effective_force_n(s),
        None => Known::Value(0.0),
    }
}

fn row_force(cx: &Cx, st: &FightState, row: &[ActorId]) -> Known<f64> {
    let mut sum = 0.0;
    for a in row {
        match force(cx, st, *a) {
            Known::Value(f) => sum += f,
            Known::Gap(g) => return Known::Gap(g),
        }
    }
    Known::Value(sum)
}

fn centroid(st: &FightState, ids: &[ActorId]) -> Option<Xy> {
    let ps: Vec<Xy> = ids.iter().filter_map(|a| pos(st, *a)).collect();
    if ps.is_empty() {
        return None;
    }
    let n = ps.len() as f64;
    Some(Xy::new(ps.iter().map(|p| p.x).sum::<f64>() / n, ps.iter().map(|p| p.y).sum::<f64>() / n))
}

/// What happens where a pushed body lands (edge, water, footing).
pub fn landing(cx: &Cx, st: &FightState, who: ActorId, at: Xy) -> Vec<Ev> {
    let m = cx.m;
    let Some(s) = st.bodies.get(&who) else { return vec![] };
    for (z, pl) in &st.arena.places {
        if at.dist(pl.pos) > pl.r_m {
            continue;
        }
        if pl.kind == FightPlaceKind::Edge {
            let Some(h) = pl.drop_m else {
                return vec![gap_ev(cx, &Gap::new("fight.edge.drop_m").about(z), Some(who))];
            };
            let surface = pl.surface.unwrap_or(Surface::Dry);
            let mut e = Ev::new(Code::OffEdge, m).actor(who).target(Some(TargetRef::Zone(*z))).forced().sound(Some(Sound::Fall)).data(json!({"drop_m": h, "surface": surface.key()}));
            match cx.p.fall_wound(s, h, surface, cx.key(("fall", m, who))) {
                Known::Value(Some(w)) => e = e.op(Op::Wound(who, w)),
                Known::Value(None) => {}
                Known::Gap(g) => return vec![e, gap_ev(cx, &g, Some(who))],
            }
            e = e.op(Op::Cond(who, ck(cond::PRONE), true, None));
            if let Some(b) = pl.beyond {
                e = e.op(Op::Pos(who, b));
            }
            return vec![e];
        }
        if pl.kind == FightPlaceKind::Water {
            let w = water_here(cx, st, at).unwrap_or(FightWater { depth_m: 0.0, flow_m_s: Xy::new(0.0, 0.0) });
            let mut e = Ev::new(Code::IntoWater, m).actor(who).target(Some(TargetRef::Zone(*z))).forced().sound(Some(Sound::Splash)).data(json!({"depth_m": w.depth_m, "flow": [w.flow_m_s.x, w.flow_m_s.y]}));
            let posture = if has_cond(s, cond::PRONE) { Posture::LieDown } else { Posture::Stand };
            let mut out = Vec::new();
            match cx.p.head_under(s, &w, posture) {
                Known::Value(true) => {
                    e = e.op(Op::Status(who, FightStatus::Under, true));
                    out.push(e);
                    out.push(Ev::new(Code::Under, m).actor(who).forced());
                }
                Known::Value(false) => out.push(e),
                Known::Gap(g) => {
                    out.push(e);
                    out.push(gap_ev(cx, &g, Some(who)));
                }
            }
            return out;
        }
    }
    // plain ground: keep the feet
    match cx.p.check(s, SkillId::ATHLETICS, cx.key(("footing", m, who)), Difficulty::Average, &SimpleValue::NULL, &st.env, 0, 0, 0) {
        Known::Value(c) if !c.degree.is_success() => {
            vec![Ev::new(Code::Fell, m).actor(who).forced().sound(Some(Sound::Fall)).op(Op::Cond(who, ck(cond::PRONE), true, None))]
        }
        Known::Value(_) => vec![],
        Known::Gap(g) => vec![gap_ev(cx, &g, Some(who))],
    }
}

/// Resolve one shove group (pushers on one target, plain or press) against the snapshot.
pub fn shove(cx: &Cx, st: &FightState, pushers: &[ActorId], target: ActorId, press: bool, b: &mut Budgets) -> Vec<Ev> {
    let m = cx.m;
    let mut ps: Vec<ActorId> = pushers.iter().copied().filter(|a| able(cx, st, *a)).collect();
    ps.sort();
    if ps.is_empty() || !st.bodies.contains_key(&target) {
        return vec![];
    }
    // rows
    let (mut row_a, mut row_t) = (ps.clone(), vec![target]);
    if press {
        let Some(f) = side(st, ps[0]).and_then(|s| st.formations.get(&s)) else {
            return vec![gap_ev(cx, &Gap::new("fight.press.no_formation").about(ps[0]), Some(ps[0]))];
        };
        let mut u = Vec::new();
        for p in &ps {
            u.extend(push_chain(cx, f, *p));
        }
        u.sort();
        u.dedup();
        row_a = u;
        if let Some(ft) = side(st, target).and_then(|s| st.formations.get(&s)) {
            row_t = push_chain(cx, ft, target);
            row_t.sort();
            row_t.dedup();
        }
    }
    let (fa, ft) = match row_force(cx, st, &row_a).zip(row_force(cx, st, &row_t)) {
        Known::Value(x) => x,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(ps[0]))],
    };
    // lead: strongest pusher, ties by dice
    let mut leads: Vec<(f64, u32, ActorId)> = ps.iter().map(|a| (force(cx, st, *a).value().unwrap_or(0.0), cx.d100(("lead", m, target, *a)), *a)).collect();
    leads.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    let lead = leads[0].2;
    let won = match contest(cx, st, lead, fa, target, ft, cx.key(("shove", m, lead, target))) {
        Known::Value(w) => w,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(lead))],
    };
    let snd = Some(Sound::Scuffle);
    if !won {
        return vec![Ev::new(Code::PushHeld, m).actor(lead).on(target).sound(snd).data(json!({"force_n": fa, "against_n": ft, "press": press}))];
    }
    let Some(sl) = st.bodies.get(&lead) else { return vec![] };
    let t = cx.p.duration_s(&DurationKey::new("shove").expect("valid"), sl).value().unwrap_or(1.0);
    let mass: f64 = row_t.iter().filter_map(|a| st.bodies.get(a)).map(|s| s.mass_kg).sum();
    let mut x = displacement(fa - ft, mass, t);
    if let Known::Value(tb) = budget(cx, st, b, lead) {
        x = x.min(tb.move_m.max(0.0));
    }
    let (Some(c), Some(pt)) = (centroid(st, &ps), pos(st, target)) else {
        return vec![gap_ev(cx, &Gap::new("fight.position").about(target), Some(lead))];
    };
    let (ux, uy) = unit(c, pt);
    let mut out = Vec::new();
    let mut moved: Vec<ActorId> = row_t.clone();
    for a in &row_a {
        if !moved.contains(a) {
            moved.push(*a);
        }
    }
    for a in &moved {
        if let Some(p0) = pos(st, *a) {
            let np = Xy::new(p0.x + ux * x, p0.y + uy * x);
            let pushed = row_t.contains(a);
            let code = if pushed { Code::Pushed } else { Code::Step };
            let mut e = Ev::new(code, m).actor(*a).sound(snd).data(json!({"moved_m": x, "dir": [ux, uy], "force_n": fa, "against_n": ft, "press": press})).op(Op::Pos(*a, np));
            if pushed {
                e = e.forced().target(Some(TargetRef::Actor(lead)));
            } else {
                e = e.target(Some(TargetRef::Actor(target)));
            }
            out.push(e);
        }
    }
    // Landing for every pushed body that moved (s10 5.7): the target and the rest of its row.
    {
        for a in row_t.iter().filter(|a| **a == target || x > 0.0) {
            if let Some(p0) = pos(st, *a) {
                let np = Xy::new(p0.x + ux * x, p0.y + uy * x);
                out.extend(landing(cx, st, *a, np));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displacement_formula() {
        assert!((displacement(140.0, 70.0, 1.0) - 1.0).abs() < 1e-12);
        assert_eq!(displacement(-5.0, 70.0, 1.0), 0.0);
    }
}
