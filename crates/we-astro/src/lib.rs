//! we-astro: the deterministic sky clockwork of the world engine (ARCHITECTURE.md 3, wave 1).
//!
//! * [`stars`] (spec p1): the beginning, the matter of galaxies, stellar evolution, pairs of stars
//!   and the host star.
//! * [`orbits`] (spec p2): Kepler elements, secular theory and Milankovitch forcing, the system
//!   generator (which takes its star from `stars`), moons and spin, small bodies, encounters,
//!   collisions, impact rates and an optional feature-gated N-body integrator.
//!
//! Layer-1 physics crate: plain numeric inputs, no `we-contracts`. Every query is a pure function
//! of (world stream, key, time); every random draw goes through `we_core::rng` keyed streams.
#![forbid(unsafe_code)]
// `!(x > 0.0)` is deliberate: it also rejects NaN. Index loops mirror the published formulas.
#![allow(
    clippy::neg_cmp_op_on_partial_ord,
    clippy::needless_range_loop,
    clippy::too_many_arguments
)]

pub mod error;
pub mod orbits;
pub mod stars;
pub mod util;

pub use error::{AstroError, AstroResult};

/// RNG domains of this crate (`"astro.<purpose>"`, ARCHITECTURE.md 5.3).
pub mod domains {
    use we_core::rng::Domain;
    pub const STARS_HOST: Domain = Domain("astro.stars.host");
    pub const STARS_PARTNER: Domain = Domain("astro.stars.partner");
    pub const ORBITS_SYSTEM: Domain = Domain("astro.orbits.system");
    pub const ORBITS_PLANET: Domain = Domain("astro.orbits.planet");
    pub const ORBITS_MOONS: Domain = Domain("astro.orbits.moons");
    pub const ORBITS_SPIN: Domain = Domain("astro.orbits.spin");
    pub const ORBITS_SMALL: Domain = Domain("astro.orbits.small_body");
    pub const ORBITS_IMPACT_MOON: Domain = Domain("astro.orbits.impact_moon");
    pub const ORBITS_IMPACTS: Domain = Domain("astro.orbits.impacts");
    pub const ORBITS_EVENT_ID: Domain = Domain("astro.orbits.event_id");
    pub const ORBITS_SOLAR: Domain = Domain("astro.orbits.solar");
    pub const ORBITS_BODY_ID: Domain = Domain("astro.orbits.body_id");
}

/// Every RNG domain of the crate (checked for global uniqueness by the workspace test).
pub const DOMAINS: &[we_core::rng::Domain] = &[
    domains::STARS_HOST,
    domains::STARS_PARTNER,
    domains::ORBITS_SYSTEM,
    domains::ORBITS_PLANET,
    domains::ORBITS_MOONS,
    domains::ORBITS_SPIN,
    domains::ORBITS_SMALL,
    domains::ORBITS_IMPACT_MOON,
    domains::ORBITS_IMPACTS,
    domains::ORBITS_EVENT_ID,
    domains::ORBITS_SOLAR,
    domains::ORBITS_BODY_ID,
];

#[cfg(test)]
mod tests {
    #[test]
    fn domains_unique() {
        assert_eq!(
            we_core::rng::assert_unique_domains(&[super::DOMAINS, we_core::DOMAINS]),
            Ok(())
        );
        assert!(super::DOMAINS.iter().all(|d| d.0.starts_with("astro.")));
    }
}
