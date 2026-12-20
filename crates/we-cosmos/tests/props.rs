//! Property tests of the address tree, the life windows and the service (s02 section 6 invariants).
#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use we_core::id::WorldSeed;
use we_cosmos::address::{self, distance_ly, fanout, first_path, path_from_i64, path_to_i64, planet_id, position, validate};
use we_cosmos::{CosmosConfig, PlanetCosmosService};

fn system(seed: u64, a: u64, b: u64, c: u64, d: u64) -> [u64; 4] {
    let _ = seed;
    [a % address::SUPERCLUSTERS, b % address::CLUSTERS, c % address::GALAXIES, d % address::STARS]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, ..ProptestConfig::default() })]

    #[test]
    fn fanout_bounds_and_validation(seed in any::<u64>(), a in any::<u64>(), b in any::<u64>(), c in any::<u64>(), d in any::<u64>(), p in any::<u64>()) {
        let seed = WorldSeed(seed);
        let sys = system(seed.0, a, b, c, d);
        let n = fanout(seed, &sys);
        prop_assert!((address::PLANETS_RANGE.0..=address::PLANETS_RANGE.1).contains(&n));
        prop_assert_eq!(n, fanout(seed, &sys));
        let ok = [sys[0], sys[1], sys[2], sys[3], p % n];
        prop_assert!(validate(seed, &ok).is_ok());
        let bad = [sys[0], sys[1], sys[2], sys[3], n + p % 1000];
        prop_assert!(validate(seed, &bad).is_err());
        prop_assert!(validate(seed, &[0u64; 10]).is_err());
    }

    #[test]
    fn signed_paths_round_trip(a in 0i64..i64::MAX, b in 0i64..i64::MAX, c in 0i64..i64::MAX, d in 0i64..i64::MAX, e in 0i64..i64::MAX, neg in i64::MIN..0) {
        let p = [a, b, c, d, e];
        prop_assert_eq!(path_to_i64(path_from_i64(p).unwrap()), p);
        prop_assert!(path_from_i64([a, b, neg, d, e]).is_err());
    }

    #[test]
    fn planet_ids_are_pure_and_path_sensitive(seed in any::<u64>(), a in any::<u64>(), d in any::<u64>(), p in 0u64..12) {
        let seed = WorldSeed(seed);
        let sys = system(seed.0, a, 3, 5, d);
        let path = [sys[0], sys[1], sys[2], sys[3], p];
        let id = planet_id(seed, &path);
        prop_assert_eq!(id, planet_id(seed, &path));
        let mut other = path;
        other[4] = (p + 1) % 12;
        prop_assert_ne!(id, planet_id(seed, &other));
        prop_assert_ne!(id, planet_id(WorldSeed(seed.0 ^ 1), &path));
        prop_assert!(id.0 < (1u64 << 63));
    }

    #[test]
    fn distances_are_a_metric(seed in any::<u64>(), a in any::<u64>(), d1 in any::<u64>(), d2 in any::<u64>(), d3 in any::<u64>()) {
        let seed = WorldSeed(seed);
        let x = system(seed.0, a, 1, 2, d1);
        let y = system(seed.0, a, 1, 2, d2);
        let z = system(seed.0, a, 1, 2, d3);
        prop_assert_eq!(distance_ly(seed, &x, &x), 0.0);
        let (xy, yx) = (distance_ly(seed, &x, &y), distance_ly(seed, &y, &x));
        prop_assert!((xy - yx).abs() <= 1e-9 * xy.max(1.0));
        let (yz, xz) = (distance_ly(seed, &y, &z), distance_ly(seed, &x, &z));
        prop_assert!(xz <= xy + yz + 1e-6, "{} > {} + {}", xz, xy, yz);
        // Stars of one galaxy lie inside it.
        prop_assert!(xy <= 2.0 * 3f64.sqrt() * address::GALAXY_HALF_LY + 1.0);
        prop_assert_eq!(position(seed, &x), position(seed, &x));
    }

    #[test]
    fn first_paths_are_valid(seed in any::<u64>()) {
        let seed = WorldSeed(seed);
        let p = first_path(seed);
        prop_assert!(validate(seed, &p).is_ok());
        prop_assert_eq!(p, first_path(seed));
    }
}

proptest! {
    // Planet descriptions are costly: few cases.
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    #[test]
    fn life_windows_are_ordered(seed in 0u64..1_000_000, d in any::<u64>(), p in 0u64..12) {
        let s = PlanetCosmosService::new(CosmosConfig { subdiv: 2, planet_cache: 2, card_cache: 64, ..CosmosConfig::default() }).unwrap();
        let seed = WorldSeed(seed);
        let sys = system(seed.0, d, d >> 7, d >> 13, d >> 3);
        let n = fanout(seed, &sys);
        let r = s.try_planet_ref(seed, path_to_i64([sys[0], sys[1], sys[2], sys[3], p % n])).unwrap();
        let w = s.life_span(&r).unwrap();
        prop_assert!(w.born < w.snapshot);
        if let Some(b) = w.biosphere_from {
            prop_assert!(b >= w.born);
            if let Some(m) = w.minds_from { prop_assert!(m >= b); }
            if let Some(u) = w.life_until { prop_assert!(u >= b); }
        } else {
            prop_assert!(w.minds_from.is_none());
        }
        // The cheap filter never denies a planet whose conditions carry life.
        let c = s.try_conditions(&r).unwrap();
        if c.has_life { prop_assert!(s.try_may_host(&r).unwrap()); }
        prop_assert_eq!(s.far(&r).unwrap(), s.far(&r).unwrap());
    }
}
