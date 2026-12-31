//! we-core: foundation of the world engine. No simulation logic.
//!
//! Everything every other crate must agree on lives here (ARCHITECTURE.md sections 5 and 6):
//! typed ids, the world clock, the keyed splittable RNG, the float policy, boundary units,
//! the few closed scales shared by every layer, gaps, canonical JSON and fingerprints, the
//! hash-chained record (event log, snapshots, branches) and the ledger on top of it, sorted
//! tables, scheduler vocabulary, config validation and embedded data tables.
#![forbid(unsafe_code)]
// `!(x > 0.0)` is used on purpose: it is true for NaN as well.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod air;
pub mod canon;
pub mod config;
pub mod data;
pub mod error;
pub mod event;
pub mod gap;
pub mod geo;
pub mod id;
pub mod kept;
pub mod ledger;
pub mod math;
pub mod prelude;
pub mod record;
pub mod rng;
pub mod scale;
pub mod sched;
pub mod store;
pub mod time;
pub mod units;

#[doc(hidden)]
pub use serde as __serde;

/// Version of the save format written by this crate (stored in `canon::Versions::format`). It rises
/// with every change of the record layout or of the RNG domains of this crate; the domains of the
/// other crates are covered by `we_world::engine::SNAPSHOT_FORMAT` (ARCHITECTURE.md 10.2).
pub const FORMAT_VERSION: u32 = 1;

/// Engine version string stored in every save (`canon::Versions::engine`).
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// RNG domains used by we-core itself. Every crate exports such a list; a workspace test in
/// we-world asserts that no two crates share a domain string (ARCHITECTURE.md 5.3).
pub const DOMAINS: &[rng::Domain] = &[ledger::LEDGER_ID_DOMAIN, rng::ROOT_DOMAIN];
/// Event kinds of the core crate (re-export of `event::KIND_AUDIENCES`).
pub const KIND_AUDIENCES: &[(&str, event::Audience)] = event::KIND_AUDIENCES;
