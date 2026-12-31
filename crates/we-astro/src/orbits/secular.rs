//! Laplace-Lagrange secular theory (p2 3.7, Murray & Dermott 1999 ch. 7) and the orbital forcing
//! of climate (p2 3.10: obliquity, climatic precession, daily insolation, Milankovitch periods).
//!
//! Variables: z = k + i h = e exp(i varpi), zeta = q + i p = sin(I/2) exp(i node). The solution is
//! closed form, so a value at any instant costs O(modes).

use super::consts::{ARCSEC, C_AU_YR, DEG, G_SI, MEARTH_KG, MU_SUN, REARTH_KM, TWO_PI, YEAR_S};
use crate::util::{wrap_2pi, Complex};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use we_core::math;

/// Amplitude cap of one obliquity mode: near resonance the linear formula diverges.
pub const MAX_MODE_AMPLITUDE: f64 = 12.0 * DEG;

/// Least points of the trapezoid rule.
const LEAST_POINTS: usize = 256;

/// Laplace coefficients b_s^(j)(alpha) for several j, by the periodic trapezoid rule, N = max(256, 64/(1-alpha)). The j
/// share the dear part, the power of the distance, and most orbits share the angles.
fn laplace_coefficients<const J: usize>(s: f64, js: [f64; J], alpha: f64) -> [f64; J] {
    static ANGLES: OnceLock<Vec<[f64; 3]>> = OnceLock::new();
    let n = LEAST_POINTS.max((64.0 / (1.0 - alpha).max(1e-3)) as usize);
    let step = TWO_PI / n as f64;
    // Cosines of no, one and two times the angle of a point.
    let turn = |m: usize| {
        let psi = m as f64 * step;
        [1.0, math::cos(psi), math::cos(2.0 * psi)]
    };
    let kept = (n == LEAST_POINTS).then(|| ANGLES.get_or_init(|| (0..n).map(turn).collect()));
    let mut total = [0.0; J];
    for m in 0..n {
        let cosines = kept.map_or_else(|| turn(m), |k| k[m]);
        let apart = math::powf(1.0 - 2.0 * alpha * cosines[1] + alpha * alpha, s);
        for (t, j) in total.iter_mut().zip(js) {
            let top = if j == 0.0 || j == 1.0 || j == 2.0 {
                cosines[j as usize]
            } else {
                math::cos(j * (m as f64 * step))
            };
            *t += top / apart;
        }
    }
    total.map(|t| t * step / math::PI)
}

/// One Laplace coefficient b_s^(j)(alpha).
pub fn laplace_coefficient(s: f64, j: f64, alpha: f64) -> f64 {
    let [b] = laplace_coefficients(s, [j], alpha);
    b
}

/// What two orbits ask of the ratio of their sizes: b_{3/2} for j = 0, 1 and 2, and b_{1/2} for j = 0.
#[derive(Copy, Clone, Default)]
struct Ratio {
    b3: [f64; 3],
    b0: f64,
}

/// The coefficients of every pair of orbits, each reckoned once: both of a pair ask for the same.
fn ratios(planets: &[SecularInput]) -> Vec<Vec<Ratio>> {
    let n = planets.len();
    let mut out = vec![vec![Ratio::default(); n]; n];
    for j in 0..n {
        for k in j + 1..n {
            let (x, y) = (planets[j].a_au, planets[k].a_au);
            let alpha = x.min(y) / x.max(y);
            let [b0] = laplace_coefficients(0.5, [0.0], alpha);
            let one = Ratio {
                b3: laplace_coefficients(1.5, [0.0, 1.0, 2.0], alpha),
                b0,
            };
            out[j][k] = one;
            out[k][j] = one;
        }
    }
    out
}

/// Eigenvalues (ascending) and eigenvectors (columns) of a symmetric matrix, cyclic Jacobi.
pub fn jacobi_eigen(matrix: &[Vec<f64>]) -> (Vec<f64>, Vec<Vec<f64>>) {
    let n = matrix.len();
    let mut a: Vec<Vec<f64>> = matrix.to_vec();
    let mut v: Vec<Vec<f64>> = (0..n)
        .map(|i| (0..n).map(|j| if i == j { 1.0 } else { 0.0 }).collect())
        .collect();
    for _ in 0..80 {
        let mut off = 0.0;
        for i in 0..n {
            for j in 0..n {
                if i != j {
                    off += a[i][j] * a[i][j];
                }
            }
        }
        if off < 1e-40 {
            break;
        }
        for p in 0..n.saturating_sub(1) {
            for q in p + 1..n {
                if a[p][q] == 0.0 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let sgn = if theta >= 0.0 { 1.0 } else { -1.0 };
                let t = sgn / (theta.abs() + math::sqrt(theta * theta + 1.0));
                let c = 1.0 / math::sqrt(t * t + 1.0);
                let s = t * c;
                for row in a.iter_mut() {
                    let (akp, akq) = (row[p], row[q]);
                    row[p] = c * akp - s * akq;
                    row[q] = s * akp + c * akq;
                }
                for k in 0..n {
                    let (apk, aqk) = (a[p][k], a[q][k]);
                    a[p][k] = c * apk - s * aqk;
                    a[q][k] = s * apk + c * aqk;
                }
                for row in v.iter_mut() {
                    let (vkp, vkq) = (row[p], row[q]);
                    row[p] = c * vkp - s * vkq;
                    row[q] = s * vkp + c * vkq;
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&x, &y| a[x][x].total_cmp(&a[y][y]));
    let values = order.iter().map(|&i| a[i][i]).collect();
    let vectors = (0..n)
        .map(|r| order.iter().map(|&i| v[r][i]).collect())
        .collect();
    (values, vectors)
}

/// One planet as input of the secular solution.
#[derive(Clone, Debug, PartialEq)]
pub struct SecularInput {
    pub name: String,
    pub mass_msun: f64,
    pub a_au: f64,
    pub e: f64,
    pub i_deg: f64,
    pub varpi_deg: f64,
    pub node_deg: f64,
}

/// Precomputed secular modes of a system.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecularModel {
    pub names: Vec<String>,
    /// Frequencies used for evaluation, rad/yr (override or raw).
    pub g: Vec<f64>,
    pub s: Vec<f64>,
    /// Raw Laplace-Lagrange eigenfrequencies, "/yr, ascending.
    pub g_ll_arcsec: Vec<f64>,
    pub s_ll_arcsec: Vec<f64>,
    /// [planet][mode]: z_j(t) = sum_i e_amp[j][i] exp(i g_i (t - epoch)).
    pub e_amp: Vec<Vec<Complex>>,
    pub i_amp: Vec<Vec<Complex>>,
    /// Frequencies replaced by La2004.
    pub calibrated: bool,
    /// \[NEW\] epoch of the initial conditions (secular segments after collisions), yr.
    #[serde(default)]
    pub epoch_yr: f64,
    /// \[NEW\] (p2 7.12) secular drift of each planet's mean longitude at epoch, d(epsilon)/dt,
    /// rad/yr (see [`mean_motion_corrections`]). Empty in systems saved before it existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dn_rad_yr: Vec<f64>,
    /// \[NEW\] (p2 8 persistence) the frequency override (g, s) in "/yr exactly as given to
    /// [`SecularModel::build`], so a compact save can store only inputs + override and rebuild the
    /// model bit for bit. None = raw Laplace-Lagrange frequencies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_arcsec: Option<(Vec<f64>, Vec<f64>)>,
}

/// d b_{1/2}^(0) / d alpha = b_{3/2}^(1) - alpha b_{3/2}^(0) (Murray & Dermott 1999 eq. 6.70 with
/// s = 1/2, j = 0 and b^(-1) = b^(1)).
pub fn laplace_b0_half_derivative(alpha: f64) -> f64 {
    laplace_coefficient(1.5, 1.0, alpha) - alpha * laplace_coefficient(1.5, 0.0, alpha)
}

/// \[NEW\] (p2 7.12) Secular correction of the mean longitudes, rad/yr.
///
/// The averaged (zeroth order in e and I) direct part of the disturbing function of planet j by
/// planet k is R_j = G m_k / a_> * b_{1/2}^(0)(alpha) / 2 (Murray & Dermott 1999 eq. 7.5; the
/// indirect part averages to zero away from resonance). Lagrange's equation for the mean
/// longitude at epoch gives d(epsilon_j)/dt = -(2 / (n_j a_j)) dR_j/da_j:
/// * k outside j: dR/da_j = G m_k / a_k^2 * b'(alpha) / 2 (> 0: an outer ring slows the planet);
/// * k inside j: dR/da_j = -G m_k / a_j^2 * (b + alpha b') / 2 (< 0: inner mass speeds it up).
///
/// So L(t) = L0 + (n + d epsilon/dt) t at fixed mean a, removing most of the mean-longitude drift
/// against an N-body integration without calibration.
pub fn mean_motion_corrections(planets: &[SecularInput], star_mass: f64) -> Vec<f64> {
    corrections(planets, star_mass, &ratios(planets))
}

fn corrections(planets: &[SecularInput], star_mass: f64, of: &[Vec<Ratio>]) -> Vec<f64> {
    let n = planets.len();
    let mu = MU_SUN * star_mass;
    (0..n)
        .map(|j| {
            let aj = planets[j].a_au;
            let mj = planets[j].mass_msun;
            let nj = math::sqrt(mu * (1.0 + mj / star_mass) / (aj * aj * aj));
            let mut d_r = 0.0;
            for k in 0..n {
                if k == j {
                    continue;
                }
                let ak = planets[k].a_au;
                let gmk = MU_SUN * planets[k].mass_msun;
                let Ratio { b3, b0 } = of[j][k];
                // As in `laplace_b0_half_derivative`.
                let slope = |alpha: f64| b3[1] - alpha * b3[0];
                if ak > aj {
                    d_r += gmk / (ak * ak) * 0.5 * slope(aj / ak);
                } else if ak < aj {
                    let alpha = ak / aj;
                    d_r -= gmk / (aj * aj) * 0.5 * (b0 + alpha * slope(alpha));
                }
            }
            -2.0 / (nj * aj) * d_r
        })
        .collect()
}

impl SecularModel {
    /// Build the modes; `override_arcsec` = (g, s) in "/yr replaces the frequencies but keeps
    /// the Laplace-Lagrange eigenvectors.
    pub fn build(
        planets: &[SecularInput],
        star_mass: f64,
        override_arcsec: Option<(&[f64], &[f64])>,
        epoch_yr: f64,
    ) -> SecularModel {
        let n = planets.len();
        let mu = MU_SUN * star_mass;
        let a: Vec<f64> = planets.iter().map(|p| p.a_au).collect();
        let m: Vec<f64> = planets.iter().map(|p| p.mass_msun).collect();
        let mean: Vec<f64> = (0..n)
            .map(|j| math::sqrt(mu * (1.0 + m[j] / star_mass) / (a[j] * a[j] * a[j])))
            .collect();
        let of = ratios(planets);
        let mut big_a = vec![vec![0.0; n]; n];
        let mut big_b = vec![vec![0.0; n]; n];
        for j in 0..n {
            for k in 0..n {
                if j == k {
                    continue;
                }
                let alpha = a[j].min(a[k]) / a[j].max(a[k]);
                let alpha_bar = if a[k] > a[j] { alpha } else { 1.0 };
                let pref = 0.25 * mean[j] * m[k] / (star_mass + m[j]) * alpha * alpha_bar;
                let [_, b1, b2] = of[j][k].b3;
                big_a[j][j] += pref * b1;
                big_a[j][k] = -pref * b2;
                big_b[j][j] -= pref * b1;
                big_b[j][k] = pref * b1;
            }
            // General-relativistic perihelion precession.
            big_a[j][j] += 3.0 * mean[j] * mu
                / (C_AU_YR * C_AU_YR * a[j] * (1.0 - planets[j].e * planets[j].e));
        }
        let root: Vec<f64> = (0..n)
            .map(|j| math::sqrt(m[j] * mean[j] * a[j] * a[j]))
            .collect();
        let symmetric = |mat: &Vec<Vec<f64>>| -> Vec<Vec<f64>> {
            let s: Vec<Vec<f64>> = (0..n)
                .map(|r| (0..n).map(|c| mat[r][c] * root[r] / root[c]).collect())
                .collect();
            (0..n)
                .map(|r| (0..n).map(|c| 0.5 * (s[r][c] + s[c][r])).collect())
                .collect()
        };
        let (g_raw, g_vec) = jacobi_eigen(&symmetric(&big_a));
        let (s_raw, s_vec) = jacobi_eigen(&symmetric(&big_b));
        let (g, s, calibrated, kept) = match override_arcsec {
            Some((go, so)) if go.len() == n && so.len() == n => (
                go.iter().map(|x| x * ARCSEC).collect(),
                so.iter().map(|x| x * ARCSEC).collect(),
                true,
                Some((go.to_vec(), so.to_vec())),
            ),
            _ => (g_raw.clone(), s_raw.clone(), false, None),
        };
        let z0: Vec<Complex> = planets
            .iter()
            .map(|p| Complex::from_polar(p.e, p.varpi_deg * DEG))
            .collect();
        // Literal formula: a negative inclination gives a negative magnitude (p2 3.7).
        let zeta0: Vec<Complex> = planets
            .iter()
            .map(|p| Complex::from_polar(math::sin(p.i_deg * DEG / 2.0), p.node_deg * DEG))
            .collect();
        let amplitudes = |vec: &Vec<Vec<f64>>, start: &[Complex]| -> Vec<Vec<Complex>> {
            let coeff: Vec<Complex> = (0..n)
                .map(|i| {
                    let mut c = Complex::ZERO;
                    for r in 0..n {
                        c += start[r].scale(vec[r][i] * root[r]);
                    }
                    c
                })
                .collect();
            (0..n)
                .map(|j| {
                    (0..n)
                        .map(|i| coeff[i].scale(vec[j][i] / root[j]))
                        .collect()
                })
                .collect()
        };
        SecularModel {
            names: planets.iter().map(|p| p.name.clone()).collect(),
            g,
            s,
            g_ll_arcsec: g_raw.iter().map(|x| x / ARCSEC).collect(),
            s_ll_arcsec: s_raw.iter().map(|x| x / ARCSEC).collect(),
            e_amp: amplitudes(&g_vec, &z0),
            i_amp: amplitudes(&s_vec, &zeta0),
            calibrated,
            epoch_yr,
            dn_rad_yr: corrections(planets, star_mass, &of),
            override_arcsec: kept,
        }
    }

    /// \[NEW\] The frequency override to rebuild this model with: the stored one, else (for saves
    /// from before it was kept) the evaluation frequencies of a calibrated model in "/yr.
    pub fn override_pair(&self) -> Option<(Vec<f64>, Vec<f64>)> {
        if let Some(o) = &self.override_arcsec {
            return Some(o.clone());
        }
        self.calibrated.then(|| {
            (
                self.g.iter().map(|g| g / ARCSEC).collect(),
                self.s.iter().map(|s| s / ARCSEC).collect(),
            )
        })
    }

    /// (z, zeta) of planet `index` at t.
    pub fn state(&self, index: usize, t_yr: f64) -> (Complex, Complex) {
        let dt = t_yr - self.epoch_yr;
        let mut z = Complex::ZERO;
        for (f, amp) in self.g.iter().zip(&self.e_amp[index]) {
            z += *amp * Complex::cis(f * dt);
        }
        let mut zeta = Complex::ZERO;
        for (f, amp) in self.s.iter().zip(&self.i_amp[index]) {
            zeta += *amp * Complex::cis(f * dt);
        }
        (z, zeta)
    }

    /// Upper bound of e per planet: sum of mode amplitudes.
    pub fn e_bounds(&self) -> Vec<f64> {
        self.e_amp
            .iter()
            .map(|row| row.iter().map(|c| c.abs()).sum())
            .collect()
    }
}

/// Spin state of the home planet (p2 2.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spin {
    pub planet: String,
    /// At t = 0.
    pub obliquity_deg: f64,
    /// psi = alpha cos(obliquity); Earth 50.385.
    pub precession_arcsec_yr: f64,
    /// Phase phi0 of the spin axis in the obliquity solution (Earth 90).
    pub pole_longitude_deg: f64,
    pub rotation_h: f64,
}

/// Reference: dynamical ellipticity (C - A)/C of an Earth turning once in [`REFERENCE_SPIN_H`].
pub const REFERENCE_ELLIPTICITY: f64 = 0.0033;
/// Rotation period, h, [`REFERENCE_ELLIPTICITY`] is given at.
pub const REFERENCE_SPIN_H: f64 = 24.0;

/// Dynamical ellipticity of a planet in hydrostatic balance: the Earth reference scaled by the ratio of
/// centrifugal to gravitational acceleration w^2 R^3 / (G M).
pub fn spin_ellipticity(mass_kg: f64, radius_km: f64, rotation_h: f64) -> f64 {
    let r = radius_km / REARTH_KM;
    let w = REFERENCE_SPIN_H / rotation_h;
    REFERENCE_ELLIPTICITY * w * w * r * r * r / (mass_kg / MEARTH_KG)
}

/// Precession constant alpha, "/yr (psi = alpha cos obliquity). Moons as (mass kg, a km, e).
pub fn precession_constant(
    star_mass: f64,
    a_au: f64,
    rotation_h: f64,
    ellipticity: f64,
    moons: &[(f64, f64, f64)],
    planet_mass_kg: f64,
) -> f64 {
    let n = math::sqrt(MU_SUN * star_mass / (a_au * a_au * a_au)) / YEAR_S;
    let omega = TWO_PI / (rotation_h * 3600.0);
    let mut torque = n * n;
    for &(m, a_km, e) in moons {
        let a_m = a_km * 1000.0;
        let nm2 = G_SI * (planet_mass_kg + m) / (a_m * a_m * a_m);
        torque += nm2 * m / (planet_mass_kg + m) / math::powf(1.0 - e * e, 1.5);
    }
    1.5 * ellipticity * torque / omega * YEAR_S / ARCSEC
}

fn obliquity_wave(sec: &SecularModel, index: usize, spin: &Spin, t_yr: f64) -> f64 {
    let psi = spin.precession_arcsec_yr * ARCSEC;
    let rot = Complex::cis(-spin.pole_longitude_deg * DEG);
    let limit = 0.05 * psi.abs();
    let dt = t_yr - sec.epoch_yr;
    let mut wave = 0.0;
    for (&f, &amp) in sec.s.iter().zip(&sec.i_amp[index]) {
        if f == 0.0 || f.abs() < 1e-9 * psi.abs() {
            continue;
        }
        let mut w = psi + f;
        if w.abs() < limit {
            w = if w >= 0.0 { limit } else { -limit };
        }
        let gain = 2.0 * (f / w).abs() * amp.abs();
        let scale = if gain > 0.0 {
            (MAX_MODE_AMPLITUDE / gain).min(1.0)
        } else {
            1.0
        };
        // The exponent keeps the unclamped psi + s.
        let term = amp * rot * Complex::cis((psi + f) * dt);
        wave -= scale * 2.0 * f / w * term.im;
    }
    wave
}

/// Obliquity at t, radians, clamped to [0, pi/2] (linear theory with a resonance clamp).
pub fn obliquity_rad(sec: &SecularModel, index: usize, spin: &Spin, t_yr: f64) -> f64 {
    obliquity_from(sec, index, spin, spin.obliquity_deg * DEG, 0.0, t_yr)
}

/// Obliquity continued from a known value `eps_at` at time `t_at`.
pub(crate) fn obliquity_from(
    sec: &SecularModel,
    index: usize,
    spin: &Spin,
    eps_at: f64,
    t_at: f64,
    t_yr: f64,
) -> f64 {
    let mean = eps_at - obliquity_wave(sec, index, spin, t_at);
    (mean + obliquity_wave(sec, index, spin, t_yr)).clamp(0.0, math::PI / 2.0)
}

/// A mode for which the linear obliquity theory is unreliable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObliquityResonance {
    pub mode: usize,
    pub s_arcsec_yr: f64,
    /// Infinite gain is reported as f64::MAX.
    pub linear_amplitude_deg: f64,
}

pub fn obliquity_resonances(
    sec: &SecularModel,
    index: usize,
    spin: &Spin,
) -> Vec<ObliquityResonance> {
    let psi = spin.precession_arcsec_yr * ARCSEC;
    let mut out = Vec::new();
    for (mode, (&f, &amp)) in sec.s.iter().zip(&sec.i_amp[index]).enumerate() {
        if f == 0.0 {
            continue;
        }
        let w = psi + f;
        let gain = if w != 0.0 {
            2.0 * (f / w).abs() * amp.abs()
        } else {
            f64::INFINITY
        };
        if w.abs() < 0.05 * psi.abs() || gain > MAX_MODE_AMPLITUDE {
            out.push(ObliquityResonance {
                mode,
                s_arcsec_yr: f / ARCSEC,
                linear_amplitude_deg: if gain.is_finite() {
                    gain / DEG
                } else {
                    f64::MAX
                },
            });
        }
    }
    out
}

/// Daily-mean insolation, W/m^2 (Berger 1978 form); `distance_ratio` = r / a.
pub fn daily_insolation(
    lat_rad: f64,
    declination: f64,
    distance_ratio: f64,
    solar_constant: f64,
) -> f64 {
    let x = -math::tan(lat_rad) * math::tan(declination);
    let h0 = if x <= -1.0 {
        math::PI
    } else if x >= 1.0 {
        0.0
    } else {
        math::acos(x)
    };
    solar_constant / math::PI / (distance_ratio * distance_ratio)
        * (h0 * math::sin(lat_rad) * math::sin(declination)
            + math::cos(lat_rad) * math::cos(declination) * math::sin(h0))
}

/// Local summer solstice of the forcing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Solstice {
    June,
    December,
}

/// Orbital forcing of climate at one time and latitude.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClimateForcing {
    pub t_yr: f64,
    pub eccentricity: f64,
    pub obliquity_deg: f64,
    /// Perihelion longitude from the moving equinox.
    pub perihelion_longitude_deg: f64,
    /// e sin(perihelion from moving equinox).
    pub climatic_precession: f64,
    pub summer_insolation_w_m2: f64,
    pub latitude_deg: f64,
    pub summer_solstice: Solstice,
    pub obliquity_reliable: bool,
}

/// Forcing from (z, obliquity) of the spin planet.
pub(crate) fn forcing_from(
    z: Complex,
    eps: f64,
    spin: &Spin,
    t_yr: f64,
    latitude_deg: f64,
    solar_constant: f64,
    reliable: bool,
) -> ClimateForcing {
    let e = z.abs();
    let varpi = if e > 0.0 { z.arg() } else { 0.0 };
    let psi = spin.precession_arcsec_yr * ARCSEC;
    let moving = wrap_2pi(varpi + psi * t_yr);
    let south = latitude_deg < 0.0;
    let nu = if south { 0.5 } else { 1.5 } * math::PI - moving;
    let ratio = (1.0 - e * e) / (1.0 + e * math::cos(nu));
    let q = daily_insolation(
        latitude_deg * DEG,
        if south { -eps } else { eps },
        ratio,
        solar_constant,
    );
    ClimateForcing {
        t_yr,
        eccentricity: e,
        obliquity_deg: eps / DEG,
        perihelion_longitude_deg: moving / DEG,
        climatic_precession: e * math::sin(moving),
        summer_insolation_w_m2: q,
        latitude_deg,
        summer_solstice: if south {
            Solstice::December
        } else {
            Solstice::June
        },
        obliquity_reliable: reliable,
    }
}

/// Main periods (yr) of eccentricity, obliquity and precession.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CyclePeriods {
    pub eccentricity_yr: Vec<f64>,
    pub obliquity_yr: Vec<f64>,
    pub precession_yr: Vec<f64>,
}

pub fn cycle_periods(sec: &SecularModel, index: usize, spin: &Spin, top: usize) -> CyclePeriods {
    let psi = spin.precession_arcsec_yr * ARCSEC;
    let e_terms: Vec<(f64, f64)> = sec.e_amp[index]
        .iter()
        .zip(&sec.g)
        .map(|(a, &f)| (a.abs(), f))
        .collect();
    let i_terms: Vec<(f64, f64)> = sec.i_amp[index]
        .iter()
        .zip(&sec.s)
        .map(|(a, &f)| (a.abs(), f))
        .collect();
    let mut ecc = Vec::new();
    for a in 0..e_terms.len() {
        for b in a + 1..e_terms.len() {
            let df = (e_terms[a].1 - e_terms[b].1).abs();
            if df > 0.0 {
                ecc.push((e_terms[a].0 * e_terms[b].0, TWO_PI / df));
            }
        }
    }
    let obl: Vec<(f64, f64)> = i_terms
        .iter()
        .filter(|(_, f)| *f != 0.0 && psi + f != 0.0)
        .map(|&(amp, f)| (amp * (f / (psi + f)).abs(), TWO_PI / (psi + f).abs()))
        .collect();
    let pre: Vec<(f64, f64)> = e_terms
        .iter()
        .filter(|(_, f)| psi + f != 0.0)
        .map(|&(amp, f)| (amp, TWO_PI / (psi + f).abs()))
        .collect();
    let pick = |mut rows: Vec<(f64, f64)>| -> Vec<f64> {
        rows.sort_by(|x, y| y.0.total_cmp(&x.0));
        rows.into_iter()
            .take(top)
            .map(|(_, p)| math::round_to(p, 1))
            .collect()
    };
    CyclePeriods {
        eccentricity_yr: pick(ecc),
        obliquity_yr: pick(obl),
        precession_yr: pick(pre),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipticity_follows_spin_size_and_mass() {
        let earth = spin_ellipticity(MEARTH_KG, REARTH_KM, REFERENCE_SPIN_H);
        assert!((earth - REFERENCE_ELLIPTICITY).abs() < 1e-15);
        assert!((spin_ellipticity(MEARTH_KG, REARTH_KM, 12.0) / earth - 4.0).abs() < 1e-12);
        assert!((spin_ellipticity(MEARTH_KG, 2.0 * REARTH_KM, 24.0) / earth - 8.0).abs() < 1e-12);
        assert!((spin_ellipticity(2.0 * MEARTH_KG, REARTH_KM, 24.0) / earth - 0.5).abs() < 1e-12);
        // Mars (0.1074 Earth masses, 3389.5 km, 24.62 h) is flatter than the Earth: 0.0054 observed.
        let mars = spin_ellipticity(6.4171e23, 3389.5, 24.62);
        assert!(mars > 0.004 && mars < 0.006, "{mars}");
    }

    #[test]
    fn laplace_coefficients() {
        assert!((laplace_coefficient(1.5, 1.0, 0.5) - 2.580_500_030_027_335_5).abs() < 1e-12);
        assert!((laplace_coefficient(1.5, 2.0, 0.5) - 1.558_026_443_754_129_4).abs() < 1e-12);
        let mut series = 0.0;
        let mut c = 1.0; // (2n)! / (4^n n!^2)
        for n in 0..200 {
            if n > 0 {
                c *= (2 * n - 1) as f64 / (2 * n) as f64;
            }
            series += c * c * math::powi(0.25, n);
        }
        assert!((laplace_coefficient(0.5, 0.0, 0.5) - 2.0 * series).abs() < 1e-9);
    }

    #[test]
    fn laplace_derivative_matches_finite_difference() {
        for alpha in [0.1, 0.3, 0.5, 0.72] {
            let h = 1e-5;
            let fd = (laplace_coefficient(0.5, 0.0, alpha + h)
                - laplace_coefficient(0.5, 0.0, alpha - h))
                / (2.0 * h);
            assert!(
                (laplace_b0_half_derivative(alpha) - fd).abs() < 1e-7,
                "alpha {alpha}"
            );
        }
    }

    #[test]
    fn mean_motion_corrections_signs_and_size() {
        let p = |name: &str, m: f64, a: f64| SecularInput {
            name: name.into(),
            mass_msun: m,
            a_au: a,
            e: 0.0,
            i_deg: 0.0,
            varpi_deg: 0.0,
            node_deg: 0.0,
        };
        // Earth (3e-6) and Jupiter (9.5e-4): the outer giant slows Earth, the inner planet speeds Jupiter.
        let dn = mean_motion_corrections(&[p("E", 3.0e-6, 1.0), p("J", 9.546e-4, 5.2)], 1.0);
        assert!(dn[0] < 0.0 && dn[1] > 0.0, "{dn:?}");
        let n_e = TWO_PI;
        // Fractional change of order m_J alpha^2 ~ 1e-5.
        assert!(
            (dn[0] / n_e).abs() > 1e-6 && (dn[0] / n_e).abs() < 5e-5,
            "{}",
            dn[0] / n_e
        );
        // A lone planet has no correction.
        assert_eq!(
            mean_motion_corrections(&[p("E", 3.0e-6, 1.0)], 1.0),
            vec![0.0]
        );
    }

    #[test]
    fn jacobi_two_by_two() {
        let (vals, vecs) = jacobi_eigen(&[vec![2.0, 1.0], vec![1.0, 2.0]]);
        assert!((vals[0] - 1.0).abs() < 1e-12 && (vals[1] - 3.0).abs() < 1e-12);
        assert!((vecs[0][0].abs() - math::sqrt(0.5)).abs() < 1e-12);
    }
}
