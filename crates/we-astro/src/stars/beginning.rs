//! \[NEW\] The first minutes and the first light: what the universe is made of before there are stars.
//!
//! Given are the density of ordinary matter, the warmth of the light today and the constants of nature. Why there is
//! matter at all, and not only light, nobody knows: the number of nucleons for each photon is measured, not derived.
//! From these follow the helium of the first minutes, the time when matter outweighs light, and the time when electrons
//! and nuclei join and light goes free.

use super::consts::*;
use super::cosmology::{h0_per_yr, hubble_per_yr, omega_r, time_of_ln_scale};
use std::sync::OnceLock;
use we_core::math;

const PROTON_KG: f64 = 1.672_621_9e-27;
const ELECTRON_KG: f64 = 9.109_383_7e-31;
/// Joule in a million electronvolts.
const MEV: f64 = 1.602_176_634e-13;
/// Neutron over proton, MeV.
const HEAVIER_MEV: f64 = 1.293;
/// Life of a free neutron, s.
const NEUTRON_S: f64 = 879.4;
/// Binding of deuterium, MeV; of hydrogen and of its second level, J.
const DEUTERIUM_MEV: f64 = 2.2246;
const HYDROGEN_J: f64 = 13.605_7e-6 * MEV;
const SECOND_J: f64 = HYDROGEN_J / 4.0;
/// Wave length of the light hydrogen takes in best, m; return from the second level by two photons, 1/s.
const LYMAN_M: f64 = 1.215_67e-7;
const TWO_PHOTON_S: f64 = 8.2246;
/// \[A\] So often a deuteron must have met another before nearly all are bound in helium.
const MET: f64 = 3.0;
const THOMSON_M2: f64 = 6.652_458_7e-29;

/// What the beginning leaves.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Beginning {
    /// Nucleons for each photon.
    pub nucleons_per_photon: f64,
    /// When deuterium holds and nuclei are built, s after the beginning.
    pub nuclei_s: f64,
    /// Share of helium by mass; the rest is hydrogen.
    pub helium: f64,
    /// Matter outweighs light from here on, yr.
    pub matter_rules_yr: f64,
    /// Light goes free, yr, and its warmth then, K.
    pub light_free_yr: f64,
    pub light_free_k: f64,
}

/// Nucleons in a cubic metre today.
fn nucleons_now() -> f64 {
    let h0 = h0_per_yr() / YEAR;
    OMEGA_B * 3.0 * h0 * h0 / (8.0 * math::PI * G) / PROTON_KG
}

fn photons_now() -> f64 {
    let x = K_B * T_CMB0 / (HBAR * C);
    0.243_587_6 * x * x * x
}

/// Age at a warmth in MeV when only light, neutrinos and `kinds` of fast particles count, s.
fn hot_age_s(mev: f64, kinds: f64) -> f64 {
    let kt = mev * MEV;
    let rate2 = 4.0 * math::PI * math::PI * math::PI * G * kinds * math::powi(kt, 4)
        / (45.0 * math::powi(HBAR, 3) * math::powi(C, 5));
    0.5 / math::sqrt(rate2)
}

/// Share of neutrons left when the weak force lets go: the balance n <-> p against the expansion.
fn neutrons_left() -> f64 {
    // x = 1.293 MeV / kT grows with the age as its square root.
    let one_s = hot_age_s(HEAVIER_MEV, 10.75);
    let slope = |x: f64, n: f64| {
        let down = 255.0 / NEUTRON_S * (12.0 + 6.0 * x + x * x) / math::powi(x, 5);
        2.0 * one_s * x * down * (math::exp(-x) * (1.0 - n) - n)
    };
    let (mut x, mut n) = (0.3, 1.0 / (1.0 + math::exp(0.3)));
    while x < 12.0 {
        let h = 0.002 * x;
        let k1 = slope(x, n);
        let k2 = slope(x + 0.5 * h, n + 0.5 * h * k1);
        let k3 = slope(x + 0.5 * h, n + 0.5 * h * k2);
        n += h / 6.0 * (k1 + 4.0 * k2.midpoint(k3) + slope(x + h, n + h * k3));
        x += h;
    }
    n
}

/// When the first deuterium meets deuterium faster than space thins it out: (age in s, helium by mass).
fn first_nuclei() -> (f64, f64) {
    let left = neutrons_left();
    let mut mev = 0.2;
    while mev > 0.02 {
        let age = hot_age_s(mev, 3.363);
        let n = left * math::exp(-age / NEUTRON_S);
        let kt = mev * MEV;
        let warmer = kt / (K_B * T_CMB0);
        let nucleons = nucleons_now() * warmer * warmer * warmer;
        let wave = 2.0 * math::PI * HBAR * HBAR / (0.5 * PROTON_KG * kt);
        let deuterium = 0.75
            * n
            * (1.0 - n)
            * nucleons
            * math::powf(wave, 1.5)
            * math::exp(DEUTERIUM_MEV / mev);
        let t9 = kt / K_B / 1e9;
        // Two deuterons to helium 3 or tritium, m^3/s. [unverified fit]
        let meet = 8.0e8 * math::powf(t9, -2.0 / 3.0) * math::exp(-4.258 / math::cbrt(t9))
            / 6.022e23
            * 1e-6;
        if 2.0 * age * deuterium * nucleons * meet > MET {
            return (age, 2.0 * n);
        }
        mev *= 0.999;
    }
    (0.0, 0.0)
}

/// When light goes free: electrons join hydrogen, and the fog in front of us is one deep. (scale factor)
fn light_free(helium: f64) -> f64 {
    let hydrogen_now = nucleons_now() * (1.0 - helium);
    let joined = |a: f64, x: f64| {
        let t = T_CMB0 / a;
        let kt = K_B * t;
        let hydrogen = hydrogen_now / (a * a * a);
        let t4 = t / 1e4;
        let join =
            1.14 * 4.309e-19 * math::powf(t4, -0.6166) / (1.0 + 0.6703 * math::powf(t4, 0.5300));
        let split = join
            * math::powf(ELECTRON_KG * kt / (2.0 * math::PI * HBAR * HBAR), 1.5)
            * math::exp(-SECOND_J / kt);
        let from_ground = split * math::exp(-(HYDROGEN_J - SECOND_J) / kt);
        let rate = hubble_per_yr(a) / YEAR;
        let escape = LYMAN_M * LYMAN_M * LYMAN_M * hydrogen * (1.0 - x) / (8.0 * math::PI * rate);
        let holds = (1.0 + escape * TWO_PHOTON_S) / (1.0 + escape * (TWO_PHOTON_S + split));
        holds * (from_ground * (1.0 - x) - join * hydrogen * x * x) / rate
    };
    let (from, h) = (math::ln(1.0 / 1650.0), 2.0e-5);
    // The balance of Saha is exact enough where the count starts.
    let a0 = math::exp(from);
    let kt = K_B * T_CMB0 / a0;
    let s = math::powf(ELECTRON_KG * kt / (2.0 * math::PI * HBAR * HBAR), 1.5)
        * math::exp(-HYDROGEN_J / kt)
        / (hydrogen_now / (a0 * a0 * a0));
    let mut x = 2.0 / (1.0 + math::sqrt(1.0 + 4.0 / s));
    let mut fog = Vec::new();
    let steps = (math::ln(1650.0 / 300.0) / h) as usize;
    for i in 0..steps {
        let a = math::exp(from + i as f64 * h);
        x = (x + h * joined(a, x)).clamp(0.0, 1.0);
        let thick = x * hydrogen_now / (a * a * a) * THOMSON_M2 * C / (hubble_per_yr(a) / YEAR);
        fog.push((a, thick * h));
    }
    let mut sum = 0.0;
    for (a, d) in fog.into_iter().rev() {
        sum += d;
        if sum >= 1.0 {
            return a;
        }
    }
    1.0 / 1090.0
}

/// The beginning of this universe, reckoned once.
pub fn beginning() -> &'static Beginning {
    static ONE: OnceLock<Beginning> = OnceLock::new();
    ONE.get_or_init(|| {
        let (nuclei_s, helium) = first_nuclei();
        let free = light_free(helium);
        Beginning {
            nucleons_per_photon: nucleons_now() / photons_now(),
            nuclei_s,
            helium,
            matter_rules_yr: time_of_ln_scale(math::ln(omega_r() / OMEGA_M)),
            light_free_yr: time_of_ln_scale(math::ln(free)),
            light_free_k: T_CMB0 / free,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_beginning_is_the_measured_one() {
        let b = beginning();
        assert!(
            (b.nucleons_per_photon / 6.1e-10 - 1.0).abs() < 0.03,
            "{b:?}"
        );
        assert!((b.helium - 0.246).abs() < 0.01, "{b:?}");
        assert!((b.matter_rules_yr / 5.1e4 - 1.0).abs() < 0.05, "{b:?}");
        assert!((b.light_free_k / 2970.0 - 1.0).abs() < 0.03, "{b:?}");
        assert!((b.light_free_yr / 3.7e5 - 1.0).abs() < 0.05, "{b:?}");
    }
}
