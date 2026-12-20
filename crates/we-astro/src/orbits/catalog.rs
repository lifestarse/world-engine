//! Solar System reference data (p2 3.5), embedded as constants.
//!
//! Sources: Standish (JPL), "Keplerian Elements for Approximate Positions of the Major Planets",
//! 1800-2050 AD table (Earth = Earth-Moon barycentre); La2004 (Laskar et al. 2004) fundamental
//! frequencies; Meeus mean lunar elements; IAU pole RA/Dec J2000.

use super::consts::DEG;
use we_core::math;

/// One planet row: name, (a AU, e, i deg, L deg, varpi deg, node deg), rates of the same per century,
/// Msun / m (Earth: Sun / (Earth + Moon)), radius km, mass kg.
pub struct PlanetRow {
    pub name: &'static str,
    pub elements: [f64; 6],
    pub rates_per_century: [f64; 6],
    pub inverse_mass: f64,
    pub radius_km: f64,
    pub mass_kg: f64,
    pub rocky: bool,
}

pub const PLANETS: [PlanetRow; 8] = [
    PlanetRow { name: "Mercury", elements: [0.38709927, 0.20563593, 7.00497902, 252.25032350, 77.45779628, 48.33076593], rates_per_century: [0.00000037, 0.00001906, -0.00594749, 149472.67411175, 0.16047689, -0.12534081], inverse_mass: 6023600.0, radius_km: 2439.7, mass_kg: 3.3011e23, rocky: true },
    PlanetRow { name: "Venus", elements: [0.72333566, 0.00677672, 3.39467605, 181.97909950, 131.60246718, 76.67984255], rates_per_century: [0.00000390, -0.00004107, -0.00078890, 58517.81538729, 0.00268329, -0.27769418], inverse_mass: 408523.71, radius_km: 6051.8, mass_kg: 4.8675e24, rocky: true },
    PlanetRow { name: "Earth", elements: [1.00000261, 0.01671123, -0.00001531, 100.46457166, 102.93768193, 0.0], rates_per_century: [0.00000562, -0.00004392, -0.01294668, 35999.37244981, 0.32327364, 0.0], inverse_mass: 328900.56, radius_km: 6371.0, mass_kg: 5.9722e24, rocky: true },
    PlanetRow { name: "Mars", elements: [1.52371034, 0.09339410, 1.84969142, -4.55343205, -23.94362959, 49.55953891], rates_per_century: [0.00001847, 0.00007882, -0.00813131, 19140.30268499, 0.44441088, -0.29257343], inverse_mass: 3098708.0, radius_km: 3389.5, mass_kg: 6.4171e23, rocky: true },
    PlanetRow { name: "Jupiter", elements: [5.20288700, 0.04838624, 1.30439695, 34.39644051, 14.72847983, 100.47390909], rates_per_century: [-0.00011607, -0.00013253, -0.00183714, 3034.74612775, 0.21252668, 0.20469106], inverse_mass: 1047.3486, radius_km: 69911.0, mass_kg: 1.89813e27, rocky: false },
    PlanetRow { name: "Saturn", elements: [9.53667594, 0.05386179, 2.48599187, 49.95424423, 92.59887831, 113.66242448], rates_per_century: [-0.00125060, -0.00050991, 0.00193609, 1222.49362201, -0.41897216, -0.28867794], inverse_mass: 3497.898, radius_km: 58232.0, mass_kg: 5.6834e26, rocky: false },
    PlanetRow { name: "Uranus", elements: [19.18916464, 0.04725744, 0.77263783, 313.23810451, 170.95427630, 74.01692503], rates_per_century: [-0.00196176, -0.00004397, -0.00242939, 428.48202785, 0.40805281, 0.04240589], inverse_mass: 22902.98, radius_km: 25362.0, mass_kg: 8.6813e25, rocky: false },
    PlanetRow { name: "Neptune", elements: [30.06992276, 0.00859048, 1.77004347, -55.12002969, 44.96476227, 131.78422574], rates_per_century: [0.00026291, 0.00005105, 0.00035372, 218.45945325, -0.32241464, -0.00508664], inverse_mass: 19412.24, radius_km: 24622.0, mass_kg: 1.02413e26, rocky: false },
];

/// IAU pole (RA, Dec) J2000, degrees.
pub const POLES_RA_DEC: [(&str, f64, f64); 3] = [("Mars", 317.681, 52.887), ("Jupiter", 268.057, 64.495), ("Saturn", 40.589, 83.537)];

pub fn pole_of(planet: &str) -> Option<(f64, f64)> {
    POLES_RA_DEC.iter().find(|(n, _, _)| *n == planet).map(|&(_, ra, dec)| (ra, dec))
}

const N_IO: f64 = 203.488955 * 365.25;
const N_EUROPA: f64 = 101.374724 * 365.25;
/// Exact Laplace resonance L1 - 3 L2 + 2 L3 = 180 deg.
const N_GANYMEDE: f64 = (3.0 * N_EUROPA - N_IO) / 2.0;

/// Moon row: name, parent, a km, e, i deg (Moon: to the ecliptic; others: to the planet equator),
/// L0, varpi0, node0 deg, mass kg, radius km, varpi rate, node rate deg/yr, n deg/yr (None = Kepler).
/// Phases of non-Moon satellites are conventional, not ephemeris.
pub struct MoonRow {
    pub name: &'static str,
    pub parent: &'static str,
    pub a_km: f64,
    pub e: f64,
    pub i_deg: f64,
    pub l_deg: f64,
    pub varpi_deg: f64,
    pub node_deg: f64,
    pub mass_kg: f64,
    pub radius_km: f64,
    pub varpi_rate: f64,
    pub node_rate: f64,
    pub n_deg_yr: Option<f64>,
}

pub const MOONS: [MoonRow; 8] = [
    MoonRow { name: "Moon", parent: "Earth", a_km: 384399.0, e: 0.0549, i_deg: 5.145, l_deg: 218.3164, varpi_deg: 83.3532, node_deg: 125.0445, mass_kg: 7.342e22, radius_km: 1737.4, varpi_rate: 40.690137, node_rate: -19.34136, n_deg_yr: Some(4812.678812) },
    MoonRow { name: "Io", parent: "Jupiter", a_km: 421700.0, e: 0.0041, i_deg: 0.05, l_deg: 0.0, varpi_deg: 0.0, node_deg: 0.0, mass_kg: 8.932e22, radius_km: 1821.6, varpi_rate: 0.0, node_rate: 0.0, n_deg_yr: Some(N_IO) },
    MoonRow { name: "Europa", parent: "Jupiter", a_km: 671034.0, e: 0.0094, i_deg: 0.47, l_deg: 90.0, varpi_deg: 0.0, node_deg: 0.0, mass_kg: 4.800e22, radius_km: 1560.8, varpi_rate: 0.0, node_rate: 0.0, n_deg_yr: Some(N_EUROPA) },
    MoonRow { name: "Ganymede", parent: "Jupiter", a_km: 1070412.0, e: 0.0013, i_deg: 0.20, l_deg: 225.0, varpi_deg: 0.0, node_deg: 0.0, mass_kg: 1.482e23, radius_km: 2634.1, varpi_rate: 0.0, node_rate: 0.0, n_deg_yr: Some(N_GANYMEDE) },
    MoonRow { name: "Callisto", parent: "Jupiter", a_km: 1882709.0, e: 0.0074, i_deg: 0.19, l_deg: 270.0, varpi_deg: 0.0, node_deg: 0.0, mass_kg: 1.076e23, radius_km: 2410.3, varpi_rate: 0.0, node_rate: 0.0, n_deg_yr: None },
    MoonRow { name: "Titan", parent: "Saturn", a_km: 1221870.0, e: 0.0288, i_deg: 0.34, l_deg: 0.0, varpi_deg: 0.0, node_deg: 0.0, mass_kg: 1.3452e23, radius_km: 2574.7, varpi_rate: 0.0, node_rate: 0.0, n_deg_yr: None },
    MoonRow { name: "Phobos", parent: "Mars", a_km: 9376.0, e: 0.0151, i_deg: 1.08, l_deg: 0.0, varpi_deg: 0.0, node_deg: 0.0, mass_kg: 1.0659e16, radius_km: 11.27, varpi_rate: 0.0, node_rate: 0.0, n_deg_yr: None },
    MoonRow { name: "Deimos", parent: "Mars", a_km: 23463.0, e: 0.0002, i_deg: 1.79, l_deg: 0.0, varpi_deg: 0.0, node_deg: 0.0, mass_kg: 1.4762e15, radius_km: 6.2, varpi_rate: 0.0, node_rate: 0.0, n_deg_yr: None },
];

/// La2004 fundamental frequencies, "/yr, ascending.
pub const LASKAR_G: [f64; 8] = [0.673, 3.088, 4.257, 5.59, 7.452, 17.368, 17.916, 28.245];
pub const LASKAR_S: [f64; 8] = [-26.348, -18.850, -17.755, -7.05, -5.59, -2.993, -0.692, 0.0];

pub const EARTH_OBLIQUITY_DEG: f64 = 23.4393;
/// Luni-solar precession, "/yr.
pub const EARTH_PRECESSION_ARCSEC_YR: f64 = 50.385;
pub const EARTH_ROTATION_H: f64 = 23.9344696;
pub const EARTH_DYNAMICAL_ELLIPTICITY: f64 = 0.0032738;

/// (i, node) of an orbit given relative to a planet's equator, converted to the J2000 ecliptic, deg (p2 3.6).
pub fn equator_to_ecliptic(ra_deg: f64, dec_deg: f64, i_deg: f64, node_deg: f64) -> (f64, f64) {
    let (ra, dec, eps) = (ra_deg * DEG, dec_deg * DEG, EARTH_OBLIQUITY_DEG * DEG);
    let (px, py, pz) = (math::cos(dec) * math::cos(ra), math::cos(dec) * math::sin(ra), math::sin(dec));
    let pole = [px, math::cos(eps) * py + math::sin(eps) * pz, -math::sin(eps) * py + math::cos(eps) * pz];
    let norm = math::hypot(pole[0], pole[1]);
    let ex = [-pole[1] / norm, pole[0] / norm, 0.0];
    let ey = crate::util::v3::cross(pole, ex);
    let (inc, node) = (i_deg * DEG, node_deg * DEG);
    let local = [math::sin(inc) * math::sin(node), -math::sin(inc) * math::cos(node), math::cos(inc)];
    let h: Vec<f64> = (0..3).map(|k| local[0] * ex[k] + local[1] * ey[k] + local[2] * pole[k]).collect();
    (math::acos(h[2].clamp(-1.0, 1.0)) / DEG, crate::util::wrap_360(math::atan2(h[0], -h[1]) / DEG))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equator_conversion_references() {
        let cases = [("Titan", "Saturn", 28.3922, 169.5275), ("Io", "Jupiter", 2.2667, 337.8246), ("Phobos", "Mars", 27.7974, 82.9079)];
        for (moon, parent, i_ref, node_ref) in cases {
            let row = MOONS.iter().find(|r| r.name == moon).unwrap();
            let (ra, dec) = pole_of(parent).unwrap();
            let (i, node) = equator_to_ecliptic(ra, dec, row.i_deg, row.node_deg);
            assert!((i - i_ref).abs() < 1e-3, "{moon} i {i}");
            assert!((node - node_ref).abs() < 1e-3, "{moon} node {node}");
        }
    }
}
