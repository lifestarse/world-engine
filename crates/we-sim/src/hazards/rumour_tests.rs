//! Tests that the news of a hazard or of a house fire goes by its key, and that a resident who cannot learn it is a gap.

use super::*;
use crate::tests::{housed, oracles, site_a, world};
use we_contracts::keys::FactId;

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
    assert!(
        gaps[0].starts_with(&format!("sim.wide.rumor:{who:?}:")),
        "{gaps:?}"
    );
}

/// The stepper's rumour effect passes on the gap of a resident whose ledger refuses the fact, and the others know
/// the flood of this town and this day.
#[test]
fn a_hazard_rumour_a_resident_cannot_learn_reaches_the_events() {
    let or = oracles(false);
    let news = |st: &WorldState, at: Instant| {
        let s = st.sites.get(site_a()).expect("site");
        let minute = s.ledger_minute(st.epoch, at);
        let day = minute.div_euclid(i64::from(s.day_min()));
        let fx = [WorldEffect::Rumour {
            event: "x".into(),
            kind: "flood".into(),
            cause: hz::HazardCause::Flood,
            strength: None,
            place: None,
            day,
            minute,
            wakes: true,
        }];
        (LocalDay(day), fx)
    };
    let (mut st, ids) = world(45, &or);
    let at = st.now.saturating_add(Span::minutes(1));
    let (day, fx) = news(&st, at);
    st.knowledge
        .suspend(ActorId::Person(ids[0]), st.now)
        .expect("suspend");
    let ev = apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
    assert_only_gap_is_of(&ev, ids[0]);
    let fact = FactId::new(format!("hazard.flood.c1n0.d{}", day.0)).expect("fact");
    for pid in st.residents(site_a()) {
        assert_eq!(
            st.knowledge
                .belief(ActorId::Person(pid), &fact, at)
                .is_some(),
            pid != ids[0],
            "{pid:?}"
        );
    }
    // With every ledger open the same effect leaves no gap.
    let (mut st, _) = world(45, &or);
    let ev = apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
    assert!(rumour_gaps(&ev).is_empty(), "{ev:?}");
}

/// The same for the news of a house fire (`wide::house_fires`), for a resident who survives it: each fire he cannot
/// learn of is a gap, one for his person and the kind.
#[test]
fn a_house_fire_rumour_a_survivor_cannot_learn_reaches_the_events() {
    let or = oracles(false);
    let burning = |suspended: Option<PersonId>| {
        let (mut st, _) = world(43, &or);
        housed(&mut st, site_a());
        let (day, at) = (LocalDay(3), st.now.saturating_add(Span::minutes(1)));
        if let Some(who) = suspended {
            // before the day of the fires
            let since = st.now.saturating_add(Span::std_days(-3));
            st.knowledge
                .suspend(ActorId::Person(who), since)
                .expect("suspend");
        }
        let ev = crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
        (st, ev)
    };
    let (st, ev) = burning(None);
    assert!(rumour_gaps(&ev).is_empty(), "{ev:?}");
    let told = &st.sites.get(site_a()).expect("site").wide.told;
    assert!(
        !told.is_empty()
            && told
                .iter()
                .all(|t| t.key.starts_with("hazard.") && t.key.contains(".c1n0.d3.")),
        "{told:?}"
    );
    // The rolls are keyed, so whoever lived through the fires lives through them again.
    let who = st.residents(site_a()).first().copied().expect("a survivor");
    let (_, ev) = burning(Some(who));
    assert_only_gap_is_of(&ev, who);
}
