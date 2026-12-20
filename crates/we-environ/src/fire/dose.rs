//! Running exposure of a body to fire (s09 3.17 burns, smoke FED): the radiant thermal dose in TDU
//! (q^(4/3) t), time-to-pain as a consumed fraction (sum dt / t_pain(q)), the CO fractional effective dose
//! (ISO 13571, Purser) and the burn degree reached. [NEW]: the reference only has the pure formulas;
//! this keeps them per body so an upper layer can step a scene.

use crate::fire::radiant::{aba_severity, burn_degree, burn_dose, pain_seconds};
use crate::fire::smoke::fed_rate_per_min;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// FED at which an exposed adult is incapacitated (ISO 13571: FED 1 for the average person).
pub const FED_INCAPACITATED: f64 = 1.0;
/// FED from which sensitive people (children, elderly) are incapacitated (ISO 13571 uses 0.3).
pub const FED_SENSITIVE: f64 = 0.3;

/// What one exposure step crossed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoseEvent {
    /// Pain reached (the consumed pain fraction crossed 1).
    Pain,
    /// A higher burn degree reached (1, 2 or 3).
    Burn(u8),
    /// FED crossed the sensitive threshold.
    FedSensitive,
    /// FED crossed 1: incapacitated.
    Incapacitated,
}

/// One body's accumulated exposure.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct BurnExposure {
    /// Thermal dose, TDU (never decays: a burn is an injury).
    pub dose_tdu: f64,
    /// Consumed fraction of the time to pain at the current exposure; reset when the flux falls below the
    /// pain threshold \[NEW\] (the skin cools and the pain count starts again).
    pub pain_frac: f64,
    /// CO FED (does not decay within a scene \[NEW\]; COHb half-life is hours).
    pub fed: f64,
    /// Seconds exposed so far.
    pub seconds: f64,
    /// Highest burn degree reached.
    pub degree: Option<u8>,
    pub in_pain: bool,
}

impl BurnExposure {
    /// Advance by 'seconds' at a radiant flux (kW/m2) and a CO level (ppm). Bad inputs count as zero.
    pub fn step(&mut self, flux_kw_m2: f64, co_ppm: f64, seconds: f64) -> Vec<DoseEvent> {
        let dt = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        let q = if flux_kw_m2.is_finite() { flux_kw_m2.max(0.0) } else { 0.0 };
        let ppm = if co_ppm.is_finite() { co_ppm.max(0.0) } else { 0.0 };
        let mut ev = Vec::new();
        self.seconds += dt;
        self.dose_tdu += burn_dose(q, dt);
        match pain_seconds(q) {
            Some(tp) if tp > 0.0 => {
                self.pain_frac += dt / tp;
                if self.pain_frac >= 1.0 && !self.in_pain {
                    self.in_pain = true;
                    ev.push(DoseEvent::Pain);
                }
            }
            _ => {
                self.pain_frac = 0.0;
                self.in_pain = false;
            }
        }
        let d = burn_degree(self.dose_tdu);
        if d > self.degree {
            self.degree = d;
            if let Some(x) = d {
                ev.push(DoseEvent::Burn(x));
            }
        }
        let before = self.fed;
        self.fed += fed_rate_per_min(ppm) * dt / 60.0;
        if before < FED_SENSITIVE && self.fed >= FED_SENSITIVE {
            ev.push(DoseEvent::FedSensitive);
        }
        if before < FED_INCAPACITATED && self.fed >= FED_INCAPACITATED {
            ev.push(DoseEvent::Incapacitated);
        }
        ev
    }
    /// ABA severity 1..4 of the burn on the given burnt share of the body surface, % (0 = no burn).
    pub fn severity(&self, area_pct: f64) -> u8 {
        self.degree.map_or(0, |d| aba_severity(d, area_pct))
    }
    pub fn incapacitated(&self) -> bool {
        self.fed >= FED_INCAPACITATED
    }
}

/// Exposures of many bodies, keyed in order (BTreeMap: deterministic iteration).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoseBook<K: Ord> {
    pub bodies: BTreeMap<K, BurnExposure>,
}

impl<K: Ord> Default for DoseBook<K> {
    fn default() -> Self {
        DoseBook { bodies: BTreeMap::new() }
    }
}

impl<K: Ord + Clone> DoseBook<K> {
    pub fn new() -> Self {
        Self::default()
    }
    /// Step one body; events tagged by the key.
    pub fn step(&mut self, who: &K, flux_kw_m2: f64, co_ppm: f64, seconds: f64) -> Vec<DoseEvent> {
        self.bodies.entry(who.clone()).or_default().step(flux_kw_m2, co_ppm, seconds)
    }
    pub fn get(&self, who: &K) -> Option<&BurnExposure> {
        self.bodies.get(who)
    }
    /// Forget a body (left the scene, healed).
    pub fn remove(&mut self, who: &K) -> Option<BurnExposure> {
        self.bodies.remove(who)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dose_accumulates_like_the_pure_formula() {
        let mut e = BurnExposure::default();
        let mut ev = Vec::new();
        for _ in 0..20 {
            ev.extend(e.step(10.0, 0.0, 1.0));
        }
        assert!((e.dose_tdu - burn_dose(10.0, 20.0)).abs() < 1e-9);
        assert_eq!(e.degree, burn_degree(burn_dose(10.0, 20.0)));
        assert!(ev.contains(&DoseEvent::Pain));
        assert!(ev.iter().filter(|x| matches!(x, DoseEvent::Burn(_))).count() >= 1);
        // the degree never goes down; pain resets below threshold
        let d = e.degree;
        e.step(0.0, 0.0, 600.0);
        assert_eq!(e.degree, d);
        assert!(!e.in_pain && e.pain_frac == 0.0);
    }

    #[test]
    fn fed_and_book() {
        let mut b: DoseBook<u32> = DoseBook::new();
        // 3500 ppm: 0.1 FED/min -> sensitive after 3 min, incapacitated after 10 (11 steps: float sums)
        let mut ev = Vec::new();
        for _ in 0..11 {
            ev.extend(b.step(&7, 0.0, 3500.0, 60.0));
        }
        assert!(ev.contains(&DoseEvent::FedSensitive) && ev.contains(&DoseEvent::Incapacitated));
        assert!(b.get(&7).unwrap().incapacitated());
        assert!(b.step(&8, f64::NAN, -1.0, 60.0).is_empty());
        assert_eq!(b.bodies.keys().copied().collect::<Vec<_>>(), vec![7, 8]);
        assert_eq!(b.get(&8).unwrap().severity(10.0), 0);
    }
}
