//! Fear checks of the scene (w2 3.3, 3.6, 3.10, 3.11): one composure save (p6 3.15, we-checks) per
//! threat, keyed by the scene stream, and the threat intensities of each kind.

use crate::fight::{composure_save, senseless, SaveRefused};
use crate::ids::LinkId;
use crate::scene::{Scene, SceneEvent, SceneEventKind};
use std::sync::OnceLock;
use we_checks::dice::RollKey;
use we_checks::Judge;
use we_contracts::fight::ActorSheet;
use we_contracts::scales::FearState;
use we_core::gap::{Gap, Known};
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

/// One fear save of a sheet at intensity 0..100 under a scene key. A refused sheet
/// ('body.fear.sheet') or a refused save ('body.fear.save') is a gap: it says nothing about the
/// actor's nerve, so it is unknown, not Steady.
pub fn save(s: &Scene, sheet: &ActorSheet, x: f64, key: impl KeyPart) -> Known<FearState> {
    let gap = |code| Known::Gap(Gap::new(code).about(sheet.actor));
    match composure_save(sheet, x.clamp(0.0, 100.0), s.rng, &RollKey::new(("fear", key))) {
        Ok(r) => Known::Value(r),
        Err(SaveRefused::Sheet) => gap("body.fear.sheet"),
        Err(SaveRefused::Save) => gap("body.fear.save"),
    }
}

/// Fear check of an actor against a threat; raises the actor's fear state (never lowers it in a
/// scene) and returns the event when the result is Shaken or Panic. Who is out cold or dead, by the
/// actor, the sheet or the fight (`fight::senseless`), fears nothing. An unknown save leaves the fear
/// state as it was and is recorded as a gap of the body link (the owner of fear checks, w2 3.10),
/// whichever link asked.
pub fn check(s: &mut Scene, who: ActorId, t: &Threat, shift: f64, key: impl KeyPart) -> Option<SceneEvent> {
    let a = s.actors.get(&who)?;
    if !a.alive || a.unconscious || senseless(s, who) {
        return None;
    }
    let x = (intensity(t, a.height_m()) + shift).clamp(0.0, 100.0);
    if x <= 0.0 {
        return None;
    }
    let sheet = a.sheet.clone();
    let r = match save(s, &sheet, x, key) {
        Known::Value(r) => r,
        Known::Gap(g) => {
            s.gap(LinkId::Body, g.code.as_str(), who);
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
    use crate::fixtures::{add, add_side, scene};
    use crate::scene::{BeastInfo, SceneActor};
    use we_contracts::fight::SheetCondition;
    use we_contracts::keys::{ConditionKey, SideId};
    use we_contracts::scales::FightStatus;
    use we_core::geo::Xy;
    use we_core::id::CreatureId;

    #[test]
    fn a_refused_sheet_is_a_gap_not_a_calm_actor() {
        let mut s = scene("fear_sheet");
        let (bad, good) = (add(&mut s, 1, 5.0, 5.0), add(&mut s, 2, 7.0, 5.0));
        let a = s.actors.get_mut(&bad).unwrap();
        a.sheet.mass_kg = f64::NAN;
        a.fear = FearState::Shaken;
        let t = Threat::Strike { lethality: 1.0 };
        assert_eq!(check(&mut s, bad, &t, 0.0, "k"), None);
        assert!(s.has_gap_for("body.fear.sheet", bad), "{:?}", s.diag);
        assert_eq!(s.actors[&bad].fear, FearState::Shaken, "an unknown save leaves the fear as it was");
        // a valid sheet is judged: the same threat frightens in some of the rolls, with no gap
        let n = (0..100u64).filter(|i| check(&mut s, good, &t, 0.0, ("k", *i)).is_some()).count();
        assert!(n > 0);
        assert!(!s.has_gap_for("body.fear.sheet", good) && !s.has_gap("body.fear.save"), "{:?}", s.diag);
    }

    #[test]
    fn a_refused_save_is_a_gap_not_a_calm_actor() {
        let mut s = scene("fear_save");
        let a = add(&mut s, 1, 5.0, 5.0);
        // a shift that is no number: the save refuses the intensity
        assert_eq!(check(&mut s, a, &Threat::Raw(60.0), f64::NAN, "k"), None);
        assert!(s.has_gap_for("body.fear.save", a), "{:?}", s.diag);
        assert_eq!(s.actors[&a].fear, FearState::Steady);
    }

    #[test]
    fn a_beast_out_cold_fears_nothing() {
        // the scene's `unconscious` follows a world body: a beast's faint shows only in the fight and on its sheet
        let afraid = |faint: fn(&mut Scene, ActorId)| {
            let mut s = scene("fear_senseless");
            add_side(&mut s, 1, 8.0, 5.0, 1);
            let wolf = ActorId::Creature(CreatureId(7));
            let mut x = SceneActor::person(wolf, Xy::new(5.0, 5.0));
            x.side = Some(SideId(2));
            x.beast = Some(BeastInfo::default());
            s.actors.insert(wolf, x);
            assert!(crate::fight::open_fight(&mut s));
            faint(&mut s, wolf);
            (0..100u64).filter(|i| check(&mut s, wolf, &Threat::Raw(100.0), 0.0, ("k", *i)).is_some()).count()
        };
        assert!(afraid(|_, _| {}) > 0, "awake");
        let by_status = afraid(|s, a| {
            s.fight.as_mut().unwrap().status.entry(a).or_default().insert(FightStatus::Fainted);
        });
        assert_eq!(by_status, 0);
        let by_sheet = afraid(|s, a| {
            let k = ConditionKey::new(we_fight::ops::cond::FAINTED).unwrap();
            s.actors.get_mut(&a).unwrap().sheet.conditions.insert(k, SheetCondition { level: 1, until_s: None });
        });
        assert_eq!(by_sheet, 0);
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
