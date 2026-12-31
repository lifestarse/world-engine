//! Enumerations and physical records (s03 2.2, 2.4).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Biome of a cell. The order is the stored numeric code (s03 2.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Biome {
    Ocean = 0,
    SeaIce = 1,
    Lake = 2,
    IceSheet = 3,
    Tundra = 4,
    Taiga = 5,
    TemperateForest = 6,
    TemperateRainforest = 7,
    Grassland = 8,
    Shrubland = 9,
    Desert = 10,
    Savanna = 11,
    TropicalSeasonalForest = 12,
    TropicalRainforest = 13,
    Alpine = 14,
    Wetland = 15,
    Barren = 16,
}

impl Biome {
    /// All biomes in code order.
    pub const ALL: [Biome; 17] = [
        Biome::Ocean,
        Biome::SeaIce,
        Biome::Lake,
        Biome::IceSheet,
        Biome::Tundra,
        Biome::Taiga,
        Biome::TemperateForest,
        Biome::TemperateRainforest,
        Biome::Grassland,
        Biome::Shrubland,
        Biome::Desert,
        Biome::Savanna,
        Biome::TropicalSeasonalForest,
        Biome::TropicalRainforest,
        Biome::Alpine,
        Biome::Wetland,
        Biome::Barren,
    ];
    /// The stored numeric code.
    pub fn code(self) -> u8 {
        self as u8
    }
    /// The "vegetated" set used by `validate()` (Desert and Alpine are not in it).
    pub fn is_vegetated(self) -> bool {
        matches!(
            self,
            Biome::Taiga
                | Biome::TemperateForest
                | Biome::TemperateRainforest
                | Biome::TropicalSeasonalForest
                | Biome::TropicalRainforest
                | Biome::Savanna
                | Biome::Wetland
                | Biome::Grassland
                | Biome::Shrubland
                | Biome::Tundra
        )
    }
}

/// Resource fields; the order is the index of the resource columns. Richness 0..=1.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    Iron = 0,
    Copper = 1,
    Tin = 2,
    Coal = 3,
    Oil = 4,
    Salt = 5,
    Uranium = 6,
    FertileSoil = 7,
    FreshWater = 8,
    Gold = 9,
    Clay = 10,
    Peat = 11,
}

/// How many of them.
pub const RESOURCES: usize = Resource::ALL.len();

impl Resource {
    pub const ALL: [Resource; 12] = [
        Resource::Iron,
        Resource::Copper,
        Resource::Tin,
        Resource::Coal,
        Resource::Oil,
        Resource::Salt,
        Resource::Uranium,
        Resource::FertileSoil,
        Resource::FreshWater,
        Resource::Gold,
        Resource::Clay,
        Resource::Peat,
    ];
    pub fn index(self) -> usize {
        self as usize
    }
}

/// Plate-boundary kind nearest to a cell, numeric codes as listed (s03 2.2).
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Boundary {
    #[default]
    None = 0,
    Collision = 1,
    Subduction = 2,
    IslandArc = 3,
    Ridge = 4,
    Rift = 5,
    Transform = 6,
}

/// Spectral class by effective temperature: < 3700 M, < 5200 K, < 6000 G, < 7500 F, else A.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SpectralClass {
    M,
    K,
    G,
    F,
    A,
}

impl SpectralClass {
    pub fn of_teff(teff_k: f64) -> SpectralClass {
        if teff_k < 3700.0 {
            SpectralClass::M
        } else if teff_k < 5200.0 {
            SpectralClass::K
        } else if teff_k < 6000.0 {
            SpectralClass::G
        } else if teff_k < 7500.0 {
            SpectralClass::F
        } else {
            SpectralClass::A
        }
    }
}

/// State of the planet's water.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterState {
    None,
    Liquid,
    Frozen,
    Steam,
}

impl WaterState {
    /// Liquid or Frozen: a condensed ocean exists.
    pub fn is_condensed(self) -> bool {
        matches!(self, WaterState::Liquid | WaterState::Frozen)
    }
}

/// Volcanism level.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Volcanism {
    Low,
    Moderate,
    High,
    Extreme,
}

/// World type of the card (s03 3.21).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorldType {
    Hothouse,
    Ice,
    Ocean,
    Desert,
    Terran,
}

/// Kind of a connected sea component.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeaKind {
    Ocean,
    Sea,
    InlandSea,
}

/// Kind of a landmass.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandKind {
    Continent,
    Island,
}

/// Where a river ends (s03 2.2; fixes the mixed `into` field of Python, 7.4).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum RiverEnd {
    Sea { cell: u32 },
    Lake { lake: u32 },
    Confluence { river: u32 },
    Endorheic { cell: Option<u32> },
}

/// Kind of water body at a sampled point.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterBody {
    Sea,
    Lake,
}

/// Refinement levels (number, sample spacing in km).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefineLevel {
    Region = 1,
    District = 2,
    City = 3,
    Street = 4,
}

impl RefineLevel {
    pub const ALL: [RefineLevel; 4] = [
        RefineLevel::Region,
        RefineLevel::District,
        RefineLevel::City,
        RefineLevel::Street,
    ];
    /// Sample spacing, km: 20 / 2.5 / 0.3 / 0.01.
    pub fn spacing_km(self) -> f64 {
        match self {
            RefineLevel::Region => 20.0,
            RefineLevel::District => 2.5,
            RefineLevel::City => 0.3,
            RefineLevel::Street => 0.01,
        }
    }
    pub fn number(self) -> u8 {
        self as u8
    }
    pub fn from_number(n: u8) -> Option<RefineLevel> {
        RefineLevel::ALL.iter().copied().find(|l| l.number() == n)
    }
}

/// Oxides and core components of the composition records.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Oxide {
    Fe,
    Ni,
    #[serde(rename = "S_O_Si")]
    SOSi,
    SiO2,
    MgO,
    FeO,
    Al2O3,
    CaO,
    Na2O,
    K2O,
    #[serde(rename = "other")]
    Other,
}

/// Atmospheric gases.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Gas {
    N2,
    O2,
    Ar,
    CO2,
    H2O,
    CH4,
}

impl Gas {
    pub const ALL: [Gas; 6] = [Gas::N2, Gas::O2, Gas::Ar, Gas::CO2, Gas::H2O, Gas::CH4];

    /// kg/mol.
    pub fn molar_mass(self) -> f64 {
        match self {
            Gas::N2 => 0.028_013_4,
            Gas::O2 => 0.031_998_8,
            Gas::Ar => 0.039_948,
            Gas::CO2 => 0.044_009_5,
            Gas::H2O => 0.018_015_3,
            Gas::CH4 => 0.016_042_5,
        }
    }

    /// Molar heat capacity at constant pressure near 298 K, J/(mol K): NIST Chemistry WebBook values
    /// of the ideal gases. \[unverified\]
    pub fn cp_j_mol_k(self) -> f64 {
        match self {
            Gas::N2 => 29.12,
            Gas::O2 => 29.38,
            Gas::Ar => 20.79,
            Gas::CO2 => 37.13,
            Gas::H2O => 33.59,
            Gas::CH4 => 35.7,
        }
    }
}

/// Gas -> bar (or fraction). Only entries > 0 are present.
pub type GasMap = BTreeMap<Gas, f64>;

/// Mass fractions in the listed order, each rounded to 4 decimals, sum ~ 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Composition(pub Vec<(Oxide, f64)>);

impl Composition {
    /// Divide by the sum and round each fraction to 4 decimals (Python `_norm`).
    pub fn normalize(parts: &[(Oxide, f64)]) -> Composition {
        let s: f64 = parts.iter().map(|p| p.1).sum();
        Composition(
            parts
                .iter()
                .map(|&(k, v)| (k, we_core::math::round_to(v / s, 4)))
                .collect(),
        )
    }
    /// The fraction of one component (0 when absent).
    pub fn get(&self, k: Oxide) -> f64 {
        self.0.iter().find(|p| p.0 == k).map_or(0.0, |p| p.1)
    }
}

/// Host star (s03 2.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Star {
    /// Sets the lifetime.
    pub mass_sun: f64,
    /// [NEW] Mass of a second star circled together with this one, Msun; 0 = none.
    pub companion_mass_sun: f64,
    pub luminosity_sun: f64,
    pub radius_sun: f64,
    pub teff_k: f64,
    pub spectral_class: SpectralClass,
    pub age_gyr: f64,
    pub main_sequence_gyr: f64,
    pub feh: f64,
    pub hz_inner_au: f64,
    pub hz_outer_au: f64,
    pub frost_line_au: f64,
    /// [NEW] The matter the star was born from, and its planets with it.
    pub matter: crate::matter::StarMatter,
    /// [NEW] Rock of its disk, Earth masses: no planet weighs more than its part of it.
    pub disk_rock_earth: f64,
}

impl Star {
    /// Mass the planet circles, Msun.
    pub fn pull_sun(&self) -> f64 {
        self.mass_sun + self.companion_mass_sun
    }
}

/// One moon.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moon {
    pub mass_ratio: f64,
    pub distance_km: f64,
    pub period_days: f64,
    pub tide_m: f64,
}

/// Planet body and orbit (s03 2.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    pub mass_earth: f64,
    pub radius_earth: f64,
    pub radius_km: f64,
    pub area_km2: f64,
    pub density_kg_m3: f64,
    pub gravity_ms2: f64,
    pub gravity_g: f64,
    pub escape_kms: f64,
    pub a_au: f64,
    pub eccentricity: f64,
    pub obliquity_deg: f64,
    /// Solar longitude of perihelion, deg: 0 at the northern spring equinox, 270 at the southern
    /// summer solstice.
    pub perihelion_deg: f64,
    /// Sidereal rotation period, h.
    pub rotation_h: f64,
    /// None when synchronous (|1/sidereal_d - 1/year_d| < 1e-9).
    pub solar_day_h: Option<f64>,
    /// In 86 400 s days.
    pub year_days: f64,
    pub tidally_locked: bool,
    pub lock_time_gyr: f64,
    /// Sorted by distance.
    pub moons: Vec<Moon>,
    /// 2 * sum of equilibrium tide amplitudes, m.
    pub tide_range_m: f64,
    /// Permanent stellar bulge when locked, else 0, m.
    pub static_tide_m: f64,
    pub cmf: f64,
    pub water_fraction: f64,
    /// Orbit-averaged stellar flux, Earth = 1.
    pub flux_earth: f64,
}

/// Interior (s03 2.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interior {
    pub core_radius_fraction: f64,
    pub core_mass_fraction: f64,
    pub core: Composition,
    pub mantle: Composition,
    pub crust: Composition,
    pub radiogenic_tw: f64,
    pub heat_tw: f64,
    pub heat_flow_w_m2: f64,
    pub plate_tectonics: bool,
    pub dynamo: bool,
    pub magnetic_field_ut: f64,
    pub volcanism: Volcanism,
    pub volcanism_index: f64,
}

/// Atmosphere and water state (s03 2.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Atmosphere {
    pub pressure_bar: f64,
    pub partial_bar: GasMap,
    pub fractions: GasMap,
    pub albedo: f64,
    pub optical_depth: f64,
    pub t_equilibrium_k: f64,
    pub t_surface_k: f64,
    pub greenhouse_k: f64,
    pub t_boil_k: f64,
    pub water_state: WaterState,
    /// 0 unless a condensed ocean exists, km3.
    pub surface_water_km3: f64,
    pub life: bool,
    pub photosynthesis: bool,
    pub land_plants: bool,
    /// [NEW] How life came to that.
    pub dawn: crate::dawn::Dawn,
    /// [NEW] Where its carbon is.
    pub carbon: crate::carbon::Carbon,
    /// 0..1.
    pub atmosphere_retention: f64,
}

impl Atmosphere {
    /// Partial pressure of a gas, bar (0 when absent).
    pub fn partial(&self, g: Gas) -> f64 {
        self.partial_bar.get(&g).copied().unwrap_or(0.0)
    }
    /// Gas constant of the air as mixed on this planet, J/(kg K). Without any gas: that of N2.
    pub fn gas_constant(&self) -> f64 {
        let (n, m) = self
            .partial_bar
            .iter()
            .fold((0.0, 0.0), |(n, m), (g, p)| (n + p, m + p * g.molar_mass()));
        8.314_462_618 / if n > 0.0 { m / n } else { Gas::N2.molar_mass() }
    }
    /// Specific heat of the air as mixed on this planet at constant pressure, J/(kg K): mole-weighted
    /// heat capacity over mole-weighted mass. Without any gas: that of N2.
    pub fn heat_capacity(&self) -> f64 {
        let (cp, m) = self.partial_bar.iter().fold((0.0, 0.0), |(c, m), (g, p)| {
            (c + p * g.cp_j_mol_k(), m + p * g.molar_mass())
        });
        if m > 0.0 {
            cp / m
        } else {
            Gas::N2.cp_j_mol_k() / Gas::N2.molar_mass()
        }
    }
}

/// [NEW] (s03 8.7) Ground texture of a cell.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoilTexture {
    Clay,
    Loam,
    Sand,
    Rock,
    Peat,
    Ice,
}

/// [NEW] (s03 8.7) Soil of a cell: texture and depth of loose material above bedrock, m.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Soil {
    pub texture: SoilTexture,
    pub depth_m: f64,
}
