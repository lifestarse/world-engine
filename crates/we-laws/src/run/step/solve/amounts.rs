//! What amounts of flows bring to the stores of an island.
use super::super::super::bind::{Bound, Island, What};
use super::super::eval::{reach, seat, Flags};
use super::super::Ctx;

/// All amounts of a law together, whatever their signs. Only to compare the same law with itself.
pub(super) fn size(amounts: &[f64]) -> f64 {
    amounts.iter().fold(0.0, |sum, x| sum + x.abs())
}

/// What these amounts of the flows of one law bring to one store.
pub(super) fn onto(
    ctx: &Ctx<'_>,
    island: usize,
    place: usize,
    law: &Bound,
    amounts: &[f64],
) -> f64 {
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

/// What these amounts bring to one store, by law.
pub(super) fn each_onto(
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

/// What the stores of the island hold after this change. None passes its limits, for no more is posted than there is and than fits.
pub(super) fn ended(ctx: &Ctx<'_>, isl: &Island, start: &[f64], change: &[f64]) -> Vec<f64> {
    let all = start.iter().zip(change).zip(&isl.slots);
    all.map(|((x, d), slot)| {
        let row = ctx.stores.row(*slot);
        let end = row.and_then(|r| r.lo).map_or(x + d, |lo| lo.max(x + d));
        row.and_then(|r| r.hi).map_or(end, |hi| hi.min(end))
    })
    .collect()
}

/// As [`reach`], with the place in the island of each store that belongs to it.
pub(super) fn into(ctx: &Ctx<'_>, island: usize, what: &What, mut f: impl FnMut(usize, f64)) {
    reach(what, |s, x| {
        if let Some(seat) = seat(ctx, s).filter(|seat| seat.island == island) {
            f(seat.place, x);
        }
    });
}

/// What these amounts of all flows bring to each of the `places` of the island together.
pub(super) fn net(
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
