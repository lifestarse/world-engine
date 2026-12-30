//! Hydrostatic air column of a planet: every value (gravity, gas constant, temperature, lapse) is
//! an argument, so nothing here belongs to one planet. And the one rule of what air a flame lives in.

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

/// Share of oxygen by volume an open wood fire needs at one atmosphere: below 16 % plants do not burn on (Belcher et al.
/// 2010, PNAS), below 15 % pine wood does not even start. Also for a thing whose own share nobody has measured.
pub const OPEN_FIRE_SHARE: f64 = 0.16;
/// Pressure at which such shares are measured, bar.
const MEASURED_BAR: f64 = 1.013_25;
/// How much of the need goes against the pressure. It meets three measurements of the NASA: the needed share rises by
/// 0.25-0.98 % of the air, 0.6 on the mean, for each psi less between 1.0 and 0.7 bar (NTRS 20110008636); little is felt
/// down to 0.41 bar and much below (NTRS 20160004937); in pure oxygen flames die at 0.028-0.062 bar (NTRS 20100015582).
/// Above two bar it is \[unverified\].
const BY_PRESSURE: f64 = 0.15;

/// The share of oxygen a flame needs in air of this pressure, where it needs `share` at one atmosphere (its limiting oxygen
/// index). The gas that is not oxygen has to be heated too, so it is a share and no partial pressure that counts; in thin
/// air the flame gets too little of it in its time besides. Over 1 = no flame in any air.
pub fn flame_share(share: f64, pressure_bar: f64) -> f64 {
    share * (1.0 + BY_PRESSURE * MEASURED_BAR / pressure_bar) / (1.0 + BY_PRESSURE)
}

/// Whether a flame that needs `share` of oxygen at one atmosphere goes on in this air: the one rule of all fires.
/// Breathing is another rule: a lung takes the partial pressure.
pub fn flame_lives(share: f64, o2_bar: f64, pressure_bar: f64) -> bool {
    pressure_bar > 0.0 && o2_bar > 0.0 && o2_bar / pressure_bar >= flame_share(share, pressure_bar)
}

/// Whether an open wood fire goes on in this air.
pub fn open_fire_lives(o2_bar: f64, pressure_bar: f64) -> bool {
    flame_lives(OPEN_FIRE_SHARE, o2_bar, pressure_bar)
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
    fn a_flame_lives_by_the_share_of_the_oxygen_and_the_pressure() {
        let at = |share: f64, p: f64| open_fire_lives(share * p, p);
        assert!(at(0.2095, 1.013) && at(0.165, 1.013) && !at(0.155, 1.013));
        // On a high mountain a fire still burns, in the thin air far above it does not.
        assert!(at(0.2095, 0.5) && !at(0.2095, 0.2));
        // As much oxygen as on the Earth, thinned by four times the gas: nothing burns.
        assert!(!open_fire_lives(0.21, 4.0));
        // Pure oxygen: down to some hundredths of a bar.
        assert!(at(1.0, 0.06) && !at(1.0, 0.01));
        assert!(!at(0.0, 1.0) && !open_fire_lives(0.0, 0.0));
        // A need of 27 % at one atmosphere is 1-4 % more at 0.70 bar.
        let more = flame_share(0.27, 0.703) - flame_share(0.27, MEASURED_BAR);
        assert!((0.01..0.04).contains(&more), "{more}");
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
