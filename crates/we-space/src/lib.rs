//! we-space: places, routes, whereabouts, arenas, crowds and items (s09 2.1-2.6, 3.0, 3.1, 3.4-3.15, 3.18).
//!
//! Everything in s09 that the architecture does not give to `we-environ` (ARCHITECTURE.md section 3 and
//! critic C3): the settlement place graph with derived ids, doors and their physics, routing and trips,
//! the whereabouts registry, public places and transport, residents by natural key, the arena geometry of
//! a scene, formations, pursuit, crowds, zones, the place perception filter and the item registry.
//!
//! All functions are pure over explicit state plus `&mut` for mutation; all randomness goes through
//! keyed `we_core::rng::Stream` draws in the domains listed in [`DOMAINS`]; no map with hash order is
//! used anywhere.
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![allow(clippy::too_many_arguments)]

pub mod arena;
pub mod crowd;
pub mod doors;
pub mod error;
pub mod events;
pub mod formation;
pub mod graph;
pub mod ids;
pub mod items;
pub mod plots;
pub mod public;
pub mod pursuit;
pub mod residents;
pub mod route;
pub mod spatial;
pub mod transport;
pub mod view;
pub mod whereabouts;
pub mod zones;

pub use error::{SpaceError, SpaceResult};

/// Shared constants of s09 3.0, owned by `we-environ` (grid, cell codes, settlement kinds) and `we-checks`
/// (anthropometry), re-exported here (critic C3).
pub mod consts {
    pub use we_environ::consts::*;
    /// Fist reach, m (p6 combat WEAPONS).
    pub const FIST_REACH_M: f64 = 0.7;
    /// Step length of the default adult, m = 0.415 x 1.71 = 0.70965 (Hunter et al.).
    pub const STEP_M: f64 = 0.415 * anthro::ADULT_HEIGHT_M;
    /// World clock step, min (MIN_STEP_MIN).
    pub const MIN_STEP_MIN: i64 = 1;
    /// Body radius of the default adult, m (0.221445).
    pub fn adult_radius_m() -> f64 {
        anthro::body_radius_m(anthro::ADULT_HEIGHT_M)
    }
}

/// RNG domains this crate draws from (ARCHITECTURE.md 5.3).
pub const DOMAINS: &[we_core::rng::Domain] = &[
    ids::DOMAIN_PICK,
    ids::DOMAIN_DOOR,
    ids::DOMAIN_PLACE,
    crowd::DOMAIN_CROWD,
    residents::DOMAIN_RESIDENTS,
];

/// Event kinds owned by this crate.
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = events::KINDS;

#[cfg(test)]
mod props {
    use crate::arena::{angle_diff, norm_deg};
    use crate::view::dist_band;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn angles_stay_in_range(a in -1e6f64..1e6, b in -1e6f64..1e6) {
            let n = norm_deg(a);
            prop_assert!((0.0..360.0).contains(&n));
            let d = angle_diff(a, b);
            prop_assert!(d > -180.0 - 1e-9 && d <= 180.0 + 1e-9);
        }

        #[test]
        fn bands_are_monotone(x in 0.0f64..100.0, dx in 0.0f64..10.0) {
            prop_assert!(dist_band(x) <= dist_band(x + dx));
        }

        /// s09 I6 (section 8 property test): random moves never leave bounds, never end inside an
        /// obstacle grown by the body radius, never end overlapping another body.
        #[test]
        fn moves_respect_i6(steps in proptest::collection::vec((1u64..=9, 0.0f64..20.0, 0.0f64..20.0, 0.0f64..6.0), 1..25)) {
            use crate::arena::{move_actor, radius_of, dist_xy, MoveGoal, Heights};
            use crate::consts::EPS;
            use we_contracts::arena::{Pos, Rect};
            use we_core::geo::Xy;
            let mut a = crate::arena::tests::arena((0..9u64).map(|i| (crate::arena::tests::p(i + 1), Pos::at(2.0 + 7.0 * (i % 3) as f64, 2.0 + 7.0 * (i / 3) as f64))).collect());
            a.obstacles.push(Rect::new(4.5, 4.5, 6.5, 6.5));
            let h = Heights::new();
            for (who, x, y, m) in steps {
                let id = crate::arena::tests::p(who);
                move_actor(&mut a, id, m, &MoveGoal::To(Xy::new(x, y)), false, &h);
                let r = radius_of(&h, id);
                let me = a.pos(id).unwrap().xy();
                prop_assert!(crate::arena::in_bounds(&a, me));
                prop_assert!(!crate::arena::blocked(&a, me, r - 1e-6));
                for (o, q) in &a.actors {
                    if *o != id {
                        prop_assert!(dist_xy(me, q.xy()) >= r + radius_of(&h, *o) - EPS - 1e-9);
                    }
                }
            }
        }

        /// The spatial index agrees with a brute-force neighbour scan.
        #[test]
        fn index_matches_scan(pts in proptest::collection::vec((-30.0f64..30.0, -30.0f64..30.0), 1..60), r in 0.0f64..8.0) {
            use crate::spatial::SpatialIndex;
            use we_contracts::arena::Pos;
            let a = crate::arena::tests::arena(pts.iter().enumerate().map(|(i, (x, y))| (crate::arena::tests::p(i as u64 + 1), Pos::at(*x, *y))).collect());
            let idx = SpatialIndex::build(&a);
            for (id, p) in &a.actors {
                let mut brute: Vec<_> = a.actors.iter().filter(|(o, _)| o != id).map(|(o, q)| (*o, crate::arena::dist_xy(p.xy(), q.xy()))).filter(|(_, d)| *d <= r + crate::consts::EPS).collect();
                brute.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
                prop_assert_eq!(crate::spatial::within_indexed(&idx, &a, *id, r), brute);
            }
        }

        #[test]
        fn wait_is_bounded(now in -100_000i64..100_000) {
            let w = crate::transport::wait_minutes_with(15, 300, 1380, now, 1440);
            prop_assert!(w <= 1440);
        }
    }
}
