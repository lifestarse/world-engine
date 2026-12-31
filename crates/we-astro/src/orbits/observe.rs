//! \[NEW\] Observation API (p2 8): the Ephemeris trait, apparent positions as seen from a planet,
//! and an eclipse finder, so in-world agents perceive the sky without prose.

use super::consts::{AU_KM, DEG, YEAR_S};
use super::encounter::golden;
use super::kepler::StateVec;
use super::small::{small_body_position, SmallBody};
use super::system::{Detail, PlanetKind, StarSystem};
use crate::error::{AstroError, AstroResult};
use crate::util::{v3, wrap_360};
use serde::{Deserialize, Serialize};
use we_core::math;

/// A source of body states. `StarSystem` is the analytic ephemeris; the N-body integrator
/// (feature "nbody") provides another, so higher layers need not care which.
pub trait Ephemeris {
    /// Heliocentric state (AU, AU/yr), ecliptic J2000.
    fn state(&self, body: &str, t_yr: f64) -> AstroResult<StateVec>;
}

impl Ephemeris for StarSystem {
    fn state(&self, body: &str, t_yr: f64) -> AstroResult<StateVec> {
        Ok(StateVec {
            r: self.position(body, t_yr, Detail::Fine)?,
            v: self.velocity(body, t_yr)?,
        })
    }
}

/// What is looked at.
#[derive(Clone, Debug, PartialEq)]
pub enum Target<'a> {
    Star,
    Body(&'a str),
    Small(&'a SmallBody),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Apparent {
    /// Equatorial coordinates of the observer planet.
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub distance_au: f64,
    /// Visual magnitude.
    pub magnitude: f64,
    /// Sun-target-observer angle, deg (0 for the star).
    pub phase_angle_deg: f64,
    /// Angle from the star, deg.
    pub elongation_deg: f64,
    /// Altitude above the local horizon, deg (pole fixed in the frame of date).
    pub altitude_deg: f64,
    pub above_horizon: bool,
}

/// Geometric albedo used for planets and moons without measured values. \[unverified\]
pub fn default_albedo(kind: Option<PlanetKind>) -> f64 {
    match kind {
        Some(PlanetKind::Giant) => 0.5,
        Some(PlanetKind::Rocky) => 0.3,
        None => 0.12,
    }
}

fn angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    let c = v3::dot(a, b) / (v3::norm(a) * v3::norm(b));
    math::acos(c.clamp(-1.0, 1.0))
}

fn lambert_phase(alpha: f64) -> f64 {
    ((1.0 - alpha / math::PI) * math::cos(alpha) + math::sin(alpha) / math::PI).max(1e-6)
}

/// Apparent place of a target seen from (observer planet, latitude, longitude) at t. The observer has to
/// be the planet whose spin the system knows: a horizon and a sky frame need its axis and its day.
pub fn apparent_position(
    sys: &StarSystem,
    observer: &str,
    lat_deg: f64,
    lon_deg: f64,
    t_yr: f64,
    target: &Target,
) -> AstroResult<Apparent> {
    let lat = crate::error::in_range("lat_deg", lat_deg, -90.0, 90.0)? * DEG;
    let obs = sys.position(observer, t_yr, Detail::Fine)?;
    if sys.spin.planet != observer {
        return Err(AstroError::BadParam("no spin data of the observer planet"));
    }
    let (pos, diameter_km, albedo) = match target {
        Target::Star => ([0.0; 3], 2.0 * sys.star.radius_km, 0.0),
        Target::Body(name) => {
            let p = sys.position(name, t_yr, Detail::Fine)?;
            let kind = sys.planet(name).ok().map(|p| p.kind);
            (p, 2.0 * sys.radius_at(name, t_yr)?, default_albedo(kind))
        }
        Target::Small(b) => (small_body_position(sys, b, t_yr), b.diameter_km, b.albedo),
    };
    let d = v3::sub(pos, obs);
    let dist = v3::norm(d);
    if !(dist > 0.0) {
        return Err(AstroError::BadParam("observer and target coincide"));
    }
    let eps = sys.obliquity_rad(t_yr)?;
    // Ecliptic -> equatorial.
    let (ce, se) = (math::cos(eps), math::sin(eps));
    let eq = [d[0], ce * d[1] - se * d[2], se * d[1] + ce * d[2]];
    let ra = math::atan2(eq[1], eq[0]);
    let dec = math::asin((eq[2] / dist).clamp(-1.0, 1.0));
    let sun_dir = v3::scale(obs, -1.0);
    let elong = if matches!(target, Target::Star) {
        0.0
    } else {
        angle(sun_dir, d)
    };
    let lum = sys.star.luminosity_lsun.max(1e-30);
    let (magnitude, phase) = match target {
        Target::Star => (-26.74 - 2.5 * math::log10(lum / (dist * dist)), 0.0),
        _ => {
            let r = v3::norm(pos);
            let alpha = angle(v3::scale(pos, -1.0), v3::scale(d, -1.0));
            let h = 5.0 * math::log10(1329.0 / (diameter_km * math::sqrt(albedo.max(1e-6))));
            (
                h + 5.0 * math::log10(r * dist)
                    - 2.5 * math::log10(lambert_phase(alpha))
                    - 2.5 * math::log10(lum),
                alpha,
            )
        }
    };
    // Local sidereal angle from the rotation period (sidereal) and longitude.
    let turns = t_yr * YEAR_S / 3600.0 / sys.spin.rotation_h;
    let lst = (wrap_360(360.0 * (turns - f64::floor(turns)) + lon_deg)) * DEG;
    let ha = lst - ra;
    let alt = math::asin(
        (math::sin(lat) * math::sin(dec) + math::cos(lat) * math::cos(dec) * math::cos(ha))
            .clamp(-1.0, 1.0),
    );
    Ok(Apparent {
        ra_deg: wrap_360(ra / DEG),
        dec_deg: dec / DEG,
        distance_au: dist,
        magnitude,
        phase_angle_deg: phase / DEG,
        elongation_deg: elong / DEG,
        altitude_deg: alt / DEG,
        above_horizon: alt > 0.0,
    })
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EclipseKind {
    SolarTotal,
    SolarAnnular,
    SolarPartial,
    LunarTotal,
    LunarPartial,
    LunarPenumbral,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Eclipse {
    pub kind: EclipseKind,
    pub moon: String,
    pub t_yr: f64,
    /// Fraction of the eclipsed diameter covered at maximum (planet-centred geometry).
    pub magnitude: f64,
    pub separation_deg: f64,
}

struct Geo {
    sun_dir: [f64; 3],
    moon_dir: [f64; 3],
    d_sun: f64,
    d_moon: f64,
}

fn geometry(sys: &StarSystem, planet: &str, moon: &str, t: f64) -> AstroResult<Geo> {
    let p = sys.position(planet, t, Detail::Fine)?;
    // The place of a moon is that of its planet and its own around it: the planet is not asked twice.
    let m = match sys.moon(moon) {
        Some(m) if m.parent == planet && !m.born_yr.is_some_and(|b| t < b) => {
            v3::add(p, sys.moon_relative(m, t)?)
        }
        _ => sys.position(moon, t, Detail::Fine)?,
    };
    let rel = v3::sub(m, p);
    Ok(Geo {
        sun_dir: v3::scale(p, -1.0),
        moon_dir: rel,
        d_sun: v3::norm(p),
        d_moon: v3::norm(rel),
    })
}

/// Upper bound on scan samples per moon and eclipse type in [`find_eclipses`] (400 per orbit).
/// Windows needing more are refused with an error instead of being cut short. [NEW]
pub const MAX_ECLIPSE_STEPS: usize = 50_000_000;

/// Solar and lunar eclipses seen from a planet in [t0, t1), planet-centred (no topocentric parallax).
/// The whole window is scanned; a window longer than `MAX_ECLIPSE_STEPS` samples is an error.
pub fn find_eclipses(
    sys: &StarSystem,
    planet: Option<&str>,
    t0: f64,
    t1: f64,
) -> AstroResult<Vec<Eclipse>> {
    let planet = planet.unwrap_or(&sys.home).to_string();
    let r_star_au = sys.star.radius_km / AU_KM;
    let mut out = Vec::new();
    let span = crate::error::number("t1", t1)? - crate::error::number("t0", t0)?;
    if span <= 0.0 {
        return Ok(out);
    }
    for moon in sys.moons.iter().filter(|m| m.parent == planet) {
        let period = sys.moon_period_yr(&moon.name)?;
        let step = period / 400.0;
        let n_f = f64::ceil(span / step);
        if n_f > MAX_ECLIPSE_STEPS as f64 {
            // Refuse rather than silently truncate the window (review fix).
            return Err(AstroError::BadParam(
                "eclipse window too long for this moon's period; split it into shorter windows",
            ));
        }
        let n = n_f as usize;
        let r_moon = moon.radius_km / AU_KM;
        let of = |g: &Geo, lunar: bool| -> f64 {
            let s = if lunar {
                v3::scale(g.sun_dir, -1.0)
            } else {
                g.sun_dir
            };
            angle(s, g.moon_dir)
        };
        // From the sun and from the shadow: both are told by one look at the places.
        let seps = |t: f64| -> [f64; 2] {
            geometry(sys, &planet, &moon.name, t)
                .map_or([math::PI; 2], |g| [of(&g, false), of(&g, true)])
        };
        // Sliding 3-sample window: no buffer of the whole scan.
        let mut prev = seps(t0);
        let mut cur = seps(t0 + step);
        for i in 1..n {
            let next = seps(t0 + (i + 1) as f64 * step);
            let least = [0, 1].map(|k| cur[k] <= prev[k] && cur[k] < next[k] && cur[k] <= 0.2);
            prev = cur;
            cur = next;
            for (lunar, is_min) in [false, true].into_iter().zip(least) {
                if !is_min {
                    continue;
                }
                let sep = |t: f64| {
                    geometry(sys, &planet, &moon.name, t).map_or(math::PI, |g| of(&g, lunar))
                };
                let tc = t0 + i as f64 * step;
                let (t, s) = golden(&mut |x| sep(x), tc - step, tc + step, 40);
                if t < t0 || t >= t1 || !sys.alive(&moon.name, t) {
                    continue;
                }
                let g = geometry(sys, &planet, &moon.name, t)?;
                let r_p = sys.radius_at(&planet, t)? / AU_KM;
                let am = math::asin((r_moon / g.d_moon).min(1.0));
                let kind_mag = if !lunar {
                    let asun = math::asin((r_star_au / g.d_sun).min(1.0));
                    // Seen from somewhere on the planet: allow the moon's parallax.
                    let par = math::asin((r_p / g.d_moon).min(1.0))
                        - math::asin((r_p / g.d_sun).min(1.0));
                    if s >= asun + am + par {
                        None
                    } else if s <= par {
                        // The shadow axis meets the planet: a central eclipse.
                        Some((
                            if am >= asun {
                                EclipseKind::SolarTotal
                            } else {
                                EclipseKind::SolarAnnular
                            },
                            am / asun,
                        ))
                    } else {
                        Some((
                            EclipseKind::SolarPartial,
                            ((asun + am + par - s) / (2.0 * asun)).min(1.0),
                        ))
                    }
                } else {
                    let umbra = math::atan(
                        (r_p - (r_star_au - r_p) * g.d_moon / g.d_sun).max(0.0) / g.d_moon,
                    );
                    let pen = math::atan((r_p + (r_star_au + r_p) * g.d_moon / g.d_sun) / g.d_moon);
                    if s >= pen + am {
                        None
                    } else if s <= umbra - am {
                        Some((EclipseKind::LunarTotal, (umbra + am - s) / (2.0 * am)))
                    } else if s < umbra + am {
                        Some((EclipseKind::LunarPartial, (umbra + am - s) / (2.0 * am)))
                    } else {
                        Some((EclipseKind::LunarPenumbral, (pen + am - s) / (2.0 * am)))
                    }
                };
                if let Some((kind, magnitude)) = kind_mag {
                    out.push(Eclipse {
                        kind,
                        moon: moon.name.clone(),
                        t_yr: t,
                        magnitude,
                        separation_deg: s / DEG,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a.t_yr
            .total_cmp(&b.t_yr)
            .then_with(|| a.moon.cmp(&b.moon))
            .then(a.kind.cmp(&b.kind))
    });
    Ok(out)
}
