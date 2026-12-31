//! Property test that the act pipeline is total and pure on arbitrary facts and frames.

use super::*;
use proptest::prelude::*;

fn arb_facts() -> impl Strategy<Value = Facts> {
    (0u8..=4, 0u8..=2, any::<bool>(), any::<bool>(), 0.0f64..1.0, proptest::collection::vec((0u64..6, any::<bool>(), any::<bool>(), 0usize..6), 0..6)).prop_map(|(tired, hands, lux, cold, pain, ents)| {
        let all = ["grabbable", "cuttable", "sharp", "breakable", "edible", "flammable"];
        let mut f = human_facts();
        f.body.tired = tired;
        f.body.free_hands = hands;
        f.place.lux_ok = lux;
        f.body.cold_hands = cold;
        f.body.pain = pain;
        for (id, reach, is_held, np) in ents {
            let mut e = entity(EntityKind::Thing, &all[..np]);
            e.reach = reach;
            e.held = is_held;
            f.entities.insert(item(id), e);
        }
        f
    })
}

proptest! {
    #[test]
    fn pipeline_is_total_and_pure(f in arb_facts(), ci in 0usize..86, pat in 0u64..8, deg in proptest::sample::select(vec![3i8, 2, 1, -1, -2, -3, -4])) {
        let c = cat();
        let class = c.classes().nth(ci).unwrap().id.clone();
        let fr = ActFrame { cls: class, ..frame("x", &[(Role::Patient, item(pat))]) };
        let plan = decompose(&c, &fr).unwrap();
        let r1 = judge(&c, &plan, &f);
        prop_assert_eq!(&r1, &judge(&c, &plan, &f));
        prop_assert_eq!(r1.ok, r1.reason.is_none());
        if r1.skill.is_none() { prop_assert_eq!(r1.difficulty, Difficulty::Average); }
        let s = plan_seconds(&c, &plan, &f);
        prop_assert!(s.is_finite() && s >= 0.0);
        if let Some(m) = plan_met(&c, &plan, &f) { prop_assert!((1.0..=10.3).contains(&m)); }
        let d = Degree::from_value(deg).unwrap();
        let ctx = OutcomeCtx { cat: &c, actor: person(1), facts: &f, ruling: Some(&r1), place: Some(PlaceId(1)), n: 1 };
        let o = outcome(&ctx, &plan, Some(d), s);
        prop_assert_eq!(o.done, deg >= 1);
        // What is thrown leaves the hand however the throw goes; nothing else comes of a plain failure.
        let thrown = plan.steps.iter().filter(|s| s.prim == Prim::Throw).count();
        let left = |e: &&ActEffect| matches!(e, ActEffect::Drop { .. });
        if deg < 0 { prop_assert_eq!(o.effects.iter().filter(left).count(), thrown); }
        if deg == -1 { prop_assert_eq!(o.effects.len(), thrown); }
        if deg < 0 { prop_assert!(o.effects.len() <= 2 + thrown); }
        for e in lower(&o.effects, &f) { prop_assert!(we_contracts::Record::check(&e).is_ok()); }
        // a refused frame never commits anything but a log row and, at most, time.
        let fams = Families::new();
        let roller = FixedRoller(Rolled::Degree(d));
        let a = ctx_of(&c, &fams, &roller);
        let mut store = ActsStore::new();
        let rep = store.attempt(&a, &mut IdAlloc::default(), person(1), &f, &fr);
        if rep.observation.refused.is_some() {
            prop_assert!(store.traces.is_empty() && store.processes.is_empty());
            let only_time = rep.effects.iter().all(|e| matches!(e, ActEffect::Time { .. }));
            prop_assert!(only_time);
        }
        prop_assert_eq!(store.log.len(), 1);
    }
}

fn ctx_of<'a>(c: &'a ActsCatalog, fams: &'a Families<'a>, roller: &'a dyn SkillPort) -> AttemptCtx<'a> {
    ctx(c, fams, roller, None, &[])
}
