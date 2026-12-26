//! we-links: the scene context and the const-ordered scene systems (w2, all but the 3.14 dispatcher).
//!
//! A scene runs **in place**: the [`scene::Scene`] struct holds the per-scene component stores (actors,
//! items, fire, space, perception, society, hazards, knowledge, touch, body, processes) and is
//! stepped moment by moment by the registry of links ([`registry::LinkRegistry`]). Nothing copies the
//! world: per-moment systems see only the scene; the lifecycle points that need the world
//! (install, daily, scene start, scene end) receive a [`registry::LinkWorld`] view over
//! `we_sim::WorldState` plus the link-owned persistent data ([`registry::LinkWorldData`]).
//! Changes that belong to stores of other crates leave the scene as typed `Effect`s
//! (`Scene::effects`), applied by the world layer through `we_sim::apply_effects`.
//!
//! Modules (one per link / system family):
//! * `registry`, `pipeline`: lifecycle points, the const schedule (`BEFORE_INPUTS`, `PERCEIVE`,
//!   `RESOLVE`, `END`), error and rollback semantics, verb and port uniqueness (w2 3.1).
//! * `fire`: place fires, hand-held flames, flux, burn dose, emissions, fire as actions, room fire
//!   and CO, grass grid, heating ports (w2 3.3, 3.4).
//! * `water`: draw, carry, pour, earthworks, wallow, dry, shelter (3.5); `items`: items ports.
//! * `hazards`: hazard signs and harm in scenes (3.6); `space`: formations, crowd crush, chase, door
//!   throughput, flight contagion, zones (3.7); `perception`: barriers, battle noise, gestures,
//!   recognition, attention, understanding, crowd / NPC policy (3.8); `society`: profiles, side
//!   guesses, orders, group address, captives, engagements and law at scene end (3.9); `body`: scene
//!   clock, needs, wake, fear from wounds and raw fight facts, drink / take (3.10); `fight`: the
//!   `FightPorts` implementation, morale, fight env, arena sync, beasts (3.11); `creatures`: creature
//!   reactions (3.11); `touch`: touch, breathing, press, approach, hands (3.12); `knowledge`: rumor
//!   pairs and world-data refresh (3.13); `process`: the generic process runner (8);
//!   `world_hooks`: the world-level action hooks of w2 10 as `WorldActionContext` methods;
//!   `timing`: the `BodyTiming` port of the action families over the bodies of the world;
//!   `population`: population parameters and parents of a person's body (3.11).
#![forbid(unsafe_code)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![allow(clippy::type_complexity)]

pub mod attend;
pub mod formations;
pub mod body;
pub mod config;
pub mod creatures;
pub mod error;
pub mod fear;
pub mod fight;
pub mod fire;
pub mod geom;
pub mod hazards;
pub mod ids;
pub mod items;
pub mod knowledge;
pub mod perception;
pub mod pipeline;
pub mod population;
pub mod process;
pub mod registry;
pub mod scene;
pub mod social;
pub mod society;
pub mod space;
pub mod timing;
pub mod touch;
pub mod water;
pub mod world_hooks;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod tests;

pub use config::LinkConfig;
pub use error::{BuildError, LinkError, Point};
pub use ids::{ActionId, FireId, LinkId, PortFail, PortId, Target, LINK_ORDER};
pub use registry::{ActionDecl, Link, LinkRegistry, LinkWorld, LinkWorldData, PortCall, PortFn, PortReply};
pub use scene::{Intent, ActionResult, MoveRec, Moves, OfferRow, Percepts, Scene, SceneActor, SceneEvent, SceneEventKind, SceneItem};

/// RNG domains owned by this crate.
pub const DOMAINS: &[we_core::rng::Domain] = &[scene::DOMAIN_SCENE];
/// Event kinds this crate defines, with their audiences (ARCHITECTURE.md 11 item 10). Scene rows are logged by we-world.
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];

