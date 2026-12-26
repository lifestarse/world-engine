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
use crate::kernel::{core_keeps_out, fallen, HYPOXIC_FAINT_S};
use crate::movement::{approach, breach, flee, retreat, settle_steps, swept, withdraw};
use crate::ops::{apply_op, cond, ck, Ev, Op};
use crate::options::{fill_target, in_water};
use crate::predicates::*;
use crate::rescue::{aid, drag, drag_dest};
use crate::shove::shove;
use crate::strike::{beast_attack, strike, wants_to_attack};
use crate::turns::{budget, Budgets};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::TargetRef;
use we_contracts::effect::{Effect, WoundSpec};
use we_contracts::fight::*;
use we_contracts::keys::ZoneId;
use we_contracts::scales::{AidKind, Airway, BodyEnvEventKind, FearState, FightPlaceKind, FightStatus, GrabWhat, Posture, ShockEffect, VitalStatus};
use we_core::gap::{Gap, Known};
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
    /// Who fell, fainted or died (`kernel::fallen`) only after the fear phase: by a shove, a fall or a free
    /// strike. A death counts also for one who had fallen or fainted before it (a second fall, DECISIONS 38). No
    /// morale call of this moment saw it, and the next one gets only its own events, so a morale rule that goes
    /// by events must take these into the next moment.
    pub fell_late: BTreeSet<ActorId>,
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
        let evs = effects_of(&self.w, &o, self.w.arena.place);
        self.effects.extend(evs);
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
    /// Whether the sheet shows a death (a mortal wound, the blood share) that no status tells yet.
    fn untold_death(&self, a: ActorId) -> bool {
        !self.w.has_status(a, FightStatus::Dead) && !self.w.has_status(a, FightStatus::Drowned) && vital(&self.cx, &self.w, a) == Some(VitalStatus::Dead)
    }
    /// Tells an untold death: `died` with the statuses of every other death (Dead plus Out), so it is
    /// reported once.
    fn sheet_death(&mut self, a: ActorId, cause: Option<&str>) {
        if !self.untold_death(a) {
            return;
        }
        let mut e = Ev::new(Code::Died, self.cx.m).actor(a).op(Op::Status(a, FightStatus::Dead, true)).op(Op::Status(a, FightStatus::Out, true));
        if let Some(c) = cause {
            e = e.data(json!({"cause": c}));
        }
        self.add(vec![e], true);
    }
}

/// The gap of a port called for one fighter. It names him when the port says whom it is about, or when the port
/// cannot read his sheet at all (then his vital status is a gap too), so each refused fighter is told. Else the
/// port itself is missing, which is one gap for everybody (s10 5.3).
fn port_gap(cx: &Cx, st: &FightState, a: ActorId, g: &Gap) -> Ev {
    let his = g.subject.is_some() || st.bodies.get(&a).is_some_and(|s| !cx.p.vital_status(s).is_known());
    gap_ev(cx, g, his.then_some(a))
}

/// The actors of the falls that the fear phase did not see, of the events told before and after it: who had not
/// fallen before, and who died, whatever had put him down before.
fn fallen_late(told: &[FightEvent], after: &[FightEvent]) -> BTreeSet<ActorId> {
    let before = fallen(told);
    let died = |a: &ActorId| after.iter().any(|e| e.actor == Some(*a) && matches!(Code::from_key(e.code.as_str()), Some(Code::Died | Code::Drowned)));
    fallen(after).into_iter().filter(|a| !before.contains(a) || died(a)).collect()
}

/// The Water place a fighter stands in, if any.
fn water_place(st: &FightState, a: ActorId) -> Option<ZoneId> {
    let at = pos(st, a)?;
    st.arena.places.iter().find(|(_, pl)| pl.kind == FightPlaceKind::Water && at.dist(pl.pos) <= pl.r_m).map(|(z, _)| *z)
}

/// The body the holder has hold of (item holds are no grab of the world).
fn body_held(st: &FightState, holder: ActorId) -> Option<ActorId> {
    st.grabbed.get(&holder).filter(|g| g.what == GrabWhat::Body).map(|g| g.target)
}

/// The world effects of an op, in order, judged against the state before it is applied.
fn effects_of(st: &FightState, o: &Op, place: Option<we_contracts::keys::PlaceId>) -> Vec<Effect> {
    let one = match o {
        // A holder has one hold: a new one ends the hold on another body, and the world, which keeps
        // (holder, target) pairs, must hear of both.
        Op::Grab(h, g) => {
            let new = (g.what == GrabWhat::Body).then_some(g.target);
            let old = body_held(st, *h).filter(|t| Some(*t) != new);
            let grab = |target: ActorId, on: bool| Effect::Grab { who: *h, target, on };
            return old.map(|t| grab(t, false)).into_iter().chain(new.map(|t| grab(t, true))).collect();
        }
        // \[NEW\] With a world place, a changed arena point is a Move to that place at the point.
        Op::Pos(a, xy) => place.filter(|_| st.arena.pos.get(a) != Some(xy)).map(|pl| Effect::Move { who: *a, to: we_contracts::effect::Location { place: pl, pos: Some(*xy) } }),
        Op::Wound(a, w) => {
            let new = st.bodies.get(a).is_some_and(|s| !s.wounds.iter().any(|x| x.id == w.id));
            new.then_some(Effect::Wound { who: *a, wound: WoundSpec { id: Some(w.id), part: w.part, kind: w.kind, severity: w.severity, bleed_ml_min: w.bleed_ml_min, dirty_water: w.dirty_water } })
        }
        Op::Cond(a, c, on, _) if c.as_str() == cond::PRONE => {
            let was = st.bodies.get(a).is_some_and(|s| has_cond(s, cond::PRONE));
            (was != *on).then_some(Effect::Posture { who: *a, to: if *on { Posture::LieDown } else { Posture::Stand } })
        }
        Op::Release(h, t) => (body_held(st, *h) == Some(*t)).then_some(Effect::Grab { who: *h, target: *t, on: false }),
        Op::Forced(a, Some(f)) => (st.forced.get(a) != Some(f)).then_some(Effect::Forced { who: *a, cause: f.cause }),
        _ => None,
    };
    one.into_iter().collect()
}

/// Whether the body's own state keeps a fainted fighter out, whatever a shock save says: unconscious by its
/// vital status (blood loss), choked out (that faint ends by the body port's `woke`), without air for
/// HYPOXIC_FAINT_S (an unconscious body holds no breath, so that is the port's hypoxic line for it), or a core
/// past the heat or cold faint line.
fn body_keeps_out(s: &ActorSheet, vital: Option<VitalStatus>) -> bool {
    let b = &s.body;
    vital == Some(VitalStatus::Unconscious) || b.choke_out_s.is_some() || b.breath_held_s.is_some_and(|h| h >= HYPOXIC_FAINT_S) || core_keeps_out(b)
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
            (MoveKind::Strike, Some(TargetRef::Actor(d))) => match wants_to_attack(&cx, &snap, a, d) {
                Known::Value(true) => hits.extend(beast_attack(&cx, &snap, a, d, &mut b)),
                Known::Value(false) => hits.extend(strike(&cx, &snap, a, d, &mut b, false)),
                Known::Gap(g) => {
                    // whether it hunts is unknown: told as a gap, and the ordered blow is a plain strike
                    hits.push(gap_ev(&cx, &g, Some(a)));
                    hits.extend(strike(&cx, &snap, a, d, &mut b, false));
                }
            },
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
    // who is out already, by whatever sign: a faint, a body out from cold or drink, blood loss alone
    let out0: BTreeSet<ActorId> = r.w.bodies.iter().filter(|(a, s)| fainted(&r.w, **a) || has_cond(s, cond::UNCONSCIOUS) || before.get(a) == Some(&VitalStatus::Unconscious)).map(|(a, _)| *a).collect();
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
            if before.get(&a) != Some(&VitalStatus::Dead) {
                r.sheet_death(a, None);
            }
            continue;
        }
        let Some(s) = r.w.bodies.get(&a).cloned() else { continue };
        if wounded.contains(&a) || s.blood_lost_l > 0.0 {
            match p.save_shock(&s, cx.key(("shock", m, a))) {
                Known::Value(eff @ (ShockEffect::Faint | ShockEffect::Collapse)) => {
                    // who is out already stays out: one fall is told, and feared by his side, once
                    if !out0.contains(&a) {
                        let code = if eff == ShockEffect::Faint { Code::Fainted } else { Code::Collapsed };
                        let e = Ev::new(code, m).actor(a).forced().op(Op::Cond(a, ck(cond::FAINTED), true, None)).op(Op::Status(a, FightStatus::Fainted, true)).op(Op::Cond(a, ck(cond::PRONE), true, None));
                        r.add(vec![e], true);
                    }
                }
                Known::Value(ShockEffect::Dead) => {
                    // The shock save killed: the death sticks as `FightStatus::Dead` plus Out.
                    let e = Ev::new(Code::Died, m).actor(a).forced().data(json!({"cause": "shock"})).op(Op::Status(a, FightStatus::Dead, true)).op(Op::Status(a, FightStatus::Out, true));
                    r.add(vec![e], true);
                    continue;
                }
                Known::Value(eff) => {
                    // the save ends a faint from shock, not one the body is still in for another reason; the
                    // `unconscious` condition is no such reason: a world body has it in a faint from shock too
                    if fainted(&r.w, a) && !body_keeps_out(&s, vital(&cx, &r.w, a)) {
                        let e = Ev::new(Code::Shock, m).actor(a).data(json!({"effect": eff.key()})).op(Op::Cond(a, ck(cond::FAINTED), false, None)).op(Op::Status(a, FightStatus::Fainted, false));
                        r.add(vec![e], true);
                    }
                }
                Known::Gap(g) => {
                    let e = port_gap(&cx, &r.w, a, &g);
                    r.add(vec![e], false);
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
        let holds = r.w.grabbed.get(h).is_some_and(|g| g.target == b && g.what == GrabWhat::Body);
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
        // the water map overrides the body env at its point; elsewhere the body env stands as it is
        if let Some(wt) = pos(&r.w, a).and_then(|q| p.water_at(&r.w.env, q)) {
            env.depth_m = Some(wt.depth_m);
            let flow = we_core::math::hypot(wt.flow_m_s.x, wt.flow_m_s.y);
            // the speed of a current without a known direction is known all the same; `flow_to` stays None then
            env.flow_ms = Some(wt.undirected_ms.unwrap_or(flow));
            env.flow_to = we_core::units::Compass::from_vector(wt.flow_m_s.x, wt.flow_m_s.y);
        } else if env.depth_m.is_none() {
            // no depth given: land, except in a Water place, whose depth is then unknown (as for `shove::landing`)
            match water_place(&r.w, a) {
                Some(z) => r.add(vec![gap_ev(&cx, &Gap::new("fight.water.depth_m").about(z), Some(a))], false),
                None => env.depth_m = Some(0.0),
            }
        }
        let Some(s) = r.w.bodies.get(&a) else { continue };
        // The place of the step: an actor Under in water breathes water, a choked captive breathes
        // through a compressed airway. In water of unknown depth a head that was under is still under.
        let under = r.w.has_status(a, FightStatus::Under);
        let wet = env.depth_m.map_or(under, |d| d > 0.0);
        let airway = if wet && under {
            Airway::Water
        } else if chokes.contains_key(&a) {
            Airway::Compressed
        } else {
            Airway::Open
        };
        let place = PlaceEnv { body_env: env, statuses: r.w.status.get(&a).cloned().unwrap_or_default(), posture: posture_of(&cx, &r.w, a), airway };
        match p.env_advance(s, &place, ctx.step_s, cx.key(("env", m, a)), met) {
            Known::Gap(g) => {
                let e = port_gap(&cx, &r.w, a, &g);
                r.add(vec![e], false);
            }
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
                            // a death the body port gives no cause for has none in the row either
                            let data = match &x.cause {
                                Some(c) => json!({"cause": c.as_str(), "at_s": x.at_s}),
                                None => json!({"at_s": x.at_s}),
                            };
                            let e = Ev::new(Code::Died, m).actor(a).forced().data(data).op(Op::Status(a, FightStatus::Dead, true)).op(Op::Status(a, FightStatus::Out, true));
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
                            if let Some(g) = r.w.grabbed.get(&a) {
                                e = e.op(Op::Release(a, g.target));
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
                // The step bled the body out: told now, because the next moment starts with a dead sheet.
                r.sheet_death(a, Some("blood_loss"));
                // The port sees no moves, so a dive or a shove under ends here: by a float or swim move, or by
                // standing up in water that does not cover the standing head. Only where the port owns the breath
                // of the body, which it shows by the held breath it keeps for a head under water: a port that
                // leaves the breath to a world body (`KernelPorts.water_breath_elsewhere`) keeps none, and then
                // that body alone says when the head is up (DECISIONS 38).
                let own_breath = r.w.bodies.get(&a).is_some_and(|s| s.body.breath_held_s.is_some());
                if wet && own_breath && r.w.has_status(a, FightStatus::Under) && able(&cx, &r.w, a) {
                    let up = match (ck_k, &water, r.w.bodies.get(&a)) {
                        (Some(MoveKind::Float | MoveKind::Swim), ..) => true,
                        (Some(MoveKind::Stand), Some(wt), Some(s)) if !prone(&r.w, a) => match p.head_under(s, wt, Posture::Stand) {
                            Known::Value(covered) => !covered,
                            Known::Gap(g) => {
                                r.add(vec![gap_ev(&cx, &g, Some(a))], false);
                                false
                            }
                        },
                        _ => false,
                    };
                    if up {
                        let mut e = Ev::new(Code::Surfaced, m).actor(a).op(Op::Status(a, FightStatus::Under, false));
                        // The head is up and breathes, as after the port's own `surfaced`: the next dive starts anew.
                        if let Some(mut s) = r.w.bodies.get(&a).cloned() {
                            s.body.breath_held_s = None;
                            s.body.aspirated = false;
                            s.body.sank_unconscious = false;
                            e = e.op(Op::Sheet(a, s));
                        }
                        r.add(vec![e], true);
                    }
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
            Known::Gap(g) => {
                let e = port_gap(&cx, &r.w, a, &g);
                r.add(vec![e], false);
            }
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
    let seen_by_fear = r.events.len();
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

    // ---- deaths of phases 9-11 (a free strike at a leaver, a fall off an edge)
    let late: Vec<ActorId> = r.w.bodies.keys().copied().filter(|a| before.get(a) != Some(&VitalStatus::Dead) && r.untold_death(*a)).collect();
    for a in order(&cx, &r.w, late, "late_death") {
        r.sheet_death(a, None);
    }
    let (told, after) = r.events.split_at(seen_by_fear);
    let fell_late = fallen_late(told, after);

    // ---- holds that movement pulled apart
    let evs = release_far(&cx, &r.w);
    r.add(evs, true);

    r.w.moment = m + 1;
    r.w.time_s += ctx.step_s;
    r.w.turns.clear();
    Ok(MomentResult { state: r.w, events: r.events, ops: r.ops, effects: r.effects, fell_late })
}

#[cfg(test)]
mod tests {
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
        let rows: Vec<_> = (1u64..).zip(at).map(|(n, (x, y))| (p(n), Xy::new(*x, *y), SideId(n))).collect();
        let mut st = fight_state(&rows);
        st.env.body.water_c = Some(20.0);
        st
    }

    fn go_seed(st: &FightState, moves: &[(ActorId, MoveKind, Option<ActorId>)], ports: &dyn FightPorts, seed: u64) -> MomentResult {
        let mv = |(a, k, t): &(ActorId, MoveKind, Option<ActorId>)| {
            let kind = if t.is_some() { TargetKind::Enemy } else { TargetKind::None };
            (*a, Move { actor: *a, key: k.move_key(), target: t.map(TargetRef::Actor), target_kind: kind })
        };
        let ctx = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
        resolve_moment(st, &moves.iter().map(mv).collect(), &ctx, ports).expect("resolves")
    }

    fn go(st: &FightState, moves: &[(ActorId, MoveKind, Option<ActorId>)], ports: &dyn FightPorts) -> MomentResult {
        go_seed(st, moves, ports, 7)
    }

    fn place(kind: FightPlaceKind, r_m: f64, drop_m: Option<f64>) -> FightPlace {
        FightPlace { pos: Xy::new(0.0, 0.0), r_m, kind, beyond: None, drop_m, line: None, line_side: None, surface: None }
    }

    fn count(r: &MomentResult, code: Code, a: ActorId) -> usize {
        r.events.iter().filter(|e| e.code.as_str() == code.key() && e.actor == Some(a)).count()
    }

    fn pool(x: f64, depth_m: f64) -> WaterZone {
        WaterZone { center: Xy::new(x, 0.0), r_m: 3.0, depth_m, flow_m_s: Xy::new(0.0, 0.0), undirected_ms: None }
    }

    /// Dead for the contract, out of the fight, reported once.
    fn assert_dead_once(r: &MomentResult, a: ActorId, ports: &dyn FightPorts) {
        assert_eq!(count(r, Code::Died, a), 1, "{:?}", r.events);
        assert!(r.state.has_status(a, FightStatus::Dead) && r.state.has_status(a, FightStatus::Out));
        assert!(!r.state.active().contains(&a));
        assert_eq!(r.state.active_sides().len(), 1, "the dead do not keep the fight going");
        assert_eq!(count(&go(&r.state, &[], ports), Code::Died, a), 0);
    }

    #[test]
    fn a_mortal_wound_sets_the_death_statuses() {
        let st = state(&[(0.0, 0.0), (0.5, 0.0)]);
        let ports = StubPorts { wound_severity: 5, blind: [p(2)].into(), ..StubPorts::default() };
        let r = go(&st, &[(p(1), MoveKind::Strike, Some(p(2)))], &ports);
        assert_eq!(count(&r, Code::Hit, p(1)), 1);
        assert_dead_once(&r, p(2), &ports);
        assert!(r.fell_late.is_empty(), "the fear phase saw this death: {:?}", r.fell_late);
    }

    #[test]
    fn a_mortal_free_strike_is_reported_in_its_own_moment() {
        // The blow falls in phase 9, after the shock phase; the next moment starts with a dead sheet.
        let st = state(&[(0.0, 0.0), (0.5, 0.0)]);
        let ports = StubPorts { wound_severity: 5, ..StubPorts::default() };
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
        let gaps: Vec<Option<ActorId>> = r.events.iter().filter(|e| e.code.as_str() == Code::Gap.key()).map(|e| e.actor).collect();
        // the forced, the shock, the body-env and the fear phase each ask about each of the two
        for a in [p(1), p(2)] {
            assert_eq!(gaps.iter().filter(|g| **g == Some(a)).count(), 4, "{:?}", r.events);
        }
        assert!(!gaps.contains(&None), "a gap without a name: {:?}", r.events);
    }

    #[test]
    fn bleeding_to_death_is_reported_in_the_moment_it_happens() {
        let ports = KernelPorts::new();
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        let s = st.bodies.get_mut(&p(1)).unwrap();
        // 10 ml short of half the blood, losing about 30 ml in a 3 s moment
        s.blood_lost_l = 0.5 * we_checks::body_ref::blood_volume_l(&kernel_actor(s).unwrap().body) - 0.01;
        let mut w = Wound::new(WoundId(1), Some(BodyPart::LeftArm), WoundKind::Cut, 3, Instant::at_minute(0));
        w.bleed_ml_min = 600.0;
        s.wounds.push(w);
        assert_ne!(ports.vital_status(&st.bodies[&p(1)]).value(), Some(VitalStatus::Dead));
        let r = go(&st, &[], &ports);
        assert_dead_once(&r, p(1), &ports);
        let died = r.events.iter().find(|e| e.code.as_str() == Code::Died.key()).unwrap();
        assert_eq!(died.data.get()["cause"], json!("blood_loss"));
    }

    #[test]
    fn an_unconscious_body_lies_for_the_body_port() {
        let ports = StubPorts::default();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx { p: &ports, ctx: &ctx, m: 0 };
        let st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        assert_eq!(posture_of(&cx, &st, p(1)), Posture::Stand);
        let mut by_status = st.clone();
        by_status.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
        assert_eq!(posture_of(&cx, &by_status, p(1)), Posture::LieDown);
        // "ko" is how the stub's vital status reads unconscious
        for c in [cond::PRONE, cond::UNCONSCIOUS, "ko"] {
            let mut lying = st.clone();
            lying.bodies.get_mut(&p(1)).unwrap().conditions.insert(ck(c), SheetCondition { level: 1, until_s: None });
            assert_eq!(posture_of(&cx, &lying, p(1)), Posture::LieDown, "{c}");
        }
    }

    #[test]
    fn a_body_that_sank_fainted_comes_up_awake_in_shallow_water() {
        let ports = KernelPorts::new().with_water(pool(0.0, 0.5));
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        // the faint is only a status, as from the world body: it lies all the same, so 0.5 m covers its face
        st.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
        let mut r = go(&st, &[], &ports);
        assert!(r.state.has_status(p(1), FightStatus::Under), "{:?}", r.events);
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
        let ports = KernelPorts::new().with_water(pool(0.0, 2.0)).with_water(pool(10.0, 0.2));
        let mut st = state(&[(0.0, 0.0), (30.0, 0.0)]);
        st.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
        let mut r = go(&st, &[], &ports);
        r = go(&r.state, &[], &ports);
        assert!(r.state.has_status(p(1), FightStatus::Under));
        assert_eq!(r.state.bodies[&p(1)].body.breath_held_s, Some(6.0));
        r.state.arena.pos.insert(p(1), Xy::new(10.0, 0.0));
        let r = go(&r.state, &[], &ports);
        assert_eq!(count(&r, Code::Surfaced, p(1)), 1, "{:?}", r.events);
        assert!(!r.state.has_status(p(1), FightStatus::Under) && r.state.has_status(p(1), FightStatus::Fainted));
        assert!(r.state.bodies[&p(1)].body.breath_held_s.is_none());
    }

    #[test]
    fn standing_up_ends_a_shove_under_only_where_the_head_stands_out() {
        for (depth, out) in [(0.5, true), (2.5, false)] {
            let ports = KernelPorts::new().with_water(pool(0.0, depth));
            let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
            st.status.entry(p(1)).or_default().insert(FightStatus::Under);
            st.bodies.get_mut(&p(1)).unwrap().conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
            // lying there awake it stays under
            assert!(go(&st, &[], &ports).state.has_status(p(1), FightStatus::Under), "{depth} m");
            let r = go(&st, &[(p(1), MoveKind::Stand, None)], &ports);
            assert_eq!(count(&r, Code::StoodUp, p(1)), 1);
            assert_eq!(count(&r, Code::Surfaced, p(1)), usize::from(out), "{depth} m: {:?}", r.events);
            assert_eq!(r.state.has_status(p(1), FightStatus::Under), !out, "{depth} m");
        }
    }

    #[test]
    fn water_of_the_body_env_alone_lets_a_fighter_surface() {
        // no water map: the whole scene stands in the water of the body env, for the moves' gate too
        let ports = KernelPorts::new();
        for (depth, k) in [(2.5, MoveKind::Float), (0.5, MoveKind::Stand)] {
            let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
            st.env.body.depth_m = Some(depth);
            st.status.entry(p(1)).or_default().insert(FightStatus::Under);
            if k == MoveKind::Stand {
                st.bodies.get_mut(&p(1)).unwrap().conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
            }
            let r = go(&st, &[(p(1), k, None)], &ports);
            assert_eq!(count(&r, Code::NoOption, p(1)), 0, "{k:?}: {:?}", r.events);
            assert_eq!(count(&r, Code::Surfaced, p(1)), 1, "{k:?}: {:?}", r.events);
            let r = go(&r.state, &[], &ports);
            assert!(!r.state.has_status(p(1), FightStatus::Under) && r.state.bodies[&p(1)].body.breath_held_s.is_none(), "{k:?}");
        }
    }

    #[test]
    fn a_held_shock_save_does_not_wake_a_choked_out_captive() {
        let ports = KernelPorts::new();
        let mut st = state(&[(0.0, 0.0), (0.5, 0.0)]);
        st.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
        st.grabbed.insert(p(2), Grab { target: p(1), what: GrabWhat::Body, item: None });
        let s = st.bodies.get_mut(&p(1)).unwrap();
        for k in [cond::FAINTED, cond::PRONE] {
            s.conditions.insert(ck(k), SheetCondition { level: 1, until_s: None });
        }
        // a trace of blood loss calls for a shock save, which holds
        s.blood_lost_l = 0.01;
        s.body.breath_held_s = Some(20.0);
        s.body.choke_out_s = Some(0.0);
        let r = go(&st, &[(p(2), MoveKind::Keep, Some(p(1)))], &ports);
        assert_eq!(count(&r, Code::Choked, p(2)), 1, "{:?}", r.events);
        assert!(r.state.has_status(p(1), FightStatus::Fainted));
        assert_eq!((count(&r, Code::Shock, p(1)), count(&r, Code::Fainted, p(1))), (0, 0), "{:?}", r.events);
    }

    #[test]
    fn a_held_shock_save_does_not_wake_a_fighter_who_fainted_under_water() {
        let ports = KernelPorts::new().with_water(pool(0.0, 2.5));
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.status.entry(p(1)).or_default().insert(FightStatus::Under);
        let s = st.bodies.get_mut(&p(1)).unwrap();
        // a trace of blood loss calls for a shock save every moment, which holds
        s.blood_lost_l = 0.01;
        // one moment short of the hypoxic faint: a 60 s breath and 30 s past it
        s.body.breath_held_s = Some(87.0);
        let mut r = go(&st, &[], &ports);
        assert_eq!(count(&r, Code::Fainted, p(1)), 1, "{:?}", r.events);
        for i in 0..30 {
            assert!(r.state.bodies[&p(1)].blood_lost_l > 0.0 && !r.state.has_status(p(1), FightStatus::Drowned), "moment {i}");
            r = go(&r.state, &[], &ports);
            assert!(r.state.has_status(p(1), FightStatus::Fainted), "moment {i}");
            assert_eq!((count(&r, Code::Shock, p(1)), count(&r, Code::Fainted, p(1))), (0, 0), "moment {i}: {:?}", r.events);
        }
        // out from 90 s on, it drowns at 180 s, as without the wound
        assert!(r.state.has_status(p(1), FightStatus::Drowned), "{:?}", r.events);
    }

    #[test]
    fn a_held_shock_save_ends_a_faint_only_when_nothing_else_keeps_the_body_out() {
        // the stub's shock save holds; it reads the body before the body step of the moment
        let ports = StubPorts::default();
        let core = |c: f64| BodyState { core_c: Some(c), ..BodyState::default() };
        let breath = |s: f64| BodyState { breath_held_s: Some(s), ..BodyState::default() };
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
            st.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
            let s = st.bodies.get_mut(&p(1)).unwrap();
            s.blood_lost_l = 0.01;
            s.body = body.clone();
            let r = go(&st, &[], &ports);
            assert_eq!(r.state.has_status(p(1), FightStatus::Fainted), !wakes, "{body:?}");
            assert_eq!(count(&r, Code::Shock, p(1)), usize::from(wakes), "{body:?}: {:?}", r.events);
        }
    }

    #[test]
    fn a_held_shock_save_does_not_wake_a_body_its_blood_loss_keeps_out() {
        let ports = KernelPorts::new();
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        // fainted while still awake, then 42 % of the blood and no open wound: unconscious, while about one shock
        // save in ten still holds
        st.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
        let s = st.bodies.get_mut(&p(1)).unwrap();
        s.blood_lost_l = 0.42 * we_checks::body_ref::blood_volume_l(&kernel_actor(s).unwrap().body);
        assert_eq!(ports.vital_status(&st.bodies[&p(1)]).value(), Some(VitalStatus::Unconscious));
        let mut held_while_out = 0;
        for seed in 0..4 {
            let ctx = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
            let (mut now, mut collapsed) = (st.clone(), 0);
            for i in 0..100 {
                let was_out = now.has_status(p(1), FightStatus::Fainted);
                // the save this moment makes, by its own key
                let cx = Cx { p: &ports, ctx: &ctx, m: now.moment };
                let save = ports.save_shock(&now.bodies[&p(1)], cx.key(("shock", now.moment, p(1)))).value();
                held_while_out += usize::from(was_out && save == Some(ShockEffect::Holds));
                let r = go_seed(&now, &[], &ports, seed);
                collapsed += count(&r, Code::Collapsed, p(1));
                assert_eq!(count(&r, Code::Shock, p(1)), 0, "seed {seed}, moment {i}: {:?}", r.events);
                assert!(!was_out || r.state.has_status(p(1), FightStatus::Fainted), "seed {seed}, moment {i}");
                now = r.state;
            }
            assert_eq!(collapsed, 0, "seed {seed}: his fall was told when he fainted");
        }
        assert!(held_while_out > 0, "no save held: the test shows nothing");
    }

    #[test]
    fn a_body_out_without_a_faint_tells_no_fall_by_a_failed_shock_save() {
        let ports = KernelPorts::new();
        // blood share, `unconscious` condition, out before the first moment
        let cases = [(0.45, false, true), (0.10, true, true), (0.35, true, true), (0.35, false, false)];
        for (share, cond_out, out) in cases {
            let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
            let s = st.bodies.get_mut(&p(1)).unwrap();
            s.blood_lost_l = share * we_checks::body_ref::blood_volume_l(&kernel_actor(s).unwrap().body);
            if cond_out {
                s.conditions.insert(ck(cond::UNCONSCIOUS), SheetCondition { level: 1, until_s: None });
            }
            let (mut failed, mut falls) = (0, 0);
            for seed in 0..10 {
                let ctx = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
                let mut now = st.clone();
                for i in 0..30 {
                    let cx = Cx { p: &ports, ctx: &ctx, m: now.moment };
                    let save = ports.save_shock(&now.bodies[&p(1)], cx.key(("shock", now.moment, p(1)))).value();
                    failed += usize::from(matches!(save, Some(ShockEffect::Faint | ShockEffect::Collapse)));
                    let r = go_seed(&now, &[], &ports, seed);
                    falls += fallen(&r.events).len();
                    assert!(!out || count(&r, Code::Shock, p(1)) == 0, "share {share}, seed {seed}, moment {i}: {:?}", r.events);
                    now = r.state;
                }
            }
            assert!(failed > 0, "share {share}: no save failed, the test shows nothing");
            assert_eq!(falls == 0, out, "share {share}, unconscious {cond_out}: {falls} falls");
        }
    }

    #[test]
    fn a_held_shock_save_ends_the_shock_faint_of_a_world_body() {
        // the sync gives an unconscious world body the `unconscious` condition, in a faint from shock too
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
        let s = st.bodies.get_mut(&p(1)).unwrap();
        s.blood_lost_l = 0.01;
        for c in [cond::FAINTED, cond::UNCONSCIOUS] {
            s.conditions.insert(ck(c), SheetCondition { level: 1, until_s: None });
        }
        let r = go(&st, &[], &StubPorts::default());
        assert_eq!(count(&r, Code::Shock, p(1)), 1, "{:?}", r.events);
        assert!(!fainted(&r.state, p(1)));
    }

    #[test]
    fn a_grab_of_another_body_tells_the_world_the_old_hold_ended() {
        // 2 has no strength to break free by itself
        let ports = StubPorts { grip_kg: [(p(2), 0.0)].into(), ..StubPorts::default() };
        let mut st = state(&[(0.0, 0.0), (0.5, 0.0), (0.0, 0.5)]);
        st.gear.insert(p(1), Gear { hands: vec![None, None], worn: vec![], carried: vec![] });
        st.grabbed.insert(p(1), Grab { target: p(2), what: GrabWhat::Body, item: None });
        let grabs = |target: u64| -> Vec<Effect> {
            let r = go(&st, &[(p(1), MoveKind::Grab, Some(p(target)))], &ports);
            assert_eq!(r.state.grabbed.get(&p(1)).map(|g| g.target), Some(p(target)), "{:?}", r.events);
            r.effects.into_iter().filter(|e| matches!(e, Effect::Grab { .. })).collect()
        };
        let of = |target: u64, on: bool| Effect::Grab { who: p(1), target: p(target), on };
        assert_eq!(grabs(3), vec![of(2, false), of(3, true)]);
        // a new grab of the same body ends nothing
        assert_eq!(grabs(2), vec![of(2, true)]);
    }

    #[test]
    fn no_move_brings_up_a_head_the_world_body_holds_under() {
        for (depth, k) in [(2.5, MoveKind::Float), (0.5, MoveKind::Stand)] {
            let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
            st.status.entry(p(1)).or_default().insert(FightStatus::Under);
            if k == MoveKind::Stand {
                st.bodies.get_mut(&p(1)).unwrap().conditions.insert(ck(cond::PRONE), SheetCondition { level: 1, until_s: None });
            }
            let ports = || KernelPorts::new().with_water(pool(0.0, depth));
            for (ports, up) in [(ports(), 1), (ports().with_water_breath_elsewhere(p(1)), 0)] {
                let r = go(&st, &[(p(1), k, None)], &ports);
                assert_eq!(count(&r, Code::NoOption, p(1)), 0, "{k:?}: {:?}", r.events);
                assert_eq!(count(&r, Code::Surfaced, p(1)), up, "{k:?}: {:?}", r.events);
                assert_eq!(r.state.has_status(p(1), FightStatus::Under), up == 0, "{k:?}");
            }
        }
    }

    #[test]
    fn one_who_is_out_already_does_not_faint_again() {
        for (eff, code) in [(ShockEffect::Faint, Code::Fainted), (ShockEffect::Collapse, Code::Collapsed)] {
            // the shock save fails in every moment
            let ports = StubPorts { shock: [(p(1), eff)].into(), ..StubPorts::default() };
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
        st.arena.places.insert(ZoneId(1), place(FightPlaceKind::Edge, 50.0, Some(20.0)));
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
                assert!(r.fell_late.is_empty(), "seed {seed}: the fear phase saw the collapse: {:?}", r.events);
            }
        }
        assert!(died > 0 && lived > 0, "died {died}, lived {lived}");
    }

    #[test]
    fn a_water_place_of_unknown_depth_is_a_gap_of_the_body_step() {
        let ports = KernelPorts::new();
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.arena.places.insert(ZoneId(7), place(FightPlaceKind::Water, 1.0, None));
        st.status.entry(p(1)).or_default().insert(FightStatus::Fainted);
        let gaps = |r: &MomentResult| -> Vec<(Option<ActorId>, serde_json::Value)> {
            r.events.iter().filter(|e| e.data.get().get("what") == Some(&json!("fight.water.depth_m"))).map(|e| (e.actor, e.data.get()["about"].clone())).collect()
        };
        // only for the one who lies in the water, in every moment
        let mut r = go(&st, &[], &ports);
        assert_eq!(gaps(&r), vec![(Some(p(1)), json!(ZoneId(7).to_string()))]);
        r = go(&r.state, &[], &ports);
        assert_eq!(gaps(&r).len(), 1, "{:?}", r.events);
        // who was under when he came there is still under, with the breath he held
        let mut under = st.clone();
        under.status.entry(p(1)).or_default().insert(FightStatus::Under);
        let body = &mut under.bodies.get_mut(&p(1)).unwrap().body;
        (body.immersed_s, body.breath_held_s) = (Some(9.0), Some(6.0));
        let r = go(&under, &[], &ports);
        assert!(r.state.has_status(p(1), FightStatus::Under) && count(&r, Code::Surfaced, p(1)) == 0, "{:?}", r.events);
        assert_eq!(r.state.bodies[&p(1)].body, under.bodies[&p(1)].body);
        // a depth from the body env or from the water map is no gap, and he sinks
        let mut deep = st.clone();
        deep.env.body.depth_m = Some(2.5);
        for (st, ports) in [(&deep, KernelPorts::new()), (&st, KernelPorts::new().with_water(pool(0.0, 2.5)))] {
            let r = go(st, &[], &ports);
            assert!(gaps(&r).is_empty(), "{:?}", r.events);
            assert!(r.state.has_status(p(1), FightStatus::Under), "{:?}", r.events);
        }
    }

    #[test]
    fn a_diver_who_came_up_by_a_move_dives_with_a_new_breath() {
        let ports = KernelPorts::new().with_water(pool(0.0, 2.5));
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.status.entry(p(1)).or_default().insert(FightStatus::Under);
        let body = &mut st.bodies.get_mut(&p(1)).unwrap().body;
        body.breath_held_s = Some(27.0);
        body.aspirated = true;
        body.sank_unconscious = true;
        let r = go(&st, &[(p(1), MoveKind::Float, None)], &ports);
        assert_eq!(count(&r, Code::Surfaced, p(1)), 1, "{:?}", r.events);
        let up = &r.state.bodies[&p(1)].body;
        assert!(up.breath_held_s.is_none() && !up.aspirated && !up.sank_unconscious, "{up:?}");
        // the ops tell the same
        let mut replayed = st.clone();
        crate::ops::apply(&mut replayed, &r.ops, &ports);
        assert_eq!(replayed.bodies, r.state.bodies);
        let r = go(&r.state, &[(p(1), MoveKind::Dive, None)], &ports);
        assert_eq!(count(&r, Code::Dived, p(1)), 1, "{:?}", r.events);
        let down = &r.state.bodies[&p(1)].body;
        assert!(down.breath_held_s == Some(3.0) && !down.sank_unconscious, "{down:?}");
        assert_eq!(count(&r, Code::Aspirated, p(1)), 0, "{:?}", r.events);
    }

    #[test]
    fn a_float_move_brings_a_diver_up() {
        let ports = KernelPorts::new().with_water(pool(0.0, 2.5));
        let mut st = state(&[(0.0, 0.0), (20.0, 0.0)]);
        st.status.entry(p(1)).or_default().insert(FightStatus::Under);
        // without a move the diver stays down
        let idle = go(&st, &[], &ports);
        assert_eq!(count(&idle, Code::Surfaced, p(1)), 0);
        assert!(idle.state.has_status(p(1), FightStatus::Under));
        let r = go(&st, &[(p(1), MoveKind::Float, None)], &ports);
        assert_eq!(count(&r, Code::Surfaced, p(1)), 1, "{:?}", r.events);
        assert!(!r.state.has_status(p(1), FightStatus::Under));
        let r = go(&r.state, &[], &ports);
        assert!(r.state.bodies[&p(1)].body.breath_held_s.is_none(), "it breathes again");
    }
}
