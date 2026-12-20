//! Daily local hazards of a settlement (s10 2.1-2.6, 3, 6.1): site facts, rate tables, the
//! day stepper, household fires, the consequence ledger and scene cues.

pub mod consequence;
pub mod cues;
pub mod day;
pub mod human_fire;
pub mod site;
pub mod tables;
pub mod types;

pub use consequence::*;
pub use cues::*;
pub use day::*;
pub use human_fire::*;
pub use site::*;
pub use tables::*;
pub use types::*;

#[cfg(test)]
mod tests;
