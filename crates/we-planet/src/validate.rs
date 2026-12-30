//! `validate()`: the consistency contract of a generated planet (s03 3.24, 6.6, 7.1-7.3, 8.12).

use crate::atmosphere::es_bar;
use crate::consts::{G, M_E};
use crate::planet::Planet;
use crate::records::*;
use serde::{Deserialize, Serialize};
use we_core::id::CellId;
use we_core::math;

/// One violated rule (empty list = consistent). The numbers are the rule of s03 3.24 they break.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Violation {
    /// 1. |G m / r^2 - gravity| > 1e-6 gravity.
    Gravity,
    /// 2. density outside 1500..=14000: the lightest are bodies half of ice (Pluto 1850).
    Density { density: f64 },
    /// 3. cell areas do not sum to the sphere.
    CellAreas,
    /// 4. total pressure differs from the sum of partials.
    Pressure,
    /// [NEW] the stocks of the carbon do not sum up to what the planet got.
    CarbonNotClosed,
    /// 5. O2 without photosynthesis.
    OxygenWithoutPhotosynthesis,
    /// 6. a sea without condensed water.
    SeaWithoutWater,
    /// 6. a sea at or above boiling.
    BoilingOcean,
    /// 7. a sea cell at or above sea level.
    SeaCellAbove { cell: u32 },
    /// 7. a boiling sea cell.
    BoilingSeaCell { cell: u32 },
    /// 7 (relaxed by the 7.3 fix). land at or below sea level that is not a lake and not in a
    /// closed basin.
    LandBelowSea { cell: u32 },
    /// 8. a boiling river or lake cell.
    BoilingWater { cell: u32 },
    /// 9. land ice with a summer (solstice or [NEW] month) >= 5.01 C.
    WarmGlacier { cell: u32 },
    /// 10. more vapour than saturation in a steam atmosphere.
    SupersaturatedSteam,
    /// 11. a vegetated biome without land plants.
    VegetationWithoutPlants { cell: u32 },
    /// 12. consecutive course cells not linked by next.
    RiverBroken { river: u32 },
    /// 12. surface rising downstream.
    RiverClimbs { river: u32 },
    /// 12. the mouth's land receiver is higher than the mouth.
    RiverMouthHigher { river: u32 },
    /// 12. a confluence pointing to a missing river.
    BadConfluence { river: u32 },
    /// 12. end does not match the receiver of the mouth.
    RiverEndMismatch { river: u32 },
    /// 13. outflow larger than the water made.
    WaterCreated { out_km3y: f64, made_km3y: f64 },
    /// 13. without lakes outflow must equal what is made.
    WaterNotConserved { out_km3y: f64, made_km3y: f64 },
    /// 14. an endorheic river with a receiver.
    EndorheicWithReceiver { river: u32 },
    /// 15. a cycle in the flow graph.
    FlowCycle { cell: u32 },
    /// 6.6 / 7.1: lakes, rivers or wetlands without condensed water.
    WaterOnDryPlanet,
    /// 6.6: life without liquid water, or land plants / photosynthesis / life out of order.
    LifeInconsistent,
    /// Seas do not partition the sea mask or landmasses its complement.
    BadPartition,
    /// A lake record whose cells do not carry its id, or ids not equal to positions.
    BadLakeRecord { lake: u32 },
}

impl Violation {
    /// A plausibility rule rather than a generator invariant: reported by [`Planet::validate`] but
    /// not asserted by the debug check at the end of `generate`, because some accepted override
    /// sets lie outside it (rule 2: mass 0.01 gives about 2300 kg/m3, mass 20 with cmf 0.9 about
    /// 14 200 kg/m3).
    pub fn is_plausibility(&self) -> bool {
        matches!(self, Violation::Density { .. })
    }
}

/// Warmest stored temperature of a cell: annual mean, both solstices and the twelve [NEW] months
/// (s03 8.5), C.
pub(crate) fn warmest_c(c: &crate::planet::Columns, i: CellId) -> f64 {
    let m = c.t_month_c[i]
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    c.t_mean_c[i]
        .max(c.t_north_summer_c[i])
        .max(c.t_south_summer_c[i])
        .max(m)
}

/// Warmest summer of a cell: both solstices and the twelve months, C (s03 3.24 rule 9 with 8.5).
pub(crate) fn summer_c(c: &crate::planet::Columns, i: CellId) -> f64 {
    let m = c.t_month_c[i]
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    c.t_north_summer_c[i].max(c.t_south_summer_c[i]).max(m)
}

impl Planet {
    /// All violated rules, in the order of s03 3.24 followed by the Rust additions.
    pub fn validate(&self) -> Vec<Violation> {
        let mut bad = Vec::new();
        let d = self.data();
        let b = &d.body;
        let g = self.grid();
        let c = &d.columns;
        let n = g.n;
        let atm = &d.atmosphere;
        let id = |i: usize| CellId(i as u32);
        // 1
        let m = b.mass_earth * M_E;
        let r = b.radius_km * 1000.0;
        if (G * m / (r * r) - b.gravity_ms2).abs() > 1e-6 * b.gravity_ms2 {
            bad.push(Violation::Gravity);
        }
        // 2
        if !(1500.0..=14000.0).contains(&b.density_kg_m3) {
            bad.push(Violation::Density {
                density: b.density_kg_m3,
            });
        }
        // 3
        let total: f64 = g.frac.iter().map(|f| f * b.area_km2).sum();
        if (total - 4.0 * math::PI * b.radius_km * b.radius_km).abs() > 1e-6 * total {
            bad.push(Violation::CellAreas);
        }
        // 4
        let psum: f64 = atm.partial_bar.values().sum();
        if (psum - atm.pressure_bar).abs() > 1e-6 * atm.pressure_bar.max(1e-9) {
            bad.push(Violation::Pressure);
        }
        let carbon = &atm.carbon;
        let off = (carbon.sum() - carbon.total).abs();
        if off.is_nan() || off > 1e-9 * carbon.total {
            bad.push(Violation::CarbonNotClosed);
        }
        // 5
        if atm.partial(Gas::O2) > 0.0 && !atm.photosynthesis {
            bad.push(Violation::OxygenWithoutPhotosynthesis);
        }
        // 6
        let has_sea = c.sea.as_slice().iter().any(|&s| s);
        if has_sea && !atm.water_state.is_condensed() {
            bad.push(Violation::SeaWithoutWater);
        }
        if has_sea && atm.t_surface_k >= atm.t_boil_k {
            bad.push(Violation::BoilingOcean);
        }
        // 7
        let limit = atm.t_boil_k - 273.15;
        let tmax = |i: usize| warmest_c(c, id(i));
        for i in 0..n {
            if c.sea[id(i)] {
                if c.elev_m[id(i)] >= 0.0 {
                    bad.push(Violation::SeaCellAbove { cell: i as u32 });
                    break;
                }
                if tmax(i) >= limit {
                    bad.push(Violation::BoilingSeaCell { cell: i as u32 });
                    break;
                }
            } else if has_sea
                && c.elev_m[id(i)] <= 0.0
                && c.lake[id(i)] < 0
                && !self.drains_inland(i)
            {
                bad.push(Violation::LandBelowSea { cell: i as u32 });
                break;
            }
        }
        // 8
        for i in 0..n {
            if !c.sea[id(i)]
                && (c.river[id(i)] >= 0 || c.lake[id(i)] >= 0)
                && tmax(i) >= limit + 0.02
            {
                bad.push(Violation::BoilingWater { cell: i as u32 });
                break;
            }
        }
        // 9
        for i in 0..n {
            if c.ice[id(i)] && !c.sea[id(i)] && summer_c(c, id(i)) >= 5.01 {
                bad.push(Violation::WarmGlacier { cell: i as u32 });
                break;
            }
        }
        // 10
        if atm.water_state == WaterState::Steam
            && atm.partial(Gas::H2O) > es_bar(atm.t_surface_k) * 1.001
        {
            bad.push(Violation::SupersaturatedSteam);
        }
        // 11
        if !atm.land_plants {
            if let Some(i) = (0..n).find(|&i| c.biome[id(i)].is_vegetated()) {
                bad.push(Violation::VegetationWithoutPlants { cell: i as u32 });
            }
        }
        // 12, 14
        let nxt = &c.next;
        let surf = &c.surface_m;
        for riv in &d.rivers {
            for pair in riv.course.windows(2) {
                let (a, bb) = (pair[0] as usize, pair[1]);
                if nxt[id(a)] != bb as i32 {
                    bad.push(Violation::RiverBroken { river: riv.id });
                    break;
                }
                if surf[CellId(bb)] > surf[id(a)] {
                    bad.push(Violation::RiverClimbs { river: riv.id });
                    break;
                }
            }
            let last = riv.course[riv.course.len() - 1] as usize;
            let r2 = nxt[id(last)];
            if r2 >= 0 && !c.sea[id(r2 as usize)] && surf[id(r2 as usize)] > surf[id(last)] {
                bad.push(Violation::RiverMouthHigher { river: riv.id });
            }
            match riv.end {
                RiverEnd::Confluence { river } => {
                    if d.rivers.get(river as usize).map(|x| x.id) != Some(river)
                        || r2 < 0
                        || c.river[id(r2 as usize)] != river as i32
                    {
                        bad.push(Violation::BadConfluence { river: riv.id });
                    }
                }
                RiverEnd::Sea { cell } => {
                    if r2 != cell as i32 || !c.sea[CellId(cell)] {
                        bad.push(Violation::RiverEndMismatch { river: riv.id });
                    }
                }
                RiverEnd::Lake { lake } => {
                    if r2 < 0 || c.lake[id(r2 as usize)] != lake as i32 {
                        bad.push(Violation::RiverEndMismatch { river: riv.id });
                    }
                }
                RiverEnd::Endorheic { cell: None } => {
                    if r2 >= 0 {
                        bad.push(Violation::EndorheicWithReceiver { river: riv.id });
                    }
                }
                RiverEnd::Endorheic { cell: Some(x) } => {
                    if r2 != x as i32 {
                        bad.push(Violation::RiverEndMismatch { river: riv.id });
                    }
                }
            }
        }
        // 13
        let made: f64 = (0..n)
            .filter(|&i| !c.sea[id(i)])
            .map(|i| c.runoff_mm[id(i)] * g.frac[i] * b.area_km2 * 1e-6)
            .sum();
        let out: f64 = (0..n)
            .filter(|&i| !c.sea[id(i)] && (nxt[id(i)] < 0 || c.sea[id(nxt[id(i)] as usize)]))
            .map(|i| c.flow_km3y[id(i)])
            .sum();
        if out > made * 1.001 + 1.0 {
            bad.push(Violation::WaterCreated {
                out_km3y: out,
                made_km3y: made,
            });
        }
        if d.lakes.is_empty() && (out - made).abs() > 0.001 * made + 1.0 {
            bad.push(Violation::WaterNotConserved {
                out_km3y: out,
                made_km3y: made,
            });
        }
        // 15
        let mut state = vec![0u8; n]; // 0 unseen, 1 on path, 2 done
        'outer: for s in 0..n {
            if state[s] != 0 {
                continue;
            }
            let mut path = Vec::new();
            let mut k = s;
            loop {
                if state[k] == 1 {
                    bad.push(Violation::FlowCycle { cell: k as u32 });
                    break 'outer;
                }
                if state[k] == 2 {
                    break;
                }
                state[k] = 1;
                path.push(k);
                let r = nxt[id(k)];
                if r < 0 {
                    break;
                }
                k = r as usize;
            }
            for p in path {
                state[p] = 2;
            }
        }
        // 6.6 / 7.1: no lakes, rivers or wetlands without condensed water
        if !atm.water_state.is_condensed()
            && (!d.lakes.is_empty()
                || !d.rivers.is_empty()
                || c.wetland.as_slice().iter().any(|&w| w))
        {
            bad.push(Violation::WaterOnDryPlanet);
        }
        // 6.6: life by light implies liquid water under the sky; land plants imply photosynthesis imply life
        if (atm.photosynthesis && atm.water_state != WaterState::Liquid)
            || (atm.land_plants && !atm.photosynthesis)
            || (atm.photosynthesis && !atm.life)
        {
            bad.push(Violation::LifeInconsistent);
        }
        // partitions
        let mut sea_seen = vec![false; n];
        let mut land_seen = vec![false; n];
        let mut part_ok = true;
        for s in &d.seas {
            for &x in &s.cells {
                part_ok &=
                    c.sea[CellId(x)] && !sea_seen[x as usize] && c.sea_id[CellId(x)] == s.id as i32;
                sea_seen[x as usize] = true;
            }
        }
        for l in &d.continents {
            for &x in &l.cells {
                part_ok &= !c.sea[CellId(x)]
                    && !land_seen[x as usize]
                    && c.land_id[CellId(x)] == l.id as i32;
                land_seen[x as usize] = true;
            }
        }
        part_ok &= (0..n).all(|i| sea_seen[i] == c.sea[id(i)] && land_seen[i] == !c.sea[id(i)]);
        if !part_ok {
            bad.push(Violation::BadPartition);
        }
        for (k, lk) in d.lakes.iter().enumerate() {
            if lk.id as usize != k
                || lk.cells_n as usize != lk.cells.len()
                || lk.cells.iter().any(|&x| c.lake[CellId(x)] != k as i32)
            {
                bad.push(Violation::BadLakeRecord { lake: k as u32 });
            }
        }
        bad
    }

    /// Whether the water of a land cell ends inland (follows `next` to a sink that is not the sea),
    /// or the cell lies in a closed basin.
    pub fn drains_inland(&self, i: usize) -> bool {
        let c = &self.columns;
        if c.endorheic[CellId(i as u32)] {
            return true;
        }
        let n = self.n_cells();
        let mut k = i;
        for _ in 0..=n {
            let r = c.next[CellId(k as u32)];
            if r < 0 {
                return !c.sea[CellId(k as u32)];
            }
            if c.sea[CellId(r as u32)] {
                return false;
            }
            k = r as usize;
        }
        false
    }
}
