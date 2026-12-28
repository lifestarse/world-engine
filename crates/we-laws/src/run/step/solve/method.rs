//! The method: rates and slopes at the start, two stages (one in a rough step), and the error.
use super::super::super::bind::{Bound, Island, What};
use super::super::super::store::{SlotId, Sort, StoreRow};
use super::super::super::world::GapNote;
use super::super::super::{Ms, T0};
use super::super::eval::{
    capacity, is_energy, rates, reach, seat, seconds, temperature, Flags, Point, Rest,
};
use super::super::stretch::Course;
use super::super::Ctx;
use super::clock::{between, reads_clock, sides_after};
use super::factors::Factors;
use super::{allowed, Span, Trial};
use std::collections::{BTreeMap, BTreeSet};

/// The constant of the method: with it a stiff part dies out in one step.
const GAMMA: f64 = 1.0 - std::f64::consts::FRAC_1_SQRT_2;
/// Below this pivot something grows by more than 40 % in one step. Growth that is slower than that is followed to 0.2 %.
const FAST_PIVOT: f64 = 0.9;
/// A smaller error does not hold the next step back.
const SMALL_ERROR: f64 = 1e-2;
/// With one stage, a store whose pivot is above this is damped by at least a third in the step. Only what is damped can have an aim that is
/// passed, and a throw of a single store past its aim needs a pivot of about 2.8.
const STIFF_PIVOT: f64 = 1.5;

/// Where the difference quotient of a store that holds `x` looks, if the store changes by `rate` per second at the start.
///
/// A state is looked at on the side to which it goes. A push at rest is one that drives; on the other side it brakes, and what
/// it does there says nothing of the step. But no state is looked at below its lower limit, where a law may have no value. Stuff and energy
/// are looked at with more in them, because there is nothing below 0.
pub(super) fn beside(row: &StoreRow, x: f64, rate: f64) -> f64 {
    let step = 1e-6 * x.abs().max(row.scale);
    let less = x - step;
    let falls = row.sort == Sort::State && rate < 0.0;
    if falls && row.lo.is_none_or(|lo| less >= lo) {
        less
    } else {
        x + step
    }
}

/// What the slopes know of the ramps of strict conditions. The rates themselves always have them.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Ramps {
    Followed,
    /// Each row keeps the part of itself that it does at the start of the step.
    Held,
}

pub(super) fn has_ramp(law: &Bound) -> bool {
    law.leaves.iter().any(|l| l.ramp)
}

/// The same law, whole as soon as its condition holds.
pub(super) fn without_ramps(law: &Bound) -> Bound {
    let mut law = law.clone();
    law.leaves.iter_mut().for_each(|l| l.ramp = false);
    law
}

/// The step of [`solve`], and whether its amounts are off by something that does not die out: by growth, or because ramps are held.
pub(super) fn work_out(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[(usize, &Flags)],
    span: Span<'_>,
    ramps: Ramps,
    calls: &mut u64,
) -> Option<(Trial, bool)> {
    let isl = ctx.binding.islands.get(island)?;
    let n = isl.moving.len();
    let dt = seconds(span.length_ms);
    let end_ms = span.start_ms.saturating_add(span.length_ms);
    let laws: Vec<(&Bound, &Flags)> = acting
        .iter()
        .map(|(l, f)| Some((ctx.binding.law(*l)?, *f)))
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
    let mut work = |values: &[f64], at_ms: Ms, law: &Bound, flags: &Flags| {
        *calls += 1;
        rates(&Point { ctx, values, at_ms }, law, flags, &mut stack)
    };

    // The rates at the start, all flows in one row.
    let mut gaps = Vec::new();
    let (mut from, mut awake, mut rate0) = (Vec::new(), Vec::new(), Vec::new());
    let mut targets: Vec<Vec<(usize, f64)>> = Vec::new();
    for (law, flags) in &laws {
        from.push(rate0.len());
        let now = work(span.start, span.start_ms, law, flags);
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

    // The laws whose ramps are held, each whole and with its rates at the start.
    let mut whole: Vec<Option<(Bound, Vec<f64>)>> = Vec::with_capacity(laws.len());
    for ((law, flags), awake) in laws.iter().zip(&awake) {
        whole.push(if ramps == Ramps::Held && *awake && has_ramp(law) {
            let law = without_ramps(law);
            let now = work(span.start, span.start_ms, &law, flags).ok()?;
            Some((law, now))
        } else {
            None
        });
    }

    // Their slopes.
    let mut readers = vec![Vec::new(); n];
    for (k, (law, _)) in laws.iter().enumerate().filter(|(k, _)| awake[*k]) {
        for c in law.reads.iter().filter_map(|s| column(*s)) {
            readers[c].push(k);
        }
    }
    let fold = |flows: &[f64]| {
        let mut sum = vec![0.0; n];
        for (to, r) in targets.iter().zip(flows) {
            for (c, x) in to {
                sum[*c] += x * r;
            }
        }
        sum
    };
    let goes = fold(&rate0);
    let mut slopes: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); rate0.len()];
    let mut near = span.start.to_vec();
    for (c, place) in isl.moving.iter().enumerate() {
        if readers[c].is_empty() {
            continue;
        }
        let row = ctx.stores.row(*isl.slots.get(*place)?)?;
        let x = *near.get(*place)?;
        let beside = beside(row, x, goes[c]);
        let apart = beside - x;
        near[*place] = beside;
        for k in &readers[c] {
            let (law, flags) = laws[*k];
            let Ok(v) = work(&near, span.start_ms, law, flags) else {
                continue;
            };
            let now = &rate0[from[*k]..];
            let mut by: Vec<f64> = v.iter().zip(now).map(|(r, r0)| (r - r0) / apart).collect();
            if let Some((law, whole0)) = &whole[*k] {
                let Ok(v) = work(&near, span.start_ms, law, flags) else {
                    continue;
                };
                // A rate is a part of the whole one. Its slope is that part of the slope of the whole, and the slope of the part times the whole;
                // the second is left out here. Where the whole is 0 there is no second.
                for (i, slope) in by.iter_mut().enumerate() {
                    if whole0[i] != 0.0 {
                        *slope = (v[i] - whole0[i]) / apart * (now[i] / whole0[i]);
                    }
                }
            }
            for (i, slope) in (from[*k]..).zip(by) {
                if slope != 0.0 {
                    slopes[i].insert(c, slope);
                }
            }
        }
        near[*place] = x;
    }
    // By time: the change over the whole step.
    let mut drift = vec![0.0; rate0.len()];
    for (k, (law, flags)) in laws.iter().enumerate() {
        if !(awake[k] && law.reads_time) {
            continue;
        }
        if let Ok(v) = work(span.start, end_ms, law, flags) {
            for (i, r) in (from[k]..).zip(v) {
                drift[i] = r - rate0[i];
            }
        }
    }

    let part = if span.rough { 1.0 } else { GAMMA };
    let mut rows: Vec<BTreeMap<usize, f64>> = (0..n).map(|c| BTreeMap::from([(c, 1.0)])).collect();
    for (to, slope) in targets.iter().zip(&slopes) {
        for (r, x) in to {
            for (c, d) in slope {
                *rows[*r].entry(*c).or_insert(0.0) -= part * dt * x * d;
            }
        }
    }
    // Heat counted without what its stuff holds by itself: else what leaves with a heat of formation below 0 looks like heat that grows.
    let mut formed: Vec<(usize, usize, f64)> = Vec::new();
    for w in &isl.warmth {
        let Some(hot) = column(w.heat) else { continue };
        for (s, h, _) in w.kinds.iter().filter(|(_, h, _)| *h != 0.0) {
            formed.extend(column(*s).map(|c| (hot, c, *h)));
        }
    }
    for row in rows.iter_mut() {
        for (hot, c, h) in &formed {
            if let Some(v) = row.get(hot).copied() {
                *row.entry(*c).or_insert(0.0) += h * v;
            }
        }
    }
    for (hot, c, h) in &formed {
        let from: Vec<(usize, f64)> = rows[*c].iter().map(|(x, v)| (*x, *v)).collect();
        for (x, v) in from {
            *rows[*hot].entry(x).or_insert(0.0) -= h * v;
        }
    }
    let factors = Factors::of(rows)?;
    let solved = |b: &mut Vec<f64>| -> Option<()> {
        for (hot, c, h) in &formed {
            b[*hot] -= h * b[*c];
        }
        factors.solve(b)?;
        for (hot, c, h) in &formed {
            b[*hot] += h * b[*c];
        }
        Some(())
    };
    // What a flow becomes when the stores move by `k` per second.
    let along = |i: usize, k: &[f64]| {
        let sum = slopes[i].iter().fold(0.0, |sum, (c, d)| sum + d * k[*c]);
        part * dt * sum
    };

    // First stage.
    let mut flow1: Vec<f64> = rate0
        .iter()
        .zip(&drift)
        .map(|(r, d)| r + part * d)
        .collect();
    let mut k1 = fold(&flow1);
    solved(&mut k1)?;
    let mut moving = factors.pivots.iter().zip(&k1);
    let grows = moving.any(|(pivot, k)| *pivot < FAST_PIVOT && *k != 0.0);
    let lasts = grows || ramps == Ramps::Held;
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
    if span.rough {
        for ((law, _), from) in laws.iter().zip(&from) {
            let own = *from..*from + law.flows.len();
            with_stuff(ctx, isl, law, &rate0[own.clone()], &mut flow1[own]);
        }
        let amounts = by_law(&laws, flow1.iter().map(|f| dt * f));
        let mut all = first.iter().chain(amounts.iter().flatten());
        let sound = all.all(|x| x.is_finite());
        let stiff = stiff(&factors.pivots, &targets, &slopes);
        let damped = damped(dt, n, &targets, &slopes);
        let trial = Trial {
            amounts,
            error: 1.0,
            first,
            stiff: stiff.iter().map(|c| isl.moving[*c]).collect(),
            damped: damped.iter().map(|c| isl.moving[*c]).collect(),
            rough: true,
            gaps,
        };
        return sound.then_some((trial, lasts));
    }

    let mut rate1 = Vec::with_capacity(rate0.len());
    let mut undone = vec![0.0; n];
    for (k, (law, flags)) in laws.iter().enumerate() {
        let flows = from[k]..from[k] + law.flows.len();
        match work(&then, end_ms, law, flags) {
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
    solved(&mut k2)?;
    for (i, f) in flow2.iter_mut().enumerate() {
        *f += along(i, &k2);
    }

    let off: Vec<f64> = k1
        .iter()
        .zip(&k2)
        .zip(&undone)
        .map(|((a, b), u)| 0.5 * dt * (a + b) + u)
        .collect();
    let heats: BTreeSet<SlotId> = isl.warmth.iter().map(|w| w.heat).collect();
    // The largest share that these amounts, by column, are of what is allowed.
    let measure = |off: &[f64]| -> Option<f64> {
        let of = |s: SlotId| column(s).map_or(0.0, |c| off[c]);
        let mut error: f64 = 0.0;
        for (place, e) in isl.moving.iter().zip(off) {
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
        Some(error)
    };
    let mut error = measure(&off)?;

    // What rates that read a clock do between both ends.
    let timed: Vec<usize> = (0..laws.len())
        .filter(|k| !span.last && awake[*k] && laws[*k].0.reads_time)
        .filter(|k| laws[*k].0.flows.iter().any(|f| reads_clock(ctx, f)))
        .collect();
    if !timed.is_empty() {
        let course = Course {
            ctx,
            island,
            start_ms: span.start_ms,
            length_ms: span.length_ms,
            start: span.start,
            end: &then,
            first: &first,
        };
        let flows: usize = timed.iter().map(|k| laws[*k].0.flows.len()).sum();
        let goal = error.max(SMALL_ERROR) / flows as f64;
        let mut missed = vec![0.0; n];
        let mut loose = 0.0;
        for k in timed {
            let (law, flags) = laws[k];
            let mut left = flags.sides.as_deref();
            let mut sure = true;
            for (f, to) in law.flows.iter().zip(&targets[from[k]..]) {
                let sides = left;
                left = sides_after(&course, &f.rate, sides)?;
                if !reads_clock(ctx, f) {
                    continue;
                }
                // What is left of one unit at the end of the step: the method damps it as it damps the rates.
                let mut unit = vec![0.0; n];
                for (c, x) in to {
                    unit[*c] += x;
                }
                factors.solve(&mut unit)?;
                let weight = measure(&unit)?;
                if weight == 0.0 {
                    continue;
                }
                let found = between(&course, &f.rate, sides, weight, goal, calls)?;
                for (m, x) in missed.iter_mut().zip(&unit) {
                    *m += found.missed * x;
                }
                loose += found.off * weight;
                sure &= found.sure;
            }
            if !sure {
                gaps.push(GapNote {
                    at: law.key.clone(),
                    sort: "unbounded".to_string(),
                    text: "no bound was found for a rate that reads a clock; it was only looked at in places"
                        .to_string(),
                });
            }
        }
        let missed = measure(&missed)? + loose;
        if !missed.is_finite() {
            return None;
        }
        error = error.max(missed);
    }
    let both = flow1.iter().zip(&flow2);
    let amounts = by_law(&laws, both.map(|(a, b)| dt * (1.5 * a + 0.5 * b)));
    let sound = |v: &Vec<f64>| v.iter().all(|x| x.is_finite());
    let all_sound = error.is_finite() && sound(&off) && sound(&first) && amounts.iter().all(sound);
    let trial = Trial {
        amounts,
        error,
        first,
        stiff: BTreeSet::new(),
        damped: BTreeSet::new(),
        rough: false,
        gaps,
    };
    all_sound.then_some((trial, lasts && error > 1.0))
}

/// The amounts of all flows in one row, cut into those of each law.
fn by_law(laws: &[(&Bound, &Flags)], mut all: impl Iterator<Item = f64>) -> Vec<Vec<f64>> {
    let own = laws.iter().map(|(law, _)| law.flows.len());
    own.map(|n| all.by_ref().take(n).collect()).collect()
}

/// Heat that goes with stuff follows the flow that moves the stuff. Here it gets the amount that belongs to what really moves, at the
/// temperature that the giver has at the start: so what stays behind keeps its temperature. `start` are the rates of the law at the
/// start. If the stuff did not move there, or turned round since, the giver of the start says nothing, and the flow stays as it is.
///
/// Only a pair of heat that is not noted in [`Bound::heat`] goes with stuff. All else stays as it is: speeds and work, height, and heat that passes
/// by itself.
fn with_stuff(ctx: &Ctx<'_>, isl: &Island, law: &Bound, start: &[f64], flows: &mut [f64]) {
    let of_a_node = |s: SlotId| isl.warmth.iter().any(|w| w.heat == s);
    let mut stuff = None;
    for (i, f) in law.flows.iter().enumerate() {
        match &f.what {
            What::Turn { .. } => {
                stuff = Some(i);
                continue;
            }
            What::Pair { .. } if !is_energy(ctx, &f.what) => {
                stuff = Some(i);
                continue;
            }
            What::Pair { from, to, .. } if of_a_node(*from) || of_a_node(*to) => {}
            _ => continue,
        }
        if law.heat.iter().any(|h| h.flow == i) {
            continue;
        }
        let Some(stuff) = stuff.filter(|s| start[*s] * flows[*s] > 0.0) else {
            continue;
        };
        let each = start[i] / start[stuff];
        if each.is_finite() {
            flows[i] = each * flows[stuff];
        }
    }
}

/// The columns that are damped fast (a pivot above [`STIFF_PIVOT`]), and those that follow one that is, also through others: a flow that reaches them
/// has a slope by it. `targets` and `slopes` by flow, as in [`work_out`].
pub(super) fn stiff(
    pivots: &[f64],
    targets: &[Vec<(usize, f64)>],
    slopes: &[BTreeMap<usize, f64>],
) -> BTreeSet<usize> {
    let fast = pivots.iter().enumerate().filter(|(_, p)| **p > STIFF_PIVOT);
    let mut found: BTreeSet<usize> = fast.map(|(c, _)| c).collect();
    loop {
        let before = found.len();
        for (to, slope) in targets.iter().zip(slopes) {
            if slope.keys().any(|c| found.contains(c)) {
                found.extend(to.iter().map(|(c, _)| *c));
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// The columns that are damped fast by the flows that reach them. A flow damps itself if what it brings to its stores makes it smaller; each of its
/// stores counts with all of that, however many share it. Else a flow over many stores would damp none of them much. What
/// only follows something stiff is not among them. The bound is [`STIFF_PIVOT`], for that is the pivot of a store that stands alone.
pub(super) fn damped(
    dt: f64,
    n: usize,
    targets: &[Vec<(usize, f64)>],
    slopes: &[BTreeMap<usize, f64>],
) -> BTreeSet<usize> {
    let mut pivots = vec![1.0; n];
    for (to, slope) in targets.iter().zip(slopes) {
        let own = to.iter().filter_map(|(c, x)| Some(x * slope.get(c)?));
        let own = own.fold(0.0, |sum, d| sum + dt * d);
        if own < 0.0 {
            to.iter().for_each(|(c, _)| pivots[*c] -= own);
        }
    }
    let fast = pivots.iter().enumerate().filter(|(_, p)| **p > STIFF_PIVOT);
    fast.map(|(c, _)| c).collect()
}
