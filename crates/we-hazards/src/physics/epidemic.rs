//! Epidemics (p5 3.2).

use we_core::math::{exp, powf};

/// SIR final size z = 1 - exp(-R0 z): Newton from min(1 - 1/R0 + 0.1, 0.999999), step clamped to
/// [1e-9, 0.999999], at most 200 iterations, tolerance 1e-10. 0 for R0 <= 1.
pub fn final_size(r0: f64) -> f64 {
    if !(r0 > 1.0) {
        return 0.0;
    }
    let mut z = (1.0 - 1.0 / r0 + 0.1).min(0.999_999);
    for _ in 0..200 {
        let f = z - 1.0 + exp(-r0 * z);
        let df = 1.0 - r0 * exp(-r0 * z);
        if df == 0.0 {
            break;
        }
        let nz = (z - f / df).clamp(1e-9, 0.999_999);
        if (nz - z).abs() < 1e-10 {
            z = nz;
            break;
        }
        z = nz;
    }
    z
}
/// Pandemics per year with mortality >= m: 0.03 (m/0.001)^-0.6 [unverified].
pub fn pandemic_rate_above(m: f64) -> f64 {
    0.03 * powf(m / 0.001, -0.6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_sizes() {
        assert!((final_size(2.0) - 0.7968).abs() < 5e-4);
        assert!((final_size(1.5) - 0.5828).abs() < 5e-4);
        assert!((final_size(3.0) - 0.9405).abs() < 5e-4);
        assert_eq!(final_size(0.9), 0.0);
        assert_eq!(final_size(1.0), 0.0);
    }
}
