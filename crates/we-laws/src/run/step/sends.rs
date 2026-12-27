//! What a law sends, worked out at an instant, and whether a step is too long for it (`louder`, lines 1354-1363 of kernel.py).
use super::super::bind::{Bound, Pulse, Send, What};
use super::super::world::{GapNote, UNDER_WAY};
use super::eval::{level, on_one_side, refused, rest, Flags, Point, Rest, FADE};
use super::stretch::Course;
use super::Ctx;
use crate::expr::code::Code;
use crate::expr::run::run;

/// A value may change by so many steps of its carrier in one step of an island.
const STEPS_AT_ONCE: f64 = 2.5;
/// Of the most that a value has been, this share counts as its size when it is less.
const PART_OF_PEAK: f64 = 0.1;

/// The values of one send, in the order of [`Send::with`]; zeros if the law does not act at this instant. An error: one has no value here.
///
/// An `if` in them goes as it stands at the instant: [`Flags::sides`] holds only those of the rates.
pub(in crate::run) fn sent(
    at: &Point<'_>,
    law: &Bound,
    send: &Send,
    flags: &Flags,
    stack: &mut Vec<f64>,
) -> Result<Vec<f64>, Rest> {
    if !flags.on {
        return Ok(vec![0.0; send.with.len()]);
    }
    let lib = &at.ctx.book.library;
    let values = send.with.iter().map(|code| run(lib, code, at, &[], stack));
    let values: Result<Vec<f64>, _> = values.collect();
    values.map_err(|stop| rest(at.ctx, &law.key, stop))
}

/// The gap of a running row that says more than it sends: the energy that goes with this signal comes out of a store that is nearly empty, so at most half of
/// it is given ([`super::eval::rates`]), but what is `sent` stands as the book says it.
pub(in crate::run) fn unpaid(
    at: &Point<'_>,
    law: &Bound,
    send: &Send,
    sent: &[f64],
    stack: &mut Vec<f64>,
) -> Option<GapNote> {
    if sent.iter().all(|x| *x == 0.0) {
        return None;
    }
    let account = format!("{UNDER_WAY}{}", send.carrier);
    let lib = &at.ctx.book.library;
    let short = law.flows.iter().any(|f| {
        let What::Pair { from, to, .. } = &f.what else {
            return false;
        };
        let (giver, taker) = (at.ctx.stores.row(*from), at.ctx.stores.row(*to));
        let near_its_end = |scale: f64| level(at.ctx, at.values, *from) < FADE * scale;
        taker.is_some_and(|r| r.name == account)
            && law.stock.contains(from)
            && giver.is_some_and(|r| near_its_end(r.scale))
            && run(lib, &f.rate, at, &[], stack).is_ok_and(|x| x > 0.0)
    });
    short.then(|| {
        let text = "says more than it sends: the store that gives the energy is nearly empty";
        refused(law, "unpaid", text)
    })
}

/// Do two values differ by more than `share` of the larger of them, or of a tenth of the most that it has been?
pub(in crate::run) fn differs(a: f64, b: f64, peak: f64, share: f64) -> bool {
    let size = a.abs().max(b.abs()).max(PART_OF_PEAK * peak);
    (a - b).abs() > share * size
}

/// A value that a law sends.
struct Told<'l> {
    code: &'l Code,
    /// [`super::super::signal::Air::peak`].
    peak: f64,
    /// The `step` of the carrier.
    step: f64,
}

fn told<'l>(ctx: &Ctx<'_>, law: &'l Bound) -> Vec<Told<'l>> {
    let mut out = Vec::new();
    for (i, send) in law.sends.iter().enumerate() {
        // A law that sends what cannot travel is refused with its book.
        let Some(wave) = ctx.binding.waves.get(&send.carrier) else {
            continue;
        };
        let air = ctx.signals.air.get(&law.emitter(i));
        for (k, code) in send.with.iter().enumerate() {
            let peak = air.and_then(|a| a.peak.get(k).copied());
            out.push(Told {
                code,
                peak: peak.unwrap_or(0.0),
                step: wave.step,
            });
        }
    }
    out
}

/// Does a value that a running row of the island sends change too much in this step to be told once at its end? Too much is more than 2.5 x step x max(|a|, |b|,
/// 0.1 x peak), with a and b the value at the start and at the end, `step` that of the carrier and the peak that of [`super::Ctx::signals`]. A
/// row that does not act at the start of the step is not asked, nor is a value that cannot be worked out at both ends. `before` holds
/// the conditions at the start, by place in the laws of the island.
///
/// It is asked in every step, also in one in which no store moves: what is sent may hang on a clock alone. Each `if` stays on the side on
/// which it is at the start, so a jump makes no step short: [`super::locate::locate`] finds its ms.
pub(super) fn too_much(course: &Course<'_>, before: &[Flags]) -> bool {
    let ctx = course.ctx;
    let Some(island) = ctx.binding.islands.get(course.island) else {
        return false;
    };
    let start = Point {
        ctx,
        values: course.start,
        at_ms: course.start_ms,
    };
    let end = Point {
        ctx,
        values: course.end,
        at_ms: course.start_ms.saturating_add(course.length_ms),
    };
    let mut stack = Vec::new();
    let laws = island.laws.iter().zip(before);
    laws.filter(|(_, f)| f.on)
        .filter_map(|(l, _)| ctx.binding.laws.get(*l))
        .filter(|law| law.pulse == Pulse::Running && !law.sends.is_empty())
        .flat_map(|law| told(ctx, law))
        .any(|t| {
            on_one_side(t.code, &start, &end, &mut stack)
                .is_ok_and(|(a, b)| differs(a, b, t.peak, STEPS_AT_ONCE * t.step))
        })
}

/// Is something that the law sends another value at `here` than it would be if each `if` had stayed on the side on which it was at `start`?
/// Another one is one that must be told, or that there is a value on one side only.
pub(super) fn jumps(
    law: &Bound,
    start: &Point<'_>,
    here: &Point<'_>,
    stack: &mut Vec<f64>,
) -> bool {
    let ctx = here.ctx;
    told(ctx, law).into_iter().any(|t| {
        let held = on_one_side(t.code, start, here, stack);
        let is = run(&ctx.book.library, t.code, here, &[], stack);
        match (held, is) {
            (Ok((_, held)), Ok(is)) => differs(held, is, t.peak, t.step),
            (Err(_), Err(_)) => false,
            (Ok(_), Err(_)) | (Err(_), Ok(_)) => true,
        }
    })
}
