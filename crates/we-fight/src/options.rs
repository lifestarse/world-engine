//! Actor gate, target candidates, the option menu and target filling (s10 5.2).

use crate::catalog::MoveKind;
use crate::codes::{Code, CostTag};
use crate::ctx::Cx;
use crate::ops::Ev;
use crate::predicates::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::scales::{FightPlaceKind, FightStatus, TargetKind};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;

/// Why an actor cannot make a move.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateReason {
    NotAble,
    NotProne,
    Prone,
    NotInWater,
    Hands,
    NoItem,
    Species,
    Held,
    NoFormation,
    UnknownMove,
}

impl GateReason {
    pub fn key(self) -> &'static str {
        match self {
            GateReason::NotAble => "not_able",
            GateReason::NotProne => "not_prone",
            GateReason::Prone => "prone",
            GateReason::NotInWater => "not_in_water",
            GateReason::Hands => "hands",
            GateReason::NoItem => "no_item",
            GateReason::Species => "species",
            GateReason::Held => "held",
            GateReason::NoFormation => "no_formation",
            GateReason::UnknownMove => "unknown_move",
        }
    }
}

/// One menu row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveOption {
    pub key: MoveKind,
    pub target: Option<TargetRef>,
    pub kind: TargetKind,
    pub costs: Vec<CostTag>,
}

impl MoveOption {
    pub fn to_move(&self, actor: ActorId) -> Move {
        Move { actor, key: self.key.move_key(), target: self.target.clone(), target_kind: self.kind }
    }
}

/// Water at a point, the one definition of it in the fight: the port's water map, and where that says nothing
/// the water of the fight's body environment, which covers the whole ground (still when no `flow_ms` is given,
/// as in `BodyEnv`). None = land. A current with a speed but no direction has no vector: `flow_m_s` is zero
/// there and `undirected_flow` gives its speed, so whoever needs the current asks that too.
pub fn water_here(cx: &Cx, st: &FightState, at: Xy) -> Option<FightWater> {
    let around = || {
        let env = &st.env.body;
        let flow_m_s = match (env.flow_ms, env.flow_to) {
            (Some(ms), Some(to)) => {
                let r = math::to_rad(to.deg());
                Xy::new(ms * math::sin(r), ms * math::cos(r))
            }
            _ => Xy::new(0.0, 0.0),
        };
        env.depth_m.map(|depth_m| FightWater { depth_m, flow_m_s })
    };
    cx.p.water_at(&st.env, at).or_else(around).filter(|w| w.depth_m > 0.0)
}

/// Speed (m/s) of a current at a point whose direction is not given (`flow_ms` > 0 without `flow_to` in the
/// body environment, no answer from the water map). None = no current there, or one with a direction. The
/// direction has no default: a caller who needs it reports the gap `fight.water.flow_to`.
pub fn undirected_flow(cx: &Cx, st: &FightState, at: Xy) -> Option<f64> {
    let env = &st.env.body;
    if env.flow_to.is_some() || !env.in_water() || cx.p.water_at(&st.env, at).is_some() {
        return None;
    }
    env.flow_ms.filter(|ms| *ms > 0.0)
}

/// Water at the actor (None = land, or nowhere).
pub fn in_water(cx: &Cx, st: &FightState, a: ActorId) -> Option<FightWater> {
    water_here(cx, st, pos(st, a)?)
}

/// The actor gate (s10 5.2).
pub fn gate(cx: &Cx, st: &FightState, a: ActorId, k: MoveKind) -> Result<(), GateReason> {
    let e = k.entry();
    if !able(cx, st, a) {
        return Err(GateReason::NotAble);
    }
    let lying = prone(st, a);
    if e.needs.prone && !lying {
        return Err(GateReason::NotProne);
    }
    if (e.needs.footing || e.needs.upright) && lying {
        return Err(GateReason::Prone);
    }
    if e.needs.water && in_water(cx, st, a).is_none() {
        return Err(GateReason::NotInWater);
    }
    if e.needs.hands > 0 {
        let have = free_hands(st, a) + e.needs.item.map_or(0, |kind| hands_with(st, a, kind));
        if have < usize::from(e.needs.hands) {
            return Err(GateReason::Hands);
        }
    }
    if let Some(kind) = e.needs.item {
        if item_of_kind(st, a, kind).is_none() {
            return Err(GateReason::NoItem);
        }
    }
    if let (Some(info), Some(s)) = (st.info.get(&a), st.bodies.get(&a)) {
        if info.species.is_some() && !cx.p.species_can(info, &k.move_key(), s.age_years).0 {
            return Err(GateReason::Species);
        }
    }
    if e.needs.not_held && held(st, a) {
        return Err(GateReason::Held);
    }
    if e.needs.formation && side(st, a).is_none_or(|sd| !st.formations.contains_key(&sd)) {
        return Err(GateReason::NoFormation);
    }
    Ok(())
}

fn place_free(cx: &Cx, st: &FightState, a: ActorId, pl: &FightPlace) -> bool {
    !st.bodies.keys().any(|x| {
        *x != a && alive(cx, st, *x) && !status(st, *x, FightStatus::Out) && pos(st, *x).is_some_and(|q| q.dist(pl.pos) <= pl.r_m)
    })
}

/// Candidates of a move for one target kind, sorted by id.
pub fn candidates(cx: &Cx, st: &FightState, a: ActorId, k: MoveKind, kind: TargetKind) -> Vec<TargetRef> {
    let e = k.entry();
    let mut out: Vec<TargetRef> = match kind {
        TargetKind::Enemy => enemies(st, a)
            .into_iter()
            .filter(|x| alive(cx, st, *x) && !status(st, *x, FightStatus::Out) && !status(st, *x, FightStatus::Fled))
            .filter(|x| {
                if k == MoveKind::Approach {
                    pos(st, *x).is_some() && matches!((dist(cx, st, a, *x).value(), reach(cx, st, a).value()), (Some(d), Some(r)) if d > r)
                } else if k == MoveKind::Keep {
                    st.grabbed.get(&a).is_some_and(|g| g.target == *x)
                } else {
                    true
                }
            })
            .map(TargetRef::Actor)
            .collect(),
        TargetKind::AllyUp => allies(st, a).into_iter().filter(|x| able(cx, st, *x) && !down(cx, st, *x)).map(TargetRef::Actor).collect(),
        TargetKind::AllyDown => allies(st, a)
            .into_iter()
            .filter(|x| alive(cx, st, *x) && down(cx, st, *x) && !status(st, *x, FightStatus::Out))
            .filter(|x| k != MoveKind::Keep || st.grabbed.get(&a).is_some_and(|g| g.target == *x))
            .map(TargetRef::Actor)
            .collect(),
        TargetKind::Place => st
            .arena
            .places
            .iter()
            .filter(|(_, pl)| match k {
                MoveKind::Breach => pl.kind == FightPlaceKind::Gap,
                MoveKind::Withdraw | MoveKind::Flee => matches!(pl.kind, FightPlaceKind::Exit | FightPlaceKind::Ground | FightPlaceKind::Gap),
                _ => true,
            })
            .filter(|(_, pl)| !e.needs.free_slot || place_free(cx, st, a, pl))
            .map(|(z, _)| TargetRef::Zone(*z))
            .collect(),
        TargetKind::Door => st.arena.places.iter().filter(|(_, pl)| pl.kind == FightPlaceKind::Door).map(|(z, _)| TargetRef::Zone(*z)).collect(),
        TargetKind::Item => st
            .items
            .iter()
            .filter(|(i, it)| match k {
                MoveKind::Wrest => holder_of(st, **i).is_some_and(|h| h != a),
                MoveKind::Keep => holder_of(st, **i) == Some(a),
                _ => it.pos.is_some() || holder_of(st, **i) == Some(a),
            })
            .map(|(i, _)| TargetRef::Item(*i))
            .collect(),
        _ => Vec::new(),
    };
    // distance filters
    // A hunting beast closes in before it bites (s10 5.11), so its strike is not limited to reach.
    let hunting = k == MoveKind::Strike && is_beast(st, a) && cx.ctx.beasts.contains_key(&a);
    if (e.needs.reach && !hunting) || e.needs.adjacent {
        let limit = if e.needs.reach { reach(cx, st, a).value() } else { arm_reach(cx, st, a).value() };
        out.retain(|t| {
            let Some(lim) = limit else { return false };
            let d = match t {
                TargetRef::Item(i) if k == MoveKind::Wrest => holder_of(st, *i).and_then(|h| dist(cx, st, a, h).value()),
                TargetRef::Item(i) if st.items.get(i).is_some_and(|x| x.pos.is_none()) && holder_of(st, *i) == Some(a) => return true,
                _ => dist_to(cx, st, a, t).value(),
            };
            d.is_some_and(|d| d <= lim + 1e-9)
        });
    }
    out.sort();
    out
}

/// The option menu of an actor: (key, target, kind, cost tags), by key.
pub fn options(cx: &Cx, st: &FightState, a: ActorId) -> Vec<MoveOption> {
    let mut out = Vec::new();
    let mut kinds: Vec<MoveKind> = MoveKind::ALL.to_vec();
    kinds.sort_by_key(|k| k.key());
    for k in kinds {
        if gate(cx, st, a, k).is_err() {
            continue;
        }
        let e = k.entry();
        for tk in e.targets {
            if *tk == TargetKind::None {
                out.push(MoveOption { key: k, target: None, kind: TargetKind::None, costs: e.costs.to_vec() });
                continue;
            }
            for t in candidates(cx, st, a, k, *tk) {
                out.push(MoveOption { key: k, target: Some(t), kind: *tk, costs: e.costs.to_vec() });
            }
        }
    }
    out
}

fn bad(cx: &Cx, mv: &Move, why: &str, extra: serde_json::Value) -> Ev {
    Ev::new(Code::TargetBad, cx.m).actor(mv.actor).target(mv.target.clone()).data(json!({"key": mv.key.as_str(), "why": why, "more": extra}))
}

/// Fill or check the target of a move (s10 5.2 'fill_target').
pub fn fill_target(cx: &Cx, st: &FightState, mv: Move) -> (Move, Option<Ev>) {
    let Some(k) = MoveKind::of(&mv.key) else {
        let e = Ev::new(Code::NoOption, cx.m).actor(mv.actor).data(json!({"key": mv.key.as_str(), "why": GateReason::UnknownMove.key()}));
        return (mv, Some(e));
    };
    if let Err(r) = gate(cx, st, mv.actor, k) {
        let e = Ev::new(Code::NoOption, cx.m).actor(mv.actor).target(mv.target.clone()).data(json!({"key": k.key(), "why": r.key()}));
        return (mv, Some(e));
    }
    let e = k.entry();
    if mv.target.is_none() && mv.target_kind == TargetKind::None && e.allows(TargetKind::None) {
        return (mv, None);
    }
    if mv.target_kind != TargetKind::None && !e.allows(mv.target_kind) {
        return (mv.clone(), Some(bad(cx, &mv, "kind", json!(mv.target_kind.key()))));
    }
    let kinds: Vec<TargetKind> = if mv.target_kind == TargetKind::None {
        e.targets.iter().copied().filter(|t| *t != TargetKind::None).collect()
    } else {
        vec![mv.target_kind]
    };
    let mut all: Vec<(TargetKind, TargetRef)> = Vec::new();
    for tk in &kinds {
        for t in candidates(cx, st, mv.actor, k, *tk) {
            all.push((*tk, t));
        }
    }
    match &mv.target {
        None => match all.len() {
            0 => {
                let ev = Ev::new(Code::NoOption, cx.m).actor(mv.actor).data(json!({"key": k.key(), "why": "no_target"}));
                (mv, Some(ev))
            }
            1 => {
                let (tk, t) = all.remove(0);
                let out = Move { target: Some(t.clone()), target_kind: tk, ..mv };
                let ev = Ev::new(Code::TargetFilled, cx.m).actor(out.actor).target(Some(t)).data(json!({"key": k.key(), "kind": tk.key()}));
                (out, Some(ev))
            }
            _ => {
                let choices: Vec<serde_json::Value> = all.iter().map(|(_, t)| serde_json::to_value(t).unwrap_or_default()).collect();
                (mv.clone(), Some(bad(cx, &mv, "ambiguous", json!(choices))))
            }
        },
        Some(t) => {
            if all.iter().any(|(tk, x)| x == t && (*tk == mv.target_kind || mv.target_kind == TargetKind::None)) {
                let tk = all.iter().find(|(_, x)| x == t).map(|(tk, _)| *tk).unwrap_or(mv.target_kind);
                return (Move { target_kind: tk, ..mv }, None);
            }
            // the same id under another allowed kind
            let mut other: Vec<TargetKind> = Vec::new();
            for tk in e.targets.iter().copied().filter(|x| *x != TargetKind::None) {
                if candidates(cx, st, mv.actor, k, tk).contains(t) {
                    other.push(tk);
                }
            }
            if other.len() == 1 {
                return (Move { target_kind: other[0], ..mv }, None);
            }
            (mv.clone(), Some(bad(cx, &mv, "not_available", serde_json::Value::Null)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::FightCtx;
    use crate::stub::{fight_state, StubPorts};
    use we_contracts::body::BodyEnv;
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;
    use we_core::units::Compass;

    #[test]
    fn a_current_without_a_direction_is_not_still_water() {
        let mut st = fight_state(&[]);
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let at = Xy::new(0.0, 0.0);
        // no answer from the port, so the body environment is the water
        let no_map = StubPorts::default();
        let cx = Cx { p: &no_map, ctx: &ctx, m: 0 };
        let mut undirected = |depth_m, flow_ms, flow_to: Option<f64>, cx: &Cx| {
            st.env.body = BodyEnv { depth_m, flow_ms, flow_to: flow_to.map(Compass::new), ..BodyEnv::default() };
            undirected_flow(cx, &st, at)
        };
        assert_eq!(undirected(Some(1.5), Some(2.0), None, &cx), Some(2.0), "the speed is known, the direction is not");
        assert_eq!(undirected(Some(1.5), Some(2.0), Some(90.0), &cx), None, "a full current");
        assert_eq!(undirected(Some(1.5), None, None, &cx), None, "no speed = still water");
        assert_eq!(undirected(Some(1.5), Some(0.0), None, &cx), None, "still water needs no direction");
        assert_eq!(undirected(None, Some(2.0), None, &cx), None, "no water");
        assert_eq!(undirected(Some(0.0), Some(2.0), None, &cx), None, "land");
        // the water map answers with a whole vector and overrides the body environment
        let map = StubPorts { water_x_min: Some(-1.0), ..StubPorts::default() };
        let cx = Cx { p: &map, ctx: &ctx, m: 0 };
        assert_eq!(undirected(Some(1.5), Some(2.0), None, &cx), None);
    }
}
