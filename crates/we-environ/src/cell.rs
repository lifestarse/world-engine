//! Per-cell incremental environment state advanced by the hourly world tick (s09 8 [NEW]): snowpack, the
//! MOIST_H rain window, the last air temperature and the water temperature of the cell's water body.

use crate::error::EnvResult;
use crate::snow::SnowState;
use crate::water_temp::WaterTempState;
use crate::weather::{WeatherHour, MOIST_H};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// State of one cell (a scene cell, a place, or a whole site).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct CellClimate {
    pub snow: SnowState,
    /// Rain of the last MOIST_H hours, oldest first.
    pub rain: Vec<f64>,
    pub last_temp_c: Option<f64>,
    /// Water temperature of the body this cell belongs to (None = dry cell).
    pub water: Option<WaterTempState>,
    pub hours: u64,
}

impl CellClimate {
    /// Advance one hour without water.
    pub fn step_hour(&mut self, w: &WeatherHour, flux_ratio: f64) -> EnvResult<()> {
        self.step_hour_with_water(w, flux_ratio, None)
    }
    /// Advance one hour; 'body_depth_m' advances the water temperature of a body of that depth.
    pub fn step_hour_with_water(&mut self, w: &WeatherHour, flux_ratio: f64, body_depth_m: Option<f64>) -> EnvResult<()> {
        w.check()?;
        self.snow.step_hour(w, flux_ratio)?;
        self.rain.push(w.rain_mm);
        while self.rain.len() > MOIST_H {
            self.rain.remove(0);
        }
        self.last_temp_c = Some(w.temp_c);
        if let Some(d) = body_depth_m.filter(|d| *d > 0.0) {
            self.water.get_or_insert_with(WaterTempState::default).step_hour(w, d, flux_ratio)?;
        }
        self.hours += 1;
        Ok(())
    }
    /// Rain in the window, mm.
    pub fn rain_window_mm(&self) -> f64 {
        self.rain.iter().sum()
    }
}

/// Cells of a grid or of a place set, in key order.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct EnvCells {
    pub cells: BTreeMap<(i32, i32), CellClimate>,
}

impl EnvCells {
    /// Advance every listed cell by one hour of the same weather; 'depth_of' gives the water-body depth of a cell.
    pub fn step_hour(&mut self, w: &WeatherHour, flux_ratio: f64, depth_of: impl Fn((i32, i32)) -> Option<f64>) -> EnvResult<()> {
        for (k, c) in self.cells.iter_mut() {
            c.step_hour_with_water(w, flux_ratio, depth_of(*k))?;
        }
        Ok(())
    }
    pub fn get(&self, k: (i32, i32)) -> Option<&CellClimate> {
        self.cells.get(&k)
    }
    pub fn ensure(&mut self, k: (i32, i32)) -> &mut CellClimate {
        self.cells.entry(k).or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_and_cells() {
        let mut c = CellClimate::default();
        for i in 0..6 {
            let mut w = WeatherHour::calm(5.0, 10.0);
            w.rain_mm = i as f64;
            c.step_hour(&w, 1.0).unwrap();
        }
        assert_eq!(c.rain, vec![3.0, 4.0, 5.0]);
        assert_eq!(c.rain_window_mm(), 12.0);
        let mut g = EnvCells::default();
        g.ensure((0, 0));
        g.ensure((1, 0));
        g.step_hour(&WeatherHour::calm(5.0, 10.0), 1.0, |k| if k.0 == 1 { Some(2.0) } else { None }).unwrap();
        assert!(g.get((1, 0)).unwrap().water.is_some());
        assert!(g.get((0, 0)).unwrap().water.is_none());
    }
}
