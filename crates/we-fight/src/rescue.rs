//! Rescue and aid (s10 5.10): dragging a body with summed carriers, bandage and tourniquet.

use crate::codes::{Code, Sound};
use crate::ctx::Cx;
use crate::defense::gap_ev;
use crate::ops::{Ev, Op};
use crate::options::{in_water, water_here};
use crate::predicates::*;
use crate::turns::{budget, Budgets};
use serde_json::json;
use we_contracts::actions::TargetRef;
use we_contracts::effect::Effect;
use we_contracts::fight::*;
use we_contracts::keys::{WoundId, ZoneId};
use we_contracts::scales::{AidKind, Degree, FightItemKind, FightPlaceKind, FightStatus, Medium};
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;

/// Where to drag a body: out of water to the nearest dry place that is not water or edge; on land to the
/// nearest exit (ties by dice).
pub fn drag_dest(cx: &Cx, st: &FightState, body: ActorId) -> Option<ZoneId> {
    let p0 = pos(st, body)?;
    let wet = in_water(cx, st, body).is_some();
    let mut rows: Vec<(f64, u32, ZoneId)> = st
        .arena
        .places
        .iter()
        .filter(|(_, pl)| {
            if wet {
                !matches!(pl.kind, FightPlaceKind::Water | FightPlaceKind::Edge) && water_here(cx, st, pl.pos).is_none()
            } else {
                pl.kind == FightPlaceKind::Exit
            }
        })
        .map(|(z, pl)| (p0.dist(pl.pos), cx.d100(("dest", cx.m, body, *z)), *z))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    rows.first().map(|r| r.2)
}

/// Mass to drag: the body, what it holds and carries, and armour rows the weapon table knows.
pub fn load_of(cx: &Cx, st: &FightState, body: ActorId) -> DragLoad {
    let water = in_water(cx, st, body).is_some();
    let mut m = st.bodies.get(&body).map_or(0.0, |s| s.mass_kg);
    if let Some(g) = st.gear.get(&body) {
        for i in g.hands.iter().flatten().chain(g.carried.iter()) {
            let dry = st.items.get(i).map_or(0.0, |x| x.mass_kg);
            // Soaked gear weighs its wet mass while the body is in water (FightItem.wet_mass_kg).
            let wet = st.items.get(i).and_then(|x| x.wet_mass_kg);
            m += if water { wet.map_or(dry, |w| w.max(dry)) } else { dry };
        }
        for k in &g.worn {
            if let Some(w) = cx.p.weapon(k).value() {
                m += w.mass_kg;
            }
        }
    }
    DragLoad { mass_kg: m, buoyancy_n: if water { st.info.get(&body).and_then(|i| i.buoyancy_n) } else { None }, medium: if water { Medium::Water } else { Medium::Air } }
}

/// Drag a body toward a destination with every carrier at it.
pub fn drag(cx: &Cx, st: &FightState, carriers: &[ActorId], body: ActorId, dest: ZoneId, b: &mut Budgets) -> Vec<Ev> {
    let m = cx.m;
    let bt = Some(TargetRef::Actor(body));
    let mut out = Vec::new();
    let mut team = Vec::new();
    for c in carriers {
        let at = matches!((dist(cx, st, *c, body).value(), arm_reach(cx, st, *c).value()), (Some(d), Some(r)) if d <= r + 1e-9);
        if able(cx, st, *c) && at && free_hands(st, *c) >= 1 {
            team.push(*c);
        } else {
            out.push(Ev::new(Code::DragFailed, m).actor(*c).target(bt.clone()).data(json!({"why": "not_at_body"})));
        }
    }
    if team.is_empty() {
        return out;
    }
    let load = load_of(cx, st, body);
    // order by force, ties by dice
    let mut rows: Vec<(f64, u32, ActorId)> = team
        .iter()
        .map(|c| (st.bodies.get(c).and_then(|s| cx.p.effective_force_n(s).value()).unwrap_or(0.0), cx.d100(("drag_order", m, body, *c)), *c))
        .collect();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let team: Vec<ActorId> = rows.into_iter().map(|r| r.2).collect();
    let mut prev = 0.0;
    let mut speed = 0.0;
    for k in 1..=team.len() {
        let sheets: Vec<ActorSheet> = team[..k].iter().filter_map(|c| st.bodies.get(c).cloned()).collect();
        let plan = match cx.p.drag_plan(&sheets, &load, &st.env) {
            Known::Value(p) => p,
            Known::Gap(g) => {
                out.push(gap_ev(cx, &g, Some(team[0])));
                return out;
            }
        };
        let code = if plan.speed_m_s > prev + 1e-12 { Code::DragAssist } else { Code::DragRedundant };
        out.push(Ev::new(code, m).actor(team[k - 1]).target(bt.clone()).data(json!({"speed_m_s": plan.speed_m_s, "carriers": k, "force_n": plan.force_n, "need_n": plan.need_n})));
        prev = prev.max(plan.speed_m_s);
        speed = plan.speed_m_s;
    }
    if speed <= 0.0 {
        for c in &team {
            out.push(Ev::new(Code::DragFailed, m).actor(*c).target(bt.clone()).data(json!({"why": "too_heavy"})));
        }
        return out;
    }
    let (Some(pb), Some(pl)) = (pos(st, body), st.arena.places.get(&dest)) else {
        out.push(gap_ev(cx, &Gap::new("fight.position").about(body), Some(team[0])));
        return out;
    };
    let left = team.iter().map(|c| budget(cx, st, b, *c).value().map_or(0.0, |t| t.move_m)).fold(f64::INFINITY, f64::min);
    let step = left.min(speed * cx.ctx.step_s).max(0.0);
    let to = toward(pb, pl.pos, step);
    let (dx, dy) = (to.x - pb.x, to.y - pb.y);
    let moved = pb.dist(to);
    for c in &team {
        crate::turns::spend_move(cx, st, b, *c, moved);
    }
    let arrived = to.dist(pl.pos) <= pl.r_m.max(1e-9);
    let mut ops = vec![Op::Pos(body, to)];
    for c in &team {
        if let Some(pc) = pos(st, *c) {
            ops.push(Op::Pos(*c, Xy::new(pc.x + dx, pc.y + dy)));
        }
    }
    let dry = water_here(cx, st, to).is_none();
    let exit = pl.kind == FightPlaceKind::Exit;
    if arrived && (dry || exit) {
        ops.push(Op::Status(body, FightStatus::Under, false));
        if exit {
            ops.push(Op::Status(body, FightStatus::Out, true));
            for c in &team {
                ops.push(Op::Status(*c, FightStatus::Out, true));
            }
        }
        for c in &team {
            ops.push(Op::Carried(*c, body));
        }
        out.push(Ev::new(Code::Dragged, m).actor(team[0]).target(bt).sound(Some(Sound::Drag)).data(json!({"moved_m": moved, "to": dest.0, "exit": exit, "carriers": team.len()})).ops(ops));
    } else {
        out.push(Ev::new(Code::DragMoved, m).actor(team[0]).target(bt).sound(Some(Sound::Drag)).data(json!({"moved_m": moved, "to": dest.0})).ops(ops));
    }
    out
}

/// Bandage or tourniquet: the item (hands or carried), a living patient and arm reach (unless self) are
/// needed; the port replaces the patient's sheet, also when the aid failed but changed a wound; a consumed
/// item disappears after a done aid. Returns events and Aid effects.
pub fn aid(cx: &Cx, st: &FightState, helper: ActorId, patient: ActorId, kind: AidKind) -> (Vec<Ev>, Vec<Effect>) {
    let m = cx.m;
    let pt = Some(TargetRef::Actor(patient));
    let item_kind = if kind == AidKind::Tourniquet { FightItemKind::Tourniquet } else { FightItemKind::Bandage };
    let Some(item) = item_of_kind(st, helper, item_kind) else {
        return (vec![Ev::new(Code::AidFailed, m).actor(helper).target(pt).data(json!({"why": "no_item"}))], vec![]);
    };
    // The patient may have died since the move was chosen. A death can show in the status alone, which the
    // port does not see.
    if !alive(cx, st, patient) {
        return (vec![Ev::new(Code::AidFailed, m).actor(helper).target(pt).data(json!({"why": "patient_dead"}))], vec![]);
    }
    if helper != patient {
        let near = matches!((dist(cx, st, helper, patient).value(), arm_reach(cx, st, helper).value()), (Some(d), Some(r)) if d <= r + 1e-9);
        if !near {
            return (vec![Ev::new(Code::AidFailed, m).actor(helper).target(pt).data(json!({"why": "too_far"}))], vec![]);
        }
    }
    let (Some(sh), Some(sp)) = (st.bodies.get(&helper), st.bodies.get(&patient)) else { return (vec![], vec![]) };
    let r = match cx.p.aid(sh, sp, kind, cx.key(("aid", m, helper, patient))) {
        Known::Value(r) => r,
        Known::Gap(g) => return (vec![gap_ev(cx, &g, Some(helper))], vec![]),
    };
    // Only a consumed item disappears (s10 5.10, FightItem.consumed).
    let consumed: Vec<Op> = if st.items.get(&item).is_some_and(|x| !x.consumed) { vec![] } else { vec![Op::ItemGone(item)] };
    // The world's body gets the aid of exactly the wounds the port treated, with the degree of the check (a
    // failed bandage may still have slowed one: the body rule applies the factor of the degree either way).
    // An aid done without a check is a plain success.
    let treated = |w: &we_contracts::body::Wound| r.sheet.wounds.iter().find(|x| x.id == w.id).is_some_and(|x| x.bleed_ml_min != w.bleed_ml_min || x.treated != w.treated || x.tourniquet_s != w.tourniquet_s);
    let wounds: Vec<WoundId> = sp.wounds.iter().filter(|w| treated(w)).map(|w| w.id).collect();
    let effects: Vec<Effect> = match r.degree.or(r.done.then_some(Degree::Success)) {
        Some(degree) => wounds.into_iter().map(|wound| Effect::Aid { who: patient, wound, kind, degree }).collect(),
        None if wounds.is_empty() => vec![],
        // A failed aid that changed a wound without a degree: the world's body could not follow the sheet.
        None => return (vec![gap_ev(cx, &Gap::new("fight.aid.degree").about(patient), Some(helper))], vec![]),
    };
    if r.done {
        (vec![Ev::new(Code::Aided, m).actor(helper).target(pt).data(json!({"kind": kind.key(), "item": item.0})).op(Op::Sheet(patient, r.sheet)).ops(consumed)], effects)
    } else {
        let why = r.reason.map(|c| c.as_str().to_string()).unwrap_or_else(|| "failed".into());
        let ev = Ev::new(Code::AidFailed, m).actor(helper).target(pt).data(json!({"why": why}));
        (vec![if r.sheet == *sp { ev } else { ev.op(Op::Sheet(patient, r.sheet)) }], effects)
    }
}
