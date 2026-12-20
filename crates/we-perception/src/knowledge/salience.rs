//! Memory importance of an event (s08 3.6, salience.py).

use serde::{Deserialize, Serialize};
use we_core::math;

/// Importance of an unremarkable event.
pub const FLOOR: f64 = 0.1;
/// Band of an event that threatens, hurts or addresses the knower.
pub const TOP_BAND: f64 = 0.6;
/// Band of an event that involves the knower.
pub const MID_BAND: f64 = 0.5;

/// Kinds and flags of an event that map to salience classes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Threat,
    Pain,
    Addressed,
    Hit,
    Wound,
    Other,
}

/// What the knower experienced.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SalienceEvent {
    pub kind: Option<EventKind>,
    pub involves_me: bool,
    pub threat: bool,
    pub pain: bool,
    pub addressed_me: bool,
    /// Mood-event weight 1..10 of the mind subsystem.
    pub mood_weight: Option<f64>,
    /// Emotion and strength 1..10, weighed by the mind port.
    pub emotion: Option<(String, u8)>,
    pub flags: Vec<EventKind>,
}

/// The mind subsystem as seen by knowledge (bug B16: an injected trait, not a global install).
pub trait MindPort {
    /// Mood-event weight 1..10 of an emotion at a strength; None = unknown emotion.
    fn mood_weight(&self, emotion: &str, strength: u8) -> Option<f64>;
}

/// s08 3.6. Examples: {} -> 0.1; involves_me -> 0.55; addressed_me -> 0.64; threat + weight 9 -> 0.96.
pub fn salience(ev: &SalienceEvent, mind: Option<&dyn MindPort>) -> f64 {
    let clamp_w = |w: f64| if w.is_finite() { w.clamp(1.0, 10.0) / 10.0 } else { FLOOR };
    let base = if let Some(w) = ev.mood_weight {
        clamp_w(w)
    } else if let Some((e, s)) = &ev.emotion {
        match mind.and_then(|m| m.mood_weight(e, *s)) {
            Some(w) => clamp_w(w),
            None => FLOOR,
        }
    } else {
        FLOOR
    };
    let mut top = ev.threat || ev.pain || ev.addressed_me;
    let mut mid = ev.involves_me;
    for k in ev.kind.iter().chain(ev.flags.iter()) {
        match k {
            EventKind::Threat | EventKind::Pain | EventKind::Addressed | EventKind::Hit | EventKind::Wound => top = true,
            EventKind::Other => {}
        }
    }
    if top {
        mid = false;
    }
    let band = if top {
        TOP_BAND
    } else if mid {
        MID_BAND
    } else {
        return math::round_to(base, 3);
    };
    math::round_to((band + (1.0 - band) * base).min(1.0), 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples() {
        assert_eq!(salience(&SalienceEvent::default(), None), 0.1);
        assert_eq!(salience(&SalienceEvent { involves_me: true, ..Default::default() }, None), 0.55);
        assert_eq!(salience(&SalienceEvent { addressed_me: true, ..Default::default() }, None), 0.64);
        assert_eq!(salience(&SalienceEvent { threat: true, mood_weight: Some(9.0), ..Default::default() }, None), 0.96);
        assert_eq!(salience(&SalienceEvent { mood_weight: Some(5.0), ..Default::default() }, None), 0.5);
        assert_eq!(salience(&SalienceEvent { kind: Some(EventKind::Hit), ..Default::default() }, None), 0.64);
    }

    #[test]
    fn flags_never_lower_importance() {
        for w in 1..=10 {
            let w = f64::from(w);
            let plain = salience(&SalienceEvent { mood_weight: Some(w), ..Default::default() }, None);
            let mid = salience(&SalienceEvent { mood_weight: Some(w), involves_me: true, ..Default::default() }, None);
            let top = salience(&SalienceEvent { mood_weight: Some(w), pain: true, ..Default::default() }, None);
            assert!(mid >= plain && top >= mid, "w {w}");
            if w < 10.0 {
                assert!(mid < top);
            }
        }
    }

    struct M;
    impl MindPort for M {
        fn mood_weight(&self, e: &str, s: u8) -> Option<f64> {
            (e == "fear").then_some(f64::from(s))
        }
    }

    #[test]
    fn emotion_through_port() {
        let ev = SalienceEvent { emotion: Some(("fear".into(), 8)), ..Default::default() };
        assert_eq!(salience(&ev, Some(&M)), 0.8);
        let bad = SalienceEvent { emotion: Some(("glee".into(), 8)), ..Default::default() };
        assert_eq!(salience(&bad, Some(&M)), 0.1);
    }
}
