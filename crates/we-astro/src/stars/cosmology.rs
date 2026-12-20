//! Cosmological background (p1 3.1): flat LCDM with matter and Lambda, no radiation (wrong only
//! before ~1e5 yr). `a(t) = (Om/OL)^(1/3) sinh^(2/3)(1.5 sqrt(OL) H0 t)`, normalised so a(T_NOW) = 1.
//! Every function stays finite up to t = 1e300 yr.

use super::consts::*;
use crate::error::{positive, AstroResult};
use crate::util::{asinh, LN_2};
use we_core::math;

/// H0 in 1/yr.
pub fn h0_per_yr() -> f64 {
    H0_KM_S_MPC * 1000.0 / (PC * 1e6) * YEAR
}

/// Asymptotic de Sitter rate sqrt(OL) H0, 1/yr.
pub fn h_lambda_per_yr() -> f64 {
    math::sqrt(OMEGA_L) * h0_per_yr()
}

fn x_rate() -> f64 {
    1.5 * h_lambda_per_yr()
}

/// Age of the universe today: asinh(sqrt(OL/Om)) / (1.5 sqrt(OL) H0) = 13 797 085 517 yr.
pub fn t_now() -> f64 {
    asinh(math::sqrt(OMEGA_L / OMEGA_M)) / x_rate()
}

fn ln_sinh(x: f64) -> f64 {
    if x > 20.0 {
        x - LN_2
    } else if x < 1e-6 {
        math::ln(x)
    } else {
        math::ln(math::sinh(x))
    }
}

/// ln a(t); error if t <= 0.
pub fn ln_scale_factor(t_yr: f64) -> AstroResult<f64> {
    let t = positive("t_yr", t_yr)?;
    Ok(ln_scale_unchecked(t))
}

pub(crate) fn ln_scale_unchecked(t: f64) -> f64 {
    let x = x_rate() * t;
    math::ln(OMEGA_M / OMEGA_L) / 3.0 + 2.0 / 3.0 * ln_sinh(x)
}

/// Exact inverse of `ln_scale_factor`.
pub fn time_of_ln_scale(ln_a: f64) -> f64 {
    let y = 1.5 * ln_a + 0.5 * math::ln(OMEGA_L / OMEGA_M);
    let x = if y > 20.0 { y + LN_2 } else { asinh(math::exp(y)) };
    x / x_rate()
}

/// Redshift z = 1/a - 1.
pub fn redshift(t_yr: f64) -> AstroResult<f64> {
    Ok(math::exp(-ln_scale_factor(t_yr)?) - 1.0)
}

/// CMB temperature T0 / a, K. Underflows to exactly 0.0 by t = 1e200 yr.
pub fn cmb_temperature(t_yr: f64) -> AstroResult<f64> {
    Ok(T_CMB0 * math::exp(-ln_scale_factor(t_yr)?))
}

/// Wien peak of the CMB, m; None when the CMB temperature is 0.
pub fn cmb_peak_wavelength_m(t_yr: f64) -> AstroResult<Option<f64>> {
    let t = cmb_temperature(t_yr)?;
    Ok(if t > 0.0 { Some(WIEN_B / t) } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t_now_and_cmb() {
        let t = t_now();
        assert!((t / 13.8e9 - 1.0).abs() < 0.01, "{t}");
        assert!((t - 13_797_085_517.229).abs() < 5.0, "{t}");
        assert!((cmb_temperature(t).unwrap() - 2.7255).abs() < 1e-9);
        let t_rec = cmb_temperature(3.8e5).unwrap();
        assert!((t_rec / 3000.0 - 1.0).abs() < 0.2, "{t_rec}");
        assert!(redshift(t).unwrap().abs() < 1e-9);
        assert_eq!(cmb_temperature(1e200).unwrap(), 0.0);
        assert!(cmb_peak_wavelength_m(1e200).unwrap().is_none());
    }

    #[test]
    fn round_trip() {
        for &t in &[1e9, t_now(), 1e12, 1e50, 1e200] {
            let back = time_of_ln_scale(ln_scale_factor(t).unwrap());
            assert!((back / t - 1.0).abs() < 1e-9, "{t} -> {back}");
        }
    }

    #[test]
    fn rejects_bad_time() {
        assert!(ln_scale_factor(0.0).is_err());
        assert!(ln_scale_factor(-5.0).is_err());
        assert!(ln_scale_factor(f64::NAN).is_err());
    }
}
