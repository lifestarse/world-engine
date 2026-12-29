//! Cosmological background (p1 3.1): flat LCDM with matter, Lambda and, \[NEW\], radiation, which rules the first
//! 50 000 years. Normalised so that a(T_NOW) = 1. Matter and Lambda alone have a closed form, matter and radiation alone
//! another; where all three count (a > 1e-4) the small difference is a table. Every function stays finite up to
//! t = 1e300 yr.

use super::consts::*;
use crate::error::{positive, AstroResult};
use crate::util::{asinh, LN_2};
use std::sync::OnceLock;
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

/// Share of light and of the three neutrinos in the density today, by the temperature of the light.
pub fn omega_r() -> f64 {
    let h0 = H0_KM_S_MPC * 1000.0 / (PC * 1e6);
    let light = 4.0 * SIGMA_SB / (C * C * C) * math::powi(T_CMB0, 4);
    light * 8.0 * math::PI * G / (3.0 * h0 * h0) * 1.6918
}

/// Expansion rate at a scale factor, 1/yr.
pub fn hubble_per_yr(a: f64) -> f64 {
    h0_per_yr() * math::sqrt((omega_r() / a + OMEGA_M) / (a * a * a) + OMEGA_L)
}

/// Below this scale factor Lambda is nothing.
const EARLY_LN_A: f64 = -9.210_340_371_976_182;
/// Above this one radiation is nothing.
const LATE_LN_A: f64 = 3.0;
const LAG_STEPS: usize = 1200;

/// Age when only matter and radiation count.
fn early_time(ln_a: f64) -> f64 {
    let r = omega_r();
    let y = math::exp(ln_a) * OMEGA_M / r;
    let s = math::sqrt(1.0 + y);
    let below = y / (s + 1.0);
    2.0 / 3.0 * math::powf(r, 1.5) / (OMEGA_M * OMEGA_M * h0_per_yr()) * below * below * (s + 2.0)
}

/// Age when only matter and Lambda count.
fn late_time(ln_a: f64) -> f64 {
    let y = 1.5 * ln_a + 0.5 * math::ln(OMEGA_L / OMEGA_M);
    let x = if y > 20.0 {
        y + LN_2
    } else {
        asinh(math::exp(y))
    };
    x / x_rate()
}

fn lag_slope(ln_a: f64) -> f64 {
    let a = math::exp(ln_a);
    let bare = h0_per_yr() * math::sqrt(OMEGA_M / (a * a * a) + OMEGA_L);
    1.0 / hubble_per_yr(a) - 1.0 / bare
}

/// How much younger radiation makes the universe at a scale factor, yr (negative).
fn lag(ln_a: f64) -> f64 {
    static TABLE: OnceLock<Vec<f64>> = OnceLock::new();
    let h = (LATE_LN_A - EARLY_LN_A) / LAG_STEPS as f64;
    let table = TABLE.get_or_init(|| {
        let mut sum = early_time(EARLY_LN_A) - late_time(EARLY_LN_A);
        let mut out = vec![sum];
        for i in 0..LAG_STEPS {
            let x = EARLY_LN_A + i as f64 * h;
            sum += h / 6.0 * (lag_slope(x) + 4.0 * lag_slope(x + 0.5 * h) + lag_slope(x + h));
            out.push(sum);
        }
        out
    });
    let x = ((ln_a - EARLY_LN_A) / h).clamp(0.0, LAG_STEPS as f64);
    let i = (x as usize).min(LAG_STEPS - 1);
    let (f, at) = (x - i as f64, EARLY_LN_A + i as f64 * h);
    let (d0, d1) = (h * lag_slope(at), h * lag_slope(at + h));
    let g = 1.0 - f;
    // A cubic with the exact slopes at both ends.
    table[i] * (1.0 + 2.0 * f) * g * g + table[i + 1] * f * f * (3.0 - 2.0 * f) + d0 * f * g * g
        - d1 * f * f * g
}

/// Age of the universe today, yr.
pub fn t_now() -> f64 {
    static NOW: OnceLock<f64> = OnceLock::new();
    *NOW.get_or_init(|| time_of_ln_scale(0.0))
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

/// Scale factor of matter and Lambda alone at the time t.
fn bare_ln_scale(t: f64) -> f64 {
    math::ln(OMEGA_M / OMEGA_L) / 3.0 + 2.0 / 3.0 * ln_sinh(x_rate() * t)
}

pub(crate) fn ln_scale_unchecked(t: f64) -> f64 {
    if t > time_of_ln_scale(LATE_LN_A) {
        return bare_ln_scale(t - lag(LATE_LN_A));
    }
    // Newton from the side of matter; the first guess of the first years is that of radiation.
    let light = 0.5 * math::ln(2.0 * math::sqrt(omega_r()) * h0_per_yr() * t);
    let mut x = bare_ln_scale(t).min(light);
    for _ in 0..40 {
        let step = (t - time_of_ln_scale(x)) * hubble_per_yr(math::exp(x));
        x += step.clamp(-1.0, 1.0);
        if step.abs() < 1e-14 {
            break;
        }
    }
    x
}

/// Age of the universe at a scale factor, yr: the inverse of `ln_scale_factor`.
pub fn time_of_ln_scale(ln_a: f64) -> f64 {
    if ln_a < EARLY_LN_A {
        early_time(ln_a)
    } else {
        late_time(ln_a) + lag(ln_a)
    }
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
        assert!((cmb_temperature(t).unwrap() - 2.7255).abs() < 1e-9);
        let t_rec = cmb_temperature(3.8e5).unwrap();
        assert!((t_rec / 2950.0 - 1.0).abs() < 0.03, "{t_rec}");
        assert!(redshift(t).unwrap().abs() < 1e-9);
        assert_eq!(cmb_temperature(1e200).unwrap(), 0.0);
        assert!(cmb_peak_wavelength_m(1e200).unwrap().is_none());
    }

    #[test]
    fn round_trip() {
        for &t in &[1e-6, 1.0, 5e4, 1e9, t_now(), 1e12, 1e50, 1e200] {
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
