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
use crate::ops::{apply_op, ck, cond, Ev, Op};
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
use we_contracts::scales::{
    AidKind, Airway, BodyEnvEventKind, FearState, FightPlaceKind, FightStatus, GrabWhat, Posture,
    ShockEffect, VitalStatus,
};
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
        !self.w.has_status(a, FightStatus::Dead)
            && !self.w.has_status(a, FightStatus::Drowned)
            && vital(&self.cx, &self.w, a) == Some(VitalStatus::Dead)
    }
    /// Tells an untold death: `died` with the statuses of every other death (Dead plus Out), so it is
    /// reported once.
    fn sheet_death(&mut self, a: ActorId, cause: Option<&str>) {
        if !self.untold_death(a) {
            return;
        }
        let mut e = Ev::new(Code::Died, self.cx.m)
            .actor(a)
            .op(Op::Status(a, FightStatus::Dead, true))
            .op(Op::Status(a, FightStatus::Out, true));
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
    let his = g.subject.is_some()
        || st
            .bodies
            .get(&a)
            .is_some_and(|s| !cx.p.vital_status(s).is_known());
    gap_ev(cx, g, his.then_some(a))
}

/// The actors of the falls that the fear phase did not see, of the events told before and after it: who had not
/// fallen before, and who died, whatever had put him down before.
fn fallen_late(told: &[FightEvent], after: &[FightEvent]) -> BTreeSet<ActorId> {
    let before = fallen(told);
    let died = |a: &ActorId| {
        after.iter().any(|e| {
            e.actor == Some(*a)
                && matches!(
                    Code::from_key(e.code.as_str()),
                    Some(Code::Died | Code::Drowned)
                )
        })
    };
    fallen(after)
        .into_iter()
        .filter(|a| !before.contains(a) || died(a))
        .collect()
}

/// The Water place a fighter stands in, if any.
fn water_place(st: &FightState, a: ActorId) -> Option<ZoneId> {
    let at = pos(st, a)?;
    st.arena
        .places
        .iter()
        .find(|(_, pl)| pl.kind == FightPlaceKind::Water && at.dist(pl.pos) <= pl.r_m)
        .map(|(z, _)| *z)
}

/// The body the holder has hold of (item holds are no grab of the world).
fn body_held(st: &FightState, holder: ActorId) -> Option<ActorId> {
    st.grabbed
        .get(&holder)
        .filter(|g| g.what == GrabWhat::Body)
        .map(|g| g.target)
}

/// The world effects of an op, in order, judged against the state before it is applied.
fn effects_of(st: &FightState, o: &Op, place: Option<we_contracts::keys::PlaceId>) -> Vec<Effect> {
    let one = match o {
        // A holder has one hold: a new one ends the hold on another body, and the world, which keeps
        // (holder, target) pairs, must hear of both.
        Op::Grab(h, g) => {
            let new = (g.what == GrabWhat::Body).then_some(g.target);
            let old = body_held(st, *h).filter(|t| Some(*t) != new);
            let grab = |target: ActorId, on: bool| Effect::Grab {
                who: *h,
                target,
                on,
            };
            return old
                .map(|t| grab(t, false))
                .into_iter()
                .chain(new.map(|t| grab(t, true)))
                .collect();
        }
        // \[NEW\] With a world place, a changed arena point is a Move to that place at the point.
        Op::Pos(a, xy) => {
            place
                .filter(|_| st.arena.pos.get(a) != Some(xy))
                .map(|pl| Effect::Move {
                    who: *a,
                    to: we_contracts::effect::Location {
                        place: pl,
                        pos: Some(*xy),
                    },
                })
        }
        Op::Wound(a, w) => {
            let new = st
                .bodies
                .get(a)
                .is_some_and(|s| !s.wounds.iter().any(|x| x.id == w.id));
            new.then_some(Effect::Wound {
                who: *a,
                wound: WoundSpec {
                    id: Some(w.id),
                    part: w.part,
                    kind: w.kind,
                    severity: w.severity,
                    bleed_ml_min: w.bleed_ml_min,
                    dirty_water: w.dirty_water,
                },
            })
        }
        Op::Cond(a, c, on, _) if c.as_str() == cond::PRONE => {
            let was = st.bodies.get(a).is_some_and(|s| has_cond(s, cond::PRONE));
            (was != *on).then_some(Effect::Posture {
                who: *a,
                to: if *on {
                    Posture::LieDown
                } else {
                    Posture::Stand
                },
            })
        }
        Op::Release(h, t) => (body_held(st, *h) == Some(*t)).then_some(Effect::Grab {
            who: *h,
            target: *t,
            on: false,
        }),
        Op::Forced(a, Some(f)) => (st.forced.get(a) != Some(f)).then_some(Effect::Forced {
            who: *a,
            cause: f.cause,
        }),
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
    vital == Some(VitalStatus::Unconscious)
        || b.choke_out_s.is_some()
        || b.breath_held_s.is_some_and(|h| h >= HYPOXIC_FAINT_S)
        || core_keeps_out(b)
}

/// Chasers of a leaver: chosen chase moves targeting it, by able actors still in the fight.
fn chasers_of(
    cx: &Cx,
    st: &FightState,
    chosen: &BTreeMap<ActorId, (MoveKind, Move)>,
    who: ActorId,
) -> Vec<ActorId> {
    chosen
        .iter()
        .filter(|(x, (k, mv))| {
            **x != who
                && k.chases()
                && mv.target.as_ref().and_then(TargetRef::actor) == Some(who)
                && able(cx, st, **x)
                && !out_of_it(st, **x)
        })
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

/// The row of a chosen move that did not happen because something stronger took the body: `why` is that cause
/// (a `ForcedCause` key, `pushed`, `fell`, `not_able`).
fn replaced(m: u32, a: ActorId, chosen: &(MoveKind, Move), why: &str) -> Ev {
    Ev::new(Code::NoOption, m)
        .actor(a)
        .target(chosen.1.target.clone())
        .data(json!({"key": chosen.0.key(), "why": why, "replaced": true}))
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
        Some(
            MoveKind::Hold
            | MoveKind::Cover
            | MoveKind::Freeze
            | MoveKind::Signal
            | MoveKind::Surrender
            | MoveKind::Stand,
        ) => p.met_guard,
        Some(_) => p.met_fight,
    }
}

/// Resolve one moment. The input state is not changed. Permuting 'moves' gives the same result.
pub fn resolve_moment(
    st: &FightState,
    moves: &BTreeMap<ActorId, Move>,
    ctx: &FightCtx<'_>,
    p: &dyn FightPorts,
) -> Result<MomentResult, FightError> {
    if !(ctx.step_s.is_finite() && ctx.step_s > 0.0) {
        return Err(FightError::BadStep(ctx.step_s));
    }
    for (k, mv) in moves {
        if mv.actor != *k {
            return Err(FightError::ActorMismatch {
                key: *k,
                actor: mv.actor,
            });
        }
    }
    let cx = Cx {
        p,
        ctx,
        m: st.moment,
    };
    let m = cx.m;
    let mut r = Run {
        w: st.clone(),
        cx,
        events: Vec::new(),
        ops: Vec::new(),
        effects: Vec::new(),
        gaps: BTreeSet::new(),
    };
    let mut b: Budgets = Budgets::new();

    // prep: covers and Holding live one moment, budgets are new
    for ward in r.w.covers.keys().copied().collect::<Vec<_>>() {
        r.op(Op::Uncover(ward));
    }
    r.w.turns.clear();
    for a in
        r.w.status
            .iter()
            .filter(|(_, s)| s.contains(&FightStatus::Holding))
            .map(|(a, _)| *a)
            .collect::<Vec<_>>()
    {
        r.op(Op::Status(a, FightStatus::Holding, false));
    }

    // ---- 1. forced
    let mut chosen: BTreeMap<ActorId, (MoveKind, Move)> = BTreeMap::new();
    for (a, mv) in moves {
        if !r.w.bodies.contains_key(a) {
            continue;
        }
        let (mv, note) = fill_target(&cx, &r.w, mv.clone());
        let ch = Ev::new(Code::Chosen, m)
            .actor(*a)
            .target(mv.target.clone())
            .data(json!({"key": mv.key.as_str(), "target_kind": mv.target_kind.key()}));
        r.add(vec![ch], false);
        let drop = note
            .as_ref()
            .is_some_and(|n| matches!(n.code(), Some(Code::NoOption | Code::TargetBad)));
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
    let mut lost: Vec<Ev> = Vec::new();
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
                // Who cowers or gives himself up in his panic does not run as well.
                if v == ForcedVerb::Flee && chosen.get(&a).is_some_and(|(k, _)| !v.replaces(*k)) {
                    continue;
                }
                r.op(Op::Forced(a, Some(f.clone())));
                let e = Ev::new(Code::Forced, m).actor(a).target(f.target.clone()).forced().data(json!({"verb": v.key(), "cause": f.cause.key(), "feeling": v.feeling().key(), "until_s": f.until_s}));
                r.add(vec![e], false);
                if chosen.get(&a).is_some_and(|(k, _)| v.replaces(*k)) {
                    if let Some(c) = chosen.remove(&a) {
                        lost.push(replaced(m, a, &c, f.cause.key()));
                    }
                }
                forced.insert(a, (v, f));
            }
        }
    }
    r.add(lost, false);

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
                let mut e = Ev::new(code, m)
                    .actor(a)
                    .sound(k.entry().sound)
                    .op(Op::Status(a, s, true));
                if k == MoveKind::Dive {
                    e = e.op(Op::Status(a, FightStatus::Afloat, false));
                }
                r.add(vec![e], true);
            }
            MoveKind::Surrender => {
                let e = Ev::new(Code::Surrendered, m)
                    .actor(a)
                    .sound(k.entry().sound)
                    .op(Op::Status(a, FightStatus::Surrendered, true));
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
                let Some(mut s) = r.w.bodies.get(&a).cloned() else {
                    continue;
                };
                let mut t2 = t.clone();
                match p.stand_up(&mut s, &mut t2, ctx.step_s) {
                    Known::Value(()) => {
                        if !has_cond(&s, cond::PRONE) {
                            b.insert(a, t2.clone());
                            let e = Ev::new(Code::StoodUp, m)
                                .actor(a)
                                .op(Op::Cond(a, ck(cond::PRONE), false, None))
                                .op(Op::Turn(a, t2));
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

    // \[NEW\] Who is driven to flee and lies gets on his feet first, at the price in time of any rising, and runs with
    // what the moment leaves him; whose legs do not carry him crawls.
    let lying: Vec<ActorId> = forced
        .iter()
        .filter(|(a, f)| {
            f.0 == ForcedVerb::Flee
                && prone(&r.w, **a)
                && able(&cx, &r.w, **a)
                && !legs_fail(&r.w, **a)
        })
        .map(|(a, _)| *a)
        .collect();
    for a in order(&cx, &r.w, lying, "rise_to_flee") {
        let Known::Value(mut t) = budget(&cx, &r.w, &mut b, a).map(|t| t.clone()) else {
            continue;
        };
        let Some(mut s) = r.w.bodies.get(&a).cloned() else {
            continue;
        };
        match p.stand_up(&mut s, &mut t, ctx.step_s) {
            Known::Value(()) if !has_cond(&s, cond::PRONE) => {
                b.insert(a, t.clone());
                let e = Ev::new(Code::StoodUp, m)
                    .actor(a)
                    .op(Op::Cond(a, ck(cond::PRONE), false, None))
                    .op(Op::Turn(a, t));
                r.add(vec![e], true);
            }
            Known::Value(()) => {}
            Known::Gap(g) => r.add(vec![gap_ev(&cx, &g, Some(a))], false),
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
                let kept = chosen
                    .get(&h)
                    .is_some_and(|(k, mv)| *k == MoveKind::Keep && actor_of(mv) == Some(a));
                hits.extend(escape(&cx, &snap, a, h, kept));
            }
            // the hold took only the moves of the feet (`ForcedVerb::replaces`): what his hands do goes on below, with
            // the handicap the checks give a held body
        }
        let Some((k, mv)) = chosen.get(&a).cloned() else {
            continue;
        };
        if k.entry().phase != we_contracts::scales::FightPhase::Strike {
            continue;
        }
        // \[NEW\] What the arms do now they do not do again in this moment (`strike::free_strikes_on_way`).
        if matches!(
            k,
            MoveKind::Strike
                | MoveKind::Shove
                | MoveKind::Press
                | MoveKind::Grab
                | MoveKind::Wrest
                | MoveKind::Keep
        ) {
            crate::turns::spend(&cx, &snap, &mut b, a, TurnSpend::Action, 1.0);
        }
        match (k, mv.target.clone()) {
            (MoveKind::Strike, Some(TargetRef::Actor(d))) => {
                match wants_to_attack(&cx, &snap, a, d) {
                    Known::Value(true) => hits.extend(beast_attack(&cx, &snap, a, d, &mut b)),
                    Known::Value(false) => hits.extend(strike(&cx, &snap, a, d, &mut b, false)),
                    Known::Gap(g) => {
                        // whether it hunts is unknown: told as a gap, and the ordered blow is a plain strike
                        hits.push(gap_ev(&cx, &g, Some(a)));
                        hits.extend(strike(&cx, &snap, a, d, &mut b, false));
                    }
                }
            }
            (MoveKind::Shove | MoveKind::Press, Some(TargetRef::Actor(d))) => {
                shoves.entry((d, k == MoveKind::Press)).or_default().push(a)
            }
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
    let before: BTreeMap<ActorId, VitalStatus> =
        r.w.bodies
            .keys()
            .map(|a| (*a, vital(&cx, &r.w, *a).unwrap_or(VitalStatus::Ok)))
            .collect();
    // who is out already, by whatever sign: a faint, a body out from cold or drink, blood loss alone
    let out0: BTreeSet<ActorId> =
        r.w.bodies
            .iter()
            .filter(|(a, s)| {
                fainted(&r.w, **a)
                    || has_cond(s, cond::UNCONSCIOUS)
                    || before.get(a) == Some(&VitalStatus::Unconscious)
            })
            .map(|(a, _)| *a)
            .collect();
    let prone0: BTreeSet<ActorId> =
        r.w.bodies
            .iter()
            .filter(|(_, s)| has_cond(s, cond::PRONE))
            .map(|(a, _)| *a)
            .collect();
    let wounded: BTreeSet<ActorId> = hits
        .iter()
        .filter(|e| matches!(e.code(), Some(Code::Hit | Code::FreeStrike)))
        .filter_map(Ev::target_actor)
        .collect();
    let grabbed_now: Vec<(ActorId, ActorId)> = hits
        .iter()
        .filter(|e| e.code() == Some(Code::Grabbed))
        .filter_map(|e| Some((e.event.actor?, e.target_actor()?)))
        .collect();
    r.add(hits, true);
    for (holder, t) in grabbed_now {
        if r.w.has_status(t, FightStatus::Surrendered) {
            let e = Ev::new(Code::Captive, m).actor(t).on(holder).op(Op::Status(
                t,
                FightStatus::Captive,
                true,
            ));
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
        let Some(s) = r.w.bodies.get(&a).cloned() else {
            continue;
        };
        if wounded.contains(&a) || s.blood_lost_l > 0.0 {
            match p.save_shock(&s, cx.key(("shock", m, a))) {
                Known::Value(eff @ (ShockEffect::Faint | ShockEffect::Collapse)) => {
                    // who is out already stays out: one fall is told, and feared by his side, once
                    if !out0.contains(&a) {
                        let code = if eff == ShockEffect::Faint {
                            Code::Fainted
                        } else {
                            Code::Collapsed
                        };
                        let e = Ev::new(code, m)
                            .actor(a)
                            .forced()
                            .op(Op::Cond(a, ck(cond::FAINTED), true, None))
                            .op(Op::Status(a, FightStatus::Fainted, true))
                            .op(Op::Cond(a, ck(cond::PRONE), true, None));
                        r.add(vec![e], true);
                    }
                }
                Known::Value(ShockEffect::Dead) => {
                    // The shock save killed: the death sticks as `FightStatus::Dead` plus Out.
                    let e = Ev::new(Code::Died, m)
                        .actor(a)
                        .forced()
                        .data(json!({"cause": "shock"}))
                        .op(Op::Status(a, FightStatus::Dead, true))
                        .op(Op::Status(a, FightStatus::Out, true));
                    r.add(vec![e], true);
                    continue;
                }
                Known::Value(eff) => {
                    // the save ends a faint from shock, not one the body is still in for another reason; the
                    // `unconscious` condition is no such reason: a world body has it in a faint from shock too
                    if fainted(&r.w, a) && !body_keeps_out(&s, vital(&cx, &r.w, a)) {
                        let e = Ev::new(Code::Shock, m)
                            .actor(a)
                            .data(json!({"effect": eff.key()}))
                            .op(Op::Cond(a, ck(cond::FAINTED), false, None))
                            .op(Op::Status(a, FightStatus::Fainted, false));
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
            r.add(
                vec![Ev::new(Code::Fell, m)
                    .actor(a)
                    .forced()
                    .sound(Some(crate::codes::Sound::Fall))],
                false,
            );
        }
    }

    // ---- 6. drag and aid
    let mut aid_starts: Vec<(ActorId, AidWork)> = Vec::new();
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
                // Aid lasts its body seconds with the helper's hands busy; the degree is applied at the end.
                if !r.w.aid_work.contains_key(&a) {
                    let patient = actor_of(&mv).unwrap_or(a);
                    let kind = if k == MoveKind::Bandage {
                        AidKind::Bandage
                    } else {
                        AidKind::Tourniquet
                    };
                    let key = if k == MoveKind::Bandage {
                        "bandage"
                    } else {
                        "tourniquet"
                    };
                    if let (Some(sh), Ok(dk)) = (
                        r.w.bodies.get(&a).cloned(),
                        we_contracts::keys::DurationKey::new(key),
                    ) {
                        if let Some(secs) = p
                            .duration_s(&dk, &sh)
                            .value()
                            .filter(|t| t.is_finite() && *t > 0.0)
                        {
                            aid_starts.push((
                                a,
                                AidWork {
                                    patient,
                                    kind,
                                    left_s: secs,
                                },
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for (body, carriers) in pulls {
        match drag_dest(&cx, &r.w, body) {
            None => {
                let evs = carriers
                    .iter()
                    .map(|c| {
                        Ev::new(Code::DragFailed, m)
                            .actor(*c)
                            .on(body)
                            .data(json!({"why": "nowhere"}))
                    })
                    .collect();
                r.add(evs, false);
            }
            Some(dest) => {
                let evs = drag(&cx, &r.w, &carriers, body, dest, &mut b);
                r.add(evs, true);
            }
        }
    }
    for (helper, work) in aid_starts {
        r.w.aid_work.insert(helper, work);
    }
    // Progress ongoing aids once per moment: wound pressed meanwhile, helpers' hands occupied by aid_work,
    // completion applies the check and the item use (aid()). Broken reach or unable helper interrupts it.
    let mut pressed_now: BTreeMap<ActorId, we_contracts::keys::WoundId> = BTreeMap::new();
    let ongoing: Vec<(ActorId, AidWork)> =
        r.w.aid_work.iter().map(|(a, w)| (*a, w.clone())).collect();
    for (helper, wk) in ongoing {
        let helper_ok = able(&cx, &r.w, helper) && alive(&cx, &r.w, wk.patient);
        let near = helper == wk.patient
            || matches!((dist(&cx, &r.w, helper, wk.patient).value(), arm_reach(&cx, &r.w, helper).value()), (Some(d), Some(rr)) if d <= rr + 1e-9);
        if !helper_ok || !near {
            r.w.aid_work.remove(&helper);
            r.add(
                vec![Ev::new(Code::AidFailed, m)
                    .actor(helper)
                    .target(Some(TargetRef::Actor(wk.patient)))
                    .data(json!({"why": "aid_interrupted"}))],
                false,
            );
            continue;
        }
        if let Some(sp) = r.w.bodies.get(&wk.patient) {
            if let Some(wid) = crate::rescue::aid_target(sp, wk.kind) {
                pressed_now.insert(wk.patient, wid);
            }
        }
        let left = wk.left_s - ctx.step_s;
        if left > 1e-9 {
            if let Some(cur) = r.w.aid_work.get_mut(&helper) {
                cur.left_s = left;
            }
        } else {
            r.w.aid_work.remove(&helper);
            let (evs, effs) = aid(&cx, &r.w, helper, wk.patient, wk.kind);
            r.add(evs, true);
            r.effects.extend(effs);
        }
    }

    // ---- 7. body_env
    // \[NEW\] Chokes: a holder who keeps a body hold on a captive who is down or held from behind
    // compresses the neck for this moment (asphyxia on land; in water the head_under rule applies).
    let mut chokes: BTreeMap<ActorId, (ActorId, &'static str)> = BTreeMap::new();
    for (h, (k, mv)) in &chosen {
        let Some(b) = (*k == MoveKind::Keep).then(|| actor_of(mv)).flatten() else {
            continue;
        };
        let holds =
            r.w.grabbed
                .get(h)
                .is_some_and(|g| g.target == b && g.what == GrabWhat::Body);
        if !holds
            || !able(&cx, &r.w, *h)
            || !alive(&cx, &r.w, b)
            || in_water(&cx, &r.w, b).is_some()
            || chokes.contains_key(&b)
        {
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
        r.add(
            vec![Ev::new(Code::Choked, m)
                .actor(*h)
                .on(*b)
                .sound(Some(crate::codes::Sound::Scuffle))
                .data(json!({"why": why}))],
            false,
        );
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
                Some(z) => r.add(
                    vec![gap_ev(
                        &cx,
                        &Gap::new("fight.water.depth_m").about(z),
                        Some(a),
                    )],
                    false,
                ),
                None => env.depth_m = Some(0.0),
            }
        }
        let Some(s) = r.w.bodies.get(&a) else {
            continue;
        };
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
        let place = PlaceEnv {
            body_env: env,
            statuses: r.w.status.get(&a).cloned().unwrap_or_default(),
            posture: posture_of(&cx, &r.w, a),
            airway,
        };
        let mut s_in = s.clone();
        if let Some(wid) = pressed_now.get(&a) {
            for w in s_in.wounds.iter_mut().filter(|w| w.id == *wid) {
                w.bleed_ml_min *= we_checks::combat::PRESS_FACTOR;
            }
        }
        match p.env_advance(&s_in, &place, ctx.step_s, cx.key(("env", m, a)), met) {
            Known::Gap(g) => {
                let e = port_gap(&cx, &r.w, a, &g);
                r.add(vec![e], false);
            }
            Known::Value(mut res) => {
                for w in &mut res.sheet.wounds {
                    if let Some(orig) = s.wounds.iter().find(|ow| ow.id == w.id) {
                        w.bleed_ml_min = orig.bleed_ml_min;
                    }
                }
                r.op(Op::Sheet(a, res.sheet));
                for x in res.events {
                    match x.kind {
                        BodyEnvEventKind::Drowned => {
                            let e = Ev::new(Code::Drowned, m).actor(a).forced().op(Op::Status(
                                a,
                                FightStatus::Drowned,
                                true,
                            ));
                            r.add(vec![e], true);
                        }
                        BodyEnvEventKind::Faint if !fainted(&r.w, a) => {
                            let cause = x.cause.as_ref().map_or("body_env", |c| c.as_str());
                            let e = Ev::new(Code::Fainted, m)
                                .actor(a)
                                .forced()
                                .data(json!({"cause": cause}))
                                .op(Op::Cond(a, ck(cond::FAINTED), true, None))
                                .op(Op::Status(a, FightStatus::Fainted, true))
                                .op(Op::Cond(a, ck(cond::PRONE), true, None));
                            r.add(vec![e], true);
                        }
                        BodyEnvEventKind::Death
                            if before.get(&a) != Some(&VitalStatus::Dead)
                                && !r.w.has_status(a, FightStatus::Dead) =>
                        {
                            // a death the body port gives no cause for has none in the row either
                            let data = match &x.cause {
                                Some(c) => json!({"cause": c.as_str(), "at_s": x.at_s}),
                                None => json!({"at_s": x.at_s}),
                            };
                            let e = Ev::new(Code::Died, m)
                                .actor(a)
                                .forced()
                                .data(data)
                                .op(Op::Status(a, FightStatus::Dead, true))
                                .op(Op::Status(a, FightStatus::Out, true));
                            r.add(vec![e], true);
                        }
                        // \[NEW\] Cold shock: the gasp reflex. Under water it is an aspiration (one more
                        // reason to drown, which the body port decides); above it costs the reaction.
                        BodyEnvEventKind::ColdShock | BodyEnvEventKind::Gasp => {
                            let under = r.w.has_status(a, FightStatus::Under);
                            let mut e = Ev::new(Code::ColdShock, m).actor(a).forced().data(
                                json!({"kind": x.kind.key(), "under": under, "at_s": x.at_s}),
                            );
                            if let Known::Value(t) = budget(&cx, &r.w, &mut b, a) {
                                t.reaction = 0;
                                e = e.op(Op::Turn(a, t.clone()));
                            }
                            r.add(vec![e], true);
                        }
                        // \[NEW\] Numb hands or a grip the body let go of release what the actor holds.
                        BodyEnvEventKind::HandsNumb | BodyEnvEventKind::ReleasedGrip => {
                            let mut e = Ev::new(Code::HandsNumb, m)
                                .actor(a)
                                .forced()
                                .data(json!({"kind": x.kind.key()}));
                            if let Some(g) = r.w.grabbed.get(&a) {
                                e = e.op(Op::Release(a, g.target));
                            }
                            r.add(vec![e], true);
                        }
                        // \[NEW\] Water breathed in past the breaking point: costs the reaction.
                        BodyEnvEventKind::Aspirate => {
                            let mut e = Ev::new(Code::Aspirated, m)
                                .actor(a)
                                .forced()
                                .data(json!({"at_s": x.at_s}));
                            if let Known::Value(t) = budget(&cx, &r.w, &mut b, a) {
                                t.reaction = 0;
                                e = e.op(Op::Turn(a, t.clone()));
                            }
                            r.add(vec![e], true);
                        }
                        // \[NEW\] The body came to: clear the faint (the body stays prone).
                        BodyEnvEventKind::Woke if fainted(&r.w, a) => {
                            let e = Ev::new(Code::Woke, m)
                                .actor(a)
                                .data(json!({"at_s": x.at_s}))
                                .op(Op::Cond(a, ck(cond::FAINTED), false, None))
                                .op(Op::Status(a, FightStatus::Fainted, false));
                            r.add(vec![e], true);
                        }
                        // \[NEW\] An unconscious body in water sank face down.
                        BodyEnvEventKind::Under if !r.w.has_status(a, FightStatus::Under) => {
                            let e = Ev::new(Code::Under, m)
                                .actor(a)
                                .forced()
                                .data(json!({"cause": "body_env"}))
                                .op(Op::Status(a, FightStatus::Under, true));
                            r.add(vec![e], true);
                        }
                        BodyEnvEventKind::Surfaced if r.w.has_status(a, FightStatus::Under) => {
                            let e = Ev::new(Code::Surfaced, m).actor(a).op(Op::Status(
                                a,
                                FightStatus::Under,
                                false,
                            ));
                            r.add(vec![e], true);
                        }
                        BodyEnvEventKind::Hypothermia | BodyEnvEventKind::Heatstroke => {
                            r.add(
                                vec![Ev::new(Code::BodyStrain, m)
                                    .actor(a)
                                    .data(json!({"kind": x.kind.key(), "at_s": x.at_s}))],
                                false,
                            );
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
                let own_breath =
                    r.w.bodies
                        .get(&a)
                        .is_some_and(|s| s.body.breath_held_s.is_some());
                if wet && own_breath && r.w.has_status(a, FightStatus::Under) && able(&cx, &r.w, a)
                {
                    let up = match (ck_k, &water, r.w.bodies.get(&a)) {
                        (Some(MoveKind::Float | MoveKind::Swim), ..) => true,
                        (Some(MoveKind::Stand), Some(wt), Some(s)) if !prone(&r.w, a) => {
                            match p.head_under(s, wt, Posture::Stand) {
                                Known::Value(covered) => !covered,
                                Known::Gap(g) => {
                                    r.add(vec![gap_ev(&cx, &g, Some(a))], false);
                                    false
                                }
                            }
                        }
                        _ => false,
                    };
                    if up {
                        let mut e = Ev::new(Code::Surfaced, m).actor(a).op(Op::Status(
                            a,
                            FightStatus::Under,
                            false,
                        ));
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
        if !able(&cx, &r.w, a)
            || [FightStatus::Fled, FightStatus::Captive, FightStatus::Out]
                .iter()
                .any(|s| r.w.has_status(a, *s))
        {
            continue;
        }
        match p.morale(&view, a, &r.events, cx.key(("fear", m, a))) {
            Known::Gap(g) => {
                let e = port_gap(&cx, &r.w, a, &g);
                r.add(vec![e], false);
            }
            Known::Value(res) => match res.effect {
                FearState::Panic => {
                    let f = ForcedMove {
                        actor: a,
                        verb: ForcedVerb::Flee.move_key(),
                        cause: we_contracts::scales::ForcedCause::Panic,
                        until_s: res.until_s,
                        target: None,
                    };
                    let e = Ev::new(Code::Panic, m)
                        .actor(a)
                        .forced()
                        .data(json!({"until_s": res.until_s}))
                        .op(Op::Status(a, FightStatus::Panic, true))
                        .op(Op::Forced(a, Some(f)));
                    r.add(vec![e], true);
                }
                eff => {
                    let was = r.w.has_status(a, FightStatus::Panic)
                        || r.w
                            .forced
                            .get(&a)
                            .is_some_and(|f| f.cause == we_contracts::scales::ForcedCause::Panic);
                    if eff == FearState::Shaken || was {
                        let mut e = Ev::new(
                            if eff == FearState::Shaken {
                                Code::Shaken
                            } else {
                                Code::Steady
                            },
                            m,
                        )
                        .actor(a)
                        .op(Op::Status(a, FightStatus::Panic, false));
                        if r.w
                            .forced
                            .get(&a)
                            .is_some_and(|f| f.cause == we_contracts::scales::ForcedCause::Panic)
                        {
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
        let pushed = (e.code() == Some(Code::Pushed))
            .then_some(e.event.actor)
            .flatten();
        let by = e.event.target.clone();
        r.add(vec![e], true);
        if let Some(who) = pushed {
            // The push is a forced move like every other verb: stored in state.forced (until the moment ends;
            // the next forced phase recomputes it) and emitted as Effect::Forced.
            let until = r.w.time_s + ctx.step_s;
            let fmv = ForcedMove {
                actor: who,
                verb: ForcedVerb::Pushed.move_key(),
                cause: we_contracts::scales::ForcedCause::Pushed,
                until_s: Some(until),
                target: by.clone(),
            };
            let f = Ev::new(Code::Forced, m).actor(who).target(by).forced().data(json!({"verb": "pushed", "cause": "pushed", "feeling": ForcedVerb::Pushed.feeling().key(), "until_s": until})).op(Op::Forced(who, Some(fmv)));
            r.add(vec![f], true);
            if chosen.get(&who).is_some_and(|(k, _)| k.is_movement()) {
                if let Some(c) = chosen.remove(&who) {
                    r.add(vec![replaced(m, who, &c, ForcedVerb::Pushed.key())], false);
                }
            }
        }
    }
    // who fainted, died or fell in this moment before his feet moved: the move he chose is told as lost
    let unmoved: Vec<ActorId> = chosen
        .iter()
        .filter(|(a, (k, _))| {
            k.is_movement()
                && (!able(&cx, &r.w, **a) || (k.entry().needs.upright && prone(&r.w, **a)))
        })
        .map(|(a, _)| *a)
        .collect();
    for a in unmoved {
        if let Some(c) = chosen.remove(&a) {
            let why = if able(&cx, &r.w, a) {
                "fell"
            } else {
                "not_able"
            };
            r.add(vec![replaced(m, a, &c, why)], false);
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
                Some(z) => withdraw(
                    &cx,
                    &r.w,
                    a,
                    z,
                    we_contracts::scales::MoveMode::Walk,
                    &mut b,
                    &chasers,
                    "withdraw",
                ),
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
    let apprs: Vec<ActorId> = chosen
        .iter()
        .filter(|(_, (k, _))| *k == MoveKind::Approach)
        .map(|(a, _)| *a)
        .collect();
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
    let late: Vec<ActorId> =
        r.w.bodies
            .keys()
            .copied()
            .filter(|a| before.get(a) != Some(&VitalStatus::Dead) && r.untold_death(*a))
            .collect();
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
    Ok(MomentResult {
        state: r.w,
        events: r.events,
        ops: r.ops,
        effects: r.effects,
        fell_late,
    })
}

#[cfg(test)]
mod tests;
