//! \[NEW\] What the planet does to its peoples over the ages: the swings of its cold and the disasters that reach all its lands.
//! It is data: who knows the planet counts it (`we_world`), the chronicle reads it.

use serde::{Deserialize, Serialize};
use we_core::math;

/// Hard years after a disaster: a veil over the sun, poisoned rain, floods of lava.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hard {
    /// Cosmic years.
    pub from: f64,
    pub to: f64,
    /// Part of the harvest that is lost in each of them, and part of the people whom the disaster itself kills in them all.
    pub lost: f64,
    pub died: f64,
}

/// The ages of a planet from a cosmic year on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ages {
    from: f64,
    step_y: f64,
    /// How much colder than on its map the planet is when all its ice is there, K.
    colder_k: f64,
    /// How far the cold of its ice has come, 0..1, step by step.
    cold: Vec<f64>,
    /// In order of time; none reaches into the next.
    hard: Vec<Hard>,
}

/// A planet without ice ages and without disasters.
impl Default for Ages {
    fn default() -> Ages {
        Ages::new(0.0, 1.0, 0.0, Vec::new(), Vec::new())
    }
}

impl Ages {
    pub fn new(from: f64, step_y: f64, colder_k: f64, cold: Vec<f64>, mut hard: Vec<Hard>) -> Ages {
        hard.retain(|h| h.to > h.from && (h.lost > 0.0 || h.died > 0.0));
        hard.sort_by(|a, b| a.from.total_cmp(&b.from));
        // Of two at once the later begins when the earlier is over.
        let mut end = f64::NEG_INFINITY;
        hard.retain_mut(|h| {
            h.from = h.from.max(end);
            end = end.max(h.to);
            h.to > h.from
        });
        Ages {
            from,
            step_y,
            colder_k,
            cold,
            hard,
        }
    }

    pub fn colder_k(&self) -> f64 {
        self.colder_k
    }

    pub fn cold(&self, year: f64) -> f64 {
        let x = ((year - self.from) / self.step_y).max(0.0);
        let i = x.floor();
        let at = |i: usize| self.cold.get(i).copied();
        match (at(i as usize), at(i as usize + 1)) {
            (Some(a), Some(b)) => math::lerp(a, b, x - i),
            (a, _) => a.unwrap_or(0.0),
        }
    }

    /// The hard years that reach into these.
    pub fn hard(&self, from: f64, to: f64) -> impl Iterator<Item = &Hard> {
        let first = self.hard.partition_point(|h| h.to <= from);
        self.hard[first..].iter().take_while(move |h| h.from < to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_years_follow_one_another_and_the_cold_comes_slowly() {
        let hard = |from: f64, to: f64| Hard {
            from,
            to,
            lost: 0.5,
            died: 0.0,
        };
        let a = Ages::new(
            100.0,
            10.0,
            6.0,
            vec![0.0, 1.0],
            vec![hard(150.0, 160.0), hard(120.0, 155.0), hard(121.0, 122.0)],
        );
        let of = |x: f64, y: f64| a.hard(x, y).map(|h| (h.from, h.to)).collect::<Vec<_>>();
        assert_eq!(of(0.0, 1e9), [(120.0, 155.0), (155.0, 160.0)]);
        assert_eq!(of(155.0, 156.0), [(155.0, 160.0)]);
        assert!(of(160.0, 1e9).is_empty() && Ages::default().hard(0.0, 1e9).next().is_none());
        assert_eq!(
            (a.cold(0.0), a.cold(105.0), a.cold(110.0), a.cold(900.0)),
            (0.0, 0.5, 1.0, 0.0)
        );
        assert_eq!(Ages::default().cold(5.0), 0.0);
    }
}
