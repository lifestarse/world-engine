//! Action timing (s06 3.23, timing.py): durations of strikes, steps, dashes, manual actions, doors
//! (MTM-1), the per-step action budget and move order.

use crate::exertion::ROUND_S;
use crate::locomotion::{drag_plan, Carrier, DragEnv, Ground, MoverView};
use crate::params::BodyParams;
use serde::{Deserialize, Serialize};
use we_core::math;

/// Dash acceleration time constant, s (Furusawa, Hill, Parkinson 1927).
pub const DASH_TAU_S: f64 = 1.2;
/// One MTM-1 time measurement unit, s.
pub const TMU_S: f64 = 0.036;
/// Door open = R30B + G1A + T90S + M30B + RL1 (MTM-1).
pub const DOOR_OPEN_S: f64 = TMU_S * (12.9 + 2.0 + 5.4 + 13.4 + 2.0);
/// Door close = bolt = R30B + G1A + M30B + RL1.
pub const DOOR_CLOSE_S: f64 = TMU_S * (12.9 + 2.0 + 13.4 + 2.0);
/// Key in lock = P3NSD + 2 T90S + RL1, plus one second of turning.
pub const KEY_IN_LOCK_S: f64 = TMU_S * (53.4 + 2.0 * 5.4 + 2.0) + 1.0;
/// Ring = R30B + APA.
pub const RING_S: f64 = TMU_S * (12.9 + 10.6);

/// A timed action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Strike,
    Thrust,
    Defend,
    Step { n: u32 },
    Rise,
    Dash { m: f64 },
    Syllables { n: u32 },
    Drag1m,
    Draw { slot: String },
    Stow { slot: String },
    Take,
    HandOver,
    Dive,
    Bandage,
    Tourniquet,
    DoorOpen,
    DoorClose,
    Bolt,
    KeyInLock,
    Ring,
    BreakDoor,
}

impl ActionKind {
    /// Manual actions are slowed by poor fine motor control.
    pub fn manual(&self) -> bool {
        matches!(self, ActionKind::Take | ActionKind::HandOver | ActionKind::Draw { .. } | ActionKind::Stow { .. } | ActionKind::Bandage | ActionKind::Tourniquet | ActionKind::DoorOpen | ActionKind::DoorClose | ActionKind::Bolt | ActionKind::KeyInLock | ActionKind::Ring)
    }
}

/// What timing needs to know of a body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimingView {
    pub mover: MoverView,
    /// Walking speed now, m/s.
    pub walk_ms: f64,
    /// Sprint speed now, m/s.
    pub sprint_ms: f64,
    pub rise_s: f64,
    /// caps.fine * hand factor.
    pub fine_hands: f64,
    pub max_force_n: f64,
    pub reaction_ms: f64,
}

/// Distance of a dash after t s: vmax (t - tau (1 - exp(-t/tau))).
pub fn dash_distance(vmax: f64, t: f64) -> f64 {
    vmax * (t - DASH_TAU_S * (1.0 - math::exp(-t / DASH_TAU_S)))
}

/// Seconds to dash 'm' metres (bisection, 60 iterations); inf without speed.
pub fn dash_seconds(vmax: f64, m: f64) -> f64 {
    if vmax <= 0.0 {
        return f64::INFINITY;
    }
    let (mut lo, mut hi) = (0.0, m / vmax + 10.0 * DASH_TAU_S);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if dash_distance(vmax, mid) < m {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// action_seconds(kind, body).
pub fn action_seconds(kind: &ActionKind, v: &TimingView, p: &BodyParams) -> f64 {
    let a = &p.cfg.action_s;
    let base = match kind {
        ActionKind::Strike | ActionKind::Thrust | ActionKind::BreakDoor => ROUND_S,
        ActionKind::Defend => 0.0,
        ActionKind::Step { n } => {
            if v.walk_ms <= 0.0 {
                f64::INFINITY
            } else {
                f64::from(*n) * crate::locomotion::step_length(v.mover.height_m) / v.walk_ms
            }
        }
        ActionKind::Rise => {
            if v.mover.lying {
                v.rise_s
            } else {
                0.0
            }
        }
        ActionKind::Dash { m } => dash_seconds(v.sprint_ms, if *m > 0.0 { *m } else { p.cfg.rush_m }),
        ActionKind::Syllables { n } => f64::from(*n) / p.cfg.syl_per_s,
        ActionKind::Drag1m => {
            let c = Carrier { view: v.mover.clone(), max_force_n: v.max_force_n };
            let plan = drag_plan(&[c], 70.0, 0.0, &DragEnv::land(Ground::Grass, 0.0), 1.0, p);
            plan.seconds.unwrap_or(f64::INFINITY)
        }
        ActionKind::Draw { slot } => p.cfg.draw_s.get(slot).copied().unwrap_or(1.0),
        ActionKind::Stow { slot } => p.cfg.draw_s.get(slot).copied().unwrap_or(1.0) * 1.5, // [unverified]
        ActionKind::Take => a.take,
        ActionKind::HandOver => a.hand_over,
        ActionKind::Dive => a.dive,
        ActionKind::Bandage => a.pressure_bandage,
        ActionKind::Tourniquet => a.tourniquet,
        ActionKind::DoorOpen => DOOR_OPEN_S,
        ActionKind::DoorClose | ActionKind::Bolt => DOOR_CLOSE_S,
        ActionKind::KeyInLock => KEY_IN_LOCK_S,
        ActionKind::Ring => RING_S,
    };
    if kind.manual() {
        base / v.fine_hands.max(p.cfg.manual_floor)
    } else {
        base
    }
}

/// Result of spending a step on a list of actions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spent {
    /// How many actions of the list fit.
    pub done: usize,
    pub used_s: f64,
    /// Reactions (defences) available: floor(step/ROUND_S), at least 1.
    pub reactions: u32,
    /// reaction_ms/1000 + first action seconds.
    pub order_key: f64,
}

/// spend_actions(list, step_s): sequential until time runs out.
pub fn spend_actions(list: &[ActionKind], step_s: f64, v: &TimingView, p: &BodyParams) -> Spent {
    let mut used = 0.0;
    let mut done = 0;
    let mut first = 0.0;
    for (i, a) in list.iter().enumerate() {
        let s = action_seconds(a, v, p);
        if i == 0 {
            first = s;
        }
        if used + s > step_s + 1e-9 {
            break;
        }
        used += s;
        done += 1;
    }
    Spent { done, used_s: used, reactions: ((step_s / ROUND_S).floor() as u32).max(1), order_key: v.reaction_ms / 1000.0 + first }
}

/// order_moves: sort by (reaction_ms, action duration, id).
pub fn order_moves<Id: Ord + Copy>(rows: &[(Id, f64, f64)]) -> Vec<Id> {
    let mut v = rows.to_vec();
    v.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)).then(a.0.cmp(&b.0)));
    v.into_iter().map(|r| r.0).collect()
}

/// Moment length by scene kind: fight/water/chase ROUND_S; daily step_min x 60 (C5: callers pass step_s).
pub fn step_seconds(kind: we_contracts::scales::SceneKind, step_min: f64) -> f64 {
    match kind {
        we_contracts::scales::SceneKind::Daily => step_min * 60.0,
        _ => ROUND_S,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> TimingView {
        let mover = MoverView { age: 30.0, height_m: 1.75, mass_kg: 70.0, speed_cap: 1.0, healthy_speed_cap: 1.0, effort_speed: 1.0, lying: false, agility: 1.0, strength: 1.0, swim_skill: 45.0, load_frac: 0.0 };
        TimingView { mover, walk_ms: 1.4, sprint_ms: 7.5, rise_s: 1.5, fine_hands: 1.0, max_force_n: 402.0, reaction_ms: 240.0 }
    }

    #[test]
    fn durations() {
        let p = BodyParams::default();
        assert!((DOOR_OPEN_S - 1.2852).abs() < 1e-4);
        assert!((DOOR_CLOSE_S - 1.0908).abs() < 1e-4);
        assert!((KEY_IN_LOCK_S - 3.3832).abs() < 1e-4);
        assert!((RING_S - 0.846).abs() < 1e-4);
        let v = view();
        assert_eq!(action_seconds(&ActionKind::Strike, &v, &p), 3.0);
        let d = action_seconds(&ActionKind::Dash { m: 5.0 }, &v, &p);
        assert!((dash_distance(7.5, d) - 5.0).abs() < 1e-6);
        let mut clumsy = v.clone();
        clumsy.fine_hands = 0.5;
        assert_eq!(action_seconds(&ActionKind::Take, &clumsy, &p), 2.0);
        assert_eq!(action_seconds(&ActionKind::Syllables { n: 10 }, &v, &p), 2.0);
        assert!(action_seconds(&ActionKind::Drag1m, &v, &p).is_finite());
        let s = spend_actions(&[ActionKind::Take, ActionKind::Strike, ActionKind::Take], 3.0, &v, &p);
        assert_eq!(s.done, 1);
        assert_eq!(s.reactions, 1);
        assert_eq!(order_moves(&[(2u32, 240.0, 1.0), (1, 240.0, 1.0), (3, 200.0, 5.0)]), vec![3, 1, 2]);
    }
}
