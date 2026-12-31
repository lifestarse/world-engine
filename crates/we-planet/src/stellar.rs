//! Star, planet body and orbit, interior (s03 3.3-3.5; Python `sim/planet/stellar.py`).

use crate::consts::*;
use crate::error::PlanetError;
use crate::matter::{StarMatter, GATHERED};
use crate::overrides::{MoonSpec, PlanetOverrides};
use crate::records::*;
use crate::rng::{gauss, u};
use we_core::math::{self, clamp, powf, sqrt};
use we_core::rng::SeqRng;

/// Main-sequence luminosity, Lsun: `0.23 m^2.3` below 0.43, `m^4` below 2, else `1.4 m^3.5`.
pub fn lum_ms(m: f64) -> f64 {
    if m < 0.43 {
        0.23 * powf(m, 2.3)
    } else if m < 2.0 {
        powf(m, 4.0)
    } else {
        1.4 * powf(m, 3.5)
    }
}

/// Host star (stream "star"; draws: u, age_u, gauss). Overrides `star_luminosity`, `star_radius`,
/// `star_teff` (ARCHITECTURE.md 12.4) replace the model's own values after all draws.
pub fn make_star(rng: &mut SeqRng, ov: &PlanetOverrides) -> Star {
    let uu = u(rng);
    let (a, b) = (0.35f64, 1.45f64);
    // power-law IMF slope -2.3 on [0.35, 1.45] Msun
    let sampled = powf(
        powf(a, -1.3) + uu * (powf(b, -1.3) - powf(a, -1.3)),
        -1.0 / 1.3,
    );
    let mass = ov.star_mass.unwrap_or(sampled);
    let lms = lum_ms(mass);
    let t_ms = 10.0 * mass / lms; // main-sequence lifetime, Gyr
    let age_u = u(rng);
    let age_s = 0.6 + age_u * (1.0f64.max(10.5f64.min(0.9 * t_ms)) - 0.6);
    let age = ov.age_gyr.unwrap_or(age_s);
    let feh_s = clamp(gauss(rng, 0.0, 0.2), -0.6, 0.4);
    let feh = ov.feh.unwrap_or(feh_s);
    // brightening with age; the Sun at 4.57 Gyr gives exactly 1
    let model_lum = lms / 0.2f64.max(1.0 + 0.4 * (1.0 - age / (0.457 * t_ms)));
    let model_radius = powf(mass, 0.8);
    // [NEW] with only some of (L, R, Teff) given, the missing ones follow from L = R^2 (Teff/5772)^4;
    // R and Teff without L give L itself (all three given are taken as they are)
    let lum = match (ov.star_luminosity, ov.star_radius, ov.star_teff) {
        (Some(l), _, _) => l,
        (None, Some(r), Some(t)) => r * r * powf(t / 5772.0, 4.0),
        _ => model_lum,
    };
    let (radius, teff) = match (ov.star_radius, ov.star_teff) {
        (Some(r), Some(t)) => (r, t),
        (Some(r), None) => (r, 5772.0 * powf(lum / (r * r), 0.25)),
        (None, Some(t)) => (sqrt(lum) * (5772.0 / t) * (5772.0 / t), t),
        (None, None) => (
            model_radius,
            5772.0 * powf(lum / (model_radius * model_radius), 0.25),
        ),
    };
    let matter = ov.star_matter.unwrap_or_else(|| StarMatter::of_feh(feh));
    let companion = ov.companion_mass.unwrap_or(0.0);
    Star {
        mass_sun: mass,
        companion_mass_sun: companion,
        luminosity_sun: lum,
        radius_sun: radius,
        teff_k: teff,
        spectral_class: SpectralClass::of_teff(teff),
        age_gyr: age,
        main_sequence_gyr: t_ms,
        feh,
        hz_inner_au: sqrt(lum / 1.107), // runaway-greenhouse flux limit [ATTR: Kopparapu et al. 2013]
        hz_outer_au: sqrt(lum / 0.356), // maximum-greenhouse flux limit [ATTR: Kopparapu et al. 2013]
        frost_line_au: 2.7 * sqrt(lum), // [ATTR: Hayashi 1981 snow line scaled by luminosity]
        // The disk lies round both stars.
        disk_rock_earth: matter.solids().disk_rock_earth(mass + companion),
        matter,
    }
}

/// Sampled solar longitude of perihelion, deg in [0, 360) (stream "perihelion": one uniform draw,
/// the direction of an orbit's perihelion against the planet's equinox has no preferred value).
pub fn draw_perihelion(rng: &mut SeqRng) -> f64 {
    360.0 * u(rng)
}

/// Planet body and orbit (stream "planet"). Draw order: u_a; gauss (ecc); gauss (mass);
/// gauss (cmf); gauss (water); gauss (rotation); U (obliquity branch); gauss or U (obliquity);
/// then, only when `moons` is not overridden: U (count) and per moon gauss + U. `perihelion_s` is
/// the sampled solar longitude of perihelion ([`draw_perihelion`]), a stream of its own.
pub fn make_body(
    rng: &mut SeqRng,
    star: &Star,
    perihelion_s: f64,
    ov: &PlanetOverrides,
) -> Result<Body, PlanetError> {
    let u_a = u(rng);
    let lo = 0.75 * star.hz_inner_au;
    let hi = 1.5 * star.hz_outer_au;
    let a = ov.a_au.unwrap_or(lo * powf(hi / lo, u_a)); // log-uniform across a widened HZ
    let ecc_s = 0.35f64.min(gauss(rng, 0.0, 0.05).abs());
    let ecc = ov.eccentricity.unwrap_or(ecc_s);
    // Where there is more rock planets grow larger, and never beyond what the disk has.
    let solids = star.matter.solids();
    let rich = star.disk_rock_earth
        / StarMatter::of_feh(0.0)
            .solids()
            .disk_rock_earth(star.pull_sun());
    let most = clamp(GATHERED * star.disk_rock_earth, 0.01, 8.0);
    let m_s = clamp(
        math::exp(gauss(rng, 0.0, 0.75)) * sqrt(rich),
        0.08f64.min(most),
        most,
    );
    let mass = ov.mass.unwrap_or(m_s);
    // The iron of the star, and the great impacts that take rock or iron from a planet. [unverified spread]
    let cmf_s = clamp(solids.core_share() + gauss(rng, 0.0, 0.05), 0.02, 0.80);
    let cmf = ov.cmf.unwrap_or(cmf_s);
    let lw = -3.6
        + gauss(rng, 0.0, 0.7)
        + 0.5 * clamp(math::log10(a / star.frost_line_au) + 0.4, -0.5, 1.5);
    let lw = lw + math::log10(solids.wetness().max(1e-6));
    let water = ov
        .water_fraction
        .unwrap_or(powf(10.0, clamp(lw, -6.0, -1.6)));
    let radius_e = ground_radius(mass, cmf, water);
    let m_kg = mass * M_E;
    let r_m = radius_e * R_E;
    let g = G * m_kg / (r_m * r_m);
    let density = m_kg / (4.0 / 3.0 * math::PI * powf(r_m, 3.0));
    let year_days = 365.25 * sqrt(powf(a, 3.0) / star.pull_sun());
    let rot_s = clamp(math::exp(gauss(rng, math::ln(20.0), 0.6)), 6.0, 120.0);
    let mut rot = ov.rotation_h.unwrap_or(rot_s);
    let branch = u(rng);
    let obl_s = if branch < 0.7 {
        gauss(rng, 23.0, 12.0).abs()
    } else {
        u(rng) * 85.0
    };
    let mut obl = ov.obliquity.unwrap_or(85.0f64.min(obl_s));

    // tidal locking (Q = 100, k2 = 0.3, moment of inertia 0.33 M R^2) [ATTR: Gladman et al. 1996 / Peale 1977]
    let omega = 2.0 * math::PI / (rot * 3600.0);
    let a_m = a * AU;
    let i_moment = 0.33 * m_kg * r_m * r_m;
    let m_star = star.pull_sun() * M_SUN;
    let t_lock_s = omega * powf(a_m, 6.0) * i_moment * 100.0
        / (3.0 * G * m_star * m_star * 0.3 * powf(r_m, 5.0));
    let lock_time_gyr = t_lock_s / YEAR_S / 1e9;
    let locked = match ov.tidally_locked {
        Some(v) => v,
        None => ov.rotation_h.is_none() && lock_time_gyr < star.age_gyr,
    };
    if locked {
        rot = year_days * 24.0;
        if ov.obliquity.is_none() {
            obl = 0.0;
        }
    }
    let sidereal_d = rot / 24.0;
    // A planet that lies past its side turns against its way round the star, so the two add up.
    let way = if obl > 90.0 { -1.0 } else { 1.0 };
    let beat = (1.0 / sidereal_d - way / year_days).abs();
    let solar_day_h = if beat < 1e-9 || locked {
        None
    } else {
        Some(24.0 / beat)
    };
    let hill = a_m * (1.0 - ecc) * powf(m_kg / (3.0 * m_star), 1.0 / 3.0);

    let explicit = ov.moons.is_some();
    let specs: Vec<MoonSpec> = match &ov.moons {
        Some(m) => m.clone(),
        None => {
            let k = u(rng);
            let mut count = if k < 0.35 {
                0
            } else if k < 0.75 {
                1
            } else if k < 0.90 {
                2
            } else {
                3
            };
            if locked {
                count = 0;
            }
            (0..count)
                .map(|_| {
                    let mr = clamp(powf(10.0, gauss(rng, -3.0, 0.7)), 1e-5, 0.03);
                    let dr = 5.0 + u(rng) * 70.0;
                    MoonSpec {
                        mass_ratio: mr,
                        dist_r: dr,
                    }
                })
                .collect()
        }
    };
    let roche = 2.44 * r_m;
    let star_tide = (m_star / m_kg) * powf(r_m / a_m, 3.0) * r_m; // equilibrium tide amplitude, m
                                                                  // locked: the stellar bulge is static, only libration from eccentricity remains
    let mut tide = if locked {
        star_tide * 1.0f64.min(3.0 * ecc)
    } else {
        star_tide
    };
    let mut order: Vec<(usize, &MoonSpec)> = specs.iter().enumerate().collect();
    order.sort_by(|x, y| {
        x.1.dist_r
            .total_cmp(&y.1.dist_r)
            .then(x.1.mass_ratio.total_cmp(&y.1.mass_ratio))
    });
    let mut prev: Option<(f64, f64)> = None;
    let mut moons = Vec::new();
    for (index, spec) in order {
        let d = spec.dist_r * r_m;
        let mr = spec.mass_ratio;
        if d < 1.05 * roche || d > 0.45 * hill {
            if explicit {
                // [NEW] s03 7.7: explicit moons that cannot exist are an error
                let reason = if d < 1.05 * roche {
                    "inside 1.05 Roche radii"
                } else {
                    "outside 0.45 Hill radii"
                };
                return Err(PlanetError::ImpossibleMoon { index, reason });
            }
            continue;
        }
        if let Some((pd, pmr)) = prev {
            let r_hill = powf((pmr + mr) / 3.0, 1.0 / 3.0) * 0.5 * (pd + d);
            if d - pd < MOON_MIN_GAP_HILL * r_hill {
                if explicit {
                    return Err(PlanetError::UnstableMoons);
                }
                continue;
            }
        }
        prev = Some((d, mr));
        let period = 2.0 * math::PI * sqrt(powf(d, 3.0) / (G * m_kg * (1.0 + mr)));
        let h = mr * powf(r_m / d, 3.0) * r_m;
        tide += h;
        moons.push(Moon {
            mass_ratio: mr,
            distance_km: d / 1000.0,
            period_days: period / DAY_S,
            tide_m: h,
        });
    }
    let r_km = r_m / 1000.0;
    Ok(Body {
        mass_earth: mass,
        radius_earth: radius_e,
        radius_km: r_km,
        area_km2: 4.0 * math::PI * r_km * r_km,
        density_kg_m3: density,
        gravity_ms2: g,
        gravity_g: g / we_core::units::G0,
        escape_kms: sqrt(2.0 * G * m_kg / r_m) / 1000.0,
        a_au: a,
        eccentricity: ecc,
        obliquity_deg: obl,
        perihelion_deg: ov.perihelion_deg.unwrap_or(perihelion_s),
        rotation_h: rot,
        solar_day_h,
        year_days,
        tidally_locked: locked,
        lock_time_gyr,
        moons,
        tide_range_m: 2.0 * tide,
        static_tide_m: if locked { 2.0 * star_tide } else { 0.0 },
        cmf,
        water_fraction: water,
        flux_earth: star.luminosity_sun / (a * a * sqrt(1.0 - ecc * ecc)),
    })
}

/// Radius of a planet with ground, Earth radii, from its mass (Earth masses), core share and water share.
/// [ATTR: Zeng, Sasselov & Jacobsen 2016]
pub fn ground_radius(mass: f64, cmf: f64, water: f64) -> f64 {
    (1.07 - 0.21 * cmf) * powf(mass, 1.0 / 3.7) * (1.0 + 0.5 * water)
}

/// Heat of the rock of the Earth today, W/kg.
pub(crate) const GLOWS_W_KG: f64 = 5e-12;
/// The four elements that warm the rock, 238U, 235U, 232Th, 40K: part of the heat of the Earth at 4.5 Gyr, and decay, 1/Gyr.
const WARMING: [(f64, f64); 4] = [(0.39, 0.155), (0.02, 0.985), (0.40, 0.0495), (0.19, 0.555)];
/// Age of the universe, and that of the Sun, Gyr.
const UNIVERSE_GYR: f64 = 13.8;
const SUN_GYR: f64 = 4.57;

/// \[NEW\] The radioactive elements in the rock of a planet when it was born, against those of the Earth when it was born.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Glow([f64; 4]);

impl Glow {
    /// Out of the matter of the star and the time of its birth, or `given` times those of the Earth. The great stars that
    /// make magnesium make them too, so the rock has them as it has magnesium. Those of short life last only from the
    /// latest stars: gas that was enriched for longer holds less of them for each part of what does not decay. The
    /// snapshot is taken to be the present day.
    pub fn of(star: &Star, given: Option<f64>) -> Glow {
        if let Some(x) = given {
            return Glow([x; 4]);
        }
        let of_rock = |m: &StarMatter| m.mg / m.solids().mantle().max(1.0e-30);
        let rock = of_rock(&star.matter) / of_rock(&StarMatter::of_feh(0.0));
        let made_for = (UNIVERSE_GYR - star.age_gyr).max(0.1);
        Glow(WARMING.map(|(_, lam)| {
            let left = |t: f64| (1.0 - math::exp(-lam * t)) / (lam * t);
            rock * left(made_for) / left(UNIVERSE_GYR - SUN_GYR)
        }))
    }
    /// Heat of a piece of rock at an age, Gyr, against that of the Earth at 4.5 Gyr.
    pub fn at(&self, age_gyr: f64) -> f64 {
        let each = WARMING.iter().zip(self.0);
        each.map(|(&(f, lam), x)| x * f * math::exp(lam * (4.5 - age_gyr)))
            .sum()
    }
}

/// Heat the rock of a lid carries, W/(m K), and the heat of the mantle under it, K.
const LID_CARRIES: f64 = 3.3;
const MANTLE_K: f64 = 1600.0;
/// Rock swells by so much for each kelvin.
const SWELLS: f64 = 3.0e-5;
/// \[A\] Crust molten out of the mantle floats: a lid no thicker than this does not sink, m.
const FLOATS_M: f64 = 1.0e4;
/// \[A\] Part of the weight of the sinking lid that is left to break the next one; the rest goes into bending and into
/// dragging the mantle along (the Earth: 20-50 MPa out of about 2 GPa).
const LEFT_TO_BREAK: f64 = 0.04;
/// Friction of dry rock (Byerlee 1978) and of rock soaked by a sea, as moving plates need it (Moresi & Solomatov 1998).
const FRICTION: (f64, f64) = (0.6, 0.03);
/// \[A\] Water, as a share of the planet, with which half of the way from dry to soaked is gone.
const HALF_SOAKED: f64 = 1.0e-5;
/// \[A\] What nobody can tell from outside, the friction in the faults of this very planet: spread of its logarithm.
const FAULTS: f64 = 0.5;

/// Pressure under which the mantle does not melt however it rises, Pa.
const MELT_STOPS_PA: f64 = 2.7e9;
/// Weight of the rock of the lid, kg/m3.
const LID_KG_M3: f64 = 3300.0;
/// \[A\] Below 23 GPa a mantle has none of the mineral that sets iron free and leaves oxygen for the carbon (Wade & Wood
/// 2005); over so many GPa more the whole of it is ready; the least that leaves a mantle without (Grott et al. 2011).
const READY_GPA: (f64, f64) = (23.0, 60.0);
const LEAST_CARRIED: f64 = 0.05;

/// The cold lid over the mantle: the heat it holds back, K, its thickness, m, and how far the sea has boiled away.
fn lid(body: &Body, heat_flow_w_m2: f64) -> (f64, f64, f64) {
    // The sea boils off at the light of [`crate::atmosphere`]; the edge is as wide as clouds and tides leave it open.
    let boils = crate::atmosphere::BOILS_AT;
    let boiled = 1.0 / (1.0 + math::exp((boils - body.flux_earth) / 0.02));
    let ground_k = 288.0 * powf(body.flux_earth, 0.25) + 400.0 * boiled;
    let drop_k = (MANTLE_K - ground_k).max(0.0);
    (
        drop_k,
        LID_CARRIES * drop_k / heat_flow_w_m2.max(1.0e-6),
        boiled,
    )
}

/// \[NEW\] Fresh crust made for each area against the Earth: as the heat drives it, and under a still lid only what still
/// melts below the weight of the lid.
pub fn crust_made(body: &Body, heat_flow_w_m2: f64, plates: bool) -> f64 {
    let passes = if plates {
        1.0
    } else {
        let weight = LID_KG_M3 * body.gravity_ms2 * lid(body, heat_flow_w_m2).1;
        (1.0 - weight / MELT_STOPS_PA).max(0.0)
    };
    // The hotter the rock gets over its melting point on its way up, the more of it melts: by the square of the way left.
    heat_flow_w_m2 / 0.087 * passes * passes
}

/// Field on the ground of the Earth, uT.
const EARTH_FIELD_UT: f64 = 31.0;
/// \[A\] Heat out of the rock under a still lid at which the core begins to rest, W/m2: Mars came down to it at half a Gyr, when
/// its field went out (Lillis et al. 2008).
const LID_STIRS_W_M2: f64 = 0.10;

/// \[NEW\] Field on the ground of a planet, uT, at a heat out of its rock; 0 = nothing stirs its core. As the planet cools it fades
/// and goes out.
pub fn field_ut(body: &Body, core_radius_fraction: f64, plates: bool, heat_flow_w_m2: f64) -> f64 {
    // Plates that sink cool the mantle and with it the core. Under a still lid it stays warm, and the core stirs only while the
    // planet is young and hot.
    let stirs = plates || heat_flow_w_m2 >= LID_STIRS_W_M2;
    if body.cmf < 0.12 || body.rotation_h >= 1200.0 || !stirs {
        return 0.0;
    }
    EARTH_FIELD_UT
        * powf(core_radius_fraction / 0.546, 3.0)
        * powf(body.mass_earth, 0.3)
        * powf(heat_flow_w_m2 / 0.087, 1.0 / 3.0)
        * 1.0f64.min(powf(24.0 / body.rotation_h, 0.25))
}

/// \[NEW\] How far from the planet its field holds the wind of the star off, radii of the planet: where the pressure of the field,
/// which falls by the sixth power, meets that of the wind, given against the wind at the Earth today. The Earth: 10.
pub fn holds_off(field_ut: f64, wind: f64) -> f64 {
    10.0 * powf(field_ut / EARTH_FIELD_UT, 1.0 / 3.0) * powf(wind.max(1.0e-6), -1.0 / 6.0)
}

/// \[NEW\] Part of the sky whose field lines the wind has torn open: the caps around the poles; all of it without a field.
pub fn open_sky(field_ut: f64, wind: f64) -> f64 {
    1.0 / holds_off(field_ut, wind).max(1.0)
}

/// \[NEW\] How readily the melt of a mantle carries its carbon out, the Earth = 1: carbon needs the oxygen of the rock.
pub fn carries_carbon(body: &Body, core_radius_fraction: f64) -> f64 {
    let deep_m = body.radius_km * 1000.0 * (1.0 - core_radius_fraction);
    let gpa = body.density_kg_m3 * body.gravity_ms2 * deep_m / 1.0e9;
    clamp((gpa - READY_GPA.0) / READY_GPA.1, LEAST_CARRIED, 1.0)
}

/// \[NEW\] Do the plates of a planet move: the pull of a cold lid that sinks into the mantle against the friction that
/// holds the next one, 1 = just enough. Gravity stands on both sides and falls out. A hot planet has a thin lid that
/// breaks easily, a small one little depth to sink into; water makes the faults slip, and where the sea has boiled away
/// they are dry.
pub fn plate_pull(body: &Body, core_radius_fraction: f64, heat_flow_w_m2: f64) -> f64 {
    let (drop_k, lid_m, boiled) = lid(body, heat_flow_w_m2);
    let water = body.water_fraction * (1.0 - boiled);
    let soaked = water / (water + HALF_SOAKED);
    let friction = FRICTION.0 * powf(FRICTION.1 / FRICTION.0, soaked);
    let deep_m = body.radius_km * 1000.0 * (1.0 - core_radius_fraction);
    let sinks = (1.0 - FLOATS_M / lid_m.max(1.0)).max(0.0);
    SWELLS * drop_k * deep_m * sinks * LEFT_TO_BREAK / (friction * lid_m.max(1.0))
}

/// Interior (stream "interior"; draws: gauss, U (of no use since the heat of the rock follows from the star), U (friction in the faults, the only luck of the plates)).
pub fn make_interior(rng: &mut SeqRng, star: &Star, body: &Body, ov: &PlanetOverrides) -> Interior {
    let cmf = body.cmf;
    let m_kg = body.mass_earth * M_E;
    let core_r = 0.96 * sqrt(cmf);
    let magnesia = 1.0 + gauss(rng, 0.0, 0.08);
    let mantle = star.matter.solids().mantle_oxides(magnesia.max(0.5));
    let _ = u(rng);
    let glow = Glow::of(star, ov.rad_factor).at(star.age_gyr);
    let power_rad = (1.0 - cmf) * m_kg * GLOWS_W_KG * glow;
    let power = power_rad * 2.3; // + secular cooling
    let q = power / (body.area_km2 * 1e6); // W/m2 (Earth: 0.0893; reference 0.087)
                                           // A draw between 0 and 1 as a bell curve: 0.5513 ln(u / (1 - u)) has a spread of one.
    let luck = clamp(u(rng), 1.0e-9, 1.0 - 1.0e-9);
    let held = math::exp(FAULTS * 0.5513 * math::ln(luck / (1.0 - luck)));
    let tect = ov.tectonics.unwrap_or(plate_pull(body, core_r, q) > held);
    let crust = Composition::normalize(&[
        (Oxide::SiO2, if tect { 0.60 } else { 0.49 }),
        (Oxide::Al2O3, 0.16),
        (Oxide::CaO, if tect { 0.065 } else { 0.10 }),
        (Oxide::FeO, if tect { 0.07 } else { 0.12 }),
        (Oxide::MgO, if tect { 0.045 } else { 0.08 }),
        (Oxide::Na2O, 0.03),
        (Oxide::K2O, if tect { 0.025 } else { 0.006 }),
        (Oxide::Other, 0.015),
    ]);
    let core = Composition::normalize(&[(Oxide::Fe, 0.85), (Oxide::Ni, 0.05), (Oxide::SOSi, 0.10)]);
    let field = field_ut(body, core_r, tect, q);
    let volc = crust_made(body, q, tect);
    let volcanism = if volc > 2.5 {
        Volcanism::Extreme
    } else if volc > 1.4 {
        Volcanism::High
    } else if volc > 0.5 {
        Volcanism::Moderate
    } else {
        Volcanism::Low
    };
    Interior {
        core_radius_fraction: core_r,
        core_mass_fraction: cmf,
        core,
        mantle,
        crust,
        radiogenic_tw: power_rad / 1e12,
        heat_tw: power / 1e12,
        heat_flow_w_m2: q,
        plate_tectonics: tect,
        dynamo: field > 0.0,
        magnetic_field_ut: field,
        volcanism,
        volcanism_index: volc,
    }
}
