//! ROS2, a method of second order for stiff equations, with an error estimate (`solve_step` of kernel.py).
use super::super::bind::Bound;
use super::super::store::{SlotId, Sort, StoreRow};
use super::super::world::GapNote;
use super::super::{Ms, T0};
use super::eval::{capacity, rates, reach, seat, seconds, temperature, Flags, Point, Rest};
use super::Ctx;
use std::collections::{BTreeMap, BTreeSet};

/// The constant of the method: with it a stiff part dies out in one step.
const GAMMA: f64 = 1.0 - std::f64::consts::FRAC_1_SQRT_2;
/// A smaller pivot cannot be divided by.
const LEAST_PIVOT: f64 = 1e-9;

/// A step before it is posted.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    /// For each law in `acting` one amount for each of its flows, over the whole step.
    pub amounts: Vec<Vec<f64>>,
    /// The largest error as a share of what is allowed; the step holds up to 1. Of a node with heat it is the error of the temperature
    /// that counts, not that of its heat of formation.
    pub error: f64,
    /// As [`super::stretch::Course::first`], by slot of the island.
    pub first: Vec<f64>,
    pub gaps: Vec<GapNote>,
}

/// Which step is tried.
#[derive(Copy, Clone, Debug)]
pub struct Span<'a> {
    pub start: &'a [f64],
    pub start_ms: Ms,
    pub length_ms: Ms,
    /// No shorter step will be tried.
    pub last: bool,
}

/// What the error of a store is measured by: tol x (scale + 3e-3 |x|), for a state tol x (scale + 1e-3 |x|)
/// (`denom`).
pub fn allowed(row: &StoreRow, x: f64, tol: f64) -> f64 {
    let share = if row.sort == Sort::State { 1e-3 } else { 3e-3 };
    tol * (row.scale + share * x.abs())
}

/// Works out a step with the laws `acting` (places in the binding, with their conditions at the start; running rows whose condition
/// holds).
///
/// Slopes by difference quotients, one store after the other, only for the laws that read it. Time is one of the unknowns: its slope is the
/// change of a rate from the first to the last ms of the step while all stores stand still. The equations are solved sparsely in the order of
/// [`super::super::bind::Island::moving`].
///
/// A law that cannot be worked out at the start rests for the step, with its gap. If it could act at the end of the step, what it leaves undone
/// counts as an error, so that a long step does not sleep through the ms from which it can act. None: a pivot is too small, a number is not
/// finite, or a law that acts at the start cannot be worked out at the second stage and the step is not the `last` one to be tried.
/// `calls` counts the laws worked out.
pub fn solve(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[(usize, &Flags)],
    span: Span<'_>,
    calls: &mut u64,
) -> Option<Trial> {
    let isl = ctx.binding.islands.get(island)?;
    let n = isl.moving.len();
    let dt = seconds(span.length_ms);
    let end_ms = span.start_ms.saturating_add(span.length_ms);
    let laws: Vec<(&Bound, &Flags)> = acting
        .iter()
        .map(|(l, f)| Some((ctx.binding.laws.get(*l)?, *f)))
        .collect::<Option<_>>()?;

    // The column of each store that moves.
    let mut columns = vec![None; isl.slots.len()];
    for (c, place) in isl.moving.iter().enumerate() {
        *columns.get_mut(*place)? = Some(c);
    }
    let column = |s: SlotId| {
        let seat = seat(ctx, s).filter(|seat| seat.island == island)?;
        columns.get(seat.place).copied().flatten()
    };
    let mut stack = Vec::new();
    let mut work = |values: &[f64], at_ms: Ms, k: usize| -> Result<Vec<f64>, Rest> {
        *calls += 1;
        let (law, flags) = laws[k];
        rates(
            &Point { ctx, values, at_ms },
            law,
            &flags.leaves,
            &mut stack,
        )
    };

    // The rates at the start, all flows in one row.
    let mut gaps = Vec::new();
    let (mut from, mut awake, mut rate0) = (Vec::new(), Vec::new(), Vec::new());
    let mut targets: Vec<Vec<(usize, f64)>> = Vec::new();
    for (k, (law, _)) in laws.iter().enumerate() {
        from.push(rate0.len());
        let now = work(span.start, span.start_ms, k);
        awake.push(now.is_ok());
        match now {
            Ok(v) => rate0.extend(v),
            Err(rest) => {
                rate0.extend(law.flows.iter().map(|_| 0.0));
                if let Rest::Gap(gap) = rest {
                    gaps.push(gap);
                }
            }
        }
        for f in &law.flows {
            let mut to = Vec::new();
            reach(&f.what, |s, x| to.extend(column(s).map(|c| (c, x))));
            targets.push(to);
        }
    }

    // Their slopes.
    let mut readers = vec![Vec::new(); n];
    for (k, (law, _)) in laws.iter().enumerate().filter(|(k, _)| awake[*k]) {
        for c in law.reads.iter().filter_map(|s| column(*s)) {
            readers[c].push(k);
        }
    }
    let mut slopes: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); rate0.len()];
    let mut near = span.start.to_vec();
    for (c, place) in isl.moving.iter().enumerate() {
        if readers[c].is_empty() {
            continue;
        }
        let row = ctx.stores.row(*isl.slots.get(*place)?)?;
        let x = *near.get(*place)?;
        let beside = x + 1e-6 * x.abs().max(row.scale);
        let apart = beside - x;
        near[*place] = beside;
        for k in &readers[c] {
            let Ok(v) = work(&near, span.start_ms, *k) else {
                continue;
            };
            for (i, r) in (from[*k]..).zip(v) {
                let slope = (r - rate0[i]) / apart;
                if slope != 0.0 {
                    slopes[i].insert(c, slope);
                }
            }
        }
        near[*place] = x;
    }
    // By time: the change over the whole step.
    let mut drift = vec![0.0; rate0.len()];
    for (k, (law, _)) in laws.iter().enumerate() {
        if !(awake[k] && law.reads_time) {
            continue;
        }
        if let Ok(v) = work(span.start, end_ms, k) {
            for (i, r) in (from[k]..).zip(v) {
                drift[i] = r - rate0[i];
            }
        }
    }

    let mut rows: Vec<BTreeMap<usize, f64>> = (0..n).map(|c| BTreeMap::from([(c, 1.0)])).collect();
    for (to, slope) in targets.iter().zip(&slopes) {
        for (r, x) in to {
            for (c, d) in slope {
                *rows[*r].entry(*c).or_insert(0.0) -= GAMMA * dt * x * d;
            }
        }
    }
    let factors = Factors::of(rows)?;
    let fold = |flows: &[f64]| {
        let mut sum = vec![0.0; n];
        for (to, r) in targets.iter().zip(flows) {
            for (c, x) in to {
                sum[*c] += x * r;
            }
        }
        sum
    };
    // What a flow becomes when the stores move by `k` per second.
    let along = |i: usize, k: &[f64]| {
        let sum = slopes[i].iter().fold(0.0, |sum, (c, d)| sum + d * k[*c]);
        GAMMA * dt * sum
    };

    // First stage.
    let mut flow1: Vec<f64> = rate0
        .iter()
        .zip(&drift)
        .map(|(r, d)| r + GAMMA * d)
        .collect();
    let mut k1 = fold(&flow1);
    factors.solve(&mut k1);
    for (i, f) in flow1.iter_mut().enumerate() {
        *f += along(i, &k1);
    }

    // Second stage.
    let mut then = span.start.to_vec();
    let mut first = vec![0.0; span.start.len()];
    for (place, k) in isl.moving.iter().zip(&k1) {
        *then.get_mut(*place)? += dt * k;
        first[*place] = dt * k;
    }
    let mut rate1 = Vec::with_capacity(rate0.len());
    let mut undone = vec![0.0; n];
    for (k, (law, _)) in laws.iter().enumerate() {
        let flows = from[k]..from[k] + law.flows.len();
        match work(&then, end_ms, k) {
            Ok(v) if awake[k] => rate1.extend(v),
            Ok(v) => {
                for (to, r) in targets[flows.clone()].iter().zip(v) {
                    for (c, x) in to {
                        undone[*c] += 0.5 * dt * x * r;
                    }
                }
                rate1.extend(flows.map(|_| 0.0));
            }
            Err(_) if awake[k] && !span.last => return None,
            Err(_) => rate1.extend_from_slice(&rate0[flows]),
        }
    }
    let mut flow2: Vec<f64> = rate1
        .iter()
        .zip(&flow1)
        .zip(&drift)
        .map(|((r, f), d)| r - 2.0 * f - GAMMA * d)
        .collect();
    let mut k2 = fold(&flow2);
    factors.solve(&mut k2);
    for (i, f) in flow2.iter_mut().enumerate() {
        *f += along(i, &k2);
    }

    let off: Vec<f64> = k1
        .iter()
        .zip(&k2)
        .zip(&undone)
        .map(|((a, b), u)| 0.5 * dt * (a + b) + u)
        .collect();
    let of = |s: SlotId| column(s).map_or(0.0, |c| off[c]);
    let heats: BTreeSet<SlotId> = isl.warmth.iter().map(|w| w.heat).collect();
    let mut error: f64 = 0.0;
    for (place, e) in isl.moving.iter().zip(&off) {
        let slot = *isl.slots.get(*place)?;
        if !heats.contains(&slot) {
            let most = allowed(ctx.stores.row(slot)?, span.start[*place], ctx.tol);
            error = error.max(e.abs() / most);
        }
    }
    for w in &isl.warmth {
        // A node that was empty is measured by what it holds afterwards.
        let filled = capacity(ctx, span.start, w) > 0.0;
        let values = if filled { span.start } else { then.as_slice() };
        let Some(t) = temperature(ctx, values, w) else {
            continue;
        };
        let kinds = w.kinds.iter();
        let formed = kinds.fold(0.0, |sum, (s, h, c)| sum + of(*s) * (h + c * (t - T0)));
        let holds = capacity(ctx, values, w) + 1e-2 * w.capacity0;
        let most = ctx.tol * (0.3 + 3e-3 * t.abs());
        error = error.max((of(w.heat) - formed).abs() / holds / most);
    }

    let mut amounts: Vec<Vec<f64>> = Vec::with_capacity(laws.len());
    let mut both = flow1.iter().zip(&flow2);
    for (law, _) in &laws {
        let own = both.by_ref().take(law.flows.len());
        amounts.push(own.map(|(a, b)| dt * (1.5 * a + 0.5 * b)).collect());
    }
    let sound = |v: &Vec<f64>| v.iter().all(|x| x.is_finite());
    let all_sound = error.is_finite() && sound(&off) && sound(&first) && amounts.iter().all(sound);
    all_sound.then_some(Trial {
        amounts,
        error,
        first,
        gaps,
    })
}

/// A sparse matrix taken apart into two triangles, in the order in which its rows stand.
struct Factors {
    /// By column: the rows below, and how much of this row goes off them.
    low: Vec<Vec<(usize, f64)>>,
    pivots: Vec<f64>,
    /// By row: the columns after the pivot.
    up: Vec<Vec<(usize, f64)>>,
}

impl Factors {
    /// None: a pivot is too small.
    fn of(mut rows: Vec<BTreeMap<usize, f64>>) -> Option<Factors> {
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

    fn solve(&self, b: &mut [f64]) {
        for (c, low) in self.low.iter().enumerate() {
            let x = b[c];
            for (r, m) in low {
                b[*r] -= m * x;
            }
        }
        for (c, up) in self.up.iter().enumerate().rev() {
            let x = up.iter().fold(b[c], |x, (i, v)| x - v * b[*i]);
            b[c] = x / self.pivots[c];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sparse_system_is_solved() {
        let rows = vec![
            BTreeMap::from([(0, 4.0), (2, 1.0)]),
            BTreeMap::from([(1, 3.0), (2, -1.0)]),
            BTreeMap::from([(0, 1.0), (1, 2.0), (2, 5.0)]),
        ];
        let x = [1.0, -2.0, 3.0];
        let mut b: Vec<f64> = rows
            .iter()
            .map(|r| r.iter().map(|(c, v)| v * x[*c]).sum())
            .collect();
        Factors::of(rows).unwrap().solve(&mut b);
        for (got, want) in b.iter().zip(x) {
            assert!((got - want).abs() < 1e-14, "{got} {want}");
        }
        let flat = vec![
            BTreeMap::from([(0, 1.0), (1, 1.0)]),
            BTreeMap::from([(0, 1.0), (1, 1.0)]),
        ];
        assert!(Factors::of(flat).is_none());
    }
}
