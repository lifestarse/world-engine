//! Cataclysms (p5): a lazy tiered schedule of rare disasters as a pure function of (seed, planet,
//! time window), causal chains, point hazard, precursor signs, glacial baseline and skip summaries.
//!
//! Time is f64 years since world start (Julian years, ARCHITECTURE.md C4); convert engine instants
//! with `years_of`. Coordinates are degrees.

pub mod chain;
pub mod fill;
pub mod glacial;
pub mod input;
pub mod stock;
pub mod tiers;
pub mod types;
pub mod world;

pub use chain::{build_chain, field_at, Shock};
pub use fill::{ForcedEventSpec, ForcedValue};
pub use input::*;
pub use tiers::{SizeFrequency, Survivor, Tier};
pub use types::*;
pub use world::*;

/// RNG domain of the cataclysm schedule.
pub const DOMAIN: we_core::rng::Domain = we_core::rng::Domain("hazards.cataclysm");

#[cfg(test)]
mod tests;
