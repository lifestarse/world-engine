//! Sparse equations, taken apart in the order in which their rows stand.
use std::collections::{BTreeMap, BTreeSet};

/// A smaller pivot cannot be divided by.
const LEAST_PIVOT: f64 = 1e-9;

/// A sparse matrix taken apart into two triangles, in the order in which its rows stand.
pub(super) struct Factors {
    /// By column: the rows below, and how much of this row goes off them.
    pub(super) low: Vec<Vec<(usize, f64)>>,
    pub(super) pivots: Vec<f64>,
    /// By row: the columns after the pivot.
    pub(super) up: Vec<Vec<(usize, f64)>>,
}

impl Factors {
    /// None: a pivot is too small.
    pub(super) fn of(mut rows: Vec<BTreeMap<usize, f64>>) -> Option<Factors> {
        let n = rows.len();
        let mut holders = vec![BTreeSet::new(); n];
        for (r, row) in rows.iter().enumerate() {
            for c in row.keys() {
                holders[*c].insert(r);
            }
        }
        let mut out = Factors {
            low: Vec::with_capacity(n),
            pivots: Vec::with_capacity(n),
            up: Vec::with_capacity(n),
        };
        for c in 0..n {
            let pivot = rows[c].get(&c).copied().unwrap_or(0.0);
            if !(pivot.abs() >= LEAST_PIVOT) {
                return None;
            }
            let up: Vec<(usize, f64)> = rows[c].range(c + 1..).map(|(x, v)| (*x, *v)).collect();
            let below: Vec<usize> = holders[c].range(c + 1..).copied().collect();
            let mut low = Vec::with_capacity(below.len());
            for r in below {
                let Some(v) = rows[r].remove(&c) else {
                    continue;
                };
                let m = v / pivot;
                low.push((r, m));
                for (x, v) in &up {
                    *rows[r].entry(*x).or_insert(0.0) -= m * v;
                    holders[*x].insert(r);
                }
            }
            out.low.push(low);
            out.pivots.push(pivot);
            out.up.push(up);
        }
        Some(out)
    }

    /// None: something moves that has a pivot below 0.
    ///
    /// For a step of no length every pivot is 1. One below 0 means that something grows faster than the step can follow, and what moves
    /// would be divided by a negative number: it would go the wrong way. What rests at 0 does not grow, so it holds nothing up.
    pub(super) fn solve(&self, b: &mut [f64]) -> Option<()> {
        self.divided(b, |pivot, x| (!(pivot < 0.0) || x == 0.0).then_some(pivot))
    }

    /// The same for a try that only has to come nearer: what grows faster than the step can follow is sent the way it goes, and not the wrong one.
    pub(super) fn toward(&self, b: &mut [f64]) -> Option<()> {
        self.divided(b, |pivot, _| Some(pivot.abs()))
    }

    /// `by`: what to divide by, from the pivot and what is divided. None: there is no answer.
    fn divided(&self, b: &mut [f64], by: impl Fn(f64, f64) -> Option<f64>) -> Option<()> {
        for (c, low) in self.low.iter().enumerate() {
            let x = b[c];
            for (r, m) in low {
                b[*r] -= m * x;
            }
        }
        for (c, up) in self.up.iter().enumerate().rev() {
            let x = up.iter().fold(b[c], |x, (i, v)| x - v * b[*i]);
            b[c] = x / by(self.pivots[c], x)?;
        }
        Some(())
    }
}
