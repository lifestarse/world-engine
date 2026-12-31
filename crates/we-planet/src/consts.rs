//! Constants of the planet model (s03 2.1, Python `sim/planet/base.py`).
//!
//! The physical constants are the model's own rounded values, not the CODATA values of
//! `we_core::units`: the reference vectors of s03 6.1 were computed with these numbers.

/// Model version. 2 was the Python model; 3 is this rewrite: one keyed RNG scheme (decision 3),
/// the 7.3 fix (unconnected basins keep their true elevation), monthly climatology, NPP and soil
/// columns, interpolated insolation table (7.5) and Julian-year rates (C4). 4: the review fixes of
/// pass 3 change generated surfaces: obliquity above 90 degrees uses the effective tilt
/// `180 - obliquity`, monthly anomalies are normalised per latitude row whatever the eccentricity,
/// ice and boiling ground use the warmest month (s03 8.5), and a star given by radius and Teff gets
/// `L = R^2 (Teff/5772)^4`. 5: values of the planet instead of the Earth's: the lapse rate is g/cp of
/// the planet's own air (wet: 2/3 of it), the perihelion is a property of the orbit (its own stream
/// or an override) and `gravity_g` counts in the standard gravity `we_core::units::G0`. 6: core, mantle and sea out of the
/// matter of the star. 7: every planet is a body of the system that formed from the disk of its star. 8: life, oxygen and
/// methane out of one history ([`crate::dawn`]); the cold side of the climate goes down to 30 K. 9: planets drift, are thrown out and
/// form around double stars; plates by pull against friction; plants speed the weathering; the growth of the cells sums up to
/// that of the history of life. 10: carbon, radioactive heat and still lids out of one count; giants scatter each other;
/// galaxies merge; bodies and minds out of the tree of life. 11: the tree pays for speed, guts and the use of a brain, and the
/// animals come out of it. 12: the plants come out of it too and the animals eat them; bodies, homes and the laws of matter are
/// worked out anew (DECISIONS.md 142 to 145). 13: rock brings water and carbon, disasters spend what was stored, food decides how many
/// people live, and minds, trades and prices follow from the kind and its work (DECISIONS.md 148 to 155).
/// 14: rain brings no vapour of its own, scarce food is shared by need, crafts live in heads, the sea carries
/// heat, ice counts its snow, ores come out of the rock, the country is a stock, families are lived (DECISIONS.md 158 to 165).
/// 15: rivers carry the water of their own land and towns stand above it, crafts are kept by circles, flames go out (DECISIONS.md 168 to 171).
/// 16: herds are kept for what they pay and live every day, and what follows them (DECISIONS.md 174 to 177).
/// 17: a state is born of what its land feeds, customs live while they are seen, fur keeps the frost off (DECISIONS.md 178 to 181).
/// 18: the history lives on the land and the climate of its planet, a settlement has one land, game is sought for what the barns lack (DECISIONS.md 190 to 192).
/// 19: what is dissolved holds water, the heat of the sea is steady on a coarse net, no oxygen before life (DECISIONS.md 193).
pub const MODEL_VERSION: u32 = 19;
/// Gravitational constant, m3 kg-1 s-2 (model value, s03 2.1).
pub const G: f64 = 6.674e-11;
/// Stefan-Boltzmann constant, W m-2 K-4.
pub const SIGMA: f64 = 5.670374e-8;
/// Solar mass, kg (model value).
pub const M_SUN: f64 = 1.989e30;
/// Solar luminosity, W (exported, unused in formulas).
pub const L_SUN: f64 = 3.828e26;
/// Astronomical unit, m (model value).
pub const AU: f64 = 1.496e11;
/// Earth mass, kg.
pub const M_E: f64 = 5.972e24;
/// Earth radius, m.
pub const R_E: f64 = 6.371e6;
/// Reference only: the Earth gravity the gas inventories of `make_atmosphere` (bar at 1 Earth
/// gravity) are calibrated at, m s-2. The unit of `gravity_g` is `we_core::units::G0`.
pub const G_E: f64 = 9.81;
/// Solar constant at 1 flux_earth, W m-2.
pub const S_E: f64 = 1361.0;
/// Seconds of the year every "per year" rate refers to. s03 used `YEAR_S = 3.156e7`; critic
/// correction C4 replaces it by the Julian year (365.25 d), so tidal-lock times and km3/yr discharges
/// are per Julian year.
pub const YEAR_S: f64 = we_core::time::JULIAN_YEAR_S;
/// The s03 / Python value of the year, kept only so tests can convert reference vectors.
pub const PY_YEAR_S: f64 = 3.156e7;
/// Seconds per day (SI Brochure 9th ed.: 1 d = 86 400 s).
pub const DAY_S: f64 = 86_400.0;
/// A shallower depression on a ~50 000 km2 cell counts as silted up, m.
pub const LAKE_MIN_DEPTH_M: f64 = 120.0;
/// Crust strength limit at 1 g, m.
pub const MAX_RELIEF_M: f64 = 8500.0;
/// 2*sqrt(3) mutual Hill radii between two moon orbits. [ATTR: Gladman 1993 two-planet Hill stability]
pub const MOON_MIN_GAP_HILL: f64 = 3.464_101_615_137_754_4;
/// Days per year used by `year_days = 365.25*sqrt(a^3/M)`.
pub const DAYS_PER_JULIAN_YEAR: f64 = YEAR_S / DAY_S;
/// Default subdivision level (10 242 cells).
pub const DEFAULT_SUBDIV: u8 = 5;
/// Lowest and highest subdivision levels.
pub const MIN_SUBDIV: u8 = 2;
pub const MAX_SUBDIV: u8 = 7;

/// Number of cells of an icosphere of the given subdivision: `10*4^s + 2`.
pub const fn cells_for(subdiv: u8) -> usize {
    10 * (1usize << (2 * subdiv as usize)) + 2
}
