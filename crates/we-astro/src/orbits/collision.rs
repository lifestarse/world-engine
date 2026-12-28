//! Outcome of a collision from masses, speed and impact parameter (p2 3.16).
//!
//! Regimes after Leinhardt & Stewart (2012), the graze-and-run boundary after Genda, Kokubo &
//! Ida (2012), craters after Collins, Melosh & Marcus (2005), small-body strength after Benz &
//! Asphaug (1999). Order-of-magnitude estimates, not hydrodynamics.

use super::consts::{G_SI, MEARTH_KG, MJUP_KG, MMOON_KG, MT_TNT_J, REARTH_KM, RJUP_KM};
use crate::error::{AstroError, AstroResult};
use serde::{Deserialize, Serialize};
use we_core::math;

/// Leinhardt & Stewart (2012): small bodies c* = 5, mu = 0.37; planets c* = 1.9, mu = 0.36.
pub const C_STAR_SMALL: f64 = 5.0;
pub const C_STAR_PLANET: f64 = 1.9;
pub const MU_BAR_SMALL: f64 = 0.37;
pub const MU_BAR_PLANET: f64 = 0.36;
/// Above this mass a body without a given radius is taken to be gaseous.
pub const GIANT_MASS_KG: f64 = 10.0 * MEARTH_KG;
/// Default impact parameter b = sin 45 deg (the most likely impact angle), written 0.7071 in the spec.
pub const B_45: f64 = core::f64::consts::FRAC_1_SQRT_2;
/// Below this radius a body is held by strength, not gravity.
pub const STRENGTH_RADIUS_KM: f64 = 200.0;

/// The one giant-planet radius law (p2 7.6), km: R/R_J = (m/M_J)^0.25 clamped to [0.35, 1.05]
/// (the radius of a gas giant barely grows above ~1 M_J). \[NEW\] replaces the generator's
/// separate law (which had a jump at 0.3 M_J and gave Jupiter 0.84 R_J).
pub fn giant_radius_km(mass_kg: f64) -> f64 {
    let mj = mass_kg / MJUP_KG;
    RJUP_KM * math::powf(mj.max(0.0), 0.25).clamp(0.35, 1.05)
}

/// Rocky mass-radius law R = R_E (m/M_E)^0.27, km.
pub fn rocky_radius_km(mass_kg: f64) -> f64 {
    REARTH_KM * math::powf(mass_kg / MEARTH_KG, 0.27)
}

/// Default radius of a body of mass m, km: giant law above 10 M_E, rocky law above 1e23 kg,
/// else a sphere of the given density.
pub fn default_radius_km(mass_kg: f64, density: f64) -> f64 {
    if mass_kg > GIANT_MASS_KG {
        giant_radius_km(mass_kg)
    } else if mass_kg > 1e23 {
        rocky_radius_km(mass_kg)
    } else {
        math::cbrt(3.0 * mass_kg / (4.0 * math::PI * density)) / 1000.0
    }
}

/// Roche limit, km: 2.44 (fluid) or 1.26 (rigid) R (rho_p/rho_s)^(1/3).
pub fn roche_limit_km(primary_radius_km: f64, primary_density: f64, satellite_density: f64, fluid: bool) -> f64 {
    let factor = if fluid { 2.44 } else { 1.26 };
    factor * primary_radius_km * math::cbrt(primary_density / satellite_density)
}

/// c* and mu-bar for a total mass (log transition between small bodies and planets).
pub fn scaling_coefficients(m_total: f64) -> (f64, f64, f64) {
    let r_c1 = math::cbrt(3.0 * m_total / (4.0 * math::PI * 1000.0));
    let x = ((math::log10(r_c1.max(1.0)) - 6.0) / (math::log10(3e6) - 6.0)).clamp(0.0, 1.0);
    (C_STAR_SMALL + (C_STAR_PLANET - C_STAR_SMALL) * x, MU_BAR_SMALL + (MU_BAR_PLANET - MU_BAR_SMALL) * x, r_c1)
}

/// Specific energy Q*_RD (J/kg) at which half the mass stays bound.
pub fn critical_energy(m_total: f64, gamma: f64, b: f64, r1_m: f64, r2_m: f64) -> f64 {
    let (c_star, mu_bar, r_c1) = scaling_coefficients(m_total);
    let q_grav = c_star * 0.8 * math::PI * 1000.0 * G_SI * r_c1 * r_c1;
    // 9e7 erg/g at 1 cm.
    let q_strength = 9e3 * math::powf((r_c1 * 100.0).max(1.0), -0.36);
    let q0 = q_grav + q_strength;
    let q = q0 * math::powf(0.25 * (gamma + 1.0) * (gamma + 1.0) / gamma, 2.0 / (3.0 * mu_bar) - 1.0);
    // Oblique impact: only part of the projectile interacts.
    let overlap = (r1_m + r2_m) * (1.0 - b);
    let frac = if overlap < 2.0 * r2_m {
        ((3.0 * r2_m * overlap * overlap - overlap * overlap * overlap) / (4.0 * r2_m * r2_m * r2_m)).clamp(1e-3, 1.0)
    } else {
        1.0
    };
    // m2 from gamma directly: m_total - m1 cancels to 0 for gamma below 1e-16.
    let m1 = m_total / (1.0 + gamma);
    let m2 = m_total * gamma / (1.0 + gamma);
    let mu = m1 * m2 / m_total;
    let mu_a = frac * m2 * m1 / (frac * m2 + m1);
    q * math::powf(mu / mu_a, 2.0 - 1.5 * mu_bar)
}

/// Critical graze-and-run speed in units of v_esc (Genda et al. 2012).
pub fn hit_and_run_velocity(gamma: f64, b: f64) -> f64 {
    let big_gamma = (1.0 - gamma) / (1.0 + gamma);
    let theta = math::powf((1.0 - b).max(0.0), 2.5);
    2.43 * big_gamma * theta - 0.0408 * big_gamma + 1.86 * theta + 1.08
}

/// Reference: smallest complex crater on the Earth, m, at [`REFERENCE_GRAVITY_MS2`]; it scales with 1/g.
const REFERENCE_COMPLEX_CRATER_M: f64 = 3200.0;
/// Reference: gravity of the crater scaling of Collins et al. 2005, m/s^2.
const REFERENCE_GRAVITY_MS2: f64 = 9.81;

/// Final crater diameter, km, on a solid surface (Collins et al. 2005).
pub fn crater_diameter_km(impactor_diameter_km: f64, v_kms: f64, gravity: f64, rho_i: f64, rho_t: f64, b: f64) -> f64 {
    let sin_h = math::sqrt((1.0 - b * b).max(1e-4));
    let d_tc = 1.161
        * math::cbrt(rho_i / rho_t)
        * math::powf(impactor_diameter_km * 1000.0, 0.78)
        * math::powf(v_kms * 1000.0, 0.44)
        * math::powf(gravity, -0.22)
        * math::cbrt(sin_h);
    let d_c = REFERENCE_COMPLEX_CRATER_M * REFERENCE_GRAVITY_MS2 / gravity;
    let simple = 1.25 * d_tc;
    // Complex crater: Collins exponent normalised for continuity at D = D_c.
    let fin = if simple < d_c { simple } else { simple * math::powf(simple / d_c, 0.13) };
    fin / 1000.0
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Regime {
    Merger,
    MergerWithDisk,
    PartialAccretion,
    Erosion,
    Disruption,
    Supercatastrophic,
    HitAndRun,
}

impl Regime {
    pub fn name(self) -> &'static str {
        match self {
            Regime::Merger => "merger",
            Regime::MergerWithDisk => "merger_with_disk",
            Regime::PartialAccretion => "partial_accretion",
            Regime::Erosion => "erosion",
            Regime::Disruption => "disruption",
            Regime::Supercatastrophic => "supercatastrophic",
            Regime::HitAndRun => "hit_and_run",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Forms {
    Moon,
    Ring,
}

/// Input of [`collision_outcome`]. b = sin(angle from the normal); 0.7071 = 45 deg.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollisionInput {
    pub m_target_kg: f64,
    pub m_impactor_kg: f64,
    /// Contact speed, or the speed at infinity when `v_is_infinity`.
    pub v_kms: f64,
    pub b: f64,
    #[serde(default)]
    pub r_target_km: Option<f64>,
    #[serde(default)]
    pub r_impactor_km: Option<f64>,
    #[serde(default)]
    pub v_is_infinity: bool,
}

impl CollisionInput {
    pub fn new(m_target_kg: f64, m_impactor_kg: f64, v_kms: f64, b: f64) -> CollisionInput {
        CollisionInput { m_target_kg, m_impactor_kg, v_kms, b, r_target_km: None, r_impactor_km: None, v_is_infinity: false }
    }
    pub fn radii(mut self, r_target_km: Option<f64>, r_impactor_km: Option<f64>) -> CollisionInput {
        self.r_target_km = r_target_km;
        self.r_impactor_km = r_impactor_km;
        self
    }
    pub fn at_infinity(mut self) -> CollisionInput {
        self.v_is_infinity = true;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollisionOutcome {
    pub regime: Regime,
    pub swapped: bool,
    /// \[NEW\] input masses (named target / impactor), so a system can chain the change.
    pub target_mass_before_kg: f64,
    pub impactor_mass_before_kg: f64,
    pub target_mass_after_kg: f64,
    pub impactor_mass_after_kg: f64,
    /// \[NEW\] (p2 7.5) whether the named target is the larger, surviving body.
    pub survivor_is_target: bool,
    pub contact_speed_kms: f64,
    pub speed_raised_to_escape: bool,
    pub energy_j: f64,
    pub energy_mt: f64,
    pub q_r_j_kg: f64,
    pub q_star_j_kg: f64,
    pub q_ratio: f64,
    pub v_esc_kms: f64,
    pub v_over_vesc: f64,
    pub v_hit_and_run_over_vesc: f64,
    pub largest_mass_kg: f64,
    pub second_mass_kg: f64,
    pub debris_mass_kg: f64,
    pub disk_mass_kg: f64,
    pub disk_lunar_masses: f64,
    pub new_moon_mass_kg: f64,
    /// 3.8 radii of the surviving (larger) body.
    pub new_moon_a_km: Option<f64>,
    pub ring_mass_kg: f64,
    pub crater_km: Option<f64>,
    pub surface_shattered: bool,
    pub forms: Option<Forms>,
}

/// Outcome of an impact (p2 3.16). Speeds below the mutual escape speed are raised to it.
pub fn collision_outcome(input: &CollisionInput) -> AstroResult<CollisionOutcome> {
    let vals = [Some(input.m_target_kg), Some(input.m_impactor_kg), Some(input.v_kms), Some(input.b), input.r_target_km, input.r_impactor_km];
    if vals.iter().flatten().any(|v| !v.is_finite()) {
        return Err(AstroError::BadParam("impact parameters must be finite"));
    }
    if input.m_target_kg <= 0.0 || input.m_impactor_kg <= 0.0 || input.v_kms < 0.0 || !(0.0..1.0).contains(&input.b) {
        return Err(AstroError::BadParam("bad impact parameters"));
    }
    if input.r_target_km.is_some_and(|r| r <= 0.0) || input.r_impactor_km.is_some_and(|r| r <= 0.0) {
        return Err(AstroError::BadParam("radii must be positive"));
    }
    let b = input.b;
    let swapped = input.m_impactor_kg > input.m_target_kg;
    let (m1, m2, r1o, r2o) = if swapped {
        (input.m_impactor_kg, input.m_target_kg, input.r_impactor_km, input.r_target_km)
    } else {
        (input.m_target_kg, input.m_impactor_kg, input.r_target_km, input.r_impactor_km)
    };
    let r1 = r1o.unwrap_or_else(|| default_radius_km(m1, 3000.0)) * 1000.0;
    let r2 = r2o.unwrap_or_else(|| default_radius_km(m2, 3000.0)) * 1000.0;
    let total = m1 + m2;
    let gamma = m2 / m1;
    let v_esc = math::sqrt(2.0 * G_SI * total / (r1 + r2));
    let mut v = input.v_kms * 1000.0;
    if input.v_is_infinity {
        v = math::hypot(v, v_esc);
    }
    let raised = v < v_esc;
    v = v.max(v_esc);
    let mu = m1 * m2 / total;
    let energy = 0.5 * mu * v * v;
    let q_r = energy / total;
    let q_star = critical_energy(total, gamma, b, r1, r2);
    let ratio = q_r / q_star;
    let mut largest = if ratio < 1.8 { total * (1.0 - 0.5 * ratio).max(0.1) } else { total * 0.1 * math::powf(ratio / 1.8, -1.5) };
    largest = largest.min(total);
    let v_cr = hit_and_run_velocity(gamma, b);
    let b_crit = r1 / (r1 + r2);
    let grazing = b > b_crit && v > v_cr * v_esc;
    if !grazing && v <= 1.05 * v_esc {
        largest = total; // nearly at escape speed: perfect merger
    }
    let mut second = 0.0;
    let mut regime = if grazing && ratio < 1.0 {
        largest = (m1 * (1.0 - 0.1 * ratio)).max(largest.min(m1));
        second = m2 * (1.0 - 0.6 * ratio).max(0.1);
        Regime::HitAndRun
    } else if largest < 0.1 * total {
        Regime::Supercatastrophic
    } else if largest < 0.5 * total {
        Regime::Disruption
    } else if largest < m1 {
        Regime::Erosion
    } else if largest < 0.99 * total {
        Regime::PartialAccretion
    } else {
        Regime::Merger
    };
    let debris = (total - largest - second).max(0.0);
    let mut disk = 0.0;
    if matches!(regime, Regime::Merger | Regime::PartialAccretion | Regime::Erosion) && gamma >= 1e-8 && v <= 1.6 * v_esc && m1 > 1e22 {
        let shape = math::exp(-((b - 0.72) / 0.2) * ((b - 0.72) / 0.2));
        // A small projectile puts a smaller fraction of its mass in orbit.
        disk = 0.2 * m2 * shape * math::sqrt(gamma / 1e-3).min(1.0);
        disk = disk.min(0.05 * total).min(largest);
        if disk / m1 < 1e-12 {
            disk = 0.0;
        }
    }
    let (mut new_moon, mut ring) = (0.0, 0.0);
    if disk > 0.0 {
        if disk / m1 >= 3e-6 {
            new_moon = 0.45 * disk; // the rest falls back
        } else {
            ring = disk;
        }
        largest -= new_moon + ring;
    }
    if disk > 0.0 && regime == Regime::Merger {
        regime = Regime::MergerWithDisk;
    }
    let gravity = G_SI * m1 / (r1 * r1);
    let solid = m1 / (4.0 / 3.0 * math::PI * r1 * r1 * r1) >= 2000.0;
    let mut crater = None;
    if gamma < 1e-3 && solid {
        let rho_i = m2 / (4.0 / 3.0 * math::PI * r2 * r2 * r2);
        crater = Some(crater_diameter_km(2.0 * r2 / 1000.0, v / 1000.0, gravity, rho_i.min(8000.0), 2700.0, b));
    }
    // A crater larger than half the body is a shattered surface, not a crater.
    let shattered = crater.is_some_and(|c| c > 0.5 * (2.0 * r1 / 1000.0));
    if shattered {
        crater = None;
    }
    let (target_after, impactor_after) = if regime == Regime::HitAndRun {
        if swapped {
            (second, largest)
        } else {
            (largest, second)
        }
    } else {
        // Merged: the body keeps the target's name (`survivor_is_target` says whose core it is).
        (largest, 0.0)
    };
    Ok(CollisionOutcome {
        regime,
        swapped,
        target_mass_before_kg: input.m_target_kg,
        impactor_mass_before_kg: input.m_impactor_kg,
        target_mass_after_kg: target_after,
        impactor_mass_after_kg: impactor_after,
        survivor_is_target: !swapped,
        contact_speed_kms: v / 1000.0,
        speed_raised_to_escape: raised,
        energy_j: energy,
        energy_mt: energy / MT_TNT_J,
        q_r_j_kg: q_r,
        q_star_j_kg: q_star,
        q_ratio: ratio,
        v_esc_kms: v_esc / 1000.0,
        v_over_vesc: v / v_esc,
        v_hit_and_run_over_vesc: v_cr,
        largest_mass_kg: largest,
        second_mass_kg: second,
        debris_mass_kg: debris,
        disk_mass_kg: disk,
        disk_lunar_masses: disk / MMOON_KG,
        new_moon_mass_kg: new_moon,
        new_moon_a_km: if new_moon > 0.0 { Some(3.8 * r1 / 1000.0) } else { None },
        ring_mass_kg: ring,
        crater_km: crater,
        surface_shattered: shattered,
        forms: if new_moon > 0.0 {
            Some(Forms::Moon)
        } else if ring > 0.0 {
            Some(Forms::Ring)
        } else {
            None
        },
    })
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoonFate {
    Intact,
    Ring,
    StrengthBound,
    Marginal,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoonFateResult {
    pub roche_km: f64,
    pub roche_rigid_km: f64,
    pub fate: MoonFate,
}

/// Fate of a satellite near the Roche limit.
pub fn moon_fate(planet_radius_km: f64, planet_density: f64, moon_density: f64, distance_km: f64, moon_radius_km: Option<f64>) -> MoonFateResult {
    let fluid = roche_limit_km(planet_radius_km, planet_density, moon_density, true);
    let rigid = roche_limit_km(planet_radius_km, planet_density, moon_density, false);
    let fate = if distance_km >= fluid {
        MoonFate::Intact
    } else if distance_km < rigid {
        MoonFate::Ring
    } else {
        match moon_radius_km {
            None => MoonFate::Marginal,
            Some(r) if r < STRENGTH_RADIUS_KM => MoonFate::StrengthBound,
            Some(_) => MoonFate::Ring,
        }
    };
    MoonFateResult { roche_km: fluid, roche_rigid_km: rigid, fate }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    #[test]
    fn theia_makes_a_moon() {
        let o = collision_outcome(&CollisionInput::new(0.89 * MEARTH_KG, 0.11 * MEARTH_KG, 10.0, 0.72)).unwrap();
        assert_eq!(o.regime, Regime::MergerWithDisk);
        assert_eq!(o.forms, Some(Forms::Moon));
        assert!((o.v_over_vesc - 1.1022).abs() < 2e-3, "{}", o.v_over_vesc);
        assert!((o.disk_lunar_masses - 1.79).abs() < 0.03, "{}", o.disk_lunar_masses);
        assert!((o.new_moon_mass_kg / MMOON_KG - 0.805).abs() < 0.015);
        assert!((o.new_moon_a_km.unwrap() - 23460.0).abs() < 100.0);
    }

    #[test]
    fn mass_conservation() {
        let s = Stream::root(WorldSeed(5)).sub("coll");
        for i in 0..2000u64 {
            let mt = math::powf(10.0, 15.0 + 12.0 * s.unit_at(4 * i));
            let mi = mt * math::powf(10.0, -8.0 + 8.5 * s.unit_at(4 * i + 1));
            let v = 60.0 * s.unit_at(4 * i + 2);
            let b = 0.99 * s.unit_at(4 * i + 3);
            let o = collision_outcome(&CollisionInput::new(mt, mi, v, b)).unwrap();
            let sum = o.largest_mass_kg + o.second_mass_kg + o.debris_mass_kg + o.new_moon_mass_kg + o.ring_mass_kg;
            assert!((sum - (mt + mi)).abs() <= 1e-9 * (mt + mi), "{i}");
        }
    }

    #[test]
    fn chicxulub_and_meteor_crater() {
        let d = 12.0;
        let m = math::PI / 6.0 * 2700.0 * math::powi(d * 1000.0, 3);
        let o = collision_outcome(&CollisionInput::new(MEARTH_KG, m, 20.0, B_45).radii(Some(REARTH_KM), Some(d / 2.0))).unwrap();
        assert_eq!(o.regime, Regime::Merger);
        let c = o.crater_km.unwrap();
        assert!((c - 170.0).abs() < 60.0, "{c}");
        assert!((math::log10(o.energy_mt) - 8.0).abs() < 0.5);
        let d = 0.05;
        let m = math::PI / 6.0 * 7800.0 * math::powi(d * 1000.0, 3);
        let o = collision_outcome(&CollisionInput::new(MEARTH_KG, m, 12.8, B_45).radii(Some(REARTH_KM), Some(d / 2.0))).unwrap();
        let g = G_SI * MEARTH_KG / math::powi(REARTH_KM * 1000.0, 2);
        let c = crater_diameter_km(0.05, o.contact_speed_kms, g, 7800.0, 2500.0, B_45);
        assert!((c - 1.2).abs() < 0.45, "{c}");
        let mut last = 0.0;
        for k in 1..50 {
            let c = crater_diameter_km(0.01 * k as f64, 20.0, 9.81, 2700.0, 2700.0, B_45);
            assert!(c > last);
            last = c;
        }
    }

    #[test]
    fn regime_ladder_and_special_cases() {
        use Regime::*;
        let rank = |r: Regime| match r {
            Merger | MergerWithDisk => 0,
            PartialAccretion | HitAndRun => 1,
            Erosion => 2,
            Disruption => 3,
            Supercatastrophic => 4,
        };
        let speeds = [0.05, 0.2, 1.0, 3.0, 8.0, 20.0, 60.0];
        let regimes: Vec<Regime> = speeds.iter().map(|&v| collision_outcome(&CollisionInput::new(1e20, 2e19, v, 0.2)).unwrap().regime).collect();
        assert!(regimes.windows(2).all(|w| rank(w[1]) >= rank(w[0])), "{regimes:?}");
        assert!(matches!(regimes[0], Merger | MergerWithDisk));
        assert_eq!(regimes[6], Supercatastrophic);
        // Tiny projectiles keep a finite critical energy.
        let o = collision_outcome(&CollisionInput::new(MEARTH_KG, 1e8, 20.0, 0.5)).unwrap();
        assert!(o.q_star_j_kg.is_finite() && o.q_ratio.is_finite());
        let o = collision_outcome(&CollisionInput::new(MEARTH_KG, 0.2 * MEARTH_KG, 15.0, 0.85)).unwrap();
        assert_eq!(o.regime, HitAndRun);
        assert!(o.second_mass_kg > 0.0);
        let sat = 5.6834e26;
        let o = collision_outcome(&CollisionInput::new(sat, 3e-6 * sat, 25.0, 0.72).radii(Some(58232.0), Some(900.0))).unwrap();
        assert_eq!(o.forms, Some(Forms::Ring));
        assert!(o.crater_km.is_none(), "no crater on a gas giant");
        let o = collision_outcome(&CollisionInput::new(MEARTH_KG, 1e15, 0.0, 0.5)).unwrap();
        assert!(o.speed_raised_to_escape && (o.v_over_vesc - 1.0).abs() < 1e-12);
        let o = collision_outcome(&CollisionInput::new(MEARTH_KG, 1e15, 5.0, 0.5).at_infinity()).unwrap();
        assert!((o.contact_speed_kms - math::hypot(5.0, o.v_esc_kms)).abs() < 1e-9);
        // Mars hit by Earth.
        let mars = 6.4171e23;
        let o = collision_outcome(&CollisionInput::new(mars, MEARTH_KG, 25.0, 0.85).radii(Some(3389.5), Some(REARTH_KM))).unwrap();
        assert_eq!(o.regime, HitAndRun);
        assert!(o.swapped);
        assert!((o.target_mass_after_kg / 6.3658e23 - 1.0).abs() < 2e-3, "{}", o.target_mass_after_kg);
        // Tiny body shatters.
        let m = math::PI / 6.0 * 2700.0 * math::powi(500.0, 3);
        let o = collision_outcome(&CollisionInput::new(math::PI / 6.0 * 2700.0 * math::powi(10000.0, 3), m, 5.0, 0.7).radii(Some(5.0), Some(0.25))).unwrap();
        assert!(o.surface_shattered && o.crater_km.is_none());
        assert!(collision_outcome(&CollisionInput::new(MJUP_KG, 1e13, 60.0, B_45)).unwrap().crater_km.is_none());
        assert!(collision_outcome(&CollisionInput::new(f64::NAN, 1.0, 1.0, 0.1)).is_err());
        assert!(collision_outcome(&CollisionInput::new(1.0, 1.0, 1.0, 1.0)).is_err());
    }

    #[test]
    fn roche_and_moon_fate() {
        let fluid = roche_limit_km(REARTH_KM, 5514.0, 3344.0, true);
        let rigid = roche_limit_km(REARTH_KM, 5514.0, 3344.0, false);
        assert!((fluid / 18400.0 - 1.0).abs() < 0.02, "{fluid}");
        assert!((rigid / 9500.0 - 1.0).abs() < 0.02, "{rigid}");
        assert_eq!(moon_fate(58232.0, 687.0, 900.0, 60000.0, None).fate, MoonFate::Ring);
        assert_eq!(moon_fate(58232.0, 687.0, 900.0, 100000.0, None).fate, MoonFate::Marginal);
        assert_eq!(moon_fate(58232.0, 687.0, 900.0, 100000.0, Some(500.0)).fate, MoonFate::Ring);
        assert_eq!(moon_fate(REARTH_KM, 5514.0, 3344.0, 384399.0, None).fate, MoonFate::Intact);
        assert_eq!(moon_fate(3389.5, 3933.0, 1876.0, 9376.0, None).fate, MoonFate::Marginal);
        assert_eq!(moon_fate(3389.5, 3933.0, 1876.0, 9376.0, Some(11.27)).fate, MoonFate::StrengthBound);
    }

    #[test]
    fn scaling_order() {
        assert!((scaling_coefficients(1e25).0 - 1.9).abs() < 0.005);
        assert!(scaling_coefficients(1e21).0 > 4.5);
        assert!((giant_radius_km(MJUP_KG) / RJUP_KM - 1.0).abs() < 1e-12);
        let below = giant_radius_km(0.2999 * MJUP_KG);
        let above = giant_radius_km(0.3001 * MJUP_KG);
        assert!((below - above).abs() < 10.0, "continuous giant law");
    }
}
