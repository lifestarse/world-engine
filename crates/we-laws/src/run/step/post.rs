//! Amounts become whole grains, with one number on both sides (`post` of kernel.py).
use super::super::bind::{Bound, Flow, HeatPass, Island, Part, What};
use super::super::gauge::Warmth;
use super::super::grains::Grains;
use super::super::place::HEAT;
use super::super::store::{Owner, SlotId, Sort, StoreRow};
use super::super::world::GapNote;
use super::super::T0;
use super::eval::{capacity, is_energy, level, reach, seat, temperature};
use super::Ctx;
use crate::book::{Grain, Kind};
use crate::error::{LawsError, Result};
use std::collections::{BTreeMap, BTreeSet};
use we_core::math;

/// Rounds in which laws shrink so that nobody gives more than there is.
const ROUNDS: usize = 8;
/// Rounds in which a law is cut by grains; after them it does nothing in this step.
const TRIMS: usize = 64;
/// A share below this one is less than what was asked for, and not only its rounding.
const WHOLE: f64 = 1.0 - 1e-9;
/// Less than this share of the scale of a store is crumbs.
const CRUMBS: f64 = 1e-3;
/// What is left of a store after so much of it went is only the rounding of f64, 2^-40.
const ROUNDING: f64 = 1.0 / 1_099_511_627_776.0;
/// Heat below 0 K by less than this share of the numbers it was worked out from is their rounding, as for a hand that takes heat.
const HAIR: f64 = 1e-12;
/// Heat is watched here only in steps up to this length, s (1 ms and its rounding).
const SHORTEST_S: f64 = 1.5e-3;
/// Grains of 2^-100 kg in one of 2^-64.
const MASS_IN_FINE: i64 = 1 << 36;
/// With one of these factors most numbers that a person writes down become whole.
static FACTORS: [f64; 9] = [1.0, 2.0, 4.0, 8.0, 10.0, 100.0, 1e3, 1e4, 1e6];

#[derive(Clone, Debug, PartialEq)]
pub struct Posted {
    /// As [`super::Ahead::values`].
    pub values: Vec<f64>,
    /// As [`super::Ahead::moved`]. Without zeros.
    pub moved: Vec<(SlotId, Grains)>,
    /// Stores that had less than was asked of them; sorted by name. For an event: then nothing of it is done.
    pub short: Vec<SlotId>,
    /// A store with something in it ran dry inside the step: a shorter one must be tried.
    pub ran_dry: bool,
    /// Laws of which something could not be done, though nothing was short: an inertia that would not stay above 0.
    pub gaps: Vec<GapNote>,
}

/// How amounts are done.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Manner {
    /// At once: wholly or not at all.
    Event,
    /// Over a step.
    Running { length_s: f64 },
    /// Over a step that cannot be made shorter, with the amounts of [`super::solve::Span::rough`]: no node comes to 0 K.
    Rough,
}

/// What the takers of a store want (0 or less) and what comes into it (0 or more).
#[derive(Copy, Clone, Debug, Default)]
struct Need {
    out: f64,
    into: f64,
}

/// One law with its amounts.
pub(super) struct Deed<'a> {
    pub(super) law: &'a Bound,
    pub(super) amounts: &'a [f64],
    /// What each flow takes from (negative) or brings to a store with a limit.
    pulls: Vec<(SlotId, f64)>,
    /// How much of all of it is done.
    pub(super) share: f64,
}

/// Posts the amounts of the laws `acting`. `start` is what the stores of the island hold.
///
/// * **Never more than is there.** If takers want more than a store holds above its lower limit (or more would come than fits under
///   the upper one), each law that takes from it shrinks as a whole, all its flows by one factor; up to 8 rounds, because what
///   shrinks also gives less. If after them a store would still go below its limit by grains, the largest taker's law is cut to what is there: no kind
///   and no named store ever holds less than 0 grains. Heat may only be taken down to 0 K; in a step above 1 ms that is left to the caller, who
///   takes a shorter one. (Heat that goes with a mass that moves is not taken in this sense: the temperature stays. Nor is heat that is sent
///   away with a carrier; there too the caller looks at what is left.)
/// * **A rough step** counts all that a law takes out of a node from 0 K: the heat, and what its stuff has of it. A node gives no more
///   than it has, so laws that move stuff shrink too, and something always moves. Before that, a law that only passes heat to or from a node
///   passes it for as much of the node as stays there (`for_what_stays`).
/// * **An event owes no heat.** The caller sees by the temperature whether too much heat went, and a node that holds nothing with a heat
///   capacity has none. So an event that takes heat out of a node and leaves less there than at 0 K is not done (`owing`).
/// * **Crumbs.** In a running row, if only takers are at a store and less than 1e-3 of its scale would be left, the row that takes gets it all, as
///   far as its other givers have enough. Not for energy.
/// * **Grains.** A pair: one rounded number, minus and plus; if it takes all there is, then to the last grain. A turn whose numbers are all whole: one rounded turnover times each number. Any other
///   turn: each kind rounded, and the mass that is over or lacking (in grains of 2^-100 kg) goes to the largest part counted in kg. So the kg
///   of all kinds never change by a grain. A turn without a part counted in kg has nowhere to put such a rest: its numbers are made whole by a
///   factor, and if its masses do not balance even so, it is refused.
/// * **The last heat.** If the last stuff that holds heat leaves a node, the heat that is still over or lacking goes the same way
///   (`last_heat`), so that something empty owes nothing.
/// * Fixed stores take and give without end; their value stays. Whether the ledger can hold what is booked on them is found only when the
///   step is taken: other islands book on the same accounts, so the length of a step must not depend on it.
/// * A state changes by its amount and keeps within its limits. An event changes it by the whole amount, also if its stuff was cut by the
///   rounding of f64.
pub fn post(
    ctx: &Ctx<'_>,
    island: usize,
    acting: &[usize],
    amounts: &[Vec<f64>],
    start: &[f64],
    manner: Manner,
) -> Result<Posted> {
    let instant = manner == Manner::Event;
    let binding = ctx.binding;
    let isl = binding.islands.get(island);
    let isl = isl.ok_or_else(|| LawsError::why(format!("no island number {island}")))?;
    let mut deeds = Vec::with_capacity(acting.len());
    for (l, amounts) in acting.iter().zip(amounts) {
        let law = binding.laws.get(*l);
        let law = law.ok_or_else(|| LawsError::why(format!("no law number {l}")))?;
        deeds.push(Deed {
            law,
            amounts,
            pulls: match manner {
                Manner::Rough => rough_pulls(ctx, isl, law, amounts),
                Manner::Event | Manner::Running { .. } => pulls(ctx, isl, law, amounts),
            },
            share: 1.0,
        });
    }

    let watch_heat = match manner {
        Manner::Event | Manner::Rough => true,
        Manner::Running { length_s } => length_s <= SHORTEST_S,
    };
    if manner == Manner::Rough {
        for_what_stays(ctx, isl, start, &mut deeds);
    }
    let mut short = BTreeSet::new();
    let shrunk = shrink(ctx, isl, start, &mut deeds, watch_heat, &mut short);
    if let (Some(need), false) = (&shrunk.settled, instant) {
        crumbs(ctx, start, need, &mut deeds);
    }
    let mut moved = trimmed(ctx, &mut deeds, &mut short)?;

    let mut short: Vec<SlotId> = short.into_iter().collect();
    short.sort_by_key(|s| ctx.stores.row(*s).map(|r| r.name.as_str()));
    if instant && !short.is_empty() {
        return Ok(Posted {
            values: start.to_vec(),
            moved: Vec::new(),
            short,
            ran_dry: shrunk.early,
            gaps: Vec::new(),
        });
    }

    let mut values = after(ctx, island, start, &moved)?;
    // The taker of the heat may run empty in the same step, so once for each node at most.
    for _ in &isl.warmth {
        if !last_heat(ctx, isl, start, &values, &deeds, &mut moved)? {
            break;
        }
        values = after(ctx, island, start, &moved)?;
    }
    if instant {
        let short = owing(ctx, isl, start, &values, &moved);
        if !short.is_empty() {
            return Ok(Posted {
                values: start.to_vec(),
                moved: Vec::new(),
                short,
                ran_dry: shrunk.early,
                gaps: Vec::new(),
            });
        }
    }
    let mut touched = BTreeSet::new();
    for d in &deeds {
        for (f, a) in d.law.flows.iter().zip(d.amounts) {
            if let What::State { slot, .. } = f.what {
                // An event that comes here is done wholly.
                let by = if instant { *a } else { a * d.share };
                *place(ctx, island, &mut values, slot)? += by;
                touched.insert(slot);
            }
        }
    }
    for s in touched {
        let row = row(ctx, s)?;
        let x = place(ctx, island, &mut values, s)?;
        let mut within = *x;
        if let Some(lo) = row.lo {
            within = within.max(lo);
        }
        if let Some(hi) = row.hi {
            within = within.min(hi);
        }
        if !within.is_finite() {
            return Err(LawsError::Ledger {
                store: row.name.clone(),
                amount: within,
                most: f64::MAX,
            });
        }
        *x = within;
    }
    Ok(Posted {
        values,
        moved: moved.into_iter().collect(),
        short,
        ran_dry: shrunk.early,
        gaps: Vec::new(),
    })
}

/// The values of the island when the grains have moved; states are as at the start. What is booked on fixed stores is not looked at:
/// it changes with the steps of other islands.
fn after(
    ctx: &Ctx<'_>,
    island: usize,
    start: &[f64],
    moved: &BTreeMap<SlotId, Grains>,
) -> Result<Vec<f64>> {
    let mut values = start.to_vec();
    for (s, x) in moved {
        let row = row(ctx, *s)?;
        if row.fixed {
            continue;
        }
        let grain = grain(row)?;
        let after = held(ctx, *s).add_to(&row.name, *x, grain)?;
        *place(ctx, island, &mut values, *s)? = after.amount(grain);
    }
    Ok(values)
}

fn row<'a>(ctx: &Ctx<'a>, s: SlotId) -> Result<&'a StoreRow> {
    let row = ctx.stores.row(s);
    row.ok_or_else(|| LawsError::why(format!("no store number {}", s.0)))
}

fn grain(row: &StoreRow) -> Result<Grain> {
    let grain = row.sort.grain();
    grain.ok_or_else(|| LawsError::why("is a state and has no grains").at(&row.name))
}

/// The grains in a store that is not fixed.
fn held(ctx: &Ctx<'_>, s: SlotId) -> Grains {
    let place = usize::try_from(s.0).ok();
    let grains = place.and_then(|i| ctx.stores.levels.grains.get(i).copied());
    grains.unwrap_or_default()
}

/// The value of a store of this island.
fn place<'a>(
    ctx: &Ctx<'_>,
    island: usize,
    values: &'a mut [f64],
    s: SlotId,
) -> Result<&'a mut f64> {
    let seat = seat(ctx, s).filter(|seat| seat.island == island);
    // No seat: a place that is not there.
    match values.get_mut(seat.map_or(usize::MAX, |seat| seat.place)) {
        Some(x) => Ok(x),
        None => Err(LawsError::why("is changed by a law of another place").at(&row(ctx, s)?.name)),
    }
}

fn warmth(isl: &Island, s: SlotId) -> Option<&Warmth> {
    isl.warmth.iter().find(|w| w.heat == s)
}

/// What a law asks of stores with a limit and of heat. Heat that it sends away is left out: a turn of the same row may set it free, and
/// that is not seen here. The caller refuses a step after which something is not above 0 K.
fn pulls(ctx: &Ctx<'_>, isl: &Island, law: &Bound, amounts: &[f64]) -> Vec<(SlotId, f64)> {
    let mut out = Vec::new();
    for (i, (f, a)) in law.flows.iter().zip(amounts).enumerate() {
        let passes_heat = law.heat.iter().any(|h: &HeatPass| h.flow == i && !h.sent);
        reach(&f.what, |s, n| {
            let x = n * a;
            let Some(row) = ctx.stores.row(s).filter(|r| !r.fixed) else {
                return;
            };
            let limited = row.lo.is_some() || row.hi.is_some();
            if x != 0.0 && (limited || (passes_heat && warmth(isl, s).is_some())) {
                out.push((s, x));
            }
        });
    }
    out
}

/// What a law asks in a rough step: of stores with a limit as in [`pulls`], and of each node all that it takes or brings, counted from 0 K:
/// the heat less the heat of formation of the stuff, plus T0 for each J/K of it. This is linear in the share of the law.
fn rough_pulls(ctx: &Ctx<'_>, isl: &Island, law: &Bound, amounts: &[f64]) -> Vec<(SlotId, f64)> {
    let mut out = pulls(ctx, isl, law, amounts);
    out.retain(|(s, _)| warmth(isl, *s).is_none());
    for w in &isl.warmth {
        let mut sum = 0.0;
        for (f, a) in law.flows.iter().zip(amounts) {
            reach(&f.what, |s, n| {
                if s == w.heat {
                    sum += n * a;
                } else if let Some((_, h, c)) = w.kinds.iter().find(|(of, _, _)| *of == s) {
                    sum += n * a * (c * T0 - h);
                }
            });
        }
        if sum != 0.0 {
            out.push((w.heat, sum));
        }
    }
    out
}

/// The amounts of heat were worked out for all that a node held at the start. If most of its stuff goes in the step, the rest would get
/// or lose too much. So a law that passes heat there and moves no stuff there does only the share of the heat capacity that stays.
fn for_what_stays(ctx: &Ctx<'_>, isl: &Island, start: &[f64], deeds: &mut [Deed<'_>]) {
    for w in &isl.warmth {
        let before = capacity(ctx, start, w);
        if !(before > 0.0) {
            continue;
        }
        let after = w.kinds.iter().fold(0.0, |sum, (kind, _, c)| {
            let mut x = level(ctx, start, *kind);
            for d in deeds.iter() {
                for (f, a) in d.law.flows.iter().zip(d.amounts) {
                    reach(&f.what, |s, n| x += if s == *kind { n * a } else { 0.0 });
                }
            }
            sum + x.max(0.0) * c
        });
        let stays = (after / before).min(1.0);
        for d in deeds.iter_mut() {
            let slots = |i: usize| d.law.flows.get(i).map(|f| f.what.slots());
            let mut passes = d.law.heat.iter().filter_map(|h| slots(h.flow));
            let moves = |f: &Flow| {
                f.what
                    .slots()
                    .iter()
                    .any(|s| w.kinds.iter().any(|k| k.0 == *s))
            };
            if passes.any(|s| s.contains(&w.heat)) && !d.law.flows.iter().any(moves) {
                d.share = d.share.min(stays);
            }
        }
    }
}

/// What [`shrink`] found.
struct Shrunk {
    /// A store of which much was there ran dry.
    early: bool,
    /// The needs that fit; None if they do not fit after all rounds.
    settled: Option<BTreeMap<SlotId, Need>>,
}

/// How much a store has to give: down to its lower limit, or down to 0 K (a hair above it). None: no end.
fn hold(ctx: &Ctx<'_>, isl: &Island, start: &[f64], s: SlotId) -> Option<f64> {
    if let Some(w) = warmth(isl, s) {
        let t = temperature(ctx, start, w).unwrap_or(0.0);
        return Some((t * capacity(ctx, start, w)).max(0.0) * WHOLE);
    }
    let lo = ctx.stores.row(s)?.lo?;
    Some(level(ctx, start, s) - lo)
}

/// Shrinks each law that takes too much from somebody, or brings too much.
fn shrink(
    ctx: &Ctx<'_>,
    isl: &Island,
    start: &[f64],
    deeds: &mut [Deed<'_>],
    watch_heat: bool,
    short: &mut BTreeSet<SlotId>,
) -> Shrunk {
    let mut early = false;
    for _ in 0..ROUNDS {
        let mut need: BTreeMap<SlotId, Need> = BTreeMap::new();
        for d in deeds.iter() {
            for (s, x) in &d.pulls {
                let n = need.entry(*s).or_default();
                if *x < 0.0 {
                    n.out += x * d.share;
                } else {
                    n.into += x * d.share;
                }
            }
        }
        // By store, and whether it is too full.
        let mut cuts: BTreeMap<(SlotId, bool), f64> = BTreeMap::new();
        for (s, n) in &need {
            let is_heat = warmth(isl, *s).is_some();
            if is_heat && !watch_heat {
                continue;
            }
            // What lies within the rounding is left to the grains.
            let slack = 1e-12 * (n.into - n.out);
            if let Some(hold) = hold(ctx, isl, start, *s) {
                if n.out < 0.0 && hold + n.out + n.into < -slack {
                    let share = ((hold + n.into) / -n.out).max(0.0);
                    cuts.insert((*s, false), share);
                    let scale = ctx.stores.row(*s).map_or(0.0, |r| r.scale);
                    early |= !is_heat && share < 0.95 && hold > 0.02 * scale;
                }
            }
            if let Some(hi) = ctx.stores.row(*s).and_then(|r| r.hi) {
                let free = hi - level(ctx, start, *s);
                if n.into > 0.0 && n.out + n.into > free + slack {
                    let share = ((free - n.out) / n.into).max(0.0);
                    cuts.insert((*s, true), share);
                }
            }
        }
        if cuts.is_empty() {
            return Shrunk {
                early,
                settled: Some(need),
            };
        }
        short.extend(cuts.iter().filter(|(_, q)| **q < WHOLE).map(|(k, _)| k.0));
        for d in deeds.iter_mut() {
            let own = d
                .pulls
                .iter()
                .filter_map(|(s, x)| cuts.get(&(*s, *x > 0.0)));
            d.share *= own.fold(1.0, |least: f64, q| least.min(*q));
        }
    }
    Shrunk {
        early,
        settled: None,
    }
}

/// Crumbs go with the last gulp.
fn crumbs(ctx: &Ctx<'_>, start: &[f64], need: &BTreeMap<SlotId, Need>, deeds: &mut [Deed<'_>]) {
    // What is there, as a multiple of what is taken.
    let times = |s: SlotId| {
        let (row, n) = (ctx.stores.row(s)?, need.get(&s)?);
        let hold = level(ctx, start, s) - row.lo?;
        (n.out < 0.0).then_some((hold, hold / -n.out, row.scale, n))
    };
    for d in deeds {
        let mut last_gulp = false;
        for (f, a) in d.law.flows.iter().zip(d.amounts) {
            if !f.fade || is_energy(ctx, &f.what) {
                continue;
            }
            reach(&f.what, |s, n| {
                if n * a < 0.0 {
                    if let Some((hold, _, scale, n)) = times(s) {
                        let left = hold + n.out;
                        last_gulp |= n.into == 0.0 && left > 0.0 && left < CRUMBS * scale;
                    }
                }
            });
        }
        if last_gulp {
            let givers = d.pulls.iter().filter(|(_, x)| *x < 0.0);
            let most = givers
                .filter_map(|(s, _)| times(*s))
                .fold(f64::INFINITY, |least, (_, q, _, _)| least.min(q));
            if most.is_finite() {
                d.share *= most.max(1.0);
            }
        }
    }
}

/// All grains that move, by store and without zeros; no store with a lower limit goes below it.
fn trimmed(
    ctx: &Ctx<'_>,
    deeds: &mut [Deed<'_>],
    short: &mut BTreeSet<SlotId>,
) -> Result<BTreeMap<SlotId, Grains>> {
    let mut lists = Vec::with_capacity(deeds.len());
    for d in deeds.iter() {
        lists.push(grains(ctx, d)?);
    }
    let mut left = vec![1.0_f64; deeds.len()];
    let mut round = 0;
    loop {
        let mut sum: BTreeMap<SlotId, Grains> = BTreeMap::new();
        for (s, x) in lists.iter().flatten() {
            let row = row(ctx, *s)?;
            let all = sum.entry(*s).or_default();
            *all = all.add_to(&row.name, *x, grain(row)?)?;
        }
        sum.retain(|_, x| !x.is_zero());

        // The first store by name that would hold too little, and by how much.
        let mut lack: Option<(&str, SlotId, Grains, Grain)> = None;
        for (s, x) in &sum {
            let row = row(ctx, *s)?;
            let Some(lo) = row.lo.filter(|_| !row.fixed) else {
                continue;
            };
            let grain = grain(row)?;
            let after = held(ctx, *s).add_to(&row.name, *x, grain)?;
            let under =
                Grains::of(&row.name, lo, grain)?.add_to(&row.name, after.negated(), grain)?;
            let too_little = !under.is_negative() && !under.is_zero();
            if too_little && lack.is_none_or(|(name, ..)| row.name.as_str() < name) {
                lack = Some((row.name.as_str(), *s, under, grain));
            }
        }
        let Some((name, s, under, grain)) = lack else {
            sweep(ctx, deeds, &mut sum)?;
            return Ok(sum);
        };
        let mut taker: Option<(usize, Grains)> = None;
        for (k, list) in lists.iter().enumerate() {
            let mut net = Grains::ZERO;
            for (_, x) in list.iter().filter(|(of, _)| *of == s) {
                net = net.add_to(name, *x, grain)?;
            }
            if net < taker.map_or(Grains::ZERO, |(_, most)| most) {
                taker = Some((k, net));
            }
        }
        // Without a taker it held too little before.
        let Some((k, net)) = taker else {
            return Ok(sum);
        };
        let q = if round < TRIMS {
            let q = 1.0 - under.amount(grain) / -net.amount(grain);
            q.clamp(0.0, 1.0 - f64::EPSILON)
        } else {
            0.0
        };
        round += 1;
        left[k] *= q;
        if left[k] < WHOLE {
            short.insert(s);
        }
        deeds[k].share *= q;
        lists[k] = grains(ctx, &deeds[k])?;
    }
}

/// Who takes all, takes the last grain too: an amount in f64 cannot name every grain. What is left goes the way of the largest pair
/// that takes there. (A reaction cannot take a few grains of one kind alone; the next steps bring it to the end.)
fn sweep(ctx: &Ctx<'_>, deeds: &[Deed<'_>], sum: &mut BTreeMap<SlotId, Grains>) -> Result<()> {
    let mut emptied = Vec::new();
    for s in sum.keys() {
        let row = row(ctx, *s)?;
        if let Some(lo) = row.lo.filter(|_| !row.fixed) {
            emptied.push((row.name.as_str(), *s, lo));
        }
    }
    emptied.sort_by_key(|(name, _, _)| *name);
    for (name, s, lo) in emptied {
        let row = row(ctx, s)?;
        let grain = grain(row)?;
        let gone = sum.get(&s).copied().unwrap_or_default();
        let left = held(ctx, s).add_to(name, gone, grain)?.add_to(
            name,
            Grains::of(name, lo, grain)?.negated(),
            grain,
        )?;
        let rounding = left.amount(grain) <= -gone.amount(grain) * ROUNDING;
        if left.is_zero() || left.is_negative() || !rounding {
            continue;
        }
        let mut most = 0.0;
        let mut taker = None;
        for d in deeds {
            for (f, a) in d.law.flows.iter().zip(d.amounts) {
                let What::Pair { from, to, .. } = f.what else {
                    continue;
                };
                let (giver, other) = if *a > 0.0 { (from, to) } else { (to, from) };
                let size = (a * d.share).abs();
                if giver == s && size > most {
                    (most, taker) = (size, Some(other));
                }
            }
        }
        if let Some(taker) = taker {
            let name = &self::row(ctx, taker)?.name;
            let all = sum.entry(taker).or_default();
            *all = all.add_to(name, left, grain)?;
            sum.insert(s, gone.add_to(name, left.negated(), grain)?);
        }
    }
    sum.retain(|_, x| !x.is_zero());
    Ok(())
}

/// The amounts of heat and of stuff are worked out apart, so a node that gives away the last of its stuff may keep a little heat or
/// owe some; what comes into it later would then have a wrong temperature. This rest goes along with the stuff: to where the law
/// that took the most of it brings the heat of what it moves. Only a node whose stuff turned into something that holds no heat has no
/// such law; it keeps its heat. `values` is what `moved` leaves. Tells whether anything went.
fn last_heat(
    ctx: &Ctx<'_>,
    isl: &Island,
    start: &[f64],
    values: &[f64],
    deeds: &[Deed<'_>],
    moved: &mut BTreeMap<SlotId, Grains>,
) -> Result<bool> {
    let mut went = false;
    for w in &isl.warmth {
        let runs_empty =
            temperature(ctx, values, w).is_none() && temperature(ctx, start, w).is_some();
        if !runs_empty {
            continue;
        }
        let formed = w.kinds.iter();
        let formed = formed.fold(0.0, |sum, (s, h, _)| sum + level(ctx, values, *s) * h);
        let giver = row(ctx, w.heat)?;
        let gone = moved.get(&w.heat).copied().unwrap_or_default();
        let rest = held(ctx, w.heat)
            .add_to(&giver.name, gone, Grain::Fine)?
            .add_to(
                &giver.name,
                Grains::of(&giver.name, formed, Grain::Fine)?.negated(),
                Grain::Fine,
            )?;
        if rest.is_zero() {
            continue;
        }
        let mut most = 0.0;
        let mut taker = None;
        for d in deeds {
            let size = takes(d, w);
            if size > most {
                if let Some(other) = along(d.law, w.heat) {
                    (most, taker) = (size, Some(other));
                }
            }
        }
        let Some(taker) = taker else {
            continue;
        };
        let name = &row(ctx, taker)?.name;
        let all = moved.entry(taker).or_default();
        *all = all.add_to(name, rest, Grain::Fine)?;
        let left = gone.add_to(&giver.name, rest.negated(), Grain::Fine)?;
        moved.insert(w.heat, left);
        went = true;
    }
    moved.retain(|_, x| !x.is_zero());
    Ok(went)
}

/// The heat of the nodes out of which heat went, though not so much was there, by name. `values` is what `moved` leaves.
///
/// What is there is counted from 0 K: H minus the sum of x h, plus T0 for each J/K. So it can be told of a node without a temperature too.
fn owing(
    ctx: &Ctx<'_>,
    isl: &Island,
    start: &[f64],
    values: &[f64],
    moved: &BTreeMap<SlotId, Grains>,
) -> Vec<SlotId> {
    let mut out = Vec::new();
    // The stores of an island stand in the order of their names.
    for heat in &isl.slots {
        if !moved.get(heat).is_some_and(|x| x.is_negative()) {
            continue;
        }
        let Some(row) = ctx.stores.row(*heat) else {
            continue;
        };
        let Owner::Node(node) = &row.owner else {
            continue;
        };
        let word = |of: &StoreRow| -> Option<String> {
            let word = of.name.strip_prefix(node.as_str())?.strip_prefix('.')?;
            Some(word.to_string())
        };
        if row.sort != Sort::Energy || word(row).as_deref() != Some(HEAT) {
            continue;
        }
        let kind = |s: &SlotId| -> Option<(SlotId, &Kind)> {
            let id = word(ctx.stores.row(*s)?)?;
            Some((*s, ctx.book.kinds.get(id.strip_prefix("kg.")?)?))
        };
        let kinds: Vec<(SlotId, &Kind)> = isl.slots.iter().filter_map(kind).collect();
        // What is there, and the size of the numbers it comes from.
        let above_zero = |values: &[f64]| {
            let all = level(ctx, values, *heat);
            let (mut sum, mut size) = (all, all.abs());
            for (s, k) in &kinds {
                let x = level(ctx, values, *s);
                let (formed, warm) = (x * k.h, x.max(0.0) * k.c_p * T0);
                sum += warm - formed;
                size += warm + formed.abs();
            }
            (sum, size)
        };
        let ((before, much), (after, left)) = (above_zero(start), above_zero(values));
        let hair = HAIR * much.max(left).max(1.0);
        // A node that owed heat before may still pass stuff on with the heat that belongs to it.
        if after < -hair && after < before - hair {
            out.push(*heat);
        }
    }
    out
}

/// How much of what holds heat in a node a law takes away, J/K.
fn takes(d: &Deed<'_>, w: &Warmth) -> f64 {
    let mut sum = 0.0;
    for (f, a) in d.law.flows.iter().zip(d.amounts) {
        reach(&f.what, |s, n| {
            let kind = w.kinds.iter().find(|(of, _, _)| *of == s);
            sum -= kind.map_or(0.0, |(_, _, c)| n * a * d.share * c);
        });
    }
    sum
}

/// The store to which a law brings the heat of the stuff that it takes from the node with this heat. Heat that passes by itself is
/// noted in [`Bound::heat`]; what goes with stuff is not.
fn along(law: &Bound, heat: SlotId) -> Option<SlotId> {
    let flows = law.flows.iter().enumerate();
    let mut with_stuff = flows.filter(|(i, _)| law.heat.iter().all(|h| h.flow != *i));
    with_stuff.find_map(|(_, f)| match f.what {
        What::Pair { from, to, .. } if from == heat && to != heat => Some(to),
        What::Pair { from, to, .. } if to == heat && from != heat => Some(from),
        _ => None,
    })
}

/// What one law moves, in grains.
fn grains(ctx: &Ctx<'_>, d: &Deed<'_>) -> Result<Vec<(SlotId, Grains)>> {
    let mut out = Vec::new();
    for (f, a) in d.law.flows.iter().zip(d.amounts) {
        let a = a * d.share;
        match &f.what {
            What::Pair { from, to, grain } => {
                let x = Grains::of(&row(ctx, *from)?.name, a, *grain)?;
                out.push((*from, x.negated()));
                out.push((*to, x));
            }
            What::Turn { parts, .. } => turn(ctx, &d.law.key, parts, a, &mut out)?,
            What::State { .. }
            | What::Push { .. }
            | What::Follow { .. }
            | What::Work { .. }
            | What::Way { .. } => {}
        }
    }
    Ok(out)
}

/// `n` times `factor` as a whole number that an i64 holds. With the factor 1 it must be whole as it stands; else it may be off by
/// the rounding of a decimal number and of the product. That is a share of the number itself, so a small one never becomes 0.
fn whole(n: f64, factor: f64) -> Option<i64> {
    let x = n * factor;
    let near = math::round_half_even(x);
    let slack = if factor == 1.0 {
        0.0
    } else {
        4.0 * f64::EPSILON * x.abs()
    };
    ((x - near).abs() <= slack && near.abs() < 1e15).then_some(near as i64)
}

/// The numbers of a turn times `factor`, if they are all whole then.
fn all_whole(parts: &[Part], factor: f64) -> Option<Vec<i64>> {
    parts.iter().map(|p| whole(p.n, factor)).collect()
}

fn turn(
    ctx: &Ctx<'_>,
    key: &str,
    parts: &[Part],
    a: f64,
    out: &mut Vec<(SlotId, Grains)>,
) -> Result<()> {
    let in_kg = |p: &Part| p.grain == Grain::Mass;
    // A rest of mass can go to a kind counted in kg; without one the numbers must fit as they are.
    let tries = if parts.iter().any(in_kg) {
        &FACTORS[..1]
    } else {
        &FACTORS[..]
    };
    let numbers = tries.iter().find_map(|f| Some((*f, all_whole(parts, *f)?)));
    let mut moved = Vec::with_capacity(parts.len());
    if let Some((factor, numbers)) = numbers {
        let grain = match parts.iter().all(in_kg) {
            true => Grain::Mass,
            false => Grain::Fine,
        };
        let once = Grains::of(key, a / factor, grain)?;
        for (p, n) in parts.iter().zip(numbers) {
            let finer = if p.grain == grain { 1 } else { MASS_IN_FINE };
            let x = once.times(n).and_then(|x| x.times(finer));
            moved.push(x.ok_or_else(|| LawsError::Ledger {
                store: key.to_string(),
                amount: a * p.n,
                most: p.grain.most(),
            })?);
        }
    } else {
        for p in parts {
            moved.push(Grains::of(&row(ctx, p.slot)?.name, a * p.n, p.grain)?);
        }
    }

    let mut rest = Grains::ZERO;
    for (p, x) in parts.iter().zip(&moved) {
        let kg = if in_kg(p) { Some(*x) } else { weight(p, *x) };
        rest = kg
            .and_then(|kg| rest.plus(kg))
            .ok_or_else(|| LawsError::Ledger {
                store: format!("the mass that {key} moves"),
                amount: a * p.n * p.kg,
                most: Grain::Mass.most(),
            })?;
    }
    if !rest.is_zero() {
        let size = |x: Grains| if x.is_negative() { x.negated() } else { x };
        let mut largest: Option<&mut Grains> = None;
        for (p, x) in parts.iter().zip(moved.iter_mut()) {
            if in_kg(p) && largest.as_ref().is_none_or(|l| size(*x) > size(**l)) {
                largest = Some(x);
            }
        }
        let Some(x) = largest else {
            let why = "its masses do not balance to the grain, and none of its kinds is counted in kg to take the rest";
            return Err(LawsError::why(why).at(key));
        };
        *x = x.add_to(key, rest.negated(), Grain::Mass)?;
    }
    out.extend(parts.iter().map(|p| p.slot).zip(moved));
    Ok(())
}

/// The mass of grains of a kind that is not counted in kg, in grains of 2^-100 kg: one of them weighs a whole number of
/// these, as in [`super::super::books::Totals`].
fn weight(p: &Part, x: Grains) -> Option<Grains> {
    let each = math::round_half_even(p.kg * MASS_IN_FINE as f64);
    // Below 2^63 the conversion is exact.
    let each = (each.abs() < 9e18).then_some(each as i64)?;
    x.times(each)
}

#[cfg(test)]
mod tests {
    use super::super::super::place::Pace;
    use super::super::advance;
    use super::*;
    use crate::{check, Quantity, Sources, World};
    use serde_json::{json, Value};
    use std::sync::Arc;

    /// A world with these things, under their own names.
    fn world(laws: Value, things: &Value) -> World {
        reacting(laws, json!([]), things)
    }

    fn reacting(laws: Value, reactions: Value, things: &Value) -> World {
        let book = json!({
            "world": {"T_air": "300 K", "c": "299792458 m s^-1"},
            "cycles": {"round": "40 s"},
            "words": {
                "held": ["J", "what is stored"],
                "drain": ["W", "what is drawn in"],
                "pump": ["kg s^-1", "what is pumped"],
                "lead": ["W K^-1", "heat that passes for each degree"],
                "mark": ["1", "for the tests"],
                "x": ["1", "a number"]
            },
            // Only the first one can have a temperature.
            "kinds": {
                "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
                "k2": {"of": {"e": 1}, "h": "1e4 J kg^-1"},
                "k3": {"of": {"e": 1}},
                "k4": {"of": {"e": 1}}
            },
            "carriers": {"rays": {"sends": {"P": "W"}, "speed": "w.c", "carries": "energy"}},
            "reactions": reactions,
            "laws": laws
        });
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        for (id, thing) in &c.things {
            w.place(id, thing).unwrap();
        }
        w
    }

    fn get(w: &World, node: &str, word: &str) -> f64 {
        w.get(node, word).unwrap().unwrap().value
    }

    fn gaps(w: &World) -> Vec<&str> {
        w.gaps().map(|g| g.note.text.as_str()).collect()
    }

    /// 301 J leave the heat of `a` at once, after `given` was added to it.
    fn grabbed(to: &str, stuff: Value, given: Option<&str>) -> World {
        let laws = json!([{
            "id": "grabs", "on": ["a"], "event": true, "makes_work": "for the test", "num": {"lot": "301 J"},
            "do": [{"energy": "lot", "from": "a", "to": to}]
        }]);
        let node = json!({"stuff": stuff, "energy": {"held": "0 J"}});
        let mut w = world(laws, &json!({"t": {"nodes": {"a": node}}}));
        if let Some(given) = given {
            let given = Quantity::parse(&w.book().units, given).unwrap();
            w.give("t.a", "H", &given).unwrap();
        }
        w.run_to(10_000).unwrap();
        assert!(w.books().unwrap().is_zero());
        assert_eq!(w.events().len(), 1);
        w
    }

    #[test]
    fn an_event_takes_no_heat_that_a_node_without_a_temperature_does_not_have() {
        // Nothing at all, stuff whose H is all its own energy content, and stuff that could hold heat but has run out.
        for stuff in [json!({}), json!({"k2": "1 kg"}), json!({"k1": "0 kg"})] {
            for to in ["a.held", "rays"] {
                let w = grabbed(to, stuff.clone(), None);
                assert!(!w.events()[0].done, "{stuff} {to}");
                assert_eq!(gaps(&w), ["not done: too little of t.a.H"]);
                assert_eq!(get(&w, "t.a", "heat"), 0.0);
                assert_eq!(get(&w, "t.a", "held"), 0.0);
            }
        }
    }

    #[test]
    fn an_event_may_take_the_heat_that_was_left_in_such_a_node() {
        for to in ["a.held", "rays"] {
            for (given, left) in [("301 J", 0.0), ("500 J", 199.0)] {
                let w = grabbed(to, json!({"k2": "1 kg"}), Some(given));
                assert!(w.events()[0].done, "{given} {to}");
                assert!(gaps(&w).is_empty());
                assert!((get(&w, "t.a", "heat") - left).abs() < 1e-9);
            }
        }
        assert!(!grabbed("rays", json!({"k2": "1 kg"}), Some("300 J")).events()[0].done);
    }

    #[test]
    fn an_event_may_move_stuff_without_a_temperature() {
        let laws = json!([{
            "id": "tips", "on": ["a", "b"], "event": true, "when": "l.x>0.5", "num": {"lot": "1 kg"},
            "do": [{"move": "lot", "of": "k2", "from": "a", "to": "b"}]
        }]);
        let link = json!({"a": "a", "b": "b", "par": {"x": "1"}});
        let thing = json!({"nodes": {"a": {"stuff": {"k2": "1 kg"}}, "b": {}}, "links": [link]});
        let mut w = world(laws, &json!({ "t": thing }));
        w.run_to(1000).unwrap();
        assert!(w.events()[0].done, "{:?}", gaps(&w));
        assert_eq!(get(&w, "t.b", "kg.k2"), 1.0);
        assert_eq!(get(&w, "t.a", "heat"), 0.0);
        assert_eq!(get(&w, "t.b", "heat"), 0.0);
    }

    #[test]
    fn an_event_changes_a_state_by_the_whole_amount() {
        let laws = json!([{
            "id": "tips", "on": ["a", "b"], "event": true, "when": "l.x>0.5 and a.age>1 s",
            "do": [{"move": "a.kg.k3", "of": "k3", "from": "a", "to": "b"}, {"state": "a.mark", "by": "1"}]
        }]);
        let link = json!({"a": "a", "b": "b", "par": {"x": "1"}});
        let a = json!({"stuff": {"k3": "1 kg"}, "state": {"mark": "0"}});
        let mut w = world(
            laws,
            &json!({"t": {"nodes": {"a": a, "b": {}}, "links": [link]}}),
        );
        // Now the nearest f64 is a few grains more than there is, and the move is cut by them.
        let more = Quantity::parse(&w.book().units, "1.665e-16 kg").unwrap();
        w.give("t.a", "k3", &more).unwrap();
        assert_eq!(get(&w, "t.a", "kg.k3"), 1.0 + f64::EPSILON);
        w.run_to(2000).unwrap();
        assert!(w.events()[0].done, "{:?}", gaps(&w));
        assert_eq!(get(&w, "t.a", "kg.k3"), 0.0);
        assert_eq!(get(&w, "t.a", "mark"), 1.0);
        assert!(w.books().unwrap().is_zero());
    }

    /// A tank `a` that is pumped into `b`, and heat passes between them.
    fn tank(a: Value, b: Value, lead: &str) -> World {
        let laws = json!([
            {"id": "leaks", "on": ["a", "b"], "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]},
            {"id": "pumps", "on": ["a", "b"], "do": [{"move": "l.pump", "of": "k1", "from": "a", "to": "b"}]}
        ]);
        let link = json!({"a": "a", "b": "b", "par": {"pump": "0.1 kg s^-1", "lead": lead}});
        world(
            laws,
            &json!({"t": {"nodes": {"a": a, "b": b}, "links": [link]}}),
        )
    }

    #[test]
    fn a_rough_step_leaves_no_node_at_0_k() {
        let full = |t: &str| json!({"stuff": {"k1": "1 kg"}, "T": t});
        let w = tank(full("400 K"), full("300 K"), "1 W K^-1");
        let ctx = w.ctx();
        let isl = &w.binding.islands[0];
        let start: Vec<f64> = isl.slots.iter().map(|s| w.stores.value(*s)).collect();
        let a = isl.warmth.iter().find(|n| n.node == "t.a").unwrap();
        // Half a kg goes with its heat, and so many J pass.
        let left = |joules: f64, manner: Manner| {
            let amounts = [vec![joules], vec![0.5, 500.0 * (400.0 - T0)]];
            let p = post(&ctx, 0, &isl.laws, &amounts, &start, manner).unwrap();
            let kg = level(&ctx, &p.values, a.kinds[0].0);
            (kg, temperature(&ctx, &p.values, a).unwrap())
        };
        // Only half of the heat passes, because half of the tank stays: 200 kJ less 5 kJ in 500 J/K.
        let (kg, t) = left(1e4, Manner::Rough);
        assert!(
            (kg - 0.5).abs() < 1e-12 && (t - 390.0).abs() < 1e-6,
            "{kg} {t}"
        );
        // 200 kJ go with the stuff and 500 kJ would pass, but 400 kJ are there: 4/7 of both.
        let (kg, t) = left(1e6, Manner::Rough);
        assert!((kg - (1.0 - 2.0 / 7.0)).abs() < 1e-6, "{kg}");
        assert!(t > 0.0 && t < 1e-3, "{t}");
        // The plain way sees only the heat that passes.
        assert!(left(1e6, Manner::Running { length_s: 0.001 }).1 < 0.0);
    }

    #[test]
    fn a_tank_that_empties_in_a_few_ms_does_not_get_stuck() {
        for b in ["100 K", "350 K", "900 K"] {
            for lead in ["1 W K^-1", "20 W K^-1", "300 W K^-1"] {
                let full = |kg: &str, t: &str| json!({"stuff": {"k1": kg}, "T": t});
                let mut w = tank(full("1 kg", "300 K"), full("5 kg", b), lead);
                let lots = ["1e-5 kg", "1e-4 kg", "3e-4 kg", "1e-3 kg", "2e-3 kg"];
                for (minutes, lot) in (1..).zip(lots) {
                    w.run_to(60_000 * minutes).unwrap();
                    let lot = Quantity::parse(&w.book().units, lot).unwrap();
                    w.give("t.a", "k1", &lot).unwrap();
                }
                w.run_to(400_000).unwrap();
                assert!(gaps(&w).is_empty(), "{b} {lead}: {:?}", gaps(&w));
                assert_eq!(get(&w, "t.a", "kg.k1"), 0.0, "{b} {lead}");
                assert_eq!(get(&w, "t.a", "heat"), 0.0, "{b} {lead}");
                assert!(w.books().unwrap().is_zero());
            }
        }
    }

    #[test]
    fn only_what_is_whole_counts_as_whole() {
        for x in [1e-10, -1e-10, 0.999_999_999_9, 1.0 + f64::EPSILON, 0.5] {
            assert_eq!(whole(x, 1.0), None, "{x}");
        }
        assert_eq!(whole(-3.0, 1.0), Some(-3));
        // 0.07*100 is 7.000000000000001 in f64.
        assert_eq!(whole(0.07, 100.0), Some(7));
        assert_eq!(whole(-0.29, 100.0), Some(-29));
        for x in [1e-10, 1e-16, 0.070_000_000_01] {
            for factor in FACTORS {
                assert_eq!(whole(x, factor), None, "{x} {factor}");
            }
        }
    }

    /// 1000 kg turn at once in a node with 2000 kg of k1 and 1 kg of k4.
    fn turned(turn: Value) -> World {
        let laws = json!([{
            "id": "turns", "on": ["a", "r"], "event": true, "num": {"lot": "1000 kg"}, "do": [{"turn": "lot"}]
        }]);
        let reactions = json!([{"id": "r1", "by": ["turns"], "turn": turn}]);
        let node = json!({"stuff": {"k1": "2000 kg", "k3": "0 kg", "k4": "1 kg"}});
        let mut w = reacting(laws, reactions, &json!({"t": {"nodes": {"a": node}}}));
        w.run_to(1000).unwrap();
        assert!(w.events()[0].done, "{:?}", gaps(&w));
        assert!(w.books().unwrap().is_zero());
        // The rest of the mass may have gone here.
        assert!((get(&w, "t.a", "kg.k1") - 1000.0).abs() < 1e-11);
        w
    }

    #[test]
    fn a_trace_in_a_reaction_is_made_and_used_up() {
        for (turn, k3, k4) in [
            (
                json!({"k1": -1, "k3": 0.999_999_999_9, "k4": 1e-10}),
                999.999_999_9,
                1e-7,
            ),
            (
                json!({"k1": -1, "k3": 1.000_000_000_1, "k4": -1e-10}),
                1_000.000_000_1,
                -1e-7,
            ),
        ] {
            let w = turned(turn);
            let (made, trace) = (get(&w, "t.a", "kg.k3"), get(&w, "t.a", "kg.k4") - 1.0);
            assert!((made - k3).abs() < 1e-11, "{made} not {k3}");
            assert!((trace - k4).abs() < 1e-14, "{trace} not {k4}");
        }
    }

    const ACCOUNT: &str = "~out.E.given/fills";

    /// Two things that nothing joins, filled with 2e35 W each from one account. The clock that `v` reads keeps its steps at 20 s or
    /// less; those of `u` grow.
    fn two_on_one_account() -> World {
        let laws = json!([
            {"id": "fills", "on": ["a"], "outside": "for the test", "do": [{"energy": "a.drain", "from": "w", "to": "a.held"}]},
            {"id": "never", "on": ["a"], "event": true, "when": "w.round>a.x", "do": [{"state": "a.x", "by": "1"}]}
        ]);
        let node = json!({"energy": {"held": "0 J"}, "par": {"drain": "2e35 W"}});
        let mut slow = node.clone();
        slow["state"] = json!({"x": "2"});
        world(
            laws,
            &json!({"u": {"nodes": {"a": node}}, "v": {"nodes": {"a": slow}}}),
        )
    }

    #[test]
    fn what_others_booked_does_not_change_a_step() {
        let mut w = two_on_one_account();
        let pace = Pace {
            step_ms: 100_000,
            ..w.pace(0).unwrap()
        };
        let step = |w: &World| advance(&w.ctx(), 0, pace, &w.memory, None).unwrap();
        let free = step(&w);
        assert_eq!(free.pace.at_ms, 100_000);
        // 2e37 J more do not fit.
        let account = w.stores.find(ACCOUNT).unwrap();
        let booked = Grains::from_amount(-1.7e38, Grain::Fine).unwrap();
        w.stores.levels.booked.insert(account, booked);
        assert_eq!(step(&w), free);
    }

    #[test]
    fn a_full_account_stops_a_reopened_world_at_the_same_step() {
        let end = |mut w: World| {
            let e = w.run_to(2_000_000).unwrap_err();
            assert!(
                matches!(&e, LawsError::Ledger { store, .. } if store == ACCOUNT),
                "{e}"
            );
            assert!(w.books().unwrap().is_zero());
            (e, w.now_ms(), w.save().unwrap())
        };
        let through = end(two_on_one_account());
        for at_ms in [100_000, 300_000, 400_000] {
            let mut w = two_on_one_account();
            w.run_to(at_ms).unwrap();
            let again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
            assert_eq!(end(again), through, "opened at {at_ms} ms");
            assert_eq!(end(w), through, "sliced at {at_ms} ms");
        }
    }
}
