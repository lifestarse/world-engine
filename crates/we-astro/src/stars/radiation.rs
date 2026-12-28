//! Radiation at a planet from one transient (p1 3.3): fluence, ozone loss, surface dose, cosmic-ray
//! boost and a severity class.

use super::consts::PC;
use crate::error::{non_negative, positive, AstroResult};
use crate::util::LN_10;
use serde::{Deserialize, Serialize};
use we_core::math;

/// MeV-gamma mass attenuation coefficient in air, cm^2/g.
pub const MU_AIR_CM2_G: f64 = 0.0636;
/// Energy-absorption coefficient of tissue, m^2/kg.
pub const MU_EN_TISSUE_M2_KG: f64 = 0.003;
/// Background cosmic-ray energy density, erg/cm^3 (~1 eV/cm^3).
pub const CR_BACKGROUND_ERG_CM3: f64 = 1.6e-12;
/// Cosmic-ray diffusion coefficient, cm^2/s.
pub const CR_DIFFUSION_CM2_S: f64 = 1e28;
/// Ozone response (log10 fluence J/m^2, global ozone loss): rough interpolation through
/// atmospheric-model results for gamma-ray fluences (~35% loss at 100 kJ/m^2; Thomas, Melott et
/// al. 2005).
pub const OZONE_TABLE: [(f64, f64); 7] = [(0.0, 0.0), (3.0, 0.01), (4.0, 0.10), (5.0, 0.35), (6.0, 0.55), (7.0, 0.75), (8.0, 0.90)];

/// Effect class of an event on the planet; `>= Major` is "severe".
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    None,
    Detectable,
    Minor,
    Major,
    ExtinctionLevel,
    Sterilizing,
}

impl Severity {
    /// Major, ExtinctionLevel or Sterilizing.
    pub fn is_severe(self) -> bool {
        self >= Severity::Major
    }
}

/// Atmosphere of the planet as a radiation shield. Every value is the planet's: there is no default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetShield {
    /// Column mass, g/cm^2 (Earth 1033).
    pub atmosphere_column_g_cm2: f64,
    pub has_ozone: bool,
    /// Specific heat of the planet's air at constant pressure, J/(kg K), > 0.
    pub cp_j_kg_k: f64,
}

impl PlanetShield {
    /// The Earth preset of tests. Never a fallback for a planet with missing data.
    pub fn earth() -> PlanetShield {
        PlanetShield { atmosphere_column_g_cm2: 1033.0, has_ozone: true, cp_j_kg_k: 1004.0 }
    }

    pub fn validate(&self) -> AstroResult<()> {
        non_negative("atmosphere_column_g_cm2", self.atmosphere_column_g_cm2)?;
        positive("cp_j_kg_k", self.cp_j_kg_k)?;
        Ok(())
    }
}

/// Radiation report of one event at the planet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadiationReport {
    pub fluence_j_m2: f64,
    pub duration_s: f64,
    pub beamed_at_planet: bool,
    /// 0..0.9.
    pub ozone_depletion_fraction: f64,
    /// 10 if depletion >= 0.01 else 0.
    pub ozone_recovery_yr: f64,
    /// (1 - depletion)^-1.2.
    pub uvb_multiplier: f64,
    pub unshielded_dose_gy: f64,
    pub surface_gamma_dose_gy: f64,
    /// None when the column is 0.
    pub atmosphere_heating_k: Option<f64>,
    /// Ratio to the background cosmic-ray energy density.
    pub cosmic_ray_boost: f64,
    /// Diffusion arrival delay, yr; None without cosmic rays.
    pub cosmic_ray_delay_yr: Option<f64>,
    pub severity: Severity,
}

/// Fluence E / (4 pi d^2), J/m^2, d floored at 1e-3 pc.
pub fn fluence_j_m2(e_erg: f64, d_pc: f64) -> AstroResult<f64> {
    let e = non_negative("e_erg", e_erg)?;
    let d = non_negative("d_pc", d_pc)?;
    Ok(fluence_raw(e, d))
}

pub(crate) fn fluence_raw(e: f64, d: f64) -> f64 {
    let r = d.max(1e-3) * PC;
    e * 1e-7 / (4.0 * math::PI * r * r)
}

/// Global ozone loss for a fluence (piecewise linear in log10 F).
pub fn ozone_depletion(f: f64) -> f64 {
    if f <= 1.0 {
        return 0.0;
    }
    let x = math::ln(f) / LN_10;
    if x >= 8.0 {
        return 0.90;
    }
    let xs: Vec<f64> = OZONE_TABLE.iter().map(|p| p.0).collect();
    let ys: Vec<f64> = OZONE_TABLE.iter().map(|p| p.1).collect();
    math::interp_linear(&xs, &ys, x)
}

/// Radiation of an event with hard (gamma/X) energy and cosmic-ray energy at a distance.
pub fn radiation_at_planet(
    hard_erg: f64,
    cr_erg: f64,
    d_pc: f64,
    duration_s: f64,
    beamed: bool,
    planet: &PlanetShield,
) -> AstroResult<RadiationReport> {
    non_negative("hard_erg", hard_erg)?;
    non_negative("cr_erg", cr_erg)?;
    non_negative("d_pc", d_pc)?;
    non_negative("duration_s", duration_s)?;
    planet.validate()?;
    Ok(radiation_raw(hard_erg, cr_erg, d_pc, duration_s, beamed, planet))
}

pub(crate) fn radiation_raw(
    hard: f64,
    cr: f64,
    d: f64,
    duration_s: f64,
    beamed: bool,
    planet: &PlanetShield,
) -> RadiationReport {
    let column = planet.atmosphere_column_g_cm2;
    let f = if beamed { fluence_raw(hard, d) } else { 0.0 };
    let depl = if planet.has_ozone && column > 0.0 { ozone_depletion(f) } else { 0.0 };
    let unshielded = f * MU_EN_TISSUE_M2_KG;
    let tau = MU_AIR_CM2_G * column;
    let surface = if tau < 700.0 { unshielded * math::exp(-tau) } else { 0.0 };
    let heating = if column > 0.0 { Some(f / (column * 10.0 * planet.cp_j_kg_k)) } else { None };
    let (boost, delay) = if cr > 0.0 {
        let d_cm = d.max(1e-3) * PC * 100.0;
        let dens = cr / (4.0 / 3.0 * math::PI * d_cm * d_cm * d_cm);
        (dens / CR_BACKGROUND_ERG_CM3, Some(d_cm * d_cm / (6.0 * CR_DIFFUSION_CM2_S) / super::consts::YEAR))
    } else {
        (0.0, None)
    };
    let severity = if f >= 1e9 {
        Severity::Sterilizing
    } else if depl >= 0.30 || surface >= 5.0 || boost >= 1000.0 {
        Severity::ExtinctionLevel
    } else if depl >= 0.10 || boost >= 100.0 {
        Severity::Major
    } else if depl >= 0.01 || boost >= 10.0 {
        Severity::Minor
    } else if f >= 1e-3 || boost >= 1.0 {
        Severity::Detectable
    } else {
        Severity::None
    };
    RadiationReport {
        fluence_j_m2: f,
        duration_s,
        beamed_at_planet: beamed,
        ozone_depletion_fraction: depl,
        ozone_recovery_yr: if depl >= 0.01 { 10.0 } else { 0.0 },
        uvb_multiplier: math::powf(1.0 - depl, -1.2),
        unshielded_dose_gy: unshielded,
        surface_gamma_dose_gy: surface,
        atmosphere_heating_k: heating,
        cosmic_ray_boost: boost,
        cosmic_ray_delay_yr: delay,
        severity,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grb_anchor() {
        let f = fluence_j_m2(5e52, 2000.0).unwrap();
        assert!((f / 1.04e5 - 1.0).abs() < 0.02, "{f}");
        let r = radiation_at_planet(5e52, 1e50, 2000.0, 30.0, true, &PlanetShield::earth()).unwrap();
        assert!(r.ozone_depletion_fraction > 0.30 && r.ozone_depletion_fraction < 0.40);
        assert_eq!(r.severity, Severity::ExtinctionLevel);
        let ratio = fluence_j_m2(1.0, 10.0).unwrap() / fluence_j_m2(1.0, 20.0).unwrap();
        assert!((ratio - 4.0).abs() < 1e-12);
    }

    #[test]
    fn supernova_shielding_and_cosmic_rays() {
        let p = PlanetShield::earth();
        let sn = radiation_at_planet(2e47, 0.0, 8.0, 8.6e6, true, &p).unwrap();
        assert!(sn.surface_gamma_dose_gy < 1e-20);
        let bare = PlanetShield { atmosphere_column_g_cm2: 0.0, ..PlanetShield::earth() };
        // The heating of the air goes with the planet's own column and specific heat.
        let heat = |s: &PlanetShield| radiation_at_planet(2e47, 0.0, 8.0, 8.6e6, true, s).unwrap().atmosphere_heating_k.unwrap();
        let co2 = PlanetShield { cp_j_kg_k: 502.0, ..PlanetShield::earth() };
        assert!((heat(&co2) / heat(&p) - 2.0).abs() < 1e-12);
        assert!(PlanetShield { cp_j_kg_k: 0.0, ..PlanetShield::earth() }.validate().is_err());
        let sn0 = radiation_at_planet(2e47, 0.0, 8.0, 8.6e6, true, &bare).unwrap();
        assert_eq!(sn0.surface_gamma_dose_gy, sn0.unshielded_dose_gy);
        assert!(sn0.atmosphere_heating_k.is_none());
        let far = radiation_at_planet(2e47, 1e50, 3000.0, 8.6e6, true, &p).unwrap();
        assert!(far.severity <= Severity::Detectable);
        let near = radiation_at_planet(2e47, 1e50, 5.0, 8.6e6, true, &p).unwrap();
        assert!(near.severity == Severity::Major || near.severity == Severity::ExtinctionLevel);
        assert!(radiation_at_planet(f64::NAN, 0.0, 1.0, 1.0, true, &p).is_err());
    }
}
