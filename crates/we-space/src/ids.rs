//! Derived ids and keyed picks (ARCHITECTURE.md 5.1, 5.3; critic C9).
//!
//! Places of a site are derived from their natural key (the dotted s09 key such as `"street.home"` or
//! `"bld.s12.h7.f3.hall"`) with the ledger formula (`ledger_formula_id`, kind Address), so a place keeps
//! its id however the graph is re-generated and the ledger can promote it. Doors are derived in their own
//! domain. The Python `jobs.h` SHA-256 picks become keyed draws of `root.domain("space.pick")`.

use we_contracts::keys::DoorId;
use we_core::id::{derive_id, PlaceId, PlanetId, SiteId, WorldSeed};
use we_core::ledger::{ledger_formula_id, EntityKind, Natural};
use we_core::rng::{Domain, KeyPart, Stream};

/// Keyed choices that replace Python `jobs.h` (critic C9).
pub const DOMAIN_PICK: Domain = Domain("space.pick");
/// Door ids.
pub const DOMAIN_DOOR: Domain = Domain("space.door");
/// Place ids of off-ledger use (kept for symmetry; ledger formula ids are the default).
pub const DOMAIN_PLACE: Domain = Domain("space.place");

/// Derives the ids of one site.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Keyer {
    pub seed: WorldSeed,
    pub site: SiteId,
    pub planet: Option<PlanetId>,
}

impl Keyer {
    pub fn new(seed: WorldSeed, site: SiteId, planet: Option<PlanetId>) -> Keyer {
        Keyer { seed, site, planet }
    }
    pub fn root(&self) -> Stream {
        Stream::root(self.seed)
    }
    /// Natural key of a place: [cell, nth, key].
    pub fn natural(&self, key: &str) -> Natural {
        Natural::List(vec![Natural::Int(i64::from(self.site.cell.0)), Natural::Int(i64::from(self.site.nth)), Natural::Str(key.to_string())])
    }
    /// Derived place id of a natural key (ledger formula, kind Address).
    pub fn place(&self, key: &str) -> PlaceId {
        PlaceId(ledger_formula_id(self.root(), EntityKind::Address, &self.natural(key), self.planet).0)
    }
    /// Derived door id.
    pub fn door(&self, key: &str) -> DoorId {
        derive_id(self.root().domain(DOMAIN_DOOR), (self.site, key))
    }
    /// The pick stream of this site.
    pub fn pick(&self) -> Stream {
        self.root().domain(DOMAIN_PICK).sub(self.site)
    }
    /// Hash-in-range pick (s09 3.0 as amended by C9): lo + (hi - lo) unit, rounded to 0.1.
    pub fn pick_range(&self, part: impl KeyPart, lo: f64, hi: f64) -> f64 {
        pick_range(self.pick(), part, lo, hi)
    }
}

/// lo + (hi - lo) * unit rounded to 0.1 (critic C9).
pub fn pick_range(s: Stream, part: impl KeyPart, lo: f64, hi: f64) -> f64 {
    we_core::math::round_to(lo + (hi - lo) * s.unit(part), 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::CellId;

    #[test]
    fn stable_and_distinct() {
        let k = Keyer::new(WorldSeed(5), SiteId { cell: CellId(3), nth: 0 }, None);
        assert_eq!(k.place("street.home"), k.place("street.home"));
        assert_ne!(k.place("street.home"), k.place("pub.shop"));
        let k2 = Keyer::new(WorldSeed(5), SiteId { cell: CellId(3), nth: 1 }, None);
        assert_ne!(k.place("street.home"), k2.place("street.home"));
        assert!(k.place("x").0 >> 63 == 0, "derived ids have the top bit clear");
        let v = k.pick_range("x", 20.0, 30.0);
        assert!((20.0..=30.0).contains(&v));
        assert_eq!(v, k.pick_range("x", 20.0, 30.0));
    }
}
