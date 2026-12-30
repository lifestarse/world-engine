//! we-contracts: the shared vocabulary of the world engine. Records, closed scales, typed effects,
//! port traits and the controller boundary. No simulation logic.

#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]

#[macro_use]
mod macros;

pub mod actions;
pub mod acts;
pub mod animals;
pub mod arena;
pub mod body;
pub mod config;
pub mod consistency;
pub mod control;
pub mod effect;
pub mod env;
pub mod error;
pub mod fight;
pub mod genesis;
pub mod items;
pub mod keys;
pub mod larder;
pub mod laws;
pub mod lump;
pub mod makeup;
pub mod matter;
pub mod perception;
pub mod plants;
pub mod polity;
pub mod ports;
pub mod scales;
pub mod scene;
pub mod simple;
pub mod social;
pub mod space;
pub mod substances;
pub mod validate;
pub mod world;
pub mod world_acts;

#[cfg(test)]
mod port_stubs;
#[cfg(test)]
mod proptests;

pub use error::{ContractError, ContractResult, PortError, PortResult};
pub use validate::{from_value, parse, to_json, Record};

/// RNG domains owned by this crate (none: contracts draw nothing).
pub const DOMAINS: &[we_core::rng::Domain] = &[keys::FAUNA_SPECIES_DOMAIN];
/// Event kinds owned by this crate (none: contracts emit nothing).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];

/// Everything a downstream crate usually needs. `laws`, `matter`, `makeup` and `animals` are left out on
/// purpose: their short names (`Thing`, `Edge`, `of`, `data`) are imported by path.
pub mod prelude {
    pub use crate::actions::*;
    pub use crate::acts::*;
    pub use crate::arena::*;
    pub use crate::body::*;
    pub use crate::config::*;
    pub use crate::consistency::*;
    pub use crate::control::*;
    pub use crate::effect::*;
    pub use crate::env::*;
    pub use crate::error::*;
    pub use crate::fight::*;
    pub use crate::genesis::*;
    pub use crate::items::*;
    pub use crate::keys::*;
    pub use crate::larder::{Larder, Lot, MarketData, Ware};
    pub use crate::lump::*;
    pub use crate::perception::*;
    pub use crate::ports::*;
    pub use crate::scales::*;
    pub use crate::scene::*;
    pub use crate::simple::*;
    pub use crate::social::*;
    pub use crate::space::*;
    pub use crate::substances::*;
    pub use crate::validate::*;
    pub use crate::world::*;
    pub use crate::world_acts::*;
    pub use we_core::canon::Hash128;
    pub use we_core::gap::{Gap, Known};
}
