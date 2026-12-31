//! \[NEW\] (p1 8.2, 8.4, 8.5) The host star of a planetary system: a lazily evaluated
//! [`StarState`] at any cosmic time, insolation, equilibrium temperature and flare rate.

use super::consts::*;
use super::cosmology::t_now;
use super::stellar::{star_state_with, StarParams, StarState};
use crate::domains;
use crate::error::{in_range, non_negative, positive, AstroError, AstroResult};
use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::rng::Stream;

/// A star attached to a planetary system: initial mass, metallicity and birth time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostStar {
    pub mass_initial_msun: f64,
    /// Cosmic birth time, yr.
    pub birth_yr: f64,
    pub params: StarParams,
}

/// Saturated XUV-to-bolometric ratio 10^-3.13 (Jackson et al. 2012). \[unverified\]
pub const XUV_SATURATED_RATIO: f64 = 7.413_102_413_009_175e-4;

impl HostStar {
    pub fn new(mass_initial_msun: f64, birth_yr: f64, params: StarParams) -> AstroResult<HostStar> {
        positive("mass_initial_msun", mass_initial_msun)?;
        non_negative("birth_yr", birth_yr)?;
        Ok(HostStar { mass_initial_msun, birth_yr, params: StarParams { birth_yr: Some(birth_yr), ..params } })
    }

    /// A Sun-like host: mass uniform in [lo, hi] from a keyed draw, given age at T_NOW
    /// (DECISIONS.md 13: default epoch ~4.6 Gyr host-star age).
    pub fn draw(stream: Stream, mass_lo: f64, mass_hi: f64, age_today_yr: f64, params: StarParams) -> AstroResult<HostStar> {
        let lo = positive("mass_lo", mass_lo)?;
        let hi = positive("mass_hi", mass_hi)?;
        let age = non_negative("age_today_yr", age_today_yr)?;
        let m = stream.domain(domains::STARS_HOST).range_f64("mass", lo.min(hi), lo.max(hi));
        HostStar::new(m, (t_now() - age).max(EARLIEST_BIRTH_YR), params)
    }

    /// The Sun: 1 Msun, 4.57 Gyr old today.
    pub fn sun() -> HostStar {
        HostStar {
            mass_initial_msun: 1.0,
            birth_yr: t_now() - 4.57e9,
            params: StarParams { birth_yr: Some(t_now() - 4.57e9), ..StarParams::default() },
        }
    }

    /// State at cosmic time t (error before birth).
    pub fn state_at(&self, t_yr: f64) -> AstroResult<StarState> {
        let t = non_negative("t_yr", t_yr)?;
        if t < self.birth_yr {
            return Err(AstroError::BadParam("host star not yet born"));
        }
        star_state_with(self.mass_initial_msun, t - self.birth_yr, &self.params)
    }

    /// Bolometric flux at distance a: L L_sun / (4 pi (a AU)^2), W/m^2.
    pub fn insolation_w_m2(&self, t_yr: f64, a_au: f64) -> AstroResult<f64> {
        let a = positive("a_au", a_au)?;
        Ok(insolation_w_m2(self.state_at(t_yr)?.luminosity_lsun, a))
    }

    /// Equilibrium temperature (L L_sun (1 - A) / (16 pi sigma (a AU)^2))^(1/4), K.
    pub fn equilibrium_temperature_k(&self, t_yr: f64, a_au: f64, albedo: f64) -> AstroResult<f64> {
        let a = positive("a_au", a_au)?;
        let alb = in_range("albedo", albedo, 0.0, 1.0)?;
        Ok(equilibrium_temperature_k(self.state_at(t_yr)?.luminosity_lsun, a, alb))
    }

    fn xuv_ratio(&self, age: f64) -> f64 {
        let t_sat = 1e8 / self.mass_initial_msun;
        if age < t_sat {
            XUV_SATURATED_RATIO
        } else {
            XUV_SATURATED_RATIO * math::powf(age / t_sat, -1.5)
        }
    }

    /// Mean rate of flares with energy above 1e32 erg, per year: by spectral class, scaled with
    /// activity (the XUV ratio over its saturated value). \[NEW\] \[unverified\] M 50, K 5, G 0.5, else 0.05 /yr
    /// when saturated; cumulative energy spectrum N(>E) ~ E^-0.8.
    pub fn flare_rate_per_yr(&self, t_yr: f64) -> AstroResult<f64> {
        use super::stellar::SpectralClass as C;
        let s = self.state_at(t_yr)?;
        if !s.shining_by_fusion {
            return Ok(0.0);
        }
        let base = match s.spectral_class {
            Some(C::M) => 50.0,
            Some(C::K) => 5.0,
            Some(C::G) => 0.5,
            _ => 0.05,
        };
        Ok(base * self.xuv_ratio(s.age_yr) / XUV_SATURATED_RATIO)
    }
}

/// L L_sun / (4 pi (a AU)^2), W/m^2.
pub fn insolation_w_m2(lum_lsun: f64, a_au: f64) -> f64 {
    let r = a_au * AU;
    lum_lsun * L_SUN / (4.0 * math::PI * r * r)
}

/// (L L_sun (1 - A) / (16 pi sigma (a AU)^2))^(1/4), K.
pub fn equilibrium_temperature_k(lum_lsun: f64, a_au: f64, albedo: f64) -> f64 {
    let r = a_au * AU;
    math::powf(lum_lsun * L_SUN * (1.0 - albedo) / (16.0 * math::PI * SIGMA_SB * r * r), 0.25)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    #[test]
    fn sun_numbers() {
        let s = HostStar::sun();
        let now = t_now();
        let q = s.insolation_w_m2(now, 1.0).unwrap();
        assert!(q > 1300.0 && q < 1400.0, "{q}");
        let te = s.equilibrium_temperature_k(now, 1.0, 0.3).unwrap();
        assert!(te > 250.0 && te < 260.0, "{te}");
        assert!(s.state_at(s.birth_yr - 1.0).is_err());
        assert!(s.flare_rate_per_yr(now).unwrap() < 0.5);
    }

    #[test]
    fn a_drawn_host_is_the_same_each_time() {
        let st = Stream::root(WorldSeed(4));
        let drawn = HostStar::draw(st, 0.85, 1.12, 4.6e9, StarParams::default()).unwrap();
        assert!(drawn.mass_initial_msun >= 0.85 && drawn.mass_initial_msun <= 1.12);
        assert_eq!(drawn, HostStar::draw(st, 0.85, 1.12, 4.6e9, StarParams::default()).unwrap());
    }
}
