//! Glacial baseline and ice ages (p5 3.7).

use super::input::IceSwing;
use super::types::Baseline;
use we_core::math::{sin, TAU};

/// Full-glacial cooling, K.
pub const GLACIAL_MAX_K: f64 = 6.5;
/// Index at or above which the climate is glacial.
pub const GLACIAL_ON: f64 = 0.68;
/// Grid step of ice-age onset detection, years.
pub const ICE_GRID_YEARS: f64 = 1000.0;
/// Longest probe of an ice age, steps of the grid (300 kyr cap, p5 7.10).
pub const ICE_MAX_STEPS: i64 = 300;

/// The ice of the land: it swings with the orbit and the tilt of its planet.
#[derive(Clone, Debug, PartialEq)]
pub struct Glacial {
    pub swings: Vec<IceSwing>,
    pub sensitivity: f64,
}

impl Glacial {
    pub fn new(swings: Vec<IceSwing>, sensitivity: f64) -> Glacial {
        Glacial {
            swings,
            sensitivity,
        }
    }
    /// 0.5 + 0.5 sum w_k sin(2 pi t / P_k + phi_k), in [0, 1], high = cold; 0 (no cycle, no
    /// ice ages) at sensitivity 0 or without swings.
    pub fn index(&self, t: f64) -> f64 {
        if !(self.sensitivity > 0.0) || self.swings.is_empty() {
            return 0.0;
        }
        let s: f64 = self
            .swings
            .iter()
            .map(|k| k.weight * sin(TAU * t / k.period_yr + k.phase))
            .sum();
        0.5 + 0.5 * s
    }
    pub fn baseline(&self, t: f64) -> Baseline {
        let idx = self.index(t);
        let k = ((idx - 0.35) / 0.5).max(0.0);
        let temp = -GLACIAL_MAX_K * k.min(1.0) * self.sensitivity;
        Baseline {
            glacial_index: idx,
            temp_anomaly_k: temp,
            sea_level_m: 20.0 * temp,
            glacial: idx >= GLACIAL_ON,
        }
    }
    /// Ice age starting at grid index i: (coldest anomaly, end time) or None.
    pub fn onset(&self, i: i64) -> Option<(f64, f64)> {
        let t = i as f64 * ICE_GRID_YEARS;
        if !(self.index(t) < GLACIAL_ON && self.index(t + ICE_GRID_YEARS) >= GLACIAL_ON) {
            return None;
        }
        let mut coldest: f64 = 0.0;
        let mut end = t;
        for j in 1..=ICE_MAX_STEPS {
            let p = t + j as f64 * ICE_GRID_YEARS;
            coldest = coldest.min(self.baseline(p).temp_anomaly_k);
            end = p;
            if self.index(p) < GLACIAL_ON {
                break;
            }
        }
        Some((coldest, end))
    }
}
