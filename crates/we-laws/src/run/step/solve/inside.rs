//! Two stages that look only where something is.
//!
//! The method of [`super::method`] works out its second stage by the slopes at the start. A store that holds next to nothing in a balance, as the
//! last film of water in a block of ice or the damp in dry bread, has a slope that changes manyfold with what little it holds. The
//! slopes then send the second stage below the end of the store, and the rates there are nothing that ever happens. Every shorter step does
//! the same again, so such a thing went on in steps of some ms for ever.
//!
//! Here the same two stages (the same constant, second order, stiff parts die out in one step) are solved for what they mean: the rates of a stage are those
//! at the place where the stage ends. Newton's method finds that place, and no try goes below the end of a store.
use super::super::super::store::SlotId;
use super::super::eval::{rates_seen, seconds, Point, Seen};
use super::factors::Factors;
use super::method::{by_law, System, GAMMA};
use super::{allowed, Span, Trial};
use std::collections::{BTreeMap, BTreeSet};

/// More tries find no place that fewer did not. From nothing up to a balance one goes by tens at first and doubles its digits near it.
const TRIES: u32 = 60;
/// A try goes no further than to this share of what a store still held in the last one.
const LEAST_LEFT: f64 = 0.1;
/// A place is found when the last try moved it by no more than this share of what is allowed, and each store by no more than this share of what
/// it holds. The next would move it by about the square of that.
const FOUND: f64 = 1e-4;
/// Less than this share of what is allowed in a store counts for nothing, however little the store holds.
const NOTHING: f64 = 1e-9;

/// How often the shortest step is halved when its end is not found.
const PIECES: u32 = 6;

/// The place where a stage ends, by column, the rates of all flows there, and the equations that found it.
struct Stage {
    ends: Vec<f64>,
    flows: Vec<f64>,
    factors: Factors,
}

/// The step `span` by the two stages. `k1`: what the slopes at the start say of the first stage, per second. None: a stage ends nowhere, or a rate reads the
/// time. A law that is not `awake` rests.
///
/// The error is what the second stage changes against the first one gone on for the whole step. It is held to the same bounds as that of the method of the
/// slopes, and the temperature also of what is left at the end.
pub(super) fn inside(
    system: &System<'_>,
    span: Span<'_>,
    awake: &[bool],
    k1: &[f64],
    calls: &mut u64,
) -> Option<Trial> {
    let laws = &system.laws;
    if laws.iter().any(|(law, _)| law.reads_time) {
        return None;
    }
    let dt = seconds(span.length_ms);
    let part = GAMMA * dt;
    let moving = &system.isl.moving;
    let start: Vec<f64> = moving
        .iter()
        .map(|p| span.start.get(*p).copied())
        .collect::<Option<_>>()?;
    let stage = |from: &[f64], first: Vec<f64>, calls: &mut u64| {
        ends_at(system, span, awake, from, first, part, calls)
    };
    let guess = start.iter().zip(k1).map(|(x, k)| x + part * k).collect();
    let coarse = |guess: Vec<f64>, calls: &mut u64| {
        let once = || at_once(system, span, awake, &start, guess, calls);
        span.last.then(once).flatten()
    };
    let Some(one) = stage(&start, guess, calls) else {
        return coarse(start.clone(), calls);
    };
    let rate = |ends: &[f64], from: &[f64]| -> Vec<f64> {
        ends.iter().zip(from).map(|(y, x)| (y - x) / part).collect()
    };
    let k1 = rate(&one.ends, &start);
    let half = |x: &f64, k: &f64| x + (dt - part) * k;
    let from: Vec<f64> = start.iter().zip(&k1).map(|(x, k)| half(x, k)).collect();
    // Without an end for the second stage a store has run dry in the step.
    let two = stage(&from, one.ends.clone(), calls);
    let Some(two) = two else {
        return coarse(one.ends, calls);
    };
    let k2 = rate(&two.ends, &from);

    let mut off: Vec<f64> = k1.iter().zip(&k2).map(|(a, b)| part * (b - a)).collect();
    let mut then = span.start.to_vec();
    let mut first = vec![0.0; span.start.len()];
    for ((place, y), k) in moving.iter().zip(&two.ends).zip(&k1) {
        *then.get_mut(*place)? = *y;
        *first.get_mut(*place)? = dt * k;
    }
    // What a law that rests at the start could do at the end is left undone.
    let end = Point {
        ctx: system.ctx,
        values: &then,
        at_ms: span.start_ms.saturating_add(span.length_ms),
    };
    let (seen, mut stack) = (Seen::nothing(), Vec::new());
    for (k, (law, flags)) in laws.iter().enumerate().filter(|(k, _)| !awake[*k]) {
        *calls += 1;
        let Ok(v) = rates_seen(&end, &seen, law, flags, &mut stack) else {
            continue;
        };
        for (to, r) in system.targets[system.own(k)].iter().zip(v) {
            for (c, x) in to {
                off[*c] += 0.5 * dt * x * r;
            }
        }
    }
    // The first stage gone on overshoots by all that dies out in the step, which the step itself does not. The equations of the stage damp it.
    system.toward(&two.factors, &mut off)?;
    // What is left may be so little that its temperature counts for nothing beside that of the start. But the next step begins with it.
    let error = system.measure(span.start, &then, &off)?;
    let error = error.max(system.measure_heat(&then, &off));
    if !(error <= 1.0) {
        // Two stages can go past an end that one never passes.
        return coarse(one.ends, calls);
    }
    let both = one.flows.iter().zip(&two.flows);
    let amounts = by_law(laws, both.map(|(a, b)| (dt - part) * a + part * b));
    let sound = first.iter().chain(amounts.iter().flatten());
    sound.chain(&off).all(|x| x.is_finite()).then(|| Trial {
        amounts,
        error,
        first,
        stiff: BTreeSet::new(),
        damped: BTreeSet::new(),
        rough: false,
        balanced: true,
        gaps: Vec::new(),
    })
}

/// The shortest step with one stage as long as the step. It begins at the start, so it ends somewhere even if a store runs dry, and it goes past no
/// end that lies between. No estimate of the error: 1 stands there.
fn at_once(
    system: &System<'_>,
    span: Span<'_>,
    awake: &[bool],
    start: &[f64],
    guess: Vec<f64>,
    calls: &mut u64,
) -> Option<Trial> {
    let dt = seconds(span.length_ms);
    let mut flows = vec![0.0; system.targets.len()];
    let ends = in_pieces(
        system,
        span,
        awake,
        (start, guess),
        (dt, PIECES),
        &mut flows,
        calls,
    )?;
    let mut first = vec![0.0; span.start.len()];
    for ((place, y), x) in system.isl.moving.iter().zip(&ends).zip(start) {
        *first.get_mut(*place)? = y - x;
    }
    Some(Trial {
        amounts: by_law(&system.laws, flows.into_iter()),
        error: 1.0,
        first,
        stiff: BTreeSet::new(),
        damped: BTreeSet::new(),
        rough: false,
        balanced: true,
        gaps: Vec::new(),
    })
}

/// Where one stage of `part` seconds ends from `from` on, with a `guess`. If no place is found, there are two of half the length, each of
/// which may be halved again, `halves` times in all: over a shorter way a bend throws the tries less far. What flows is added to `flows`.
fn in_pieces(
    system: &System<'_>,
    span: Span<'_>,
    awake: &[bool],
    (from, guess): (&[f64], Vec<f64>),
    (part, halves): (f64, u32),
    flows: &mut [f64],
    calls: &mut u64,
) -> Option<Vec<f64>> {
    if let Some(one) = ends_at(system, span, awake, from, guess, part, calls) {
        for (sum, f) in flows.iter_mut().zip(&one.flows) {
            *sum += part * f;
        }
        return Some(one.ends);
    }
    let less = (0.5 * part, halves.checked_sub(1)?);
    let middle = in_pieces(
        system,
        span,
        awake,
        (from, from.to_vec()),
        less,
        flows,
        calls,
    )?;
    let guess = middle.clone();
    in_pieces(system, span, awake, (&middle, guess), less, flows, calls)
}

fn lowest(system: &System<'_>, s: SlotId) -> Option<f64> {
    system.ctx.stores.row(s)?.lo
}

/// All flows at these values of the island. None: a law that acts has no value there.
fn rates_at(
    system: &System<'_>,
    values: &[f64],
    span: Span<'_>,
    awake: &[bool],
    calls: &mut u64,
) -> Option<Vec<f64>> {
    let at = Point {
        ctx: system.ctx,
        values,
        at_ms: span.start_ms,
    };
    let (seen, mut stack) = (Seen::nothing(), Vec::new());
    let mut out = Vec::with_capacity(system.targets.len());
    for ((law, flags), awake) in system.laws.iter().zip(awake) {
        if *awake {
            *calls += 1;
            out.extend(rates_seen(&at, &seen, law, flags, &mut stack).ok()?);
        } else {
            out.extend(law.flows.iter().map(|_| 0.0));
        }
    }
    Some(out)
}

/// The place `y` with `y = from + part * (what the flows bring at y)`, looked for from `first` on.
fn ends_at(
    system: &System<'_>,
    span: Span<'_>,
    awake: &[bool],
    from: &[f64],
    first: Vec<f64>,
    part: f64,
    calls: &mut u64,
) -> Option<Stage> {
    let isl = system.isl;
    let lows: Vec<Option<f64>> = isl.slots.iter().map(|s| lowest(system, *s)).collect();
    let mut values = span.start.to_vec();
    let put = |values: &mut Vec<f64>, ends: &[f64]| {
        for (place, y) in isl.moving.iter().zip(ends) {
            values[*place] = *y;
        }
    };
    // No try goes below the end of a store, and none to it at once.
    let held = |before: &[f64], next: &mut [f64]| {
        for ((place, x), y) in isl.moving.iter().zip(before).zip(next) {
            if let Some(lo) = lows.get(*place).copied().flatten() {
                *y = y.max(lo + LEAST_LEFT * (x - lo).max(0.0));
            }
        }
    };
    let mut nothing = Vec::with_capacity(isl.moving.len());
    for place in &isl.moving {
        let slot = *isl.slots.get(*place)?;
        let row = system.ctx.stores.row(slot)?;
        // How far a heat goes is measured by the temperature of its node.
        nothing.push(match isl.warmth.iter().any(|w| w.heat == slot) {
            true => f64::INFINITY,
            false => NOTHING * allowed(row, 0.0, system.ctx.tol),
        });
    }
    let mut ends: Vec<f64> = isl.moving.iter().map(|p| span.start[*p]).collect();
    let mut next = first;
    held(&ends, &mut next);
    ends = next;
    // How far the last try went, and which share of the way that the slopes say the next one goes.
    let mut moved = vec![0.0; ends.len()];
    let mut share: f64 = 1.0;
    let mut best: Option<(f64, Stage)> = None;
    for _ in 0..TRIES {
        put(&mut values, &ends);
        let now = rates_at(system, &values, span, awake, calls)?;
        let slopes = system.slopes(&values, span.start_ms, &now, awake, &[], true, calls)?;
        let factors = system.factors(part, &slopes)?;
        let brings = system.fold(&now);
        let mut by: Vec<f64> = from
            .iter()
            .zip(&ends)
            .zip(&brings)
            .map(|((x, y), r)| (x - y) + part * r)
            .collect();
        system.toward(&factors, &mut by)?;
        // What grows from next to nothing faster than the step can follow goes on in the next step.
        let little = |((d, y), least): ((&f64, &f64), &f64)| d.abs() <= least.max(FOUND * y.abs());
        let grows = |((pivot, d), least): ((&f64, &f64), &f64)| *pivot <= 0.0 && d.abs() > *least;
        let most = system.measure(span.start, &values, &by)?;
        let most = most.max(system.measure_heat(&values, &by));
        let near = most <= FOUND
            && by.iter().zip(&ends).zip(&nothing).all(little)
            && !factors.pivots.iter().zip(&by).zip(&nothing).any(grows);
        if near || (span.last && best.as_ref().is_none_or(|(least, _)| most < *least)) {
            let along = |slope: &BTreeMap<usize, f64>| {
                slope.iter().fold(0.0, |sum, (c, d)| sum + d * by[*c])
            };
            let flows = now.iter().zip(&slopes).map(|(r, s)| r + along(s)).collect();
            let mut next: Vec<f64> = ends.iter().zip(&by).map(|(y, d)| y + d).collect();
            held(&ends, &mut next);
            let stage = Stage {
                ends: next,
                flows,
                factors,
            };
            if near {
                return Some(stage);
            }
            best = Some((most, stage));
        }
        // A rate with a bend, such as at the point of freezing, throws the tries to and fro over it. Then the place lies between two of them.
        let turns = |(d, m): (&f64, &f64)| d * m < 0.0 && d.abs() > 0.5 * m.abs();
        let all = by
            .iter()
            .zip(&moved)
            .zip(by.iter().zip(&ends).zip(&nothing));
        let thrown = all
            .filter(|(_, ((d, y), least))| least.is_infinite() || !little(((d, y), least)))
            .any(|(both, _)| turns(both));
        share = if thrown {
            0.5 * share
        } else {
            (2.0 * share).min(1.0)
        };
        let mut next: Vec<f64> = ends.iter().zip(&by).map(|(y, d)| y + share * d).collect();
        held(&ends, &mut next);
        if !next.iter().all(|x| x.is_finite()) {
            return None;
        }
        moved = next.iter().zip(&ends).map(|(y, x)| y - x).collect();
        ends = next;
    }
    // No shorter step will be tried, so what is near within what is allowed must do.
    best.filter(|(most, _)| *most <= 1.0)
        .map(|(_, stage)| stage)
}
