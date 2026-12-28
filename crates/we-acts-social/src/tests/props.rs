//! Property tests: customs are deterministic, play, art and faith costs stay in range, talk costs are positive, price bands are ordered.

use super::*;
use proptest::prelude::*;

proptest! {
    #[test]
    fn customs_always_deterministic(seed in 0u64..10_000, k in 0usize..7) {
        let kind = crate::paf::FaithKind::ALL[k].key();
        let a = crate::paf::customs_of("faith", kind, seed, None, 365.0).unwrap();
        prop_assert_eq!(&a, &crate::paf::customs_of("faith", kind, seed, None, 365.0).unwrap());
        for f in &a.festivals {
            prop_assert!((0.0..1.0).contains(&f.at));
            prop_assert!(f.days >= 1);
        }
    }

    #[test]
    fn paf_cost_within_bounds(tempo in 0.1f64..5.0, idx in 0usize..73) {
        let c = &crate::paf::catalogue()[idx];
        let mut x = crate::paf::PafFacts::default();
        x.tempo = tempo;
        let f = crate::paf::PafFrame::new(&c.name, p(1));
        if let Some(k) = crate::paf::cost(c, &f, &x, None) {
            prop_assert!(k.minutes >= c.work_min.1 - 1e-9 || c.variants.values().any(|v| v.work_min.is_some()));
            prop_assert!(k.minutes <= c.work_min.2 + 1e-9 || c.variants.values().any(|v| v.work_min.is_some()));
        }
    }

    #[test]
    fn band_is_ordered(fair in 1u32..100_000) {
        let (f, lo, hi) = crate::things::band(fair);
        prop_assert!(lo <= f && f <= hi);
    }

    #[test]
    fn talk_cost_positive(speech in 0.0f64..1.0, pace in 0.01f64..3.0, i in 0usize..45) {
        let cls = crate::talk::TCls::ALL[i];
        let mut x = crate::talk::TFacts::new(crate::talk::TActor::person(p(1)));
        x.actor.speech = Some(speech);
        x.pace = pace;
        let (s, _, _) = crate::talk::cost(&crate::talk::TFrame::new(cls, p(1), Some(p(2))), &x);
        prop_assert!(s.is_finite() && s > 0.0);
    }
}
