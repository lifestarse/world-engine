//! Property tests of family invariants.
use proptest::prelude::*;
use we_acts_material::body_care::{minutes_of, WorkMin};
use we_acts_material::craft::work_seconds;
use we_acts_material::elements::{grade_of, ElGrade};
use we_acts_material::land::{body_mult, skill_mult, LaActor};
use we_core::id::{ActorId, PersonId};
use we_core::scale::Degree;

proptest! {
    #[test]
    fn body_care_minutes_stay_in_bounds(amount in 0.0f64..5.0, tempo in 0.1f64..3.0, helpers in 0i32..3) {
        let w = WorkMin(10.0, 2.0, 30.0);
        let m = minutes_of(w, amount, tempo, helpers);
        prop_assert!(m >= 2.0 - 1e-9);
        prop_assert!(m <= 30.0 * amount.max(1.0) + 1e-9);
    }

    #[test]
    fn better_tools_and_skill_are_never_slower(q in 0.05f64..1.2, dq in 0.0f64..0.5, skill in 0.0f64..100.0) {
        let a = work_seconds("mass", 1000.0, 1.0, 2.0, q, skill, 1.0, false, None, 1);
        let b = work_seconds("mass", 1000.0, 1.0, 2.0, q + dq, skill, 1.0, false, None, 1);
        prop_assert!(b <= a + 1e-9);
    }

    #[test]
    fn elements_cap_never_improves(v in -3i8..=3, cap in 0usize..4) {
        let caps = [ElGrade::Full, ElGrade::Partial, ElGrade::Spoil, ElGrade::Injury];
        let Some(d) = Degree::from_value(v) else { return Ok(()) };
        let g = grade_of(d, Some(caps[cap])).unwrap();
        prop_assert!(g >= caps[cap]);
    }

    #[test]
    fn land_multipliers_bounded(pain in 0.0f64..1.0, effort in 0.0f64..1.0, cold in 0.0f64..1.0, lvl in 0.0f64..100.0) {
        let mut a = LaActor::human(ActorId::Person(PersonId(1)));
        a.pain = pain;
        a.effort = effort;
        a.cold = cold;
        let m = body_mult(&a, "till");
        prop_assert!((0.1..=1.6).contains(&m));
        prop_assert!((0.5..=1.5).contains(&skill_mult(lvl)));
    }
}
