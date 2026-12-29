//! we-cosmos: the address tree of the cosmos, the planet service, life, and the assembly of one
//! consistent planet model (ARCHITECTURE.md 3 row 8; s02 2.6, 3.5, 3.8, 3.9; s03 life half).
//!
//! * [`address`]: implicit address tree, fixed-point `i128` positions, `PlanetId` = hash of the
//!   full path.
//! * [`habitat`]: life windows from far cards.
//! * [`chain`]: the physical chain of a planet: host star (`we_astro::stars`) -> orbits, moons
//!   and spin -> `we_sky::build_system` judges moons and day -> planet overrides.
//! * [`service`]: far cards, the LRU planet cache, the cheap life filter, `PlanetConditions`;
//!   the `PlanetCosmos` and `PlanetHandle` ports.
//! * [`life`]: minds per epoch, species, biosphere, bodies by age, capability gates; the `Life`
//!   port. Sees a planet only through `PlanetConditions`.
//! * [`assembly`]: `PlanetModel` = host star, orbit system, planet, sky system, calendar and
//!   weather engine, with fingerprints for the audit log.
//!
//! The Wanderer, hidden world laws, trajectory and star tube of s02 (2.5, 3.4, 3.6, 3.7) are book
//! canon and are dropped (DECISIONS.md 2: no feature flag).
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![allow(clippy::too_many_arguments)]

pub mod address;
pub mod assembly;
pub mod chain;
pub mod error;
pub mod habitat;
pub mod life;
pub mod service;

pub use address::{
    distance_ly, fanout, first_path, planet_id, position, stars_within, validate, CosmicPos, Level,
    Path,
};
pub use assembly::{
    assemble, CataclysmPlanet, ModelFingerprints, PlanetMaterialized, PlanetModel, KIND_AUDIENCES,
};
pub use chain::{system_star, ChartFailure, Origin, Resolved, SystemStar};
pub use error::{CosmosError, CosmosResult};
pub use habitat::{life_span, life_span_with, HabitatOptions, LifeSpan};
pub use life::{LifeService, Species};
pub use service::{CosmosConfig, PlanetCosmosService, SurfaceHandle};

use we_core::rng::Domain;

/// RNG domains of this crate (`"cosmos.<purpose>"`, ARCHITECTURE.md 5.3).
pub const DOMAINS: &[Domain] = &[
    address::FANOUT_DOMAIN,
    address::GALAXY_DOMAIN,
    address::STAR_MAP_DOMAIN,
    address::STAR_CELL_DOMAIN,
    address::POS_DOMAIN,
    address::PLANET_ID_DOMAIN,
    address::FIRST_WORLD_DOMAIN,
    habitat::LIFE_START_DOMAIN,
    habitat::MINDS_START_DOMAIN,
    chain::SYSTEM_STAR_DOMAIN,
    chain::SKY_DOMAIN,
    chain::CHART_DOMAIN,
    assembly::WEATHER_DOMAIN,
    life::species::LIFE_WORLD_DOMAIN,
    life::species::LIFE_MIND_DOMAIN,
    life::species::LIFE_COUNT_DOMAIN,
    life::species::LIFE_PLAN_DOMAIN,
    life::species::HUMAN_PLACE_DOMAIN,
    life::species::KIND_DOMAIN,
    life::species::KIND_NAME_DOMAIN,
    life::species::SPECIES_ID_DOMAIN,
    life::species::YOUNG_BODY_DOMAIN,
];

#[cfg(test)]
mod tests {
    #[test]
    fn domains_and_kinds_are_unique() {
        let all = [
            super::DOMAINS,
            we_core::DOMAINS,
            we_astro::DOMAINS,
            we_sky::DOMAINS,
            we_planet::DOMAINS,
            we_contracts::DOMAINS,
        ];
        assert_eq!(we_core::rng::assert_unique_domains(&all), Ok(()));
        assert!(super::DOMAINS.iter().all(|d| d.0.starts_with("cosmos.")));
        assert_eq!(
            we_core::event::check_kinds(&[
                super::KIND_AUDIENCES,
                we_core::event::KIND_AUDIENCES,
                we_astro::KIND_AUDIENCES
            ]),
            Ok(())
        );
        assert!(super::KIND_AUDIENCES
            .iter()
            .all(|(k, _)| k.starts_with("cosmos.")));
    }
}
