//! A planetary system as plain data (p2 2.3) and its queries: mean elements, positions,
//! velocities, snapshots, masses, secular stability, climate forcing and collisions.
//!
//! Mutation only through `apply_*`, which return a new system plus the events written.

use super::catalog;
use super::collision::{giant_radius_km, rocky_radius_km, CollisionOutcome, Regime};
use super::consts::{AU_KM, DEG, G_SI, MU_SUN, TWO_PI, YEAR_S};
use super::formation::Birth;
use super::kepler::{position_raw, state_raw, Elements};
use super::secular::{
    self, ClimateForcing, CyclePeriods, ObliquityResonance, SecularInput, SecularModel, Spin,
};
use super::units::{Au, AuVec, BodyId, BodyKind, BodyRef, Kg, Km, Yr};
use crate::domains;
use crate::error::{number, positive, AstroError, AstroResult};
use crate::stars::{HostStar, Partner};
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
/// Above this e, added to its own by the others, the linear theory is no longer a usable estimate.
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
    /// \[NEW\] The second star. When the planets circle both, `mass_msun` and `luminosity_lsun` are those of the pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner: Option<Partner>,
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
    /// \[NEW\] What it got at its birth from the disk; None for the bodies of a catalogue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birth: Option<Birth>,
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
                kind: if row.rocky {
                    PlanetKind::Rocky
                } else {
                    PlanetKind::Giant
                },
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
                rates_per_yr: Some(LinearRates {
                    a: r[0] / 100.0,
                    e: r[1] / 100.0,
                    i: r[2] / 100.0,
                    varpi: r[4] / 100.0,
                    node: r[5] / 100.0,
                }),
                barycenter: row.name == "Earth",
                n_calibration_deg_yr: 0.0,
                birth: None,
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
    let secular = SecularModel::build(
        &secular_inputs(&planets),
        1.0,
        Some((&catalog::LASKAR_G, &catalog::LASKAR_S)),
        0.0,
    );
    StarSystem {
        schema: SCHEMA,
        seed: None,
        name: "Solar".to_string(),
        star: Star {
            mass_msun: 1.0,
            radius_km: 695_700.0,
            luminosity_lsun: 1.0,
            teff_k: Some(5772.0),
            age_yr: Some(4.57e9),
            host: None,
            epoch_cosmic_yr: None,
            partner: None,
        },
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
    Belts {
        asteroid: AsteroidBelt {
            a_min: inner,
            a_max: outer,
            giant_a,
        },
        home_a,
    }
}

/// Secular-theory inputs of a planet list (one row per planet, same order).
pub fn secular_inputs(planets: &[Planet]) -> Vec<SecularInput> {
    planets
        .iter()
        .map(|p| SecularInput {
            name: p.name.clone(),
            mass_msun: p.mass_msun,
            a_au: p.a_au,
            e: p.e,
            i_deg: p.i_deg,
            varpi_deg: p.varpi_deg,
            node_deg: p.node_deg,
        })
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
        self.planets
            .iter()
            .position(|p| p.name == name)
            .ok_or_else(|| AstroError::UnknownBody(name.to_string()))
    }

    pub fn planet(&self, name: &str) -> AstroResult<&Planet> {
        Ok(&self.planets[self.planet_index(name)?])
    }

    pub fn moon(&self, name: &str) -> Option<&Moon> {
        self.moons.iter().find(|m| m.name == name)
    }

    /// The secular model that governs t (the last segment with epoch <= t, else the epoch model).
    pub fn secular_at(&self, t_yr: f64) -> &SecularModel {
        self.segments
            .iter()
            .rev()
            .find(|s| s.epoch_yr <= t_yr)
            .unwrap_or(&self.secular)
    }

    /// Mass factor product of events on `name` with t_event <= t.
    fn mass_factor(&self, name: &str, t_yr: f64) -> f64 {
        self.events
            .iter()
            .filter(|e| e.target == name && e.t_yr <= t_yr)
            .map(|e| e.mass_factor)
            .product()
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
        Ok(if giant {
            r0 * giant_radius_km(m) / giant_radius_km(m0)
        } else {
            r0 * math::cbrt(m / m0)
        })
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
            Detail::Coarse => (
                p.e,
                p.i_deg.abs() * DEG,
                p.varpi_deg * DEG,
                p.node_deg * DEG,
            ),
            Detail::Fine => {
                let model = self.secular_at(t);
                let idx =
                    model
                        .names
                        .iter()
                        .position(|n| n == name)
                        .ok_or(AstroError::BadParam(
                            "planet missing from the secular segment",
                        ))?;
                let (mut z, mut zeta) = model.state(idx, t);
                // The JPL series describe the undisturbed Solar System only.
                if let (Some(r), true) = (
                    p.rates_per_yr,
                    model.epoch_yr == 0.0 && self.segments.iter().all(|s| s.epoch_yr > t),
                ) {
                    a += r.a * t.clamp(-BLEND_END_YR, BLEND_END_YR);
                    let w = smoothstep_weight(t);
                    if w > 0.0 {
                        let e_l = p.e + r.e * t;
                        let i_l = (p.i_deg + r.i * t) * DEG;
                        let z_l = Complex::from_polar(e_l, (p.varpi_deg + r.varpi * t) * DEG);
                        let zeta_l = Complex::from_polar(
                            math::sin(i_l / 2.0),
                            (p.node_deg + r.node * t) * DEG,
                        );
                        z = z_l.scale(w) + z.scale(1.0 - w);
                        zeta = zeta_l.scale(w) + zeta.scale(1.0 - w);
                    }
                }
                (
                    z.abs().min(0.95),
                    2.0 * math::asin(zeta.abs().min(1.0)),
                    math::atan2(z.im, z.re),
                    math::atan2(zeta.im, zeta.re),
                )
            }
        };
        // p2 7.13: M wrapped.
        Ok(Elements {
            a,
            e,
            inc,
            node,
            argp: varpi - node,
            mean_anomaly: wrap_2pi(l - varpi),
            varpi,
        })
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
            m.names
                .iter()
                .position(|n| *n == p.name)
                .and_then(|i| m.dn_rad_yr.get(i))
                .copied()
                .unwrap_or(0.0)
        };
        let (lo, hi, sign) = if t > 0.0 {
            (0.0, t, 1.0)
        } else {
            (t, 0.0, -1.0)
        };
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
}

mod motion;

mod events_and_bodies;
pub use events_and_bodies::*;
