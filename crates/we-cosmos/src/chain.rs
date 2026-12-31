//! The physical chain behind every planet (ARCHITECTURE.md 12.4, 12.5, critic C1):
//!
//! host star (`we_astro::stars`, the single source of mass, luminosity, radius and temperature)
//! -> the system that formed from its disk (`we_astro::orbits::formation`): orbits, masses, cores, water, air, moons and
//! spin -> `we_sky::build_system` judges moon fate, lock and day -> all of it goes to `we_planet` as overrides.
//!
//! [NEW] Every planet of a star system shares one host star: the Python planet model drew a
//! private star per planet id, so siblings disagreed about their sun. This holds for the genesis
//! system too: under an Earth or Random preset the other planets of the first world's system
//! ([`resolve_sibling`]) take the preset star and, slot by slot, the bodies of the same charted
//! (or catalogue) orbit system ([`preset_slots`]).

use crate::address::{self, SYSTEM_DEPTH};
use crate::error::{CosmosError, CosmosResult};
use crate::habitat::{first_minds, ground_of, window, HabitatOptions, GYR};
use crate::life::service::minds_in;
use crate::life::{epoch_of, keeps_fire, Tree};
use crate::service::{conditions_of, CosmosConfig, SurfaceHandle};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use we_astro::orbits::{self, consts as oc, DiskStuff, GenOptions, PlanetKind, StarSystem};
use we_astro::stars::{
    consts::H_BURNING_LIMIT, cosmology::t_now, star_state_with, Element, HostStar, Imf,
    MatterHistory, Partner, StarParams, StarState,
};
use we_astro::AstroError;
use we_contracts::genesis::PlanetPreset;
use we_contracts::world::PlanetRef;
use we_core::id::{PlanetId, WorldSeed};
use we_core::math::{self, clamp};
use we_core::rng::{Domain, Stream};
use we_planet::{
    describe, generate, FarCard, Gas, PlanetError, PlanetOverrides, StarMatter, Step, WaterState,
};
use we_sky::calendar::{FAST_DAY_MAX_H, MIN_CALENDAR_DAY_H};
use we_sky::consts::DEFAULT_REFRACTION_DEG;
use we_sky::system::{CompanionSpec, LockMode, MoonSpec as SkyMoon, PlanetSpec, StarSpec};
use we_sky::{build_system, earth_spec, PlanetSystem, SystemSpec};

/// Mass, age, metallicity and birth of the host star of a system.
pub const SYSTEM_STAR_DOMAIN: Domain = Domain("cosmos.system_star");
/// Seeded defaults of the sky system of a planet.
pub const SKY_DOMAIN: Domain = Domain("cosmos.sky");
/// The charted (genesis) world search.
pub const CHART_DOMAIN: Domain = Domain("cosmos.chart");

/// \[A\] Younger stars are not told, Gyr: their planets are still being hit.
pub const YOUNGEST_GYR: f64 = 0.1;
/// Part of its main sequence a star may have behind it to be told with its planets.
const STILL_CALM: f64 = 0.9;
/// \[A\] Light on a charted world against that on the Earth, and its mass in Earth masses: outside of these the search does
/// not ask further.
const CHART_LIGHT: (f64, f64) = (0.30, 1.107);
const CHART_MASS: (f64, f64) = (0.3, 3.0);
/// Pull on the ground a charted world may have, against the Earth.
const CHART_GRAVITY: std::ops::RangeInclusive<f64> = 0.7..=1.4;
/// Length of its day, h: one turn of the calendar is one day, and the ground does not freeze and scorch between noon and
/// midnight. A planet no moon has braked turns fast; its people live by that day like others by theirs.
pub const CHART_DAY_H: (f64, f64) = (MIN_CALENDAR_DAY_H, FAST_DAY_MAX_H);
/// Attempts of the search for a habitable charted world before it is refused.
pub const MAX_CHART_ATTEMPTS: u32 = 16_384;
/// Histories of life tried on a planet that has all a charted world needs but somebody who thinks.
const LIVES: u32 = 16;
/// Ages of the host star a charted world can be asked for, Gyr (`PlanetPreset::Random`). A request
/// outside is refused, never folded into the range; `GenesisSpec::errors` checks the same bounds.
pub use we_contracts::genesis::HOST_AGE_RANGE_GYR;
/// Land share a charted world must have on the grid it is lived on; people need 0.08.
pub const CHART_LAND_RANGE: (f64, f64) = (0.1, 0.85);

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
    /// [NEW] The gas it was born from, by element; None = the Sun's, scaled by `feh`.
    pub matter: Option<StarMatter>,
    /// Cosmic year the physical cards of the system's planets correspond to.
    pub snapshot_yr: f64,
    pub state: StarState,
    /// [NEW] The second star of a pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner: Option<Partner>,
}

impl SystemStar {
    /// Mass the planets circle, Msun: that of both stars when they circle both.
    pub fn pull_msun(&self) -> f64 {
        self.state.mass_msun + self.partner.as_ref().map_or(0.0, Partner::pulls)
    }

    /// Light in the middle of the orbits, Lsun.
    pub fn central_lsun(&self) -> f64 {
        let near = self.partner.as_ref().filter(|p| p.near);
        self.state.luminosity_lsun + near.map_or(0.0, |p| p.luminosity_lsun)
    }

    /// The light a planet at `a_au` gets, as that of one star in the middle, Lsun: a far second star adds its own.
    pub fn light_at(&self, a_au: f64) -> f64 {
        let far = self.partner.as_ref().filter(|p| !p.near);
        self.central_lsun() + far.map_or(0.0, |p| p.adds(a_au, p.luminosity_lsun))
    }
}

/// The host star of a system (pure in seed and path). [NEW] Its birth is drawn among all births of its galaxy and its
/// mass among all masses stars are born with; one that has already burnt out, or is too young, is drawn again, for the
/// stars of the tree are those that shine now. Its elements are those of the gas of its time ([`matter_of`]).
pub fn system_star(seed: WorldSeed, system: &[u64; 4]) -> CosmosResult<SystemStar> {
    let s = Stream::root(seed).domain(SYSTEM_STAR_DOMAIN).sub(system);
    let now = t_now();
    let history = address::galaxy(seed, [system[0], system[1], system[2]])?.history;
    for n in 0..10_000u32 {
        let s = s.sub(n);
        let mass = Imf::sample(s.unit("mass"), H_BURNING_LIMIT);
        let born_yr = history.birth_time(s.unit("born"), 0.0, now)?;
        let age_gyr = (now - born_yr) / GYR;
        let calm = STILL_CALM * we_astro::stars::ms_lifetime(mass)? / GYR;
        if (YOUNGEST_GYR..calm).contains(&age_gyr) {
            let (feh, matter) = matter_of(history, born_yr, s.normal("feh"))?;
            let star = host_at(mass, born_yr, age_gyr, feh, Some(matter))?;
            // A light star is still shrinking for long before it burns.
            if star.state.shining_by_fusion {
                let partner = Partner::draw(s, &star.host, star.snapshot_yr)?;
                return Ok(SystemStar { partner, ..star });
            }
        }
    }
    Err(CosmosError::Astro(
        "no star of this galaxy shines now".into(),
    ))
}

/// A star and what formed around it; None when no body of its disk grew to a planet.
pub type StarAndSystem = (SystemStar, Option<StarSystem>);

/// [NEW] The star at an address with its planets, reckoned once and kept while there is room.
pub fn system_of(seed: WorldSeed, system: &[u64; 4]) -> CosmosResult<Arc<StarAndSystem>> {
    static KEPT: Mutex<BTreeMap<(u64, [u64; 4]), Arc<StarAndSystem>>> = Mutex::new(BTreeMap::new());
    let key = (seed.0, *system);
    let lock = || KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(hit) = lock().get(&key) {
        return Ok(hit.clone());
    }
    let star = system_star(seed, system)?;
    let stream = Stream::root(seed).domain(SYSTEM_STAR_DOMAIN).sub(system);
    let formed = formed_around(stream, &star)?;
    let out = Arc::new((star, formed));
    let mut kept = lock();
    if kept.len() >= 4096 {
        kept.clear();
    }
    kept.insert(key, out.clone());
    Ok(out)
}

/// The system that forms from the disk of a star.
fn formed_around(stream: Stream, star: &SystemStar) -> CosmosResult<Option<StarSystem>> {
    let matter = star.matter.unwrap_or_else(|| StarMatter::of_feh(star.feh));
    let solids = matter.solids();
    // The gas of the first stars holds neither rock nor ice: a disk of it has nothing to gather.
    if solids.rock() <= 0.0 {
        return Ok(None);
    }
    let stuff = DiskStuff {
        rock: solids.rock(),
        core: solids.core_share(),
        ice: solids.water,
        carbon: matter.c,
        nitrogen: matter.n,
    };
    match orbits::generate_system(
        stream,
        &star.host,
        star.partner.as_ref(),
        star.snapshot_yr,
        &stuff,
        &GenOptions::default(),
    ) {
        Ok(sys) => Ok(Some(sys)),
        Err(AstroError::BadParam(why)) if why == orbits::gen::NO_PLANET => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// [NEW] [Fe/H] and matter of a star born at a cosmic time: the gas of the galaxy then, and the difference from place to
/// place, 0.15 dex [unverified], the same for all heavy elements.
fn matter_of(
    history: &MatterHistory,
    born_yr: f64,
    normal: f64,
) -> CosmosResult<(f64, StarMatter)> {
    let there = history.feh_at(born_yr)?;
    // Poor gas stays poor: what it lacks is not given. Below the least told there is as good as no iron at all.
    const LEAST_FEH: f64 = -6.0;
    let feh = clamp(there + 0.15 * normal, LEAST_FEH, 0.5);
    let k = if there > LEAST_FEH {
        math::powf(10.0, feh - there)
    } else {
        1.0
    };
    let mix = history.mix_at(born_yr)?;
    let of = |e: Element| mix[e as usize];
    let matter = StarMatter {
        h: of(Element::H),
        c: k * of(Element::C),
        n: k * of(Element::N),
        o: k * of(Element::O),
        mg: k * of(Element::Mg),
        si: k * of(Element::Si),
        fe: k * of(Element::Fe),
    };
    Ok((feh, matter))
}

fn host_at(
    mass: f64,
    born_yr: f64,
    age_gyr: f64,
    feh: f64,
    matter: Option<StarMatter>,
) -> CosmosResult<SystemStar> {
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
        matter,
        snapshot_yr: born_yr + age_gyr * GYR,
        state,
        partner: None,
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
        companion_mass: (star.partner.as_ref())
            .filter(|p| p.near)
            .map(|p| clamp(p.pulls(), 0.0, 8.0)),
        age_gyr: Some(clamp(star.age_gyr, 0.01, 14.0)),
        feh: Some(clamp(star.feh, -2.0, 1.0)),
        star_matter: star.matter,
        star_luminosity: if shining {
            in_range(star.central_lsun(), 1e-6, 1e7)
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
    // The wind of the star, the field that holds it off, and air that glows.
    let wind = we_planet::atmosphere::star_wind(b.flux_earth, s.mass_sun, s.age_gyr);
    let aurora = (far.atmosphere.pressure_bar > 1.0e-6).then(|| we_sky::aurora::Glow {
        holds_off: we_planet::stellar::holds_off(far.interior.magnetic_field_ut, wind),
        wind,
    });
    SystemSpec {
        star: StarSpec {
            mass_sun: Some(s.pull_sun()),
            luminosity_sun: Some(s.luminosity_sun),
            radius_sun: Some(s.radius_sun),
        },
        companion: None,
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
            aurora,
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
    /// The far card does not tell of a mild planet ([`far_is_mild`]).
    Unsuited(&'static str),
    /// The land share is outside [`CHART_LAND_RANGE`].
    BadLand,
    /// The attempt could not be built at all.
    Failed(CosmosError),
}

/// [NEW] What the charted search met before it gave up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChartFailure {
    /// Attempts whose planet is not mild or has no natives with fire, by the first thing amiss.
    pub unsuited: BTreeMap<&'static str, u32>,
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
            Rejected::Unsuited(why) => *self.unsuited.entry(why).or_default() += 1,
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
            "{} unsuited {:?}, {} with a bad land share, {} failed",
            self.unsuited.values().sum::<u32>(),
            self.unsuited,
            self.bad_land,
            self.failed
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
    /// Attempt of the charted search that was accepted.
    pub attempt: u32,
    /// \[NEW\] Which history of life it has ([`crate::life::lot_at`]); 0 for a planet nobody searched for.
    pub life: u32,
    /// [NEW] For a sibling: the name of the body of the genesis orbit system its slot holds.
    pub system_body: Option<String>,
}

/// What a body of a system gives the planet model: its star, orbit, mass and all it got at its birth. The planet model
/// takes no more than a thousand times the air of the Earth; of a body of ice the rest stays frozen in it.
fn body_overrides(
    of: &SystemStar,
    star: PlanetOverrides,
    p: &orbits::Planet,
) -> CosmosResult<PlanetOverrides> {
    if p.kind == PlanetKind::Giant {
        return Err(CosmosError::NoGround);
    }
    let mut ov = PlanetOverrides {
        a_au: Some(clamp(p.a_au, 0.01, 100.0)),
        eccentricity: Some(clamp(p.e, 0.0, 0.95)),
        mass: Some(clamp(p.mass_kg / oc::MEARTH_KG, 0.01, 20.0)),
        star_luminosity: (star.star_luminosity)
            .map(|l| l + of.light_at(p.a_au) - of.central_lsun()),
        ..star
    };
    if let Some(b) = p.birth {
        ov.cmf = Some(clamp(b.core, 0.01, 0.9));
        ov.water_fraction = Some(clamp(b.water, 0.0, 0.5));
        ov.n2_factor = Some(clamp(b.nitrogen, 0.0, 1000.0));
        ov.co2_factor = Some(clamp(b.carbon, 0.0, 1000.0));
    }
    Ok(ov)
}

/// The planet with this number around an ordinary star, counted outwards, and the system with it as home.
fn body_at(seed: WorldSeed, path: &[u64; 5]) -> CosmosResult<(SystemStar, StarSystem)> {
    let found = system_of(seed, &[path[0], path[1], path[2], path[3]])?;
    let (star, system) = &*found;
    let have = system.as_ref().map_or(0, |s| s.planets.len());
    let slot = path[SYSTEM_DEPTH];
    let (Some(system), true) = (system, slot < have as u64) else {
        return Err(CosmosError::NoPlanet { slot, have });
    };
    let mut system = system.clone();
    let name = system.planets[slot as usize].name.clone();
    system.settle_on(&name)?;
    Ok((star.clone(), system))
}

/// Overrides of a generic planet before the sky is judged: the input of the cheap life filter.
pub fn base_overrides(
    seed: WorldSeed,
    path: &[u64; 5],
) -> CosmosResult<(SystemStar, PlanetOverrides)> {
    let (star, sys) = body_at(seed, path)?;
    let base = body_overrides(&star, star_overrides(&star), sys.planet(&sys.home)?)?;
    Ok((star, base))
}

/// Resolve a generic planet: a body of the system that formed around its star.
pub fn resolve_generic(seed: WorldSeed, path: &[u64; 5]) -> CosmosResult<Resolved> {
    let pid = address::planet_id(seed, path).0;
    let (star, sys) = body_at(seed, path)?;
    resolve_home(seed, pid, Origin::Generic, star, None, sys)
}

/// [NEW] Resolve the home body of a system. When the sky system cannot be built (a star or an orbit outside the sky
/// model's ranges) a spec pulled into its ranges is tried, moons dropped and spin slowed below breakup; when that fails
/// too the planet keeps the base overrides and has no sky. `star` replaces the overrides of the star (a preset's).
fn resolve_home(
    seed: WorldSeed,
    pid: u64,
    origin: Origin,
    star: SystemStar,
    star_part: Option<PlanetOverrides>,
    mut sys: StarSystem,
) -> CosmosResult<Resolved> {
    let home = sys.planet(&sys.home)?.clone();
    let base = body_overrides(
        &star,
        star_part.unwrap_or_else(|| star_overrides(&star)),
        &home,
    )?;
    let spec = |far: &FarCard| {
        let one = if home.birth.is_some() {
            spec_from_orbits(&sys, far)
        } else {
            spec_from_body(far)
        };
        with_second_sun(&star, one)
    };
    let tame = |far: &FarCard| with_second_sun(&star, sanitized_spec(far));
    let first = match judge(seed, pid, &base, &spec) {
        Err(CosmosError::Sky(e)) | Err(CosmosError::NoSky(e)) => {
            judge(seed, pid, &base, &tame).or(Err(CosmosError::NoSky(e)))
        }
        other => other,
    };
    let system_body = Some(sys.home.clone());
    match first {
        Ok(j) => {
            if home.birth.is_some() {
                write_back(&mut sys, &j);
            }
            Ok(Resolved {
                origin,
                star,
                overrides: j.overrides,
                base,
                far: j.far,
                sky_spec: Some(j.sky_spec),
                sky: Some(j.sky),
                sky_error: None,
                orbits: Some(sys),
                attempt: 0,
                life: 0,
                system_body,
            })
        }
        Err(CosmosError::NoSky(e)) => {
            let far = describe(seed.0, pid, &base)?;
            Ok(Resolved {
                origin,
                star,
                overrides: base.clone(),
                base,
                far,
                sky_spec: None,
                sky: None,
                sky_error: Some(e),
                orbits: Some(sys),
                attempt: 0,
                life: 0,
                system_body,
            })
        }
        Err(e) => Err(e),
    }
}

/// Write the verdict of the sky back: dropped home moons leave the orbit system, the spin is the judged one.
fn write_back(sys: &mut StarSystem, j: &Judged) {
    let home = sys.home.clone();
    let mut k = 0;
    sys.moons.retain(|m| {
        if m.parent != home {
            return true;
        }
        k += 1;
        j.kept_moons.contains(&(k - 1))
    });
    sys.spin.rotation_h = j.far.body.rotation_h;
    sys.spin.obliquity_deg = j.far.body.obliquity_deg;
}

/// Resolve the Earth preset: the Sun, the Solar System catalogue, the Sun-Earth-Moon sky.
pub fn resolve_earth(seed: WorldSeed, path: &[u64; 5]) -> CosmosResult<Resolved> {
    let pid = address::planet_id(seed, path).0;
    let now = t_now();
    let star = host_at(1.0, now - 4.57e9, 4.57, 0.0, None)?;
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
        life: 0,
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

/// \[NEW\] The sky with the second star of a pair. The light of the spec is already that of both, as the planet model has it; the
/// sky splits it. A planet whose way would cross a star keeps one sun with all the light.
fn with_second_sun(star: &SystemStar, one: SystemSpec) -> SystemSpec {
    let Some(p) = &star.partner else {
        return one;
    };
    let Ok(state) = p.host.state_at(star.snapshot_yr) else {
        return one;
    };
    let two = SystemSpec {
        companion: Some(CompanionSpec {
            mass_sun: p.host.mass_initial_msun,
            luminosity_sun: p.luminosity_lsun,
            radius_sun: state.radius_rsun,
            separation_au: p.separation_au,
            eccentricity: p.e,
            near: p.near,
            tilt_deg: None,
        }),
        ..one.clone()
    };
    if two.clear_of_companion() {
        two
    } else {
        one
    }
}

/// Is a planet mild by its far card: open water, air to breathe, green land and moving bodies.
pub fn far_is_mild(far: &FarCard) -> bool {
    unsuited(far).is_none()
}

/// [NEW] The first thing for which a planet is not mild, the seldom changing ones first.
fn unsuited(far: &FarCard) -> Option<&'static str> {
    let (a, b) = (&far.atmosphere, &far.body);
    let t_c = a.t_surface_k - 273.15;
    let rules = [
        (CHART_GRAVITY.contains(&b.gravity_g), "gravity"),
        (
            !matches!(far.star.spectral_class, we_planet::SpectralClass::A),
            "star",
        ),
        (a.water_state == WaterState::Liquid, "no open water"),
        ((-5.0..=35.0).contains(&t_c), "heat"),
        ((0.3..=3.0).contains(&a.pressure_bar), "pressure"),
        (a.dawn.alive(), "no life"),
        (a.photosynthesis, "no life that lets out oxygen"),
        (a.partial(Gas::O2) >= 0.10, "little oxygen"),
        (a.land_plants, "bare land"),
        (a.dawn.at(Step::Movers).is_some(), "no moving bodies"),
    ];
    rules.into_iter().find(|r| !r.0).map(|r| r.1)
}

/// The heaviest star, Msun, that still burns calmly at this age: heavier ones have burnt out.
fn heaviest_host(host_age_gyr: f64) -> CosmosResult<f64> {
    let (lo, mut heaviest) = orbits::gen::HOST_MASS_RANGE;
    while heaviest > lo && we_astro::stars::ms_lifetime(heaviest)? * STILL_CALM < host_age_gyr * GYR
    {
        heaviest -= 0.005;
    }
    Ok(heaviest)
}

/// One attempt of the charted search.
fn chart_attempt(
    seed: WorldSeed,
    pid: u64,
    history: &MatterHistory,
    (host_age_gyr, heaviest): (f64, f64),
    attempt: u32,
) -> CosmosResult<Resolved> {
    let st = Stream::root(seed).domain(CHART_DOMAIN).sub(attempt);
    let now = t_now();
    let (feh, matter) = matter_of(history, now - host_age_gyr * GYR, st.normal("feh"))?;
    let params = StarParams {
        z: StarParams::default().z * math::powf(10.0, feh),
        ..StarParams::default()
    };
    let host = HostStar::draw(
        st,
        orbits::gen::HOST_MASS_RANGE.0,
        heaviest,
        host_age_gyr * GYR,
        params,
    )?;
    let state = host.state_at(now)?;
    let age_gyr = state.age_yr / GYR;
    let star = SystemStar {
        born_yr: host.birth_yr,
        age_gyr,
        feh,
        matter: Some(matter),
        snapshot_yr: now,
        state,
        partner: Partner::draw(st, &host, now)?,
        host,
    };
    let mut sys = formed_around(st, &star)?
        .ok_or_else(|| CosmosError::Astro(orbits::gen::NO_PLANET.into()))?;
    // The planet with ground and with light and mass nearest to those of the Earth.
    let light = star.central_lsun();
    let odd = |p: &orbits::Planet| {
        math::ln(light / (p.a_au * p.a_au)).abs() + math::ln(p.mass_kg / oc::MEARTH_KG).abs()
    };
    let mild = (sys.planets.iter())
        .filter(|p| {
            let (flux, m) = (light / (p.a_au * p.a_au), p.mass_kg / oc::MEARTH_KG);
            p.kind == PlanetKind::Rocky
                && (CHART_LIGHT.0..CHART_LIGHT.1).contains(&flux)
                && (CHART_MASS.0..CHART_MASS.1).contains(&m)
        })
        .min_by(|x, y| odd(x).total_cmp(&odd(y)))
        .map(|p| p.name.clone())
        .ok_or_else(|| CosmosError::Astro("no mild planet formed around this star".into()))?;
    sys.settle_on(&mild)?;
    // What the body alone tells is asked first: the climate and life of its past cost far more to reckon.
    let home = sys.planet(&sys.home)?;
    if let Some(b) = home.birth {
        let mass = home.mass_kg / oc::MEARTH_KG;
        let r = we_planet::ground_radius(mass, b.core, b.water);
        if !CHART_GRAVITY.contains(&(mass / (r * r))) {
            return Err(CosmosError::Astro(
                "the mild planet pulls too weakly or too hard".into(),
            ));
        }
    }
    // Each attempt is another planet, with its own luck inside, in the air and in its life.
    let part = PlanetOverrides {
        redraw: (attempt > 0).then_some(attempt),
        ..star_overrides(&star)
    };
    let r = resolve_home(seed, pid, Origin::Charted, star, Some(part), sys)?;
    match r.sky_error {
        Some(e) => Err(CosmosError::NoSky(e)),
        None => Ok(Resolved {
            attempt,
            system_body: None,
            ..r
        }),
    }
}

/// An attempt whose planet is mild by its far card, has a workable land share and has natives of its
/// own who can keep a fire, or why it is turned down. The world is looked for by its people; nobody is put on it.
fn chart_candidate(
    seed: WorldSeed,
    path: &[u64; 5],
    history: &MatterHistory,
    host: (f64, f64),
    attempt: u32,
) -> Result<Resolved, Rejected> {
    let pid = address::planet_id(seed, path).0;
    let r = chart_attempt(seed, pid, history, host, attempt).map_err(Rejected::Failed)?;
    let day = r.far.body.rotation_h;
    if let Some(why) = unsuited(&r.far) {
        return Err(Rejected::Unsuited(why));
    }
    if !(CHART_DAY_H.0..=CHART_DAY_H.1).contains(&day) {
        return Err(Rejected::Unsuited("length of the day"));
    }
    let air = &r.far.atmosphere;
    if !we_core::air::open_fire_lives(air.partial(Gas::O2), air.pressure_bar) {
        return Err(Rejected::Unsuited("no fire in its air"));
    }
    // On the grid worlds are lived on: a coarser one is off by a seventh of the globe.
    let ov = PlanetOverrides {
        subdiv: Some(CosmosConfig::default().subdiv),
        ..r.overrides.clone()
    };
    let p = generate(seed.0, pid, &ov).map_err(|e| Rejected::Failed(e.into()))?;
    if !(CHART_LAND_RANGE.0..=CHART_LAND_RANGE.1).contains(&p.card().surface.land_fraction) {
        return Err(Rejected::BadLand);
    }
    let handle = SurfaceHandle::new(p);
    let at = PlanetRef {
        seed,
        path: address::path_to_i64(*path),
        planet_id: PlanetId(pid),
    };
    let (born, snapshot) = (r.star.born_yr, r.star.born_yr + r.far.star.age_gyr * GYR);
    let now = epoch_of(snapshot);
    let mut why = "no moving bodies";
    // A planet fit for life is dear to find and one history of its life cheap to grow: each is another world.
    for life in attempt * LIVES..(attempt + 1) * LIVES {
        let Some(ground) = ground_of(seed, path, life, &r.far, born) else {
            break;
        };
        let tree = Tree::grown(ground, now);
        let minds = tree.minds_at(now);
        if !(minds.iter()).any(|k| k.traits.on_land() && k.traits.hold() >= 0.5) {
            why = "nobody who thinks and keeps a fire";
            continue;
        }
        let first = first_minds(&tree, snapshot);
        let span = window(&r.far, born, first, HabitatOptions::default());
        let c = conditions_of(&at, life, &handle, &span, r.sky.as_deref());
        let open = c.minds_from.is_some_and(|m| now >= epoch_of(m.0));
        let minds = open.then(|| minds_in(&tree, &c, now)).flatten();
        if minds.is_some_and(|b| b.profiles.iter().any(|s| keeps_fire(&c, s))) {
            return Ok(Resolved { life, ..r });
        }
    }
    Err(Rejected::Unsuited(why))
}

/// The first accepted candidate of `attempts`, else an error with the account of the search: air and water are
/// never given to a planet that has none.
pub(crate) fn chart_search(
    seed: WorldSeed,
    path: &[u64; 5],
    history: &MatterHistory,
    host_age_gyr: f64,
    attempts: u32,
) -> CosmosResult<Resolved> {
    let mut failure = ChartFailure::default();
    let host = (host_age_gyr, heaviest_host(host_age_gyr)?);
    for attempt in 0..attempts {
        match chart_candidate(seed, path, history, host, attempt) {
            Ok(r) => return Ok(r),
            Err(why) => failure.count(why),
        }
    }
    Err(CosmosError::Astro(format!(
        "none of {attempts} attempts gives a world to live on around a star of {host_age_gyr} Gyr: {failure}"
    )))
}

/// The host star age of a `PlanetPreset::Random`, Gyr, when it is in [`HOST_AGE_RANGE_GYR`]; an error
/// otherwise. The service asks it before it registers a preset, [`resolve_charted`] before it searches.
pub fn checked_host_age(host_age_gyr: f64) -> CosmosResult<f64> {
    in_range(host_age_gyr, HOST_AGE_RANGE_GYR.0, HOST_AGE_RANGE_GYR.1)
        .ok_or(CosmosError::BadArg("host_age_gyr must be in 0.8..=12"))
}

/// Resolve a generated habitable world (PlanetPreset::Random) around a host star of the asked age:
/// the first attempt with natives of its own who keep a fire. An age outside [`HOST_AGE_RANGE_GYR`] is an
/// error.
pub fn resolve_charted(
    seed: WorldSeed,
    path: &[u64; 5],
    host_age_gyr: f64,
) -> CosmosResult<Resolved> {
    let age = checked_host_age(host_age_gyr)?;
    let history = address::galaxy(seed, [path[0], path[1], path[2]])?.history;
    // The search tries hundreds of stars; what it found is two numbers.
    let mut found = None;
    let key = (seed, path, age, MAX_CHART_ATTEMPTS);
    let (attempt, life) = we_core::kept::try_kept("planet", &key, || {
        let r = chart_search(seed, path, history, age, MAX_CHART_ATTEMPTS)?;
        let which = (r.attempt, r.life);
        found = Some(r);
        Ok::<_, CosmosError>(which)
    })?;
    if let Some(r) = found {
        return Ok(r);
    }
    let pid = address::planet_id(seed, path).0;
    let r = chart_attempt(seed, pid, history, (age, heaviest_host(age)?), attempt)?;
    Ok(Resolved { life, ..r })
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
/// bodies fill the remaining slots in ascending order, inner bodies first. A slot without a body has no
/// planet and is refused.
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

/// \[A\] Rocks knocked off a planet come to those whose orbit is no wider and no narrower than this against its own.
const ROCKS_REACH: f64 = 2.5;

/// [NEW] Resolve another planet of the genesis system: the genesis star's overrides (copied, so both see the very same
/// star) and the body its slot holds.
pub fn resolve_sibling(
    seed: WorldSeed,
    path: &[u64; 5],
    genesis: &Resolved,
) -> CosmosResult<Resolved> {
    let pid = address::planet_id(seed, path).0;
    let slots = genesis_slots(seed, genesis);
    let slot = path[SYSTEM_DEPTH];
    let body = slots.iter().find(|(s, _)| *s == slot).and_then(|(_, i)| *i);
    let (Some(i), Some(sys)) = (body, &genesis.orbits) else {
        return Err(CosmosError::NoPlanet {
            slot,
            have: slots.len(),
        });
    };
    let mut sys = sys.clone();
    let there = &sys.planets[i];
    let ways = there.a_au / genesis.far.body.a_au;
    let near = ways.max(1.0 / ways) <= ROCKS_REACH;
    let name = there.name.clone();
    // Life of the first world may have come here with its rocks; the other way nobody looks, for that world is told first.
    let part = PlanetOverrides {
        neighbour_life_gyr: (genesis.far.atmosphere.dawn.at(Step::Cells)).filter(|_| near),
        ..star_overrides(&genesis.star)
    };
    sys.settle_on(&name)?;
    resolve_home(
        seed,
        pid,
        Origin::Sibling,
        genesis.star.clone(),
        Some(part),
        sys,
    )
}

/// The first star of a galaxy, by its number, around which planets formed: many a star has none.
#[cfg(test)]
pub(crate) fn with_planets(seed: WorldSeed, galaxy: [u64; 3]) -> [u64; 4] {
    let [a, b, c] = galaxy;
    let has = |sys: &[u64; 4]| system_of(seed, sys).is_ok_and(|s| s.1.is_some());
    (0..10_000)
        .map(|star| [a, b, c, star])
        .find(has)
        .expect("a star with planets")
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
            // The least mass that burns hydrogen, and stuff between the first stars and the richest middles of galaxies.
            assert!(
                (0.07..=150.0).contains(&s.host.mass_initial_msun),
                "{}",
                s.host.mass_initial_msun
            );
            assert!(
                s.age_gyr > 0.0 && s.age_gyr < t_now() / 1.0e9,
                "{}",
                s.age_gyr
            );
            assert!((-6.0..=1.0).contains(&s.feh), "{}", s.feh);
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
            let sys = with_planets(seed, [i, 1, 2]);
            let known = system_of(seed, &sys).unwrap();
            let (star, planets) = (&known.0, known.1.as_ref().unwrap().planets.len() as u64);
            for p in 0..planets.min(3) {
                let r = resolve_generic(seed, &[sys[0], sys[1], sys[2], sys[3], p]).unwrap();
                assert_eq!(r.far.star.mass_sun, star.state.mass_msun);
                let (pull, had) = (r.far.star.pull_sun(), star.pull_msun());
                assert!((pull - had).abs() <= 1e-12 * had, "{pull} vs {had}");
                let (light, had) = (r.far.star.luminosity_sun, star.light_at(r.far.body.a_au));
                assert!((light - had).abs() <= 1e-12 * had, "{light} vs {had}");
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
            let [a, b, c, star] = with_planets(seed, [i, 2, 3]);
            let r = resolve_generic(seed, &[a, b, c, star, 0]).unwrap();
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
            let [a, b, c, star] = with_planets(seed, [i, 2, 3]);
            let (_, base) = base_overrides(seed, &[a, b, c, star, 0]).unwrap();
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
    fn a_chart_failure_counts_each_reason_apart() {
        let mut f = ChartFailure::default();
        let error = |s: &str| CosmosError::NoSky(s.to_string());
        for r in [
            Rejected::Unsuited("heat"),
            Rejected::BadLand,
            Rejected::Failed(error("first")),
            Rejected::Unsuited("heat"),
            Rejected::Failed(error("second")),
            Rejected::BadLand,
            Rejected::Unsuited("heat"),
            Rejected::Failed(error("third")),
            Rejected::Failed(error("last")),
        ] {
            f.count(r);
        }
        assert_eq!(
            f,
            ChartFailure {
                unsuited: BTreeMap::from([("heat", 3)]),
                bad_land: 2,
                failed: 4,
                last_error: Some(error("last"))
            }
        );
        assert_eq!(
            f.to_string(),
            format!(
                "3 unsuited {{\"heat\": 3}}, 2 with a bad land share, 4 failed (last error: {})",
                error("last")
            )
        );
        assert_eq!(
            ChartFailure::default().to_string(),
            "0 unsuited {}, 0 with a bad land share, 0 failed"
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
        // Whether these ends hold a world is not asked here: a few attempts show that nothing on the way refuses the age.
        let history = address::galaxy(seed, [path[0], path[1], path[2]])
            .unwrap()
            .history;
        for age in [lo, hi] {
            assert_eq!(checked_host_age(age), Ok(age));
            assert!(
                !matches!(
                    chart_search(seed, &path, history, age, 8),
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
        assert!(far_is_mild(&r.far));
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
            assert!(far_is_mild(&r.far), "seed {seed:?} attempt {}", r.attempt);
            let sys = r.orbits.as_ref().unwrap();
            let home = sys.planet(&sys.home).unwrap();
            assert!((r.far.body.a_au - home.a_au).abs() < 1e-12);
            assert!((r.far.star.luminosity_sun - r.star.light_at(home.a_au)).abs() < 1e-12);
            assert!((r.far.star.age_gyr - 4.6).abs() < 1e-6);
            let sky = r.sky.as_ref().unwrap();
            let home_moons = sys.moons.iter().filter(|m| m.parent == sys.home).count();
            assert_eq!(home_moons, r.far.body.moons.len());
            assert!(sky.moons.len() >= home_moons);
            assert!((sys.spin.rotation_h - r.far.body.rotation_h).abs() < 1e-12);
        }
    }
}
