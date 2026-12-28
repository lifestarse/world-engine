//! Hydrostatic air column of a planet: every value (gravity, gas constant, temperature, lapse) is
//! an argument, so nothing here belongs to one planet.

use crate::math;

/// Pressure at height `h_m` above the level where it is `p0`, in the unit of `p0`: an air column
/// with the temperature `t0_k` at its foot and the lapse `lapse_k_m` (K/m), isothermal above the
/// height where it reaches `t_top_k`. `g_ms2` is the surface gravity, `r_dry` the gas constant of the
/// planet's air, J/(kg K).
pub fn pressure_at_height(
    p0: f64,
    h_m: f64,
    g_ms2: f64,
    t0_k: f64,
    lapse_k_m: f64,
    t_top_k: Option<f64>,
    r_dry: f64,
) -> f64 {
    if lapse_k_m <= 1e-6 {
        return p0 * math::exp(-g_ms2 * h_m / (r_dry * t0_k));
    }
    let ex = g_ms2 / (r_dry * lapse_k_m);
    if let Some(tt) = t_top_k {
        if t0_k - lapse_k_m * h_m < tt {
            let h_top = (t0_k - tt) / lapse_k_m;
            return p0
                * math::powf(tt / t0_k, ex)
                * math::exp(-g_ms2 * (h_m - h_top) / (r_dry * tt));
        }
    }
    p0 * math::powf((1.0 - lapse_k_m * h_m / t0_k).max(0.01), ex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::G0;

    /// Dry air of the Earth, J/(kg K) (reference value of the tests).
    const R_AIR: f64 = 287.05;

    #[test]
    fn standard_atmosphere_reference() {
        // ISA: 898.7 hPa at 1 km, 226.3 hPa at 11 km, in whatever unit p0 has.
        let isa =
            |p0: f64, h: f64| pressure_at_height(p0, h, G0, 288.15, 0.0065, Some(216.65), R_AIR);
        assert!((isa(1013.25, 1000.0) - 898.7).abs() < 0.5);
        assert!((isa(1013.25, 11_000.0) - 226.3).abs() < 0.5);
        assert!((isa(101_325.0, 1000.0) / isa(1013.25, 1000.0) - 100.0).abs() < 1e-9);
        assert_eq!(isa(1.0, 0.0), 1.0);
        // The isothermal top joins the layer below without a step.
        assert!((isa(1.0, 11_000.1) / isa(1.0, 10_999.9) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn another_planet_has_another_column() {
        let at = |g: f64, r: f64| pressure_at_height(1.0, 5000.0, g, 250.0, 0.0, None, r);
        assert!((at(3.71, 188.9) - math::exp(-3.71 * 5000.0 / (188.9 * 250.0))).abs() < 1e-15);
        assert!(
            at(3.71, R_AIR) > at(G0, R_AIR),
            "a weaker gravity gives a higher air column"
        );
        assert!(
            at(G0, 188.9) < at(G0, R_AIR),
            "a heavier gas gives a lower one"
        );
        let steep = pressure_at_height(1.0, 5000.0, G0, 288.0, 0.0098, None, R_AIR);
        assert!(
            steep < pressure_at_height(1.0, 5000.0, G0, 288.0, 0.0065, None, R_AIR),
            "colder air above is denser below"
        );
    }
}
