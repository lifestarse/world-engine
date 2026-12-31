//! Shared hazard physics (p5 3.1-3.2, s10 3.5-3.8): pure formulas used by both the cataclysm
//! schedule and the local daily hazards. Every function is a pure function of its arguments;
//! transcendentals go through `we_core::math` (libm), never `f64::sin` and friends.
//!
//! Citations are kept on each formula. Numbers that are calibrations rather than sourced values
//! carry `[unverified]`.

pub mod blast;
pub mod bursts;
pub mod climate;
pub mod epidemic;
pub mod geo;
pub mod ground;
pub mod impact;
pub mod quake;
pub mod sky;
pub mod star;
pub mod tsunami;
pub mod volcano;

#[cfg(test)]
mod golden;

pub use blast::*;
pub use bursts::*;
pub use climate::*;
pub use epidemic::*;
pub use geo::*;
pub use ground::*;
pub use impact::*;
pub use quake::*;
pub use sky::*;
pub use star::*;
pub use tsunami::*;
pub use volcano::*;

/// Standard gravity, m/s^2.
pub const G0: f64 = 9.80665;
/// Joules per megaton TNT.
pub const J_PER_MT: f64 = 4.184e15;
/// Joules per kiloton TNT.
pub const J_PER_KT: f64 = 4.184e12;
/// Mean Earth radius, km (reference of the Earth-calibrated rates and curves; a planet brings its own).
pub const R_EARTH_KM: f64 = 6371.0;
/// Seconds per Julian year (ARCHITECTURE.md C4: physical rates use the Julian year).
pub const SECONDS_PER_YEAR: f64 = we_core::time::JULIAN_YEAR_S;
/// Days per Julian year.
pub const JULIAN_DAYS: f64 = SECONDS_PER_YEAR / 86_400.0;
/// One Earth day in years.
pub const DAY_YEARS: f64 = 1.0 / JULIAN_DAYS;
/// One hour in years.
pub const HOUR_YEARS: f64 = DAY_YEARS / 24.0;
/// Absorbed-flux limit of the moist runaway greenhouse, W/m^2 (Goldblatt et al. 2013, ~282).
pub const RUNAWAY_LIMIT_W_M2: f64 = 282.0;
/// Earth's air: surface pressure, bar; oxygen, bar; gas constant and heat capacity of dry air, J/(kg K).
/// Only the references the curves below were measured in and the numbers of the named Earth presets.
pub const EARTH_PRESSURE_BAR: f64 = 1.01325;
pub const EARTH_O2_BAR: f64 = 0.2123;
pub const EARTH_R_DRY: f64 = 287.05;
pub const EARTH_CP_J_KG_K: f64 = 1005.0;
/// Mean orbital speed of the Earth, km/s (reference of the impactor speeds).
pub const EARTH_ORBITAL_SPEED_KMS: f64 = 29.78;
/// Minutes in an Earth day (s10 8.9: EARTH_DAY_MIN = 1440).
pub const EARTH_DAY_MIN: f64 = 1440.0;
