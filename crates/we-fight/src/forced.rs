//! Forced moves, strongest cause first (s10 5.4).

use crate::codes::ForcedVerb;
use crate::ctx::Cx;
use crate::ops::cond;
use crate::options::in_water;
use crate::predicates::*;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::scales::{ForcedCause, FightStatus, GrabWhat, VitalStatus};
use we_core::gap::Known;
use we_core::id::ActorId;
use we_core::math;

/// Panic in force for an actor: Some(until) if a panic forced move is running or the Panic status is set.
pub fn fear_state(st: &FightState, a: ActorId) -> Option<Option<f64>> {
    if let Some(f) = st.forced.get(&a) {
        if f.cause == ForcedCause::Panic && f.until_s.is_none_or(|u| u > st.time_s) {
            return Some(f.until_s);
        }
    }
    st.has_status(a, FightStatus::Panic).then_some(None)
}

fn fm(a: ActorId, verb: ForcedVerb, cause: ForcedCause, until: Option<f64>, target: Option<ActorId>) -> ForcedMove {
    ForcedMove { actor: a, verb: verb.move_key(), cause, until_s: until, target: target.map(TargetRef::Actor) }
}

/// \[NEW\] Depth times flow, m2/s, above which the current takes an adult of `HV_REF_MASS_KG` off his feet
/// (s13 ford `hv_swept` 1.2, `ref_mass_kg` 70; the same figures as we-acts-social `motion::FORD_HV_SWEPT`
/// and `FORD_REF_MASS_KG`).
const HV_SWEPT: f64 = 1.2;
const HV_REF_MASS_KG: f64 = 70.0;

/// \[NEW\] The feet hold (DECISIONS.md 30): the water is below the swim depth, and depth times flow, scaled by
/// the mass, is not above `HV_SWEPT`.
fn has_footing(s: &ActorSheet, w: &FightWater, flow: f64) -> bool {
    w.depth_m < we_contracts::env::SWIM_DEPTH_FRAC * s.height_m && s.mass_kg > 0.0 && w.depth_m * flow * (HV_REF_MASS_KG / s.mass_kg) <= HV_SWEPT
}

/// The verb of a stored forced move.
pub fn verb_of(f: &ForcedMove) -> Option<ForcedVerb> {
    ForcedVerb::from_key(f.verb.as_str())
}

/// The forced move of an actor this moment, if any.
pub fn forced_for(cx: &Cx, st: &FightState, a: ActorId, fear: Option<Option<f64>>) -> Known<Option<ForcedMove>> {
    let Some(s) = st.bodies.get(&a) else { return Known::Value(None) };
    let v = match cx.p.vital_status(s) {
        Known::Value(v) => v,
        Known::Gap(g) => return Known::Gap(g),
    };
    if v == VitalStatus::Dead || st.has_status(a, FightStatus::Out) {
        return Known::Value(None);
    }
    let end = st.time_s + cx.ctx.step_s;
    if v == VitalStatus::Unconscious {
        return Known::Value(Some(fm(a, ForcedVerb::Lie, ForcedCause::Unconscious, None, None)));
    }
    if has_cond(s, cond::FAINTED) {
        return Known::Value(Some(fm(a, ForcedVerb::Collapse, ForcedCause::Shock, None, None)));
    }
    if has_cond(s, cond::UNCONSCIOUS) {
        return Known::Value(Some(fm(a, ForcedVerb::Lie, ForcedCause::Unconscious, None, None)));
    }
    if let Some(w) = in_water(cx, st, a) {
        let flow = math::hypot(w.flow_m_s.x, w.flow_m_s.y);
        if flow > 0.0 {
            if !able(cx, st, a) {
                return Known::Value(Some(fm(a, ForcedVerb::Swept, ForcedCause::Swept, Some(end), None)));
            }
            // Who stands is not asked how he swims.
            if !has_footing(s, &w, flow) {
                match cx.p.swim_speed_m_s(s, &w) {
                    Known::Value(sw) if flow > sw => return Known::Value(Some(fm(a, ForcedVerb::Swept, ForcedCause::Swept, Some(end), None))),
                    Known::Value(_) => {}
                    Known::Gap(g) => return Known::Gap(g),
                }
            }
        }
    }
    if has_cond(s, cond::GRABBED) || st.grabbed.values().any(|g| g.target == a && g.what == GrabWhat::Body) {
        let holder = st.grabbed.iter().find(|(h, g)| **h != a && g.target == a && g.what == GrabWhat::Body).map(|(h, _)| *h);
        if let Some(h) = holder {
            // \[NEW\] s10 5.4 asks the holder to be able; an unconscious holder would then never let go. Here
            // the captive tries whenever it is able, and 'escape' frees it without a contest from a holder
            // who is not able (s10 5.9).
            if able(cx, st, a) {
                return Known::Value(Some(fm(a, ForcedVerb::Escape, ForcedCause::Grabbed, Some(end), Some(h))));
            }
        }
    }
    if let Some(until) = fear {
        if able(cx, st, a) {
            return Known::Value(Some(fm(a, ForcedVerb::Flee, ForcedCause::Panic, Some(until.unwrap_or(end)), None)));
        }
    }
    Known::Value(None)
}
