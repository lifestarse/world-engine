//! Action timing (s06 3.23, timing.py): durations of strikes, steps, dashes, manual actions, doors
//! (MTM-1), the per-step action budget and move order.

use crate::exertion::ROUND_S;
use crate::locomotion::{
    drag_plan, rise_seconds, speed_ms, sprint_ms, Carrier, DragEnv, Gait, Ground, MoveEnv,
    MoverView,
};
use crate::params::BodyParams;
use serde::{Deserialize, Serialize};
use we_checks::body_ref::{BodyAttr, REF_AGE_Y, REF_MASS_KG, REF_REACTION_MS};
use we_contracts::ports::TimedAct;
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

// Item work without a body action of its own (s09 3.18 cost keys), seconds of a healthy adult. Putting,
// hiding and searching take the seconds of the exchange classes (s13 6.2, 6.3.6); throwing and dressing
// those of the act primitives `throw`, `wear` and `doff` (s11 3.1, estimates there: [unverified]).
/// Put a held thing down.
pub const PUT_S: f64 = 1.0;
/// Throw a held thing.
pub const THROW_S: f64 = 1.0;
/// Hide a thing somewhere in the place.
pub const HIDE_PLACE_S: f64 = 4.0;
/// Hide a thing in the own bag.
pub const HIDE_BAG_S: f64 = 2.0;
/// Put on a piece of clothing (a coat).
pub const WEAR_S: f64 = 20.0;
/// Take off a piece of clothing.
pub const TAKE_OFF_S: f64 = 15.0;
/// Search a place (one careful look through a room).
pub const SEARCH_PLACE_S: f64 = 60.0;
/// Search a person.
pub const SEARCH_PERSON_S: f64 = 20.0;
/// Slots a thing is stowed into and drawn from (s09 3.18).
const STOW_SLOTS: [&str; 4] = ["belt", "sheath", "bag", "back"];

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
        matches!(
            self,
            ActionKind::Take
                | ActionKind::HandOver
                | ActionKind::Draw { .. }
                | ActionKind::Stow { .. }
                | ActionKind::Bandage
                | ActionKind::Tourniquet
                | ActionKind::DoorOpen
                | ActionKind::DoorClose
                | ActionKind::Bolt
                | ActionKind::KeyInLock
                | ActionKind::Ring
        )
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
    /// Fine motor capacity now: `caps.fine` of the body, which holds the factor of cold hands already.
    pub fine_hands: f64,
    pub max_force_n: f64,
    pub reaction_ms: f64,
    /// Gravity of the place, m/s2 (`with_g`): dragging needs it. None = unknown, the reference gravity stands in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g_ms2: Option<f64>,
}

impl TimingView {
    /// \[NEW\] A rested, healthy, unloaded adult on level ground: the body of seconds quoted without a
    /// person (a catalogue, a menu). All capacities are 1, so hand work takes its table time.
    pub fn reference(p: &BodyParams) -> TimingView {
        let mover = MoverView::light(REF_AGE_Y, BodyAttr::HeightM.at_age(REF_AGE_Y), REF_MASS_KG);
        TimingView {
            walk_ms: speed_ms(&mover, Gait::Walk, &MoveEnv::default(), p),
            sprint_ms: sprint_ms(&mover) * mover.effort_speed,
            rise_s: rise_seconds(mover.speed_cap, mover.load_frac, p),
            fine_hands: 1.0,
            max_force_n: crate::exertion::max_force_n(mover.strength, mover.mass_kg, 1.0, None),
            reaction_ms: REF_REACTION_MS,
            g_ms2: None,
            mover,
        }
    }
    /// The same body at a place of gravity 'g', m/s2.
    #[must_use]
    pub fn with_g(mut self, g: f64) -> TimingView {
        self.g_ms2 = Some(g);
        self
    }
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

/// Seconds of hand work that takes 'base' with sound hands: poor fine motor control slows it (s06 3.23).
fn manual_seconds(base: f64, v: &TimingView, p: &BodyParams) -> f64 {
    base / v.fine_hands.max(p.cfg.manual_floor)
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
        ActionKind::Dash { m } => {
            dash_seconds(v.sprint_ms, if *m > 0.0 { *m } else { p.cfg.rush_m })
        }
        ActionKind::Syllables { n } => f64::from(*n) / p.cfg.syl_per_s,
        ActionKind::Drag1m => {
            let c = Carrier {
                view: v.mover.clone(),
                max_force_n: v.max_force_n,
            };
            let plan = drag_plan(
                &[c],
                70.0,
                0.0,
                &DragEnv::land(Ground::Grass, 0.0, v.g_ms2.unwrap_or(we_core::units::G0)),
                1.0,
                p,
            );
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
        manual_seconds(base, v, p)
    } else {
        base
    }
}

/// Seconds of an act of the `BodyTiming` port for this body. None = the body cannot do it (no speed to
/// walk with). `TimingView` does not know how many hands are usable: a port asks `Body::hold_limits`.
pub fn timed_seconds(act: TimedAct, v: &TimingView, p: &BodyParams) -> Option<f64> {
    let kind = match act {
        TimedAct::Take => ActionKind::Take,
        TimedAct::HandOver => ActionKind::HandOver,
        TimedAct::DoorOpen => ActionKind::DoorOpen,
        TimedAct::DoorClose => ActionKind::DoorClose,
        TimedAct::Bolt => ActionKind::Bolt,
        TimedAct::KeyInLock => ActionKind::KeyInLock,
        TimedAct::Round => return Some(ROUND_S),
        TimedAct::Step { n } => ActionKind::Step { n },
    };
    Some(action_seconds(&kind, v, p)).filter(|s| s.is_finite())
}

/// Seconds of an item verb by its cost key (s09 3.18) for this body: the one table of these keys.
/// None for a key or a slot nobody knows ("none", "stow:worn").
pub fn item_seconds(cost_key: &str, v: &TimingView, p: &BodyParams) -> Option<f64> {
    let base = match cost_key {
        "take" | "pick_up" => return Some(action_seconds(&ActionKind::Take, v, p)),
        "give" => return Some(action_seconds(&ActionKind::HandOver, v, p)),
        "put" => PUT_S,
        "throw" => THROW_S,
        "hide:place" => HIDE_PLACE_S,
        "hide:bag" => HIDE_BAG_S,
        "wear" => WEAR_S,
        "take_off" => TAKE_OFF_S,
        "search:place" => SEARCH_PLACE_S,
        "search:person" => SEARCH_PERSON_S,
        _ => {
            let (verb, slot) = cost_key.split_once(':')?;
            if !STOW_SLOTS.contains(&slot) || !p.cfg.draw_s.contains_key(slot) {
                return None;
            }
            let kind = match verb {
                "draw" => ActionKind::Draw {
                    slot: slot.to_string(),
                },
                "stow" => ActionKind::Stow {
                    slot: slot.to_string(),
                },
                _ => return None,
            };
            return Some(action_seconds(&kind, v, p));
        }
    };
    Some(manual_seconds(base, v, p))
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
    Spent {
        done,
        used_s: used,
        reactions: ((step_s / ROUND_S).floor() as u32).max(1),
        order_key: v.reaction_ms / 1000.0 + first,
    }
}

/// order_moves: sort by (reaction_ms, action duration, id).
pub fn order_moves<Id: Ord + Copy>(rows: &[(Id, f64, f64)]) -> Vec<Id> {
    let mut v = rows.to_vec();
    v.sort_by(|a, b| {
        a.1.total_cmp(&b.1)
            .then(a.2.total_cmp(&b.2))
            .then(a.0.cmp(&b.0))
    });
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
        let mover = MoverView {
            age: 30.0,
            height_m: 1.75,
            mass_kg: 70.0,
            speed_cap: 1.0,
            healthy_speed_cap: 1.0,
            effort_speed: 1.0,
            lying: false,
            agility: 1.0,
            strength: 1.0,
            swim_skill: 45.0,
            load_frac: 0.0,
            pace: 1.0,
        };
        TimingView {
            mover,
            walk_ms: 1.4,
            sprint_ms: 7.5,
            rise_s: 1.5,
            fine_hands: 1.0,
            max_force_n: 402.0,
            reaction_ms: 240.0,
            g_ms2: None,
        }
    }

    /// Every cost key of the item verbs (s09 3.18).
    const ITEM_KEYS: [&str; 19] = [
        "take",
        "pick_up",
        "put",
        "throw",
        "give",
        "hide:place",
        "hide:bag",
        "wear",
        "take_off",
        "stow:belt",
        "stow:sheath",
        "stow:bag",
        "stow:back",
        "draw:belt",
        "draw:sheath",
        "draw:bag",
        "draw:back",
        "search:place",
        "search:person",
    ];

    #[test]
    fn every_item_cost_key_has_its_seconds() {
        let p = BodyParams::default();
        let v = TimingView::reference(&p);
        let mut numb = v.clone();
        numb.fine_hands = 0.5;
        for key in ITEM_KEYS {
            let s = item_seconds(key, &v, &p).unwrap_or_else(|| panic!("no seconds for {key}"));
            assert!(s.is_finite() && s > 0.0, "{key}: {s}");
            assert_eq!(
                item_seconds(key, &numb, &p),
                Some(2.0 * s),
                "{key}: poor hands"
            );
        }
        let secs = |key: &str| item_seconds(key, &v, &p).unwrap();
        assert_eq!(
            (secs("take"), secs("pick_up"), secs("give")),
            (
                p.cfg.action_s.take,
                p.cfg.action_s.take,
                p.cfg.action_s.hand_over
            )
        );
        assert_eq!(
            (
                secs("draw:belt"),
                secs("draw:sheath"),
                secs("draw:back"),
                secs("draw:bag")
            ),
            (1.0, 1.5, 3.0, 8.0)
        );
        assert_eq!(secs("stow:bag"), 12.0);
        // the exchange classes give the same acts these seconds (s13 6.2, 6.3.6)
        assert_eq!(
            (secs("put"), secs("hide:place"), secs("hide:bag")),
            (1.0, 4.0, 2.0)
        );
        assert_eq!((secs("search:place"), secs("search:person")), (60.0, 20.0));
        // the act primitives throw, wear and doff are the same acts (s11 3.1)
        assert_eq!(
            (secs("throw"), secs("wear"), secs("take_off")),
            (1.0, 20.0, 15.0)
        );
        for key in [
            "",
            "none",
            "drop",
            "draw",
            "stow",
            "draw:",
            "draw:hand",
            "draw:worn",
            "stow:worn",
            "stow:pocket",
            "hide:back",
            "search:bag",
            "search",
            "take:bag",
            "draw:bag:x",
        ] {
            assert_eq!(item_seconds(key, &v, &p), None, "{key:?}");
        }
        // a slot the owner's table does not name is unknown, not one second
        let mut bare = BodyParams::default();
        bare.cfg.draw_s.remove("back");
        assert_eq!(
            (
                item_seconds("draw:back", &v, &bare),
                item_seconds("stow:back", &v, &bare)
            ),
            (None, None)
        );
    }

    #[test]
    fn the_acts_of_the_timing_port_have_their_seconds() {
        let p = BodyParams::default();
        let v = TimingView::reference(&p);
        let secs = |act, v: &TimingView| timed_seconds(act, v, &p);
        assert_eq!(secs(TimedAct::Take, &v), Some(p.cfg.action_s.take));
        assert_eq!(secs(TimedAct::HandOver, &v), Some(p.cfg.action_s.hand_over));
        assert_eq!(secs(TimedAct::DoorOpen, &v), Some(DOOR_OPEN_S));
        assert_eq!(
            (secs(TimedAct::DoorClose, &v), secs(TimedAct::Bolt, &v)),
            (Some(DOOR_CLOSE_S), Some(DOOR_CLOSE_S))
        );
        assert_eq!(secs(TimedAct::KeyInLock, &v), Some(KEY_IN_LOCK_S));
        assert_eq!(
            secs(TimedAct::Round, &v),
            Some(we_contracts::fight::ROUND_S)
        );
        assert_eq!(
            secs(TimedAct::Step { n: 3 }, &v),
            Some(action_seconds(&ActionKind::Step { n: 3 }, &v, &p))
        );
        let stuck = TimingView { walk_ms: 0.0, ..v };
        assert_eq!(
            secs(TimedAct::Step { n: 1 }, &stuck),
            None,
            "impossible, not infinitely long"
        );
        assert!(secs(TimedAct::Take, &stuck).is_some());
    }

    #[test]
    fn the_reference_view_takes_the_table_times() {
        let p = BodyParams::default();
        let v = TimingView::reference(&p);
        assert_eq!(action_seconds(&ActionKind::DoorOpen, &v, &p), DOOR_OPEN_S);
        assert_eq!(
            action_seconds(&ActionKind::KeyInLock, &v, &p),
            KEY_IN_LOCK_S
        );
        assert_eq!(action_seconds(&ActionKind::Rise, &v, &p), 0.0);
        assert!(
            v.walk_ms > 1.0 && v.sprint_ms > v.walk_ms && v.rise_s.is_finite(),
            "{v:?}"
        );
        assert!((v.max_force_n - 402.0).abs() < 1.0, "{}", v.max_force_n);
        let step = action_seconds(&ActionKind::Step { n: 1 }, &v, &p);
        assert!(step.is_finite() && step > 0.0, "{step}");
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
        assert_eq!(
            action_seconds(&ActionKind::Syllables { n: 10 }, &v, &p),
            2.0
        );
        assert!(action_seconds(&ActionKind::Drag1m, &v, &p).is_finite());
        assert!(
            action_seconds(&ActionKind::Drag1m, &v.clone().with_g(30.0), &p)
                > action_seconds(&ActionKind::Drag1m, &v.clone().with_g(1.6), &p),
            "a heavy planet makes a heavy drag"
        );
        let s = spend_actions(
            &[ActionKind::Take, ActionKind::Strike, ActionKind::Take],
            3.0,
            &v,
            &p,
        );
        assert_eq!(s.done, 1);
        assert_eq!(s.reactions, 1);
        assert_eq!(
            order_moves(&[(2u32, 240.0, 1.0), (1, 240.0, 1.0), (3, 200.0, 5.0)]),
            vec![3, 1, 2]
        );
    }
}
