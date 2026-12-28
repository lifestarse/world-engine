//! Per-site hazard rate tables (s10 3.2).

use super::site::Site;
use crate::physics::quake::{mmi_at, quake_rate_above, radius_for_mmi, BoundaryKind, EARTH_BOUNDARY_WEIGHT, FELT_MMI};
use crate::physics::volcano::{ash_thickness_m, pyroclastic_radius_km, vei_rate_above, HOLOCENE_VOLCANOES};
use crate::physics::EARTH_DAY_MIN;
use serde::{Deserialize, Serialize};

/// Magnitude bins (lower edges).
pub const MW_BINS: [f64; 10] = [5.0, 5.5, 6.0, 6.5, 7.0, 7.5, 8.0, 8.5, 9.0, 9.5];
/// VEI bins (lower edges), the last bin ends at 8.8.
pub const VEI_BINS: [f64; 5] = [4.0, 5.0, 6.0, 7.0, 8.0];

/// One quake row: representative magnitude at a source, per world day.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuakeRow {
    pub mw: f64,
    pub dist_km: f64,
    pub kind: BoundaryKind,
    pub sea: bool,
    pub rate: f64,
}

/// One eruption row.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct VolcanoRow {
    pub vei: f64,
    pub dist_km: f64,
    /// Index of the vent in Site::volcanoes (for precursor deduplication, s10 9.7).
    pub vent: u32,
    pub rate: f64,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct HazardTables {
    pub quakes: Vec<QuakeRow>,
    pub volcanoes: Vec<VolcanoRow>,
    pub year_days: f64,
}

/// World days per year of 365.25 days of 24 h: the unit of time of the yearly rates of the tables, not the year
/// of the planet.
pub fn year_days(day_min: f64) -> f64 {
    365.25 * EARTH_DAY_MIN / day_min
}

fn seg_rate(kind: BoundaryKind, lo: f64, hi: f64, length_km: f64, plate_mm_yr: f64) -> f64 {
    let top = kind.max_mw();
    if lo >= top {
        return 0.0;
    }
    let share = length_km * plate_mm_yr * kind.weight() / EARTH_BOUNDARY_WEIGHT;
    (quake_rate_above(lo) - quake_rate_above(hi.min(top))).max(0.0) * share
}

/// Quake rows of a site (rates per world day).
pub fn quake_table(site: &Site, year_days: f64) -> Vec<QuakeRow> {
    let mut out = Vec::new();
    for s in &site.quake_sources {
        for (k, &lo) in MW_BINS.iter().enumerate() {
            let hi = MW_BINS.get(k + 1).copied().unwrap_or(10.0);
            let mw = 0.5 * (lo + hi.min(s.kind.max_mw()));
            if s.dist_km > radius_for_mmi(mw, FELT_MMI) {
                continue;
            }
            let rate = seg_rate(s.kind, lo, hi, s.length_km, site.plate_mm_yr) / year_days;
            if rate > 0.0 {
                out.push(QuakeRow { mw, dist_km: s.dist_km, kind: s.kind, sea: s.sea, rate });
            }
        }
    }
    out
}

/// Eruption rows of a site (rates per world day).
pub fn volcano_table(site: &Site, year_days: f64) -> Vec<VolcanoRow> {
    let scale = site.volcanism / HOLOCENE_VOLCANOES / year_days;
    let mut out = Vec::new();
    for (vi, v) in site.volcanoes.iter().enumerate() {
        for (k, &b) in VEI_BINS.iter().enumerate() {
            let next = VEI_BINS.get(k + 1).copied().unwrap_or(8.8);
            let vol = we_core::math::powf(10.0, b + 0.5 - 5.0);
            if ash_thickness_m(vol, v.dist_km) < 0.001 && v.dist_km > pyroclastic_radius_km(vol) {
                continue;
            }
            let rate = (vei_rate_above(b) - vei_rate_above(next)) * scale;
            if rate > 0.0 {
                out.push(VolcanoRow { vei: b + 0.5, dist_km: v.dist_km, vent: vi as u32, rate });
            }
        }
    }
    out
}

/// Tables for a site at a world day length (minutes).
pub fn tables_for(site: &Site, day_min: f64) -> HazardTables {
    let yd = year_days(day_min);
    HazardTables { quakes: quake_table(site, yd), volcanoes: volcano_table(site, yd), year_days: yd }
}

/// Felt intensity of a row at its distance.
pub fn row_mmi(r: &QuakeRow) -> f64 {
    mmi_at(r.mw, r.dist_km)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::site::{QuakeSource, Site, VentKind, VolcanoSource};
    use we_planet::Biome;

    #[test]
    fn quake_table_near_and_far() {
        let mut s = Site::flat(Biome::Grassland);
        s.quake_sources = vec![QuakeSource { dist_km: 30.0, kind: BoundaryKind::Subduction, sea: true, length_km: 100.0 }];
        let t = quake_table(&s, 365.25);
        assert!(!t.is_empty());
        assert!(t.iter().all(|r| r.mw <= 9.6 && r.rate > 0.0));
        s.quake_sources = vec![QuakeSource { dist_km: 1900.0, kind: BoundaryKind::Ridge, sea: true, length_km: 100.0 }];
        assert!(quake_table(&s, 365.25).is_empty());
    }

    #[test]
    fn volcano_table_rows() {
        let mut s = Site::flat(Biome::Grassland);
        s.volcanoes = vec![VolcanoSource { dist_km: 20.0, kind: VentKind::Arc }];
        let t = volcano_table(&s, 365.25);
        assert_eq!(t.len(), 5);
        let total: f64 = t.iter().map(|r| r.rate).sum();
        assert!((total * 365.25 * 1550.0 - (0.1 - 1e-6)).abs() < 1e-9);
        assert_eq!(year_days(1440.0), 365.25);
    }
}
