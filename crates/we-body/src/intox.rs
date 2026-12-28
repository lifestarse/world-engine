//! Alcohol (s06 3.19, intox.py) as an incremental state (fixes 7.13): gut pools absorbed first-order,
//! Widmark distribution, zero-order elimination. The level between drinks is an exact closed form
//! (floor at zero found by bisection), so any step length gives the same blood alcohol.

use crate::types::{by_sex, Sex};
use serde::{Deserialize, Serialize};
use we_core::math;

/// Widmark r by sex (Widmark 1932): M 0.68, F 0.55, unknown 0.615.
pub fn widmark_r(sex: Option<Sex>) -> f64 {
    by_sex(sex, 0.55, 0.68, 0.615)
}
/// Elimination, g/L/h (Jones 2010, Forensic Sci Int 200:1).
pub const BETA: f64 = 0.15;
/// Absorption rate /min and bioavailability, fasted and fed (Jones & Jonsson 1994). // [unverified]
/// Gut kcal above which the stomach counts as having food for ethanol absorption (fed course). [unverified]
pub const FED_GUT_KCAL_MIN: f64 = 20.0;
pub const KA_FASTED: f64 = 0.07;
pub const KA_FED: f64 = 0.025;
pub const F_FASTED: f64 = 1.0;
pub const F_FED: f64 = 0.8;
/// Dubowski 1985 (J Stud Alcohol Suppl 10:98), g/L.
pub const VOMIT_BAC: f64 = 1.8;
pub const STUPOR_BAC: f64 = 2.5;
pub const UNCONSCIOUS_BAC: f64 = 3.5;
pub const LETHAL_BAC: f64 = 4.5;
/// Hangover (Verster 2008; Penning et al. 2010). // [unverified]
pub const HANGOVER_MIN_BAC: f64 = 1.1;
pub const HANGOVER_H: f64 = 24.0;
/// Diuresis, ml urine per g ethanol (Eggleton 1942; Hobson & Maughan 2010).
pub const DIURESIS_ML_PER_G: f64 = 10.0;

/// One gut pool.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GutPool {
    /// Grams still in the gut (already times F).
    pub g: f64,
    /// Absorption rate, 1/min.
    pub ka: f64,
}

/// Incremental alcohol state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Intox {
    pub gut: Vec<GutPool>,
    /// Blood alcohol, g/L (named bac_g_l, 7.12).
    pub bac_g_l: f64,
    /// Peak of the current episode.
    pub peak: f64,
    /// Body-clock minute the level returned to 0 after the last peak.
    pub zero_at_min: Option<f64>,
    /// Body-clock minute the episode began.
    pub episode_start_min: Option<f64>,
    /// Highest potential peak already rolled for lethality this episode.
    pub rolled_potential: f64,
    /// Number of lethal rolls this episode (key part).
    pub rolls: u32,
    /// Grams of ethanol drunk, not yet counted for diuresis.
    pub pending_diuresis_g: f64,
    /// Vomit told this episode.
    pub vomit_told: bool,
}

/// Capability effects of a blood alcohol (continuous slopes: owner).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacMods {
    pub reaction_time: f64,
    pub fine_motor: f64,
    pub balance: f64,
    pub cognition: f64,
    pub analgesia: f64,
    pub heat_loss: f64,
    pub vomit: bool,
    pub stupor: bool,
    pub unconscious: bool,
}

/// bac_mods(b).
pub fn bac_mods(b: f64) -> BacMods {
    BacMods {
        reaction_time: 1.0 + 0.15 * b,
        fine_motor: (1.0 - 0.15 * b).max(0.2),
        balance: (1.0 - 0.25 * (b - 0.5).max(0.0)).max(0.0),
        cognition: (1.0 - 0.12 * b).max(0.2),
        analgesia: (0.2 * b).min(0.5),
        heat_loss: 1.0 + 0.1 * b.min(3.0), // [unverified]
        vomit: b >= VOMIT_BAC,
        stupor: b >= STUPOR_BAC,
        unconscious: b >= UNCONSCIOUS_BAC,
    }
}

impl Intox {
    fn absorbed(&self, tau_min: f64) -> f64 {
        self.gut.iter().map(|p| p.g * (1.0 - math::exp(-p.ka * tau_min))).sum()
    }
    fn inflow_rate(&self) -> f64 {
        self.gut.iter().map(|p| p.g * p.ka).sum()
    }
    /// Gut grams left.
    pub fn gut_g(&self) -> f64 {
        self.gut.iter().map(|p| p.g).sum()
    }
    /// Potential peak: level plus everything still in the gut.
    pub fn potential(&self, r: f64, kg: f64) -> f64 {
        self.bac_g_l + self.gut_g() / (r * kg)
    }

    /// drink(g, fed) at body minute now.
    pub fn drink(&mut self, g: f64, fed: bool, now_min: f64) {
        if g <= 0.0 {
            return;
        }
        if self.bac_g_l <= 0.0 && self.gut_g() <= 1e-9 {
            self.episode_start_min = Some(now_min);
            self.peak = 0.0;
            self.rolled_potential = 0.0;
            self.rolls = 0;
            self.vomit_told = false;
            self.zero_at_min = None;
        }
        let (ka, f) = if fed { (KA_FED, F_FED) } else { (KA_FASTED, F_FASTED) };
        self.gut.push(GutPool { g: g * f, ka });
        self.pending_diuresis_g += g;
    }

    /// Advance by dt minutes ending at body minute now_min. r Widmark, kg mass.
    pub fn step(&mut self, dt_min: f64, now_min: f64, r: f64, kg: f64) {
        if dt_min <= 0.0 {
            return;
        }
        let rk = r * kg;
        let beta = BETA / 60.0;
        let l0 = self.bac_g_l;
        let level = |s: &Intox, tau: f64| l0 + s.absorbed(tau) / rk - beta * tau;
        let start = now_min - dt_min;
        if l0 <= 0.0 && self.inflow_rate() / rk <= beta {
            // stays at zero: the gut empties as fast as it is eliminated
            for p in &mut self.gut {
                p.g *= math::exp(-p.ka * dt_min);
            }
            self.bac_g_l = 0.0;
        } else {
            // peak: the level is concave; the maximum is where inflow equals elimination
            let deriv = |tau: f64| self.gut.iter().map(|p| p.g * p.ka * math::exp(-p.ka * tau)).sum::<f64>() / rk - beta;
            let t_peak = if deriv(0.0) <= 0.0 {
                0.0
            } else if deriv(dt_min) >= 0.0 {
                dt_min
            } else {
                crate::util::bisect_root(|t| -deriv(t), 0.0, dt_min, 60)
            };
            self.peak = self.peak.max(level(self, t_peak));
            let end = level(self, dt_min);
            if end < 0.0 {
                // first zero after the peak
                let tz = crate::util::bisect_root(|t| -level(self, t), t_peak, dt_min, 60);
                self.zero_at_min = Some(start + tz);
                self.bac_g_l = 0.0;
            } else {
                self.bac_g_l = end;
            }
            for p in &mut self.gut {
                p.g *= math::exp(-p.ka * dt_min);
            }
        }
        self.gut.retain(|p| p.g > 1e-9);
    }

    /// hangover = min(1, peak/2) (1 - hours since zero / 24) when sober after a peak >= 1.1.
    pub fn hangover(&self, now_min: f64) -> f64 {
        match self.zero_at_min {
            Some(z) if self.bac_g_l <= 0.0 && self.peak >= HANGOVER_MIN_BAC => {
                let h = (now_min - z) / 60.0;
                ((self.peak / 2.0).min(1.0) * (1.0 - h / HANGOVER_H)).max(0.0)
            }
            _ => 0.0,
        }
    }

    /// Diuresis owed since the last call, ml.
    pub fn take_diuresis_ml(&mut self) -> f64 {
        let g = self.pending_diuresis_g;
        self.pending_diuresis_g = 0.0;
        DIURESIS_ML_PER_G * g
    }

    /// If a lethal roll is due (the potential peak reached 3.5 and rose since the last roll), returns
    /// (dose_mg for LD50 = 1 mg/kg, episode start, roll index) and marks it rolled.
    pub fn lethal_roll_due(&mut self, r: f64, kg: f64) -> Option<(f64, f64, u32)> {
        let pot = self.potential(r, kg);
        if pot >= UNCONSCIOUS_BAC && pot > self.rolled_potential + 1e-12 {
            self.rolled_potential = pot;
            let n = self.rolls;
            self.rolls += 1;
            Some((pot / LETHAL_BAC * kg, self.episode_start_min.unwrap_or(0.0), n))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods() {
        assert_eq!(bac_mods(0.5).balance, 1.0);
        assert_eq!(bac_mods(4.5).balance, 0.0);
        assert!(bac_mods(2.0).vomit);
        assert!(!bac_mods(1.0).unconscious);
    }

    #[test]
    fn step_invariant() {
        let run = |n: usize| {
            let mut s = Intox::default();
            s.drink(60.0, false, 0.0);
            let mut t = 0.0;
            for _ in 0..n {
                let dt = 600.0 / n as f64;
                t += dt;
                s.step(dt, t, 0.68, 70.0);
            }
            (s.bac_g_l, s.peak)
        };
        let (a, pa) = run(1);
        let (b, pb) = run(600);
        assert!((a - b).abs() < 1e-9, "{a} {b}");
        assert!((pa - pb).abs() < 1e-6, "{pa} {pb}");
        assert!(pa > 0.8 && pa < 1.3);
    }

    #[test]
    fn hangover_and_zero() {
        let mut s = Intox::default();
        s.drink(150.0, false, 0.0);
        s.step(24.0 * 60.0, 24.0 * 60.0, 0.68, 70.0);
        assert_eq!(s.bac_g_l, 0.0);
        assert!(s.zero_at_min.is_some());
        assert!(s.hangover(s.zero_at_min.unwrap() + 60.0) > 0.0);
        assert!(s.take_diuresis_ml() > 1000.0);
        let mut l = Intox::default();
        l.drink(300.0, false, 0.0);
        assert!(l.lethal_roll_due(0.68, 70.0).is_some());
        assert!(l.lethal_roll_due(0.68, 70.0).is_none(), "one roll per episode until the peak rises");
    }
}
