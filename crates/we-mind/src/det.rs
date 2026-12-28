//! Deterministic keyed draws (s07 3.0). One function family over the we-core keyed stream replaces the
//! four SHA-256 conventions of the Python (fixes s07 7.16: typed keys only, no type-name hashing).
//!
//! `det_u64(seed, domain, parts)` = `Stream::root(seed).domain(domain).u64(parts)`; `det_unit` is the
//! open-interval variant, strictly inside (0, 1), as the spec asks for `(u + 0.5) / 2^64`.

use we_core::id::WorldSeed;
use we_core::rng::{Domain, KeyPart, Stream};

/// Traits: Big Five factors and own trait parts.
pub const D_TRAITS: Domain = Domain("mind.traits");
/// Skill template levels and tenure novices.
pub const D_SKILL: Domain = Domain("mind.skill");
/// Temperament (mood baseline).
pub const D_TEMPER: Domain = Domain("mind.temper");
/// Tie-break of the utility choice.
pub const D_CHOOSE: Domain = Domain("mind.choose");
/// The week offset of a settlement calendar (one calendar for choice and law, fixes s07 7.1).
pub const D_WEEK: Domain = Domain("mind.week");
/// Shift start choice.
pub const D_SHIFT: Domain = Domain("mind.shift");
/// Starting economy (occupation pick, income spread, renting).
pub const D_JOB: Domain = Domain("mind.job");
/// Literacy draw.
pub const D_LITERACY: Domain = Domain("mind.literacy");
/// Needs-to-goals planner tie-breaks.
pub const D_PLAN: Domain = Domain("mind.plan");
/// Market day factor of prices.
pub const D_PRICE: Domain = Domain("mind.price");
/// Whether two people who bear each other a grudge quarrel in an hour together.
pub const D_QUARREL: Domain = Domain("mind.quarrel");

/// All RNG domains of this crate.
pub const DOMAINS: &[Domain] = &[
    D_TRAITS, D_SKILL, D_TEMPER, D_CHOOSE, D_WEEK, D_SHIFT, D_JOB, D_LITERACY, D_PLAN, D_PRICE,
    D_QUARREL,
];

/// Keyed 64-bit draw.
pub fn det_u64(seed: WorldSeed, domain: Domain, parts: impl KeyPart) -> u64 {
    Stream::root(seed).domain(domain).u64(parts)
}

/// Keyed uniform strictly inside (0, 1).
pub fn det_unit(seed: WorldSeed, domain: Domain, parts: impl KeyPart) -> f64 {
    Stream::root(seed).domain(domain).unit_open(parts)
}

/// Keyed integer in `lo..=hi` (`lo + u % (hi - lo + 1)`, the spec's "hash % span" pick).
pub fn det_range(seed: WorldSeed, domain: Domain, parts: impl KeyPart, lo: i64, hi: i64) -> i64 {
    if hi <= lo {
        return lo;
    }
    let span = (hi - lo + 1) as u64;
    lo + (det_u64(seed, domain, parts) % span) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_separated() {
        let s = WorldSeed(7);
        assert_eq!(
            det_u64(s, D_SKILL, (1u64, "x")),
            det_u64(s, D_SKILL, (1u64, "x"))
        );
        assert_ne!(
            det_u64(s, D_SKILL, (1u64, "x")),
            det_u64(s, D_TRAITS, (1u64, "x"))
        );
        assert_ne!(
            det_u64(s, D_SKILL, 1u64),
            det_u64(WorldSeed(8), D_SKILL, 1u64)
        );
        for i in 0..200u64 {
            let u = det_unit(s, D_PLAN, i);
            assert!(u > 0.0 && u < 1.0);
            let r = det_range(s, D_PLAN, i, 30, 70);
            assert!((30..=70).contains(&r));
        }
    }

    #[test]
    fn unique_domains() {
        assert!(we_core::rng::assert_unique_domains(&[
            DOMAINS,
            we_core::DOMAINS,
            we_checks::DOMAINS
        ])
        .is_ok());
    }
}
