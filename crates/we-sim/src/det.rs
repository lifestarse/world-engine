//! RNG domains of we-sim (ARCHITECTURE.md 5.3). Every draw is keyed: `root.domain(D).sub(parts)`.
use we_core::id::{PersonId, WorldSeed};
use we_core::rng::{Domain, Stream};

/// Person ids from natural keys (w1 3.16, 8.2).
pub const D_PERSON: Domain = Domain("sim.person");
/// Lifespans and ages (w1 3.4).
pub const D_LIFE: Domain = Domain("sim.life");
/// Parents, generation intervals, birthplace (w1 3.17).
pub const D_ORIGIN: Domain = Domain("sim.origin");
/// Addresses (w1 3.18).
pub const D_HOME: Domain = Domain("sim.home");
/// Guests (w1 3.16).
pub const D_GUEST: Domain = Domain("sim.guest");
/// Wild patch (s10 4.2, 4.3).
pub const D_PATCH: Domain = Domain("sim.patch");
/// Wide hazards (w1 3.28).
pub const D_WIDE: Domain = Domain("sim.wide");
/// War casualties and law draws (w1 8.10).
pub const D_LAW: Domain = Domain("sim.law");
/// Literacy and language draws (w1 3.26).
pub const D_LANG: Domain = Domain("sim.lang");

/// Births (`vital`) \[NEW\].
pub const D_VITAL: Domain = Domain("sim.vital");
/// First cases of illnesses and foul water (`illness`) \[NEW\].
pub const D_ILL: Domain = Domain("sim.illness");

/// All domains of this crate (checked for uniqueness by we-world).
pub const DOMAINS: &[Domain] = &[
    D_PERSON,
    D_LIFE,
    D_ORIGIN,
    D_HOME,
    D_GUEST,
    D_PATCH,
    D_WIDE,
    D_LAW,
    D_LANG,
    D_VITAL,
    D_ILL,
    crate::hazards::DOMAIN_PLACES,
];

/// Root stream of one domain.
pub fn stream(seed: WorldSeed, d: Domain) -> Stream {
    Stream::root(seed).domain(d)
}

/// Stable person id from a natural key (w1 8.2): "generator record wins unless a ledger identity exists".
pub fn person_id(seed: WorldSeed, natural: &str) -> PersonId {
    we_core::id::derive_id::<PersonId>(stream(seed, D_PERSON), natural)
}
