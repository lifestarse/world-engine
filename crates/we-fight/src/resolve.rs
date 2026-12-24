//! Moment resolution (s10 5.3): eleven phases over one start-of-moment state, all fighters at once.
//!
//! Phases: forced -> guard -> strike (one frozen snapshot) -> wounds (all at once) -> shock -> drag ->
//! body_env -> fear -> displace -> breach -> step; then holds pulled apart are released and the clock
//! advances. Inside a phase the order is (reaction time, keyed dice, id), never input or map order.

use crate::catalog::MoveKind;
use crate::codes::{Code, ForcedVerb};
use crate::ctx::{Cx, FightCtx};
use crate::defense::{cover, gap_ev, hold, nearest_enemy};
use crate::forced::{fear_state, forced_for, verb_of};
use crate::grapple::{escape, grab, keep, release_far, wrest};
use crate::movement::{approach, breach, flee, retreat, settle_steps, swept, withdraw};
use crate::ops::{apply_op, cond, ck, Ev, Op};
use crate::options::{fill_target, in_water};
use crate::predicates::*;
use crate::rescue::{aid, drag, drag_dest};
use crate::shove::shove;
use crate::strike::{beast_attack, strike};
use crate::turns::{budget, Budgets};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::TargetRef;
use we_contracts::effect::{Effect, WoundSpec};
use we_contracts::fight::*;
use we_contracts::keys::ZoneId;
use we_contracts::scales::{AidKind, Airway, BodyEnvEventKind, FearState, FightStatus, Posture, ShockEffect, VitalStatus};
use we_core::gap::Known;
use we_core::id::ActorId;

/// Errors of a moment call (bad input, not missing data: missing data is a gap event).
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum FightError {
    #[error("move of {actor} filed under {key}")]
    ActorMismatch { key: ActorId, actor: ActorId },
    #[error("step_s must be finite and > 0, got {0}")]
    BadStep(f64),
}

/// The result of one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct MomentResult {
    pub state: FightState,
    pub events: Vec<FightEvent>,
    /// Every op applied this moment, in order.
    pub ops: Vec<Op>,
    /// Typed world effects of the moment (wounds, posture, holds, forced moves, surrender, aid).
    pub effects: Vec<Effect>,
}

struct Run<'a> {
    w: FightState,
    cx: Cx<'a>,
    events: Vec<FightEvent>,
    ops: Vec<Op>,
    effects: Vec<Effect>,
    gaps: BTreeSet<String>,
}

impl<'a> Run<'a> {
    fn op(&mut self, o: Op) {
        if let Some(e) = effect_of(&self.w, &o, self.w.arena.place) {
            self.effects.push(e);
        }
        apply_op(&mut self.w, &o, self.cx.p);
        self.ops.push(o);
    }
    fn add(&mut self, evs: Vec<Ev>, now: bool) {
        for e in evs {
            if e.code() == Some(Code::Gap) && e.event.actor.is_none() {
                let k = serde_json::to_string(e.event.data.get()).unwrap_or_default();
                if !self.gaps.insert(k) {
                    continue;
                }
            }
            if now {
                for o in &e.ops {
                    self.op(o.clone());
                }
            }
            self.events.push(e.event);
        }
    }
}

/// The world effect of an op, judged against the state before it is applied.
fn effect_of(st: &FightState, o: &Op, place: Option<we_contracts::keys::PlaceId>) -> Option<Effect> {
    match o {
        // \[NEW\] With a world place, a changed arena point is a Move to that place at the point.
        Op::Pos(a, xy) => place.filter(|_| st.arena.pos.get(a) != Some(xy)).map(|pl| Effect::Move { who: *a, to: we_contracts::effect::Location { place: pl, pos: Some(*xy) } }),
        Op::Wound(a, w) => {
            let new = st.bodies.get(a).is_some_and(|s| !s.wounds.iter().any(|x| x.id == w.id));
            new.then_some(Effect::Wound { who: *a, wound: WoundSpec { part: w.part, kind: w.kind, severity: w.severity, bleed_ml_min: w.bleed_ml_min, dirty_water: w.dirty_water } })
        }
        Op::Cond(a, c, on, _) if c.as_str() == cond::PRONE => {
            let was = st.bodies.get(a).is_some_and(|s| has_cond(s, cond::PRONE));
            (was != *on).then_some(Effect::Posture { who: *a, to: if *on { Posture::LieDown } else { Posture::Stand } })
        }
        Op::Grab(h, g) if g.what == we_contracts::scales::GrabWhat::Body => Some(Effect::Grab { who: *h, target: g.target, on: true }),
        Op::Release(h) => st.grabbed.get(h).map(|g| Effect::Grab { who: *h, target: g.target, on: false }),
        Op::Forced(a, Some(f)) => (st.forced.get(a) != Some(f)).then_some(Effect::Forced { who: *a, cause: f.cause }),
        _ => None,
    }
}

/// Chasers of a leaver: chosen chase moves targeting it, by able actors still in the fight.
fn chasers_of(cx: &Cx, st: &FightState, chosen: &BTreeMap<ActorId, (MoveKind, Move)>, who: ActorId) -> Vec<ActorId> {
    chosen
        .iter()
        .filter(|(x, (k, mv))| **x != who && k.chases() && mv.target.as_ref().and_then(TargetRef::actor) == Some(who) && able(cx, st, **x) && !out_of_it(st, **x))
        .map(|(x, _)| *x)
        .collect()
}

fn zone_of(mv: &Move) -> Option<ZoneId> {
    match mv.target {
        Some(TargetRef::Zone(z)) => Some(z),
        _ => None,
    }
}

fn actor_of(mv: &Move) -> Option<ActorId> {
    mv.target.as_ref().and_then(TargetRef::actor)
}

fn effort_met(cx: &Cx, chosen: Option<MoveKind>, forced: Option<ForcedVerb>) -> f64 {
    let p = &cx.ctx.params;
    if let Some(f) = forced {
        return match f {
            ForcedVerb::Flee => p.met_run,
            ForcedVerb::Swept => p.met_swim,
            ForcedVerb::Escape | ForcedVerb::Pushed => p.met_fight,
            ForcedVerb::Lie | ForcedVerb::Collapse => p.met_still,
        };
    }
    match chosen {
        None => p.met_still,
        Some(MoveKind::Swim | MoveKind::Dive) => p.met_swim,
        Some(MoveKind::Float) => p.met_float,
        Some(MoveKind::Flee | MoveKind::Approach | MoveKind::Breach) => p.met_run,
        Some(MoveKind::Step | MoveKind::Withdraw | MoveKind::Retreat) => p.met_walk,
        Some(MoveKind::Hold | MoveKind::Cover | MoveKind::Freeze | MoveKind::Signal | MoveKind::Surrender | MoveKind::Stand) => p.met_guard,
        Some(_) => p.met_fight,
    }
}

/// Resolve one moment. The input state is not changed. Permuting 'moves' gives the same result.
pub fn resolve_moment(st: &FightState, moves: &BTreeMap<ActorId, Move>, ctx: &FightCtx<'_>, p: &dyn FightPorts) -> Result<MomentResult, FightError> {
    if !(ctx.step_s.is_finite() && ctx.step_s > 0.0) {
        return Err(FightError::BadStep(ctx.step_s));
    }
    for (k, mv) in moves {
        if mv.actor != *k {
            return Err(FightError::ActorMismatch { key: *k, actor: mv.actor });
        }
    }
    let cx = Cx { p, ctx, m: st.moment };
    let m = cx.m;
    let mut r = Run { w: st.clone(), cx, events: Vec::new(), ops: Vec::new(), effects: Vec::new(), gaps: BTreeSet::new() };
    let mut b: Budgets = Budgets::new();

    // prep: covers and Holding live one moment, budgets are new
    for ward in r.w.covers.keys().copied().collect::<Vec<_>>() {
        r.op(Op::Uncover(ward));
    }
    r.w.turns.clear();
    for a in r.w.status.iter().filter(|(_, s)| s.contains(&FightStatus::Holding)).map(|(a, _)| *a).collect::<Vec<_>>() {
        r.op(Op::Status(a, FightStatus::Holding, false));
    }

    // ---- 1. forced
    let mut chosen: BTreeMap<ActorId, (MoveKind, Move)> = BTreeMap::new();
    for (a, mv) in moves {
        if !r.w.bodies.contains_key(a) {
            continue;
        }
        let (mv, note) = fill_target(&cx, &r.w, mv.clone());
        let ch = Ev::new(Code::Chosen, m).actor(*a).target(mv.target.clone()).data(json!({"key": mv.key.as_str(), "target_kind": mv.target_kind.key()}));
        r.add(vec![ch], false);
        let drop = note.as_ref().is_some_and(|n| matches!(n.code(), Some(Code::NoOption | Code::TargetBad)));
        if let Some(n) = note {
            r.add(vec![n], false);
        }
        if drop {
            continue;
        }
        if let Some(k) = MoveKind::of(&mv.key) {
            chosen.insert(*a, (k, mv));
        }
    }
    let mut forced: BTreeMap<ActorId, (ForcedVerb, ForcedMove)> = BTreeMap::new();
    let ids: Vec<ActorId> = r.w.bodies.keys().copied().collect();
    for a in order(&cx, &r.w, ids, "forced") {
        let fear = fear_state(&r.w, a);
        match forced_for(&cx, &r.w, a, fear) {
            Known::Gap(g) => r.add(vec![gap_ev(&cx, &g, Some(a))], false),
            Known::Value(None) => {
                if r.w.forced.contains_key(&a) {
                    r.op(Op::Forced(a, None));
                }
            }
            Known::Value(Some(f)) => {
                let Some(v) = verb_of(&f) else { continue };
                r.op(Op::Forced(a, Some(f.clone())));
                let e = Ev::new(Code::Forced, m).actor(a).target(f.target.clone()).forced().data(json!({"verb": v.key(), "cause": f.cause.key(), "feeling": v.feeling().key(), "until_s": f.until_s}));
                r.add(vec![e], false);
                if chosen.get(&a).is_some_and(|(k, _)| v.replaces(*k)) {
                    chosen.remove(&a);
                }
                forced.insert(a, (v, f));
            }
        }
    }

    // ---- 2. guard
    for a in order(&cx, &r.w, chosen.keys().copied(), "guard") {
        let (k, mv) = chosen[&a].clone();
        if k.entry().phase != we_contracts::scales::FightPhase::Guard {
            continue;
        }
        match k {
            MoveKind::Hold => {
                let evs = hold(&cx, &r.w, a, &mut b);
                r.add(evs, true);
            }
            MoveKind::Cover => {
                let ward = actor_of(&mv).unwrap_or(a);
                let evs = cover(&cx, &r.w, a, ward, &mut b);
                r.add(evs, true);
            }
            MoveKind::Float | MoveKind::Freeze | MoveKind::Dive => {
                let (s, code) = match k {
                    MoveKind::Float => (FightStatus::Afloat, Code::Afloat),
                    MoveKind::Freeze => (FightStatus::Frozen, Code::Frozen),
                    _ => (FightStatus::Under, Code::Dived),
                };
                let mut e = Ev::new(code, m).actor(a).sound(k.entry().sound).op(Op::Status(a, s, true));
                if k == MoveKind::Dive {
                    e = e.op(Op::Status(a, FightStatus::Afloat, false));
                }
                r.add(vec![e], true);
            }
            MoveKind::Surrender => {
                let e = Ev::new(Code::Surrendered, m).actor(a).sound(k.entry().sound).op(Op::Status(a, FightStatus::Surrendered, true));
                r.add(vec![e], true);
                if let Some(to) = nearest_enemy(&cx, &r.w, a, "surrender_to") {
                    r.effects.push(Effect::Surrender { who: a, to });
                }
            }
            MoveKind::Signal => {
                let e = Ev::new(Code::Signal, m).actor(a).sound(k.entry().sound);
                r.add(vec![e], true);
            }
            MoveKind::Stand => {
                let t = match budget(&cx, &r.w, &mut b, a) {
                    Known::Value(t) => t.clone(),
                    Known::Gap(g) => {
                        r.add(vec![gap_ev(&cx, &g, Some(a))], false);
                        continue;
                    }
                };
                let Some(mut s) = r.w.bodies.get(&a).cloned() else { continue };
                let mut t2 = t.clone();
                match p.stand_up(&mut s, &mut t2, ctx.step_s) {
                    Known::Value(()) => {
                        if !has_cond(&s, cond::PRONE) {
                            b.insert(a, t2.clone());
                            let e = Ev::new(Code::StoodUp, m).actor(a).op(Op::Cond(a, ck(cond::PRONE), false, None)).op(Op::Turn(a, t2));
                            r.add(vec![e], true);
                        }
                    }
                    Known::Gap(g) => r.add(vec![gap_ev(&cx, &g, Some(a))], false),
                }
            }
            _ => {}
        }
        if k != MoveKind::Freeze && r.w.has_status(a, FightStatus::Frozen) {
            r.op(Op::Status(a, FightStatus::Frozen, false));
        }
    }

    // ---- 3. strike, all against one snapshot
    let snap = r.w.clone();
    let mut hits: Vec<Ev> = Vec::new();
    let mut shoves: BTreeMap<(ActorId, bool), Vec<ActorId>> = BTreeMap::new();
    let movers: Vec<ActorId> = chosen.keys().chain(forced.keys()).copied().collect();
    for a in order(&cx, &snap, movers, "strike") {
        if let Some((ForcedVerb::Escape, f)) = forced.get(&a) {
            if let Some(h) = f.target.as_ref().and_then(TargetRef::actor) {
                let kept = chosen.get(&h).is_some_and(|(k, mv)| *k == MoveKind::Keep && actor_of(mv) == Some(a));
                hits.extend(escape(&cx, &snap, a, h, kept));
            }
            continue;
        }
        let Some((k, mv)) = chosen.get(&a).cloned() else { continue };
        if k.entry().phase != we_contracts::scales::FightPhase::Strike {
            continue;
        }
        match (k, mv.target.clone()) {
            (MoveKind::Strike, Some(TargetRef::Actor(d))) => {
                if is_beast(&snap, a) && ctx.beasts.contains_key(&a) {
                    hits.extend(beast_attack(&cx, &snap, a, d, &mut b));
                } else {
                    hits.extend(strike(&cx, &snap, a, d, &mut b, false));
                }
            }
            (MoveKind::Shove | MoveKind::Press, Some(TargetRef::Actor(d))) => shoves.entry((d, k == MoveKind::Press)).or_default().push(a),
            (MoveKind::Grab, Some(t)) => hits.extend(grab(&cx, &snap, a, &t, mv.target_kind)),
            (MoveKind::Wrest, Some(TargetRef::Item(i))) => hits.extend(wrest(&cx, &snap, a, i)),
            (MoveKind::Keep, Some(t)) => hits.extend(keep(&cx, &snap, a, &t)),
            _ => {}
        }
    }
    let mut later: Vec<Ev> = Vec::new();
    for ((target, press), pushers) in &shoves {
        later.extend(shove(&cx, &snap, pushers, *target, *press, &mut b));
    }

    // ---- 4. wounds: every hit and hold at once
    let before: BTreeMap<ActorId, VitalStatus> = r.w.bodies.keys().map(|a| (*a, vital(&cx, &r.w, *a).unwrap_or(VitalStatus::Ok))).collect();
    let prone0: BTreeSet<ActorId> = r.w.bodies.iter().filter(|(_, s)| has_cond(s, cond::PRONE)).map(|(a, _)| *a).collect();
    let wounded: BTreeSet<ActorId> = hits.iter().filter(|e| matches!(e.code(), Some(Code::Hit | Code::FreeStrike))).filter_map(Ev::target_actor).collect();
    let grabbed_now: Vec<(ActorId, ActorId)> = hits.iter().filter(|e| e.code() == Some(Code::Grabbed)).filter_map(|e| Some((e.event.actor?, e.target_actor()?))).collect();
    r.add(hits, true);
    for (holder, t) in grabbed_now {
        if r.w.has_status(t, FightStatus::Surrendered) {
            let e = Ev::new(Code::Captive, m).actor(t).on(holder).op(Op::Status(t, FightStatus::Captive, true));
            r.add(vec![e], true);
        }
    }

    // ---- 5. shock
    let ids: Vec<ActorId> = r.w.bodies.keys().copied().collect();
    for a in order(&cx, &r.w, ids, "shock") {
        if !alive(&cx, &r.w, a) {
            if before.get(&a) != Some(&VitalStatus::Dead) && !r.w.has_status(a, FightStatus::Drowned) {
                r.add(vec![Ev::new(Code::Died, m).actor(a)], false);
            }
            continue;
        }
        let Some(s) = r.w.bodies.get(&a).cloned() else { continue };
        if wounded.contains(&a) || s.blood_lost_l > 0.0 {
            match p.save_shock(&s, cx.key(("shock", m, a))) {
                Known::Value(eff @ (ShockEffect::Faint | ShockEffect::Collapse)) => {
                    let code = if eff == ShockEffect::Faint { Code::Fainted } else { Code::Collapsed };
                    let e = Ev::new(code, m).actor(a).forced().op(Op::Cond(a, ck(cond::FAINTED), true, None)).op(Op::Status(a, FightStatus::Fainted, true)).op(Op::Cond(a, ck(cond::PRONE), true, None));
                    r.add(vec![e], true);
                }
                Known::Value(ShockEffect::Dead) => {
                    // The shock save killed: the death sticks as `FightStatus::Dead` plus Out.
                    let e = Ev::new(Code::Died, m).actor(a).forced().data(json!({"cause": "shock"})).op(Op::Status(a, FightStatus::Dead, true)).op(Op::Status(a, FightStatus::Out, true));
                    r.add(vec![e], true);
                    continue;
                }
                Known::Value(eff) => {
                    if fainted(&r.w, a) {
                        let e = Ev::new(Code::Shock, m).actor(a).data(json!({"effect": eff.key()})).op(Op::Cond(a, ck(cond::FAINTED), false, None)).op(Op::Status(a, FightStatus::Fainted, false));
                        r.add(vec![e], true);
                    }
                }
                Known::Gap(g) => {
                    r.add(vec![gap_ev(&cx, &g, None)], false);
                    continue;
                }
            }
        }
        if !prone0.contains(&a) && prone(&r.w, a) && !fainted(&r.w, a) {
            r.add(vec![Ev::new(Code::Fell, m).actor(a).forced().sound(Some(crate::codes::Sound::Fall))], false);
        }
    }

    // ---- 6. drag and aid
    let mut pulls: BTreeMap<ActorId, Vec<ActorId>> = BTreeMap::new();
    for a in order(&cx, &r.w, chosen.keys().copied(), "drag") {
        let (k, mv) = chosen[&a].clone();
        match k {
            MoveKind::Drag => {
                if let Some(t) = actor_of(&mv) {
                    pulls.entry(t).or_default().push(a);
                }
            }
            MoveKind::Bandage | MoveKind::Tourniquet if able(&cx, &r.w, a) => {
                let patient = actor_of(&mv).unwrap_or(a);
                let kind = if k == MoveKind::Bandage { AidKind::Bandage } else { AidKind::Tourniquet };
                let (evs, effs) = aid(&cx, &r.w, a, patient, kind);
                r.add(evs, true);
                r.effects.extend(effs);
            }
            _ => {}
        }
    }
    for (body, carriers) in pulls {
        match drag_dest(&cx, &r.w, body) {
            None => {
                let evs = carriers.iter().map(|c| Ev::new(Code::DragFailed, m).actor(*c).on(body).data(json!({"why": "nowhere"}))).collect();
                r.add(evs, false);
            }
            Some(dest) => {
                let evs = drag(&cx, &r.w, &carriers, body, dest, &mut b);
                r.add(evs, true);
            }
        }
    }

    // ---- 7. body_env
    // \[NEW\] Chokes: a holder who keeps a body hold on a captive who is down or held from behind
    // compresses the neck for this moment (asphyxia on land; in water the head_under rule applies).
    let mut chokes: BTreeMap<ActorId, (ActorId, &'static str)> = BTreeMap::new();
    for (h, (k, mv)) in &chosen {
        let Some(b) = (*k == MoveKind::Keep).then(|| actor_of(mv)).flatten() else { continue };
        let holds = r.w.grabbed.get(h).is_some_and(|g| g.target == b && g.what == we_contracts::scales::GrabWhat::Body);
        if !holds || !able(&cx, &r.w, *h) || !alive(&cx, &r.w, b) || in_water(&cx, &r.w, b).is_some() || chokes.contains_key(&b) {
            continue;
        }
        let why = if prone(&r.w, b) {
            Some("down")
        } else if rel_side(&cx, &r.w, b, *h).value() == Some(we_contracts::scales::RelSide::Rear) {
            Some("from_behind")
        } else {
            None
        };
        if let Some(w) = why {
            chokes.insert(b, (*h, w));
        }
    }
    for (b, (h, why)) in &chokes {
        r.add(vec![Ev::new(Code::Choked, m).actor(*h).on(*b).sound(Some(crate::codes::Sound::Scuffle)).data(json!({"why": why}))], false);
    }
    let ids: Vec<ActorId> = r.w.bodies.keys().copied().collect();
    for a in order(&cx, &r.w, ids, "env") {
        if !alive(&cx, &r.w, a) {
            continue;
        }
        let ck_k = chosen.get(&a).map(|c| c.0);
        let fv = forced.get(&a).map(|f| f.0);
        let met = effort_met(&cx, ck_k, fv);
        let water = in_water(&cx, &r.w, a);
        let mut env = r.w.env.body.clone();
        if let Some(wt) = &water {
            env.depth_m = Some(wt.depth_m);
            let flow = we_core::math::hypot(wt.flow_m_s.x, wt.flow_m_s.y);
            env.flow_ms = Some(flow);
            env.flow_to = we_core::units::Compass::from_vector(wt.flow_m_s.x, wt.flow_m_s.y);
        } else if env.depth_m.is_none() {
            env.depth_m = Some(0.0);
        }
        let Some(s) = r.w.bodies.get(&a) else { continue };
        // The place of the step: an actor Under in water breathes water, a choked captive breathes
        // through a compressed airway.
        let wet = env.depth_m.is_some_and(|d| d > 0.0);
        let airway = if wet && r.w.has_status(a, FightStatus::Under) {
            Airway::Water
        } else if chokes.contains_key(&a) {
            Airway::Compressed
        } else {
            Airway::Open
        };
        let posture = if prone(&r.w, a) { Posture::LieDown } else { Posture::Stand };
        let place = PlaceEnv { body_env: env, statuses: r.w.status.get(&a).cloned().unwrap_or_default(), posture, airway };
        match p.env_advance(s, &place, ctx.step_s, cx.key(("env", m, a)), met) {
            Known::Gap(g) => r.add(vec![gap_ev(&cx, &g, None)], false),
            Known::Value(res) => {
                r.op(Op::Sheet(a, res.sheet));
                for x in res.events {
                    match x.kind {
                        BodyEnvEventKind::Drowned => {
                            let e = Ev::new(Code::Drowned, m).actor(a).forced().op(Op::Status(a, FightStatus::Drowned, true));
                            r.add(vec![e], true);
                        }
                        BodyEnvEventKind::Faint if !fainted(&r.w, a) => {
                            let cause = x.cause.as_ref().map_or("body_env", |c| c.as_str());
                            let e = Ev::new(Code::Fainted, m).actor(a).forced().data(json!({"cause": cause})).op(Op::Cond(a, ck(cond::FAINTED), true, None)).op(Op::Status(a, FightStatus::Fainted, true)).op(Op::Cond(a, ck(cond::PRONE), true, None));
                            r.add(vec![e], true);
                        }
                        BodyEnvEventKind::Death if before.get(&a) != Some(&VitalStatus::Dead) && !r.w.has_status(a, FightStatus::Dead) => {
                            let cause = x.cause.as_ref().map_or("body_env", |c| c.as_str());
                            let e = Ev::new(Code::Died, m).actor(a).forced().data(json!({"cause": cause, "at_s": x.at_s})).op(Op::Status(a, FightStatus::Dead, true)).op(Op::Status(a, FightStatus::Out, true));
                            r.add(vec![e], true);
                        }
                        // \[NEW\] Cold shock: the gasp reflex. Under water it is an aspiration (one more
                        // reason to drown, which the body port decides); above it costs the reaction.
                        BodyEnvEventKind::ColdShock | BodyEnvEventKind::Gasp => {
                            let under = r.w.has_status(a, FightStatus::Under);
                            let mut e = Ev::new(Code::ColdShock, m).actor(a).forced().data(json!({"kind": x.kind.key(), "under": under, "at_s": x.at_s}));
                            if let Known::Value(t) = budget(&cx, &r.w, &mut b, a) {
                                t.reaction = 0;
                                e = e.op(Op::Turn(a, t.clone()));
                            }
                            r.add(vec![e], true);
                        }
                        // \[NEW\] Numb hands or a grip the body let go of release what the actor holds.
                        BodyEnvEventKind::HandsNumb | BodyEnvEventKind::ReleasedGrip => {
                            let mut e = Ev::new(Code::HandsNumb, m).actor(a).forced().data(json!({"kind": x.kind.key()}));
                            if r.w.grabbed.contains_key(&a) {
                                e = e.op(Op::Release(a));
                            }
                            r.add(vec![e], true);
                        }
                        // \[NEW\] Water breathed in past the breaking point: costs the reaction.
                        BodyEnvEventKind::Aspirate => {
                            let mut e = Ev::new(Code::Aspirated, m).actor(a).forced().data(json!({"at_s": x.at_s}));
                            if let Known::Value(t) = budget(&cx, &r.w, &mut b, a) {
                                t.reaction = 0;
                                e = e.op(Op::Turn(a, t.clone()));
                            }
                            r.add(vec![e], true);
                        }
                        // \[NEW\] The body came to: clear the faint (the body stays prone).
                        BodyEnvEventKind::Woke if fainted(&r.w, a) => {
                            let e = Ev::new(Code::Woke, m).actor(a).data(json!({"at_s": x.at_s})).op(Op::Cond(a, ck(cond::FAINTED), false, None)).op(Op::Status(a, FightStatus::Fainted, false));
                            r.add(vec![e], true);
                        }
                        // \[NEW\] An unconscious body in water sank face down.
                        BodyEnvEventKind::Under if !r.w.has_status(a, FightStatus::Under) => {
                            let e = Ev::new(Code::Under, m).actor(a).forced().data(json!({"cause": "body_env"})).op(Op::Status(a, FightStatus::Under, true));
                            r.add(vec![e], true);
                        }
                        BodyEnvEventKind::Surfaced if r.w.has_status(a, FightStatus::Under) => {
                            let e = Ev::new(Code::Surfaced, m).actor(a).op(Op::Status(a, FightStatus::Under, false));
                            r.add(vec![e], true);
                        }
                        BodyEnvEventKind::Hypothermia | BodyEnvEventKind::Heatstroke => {
                            r.add(vec![Ev::new(Code::BodyStrain, m).actor(a).data(json!({"kind": x.kind.key(), "at_s": x.at_s}))], false);
                        }
                        _ => {}
                    }
                }
                // Out of the water the body port reports Surfaced; in it a float or swim move brings the head up.
                let under = r.w.has_status(a, FightStatus::Under);
                let up_move = matches!(ck_k, Some(MoveKind::Float | MoveKind::Swim));
                if under && wet && up_move && able(&cx, &r.w, a) {
                    let e = Ev::new(Code::Surfaced, m).actor(a).op(Op::Status(a, FightStatus::Under, false));
                    r.add(vec![e], true);
                }
            }
        }
    }

    // ---- 8. fear
    let view = r.w.clone();
    let ids: Vec<ActorId> = r.w.bodies.keys().copied().collect();
    for a in order(&cx, &r.w, ids, "fear") {
        if !able(&cx, &r.w, a) || [FightStatus::Fled, FightStatus::Captive, FightStatus::Out].iter().any(|s| r.w.has_status(a, *s)) {
            continue;
        }
        match p.morale(&view, a, &r.events, cx.key(("fear", m, a))) {
            Known::Gap(g) => r.add(vec![gap_ev(&cx, &g, None)], false),
            Known::Value(res) => match res.effect {
                FearState::Panic => {
                    let f = ForcedMove { actor: a, verb: ForcedVerb::Flee.move_key(), cause: we_contracts::scales::ForcedCause::Panic, until_s: res.until_s, target: None };
                    let e = Ev::new(Code::Panic, m).actor(a).forced().data(json!({"until_s": res.until_s})).op(Op::Status(a, FightStatus::Panic, true)).op(Op::Forced(a, Some(f)));
                    r.add(vec![e], true);
                }
                eff => {
                    let was = r.w.has_status(a, FightStatus::Panic) || r.w.forced.get(&a).is_some_and(|f| f.cause == we_contracts::scales::ForcedCause::Panic);
                    if eff == FearState::Shaken || was {
                        let mut e = Ev::new(if eff == FearState::Shaken { Code::Shaken } else { Code::Steady }, m).actor(a).op(Op::Status(a, FightStatus::Panic, false));
                        if r.w.forced.get(&a).is_some_and(|f| f.cause == we_contracts::scales::ForcedCause::Panic) {
                            e = e.op(Op::Forced(a, None));
                        }
                        r.add(vec![e], true);
                    }
                }
            },
        }
    }

    // ---- 9. displace
    for e in later {
        let pushed = (e.code() == Some(Code::Pushed)).then_some(e.event.actor).flatten();
        let by = e.event.target.clone();
        r.add(vec![e], true);
        if let Some(who) = pushed {
            // The push is a forced move like every other verb: stored in state.forced (until the moment ends;
            // the next forced phase recomputes it) and emitted as Effect::Forced.
            let until = r.w.time_s + ctx.step_s;
            let fmv = ForcedMove { actor: who, verb: ForcedVerb::Pushed.move_key(), cause: we_contracts::scales::ForcedCause::Pushed, until_s: Some(until), target: by.clone() };
            let f = Ev::new(Code::Forced, m).actor(who).target(by).forced().data(json!({"verb": "pushed", "cause": "pushed", "feeling": ForcedVerb::Pushed.feeling().key(), "until_s": until})).op(Op::Forced(who, Some(fmv)));
            r.add(vec![f], true);
            if chosen.get(&who).is_some_and(|(k, _)| k.is_movement()) {
                chosen.remove(&who);
            }
        }
    }
    let movers: Vec<ActorId> = chosen.keys().chain(forced.keys()).copied().collect();
    for a in order(&cx, &r.w, movers, "displace") {
        // Out (or unable) bodies stay put; a Fled body not yet Out keeps withdrawing toward its exit.
        if !able(&cx, &r.w, a) || r.w.has_status(a, FightStatus::Out) {
            continue;
        }
        let chasers = chasers_of(&cx, &r.w, &chosen, a);
        let fv = forced.get(&a).map(|f| f.0);
        let evs = match (fv, chosen.get(&a).cloned()) {
            (Some(ForcedVerb::Swept), _) => swept(&cx, &r.w, a),
            (Some(ForcedVerb::Flee), _) => flee(&cx, &r.w, a, None, &mut b, &chasers),
            (_, Some((MoveKind::Withdraw, mv))) => match zone_of(&mv) {
                Some(z) => withdraw(&cx, &r.w, a, z, we_contracts::scales::MoveMode::Walk, &mut b, &chasers, "withdraw"),
                None => vec![],
            },
            (_, Some((MoveKind::Flee, mv))) => flee(&cx, &r.w, a, zone_of(&mv), &mut b, &chasers),
            (_, Some((MoveKind::Retreat, mv))) => match actor_of(&mv) {
                Some(e) => retreat(&cx, &r.w, a, e, &mut b, &chasers),
                None => vec![],
            },
            _ => vec![],
        };
        r.add(evs, true);
    }

    // ---- 10. breach
    for a in order(&cx, &r.w, chosen.keys().copied(), "breach") {
        if let Some((MoveKind::Breach, mv)) = chosen.get(&a).cloned() {
            if able(&cx, &r.w, a) {
                if let Some(z) = zone_of(&mv) {
                    let evs = breach(&cx, &r.w, a, z, &mut b);
                    r.add(evs, true);
                }
            }
        }
    }

    // ---- 11. step
    let apprs: Vec<ActorId> = chosen.iter().filter(|(_, (k, _))| *k == MoveKind::Approach).map(|(a, _)| *a).collect();
    for a in order(&cx, &r.w, apprs, "approach") {
        if !able(&cx, &r.w, a) {
            continue;
        }
        if let Some(e) = actor_of(&chosen[&a].1) {
            let evs = approach(&cx, &r.w, a, e, &mut b);
            r.add(evs, true);
        }
    }
    let mut wants: BTreeMap<ActorId, ZoneId> = BTreeMap::new();
    let mut swim: Vec<ActorId> = Vec::new();
    for (a, (k, mv)) in &chosen {
        if matches!(k, MoveKind::Step | MoveKind::Swim) && able(&cx, &r.w, *a) {
            if let Some(z) = zone_of(mv) {
                wants.insert(*a, z);
                if *k == MoveKind::Swim {
                    swim.push(*a);
                }
            }
        }
    }
    if !wants.is_empty() {
        let evs = settle_steps(&cx, &r.w, &wants, &swim, &mut b);
        r.add(evs, true);
    }

    // ---- holds that movement pulled apart
    let evs = release_far(&cx, &r.w);
    r.add(evs, true);

    r.w.moment = m + 1;
    r.w.time_s += ctx.step_s;
    r.w.turns.clear();
    Ok(MomentResult { state: r.w, events: r.events, ops: r.ops, effects: r.effects })
}
