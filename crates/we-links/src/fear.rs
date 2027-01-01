//! Fear checks of the scene (w2 3.3, 3.6, 3.10, 3.11): one composure save (p6 3.15, we-checks) per
//! threat, keyed by the scene stream, and the threat intensities of each kind.

use crate::fight::{composure_save, senseless, SaveRefused};
use crate::ids::LinkId;
use crate::scene::{Scene, SceneEvent, SceneEventKind};
use std::borrow::Cow;
use we_checks::dice::RollKey;
use we_checks::{CheckError, Judge};
use we_contracts::fight::ActorSheet;
use we_contracts::scales::FearState;
use we_core::id::ActorId;
use we_core::rng::KeyPart;

/// The judge of a scene: the standard skills under the check rules of its world (`LinkConfig.rules`).
pub(crate) fn judge(rules: we_checks::Rules) -> Cow<'static, Judge> {
    let usual = Judge::shared();
    if usual.rules == rules {
        Cow::Borrowed(usual)
    } else {
        Cow::Owned(Judge::new(usual.skills.clone(), rules))
    }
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
        Threat::Aimed { p_hit, lethality } => {
            100.0 * p_hit.clamp(0.0, 1.0) * lethality.clamp(0.0, 1.0)
        }
        Threat::Raw(x) => *x,
    };
    if x.is_finite() {
        x.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// One fear save of a sheet at intensity 0..100 under a scene key. An error (a sheet that gives no
/// body, a refused check) means that no save was made: it says nothing about the actor's nerve and is
/// not a Steady result.
pub(crate) fn save(
    s: &Scene,
    sheet: &ActorSheet,
    x: f64,
    key: impl KeyPart,
) -> Result<FearState, CheckError> {
    composure_save(
        &judge(s.config.rules),
        sheet,
        x.clamp(0.0, 100.0),
        s.rng,
        &RollKey::new(("fear", key)),
    )
    .map_err(|(SaveRefused::Sheet(e) | SaveRefused::Save(e))| e)
}

/// Fear check of an actor against a threat; raises the actor's fear state (never lowers it in a
/// scene) and returns the event when the result is Shaken or Panic. Who is out cold or dead, by the
/// actor, the sheet or the fight (`fight::senseless`), fears nothing. A save that cannot be made is
/// the gap 'fear.save' of the body link, whichever link asked (the actor and the error), and leaves
/// the fear state as it was.
pub fn check(
    s: &mut Scene,
    who: ActorId,
    t: &Threat,
    shift: f64,
    key: impl KeyPart,
) -> Option<SceneEvent> {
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
    use crate::fixtures::{add, add_side, scene};
    use crate::scene::{BeastInfo, SceneActor};
    use we_contracts::fight::SheetCondition;
    use we_contracts::keys::{ConditionKey, SideId};
    use we_contracts::scales::FightStatus;
    use we_core::geo::Xy;
    use we_core::id::CreatureId;

    /// Is there a gap of a fear save of this actor?
    fn told(s: &Scene, who: ActorId) -> bool {
        s.diag.iter().any(|d| {
            d.link == LinkId::Body
                && d.code == "fear.save"
                && d.subject.starts_with(&format!("{who}:"))
        })
    }

    #[test]
    fn a_refused_sheet_is_a_gap_not_a_calm_actor() {
        let mut s = scene("fear_sheet");
        let (bad, good) = (add(&mut s, 1, 5.0, 5.0), add(&mut s, 2, 7.0, 5.0));
        let a = s.actors.get_mut(&bad).unwrap();
        a.sheet.mass_kg = f64::NAN;
        a.fear = FearState::Shaken;
        let t = Threat::Strike { lethality: 1.0 };
        assert_eq!(check(&mut s, bad, &t, 0.0, "k"), None);
        assert!(told(&s, bad), "{:?}", s.diag);
        assert_eq!(
            s.actors[&bad].fear,
            FearState::Shaken,
            "an unknown save leaves the fear as it was"
        );
        // a valid sheet is judged: the same threat frightens in some of the rolls, with no gap
        let n = (0..100u64)
            .filter(|i| check(&mut s, good, &t, 0.0, ("k", *i)).is_some())
            .count();
        assert!(n > 0);
        assert!(!told(&s, good), "{:?}", s.diag);
    }

    #[test]
    fn a_refused_save_is_a_gap_not_a_calm_actor() {
        let mut s = scene("fear_save");
        let a = add(&mut s, 1, 5.0, 5.0);
        // a shift that is no number: the save refuses the intensity
        assert_eq!(check(&mut s, a, &Threat::Raw(60.0), f64::NAN, "k"), None);
        assert!(told(&s, a), "{:?}", s.diag);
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
            (0..100u64)
                .filter(|i| check(&mut s, wolf, &Threat::Raw(100.0), 0.0, ("k", *i)).is_some())
                .count()
        };
        assert!(afraid(|_, _| {}) > 0, "awake");
        let by_status = afraid(|s, a| {
            s.fight
                .as_mut()
                .unwrap()
                .status
                .entry(a)
                .or_default()
                .insert(FightStatus::Fainted);
        });
        assert_eq!(by_status, 0);
        let by_sheet = afraid(|s, a| {
            let k = ConditionKey::new(we_fight::ops::cond::FAINTED).unwrap();
            s.actors.get_mut(&a).unwrap().sheet.conditions.insert(
                k,
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
        });
        assert_eq!(by_sheet, 0);
    }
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
            assert_eq!(
                check(&mut s, ill, &Threat::Raw(100.0), 0.0, ("t", ill)),
                None
            );
            let rows: Vec<&str> = s
                .diag
                .iter()
                .filter(|d| d.code == "fear.save")
                .map(|d| d.subject.as_str())
                .collect();
            assert!(
                rows.len() == 1 && rows[0].starts_with(&format!("{ill}:")),
                "{:?}",
                s.diag
            );
            assert_eq!(s.actors[&ill].fear, FearState::Shaken);
        }
    }

    #[test]
    fn intensities() {
        assert_eq!(intensity(&Threat::Strike { lethality: 0.5 }, 1.7), 50.0);
        assert_eq!(intensity(&Threat::Raw(150.0), 1.7), 100.0);
        assert!(
            intensity(
                &Threat::Water {
                    depth_m: 1.5,
                    flow_ms: 1.0
                },
                1.7
            ) > intensity(
                &Threat::Water {
                    depth_m: 0.3,
                    flow_ms: 0.0
                },
                1.7
            )
        );
        assert!(
            intensity(&Threat::Fire { degree: 3 }, 1.7)
                > intensity(&Threat::Fire { degree: 2 }, 1.7)
        );
        assert_eq!(
            intensity(
                &Threat::Strike {
                    lethality: f64::NAN
                },
                1.7
            ),
            0.0
        );
    }
}
