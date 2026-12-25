//! Lifespans and deaths (w1 3.4).
use crate::det::{stream, D_LIFE};
use crate::events::SimEvent;
use crate::state::{Relation, WorldState};
use we_core::id::{PersonId, SiteId, WorldSeed};
use we_core::time::{Instant, MINUTES_PER_YEAR};

/// Span of a household head (w1 3.4 `span_of_first`): max(45 + u*45, age + 1 + u*20) years.
pub fn span_of_first(seed: WorldSeed, pid: PersonId, age: f64) -> f64 {
    let s = stream(seed, D_LIFE).sub(pid);
    (45.0 + s.unit("first-span") * 45.0).max(age + 1.0 + s.unit("first-rest") * 20.0)
}

/// Age range in years by relation to the household head (w1 3.4 table).
pub fn age_range(rel: Relation) -> (f64, f64) {
    match rel {
        Relation::Mother => (45.0, 60.0),
        Relation::Father => (46.0, 66.0),
        Relation::Brother | Relation::Sister => (16.0, 40.0),
        Relation::Grandmother => (66.0, 88.0),
        Relation::Grandfather => (68.0, 90.0),
        Relation::Husband | Relation::Wife | Relation::Spouse => (24.0, 40.0),
        Relation::Partner => (23.0, 40.0),
        Relation::Son | Relation::Daughter => (1.0, 6.0),
        Relation::Cousin => (18.0, 40.0),
        _ => (22.0, 62.0),
    }
}

/// Age and span of a person by relation (w1 3.4 `contact_years`).
pub fn contact_years(seed: WorldSeed, pid: PersonId, rel: Relation) -> (f64, f64) {
    let s = stream(seed, D_LIFE).sub(pid);
    let (lo, hi) = age_range(rel);
    let age = lo + (hi - lo) * s.unit("age");
    let span = (age + 1.0 + 10.0 * s.unit("rest")).max(58.0 + 34.0 * s.unit("span"));
    (age, span)
}

/// Life span of a person created at `age` years (w1 3.4): a household head draws the first-person
/// span, everyone else the span of its relation; never less than one more year. A pure function of
/// (seed, id, relation, age), so a lazily materialised resident (w1 8.5) gets the span it would
/// have drawn at genesis.
pub fn span_of(seed: WorldSeed, pid: PersonId, rel: Relation, age: f64) -> f64 {
    let s = if rel == Relation::Head { span_of_first(seed, pid, age) } else { contact_years(seed, pid, rel).1 };
    s.max(age + 1.0)
}

/// Converts years to whole minutes (ceil), saturating.
pub fn years_to_minutes(y: f64) -> i64 {
    if !y.is_finite() {
        return 0;
    }
    (y * MINUTES_PER_YEAR as f64).ceil().clamp(-9.0e18, 9.0e18) as i64
}

/// Birth and scheduled death instants from an age and a span at `now`.
pub fn born_dies(now: Instant, age_y: f64, span_y: f64) -> (Instant, Instant) {
    let m = now.minute().0;
    let born = m.saturating_sub(years_to_minutes(age_y));
    let dies = m.saturating_add(years_to_minutes((span_y - age_y).max(0.0)));
    (Instant::at_minute(born), Instant::at_minute(dies))
}

/// Natural deaths up to `at` (w1 3.4 `settle_deaths`): persons die at their scheduled time wherever
/// they are. Invariant afterwards: `alive == (dies > at)` for everyone who did not die violently.
pub fn settle_deaths(st: &mut WorldState, at: Instant) -> Vec<SimEvent> {
    settle_due(st, at, |_| true)
}

/// \[NEW\] (goldens:G6) `settle_deaths` for the persons of one site only: the yearly step of a long skip
/// goes site by site, and the others are not at `at` yet.
pub(crate) fn settle_deaths_at(st: &mut WorldState, site: SiteId, at: Instant) -> Vec<SimEvent> {
    settle_due(st, at, |s| s == site)
}

/// The deaths due by `at` of the persons whose site `here` accepts, in id order.
fn settle_due(st: &mut WorldState, at: Instant, here: impl Fn(SiteId) -> bool) -> Vec<SimEvent> {
    let due: Vec<PersonId> = st.people.iter().filter(|(_, p)| p.core.alive && p.core.dies <= at && here(p.core.site)).map(|(id, _)| id).collect();
    let mut out = Vec::new();
    for id in due {
        if let Some(p) = st.people.get_mut(id) {
            p.core.alive = false;
            out.push(SimEvent::PersonDied { who: id, at: p.core.dies, cause: "lifespan".to_string() });
        }
    }
    out
}

/// Violent or bodily deaths (w1 3.4 `apply_deaths`): duplicates and already dead are skipped.
pub fn apply_deaths(st: &mut WorldState, rows: &[(PersonId, String)], at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    for (who, cause) in rows {
        if let Some(p) = st.people.get_mut(*who) {
            if !p.core.alive {
                continue;
            }
            p.core.alive = false;
            p.core.dies = at;
            out.push(SimEvent::PersonDied { who: *who, at, cause: cause.clone() });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_respect_bounds() {
        for i in 0..50u64 {
            let pid = PersonId(i);
            let (age, span) = contact_years(WorldSeed(7), pid, Relation::Mother);
            assert!((45.0..=60.0).contains(&age));
            assert!(span >= age + 1.0);
            let s = span_of_first(WorldSeed(7), pid, 25.0);
            assert!((45.0..=90.0).contains(&s));
            assert!(span_of_first(WorldSeed(7), pid, 95.0) >= 96.0);
        }
    }

    /// The site step settles exactly what the world step settles there, and nothing elsewhere.
    #[test]
    fn settle_deaths_at_leaves_other_sites_alone() {
        use crate::tests::{oracles, site_a, site_b, world};
        let or = oracles(false);
        let (mut st, ids) = world(44, &or);
        // ids 0..5 live at site a, 5..8 at site b
        let (here, later, there) = (ids[2], ids[0], ids[5]);
        let at = st.now.saturating_add(we_core::time::Span::minutes(1000));
        let died = st.now.saturating_add(we_core::time::Span::minutes(400));
        for (pid, dies) in [(here, died), (there, died), (later, at.saturating_add(we_core::time::Span::minutes(1)))] {
            st.people.get_mut(pid).expect("p").core.dies = dies;
        }
        let row = |who: PersonId| SimEvent::PersonDied { who, at: died, cause: "lifespan".to_string() };
        let alive = |st: &WorldState, pid: PersonId| st.people.get(pid).expect("p").core.alive;

        assert_eq!(settle_deaths_at(&mut st, site_a(), at), [row(here)]);
        assert!(!alive(&st, here) && alive(&st, later) && alive(&st, there));
        assert!(settle_deaths_at(&mut st, site_a(), at).is_empty(), "nobody dies twice");
        assert_eq!(settle_deaths_at(&mut st, site_b(), at), [row(there)]);
        assert!(settle_deaths(&mut st, at).is_empty(), "both sites are settled");
    }

    #[test]
    fn same_seed_same_years() {
        assert_eq!(contact_years(WorldSeed(1), PersonId(5), Relation::Son), contact_years(WorldSeed(1), PersonId(5), Relation::Son));
        assert_ne!(contact_years(WorldSeed(1), PersonId(5), Relation::Son), contact_years(WorldSeed(2), PersonId(5), Relation::Son));
    }
}
