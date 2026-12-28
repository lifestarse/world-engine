//! Tests that a person whose skill sheet cannot be built is reported as a gap in the daily economy.

use super::*;
use crate::tests::{oracles, site_b, world};

/// A world whose first resident of site b has a job with impossible years of tenure.
fn bad_years(or: &WorldOracles) -> (WorldState, PersonId, PersonId) {
    let (mut st, ids) = world(34, or);
    let (bad, good) = (ids[5], ids[6]);
    st.people
        .get_mut(bad)
        .expect("bad")
        .econ
        .job
        .as_mut()
        .expect("job")
        .years = Some(-1.0);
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
    let (mut st, bad, good) = bad_years(&or);
    let clock = st.sites.get(site_b()).expect("site").clock(st.epoch);
    let day = LocalDay(clock.local(st.now).day.0 + 1);
    let before = st.people.get(bad).expect("bad").econ.clone();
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
    assert_eq!(
        st.people.get(bad).expect("bad").econ,
        before,
        "the refused day moved nothing"
    );
}
