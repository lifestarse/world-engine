//! Impacts (p5 3.2).

use super::{EARTH_ORBITAL_SPEED_KMS, G0, R_EARTH_KM};
use we_core::math::{asin, powf, sin, sqrt, to_rad, PI};

/// Earth rate of impactors at or above D km per year: 1.4e-6 D^-2.15 (1 km every ~700 kyr).
pub fn impact_rate_above(d_km: f64) -> f64 {
    1.4e-6 * powf(d_km, -2.15)
}
/// Square of the escape speed of a body, km2/s2: 2 g R.
fn escape2(g: f64, radius_km: f64) -> f64 {
    2.0 * g * radius_km / 1000.0
}
/// Entry speed at a planet, km/s, of a body that would hit the Earth at `v_earth_kms`: sqrt(v_esc^2 + v_inf^2),
/// the speed far from the planet growing with its orbital speed: v_inf = v_inf_earth v_orb / 29.78 and
/// v_inf_earth^2 = v_earth^2 - v_esc_earth^2. Written as the differences to the Earth, so the reference gives
/// `v_earth_kms` back.
pub fn entry_speed_kms(v_earth_kms: f64, g: f64, radius_km: f64, orbital_speed_kms: f64) -> f64 {
    let v2 = v_earth_kms * v_earth_kms;
    let esc = escape2(G0, R_EARTH_KM);
    let k = orbital_speed_kms / EARTH_ORBITAL_SPEED_KMS;
    sqrt((v2.max(esc) + (escape2(g, radius_km) - esc) + (v2 - esc).max(0.0) * (k * k - 1.0)).max(0.0))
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
/// Simple-to-complex transition diameter of craters on the Earth, km (Collins et al. 2005).
pub const EARTH_COMPLEX_CRATER_KM: f64 = 3.2;
/// Final crater diameter, km (Collins et al. 2005): simple 1.25 Dtc below the transition Dc, else
/// 1.17 Dtc^1.13 / Dc^0.13. Dc = 3.2 km on the Earth and goes as 1/g.
pub fn final_crater_km(transient_m: f64, g: f64) -> f64 {
    let dt = transient_m / 1000.0;
    let simple = 1.25 * dt;
    let dc = EARTH_COMPLEX_CRATER_KM * (G0 / g);
    if simple < dc {
        simple
    } else {
        1.17 * powf(dt, 1.13) / powf(dc, 0.13)
    }
}
/// Airburst: iron (rho >= 5000) below 30 m, others below 120 m (sizes of the Earth's air); never without air.
pub fn is_airburst(d_m: f64, rho: f64, pressure_bar: f64) -> bool {
    if !(pressure_bar > 0.0) {
        return false;
    }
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
    use crate::physics::{blast_radius_km, EARTH_PRESSURE_BAR, J_PER_MT};

    #[test]
    fn spec_ranges() {
        let chel = impact_energy_j(19.0, 19000.0, 3300.0) / J_PER_MT;
        assert!((0.3..=0.7).contains(&chel), "{chel}");
        let tung = impact_energy_j(55.0, 15000.0, 3000.0) / J_PER_MT;
        assert!((3.0..=30.0).contains(&tung), "{tung}");
        let br = blast_radius_km(12000.0, 1.0, EARTH_PRESSURE_BAR);
        assert!((20.0..=45.0).contains(&br), "{br}");
        let chx = impact_energy_j(10000.0, 20000.0, 3000.0) / J_PER_MT;
        assert!((5e7..=2e8).contains(&chx), "{chx}");
        let cr = final_crater_km(transient_crater_m(10000.0, 20000.0, 3000.0, TARGET_RHO, G0, 45.0), G0);
        assert!((100.0..=200.0).contains(&cr), "{cr}");
        let bar = final_crater_km(transient_crater_m(50.0, 12800.0, 7800.0, 2500.0, G0, 45.0), G0);
        assert!((0.9..=1.7).contains(&bar), "{bar}");
        let r1 = 1.0 / impact_rate_above(1.0);
        assert!((4e5..=1.2e6).contains(&r1));
        let r10 = 1.0 / impact_rate_above(10.0);
        assert!((5e7..=2e8).contains(&r10));
        let r05 = 1.0 / impact_rate_above(0.05);
        assert!((500.0..=3000.0).contains(&r05));
    }

    #[test]
    fn the_planet_sets_the_speed_the_crater_and_the_airburst() {
        for v in [13.0, 20.5, 47.3] {
            assert_eq!(entry_speed_kms(v, G0, R_EARTH_KM, EARTH_ORBITAL_SPEED_KMS), v);
        }
        // Mars: v_esc 5.03 km/s, orbit 24.07 km/s
        let v = entry_speed_kms(20.0, 3.72, 3389.5, 24.07);
        let inf = (400.0 - 2.0 * G0 * 6.371) * (24.07 / 29.78) * (24.07 / 29.78);
        assert!((v - sqrt(2.0 * 3.72 * 3.3895 + inf)).abs() < 1e-9 && v < 20.0, "{v}");
        // a 5 km transient crater is complex on the Earth and still simple under a sixth of its gravity
        assert!(final_crater_km(5000.0, G0) < 6.25);
        assert_eq!(final_crater_km(5000.0, G0 / 6.0), 6.25);
        assert!(is_airburst(50.0, 3000.0, 0.006) && !is_airburst(50.0, 3000.0, 0.0));
    }
}
