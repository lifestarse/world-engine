//! \[NEW\] How the lumps of dark matter grow that galaxies sit in.
//!
//! Given is how uneven matter was (its strength over 8 Mpc/h and its slope, both measured from the first light); from it
//! follow how many lumps there are of each mass and how a lump of today grew. Lumps after Sheth & Tormen (1999), their
//! growth after Correa et al. (2015), the spectrum after Bardeen et al. (1986) with the damping of Sugiyama (1995).

use super::consts::*;
use super::cosmology::{
    h_lambda_per_yr, hubble_per_yr, ln_scale_unchecked, t_now, time_of_ln_scale,
};
use std::sync::OnceLock;
use we_core::math;

/// Unevenness of matter over 8 Mpc/h today, and the slope of its spectrum (Planck 2018-like).
const SIGMA_8: f64 = 0.811;
const SLOPE: f64 = 0.965;
/// A lump falls together when its excess would have grown so far.
const FALLS: f64 = 1.686;
const LOG_LO: f64 = 4.0;
const LOG_STEP: f64 = 0.1;
const ROWS: usize = 131;
/// \[A\] Gas in a lump of such a mass cools by its hydrogen molecules and makes the first stars, Msun.
const FIRST_COOLS_MSUN: f64 = 1.0e6;

fn h() -> f64 {
    H0_KM_S_MPC / 100.0
}

/// Matter in a cubic Mpc today, Msun.
pub fn matter_per_mpc3() -> f64 {
    2.775e11 * h() * h() * OMEGA_M
}

/// Unevenness by the mass of the lump, today: ln sigma at each row.
fn table() -> &'static Vec<f64> {
    static ONE: OnceLock<Vec<f64>> = OnceLock::new();
    ONE.get_or_init(|| {
        let shape =
            OMEGA_M * h() * h() * math::exp(-OMEGA_B * (1.0 + math::sqrt(2.0 * h()) / OMEGA_M));
        let power = |k: f64| {
            let q = k / shape;
            let t = math::ln(1.0 + 2.34 * q) / (2.34 * q)
                * math::powf(
                    1.0 + 3.89 * q
                        + math::powi(16.1 * q, 2)
                        + math::powi(5.46 * q, 3)
                        + math::powi(6.71 * q, 4),
                    -0.25,
                );
            math::powf(k, SLOPE) * t * t
        };
        let uneven = |r: f64| {
            let step = 0.04;
            let mut sum = 0.0;
            let mut ln_k = -9.0;
            let end = 4.0 - math::ln(r);
            while ln_k < end {
                let k = math::exp(ln_k);
                let x = k * r;
                let w = if x < 1e-2 {
                    1.0 - x * x / 10.0
                } else {
                    3.0 * (math::sin(x) - x * math::cos(x)) / (x * x * x)
                };
                sum += k * k * k * power(k) * w * w * step;
                ln_k += step;
            }
            math::sqrt(sum)
        };
        let whole = SIGMA_8 / uneven(8.0 / h());
        (0..ROWS)
            .map(|i| {
                let m = math::powf(10.0, LOG_LO + i as f64 * LOG_STEP);
                let r = math::cbrt(3.0 * m / (4.0 * math::PI * matter_per_mpc3()));
                math::ln(whole * uneven(r))
            })
            .collect()
    })
}

/// (sigma, d ln sigma / d ln M) at a mass, today.
fn uneven_at(m: f64) -> (f64, f64) {
    let t = table();
    let x = ((math::log10(m) - LOG_LO) / LOG_STEP).clamp(0.0, (ROWS - 1) as f64);
    let i = (x as usize).min(ROWS - 2);
    let d = t[i + 1] - t[i];
    (
        math::exp(t[i] + (x - i as f64) * d),
        d / (LOG_STEP * math::ln(10.0)),
    )
}

/// Growth of small excesses against today (Carroll, Press & Turner 1992).
fn growth(a: f64) -> f64 {
    let g = |a: f64| {
        let all = OMEGA_M / (a * a * a) + OMEGA_L;
        let (m, l) = (OMEGA_M / (a * a * a) / all, OMEGA_L / all);
        2.5 * m / (math::powf(m, 4.0 / 7.0) - l + (1.0 + m / 2.0) * (1.0 + l / 70.0))
    };
    a * g(a) / g(1.0)
}

/// Lumps in a cubic Mpc today for each step of ln M.
pub fn lumps_per_mpc3(m: f64) -> f64 {
    let (s, slope) = uneven_at(m);
    let v = FALLS / s;
    let av = 0.707 * v * v;
    let f = 0.3222
        * math::sqrt(2.0 * av / math::PI)
        * (1.0 + math::powf(av, -0.3))
        * math::exp(-0.5 * av);
    matter_per_mpc3() / m * f * slope.abs()
}

/// Mass at the time `t` of the lump that weighs `m0` today, Msun.
pub fn lump_mass(m0: f64, t: f64) -> f64 {
    let z = (math::exp(-ln_scale_unchecked(t.min(t_now()))) - 1.0).max(0.0);
    let lg = math::log10(m0);
    let formed = -0.0064 * lg * lg + 0.0237 * lg + 1.8837;
    let part = 4.137 * math::powf(formed, -0.9476);
    let (s0, s1) = (uneven_at(m0).0, uneven_at(m0 / part).0);
    let f = 1.0 / math::sqrt(s1 * s1 - s0 * s0);
    let d = 1e-3;
    let slope = (growth(1.0 / (1.0 + d)) - 1.0) / d;
    let alpha = (FALLS * math::sqrt(2.0 / math::PI) * slope + 1.0) * f;
    m0 * math::powf(1.0 + z, alpha) * math::exp(-f * z)
}

/// \[NEW\] Mass, Msun, that whole lumps weighing from `lo` to `hi` bring between two times to a lump that weighs `m` then.
/// What is lighter than half of it falls in; two halves are the lump itself. The same unevenness that says how many lumps
/// there are says how often they meet (Lacey & Cole 1993), with the correction of Parkinson et al. (2008) for lumps that
/// were counted as they fell together in reckoned universes.
pub fn brought_by(m: f64, lo: f64, hi: f64, from: f64, till: f64) -> f64 {
    let hi = hi.min(0.5 * m);
    if !(hi > lo) {
        return 0.0;
    }
    let bar = |t: f64| FALLS / growth(math::exp(ln_scale_unchecked(t)));
    let (then, step) = (bar(0.5 * (from + till)), bar(from) - bar(till));
    let whole = uneven_at(m).0;
    const PARTS: usize = 4;
    let width = math::ln(hi / lo) / PARTS as f64;
    let sum: f64 = (0..PARTS)
        .map(|i| {
            let (s, slope) = uneven_at(lo * math::exp((i as f64 + 0.5) * width));
            let told = 0.57 * math::powf(s / whole, 0.38) * math::powf(then / whole, -0.01);
            told * 2.0 * s * s * slope.abs() / math::powf(s * s - whole * whole, 1.5)
        })
        .sum();
    m * step * sum * width / math::sqrt(2.0 * math::PI)
}

/// \[NEW\] Time until a galaxy whose lump weighs the part `part` of the one it fell into has lost its turn to the drag of
/// all it passes and sinks into the middle, yr (Boylan-Kolchin et al. 2008, an orbit of middle roundness).
pub fn sinks_in_yr(part: f64, t: f64) -> f64 {
    let once_round = 0.1 / hubble_per_yr(math::exp(ln_scale_unchecked(t)));
    0.56 * math::powf(part, -1.3) / math::ln(1.0 + 1.0 / part) * once_round
}

/// When the lump that weighs `m0` today is first heavy enough for stars, yr.
pub fn first_stars(m0: f64) -> f64 {
    let (mut lo, mut hi) = (time_of_ln_scale(-math::ln(200.0)), t_now());
    for _ in 0..60 {
        let mid = math::sqrt(lo * hi);
        if lump_mass(m0, mid) < FIRST_COOLS_MSUN {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi
}

/// Speed of a circling body at the edge of a lump of mass `m` at the time `t`, km/s.
pub fn circling_km_s(m: f64, t: f64) -> f64 {
    let rate = hubble_per_yr(math::exp(ln_scale_unchecked(t))).max(h_lambda_per_yr()) / YEAR;
    math::cbrt(10.0 * G * m * M_SUN * rate) / 1000.0
}

/// \[A\] Length of the disk against the lump: what turning the lump got from its neighbours, kept by the gas as it fell
/// in; the Milky Way has 2600 pc.
const DISK_PART: f64 = 0.0118;

/// Length over which the disk of stars thins out by e, of a galaxy in a lump of mass `m0` today, pc.
pub fn disk_length_pc(m0: f64) -> f64 {
    let rate = hubble_per_yr(1.0) / YEAR;
    DISK_PART * circling_km_s(m0, t_now()) * 1000.0 / (10.0 * rate) / PC
}

/// The lumps that hold a galaxy of the address tree: from 10^10.5 to 10^14.5 Msun, in steps of 0.05 dex.
pub const GALAXY_LUMPS: (f64, f64, usize) = (10.5, 0.05, 81);

/// Of all galaxies the share in lumps up to each step, and how many there are in a cubic Mpc.
pub fn galaxies() -> &'static (Vec<f64>, f64) {
    static ONE: OnceLock<(Vec<f64>, f64)> = OnceLock::new();
    ONE.get_or_init(|| {
        let (lo, step, rows) = GALAXY_LUMPS;
        let mut sum = 0.0;
        let mut up_to: Vec<f64> = (0..rows)
            .map(|i| {
                let m = math::powf(10.0, lo + i as f64 * step);
                sum += lumps_per_mpc3(m) * step * math::ln(10.0);
                sum
            })
            .collect();
        for x in &mut up_to {
            *x /= sum;
        }
        (up_to, sum)
    })
}

/// The lump of a galaxy drawn with `u` in [0, 1) among all there are, Msun.
pub fn drawn_lump(u: f64) -> f64 {
    let i = galaxies()
        .0
        .partition_point(|x| *x <= u)
        .min(GALAXY_LUMPS.2 - 1);
    math::powf(10.0, GALAXY_LUMPS.0 + i as f64 * GALAXY_LUMPS.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lumps_are_as_counted_in_the_sky() {
        // About one lump of the mass of the Milky Way's in 250 cubic Mpc for each e-fold of mass.
        let n = lumps_per_mpc3(1.3e12);
        assert!((1.0e-3..5.0e-3).contains(&n), "{n}");
        assert!((lump_mass(1.3e12, t_now()) / 1.3e12 - 1.0).abs() < 1e-9);
        let t = first_stars(1.3e12);
        assert!((5.0e7..3.0e8).contains(&t), "{t}");
    }
}
