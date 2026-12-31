//! Assembly of the one consistent `PlanetModel` of a world (ARCHITECTURE.md 8.4, 12.4, 12.5):
//! host star -> orbit system -> sky system (moon fate, lock, day, calendar) -> planet with
//! overrides -> weather engine from the planet's climate columns. Also the plain-number adapters
//! of critic C1 (climate cell -> weather engine, planet -> cataclysm planet input) and the audit
//! fingerprints of s03 4.3.

use crate::chain::{Origin, SystemStar};
use crate::error::{CosmosError, CosmosResult};
use crate::habitat::LifeSpan;
use crate::life::service::{BiosphereResolved, LifeService};
use crate::service::{PlanetCosmosService, SurfaceHandle};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use we_astro::orbits::{self, consts as oc, StarSystem};
use we_astro::stars::{cosmology::t_now, HostStar};
use we_contracts::animals::Kinds;
use we_contracts::genesis::GenesisSpec;
use we_contracts::plants::Flora;
use we_contracts::world::{Biosphere, PlanetConditions, PlanetRef};
use we_core::canon::{Fingerprint, Hash128};
use we_core::event::{Audience, EventPayload};
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::{Domain, Stream};
use we_planet::ice::Colder;
use we_planet::{Boundary, Gas, Planet};
use we_sky::calendar::{Calendar, CalendarConfig};
use we_sky::weather::climate::ClimateColumns;
use we_sky::weather::engine::WeatherEngine;
use we_sky::weather::planet::PlanetParams;
use we_sky::PlanetSystem;

/// The weather stream of a planet.
pub const WEATHER_DOMAIN: Domain = Domain("cosmos.weather");

/// Fingerprints of the parts of a model, logged at first materialization and compared on replay.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelFingerprints {
    pub planet: Hash128,
    pub sky: Hash128,
    pub orbits: Hash128,
    pub weather: Hash128,
    /// Hash of the four above.
    pub model: Hash128,
}

/// [NEW] (s03 4.3) Audit record of the first materialization of a planet model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetMaterialized {
    #[serde(rename = "ref")]
    pub planet: PlanetRef,
    pub model_version: u32,
    pub fingerprints: ModelFingerprints,
}

impl EventPayload for PlanetMaterialized {
    const KIND: &'static str = "cosmos.planet_materialized";
    const AUDIENCE: Audience = Audience::Diagnostics;
}

/// Event kinds of this crate.
pub const KIND_AUDIENCES: &[(&str, Audience)] = &[
    (PlanetMaterialized::KIND, PlanetMaterialized::AUDIENCE),
    (BiosphereResolved::KIND, BiosphereResolved::AUDIENCE),
];

/// The read-only bundle of everything derived for a world's planet. Shared by `Arc`, never serialized.
pub struct PlanetModel {
    pub refs: PlanetRef,
    pub origin: Origin,
    pub star: SystemStar,
    pub host: HostStar,
    pub system: StarSystem,
    pub surface: Arc<SurfaceHandle>,
    pub planet: Arc<Planet>,
    pub sky: Arc<PlanetSystem>,
    /// The single calendar of the world.
    pub calendar: Calendar,
    pub weather: Arc<WeatherEngine>,
    pub conditions: PlanetConditions,
    pub window: LifeSpan,
    /// Set by [`PlanetModel::with_life`].
    pub biosphere: Option<Biosphere>,
    /// \[NEW\] The animals of the planet by name, set with the biosphere; empty where nothing moves.
    pub animals: Kinds,
    /// \[NEW\] Its plants by name, set with them.
    pub plants: Flora,
    pub fingerprints: ModelFingerprints,
}

impl std::fmt::Debug for PlanetModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanetModel")
            .field("refs", &self.refs)
            .field("origin", &self.origin)
            .field("fingerprints", &self.fingerprints)
            .finish()
    }
}

/// Climate cell -> weather engine adapter: the planet's climate columns as the plain arrays the
/// weather engine takes (values clamped into the engine's validated ranges).
pub fn climate_columns(planet: &Planet) -> ClimateColumns {
    let g = planet.grid();
    let c = &planet.columns;
    let k = |v: &[f64]| {
        v.iter()
            .map(|t| (t + 273.15).clamp(20.0, 1500.0))
            .collect::<Vec<f64>>()
    };
    let sea: Vec<bool> = c.sea.as_slice().to_vec();
    ClimateColumns {
        lat: g.lat.clone(),
        lon: g.lon.clone(),
        tm: k(c.t_mean_c.as_slice()),
        tj: Some(k(c.t_north_summer_c.as_slice())),
        td: Some(k(c.t_south_summer_c.as_slice())),
        precip: c
            .precip_mm
            .as_slice()
            .iter()
            .map(|p| p.clamp(0.0, 1e6))
            .collect(),
        h: Some(
            c.elev_m
                .as_slice()
                .iter()
                .zip(&sea)
                .map(|(h, s)| {
                    if *s {
                        0.0
                    } else {
                        h.clamp(-15000.0, 100_000.0)
                    }
                })
                .collect(),
        ),
        sea: Some(sea),
        wind_u: Some(
            c.wind_u
                .as_slice()
                .iter()
                .map(|w| w.clamp(-200.0, 200.0))
                .collect(),
        ),
        wind_v: Some(
            c.wind_v
                .as_slice()
                .iter()
                .map(|w| w.clamp(-200.0, 200.0))
                .collect(),
        ),
    }
}

/// Build the weather engine of a planet under its sky system and calendar.
pub fn weather_engine(
    seed: WorldSeed,
    planet: &Planet,
    sky: &PlanetSystem,
    calendar: &Calendar,
) -> CosmosResult<WeatherEngine> {
    let params = PlanetParams::from_system(
        sky,
        calendar,
        planet.atmosphere.pressure_bar,
        planet.atmosphere.gas_constant(),
        planet.atmosphere.heat_capacity(),
        planet.lapse_k_per_km,
    );
    let stream = Stream::root(seed)
        .domain(WEATHER_DOMAIN)
        .sub(planet.planet_id);
    Ok(WeatherEngine::new(climate_columns(planet), params, stream)?)
}

/// Assemble the model of a planet. Fails with `NoSky` for the rare planet whose star or orbit is
/// outside the sky model's ranges.
pub fn assemble(cosmos: &PlanetCosmosService, r: &PlanetRef) -> CosmosResult<PlanetModel> {
    let res = cosmos.resolve(r)?;
    let sky = res
        .sky
        .clone()
        .ok_or_else(|| CosmosError::NoSky(res.sky_error.clone().unwrap_or_default()))?;
    let surface = cosmos.try_planet(r)?;
    let planet = surface.planet.clone();
    let system =
        (res.orbits.clone()).ok_or_else(|| CosmosError::NoSky("no orbit system".into()))?;
    let calendar = Calendar::new(&sky, CalendarConfig::default());
    let weather = weather_engine(r.seed, &planet, &sky, &calendar)?;
    let conditions = cosmos.try_conditions(r)?;
    let window = cosmos.life_span(r)?;
    let parts = (
        surface.fingerprint,
        sky.fingerprint(),
        system.fingerprint(),
        weather.climate_hash(),
    );
    let fingerprints = ModelFingerprints {
        planet: parts.0,
        sky: parts.1,
        orbits: parts.2,
        weather: parts.3,
        model: parts.fingerprint(),
    };
    Ok(PlanetModel {
        refs: r.clone(),
        origin: res.origin,
        star: res.star.clone(),
        host: res.star.host.clone(),
        system,
        surface,
        planet,
        sky,
        calendar,
        weather: Arc::new(weather),
        conditions,
        window,
        biosphere: None,
        animals: Kinds::new(),
        plants: Flora::new(),
        fingerprints,
    })
}

/// Plain-number star input of the cataclysm model (p5 2.2).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CataclysmStar {
    /// Flare activity relative to the present Sun.
    pub activity: f64,
    pub flux_w_m2: f64,
    pub albedo: f64,
}

/// Kind of a plate boundary as the cataclysm model knows it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CataclysmBoundaryKind {
    Subduction,
    Collision,
    Transform,
    Ridge,
}

/// One boundary segment: the great-circle arc a -> b, (lat, lon) degrees.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CataclysmBoundary {
    pub id: String,
    pub kind: CataclysmBoundaryKind,
    pub a: (f64, f64),
    pub b: (f64, f64),
    pub rate_mm_yr: f64,
    /// Length of the border the segment stands for, km ([`plate_border`]).
    pub length_km: f64,
}

/// \[NEW\] One swing of the ice of a planet: its period, years, its share of the whole, and its phase at the snapshot,
/// radians of a sine that is high when it is cold.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CataclysmSwing {
    pub period_yr: f64,
    pub weight: f64,
    pub phase: f64,
}

/// One volcano.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CataclysmVolcano {
    pub id: String,
    pub caldera: bool,
    pub lat: f64,
    pub lon: f64,
}

/// One region of the cataclysm input (p5 2.2 `Region`): a planar disc of `radius_km`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CataclysmRegion {
    pub id: String,
    pub lat: f64,
    pub lon: f64,
    /// Persons, >= 0. The planet alone knows no people: 0 until the society layer fills it.
    pub population: f64,
    pub radius_km: f64,
    /// Typical (mean land) elevation, m.
    pub elev_m: f64,
    /// Typical distance to the coast, km.
    pub coast_km: f64,
    /// Food storage in years of consumption.
    pub storage_years: f64,
}

/// p5 2.2 defaults of a region.
pub const REGION_RADIUS_KM: f64 = 500.0;
pub const REGION_ELEV_M: f64 = 100.0;
pub const REGION_COAST_KM: f64 = 200.0;
pub const REGION_STORAGE_YEARS: f64 = 0.25;
/// [NEW] Most regions listed (the p5 example planet uses 48). \[unverified\]
pub const MAX_REGIONS: usize = 48;
/// [NEW] Clamp of a region disc radius, km. \[unverified\]
pub const REGION_RADIUS_RANGE: (f64, f64) = (20.0, 3000.0);

/// Planet -> cataclysm planet input (p5 2.2) as plain numbers. The regions are the planet's
/// landmasses with zero population ([NEW]); the society-aware layer fills the population with
/// [`CataclysmPlanet::set_population`] or replaces them with [`CataclysmPlanet::with_regions`].
/// `we-hazards` consumes the result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CataclysmPlanet {
    pub radius_km: f64,
    /// m/s^2.
    pub g: f64,
    pub ocean_fraction: f64,
    pub ocean_depth_m: f64,
    pub star: CataclysmStar,
    /// How far the ice of the land answers the swings of the orbit, the Earth = 1 ([`PlanetModel::ice_swings`]).
    pub glacial_sensitivity: f64,
    /// Those swings; none where nothing swings.
    pub ice_swings: Vec<CataclysmSwing>,
    /// Surface pressure and partial pressures of the air, bar.
    pub pressure_bar: f64,
    pub o2_bar: f64,
    pub co2_bar: f64,
    /// Gas constant and specific heat (constant pressure) of the air, J/(kg K).
    pub r_dry: f64,
    pub cp_j_kg_k: f64,
    /// Mean orbital speed, km/s, and semi-major axis, AU.
    pub orbital_speed_kms: f64,
    pub a_au: f64,
    /// Volcanism index of the interior (Earth about 1).
    pub volcanism_index: f64,
    /// Heat the ground lets out, W/m2.
    pub heat_flow_w_m2: f64,
    pub boundaries: Vec<CataclysmBoundary>,
    pub volcanoes: Vec<CataclysmVolcano>,
    /// At least one, unique ids (p5 2.2).
    pub regions: Vec<CataclysmRegion>,
}

impl CataclysmPlanet {
    /// Replace the regions (e.g. with the political map's regions).
    pub fn with_regions(mut self, regions: Vec<CataclysmRegion>) -> Self {
        self.regions = regions;
        self
    }

    /// Set each region's population by id; regions not in the map keep theirs. Returns the ids of
    /// the map that name no region (sorted).
    pub fn set_population(
        &mut self,
        by_id: &std::collections::BTreeMap<String, f64>,
    ) -> Vec<String> {
        for r in &mut self.regions {
            if let Some(p) = by_id.get(&r.id) {
                r.population = *p;
            }
        }
        by_id
            .keys()
            .filter(|k| !self.regions.iter().any(|r| &r.id == *k))
            .cloned()
            .collect()
    }

    /// Total population of the regions.
    pub fn population(&self) -> f64 {
        self.regions.iter().map(|r| r.population).sum()
    }

    /// The p5 2.2 validation: every number finite, ranges, at least one region, unique ids.
    /// Each error names its field; an empty list means valid.
    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        let mut num = |name: String, v: f64, ok: bool| {
            if !v.is_finite() {
                e.push(format!("{name}: not finite"));
            } else if !ok {
                e.push(format!("{name}: out of range ({v})"));
            }
        };
        num("radius_km".into(), self.radius_km, self.radius_km > 0.0);
        num("g".into(), self.g, self.g > 0.0);
        num(
            "ocean_fraction".into(),
            self.ocean_fraction,
            (0.0..=1.0).contains(&self.ocean_fraction),
        );
        num(
            "ocean_depth_m".into(),
            self.ocean_depth_m,
            self.ocean_depth_m >= 0.0,
        );
        num(
            "star.activity".into(),
            self.star.activity,
            self.star.activity >= 0.0,
        );
        num(
            "star.flux_w_m2".into(),
            self.star.flux_w_m2,
            self.star.flux_w_m2 >= 0.0,
        );
        num(
            "star.albedo".into(),
            self.star.albedo,
            (0.0..=1.0).contains(&self.star.albedo),
        );
        num(
            "glacial_sensitivity".into(),
            self.glacial_sensitivity,
            self.glacial_sensitivity >= 0.0,
        );
        for (k, v) in [
            ("pressure_bar", self.pressure_bar),
            ("o2_bar", self.o2_bar),
            ("co2_bar", self.co2_bar),
            ("volcanism_index", self.volcanism_index),
        ] {
            num(k.into(), v, v >= 0.0);
        }
        for (k, v) in [
            ("r_dry", self.r_dry),
            ("cp_j_kg_k", self.cp_j_kg_k),
            ("heat_flow_w_m2", self.heat_flow_w_m2),
            ("orbital_speed_kms", self.orbital_speed_kms),
            ("a_au", self.a_au),
        ] {
            num(k.into(), v, v > 0.0);
        }
        for b in &self.boundaries {
            for (k, v, ok) in [
                ("a.lat", b.a.0, b.a.0.abs() <= 90.0),
                ("a.lon", b.a.1, true),
                ("b.lat", b.b.0, b.b.0.abs() <= 90.0),
                ("b.lon", b.b.1, true),
                ("rate_mm_yr", b.rate_mm_yr, b.rate_mm_yr >= 0.0),
            ] {
                num(format!("boundaries.{}.{k}", b.id), v, ok);
            }
        }
        for v in &self.volcanoes {
            num(
                format!("volcanoes.{}.lat", v.id),
                v.lat,
                v.lat.abs() <= 90.0,
            );
            num(format!("volcanoes.{}.lon", v.id), v.lon, true);
        }
        for r in &self.regions {
            for (k, x, ok) in [
                ("lat", r.lat, r.lat.abs() <= 90.0),
                ("lon", r.lon, true),
                ("population", r.population, r.population >= 0.0),
                ("radius_km", r.radius_km, r.radius_km > 0.0),
                ("elev_m", r.elev_m, true),
                ("coast_km", r.coast_km, r.coast_km >= 0.0),
                ("storage_years", r.storage_years, r.storage_years >= 0.0),
            ] {
                num(format!("regions.{}.{k}", r.id), x, ok);
            }
        }
        if self.regions.is_empty() {
            e.push("regions: at least one region".into());
        }
        let mut ids: Vec<&str> = self.regions.iter().map(|r| r.id.as_str()).collect();
        ids.sort_unstable();
        for w in ids.windows(2) {
            if w[0] == w[1] {
                e.push(format!("regions: duplicate id {}", w[0]));
            }
        }
        e
    }
}

/// [NEW] Hop distance of every cell to the nearest sea cell (multi-source BFS over the grid);
/// `u32::MAX` when the planet has no sea.
fn sea_hops(p: &Planet) -> Vec<u32> {
    let sea = p.columns.sea.as_slice();
    let n = sea.len();
    let mut d = vec![u32::MAX; n];
    let mut q = std::collections::VecDeque::new();
    for (i, s) in sea.iter().enumerate() {
        if *s {
            d[i] = 0;
            q.push_back(i as u32);
        }
    }
    while let Some(i) = q.pop_front() {
        let next = d[i as usize] + 1;
        for j in p.neighbors(i) {
            if d[*j as usize] == u32::MAX {
                d[*j as usize] = next;
                q.push_back(*j);
            }
        }
    }
    d
}

/// The id of the cataclysm region of a landmass (the id [`landmass_regions`] gives it).
fn landmass_region_id(land: u32) -> String {
    format!("r{land}")
}

/// The id of the cataclysm region of the landmass a planet cell belongs to; None for a sea cell or
/// an id out of the grid. The region may be missing from [`landmass_regions`] (only the
/// `MAX_REGIONS` largest landmasses are listed).
pub fn cell_region_id(p: &Planet, cell: u32) -> Option<String> {
    let land = *p.columns.land_id.as_slice().get(cell as usize)?;
    u32::try_from(land).ok().map(landmass_region_id)
}

/// [NEW] Regions from the landmasses (largest first, at most [`MAX_REGIONS`], ids "r<landmass id>"):
/// area-weighted centroid, disc radius sqrt(area / pi), mean land elevation, mean distance to the
/// coast (BFS hops x mean cell spacing), population 0, default storage. A planet with no land
/// gets one default region at (0, 0) so the input always validates.
pub fn landmass_regions(p: &Planet) -> Vec<CataclysmRegion> {
    let g = p.grid();
    let c = &p.columns;
    let spacing_km = math::sqrt(
        4.0 * std::f64::consts::PI * p.body.radius_km * p.body.radius_km / g.n.max(1) as f64,
    );
    let hops = sea_hops(p);
    let mut lands: Vec<_> = p
        .continents
        .iter()
        .filter(|l| !l.cells.is_empty())
        .collect();
    lands.sort_by(|a, b| b.area_km2.total_cmp(&a.area_km2).then(a.id.cmp(&b.id)));
    lands.truncate(MAX_REGIONS);
    let mut out: Vec<CataclysmRegion> = lands
        .into_iter()
        .map(|l| {
            let (mut v, mut w, mut elev, mut coast) = ([0.0f64; 3], 0.0, 0.0, 0.0);
            for &i in &l.cells {
                let (i, f) = (i as usize, g.frac[i as usize]);
                for k in 0..3 {
                    v[k] += f * g.xyz[i][k];
                }
                w += f;
                elev += f * c.elev_m.as_slice()[i].max(0.0);
                let h = hops[i];
                coast += f * if h == u32::MAX {
                    REGION_COAST_KM
                } else {
                    (f64::from(h) - 0.5).max(0.0) * spacing_km
                };
            }
            let norm = math::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
            let (lat, lon) = if norm > 1e-12 {
                (
                    math::to_deg(math::asin((v[2] / norm).clamp(-1.0, 1.0))),
                    math::to_deg(math::atan2(v[1], v[0])),
                )
            } else {
                let i = l.cells[0] as usize;
                (g.lat[i], g.lon[i])
            };
            let w = w.max(1e-300);
            CataclysmRegion {
                id: landmass_region_id(l.id),
                lat,
                lon,
                population: 0.0,
                radius_km: math::sqrt(l.area_km2.max(0.0) / std::f64::consts::PI)
                    .clamp(REGION_RADIUS_RANGE.0, REGION_RADIUS_RANGE.1),
                elev_m: elev / w,
                coast_km: coast / w,
                storage_years: REGION_STORAGE_YEARS,
            }
        })
        .collect();
    if out.is_empty() {
        out.push(CataclysmRegion {
            id: "r0".into(),
            lat: 0.0,
            lon: 0.0,
            population: 0.0,
            radius_km: REGION_RADIUS_KM,
            elev_m: REGION_ELEV_M,
            coast_km: REGION_COAST_KM,
            storage_years: REGION_STORAGE_YEARS,
        });
    }
    out
}

/// Volcano column value from which a cell is listed wherever it lies (an arc cell on land always is), and from which it is a caldera. \[unverified\]
pub const VOLCANO_LISTED: f64 = 0.5;
pub const VOLCANO_CALDERA: f64 = 0.9;

/// \[A\] Cold of the summers for each W/m2 of their light that is missing, K; cold of a planet for a whole surface of new white ice, K;
/// the most that the gas cools which the cold sea takes out of the air, K, and the new ice, a share of the surface, that takes half
/// of it; and rounds until all agree.
const ICE_LIGHT_COOLS: f64 = 0.5;
const ICE_COOLS_K: f64 = 35.0;
const GAS_COOLS_K: f64 = 8.0;
const ICE_HALF_GAS: f64 = 0.03;
const ICE_ROUNDS: usize = 10;
/// Cold of the last cold time of the Earth, K, as `we-hazards` counts it (`GLACIAL_MAX_K`).
const COLD_TIME_OF_EARTH_K: f64 = 6.5;
/// Latitude whose summer decides over the ice, degrees, and the years looked at with their step.
const ICE_LATITUDE_DEG: f64 = 65.0;
const ICE_LOOKS_YR: f64 = 400_000.0;
const ICE_STEP_YR: f64 = 1000.0;
/// \[A\] Years in which a sheet of ice goes two thirds of the way to where its light would have it.
const ICE_FOLLOWS_YR: f64 = 10_000.0;
/// \[A\] Years a sheet needs to gather until it breaks down by its own weight at the pull of the Earth, 3 km of ice at 3 cm
/// a year; a stronger pull flattens it sooner. Half of the whole swing is that.
const ICE_GATHERS_YR: f64 = 100_000.0;
const ICE_OWN_SHARE: f64 = 0.5;
const STANDARD_GRAVITY: f64 = 9.80665;

/// [NEW] Relative speed of two plates at the unit point `r` of a planet of radius `radius_km`,
/// mm/yr: |(w_a - w_b) x r| R.
pub fn relative_rate_mm_yr(wa: [f64; 3], wb: [f64; 3], r: [f64; 3], radius_km: f64) -> f64 {
    let d = [wa[0] - wb[0], wa[1] - wb[1], wa[2] - wb[2]];
    let x = [
        d[1] * r[2] - d[2] * r[1],
        d[2] * r[0] - d[0] * r[2],
        d[0] * r[1] - d[1] * r[0],
    ];
    math::sqrt(x[0] * x[0] + x[1] * x[1] + x[2] * x[2]) * radius_km * 1.0e6
}

/// \[NEW\] The border of the plates in cell `i`: how fast they pass each other there, mm/yr, and how many km of border the
/// cell stands for (each side of a border counts half of it). None: no other plate touches the cell, or nothing moves.
pub fn plate_border(p: &Planet, i: usize) -> Option<(f64, f64)> {
    let g = p.grid();
    let plates = p.columns.plate.as_slice();
    let own = p.plate_euler(plates[i])?;
    let (mut rate, mut n) = (0.0, 0.0);
    for k in p.neighbors(i as u32) {
        let other = plates[*k as usize];
        if other == plates[i] {
            continue;
        }
        if let Some(w) = p.plate_euler(other) {
            rate += relative_rate_mm_yr(own, w, g.xyz[i], p.body.radius_km);
            n += 1.0;
        }
    }
    // Cells are hexagons: two of the six neighbours of a cell on a straight border lie beyond it.
    let step_km = math::sqrt(2.0 / math::sqrt(3.0) * g.frac[i] * p.body.area_km2);
    (n > 0.0).then(|| (rate / n, n * step_km / 4.0))
}

fn boundary_kind(b: Boundary) -> Option<CataclysmBoundaryKind> {
    match b {
        Boundary::None => None,
        Boundary::Collision => Some(CataclysmBoundaryKind::Collision),
        Boundary::Subduction | Boundary::IslandArc => Some(CataclysmBoundaryKind::Subduction),
        Boundary::Ridge | Boundary::Rift => Some(CataclysmBoundaryKind::Ridge),
        Boundary::Transform => Some(CataclysmBoundaryKind::Transform),
    }
}

impl PlanetModel {
    /// Resolve the genesis biosphere (the planet's vents travel in `conditions`) and the animals beside it: those of the
    /// tree of the planet's own life. Where the Earth preset gives the human, it gives the beasts and the
    /// plants of the Earth too.
    pub fn with_life(
        &mut self,
        life: &LifeService,
        spec: &GenesisSpec,
        year: f64,
    ) -> CosmosResult<()> {
        let bio = life.genesis_biosphere(&self.conditions, spec, year)?;
        (self.animals, self.plants) = if bio.has_human() {
            let beasts = we_contracts::animals::table().given.clone();
            (beasts, we_contracts::plants::given().clone())
        } else {
            let of = &self.conditions;
            (life.animals(of, year), life.plants(of, year))
        };
        self.biosphere = Some(bio);
        Ok(())
    }

    /// The audit record to log at first materialization.
    pub fn materialized(&self) -> PlanetMaterialized {
        PlanetMaterialized {
            planet: self.refs.clone(),
            model_version: we_planet::MODEL_VERSION,
            fingerprints: self.fingerprints,
        }
    }

    /// Compare a logged record with this model: a differing fingerprint is model drift, a hard error.
    pub fn verify(&self, rec: &PlanetMaterialized) -> CosmosResult<()> {
        let f = (&rec.fingerprints, &self.fingerprints);
        if rec.planet != self.refs
            || rec.model_version != we_planet::MODEL_VERSION
            || f.0.planet != f.1.planet
        {
            return Err(CosmosError::Drift { what: "planet" });
        }
        if f.0.sky != f.1.sky {
            return Err(CosmosError::Drift { what: "sky" });
        }
        if f.0.orbits != f.1.orbits {
            return Err(CosmosError::Drift { what: "orbits" });
        }
        if f.0.weather != f.1.weather {
            return Err(CosmosError::Drift { what: "weather" });
        }
        if f.0.model != f.1.model {
            return Err(CosmosError::Drift { what: "model" });
        }
        Ok(())
    }

    /// Cosmic year of a world year offset from the snapshot (stars and hazards take cosmic years).
    pub fn cosmic_year(&self, years_since_snapshot: f64) -> f64 {
        self.window.snapshot + years_since_snapshot
    }

    /// The cross-model numbers that must agree; an empty list means the model is consistent.
    pub fn consistency(&self) -> Vec<String> {
        let mut out = Vec::new();
        fn near(out: &mut Vec<String>, what: &str, a: f64, b: f64, tol: f64) {
            if !(a.is_finite() && b.is_finite())
                || (a - b).abs() > tol * a.abs().max(b.abs()).max(1e-12)
            {
                out.push(format!("{what}: {a} vs {b}"));
            }
        }
        let (star, body) = (&self.planet.star, &self.planet.body);
        let spec = &self.sky.spec;
        near(
            &mut out,
            "star mass (orbits, planet)",
            self.system.star.mass_msun,
            star.pull_sun(),
            1e-6,
        );
        near(
            &mut out,
            "star luminosity (orbits, host)",
            self.system.star.luminosity_lsun,
            self.star.central_lsun(),
            1e-6,
        );
        near(
            &mut out,
            "star luminosity (host, planet)",
            self.star.light_at(body.a_au),
            star.luminosity_sun,
            1e-6,
        );
        if self.origin != Origin::Earth {
            near(
                &mut out,
                "star mass (sky, planet)",
                spec.star.mass_sun.unwrap_or(f64::NAN),
                star.pull_sun(),
                1e-9,
            );
            near(
                &mut out,
                "star luminosity (sky, planet)",
                spec.star.luminosity_sun.unwrap_or(f64::NAN),
                star.luminosity_sun,
                1e-9,
            );
            near(
                &mut out,
                "planet mass (sky, planet)",
                spec.planet.mass_earth.unwrap_or(f64::NAN),
                body.mass_earth,
                1e-9,
            );
        }
        near(
            &mut out,
            "orbit a (sky, planet)",
            self.sky.orbit.a_m / we_sky::consts::AU,
            body.a_au,
            1e-4,
        );
        near(
            &mut out,
            "eccentricity (sky, planet)",
            self.sky.orbit.e + 1.0,
            body.eccentricity + 1.0,
            1e-6,
        );
        near(
            &mut out,
            "year (sky, planet)",
            self.sky.orbit.period_s / 86_400.0,
            body.year_days,
            2e-3,
        );
        near(
            &mut out,
            "gravity (sky, planet)",
            self.sky.planet.gravity,
            body.gravity_ms2,
            2e-2,
        );
        if let Ok(home) = self.system.planet(&self.system.home) {
            near(
                &mut out,
                "orbit a (orbits, planet)",
                home.a_au,
                body.a_au,
                1e-4,
            );
            near(
                &mut out,
                "planet mass (orbits, planet)",
                home.mass_kg / oc::MEARTH_KG,
                body.mass_earth,
                1e-3,
            );
        } else {
            out.push("the orbit system has no home planet".to_string());
        }
        match (self.sky.spin.solar_day_s, body.solar_day_h) {
            (Some(s), Some(h)) => near(&mut out, "solar day (sky, planet)", s / 3600.0, h, 5e-3),
            (None, None) => {}
            (s, h) => out.push(format!("lock state: sky day {s:?}, planet day {h:?}")),
        }
        near(
            &mut out,
            "obliquity (sky, planet)",
            math::to_deg(self.sky.planet.obliquity_rad) + 1.0,
            body.obliquity_deg + 1.0,
            1e-6,
        );
        let turn = (math::to_deg(self.sky.orbit.varpi) - body.perihelion_deg).rem_euclid(360.0);
        near(
            &mut out,
            "perihelion (sky, planet)",
            1.0 + turn.min(360.0 - turn),
            1.0,
            1e-6,
        );
        let home_moons = self
            .system
            .moons
            .iter()
            .filter(|m| m.parent == self.system.home)
            .count();
        if body.moons.len() > self.sky.moons.len()
            || (self.origin != Origin::Earth && home_moons < body.moons.len())
        {
            out.push(format!(
                "moons: planet {}, sky {}, orbits {home_moons}",
                body.moons.len(),
                self.sky.moons.len()
            ));
        }
        for m in &body.moons {
            if !self.sky.moons.iter().any(|s| {
                (s.a_m / 1000.0 - m.distance_km).abs() <= 1e-6 * m.distance_km
                    && (s.mass_ratio - m.mass_ratio).abs() <= 1e-9
            }) {
                out.push(format!(
                    "planet moon at {} km has no sky twin",
                    m.distance_km
                ));
            }
        }
        let wp = self.weather.planet();
        near(
            &mut out,
            "year (weather, sky)",
            wp.year_h,
            self.sky.orbit.period_s / 3600.0,
            1e-9,
        );
        if wp.tidally_locked != self.sky.spin.solar_day_s.is_none() {
            out.push("lock state: weather and sky differ".to_string());
        }
        near(
            &mut out,
            "pressure (weather, planet)",
            wp.pressure_bar + 1.0,
            self.planet.atmosphere.pressure_bar + 1.0,
            1e-12,
        );
        near(
            &mut out,
            "day (conditions, planet)",
            self.conditions.solar_day_h,
            body.solar_day_h.unwrap_or(body.rotation_h),
            1e-12,
        );
        if self.conditions.fingerprint != self.fingerprints.planet {
            out.push("conditions carry another planet fingerprint".to_string());
        }
        out
    }

    /// Impacts a year on the whole planet of bodies larger than `d_km` km, by the orbits of its own system
    /// (`we_astro::orbits::impacts`), at a world year offset from the snapshot.
    pub fn impacts_per_year(&self, d_km: f64, years_since_snapshot: f64) -> CosmosResult<f64> {
        Ok(orbits::impacts::total_impact_rate(
            &self.system,
            &self.system.home,
            d_km,
            self.cosmic_year(years_since_snapshot),
        )?)
    }

    /// Area-weighted mean depth of the sea below the sea level, m; None on a planet without a sea.
    pub fn sea_mean_depth_m(&self) -> Option<f64> {
        let c = &self.planet.columns;
        let (mut sea_w, mut depth_w) = (0.0, 0.0);
        for ((frac, sea), elev) in self
            .planet
            .grid()
            .frac
            .iter()
            .zip(c.sea.as_slice())
            .zip(c.elev_m.as_slice())
        {
            if *sea {
                sea_w += frac;
                depth_w += frac * (-elev).max(0.0);
            }
        }
        (sea_w > 0.0).then(|| depth_w / sea_w)
    }

    /// \[NEW\] How much colder a cold time is, K, when the light of the summers swings by `light_w_m2`: the ice that comes over the
    /// land by the snow balance of the map ([`we_planet::ice`]) gives light back and takes gas out of the air, and that cold
    /// brings more ice, until there is no more land for it.
    fn cold_time_k(&self, light_w_m2: f64) -> f64 {
        let summer_k = ICE_LIGHT_COOLS * light_w_m2;
        let now = self.planet.land_ice_share(Colder::default());
        let mut mean_k = 0.0;
        for _ in 0..ICE_ROUNDS {
            let ice = self.planet.land_ice_share(Colder { mean_k, summer_k });
            let grew = (ice - now).max(0.0);
            let next = ICE_COOLS_K * grew + GAS_COOLS_K * grew / (grew + ICE_HALF_GAS);
            if (next - mean_k).abs() < 0.05 {
                return next;
            }
            mean_k = next;
        }
        mean_k
    }

    /// \[NEW\] How the ice of the land swings: with the tilt and the turning of the axis of this planet, as its neighbours,
    /// its moons and its star pull it (`we_astro::orbits::secular`), and with the ice itself, which gathers for long and
    /// then breaks down in step with the stretching of the orbit. The first number is how far it answers, the Earth = 1:
    /// by how much colder its cold times are ([`Self::cold_time_k`]).
    pub fn ice_swings(&self) -> (f64, Vec<CataclysmSwing>) {
        let still = (0.0, Vec::new());
        // Ice grows of snow, and snow comes from a sea.
        if self.sea_mean_depth_m().is_none() {
            return still;
        }
        let (Ok(cycles), Ok(light)) = (
            self.system.cycle_periods(4),
            self.system
                .forcing_series(0.0, ICE_LOOKS_YR, ICE_STEP_YR, ICE_LATITUDE_DEG),
        ) else {
            return still;
        };
        let n = light.len().max(1) as f64;
        let mean = light.iter().map(|x| x.summer_insolation_w_m2).sum::<f64>() / n;
        let mut swings = Vec::new();
        for period_yr in [cycles.obliquity_yr.first(), cycles.precession_yr.first()]
            .into_iter()
            .flatten()
            .copied()
        {
            let w = std::f64::consts::TAU / period_yr;
            let (mut up, mut on) = (0.0, 0.0);
            for x in &light {
                let q = 2.0 / n * (x.summer_insolation_w_m2 - mean);
                up += q * math::cos(w * x.t_yr);
                on += q * math::sin(w * x.t_yr);
            }
            // Ice follows the light late, and a quick swing less than a slow one.
            let late = w * ICE_FOLLOWS_YR;
            swings.push(CataclysmSwing {
                period_yr,
                weight: math::hypot(up, on) / math::sqrt(1.0 + late * late),
                phase: -math::atan2(on, up) - math::atan(late) - std::f64::consts::FRAC_PI_2,
            });
        }
        let all: f64 = swings.iter().map(|s| s.weight).sum();
        if !(all > 0.0) {
            return still;
        }
        for s in &mut swings {
            s.weight *= (1.0 - ICE_OWN_SHARE) / all;
        }
        let own = ICE_GATHERS_YR * STANDARD_GRAVITY / self.planet.body.gravity_ms2;
        let far = |p: f64| math::ln(p / own).abs();
        let period_yr = (cycles.eccentricity_yr.iter().copied())
            .filter(|p| far(*p) < std::f64::consts::LN_2)
            .min_by(|a, b| far(*a).total_cmp(&far(*b)))
            .unwrap_or(own);
        // The map of the planet is that of a warm time.
        swings.insert(
            0,
            CataclysmSwing {
                period_yr,
                weight: ICE_OWN_SHARE,
                phase: -std::f64::consts::FRAC_PI_2,
            },
        );
        let answers = self.cold_time_k(all) / COLD_TIME_OF_EARTH_K;
        if !(answers > 0.0) {
            return still;
        }
        (answers, swings)
    }

    /// Planet -> cataclysm planet input (critic C1). `years_since_snapshot` picks the star's
    /// activity epoch.
    pub fn cataclysm_planet(&self, years_since_snapshot: f64) -> CataclysmPlanet {
        let p = &self.planet;
        let g = p.grid();
        let c = &p.columns;
        let n = g.n;
        let sea_w: f64 = g
            .frac
            .iter()
            .zip(c.sea.as_slice())
            .take(n)
            .filter(|(_, sea)| **sea)
            .map(|(frac, _)| *frac)
            .sum();
        let t = self.cosmic_year(years_since_snapshot);
        let sun_rate = HostStar::sun().flare_rate_per_yr(t_now()).unwrap_or(0.0);
        let rate = self
            .host
            .flare_rate_per_yr(t.max(self.host.birth_yr))
            .unwrap_or(0.0);
        let activity = if sun_rate > 0.0 {
            (rate / sun_rate).clamp(0.0, 1.0e4)
        } else {
            1.0
        };
        let mut boundaries = Vec::new();
        for i in 0..n {
            let Some(kind) = boundary_kind(c.boundary.as_slice()[i]) else {
                continue;
            };
            // The speed of a border is that of its plates; without plates there is none.
            let Some((rate, length_km)) = plate_border(p, i) else {
                continue;
            };
            // One segment per boundary cell, to the next cell of the same kind: its first higher-indexed neighbour, at the
            // end of a border any other, and a lone cell points at its first neighbour.
            let near = p.neighbors(i as u32);
            let same = |j: &u32| boundary_kind(c.boundary.as_slice()[*j as usize]) == Some(kind);
            let Some(j) = near
                .iter()
                .find(|j| **j as usize > i && same(j))
                .or_else(|| near.iter().find(|j| same(j)))
                .or(near.first())
                .copied()
            else {
                continue;
            };
            boundaries.push(CataclysmBoundary {
                id: format!("b{i}"),
                kind,
                a: (g.lat[i], g.lon[i]),
                b: (g.lat[j as usize], g.lon[j as usize]),
                rate_mm_yr: rate,
                length_km,
            });
        }
        // Every place that can erupt: the rate is that of the planet, the list only says where.
        let arc = |i: usize| {
            matches!(
                c.boundary.as_slice()[i],
                Boundary::Subduction | Boundary::IslandArc
            ) && !c.sea.as_slice()[i]
        };
        let mut hot: Vec<(f64, usize)> = (0..n)
            .map(|i| (c.volcano.as_slice()[i], i))
            .filter(|(v, i)| *v >= VOLCANO_LISTED || arc(*i))
            .collect();
        hot.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let volcanoes = hot
            .into_iter()
            .map(|(v, i)| CataclysmVolcano {
                id: format!("v{i}"),
                caldera: v >= VOLCANO_CALDERA,
                lat: g.lat[i],
                lon: g.lon[i],
            })
            .collect();
        let (glacial_sensitivity, ice_swings) = self.ice_swings();
        CataclysmPlanet {
            radius_km: p.body.radius_km,
            g: p.body.gravity_ms2,
            ocean_fraction: sea_w.clamp(0.0, 1.0),
            ocean_depth_m: self.sea_mean_depth_m().unwrap_or(0.0),
            star: CataclysmStar {
                activity,
                flux_w_m2: self.sky.mean_flux_w_m2(),
                albedo: p.atmosphere.albedo,
            },
            glacial_sensitivity,
            ice_swings,
            pressure_bar: p.atmosphere.pressure_bar,
            o2_bar: p.atmosphere.partial(Gas::O2).min(p.atmosphere.pressure_bar),
            co2_bar: p
                .atmosphere
                .partial(Gas::CO2)
                .min(p.atmosphere.pressure_bar),
            r_dry: p.atmosphere.gas_constant(),
            cp_j_kg_k: p.atmosphere.heat_capacity(),
            orbital_speed_kms: std::f64::consts::TAU * self.sky.orbit.a_m
                / self.sky.orbit.period_s
                / 1000.0,
            a_au: p.body.a_au,
            volcanism_index: p.interior.volcanism_index,
            heat_flow_w_m2: p.interior.heat_flow_w_m2,
            boundaries,
            volcanoes,
            regions: landmass_regions(p),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::CosmosConfig;
    use we_contracts::genesis::PlanetPreset;

    fn svc() -> PlanetCosmosService {
        PlanetCosmosService::new(CosmosConfig {
            subdiv: 2,
            planet_cache: 2,
            card_cache: 64,
            ..CosmosConfig::default()
        })
        .unwrap()
    }

    /// The first of a few seeds whose genesis world assembles.
    fn first_model(cosmos: &PlanetCosmosService, spec: &GenesisSpec) -> PlanetModel {
        let mut passed = Vec::new();
        for s in 0..16u64 {
            let r = cosmos.try_genesis_world(WorldSeed(s), spec).unwrap();
            match assemble(cosmos, &r) {
                Ok(m) => return m,
                Err(e) => passed.push(format!("seed {s}: {e}")),
            }
        }
        panic!("no such genesis world among the seeds: {passed:?}");
    }

    /// A world at the default age is found within a few hundred attempts, so as many show whether a young star could have one.
    #[test]
    fn a_star_too_young_for_plants_gives_no_world() {
        for seed in [0, 1] {
            let path = crate::address::first_path(WorldSeed(seed));
            let galaxy =
                crate::address::galaxy(WorldSeed(seed), [path[0], path[1], path[2]]).unwrap();
            let r = crate::chain::chart_search(WorldSeed(seed), &path, galaxy.history, 0.8, 600);
            assert!(r.is_err(), "seed {seed}: {r:?}");
        }
    }

    /// The same through the service and with the whole search: one of the slow list.
    #[test]
    fn a_service_refuses_a_star_too_young_for_plants() {
        let cosmos = svc();
        let young = GenesisSpec {
            planet_preset: PlanetPreset::Random { host_age_gyr: 0.8 },
            ..GenesisSpec::default()
        };
        let r = cosmos.try_genesis_world(WorldSeed(0), &young);
        assert!(r.and_then(|r| assemble(&cosmos, &r)).is_err());
    }

    #[test]
    fn with_life_hands_on_a_refusal_and_sets_no_biosphere() {
        let (cosmos, spec) = (svc(), GenesisSpec::default());
        let life = LifeService::new();
        let mut m = first_model(&cosmos, &spec);
        let year = m.window.snapshot;
        assert!(matches!(
            m.with_life(&life, &spec, f64::NAN),
            Err(CosmosError::Life(_))
        ));
        assert!(m.biosphere.is_none());
        let age = std::mem::replace(&mut m.conditions.star_age_gyr, f64::NAN);
        let refused = m.with_life(&life, &spec, year).unwrap_err();
        assert!(refused.to_string().contains("star_age_gyr"), "{refused}");
        assert!(m.biosphere.is_none());
        // The same model with its own age and year gets its biosphere.
        m.conditions.star_age_gyr = age;
        m.with_life(&life, &spec, year).unwrap();
        assert!(m.biosphere.is_some());
    }

    #[test]
    fn the_cataclysm_planet_takes_its_numbers_from_the_planet() {
        let cosmos = svc();
        let earth = GenesisSpec {
            planet_preset: PlanetPreset::Earth,
            ..GenesisSpec::default()
        };
        let e = first_model(&cosmos, &earth);
        let o = first_model(&cosmos, &GenesisSpec::default());
        for m in [&e, &o] {
            let (c, p) = (m.cataclysm_planet(0.0), &m.planet);
            assert_eq!(
                (c.pressure_bar, c.r_dry, c.cp_j_kg_k),
                (
                    p.atmosphere.pressure_bar,
                    p.atmosphere.gas_constant(),
                    p.atmosphere.heat_capacity()
                )
            );
            assert_eq!(
                (c.co2_bar, c.a_au, c.volcanism_index),
                (
                    p.atmosphere.partial(Gas::CO2),
                    p.body.a_au,
                    p.interior.volcanism_index
                )
            );
            assert_eq!(c.ocean_depth_m, m.sea_mean_depth_m().unwrap_or(0.0));
            // Every segment moves at the speed of the planet's own plates.
            let g = p.grid();
            for b in &c.boundaries {
                let i: usize = b.id[1..].parse().unwrap();
                let (rate, km) = plate_border(p, i).expect("a second plate");
                assert_eq!((b.rate_mm_yr, b.length_km), (rate, km), "{}", b.id);
                // Half of the border on this side, at most all round the cell.
                let across = math::sqrt(g.frac[i] * p.body.area_km2);
                assert!(
                    rate > 0.0 && km > 0.2 * across && km < 2.0 * across,
                    "{}",
                    b.id
                );
            }
        }
        let (ce, co) = (e.cataclysm_planet(0.0), o.cataclysm_planet(0.0));
        assert!(!ce.boundaries.is_empty(), "an Earth has moving plates");
        assert!(
            (ce.orbital_speed_kms - 29.78).abs() < 0.05,
            "{}",
            ce.orbital_speed_kms
        );
        // The ice of the Earth swings with its tilt (41 000 years), its axis (19 to 24 thousand) and by itself.
        let s = &ce.ice_swings;
        assert!(
            (0.2..=2.0).contains(&ce.glacial_sensitivity),
            "{}",
            ce.glacial_sensitivity
        );
        assert!((s[1].period_yr / 41_000.0 - 1.0).abs() < 0.1, "{s:?}");
        assert!((18_000.0..=25_000.0).contains(&s[2].period_yr), "{s:?}");
        assert!(
            (s.iter().map(|x| x.weight).sum::<f64>() - 1.0).abs() < 1e-9,
            "{s:?}"
        );
        assert_ne!(ce.pressure_bar, co.pressure_bar);
        assert_ne!(
            e.weather.planet().lapse_k_per_km,
            o.weather.planet().lapse_k_per_km
        );
    }

    #[test]
    fn every_volcano_beside_a_town_can_erupt() {
        let cosmos = svc();
        let earth = GenesisSpec {
            planet_preset: PlanetPreset::Earth,
            ..GenesisSpec::default()
        };
        let m = first_model(&cosmos, &earth);
        let listed = m.cataclysm_planet(0.0).volcanoes;
        let ids: std::collections::BTreeSet<&str> = listed.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids.len(), listed.len(), "no cell is listed twice");
        let c = &m.planet.columns;
        let mut arcs = 0;
        for (i, b) in c.boundary.as_slice().iter().enumerate() {
            let arc =
                matches!(b, Boundary::Subduction | Boundary::IslandArc) && !c.sea.as_slice()[i];
            if arc || c.volcano.as_slice()[i] >= VOLCANO_LISTED {
                assert!(
                    ids.contains(format!("v{i}").as_str()),
                    "cell {i} is not listed"
                );
                arcs += usize::from(arc);
            }
        }
        assert!(arcs > 0, "an Earth has volcanic arcs on land");
    }

    #[test]
    fn cataclysm_validation_catches_bad_inputs() {
        let r = |id: &str| CataclysmRegion {
            id: id.into(),
            lat: 10.0,
            lon: 20.0,
            population: 5.0,
            radius_km: 500.0,
            elev_m: 100.0,
            coast_km: 200.0,
            storage_years: 0.25,
        };
        let ok = CataclysmPlanet {
            radius_km: 6371.0,
            g: 9.80665,
            ocean_fraction: 0.71,
            ocean_depth_m: 3700.0,
            star: CataclysmStar {
                activity: 1.0,
                flux_w_m2: 1361.0,
                albedo: 0.3,
            },
            glacial_sensitivity: 1.0,
            ice_swings: vec![],
            pressure_bar: 1.0,
            o2_bar: 0.2095,
            co2_bar: 0.0004,
            r_dry: 287.0,
            cp_j_kg_k: 1004.0,
            orbital_speed_kms: 29.78,
            a_au: 1.0,
            volcanism_index: 1.0,
            heat_flow_w_m2: 0.087,
            boundaries: vec![],
            volcanoes: vec![],
            regions: vec![r("a"), r("b")],
        };
        assert!(ok.validate().is_empty());
        assert_eq!(ok.population(), 10.0);
        assert!(!ok.clone().with_regions(vec![]).validate().is_empty());
        assert!(ok
            .clone()
            .with_regions(vec![r("a"), r("a")])
            .validate()
            .iter()
            .any(|e| e.contains("duplicate")));
        let bad = CataclysmPlanet {
            ocean_fraction: f64::NAN,
            regions: vec![CataclysmRegion {
                population: -1.0,
                ..r("a")
            }],
            ..ok.clone()
        };
        let e = bad.validate();
        assert!(
            e.iter().any(|e| e.starts_with("ocean_fraction"))
                && e.iter().any(|e| e.starts_with("regions.a.population")),
            "{e:?}"
        );
        let airless = CataclysmPlanet {
            pressure_bar: 0.0,
            o2_bar: 0.0,
            co2_bar: 0.0,
            ..ok.clone()
        };
        assert!(
            airless.validate().is_empty(),
            "a planet without air is a planet"
        );
        assert!(CataclysmPlanet {
            a_au: 0.0,
            ..ok.clone()
        }
        .validate()
        .iter()
        .any(|e| e.starts_with("a_au")));
        let mut m = ok.clone();
        let mut pop = std::collections::BTreeMap::new();
        pop.insert("a".to_string(), 100.0);
        pop.insert("zz".to_string(), 1.0);
        assert_eq!(m.set_population(&pop), vec!["zz".to_string()]);
        assert_eq!(m.population(), 105.0);
    }

    #[test]
    fn relative_rates_are_earth_like() {
        // Same plate: no motion. Perpendicular 1 deg/Myr on Earth's radius: about 111 mm/yr.
        let w = [0.0, 0.0, math::to_rad(1.0) / 1.0e6];
        assert_eq!(relative_rate_mm_yr(w, w, [1.0, 0.0, 0.0], 6371.0), 0.0);
        let r = relative_rate_mm_yr(w, [0.0; 3], [1.0, 0.0, 0.0], 6371.0);
        assert!((r - 111.19).abs() < 0.1, "{r}");
        // At the pole of rotation the speed vanishes.
        assert!(relative_rate_mm_yr(w, [0.0; 3], [0.0, 0.0, 1.0], 6371.0) < 1e-9);
    }
}
