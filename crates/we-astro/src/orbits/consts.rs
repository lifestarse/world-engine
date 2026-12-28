//! Constants of the orbits model (p2 2.1). Distance AU, time Julian years since J2000 (TT), mass in
//! solar masses for dynamics and kg for physical masses, frame = ecliptic and equinox J2000.

/// Gravitational constant, m^3 kg^-1 s^-2 (CODATA 2018).
pub const G_SI: f64 = 6.67430e-11;
/// Astronomical unit, m (IAU 2012).
pub const AU_M: f64 = 1.495_978_707e11;
pub const AU_KM: f64 = AU_M / 1000.0;
pub const DAY_S: f64 = 86400.0;
/// Julian year in days.
pub const YEAR_DAYS: f64 = 365.25;
/// Julian year, s (= we_core::time::JULIAN_YEAR_S, ARCHITECTURE.md C4).
pub const YEAR_S: f64 = we_core::time::JULIAN_YEAR_S;
/// Heliocentric gravitational constant, m^3/s^2 (IAU 2015 nominal).
pub const GM_SUN_SI: f64 = 1.327_124_400_18e20;
/// Solar mass implied by GM_sun / G, kg (~1.98841e30).
pub const MSUN_KG: f64 = GM_SUN_SI / G_SI;
/// Reference: solar constant, W/m^2 at 1 AU from 1 solar luminosity (Kopp & Lean 2011).
pub const SOLAR_CONSTANT_W_M2: f64 = 1361.0;
pub const MEARTH_KG: f64 = 5.9722e24;
pub const REARTH_KM: f64 = 6371.0;
pub const MMOON_KG: f64 = 7.342e22;
pub const MJUP_KG: f64 = 1.898e27;
pub const RJUP_KM: f64 = 69911.0;
pub const C_SI: f64 = 299_792_458.0;
/// GM_sun in AU^3/yr^2: 39.47692641425194.
pub const MU_SUN: f64 = GM_SUN_SI * YEAR_S * YEAR_S / (AU_M * AU_M * AU_M);
/// Speed of light in AU/yr: 63241.07708426628.
pub const C_AU_YR: f64 = C_SI * YEAR_S / AU_M;
/// AU/yr to km/s (~4.74047).
pub const AU_YR_TO_KMS: f64 = AU_KM / YEAR_S;
pub const TWO_PI: f64 = core::f64::consts::TAU;
pub const DEG: f64 = core::f64::consts::PI / 180.0;
pub const ARCSEC: f64 = DEG / 3600.0;
/// One megaton of TNT, J.
pub const MT_TNT_J: f64 = 4.184e15;
/// Solar radius, km (IAU 2015 nominal).
pub const RSUN_KM: f64 = 695_700.0;
