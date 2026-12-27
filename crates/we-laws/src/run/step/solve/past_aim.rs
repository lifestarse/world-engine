//! What is taken instead of a last step that throws a store past its aim.
//!
//! Each function here answers one way in which a step of 1 ms can be too long. Part 3 of the plan cuts such a ms into pieces, and then this file
//! goes as a whole. Until then nothing new comes in: a new case is written down for part 3.
use super::super::super::bind::{Bound, Island, Pulse};
use super::super::super::motion::Inertia;
use super::super::super::store::{SlotId, Sort};
use super::super::eval::{flags, gauge, level, rates, seat, seconds, Flags, Point, Rest};
use super::super::Ctx;
use super::amounts::{each_onto, ended, into, net, onto, size};
use super::method::{beside, has_ramp, without_ramps, work_out, Ramps};
use super::{allowed, Span, Trial};
use crate::expr::code::Op;
use std::collections::{BTreeMap, BTreeSet};

/// In a step of any length, two stages let a row that damps and stays whole do at most 1.43 times what one stage lets it do. More than
/// this is a throw.
const THROW: f64 = 1.5;
/// The share of a step over which the slope along it is taken ([`straight`]).
const NUDGE: f64 = 1e-6;
/// A rate of which no more than this share is left counts as cut off to nearly 0 ([`stop`]).
const SPENT: f64 = 0.01;
/// Into so many parts the way of a store is cut to find where it stops, and the part in which it stops again, [`ZOOMS`] times in all.
/// A power of two, so that the places are exact.
const PARTS: u32 = 16;
const ZOOMS: u32 = 5;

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
pub(super) fn instead(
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
        .filter_map(|(l, flags)| Some((ctx.binding.law(*l)?, *flags)))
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
pub(super) fn turned_back(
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
        .map(|(l, flags)| Some((ctx.binding.law(*l)?, *flags)))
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
pub(super) fn one_stage(goes: f64, falls: f64) -> f64 {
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
pub(super) fn stopped(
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
        .map(|(l, flags)| Some((ctx.binding.law(*l)?, *flags)))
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
pub(super) fn stop(
    mut rate: impl FnMut(f64) -> f64,
    at_end: f64,
    least: f64,
    turned: bool,
) -> Option<f64> {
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
    for law in isl.laws.iter().filter_map(|l| ctx.binding.law(*l)) {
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
