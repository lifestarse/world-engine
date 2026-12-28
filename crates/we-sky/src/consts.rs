//! Physical and model constants (p3 2.1, p4 3.1, p6 3.17). Citations stay with the numbers.

/// Gravitational constant, m^3 kg^-1 s^-2 (CODATA 2018; p3 2.1).
pub const G: f64 = we_core::units::G;
/// Astronomical unit, m (IAU 2012).
pub const AU: f64 = we_core::units::AU_M;
/// Solar mass, kg.
pub const M_SUN: f64 = we_core::units::M_SUN_KG;
/// Nominal solar luminosity, W (IAU 2015 B3).
pub const L_SUN: f64 = we_core::units::L_SUN_W;
/// Nominal solar radius, m (IAU 2015 B3).
pub const R_SUN: f64 = we_core::units::R_SUN_M;
/// Earth mass, kg.
pub const M_EARTH: f64 = we_core::units::M_EARTH_KG;
/// Mean Earth radius, m.
pub const R_EARTH: f64 = we_core::units::R_EARTH_M;
/// Julian year, s (critic correction C4).
pub const JULIAN_YEAR_S: f64 = we_core::time::JULIAN_YEAR_S;
/// 1 Gyr in seconds (Julian years).
pub const GYR_S: f64 = JULIAN_YEAR_S * 1e9;
/// Earth reference: present k2/Q including the ocean (p3 2.1). The planet model has no tidal quality of
/// its own, so a spec without `k2_over_q` takes this one.
pub const DEFAULT_K2_OVER_Q: f64 = 0.024;
/// Geological-mean k2/Q = present / 3 (p3 2.1).
pub const LONG_TERM_FACTOR: f64 = 1.0 / 3.0;
/// Earth reference: 1 + k2 - h2, ocean tide relative to the solid ground (p3 2.1); used by a spec
/// without `love_gamma`.
pub const LOVE_GAMMA: f64 = 0.69;
/// Earth reference: moment of inertia factor I = moi M R^2 (p3 2.1; Earth 0.3307); used by a spec
/// without `moi_factor`.
pub const MOI_FACTOR: f64 = 0.33;
/// Reject orbits whose periapsis is closer than this many stellar radii.
pub const MIN_PERIAPSIS_STAR_RADII: f64 = 1.1;
/// Flag orbits whose periapsis is closer than this many stellar radii.
pub const CLOSE_PERIAPSIS_STAR_RADII: f64 = 2.0;
/// omega^2 R^3 / (G M) at or above this flags near-breakup rotation.
pub const NEAR_BREAKUP: f64 = 0.5;
/// Heavier moons are binary planets and are dropped (p3 2.1).
pub const MAX_MOON_RATIO: f64 = 0.15;
/// Moons at or below this mass ratio may be young and short-lived (Phobos).
pub const SMALL_MOON_RATIO: f64 = 1e-5;
/// Moons at or below this mass ratio do not tighten the mutual Hill gap.
pub const NEGLIGIBLE_MOON_RATIO: f64 = 1e-7;
/// Relative distance to the synchronous radius counted as synchronous.
pub const SYNC_TOLERANCE: f64 = 0.02;
/// Moons smaller than this use the rigid Roche coefficient.
pub const RIGID_MOON_RADIUS_M: f64 = 2.0e5;
/// Fluid Love number: J2 = k2_fluid q_rot / 3.
pub const FLUID_K2: f64 = 0.94;
/// Mutual Hill spacing for two planets/moons: 2 sqrt 3 (Gladman 1993).
pub const PAIR_GAP_HILL: f64 = 2.0 * 1.732_050_807_568_877_2;
/// Mutual Hill spacing for systems of three or more (Chambers et al. 1996).
pub const MULTI_GAP_HILL: f64 = 8.0;
/// Hard bound on the steps of one sun, tide, spring/neap, eclipse or calendar scan; replaces the
/// 200 000-step cap of the source (p3 7.9 fixed), a runaway request is still refused. [NEW]
pub const MAX_TOTAL_SCAN_STEPS: u64 = 50_000_000;
/// Earth reference: atmospheric refraction at the horizon, degrees (p3 2.1), under 1.01325 bar at
/// 283 K. A planet with known air passes its own `refraction_deg`: this times (p / 1.01325)(283 / T).
pub const DEFAULT_REFRACTION_DEG: f64 = 0.567;
/// Quality factor of the ocean basin resonator (p3 2.1).
pub const BASIN_Q: f64 = 4.0;
/// Quadratic bottom drag coefficient (p3 2.1).
pub const DRAG_CD: f64 = 0.0025;
/// RK4 steps of the bay channel (p3 3.9).
pub const BAY_STEPS: usize = 48;
/// Coastal tide amplitude cap as a share of depth.
pub const COAST_DEPTH_CAP: f64 = 0.5;
/// Open-ocean tide amplitude cap as a share of depth.
pub const OPEN_DEPTH_CAP: f64 = 0.1;
/// Soft limiter knee (share of the cap).
pub const KNEE: f64 = 0.7;
/// Permanent tide level offset limited to this share of the cap.
pub const MEAN_CAP_SHARE: f64 = 0.5;
/// Version of the built system format (p3: Python VERSION = 2; this port starts its own line at 3).
pub const SYSTEM_VERSION: u32 = 3;
/// Default moon density when none is given, kg/m^3 (p3 2.2; Moon 3344 kg/m^3, NASA Moon Fact Sheet).
pub const DEFAULT_MOON_DENSITY: f64 = 3300.0;
/// Mean density of Earth's Moon, kg/m^3 (NASA GSFC Moon Fact Sheet; Wieczorek et al. 2013).
pub const MOON_DENSITY_KG_M3: f64 = 3344.0;
/// Default geometric albedo of a rocky moon (p3 8 [NEW]: Moon 0.12).
pub const DEFAULT_MOON_ALBEDO: f64 = 0.12;
/// Solar constant, W/m^2 (Kopp & Lean 2011 GRL 38:L01706).
pub const SOLAR_CONSTANT_W_M2: f64 = 1361.0;
