//! Hold and cover (s10 5.6): the guard stance, body width, interception share and covering an ally.

use crate::codes::Code;
use crate::ctx::Cx;
use crate::ops::{Ev, Op};
use crate::predicates::*;
use crate::turns::{budget, Budgets};
use serde_json::json;
use we_contracts::fight::*;
use we_contracts::scales::{FightItemKind, FightStatus};
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;

/// Hold: reaction += action, action = 0, status Holding (defenses this moment = action + reaction).
pub fn hold(cx: &Cx, st: &FightState, a: ActorId, b: &mut Budgets) -> Vec<Ev> {
    match budget(cx, st, b, a) {
        Known::Value(t) => {
            t.reaction = t.reaction.saturating_add(t.action);
            t.action = 0;
            let t = t.clone();
            vec![Ev::new(Code::Holding, cx.m).actor(a).data(json!({"reaction": t.reaction})).op(Op::Status(a, FightStatus::Holding, true)).op(Op::Turn(a, t))]
        }
        Known::Gap(g) => vec![gap_ev(cx, &g, Some(a))],
    }
}

/// Body width: max(info.width_m, width of any shield in hand); gap if neither is known.
pub fn body_width(st: &FightState, a: ActorId) -> Known<f64> {
    let w = st.info.get(&a).and_then(|i| i.width_m);
    let shield = st.gear.get(&a).and_then(|g| {
        g.hands.iter().flatten().filter_map(|i| st.items.get(i)).filter(|i| i.kind == FightItemKind::Shield).filter_map(|i| i.width_m).reduce(f64::max)
    });
    Known::from_option(
        match (w, shield) {
            (Some(x), Some(y)) => Some(x.max(y)),
            (x, y) => x.or(y),
        },
        || Gap::new("fight.body_width").about(a),
    )
}

/// Share of the ward's angular width (seen from the attacker) that the coverer's body hides.
/// d_c >= d_w gives 0; aw = atan2(w_ward/2, d_w), ac = atan2(w_cov/2, d_c); theta = angle(att->cov) -
/// angle(att->ward) wrapped to [-pi, pi); overlap = max(0, min(aw, theta+ac) - max(-aw, theta-ac));
/// share = min(1, overlap / (2 aw)).
pub fn intercept_share(att: Xy, ward: Xy, cov: Xy, w_ward: f64, w_cov: f64) -> f64 {
    let dw = att.dist(ward);
    let dc = att.dist(cov);
    if dc >= dw || dw <= 0.0 {
        return 0.0;
    }
    let aw = math::atan2(w_ward / 2.0, dw);
    let ac = math::atan2(w_cov / 2.0, dc);
    let t_cov = math::atan2(cov.y - att.y, cov.x - att.x);
    let t_ward = math::atan2(ward.y - att.y, ward.x - att.x);
    let pi = std::f64::consts::PI;
    let mut th = t_cov - t_ward;
    th = (th + pi).rem_euclid(2.0 * pi) - pi;
    let overlap = (aw.min(th + ac) - (-aw).max(th - ac)).max(0.0);
    if aw <= 0.0 {
        return 0.0;
    }
    (overlap / (2.0 * aw)).min(1.0)
}

/// Gap event (deduplicated per moment by the resolver when actor-less).
pub fn gap_ev(cx: &Cx, g: &Gap, actor: Option<ActorId>) -> Ev {
    let mut e = Ev::new(Code::Gap, cx.m).data(json!({"what": g.code.as_str(), "about": g.subject}));
    if let Some(a) = actor {
        e = e.actor(a);
    }
    e
}

/// Nearest able enemy of 'a' (ties by dice).
pub fn nearest_enemy(cx: &Cx, st: &FightState, a: ActorId, tag: &str) -> Option<ActorId> {
    let mut rows: Vec<(f64, u32, ActorId)> = enemies(st, a)
        .into_iter()
        .filter(|e| able(cx, st, *e) && !out_of_it(st, *e))
        .filter_map(|e| dist(cx, st, a, e).value().map(|d| (d, cx.d100((tag, cx.m, a, e)), e)))
        .collect();
    rows.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    rows.first().map(|r| r.2)
}

/// Cover a ward: stand on the line between the ward and its nearest able enemy.
pub fn cover(cx: &Cx, st: &FightState, cov: ActorId, ward: ActorId, b: &mut Budgets) -> Vec<Ev> {
    let tgt = Some(we_contracts::actions::TargetRef::Actor(ward));
    let Some(enemy) = nearest_enemy(cx, st, ward, "cover_enemy") else {
        return vec![Ev::new(Code::Covered, cx.m).actor(cov).target(tgt).data(json!({"moved_m": 0.0})).op(Op::Cover(ward, cov))];
    };
    let (ww, wc) = match body_width(st, ward).zip(body_width(st, cov)) {
        Known::Value(x) => x,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(cov))],
    };
    let (Some(pw), Some(pe), Some(pc)) = (pos(st, ward), pos(st, enemy), pos(st, cov)) else {
        return vec![gap_ev(cx, &Gap::new("fight.position").about(cov), Some(cov))];
    };
    let off = ww / 2.0 + wc / 2.0;
    if pw.dist(pe) < off {
        return vec![Ev::new(Code::CoverFailed, cx.m).actor(cov).target(tgt).data(json!({"why": "no_room"}))];
    }
    let (ux, uy) = unit(pw, pe);
    let point = Xy::new(pw.x + ux * off, pw.y + uy * off);
    let need = pc.dist(point);
    let left = match budget(cx, st, b, cov) {
        Known::Value(t) => t.move_m,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(cov))],
    };
    if need > left + 1e-9 {
        return vec![Ev::new(Code::CoverFailed, cx.m).actor(cov).target(tgt).data(json!({"why": "too_far", "need_m": need, "left_m": left}))];
    }
    let t = match budget(cx, st, b, cov) {
        Known::Value(t) => {
            t.move_m = math::round_to((t.move_m - need).max(0.0), 3);
            t.clone()
        }
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(cov))],
    };
    let face = point.bearing_to(pe).unwrap_or_else(|| facing(st, cov));
    vec![Ev::new(Code::Covered, cx.m)
        .actor(cov)
        .target(tgt)
        .data(json!({"moved_m": need, "enemy": serde_json::to_value(enemy).unwrap_or_default()}))
        .op(Op::Pos(cov, point))
        .op(Op::Facing(cov, face))
        .op(Op::Cover(ward, cov))
        .op(Op::Turn(cov, t))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intercept_cases() {
        let s = intercept_share(Xy::new(0.0, 0.0), Xy::new(2.0, 0.0), Xy::new(1.0, 0.0), 0.5, 0.5);
        assert!((s - 1.0).abs() < 1e-12, "{s}");
        let s = intercept_share(Xy::new(0.0, 0.0), Xy::new(2.0, 0.0), Xy::new(1.0, 3.0), 0.5, 0.5);
        assert_eq!(s, 0.0);
        // coverer behind the ward
        assert_eq!(intercept_share(Xy::new(0.0, 0.0), Xy::new(2.0, 0.0), Xy::new(3.0, 0.0), 0.5, 0.5), 0.0);
        // half offset gives a partial share
        let s = intercept_share(Xy::new(0.0, 0.0), Xy::new(2.0, 0.0), Xy::new(1.0, 0.15), 0.5, 0.5);
        assert!(s > 0.0 && s < 1.0, "{s}");
    }
}
