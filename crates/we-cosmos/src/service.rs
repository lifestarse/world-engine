//! The planet service (s02 3.9): planet refs, far cards, life windows, the cheap life filter, the
//! bounded planet cache and `PlanetConditions`; implements the `PlanetCosmos` and `PlanetHandle`
//! ports.

use crate::address::{self, path_from_i64, path_to_i64};
use crate::chain::{self, Origin, Resolved};
use crate::error::{CosmosError, CosmosResult};
use crate::habitat::{ground_of, life_span_with, HabitatOptions, LifeSpan, Minds};
use crate::life::{epoch_of, Tree};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use we_contracts::error::PortResult;
use we_contracts::genesis::{GenesisSpec, PlanetPreset};
use we_contracts::keys::BiomeKey;
use we_contracts::ports::{PlanetCosmos, PlanetHandle};
use we_contracts::world::{
    self as cw, CacheInfo, CosmicYear, LifeWindow, PlanetCalendar, PlanetConditions, PlanetRef,
};
use we_core::canon::Hash128;
use we_core::geo::GeoPoint;
use we_core::id::{CellId, WorldSeed};
use we_core::store::Lru;
use we_planet::{
    may_have_life, Biome, FarCard, Gas, Planet, PlanetOverrides, SpectralClass, WorldType,
};
use we_sky::calendar::{Calendar, CalendarConfig};
use we_sky::PlanetSystem;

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

/// Grid subdivision of a coarse surface (162 cells; the charted world search uses the same).
pub const COARSE_SUBDIV: u8 = 2;

impl Default for CosmosConfig {
    fn default() -> CosmosConfig {
        CosmosConfig {
            subdiv: 5,
            planet_cache: 8,
            card_cache: 4096,
            habitat: HabitatOptions::default(),
        }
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
    let lat = if lat.is_finite() {
        lat.clamp(-90.0, 90.0)
    } else {
        0.0
    };
    let lon = if lon.is_finite() { lon } else { 0.0 };
    GeoPoint::new(lat, lon).unwrap_or(GeoPoint {
        lat_deg: 0.0,
        lon_deg: 0.0,
    })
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

/// The s04 B.2 columns of a planet (`PlanetHandle::columns`).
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
        next: c
            .next
            .as_slice()
            .iter()
            .map(|x| u32::try_from(*x).ok().map(CellId))
            .collect(),
        stand: we_core::kept::kept("stand", &planet.fingerprint(), || {
            let on = |i: usize| planet.dry_ground(i as u32);
            let point = |(lat, lon)| we_core::geo::GeoPoint::new(lat, lon).ok();
            (0..planet.n_cells()).map(|i| on(i).and_then(point)).collect()
        }),
        boundary: c
            .boundary
            .as_slice()
            .iter()
            .map(|b| boundary_of(*b))
            .collect(),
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
        f.debug_struct("SurfaceHandle")
            .field("planet_id", &self.card.planet_id)
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

impl SurfaceHandle {
    pub fn new(planet: Planet) -> SurfaceHandle {
        let card = planet.card();
        let fingerprint = planet.fingerprint();
        SurfaceHandle {
            planet: Arc::new(planet),
            card,
            fingerprint,
        }
    }
    /// Length of the solar day, h; the rotation period when the planet is tidally locked.
    pub fn solar_day_h(&self) -> f64 {
        self.card
            .body
            .solar_day_h
            .unwrap_or(self.card.body.rotation_h)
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
        let slope = self
            .planet
            .gradient(at.lat_deg, at.lon_deg, 1.0)
            .map(|g| g.slope_deg)
            .unwrap_or(0.0);
        let river_q = (s.river && s.river_width_m > 0.0)
            .then(|| self.planet.channel_law().discharge(s.river_width_m));
        cw::SurfaceSample {
            at,
            cell: CellId(s.owner),
            elev_m: s.elev_m,
            is_land: s.land,
            biome: biome_key(s.biome),
            t_mean_c: s.t_mean_c,
            slope_deg: slope,
            lake_depth_m: s.lake_depth_m,
            river_q_m3s: river_q,
        }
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
        cw::RefinedPatch {
            center: at,
            level,
            n,
            spacing_m: lv.spacing_km() * 1000.0,
            elev_m: elev,
            land,
        }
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
    /// Life windows, and the trees behind them where somebody asked for a year.
    spans: Mutex<Lru<PlanetRef, LifeSpan>>,
    trees: Mutex<Lru<PlanetRef, Tree>>,
    /// \[NEW\] Whether a planet lives, and the sea share of its coarse grid: a scan of the neighbours asks for the same ones again.
    hosts: Mutex<Lru<PlanetRef, bool>>,
    seas: Mutex<Lru<PlanetRef, f64>>,
}

impl Default for PlanetCosmosService {
    fn default() -> PlanetCosmosService {
        PlanetCosmosService::new(CosmosConfig::default())
            .unwrap_or_else(|_| unreachable!("the default config is valid"))
    }
}

impl PlanetCosmosService {
    /// A service with a checked config (see [`CosmosConfig::validate`]): a bad subdivision is
    /// refused here, not as an error of the port on the first planet.
    pub fn new(cfg: CosmosConfig) -> CosmosResult<PlanetCosmosService> {
        cfg.validate()?;
        Ok(PlanetCosmosService {
            cfg,
            presets: Mutex::new(BTreeMap::new()),
            resolved: Mutex::new(Lru::new(cfg.card_cache)),
            planets: Mutex::new(Lru::new(cfg.planet_cache)),
            conditions: Mutex::new(Lru::new(cfg.card_cache)),
            spans: Mutex::new(Lru::new(cfg.card_cache)),
            trees: Mutex::new(Lru::new(cfg.card_cache)),
            hosts: Mutex::new(Lru::new(cfg.card_cache)),
            seas: Mutex::new(Lru::new(cfg.card_cache)),
        })
    }

    pub fn config(&self) -> CosmosConfig {
        self.cfg
    }

    /// A checked planet ref: five valid levels.
    pub fn try_planet_ref(&self, seed: WorldSeed, path: [i64; 5]) -> CosmosResult<PlanetRef> {
        let p = path_from_i64(path)?;
        address::validate(seed, &p)?;
        Ok(PlanetRef {
            seed,
            path,
            planet_id: address::planet_id(seed, &p),
        })
    }

    /// Refs of every planet of a star system.
    pub fn try_planets_of(
        &self,
        seed: WorldSeed,
        system: [i64; 4],
    ) -> CosmosResult<Vec<PlanetRef>> {
        let s = path_from_i64(system)?;
        address::validate(seed, &s)?;
        let first = address::first_path(seed);
        let preset = lock(&self.presets).get(&seed).cloned();
        if chain::preset_charts(preset.as_ref()) && s[..] == first[..4] {
            // The genesis system lists the bodies of its orbit system (chain::preset_slots).
            let g = self.try_planet_ref(seed, path_to_i64(first))?;
            let genesis = self.resolve(&g)?;
            return chain::genesis_slots(seed, &genesis)
                .into_iter()
                .map(|(slot, _)| {
                    self.try_planet_ref(
                        seed,
                        [system[0], system[1], system[2], system[3], slot as i64],
                    )
                })
                .collect();
        }
        let have = chain::system_of(seed, &s)?
            .1
            .as_ref()
            .map_or(0, |sys| sys.planets.len());
        (0..have)
            .map(|i| {
                self.try_planet_ref(seed, [system[0], system[1], system[2], system[3], i as i64])
            })
            .collect()
    }

    /// The path of a ref, after the address and the forgery check ([`address::check_ref`]).
    pub fn check_ref(&self, r: &PlanetRef) -> CosmosResult<[u64; 5]> {
        address::check_ref(r)
    }

    /// Register the genesis preset of a seed and return the genesis world. The preset decides the
    /// physics of the seed's first world (Earth: the Earth preset; Random: a generated habitable
    /// world; Path: an ordinary planet), so it must be registered before that world or another
    /// planet of its system is queried: the engine does it once at genesis and again on load
    /// (the full contract is on [`PlanetCosmos::genesis_world`]). A path outside the tree and a host
    /// star age outside [`chain::HOST_AGE_RANGE_GYR`] are refused, and then nothing is registered.
    pub fn try_genesis_world(
        &self,
        seed: WorldSeed,
        spec: &GenesisSpec,
    ) -> CosmosResult<PlanetRef> {
        let first = address::first_path(seed);
        let r = match &spec.planet_preset {
            PlanetPreset::Path(p) => self.try_planet_ref(seed, *p)?,
            PlanetPreset::Random { host_age_gyr } => {
                chain::checked_host_age(*host_age_gyr)?;
                self.try_planet_ref(seed, path_to_i64(first))?
            }
            PlanetPreset::Earth => self.try_planet_ref(seed, path_to_i64(first))?,
        };
        let changed = lock(&self.presets)
            .insert(seed, spec.planet_preset.clone())
            .as_ref()
            != Some(&spec.planet_preset);
        if changed {
            // Only the genesis system depends on the preset; dropping every cache is the simple, safe reset.
            lock(&self.resolved).clear();
            lock(&self.planets).clear();
            lock(&self.conditions).clear();
            lock(&self.spans).clear();
            lock(&self.trees).clear();
            lock(&self.hosts).clear();
            lock(&self.seas).clear();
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
        if let Some(hit) = lock(&self.spans).get(r) {
            return Ok(*hit);
        }
        let res = self.resolve(r)?;
        let minds = match res.origin {
            Origin::Earth => Minds::Given,
            _ => Minds::Grown { draw: res.life },
        };
        let born = res.star.born_yr;
        let span = life_span_with(r.seed, &path, &res.far, born, minds, self.cfg.habitat);
        lock(&self.spans).insert(r.clone(), span);
        Ok(span)
    }

    /// \[NEW\] Does somebody think on this planet in a year: a kind of the tree of its life (no surface needed).
    pub fn minds_live(&self, r: &PlanetRef, year: f64) -> CosmosResult<bool> {
        let span = self.life_span(r)?;
        let open =
            span.minds_from.is_some_and(|m| year >= m) && span.life_until.is_none_or(|u| year <= u);
        let res = self.resolve(r)?;
        if !open || res.origin == Origin::Earth {
            return Ok(open);
        }
        let path = self.check_ref(r)?;
        let kept = lock(&self.trees).get(r).cloned();
        let ground = || ground_of(r.seed, &path, res.life, &res.far, res.star.born_yr);
        let Some(mut tree) = kept.or_else(|| ground().map(|g| Tree::grown(g, epoch_of(year))))
        else {
            return Ok(false);
        };
        tree.grow(epoch_of(year));
        let lives = !tree.minds_at(epoch_of(year)).is_empty();
        lock(&self.trees).insert(r.clone(), tree);
        Ok(lives)
    }

    /// Cheap filter: false guarantees no life. A planet whose far card is not cached is first
    /// asked through the star-and-body tier of the planet model.
    pub fn try_may_host(&self, r: &PlanetRef) -> CosmosResult<bool> {
        let path = self.check_ref(r)?;
        if let Some(hit) = lock(&self.hosts).get(r) {
            return Ok(*hit);
        }
        let lives = self.may_host_at(r, &path)?;
        lock(&self.hosts).insert(r.clone(), lives);
        Ok(lives)
    }

    fn may_host_at(&self, r: &PlanetRef, path: &[u64; 5]) -> CosmosResult<bool> {
        let cached = lock(&self.resolved).get(r).cloned();
        if let Some(res) = cached {
            return Ok(res.far.atmosphere.life);
        }
        if self.preset_of(r.seed, path).is_none() {
            let base = match chain::base_overrides(r.seed, path) {
                Err(CosmosError::NoGround) => return Ok(false),
                other => other?.1,
            };
            if !may_have_life(r.seed.0, r.planet_id.0, &base)? {
                return Ok(false);
            }
        }
        match self.resolve(r) {
            Err(CosmosError::NoGround) => Ok(false),
            other => Ok(other?.far.atmosphere.life),
        }
    }

    /// The full planet (lazy, LRU-bounded). The same ref gives the same fingerprint in every
    /// service, and the very same `Arc` inside one service while it stays cached.
    pub fn try_planet(&self, r: &PlanetRef) -> CosmosResult<Arc<SurfaceHandle>> {
        self.check_ref(r)?;
        if let Some(hit) = lock(&self.planets).get(r) {
            return Ok(hit.clone());
        }
        let res = self.resolve(r)?;
        let ov = PlanetOverrides {
            subdiv: Some(self.cfg.subdiv),
            ..res.overrides.clone()
        };
        let handle = Arc::new(SurfaceHandle::new(we_planet::generate(
            r.seed.0,
            r.planet_id.0,
            &ov,
        )?));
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
        let res = self.resolve(r)?;
        let c = conditions_of(r, res.life, &handle, &w, res.sky.as_deref());
        lock(&self.conditions).insert(r.clone(), c.clone());
        Ok(c)
    }

    /// \[NEW\] Sea share of a planet's surface at the coarse grid ([`COARSE_SUBDIV`]): cheap enough to
    /// scan a neighbourhood of planets, whatever grid the service generates. It approximates the
    /// share in [`PlanetCosmosService::try_conditions`] and equals it only when the service itself
    /// runs at that grid; a planet without a condensed ocean has exactly 0.
    pub fn coarse_sea_fraction(&self, r: &PlanetRef) -> CosmosResult<f64> {
        self.check_ref(r)?;
        if let Some(hit) = lock(&self.seas).get(r) {
            return Ok(*hit);
        }
        let sea = self.coarse_sea_at(r)?;
        lock(&self.seas).insert(r.clone(), sea);
        Ok(sea)
    }

    fn coarse_sea_at(&self, r: &PlanetRef) -> CosmosResult<f64> {
        let res = self.resolve(r)?;
        if res.far.atmosphere.surface_water_km3 <= 0.0 {
            return Ok(0.0);
        }
        let ov = PlanetOverrides {
            subdiv: Some(COARSE_SUBDIV),
            ..res.overrides.clone()
        };
        Ok(we_planet::generate(r.seed.0, r.planet_id.0, &ov)?
            .card()
            .surface
            .sea_fraction
            .clamp(0.0, 1.0))
    }

    /// The timeline year the physical card corresponds to.
    pub fn try_snapshot_year(&self, r: &PlanetRef) -> CosmosResult<f64> {
        Ok(self.life_span(r)?.snapshot)
    }

    pub fn planets_cached(&self) -> CacheInfo {
        let p = lock(&self.planets);
        CacheInfo {
            planets: p.len(),
            limit: p.limit(),
        }
    }
}

/// Build the conditions from the generated planet, its life window and its sky (None = no calendar).
pub fn conditions_of(
    r: &PlanetRef,
    draw: u32,
    handle: &SurfaceHandle,
    w: &LifeSpan,
    sky: Option<&PlanetSystem>,
) -> PlanetConditions {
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
        hydrothermal_vents: hydrothermal_vents(&handle.planet),
        solar_day_h: handle.solar_day_h(),
        year_days: b.year_days,
        has_life: a.life,
        land_plants: a.land_plants,
        growth_kg_yr: a.dawn.growth_kg_yr,
        land_growth_kg_yr: a.dawn.land_growth_kg_yr,
        biosphere_from: w.biosphere_from.map(CosmicYear),
        movers_from: w.movers_from.map(CosmicYear),
        green_land_from: w.green_land_from.map(CosmicYear),
        minds_from: w.minds_from.map(CosmicYear),
        life_until: w.life_until.map(CosmicYear),
        dyings: crate::habitat::dyings(b, &card.interior),
        fingerprint: handle.fingerprint,
        air_gas_constant: a.gas_constant(),
        air_cp_j_kg_k: a.heat_capacity(),
        lapse_k_per_km: handle.planet.lapse_k_per_km,
        calendar: sky.map(planet_calendar),
        draw,
    }
}

/// The year of a planet under its sky: the calendar every model of the world is built with.
fn planet_calendar(sky: &PlanetSystem) -> PlanetCalendar {
    let cal = Calendar::new(sky, CalendarConfig::default());
    PlanetCalendar {
        months: cal.months,
        equinox_offset_s: cal.equinox_offset_s,
        obliquity_deg: we_core::math::to_deg(sky.planet.obliquity_rad).clamp(0.0, 180.0),
        tidally_locked: sky.spin.solar_day_s.is_none(),
    }
}

/// Does the planet have hydrothermal vents (s03 8.10): an interior that drives them (the planet
/// model's rule, [`Planet::has_hydrothermal_vents`]) and a sea for the vents to be under.
pub fn hydrothermal_vents(planet: &Planet) -> bool {
    planet.has_sea() && planet.has_hydrothermal_vents()
}

/// The port: every error reaches the caller (`PortError`); a path outside the tree is refused,
/// never folded into another planet, and a forged ref is `ForgedRef`, never a panic.
impl PlanetCosmos for PlanetCosmosService {
    fn genesis_world(&self, seed: WorldSeed, spec: &GenesisSpec) -> PortResult<PlanetRef> {
        Ok(self.try_genesis_world(seed, spec)?)
    }
    fn planet_ref(&self, seed: WorldSeed, path: [i64; 5]) -> PortResult<PlanetRef> {
        Ok(self.try_planet_ref(seed, path)?)
    }
    fn planets_of(&self, seed: WorldSeed, system: [i64; 4]) -> PortResult<Vec<PlanetRef>> {
        Ok(self.try_planets_of(seed, system)?)
    }
    fn may_host(&self, r: &PlanetRef) -> PortResult<bool> {
        Ok(self.try_may_host(r)?)
    }
    fn conditions(&self, r: &PlanetRef) -> PortResult<PlanetConditions> {
        Ok(self.try_conditions(r)?)
    }
    fn planet(&self, r: &PlanetRef) -> PortResult<Arc<dyn PlanetHandle>> {
        Ok(self.try_planet(r)?)
    }
    fn cache_info(&self) -> CacheInfo {
        self.planets_cached()
    }
    fn snapshot_year(&self, r: &PlanetRef) -> PortResult<CosmicYear> {
        Ok(CosmicYear(self.try_snapshot_year(r)?))
    }
    fn window(&self, r: &PlanetRef) -> PortResult<LifeWindow> {
        let w = self.life_span(r)?;
        Ok(LifeWindow {
            minds_from: w.minds_from.map(CosmicYear),
            life_until: w.life_until.map(CosmicYear),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::error::PortError;
    use we_contracts::validate::Record;
    use we_planet::Volcanism;

    fn svc() -> PlanetCosmosService {
        PlanetCosmosService::new(CosmosConfig {
            subdiv: 2,
            planet_cache: 2,
            card_cache: 4096,
            ..CosmosConfig::default()
        })
        .unwrap()
    }
    const S: WorldSeed = WorldSeed(7);

    /// The first planet with ground of the first star with planets in galaxy `i`.
    fn sample_ref(s: &PlanetCosmosService, seed: WorldSeed, i: i64) -> PlanetRef {
        let at = [i as u64, i as u64 % 100, i as u64 % 1000];
        (0..)
            .map(|star| [at[0], at[1], at[2], star])
            .filter(|sys| chain::system_of(seed, sys).is_ok_and(|x| x.1.is_some()))
            .flat_map(|sys| s.try_planets_of(seed, path_to_i64(sys)).unwrap())
            .find(|r| s.far(r) != Err(CosmosError::NoGround))
            .unwrap()
    }

    /// A planet of rock in mild light, in a galaxy that has stuff for worlds: here life is no wonder. Few stars have one, and the
    /// planets that stand first at their star are too hot for it.
    fn mild_ref(s: &PlanetCosmosService, seed: WorldSeed, i: i64) -> PlanetRef {
        let galaxies = (0..).map(|k| (i as u64 * 97 + k) % address::SUPERCLUSTERS);
        let at = galaxies
            .map(|a| [a, i as u64 % 100, i as u64 % 1000])
            .find(|at| address::has_stuff(seed, *at))
            .unwrap();
        for star in 0.. {
            let sys = [at[0], at[1], at[2], star];
            let Ok(known) = chain::system_of(seed, &sys) else {
                continue;
            };
            let Some(orbits) = &known.1 else { continue };
            let mild = orbits.planets.iter().any(|p| {
                let light = known.0.light_at(p.a_au) / (p.a_au * p.a_au);
                (0.3..1.1).contains(&light) && (0.3..3.0).contains(&(p.mass_kg / 5.972e24))
            });
            if !mild {
                continue;
            }
            for r in s.try_planets_of(seed, path_to_i64(sys)).unwrap() {
                let Ok(far) = s.far(&r) else { continue };
                if (0.3..1.1).contains(&far.body.flux_earth) {
                    return r;
                }
            }
        }
        unreachable!()
    }

    #[test]
    fn refs_and_refusals() {
        let s = svc();
        let r = sample_ref(&s, S, 1);
        assert_eq!(r, s.planet_ref(S, r.path).unwrap());
        assert!(
            (s.try_planet_ref(S, [1, 2, 3, address::fanout(S, &[1, 2, 3]) as i64, 0])).is_err(),
            "one more star than the galaxy has"
        );
        let slots = address::PLANETS as i64;
        assert!(s.try_planet_ref(S, [1, 2, 3, 4, slots]).is_err());
        assert!(s.try_planet_ref(S, [-1, 2, 3, 4, 0]).is_err());
        assert!(s.try_planets_of(S, [1, 2, 3, -4]).is_err());
        let [a, b, c, star, _] = r.path;
        let all = s.try_planets_of(S, [a, b, c, star]).unwrap();
        assert!(all.contains(&r));
        // The star has the planets that its disk made. A number behind the last is an address, but nothing is there.
        let formed = chain::system_of(S, &[a, b, c, star].map(|x| x as u64)).unwrap();
        assert_eq!(all.len(), formed.1.as_ref().unwrap().planets.len());
        let none = (s.try_planet_ref(S, [a, b, c, star, all.len() as i64])).unwrap();
        assert!(matches!(s.far(&none), Err(CosmosError::NoPlanet { .. })));
        assert!(matches!(
            PlanetCosmos::conditions(&s, &none),
            Err(PortError::BadAddress(_))
        ));
        let forged = PlanetRef {
            planet_id: we_core::id::PlanetId(r.planet_id.0 + 1),
            ..r.clone()
        };
        assert_eq!(s.far(&forged), Err(CosmosError::ForgedRef));
        assert_eq!(s.try_planet(&forged).err(), Some(CosmosError::ForgedRef));
        assert_eq!(s.try_may_host(&forged), Err(CosmosError::ForgedRef));
        // The port refuses bad paths and forged refs with the cause (no folding, no panic).
        assert_eq!(
            s.planet_ref(S, [-1, 200, 3, 4, 99]),
            Err(PortError::BadAddress(
                "address component 0 = -1 is negative".into()
            ))
        );
        assert_eq!(
            s.planets_of(S, [1, 2, 3, -4]),
            Err(PortError::BadAddress(
                "address component 3 = -4 is negative".into()
            ))
        );
        assert_eq!(
            PlanetCosmos::conditions(&s, &forged),
            Err(PortError::ForgedRef)
        );
        assert_eq!(
            PlanetCosmos::may_host(&s, &forged),
            Err(PortError::ForgedRef)
        );
        assert!(PlanetCosmos::planet(&s, &forged).is_err());
        assert_eq!(PlanetCosmos::window(&s, &forged), Err(PortError::ForgedRef));
        assert_eq!(
            PlanetCosmos::snapshot_year(&s, &forged),
            Err(PortError::ForgedRef)
        );
        // A star has at most 12 planets: this path is outside the tree, and its id is the honest
        // hash of the path, so only the address check can refuse it.
        let outside = PlanetRef {
            seed: S,
            path: [1, 2, 3, 4, slots],
            planet_id: address::planet_id(S, &[1, 2, 3, 4, address::PLANETS]),
        };
        assert!(matches!(
            PlanetCosmos::conditions(&s, &outside),
            Err(PortError::BadAddress(_))
        ));
        assert!(matches!(
            PlanetCosmos::may_host(&s, &outside),
            Err(PortError::BadAddress(_))
        ));
        assert!(matches!(
            PlanetCosmos::planet(&s, &outside),
            Err(PortError::BadAddress(_))
        ));
        assert!(matches!(
            PlanetCosmos::window(&s, &outside),
            Err(PortError::BadAddress(_))
        ));
        assert!(matches!(
            PlanetCosmos::snapshot_year(&s, &outside),
            Err(PortError::BadAddress(_))
        ));
        let bad_path = GenesisSpec {
            planet_preset: PlanetPreset::Path([-1, 0, 0, 0, 0]),
            ..GenesisSpec::default()
        };
        match PlanetCosmos::genesis_world(&s, S, &bad_path) {
            Err(PortError::BadAddress(m)) => assert_eq!(m, "address component 0 = -1 is negative"),
            other => panic!("{:?}", other.err()),
        }
    }

    #[test]
    fn cheap_filter_never_loses_life() {
        let fresh = svc();
        let (mut yes, mut no) = (0, 0);
        // Half of them stand anywhere, half in mild light, where life is to be expected.
        for i in 0..160 {
            let pick = if i % 2 == 0 { mild_ref } else { sample_ref };
            let r = pick(&fresh, WorldSeed(5), i / 2);
            let cheap = svc().try_may_host(&r).unwrap(); // cold: goes through the cheap tier
            let life = fresh.far(&r).unwrap().atmosphere.life;
            assert_eq!(cheap, life, "may_host equals the far card's life flag");
            assert_eq!(
                fresh.try_may_host(&r).unwrap(),
                life,
                "and so does the warm path"
            );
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
            assert_eq!(
                (
                    &p.card.star,
                    &p.card.body,
                    &p.card.interior,
                    &p.card.atmosphere
                ),
                (&far.star, &far.body, &far.interior, &far.atmosphere)
            );
            let c = s.try_conditions(&r).unwrap();
            assert!(c.check().is_ok(), "{:?}", c.errors());
            assert_eq!(
                serde_json::from_str::<PlanetConditions>(&serde_json::to_string(&c).unwrap())
                    .unwrap(),
                c
            );
            assert_eq!(c.fingerprint, p.fingerprint);
            assert!(c.solar_day_h > 0.0, "a locked planet has a numeric day too");
            assert_eq!(PlanetCosmos::conditions(&s, &r).unwrap(), c);
            assert_eq!(
                PlanetCosmos::planet(&s, &r).unwrap().fingerprint(),
                p.fingerprint
            );
            let i = &p.planet.interior;
            let sea = p.planet.columns.sea.as_slice().iter().any(|&wet| wet);
            assert_eq!(
                c.hydrothermal_vents,
                sea && (i.plate_tectonics || i.volcanism >= Volcanism::High),
                "the vents travel in the conditions"
            );
        }
    }

    /// DECISIONS.md 41: (plate tectonics or volcanism >= High) and at least one sea cell. Every
    /// planet is the Earth preset with the interior and the water set for its row.
    #[test]
    fn vents_need_a_driven_interior_and_a_sea() {
        let s = svc();
        let r = sample_ref(&s, S, 0);
        let w = s.life_span(&r).unwrap();
        // Without plates the volcanism index is about 0.41 x the radiogenic factor (High from 1.4).
        // Without CO2 a stagnant-lid Earth keeps a condensed ocean instead of running away.
        let lid = |rad: f64| PlanetOverrides {
            tectonics: Some(false),
            rad_factor: Some(rad),
            co2_factor: Some(0.0),
            ..PlanetOverrides::earth_at(2)
        };
        let dry = |ov: PlanetOverrides| PlanetOverrides {
            water_fraction: Some(0.0),
            ..ov
        };
        for (name, ov, plates, volcanism, sea, vents) in [
            (
                "plates under a sea",
                PlanetOverrides::earth_at(2),
                true,
                Volcanism::Moderate,
                true,
                true,
            ),
            (
                "plates on a dry planet",
                dry(PlanetOverrides::earth_at(2)),
                true,
                Volcanism::Moderate,
                false,
                false,
            ),
            (
                "strong volcanism under a sea",
                lid(2.5),
                false,
                Volcanism::High,
                true,
                true,
            ),
            (
                "strong volcanism on a dry planet",
                dry(lid(2.5)),
                false,
                Volcanism::High,
                false,
                false,
            ),
            (
                "a quiet interior under a sea",
                lid(1.5),
                false,
                Volcanism::Moderate,
                true,
                false,
            ),
        ] {
            let h = SurfaceHandle::new(we_planet::generate(1, 0, &ov).unwrap());
            let i = &h.planet.interior;
            assert_eq!(
                (i.plate_tectonics, i.volcanism),
                (plates, volcanism),
                "{name}: the interior of the row"
            );
            assert_eq!(
                h.planet.columns.sea.as_slice().iter().any(|&wet| wet),
                sea,
                "{name}: the sea of the row"
            );
            assert_eq!(
                conditions_of(&r, 0, &h, &w, None).hydrothermal_vents,
                vents,
                "{name}"
            );
        }
    }

    #[test]
    fn conditions_carry_the_air_and_the_year_of_the_planet() {
        let s = svc();
        let mut airs = Vec::new();
        for i in 0..12 {
            let r = sample_ref(&s, S, i);
            let (c, h) = (s.try_conditions(&r).unwrap(), s.try_planet(&r).unwrap());
            let a = &h.planet.atmosphere;
            assert_eq!(
                (c.air_gas_constant, c.air_cp_j_kg_k, c.lapse_k_per_km),
                (a.gas_constant(), a.heat_capacity(), h.planet.lapse_k_per_km)
            );
            let sky = s.resolve(&r).unwrap().sky.clone();
            assert_eq!(c.calendar.is_some(), sky.is_some(), "no sky, no calendar");
            if let (Some(k), Some(sky)) = (c.calendar, sky) {
                let cal = Calendar::new(&sky, CalendarConfig::default());
                assert_eq!(
                    (k.months, k.equinox_offset_s, k.tidally_locked),
                    (
                        cal.months,
                        cal.equinox_offset_s,
                        h.planet.body.tidally_locked
                    )
                );
                assert!((k.obliquity_deg - h.planet.body.obliquity_deg).abs() < 1e-9);
            }
            airs.push(c.air_gas_constant);
        }
        assert!(
            airs.iter().any(|x| *x != airs[0]),
            "other planets have other air: {airs:?}"
        );
    }

    #[test]
    fn coarse_sea_fraction_is_the_sea_of_the_coarse_grid() {
        let s = svc();
        assert_eq!(
            s.config().subdiv,
            COARSE_SUBDIV,
            "conditions and coarse share use one grid here"
        );
        // A fresh service at another subdivision: the coarse share does not depend on the config.
        let finer = PlanetCosmosService::new(CosmosConfig {
            subdiv: COARSE_SUBDIV + 1,
            ..s.config()
        })
        .unwrap();
        let (mut dry, mut wet) = (0, 0);
        for i in 0..40 {
            let r = if i % 2 == 0 { mild_ref(&s, S, i) } else { sample_ref(&s, S, i) };
            let sea = s.coarse_sea_fraction(&r).unwrap();
            assert!((0.0..=1.0).contains(&sea), "{i}: {sea}");
            assert_eq!(
                finer.coarse_sea_fraction(&r).unwrap(),
                sea,
                "{i}: another service agrees"
            );
            if s.far(&r).unwrap().atmosphere.surface_water_km3 <= 0.0 {
                dry += 1;
                assert_eq!(sea, 0.0, "{i}: no condensed water, no sea");
            } else {
                wet += 1;
                assert!(
                    sea > 0.0,
                    "{i}: condensed water floods at least the lowest cell"
                );
            }
            // Same overrides, same grid, same planet: exactly the share of the full conditions.
            assert_eq!(s.try_conditions(&r).unwrap().sea_fraction, sea, "{i}");
        }
        assert!(
            dry >= 3 && wet >= 3,
            "both kinds occur: {dry} dry / {wet} wet"
        );
        assert_eq!(
            finer.planets_cached().planets,
            0,
            "a scan leaves the cache of full planets alone"
        );
        let r = sample_ref(&s, S, 1);
        let forged = PlanetRef {
            planet_id: we_core::id::PlanetId(r.planet_id.0 + 1),
            ..r
        };
        assert_eq!(s.coarse_sea_fraction(&forged), Err(CosmosError::ForgedRef));
    }

    #[test]
    fn caches_are_bounded_and_stable() {
        let s = svc();
        let refs: Vec<PlanetRef> = (0..4).map(|i| sample_ref(&s, S, i)).collect();
        let first = s.try_planet(&refs[0]).unwrap();
        assert!(
            Arc::ptr_eq(&first, &s.try_planet(&refs[0]).unwrap()),
            "identity inside one service"
        );
        for r in &refs {
            s.try_planet(r).unwrap();
        }
        assert_eq!(
            s.cache_info(),
            CacheInfo {
                planets: 2,
                limit: 2
            }
        );
        // Evicted and regenerated: the same fingerprint; another service agrees.
        assert_eq!(
            s.try_planet(&refs[0]).unwrap().fingerprint,
            first.fingerprint
        );
        assert_eq!(
            svc().try_planet(&refs[0]).unwrap().fingerprint,
            first.fingerprint
        );
    }

    #[test]
    fn windows() {
        let s = svc();
        let (mut alive, mut minded) = (0, 0);
        // Minds are rare; the charted worlds have them for sure.
        let charted = (1..=4).map(|x| {
            s.try_genesis_world(WorldSeed(x), &GenesisSpec::default())
                .unwrap()
        });
        for r in (0..60)
            .map(|i| if i % 3 == 0 { sample_ref(&s, S, i) } else { mild_ref(&s, S, i) })
            .chain(charted) {
            let w = s.life_span(&r).unwrap();
            assert!(w.born >= 1.0e8 && w.born < w.snapshot && w.snapshot <= 1.0e13);
            assert_eq!(s.try_snapshot_year(&r).unwrap(), w.snapshot);
            if !s.far(&r).unwrap().atmosphere.life {
                assert_eq!(
                    (w.biosphere_from, w.minds_from, w.life_until),
                    (None, None, None)
                );
                continue;
            }
            alive += 1;
            let (bio, until) = (w.biosphere_from.unwrap(), w.life_until.unwrap());
            assert!(w.born <= bio && bio <= w.snapshot && w.snapshot <= until && until <= 1.0e13);
            if let Some(m) = w.minds_from {
                minded += 1;
                assert!(bio < m && m < until);
            }
            let port = PlanetCosmos::window(&s, &r).unwrap();
            assert_eq!(port.minds_from.map(|y| y.0), w.minds_from);
        }
        assert!(alive > 4 && minded >= 4, "{alive} / {minded}");
    }

    #[test]
    fn earth_genesis() {
        let s = svc();
        let spec = GenesisSpec {
            planet_preset: PlanetPreset::Earth,
            ..GenesisSpec::default()
        };
        for seed in 0..30u64 {
            let seed = WorldSeed(seed);
            let r = s.try_genesis_world(seed, &spec).unwrap();
            assert_eq!(r, s.try_planet_ref(seed, r.path).unwrap());
            assert!(s
                .try_planets_of(seed, [r.path[0], r.path[1], r.path[2], r.path[3]])
                .unwrap()
                .contains(&r));
            let far = s.far(&r).unwrap();
            assert_eq!(
                (far.star.mass_sun, far.star.age_gyr, far.body.mass_earth),
                (1.0, 4.57, 1.0)
            );
            assert!(far.atmosphere.life && far.atmosphere.land_plants);
            assert!(s.try_may_host(&r).unwrap());
            let w = s.life_span(&r).unwrap();
            assert!(
                w.biosphere_from < w.minds_from
                    && w.minds_from.unwrap() < w.snapshot
                    && w.snapshot < w.life_until.unwrap()
            );
        }
        // Earth at subdivision 2 is a world like ours.
        for seed in 1..=4u64 {
            let r = s.try_genesis_world(WorldSeed(seed), &spec).unwrap();
            let c = s.try_conditions(&r).unwrap();
            assert!(
                c.has_life && c.land_plants && c.minds_from.is_some(),
                "{c:?}"
            );
            assert_eq!(c.world_type, "terran");
        }
    }

    #[test]
    fn the_preset_changes_only_the_first_world() {
        let s = svc();
        let first = s
            .try_planet_ref(S, path_to_i64(address::first_path(S)))
            .unwrap();
        let other = sample_ref(&s, S, 3);
        let (plain_first, plain_other) = (s.far(&first).unwrap(), s.far(&other).unwrap());
        let r = s
            .try_genesis_world(
                S,
                &GenesisSpec {
                    planet_preset: PlanetPreset::Earth,
                    ..GenesisSpec::default()
                },
            )
            .unwrap();
        assert_eq!(r, first);
        assert_ne!(s.far(&first).unwrap(), plain_first);
        assert_eq!(s.far(&other).unwrap(), plain_other);
        // A Path genesis is an ordinary planet.
        let p = s
            .try_genesis_world(
                S,
                &GenesisSpec {
                    planet_preset: PlanetPreset::Path(other.path),
                    ..GenesisSpec::default()
                },
            )
            .unwrap();
        assert_eq!(p, other);
        assert_eq!(s.far(&first).unwrap(), plain_first);
    }

    #[test]
    fn a_refused_path_registers_nothing() {
        let s = svc();
        let r = s
            .try_genesis_world(
                S,
                &GenesisSpec {
                    planet_preset: PlanetPreset::Earth,
                    ..GenesisSpec::default()
                },
            )
            .unwrap();
        let earth = s.far(&r).unwrap();
        let spec = |planet_preset: PlanetPreset| GenesisSpec {
            planet_preset,
            ..GenesisSpec::default()
        };
        let still_earth = |bad: &PlanetPreset| {
            assert_eq!(
                s.preset_of(S, &address::first_path(S)),
                Some(PlanetPreset::Earth),
                "{bad:?}"
            );
            assert_eq!(
                s.far(&r).unwrap(),
                earth,
                "the earlier preset stays in force after {bad:?}"
            );
        };
        let path = PlanetPreset::Path([-1, 0, 0, 0, 0]);
        assert!(s.try_genesis_world(S, &spec(path.clone())).is_err());
        still_earth(&path);
        // A host age the cosmos cannot build is refused by the call that brings it, not by every
        // later query of the genesis system.
        let (lo, hi) = chain::HOST_AGE_RANGE_GYR;
        for host_age_gyr in [lo - 1e-9, hi + 1e-9, 50.0, f64::NAN, f64::INFINITY] {
            let bad = PlanetPreset::Random { host_age_gyr };
            assert!(
                matches!(
                    s.try_genesis_world(S, &spec(bad.clone())),
                    Err(CosmosError::BadArg(_))
                ),
                "{bad:?}"
            );
            assert!(
                matches!(
                    PlanetCosmos::genesis_world(&s, S, &spec(bad.clone())),
                    Err(PortError::BadArg(_))
                ),
                "{bad:?}"
            );
            still_earth(&bad);
        }
        // The ends of the range are in it.
        for host_age_gyr in [lo, hi] {
            assert_eq!(
                s.try_genesis_world(S, &spec(PlanetPreset::Random { host_age_gyr }))
                    .unwrap(),
                r
            );
        }
    }

    #[test]
    fn columns_carry_the_planet_resources_and_rivers() {
        let s = svc();
        let r = s
            .try_genesis_world(
                S,
                &GenesisSpec {
                    planet_preset: PlanetPreset::Earth,
                    ..GenesisSpec::default()
                },
            )
            .unwrap();
        let h = s.try_planet(&r).unwrap();
        let cols = h.columns();
        assert_eq!(cols.errors(), vec![], "MUST pass PlanetColumns::errors");
        assert_eq!(cols.cells(), h.card().cells as usize);
        let res = |x: we_planet::Resource| h.planet.columns.res[x as usize].as_slice().to_vec();
        assert_eq!(cols.iron, res(we_planet::Resource::Iron));
        assert_eq!(cols.coal, res(we_planet::Resource::Coal));
        assert_eq!(cols.fertile_soil, res(we_planet::Resource::FertileSoil));
        assert!(
            cols.iron.iter().any(|x| *x > 0.0),
            "an Earth has iron somewhere"
        );
        assert!(cols.river.iter().any(|x| *x), "an Earth has rivers");
        assert!(
            cols.next.iter().any(|x| x.is_some()),
            "rivers flow somewhere"
        );
        assert!(
            cols.boundary.iter().any(|b| *b != cw::PlateBoundary::None),
            "an Earth has plate boundaries"
        );
        for i in 0..cols.cells() {
            assert_eq!(
                cols.sea[i],
                !h.cell(CellId(i as u32)).unwrap().is_land,
                "cell {i}: sea agrees with CellInfo"
            );
        }
    }
}
