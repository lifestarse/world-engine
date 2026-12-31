//! we-society: political map, state history, civilisation and tech tier, kinship, groups, status, sides,
//! law, muster, command and the genesis home (specs s04, s04b; w1 3.18, 3.22-3.24).
//!
//! Layout: 'civ' (knowledge tree, chronicle, tech tier) -> 'geo' (settlement sites, provinces, roads)
//! -> 'hist' (yearly province-level state history, the primary political simulator) -> 'polity' (the
//! s04 B.3-B.4 state model grafted onto the history: economy, diplomacy, rulers) -> 'world' (the B.5 query
//! facade) -> 'engine'
//! (the 'Society' port: maps, places, trips, genesis home). The scene-scale rules ('kin', 'groups',
//! 'status', 'sides', 'law', 'muster', 'command', 'engagement', 'address', 'scene') are pure functions.
#![forbid(unsafe_code)]
// NaN-rejecting '!(x > 0.0)' checks, table constructors and small tuple types are deliberate.
#![allow(
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::neg_cmp_op_on_partial_ord,
    clippy::needless_range_loop
)]

pub mod address;
pub mod alloc;
pub mod card;
pub mod carriage;
pub mod civ;
pub mod coexist;
pub mod command;
pub mod culture;
pub mod engagement;
pub mod engine;
pub mod geo;
pub mod groups;
pub mod hist;
pub mod household;
pub mod kin;
pub mod law;
pub mod muster;
pub mod people;
pub mod plague;
pub mod polity;
pub mod power;
pub mod rngx;
pub mod scene;
pub mod sides;
pub mod status;
pub mod surface;
pub mod tales;
pub mod tech;
pub mod village;
pub mod world;

pub use civ::{Civ, CivMode, CivWorld};
pub use engine::{polity_seed, MapLore, SocietyEngine, SocietyError, StateLore};
pub use geo::PolityGeo;
pub use hist::{Hist, HistInput};
pub use polity::{PolitySim, SimConfig};
pub use surface::Surface;
pub use world::{PlaceRef, PolityError, PolityWorld};

use we_core::id::WorldSeed;
use we_core::rng::{Domain, Stream};

pub const DOM_SEED: Domain = Domain("society.seed");
pub const DOM_SITE: Domain = Domain("society.site");
pub const DOM_CULTURE: Domain = Domain("society.culture");
pub const DOM_HIST: Domain = Domain("society.hist");
pub const DOM_POLITY: Domain = Domain("society.polity");
pub const DOM_CIV: Domain = Domain("society.civ");
pub const DOM_CIV_STEP: Domain = Domain("society.civ.tech-step");
pub const DOM_MUSTER: Domain = Domain("society.muster");
pub const DOM_ORDER: Domain = Domain("society.order");
pub const DOM_HOME: Domain = Domain("society.home");
pub const DOM_PLACE: Domain = Domain("society.place");
pub const DOM_LAW: Domain = Domain("society.law");

/// Every RNG domain of this crate (unique across the workspace by the "society." prefix). The names are part
/// of the save format: ARCHITECTURE.md 10.2 says which format number rises when one is added, renamed or dropped.
pub const DOMAINS: &[Domain] = &[
    DOM_SEED,
    DOM_SITE,
    DOM_CULTURE,
    DOM_HIST,
    DOM_POLITY,
    DOM_CIV,
    DOM_CIV_STEP,
    DOM_MUSTER,
    DOM_ORDER,
    DOM_HOME,
    DOM_PLACE,
    DOM_LAW,
];
/// Event kinds this crate defines, with their audiences (ARCHITECTURE.md 11 item 10). It emits none of its own (we-sim logs polity rows).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];

/// The stream of a domain for a world seed.
pub fn stream(seed: u64, domain: Domain) -> Stream {
    Stream::root(WorldSeed(seed)).domain(domain)
}

/// The names crate's sex of a contract sex (the two crates share a wave, so neither can implement
/// `From` for the other; requests/we-society.md 5).
pub fn names_sex(s: we_contracts::scales::Sex) -> we_names::Sex {
    match s {
        we_contracts::scales::Sex::Female => we_names::Sex::F,
        we_contracts::scales::Sex::Male => we_names::Sex::M,
    }
}

/// The contract sex of a names crate sex.
pub fn contract_sex(s: we_names::Sex) -> we_contracts::scales::Sex {
    match s {
        we_names::Sex::F => we_contracts::scales::Sex::Female,
        we_names::Sex::M => we_contracts::scales::Sex::Male,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn domains_are_unique_and_prefixed() {
        let mut names: Vec<&str> = super::DOMAINS.iter().map(|d| d.0).collect();
        assert!(names.iter().all(|n| n.starts_with("society.")));
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), super::DOMAINS.len());
    }
}
