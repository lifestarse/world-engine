//! Configuration of the stars model (p1 2.3 `StarsConfig`) and the observer's place in the galaxy.

use super::consts::{DEFAULT_PROTON_LIFETIME_YR, EARLIEST_BIRTH_YR, Z_SUN};
use super::cosmology::t_now;
use super::growth::disk_length_pc;
use super::matter::MatterHistory;
use super::stellar::HzModel;
use crate::error::{invalid, AstroResult};
use serde::{Deserialize, Serialize};
use we_core::config::{ConfigError, Validate};
use we_core::error::InvalidReason;

/// Vertical density model of the disk used when counting stars in the sky (p1 B10).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VerticalModel {
    /// Python: uniform slab of half-thickness h, density n/(2h).
    Slab,
    /// \[NEW\] two-sided exponential e^(-|z|/h)/(2h), the profile the transients use. Default.
    #[default]
    Exponential,
}

/// How the stellar black-hole final-flash rate is derived (p1 B6).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FlashModel {
    /// Python: all stellar holes treated as 10 Msun, lognormal of width 0.35 dex.
    Lognormal10,
    /// \[NEW\] from the census remnant bins (each bin's own hole mass), so census and events agree.
    #[default]
    RemnantBins,
}

/// Tunables of the galaxy and its stars. Unknown keys are rejected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct StarsConfig {
    /// \[NEW\] Mass of the lump of dark and ordinary matter the galaxy sits in, Msun (the Milky Way: 1.0e12 to 1.6e12).
    /// Its gas, the birth of its stars and its first stars follow from it ([`MatterHistory`]).
    pub halo_msun: f64,
    /// Power of the post-present SFR decline. > 0.
    pub sfr_decline_power: f64,
    /// Cut-off time of star formation, yr. > 0.
    pub star_formation_end_yr: f64,
    /// Proton lifetime, yr; None = stable protons.
    pub proton_lifetime_yr: Option<f64>,
    /// Galaxy evaporation by dynamical relaxation, yr.
    pub relaxation_yr: f64,
    /// Largest black hole of the universe, Msun (sets the heat death).
    pub largest_black_hole_msun: f64,
    /// Central black hole (Sgr A*), Msun.
    pub central_black_hole_msun: f64,
    /// Exponential disk scale length, pc.
    pub disk_scale_length_pc: f64,
    /// Merger with the big neighbour (Andromeda), cosmic yr.
    pub neighbour_merger_yr: f64,
    /// Neighbour galaxies visible to the naked eye (M31, LMC, SMC). >= 0.
    pub neighbours_naked_eye: f64,
    /// Metallicity. >= 0.
    pub metallicity: f64,
    /// Local thin-disk share of faint dwarfs (< 0.8 Msun); calibrated to ~0.1 star/pc^3.
    pub local_faint_star_fraction: f64,
    /// \[NEW\] habitable-zone model of star states.
    pub hz_model: HzModel,
    /// \[NEW\] vertical disk model of the sky counts (B10).
    pub vertical_model: VerticalModel,
    /// \[NEW\] stellar black-hole flash rate model (B6).
    pub flash_model: FlashModel,
    /// \[NEW\] (p1 8.12, B8) neighbourhood turnover period, yr: local stars are re-keyed per epoch,
    /// each epoch's set lives two epochs at half density. None = frozen neighbourhood (Python).
    pub neighbourhood_epoch_yr: Option<f64>,
    /// \[NEW\] (p1 8.8) binary companions of local stars (Raghavan et al. 2010 fractions).
    pub binary_companions: bool,
    /// \[NEW\] How strongly dark matter turns into ordinary energy where something asks it to; 0 = never, as far as
    /// is known of the real universe. Only 0 is taken: no law of such an exchange exists in this build.
    pub dark_coupling: f64,
}

impl Default for StarsConfig {
    fn default() -> StarsConfig {
        StarsConfig {
            halo_msun: 1.3e12,
            sfr_decline_power: 2.0,
            star_formation_end_yr: 1e14,
            proton_lifetime_yr: Some(DEFAULT_PROTON_LIFETIME_YR),
            relaxation_yr: 3e19,
            largest_black_hole_msun: 1e11,
            central_black_hole_msun: 4.3e6,
            disk_scale_length_pc: disk_length_pc(1.3e12),
            neighbour_merger_yr: t_now() + 5e9,
            neighbours_naked_eye: 3.0,
            metallicity: Z_SUN,
            local_faint_star_fraction: 0.4,
            hz_model: HzModel::Kopparapu14,
            vertical_model: VerticalModel::Exponential,
            flash_model: FlashModel::RemnantBins,
            neighbourhood_epoch_yr: Some(2.5e8),
            binary_companions: true,
            dark_coupling: 0.0,
        }
    }
}

impl StarsConfig {
    /// Python-parity settings: Kasting HZ, slab sky, 10-Msun flash law, frozen neighbourhood, no binaries.
    pub fn python_parity() -> StarsConfig {
        StarsConfig {
            hz_model: HzModel::Kasting93,
            vertical_model: VerticalModel::Slab,
            flash_model: FlashModel::Lognormal10,
            neighbourhood_epoch_yr: None,
            binary_companions: false,
            ..StarsConfig::default()
        }
    }

    /// \[NEW\] The matter of this galaxy over time.
    pub fn history(&self) -> AstroResult<&'static MatterHistory> {
        MatterHistory::of_halo(self.halo_msun)
    }

    /// \[NEW\] When the first stars of this galaxy were born, yr.
    pub fn first_stars_yr(&self) -> f64 {
        self.history().map_or(EARLIEST_BIRTH_YR, |h| h.first_yr)
    }

    /// `Validate` as a Result of the crate error.
    pub fn validated(&self) -> AstroResult<()> {
        match self.validate().into_iter().next() {
            None => Ok(()),
            Some(e) => Err(invalid(e.key, e.reason)),
        }
    }
}

impl Validate for StarsConfig {
    fn validate(&self) -> Vec<ConfigError> {
        let mut out = Vec::new();
        let non_neg = [
            ("metallicity", self.metallicity),
            ("neighbours_naked_eye", self.neighbours_naked_eye),
        ];
        if self.dark_coupling != 0.0 {
            out.push(ConfigError::new(
                "dark_coupling",
                InvalidReason::OutOfRange {
                    lo: 0.0,
                    hi: 0.0,
                    got: self.dark_coupling,
                },
            ));
        }
        for (k, v) in non_neg {
            if !v.is_finite() {
                out.push(ConfigError::new(k, InvalidReason::NonFinite));
            } else if v < 0.0 {
                out.push(ConfigError::new(k, InvalidReason::Negative));
            }
        }
        let mut pos = vec![
            ("sfr_decline_power", self.sfr_decline_power),
            ("star_formation_end_yr", self.star_formation_end_yr),
            ("halo_msun", self.halo_msun),
            ("relaxation_yr", self.relaxation_yr),
            ("largest_black_hole_msun", self.largest_black_hole_msun),
            ("central_black_hole_msun", self.central_black_hole_msun),
            ("disk_scale_length_pc", self.disk_scale_length_pc),
            ("neighbour_merger_yr", self.neighbour_merger_yr),
            ("local_faint_star_fraction", self.local_faint_star_fraction),
        ];
        if let Some(t) = self.proton_lifetime_yr {
            pos.push(("proton_lifetime_yr", t));
        }
        if let Some(t) = self.neighbourhood_epoch_yr {
            pos.push(("neighbourhood_epoch_yr", t));
        }
        for (k, v) in pos {
            if !v.is_finite() {
                out.push(ConfigError::new(k, InvalidReason::NonFinite));
            } else if v <= 0.0 {
                out.push(ConfigError::new(
                    k,
                    InvalidReason::OutOfRange {
                        lo: 0.0,
                        hi: f64::MAX,
                        got: v,
                    },
                ));
            }
        }
        out
    }
}

/// Where the observer is in the galaxy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Observer {
    /// Distance from the galactic centre, pc (>= 0).
    pub galactocentric_pc: f64,
    /// Galactic azimuth, degrees.
    pub azimuth_deg: f64,
    /// Height above the midplane, pc.
    pub z_pc: f64,
}

impl Default for Observer {
    fn default() -> Observer {
        Observer {
            galactocentric_pc: 8000.0,
            azimuth_deg: 0.0,
            z_pc: 0.0,
        }
    }
}

impl Observer {
    /// (r0, phi0 rad, z0) after validation.
    pub fn xyz(&self) -> AstroResult<(f64, f64, f64)> {
        let r = crate::error::non_negative("galactocentric_pc", self.galactocentric_pc)?;
        let phi = crate::error::number("azimuth_deg", self.azimuth_deg)?;
        let z = crate::error::number("z_pc", self.z_pc)?;
        Ok((r, we_core::math::to_rad(phi), z))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_validate_and_unknown_keys_fail() {
        assert!(StarsConfig::default().validated().is_ok());
        let bad = StarsConfig {
            relaxation_yr: 0.0,
            ..StarsConfig::default()
        };
        assert!(bad.validated().is_err());
        let neg = StarsConfig {
            metallicity: -1.0,
            ..StarsConfig::default()
        };
        assert!(neg.validated().is_err());
        let ok_zero = StarsConfig {
            proton_lifetime_yr: None,
            ..StarsConfig::default()
        };
        assert!(ok_zero.validated().is_ok());
        let j = r#"{"no_such_key": 1}"#;
        assert!(serde_json::from_str::<StarsConfig>(j).is_err());
        let j = r#"{"metallicity": 0.01}"#;
        let c: StarsConfig = serde_json::from_str(j).unwrap();
        assert_eq!(c.metallicity, 0.01);
    }
}
