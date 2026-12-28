//! we-acts-social: action families B of the world engine (spec s13): violence (compiled to
//! we-fight Moves), motion, knowledge, things and exchange, talk and society (typed speech acts,
//! offences as tags) and play / art / faith (procedural faith customs).
//!
//! Every family is a pure engine: typed frame + immutable facts -> judge -> decompose (or delegate)
//! -> check (through the 'common::Physics' port, all dice keyed from we-core streams) -> cost ->
//! outcome as a typed effect journal ('common::SocEffect'), traces and law events. Nothing is
//! applied to the world here. 'family' adapts the six families to 'we_acts::ActFamily'.
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]
pub mod common;
pub mod contract;
pub mod family;
pub mod knowledge;
pub mod motion;
pub mod paf;
pub mod staging;
pub mod talk;
pub mod things;
pub mod violence;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_spec;

/// RNG domains of this crate.
pub const DOMAINS: &[we_core::rng::Domain] = &[we_core::rng::Domain("acts_social")];
/// Event kinds this crate defines, with their audiences (ARCHITECTURE.md 11 item 10). Act rows are we-acts kinds.
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];

pub use common::{
    Delegate, FixedPhysics, JudgePhysics, LawEvent, Offence, OfferRow, Outcome, Physics, RollCtx,
    SocEffect, Trace,
};
pub use contract::{
    apply_mind, lower_outcome, lower_outcome_in, taken_of, IdSource, LowerCtx, Lowered, SeqIds,
};
pub use family::{register_all, SocialFamily};
pub use paf::{name_customs, CustomsNames};
pub use staging::{Staged, StagedRun};
