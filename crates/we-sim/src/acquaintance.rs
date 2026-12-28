//! Who knows whom by name: the one store and the one rule. The scene copy (`SceneActor.known`), the
//! references and names of an observation and the recognition of faces are read from here.
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::id::PersonId;
use we_mind::person::ties::TieAxis;
use we_perception::knowledge::telling::{trust_norm, Tie};

/// Knower -> known person -> the last minute they met.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Acquaintances(BTreeMap<PersonId, BTreeMap<PersonId, i64>>);

impl Acquaintances {
    /// `a` learns at minute `m` who `b` is. A later minute stays. True when he did not know him before.
    pub fn acquaint(&mut self, a: PersonId, b: PersonId, m: i64) -> bool {
        if a == b {
            return false;
        }
        let row = self.0.entry(a).or_default();
        let new = !row.contains_key(&b);
        let last = row.entry(b).or_insert(m);
        *last = (*last).max(m);
        new
    }
    /// They met again at `m`: moves the last meeting of each who already knows the other; teaches no name.
    pub fn met_again(&mut self, a: PersonId, b: PersonId, m: i64) {
        for (x, y) in [(a, b), (b, a)] {
            if let Some(last) = self.0.get_mut(&x).and_then(|r| r.get_mut(&y)) {
                *last = (*last).max(m);
            }
        }
    }
    pub fn last_met(&self, a: PersonId, b: PersonId) -> Option<i64> {
        self.0.get(&a)?.get(&b).copied()
    }
    /// Everybody `a` was introduced to, by id.
    pub fn of(&self, a: PersonId) -> impl Iterator<Item = PersonId> + '_ {
        self.0.get(&a).into_iter().flat_map(|r| r.keys().copied())
    }
}

/// One household, or parent and child, or children of one recorded parent.
fn family(st: &WorldState, a: PersonId, b: PersonId) -> bool {
    let (Some(x), Some(y)) = (st.people.get(a), st.people.get(b)) else {
        return false;
    };
    let (x, y) = (&x.core, &y.core);
    let same = |p: Option<PersonId>, q: Option<PersonId>| p.is_some() && p == q;
    x.head == Some(b)
        || y.head == Some(a)
        || same(x.head, y.head)
        || [x.mother, x.father].contains(&Some(b))
        || [y.mother, y.father].contains(&Some(a))
        || same(x.mother, y.mother)
        || same(x.father, y.father)
}

/// Does `a` know `b` by name?
pub fn knows(st: &WorldState, a: PersonId, b: PersonId) -> bool {
    a != b && (family(st, a, b) || st.acquainted.last_met(a, b).is_some())
}

/// The minute `a` last met `b`, whom he knows; None = he does not know him. A family that lives together
/// meets every day: `now`.
pub fn last_met(st: &WorldState, a: PersonId, b: PersonId, now: i64) -> Option<i64> {
    if a == b {
        return None;
    }
    if family(st, a, b) {
        return Some(now);
    }
    st.acquainted.last_met(a, b)
}

/// Everybody `a` knows by name, also the dead and the absent, by id.
pub fn known_to(st: &WorldState, a: PersonId) -> BTreeSet<PersonId> {
    let mut out: BTreeSet<PersonId> = st.acquainted.of(a).collect();
    out.extend(
        st.people
            .iter()
            .map(|(b, _)| b)
            .filter(|b| *b != a && family(st, a, *b)),
    );
    out
}

/// Trust share 0..1 of `a` in `b` at minute `m`, kin from their kin base; a stranger 0.5.
pub fn trust01(st: &WorldState, or: &WorldOracles, a: PersonId, b: PersonId, m: i64) -> f64 {
    let bases = crate::kin::pair_bases(st, a, b);
    let day_min = st
        .clock_of(a)
        .local(we_core::time::Instant::at_minute(m))
        .day_minutes;
    let trust = st
        .ties
        .value(a, b, TieAxis::Trust, m, &bases, day_min, &or.mind.ties);
    trust_norm(Some(&Tie {
        close: 0,
        trust: i32::from(trust),
        last: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, world};

    #[test]
    fn an_introduction_is_one_sided_and_keeps_the_last_meeting() {
        let (a, b, c) = (PersonId(1), PersonId(2), PersonId(3));
        let mut x = Acquaintances::default();
        assert!(!x.acquaint(a, a, 5), "nobody is introduced to himself");
        assert!(x.acquaint(a, b, 100));
        assert!(!x.acquaint(a, b, 40), "he knows him already");
        assert_eq!((x.last_met(a, b), x.last_met(b, a)), (Some(100), None));
        // A meeting teaches no name, and moves the minute of who knows the other.
        x.met_again(a, b, 300);
        x.met_again(a, c, 300);
        assert_eq!(
            (x.last_met(a, b), x.last_met(b, a), x.last_met(a, c)),
            (Some(300), None, None)
        );
        x.met_again(a, b, 200);
        assert_eq!(x.last_met(a, b), Some(300), "a later minute stays");
        assert_eq!(x.of(a).collect::<Vec<_>>(), [b]);
        assert_eq!(x.of(b).count(), 0);
        let json = serde_json::to_string(&x).expect("json");
        assert_eq!(
            serde_json::from_str::<Acquaintances>(&json).expect("back"),
            x
        );
    }

    #[test]
    fn a_family_knows_itself_and_strangers_need_an_introduction() {
        let or = oracles(false);
        let (mut st, ids) = world(31, &or);
        // The people of the second site have no head and no parents.
        let (a, b, c) = (ids[5], ids[6], ids[7]);
        let now = st.now.minute().0;
        assert!(!knows(&st, a, b) && !knows(&st, a, a));
        assert_eq!(last_met(&st, a, b, now), None);
        // A blow makes a tie, not a name.
        st.ties.shift_scale(
            a,
            b,
            TieAxis::Grudge,
            15,
            now,
            &we_mind::person::ties::NoBases,
            1440,
            &or.mind.ties,
        );
        assert!(st.ties.get(a, b).is_some() && !knows(&st, a, b));
        st.acquainted.acquaint(a, b, now - 700);
        assert!(knows(&st, a, b) && !knows(&st, b, a));
        assert_eq!(last_met(&st, a, b, now), Some(now - 700));
        // Children of one recorded parent, and the parent.
        for x in [b, c] {
            st.people.get_mut(x).expect("child").core.mother = Some(a);
        }
        assert!(knows(&st, b, c) && knows(&st, c, b) && knows(&st, a, c) && knows(&st, c, a));
        assert_eq!(last_met(&st, b, c, now), Some(now));
        assert_eq!(known_to(&st, a), BTreeSet::from([b, c]));
        // Members of one household.
        assert!(knows(&st, ids[1], ids[0]) && knows(&st, ids[0], ids[1]));
    }

    #[test]
    fn a_stranger_is_trusted_by_half() {
        let or = oracles(false);
        let (mut st, ids) = world(31, &or);
        let (a, b) = (ids[5], ids[6]);
        let m = st.now.minute().0;
        assert!((trust01(&st, &or, a, b, m) - 0.5).abs() < 1e-12);
        st.ties
            .insert(a, b, we_mind::person::ties::Tie::new(0, 40, m));
        assert!((trust01(&st, &or, a, b, m) - 0.7).abs() < 1e-12);
        assert!((trust01(&st, &or, b, a, m) - 0.5).abs() < 1e-12);
    }
}
