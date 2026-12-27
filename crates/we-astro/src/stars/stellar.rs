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
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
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
    pub const BASE: Model = Model {
        l_scale: 1.0,
        t_scale: 1.0,
    };
    /// \[NEW\] \[unverified\] L ~ (Z/Zsun)^-0.16 and t_MS ~ (Z/Zsun)^0.13, a rough fit to SSE tracks
    /// (Hurley et al. 2000): a 1 Msun star at Z = 0.001 is ~1.6x brighter and lives ~0.7x as long.
    pub fn from_params(p: &StarParams) -> Model {
        if !p.metallicity_scaling {
            return Model::BASE;
        }
        let zr = (p.z / Z_SUN).max(1e-4);
        Model {
            l_scale: math::powf(zr, -0.16),
            t_scale: math::powf(zr, 0.13),
        }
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
    out.push(StageSpan {
        stage: Stage::PreMainSequence,
        age_start: 0.0,
        age_end: tp,
    });
    out.push(StageSpan {
        stage: Stage::MainSequence,
        age_start: tp,
        age_end: tp + ms,
    });
    let mut age = tp + ms;
    for &(stage, f) in parts {
        let span = if f < 0.0 { -f } else { f * ms };
        out.push(StageSpan {
            stage,
            age_start: age,
            age_end: age + span,
        });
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

// ------------------------------------------------------------------------------- habitable zone

/// Kopparapu et al. 2014 S_eff polynomial coefficients (S_sun, a, b, c, d), 1 Earth mass.
/// \[unverified\] (spec p1 8.3 asks to verify before freezing).
pub const KOPPARAPU_RUNAWAY: [f64; 5] = [1.107, 1.332e-4, 1.580e-8, -8.308e-12, -1.931e-15];
pub const KOPPARAPU_MAX_GREENHOUSE: [f64; 5] = [0.356, 6.171e-5, 1.698e-9, -3.198e-12, -5.575e-16];
pub const KOPPARAPU_RECENT_VENUS: [f64; 5] = [1.776, 2.136e-4, 2.533e-8, -1.332e-11, -3.097e-15];
pub const KOPPARAPU_EARLY_MARS: [f64; 5] = [0.320, 5.547e-5, 1.526e-9, -2.874e-12, -5.011e-16];

#[cfg(test)]
mod tests;

mod star_state_with;
pub use star_state_with::*;
