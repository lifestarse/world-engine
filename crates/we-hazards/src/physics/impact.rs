//! Impacts (p5 3.2).

use we_core::math::{asin, powf, sin, sqrt, to_rad, PI};

/// Earth rate of impactors at or above D km per year: 1.4e-6 D^-2.15 (1 km every ~700 kyr).
pub fn impact_rate_above(d_km: f64) -> f64 {
    1.4e-6 * powf(d_km, -2.15)
}
/// Kinetic energy, J: (1/2) (pi/6 rho D^3) v^2 with D in m and v in m/s.
pub fn impact_energy_j(d_m: f64, v_m_s: f64, rho: f64) -> f64 {
    0.5 * (PI / 6.0 * rho * d_m * d_m * d_m) * v_m_s * v_m_s
}
/// Transient crater diameter, m (Collins, Melosh & Marcus 2005):
/// 1.161 (rho/rho_t)^(1/3) D^0.78 v^0.44 g^-0.22 sin(theta)^(1/3).
pub fn transient_crater_m(d_m: f64, v_m_s: f64, rho: f64, rho_t: f64, g: f64, angle_deg: f64) -> f64 {
    1.161 * powf(rho / rho_t, 1.0 / 3.0) * powf(d_m, 0.78) * powf(v_m_s, 0.44) * powf(g, -0.22) * powf(sin(to_rad(angle_deg)).max(0.0), 1.0 / 3.0)
}
/// Target density default, kg/m3.
pub const TARGET_RHO: f64 = 2700.0;
/// Final crater diameter, km (Collins et al. 2005): simple 1.25 Dtc below 3.2 km, else
/// 1.17 Dtc^1.13 / 3.2^0.13.
pub fn final_crater_km(transient_m: f64) -> f64 {
    let dt = transient_m / 1000.0;
    let simple = 1.25 * dt;
    if simple < 3.2 {
        simple
    } else {
        1.17 * powf(dt, 1.13) / powf(3.2, 0.13)
    }
}
/// Airburst: iron (rho >= 5000) below 30 m, others below 120 m.
pub fn is_airburst(d_m: f64, rho: f64) -> bool {
    if rho >= 5000.0 {
        d_m < 30.0
    } else {
        d_m < 120.0
    }
}
/// Airburst height, km: max(3, 35 - 0.5 D_m) (Chelyabinsk ~25 km, Tunguska ~8 km).
pub fn airburst_height_km(d_m: f64) -> f64 {
    (35.0 - 0.5 * d_m).max(3.0)
}
/// Entry angle from a uniform, sin^2-distributed (mode 45 deg), clamped to [15, 85].
pub fn entry_angle_deg(u: f64) -> f64 {
    we_core::math::to_deg(asin(sqrt(u.clamp(0.0, 1.0)))).clamp(15.0, 85.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::{blast_radius_km, G0, J_PER_MT};

    #[test]
    fn spec_ranges() {
        let chel = impact_energy_j(19.0, 19000.0, 3300.0) / J_PER_MT;
        assert!((0.3..=0.7).contains(&chel), "{chel}");
        let tung = impact_energy_j(55.0, 15000.0, 3000.0) / J_PER_MT;
        assert!((3.0..=30.0).contains(&tung), "{tung}");
        let br = blast_radius_km(12000.0, 1.0);
        assert!((20.0..=45.0).contains(&br), "{br}");
        let chx = impact_energy_j(10000.0, 20000.0, 3000.0) / J_PER_MT;
        assert!((5e7..=2e8).contains(&chx), "{chx}");
        let cr = final_crater_km(transient_crater_m(10000.0, 20000.0, 3000.0, TARGET_RHO, G0, 45.0));
        assert!((100.0..=200.0).contains(&cr), "{cr}");
        let bar = final_crater_km(transient_crater_m(50.0, 12800.0, 7800.0, 2500.0, G0, 45.0));
        assert!((0.9..=1.7).contains(&bar), "{bar}");
        let r1 = 1.0 / impact_rate_above(1.0);
        assert!((4e5..=1.2e6).contains(&r1));
        let r10 = 1.0 / impact_rate_above(10.0);
        assert!((5e7..=2e8).contains(&r10));
        let r05 = 1.0 / impact_rate_above(0.05);
        assert!((500.0..=3000.0).contains(&r05));
    }
}
