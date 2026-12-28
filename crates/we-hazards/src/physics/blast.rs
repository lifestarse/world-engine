//! Blast and heat of explosions (p5 3.2; Glasstone & Dolan scaling). The curve is that of a burst in the
//! Earth's air at sea level; Sachs scaling carries it to the air of another planet.

use super::EARTH_PRESSURE_BAR;
use we_core::math::{cbrt, exp, powf, sqrt, PI};

/// Urban disc radius of a targeted city, km.
pub const URBAN_KM: f64 = 30.0;
/// Share of a region's population living in its targeted city.
pub const URBAN_SHARE: f64 = 0.3;

/// Radius of a given overpressure in air of `pressure_bar`, km: 0.63 Y^(1/3) (5/psi)^0.5 (p/p0)^(1/6).
/// Sachs: distances scale with (Y/p)^(1/3) at a given psi/p, so with psi ~ r^-2 the radius of an absolute
/// overpressure goes as Y^(1/3) p^(1/6). Without air there is no blast wave: 0.
pub fn blast_radius_km(yield_kt: f64, psi: f64, pressure_bar: f64) -> f64 {
    if !(pressure_bar > 0.0) {
        return 0.0;
    }
    0.63 * cbrt(yield_kt.max(0.0)) * powf(pressure_bar / EARTH_PRESSURE_BAR, 1.0 / 6.0) * sqrt(5.0 / psi)
}
/// Overpressure at slant distance d, psi: 5 (r5/max(d, 0.01))^2 (0 if r5 <= 0).
pub fn overpressure_psi(yield_kt: f64, d_km: f64, pressure_bar: f64) -> f64 {
    let r5 = blast_radius_km(yield_kt, 5.0, pressure_bar);
    if !(r5 > 0.0) {
        return 0.0;
    }
    let x = r5 / d_km.max(0.01);
    5.0 * x * x
}
/// Death share at an overpressure: 0 below 1 psi, else min(0.98, 0.5 (psi/5)^1.2).
pub fn blast_death_share(psi: f64) -> f64 {
    if psi < 1.0 {
        0.0
    } else {
        (0.5 * powf(psi / 5.0, 1.2)).min(0.98)
    }
}
/// Analytic integral of the death share over area, km2 (100 kt -> ~41.5 km2 on Earth).
pub fn blast_lethal_area_km2(yield_kt: f64, pressure_bar: f64) -> f64 {
    let r5 = blast_radius_km(yield_kt, 5.0, pressure_bar);
    if !(r5 > 0.0) {
        return 0.0;
    }
    let rc = r5 * powf(0.5 / 0.98, 1.0 / 2.4);
    let r1 = r5 * sqrt(5.0);
    PI * (0.98 * rc * rc + powf(r5, 2.4) * (powf(rc, -0.4) - powf(r1, -0.4)) / 0.4)
}
/// Death share of a city hit by N bursts (Poisson overlap): min(0.98, 1 - exp(-N A / (pi urban^2))).
pub fn city_death_share(yield_kt: f64, n: u32, urban_km: f64, pressure_bar: f64) -> f64 {
    let a = blast_lethal_area_km2(yield_kt, pressure_bar);
    (1.0 - exp(-f64::from(n) * a / (PI * urban_km * urban_km))).min(0.98)
}
/// Third-degree burn radius in the Earth's air, km: 0.72 Y^0.41 (not used by chains).
pub fn thermal_radius_km(yield_kt: f64) -> f64 {
    0.72 * powf(yield_kt.max(0.0), 0.41)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_ranges() {
        assert!((1.3..=2.0).contains(&blast_radius_km(15.0, 5.0, EARTH_PRESSURE_BAR)));
        assert!((5.0..=7.5).contains(&blast_radius_km(1000.0, 5.0, EARTH_PRESSURE_BAR)));
        assert!((9.0..=15.0).contains(&thermal_radius_km(1000.0)));
        let a = blast_lethal_area_km2(100.0, EARTH_PRESSURE_BAR);
        assert!((a - 41.5).abs() < 1.0, "{a}");
    }

    #[test]
    fn the_air_of_the_planet_carries_the_blast() {
        let at = |p: f64| blast_radius_km(1000.0, 5.0, p);
        // 64 times the pressure doubles the radius (Sachs), the area grows fourfold
        assert!((at(64.0 * EARTH_PRESSURE_BAR) / at(EARTH_PRESSURE_BAR) - 2.0).abs() < 1e-12);
        assert!((blast_lethal_area_km2(100.0, 64.0 * EARTH_PRESSURE_BAR) / blast_lethal_area_km2(100.0, EARTH_PRESSURE_BAR) - 4.0).abs() < 1e-9);
        assert!(at(0.006) < 0.5 * at(EARTH_PRESSURE_BAR));
        assert_eq!((at(0.0), overpressure_psi(1000.0, 1.0, 0.0), city_death_share(1000.0, 5, URBAN_KM, 0.0)), (0.0, 0.0, 0.0));
    }
}
