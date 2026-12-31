//! Property tests of the invariants of s07 6 (bounds, conservation, determinism).

use crate::agency::choose::{choose, urgency, AgentView};
use crate::agency::queue::default_verbs;
use crate::config::{MindConfig, MoodConfig, TieConfig};
use crate::mind::mood::{
    decay, mood_at, shift, stress_add, stress_at, MoodAnchor, StressAnchor, Temper,
};
use crate::mind::occupations::OccupationTable;
use crate::mind::skills::all_skills;
use crate::mind::MindState;
use crate::person::money::{Accounts, Wallet};
use crate::person::ties::{NoBases, TieAxis, TieBook};
use crate::person::{apply_batch, total_cash, Econ};
use proptest::prelude::*;
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, Party};
use we_core::id::{PersonId, WorldSeed};
use we_core::units::Money;

proptest! {
    #[test]
    fn mood_and_stress_bounded(p in -1000i16..=1000, a in -1000i16..=1000, dp in -5000i32..5000, da in -5000i32..5000, dt in 0i64..100_000, sv in 0i16..=1000, ds in -5000i32..5000) {
        let c = MoodConfig::default();
        let t = Temper { p: 100, a: 0 };
        let m = shift(&MoodAnchor { m: 0, p, a }, t, dt, dp, da, &c);
        prop_assert!((-1000..=1000).contains(&m.p) && (-1000..=1000).contains(&m.a));
        let (rp, ra) = mood_at(&m, t, dt + 500, &c);
        prop_assert!((-1000..=1000).contains(&rp) && (-1000..=1000).contains(&ra));
        let s = stress_add(&StressAnchor { m: 0, v: sv }, dt, ds, &c);
        prop_assert!((0..=1000).contains(&s.v));
        prop_assert!(stress_at(&s, dt + 10, &c) <= s.v);
    }

    #[test]
    fn decay_moves_toward_base(v in -1000i64..1000, base in -200i64..200, dt in 0i64..10_000) {
        let d = decay(v, base, dt, 480.0);
        prop_assert!((d - base).abs() <= (v - base).abs());
    }

    #[test]
    fn urgency_monotone(a in 0u32..5000, b in 0u32..5000, limit in 1u32..2000) {
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        prop_assert!(urgency(Some(lo), limit) <= urgency(Some(hi), limit));
        prop_assert!(urgency(Some(hi), limit) <= 1000);
    }

    #[test]
    fn ties_in_range(deltas in proptest::collection::vec((0usize..6, -200i32..200, 0i64..100_000), 1..30)) {
        let c = TieConfig::default();
        let mut b = TieBook::default();
        let (x, y) = (PersonId(1), PersonId(2));
        for (ax, d, now) in deltas {
            let axis = TieAxis::ALL[ax];
            let ch = b.shift_scale(x, y, axis, d, now, &NoBases, 1440, &c);
            prop_assert!(ch.abs() <= c.max_step);
            for a in TieAxis::ALL {
                let v = i32::from(b.value(x, y, a, now, &NoBases, 1440, &c));
                let (lo, hi) = a.range();
                prop_assert!(v >= lo && v <= hi);
            }
        }
    }

    #[test]
    fn money_conserved(moves in proptest::collection::vec((0u64..4, 0u64..4, 1i64..300), 1..40)) {
        let mut t: BTreeMap<PersonId, Econ> = (0..4).map(|i| (PersonId(i), Econ { wallet: Wallet { cash: Money(200) }, ..Econ::default() })).collect();
        let mut acc = Accounts::default();
        let total0 = total_cash(&t, &acc);
        for (a, b, m) in moves {
            let from = if a == 3 { Party::World } else { Party::Person(PersonId(a)) };
            let to = Party::Person(PersonId(b));
            let _ = apply_batch(&[Effect::Money { from, to, amount: Money(m) }], &mut t, &mut acc);
            prop_assert_eq!(total_cash(&t, &acc), total0);
            prop_assert!(t.values().all(|e| e.wallet.cash.0 >= 0));
        }
    }

    #[test]
    fn sheets_in_range(seed in 0u64..1000, pid in 0u64..1000, years in 0.0f64..200.0) {
        let mut m = MindState::fresh(WorldSeed(seed), PersonId(pid), 0);
        m.worked_before(OccupationTable::builtin(), "warrior", years, 2500.0, 0).unwrap();
        let s = m.sheet(0).unwrap();
        for sk in all_skills() {
            prop_assert!(s.level(sk) <= 100);
        }
    }

    #[test]
    fn choose_is_pure(seed in 0u64..500, pm in 0i64..100_000, food in 0u32..800, awake in 0u32..2000, minute in 0u32..1440) {
        let cfg = MindConfig::default();
        let mut v = AgentView::new(PersonId(1), WorldSeed(seed), pm, 1440);
        v.food_min = Some(food);
        v.awake_min = Some(awake);
        v.partners = vec![PersonId(2)];
        let verbs = default_verbs(false);
        let a = choose(&v, minute, &verbs, &cfg);
        prop_assert_eq!(a.clone(), choose(&v, minute, &verbs, &cfg));
        prop_assert!(a.is_some());
    }
}
