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

pub const CELL_M: f64 = 10.0;
pub const GRID: usize = 41;
pub const SIZE_M: f64 = 410.0;
pub const AREA_KM2: f64 = 0.1681;
pub const MAX_PEOPLE: u64 = 120;
pub const MAX_FAUNA: u32 = 60;
pub const MAX_STEP: u32 = 1440;
/// Kill chance per hunter, matching prey and minute in one tile (s10 4.4) \[unverified\].
pub const ATTACK: f64 = 0.004;
/// Predator digestion, minutes \[unverified\].
pub const DIGEST: i64 = 240;
/// Hourly inflow share of the missing group members \[unverified\].
pub const INFLOW: f64 = 0.12;
pub const MIN_PER_YEAR: f64 = 525_600.0;
pub const PATCH_FORMAT: u8 = 1;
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
            PatchBiome::Ocean | PatchBiome::Lake | PatchBiome::Grassland | PatchBiome::Savanna => 1.0,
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
    pub const fn vegetated(self) -> bool {
        !matches!(self, PatchBiome::IceSheet | PatchBiome::SeaIce | PatchBiome::Barren)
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
    pub fn of(planet_p_mm: f64, planet_t_c: f64, local_p_mm: f64, local_t_c: f64, vegetated_share: f64) -> Eco {
        let np = npp_miami(planet_p_mm, planet_t_c);
        let land_rel = np / NPP_EARTH;
        let local = if np > 0.0 { npp_miami(local_p_mm, local_t_c) / np } else { 0.0 };
        let (wp, wl) = (water_rel(planet_t_c), water_rel(local_t_c));
        Eco { rich_land: land_rel * local * vegetated_share.clamp(0.0, 1.0), rich_water: wp * (wl / wp) }
    }
}

/// The ground of a patch. Built by the planet layer (`planet.refine`) or flat for tests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchGround {
    /// Row-major (y, x), GRID x GRID.
    pub tiles: Vec<Tile>,
    pub biome: Vec<PatchBiome>,
    pub t_c: f64,
    pub day_h: Option<f64>,
    pub lon_deg: f64,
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
        let Ok(c) = planet.cell(i as u32) else { continue };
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
    /// samples, `lon_deg` the patch centre; `day_h` comes from the sky layer. Wrong size = error.
    pub fn from_refined(r: &we_planet::refine::RefinedPatch, day_h: Option<f64>) -> SimResult<PatchGround> {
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
        let g = PatchGround { tiles, biome, t_c: t / (GRID * GRID) as f64, day_h, lon_deg: r.lon, real: true };
        g.check()?;
        Ok(g)
    }

    /// Refines the planet at a point (street level, 41 samples) and converts it (s10 4.2).
    pub fn of_planet(planet: &we_planet::Planet, lat: f64, lon: f64, day_h: Option<f64>) -> SimResult<PatchGround> {
        let r = planet.refine(lat, lon, we_planet::records::RefineLevel::Street, GRID as u32).map_err(|e| bad("ground.refine", e.to_string()))?;
        PatchGround::from_refined(&r, day_h)
    }

    /// Ecology inputs of this ground (s10 4.3): planet land means against the local precipitation
    /// and temperature of the refined samples, with the vegetated share of the tiles.
    pub fn eco_of(r: &we_planet::refine::RefinedPatch, planet_p_mm: f64, planet_t_c: f64) -> Eco {
        let all: Vec<&we_planet::refine::Sample> = r.samples.iter().flatten().map(|s| &s.s).collect();
        let n = all.len().max(1) as f64;
        let p = all.iter().map(|s| s.precip_mm).sum::<f64>() / n;
        let t = all.iter().map(|s| s.t_mean_c).sum::<f64>() / n;
        let veg = all.iter().filter(|s| vegetated(biome_of(s.biome))).count() as f64 / n;
        Eco::of(planet_p_mm, planet_t_c, p, t, veg)
    }

    /// A uniform ground (not from the planet: `real = false`).
    pub fn flat(tile: Tile, biome: PatchBiome, t_c: f64) -> PatchGround {
        PatchGround { tiles: vec![tile; GRID * GRID], biome: vec![biome; GRID * GRID], t_c, day_h: None, lon_deg: 0.0, real: false }
    }
    pub fn check(&self) -> SimResult<()> {
        if self.tiles.len() != GRID * GRID || self.biome.len() != GRID * GRID {
            return Err(bad("ground", "41 x 41 tiles and biomes"));
        }
        if !self.t_c.is_finite() {
            return Err(bad("ground.t_c", "finite"));
        }
        Ok(())
    }
    pub fn tile(&self, tx: usize, ty: usize) -> Tile {
        self.tiles[ty * GRID + tx]
    }
    pub fn set(&mut self, tx: usize, ty: usize, t: Tile) {
        if tx < GRID && ty < GRID {
            self.tiles[ty * GRID + tx] = t;
        }
    }
    fn tile_at(&self, x: f64, y: f64) -> Option<Tile> {
        cell_of(x, y).map(|(tx, ty)| self.tile(tx, ty))
    }
    pub fn passable(&self, m: Medium, x: f64, y: f64) -> bool {
        self.tile_at(x, y).is_some_and(|t| m.passable(t))
    }
    fn cells(&self, m: Medium) -> Vec<usize> {
        (0..GRID * GRID).filter(|i| m.passable(self.tiles[*i])).collect()
    }
}

fn cell_of(x: f64, y: f64) -> Option<(usize, usize)> {
    if !((0.0..SIZE_M).contains(&x) && (0.0..SIZE_M).contains(&y)) {
        return None;
    }
    Some((((x / CELL_M) as usize).min(GRID - 1), ((y / CELL_M) as usize).min(GRID - 1)))
}

fn centre(i: usize) -> (f64, f64) {
    ((i % GRID) as f64 * CELL_M + CELL_M / 2.0, (i / GRID) as f64 * CELL_M + CELL_M / 2.0)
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
    pub full_until: i64,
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContactRef {
    pub person: PersonId,
    pub species: SpeciesId,
    pub age_years: f64,
    pub span_years: f64,
    pub medium: Medium,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchRequest {
    pub seed: WorldSeed,
    /// Absolute world minute at open.
    pub minute: i64,
    pub place_key: String,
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
    fn lux(&self, world_minute: i64) -> Option<f64>;
}

/// No sky port: the day-fraction fallback of s10 4.7 applies when the ground knows its day length.
#[derive(Copy, Clone, Debug, Default)]
pub struct NoSky;

impl PatchSky for NoSky {
    fn sun_elev_deg(&self, _m: i64) -> Option<f64> {
        None
    }
    fn lux(&self, _m: i64) -> Option<f64> {
        None
    }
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
    /// Kills of the last step: (hunter id, victim id, scene minute).
    pub kills: Vec<(u32, u32, i64)>,
}

/// Largest-remainder split of `total` over weights (ties of the fraction by the given order of
/// `weights`; callers pass them sorted by species id). s10 4.2.
pub fn split_largest_remainder(total: u64, weights: &[(String, u64)]) -> Vec<u64> {
    let sum: u128 = weights.iter().map(|w| u128::from(w.1)).sum();
    if sum == 0 {
        return vec![0; weights.len()];
    }
    let mut out: Vec<u64> = Vec::with_capacity(weights.len());
    let mut rem: Vec<(u128, &str, usize)> = Vec::new();
    for (i, (k, w)) in weights.iter().enumerate() {
        let num = u128::from(total) * u128::from(*w);
        out.push((num / sum) as u64);
        rem.push((num % sum, k.as_str(), i));
    }
    let mut left = total - out.iter().sum::<u64>();
    rem.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(&b.2)));
    for (_, _, i) in rem {
        if left == 0 {
            break;
        }
        out[i] += 1;
        left -= 1;
    }
    out
}

struct FaunaRow {
    name: &'static str,
    per_km2: f64,
    span_y: f64,
    speed: f64,
    medium: Medium,
    eats: &'static [&'static str],
}

/// Base fauna table (s10 4.2): densities Damuth 1981 (Earth mammals); speeds are design defaults \[unverified\].
const FAUNA: [FaunaRow; 6] = [
    FaunaRow { name: "rodent", per_km2: 300.0, span_y: 2.0, speed: 25.0, medium: Medium::Land, eats: &[] },
    FaunaRow { name: "bird", per_km2: 150.0, span_y: 4.0, speed: 120.0, medium: Medium::Land, eats: &[] },
    FaunaRow { name: "ungulate", per_km2: 6.0, span_y: 15.0, speed: 90.0, medium: Medium::Land, eats: &[] },
    FaunaRow { name: "predator", per_km2: 0.6, span_y: 12.0, speed: 110.0, medium: Medium::Land, eats: &["rodent", "ungulate", "sapient"] },
    FaunaRow { name: "fish", per_km2: 400.0, span_y: 5.0, speed: 40.0, medium: Medium::Water, eats: &[] },
    FaunaRow { name: "predatory_fish", per_km2: 3.0, span_y: 20.0, speed: 100.0, medium: Medium::Water, eats: &["fish", "sapient"] },
];

fn diet(eats: &[&str]) -> Vec<DietItem> {
    eats.iter().map(|e| if *e == "sapient" { DietItem::Sapient } else { DietItem::Species((*e).to_string()) }).collect()
}

/// Groups of a patch: minds split by largest remainder, fauna by density (s10 4.2).
pub fn population(req: &PatchRequest, ground: &PatchGround) -> Vec<Group> {
    let mut groups = Vec::new();
    let cells = |m: Medium| ground.cells(m).len();
    let rows: Vec<&RosterRow> = req.roster.iter().filter(|r| cells(r.medium) > 0).collect();
    let mut keyed: Vec<(String, u64, &RosterRow)> = rows.iter().map(|r| (format!("sp{}", r.species.0), r.count, *r)).collect();
    // Ties of the fractional part by species id, numerically (s10 4.2).
    keyed.sort_by_key(|k| k.2.species.0);
    let weights: Vec<(String, u64)> = keyed.iter().map(|k| (k.0.clone(), k.1)).collect();
    let split = split_largest_remainder(req.people_here.min(MAX_PEOPLE), &weights);
    for ((name, _, r), n) in keyed.iter().zip(split) {
        if n > 0 {
            groups.push(Group { species: name.clone(), mind: true, medium: r.medium, count: n as u32, span_y: r.lifespan_y.unwrap_or(75.0), speed_m_min: r.speed_ms.map(|s| s * 60.0).unwrap_or(r.medium.speed()), eats: Vec::new() });
        }
    }
    // "Nothing is known about life here" without any roster people: no animals.
    if !req.roster.iter().any(|r| r.count > 0) {
        return groups;
    }
    let kind = SettlementKind::of(req.people_here);
    let tame = kind.tameness();
    let mean_rich = ground.biome.iter().map(|b| b.richness()).sum::<f64>() / (GRID * GRID) as f64;
    let s = stream(req.seed, D_PATCH).sub("fauna").sub(req.place_key.as_str());
    let mut total = 0u32;
    for row in &FAUNA {
        let n_cells = cells(row.medium);
        if n_cells == 0 || (!row.eats.is_empty() && matches!(kind, SettlementKind::Town | SettlementKind::BigCity)) {
            continue;
        }
        let rich = match (req.eco, row.medium) {
            (Some(e), Medium::Water) => e.rich_water,
            (Some(e), _) => e.rich_land,
            (None, _) => mean_rich,
        };
        let e = row.per_km2 * AREA_KM2 * rich * tame * n_cells as f64 / (GRID * GRID) as f64;
        if !(e > 0.0) {
            continue;
        }
        let mut count = e.floor().min(f64::from(MAX_FAUNA)) as u32 + u32::from(s.unit(row.name) < e - e.floor());
        count = count.min(MAX_FAUNA - total);
        total += count;
        if count > 0 {
            groups.push(Group { species: row.name.to_string(), mind: false, medium: row.medium, count, span_y: row.span_y, speed_m_min: row.speed, eats: diet(row.eats) });
        }
    }
    groups
}

/// Largest 4-connected passable region for a medium.
fn largest_region(g: &PatchGround, m: Medium) -> Vec<usize> {
    let mut seen = vec![false; GRID * GRID];
    let mut best: Vec<usize> = Vec::new();
    for start in 0..GRID * GRID {
        if seen[start] || !m.passable(g.tiles[start]) {
            continue;
        }
        let mut region = Vec::new();
        let mut q = VecDeque::from([start]);
        seen[start] = true;
        while let Some(i) = q.pop_front() {
            region.push(i);
            for n in neighbours(i) {
                if !seen[n] && m.passable(g.tiles[n]) {
                    seen[n] = true;
                    q.push_back(n);
                }
            }
        }
        if region.len() > best.len() {
            best = region;
        }
    }
    best.sort_unstable();
    best
}

fn neighbours(i: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % GRID, i / GRID);
    let mut v = [usize::MAX; 4];
    if x > 0 {
        v[0] = i - 1;
    }
    if x + 1 < GRID {
        v[1] = i + 1;
    }
    if y > 0 {
        v[2] = i - GRID;
    }
    if y + 1 < GRID {
        v[3] = i + GRID;
    }
    v.into_iter().filter(|n| *n != usize::MAX)
}

fn grid_d2(a: usize, b: usize) -> usize {
    let (dx, dy) = ((a % GRID).abs_diff(b % GRID), (a / GRID).abs_diff(b / GRID));
    dx * dx + dy * dy
}

impl PatchRun {
    /// Opens a patch (s10 6.2 `open`). With `saved`, resumes it exactly; a snapshot of another format or place is an error.
    pub fn open(req: &PatchRequest, ground: PatchGround, saved: Option<PatchRun>) -> SimResult<PatchRun> {
        if let Some(s) = saved {
            if s.format != PATCH_FORMAT || s.key != req.place_key {
                return Err(SimError::Snapshot("patch snapshot of another format or place".to_string()));
            }
            s.ground.check()?;
            return Ok(s);
        }
        ground.check()?;
        if !req.body.age_years.is_finite() || req.body.age_years < 0.0 {
            return Err(bad("body.age_years", "finite and non-negative"));
        }
        let s = stream(req.seed, D_PATCH).sub("scene").sub(req.place_key.as_str()).sub(req.minute);
        // One raw 64-bit draw (we-core `Stream::u64`; requests/we-sim.md 16).
        let rng0 = s.u64("rng");
        let groups = population(req, &ground);
        let mut run = PatchRun { format: PATCH_FORMAT, key: req.place_key.clone(), seed: req.seed, ground, origin: req.minute, minute: 0, next_id: 1, rng: rng0, creatures: Vec::new(), noted: BTreeMap::new(), fatal: None, target: None, way: Vec::new(), groups: groups.clone(), people_here: req.people_here, lit_streets: req.lit_streets, body: req.body.clone(), kills: Vec::new() };
        for g in &groups {
            for _ in 0..g.count {
                run.spawn(g);
            }
        }
        for c in &req.contacts {
            let medium = [c.medium, Medium::Land, Medium::Water].into_iter().find(|m| !run.ground.cells(*m).is_empty()).unwrap_or(c.medium);
            let cells = run.ground.cells(medium);
            let (x, y) = if cells.is_empty() { (SIZE_M / 2.0, SIZE_M / 2.0) } else { run.random_spot(&cells) };
            let dies = (((c.span_years - c.age_years) * MIN_PER_YEAR).ceil() as i64).max(1);
            let id = run.take_id();
            let heading = run.r() * TAU;
            run.creatures.push(PatchCreature { id, species: format!("sp{}", c.species.0), mind: true, medium, age_y: c.age_years, dies_at: Some(dies), speed_m_min: medium.speed(), x, y, heading_rad: heading, alive: true, full_until: 0, eats: Vec::new(), known_as: Some(c.person), is_focus: false, size_m: None });
        }
        // Focus body.
        let m = req.body.medium;
        let region = largest_region(&run.ground, m);
        let spot_cell = req.spot.and_then(|(x, y)| cell_of(x, y)).map(|(tx, ty)| ty * GRID + tx);
        let (x, y) = match (req.spot, spot_cell) {
            (Some(p), Some(i)) if region.binary_search(&i).is_ok() => p,
            _ => {
                let want = spot_cell.unwrap_or((GRID / 2) * GRID + GRID / 2);
                region.iter().min_by_key(|i| (grid_d2(**i, want), **i)).map(|i| centre(*i)).unwrap_or((SIZE_M / 2.0, SIZE_M / 2.0))
            }
        };
        let speed = req.body.speed_ms.map(|s| s * 60.0).unwrap_or(m.speed() * if req.body.phase == 0 { 0.5 } else { 1.0 });
        let id = run.take_id();
        run.creatures.push(PatchCreature { id, species: format!("sp{}", req.body.species.0), mind: true, medium: m, age_y: req.body.age_years, dies_at: None, speed_m_min: speed, x, y, heading_rad: 0.0, alive: true, full_until: 0, eats: Vec::new(), known_as: req.body.person, is_focus: true, size_m: None });
        Ok(run)
    }

    /// SplitMix64 on the stored state (s10 4.3), a unit in [0, 1).
    fn r(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 11) as f64 / 9_007_199_254_740_992.0
    }

    fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn random_spot(&mut self, cells: &[usize]) -> (f64, f64) {
        let i = cells[((self.r() * cells.len() as f64) as usize).min(cells.len() - 1)];
        let (ox, oy) = (self.r(), self.r());
        ((i % GRID) as f64 * CELL_M + ox * CELL_M, (i / GRID) as f64 * CELL_M + oy * CELL_M)
    }

    fn spawn(&mut self, g: &Group) {
        let cells = self.ground.cells(g.medium);
        if cells.is_empty() {
            return;
        }
        let span = g.span_y * (0.7 + 0.6 * self.r());
        let age = self.r() * span * 0.8;
        let (x, y) = self.random_spot(&cells);
        let dies = self.minute + (((span - age) * MIN_PER_YEAR).floor() as i64).max(1);
        let heading = self.r() * TAU;
        let id = self.take_id();
        self.creatures.push(PatchCreature { id, species: g.species.clone(), mind: g.mind, medium: g.medium, age_y: age, dies_at: Some(dies), speed_m_min: g.speed_m_min, x, y, heading_rad: heading, alive: true, full_until: 0, eats: g.eats.clone(), known_as: None, is_focus: false, size_m: None });
    }

    fn focus_index(&self) -> Option<usize> {
        self.creatures.iter().position(|c| c.is_focus)
    }

    /// Moves creature `i` by `d` metres along its heading in sub-steps of at most one cell, sliding along walls (s10 4.4).
    fn advance(&mut self, i: usize, d: f64) -> bool {
        let c = &self.creatures[i];
        let parts = ((d / CELL_M).ceil() as usize).max(1);
        let (mut dx, mut dy) = (math::cos(c.heading_rad) * d / parts as f64, math::sin(c.heading_rad) * d / parts as f64);
        let (mut x, mut y, m) = (c.x, c.y, c.medium);
        let (x0, y0) = (x, y);
        for _ in 0..parts {
            if self.ground.passable(m, x + dx, y + dy) {
                x += dx;
                y += dy;
            } else if dx != 0.0 && self.ground.passable(m, x + dx, y) {
                x += dx;
                dy = 0.0;
            } else if dy != 0.0 && self.ground.passable(m, x, y + dy) {
                y += dy;
                dx = 0.0;
            } else {
                break;
            }
        }
        let c = &mut self.creatures[i];
        c.x = x;
        c.y = y;
        x != x0 || y != y0
    }

    /// One minute of focus walking toward the target (s10 4.5).
    fn walk(&mut self, i: usize) {
        if self.target.is_none() {
            return;
        }
        let mut budget = self.creatures[i].speed_m_min;
        for _ in 0..4 * GRID {
            let Some(target) = self.target else { break };
            let goal = self.way.first().copied().unwrap_or(target);
            let (x, y) = (self.creatures[i].x, self.creatures[i].y);
            let left = math::hypot(goal.0 - x, goal.1 - y);
            if left <= 0.5 {
                if self.way.is_empty() {
                    self.target = None;
                } else {
                    self.way.remove(0);
                }
                continue;
            }
            if budget <= 1e-9 {
                break;
            }
            let want = left.min(budget);
            self.creatures[i].heading_rad = math::atan2(goal.1 - y, goal.0 - x);
            // Straight sub-steps without sliding: a blocked focus plans a detour instead.
            let parts = ((want / CELL_M).ceil() as usize).max(1);
            let (dx, dy) = ((goal.0 - x) / left * want / parts as f64, (goal.1 - y) / left * want / parts as f64);
            let (mut nx, mut ny, m) = (x, y, self.creatures[i].medium);
            let mut done = 0usize;
            for _ in 0..parts {
                if !self.ground.passable(m, nx + dx, ny + dy) {
                    break;
                }
                nx += dx;
                ny += dy;
                done += 1;
            }
            self.creatures[i].x = nx;
            self.creatures[i].y = ny;
            budget -= want * done as f64 / parts as f64;
            if done == parts {
                continue;
            }
            if !self.way.is_empty() {
                self.target = None;
                self.way.clear();
                break;
            }
            let path = self.detour(i, target);
            match path.last().copied() {
                None => {
                    self.target = None;
                    break;
                }
                Some(last) => {
                    self.target = Some(last);
                    self.way = path;
                }
            }
        }
    }

    /// BFS over passable cells from the focus tile to the reachable cell nearest the target tile
    /// (on the same patch edge when the target tile lies on an edge); path of cell centres without the start.
    fn detour(&self, i: usize, target: (f64, f64)) -> Vec<(f64, f64)> {
        let c = &self.creatures[i];
        let (Some((sx, sy)), Some((tx, ty))) = (cell_of(c.x, c.y), cell_of(target.0, target.1)) else { return Vec::new() };
        let (start, goal) = (sy * GRID + sx, ty * GRID + tx);
        let mut prev = vec![usize::MAX; GRID * GRID];
        let mut seen = vec![false; GRID * GRID];
        let mut q = VecDeque::from([start]);
        seen[start] = true;
        let mut reach = Vec::new();
        while let Some(n) = q.pop_front() {
            reach.push(n);
            for k in neighbours(n) {
                if !seen[k] && c.medium.passable(self.ground.tiles[k]) {
                    seen[k] = true;
                    prev[k] = n;
                    q.push_back(k);
                }
            }
        }
        let on_edge = |n: usize| -> bool {
            let (x, y) = (n % GRID, n / GRID);
            (tx == 0 && x == 0) || (tx == GRID - 1 && x == GRID - 1) || (ty == 0 && y == 0) || (ty == GRID - 1 && y == GRID - 1)
        };
        let edge_target = tx == 0 || ty == 0 || tx == GRID - 1 || ty == GRID - 1;
        let pick = |only_edge: bool| reach.iter().copied().filter(|n| *n != start && (!only_edge || on_edge(*n))).min_by_key(|n| (grid_d2(*n, goal), *n));
        let Some(end) = (if edge_target { pick(true).or_else(|| pick(false)) } else { pick(false) }) else { return Vec::new() };
        // No progress possible: the nearest reachable cell is not nearer than where we stand.
        if grid_d2(end, goal) >= grid_d2(start, goal) {
            return Vec::new();
        }
        let mut path = Vec::new();
        let mut n = end;
        while n != start && n != usize::MAX {
            path.push(centre(n));
            n = prev[n];
        }
        path.reverse();
        path
    }

    /// Sets a walking target (s10 4.5 `go`): bearing in degrees (0 = +x, 90 = +y), metres > 0.
    pub fn go(&mut self, bearing_deg: f64, metres: f64) -> SimResult<()> {
        if !bearing_deg.is_finite() || !metres.is_finite() || metres <= 0.0 {
            return Err(bad("go", "finite bearing and positive metres"));
        }
        let Some(i) = self.focus_index() else { return Err(SimError::NotAllowed("no_body")) };
        let (x, y, m) = (self.creatures[i].x, self.creatures[i].y, self.creatures[i].medium);
        let action = if m == Medium::Water || self.ground.tile_at(x, y).is_some_and(|t| matches!(t, Tile::Sea | Tile::Lake)) { PatchAction::Swim } else { PatchAction::Walk };
        if self.can_do(action).is_err() {
            return Err(SimError::NotAllowed("patch.gate"));
        }
        let b = bearing_deg.to_radians();
        let lim = SIZE_M - 0.001;
        let (mut tx, mut ty) = (x + math::cos(b) * metres, y + math::sin(b) * metres);
        // Clip the ray to the patch.
        let mut k: f64 = 1.0;
        for (p, t) in [(x, tx), (y, ty)] {
            if t < 0.0 {
                k = k.min(p / (p - t));
            } else if t > lim {
                k = k.min((lim - p) / (t - p));
            }
        }
        tx = (x + (tx - x) * k).clamp(0.0, lim);
        ty = (y + (ty - y) * k).clamp(0.0, lim);
        self.way.clear();
        self.target = Some((tx, ty));
        Ok(())
    }

    /// The action gate (s10 4.6).
    pub fn can_do(&self, a: PatchAction) -> Result<(), GateReason> {
        let Some(c) = self.focus_index().map(|i| &self.creatures[i]).filter(|c| c.alive) else { return Err(GateReason::NoBody) };
        let tile = self.ground.tile_at(c.x, c.y);
        let in_water = c.medium == Medium::Water || tile.is_some_and(|t| matches!(t, Tile::Sea | Tile::Lake));
        match a {
            PatchAction::Walk => {
                if c.age_y < 1.5 {
                    return Err(GateReason::TooYoung);
                }
                if c.medium == Medium::Water {
                    return Err(GateReason::NotLandBody);
                }
                if !self.ground.passable(c.medium, c.x, c.y) {
                    return Err(GateReason::NoFooting);
                }
            }
            PatchAction::Swim => {
                if c.age_y < 1.5 {
                    return Err(GateReason::TooYoung);
                }
                let Some((tx, ty)) = cell_of(c.x, c.y) else { return Err(GateReason::NoWater) };
                let near = (ty.saturating_sub(1)..=(ty + 1).min(GRID - 1)).any(|yy| (tx.saturating_sub(1)..=(tx + 1).min(GRID - 1)).any(|xx| matches!(self.ground.tile(xx, yy), Tile::Sea | Tile::Lake | Tile::River)));
                if !near {
                    return Err(GateReason::NoWater);
                }
            }
            PatchAction::Speak => {
                if c.age_y < 2.0 {
                    return Err(GateReason::TooYoung);
                }
                if !self.body.speech {
                    return Err(GateReason::NoSpeech);
                }
            }
            PatchAction::Carry => {
                if c.age_y < 4.0 {
                    return Err(GateReason::TooSmall);
                }
            }
            PatchAction::UseTool | PatchAction::MakeFire => {
                if self.body.phase == 0 {
                    return Err(GateReason::TooSmall);
                }
                if a == PatchAction::MakeFire {
                    if in_water {
                        return Err(GateReason::InWater);
                    }
                    if !self.body.fire {
                        return Err(GateReason::CannotHandleFire);
                    }
                }
            }
        }
        Ok(())
    }

    fn hunt(&mut self) {
        let now = self.minute;
        if !self.creatures.iter().any(|c| c.alive && !c.is_focus && !c.eats.is_empty()) {
            return;
        }
        let mut by_tile: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, c) in self.creatures.iter().enumerate() {
            if c.alive {
                if let Some((tx, ty)) = cell_of(c.x, c.y) {
                    by_tile.entry(ty * GRID + tx).or_default().push(i);
                }
            }
        }
        for (_, here) in by_tile {
            if here.len() < 2 {
                continue;
            }
            for &h in &here {
                let hunter = &self.creatures[h];
                if !hunter.alive || hunter.eats.is_empty() || hunter.full_until > now {
                    continue;
                }
                let (eats, medium) = (hunter.eats.clone(), hunter.medium);
                for &v in &here {
                    if v == h {
                        continue;
                    }
                    let prey = &self.creatures[v];
                    if !prey.alive || prey.medium != medium {
                        continue;
                    }
                    let kind = if prey.mind { DietItem::Sapient } else { DietItem::Species(prey.species.clone()) };
                    if !eats.contains(&kind) {
                        continue;
                    }
                    if self.r() < ATTACK {
                        let (hid, vid, focus) = (self.creatures[h].id, self.creatures[v].id, self.creatures[v].is_focus);
                        self.creatures[v].alive = false;
                        self.creatures[h].full_until = now + DIGEST;
                        self.kills.push((hid, vid, now));
                        if focus {
                            self.fatal = Some(Fatal { cause: FatalCause::Predator, minute: now });
                        }
                        break;
                    }
                }
            }
        }
    }

    fn arrivals(&mut self) {
        self.creatures.retain(|c| c.alive || c.is_focus || c.known_as.is_some());
        let groups = self.groups.clone();
        for g in &groups {
            let living = self.creatures.iter().filter(|c| c.alive && !c.is_focus && c.known_as.is_none() && c.species == g.species && c.mind == g.mind).count() as u32;
            let short = g.count.saturating_sub(living);
            if short == 0 {
                continue;
            }
            let rate = f64::from(short) * INFLOW;
            let extra = (rate.floor() as u32 + u32::from(self.r() < rate - rate.floor())).min(short);
            for _ in 0..extra {
                self.spawn(g);
            }
        }
    }

    /// Advances the patch by whole minutes (s10 4.4): at most 1440; a dead body only allows 0.
    pub fn step(&mut self, minutes: u32, sky: &dyn PatchSky) -> SimResult<Vec<Observation>> {
        if minutes > MAX_STEP {
            return Err(bad("minutes", "0..=1440: close and reopen for longer gaps"));
        }
        if minutes > 0 && !self.body_alive() {
            return Err(SimError::NotAllowed("no_body"));
        }
        self.kills.clear();
        let mut out = Vec::new();
        for _ in 0..minutes {
            self.minute += 1;
            let now = self.minute;
            for i in 0..self.creatures.len() {
                if !self.creatures[i].alive {
                    continue;
                }
                self.creatures[i].age_y += 1.0 / MIN_PER_YEAR;
                if self.creatures[i].is_focus {
                    self.walk(i);
                    continue;
                }
                if self.creatures[i].dies_at.is_some_and(|d| d <= now) {
                    self.creatures[i].alive = false;
                    continue;
                }
                if self.r() < 0.5 {
                    continue;
                }
                let turn = (self.r() - 0.5) * 1.2;
                let c = &mut self.creatures[i];
                c.heading_rad = (c.heading_rad + turn).rem_euclid(TAU);
                let d = c.speed_m_min;
                if !self.advance(i, d) {
                    let c = &mut self.creatures[i];
                    c.heading_rad = (c.heading_rad + core::f64::consts::FRAC_PI_2).rem_euclid(TAU);
                }
            }
            self.hunt();
            if now % 60 == 0 && self.fatal.is_none() {
                self.arrivals();
            }
            out.extend(self.observe(sky));
            if self.fatal.is_some() {
                break;
            }
        }
        Ok(out)
    }

    /// Day phase: from the sky port's sun elevation, else the day-fraction fallback (configurable defaults, no source).
    pub fn day_phase(&self, sky: &dyn PatchSky) -> Option<DayPhase> {
        let wm = self.origin + self.minute;
        if let Some(e) = sky.sun_elev_deg(wm) {
            return Some(phase_of(e));
        }
        let day = self.ground.day_h? * 60.0;
        if !(day > 0.0) {
            return None;
        }
        let f = ((wm as f64).rem_euclid(day) / day + self.ground.lon_deg / 360.0).rem_euclid(1.0);
        Some(if !(0.2..0.8).contains(&f) {
            DayPhase::Night
        } else if !(0.3..0.7).contains(&f) {
            DayPhase::Twilight
        } else {
            DayPhase::Day
        })
    }

    /// Light at the focus, lux: underground 0; the sky port's lux; else by phase 10 000 / 3.4 / 0.05;
    /// lit streets at night give at least 10 lx (EN 13201-2 class P).
    pub fn light(&self, sky: &dyn PatchSky) -> Option<f64> {
        if self.body.medium == Medium::Underground {
            return Some(0.0);
        }
        let phase = self.day_phase(sky);
        let base = sky.lux(self.origin + self.minute).or(phase.map(|p| match p {
            DayPhase::Day => 10_000.0,
            DayPhase::Twilight => 3.4,
            DayPhase::Night => 0.05,
        }))?;
        Some(if phase == Some(DayPhase::Night) && self.people_here > 0 && self.lit_streets { base.max(10.0) } else { base })
    }

    fn blocked(&self, a: (f64, f64), b: (f64, f64)) -> bool {
        let d = math::hypot(b.0 - a.0, b.1 - a.1);
        let n = (d / CELL_M).floor() as usize;
        (1..n).any(|i| {
            let f = i as f64 / n as f64;
            self.ground.tile_at(a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f) == Some(Tile::House)
        })
    }

    /// How the focus senses a creature. \[NEW\] interim rule until the we-perception senses core is
    /// wired by the scene layer: sight range from light and size, hearing from a point source with
    /// spherical spreading and 45 dB wall loss against the background, vibration within 25 m.
    fn sense(&self, me: &PatchCreature, c: &PatchCreature, lux: Option<f64>) -> Option<(Via, bool)> {
        let d = math::hypot(c.x - me.x, c.y - me.y);
        let wall = self.blocked((me.x, me.y), (c.x, c.y));
        let size = c.size_m.unwrap_or(if c.mind { 1.7 } else { 0.5 });
        let moving = c.speed_m_min > 0.0;
        let felt = (moving && d <= 25.0) || d < 1.0;
        if me.medium == Medium::Underground {
            return felt.then_some((Via::Felt, false));
        }
        if let (Some(lx), false) = (lux, wall) {
            // Figure at 1 arcminute x 30 in daylight; shrinking with the logarithm of light \[unverified\].
            let k = ((math::log10(lx.max(1e-3)) + 3.0) / 7.0).clamp(0.02, 1.0);
            let figure = size * 115.0 * k;
            if d <= figure {
                return Some((Via::Seen, d <= figure * 0.15));
            }
        }
        if moving {
            let src = if c.medium == Medium::Water { 60.0 } else { 55.0 };
            let level = src - 20.0 * math::log10(d.max(1.0)) - if wall { 45.0 } else { 0.0 };
            let bg = if self.people_here >= 100 { 60.0 } else if self.people_here >= 10 { 45.0 } else { 20.0 };
            if level >= bg {
                return Some((Via::Heard, false));
            }
        }
        felt.then_some((Via::Felt, false))
    }

    fn opaque_ref(&self, id: u32) -> u32 {
        let who = self.body.person.map(|p| p.0).unwrap_or(0);
        (stream(self.seed, D_PATCH).sub("ref").sub(self.key.as_str()).sub(who).unit(u64::from(id)) * 4_294_967_296.0) as u32
    }

    fn warmth(&self) -> u8 {
        [-15.0, 0.0, 10.0, 18.0, 27.0, 35.0].iter().filter(|t| self.ground.t_c >= **t).count() as u8
    }

    /// The perception slice of the focus (pure). None when the body is dead.
    pub fn perceive(&self, sky: &dyn PatchSky) -> Option<PerceptionSlice> {
        let me = self.focus_index().map(|i| &self.creatures[i]).filter(|c| c.alive)?;
        let lux = self.light(sky);
        let (tx, ty) = cell_of(me.x, me.y)?;
        let mut sees: Vec<Sighting> = Vec::new();
        for c in self.creatures.iter().filter(|c| c.alive && !c.is_focus) {
            let Some((via, face)) = self.sense(me, c, lux) else { continue };
            let label = match (via, c.known_as) {
                (Via::Seen, Some(p)) if face => Label::Named(p),
                (Via::Seen, _) if !c.mind || c.species == me.species => Label::Species(c.species.clone()),
                (Via::Seen, _) => Label::UnfamiliarMind,
                _ => Label::Unclear,
            };
            let d = math::hypot(c.x - me.x, c.y - me.y);
            let bearing = math::atan2(c.y - me.y, c.x - me.x).to_degrees().round().rem_euclid(360.0) as u16 % 360;
            sees.push(Sighting { r#ref: self.opaque_ref(c.id), via, dist_dm: (d * 10.0).round() as u32, label, bearing_deg: bearing });
        }
        sees.sort_by_key(|s| (s.dist_dm, s.r#ref));
        let more = sees.len().saturating_sub(MAX_SEEN) as u32;
        sees.truncate(MAX_SEEN);
        let crowd = match self.people_here {
            0 => 0,
            1..=9 => 1,
            10..=99 => 2,
            _ => 3,
        };
        Some(PerceptionSlice { species: me.species.clone(), age_years: me.age_y.floor() as u32, ground: self.ground.tile(tx, ty), biome: self.ground.biome[ty * GRID + tx], medium: me.medium, settlement: SettlementKind::of(self.people_here), crowd, warmth: self.warmth(), phase: self.day_phase(sky), lux, sees, more })
    }

    fn note(&mut self, out: &mut Vec<Observation>, key: String, value: String, importance: f64) {
        if self.noted.get(&key) != Some(&value) {
            self.noted.insert(key.clone(), value.clone());
            out.push(Observation { key, value, minute: self.origin + self.minute, importance });
        }
    }

    /// Memory rows of this minute: only values that differ from the last noted one (s10 4.7).
    fn observe(&mut self, sky: &dyn PatchSky) -> Vec<Observation> {
        let mut out = Vec::new();
        let Some(slice) = self.perceive(sky) else { return out };
        self.note(&mut out, "here.ground".to_string(), format!("{:?}", slice.ground).to_lowercase(), 0.1);
        self.note(&mut out, "here.settled".to_string(), format!("{:?}", slice.settlement).to_lowercase(), 0.1);
        self.note(&mut out, "here.warmth".to_string(), slice.warmth.to_string(), 0.1);
        if let Some(p) = slice.phase {
            self.note(&mut out, "here.light".to_string(), format!("{p:?}").to_lowercase(), 0.1);
        }
        let mut kinds = BTreeSet::new();
        for s in &slice.sees {
            match &s.label {
                Label::Named(p) => self.note(&mut out, format!("contact.{}", p.0), "alive".to_string(), 0.6),
                Label::UnfamiliarMind => {
                    kinds.insert("unfamiliar_mind".to_string());
                }
                Label::Species(k) => {
                    kinds.insert(k.clone());
                }
                Label::Unclear => {}
            }
        }
        for k in kinds {
            self.note(&mut out, format!("seen.kind.{k}"), "seen".to_string(), 0.2);
        }
        // A dead known contact lying within sight.
        let me = self.focus_index().map(|i| (self.creatures[i].x, self.creatures[i].y));
        if let (Some(me), Some(lux)) = (me, slice.lux) {
            let dead: Vec<u64> = self.creatures.iter().filter(|c| !c.alive && !c.is_focus).filter(|c| math::hypot(c.x - me.0, c.y - me.1) <= 30.0 && lux >= 1.0 && !self.blocked(me, (c.x, c.y))).filter_map(|c| c.known_as.map(|p| p.0)).collect();
            for p in dead {
                self.note(&mut out, format!("contact.{p}"), "dead".to_string(), 0.9);
            }
        }
        out
    }

    /// A living sapient creature seen under an opaque ref becomes a known contact (never renamed).
    /// Returns (creature id, species, age in years, years left).
    pub fn befriend(&mut self, r: u32, person: PersonId) -> SimResult<(u32, String, f64, f64)> {
        let now = self.minute;
        let ids: Vec<(usize, u32)> = self.creatures.iter().enumerate().filter(|(_, c)| c.alive && c.mind && !c.is_focus).map(|(i, c)| (i, c.id)).collect();
        let Some((i, _)) = ids.into_iter().find(|(_, id)| self.opaque_ref(*id) == r) else { return Err(SimError::NotAllowed("patch.no_such")) };
        let c = &mut self.creatures[i];
        if c.known_as.is_none() {
            c.known_as = Some(person);
        }
        let left = c.dies_at.map(|d| (d - now).max(0) as f64 / MIN_PER_YEAR).unwrap_or(0.0);
        Ok((c.id, c.species.clone(), c.age_y, left))
    }

    /// Binds a creature to a world person.
    pub fn bind(&mut self, creature: u32, person: PersonId) {
        if let Some(c) = self.creatures.iter_mut().find(|c| c.id == creature) {
            c.known_as = Some(person);
        }
    }

    /// Dead known contacts, for world sync.
    pub fn fallen(&self) -> Vec<PersonId> {
        let mut v: Vec<PersonId> = self.creatures.iter().filter(|c| !c.alive && !c.is_focus).filter_map(|c| c.known_as).collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn body_alive(&self) -> bool {
        self.focus_index().is_some_and(|i| self.creatures[i].alive)
    }
    /// Living creatures, the focus included.
    pub fn alive(&self) -> usize {
        self.creatures.iter().filter(|c| c.alive).count()
    }
    pub fn walking(&self) -> bool {
        self.target.is_some()
    }
    /// Position of the focus body, metres (engine-side only; never part of the slice).
    pub fn focus_xy(&self) -> Option<(f64, f64)> {
        self.focus_index().map(|i| (self.creatures[i].x, self.creatures[i].y))
    }
    /// Plain-data snapshot.
    pub fn dump(&self) -> PatchRun {
        self.clone()
    }
    /// BLAKE2b-128 of the canonical snapshot (s10 4.8).
    pub fn fingerprint(&self) -> SimResult<Hash128> {
        Ok(canon::hash128(&canon::to_canon_bytes(self).map_err(|e| SimError::Snapshot(e.to_string()))?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(age: f64, phase: u8) -> FocusBody {
        FocusBody { person: None, species: SpeciesId(1), age_years: age, phase, medium: Medium::Land, speech: true, fire: true, speed_ms: None }
    }
    fn req(people: u64, b: FocusBody) -> PatchRequest {
        PatchRequest { seed: WorldSeed(7), minute: 1000, place_key: "p1".to_string(), people_here: people, lit_streets: false, body: b, roster: vec![RosterRow { species: SpeciesId(1), count: 1000, medium: Medium::Land, lifespan_y: None, speed_ms: None }], contacts: Vec::new(), spot: Some((100.0, 205.0)), eco: None }
    }
    fn open_land() -> PatchGround {
        PatchGround::flat(Tile::Open, PatchBiome::Grassland, 15.0)
    }

    #[test]
    fn largest_remainder_spec_case() {
        let w = vec![("a".to_string(), 700), ("b".to_string(), 200), ("c".to_string(), 100)];
        let s = split_largest_remainder(57, &w);
        assert_eq!(s.iter().sum::<u64>(), 57);
        assert_eq!(s[0], 40);
    }

    #[test]
    fn go_walks_70_m_a_minute_and_stops_at_150() {
        let mut r = req(0, body(30.0, 3));
        r.roster.clear();
        let mut run = PatchRun::open(&r, open_land(), None).expect("open");
        let (x0, y0) = run.focus_xy().expect("focus");
        run.go(0.0, 150.0).expect("go");
        run.step(1, &NoSky).expect("step");
        let (x1, y1) = run.focus_xy().expect("focus");
        assert!((x1 - x0 - 70.0).abs() < 1e-6 && (y1 - y0).abs() < 1e-9);
        run.step(5, &NoSky).expect("step");
        let (x2, _) = run.focus_xy().expect("focus");
        assert!((x2 - x0 - 150.0).abs() < 0.5 + 1e-9);
        assert!(!run.walking());
    }

    #[test]
    fn gate_adult_and_infant() {
        let run = PatchRun::open(&req(0, body(30.0, 3)), open_land(), None).expect("open");
        for a in [PatchAction::Walk, PatchAction::Speak, PatchAction::Carry, PatchAction::UseTool, PatchAction::MakeFire] {
            assert_eq!(run.can_do(a), Ok(()));
        }
        assert_eq!(run.can_do(PatchAction::Swim), Err(GateReason::NoWater));
        let mut baby = PatchRun::open(&req(0, body(0.5, 0)), open_land(), None).expect("open");
        for a in [PatchAction::Walk, PatchAction::Swim, PatchAction::Speak, PatchAction::Carry, PatchAction::UseTool, PatchAction::MakeFire] {
            assert!(baby.can_do(a).is_err());
        }
        assert!(baby.go(0.0, 10.0).is_err());
    }

    #[test]
    fn same_seed_same_fingerprint_and_resume_is_exact() {
        let r = req(500, body(30.0, 3));
        let mut a = PatchRun::open(&r, open_land(), None).expect("open");
        let mut b = PatchRun::open(&r, open_land(), None).expect("open");
        assert!(a.alive() > 1);
        a.step(300, &NoSky).expect("step");
        b.step(120, &NoSky).expect("step");
        let saved = b.dump();
        let mut b2 = PatchRun::open(&r, open_land(), Some(saved)).expect("resume");
        b2.step(180, &NoSky).expect("step");
        assert_eq!(a.fingerprint().expect("fp"), b2.fingerprint().expect("fp"));
        let mut other = r.clone();
        other.place_key = "p2".to_string();
        assert!(PatchRun::open(&other, open_land(), Some(a.dump())).is_err());
    }

    #[test]
    fn city_walk_never_ends_inside_a_house() {
        let mut g = PatchGround::flat(Tile::Street, PatchBiome::Grassland, 15.0);
        for y in 0..GRID {
            for x in 0..GRID {
                if x % 4 != 0 && y % 4 != 0 {
                    g.set(x, y, Tile::House);
                }
            }
        }
        let mut r = req(200_000, body(30.0, 3));
        r.spot = Some((205.0, 205.0));
        let mut run = PatchRun::open(&r, g, None).expect("open");
        for bearing in [0.0, 37.0, 90.0, 143.0, 200.0, 270.0, 311.0] {
            let _ = run.go(bearing, 300.0);
            for _ in 0..12 {
                if !run.body_alive() {
                    return;
                }
                run.step(1, &NoSky).expect("step");
                let (x, y) = run.focus_xy().expect("focus");
                assert!(run.ground.passable(Medium::Land, x, y), "at {x},{y}");
            }
        }
    }

    #[test]
    fn no_roster_means_no_fauna_and_towns_have_no_big_predators() {
        let mut r = req(0, body(30.0, 3));
        r.roster.clear();
        assert!(population(&r, &open_land()).is_empty());
        let town = population(&req(5000, body(30.0, 3)), &open_land());
        assert!(town.iter().all(|g| g.eats.is_empty()));
        let total: u32 = town.iter().filter(|g| !g.mind).map(|g| g.count).sum();
        assert!(total <= MAX_FAUNA);
        assert_eq!(town.iter().filter(|g| g.mind).map(|g| g.count).sum::<u32>(), 120);
    }

    #[test]
    fn slice_hides_what_is_behind_a_wall_and_step_limit_holds() {
        let mut run = PatchRun::open(&req(50, body(30.0, 3)), open_land(), None).expect("open");
        assert!(run.step(1441, &NoSky).is_err());
        let s = run.perceive(&NoSky).expect("slice");
        assert_eq!(s.warmth, 3);
        assert_eq!(s.phase, None);
        assert!(s.sees.iter().all(|x| x.via != Via::Seen), "no light known: nothing is seen");
        assert!((npp_miami(1000.0, 15.0) - 1457.0).abs() < 5.0);
        assert!((water_rel(15.0) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn advance_steps_an_open_patch_with_the_world_clock_split_free() {
        use crate::state::{SiteState, WorldState};
        use we_core::id::{CellId, SiteId};
        use we_core::time::{Instant, Minute};
        let site = SiteId { cell: CellId(1), nth: 0 };
        let make = || {
            let now = Instant::from_minute(Minute(1000));
            let mut st = WorldState::new(WorldSeed(7), now);
            let mut s = SiteState::new(site, 45.0, 10.0, now);
            let r = req(0, body(30.0, 3));
            s.patch = Some(PatchRun::open(&r, open_land(), None).expect("open"));
            st.add_site(s);
            st
        };
        let or = crate::oracles::WorldOracles::bare();
        let mut one = make();
        crate::daily::advance_minutes(&mut one, &or, &mut crate::action::NoExecutor, 2000).expect("advance");
        let run = one.sites.get(site).and_then(|s| s.patch.as_ref()).expect("patch");
        assert!(run.minute == 2000 || !run.body_alive());
        let mut two = make();
        crate::daily::advance_minutes(&mut two, &or, &mut crate::action::NoExecutor, 333).expect("advance");
        crate::daily::advance_minutes(&mut two, &or, &mut crate::action::NoExecutor, 1667).expect("advance");
        let a = one.sites.get(site).and_then(|s| s.patch.as_ref()).expect("patch");
        let b = two.sites.get(site).and_then(|s| s.patch.as_ref()).expect("patch");
        assert_eq!(a.minute, b.minute);
        assert_eq!(a.creatures.len(), b.creatures.len());
    }

    #[test]
    fn patch_observations_are_reported_per_day_whatever_the_split() {
        use crate::events::SimEvent;
        use crate::state::{SiteState, WorldState};
        use we_core::id::{CellId, SiteId};
        use we_core::time::{Instant, Minute};
        let site = SiteId { cell: CellId(1), nth: 0 };
        let make = || {
            let now = Instant::from_minute(Minute(1000));
            let mut st = WorldState::new(WorldSeed(8), now);
            let mut s = SiteState::new(site, 45.0, 10.0, now);
            s.patch = Some(PatchRun::open(&req(0, body(30.0, 3)), open_land(), None).expect("open"));
            st.add_site(s);
            st
        };
        let or = crate::oracles::WorldOracles::bare();
        let seen = |ev: &[SimEvent]| ev.iter().filter_map(|e| match e { SimEvent::PatchObserved { count, .. } => Some(*count), _ => None }).collect::<Vec<u32>>();
        let mut one = make();
        let a = crate::daily::advance_minutes(&mut one, &or, &mut crate::action::NoExecutor, 3000).expect("advance");
        let mut two = make();
        let mut b = crate::daily::advance_minutes(&mut two, &or, &mut crate::action::NoExecutor, 333).expect("advance");
        b.extend(crate::daily::advance_minutes(&mut two, &or, &mut crate::action::NoExecutor, 2667).expect("advance"));
        assert_eq!(seen(&a), seen(&b));
        assert_eq!(one.fingerprint().expect("fp"), two.fingerprint().expect("fp"));
    }
}
