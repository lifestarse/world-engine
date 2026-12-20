//! Property tests: determinism and invariance laws of the foundation.

#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use we_core::canon::{from_json_bytes, to_canon_bytes, Fingerprint};
use we_core::id::{PersonId, WorldSeed};
use we_core::rng::Stream;
use we_core::sched::boundaries;
use we_core::store::Table;
use we_core::time::{DayClock, Instant, Span};

proptest! {
    #[test]
    fn instant_add_since_inverse(m in -1_000_000_000_000i64..1_000_000_000_000, ms in 0u16..60_000, d in -1_000_000_000_000i64..1_000_000_000_000) {
        let a = Instant::new(m, ms).unwrap();
        let b = a.checked_add(Span(d)).unwrap();
        prop_assert_eq!(b.since(a), Span(d));
        prop_assert_eq!(b.checked_add(Span(-d)).unwrap(), a);
        prop_assert_eq!(d >= 0, b >= a);
        prop_assert!(b.ms_in_minute() < 60_000);
    }

    #[test]
    fn boundaries_do_not_depend_on_splits(origin in -10_000i64..10_000, step in 1i64..5_000, cuts in proptest::collection::vec(0i64..100_000, 0..6)) {
        let o = Instant::at_minute(origin);
        let st = Span::minutes(step);
        let mut pts = cuts.clone();
        pts.push(0);
        pts.push(100_000);
        pts.sort();
        let whole: Vec<_> = boundaries(o, st, Instant::at_minute(0), Instant::at_minute(100_000)).collect();
        let mut parts = Vec::new();
        for w in pts.windows(2) {
            parts.extend(boundaries(o, st, Instant::at_minute(w[0]), Instant::at_minute(w[1])));
        }
        prop_assert_eq!(whole, parts);
    }

    #[test]
    fn local_days_do_not_depend_on_splits(day_ms in 3_600_000i64..200_000_000, lon in -180.0f64..180.0, cut in 1i64..50_000) {
        let c = DayClock::new(Instant::ZERO, Span(day_ms), lon).unwrap();
        let whole: Vec<_> = c.days_between(Instant::ZERO, Instant::at_minute(50_000)).collect();
        let mut parts: Vec<_> = c.days_between(Instant::ZERO, Instant::at_minute(cut)).collect();
        parts.extend(c.days_between(Instant::at_minute(cut), Instant::at_minute(50_000)));
        prop_assert_eq!(whole, parts);
    }

    #[test]
    fn unit_draws_in_range_and_keyed(seed in any::<u64>(), k in any::<u64>(), n in 1u64..1_000_000) {
        let s = Stream::root(WorldSeed(seed));
        let u = s.unit(k);
        prop_assert!((0.0..1.0).contains(&u));
        let o = s.unit_open(k);
        prop_assert!(o > 0.0 && o < 1.0);
        prop_assert!(s.below(k, n) < n);
        prop_assert_eq!(s.below(k, n), s.below(k, n));
        prop_assert!(s.normal(k).is_finite());
    }

    #[test]
    fn canonical_round_trip(xs in proptest::collection::vec((any::<u64>(), -1e300f64..1e300, ".{0,12}"), 0..20)) {
        let t: Table<PersonId, (f64, String)> = xs.iter().map(|(k, f, s)| (PersonId(*k), (*f, s.clone()))).collect();
        let b = to_canon_bytes(&t).unwrap();
        let back: Table<PersonId, (f64, String)> = from_json_bytes(&b).unwrap();
        prop_assert_eq!(to_canon_bytes(&back).unwrap(), b);
        prop_assert_eq!(back.fingerprint(), t.fingerprint());
    }

    #[test]
    fn shuffle_is_a_permutation(seed in any::<u64>(), n in 0usize..200) {
        let mut q = Stream::root(WorldSeed(seed)).seq();
        let mut v: Vec<usize> = (0..n).collect();
        q.shuffle(&mut v);
        v.sort();
        prop_assert_eq!(v, (0..n).collect::<Vec<_>>());
    }
}
