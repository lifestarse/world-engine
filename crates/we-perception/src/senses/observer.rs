//! Senses of an observer from the body view and permanent traits (s08 3.9, observer.py).
//! Unknown age means no age correction at all, explicitly not "as if 30".

use crate::error::{PResult, PerceptionError};
use crate::senses::sound::heard_as_db;
use serde::{Deserialize, Serialize};
use we_contracts::perception::{Senses, SensesBodyView};
use we_contracts::scales::{Medium, Sense};
use we_contracts::world::SpeciesProfile;
use we_core::math;

/// Age -> acuity multiplier. Elliott D., Yang K., Whitaker D. (1995) Optom Vis Sci 72:186.
pub const AGE_ACUITY: [(f64, f64); 5] = [
    (20.0, 1.0),
    (50.0, 1.0),
    (65.0, 0.8),
    (75.0, 0.63),
    (90.0, 0.5),
];
/// Age -> retinal light multiplier. Weale R. (1961) Br J Physiol Opt.
pub const AGE_LUX: [(f64, f64); 4] = [(20.0, 1.0), (40.0, 0.7), (60.0, 0.33), (80.0, 0.2)];
/// Age -> hearing loss dB, 0.5-2 kHz, sex-averaged. ISO 7029:2017.
pub const AGE_HEARING_LOSS: [(f64, f64); 7] = [
    (18.0, 0.0),
    (40.0, 2.0),
    (50.0, 4.0),
    (60.0, 8.0),
    (70.0, 15.0),
    (80.0, 25.0),
    (90.0, 35.0),
];
/// |myopia| diopters -> acuity multiplier. Smith G. (1991) Optom Vis Sci 68:591.
pub const MYOPIA_ACUITY: [(f64, f64); 6] = [
    (0.0, 1.0),
    (0.5, 0.67),
    (1.0, 0.33),
    (2.0, 0.13),
    (3.0, 0.08),
    (6.0, 0.05),
];

/// Age of presbyopia (Duane 1922; Hofstetter 1950).
pub const PRESBYOPIA_AGE: f64 = 45.0;
/// Dark-adaptation deficit, log units \[REG\] (Hecht, Haig & Chase 1937 J Gen Physiol 20:831; Lamb & Pugh 2004).
pub const DARK_DEFICIT_LG: f64 = 3.0;
/// Dark-adaptation time constant, minutes \[REG\].
pub const DARK_TAU_MIN: f64 = 7.0;
/// Light level counted as "bright" before darkness, lx.
pub const BRIGHT_LUX: f64 = 100.0;
/// Visual cone narrowing per % blood alcohol \[REG\].
pub const BAC_CONE_PER_PCT: f64 = 2.5;
/// Acuity loss per % blood alcohol \[REG\].
pub const BAC_SIGHT_PER_PCT: f64 = 1.0;
/// Acuity loss at full fatigue \[REG\].
pub const FATIGUE_SIGHT: f64 = 0.15;
/// Acuity factor in shock \[REG\].
pub const SHOCK_SIGHT: f64 = 0.5;
/// Hearing loss in shock, dB \[REG\].
pub const SHOCK_LOSS_DB: f64 = 10.0;
/// Cone narrowing at full pain \[REG\].
pub const PAIN_CONE: f64 = 0.3;
/// Conductive loss of water in the ears, dB \[REG\] (20-30 dB).
pub const WATER_EARS_LOSS_DB: f64 = 25.0;
/// Acuity factor with the head under water \[REG\] (the cornea loses ~40 D).
pub const SUBMERGED_SIGHT: f64 = 0.1;
/// Light gain of a tapetum \[REG\].
pub const NIGHT_EYES_LUX: f64 = 6.0;
/// Binocular field, degrees (Traquair; Spector 1990, Clinical Methods ch. 116).
pub const FIELD_DEG: f64 = 200.0;
/// Monocular field, degrees.
pub const MONO_FIELD_DEG: f64 = 160.0;

/// Piecewise-linear table lookup, clamped at both ends.
pub fn interp(table: &[(f64, f64)], x: f64) -> f64 {
    let xs: Vec<f64> = table.iter().map(|p| p.0).collect();
    let ys: Vec<f64> = table.iter().map(|p| p.1).collect();
    math::interp_linear(&xs, &ys, x)
}

/// \[NEW\] (s08 8.6) Species overrides of the human-only constants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SpeciesSenses {
    /// Sharpness of the eyes (human 1).
    pub acuity: f64,
    pub field_deg: f64,
    pub mono_field_deg: f64,
    /// Multiplier of the nose (dogs ~ much more; humans 1).
    pub smell_mult: f64,
    /// Light gain of a tapetum when `night_eyes` is set.
    pub night_eyes_lux: f64,
    /// Extra hearing loss (negative = keener ears), dB.
    pub hearing_offset_db: f64,
    /// Whether faces of this species are a distinct sight level for observers.
    pub has_face: bool,
}

impl Default for SpeciesSenses {
    fn default() -> Self {
        SpeciesSenses {
            acuity: 1.0,
            field_deg: FIELD_DEG,
            mono_field_deg: MONO_FIELD_DEG,
            smell_mult: 1.0,
            night_eyes_lux: NIGHT_EYES_LUX,
            hearing_offset_db: 0.0,
            has_face: true,
        }
    }
}

/// Permanent observer traits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SenseTraits {
    pub deaf: bool,
    pub blind: bool,
    /// \[NEW\] Sharpness of the person's own eyes over the average of his age (1 = average).
    pub acuity: f64,
    pub hearing_loss_db: f64,
    /// Negative diopters for myopia.
    pub myopia_d: f64,
    pub glasses: bool,
    pub smell_loss: bool,
    /// Species tapetum.
    pub night_eyes: bool,
    pub species: SpeciesSenses,
}

impl Default for SenseTraits {
    fn default() -> Self {
        SenseTraits {
            deaf: false,
            blind: false,
            acuity: 1.0,
            hearing_loss_db: 0.0,
            myopia_d: 0.0,
            glasses: false,
            smell_loss: false,
            night_eyes: false,
            species: SpeciesSenses::default(),
        }
    }
}

impl SenseTraits {
    /// \[NEW\] The senses of a species (s08 8.6), each as a ratio of its reach to the human one. A sense the record does
    /// not have is missing: no eyes, deaf, no nose.
    pub fn of_species(p: &SpeciesProfile) -> SenseTraits {
        let ratio = |s: Sense| p.reach_m(s) / s.human_reach_m();
        let hearing = ratio(Sense::Hearing);
        SenseTraits {
            blind: p.reach_m(Sense::Sight) <= 0.0,
            deaf: hearing <= 0.0,
            smell_loss: p.reach_m(Sense::Smell) <= 0.0,
            night_eyes: p.night_eyes,
            species: SpeciesSenses {
                acuity: ratio(Sense::Sight),
                smell_mult: ratio(Sense::Smell),
                // a reach that falls with 1/r: 20 log10
                hearing_offset_db: if hearing > 0.0 {
                    -20.0 * math::log10(hearing)
                } else {
                    0.0
                },
                ..SpeciesSenses::default()
            },
            ..SenseTraits::default()
        }
    }
}

/// \[NEW\] Light in which hand work is not hindered, lx (we-checks `light_modifier` is 0 from here on).
pub const FULL_WORK_LUX: f64 = 100.0;

/// \[NEW\] The light of a place as this species works in it: eyes for the night see it NIGHT_EYES_LUX times brighter; who
/// has no eyes does not work by light, so the dark takes nothing from him.
pub fn work_lux(p: &SpeciesProfile, lux: f64) -> f64 {
    if p.reach_m(Sense::Sight) <= 0.0 {
        lux.max(FULL_WORK_LUX)
    } else if p.night_eyes {
        lux * NIGHT_EYES_LUX
    } else {
        lux
    }
}

/// Dark adaptation factor: 1 when adapted or after dim light; 10^(-3 exp(-t/7)) minutes after bright light.
pub fn dark_factor(t_min: Option<f64>, lux_before: f64) -> f64 {
    match t_min {
        None => 1.0,
        Some(_) if lux_before < BRIGHT_LUX => 1.0,
        Some(t) => math::powf(
            10.0,
            -DARK_DEFICIT_LG * math::exp(-t.max(0.0) / DARK_TAU_MIN),
        ),
    }
}

/// s08 3.9 `senses_of`. `tunnel(arousal)` is the body's visual-field share; required when arousal > 0.
pub fn senses_of(
    body: &SensesBodyView,
    traits: &SenseTraits,
    tunnel: Option<&dyn Fn(f64) -> f64>,
) -> PResult<Senses> {
    if !traits.acuity.is_finite() || !traits.species.acuity.is_finite() {
        return Err(PerceptionError::Invalid("acuity"));
    }
    let pf = body.part_functions.clone().unwrap_or_default();
    let age = body.age_years.filter(|a| a.is_finite());
    let bac = body.bac_pct().unwrap_or(0.0).max(0.0);
    let fatigue = body.fatigue.unwrap_or(0.0).clamp(0.0, 1.0);
    let pain = body.pain.unwrap_or(0.0).clamp(0.0, 1.0);
    let arousal = body.arousal.unwrap_or(0.0);
    let shock = body.shock.unwrap_or(false);
    let submerged = body.submerged.unwrap_or(false);
    let ears = pf.ears.unwrap_or(1.0);
    let hearing_loss = if traits.deaf || ears <= 0.0 {
        f64::INFINITY
    } else {
        let mut l = traits.hearing_loss_db + traits.species.hearing_offset_db;
        if let Some(a) = age {
            l += interp(&AGE_HEARING_LOSS, a);
        }
        if ears < 1.0 {
            l += -20.0 * math::log10(ears);
        }
        if body.water_in_ears.unwrap_or(false) {
            l += WATER_EARS_LOSS_DB;
        }
        l += body.stunned_db.unwrap_or(0.0).max(0.0);
        if shock {
            l += SHOCK_LOSS_DB;
        }
        l
    };
    // s08 3.10: eyes = pf.eyes, else max(left_eye, right_eye) with each missing eye defaulting to 1
    // (an injury model reporting only the damaged eye must not blind the person).
    let eyes = pf.best_eye().unwrap_or(1.0);
    let mut sight = if traits.blind || body.blinded.unwrap_or(false) || eyes <= 0.0 {
        0.0
    } else {
        let age_x = age.map_or(1.0, |a| interp(&AGE_ACUITY, a));
        let myopia = if traits.glasses {
            1.0
        } else {
            interp(&MYOPIA_ACUITY, traits.myopia_d.min(0.0).abs())
        };
        let x = eyes
            * age_x
            * myopia
            * traits.acuity.max(0.0)
            * traits.species.acuity.max(0.0)
            * (1.0 - BAC_SIGHT_PER_PCT * bac).max(0.0)
            * (1.0 - FATIGUE_SIGHT * fatigue)
            * if shock { SHOCK_SIGHT } else { 1.0 }
            * if submerged { SUBMERGED_SIGHT } else { 1.0 };
        x.max(0.0)
    };
    let (l, r) = (pf.left_eye.unwrap_or(1.0), pf.right_eye.unwrap_or(1.0));
    let one_eye = l.min(r) <= 0.0 && 0.0 < l.max(r);
    let sp = &traits.species;
    let mut cone = if one_eye {
        sp.mono_field_deg
    } else {
        sp.field_deg
    } * (1.0 - BAC_CONE_PER_PCT * bac).max(0.1)
        * (1.0 - PAIN_CONE * pain);
    if arousal > 0.0 {
        let f = tunnel.ok_or(PerceptionError::MissingTunnel)?;
        let share = f(arousal);
        if !share.is_finite() {
            return Err(PerceptionError::Invalid("tunnel share"));
        }
        cone = cone.min(sp.field_deg * share.clamp(0.0, 1.0));
    }
    let dark = match body.dark_adapt_min {
        Some(Some(t)) => dark_factor(Some(t), body.lux_before.unwrap_or(BRIGHT_LUX)),
        _ => 1.0,
    };
    let lux_factor = age.map_or(1.0, |a| interp(&AGE_LUX, a))
        * dark
        * if traits.night_eyes {
            sp.night_eyes_lux
        } else {
            1.0
        };
    let hearing = if hearing_loss.is_finite() {
        math::powf(10.0, -hearing_loss / 20.0).min(1.0)
    } else {
        0.0
    };
    let mut smell = if traits.smell_loss || submerged {
        0.0
    } else {
        sp.smell_mult.max(0.0)
    };
    let mut touch = 1.0 - 0.5 * pain;
    let near_ok = if traits.glasses {
        Some(true)
    } else {
        age.map(|a| a < PRESBYOPIA_AGE)
    };
    let asleep = body.asleep.unwrap_or(false);
    if asleep {
        sight = 0.0;
        smell = 0.0;
        touch = 0.5;
        cone = 0.0;
    }
    Ok(Senses {
        sight,
        hearing,
        // ears keener than the human ones: the background decides, so the figure ends at 0
        hearing_loss_db: hearing_loss.is_finite().then_some(hearing_loss.max(0.0)),
        smell,
        touch,
        cone_deg: cone.clamp(0.0, 360.0),
        asleep,
        lux_factor,
        near_ok,
        medium: if submerged {
            Medium::Water
        } else {
            Medium::Air
        },
        stunned: body.stunned_db.is_some_and(|s| s > 0.0),
    })
}

/// The body's arousal threshold of a sleeper (sleep-phase dependent).
pub trait WakeRule {
    fn wakes(&self, heard_as_db: f64, bg_db: f64) -> bool;
}

impl<F: Fn(f64, f64) -> bool> WakeRule for F {
    fn wakes(&self, heard_as_db: f64, bg_db: f64) -> bool {
        self(heard_as_db, bg_db)
    }
}

/// \[NEW\] A default wake rule by sleep depth 0..1: wakes when the sound as a normal ear would hear it
/// reaches 50 + 30 x depth dB and stands 10 dB above the background. \[unverified\]
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DepthWake {
    pub depth: f64,
}

impl WakeRule for DepthWake {
    fn wakes(&self, heard_as: f64, bg: f64) -> bool {
        let d = if self.depth.is_finite() {
            self.depth.clamp(0.0, 1.0)
        } else {
            1.0
        };
        heard_as >= 50.0 + 30.0 * d && heard_as - bg >= 10.0
    }
}

/// `wakes(senses, level_db, bg_db)`: an awake observer always "wakes"; a deaf sleeper never (the rule
/// is not called); a hearing sleeper without a rule is a configuration error.
pub fn wakes(s: &Senses, level_db: f64, bg_db: f64, rule: Option<&dyn WakeRule>) -> PResult<bool> {
    if !s.asleep {
        return Ok(true);
    }
    let Some(loss) = s.hearing_loss_db else {
        return Ok(false);
    };
    let r = rule.ok_or(PerceptionError::MissingWake)?;
    Ok(r.wakes(heard_as_db(level_db, bg_db, loss), bg_db))
}
