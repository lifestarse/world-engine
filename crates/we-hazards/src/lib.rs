//! we-hazards: rare cataclysms and daily local hazards (ARCHITECTURE.md section 3 row 17).
//!
//! * `physics`: one shared module of pure formulas (p5 3.2, s10 3.5-3.8).
//! * `cataclysm`: the planet-wide schedule of rare disasters (p5).
//! * `local`: daily settlement hazards, the hazard ledger, consequences and scene cues (s10 2.1-2.6,
//!   3, 6.1).
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod cataclysm;
pub mod local;
pub mod lru;
pub mod physics;

/// RNG domains owned by this crate (local hazards use the `checks` dice scope `Hazard`).
pub const DOMAINS: &[we_core::rng::Domain] = &[cataclysm::DOMAIN];
/// Event kinds this crate defines, with their audiences (ARCHITECTURE.md 11 item 10). It emits none of its own (we-sim reports hazards).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];

