//! Site of a settlement: facts of a place derived purely from the planet (s10 2.2, 3.1).

use crate::physics::geo::distance_km;
use crate::physics::quake::BoundaryKind;
use crate::physics::sky::Fuel;
use crate::physics::{EARTH_CP_J_KG_K, EARTH_O2_BAR, EARTH_PRESSURE_BAR, EARTH_R_DRY, G0};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::math::{atan, hypot, to_deg};
use we_planet::{Biome, Boundary, ChannelLaw, Gas, Planet, PlanetError, RefineLevel, RiverWater};

/// Beyond this even Mw 9.6 is not felt at MMI V, km.
pub const FAR_KM: f64 = 2000.0;
/// Hot-spot volcano column threshold.
pub const VENT_MIN: f64 = 0.35;
/// One arc volcano per this much arc (de Bremond d'Ars et al. 1995, JGR 100:20421), km.
pub const ARC_SPACING_KM: f64 = 70.0;

/// A quake source near the site.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuakeSource {
    /// Distance to the middle of the segment (the centre of its cell), km.
    pub dist_km: f64,
    pub kind: BoundaryKind,
    pub sea: bool,
    pub length_km: f64,
    /// \[NEW\] Seismic moment the plates store in it a year, N m.
    pub stores_nm_yr: f64,
    /// \[NEW\] Cosine between the fault and the direction from the site to its middle: 0 = the fault runs across the
    /// line of sight, 1 = along it.
    pub along: f64,
}

/// Distance from the site to the point of a fault segment at the share `u` of its length, km (plane triangle).
pub fn epicentre_km(dist_km: f64, length_km: f64, along: f64, u: f64) -> f64 {
    let t = (u - 0.5) * length_km;
    we_core::math::sqrt((dist_km * dist_km + t * t + 2.0 * dist_km * t * along).max(0.0))
}

/// Distance from the site to the nearest point of a fault segment, km.
pub fn nearest_km(dist_km: f64, length_km: f64, along: f64) -> f64 {
    let half = 0.5 * length_km.max(0.0);
    let t = (-dist_km * along).clamp(-half, half);
    we_core::math::sqrt((dist_km * dist_km + t * t + 2.0 * dist_km * t * along).max(0.0))
}

/// Cosine between the plate border through cell `j` and the direction from the site `at` (unit vector) to the cell.
/// The border runs across the way to the neighbours on another plate; in a cell beside the border, across the way to
/// the neighbours nearer to it. None: the cell has no such neighbour, so no fault.
fn fault_along(planet: &Planet, at: [f64; 3], j: u32) -> Option<f64> {
    let grid = planet.grid();
    let (plate, dist) = (
        planet.columns.plate.as_slice(),
        planet.columns.boundary_dist.as_slice(),
    );
    let ju = j as usize;
    let c = grid.xyz[ju];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    // tangent at the cell
    let flat = |v: [f64; 3]| {
        let k = dot(v, c);
        [v[0] - k * c[0], v[1] - k * c[1], v[2] - k * c[2]]
    };
    let toward = |nb: u32| flat(grid.xyz[nb as usize]);
    let mut across: Option<[f64; 3]> = None;
    let mut first = [0.0; 3];
    for &nb in planet.neighbors(j) {
        let n = nb as usize;
        let beyond = if dist[ju] == 0 {
            plate[n] != plate[ju]
        } else {
            dist[n] < dist[ju]
        };
        if !beyond {
            continue;
        }
        let v = toward(nb);
        match &mut across {
            None => {
                first = v;
                across = Some(v);
            }
            Some(s) => {
                for k in 0..3 {
                    s[k] += v[k];
                }
            }
        }
    }
    let mut n = across?;
    // borders on opposite sides cancel out: take the first
    if dot(n, n) < 1e-12 {
        n = first;
    }
    let fault = [
        c[1] * n[2] - c[2] * n[1],
        c[2] * n[0] - c[0] * n[2],
        c[0] * n[1] - c[1] * n[0],
    ];
    let sight = flat([-at[0], -at[1], -at[2]]);
    let size = we_core::math::sqrt(dot(fault, fault) * dot(sight, sight));
    // the site at the middle of the segment sees it at the same distance both ways
    Some(if size > 1e-12 {
        we_core::math::round_to(dot(fault, sight) / size, 4)
    } else {
        0.0
    })
}

/// Volcano vent kinds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VentKind {
    Hot,
    Arc,
}

/// A vent near the site.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct VolcanoSource {
    pub dist_km: f64,
    pub kind: VentKind,
}

/// Facts of a settlement point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Site {
    pub lat: f64,
    pub lon: f64,
    pub cell: u32,
    pub land: bool,
    pub elev_m: f64,
    pub biome: Biome,
    pub fuel: Option<Fuel>,
    pub cover: f64,
    pub city_km: f64,
    pub slope_deg: f64,
    pub up_deg: f64,
    pub up_m: f64,
    pub river_dist_km: Option<f64>,
    /// \[NEW\] The water of that river and the height of the place over its banks, m. None without a river that brings any.
    pub river: Option<RiverWater>,
    pub over_river_m: Option<f64>,
    /// Distance to the shore itself, km (0 in the sea).
    pub coast_km: Option<f64>,
    pub sea_depth_m: Option<f64>,
    pub quake_sources: Vec<QuakeSource>,
    /// Heat the ground lets out, W/m2: how deep the rock breaks.
    pub heat_flow_w_m2: f64,
    pub edge_km: f64,
    /// Vents around the site: a fact of the place. Its eruptions come from the planet schedule.
    pub volcanoes: Vec<VolcanoSource>,
    pub volcanism: f64,
    pub radius_km: f64,
    pub g_m_s2: f64,
    pub precip_mm: f64,
    pub t_mean_c: f64,
    /// \[NEW\] (DECISIONS 29) Cold-season temperature at the point, C: the colder of the two solstices,
    /// `min(t_jan, t_jul)` of w1 3.18.2 (s09 3.2: turf walls and roofs below -10 C). Required on read:
    /// a site without it would get the walls of its annual mean.
    pub t_cold_c: f64,
    /// Channel geometry of the planet's rivers (its year sets the bank).
    pub channel: ChannelLaw,
    /// Gas constant and heat capacity of the planet's air, J/(kg K).
    pub r_dry: f64,
    pub cp_j_kg_k: f64,
    /// Share of oxygen in that air by volume: without enough of it lightning lights nothing.
    pub o2_share: f64,
}

impl Site {
    /// \[NEW\] The site as the planet schedule asks for it. A site without a coast is out of reach of every wave.
    pub fn query_site(&self) -> crate::cataclysm::QuerySite {
        crate::cataclysm::QuerySite {
            coast_km: self.coast_km.unwrap_or(f64::INFINITY),
            elev_m: self.elev_m,
        }
    }
    /// Named fixture on the Earth: a flat inland site with no tectonics, rivers or sea.
    pub fn flat(biome: Biome) -> Site {
        let (fuel, cover) = biome_fuel(biome);
        Site {
            lat: 45.0,
            lon: 10.0,
            cell: 0,
            land: true,
            elev_m: 200.0,
            biome,
            fuel,
            cover,
            city_km: RefineLevel::City.spacing_km(),
            slope_deg: 0.0,
            up_deg: 0.0,
            up_m: 0.0,
            river_dist_km: None,
            river: None,
            over_river_m: None,
            coast_km: None,
            sea_depth_m: None,
            quake_sources: Vec::new(),
            heat_flow_w_m2: crate::cataclysm::EARTH_HEAT_FLOW,
            edge_km: 100.0,
            volcanoes: Vec::new(),
            volcanism: 1.0,
            radius_km: crate::physics::R_EARTH_KM,
            g_m_s2: G0,
            precip_mm: 800.0,
            t_mean_c: 12.0,
            t_cold_c: 12.0,
            channel: ChannelLaw::earth(),
            r_dry: EARTH_R_DRY,
            cp_j_kg_k: EARTH_CP_J_KG_K,
            o2_share: EARTH_O2_BAR / EARTH_PRESSURE_BAR,
        }
    }
}

/// Fuel model and canopy of a biome (Anderson 1982 GTR INT-122; canopy order Hansen et al. 2013
/// [unverified]).
pub fn biome_fuel(b: Biome) -> (Option<Fuel>, f64) {
    use Biome::*;
    match b {
        Tundra => (Some(Fuel::Grass), 0.02),
        Taiga => (Some(Fuel::Timber), 0.5),
        TemperateForest => (Some(Fuel::Litter), 0.6),
        TemperateRainforest => (Some(Fuel::Litter), 0.8),
        Grassland => (Some(Fuel::Grass), 0.03),
        Shrubland => (Some(Fuel::Brush), 0.1),
        Desert => (Some(Fuel::Brush), 0.01),
        Savanna => (Some(Fuel::Grass), 0.2),
        TropicalSeasonalForest => (Some(Fuel::Litter), 0.6),
        TropicalRainforest => (Some(Fuel::Litter), 0.85),
        Alpine => (Some(Fuel::Grass), 0.02),
        Wetland => (Some(Fuel::Grass), 0.1),
        Ocean | SeaIce | Lake | IceSheet | Barren => (None, 0.0),
    }
}

/// Quake kind of a planet boundary code (island arc -> subduction, rift -> ridge).
/// s10 3.1.3: a subduction or island-arc boundary cell on land is an arc-volcano cell (the volcanoes
/// stand on the overriding plate, not in the trench).
pub fn is_arc_cell(b: Boundary, is_sea: bool) -> bool {
    matches!(b, Boundary::Subduction | Boundary::IslandArc) && !is_sea
}

pub fn quake_kind(b: Boundary) -> Option<BoundaryKind> {
    match b {
        Boundary::Subduction | Boundary::IslandArc => Some(BoundaryKind::Subduction),
        Boundary::Collision => Some(BoundaryKind::Collision),
        Boundary::Transform => Some(BoundaryKind::Transform),
        Boundary::Ridge | Boundary::Rift => Some(BoundaryKind::Ridge),
        Boundary::None => None,
    }
}

/// Slope at the centre of an n x n elevation grid with spacing s (m), plus the steepest rising slope
/// above the centre: (slope_deg, up_deg, up_m).
pub fn slope_grid(z: &[Vec<f64>], spacing_m: f64) -> (f64, f64, f64) {
    let n = z.len();
    if n < 3 || z.iter().any(|r| r.len() != n) || !(spacing_m > 0.0) {
        return (0.0, 0.0, 0.0);
    }
    let h = n / 2;
    let gx = (z[h][h + 1] - z[h][h - 1]) / (2.0 * spacing_m);
    let gy = (z[h + 1][h] - z[h - 1][h]) / (2.0 * spacing_m);
    let slope = to_deg(atan(hypot(gx, gy)));
    let zc = z[h][h];
    let (mut up_deg, mut up_m) = (0.0, 0.0);
    for (r, row) in z.iter().enumerate() {
        for (c, &zz) in row.iter().enumerate() {
            let dz = zz - zc;
            if (r, c) == (h, h) || !(dz > 0.0) {
                continue;
            }
            let run = hypot(r as f64 - h as f64, c as f64 - h as f64) * spacing_m;
            let a = to_deg(atan(dz / run));
            if a > up_deg {
                up_deg = a;
                up_m = dz;
            }
        }
    }
    (slope, up_deg, up_m)
}

fn patch_z(
    planet: &Planet,
    lat: f64,
    lon: f64,
    level: RefineLevel,
    n: u32,
) -> Result<(Vec<Vec<f64>>, f64), PlanetError> {
    let p = planet.refine(lat, lon, level, n)?;
    let z = p
        .samples
        .iter()
        .map(|row| row.iter().map(|s| s.s.elev_m).collect())
        .collect();
    Ok((z, p.spacing_km * 1000.0))
}

/// Slope at a point: the city grid only, 2 dp (s10 3.1.2).
pub fn slope_at(planet: &Planet, lat: f64, lon: f64) -> Result<f64, PlanetError> {
    let (z, s) = city_patch(planet, lat, lon)?;
    Ok(we_core::math::round_to(slope_grid(&z, s).0, 2))
}

/// The single city-grid refine call shared by [`slope_at`] and [`site_of`] (s10 item 21):
/// `refine(lat, lon, City, 9)`. Both go through here, so they make identical calls.
pub(crate) fn city_patch(
    planet: &Planet,
    lat: f64,
    lon: f64,
) -> Result<(Vec<Vec<f64>>, f64), PlanetError> {
    patch_z(planet, lat, lon, RefineLevel::City, 9)
}

/// Sea cells looked at for the shore, nearest centres first.
const COAST_LOOKS: usize = 6;
/// Step of the look, km.
const COAST_STEP_KM: f64 = 2.0;

/// Distance from the site to the first sea on the way to the centre of sea cell `j`, `d` km off. A lake is land. A
/// shore that lies in none of the directions looked at is told somewhat too far.
fn shore_km(planet: &Planet, site: (f64, f64), j: u32, d: f64) -> f64 {
    let grid = planet.grid();
    let to = (grid.lat[j as usize], grid.lon[j as usize]);
    let wet = |f: f64| {
        let (la, lo) = crate::physics::geo::along_arc(site, to, f);
        !planet.sample(la, lo).land
    };
    if wet(0.0) {
        return 0.0;
    }
    let n = (d / COAST_STEP_KM).ceil().max(1.0) as usize;
    let Some(k) = (1..=n).find(|k| wet(*k as f64 / n as f64)) else {
        return d;
    };
    let (mut dry, mut sea) = ((k - 1) as f64 / n as f64, k as f64 / n as f64);
    for _ in 0..8 {
        let mid = 0.5 * (dry + sea);
        if wet(mid) {
            sea = mid;
        } else {
            dry = mid;
        }
    }
    sea * d
}

/// A number the site needs from the planet; the error names it.
fn known(x: f64, lo: f64, key: &'static str) -> Result<f64, PlanetError> {
    if x.is_finite() && x >= lo {
        Ok(x)
    } else {
        Err(PlanetError::OutOfRange {
            key,
            lo,
            hi: f64::INFINITY,
            got: x,
        })
    }
}

/// Derive the site of a point (pure function of the planet; cache in the caller). A planet without a radius,
/// a gravity or a volcanism is an error.
pub fn site_of(planet: &Planet, lat: f64, lon: f64) -> Result<Site, PlanetError> {
    let i = planet.nearest(lat, lon);
    let cv = planet.cell(i)?;
    let s = planet.sample(lat, lon);
    let (fuel, cover) = biome_fuel(s.biome);
    let (zc, sc) = city_patch(planet, lat, lon)?;
    let (slope, mut up_deg, mut up_m) = slope_grid(&zc, sc);
    let (zd, sd) = patch_z(planet, lat, lon, RefineLevel::District, 5)?;
    let (_, d_up, d_m) = slope_grid(&zd, sd);
    if d_up > up_deg {
        up_deg = d_up;
        up_m = d_m;
    }
    let radius_km = known(planet.body.radius_km, f64::MIN_POSITIVE, "radius_km")?;
    let g_m_s2 = known(planet.body.gravity_ms2, f64::MIN_POSITIVE, "gravity_ms2")?;
    let volcanism = known(planet.interior.volcanism_index, 0.0, "volcanism_index")?;
    let heat_flow_w_m2 = known(
        planet.interior.heat_flow_w_m2,
        f64::MIN_POSITIVE,
        "heat_flow_w_m2",
    )?;
    let edge = we_core::math::sqrt(cv.area_km2.max(0.0));
    let steps = (FAR_KM / edge.max(1.0)).floor() as usize + 1;
    // BFS over neighbours.
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    seen.insert(i);
    let mut frontier = vec![i];
    for _ in 0..steps {
        let mut next = Vec::new();
        for &c in &frontier {
            for &nb in planet.neighbors(c) {
                if seen.insert(nb) {
                    next.push(nb);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    let grid = planet.grid();
    let cols = &planet.columns;
    let (boundary, sea, sea_id, volcano) = (
        cols.boundary.as_slice(),
        cols.sea.as_slice(),
        cols.sea_id.as_slice(),
        cols.volcano.as_slice(),
    );
    let mut quake_sources = Vec::new();
    let mut volcanoes = Vec::new();
    let mut arc_cells = Vec::new();
    let mut seas: Vec<(f64, u32)> = Vec::new();
    let at = crate::physics::geo::to_xyz(lat, lon);
    for &j in &seen {
        let ju = j as usize;
        let d = distance_km(lat, lon, grid.lat[ju], grid.lon[ju], radius_km);
        let b = boundary.get(ju).copied().unwrap_or_default();
        if let Some(k) = quake_kind(b) {
            if d <= FAR_KM {
                let border = we_cosmos::assembly::plate_border(planet, ju);
                if let (Some(along), Some((rate, km))) = (fault_along(planet, at, j), border) {
                    quake_sources.push(QuakeSource {
                        dist_km: we_core::math::round_to(d, 1),
                        kind: k,
                        sea: sea.get(ju).copied().unwrap_or(false),
                        length_km: we_core::math::round_to(edge, 1),
                        stores_nm_yr: k.stores(km, rate, heat_flow_w_m2),
                        along,
                    });
                }
                if is_arc_cell(b, sea.get(ju).copied().unwrap_or(false)) {
                    arc_cells.push(d);
                }
            }
        }
        if volcano.get(ju).copied().unwrap_or(0.0) > VENT_MIN {
            volcanoes.push(VolcanoSource {
                dist_km: d,
                kind: VentKind::Hot,
            });
        }
        // its own cell too: a site on the shore can stand in a sea cell
        if sea.get(ju).copied().unwrap_or(false) {
            seas.push((d, j));
        }
    }
    let per_arc = (we_core::math::round_half_even(edge / ARC_SPACING_KM) as usize).max(1);
    for d in arc_cells {
        for _ in 0..per_arc {
            volcanoes.push(VolcanoSource {
                dist_km: d,
                kind: VentKind::Arc,
            });
        }
    }
    let depths: BTreeMap<i32, f64> = planet
        .seas
        .iter()
        .map(|s| (s.id as i32, s.max_depth_m))
        .collect();
    // the shore itself, not the edge of a cell: it decides whether a wave reaches the site
    seas.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let coast = seas
        .iter()
        .take(COAST_LOOKS)
        .map(|&(d, j)| (shore_km(planet, (lat, lon), j, d), j))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let (coast_km, sea_depth_m) = match coast {
        Some((d, j)) => (
            Some(we_core::math::round_to(d, 2)),
            sea_id
                .get(j as usize)
                .and_then(|sid| depths.get(sid))
                .copied()
                .filter(|x| *x > 0.0),
        ),
        None => (None, None),
    };
    let law = planet.channel_law();
    let beside = (planet.river_beside(lat, lon)).filter(|n| n.floods_reach());
    let river = beside.and_then(|n| planet.river_water(n.cell));
    // w1 3.18.2: t_cold = min(t_jan, t_jul), the two solstice columns of the cell (s03 7.5), moved to
    // the elevation of the point by the difference of the means.
    let cold = cv.t_north_summer_c.min(cv.t_south_summer_c);
    let t_cold_c = we_core::math::round_to(cold + (s.t_mean_c - cv.t_mean_c), 2);
    Ok(Site {
        lat,
        lon,
        cell: i,
        land: s.land,
        elev_m: s.elev_m,
        biome: s.biome,
        fuel,
        cover,
        city_km: RefineLevel::City.spacing_km(),
        slope_deg: we_core::math::round_to(slope, 2),
        up_deg,
        up_m,
        river_dist_km: s.river_dist_km,
        over_river_m: beside
            .filter(|_| river.is_some())
            .map(|n| s.elev_m - n.bank_m),
        river,
        coast_km,
        sea_depth_m,
        quake_sources,
        heat_flow_w_m2,
        edge_km: edge,
        volcanoes,
        volcanism,
        radius_km,
        g_m_s2,
        precip_mm: s.precip_mm,
        t_mean_c: s.t_mean_c,
        t_cold_c,
        channel: law,
        r_dry: planet.atmosphere.gas_constant(),
        cp_j_kg_k: planet.atmosphere.heat_capacity(),
        o2_share: planet
            .atmosphere
            .partial(Gas::O2)
            .min(planet.atmosphere.pressure_bar)
            / planet.atmosphere.pressure_bar.max(1.0e-12),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_slope_exact() {
        let t = we_core::math::tan(we_core::math::to_rad(20.0));
        let s = 10.0;
        let z: Vec<Vec<f64>> = (0..9)
            .map(|_r| (0..9).map(|c| t * c as f64 * s).collect())
            .collect();
        let (slope, up, _) = slope_grid(&z, s);
        assert!(
            (we_core::math::round_to(slope, 2) - 20.0).abs() < 1e-9,
            "{slope}"
        );
        assert!((up - 20.0).abs() < 1e-6);
    }

    /// Review pass 1 (spec-body-env:SPEC5-05): the cold of a site is the colder solstice of its cell
    /// (w1 3.18.2), not the coldest of the twelve mid-month samples, which never reach the solstice.
    #[test]
    fn the_cold_of_a_site_is_the_colder_solstice() {
        let p = we_planet::generate(1, 0, &we_planet::PlanetOverrides::earth_at(4)).unwrap();
        let solstice = |c: &we_planet::CellView| c.t_north_summer_c.min(c.t_south_summer_c);
        // the land cell where the two readings differ most
        let (gap, i) = (0..p.grid().n as u32)
            .map(|i| (p.cell(i).unwrap(), i))
            .filter(|(c, _)| !c.sea)
            .map(|(c, i)| {
                (
                    c.t_month_c.iter().copied().fold(f64::INFINITY, f64::min) - solstice(&c),
                    i,
                )
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        assert!(
            gap > 0.2,
            "no cell tells the solstice from the months: {gap}"
        );
        let s = site_of(&p, p.grid().lat[i as usize], p.grid().lon[i as usize]).unwrap();
        assert_eq!(s.cell, i);
        let c = p.cell(i).unwrap();
        assert!(
            ((s.t_mean_c - s.t_cold_c) - (c.t_mean_c - solstice(&c))).abs() < 0.011,
            "{} at mean {}, cell {} at {}",
            s.t_cold_c,
            s.t_mean_c,
            solstice(&c),
            c.t_mean_c
        );
    }

    #[test]
    fn a_site_carries_the_numbers_of_its_planet() {
        let p = we_planet::generate(1, 0, &we_planet::PlanetOverrides::earth_at(4)).unwrap();
        let i = p.columns.sea.as_slice().iter().position(|s| !s).unwrap();
        let (lat, lon) = (p.grid().lat[i], p.grid().lon[i]);
        let s = site_of(&p, lat, lon).unwrap();
        assert_eq!(s.channel, p.channel_law());
        let q = s.query_site();
        assert_eq!(
            (q.coast_km, q.elev_m),
            (s.coast_km.unwrap_or(f64::INFINITY), s.elev_m)
        );
        assert_eq!(
            Site::flat(Biome::Grassland).query_site().coast_km,
            f64::INFINITY,
            "no coast is infinitely far"
        );
        assert_eq!(
            (s.r_dry, s.cp_j_kg_k),
            (p.atmosphere.gas_constant(), p.atmosphere.heat_capacity())
        );
        assert_eq!(
            (s.radius_km, s.g_m_s2, s.volcanism),
            (
                p.body.radius_km,
                p.body.gravity_ms2,
                p.interior.volcanism_index
            )
        );
        // a missing number is an error that names it, not the Earth's
        assert!(matches!(
            known(f64::NAN, 0.0, "volcanism_index"),
            Err(PlanetError::OutOfRange {
                key: "volcanism_index",
                ..
            })
        ));
        assert!(known(0.0, f64::MIN_POSITIVE, "radius_km").is_err());
    }

    /// Review pass 1 (spec-body-env:SPEC5-05): a saved site that lost its cold-season temperature is
    /// refused, not reopened with the building materials of its annual mean.
    #[test]
    fn a_site_without_its_cold_season_is_refused() {
        let site = Site {
            t_mean_c: 3.0,
            t_cold_c: -15.0,
            precip_mm: 400.0,
            ..Site::flat(Biome::Grassland)
        };
        let mut json = serde_json::to_value(&site).unwrap();
        assert_eq!(serde_json::from_value::<Site>(json.clone()).unwrap(), site);
        assert!(json.as_object_mut().unwrap().remove("t_cold_c").is_some());
        let e = serde_json::from_value::<Site>(json)
            .unwrap_err()
            .to_string();
        assert!(e.contains("t_cold_c"), "{e}");
    }
}
