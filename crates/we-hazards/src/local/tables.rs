//! Per-site hazard rate tables (s10 3.2).

use super::site::{nearest_km, Site};
use super::types::HazardEvent;
use crate::physics::quake::{moment_from_mw, radius_for_mmi, BoundaryKind, FELT_MMI};
use crate::physics::Bursts;
use crate::physics::EARTH_DAY_MIN;
use serde::{Deserialize, Serialize};

/// Magnitude bins of the site's own quakes (lower edges); the last ends at `LOCAL_MW_TOP`.
pub const MW_BINS: [f64; 3] = [5.0, 5.5, 6.0];
/// From this magnitude on a quake comes from the planet schedule (`CataclysmWorld`), not from the tables of a site.
pub const LOCAL_MW_TOP: f64 = 6.5;

/// One quake row: representative magnitude at a source, per world day.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuakeRow {
    pub mw: f64,
    /// Distance to the middle of the fault segment, km; its length and its direction as in `QuakeSource`.
    pub dist_km: f64,
    pub length_km: f64,
    pub along: f64,
    pub kind: BoundaryKind,
    pub sea: bool,
    pub rate: f64,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct HazardTables {
    pub quakes: Vec<QuakeRow>,
    /// \[NEW\] Events of the planet schedule at this site (`planet_event`, `volcano_signs`); the caller fills it.
    pub planet: Vec<HazardEvent>,
    pub year_days: f64,
}

/// World days per year of 365.25 days of 24 h: the unit of time of the yearly rates of the tables, not the year
/// of the planet.
pub fn year_days(day_min: f64) -> f64 {
    365.25 * EARTH_DAY_MIN / day_min
}

/// Quake rows of a site (rates per world day): the small shocks, each source spending on them the share that the law of
/// its kind of border leaves them of what the plates store in it.
pub fn quake_table(site: &Site, year_days: f64) -> Vec<QuakeRow> {
    let mut out = Vec::new();
    for s in &site.quake_sources {
        let q = site.heat_flow_w_m2;
        let top = s.kind.max_mw(q);
        let law = Bursts {
            fills: s.stores_nm_yr,
            most: moment_from_mw(top),
        };
        for (k, &lo) in MW_BINS.iter().enumerate() {
            let hi = MW_BINS.get(k + 1).copied().unwrap_or(LOCAL_MW_TOP);
            let mw = 0.5 * (lo + hi.min(top));
            if nearest_km(s.dist_km, s.length_km, s.along) > radius_for_mmi(mw, FELT_MMI) {
                continue;
            }
            let above = |mw: f64| law.rate_above(moment_from_mw(mw));
            let rate = (above(lo) - above(hi)) / year_days;
            if rate > 0.0 {
                out.push(QuakeRow {
                    mw,
                    dist_km: s.dist_km,
                    length_km: s.length_km,
                    along: s.along,
                    kind: s.kind,
                    sea: s.sea,
                    rate,
                });
            }
        }
    }
    out
}

/// Tables for a site at a world day length (minutes).
pub fn tables_for(site: &Site, day_min: f64) -> HazardTables {
    let yd = year_days(day_min);
    HazardTables {
        quakes: quake_table(site, yd),
        planet: Vec::new(),
        year_days: yd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::site::{QuakeSource, Site};
    use we_planet::Biome;

    #[test]
    fn quake_table_near_and_far() {
        let mut s = Site::flat(Biome::Grassland);
        s.quake_sources = vec![QuakeSource {
            dist_km: 30.0,
            kind: BoundaryKind::Subduction,
            sea: true,
            length_km: 100.0,
            stores_nm_yr: 2e19,
            along: 0.0,
        }];
        let t = quake_table(&s, 365.25);
        assert!(!t.is_empty());
        assert!(t.iter().all(|r| r.mw < LOCAL_MW_TOP && r.rate > 0.0));
        assert_eq!(
            t.iter().map(|r| r.mw).collect::<Vec<_>>(),
            [5.25, 5.75, 6.25]
        );
        assert_eq!(year_days(1440.0), 365.25);
        s.quake_sources = vec![QuakeSource {
            dist_km: 1900.0,
            kind: BoundaryKind::Ridge,
            sea: true,
            length_km: 100.0,
            stores_nm_yr: 2e19,
            along: 0.0,
        }];
        assert!(quake_table(&s, 365.25).is_empty());
    }
}
