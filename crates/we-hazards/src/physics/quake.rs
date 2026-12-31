//! Earthquakes (p5 3.2, s10 3.6).

use we_core::math::{clamp, log10, powf, sqrt, PI};

/// Shear modulus used for mean slip, Pa.
pub const SHEAR_MODULUS_PA: f64 = 4.0e10;
/// \[A\] Rock above this heat over the ground, K, creeps and no longer breaks (quartz, about 350 C).
pub const CREEPS_K: f64 = 335.0;
/// Heat that rock carries, W/(m K).
pub const ROCK_CARRIES: f64 = 3.0;
/// Strain a break lets go, Pa (stress drops lie between 1e6 and 1e7).
pub const STRESS_DROP_PA: f64 = 5.0e6;
/// \[A\] A fault bends or steps after this many km times the root of its width in km: no break runs on past it.
pub const UNBROKEN: f64 = 90.0;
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
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryKind {
    Subduction,
    Collision,
    Transform,
    Ridge,
}

impl BoundaryKind {
    pub const ALL: [BoundaryKind; 4] = [
        BoundaryKind::Subduction,
        BoundaryKind::Collision,
        BoundaryKind::Transform,
        BoundaryKind::Ridge,
    ];
    /// \[A\] How a kind of border holds: the depth it breaks to against that of still rock (a slab goes down cold, a ridge
    /// is hot), the sine of its dip, and the share of the plate motion its faults hold until they break.
    fn hold(self) -> (f64, f64, f64) {
        match self {
            BoundaryKind::Subduction => (3.5, 0.26, 0.5),
            BoundaryKind::Collision => (1.5, 0.5, 0.5),
            BoundaryKind::Transform => (1.1, 1.0, 0.5),
            BoundaryKind::Ridge => (0.4, 0.7, 0.1),
        }
    }
    /// Width of the locked face, km, under a ground that lets out `heat_flow` W/m2.
    pub fn width_km(self, heat_flow: f64) -> f64 {
        let (deep, dip, _) = self.hold();
        brittle_km(heat_flow) * deep / dip
    }
    /// The longest stretch of a border that breaks at once, km.
    pub fn unbroken_km(self, heat_flow: f64) -> f64 {
        UNBROKEN * sqrt(self.width_km(heat_flow))
    }
    /// Seismic moment that `length_km` of a border moving at `rate_mm_yr` stores a year, N m: the motion its faults hold.
    pub fn stores(self, length_km: f64, rate_mm_yr: f64, heat_flow: f64) -> f64 {
        SHEAR_MODULUS_PA
            * length_km
            * self.width_km(heat_flow)
            * 1e6
            * rate_mm_yr
            * 1e-3
            * self.hold().2
    }
    /// The most moment `length_km` of a border can let go at once, N m: a crack lets go of the stress it holds, over its
    /// length and the square of its width.
    pub fn most_moment(self, length_km: f64, heat_flow: f64) -> f64 {
        let l = length_km.min(self.unbroken_km(heat_flow)).max(0.0);
        let w = self.width_km(heat_flow);
        1.2 * STRESS_DROP_PA * (l * w * l.min(w)) * 1e9
    }
    /// The largest magnitude this kind of border can host.
    pub fn max_mw(self, heat_flow: f64) -> f64 {
        mw_from_moment(self.most_moment(self.unbroken_km(heat_flow), heat_flow))
    }
}

/// Depth down to which still rock breaks and does not creep, km.
pub fn brittle_km(heat_flow_w_m2: f64) -> f64 {
    ROCK_CARRIES * CREEPS_K / heat_flow_w_m2.max(1e-3) / 1000.0
}

/// Seismic moment, N m: 10^(1.5 Mw + 9.1) (Hanks & Kanamori 1979).
pub fn moment_from_mw(mw: f64) -> f64 {
    powf(10.0, 1.5 * mw + 9.1)
}
/// Magnitude of a moment, the inverse of [`moment_from_mw`].
pub fn mw_from_moment(m0: f64) -> f64 {
    (log10(m0) - 9.1) / 1.5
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
        assert!((mw_from_moment(m) - 9.1).abs() < 1e-12);
    }

    #[test]
    fn a_border_breaks_as_wide_as_its_rock_is_cold() {
        let earth = 0.087;
        assert!((11.0..=12.0).contains(&brittle_km(earth)));
        let top = |k: BoundaryKind| k.max_mw(earth);
        assert!(
            (9.2..=9.6).contains(&top(BoundaryKind::Subduction)),
            "{}",
            top(BoundaryKind::Subduction)
        );
        assert!(
            (8.0..=8.6).contains(&top(BoundaryKind::Collision)),
            "{}",
            top(BoundaryKind::Collision)
        );
        assert!(
            (7.4..=8.0).contains(&top(BoundaryKind::Transform)),
            "{}",
            top(BoundaryKind::Transform)
        );
        assert!(
            (6.6..=7.3).contains(&top(BoundaryKind::Ridge)),
            "{}",
            top(BoundaryKind::Ridge)
        );
        // Warmer ground breaks less deep: less stored, smaller shocks.
        assert!(
            BoundaryKind::Subduction.stores(1.0, 50.0, 0.2)
                < BoundaryKind::Subduction.stores(1.0, 50.0, earth)
        );
        assert!(BoundaryKind::Subduction.max_mw(0.2) < top(BoundaryKind::Subduction));
    }

    #[test]
    fn the_borders_of_the_earth_shake_as_often_as_they_do() {
        // 40 000 km of trenches at 60 mm a year.
        let (kind, q) = (BoundaryKind::Subduction, 0.087);
        let all = crate::physics::Bursts {
            fills: kind.stores(40_000.0, 60.0, q),
            most: kind.most_moment(1e9, q),
        };
        let above = |mw: f64| all.rate_above(moment_from_mw(mw));
        assert!((0.3..=1.5).contains(&above(8.0)), "{}", above(8.0));
        assert!((5.0..=20.0).contains(&above(7.0)), "{}", above(7.0));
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
