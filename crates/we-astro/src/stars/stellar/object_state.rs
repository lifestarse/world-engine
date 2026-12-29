//! State of a star at an age, with remnants, white dwarfs, black holes, spectral class, light, mass loss and habitable zone.

use super::*;

pub(crate) fn remnant_raw(m: f64, z: f64) -> Remnant {
    if m < H_BURNING_LIMIT {
        return Remnant {
            kind: RemnantKind::BrownDwarf,
            mass_msun: m,
            death: Death::None,
            core: None,
        };
    }
    if m < 8.0 {
        let core = if m < 0.5 {
            WdCore::Helium
        } else if m >= 7.2 {
            WdCore::OxygenNeon
        } else {
            WdCore::CarbonOxygen
        };
        return Remnant {
            kind: RemnantKind::WhiteDwarf,
            mass_msun: white_dwarf_mass(m),
            death: Death::EnvelopeLoss,
            core: Some(core),
        };
    }
    let zr = (z / Z_SUN).min(1.0);
    // B5: the 140-260 window is cut by M_MAX = 150; reachable only for 140-150.
    if (140.0..=260.0).contains(&m) && zr < 0.1 {
        return Remnant {
            kind: RemnantKind::None,
            mass_msun: 0.0,
            death: Death::PairInstabilitySupernova,
            core: None,
        };
    }
    if m < 25.0 {
        return Remnant {
            kind: RemnantKind::NeutronStar,
            mass_msun: (1.17 + 0.03 * (m - 8.0)).min(2.0),
            death: Death::CoreCollapseSupernova,
            core: None,
        };
    }
    let cap = 45.0 - 25.0 * zr;
    let bh = cap.min(m * (0.25 + 0.2 * (1.0 - zr)));
    let death = if m < 40.0 {
        Death::CoreCollapseSupernova
    } else {
        Death::DirectCollapse
    };
    Remnant {
        kind: RemnantKind::BlackHole,
        mass_msun: bh.max(3.0),
        death,
        core: None,
    }
}

// ------------------------------------------------------------------------------ compact objects

/// Chandrasekhar mass 5.83 / mu_e^2, Msun.
pub fn chandrasekhar_mass(mu_e: f64) -> AstroResult<f64> {
    Ok(5.83 / math::powi(positive("mu_e", mu_e)?, 2))
}

/// White-dwarf radius, Nauenberg (1972), Rsun.
pub fn white_dwarf_radius(m: f64) -> AstroResult<f64> {
    Ok(white_dwarf_radius_raw(positive("m", m)?))
}

pub(super) fn white_dwarf_radius_raw(m: f64) -> f64 {
    let r = math::powf(CHANDRASEKHAR / m, 2.0 / 3.0) - math::powf(m / CHANDRASEKHAR, 2.0 / 3.0);
    0.0112 * math::sqrt(r.max(1e-4))
}

/// Proton-decay heating, Lsun: m M_sun c^2 / (tau_p yr) / L_sun; m is the mass still present.
pub fn proton_decay_luminosity(m: f64, tau_p: Option<f64>) -> f64 {
    match tau_p {
        Some(tau) if tau > 0.0 => m * M_SUN * C * C / (tau * YEAR) / L_SUN,
        _ => 0.0,
    }
}

/// White-dwarf luminosity: Mestel cooling, Debye fall-off at late times, proton-decay floor.
pub fn white_dwarf_luminosity(m: f64, cool_age: f64, tau_p: Option<f64>) -> f64 {
    let age = cool_age.max(0.0) + 1e5;
    let x = age / WD_DEBYE_YR;
    let thermal = if x > 700.0 {
        0.0
    } else {
        m * math::powf(8.8e6 / age, 1.4) * math::exp(-x)
    };
    thermal + proton_decay_luminosity(m, tau_p)
}

/// Schwarzschild radius, km (1 Msun -> 2.953 km).
pub fn schwarzschild_radius_km(m: f64) -> AstroResult<f64> {
    Ok(schwarzschild_raw(non_negative("m", m)?))
}

pub(super) fn schwarzschild_raw(m: f64) -> f64 {
    2.0 * G * m * M_SUN / (C * C) / 1000.0
}

/// Hawking temperature hbar c^3 / (8 pi G M k_B), K (1 Msun -> 6.17e-8 K).
pub fn hawking_temperature(m: f64) -> AstroResult<f64> {
    Ok(hawking_temperature_raw(positive("m", m)?))
}

pub(super) fn hawking_temperature_raw(m: f64) -> f64 {
    HBAR * C * C * C / (8.0 * math::PI * G * m * M_SUN * K_B)
}

/// Hawking power hbar c^6 / (15360 pi G^2 M^2), W.
pub fn hawking_power_w(m: f64) -> f64 {
    let mk = m * M_SUN;
    HBAR * math::powi(C, 6) / (15360.0 * math::PI * G * G * mk * mk)
}

/// Photon-only evaporation time 5120 pi G^2 M^3 / (hbar c^4), yr (Page 1976; 1 Msun -> 2.1e67 yr).
pub fn hawking_lifetime_yr(m: f64) -> AstroResult<f64> {
    Ok(hawking_lifetime_raw(positive("m", m)?))
}

pub(crate) fn hawking_lifetime_raw(m: f64) -> f64 {
    let mk = m * M_SUN;
    5120.0 * math::PI * G * G * mk * mk * mk / (HBAR * math::powi(C, 4)) / YEAR
}

/// Cosmic time when the CMB becomes colder than the hole (10 Msun -> 3.588e11 yr).
pub fn evaporation_start_yr(m: f64) -> AstroResult<f64> {
    Ok(evaporation_start_raw(positive("m", m)?))
}

pub(crate) fn evaporation_start_raw(m: f64) -> f64 {
    time_of_ln_scale(math::ln(T_CMB0 / hawking_temperature_raw(m)))
}

/// Mass and status of a black hole of initial mass m0 formed at `formed_yr`, at cosmic time t.
pub fn black_hole_state(m0: f64, t_yr: f64, formed_yr: f64) -> AstroResult<BlackHoleState> {
    black_hole_state_with(m0, t_yr, formed_yr, None)
}

/// [`black_hole_state`] with optional \[NEW\] accretion growth before evaporation (p1 B14).
pub fn black_hole_state_with(
    m0: f64,
    t_yr: f64,
    formed_yr: f64,
    accretion: Option<Accretion>,
) -> AstroResult<BlackHoleState> {
    let m0 = positive("m0", m0)?;
    let t = non_negative("t_yr", t_yr)?;
    let formed = non_negative("formed_yr", formed_yr)?;
    // Accretion: m grows e-fold per efold_yr between formation and until_yr.
    let (m_peak, grown, growing_now) = match accretion {
        Some(a) if a.efold_yr > 0.0 && a.until_yr > formed => {
            let span_total = a.until_yr - formed;
            let span_now = (t - formed).clamp(0.0, span_total);
            let peak = m0 * math::exp((span_total / a.efold_yr).min(700.0));
            let now = m0 * math::exp((span_now / a.efold_yr).min(700.0));
            (peak, now, t > formed && t < a.until_yr)
        }
        _ => (m0, m0, false),
    };
    let grow_end = accretion.map_or(formed, |a| a.until_yr.max(formed));
    let start = evaporation_start_raw(m_peak).max(grow_end);
    let life = hawking_lifetime_raw(m_peak);
    let end = start + life;
    let (mass, status) = if t >= end {
        (0.0, BhStatus::Evaporated)
    } else if growing_now {
        (grown, BhStatus::Growing)
    } else if t <= start {
        (grown, BhStatus::Stable)
    } else {
        (
            m_peak * math::cbrt(1.0 - (t - start) / life),
            BhStatus::Evaporating,
        )
    };
    Ok(BlackHoleState {
        mass_msun: mass,
        status,
        evaporation_start_yr: start,
        evaporation_end_yr: end,
        hawking_temperature_k: if mass > 0.0 {
            Some(hawking_temperature_raw(mass))
        } else {
            None
        },
        schwarzschild_radius_km: schwarzschild_raw(mass),
    })
}

/// Blackbody temperature of a horizon-area emitter of the hole's luminosity (p1 B2: only on request).
pub fn horizon_blackbody_teff(state: &StarState) -> f64 {
    if state.luminosity_lsun > 0.0 && state.radius_rsun > 0.0 {
        T_SUN
            * math::powf(
                state.luminosity_lsun / (state.radius_rsun * state.radius_rsun),
                0.25,
            )
    } else {
        0.0
    }
}

/// Spectral class from Teff: O >= 30000, B >= 10000, A >= 7500, F >= 6000, G >= 5200, K >= 3700.
pub fn spectral_class(teff: f64) -> SpectralClass {
    if teff >= 30000.0 {
        SpectralClass::O
    } else if teff >= 10000.0 {
        SpectralClass::B
    } else if teff >= 7500.0 {
        SpectralClass::A
    } else if teff >= 6000.0 {
        SpectralClass::F
    } else if teff >= 5200.0 {
        SpectralClass::G
    } else if teff >= 3700.0 {
        SpectralClass::K
    } else {
        SpectralClass::M
    }
}

// --------------------------------------------------------------------------- light along schedule

pub(super) fn end_ms_luminosity(lm: f64) -> f64 {
    lm / (1.0 + 0.4 * (1.0 - 1.0 / 0.457))
}

/// Giant-branch climb: L grows as 1/(time left), so most of the time is spent faint.
pub(super) fn fuel_limited(low: f64, high: f64, x: f64) -> f64 {
    low / (1.0 - x * (1.0 - low / high))
}

/// \[NEW\] Light of a star that does not burn yet: it shines by its own shrinking, 3/7 G M^2 / R of energy (a gas ball of
/// index 3/2), at the nearly even temperature of the Hayashi track, till its light has fallen to that of its fusion.
fn shrinking_light(m: f64, age_yr: f64, lm: f64, tm: f64) -> (f64, f64) {
    // \[A\] 4300 K for the Sun, 3000 K for a tenth of it.
    let t = (4300.0 * math::powf(m, 0.16)).min(tm);
    let flux = SIGMA_SB * math::powi(t, 4);
    let kg = m * M_SUN;
    // Nobody sees it in its first hundred thousand years, in its cloud.
    let s = age_yr.max(1.0e5) * YEAR;
    let r = math::cbrt(G * kg * kg / (28.0 * math::PI * flux * s));
    let light = 4.0 * math::PI * r * r * flux / L_SUN;
    if light > lm {
        (light, t)
    } else {
        (lm, tm)
    }
}

/// (L Lsun, Teff K) at fraction x of a stage (p1 3.2.6). Stages outside the fusion schedule give (0, 0).
pub fn stage_light(m: f64, stage: Stage, x: f64) -> (f64, f64) {
    let lm = ms_luminosity_raw(m);
    let rm = ms_radius(m);
    let tm = T_SUN * math::powf(lm / (rm * rm), 0.25);
    let lend = end_ms_luminosity(lm);
    match stage {
        Stage::PreMainSequence => shrinking_light(m, x * pre_ms_time(m), lm, tm),
        Stage::MainSequence => {
            let lum = lm / (1.0 + 0.4 * (1.0 - x / 0.457));
            let rad = rm * math::powf(lum / lm, 0.3);
            (lum, T_SUN * math::powf(lum / (rad * rad), 0.25))
        }
        Stage::BlueDwarf => (lend * (1.0 + 9.0 * x), tm * (1.0 + 1.2 * x)),
        Stage::Subgiant => (lend * (1.0 + 2.0 * x), tm * (1.0 - 0.25 * x)),
        Stage::RedGiant => {
            let tip = if m < 0.5 {
                300.0
            } else {
                (5.0 * lend).max(2400.0)
            };
            let low = 3.0 * lend;
            let hi = tip.max(low);
            let lum = fuel_limited(low, hi, x);
            (
                lum,
                4800.0 - 1600.0 * math::ln(lum / low) / math::ln(hi / low).max(1e-9),
            )
        }
        Stage::CoreHelium => ((1.5 * lend).max(50.0), 5000.0 + (300.0 * m).min(2000.0)),
        Stage::AsymptoticGiant => {
            let low = (1.5 * lend).max(50.0);
            let high = low.max(5000.0 * math::powf(m, 1.2));
            let lum = fuel_limited(low, high, x);
            (
                lum,
                3200.0 - 400.0 * math::ln(lum / low) / math::ln(high / low).max(1e-9),
            )
        }
        Stage::PlanetaryNebula => (8000.0 * white_dwarf_mass(m), 100000.0),
        Stage::BlueSupergiant => (1.5 * lend, 20000.0),
        Stage::RedSupergiant => (2.0 * lend, 3600.0),
        Stage::WolfRayet => (1.2 * lend, 60000.0),
        _ => (0.0, 0.0),
    }
}

/// Radius from L and Teff: sqrt(L) / (Teff/T_sun)^2, Rsun.
pub fn radius_from_light(lum: f64, teff: f64) -> f64 {
    if teff <= 0.0 {
        return 0.0;
    }
    let r = teff / T_SUN;
    math::sqrt(lum) / (r * r)
}

/// S_eff = S + aT + bT^2 + cT^3 + dT^4, T = clamp(Teff, 2600, 7200) - 5780.
pub fn kopparapu_seff(coef: &[f64; 5], teff: f64) -> f64 {
    let t = teff.clamp(2600.0, 7200.0) - 5780.0;
    coef[0] + t * (coef[1] + t * (coef[2] + t * (coef[3] + t * coef[4])))
}

/// Habitable zone of an object (p1 3.2.9; B13: None when L <= 0).
pub fn habitable_zone(
    lum: f64,
    radius_rsun: f64,
    mass_msun: f64,
    teff: f64,
    stable_yr: f64,
    ordinary: bool,
    model: HzModel,
) -> Option<HabitableZone> {
    if !(lum > 0.0) {
        return None;
    }
    let (inner, outer, oi, oo) = match model {
        HzModel::Kasting93 => {
            let i = math::sqrt(lum / 1.1);
            let o = math::sqrt(lum / 0.53);
            (i, o, i, o)
        }
        HzModel::Kopparapu14 => (
            math::sqrt(lum / kopparapu_seff(&KOPPARAPU_RUNAWAY, teff)),
            math::sqrt(lum / kopparapu_seff(&KOPPARAPU_MAX_GREENHOUSE, teff)),
            math::sqrt(lum / kopparapu_seff(&KOPPARAPU_RECENT_VENUS, teff)),
            math::sqrt(lum / kopparapu_seff(&KOPPARAPU_EARLY_MARS, teff)),
        ),
    };
    // Star mean density (Sun 1.41 g/cc) over Earth density 5.51 g/cc.
    let r = radius_rsun.max(1e-9);
    let rho_ratio = (mass_msun / (r * r * r) * 1.41) / 5.51;
    let roche_au = 2.44 * radius_rsun * R_SUN * math::cbrt(rho_ratio) / AU;
    let inside = outer <= roche_au;
    Some(HabitableZone {
        model,
        inner_au: inner,
        outer_au: outer,
        optimistic_inner_au: oi,
        optimistic_outer_au: oo,
        stable_yr,
        inside_roche_limit: inside,
        long_lived: ordinary && !inside && stable_yr >= 1e9,
    })
}

// ------------------------------------------------------------------------------------ star_state

/// Wind mass loss after the MS, concentrated near the end of life (p1 3.2.10).
pub(super) fn mass_on_stage(m: f64, age: f64, sched: &[StageSpan], z: f64) -> f64 {
    let ms_end = sched[1].age_end;
    let end = sched[sched.len() - 1].age_end;
    if age <= ms_end {
        return m;
    }
    let fin = remnant_raw(m, z).mass_msun;
    if fin <= 0.0 || fin >= m {
        return m;
    }
    m - (m - fin) * math::powi((age - ms_end) / (end - ms_end), 8)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn make_state(
    m: f64,
    age: f64,
    t_yr: f64,
    kind: ObjectKind,
    stage: Stage,
    mass: f64,
    lum: f64,
    rad: f64,
    teff: f64,
    ordinary: bool,
    stable: f64,
    hz_model: HzModel,
) -> StarState {
    StarState {
        mass_initial_msun: m,
        age_yr: age,
        t_yr,
        kind,
        stage,
        shining_by_fusion: kind == ObjectKind::Star && stage != Stage::PreMainSequence,
        is_ordinary_star: ordinary,
        mass_msun: mass,
        luminosity_lsun: lum,
        radius_rsun: rad,
        teff_k: teff,
        spectral_class: if kind == ObjectKind::Star {
            Some(spectral_class(teff))
        } else {
            None
        },
        habitable_zone: habitable_zone(lum, rad, mass, teff, stable, ordinary, hz_model),
        remnant: None,
        remnant_age_yr: None,
        black_hole: None,
    }
}

/// Full state of a star of initial mass m at an age (p1 3.2.12), default parameters except the
/// ones given (Kopparapu habitable zone).
pub fn star_state(
    m: f64,
    age: f64,
    birth_yr: Option<f64>,
    z: f64,
    proton_lifetime_yr: Option<f64>,
) -> AstroResult<StarState> {
    star_state_with(
        m,
        age,
        &StarParams {
            birth_yr,
            z,
            proton_lifetime_yr,
            ..StarParams::default()
        },
    )
}

/// Full state of a star of initial mass m at an age with explicit parameters.
pub fn star_state_with(m: f64, age: f64, p: &StarParams) -> AstroResult<StarState> {
    let m = positive("m", m)?;
    let age = non_negative("age", age)?;
    let z = non_negative("z", p.z)?;
    let tau = match p.proton_lifetime_yr {
        Some(t) => Some(positive("proton_lifetime_yr", t)?),
        None => None,
    };
    let birth = match p.birth_yr {
        None => (t_now() - age).max(EARLIEST_BIRTH_YR),
        Some(b) => non_negative("birth_yr", b)?,
    };
    let t_obs = birth + age;
    let gone = |t: f64| tau.is_some_and(|tau| t > PROTON_GONE_EFOLDS * tau);
    let decay = |mass: f64| tau.map_or(mass, |tau| mass * math::exp(-t_obs / tau));
    let hz = p.hz_model;
    let dead = |stage: Stage| {
        make_state(
            m,
            age,
            t_obs,
            ObjectKind::None,
            stage,
            0.0,
            0.0,
            0.0,
            0.0,
            false,
            0.0,
            hz,
        )
    };

    if m < H_BURNING_LIMIT {
        if gone(t_obs) {
            return Ok(dead(Stage::Decayed));
        }
        let mass = decay(m);
        // Burrows & Liebert-like cooling fit.
        let mut lum = 1e-3 * math::powf(m / 0.05, 2.5) * math::powf(age.max(1e6) / 1e8, -1.25);
        lum += proton_decay_luminosity(mass, tau);
        let rad = 0.1;
        let teff = T_SUN * math::powf(lum / (rad * rad), 0.25);
        let (kind, stage) = if m < DEUTERIUM_LIMIT {
            (ObjectKind::Planemo, Stage::Planemo)
        } else {
            (ObjectKind::BrownDwarf, Stage::BrownDwarf)
        };
        return Ok(make_state(
            m, age, t_obs, kind, stage, mass, lum, rad, teff, false, 0.0, hz,
        ));
    }

    let model = Model::from_params(p);
    let sched = schedule_model(m, model);
    let end = sched[sched.len() - 1].age_end;
    let light = |stage: Stage, x: f64| -> (f64, f64) {
        let (mut lum, mut teff) = stage_light(m, stage, x);
        lum *= model.l_scale;
        if stage == Stage::MainSequence {
            teff *= math::powf(model.l_scale, 0.25);
        }
        (lum, teff)
    };
    let blend_frac = match p.stage_blend_frac {
        Some(f) => Some(positive("stage_blend_frac", f)?.min(0.5)),
        None => None,
    };
    /// Just below 1: the end values of a stage.
    const STAGE_END_X: f64 = 1.0 - 1e-12;
    if age < end {
        for (k, span) in sched.iter().enumerate() {
            if age < span.age_end {
                let x = (age - span.age_start) / (span.age_end - span.age_start);
                let (mut lum, mut teff) = light(span.stage, x);
                if let (Some(f), true) = (blend_frac, k > 0) {
                    let w = blend_weight(age - span.age_start, f * (span.age_end - span.age_start));
                    (lum, teff) =
                        blend_light(light(sched[k - 1].stage, STAGE_END_X), (lum, teff), w);
                }
                let rad = radius_from_light(lum, teff);
                let ordinary = span.stage == Stage::MainSequence;
                let stable = if ordinary {
                    sched[1].age_end - age
                } else {
                    span.age_end - age
                };
                let mass = mass_on_stage(m, age, &sched, z);
                return Ok(make_state(
                    m,
                    age,
                    t_obs,
                    ObjectKind::Star,
                    span.stage,
                    mass,
                    lum,
                    rad,
                    teff,
                    ordinary,
                    stable,
                    hz,
                ));
            }
        }
    }

    let rem = remnant_raw(m, z);
    let cool = age - end;
    let mut out = match rem.kind {
        RemnantKind::None | RemnantKind::BrownDwarf => dead(Stage::Dispersed),
        RemnantKind::WhiteDwarf => {
            if gone(t_obs) {
                dead(Stage::Decayed)
            } else {
                let mass = decay(rem.mass_msun);
                let rad = white_dwarf_radius_raw(mass.max(1e-3));
                let mut lum = white_dwarf_luminosity(mass, cool, tau);
                let mut teff = T_SUN * math::powf(lum / (rad * rad), 0.25);
                if let Some(f) = blend_frac {
                    // The nebula's nucleus fades into the cooling track: blend over f of the
                    // last fusion stage's duration (radius is the white dwarf's from the start).
                    let last = &sched[sched.len() - 1];
                    let w = blend_weight(cool, f * (last.age_end - last.age_start));
                    (lum, teff) = blend_light(light(last.stage, STAGE_END_X), (lum, teff), w);
                }
                let (kind, stage) = if teff < BLACK_DWARF_TEFF_K {
                    (ObjectKind::BlackDwarf, Stage::BlackDwarf)
                } else {
                    (ObjectKind::WhiteDwarf, Stage::WhiteDwarf)
                };
                let stable = 0.64 * cool.max(1e5);
                make_state(
                    m, age, t_obs, kind, stage, mass, lum, rad, teff, false, stable, hz,
                )
            }
        }
        RemnantKind::NeutronStar => {
            if gone(t_obs) {
                dead(Stage::Decayed)
            } else {
                let mass = decay(rem.mass_msun);
                let rad = 12.0e3 / R_SUN;
                let t_surf = 1e6 * math::powf(1.0 + cool / 1e5, -0.5);
                let lum =
                    rad * rad * math::powi(t_surf / T_SUN, 4) + proton_decay_luminosity(mass, tau);
                let teff = T_SUN * math::powf(lum / (rad * rad), 0.25);
                make_state(
                    m,
                    age,
                    t_obs,
                    ObjectKind::NeutronStar,
                    Stage::NeutronStar,
                    mass,
                    lum,
                    rad,
                    teff,
                    false,
                    0.0,
                    hz,
                )
            }
        }
        RemnantKind::BlackHole => {
            // Black holes are not reduced by proton decay.
            let bh = black_hole_state(rem.mass_msun, t_obs, birth + end)?;
            let mass = bh.mass_msun;
            let lum = if mass > 0.0 {
                hawking_power_w(mass) / L_SUN
            } else {
                0.0
            };
            let (kind, stage) = if mass > 0.0 {
                (ObjectKind::BlackHole, Stage::BlackHole)
            } else {
                (ObjectKind::None, Stage::Evaporated)
            };
            let rad = bh.schwarzschild_radius_km * 1000.0 / R_SUN;
            let mut s = make_state(
                m, age, t_obs, kind, stage, mass, lum, rad, 0.0, false, 0.0, hz,
            );
            s.black_hole = Some(bh);
            s
        }
    };
    out.remnant = Some(rem);
    out.remnant_age_yr = Some(cool);
    Ok(out)
}
