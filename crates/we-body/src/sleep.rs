//! Sleep mechanics (s06 3.21, sleep.py): stages, waking by sound, inertia, deprivation, dozing, quality.

use crate::params::BodyParams;
use serde::{Deserialize, Serialize};
use we_contracts::config::SleepStage;
use we_core::math;

/// Sleep cycle, min (Carskadon & Dement; shape simplified).
pub const CYCLE_MIN: f64 = 90.0;

/// \[NEW\] \[unverified\] Share of the day somebody sleeps, by his age in human years; straight between the rows.
const SLEEP_SHARE: [(f64, f64); 5] = [
    (0.0, 0.65),
    (3.0, 0.5),
    (10.0, 0.4),
    (18.0, 1.0 / 3.0),
    (70.0, 0.3),
];

/// \[NEW\] The sleep a day of `day_min` minutes asks of somebody of this age (human years), minutes. The one answer for
/// the planned night, the day off screen and who falls asleep by himself.
pub fn sleep_need_min(human_age_y: f64, day_min: f64) -> f64 {
    let last = SLEEP_SHARE[SLEEP_SHARE.len() - 1].1;
    let share = SLEEP_SHARE
        .windows(2)
        .find(|w| human_age_y < w[1].0)
        .map_or(last, |w| {
            let k = ((human_age_y - w[0].0) / (w[1].0 - w[0].0)).max(0.0);
            w[0].1 + (w[1].1 - w[0].1) * k
        });
    share * day_min
}

/// sleep_stage(asleep_min).
pub fn sleep_stage(asleep_min: f64) -> SleepStage {
    let m = asleep_min.max(0.0);
    let cycle = (m / CYCLE_MIN).floor() as usize;
    let pos = m % CYCLE_MIN;
    let rem_start = 80.0 - 10.0 * cycle.min(3) as f64;
    let n3_end = [70.0, 55.0, 40.0]
        .get(cycle)
        .copied()
        .unwrap_or(0.0_f64)
        .min(rem_start);
    if pos < 5.0 {
        SleepStage::N1
    } else if pos >= rem_start {
        SleepStage::Rem
    } else if (25.0..n3_end).contains(&pos) {
        SleepStage::N3
    } else {
        SleepStage::N2
    }
}

/// Wake threshold, dB.
pub fn wake_threshold_db(
    stage: SleepStage,
    age: f64,
    sleep_level: u8,
    bac: f64,
    meaningful: bool,
    p: &BodyParams,
) -> f64 {
    let w = &p.cfg.wake_adj;
    let mut th = p.cfg.wake_db.get(&stage).copied().unwrap_or(55.0);
    if age < w.child_age {
        th += w.child_db;
    }
    th += w.debt_db * f64::from(sleep_level);
    th += w.bac_db * bac;
    if meaningful {
        th += w.meaningful_db;
    }
    th
}

/// wake_chance = 1/(1 + exp(-(db - threshold)/5)); 0 if masked by ambient noise (db < ambient + 10).
pub fn wake_chance(db: f64, threshold: f64, ambient_db: Option<f64>, p: &BodyParams) -> f64 {
    let w = &p.cfg.wake_adj;
    if ambient_db.is_some_and(|a| db < a + w.ambient_mask) {
        return 0.0;
    }
    1.0 / (1.0 + math::exp(-(db - threshold) / w.slope_db))
}

/// Sleep inertia, min: stage table x (1 + 0.5 sleep_level) (Tassi & Muzet 2000; Hilditch & McHill 2019).
pub fn inertia_min(stage: SleepStage, sleep_level: u8, p: &BodyParams) -> f64 {
    p.cfg.inertia_min.get(&stage).copied().unwrap_or(10.0) * (1.0 + 0.5 * f64::from(sleep_level))
}

/// Woken state (inertia).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Woke {
    pub stage: SleepStage,
    /// Inertia total, min.
    pub total_min: f64,
    /// Inertia left, min.
    pub left_min: f64,
}

/// sleep_mods: (reaction, cognition) multipliers from deprivation and inertia (Dawson & Reid 1997,
/// Nature 388:235; Lim & Dinges 2010).
pub fn sleep_mods(awake_min: f64, woke: Option<&Woke>, p: &BodyParams) -> (f64, f64) {
    let d = &p.cfg.depriv;
    let over = (awake_min / 60.0 - d.from_h).max(0.0);
    let mut reaction = 1.0 / (1.0 + d.reaction_per_h * over);
    let mut cognition = (1.0 - d.cognition_per_h * over).max(d.cognition_floor);
    if let Some(w) = woke {
        if w.total_min > 0.0 && w.left_min > 0.0 {
            let share = (w.left_min / w.total_min).clamp(0.0, 1.0);
            cognition *= 1.0 - d.inertia_cognition * share;
            reaction *= 1.0 - d.inertia_cognition * share;
        }
    }
    (reaction, cognition)
}

/// Posture class of dozing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DozePosture {
    Lying,
    Sitting,
    Standing,
    Moving,
}

/// involuntary_chance = min(1, (sleepy - 800)/400) x posture x max(0, 1 - arousal).
pub fn involuntary_chance(
    sleepy_pm: f64,
    posture: DozePosture,
    arousal: f64,
    p: &BodyParams,
) -> f64 {
    let i = &p.cfg.involuntary;
    let base = ((sleepy_pm - i.from) / i.span).min(1.0);
    if base <= 0.0 {
        return 0.0;
    }
    let w = match posture {
        DozePosture::Lying => i.lying,
        DozePosture::Sitting => i.sitting,
        DozePosture::Standing => i.standing,
        DozePosture::Moving => i.moving,
    };
    base * w * (1.0 - arousal).max(0.0)
}

/// quality = (0.85 bare ground else 1) - 0.25 max(0, 36.5 - core) - 0.6 pain/100 - 0.02 max(0, noise - 45), in [0.1, 1].
pub fn sleep_quality(
    bare_ground: bool,
    core_c: f64,
    pain: f64,
    noise_db: Option<f64>,
    p: &BodyParams,
) -> f64 {
    let q = &p.cfg.sleep_quality;
    let base = if bare_ground { q.ground } else { 1.0 };
    let v = base
        - q.cold_per_c * (36.5 - core_c).max(0.0)
        - q.pain_per_100 * pain / 100.0
        - q.noise_per_db * noise_db.map_or(0.0, |n| (n - q.noise_from_db).max(0.0));
    v.clamp(q.floor, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages() {
        assert_eq!(sleep_stage(2.0), SleepStage::N1);
        assert_eq!(sleep_stage(30.0), SleepStage::N3);
        assert_eq!(sleep_stage(85.0), SleepStage::Rem);
        assert_eq!(sleep_stage(15.0), SleepStage::N2);
        assert_eq!(sleep_stage(4.0 * 90.0 + 50.0), SleepStage::Rem);
    }

    #[test]
    fn waking_and_mods() {
        let p = BodyParams::default();
        let th = wake_threshold_db(SleepStage::N3, 30.0, 0, 0.0, false, &p);
        assert_eq!(th, 75.0);
        assert!((wake_chance(75.0, th, None, &p) - 0.5).abs() < 1e-12);
        assert_eq!(wake_chance(60.0, 40.0, Some(55.0), &p), 0.0);
        assert!(wake_threshold_db(SleepStage::N2, 10.0, 0, 0.0, true, &p) > 55.0);
        let (r, c) = sleep_mods(16.0 * 60.0, None, &p);
        assert_eq!((r, c), (1.0, 1.0));
        let (r, c) = sleep_mods(40.0 * 60.0, None, &p);
        assert!(r < 1.0 && c < 1.0);
        assert_eq!(involuntary_chance(800.0, DozePosture::Lying, 0.0, &p), 0.0);
        assert_eq!(involuntary_chance(1200.0, DozePosture::Lying, 0.0, &p), 1.0);
        assert!((sleep_quality(true, 37.0, 0.0, None, &p) - 0.85).abs() < 1e-12);
        assert_eq!(sleep_quality(true, 30.0, 100.0, Some(100.0), &p), 0.1);
        assert_eq!(inertia_min(SleepStage::N3, 2, &p), 60.0);
    }
}
