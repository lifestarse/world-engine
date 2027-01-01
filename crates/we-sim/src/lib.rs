//! we-sim: world state, persons, world-level actions, daily life (wave 4).
//!
//! * `state`: `WorldState` (struct of tables, ARCHITECTURE.md 8.2), the `Person` aggregate, snapshot and fingerprint.
//! * `effects`: `apply_effects`, the single-writer router with events (8.3).
//! * `action`: static catalogue, `RefusalCode`, pure `decide`, `judge` / `run`, `ActExecutor`.
//! * `agents`: the NPC queue on the agenda; `daily`: the const-ordered daily pipeline and `advance`.
//! * `contacts`: the one tie rule and the one meeting of two people, and the talks of the days nobody acted on (out of
//!   focus or folded); `acquaintance`: who knows whom by name; `witness`: who perceives a deed.
//! * `origin`, `homes`, `gear`, `polity`, `law`, `work`, `langs`: bridges of w1 3.16-3.26.
//! * `estate`: what a death leaves: the heirs, the things, the debts, the news and the mourning.
//! * `customs`: what the people of a settlement hold to, how it is learned and what a breach costs.
//! * `holdings`: who holds the field and the herd of a settlement; `debts`: food that is lent, and whose word is good.
//! * `remains`: the bodies of the dead, laid down as matter; `burial`: who buries them, when and how.
//! * `larder`: the food of households and of the market as matter: moving, cooking, eating and keeping it.
//! * `fires`: the one store of fires and the hearths of the homes; `air`: the air around a person, by place and time;
//!   `clothes`: what he wears out of what he has.
//! * `handmade`: how the things are made that people have about them and no shop sells.
//! * `home_goods`: the things of a home and its pile of wood; `wares`: what the trades make and the shop sells.
//! * `illness`: first cases, contagion and foul water; `species`: the species of a settlement and the draw among them.
//! * `care`: who heals, helps, presses, dresses, is woken for it and cries for it, in every mode of the world.
//! * `known`: what people know of the doors and the healers they do not see.
//! * `prices`: what food costs at a site, one price for the live, the skipped and the folded day.
//! * `flood`: the water a hazard left at the places of a site; `lights`: the one table of lights and their burning.
//! * `waterside`: the open water nearest to a settlement.
//! * `sky`, `wide`: sky/weather glue and wide hazards (w1 3.27, 3.28).
//! * `wild`: the life of the open country around a site.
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
pub mod air;
pub mod burial;
pub mod care;
pub mod clothes;
pub mod contacts;
mod cook;
pub mod customs;
pub mod daily;
pub mod debts;
pub mod det;
pub mod effects;
pub mod error;
pub mod estate;
pub mod events;
pub mod fabric;
pub mod fires;
pub mod flood;
pub mod gear;
mod handmade;
pub mod hazards;
pub mod hearing;
pub mod holdings;
pub mod home_goods;
pub mod homes;
pub mod household;
pub mod illness;
pub mod kin;
pub mod known;
pub mod lacks;
pub mod langs;
pub mod larder;
pub mod law;
pub mod learning;
pub mod life;
pub mod lights;
pub mod many;
pub mod marks;
pub mod oracles;
pub mod origin;
pub mod people;
pub mod polity;
pub mod ports;
pub mod prices;
pub mod raw;
pub mod remains;
pub mod search;
pub mod senses;
pub mod sky;
pub mod society;
pub mod soil;
pub mod species;
pub mod state;
pub mod time;
pub mod trade;
pub mod vessel;
pub mod vital;
pub mod wares;
pub mod waterside;
pub mod weather;
pub mod wide;
pub mod wild;
pub mod witness;
pub mod woods;
pub mod work;

#[cfg(test)]
mod care_tests;
#[cfg(test)]
mod known_tests;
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
pub use state::{ControlKind, Person, PersonCore, PersonInit, Relation, SiteState, WorldState};
pub use weather::EngineWeather;

/// RNG domains of this crate.
pub const DOMAINS: &[we_core::rng::Domain] = det::DOMAINS;
/// Event kinds of the crate (re-export of `events::KIND_AUDIENCES`).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = events::KIND_AUDIENCES;
