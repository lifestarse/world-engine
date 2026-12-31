//! Saving throws with physical models (p6 3.15): poison (probit LD50), disease (virulence x vitality), shock (ATLS class) and
//! fear (composure). What cold does to a body is the law of its heat (`crate::cold`), without a roll.

use crate::actor::{capacities, vital_status, Actor, VitalStatus};
use crate::body_ref::shock_class;
use crate::dice::{DiceSource, RollKey};
use crate::error::{finite, in_range, non_negative, CheckError};
use crate::ids::DiseaseId;
use crate::judge::Judge;
use crate::resolve::{roll_d100, CheckCtx, CheckResult, D100};
use serde::{Deserialize, Serialize};
use we_core::error::{InvalidInput, InvalidReason};
use we_core::id::ActorId;
use we_core::math;
use we_core::rng::{tag, KeyHasher, KeyPart};
use we_core::scale::{Degree, SkillId};

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveKind {
    Poison = 0,
    Disease = 1,
    Shock = 3,
    Fear = 4,
}

/// Key tag of a save kind.
pub(crate) const TAG_SAVE_KIND: u8 = tag::USER + 2;

impl KeyPart for SaveKind {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(TAG_SAVE_KIND);
        h.uint(*self as u64);
    }
}

/// What a save did to the actor.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveEffect {
    None,
    Poisoned,
    Lethal,
    Ill,
    Severe,
    Holds,
    Faint,
    Collapse,
    Dead,
    Steady,
    Shaken,
    Panic,
}

/// Why a save was decided without dice.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoReason {
    NoDose,
    DoseFarBelow,
    DoseFarAbove,
    Immune,
    Harmless,
    Dead,
    NoLoss,
    /// The fear check could not be attempted (the actor is down).
    Impossible,
}

/// Kind-specific numbers of a save.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveExtra {
    Poison { dose_ratio: f64 },
    Disease { disease: DiseaseId },
    Shock { shock_class: u8 },
    Fear { check: Box<CheckResult> },
}

/// Result of a save. `d100` is None for automatic outcomes (p6 7.11: no fake margin 0).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveResult {
    pub kind: SaveKind,
    pub actor: ActorId,
    pub key: RollKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d100: Option<D100>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<AutoReason>,
    pub success: bool,
    pub degree: Degree,
    pub effect: SaveEffect,
    pub extra: SaveExtra,
}

impl SaveResult {
    pub fn margin(&self) -> Option<i32> {
        self.d100.as_ref().map(|d| d.margin)
    }
}

/// Probit slope of the default dose-response.
pub const POISON_SLOPE: f64 = 4.0;

/// Survival percent of a dose (probit, 50 % at the LD50 by construction): ratio = dose/(ld50 mass);
/// 100 (1 - .5 (1 + erf(slope log10(ratio) / sqrt 2))); 100 if ratio <= 0.
pub fn poison_survival_percent(dose_mg: f64, ld50_mg_kg: f64, mass_kg: f64, slope: f64) -> f64 {
    let ratio = dose_mg / (ld50_mg_kg * mass_kg);
    if !(ratio > 0.0) {
        return 100.0;
    }
    let z = slope * math::log10(ratio);
    100.0 * (1.0 - 0.5 * (1.0 + math::erf(z / math::SQRT_2)))
}

fn save_key(key: &RollKey, kind: SaveKind, actor: ActorId) -> RollKey {
    key.sub(("save", kind, actor))
}

fn auto(kind: SaveKind, actor: &Actor, key: &RollKey, passed: bool, reason: AutoReason, effect: SaveEffect, extra: SaveExtra) -> SaveResult {
    SaveResult {
        kind,
        actor: actor.id,
        key: *key,
        target: None,
        d100: None,
        auto: Some(reason),
        success: passed,
        degree: if passed { Degree::Success } else { Degree::Failure },
        effect,
        extra,
    }
}

/// Roll a save target (rounded half-even, clamped 1..99).
fn finish(kind: SaveKind, actor: &Actor, key: &RollKey, target: f64, src: &DiceSource, extra: SaveExtra) -> Result<SaveResult, CheckError> {
    let t = math::clamp(math::round_half_even(target), 1.0, 99.0) as u8;
    let d = roll_d100(t, src, &save_key(key, kind, actor.id), 0, 0)?;
    Ok(SaveResult {
        kind,
        actor: actor.id,
        key: *key,
        target: Some(t),
        success: d.success,
        degree: d.degree,
        d100: Some(d),
        auto: None,
        effect: SaveEffect::None,
        extra,
    })
}

impl Judge {
    /// Poison (p6 3.15): dose 0 -> auto pass; survival >= 99.5 -> auto pass (Poisoned if ratio >= .1);
    /// <= .5 -> auto Lethal; else roll vs survival: fail Lethal, pass Poisoned (ratio >= .1) or None.
    pub fn save_poison(&self, actor: &Actor, dose_mg: f64, ld50_mg_kg: f64, src: &DiceSource, key: &RollKey) -> Result<SaveResult, CheckError> {
        let dose = non_negative(dose_mg, "dose_mg")?;
        let ld50 = finite(ld50_mg_kg, "ld50_mg_kg")?;
        if !(ld50 > 0.0) {
            return Err(InvalidInput::new("ld50_mg_kg", InvalidReason::Other("must be > 0")).into());
        }
        let k = SaveKind::Poison;
        let mass = actor.body.mass_kg;
        let ratio = dose / (ld50 * mass);
        let extra = SaveExtra::Poison { dose_ratio: ratio };
        if dose == 0.0 {
            return Ok(auto(k, actor, key, true, AutoReason::NoDose, SaveEffect::None, extra));
        }
        let sub = if ratio >= 0.1 { SaveEffect::Poisoned } else { SaveEffect::None };
        let target = poison_survival_percent(dose, ld50, mass, POISON_SLOPE);
        if target >= 99.5 {
            return Ok(auto(k, actor, key, true, AutoReason::DoseFarBelow, sub, extra));
        }
        if target <= 0.5 {
            return Ok(auto(k, actor, key, false, AutoReason::DoseFarAbove, SaveEffect::Lethal, extra));
        }
        let mut r = finish(k, actor, key, target, src, extra)?;
        r.effect = if r.success { sub } else { SaveEffect::Lethal };
        Ok(r)
    }

    /// Disease (p6 3.15): immune or harmless -> auto pass; target 100 (1 - virulence)(.6 + .4 endurance);
    /// pass None; degree <= -2 Severe; else Ill. Immunity belongs to the body.
    pub fn save_disease(&self, actor: &Actor, disease: DiseaseId, virulence: f64, src: &DiceSource, key: &RollKey) -> Result<SaveResult, CheckError> {
        let v = in_range(virulence, 0.0, 1.0, "virulence")?;
        let k = SaveKind::Disease;
        let extra = SaveExtra::Disease { disease };
        let immune = actor.body.immunity.contains(&disease);
        if immune || v == 0.0 {
            let reason = if immune || v > 0.0 { AutoReason::Immune } else { AutoReason::Harmless };
            return Ok(auto(k, actor, key, true, reason, SaveEffect::None, extra));
        }
        let vitality = 0.6 + 0.4 * math::clamp(capacities(actor).endurance, 0.0, 1.0);
        let mut r = finish(k, actor, key, 100.0 * (1.0 - v) * vitality, src, extra)?;
        r.effect = if r.success {
            SaveEffect::None
        } else if r.degree.value() <= -2 {
            SaveEffect::Severe
        } else {
            SaveEffect::Ill
        };
        Ok(r)
    }

    /// Shock (p6 3.15): dead -> auto Dead; class 0 -> auto pass; target {95, 75, 40, 10}[class] *
    /// (.7 + .3 endurance); pass Holds; fail Faint below class 3, else Collapse.
    pub fn save_shock(&self, actor: &Actor, src: &DiceSource, key: &RollKey) -> Result<SaveResult, CheckError> {
        let sc = shock_class(actor.blood_lost_l, &actor.body);
        let k = SaveKind::Shock;
        let extra = SaveExtra::Shock { shock_class: sc };
        if vital_status(actor) == VitalStatus::Dead {
            return Ok(auto(k, actor, key, false, AutoReason::Dead, SaveEffect::Dead, extra));
        }
        if sc == 0 {
            return Ok(auto(k, actor, key, true, AutoReason::NoLoss, SaveEffect::None, extra));
        }
        self.shock_roll(actor, sc, src, key, extra)
    }

    fn shock_roll(&self, actor: &Actor, sc: u8, src: &DiceSource, key: &RollKey, extra: SaveExtra) -> Result<SaveResult, CheckError> {
        let mut r = finish(SaveKind::Shock, actor, key, shock_target(sc, capacities(actor).endurance), src, extra)?;
        r.effect = if r.success {
            SaveEffect::Holds
        } else if sc < 3 {
            SaveEffect::Faint
        } else {
            SaveEffect::Collapse
        };
        Ok(r)
    }

    /// Fear (p6 3.15): composure check keyed `key.sub("fear")` with modifier -.6 intensity + 20
    /// (intensity 0..100); impossible -> None; pass Steady; degree <= -2 Panic; else Shaken.
    pub fn save_fear(&self, actor: &Actor, intensity: f64, src: &DiceSource, key: &RollKey) -> Result<SaveResult, CheckError> {
        let i = in_range(intensity, 0.0, 100.0, "intensity")?;
        let c = self.check(actor, SkillId::COMPOSURE, src, &key.sub("fear"), &CheckCtx::default().with_modifier(-0.6 * i + 20.0))?;
        let effect = if !c.possible() {
            SaveEffect::None
        } else if c.success() {
            SaveEffect::Steady
        } else if c.degree().value() <= -2 {
            SaveEffect::Panic
        } else {
            SaveEffect::Shaken
        };
        Ok(SaveResult {
            kind: SaveKind::Fear,
            actor: actor.id,
            key: *key,
            target: c.target(),
            d100: c.d100.clone(),
            auto: (!c.possible()).then_some(AutoReason::Impossible),
            success: c.success(),
            degree: c.degree(),
            effect,
            extra: SaveExtra::Fear { check: Box::new(c) },
        })
    }
}

/// Shock target by class and endurance.
pub fn shock_target(class: u8, endurance: f64) -> f64 {
    let base = match class {
        0 => 100.0,
        1 => 95.0,
        2 => 75.0,
        3 => 40.0,
        _ => 10.0,
    };
    base * (0.7 + 0.3 * math::clamp(endurance, 0.0, 1.0))
}

/// Risk below this is under the d100 resolution: survive without a roll.
pub const MIN_ROLLED_RISK: f64 = 0.005;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{tests::*, with_body};
    use crate::body_ref::{blood_volume_l, Body, BodyOverrides};
    use crate::dice::DiceScope;
    use we_core::id::WorldSeed;

    fn src(n: u64) -> DiceSource {
        DiceSource::new(WorldSeed(n), DiceScope::Body)
    }

    #[test]
    fn poison_curve() {
        // p6 6.18
        assert!((poison_survival_percent(50.0, 1.0, 50.0, 4.0) - 50.0).abs() < 1e-9);
        assert!(poison_survival_percent(5.0, 1.0, 50.0, 4.0) > 99.0);
        assert!(poison_survival_percent(500.0, 1.0, 50.0, 4.0) < 1.0);
        assert!(poison_survival_percent(300.0, 10.0, 10.0, 4.0) < poison_survival_percent(300.0, 10.0, 70.0, 4.0));
        assert_eq!(poison_survival_percent(0.0, 10.0, 70.0, 4.0), 100.0);
    }

    #[test]
    fn poison_saves() {
        // p6 6.44
        let j = Judge::standard();
        let a = adult(1);
        let ld50 = 10.0;
        let dose = ld50 * a.body.mass_kg;
        let n = 6000u64;
        let survived = (0..n).filter(|&i| j.save_poison(&a, dose, ld50, &src(1), &RollKey::new(i)).unwrap().success).count();
        let rate = survived as f64 / n as f64;
        assert!((rate - 0.5).abs() < 0.03, "{rate}");
        for i in 0..300u64 {
            let trace = j.save_poison(&a, dose / 100.0, ld50, &src(1), &RollKey::new(i)).unwrap();
            assert!(trace.success && trace.d100.is_none());
            let huge = j.save_poison(&a, dose * 100.0, ld50, &src(1), &RollKey::new(i)).unwrap();
            assert_eq!(huge.effect, SaveEffect::Lethal);
        }
        let none = j.save_poison(&a, 0.0, ld50, &src(1), &RollKey::new(0u64)).unwrap();
        assert_eq!(none.auto, Some(AutoReason::NoDose));
        assert!(j.save_poison(&a, -1.0, ld50, &src(1), &RollKey::new(0u64)).is_err());
        assert!(j.save_poison(&a, 1.0, 0.0, &src(1), &RollKey::new(0u64)).is_err());
    }

    #[test]
    fn immunity_is_body() {
        // p6 6.45
        let j = Judge::standard();
        let flu = DiseaseId::named("flu");
        let body = crate::body_ref::make_body(30.0, 0.0, &[flu], &BodyOverrides::new()).unwrap();
        let a = Actor::new(pid(1), body);
        let r = j.save_disease(&a, flu, 0.5, &src(2), &RollKey::new("x")).unwrap();
        assert!(r.success && r.d100.is_none() && r.auto == Some(AutoReason::Immune));
        let swapped = with_body(&a, Body::reference(30.0).unwrap());
        assert!(j.save_disease(&swapped, flu, 0.5, &src(2), &RollKey::new("x")).unwrap().auto.is_none());
        let harmless = j.save_disease(&swapped, flu, 0.0, &src(2), &RollKey::new("x")).unwrap();
        assert_eq!(harmless.auto, Some(AutoReason::Harmless));
        assert!(j.save_disease(&swapped, flu, 1.5, &src(2), &RollKey::new("x")).is_err());
    }

    #[test]
    fn shock_targets_decrease() {
        let a = adult(1);
        let t: Vec<f64> = (1..=4).map(|c| shock_target(c, 1.0)).collect();
        assert!(t.windows(2).all(|w| w[0] > w[1]));
        let j = Judge::standard();
        let mut hurt = a.clone();
        hurt.blood_lost_l = 0.2 * blood_volume_l(&hurt.body);
        let r = j.save_shock(&hurt, &src(4), &RollKey::new("s")).unwrap();
        assert!(matches!(r.effect, SaveEffect::Holds | SaveEffect::Faint));
        assert_eq!(j.save_shock(&a, &src(4), &RollKey::new("s")).unwrap().auto, Some(AutoReason::NoLoss));
        hurt.blood_lost_l = blood_volume_l(&hurt.body);
        assert_eq!(j.save_shock(&hurt, &src(4), &RollKey::new("s")).unwrap().effect, SaveEffect::Dead);
    }

    #[test]
    fn fear() {
        let j = Judge::standard();
        let calm = adult(1).with_skill(SkillId::COMPOSURE, 90).unwrap();
        let jumpy = adult(2);
        let count = |a: &Actor| (0..1000u64).filter(|&i| j.save_fear(a, 60.0, &src(5), &RollKey::new(i)).unwrap().success).count();
        assert!(count(&calm) > count(&jumpy) + 300);
        assert!(j.save_fear(&calm, 101.0, &src(5), &RollKey::new(0u64)).is_err());
    }

}
