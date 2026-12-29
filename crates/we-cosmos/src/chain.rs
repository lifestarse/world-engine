//! The physical chain behind every planet (ARCHITECTURE.md 12.4, 12.5, critic C1):
//!
//! host star (`we_astro::stars`, the single source of mass, luminosity, radius and temperature)
//! -> orbit, moons and spin (`we_astro::orbits` for charted worlds, the planet model's own
//! sampling otherwise) -> `we_sky::build_system` judges moon fate, lock and day -> the surviving
//! moons, rotation and obliquity go to `we_planet` as overrides.
//!
//! [NEW] Every planet of a star system shares one host star: the Python planet model drew a
//! private star per planet id, so siblings disagreed about their sun. This holds for the genesis
//! system too: under an Earth or Random preset the other planets of the first world's system
//! ([`resolve_sibling`]) take the preset star and, slot by slot, the bodies of the same charted
//! (or catalogue) orbit system ([`preset_slots`]).

use crate::address::{self, SYSTEM_DEPTH};
use crate::error::{CosmosError, CosmosResult};
use crate::habitat::GYR;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use we_astro::orbits::{self, consts as oc, GenOptions, StarSystem};
use we_astro::stars::{
    cosmology::t_now, star_state_with, HostStar, MatterHistory, StarParams, StarState,
};
use we_contracts::genesis::PlanetPreset;
use we_core::id::WorldSeed;
use we_core::math::{self, clamp};
use we_core::rng::{Domain, Stream};
use we_planet::{describe, generate, FarCard, Gas, PlanetError, PlanetOverrides, WaterState};
use we_sky::consts::DEFAULT_REFRACTION_DEG;
use we_sky::system::{LockMode, MoonSpec as SkyMoon, PlanetSpec, StarSpec};
use we_sky::{build_system, earth_spec, PlanetSystem, SystemSpec};

/// Mass, age, metallicity and birth of the host star of a system.
pub const SYSTEM_STAR_DOMAIN: Domain = Domain("cosmos.system_star");
/// Seeded defaults of the sky system of a planet.
pub const SKY_DOMAIN: Domain = Domain("cosmos.sky");
/// The charted (genesis) world search.
pub const CHART_DOMAIN: Domain = Domain("cosmos.chart");

/// IMF range of host stars, Msun (the planet model's own range, s03 3.3).
pub const HOST_MASS_RANGE: (f64, f64) = (0.35, 1.45);
/// Attempts of the search for a habitable charted world before conditions are forced.
pub const MAX_CHART_ATTEMPTS: u32 = 64;
/// Ages of the host star a charted world can be asked for, Gyr (`PlanetPreset::Random`). A request
/// outside is refused, never folded into the range; `GenesisSpec::errors` checks the same bounds.
pub use we_contracts::genesis::HOST_AGE_RANGE_GYR;
/// Land share (at subdivision 2) a charted world must have.
pub const CHART_LAND_RANGE: (f64, f64) = (0.12, 0.85);

/// The host star of a star system at the system's snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemStar {
    pub host: HostStar,
    /// Cosmic year the system formed.
    pub born_yr: f64,
    pub age_gyr: f64,
    /// [Fe/H], dex.
    pub feh: f64,
    /// Cosmic year the physical cards of the system's planets correspond to.
    pub snapshot_yr: f64,
    pub state: StarState,
}

/// The host star of a system (pure in seed and path): power-law IMF of slope -2.3 on
/// [0.35, 1.45] Msun. [NEW] Its birth is drawn among the stars the galaxy has born till now that are 0.6 Gyr to
/// min(10.5 Gyr, 0.9 of the main sequence) old, and its iron is that of the gas of that time ([`feh_of`]).
pub fn system_star(seed: WorldSeed, system: &[u64; 4]) -> CosmosResult<SystemStar> {
    let s = Stream::root(seed).domain(SYSTEM_STAR_DOMAIN).sub(system);
    let (a, b) = HOST_MASS_RANGE;
    let mass = math::powf(
        math::powf(a, -1.3) + s.unit("mass") * (math::powf(b, -1.3) - math::powf(a, -1.3)),
        -1.0 / 1.3,
    );
    let t_ms_gyr = we_astro::stars::ms_lifetime(mass)? / GYR;
    let oldest = (0.9 * t_ms_gyr).clamp(1.0, 10.5);
    let now = t_now();
    let born_yr = MatterHistory::standard()?.birth_time(
        s.unit("born"),
        now - oldest * GYR,
        now - 0.6 * GYR,
    )?;
    let age_gyr = (now - born_yr) / GYR;
    let feh = feh_of(born_yr, s.normal("feh"))?;
    host_at(mass, born_yr, age_gyr, feh)
}

/// [NEW] [Fe/H] of a star born at a cosmic time: the gas of the galaxy then, and the difference from place to place,
/// 0.15 dex [unverified].
fn feh_of(born_yr: f64, normal: f64) -> CosmosResult<f64> {
    Ok(clamp(
        MatterHistory::standard()?.feh_at(born_yr)? + 0.15 * normal,
        -2.0,
        0.5,
    ))
}

fn host_at(mass: f64, born_yr: f64, age_gyr: f64, feh: f64) -> CosmosResult<SystemStar> {
    let params = StarParams {
        z: StarParams::default().z * math::powf(10.0, feh),
        ..StarParams::default()
    };
    let host = HostStar::new(mass, born_yr, params)?;
    let state = star_state_with(mass, age_gyr * GYR, &host.params)?;
    Ok(SystemStar {
        host,
        born_yr,
        age_gyr,
        feh,
        snapshot_yr: born_yr + age_gyr * GYR,
        state,
    })
}

fn in_range(x: f64, lo: f64, hi: f64) -> Option<f64> {
    (x.is_finite() && x >= lo && x <= hi).then_some(x)
}

/// The star part of the planet overrides: always passed, so the planet model never uses its own
/// mass-luminosity law (ARCHITECTURE.md 12.4). Values outside the planet model's ranges (a
/// remnant, a giant) are left to the model.
pub fn star_overrides(star: &SystemStar) -> PlanetOverrides {
    let st = &star.state;
    let shining = st.shining_by_fusion;
    PlanetOverrides {
        star_mass: Some(clamp(st.mass_msun, 0.08, 8.0)),
        age_gyr: Some(clamp(star.age_gyr, 0.01, 14.0)),
        feh: Some(clamp(star.feh, -2.0, 1.0)),
        star_luminosity: if shining {
            in_range(st.luminosity_lsun, 1e-6, 1e7)
        } else {
            None
        },
        star_radius: if shining {
            in_range(st.radius_rsun, 1e-3, 2000.0)
        } else {
            None
        },
        star_teff: if shining {
            in_range(st.teff_k, 500.0, 1e5)
        } else {
            None
        },
        ..PlanetOverrides::default()
    }
}

/// The verdict of the sky judge merged into the planet overrides.
#[derive(Clone, Debug, PartialEq)]
pub struct Judged {
    /// Final overrides (without a subdivision).
    pub overrides: PlanetOverrides,
    pub far: FarCard,
    pub sky_spec: SystemSpec,
    pub sky: Arc<PlanetSystem>,
    /// Indices of the surviving moons in the first spec's moon list.
    pub kept_moons: Vec<usize>,
}

/// Refraction at the horizon, degrees: the reference [`DEFAULT_REFRACTION_DEG`] (given at 1.01325 bar and
/// 283 K) scaled by the density of the planet's air; 0 without air. A denser air than the sky model
/// takes ends at its limit.
pub fn horizon_refraction_deg(pressure_bar: f64, t_k: f64) -> f64 {
    if !(pressure_bar > 0.0 && t_k > 0.0) {
        return 0.0;
    }
    (DEFAULT_REFRACTION_DEG * (pressure_bar / 1.01325) * (283.0 / t_k)).min(SKY_REFRACTION_MAX_DEG)
}

/// Depth of the planet's liquid water spread over the whole globe, m: all a far card knows of the sea
/// (its basins come with the surface, [`crate::PlanetModel::sea_mean_depth_m`]).
fn water_layer_m(far: &FarCard) -> f64 {
    let r = far.body.radius_km;
    far.atmosphere.surface_water_km3 / (4.0 * std::f64::consts::PI * r * r) * 1000.0
}

/// Sky spec of a planet whose body, moons and spin come from the planet model's own sampling.
pub fn spec_from_body(far: &FarCard) -> SystemSpec {
    let (s, b) = (&far.star, &far.body);
    SystemSpec {
        star: StarSpec {
            mass_sun: Some(s.mass_sun),
            luminosity_sun: Some(s.luminosity_sun),
            radius_sun: Some(s.radius_sun),
        },
        planet: PlanetSpec {
            mass_earth: Some(b.mass_earth),
            radius_earth: Some(b.radius_earth),
            a_au: Some(b.a_au),
            eccentricity: Some(b.eccentricity),
            obliquity_deg: Some(b.obliquity_deg),
            rotation_h: Some(b.rotation_h),
            age_gyr: Some(s.age_gyr.min(14.0)),
            perihelion_deg: Some(b.perihelion_deg),
            lock: LockMode::Auto,
            refraction_deg: Some(horizon_refraction_deg(
                far.atmosphere.pressure_bar,
                far.atmosphere.t_surface_k,
            )),
            ocean_depth_m: Some(clamp(water_layer_m(far), SKY_OCEAN_M.0, SKY_OCEAN_M.1)),
            ..PlanetSpec::default()
        },
        moons: b
            .moons
            .iter()
            .map(|m| SkyMoon {
                mass_ratio: m.mass_ratio,
                distance_km: Some(m.distance_km),
                ..SkyMoon::default()
            })
            .collect(),
    }
}

/// Sky model input ranges (`we_sky::system::build_system`, p3 3.3).
pub const SKY_STAR_MASS: (f64, f64) = (0.08, 20.0);
pub const SKY_STAR_LUM: (f64, f64) = (1e-5, 1e6);
pub const SKY_STAR_RADIUS: (f64, f64) = (0.05, 30.0);
pub const SKY_PLANET_MASS: (f64, f64) = (1e-4, 30.0);
pub const SKY_PLANET_RADIUS: (f64, f64) = (0.03, 4.0);
pub const SKY_A_AU: (f64, f64) = (0.005, 100.0);
pub const SKY_ECC: (f64, f64) = (0.0, 0.9);
pub const SKY_ROTATION_H: (f64, f64) = (0.5, 1e7);
pub const SKY_OCEAN_M: (f64, f64) = (1.0, 2e5);
pub const SKY_REFRACTION_MAX_DEG: f64 = 5.0;
/// Margin over the breakup period a sanitized spin keeps. [NEW] // [unverified]
pub const BREAKUP_MARGIN: f64 = 1.5;

fn clamp_in(x: Option<f64>, r: (f64, f64)) -> Option<f64> {
    x.map(|v| {
        if v.is_finite() {
            clamp(v, r.0, r.1)
        } else {
            r.0
        }
    })
}

/// [NEW] The fallback sky spec of a planet whose own spec the sky model refuses: every number
/// clamped into the sky model's ranges, no moons, a spin at least `BREAKUP_MARGIN` times the
/// breakup period, and the periapsis kept outside the star (eccentricity reduced).
pub fn sanitized_spec(far: &FarCard) -> SystemSpec {
    let mut s = spec_from_body(far);
    s.moons.clear();
    s.star.mass_sun = clamp_in(s.star.mass_sun, SKY_STAR_MASS);
    s.star.luminosity_sun = clamp_in(s.star.luminosity_sun, SKY_STAR_LUM);
    s.star.radius_sun = clamp_in(s.star.radius_sun, SKY_STAR_RADIUS);
    let p = &mut s.planet;
    p.mass_earth = clamp_in(p.mass_earth, SKY_PLANET_MASS);
    p.radius_earth = clamp_in(p.radius_earth, SKY_PLANET_RADIUS);
    p.a_au = clamp_in(p.a_au, SKY_A_AU);
    p.eccentricity = clamp_in(p.eccentricity, SKY_ECC);
    p.obliquity_deg = clamp_in(p.obliquity_deg, (0.0, 180.0));
    // Breakup period 2 pi sqrt(r^3 / (G m)).
    let (m, r) = (
        p.mass_earth.unwrap_or(far.body.mass_earth) * oc::MEARTH_KG,
        p.radius_earth.unwrap_or(far.body.radius_earth) * oc::REARTH_KM * 1000.0,
    );
    let breakup_h = std::f64::consts::TAU * math::sqrt(r * r * r / (6.674_30e-11 * m)) / 3600.0;
    let lo = (BREAKUP_MARGIN * breakup_h).max(SKY_ROTATION_H.0);
    p.rotation_h = clamp_in(p.rotation_h, (lo, SKY_ROTATION_H.1.max(lo)));
    // Periapsis at least 3 stellar radii out (the sky model's minimum is lower). [unverified]
    let a_m = p.a_au.unwrap_or(far.body.a_au) * 1.495_978_707e11;
    let r_star = s.star.radius_sun.unwrap_or(far.star.radius_sun) * 6.957e8;
    let e_max = (1.0 - 3.0 * r_star / a_m).max(0.0);
    p.eccentricity = p.eccentricity.map(|e| e.min(e_max));
    s
}

fn moon_overrides(sky: &PlanetSystem, radius_km: f64) -> (Vec<we_planet::MoonSpec>, Vec<usize>) {
    let mut moons = Vec::new();
    let mut idx = Vec::new();
    for m in &sky.moons {
        let dist_r = m.a_m / (radius_km * 1000.0);
        // Outside the planet model's vocabulary (a double planet, a moon skimming the surface):
        // the sky keeps it, the surface model ignores its tide.
        if sky.moon_fallen(m, 0.0)
            || !(m.mass_ratio > 0.0 && m.mass_ratio <= 0.1)
            || !(dist_r > 1.0 && dist_r <= 1e4)
        {
            continue;
        }
        moons.push(we_planet::MoonSpec {
            mass_ratio: m.mass_ratio,
            dist_r,
        });
        idx.push(m.index);
    }
    (moons, idx)
}

/// Run the sky judge and merge its verdict into the overrides. Moons the planet model refuses
/// (inside its Roche margin, outside its Hill margin, an unstable pair) are removed from the sky
/// spec too, so both models hold the same moons.
pub fn judge(
    seed: WorldSeed,
    planet_id: u64,
    base: &PlanetOverrides,
    spec_of: &dyn Fn(&FarCard) -> SystemSpec,
) -> CosmosResult<Judged> {
    let far0 = describe(seed.0, planet_id, base)?;
    let mut spec = spec_of(&far0);
    let mut orig: Vec<usize> = (0..spec.moons.len()).collect();
    let stream = Stream::root(seed).domain(SKY_DOMAIN).sub(planet_id);
    for _ in 0..=spec.moons.len() + 1 {
        let sky = build_system(&spec, stream)?;
        let (moons, idx) = moon_overrides(&sky, far0.body.radius_km);
        let synchronous = sky.spin.solar_day_s.is_none();
        let mut ov = base.clone();
        ov.moons = Some(moons.clone());
        ov.obliquity = Some(clamp(math::to_deg(sky.planet.obliquity_rad), 0.0, 180.0));
        ov.perihelion_deg = Some(math::to_deg(sky.orbit.varpi).rem_euclid(360.0));
        if synchronous {
            ov.tidally_locked = Some(true);
            ov.rotation_h = None;
        } else {
            ov.tidally_locked = Some(false);
            ov.rotation_h = Some(clamp(sky.spin.sidereal_s / 3600.0, 1.0, 1e5));
        }
        let drop_at = match describe(seed.0, planet_id, &ov) {
            Ok(far) => {
                return Ok(Judged {
                    overrides: ov,
                    far,
                    sky_spec: spec,
                    sky: Arc::new(sky),
                    kept_moons: idx.iter().map(|i| orig[*i]).collect(),
                });
            }
            Err(PlanetError::ImpossibleMoon { index, .. })
            | Err(PlanetError::BadMoon { index, .. }) => idx.get(index).copied(),
            Err(PlanetError::UnstableMoons) => {
                // Drop the lightest moon of the list.
                let mut best: Option<usize> = None;
                for (k, m) in moons.iter().enumerate() {
                    if best.is_none_or(|j| m.mass_ratio < moons[j].mass_ratio) {
                        best = Some(k);
                    }
                }
                best.and_then(|k| idx.get(k).copied())
            }
            Err(e) => return Err(e.into()),
        };
        let Some(i) = drop_at.filter(|i| *i < spec.moons.len()) else {
            break;
        };
        spec.moons.remove(i);
        orig.remove(i);
    }
    Err(CosmosError::NoSky(
        "the moon lists of the sky and the planet model cannot be reconciled".to_string(),
    ))
}

/// How a planet got its physics.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// An ordinary planet of the address tree: star from the system, the rest sampled by the planet model.
    Generic,
    /// The Earth preset around the Sun (Solar System orbits).
    Earth,
    /// A generated habitable world: host star -> generated orbit system -> home planet.
    Charted,
    /// [NEW] Another planet of the genesis system under an Earth or Random preset: the preset star,
    /// and (when its address slot holds one) the orbit of a body of the genesis orbit system.
    Sibling,
}

impl Origin {
    /// Is this a genesis (first-world) origin with the charted life window?
    pub fn is_genesis(self) -> bool {
        matches!(self, Origin::Earth | Origin::Charted)
    }
}

/// Why one attempt of the charted search was turned down.
#[derive(Clone, Debug, PartialEq)]
enum Rejected {
    /// The far card does not suit the template species ([`far_suits_template`]).
    Unsuited,
    /// The land share is outside [`CHART_LAND_RANGE`].
    BadLand,
    /// The attempt could not be built at all.
    Failed(CosmosError),
}

/// [NEW] What the charted search met before it gave up and forced Earth-like conditions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChartFailure {
    /// Attempts whose planet does not suit the template species.
    pub unsuited: u32,
    /// Attempts whose planet suits, with a land share outside [`CHART_LAND_RANGE`].
    pub bad_land: u32,
    /// Attempts that ended in an error.
    pub failed: u32,
    /// The last of those errors.
    pub last_error: Option<CosmosError>,
}

impl ChartFailure {
    fn count(&mut self, r: Rejected) {
        match r {
            Rejected::Unsuited => self.unsuited += 1,
            Rejected::BadLand => self.bad_land += 1,
            Rejected::Failed(e) => {
                self.failed += 1;
                self.last_error = Some(e);
            }
        }
    }
}

impl std::fmt::Display for ChartFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} unsuited, {} with a bad land share, {} failed",
            self.unsuited, self.bad_land, self.failed
        )?;
        match &self.last_error {
            Some(e) => write!(f, " (last error: {e})"),
            None => Ok(()),
        }
    }
}

/// Everything known about a planet without its surface.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub origin: Origin,
    pub star: SystemStar,
    /// Final overrides (without a subdivision); None for `sky` means they are the base overrides.
    pub overrides: PlanetOverrides,
    /// Star-only overrides: enough for the cheap life filter.
    pub base: PlanetOverrides,
    pub far: FarCard,
    pub sky_spec: Option<SystemSpec>,
    pub sky: Option<Arc<PlanetSystem>>,
    /// Why there is no sky system.
    pub sky_error: Option<String>,
    /// The generated (or catalogue) orbit system of a charted world, judged moons and spin written back.
    pub orbits: Option<StarSystem>,
    /// Attempt of the charted search that was accepted, or that the conditions were forced on.
    pub attempt: u32,
    /// Set when the charted search failed and Earth-like air and water were forced on
    /// `attempt`: what the search met.
    pub forced: Option<ChartFailure>,
    /// [NEW] For a sibling: the name of the body of the genesis orbit system its slot holds.
    pub system_body: Option<String>,
}

/// Base (star-only) overrides of a generic planet: the input of the cheap life filter.
pub fn base_overrides(
    seed: WorldSeed,
    path: &[u64; 5],
) -> CosmosResult<(SystemStar, PlanetOverrides)> {
    let system = [path[0], path[1], path[2], path[3]];
    debug_assert_eq!(system.len(), SYSTEM_DEPTH);
    let star = system_star(seed, &system)?;
    let base = star_overrides(&star);
    Ok((star, base))
}

/// Resolve a generic planet. When the sky system cannot be built (a star or an orbit outside the
/// sky model's ranges) the planet keeps the base overrides and has no sky.
pub fn resolve_generic(seed: WorldSeed, path: &[u64; 5]) -> CosmosResult<Resolved> {
    let pid = address::planet_id(seed, path).0;
    let (star, base) = base_overrides(seed, path)?;
    let first = judge(seed, pid, &base, &spec_from_body);
    // [NEW] Second chance: a spec pulled into the sky model's ranges, moons dropped and spin slowed
    // below breakup. The judged spin is written back to the planet, so both models still agree on
    // the day; only clamped star or body numbers (rare) differ, and `consistency()` reports them.
    let first = match first {
        Err(CosmosError::Sky(_)) | Err(CosmosError::NoSky(_)) => {
            judge(seed, pid, &base, &sanitized_spec).or(first)
        }
        other => other,
    };
    match first {
        Ok(j) => Ok(Resolved {
            origin: Origin::Generic,
            star,
            overrides: j.overrides,
            base,
            far: j.far,
            sky_spec: Some(j.sky_spec),
            sky: Some(j.sky),
            sky_error: None,
            orbits: None,
            attempt: 0,
            forced: None,
            system_body: None,
        }),
        Err(CosmosError::Sky(e)) | Err(CosmosError::NoSky(e)) => {
            let far = describe(seed.0, pid, &base)?;
            Ok(Resolved {
                origin: Origin::Generic,
                star,
                overrides: base.clone(),
                base,
                far,
                sky_spec: None,
                sky: None,
                sky_error: Some(e),
                orbits: None,
                attempt: 0,
                forced: None,
                system_body: None,
            })
        }
        Err(e) => Err(e),
    }
}

/// Resolve the Earth preset: the Sun, the Solar System catalogue, the Sun-Earth-Moon sky.
pub fn resolve_earth(seed: WorldSeed, path: &[u64; 5]) -> CosmosResult<Resolved> {
    let pid = address::planet_id(seed, path).0;
    let now = t_now();
    let star = host_at(1.0, now - 4.57e9, 4.57, 0.0)?;
    let base = PlanetOverrides {
        star_luminosity: in_range(star.state.luminosity_lsun, 1e-6, 1e7),
        star_radius: in_range(star.state.radius_rsun, 1e-3, 2000.0),
        star_teff: in_range(star.state.teff_k, 500.0, 1e5),
        ..PlanetOverrides::earth()
    };
    let j = judge(seed, pid, &base, &|_| earth_spec())?;
    let mut sys = orbits::solar_system();
    // The star model is the single source of the star's numbers (ARCHITECTURE.md 12.4).
    sys.star.luminosity_lsun = j.far.star.luminosity_sun;
    sys.star.radius_km = j.far.star.radius_sun * oc::RSUN_KM;
    sys.star.teff_k = Some(j.far.star.teff_k);
    sys.star.host = Some(star.host.clone());
    sys.star.epoch_cosmic_yr = Some(now);
    Ok(Resolved {
        origin: Origin::Earth,
        star,
        overrides: j.overrides,
        base,
        far: j.far,
        sky_spec: Some(j.sky_spec),
        sky: Some(j.sky),
        sky_error: None,
        orbits: Some(sys),
        attempt: 0,
        forced: None,
        system_body: None,
    })
}

/// Sky spec of the home planet of a generated orbit system (radius and age from the far card).
fn spec_from_orbits(sys: &StarSystem, far: &FarCard) -> SystemSpec {
    let mut spec = spec_from_body(far);
    spec.moons.clear();
    let Ok(home) = sys.planet(&sys.home) else {
        return spec;
    };
    spec.planet.obliquity_deg = Some(clamp(sys.spin.obliquity_deg, 0.0, 180.0));
    spec.planet.rotation_h = Some(sys.spin.rotation_h);
    spec.planet.perihelion_deg = Some(home.varpi_deg.rem_euclid(360.0));
    for m in sys.moons.iter().filter(|m| m.parent == sys.home) {
        spec.moons.push(SkyMoon {
            mass_ratio: m.mass_kg / home.mass_kg,
            distance_km: Some(m.a_km),
            eccentricity: Some(clamp(m.e, 0.0, 0.5)),
            inclination_deg: Some(clamp(m.i_deg, 0.0, 180.0)),
            ..SkyMoon::default()
        });
    }
    spec
}

/// Does a far card suit the template species (everything of `human_can_live` but the land share).
pub fn far_suits_template(far: &FarCard) -> bool {
    let (a, b) = (&far.atmosphere, &far.body);
    let t_c = a.t_surface_k - 273.15;
    a.life
        && a.land_plants
        && a.water_state == WaterState::Liquid
        && (0.7..=1.4).contains(&b.gravity_g)
        && (-5.0..=35.0).contains(&t_c)
        && a.partial(Gas::O2) >= 0.10
        && (0.3..=3.0).contains(&a.pressure_bar)
        && !matches!(far.star.spectral_class, we_planet::SpectralClass::A)
}

/// One attempt of the charted search. `forced` = the failed search this attempt is the last resort of.
fn chart_attempt(
    seed: WorldSeed,
    pid: u64,
    host_age_gyr: f64,
    attempt: u32,
    forced: Option<ChartFailure>,
) -> CosmosResult<Resolved> {
    let st = Stream::root(seed).domain(CHART_DOMAIN).sub(attempt);
    let now = t_now();
    let feh = feh_of(now - host_age_gyr * GYR, st.normal("feh"))?;
    let params = StarParams {
        z: StarParams::default().z * math::powf(10.0, feh),
        ..StarParams::default()
    };
    let host = HostStar::draw(
        st,
        orbits::gen::HOST_MASS_RANGE.0,
        orbits::gen::HOST_MASS_RANGE.1,
        host_age_gyr * GYR,
        params,
    )?;
    let mut sys = orbits::generate_system(st, &host, now, &GenOptions::default())?;
    let state = host.state_at(now)?;
    let age_gyr = state.age_yr / GYR;
    let star = SystemStar {
        born_yr: host.birth_yr,
        age_gyr,
        feh,
        snapshot_yr: now,
        state,
        host,
    };
    let home = sys.planet(&sys.home)?.clone();
    let mut base = star_overrides(&star);
    base.a_au = Some(clamp(home.a_au, 0.01, 100.0));
    base.eccentricity = Some(clamp(home.e, 0.0, 0.95));
    base.mass = Some(clamp(home.mass_kg / oc::MEARTH_KG, 0.01, 20.0));
    if forced.is_some() {
        // [NEW] Last resort after MAX_CHART_ATTEMPTS: Earth-like air, water and tectonics.
        let e = PlanetOverrides::earth();
        base.cmf = e.cmf;
        base.water_fraction = e.water_fraction;
        base.tectonics = e.tectonics;
        base.photosynthesis = e.photosynthesis;
        base.o2_bar = e.o2_bar;
        base.n2_factor = e.n2_factor;
        base.co2_factor = e.co2_factor;
        base.continental_fraction = e.continental_fraction;
        base.rad_factor = e.rad_factor;
    }
    let j = judge(seed, pid, &base, &|far| spec_from_orbits(&sys, far))?;
    // Write the verdict back: dropped home moons leave the orbit system, the spin is the judged one.
    let home_moons: Vec<String> = sys
        .moons
        .iter()
        .filter(|m| m.parent == sys.home)
        .map(|m| m.name.clone())
        .collect();
    let kept: Vec<&String> = j
        .kept_moons
        .iter()
        .filter_map(|i| home_moons.get(*i))
        .collect();
    let home_name = sys.home.clone();
    sys.moons
        .retain(|m| m.parent != home_name || kept.contains(&&m.name));
    sys.spin.rotation_h = j.far.body.rotation_h;
    sys.spin.obliquity_deg = j.far.body.obliquity_deg;
    Ok(Resolved {
        origin: Origin::Charted,
        star,
        overrides: j.overrides,
        base,
        far: j.far,
        sky_spec: Some(j.sky_spec),
        sky: Some(j.sky),
        sky_error: None,
        orbits: Some(sys),
        attempt,
        forced,
        system_body: None,
    })
}

/// An attempt whose planet suits the template species by its far card and has a workable land
/// share on a coarse grid, or why it is turned down.
fn chart_candidate(
    seed: WorldSeed,
    pid: u64,
    host_age_gyr: f64,
    attempt: u32,
) -> Result<Resolved, Rejected> {
    let r = chart_attempt(seed, pid, host_age_gyr, attempt, None).map_err(Rejected::Failed)?;
    if !far_suits_template(&r.far) {
        return Err(Rejected::Unsuited);
    }
    let coarse = PlanetOverrides {
        subdiv: Some(crate::service::COARSE_SUBDIV),
        ..r.overrides.clone()
    };
    let p = generate(seed.0, pid, &coarse).map_err(|e| Rejected::Failed(e.into()))?;
    let land = p.card().surface.land_fraction;
    if land >= CHART_LAND_RANGE.0 && land <= CHART_LAND_RANGE.1 {
        Ok(r)
    } else {
        Err(Rejected::BadLand)
    }
}

/// The first accepted candidate of `attempts`, else the last resort [`chart_forced`].
fn chart_search(
    seed: WorldSeed,
    pid: u64,
    host_age_gyr: f64,
    attempts: u32,
) -> CosmosResult<Resolved> {
    let mut failure = ChartFailure::default();
    for attempt in 0..attempts {
        match chart_candidate(seed, pid, host_age_gyr, attempt) {
            Ok(r) => return Ok(r),
            Err(why) => failure.count(why),
        }
    }
    chart_forced(seed, pid, host_age_gyr, attempts, &failure)
}

/// [NEW] The last resort of a failed search: Earth-like conditions forced on the first attempt
/// that can be built with them, and the account of the search in `Resolved::forced`. Forcing gives
/// a planet air and water but not a living star: an attempt whose host has left fusion has no
/// orbit system, so the next one is taken. An error with the same account when none can be built.
fn chart_forced(
    seed: WorldSeed,
    pid: u64,
    host_age_gyr: f64,
    attempts: u32,
    failure: &ChartFailure,
) -> CosmosResult<Resolved> {
    let mut last = String::new();
    for attempt in 0..attempts {
        match chart_attempt(seed, pid, host_age_gyr, attempt, Some(failure.clone())) {
            Ok(r) => return Ok(r),
            Err(e) => last = format!("; with Earth-like conditions forced: {e}"),
        }
    }
    Err(CosmosError::Astro(format!(
        "none of {attempts} attempts gives a charted system: {failure}{last}"
    )))
}

/// The host star age of a `PlanetPreset::Random`, Gyr, when it is in [`HOST_AGE_RANGE_GYR`]; an error
/// otherwise. The service asks it before it registers a preset, [`resolve_charted`] before it searches.
pub fn checked_host_age(host_age_gyr: f64) -> CosmosResult<f64> {
    in_range(host_age_gyr, HOST_AGE_RANGE_GYR.0, HOST_AGE_RANGE_GYR.1)
        .ok_or(CosmosError::BadArg("host_age_gyr must be in 0.8..=12"))
}

/// Resolve a generated habitable world (PlanetPreset::Random) around a host star of the asked age:
/// the first attempt that suits the template species. An age outside [`HOST_AGE_RANGE_GYR`] is an
/// error.
pub fn resolve_charted(
    seed: WorldSeed,
    path: &[u64; 5],
    host_age_gyr: f64,
) -> CosmosResult<Resolved> {
    let pid = address::planet_id(seed, path).0;
    let age = checked_host_age(host_age_gyr)?;
    chart_search(seed, pid, age, MAX_CHART_ATTEMPTS)
}

/// Resolve the genesis world itself under a preset (None = an ordinary planet).
pub fn resolve_first(
    seed: WorldSeed,
    path: &[u64; 5],
    preset: Option<&PlanetPreset>,
) -> CosmosResult<Resolved> {
    match preset {
        Some(PlanetPreset::Earth) => resolve_earth(seed, path),
        Some(PlanetPreset::Random { host_age_gyr }) => resolve_charted(seed, path, *host_age_gyr),
        Some(PlanetPreset::Path(_)) | None => resolve_generic(seed, path),
    }
}

/// Does a preset replace the physics of the first world's system (Earth or Random)?
pub fn preset_charts(preset: Option<&PlanetPreset>) -> bool {
    matches!(
        preset,
        Some(PlanetPreset::Earth) | Some(PlanetPreset::Random { .. })
    )
}

/// Is `path` in the same star system as the seed's first world?
pub fn in_first_system(seed: WorldSeed, path: &[u64; 5]) -> bool {
    path[..SYSTEM_DEPTH] == address::first_path(seed)[..SYSTEM_DEPTH]
}

/// Resolve a planet under a preset (None = an ordinary planet). Under an Earth or Random preset
/// the first world is charted and the other planets of its system are its siblings.
pub fn resolve(
    seed: WorldSeed,
    path: &[u64; 5],
    preset: Option<&PlanetPreset>,
) -> CosmosResult<Resolved> {
    let first = address::first_path(seed);
    if preset_charts(preset) && *path != first && in_first_system(seed, path) {
        let genesis = resolve_first(seed, &first, preset)?;
        return resolve_sibling(seed, path, &genesis);
    }
    if *path == first {
        resolve_first(seed, path, preset)
    } else {
        resolve_generic(seed, path)
    }
}

/// [NEW] Address slots of the genesis system mapped onto the bodies of its orbit system, as
/// (slot, index into `sys.planets`). The home body sits at the first world's slot; the other
/// bodies fill the remaining slots in ascending order, inner bodies first. When the orbit
/// system has more bodies than the address tree has slots the outermost ones are unaddressable;
/// when it has fewer, the spare slots are not listed by `planets_of` (they still resolve, as
/// unlisted bodies around the same star).
pub fn preset_slots(home_slot: u64, fanout: u64, sys: &StarSystem) -> Vec<(u64, usize)> {
    let Some(home) = sys.planets.iter().position(|p| p.name == sys.home) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if home_slot < fanout {
        out.push((home_slot, home));
    }
    let others = (0..sys.planets.len()).filter(|i| *i != home);
    let slots = (0..fanout).filter(|s| *s != home_slot);
    out.extend(slots.zip(others));
    out.sort_unstable();
    out
}

/// The listed slots of the genesis system: [`preset_slots`] of the genesis orbit system (just
/// the home slot when it has none).
pub fn genesis_slots(seed: WorldSeed, genesis: &Resolved) -> Vec<(u64, Option<usize>)> {
    let first = address::first_path(seed);
    let f = address::fanout(seed, &first[..SYSTEM_DEPTH]);
    match &genesis.orbits {
        Some(sys) => preset_slots(first[SYSTEM_DEPTH], f, sys)
            .into_iter()
            .map(|(s, i)| (s, Some(i)))
            .collect(),
        None => vec![(first[SYSTEM_DEPTH], None)],
    }
}

/// [NEW] Resolve another planet of the genesis system: the genesis star's overrides (copied, so
/// both see the very same star), and, if the slot holds a body of the genesis orbit system, its
/// semi-major axis, eccentricity and mass (clamped into the planet model's ranges: a gas giant
/// becomes a 20 Earth-mass world of the planet model, which has no gas giants). The rest (air,
/// water, moons, spin) is sampled by the planet model and judged by the sky model as for an
/// ordinary planet.
pub fn resolve_sibling(
    seed: WorldSeed,
    path: &[u64; 5],
    genesis: &Resolved,
) -> CosmosResult<Resolved> {
    let pid = address::planet_id(seed, path).0;
    let g = &genesis.base;
    let mut base = PlanetOverrides {
        star_mass: g.star_mass,
        age_gyr: g.age_gyr,
        feh: g.feh,
        star_luminosity: g.star_luminosity,
        star_radius: g.star_radius,
        star_teff: g.star_teff,
        ..PlanetOverrides::default()
    };
    let slot = path[SYSTEM_DEPTH];
    let body = genesis_slots(seed, genesis)
        .into_iter()
        .find(|(s, _)| *s == slot)
        .and_then(|(_, i)| i);
    let mut system_body = None;
    if let (Some(i), Some(sys)) = (body, &genesis.orbits) {
        let p = &sys.planets[i];
        base.a_au = Some(clamp(p.a_au, 0.01, 100.0));
        base.eccentricity = Some(clamp(p.e, 0.0, 0.95));
        base.mass = Some(clamp(p.mass_kg / oc::MEARTH_KG, 0.01, 20.0));
        system_body = Some(p.name.clone());
    }
    let first = judge(seed, pid, &base, &spec_from_body);
    let first = match first {
        Err(CosmosError::Sky(_)) | Err(CosmosError::NoSky(_)) => {
            judge(seed, pid, &base, &sanitized_spec).or(first)
        }
        other => other,
    };
    let star = genesis.star.clone();
    match first {
        Ok(j) => Ok(Resolved {
            origin: Origin::Sibling,
            star,
            overrides: j.overrides,
            base,
            far: j.far,
            sky_spec: Some(j.sky_spec),
            sky: Some(j.sky),
            sky_error: None,
            orbits: None,
            attempt: 0,
            forced: None,
            system_body,
        }),
        Err(CosmosError::Sky(e)) | Err(CosmosError::NoSky(e)) => {
            let far = describe(seed.0, pid, &base)?;
            Ok(Resolved {
                origin: Origin::Sibling,
                star,
                overrides: base.clone(),
                base,
                far,
                sky_spec: None,
                sky: None,
                sky_error: Some(e),
                orbits: None,
                attempt: 0,
                forced: None,
                system_body,
            })
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_stars_are_shared_and_sane() {
        let seed = WorldSeed(7);
        for i in 0..200u64 {
            let sys = [i, i % 100, i % 1000, i * 17];
            let s = system_star(seed, &sys).unwrap();
            assert_eq!(s, system_star(seed, &sys).unwrap());
            assert!((0.35..=1.45).contains(&s.host.mass_initial_msun));
            assert!((0.6..=10.5).contains(&s.age_gyr) && (-2.0..=0.5).contains(&s.feh));
            assert!(s.born_yr >= 1.0e8 && s.snapshot_yr <= t_now() + 1.0);
            assert!(
                s.state.shining_by_fusion,
                "hosts are drawn inside their main sequence"
            );
            let ov = star_overrides(&s);
            assert!(ov.validate().is_ok());
            assert!(
                ov.star_luminosity.is_some() && ov.star_radius.is_some() && ov.star_teff.is_some()
            );
        }
    }

    #[test]
    fn generic_planets_take_the_system_star() {
        let seed = WorldSeed(3);
        let mut with_sky = 0;
        for i in 0..40u64 {
            let sys = [i, 1, 2, i * 31];
            let star = system_star(seed, &sys).unwrap();
            for p in 0..address::fanout(seed, &sys).min(3) {
                let r = resolve_generic(seed, &[sys[0], sys[1], sys[2], sys[3], p]).unwrap();
                assert_eq!(r.far.star.mass_sun, star.state.mass_msun);
                assert_eq!(r.far.star.luminosity_sun, star.state.luminosity_lsun);
                assert_eq!(r.far.star.age_gyr, star.age_gyr);
                let Some(sky) = &r.sky else { continue };
                with_sky += 1;
                // The sky and the planet agree on the day and the moons.
                assert_eq!(
                    r.far.body.moons.len(),
                    r.overrides.moons.as_ref().unwrap().len()
                );
                assert_eq!(r.far.body.tidally_locked, sky.spin.solar_day_s.is_none());
                if let Some(day) = sky.spin.solar_day_s {
                    let planet_day = r.far.body.solar_day_h.expect("a solar day");
                    assert!(
                        (planet_day - day / 3600.0).abs() / planet_day < 2e-3,
                        "{planet_day} vs {}",
                        day / 3600.0
                    );
                }
            }
        }
        assert!(with_sky > 60, "{with_sky}");
    }

    #[test]
    fn the_sky_takes_air_water_and_perihelion_of_the_planet() {
        assert_eq!(
            horizon_refraction_deg(0.0, 250.0),
            0.0,
            "no air bends no light"
        );
        assert!((horizon_refraction_deg(1.01325, 283.0) - DEFAULT_REFRACTION_DEG).abs() < 1e-12);
        assert!(
            (horizon_refraction_deg(2.0 * 1.01325, 566.0) - DEFAULT_REFRACTION_DEG).abs() < 1e-12
        );
        assert_eq!(horizon_refraction_deg(92.0, 737.0), SKY_REFRACTION_MAX_DEG);
        let seed = WorldSeed(11);
        let mut seen = 0;
        for i in 0..20u64 {
            let r = resolve_generic(seed, &[i, 2, 3, i * 7, 0]).unwrap();
            let (Some(sky), Some(spec)) = (&r.sky, &r.sky_spec) else {
                continue;
            };
            seen += 1;
            assert!(spec.planet.ocean_depth_m.is_some() && spec.planet.refraction_deg.is_some());
            let turn =
                (math::to_deg(sky.orbit.varpi) - r.far.body.perihelion_deg).rem_euclid(360.0);
            assert!(
                turn.min(360.0 - turn) < 1e-9,
                "one perihelion for the sky and the climate"
            );
        }
        assert!(seen > 10, "{seen}");
    }

    #[test]
    fn sanitized_specs_always_build() {
        let seed = WorldSeed(11);
        for i in 0..30u64 {
            let (_, base) = base_overrides(seed, &[i, 2, 3, 4, 0]).unwrap();
            let far = describe(seed.0, i, &base).unwrap();
            let mut far_bad = far.clone();
            // Spin far above breakup, eccentric orbit grazing the star, a giant mass.
            far_bad.body.rotation_h = 0.01;
            far_bad.body.eccentricity = 0.99;
            far_bad.body.mass_earth = 500.0;
            far_bad.body.moons.clear();
            assert!(build_system(&spec_from_body(&far_bad), Stream::root(seed)).is_err());
            let s = sanitized_spec(&far_bad);
            let sky = build_system(&s, Stream::root(seed)).expect("a sanitized spec builds");
            assert!(sky.moons.is_empty());
            // Sanitizing a buildable spec keeps its spin and orbit.
            let ok = sanitized_spec(&far);
            assert_eq!(ok.planet.a_au, Some(far.body.a_au));
            assert!(ok.planet.rotation_h.unwrap() >= far.body.rotation_h);
        }
    }

    #[test]
    fn forced_charted_fallback_is_habitable() {
        // The last-resort path of resolve_charted: Earth-like air and water forced on an attempt.
        let mut suits = 0;
        for s in 0..8u64 {
            let seed = WorldSeed(s);
            let pid = address::planet_id(seed, &address::first_path(seed)).0;
            let forced = || chart_forced(seed, pid, 4.6, 1, &ChartFailure::default()).unwrap();
            let r = forced();
            assert!(r.forced.is_some() && r.attempt == 0 && r.origin == Origin::Charted);
            assert_eq!(r, forced());
            assert_eq!(
                r.overrides.water_fraction,
                PlanetOverrides::earth().water_fraction
            );
            assert!(
                r.far.atmosphere.partial(Gas::O2) > 0.0,
                "forced photosynthesis gives oxygen"
            );
            suits += usize::from(far_suits_template(&r.far));
        }
        assert!(
            suits >= 4,
            "forced worlds mostly suit the template: {suits}/8"
        );
    }

    #[test]
    fn a_dead_star_at_attempt_0_does_not_end_the_last_resort() {
        // Hosts of 12 Gyr: the heavier part of the mass range has left fusion.
        let (age, attempts) = (12.0, 8);
        let met = ChartFailure {
            unsuited: 5,
            bad_land: 1,
            failed: 2,
            last_error: Some(CosmosError::NoSky("no orbit".into())),
        };
        let mut found = 0;
        for s in 0..48u64 {
            if found == 3 {
                break;
            }
            let seed = WorldSeed(s);
            let pid = address::planet_id(seed, &address::first_path(seed)).0;
            let force = |a: u32| chart_attempt(seed, pid, age, a, Some(met.clone()));
            let Err(dead) = force(0) else { continue };
            if !dead.to_string().contains("does not shine by fusion") {
                continue;
            }
            // Nothing else to take: the error tells what the search met, not only the last error.
            let e = chart_search(seed, pid, age, 1).unwrap_err().to_string();
            assert!(
                e.contains("0 unsuited, 0 with a bad land share, 1 failed")
                    && e.contains(&dead.to_string()),
                "{e}"
            );
            // The first attempt that can be built takes the forced conditions.
            let Some(first) = (1..attempts).find(|a| force(*a).is_ok()) else {
                continue;
            };
            found += 1;
            let r = chart_forced(seed, pid, age, attempts, &met).unwrap();
            assert_eq!(
                (r.attempt, r.forced.as_ref()),
                (first, Some(&met)),
                "seed {s}"
            );
            assert!(r.star.state.shining_by_fusion);
            assert_eq!(
                r.overrides.water_fraction,
                PlanetOverrides::earth().water_fraction
            );
        }
        assert!(
            found > 0,
            "no seed with a dead star at attempt 0 and a living one later"
        );
    }

    #[test]
    fn a_chart_failure_counts_each_reason_apart() {
        let mut f = ChartFailure::default();
        let error = |s: &str| CosmosError::NoSky(s.to_string());
        for r in [
            Rejected::Unsuited,
            Rejected::BadLand,
            Rejected::Failed(error("first")),
            Rejected::Unsuited,
            Rejected::Failed(error("second")),
            Rejected::BadLand,
            Rejected::Unsuited,
            Rejected::Failed(error("third")),
            Rejected::Failed(error("last")),
        ] {
            f.count(r);
        }
        assert_eq!(
            f,
            ChartFailure {
                unsuited: 3,
                bad_land: 2,
                failed: 4,
                last_error: Some(error("last"))
            }
        );
        assert_eq!(
            f.to_string(),
            format!(
                "3 unsuited, 2 with a bad land share, 4 failed (last error: {})",
                error("last")
            )
        );
        assert_eq!(
            ChartFailure::default().to_string(),
            "0 unsuited, 0 with a bad land share, 0 failed"
        );
    }

    #[test]
    fn a_failed_search_says_what_it_met() {
        // Old hosts: the heavier ones have left fusion, so many attempts end in an error.
        let (age, attempts) = (12.0, 8);
        let mut with_errors = 0;
        for s in 0..48u64 {
            if with_errors == 3 {
                break;
            }
            let seed = WorldSeed(s);
            let pid = address::planet_id(seed, &address::first_path(seed)).0;
            let tried: Vec<_> = (0..attempts)
                .map(|a| chart_candidate(seed, pid, age, a))
                .collect();
            let accepted = tried.iter().find_map(|t| t.as_ref().ok());
            let r = match chart_search(seed, pid, age, attempts) {
                Ok(r) => r,
                Err(e) => {
                    // Only a search without a single buildable attempt may end in an error.
                    assert!(
                        tried.iter().all(|t| matches!(t, Err(Rejected::Failed(_)))),
                        "seed {s}: {e}"
                    );
                    assert!(
                        e.to_string().contains(&format!("{attempts} failed")),
                        "seed {s}: {e}"
                    );
                    continue;
                }
            };
            let Some(f) = &r.forced else {
                assert_eq!(Some(&r), accepted, "seed {s}");
                continue;
            };
            assert!(
                accepted.is_none(),
                "seed {s}: a suitable attempt was passed over"
            );
            assert_eq!(
                f.unsuited + f.bad_land + f.failed,
                attempts,
                "every attempt is accounted for"
            );
            assert_eq!(
                f.unsuited as usize,
                tried
                    .iter()
                    .filter(|t| matches!(t, Err(Rejected::Unsuited)))
                    .count()
            );
            assert_eq!(
                f.bad_land as usize,
                tried
                    .iter()
                    .filter(|t| matches!(t, Err(Rejected::BadLand)))
                    .count()
            );
            let errors: Vec<&CosmosError> = tried
                .iter()
                .filter_map(|t| {
                    if let Err(Rejected::Failed(e)) = t {
                        Some(e)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(f.failed as usize, errors.len());
            assert_eq!(f.last_error.as_ref(), errors.last().copied());
            if let Some(e) = errors.last() {
                with_errors += 1;
                assert!(f.to_string().contains(&e.to_string()), "{f}");
            }
        }
        assert!(
            with_errors > 0,
            "no forced world with a failed attempt among the seeds"
        );
    }

    #[test]
    fn a_host_age_outside_the_range_is_refused() {
        use we_contracts::genesis::GenesisSpec;
        use we_contracts::validate::Record;
        let seed = WorldSeed(7);
        let path = address::first_path(seed);
        let spec = |host_age_gyr: f64| GenesisSpec {
            planet_preset: PlanetPreset::Random { host_age_gyr },
            ..GenesisSpec::default()
        };
        let (lo, hi) = HOST_AGE_RANGE_GYR;
        for age in [0.1, lo - 1e-9, hi + 1e-9, 50.0, f64::NAN, f64::INFINITY] {
            assert!(
                matches!(
                    resolve_charted(seed, &path, age),
                    Err(CosmosError::BadArg(_))
                ),
                "{age}"
            );
            assert!(
                !spec(age).errors().is_empty(),
                "the spec check lets {age} through"
            );
        }
        for age in [lo, hi] {
            assert!(
                !matches!(
                    resolve_charted(seed, &path, age),
                    Err(CosmosError::BadArg(_))
                ),
                "{age}"
            );
            assert!(
                spec(age).errors().is_empty(),
                "the spec check refuses {age}"
            );
        }
    }

    #[test]
    fn preset_slot_mapping() {
        let mut sys = orbits::solar_system();
        sys.home = "Earth".to_string();
        let n = sys.planets.len();
        let earth = sys.planets.iter().position(|p| p.name == "Earth").unwrap();
        // Home at slot 4 of 6: the home body there, the others inner-first in slots 0,1,2,3,5.
        let m = preset_slots(4, 6, &sys);
        assert_eq!(m.len(), 6.min(n));
        assert!(m.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(m.iter().find(|(s, _)| *s == 4).unwrap().1, earth);
        let others: Vec<usize> = m.iter().filter(|(s, _)| *s != 4).map(|(_, i)| *i).collect();
        assert_eq!(
            others,
            (0..n).filter(|i| *i != earth).take(5).collect::<Vec<_>>()
        );
        // A wide tree lists every body exactly once.
        let wide = preset_slots(0, 20, &sys);
        assert_eq!(wide.len(), n);
        assert_eq!(wide[0], (0, earth));
        // A home slot outside the tree is never listed.
        assert!(preset_slots(9, 6, &sys).iter().all(|(_, i)| *i != earth));
    }

    #[test]
    fn earth_preset_keeps_earth() {
        let seed = WorldSeed(7);
        let r = resolve_earth(seed, &address::first_path(seed)).unwrap();
        assert_eq!(r.origin, Origin::Earth);
        assert!(
            (r.far.star.luminosity_sun - 1.0).abs() < 0.05,
            "{}",
            r.far.star.luminosity_sun
        );
        assert_eq!(
            (
                r.far.star.mass_sun,
                r.far.star.age_gyr,
                r.far.body.mass_earth
            ),
            (1.0, 4.57, 1.0)
        );
        assert!(far_suits_template(&r.far));
        assert_eq!(r.far.body.moons.len(), 1);
        assert!((r.far.body.moons[0].mass_ratio - 0.0123).abs() < 1e-12);
        assert!(
            (r.far.body.rotation_h - 23.934).abs() < 0.01
                && (r.far.body.obliquity_deg - 23.44).abs() < 1e-9
        );
        assert_eq!(r.orbits.as_ref().unwrap().home, "Earth");
    }

    #[test]
    fn charted_worlds_are_habitable_and_consistent() {
        for seed in 0..6u64 {
            let seed = WorldSeed(seed);
            let path = address::first_path(seed);
            let r = resolve_charted(seed, &path, 4.6).unwrap();
            assert_eq!(r, resolve_charted(seed, &path, 4.6).unwrap());
            assert!(
                far_suits_template(&r.far),
                "seed {seed:?} attempt {} forced {:?}",
                r.attempt,
                r.forced
            );
            let sys = r.orbits.as_ref().unwrap();
            let home = sys.planet(&sys.home).unwrap();
            assert!((r.far.body.a_au - home.a_au).abs() < 1e-12);
            assert!((r.far.star.luminosity_sun - sys.star.luminosity_lsun).abs() < 1e-12);
            assert!((r.far.star.age_gyr - 4.6).abs() < 1e-6);
            let sky = r.sky.as_ref().unwrap();
            let home_moons = sys.moons.iter().filter(|m| m.parent == sys.home).count();
            assert_eq!(home_moons, r.far.body.moons.len());
            assert!(sky.moons.len() >= home_moons);
            assert!((sys.spin.rotation_h - r.far.body.rotation_h).abs() < 1e-12);
        }
    }
}
