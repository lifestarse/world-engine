//! Tests that a hazard or house fire rumour a resident cannot learn is reported as a gap.

use super::*;
use crate::tests::{oracles, site_a, world};
use we_core::time::Span;

/// Texts of the rumour gaps among the returned events.
fn rumour_gaps(ev: &[SimEvent]) -> Vec<&str> {
    ev.iter()
        .filter_map(|e| match e {
            SimEvent::Gap { code } if code.starts_with("sim.wide.rumor:") => Some(code.as_str()),
            _ => None,
        })
        .collect()
}

/// Exactly one rumour gap, and it names `who`.
fn assert_only_gap_is_of(ev: &[SimEvent], who: PersonId) {
    let gaps = rumour_gaps(ev);
    assert_eq!(gaps.len(), 1, "{ev:?}");
    assert!(gaps[0].starts_with(&format!("sim.wide.rumor:{who:?}:")), "{gaps:?}");
}

/// The stepper's rumour effect passes on the gap of a resident whose ledger refuses the fact.
#[test]
fn a_hazard_rumour_a_resident_cannot_learn_reaches_the_events() {
    let or = oracles(false);
    let fx = [WorldEffect::Rumour { event: "x".into(), cause: hz::HazardCause::Flood, strength: None }];
    let (mut st, ids) = world(45, &or);
    let (day, at) = (LocalDay(3), st.now.saturating_add(Span::minutes(1)));
    st.knowledge.suspend(ActorId::Person(ids[0]), st.now).expect("suspend");
    let ev = apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
    assert_only_gap_is_of(&ev, ids[0]);
    // With every ledger open the same effect leaves no gap.
    let (mut st, _) = world(45, &or);
    let ev = apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
    assert!(rumour_gaps(&ev).is_empty(), "{ev:?}");
}

/// The same for the rumour of a house fire (`wide::house_fires`), for a resident who survives it.
#[test]
fn a_house_fire_rumour_a_survivor_cannot_learn_reaches_the_events() {
    let or = oracles(false);
    let (mut st, _) = world(43, &or);
    let (day, at) = (LocalDay(3), st.now.saturating_add(Span::minutes(1)));
    let ev = crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
    assert!(rumour_gaps(&ev).is_empty(), "{ev:?}");
    // The rolls are keyed, so whoever lived through the fire lives through it again.
    let who = st.residents(site_a()).first().copied().expect("a survivor");
    let (mut st, _) = world(43, &or);
    st.knowledge.suspend(ActorId::Person(who), st.now).expect("suspend");
    let ev = crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
    assert_only_gap_is_of(&ev, who);
}
