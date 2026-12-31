//! we-body: one organism as plain state plus pure step functions (spec s06).
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod animals;
pub mod arousal;
pub mod bleeding;
pub mod body;
pub mod book;
pub mod caps;
pub mod care;
pub mod contagion;
pub mod exertion;
pub mod healing;
pub mod illness;
pub mod injury;
pub mod intox;
pub mod locomotion;
pub mod needs;
pub mod pain;
pub mod params;
pub mod pharma;
pub mod profile;
pub mod ron_lite;
pub mod signs;
pub mod sleep;
pub mod speech;
pub mod swim;
pub mod thermal;
pub mod timing;
pub mod toml_lite;
pub mod types;
pub mod util;
pub mod water;

/// RNG domains of the crate (ARCHITECTURE.md 11 item 10).
pub const DOMAINS: &[we_core::rng::Domain] = &[util::GEN_DOMAIN];
/// Event kinds this crate defines (none: body events are payloads of the callers' rows).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];
