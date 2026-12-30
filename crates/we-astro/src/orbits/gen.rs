//! Procedural planetary systems (p2 3.11). The star comes from `stars` (single source of truth for
//! luminosity, radius and temperature at the system epoch) - never L = M^4.

use super::collision::{giant_radius_km, rocky_radius_km};
use super::consts::{DEG, MEARTH_KG, MSUN_KG, MU_SUN, RSUN_KM};
use super::formation::{form, DiskStuff, ALONE};
use super::kepler::period_years;
use super::secular::{precession_constant, spin_ellipticity, SecularModel, Spin};
use super::system::*;
use crate::domains;
use crate::error::{AstroError, AstroResult};
use crate::stars::{ms_luminosity, HostStar, Partner, StarParams};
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
        GenOptions {
            max_attempts: MAX_GENERATION_ATTEMPTS,
        }
    }
}

/// A Sun-like host star for a world seed: mass in [0.85, 1.12], age 4.6 Gyr today.
pub fn default_host(seed: WorldSeed) -> AstroResult<HostStar> {
    HostStar::draw(
        Stream::root(seed),
        HOST_MASS_RANGE.0,
        HOST_MASS_RANGE.1,
        DEFAULT_HOST_AGE_YR,
        StarParams::default(),
    )
}

/// System of a world seed with its default host star seen today, a single one: for the checks of the orbit models.
pub fn generate_world_system(seed: WorldSeed) -> AstroResult<StarSystem> {
    let host = default_host(seed)?;
    generate_system(
        Stream::root(seed),
        &host,
        None,
        crate::stars::cosmology::t_now(),
        &DiskStuff::SUN,
        &GenOptions::default(),
    )
}

/// The system that forms from the disk of a star ([`form`]), as far as a second star leaves room for one. Orbits that would cross in time under secular theory have
/// crossed: the same disk is told again with orbits further apart. After `max_attempts` the last one is returned with
/// `stable_secular = Some(false)` (p2 7.3).
pub fn generate_system(
    stream: Stream,
    host: &HostStar,
    partner: Option<&Partner>,
    epoch_cosmic_yr: f64,
    stuff: &DiskStuff,
    opts: &GenOptions,
) -> AstroResult<StarSystem> {
    let state = host.state_at(epoch_cosmic_yr)?;
    if !(state.luminosity_lsun > 0.0) || !state.shining_by_fusion {
        return Err(AstroError::BadParam(
            "host star does not shine by fusion at the epoch",
        ));
    }
    let near = partner.filter(|p| p.near);
    let star = Star {
        mass_msun: state.mass_msun + near.map_or(0.0, Partner::pulls),
        radius_km: state.radius_rsun * RSUN_KM,
        luminosity_lsun: state.luminosity_lsun + near.map_or(0.0, |p| p.luminosity_lsun),
        teff_k: Some(state.teff_k),
        age_yr: Some(state.age_yr),
        host: Some(host.clone()),
        epoch_cosmic_yr: Some(epoch_cosmic_yr),
        partner: partner.cloned(),
    };
    let attempts = opts.max_attempts.max(1);
    let mut last = None;
    for attempt in 0..attempts {
        let mut sys = draw_system(stream, &star, host, stuff, attempt)?;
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

fn gen_moon(name: String, parent: &str, a_km: f64, mass: f64, r: &mut SeqRng) -> Moon {
    let density = r.range_f64(1500.0, 3400.0);
    let radius = math::cbrt(3.0 * mass / (4.0 * math::PI * density)) / 1000.0;
    let e = (0.025 * r.normal()).abs().min(0.08);
    let i_deg = (2.5 * r.normal()).abs().min(8.0);
    let (l, w, n) = (
        r.range_f64(0.0, 360.0),
        r.range_f64(0.0, 360.0),
        r.range_f64(0.0, 360.0),
    );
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

/// Age of a star when its disk gathers into bodies, yr: a light one shines far brighter then than later.
const YOUNG_YR: f64 = 2.0e6;

/// Why there is no system: no body of the disk grew to a planet.
pub const NO_PLANET: &str = "no planet formed around this star";

/// The home of a system without a better one: the solid planet that gets the light nearest to that of the Earth.
fn mildest(planets: &[Planet], light: f64) -> Option<usize> {
    let far = |p: &Planet| math::ln(light / (p.a_au * p.a_au)).abs();
    (0..planets.len()).min_by(|x, y| {
        let (x, y) = (&planets[*x], &planets[*y]);
        (x.kind == PlanetKind::Giant)
            .cmp(&(y.kind == PlanetKind::Giant))
            .then(far(x).total_cmp(&far(y)))
    })
}

fn draw_system(
    stream: Stream,
    star: &Star,
    host: &HostStar,
    stuff: &DiskStuff,
    attempt: u32,
) -> AstroResult<StarSystem> {
    // The same disk each time; an attempt only asks for orbits further apart, so more hits.
    let mut r = stream.domain(domains::ORBITS_SYSTEM).seq();
    let star_mass = star.mass_msun;
    let age = star.age_yr.unwrap_or(DEFAULT_HOST_AGE_YR);
    let bright = |h: &HostStar| -> AstroResult<f64> {
        let l = h.state_at(h.birth_yr + YOUNG_YR)?.luminosity_lsun;
        Ok(l.max(ms_luminosity(h.mass_initial_msun)?))
    };
    let partner = star.partner.as_ref();
    let mut young = bright(host)?;
    if let Some(p) = partner.filter(|p| p.near) {
        young += bright(&p.host)?;
    }
    let formed = form(
        host.mass_initial_msun + partner.map_or(0.0, Partner::pulls),
        young,
        age,
        stuff,
        partner.map_or(ALONE, |p| p.room(host.mass_initial_msun)),
        1.0 + 0.15 * f64::from(attempt),
        &mut r,
    )?;
    let mut planets = Vec::new();
    let mut moons = Vec::new();
    for (idx, d) in formed.planets.iter().enumerate() {
        let mut pr = stream.domain(domains::ORBITS_PLANET).sub(idx as u32).seq();
        let name = format!("P{}", idx + 1);
        let mass_kg = d.mass_earth * MEARTH_KG;
        let mass_msun = mass_kg / MSUN_KG;
        let (l, w, n) = (
            pr.range_f64(0.0, 360.0),
            pr.range_f64(0.0, 360.0),
            pr.range_f64(0.0, 360.0),
        );
        for (k, (mass, a_km)) in d.moons.iter().enumerate() {
            moons.push(gen_moon(
                format!("{name}-m{}", k + 1),
                &name,
                *a_km,
                mass * MEARTH_KG,
                &mut pr,
            ));
        }
        let moon_mass: f64 = d.moons.iter().map(|m| m.0 * MEARTH_KG).sum();
        planets.push(Planet {
            name,
            kind: if d.giant {
                PlanetKind::Giant
            } else {
                PlanetKind::Rocky
            },
            mass_msun,
            mass_kg,
            radius_km: if d.giant {
                giant_radius_km(mass_kg)
            } else {
                rocky_radius_km(mass_kg)
            },
            a_au: d.a_au,
            e: d.e,
            i_deg: d.i_deg,
            l_deg: l,
            varpi_deg: w,
            node_deg: n,
            n_deg_yr: 360.0 / period_years(d.a_au, MU_SUN * (star_mass + mass_msun)),
            rates_per_yr: None,
            // p2 7.9: any planet with heavy moons orbits as a barycentre.
            barycenter: needs_barycenter(mass_kg, moon_mass),
            n_calibration_deg_yr: 0.0,
            birth: Some(d.birth),
        });
    }
    let home_idx =
        mildest(&planets, star.luminosity_lsun).ok_or(AstroError::BadParam(NO_PLANET))?;
    let hz = math::sqrt(star.luminosity_lsun);
    // A giant that sank to its star holds no belt.
    let giant_a = planets
        .iter()
        .find(|p| p.kind == PlanetKind::Giant && p.a_au > 1.5 * hz)
        .map_or(5.0 * hz, |p| p.a_au);
    let belt_outer = giant_a * 0.63;
    let mut belt_inner = planets
        .iter()
        .filter(|p| p.kind == PlanetKind::Rocky && p.a_au < giant_a)
        .map(|p| p.a_au)
        .fold(0.0, f64::max)
        * 1.25;
    if belt_inner >= belt_outer {
        belt_inner = 0.8 * belt_outer;
    }
    let secular = SecularModel::build(&secular_inputs(&planets), star_mass, None, 0.0);
    let key = key_to_hex(stream.key());
    let home = planets[home_idx].name.clone();
    let mut sys = StarSystem {
        schema: SCHEMA,
        name: format!("S{}", &key[..8]),
        seed: Some(key),
        star: star.clone(),
        spin: Spin {
            planet: home.clone(),
            obliquity_deg: 0.0,
            precession_arcsec_yr: 0.0,
            pole_longitude_deg: 0.0,
            rotation_h: 24.0,
        },
        belts: default_belts(belt_inner, belt_outer, giant_a, planets[home_idx].a_au),
        home,
        planets,
        moons,
        events: Vec::new(),
        secular,
        segments: Vec::new(),
        generation_attempt: None,
        stable_secular: None,
        removed_small_bodies: Vec::new(),
    };
    let home = sys.home.clone();
    sys.settle_on(&home)?;
    Ok(sys)
}

impl StarSystem {
    /// \[NEW\] Make another planet of the system its home: its spin and the place the belts are measured from follow it.
    pub fn settle_on(&mut self, name: &str) -> AstroResult<()> {
        let p = self.planet(name)?.clone();
        let (hours, tilt) = p
            .birth
            .map_or((24.0, 0.0), |b| (b.rotation_h, b.obliquity_deg));
        let moons: Vec<(f64, f64, f64)> = self
            .moons
            .iter()
            .filter(|m| m.parent == p.name)
            .map(|m| (m.mass_kg, m.a_km, m.e))
            .collect();
        let ellipticity = spin_ellipticity(p.mass_kg, p.radius_km, hours);
        let alpha = precession_constant(
            self.star.mass_msun,
            p.a_au,
            hours,
            ellipticity,
            &moons,
            p.mass_kg,
        );
        self.spin = Spin {
            planet: p.name.clone(),
            obliquity_deg: tilt,
            precession_arcsec_yr: alpha * math::cos(tilt * DEG),
            pole_longitude_deg: 360.0
                * self
                    .stream()
                    .domain(domains::ORBITS_SPIN)
                    .unit(p.name.as_str()),
            rotation_h: hours,
        };
        self.belts.home_a = p.a_au;
        self.home = p.name;
        Ok(())
    }
}
