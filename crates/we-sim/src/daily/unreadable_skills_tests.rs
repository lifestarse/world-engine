//! Tests that a person whose skill sheet cannot be built is reported as a gap in the daily economy.

use super::*;
use crate::tests::{oracles, site_b, world};

/// A world whose first resident of site b has hours of a skill nobody knows.
fn odd_skill(or: &WorldOracles) -> (WorldState, PersonId, PersonId) {
    let (mut st, ids) = world(34, or);
    let (bad, good) = (ids[5], ids[6]);
    let now = st.now.minute().0;
    let mind = &mut st.people.get_mut(bad).expect("bad").mind;
    mind.set_level(we_core::scale::SkillId(u16::MAX), 5, now);
    (st, bad, good)
}

fn gaps_of(ev: &[SimEvent], prefix: &str) -> usize {
    ev.iter()
        .filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with(prefix)))
        .count()
}

/// A resident whose skill sheet cannot be built loses the off-screen day with a gap that
/// names it; the day used to vanish without a trace. The others live theirs.
#[test]
fn an_offscreen_day_without_a_skill_sheet_is_a_gap() {
    let or = oracles(false);
    let (mut st, bad, good) = odd_skill(&or);
    let clock = st.sites.get(site_b()).expect("site").clock(st.epoch);
    let day = LocalDay(clock.local(st.now).day.0 + 1);
    let larder = we_contracts::effect::FoodAt::Of(Party::Person(bad));
    crate::larder::stock(&mut st, larder, &[("portion", 20.0)]);
    let before = st.people.get(bad).expect("bad").econ.clone();
    // The table is laid before the day is paid, as in the pipeline.
    DailySystem::Table.run(&mut st, &or, site_b(), day, clock.day_start(day));
    let ev = DailySystem::Economy.run(&mut st, &or, site_b(), day, clock.day_start(day));
    assert_eq!(
        gaps_of(&ev, &format!("sim.daily.economy:{bad:?}:")),
        1,
        "{ev:?}"
    );
    let lived = |pid: PersonId| {
        ev.iter()
            .any(|e| matches!(e, SimEvent::Background { who, .. } if *who == pid))
    };
    assert!(lived(good) && !lived(bad), "{ev:?}");
    // His meals are paid by themselves: he ate them from his larder (food-land-stocks-13). The refused day moved nothing
    // else.
    let p = st.people.get(bad).expect("bad");
    let mut want = before;
    assert!(p.ext.off.had > 0, "he had his meals");
    assert!(
        p.econ.larder.kcal(false) < want.larder.kcal(false),
        "out of his larder"
    );
    want.larder = p.econ.larder.clone();
    assert_eq!(p.econ, want, "the refused day moved nothing but the meals");
}
