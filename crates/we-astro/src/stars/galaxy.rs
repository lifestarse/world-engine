//! The precomputed, immutable galaxy of one `StarsConfig` (p1 8.1): population tables, the
//! transient rate table and the disk tiling, built once and shared by `Arc`.

use super::config::StarsConfig;
use super::cosmology::t_now;
use super::eras::{era_at, timeline, EraSpan};
use super::events::{DiskTable, RateTable};
use super::population::{Census, Population};
use crate::error::{positive, AstroResult};
use std::sync::Arc;

/// One host galaxy (Milky-Way-like) and everything precomputed for it.
#[derive(Debug)]
pub struct Galaxy {
    pub(crate) pop: Population,
    pub(crate) rates: RateTable,
    pub(crate) disk: DiskTable,
    pub(crate) t_now: f64,
}

impl Galaxy {
    /// Validate the config and build all tables.
    pub fn new(cfg: StarsConfig) -> AstroResult<Arc<Galaxy>> {
        cfg.validated()?;
        let disk = DiskTable::new(cfg.disk_scale_length_pc);
        let pop = Population::new(cfg)?;
        let rates = RateTable::new(&pop);
        Ok(Arc::new(Galaxy {
            pop,
            rates,
            disk,
            t_now: t_now(),
        }))
    }

    pub fn config(&self) -> &StarsConfig {
        &self.pop.cfg
    }

    /// The population tables (IMF bins, formation history).
    pub fn population(&self) -> &Population {
        &self.pop
    }

    /// Census at cosmic time t.
    pub fn census(&self, t: f64) -> AstroResult<Census> {
        self.pop.census(t)
    }

    /// Star-formation rate at t, Msun/yr.
    pub fn star_formation_rate(&self, t: f64) -> AstroResult<f64> {
        Ok(self.pop.sfr(positive("t_yr", t)?))
    }

    pub fn timeline(&self) -> Vec<EraSpan> {
        timeline(&self.pop.cfg)
    }

    pub fn era_at(&self, t: f64) -> AstroResult<EraSpan> {
        era_at(&self.pop.cfg, t)
    }

    /// Cosmic time "today" of the model (T_NOW).
    pub fn t_now(&self) -> f64 {
        self.t_now
    }
}
