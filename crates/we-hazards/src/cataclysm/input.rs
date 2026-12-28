//! Planet input, technology epochs, rate injection and validation (p5 2.2, 2.3, 3.13, 8.4).

use crate::physics::geo::{along_arc, arc_length_km};
use crate::physics::quake::{BoundaryKind, EARTH_BOUNDARY_WEIGHT};
use crate::physics::{
    EARTH_CO2_BASE_PPM, EARTH_CP_J_KG_K, EARTH_O2_BAR, EARTH_ORBITAL_SPEED_KMS, EARTH_PRESSURE_BAR,
    EARTH_R_DRY, G0, R_EARTH_KM,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use we_core::math::{asin, cos, exp, mod_floor, round_to, sin, sqrt, to_deg, to_rad, PI, TAU};
use we_core::rng::SeqRng;

/// Construction error naming the offending field.
#[derive(Clone, Debug, PartialEq, thiserror::Error, Serialize, Deserialize)]
#[error("invalid input {field}: {reason}")]
pub struct InputError {
    pub field: String,
    pub reason: String,
}

impl InputError {
    pub fn new(field: impl Into<String>, reason: impl Into<String>) -> InputError {
        InputError {
            field: field.into(),
            reason: reason.into(),
        }
    }
}

pub(crate) fn finite(x: f64, field: &str) -> Result<f64, InputError> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(InputError::new(field, "must be finite"))
    }
}
pub(crate) fn range(x: f64, lo: f64, hi: f64, field: &str) -> Result<f64, InputError> {
    finite(x, field)?;
    if x < lo || x > hi {
        return Err(InputError::new(field, format!("must be in [{lo}, {hi}]")));
    }
    Ok(x)
}
fn positive(x: f64, field: &str) -> Result<f64, InputError> {
    finite(x, field)?;
    if !(x > 0.0) {
        return Err(InputError::new(field, "must be > 0"));
    }
    Ok(x)
}
fn nonneg(x: f64, field: &str) -> Result<f64, InputError> {
    finite(x, field)?;
    if x < 0.0 {
        return Err(InputError::new(field, "must be >= 0"));
    }
    Ok(x)
}

/// Host star as the cataclysms see it. Every number is required: a missing one is an error, not the Sun's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarInput {
    pub activity: f64,
    pub flux_w_m2: f64,
    pub albedo: f64,
}
impl StarInput {
    /// The Sun at the Earth: the named preset of [`PlanetInput::earthlike`] and of fixtures.
    pub fn earth() -> StarInput {
        StarInput {
            activity: 1.0,
            flux_w_m2: 1361.0,
            albedo: 0.3,
        }
    }
}

/// One plate boundary: the great-circle arc a -> b.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlateBoundary {
    pub id: String,
    pub kind: BoundaryKind,
    pub a: (f64, f64),
    pub b: (f64, f64),
    pub rate_mm_yr: f64,
    /// Derived on validation: arc length km x rate x kind weight.
    #[serde(default)]
    pub weight: f64,
}

/// Volcano kind (anything not a caldera is an arc volcano).
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum VolcanoKind {
    #[default]
    Arc,
    Caldera,
}

/// One volcano.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolcanoInput {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: VolcanoKind,
    pub lat: f64,
    pub lon: f64,
}

/// A populated region, modelled as a planar disc.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub id: String,
    pub lat: f64,
    pub lon: f64,
    pub population: f64,
    #[serde(default = "d500")]
    pub radius_km: f64,
    #[serde(default = "d100")]
    pub elev_m: f64,
    #[serde(default = "d200")]
    pub coast_km: f64,
    #[serde(default = "d025")]
    pub storage_years: f64,
}
fn d500() -> f64 {
    500.0
}
fn d100() -> f64 {
    100.0
}
fn d200() -> f64 {
    200.0
}
fn d025() -> f64 {
    0.25
}

impl Region {
    pub fn new(id: &str, lat: f64, lon: f64, population: f64) -> Region {
        Region {
            id: id.to_string(),
            lat,
            lon,
            population,
            radius_km: 500.0,
            elev_m: 100.0,
            coast_km: 200.0,
            storage_years: 0.25,
        }
    }
}

/// The planet as the cataclysms see it. Every number of the planet is required: a missing one is an error, not
/// the Earth's ([`PlanetInput::earthlike`] is the named Earth).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetInput {
    pub radius_km: f64,
    /// Surface gravity, m/s2.
    pub g: f64,
    pub ocean_fraction: f64,
    pub ocean_depth_m: f64,
    pub star: StarInput,
    /// 1 = the Earth's glacial cycle; 0 = a planet whose cycle is not known has none.
    pub glacial_sensitivity: f64,
    /// Surface pressure of the whole air, of its oxygen and of its CO2, bar; 0 = none.
    pub pressure_bar: f64,
    pub o2_bar: f64,
    pub co2_bar: f64,
    /// Gas constant and heat capacity of the air, J/(kg K).
    pub r_dry: f64,
    pub cp_j_kg_k: f64,
    /// Mean orbital speed, km/s, and distance from the star, AU.
    pub orbital_speed_kms: f64,
    pub a_au: f64,
    /// Volcanism per unit of surface relative to the Earth's (rate of eruptions; the tiers multiply by the area).
    pub volcanism_index: f64,
    #[serde(default)]
    pub boundaries: Vec<PlateBoundary>,
    #[serde(default)]
    pub volcanoes: Vec<VolcanoInput>,
    pub regions: Vec<Region>,
}
/// Ocean share of the Earth's surface (reference of [`PlanetInput::land`]).
const EARTH_OCEAN_FRACTION: f64 = 0.71;

impl PlanetInput {
    /// The named Earth preset, with the given regions and no tectonics: the only place of this crate where a
    /// planet gets the Earth's numbers.
    pub fn earthlike(regions: Vec<Region>) -> PlanetInput {
        PlanetInput {
            radius_km: R_EARTH_KM,
            g: G0,
            ocean_fraction: EARTH_OCEAN_FRACTION,
            ocean_depth_m: 3700.0,
            star: StarInput::earth(),
            glacial_sensitivity: 1.0,
            pressure_bar: EARTH_PRESSURE_BAR,
            o2_bar: EARTH_O2_BAR,
            co2_bar: EARTH_CO2_BASE_PPM * 1e-6 * EARTH_PRESSURE_BAR,
            r_dry: EARTH_R_DRY,
            cp_j_kg_k: EARTH_CP_J_KG_K,
            orbital_speed_kms: EARTH_ORBITAL_SPEED_KMS,
            a_au: 1.0,
            volcanism_index: 1.0,
            boundaries: Vec::new(),
            volcanoes: Vec::new(),
            regions,
        }
    }
    /// Validate every number (errors name the field) and derive boundary weights and default ids.
    pub fn validated(mut self) -> Result<PlanetInput, InputError> {
        positive(self.radius_km, "planet.radius_km")?;
        positive(self.g, "planet.g")?;
        range(self.ocean_fraction, 0.0, 1.0, "planet.ocean_fraction")?;
        nonneg(self.ocean_depth_m, "planet.ocean_depth_m")?;
        nonneg(self.star.activity, "planet.star.activity")?;
        positive(self.star.flux_w_m2, "planet.star.flux_w_m2")?;
        range(self.star.albedo, 0.0, 1.0, "planet.star.albedo")?;
        nonneg(self.glacial_sensitivity, "planet.glacial_sensitivity")?;
        nonneg(self.pressure_bar, "planet.pressure_bar")?;
        nonneg(self.o2_bar, "planet.o2_bar")?;
        nonneg(self.co2_bar, "planet.co2_bar")?;
        positive(self.r_dry, "planet.r_dry")?;
        positive(self.cp_j_kg_k, "planet.cp_j_kg_k")?;
        positive(self.orbital_speed_kms, "planet.orbital_speed_kms")?;
        positive(self.a_au, "planet.a_au")?;
        nonneg(self.volcanism_index, "planet.volcanism_index")?;
        for (i, b) in self.boundaries.iter_mut().enumerate() {
            let f = |n: &str| format!("planet.boundaries[{i}].{n}");
            range(b.a.0, -90.0, 90.0, &f("a.lat"))?;
            finite(b.a.1, &f("a.lon"))?;
            range(b.b.0, -90.0, 90.0, &f("b.lat"))?;
            finite(b.b.1, &f("b.lon"))?;
            nonneg(b.rate_mm_yr, &f("rate_mm_yr"))?;
            b.weight = arc_length_km(b.a, b.b, self.radius_km) * b.rate_mm_yr * b.kind.weight();
        }
        for (i, v) in self.volcanoes.iter_mut().enumerate() {
            range(v.lat, -90.0, 90.0, &format!("planet.volcanoes[{i}].lat"))?;
            finite(v.lon, &format!("planet.volcanoes[{i}].lon"))?;
            if v.id.is_empty() {
                v.id = format!("v{i}");
            }
        }
        if self.regions.is_empty() {
            return Err(InputError::new("planet.regions", "at least one region"));
        }
        let mut ids = BTreeSet::new();
        for (i, r) in self.regions.iter().enumerate() {
            let f = |n: &str| format!("planet.regions[{i}].{n}");
            if !ids.insert(r.id.clone()) {
                return Err(InputError::new(f("id"), "duplicate id"));
            }
            range(r.lat, -90.0, 90.0, &f("lat"))?;
            finite(r.lon, &f("lon"))?;
            nonneg(r.population, &f("population"))?;
            positive(r.radius_km, &f("radius_km"))?;
            finite(r.elev_m, &f("elev_m"))?;
            nonneg(r.coast_km, &f("coast_km"))?;
            nonneg(r.storage_years, &f("storage_years"))?;
        }
        Ok(self)
    }
    pub fn total_population(&self) -> f64 {
        let t: f64 = self.regions.iter().map(|r| r.population).sum();
        if t > 0.0 {
            t
        } else {
            1.0
        }
    }
    /// The ocean can carry a tsunami.
    pub fn wet(&self) -> bool {
        self.ocean_fraction > 0.0 && self.ocean_depth_m > 0.0
    }
    /// Planet area relative to Earth.
    pub fn area(&self) -> f64 {
        let x = self.radius_km / R_EARTH_KM;
        x * x
    }
    /// Land area relative to Earth's: area (1 - ocean) / (1 - 0.71).
    pub fn land(&self) -> f64 {
        self.area() * (1.0 - self.ocean_fraction) / (1.0 - EARTH_OCEAN_FRACTION)
    }
    /// The planet has air: a blast wave, an airburst and a veil of dust, soot or sulfate need it.
    pub fn has_air(&self) -> bool {
        self.pressure_bar > 0.0
    }
    /// CO2 of the air, ppm by pressure; None without CO2 (the logarithmic forcing has no base).
    pub fn co2_base_ppm(&self) -> Option<f64> {
        (self.has_air() && self.co2_bar > 0.0).then(|| self.co2_bar / self.pressure_bar * 1e6)
    }
    /// Carbon that makes one ppm of CO2 in this air, GtC.
    pub fn gtc_per_ppm(&self) -> f64 {
        crate::physics::gtc_per_ppm(self.area(), self.pressure_bar, self.g, self.r_dry)
    }
}

/// A technology epoch [t0, t1) (from the society subsystem).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TechEpoch {
    pub t0: f64,
    pub t1: f64,
    pub warheads: u32,
    pub warhead_kt: f64,
    /// Nuclear wars per year (given warheads > 0).
    pub war_risk: f64,
    pub reactors: u32,
    pub stations: u32,
    pub station_mass_t: f64,
    pub biolab: f64,
    /// Stored, unused (p5 7.12).
    pub grid: f64,
    pub spread_km_yr: f64,
    /// Stored, unused (p5 7.12).
    pub pop_scale: f64,
    pub telescopes: bool,
    /// [NEW] (p5 8.8) Probability of deflecting a detected impactor with enough warning.
    pub deflection: f64,
    /// [NEW] Minimum warning lead for a deflection, years.
    pub deflection_lead_years: f64,
}
impl Default for TechEpoch {
    fn default() -> TechEpoch {
        TechEpoch {
            t0: 0.0,
            t1: 0.0,
            warheads: 0,
            warhead_kt: 0.0,
            war_risk: 0.0,
            reactors: 0,
            stations: 0,
            station_mass_t: 0.0,
            biolab: 0.0,
            grid: 0.0,
            spread_km_yr: 1000.0,
            pop_scale: 1.0,
            telescopes: false,
            deflection: 0.0,
            deflection_lead_years: 1.0,
        }
    }
}

/// Validate epochs: finite, t0 < t1, sorted, non-overlapping.
pub fn validate_tech(tech: &[TechEpoch]) -> Result<(), InputError> {
    for (i, e) in tech.iter().enumerate() {
        let f = |n: &str| format!("tech[{i}].{n}");
        finite(e.t0, &f("t0"))?;
        finite(e.t1, &f("t1"))?;
        if !(e.t0 < e.t1) {
            return Err(InputError::new(f("t1"), "t0 < t1 required"));
        }
        nonneg(e.warhead_kt, &f("warhead_kt"))?;
        nonneg(e.war_risk, &f("war_risk"))?;
        nonneg(e.station_mass_t, &f("station_mass_t"))?;
        nonneg(e.biolab, &f("biolab"))?;
        finite(e.grid, &f("grid"))?;
        positive(e.spread_km_yr, &f("spread_km_yr"))?;
        finite(e.pop_scale, &f("pop_scale"))?;
        range(e.deflection, 0.0, 1.0, &f("deflection"))?;
        nonneg(e.deflection_lead_years, &f("deflection_lead_years"))?;
        if i > 0 && tech[i - 1].t1 > e.t0 {
            return Err(InputError::new(
                f("t0"),
                "epochs must be sorted and not overlap",
            ));
        }
    }
    Ok(())
}

/// The epoch containing t, else the default epoch.
pub fn tech_at(tech: &[TechEpoch], t: f64) -> TechEpoch {
    tech.iter()
        .find(|e| e.t0 <= t && t < e.t1)
        .cloned()
        .unwrap_or_default()
}

/// [NEW] (p5 8.4, ARCHITECTURE.md 12 #6) A size-frequency power law N(>x) = coeff x^-slope per year.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerLaw {
    pub coeff: f64,
    pub slope: f64,
}

/// [NEW] An injected stellar event (from `we_astro::stars::severe_events_between`), as plain numbers.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StellarInput {
    /// Years since world start.
    pub t: f64,
    pub distance_pc: f64,
    /// Overrides the built-in ozone law when given.
    #[serde(default)]
    pub ozone_loss: Option<f64>,
    /// Overrides the built-in dose law when given.
    #[serde(default)]
    pub dose_gy: Option<f64>,
}

/// [NEW] Injected rates replacing the built-in laws (which remain the fallback).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RateInjection {
    /// Impactor survivor from the orbits subsystem (e.g. 1.5e-6 D^-2.2); per Earth area, still scaled
    /// by the planet area.
    pub impact: Option<PowerLaw>,
    /// Multiplier of the flare rate (distance to the star, stellar activity model).
    pub flare_factor: Option<f64>,
    /// Multiplier of the volcano rate per unit of surface, in place of the planet's `volcanism_index`; still scaled
    /// by the planet area.
    pub volcano_factor: Option<f64>,
    /// Multiplier of the pandemic rate (population density, livestock).
    pub pandemic_factor: Option<f64>,
    /// Replaces the supernova tiers when given (a galaxy is attached).
    pub stellar: Option<Vec<StellarInput>>,
}

impl RateInjection {
    pub fn validate(&self) -> Result<(), InputError> {
        if let Some(p) = self.impact {
            positive(p.coeff, "rates.impact.coeff")?;
            positive(p.slope, "rates.impact.slope")?;
        }
        for (v, n) in [
            (self.flare_factor, "rates.flare_factor"),
            (self.volcano_factor, "rates.volcano_factor"),
            (self.pandemic_factor, "rates.pandemic_factor"),
        ] {
            if let Some(x) = v {
                nonneg(x, n)?;
            }
        }
        if let Some(s) = &self.stellar {
            for (i, e) in s.iter().enumerate() {
                finite(e.t, &format!("rates.stellar[{i}].t"))?;
                range(
                    e.distance_pc,
                    0.1,
                    1e5,
                    &format!("rates.stellar[{i}].distance_pc"),
                )?;
                if let Some(o) = e.ozone_loss {
                    range(o, 0.0, 1.0, &format!("rates.stellar[{i}].ozone_loss"))?;
                }
                if let Some(d) = e.dose_gy {
                    nonneg(d, &format!("rates.stellar[{i}].dose_gy"))?;
                }
            }
        }
        Ok(())
    }
}

/// [NEW] (p5 8.2) How the social stages of chains are produced.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CascadeMode {
    /// The heuristic social cascade (refugees, war, collapse, knowledge loss) is part of every chain.
    #[default]
    Abstract,
    /// Only physical stages; the society subsystem consumes `Shock`s instead.
    Physical,
}

/// [NEW] World options beyond the p5 state.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WorldOptions {
    pub cascade: CascadeMode,
    pub rates: RateInjection,
    /// Generate aftershock nodes for earthquakes (p5 8.9). Default on.
    pub aftershocks: Option<bool>,
}

/// Example planet generator (p5 3.13), a fixture for tests and tools: [`PlanetInput::earthlike`] with drawn
/// regions, plate boundaries and volcanoes.
pub fn example_planet(seed: u64, population: f64, n_regions: usize) -> PlanetInput {
    let root = we_core::rng::Stream::root(we_core::id::WorldSeed(seed))
        .domain(super::DOMAIN)
        .sub("example_planet");
    let mut rng: SeqRng = root.seq();
    let n = n_regions.max(1);
    let golden = PI * (3.0 - sqrt(5.0));
    let mut regions = Vec::with_capacity(n);
    let mut weights = Vec::with_capacity(n);
    for i in 0..n {
        let z = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
        let lat = (to_deg(asin(z)) + rng.range_f64(-3.0, 3.0)).clamp(-89.0, 89.0);
        let lon_raw = to_deg(golden * i as f64) + rng.range_f64(-3.0, 3.0) + 180.0;
        let lon = lon_raw - 360.0 * (lon_raw / 360.0).floor() - 180.0;
        let c = cos(to_rad(lat));
        let w = (exp(1.2 * rng.normal()) * c * c).max(1e-3);
        let radius_km = round_to(1200.0 * sqrt(48.0 / n as f64), 1);
        let elev_m = exp(rng.normal_with(4.8, 1.0));
        let coast_km = exp(rng.normal_with(4.5, 1.3));
        let storage_years = rng.range_f64(0.1, 0.5);
        weights.push(w);
        regions.push(Region {
            id: format!("r{i:03}"),
            lat,
            lon,
            population: 0.0,
            radius_km,
            elev_m,
            coast_km,
            storage_years,
        });
    }
    let total: f64 = weights.iter().sum();
    for (r, w) in regions.iter_mut().zip(&weights) {
        r.population = (population * w / total).round();
    }
    let kinds: Vec<BoundaryKind> = std::iter::repeat_n(BoundaryKind::Subduction, 7)
        .chain(std::iter::repeat_n(BoundaryKind::Collision, 2))
        .chain(std::iter::repeat_n(BoundaryKind::Transform, 3))
        .chain(std::iter::repeat_n(BoundaryKind::Ridge, 4))
        .collect();
    let radius = R_EARTH_KM;
    let mut boundaries = Vec::new();
    for (i, kind) in kinds.iter().enumerate() {
        let a = (rng.range_f64(-60.0, 60.0), rng.range_f64(-180.0, 180.0));
        let arc = to_rad(rng.range_f64(15.0, 50.0));
        let bearing = rng.range_f64(0.0, TAU);
        let la = to_rad(a.0);
        let blat = asin((sin(la) * cos(arc) + cos(la) * sin(arc) * cos(bearing)).clamp(-1.0, 1.0));
        let dlon = we_core::math::atan2(
            sin(bearing) * sin(arc) * cos(la),
            cos(arc) - sin(la) * sin(blat),
        );
        let blon_raw = a.1 + to_deg(dlon) + 180.0;
        let blon = blon_raw - 360.0 * (blon_raw / 360.0).floor() - 180.0;
        let b = (to_deg(blat).clamp(-80.0, 80.0), blon);
        let rate = rng.range_f64(20.0, 90.0);
        let weight = arc_length_km(a, b, radius) * rate * kind.weight();
        boundaries.push(PlateBoundary {
            id: format!("b{i:02}"),
            kind: *kind,
            a,
            b,
            rate_mm_yr: rate,
            weight,
        });
    }
    let sum: f64 = boundaries.iter().map(|b| b.weight).sum();
    if sum > 0.0 {
        let k = EARTH_BOUNDARY_WEIGHT / sum;
        for b in &mut boundaries {
            b.rate_mm_yr *= k;
            b.weight *= k;
        }
    }
    let arcs: Vec<&PlateBoundary> = boundaries
        .iter()
        .filter(|b| b.kind == BoundaryKind::Subduction)
        .collect();
    let mut volcanoes = Vec::new();
    for i in 0..36usize {
        let arc = arcs[(mod_floor(i as i64, arcs.len().max(1) as i64)) as usize];
        let (lat, lon) = along_arc(arc.a, arc.b, rng.unit());
        let kind = if i % 12 == 5 {
            VolcanoKind::Caldera
        } else {
            VolcanoKind::Arc
        };
        volcanoes.push(VolcanoInput {
            id: format!("v{i:02}"),
            kind,
            lat,
            lon,
        });
    }
    PlanetInput {
        boundaries,
        volcanoes,
        ..PlanetInput::earthlike(regions)
    }
}

// ---- Typed adapter from the cosmos record (requests/we-world.md 8) ----

impl From<we_cosmos::assembly::CataclysmBoundaryKind> for BoundaryKind {
    fn from(k: we_cosmos::assembly::CataclysmBoundaryKind) -> BoundaryKind {
        use we_cosmos::assembly::CataclysmBoundaryKind as K;
        match k {
            K::Subduction => BoundaryKind::Subduction,
            K::Collision => BoundaryKind::Collision,
            K::Transform => BoundaryKind::Transform,
            K::Ridge => BoundaryKind::Ridge,
        }
    }
}

impl From<&we_cosmos::assembly::CataclysmRegion> for Region {
    fn from(r: &we_cosmos::assembly::CataclysmRegion) -> Region {
        Region {
            id: r.id.clone(),
            lat: r.lat,
            lon: r.lon,
            population: r.population,
            radius_km: r.radius_km,
            elev_m: r.elev_m,
            coast_km: r.coast_km,
            storage_years: r.storage_years,
        }
    }
}

/// The cosmos planet record (`PlanetModel::cataclysm_planet`) as the cataclysm input. Field for
/// field; a cosmos volcano's `caldera` flag becomes `VolcanoKind::Caldera`, boundary weights
/// are left 0 (derived by [`PlanetInput::validated`]).
impl From<&we_cosmos::assembly::CataclysmPlanet> for PlanetInput {
    fn from(p: &we_cosmos::assembly::CataclysmPlanet) -> PlanetInput {
        PlanetInput {
            radius_km: p.radius_km,
            g: p.g,
            ocean_fraction: p.ocean_fraction,
            ocean_depth_m: p.ocean_depth_m,
            star: StarInput {
                activity: p.star.activity,
                flux_w_m2: p.star.flux_w_m2,
                albedo: p.star.albedo,
            },
            glacial_sensitivity: p.glacial_sensitivity,
            pressure_bar: p.pressure_bar,
            o2_bar: p.o2_bar,
            co2_bar: p.co2_bar,
            r_dry: p.r_dry,
            cp_j_kg_k: p.cp_j_kg_k,
            orbital_speed_kms: p.orbital_speed_kms,
            a_au: p.a_au,
            volcanism_index: p.volcanism_index,
            boundaries: p
                .boundaries
                .iter()
                .map(|b| PlateBoundary {
                    id: b.id.clone(),
                    kind: b.kind.into(),
                    a: b.a,
                    b: b.b,
                    rate_mm_yr: b.rate_mm_yr,
                    weight: 0.0,
                })
                .collect(),
            volcanoes: p
                .volcanoes
                .iter()
                .map(|v| VolcanoInput {
                    id: v.id.clone(),
                    kind: if v.caldera {
                        VolcanoKind::Caldera
                    } else {
                        VolcanoKind::Arc
                    },
                    lat: v.lat,
                    lon: v.lon,
                })
                .collect(),
            regions: p.regions.iter().map(Region::from).collect(),
        }
    }
}

impl From<we_cosmos::assembly::CataclysmPlanet> for PlanetInput {
    fn from(p: we_cosmos::assembly::CataclysmPlanet) -> PlanetInput {
        PlanetInput::from(&p)
    }
}

#[cfg(test)]
mod adapter_tests {
    use super::*;
    use we_cosmos::assembly::{
        CataclysmBoundary, CataclysmBoundaryKind, CataclysmPlanet, CataclysmRegion, CataclysmStar,
        CataclysmVolcano,
    };

    #[test]
    fn the_cosmos_record_converts_field_for_field_and_validates() {
        let c = CataclysmPlanet {
            radius_km: 6000.0,
            g: 9.0,
            ocean_fraction: 0.6,
            ocean_depth_m: 3000.0,
            star: CataclysmStar {
                activity: 1.2,
                flux_w_m2: 1300.0,
                albedo: 0.31,
            },
            glacial_sensitivity: 0.9,
            pressure_bar: 0.6,
            o2_bar: 0.1,
            co2_bar: 0.02,
            r_dry: 250.0,
            cp_j_kg_k: 950.0,
            orbital_speed_kms: 35.0,
            a_au: 0.7,
            volcanism_index: 1.4,
            boundaries: vec![CataclysmBoundary {
                id: "b1".into(),
                kind: CataclysmBoundaryKind::Ridge,
                a: (0.0, 0.0),
                b: (5.0, 5.0),
                rate_mm_yr: 30.0,
            }],
            volcanoes: vec![
                CataclysmVolcano {
                    id: "v1".into(),
                    caldera: true,
                    lat: 1.0,
                    lon: 2.0,
                },
                CataclysmVolcano {
                    id: "v2".into(),
                    caldera: false,
                    lat: 3.0,
                    lon: 4.0,
                },
            ],
            regions: vec![CataclysmRegion {
                id: "r1".into(),
                lat: 10.0,
                lon: 20.0,
                population: 1e6,
                radius_km: 400.0,
                elev_m: 50.0,
                coast_km: 100.0,
                storage_years: 0.5,
            }],
        };
        let p = PlanetInput::from(&c);
        assert_eq!(
            (
                p.radius_km,
                p.g,
                p.ocean_fraction,
                p.ocean_depth_m,
                p.glacial_sensitivity
            ),
            (6000.0, 9.0, 0.6, 3000.0, 0.9)
        );
        assert_eq!(
            (p.pressure_bar, p.o2_bar, p.co2_bar, p.r_dry, p.cp_j_kg_k),
            (0.6, 0.1, 0.02, 250.0, 950.0)
        );
        assert_eq!(
            (p.orbital_speed_kms, p.a_au, p.volcanism_index),
            (35.0, 0.7, 1.4)
        );
        assert_eq!(
            p.star,
            StarInput {
                activity: 1.2,
                flux_w_m2: 1300.0,
                albedo: 0.31
            }
        );
        assert_eq!(p.boundaries[0].kind, BoundaryKind::Ridge);
        assert_eq!(p.volcanoes[0].kind, VolcanoKind::Caldera);
        assert_eq!(p.volcanoes[1].kind, VolcanoKind::Arc);
        assert_eq!(
            p.regions[0],
            Region {
                id: "r1".into(),
                lat: 10.0,
                lon: 20.0,
                population: 1e6,
                radius_km: 400.0,
                elev_m: 50.0,
                coast_km: 100.0,
                storage_years: 0.5
            }
        );
        // The old serde re-read refused this record (`caldera` is no field of VolcanoInput).
        assert!(serde_json::from_value::<PlanetInput>(serde_json::to_value(&c).unwrap()).is_err());
        assert!(p.validated().is_ok());
    }

    #[test]
    fn a_missing_number_of_the_planet_is_an_error() {
        let whole = serde_json::to_value(PlanetInput::earthlike(vec![Region::new(
            "r", 0.0, 0.0, 1.0,
        )]))
        .unwrap();
        assert!(serde_json::from_value::<PlanetInput>(whole.clone()).is_ok());
        for key in [
            "radius_km",
            "g",
            "ocean_fraction",
            "ocean_depth_m",
            "star",
            "glacial_sensitivity",
            "pressure_bar",
            "o2_bar",
            "co2_bar",
            "r_dry",
            "cp_j_kg_k",
            "orbital_speed_kms",
            "a_au",
            "volcanism_index",
        ] {
            let mut v = whole.clone();
            v.as_object_mut().unwrap().remove(key).unwrap();
            let e = serde_json::from_value::<PlanetInput>(v)
                .unwrap_err()
                .to_string();
            assert!(e.contains(key), "{key}: {e}");
        }
        let mut v = whole;
        v["star"]
            .as_object_mut()
            .unwrap()
            .remove("flux_w_m2")
            .unwrap();
        assert!(serde_json::from_value::<PlanetInput>(v).is_err());
    }

    #[test]
    fn the_air_of_the_planet_is_checked_and_gives_its_co2() {
        let earth = PlanetInput::earthlike(vec![Region::new("r", 0.0, 0.0, 1.0)]);
        assert!((earth.co2_base_ppm().unwrap() - EARTH_CO2_BASE_PPM).abs() < 1e-9);
        assert_eq!(earth.gtc_per_ppm(), crate::physics::EARTH_GTC_PER_PPM);
        let thin = PlanetInput {
            pressure_bar: 0.5,
            co2_bar: 0.01,
            ..earth.clone()
        };
        assert!((thin.co2_base_ppm().unwrap() - 20_000.0).abs() < 1e-6);
        assert_eq!(
            PlanetInput {
                co2_bar: 0.0,
                ..earth.clone()
            }
            .co2_base_ppm(),
            None
        );
        let e = PlanetInput {
            volcanism_index: f64::NAN,
            ..earth.clone()
        }
        .validated()
        .unwrap_err();
        assert_eq!(e.field, "planet.volcanism_index");
        let e = PlanetInput {
            pressure_bar: -1.0,
            ..earth
        }
        .validated()
        .unwrap_err();
        assert_eq!(e.field, "planet.pressure_bar");
    }
}
