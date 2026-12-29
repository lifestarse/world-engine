//! Physical, cosmological and stellar constants (p1 2.1). Values as in the spec; sources in comments.

/// Gravitational constant, m^3 kg^-1 s^-2 (CODATA 2018).
pub const G: f64 = 6.6743e-11;
/// Speed of light, m/s (exact).
pub const C: f64 = 299_792_458.0;
/// Reduced Planck constant, J s (CODATA 2018).
pub const HBAR: f64 = 1.054_571_817e-34;
/// Boltzmann constant, J/K (exact).
pub const K_B: f64 = 1.380_649e-23;
/// Stefan-Boltzmann constant, W m^-2 K^-4 (CODATA 2018).
pub const SIGMA_SB: f64 = 5.670_374_419e-8;
/// Solar mass, kg.
pub const M_SUN: f64 = 1.98847e30;
/// Solar luminosity, W (IAU 2015 nominal).
pub const L_SUN: f64 = 3.828e26;
/// Solar radius, m (IAU 2015 nominal).
pub const R_SUN: f64 = 6.957e8;
/// Solar effective temperature, K (IAU 2015 nominal).
pub const T_SUN: f64 = 5772.0;
/// Julian year, s (ARCHITECTURE.md C4: every physical age and rate).
pub const YEAR: f64 = we_core::time::JULIAN_YEAR_S;
/// Parsec, m (IAU 2015).
pub const PC: f64 = 3.085_677_581_491_367e16;
/// Astronomical unit, m (IAU 2012).
pub const AU: f64 = 1.495_978_707e11;
/// erg, J.
pub const ERG: f64 = 1e-7;
/// Hubble constant, km/s/Mpc (Planck 2018-like).
pub const H0_KM_S_MPC: f64 = 67.7;
/// Matter density parameter (flat LCDM, radiation neglected).
pub const OMEGA_M: f64 = 0.31;
/// \[NEW\] The part of [`OMEGA_M`] that is ordinary matter (Planck 2018-like); the rest is dark.
pub const OMEGA_B: f64 = 0.049;
/// Dark-energy density parameter.
pub const OMEGA_L: f64 = 0.69;
/// CMB temperature today, K (Fixsen 2009).
pub const T_CMB0: f64 = 2.7255;
/// Wien displacement constant, m K.
pub const WIEN_B: f64 = 2.897_771_955e-3;

/// Hydrogen-burning limit, Msun.
pub const H_BURNING_LIMIT: f64 = 0.08;
/// Deuterium-burning limit, Msun: below it an object is a planemo (p1 B15, [NEW]).
pub const DEUTERIUM_LIMIT: f64 = 0.013;
/// IMF upper limit, Msun.
pub const M_MAX: f64 = 150.0;
/// Solar metallicity (mass fraction) of the model.
pub const Z_SUN: f64 = 0.02;
/// Chandrasekhar mass for mu_e = 2: 5.83 / 4 = 1.4575 Msun.
pub const CHANDRASEKHAR: f64 = 5.83 / 4.0;
/// Default proton lifetime, yr (above experimental bounds; a model choice).
pub const DEFAULT_PROTON_LIFETIME_YR: f64 = 1e37;
/// e^-230 ~ 1e-100: matter considered gone.
pub const PROTON_GONE_EFOLDS: f64 = 230.0;
/// A white dwarf colder than this is a black dwarf, K.
pub const BLACK_DWARF_TEFF_K: f64 = 100.0;
/// e-fold of the crystallised / Debye cooling of white dwarfs, yr.
pub const WD_DEBYE_YR: f64 = 5e13;
/// Earliest birth time of a star, yr after the Big Bang.
pub const EARLIEST_BIRTH_YR: f64 = 1e8;
