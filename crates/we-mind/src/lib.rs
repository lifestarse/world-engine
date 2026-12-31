//! we-mind: the inside of a person, the household economy and ties, and the default daily NPC policy
//! (spec s07; ARCHITECTURE.md section 3 row 15, 9.5 items 3 and 4).
//!
//! * `mind`: nature, traits, hours of practice, mood, stress, event memory, morale and fear; the knowledge of a settlement.
//! * `person`: wallet (integer Money, double entry), prices, stock, larder, verbs, work, household, obligations,
//!   exchange, the TieBook, languages and literacy.
//! * `agency`: schedule windows, quadratic need urgency, deterministic utility choice with a keyed
//!   tie-break, one level of needs-to-goals expansion, retries, the NPC queue, and the closed-form
//!   background day.
//! * `effects`: routing of the mind-owned `Effect` variants to the stores of this crate.
//!
//! Gear (s07 3.8) is assigned to we-sim / we-space by the architecture and is not implemented here.
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod agency;
pub mod config;
pub mod det;
pub mod effects;
pub mod error;
pub mod events;
pub mod mind;
pub mod person;

#[cfg(test)]
mod proptests;

pub use config::MindConfig;
pub use error::{MindError, MindResult};
pub use mind::MindState;
pub use person::Econ;

/// RNG domains of this crate (ARCHITECTURE.md 5.3).
pub const DOMAINS: &[we_core::rng::Domain] = det::DOMAINS;
/// Event kinds of this crate with their audience (we-core 6.2: checked by `event::check_kinds`).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = events::KIND_AUDIENCES;

pub use agency::choose::{choose, scores, urgency, AgentView, Chosen};
pub use agency::queue::{step_people, DailyWorld, Plan};
pub use agency::schedule::{schedule_window, Light, Role, Waking};
pub use effects::{apply_action_effects, apply_mind_effects, EffectSource, MindStores, MindTable};
pub use mind::nature::Nature;
pub use mind::occupations::{OccupationData, OccupationTable};
pub use mind::traits::Traits;
pub use person::obligations::ObligationStore;
pub use person::ties::TieBook;
