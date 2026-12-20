//! Grapple (s10 5.9): grab, wrest, escape, keep, and dropping holds that movement pulled apart.

use crate::codes::{Code, Sound};
use crate::ctx::Cx;
use crate::defense::gap_ev;
use crate::ops::{cond, ck, Ev, Op};
use crate::predicates::*;
use crate::shove::contest;
use serde_json::json;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::keys::ItemId;
use we_contracts::scales::{FightStatus, GrabWhat, TargetKind};
use we_core::gap::{Gap, Known};
use we_core::id::ActorId;

/// Gripping force: grip_n = hold(sheet, {kind, mass}); whole body -> min(effective force, grip), else grip.
pub fn gripping(cx: &Cx, st: &FightState, a: ActorId, what: GrabWhat, mass_kg: f64, whole: bool) -> Known<f64> {
    let Some(s) = st.bodies.get(&a) else { return Known::Gap(Gap::new("fight.no_sheet").about(a)) };
    let grip = match cx.p.hold(s, &HoldWhat { kind: what, mass_kg }) {
        Known::Value(g) => g,
        Known::Gap(g) => return Known::Gap(g),
    };
    if whole {
        cx.p.effective_force_n(s).map(|f| f.min(grip))
    } else {
        Known::Value(grip)
    }
}

fn own_force(cx: &Cx, st: &FightState, a: ActorId) -> Known<f64> {
    match st.bodies.get(&a) {
        Some(s) => cx.p.effective_force_n(s),
        None => Known::Gap(Gap::new("fight.no_sheet").about(a)),
    }
}

fn mass(st: &FightState, a: ActorId) -> f64 {
    st.bodies.get(&a).map_or(0.0, |s| s.mass_kg)
}

fn grab_body_ops(holder: ActorId, target: ActorId) -> Vec<Op> {
    vec![Op::Grab(holder, Grab { target, what: GrabWhat::Body, item: None }), Op::Cond(target, ck(cond::GRABBED), true, None), Op::Status(target, FightStatus::Grabbed, true)]
}

/// Grab a body or an item.
pub fn grab(cx: &Cx, st: &FightState, a: ActorId, t: &TargetRef, kind: TargetKind) -> Vec<Ev> {
    let m = cx.m;
    let snd = Some(Sound::Scuffle);
    match t {
        TargetRef::Item(i) => {
            if let Some(h) = holder_of(st, *i) {
                if h != a {
                    return wrest(cx, st, a, *i);
                }
                return vec![Ev::new(Code::Kept, m).actor(a).target(Some(t.clone()))];
            }
            vec![Ev::new(Code::Grabbed, m).actor(a).target(Some(t.clone())).sound(snd).data(json!({"what": "item"})).op(Op::ItemTo(*i, Some(a), None))]
        }
        TargetRef::Actor(b) => {
            let b = *b;
            if !able(cx, st, b) || kind == TargetKind::AllyDown {
                return vec![Ev::new(Code::Grabbed, m).actor(a).on(b).sound(snd).data(json!({"what": "body", "contest": false})).ops(grab_body_ops(a, b))];
            }
            let (fa, fb) = match gripping(cx, st, a, GrabWhat::Body, mass(st, b), true).zip(own_force(cx, st, b)) {
                Known::Value(x) => x,
                Known::Gap(g) => return vec![gap_ev(cx, &g, Some(a))],
            };
            match contest(cx, st, a, fa, b, fb, cx.key(("grab", m, a, b))) {
                Known::Value(true) => vec![Ev::new(Code::Grabbed, m).actor(a).on(b).sound(snd).data(json!({"what": "body", "contest": true, "force_n": fa, "against_n": fb})).ops(grab_body_ops(a, b))],
                Known::Value(false) => vec![Ev::new(Code::GrabFailed, m).actor(a).on(b).sound(snd).data(json!({"force_n": fa, "against_n": fb}))],
                Known::Gap(g) => vec![gap_ev(cx, &g, Some(a))],
            }
        }
        _ => vec![Ev::new(Code::NoOption, m).actor(a).target(Some(t.clone())).data(json!({"key": "grab", "why": "target"}))],
    }
}

/// Wrest an item from its holder: whole-body grip against whole-body grip.
pub fn wrest(cx: &Cx, st: &FightState, a: ActorId, i: ItemId) -> Vec<Ev> {
    let m = cx.m;
    let t = Some(TargetRef::Item(i));
    let Some(h) = holder_of(st, i) else {
        return vec![Ev::new(Code::NoOption, m).actor(a).target(t).data(json!({"key": "wrest", "why": "not_held"}))];
    };
    let im = st.items.get(&i).map_or(0.0, |x| x.mass_kg);
    let (fa, fh) = match gripping(cx, st, a, GrabWhat::Item, im, true).zip(gripping(cx, st, h, GrabWhat::Item, im, true)) {
        Known::Value(x) => x,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(a))],
    };
    match contest(cx, st, a, fa, h, fh, cx.key(("wrest", m, a, h, i))) {
        Known::Value(true) => vec![Ev::new(Code::Wrested, m).actor(a).target(t).sound(Some(Sound::Scuffle)).data(json!({"from": serde_json::to_value(h).unwrap_or_default()})).op(Op::ItemTo(i, Some(a), None))],
        Known::Value(false) => vec![Ev::new(Code::WrestFailed, m).actor(a).target(t).sound(Some(Sound::Scuffle))],
        Known::Gap(g) => vec![gap_ev(cx, &g, Some(a))],
    }
}

fn release_ops(st: &FightState, holder: ActorId, target: ActorId) -> Vec<Op> {
    let mut ops = vec![Op::Release(holder)];
    let others = st.grabbed.iter().any(|(h, g)| *h != holder && g.target == target && g.what == GrabWhat::Body);
    if !others {
        ops.push(Op::Cond(target, ck(cond::GRABBED), false, None));
    }
    ops
}

/// A captive tries to break free. 'kept' = the holder chose keep on the captive (whole-body hold).
pub fn escape(cx: &Cx, st: &FightState, captive: ActorId, holder: ActorId, kept: bool) -> Vec<Ev> {
    let m = cx.m;
    if !st.grabbed.get(&holder).is_some_and(|g| g.target == captive) {
        return vec![];
    }
    if !able(cx, st, holder) {
        return vec![Ev::new(Code::Released, m).actor(captive).on(holder).forced().data(json!({"why": "holder_down"})).ops(release_ops(st, holder, captive))];
    }
    let (fc, fh) = match own_force(cx, st, captive).zip(gripping(cx, st, holder, GrabWhat::Body, mass(st, captive), kept)) {
        Known::Value(x) => x,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(captive))],
    };
    match contest(cx, st, captive, fc, holder, fh, cx.key(("escape", m, captive, holder))) {
        Known::Value(true) => {
            let mut out = vec![Ev::new(Code::Released, m).actor(captive).on(holder).forced().sound(Some(Sound::Scuffle)).data(json!({"force_n": fc, "against_n": fh})).ops(release_ops(st, holder, captive))];
            if kept {
                out.push(Ev::new(Code::KeptFailed, m).actor(holder).on(captive));
            }
            out
        }
        Known::Value(false) => vec![Ev::new(Code::Kept, m).actor(holder).on(captive).sound(Some(Sound::Scuffle)).data(json!({"force_n": fh, "against_n": fc, "whole": kept}))],
        Known::Gap(g) => vec![gap_ev(cx, &g, Some(captive))],
    }
}

/// Keep what one holds.
pub fn keep(cx: &Cx, st: &FightState, a: ActorId, t: &TargetRef) -> Vec<Ev> {
    let m = cx.m;
    match t {
        TargetRef::Item(_) => vec![Ev::new(Code::Kept, m).actor(a).target(Some(t.clone())).data(json!({"what": "item"}))],
        TargetRef::Actor(b) => {
            if st.grabbed.get(&a).is_some_and(|g| g.target == *b) {
                vec![Ev::new(Code::Kept, m).actor(a).on(*b).data(json!({"what": "body", "whole": true}))]
            } else {
                vec![Ev::new(Code::NoOption, m).actor(a).on(*b).data(json!({"key": "keep", "why": "not_held"}))]
            }
        }
        _ => vec![],
    }
}

/// Drop holds whose ends are farther apart than arm reach + body radius (a gap leaves the hold untouched).
pub fn release_far(cx: &Cx, st: &FightState) -> Vec<Ev> {
    let mut out = Vec::new();
    let r = st.arena.body_r_m.unwrap_or(0.0);
    for (h, g) in &st.grabbed {
        if g.what != GrabWhat::Body {
            continue;
        }
        let (Some(d), Some(reach)) = (dist(cx, st, *h, g.target).value(), arm_reach(cx, st, *h).value()) else { continue };
        if d > reach + r + 1e-9 {
            out.push(Ev::new(Code::Released, cx.m).actor(g.target).on(*h).data(json!({"why": "far", "distance_m": d})).ops(release_ops(st, *h, g.target)));
        }
    }
    out
}
