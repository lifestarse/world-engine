//! ROS2, a method of second order for stiff equations, with an error estimate (`solve_step` of kernel.py).
use super::super::bind::{Bound, Flow, Island, Pulse, What};
use super::super::motion::Inertia;
use super::super::store::{SlotId, Sort, StoreRow};
use super::super::world::GapNote;
use super::super::{Ms, T0};
use super::eval::{
    capacity, flags, gauge, is_energy, level, rates, reach, seat, seconds, temperature, Flags,
    OnSide, Point, Rest,
};
use super::stretch::Course;
use super::Ctx;
use crate::expr::code::{Code, Op};
use crate::expr::line::Val;
use crate::expr::run::{run, Arith, Env};
use std::collections::{BTreeMap, BTreeSet};

/// The constant of the method: with it a stiff part dies out in one step.
const GAMMA: f64 = 1.0 - std::f64::consts::FRAC_1_SQRT_2;
/// A smaller pivot cannot be divided by.
const LEAST_PIVOT: f64 = 1e-9;
/// Below this pivot something grows by more than 40 % in one step. Growth that is slower than that is followed to 0.2 %.
const FAST_PIVOT: f64 = 0.9;
/// Pieces into which a step is cut at most to find what a rate does between its ends.
const PIECES: usize = 200;
/// A smaller error does not hold the next step back.
const SMALL_ERROR: f64 = 1e-2;
/// In a step of any length, two stages let a row that damps and stays whole do at most 1.43 times what one stage lets it do. More than
/// this is a throw.
const THROW: f64 = 1.5;
/// With one stage, a store whose pivot is above this is damped by at least a third in the step. Only what is damped can have an aim that is
/// passed, and a throw of a single store past its aim needs a pivot of about 2.8.
const STIFF_PIVOT: f64 = 1.5;
/// The share of a step over which the slope along it is taken ([`straight`]).
const NUDGE: f64 = 1e-6;
/// A rate of which no more than this share is left counts as cut off to nearly 0 ([`stop`]).
const SPENT: f64 = 0.01;
/// Into so many parts the way of a store is cut to find where it stops, and the part in which it stops again, [`ZOOMS`] times in all.
/// A power of two, so that the places are exact.
const PARTS: u32 = 16;
const ZOOMS: u32 = 5;

/// A step before it is posted.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    /// For each law in `acting` one amount for each of its flows, over the whole step.
    pub amounts: Vec<Vec<f64>>,
    /// The largest error as a share of what is allowed; the step holds up to 1. Of a node with heat it is the error of the temperature
    /// that counts, not that of its heat of formation. A rate that reads a clock counts with all it does between the ends of the step.
    pub error: f64,
    /// As [`super::stretch::Course::first`], by slot of the island.
    pub first: Vec<f64>,
    /// Of a `rough` step: the places in the island of the stores that are stiff in it (`stiff`). Else empty.
    pub stiff: BTreeSet<usize>,
    /// Of a `rough` step: the places in the island of the stores that the flows reaching them damp fast by themselves (`damped`). Else empty.
    pub damped: BTreeSet<usize>,
    /// It is worked out as a `rough` step.
    pub rough: bool,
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
    /// Works it out by the implicit method of first order, for a `last` step whose answer cannot be true. See [`solve`].
    pub rough: bool,
}

/// What the error of a store is measured by: tol x (scale + 3e-3 |x|), for a state tol x (scale + 1e-3 |x|)
/// (`denom`).
pub fn allowed(row: &StoreRow, x: f64, tol: f64) -> f64 {
    let share = if row.sort == Sort::State { 1e-3 } else { 3e-3 };
    tol * (row.scale + share * x.abs())
}

/// Where the difference quotient of a store that holds `x` looks, if the store changes by `rate` per second at the start.
///
/// A state is looked at on the side to which it goes. A push at rest is one that drives; on the other side it brakes, and what
/// it does there says nothing of the step. But no state is looked at below its lower limit, where a law may have no value. Stuff and energy
/// are looked at with more in them, because there is nothing below 0.
fn beside(row: &StoreRow, x: f64, rate: f64) -> f64 {
    let step = 1e-6 * x.abs().max(row.scale);
    let less = x - step;
    let falls = row.sort == Sort::State && rate < 0.0;
    if falls && row.lo.is_none_or(|lo| less >= lo) {
        less
    } else {
        x + step
    }
}

/// Works out a step with the laws `acting` (places in the binding, with their conditions at the start; running rows whose condition
/// holds).
///
/// Slopes by difference quotients, one store after the other, only for the laws that read it, each to the side to which the store goes
/// (`beside`). Time is one of the unknowns: its slope is the
/// change of a rate from the first to the last ms of the step while all stores stand still. The equations are solved sparsely in the order of
/// [`super::super::bind::Island::moving`], which hangs on names only. Every store that a flow reaches (`reach`) is an unknown: speeds and places too, and those who pay
/// for work or take its heat. A store that is only read is none and costs nothing. The conditions and the side of every `if` are those of the start in both stages, the slopes
/// and the drift.
///
/// A law that cannot be worked out at the start rests for the step, with its gap. If it could act at the end of the step, what it leaves undone
/// counts as an error, so that a long step does not sleep through the ms from which it can act. None: a pivot is too small, something
/// that moves grows faster than the step can follow (`Factors::solve`), a number is not finite, or a law that acts at the start cannot be worked out at the second stage and the step is not the `last` one to be tried.
/// `calls` counts the laws worked out.
///
/// The method sees a rate only at the first and at the last ms. What a rate that reads a clock does in between is bounded on lines
/// (`between`), and what the way between both ends misses counts as an error too. If it cannot be bounded, the rate is looked at in
/// many places, and a gap says so. This is left out in the `last` step to be tried: it is taken whatever its error is, and it is 1 ms long
/// or has a gap of its own.
///
/// The `last` step is taken even if its error is above 1. If something that moves grows fast in it (`FAST_PIVOT`), the gap `too fast` says
/// that its amount is rough: such an error does not die out, as that of something stiff does, but grows along.
///
/// The ramp of a strict condition is narrow, so a slow row that lifts itself over its own threshold looks there like something that grows
/// fast. It is not: its rate ends at the top of the ramp. So a `last` step that has no answer, or a rough one because of growth, is worked out
/// once more with no slope across the ramps (`Ramps::Held`). The rows then leave their ramps by themselves within a few steps.
/// Growth that is still there then is growth of a rate itself.
///
/// But the second stage reads a row where it may be whole already, and the slopes know only the part of it that acts at the start. If the
/// whole row is stiff, the second stage throws the store far past its aim, even to where the row sleeps, and there it would stay. The error
/// shows that. So with held ramps an error above 1 is never passed over. If there is no other answer, the step is then `rough`: with one stage
/// a row that damps cannot pass its aim. The two stages are taken only if that has no answer either. Each way the gap `too fast` is told.
///
/// The same comes from the other side: a stiff row that is whole at the start can be read below its threshold by the second stage. The
/// correction it would make there is then missing. And without any ramp two stages pass the aim of something stiff by up to a fifth of the way. If
/// a threshold lies there, the row sleeps from then on, or an event happens that was never due. So a `last` step that throws a store past its aim
/// in one of these ways is worked out with one stage too, and told (`instead`). A reaction that cannot run backwards rests past its aim as well.
///
/// All this goes by the slopes at the start. A rate that is flat there and cut off or turned round on the way has none, so neither method sees its aim.
/// So the step that was chosen as a `last` one is looked at twice more if its error is 1 or more. If a rate turns round on the way, the two stages
/// may cancel each other and stand still far from the aim: then one stage is taken, up to the aim, and it is told ([`turned_back`]). And what goes
/// past an aim beyond which the rate is cut off is made less ([`stopped`]). That is told too, but not if only the
/// end of a payer or another store cuts the rate off: that is an ordinary end, and the amount is right.
///
/// A `rough` step has one stage and no estimate of its error: 1 stands there. It is less exact, but no rate is read at a place that lies far
/// off, and heat that goes with stuff belongs to the amount of that stuff (`with_stuff`).
pub fn solve(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[(usize, &Flags)],
    span: Span<'_>,
    calls: &mut u64,
) -> Option<Trial> {
    let mut found = work_out(ctx, island, acting, span, Ramps::Followed, calls);
    let calm = |found: &Option<(Trial, bool)>| matches!(found, Some((_, false)));
    let law = |l: usize| ctx.binding.laws.get(l);
    let ramps = acting.iter().any(|(l, _)| law(*l).is_some_and(has_ramp));
    if span.last && ramps && !calm(&found) {
        let mut held = |span: Span<'_>| work_out(ctx, island, acting, span, Ramps::Held, calls);
        let fine = held(span);
        if calm(&fine) {
            found = fine;
        } else if found.is_none() {
            let rough = Span {
                rough: true,
                ..span
            };
            found = held(rough).or(fine);
        }
    } else if span.last && !span.rough && calm(&found) {
        let other = found
            .as_ref()
            .and_then(|(two, _)| instead(ctx, island, acting, span, two, calls));
        found = other.or(found);
    }
    let (mut trial, mut too_fast) = found?;
    if span.last && trial.error >= 1.0 {
        if let Some(less) = turned_back(ctx, island, acting, span, &trial, calls) {
            trial = less;
            too_fast = true;
        }
        if let Some((less, told)) = stopped(ctx, island, acting, span, &trial, calls) {
            trial = less;
            too_fast |= told;
        }
    }
    if too_fast {
        trial.gaps.push(GapNote {
            at: super::name(ctx.binding.islands.get(island)?),
            sort: "too fast".to_string(),
            text: "something changes too fast for the shortest step; its amount is rough"
                .to_string(),
        });
    }
    Some(trial)
}

/// What is taken instead of the `two` stages of a `last` step if they throw a store past its aim and that matters: one stage, and it is rough.
/// None: they stay.
///
/// A store lies past its aim if all that acts, each row whole and on the side on which it began, would bring it back from where the two stages
/// leave it, by more than the error allows. What only comes to a threshold, or hovers there, is not brought back: beyond the threshold the
/// whole row would drive it on. No store counts as beyond its limits ([`ended`]): one that is used up is at its end and not past it.
/// This matters in the first three of these cases. In the fourth nothing brings the store back, though it should:
///
/// * A condition that reads the store has changed ([`turned`]): a row may sleep now that should bring it back, or something may begin that was
///   never due.
/// * A row that had a value at the start has none there, but would have one after one stage: it was thrown to where it rests, as a reaction that
///   cannot run backwards does beyond its aim.
/// * A row with a ramp reaches the store, the store is `stiff`, and it changes by more than [`THROW`] times what one stage lets it change, all
///   flows added: the second stage has read the row where it sleeps, and its damping is missing. If nothing damps the store in so short a
///   time, it has no aim that could be passed. Then a row that sleeps in the second stage has just ended on the way. Two stages take half of
///   it, which is off by no more than half of the step, and one stage would take all of it.
/// * The rates are cut off beyond the aim, as `max(0, ...)` does it: by their slopes at the start they would bring the store back, but they do
///   not ([`cut`]). The store must be `damped`, and change by more than [`THROW`] times what one stage lets it change.
///
/// If a law has no value where the two stages end, nobody knows what it would do there. Then only an error above 1 counts as past the aim. If
/// one stage has no answer, the two stay, and are rough if a condition has changed, a rate is cut off or their error is above 1.
fn instead(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[(usize, &Flags)],
    span: Span<'_>,
    two: &Trial,
    calls: &mut u64,
) -> Option<(Trial, bool)> {
    let isl = ctx.binding.islands.get(island)?;
    let laws: Vec<(&Bound, &Flags)> = acting
        .iter()
        .filter_map(|(l, flags)| Some((ctx.binding.laws.get(*l)?, *flags)))
        .collect();
    let dt = seconds(span.length_ms);
    let places = span.start.len();
    let change = net(ctx, island, places, &laws, &two.amounts);
    let end = ended(ctx, isl, span.start, &change);
    let start = Point {
        ctx,
        values: span.start,
        at_ms: span.start_ms,
    };
    let point = Point {
        ctx,
        values: &end,
        at_ms: span.start_ms.saturating_add(span.length_ms),
    };
    let mut stack = Vec::new();
    // What the whole rows would do in one more step from there.
    let mut whole = Vec::with_capacity(laws.len());
    let mut unknown = BTreeSet::new();
    // The whole rows that had a value at the start and have none there.
    let mut lost = Vec::new();
    // By law: does it rest there because something is empty?
    let mut empty = Vec::with_capacity(laws.len());
    for (law, flags) in &laws {
        *calls += 1;
        let row = without_ramps(law);
        let there = rates(&point, &row, flags, &mut stack);
        empty.push(matches!(there, Err(Rest::Empty)));
        whole.push(match there {
            Ok(v) => v.iter().map(|r| dt * r).collect(),
            Err(rest) => {
                if matches!(rest, Rest::Gap(_)) && two.error > 1.0 {
                    for f in &law.flows {
                        into(ctx, island, &f.what, |place, _| {
                            unknown.insert(place);
                        });
                    }
                    *calls += 1;
                    if rates(&start, &row, flags, &mut stack).is_ok() {
                        lost.push((row, *flags));
                    }
                }
                vec![0.0; law.flows.len()]
            }
        });
    }
    let back = net(ctx, island, places, &laws, &whole);
    // The places of the stores past their aim, with what the error allows.
    let mut past = BTreeMap::new();
    // The same for all stores that change by more than that.
    let mut changed = BTreeMap::new();
    for place in &isl.moving {
        let row = ctx.stores.row(*isl.slots.get(*place)?)?;
        let most = allowed(row, *span.start.get(*place)?, ctx.tol);
        let (d, b) = (*change.get(*place)?, *back.get(*place)?);
        if d.abs() > most {
            changed.insert(*place, most);
        }
        let comes_back = b.abs() > most && (b > 0.0) != (d > 0.0) && d != 0.0;
        if comes_back || (unknown.contains(place) && d.abs() > most) {
            past.insert(*place, most);
        }
    }
    let cut = if changed.is_empty() {
        BTreeMap::new()
    } else {
        let there = There {
            end: &point,
            whole: &whole,
            empty: &empty,
            back: &back,
        };
        cut((island, isl), &laws, span, &there, &changed, calls)
    };
    if past.is_empty() && cut.is_empty() {
        return None;
    }
    let turned = turned(isl, &start, &point, &mut stack);
    let turned = turned.iter().any(|place| past.contains_key(place));
    lost.retain(|(law, _)| {
        let mut reaches = false;
        for f in &law.flows {
            into(ctx, island, &f.what, |place, _| {
                reaches |= past.contains_key(&place);
            });
        }
        reaches
    });
    if !turned && lost.is_empty() && cut.is_empty() && !laws.iter().any(|(law, _)| has_ramp(law)) {
        return None;
    }
    let rough = Span {
        rough: true,
        ..span
    };
    let Some((one, _)) = work_out(ctx, island, acting, rough, Ramps::Followed, calls) else {
        return (turned || !cut.is_empty() || two.error > 1.0).then(|| (two.clone(), true));
    };
    let less = net(ctx, island, places, &laws, &one.amounts);
    let far = |place: usize, most: f64| change[place].abs() - THROW * less[place].abs() > most;
    let mut thrown = turned;
    for (place, most) in &cut {
        thrown |= one.damped.contains(place) && far(*place, *most);
    }
    let end = ended(ctx, isl, span.start, &less);
    let point = Point {
        values: &end,
        ..point
    };
    for (law, flags) in &lost {
        *calls += 1;
        thrown |= rates(&point, law, flags, &mut stack).is_ok();
    }
    for (law, _) in laws.iter().filter(|(law, _)| has_ramp(law)) {
        for f in &law.flows {
            into(ctx, island, &f.what, |place, _| {
                if let Some(most) = past.get(&place).filter(|_| one.stiff.contains(&place)) {
                    thrown |= far(place, *most);
                }
            });
        }
    }
    thrown.then_some((one, true))
}

/// One stage, done only up to the aim of each store that it throws past a place where the rate turns round, as
/// `-max(-1, min(1, x))` does at 0. None: there is no such store, or `trial` leaves all of them there too, as nearly as the error allows.
///
/// Where all rates are linear, one stage moves each store by just what the rates at its end say. So if a store is driven back from there, a rate has
/// bent on the way, and the slopes at the start said nothing of it. Two stages are no better then. With the same force on both sides
/// of the aim they cancel, and the store would stand still for ever.
///
/// But the bend may be due to other stores: a speed changes by force / inertia, and the inertia of a node that is filled, or the heat capacity of
/// one that runs empty, changes many times over in one ms. A drag that is linear in the speed then drives back too. That is no such
/// case, for the next step begins with the new inertia and knows the slope. So one stage is tried once more on the way of the store, with all
/// others as they are at the end ([`one_stage`]). Only if it goes past the aim even so, the rate has bent by what the store itself does.
/// A store that stands still while the others rest is always found by this.
///
/// The rate must turn by what the store itself does. So the way is that of the store together with those that the same flows change
/// ([`together`]), such as two bodies that rub on each other, while all others stand where they end. What hits something and comes back is no such case: its place
/// turns the force on it, not its speed. The clock stands at the last ms. Ramps are left out, for beyond its threshold a whole row drives on,
/// and each row keeps the part of itself that nearly empty stores leave of it at the start. So what hovers at a threshold, or runs out, is no
/// such case either. A row that has no value at the start or at the end says nothing here.
///
/// But a row can also fade because another store comes down to a threshold, as a push does whose payer is nearly used up. Such a ramp has let the
/// others move the store, and without it the row would seem to bring the store back. So the store must be driven back from the end also with
/// the ramps on which the other stores stand there ([`on_ramps`]).
///
/// Where the store comes to is found by [`stop`], and the laws that drive it are done in part, as in [`stopped`].
fn turned_back(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[(usize, &Flags)],
    span: Span<'_>,
    trial: &Trial,
    calls: &mut u64,
) -> Option<Trial> {
    let isl = ctx.binding.islands.get(island)?;
    let laws: Vec<(&Bound, &Flags)> = acting
        .iter()
        .map(|(l, flags)| Some((ctx.binding.laws.get(*l)?, *flags)))
        .collect::<Option<_>>()?;
    let one = if trial.rough {
        trial.clone()
    } else {
        let rough = Span {
            rough: true,
            ..span
        };
        work_out(ctx, island, acting, rough, Ramps::Followed, calls)?.0
    };
    let dt = seconds(span.length_ms);
    let places = span.start.len();
    let at_ms = span.start_ms.saturating_add(span.length_ms);
    let change = net(ctx, island, places, &laws, &one.amounts);
    let end = ended(ctx, isl, span.start, &change);
    let mut stack = Vec::new();
    // By law with a ramp: which of its comparisons hold at the end.
    let there = Point {
        ctx,
        values: &end,
        at_ms,
    };
    let hold: Vec<Vec<bool>> = laws
        .iter()
        .map(|(law, _)| match has_ramp(law) {
            true => flags(&there, law, &mut stack).leaves,
            false => Vec::new(),
        })
        .collect();
    // What a row brings in one more step if the stores hold `values`. None: it has no value there.
    let mut brings = |values: &[f64], row: &Bound, flags: &Flags| -> Option<Vec<f64>> {
        *calls += 1;
        let point = Point { ctx, values, at_ms };
        let found = rates(&point, row, flags, &mut stack).ok()?;
        Some(found.iter().map(|r| dt * r).collect())
    };
    // By law: the row without its fading, the part that this leaves of it at the start, and what it brings at the end. None: it says nothing.
    let mut rows = Vec::with_capacity(laws.len());
    for (law, flags) in &laws {
        let whole = without_ramps(law);
        let mut row = whole.clone();
        row.stock.clear();
        let now = brings(span.start, &whole, flags);
        let all = brings(span.start, &row, flags);
        let last = brings(&end, &row, flags);
        rows.push(match (now, all, last) {
            (Some(now), Some(all), Some(last)) => {
                let all = size(&all);
                let part = if all > 0.0 { size(&now) / all } else { 1.0 };
                Some((row, part, last))
            }
            _ => None,
        });
    }
    let last: Vec<Vec<f64>> = laws
        .iter()
        .zip(&rows)
        .map(|((law, _), row)| match row {
            Some((_, part, last)) => last.iter().map(|x| part * x).collect(),
            None => vec![0.0; law.flows.len()],
        })
        .collect();
    let back = net(ctx, island, places, &laws, &last);

    let mut parts = vec![1.0_f64; laws.len()];
    let mut turned = Vec::new();
    for place in &isl.moving {
        let slot = *isl.slots.get(*place)?;
        let (from, to) = (*span.start.get(*place)?, *end.get(*place)?);
        let way = to - from;
        let row = ctx.stores.row(slot)?;
        let most = allowed(row, from, ctx.tol);
        // What brings it back from the end, as a share of the way.
        let pull = -back[*place] / way;
        if !(way.abs() > most && pull > 0.0) {
            continue;
        }
        let group = together(ctx, island, &laws, slot);
        let reaching: Vec<usize> = (0..laws.len())
            .filter(|k| {
                laws[*k]
                    .0
                    .flows
                    .iter()
                    .any(|f| f.what.slots().contains(&slot))
            })
            .collect();
        // The same as `back`, with the ramps of the other stores.
        let mut faded = back[*place];
        for k in &reaching {
            let (law, flags) = laws[*k];
            let Some((row, part, last)) = &rows[*k] else {
                continue;
            };
            let Some(row) = on_ramps(ctx, law, row, flags, &hold[*k], slot) else {
                continue;
            };
            if let Some(now) = brings(&end, &row, flags) {
                faded += part * onto(ctx, island, *place, law, &now);
                faded -= part * onto(ctx, island, *place, law, last);
            }
        }
        if !(-faded / way > 0.0) {
            continue;
        }
        let mut values = end.clone();
        let mut rate = |share: f64| {
            for p in &group {
                values[*p] = span.start[*p] + share * (end[*p] - span.start[*p]);
            }
            let mut sum = 0.0;
            for k in &reaching {
                let (law, flags) = laws[*k];
                if let Some((row, part, last)) = &rows[*k] {
                    let now = brings(&values, row, flags);
                    let now = now.as_ref().unwrap_or(last);
                    sum += part * onto(ctx, island, *place, law, now);
                }
            }
            sum / way
        };
        let goes = rate(0.0);
        // Does a store that is brought back by so much after this share of the way lie past its aim?
        let past =
            |share: f64, back: f64| back > 0.0 && way.abs() * share * (back / (goes + back)) > most;
        if !(goes > 0.0 && past(1.0, pull)) {
            continue;
        }
        let aside = (beside(row, from, way) - from) / way;
        let comes = one_stage(goes, (goes - rate(aside)) / aside);
        let back = if comes < 1.0 { -rate(comes) } else { pull };
        if !past(comes, back) {
            continue;
        }
        let Some(share) = stop(rate, -pull, most / way.abs(), true) else {
            continue;
        };
        let own = each_onto(ctx, island, *place, &laws, &one.amounts);
        hold_back(&mut parts, &own, way, share);
        turned.push((*place, most));
    }
    let less = in_part(ctx, island, &laws, &one, &parts);
    let ours = net(ctx, island, places, &laws, &less.amounts);
    let theirs = net(ctx, island, places, &laws, &trial.amounts);
    let differs = |(p, most): &(usize, f64)| (ours[*p] - theirs[*p]).abs() > *most;
    turned.iter().any(differs).then_some(less)
}

/// The share of its way that a store comes in one stage, at most 1, if at first it `goes` so many ways in the step and the rate falls by `falls`
/// over one way. A rate that is straight never brings it back from there. If the slope has no number, it is the whole way.
fn one_stage(goes: f64, falls: f64) -> f64 {
    if falls > goes - 1.0 {
        goes / (1.0 + falls)
    } else {
        1.0
    }
}

/// The `row` of this law with those of its ramps on which it stands because of other stores than `slot`. None: there are none.
///
/// A comparison that reads `slot` itself is left as it is in `row`, for what the store does beyond its own threshold is no fading. One that no
/// longer holds at the end (`hold`) is left so too: the step went over that threshold without knowing of it, and the row was whole in it.
fn on_ramps(
    ctx: &Ctx<'_>,
    law: &Bound,
    row: &Bound,
    start: &Flags,
    hold: &[bool],
    slot: SlotId,
) -> Option<Bound> {
    let mut row = row.clone();
    let holds = start.leaves.iter().zip(hold);
    for ((leaf, own), (was, now)) in row.leaves.iter_mut().zip(&law.leaves).zip(holds) {
        let reads = own.margin.ops().iter().any(|op| match op {
            Op::Slot(n) => gauge(ctx, *n).is_ok_and(|g| g.stores().contains(&slot)),
            _ => false,
        });
        leaf.ramp = own.ramp && *was && *now && !reads;
    }
    has_ramp(&row).then_some(row)
}

/// The places of the stores that change along with `slot`, itself among them: of each flow that changes it all that this flow changes.
/// A push changes the speeds of both who push each other.
fn together(
    ctx: &Ctx<'_>,
    island: usize,
    laws: &[(&Bound, &Flags)],
    slot: SlotId,
) -> BTreeSet<usize> {
    let flows = laws.iter().flat_map(|(law, _)| &law.flows);
    let all = flows.map(|f| f.what.slots()).filter(|s| s.contains(&slot));
    all.flatten()
        .filter_map(|s| seat(ctx, s))
        .filter(|seat| seat.island == island)
        .map(|seat| seat.place)
        .collect()
}

/// What these amounts bring to one store, by law.
fn each_onto(
    ctx: &Ctx<'_>,
    island: usize,
    place: usize,
    laws: &[(&Bound, &Flags)],
    amounts: &[Vec<f64>],
) -> Vec<f64> {
    laws.iter()
        .zip(amounts)
        .map(|((law, _), amounts)| onto(ctx, island, place, law, amounts))
        .collect()
}

/// Makes the `parts` of the laws that drive a store on so small that it goes only this share of its way. `own` is what each law brings to it.
/// Gives the part that is left of those laws.
fn hold_back(parts: &mut [f64], own: &[f64], way: f64, share: f64) -> f64 {
    let (on, against): (Vec<f64>, Vec<f64>) = own.iter().partition(|x| (**x > 0.0) == (way > 0.0));
    let add = |all: &[f64]| all.iter().fold(0.0, |sum, x| sum + x);
    // Something drives it this way, for it has moved.
    let part = ((share * way - add(&against)) / add(&on)).clamp(0.0, 1.0);
    for (p, x) in parts.iter_mut().zip(own) {
        if *x != 0.0 && (*x > 0.0) == (way > 0.0) {
            *p = part.min(*p);
        }
    }
    part
}

/// The step `trial` with only this part of each law.
fn in_part(
    ctx: &Ctx<'_>,
    island: usize,
    laws: &[(&Bound, &Flags)],
    trial: &Trial,
    parts: &[f64],
) -> Trial {
    let places = trial.first.len();
    let mut less = trial.clone();
    for (amounts, part) in less.amounts.iter_mut().zip(parts) {
        amounts.iter_mut().for_each(|a| *a *= part);
    }
    // A store that goes less far than the method thought does not start on the way by the rate of the method.
    let before = net(ctx, island, places, laws, &trial.amounts);
    let now = net(ctx, island, places, laws, &less.amounts);
    for ((first, now), before) in less.first.iter_mut().zip(&now).zip(&before) {
        if now != before {
            *first = *now;
        }
    }
    less
}

/// The step `trial` with less of what drives a store past the place where its own rate is cut off, such as the aim of
/// `-min(1, max(0, x-1))` from above. None: there is no such store.
///
/// A store is looked at on its own way from the start to the end of the step, while all others stand where they end: so only
/// a rate that hangs on the store itself can stop it, and what merely ends along with another store is no such case. As in [`cut`] the clock stands at the last ms,
/// ramps are left out, and a row without a value at a place counts as it is at the end. Where the store stops is found by [`stop`].
///
/// Each law that drives the store on is then done in part, with all its flows, so that the store comes to that place and no further. A law that
/// drives several such stores is done by the least part. A step with an error of less than 1 needs none of this and is not asked: then no more
/// than what is allowed is done after the cut.
///
/// The second value says whether the gap is due. It is not if the store stops only because a row fades near an empty store, as a push
/// does that has braked and would now drive with nothing to pay for it. So the way is looked at once more, with each row that reads the store
/// keeping the part of itself that is left by such stores where the way begins. If a rate is still cut off on it, the book does that, and it is told.
fn stopped(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[(usize, &Flags)],
    span: Span<'_>,
    trial: &Trial,
    calls: &mut u64,
) -> Option<(Trial, bool)> {
    let isl = ctx.binding.islands.get(island)?;
    let laws: Vec<(&Bound, &Flags)> = acting
        .iter()
        .map(|(l, flags)| Some((ctx.binding.laws.get(*l)?, *flags)))
        .collect::<Option<_>>()?;
    let dt = seconds(span.length_ms);
    let places = span.start.len();
    let at_ms = span.start_ms.saturating_add(span.length_ms);
    let change = net(ctx, island, places, &laws, &trial.amounts);
    let end = ended(ctx, isl, span.start, &change);
    let mut stack = Vec::new();
    // What a row brings in one more step if the stores hold `values`. None: it has no value there.
    let mut brings = |values: &[f64], row: &Bound, flags: &Flags| -> Option<Vec<f64>> {
        *calls += 1;
        let point = Point { ctx, values, at_ms };
        let found = rates(&point, row, flags, &mut stack).ok()?;
        Some(found.iter().map(|r| dt * r).collect())
    };
    let whole: Vec<Bound> = laws.iter().map(|(law, _)| without_ramps(law)).collect();
    let mut last = Vec::with_capacity(laws.len());
    for (row, (_, flags)) in whole.iter().zip(&laws) {
        let there = brings(&end, row, flags);
        last.push(there.unwrap_or_else(|| vec![0.0; row.flows.len()]));
    }
    let back = net(ctx, island, places, &laws, &last);

    // By law: the part of it that is done.
    let mut parts = vec![1.0_f64; laws.len()];
    let mut told = false;
    for place in &isl.moving {
        let slot = *isl.slots.get(*place)?;
        let (from, to) = (*span.start.get(*place)?, *end.get(*place)?);
        let way = to - from;
        let most = allowed(ctx.stores.row(slot)?, from, ctx.tol);
        if way.abs() <= most {
            continue;
        }
        let readers: Vec<usize> = (0..laws.len())
            .filter(|k| laws[*k].0.reads.contains(&slot))
            .collect();
        if readers.is_empty() {
            continue;
        }
        let mut values = end.clone();
        let rate = |share: f64| {
            values[*place] = from + share * way;
            let mut sum = back[*place];
            for k in &readers {
                let (law, flags) = laws[*k];
                if let Some(now) = brings(&values, &whole[*k], flags) {
                    sum += onto(ctx, island, *place, law, &now);
                    sum -= onto(ctx, island, *place, law, &last[*k]);
                }
            }
            sum / way
        };
        let Some(share) = stop(rate, back[*place] / way, most / way.abs(), false) else {
            continue;
        };
        let own = each_onto(ctx, island, *place, &laws, &trial.amounts);
        let part = hold_back(&mut parts, &own, way, share);
        if told || part == 1.0 {
            continue;
        }
        // The readers without their fading near an empty store, each with the part that it leaves of them where the way begins.
        values[*place] = from;
        let mut kept = Vec::with_capacity(readers.len());
        for k in &readers {
            let flags = laws[*k].1;
            let mut row = whole[*k].clone();
            row.stock.clear();
            let now = brings(&values, &whole[*k], flags).map_or(0.0, |v| size(&v));
            let all = brings(&values, &row, flags).map_or(0.0, |v| size(&v));
            kept.push((*k, row, if all > 0.0 { now / all } else { 1.0 }));
        }
        let mut rate = |share: f64| {
            values[*place] = from + share * way;
            let mut sum = back[*place];
            for (k, row, part) in &kept {
                let (law, flags) = laws[*k];
                if let Some(now) = brings(&values, row, flags) {
                    sum += part * onto(ctx, island, *place, law, &now);
                    sum -= onto(ctx, island, *place, law, &last[*k]);
                }
            }
            sum / way
        };
        let at_end = rate(1.0);
        told = stop(rate, at_end, most / way.abs(), false).is_some();
    }
    if parts.iter().all(|p| *p == 1.0) {
        return None;
    }
    Some((in_part(ctx, island, &laws, trial, &parts), told))
}

/// All amounts of a law together, whatever their signs. Only to compare the same law with itself.
fn size(amounts: &[f64]) -> f64 {
    amounts.iter().fold(0.0, |sum, x| sum + x.abs())
}

/// What these amounts of the flows of one law bring to one store.
fn onto(ctx: &Ctx<'_>, island: usize, place: usize, law: &Bound, amounts: &[f64]) -> f64 {
    let mut sum = 0.0;
    for (f, amount) in law.flows.iter().zip(amounts) {
        into(ctx, island, &f.what, |p, x| {
            if p == place {
                sum += x * amount;
            }
        });
    }
    sum
}

/// The share of its way after which a store stops because its rate is cut off there. None: it is not cut off, or the store goes no further beyond that
/// than `least`, a share of the way.
///
/// `rate` says how many such ways the store would go in the whole step, by the share of the way that lies behind it, and `at_end` is
/// its value at the end. Three things make a cut:
///
/// * The rate drives the store on at the start, and at most [`SPENT`] of it is left at the end, to either side.
/// * Somewhere between, the rate falls so that it would be 0 before the end if it went on straight from there, and would then bring the store back with more than twice
///   what there is. A rate that falls evenly to its aim, however fast, never does this.
/// * The time of the step does not suffice for the way. It is counted part by part with the lesser rate of both ends, so the store never
///   stops beyond its aim.
///
/// With `turned` the rate is known to bring the store back from the end by a bend on the way ([`turned_back`]). Then the first two are not asked.
fn stop(mut rate: impl FnMut(f64) -> f64, at_end: f64, least: f64, turned: bool) -> Option<f64> {
    let mut now = rate(0.0);
    if !(now > 0.0 && (turned || at_end.abs() <= SPENT * now)) {
        return None;
    }
    let (mut at, mut part) = (0.0_f64, 1.0_f64);
    let mut time_left = 1.0_f64;
    let mut cut = turned;
    for _ in 0..ZOOMS {
        part /= f64::from(PARTS);
        for _ in 0..PARTS {
            let to = at + part;
            let then = if to < 1.0 { rate(to) } else { at_end };
            if then < now {
                let falls = (now - then) / part;
                let beyond = 1.0 - (at + now / falls);
                cut |= beyond > least && falls * beyond > 2.0 * at_end.abs();
            }
            let time = part / now.min(then);
            if !(then > 0.0 && time <= time_left) {
                break;
            }
            time_left -= time;
            (at, now) = (to, then);
        }
        if at >= 1.0 {
            return None;
        }
    }
    (cut && 1.0 - at > least).then_some(at)
}

/// Where a step ends, and what the whole rows would do in one more step from there.
struct There<'a> {
    end: &'a Point<'a>,
    /// By law and flow.
    whole: &'a [Vec<f64>],
    /// By law: it rests there because something is empty.
    empty: &'a [bool],
    /// By place: what `whole` brings to each store.
    back: &'a [f64],
}

/// Which of the stores that have `changed` lie past their aim without being brought back, because a rate is cut off there by a function such as
/// `max`. Both maps hold what the error allows, by place.
///
/// The aim is where all that reaches the store would come to 0 if each rate went on straight as it does at the start, along the way from the start
/// to the end of the step. The store must lie beyond it by more than the error allows, and less than half of the pull that the straight rates
/// would have there may be left. So a rate that is only bent a little is no such case, and one that is straight never is.
///
/// A speed changes by force / inertia and a temperature by heat / heat capacity. If the inertia or the stuff grows from next to nothing, such a rate
/// bends as 1/x does, and that is no cut. So for all but the [`carriers`] the way begins with the carriers as they are at the end: there a drag that
/// is linear in the speed is straight, and so is a loss that is linear in the temperature.
///
/// Both rates are taken at the last ms, so that nothing the clock does counts as a cut. A row without a value at one of the places, or that rests
/// because something is empty, counts as it is at the end. Ramps are left out, as in [`There::whole`].
fn cut(
    (island, isl): (usize, &Island),
    laws: &[(&Bound, &Flags)],
    span: Span<'_>,
    there: &There<'_>,
    changed: &BTreeMap<usize, f64>,
    calls: &mut u64,
) -> BTreeMap<usize, f64> {
    let ctx = there.end.ctx;
    let dt = seconds(span.length_ms);
    let end = there.end.values;
    let carriers = carriers(ctx, isl);
    let all = straight(island, laws, span.start, dt, there, calls);
    let carried = if carriers.iter().any(|p| span.start[*p] != end[*p]) {
        let mut from = span.start.to_vec();
        carriers.iter().for_each(|p| from[*p] = end[*p]);
        Some(straight(island, laws, &from, dt, there, calls))
    } else {
        None
    };
    let mut found = BTreeMap::new();
    for (place, most) in changed {
        let way = carried.as_ref().filter(|_| !carriers.contains(place));
        let way = way.unwrap_or(&all);
        let d = end[*place] - span.start[*place];
        let (goes, pull) = (
            way.first[*place] * d.signum(),
            -way.last[*place] * d.signum(),
        );
        if goes > 0.0 && pull > 0.0 {
            let beyond = d.abs() * (pull / (goes + pull));
            if beyond > *most && 2.0 * there.back[*place].abs() < pull {
                found.insert(*place, *most);
            }
        }
    }
    found
}

/// The places of what the other stores are divided by: all stuff, and every state that is an inertia.
fn carriers(ctx: &Ctx<'_>, isl: &Island) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    for (place, slot) in isl.slots.iter().enumerate() {
        let sort = ctx.stores.row(*slot).map(|row| row.sort);
        if matches!(sort, Some(Sort::Kind(_))) {
            found.insert(place);
        }
    }
    for mover in &isl.movers {
        if let Inertia::Read(gauge) = &mover.inertia {
            let stores = gauge.stores();
            found.extend(stores.iter().filter_map(|s| Some(seat(ctx, *s)?.place)));
        }
    }
    found
}

/// What comes to each store of the island in one more step, by place.
struct Straight {
    /// From where the way begins.
    first: Vec<f64>,
    /// From where the step ends, if each rate went on straight as it does where the way begins.
    last: Vec<f64>,
}

/// The rates on the way that begins with the values `from` and ends where the step ends. See [`cut`].
fn straight(
    island: usize,
    laws: &[(&Bound, &Flags)],
    from: &[f64],
    dt: f64,
    there: &There<'_>,
    calls: &mut u64,
) -> Straight {
    let ctx = there.end.ctx;
    let ends = from.iter().zip(there.end.values);
    let near: Vec<f64> = ends.map(|(x, end)| x + NUDGE * (end - x)).collect();
    let start = Point {
        values: from,
        ..*there.end
    };
    let beside = Point {
        values: &near,
        ..*there.end
    };
    let mut stack = Vec::new();
    let (mut first, mut last) = (Vec::new(), Vec::new());
    for (((law, flags), whole), empty) in laws.iter().zip(there.whole).zip(there.empty) {
        *calls += 2;
        let row = without_ramps(law);
        let now = rates(&start, &row, flags, &mut stack);
        let then = rates(&beside, &row, flags, &mut stack);
        if let (Ok(now), Ok(then), false) = (now, then, *empty) {
            let along = now.iter().zip(&then);
            last.push(along.map(|(r, s)| dt * (r + (s - r) / NUDGE)).collect());
            first.push(now.iter().map(|r| dt * r).collect());
        } else {
            last.push(whole.clone());
            first.push(whole.clone());
        }
    }
    Straight {
        first: net(ctx, island, from.len(), laws, &first),
        last: net(ctx, island, from.len(), laws, &last),
    }
}

/// What the stores of the island hold after this change. None passes its limits, for no more is posted than there is and than fits.
fn ended(ctx: &Ctx<'_>, isl: &Island, start: &[f64], change: &[f64]) -> Vec<f64> {
    let all = start.iter().zip(change).zip(&isl.slots);
    all.map(|((x, d), slot)| {
        let row = ctx.stores.row(*slot);
        let end = row.and_then(|r| r.lo).map_or(x + d, |lo| lo.max(x + d));
        row.and_then(|r| r.hi).map_or(end, |hi| hi.min(end))
    })
    .collect()
}

/// As [`reach`], with the place in the island of each store that belongs to it.
fn into(ctx: &Ctx<'_>, island: usize, what: &What, mut f: impl FnMut(usize, f64)) {
    reach(what, |s, x| {
        if let Some(seat) = seat(ctx, s).filter(|seat| seat.island == island) {
            f(seat.place, x);
        }
    });
}

/// What these amounts of all flows bring to each of the `places` of the island together.
fn net(
    ctx: &Ctx<'_>,
    island: usize,
    places: usize,
    laws: &[(&Bound, &Flags)],
    amounts: &[Vec<f64>],
) -> Vec<f64> {
    let mut sum = vec![0.0; places];
    for ((law, _), amounts) in laws.iter().zip(amounts) {
        for (f, amount) in law.flows.iter().zip(amounts) {
            into(ctx, island, &f.what, |place, x| sum[place] += x * amount);
        }
    }
    sum
}

/// The places of the stores that a condition reads which is not at `end` what it was at the `start` of the step: whether a law acts, or a side
/// of an `if` in a running row that acts. That there is something of all it eats is such a condition too. Dated rows are left out: their
/// condition is asked only at their dates.
fn turned(
    isl: &Island,
    start: &Point<'_>,
    end: &Point<'_>,
    stack: &mut Vec<f64>,
) -> BTreeSet<usize> {
    let ctx = end.ctx;
    let mut places = BTreeSet::new();
    for law in isl.laws.iter().filter_map(|l| ctx.binding.laws.get(*l)) {
        let always = law.leaves.is_empty() && law.eats.is_empty();
        if always || matches!(law.pulse, Pulse::Dated { .. }) {
            continue;
        }
        let (was, now) = (flags(start, law, stack), flags(end, law, stack));
        let chooses = law.pulse == Pulse::Running && was.on && was.ifs != now.ifs;
        if was.on == now.on && !chooses {
            continue;
        }
        let leaves = law.leaves.iter().zip(was.leaves.iter().zip(&now.leaves));
        for (leaf, _) in leaves.filter(|(_, (was, now))| was != now) {
            for op in leaf.margin.ops() {
                let Op::Slot(n) = op else { continue };
                let read = gauge(ctx, *n).map_or(Vec::new(), |g| g.stores());
                places.extend(read.iter().filter_map(|s| Some(seat(ctx, *s)?.place)));
            }
        }
        if was.on != now.on {
            let there = |at: &Point<'_>, s: SlotId| level(ctx, at.values, s) > 0.0;
            let ends = law
                .eats
                .iter()
                .filter(|s| there(start, **s) != there(end, **s));
            places.extend(ends.filter_map(|s| Some(seat(ctx, *s)?.place)));
        }
    }
    places
}

/// The columns that are damped fast (a pivot above [`STIFF_PIVOT`]), and those that follow one that is, also through others: a flow that reaches them
/// has a slope by it. `targets` and `slopes` by flow, as in [`work_out`].
fn stiff(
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
fn damped(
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

/// What the slopes know of the ramps of strict conditions. The rates themselves always have them.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Ramps {
    Followed,
    /// Each row keeps the part of itself that it does at the start of the step.
    Held,
}

fn has_ramp(law: &Bound) -> bool {
    law.leaves.iter().any(|l| l.ramp)
}

/// The same law, whole as soon as its condition holds.
fn without_ramps(law: &Bound) -> Bound {
    let mut law = law.clone();
    law.leaves.iter_mut().for_each(|l| l.ramp = false);
    law
}

/// The step of [`solve`], and whether its amounts are off by something that does not die out: by growth, or because ramps are held.
fn work_out(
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
    let factors = Factors::of(rows)?;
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
    factors.solve(&mut k1)?;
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
    factors.solve(&mut k2)?;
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

fn reads_clock(ctx: &Ctx<'_>, flow: &Flow) -> bool {
    let clock = |op: &Op| matches!(op, Op::Slot(n) if gauge(ctx, *n).is_ok_and(|g| g.is_clock()));
    flow.rate.ops().iter().any(clock)
}

/// The sides that are left for the next flow of a law when this rate has taken its own. None: it has no value at the start.
fn sides_after<'a>(
    course: &Course<'_>,
    rate: &Code,
    sides: Option<&'a [bool]>,
) -> Option<Option<&'a [bool]>> {
    if sides.is_none() {
        return Some(None);
    }
    let point = Point {
        ctx: course.ctx,
        values: course.start,
        at_ms: course.start_ms,
    };
    let env = OnSide::new(&point, sides);
    let lib = &course.ctx.book.library;
    run::<f64, _>(lib, rate, &env, &[], &mut Vec::new()).ok()?;
    Some(env.left())
}

/// What one rate does between the first and the last ms of a step.
struct Between {
    /// Its amount over the step less that of the straight way between its values at both ends.
    missed: f64,
    /// So far may the true amount lie from that.
    off: f64,
    /// False: it has no bound, and `off` comes from the places that were looked at.
    sure: bool,
}

/// The amount of a rate from one ms of a step to another.
#[derive(Copy, Clone, Debug)]
struct Piece {
    from: Ms,
    to: Ms,
    amount: f64,
    /// How far the true amount may lie from it; infinite if the lines cannot tell.
    off: f64,
}

/// One rate in one step, at an instant and over a piece.
struct Rate<'a> {
    course: &'a Course<'a>,
    code: &'a Code,
    sides: Option<&'a [bool]>,
}

impl Rate<'_> {
    fn at(&self, ms: Ms) -> Option<f64> {
        let point = Point {
            ctx: self.course.ctx,
            values: &self.course.at(ms),
            at_ms: self.course.start_ms.saturating_add(ms),
        };
        self.of(&point)
    }

    fn of<V: Arith, E: Env<V>>(&self, env: &E) -> Option<V> {
        let env = OnSide::new(env, self.sides);
        let lib = &self.course.ctx.book.library;
        run(lib, self.code, &env, &[], &mut Vec::new()).ok()
    }

    /// The mean of both ends, and how far the values between them may lie from it if they stay between the ends.
    fn by_ends(&self, from: Ms, to: Ms) -> Option<Piece> {
        let (a, b) = (self.at(from)?, self.at(to)?);
        let time = seconds(to - from);
        Some(Piece {
            from,
            to,
            amount: (a / 2.0 + b / 2.0) * time,
            off: (b / 2.0 - a / 2.0).abs() * time,
        })
    }

    /// None: the rate has no value at one of two ms that follow each other.
    fn piece(&self, from: Ms, to: Ms) -> Option<Piece> {
        if to - from <= 1 {
            // Nothing is asked between two ms.
            let ends = self.by_ends(from, to)?;
            return Some(Piece { off: 0.0, ..ends });
        }
        let time = seconds(to - from);
        let (middle, off) = match self.of::<Val, _>(&self.course.stretch(from, to)) {
            Some(Val::Still(x)) => (x, 0.0),
            // The slope adds as much on one side of the middle as it takes on the other.
            Some(Val::Line(l)) => (l.c, l.e),
            None => (0.0, f64::INFINITY),
        };
        Some(Piece {
            from,
            to,
            amount: middle * time,
            off: off * time,
        })
    }
}

/// Bounds the amount of a rate over the step, with the stores on the way that the first stage gives them. The step is cut in halves
/// where the band is widest, until its error times `weight` is at most `goal`, or what is missed is surely more than a step may miss.
///
/// None: somewhere the rate has no value, so the step must be shorter.
fn between(
    course: &Course<'_>,
    code: &Code,
    sides: Option<&[bool]>,
    weight: f64,
    goal: f64,
    calls: &mut u64,
) -> Option<Between> {
    let rate = Rate {
        course,
        code,
        sides,
    };
    let length = course.length_ms;
    let straight = rate.by_ends(0, length)?.amount;
    let sum = |pieces: &[Piece], sure: bool| Between {
        missed: pieces.iter().fold(0.0, |sum, p| sum + p.amount) - straight,
        off: pieces.iter().fold(0.0, |sum, p| sum + p.off),
        sure,
    };
    *calls += 1;
    let mut pieces = vec![rate.piece(0, length)?];
    while pieces.len() < PIECES {
        let now = sum(&pieces, true);
        let surely_too_much = (now.missed.abs() - now.off) * weight > 1.0;
        if now.off * weight <= goal || surely_too_much {
            return Some(now);
        }
        // The widest one, of equal ones the longest, of those the first. A piece of 1 ms has no error, so it is never the widest.
        let mut widest = 0;
        for (i, p) in pieces.iter().enumerate() {
            let most = pieces[widest];
            if (p.off, p.to - p.from) > (most.off, most.to - most.from) {
                widest = i;
            }
        }
        let Piece { from, to, .. } = pieces[widest];
        let middle = from + (to - from) / 2;
        *calls += 2;
        pieces[widest] = rate.piece(from, middle)?;
        pieces.push(rate.piece(middle, to)?);
    }
    let mut sure = true;
    for p in pieces.iter_mut().filter(|p| p.off == f64::INFINITY) {
        *p = rate.by_ends(p.from, p.to)?;
        sure = false;
    }
    Some(sum(&pieces, sure))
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

    /// None: something moves that has a pivot below 0.
    ///
    /// For a step of no length every pivot is 1. One below 0 means that something grows faster than the step can follow, and what moves
    /// would be divided by a negative number: it would go the wrong way. What rests at 0 does not grow, so it holds nothing up.
    fn solve(&self, b: &mut [f64]) -> Option<()> {
        for (c, low) in self.low.iter().enumerate() {
            let x = b[c];
            for (r, m) in low {
                b[*r] -= m * x;
            }
        }
        for (c, up) in self.up.iter().enumerate().rev() {
            let x = up.iter().fold(b[c], |x, (i, v)| x - v * b[*i]);
            let pivot = self.pivots[c];
            if pivot < 0.0 && x != 0.0 {
                return None;
            }
            b[c] = x / pivot;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::store::Owner;
    use super::*;
    use crate::{check, Sources, World};
    use serde_json::{json, Value};
    use std::f64::consts::PI;
    use std::sync::Arc;
    use we_core::math;

    /// The world after so many seconds, with the thing `t` of the one node `a` in it, and its gaps.
    fn after(seconds: Ms, law: Value) -> (World, Vec<String>) {
        after_ms(seconds * 1000, json!([law]))
    }

    fn after_ms(until: Ms, laws: Value) -> (World, Vec<String>) {
        after_from("0", until, laws)
    }

    /// As `after_ms`, with this `x` at the start.
    fn after_from(x: &str, until: Ms, laws: Value) -> (World, Vec<String>) {
        let book = json!({
            "world": {"T_air": "300 K"},
            "cycles": {"round": "1000 s"},
            "words": {
                "x": ["1", "a number"], "y": ["1", "another number"], "up": ["s^-1", "how fast x rises"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": laws
        });
        let node = json!({
            "stuff": {"k1": "10 kg"}, "state": {"x": x, "y": "0"}, "par": {"up": "1 s^-1"}
        });
        ran(book, node, until)
    }

    /// The world after so many ms, with the thing `t` of this one node `a` in it, and its gaps.
    fn ran(book: Value, node: Value, until: Ms) -> (World, Vec<String>) {
        ran_with(book, json!({"nodes": {"a": node}}), until)
    }

    /// As `ran`, with the whole thing `t`.
    fn ran_with(book: Value, thing: Value, until: Ms) -> (World, Vec<String>) {
        let things = json!({ "t": thing });
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        w.run_to(until).unwrap();
        assert!(w.books().unwrap().is_zero());
        let gaps = w.gaps().map(|g| &g.note);
        let gaps = gaps.map(|n| format!("{} {}: {}", n.at, n.sort, n.text));
        let gaps = gaps.collect();
        (w, gaps)
    }

    fn near(w: &World, word: &str, want: f64, off: f64) {
        let got = w.get("t.a", word).unwrap().unwrap().value;
        assert!((got - want).abs() <= off, "{word}: {got} is not {want}");
    }

    #[test]
    fn a_pulse_of_an_hour_after_a_day_of_rest_is_not_stepped_over() {
        let (w, gaps) = after(
            864_000,
            json!({
                "id": "l1", "on": ["a"], "outside": "for the test",
                "num": {"peak": "1000 W", "late": "86400 s", "wide": "3600 s"},
                "do": [{"energy": "peak*exp(-((a.age-late)/wide)^2)", "from": "w", "to": "a"}]
            }),
        );
        // 1000 W x 3600 s x sqrt(pi) into 10 kJ/K.
        near(&w, "T", 300.0 + 360.0 * math::sqrt(PI), 1.0);
        assert!(gaps.is_empty(), "{gaps:?}");
        assert!(w.work().0 < 500, "{} steps", w.work().0);
    }

    #[test]
    fn a_pulse_much_shorter_than_its_cycle_comes_in_every_round() {
        let (w, gaps) = after(
            10_000,
            json!({
                "id": "l1", "on": ["a"], "num": {"late": "0.53", "wide": "0.004"},
                "do": [{"state": "a.x", "by": "a.up*exp(-((w.round-late)/wide)^2)"}]
            }),
        );
        // 4 s x sqrt(pi) in each of ten rounds.
        near(&w, "x", 40.0 * math::sqrt(PI), 1.0);
        assert!(gaps.is_empty(), "{gaps:?}");
    }

    #[test]
    fn a_rate_by_the_clock_that_has_no_bound_is_told() {
        // The lines have no answer for a tangent.
        let (w, gaps) = after(
            50_000,
            json!({
                "id": "l1", "on": ["a"], "num": {"long": "1e5 s"},
                "do": [{"state": "a.x", "by": "a.up*tan(a.age/long)"}]
            }),
        );
        near(&w, "x", -1e5 * math::ln(math::cos(0.5)), 10.0);
        let told = "l1@t.a unbounded: no bound was found for a rate that reads a clock; it was only looked at in places";
        assert_eq!(gaps, [told]);
    }

    /// The speed of 1 kg after so many ms of this push from rest, and what its payer has left.
    fn pushed(force: &str, held: &str, until: Ms) -> (f64, f64) {
        let book = json!({
            "world": {"T_air": "300 K"},
            "motions": {"x": {"speed": "vx", "inertia": "m"}},
            "words": {
                "x": ["m", "place"], "vx": ["m s^-1", "speed"], "held": ["J", "what is stored"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [{"id": "pushes", "on": ["a"], "do": [
                {"push": force, "along": "x", "by": "a.held"}
            ]}]
        });
        let node = json!({
            "stuff": {"k1": "1 kg"}, "energy": {"held": held},
            "state": {"x": "0 m", "vx": "0 m s^-1"}
        });
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        let things = json!({"t": {"nodes": {"a": node}}});
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        w.run_to(until).unwrap();
        assert!(w.books().unwrap().is_zero());
        let get = |word: &str| w.get("t.a", word).unwrap().unwrap().value;
        (get("vx"), get("held"))
    }

    #[test]
    fn a_push_from_rest_does_the_same_both_ways() {
        for held in ["1e-6 J", "1e4 J"] {
            for until in [1, 10, 1000] {
                let (there, left) = pushed("5 N", held, until);
                assert!(there > 0.0, "{held} {until} ms: {there}");
                assert_eq!(pushed("-5 N", held, until), (-there, left), "{held}");
            }
        }
        // Who has plenty pushes nearly in full: 5 m/s after a second, for 12.5 J.
        let (v, left) = pushed("5 N", "1e4 J", 1000);
        assert!((v - 5.0).abs() < 5e-3, "{v}");
        assert!((1e4 - left - 12.5).abs() < 0.025, "{left}");
    }

    #[test]
    fn a_slope_is_taken_to_the_side_to_which_a_state_goes() {
        let row = |sort: Sort, lo: Option<f64>| StoreRow {
            name: "t.a.x".to_string(),
            sort,
            owner: Owner::Node("t.a".to_string()),
            scale: 1.0,
            lo,
            hi: None,
            fixed: false,
        };
        let state = row(Sort::State, None);
        assert!(beside(&state, 0.0, 2.0) > 0.0);
        assert!(beside(&state, 0.0, 0.0) > 0.0);
        assert!(beside(&state, 0.0, -2.0) < 0.0);
        // Never below a limit, and never less stuff or energy.
        assert!(beside(&row(Sort::State, Some(0.0)), 0.0, -2.0) > 0.0);
        assert!(beside(&row(Sort::State, Some(0.0)), 1.0, -2.0) < 1.0);
        assert!(beside(&row(Sort::Energy, None), 1.0, -2.0) > 1.0);
    }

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
        Factors::of(rows).unwrap().solve(&mut b).unwrap();
        for (got, want) in b.iter().zip(x) {
            assert!((got - want).abs() < 1e-14, "{got} {want}");
        }
        let flat = vec![
            BTreeMap::from([(0, 1.0), (1, 1.0)]),
            BTreeMap::from([(0, 1.0), (1, 1.0)]),
        ];
        assert!(Factors::of(flat).is_none());
        // Something that grows faster than the step can follow, moving and at rest.
        let grows = Factors::of(vec![BTreeMap::from([(0, -1.0)])]).unwrap();
        assert!(grows.solve(&mut [1.0]).is_none());
        assert!(grows.solve(&mut [0.0]).is_some());
    }

    const TOO_FAST: &str =
        "t.a too fast: something changes too fast for the shortest step; its amount is rough";

    #[test]
    fn what_grows_faster_than_the_shortest_step_can_follow_is_told() {
        let grows = |by: &str| {
            let law = json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]});
            after(20, law)
        };
        // e^12 and e^5 in 1 ms: no number is given, least of all one that falls.
        for by in ["12000 s^-1*(1+a.x)", "5000 s^-1*(1+a.x)"] {
            let (w, gaps) = grows(by);
            assert_eq!(gaps, ["t.a stuck: cannot be stepped"], "{by}");
            near(&w, "x", 0.0, 0.0);
        }
        // e in 1 ms: followed, but not exactly. It ends at 1000.
        let (w, gaps) = grows("1000 s^-1*(1+a.x)*(1-a.x/1000)");
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "x", 1000.0, 1.0);
        // e in 1 s.
        let (w, gaps) = grows("1 s^-1*(1+a.x)*(1-a.x/1000)");
        assert!(gaps.is_empty(), "{gaps:?}");
        near(&w, "x", 1000.0, 1.0);
    }

    /// A row that adds to `word` at an even rate while `when` holds.
    fn adds(id: &str, when: &str, word: &str, by: &str) -> Value {
        json!({"id": id, "on": ["a"], "when": when, "do": [{"state": word, "by": by}]})
    }

    /// The scale of a state is 1e-3 and the ramp 1e-7 wide, so even these slow rows look there like growth of e^50 and more in 1 ms.
    #[test]
    fn a_slow_row_that_lifts_itself_over_its_threshold_goes_on() {
        let seeps =
            json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "0.00001 s^-1"}]});
        // A change of a condition may be passed over if it costs less than the 1e-4 by which a state near 0 may be off.
        let off = 3e-4;
        let mut steps = Vec::new();
        for (when, by, until, want) in [
            // kernel.py gives these numbers.
            ("a.x>0", "0.01 s^-1", 100, 9.91e-4),
            ("a.x>0", "0.01 s^-1", 1000, 0.0100),
            ("a.x>0", "0.01 s^-1", 2000, 0.0200),
            // The threshold is reached after 100 ms.
            ("a.x>1e-6", "0.05 s^-1", 2000, 0.0950),
        ] {
            let laws = json!([seeps, adds("l2", when, "a.x", by)]);
            let (w, gaps) = after_ms(until, laws);
            assert!(gaps.is_empty(), "{when} {until} ms: {gaps:?}");
            near(&w, "x", want, off);
            steps.push(w.work().0);
        }
        // Two rows that lift each other.
        let (w, gaps) = after_ms(
            1000,
            json!([
                seeps,
                adds("l2", "a.x>0", "a.y", "0.01 s^-1"),
                adds("l3", "a.y>0", "a.x", "0.01 s^-1")
            ]),
        );
        assert!(gaps.is_empty(), "{gaps:?}");
        near(&w, "x", 0.01, off);
        near(&w, "y", 0.01, off);
        steps.push(w.work().0);
        assert!(steps.iter().all(|n| *n < 200), "{steps:?}");
    }

    /// After 1 ms the row does a tenth of itself, but the second stage of the next step sees it whole. It must not throw x below 0, where the
    /// row would sleep for ever.
    #[test]
    fn a_stiff_row_that_starts_on_its_ramp_reaches_its_aim_and_is_told() {
        let seeps =
            json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "0.00001 s^-1"}]});
        for (by, want, off) in [
            ("3000 s^-1*(1-a.x)", 1.0, 1e-3),
            ("30000 s^-1*(1-a.x)", 1.0, 1e-3),
            ("1e5 s^-1*(1-a.x)", 1.0, 1e-3),
            ("1e6 s^-1*(1-a.x)", 1.0, 1e-3),
            // Not stiff, but the step in which it leaves the ramp is off by more than is allowed.
            ("1 s^-1", 1.0, 3e-3),
        ] {
            let (w, gaps) = after_ms(1000, json!([seeps, adds("l2", "a.x>0", "a.x", by)]));
            assert_eq!(gaps, [TOO_FAST], "{by}");
            near(&w, "x", want, off);
        }
    }

    /// The second stage reads the row below its threshold, where it sleeps. Without its correction there x would end below 0 for ever.
    #[test]
    fn a_stiff_row_that_is_whole_is_not_thrown_past_its_threshold() {
        for (x, by) in [
            ("1.5", "30000 s^-1*(1-a.x)"),
            ("2", "5000 s^-1*(1-a.x)"),
            ("3", "3000 s^-1*(1-a.x)"),
            // Here the two stages see no error at all.
            ("3", "3414 s^-1*(1-a.x)"),
            ("10", "1e5 s^-1*(1-a.x)"),
        ] {
            let (w, gaps) = after_from(x, 1000, json!([adds("l1", "a.x>0", "a.x", by)]));
            assert_eq!(gaps, [TOO_FAST], "{x} {by}");
            near(&w, "x", 1.0, 1e-3);
        }
        // The aim lies beyond the threshold: the row stops somewhere between the two.
        let falls = adds("l1", "a.x>0", "a.x", "-30000 s^-1*(1+a.x)");
        let (w, gaps) = after_from("1.5", 1000, json!([falls]));
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "x", -0.5, 0.5);
    }

    /// What throws a store is the sum of all that reaches it, however it is written.
    #[test]
    fn a_stiff_rate_in_several_parts_is_not_thrown_past_its_threshold() {
        let (gain, loss) = ("30000 s^-1", "-30000 s^-1*a.x");
        let one_law = json!([{"id": "l1", "on": ["a"], "when": "a.x>0", "do": [
            {"state": "a.x", "by": gain}, {"state": "a.x", "by": loss}
        ]}]);
        let two_laws = json!([
            adds("l1", "a.x>0", "a.x", gain),
            adds("l2", "a.x>0", "a.x", loss)
        ]);
        // Only the supply has a condition. Without it x would rest at 0.3.
        let damped_by_another = json!([
            adds("l1", "a.x>0.5", "a.x", "21000 s^-1"),
            {"id": "l2", "on": ["a"], "do": [{"state": "a.x", "by": "-30000 s^-1*(a.x-0.3)"}]}
        ]);
        for laws in [one_law, two_laws, damped_by_another] {
            let (w, gaps) = after_from("1.5", 1000, laws.clone());
            assert_eq!(gaps, [TOO_FAST], "{laws}");
            near(&w, "x", 1.0, 1e-3);
        }
    }

    /// The row ends rightly, but what it brings to its aim meanwhile must not be left far beyond it.
    #[test]
    fn a_row_that_falls_asleep_throws_nothing_else() {
        let laws = json!([{"id": "l1", "on": ["a"], "when": "a.x>0", "do": [
            {"state": "a.x", "by": "-1000 s^-1"}, {"state": "a.y", "by": "30000 s^-1*(1-a.y)"}
        ]}]);
        let (w, gaps) = after_from("0.5", 1000, laws);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "y", 1.0, 0.05);
    }

    /// x hops: above 0 it is drawn down, below 0 it is driven up. In the ms in which it passes 0 the second stage reads the row that draws down where
    /// it sleeps. That is right, for it has just ended, and nothing here is stiff.
    #[test]
    fn a_row_that_ends_at_its_threshold_on_the_way_is_no_gap() {
        for x in ["0.5", "0.4", "0.3", "0.2"] {
            let laws = json!([
                adds("l1", "a.x>0", "a.y", "-9.8 s^-1"),
                {"id": "l2", "on": ["a"], "do": [
                    {"state": "a.y", "by": "8 s^-1"}, {"state": "a.x", "by": "1 s^-1*a.y"}
                ]}
            ]);
            let (w, gaps) = after_from(x, 5000, laws);
            assert!(gaps.is_empty(), "{x}: {gaps:?}");
            // By hand: y^2/2 + 1.8 x above 0 and y^2/2 - 8 x below it stay what they were. A crossing is off by a ms at most.
            let now = |word: &str| w.get("t.a", word).unwrap().unwrap().value;
            let (at, speed) = (now("x"), now("y"));
            let held = 0.5 * speed * speed + if at > 0.0 { 1.8 * at } else { -8.0 * at };
            let want = 1.8 * x.parse::<f64>().unwrap();
            assert!((held - want).abs() < 0.08, "{x}: {held} is not {want}");
        }
    }

    #[test]
    fn what_follows_something_stiff_is_stiff_too() {
        // Flow i reaches store i. Store 1 follows store 0, 2 follows 1, and 3 follows nobody.
        let targets: Vec<Vec<(usize, f64)>> = (0..4).map(|c| vec![(c, 1.0)]).collect();
        let slopes = [
            BTreeMap::from([(0, -30000.0)]),
            BTreeMap::from([(0, 0.1)]),
            BTreeMap::from([(1, 0.1)]),
            BTreeMap::from([(3, -1.0)]),
        ];
        let found = stiff(&[31.0, 1.0, 1.0, 1.001], &targets, &slopes);
        assert_eq!(found, BTreeSet::from([0, 1, 2]));
        // The other way round nothing is passed on.
        let found = stiff(&[1.0, 1.0, 31.0, 1.001], &targets, &slopes);
        assert_eq!(found, BTreeSet::from([2]));
    }

    /// Without a ramp the second stage reads the row whole, and two stages still pass the aim by up to a fifth of the way.
    #[test]
    fn a_stiff_row_without_a_ramp_is_not_thrown_past_its_threshold() {
        for (x, by) in [
            ("10", "30000 s^-1*(1-a.x)"),
            ("10", "5000 s^-1*(1-a.x)"),
            // Here the two stages see no error at all.
            ("12", "3414 s^-1*(1-a.x)"),
        ] {
            let (w, gaps) = after_from(x, 1000, json!([adds("l1", "a.x>=0", "a.x", by)]));
            assert_eq!(gaps, [TOO_FAST], "{x} {by}");
            near(&w, "x", 1.0, 1e-3);
        }
        // Far from the threshold nothing is lost by it.
        let stays = adds("l1", "a.x>=-5", "a.x", "30000 s^-1*(1-a.x)");
        let (w, gaps) = after_from("10", 1000, json!([stays]));
        assert!(gaps.is_empty(), "{gaps:?}");
        near(&w, "x", 1.0, 1e-3);
        // Where it is thrown to, the rate has no value.
        let ends = adds("l1", "a.x>=0", "a.x", "30000 s^-1*(1-sqrt(a.x))");
        let (_, gaps) = after_from("10", 1000, json!([ends]));
        assert!(gaps.iter().any(|g| g == TOO_FAST), "{gaps:?}");
    }

    #[test]
    fn what_is_thrown_past_its_aim_starts_no_event_and_changes_no_side() {
        let falls =
            json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "30000 s^-1*(1-a.x)"}]});
        let event = json!({
            "id": "l2", "on": ["a"], "event": true, "when": "a.x<0",
            "do": [{"state": "a.y", "by": "1"}]
        });
        let (w, gaps) = after_from("10", 1000, json!([falls, event]));
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "x", 1.0, 1e-3);
        near(&w, "y", 0.0, 0.0);
        let chooses = json!({"id": "l1", "on": ["a"], "do": [
            {"state": "a.x", "by": "if(a.x>=0, 30000 s^-1*(1-a.x), 0 s^-1)"}
        ]});
        let (w, gaps) = after_from("10", 1000, json!([chooses]));
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "x", 1.0, 1e-3);
    }

    /// Beyond the aim the rate is 0 or nearly so, and nothing would bring back what is thrown there. The two stages leave the first one at -1217.8.
    #[test]
    fn a_stiff_rate_that_a_function_cuts_off_stops_at_its_aim_and_is_told() {
        for (x, by) in [
            ("1000", "0 s^-1-max(0 s^-1, 5000 s^-1*(a.x-1))"),
            ("1000", "-max(0 s^-1, 2000 s^-1*(a.x-1))"),
            // Here the two stages see no error at all.
            ("1000", "-max(0 s^-1, 3414 s^-1*(a.x-1))"),
            ("2", "-max(0 s^-1, 30000 s^-1*(a.x-1))"),
            ("1.05", "-max(0 s^-1, 1e6 s^-1*(a.x-1))"),
            ("-1000", "max(0 s^-1, 5000 s^-1*(1-a.x))"),
            ("1000", "min(0 s^-1, 5000 s^-1*(1-a.x))"),
            // It is cut off at a little more than 0.
            ("1000", "-max(1e-6 s^-1, 5000 s^-1*(a.x-1))"),
        ] {
            let row = json!([{"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]}]);
            for until in [100, 2000] {
                let (w, gaps) = after_from(x, until, row.clone());
                assert_eq!(gaps, [TOO_FAST], "{x} {by}");
                near(&w, "x", 1.0, 1e-3);
            }
        }
        // A condition that holds all the while changes nothing.
        let row = adds("l1", "a.x>-1e6", "a.x", "-max(0 s^-1, 5000 s^-1*(a.x-1))");
        let (w, gaps) = after_from("1000", 1000, json!([row]));
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "x", 1.0, 1e-3);
    }

    #[test]
    fn a_rate_that_is_cut_off_but_not_thrown_is_no_gap() {
        for by in [
            "-max(0 s^-1, 1 s^-1*(a.x-1))",
            "-max(0 s^-1, 1000 s^-1*(a.x-1))",
            "-5000 s^-1*(a.x-1)",
        ] {
            let row = json!([{"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]}]);
            let (w, gaps) = after_from("10", 20_000, row);
            assert!(gaps.is_empty(), "{by}: {gaps:?}");
            near(&w, "x", 1.0, 1e-3);
        }
    }

    #[test]
    fn heat_and_stuff_stop_at_the_aim_of_a_rate_that_is_cut_off() {
        let book = json!({
            "world": {"T_air": "300 K"},
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [{"id": "l1", "on": ["a"], "outside": "for the test", "makes_work": "for the test", "do": [
                {"energy": "max(0 W, 1e8 W K^-1*(a.T-350 K))", "from": "a", "to": "w"}
            ]}]
        });
        let node = json!({"stuff": {"k1": "10 kg"}, "T": "500 K"});
        let (w, gaps) = ran(book, node, 1000);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "T", 350.0, 0.3);

        let rate = "max(0 kg s^-1, 5000 s^-1*(a.kg.k1-1 kg))";
        let (w, gaps) = turned_over(&[("l1", rate, false)]);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "kg.k1", 1.0, 5e-3);
        near(&w, "kg.k2", 10.0, 5e-3);
    }

    /// `b` pours 1 kg/s of k1 at 600 K into `a`, which holds `stuff` at `t`, and this law acts too.
    /// `moves`: is the speed of a node a real one, so that its inertia is read?
    fn poured(
        (stuff, t): (&str, &str),
        moves: bool,
        law: Value,
        until: Ms,
    ) -> (World, Vec<String>) {
        let motions = if moves {
            json!({"p": {"speed": "u", "inertia": "m"}})
        } else {
            json!({})
        };
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "p": ["m", "a place"], "u": ["m s^-1", "its speed"],
                "rub": ["kg s^-1", "force for each m/s"], "pump": ["kg s^-1", "what is pumped"],
                "lead": ["W K^-1", "heat that is lost for each degree"]
            },
            "motions": motions,
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [
                {"id": "pours", "on": ["a", "b"], "do": [{"move": "l.pump", "of": "k1", "from": "b", "to": "a"}]},
                law
            ]
        });
        let a = json!({
            "stuff": {"k1": stuff}, "T": t, "state": {"u": "5 m s^-1"},
            "par": {"rub": "1e6 kg s^-1", "lead": "10 W K^-1"}
        });
        let b = json!({"stuff": {"k1": "100 kg"}, "T": "600 K", "state": {"u": "5 m s^-1"}});
        let link = json!({"a": "a", "b": "b", "par": {"pump": "1 kg s^-1"}});
        let thing = json!({"nodes": {"a": a, "b": b}, "links": [link]});
        ran_with(book, thing, until)
    }

    /// At the start the loss is stiff for so little stuff, but after 1 ms there is a thousand times as much.
    #[test]
    fn a_crumb_that_is_filled_with_hot_stuff_is_no_gap() {
        let cools = json!({
            "id": "cools", "on": ["a"], "outside": "for the test", "makes_work": "for the test",
            "do": [{"energy": "a.lead*(a.T-300 K)", "from": "a", "to": "w"}]
        });
        // Without motion nothing but the heat capacity says that the stuff grows.
        for moves in [true, false] {
            let (w, _) = poured(("1e-6 kg", "301 K"), moves, cools.clone(), 1000);
            let end = w.look(1000).unwrap();
            let told: Vec<_> = end.gaps().collect();
            assert!(told.is_empty(), "{moves}: {told:?}");
            near(&end, "kg.k1", 1.0, 1e-3);
            // 1000 W/K come in with the stuff, and 10 W/K are lost.
            near(&end, "T", 597.0, 0.5);
        }
    }

    /// At the start of the ms the rate is flat, so its slope says nothing of the aim. Untold, the first one would rest at 0.
    #[test]
    fn a_flat_rate_that_is_cut_off_within_a_ms_stops_at_its_aim_and_is_told() {
        for (x, by) in [
            ("1000", "-5000 s^-1*min(1, max(0, a.x-1))"),
            ("3", "-5000 s^-1*min(1, max(0, a.x-1))"),
            ("3.3", "-5000 s^-1*min(1, max(0, a.x-1))"),
            ("-1", "5000 s^-1*min(1, max(0, 1-a.x))"),
            // The cut is much narrower than the way of one ms.
            ("1.01", "-5000 s^-1*min(1, max(0, 1e6*(a.x-1)))"),
            // What drives it is even, and what stops it comes up on the way.
            ("-1.3", "5000 s^-1 - 5000 s^-1*min(1, max(0, a.x))"),
        ] {
            let row = json!([{"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]}]);
            let (w, gaps) = after_from(x, 1000, row);
            assert_eq!(gaps, [TOO_FAST], "{x} {by}");
            near(&w, "x", 1.0, 1e-3);
        }
        // The same in two laws.
        let two = json!([
            {"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "5000 s^-1"}]},
            {"id": "l2", "on": ["a"], "do": [{"state": "a.x", "by": "-5000 s^-1*min(1, max(0, a.x))"}]}
        ]);
        let (w, gaps) = after_from("-1.3", 1000, two);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "x", 1.0, 1e-3);
    }

    #[test]
    fn a_flat_flow_that_is_cut_off_within_a_ms_stops_at_its_aim() {
        // 0.2 kg in each ms, from 10 kg. It is thrown past those aims that do not lie at the end of a ms.
        for aim in [9.95, 9.97, 9.85, 1.05] {
            let rate = format!("200 kg s^-1*min(1, max(0, (a.kg.k1-{aim} kg)/(0.01 kg)))");
            let (w, gaps) = turned_over(&[("l1", &rate, false)]);
            assert_eq!(gaps, [TOO_FAST], "{aim}");
            near(&w, "kg.k1", aim, 5e-3);
            near(&w, "kg.k2", 11.0 - aim, 5e-3);
        }
        // 100 K in each ms, from 500 K.
        let book = json!({
            "world": {"T_air": "300 K"},
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [{"id": "l1", "on": ["a"], "outside": "for the test", "makes_work": "for the test", "do": [
                {"energy": "1e9 W*min(1, max(0, (a.T-470 K)/(1 K)))", "from": "a", "to": "w"}
            ]}]
        });
        let node = json!({"stuff": {"k1": "10 kg"}, "T": "500 K"});
        let (w, gaps) = ran(book, node, 1000);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "T", 470.0, 0.3);
    }

    /// The speed of 1 kg goes through 5e-4 m/s in the first ms, and 1e-4 is allowed.
    #[test]
    fn a_push_that_ends_with_its_payer_is_no_gap_but_a_cut_beside_it_is_told() {
        let end = |v: &str, laws: Value| {
            let book = json!({
                "world": {"T_air": "300 K"},
                "motions": {"p": {"speed": "u", "inertia": "m"}},
                "words": {
                    "p": ["m", "a place"], "u": ["m s^-1", "its speed"],
                    "held": ["J", "an empty store"], "rich": ["J", "a full store"]
                },
                "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
                "laws": laws
            });
            let node = json!({
                "stuff": {"k1": "1 kg"}, "energy": {"held": "0 J", "rich": "1e4 J"},
                "state": {"p": "0 m", "u": v}
            });
            ran(book, node, 1000)
        };
        // It may brake the node, but it has nothing to drive it with.
        let brakes = json!({"id": "l1", "on": ["a"], "do": [
            {"push": "1 N", "along": "p", "by": "a.held", "to": "a"}
        ]});
        let (w, gaps) = end("-2e-4 m s^-1", json!([brakes]));
        assert!(gaps.is_empty(), "{gaps:?}");
        near(&w, "u", 0.0, 1e-6);
        near(&w, "held", 0.0, 0.0);
        // The same push does nothing from the start, and a function cuts off another one.
        let drives = json!({"id": "l2", "on": ["a"], "do": [
            {"push": "1 N*min(1, max(0, (3e-4 m s^-1 - a.u)/(1e-6 m s^-1)))", "along": "p", "by": "a.rich", "to": "a"}
        ]});
        let (w, gaps) = end("1e-4 m s^-1", json!([brakes, drives]));
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "u", 3e-4, 1e-5);
    }

    #[test]
    fn only_a_rate_that_is_cut_off_stops_a_store() {
        // The way is 2.5 long, from 3 to 0.5, and the rate would go 5 in the step.
        let flat = |s: f64| 2.0 * (3.0 - 2.5 * s - 1.0).clamp(0.0, 1.0);
        let share = stop(flat, 0.0, 1e-4, false).unwrap();
        // It comes to 2 after 0.2 of the time, and then nearer to 1 by e^-5 in each whole step.
        let want = (2.0 - math::exp(-4.0)) / 2.5;
        assert!(share < 0.8 && (share - want).abs() < 0.01, "{share}");
        // The same way, but nobody minds.
        assert!(stop(flat, 0.0, 0.3, false).is_none());
        // Straight to the aim at the very end, past it and back, and even all the way.
        assert!(stop(|s| 2.4 * (1.0 - s), 0.0, 1e-4, false).is_none());
        assert!(stop(|s| 5.0 * (0.9 - s), -0.5, 1e-4, false).is_none());
        assert!(stop(|_| 1.0, 1.0, 1e-4, false).is_none());
        // What rests at the start is not driven on, and a rate without a number says nothing.
        assert!(stop(|_| 0.0, 0.0, 1e-4, false).is_none());
        assert!(stop(|_| f64::NAN, 0.0, 1e-4, false).is_none());
        // The same force to both sides of 0.6: it is stopped there if the end is known to lie beyond a bend.
        let both = |s: f64| (100.0 * (0.6 - s)).clamp(-1.0, 1.0);
        assert!(stop(both, -1.0, 1e-4, false).is_none());
        let share = stop(both, -1.0, 1e-4, true).unwrap();
        assert!(share <= 0.6 && share > 0.59, "{share}");
    }

    /// The same force on both sides of the aim: the two stages of a ms cancel, and x would stand still where it is.
    #[test]
    fn a_rate_that_is_flat_on_both_sides_of_its_aim_comes_to_it_and_is_told() {
        for (x, by, aim) in [
            ("1000", "-5000 s^-1*max(-1, min(1, a.x))", 0.0),
            ("999", "-5000 s^-1*max(-1, min(1, a.x))", 0.0),
            ("3", "-5000 s^-1*max(-1, min(1, a.x))", 0.0),
            ("-3", "-5000 s^-1*max(-1, min(1, a.x))", 0.0),
            ("1", "-5 s^-1*max(-1, min(1, a.x/0.001))", 0.0),
            // It drives less to one side than to the other.
            ("9.1", "-5000 s^-1*max(-1, min(0.3, a.x-1.7))", 1.7),
            ("3.3", "-5000 s^-1*max(-0.01, min(1, a.x-1))", 1.0),
        ] {
            let row = json!([{"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]}]);
            let (w, gaps) = after_from(x, 10_000, row);
            assert_eq!(gaps, [TOO_FAST], "{x} {by}");
            near(&w, "x", aim, 1e-3);
        }
        // What drives it and what stops it are two laws.
        let two = json!([
            {"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "2000 s^-1"}]},
            {"id": "l2", "on": ["a"], "do": [{"state": "a.x", "by": "-5000 s^-1*max(-1, min(1, a.x))"}]}
        ]);
        let (w, gaps) = after_from("7.7", 10_000, two);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "x", 0.4, 1e-3);
    }

    #[test]
    fn one_stage_comes_past_the_aim_of_a_bent_rate_only() {
        // Straight, however fast, and however the other stores have changed what it does at first.
        for goes in [1e-3, 1.0, 27.78, 1e6] {
            for falls in [0.0, 0.5, 2.0, 51.25, 1e9] {
                let at = one_stage(goes, falls);
                assert!(at > 0.0 && at <= 1.0, "{goes} {falls}: {at}");
                // It is brought back from the end of the way, but not from there.
                if falls > goes {
                    assert!(goes - falls * at > 0.0, "{goes} {falls}: {at}");
                }
            }
        }
        // Flat at first, and then the same force from the other side.
        assert_eq!(one_stage(1.0, 0.0), 1.0);
        assert_eq!(one_stage(3.0, 0.0), 1.0);
        // It rises at first, or its slope has no number.
        assert_eq!(one_stage(1.0, -5.0), 1.0);
        assert_eq!(one_stage(1.0, f64::NAN), 1.0);
    }

    /// The mass that comes in changes the inertia in each step, but the friction is what turns round.
    #[test]
    fn dry_friction_that_turns_round_while_mass_comes_in_is_told() {
        let rubs = json!({
            "id": "rubs", "on": ["a"],
            "do": [{"push": "-3e4 N*max(-1, min(1, a.u/(0.001 m s^-1)))", "along": "p", "to": "a"}]
        });
        let (w, gaps) = poured(("10 kg", "300 K"), true, rubs, 100);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "u", 0.0, 1e-3);
    }

    /// It turns round above its own threshold, and one stage ends below it. There the row counts as whole.
    #[test]
    fn a_rate_that_turns_round_above_its_own_threshold_comes_to_its_aim_and_is_told() {
        let by = "-5000 s^-1*max(-1, min(1, a.x-1.7))";
        let (w, gaps) = after_from("9.1", 10_000, json!([adds("l1", "a.x>0", "a.x", by)]));
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "x", 1.7, 1e-3);
    }

    /// The legs fade within a ms, for the food comes down to its threshold. Then the drag slows the runner, whom whole legs would drive again.
    /// That is a ramp of another store, and no rate has turned round.
    #[test]
    fn a_push_that_fades_at_the_threshold_of_its_payer_is_no_turn() {
        let book = json!({
            "world": {"T_air": "300 K"},
            "motions": {"p": {"speed": "u", "inertia": "m"}},
            "words": {
                "p": ["m", "a place"], "u": ["m s^-1", "its speed"], "food": ["J", "what is stored"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [
                {"id": "legs", "on": ["a"], "when": "a.food>100 J", "do": [
                    {"push": "40 N", "along": "p", "by": "a.food", "to": "a"}
                ]},
                {"id": "drag", "on": ["a"], "do": [
                    {"push": "-4 kg s^-1*a.u", "along": "p", "to": "a"}
                ]}
            ]
        });
        let node = json!({
            "stuff": {"k1": "4 kg"}, "energy": {"food": "100.19 J"},
            "state": {"p": "0 m", "u": {"value": "10 m s^-1", "scale": 0.05}}
        });
        let (w, gaps) = ran(book, node, 1000);
        assert!(gaps.is_empty(), "{gaps:?}");
        // 10 m/s and what 0.19 J add to it, times e^-1.
        near(&w, "u", 3.6805, 0.01);
    }

    /// The speed of 10 kg on a slope after 5 s. Dry friction of so many N fades below the speed `creep`, and 25 N pull.
    fn on_a_slope(speed: &str, friction: f64, creep: f64) -> (World, Vec<String>) {
        let rubs = format!("-{friction} N*max(-1, min(1, a.u/({creep} m s^-1)))");
        let book = json!({
            "world": {"T_air": "300 K"},
            "motions": {"p": {"speed": "u", "inertia": "m"}},
            "words": {
                "p": ["m", "a place"], "u": ["m s^-1", "its speed"], "held": ["J", "what is stored"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [
                {"id": "pulls", "on": ["a"], "do": [{"push": "25 N", "along": "p", "by": "a.held", "to": "a"}]},
                {"id": "rubs", "on": ["a"], "do": [{"push": rubs, "along": "p", "to": "a"}]}
            ]
        });
        let node = json!({
            "stuff": {"k1": "10 kg"}, "energy": {"held": "1e4 J"}, "state": {"p": "0 m", "u": speed}
        });
        ran(book, node, 5000)
    }

    #[test]
    fn dry_friction_holds_at_the_speed_at_which_it_equals_the_pull() {
        for (speed, friction, creep) in [
            ("0 m s^-1", 40.0, 0.001),
            ("0 m s^-1", 40.0, 0.0001),
            ("1 m s^-1", 400.0, 0.01),
            ("1 m s^-1", 4000.0, 0.01),
            ("-1 m s^-1", 4000.0, 0.01),
        ] {
            let (w, gaps) = on_a_slope(speed, friction, creep);
            // It may be right without a gap, but nothing else may be told.
            assert!(gaps.iter().all(|g| g == TOO_FAST), "{gaps:?}");
            near(&w, "u", creep * 25.0 / friction, 1e-5);
        }
        // It fades over many ms: nothing is rough.
        let (w, gaps) = on_a_slope("0 m s^-1", 40.0, 0.01);
        assert!(gaps.is_empty(), "{gaps:?}");
        near(&w, "u", 0.00625, 1e-5);
    }

    /// Each of the two loses or gains 1 m/s in a ms, so one ms would only change them about. Neither has an aim while the other stands still.
    #[test]
    fn two_who_rub_on_each_other_come_to_one_speed_and_are_told() {
        let book = json!({
            "world": {"T_air": "300 K"},
            "motions": {"p": {"speed": "u", "inertia": "m"}},
            "words": {"p": ["m", "a place"], "u": ["m s^-1", "its speed"], "grip": ["N", "friction"]},
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [{"id": "rubs", "on": ["a", "b"], "do": [{
                "push": "-l.grip*max(-1, min(1, (a.u-b.u)/(0.001 m s^-1)))",
                "along": "p", "to": "b", "against": "b"
            }]}]
        });
        let node = |u: &str| json!({"stuff": {"k1": "1 kg"}, "state": {"p": "0 m", "u": u}});
        let link = json!({"a": "a", "b": "b", "par": {"grip": "1000 N"}});
        let thing = json!({
            "nodes": {"a": node("1 m s^-1"), "b": node("0 m s^-1")}, "links": [link]
        });
        let (w, gaps) = ran_with(book, thing, 1000);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "u", 0.5, 1e-3);
        let other = w.get("t.b", "u").unwrap().unwrap().value;
        assert!((other - 0.5).abs() < 1e-3, "{other}");
    }

    /// The force on it turns round because its place changes, not its speed. That is no aim, and nothing is held back.
    #[test]
    fn what_bounces_off_the_ground_has_no_aim_there() {
        let (w, gaps) = after_from(
            "0.1",
            3000,
            json!([{"id": "l1", "on": ["a"], "do": [
                {"state": "a.y", "by": "-9.8 s^-1 + max(0 s^-1, -20000 s^-1*a.x)"},
                {"state": "a.x", "by": "1 s^-1*a.y"}
            ]}]),
        );
        assert!(gaps.is_empty(), "{gaps:?}");
        near(&w, "x", 0.045, 0.08);
    }

    /// What comes in meanwhile does not hide the cut.
    #[test]
    fn a_brake_that_is_cut_off_stops_at_its_aim_while_mass_comes_in() {
        let brakes = json!({
            "id": "brakes", "on": ["a"],
            "do": [{"push": "-max(0 N, a.rub*(a.u-1 m s^-1))", "along": "p", "to": "a"}]
        });
        let (w, gaps) = poured(("10 kg", "300 K"), true, brakes, 100);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "u", 1.0, 0.02);
    }

    #[test]
    fn a_flow_over_many_stores_damps_each_of_them() {
        // One flow out of three stores that slow it down by a third each; a second one only follows store 0.
        let targets = [vec![(0, -1.0), (1, -1.0), (2, -1.0)], vec![(3, 1.0)]];
        let slopes = [
            BTreeMap::from([(0, 300.0), (1, 300.0), (2, 300.0)]),
            BTreeMap::from([(0, 5000.0)]),
        ];
        let found = damped(1e-3, 4, &targets, &slopes);
        assert_eq!(found, BTreeSet::from([0, 1, 2]));
        assert!(damped(1e-4, 4, &targets, &slopes).is_empty());
    }

    /// 10 kg of k1 and 1 kg of k2 after a second. Each law turns k1 into k2 by its rate; `reverse` says if it can turn it back.
    fn turned_over(rows: &[(&str, &str, bool)]) -> (World, Vec<String>) {
        let laws = rows
            .iter()
            .map(|(id, rate, _)| json!({"id": id, "on": ["a", "r"], "do": [{"turn": rate}]}));
        let reactions = rows.iter().map(|(id, _, reverse)| {
            let mut row =
                json!({"id": format!("by {id}"), "by": [id], "turn": {"k1": -1, "k2": 1}});
            if *reverse {
                row["reverse"] = json!(true);
            }
            row
        });
        let book = json!({
            "world": {"T_air": "300 K"},
            "kinds": {
                "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
                "k2": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}
            },
            "reactions": reactions.collect::<Vec<_>>(),
            "laws": laws.collect::<Vec<_>>()
        });
        let node = json!({"stuff": {"k1": "10 kg", "k2": "1 kg"}});
        ran(book, node, 1000)
    }

    /// It has no `when`, but it sleeps when nothing is left, and past its aim it would run backwards. Neither may be where it is thrown to.
    #[test]
    fn a_stiff_reaction_that_cannot_run_backwards_stops_at_its_aim() {
        for (rate, told) in [
            ("1000 s^-1*(a.kg.k1-1 kg)", false),
            // Thrown past the aim, but not to the end of the store.
            ("2600 s^-1*(a.kg.k1-1 kg)", true),
            ("5000 s^-1*(a.kg.k1-1 kg)", true),
            ("30000 s^-1*(a.kg.k1-1 kg)", true),
            ("5000 s^-1*(a.kg.k1-7 kg)", true),
        ] {
            let aim = if rate.contains("7 kg") { 7.0 } else { 1.0 };
            let (w, gaps) = turned_over(&[("l1", rate, false)]);
            assert_eq!(gaps.iter().any(|g| g == TOO_FAST), told, "{rate}: {gaps:?}");
            near(&w, "kg.k1", aim, 5e-3);
            near(&w, "kg.k2", 11.0 - aim, 5e-3);
        }
    }

    #[test]
    fn a_stiff_reaction_that_uses_all_up_is_no_gap() {
        for rate in ["5000 s^-1*a.kg.k1", "30000 s^-1*a.kg.k1"] {
            let (w, gaps) = turned_over(&[("l1", rate, false)]);
            assert!(gaps.is_empty(), "{rate}: {gaps:?}");
            near(&w, "kg.k1", 0.0, 1e-6);
            near(&w, "kg.k2", 11.0, 1e-6);
        }
    }

    /// The stiff one can turn back by itself, but the slow one must not go to sleep because of it.
    #[test]
    fn what_a_reaction_eats_is_not_thrown_to_its_end_by_another() {
        let (w, gaps) = turned_over(&[
            ("l1", "5000 s^-1*(a.kg.k1-1 kg)", true),
            ("l2", "0.001 kg s^-1", false),
        ]);
        assert_eq!(gaps, [TOO_FAST]);
        near(&w, "kg.k1", 1.0, 5e-3);
    }

    #[test]
    fn a_row_that_comes_to_its_threshold_and_stops_there_is_no_gap() {
        for by in ["-1 s^-1", "-20 s^-1*(0.1+a.x)"] {
            let (w, gaps) = after_from("0.5", 1000, json!([adds("l1", "a.x>0", "a.x", by)]));
            assert!(gaps.is_empty(), "{by}: {gaps:?}");
            near(&w, "x", 0.0, 2e-3);
        }
    }

    /// Low on the ramp the row does so small a part of itself that a step can be taken, roughly and told; above it there is none.
    #[test]
    fn a_ramp_hides_no_growth_of_the_rate_itself() {
        let seeps =
            json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "0.00001 s^-1"}]});
        let bursts = adds("l2", "a.x>0", "a.x", "12000 s^-1*(1+a.x)");
        let (w, gaps) = after_ms(20, json!([seeps, bursts]));
        let stuck = "t.a stuck: cannot be stepped".to_string();
        assert!(gaps.contains(&stuck), "{gaps:?}");
        assert!(w.get("t.a", "x").unwrap().unwrap().value > 0.0);
    }

    #[test]
    fn what_could_grow_fast_but_rests_at_0_holds_nothing_up() {
        let (w, gaps) = after(
            100,
            json!({
                "id": "l1", "on": ["a"], "outside": "for the test",
                "do": [
                    {"state": "a.x", "by": "12000 s^-1*a.x"},
                    {"energy": "1000 W", "from": "w", "to": "a"}
                ]
            }),
        );
        assert!(gaps.is_empty(), "{gaps:?}");
        near(&w, "x", 0.0, 0.0);
        near(&w, "T", 310.0, 1e-3);
        assert!(w.work().0 < 100, "{} steps", w.work().0);
    }
}
