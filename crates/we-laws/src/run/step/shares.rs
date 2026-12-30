//! How much of each law is done, so that nobody gives more than he has (the part of `post` from line 1104 to 1138 of kernel.py).
use super::super::bind::{Bound, Flow, HeatPass, Island, What};
use super::super::store::SlotId;
use super::super::T0;
use super::eval::{capacity, is_energy, level, reach, temperature};
use super::post::{warmth, Deed, WHOLE};
use super::Ctx;
use std::collections::{BTreeMap, BTreeSet};

/// Rounds in which laws shrink so that nobody gives more than there is.
const ROUNDS: usize = 8;
/// Less than this share of the scale of a store is crumbs.
const CRUMBS: f64 = 1e-3;

/// What the takers of a store want (0 or less) and what comes into it (0 or more).
#[derive(Copy, Clone, Debug, Default)]
pub(super) struct Need {
    out: f64,
    into: f64,
}

/// Did a store in which there was `hold` run dry inside the step, so that a shorter one must be tried? Its takers get only `share`.
pub(super) fn ran_dry(share: f64, hold: f64, scale: f64) -> bool {
    share < 0.95 && hold > 0.02 * scale
}

/// What a law asks of stores with a limit and of heat. Heat that it sends away is left out: a turn of the same row may set it free, and
/// that is not seen here. The caller refuses a step after which something is not above 0 K.
///
/// The work of a push counts as the solver sees it ([`What::Work`]); what it really is, only the settling of motion finds
/// ([`super::impulse`]), and there the payer is looked at again. In an event that amount says nothing, so it is left out; there the caller
/// settles motion first and adds what it brings.
pub(super) fn pulls(
    ctx: &Ctx<'_>,
    isl: &Island,
    law: &Bound,
    amounts: &[f64],
    instant: bool,
) -> Vec<(SlotId, f64)> {
    let mut out = Vec::new();
    for (i, (f, a)) in law.flows.iter().zip(amounts).enumerate() {
        if instant && matches!(f.what, What::Work { .. }) {
            continue;
        }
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
pub(super) fn rough_pulls(
    ctx: &Ctx<'_>,
    isl: &Island,
    law: &Bound,
    amounts: &[f64],
) -> Vec<(SlotId, f64)> {
    let mut out = pulls(ctx, isl, law, amounts, false);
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
///
/// The heat of a push hangs on what is pushed and not on the heat capacity, so a push is not cut here.
pub(super) fn for_what_stays(ctx: &Ctx<'_>, isl: &Island, start: &[f64], deeds: &mut [Deed<'_>]) {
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
            let mut passes = d.law.heat.iter().filter_map(|h| {
                let what = &d.law.flows.get(h.flow)?.what;
                matches!(what, What::Pair { .. }).then(|| what.slots())
            });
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
pub(super) struct Shrunk {
    /// A store of which much was there ran dry.
    pub(super) early: bool,
    /// The needs that fit; None if they do not fit after all rounds.
    pub(super) settled: Option<BTreeMap<SlotId, Need>>,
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
pub(super) fn shrink(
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
                    early |= !is_heat && ran_dry(share, hold, scale);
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

/// Crumbs go with the last gulp. Tells whether there were any.
pub(super) fn crumbs(
    ctx: &Ctx<'_>,
    start: &[f64],
    need: &BTreeMap<SlotId, Need>,
    deeds: &mut [Deed<'_>],
) -> bool {
    let mut swept = false;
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
                swept |= most > 1.0;
            }
        }
    }
    swept
}
