//! Smell, touch and vibration (s08 3.12, channels.py). Wind is not read here: the emitter's strength
//! function (the scene field) owns the plume physics.

use we_contracts::perception::{Barrier, Senses, SmellEmission};
use we_contracts::scales::{Medium, SightLevel, SmellLevel, SourceKind, TouchLevel, VibrationLevel};

/// Share of the range that is still faint.
pub const FAINT_SHARE: f64 = 1.0;
/// Share of the range that is clear \[REG\].
pub const CLEAR_SHARE: f64 = 0.3;
/// Arm reach for touch, m (adult 0.6-0.75 m, NASA-STD-3000).
pub const TOUCH_M: f64 = 0.7;

/// Smell level. `strength` is S = C / C_threshold at the nose from the scene field (Field form);
/// `clear_ratio` (s08 8.7 \[NEW\]) makes a strong plume Clear.
pub fn smell_level(em: &SmellEmission, senses: &Senses, barrier: Option<&Barrier>, d: f64, strength: Option<f64>, clear_ratio: Option<f64>) -> SmellLevel {
    if !(senses.smell > 0.0) || barrier.is_some_and(|b| b.smell_blocked) {
        return SmellLevel::None;
    }
    match em {
        SmellEmission::Field { .. } => match strength {
            Some(s) if s.is_finite() => {
                let x = s * senses.smell;
                if clear_ratio.is_some_and(|c| x >= c) {
                    SmellLevel::Clear
                } else if x >= 1.0 {
                    SmellLevel::Faint
                } else {
                    SmellLevel::None
                }
            }
            _ => SmellLevel::None,
        },
        SmellEmission::MixedIndoor { range_m, .. } => {
            let r = range_m * senses.smell;
            if !(r > 0.0) || d > r * FAINT_SHARE {
                SmellLevel::None
            } else if d <= r * CLEAR_SHARE {
                SmellLevel::Clear
            } else {
                SmellLevel::Faint
            }
        }
    }
}

/// Touch: persons, animals and objects within reach; with `open_path` (bug B10) a solid barrier
/// (one that blocks sight) prevents it.
pub fn touch_level(kind: SourceKind, senses: &Senses, d: f64, barrier: Option<&Barrier>, open_path: bool) -> TouchLevel {
    let touchable = matches!(kind, SourceKind::Person | SourceKind::Animal | SourceKind::Object);
    let blocked = open_path && barrier.is_some_and(|b| b.sight_blocked);
    if touchable && senses.touch > 0.0 && d <= TOUCH_M && !blocked {
        TouchLevel::Touch
    } else {
        TouchLevel::None
    }
}

/// Touched without seeing (groped): under water or seen no better than a silhouette.
pub fn touched_unseen(observer_medium: Medium, sight: SightLevel) -> bool {
    observer_medium == Medium::Water || sight <= SightLevel::Silhouette
}

/// Ground vibration felt within its range, not under water.
pub fn vibration_level(vibration_m: f64, d: f64, observer_medium: Medium) -> VibrationLevel {
    if vibration_m > 0.0 && d <= vibration_m && observer_medium != Medium::Water {
        VibrationLevel::Felt
    } else {
        VibrationLevel::None
    }
}
