//! Single-star evolution (p1 3.2): mass sets luminosity, lifetime, the stage schedule and the
//! remnant. This module is the single source of truth for a star's mass, luminosity, radius and
//! effective temperature over time (ARCHITECTURE.md 12 #4); `orbits` never derives its own.
//!
//! Fits are order-of-magnitude stellar-evolution relations anchored on known values; the
//! citations are kept next to each formula.

use super::consts::*;
use super::cosmology::{t_now, time_of_ln_scale};
use crate::error::{non_negative, positive, AstroResult};
use crate::util::{bisect_right, pow10};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use we_core::math;

// ------------------------------------------------------------------------------------------- enums

/// Evolutionary stage (p1 2.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    PreMainSequence,
    MainSequence,
    BlueDwarf,
    Subgiant,
    RedGiant,
    CoreHelium,
    AsymptoticGiant,
    PlanetaryNebula,
    BlueSupergiant,
    RedSupergiant,
    WolfRayet,
    BrownDwarf,
    /// \[NEW\] (p1 B15) a free-floating object below the deuterium-burning limit.
    Planemo,
    WhiteDwarf,
    BlackDwarf,
    NeutronStar,
    BlackHole,
    /// Pair-instability supernova: nothing left.
    Dispersed,
    /// Proton decay removed the object.
    Decayed,
    /// The black hole finished Hawking evaporation.
    Evaporated,
}

impl Stage {
    /// Snake-case name, as serialized.
    pub fn name(self) -> &'static str {
        match self {
            Stage::PreMainSequence => "pre_main_sequence",
            Stage::MainSequence => "main_sequence",
            Stage::BlueDwarf => "blue_dwarf",
            Stage::Subgiant => "subgiant",
            Stage::RedGiant => "red_giant",
            Stage::CoreHelium => "core_helium",
            Stage::AsymptoticGiant => "asymptotic_giant",
            Stage::PlanetaryNebula => "planetary_nebula",
            Stage::BlueSupergiant => "blue_supergiant",
            Stage::RedSupergiant => "red_supergiant",
            Stage::WolfRayet => "wolf_rayet",
            Stage::BrownDwarf => "brown_dwarf",
            Stage::Planemo => "planemo",
            Stage::WhiteDwarf => "white_dwarf",
            Stage::BlackDwarf => "black_dwarf",
            Stage::NeutronStar => "neutron_star",
            Stage::BlackHole => "black_hole",
            Stage::Dispersed => "dispersed",
            Stage::Decayed => "decayed",
            Stage::Evaporated => "evaporated",
        }
    }
    /// A fusion stage of the schedule (pre-MS included).
    pub fn is_fusion_schedule(self) -> bool {
        matches!(
            self,
            Stage::PreMainSequence
                | Stage::MainSequence
                | Stage::BlueDwarf
                | Stage::Subgiant
                | Stage::RedGiant
                | Stage::CoreHelium
                | Stage::AsymptoticGiant
                | Stage::PlanetaryNebula
                | Stage::BlueSupergiant
                | Stage::RedSupergiant
                | Stage::WolfRayet
        )
    }
}

/// What kind of object a star state describes (p1 2.2, B2: no stage names in `kind`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind {
    Star,
    BrownDwarf,
    /// \[NEW\] below the deuterium limit (p1 B15).
    Planemo,
    WhiteDwarf,
    BlackDwarf,
    NeutronStar,
    BlackHole,
    None,
}

/// Remnant kind (p1 3.2.7).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemnantKind {
    BrownDwarf,
    WhiteDwarf,
    NeutronStar,
    BlackHole,
    None,
}

/// How a star ended.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Death {
    None,
    EnvelopeLoss,
    CoreCollapseSupernova,
    DirectCollapse,
    PairInstabilitySupernova,
}

/// White-dwarf core composition.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WdCore {
    Helium,
    CarbonOxygen,
    OxygenNeon,
}

/// Harvard spectral class from Teff (p1 3.2.11).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SpectralClass {
    O,
    B,
    A,
    F,
    G,
    K,
    M,
}

impl SpectralClass {
    pub const ALL: [SpectralClass; 7] = [
        SpectralClass::O,
        SpectralClass::B,
        SpectralClass::A,
        SpectralClass::F,
        SpectralClass::G,
        SpectralClass::K,
        SpectralClass::M,
    ];
}

/// Black-hole status. p1 B14: Python's "growing_or_stable" is `Stable` (no accretion unless
/// [`Accretion`] is given).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BhStatus {
    Stable,
    /// \[NEW\] growing by accretion (only with an [`Accretion`] model).
    Growing,
    Evaporating,
    Evaporated,
    /// Census holes before the first stars.
    NotFormed,
}

/// Habitable-zone model (p1 8.3).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HzModel {
    /// Python model: S_eff = 1.1 (inner) and 0.53 (outer), no Teff dependence (Kasting et al. 1993).
    Kasting93,
    /// \[NEW\] Teff-dependent edges of Kopparapu et al. 2014 (1 Earth mass). Default.
    #[default]
    Kopparapu14,
}

// ----------------------------------------------------------------------------------------- structs

/// Liquid-water habitable zone of an object (p1 2.3, 3.2.9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HabitableZone {
    pub model: HzModel,
    /// Conservative inner edge (runaway / moist greenhouse), AU.
    pub inner_au: f64,
    /// Conservative outer edge (maximum greenhouse), AU.
    pub outer_au: f64,
    /// \[NEW\] Optimistic inner edge (recent Venus), AU; equals `inner_au` under Kasting93.
    pub optimistic_inner_au: f64,
    /// \[NEW\] Optimistic outer edge (early Mars), AU; equals `outer_au` under Kasting93.
    pub optimistic_outer_au: f64,
    /// How long this zone stays where it is, yr.
    pub stable_yr: f64,
    /// Outer edge inside the fluid Roche limit of an Earth-density planet.
    pub inside_roche_limit: bool,
    /// Usable: ordinary main-sequence star, outside Roche, stable >= 1e9 yr.
    pub long_lived: bool,
}

/// Remnant of a star (p1 3.2.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remnant {
    pub kind: RemnantKind,
    pub mass_msun: f64,
    pub death: Death,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<WdCore>,
}

/// A black hole at some cosmic time (p1 3.2.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlackHoleState {
    pub mass_msun: f64,
    pub status: BhStatus,
    pub evaporation_start_yr: f64,
    pub evaporation_end_yr: f64,
    /// None when the mass is 0.
    pub hawking_temperature_k: Option<f64>,
    pub schwarzschild_radius_km: f64,
}

/// Full state of one object of initial mass m at an age (p1 2.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarState {
    pub mass_initial_msun: f64,
    pub age_yr: f64,
    /// Cosmic time of the observation (birth + age).
    pub t_yr: f64,
    pub kind: ObjectKind,
    pub stage: Stage,
    /// kind == Star and stage != PreMainSequence.
    pub shining_by_fusion: bool,
    /// stage == MainSequence.
    pub is_ordinary_star: bool,
    /// Current mass (wind loss, proton decay, evaporation), Msun.
    pub mass_msun: f64,
    pub luminosity_lsun: f64,
    pub radius_rsun: f64,
    /// Photospheric temperature, K. p1 B2: 0 for black holes (the Hawking temperature is in
    /// `black_hole.hawking_temperature_k`; [`horizon_blackbody_teff`] gives the horizon emitter).
    pub teff_k: f64,
    /// Only for kind == Star.
    pub spectral_class: Option<SpectralClass>,
    /// p1 B13: None when the object gives no light.
    pub habitable_zone: Option<HabitableZone>,
    /// Present once the star has died.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remnant: Option<Remnant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remnant_age_yr: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub black_hole: Option<BlackHoleState>,
}

/// One span of the stage schedule.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageSpan {
    pub stage: Stage,
    pub age_start: f64,
    pub age_end: f64,
}

/// \[NEW\] Accretion of a black hole: e-folding growth until a cosmic time (p1 B14).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accretion {
    /// e-folding time of the mass, yr (Salpeter time 4.5e7 yr at the Eddington rate / Eddington ratio).
    pub efold_yr: f64,
    /// Growth stops at this cosmic time (fuel gone), yr.
    pub until_yr: f64,
}

/// Parameters of [`star_state_with`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct StarParams {
    /// Birth time (cosmic yr). None: seen today, or born at 1e8 yr if older than that allows.
    pub birth_yr: Option<f64>,
    /// Metallicity (mass fraction).
    pub z: f64,
    /// None = stable protons.
    pub proton_lifetime_yr: Option<f64>,
    pub hz_model: HzModel,
    /// \[NEW\] (p1 8.7) metallicity changes luminosity and main-sequence lifetime. Off by default
    /// (the Python model ignores metallicity except for remnants, B12).
    pub metallicity_scaling: bool,
    /// \[NEW\] (p1 B4) smooth stage transitions: for the first `f` of each stage (fraction of the
    /// stage's duration, clamped to (0, 0.5]) L and Teff are blended (log L and Teff, smoothstep)
    /// from the end values of the previous stage, so radius and habitable zone no longer jump at
    /// the subgiant/red-giant, helium-flash and nebula/white-dwarf boundaries. The stage label
    /// still changes at the boundary (HostStarStageChanged is unaffected). None = exact Python
    /// fidelity (default).
    pub stage_blend_frac: Option<f64>,
}

impl Default for StarParams {
    fn default() -> StarParams {
        StarParams {
            birth_yr: None,
            z: Z_SUN,
            proton_lifetime_yr: Some(DEFAULT_PROTON_LIFETIME_YR),
            hz_model: HzModel::Kopparapu14,
            metallicity_scaling: false,
            stage_blend_frac: None,
        }
    }
}

/// Smoothstep weight of the blend window, 0 at the boundary and 1 at its end.
fn blend_weight(dt: f64, window: f64) -> f64 {
    if !(window > 0.0) || dt >= window {
        return 1.0;
    }
    let x = (dt / window).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Blend (L, Teff) from the previous stage's end values: log-linear in L, linear in Teff.
fn blend_light(prev: (f64, f64), cur: (f64, f64), w: f64) -> (f64, f64) {
    if w >= 1.0 || !(prev.0 > 0.0) || !(cur.0 > 0.0) {
        return cur;
    }
    let lum = math::exp(math::ln(prev.0) + w * (math::ln(cur.0) - math::ln(prev.0)));
    (lum, prev.1 + w * (cur.1 - prev.1))
}

// ------------------------------------------------------------------------------------ MS relations

/// Main-sequence luminosity, Lsun: a piecewise power law made continuous (p1 3.2.1).
/// Textbook 0.23 M^2.3, M^4, 1.4 M^3.5, 32000 M, constants rescaled for continuity.
pub fn ms_luminosity(m: f64) -> AstroResult<f64> {
    let m = positive("m", m)?;
    Ok(ms_luminosity_raw(m))
}

pub(crate) fn ms_luminosity_raw(m: f64) -> f64 {
    if m < 0.43 {
        math::powi(0.43, 4) * math::powf(m / 0.43, 2.3)
    } else if m < 2.0 {
        math::powi(m, 4)
    } else if m < 55.0 {
        16.0 * math::powf(m / 2.0, 3.5)
    } else {
        16.0 * math::powf(27.5, 3.5) * (m / 55.0)
    }
}

/// Main-sequence radius, Rsun: m^0.8 (m <= 1) else m^0.57.
pub fn ms_radius(m: f64) -> f64 {
    if m <= 1.0 {
        math::powf(m, 0.8)
    } else {
        math::powf(m, 0.57)
    }
}

/// (mass Msun, main-sequence lifetime yr), p1 3.2.3 reference table.
pub const LIFETIME_TABLE: [(f64, f64); 19] = [
    (0.08, 1.2e13),
    (0.10, 6.0e12),
    (0.20, 1.2e12),
    (0.30, 4.5e11),
    (0.50, 7.0e10),
    (0.80, 1.9e10),
    (1.00, 1.0e10),
    (1.50, 2.7e9),
    (2.00, 1.1e9),
    (3.00, 3.5e8),
    (5.00, 1.0e8),
    (8.00, 3.6e7),
    (10.0, 2.4e7),
    (15.0, 1.2e7),
    (25.0, 7.0e6),
    (40.0, 4.6e6),
    (60.0, 3.6e6),
    (100.0, 3.0e6),
    (150.0, 2.7e6),
];

fn log_table() -> &'static ([f64; 19], [f64; 19]) {
    static T: OnceLock<([f64; 19], [f64; 19])> = OnceLock::new();
    T.get_or_init(|| {
        let mut lm = [0.0; 19];
        let mut lt = [0.0; 19];
        for (i, (m, t)) in LIFETIME_TABLE.iter().enumerate() {
            lm[i] = math::log10(*m);
            lt[i] = math::log10(*t);
        }
        (lm, lt)
    })
}

/// Hydrogen-burning lifetime, yr: log-log interpolation, masses clamped to [0.08, 150].
pub fn ms_lifetime(m: f64) -> AstroResult<f64> {
    let m = positive("m", m)?;
    Ok(ms_lifetime_raw(m))
}

pub(crate) fn ms_lifetime_raw(m: f64) -> f64 {
    let (lm, lt) = log_table();
    let x = math::log10(m.clamp(H_BURNING_LIMIT, M_MAX));
    let i = bisect_right(lm, x).saturating_sub(1).min(lm.len() - 2);
    let f = (x - lm[i]) / (lm[i + 1] - lm[i]);
    pow10(lt[i] + f * (lt[i + 1] - lt[i]))
}

/// Kelvin-Helmholtz pre-main-sequence duration 4e7 m^-1.2 yr.
pub fn pre_ms_time(m: f64) -> f64 {
    4e7 * math::powf(m, -1.2)
}

// ---------------------------------------------------------------------------------------- schedule

/// Model scalings applied on top of the Python fits (\[NEW\] metallicity scaling, p1 8.7).
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Model {
    pub l_scale: f64,
    pub t_scale: f64,
}

impl Model {
    pub const BASE: Model = Model { l_scale: 1.0, t_scale: 1.0 };
    /// \[NEW\] \[unverified\] L ~ (Z/Zsun)^-0.16 and t_MS ~ (Z/Zsun)^0.13, a rough fit to SSE tracks
    /// (Hurley et al. 2000): a 1 Msun star at Z = 0.001 is ~1.6x brighter and lives ~0.7x as long.
    pub fn from_params(p: &StarParams) -> Model {
        if !p.metallicity_scaling {
            return Model::BASE;
        }
        let zr = (p.z / Z_SUN).max(1e-4);
        Model { l_scale: math::powf(zr, -0.16), t_scale: math::powf(zr, 0.13) }
    }
}

/// Ordered stage spans from birth to death (p1 3.2.5).
pub fn schedule(m: f64) -> Vec<StageSpan> {
    schedule_model(m, Model::BASE)
}

pub(crate) fn schedule_model(m: f64, model: Model) -> Vec<StageSpan> {
    let tp = pre_ms_time(m);
    let ms = ms_lifetime_raw(m) * model.t_scale;
    let parts: &[(Stage, f64)] = if m < 0.25 {
        &[(Stage::BlueDwarf, 0.05)]
    } else if m < 0.5 {
        &[(Stage::Subgiant, 0.05), (Stage::RedGiant, 0.05)]
    } else if m < 8.0 {
        &[
            (Stage::Subgiant, 0.07),
            (Stage::RedGiant, 0.05),
            (Stage::CoreHelium, 0.012),
            (Stage::AsymptoticGiant, 0.002),
            (Stage::PlanetaryNebula, -2e4), // fixed 2e4 yr (negative marks "absolute")
        ]
    } else if m < 40.0 {
        &[(Stage::BlueSupergiant, 0.09), (Stage::RedSupergiant, 0.01)]
    } else {
        &[(Stage::BlueSupergiant, 0.07), (Stage::WolfRayet, 0.03)]
    };
    let mut out = Vec::with_capacity(2 + parts.len());
    out.push(StageSpan { stage: Stage::PreMainSequence, age_start: 0.0, age_end: tp });
    out.push(StageSpan { stage: Stage::MainSequence, age_start: tp, age_end: tp + ms });
    let mut age = tp + ms;
    for &(stage, f) in parts {
        let span = if f < 0.0 { -f } else { f * ms };
        out.push(StageSpan { stage, age_start: age, age_end: age + span });
        age += span;
    }
    out
}

/// End of the last fusion span.
pub fn death_age(m: f64) -> f64 {
    schedule(m).last().map_or(0.0, |s| s.age_end)
}

#[cfg(test)]
pub(crate) fn death_age_model(m: f64, model: Model) -> f64 {
    schedule_model(m, model).last().map_or(0.0, |s| s.age_end)
}

/// Initial-final mass relation, three-piece fit near Cummings et al. 2018 with a low-mass
/// extension (p1 3.2.7). B11: the small jump at 3.6 Msun (0.8572 -> 0.8562) is kept.
pub fn white_dwarf_mass(m: f64) -> f64 {
    if m < 0.5 {
        0.94 * m
    } else if m < 0.83 {
        0.47 + (m - 0.5) * (0.5554 - 0.47) / 0.33
    } else if m < 2.85 {
        0.080 * m + 0.489
    } else if m < 3.60 {
        0.187 * m + 0.184
    } else if m < 7.20 {
        0.107 * m + 0.471
    } else {
        (1.241 + (m - 7.2) * (1.38 - 1.241) / 0.8).min(1.38)
    }
}

/// Remnant kind and mass, and how the star ended (p1 3.2.7).
pub fn remnant_of(m: f64, z: f64) -> AstroResult<Remnant> {
    let m = positive("m", m)?;
    let z = non_negative("z", z)?;
    Ok(remnant_raw(m, z))
}

pub(crate) fn remnant_raw(m: f64, z: f64) -> Remnant {
    if m < H_BURNING_LIMIT {
        return Remnant { kind: RemnantKind::BrownDwarf, mass_msun: m, death: Death::None, core: None };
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
    let death = if m < 40.0 { Death::CoreCollapseSupernova } else { Death::DirectCollapse };
    Remnant { kind: RemnantKind::BlackHole, mass_msun: bh.max(3.0), death, core: None }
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

fn white_dwarf_radius_raw(m: f64) -> f64 {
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
    let thermal = if x > 700.0 { 0.0 } else { m * math::powf(8.8e6 / age, 1.4) * math::exp(-x) };
    thermal + proton_decay_luminosity(m, tau_p)
}

/// Schwarzschild radius, km (1 Msun -> 2.953 km).
pub fn schwarzschild_radius_km(m: f64) -> AstroResult<f64> {
    Ok(schwarzschild_raw(non_negative("m", m)?))
}

fn schwarzschild_raw(m: f64) -> f64 {
    2.0 * G * m * M_SUN / (C * C) / 1000.0
}

/// Hawking temperature hbar c^3 / (8 pi G M k_B), K (1 Msun -> 6.17e-8 K).
pub fn hawking_temperature(m: f64) -> AstroResult<f64> {
    Ok(hawking_temperature_raw(positive("m", m)?))
}

fn hawking_temperature_raw(m: f64) -> f64 {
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
        (m_peak * math::cbrt(1.0 - (t - start) / life), BhStatus::Evaporating)
    };
    Ok(BlackHoleState {
        mass_msun: mass,
        status,
        evaporation_start_yr: start,
        evaporation_end_yr: end,
        hawking_temperature_k: if mass > 0.0 { Some(hawking_temperature_raw(mass)) } else { None },
        schwarzschild_radius_km: schwarzschild_raw(mass),
    })
}

/// Blackbody temperature of a horizon-area emitter of the hole's luminosity (p1 B2: only on request).
pub fn horizon_blackbody_teff(state: &StarState) -> f64 {
    if state.luminosity_lsun > 0.0 && state.radius_rsun > 0.0 {
        T_SUN * math::powf(state.luminosity_lsun / (state.radius_rsun * state.radius_rsun), 0.25)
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

fn end_ms_luminosity(lm: f64) -> f64 {
    lm / (1.0 + 0.4 * (1.0 - 1.0 / 0.457))
}

/// Giant-branch climb: L grows as 1/(time left), so most of the time is spent faint.
fn fuel_limited(low: f64, high: f64, x: f64) -> f64 {
    low / (1.0 - x * (1.0 - low / high))
}

/// (L Lsun, Teff K) at fraction x of a stage (p1 3.2.6). Stages outside the fusion schedule give (0, 0).
pub fn stage_light(m: f64, stage: Stage, x: f64) -> (f64, f64) {
    let lm = ms_luminosity_raw(m);
    let rm = ms_radius(m);
    let tm = T_SUN * math::powf(lm / (rm * rm), 0.25);
    let lend = end_ms_luminosity(lm);
    match stage {
        Stage::PreMainSequence => (lm * (1.0 + 5.0 * (1.0 - x) * (1.0 - x)), 0.8 * tm + 0.2 * tm * x),
        Stage::MainSequence => {
            let lum = lm / (1.0 + 0.4 * (1.0 - x / 0.457));
            let rad = rm * math::powf(lum / lm, 0.3);
            (lum, T_SUN * math::powf(lum / (rad * rad), 0.25))
        }
        Stage::BlueDwarf => (lend * (1.0 + 9.0 * x), tm * (1.0 + 1.2 * x)),
        Stage::Subgiant => (lend * (1.0 + 2.0 * x), tm * (1.0 - 0.25 * x)),
        Stage::RedGiant => {
            let tip = if m < 0.5 { 300.0 } else { (5.0 * lend).max(2400.0) };
            let low = 3.0 * lend;
            let hi = tip.max(low);
            let lum = fuel_limited(low, hi, x);
            (lum, 4800.0 - 1600.0 * math::ln(lum / low) / math::ln(hi / low).max(1e-9))
        }
        Stage::CoreHelium => ((1.5 * lend).max(50.0), 5000.0 + (300.0 * m).min(2000.0)),
        Stage::AsymptoticGiant => {
            let low = (1.5 * lend).max(50.0);
            let high = low.max(5000.0 * math::powf(m, 1.2));
            let lum = fuel_limited(low, high, x);
            (lum, 3200.0 - 400.0 * math::ln(lum / low) / math::ln(high / low).max(1e-9))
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

// ------------------------------------------------------------------------------- habitable zone

/// Kopparapu et al. 2014 S_eff polynomial coefficients (S_sun, a, b, c, d), 1 Earth mass.
/// \[unverified\] (spec p1 8.3 asks to verify before freezing).
pub const KOPPARAPU_RUNAWAY: [f64; 5] = [1.107, 1.332e-4, 1.580e-8, -8.308e-12, -1.931e-15];
pub const KOPPARAPU_MAX_GREENHOUSE: [f64; 5] = [0.356, 6.171e-5, 1.698e-9, -3.198e-12, -5.575e-16];
pub const KOPPARAPU_RECENT_VENUS: [f64; 5] = [1.776, 2.136e-4, 2.533e-8, -1.332e-11, -3.097e-15];
pub const KOPPARAPU_EARLY_MARS: [f64; 5] = [0.320, 5.547e-5, 1.526e-9, -2.874e-12, -5.011e-16];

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
fn mass_on_stage(m: f64, age: f64, sched: &[StageSpan], z: f64) -> f64 {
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
fn make_state(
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
        spectral_class: if kind == ObjectKind::Star { Some(spectral_class(teff)) } else { None },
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
    star_state_with(m, age, &StarParams { birth_yr, z, proton_lifetime_yr, ..StarParams::default() })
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
        make_state(m, age, t_obs, ObjectKind::None, stage, 0.0, 0.0, 0.0, 0.0, false, 0.0, hz)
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
        return Ok(make_state(m, age, t_obs, kind, stage, mass, lum, rad, teff, false, 0.0, hz));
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
                    (lum, teff) = blend_light(light(sched[k - 1].stage, STAGE_END_X), (lum, teff), w);
                }
                let rad = radius_from_light(lum, teff);
                let ordinary = span.stage == Stage::MainSequence;
                let stable = if ordinary { sched[1].age_end - age } else { span.age_end - age };
                let mass = mass_on_stage(m, age, &sched, z);
                return Ok(make_state(
                    m, age, t_obs, ObjectKind::Star, span.stage, mass, lum, rad, teff, ordinary, stable, hz,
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
                make_state(m, age, t_obs, kind, stage, mass, lum, rad, teff, false, stable, hz)
            }
        }
        RemnantKind::NeutronStar => {
            if gone(t_obs) {
                dead(Stage::Decayed)
            } else {
                let mass = decay(rem.mass_msun);
                let rad = 12.0e3 / R_SUN;
                let t_surf = 1e6 * math::powf(1.0 + cool / 1e5, -0.5);
                let lum = rad * rad * math::powi(t_surf / T_SUN, 4) + proton_decay_luminosity(mass, tau);
                let teff = T_SUN * math::powf(lum / (rad * rad), 0.25);
                make_state(
                    m, age, t_obs, ObjectKind::NeutronStar, Stage::NeutronStar, mass, lum, rad, teff, false, 0.0, hz,
                )
            }
        }
        RemnantKind::BlackHole => {
            // Black holes are not reduced by proton decay.
            let bh = black_hole_state(rem.mass_msun, t_obs, birth + end)?;
            let mass = bh.mass_msun;
            let lum = if mass > 0.0 { hawking_power_w(mass) / L_SUN } else { 0.0 };
            let (kind, stage) = if mass > 0.0 {
                (ObjectKind::BlackHole, Stage::BlackHole)
            } else {
                (ObjectKind::None, Stage::Evaporated)
            };
            let rad = bh.schwarzschild_radius_km * 1000.0 / R_SUN;
            let mut s = make_state(m, age, t_obs, kind, stage, mass, lum, rad, 0.0, false, 0.0, hz);
            s.black_hole = Some(bh);
            s
        }
    };
    out.remnant = Some(rem);
    out.remnant_age_yr = Some(cool);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, rel: f64) -> bool {
        (a - b).abs() <= rel * b.abs()
    }
    fn kasting() -> StarParams {
        StarParams { hz_model: HzModel::Kasting93, ..StarParams::default() }
    }

    #[test]
    fn sun_today() {
        let s = star_state_with(1.0, 4.57e9, &kasting()).unwrap();
        assert_eq!(s.stage, Stage::MainSequence);
        assert!(close(s.luminosity_lsun, 0.9965, 0.03), "{}", s.luminosity_lsun);
        assert!(close(s.teff_k, 5770.0, 0.02));
        assert!(close(s.radius_rsun, 0.999, 0.01), "{}", s.radius_rsun);
        let hz = s.habitable_zone.clone().unwrap();
        assert!(close(hz.inner_au, 0.9518, 1e-3), "{}", hz.inner_au);
        assert!(close(hz.outer_au, 1.3712, 1e-3), "{}", hz.outer_au);
        assert!(close(hz.stable_yr, 5.47e9, 0.01));
        assert!(hz.long_lived);
        assert_eq!(ms_lifetime(1.0).unwrap(), 1e10);
        let young = star_state(1.0, 4e7 + 1e6, None, Z_SUN, Some(1e37)).unwrap();
        assert!(close(young.luminosity_lsun, 0.71, 0.03), "{}", young.luminosity_lsun);
        assert!(close(remnant_of(1.0, Z_SUN).unwrap().mass_msun, 0.57, 0.06));
        // Kopparapu default: inner edge near 0.95-1.0 AU, outer near 1.67 AU for the Sun.
        let k = star_state(1.0, 4.57e9, None, Z_SUN, Some(1e37)).unwrap().habitable_zone.unwrap();
        assert!(k.inner_au > 0.9 && k.inner_au < 1.05, "{}", k.inner_au);
        assert!(k.outer_au > 1.6 && k.outer_au < 1.75, "{}", k.outer_au);
        assert!(k.optimistic_inner_au < k.inner_au && k.optimistic_outer_au > k.outer_au);
    }

    #[test]
    fn monotone_relations() {
        let mut prev_l = 0.0;
        let mut prev_t = f64::INFINITY;
        for i in 0..301 {
            let m = math::exp(math::ln(0.08) + (math::ln(150.0) - math::ln(0.08)) * i as f64 / 300.0);
            let l = ms_luminosity(m).unwrap();
            let t = ms_lifetime(m).unwrap();
            assert!(l > prev_l && t < prev_t, "m = {m}");
            prev_l = l;
            prev_t = t;
        }
        assert!(close(ms_luminosity(2.06).unwrap(), 25.4, 0.35));
        assert!(close(ms_luminosity(10.0).unwrap(), 4472.1, 1e-4));
        assert!(close(ms_luminosity(55.0).unwrap(), 1.745e6, 1e-3));
        assert!(close(ms_luminosity(100.0).unwrap(), 3.173e6, 1e-3));
        assert!(close(ms_lifetime(0.1).unwrap(), 6e12, 0.01));
        assert!(ms_lifetime(0.12).unwrap() > 1e12);
        assert!(ms_lifetime(20.0).unwrap() < 1.2e7);
    }

    #[test]
    fn compact_objects() {
        assert!(close(chandrasekhar_mass(2.0).unwrap(), 1.4575, 1e-12));
        assert!(close(white_dwarf_radius(0.6).unwrap(), 0.0128, 0.08));
        assert!(close(schwarzschild_radius_km(1.0).unwrap(), 2.953, 1e-3));
        assert!(close(hawking_temperature(1.0).unwrap(), 6.17e-8, 0.005));
        assert!(close(hawking_lifetime_yr(1.0).unwrap(), 2.1e67, 0.02));
        assert!(close(evaporation_start_yr(10.0).unwrap(), 3.588e11, 0.01));
    }

    #[test]
    fn remnants() {
        let r = |m: f64, z: f64| remnant_of(m, z).unwrap();
        assert_eq!(r(0.3, Z_SUN).core, Some(WdCore::Helium));
        assert!(close(r(0.3, Z_SUN).mass_msun, 0.282, 1e-3));
        assert!(close(r(0.6, Z_SUN).mass_msun, 0.4959, 1e-3));
        assert!(close(r(3.0, Z_SUN).mass_msun, 0.745, 1e-3));
        assert!(close(r(7.5, Z_SUN).mass_msun, 1.2931, 1e-3));
        assert_eq!(r(7.5, Z_SUN).core, Some(WdCore::OxygenNeon));
        assert_eq!(r(1.0, Z_SUN).kind, RemnantKind::WhiteDwarf);
        assert!(r(7.9, Z_SUN).mass_msun < CHANDRASEKHAR);
        assert_eq!(r(12.0, Z_SUN).kind, RemnantKind::NeutronStar);
        assert!(close(r(12.0, Z_SUN).mass_msun, 1.29, 1e-9));
        assert!(close(r(24.0, Z_SUN).mass_msun, 1.65, 1e-9));
        assert_eq!(r(35.0, Z_SUN).kind, RemnantKind::BlackHole);
        assert!(close(r(30.0, Z_SUN).mass_msun, 7.5, 1e-12));
        assert!(close(r(50.0, Z_SUN).mass_msun, 12.5, 1e-12));
        assert_eq!(r(100.0, Z_SUN).death, Death::DirectCollapse);
        assert!(close(r(100.0, Z_SUN).mass_msun, 20.0, 1e-12));
        assert_eq!(r(200.0, 1e-4).kind, RemnantKind::None);
        assert_eq!(r(200.0, 1e-4).death, Death::PairInstabilitySupernova);
    }

    #[test]
    fn white_and_black_dwarfs() {
        let wd = star_state(1.0, 1.3e10, None, Z_SUN, Some(1e37)).unwrap();
        assert_eq!(wd.kind, ObjectKind::WhiteDwarf);
        assert!(!wd.is_ordinary_star && !wd.shining_by_fusion);
        assert!(!wd.habitable_zone.unwrap().long_lived);
        let end = death_age(1.0);
        let s = star_state(1.0, end + 1e10, Some(1e9), Z_SUN, Some(1e37)).unwrap();
        assert!(s.luminosity_lsun > 1e-6 && s.luminosity_lsun < 1e-3, "{}", s.luminosity_lsun);
        assert!(close(s.luminosity_lsun, 3.0e-5, 0.05), "{}", s.luminosity_lsun);
        assert!(close(s.teff_k, 3753.0, 0.02), "{}", s.teff_k);
        assert!(close(s.mass_msun, 0.569, 1e-3));
        let bd = star_state(1.0, 1e30, Some(1e9), Z_SUN, Some(1e37)).unwrap();
        assert_eq!(bd.stage, Stage::BlackDwarf);
        assert!(bd.teff_k > 0.03 && bd.teff_k < 0.12, "{}", bd.teff_k);
        assert_eq!(star_state(1.0, 1e41, Some(1e9), Z_SUN, Some(1e37)).unwrap().stage, Stage::Decayed);
        assert_eq!(star_state(1.0, 1e41, Some(1e9), Z_SUN, None).unwrap().stage, Stage::BlackDwarf);
    }

    #[test]
    fn black_holes() {
        let s = black_hole_state(10.0, 1e11, 1e10).unwrap();
        assert_eq!(s.status, BhStatus::Stable);
        assert!(s.evaporation_start_yr > t_now());
        let mid = 0.5 * (s.evaporation_start_yr + s.evaporation_end_yr);
        let m = black_hole_state(10.0, mid, 1e10).unwrap();
        assert!((m.mass_msun - 10.0 * math::cbrt(0.5)).abs() < 1e-6);
        assert_eq!(black_hole_state(10.0, 1e72, 1e10).unwrap().status, BhStatus::Evaporated);
        assert!(black_hole_state(0.0, 1.0, 1.0).is_err());
        let grown = black_hole_state_with(10.0, 2e9, 1e9, Some(Accretion { efold_yr: 1e9, until_yr: 3e9 })).unwrap();
        assert_eq!(grown.status, BhStatus::Growing);
        assert!(close(grown.mass_msun, 10.0 * math::exp(1.0), 1e-9));
    }

    #[test]
    fn default_birth_lets_objects_die() {
        assert_eq!(star_state(30.0, 1e100, None, Z_SUN, Some(1e37)).unwrap().stage, Stage::Evaporated);
        assert_eq!(star_state(1.0, 1e40, None, Z_SUN, Some(1e37)).unwrap().stage, Stage::Decayed);
        assert!(star_state(1.0, 1e9, Some(-1.0), Z_SUN, Some(1e37)).is_err());
        assert!(star_state(-1.0, 1e9, None, Z_SUN, None).is_err());
        assert!(star_state(f64::NAN, 1e9, None, Z_SUN, None).is_err());
    }

    #[test]
    fn proton_decay_applied_once() {
        for &t in &[1e36, 1e37, 3e37] {
            let s = star_state(1.0, t - 1e9, Some(1e9), Z_SUN, Some(1e37)).unwrap();
            let want = s.mass_msun * M_SUN * C * C / (1e37 * YEAR) / L_SUN;
            assert!(close(s.luminosity_lsun, want, 1e-6), "{t}: {} vs {want}", s.luminosity_lsun);
        }
        assert_eq!(star_state(0.05, 1e45, Some(1e9), Z_SUN, Some(1e37)).unwrap().stage, Stage::Decayed);
        assert!(star_state(0.05, 1e37, Some(1e9), Z_SUN, Some(1e37)).unwrap().mass_msun < 0.05);
        assert_eq!(star_state(0.05, 1e37, Some(1e9), Z_SUN, None).unwrap().mass_msun, 0.05);
    }

    #[test]
    fn giant_mass_loss_and_stage_table() {
        let sched = schedule(1.0);
        let rg = sched.iter().find(|s| s.stage == Stage::RedGiant).unwrap();
        let age = rg.age_start + 0.999 * (rg.age_end - rg.age_start);
        let m = star_state(1.0, age, None, Z_SUN, Some(1e37)).unwrap().mass_msun;
        assert!(m > 0.7 && m < 0.95, "{m}");
        assert_eq!(star_state(1.0, 5e9, None, Z_SUN, Some(1e37)).unwrap().mass_msun, 1.0);
        let expect = [
            (Stage::PreMainSequence, 2.25, 5194.8, 1.852, 1.0),
            (Stage::MainSequence, 1.0391, 5794.2, 1.0116, 1.0),
            (Stage::Subgiant, 3.8115, 5050.5, 2.550, 0.99999),
            (Stage::RedGiant, 11.407, 4617.0, 5.279, 0.9725),
            (Stage::CoreHelium, 50.0, 5300.0, 8.387, 0.7366),
            (Stage::AsymptoticGiant, 99.010, 3140.7, 33.61, 0.5941),
            (Stage::PlanetaryNebula, 4552.0, 100000.0, 0.2248, 0.5690),
        ];
        for (stage, l, t, r, mass) in expect {
            let sp = sched.iter().find(|s| s.stage == stage).unwrap();
            let s = star_state(1.0, 0.5 * (sp.age_start + sp.age_end), None, Z_SUN, Some(1e37)).unwrap();
            assert_eq!(s.stage, stage);
            assert!(close(s.luminosity_lsun, l, 2e-3), "{stage:?} L {}", s.luminosity_lsun);
            assert!(close(s.teff_k, t, 2e-3), "{stage:?} T {}", s.teff_k);
            assert!(close(s.radius_rsun, r, 3e-3), "{stage:?} R {}", s.radius_rsun);
            assert!(close(s.mass_msun, mass, 2e-3), "{stage:?} M {}", s.mass_msun);
        }
        let ages: Vec<f64> = sched.iter().map(|s| s.age_end).collect();
        assert!(close(ages[6], 1.138002e10, 1e-6), "{}", ages[6]);
    }

    #[test]
    fn remnant_references() {
        let ns = star_state(15.0, death_age(15.0) + 1e6, None, Z_SUN, Some(1e37)).unwrap();
        assert!(close(ns.mass_msun, 1.38, 1e-3));
        assert!(close(ns.luminosity_lsun, 2.215e-3, 0.01), "{}", ns.luminosity_lsun);
        assert!(close(ns.teff_k, 3.015e5, 0.01));
        let bh = star_state(30.0, death_age(30.0) + 1e6, None, Z_SUN, Some(1e37)).unwrap();
        let b = bh.black_hole.unwrap();
        assert!(close(bh.mass_msun, 7.5, 1e-9));
        assert!(close(b.schwarzschild_radius_km, 22.15, 1e-3));
        assert!(close(b.hawking_temperature_k.unwrap(), 8.23e-9, 0.005));
        assert!(close(b.evaporation_end_yr, 8.84e69, 0.01));
        let bd = star_state(0.05, 1e9, None, Z_SUN, Some(1e37)).unwrap();
        assert!(close(bd.luminosity_lsun, 5.623e-5, 1e-3));
        assert!(close(bd.teff_k, 1580.6, 1e-3));
        assert_eq!(star_state(0.005, 1e9, None, Z_SUN, None).unwrap().kind, ObjectKind::Planemo);
    }

    #[test]
    fn metallicity_scaling_is_opt_in() {
        let base = star_state(1.0, 4.57e9, None, 0.001, None).unwrap();
        let sun = star_state(1.0, 4.57e9, None, Z_SUN, None).unwrap();
        assert_eq!(base.luminosity_lsun, sun.luminosity_lsun);
        let p = StarParams { z: 0.001, metallicity_scaling: true, proton_lifetime_yr: None, ..StarParams::default() };
        let poor = star_state_with(1.0, 4.57e9, &p).unwrap();
        assert!(poor.luminosity_lsun > 1.3 * sun.luminosity_lsun);
        assert!(death_age_model(1.0, Model::from_params(&p)) < death_age(1.0));
    }

    #[test]
    fn stage_blending_removes_jumps_but_keeps_stages() {
        let exact = StarParams::default();
        let smooth = StarParams { stage_blend_frac: Some(0.05), ..StarParams::default() };
        for m in [1.0, 2.0, 0.8] {
            let sched = schedule(m);
            for w in sched.windows(2) {
                let b = w[0].age_end;
                // Step off the boundary by a tiny fraction of the shorter adjacent stage, so the
                // step stays well inside the blend window even for the 2e4 yr nebula stage (whose
                // Teff jumps ~30x from the AGB) and for long-lived stars.
                let eps = 1e-7 * (b - w[0].age_start).min(w[1].age_end - b);
                let jump = |p: &StarParams| {
                    let lo = star_state_with(m, b - eps, p).unwrap();
                    let hi = star_state_with(m, b + eps, p).unwrap();
                    assert_ne!(lo.stage, hi.stage);
                    ((math::ln(hi.luminosity_lsun / lo.luminosity_lsun)).abs(), (hi.teff_k - lo.teff_k).abs() / lo.teff_k)
                };
                let (dl, dt) = jump(&smooth);
                assert!(dl < 1e-3 && dt < 1e-3, "m {m} {:?}->{:?}: {dl} {dt}", w[0].stage, w[1].stage);
                // Stage labels are the exact ones.
                for age in [b - eps, b + eps, b + 0.5 * (w[1].age_end - b)] {
                    assert_eq!(star_state_with(m, age, &smooth).unwrap().stage, star_state_with(m, age, &exact).unwrap().stage);
                }
                // After the window the blended state is the exact one.
                let after = b + 0.06 * (w[1].age_end - b);
                assert_eq!(star_state_with(m, after, &smooth).unwrap().luminosity_lsun, star_state_with(m, after, &exact).unwrap().luminosity_lsun);
            }
        }
        // The helium flash really jumps without blending.
        let rg = schedule(1.0).into_iter().find(|s| s.stage == Stage::RedGiant).unwrap();
        let lo = star_state_with(1.0, rg.age_end * (1.0 - 1e-9), &exact).unwrap();
        let hi = star_state_with(1.0, rg.age_end * (1.0 + 1e-9), &exact).unwrap();
        assert!(lo.luminosity_lsun > 10.0 * hi.luminosity_lsun);
        // Nebula -> white dwarf is continuous in L with blending.
        let end = death_age(1.0);
        let pn = star_state_with(1.0, end * (1.0 - 1e-12), &smooth).unwrap();
        let wd = star_state_with(1.0, end * (1.0 + 1e-12), &smooth).unwrap();
        assert_eq!(wd.stage, Stage::WhiteDwarf);
        assert!((math::ln(wd.luminosity_lsun / pn.luminosity_lsun)).abs() < 1e-2, "{} {}", pn.luminosity_lsun, wd.luminosity_lsun);
        assert!(star_state_with(1.0, 1e9, &StarParams { stage_blend_frac: Some(f64::NAN), ..StarParams::default() }).is_err());
    }
}
