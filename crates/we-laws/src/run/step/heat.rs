//! The heat of nodes that run empty, and heat that is not there (`super::post`).
use super::super::bind::{Bound, Island, What};
use super::super::gauge::Warmth;
use super::super::grains::Grains;
use super::super::place::HEAT;
use super::super::store::{Owner, SlotId, Sort, StoreRow};
use super::super::T0;
use super::eval::{level, reach, temperature};
use super::post::{held, row, Deed};
use super::Ctx;
use crate::book::{Grain, Kind};
use crate::error::Result;
use std::collections::BTreeMap;

/// Heat below 0 K by less than this share of the numbers it was worked out from is their rounding, as for a hand that takes heat.
const HAIR: f64 = 1e-12;

/// The amounts of heat and of stuff are worked out apart, so a node that gives away the last of its stuff may keep a little heat or
/// owe some; what comes into it later would then have a wrong temperature. This rest goes along with the stuff: to where the law
/// that took the most of it brings the heat of what it moves. Only a node whose stuff turned into something that holds no heat has no
/// such law; it keeps its heat. `values` is what `moved` leaves. Tells whether anything went.
pub(super) fn last_heat(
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
/// `motion` is the size of the energies of motion from which some of that heat was worked out ([`super::impulse::Settled::size`]).
pub(super) fn owing(
    ctx: &Ctx<'_>,
    isl: &Island,
    start: &[f64],
    values: &[f64],
    moved: &BTreeMap<SlotId, Grains>,
    motion: f64,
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
        let hair = HAIR * much.max(left).max(motion).max(1.0);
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
