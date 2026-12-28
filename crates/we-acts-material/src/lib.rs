//! we-acts-material: action families A of the world engine (spec s12): food, body care, craft,
//! trades, elements (fire, water, earth) and land and animals, with the land store and its daily
//! tick and the beast chooser.
//!
//! Each family is a module with its own typed facts, a pure judge (refusals only for physical
//! impossibility; society qualifies but never forbids), a cost, a degree -> outcome map returning
//! typed 'MatEffect's, and an offer for the action menu. 'family' wraps every family as a
//! 'we_acts::ActFamily' so that the world can register them in the shared act pipeline.
//!
//! Determinism: all randomness goes through 'common::Dice' (keyed we-core streams); tables are
//! sorted maps; there is no system time.
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]

pub mod body_care;
pub mod common;
pub mod craft;
pub mod family;
pub mod food;
pub mod grave;
pub mod land;
pub mod route;
pub mod rx;
pub mod trades;
pub mod typed;

pub use elements::ports::LocalPorts;
pub use family::{catalog, lower, lower_all, Lowered, MaterialFamily, Residue, StageError, Staged};
pub use route::{next_act_n, owner_of, Owner, ResidueRouter, ResidueSink};
pub use typed::{bound_roles, judge_typed, outcome_typed, Typed, TypedVerdict};
pub mod elements;

pub use common::*;

/// RNG domains owned by this crate.
pub const DOMAINS: &[we_core::rng::Domain] = &[common::DOMAIN, common::DAY_DOMAIN];
/// Event kinds this crate defines, with their audiences (ARCHITECTURE.md 11 item 10). Act rows are we-acts kinds.
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];
