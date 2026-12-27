//! Finished steps that wait for the instant at which they end.
//!
//! The next step of every island is worked out ahead; it is taken when the world comes to its end. A step hangs on the saved state of its
//! island alone, so whoever changes that state only drops the step ([`Waiting::drop_step`]): the name of the island is noted, and a new one is
//! worked out before the world goes on. So nobody ever goes over all islands to find those without a step.
//!
//! Nothing here is saved, and nothing is taken back when a deed fails: every island whose step was dropped meanwhile is noted, and its step is
//! worked out again from what is there then.
use super::step::Ahead;
use super::Ms;
use std::collections::{BTreeMap, BTreeSet};

/// Islands go by the name of their first node, never by their number, so that nothing hangs on what came and went before.
#[derive(Clone, Debug, Default)]
pub(super) struct Waiting {
    /// By end, and then by island: equal ends go by name.
    steps: BTreeMap<(Ms, String), Ahead>,
    /// By island: the end of its step.
    ends: BTreeMap<String, Ms>,
    /// Islands for which a step must be worked out. A name in it may belong to no island any more.
    without: BTreeSet<String>,
}

impl Waiting {
    /// No step waits, and these islands need one.
    pub(super) fn for_all(islands: impl IntoIterator<Item = String>) -> Waiting {
        Waiting {
            without: islands.into_iter().collect(),
            ..Waiting::default()
        }
    }

    /// The next step of an island, in the place of the one that waited.
    pub(super) fn put(&mut self, island: &str, step: Ahead) {
        self.drop_step(island);
        self.without.remove(island);
        let end = step.pace.at_ms;
        self.ends.insert(island.to_string(), end);
        self.steps.insert((end, island.to_string()), step);
    }

    /// The step of this island is void, if one waits. A new one must be worked out.
    pub(super) fn drop_step(&mut self, island: &str) {
        if let Some(end) = self.ends.remove(island) {
            self.steps.remove(&(end, island.to_string()));
        }
        self.without.insert(island.to_string());
    }

    /// When the first step ends.
    pub(super) fn first_end(&self) -> Option<Ms> {
        self.steps.first_key_value().map(|((end, _), _)| *end)
    }

    /// Takes the first step out. Its island needs a new one.
    pub(super) fn take_first(&mut self) -> Option<Ahead> {
        let ((_, island), step) = self.steps.pop_first()?;
        self.ends.remove(&island);
        self.without.insert(island);
        Some(step)
    }

    /// The first name for which a step must be worked out.
    pub(super) fn next_without(&self) -> Option<&String> {
        self.without.first()
    }

    /// No island has this name any more, so it needs no step.
    pub(super) fn forget(&mut self, island: &str) {
        self.without.remove(island);
    }

    /// All steps that wait, each with the name of its island.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&str, &Ahead)> + '_ {
        self.steps
            .iter()
            .map(|((_, name), step)| (name.as_str(), step))
    }

    /// Does a step of this island wait, or is it noted that one must be worked out?
    pub(super) fn knows(&self, island: &str) -> bool {
        self.ends.contains_key(island) || self.without.contains(island)
    }
}

#[cfg(test)]
mod tests {
    use super::super::place::Pace;
    use super::*;

    fn step(island: usize, at_ms: Ms) -> Ahead {
        Ahead {
            island,
            pace: Pace {
                at_ms,
                step_ms: 1024,
                day: 0,
                steps: 1,
            },
            values: Vec::new(),
            moved: Vec::new(),
            fired: None,
            pulses: Vec::new(),
            armed: Vec::new(),
            gaps: Vec::new(),
            steps: 1,
            calls: 0,
        }
    }

    #[test]
    fn equal_ends_go_by_name_and_not_by_number() {
        let mut w = Waiting::default();
        for (name, number, end) in [("c", 0, 5), ("b", 1, 7), ("a", 2, 7), ("d", 3, 6)] {
            w.put(name, step(number, end));
        }
        // A new step takes the place of the old one.
        w.put("c", step(0, 9));
        assert_eq!(w.first_end(), Some(6));
        let mut numbers = Vec::new();
        while let Some(step) = w.take_first() {
            numbers.push(step.island);
        }
        assert_eq!(numbers, [3, 2, 1, 0]);
        assert_eq!(w.first_end(), None);
    }

    #[test]
    fn who_loses_his_step_is_noted_until_he_has_a_new_one_or_is_gone() {
        let mut w = Waiting::for_all(["b".to_string(), "a".to_string()]);
        assert_eq!(w.next_without().map(String::as_str), Some("a"));
        w.put("a", step(0, 5));
        w.put("b", step(1, 5));
        assert_eq!(w.next_without(), None);
        assert_eq!(w.iter().map(|(name, _)| name).collect::<String>(), "ab");

        w.drop_step("b");
        assert!(w.knows("a") && w.knows("b") && !w.knows("c"));
        assert_eq!(w.iter().map(|(name, _)| name).collect::<String>(), "a");
        w.take_first();
        assert_eq!(w.next_without().map(String::as_str), Some("a"));
        w.forget("a");
        assert_eq!(w.next_without().map(String::as_str), Some("b"));
        assert!(!w.knows("a"));
    }
}
