//! we-fight: one combat moment for all fighters at once (s10 2.8, 5, 6.3).
//!
//! The crate owns orchestration, geometry, ordering and rules; all body physics, checks, perception and
//! space come through the 'FightPorts' trait (declared in we-contracts, implemented in we-links). Two port
//! sets ship here: 'StubPorts' (the predictable fakes the tests use) and 'KernelPorts' (the we-checks combat
//! kernel for checks, hits, contests, shock and turns, with simple geometry for the rest).
#![forbid(unsafe_code)]

pub mod catalog;
pub mod codes;
pub mod controller;
pub mod kernel;
pub mod outcome;
pub mod stub;
pub mod view;
pub mod ctx;
pub mod defense;
pub mod forced;
pub mod grapple;
pub mod movement;
pub mod ops;
pub mod options;
pub mod predicates;
pub mod rescue;
pub mod resolve;
pub mod shove;
pub mod strike;
pub mod turns;

#[cfg(test)]
mod tests;

pub use catalog::{MoveKind, CATALOG};
pub use codes::{Code, CostTag, Feeling, ForcedVerb};
pub use ctx::{BeastDrive, Cx, FightCtx, FightParams, Prey};
pub use ops::{apply, Ev, Op};
pub use options::{fill_target, options, MoveOption};
pub use resolve::{resolve_moment, FightError, MomentResult};

/// RNG domains of the crate (none: the fight rolls through we-checks dice).
pub const DOMAINS: &[we_core::rng::Domain] = &[];
/// Event kinds this crate defines (none: fight rows are logged by the scene layer).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];
