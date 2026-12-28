//! Procedural planetary systems (p2 3.11). The star comes from `stars` (single source of truth for
//! luminosity, radius and temperature at the system epoch) - never L = M^4.

use super::collision::{giant_radius_km, rocky_radius_km};
use super::consts::{AU_KM, DEG, MEARTH_KG, MJUP_KG, MSUN_KG, MU_SUN, RSUN_KM};
use super::kepler::period_years;
use super::secular::{precession_constant, spin_ellipticity, SecularModel, Spin};
use super::system::*;
use crate::domains;
use crate::error::{AstroError, AstroResult};
use crate::stars::{HostStar, StarParams};
use serde::{Deserialize, Serialize};
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::{SeqRng, Stream};

/// Mass range of generated host stars, Msun (p2 3.11 step 1).
pub const HOST_MASS_RANGE: (f64, f64) = (0.85, 1.12);
/// Default age of the host star at the system epoch (DECISIONS.md: about 4.6 Gyr).
pub const DEFAULT_HOST_AGE_YR: f64 = 4.6e9;

/// Options of the generator.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GenOptions {
    pub max_attempts: u32,
}

impl Default for GenOptions {
    fn default() -> GenOptions {
        GenOptions { max_attempts: MAX_GENERATION_ATTEMPTS }
    }
}

/// A Sun-like host star for a world seed: mass in [0.85, 1.12], age 4.6 Gyr today.
pub fn default_host(seed: WorldSeed) -> AstroResult<HostStar> {
    HostStar::draw(Stream::root(seed), HOST_MASS_RANGE.0, HOST_MASS_RANGE.1, DEFAULT_HOST_AGE_YR, StarParams::default())
}

/// System of a world seed with its default host star seen today.
pub fn generate_world_system(seed: WorldSeed) -> AstroResult<StarSystem> {
    let host = default_host(seed)?;
    generate_system(Stream::root(seed), &host, crate::stars::cosmology::t_now(), &GenOptions::default())
}

/// A plausible system: rocky planets with the home in the habitable band, giants past the snow
/// line. Sets whose orbits may cross under secular theory are redrawn from (stream, attempt); after
/// `max_attempts` the last draw is returned with `stable_secular = Some(false)` (p2 7.3).
pub fn generate_system(stream: Stream, host: &HostStar, epoch_cosmic_yr: f64, opts: &GenOptions) -> AstroResult<StarSystem> {
    let state = host.state_at(epoch_cosmic_yr)?;
    if !(state.luminosity_lsun > 0.0) || !state.shining_by_fusion {
        return Err(AstroError::BadParam("host star does not shine by fusion at the epoch"));
    }
    let star = Star {
        mass_msun: state.mass_msun,
        radius_km: state.radius_rsun * RSUN_KM,
        luminosity_lsun: state.luminosity_lsun,
        teff_k: Some(state.teff_k),
        age_yr: Some(state.age_yr),
        host: Some(host.clone()),
        epoch_cosmic_yr: Some(epoch_cosmic_yr),
    };
    let attempts = opts.max_attempts.max(1);
    let mut last = None;
    for attempt in 0..attempts {
        let mut sys = draw_system(stream, &star, attempt);
        sys.generation_attempt = Some(attempt);
        let stable = sys.secular_stable();
        sys.stable_secular = Some(stable);
        if stable {
            return Ok(sys);
        }
        last = Some(sys);
    }
    last.ok_or(AstroError::BadParam("no attempt"))
}

struct Draft {
    kind: PlanetKind,
    a: f64,
    mass_kg: f64,
    radius_km: f64,
    is_home: bool,
}

fn log_uniform(r: &mut SeqRng, lo: f64, hi: f64) -> f64 {
    math::exp(r.range_f64(math::ln(lo), math::ln(hi)))
}

/// Home-moon orbits: the second is placed from the first with Hill spacing.
pub(crate) fn home_moon_orbits(home_a: f64, home_mass: f64, home_radius: f64, star_mass: f64, r: &mut SeqRng) -> Vec<(f64, f64)> {
    let count = *r.pick(&[0usize, 1, 1, 1, 2]).unwrap_or(&1);
    let hill_km = home_a * AU_KM * math::cbrt(home_mass / (3.0 * star_mass * MSUN_KG));
    let limit = MOON_MAX_HILL_FRACTION * hill_km;
    let mut out: Vec<(f64, f64)> = Vec::new();
    for idx in 0..count {
        let mass = home_mass * log_uniform(r, 1e-4, 0.018);
        let factor = r.range_f64(35.0, 75.0);
        if idx == 0 {
            out.push((mass, limit.min(home_radius * factor)));
            continue;
        }
        let (m1, a1) = out[0];
        let a2 = limit.min(a1 * (2.0 + 2.5 * (factor - 35.0) / 40.0));
        if a2 < 1.3 * a1 {
            break; // no stable room past the first moon
        }
        let x = 2.0 * (a2 - a1) / (MOON_MIN_HILL_SPACING * (a1 + a2));
        let room = 3.0 * home_mass * x * x * x - m1;
        if room < 1e-5 * home_mass {
            break;
        }
        out.push((mass.min(room), a2));
    }
    out
}

fn gen_moon(name: String, parent: &str, a_km: f64, mass: f64, r: &mut SeqRng) -> Moon {
    let density = r.range_f64(1500.0, 3400.0);
    let radius = math::cbrt(3.0 * mass / (4.0 * math::PI * density)) / 1000.0;
    let e = (0.025 * r.normal()).abs().min(0.08);
    let i_deg = (2.5 * r.normal()).abs().min(8.0);
    let (l, w, n) = (r.range_f64(0.0, 360.0), r.range_f64(0.0, 360.0), r.range_f64(0.0, 360.0));
    Moon {
        name,
        parent: parent.to_string(),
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
        born_yr: None,
        phase_nominal: false,
        a_dot_km_per_yr: 0.0,
    }
}

fn draw_system(stream: Stream, star: &Star, attempt: u32) -> StarSystem {
    let mut r = stream.domain(domains::ORBITS_SYSTEM).sub(attempt).seq();
    let star_mass = star.mass_msun;
    // Earth-equivalent insolation distance and the snow line from the stellar luminosity.
    let hz = math::sqrt(star.luminosity_lsun);
    let snow = 2.7 * hz;
    let home_a = hz * r.range_f64(0.95, 1.08);
    let mut rocky = vec![home_a];
    let mut x = home_a;
    for _ in 0..r.range_i64(1, 2) {
        x /= r.range_f64(1.42, 1.85);
        rocky.push(x);
    }
    x = home_a;
    for _ in 0..r.range_i64(1, 2) {
        x *= r.range_f64(1.42, 1.75);
        if x < 0.72 * snow {
            rocky.push(x);
        }
    }
    rocky.sort_by(f64::total_cmp);
    let mut drafts = Vec::new();
    for &a in &rocky {
        let is_home = a == home_a;
        let mass = MEARTH_KG * if is_home { r.range_f64(0.8, 1.25) } else { log_uniform(&mut r, 0.06, 1.0) };
        drafts.push(Draft { kind: PlanetKind::Rocky, a, mass_kg: mass, radius_km: rocky_radius_km(mass), is_home });
    }
    let mut x = snow * r.range_f64(1.25, 1.75);
    for idx in 0..r.range_i64(2, 4) {
        let mass = if idx == 0 { MJUP_KG * log_uniform(&mut r, 0.35, 1.4) } else { MEARTH_KG * log_uniform(&mut r, 14.0, 120.0) };
        drafts.push(Draft { kind: PlanetKind::Giant, a: x, mass_kg: mass, radius_km: giant_radius_km(mass), is_home: false });
        x *= r.range_f64(1.8, 2.5);
    }
    let mut planets = Vec::new();
    let mut home_name = String::new();
    for (idx, d) in drafts.iter().enumerate() {
        let mut pr = stream.domain(domains::ORBITS_PLANET).sub((attempt, idx as u32)).seq();
        let name = format!("P{}", idx + 1);
        if d.is_home {
            home_name = name.clone();
        }
        let mass_msun = d.mass_kg / MSUN_KG;
        let e = (0.025 * pr.normal()).abs().min(0.09);
        let i_deg = (1.2 * pr.normal()).abs().min(4.0);
        let (l, w, n) = (pr.range_f64(0.0, 360.0), pr.range_f64(0.0, 360.0), pr.range_f64(0.0, 360.0));
        planets.push(Planet {
            name,
            kind: d.kind,
            mass_msun,
            mass_kg: d.mass_kg,
            radius_km: d.radius_km,
            a_au: d.a,
            e,
            i_deg,
            l_deg: l,
            varpi_deg: w,
            node_deg: n,
            n_deg_yr: 360.0 / period_years(d.a, MU_SUN * (star_mass + mass_msun)),
            rates_per_yr: None,
            barycenter: false,
            n_calibration_deg_yr: 0.0,
        });
    }
    let home_idx = planets.iter().position(|p| p.name == home_name).unwrap_or(0);
    let mut moons = Vec::new();
    {
        let home = &planets[home_idx];
        let mut hr = stream.domain(domains::ORBITS_MOONS).sub((attempt, home.name.as_str())).seq();
        let orbits = home_moon_orbits(home.a_au, home.mass_kg, home.radius_km, star_mass, &mut hr);
        for (k, (mass, a_km)) in orbits.into_iter().enumerate() {
            moons.push(gen_moon(format!("{}-m{}", home.name, k + 1), &home.name, a_km, mass, &mut hr));
        }
    }
    for p in planets.iter().filter(|p| p.kind == PlanetKind::Giant) {
        let mut gr = stream.domain(domains::ORBITS_MOONS).sub((attempt, p.name.as_str())).seq();
        let mut a_km = p.radius_km * gr.range_f64(5.0, 8.0);
        for k in 0..gr.range_i64(2, 3) {
            let mass = p.mass_kg * log_uniform(&mut gr, 1e-6, 1e-4);
            moons.push(gen_moon(format!("{}-m{}", p.name, k + 1), &p.name, a_km, mass, &mut gr));
            a_km *= gr.range_f64(1.7, 2.4);
        }
    }
    // p2 7.9: any planet with heavy moons orbits as a barycentre.
    for p in planets.iter_mut() {
        let moon_mass: f64 = moons.iter().filter(|m| m.parent == p.name).map(|m| m.mass_kg).sum();
        p.barycenter = needs_barycenter(p.mass_kg, moon_mass);
    }
    let mut sr = stream.domain(domains::ORBITS_SPIN).sub(attempt).seq();
    let rotation = sr.range_f64(18.0, 32.0);
    let obliquity = sr.range_f64(12.0, 34.0);
    let home = &planets[home_idx];
    let ellipticity = spin_ellipticity(home.mass_kg, home.radius_km, rotation);
    let home_moons: Vec<(f64, f64, f64)> = moons.iter().filter(|m| m.parent == home.name).map(|m| (m.mass_kg, m.a_km, m.e)).collect();
    let alpha = precession_constant(star_mass, home.a_au, rotation, ellipticity, &home_moons, home.mass_kg);
    let pole_longitude = sr.range_f64(0.0, 360.0);
    let giant_a = planets.iter().find(|p| p.kind == PlanetKind::Giant).map(|p| p.a_au).unwrap_or(5.0 * hz);
    let belt_outer = giant_a * 0.63;
    let mut belt_inner = planets.iter().filter(|p| p.kind == PlanetKind::Rocky).map(|p| p.a_au).fold(0.0, f64::max) * 1.25;
    if belt_inner >= belt_outer {
        belt_inner = 0.8 * belt_outer;
    }
    let secular = SecularModel::build(&secular_inputs(&planets), star_mass, None, 0.0);
    let key = key_to_hex(stream.key());
    StarSystem {
        schema: SCHEMA,
        name: format!("S{}", &key[..8]),
        seed: Some(key),
        star: star.clone(),
        home: home.name.clone(),
        spin: Spin {
            planet: home.name.clone(),
            obliquity_deg: obliquity,
            precession_arcsec_yr: alpha * math::cos(obliquity * DEG),
            pole_longitude_deg: pole_longitude,
            rotation_h: rotation,
        },
        belts: default_belts(belt_inner, belt_outer, giant_a, home.a_au),
        planets,
        moons,
        events: Vec::new(),
        secular,
        segments: Vec::new(),
        generation_attempt: None,
        stable_secular: None,
        removed_small_bodies: Vec::new(),
    }
}
