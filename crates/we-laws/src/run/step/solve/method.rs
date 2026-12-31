//! The method: rates and slopes at the start, two stages (one in a rough step), and the error.
use super::super::super::bind::{Bound, Island, What};
use super::super::super::gauge::Warmth;
use super::super::super::motion::Mover;
use super::super::super::store::{SlotId, Sort, StoreRow};
use super::super::super::world::GapNote;
use super::super::super::{Ms, T0};
use super::super::eval::{
    capacity, is_energy, rates_seen, reach, seat, seconds, temperature, Flags, Point, Rest, Seen,
};
use super::super::stretch::Course;
use super::super::Ctx;
use super::clock::{between, reads_clock, sides_after};
use super::factors::Factors;
use super::inside::inside;
use super::{allowed, allowed_heat, Span, Trial};
use std::collections::{BTreeMap, BTreeSet};

/// The constant of the method: with it a stiff part dies out in one step.
pub(super) const GAMMA: f64 = 1.0 - std::f64::consts::FRAC_1_SQRT_2;
/// Below this pivot something grows by more than 40 % in one step. Growth that is slower than that is followed to 0.2 %.
const FAST_PIVOT: f64 = 0.9;
/// A smaller error does not hold the next step back.
const SMALL_ERROR: f64 = 1e-2;
/// A step that changes less than this many times its error goes nowhere: the stores are thrown to and fro around a balance.
const THROWN: f64 = 4.0;
/// With one stage, a store whose pivot is above this is damped by at least a third in the step. Only what is damped can have an aim that is
/// passed, and a throw of a single store past its aim needs a pivot of about 2.8.
const STIFF_PIVOT: f64 = 1.5;

/// A node that holds less than this share of its first heat capacity is as good as gone, and its temperature counts for less and less. The share is
/// small because the laws go on in what is left: with 1e-2 the last film of a tub that dried up went through 430 K and 1 K, and what lived in it died.
const GONE: f64 = 1e-7;
/// The same share for a node that still holds most of what it did ([`drained`]).
const ORDINARY: f64 = 1e-2;
/// The step of a difference quotient beside what a film holds.
const FILM: f64 = 1e-6;
/// The most that the step of a difference quotient warms a node, K, or as a share of its temperature if that is more: beside 1e34 K a step of so
/// many K is lost in the last digit.
const WARMER: f64 = 0.05;
const WARMER_SHARE: f64 = 1e-7;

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

/// The laws that act on an island as equations: one column for each store that moves, one row for each flow.
pub(super) struct System<'a> {
    pub(super) ctx: &'a Ctx<'a>,
    pub(super) island: usize,
    pub(super) isl: &'a Island,
    pub(super) laws: Vec<(&'a Bound, &'a Flags)>,
    /// By place in the island.
    columns: Vec<Option<usize>>,
    /// By law: its first flow.
    pub(super) from: Vec<usize>,
    /// By flow: the columns that it reaches, with what comes there for one unit.
    pub(super) targets: Vec<Vec<(usize, f64)>>,
    heats: BTreeSet<SlotId>,
    /// The column of a heat, that of a kind in its node, and the heat of formation of the kind.
    formed: Vec<(usize, usize, f64)>,
}

impl<'a> System<'a> {
    pub(super) fn of(
        ctx: &'a Ctx<'a>,
        island: usize,
        acting: &[(usize, &'a Flags)],
    ) -> Option<System<'a>> {
        let isl = ctx.binding.islands.get(island)?;
        let laws: Vec<(&Bound, &Flags)> = acting
            .iter()
            .map(|(l, f)| Some((ctx.binding.law(*l)?, *f)))
            .collect::<Option<_>>()?;
        let mut columns = vec![None; isl.slots.len()];
        for (c, place) in isl.moving.iter().enumerate() {
            *columns.get_mut(*place)? = Some(c);
        }
        let mut out = System {
            ctx,
            island,
            isl,
            laws,
            columns,
            from: Vec::new(),
            targets: Vec::new(),
            heats: isl.warmth.iter().map(|w| w.heat).collect(),
            formed: Vec::new(),
        };
        for (law, _) in &out.laws {
            out.from.push(out.targets.len());
            for f in &law.flows {
                let mut to = Vec::new();
                reach(&f.what, |s, x| to.extend(out.column(s).map(|c| (c, x))));
                out.targets.push(to);
            }
        }
        // Heat counted without what its stuff holds by itself: else what leaves with a heat of formation below 0 looks like heat that grows.
        for w in &isl.warmth {
            let Some(hot) = out.column(w.heat) else {
                continue;
            };
            for (s, h, _) in w.kinds.iter().filter(|(_, h, _)| *h != 0.0) {
                out.formed.extend(out.column(*s).map(|c| (hot, c, *h)));
            }
        }
        Some(out)
    }

    /// The column of a store that moves.
    pub(super) fn column(&self, s: SlotId) -> Option<usize> {
        let seat = seat(self.ctx, s).filter(|seat| seat.island == self.island)?;
        self.columns.get(seat.place).copied().flatten()
    }

    /// The flows of a law in a row of all flows.
    pub(super) fn own(&self, k: usize) -> std::ops::Range<usize> {
        self.from[k]..self.from[k] + self.laws[k].0.flows.len()
    }

    /// What these flows bring to each column.
    pub(super) fn fold(&self, flows: &[f64]) -> Vec<f64> {
        let mut sum = vec![0.0; self.isl.moving.len()];
        for (to, r) in self.targets.iter().zip(flows) {
            for (c, x) in to {
                sum[*c] += x * r;
            }
        }
        sum
    }

    /// The slopes of all flows at `values`, by flow and column, from the rates there. `whole`: the laws whose ramps are held, each whole and with
    /// its rates there. A law that is not `awake` has none. `near_ends`: also what is far below the scale of its store has the slope at its place.
    pub(super) fn slopes(
        &self,
        values: &[f64],
        at_ms: Ms,
        now: &[f64],
        awake: &[bool],
        whole: &[Option<(Bound, Vec<f64>)>],
        near_ends: bool,
        calls: &mut u64,
    ) -> Option<Vec<BTreeMap<usize, f64>>> {
        let mut stack = Vec::new();
        let mut work = |values: &[f64], seen: &Seen, law: &Bound, flags: &Flags| {
            *calls += 1;
            let ctx = self.ctx;
            rates_seen(&Point { ctx, values, at_ms }, seen, law, flags, &mut stack)
        };
        let mut readers = vec![Vec::new(); self.isl.moving.len()];
        for (k, (law, _)) in self.laws.iter().enumerate().filter(|(k, _)| awake[*k]) {
            for c in law.reads.iter().filter_map(|s| self.column(*s)) {
                readers[c].push(k);
            }
        }
        let goes = self.fold(now);
        let mut slopes: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); now.len()];
        let mut near = values.to_vec();
        for (c, place) in self.isl.moving.iter().enumerate() {
            if readers[c].is_empty() {
                continue;
            }
            let slot = *self.isl.slots.get(*place)?;
            let row = self.ctx.stores.row(slot)?;
            let x = *near.get(*place)?;
            let mut beside = beside(row, x, goes[c]);
            // A film has to be looked at by steps that are small beside the film itself.
            if near_ends && x > 0.0 && beside - x > FILM * x {
                beside = x + FILM * x;
            }
            // And a node by steps that hardly warm it, however little it still holds of what its heat was measured by.
            // One that holds what it did is looked at as far off as any store: that slope lies nearer to the way it goes.
            let hot = self.isl.warmth.iter().find(|w| w.heat == slot);
            if let Some(w) = hot.filter(|w| drained(self.ctx, values, w)) {
                let t = temperature(self.ctx, values, w).map_or(0.0, f64::abs);
                let most = WARMER.max(WARMER_SHARE * t) * capacity(self.ctx, values, w);
                if most > 0.0 && (beside - x).abs() > most {
                    beside = x + most.copysign(beside - x);
                }
            }
            let apart = beside - x;
            near[*place] = beside;
            let seen = Seen::nothing();
            for k in &readers[c] {
                let (law, flags) = self.laws[*k];
                let Ok(v) = work(&near, &seen, law, flags) else {
                    continue;
                };
                let own = &now[self.from[*k]..];
                let mut by: Vec<f64> = v.iter().zip(own).map(|(r, r0)| (r - r0) / apart).collect();
                if let Some((law, whole0)) = whole.get(*k).and_then(Option::as_ref) {
                    let Ok(v) = work(&near, &seen, law, flags) else {
                        continue;
                    };
                    // A rate is a part of the whole one. Its slope is that part of the slope of the whole, and the slope of the part times the whole;
                    // the second is left out here. Where the whole is 0 there is no second.
                    for (i, slope) in by.iter_mut().enumerate() {
                        if whole0[i] != 0.0 {
                            *slope = (v[i] - whole0[i]) / apart * (own[i] / whole0[i]);
                        }
                    }
                }
                for (i, slope) in (self.from[*k]..).zip(by) {
                    if slope != 0.0 {
                        slopes[i].insert(c, slope);
                    }
                }
            }
            near[*place] = x;
        }
        Some(slopes)
    }

    /// The equations of a stage that lasts `part` seconds, taken apart.
    pub(super) fn factors(&self, part: f64, slopes: &[BTreeMap<usize, f64>]) -> Option<Factors> {
        let n = self.isl.moving.len();
        let mut rows: Vec<BTreeMap<usize, f64>> =
            (0..n).map(|c| BTreeMap::from([(c, 1.0)])).collect();
        for (to, slope) in self.targets.iter().zip(slopes) {
            for (r, x) in to {
                for (c, d) in slope {
                    *rows[*r].entry(*c).or_insert(0.0) -= part * x * d;
                }
            }
        }
        for row in rows.iter_mut() {
            for (hot, c, h) in &self.formed {
                if let Some(v) = row.get(hot).copied() {
                    *row.entry(*c).or_insert(0.0) += h * v;
                }
            }
        }
        for (hot, c, h) in &self.formed {
            let from: Vec<(usize, f64)> = rows[*c].iter().map(|(x, v)| (*x, *v)).collect();
            for (x, v) in from {
                *rows[*hot].entry(x).or_insert(0.0) -= h * v;
            }
        }
        Factors::of(rows)
    }

    /// Solves the equations of [`System::factors`].
    pub(super) fn solved(&self, factors: &Factors, b: &mut [f64]) -> Option<()> {
        self.unformed(b, |b| factors.solve(b))
    }

    /// The same by [`Factors::toward`].
    pub(super) fn toward(&self, factors: &Factors, b: &mut [f64]) -> Option<()> {
        self.unformed(b, |b| factors.toward(b))
    }

    /// Does this with heat counted without what its stuff holds by itself.
    fn unformed(&self, b: &mut [f64], f: impl FnOnce(&mut [f64]) -> Option<()>) -> Option<()> {
        for (hot, c, h) in &self.formed {
            b[*hot] -= h * b[*c];
        }
        f(b)?;
        for (hot, c, h) in &self.formed {
            b[*hot] += h * b[*c];
        }
        Some(())
    }

    /// The largest share that these amounts, by column, are of what is allowed. `then`: what the stores hold afterwards.
    pub(super) fn measure(&self, start: &[f64], then: &[f64], off: &[f64]) -> Option<f64> {
        let (ctx, isl) = (self.ctx, self.isl);
        let mut error: f64 = 0.0;
        for (place, e) in isl.moving.iter().zip(off) {
            let slot = *isl.slots.get(*place)?;
            if !self.heats.contains(&slot) {
                let most = allowed(ctx.stores.row(slot)?, start[*place], ctx.tol);
                error = error.max(e.abs() / most);
            }
        }
        for w in &isl.warmth {
            // A node that was empty is measured by what it holds afterwards.
            let filled = capacity(ctx, start, w) > 0.0;
            let values = if filled { start } else { then };
            let share = if drained(ctx, values, w) {
                GONE
            } else {
                ORDINARY
            };
            error = error.max(self.warmer(w, values, off, share * w.capacity0));
        }
        Some(error)
    }

    /// The largest share that the change of a temperature by these amounts is of what is allowed, however little a node holds of `values`.
    pub(super) fn measure_heat(&self, values: &[f64], off: &[f64]) -> f64 {
        let nodes = self.isl.warmth.iter();
        nodes.fold(0.0, |most, w| most.max(self.warmer(w, values, off, 0.0)))
    }

    /// The change of the temperature of one node as a share of what is allowed. `spare`: heat capacity that is counted to what it holds. 0 if it is
    /// empty.
    fn warmer(&self, w: &Warmth, values: &[f64], off: &[f64], spare: f64) -> f64 {
        let ctx = self.ctx;
        let Some(t) = temperature(ctx, values, w) else {
            return 0.0;
        };
        let of = |s: SlotId| self.column(s).map_or(0.0, |c| off[c]);
        let kinds = w.kinds.iter();
        let formed = kinds.fold(0.0, |sum, (s, h, c)| sum + of(*s) * (h + c * (t - T0)));
        let holds = capacity(ctx, values, w) + spare;
        let most = allowed_heat(t, ctx.tol);
        (of(w.heat) - formed).abs() / holds / most
    }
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
    let system = System::of(ctx, island, acting)?;
    let System {
        isl,
        laws,
        from,
        targets,
        ..
    } = &system;
    let n = isl.moving.len();
    let dt = seconds(span.length_ms);
    let end_ms = span.start_ms.saturating_add(span.length_ms);
    let mut stack = Vec::new();
    let mut work = |calls: &mut u64, at: &Point<'_>, seen: &Seen, law: &Bound, flags: &Flags| {
        *calls += 1;
        rates_seen(at, seen, law, flags, &mut stack)
    };
    let point = |values, at_ms| Point { ctx, values, at_ms };
    let begins = (&point(span.start, span.start_ms), &Seen::nothing());

    // The rates at the start, all flows in one row.
    let mut gaps = Vec::new();
    let (mut awake, mut rate0) = (Vec::new(), Vec::new());
    for (law, flags) in laws {
        let now = work(calls, begins.0, begins.1, law, flags);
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
    }

    // The laws whose ramps are held, each whole and with its rates at the start.
    let mut whole: Vec<Option<(Bound, Vec<f64>)>> = Vec::with_capacity(laws.len());
    for ((law, flags), awake) in laws.iter().zip(&awake) {
        whole.push(if ramps == Ramps::Held && *awake && has_ramp(law) {
            let law = without_ramps(law);
            let now = work(calls, begins.0, begins.1, &law, flags).ok()?;
            Some((law, now))
        } else {
            None
        });
    }

    let slopes = system.slopes(
        span.start,
        span.start_ms,
        &rate0,
        &awake,
        &whole,
        false,
        calls,
    )?;
    // By time: the change over the whole step.
    let mut drift = vec![0.0; rate0.len()];
    let late = (&point(span.start, end_ms), &Seen::nothing());
    for (k, (law, flags)) in laws.iter().enumerate() {
        if !(awake[k] && law.reads_time) {
            continue;
        }
        if let Ok(v) = work(calls, late.0, late.1, law, flags) {
            for (i, r) in (from[k]..).zip(v) {
                drift[i] = r - rate0[i];
            }
        }
    }

    let part = if span.rough { 1.0 } else { GAMMA };
    // The stages of [`inside`], from what the first stage says per second. Only where a store is nearly empty, or `nearly` gets so in the step.
    let solves = !span.rough && ramps == Ramps::Followed;
    let film = holds_a_film(ctx, isl, span.start);
    let real = |k1: &[f64], nearly: bool, calls: &mut u64| {
        let tries = solves && (film || nearly) && !runs_empty(ctx, isl, span.start, k1, dt);
        let found = tries.then(|| inside(&system, span, &awake, k1, calls));
        let found = found.flatten()?;
        let gaps = gaps.clone();
        Some((Trial { gaps, ..found }, false))
    };
    // By the slopes of the start something grows faster than the step can follow. Where the step ends it may not.
    let still = vec![0.0; n];
    let Some(factors) = system.factors(part * dt, &slopes) else {
        return real(&still, false, calls);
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
    let mut k1 = system.fold(&flow1);
    if system.solved(&factors, &mut k1).is_none() {
        return real(&still, false, calls);
    }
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
        for (k, (law, _)) in laws.iter().enumerate() {
            let own = system.own(k);
            with_stuff(ctx, isl, law, &rate0[own.clone()], &mut flow1[own]);
        }
        let amounts = by_law(laws, flow1.iter().map(|f| dt * f));
        let mut all = first.iter().chain(amounts.iter().flatten());
        let sound = all.all(|x| x.is_finite());
        let stiff = stiff(&factors.pivots, targets, &slopes);
        let damped = damped(dt, n, targets, &slopes);
        let trial = Trial {
            amounts,
            error: 1.0,
            first,
            stiff: stiff.iter().map(|c| isl.moving[*c]).collect(),
            damped: damped.iter().map(|c| isl.moving[*c]).collect(),
            rough: true,
            balanced: false,
            gaps,
        };
        return sound.then_some((trial, lasts));
    }

    // The slopes of the start are of no use in two cases, and a shorter step does not help. The second stage has looked far down in a store, or below its
    // end: what it found there may say nothing of the way. Or the error is larger than all that happens: the stores are thrown to and fro
    // around a balance that they never reach.
    let nearly = empties(ctx, isl, span.start, &then);
    let mut rate1 = Vec::with_capacity(rate0.len());
    let mut undone = vec![0.0; n];
    let ends = (&point(&then, end_ms), &Seen::nothing());
    for (k, (law, flags)) in laws.iter().enumerate() {
        let flows = system.own(k);
        match work(calls, ends.0, ends.1, law, flags) {
            Ok(v) if awake[k] => rate1.extend(v),
            Ok(v) => {
                for (to, r) in targets[flows.clone()].iter().zip(v) {
                    for (c, x) in to {
                        undone[*c] += 0.5 * dt * x * r;
                    }
                }
                rate1.extend(flows.map(|_| 0.0));
            }
            Err(_) if awake[k] && !span.last => {
                return nearly.then(|| real(&k1, nearly, calls)).flatten();
            }
            Err(_) => rate1.extend_from_slice(&rate0[flows]),
        }
    }
    let mut flow2: Vec<f64> = rate1
        .iter()
        .zip(&flow1)
        .zip(&drift)
        .map(|((r, f), d)| r - 2.0 * f - GAMMA * d)
        .collect();
    let mut k2 = system.fold(&flow2);
    system.solved(&factors, &mut k2)?;
    for (i, f) in flow2.iter_mut().enumerate() {
        *f += along(i, &k2);
    }

    let off: Vec<f64> = k1
        .iter()
        .zip(&k2)
        .zip(&undone)
        .map(|((a, b), u)| 0.5 * dt * (a + b) + u)
        .collect();
    let measure = |off: &[f64]| system.measure(span.start, &then, off);
    let mut error = measure(&off)?;
    let does = |(a, b): (&f64, &f64)| dt * (1.5 * a + 0.5 * b);
    let change: Vec<f64> = k1.iter().zip(&k2).map(does).collect();
    let throws = error > SMALL_ERROR && measure(&change)? < THROWN * error;
    if throws || ((nearly || span.last) && !(error <= 1.0)) {
        if let Some(found) = real(&k1, nearly, calls) {
            return Some(found);
        }
    }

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
                system.solved(&factors, &mut unit)?;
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
    let amounts = by_law(laws, both.map(|(a, b)| dt * (1.5 * a + 0.5 * b)));
    let sound = |v: &Vec<f64>| v.iter().all(|x| x.is_finite());
    let all_sound = error.is_finite() && sound(&off) && sound(&first) && amounts.iter().all(sound);
    let trial = Trial {
        amounts,
        error,
        first,
        stiff: BTreeSet::new(),
        damped: BTreeSet::new(),
        rough: false,
        balanced: false,
        gaps,
    };
    all_sound.then_some((trial, lasts && error > 1.0))
}

/// Does a node hold less than half of its first heat capacity? The care for the last films is for such a one; any other is worked out as if there were none.
fn drained(ctx: &Ctx<'_>, values: &[f64], w: &Warmth) -> bool {
    capacity(ctx, values, w) < 0.5 * w.capacity0
}

/// Does something that moves lose half its inertia or more in this step? What is left of it is a crumb and in no balance: solved at its own end it would
/// be pushed for ever, faster the less is left of it.
fn runs_empty(ctx: &Ctx<'_>, isl: &Island, start: &[f64], k1: &[f64], dt: f64) -> bool {
    if isl.movers.is_empty() {
        return false;
    }
    let mut then = start.to_vec();
    for (place, k) in isl.moving.iter().zip(k1) {
        then[*place] += dt * k;
    }
    // An inertia reads no clock.
    let inertia = |m: &Mover, values: &[f64]| {
        m.inertia.read(&Point {
            ctx,
            values,
            at_ms: 0,
        })
    };
    let halves = |m: &Mover| match (inertia(m, start), inertia(m, &then)) {
        (Ok(before), Ok(after)) => after <= 0.5 * before,
        _ => true,
    };
    isl.movers.iter().any(halves)
}

/// Does a store with a lower limit hold something, but less than its scale?
fn holds_a_film(ctx: &Ctx<'_>, isl: &Island, start: &[f64]) -> bool {
    isl.moving.iter().any(|place| {
        let row = isl.slots.get(*place).and_then(|s| ctx.stores.row(*s));
        let (Some(row), Some(x)) = (row, start.get(*place)) else {
            return false;
        };
        row.lo.is_some_and(|lo| *x > lo && x - lo < row.scale)
    })
}

/// Does a store with a lower limit lose more than half of what lies above it on the way from `start` to `then`?
fn empties(ctx: &Ctx<'_>, isl: &Island, start: &[f64], then: &[f64]) -> bool {
    isl.moving.iter().any(|place| {
        let lo = isl.slots.get(*place).and_then(|s| ctx.stores.row(*s)?.lo);
        let (Some(lo), Some(x), Some(y)) = (lo, start.get(*place), then.get(*place)) else {
            return false;
        };
        *x > lo && y - lo < 0.5 * (x - lo)
    })
}

/// The amounts of all flows in one row, cut into those of each law.
pub(super) fn by_law(
    laws: &[(&Bound, &Flags)],
    mut all: impl Iterator<Item = f64>,
) -> Vec<Vec<f64>> {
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
