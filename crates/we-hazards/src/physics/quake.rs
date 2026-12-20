//! Earthquakes (p5 3.2, s10 3.6).

use we_core::math::{clamp, exp, log10, powf, sqrt, PI};

/// Shear modulus used for mean slip, Pa.
pub const SHEAR_MODULUS_PA: f64 = 4.0e10;
/// Earth sum of boundary length x rate x kind weight, km mm/yr (p5 2.2).
pub const EARTH_BOUNDARY_WEIGHT: f64 = 5.0e6;
/// MMI below which shaking is not felt indoors (MMI IV), s10 3.6.
pub const FELT_MMI: f64 = 4.0;
/// Reasenberg & Jones 1989 (Science 243:1173) generic California parameters.
pub const RJ_A: f64 = -1.67;
pub const RJ_B: f64 = 0.91;
pub const RJ_C: f64 = 0.05;
pub const RJ_P: f64 = 1.08;
/// Bath's law: largest aftershock is ~1.2 below the main shock (Bath 1965).
pub const BATH_DM: f64 = 1.2;
/// Share of occupants of collapsed masonry who die (Coburn & Spence 2002 table 9.3, lower bound).
pub const COLLAPSE_LETHALITY: f64 = 0.1;
/// Injured per death (Coburn & Spence 2002).
pub const INJURED_PER_DEATH: f64 = 3.0;

/// Plate-boundary kinds that host earthquakes (p5 2.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryKind {
    Subduction,
    Collision,
    Transform,
    Ridge,
}

impl BoundaryKind {
    pub const ALL: [BoundaryKind; 4] = [BoundaryKind::Subduction, BoundaryKind::Collision, BoundaryKind::Transform, BoundaryKind::Ridge];
    /// KIND_WEIGHT: seismic coupling relative to subduction.
    pub fn weight(self) -> f64 {
        match self {
            BoundaryKind::Subduction => 1.0,
            BoundaryKind::Collision => 0.25,
            BoundaryKind::Transform => 0.2,
            BoundaryKind::Ridge => 0.03,
        }
    }
    /// KIND_MAX_MW: largest magnitude the boundary kind can host.
    pub fn max_mw(self) -> f64 {
        match self {
            BoundaryKind::Subduction => 9.6,
            BoundaryKind::Collision => 8.6,
            BoundaryKind::Transform => 8.0,
            BoundaryKind::Ridge => 7.0,
        }
    }
}

/// Seismic moment, N m: 10^(1.5 Mw + 9.1) (Hanks & Kanamori 1979).
pub fn moment_from_mw(mw: f64) -> f64 {
    powf(10.0, 1.5 * mw + 9.1)
}
/// Radiated energy, J: 10^(1.5 Mw + 4.8) (Gutenberg-Richter energy relation).
pub fn energy_from_mw(mw: f64) -> f64 {
    powf(10.0, 1.5 * mw + 4.8)
}
/// Rupture length, km: 10^(-2.477 + 0.585 Mw) (Strasser et al. 2010, subduction interface).
pub fn rupture_length_km(mw: f64) -> f64 {
    powf(10.0, -2.477 + 0.585 * mw)
}
/// Rupture width, km: 10^(-0.882 + 0.351 Mw) (Strasser et al. 2010).
pub fn rupture_width_km(mw: f64) -> f64 {
    powf(10.0, -0.882 + 0.351 * mw)
}
/// Mean slip, m: M0 / (mu L W 1e6).
pub fn mean_slip_m(mw: f64) -> f64 {
    moment_from_mw(mw) / (SHEAR_MODULUS_PA * rupture_length_km(mw) * rupture_width_km(mw) * 1e6)
}
/// Earth rate of quakes at or above Mw per year: 10^(8.2 - Mw) exp(-10^(1.5 (Mw - 9))) (tapered G-R).
pub fn quake_rate_above(mw: f64) -> f64 {
    powf(10.0, 8.2 - mw) * exp(-powf(10.0, 1.5 * (mw - 9.0)))
}
/// Crude attenuation: clamp(1.5 Mw - 3.5 log10(max(r, 5)) + 3, 1, 12).
pub fn mmi_at(mw: f64, r_km: f64) -> f64 {
    clamp(1.5 * mw - 3.5 * log10(r_km.max(5.0)) + 3.0, 1.0, 12.0)
}
/// Inverse of `mmi_at`: 10^((1.5 Mw + 3 - I)/3.5) km.
pub fn radius_for_mmi(mw: f64, mmi: f64) -> f64 {
    powf(10.0, (1.5 * mw + 3.0 - mmi) / 3.5)
}
/// Equivalent radius of the rupture area: sqrt(L W / pi).
pub fn rupture_equivalent_radius_km(mw: f64) -> f64 {
    sqrt(rupture_length_km(mw) * rupture_width_km(mw) / PI)
}
/// Death share at an intensity: 0 below MMI 6, else min(1, 10^(0.75 (I - 12))).
pub fn mmi_death_share(mmi: f64) -> f64 {
    if mmi < 6.0 {
        0.0
    } else {
        powf(10.0, 0.75 * (mmi - 12.0)).min(1.0)
    }
}
/// Share of buildings collapsing at an intensity: min(1, death share / COLLAPSE_LETHALITY) (s10 3.6).
pub fn collapse_share(mmi: f64) -> f64 {
    (mmi_death_share(mmi) / COLLAPSE_LETHALITY).min(1.0)
}
/// Damage level 0..4 of an intensity: clamp(round(mmi - 5), 0, 4).
pub fn quake_level(mmi: f64) -> u8 {
    clamp(we_core::math::round_half_even(mmi - 5.0), 0.0, 4.0) as u8
}

/// Omori integral F(t) = (t + c)^(1 - p) / (1 - p).
fn omori_f(t: f64) -> f64 {
    powf(t + RJ_C, 1.0 - RJ_P) / (1.0 - RJ_P)
}

/// Expected aftershocks with magnitude >= `m_min` in [t0, t1] Earth days after a main shock `m_main`
/// (Reasenberg & Jones 1989): max(0, 10^(a + b (Mm - Mmin)) (F(t1) - F(t0))).
pub fn aftershock_n(m_main: f64, m_min: f64, t0_days: f64, t1_days: f64) -> f64 {
    let k = powf(10.0, RJ_A + RJ_B * (m_main - m_min));
    (k * (omori_f(t1_days) - omori_f(t0_days))).max(0.0)
}

/// Gutenberg-Richter magnitude of one aftershock from a uniform: floor - log10(u) / b, capped at
/// Mm - BATH_DM.
pub fn aftershock_magnitude(m_main: f64, floor: f64, u: f64) -> f64 {
    (floor - log10(u.max(1e-9)) / RJ_B).min(m_main - BATH_DM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_ranges() {
        let m = moment_from_mw(9.1);
        assert!((4e22..=6e22).contains(&m), "{m}");
        assert!((1.5e18..=2.5e18).contains(&energy_from_mw(9.0)));
        assert!((400.0..=900.0).contains(&rupture_length_km(9.0)));
        assert!((5.0..=20.0).contains(&mean_slip_m(9.0)));
        assert!((10.0..=20.0).contains(&quake_rate_above(7.0)));
        assert!((0.8..=2.0).contains(&quake_rate_above(8.0)));
        let r9 = 1.0 / quake_rate_above(9.0);
        assert!((10.0..=40.0).contains(&r9));
    }

    #[test]
    fn mmi_inverse() {
        let r = radius_for_mmi(7.0, 6.0);
        assert!((mmi_at(7.0, r) - 6.0).abs() < 1e-9);
        assert_eq!(mmi_death_share(5.9), 0.0);
        assert!(mmi_death_share(12.0) == 1.0);
    }

    #[test]
    fn aftershocks_decay() {
        assert!(aftershock_n(7.0, 5.0, 0.0, 1.0) > aftershock_n(7.0, 5.0, 10.0, 11.0));
        assert!(aftershock_magnitude(7.0, 5.0, 1e-12) <= 7.0 - BATH_DM);
    }
}
