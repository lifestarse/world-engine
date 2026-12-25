//! Fear checks of the scene (w2 3.3, 3.6, 3.10, 3.11): one composure save (p6 3.15, we-checks) per
//! threat, keyed by the scene stream, and the threat intensities of each kind.

use crate::ids::LinkId;
use crate::scene::{Scene, SceneEvent, SceneEventKind};
use std::sync::OnceLock;
use we_checks::dice::{DiceScope, DiceSource, RollKey};
use we_checks::saves::SaveEffect;
use we_checks::{CheckError, Judge};
use we_contracts::fight::ActorSheet;
use we_contracts::scales::FearState;
use we_core::id::ActorId;
use we_core::rng::KeyPart;

pub(crate) fn judge() -> &'static Judge {
    static J: OnceLock<Judge> = OnceLock::new();
    J.get_or_init(Judge::standard)
}

/// A threat for a fear check.
#[derive(Clone, Debug, PartialEq)]
pub enum Threat {
    /// Expected lethality 0..1 of a strike or a hazard.
    Strike { lethality: f64 },
    /// Water of a depth and flow against a stature.
    Water { depth_m: f64, flow_ms: f64 },
    /// Fire: a burn of this degree.
    Fire { degree: u8 },
    /// A weapon aimed: hit probability times expected wound lethality.
    Aimed { p_hit: f64, lethality: f64 },
    /// A ready intensity 0..100.
    Raw(f64),
}

/// Intensity 0..100 of a threat for a body of 'height_m'.
pub fn intensity(t: &Threat, height_m: f64) -> f64 {
    let x = match t {
        // 100 x wound lethality (w2 3.10 threat_level).
        Threat::Strike { lethality } => 100.0 * lethality,
        // [NEW] depth over chest height, raised by flow (1 m/s doubles it). // [unverified]
        Threat::Water { depth_m, flow_ms } => {
            let chest = we_contracts::env::BODY_FRACTIONS.chest * height_m.max(0.5);
            100.0 * (depth_m / chest).clamp(0.0, 1.5) * (1.0 + flow_ms.max(0.0)) / 1.5
        }
        // [NEW] second degree 40, third 70. // [unverified]
        Threat::Fire { degree } => match degree {
            0 | 1 => 10.0,
            2 => 40.0,
            _ => 70.0,
        },
        Threat::Aimed { p_hit, lethality } => 100.0 * p_hit.clamp(0.0, 1.0) * lethality.clamp(0.0, 1.0),
        Threat::Raw(x) => *x,
    };
    if x.is_finite() {
        x.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// One fear save of a sheet at intensity 0..100 under a scene key. An error (a sheet that gives no
/// body, a refused check) means that no save was made: it is not a Steady result.
fn save(s: &Scene, sheet: &ActorSheet, x: f64, key: impl KeyPart) -> Result<FearState, CheckError> {
    let actor = we_fight::kernel::actor_of(sheet)?;
    let src = DiceSource::from_root(s.rng, DiceScope::Scene);
    let k = RollKey::new(("fear", key));
    let r = judge().save_fear(&actor, x.clamp(0.0, 100.0), &src, &k)?;
    Ok(match r.effect {
        SaveEffect::Panic => FearState::Panic,
        SaveEffect::Shaken => FearState::Shaken,
        _ => FearState::Steady,
    })
}

/// Fear check of an actor against a threat; raises the actor's fear state (never lowers it in a
/// scene) and returns the event when the result is Shaken or Panic. A save that cannot be made is the
/// gap 'fear.save' (the actor and the error) and leaves the fear state as it was.
pub fn check(s: &mut Scene, who: ActorId, t: &Threat, shift: f64, key: impl KeyPart) -> Option<SceneEvent> {
    let a = s.actors.get(&who)?;
    if !a.alive || a.unconscious {
        return None;
    }
    let x = (intensity(t, a.height_m()) + shift).clamp(0.0, 100.0);
    if x <= 0.0 {
        return None;
    }
    let sheet = a.sheet.clone();
    let r = match save(s, &sheet, x, key) {
        Ok(r) => r,
        Err(e) => {
            s.gap(LinkId::Body, "fear.save", format!("{who}:{e}"));
            return None;
        }
    };
    let a = s.actors.get_mut(&who)?;
    if r > a.fear {
        a.fear = r;
    }
    let kind = match r {
        FearState::Panic => SceneEventKind::FearPanic,
        FearState::Shaken => SceneEventKind::FearShaken,
        FearState::Steady => return None,
    };
    Some(SceneEvent::new(kind, Some(who), s.moment))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add, scene};

    /// Review pass 1 (DECISIONS 29): a fear save that cannot be made is a gap, never a silent Steady,
    /// and the fear the actor already has stays.
    #[test]
    fn a_save_that_cannot_be_made_is_a_gap() {
        for mass_kg in [0.0, f64::NAN] {
            let mut s = scene("bad_sheet");
            let (well, ill) = (add(&mut s, 1, 5.0, 5.0), add(&mut s, 2, 6.0, 5.0));
            let a = s.actor_mut(ill).unwrap();
            a.sheet.mass_kg = mass_kg;
            a.fear = FearState::Shaken;
            check(&mut s, well, &Threat::Raw(100.0), 0.0, ("t", well));
            assert!(!s.has_gap("fear.save"), "{:?}", s.diag);
            assert_eq!(check(&mut s, ill, &Threat::Raw(100.0), 0.0, ("t", ill)), None);
            let rows: Vec<&str> = s.diag.iter().filter(|d| d.code == "fear.save").map(|d| d.subject.as_str()).collect();
            assert!(rows.len() == 1 && rows[0].starts_with(&format!("{ill}:")), "{:?}", s.diag);
            assert_eq!(s.actors[&ill].fear, FearState::Shaken);
        }
    }

    #[test]
    fn intensities() {
        assert_eq!(intensity(&Threat::Strike { lethality: 0.5 }, 1.7), 50.0);
        assert_eq!(intensity(&Threat::Raw(150.0), 1.7), 100.0);
        assert!(intensity(&Threat::Water { depth_m: 1.5, flow_ms: 1.0 }, 1.7) > intensity(&Threat::Water { depth_m: 0.3, flow_ms: 0.0 }, 1.7));
        assert!(intensity(&Threat::Fire { degree: 3 }, 1.7) > intensity(&Threat::Fire { degree: 2 }, 1.7));
        assert_eq!(intensity(&Threat::Strike { lethality: f64::NAN }, 1.7), 0.0);
    }
}
