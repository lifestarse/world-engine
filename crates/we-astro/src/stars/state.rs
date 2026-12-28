//! The time-skip state of the stars model (p1 3.8) with the double-double cosmic clock of p1 8.9:
//! `advance` adds time exactly, and the event queries use the clock rounded only at the leaf, so
//! consecutive steps partition time exactly whatever their size.

use super::config::{Observer, StarsConfig};
use super::cosmology::t_now;
use super::eras::Era;
use super::events::{EventKind, EventQuery, TransientEvent};
use super::galaxy::Galaxy;
use super::radiation::{PlanetShield, Severity};
use crate::error::{non_negative, AstroError, AstroResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_core::time::CosmicTime;

/// Saved-state version. 3: the planet shield carries the specific heat of its air and has no defaults.
pub const STATE_VERSION: u32 = 3;
/// Severe records kept in the state (the full record goes to the world event log).
pub const HISTORY_MAX: usize = 200;

/// One severe event remembered by the state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SevereRecord {
    pub id: String,
    pub kind: EventKind,
    pub t_yr: f64,
    pub distance_pc: f64,
    pub severity: Severity,
}

/// JSON-safe state of the stars model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarsState {
    pub version: u32,
    pub seed: WorldSeed,
    /// Cosmic time since the Big Bang, double-double, Julian years.
    pub t: CosmicTime,
    pub config: StarsConfig,
    pub observer: Observer,
    pub planet: PlanetShield,
    pub severe_history: Vec<SevereRecord>,
}

/// What one `advance` did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdvanceReport {
    pub t0_yr: f64,
    pub t1_yr: f64,
    pub era_before: Era,
    pub era_after: Era,
    /// The f64 view of the clock moved.
    pub time_advanced: bool,
    /// Sub-ulp part of the clock not yet visible in `t1_yr` (the double-double low word).
    pub residual_yr: f64,
    pub events: Vec<TransientEvent>,
    pub severe_events: Vec<TransientEvent>,
    pub complete: bool,
    pub listed_complete: bool,
    pub severe_complete: bool,
    pub listed_radius_pc: f64,
    pub severe_radius_pc: BTreeMap<EventKind, f64>,
    pub not_sampled_expected: BTreeMap<EventKind, f64>,
    pub severe_not_sampled_expected: BTreeMap<EventKind, f64>,
}

impl StarsState {
    /// New state at `t_yr` (default T_NOW).
    pub fn new(seed: WorldSeed, t_yr: Option<f64>, config: StarsConfig, observer: Observer, planet: PlanetShield) -> AstroResult<StarsState> {
        config.validated()?;
        observer.xyz()?;
        planet.validate()?;
        let t = match t_yr {
            None => t_now(),
            Some(t) => crate::error::positive("t_yr", t)?,
        };
        Ok(StarsState {
            version: STATE_VERSION,
            seed,
            t: CosmicTime::from_years(t),
            config,
            observer,
            planet,
            severe_history: Vec::new(),
        })
    }

    /// The f64 view of the clock.
    pub fn t_yr(&self) -> f64 {
        self.t.years()
    }

    /// Skip `dt_yr` >= 0. Ordinary events are listed out to `max_distance_pc`; events dangerous
    /// to the planet are searched to their danger radius. The input is not changed. `galaxy`
    /// must be built from `self.config`.
    pub fn advance(&self, galaxy: &Galaxy, dt_yr: f64, max_distance_pc: f64, limit: usize) -> AstroResult<(StarsState, AdvanceReport)> {
        let dt = non_negative("dt_yr", dt_yr)?;
        if galaxy.config() != &self.config {
            return Err(AstroError::BadParam("galaxy built from another config"));
        }
        let t0 = self.t.years();
        let next = self.t.add_years(dt);
        let t1 = next.years();
        if !t1.is_finite() {
            return Err(AstroError::TimeNotFinite);
        }
        let root = Stream::root(self.seed);
        let q = EventQuery {
            max_distance_pc: Some(max_distance_pc),
            kinds: None,
            limit,
            observer: self.observer.clone(),
            planet: self.planet.clone(),
        };
        let listed = galaxy.events_between(root, t0, t1, &q)?;
        let danger = galaxy.severe_events_between(root, t0, t1, &self.observer, &self.planet)?;
        let mut merged: BTreeMap<String, TransientEvent> = BTreeMap::new();
        for e in listed.events.iter().chain(danger.events.iter()) {
            merged.insert(e.id.0.clone(), e.clone());
        }
        let mut events: Vec<TransientEvent> = merged.into_values().collect();
        events.sort_by(|a, b| a.t_yr.total_cmp(&b.t_yr).then_with(|| a.id.cmp(&b.id)));
        let severe: Vec<TransientEvent> = events.iter().filter(|e| e.radiation.severity.is_severe()).cloned().collect();
        let mut out = self.clone();
        out.t = next;
        out.severe_history.extend(severe.iter().map(|e| SevereRecord {
            id: e.id.0.clone(),
            kind: e.kind,
            t_yr: e.t_yr,
            distance_pc: e.distance_pc,
            severity: e.radiation.severity,
        }));
        if out.severe_history.len() > HISTORY_MAX {
            let cut = out.severe_history.len() - HISTORY_MAX;
            out.severe_history.drain(..cut);
        }
        let report = AdvanceReport {
            t0_yr: t0,
            t1_yr: t1,
            era_before: galaxy.era_at(t0)?.era,
            era_after: galaxy.era_at(t1)?.era,
            time_advanced: t1 > t0,
            residual_yr: next.lo,
            events,
            severe_events: severe,
            complete: listed.complete && danger.complete,
            listed_complete: listed.complete,
            severe_complete: danger.complete,
            listed_radius_pc: max_distance_pc,
            severe_radius_pc: danger.radius_pc,
            not_sampled_expected: listed.not_sampled_expected,
            severe_not_sampled_expected: danger.not_sampled_expected,
        };
        Ok((out, report))
    }

    /// Canonical JSON text of the state (NaN/Inf refused by the encoder).
    pub fn to_json(&self) -> AstroResult<String> {
        serde_json::to_string(self).map_err(|e| AstroError::Schema(e.to_string()))
    }

    /// Parse and validate a saved state (version must be [`STATE_VERSION`]; config re-validated).
    pub fn from_json(text: &str) -> AstroResult<StarsState> {
        let s: StarsState = serde_json::from_str(text).map_err(|e| AstroError::Schema(e.to_string()))?;
        if s.version != STATE_VERSION {
            return Err(AstroError::UnsupportedVersion(s.version));
        }
        if !(s.t.hi > 0.0 && s.t.hi.is_finite() && s.t.lo.is_finite()) {
            return Err(AstroError::TimeNotFinite);
        }
        s.config.validated()?;
        s.observer.xyz()?;
        s.planet.validate()?;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_invariance_and_tiny_steps() {
        let g = Galaxy::new(StarsConfig::default()).unwrap();
        let s = StarsState::new(WorldSeed(3), Some(1e10), StarsConfig::default(), Observer::default(), PlanetShield::earth()).unwrap();
        let (a, ra) = s.advance(&g, 2e9, 300.0, 2000).unwrap();
        let (b1, _) = s.advance(&g, 1e9, 300.0, 2000).unwrap();
        let (b, _) = b1.advance(&g, 1e9, 300.0, 2000).unwrap();
        assert_eq!(a.t_yr(), b.t_yr());
        assert_eq!(a.severe_history, b.severe_history);
        assert!(ra.time_advanced);
        // Tiny steps accumulate exactly in the double-double clock.
        let mut c = s.clone();
        for _ in 0..1000 {
            c = c.advance(&g, 1e-4, 1.0, 10).unwrap().0;
        }
        assert!((c.t.minus(s.t) - 0.1).abs() < 1e-9);
        // Save / load round trip; bad versions rejected.
        let text = a.to_json().unwrap();
        assert_eq!(StarsState::from_json(&text).unwrap(), a);
        let bad = text.replacen("\"version\":3", "\"version\":1", 1);
        assert!(matches!(StarsState::from_json(&bad), Err(AstroError::UnsupportedVersion(1))));
        assert!(s.advance(&g, -1.0, 300.0, 10).is_err());
    }
}
