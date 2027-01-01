//! we-world: the `Engine` facade (ARCHITECTURE.md 7, 9, 10.2; specs w3, w1 3.2 / 3.3 / 3.32 / 4.1, w2 3.14).
//!
//! * [`engine`]: the engine, the master loop, tiers, snapshots, save points.
//! * [`genesis`]: the genesis chain and the derived oracles.
//! * [`places`]: the derived place graph of a site.
//! * [`scene`], [`stage`] and [`moment`]: scenes, the moment loop and the pure stage and
//!   moment-outcome rules.
//! * [`control`] and [`observe`]: controller sessions, observations and menus.
//! * [`dispatch`]: the act-family registry and dispatcher.
//! * [`policy`]: `NpcPolicy`, a utility chooser that is a `Controller`.
//! * [`persist`]: load, replay, rollback. [`god`]: the read-only god view.
//! * [`described`]: a book of laws that is described to a world.
//! * `matter`: the host of matter: every lump of the world under the described book, in its air, water or ground.
//! * `rites`: what custom and the ground ask of who buries the dead, for the people and for the acts of a controller.
//! * [`laws`]: the contact law on two described things, without a world.
#![forbid(unsafe_code)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![allow(clippy::nonminimal_bool)]
#![cfg_attr(test, allow(clippy::unwrap_used))]

#[cfg(test)]
extern crate self as we_world;

mod ahead;
pub mod config;
pub mod control;
pub mod described;
pub mod dispatch;
pub mod engine;
pub mod error;
pub mod events;
pub mod faint;
mod fields;
pub mod genesis;
pub mod god;
mod herds;
pub mod laws;
mod matter;
pub mod moment;
pub mod observe;
pub mod persist;
pub mod places;
pub mod policy;
mod rites;
pub mod scene;
pub mod stage;
pub mod surround;
pub mod targets;
pub mod upkeep;

pub use config::{EngineConfig, GenesisMode, SayOverMode, SceneConfig, UrgeWeights};
pub use control::{
    life_stage, BodyFilter, ControlMode, Embodiable, OpenSession, Session, SessionMode, LIFE_STAGES,
};
pub use described::{Described, LawFile};
pub use dispatch::{ActsSetup, FamilyRegistry};
pub use engine::{Engine, SceneFailure, StepReport, StopReason};
pub use error::{
    AttachError, ControlError, EngineError, GenesisError, LoadError, RollbackError, SceneError,
};
pub use events::{WorldEvent, SCENE_FAILED};
pub use genesis::GenesisInfo;
pub use god::{GodView, SkySample};
pub use policy::{NpcPolicy, PolicyWeights};
pub use scene::SceneRun;

/// RNG domains owned by this crate.
pub const DOMAINS: &[we_core::rng::Domain] = &[genesis::DOMAIN_GENESIS];
/// Event kinds of the crate (re-export of `events::KIND_AUDIENCES`).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = events::KIND_AUDIENCES;
