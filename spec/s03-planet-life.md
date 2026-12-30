# S03 — Planet and Life (planet generation, geography, biomes, species and bodies)

Source reverse-engineered (read-only): Python engine `sim/planet/` (base, stellar, atmosphere, grid, relief, climate,
hydrology, surface, generator, model, channel) and `sim/life/` (species, profiles, placement, service), plus their tests
(`sim/planet/tests/test_planet.py`, `test_planet_fixes.py`, `test_channel.py`, `sim/life/tests/test_service.py`).
Target: a from-scratch Rust crate pair `world_planet` and `world_life` inside a pure, deterministic world engine.

Conventions used below:
- "Python" = existing behaviour that must be reproduced (formulas and constants are exact).
- **[NEW]** = invention of this spec, not present in Python.
- **[ATTR]** = a literature attribution added by the spec author; the Python source does not cite it (only
  `channel.py` and one line of `base.py` carry citations; those are reproduced verbatim in 3.23).
- All Russian string keys of the Python code are replaced by English enum variants; the mapping is given once
  where the enum is defined. No text output is part of this subsystem.

---------------------------------------------------------------------------------------------------------------

## 1. Purpose and scope

### 1.1 What the subsystem simulates

**Planet half** — a one-shot, seeded, physically motivated generator of one planet and a set of pure queries on it:

1. host star (mass, luminosity, age, metallicity, habitable zone, frost line);
2. planet body and orbit (mass, radius, gravity, year, day, obliquity, tidal locking, moons, tides);
3. interior (core, mantle/crust composition, radiogenic heat, plate tectonics yes/no, dynamo, volcanism);
4. atmosphere and water state (N2/O2/Ar/CO2/H2O/CH4 partial pressures, greenhouse equilibrium, liquid/frozen/steam/none,
   origin of life and photosynthesis as probabilistic functions of age);
5. surface on an icosphere grid (default 10 242 cells, ~50 000 km2 per cell on an Earth-size body): plates, plate
   boundaries, relief, sea level from the actual water volume, erosion, climate (mean / two solstice temperatures,
   winds, precipitation, PET, runoff), hydrology (depression filling, lakes fresh and salt, flow routing, rivers),
   ice, wetlands, biomes, nine resource fields, seas and landmasses as connected components;
6. sub-cell refinement: a pure function `sample(lat, lon)` giving elevation, water body, river, temperature, precipitation
   and biome at any point down to 10 m spacing, continuous across coasts, identical at every zoom level;
7. channel hydraulic geometry (bankfull width/depth from discharge);
8. self-validation of physical consistency, canonical serialization and a content fingerprint.

**Life half** — which sapient species exist on a planet in a given biological epoch, and what their bodies can do:

1. whether minds arise on a world and how many sapient species exist per epoch (pure hash of the planet address);
2. generation of a species from one of 13 body plans and the planet's conditions (mass, lifespan, maturation,
   senses, communication channels, reproduction mode, sex system, diet, social form, fire/technology ceiling, speed,
   population growth pace, abundance);
3. placement of a built-in template species ("human") with a configurable universe-wide share;
4. population shares of the co-existing species;
5. individual bodies: age, lifespan, sex, life stage / phase, developmental index, strength, speed, carrying capacity,
   capability gates (fire, writing, flight, swimming, digging, running, machines), sense-based detection, recognition
   and signalling between two bodies;
6. small fauna climate tables (which generic animals fit a planet).

### 1.2 What it does not simulate (owned elsewhere)

- Where the planet sits in the universe, its address, the mapping address -> overrides, the "life window"
  (`biosphere_from`, `minds_from`, `life_until` in years of the world time scale): **cosmos** subsystem
  (Python `sim/cosmos/service.py`, `sim/cosmos/habitat.py`).
- Weather over time, day/night, seasons as a time process: **environment/weather** (Python `sim/physics_link/weather.py`,
  `sim/space/environment.py`). The planet gives only climatology (annual mean and two solstice extremes).
- Detailed anatomy, wounds, physiology of a single body: **body** subsystem (`sim/body`). Life gives the species-level
  envelope (mass, limbs, hands, grip, senses, stages).
- Polities, settlements, population numbers: **society**. Life gives species profiles and shares.
- Languages and personal names: **names/language** subsystem. (Python generates a species name from syllables; see 3.30.)

### 1.3 Design properties to keep

- Pure functions of `(seed, planet_id, overrides)` (planet) and of `(seed, planet address, epoch, conditions)` (life).
  No global mutable state except memo caches. Query order never changes results.
- Three cost tiers: `may_have_life` (star + body only) < `describe` (star, body, interior, atmosphere) < `generate`
  (full surface). The numbers of a cheaper tier are bit-identical to the same fields of the more expensive tier.
- An override never shifts the random stream: every sampled quantity is drawn even if it is then replaced, so
  fixing one parameter leaves all other sampled parameters unchanged.

---------------------------------------------------------------------------------------------------------------

## 2. Data model

Units are in field names or comments. `f64` everywhere for physics; cell indices `u32`; ids are dense indices.

### 2.1 Constants (Python `sim/planet/base.py`)

~~~rust
pub const MODEL_VERSION: u32 = 2;
pub const G: f64 = 6.674e-11;          // m3 kg-1 s-2
pub const SIGMA: f64 = 5.670374e-8;    // W m-2 K-4
pub const M_SUN: f64 = 1.989e30;       // kg
pub const L_SUN: f64 = 3.828e26;       // W (exported, unused in formulas)
pub const AU: f64 = 1.496e11;          // m
pub const M_E: f64 = 5.972e24;         // kg
pub const R_E: f64 = 6.371e6;          // m
pub const G_E: f64 = 9.81;             // m s-2
pub const S_E: f64 = 1361.0;           // W m-2, solar constant at 1 flux_earth
pub const YEAR_S: f64 = 3.156e7;       // s; the year used for km3/yr discharge
pub const DAY_S: f64 = 86_400.0;       // s  (SI Brochure 9th ed.: 1 d = 86 400 s)
pub const LAKE_MIN_DEPTH_M: f64 = 120.0;   // a shallower depression on a ~50 000 km2 cell counts as silted up
pub const MAX_RELIEF_M: f64 = 8500.0;      // crust strength limit at 1 g
pub const MOON_MIN_GAP_HILL: f64 = 3.4641016151377544; // 2*sqrt(3) mutual Hill radii
~~~

### 2.2 Enumerations

~~~rust
/// Order is the stored numeric code (column "biome").
pub enum Biome { Ocean=0, SeaIce=1, Lake=2, IceSheet=3, Tundra=4, Taiga=5, TemperateForest=6, TemperateRainforest=7,
                 Grassland=8, Shrubland=9, Desert=10, Savanna=11, TropicalSeasonalForest=12, TropicalRainforest=13,
                 Alpine=14, Wetland=15, Barren=16 }
/// "Vegetated" set used by validate(): Taiga, TemperateForest, TemperateRainforest, TropicalSeasonalForest,
/// TropicalRainforest, Savanna, Wetland, Grassland, Shrubland, Tundra. (Desert and Alpine are NOT in it.)

/// Order is the stored index of the resource columns.
pub enum Resource { Iron, Copper, Tin, Coal, Oil, Salt, Uranium, FertileSoil, FreshWater }   // richness 0..=1

/// Plate-boundary kind nearest to a cell (column "boundary"), numeric codes as listed.
pub enum Boundary { None=0, Collision=1, Subduction=2, IslandArc=3, Ridge=4, Rift=5, Transform=6 }

pub enum SpectralClass { M, K, G, F, A }      // by Teff: <3700 M, <5200 K, <6000 G, <7500 F, else A
pub enum WaterState { None, Liquid, Frozen, Steam }
pub enum Volcanism { Low, Moderate, High, Extreme }
pub enum WorldType { Hothouse, Ice, Ocean, Desert, Terran }
pub enum SeaKind { Ocean, Sea, InlandSea }
pub enum LandKind { Continent, Island }
pub enum RiverEnd { Sea{cell:u32}, Lake{lake:u32}, Confluence{river:u32}, Endorheic{cell:Option<u32>} }
pub enum WaterBody { Sea, Lake }

/// Refinement levels: (number, sample spacing in km).
pub enum RefineLevel { Region=1 /*20.0*/, District=2 /*2.5*/, City=3 /*0.3*/, Street=4 /*0.01*/ }
~~~

### 2.3 Generation parameters (overrides)

~~~rust
/// Every field optional. Unknown keys are an error. Ranges are inclusive and validated before any work.
pub struct PlanetOverrides {
    pub subdiv: Option<u8>,               // 2..=7, default 5; cells n = 10*4^subdiv + 2
    pub star_mass: Option<f64>,           // Msun, 0.08..=8.0
    pub companion_mass: Option<f64>,      // Msun, 0.0..=8.0: a second star circled together with the first
    pub age_gyr: Option<f64>,             // 0.01..=14.0
    pub feh: Option<f64>,                 // [Fe/H] dex, -2.0..=1.0
    pub a_au: Option<f64>,                // 0.01..=100.0
    pub eccentricity: Option<f64>,        // 0.0..=0.95
    pub mass: Option<f64>,                // Earth masses, 0.01..=20.0
    pub cmf: Option<f64>,                 // core mass fraction, 0.01..=0.9
    pub water_fraction: Option<f64>,      // mass fraction of water, 0.0..=0.5
    pub rotation_h: Option<f64>,          // sidereal, 1.0..=1e5
    pub obliquity: Option<f64>,           // deg, 0.0..=180.0
    pub moons: Option<Vec<MoonSpec>>,     // explicit list; unstable explicit orbits are an error
    pub tectonics: Option<bool>,
    pub photosynthesis: Option<bool>,
    pub o2_bar: Option<f64>,              // 0.0..=10.0 (applies only when photosynthesis ends up true)
    pub n2_factor: Option<f64>,           // 0.0..=1000.0, multiplier of Earth N2 inventory
    pub co2_factor: Option<f64>,          // 0.0..=1000.0, multiplier of the 60 bar-equivalent CO2 inventory
    pub continental_fraction: Option<f64>,// 0.0..=1.0
    pub n_plates: Option<u32>,            // 1..=min(64, n_cells)
    pub rad_factor: Option<f64>,          // 0.0..=100.0, radiogenic abundance relative to Earth
}
pub struct MoonSpec { pub mass_ratio: f64 /* (0, 0.1] */, pub dist_r: f64 /* planet radii, (1, 1e4] */ }

/// Earth preset (Python EARTH): star_mass 1.0, age_gyr 4.57, feh 0.0, a_au 1.0, eccentricity 0.0167, mass 1.0,
/// cmf 0.325, water_fraction 2.3e-4, rotation_h 23.934, obliquity 23.44, moons [{0.0123, 60.3}], tectonics true,
/// photosynthesis true, o2_bar 0.2095, n2_factor 1.0, co2_factor 1.0, continental_fraction 0.40, n_plates 12,
/// rad_factor 1.0.
~~~

Validation rules (all produce a typed error, Python raises `ValueError`): numeric values must be finite and in range
(booleans are not numbers); `n_plates` integer in `1..=min(64, n)`; `tectonics`/`photosynthesis` strictly boolean;
each moon has exactly the two fields, finite, `0 < mass_ratio <= 0.1`, `1.0 < dist_r <= 1e4`.

### 2.4 Physical records

~~~rust
pub struct Star {
    pub mass_sun: f64, pub companion_mass_sun: f64, pub luminosity_sun: f64, pub radius_sun: f64, pub teff_k: f64,
    pub spectral_class: SpectralClass, pub age_gyr: f64, pub main_sequence_gyr: f64, pub feh: f64,
    pub hz_inner_au: f64, pub hz_outer_au: f64, pub frost_line_au: f64, pub disk_mass_sun: f64,
}
pub struct Moon { pub mass_ratio: f64, pub distance_km: f64, pub period_days: f64, pub tide_m: f64 }
pub struct Body {
    pub mass_earth: f64, pub radius_earth: f64, pub radius_km: f64, pub area_km2: f64, pub density_kg_m3: f64,
    pub gravity_ms2: f64, pub gravity_g: f64, pub escape_kms: f64,
    pub a_au: f64, pub eccentricity: f64, pub obliquity_deg: f64,
    pub rotation_h: f64,                 // sidereal
    pub solar_day_h: Option<f64>,        // None when synchronous (|1/sidereal_d - 1/year_d| < 1e-9)
    pub year_days: f64,                  // in 86 400 s days
    pub tidally_locked: bool, pub lock_time_gyr: f64,
    pub moons: Vec<Moon>,                // sorted by distance
    pub tide_range_m: f64,               // 2 * sum of equilibrium tide amplitudes
    pub static_tide_m: f64,              // permanent stellar bulge when locked, else 0
    pub cmf: f64, pub water_fraction: f64,
    pub flux_earth: f64,                 // orbit-averaged stellar flux, Earth = 1
}
pub struct Composition(pub Vec<(Oxide, f64)>);   // mass fractions, each rounded to 4 decimals, sum ~ 1
pub struct Interior {
    pub core_radius_fraction: f64, pub core_mass_fraction: f64,
    pub core: Composition,               // Fe, Ni, S_O_Si
    pub mantle: Composition,             // SiO2, MgO, FeO, Al2O3, CaO, other
    pub crust: Composition,              // SiO2, Al2O3, CaO, FeO, MgO, Na2O, K2O, other
    pub radiogenic_tw: f64, pub heat_tw: f64, pub heat_flow_w_m2: f64,
    pub plate_tectonics: bool, pub dynamo: bool, pub magnetic_field_ut: f64,
    pub volcanism: Volcanism, pub volcanism_index: f64,
}
pub struct Atmosphere {
    pub pressure_bar: f64,
    pub partial_bar: GasMap,             // N2, O2, Ar, CO2, H2O, CH4; only entries > 0 are present
    pub fractions: GasMap,               // partial / total
    pub albedo: f64, pub optical_depth: f64,
    pub t_equilibrium_k: f64, pub t_surface_k: f64, pub greenhouse_k: f64, pub t_boil_k: f64,
    pub water_state: WaterState,
    pub surface_water_km3: f64,          // 0 unless a condensed ocean exists
    pub life: bool, pub photosynthesis: bool, pub land_plants: bool,
    pub atmosphere_retention: f64,       // 0..1
}
~~~

### 2.5 The grid (shared, immutable, one per subdivision level)

~~~rust
pub struct Grid {
    pub subdiv: u8,
    pub n: usize,                        // 10*4^subdiv + 2  (162, 642, 2562, 10242, 40962, 163842 for 2..=7)
    pub xyz: Vec<[f64;3]>,               // unit vectors of cell centres (icosphere vertices)
    pub tris: Vec<[u32;3]>,              // 20*4^subdiv triangles
    pub nbr: Vec<SmallVec<[u32;6]>>,     // neighbours, ASCENDING index order; 12 cells have 5, the rest 6
    pub vtris: Vec<SmallVec<[u32;6]>>,   // triangles around each vertex, in triangle-index order
    pub frac: Vec<f64>,                  // cell area as a fraction of the sphere; sums to 1
    pub lat: Vec<f64>, pub lon: Vec<f64>,// degrees; lat = asin(z), lon = atan2(y, x)
    pub east: Vec<[f64;3]>, pub north: Vec<[f64;3]>,  // local tangent basis
    pub bucket: HashMap<(i32,i32), u32>, // 10-degree lat/lon bucket -> first cell index falling in it
    pub edge: f64,                       // mean angular distance (rad) from cell 0 to its neighbours
}
~~~

### 2.6 The planet

~~~rust
pub struct Planet {
    pub version: u32, pub seed: u64, pub planet_id: u64,
    pub overrides: PlanetOverrides,      // exactly as passed by the caller (part of the fingerprint)
    pub subdiv: u8,
    pub star: Star, pub body: Body, pub interior: Interior, pub atmosphere: Atmosphere,
    pub n_plates: u32,                   // 0 when there is no plate tectonics
    pub hadley_deg: f64,
    pub columns: Columns,
    pub rivers: Vec<River>, pub lakes: Vec<Lake>, pub seas: Vec<Sea>, pub continents: Vec<Landmass>,
    // derived, not serialized, not fingerprinted:
    grid: Arc<Grid>, caches: RefineCaches,
}

/// Struct-of-arrays, one entry per cell. Rounding (decimals) is part of the stored model, see 3.20.
pub struct Columns {
    pub elev_m: Vec<f64>,        // 1 dp; bed elevation relative to sea level (sea < 0; land > 0 when a sea exists)
    pub surface_m: Vec<f64>,     // 1 dp; water/filled surface: lake level on lake cells, 0 on sea cells
    pub sea: Vec<bool>, pub ice: Vec<bool>, pub wetland: Vec<bool>,
    pub sea_id: Vec<i32>, pub land_id: Vec<i32>,   // -1 = not applicable
    pub lake: Vec<i32>,          // lake id or -1
    pub river: Vec<i32>,         // river id or -1
    pub next: Vec<i32>,          // flow receiver cell or -1 (sink / sea cell / cut by boiling ground)
    pub flow_km3y: Vec<f64>,     // 3 dp; mean annual discharge leaving the cell
    pub plate: Vec<u32>, pub continental: Vec<bool>,
    pub boundary: Vec<Boundary>, pub boundary_dist: Vec<u8>,   // steps to nearest plate boundary, 99 = far (>9)
    pub volcano: Vec<f64>,       // 3 dp; 0..1 hotspot intensity
    pub t_mean_c: Vec<f64>, pub t_jan_c: Vec<f64>, pub t_jul_c: Vec<f64>,   // 2 dp, see 3.12 for the meaning
    pub precip_mm: Vec<f64>, pub pet_mm: Vec<f64>, pub runoff_mm: Vec<f64>, // 1 dp, mm/yr
    pub wind_u: Vec<f64>, pub wind_v: Vec<f64>,    // 3 dp; unit-less prevailing wind, east and north components
    pub biome: Vec<Biome>,
    pub res: [Vec<f64>; 9],      // 3 dp; indexed by Resource
}

pub struct River { pub id: u32, pub course: Vec<u32> /* source -> mouth */, pub length_cells: u32,
                   pub discharge_km3y: f64 /* 3 dp, at the mouth cell */, pub end: RiverEnd }
pub struct Lake  { pub id: u32, pub salt: bool /* kind "salt" == endorheic */, pub endorheic: bool,
                   pub cells: Vec<u32> /* sorted */, pub cells_n: u32, pub area_km2: f64 /* 1 dp */,
                   pub level_m: f64 /* 1 dp */, pub max_depth_m: f64 /* 1 dp */, pub outlet: Option<u32> }
pub struct Sea   { pub id: u32, pub kind: SeaKind, pub cells: Vec<u32>, pub area_km2: f64 /* 1 dp */,
                   pub max_depth_m: f64 /* 1 dp */, pub frozen_share: f64 /* 4 dp */ }
pub struct Landmass { pub id: u32, pub kind: LandKind, pub cells: Vec<u32>, pub area_km2: f64 /* 1 dp */,
                      pub max_elev_m: f64 /* 1 dp */ }
~~~

### 2.7 Query results

~~~rust
pub struct PlanetCard {                  // Planet::card()
    pub seed: u64, pub planet_id: u64, pub world_type: WorldType,
    pub star: Star, pub body: Body, pub interior: Interior, pub atmosphere: Atmosphere,
    pub surface: SurfaceSummary,
}
pub struct SurfaceSummary {
    pub cells: u32, pub km2_per_cell: f64,
    pub sea_fraction: f64, pub land_fraction: f64, pub ice_fraction: f64, pub lake_fraction: f64,
    pub n_plates: u32, pub n_seas: u32, pub n_landmasses: u32, pub n_rivers: u32, pub n_lakes: u32,
    pub max_elev_m: f64, pub min_elev_m: f64, pub t_min_c: f64, pub t_max_c: f64,   // extremes of t_mean_c
    pub land_precip_mm: f64,             // area-weighted over land cells
    pub biomes: BTreeMap<Biome, f64>,    // area share, 4 dp
}
pub struct CellView { /* index, lat, lon, area_km2, every non-resource column value, land: bool, neighbours */ }

pub struct Sample {                      // Planet::sample(lat, lon)
    pub lat: f64, pub lon: f64,
    pub owner: u32,                      // grid cell whose categorical data (biome, ice) apply here
    pub elev_m: f64,                     // 2 dp; bed elevation at the point
    pub land: bool,                      // false only in the sea
    pub water: Option<WaterBody>,
    pub depth_m: Option<f64>,            // lake depth at the point, >= 0.01, 2 dp; None outside lakes
    pub lake_depth_m: Option<f64>,       // area-weighted mean depth of the whole lake; None if unknown / not a lake
    pub river: bool, pub river_id: i32,  // true when the point is inside the bankfull channel
    pub river_dist_km: Option<f64>,      // 4 dp; distance to the nearest river polyline; None if in sea/lake or no river
    pub river_width_m: f64,              // 1 dp; bankfull width of that river (0 if none)
    pub t_mean_c: f64,                   // 2 dp
    pub precip_mm: f64,                  // 1 dp
    pub biome: Biome, pub ice: bool,
}
pub struct RefinedPatch {                // Planet::refine(lat, lon, level, n)
    pub lat: f64, pub lon: f64, pub level: RefineLevel, pub spacing_km: f64, pub n: u32, pub size_km: f64,
    pub samples: Vec<Vec<RefinedSample>>,   // n rows (south -> north), n columns (west -> east)
    pub owners: Vec<u32>,                // sorted unique owner cells
}
pub struct RefinedSample { pub s: Sample, pub river_visible: bool }
~~~

### 2.8 Life records

~~~rust
/// Address of a planet (owned by cosmos; life only hashes it).
pub struct PlanetRef { pub seed: u64, pub path: [i64;5] /* supercluster, cluster, galaxy, star, planet */,
                       pub planet_id: u64 }

/// The only input of life about a planet: a summary of the real generated planet (built by cosmos).
pub struct PlanetConditions {
    pub r#ref: PlanetRef,
    pub world_type: WorldType, pub star_class: SpectralClass, pub star_mass_sun: f64, pub star_age_gyr: f64,
    pub gravity_g: f64, pub pressure_bar: f64, pub o2_bar: f64, pub t_surface_k: f64,
    pub sea_fraction: f64, pub land_fraction: f64, pub ice_fraction: f64,
    pub hydrothermal_vents: bool,        // [NEW] planet vent rule and a sea (8.10; DECISIONS.md 41)
    pub solar_day_h: f64,                // rotation_h when the planet is tidally locked (solar day undefined)
    pub year_days: f64,
    pub has_life: bool, pub land_plants: bool,
    pub biosphere_from: Option<f64>, pub minds_from: Option<f64>, pub life_until: Option<f64>,  // world years
    pub fingerprint: Fingerprint,
}

pub enum Habitat { Land, Air, Water, Burrow }              // Python: "суша", "воздух", "вода", "нора"
pub enum Sense { Sight, Hearing, Smell, Vibration, Echolocation, Electroreception, Heat, Light }
pub enum Signal { Speech, Whistle, Gesture, SkinPattern, Scent, VibrationSignal, EchoSignal, ElectricSignal }
pub enum Social { Solitary, Families, Packs, Clans, Communes, Cities, Castes, Colonies, Swarm }
pub enum ReproMode { LiveBirth, Budding, Eggs, Spawn, Spores }
pub use we_contracts::scales::SexSystem;   // Two, Hermaphrodite, Unisex, Three, Four, Sequential, Swarm, Colony (defined in s01)
pub enum Diet { Omnivore, Gatherer, Herbivore, Frugivore, RootEater, FungusFarmer, Scavenger, Insectivore, Predator,
                Planktivore, FilterFeeder, Photosynth }
pub enum BodyPlan { Upright, Squat, Armored, ManyLegged, Burrower, Furred, Flyer, Cephalopod, Fishlike, Cetacean,
                    Polyp, Plantlike, Swarm }
pub enum Air { Thin, Dense, Dry, Normal, ToxicLowlands /* never produced by the current planet model */ }
pub enum StarLight { YellowDwarf, OrangeDwarf, RedDwarf, BlueStar, Binary /*unused*/, WhiteDwarf /*unused*/ }
pub enum Limit { NoFireUnderwater, VentsOnly, ThinAir, NoGrip, NoFineWork, NearlyImmobile, TightTunnels }
pub enum Capability { Fire, Write, Fly, Swim, Dig, Run, Machines }
pub enum Phase { Immature=0, Adolescent=1, Adult=2 }       // stage index 3 = Elder (age >= old)

/// Planet conditions re-expressed for species biology (Python card_of()).
pub struct BioCard { pub gravity: f64, pub temperature_c: f64, pub water: f64, pub air: Air, pub star: StarLight,
                     pub day_hours: f64, pub year_days: f64 }

/// Full generated species (Python "kind" dict of species._make).
pub struct Species {
    pub id: SpeciesId, pub name_seed: u64, pub plan: BodyPlan, pub habitat: Habitat,
    pub limbs: LimbLayout,               // descriptive in Python; enum per plan in Rust
    pub hands: u8,                       // number of independent holding limbs
    pub grip: f64,                       // 0..1 dexterity
    pub mass_kg: f64, pub cover: Cover,
    pub senses: BTreeMap<Sense, f64>,    // reach in metres (scene-scale)
    pub night_eyes: bool,
    pub comm: Vec<Signal>,               // usable signal channels, first is primary
    pub life_y: f64, pub teen_y: f64, pub adult_y: f64, pub old_y: f64,   // in the species' planet years
    pub stages: [StageName;4],           // the species' own stage names; template human: Child, Teen, Adult, Elder
    pub repro: (ReproMode, u32 /* litter */), pub sex_system: SexSystem,   // the list of sexes follows from it (table SexSystem -> sexes, 3.29); not stored
    pub diet: Diet, pub social: Social,
    pub fire: bool, pub tech_cap: u8,    // 0..=16
    pub speed: f64,                      // m/s-like walking pace scale (human 2.0)
    pub scene_group: u8,                 // typical group size met in one scene, >= 2
    pub growth: f64,                     // population growth pace multiplier (human 1.0)
    pub war: f64, pub plague: f64,       // society multipliers
    pub abundance: f64,                  // carrying-capacity multiplier (human 1.0)
    pub limits: Vec<Limit>,
}

/// Compact profile handed to society (Python SpeciesProfile). Derivable from Species.
pub struct SpeciesProfile {
    pub species_id: SpeciesId, pub is_template_human: bool, pub solo_mind: bool, pub name: String,
    pub habitat: ProfileHabitat,         // Land | Water | Underground  (Air maps to Land)
    pub diet: ProfileDiet,               // Omnivore | Herbivore | Fungivore | Carnivore | Filter | Chemotroph
    pub fire: bool, pub density: f64,
    pub communication: ProfileComm,      // Speech | Song | Sign | Chemical
    pub lifespan_y: f64, pub maturity_y: f64,
    pub o2_min_bar: f64, pub t_min_c: f64, pub t_max_c: f64, pub p_min_bar: f64, pub p_max_bar: f64,
    // [NEW] body data carried by the profile itself (DECISIONS.md 41); Python has none of these four
    pub mass_kg: f64,                    // typical adult mass, > 0
    pub sex_system: SexSystem,
    pub manipulator: f64,                // grip (dexterity), 0..=1
    pub tech_cap: u8,                    // highest tech tier the body allows, 0..=16
}

pub struct Biosphere { pub r#ref: PlanetRef, pub epoch: i64, pub year: f64,
                       pub species: Vec<SpeciesProfile>, pub shares: Vec<f64> /* > 0, sum exactly 1 */,
                       pub founder: bool /* Python first_life */ }

/// A drawn body: the contract record of s01. [NEW] (DECISIONS.md 41) It has the contract's two sexes and five life stages,
/// not the species' own names: sex = Female for an even sex_index, Male for an odd one (3.33). The index is not kept.
/// The species' own stage name of a body is biology::stage(species, age_years).
pub struct BodyDraft { pub species_id: SpeciesId, pub age_years: f64, pub span_years: f64,
                       pub sex: Sex /* Female | Male */,
                       pub stage: LifeStage /* Infant | Child | Youth | Adult | Elder */, pub phase: i32 /* 0..=2, Phase index */ }
pub struct BodyFacts { pub species_id: SpeciesId, pub is_template_human: bool, pub solo_mind: bool,
                       pub development: f64 /* Python "imprint", 0..1 */, pub age_years: f64 }
pub struct LifeConfig { pub human_share: f64 /* 0..=1, no default on purpose */ }
~~~

---------------------------------------------------------------------------------------------------------------

## 3. Algorithms

Helpers: `clamp(x, lo, hi)`; `gauss(mu, sigma)` = normal deviate; `U()` = uniform in [0, 1); `roundN` = round to N decimals.
Notation: `x = ov.key or expr` means "the override if the caller supplied it, otherwise `expr`" — and `expr` is still
evaluated (its random draws are consumed) in both cases.
Pipeline of `generate(seed, planet_id, overrides)` (each step detailed below):

~~~
ov      = validate(overrides)                       3.2
star    = make_star(stream "star")                  3.3
body    = make_planet(stream "planet", star)        3.4
inner   = make_interior(stream "interior")          3.5
atm     = make_atmosphere(stream "atmosphere")      3.6
rel     = make_relief(streams "relief", "relief-noise")           3.8
h, sea  = apply_sea_level(rel.h, area, atm.surface_water_km3)     3.9
h       = relief cap: x <= cap ? x : cap + 0.12*(x - cap),  cap = MAX_RELIEF_M / gravity_g      3.10
h       = erode(h, sea, wet = (water_state == Liquid))            3.11
clim    = make_climate(h, sea, heat_flow)                         3.12
hot[i]  = !sea[i] && max(tm, tj, td)[i] >= t_boil ; on hot cells precip = runoff = 0             3.13
hyd     = make_hydrology(h, sea, clim, area, wet = Liquid|Frozen, hot) ; h = hyd.h               3.14
rivers  = build_rivers(threshold = max(8.0, 0.0006 * area/n) km3/yr)                             3.15
ice, wetland                                                      3.16
res     = make_resources(stream "resources")                      3.17
biome   = classify_biome per cell                                 3.18
seas, continents = connected components                           3.19
round columns and records                                         3.20
~~~

### 3.1 Randomness

**Python.** Two independent mechanisms:

1. Planet: `stream(seed, planet_id, name)` = Mersenne Twister `random.Random(k)` where `k` is the first 8 bytes
   (big-endian) of `SHA-256("{seed}|{planet_id}|{name}")`. Stream names: `"star"`, `"planet"`, `"interior"`,
   `"atmosphere"`, `"relief"`, `"relief-noise"`, `"resources"`, `"refine-warp"`, `"refine-detail"`, `"meander:{cell}"`.
   `rng.random()` is the 53-bit MT float; `rng.uniform(a,b) = a + (b-a)*random()`; `rng.gauss` is CPython's
   paired Box-Muller (`x2pi = 2*pi*random(); g = sqrt(-2*ln(1 - random())); z = cos(x2pi)*g`, the `sin` partner is
   cached and returned by the next call).
2. Life: stateless keyed hash `h64(*key)` = first 8 bytes (big-endian) of `BLAKE2b-64(JSON(key tuple))` with compact
   separators and non-ASCII kept; `unit(*key) = h64 / 2^64`; `choose(options, *key) = options[h64 % len]`.

**Rust.** Bit parity with Python planets is NOT required (rewrite from scratch); statistical behaviour and the
draw structure are. Requirements:

- One engine-wide keyed, counter-free hash `h64(domain: &str, parts: &[Key]) -> u64` (e.g. BLAKE3 or SipHash-2-4-128
  truncated; fixed in the core crate and versioned). `unit = (h64 >> 11) as f64 / 2^53`.
- `stream(seed, planet_id, name)` = a small fast PRNG (ChaCha8 or PCG64) seeded from `h64("planet-stream", [seed,
  planet_id, name])`. Normal deviates via a fixed, documented algorithm (Box-Muller without caching, two uniforms per
  deviate) so the draw count is data-independent.
- Draw-order discipline (keep): every sampled value is drawn unconditionally in the fixed order listed in each
  section, then replaced by the override if present. Exceptions inherited from Python: moon count/specs are not
  drawn when `moons` is given; plate-related draws are skipped when there is no tectonics.
- **[NEW]** An optional feature `py-compat-rng` may implement MT19937 + CPython gauss + SHA-256/BLAKE2b keying to
  reproduce Python planets bit-for-bit for cross-validation. Not part of the default build.

### 3.2 Overrides

See 2.3. `subdiv` defaults to 5 and must be an integer 2..=7. Unknown key -> error listing the keys. The caller's
overrides (without the defaulted subdiv) are stored in the planet and are part of the fingerprint.

### 3.3 Star (stream "star"; draws: u, age_u, gauss)

~~~
lum_ms(m) = 0.23*m^2.3   if m < 0.43
          = m^4          if m < 2.0
          = 1.4*m^3.5    otherwise                                (main-sequence luminosity, Lsun)

u       = U()
sampled = (a^-1.3 + u*(b^-1.3 - a^-1.3))^(-1/1.3),  a = 0.35, b = 1.45    // power-law IMF slope -2.3 on [0.35, 1.45] Msun
mass    = ov.star_mass or sampled
lms     = lum_ms(mass)
t_ms    = 10.0 * mass / lms                                       // main-sequence lifetime, Gyr
age_u   = U()
age     = ov.age_gyr or 0.6 + age_u*(max(1.0, min(10.5, 0.9*t_ms)) - 0.6)
feh     = ov.feh or clamp(gauss(0.0, 0.2), -0.6, 0.4)
lum     = lms / max(0.2, 1.0 + 0.4*(1.0 - age/(0.457*t_ms)))      // brightening with age; Sun at 4.57 Gyr -> exactly 1
radius  = mass^0.8
teff    = 5772.0 * (lum / radius^2)^0.25
class   = M if teff < 3700, K if < 5200, G if < 6000, F if < 7500, else A
hz_inner_au   = sqrt(lum / 1.107)        // runaway-greenhouse flux limit   [ATTR: Kopparapu et al. 2013]
hz_outer_au   = sqrt(lum / 0.356)        // maximum-greenhouse flux limit   [ATTR: Kopparapu et al. 2013]
frost_line_au = 2.7 * sqrt(lum)          // [ATTR: Hayashi 1981 snow line scaled by luminosity]
disk_mass_sun = 0.01 * mass * 10^feh
~~~

### 3.4 Planet body and orbit (stream "planet")

Draw order: `u_a`; gauss (ecc); gauss (mass); gauss (cmf); gauss (water); gauss (rotation); `U()` (obliquity branch);
gauss or `U()` (obliquity); then, only when `moons` is not overridden: `U()` (count) and per moon gauss + `U()`.

~~~
lo = 0.75*hz_inner ; hi = 1.5*hz_outer
a      = ov.a_au or lo*(hi/lo)^u_a                                 // log-uniform across a widened HZ
ecc    = ov.eccentricity or min(0.35, |gauss(0, 0.05)|)
mass   = ov.mass or clamp(exp(gauss(0, 0.75)) * 10^(0.5*feh), 0.08, 8.0)        // Earth masses
cmf    = ov.cmf or clamp(0.30 + 0.12*feh + gauss(0, 0.05), 0.10, 0.60)
lw     = -3.6 + gauss(0, 0.7) + 0.5*clamp(log10(a/frost_line) + 0.4, -0.5, 1.5)
water  = ov.water_fraction or 10^clamp(lw, -6.0, -1.6)
radius_e = (1.07 - 0.21*cmf) * mass^(1/3.7) * (1.0 + 0.5*water)    // [ATTR: Zeng, Sasselov & Jacobsen 2016]
m_kg = mass*M_E ; r_m = radius_e*R_E
g        = G*m_kg/r_m^2 ;  gravity_g = g/G_E
density  = m_kg / (4/3*pi*r_m^3)
year_days = 365.25*sqrt(a^3/(star.mass_sun + star.companion_mass_sun))   // tides, lock and Hill radius: the same sum
rot      = ov.rotation_h or clamp(exp(gauss(ln 20.0, 0.6)), 6.0, 120.0)         // hours
obl_s    = |gauss(23.0, 12.0)| with probability 0.7, else U()*85.0
obl      = ov.obliquity or min(85.0, obl_s)

// tidal locking (Q = 100, k2 = 0.3, moment of inertia 0.33 M R^2)   [ATTR: Gladman et al. 1996 / Peale 1977]
omega    = 2*pi/(rot*3600) ; a_m = a*AU ; I = 0.33*m_kg*r_m^2
t_lock_s = omega * a_m^6 * I * 100.0 / (3*G*(star.mass_sun*M_SUN)^2 * 0.3 * r_m^5)
lock_time_gyr = t_lock_s / YEAR_S / 1e9
locked   = (rotation_h not overridden) && lock_time_gyr < star.age_gyr
if locked: rot = year_days*24.0 ; if obliquity not overridden: obl = 0.0
sidereal_d  = rot/24
solar_day_h = None if |1/sidereal_d - 1/year_days| < 1e-9 else 24.0/|1/sidereal_d - 1/year_days|
hill = a_m*(1 - ecc)*(m_kg/(3*star.mass_sun*M_SUN))^(1/3)          // metres

// moons
if moons overridden: specs = given
else: k = U(); count = 0 if k < 0.35, 1 if k < 0.75, 2 if k < 0.90, else 3; if locked: count = 0
      each: mass_ratio = clamp(10^gauss(-3.0, 0.7), 1e-5, 0.03), dist_r = 5.0 + U()*70.0
roche     = 2.44*r_m
star_tide = (star.mass_sun*M_SUN/m_kg) * (r_m/a_m)^3 * r_m          // equilibrium tide amplitude, m
tide      = locked ? star_tide*min(1.0, 3.0*ecc) : star_tide        // locked: bulge is static, only libration remains
prev = None
for spec in specs sorted by (dist_r, mass_ratio):
    d = spec.dist_r * r_m
    if d < 1.05*roche or d > 0.45*hill: skip                        // silently, even when explicit
    if prev: r_hill = ((prev.mr + mr)/3)^(1/3) * 0.5*(prev.d + d)
             if d - prev.d < MOON_MIN_GAP_HILL*r_hill:              // [ATTR: Gladman 1993 two-planet Hill stability]
                 explicit moons -> ERROR "moon orbits unstable"; sampled -> skip
    prev = (d, mr)
    period = 2*pi*sqrt(d^3/(G*m_kg*(1 + mr)))
    h = mr*(r_m/d)^3*r_m ; tide += h
    push Moon{mass_ratio: mr, distance_km: d/1000, period_days: period/DAY_S, tide_m: h}

area_km2      = 4*pi*(r_m/1000)^2
escape_kms    = sqrt(2*G*m_kg/r_m)/1000
tide_range_m  = 2.0*tide
static_tide_m = locked ? 2.0*star_tide : 0.0
flux_earth    = star.luminosity_sun / (a^2 * sqrt(1 - ecc^2))       // orbit-averaged
~~~

### 3.5 Interior (stream "interior"; draws: gauss, U (rad), U (chance))

~~~
core_r  = 0.96*sqrt(cmf)                                            // core radius fraction
mg_si   = clamp(1.05 + 0.25*feh + gauss(0, 0.08), 0.7, 1.5)
mantle  = normalize{SiO2 0.45, MgO 0.38*mg_si/1.05, FeO 0.08*(1 + 0.5*feh), Al2O3 0.045, CaO 0.035, other 0.01}
rad_factor = ov.rad_factor or 10^(0.3*feh) * (0.7 + 0.7*U())
decay   = sum f*exp(lambda*(4.5 - age)) over (f, lambda per Gyr):
          (0.39, 0.155)  // 238U   (0.02, 0.985)  // 235U   (0.40, 0.0495)  // 232Th   (0.19, 0.555)  // 40K
power_rad = (1 - cmf)*m_kg * 5e-12 * rad_factor * decay             // W   (5e-12 W/kg present-day mantle heating)
power     = 2.3*power_rad                                           // + secular cooling
q         = power / (area_km2*1e6)                                  // W/m2 (Earth: 0.0893; reference 0.087)
mobile    = 0.3 <= mass_earth <= 6.0 && q >= 0.035 && water_fraction >= 1e-5 && flux_earth < 1.15
chance    = U() < 0.85
tectonics = ov.tectonics or (mobile && chance)
crust     = normalize{SiO2 tect?0.60:0.49, Al2O3 0.16, CaO tect?0.065:0.10, FeO tect?0.07:0.12,
                      MgO tect?0.045:0.08, Na2O 0.03, K2O tect?0.025:0.006, other 0.015}
core      = normalize{Fe 0.85, Ni 0.05, S_O_Si 0.10}
dynamo    = cmf >= 0.12 && rotation_h < 1200.0 && (tectonics || q >= 0.06)
field_ut  = dynamo ? 31.0*(core_r/0.546)^3 * mass_earth^0.3 * (q/0.087)^(1/3) * min(1.0, (24.0/rotation_h)^0.25) : 0
volc_idx  = q/0.087 * (tectonics ? 1.0 : 0.4)
volcanism = Extreme if volc_idx > 2.5, High if > 1.4, Moderate if > 0.5, else Low
radiogenic_tw = power_rad/1e12 ; heat_tw = power/1e12
~~~
`normalize` divides by the sum and rounds each fraction to 4 decimals.

### 3.6 Atmosphere, water state, life (stream "atmosphere")

Draw order: `uniform(ln 0.3, ln 3.0)` (N2), same (CO2), then — after the first climate solve —
`u_life = U()`, `u_photo = U()`, `u_ox = gauss(2.4, 0.6)`, `u_f = U()` (always drawn).

Thermodynamic helpers:
~~~
es_bar(T)   = 1.01325*exp(40660.0/8.314*(1/373.15 - 1/max(T, 120.0)))          // water saturation pressure, bar
boiling_k(p)= 273.16                         if p <= 0.00612                    // below the triple point
            = min(647.0, 1/inv) if inv > 0 else 647.0,   inv = 1/373.15 - 8.314/40660.0*ln(p/1.01325)
co2_cap(T)  = 1.013*exp(clamp(3138.0*(1/194.7 - 1/max(T, 60.0)), -60.0, 12.0))  // CO2 condensation limit, bar
~~~

Grey radiative-equilibrium surface temperature for a trial temperature `t`:
~~~
radiative(t, s, p_bg, pco2, wet, p_ocean, ch4) -> (T_surface, tau, albedo, p_total, p_vapour)
  if wet: pv   = min(p_ocean, 0.8*es_bar(t))
          th2o = 0.56*(min(es_bar(t), 220.0)/es_bar(288.0))^0.55
  else:   pv = 0, th2o = 0
  p    = p_bg + pco2 + pv
  tco2 = 0.2*ln(1 + pco2/1e-4) + 0.5*pco2
  tau  = (tco2 + th2o + 80.0*ch4) * max(0.05, p > 0 ? p^0.2 : 0.05)
  if wet: ice = clamp((272.0 - t)/25.0, 0, 1)
          alb = 0.30 + 0.32*ice + (t > 330 ? min(0.2, (t - 330.0)/300.0) : 0)       // ice-albedo + steam clouds
  else:   alb = 0.15 + 0.55*min(1.0, p/30.0)                                         // thick dry air is bright
  teq  = 278.6*(s*(1 - alb))^0.25
  T    = teq*(1 + 0.75*tau)^0.25
~~~
`roots(f)`: all stable fixed points of `f(T) = T` on 130..1800 K: scan `T` in 5 K steps from 135; wherever
`f(T_prev) - T_prev > 0 >= f(T) - T`, bisect 28 times; return the list in ascending order.

Inventories:
~~~
s = flux_earth ; g_rel = gravity_g ; age = star.age_gyr ; v_rel = escape_kms/11.186
xuv    = (0.6/star.mass)^2 if star.mass < 0.6 else 1.0                              // active M dwarfs
loss   = 0.03*sqrt(s)*xuv / max(v_rel, 0.05)^6 * (dynamo ? 1.0 : 3.0) * age/4.5
retain = exp(-loss)
fn = ov.n2_factor or exp(uniform(ln 0.3, ln 3.0)) ; fc = ov.co2_factor or same
p_n2    = 0.78*fn*g_rel^2*retain
p_ar    = 0.0093*g_rel^2*retain*clamp(age/4.5, 0.2, 2.0)
co2_inv = 60.0*fc*g_rel^2*retain                                                    // bar if fully outgassed
m_w     = water_fraction*mass_earth*M_E                                             // kg
p_ocean = m_w*gravity_ms2/(area_km2*1e6)/1e5 * retain                               // bar of water column
v_out   = clamp(heat_flow/0.087, 0.2, 5.0)
wet_co2(t) = tectonics ? min(co2_inv, 2.8e-4*v_out^(1/0.3)*exp(-(t - 288.0)/(0.3*13.7)), co2_cap(t))
                       : min(0.02*co2_inv, co2_cap(t))
           // carbonate-silicate thermostat  [ATTR: Walker, Hays & Kasting 1981; beta 0.3, 13.7 K e-fold]
~~~

`solve(p_bg, ch4)`:
~~~
result = None ; state = None
if p_ocean > 0.05 && s < 1.107:                                   // an ocean can condense
    f(t)   = radiative(t, s, p_bg, wet_co2(t), wet=true, p_ocean, ch4).T
    usable = roots(f) filtered by  r < boiling_k(p_bg + wet_co2(r) + min(p_ocean, 0.8*es_bar(r)))
    if usable non-empty:
        t = the usable root closest to 288.0 K ; pc = wet_co2(t)
        (_, tau, alb, p, pv) = radiative(t, ...)
        if !(p < 0.00612 && t > 273.15):                          // not below the triple point while warm
            state  = t >= 240.0 ? Liquid : Frozen
            result = {t, pco2: pc, pv, tau, alb, p, p_ocean}
if result is None:                                                // dry / steam branch
    remnant = 0
    if p_ocean > 0.05: remnant = p_ocean*exp(-age/0.35) ; state = Steam          // steam escapes with e-fold 0.35 Gyr
    pc = co2_inv
    repeat up to 6 times:
        f(t) = radiative(t, s, p_bg + remnant, pc, wet=false, 0, ch4).T
        t    = max(roots(f)), or f(300.0) if there are no roots
        sat  = es_bar(t)
        if remnant <= sat: break
        remnant = sat                                             // excess vapour condenses and is lost
    remnant = min(remnant, es_bar(t))
    (_, tau, alb, p, _) = radiative(t, s, p_bg + remnant, pc, false, 0, ch4)
    if state == Steam && t < boiling_k(p): state = None           // traces of vapour, no boiling ocean
    result = {t, pco2: pc, pv: remnant, tau, alb, p, p_ocean: 0}
result.state = state
~~~

Life and oxygen:
~~~
bg    = p_n2 + p_ar
first = solve(bg, 0)
life = photo = false ; o2 = ch4 = 0
if first.state == Liquid && 255.0 < first.t < 345.0 && age > 0.7:
    life  = u_life  < 1 - exp(-(age - 0.4)/0.6)                   // abiogenesis: e-fold 0.6 Gyr after 0.4 Gyr
    photo = life && u_photo < 1 - exp(-max(age - 1.0, 0)/1.2)     // oxygenic photosynthesis
if ov.photosynthesis is set: photo = ov.photosynthesis && first.state == Liquid ; life = life || photo
if photo:
    t_ox = max(1.0, u_ox)                                         // Gyr until the oxidation event
    if age > t_ox: o2 = 0.21*(1 - exp(-(age - t_ox)/0.6))*(0.5 + 0.9*u_f)
    if ov.o2_bar is set: o2 = ov.o2_bar
    ch4 = 1.7e-6
else if life: ch4 = 1e-5                                          // anoxic biosphere: methane greenhouse
final = (o2 > 0 || ch4 > 0) ? solve(bg + o2, ch4) : first
if final.state != Liquid && (o2 > 0 || photo):                    // the biosphere would destroy its own ocean
    o2 = 0 ; photo = life = false ; ch4 = 0 ; final = first (re-solved without biogenic gases)

gases = {N2: p_n2, O2: o2, Ar: p_ar, CO2: final.pco2, H2O: final.pv, CH4: ch4} ; total = sum
t_equilibrium_k   = 278.6*(s*(1 - final.alb))^0.25
t_surface_k       = final.t ; greenhouse_k = t_surface - t_equilibrium
t_boil_k          = boiling_k(total)
surface_water_km3 = final.p_ocean > 0 ? m_w/1e12*retain : 0      // 1 km3 of water = 1e12 kg
land_plants       = photo && o2 >= 0.03
~~~

Cheap pre-check `may_have_life`: compute star and body only; return false if `flux_earth >= 1.107`; otherwise
return `photosynthesis is overridden || star.age_gyr > 0.7`. False guarantees `atmosphere.life == false`.

### 3.7 Grid and noise

**Icosphere.** 12 base vertices (normalized), in this order, with `t = (1 + sqrt 5)/2`:
`(-1,t,0) (1,t,0) (-1,-t,0) (1,-t,0) (0,-1,t) (0,1,t) (0,-1,-t) (0,1,-t) (t,0,-1) (t,0,1) (-t,0,-1) (-t,0,1)`.
20 faces: `(0,11,5) (0,5,1) (0,1,7) (0,7,10) (0,10,11) (1,5,9) (5,11,4) (11,10,2) (10,7,6) (7,1,8) (3,9,4) (3,4,2)
(3,2,6) (3,6,8) (3,8,9) (4,9,5) (2,4,11) (6,2,10) (8,6,7) (9,8,1)`.
Each subdivision replaces face `(a,b,c)` by `(a,ab,ca) (b,bc,ab) (c,ca,bc) (ab,bc,ca)` where `ab` is the normalized
midpoint (created once per undirected edge, appended in order of first use: ab, bc, ca per face). Vertex order is
part of the model (cell indices are public).

Per vertex: neighbours = vertices sharing a triangle, sorted ascending. Cell area = one third of the spherical area
of each incident triangle, spherical excess by Van Oosterom-Strackee:
`E = 2*atan2(|a . (b x c)|, 1 + a.b + b.c + c.a)`; `frac = area / sum`.
`lat = deg(asin(clamp(z,-1,1)))`, `lon = deg(atan2(y, x))`; `east = (-sin lon, cos lon, 0)`,
`north = (-sin lat cos lon, -sin lat sin lon, cos lat)`.
`bucket[(floor((lat+90)/10), floor((lon+180)/10))]` = first (lowest-index) cell in that 10-degree box.
`edge` = mean of `acos(xyz[0] . xyz[j])` over neighbours `j` of cell 0.
Reference values: subdiv 2: n 162, edge 0.27678718 rad; 3: 642, 0.13839359; 4: 2562, 0.06919679; 5: 10242,
0.03459840; frac min/max at subdiv 5: 7.5505e-5 / 1.17536e-4; always exactly 12 cells with 5 neighbours.

`nearest_xyz(p)`: start at the bucket cell of `p` (cell 0 if the bucket is empty), then steepest ascent on the dot
product: move to the neighbour of the current cell with the largest dot product (first such in ascending index order
on ties) while it is strictly larger than the current one. On the icosphere this
returns the global nearest vertex (tested against brute force).

`barycentric(i, p)`: among triangles around vertex `i` (in `vtris` order) compute unnormalized weights
`wa = p . (b x c)`, `wb = p . (c x a)`, `wc = p . (a x b)`, normalize by their sum (skip a zero sum); keep the triangle
with the largest minimum weight, stop at the first triangle whose minimum is >= 0. Clamp negative weights to 0 and
renormalize. Returns `(ia, ib, ic, wa, wb, wc)`.

**Value noise** `Noise(rng)`: permutation `p` = Fisher-Yates of 0..255 (`for i in 255..=1: j = floor(U()*(i+1)); swap`),
duplicated to 512 entries; 256 values `v[k] = 2*U() - 1`.
`at(x,y,z)`: lattice cell `xi = floor(x) & 255` etc., fractional parts smoothed by `s(f) = f*f*(3 - 2f)`; corner
hash (all indices masked `& 511`): `a = p[xi] + yi`, `b = p[xi+1] + yi`, `aa = p[a] + zi`, `ab = p[a+1] + zi`,
`ba = p[b] + zi`, `bb = p[b+1] + zi`; corner values `v[p[aa]], v[p[ba]], v[p[ab]], v[p[bb]]` at z and the same
with `+1` inside `p[..]` at z+1; trilinear interpolation (x, then y, then z).
`fbm(x,y,z, octaves, freq=1, gain=0.5)`: `sum_k amp_k*at(x*f_k + 17.3k, y*f_k - 9.1k, z*f_k + 4.7k) / sum_k amp_k`
with `amp_0 = 1, amp_{k+1} = amp_k*gain`, `f_0 = freq, f_{k+1} = 2 f_k`. Range about [-1, 1].

### 3.8 Plates and relief (streams "relief" and "relief-noise")

~~~
gs    = clamp(1/gravity_g, 0.25, 3.0)                          // relief scales inversely with gravity
k     = tectonics ? (ov.n_plates or 6 + floor(U()*13)) : 1     // 6..18 plates; the draw happens even if overridden
field[i] = noise.fbm(x+3.1, y-1.7, z+0.4, 6, freq 1.6)         // continental-scale field
rough[i] = noise.fbm(x-5.3, y+2.2, z+8.1, 6, freq 3.4)         // roughness
~~~

**With tectonics.**
1. Plates (`grow_plates`): draw `k` distinct seed cells (`floor(U()*n)`, redraw on repeats); per-plate weight
   `1.0 + 0.6*U()` (drawn after all seeds). Multi-source Dijkstra from all seeds (heap ordered by (cost, plate, cell)):
   a popped unassigned cell joins the plate; each unassigned neighbour `j` is pushed with
   `cost + weight[c]*(1.0 + 0.8*|noise.at(3.1*xyz[j])|)`.
2. Continents: per-plate bias `gauss(0, 0.22)` (k draws); `score[i] = field[i] + bias[plate[i]]`;
   `target = ov.continental_fraction or clamp(0.40*min(1, age/3.0)*(0.6 + 0.8*U()), 0.08, 0.6)` (draw always);
   cells sorted by (-score, index) become continental until the accumulated `frac` reaches `target`.
3. Plate motion: per plate an Euler vector = random unit vector (3 gauss, normalized; `r = 1` if zero) times
   `w = 1.0 + 9.0*U()`; cell velocity `vel = pole x xyz`.
4. Boundary classification, for each cell `i` and each neighbour `j` (ascending) on a different plate:
   `d = xyz[j] - xyz[i]`, `r = |d|`, `rel = vel[i] - vel[j]`, `c = (rel . d)/r` (positive = converging),
   `speed = |rel|` (1 if zero). Skip if `|c| <= |best[i]|` and a kind is already set. Otherwise `best[i] = c` and
   - `|c|/speed < 0.3` -> Transform (6);
   - `c > 0`: Collision (1) if both continental, IslandArc (3) if both oceanic, else Subduction (2);
   - `c <= 0`: Rift (5) if both continental, else Ridge (4);
   - `strength[i] = clamp(|c|/8.0, 0.15, 1.0)`.
5. Distance field: BFS from all boundary cells (in index order), `dist` up to 9 steps; reached cells inherit `kind`
   and `strength` of the cell they were reached from; unreached cells keep `dist = 99`, `kind = None`.
6. Base elevation (m), `d = dist`, `s = strength`:
   ~~~
   base = continental ? 500 : -4200
   Collision:  base += 5200*s*exp(-(d/2.2)^2)
   Subduction: continental: base += 3200*s*exp(-((d-1)/1.8)^2)      // coastal range
               oceanic:     base -= 2600*s*exp(-(d/1.0)^2)          // trench
   IslandArc:  base += 3300*s*exp(-((d-1.2)/0.9)^2) ; base -= 2000*s*exp(-(d/0.7)^2)
   Ridge (oceanic cells only): base += 2400*exp(-d/2.2)
   Rift:       base -= 700*exp(-d/1.2)
   ~~~
7. Two smoothing passes: `h[i] = 0.5*h[i] + 0.5*mean(h[neighbours])` (Jacobi, from the previous array).
8. Detail: continental `h += 1100*rough + 500*field`; oceanic `h += 420*rough`.

**Without tectonics (stagnant lid).** `k = 1`, all cells plate 0, no boundaries.
Random axis = normalized 3 gauss; `dich = xyz . axis`;
`h = 1800*tanh(2.5*dich) + 2600*field + 900*rough`; `continental = dich > 0` (hemispheric dichotomy).
Impact basins: count `floor(4 + U()*8)`; each: centre = `xyz[floor(U()*n)]`, `radius = 0.12 + 0.35*U()` rad,
`depth = 1200 + 2600*U()` m; for cells with `dot > cos(radius)`: `ang = acos(dot)/radius`;
`h -= depth*(1 - ang^2) - 0.25*depth*exp(-((ang - 1)/0.12)^2)` (bowl plus raised rim).

**Hotspot volcanoes (both cases).** `hotspots = floor(2 + U()*6*clamp(volcanism_index, 0.3, 2.0))`. Each:
start cell `floor(U()*n)`; chain `length = tectonics ? 1 + floor(U()*6) : 1` (draw only with tectonics);
`peak = (tectonics ? 5600 : 7000)*(0.7 + 0.5*U())`; for `step in 0..length`: `amp = peak*(1 - step/(length+1))`;
`h[i] += amp`, `volcano[i] = max(volcano[i], amp/peak)`; each neighbour: `h += 0.35*amp`,
`volcano = max(volcano, 0.35*amp/peak)`; then move to a random neighbour `nbr[floor(U()*len)]` (drawn every step).

Finally `h *= gs`. Output: `h, plate, cont, kind, strength, dist, volcano, n_plates (0 if no tectonics)`.

### 3.9 Sea level from water volume

`apply_sea_level(grid, h, area_km2, volume_km3) -> (h_relative, sea_mask, level)`

- `volume <= 0`: subtract the area-weighted mean elevation; no sea.
- Otherwise flood from the deepest cell (ties by index) with a min-heap on elevation, tracking flooded area and
  volume; only cells connected to the growing ocean are flooded (isolated basins stay land):
  ~~~
  level = h[start]; acc_area = acc_vol = 0
  pop (hi, i):  a = frac[i]*area_km2
      if hi > level:  add = acc_area*(hi - level)/1000              // raise the whole ocean to hi (km3)
                      if acc_vol + add >= volume: level += (volume - acc_vol)/acc_area*1000 ; done
                      acc_vol += add ; level = hi
      else:           acc_vol += a*(level - hi)/1000                // cell below current level
      acc_area += a ; joined[i] = true
      if acc_vol >= volume: level -= (acc_vol - volume)/acc_area*1000 ; done
      push unseen neighbours
  if heap exhausted: level += (volume - acc_vol)/acc_area*1000       // water world
  out[i] = h[i] - level
  sea[i] = joined[i] && out[i] < 0
  sea cells: out = min(out, -1.0) ; land cells: out = max(out, +1.0)
  ~~~
  Volume is conserved within 2 % (test). Note the +1 m floor on land: unconnected sub-sea-level basins are lifted
  to +1 m (see 7.3).

### 3.10 Relief cap

`cap = MAX_RELIEF_M / gravity_g`; elevations above `cap` are compressed: `cap + 0.12*(x - cap)`.

### 3.11 Erosion (two implicit stream-power steps)   [ATTR: priority-flood, Barnes et al. 2014; implicit stream power, Braun & Willett 2013]

Skipped unless water is liquid and a sea exists. Helpers shared with hydrology:

- `flood(h, sea) -> (filled, order)`: priority-flood from all sea cells (or, with no sea, from the lowest cell) with
  `eps = 0.01` m: a newly reached cell gets `filled = h[j] if h[j] > f + eps else f + eps`. `order` = pop order
  (downstream first).
- `receivers(filled, skip) -> rec`: for every non-skipped cell the neighbour maximizing `drop^2/dist^2` among those
  with `drop = filled[i] - filled[j] > 0` (chord distance between unit vectors); `-1` if none.

Two iterations:
~~~
filled, order = flood(h, sea) ; rec = receivers(filled, skip = sea)
acc[i] = 1 for all ; for i in reverse(order): acc[rec[i]] += acc[i]          // drainage area in cells
new = filled
for i in order (downstream first): if rec[i] >= 0 and !sea[i]:
    c = 0.02*sqrt(acc[i])
    new[i] = max(1.0, (filled[i] + c*new[rec[i]])/(1 + c))
    if new[i] <= new[rec[i]]: new[i] = new[rec[i]] + 0.01
h[i] = (sea[i] or filled[i] > h[i] + 0.02) ? h[i] : new[i]                    // depressions are left untouched
~~~

### 3.12 Climate

Inputs: grid, body, atmosphere, `h`, `sea`, heat flow. `wet = water_state in {Liquid, Frozen}`.

**Distance to sea** `dist`: BFS from sea cells, capped at 6 steps (beyond: 99).

**Insolation tables** for integer latitudes -90..90 (index `d = lat + 90`):
~~~
daily_insolation(phi, delta):                                     // relative to the global mean = 1
    phi = clamp(phi, -1.5691, 1.5691) ; c = clamp(-tan(phi)*tan(delta), -1, 1) ; H = acos(c)
    q = (H*sin(phi)*sin(delta) + cos(phi)*cos(delta)*sin(H))/pi ; return 4*max(q, 0)
tab_m[d] = mean over m = 0..11 of daily_insolation(phi, obl*sin(2*pi*(m + 0.5)/12))      // annual mean
tab_j[d] = daily_insolation(phi, +obl)                            // northern-summer solstice ("jul")
tab_d[d] = daily_insolation(phi, -obl)                            // southern-summer solstice ("jan")
~~~
(Eccentricity is not used for seasons.)

**Temperature.**
~~~
damp   = clamp(max(p_bar, 1e-4)^-0.35, 0.2, 1.6)
rot    = clamp((24/max(rotation_h, 1))^0.15, 0.6, 1.4)
k_lat  = 70.0*damp*rot                                            // K per unit of relative insolation
season = 45.0*clamp(max(p_bar, 1e-4)^-0.3, 0.15, 1.4)*(1 - exp(-year_days/120))
lapse  = 6.5*gravity_g*(wet ? 1.0 : 1.5)*min(1.0, p_bar/0.1)      // K/km
k_lock = 45.0/(1 + p_bar)
carry  = p_bar/(p_bar + 0.1)                                      // share of heat redistributed by the air
absorbed = S_E*flux_earth*(1 - albedo)                            // W/m2 at the substellar point
t_night  = (max(heat_flow, 1e-3)/SIGMA)^0.25                      // airless night side is warmed by the interior only

per cell:
  tidally locked (substellar point = +x axis):
      mixed = ts + k_lock*(4*max(x, 0) - 1)
      rad   = max(t_night, (absorbed*max(x, 0)/SIGMA)^0.25)
      tm = tj = td = carry*mixed + (1 - carry)*rad
  otherwise:
      idx  = round_half_even(lat + 90) ; sm = tab_m[idx]
      base = ts + k_lat*(sm - 1)
      cc   = sea ? 0.25 : 0.25 + 0.75*min(1, dist/5)              // continentality
      tm = base ; tj = base + season*cc*(tab_j[idx] - sm) ; td = base + season*cc*(tab_d[idx] - sm)
  all three -= lapse*max(h, 0)/1000

shift = (ts - sum(tm*frac)) * (locked ? carry : 1)                // re-anchor the global mean to t_surface_k
all three = max(30.0, value + shift)
sea cells: all three = min(value, t_boil - 1.0)
~~~
Column naming: `t_jul_c` = `tj` (declination +obliquity), `t_jan_c` = `td` (declination -obliquity).

**Circulation.** `hadley = clamp(30*(max(rotation_h, 1)/24)^0.33, 20, 85)` deg; `ferrel = min(88, 2*hadley)`.
Prevailing wind in (east u, north w), `sgn = +1` for `lat >= 0` else -1:
- `|lat| < hadley`: `(-1.0, -0.45*sgn)` (trades, toward the equator);
- `|lat| < ferrel`: `(1.0, 0.35*sgn)` (westerlies);
- else: `(-0.7, -0.3*sgn)` (polar easterlies).
3-D wind vector `W = u*east + w*north`. Locked: `W` = normalized projection of +x on the tangent plane
(`(1 - x^2, -x*y, -x*z)`, flow from the night side to the substellar point), `u = W.east`, `w = W.north`.
Upwind list: for each neighbour `j`, `a = (xyz[i] - xyz[j]) . W`; neighbours with `a > 0` are upwind with weight
`a / sum`.

**Precipitation** (only if `wet`):
~~~
ev      = clamp(exp(0.06*(tm - 288)), 0.02, 6.0)
src[i]  = sea ? ev : 0.32*ev                                      // evaporation source
conv    = locked ? 0.25 + 1.6*max(x, 0)
                 : 1.6*exp(-(|lat|/12)^2) + 0.9*exp(-((|lat| - 1.6*hadley)/14)^2) + 0.15       // ITCZ + storm track
lift    = upwind non-empty ? (max(h,0) - sum(weight*max(h[j],0)))/1000 : 0                     // km, orographic
r       = 0.10*conv + 0.45*max(lift, 0) ; if lift < 0: r *= 0.6                                // rain shadow
rate[i] = clamp(r, 0.02, 0.9)
m = src
repeat 12 times (Jacobi):  avail = sum(weight*m[j] over upwind) + src[i]
                           precip[i] = rate[i]*avail ; m_next[i] = avail - precip[i]
mean   = sum(precip*frac) ; sf = sea area fraction
target = clamp(1000*exp(0.03*(ts - 288)), 30, 3000)*(0.15 + 0.85*sf)                          // global mean, mm/yr
if mean > 0: precip = min(8000, precip*target/mean)
~~~

**PET and runoff.**
~~~
pet    = 58.93*clamp(tm - 273.15, 0, 30)             // mm/yr      [ATTR: Holdridge 1967 biotemperature PET]
aet    = p*e/sqrt(p^2 + e^2) if e > 0 else 0         //            [ATTR: Turc 1954 / Pike 1964 water balance]
runoff = p - aet   (0 where p <= 0)
~~~

### 3.13 Boiling ground

`hot[i] = !sea[i] && max(tm, tj, td) >= t_boil_k`. On hot cells precipitation and runoff are set to 0 before
hydrology; water does not flow through them.

### 3.14 Hydrology: depressions, lakes, routing

`make_hydrology(grid, h, sea, clim, area_km2, wet, hot) -> {h, rec, flow, lake, lakes, surface, terminal}`.
(`wet` is accepted but ignored by Python — see bug 7.1.) `a_cell[i] = frac[i]*area_km2`.

**Step A — depressions.**
~~~
filled, _ = flood(h, sea)
in_dep[i] = !sea && !hot && filled[i] - h[i] >= LAKE_MIN_DEPTH_M               // deep enough to hold a lake
cells not in_dep and not sea: h[i] = max(h[i], filled[i])                       // shallow pits are silted up
filled[i] = in_dep ? filled[i] : h[i]
deps = connected groups of in_dep cells where adjacent members differ by |filled_j - filled_c| <= 1.0 m
       (DFS in cell-index order; ids dense in discovery order)
rec  = receivers(filled, skip = sea)
for each depression: outlet = member with the lowest (filled, index);
       BFS inside the depression from the outlet: rec[j] = the cell it was reached from   // everything drains to the outlet
cut_hot(): for all i: if hot[i] or hot[rec[i]]: rec[i] = -1                     // rivers end at boiling ground
~~~

**Step B — first routing pass (is each depression open or closed?).**
~~~
local[i] = runoff_mm[i]*a_cell[i]*1e-6                                          // km3/yr generated in the cell
evap[i]  = max(pet_mm[i] - precip_mm[i], 0)*a_cell[i]*1e-6                      // net open-water loss if flooded
q = 0 ; for i in topological order of rec (Kahn, sources first, FIFO seeded in index order):
    skip sea cells ; q[i] += local[i]
    if i is the outlet of depression d:
        need = sum(evap over cells of d)
        if q[i] >= need: q[i] -= need          // lake overflows: open
        else: closed.add(d) ; continue         // nothing passes downstream
    if rec[i] >= 0: q[rec[i]] += q[i]
~~~

**Step C — build lakes.** For each depression in id order:
- **Open**: fresh lake. `level = filled[outlet]`; all cells belong to it;
  `Lake{salt: false, endorheic: false, cells (sorted), area = sum a_cell, level_m, max_depth_m = max(level - h),
  outlet: Some(outlet)}`.
- **Closed** (endorheic basin):
  ~~~
  sink  = member with the lowest (h, index)
  inner = priority-flood restricted to the members, started at the sink with eps 0.01:
          inner[j] = max(h[j], f + 0.01) (keep the smaller value on re-push) ; popped = pop order
  inflow    = q[outlet]                                         // water that reached the basin
  evap_rate = sum(evap over members)/max(sum(a_cell over members), 1e-9)       // km3/yr per km2
  wet_area  = evap_rate > 0 ? inflow/evap_rate : 0              // area at which evaporation balances inflow
  chosen = [] ; if inflow > 0.5: take cells from popped (lowest first) until accumulated area >= wet_area
                                 (always at least one cell)
  for members: filled[c] = inner[c] ; h[c] = (c in chosen) ? h[c] : inner[c]
  rec[outlet] = -1
  for members: rec[c] = the member neighbour with the largest positive drop inner[c] - inner[j], else -1
  rec[sink] = -1 ; terminal.add(sink)
  if chosen non-empty:
      level = max(inner over chosen)
      chosen cells: lake id, level, filled = level, rec = -1
      other members with filled < level: filled = level + 0.01
      Lake{salt: true, endorheic: true, cells: chosen (sorted), area, level_m, max_depth_m = max(level - h),
           outlet: None}
  ~~~
Then `cut_hot()` again.

**Step D — final surface and discharge.**
~~~
surface[i] = sea ? 0 : filled[i] ; lake cells: surface = lake level
flow = 0 ; for i in topological order of the final rec:
    skip sea ; flow[i] += local[i]
    if i is the outlet of its (fresh) lake: flow[i] = max(0, flow[i] - sum(evap over the lake's cells))
    if i belongs to an endorheic lake: continue                 // water stops here
    if rec[i] >= 0: flow[rec[i]] += flow[i]
non-sea, non-lake cells: h[i] = surface[i]
monotonicity guard, for i in reverse topological order (downstream first):
    if rec[i] >= 0 and surface[rec[i]] > surface[i] and i is not a lake cell: surface[i] = surface[rec[i]] ; if !sea: h[i] = surface[i]
~~~
`lake.cells_n = len(cells)`. `terminal` = sorted sink cells of closed basins (salt pans, used by resources).

### 3.15 Rivers

`threshold = max(8.0, 0.0006*area_km2/n)` km3/yr (about 30 km3/yr on the default Earth grid).
`is_river[i] = !sea && lake[i] < 0 && flow[i] >= threshold`. `upstream[r]` = river cells `i` with `rec[i] = r`, both
river cells. Visit river cells by (-flow, index); an unassigned cell starts a new river (ids dense in this order):
walk upstream always taking the unassigned tributary with the largest (flow, then smaller index); reverse to get
`course` source -> mouth. `discharge_km3y = flow[mouth]`. End of the river, with `r = rec[mouth]`:
- `r < 0` -> `Endorheic{cell: None}` (Python also has an unreachable "lake" case here);
- `sea[r]` -> `Sea{cell: r}`; `lake[r] >= 0` -> `Lake{lake[r]}`; `is_river[r]` -> `Confluence{river[r]}`;
- otherwise -> `Endorheic{cell: Some(r)}` (flow dropped below the threshold downstream, e.g. below a lake outlet).

### 3.16 Ice and wetlands

`summer_c = max(tj, td) - 273.15`, `t = tm - 273.15`. Only when water is Liquid or Frozen:
- sea ice: `t < -7.0`;
- land ice: `summer_c < 0.0 || (t < -8.0 && summer_c < 5.0)`.

Wetland (needs land plants; not sea, lake or ice): with `r = rec[i]`,
`drop = surface[i] - surface[r]` (0 if no receiver):
`drop < 45.0 && h < 300.0 && precip >= 0.9*pet && precip > 500 && tm > 271.0 && flow > 12.0`.

### 3.17 Resources (stream "resources" -> one Noise)

Per cell, with `v = xyz`:
~~~
pa = 0.5 + 0.5*fbm(v.x,       v.y,       v.z,       3, freq 5.3)
pb = 0.5 + 0.5*fbm(v.x + 7.7, v.y - 3.3, v.z + 1.1, 3, freq 6.1)
pc = 0.5 + 0.5*fbm(v.x - 2.9, v.y + 8.8, v.z - 6.2, 3, freq 4.7)
patch_x = clamp((px - 0.45)*3.2, 0, 1)                           // three independent patchiness fields
b = tect ? kind : None ; d = tect ? dist : 99 ; s = tect ? strength : 0
rad      = clamp(radiogenic_tw/20.0, 0.2, 2.0) ; o2 = partial O2 ; age = star age
craton   = continental && d >= 3
arc      = b in {Subduction, IslandArc} ? s*exp(-(d/2.0)^2) : 0
orogen   = b == Collision ? s*exp(-(d/2.4)^2) : 0
foreland = continental && b in {Collision, Subduction} && 2 <= d <= 6
rift     = continental && b == Rift && d <= 3
low      = -200 < h < 1500
shelf    = sea && h > -400 && continental
arid     = pet > 1.4*precip && pet > 0
salty    = cell is a terminal sink || cell is in an endorheic lake

iron:    craton -> clamp((0.22 + (photosynthesis && age > 2.0 ? 0.75 : 0))*patch_a, 0, 1)   // banded iron formations
         else if volcano > 0 -> 0.2*volcano*patch_a
copper:  clamp((1.15*arc + 0.25*volcano)*patch_b, 0, 1)
tin:     continental -> clamp(1.25*orogen*patch_c, 0, 1)
coal:    land_plants && age > 0.8 && continental && low && (foreland || wetland || (rift && precip > 500))
         -> clamp((0.45 + 0.5*min(precip/1500, 1))*patch_a, 0, 1)
oil:     life && age > 0.9 && (shelf || foreland || rift)
         -> clamp((shelf ? 0.55 : 0.75)*patch_b*(photosynthesis ? 1.0 : 0.3), 0, 1)
salt:    water Liquid|Frozen && (salty || (arid && (foreland || rift)) || (shelf && arid))
         -> clamp((salty ? 0.9 : 0.55)*(0.45 + 0.55*patch_c), 0, 1)
uranium: continental && (craton || orogen > 0.2) -> clamp((0.25 + (o2 > 0.02 ? 0.45 : 0))*rad*patch_c*patch_a*1.6, 0, 1)
fertile_soil (land, not a lake, land_plants, not ice, t_c > -2):
         climate_ok = clamp(precip/900, 0, 1)*clamp((t_c + 2)/14, 0, 1)
         alluvial   = clamp(flow/150, 0, 0.45) ; volcanic = 0.2*volcano
         flat       = h < 900 ? 1 : clamp(1 - (h - 900)/2200, 0, 1)
         -> clamp((0.65*climate_ok + alluvial + volcanic)*flat, 0, 1)
fresh_water (land only; sea = 0):
         fresh = clamp(runoff/800, 0, 0.7) + clamp(flow/400, 0, 0.3)
         lake cell: fresh = endorheic ? 0 : 1
         if tm < 243.0 K: fresh *= 0.3
         -> clamp(fresh, 0, 1)
~~~

### 3.18 Biome classification

`classify(t_c = mean annual C, p = precip mm/yr, plants, ice, sea, is_lake, wetland, elev)`, first match wins:
~~~
sea                 -> ice ? SeaIce : Ocean
is_lake             -> Lake
ice                 -> IceSheet
!plants             -> Barren
wetland             -> Wetland
elev > 3500 && t_c < 8          -> Alpine
t_c < -5                        -> Tundra
p < 150 + 8*max(t_c, 0)         -> Desert
t_c < 3                         -> p >= 300 ? Taiga : Tundra
t_c < 18:   p < 450 -> Grassland ; p < 700 -> Shrubland ; p >= 2000 -> TemperateRainforest ; else TemperateForest
otherwise:  p < 450 -> Shrubland ; p < 700 -> Savanna ; p < 1400 -> Savanna ;
            p >= 2200 -> TropicalRainforest ; else TropicalSeasonalForest
~~~
(A Whittaker-style temperature/precipitation scheme; thresholds are the model's own.)

### 3.19 Seas and landmasses

Connected components of the sea mask and of the land mask (DFS in index order, each component's cells sorted,
components ordered by (-cell count, first cell); the position is the id).
- Sea: `area = sum(frac)*area_km2`; kind Ocean if `area >= 0.05*planet area`, else Sea if more than 3 cells, else
  InlandSea; `max_depth_m = -min(h)`; `frozen_share` = share of cells with ice. (By construction of 3.9 there is
  normally exactly one sea component.)
- Landmass: Continent if `area >= 3.0e6` km2 else Island; `max_elev_m = max(h)`. Lake cells are land.

### 3.20 Stored precision

Columns are rounded on storage (decimals in 2.6): elevations/surface/precip/pet/runoff/areas/levels/depths 1;
temperatures 2 (stored in Celsius = K - 273.15); flow, discharge, volcano, wind, resources 3; `frozen_share` 4.
All queries (`sample`, `validate`, society) see only the rounded values, so a planet restored from full
serialization behaves identically to a regenerated one.

### 3.21 Card and world type

Area-weighted fractions from the columns: `sea`, `ice` (sea ice + land ice), `lake`, `land = 1 - sea`;
`land_precip` = area-weighted mean precipitation over land. World type, first match:
~~~
t_surface_k >= 373.15 || water_state == Steam -> Hothouse
ice  >= 0.7                                   -> Ice
sea  >= 0.92                                  -> Ocean
sea  <  0.10 || land_precip < 250             -> Desert
otherwise                                     -> Terran
~~~

### 3.22 Sub-cell refinement: sample(lat, lon)

A pure function of the stored (rounded) columns plus three seeded noises: `warp` (stream "refine-warp"), `detail`
(stream "refine-detail") and per-river-edge meanders (stream "meander:{a}").

**River polyline** of edge `a -> b = next[a]` (memoized): start with the two cell centres carrying parameters 0 and 1
and elevations `za = surface[a]`, `zb = sea[b] ? 0 : surface[b]`. `amp = 0.16*acos(pa . pb)`. Six rounds of midpoint
displacement: every segment (p,s)-(q,t) gets a midpoint `m = unit(p + q)` displaced sideways by
`(2*U() - 1)*amp` along `unit(m x (q - p))` and renormalized, with parameter `(s + t)/2`; `amp *= 0.5` after each
round (65 points). Point elevation `z = za + (zb - za)*t`. If `b` is sea (estuary): running minimum
`cur = min(cur, clamp(phi(point), 0, 1)*z)` starting from `za`, so the profile falls monotonically to 0 at the coast.

**Land/sea field** `phi(p)` (> 0 land, < 0 sea, 0 = coastline):
~~~
raw = nearest(p) ; (ia, ib, ic, wa, wb, wc) = barycentric(raw, p)
fade   = clamp((1 - max(wa, wb, wc))*1.6, 0, 1)                         // 0 at cell centres: nodes are exact
wobble = fade > 0 ? clamp(warp.fbm(x+5, y+7, z+13, 6, 2/edge, 0.55)*1.4, -1, 1)*0.45*fade : 0
w_sea  = sum of weights of sea corners
phi    = (1 - 2*w_sea) + wobble
~~~

**Sample.**
~~~
raw, corners (ia,wa),(ib,wb),(ic,wc), fade as above
owner = raw ; if fade > 0:
    amp = 0.40*edge*fade
    q = unit(p + amp*(warp.fbm(x+11,y,z, 8, 2/edge, 0.55), warp.fbm(x,y+23,z, 8, ..), warp.fbm(x,y,z+37, 8, ..)))
    found = nearest(q) ; owner = found if found == raw or found is a neighbour of raw, else raw
base   = sum(w*elev) over the three corners
relief = max(60.0, 0.25*(max corner elev - min corner elev))
bump   = fade > 0 ? detail.fbm(x,y,z, 14, 1/edge, 0.56)*relief*fade : 0
w_sea, w_land = 1 - w_sea ; mixed = the triangle has both sea and non-sea corners
phi = phi(p) ; wobble = phi - (w_land - w_sea) ; is_sea = phi < 0
psi = mixed ? min(1, |phi|) : 1                                         // squeezes heights to 0 at the coastline
has_sea = planet has any sea cell

if is_sea:
    depth = sum(w*min(elev, -1) over sea corners)/max(w_sea, 1e-12)
    z = min(-0.01, psi*min(-1.0, depth + bump)) ; water = Sea
else:
    top    = w_land > 0 ? sum(w*(has_sea ? max(elev, 1) : elev) over non-sea corners)/w_land : 1.0
    z_land = top + bump ; if has_sea: z_land = max(1.0, z_land)
    if any corner is a lake cell:
        key = the lake corner with the largest (weight, index) ; lake_id = lake[key] ; level = surface[key]
        members = corners of that same lake ; w_lake = their weight sum
        lam = (2*w_lake - 1) + 0.45*wobble                              // lake shore field
        if lam > 0:
            bed   = sum(w*elev over members)/w_lake + bump
            limit = max(0.01, lake.max_depth_m)  (None if the record has no depth)
            bed   = limit is None ? min(level - 0.5, bed)
                                  : min(level - min(0.5, limit), max(level - limit, bed))   // never deeper than the record
            z_land = min(level - 0.01, level + min(1, lam)*(bed - level))
            water = Lake ; lake_depth = psi*(level - z_land)
        else:
            lake_id = -1 ; z_land = level + min(1, -lam)*(z_land - level)   // shore rises smoothly from lake level
    z = psi*z_land ; if has_sea and water is None: z = max(0.01, z)

// an inland river is not interrupted by a sea/lake classification near a coast or inside a lake cell
if water is Some and fade > 0 and (mixed or water == Lake):
    (d0, e0, _) = river_near(raw, p)
    if e0 exists: n0 = next[e0] ; half = bankfull_width(flow[e0])/2
        if n0 >= 0 and !sea[n0] and lake[n0] < 0 and d0*1000 <= half:
            water = None ; is_sea = false ; lake_id = -1 ; lake_depth = None ; z = max(z, 0.01)

// owner must be of the same kind as the point (sea / this lake / dry land)
if owner is of the wrong kind: owner = the corner of the right kind with the largest (weight, index);
    for a dry-land point with no dry corner fall back to any non-sea corner; keep owner if none fits

river: if water is None:
    (dist_km, edge, river_z) = river_near(raw, p)
    if edge exists:
        width = bankfull_width(flow[edge]) ; half_km = width/2000
        if dist_km <= half_km: on_river = true ; river_id = river[edge] ; z = has_sea ? max(river_z, 0.01) : river_z
        else: span = max(3*width/1000, 1.0) km                          // valley: terrain converges to the channel
              if dist_km < half_km + span: u = (dist_km - half_km)/span ; target = mixed ? psi*river_z : river_z
                  z = target + (z - target)*u*u*(3 - 2u) ; if has_sea: z = max(0.01, z)

t_mean_c  = sum(w*t_mean_c) - (6.5*gravity_g/1000)*max(z - max(base, 0), 0)
precip_mm = sum(w*precip_mm)
biome = biome[owner] ; ice = ice[owner]
depth_m      = lake_depth is None ? None : max(0.01, round(lake_depth, 2))
lake_depth_m = water == Lake ? lake_mean_depth(lake_id) : None
~~~
`bankfull_width(flow_km3y) = channel_geometry(flow_km3y*KM3Y_TO_M3S*bankfull_ratio()).width` (3.23).

`river_near(raw, p)`: candidate edges = river cells `k` with `next[k] >= 0` among `raw` and its neighbours, plus every
river edge flowing into any of those cells (sorted, memoized per `raw`). Minimum chord distance from `p` to each
polyline segment (clamped projection); ties within 1e-16 (squared) go to the edge with the larger flow (at a
confluence the main stem wins). Returns `(distance*radius_km, edge, interpolated z)` or none.

`lake_mean_depth(id)` = `sum(frac*max(0, surface - elev))/sum(frac)` over the record's cells whose `lake` column
still equals the id; `None` if the record has no positive `max_depth_m`, no such cells, or the mean is <= 0.
Memoized per lake in the planet object, outside the fingerprinted data.

**refine(lat, lon, level, n)**: `n` odd, 3..=129; spacing from the level (20 / 2.5 / 0.3 / 0.01 km). Local tangent
basis (east, north) at the centre; sample points `unit(c + u*east + v*north)` with
`u = (col - n/2)*spacing/radius_km`, `v = (row - n/2)*spacing/radius_km` (gnomonic-like patch); each sample's lat/lon
are recomputed from the point. `river_visible = river || river_dist_km <= spacing/2` when the point is dry land with
a river nearby, else false. `size_km = spacing*(n - 1)`.

### 3.23 Channel hydraulic geometry (verbatim citations from `sim/planet/channel.py`)

Channel size follows the **bankfull** discharge, not the mean annual one: the channel is shaped by water level with
the banks; the channel-size database of Andreadis K.M., Schumann G., Pavelsky T. (2013) Water Resour. Res.
49:7164-7168, doi 10.1002/wrcr.20440 is built at bankfull discharge, taken there as the 2-year return flow. Its depth
law 0.27*Q^0.39 is deliberately NOT used (exponent disagrees with the retelling in Modaresi Rad et al. 2024,
doi 10.1029/2024JH000173, which gives 0.30; original not verified). No number of that database is in the code.

~~~
KM3Y_TO_M3S   = 1e9/YEAR_S                    = 31.685678...        // km3/yr -> m3/s
WIDTH_EXP = 0.5 ; DEPTH_EXP = 0.4 ; SPEED_EXP = 0.1
   // downstream exponents at constant flow frequency: b = 0.5, f = 0.4 — Leopold L.B., Maddock T. (1953)
   // USGS Prof. Paper 252; m = 1 - b - f = 0.1 from continuity Q = W*D*V.
BANKFULL_YEARS = 1.5
   // bankfull recurrence on the ANNUAL-MAXIMUM series, regression mid-point, range 1.0-2.5: Leopold, Wolman &
   // Miller 1964 ("about 1.5 years"); Dunne & Leopold 1978 p. 315 as quoted in Edwards, Watson & Wood 2019;
   // Dury 1973: 97 % of the 1.58-year flow.
PARTIAL_YEARS  = -1/ln(1 - 1/BANKFULL_YEARS)  = 0.910239...
   // same recurrence on the partial-duration series (Poisson exceedances: T_am = 1/(1 - exp(-1/T_pd)), Langbein).

bankfull_ratio(year_days = 365.25) = ln(max(PARTIAL_YEARS*year_days/3, 1.0001))   = 4.707922 at 365.25
   // ratio of bankfull to mean annual discharge. Daily water depth is exponential with mean m (Todorovic &
   // Woolhiser 1975); the 3-day threshold exceeded once per T_pd years is 3m*ln(T_pd*days/3), the mean 3-day depth
   // is 3m. Limitation: describes rainfall, not runoff (no losses, catchment inertia or snow).

MEAN_WIDTH_K = 9.79      // median W/Q_mean^0.5, quartiles 8.04-12.38, from PP 252 appendix A (47 rows, Q 0.59-2737 m3/s)
MEAN_DEPTH_K = 0.233     // median D/Q_mean^0.4, same source
STATION_WIDTH_EXP = 0.26 ; STATION_DEPTH_EXP = 0.40 ; STATION_SPEED_EXP = 1 - 0.26 - 0.40 = 0.34   // at-a-station, PP 252
r = bankfull_ratio()
WIDTH_K = MEAN_WIDTH_K*r^(0.26 - 0.5) = 6.749998       // m at 1 m3/s bankfull
DEPTH_K = MEAN_DEPTH_K*r^(0.40 - 0.4) = 0.233
SPEED_K = 1/(WIDTH_K*DEPTH_K)         = 0.635829       // m/s at 1 m3/s (continuity)

channel_geometry(q_bankfull_m3s) -> (depth_m, width_m):
    q <= 0 -> (0, 0)
    depth = q^0.4/(WIDTH_K*SPEED_K) ; width = WIDTH_K*q^0.5          // e.g. q = 100 -> (1.4701306, 67.499984)
channel_discharge(width_m) -> q_bankfull = (width/WIDTH_K)^2 ; 0 for width <= 0      // inverse of the width law
~~~
Stated limits: at-a-station exponents extrapolated to the bank; US rivers; `r` from rainfall, not measured; gravel
channels may be narrower. Cross-check value: 7.2*Q^0.5 (Modaresi Rad et al. 2024, retelling).
Note: constants use `bankfull_ratio()` at 365.25 days even for planets with a different year (see 8.9).

### 3.24 validate() — the consistency contract of a generated planet

Returns a list of violations (empty = consistent). Checks, in order:
1. `|G*m/r^2 - gravity_ms2| <= 1e-6*gravity`;
2. `2500 <= density_kg_m3 <= 14000`;
3. sum of cell areas equals `4*pi*radius_km^2` within 1e-6;
4. total pressure equals the sum of partial pressures within 1e-6;
5. no O2 without photosynthesis;
6. a sea exists only if water is Liquid or Frozen, and only if `t_surface_k < t_boil_k`;
7. every sea cell has `elev < 0` and `max(t_mean, t_jan, t_jul) < t_boil_c`; when a sea exists every land cell that is
   not a lake has `elev > 0`;
8. no river or lake cell with `max(t) >= t_boil_c + 0.02`;
9. no land-ice cell with `max(t_jan, t_jul) >= 5.01` C;
10. steam atmospheres: `pH2O <= 1.001*es_bar(t_surface)`;
11. without land plants no cell has a vegetated biome (set in 2.2);
12. every river: consecutive course cells are linked by `next`, `surface` never rises downstream, the mouth's receiver
    (if land) is not higher, the end is one of the four kinds, a confluence points to an existing river;
13. water balance: outflow (sum of `flow` over land cells with no receiver or a sea receiver) `<= 1.001*made + 1.0`,
    where `made = sum(runoff_mm*area*1e-6)` over land; with no lakes at all `|out - made| <= 0.001*made + 1.0`;
14. an Endorheic river's mouth has no receiver;
15. the `next` graph has no cycles.

### 3.25 Serialization and fingerprint

Python: fingerprint = first 32 hex chars of SHA-256 over canonical JSON (sorted keys, compact) of all planet data
(version, seed, id, overrides, physics records, columns, rivers, lakes, seas, continents) excluding the fingerprint
itself and the format tag. Two formats: **recipe** (version, seed, planet_id, overrides, fingerprint — regenerate on
load) and **full** (all data — no recomputation). Loading checks the model version and, when a fingerprint is
present, that it matches (tamper detection). Memo caches are never part of it; queries return copies.

Rust: same two formats via `serde` (recipe as JSON/RON, full as a compact binary such as postcard/bincode + zstd);
fingerprint = 128-bit BLAKE3 of the canonical binary encoding of the same field set; version bump on any change of
constants or algorithms in this section.

---------------------------------------------------------------------------------------------------------------

### 3.26 Life: time base and hashing

- Biological epoch: `BIO_EPOCH = 20 000 * 100 = 2 000 000` world years; `epoch(year) = floor(year / BIO_EPOCH)`.
  Within one epoch the set of sapient species of a planet is constant; it may change between epochs.
- All randomness is keyed hashing (3.1): `unit(seed, domain, ...)`. Domains used: `"life-world"`, `"life-mind"`,
  `"life-count"`, `"life-plan"`, `"human-place"`, `"kind"`, `"kind-name"`, `"young-body"`.
- `world = h64(seed, "life-world", path[0..5])` — the planet's life identity (64 bit).

### 3.27 Do minds exist, and how many species (no planet needed)

~~~
MIND_WORLDS = 0.62      // share of living planets where sapience ever arises
MIND_EPOCH  = 0.68      // share of epochs of such a planet that have sapient species
minds(ref, epoch):
    if unit(seed, "life-mind", world) >= MIND_WORLDS: return 0
    if unit(seed, "life-mind", world, epoch) >= MIND_EPOCH: return 0
    roll = unit(seed, "life-count", world, epoch)
    return 1 + (roll < 0.34) + (roll < 0.1)            // P(1) = 0.66, P(2) = 0.24, P(3) = 0.10
~~~

### 3.28 Conditions -> BioCard (Python `card_of`)

~~~
OCEAN = 0.8 ; DRY = 0.15 ; WET = 0.25 ; OCEAN_WORLD = 0.92 (same limit as WorldType::Ocean)
air   = Thin if pressure_bar < 0.3 ; Dense if pressure_bar > 2.0 ; Dry if sea_fraction < DRY ; else Normal
water = sea_fraction >= OCEAN_WORLD ? max(sea_fraction, OCEAN) : min(sea_fraction, OCEAN - 0.001)
        // an Earth with 0.82-0.88 sea stays a land world; "ocean world" for biology <=> sea_fraction >= 0.92
star  = F|G -> YellowDwarf ; K -> OrangeDwarf ; M -> RedDwarf ; A (or unknown) -> BlueStar
gravity = gravity_g ; temperature_c = t_surface_k - 273.15 ; day_hours = solar_day_h ; year_days
STAR_LIGHT: YellowDwarf 1.0, OrangeDwarf 0.95, RedDwarf 0.7, Binary 0.8, WhiteDwarf 0.5, BlueStar 0.4
~~~

### 3.29 Body plans (data table — embed as `data/life/body_plans.ron`, 13 rows)

Columns: habitat; gravity range (g); temperature range (C, planet mean); grip 0..1; tech cap; base speed; adult mass
range (kg at 1 g); life factor; senses (reach); signals; social forms; reproduction options (mode, litter); sex systems;
diets; hands; stage names (immature, adolescent, adult, elder); flags.

| Plan | Habitat | g | T, C | grip | cap | speed | mass, kg | life | hands |
|---|---|---|---|---|---|---|---|---|---|
| Upright | Land | 0.5-1.35 | -15..40 | 1.0 | 16 | 2.0 | 35-110 | 1.0 | 2 |
| Squat | Land | 1.1-1.75 | -25..45 | 0.85 | 16 | 1.2 | 80-380 | 1.1 | 2 |
| Armored | Land | 0.8-1.75 | -10..60 | 0.6 | 12 | 1.0 | 20-200 | 1.6 | 2 |
| ManyLegged | Land | 0.45-1.4 | 0..60 | 0.7 | 14 | 2.5 | 1-40 | 0.5 | 4 |
| Burrower | Burrow | 0.6-1.75 | -35..60 | 0.55 | 9 | 1.0 | 5-60 | 0.9 | 2 |
| Furred | Land | 0.6-1.4 | -35..8 | 0.9 | 16 | 1.7 | 60-220 | 1.1 | 2 |
| Flyer | Air | 0.45-0.95 | -10..45 | 0.4 | 8 | 5.0 | 1-25 | 0.8 | 2 |
| Cephalopod | Water | 0.45-1.75 | -5..38 | 0.95 | 16 | 3.0 | 5-120 | 0.35 | 6 |
| Fishlike | Water | 0.45-1.75 | -5..40 | 0.3 | 16 | 4.0 | 10-300 | 0.8 | 2 |
| Cetacean | Water | 0.45-1.75 | -5..32 | 0.12 | 16 | 3.5 | 250-6000 | 1.6 | 0 |
| Polyp | Water | 0.45-1.75 | 0..38 | 0.35 | 5 | 0.05 | 10-400 | 4.0 | 6 |
| Plantlike | Land | 0.45-1.5 | -5..45 | 0.3 | 5 | 0.03 | 20-500 | 5.0 | 4 |
| Swarm | Land | 0.45-1.6 | 5..55 | 0.5 | 11 | 3.0 | 2-30 | 0.7 | 6 |

| Plan | Senses (reach) | Signals (priority order) | Social options | Repro options | Sex systems | Diets |
|---|---|---|---|---|---|---|
| Upright | Sight 12, Hearing 8, Smell 2 | Speech, Gesture, Whistle | Communes, Clans, Cities | LiveBirth 1; Eggs 2 | Two, Two, Three | Omnivore, Gatherer |
| Squat | Sight 8, Hearing 9, Smell 5 | Speech, VibrationSignal | Clans, Communes, Cities | LiveBirth 1; Eggs 3 | Two, Three, Sequential | Omnivore, Herbivore |
| Armored | Sight 7, Smell 6, Vibration 7 | VibrationSignal, Scent, Gesture | Families, Clans, Communes | Eggs 12; Spawn 40 | Two, Sequential, Hermaphrodite | Scavenger, Omnivore |
| ManyLegged | Sight 6, Smell 8, Vibration 8 | Scent, VibrationSignal | Castes, Colonies, Families | Eggs 30; Eggs 12 | Two, Three, Unisex | Scavenger, Predator, FungusFarmer |
| Burrower | Hearing 7, Smell 9, Vibration 10 | VibrationSignal, Scent, Whistle | Families, Clans, Colonies | LiveBirth 3; Eggs 6 | Two, Unisex, Four | RootEater, FungusFarmer, Insectivore |
| Furred | Sight 10, Hearing 8, Smell 7 | Speech, Gesture | Families, Clans, Communes | LiveBirth 1; LiveBirth 2 | Two, Three | Predator, Omnivore |
| Flyer | Sight 16, Hearing 9 | Whistle, Gesture, Speech | Packs, Families, Communes | Eggs 2; Eggs 4 | Two, Sequential, Three | Insectivore, Frugivore, Predator |
| Cephalopod | Sight 11, Smell 6, Vibration 7 | SkinPattern, Gesture | Solitary, Families, Communes | Spawn 200; Eggs 40 | Two, Sequential | Predator, Scavenger |
| Fishlike | Sight 8, Hearing 8, Smell 7, Vibration 8 | Whistle, VibrationSignal, ElectricSignal | Packs, Clans, Communes | Spawn 300; LiveBirth 4 | Two, Sequential, Hermaphrodite | Predator, Planktivore |
| Cetacean | Sight 6, Hearing 14, Echolocation 12 | Whistle, EchoSignal | Packs, Families, Clans | LiveBirth 1 | Two, Three | Planktivore, Predator |
| Polyp | Smell 7, Vibration 8, Heat 3 | Scent, VibrationSignal, ElectricSignal | Colonies | Budding 3; Spores 60 | Colony, Hermaphrodite | FilterFeeder |
| Plantlike | Light 10, Smell 6, Vibration 5 | Scent, VibrationSignal | Colonies, Communes, Solitary | Spores 80; Budding 2 | Unisex, Hermaphrodite, Four | Photosynth |
| Swarm | Smell 10, Vibration 9, Sight 4 | Scent, VibrationSignal | Swarm | Budding 2; Eggs 50 | Swarm | Scavenger, Omnivore, FungusFarmer |

Flags: Flyer `thick_air` (needs Air in {Dense, Normal}); Cetacean `deep = 0.5` (minimum BioCard.water; default for
aquatic plans is WET = 0.25); Plantlike `bright` (needs STAR_LIGHT >= 0.7).
Covers (two options each, one for Swarm): skin / short fur; thick hide / bony plates; chitin carapace / horn carapace;
chitin / segmented carapace; dense fur / bare skin; thick fur / fur with fat layer; feathers / leathery membrane;
soft skin / chromatophore skin; scales / smooth skin; blubber / smooth skin; calcareous skeleton / soft tissue;
bark / waxy cuticle; chitin of small bodies.
Limb layouts (descriptive): two arms + two legs; four support legs + two short arms; two claws + six legs; front
grasping legs + dozens of support legs; broad digging paws; two strong arms + two legs; wings + grasping feet; eight
suckered tentacles; fins + grasping barbels; flippers + mobile lips; tentacle crowns on a shared body; flexible
tendrils; hundreds of small bodies carrying a thing together.
Stage name sets: YOUNG = (cub, juvenile, adult, elder) for Upright, Squat, Burrower, Furred, Cetacean;
LARVA = (larva, **pupa**, adult, elder) for Armored, ManyLegged (the pupa stage is dormant: immobile);
FRY = (fry, juvenile, adult, elder) for Fishlike; Flyer (chick, fledgling, adult, elder); Cephalopod (paralarva,
juvenile, adult, elder); Polyp (planula, young colony, mature colony, old colony); Plantlike (seedling, shoot, mature
plant, old plant); Swarm (swarm germ, young swarm, mature swarm, old swarm).

Lookup tables:
~~~
Signal -> receiving Sense:  Speech, Whistle -> Hearing ; Gesture, SkinPattern -> Sight ; Scent -> Smell ;
                            VibrationSignal -> Vibration ; EchoSignal -> Echolocation ; ElectricSignal -> Electroreception
Social -> (group size, war factor): Solitary (3, 0.6) Families (4, 0.8) Packs (6, 1.2) Clans (6, 1.4) Communes (7, 1.0)
                            Cities (8, 1.0) Castes (9, 1.3) Colonies (10, 0.7) Swarm (5, 0.9)
ReproMode -> offspring survival: LiveBirth 1.0, Budding 1.05, Eggs 0.9, Spawn 0.72, Spores 0.62
SexSystem -> sexes: Two (female, male) ; Hermaphrodite (1) ; Unisex (1) ; Three (3) ; Four (4) ;
                            Sequential (early form, late form) ; Swarm (1) ; Colony (1)
Diet -> food factor: Omnivore 1.1, Gatherer 1.0, Herbivore 1.05, Frugivore 0.95, RootEater 0.95, FungusFarmer 1.1,
                            Scavenger 0.85, Insectivore 0.85, Predator 0.7, Planktivore 1.0, FilterFeeder 0.9, Photosynth 1.0
PLANT_FOOD (depend on the planet's water and greenery) = {Gatherer, Herbivore, Frugivore, RootEater}
TEEN = 0.6 ; MAX_TECH = 16 (Rust: we_contracts::world::TECH_CAP_MAX, shared with the SpeciesProfile check) ; NO_FIRE_CAP = 1 (cold-working native copper only) ; MACHINE_TECH = 7
COLLECTIVE_PLANS = {Swarm, Polyp}     // mind exists only in the whole; a single body is not sapient (solo_mind = false)
~~~

### 3.30 Species generation (Python `species._make(seed, world, epoch, slot, plan, card, vents)`)

`k(f) = (seed, "kind", world, epoch, slot, f)`; `pick(options, f) = options[h64(k(f)) % len]`.

**Plan fitness** `plan_fits(plan, card)`: gravity and temperature inside the plan's ranges; aquatic plans need
`card.water >= deep` (0.25, Cetacean 0.5); non-aquatic plans are excluded when `card.water >= OCEAN`; Burrower
excluded in ToxicLowlands air; `thick_air` needs Dense or Normal air; `bright` needs star light >= 0.7.
**Breathing** `plan_can_live` additionally requires, by profile habitat:
Land (and Air) `o2 >= 0.05 bar, 0.1 <= p <= 10 bar`; Underground `o2 >= 0.03, 0.05 <= p <= 10`; Water: no O2 limit,
`0 <= p <= 1000`.

**Senses.**
~~~
light = STAR_LIGHT[card.star]
Sight (if the plan has it): reach = round1(reach*(0.7 + 0.5*light))
    dark_home = habitat == Burrow || (habitat == Water && card.water >= 0.9) || light < 0.5
    if dark_home && unit(k("blind")) < 0.55: remove Sight
habitat == Water && unit(k("electro")) < 0.5:                  Electroreception = round1(5 + 7*unit(k("electro-r")))
habitat in {Water, Air, Burrow} && no Echolocation && unit(k("echo")) < 0.3:  Echolocation = round1(6 + 7*unit(k("echo-r")))
(card.temperature_c < 5 || habitat == Burrow) && unit(k("heat")) < 0.4:       Heat = round1(3 + 4*unit(k("heat-r")))
card.air == Thin && habitat != Water && has Hearing:           Hearing = round1(0.7*Hearing)
~~~

**The rest.**
~~~
g      = card.gravity
mass   = round1(low*(high/low)^unit(k("mass")) / max(0.6, g))            // heavier gravity -> lighter bodies
cold   = 1 + max(0, 5 - card.temperature_c)/80
life   = clamp(round1(30*mass^0.2*plan.life*cold*(0.7 + 0.6*unit(k("life")))), 6.0, 1200.0)       // years
season = clamp((card.year_days/365)^0.12, 0.8, 1.4)                      // long year -> rarer growth seasons
adult  = round2(min(0.34*life, life*(0.12 + 0.2*unit(k("mature")))*season))
teen   = round3(adult*TEEN) ; old = round2(0.8*life)
night_eyes = has Sight && card.day_hours >= 40 && unit(k("night")) < 0.6
comm   = plan signals whose receiving sense the species has; if none: the first Signal (enum order of 3.29's map)
         whose sense it has
repro options = plan options minus Spawn unless habitat == Water or card.water >= WET     // roe needs water
(mode, litter) = pick(options, "repro") ; social = pick(.., "social") ; sex_system = pick(.., "sexes")
cover  = pick(.., "cover") ; diet = pick(.., "diet")
fire   = habitat != Water && card.air != Thin && plan.grip >= 0.5
cap = plan.cap ; limits = []
if habitat == Water: vents' = vents && plan.grip >= 0.5
                     cap = min(cap, vents' ? 2 : 0) ; limits += vents' ? VentsOnly : NoFireUnderwater
else if !fire:       cap = min(cap, NO_FIRE_CAP) ; limits += (air == Thin ? ThinAir : NoGrip)
if plan.grip < 0.25: cap = min(cap, 1) ; limits += NoFineWork
if plan.speed < 0.1: limits += NearlyImmobile
if habitat == Burrow: cap = min(cap, MACHINE_TECH - 1) ; limits += TightTunnels
speed  = round3(plan.speed*(0.8 + 0.4*unit(k("speed"))) / sqrt(habitat != Water ? max(0.45, g) : 1.0))
pace   = clamp((0.7 + log2(1 + litter)/8)*survival[mode], 0.5, 1.8)      // population growth pace
if diet == Photosynth: pace = max(0.4, pace*light)
food   = diet_food[diet]*(diet in PLANT_FOOD && card.water < DRY ? 0.7 : 1.0)
group  = social.group - (mass > 800 ? 2 : 0) - (food < 0.8 ? 1 : 0)
scene_group = max(2, group) ; growth = round3(pace)
war = social.war ; plague = social in {Colonies, Swarm, Castes} ? 1.3 : 1.0
abundance = round3((0.5 + unit(k("abund")))*food)
hands = plan.hands
~~~
Python calls this with `vents = false` always (see 7.9).
**[NEW]** The Rust code passes `vents = PlanetConditions.hydrothermal_vents` (the planet vent rule and a sea, see 8.10;
DECISIONS.md 41).

Name: Python builds 2-4 syllables from a 16-syllable table keyed by `(seed, "kind-name", world, epoch, slot, i)` plus a
plural suffix. Rust: expose only `name_seed = h64(seed, "kind-name", world, epoch, slot)`; the names subsystem renders
it. Species id: `SpeciesId{world: u48 (low 48 bits of world), epoch, slot}` (Python string `"w%012x.%d.%d"`).

**Template human** (fixed record): plan Upright, Land, grip 1.0, hands 2, mass 70, cover skin, senses Sight 12,
Hearing 8, Smell 2, comm [Speech, Gesture], life 70, teen 12, adult 18, old 55, LiveBirth litter 1, Two sexes (f, m),
Omnivore, Communes, fire, cap 16, speed 2.0, scene_group 8, growth 1.0, war 1.0, plague 1.0, abundance 1.0, no limits.
Profile: Land, Omnivore, Speech, density 1.0, lifespan 70, maturity 18, `o2_min 0.10 bar`, `t -12..38 C`,
`p 0.3..3.0 bar`; [NEW] mass 70 kg, sex system Two, manipulator 1.0, tech cap 16 (DECISIONS.md 41).
`human_can_live(c)` = `has_life && land_plants && 0.7 <= gravity_g <= 1.4 && -5 <= t_surface_c <= 35 &&
o2_bar >= 0.10 && 0.3 <= pressure_bar <= 3.0 && land_fraction >= 0.08 && star_class in {F, G, K, M}`.

### 3.31 Species -> SpeciesProfile (Python `profile_of`)

~~~
habitat: Land, Air -> Land ; Water -> Water ; Burrow -> Underground
diet:    Omnivore, Gatherer -> Omnivore ; Herbivore, Frugivore, RootEater -> Herbivore ; FungusFarmer -> Fungivore ;
         Scavenger, Predator, Insectivore -> Carnivore ; Planktivore, FilterFeeder -> Filter ; Photosynth -> Chemotroph
communication (from comm[0]): Speech -> Speech ; Whistle, VibrationSignal, EchoSignal -> Song ;
         Gesture, SkinPattern, ElectricSignal -> Sign ; Scent -> Chemical
density  = max(0.05, round3(abundance)) ; fire = species.fire
lifespan_y = life ; maturity_y = adult
(o2_min, p_min, p_max) = breathing row of the habitat (3.30) ; (t_min, t_max) = the PLAN's temperature range
solo_mind = plan not in COLLECTIVE_PLANS
[NEW] mass_kg = mass ; sex_system = sex_system ; manipulator = grip ; tech_cap = cap      // 3.30; DECISIONS.md 41
~~~

### 3.32 Biosphere of a planet at a year

~~~
biosphere(conditions c, year):
    None if !c.has_life || c.minds_from is None || year not finite || year < c.minds_from
    None if c.life_until is Some(u) && year > u
    epoch = epoch(year) ; count = minds(c.ref, epoch) ; None if 0
    build (memoized LRU 4096 on (conditions, epoch)):
        card   = biocard(c)
        slot_h = human_can_live(c) ? first slot s in 0..count with placement(seed, ref, epoch, s, human_share) : None
                 (no slot at all when human_share <= 0)
        fits   = plans (table order) with plan_can_live ; land = fits minus aquatic ; ocean = card.water >= OCEAN
        used = {} ; for slot in 0..count:
            if slot == slot_h: push human profile, weight = c.land_fraction ; used += Upright ; continue
            pool = (nothing pushed yet && !ocean) ? land : fits      // the first species of a land world is not aquatic
            pool = pool minus used, or pool itself if that is empty  // prefer distinct body plans
            if pool empty: continue
            plan = argmin over pool of h64(seed, "life-plan", world, epoch, slot, plan)
            used += plan ; sp = make_species(...)
            push profile(sp) ; weight = sp.abundance*(aquatic ? c.sea_fraction : c.land_fraction)
        None if nothing pushed or sum(weights) <= 0
        shares = weights/sum ; shares[last] = 1 - sum(others)        // exact unit sum
    Biosphere{ref, epoch, year, species, shares, founder: false}
~~~
Placement (replaceable strategy, its id is stored in saves):
`uniform(seed, ref, epoch, slot, share) = unit(seed, "human-place", path[0..5], epoch, slot) < share` (id "uniform/v1").
`scaled(base, suitable)`, `0 < suitable <= 1`: calls `base` with `min(1, share/suitable)` — compensates for the share of
worlds that can host the template at all.
`may_have_humans(ref, year)` = year finite && `minds > 0` && some slot passes placement. False guarantees that
`biosphere` contains no template species (cheap pre-filter before generating the planet).
[NEW] (DECISIONS.md 41) Conditions that are invalid or hold a non-finite number are refused by the port and never memoized.

### 3.33 Individual bodies

~~~
phase(sp, age)  = Immature if age < teen ; Adolescent if age < adult ; else Adult
stage(sp, age)  = stages[age < old ? phase : 3]          // template human: child < 12, teen < 18, adult < 55, elder
maturity(sp, age) = age is None ? 1 : clamp(age/adult, 0, 1)
development(teen, adult, age) (Python "imprint", 0..1, monotone):
    age < teen: 0.5*max(0, age)/teen ; else min(1, 0.5 + 0.5*(age - teen)/(adult - teen))
animal_development(life, age) = development(0.06*life, 0.1*life, age)     // non-sapient animals mature in ~1/10 of life
brain_power(sp, age) = (mass/70)^0.25 * max(0.02, maturity^1.5)           // adult human = 1.0
is_dormant(sp, age)  = age known && age < old && stage(sp, age) is a dormant stage (pupa)
strength(sp, age)    = age is None ? 1 : max(0.005, maturity^1.5)*(age >= old ? 0.75 : 1)
speed_at(sp, age)    = age is None ? speed
                     : 0 if dormant or (maturity < 0.05 && habitat != Water && repro == LiveBirth)   // carried infants
                     : round3(speed*(0.15 + 0.85*sqrt(maturity))*(age >= old ? 0.8 : 1))
sex_index(n, roll)   = min(n - 1, floor(roll*n))     // index into the n sexes of the species (Python pick_sex)
[NEW] body_draft(species_id, timing, age, span, sex_index) -> BodyDraft (2.8; DECISIONS.md 41):
    sex   = sex_index even ? Female : Male
    stage = age >= old ? Elder : Adult | Youth for phase Adult | Adolescent ; Immature: maturity < 0.15 ? Infant : Child

body_years(sp, phase, u_age, u_span, u_rest) -> (age, span):
    template human: (low, high) = (0,7) | (12,18) | (20,50) ; age = low + u_age*(high - low)
                    span = max(45 + 45*u_span, age + 1 + 20*u_rest)
    others: (low, high) = (0, 0.95*teen) | (teen, 0.99*adult) | (adult, 0.7*life)
                    span = max(life*(0.7 + 0.6*u_span), age + life*(0.02 + 0.2*u_rest))
young_body(profile, seed, key): u_x = unit(seed, "young-body", species_id, key, x) for x in age, span, rest, sex
    [NEW] Rust: young_body(profile, rng), u_x = rng.unit(x); the caller's stream key replaces (seed, species_id, key), and
    every species draws from its own sexes (profile.sex_system)
    (age, span) = body_years(.., Immature, ..) ; template human: sex = u_sex < 0.5 ? f : m ; phase Immature
genesis_body_of(profile, spec, rng) (replaces Python first_body, which was human only): sex from the spec if given (one the species
    has no body for is an error), else sex_index(n, u_sex) ; age from the spec if given (finite >= 0), else drawn as an Adult
    [NEW] (DECISIONS.md 41) a requested age has span = max(life, age + 1), so a body older than the species' life is still
    alive ; without one, age and span are drawn by body_years
body_facts(profile, age) = {species_id, is_template_human, solo_mind, development(teen, adult, age), age}
    non-template timing: teen = round3(0.6*maturity_y), adult = maturity_y, life = lifespan_y
~~~

### 3.34 Capability gates (the body-side precondition of actions; Python `species.can`, `can_hold`)

`can(sp, capability, age) -> Result<(), Reason>`, with `m = maturity`, `grown = age is None || phase >= Adolescent`:

| Capability | Body rule | Extra age rule |
|---|---|---|
| Fire | `fire && grip >= 0.5 &&` no limit in {NoFireUnderwater, VentsOnly, ThinAir, NoGrip} | grown |
| Write | `grip >= 0.6 &&` no NoFineWork | grown |
| Fly | habitat == Air | grown |
| Swim | habitat == Water or plan in {Upright, Furred} | habitat == Water or `m >= 0.25` |
| Dig | habitat == Burrow or `grip >= 0.5` | `m >= 0.25` |
| Run | habitat != Water && no NearlyImmobile && `speed >= 1.0` | `m >= 0.15 && speed_at(age) >= 1.0` |
| Machines | `tech_cap >= 7 &&` no TightTunnels | age is None or phase == Adult |

A dormant body can do none of them. Reasons are an enum (`BodyUnable`, `Dormant`, `Immature`), not text.

`can_hold(sp, kg, g = 1, fine = false, age, held_kg = 0, items = 0)` fails, in this order, when: `kg` not finite or <= 0;
`grip < 0.25 || hands < 1`; dormant; `items >= hands`; `fine && (grip < 0.6 || maturity < 0.3)`;
`held_kg + kg > mass*strength(age)*0.4*grip/max(0.5, g)`.

Other species-level helpers:
- `inflow(sp) = 0.0005*growth*min(2.0, 70/life)` — individuals arriving from neighbouring areas per hour;
- `diet_prey(sp)` — which generic animals the species hunts (3.36);
- `own_body(sp)` — what an individual knows about itself for free: limb layout, cover, habitat, sorted senses, signals.

### 3.35 Perception filter between bodies (Python `detect`, `recognizes`, `can_signal`, `shared_channel`)

~~~
enum Medium { Air, Water }
MEDIUM factor: Water: Sight 0.6, Hearing 1.5, Smell 1.2, Heat 0.3, Echolocation 1.3 ; Air: Electroreception 0.0
CROSS_MEDIUM (signal crossing the water surface): Sight 0.7, Light 0.7, Hearing 0.2, Vibration 0.5, all others 0
detect(senses, d, medium, lit, target_medium) -> senses that notice a target at distance d:
    for (sense, reach): r = reach*MEDIUM[medium].get(sense, 1.0)
        skip Electroreception outside water
        if target_medium differs from medium: r *= CROSS_MEDIUM.get(sense, 0)
        if sense in {Sight, Light} && !lit: r *= 0.35
        detected if r > 0 && d <= r
recognizes(via, d) -> (by_appearance, by_familiarity):
    by_appearance  = any of via in {Sight, Echolocation, Electroreception}      // tells what the target looks like
    by_familiarity = d <= 4.0 && any of via in {Smell, Hearing, Vibration}       // knows kin/acquaintances only up close
can_signal(a, b, d, medium_a, medium_b, lit_a, lit_b): each side must detect, through the sense that receives it,
    at least one signal of the other side (using detect with the receiver's medium and lighting)
shared_channel(a, b): some signal of a is received by a sense b has, and vice versa (distance-free)
~~~

### 3.36 Generic fauna tables (legacy data in `species.py`; consumed by the creatures subsystem)

~~~
ANIMAL_CLIMATE (min C, max C, min BioCard.water):
  worm (-10, 38, 0.1) ant (-5, 62, 0) beetle (-35, 62, 0) spider (-15, 50, 0) mouse (-25, 42, 0.05)
  rat (-20, 42, 0.05) bird (-30, 45, 0.05) dog (-30, 42, 0.05) bat (-10, 42, 0.1) butterfly (-2, 42, 0.15)
  fly (-5, 48, 0.05) dragonfly (2, 42, 0.25) frog (0, 38, 0.25) lizard (2, 62, 0) snake (0, 52, 0)
WATER_HEAT (max C; water stays liquid under ice, so no lower bound):
  fish 42, krill 62, jellyfish 38, snail 42, squid 34, eel 38
FLYERS = {bird, butterfly, fly, dragonfly, bat}
animal_fits(name, card): aquatic -> temperature <= WATER_HEAT ; land -> temperature in range && water >= min ;
                         flyers additionally need gravity <= 1.45 and air != Thin
LAND_PREY:  Predator {rat, mouse, bird, frog, lizard, snake} ; Insectivore {fly, butterfly, ant, beetle, dragonfly, spider, worm}
WATER_PREY: Predator {fish, squid, eel} ; Planktivore {krill, jellyfish} ; FilterFeeder {krill}
WATER_EATS (food web): fish {krill} ; squid {fish, krill} ; eel {fish, snail} ; jellyfish {krill}
WATER_CORE = (fish, krill) ; ANIMAL_SENSES default = Sight 8, Hearing 6, Smell 4
WATER_ANIMALS: per aquatic animal a triple (fish (6.0, 3.0, 12), krill (1.5, 0.8, 30), jellyfish (1.0, 0.4, 10),
  snail (3.0, 0.1, 16), squid (2.0, 3.0, 5), eel (9.0, 2.0, 4)); the meaning of the three numbers is not documented in
  this subsystem and nothing in sim/planet or sim/life reads them (most plausibly sense reach, speed, group size) —
  the creatures subsystem owns the semantics.
~~~

---------------------------------------------------------------------------------------------------------------

## 4. Public API

### 4.1 Crate `world_planet`

~~~rust
// --- generation tiers (pure, deterministic) ---
pub fn may_have_life(seed: u64, planet_id: u64, ov: &PlanetOverrides) -> Result<bool, PlanetError>;   // star + body
pub fn describe(seed: u64, planet_id: u64, ov: &PlanetOverrides) -> Result<FarCard, PlanetError>;     // + interior, air
pub fn generate(seed: u64, planet_id: u64, ov: &PlanetOverrides) -> Result<Planet, PlanetError>;      // + surface
pub struct FarCard { pub seed: u64, pub planet_id: u64, pub star: Star, pub body: Body,
                     pub interior: Interior, pub atmosphere: Atmosphere }
pub const EARTH: PlanetOverrides;                 // preset, see 2.3
pub enum PlanetError { UnknownKey(..), OutOfRange{key, lo, hi, got}, BadMoon(..), UnstableMoons,
                       VersionMismatch, FingerprintMismatch, BadRefineArgs }

// --- grid ---
pub fn grid(subdiv: u8) -> Arc<Grid>;             // process-wide memo
impl Grid { pub fn nearest_xyz(&self, p: [f64;3]) -> u32;
            pub fn barycentric(&self, i: u32, p: [f64;3]) -> ([u32;3], [f64;3]); }
pub fn latlon_to_xyz(lat_deg: f64, lon_deg: f64) -> [f64;3];

// --- planet queries (all &self, no mutation visible to callers; Planet: Send + Sync) ---
impl Planet {
    pub fn card(&self) -> PlanetCard;
    pub fn cell(&self, i: u32) -> CellView;
    pub fn nearest(&self, lat: f64, lon: f64) -> u32;
    pub fn neighbors(&self, i: u32) -> &[u32];
    pub fn rivers(&self) -> &[River];  pub fn lakes(&self) -> &[Lake];
    pub fn seas(&self) -> &[Sea];      pub fn continents(&self) -> &[Landmass];
    pub fn resources_at(&self, i: u32) -> [f64; 9];
    pub fn sample(&self, lat: f64, lon: f64) -> Sample;
    pub fn refine(&self, lat: f64, lon: f64, level: RefineLevel, n: u32) -> Result<RefinedPatch, PlanetError>;
    pub fn validate(&self) -> Vec<Violation>;
    pub fn fingerprint(&self) -> Fingerprint;
    pub fn to_recipe(&self) -> Recipe;            pub fn from_recipe(r: &Recipe) -> Result<Planet, PlanetError>;
    pub fn to_full_bytes(&self) -> Vec<u8>;       pub fn from_full_bytes(b: &[u8]) -> Result<Planet, PlanetError>;
}

// --- hydraulics (free functions, used by environment/water subsystems) ---
pub const KM3Y_TO_M3S: f64;
pub fn bankfull_ratio(year_days: f64) -> f64;
pub fn channel_geometry(q_bankfull_m3s: f64) -> ChannelGeometry /* {depth_m, width_m} */;
pub fn channel_discharge(width_m: f64) -> f64;

// --- thermodynamics helpers reused by weather ---
pub fn es_bar(t_k: f64) -> f64;  pub fn boiling_k(p_bar: f64) -> f64;
~~~

Building blocks that must stay individually callable (used in tests and by tools): `make_star`, `make_planet`,
`make_interior`, `make_atmosphere`, `make_relief`, `apply_sea_level`, `erode`, `make_climate`, `make_hydrology`,
`build_rivers`, `components`, `classify_biome`, `make_resources`.

### 4.2 Crate `world_life`

~~~rust
pub const BIO_EPOCH_YEARS: f64 = 2.0e6;
pub fn epoch_of(year: f64) -> i64;

pub trait Placement: Send + Sync {                // replaceable; id() is stored in saves
    fn id(&self) -> &str;
    fn places(&self, seed: u64, r: &PlanetRef, epoch: i64, slot: u32, share: f64) -> bool;
}
pub struct Uniform;  pub struct Scaled<P: Placement> { pub base: P, pub suitable: f64 }

pub struct LifeService { /* config, placement, LRU cache (4096) */ }
impl LifeService {
    pub fn new(config: LifeConfig, placement: Option<Box<dyn Placement>>) -> CosmosResult<LifeService>;
    pub fn may_have_humans(&self, r: &PlanetRef, year: f64) -> bool;
    pub fn biosphere(&self, c: &PlanetConditions, year: f64) -> Option<Biosphere>;
    pub fn founder_biosphere(&self, c: &PlanetConditions, year: f64) -> CosmosResult<Biosphere>; // template only, shares (1.0)
    pub fn species(&self, c: &PlanetConditions, year: f64, id: SpeciesId) -> Option<Arc<Species>>;   // [NEW] full record, see 8.3
    pub fn body_facts(&self, p: &SpeciesProfile, age_years: f64) -> CosmosResult<BodyFacts>;
    pub fn young_body(&self, p: &SpeciesProfile, rng: Stream) -> CosmosResult<BodyDraft>;   // [NEW] the stream key replaces (seed, key)
    // [NEW] (DECISIONS.md 41) sex and age from the spec when given, else drawn; a sex the species has no body for is an error
    pub fn genesis_body_of(&self, p: &SpeciesProfile, spec: &GenesisSpec, rng: Stream) -> CosmosResult<BodyDraft>;
    // an invalid SpeciesProfile is an error in body_facts, young_body, genesis_body_of and brain_power
    pub fn brain_power(&self, p: &SpeciesProfile, age_years: f64) -> CosmosResult<f64>;
}
pub fn human_can_live(c: &PlanetConditions) -> bool;
pub fn biocard(c: &PlanetConditions) -> BioCard;

// species biology (pure functions on &Species) — the body-side API for actions, perception and fights
pub fn phase(sp: &Species, age: f64) -> Phase;            pub fn stage(sp: &Species, age: f64) -> StageName;
pub fn maturity(sp: &Species, age: Option<f64>) -> f64;   pub fn development(sp: &Species, age: f64) -> f64;
pub fn strength(sp: &Species, age: Option<f64>) -> f64;   pub fn speed_at(sp: &Species, age: Option<f64>) -> f64;
pub fn is_dormant(sp: &Species, age: Option<f64>) -> bool;
pub fn can(sp: &Species, what: Capability, age: Option<f64>) -> Result<(), Unable>;
pub fn can_hold(sp: &Species, req: HoldRequest) -> Result<(), Unable>;
pub fn detect(senses: &SenseMap, d_m: f64, medium: Medium, lit: bool, target_medium: Option<Medium>) -> SenseSet;
pub fn recognizes(via: SenseSet, d_m: f64) -> (bool, bool);
pub fn can_signal(a: &Species, b: &Species, d_m: f64, ma: Medium, mb: Medium, lit_a: bool, lit_b: bool) -> bool;
pub fn shared_channel(a: &Species, b: &Species) -> bool;
pub fn inflow_per_hour(sp: &Species) -> f64;              pub fn diet_prey(sp: &Species) -> Option<&'static [Animal]>;
pub fn animal_fits(a: Animal, card: &BioCard) -> bool;
~~~

### 4.3 Events

Neither half emits events in Python: both are pure derivations from the seed, so nothing needs to be logged for
replay. **[NEW]** For audit the cosmos/assembly layer may append one ledger record per first materialization:
`PlanetMaterialized{ref, model_version, fingerprint}` and `BiosphereResolved{ref, epoch, species_ids, placement_id}`; on
replay a differing fingerprint is a hard error (model drift detection).

---------------------------------------------------------------------------------------------------------------

## 5. Dependencies and cross-cutting needs

| Need | Provider | Notes |
|---|---|---|
| Keyed hash `h64`/`unit`, PRNG streams, normal deviates | **core** | one implementation for the whole engine; domain strings listed in 3.1 and 3.26 are part of the save format |
| Planet address `PlanetRef`, address -> overrides, planet cache, far cards | **cosmos** | cosmos calls `may_have_life` / `describe` / `generate` and builds `PlanetConditions` from `card()` (`solar_day_h` falls back to `rotation_h` when locked) |
| Life window `biosphere_from`, `minds_from`, `life_until` | **cosmos** (habitat) | minds additionally need `O2 >= MINDS_MIN_O2_BAR` there; life only consumes the three numbers |
| World time base | **core** | life needs only the absolute world year (f64); planets are timeless snapshots at `star.age_gyr` |
| IDs | **core** | cell index `u32` (stable for a given subdiv), river/lake/sea/landmass dense ids, `SpeciesId{world48, epoch, slot}` |
| Ledger / event log | **core** | optional audit records only (4.3) |
| Units | **core** | all annual rates (mm/yr, km3/yr) are per `YEAR_S = 3.156e7 s` regardless of the planet's own year |

Consumers (what the rest of the world takes from here):
- **society**: `card`, `cell`, `nearest`, `sample`, `refine`, columns (biome, resources, rivers, fresh water, fertile soil)
  for settlement placement and economy; `Biosphere` (profiles + shares) for population by species.
- **environment / weather / water**: climatology columns, `sample` (elevation, lake depth, river width),
  `channel_geometry`, `bankfull_ratio`, `es_bar`, `boiling_k`, atmosphere record, day/year length, tides.
- **hazards**: slope from `refine`, volcano and boundary columns, sky (star, moons).
- **body**: species envelope (mass rule `M/max(0.6, g)`, hands, grip, senses, stages), `FLYERS`.
- **actions / fight / perception / literacy**: `can`, `can_hold`, `speed_at`, `strength`, `detect`, `recognizes`,
  `can_signal`.
- **names/language**: `name_seed` of a species.

No dependency of planet on life, and none of life on planet code (life sees only `PlanetConditions`).

---------------------------------------------------------------------------------------------------------------

## 6. Invariants and test cases to port

### 6.1 Deterministic reference vectors (independent of the RNG: every sampled input is overridden)

Computed with the Python engine; port with relative tolerance 1e-9.

**Earth preset** (`describe(1, 0, EARTH)`; only the mantle composition depends on the RNG):
- star: L 1.0, R 1.0, Teff 5772.0, class G, t_ms 10.0, hz_inner 0.950443247520335, hz_outer 1.6760038078849773,
  frost line 2.7, disk 0.01;
- body: radius_earth 1.00186520125, radius_km 6382.883197163751, area_km2 511968992.1928666, density 5482.523453519417,
  gravity 9.78300345742952 m/s2 (0.9972480588613171 g), escape 11.175309247284549 km/s, year 365.25 d,
  solar day 23.99952642773459 h, not locked, lock time 82.60368405324432 Gyr, one moon (distance 384887.85678897414 km,
  period 27.33756450207358 d, tide 0.3580717610593297 m), tide_range 1.0463744827383117 m, flux 1.0001394741741425;
- interior: core radius fraction 0.5472842040475863, radiogenic 19.870003090905573 TW, heat 45.70100710908282 TW,
  heat flow 0.0892651855991047 W/m2, tectonics, dynamo, field 31.487882745869666 uT, volcanism Moderate
  (index 1.0260366160816632); crust SiO2 0.5941, Al2O3 0.1584, CaO 0.0644, FeO 0.0693, MgO 0.0446, Na2O 0.0297,
  K2O 0.0248, other 0.0149;
- atmosphere: retention 0.9698206746142013; N2 0.7523023875256777, O2 0.2095, Ar 0.009109288823996817,
  CO2 0.0003103788178809234, H2O 0.016753803557432473, CH4 1.7e-6 bar; total 0.9879775587249879; albedo 0.3;
  tau 0.8393481011704269; T_eq 254.84185886704432 K; T_surf 287.92879085056484 K; boil 372.432243440397 K; Liquid;
  surface water 1332106885.8230824 km3; life, photosynthesis, land plants.

**Venus-like** (star 1.0, age 4.57, feh 0, a 0.723, e 0.007, mass 0.815, cmf 0.30, water 2e-4, rotation 5832 h,
obliquity 3, no moons, no tectonics, rad 1, n2 1, co2 1.5): gravity 0.8983726278255919 g, flux 1.9130840280535648,
not locked (rotation overridden; lock time 0.0458593753484478 Gyr), solar day 70946.59641329326 h, heat flow
0.08339301793897454, no dynamo, volcanism Low (0.3834161744320669); retention 0.8170048141719877; CO2 59.344455200787394,
N2 0.5143186117401575, Ar 0.006227651087626333, H2O 0.0003230460905220824 bar; total 59.8653245097057; albedo 0.7;
tau 73.29152741035533; T_surf 663.2559222448617 K; boil 541.7579861278352 K; Steam; no surface water; no life.

**Mars-like** (a 1.524, e 0.093, mass 0.107, cmf 0.24, water 2e-5, rotation 24.6, obliquity 25.2, no moons, no
tectonics, factors 1): radius 0.5573210683901034 R_E, gravity 0.34482174042060737 g, escape 4.901210489667437 km/s,
flux 0.43243052355527634; retention 2.0460929747630183e-4; total 0.001478913656424903 bar (CO2 0.0014597076823462266);
albedo 0.15002711341703445; T_surf 222.76424014009535 K; boil 273.16; water None.

**Helpers**: `boiling_k`: 0.005 -> 273.16; 0.01 -> 275.92095225942353; 0.1 -> 317.1177616548102; 1.01325 -> 373.15;
10 -> 452.12959433632835; 100 -> 574.4051319096703; 300 -> 647.0. `es_bar`: 250 -> 0.0015917706301243574;
273.15 -> 0.008354335379914144; 288 -> 0.021030390027421013; 500 -> 28.16792319730711.
Channel: ratio 4.707921934346; WIDTH_K 6.749998419102937; SPEED_K 0.6358291109248305; PARTIAL_YEARS 0.9102392266268375;
`channel_geometry(100) = (1.4701306126388503, 67.49998419102937)`.

### 6.2 Property tests from `test_planet.py` (statistical, RNG-dependent: keep the bounds, not the numbers)

- Earth preset, seed 1: radius 1.0 +-0.02; g 9.8 +-0.3; density 5510 +-200; area/5.1e8 = 1 +-0.04; year 365.25 +-0.5;
  tide range 1.05 +-0.25 m; L 1 +-0.02; Teff 5772 +-40; hz_inner < 1 < hz_outer; heat 30..65 TW; field 15..60 uT;
  pressure 1.0 +-0.08; T 288 +-6; T_eq 255 +-6; O2 fraction 0.21 +-0.02; N2 0.77 +-0.03; sea fraction 0.55..0.82;
  more than 5 rivers; coldest cell mean < -10 C, warmest > 20 C; `validate()` empty.
  (Python seed 1 gives: sea 0.750, ice 0.116, 297 rivers, 3 lakes, 15 landmasses, max elev 8583.6, min -5501.9,
  t -31.5..31.2 C, land precip 732 mm, Hadley 29.97 deg, world type Terran — informative only.)
- Venus-like: 550 <= T <= 850 K, 20 <= p <= 200 bar, no sea cells, no O2, no dynamo, valid.
- Mars-like: p < 0.2 bar, T < 250 K, g < 0.5, valid.
- Earth at 0.5 AU: no sea, no O2, valid. Earth presets for seeds 1..3 have at least one lake in total.
- Determinism: same (seed, id, overrides) -> same fingerprint; different seed -> different fingerprint.
- Unknown override key -> error.
- Round trip: recipe and full formats both restore a planet with the same fingerprint, identical full dump and
  identical `refine(10, 20, City, 5)`.
- Tampering with any stored value (a column cell, `star.mass_sun`, `atmosphere.pressure_bar`, a resource cell) is
  detected on load. Different explicit moons -> different fingerprint. Query results are copies (mutating them does not
  change the planet).
- Sum of cell areas / planet area = 1 to 9 decimals.
- `nearest` equals brute force for 300 random points (dot product equal to 9 decimals).
- Neighbour relation symmetric.
- Seas' cells partition the sea mask exactly; landmasses' cells partition its complement.
- Every river chain of confluences ends in sea, lake or endorheic without cycles; `surface_m` never rises along a course.
- Resources: with `photosynthesis = false, o2_bar = 0` -> no O2, max coal = 0, max fertile soil = 0; the living Earth has
  coal > 0 and copper > 0 somewhere; fresh water is 0 on every sea cell.
- Refinement: sampling exactly at a cell centre returns that cell as owner, the cell's land/sea flag and (non-lake)
  its elevation within 0.06 m; for 1500 random points the owner is the nearest cell or one of its neighbours, `land`
  equals the owner's land flag, dry land has `elev > 0` and sea `elev < 0`; results are independent of query order;
  the same point has the same elevation at all four levels; every cell centre of a river course samples as river with
  that river's id; Street level has spacing 0.01 km.
- Diversity: 6 random planets at subdiv 4 (seed 100) all validate.

### 6.3 Regression tests from `test_planet_fixes.py`

- No land ice with `max(t_jan, t_jul) >= 5.01` C (Earth, seeds 1..3, both hemispheres).
- 60 random planets (seed 144, subdiv 3): no river or lake cell at or above boiling (+0.02), all validate.
- Tidally locked planets (seed 259, 80 planets, more than 5 locked): `tide_range_m <= static_tide_m*min(1, 3e) + 1e-6`.
- Rejected overrides: n_plates 200 or 0; mass 0, -1, NaN; a_au 0, inf, 0.005; eccentricity 1; star_mass 0; rotation_h 0;
  a moon missing a field; `tectonics = 1` (non-boolean).
- Explicit moons at 30.0 and 30.2 radii with mass ratio 0.01 -> error (unstable).
- Generated moon pairs (seed 11, 200 planets, more than 5 pairs) satisfy the Hill-gap criterion (factor 0.999).
- Airless locked world (star 0.5, age 5, a 0.12, mass 0.3, no water, n2 = co2 = 0, no moons, subdiv 3): locked,
  p < 1e-3 bar, coldest cell < -150 C, hottest more than 150 K above the coldest.
- Earth seeds 1..3: exactly one connected sea component.
- `apply_sea_level` on random heights (uniform -5000..3000, subdiv 4, area 5.1e8, volume 1e9 km3): resulting sea volume
  within 2 %.
- Steam worlds (seed 365, 120 planets): `T_surface >= boiling_k(p) - 0.5` and `pH2O <= 1.001*es_bar(T)`.
- Rivers do not climb: along sampled polylines (every 8th point) rises > 0.5 m on at most max(1, used/30) edges.
- Coast continuity: bisecting land/sea transitions to ~1 m gives elevation jumps < 5 m (40 coast pairs per planet);
  same for lake shores, and the dry shore is less than 1 m below the lake level.
- Land share from 3000 random samples equals the grid land share within 0.035.
- Lake depth at a point: > 0 everywhere in a lake; `elev + depth = level` within 0.0101 m (plain lake points);
  next to the sea both are scaled by `psi`; never deeper than `max(0.01, lake.max_depth_m)` (+0.1 for rounding);
  `None` on land, in the sea, in a river channel and where an inland river cuts the lake; `sample` and `refine` agree.
- Lake mean depth: equals the area-weighted mean over the lake's current cells within 1e-9 relative; cells above the
  level count as zero; computed once per lake; `None` when unknown (no/zero/negative max depth, no cells, mean <= 0);
  lake ids equal list positions; computing it does not change the fingerprint.

### 6.4 Channel tests (`test_channel.py`)

Exponents sum to 1; `W = WIDTH_K*sqrt(Q)` and `W*D*V = Q` for Q in {0.01, 1, 100, 2e5} to 12 decimals;
`WIDTH_K = 9.79*r^-0.24`, `1/(WIDTH_K*SPEED_K) = 0.233`; `round(bankfull_ratio(), 2) = 4.71`, `round(WIDTH_K, 2) = 6.75`,
`round(SPEED_K, 3) = 0.636`; tenfold discharge -> log10 width ratio 0.5, depth ratio 0.4; zero/negative input -> zeros;
`channel_discharge` inverts the width law; `bankfull_ratio(0.1) = ln(1.0001)` (short-year guard);
`KM3Y_TO_M3S*YEAR_S = 1e9`; a sampled river's `river_width_m` equals the bankfull width of the cell's own flow.

### 6.5 Life tests (`test_service.py`)

- `LifeService` requires a config (no default share).
- Determinism and serde round trip of `Biosphere` (60 worlds).
- Shares: same length as species, all > 0, sum = 1 to 12 decimals (300 worlds, more than 50 with minds).
- Conditions decide species: with `sea 0.05 / land 0.95` no species has Water habitat; with `sea 0.95 / land 0.05` all
  species are Water (400 worlds, share 0).
- No biosphere when `has_life = false`, `minds_from = None`, `year < minds_from` or `year > life_until`.
- Template share 0 -> never present; share 1 -> exactly one template species in every biosphere of a suitable world;
  share 0.01 over 12 000 world-epochs -> measured share of template among all species within 0.6x..1.4x of 0.01.
- `may_have_humans == false` implies no template species in `biosphere` (1500 cases); the converse direction: a
  biosphere with the template implies `may_have_humans`.
- Placement is replaceable (never / always); `Scaled(base, 0.5)` passes 0.02 for share 0.01, `Scaled(base, 0.001)`
  passes 1.0 for share 0.5; `suitable` of 0.0 or 1.5 is rejected; `Uniform` is pure.
- Unfit worlds never host the template: gravity 1.6; T 330 K; O2 0.02 bar; pressure 5 bar; sea 0.95; no land plants;
  star class A.
- Bodies: `young_body` is deterministic per key, phase Immature, sex f or m for the template, `span > age`;
  for other species `age < maturity_y`. Development is monotone over ages 0, 3, 8, 12, 15, 18, 40 with 0.0 at 0 and
  1.0 from adulthood. Ages -1, NaN, inf and non-numbers are rejected. `brain_power(human, 2) < brain_power(human, 30) = 1.0`.
- A profile that merely claims to be the template (changed id, lifespan 71, or flag flipped on another species) is not
  treated as the template.
- The Earth preset (seeds 1..8, subdiv 2) satisfies `human_can_live`; a founder biosphere there is exactly
  ((template), (1.0)); gravity 1.9 -> founder biosphere refused.

### 6.6 Additional invariants worth asserting in Rust

- `describe(...)` fields are bit-identical to the same fields of `generate(...).card()`.
- An override changes only quantities that causally depend on it (draw-order discipline, 3.1).
- `may_have_life == false` implies `atmosphere.life == false` (scan 10 000 planets).
- `frac` sums to 1 within 1e-12; exactly 12 pentagon cells; `n = 10*4^s + 2`.
- No lakes, rivers or wetlands when `water_state` is None or Steam (fails in Python, see 7.1).
- `life == true` implies `water_state == Liquid`; `land_plants` implies `photosynthesis` implies `life`.

---------------------------------------------------------------------------------------------------------------

## 7. Known bugs and weak spots in the Python version

Status of the Python tests at the time of reading: all 71 planet tests pass (`test_planet` 26, `test_planet_fixes` 35,
`test_channel` 10 of the same run). `sim/life/tests/test_service.py` could not be imported in the inspected
environment: it imports `sim.society.polity_base`, whose package pulls in `networkx`, which is not installed — the
life tests were therefore read, not run.

1. **Lakes on waterless planets (verified).** `make_hydrology` ignores its `wet` argument. On a cold dry world
   `runoff = 0` and `pet = 0`, so `q >= need` is `0 >= 0` and every depression deeper than 120 m becomes an "open fresh
   lake". The Mars-like test planet (subdiv 4) has 49 lakes covering 22 % of the surface, up to 7.5 km deep, with biome
   Lake and `fresh_water = 1`, while `water_state = None`; 3 of 34 random dry planets show the same. `validate()` does
   not notice. Rust: if water is not Liquid/Frozen skip steps A-C (no depressions as lakes); require strictly positive
   inflow for any lake; add the invariant of 6.6 to `validate`.
2. **Life flag may outlive its ocean (latent).** When the biosphere has life but no photosynthesis (`ch4 = 1e-5`) and
   the re-solved climate is not Liquid, Python keeps `life = true` (the reset only fires for `o2 || photo`). Not observed
   in 3000 random planets. Rust: reset on `final.state != Liquid` unconditionally.
3. **Sub-sea-level land is erased.** `apply_sea_level` floors all non-sea cells at +1 m, so basins below sea level that
   are not connected to the ocean are lifted to +1 m and can never hold a lake, contrary to the code comment. As a
   consequence there is always exactly one sea component, and the Sea / InlandSea kinds are unreachable. Rust: keep the
   true negative elevation for unconnected basins and let hydrology fill them (salt lake or dry depression); relax
   `validate` rule 7 to "land below 0 must be endorheic". Mark as behaviour change.
4. `build_rivers`: the branch "mouth has no receiver and is a lake cell" is unreachable (river cells are never lake
   cells); `into` mixes cell index, lake id, river id and None in one field. Rust: the `RiverEnd` enum of 2.2.
5. **Season columns are mislabelled.** `t_jul_c`/`t_jan_c` are the two solstice extremes (declination +-obliquity), not
   calendar months; orbital eccentricity does not enter seasons at all; latitude is rounded to whole degrees
   (banker's rounding in Python). Rust: name them `t_north_summer_c` / `t_south_summer_c`, interpolate the latitude table
   linearly, see 8.5.
6. **"Per year" means per Earth year** (`YEAR_S`) for flow while `year_days` is the planet's own year, and
   `year_days = 365.25*sqrt(a^3/M)` uses a 365.25-day unit whereas `YEAR_S` is 365.28 days. The channel constants and
   `sample` use `bankfull_ratio()` at 365.25 days for every planet. Rust: one constant `EARTH_YEAR_S = 365.25*86400`, all
   rates documented as per Earth year; `bankfull_ratio(planet.year_days)` used consistently (8.9).
7. Explicit moons inside the Roche limit or outside 0.45 Hill radii are silently dropped, while an explicit pair that
   is too close raises an error. Rust: explicit moons that cannot exist are always an error.
8. The temperature lapse in `sample` is a fixed `6.5*g` K/km, while the climate uses
   `6.5*g*(wet ? 1 : 1.5)*min(1, p/0.1)`; airless bodies get a lapse rate in refinement only. Rust: store the lapse in
   the planet and use the same value in both places.
9. Life: `vents` is always false, so every aquatic species has `tech_cap = 0` and the VentsOnly limit is dead; `card_of`
   never produces ToxicLowlands air, Binary or WhiteDwarf stars, so those branches are dead; `species.human_fits`
   duplicates `profiles.human_can_live` and is unused; `SHORE`, `EPOCH_CYCLES` users, `WATER_ANIMALS` are unused here.
10. **Two disconnected species models.** `_make` builds a rich record (senses, mass, grip, hands, sexes, stages,
    limits, speed) but `LifeService` returns only the 16-field `SpeciesProfile`; the world code that needs bodies
    (`species.can`, `can_hold`) is in practice fed the hard-coded human dict. Non-template bodies get sex "" and a single
    stage label; `brain_power` refuses non-templates "because mass is unknown" although `_make` computed it.
    Rust: `Species` is the single source; the profile is a view (8.3).
11. Comm fallback can raise (Python `StopIteration`) if a species ends with no sense that receives any signal
    (not reachable with the current table, but one table edit away). Rust: return an error at table-validation time.
12. Template detection by whole-record equality (`profile == HUMAN_PROFILE`) is a runtime anti-forgery trick. Rust:
    `SpeciesId::Template(TemplateId)` is unforgeable by construction.
13. Russian display strings are used as dictionary keys and enum values throughout `species.py`/`profiles.py`
    (habitats, senses, diets, limits, capability names, error reasons). Rust: enums; localisation is not this
    subsystem's concern.
14. `Planet.cell()` silently omits resource columns (separate `resources_at`); `card()` deep-copies large dicts on
    every call. Rust: typed views and borrowed slices.
15. `may_have_life` returns true whenever the `photosynthesis` key is present, even when it is `false` (harmless,
    conservative).
16. The moisture model has no memory of water bodies other than the sea (lakes do not evaporate into the air),
    and precipitation is rescaled to a global target, so local water balance is closed only through runoff. Keep,
    but see 8.6.

---------------------------------------------------------------------------------------------------------------

## 8. Improvements for the Rust design

1. **Typed, staged pipeline.** `StarSystemSeed -> (Star, Body) -> FarCard -> Surface -> Planet` as explicit stage
   structs; each stage is a pure function of the previous one plus named streams. `describe` and `generate` share the
   first stages by construction. Struct-of-arrays columns (2.6), enums instead of numeric codes and strings.
2. **Parallel generation.** Per-cell loops (noise fields, climate, resources, biomes) are embarrassingly parallel
   (`rayon`); sequential parts (priority floods, routing, plate growth) stay single-threaded. Because sequential RNG
   streams are consumed only in the sequential parts, results stay deterministic. Refinement caches behind
   `OnceLock`/sharded maps so that `Planet: Sync` and `sample` can be called from many agents at once.
3. **One species record.** `LifeService::species(conditions, id) -> Arc<Species>` returns the full generated record;
   `SpeciesProfile` is `Species::profile()`. Bodies of every species draw their sex from the species' own list
   (`sex_index`) and get `brain_power` from the species' own mass. The drawn `BodyDraft` holds the two-valued contract
   `Sex` (parity of `sex_index`) and the contract `LifeStage`, so a third sex reads `Female` and a pupa `Youth`; the
   species' own stage name comes from `biology::stage(sp, age)` (3.33; DECISIONS.md 41).
   The template human is just a `Species` value loaded from data. **[NEW]** generalise
   `human_share` to a list `templates: Vec<(Species, share, Box<dyn Placement>)>` so that an engine user can seed any
   number of hand-authored species; the built-in list contains only "human".
4. **Data tables as embedded files.** `data/life/body_plans.ron` (3.29), `data/life/fauna.ron` (3.36),
   `data/planet/biomes.ron` (thresholds of 3.18) and `data/planet/resources.ron` (coefficients of 3.17), embedded with
   `include_str!` and validated at start-up (ranges, every signal has a receiving sense, etc.). They are small; do not
   load them at run time.
5. **[NEW] Monthly climatology.** Store 12 monthly mean temperatures and precipitation shares per cell instead of two
   solstice extremes: the monthly insolation loop already exists (`tab_m` is the mean of 12 declinations). Add the
   eccentricity term `(a/r)^2` per month. The weather subsystem then has a seasonal cycle to modulate, and ice/biome
   rules can use "warmest month" properly. Keep `t_north_summer`/`t_south_summer` as derived values for parity tests.
6. **[NEW] Net primary productivity and carrying capacity.** Add a per-cell `npp_g_m2_y` column from the Miami model
   (Lieth 1975): `NPP = min(3000/(1 + exp(1.315 - 0.119*T_c)), 3000*(1 - exp(-0.000664*P_mm)))`, zero without land
   plants / on ice, scaled by `STAR_LIGHT`-like stellar spectrum factor. Society and fauna need one number for "how much
   life can this place feed"; Python approximates it ad hoc from biome names and `fertile_soil`.
7. **[NEW] Soil and ground.** Add `soil: {texture: Clay|Loam|Sand|Rock|Peat|Ice, depth_m}` per cell and in `Sample`,
   derived from biome, slope, flow (alluvium), volcano (ash soils) and crust composition. The Python environment layer
   documents this gap explicitly (it cannot decide when ground turns to mud because only a word for the ground exists).
8. **[NEW] Slope and aspect query.** `Planet::gradient(lat, lon, scale_km) -> {slope_deg, aspect_deg}` by central
   differences of `sample` (hazards and movement currently difference `refine` patches themselves).
9. **Channel constants per planet.** Compute `WIDTH_K` from `bankfull_ratio(planet.year_days)` and scale discharge
   to the planet's gravity only if a sourced law is added; until then keep the Earth-calibrated constants but route all
   uses through one function taking the planet.
10. **[NEW] Hydrothermal vents for aquatic species.** Derive `vents` from the planet (`plate_tectonics ||
    volcanism >= High`) instead of the constant `false`, which gives aquatic species with good grip a tech cap of 2 as
    the Python tables intend. The Rust code does this without adding `tectonics` and `volcanism` fields: cosmos
    evaluates the rule on the generated planet, also requires a sea (at least one sea cell) for the vents to be under,
    and hands life the result as `PlanetConditions.hydrothermal_vents` (s02 3.9; DECISIONS.md 41). The cap of 2 is a ceiling of the body only:
    the species still has no fire, so the society keeps it Neolithic (s04b C.5 rule 1).
11. **[NEW] Non-sapient fauna as generated species.** Replace the 21 hard-coded Earth animals by the same generator
    used for sapients, run with ecological roles (grazer, browser, small predator, apex predator, scavenger,
    pollinator, plankton, filter feeder) per biome group; keep the Earth list as the template set for Earth-like
    planets. Scope: tables and a `fauna(conditions, biome) -> Vec<AnimalKind>` function; behaviour belongs to the
    creatures subsystem.
12. **Honest validation.** Turn `validate()` into typed `Violation` values and run it in debug builds at the end of
    `generate`; add the new invariants of 6.6 and 7.1-7.3.
13. **Grid lookup.** Keep the bucket + hill-climb (validated against brute force); optionally replace with a direct
    icosahedron-face descent (O(subdiv)) later. `barycentric` should return the containing triangle id so that
    `sample` does not recompute it in `phi`.
14. **Explicit snapshot time.** A planet is a snapshot at `star.age_gyr`. Expose `snapshot_age_gyr` and document that
    biosphere epochs change the species, not the geography; do not regenerate the surface for a different age (the
    continental-fraction draw depends on age, coastlines would jump).
15. **Fixes from section 7** applied by default: 7.1, 7.2, 7.4, 7.5 (naming), 7.6, 7.7, 7.8, 7.10-7.13. 7.3 is a
    behaviour change behind a model-version bump (it alters hypsometry statistics and adds inland seas).

### Dropped (not specified on purpose)

- `profiles.STAR_BY_CLASS` and all Russian display strings (stage words, limit sentences, refusal reasons, limb
  descriptions): prose; replaced by enums.
- `species._name` syllable table: naming belongs to the names subsystem (only `name_seed` is exported).
- `LifeService.first_biosphere` / `first_body` tied to `FirstLifeSpec` (a fixed named heroine, female, 25, "modern"
  Earth): book canon. The mechanics survive as `founder_biosphere` and `genesis_body_of`.
- `laws.judge_body` over `BodyFacts.imprint` (which bodies a wandering mind may take): book canon. The developmental
  index itself is kept as `development`.
- `laws.HUMANS["share_of_sapient_species"] = 0.01`: a setting of the assembly layer, not of this subsystem
  (`LifeConfig.human_share` has no default).
- `sim/compat/planet.py`, `sim/compat/species.py`: import shims for old module names.
- The `--measure` CLI modes of the test files: ad-hoc statistics printers (useful as a future benchmark binary only).
