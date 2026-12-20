//! Property tests over the contract grammars and invariants.

use crate::effect::{effects_errors, net_flows, Effect, Party};
use crate::items::{fmt_g, ItemAt};
use crate::keys::*;
use crate::scales::*;
use proptest::prelude::*;
use we_core::geo::Xy;
use we_core::units::Money;

proptest! {
    #[test]
    fn fmt_g_round_trips_to_six_digits(x in -1.0e9f64..1.0e9) {
        let s = fmt_g(x);
        let back: f64 = s.parse().unwrap();
        let tol = x.abs() * 1e-5 + 1e-300;
        prop_assert!((back - x).abs() <= tol.max(5e-6 * x.abs().max(1.0)), "{x} -> {s}");
    }

    #[test]
    fn item_at_round_trip(place in 0u64..1_000_000, x in -500.0f64..500.0, y in -500.0f64..500.0, slot in 0usize..2) {
        let at = ItemAt::Place { slot: PlaceSlot::ALL[slot], holder: PlaceId(place), pos: Some(Xy::new(x, y)) };
        let back: ItemAt = at.to_string().parse().unwrap();
        match back {
            ItemAt::Place { slot: s, holder, pos: Some(p) } => {
                prop_assert_eq!(s, PlaceSlot::ALL[slot]);
                prop_assert_eq!(holder, PlaceId(place));
                prop_assert!((p.x - x).abs() <= 1e-3 && (p.y - y).abs() <= 1e-3);
            }
            other => prop_assert!(false, "{:?}", other),
        }
    }

    #[test]
    fn transfers_always_conserve(flows in proptest::collection::vec((0u64..5, 0u64..5, 1i64..1000), 0..20)) {
        let fx: Vec<Effect> = flows
            .iter()
            .filter(|(a, b, _)| a != b)
            .map(|(a, b, m)| Effect::Money { from: Party::Person(PersonId(*a)), to: Party::Person(PersonId(*b)), amount: Money(*m) })
            .collect();
        prop_assert!(effects_errors(&fx).is_empty());
        let total: i64 = net_flows(&fx).values().map(|m| m.0).sum();
        prop_assert_eq!(total, 0);
    }

    #[test]
    fn scale_keys_round_trip(i in 0usize..8) {
        let c = MoveClass::ALL[i % MoveClass::ALL.len()];
        prop_assert_eq!(MoveClass::from_key(c.key()), Some(c));
        let j = serde_json::to_string(&c).unwrap();
        prop_assert_eq!(serde_json::from_str::<MoveClass>(&j).unwrap(), c);
    }
}
