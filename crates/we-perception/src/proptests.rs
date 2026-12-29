//! Property tests (proptest) for the invariants of s08 6: monotone physics, and the sealed port (forgotten reads like never known).

use crate::knowledge::ledger::{at_years, Learn, Ledger};
use crate::knowledge::port::PortVerdict;
use crate::knowledge::value::Value;
use crate::senses::light::{combine_visibility, sight_level, visibility_contrast};
use crate::senses::sound::{energy_sum, level_at};
use proptest::prelude::*;
use we_contracts::keys::FactId;
use we_core::id::{ActorId, PersonId, WorldSeed};

fn a(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 96, ..ProptestConfig::default() })]

    /// Farther never looks better (Johnson criteria are monotone in visual angle).
    #[test]
    fn sight_is_monotone_in_distance(d in 0.1f64..5000.0, k in 1.0f64..10.0, size in 0.05f64..5.0, lux_exp in -3.0f64..4.5, moving: bool, face: bool) {
        let lux = we_core::math::powf(10.0, lux_exp);
        prop_assert!(sight_level(d * k, size, lux, 1.0, 1.0, moving, face) <= sight_level(d, size, lux, 1.0, 1.0, moving, face));
    }

    /// Sound falls with distance; energy sum lies between the loudest and loudest + 10 log10 n.
    #[test]
    fn sound_monotone_and_energy_bounded(db in 0.0f64..130.0, d in 1.0f64..5000.0, k in 1.0f64..10.0, air in 0.0f64..0.1, xs in prop::collection::vec(0.0f64..120.0, 1..8)) {
        prop_assert!(level_at(db, d * k, 0.0, air) <= level_at(db, d, 0.0, air) + 1e-9);
        let m = xs.iter().cloned().fold(f64::MIN, f64::max);
        let s = energy_sum(&xs);
        prop_assert!(s >= m - 1e-9);
        prop_assert!(s <= m + 10.0 * we_core::math::log10(xs.len() as f64) + 1e-9);
    }

    /// Fog and precipitation combine to less than either; contrast stays in [0, 1] and falls with distance.
    #[test]
    fn visibility_combines(v1 in proptest::option::of(1.0f64..1e5), v2 in proptest::option::of(1.0f64..1e5), d in 0.0f64..1e4) {
        let v = combine_visibility(v1, v2);
        prop_assert_eq!(v.is_none(), v1.is_none() && v2.is_none());
        if let Some(v) = v {
            for x in [v1, v2].into_iter().flatten() {
                prop_assert!(v <= x * (1.0 + 1e-12));
            }
        }
        let c = visibility_contrast(d, v);
        prop_assert!((0.0..=1.0).contains(&c));
        prop_assert!(visibility_contrast(d + 10.0, v) <= c);
    }

    /// The sealed port: a learned fact is either held (Ok / ValueDiffers) or reads exactly like a fact
    /// never known; snapshot round-trips and identical histories give identical ports.
    #[test]
    fn port_forgotten_reads_as_never_known(
        facts in prop::collection::vec((0u8..12, 0.0f64..1.0, 0.05f64..1.0, 0.0f64..3.0), 1..10),
        seed in 0u64..1000,
        later in 0.0f64..60.0,
    ) {
        let build = || {
            let mut l = Ledger::new(WorldSeed(seed));
            for (k, imp, conf, t) in &facts {
                let f = FactId::new(format!("p.f{k}")).unwrap();
                l.learn(a(1), Learn::new(f, Value::Int(*k as i64), at_years(*t)).with_imp(*imp).with_conf(*conf)).unwrap();
            }
            l
        };
        let l = build();
        let t = at_years(3.0 + later);
        let port = l.port(a(1), t);
        prop_assert_eq!(&port, &build().port(a(1), t));
        let back = Ledger::from_snapshot(serde_json::from_str(&serde_json::to_string(&l.to_snapshot()).unwrap()).unwrap()).unwrap();
        prop_assert_eq!(&port, &back.port(a(1), t));
        let never = port.can_assert("p.never", None);
        prop_assert_eq!(&never, &PortVerdict::Unknown);
        let held = port.view(200);
        for (k, ..) in &facts {
            let key = format!("p.f{k}");
            let v = port.can_assert(&key, None);
            let in_view = held.items.iter().any(|i| i.fact.as_str() == key);
            if in_view {
                prop_assert_eq!(v, PortVerdict::Ok);
            } else {
                prop_assert_eq!(v, never.clone());
            }
        }
        // another agent never learned anything: every key reads Unknown
        let other = l.port(a(2), t);
        prop_assert!(other.is_empty());
    }
}
