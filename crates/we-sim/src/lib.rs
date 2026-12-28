//! we-sim: world state, persons, world-level actions, daily life, the wild patch (wave 4).
//!
//! * `state`: `WorldState` (struct of tables, ARCHITECTURE.md 8.2), the `Person` aggregate, snapshot and fingerprint.
//! * `effects`: `apply_effects`, the single-writer router with events (8.3).
//! * `action`: static catalogue, `RefusalCode`, pure `decide`, `judge` / `run`, `ActExecutor`.
//! * `agents`: the NPC queue on the agenda; `daily`: the const-ordered daily pipeline and `advance`.
//! * `contacts`: the one tie rule and the one meeting of two people, and the talks of the days nobody acted on (out of
//!   focus or folded); `acquaintance`: who knows whom by name; `witness`: who perceives a deed.
//! * `guests`, `origin`, `homes`, `gear`, `polity`, `law`, `work`, `langs`: bridges of w1 3.16-3.26.
//! * `estate`: what a death leaves: the heirs, the things, the debts, the news and the mourning.
//! * `remains`: the bodies of the dead, laid down as matter; `burial`: who buries them, when and how.
//! * `larder`: the food of households and of the market as matter: moving, cooking, eating and keeping it.
//! * `illness`: first cases, contagion and foul water; `species`: the species of a settlement and the draw among them.
//! * `prices`: what food costs at a site, one price for the live, the skipped and the folded day.
//! * `flood`: the water a hazard left at the places of a site; `lights`: the one table of lights and their burning.
//! * `sky`, `wide`: sky/weather glue and wide hazards (w1 3.27, 3.28).
//! * `patch`: the wild patch simulation (s10 2.7, 4.2-4.8, 6.2).
//! * `oracles`: `WorldOracles` (8.4); `weather`: the `WeatherOracle` adapter over the planet's weather engine.
//! * `hazards`: local hazards of a settlement through we-hazards plus daily cataclysm consequences;
//!   `kin`: kinship bases of ties; `household`: the shared purse of a household.
//! * `events`: `SimEvent` and its envelope for the shared event log (`to_event`, `emit_all`).
//!
//! No hero and no anchoring: any person may be driven externally; all others by the built-in policy.
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![allow(clippy::too_many_arguments)]

pub mod acquaintance;
pub mod action;
pub mod agents;
pub mod burial;
pub mod contacts;
pub mod daily;
pub mod det;
pub mod effects;
pub mod error;
pub mod estate;
pub mod events;
pub mod flood;
pub mod gear;
pub mod guests;
pub mod hazards;
pub mod homes;
pub mod household;
pub mod illness;
pub mod kin;
pub mod langs;
pub mod larder;
pub mod law;
pub mod life;
pub mod lights;
pub mod marks;
pub mod oracles;
pub mod origin;
pub mod patch;
pub mod polity;
pub mod ports;
pub mod prices;
pub mod remains;
pub mod sky;
pub mod society;
pub mod species;
pub mod state;
pub mod time;
pub mod vital;
pub mod weather;
pub mod wide;
pub mod witness;
pub mod work;

#[cfg(test)]
mod care_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_body_wiring;
#[cfg(test)]
mod tests_pass3;
#[cfg(test)]
mod tests_pass4;
#[cfg(test)]
mod tests_pass5;
#[cfg(test)]
mod tests_v2;

pub use action::{
    judge, menu, run, ActExecutor, CatalogEntry, NoExecutor, PortCall, RefusalCode, CATALOG,
};
pub use agents::{run_npcs, step_people};
pub use contacts::talk_ties;
pub use daily::{
    advance, advance_minutes, advance_timed, advance_years, catch_up, catch_up_timed, fold_timed,
    DailySystem, DAILY_PIPELINE,
};
pub use effects::apply_effects;
pub use error::{SimError, SimResult};
pub use events::{emit_all, to_event, SimEvent};
pub use oracles::{
    MatterOracle, PolityFacts, PolityOracle, PolityUnavailable, RiteOracle, SimConfig,
    WeatherOracle, WeatherSample, WorldOracles,
};
pub use ports::{local_port, LocalExecutor, WithLocal};
pub use society::PolityTimeline;
pub use state::{ControlKind, Person, PersonCore, PersonInit, Relation, SiteState, WorldState};
pub use weather::EngineWeather;

/// RNG domains of this crate.
pub const DOMAINS: &[we_core::rng::Domain] = det::DOMAINS;
/// Event kinds of the crate (re-export of `events::KIND_AUDIENCES`).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = events::KIND_AUDIENCES;
