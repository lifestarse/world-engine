//! The planet system: spin, moon fate judge, tidal lock (p3 2.2-2.3, 3.2-3.4).
//!
//! `build_system` turns a small star/planet/moons description plus a keyed RNG stream into an immutable
//! `PlanetSystem`. Everything downstream (sky, tides, calendar, weather adapter) is a pure function of it.

use crate::astro;
use crate::consts::*;
use crate::error::{fin, invalid, within, SkyError, SkyResult};
use crate::sky::BodyVec;
use serde::{Deserialize, Serialize};
use we_core::math::{self, PI, TAU};
use we_core::rng::{Domain, F64Bits, Stream};

/// RNG domain of seeded system defaults (perihelion, moon angles).
pub const SYSTEM_DOMAIN: Domain = Domain("sky.system");

// ------------------------------------------------------------------------------------------ input spec

/// Spin-orbit lock mode (p3 2.2): Auto locks when the lock time is shorter than the age.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockMode {
    #[default]
    Auto,
    Forced,
    Disabled,
}

/// Star of the system, solar units. The mass is required; without the others L = M^3.5, R = M^0.8.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct StarSpec {
    /// Required, [0.08, 20] solar masses.
    pub mass_sun: Option<f64>,
    /// [1e-5, 1e6] solar luminosities.
    pub luminosity_sun: Option<f64>,
    /// [0.05, 30] solar radii.
    pub radius_sun: Option<f64>,
}

/// The planet (p3 2.2), Earth units. A field marked required is an error when absent; any other `None`
/// means the documented default.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PlanetSpec {
    /// Required, [1e-4, 30].
    pub mass_earth: Option<f64>,
    /// mass^0.27, [0.03, 4].
    pub radius_earth: Option<f64>,
    /// Required, [0.005, 100].
    pub a_au: Option<f64>,
    /// Required, [0, 0.9].
    pub eccentricity: Option<f64>,
    /// Required, [0, 180] (above 90 = retrograde spin).
    pub obliquity_deg: Option<f64>,
    /// Sidereal rotation period, hours; required, [0.5, 1e7].
    pub rotation_h: Option<f64>,
    /// Required, [0, 14].
    pub age_gyr: Option<f64>,
    /// Longitude of periapsis, degrees; seeded 2 pi u("perihelion") when absent; [-360, 720].
    pub perihelion_deg: Option<f64>,
    pub lock: LockMode,
    /// Present k2/Q: Earth reference 0.024, [1e-5, 0.3].
    pub k2_over_q: Option<f64>,
    /// Geological-mean k2/Q: k2q/3, [1e-6, 0.3].
    pub k2_over_q_long: Option<f64>,
    /// Earth reference 0.69, [0.1, 1.0].
    pub love_gamma: Option<f64>,
    /// Earth reference 0.33, [0.05, 0.4].
    pub moi_factor: Option<f64>,
    /// Earth reference 0.567, [0, 5]; 0 without air.
    pub refraction_deg: Option<f64>,
    /// Mean depth of the ocean, m; required (at least 1 on a dry planet), [1, 2e5].
    pub ocean_depth_m: Option<f64>,
    /// [NEW] (p3 8): moons migrate secularly with t (a(t) closed form); off keeps them frozen.
    #[serde(skip_serializing_if = "core::ops::Not::not")]
    pub secular_moons: bool,
    /// [NEW] What makes the lights of the night around its poles; None without air.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aurora: Option<crate::aurora::Glow>,
}

/// One requested moon (p3 2.2). `distance_km` wins over `dist_r`; one of them is required.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MoonSpec {
    /// Required, [1e-12, 1.0]: moon mass / planet mass.
    pub mass_ratio: f64,
    /// Semi-major axis in km, [1, 1e9].
    pub distance_km: Option<f64>,
    /// Semi-major axis in planet radii, [0.1, 1e6].
    pub dist_r: Option<f64>,
    /// 0.05 u("moon_e", q, a), [0, 0.5].
    pub eccentricity: Option<f64>,
    /// 6 u("moon_i", q, a) degrees, [0, 180].
    pub inclination_deg: Option<f64>,
    /// 3300, [300, 9000].
    pub density_kg_m3: Option<f64>,
    /// Mean anomaly at t = 0, degrees, seeded; [-720, 720].
    pub phase_deg: Option<f64>,
    /// Ascending node at t = 0, degrees, seeded; [-720, 720].
    pub node_deg: Option<f64>,
    /// Argument of periapsis, degrees, seeded; [-720, 720].
    pub argp_deg: Option<f64>,
    /// [NEW] (p3 8): geometric albedo, 0.12 by default, [0.01, 1].
    pub albedo: Option<f64>,
}

/// \[NEW\] The second star of a pair, solar units, and its orbit. `StarSpec` then holds the mass the planet circles (that of both when
/// they are `near`) and the light it gets from both together, as from one star in the middle of its orbit.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CompanionSpec {
    /// [0.005, 20].
    pub mass_sun: f64,
    /// Its own light, [0, 1e6].
    pub luminosity_sun: f64,
    /// [0.005, 30].
    pub radius_sun: f64,
    pub separation_au: f64,
    /// [0, 0.9].
    pub eccentricity: f64,
    /// The planet circles both stars; otherwise only the first, and this one stands outside.
    pub near: bool,
    /// Tilt of the pair's orbit to that of the planet, degrees; seeded, [0, 180].
    pub tilt_deg: Option<f64>,
}

/// Star, planet and moons.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SystemSpec {
    pub star: StarSpec,
    /// [NEW] The second star of a pair.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub companion: Option<CompanionSpec>,
    pub planet: PlanetSpec,
    pub moons: Vec<MoonSpec>,
}

impl SystemSpec {
    /// \[NEW\] The orbit of the planet stays clear of both stars of the pair (always so with one star).
    pub fn clear_of_companion(&self) -> bool {
        let Some(c) = &self.companion else {
            return true;
        };
        let (Some(pull), Some(a)) = (self.star.mass_sun, self.planet.a_au) else {
            return false;
        };
        let e = self.planet.eccentricity.unwrap_or(0.0);
        if c.near {
            // The lighter star swings out farther.
            let arm = (c.mass_sun / pull).max(1.0 - c.mass_sun / pull);
            c.mass_sun < pull && c.separation_au * (1.0 + c.eccentricity) * arm < a * (1.0 - e)
        } else {
            a * (1.0 + e) < c.separation_au * (1.0 - c.eccentricity)
        }
    }
}

/// The Sun/Earth/Moon reference system of p3 6: the one named Earth preset of the sky.
pub fn earth_spec() -> SystemSpec {
    SystemSpec {
        star: StarSpec {
            mass_sun: Some(1.0),
            luminosity_sun: Some(1.0),
            radius_sun: Some(1.0),
        },
        companion: None,
        planet: PlanetSpec {
            mass_earth: Some(1.0),
            radius_earth: Some(1.0),
            a_au: Some(1.000_001_02),
            eccentricity: Some(0.0167),
            obliquity_deg: Some(23.44),
            rotation_h: Some(23.934_469_6),
            age_gyr: Some(4.54),
            perihelion_deg: Some(283.0),
            lock: LockMode::Disabled,
            refraction_deg: Some(DEFAULT_REFRACTION_DEG),
            ocean_depth_m: Some(4000.0),
            ..PlanetSpec::default()
        },
        moons: vec![MoonSpec {
            mass_ratio: 0.0123,
            dist_r: Some(60.34),
            eccentricity: Some(0.0549),
            inclination_deg: Some(5.145),
            density_kg_m3: Some(3344.0),
            ..MoonSpec::default()
        }],
    }
}

// ------------------------------------------------------------------------------------------ built system

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Star {
    pub mass_kg: f64,
    pub luminosity_w: f64,
    pub radius_m: f64,
}

/// \[NEW\] The second star of a pair and the orbit of the two about each other, seen as the way from the first star to the second.
/// The luminosities are those of this sky: over the years both together give the planet just the light of `Star::luminosity_w`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Companion {
    pub near: bool,
    pub mass_kg: f64,
    pub radius_m: f64,
    pub luminosity_w: f64,
    /// Light of the first star.
    pub first_luminosity_w: f64,
    /// Share of the light of the years that is the second star's.
    pub light_share: f64,
    /// Share of the separation at which the first star stands from the middle of the planet's orbit; the second has the rest.
    pub first_arm: f64,
    pub a_m: f64,
    pub e: f64,
    pub n: f64,
    pub period_s: f64,
    pub m0: f64,
    pub argp: f64,
    pub node: f64,
    pub tilt_rad: f64,
}

impl Companion {
    /// The way from the first star to the second at a mean anomaly, planet-orbit plane, m.
    pub fn apart(&self, mean_anomaly: f64) -> [f64; 3] {
        let (nu, ra) = astro::kepler(mean_anomaly, self.e);
        astro::on_orbit(self.a_m * ra, nu + self.argp, self.node, self.tilt_rad)
    }

    /// The two stars, seen from the planet, when the middle of its orbit is at `middle`.
    pub fn stars(&self, middle: [f64; 3], mean_anomaly: f64) -> [[f64; 3]; 2] {
        let d = self.apart(mean_anomaly);
        let first = astro::sub(middle, astro::scale(d, self.first_arm));
        [first, [first[0] + d[0], first[1] + d[1], first[2] + d[2]]]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Planet {
    pub mass_kg: f64,
    pub radius_m: f64,
    /// G M / R^2, m/s^2.
    pub gravity: f64,
    pub rho: f64,
    pub inertia: f64,
    pub age_s: f64,
    pub k2_over_q: f64,
    pub k2_over_q_long: f64,
    pub love_gamma: f64,
    pub refraction_deg: f64,
    /// 0 after a star lock.
    pub obliquity_rad: f64,
    pub j2: f64,
    pub laplace_radius_m: f64,
    pub ocean_depth_m: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Orbit {
    pub a_m: f64,
    pub e: f64,
    /// Mean motion, rad/s.
    pub n: f64,
    /// Sidereal year, s.
    pub period_s: f64,
    /// Longitude of periapsis, rad.
    pub varpi: f64,
    /// Mean anomaly at t = 0 (= -varpi: mean longitude 0 at t = 0).
    pub m0: f64,
}

impl Orbit {
    /// What the planet circles, seen from it at a mean anomaly, planet-orbit plane (p3 3.5).
    pub fn star_at(&self, mean_anomaly: f64) -> BodyVec {
        let (nu, ra) = astro::kepler(mean_anomaly, self.e);
        let lam = nu + self.varpi;
        let r = self.a_m * ra;
        BodyVec {
            x: r * math::cos(lam),
            y: r * math::sin(lam),
            z: 0.0,
            r,
            lon: lam,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spin {
    /// Sidereal spin rate after any lock, rad/s.
    pub omega: f64,
    /// pi if a solar day exists, else 0 (t = 0 is local midnight at lon 0).
    pub theta0: f64,
    /// +1, or -1 for retrograde spin (cos obliquity < -1e-12).
    pub sgn: f64,
    /// omega - sgn n, snapped to 0 when tiny.
    pub omega_solar: f64,
    pub solar_day_s: Option<f64>,
    pub sidereal_s: f64,
    pub star_locked: bool,
    pub resonance: Option<f64>,
    pub moon_locked_index: Option<usize>,
    pub star_lock_time_gyr: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoonStatus {
    Stable,
    Synchronous,
    Migrated,
    ReachesDualSync,
    Decaying,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoonPlane {
    /// Inside the Laplace radius or mutually locked: precesses about the planet's equator.
    Equator,
    /// Outside: precesses about the planet's orbital plane.
    Orbit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moon {
    /// Input position (stable id across drops).
    pub index: usize,
    pub mass_ratio: f64,
    pub a_m: f64,
    pub dist_r: f64,
    pub requested_dist_r: f64,
    pub status: MoonStatus,
    pub lifetime_gyr: Option<f64>,
    /// The moon is gone for t > falls_at_s.
    pub falls_at_s: Option<f64>,
    pub eccentricity: f64,
    pub inclination_rad: f64,
    /// Signed mean motion: -n_abs for inclination above 90 degrees.
    pub n: f64,
    pub n_abs: f64,
    pub period_s: f64,
    pub m0: f64,
    pub node0: f64,
    pub argp: f64,
    pub node_rate: f64,
    pub plane: MoonPlane,
    pub eps_ref: f64,
    pub spin_sgn: f64,
    /// Signed motion in the planet-orbit plane.
    pub n_ecl: f64,
    pub density_kg_m3: f64,
    /// [NEW] (p3 7.13): radius from mass and density.
    pub radius_m: f64,
    /// [NEW] (p3 8): geometric albedo.
    pub albedo: f64,
    /// [NEW] (p3 8 secular a(t)): d(a^6.5)/dt, signed (+ outward, - inward, 0 frozen).
    pub secular_b: f64,
    /// Roche limit of this moon, m.
    pub roche_m: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropReason {
    TooMassive,
    InsideRoche,
    OutsideHill,
    TidalDecay,
    MigratedPastHill,
    MutualInstability,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DroppedMoon {
    pub index: usize,
    pub mass_ratio: f64,
    pub requested_dist_r: f64,
    pub reason: DropReason,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemFlag {
    ObliquityDampedByLock,
    LockExpectedButDisabled,
    PeriapsisCloseToStar,
    NearBreakupRotation,
    MutualLockOrbitCircularized,
}

/// The immutable built system. Store `spec` and `seed` in saves; everything else re-derives.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetSystem {
    pub version: u32,
    pub seed: Stream,
    pub spec: SystemSpec,
    /// What the planet circles: with a companion its light is that of both stars, its mass that of all it circles, its radius
    /// that of the first.
    pub star: Star,
    /// [NEW] The second star of a pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion: Option<Companion>,
    pub planet: Planet,
    pub orbit: Orbit,
    pub spin: Spin,
    /// Survivors sorted by (a_m, index).
    pub moons: Vec<Moon>,
    /// Sorted by index.
    pub dropped_moons: Vec<DroppedMoon>,
    pub flags: Vec<SystemFlag>,
    /// [NEW] secular moon evolution on.
    pub secular_moons: bool,
}

impl PlanetSystem {
    pub fn moon(&self, index: usize) -> SkyResult<&Moon> {
        self.moons
            .iter()
            .find(|m| m.index == index)
            .ok_or(SkyError::UnknownMoon(index))
    }
    pub fn year_s(&self) -> f64 {
        self.orbit.period_s
    }
    /// Main moon: max by (mass_ratio, -a_m) (p3 3.3 step 10).
    pub fn main_moon(&self) -> Option<&Moon> {
        self.moons.iter().max_by(|a, b| {
            a.mass_ratio
                .total_cmp(&b.mass_ratio)
                .then(b.a_m.total_cmp(&a.a_m))
                .then(b.index.cmp(&a.index))
        })
    }
    /// Star flux at the planet's mean distance, W/m^2.
    pub fn mean_flux_w_m2(&self) -> f64 {
        self.star.luminosity_w / (4.0 * PI * self.orbit.a_m * self.orbit.a_m)
    }
    /// The moon is fallen (gone) at t.
    pub fn moon_fallen(&self, m: &Moon, t_s: f64) -> bool {
        m.falls_at_s.is_some_and(|f| t_s > f)
    }
    /// Semi-major axis of a moon at t: frozen, or the [NEW] secular closed form (a^6.5 linear in t),
    /// floored at the Roche limit.
    pub fn moon_a_at(&self, m: &Moon, t_s: f64) -> f64 {
        if !self.secular_moons || m.secular_b == 0.0 {
            return m.a_m;
        }
        let x = math::powf(m.a_m, 6.5) + m.secular_b * t_s;
        let floor = math::powf(m.roche_m, 6.5);
        math::powf(x.max(floor), 2.0 / 13.0)
    }
    /// Mean anomaly advance of a moon since t = 0: n_abs t, or the closed-form integral of n(a(t)) when
    /// secular evolution is on (n ~ a^-1.5 = (c + s t)^(-3/13)).
    pub fn moon_mean_advance(&self, m: &Moon, t_s: f64) -> f64 {
        if !self.secular_moons || m.secular_b == 0.0 {
            return crate::astro::angle_mod(m.n_abs, t_s);
        }
        let c = math::powf(m.a_m, 6.5);
        let s = m.secular_b;
        let floor = math::powf(m.roche_m, 6.5);
        let k = math::sqrt(G * self.planet.mass_kg * (1.0 + m.mass_ratio));
        // t at which a reaches the Roche floor (inward only); beyond it n is frozen at the floor value.
        let t_floor = if s < 0.0 {
            (floor - c) / s
        } else {
            f64::INFINITY
        };
        let tt = t_s.min(t_floor);
        let integral = k * 13.0 / (10.0 * s)
            * (math::powf((c + s * tt).max(floor), 10.0 / 13.0) - math::powf(c, 10.0 / 13.0));
        let rest = if t_s > tt {
            k * math::powf(floor, -3.0 / 13.0) * (t_s - tt)
        } else {
            0.0
        };
        (integral + rest) % TAU
    }
}

/// Serialize the system (canonical field order of serde).
pub fn system_to_json(sys: &PlanetSystem) -> String {
    serde_json::to_string(sys).unwrap_or_default()
}

/// Parse a system and check its version.
pub fn system_from_json(s: &str) -> SkyResult<PlanetSystem> {
    let sys: PlanetSystem = serde_json::from_str(s).map_err(|_| SkyError::SystemState("parse"))?;
    if sys.version != SYSTEM_VERSION {
        return Err(SkyError::SystemState("version"));
    }
    Ok(sys)
}

// ------------------------------------------------------------------------------------------ helpers (p3 3.4)

/// Roche limit k R (rho_p/rho_m)^(1/3), k = 1.26 rigid / 2.44 fluid.
pub fn roche_limit_m(r_planet: f64, rho_planet: f64, rho_moon: f64, rigid: bool) -> f64 {
    let k = if rigid { 1.26 } else { 2.44 };
    k * r_planet * math::cbrt(rho_planet / rho_moon)
}

/// Hill radius a(1-e)(m/(3M*))^(1/3).
pub fn hill_radius_m(a: f64, e: f64, m: f64, m_star: f64) -> f64 {
    a * (1.0 - e) * math::cbrt(m / (3.0 * m_star))
}

/// Hill-stable limit of a moon orbit (Domingos, Winter & Yokoyama 2006). Note: no (1-e) in rH.
pub fn hill_stable_limit_m(a: f64, e: f64, m: f64, m_star: f64, e_moon: f64, retro: bool) -> f64 {
    let rh = a * math::cbrt(m / (3.0 * m_star));
    if retro {
        (0.9309 * rh * (1.0 - 1.0764 * e - 0.9812 * e_moon)).max(0.0)
    } else {
        (0.4895 * rh * (1.0 - 1.0305 * e - 0.2738 * e_moon)).max(0.0)
    }
}

/// Synchronous orbit radius (G m (1+q)/omega^2)^(1/3).
pub fn sync_radius_m(m: f64, q: f64, omega: f64) -> f64 {
    math::cbrt(G * m * (1.0 + q) / (omega * omega))
}

/// Mean motion sqrt(G m (1+q)/a^3).
pub fn mean_motion(m: f64, q: f64, a: f64) -> f64 {
    math::sqrt(G * m * (1.0 + q) / (a * a * a))
}

/// Constant-Q tidal migration |da/dt| = 3 k q (R/a)^5 n a (Goldreich 1966).
pub fn migration_rate_m_s(a: f64, m: f64, q: f64, r: f64, k: f64) -> f64 {
    3.0 * k * q * math::powi(r / a, 5) * mean_motion(m, q, a) * a
}

/// B with d(a^6.5)/dt = B.
pub fn migration_b(m: f64, q: f64, r: f64, k: f64) -> f64 {
    6.5 * 3.0 * k * q * math::powi(r, 5) * math::sqrt(G * m * (1.0 + q))
}

/// Time to migrate between a1 and a2.
pub fn migration_time_s(a1: f64, a2: f64, m: f64, q: f64, r: f64, k: f64) -> f64 {
    (math::powf(a2, 6.5) - math::powf(a1, 6.5)).abs() / migration_b(m, q, r, k)
}

/// Distance after migrating outward from a0 for t seconds.
pub fn migrated_distance_m(a0: f64, t: f64, m: f64, q: f64, r: f64, k: f64) -> f64 {
    math::powf(
        math::powf(a0, 6.5) + migration_b(m, q, r, k) * t,
        2.0 / 13.0,
    )
}

/// Tidal torque 1.5 k G M_pert^2 R^5 / d^6.
pub fn tidal_torque(k: f64, m_pert: f64, r: f64, d: f64) -> f64 {
    1.5 * k * G * m_pert * m_pert * math::powi(r, 5) / math::powi(d, 6)
}

/// Outer root of the dual-synchronous state from angular momentum conservation; None = Darwin unstable.
pub fn dual_sync_radius_m(m: f64, q: f64, inertia: f64, omega: f64, a: f64) -> Option<f64> {
    let mt = m * (1.0 + q);
    let mu = m * q / (1.0 + q);
    let s = math::sqrt(G * mt);
    let l = inertia * omega + mu * s * math::sqrt(a);
    let f = |x: f64| inertia * s / math::powf(x, 1.5) + mu * s * math::sqrt(x) - l;
    let xc = math::sqrt(3.0 * inertia / mu);
    if f(xc) > 0.0 {
        return None;
    }
    let mut lo = xc;
    let mut hi = 2.0 * xc.max(a);
    for _ in 0..200 {
        if f(hi) > 0.0 {
            break;
        }
        hi *= 2.0;
    }
    for _ in 0..100 {
        let mid = 0.5 * (lo + hi);
        if f(mid) > 0.0 {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some(0.5 * (lo + hi))
}

/// Hut (1981) pseudo-synchronous spin-orbit ratio, banker's rounding to halves (p3 3.2).
pub fn spin_orbit_ratio(e: f64) -> f64 {
    let e2 = e * e;
    let top = 1.0 + 7.5 * e2 + 5.625 * e2 * e2 + 0.3125 * e2 * e2 * e2;
    let bot = (1.0 + 3.0 * e2 + 0.375 * e2 * e2) * math::powf(1.0 - e2, 1.5);
    (math::round_half_even(2.0 * top / bot) / 2.0).max(1.0)
}

/// Hydrostatic J2 = k2_fluid / 3 * omega^2 R^3 / (G m).
pub fn hydrostatic_j2(m: f64, r: f64, omega: f64) -> f64 {
    FLUID_K2 / 3.0 * omega * omega * r * r * r / (G * m)
}

/// Laplace radius (Tremaine, Touma & Namouni 2009): (J2 R^2 a^3 (1-e^2)^1.5 m/M*)^(1/5).
pub fn laplace_radius_m(j2: f64, r: f64, a: f64, e: f64, m: f64, m_star: f64) -> f64 {
    math::powf(
        j2 * r * r * a * a * a * math::powf(1.0 - e * e, 1.5) * m / m_star,
        0.2,
    )
}

// ------------------------------------------------------------------------------------------ the fate judge

/// Context of the moon judge.
#[derive(Clone, Debug)]
struct Ctx {
    m: f64,
    r: f64,
    rho: f64,
    inertia: f64,
    a: f64,
    e: f64,
    m_star: f64,
    age_s: f64,
    k: f64,
    star_locked: bool,
    spin_sgn: f64,
}

/// A moon spec with every default resolved (angles in radians, a in metres).
#[derive(Clone, Debug)]
struct Resolved {
    index: usize,
    q: f64,
    a: f64,
    requested_dist_r: f64,
    e: f64,
    incl: f64,
    incl_deg: f64,
    density: f64,
    m0: f64,
    node0: f64,
    argp: f64,
    albedo: f64,
}

#[derive(Clone, Debug)]
struct Verdict {
    a: f64,
    status: MoonStatus,
    reason: Option<DropReason>,
    lifetime_gyr: Option<f64>,
    roche: f64,
    retrograde: bool,
}

fn moon_radius(q: f64, m: f64, density: f64) -> f64 {
    math::cbrt(3.0 * q * m / (4.0 * PI * density))
}

/// Moon radius from mass ratio, planet mass and density (p6 3.17): R = (3 q M / (4 pi rho))^(1/3).
pub fn moon_radius_m(mass_ratio: f64, planet_mass_kg: f64, density_kg_m3: f64) -> SkyResult<f64> {
    let q = fin(mass_ratio, "mass_ratio")?;
    let mp = fin(planet_mass_kg, "planet_mass_kg")?;
    let rho = fin(density_kg_m3, "density_kg_m3")?;
    if q <= 0.0 || mp <= 0.0 || rho <= 0.0 {
        return Err(invalid(
            "moon_radius_m",
            "mass and density must be positive",
        ));
    }
    Ok(moon_radius(q, mp, rho))
}

fn is_retrograde(ctx: &Ctx, s: &Resolved, a: f64, omega: f64) -> bool {
    let rev = s.incl_deg > 90.0;
    let j2 = hydrostatic_j2(ctx.m, ctx.r, omega);
    let in_eq = a < laplace_radius_m(j2, ctx.r, ctx.a, ctx.e, ctx.m, ctx.m_star);
    if in_eq {
        rev
    } else {
        rev ^ (ctx.spin_sgn < 0.0)
    }
}

fn judge(
    ctx: &Ctx,
    s: &Resolved,
    a_in: f64,
    omega: f64,
    sync_ok: bool,
    can_spin_up: bool,
) -> Verdict {
    let q = s.q;
    let mut v = Verdict {
        a: a_in,
        status: MoonStatus::Stable,
        reason: None,
        lifetime_gyr: None,
        roche: 0.0,
        retrograde: false,
    };
    if q > MAX_MOON_RATIO {
        v.reason = Some(DropReason::TooMassive);
        return v;
    }
    let r_moon = moon_radius(q, ctx.m, s.density);
    let roche = roche_limit_m(ctx.r, ctx.rho, s.density, r_moon < RIGID_MOON_RADIUS_M);
    v.roche = roche;
    let mut a = a_in;
    if a < roche {
        v.reason = Some(DropReason::InsideRoche);
        return v;
    }
    let retro = is_retrograde(ctx, s, a, omega);
    v.retrograde = retro;
    let limit = hill_stable_limit_m(ctx.a, ctx.e, ctx.m, ctx.m_star, s.e, retro);
    if a > limit {
        v.reason = Some(DropReason::OutsideHill);
        return v;
    }
    let a_sync = sync_radius_m(ctx.m, q, omega);
    if sync_ok && !retro && (a / a_sync - 1.0).abs() <= SYNC_TOLERANCE {
        v.status = MoonStatus::Synchronous;
        return v;
    }
    let b = migration_b(ctx.m, q, ctx.r, ctx.k);
    if can_spin_up && !retro && a < a_sync && q > SMALL_MOON_RATIO && !ctx.star_locked {
        if let Some(a_ds) = dual_sync_radius_m(ctx.m, q, ctx.inertia, omega, a) {
            if roche <= a_ds && a_ds < a {
                if migration_time_s(a, a_ds, ctx.m, q, ctx.r, ctx.k) < ctx.age_s {
                    v.a = a_ds;
                    v.status = MoonStatus::ReachesDualSync;
                    return v;
                }
                if ctx.age_s > 0.0 {
                    a = math::powf(math::powf(a, 6.5) - b * ctx.age_s, 2.0 / 13.0);
                    v.a = a;
                    v.status = MoonStatus::Migrated;
                }
                return v;
            }
        }
    }
    if retro || a < a_sync {
        let life = migration_time_s(a, roche, ctx.m, q, ctx.r, ctx.k);
        v.lifetime_gyr = Some(life / GYR_S);
        if life < ctx.age_s {
            if q <= SMALL_MOON_RATIO {
                v.status = MoonStatus::Decaying;
            } else {
                v.reason = Some(DropReason::TidalDecay);
            }
        }
        return v;
    }
    if q > SMALL_MOON_RATIO {
        let mut a_min = migrated_distance_m(roche, ctx.age_s, ctx.m, q, ctx.r, ctx.k);
        if let Some(a_ds) = dual_sync_radius_m(ctx.m, q, ctx.inertia, omega, a) {
            a_min = a_min.min(a_ds);
        }
        if a < a_min {
            if a_min > limit {
                v.reason = Some(DropReason::MigratedPastHill);
                return v;
            }
            v.a = a_min;
            v.status = MoonStatus::Migrated;
        }
    }
    v
}

fn canonical_cmp(x: &Resolved, y: &Resolved) -> core::cmp::Ordering {
    (-x.q)
        .total_cmp(&-y.q)
        .then(x.a.total_cmp(&y.a))
        .then(x.e.total_cmp(&y.e))
        .then(x.incl_deg.total_cmp(&y.incl_deg))
        .then(x.density.total_cmp(&y.density))
        .then(x.m0.total_cmp(&y.m0))
        .then(x.node0.total_cmp(&y.node0))
        .then(x.argp.total_cmp(&y.argp))
        .then(x.index.cmp(&y.index))
}

struct Assessed {
    kept: Vec<(Resolved, Verdict)>,
    dropped: Vec<DroppedMoon>,
    omega: f64,
    locked_to: Option<usize>,
}

fn assess_moons(ctx: &Ctx, specs: &[Resolved], omega0: f64) -> Assessed {
    let mut order: Vec<Resolved> = specs.to_vec();
    order.sort_by(canonical_cmp);
    let mut omega = omega0;
    let mut locked_to = None;
    if !ctx.star_locked {
        for s in order.iter_mut() {
            if s.q <= SMALL_MOON_RATIO {
                break;
            }
            let v = judge(ctx, s, s.a, omega, true, true);
            if v.reason.is_some() || v.retrograde {
                continue;
            }
            let a = v.a;
            let mut a_ds = None;
            if v.status == MoonStatus::ReachesDualSync {
                a_ds = Some(a);
            } else if a >= sync_radius_m(ctx.m, s.q, omega) * (1.0 - SYNC_TOLERANCE) {
                let n_m = mean_motion(ctx.m, s.q, a);
                let torque = tidal_torque(ctx.k, ctx.m * s.q, ctx.r, a);
                if ctx.inertia * (omega - n_m).abs() / torque < ctx.age_s {
                    a_ds = dual_sync_radius_m(ctx.m, s.q, ctx.inertia, omega, a);
                    if let Some(x) = a_ds {
                        if x > hill_stable_limit_m(ctx.a, ctx.e, ctx.m, ctx.m_star, s.e, false) {
                            a_ds = None;
                        }
                    }
                }
            }
            if let Some(x) = a_ds {
                omega = mean_motion(ctx.m, s.q, x);
                s.a = x;
                locked_to = Some(s.index);
                break;
            }
        }
    }
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    for s in &order {
        let v = judge(
            ctx,
            s,
            s.a,
            omega,
            Some(s.index) == locked_to,
            locked_to.is_none(),
        );
        if let Some(reason) = v.reason {
            dropped.push(DroppedMoon {
                index: s.index,
                mass_ratio: s.q,
                requested_dist_r: s.requested_dist_r,
                reason,
            });
        } else {
            kept.push((s.clone(), v));
        }
    }
    let significant = kept
        .iter()
        .filter(|(s, _)| s.q > NEGLIGIBLE_MOON_RATIO)
        .count();
    let gap = if significant <= 2 {
        PAIR_GAP_HILL
    } else {
        MULTI_GAP_HILL
    };
    let mut accepted: Vec<(Resolved, Verdict)> = Vec::new();
    for (s, v) in kept {
        let clash = accepted.iter().any(|(s2, v2)| {
            let rh = math::cbrt((s.q + s2.q) / 3.0) * (v.a + v2.a) / 2.0;
            (v.a - v2.a).abs() < gap * rh
        });
        if clash {
            dropped.push(DroppedMoon {
                index: s.index,
                mass_ratio: s.q,
                requested_dist_r: s.requested_dist_r,
                reason: DropReason::MutualInstability,
            });
        } else {
            accepted.push((s, v));
        }
    }
    accepted.sort_by(|x, y| x.1.a.total_cmp(&y.1.a).then(x.0.index.cmp(&y.0.index)));
    dropped.sort_by_key(|d| d.index);
    Assessed {
        kept: accepted,
        dropped,
        omega,
        locked_to,
    }
}

// ------------------------------------------------------------------------------------------ build

fn opt_within(
    x: Option<f64>,
    default: f64,
    lo: f64,
    hi: f64,
    field: &'static str,
) -> SkyResult<f64> {
    match x {
        Some(v) => within(v, lo, hi, field),
        None => Ok(default),
    }
}

/// A value only the planet knows: a spec without it is an error, not an Earth.
fn required(x: Option<f64>, lo: f64, hi: f64, field: &'static str) -> SkyResult<f64> {
    within(x.ok_or_else(|| invalid(field, "required"))?, lo, hi, field)
}

/// \[A\] Typical tilt of a pair to the planets that gathered in the same disk, degrees (planets around both stars lie within a few
/// degrees of them; Li, Holman & Tao 2016), and the separation from which the two know nothing of each other's disk, AU (Hale 1994).
const PAIR_TILT_DEG: f64 = 1.5;
const PAIR_LEVEL_AU: f64 = 40.0;
/// Points of an orbit in the mean of its light.
const LIGHT_POINTS: usize = 64;

/// The second star of the pair in the sky of a planet. The light the planet was given is split between the two so that its mean over
/// the years stays: a star that comes nearer and goes farther gives more than one that stays in the middle.
fn build_companion(
    spec: &SystemSpec,
    star: &Star,
    orbit: &Orbit,
    rng: Stream,
) -> SkyResult<Option<Companion>> {
    let Some(c) = &spec.companion else {
        return Ok(None);
    };
    let mass_kg = within(c.mass_sun, 0.005, 20.0, "companion.mass_sun")? * M_SUN;
    let own_w = within(c.luminosity_sun, 0.0, 1e6, "companion.luminosity_sun")? * L_SUN;
    let radius_m = within(c.radius_sun, 0.005, 30.0, "companion.radius_sun")? * R_SUN;
    let a_m = within(c.separation_au, 1e-3, 1e6, "companion.separation_au")? * AU;
    let e = within(c.eccentricity, 0.0, 0.9, "companion.eccentricity")?;
    if !spec.clear_of_companion() {
        return Err(invalid(
            "companion.separation_au",
            "the planet crosses the way of a star",
        ));
    }
    let tilt = rng.unit("companion_tilt");
    let tilt_deg = match c.tilt_deg {
        Some(d) => within(d, 0.0, 180.0, "companion.tilt_deg")?,
        None if c.near || c.separation_au < PAIR_LEVEL_AU => {
            PAIR_TILT_DEG * math::sqrt(-2.0 * math::ln(1.0 - tilt))
        }
        None => math::to_deg(math::acos(1.0 - 2.0 * tilt)),
    };
    let both_kg = if c.near {
        star.mass_kg
    } else {
        star.mass_kg + mass_kg
    };
    let n = math::sqrt(G * both_kg / (a_m * a_m * a_m));
    let mut out = Companion {
        near: c.near,
        mass_kg,
        radius_m,
        luminosity_w: own_w,
        first_luminosity_w: 0.0,
        light_share: 0.0,
        first_arm: if c.near { mass_kg / both_kg } else { 0.0 },
        a_m,
        e,
        n,
        period_s: TAU / n,
        m0: TAU * rng.unit("companion_M"),
        argp: TAU * rng.unit("companion_argp"),
        node: TAU * rng.unit("companion_node"),
        tilt_rad: math::to_rad(tilt_deg),
    };
    // Means of 1/r^2 over both orbits: for the middle, the first star, the second.
    let turn = |i: usize| TAU * (i as f64 + 0.5) / LIGHT_POINTS as f64;
    let near = |v: [f64; 3]| 1.0 / astro::dot(v, v);
    let (mut middle, mut stars) = (0.0, [0.0; 2]);
    for i in 0..LIGHT_POINTS {
        let at = orbit.star_at(turn(i)).xyz();
        middle += near(at);
        for j in 0..LIGHT_POINTS {
            let two = out.stars(at, turn(j));
            stars[0] += near(two[0]) / LIGHT_POINTS as f64;
            stars[1] += near(two[1]) / LIGHT_POINTS as f64;
        }
    }
    let given = star.luminosity_w * middle;
    // Around both, the light given is the plain sum of the two; around one, that sum already knows how far the second stands.
    let first_w = if c.near {
        star.luminosity_w - own_w
    } else {
        (given - own_w * stars[1]) / middle
    };
    if !(first_w > 0.0) {
        return Err(invalid(
            "companion.luminosity_sun",
            "more light than both stars give",
        ));
    }
    let k = given / (first_w * stars[0] + own_w * stars[1]);
    out.first_luminosity_w = k * first_w;
    out.luminosity_w = k * own_w;
    out.light_share = out.luminosity_w * stars[1] / given;
    Ok(Some(out))
}

/// Build the system (p3 3.3; order matters). `seed` is the system stream; seeded defaults draw from
/// `seed.domain(SYSTEM_DOMAIN)` keyed by content (q, a), so moon input order never matters.
pub fn build_system(spec: &SystemSpec, seed: Stream) -> SkyResult<PlanetSystem> {
    let rng = seed.domain(SYSTEM_DOMAIN);
    let st = &spec.star;
    let mass_sun = required(st.mass_sun, 0.08, 20.0, "star.mass_sun")?;
    let lum_sun = opt_within(
        st.luminosity_sun,
        math::powf(mass_sun, 3.5),
        1e-5,
        1e6,
        "star.luminosity_sun",
    )?;
    let rad_sun = opt_within(
        st.radius_sun,
        math::powf(mass_sun, 0.8),
        0.05,
        30.0,
        "star.radius_sun",
    )?;
    let p = &spec.planet;
    let mass_e = required(p.mass_earth, 1e-4, 30.0, "planet.mass_earth")?;
    let rad_e = opt_within(
        p.radius_earth,
        math::powf(mass_e, 0.27),
        0.03,
        4.0,
        "planet.radius_earth",
    )?;
    let a_au = required(p.a_au, 0.005, 100.0, "planet.a_au")?;
    let e = required(p.eccentricity, 0.0, 0.9, "planet.eccentricity")?;
    let mut obliquity_deg = required(p.obliquity_deg, 0.0, 180.0, "planet.obliquity_deg")?;
    let rotation_h = required(p.rotation_h, 0.5, 1e7, "planet.rotation_h")?;
    let age_gyr = required(p.age_gyr, 0.0, 14.0, "planet.age_gyr")?;
    let k2q = opt_within(
        p.k2_over_q,
        DEFAULT_K2_OVER_Q,
        1e-5,
        0.3,
        "planet.k2_over_q",
    )?;
    let k2q_long = opt_within(
        p.k2_over_q_long,
        k2q * LONG_TERM_FACTOR,
        1e-6,
        0.3,
        "planet.k2_over_q_long",
    )?;
    let gamma = opt_within(p.love_gamma, LOVE_GAMMA, 0.1, 1.0, "planet.love_gamma")?;
    let moi = opt_within(p.moi_factor, MOI_FACTOR, 0.05, 0.4, "planet.moi_factor")?;
    let refraction = opt_within(
        p.refraction_deg,
        DEFAULT_REFRACTION_DEG,
        0.0,
        5.0,
        "planet.refraction_deg",
    )?;
    let ocean = required(p.ocean_depth_m, 1.0, 2e5, "planet.ocean_depth_m")?;
    let star_kg = mass_sun * M_SUN;
    let m = mass_e * M_EARTH;
    let r = rad_e * R_EARTH;
    let a = a_au * AU;
    let rho = m / (4.0 / 3.0 * PI * r * r * r);
    let inertia = moi * m * r * r;
    let r_star = rad_sun * R_SUN;
    let periapsis = a * (1.0 - e);
    if periapsis < MIN_PERIAPSIS_STAR_RADII * r_star {
        return Err(SkyError::PeriapsisInsideStar);
    }
    let n = math::sqrt(G * (star_kg + m) / (a * a * a));
    let year = TAU / n;
    let varpi = match p.perihelion_deg {
        Some(d) => math::to_rad(within(d, -360.0, 720.0, "planet.perihelion_deg")?),
        None => TAU * rng.unit("perihelion"),
    };
    let age_s = age_gyr * GYR_S;
    let mut flags = Vec::new();
    // Spin (step 4).
    let mut omega = TAU / (rotation_h * 3600.0);
    let ratio = spin_orbit_ratio(e);
    let star_torque = tidal_torque(k2q_long, star_kg, r, a);
    let lock_time = inertia * (omega - ratio * n).abs() / star_torque;
    let star_locked = p.lock == LockMode::Forced || (p.lock == LockMode::Auto && lock_time < age_s);
    if star_locked {
        omega = ratio * n;
        if obliquity_deg > 0.0 {
            obliquity_deg = 0.0;
            flags.push(SystemFlag::ObliquityDampedByLock);
        }
    } else if p.lock == LockMode::Disabled && lock_time < age_s {
        flags.push(SystemFlag::LockExpectedButDisabled);
    }
    if periapsis < CLOSE_PERIAPSIS_STAR_RADII * r_star {
        flags.push(SystemFlag::PeriapsisCloseToStar);
    }
    let eps = math::to_rad(obliquity_deg);
    let sgn = if math::cos(eps) >= -1e-12 { 1.0 } else { -1.0 };
    // Moons (step 5).
    let mut resolved = Vec::with_capacity(spec.moons.len());
    for (index, ms) in spec.moons.iter().enumerate() {
        let q = within(ms.mass_ratio, 1e-12, 1.0, "moon.mass_ratio")?;
        let (a_m, dist_r) = match (ms.distance_km, ms.dist_r) {
            (Some(km), _) => {
                let km = within(km, 1.0, 1e9, "moon.distance_km")?;
                (km * 1000.0, km * 1000.0 / r)
            }
            (None, Some(dr)) => {
                let dr = within(dr, 0.1, 1e6, "moon.dist_r")?;
                (dr * r, dr)
            }
            (None, None) => return Err(invalid("moon.distance", "required")),
        };
        let key = |label: &'static str| rng.unit((label, F64Bits(q), F64Bits(a_m)));
        let e_m = opt_within(
            ms.eccentricity,
            0.05 * key("moon_e"),
            0.0,
            0.5,
            "moon.eccentricity",
        )?;
        let incl_deg = opt_within(
            ms.inclination_deg,
            6.0 * key("moon_i"),
            0.0,
            180.0,
            "moon.inclination_deg",
        )?;
        let density = opt_within(
            ms.density_kg_m3,
            DEFAULT_MOON_DENSITY,
            300.0,
            9000.0,
            "moon.density_kg_m3",
        )?;
        let ang = |x: Option<f64>, label: &'static str, field: &'static str| -> SkyResult<f64> {
            match x {
                Some(d) => Ok(math::to_rad(within(d, -720.0, 720.0, field)?)),
                None => Ok(TAU * key(label)),
            }
        };
        let m0 = ang(ms.phase_deg, "moon_M", "moon.phase_deg")?;
        let node0 = ang(ms.node_deg, "moon_node", "moon.node_deg")?;
        let argp = ang(ms.argp_deg, "moon_argp", "moon.argp_deg")?;
        let albedo = opt_within(ms.albedo, DEFAULT_MOON_ALBEDO, 0.01, 1.0, "moon.albedo")?;
        resolved.push(Resolved {
            index,
            q,
            a: a_m,
            requested_dist_r: dist_r,
            e: e_m,
            incl: math::to_rad(incl_deg),
            incl_deg,
            density,
            m0,
            node0,
            argp,
            albedo,
        });
    }
    let ctx = Ctx {
        m,
        r,
        rho,
        inertia,
        a,
        e,
        m_star: star_kg,
        age_s,
        k: k2q_long,
        star_locked,
        spin_sgn: sgn,
    };
    let assessed = assess_moons(&ctx, &resolved, omega);
    omega = assessed.omega;
    // Breakup (step 6).
    let breakup = omega * omega * r * r * r / (G * m);
    if breakup >= 1.0 {
        return Err(SkyError::BreakupRotation);
    }
    if breakup >= NEAR_BREAKUP {
        flags.push(SystemFlag::NearBreakupRotation);
    }
    // J2 and Laplace radius (step 7).
    let j2 = hydrostatic_j2(m, r, omega);
    let r_l = laplace_radius_m(j2, r, a, e, m, star_kg);
    // Moon orbits (step 8).
    let mut moons = Vec::with_capacity(assessed.kept.len());
    for (s, v) in &assessed.kept {
        let sign = if s.incl_deg > 90.0 { -1.0 } else { 1.0 };
        let n_m = mean_motion(m, s.q, v.a);
        let mutual = assessed.locked_to == Some(s.index);
        let equatorial = v.a < r_l || mutual;
        let (mut e_m, mut incl, node_rate);
        e_m = s.e;
        incl = s.incl;
        if mutual {
            e_m = 0.0;
            incl = 0.0;
            node_rate = 0.0;
            flags.push(SystemFlag::MutualLockOrbitCircularized);
        } else if equatorial {
            node_rate = -1.5 * j2 * (r / v.a) * (r / v.a) * n_m * math::cos(incl);
        } else {
            node_rate = -0.75 * n * n / n_m * math::cos(incl);
        }
        let secular_b = if mutual || v.status == MoonStatus::Synchronous {
            0.0
        } else {
            let b = migration_b(m, s.q, r, k2q_long);
            if v.retrograde || v.a < sync_radius_m(m, s.q, omega) {
                -b
            } else {
                b
            }
        };
        moons.push(Moon {
            index: s.index,
            mass_ratio: s.q,
            a_m: v.a,
            dist_r: v.a / r,
            requested_dist_r: s.requested_dist_r,
            status: if v.status == MoonStatus::ReachesDualSync {
                MoonStatus::Synchronous
            } else {
                v.status
            },
            lifetime_gyr: v.lifetime_gyr,
            falls_at_s: v.lifetime_gyr.map(|l| l * GYR_S),
            eccentricity: e_m,
            inclination_rad: incl,
            n: sign * n_m,
            n_abs: n_m,
            period_s: TAU / n_m,
            m0: s.m0,
            node0: s.node0,
            argp: s.argp,
            node_rate,
            plane: if equatorial {
                MoonPlane::Equator
            } else {
                MoonPlane::Orbit
            },
            eps_ref: if equatorial { eps } else { 0.0 },
            spin_sgn: if equatorial { 1.0 } else { sgn },
            n_ecl: sign * n_m * if equatorial { sgn } else { 1.0 },
            density_kg_m3: s.density,
            radius_m: moon_radius(s.q, m, s.density),
            albedo: s.albedo,
            secular_b,
            roche_m: v.roche,
        });
    }
    // Solar day (step 9).
    let mut omega_solar = omega - sgn * n;
    if omega_solar.abs() < 1e-9 * omega.max(n) {
        omega_solar = 0.0;
    }
    let solar_day_s = if omega_solar != 0.0 {
        Some(TAU / omega_solar.abs())
    } else {
        None
    };
    let theta0 = if omega_solar != 0.0 { PI } else { 0.0 };
    flags.sort();
    flags.dedup();
    let gravity = G * m / (r * r);
    let star = Star {
        mass_kg: star_kg,
        luminosity_w: lum_sun * L_SUN,
        radius_m: r_star,
    };
    let orbit = Orbit {
        a_m: a,
        e,
        n,
        period_s: year,
        varpi,
        m0: -varpi,
    };
    let companion = build_companion(spec, &star, &orbit, rng)?;
    Ok(PlanetSystem {
        version: SYSTEM_VERSION,
        seed,
        spec: spec.clone(),
        star,
        companion,
        planet: Planet {
            mass_kg: m,
            radius_m: r,
            gravity,
            rho,
            inertia,
            age_s,
            k2_over_q: k2q,
            k2_over_q_long: k2q_long,
            love_gamma: gamma,
            refraction_deg: refraction,
            obliquity_rad: eps,
            j2,
            laplace_radius_m: r_l,
            ocean_depth_m: ocean,
        },
        orbit,
        spin: Spin {
            omega,
            theta0,
            sgn,
            omega_solar,
            solar_day_s,
            sidereal_s: TAU / omega,
            star_locked,
            resonance: if star_locked { Some(ratio) } else { None },
            moon_locked_index: assessed.locked_to,
            star_lock_time_gyr: lock_time / GYR_S,
        },
        moons,
        dropped_moons: assessed.dropped,
        flags,
        secular_moons: p.secular_moons,
    })
}
