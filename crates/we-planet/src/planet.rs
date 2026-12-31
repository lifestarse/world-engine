//! The planet: generation pipeline, stored columns, cards and queries (s03 2.6, 2.7, 3.20, 3.21,
//! 3.25, 4.1).

use crate::atmosphere::make_atmosphere;
use crate::channel::ChannelLaw;
use crate::climate::{daily_insolation, effective_obliquity_deg, make_climate, month_phase};
use crate::consts::MODEL_VERSION;
use crate::error::PlanetError;
use crate::grid::{grid, Grid};
use crate::ground_water::GroundWater;
use crate::hydrology::{build_rivers, make_hydrology, river_threshold, Lake, River, WaterInputs};
use crate::ice::{land_ice, Colder, Year};
use crate::matter::StarMatter;
use crate::noise::Noise;
use crate::ocean::{salt_of, FULL_OF_SALT};
use crate::ores::Matter;
use crate::overrides::PlanetOverrides;
use crate::records::*;
use crate::refine::RefineCaches;
use crate::relief::{apply_sea_level, erode, hills, make_relief, relief_cap, rises_mm};
use crate::rng::{names, stream};
use crate::stellar::{draw_perihelion, make_body, make_interior, make_star};
use crate::surface::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};
use we_core::canon::{self, Hash128};
use we_core::id::CellId;
use we_core::math;
use we_core::math::round_to;
use we_core::store::Dense;

/// One column of the planet, indexed by grid cell.
pub type Col<T> = Dense<CellId, T>;

fn col<T>(v: Vec<T>) -> Col<T> {
    Dense::from_vec(v)
}

fn rcol(v: &[f64], d: u32) -> Col<f64> {
    Dense::from_vec(v.iter().map(|&x| round_to(x, d)).collect())
}

fn ccol(v: &[f64]) -> Col<f64> {
    Dense::from_vec(v.iter().map(|&x| round_to(x - 273.15, 2)).collect())
}

/// Struct-of-arrays, one entry per cell. Rounding is part of the stored model (s03 3.20):
/// elevations/surface/precip/pet/runoff 1 dp; temperatures 2 dp in Celsius; flow, volcano, wind,
/// resources 3 dp; precipitation shares 4 dp.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Columns {
    /// Bed elevation relative to sea level (sea < 0; land > 0 when a sea exists, except closed
    /// basins below sea level, s03 7.3 fix).
    pub elev_m: Col<f64>,
    /// Water / filled surface: lake level on lake cells, 0 on sea cells.
    pub surface_m: Col<f64>,
    pub sea: Col<bool>,
    pub ice: Col<bool>,
    pub wetland: Col<bool>,
    /// -1 = not applicable.
    pub sea_id: Col<i32>,
    pub land_id: Col<i32>,
    /// Lake id or -1.
    pub lake: Col<i32>,
    /// River id or -1.
    pub river: Col<i32>,
    /// Flow receiver cell or -1 (sink / sea cell / cut by boiling ground).
    pub next: Col<i32>,
    /// Mean annual discharge leaving the cell, km3 per Julian year.
    pub flow_km3y: Col<f64>,
    pub plate: Col<u32>,
    pub continental: Col<bool>,
    pub boundary: Col<Boundary>,
    /// Steps to the nearest plate boundary, 99 = far (> 9).
    pub boundary_dist: Col<u8>,
    /// 0..1 hotspot intensity.
    pub volcano: Col<f64>,
    pub t_mean_c: Col<f64>,
    /// Solstice with declination +obliquity (Python "t_jul_c", s03 7.5).
    pub t_north_summer_c: Col<f64>,
    /// Solstice with declination -obliquity (Python "t_jan_c", s03 7.5).
    pub t_south_summer_c: Col<f64>,
    /// [NEW] (s03 8.5) Twelve monthly mean temperatures, C.
    pub t_month_c: Col<[f64; 12]>,
    /// [NEW] (s03 8.5) Share of the annual precipitation per month.
    pub precip_share: Col<[f64; 12]>,
    /// mm per Julian year.
    pub precip_mm: Col<f64>,
    pub pet_mm: Col<f64>,
    pub runoff_mm: Col<f64>,
    /// Unit-less prevailing wind, east component.
    pub wind_u: Col<f64>,
    /// Unit-less prevailing wind, north component.
    pub wind_v: Col<f64>,
    pub biome: Col<Biome>,
    /// Indexed by `Resource`.
    pub res: [Col<f64>; RESOURCES],
    /// [NEW] (s03 8.6) Net primary productivity, g m-2 yr-1 (1 dp).
    pub npp_g_m2_y: Col<f64>,
    /// [NEW] (s03 8.7) Soil texture.
    pub soil_texture: Col<SoilTexture>,
    /// [NEW] (s03 8.7) Soil depth, m (1 dp).
    pub soil_depth_m: Col<f64>,
    /// [NEW] Cell belongs to a closed (endorheic) basin.
    pub endorheic: Col<bool>,
    /// [NEW] How high the land stands over its streams, m.
    pub hills_m: Col<f64>,
    /// [NEW] Salt of the sea, g/kg; 0 on land and under a sea of ice.
    pub sea_salt: Col<f64>,
}

/// All fingerprinted data of a planet (s03 3.25). Physics records are stored unrounded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetData {
    pub version: u32,
    pub seed: u64,
    pub planet_id: u64,
    /// Exactly as passed by the caller.
    pub overrides: PlanetOverrides,
    pub subdiv: u8,
    pub star: Star,
    pub body: Body,
    pub interior: Interior,
    pub atmosphere: Atmosphere,
    /// 0 when there is no plate tectonics.
    pub n_plates: u32,
    pub hadley_deg: f64,
    /// Lapse rate used by climate and refinement, K/km (s03 7.8).
    pub lapse_k_per_km: f64,
    pub columns: Columns,
    pub rivers: Vec<River>,
    pub lakes: Vec<Lake>,
    pub seas: Vec<Sea>,
    pub continents: Vec<Landmass>,
}

/// A generated planet: data plus the shared grid and query caches (not serialized, never part of
/// the fingerprint). `Planet: Send + Sync`; queries never mutate visible state.
pub struct Planet {
    data: PlanetData,
    grid: Arc<Grid>,
    pub(crate) caches: RefineCaches,
    fp: OnceLock<Hash128>,
    /// Plate Euler vectors, rad/yr, replayed from the relief stream on first use.
    euler: OnceLock<Vec<[f64; 3]>>,
}

/// [NEW] [unverified] Angular speed of a model plate pole of unit magnitude, degrees per million
/// years. The relief model's poles have magnitudes 1..10, so plates turn at 0.12..1.2 deg/Myr
/// (Earth's plates: about 0.1..1.3 deg/Myr).
pub const PLATE_POLE_DEG_MYR: f64 = 0.12;
/// [NEW] [unverified] Volcano column value from which a cell is listed by `Planet::volcanoes`
/// (a hotspot centre is 1.0, older edifices along its track decay towards 0.29, flanks are 0.35 of
/// their centre).
pub const VOLCANO_LISTED: f64 = 0.5;
/// [NEW] [unverified] Volcano column value from which a listed volcano is a caldera (an active
/// hotspot centre).
pub const VOLCANO_CALDERA: f64 = 0.9;

/// [NEW] Kind of a listed volcano.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum VolcanoKind {
    /// Volcano column at or above `VOLCANO_CALDERA`: an active hotspot centre.
    Caldera,
    /// Volcano column in `VOLCANO_LISTED..VOLCANO_CALDERA`: an older edifice of a hotspot track.
    Shield,
}

/// [NEW] One volcano of `Planet::volcanoes`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Volcano {
    pub cell: u32,
    pub kind: VolcanoKind,
    /// The volcano column value of the cell (0..1).
    pub strength: f64,
}

impl Deref for Planet {
    type Target = PlanetData;
    fn deref(&self) -> &PlanetData {
        &self.data
    }
}

impl Clone for Planet {
    fn clone(&self) -> Planet {
        Planet {
            data: self.data.clone(),
            grid: self.grid.clone(),
            caches: RefineCaches::new(self.caches.law),
            fp: OnceLock::new(),
            euler: OnceLock::new(),
        }
    }
}

impl PartialEq for Planet {
    fn eq(&self, o: &Planet) -> bool {
        self.data == o.data
    }
}

impl std::fmt::Debug for Planet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Planet")
            .field("seed", &self.data.seed)
            .field("planet_id", &self.data.planet_id)
            .field("subdiv", &self.data.subdiv)
            .finish_non_exhaustive()
    }
}

/// Description without a surface (s03 4.1). Numbers are bit-identical to `generate(..).card()`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FarCard {
    pub seed: u64,
    pub planet_id: u64,
    pub star: Star,
    pub body: Body,
    pub interior: Interior,
    pub atmosphere: Atmosphere,
}

/// Summary of the surface (s03 2.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceSummary {
    pub cells: u32,
    pub km2_per_cell: f64,
    pub sea_fraction: f64,
    pub land_fraction: f64,
    pub ice_fraction: f64,
    pub lake_fraction: f64,
    pub n_plates: u32,
    pub n_seas: u32,
    pub n_landmasses: u32,
    pub n_rivers: u32,
    pub n_lakes: u32,
    pub max_elev_m: f64,
    pub min_elev_m: f64,
    /// Extremes of t_mean_c.
    pub t_min_c: f64,
    pub t_max_c: f64,
    /// Area-weighted over land cells.
    pub land_precip_mm: f64,
    /// Area share, 4 dp.
    pub biomes: BTreeMap<Biome, f64>,
}

/// The planet card (s03 2.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetCard {
    pub seed: u64,
    pub planet_id: u64,
    pub world_type: WorldType,
    pub star: Star,
    pub body: Body,
    pub interior: Interior,
    pub atmosphere: Atmosphere,
    pub surface: SurfaceSummary,
}

/// Every stored value of one cell (resources included, s03 7.14).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellView {
    pub index: u32,
    pub lat: f64,
    pub lon: f64,
    pub area_km2: f64,
    pub land: bool,
    pub neighbors: Vec<u32>,
    pub elev_m: f64,
    pub surface_m: f64,
    pub sea: bool,
    pub ice: bool,
    pub wetland: bool,
    pub sea_id: i32,
    pub land_id: i32,
    pub lake: i32,
    pub river: i32,
    pub next: i32,
    pub flow_km3y: f64,
    pub plate: u32,
    pub continental: bool,
    pub boundary: Boundary,
    pub boundary_dist: u8,
    pub volcano: f64,
    pub t_mean_c: f64,
    pub t_north_summer_c: f64,
    pub t_south_summer_c: f64,
    pub t_month_c: [f64; 12],
    pub precip_share: [f64; 12],
    pub precip_mm: f64,
    pub pet_mm: f64,
    pub runoff_mm: f64,
    pub wind_u: f64,
    pub wind_v: f64,
    pub biome: Biome,
    pub resources: [f64; RESOURCES],
    pub npp_g_m2_y: f64,
    pub soil: Soil,
    pub endorheic: bool,
}

/// Recipe format: regenerate on load (s03 3.25).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub format: String,
    pub version: u32,
    pub seed: u64,
    pub planet_id: u64,
    pub overrides: PlanetOverrides,
    pub fingerprint: Hash128,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FullFile {
    format: String,
    fingerprint: Hash128,
    planet: PlanetData,
}

/// [NEW] The key of the draws of star, body, inside and air ([`PlanetOverrides::redraw`]).
fn drawn_id(planet_id: u64, ov: &PlanetOverrides) -> u64 {
    let n = u64::from(ov.redraw.unwrap_or(0));
    planet_id ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// Star, body, interior and atmosphere: the one computation shared by `describe` and `generate`.
pub fn physics(
    seed: u64,
    planet_id: u64,
    ov: &PlanetOverrides,
) -> Result<(Star, Body, Interior, Atmosphere), PlanetError> {
    let star = make_star(&mut stream(seed, drawn_id(planet_id, ov), names::STAR), ov);
    let perihelion = draw_perihelion(&mut stream(
        seed,
        drawn_id(planet_id, ov),
        names::PERIHELION,
    ));
    let body = make_body(
        &mut stream(seed, drawn_id(planet_id, ov), names::PLANET),
        &star,
        perihelion,
        ov,
    )?;
    let inner = make_interior(
        &mut stream(seed, drawn_id(planet_id, ov), names::INTERIOR),
        &star,
        &body,
        ov,
    );
    let atm = make_atmosphere(
        &mut stream(seed, drawn_id(planet_id, ov), names::ATMOSPHERE),
        &mut stream(seed, drawn_id(planet_id, ov), names::DAWN),
        &star,
        &body,
        &inner,
        ov,
    );
    Ok((star, body, inner, atm))
}

/// Cheapest tier (star + body only). False guarantees `atmosphere.life == false`.
pub fn may_have_life(seed: u64, planet_id: u64, ov: &PlanetOverrides) -> Result<bool, PlanetError> {
    ov.validate()?;
    let star = make_star(&mut stream(seed, drawn_id(planet_id, ov), names::STAR), ov);
    let body = make_body(
        &mut stream(seed, drawn_id(planet_id, ov), names::PLANET),
        &star,
        draw_perihelion(&mut stream(
            seed,
            drawn_id(planet_id, ov),
            names::PERIHELION,
        )),
        ov,
    )?;
    if body.flux_earth >= crate::atmosphere::BOILS_AT {
        return Ok(false); // liquid water is impossible in make_atmosphere
    }
    // s03 7.15: only an override that forces photosynthesis on can bypass the age gate
    Ok(ov.photosynthesis == Some(true) || star.age_gyr > crate::dawn::FIRST_SAFE_GYR)
}

/// Star, body, interior and atmosphere without a surface.
pub fn describe(seed: u64, planet_id: u64, ov: &PlanetOverrides) -> Result<FarCard, PlanetError> {
    ov.validate()?;
    let (star, body, interior, atmosphere) = physics(seed, planet_id, ov)?;
    Ok(FarCard {
        seed,
        planet_id,
        star,
        body,
        interior,
        atmosphere,
    })
}

/// Generate a full planet from `(seed, planet_id, overrides)`.
pub fn generate(seed: u64, planet_id: u64, ov: &PlanetOverrides) -> Result<Planet, PlanetError> {
    let subdiv = ov.validate()?;
    let (star, body, interior, atm) = physics(seed, planet_id, ov)?;
    let g = grid(subdiv);
    let n = g.n;
    let area = body.area_km2;
    let noise = Noise::new(&mut stream(seed, planet_id, names::RELIEF_NOISE));
    let rel = make_relief(
        &g,
        &mut stream(seed, planet_id, names::RELIEF),
        &noise,
        &body,
        &interior,
        &star,
        if atm.water_state == WaterState::Liquid {
            atm.surface_water_km3 / area * 1000.0
        } else {
            0.0
        },
        ov,
    );
    let sl = apply_sea_level(&g, &rel.h, area, atm.surface_water_km3);
    let sea = sl.sea;
    let mut h = sl.h;
    relief_cap(&mut h, body.gravity_g);
    let h = erode(&g, &h, &sea, atm.water_state == WaterState::Liquid);
    let mut clim = make_climate(&g, &body, &atm, &h, &sea, interior.heat_flow_w_m2);
    let t_boil = atm.t_boil_k;
    // s03 3.13, with the [NEW] monthly columns of 8.5: the warmest of mean, solstices and months
    let hot: Vec<bool> = (0..n)
        .map(|i| !sea[i] && clim.warmest(i) >= t_boil)
        .collect();
    for i in 0..n {
        if hot[i] {
            clim.precip[i] = 0.0;
            clim.runoff[i] = 0.0;
        }
    }
    let wet = atm.water_state.is_condensed();
    let hyd = make_hydrology(
        &g,
        &h,
        &sea,
        &WaterInputs {
            precip: &clim.precip,
            pet: &clim.pet,
            runoff: &clim.runoff,
        },
        area,
        wet,
        &hot,
    );
    let h = hyd.h.clone();
    let (river, mut rivers) = build_rivers(&g, &sea, &hyd, river_threshold(area, n));
    let (ice, wetland) = ice_and_wetlands(
        &g,
        &body,
        atm.water_state,
        atm.land_plants,
        &sea,
        &clim,
        &hyd,
    );
    let water: Vec<bool> = (0..n).map(|i| sea[i] || hyd.lake[i] >= 0).collect();
    let rises = rises_mm(&rel, &h);
    let hills_m = hills(&rises, &h, &water, &ice, &clim.runoff, wet);
    let plants = atm.land_plants;
    let biome: Vec<Biome> = (0..n)
        .map(|i| {
            classify_biome(
                clim.tm[i] - 273.15,
                clim.precip[i],
                plants,
                ice[i],
                sea[i],
                hyd.lake[i] >= 0,
                wetland[i],
                h[i],
            )
        })
        .collect();
    let (mut seas, sea_id, mut conts, land_id) = seas_and_land(&g, &sea, &h, &ice, area);
    // [NEW] productivity and soil
    let tilt = effective_obliquity_deg(body.obliquity_deg).to_radians();
    let growing: Vec<GrowthCell> = (0..n)
        .map(|i| GrowthCell {
            water: sea[i] || hyd.lake[i] >= 0,
            ice: ice[i],
            depth_m: if sea[i] { -h[i] } else { hyd.surface[i] - h[i] },
            lat_deg: g.lat[i],
            light: if body.tidally_locked {
                4.0 * g.xyz[i][0].max(0.0)
            } else {
                let phi = g.lat[i].to_radians();
                (0..12)
                    .map(|m| daily_insolation(phi, tilt * month_phase(m)))
                    .sum::<f64>()
                    / 12.0
            },
            t_c: clim.tm[i] - 273.15,
            precip_mm: clim.precip[i],
            area_km2: g.frac[i] * area,
        })
        .collect();
    let npp = growth_map(&atm.dawn, &growing);
    let sio2 = interior.crust.get(Oxide::SiO2);
    let soils: Vec<Soil> = (0..n)
        .map(|i| {
            soil_of(
                biome[i],
                sea[i],
                h[i],
                cell_slope(&g, &h, body.radius_km, i),
                hyd.flow[i],
                rel.volcano[i],
                clim.precip[i],
                clim.tm[i] - 273.15,
                sio2,
                rel.continental[i],
            )
        })
        .collect();
    let res_noise = Noise::new(&mut stream(seed, planet_id, names::RESOURCES));
    let t_c: Vec<f64> = clim.tm.iter().map(|t| t - 273.15).collect();
    let metals = |m: &StarMatter| m.fe / m.si.max(1.0e-12);
    let salt = clim
        .ocean
        .as_ref()
        .map_or_else(|| vec![0.0; n], |o| o.salt.clone());
    let res = make_resources(
        &g,
        &res_noise,
        &ResourceInputs {
            matter: Matter {
                g: &g,
                relief: &rel,
                atmosphere: &atm,
                interior: &interior,
                body: &body,
                metals: metals(&star.matter) / metals(&StarMatter::of_feh(0.0)),
                age_gyr: star.age_gyr,
                h: &h,
                sea: &sea,
                t_c: &t_c,
                precip: &clim.precip,
                pet: &clim.pet,
                runoff: &clim.runoff,
                hyd: &hyd,
                ice: &ice,
                wetland: &wetland,
                npp: &npp,
                rises_mm: &rises,
                salt: (salt_of(&body, atm.surface_water_km3), &salt),
                luck: &[],
            },
            ground: &soils,
            hills_m: &hills_m,
            precip_share: &clim.precip_share,
        },
    );
    let mut lakes = hyd.lakes.clone();
    for lk in &mut lakes {
        lk.area_km2 = round_to(lk.area_km2, 1);
        lk.level_m = round_to(lk.level_m, 1);
        lk.max_depth_m = round_to(lk.max_depth_m, 1);
    }
    for r in &mut rivers {
        r.discharge_km3y = round_to(r.discharge_km3y, 3);
    }
    for s in &mut seas {
        s.area_km2 = round_to(s.area_km2, 1);
        s.max_depth_m = round_to(s.max_depth_m, 1);
        s.frozen_share = round_to(s.frozen_share, 4);
    }
    for c in &mut conts {
        c.area_km2 = round_to(c.area_km2, 1);
        c.max_elev_m = round_to(c.max_elev_m, 1);
    }
    let r12 =
        |a: &[f64; 12], f: &dyn Fn(f64) -> f64| -> [f64; 12] { std::array::from_fn(|m| f(a[m])) };
    let columns = Columns {
        elev_m: rcol(&h, 1),
        surface_m: rcol(&hyd.surface, 1),
        sea: col(sea.clone()),
        ice: col(ice),
        wetland: col(wetland),
        sea_id: col(sea_id),
        land_id: col(land_id),
        lake: col(hyd.lake.clone()),
        river: col(river),
        next: col(hyd.rec.clone()),
        flow_km3y: rcol(&hyd.flow, 3),
        plate: col(rel.plate.clone()),
        continental: col(rel.continental.clone()),
        boundary: col(rel.kind.clone()),
        boundary_dist: col(rel.dist.clone()),
        volcano: rcol(&rel.volcano, 3),
        t_mean_c: ccol(&clim.tm),
        t_north_summer_c: ccol(&clim.t_north_summer),
        t_south_summer_c: ccol(&clim.t_south_summer),
        t_month_c: col(clim
            .months
            .iter()
            .map(|a| r12(a, &|x| round_to(x - 273.15, 2)))
            .collect()),
        precip_share: col(clim
            .precip_share
            .iter()
            .map(|a| r12(a, &|x| round_to(x, 4)))
            .collect()),
        precip_mm: rcol(&clim.precip, 1),
        pet_mm: rcol(&clim.pet, 1),
        runoff_mm: rcol(&clim.runoff, 1),
        wind_u: rcol(&clim.wind_u, 3),
        wind_v: rcol(&clim.wind_v, 3),
        biome: col(biome),
        res: std::array::from_fn(|k| rcol(&res[k], 3)),
        npp_g_m2_y: rcol(&npp, 9),
        soil_texture: col(soils.iter().map(|s| s.texture).collect()),
        soil_depth_m: col(soils.iter().map(|s| round_to(s.depth_m, 1)).collect()),
        endorheic: col(hyd.endorheic_basin.clone()),
        hills_m: rcol(&hills_m, 1),
        sea_salt: rcol(&salt, 2),
    };
    let data = PlanetData {
        version: MODEL_VERSION,
        seed,
        planet_id,
        overrides: ov.clone(),
        subdiv,
        star,
        body,
        interior,
        atmosphere: atm,
        n_plates: rel.n_plates,
        hadley_deg: clim.hadley_deg,
        lapse_k_per_km: clim.lapse_k_per_km,
        columns,
        rivers,
        lakes,
        seas,
        continents: conts,
    };
    let planet = Planet::from_data(data)?;
    debug_validate(&planet);
    Ok(planet)
}

/// s03 8.12 "Honest validation": in debug builds every generated planet is checked against the
/// typed rules of [`Planet::validate`] at the end of [`generate`], and a violation is a bug in the
/// generator (assertion failure). Release builds skip the check; the data path never depends on it.
/// The check can be switched off in debug builds by disabling the default `debug-validate` feature.
///
/// Plausibility rules (rule 2, the bulk density window) are reported by `validate` but are not
/// generator invariants: an accepted override set (mass 0.01, or mass 20 with cmf 0.9) may lie
/// outside them, so they are left out of the assertion ([`Violation::is_plausibility`]).
#[inline]
pub(crate) fn debug_validate(planet: &Planet) {
    #[cfg(all(debug_assertions, feature = "debug-validate"))]
    {
        let bad: Vec<crate::validate::Violation> = planet
            .validate()
            .into_iter()
            .filter(|v| !v.is_plausibility())
            .collect();
        assert!(
            bad.is_empty(),
            "we-planet: generated planet (seed {}, planet {}) violates s03 3.24: {:?}",
            planet.seed,
            planet.planet_id,
            bad
        );
    }
    #[cfg(not(all(debug_assertions, feature = "debug-validate")))]
    let _ = planet;
}

impl Columns {
    fn len_ok(&self, n: usize) -> bool {
        let lens = [
            self.elev_m.len(),
            self.surface_m.len(),
            self.sea.len(),
            self.ice.len(),
            self.wetland.len(),
            self.sea_id.len(),
            self.land_id.len(),
            self.lake.len(),
            self.river.len(),
            self.next.len(),
            self.flow_km3y.len(),
            self.plate.len(),
            self.continental.len(),
            self.boundary.len(),
            self.boundary_dist.len(),
            self.volcano.len(),
            self.t_mean_c.len(),
            self.t_north_summer_c.len(),
            self.t_south_summer_c.len(),
            self.t_month_c.len(),
            self.precip_share.len(),
            self.precip_mm.len(),
            self.pet_mm.len(),
            self.runoff_mm.len(),
            self.wind_u.len(),
            self.wind_v.len(),
            self.biome.len(),
            self.npp_g_m2_y.len(),
            self.soil_texture.len(),
            self.soil_depth_m.len(),
            self.endorheic.len(),
            self.hills_m.len(),
            self.sea_salt.len(),
        ];
        lens.iter().all(|&l| l == n) && self.res.iter().all(|c| c.len() == n)
    }
}

#[inline]
fn cid(i: u32) -> CellId {
    CellId(i)
}

impl Planet {
    /// Attach the grid to stored data (checks that every column fits the grid and every index is valid).
    pub fn from_data(data: PlanetData) -> Result<Planet, PlanetError> {
        if !(crate::consts::MIN_SUBDIV..=crate::consts::MAX_SUBDIV).contains(&data.subdiv) {
            return Err(PlanetError::Decode(format!("subdiv {}", data.subdiv)));
        }
        let g = grid(data.subdiv);
        if !data.columns.len_ok(g.n) {
            return Err(PlanetError::Decode(
                "column length does not match the grid".into(),
            ));
        }
        let n = g.n as i64;
        let c = &data.columns;
        let idx_ok =
            |v: &Col<i32>, hi: i64| v.as_slice().iter().all(|&x| x >= -1 && i64::from(x) < hi);
        if !idx_ok(&c.next, n)
            || !idx_ok(&c.lake, data.lakes.len() as i64)
            || !idx_ok(&c.river, data.rivers.len() as i64)
            || !idx_ok(&c.sea_id, data.seas.len() as i64)
            || !idx_ok(&c.land_id, data.continents.len() as i64)
        {
            return Err(PlanetError::Decode("index column out of range".into()));
        }
        let cells_ok = data
            .rivers
            .iter()
            .all(|r| !r.course.is_empty() && r.course.iter().all(|&x| i64::from(x) < n))
            && data
                .lakes
                .iter()
                .all(|l| l.cells.iter().all(|&x| i64::from(x) < n))
            && data
                .seas
                .iter()
                .all(|s| s.cells.iter().all(|&x| i64::from(x) < n))
            && data
                .continents
                .iter()
                .all(|s| s.cells.iter().all(|&x| i64::from(x) < n));
        if !cells_ok {
            return Err(PlanetError::Decode("record cell out of range".into()));
        }
        let law = ChannelLaw::for_year(data.body.year_days);
        Ok(Planet {
            data,
            grid: g,
            caches: RefineCaches::new(law),
            fp: OnceLock::new(),
            euler: OnceLock::new(),
        })
    }

    /// The stored data.
    pub fn data(&self) -> &PlanetData {
        &self.data
    }

    /// Give the stored data back.
    pub fn into_data(self) -> PlanetData {
        self.data
    }

    /// The shared grid.
    pub fn grid(&self) -> &Arc<Grid> {
        &self.grid
    }

    /// Number of cells.
    pub fn n_cells(&self) -> usize {
        self.grid.n
    }

    /// The channel law of this planet's year (s03 8.9).
    pub fn channel_law(&self) -> ChannelLaw {
        self.caches.law
    }

    /// Bankfull width of a mean annual discharge on this planet, m.
    pub fn bankfull_width_m(&self, flow_km3y: f64) -> f64 {
        self.caches.law.width_of_flow(flow_km3y)
    }

    /// [NEW] (s03 8.14) A planet is a snapshot at the host star's age; biosphere epochs change
    /// species, not geography.
    pub fn snapshot_age_gyr(&self) -> f64 {
        self.data.star.age_gyr
    }

    /// [NEW] (s03 8.10) Hydrothermal vents exist where plates move or volcanism is High or more.
    pub fn has_hydrothermal_vents(&self) -> bool {
        self.data.interior.plate_tectonics || self.data.interior.volcanism >= Volcanism::High
    }

    /// [NEW] Euler rotation vectors of all plates, rad/yr (right-handed: a cell at unit position
    /// `r` of plate `p` moves at `w[p] x r * radius`). These are the poles the relief model
    /// classified the boundary column from, scaled by `PLATE_POLE_DEG_MYR`. Empty when there is
    /// no plate tectonics (`n_plates == 0`).
    pub fn plate_eulers(&self) -> &[[f64; 3]] {
        self.euler.get_or_init(|| {
            let s = math::to_rad(PLATE_POLE_DEG_MYR) / 1.0e6;
            crate::relief::plate_poles(
                self.data.seed,
                self.data.planet_id,
                self.grid.n,
                self.data.n_plates,
            )
            .into_iter()
            .map(|w| [w[0] * s, w[1] * s, w[2] * s])
            .collect()
        })
    }

    /// [NEW] The Euler rotation vector of one plate, rad/yr; `None` for a plate index at or above
    /// `n_plates` (always `None` without plate tectonics).
    pub fn plate_euler(&self, plate: u32) -> Option<[f64; 3]> {
        self.plate_eulers().get(plate as usize).copied()
    }

    /// [NEW] Every cell whose volcano column is at least `VOLCANO_LISTED`, strongest first (ties
    /// by the lower cell); `VolcanoKind::Caldera` from `VOLCANO_CALDERA`.
    pub fn volcanoes(&self) -> Vec<Volcano> {
        let mut out: Vec<Volcano> = self
            .data
            .columns
            .volcano
            .as_slice()
            .iter()
            .enumerate()
            .filter(|(_, &v)| v >= VOLCANO_LISTED)
            .map(|(i, &v)| Volcano {
                cell: i as u32,
                kind: if v >= VOLCANO_CALDERA {
                    VolcanoKind::Caldera
                } else {
                    VolcanoKind::Shield
                },
                strength: v,
            })
            .collect();
        out.sort_by(|a, b| b.strength.total_cmp(&a.strength).then(a.cell.cmp(&b.cell)));
        out
    }

    /// Any sea cell.
    pub fn has_sea(&self) -> bool {
        *self
            .caches
            .has_sea
            .get_or_init(|| self.data.columns.sea.as_slice().iter().any(|&s| s))
    }

    /// The far card of this planet (same numbers as `describe`).
    pub fn far_card(&self) -> FarCard {
        FarCard {
            seed: self.data.seed,
            planet_id: self.data.planet_id,
            star: self.data.star.clone(),
            body: self.data.body.clone(),
            interior: self.data.interior.clone(),
            atmosphere: self.data.atmosphere.clone(),
        }
    }

    /// Area-weighted fractions, world type and surface summary (s03 3.21).
    pub fn card(&self) -> PlanetCard {
        let g = &self.grid;
        let c = &self.data.columns;
        let n = g.n;
        let f = &g.frac;
        let mut sea = 0.0;
        let mut ice = 0.0;
        let mut lake = 0.0;
        let mut land_p = 0.0;
        let mut biomes: BTreeMap<Biome, f64> = BTreeMap::new();
        for i in 0..n {
            let id = cid(i as u32);
            if c.sea[id] {
                sea += f[i];
            } else {
                land_p += f[i] * c.precip_mm[id];
            }
            if c.ice[id] {
                ice += f[i];
            }
            if c.lake[id] >= 0 {
                lake += f[i];
            }
            *biomes.entry(c.biome[id]).or_insert(0.0) += f[i];
        }
        let land = 1.0 - sea;
        let land_precip = if land > 0.0 { land_p / land } else { 0.0 };
        let atm = &self.data.atmosphere;
        let world_type = if atm.t_surface_k >= 373.15 || atm.water_state == WaterState::Steam {
            WorldType::Hothouse
        } else if ice >= 0.7 {
            WorldType::Ice
        } else if sea >= 0.92 {
            WorldType::Ocean
        } else if sea < 0.10 || land_precip < 250.0 {
            WorldType::Desert
        } else {
            WorldType::Terran
        };
        let fold = |v: &Col<f64>, mx: bool| {
            v.as_slice().iter().copied().fold(
                if mx { f64::NEG_INFINITY } else { f64::INFINITY },
                |a, b| if mx { a.max(b) } else { a.min(b) },
            )
        };
        PlanetCard {
            seed: self.data.seed,
            planet_id: self.data.planet_id,
            world_type,
            star: self.data.star.clone(),
            body: self.data.body.clone(),
            interior: self.data.interior.clone(),
            atmosphere: atm.clone(),
            surface: SurfaceSummary {
                cells: n as u32,
                km2_per_cell: self.data.body.area_km2 / n as f64,
                sea_fraction: sea,
                land_fraction: land,
                ice_fraction: ice,
                lake_fraction: lake,
                n_plates: self.data.n_plates,
                n_seas: self.data.seas.len() as u32,
                n_landmasses: self.data.continents.len() as u32,
                n_rivers: self.data.rivers.len() as u32,
                n_lakes: self.data.lakes.len() as u32,
                max_elev_m: fold(&c.elev_m, true),
                min_elev_m: fold(&c.elev_m, false),
                t_min_c: fold(&c.t_mean_c, false),
                t_max_c: fold(&c.t_mean_c, true),
                land_precip_mm: land_precip,
                biomes: biomes
                    .into_iter()
                    .map(|(k, v)| (k, round_to(v, 4)))
                    .collect(),
            },
        }
    }

    /// Every stored value of a cell.
    pub fn cell(&self, i: u32) -> Result<CellView, PlanetError> {
        let g = &self.grid;
        if i as usize >= g.n {
            return Err(PlanetError::BadCell(i));
        }
        let c = &self.data.columns;
        let id = cid(i);
        let iu = i as usize;
        Ok(CellView {
            index: i,
            lat: g.lat[iu],
            lon: g.lon[iu],
            area_km2: g.frac[iu] * self.data.body.area_km2,
            land: !c.sea[id],
            neighbors: g.nbr[iu].to_vec(),
            elev_m: c.elev_m[id],
            surface_m: c.surface_m[id],
            sea: c.sea[id],
            ice: c.ice[id],
            wetland: c.wetland[id],
            sea_id: c.sea_id[id],
            land_id: c.land_id[id],
            lake: c.lake[id],
            river: c.river[id],
            next: c.next[id],
            flow_km3y: c.flow_km3y[id],
            plate: c.plate[id],
            continental: c.continental[id],
            boundary: c.boundary[id],
            boundary_dist: c.boundary_dist[id],
            volcano: c.volcano[id],
            t_mean_c: c.t_mean_c[id],
            t_north_summer_c: c.t_north_summer_c[id],
            t_south_summer_c: c.t_south_summer_c[id],
            t_month_c: c.t_month_c[id],
            precip_share: c.precip_share[id],
            precip_mm: c.precip_mm[id],
            pet_mm: c.pet_mm[id],
            runoff_mm: c.runoff_mm[id],
            wind_u: c.wind_u[id],
            wind_v: c.wind_v[id],
            biome: c.biome[id],
            resources: self.resources_at_unchecked(iu),
            npp_g_m2_y: c.npp_g_m2_y[id],
            soil: Soil {
                texture: c.soil_texture[id],
                depth_m: c.soil_depth_m[id],
            },
            endorheic: c.endorheic[id],
        })
    }

    fn resources_at_unchecked(&self, i: usize) -> [f64; RESOURCES] {
        std::array::from_fn(|k| self.data.columns.res[k].as_slice()[i])
    }

    /// The resource values of a cell.
    pub fn resources_at(&self, i: u32) -> Result<[f64; RESOURCES], PlanetError> {
        if i as usize >= self.grid.n {
            return Err(PlanetError::BadCell(i));
        }
        Ok(self.resources_at_unchecked(i as usize))
    }

    /// \[NEW\] The water under a cell of the land; None in the sea, on a lake and for a bad index.
    pub fn ground_water(&self, i: u32) -> Option<GroundWater> {
        let c = &self.data.columns;
        if i as usize >= self.grid.n || c.sea[cid(i)] || c.lake[cid(i)] >= 0 {
            return None;
        }
        Some(GroundWater::of(
            c.runoff_mm[cid(i)],
            c.soil_texture[cid(i)],
            c.hills_m[cid(i)],
            c.t_mean_c[cid(i)],
        ))
    }

    /// \[NEW\] Salt of the open water in a cell or beside it, g/kg: of the sea, or of a lake, which keeps all that comes if it has
    /// no way out.
    pub fn open_water_salt(&self, i: u32, sea: bool) -> f64 {
        let c = &self.data.columns;
        if !sea {
            let lake = c.lake.as_slice().get(i as usize).copied().unwrap_or(-1);
            let closed = usize::try_from(lake)
                .ok()
                .and_then(|k| self.data.lakes.get(k));
            return if closed.is_some_and(|l| l.salt) {
                FULL_OF_SALT
            } else {
                0.0
            };
        }
        let near = std::iter::once(&i).chain(self.neighbors(i));
        let salts = near.filter_map(|&j| c.sea_salt.as_slice().get(j as usize));
        let (sum, n) = (salts.filter(|s| **s > 0.0)).fold((0.0, 0.0), |(s, n), x| (s + x, n + 1.0));
        if n > 0.0 {
            sum / n
        } else {
            salt_of(&self.data.body, self.data.atmosphere.surface_water_km3)
        }
    }

    /// \[NEW\] Part of the planet whose land would lie under ice if it were so much colder ([`crate::ice`]).
    pub fn land_ice_share(&self, colder: Colder) -> f64 {
        if !self.data.atmosphere.water_state.is_condensed() {
            return 0.0;
        }
        let c = &self.data.columns;
        let warmest_c: Vec<f64> = (0..self.grid.n as u32)
            .map(|i| crate::validate::summer_c(c, cid(i)))
            .collect();
        let year = Year {
            months_c: c.t_month_c.as_slice(),
            warmest_c: &warmest_c,
            share: c.precip_share.as_slice(),
            precip_mm: c.precip_mm.as_slice(),
            sea: c.sea.as_slice(),
            radius_km: self.body.radius_km,
            gravity_ms2: self.body.gravity_ms2,
            lapse_k_per_km: self.data.lapse_k_per_km,
        };
        let ice = land_ice(&self.grid, &year, colder);
        ice.iter()
            .zip(&self.grid.frac)
            .filter(|x| *x.0)
            .map(|x| x.1)
            .sum()
    }

    /// The cell nearest to a latitude / longitude.
    pub fn nearest(&self, lat: f64, lon: f64) -> u32 {
        self.grid.nearest_xyz(crate::grid::latlon_to_xyz(lat, lon))
    }

    /// Neighbours of a cell in ascending order (empty for a bad index).
    pub fn neighbors(&self, i: u32) -> &[u32] {
        self.grid.nbr.get(i as usize).map_or(&[], |v| v.as_slice())
    }

    pub fn rivers(&self) -> &[River] {
        &self.data.rivers
    }
    pub fn lakes(&self) -> &[Lake] {
        &self.data.lakes
    }
    pub fn seas(&self) -> &[Sea] {
        &self.data.seas
    }
    pub fn continents(&self) -> &[Landmass] {
        &self.data.continents
    }

    /// 128-bit content fingerprint: BLAKE2b-128 over canonical JSON of all planet data (memoized).
    pub fn fingerprint(&self) -> Hash128 {
        *self
            .fp
            .get_or_init(|| canon::Fingerprint::fingerprint(&self.data))
    }

    /// Recipe format.
    pub fn to_recipe(&self) -> Recipe {
        Recipe {
            format: "recipe".into(),
            version: self.data.version,
            seed: self.data.seed,
            planet_id: self.data.planet_id,
            overrides: self.data.overrides.clone(),
            fingerprint: self.fingerprint(),
        }
    }

    /// Regenerate from a recipe; the fingerprint must match (tamper / drift detection).
    pub fn from_recipe(r: &Recipe) -> Result<Planet, PlanetError> {
        if r.format != "recipe" {
            return Err(PlanetError::Decode(format!("format {}", r.format)));
        }
        if r.version != MODEL_VERSION {
            return Err(PlanetError::VersionMismatch {
                found: r.version,
                expected: MODEL_VERSION,
            });
        }
        let p = generate(r.seed, r.planet_id, &r.overrides)?;
        if p.fingerprint() != r.fingerprint {
            return Err(PlanetError::FingerprintMismatch);
        }
        Ok(p)
    }

    /// Full format: canonical JSON of all data plus the fingerprint (no recomputation on load).
    ///
    /// s03 3.25 asks for a compact binary format hashed with BLAKE3; DECISIONS items 5 and 8 replace
    /// it with canonical JSON and BLAKE2b-128 (we-core canon). A canonicalisation failure (a
    /// non-finite number, say) is reported, never turned into an empty file.
    pub fn to_full_bytes(&self) -> Result<Vec<u8>, PlanetError> {
        #[derive(Serialize)]
        struct FullRef<'a> {
            format: &'a str,
            fingerprint: Hash128,
            planet: &'a PlanetData,
        }
        let v = FullRef {
            format: "full",
            fingerprint: self.fingerprint(),
            planet: &self.data,
        };
        canon::to_canon_bytes(&v).map_err(|e| PlanetError::Encode(e.to_string()))
    }

    /// Load the full format: checks the version and the fingerprint.
    pub fn from_full_bytes(b: &[u8]) -> Result<Planet, PlanetError> {
        let f: FullFile =
            serde_json::from_slice(b).map_err(|e| PlanetError::Decode(e.to_string()))?;
        if f.format != "full" {
            return Err(PlanetError::Decode(format!("format {}", f.format)));
        }
        if f.planet.version != MODEL_VERSION {
            return Err(PlanetError::VersionMismatch {
                found: f.planet.version,
                expected: MODEL_VERSION,
            });
        }
        let fp = canon::Fingerprint::try_fingerprint(&f.planet)
            .map_err(|e| PlanetError::Decode(e.to_string()))?;
        if fp != f.fingerprint {
            return Err(PlanetError::FingerprintMismatch);
        }
        Planet::from_data(f.planet)
    }
}
