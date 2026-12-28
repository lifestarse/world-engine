//! Star, sky and orbital-debris hazards (p5 3.2).

use we_core::math::powf;

/// Flares per year with energy >= E J: 0.01 activity (1e25/E) (Carrington ~1e25 J per ~100 yr).
pub fn flare_rate_above(e_j: f64, activity: f64) -> f64 {
    0.01 * activity * (1e25 / e_j)
}
/// Supernovae per year within d pc: 1.5e-9 (d/8)^3 (Gehrels et al. 2003).
pub fn supernova_rate_within(pc: f64) -> f64 {
    let x = pc / 8.0;
    1.5e-9 * x * x * x
}
/// Ozone column loss: min(0.7, 0.45 (8/max(pc, 0.1))^2).
pub fn supernova_ozone_loss(pc: f64) -> f64 {
    let x = 8.0 / pc.max(0.1);
    (0.45 * x * x).min(0.7)
}
/// Surface dose, Gy: 5 / max(pc, 0.1)^2.
pub fn supernova_dose_gy(pc: f64) -> f64 {
    let p = pc.max(0.1);
    5.0 / (p * p)
}
/// Radiation death share: 0.95 D^4 / (D^4 + LD50^4), LD50 = 4 Gy.
pub fn supernova_radiation_death(pc: f64) -> f64 {
    let d = supernova_dose_gy(pc);
    let d4 = powf(d, 4.0);
    0.95 * d4 / (d4 + powf(4.0, 4.0))
}
/// Re-entry kinetic energy, J: (1/2) m v^2 at the speed of a low orbit, v^2 = g R (7.9 km/s at the Earth).
pub fn reentry_energy_j(mass_kg: f64, g: f64, radius_km: f64) -> f64 {
    0.5 * mass_kg * g * radius_km * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_ranges() {
        let f = 1.0 / flare_rate_above(1e25, 1.0);
        assert!((50.0..=200.0).contains(&f));
        assert!((0.3..=0.6).contains(&supernova_ozone_loss(8.0)));
        assert!(supernova_ozone_loss(50.0) < 0.05);
        let r = supernova_rate_within(8.0) * 1e9;
        assert!((1.0..=2.0).contains(&r));
        let e = reentry_energy_j(420_000.0, crate::physics::G0, crate::physics::R_EARTH_KM);
        assert!((1e13..=1.6e13).contains(&e));
        // the Moon: 1.68 km/s
        let m = reentry_energy_j(420_000.0, 1.625, 1737.4);
        assert!((m / (0.5 * 420_000.0 * 1680.0 * 1680.0) - 1.0).abs() < 0.01, "{m}");
    }
}
