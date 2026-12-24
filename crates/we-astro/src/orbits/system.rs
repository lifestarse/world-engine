//! A planetary system as plain data (p2 2.3) and its queries: mean elements, positions,
//! velocities, snapshots, masses, secular stability, climate forcing and collisions.
//!
//! Mutation only through `apply_*`, which return a new system plus the events written.

use super::catalog;
use super::collision::{giant_radius_km, rocky_radius_km, CollisionOutcome, Regime};
use super::consts::{AU_KM, DEG, G_SI, MU_SUN, TWO_PI, YEAR_S};
use super::kepler::{position_raw, state_raw, Elements};
use super::secular::{self, ClimateForcing, CyclePeriods, ObliquityResonance, SecularInput, SecularModel, Spin};
use super::units::{Au, AuVec, BodyId, BodyKind, BodyRef, Kg, Km, Yr};
use crate::domains;
use crate::error::{number, positive, AstroError, AstroResult};
use crate::stars::HostStar;
use crate::util::{v3, wrap_2pi, Complex};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::{F64Bits, Key128, Stream};

/// Current schema of a saved system (schema 1 also loads).
pub const SCHEMA: u32 = 2;
pub const MAX_GENERATION_ATTEMPTS: u32 = 64;
/// Mutual Hill radii between neighbouring home moons.
pub const MOON_MIN_HILL_SPACING: f64 = 8.0;
/// Outer limit of stable satellites, fraction of the planet's Hill radius.
pub const MOON_MAX_HILL_FRACTION: f64 = 0.4;
/// Above this e the linear theory is no longer a usable estimate.
pub const SECULAR_E_LIMIT: f64 = 0.3;
/// Margin between orbits at the secular maximum of e, mutual Hill radii.
pub const SECULAR_HILL_MARGIN: f64 = 2.0;
/// JPL linear series are used near J2000 and blended into secular theory between these |t|.
pub const BLEND_START_YR: f64 = 100.0;
pub const BLEND_END_YR: f64 = 300.0;
/// \[NEW\] (p2 7.9) a planet is barycentric when its moons exceed this fraction of its mass.
pub const BARYCENTER_MASS_FRACTION: f64 = 1e-4;

/// The central star as the orbits model sees it. Generated systems take it from `stars`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Star {
    /// Current mass (dynamics), Msun.
    pub mass_msun: f64,
    pub radius_km: f64,
    pub luminosity_lsun: f64,
    /// \[NEW\] Effective temperature at the epoch, K (None for the schema-1 Solar record).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teff_k: Option<f64>,
    /// \[NEW\] Age at the system epoch t = 0, yr.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_yr: Option<f64>,
    /// \[NEW\] The evolving host star of `stars` (single source of truth for luminosity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostStar>,
    /// \[NEW\] Cosmic time of the system epoch t = 0, yr.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch_cosmic_yr: Option<f64>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanetKind {
    Rocky,
    Giant,
}

/// JPL linear rates per year (Solar only).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinearRates {
    /// AU/yr.
    pub a: f64,
    pub e: f64,
    /// deg/yr.
    pub i: f64,
    pub varpi: f64,
    pub node: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Planet {
    pub name: String,
    pub kind: PlanetKind,
    pub mass_msun: f64,
    pub mass_kg: f64,
    pub radius_km: f64,
    pub a_au: f64,
    pub e: f64,
    pub i_deg: f64,
    /// Mean longitude at the epoch.
    pub l_deg: f64,
    pub varpi_deg: f64,
    pub node_deg: f64,
    /// Mean-longitude rate, deg/yr.
    pub n_deg_yr: f64,
    #[serde(default)]
    pub rates_per_yr: Option<LinearRates>,
    /// Elements refer to the planet + moons barycentre.
    #[serde(default)]
    pub barycenter: bool,
    /// \[NEW\] (p2 7.12) mean-motion correction measured against an N-body integration, deg/yr
    /// (see [`StarSystem::with_mean_motion_calibration`]). Added to every mean longitude.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub n_calibration_deg_yr: f64,
}

fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moon {
    pub name: String,
    pub parent: String,
    pub a_km: f64,
    pub e: f64,
    /// To the ecliptic.
    pub i_deg: f64,
    pub l_deg: f64,
    pub varpi_deg: f64,
    pub node_deg: f64,
    pub mass_kg: f64,
    pub radius_km: f64,
    #[serde(default)]
    pub varpi_rate_deg_yr: f64,
    #[serde(default)]
    pub node_rate_deg_yr: f64,
    /// None: Kepler from parent + moon mass.
    #[serde(default)]
    pub n_deg_yr: Option<f64>,
    /// None: exists forever; Some(t): exists for t >= born (also its phase epoch).
    #[serde(default)]
    pub born_yr: Option<f64>,
    /// Catalogue phases are conventional, not ephemeris.
    #[serde(default)]
    pub phase_nominal: bool,
    /// \[NEW\] Tidal migration hook (set by clock_tides), km/yr.
    #[serde(default)]
    pub a_dot_km_per_yr: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AsteroidBelt {
    pub a_min: f64,
    pub a_max: f64,
    /// First giant's a, for Kirkwood gaps.
    pub giant_a: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Belts {
    pub asteroid: AsteroidBelt,
    pub home_a: f64,
}

fn one() -> f64 {
    1.0
}

/// One entry of the system's append-only, sorted event log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrbitEvent {
    /// 12 hex chars; the impactor record gets "{id}-i".
    pub id: String,
    pub t_yr: f64,
    pub target: String,
    pub regime: Regime,
    /// Mass of the body after all events on it up to this one, kg.
    pub mass_after_kg: f64,
    /// \[NEW\] (p2 7.4) relative mass change of this event; masses chain as products.
    #[serde(default = "one")]
    pub mass_factor: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_moon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ring_mass_kg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destroyed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact_on: Option<String>,
}

/// \[NEW\] A catalogue small body removed from the world (it hit something), from t on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmallBodyRemoval {
    pub id: String,
    pub t_yr: f64,
}

/// A planetary system (p2 2.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarSystem {
    pub schema: u32,
    /// Hex key of the system's RNG stream; None for the Solar System.
    #[serde(default)]
    pub seed: Option<String>,
    pub name: String,
    pub star: Star,
    /// Sorted by a ascending.
    pub planets: Vec<Planet>,
    /// Original moons first, impact-born after, sorted by (born_yr, name).
    pub moons: Vec<Moon>,
    pub home: String,
    pub spin: Spin,
    pub belts: Belts,
    /// Sorted by (t_yr, target, id).
    #[serde(default)]
    pub events: Vec<OrbitEvent>,
    /// Secular model of the epoch (valid until the first planet-changing event).
    pub secular: SecularModel,
    /// \[NEW\] (p2 8) one model per epoch segment after planet-changing events, by epoch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<SecularModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_attempt: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_secular: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_small_bodies: Vec<SmallBodyRemoval>,
}

/// Detail of an element query: fine = secular theory (+ JPL blend), coarse = frozen epoch shape.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    Fine,
    Coarse,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotBody {
    pub xyz_au: [f64; 3],
    pub detail: Detail,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub t_yr: f64,
    pub focus: String,
    pub bodies: BTreeMap<String, SnapshotBody>,
}

fn check_time(t: f64) -> AstroResult<f64> {
    number("t_yr", t)
}

/// Hex text of a 128-bit key (the `seed` field of a system).
pub fn key_to_hex(k: Key128) -> String {
    k.to_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_to_key(s: &str) -> Option<Key128> {
    if s.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(Key128::from_bytes(out))
}

/// The Solar System of the catalogue (p2 3.5), secular frequencies replaced by La2004.
pub fn solar_system() -> StarSystem {
    let planets: Vec<Planet> = catalog::PLANETS
        .iter()
        .map(|row| {
            let el = row.elements;
            let r = row.rates_per_century;
            Planet {
                name: row.name.to_string(),
                kind: if row.rocky { PlanetKind::Rocky } else { PlanetKind::Giant },
                mass_msun: 1.0 / row.inverse_mass,
                mass_kg: row.mass_kg,
                radius_km: row.radius_km,
                a_au: el[0],
                e: el[1],
                i_deg: el[2],
                l_deg: el[3],
                varpi_deg: el[4],
                node_deg: el[5],
                n_deg_yr: r[3] / 100.0,
                rates_per_yr: Some(LinearRates { a: r[0] / 100.0, e: r[1] / 100.0, i: r[2] / 100.0, varpi: r[4] / 100.0, node: r[5] / 100.0 }),
                barycenter: row.name == "Earth",
                n_calibration_deg_yr: 0.0,
            }
        })
        .collect();
    let moons = catalog::MOONS
        .iter()
        .map(|row| {
            let (mut inc, mut node) = (row.i_deg, row.node_deg);
            let pole = catalog::pole_of(row.parent);
            if let Some((ra, dec)) = pole {
                (inc, node) = catalog::equator_to_ecliptic(ra, dec, inc, node);
            }
            Moon {
                name: row.name.to_string(),
                parent: row.parent.to_string(),
                a_km: row.a_km,
                e: row.e,
                i_deg: inc,
                l_deg: row.l_deg,
                varpi_deg: row.varpi_deg,
                node_deg: node,
                mass_kg: row.mass_kg,
                radius_km: row.radius_km,
                varpi_rate_deg_yr: row.varpi_rate,
                node_rate_deg_yr: row.node_rate,
                n_deg_yr: row.n_deg_yr,
                born_yr: None,
                phase_nominal: pole.is_some(),
                a_dot_km_per_yr: 0.0,
            }
        })
        .collect();
    let secular = SecularModel::build(&secular_inputs(&planets), 1.0, Some((&catalog::LASKAR_G, &catalog::LASKAR_S)), 0.0);
    StarSystem {
        schema: SCHEMA,
        seed: None,
        name: "Solar".to_string(),
        star: Star { mass_msun: 1.0, radius_km: 695_700.0, luminosity_lsun: 1.0, teff_k: Some(5772.0), age_yr: Some(4.57e9), host: None, epoch_cosmic_yr: None },
        planets,
        moons,
        home: "Earth".to_string(),
        spin: Spin {
            planet: "Earth".to_string(),
            obliquity_deg: catalog::EARTH_OBLIQUITY_DEG,
            precession_arcsec_yr: catalog::EARTH_PRECESSION_ARCSEC_YR,
            pole_longitude_deg: 90.0,
            rotation_h: catalog::EARTH_ROTATION_H,
        },
        belts: default_belts(2.06, 3.27, 5.2029, 1.0),
        events: Vec::new(),
        secular,
        segments: Vec::new(),
        generation_attempt: None,
        stable_secular: None,
        removed_small_bodies: Vec::new(),
    }
}

/// Default belts of a system: asteroid belt between `inner` and `outer` AU, giant at `giant_a`, home at `home_a`.
pub fn default_belts(inner: f64, outer: f64, giant_a: f64, home_a: f64) -> Belts {
    Belts { asteroid: AsteroidBelt { a_min: inner, a_max: outer, giant_a }, home_a }
}

/// Secular-theory inputs of a planet list (one row per planet, same order).
pub fn secular_inputs(planets: &[Planet]) -> Vec<SecularInput> {
    planets
        .iter()
        .map(|p| SecularInput { name: p.name.clone(), mass_msun: p.mass_msun, a_au: p.a_au, e: p.e, i_deg: p.i_deg, varpi_deg: p.varpi_deg, node_deg: p.node_deg })
        .collect()
}

/// Mutual Hill radius of two neighbouring orbits.
pub fn mutual_hill(a1: f64, m1_msun: f64, a2: f64, m2_msun: f64, star_mass: f64) -> f64 {
    0.5 * (a1 + a2) * math::cbrt((m1_msun + m2_msun) / (3.0 * star_mass))
}

fn smoothstep_weight(t: f64) -> f64 {
    let at = t.abs();
    if at >= BLEND_END_YR {
        0.0
    } else if at > BLEND_START_YR {
        let x = (at - BLEND_START_YR) / (BLEND_END_YR - BLEND_START_YR);
        1.0 - x * x * (3.0 - 2.0 * x)
    } else {
        1.0
    }
}

impl StarSystem {
    /// The RNG stream of this system (Solar: a fixed stream).
    pub fn stream(&self) -> Stream {
        match self.seed.as_deref().and_then(hex_to_key) {
            Some(k) => Stream::from_key(k),
            None => Stream::root(WorldSeed(0)).domain(domains::ORBITS_SOLAR),
        }
    }

    pub fn planet_index(&self, name: &str) -> AstroResult<usize> {
        self.planets.iter().position(|p| p.name == name).ok_or_else(|| AstroError::UnknownBody(name.to_string()))
    }

    pub fn planet(&self, name: &str) -> AstroResult<&Planet> {
        Ok(&self.planets[self.planet_index(name)?])
    }

    pub fn moon(&self, name: &str) -> Option<&Moon> {
        self.moons.iter().find(|m| m.name == name)
    }

    /// The secular model that governs t (the last segment with epoch <= t, else the epoch model).
    pub fn secular_at(&self, t_yr: f64) -> &SecularModel {
        self.segments.iter().rev().find(|s| s.epoch_yr <= t_yr).unwrap_or(&self.secular)
    }

    /// Mass factor product of events on `name` with t_event <= t.
    fn mass_factor(&self, name: &str, t_yr: f64) -> f64 {
        self.events.iter().filter(|e| e.target == name && e.t_yr <= t_yr).map(|e| e.mass_factor).product()
    }

    /// \[NEW\] Whether the body exists at t (born, not destroyed).
    pub fn alive(&self, name: &str, t_yr: f64) -> bool {
        if let Some(m) = self.moon(name) {
            if m.born_yr.is_some_and(|b| t_yr < b) {
                return false;
            }
        } else if self.planet_index(name).is_err() {
            return false;
        }
        self.mass_factor(name, t_yr) > 0.0
    }

    /// Mass at t with every event up to t, kg; 0 before a moon's birth or after destruction (p2 7.10).
    pub fn mass_at(&self, name: &str, t_yr: f64) -> AstroResult<f64> {
        let base = match self.moon(name) {
            Some(m) => {
                if m.born_yr.is_some_and(|b| t_yr < b) {
                    return Ok(0.0);
                }
                m.mass_kg
            }
            None => self.planet(name)?.mass_kg,
        };
        Ok(base * self.mass_factor(name, t_yr))
    }

    /// \[NEW\] Radius at t: rocky bodies and moons scale with m^(1/3), giants follow the one giant law.
    pub fn radius_at(&self, name: &str, t_yr: f64) -> AstroResult<f64> {
        let (r0, m0, giant) = match self.moon(name) {
            Some(m) => (m.radius_km, m.mass_kg, false),
            None => {
                let p = self.planet(name)?;
                (p.radius_km, p.mass_kg, p.kind == PlanetKind::Giant)
            }
        };
        let m = self.mass_at(name, t_yr)?;
        if m <= 0.0 {
            return Ok(0.0);
        }
        Ok(if giant { r0 * giant_radius_km(m) / giant_radius_km(m0) } else { r0 * math::cbrt(m / m0) })
    }

    /// Mean elements of a planet at t (p2 3.8).
    pub fn planet_elements(&self, name: &str, t_yr: f64, detail: Detail) -> AstroResult<Elements> {
        let t = check_time(t_yr)?;
        let p = self.planet(name)?;
        if !self.alive(name, t) {
            return Err(AstroError::BadParam("planet destroyed before t"));
        }
        let mut a = p.a_au;
        let l = (p.l_deg + p.n_deg_yr * t) * DEG + self.lambda_offset(p, t);
        let (e, inc, varpi, node) = match detail {
            Detail::Coarse => (p.e, p.i_deg.abs() * DEG, p.varpi_deg * DEG, p.node_deg * DEG),
            Detail::Fine => {
                let model = self.secular_at(t);
                let idx = model.names.iter().position(|n| n == name).ok_or(AstroError::BadParam("planet missing from the secular segment"))?;
                let (mut z, mut zeta) = model.state(idx, t);
                // The JPL series describe the undisturbed Solar System only.
                if let (Some(r), true) = (p.rates_per_yr, model.epoch_yr == 0.0 && self.segments.iter().all(|s| s.epoch_yr > t)) {
                    a += r.a * t.clamp(-BLEND_END_YR, BLEND_END_YR);
                    let w = smoothstep_weight(t);
                    if w > 0.0 {
                        let e_l = p.e + r.e * t;
                        let i_l = (p.i_deg + r.i * t) * DEG;
                        let z_l = Complex::from_polar(e_l, (p.varpi_deg + r.varpi * t) * DEG);
                        let zeta_l = Complex::from_polar(math::sin(i_l / 2.0), (p.node_deg + r.node * t) * DEG);
                        z = z_l.scale(w) + z.scale(1.0 - w);
                        zeta = zeta_l.scale(w) + zeta.scale(1.0 - w);
                    }
                }
                (z.abs().min(0.95), 2.0 * math::asin(zeta.abs().min(1.0)), math::atan2(z.im, z.re), math::atan2(zeta.im, zeta.re))
            }
        };
        // p2 7.13: M wrapped.
        Ok(Elements { a, e, inc, node, argp: varpi - node, mean_anomaly: wrap_2pi(l - varpi), varpi })
    }

    /// \[NEW\] (p2 7.12) Mean-longitude correction accumulated from the epoch to t, rad: the
    /// N-body calibration of the planet plus, for planets without observed (JPL) rates, the
    /// integral of the secular d(epsilon)/dt of the segment in force at each instant (so L(t)
    /// stays continuous across collisions).
    pub fn lambda_offset(&self, p: &Planet, t: f64) -> f64 {
        let cal = p.n_calibration_deg_yr * DEG * t;
        if p.rates_per_yr.is_some() || t == 0.0 {
            return cal;
        }
        let rate = |tau: f64| -> f64 {
            let m = self.secular_at(tau);
            m.names.iter().position(|n| *n == p.name).and_then(|i| m.dn_rad_yr.get(i)).copied().unwrap_or(0.0)
        };
        let (lo, hi, sign) = if t > 0.0 { (0.0, t, 1.0) } else { (t, 0.0, -1.0) };
        let mut cur = lo;
        let mut total = 0.0;
        for s in &self.segments {
            if s.epoch_yr > lo && s.epoch_yr < hi && s.epoch_yr > cur {
                total += rate(cur) * (s.epoch_yr - cur);
                cur = s.epoch_yr;
            }
        }
        total += rate(cur) * (hi - cur);
        cal + sign * total
    }

    /// \[NEW\] Mean motion of a planet's mean longitude at t, rad/yr (catalogue/Kepler n plus
    /// the secular and calibrated corrections).
    pub fn mean_motion_rad_yr(&self, name: &str, t_yr: f64) -> AstroResult<f64> {
        let p = self.planet(name)?;
        let mut n = (p.n_deg_yr + p.n_calibration_deg_yr) * DEG;
        if p.rates_per_yr.is_none() {
            let m = self.secular_at(t_yr);
            n += m.names.iter().position(|x| *x == p.name).and_then(|i| m.dn_rad_yr.get(i)).copied().unwrap_or(0.0);
        }
        Ok(n)
    }

    /// \[NEW\] (p2 7.12) Feed an N-body mean-motion calibration back into the analytic model.
    ///
    /// `scales` are the initial a-scales of [`calibrate_mean_motions`](super::nbody) (feature
    /// "nbody"): an unscaled N-body run drifts against the model at d(lambda)/dt = (3/2) n (scale - 1)
    /// (inverse of scale *= 1 + (2/3) slope / n, p2 3.18), so that rate is added to the planet's
    /// mean longitude. A scale that is not finite and > 0 is an error, as in `NBodyOpts::a_scale`.
    /// Pure: returns a new system.
    pub fn with_mean_motion_calibration(&self, scales: &BTreeMap<String, f64>) -> AstroResult<StarSystem> {
        let mut new = self.clone();
        for (name, &scale) in scales {
            let n = self.mean_motion_rad_yr(name, 0.0)?;
            let scale = positive("a_scale", scale)?;
            let i = new.planet_index(name)?;
            new.planets[i].n_calibration_deg_yr += 1.5 * n * (scale - 1.0) / DEG;
        }
        new.check_finite()?;
        Ok(new)
    }

    fn moon_rate_rad(&self, m: &Moon) -> AstroResult<f64> {
        Ok(match m.n_deg_yr {
            Some(n) => n * DEG,
            None => {
                let parent = self.planet(&m.parent)?;
                let a_m = m.a_km * 1000.0;
                let gm = G_SI * (parent.mass_kg + m.mass_kg);
                YEAR_S * math::sqrt(gm / (a_m * a_m * a_m))
            }
        })
    }

    /// Moon position (and velocity) relative to its planet, AU and AU/yr (p2 3.9).
    pub fn moon_relative_state(&self, m: &Moon, t_yr: f64) -> AstroResult<super::kepler::StateVec> {
        let n = self.moon_rate_rad(m)?;
        let dt = t_yr - m.born_yr.unwrap_or(0.0);
        let a_au = (m.a_km + m.a_dot_km_per_yr * dt).max(1e-3) / AU_KM;
        let l = m.l_deg * DEG + n * dt;
        let varpi = (m.varpi_deg + m.varpi_rate_deg_yr * dt) * DEG;
        let node = (m.node_deg + m.node_rate_deg_yr * dt) * DEG;
        let mu = n * n * a_au * a_au * a_au;
        Ok(state_raw(a_au, m.e, m.i_deg * DEG, node, varpi - node, l - varpi, mu))
    }

    pub fn moon_relative(&self, m: &Moon, t_yr: f64) -> AstroResult<[f64; 3]> {
        let n = self.moon_rate_rad(m)?;
        let dt = t_yr - m.born_yr.unwrap_or(0.0);
        let a_au = (m.a_km + m.a_dot_km_per_yr * dt).max(1e-3) / AU_KM;
        let l = m.l_deg * DEG + n * dt;
        let varpi = (m.varpi_deg + m.varpi_rate_deg_yr * dt) * DEG;
        let node = (m.node_deg + m.node_rate_deg_yr * dt) * DEG;
        Ok(position_raw(a_au, m.e, m.i_deg * DEG, node, varpi - node, l - varpi, 1e-13))
    }

    fn moon_alive_checked<'a>(&'a self, name: &str, t: f64) -> AstroResult<Option<&'a Moon>> {
        match self.moon(name) {
            Some(m) if m.born_yr.is_some_and(|b| t < b) => Err(AstroError::NotYetBorn { name: name.to_string(), t }),
            other => Ok(other),
        }
    }

    /// Heliocentric position, AU, ecliptic J2000.
    pub fn position(&self, name: &str, t_yr: f64, detail: Detail) -> AstroResult<[f64; 3]> {
        let t = check_time(t_yr)?;
        if let Some(m) = self.moon_alive_checked(name, t)? {
            let base = self.position(&m.parent, t, detail)?;
            return Ok(v3::add(base, self.moon_relative(m, t)?));
        }
        let p = self.planet(name)?;
        let el = self.planet_elements(name, t, detail)?;
        let mut x = position_raw(el.a, el.e, el.inc, el.node, el.argp, el.mean_anomaly, 1e-13);
        if p.barycenter {
            for m in self.moons.iter().filter(|m| m.parent == p.name && !m.born_yr.is_some_and(|b| t < b)) {
                let f = m.mass_kg / (p.mass_kg + m.mass_kg);
                x = v3::sub(x, v3::scale(self.moon_relative(m, t)?, f));
            }
        }
        Ok(x)
    }

    /// \[NEW\] Heliocentric velocity, AU/yr: analytic Kepler velocity of the mean orbit (element drift
    /// neglected) plus the moon terms.
    pub fn velocity(&self, name: &str, t_yr: f64) -> AstroResult<[f64; 3]> {
        let t = check_time(t_yr)?;
        if let Some(m) = self.moon_alive_checked(name, t)? {
            return Ok(v3::add(self.velocity(&m.parent, t)?, self.moon_relative_state(m, t)?.v));
        }
        let p = self.planet(name)?;
        let el = self.planet_elements(name, t, Detail::Fine)?;
        let n = self.mean_motion_rad_yr(name, t)?;
        let mu = n * n * el.a * el.a * el.a;
        let mut v = state_raw(el.a, el.e, el.inc, el.node, el.argp, el.mean_anomaly, mu).v;
        if p.barycenter {
            for m in self.moons.iter().filter(|m| m.parent == p.name && !m.born_yr.is_some_and(|b| t < b)) {
                let f = m.mass_kg / (p.mass_kg + m.mass_kg);
                v = v3::sub(v, v3::scale(self.moon_relative_state(m, t)?.v, f));
            }
        }
        Ok(v)
    }

    /// Positions: the focus planet (or the parent of a focus moon) and its moons fine, others coarse.
    pub fn snapshot(&self, t_yr: f64, focus: Option<&str>) -> AstroResult<Snapshot> {
        let focus = focus.unwrap_or(&self.home).to_string();
        let parent = match self.moon(&focus) {
            Some(m) => m.parent.clone(),
            None => self.planet(&focus)?.name.clone(),
        };
        let mut bodies = BTreeMap::new();
        for p in &self.planets {
            if !self.alive(&p.name, t_yr) {
                continue;
            }
            let detail = if p.name == parent { Detail::Fine } else { Detail::Coarse };
            bodies.insert(p.name.clone(), SnapshotBody { xyz_au: self.position(&p.name, t_yr, detail)?, detail });
        }
        for m in self.moons.iter().filter(|m| m.parent == parent && self.alive(&m.name, t_yr)) {
            bodies.insert(m.name.clone(), SnapshotBody { xyz_au: self.position(&m.name, t_yr, Detail::Fine)?, detail: Detail::Fine });
        }
        Ok(Snapshot { t_yr, focus, bodies })
    }

    /// Spacing of planets i and i+1 in mutual Hill radii.
    pub fn hill_spacing(&self, i: usize) -> f64 {
        let (p1, p2) = (&self.planets[i], &self.planets[i + 1]);
        (p2.a_au - p1.a_au) / mutual_hill(p1.a_au, p1.mass_msun, p2.a_au, p2.mass_msun, self.star.mass_msun)
    }

    pub fn secular_e_bounds(&self) -> Vec<f64> {
        self.secular.e_bounds()
    }

    /// No overlap of neighbouring orbits at the secular maximum of e (with a Hill margin).
    pub fn secular_stable(&self) -> bool {
        let b = self.secular_e_bounds();
        if b.iter().any(|&x| x > SECULAR_E_LIMIT) {
            return false;
        }
        let ps = &self.planets;
        (0..ps.len().saturating_sub(1)).all(|i| {
            let hill = mutual_hill(ps[i].a_au, ps[i].mass_msun, ps[i + 1].a_au, ps[i + 1].mass_msun, self.star.mass_msun);
            ps[i].a_au * (1.0 + b[i]) + SECULAR_HILL_MARGIN * hill < ps[i + 1].a_au * (1.0 - b[i + 1])
        })
    }

    /// Obliquity of the spin planet at t, rad, continued across secular segments.
    pub fn obliquity_rad(&self, t_yr: f64) -> AstroResult<f64> {
        let name = &self.spin.planet;
        let mut eps_at = self.spin.obliquity_deg * DEG;
        let mut t_at = 0.0;
        let mut model = &self.secular;
        for seg in self.segments.iter().filter(|s| s.epoch_yr <= t_yr) {
            let idx = model.names.iter().position(|n| n == name).ok_or(AstroError::BadParam("spin planet destroyed"))?;
            eps_at = secular::obliquity_from(model, idx, &self.spin, eps_at, t_at, seg.epoch_yr);
            t_at = seg.epoch_yr;
            model = seg;
        }
        let idx = model.names.iter().position(|n| n == name).ok_or(AstroError::BadParam("spin planet destroyed"))?;
        Ok(secular::obliquity_from(model, idx, &self.spin, eps_at, t_at, t_yr))
    }

    /// Orbital forcing of the ice-age cycles for the spin planet (p2 3.10).
    pub fn climate_forcing(&self, t_yr: f64, latitude_deg: f64, solar_constant: Option<f64>) -> AstroResult<ClimateForcing> {
        let t = check_time(t_yr)?;
        let lat = crate::error::in_range("latitude_deg", latitude_deg, -90.0, 90.0)?;
        let p = self.planet(&self.spin.planet)?;
        let s = match solar_constant {
            Some(s) => crate::error::positive("solar_constant", s)?,
            None => 1361.0 * self.luminosity_at(t) / (p.a_au * p.a_au),
        };
        let model = self.secular_at(t);
        let idx = model.names.iter().position(|n| *n == p.name).ok_or(AstroError::BadParam("spin planet destroyed"))?;
        let (z, _) = model.state(idx, t);
        let eps = self.obliquity_rad(t)?;
        let reliable = secular::obliquity_resonances(model, idx, &self.spin).is_empty();
        Ok(secular::forcing_from(z, eps, &self.spin, t, lat, s, reliable))
    }

    pub fn forcing_series(&self, t0: f64, t1: f64, step: f64, latitude_deg: f64) -> AstroResult<Vec<ClimateForcing>> {
        if !(step > 0.0 && step.is_finite()) {
            return Err(AstroError::BadParam("step must be positive"));
        }
        let span = number("t1", t1)? - number("t0", t0)?;
        let count = (f64::floor(span / step + 1e-9) as i64 + 1).max(0) as usize;
        (0..count).map(|i| self.climate_forcing(t0 + i as f64 * step, latitude_deg, None)).collect()
    }

    pub fn cycle_periods(&self, top: usize) -> AstroResult<CyclePeriods> {
        Ok(secular::cycle_periods(&self.secular, self.planet_index(&self.spin.planet)?, &self.spin, top))
    }

    pub fn obliquity_resonances(&self) -> AstroResult<Vec<ObliquityResonance>> {
        Ok(secular::obliquity_resonances(&self.secular, self.planet_index(&self.spin.planet)?, &self.spin))
    }

    fn event_id(t: f64, target: &str, o: &CollisionOutcome) -> String {
        let h = Stream::root(WorldSeed(0))
            .domain(domains::ORBITS_EVENT_ID)
            .sub((F64Bits(t), target, o.regime.name()))
            .sub((F64Bits(o.largest_mass_kg), F64Bits(o.second_mass_kg), F64Bits(o.new_moon_mass_kg), F64Bits(o.ring_mass_kg)))
            .sub((F64Bits(o.target_mass_after_kg), F64Bits(o.impactor_mass_after_kg)))
            .u64_at(0);
        format!("{h:016x}")[..12].to_string()
    }

    /// Record a collision (p2 3.17, improved per 7.4/7.10): the target's mass changes by the
    /// outcome's ratio of masses (so events chain), destroyed impactors stop existing from t, an
    /// impact-born moon is added, and planet changes start a new secular segment. Pure function.
    pub fn apply_collision(&self, target: &str, outcome: &CollisionOutcome, t_yr: f64, impactor: Option<&str>) -> AstroResult<(StarSystem, Vec<OrbitEvent>)> {
        let t = check_time(t_yr)?;
        if !self.alive(target, t) {
            return Err(AstroError::UnknownBody(target.to_string()));
        }
        if let Some(i) = impactor {
            if i == target || !self.alive(i, t) {
                return Err(AstroError::UnknownBody(i.to_string()));
            }
        }
        let mut new = self.clone();
        // Identical repeats (same time, target and outcome) get an ordinal suffix so a second
        // application is recorded rather than deduplicated away (review fix). The ordinal counts
        // prior identical events, so it does not depend on the order distinct events arrive.
        let base = StarSystem::event_id(t, target, outcome);
        let prefix = format!("{base}~");
        let repeats = self.events.iter().filter(|e| !e.id.ends_with("-i") && (e.id == base || e.id.starts_with(&prefix))).count();
        let id = if repeats == 0 { base } else { format!("{base}~{repeats}") };
        let factor = if outcome.target_mass_before_kg > 0.0 { outcome.target_mass_after_kg / outcome.target_mass_before_kg } else { 1.0 };
        let mut written = Vec::new();
        let mut ev = OrbitEvent {
            id: id.clone(),
            t_yr: t,
            target: target.to_string(),
            regime: outcome.regime,
            mass_after_kg: 0.0,
            mass_factor: factor,
            new_moon: None,
            ring_mass_kg: None,
            destroyed: None,
            impact_on: None,
        };
        if outcome.new_moon_mass_kg > 0.0 {
            let mut r = self.stream().domain(domains::ORBITS_IMPACT_MOON).sub((target, id.as_str())).seq();
            let mass = outcome.new_moon_mass_kg;
            let radius = math::cbrt(3.0 * mass / (4.0 * math::PI * 3300.0)) / 1000.0;
            let name = format!("{target}-impact-{}", &id[..8]);
            let r_target = self.radius_at(target, t)?;
            let a_km = outcome.new_moon_a_km.unwrap_or(3.8 * r_target);
            let (e, i_deg) = (0.05 * r.unit(), 3.0 * r.unit());
            let (l, w, n) = (r.range_f64(0.0, 360.0), r.range_f64(0.0, 360.0), r.range_f64(0.0, 360.0));
            new.moons.push(Moon {
                name: name.clone(),
                parent: target.to_string(),
                a_km,
                e,
                i_deg,
                l_deg: l,
                varpi_deg: w,
                node_deg: n,
                mass_kg: mass,
                radius_km: radius,
                varpi_rate_deg_yr: 0.0,
                node_rate_deg_yr: 0.0,
                n_deg_yr: None,
                born_yr: Some(t),
                phase_nominal: false,
                a_dot_km_per_yr: 0.0,
            });
            ev.new_moon = Some(name);
        }
        if outcome.ring_mass_kg > 0.0 {
            ev.ring_mass_kg = Some(outcome.ring_mass_kg);
        }
        written.push(ev.clone());
        new.events.push(ev);
        if let Some(imp) = impactor {
            let f = if outcome.impactor_mass_before_kg > 0.0 { outcome.impactor_mass_after_kg / outcome.impactor_mass_before_kg } else { 0.0 };
            let ie = OrbitEvent {
                id: format!("{id}-i"),
                t_yr: t,
                target: imp.to_string(),
                regime: outcome.regime,
                mass_after_kg: 0.0,
                mass_factor: f,
                new_moon: None,
                ring_mass_kg: None,
                destroyed: Some(f <= 0.0),
                impact_on: Some(target.to_string()),
            };
            written.push(ie.clone());
            new.events.push(ie);
        }
        new.normalise()?;
        for w in written.iter_mut() {
            if let Some(e) = new.events.iter().find(|e| e.id == w.id) {
                w.mass_after_kg = e.mass_after_kg;
            }
        }
        Ok((new, written))
    }

    /// \[NEW\] Tombstone a catalogue small body from t on (it hit something).
    pub fn remove_small_body(&self, id: &str, t_yr: f64) -> AstroResult<StarSystem> {
        let t = check_time(t_yr)?;
        let mut new = self.clone();
        if let Some(r) = new.removed_small_bodies.iter_mut().find(|r| r.id == id) {
            r.t_yr = r.t_yr.min(t);
        } else {
            new.removed_small_bodies.push(SmallBodyRemoval { id: id.to_string(), t_yr: t });
        }
        new.removed_small_bodies.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(new)
    }

    /// Whether a catalogue small body still exists at t.
    pub fn small_body_alive(&self, id: &str, t_yr: f64) -> bool {
        !self.removed_small_bodies.iter().any(|r| r.id == id && t_yr >= r.t_yr)
    }

    /// Canonical order of events and moons, chained masses, and secular segments rebuilt from
    /// the full event set: the result does not depend on the order events were applied.
    fn normalise(&mut self) -> AstroResult<()> {
        self.events.sort_by(|a, b| a.t_yr.total_cmp(&b.t_yr).then_with(|| a.target.cmp(&b.target)).then_with(|| a.id.cmp(&b.id)));
        self.events.dedup_by(|a, b| a.id == b.id);
        let originals: Vec<Moon> = self.moons.iter().filter(|m| m.born_yr.is_none()).cloned().collect();
        let mut born: Vec<Moon> = self.moons.iter().filter(|m| m.born_yr.is_some()).cloned().collect();
        born.sort_by(|a, b| a.born_yr.unwrap_or(0.0).total_cmp(&b.born_yr.unwrap_or(0.0)).then_with(|| a.name.cmp(&b.name)));
        born.dedup_by(|a, b| a.name == b.name);
        let mut ids: Vec<BodyId> = born.iter().map(|m| StarSystem::born_moon_id(&m.name)).collect();
        ids.sort();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err(AstroError::BadParam("two impact-born moons share a body id"));
        }
        self.moons = originals.into_iter().chain(born).collect();
        let mut running: BTreeMap<String, f64> = BTreeMap::new();
        for i in 0..self.events.len() {
            let name = self.events[i].target.clone();
            let base = match self.moon(&name) {
                Some(m) => m.mass_kg,
                None => self.planet(&name)?.mass_kg,
            };
            let f = running.entry(name).or_insert(1.0);
            *f *= self.events[i].mass_factor;
            self.events[i].mass_after_kg = base * *f;
        }
        // Secular segments: one per distinct time of a planet-changing event.
        let mut times: Vec<f64> = self.events.iter().filter(|e| self.planet_index(&e.target).is_ok()).map(|e| e.t_yr).collect();
        times.dedup();
        self.segments.clear();
        for t in times {
            let mut inputs = Vec::new();
            for p in &self.planets {
                let m = self.mass_at(&p.name, t)?;
                if m <= 0.0 {
                    continue;
                }
                // Elements just before the event, from the model in force then.
                let el = self.planet_elements_before(&p.name, t)?;
                inputs.push(SecularInput {
                    name: p.name.clone(),
                    mass_msun: p.mass_msun * m / p.mass_kg,
                    a_au: el.a,
                    e: el.e,
                    i_deg: el.inc / DEG,
                    varpi_deg: el.varpi / DEG,
                    node_deg: el.node / DEG,
                });
            }
            let ov: (Vec<f64>, Vec<f64>) = match self.secular.override_pair() {
                Some(o) if inputs.len() == self.planets.len() => o,
                _ => (Vec::new(), Vec::new()),
            };
            let over = if ov.0.is_empty() { None } else { Some((ov.0.as_slice(), ov.1.as_slice())) };
            let seg = SecularModel::build(&inputs, self.star.mass_msun, over, t);
            self.segments.push(seg);
        }
        Ok(())
    }

    fn planet_elements_before(&self, name: &str, t: f64) -> AstroResult<Elements> {
        let model = self.segments.iter().rev().find(|s| s.epoch_yr < t).unwrap_or(&self.secular);
        let idx = model.names.iter().position(|n| n == name).ok_or(AstroError::BadParam("planet missing from segment"))?;
        let (z, zeta) = model.state(idx, t);
        let p = self.planet(name)?;
        let varpi = math::atan2(z.im, z.re);
        let node = math::atan2(zeta.im, zeta.re);
        Ok(Elements { a: p.a_au, e: z.abs().min(0.95), inc: 2.0 * math::asin(zeta.abs().min(1.0)), node, argp: varpi - node, mean_anomaly: 0.0, varpi })
    }

    /// JSON text of the system (keys sorted, stable). Refuses NaN/Inf.
    ///
    /// \[NEW\] (p2 8 persistence) Compact form: the derived secular theory is not stored. The
    /// `secular` key holds only `{"derived": true}` plus the frequency override when there is one,
    /// and `segments` are left out. [`StarSystem::from_json`] rebuilds both from the planets and
    /// the events, bit for bit. [`StarSystem::to_json_full`] writes the full model.
    pub fn to_json(&self) -> AstroResult<String> {
        self.check_finite()?;
        let mut v = serde_json::to_value(self).map_err(|e| AstroError::Schema(e.to_string()))?;
        let obj = v.as_object_mut().ok_or_else(|| AstroError::Schema("system is not an object".into()))?;
        obj.remove("segments");
        let mut spec = serde_json::Map::new();
        spec.insert("derived".into(), serde_json::Value::Bool(true));
        if let Some((g, s)) = self.secular.override_pair() {
            spec.insert("override_g_arcsec".into(), serde_json::to_value(g).map_err(|e| AstroError::Schema(e.to_string()))?);
            spec.insert("override_s_arcsec".into(), serde_json::to_value(s).map_err(|e| AstroError::Schema(e.to_string()))?);
        }
        obj.insert("secular".into(), serde_json::Value::Object(spec));
        serde_json::to_string(&v).map_err(|e| AstroError::Schema(e.to_string()))
    }

    /// JSON text with the full derived secular model and segments (field order of the struct).
    pub fn to_json_full(&self) -> AstroResult<String> {
        self.check_finite()?;
        serde_json::to_string(self).map_err(|e| AstroError::Schema(e.to_string()))
    }

    /// Parse a saved system; accepts schema 1 and 2, the compact form of [`StarSystem::to_json`]
    /// and the full form; NaN/Infinity tokens are rejected by the parser.
    pub fn from_json(text: &str) -> AstroResult<StarSystem> {
        let mut v: serde_json::Value = serde_json::from_str(text).map_err(|e| AstroError::Schema(e.to_string()))?;
        let compact = match v.get("secular") {
            Some(serde_json::Value::Object(m)) if m.get("derived") == Some(&serde_json::Value::Bool(true)) => {
                let read = |k: &str| -> AstroResult<Option<Vec<f64>>> {
                    m.get(k).map(|x| serde_json::from_value::<Vec<f64>>(x.clone()).map_err(|e| AstroError::Schema(e.to_string()))).transpose()
                };
                if m.keys().any(|k| !matches!(k.as_str(), "derived" | "override_g_arcsec" | "override_s_arcsec")) {
                    return Err(AstroError::Schema("unknown field in derived secular spec".into()));
                }
                let over = match (read("override_g_arcsec")?, read("override_s_arcsec")?) {
                    (Some(g), Some(s)) => Some((g, s)),
                    (None, None) => None,
                    _ => return Err(AstroError::Schema("secular override needs both g and s".into())),
                };
                Some(over)
            }
            _ => None,
        };
        if compact.is_some() {
            if v.get("segments").is_some() {
                return Err(AstroError::Schema("compact save carries segments".into()));
            }
            let placeholder = serde_json::to_value(SecularModel::build(&[], 1.0, None, 0.0)).map_err(|e| AstroError::Schema(e.to_string()))?;
            if let Some(obj) = v.as_object_mut() {
                obj.insert("secular".into(), placeholder);
            }
        }
        let mut sys: StarSystem = serde_json::from_value(v).map_err(|e| AstroError::Schema(e.to_string()))?;
        if sys.schema != 1 && sys.schema != SCHEMA {
            return Err(AstroError::UnsupportedVersion(sys.schema));
        }
        if let Some(over) = compact {
            let o = over.as_ref().map(|(g, s)| (g.as_slice(), s.as_slice()));
            sys.secular = SecularModel::build(&secular_inputs(&sys.planets), sys.star.mass_msun, o, 0.0);
            sys.segments.clear();
            if !sys.events.is_empty() {
                sys.normalise()?;
            }
            sys.check_finite()?;
            return Ok(sys);
        }
        sys.check_finite()?;
        // Saves from before p2 7.12: derive the mean-longitude corrections from the stored inputs.
        if sys.secular.dn_rad_yr.is_empty() && !sys.planets.is_empty() {
            let alive: Vec<Planet> = sys.planets.clone();
            sys.secular.dn_rad_yr = secular::mean_motion_corrections(&secular_inputs(&alive), sys.star.mass_msun);
            if !sys.events.is_empty() {
                sys.normalise()?;
            }
        }
        Ok(sys)
    }

    fn check_finite(&self) -> AstroResult<()> {
        let mut xs: Vec<f64> = vec![self.star.mass_msun, self.star.radius_km, self.star.luminosity_lsun];
        for p in &self.planets {
            xs.extend([p.mass_msun, p.mass_kg, p.radius_km, p.a_au, p.e, p.i_deg, p.l_deg, p.varpi_deg, p.node_deg, p.n_deg_yr, p.n_calibration_deg_yr]);
        }
        for m in &self.moons {
            xs.extend([m.a_km, m.e, m.i_deg, m.l_deg, m.varpi_deg, m.node_deg, m.mass_kg, m.radius_km, m.varpi_rate_deg_yr, m.node_rate_deg_yr, m.a_dot_km_per_yr]);
            xs.extend(m.n_deg_yr);
            xs.extend(m.born_yr);
        }
        for e in &self.events {
            xs.extend([e.t_yr, e.mass_after_kg, e.mass_factor]);
        }
        for s in std::iter::once(&self.secular).chain(&self.segments) {
            xs.extend(s.g.iter().chain(&s.s).chain(&s.dn_rad_yr).copied());
            for row in s.e_amp.iter().chain(&s.i_amp) {
                xs.extend(row.iter().flat_map(|c| [c.re, c.im]));
            }
        }
        xs.extend([self.spin.obliquity_deg, self.spin.precession_arcsec_yr, self.spin.pole_longitude_deg, self.spin.rotation_h]);
        if xs.iter().all(|x| x.is_finite()) {
            Ok(())
        } else {
            Err(AstroError::Schema("non-finite number in system".into()))
        }
    }

    /// \[NEW\] The same system with only the named planets (and their moons), secular theory
    /// rebuilt by raw Laplace-Lagrange (frequency overrides dropped). For validation runs, e.g. the
    /// giant planets alone; refuses systems with events. The home becomes the first kept planet
    /// when the old home is dropped.
    pub fn subsystem(&self, keep: &[&str]) -> AstroResult<StarSystem> {
        if !self.events.is_empty() {
            return Err(AstroError::BadParam("subsystem of a system with events"));
        }
        for k in keep {
            self.planet(k)?;
        }
        let mut new = self.clone();
        new.planets.retain(|p| keep.contains(&p.name.as_str()));
        if new.planets.is_empty() {
            return Err(AstroError::BadParam("subsystem without planets"));
        }
        new.moons.retain(|m| keep.contains(&m.parent.as_str()));
        if !keep.contains(&self.home.as_str()) {
            new.home = new.planets[0].name.clone();
        }
        new.secular = SecularModel::build(&secular_inputs(&new.planets), new.star.mass_msun, None, 0.0);
        new.segments.clear();
        Ok(new)
    }

    /// Luminosity of the star at t (years from the system epoch), Lsun: from the evolving host star
    /// of `stars` when the system has one, else the stored epoch value.
    pub fn luminosity_at(&self, t_yr: f64) -> f64 {
        match (&self.star.host, self.star.epoch_cosmic_yr) {
            (Some(h), Some(e0)) => h.state_at(e0 + t_yr).map(|s| s.luminosity_lsun).unwrap_or(self.star.luminosity_lsun),
            _ => self.star.luminosity_lsun,
        }
    }

    /// Instantaneous gravitational parameter of a planet's orbit around the star, AU^3/yr^2.
    pub fn mu_planet(&self, name: &str) -> AstroResult<f64> {
        Ok(MU_SUN * (self.star.mass_msun + self.planet(name)?.mass_msun))
    }

    /// Mean motion check helper: period of a planet's mean longitude, yr.
    pub fn planet_period_yr(&self, name: &str) -> AstroResult<f64> {
        Ok(360.0 / self.planet(name)?.n_deg_yr.abs())
    }

    /// Period of a moon around its planet, yr.
    pub fn moon_period_yr(&self, name: &str) -> AstroResult<f64> {
        let m = self.moon(name).ok_or_else(|| AstroError::UnknownBody(name.to_string()))?;
        Ok(TWO_PI / self.moon_rate_rad(m)?)
    }
}

/// \[NEW\] (p2 8) Body handles and typed-unit queries. String lookups stay for the JSON-facing
/// API; these are the API-boundary forms (`BodyId` in, `Au`/`Yr`/`Kg`/`Km` out).
impl StarSystem {
    /// Id of an impact-born moon: a 31-bit keyed hash of its name with the born flag.
    fn born_moon_id(name: &str) -> BodyId {
        let h = Stream::root(WorldSeed(0)).domain(domains::ORBITS_BODY_ID).sub(name).u64_at(0);
        BodyId(BodyId::BORN_FLAG | (h as u32 & !BodyId::BORN_FLAG))
    }

    fn moon_id_at(&self, index: usize) -> BodyId {
        let m = &self.moons[index];
        if m.born_yr.is_some() {
            StarSystem::born_moon_id(&m.name)
        } else {
            // Original moons come first, so the index is their stable place.
            BodyId::original_moon(index)
        }
    }

    /// Id of a body by name (the star answers to the system's name and to "star").
    pub fn body_id(&self, name: &str) -> AstroResult<BodyId> {
        if name == "star" || name == self.name {
            return Ok(BodyId::STAR);
        }
        if let Ok(i) = self.planet_index(name) {
            return Ok(BodyId::planet(i));
        }
        match self.moons.iter().position(|m| m.name == name) {
            Some(i) => Ok(self.moon_id_at(i)),
            None => Err(AstroError::UnknownBody(name.to_string())),
        }
    }

    /// Every body id: the star, planets, then moons (canonical order).
    pub fn body_ids(&self) -> Vec<BodyId> {
        let mut out = vec![BodyId::STAR];
        out.extend((0..self.planets.len()).map(BodyId::planet));
        out.extend((0..self.moons.len()).map(|i| self.moon_id_at(i)));
        out
    }

    /// Resolve an id.
    pub fn body(&self, id: BodyId) -> AstroResult<BodyRef<'_>> {
        let unknown = || AstroError::UnknownBody(id.to_string());
        match id.kind() {
            BodyKind::Star => Ok(BodyRef::Star(&self.star)),
            BodyKind::Planet => self.planets.get(id.0 as usize - 1).map(BodyRef::Planet).ok_or_else(unknown),
            BodyKind::Moon => {
                if id.0 & BodyId::BORN_FLAG != 0 {
                    self.moons.iter().find(|m| m.born_yr.is_some() && StarSystem::born_moon_id(&m.name) == id).map(BodyRef::Moon).ok_or_else(unknown)
                } else {
                    let i = (id.0 - BodyId::MOON_BASE) as usize;
                    self.moons.get(i).filter(|m| m.born_yr.is_none()).map(BodyRef::Moon).ok_or_else(unknown)
                }
            }
        }
    }

    /// Name of a body (the star: the system's name).
    pub fn body_name(&self, id: BodyId) -> AstroResult<&str> {
        Ok(match self.body(id)? {
            BodyRef::Star(_) => self.name.as_str(),
            BodyRef::Planet(p) => p.name.as_str(),
            BodyRef::Moon(m) => m.name.as_str(),
        })
    }

    /// The body a body orbits: planets orbit the star, moons their planet; the star has none.
    pub fn parent_id(&self, id: BodyId) -> AstroResult<Option<BodyId>> {
        Ok(match self.body(id)? {
            BodyRef::Star(_) => None,
            BodyRef::Planet(_) => Some(BodyId::STAR),
            BodyRef::Moon(m) => Some(self.body_id(&m.parent)?),
        })
    }

    /// Moons of a planet (canonical order).
    pub fn moons_of(&self, id: BodyId) -> AstroResult<Vec<BodyId>> {
        let name = self.body_name(id)?.to_string();
        Ok((0..self.moons.len()).filter(|&i| self.moons[i].parent == name).map(|i| self.moon_id_at(i)).collect())
    }

    /// Whether the body exists at t (the star always does).
    pub fn alive_id(&self, id: BodyId, t: Yr) -> bool {
        match self.body_name(id) {
            Ok(_) if id == BodyId::STAR => true,
            Ok(n) => self.alive(n, t.0),
            Err(_) => false,
        }
    }

    /// Mean elements of a planet at t.
    pub fn elements_of(&self, id: BodyId, t: Yr, detail: Detail) -> AstroResult<Elements> {
        match self.body(id)? {
            BodyRef::Planet(p) => self.planet_elements(&p.name, t.0, detail),
            _ => Err(AstroError::BadParam("elements_of: not a planet")),
        }
    }

    /// Heliocentric position (the star sits at the origin), AU.
    pub fn position_of(&self, id: BodyId, t: Yr, detail: Detail) -> AstroResult<AuVec> {
        if id == BodyId::STAR {
            return Ok([Au(0.0); 3]);
        }
        let name = self.body_name(id)?;
        Ok(super::units::au_vec(self.position(name, t.0, detail)?))
    }

    /// Distance between two bodies at t, AU (fine detail).
    pub fn distance_between(&self, a: BodyId, b: BodyId, t: Yr) -> AstroResult<Au> {
        let pa = super::units::raw_vec(self.position_of(a, t, Detail::Fine)?);
        let pb = super::units::raw_vec(self.position_of(b, t, Detail::Fine)?);
        Ok(Au(v3::norm(v3::sub(pa, pb))))
    }

    /// Mass at t (events applied; 0 before birth or after destruction).
    pub fn mass_of(&self, id: BodyId, t: Yr) -> AstroResult<Kg> {
        if id == BodyId::STAR {
            return Ok(Kg(self.star.mass_msun * super::consts::MSUN_KG));
        }
        Ok(Kg(self.mass_at(self.body_name(id)?, t.0)?))
    }

    /// Radius at t.
    pub fn radius_of(&self, id: BodyId, t: Yr) -> AstroResult<Km> {
        if id == BodyId::STAR {
            return Ok(Km(self.star.radius_km));
        }
        Ok(Km(self.radius_at(self.body_name(id)?, t.0)?))
    }

    /// Orbital period around the parent (mean longitude), yr.
    pub fn period_of(&self, id: BodyId) -> AstroResult<Yr> {
        match self.body(id)? {
            BodyRef::Star(_) => Err(AstroError::BadParam("the star has no orbit")),
            BodyRef::Planet(p) => Ok(Yr(self.planet_period_yr(&p.name)?)),
            BodyRef::Moon(m) => Ok(Yr(self.moon_period_yr(&m.name)?)),
        }
    }
}

/// \[NEW\] The world-facing name of the barycentre rule (p2 7.9).
pub fn needs_barycenter(planet_mass_kg: f64, moons_mass_kg: f64) -> bool {
    moons_mass_kg > BARYCENTER_MASS_FRACTION * planet_mass_kg
}

/// Rocky radius law of the generator (km).
pub fn rocky_radius(mass_kg: f64) -> f64 {
    rocky_radius_km(mass_kg)
}
