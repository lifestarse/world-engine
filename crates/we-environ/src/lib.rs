//! we-environ: the physical environment at a point (wave 2).
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod built;
pub mod built_hours;
pub mod cell;
pub mod consts;
pub mod contact;
pub mod daylight;
pub mod dwelling;
pub mod env;
pub mod error;
pub mod fire;
pub mod ground;
pub mod hearth_house;
pub mod materials;
pub mod materials_scan;
pub mod place_env;
pub mod snow;
pub mod stock;
pub mod terrain;
pub mod water;
pub mod water_temp;
pub mod weather;

pub use error::{EnvResult, EnvironError};
pub use ground::frost_depth_m;

/// RNG domains this crate draws from.
pub const DOMAINS: &[we_core::rng::Domain] = &[
    fire::DOMAIN_IGNITE,
    fire::DOMAIN_KINDLE,
    terrain::DOMAIN_TERRAIN,
];
/// Event kinds this crate defines, with their audiences (ARCHITECTURE.md 11 item 10). It emits none of its own.
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];
