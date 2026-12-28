//! The wild patch (s10 2.7, 4.2-4.8, 6.2): a 410 m x 410 m square of 41 x 41 tiles around a
//! focus body, with anonymous fauna and people, hunting, arrivals, focus movement with a BFS
//! detour, an action gate and a perception slice. The focus is any person an observer follows
//! (no hero). The scene RNG is a SplitMix64 state stored in the snapshot, seeded from a keyed
//! stream; the call order is part of the behaviour.
use crate::det::{stream, D_PATCH};
use crate::error::{bad, SimError, SimResult};
use crate::sky::{phase_of, DayPhase};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use we_contracts::keys::SpeciesId;
use we_core::canon::{self, Hash128};
use we_core::id::{PersonId, WorldSeed};
use we_core::math;
use we_core::time::DayClock;

pub const CELL_M: f64 = 10.0;
pub const GRID: usize = 41;
pub const SIZE_M: f64 = 410.0;
pub const AREA_KM2: f64 = 0.1681;
pub const MAX_PEOPLE: u64 = 120;
pub const MAX_FAUNA: u32 = 60;
/// Most minutes of one step: 24 h, a limit of the method and not the day of the planet.
pub const MAX_STEP: u32 = 1440;
/// Kill chance per hunter, matching prey and minute in one tile (s10 4.4) \[unverified\].
pub const ATTACK: f64 = 0.004;
/// Hourly inflow share of the missing group members \[unverified\].
pub const INFLOW: f64 = 0.12;
/// Minutes of the unit year (365 standard days) the per-year rates of the species are given in.
pub const MIN_PER_YEAR: f64 = 525_600.0;
pub const PATCH_FORMAT: u8 = 3;
/// Entries of the perception slice.
pub const MAX_SEEN: usize = 40;
const TAU: f64 = core::f64::consts::TAU;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tile {
    Sea,
    Lake,
    River,
    Open,
    Street,
    House,
    Yard,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Medium {
    Land,
    Water,
    Underground,
}

impl Medium {
    /// Passable tiles per medium (s10 2.7).
    pub const fn passable(self, t: Tile) -> bool {
        match self {
            Medium::Land => matches!(t, Tile::Open | Tile::Street | Tile::Yard | Tile::River),
            Medium::Water => matches!(t, Tile::Sea | Tile::Lake | Tile::River),
            Medium::Underground => matches!(t, Tile::Open | Tile::Street | Tile::Yard),
        }
    }
    /// Design default speeds, m/min (s10 4.2 `SPEED`) \[unverified\].
    pub const fn speed(self) -> f64 {
        match self {
            Medium::Land => 70.0,
            Medium::Water => 50.0,
            Medium::Underground => 30.0,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementKind {
    Wild,
    Hamlet,
    Village,
    Town,
    BigCity,
}

impl SettlementKind {
    pub const fn of(people: u64) -> SettlementKind {
        match people {
            0 => SettlementKind::Wild,
            1..=99 => SettlementKind::Hamlet,
            100..=1999 => SettlementKind::Village,
            2000..=99_999 => SettlementKind::Town,
            _ => SettlementKind::BigCity,
        }
    }
    /// Tameness of fauna density (s10 4.2).
    pub const fn tameness(self) -> f64 {
        match self {
            SettlementKind::Wild => 1.0,
            SettlementKind::Town => 0.25,
            SettlementKind::BigCity => 0.1,
            _ => 0.6,
        }
    }
}

/// Biomes with a fauna richness (s10 4.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchBiome {
    Ocean,
    SeaIce,
    Lake,
    IceSheet,
    Tundra,
    Taiga,
    TemperateForest,
    TemperateRainforest,
    Grassland,
    Shrubland,
    Desert,
    Savanna,
    TropicalSeasonalForest,
    TropicalRainforest,
    Alpine,
    Wetland,
    Barren,
}

impl PatchBiome {
    pub const fn richness(self) -> f64 {
        match self {
            PatchBiome::Ocean | PatchBiome::Lake | PatchBiome::Grassland | PatchBiome::Savanna => {
                1.0
            }
            PatchBiome::SeaIce | PatchBiome::Alpine => 0.2,
            PatchBiome::IceSheet => 0.02,
            PatchBiome::Tundra => 0.3,
            PatchBiome::Taiga => 0.8,
            PatchBiome::TemperateForest | PatchBiome::Wetland => 1.2,
            PatchBiome::TemperateRainforest | PatchBiome::TropicalSeasonalForest => 1.3,
            PatchBiome::Shrubland => 0.6,
            PatchBiome::Desert => 0.15,
            PatchBiome::TropicalRainforest => 1.5,
            PatchBiome::Barren => 0.0,
        }
    }
    /// \[NEW\] The name the biome is saved under.
    pub const fn key(self) -> &'static str {
        match self {
            PatchBiome::Ocean => "ocean",
            PatchBiome::SeaIce => "sea_ice",
            PatchBiome::Lake => "lake",
            PatchBiome::IceSheet => "ice_sheet",
            PatchBiome::Tundra => "tundra",
            PatchBiome::Taiga => "taiga",
            PatchBiome::TemperateForest => "temperate_forest",
            PatchBiome::TemperateRainforest => "temperate_rainforest",
            PatchBiome::Grassland => "grassland",
            PatchBiome::Shrubland => "shrubland",
            PatchBiome::Desert => "desert",
            PatchBiome::Savanna => "savanna",
            PatchBiome::TropicalSeasonalForest => "tropical_seasonal_forest",
            PatchBiome::TropicalRainforest => "tropical_rainforest",
            PatchBiome::Alpine => "alpine",
            PatchBiome::Wetland => "wetland",
            PatchBiome::Barren => "barren",
        }
    }
    pub const fn vegetated(self) -> bool {
        !matches!(
            self,
            PatchBiome::IceSheet | PatchBiome::SeaIce | PatchBiome::Barren
        )
    }
}

/// Miami model of net primary production, g dry matter / m2 / yr (Lieth 1975): precipitation in mm/yr, temperature in C.
pub fn npp_miami(p_mm: f64, t_c: f64) -> f64 {
    let by_p = 3000.0 * (1.0 - math::exp(-0.000664 * p_mm.max(0.0)));
    let by_t = 3000.0 / (1.0 + math::exp(1.315 - 0.119 * t_c));
    by_p.min(by_t)
}

/// Earth reference NPP: 56.4 Pg C/yr (Field et al. 1998) over 1.33e8 km2 ice-free land, dry = C/0.45.
pub const NPP_EARTH: f64 = 942.3;

/// Aquatic metabolic rate relative to 15 C (Allen, Gillooly & Brown 2005, E = 0.32 eV).
pub fn water_rel(t_c: f64) -> f64 {
    math::exp(0.32 / 8.617e-5 * (1.0 / 288.15 - 1.0 / (t_c.max(0.0) + 273.15)))
}

/// Fauna richness per medium on the eco path (s10 4.2); the default path uses the biome table.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Eco {
    pub rich_land: f64,
    pub rich_water: f64,
}

impl Eco {
    /// Planet-relative densities times the local share: `land_rel * NPP(local)/NPP(planet) * vegetated`.
    /// `light` is the use plants make of the light of the star against that of the Sun
    /// (`we_planet::surface::star_light_factor`): the Miami model was measured under the Sun.
    pub fn of(
        planet_p_mm: f64,
        planet_t_c: f64,
        local_p_mm: f64,
        local_t_c: f64,
        vegetated_share: f64,
        light: f64,
    ) -> Eco {
        let np = npp_miami(planet_p_mm, planet_t_c);
        let land_rel = light * np / NPP_EARTH;
        let local = if np > 0.0 {
            npp_miami(local_p_mm, local_t_c) / np
        } else {
            0.0
        };
        let (wp, wl) = (water_rel(planet_t_c), water_rel(local_t_c));
        Eco {
            rich_land: land_rel * local * vegetated_share.clamp(0.0, 1.0),
            rich_water: wp * (wl / wp),
        }
    }
}

/// Mean mass of a grown animal of each kind, kg, by the one law of mass (`we_body::animals::fauna`) in a country of this
/// yearly mean temperature. A hunter without known prey has no mass there and is left out.
pub fn animal_kg(seed: WorldSeed, gravity_ms2: f64, t_mean_c: f64) -> BTreeMap<String, f64> {
    let g = gravity_ms2 / we_core::units::G0;
    we_body::animals::fauna(seed, &we_body::animals::ecology(), g, t_mean_c)
        .into_iter()
        .map(|(name, s)| (name, s.kg))
        .collect()
}

/// \[NEW\] The life of the open country around a site.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WildSite {
    /// None = no life is known there.
    pub eco: Option<Eco>,
    /// The commonest biome of the land; None without land.
    pub biome: Option<PatchBiome>,
    /// Mean mass of a grown animal by name (`animal_kg`); empty where no life is known.
    pub kg: BTreeMap<String, f64>,
}

/// The ground of a patch. Built by the planet layer (`planet.refine`) or flat for tests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchGround {
    /// Row-major (y, x), GRID x GRID.
    pub tiles: Vec<Tile>,
    pub biome: Vec<PatchBiome>,
    pub t_c: f64,
    /// The clock of the site; None = a ground without a day of its own.
    pub clock: Option<DayClock>,
    pub real: bool,
}

/// Patch biome of a planet biome (same code order, s03 records).
pub fn biome_of(b: we_planet::records::Biome) -> PatchBiome {
    use we_planet::records::Biome as B;
    match b {
        B::Ocean => PatchBiome::Ocean,
        B::SeaIce => PatchBiome::SeaIce,
        B::Lake => PatchBiome::Lake,
        B::IceSheet => PatchBiome::IceSheet,
        B::Tundra => PatchBiome::Tundra,
        B::Taiga => PatchBiome::Taiga,
        B::TemperateForest => PatchBiome::TemperateForest,
        B::TemperateRainforest => PatchBiome::TemperateRainforest,
        B::Grassland => PatchBiome::Grassland,
        B::Shrubland => PatchBiome::Shrubland,
        B::Desert => PatchBiome::Desert,
        B::Savanna => PatchBiome::Savanna,
        B::TropicalSeasonalForest => PatchBiome::TropicalSeasonalForest,
        B::TropicalRainforest => PatchBiome::TropicalRainforest,
        B::Alpine => PatchBiome::Alpine,
        B::Wetland => PatchBiome::Wetland,
        B::Barren => PatchBiome::Barren,
    }
}

/// Tile of one refined planet sample (s10 2.7): sea outside land, lake inside a lake, river inside the
/// bankfull channel, else open country (streets and houses are laid by the settlement layer).
pub fn tile_of(s: &we_planet::refine::Sample) -> Tile {
    if !s.land {
        Tile::Sea
    } else if s.depth_m.is_some() {
        Tile::Lake
    } else if s.river {
        Tile::River
    } else {
        Tile::Open
    }
}

/// Vegetated share rule of `Eco` (s10 4.2): every biome but ice sheet, sea ice and barren
/// (`PatchBiome::vegetated`).
pub fn vegetated(b: PatchBiome) -> bool {
    b.vegetated()
}

/// Land-area means of the whole planet (mean annual precipitation mm, mean temperature C) for `Eco`.
pub fn planet_land_means(planet: &we_planet::Planet) -> Option<(f64, f64)> {
    let (mut a, mut p, mut t) = (0.0, 0.0, 0.0);
    for i in 0..planet.n_cells() {
        let Ok(c) = planet.cell(i as u32) else {
            continue;
        };
        if c.land && c.area_km2 > 0.0 && c.precip_mm.is_finite() && c.t_mean_c.is_finite() {
            a += c.area_km2;
            p += c.area_km2 * c.precip_mm;
            t += c.area_km2 * c.t_mean_c;
        }
    }
    (a > 0.0).then(|| (p / a, t / a))
}

impl PatchGround {
    /// The ground of a refined planet patch (s10 4.2: `planet.refine(lat, lon, street, 41)`). Rows run
    /// south to north (y = 0 is the southern edge), columns west to east. `t_c` is the mean of the
    /// samples; the clock is the site's. Wrong size = error.
    pub fn from_refined(
        r: &we_planet::refine::RefinedPatch,
        clock: Option<DayClock>,
    ) -> SimResult<PatchGround> {
        if r.samples.len() != GRID || r.samples.iter().any(|row| row.len() != GRID) {
            return Err(bad("ground", "the refined patch must be 41 x 41"));
        }
        let mut tiles = Vec::with_capacity(GRID * GRID);
        let mut biome = Vec::with_capacity(GRID * GRID);
        let mut t = 0.0;
        for row in &r.samples {
            for s in row {
                tiles.push(tile_of(&s.s));
                biome.push(biome_of(s.s.biome));
                t += s.s.t_mean_c;
            }
        }
        let g = PatchGround {
            tiles,
            biome,
            t_c: t / (GRID * GRID) as f64,
            clock,
            real: true,
        };
        g.check()?;
        Ok(g)
    }

    /// Refines the planet at a point (street level, 41 samples) and converts it (s10 4.2).
    pub fn of_planet(
        planet: &we_planet::Planet,
        lat: f64,
        lon: f64,
        clock: Option<DayClock>,
    ) -> SimResult<PatchGround> {
        let r = planet
            .refine(
                lat,
                lon,
                we_planet::records::RefineLevel::Street,
                GRID as u32,
            )
            .map_err(|e| bad("ground.refine", e.to_string()))?;
        PatchGround::from_refined(&r, clock)
    }

    /// Ecology inputs of this ground (s10 4.3): planet land means against the local precipitation
    /// and temperature of the refined samples, with the vegetated share of the tiles, under a star of the
    /// light factor `light` (`Eco::of`).
    pub fn eco_of(
        r: &we_planet::refine::RefinedPatch,
        planet_p_mm: f64,
        planet_t_c: f64,
        light: f64,
    ) -> Eco {
        let all: Vec<&we_planet::refine::Sample> =
            r.samples.iter().flatten().map(|s| &s.s).collect();
        let n = all.len().max(1) as f64;
        let p = all.iter().map(|s| s.precip_mm).sum::<f64>() / n;
        let t = all.iter().map(|s| s.t_mean_c).sum::<f64>() / n;
        let veg = all.iter().filter(|s| vegetated(biome_of(s.biome))).count() as f64 / n;
        Eco::of(planet_p_mm, planet_t_c, p, t, veg, light)
    }

    /// A uniform ground (not from the planet: `real = false`).
    pub fn flat(tile: Tile, biome: PatchBiome, t_c: f64) -> PatchGround {
        PatchGround {
            tiles: vec![tile; GRID * GRID],
            biome: vec![biome; GRID * GRID],
            t_c,
            clock: None,
            real: false,
        }
    }
}

/// What a creature eats.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DietItem {
    Species(String),
    Sapient,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchCreature {
    pub id: u32,
    pub species: String,
    pub mind: bool,
    pub medium: Medium,
    pub age_y: f64,
    /// Scene minute of natural death (None for the focus body).
    pub dies_at: Option<i64>,
    pub speed_m_min: f64,
    pub x: f64,
    pub y: f64,
    pub heading_rad: f64,
    pub alive: bool,
    /// Mass of the body; 0 = not known (only of people).
    pub kg: f64,
    /// Energy of the food in the stomach. A hunter hunts when there is none left.
    pub gut_kcal: f64,
    pub eats: Vec<DietItem>,
    /// A world person (named contact).
    pub known_as: Option<PersonId>,
    pub is_focus: bool,
    pub size_m: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub species: String,
    pub mind: bool,
    pub medium: Medium,
    pub count: u32,
    pub span_y: f64,
    pub speed_m_min: f64,
    /// Mass of one of them; 0 = not known (only of people).
    pub kg: f64,
    pub eats: Vec<DietItem>,
}

/// A sapient species present around the patch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RosterRow {
    pub species: SpeciesId,
    pub count: u64,
    pub medium: Medium,
    pub lifespan_y: Option<f64>,
    /// Locomotion port answer, m/s.
    pub speed_ms: Option<f64>,
    /// Mean mass of a body; None = not known.
    pub kg: Option<f64>,
}

/// The body the patch is centred on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusBody {
    pub person: Option<PersonId>,
    pub species: SpeciesId,
    pub age_years: f64,
    /// Growth phase; 0 = infant.
    pub phase: u8,
    pub medium: Medium,
    pub speech: bool,
    pub fire: bool,
    pub speed_ms: Option<f64>,
    /// Mass of his body; None = not known.
    pub kg: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContactRef {
    pub person: PersonId,
    pub species: SpeciesId,
    pub age_years: f64,
    pub span_years: f64,
    pub medium: Medium,
    /// Mass of his body; None = that of the roster row of his species.
    pub kg: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchRequest {
    pub seed: WorldSeed,
    /// Absolute world minute at open.
    pub minute: i64,
    pub place_key: String,
    /// Gravity of the world (`WorldOracles::gravity_ms2`): the mass of the animals hangs on it.
    pub gravity_ms2: f64,
    pub people_here: u64,
    /// Lit streets at night (Industrial / Modern tech).
    pub lit_streets: bool,
    pub body: FocusBody,
    pub roster: Vec<RosterRow>,
    pub contacts: Vec<ContactRef>,
    pub spot: Option<(f64, f64)>,
    pub eco: Option<Eco>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FatalCause {
    Predator,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fatal {
    pub cause: FatalCause,
    pub minute: i64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchAction {
    Walk,
    Swim,
    Speak,
    Carry,
    UseTool,
    MakeFire,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateReason {
    NoBody,
    TooYoung,
    NotLandBody,
    NoFooting,
    NoWater,
    NoSpeech,
    TooSmall,
    InWater,
    CannotHandleFire,
}

/// A memory row produced by a step (s10 4.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub key: String,
    pub value: String,
    /// World minute.
    pub minute: i64,
    pub importance: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    Seen,
    Heard,
    Felt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Label {
    Named(PersonId),
    Unclear,
    Species(String),
    UnfamiliarMind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sighting {
    /// Per-observer opaque reference.
    pub r#ref: u32,
    pub via: Via,
    /// 0.1 m.
    pub dist_dm: u32,
    pub label: Label,
    pub bearing_deg: u16,
}

/// What leaves the patch for the observer: no coordinates, lifespans or seed (s10 4.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerceptionSlice {
    pub species: String,
    pub age_years: u32,
    pub ground: Tile,
    pub biome: PatchBiome,
    pub medium: Medium,
    pub settlement: SettlementKind,
    /// 0 none, 1 sparse, 2 busy, 3 crowd.
    pub crowd: u8,
    /// 0..=7 by thresholds -15, 0, 10, 18, 27, 35 C (plus the two ends).
    pub warmth: u8,
    pub phase: Option<DayPhase>,
    pub lux: Option<f64>,
    pub sees: Vec<Sighting>,
    pub more: u32,
}

/// Sky answers for the patch (world minute -> value). Unknown stays unknown.
pub trait PatchSky {
    fn sun_elev_deg(&self, world_minute: i64) -> Option<f64>;
    /// Elevation of the sun at its rise and set on this planet, degrees (`sky::horizon_deg`).
    fn horizon_deg(&self) -> Option<f64>;
    fn lux(&self, world_minute: i64) -> Option<f64>;
}

/// No sky port: the day-fraction fallback of s10 4.7 applies when the ground knows its day length.
#[derive(Copy, Clone, Debug, Default)]
pub struct NoSky;

/// An animal or a person that died in the patch in the last step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchDead {
    /// Creature id of who killed it; None = it died of age.
    pub hunter: Option<u32>,
    pub victim: u32,
    pub species: String,
    pub person: Option<PersonId>,
    /// Mass at death, before the hunter ate; 0 = not known (only of people).
    pub kg: f64,
    /// Of it, swallowed by the hunter.
    pub eaten_kg: f64,
    /// Scene minute.
    pub minute: i64,
}

/// A running patch (s10 2.7 `SceneRun`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchRun {
    pub format: u8,
    pub key: String,
    pub seed: WorldSeed,
    pub ground: PatchGround,
    /// World minute at open.
    pub origin: i64,
    /// Minutes since open.
    pub minute: i64,
    pub next_id: u32,
    /// SplitMix64 state.
    pub rng: u64,
    pub creatures: Vec<PatchCreature>,
    pub noted: BTreeMap<String, String>,
    pub fatal: Option<Fatal>,
    pub target: Option<(f64, f64)>,
    pub way: Vec<(f64, f64)>,
    pub groups: Vec<Group>,
    pub people_here: u64,
    pub lit_streets: bool,
    pub body: FocusBody,
    /// Who died in the last step, in the order of the deaths.
    pub dead: Vec<PatchDead>,
}

#[cfg(test)]
mod tests;

mod opening;
pub use opening::*;

mod focus_and_fauna;
