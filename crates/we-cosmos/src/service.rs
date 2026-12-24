//! The planet service (s02 3.9): planet refs, far cards, life windows, the cheap life filter, the
//! bounded planet cache and `PlanetConditions`; implements the `PlanetCosmos` and `PlanetHandle`
//! ports.

use crate::address::{self, path_from_i64, path_to_i64};
use crate::chain::{self, Resolved};
use crate::error::{CosmosError, CosmosResult};
use crate::habitat::{life_span_with, HabitatOptions, LifeSpan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use we_contracts::genesis::{GenesisSpec, PlanetPreset};
use we_contracts::keys::BiomeKey;
use we_contracts::ports::{PlanetCosmos, PlanetHandle};
use we_contracts::world::{self as cw, CacheInfo, CosmicYear, LifeWindow, PlanetConditions, PlanetRef};
use we_core::canon::Hash128;
use we_core::geo::GeoPoint;
use we_core::id::{CellId, WorldSeed};
use we_core::store::Lru;
use we_planet::{may_have_life, Biome, FarCard, Gas, Planet, PlanetOverrides, SpectralClass, WorldType};

/// Settings of the service.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CosmosConfig {
    /// Grid subdivision of generated planets (2..=7; 5 = 10 242 cells).
    pub subdiv: u8,
    /// Full planets kept (a planet weighs tens of MB at subdivision 5).
    pub planet_cache: usize,
    /// Far cards and conditions kept.
    pub card_cache: usize,
    /// [NEW] Flags of the life window (s02 7.5, 7.6); both off = the Python rules.
    pub habitat: HabitatOptions,
}

impl Default for CosmosConfig {
    fn default() -> CosmosConfig {
        CosmosConfig { subdiv: 5, planet_cache: 8, card_cache: 4096, habitat: HabitatOptions::default() }
    }
}

impl CosmosConfig {
    /// Subdivision levels the planet model accepts.
    pub const SUBDIV_RANGE: (u8, u8) = (2, 7);

    /// Reject a config the planet model or the caches cannot work with.
    pub fn validate(&self) -> CosmosResult<()> {
        let (lo, hi) = Self::SUBDIV_RANGE;
        if !(lo..=hi).contains(&self.subdiv) {
            return Err(CosmosError::BadArg("subdiv must be in 2..=7"));
        }
        if self.planet_cache == 0 {
            return Err(CosmosError::BadArg("planet_cache must be at least 1"));
        }
        if self.card_cache == 0 {
            return Err(CosmosError::BadArg("card_cache must be at least 1"));
        }
        Ok(())
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Lower-case name of a world type.
pub fn world_type_name(w: WorldType) -> &'static str {
    match w {
        WorldType::Hothouse => "hothouse",
        WorldType::Ice => "ice",
        WorldType::Ocean => "ocean",
        WorldType::Desert => "desert",
        WorldType::Terran => "terran",
    }
}

/// Letter of a spectral class.
pub fn spectral_name(c: SpectralClass) -> &'static str {
    match c {
        SpectralClass::M => "M",
        SpectralClass::K => "K",
        SpectralClass::G => "G",
        SpectralClass::F => "F",
        SpectralClass::A => "A",
    }
}

/// Contract key of a biome (the planet model's snake_case name).
pub fn biome_name(b: Biome) -> &'static str {
    match b {
        Biome::Ocean => "ocean",
        Biome::SeaIce => "sea_ice",
        Biome::Lake => "lake",
        Biome::IceSheet => "ice_sheet",
        Biome::Tundra => "tundra",
        Biome::Taiga => "taiga",
        Biome::TemperateForest => "temperate_forest",
        Biome::TemperateRainforest => "temperate_rainforest",
        Biome::Grassland => "grassland",
        Biome::Shrubland => "shrubland",
        Biome::Desert => "desert",
        Biome::Savanna => "savanna",
        Biome::TropicalSeasonalForest => "tropical_seasonal_forest",
        Biome::TropicalRainforest => "tropical_rainforest",
        Biome::Alpine => "alpine",
        Biome::Wetland => "wetland",
        Biome::Barren => "barren",
    }
}

fn biome_key(b: Biome) -> BiomeKey {
    BiomeKey::new(biome_name(b)).unwrap_or_else(|_| unreachable!("biome names are valid keys"))
}

fn geo(lat: f64, lon: f64) -> GeoPoint {
    let lat = if lat.is_finite() { lat.clamp(-90.0, 90.0) } else { 0.0 };
    let lon = if lon.is_finite() { lon } else { 0.0 };
    GeoPoint::new(lat, lon).unwrap_or(GeoPoint { lat_deg: 0.0, lon_deg: 0.0 })
}

fn boundary_of(b: we_planet::Boundary) -> cw::PlateBoundary {
    use we_planet::Boundary as B;
    match b {
        B::None => cw::PlateBoundary::None,
        B::Collision => cw::PlateBoundary::Collision,
        B::Subduction => cw::PlateBoundary::Subduction,
        B::IslandArc => cw::PlateBoundary::IslandArc,
        B::Ridge => cw::PlateBoundary::Ridge,
        B::Rift => cw::PlateBoundary::Rift,
        B::Transform => cw::PlateBoundary::Transform,
    }
}

/// The s04b B.2 columns of a planet (`PlanetHandle::columns`).
pub fn columns_of(planet: &Planet) -> cw::PlanetColumns {
    let c = &planet.columns;
    let res = |r: we_planet::Resource| c.res[r as usize].as_slice().to_vec();
    cw::PlanetColumns {
        area_frac: planet.grid().frac.clone(),
        sea: c.sea.as_slice().to_vec(),
        lake: c.lake.as_slice().iter().map(|x| *x >= 0).collect(),
        ice: c.ice.as_slice().to_vec(),
        river: c.river.as_slice().iter().map(|x| *x >= 0).collect(),
        flow_km3y: c.flow_km3y.as_slice().to_vec(),
        next: c.next.as_slice().iter().map(|x| u32::try_from(*x).ok().map(CellId)).collect(),
        boundary: c.boundary.as_slice().iter().map(|b| boundary_of(*b)).collect(),
        volcano: c.volcano.as_slice().to_vec(),
        fertile_soil: res(we_planet::Resource::FertileSoil),
        fresh_water: res(we_planet::Resource::FreshWater),
        iron: res(we_planet::Resource::Iron),
        copper: res(we_planet::Resource::Copper),
        tin: res(we_planet::Resource::Tin),
        salt: res(we_planet::Resource::Salt),
        coal: res(we_planet::Resource::Coal),
    }
}

/// A generated planet behind the `PlanetHandle` port: the planet, its card (computed once) and
/// its fingerprint.
pub struct SurfaceHandle {
    pub planet: Arc<Planet>,
    pub card: we_planet::PlanetCard,
    pub fingerprint: Hash128,
}

impl std::fmt::Debug for SurfaceHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SurfaceHandle").field("planet_id", &self.card.planet_id).field("fingerprint", &self.fingerprint).finish()
    }
}

impl SurfaceHandle {
    pub fn new(planet: Planet) -> SurfaceHandle {
        let card = planet.card();
        let fingerprint = planet.fingerprint();
        SurfaceHandle { planet: Arc::new(planet), card, fingerprint }
    }
    /// Length of the solar day, h; the rotation period when the planet is tidally locked.
    pub fn solar_day_h(&self) -> f64 {
        self.card.body.solar_day_h.unwrap_or(self.card.body.rotation_h)
    }
}

impl PlanetHandle for SurfaceHandle {
    fn card(&self) -> cw::PlanetCard {
        let (b, a, s) = (&self.card.body, &self.card.atmosphere, &self.card.surface);
        cw::PlanetCard {
            world_type: world_type_name(self.card.world_type).to_string(),
            radius_m: b.radius_km * 1000.0,
            gravity_g: b.gravity_g,
            pressure_bar: a.pressure_bar,
            t_surface_k: a.t_surface_k,
            sea_fraction: s.sea_fraction.clamp(0.0, 1.0),
            land_fraction: s.land_fraction.clamp(0.0, 1.0),
            ice_fraction: s.ice_fraction.clamp(0.0, 1.0),
            cells: s.cells,
            solar_day_h: self.solar_day_h(),
            year_days: b.year_days,
            fingerprint: self.fingerprint,
        }
    }
    fn cell(&self, i: CellId) -> Option<cw::CellInfo> {
        let c = self.planet.cell(i.0).ok()?;
        Some(cw::CellInfo {
            cell: i,
            center: geo(c.lat, c.lon),
            elev_m: c.elev_m,
            is_land: !c.sea,
            biome: biome_key(c.biome),
            t_mean_c: c.t_mean_c,
            precip_mm_y: c.precip_mm,
            neighbors: c.neighbors.iter().map(|n| CellId(*n)).collect(),
        })
    }
    fn nearest(&self, lat: f64, lon: f64) -> CellId {
        let p = geo(lat, lon);
        CellId(self.planet.nearest(p.lat_deg, p.lon_deg))
    }
    fn sample(&self, lat: f64, lon: f64) -> cw::SurfaceSample {
        let at = geo(lat, lon);
        let s = self.planet.sample(at.lat_deg, at.lon_deg);
        let slope = self.planet.gradient(at.lat_deg, at.lon_deg, 1.0).map(|g| g.slope_deg).unwrap_or(0.0);
        let river_q = (s.river && s.river_width_m > 0.0).then(|| self.planet.channel_law().discharge(s.river_width_m));
        cw::SurfaceSample { at, cell: CellId(s.owner), elev_m: s.elev_m, is_land: s.land, biome: biome_key(s.biome), t_mean_c: s.t_mean_c, slope_deg: slope, lake_depth_m: s.lake_depth_m, river_q_m3s: river_q }
    }
    /// `n` is forced odd and into 3..=129; rows run from the north-west corner.
    fn refine(&self, lat: f64, lon: f64, level: cw::RefineLevel, n: u32) -> cw::RefinedPatch {
        let at = geo(lat, lon);
        let n = (n.clamp(3, 129)) | 1;
        let lv = match level {
            cw::RefineLevel::Region => we_planet::RefineLevel::Region,
            cw::RefineLevel::City => we_planet::RefineLevel::City,
            cw::RefineLevel::Street => we_planet::RefineLevel::Street,
        };
        let nn = (n * n) as usize;
        let (mut elev, mut land) = (Vec::with_capacity(nn), Vec::with_capacity(nn));
        match self.planet.refine(at.lat_deg, at.lon_deg, lv, n) {
            Ok(patch) => {
                for row in patch.samples.iter().rev() {
                    for s in row {
                        elev.push(s.s.elev_m);
                        land.push(s.s.land);
                    }
                }
            }
            Err(_) => {
                let s = self.planet.sample(at.lat_deg, at.lon_deg);
                elev.resize(nn, s.elev_m);
                land.resize(nn, s.land);
            }
        }
        cw::RefinedPatch { center: at, level, n, spacing_m: lv.spacing_km() * 1000.0, elev_m: elev, land }
    }
    /// The we-planet columns as they are: grid cell areas, sea / lake / ice / river flags, flow
    /// receivers, plate boundaries, volcanoes and the resource fields.
    fn columns(&self) -> cw::PlanetColumns {
        columns_of(&self.planet)
    }
    fn fingerprint(&self) -> Hash128 {
        self.fingerprint
    }
}

/// The cosmos service. Thread-safe; every answer is a pure function of (seed, path) and of the
/// genesis preset registered for the seed.
pub struct PlanetCosmosService {
    cfg: CosmosConfig,
    presets: Mutex<BTreeMap<WorldSeed, PlanetPreset>>,
    resolved: Mutex<Lru<PlanetRef, Arc<Resolved>>>,
    planets: Mutex<Lru<PlanetRef, Arc<SurfaceHandle>>>,
    conditions: Mutex<Lru<PlanetRef, PlanetConditions>>,
}

impl Default for PlanetCosmosService {
    fn default() -> PlanetCosmosService {
        PlanetCosmosService::new(CosmosConfig::default()).unwrap_or_else(|_| unreachable!("the default config is valid"))
    }
}

impl PlanetCosmosService {
    /// A service with a checked config (see [`CosmosConfig::validate`]): a bad subdivision is
    /// refused here, not as a panic of the infallible port on the first planet.
    pub fn new(cfg: CosmosConfig) -> CosmosResult<PlanetCosmosService> {
        cfg.validate()?;
        Ok(PlanetCosmosService {
            cfg,
            presets: Mutex::new(BTreeMap::new()),
            resolved: Mutex::new(Lru::new(cfg.card_cache)),
            planets: Mutex::new(Lru::new(cfg.planet_cache)),
            conditions: Mutex::new(Lru::new(cfg.card_cache)),
        })
    }

    pub fn config(&self) -> CosmosConfig {
        self.cfg
    }

    /// A checked planet ref: five valid levels.
    pub fn try_planet_ref(&self, seed: WorldSeed, path: [i64; 5]) -> CosmosResult<PlanetRef> {
        let p = path_from_i64(path)?;
        address::validate(seed, &p)?;
        Ok(PlanetRef { seed, path, planet_id: address::planet_id(seed, &p) })
    }

    /// Refs of every planet of a star system.
    pub fn try_planets_of(&self, seed: WorldSeed, system: [i64; 4]) -> CosmosResult<Vec<PlanetRef>> {
        let s = path_from_i64(system)?;
        address::validate(seed, &s)?;
        let first = address::first_path(seed);
        let preset = lock(&self.presets).get(&seed).cloned();
        if chain::preset_charts(preset.as_ref()) && s[..] == first[..4] {
            // The genesis system lists the bodies of its orbit system (chain::preset_slots).
            let g = self.try_planet_ref(seed, path_to_i64(first))?;
            let genesis = self.resolve(&g)?;
            return chain::genesis_slots(seed, &genesis).into_iter().map(|(slot, _)| self.try_planet_ref(seed, [system[0], system[1], system[2], system[3], slot as i64])).collect();
        }
        (0..address::fanout(seed, &s)).map(|i| self.try_planet_ref(seed, [system[0], system[1], system[2], system[3], i as i64])).collect()
    }

    /// The path of a ref, after the forgery check (the id must be the hash of the path).
    pub fn check_ref(&self, r: &PlanetRef) -> CosmosResult<[u64; 5]> {
        let p = path_from_i64(r.path)?;
        if address::planet_id(r.seed, &p) != r.planet_id {
            return Err(CosmosError::ForgedRef);
        }
        Ok(p)
    }

    /// Register the genesis preset of a seed and return the genesis world. The preset decides the
    /// physics of the seed's first world (Earth: the Earth preset; Random: a generated habitable
    /// world; Path: an ordinary planet), so it must be registered before that world is queried:
    /// the engine does it once at genesis and again on load.
    pub fn try_genesis_world(&self, seed: WorldSeed, spec: &GenesisSpec) -> CosmosResult<PlanetRef> {
        let first = address::first_path(seed);
        let r = match &spec.planet_preset {
            PlanetPreset::Path(p) => self.try_planet_ref(seed, *p)?,
            _ => self.try_planet_ref(seed, path_to_i64(first))?,
        };
        let changed = lock(&self.presets).insert(seed, spec.planet_preset.clone()).as_ref() != Some(&spec.planet_preset);
        if changed {
            // Only the first world depends on the preset; dropping every cache is the simple, safe reset.
            lock(&self.resolved).clear();
            lock(&self.planets).clear();
            lock(&self.conditions).clear();
        }
        Ok(r)
    }

    /// The preset in force for a path: the first world of a seed with an Earth or Random genesis
    /// and the other planets of its star system (which share its star, `chain::resolve_sibling`).
    pub fn preset_of(&self, seed: WorldSeed, path: &[u64; 5]) -> Option<PlanetPreset> {
        let p = lock(&self.presets).get(&seed).cloned()?;
        (chain::preset_charts(Some(&p)) && chain::in_first_system(seed, path)).then_some(p)
    }

    /// Star, overrides, far card and sky system of a planet (cached).
    pub fn resolve(&self, r: &PlanetRef) -> CosmosResult<Arc<Resolved>> {
        let path = self.check_ref(r)?;
        if let Some(hit) = lock(&self.resolved).get(r) {
            return Ok(hit.clone());
        }
        let preset = self.preset_of(r.seed, &path);
        let first = address::first_path(r.seed);
        let res = if preset.is_some() && path != first {
            // A sibling of the genesis world: resolve (and cache) the genesis world first.
            let g = self.try_planet_ref(r.seed, path_to_i64(first))?;
            let genesis = self.resolve(&g)?;
            Arc::new(chain::resolve_sibling(r.seed, &path, &genesis)?)
        } else {
            Arc::new(chain::resolve(r.seed, &path, preset.as_ref())?)
        };
        lock(&self.resolved).insert(r.clone(), res.clone());
        Ok(res)
    }

    /// The overrides the planet is generated with (without the subdivision).
    pub fn overrides(&self, r: &PlanetRef) -> CosmosResult<PlanetOverrides> {
        Ok(self.resolve(r)?.overrides.clone())
    }

    /// The far card: star, body, interior and atmosphere without a surface. Equal to the same
    /// parts of the full planet's card.
    pub fn far(&self, r: &PlanetRef) -> CosmosResult<FarCard> {
        Ok(self.resolve(r)?.far.clone())
    }

    /// The life window (no surface needed).
    pub fn life_span(&self, r: &PlanetRef) -> CosmosResult<LifeSpan> {
        let path = self.check_ref(r)?;
        let res = self.resolve(r)?;
        Ok(life_span_with(r.seed, &path, &res.far, res.star.born_yr, res.origin.is_genesis(), self.cfg.habitat))
    }

    /// Cheap filter: false guarantees no life. A planet whose far card is not cached is first
    /// asked through the star-and-body tier of the planet model.
    pub fn try_may_host(&self, r: &PlanetRef) -> CosmosResult<bool> {
        let path = self.check_ref(r)?;
        let cached = lock(&self.resolved).get(r).cloned();
        if let Some(res) = cached {
            return Ok(res.far.atmosphere.life);
        }
        if self.preset_of(r.seed, &path).is_none() {
            let (_, base) = chain::base_overrides(r.seed, &path)?;
            if !may_have_life(r.seed.0, r.planet_id.0, &base)? {
                return Ok(false);
            }
        }
        Ok(self.resolve(r)?.far.atmosphere.life)
    }

    /// The full planet (lazy, LRU-bounded). The same ref gives the same fingerprint in every
    /// service, and the very same `Arc` inside one service while it stays cached.
    pub fn try_planet(&self, r: &PlanetRef) -> CosmosResult<Arc<SurfaceHandle>> {
        self.check_ref(r)?;
        if let Some(hit) = lock(&self.planets).get(r) {
            return Ok(hit.clone());
        }
        let res = self.resolve(r)?;
        let ov = PlanetOverrides { subdiv: Some(self.cfg.subdiv), ..res.overrides.clone() };
        let handle = Arc::new(SurfaceHandle::new(we_planet::generate(r.seed.0, r.planet_id.0, &ov)?));
        lock(&self.planets).insert(r.clone(), handle.clone());
        Ok(handle)
    }

    /// Summary of the real generated planet: the sole source of conditions for life and society.
    pub fn try_conditions(&self, r: &PlanetRef) -> CosmosResult<PlanetConditions> {
        self.check_ref(r)?;
        if let Some(hit) = lock(&self.conditions).get(r) {
            return Ok(hit.clone());
        }
        let handle = self.try_planet(r)?;
        let w = self.life_span(r)?;
        let c = conditions_of(r, &handle, &w);
        lock(&self.conditions).insert(r.clone(), c.clone());
        Ok(c)
    }

    /// The timeline year the physical card corresponds to.
    pub fn try_snapshot_year(&self, r: &PlanetRef) -> CosmosResult<f64> {
        Ok(self.life_span(r)?.snapshot)
    }

    pub fn planets_cached(&self) -> CacheInfo {
        let p = lock(&self.planets);
        CacheInfo { planets: p.len(), limit: p.limit() }
    }
}

/// Build the conditions from the generated planet and its life window.
pub fn conditions_of(r: &PlanetRef, handle: &SurfaceHandle, w: &LifeSpan) -> PlanetConditions {
    let card = &handle.card;
    let (a, b, s) = (&card.atmosphere, &card.body, &card.surface);
    PlanetConditions {
        planet: r.clone(),
        world_type: world_type_name(card.world_type).to_string(),
        star_class: spectral_name(card.star.spectral_class).to_string(),
        star_mass_sun: card.star.mass_sun,
        star_age_gyr: card.star.age_gyr,
        gravity_g: b.gravity_g,
        pressure_bar: a.pressure_bar,
        o2_bar: a.partial(Gas::O2).min(a.pressure_bar),
        t_surface_k: a.t_surface_k,
        sea_fraction: s.sea_fraction.clamp(0.0, 1.0),
        land_fraction: s.land_fraction.clamp(0.0, 1.0),
        ice_fraction: s.ice_fraction.clamp(0.0, 1.0),
        solar_day_h: handle.solar_day_h(),
        year_days: b.year_days,
        has_life: a.life,
        land_plants: a.land_plants,
        biosphere_from: w.biosphere_from.map(CosmicYear),
        minds_from: w.minds_from.map(CosmicYear),
        life_until: w.life_until.map(CosmicYear),
        fingerprint: handle.fingerprint,
    }
}

fn fail(what: &str, e: CosmosError) -> ! {
    panic!("cosmos port: {what}: {e}")
}

/// The infallible port. Bad paths are folded into the tree (each component modulo its fan-out);
/// a forged ref or a planet that cannot be generated is a programming error and panics with the
/// cause. Use the `try_*` methods to handle errors.
impl PlanetCosmos for PlanetCosmosService {
    fn genesis_world(&self, seed: WorldSeed, spec: &GenesisSpec) -> PlanetRef {
        match self.try_genesis_world(seed, spec) {
            Ok(r) => r,
            Err(_) => {
                let folded = match &spec.planet_preset {
                    PlanetPreset::Path(p) => GenesisSpec { planet_preset: PlanetPreset::Path(fold_path(seed, *p)), ..spec.clone() },
                    _ => spec.clone(),
                };
                self.try_genesis_world(seed, &folded).unwrap_or_else(|e| fail("genesis_world", e))
            }
        }
    }
    fn planet_ref(&self, seed: WorldSeed, path: [i64; 5]) -> PlanetRef {
        self.try_planet_ref(seed, fold_path(seed, path)).unwrap_or_else(|e| fail("planet_ref", e))
    }
    fn planets_of(&self, seed: WorldSeed, system: [i64; 4]) -> Vec<PlanetRef> {
        let f = fold_path(seed, [system[0], system[1], system[2], system[3], 0]);
        self.try_planets_of(seed, [f[0], f[1], f[2], f[3]]).unwrap_or_else(|e| fail("planets_of", e))
    }
    fn may_host(&self, r: &PlanetRef) -> bool {
        self.try_may_host(r).unwrap_or_else(|e| fail("may_host", e))
    }
    fn conditions(&self, r: &PlanetRef) -> PlanetConditions {
        self.try_conditions(r).unwrap_or_else(|e| fail("conditions", e))
    }
    fn planet(&self, r: &PlanetRef) -> Arc<dyn PlanetHandle> {
        self.try_planet(r).unwrap_or_else(|e| fail("planet", e))
    }
    fn cache_info(&self) -> CacheInfo {
        self.planets_cached()
    }
    fn snapshot_year(&self, r: &PlanetRef) -> CosmicYear {
        CosmicYear(self.try_snapshot_year(r).unwrap_or_else(|e| fail("snapshot_year", e)))
    }
    fn window(&self, r: &PlanetRef) -> LifeWindow {
        let w = self.life_span(r).unwrap_or_else(|e| fail("window", e));
        LifeWindow { minds_from: w.minds_from.map(CosmicYear), life_until: w.life_until.map(CosmicYear) }
    }
}

/// Fold any signed path into the tree: each component modulo its parent's fan-out.
pub fn fold_path(seed: WorldSeed, path: [i64; 5]) -> [i64; 5] {
    let mut out = [0u64; 5];
    for i in 0..5 {
        let f = address::fanout(seed, &out[..i]).max(1);
        out[i] = (i128::from(path[i]).rem_euclid(i128::from(f))) as u64;
    }
    path_to_i64(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::validate::Record;

    fn svc() -> PlanetCosmosService {
        PlanetCosmosService::new(CosmosConfig { subdiv: 2, planet_cache: 2, card_cache: 4096, ..CosmosConfig::default() }).unwrap()
    }
    const S: WorldSeed = WorldSeed(7);

    fn sample_ref(s: &PlanetCosmosService, seed: WorldSeed, i: i64) -> PlanetRef {
        s.try_planet_ref(seed, [i, i % 100, i % 1000, i * 17, 0]).unwrap()
    }

    #[test]
    fn refs_and_refusals() {
        let s = svc();
        let r = s.try_planet_ref(S, [1, 2, 3, 4, 0]).unwrap();
        assert_eq!(r, s.planet_ref(S, [1, 2, 3, 4, 0]));
        assert!(s.try_planet_ref(S, [1, 2, 3, 100_000_000_000, 0]).is_err(), "star index 1e11");
        assert!(s.try_planet_ref(S, [1, 2, 3, 4, 12]).is_err());
        assert!(s.try_planet_ref(S, [-1, 2, 3, 4, 0]).is_err());
        assert!(s.try_planets_of(S, [1, 2, 3, -4]).is_err());
        let all = s.try_planets_of(S, [1, 2, 3, 4]).unwrap();
        assert_eq!(all.len() as u64, address::fanout(S, &[1, 2, 3, 4]));
        assert!(all.contains(&r));
        let forged = PlanetRef { planet_id: we_core::id::PlanetId(r.planet_id.0 + 1), ..r.clone() };
        assert_eq!(s.far(&forged), Err(CosmosError::ForgedRef));
        assert_eq!(s.try_planet(&forged).err(), Some(CosmosError::ForgedRef));
        assert_eq!(s.try_may_host(&forged), Err(CosmosError::ForgedRef));
        // The port folds bad paths instead of failing.
        let folded = s.planet_ref(S, [-1, 200, 3, 4, 99]);
        assert!(s.check_ref(&folded).is_ok());
    }

    #[test]
    fn cheap_filter_never_loses_life() {
        let fresh = svc();
        let (mut yes, mut no) = (0, 0);
        for i in 0..400 {
            let r = sample_ref(&fresh, WorldSeed(5), i);
            let cheap = svc().try_may_host(&r).unwrap(); // cold: goes through the cheap tier
            let life = fresh.far(&r).unwrap().atmosphere.life;
            assert_eq!(cheap, life, "may_host equals the far card's life flag");
            assert_eq!(fresh.try_may_host(&r).unwrap(), life, "and so does the warm path");
            if life {
                yes += 1;
            } else {
                no += 1;
            }
        }
        assert!(yes > 5 && no > 5, "both values occur: {yes} / {no}");
    }

    #[test]
    fn far_card_equals_the_planet_card() {
        let s = svc();
        for i in 0..6 {
            let r = sample_ref(&s, S, i);
            let far = s.far(&r).unwrap();
            let p = s.try_planet(&r).unwrap();
            assert_eq!(p.planet.far_card(), far);
            assert_eq!((&p.card.star, &p.card.body, &p.card.interior, &p.card.atmosphere), (&far.star, &far.body, &far.interior, &far.atmosphere));
            let c = s.try_conditions(&r).unwrap();
            assert!(c.check().is_ok(), "{:?}", c.errors());
            assert_eq!(serde_json::from_str::<PlanetConditions>(&serde_json::to_string(&c).unwrap()).unwrap(), c);
            assert_eq!(c.fingerprint, p.fingerprint);
            assert!(c.solar_day_h > 0.0, "a locked planet has a numeric day too");
            assert_eq!(PlanetCosmos::conditions(&s, &r), c);
            assert_eq!(PlanetCosmos::planet(&s, &r).fingerprint(), p.fingerprint);
        }
    }

    #[test]
    fn caches_are_bounded_and_stable() {
        let s = svc();
        let refs: Vec<PlanetRef> = (0..4).map(|i| sample_ref(&s, S, i)).collect();
        let first = s.try_planet(&refs[0]).unwrap();
        assert!(Arc::ptr_eq(&first, &s.try_planet(&refs[0]).unwrap()), "identity inside one service");
        for r in &refs {
            s.try_planet(r).unwrap();
        }
        assert_eq!(s.cache_info(), CacheInfo { planets: 2, limit: 2 });
        // Evicted and regenerated: the same fingerprint; another service agrees.
        assert_eq!(s.try_planet(&refs[0]).unwrap().fingerprint, first.fingerprint);
        assert_eq!(svc().try_planet(&refs[0]).unwrap().fingerprint, first.fingerprint);
    }

    #[test]
    fn windows() {
        let s = svc();
        let (mut alive, mut minded) = (0, 0);
        for i in 0..250 {
            let r = sample_ref(&s, S, i);
            let w = s.life_span(&r).unwrap();
            assert!(w.born >= 1.0e8 && w.born < w.snapshot && w.snapshot <= 1.0e13);
            assert_eq!(s.try_snapshot_year(&r).unwrap(), w.snapshot);
            if !s.far(&r).unwrap().atmosphere.life {
                assert_eq!((w.biosphere_from, w.minds_from, w.life_until), (None, None, None));
                continue;
            }
            alive += 1;
            let (bio, until) = (w.biosphere_from.unwrap(), w.life_until.unwrap());
            assert!(w.born <= bio && bio <= w.snapshot && w.snapshot <= until && until <= 1.0e13);
            if let Some(m) = w.minds_from {
                minded += 1;
                assert!(bio < m && m < until);
            }
            let port = PlanetCosmos::window(&s, &r);
            assert_eq!(port.minds_from.map(|y| y.0), w.minds_from);
        }
        assert!(alive > 10 && minded > 0, "{alive} / {minded}");
    }

    #[test]
    fn earth_genesis() {
        let s = svc();
        let spec = GenesisSpec { planet_preset: PlanetPreset::Earth, ..GenesisSpec::default() };
        for seed in 0..30u64 {
            let seed = WorldSeed(seed);
            let r = s.try_genesis_world(seed, &spec).unwrap();
            assert_eq!(r, s.try_planet_ref(seed, r.path).unwrap());
            assert!(s.try_planets_of(seed, [r.path[0], r.path[1], r.path[2], r.path[3]]).unwrap().contains(&r));
            let far = s.far(&r).unwrap();
            assert_eq!((far.star.mass_sun, far.star.age_gyr, far.body.mass_earth), (1.0, 4.57, 1.0));
            assert!(far.atmosphere.life && far.atmosphere.land_plants);
            assert!(s.try_may_host(&r).unwrap());
            let w = s.life_span(&r).unwrap();
            assert!(w.biosphere_from < w.minds_from && w.minds_from.unwrap() < w.snapshot && w.snapshot < w.life_until.unwrap());
        }
        // Earth at subdivision 2 suits the template.
        for seed in 1..=4u64 {
            let r = s.try_genesis_world(WorldSeed(seed), &spec).unwrap();
            let c = s.try_conditions(&r).unwrap();
            assert!(crate::life::human_can_live(&c), "{c:?}");
            assert_eq!(c.world_type, "terran");
        }
    }

    #[test]
    fn the_preset_changes_only_the_first_world() {
        let s = svc();
        let first = s.try_planet_ref(S, path_to_i64(address::first_path(S))).unwrap();
        let other = sample_ref(&s, S, 3);
        let (plain_first, plain_other) = (s.far(&first).unwrap(), s.far(&other).unwrap());
        let r = s.try_genesis_world(S, &GenesisSpec { planet_preset: PlanetPreset::Earth, ..GenesisSpec::default() }).unwrap();
        assert_eq!(r, first);
        assert_ne!(s.far(&first).unwrap(), plain_first);
        assert_eq!(s.far(&other).unwrap(), plain_other);
        // A Path genesis is an ordinary planet.
        let p = s.try_genesis_world(S, &GenesisSpec { planet_preset: PlanetPreset::Path(other.path), ..GenesisSpec::default() }).unwrap();
        assert_eq!(p, other);
        assert_eq!(s.far(&first).unwrap(), plain_first);
        assert_eq!(fold_path(S, [3, 4, 5, 6, 0]), [3, 4, 5, 6, 0]);
    }

    #[test]
    fn columns_carry_the_planet_resources_and_rivers() {
        let s = svc();
        let r = s.try_genesis_world(S, &GenesisSpec { planet_preset: PlanetPreset::Earth, ..GenesisSpec::default() }).unwrap();
        let h = s.try_planet(&r).unwrap();
        let cols = h.columns();
        assert_eq!(cols.errors(), vec![], "MUST pass PlanetColumns::errors");
        assert_eq!(cols.cells(), h.card().cells as usize);
        let res = |x: we_planet::Resource| h.planet.columns.res[x as usize].as_slice().to_vec();
        assert_eq!(cols.iron, res(we_planet::Resource::Iron));
        assert_eq!(cols.coal, res(we_planet::Resource::Coal));
        assert_eq!(cols.fertile_soil, res(we_planet::Resource::FertileSoil));
        assert!(cols.iron.iter().any(|x| *x > 0.0), "an Earth has iron somewhere");
        assert!(cols.river.iter().any(|x| *x), "an Earth has rivers");
        assert!(cols.next.iter().any(|x| x.is_some()), "rivers flow somewhere");
        assert!(cols.boundary.iter().any(|b| *b != cw::PlateBoundary::None), "an Earth has plate boundaries");
        for i in 0..cols.cells() {
            assert_eq!(cols.sea[i], !h.cell(CellId(i as u32)).unwrap().is_land, "cell {i}: sea agrees with CellInfo");
        }
    }
}
