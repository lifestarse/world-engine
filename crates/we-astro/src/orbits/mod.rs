//! Orbits subsystem (spec p2): Kepler motion, Laplace-Lagrange secular theory and Milankovitch
//! forcing, the Solar System catalogue and the procedural generator (star taken from `stars`),
//! moons and spin, small bodies, encounters, collisions, impacts, observation, and an optional
//! native N-body integrator (feature "nbody").
//!
//! Units: AU, Julian years from J2000 (TT), Msun for dynamics, kg/km for physical sizes,
//! ecliptic and equinox J2000.

pub mod catalog;
pub mod collision;
pub mod consts;
pub mod encounter;
pub mod formation;
pub mod gen;
pub mod impacts;
pub mod kepler;
#[cfg(feature = "nbody")]
pub mod nbody;
pub mod observe;
pub mod secular;
pub mod small;
pub mod system;
pub mod units;

pub use collision::{
    collision_outcome, crater_diameter_km, moon_fate, roche_limit_km, CollisionInput,
    CollisionOutcome, Forms, MoonFate, Regime,
};
pub use encounter::{
    close_approaches, moid, scan_hazards, scan_hazards_parallel, Approach, Hazard, HazardQuery,
    HazardScan, MoidResult,
};
pub use formation::{Birth, DiskStuff};
pub use gen::{generate_system, generate_world_system, GenOptions};
pub use impacts::{impacts_between, ImpactBatch, ImpactQuery, ScheduledImpact};
pub use kepler::{
    orbit_position, orbit_state, period_years, solve_kepler, state_to_elements, Elements,
    OrbitShape, StateVec,
};
pub use observe::{
    apparent_position, find_eclipses, Apparent, Eclipse, EclipseKind, Ephemeris, Target,
};
pub use secular::{
    spin_ellipticity, ClimateForcing, CyclePeriods, ObliquityResonance, SecularModel, Solstice,
    Spin,
};
pub use small::{
    count_larger, impact_rate_per_year, small_bodies, small_body, small_body_elements,
    small_body_position, small_secular, SmallBody, SmallKind, SmallSecular, SmallSecularPiece,
    SmallType,
};
pub use system::{
    default_belts, key_to_hex, secular_inputs, solar_system, Detail, Moon, OrbitEvent, Planet,
    PlanetKind, Snapshot, Star, StarSystem,
};
pub use units::{Au, AuVec, BodyId, BodyKind, BodyRef, Kg, Km, Msun, Rad, Yr};

#[cfg(test)]
mod tests;
