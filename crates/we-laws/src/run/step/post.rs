//! Amounts become whole grains, with one number on both sides (`post` of kernel.py).
use super::super::bind::{Bound, Island, Part, What};
use super::super::gauge::Warmth;
use super::super::grains::Grains;
use super::super::store::{SlotId, StoreRow};
use super::super::world::GapNote;
use super::eval::{level, refused, seat, MOTION_OUT_OF_HEAT, NO_INERTIA};
use super::heat::{last_heat, owing};
use super::impulse::{settle, Cut, Paid, Settled};
use super::shares::{crumbs, for_what_stays, pulls, ran_dry, rough_pulls, shrink};
use super::Ctx;
use crate::book::Grain;
use crate::error::{LawsError, Result};
use std::collections::{BTreeMap, BTreeSet};
use we_core::math;

/// Rounds in which a law is cut by grains, and rounds in which one is cut because of motion; after them it does nothing in this step.
const TRIMS: usize = 64;
/// A share below this one is less than what was asked for, and not only its rounding.
pub(super) const WHOLE: f64 = 1.0 - 1e-9;
/// What is left of a store after so much of it went is only the rounding of f64, 2^-40.
const ROUNDING: f64 = 1.0 / 1_099_511_627_776.0;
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
    /// A store with something in it ran dry inside the step, or a law was cut because of motion: a shorter one must be tried.
    pub ran_dry: bool,
    /// Laws that were not done, though nothing was short: an inertia that would not stay above 0, and in an event a push that would make
    /// motion out of heat. For an event: then nothing of it is done.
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
    Rough { length_s: f64 },
}

/// One law with its amounts.
pub(super) struct Deed<'a> {
    pub(super) law: &'a Bound,
    pub(super) amounts: &'a [f64],
    /// What each flow takes from (negative) or brings to a store with a limit.
    pub(super) pulls: Vec<(SlotId, f64)>,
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
/// * **Braking and meeting only warm.** What the solver finds for their heat can be below 0 all the same; that asks nobody for heat (`only_warms`).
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
/// * **Motion** (`super::impulse`) is settled when stuff and states stand, because both may be the inertia of something. Its work and its heat
///   are booked with the rest, and only then is it known what a push costs. If the payer has not so much, all laws that draw from it are cut by one factor
///   and it is settled again: a payer that runs out stops the push. But a push that began by braking needs no payer until the two are at rest against
///   each other, so in a running row it always does as much as brings them there (`Settled::past_rest`), and from then on no more, also when
///   other laws are cut after it. Nor does it need one for rounding: the energies of motion are large numbers, and what they are off by may be more
///   than a slight braking gives. What its store has not of that comes out of the heat of the node that moves (`rounding_to_heat`), and
///   what rounding leaves over goes into that heat and never into a store. A push on a node that held no mass when a running step began is left out
///   of that step (`Settled::left_out`), and a shorter step is asked for.
///   A push out of heat that would drive, and a law after which an inertia
///   would not stay above 0, are cut too (`Cut`); `ran_dry` then asks for a shorter step, and the shortest one takes it as it is.
/// * **An event spends what its own motion brings.** So for an event motion is settled once before anything is judged (`brought`), as if all of it
///   were done, and what a store gains by that counts as coming in. What is booked is settled afterwards as always.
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
    let mut asked = Vec::with_capacity(acting.len());
    for (l, amounts) in acting.iter().zip(amounts) {
        let law = binding.law(*l);
        let law = law.ok_or_else(|| LawsError::why(format!("no law number {l}")))?;
        asked.push((law, only_warms(law, amounts)));
    }
    let mut deeds = Vec::with_capacity(asked.len());
    for (law, amounts) in &asked {
        deeds.push(Deed {
            law,
            amounts,
            pulls: match manner {
                Manner::Rough { .. } => rough_pulls(ctx, isl, law, amounts),
                Manner::Event | Manner::Running { .. } => pulls(ctx, isl, law, amounts, instant),
            },
            share: 1.0,
        });
    }

    let watch_heat = match manner {
        Manner::Event | Manner::Rough { .. } => true,
        Manner::Running { length_s } => length_s <= SHORTEST_S,
    };
    if matches!(manner, Manner::Rough { .. }) {
        for_what_stays(ctx, isl, start, &mut deeds);
    }
    let brought = match instant {
        true => match brought(ctx, island, isl, start, &deeds) {
            // So much cannot be booked. If the event does not lack something anyway, the loop below finds the same and says so.
            Err(LawsError::Ledger { .. }) => BTreeMap::new(),
            brought => brought?,
        },
        false => BTreeMap::new(),
    };
    for ((k, s), x) in &brought {
        if let Some(d) = deeds.get_mut(*k) {
            d.pulls.push((*s, x.amount(grain(row(ctx, *s)?)?)));
        }
    }
    let mut short = BTreeSet::new();
    let shrunk = shrink(ctx, isl, start, &mut deeds, watch_heat, &mut short);
    if let (Some(need), false) = (&shrunk.settled, instant) {
        crumbs(ctx, start, need, &mut deeds);
    }
    let mut early = shrunk.early;
    let mut gaps = Vec::new();
    let mut rounds = 0;
    // Deeds whose payer has too little for more than to bring something to rest.
    let mut to_rest: BTreeSet<usize> = BTreeSet::new();
    let (mut moved, settled) = loop {
        let plain = trimmed(ctx, &mut deeds, &brought, &mut short)?;
        if instant && !(short.is_empty() && gaps.is_empty()) {
            return Ok(undone(ctx, start, short, early, gaps));
        }
        let values = stand(ctx, island, start, &plain, &deeds, instant)?;
        let mut settled = match settle(ctx, isl, start, &values, &deeds, manner)? {
            Ok(settled) => settled,
            Err(cut) => {
                early = true;
                rounds += 1;
                gaps.extend(cut_down(&mut deeds, cut, instant, rounds > TRIMS));
                continue;
            }
        };
        // Another law was cut since, and now they do too much again.
        let past = settled.past_rest.iter();
        let past: Vec<_> = past.filter(|(k, _)| to_rest.contains(k)).collect();
        if rounds <= TRIMS && !past.is_empty() {
            rounds += 1;
            for (deed, share) in past {
                deeds[*deed].share *= share;
            }
            continue;
        }
        let mut all = plain;
        for paid in &settled.moved {
            add(ctx, &mut all, paid.store, paid.grains)?;
        }
        rounding_to_heat(ctx, &deeds, &mut all, &mut settled)?;
        all.retain(|_, x| !x.is_zero());
        let Some(unpaid) = unpaid(ctx, start, &deeds, &all, &settled, instant)? else {
            break (all, settled);
        };
        rounds += 1;
        early |= unpaid.ran_dry;
        let left = if rounds > TRIMS { 0.0 } else { unpaid.left };
        for deed in unpaid.takers {
            let past = settled.past_rest.iter().find(|(k, _)| *k == deed);
            let rest = past.map(|(_, share)| *share);
            let rest = rest.filter(|share| rounds <= TRIMS && *share > left);
            if rest.is_some() {
                to_rest.insert(deed);
            }
            deeds[deed].share *= rest.unwrap_or(left);
        }
        // What lies above is only the rounding of what the payer has.
        if left < WHOLE {
            short.insert(unpaid.store);
        }
    };
    // A push on a node that was empty at the start is left out; a shorter step loses less of it.
    early |= settled.left_out;

    let end = |moved: &BTreeMap<SlotId, Grains>| -> Result<Vec<f64>> {
        let mut values = stand(ctx, island, start, moved, &deeds, instant)?;
        for (s, x) in &settled.states {
            *place(ctx, island, &mut values, *s)? = *x;
        }
        Ok(values)
    };
    let mut values = end(&moved)?;
    // The taker of the heat may run empty in the same step, so once for each node at most.
    for _ in &isl.warmth {
        if !last_heat(ctx, isl, start, &values, &deeds, &mut moved)? {
            break;
        }
        values = end(&moved)?;
    }
    if instant {
        let owes = owing(ctx, isl, start, &values, &moved, settled.size);
        if !owes.is_empty() {
            return Ok(undone(ctx, start, owes.into_iter().collect(), early, gaps));
        }
    }
    Ok(Posted {
        values,
        moved: moved.into_iter().collect(),
        short: by_name(ctx, short),
        ran_dry: early,
        gaps,
    })
}

/// The same amounts, but none by which braking or meeting takes heat.
///
/// Both only ever warm: their rates are never below 0. But the solver goes on straight with a rate that is a square of a speed, and in a step in which
/// that speed changes much it can come out below 0. The node would then seem to owe heat, and one that begins empty has none, so nothing of the
/// law would be done: the mass that is to fill the node would never come. What this heat really is, the settling of motion finds.
fn only_warms(law: &Bound, amounts: &[f64]) -> Vec<f64> {
    let flows = law.flows.iter().zip(amounts);
    flows
        .map(|(f, a)| match f.what {
            What::Work { gives: false, .. } => a.max(0.0),
            _ => *a,
        })
        .collect()
}

/// What the motion of an event, done wholly, brings to stores that are not fixed: by deed and store, only what is above 0. A store that loses by it
/// is looked at when motion is settled for good (`unpaid`). Nothing if motion cannot be settled; then the event is not done, and the caller
/// finds out why.
fn brought(
    ctx: &Ctx<'_>,
    island: usize,
    isl: &Island,
    start: &[f64],
    deeds: &[Deed<'_>],
) -> Result<BTreeMap<(usize, SlotId), Grains>> {
    let mut out: BTreeMap<(usize, SlotId), Grains> = BTreeMap::new();
    if isl.movers.is_empty() {
        return Ok(out);
    }
    let mut plain = BTreeMap::new();
    for d in deeds {
        for (s, x) in grains(ctx, d)? {
            add(ctx, &mut plain, s, x)?;
        }
    }
    let mut values = stand(ctx, island, start, &plain, deeds, true)?;
    // Nobody has looked yet whether so much stuff is there, and no inertia may come from less than nothing.
    for (x, s) in values.iter_mut().zip(&isl.slots) {
        *x = within(row(ctx, *s)?, *x)?;
    }
    let Ok(settled) = settle(ctx, isl, start, &values, deeds, Manner::Event)? else {
        return Ok(out);
    };
    for paid in &settled.moved {
        let row = row(ctx, paid.store)?;
        if let (Some(deed), false) = (paid.deed, row.fixed) {
            let sum = out.entry((deed, paid.store)).or_default();
            *sum = sum.add_to(&row.name, paid.grains, grain(row)?)?;
        }
    }
    out.retain(|_, x| !x.is_zero() && !x.is_negative());
    Ok(out)
}

/// Adds grains to what moves at a store.
fn add(ctx: &Ctx<'_>, all: &mut BTreeMap<SlotId, Grains>, store: SlotId, x: Grains) -> Result<()> {
    let row = row(ctx, store)?;
    let sum = all.entry(store).or_default();
    *sum = sum.add_to(&row.name, x, grain(row)?)?;
    Ok(())
}

/// An event of which nothing is done.
fn undone(
    ctx: &Ctx<'_>,
    start: &[f64],
    short: BTreeSet<SlotId>,
    ran_dry: bool,
    gaps: Vec<GapNote>,
) -> Posted {
    Posted {
        values: start.to_vec(),
        moved: Vec::new(),
        short: by_name(ctx, short),
        ran_dry,
        gaps,
    }
}

fn by_name(ctx: &Ctx<'_>, stores: BTreeSet<SlotId>) -> Vec<SlotId> {
    let mut out: Vec<SlotId> = stores.into_iter().collect();
    out.sort_by_key(|s| ctx.stores.row(*s).map(|r| r.name.as_str()));
    out
}

/// Cuts the laws because of which motion cannot be settled, and gives the gaps to tell. `stop`: a cut law does nothing at all.
fn cut_down(deeds: &mut [Deed<'_>], cut: Cut, instant: bool, stop: bool) -> Vec<GapNote> {
    let mut gaps = Vec::new();
    match cut {
        Cut::Drives { deed, share } => {
            if let Some(d) = deeds.get_mut(deed) {
                d.share *= if stop { 0.0 } else { share };
                // In a running row the rest of the step goes on without it, and the next one begins with the rates of that instant.
                if instant {
                    gaps.push(refused(d.law, "motion", MOTION_OUT_OF_HEAT));
                }
            }
        }
        Cut::Inertia { deeds: those } => {
            for k in those {
                if let Some(d) = deeds.get_mut(k) {
                    d.share = 0.0;
                    gaps.push(refused(d.law, "inertia", NO_INERTIA));
                }
            }
        }
    }
    gaps
}

/// The rounding of the energies of motion is no reason to cut a push that brakes: with nothing in its store it would never do the last bit that
/// brings two to rest. So what such a store lacks because of rounding comes out of the heat of the node that moves, to the grain. (What rounding
/// leaves over is in that heat already, see [`settle`].) Only for deeds that take nothing else from the store; one that drives must pay.
fn rounding_to_heat(
    ctx: &Ctx<'_>,
    deeds: &[Deed<'_>],
    all: &mut BTreeMap<SlotId, Grains>,
    settled: &mut Settled,
) -> Result<()> {
    let rounded = settled.moved.iter();
    let rounded = rounded.filter(|p| p.rounding.is_some() && p.grains.is_negative());
    let stores: BTreeSet<SlotId> = rounded.map(|p| p.store).collect();
    for store in stores {
        let Some(lack) = lacking(ctx, all, |s| s == store)? else {
            continue;
        };
        let (name, grain) = (&lack.row.name, lack.grain);
        let mut under = lack.under;
        // What each deed does to the store without the rounding.
        let mut own = vec![Grains::ZERO; deeds.len()];
        for (sum, d) in own.iter_mut().zip(deeds) {
            for (_, x) in grains(ctx, d)?.into_iter().filter(|(s, _)| *s == store) {
                *sum = sum.add_to(name, x, grain)?;
            }
        }
        let paid = settled.moved.iter();
        for p in paid.filter(|p| p.store == store && p.rounding.is_none()) {
            if let Some(sum) = p.deed.and_then(|k| own.get_mut(k)) {
                *sum = sum.add_to(name, p.grains, grain)?;
            }
        }
        let mut from_heat = Vec::new();
        for p in settled.moved.iter_mut().filter(|p| p.store == store) {
            let Some(heat) = p.rounding.filter(|_| p.grains.is_negative()) else {
                continue;
            };
            let sum = p.deed.and_then(|k| own.get(k));
            if under.is_zero() || sum.is_none_or(|sum| sum.is_negative()) {
                continue;
            }
            let part = under.min(p.grains.negated());
            under = under.add_to(name, part.negated(), grain)?;
            p.grains = p.grains.add_to(name, part, grain)?;
            add(ctx, all, store, part)?;
            add(ctx, all, heat, part.negated())?;
            from_heat.push(Paid {
                deed: p.deed,
                store: heat,
                grains: part.negated(),
                rounding: None,
            });
        }
        settled.moved.extend(from_heat);
    }
    Ok(())
}

/// A payer of motion that has not so much.
struct Unpaid {
    store: SlotId,
    /// The laws that draw from it, and the share that is left to each of them.
    takers: Vec<usize>,
    left: f64,
    /// As [`ran_dry`] says.
    ran_dry: bool,
}

/// The first store by name, among those on which motion is booked, that would go below its lower limit. `all` is what moves in all.
///
/// The work of a push grows faster than its share, so what is cut by the share that is there is paid for. An event may spend all that its own
/// motion brings, and then its net taking is next to nothing; so there the lack is a share of all that it takes, and a lack that is only
/// rounding is cut as rounding.
fn unpaid(
    ctx: &Ctx<'_>,
    start: &[f64],
    deeds: &[Deed<'_>],
    all: &BTreeMap<SlotId, Grains>,
    settled: &Settled,
    instant: bool,
) -> Result<Option<Unpaid>> {
    let paid = |s: SlotId| settled.moved.iter().filter(move |p| p.store == s);
    let Some(lack) = lacking(ctx, all, |s| paid(s).next().is_some())? else {
        return Ok(None);
    };
    let Lack {
        row,
        store,
        under,
        grain,
    } = lack;
    let mut takers = Vec::new();
    let mut taken = Grains::ZERO;
    for (k, d) in deeds.iter().enumerate() {
        let own = grains(ctx, d)?.into_iter().filter(|(s, _)| *s == store);
        let work = paid(store).filter(|p| p.deed == Some(k));
        let (mut net, mut out) = (Grains::ZERO, Grains::ZERO);
        for x in own.map(|(_, x)| x).chain(work.map(|p| p.grains)) {
            net = net.add_to(&row.name, x, grain)?;
            if x.is_negative() {
                out = out.add_to(&row.name, x, grain)?;
            }
        }
        if net.is_negative() {
            taken = taken.add_to(&row.name, if instant { out } else { net }, grain)?;
            takers.push(k);
        }
    }
    // Without a taker it held too little before.
    if takers.is_empty() {
        return Ok(None);
    }
    let left = 1.0 - under.amount(grain) / -taken.amount(grain);
    let left = left.clamp(0.0, 1.0 - f64::EPSILON);
    let hold = level(ctx, start, store) - row.lo.unwrap_or(0.0);
    Ok(Some(Unpaid {
        store,
        takers,
        left,
        ran_dry: ran_dry(left, hold, row.scale),
    }))
}

/// The values of the island when the grains have moved and the states have changed by the laws that change them. Speeds and places are as at
/// the start.
fn stand(
    ctx: &Ctx<'_>,
    island: usize,
    start: &[f64],
    moved: &BTreeMap<SlotId, Grains>,
    deeds: &[Deed<'_>],
    instant: bool,
) -> Result<Vec<f64>> {
    let mut values = after(ctx, island, start, moved)?;
    let mut touched = BTreeSet::new();
    for d in deeds {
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
        let x = place(ctx, island, &mut values, s)?;
        *x = within(row(ctx, s)?, *x)?;
    }
    Ok(values)
}

/// A state cut to its limits. Refused: what is no finite number.
pub(super) fn within(row: &StoreRow, x: f64) -> Result<f64> {
    let mut within = x;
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
    Ok(within)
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

pub(super) fn row<'a>(ctx: &Ctx<'a>, s: SlotId) -> Result<&'a StoreRow> {
    let row = ctx.stores.row(s);
    row.ok_or_else(|| LawsError::why(format!("no store number {}", s.0)))
}

fn grain(row: &StoreRow) -> Result<Grain> {
    let grain = row.sort.grain();
    grain.ok_or_else(|| LawsError::why("is a state and has no grains").at(&row.name))
}

/// The grains in a store that is not fixed.
pub(super) fn held(ctx: &Ctx<'_>, s: SlotId) -> Grains {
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

pub(super) fn warmth(isl: &Island, s: SlotId) -> Option<&Warmth> {
    isl.warmth.iter().find(|w| w.heat == s)
}

/// A store that would hold less than its lower limit, and by how much.
struct Lack<'a> {
    row: &'a StoreRow,
    store: SlotId,
    under: Grains,
    grain: Grain,
}

/// The first such store by name among those of which `looked` is true. `sum` is what moves.
fn lacking<'a>(
    ctx: &Ctx<'a>,
    sum: &BTreeMap<SlotId, Grains>,
    looked: impl Fn(SlotId) -> bool,
) -> Result<Option<Lack<'a>>> {
    let mut lack: Option<Lack<'a>> = None;
    for (s, x) in sum.iter().filter(|(s, _)| looked(**s)) {
        let row = row(ctx, *s)?;
        let Some(lo) = row.lo.filter(|_| !row.fixed) else {
            continue;
        };
        let grain = grain(row)?;
        let after = held(ctx, *s).add_to(&row.name, *x, grain)?;
        let under = Grains::of(&row.name, lo, grain)?.add_to(&row.name, after.negated(), grain)?;
        let too_little = !under.is_negative() && !under.is_zero();
        if too_little && lack.as_ref().is_none_or(|l| row.name < l.row.name) {
            lack = Some(Lack {
                row,
                store: *s,
                under,
                grain,
            });
        }
    }
    Ok(lack)
}

/// All grains that move, by store and without zeros; no store with a lower limit goes below it. What motion has `brought` counts as there, but
/// is not among them.
fn trimmed(
    ctx: &Ctx<'_>,
    deeds: &mut [Deed<'_>],
    brought: &BTreeMap<(usize, SlotId), Grains>,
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
            add(ctx, &mut sum, *s, *x)?;
        }
        sum.retain(|_, x| !x.is_zero());
        let mut with_motion = sum.clone();
        for ((_, s), x) in brought {
            add(ctx, &mut with_motion, *s, *x)?;
        }

        let Some(lack) = lacking(ctx, &with_motion, |_| true)? else {
            sweep(ctx, deeds, &mut sum)?;
            return Ok(sum);
        };
        let Lack {
            row,
            store: s,
            under,
            grain,
        } = lack;
        let name = &row.name;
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
    use super::super::super::T0;
    use super::super::advance;
    use super::super::eval::temperature;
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
                "x": ["1", "a number"],
                "p": ["m", "a place"],
                "u": ["m s^-1", "its speed"]
            },
            "motions": {"p": {"speed": "u", "inertia": "m"}},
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
        let act = if to == "rays" {
            json!({"send": "rays", "with": {"P": "0 W"}, "energy": "lot", "from": "a"})
        } else {
            json!({"energy": "lot", "from": "a", "to": to})
        };
        let laws = json!([{
            "id": "grabs", "on": ["a"], "event": true, "makes_work": "for the test", "num": {"lot": "301 J"},
            "do": [act]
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

    /// 2 kg are braked at once into `held`, and the same event sends `lot` from there into heat.
    fn braked(speed: f64, held: &str, lot: &str) -> World {
        let laws = json!([{
            "id": "brakes", "on": ["a"], "event": true, "do": [
                {"push": "-a.m*a.u", "along": "p", "to": "a.held"},
                {"energy": lot, "from": "a.held", "to": "a"}
            ]
        }]);
        let node = json!({
            "stuff": {"k1": "2 kg"}, "energy": {"held": held}, "state": {"u": format!("{speed} m s^-1")}
        });
        let mut w = world(laws, &json!({"t": {"nodes": {"a": node}}}));
        w.run_to(1000).unwrap();
        assert!(w.books().unwrap().is_zero());
        assert_eq!(w.events().len(), 1);
        w
    }

    #[test]
    fn an_event_spends_what_its_own_push_brings() {
        // All of it, whatever the rounding, out of a store that was empty.
        for speed in [3.0, 0.7, -1.1, 12.345, 333.3] {
            let w = braked(speed, "0 J", "0.5*a.m*a.u^2");
            assert!(w.events()[0].done, "{speed}: {:?}", gaps(&w));
            assert!(gaps(&w).is_empty(), "{speed}: {:?}", gaps(&w));
            assert!(get(&w, "t.a", "u").abs() < 1e-9 * speed.abs(), "{speed}");
            let left = get(&w, "t.a", "held");
            assert!(
                (0.0..1e-9 * speed * speed).contains(&left),
                "{speed}: {left}"
            );
        }
        // 9 J come in; what was there before may go too.
        let w = braked(3.0, "1 J", "0.5*a.m*a.u^2*(19/18)");
        assert!(w.events()[0].done, "{:?}", gaps(&w));
        assert!((get(&w, "t.a", "held") - 0.5).abs() < 1e-9);
    }

    #[test]
    fn an_event_spends_no_more_than_its_own_push_brings() {
        let w = braked(3.0, "0 J", "0.5*a.m*a.u^2*(19/18)");
        assert!(!w.events()[0].done);
        assert_eq!(gaps(&w), ["not done: too little of t.a.E.held"]);
        assert_eq!(get(&w, "t.a", "u"), 3.0);
        assert_eq!(get(&w, "t.a", "held"), 0.0);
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

    #[test]
    fn a_push_with_an_empty_store_brings_to_rest_whatever_the_rounding() {
        let laws = json!([{"id": "pulls", "on": ["a", "b"], "num": {"force": "100 N"}, "do": [
            {"push": "force", "along": "p", "by": "a.held", "against": "b"}
        ]}]);
        let mut out_of_heat = 0;
        for i in 0..100 {
            let v = 3.0 + 0.0371 * f64::from(i);
            let a = json!({
                "stuff": {"k1": "100 kg"}, "energy": {"held": "0 J"}, "state": {"u": format!("{v} m s^-1")}
            });
            let b =
                json!({"stuff": {"k1": "300 kg"}, "state": {"u": format!("{} m s^-1", v + 2e-8)}});
            let thing = json!({"nodes": {"a": a, "b": b}, "links": [{"a": "a", "b": "b"}]});
            let w = world(laws.clone(), &json!({ "t": thing }));
            let ctx = w.ctx();
            let isl = w.binding.islands.get(0).unwrap();
            let start: Vec<f64> = isl.slots.iter().map(|s| w.stores.value(*s)).collect();
            // 1 ms of the push; it brakes for a tiny part of that and would then drive.
            let amount = |what: &What| match what {
                What::Push { .. } => 1e-3,
                What::Follow { .. } => -1e-3 / 3.0,
                _ => 0.0,
            };
            let flows = isl.laws.iter().map(|l| &w.binding.law(*l).unwrap().flows);
            let amounts: Vec<Vec<f64>> = flows
                .map(|flows| flows.iter().map(|f| amount(&f.what)).collect())
                .collect();
            let running = Manner::Running { length_s: 0.001 };
            let p = post(&ctx, 0, &isl.laws, &amounts, &start, running).unwrap();

            let at = |name: &str| level(&ctx, &p.values, w.stores.find(name).unwrap());
            assert_eq!(at("t.a.u"), at("t.b.u"), "{v}");
            assert!((at("t.a.u") - v).abs() < 2e-8, "{v}");
            // No more than the rounding of some 1e3 J.
            assert!((0.0..1e-10).contains(&at("t.a.E.held")), "{v}");
            // What the stores get is what motion has lost, to the grain.
            let mut sum = Grains::ZERO;
            for m in &isl.movers {
                let kg = if m.node == "t.a" { 100.0 } else { 300.0 };
                let energy = |values: &[f64]| m.energy(kg, level(&ctx, values, m.speed)).unwrap();
                sum = sum.plus(energy(&p.values)).unwrap();
                sum = sum.minus(energy(&start)).unwrap();
            }
            for (s, x) in &p.moved {
                sum = sum.plus(*x).unwrap();
                let is_heat = isl.movers.iter().any(|m| m.heat == *s);
                out_of_heat += u32::from(is_heat && x.is_negative());
            }
            assert!(sum.is_zero(), "{v}: {sum} grains too many");
        }
        assert!(out_of_heat > 0);
    }

    /// The amounts are those of one stage: the heat of meeting is 8 W at the start and would be -8 W with the speed that `b` gets.
    #[test]
    fn heat_of_meeting_below_0_does_not_keep_an_empty_node_empty() {
        let laws = json!([
            {"id": "pumps", "on": ["a", "b"], "do": [{"move": "l.pump", "of": "k1", "from": "a", "to": "b"}]}
        ]);
        let a = json!({"stuff": {"k1": "100 kg"}, "T": "300 K", "state": {"u": "4 m s^-1"}});
        let b = json!({"stuff": {"k1": "0 kg"}, "state": {"u": "0 m s^-1"}});
        let link = json!({"a": "a", "b": "b", "par": {"pump": "1 kg s^-1"}});
        let w = world(
            laws,
            &json!({"t": {"nodes": {"a": a, "b": b}, "links": [link]}}),
        );
        let ctx = w.ctx();
        let isl = w.binding.islands.get(0).unwrap();
        let start: Vec<f64> = isl.slots.iter().map(|s| w.stores.value(*s)).collect();
        let into_b = w.stores.find("t.b.H").unwrap();
        let mut below = 0;
        let mut amount = |what: &What| match what {
            What::Pair { grain, .. } if *grain == Grain::Mass => 1e-3,
            What::Pair { .. } => 300.0 - T0,
            What::Work { store, .. } if *store == into_b => {
                below += 1;
                -8e-3
            }
            _ => 0.0,
        };
        let flows = &w.binding.law(isl.laws[0]).unwrap().flows;
        let amounts = [flows.iter().map(|f| amount(&f.what)).collect::<Vec<f64>>()];
        assert_eq!(below, 1);
        for manner in [Manner::Running { length_s: 0.001 }, ROUGH] {
            let p = post(&ctx, 0, &isl.laws, &amounts, &start, manner).unwrap();
            let at = |name: &str| level(&ctx, &p.values, w.stores.find(name).unwrap());
            assert!((at("t.b.kg.k1") - 1e-3).abs() < 1e-12, "{manner:?}");
            assert!((at("t.b.u") - 4.0).abs() < 1e-9, "{manner:?}");
            let warm = isl.warmth.iter().find(|n| n.node == "t.b").unwrap();
            let t = temperature(&ctx, &p.values, warm).unwrap();
            assert!((t - 300.0).abs() < 1e-3, "{manner:?}: {t}");
            assert!(!p.ran_dry && p.short.is_empty() && p.gaps.is_empty());
        }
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

    const ROUGH: Manner = Manner::Rough { length_s: 0.001 };

    #[test]
    fn a_rough_step_leaves_no_node_at_0_k() {
        let full = |t: &str| json!({"stuff": {"k1": "1 kg"}, "T": t});
        let w = tank(full("400 K"), full("300 K"), "1 W K^-1");
        let ctx = w.ctx();
        let isl = w.binding.islands.get(0).unwrap();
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
        let (kg, t) = left(1e4, ROUGH);
        assert!(
            (kg - 0.5).abs() < 1e-12 && (t - 390.0).abs() < 1e-6,
            "{kg} {t}"
        );
        // 200 kJ go with the stuff and 500 kJ would pass, but 400 kJ are there: 4/7 of both.
        let (kg, t) = left(1e6, ROUGH);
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
