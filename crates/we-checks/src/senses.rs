//! Physical perception (p6 3.13 first half): sound level, visual angle, the attention modifier of a
//! signal, passive attention; plus \[NEW\] p6 8.13 light sources (indoor share, lamps by inverse square).

use crate::actor::{capacities, Actor};
use crate::error::{finite, non_negative, CheckError};
use crate::judge::Judge;
use crate::resolve::{light_modifier, CheckCtx, Env};
use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::scale::SkillId;

/// Below this illuminance nothing is seen at all.
pub const MIN_LUX: f64 = 0.0005;
/// Attention modifier of hearing alone when no signal is described.
pub const HEARING_ONLY_MOD: f64 = -15.0;
/// Speech and cognition below which words do not pass.
pub const MIN_SPEECH: f64 = 0.3;
pub const MIN_COGNITION: f64 = 0.3;
/// Default illuminance of a signal when neither it nor the environment says.
pub const DEFAULT_LUX: f64 = 500.0;
/// Default ambient noise, dB.
pub const DEFAULT_AMBIENT_DB: f64 = 30.0;
/// One arcminute in radians.
pub const ARCMIN: f64 = math::PI / (180.0 * 60.0);

/// Sound level of a free-field point source: L(1 m) - 20 log10(max(d, .01)) (-6.02 dB per doubling).
pub fn sound_level_db(level_at_1m: f64, distance_m: f64) -> f64 {
    level_at_1m - 20.0 * math::log10(distance_m.max(0.01))
}

/// Visual angle of an object, arcmin.
pub fn visual_angle_arcmin(size_m: f64, distance_m: f64) -> f64 {
    2.0 * math::atan(size_m / (2.0 * distance_m.max(1e-6))) / ARCMIN
}

/// What an observer could perceive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    /// Required, >= 0.
    pub distance_m: f64,
    /// 0 = nothing to see.
    #[serde(default)]
    pub size_m: f64,
    /// Else the environment's lux, else 500.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lux: Option<f64>,
    /// Sound level at 1 m.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_db: Option<f64>,
    #[serde(default = "default_ambient")]
    pub ambient_db: f64,
    #[serde(default)]
    pub occluded: bool,
}

fn default_ambient() -> f64 {
    DEFAULT_AMBIENT_DB
}

impl Signal {
    /// A visible object of a size at a distance.
    pub fn seen(distance_m: f64, size_m: f64) -> Signal {
        Signal { distance_m, size_m, lux: None, source_db: None, ambient_db: DEFAULT_AMBIENT_DB, occluded: false }
    }
    /// A sound source at a distance.
    pub fn heard(distance_m: f64, source_db: f64) -> Signal {
        Signal { distance_m, size_m: 0.0, lux: None, source_db: Some(source_db), ambient_db: DEFAULT_AMBIENT_DB, occluded: false }
    }
    pub fn validate(&self) -> Result<(), CheckError> {
        non_negative(self.distance_m, "signal.distance_m")?;
        non_negative(self.size_m, "signal.size_m")?;
        if let Some(l) = self.lux {
            finite(l, "signal.lux")?;
        }
        if let Some(d) = self.source_db {
            finite(d, "signal.source_db")?;
        }
        finite(self.ambient_db, "signal.ambient_db")?;
        Ok(())
    }
}

/// Can the observer perceive it at all, and the attention modifier if so.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Detect {
    pub detectable: bool,
    pub modifier: f64,
}

impl Detect {
    const NO: Detect = Detect { detectable: false, modifier: 0.0 };
}

/// Attention modifier of a signal (p6 3.13): the better of sight
/// (`clamp(10 log2(angle/(5 min_angle)), -30, 20) + light_modifier(lux)` if the angle is resolvable, light
/// above MIN_LUX and nothing in the way) and hearing (`clamp(snr, -30, 20)` if snr >= -6 dB over
/// max(ambient, hearing threshold)). Rounded to 2 decimals.
pub fn attention_modifier(observer: &Actor, signal: &Signal, env: Option<&Env>) -> Result<Detect, CheckError> {
    signal.validate()?;
    let caps = capacities(observer);
    let d = signal.distance_m;
    let lux = signal.lux.or(env.and_then(|e| e.lux)).unwrap_or(DEFAULT_LUX);
    let mut best: Option<f64> = None;
    let mut offer = |v: f64| best = Some(best.map_or(v, |b: f64| b.max(v)));
    if !signal.occluded && caps.vision > 0.0 && signal.size_m > 0.0 && lux > MIN_LUX {
        let min_angle = 1.0 / caps.vision;
        let angle = visual_angle_arcmin(signal.size_m, d);
        if angle >= min_angle {
            offer(math::clamp(10.0 * math::log2(angle / (5.0 * min_angle)), -30.0, 20.0) + light_modifier(lux));
        }
    }
    if let Some(src_db) = signal.source_db {
        if caps.hearing > 0.0 {
            let floor = signal.ambient_db.max(observer.body.hearing_db);
            let snr = sound_level_db(src_db, d) - floor;
            if snr >= -6.0 {
                offer(math::clamp(snr, -30.0, 20.0));
            }
        }
    }
    Ok(match best {
        Some(m) => Detect { detectable: true, modifier: math::round_to(m, 2) },
        None => Detect::NO,
    })
}

/// Which sense can work at all and how well (`_attention_info` of p6 3.13).
pub fn attention_info(observer: &Actor, signal: Option<&Signal>, env: Option<&Env>) -> Result<Detect, CheckError> {
    let caps = capacities(observer);
    if caps.vision <= 0.0 && caps.hearing <= 0.0 {
        return Ok(Detect::NO);
    }
    if let Some(s) = signal {
        return attention_modifier(observer, s, env);
    }
    let Some(lux) = env.and_then(|e| e.lux) else {
        return Ok(Detect { detectable: true, modifier: 0.0 });
    };
    finite(lux, "env.lux")?;
    let mut opts = Vec::new();
    if caps.vision > 0.0 && lux > MIN_LUX {
        opts.push(light_modifier(lux));
    }
    if caps.hearing > 0.0 {
        opts.push(HEARING_ONLY_MOD);
    }
    Ok(match opts.into_iter().reduce(f64::max) {
        Some(m) => Detect { detectable: true, modifier: math::round_to(m, 2) },
        None => Detect::NO,
    })
}

/// Passive attention: what the observer notices without trying ("a median roll of 50").
/// Fixes p6 7.3: `detectable` is the true detectability, `possible` says whether the observer can attend.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passive {
    pub possible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<i32>,
    pub detectable: bool,
}

impl Judge {
    /// `score = target + 10 clamp(adv - dis, -2, 2) - 50` of an attention plan with the signal's modifier.
    /// Adult attention 60 -> 11.
    pub fn passive_attention(&self, observer: &Actor, signal: Option<&Signal>, env: Option<&Env>) -> Result<Passive, CheckError> {
        let info = attention_info(observer, signal, env)?;
        // `possible` is about the observer (an attention plan with no signal modifier), `detectable` about
        // the signal; an undetectable signal has no score even for a healthy observer (p6 7.3).
        let modifier = if info.detectable { info.modifier } else { 0.0 };
        let ctx = CheckCtx { env: env.cloned(), modifier, ..CheckCtx::default() };
        let plan = self.compute_target(observer, SkillId::ATTENTION, &ctx)?;
        if !plan.possible || !info.detectable {
            return Ok(Passive { possible: plan.possible, score: None, detectable: info.detectable });
        }
        Ok(Passive { possible: true, score: Some(i32::from(plan.target) + 10 * plan.net() - 50), detectable: true })
    }
}

// ---------------------------------------------------------------------------------- light sources

/// \[NEW\] p6 8.13: a light source (torch, lamp, fire) with its illuminance at 1 m.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightSource {
    pub lux_at_1m: f64,
    pub distance_m: f64,
}

/// \[NEW\] Typical sources, lux at 1 m. // [unverified]
pub const CANDLE_LUX_AT_1M: f64 = 1.0;
pub const OIL_LAMP_LUX_AT_1M: f64 = 10.0;
pub const TORCH_LUX_AT_1M: f64 = 100.0;
pub const CAMPFIRE_LUX_AT_1M: f64 = 300.0;
/// \[NEW\] Share of outdoor light inside a room with a window, an enclosed room, under forest canopy.
pub const WINDOW_ROOM_SHARE: f64 = 0.02; // [unverified] daylight factor ~2 %
pub const ENCLOSED_SHARE: f64 = 0.0;
pub const CANOPY_SHARE: f64 = 0.1; // [unverified]

/// \[NEW\] Inverse-square illuminance of a point source (distance floored at .1 m).
pub fn point_source_lux(lux_at_1m: f64, distance_m: f64) -> f64 {
    let d = distance_m.max(0.1);
    lux_at_1m / (d * d)
}

/// \[NEW\] p6 8.13 unified light at a spot: outdoor light times the indoor/shade share plus every source.
pub fn env_light(outdoor_lux: f64, indoor_share: f64, sources: &[LightSource]) -> Result<f64, CheckError> {
    let base = non_negative(outdoor_lux, "outdoor_lux")? * math::clamp(finite(indoor_share, "indoor_share")?, 0.0, 1.0);
    let mut total = base;
    for s in sources {
        total += point_source_lux(non_negative(s.lux_at_1m, "lux_at_1m")?, non_negative(s.distance_m, "distance_m")?);
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{add_condition, tests::*, Condition};

    #[test]
    fn physics() {
        // p6 6.16
        assert!((sound_level_db(60.0, 2.0) - sound_level_db(60.0, 4.0) - 6.0206).abs() < 1e-4);
        assert!((sound_level_db(60.0, 10.0) - 40.0).abs() < 1e-12);
        let size = 300.0 * math::to_rad(1.0 / 60.0);
        assert!((size - 0.0873).abs() < 1e-4);
        assert!((visual_angle_arcmin(size, 300.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn passive_score() {
        let j = Judge::standard();
        let a = adult(1).with_skill(SkillId::ATTENTION, 60).unwrap();
        let p = j.passive_attention(&a, None, None).unwrap();
        assert_eq!(p.score, Some(11));
    }

    #[test]
    fn blind_hears_deaf_blind_nothing() {
        // p6 6.24
        let blind = add_condition(&adult(1), Condition::Blinded, None, 1).unwrap();
        assert!(attention_modifier(&blind, &Signal::heard(3.0, 60.0), None).unwrap().detectable);
        assert!(!attention_modifier(&blind, &Signal::heard(3.0, 20.0), None).unwrap().detectable);
        let mut deaf_blind = blind.clone();
        deaf_blind.body.hearing_db = 100.0;
        let j = Judge::standard();
        let p = j.passive_attention(&deaf_blind, Some(&Signal::heard(1.0, 90.0)), None).unwrap();
        assert!(!p.possible && !p.detectable);
    }

    #[test]
    fn dead_observer_reports_true_detectability() {
        // fix p6 7.3
        let mut a = adult(1);
        a.blood_lost_l = crate::body_ref::blood_volume_l(&a.body) * 0.5;
        let j = Judge::standard();
        let p = j.passive_attention(&a, Some(&Signal::seen(5.0, 1.7)), None).unwrap();
        assert!(!p.possible && p.detectable && p.score.is_none());
    }

    #[test]
    fn healthy_observer_undetectable_signal_is_possible() {
        // possible (observer) and detectable (signal) are reported separately
        let j = Judge::standard();
        let a = adult(1).with_skill(SkillId::ATTENTION, 50).unwrap();
        let p = j.passive_attention(&a, Some(&Signal::seen(5000.0, 0.01)), None).unwrap();
        assert_eq!(p, Passive { possible: true, score: None, detectable: false });
    }

    #[test]
    fn signals_validated() {
        let s = Signal { distance_m: f64::NAN, ..Signal::seen(1.0, 1.0) };
        assert!(attention_modifier(&adult(1), &s, None).is_err());
        assert!(attention_modifier(&adult(1), &Signal::seen(-1.0, 1.0), None).is_err());
    }

    #[test]
    fn light_sources() {
        assert_eq!(point_source_lux(100.0, 2.0), 25.0);
        let l = env_light(10_000.0, WINDOW_ROOM_SHARE, &[LightSource { lux_at_1m: TORCH_LUX_AT_1M, distance_m: 1.0 }]).unwrap();
        assert!((l - 300.0).abs() < 1e-9);
        assert!(env_light(-1.0, 1.0, &[]).is_err());
    }
}
