//! we-perception: the senses and the sealed per-agent knowledge ledger (spec s08; ARCHITECTURE.md 3, 9).
//!
//! * `senses`: pure functions of five channels (sight, hearing, smell, touch, vibration) at discrete
//!   levels, attention with carry-over, bearing, appearance and visible traits, personal labels,
//!   recognition, language understanding, room barriers, and per-observer `Handle` books that never
//!   expose world ids.
//! * `knowledge`: the epistemic `Ledger` (facts with source, provenance, confidence, power-law
//!   forgetting in standard years, distortion, rehearsal, suspensions), evidence, experiments,
//!   telling, rumor, upkeep, autobiographical seeding, the perception -> knowledge bridge, and the
//!   sealed `AgentPort` (forgotten indistinguishable from never known; no time parameter).
//!
//! Determinism: every draw is a keyed `we_core::rng` stream (domains in `DOMAINS`); every output
//! collection is a `BTreeMap` or a sorted `Vec`; no system time.
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod config;
pub mod error;
pub mod events;
pub mod glue;
pub mod knowledge;
pub mod senses;

pub use config::{KnowledgeConfig, PerceptionConfig, RumorConfig};
pub use error::{KnowledgeError, PerceptionError};
pub use events::KIND_AUDIENCES;
pub use knowledge::{AgentPort, Ledger};

use we_core::rng::Domain;

/// RNG domains owned by this crate (ARCHITECTURE.md 5.3).
pub const DOMAINS: &[Domain] = &[
    knowledge::ledger::D_FORGET,
    knowledge::ledger::D_DISTORT,
    knowledge::ledger::D_SHAPE,
    knowledge::evidence::D_NOTICE,
    knowledge::rumor::D_RUMOR,
    knowledge::rumor::D_RUMOR_DISTORT,
    knowledge::rumor::D_RUMOR_SHAPE,
    senses::understand::D_WORDS,
];


#[cfg(test)]
mod proptests;

#[cfg(test)]
mod tests {
    #[test]
    fn domains_unique() {
        let mut v: Vec<&str> = super::DOMAINS.iter().map(|d| d.0).collect();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), super::DOMAINS.len());
        assert!(we_core::rng::assert_unique_domains(&[super::DOMAINS, we_core::DOMAINS]).is_ok());
    }
}
