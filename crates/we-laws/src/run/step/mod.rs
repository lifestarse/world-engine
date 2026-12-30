//! One step of one island (`advance` of kernel.py and all it calls).
//!
//! | File | Job | Prototype |
//! |---|---|---|
//! | [`eval`] | conditions and rates at an instant | `flags`, `rates` |
//! | [`stretch`] | all stores over a part of a step, as lines | `Bend`, `bent`, `at` |
//! | [`solve`] | ROS2 with an error estimate | `solve_step`, `denom` |
//! | `impulse` | pushes, moved mass and changed inertia become speeds and work | `post` from line 1168 on, `meet` |
//! | `shares` | how much of each law is done, so that nobody gives more than he has | `post` up to line 1138 |
//! | [`post`] | amounts become grains; one number on both sides | `post` |
//! | `heat` | the last heat of a node that runs empty; heat that is not there | `post`, and new |
//! | [`locate`] | the first ms at which a condition changes; values lost inside a step | `prove`, `first`, `locate` |
//! | `guard` | the last look at a step before it is taken: is what it leaves behind possible at all? | |
//! | `sends` | what a law sends, and whether a step is too long for it or for who goes by | `louder`, and the sends in `fire` |
//! | this one | the length of the step, dates, events, budget | `advance`, `fire` |

pub mod eval;
mod guard;
mod heat;
mod impulse;
pub mod locate;
pub mod post;
pub(in crate::run) mod sends;
mod shares;
pub mod solve;
pub mod stretch;

use super::bind::{Binding, Bound, Island, Pulse, What};
use super::gauge::Warmth;
use super::grains::Grains;
use super::place::Pace;
use super::signal::Signals;
use super::store::{SlotId, Sort, StoreRow, Stores};
use super::world::GapNote;
use super::Ms;
use crate::book::Book;
use crate::error::{LawsError, Result};
use crate::text::g;
use eval::{flags, level, rates, seconds, temperature, Flags, Point, Rest};
use guard::{Made, Searched};
use post::{Manner, Posted};
use solve::Span;
use stretch::Course;
use we_core::math;

/// Steps in one day before the floor of 1 s comes.
pub const BUDGET: u32 = 200_000;
/// The longest step, ms.
pub const LONGEST_MS: Ms = 1 << 44;
pub const DAY_MS: Ms = 86_400_000;
/// The shortest step after the budget is used up, ms.
const FLOOR_MS: Ms = 1000;
/// A step grows at most by this factor.
const GROWTH: f64 = 8.0;
/// The same after a step that was cut because something sent, or the way to who hears it, changed too much in it. It will most likely be cut again.
const GROWTH_WHILE_TOLD: f64 = 2.0;
/// The sort of the gap of a step whose amounts are rough.
const TOO_FAST: &str = "too fast";
/// The sort of the gap of a step in which everything stands still, because it has no answer.
const STUCK: &str = "stuck";

/// What a step reads and never changes.
#[derive(Copy, Clone, Debug)]
pub struct Ctx<'a> {
    pub book: &'a Book,
    pub binding: &'a Binding,
    pub stores: &'a Stores,
    /// What was told last, against which the length of a step is measured.
    pub signals: &'a Signals,
    /// 0.1 is normal; smaller is more exact.
    pub tol: f64,
}

/// What a law remembers of its own past. By number in [`Binding::laws`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    /// An event that has happened and whose condition has held ever since (`off`): it waits until that ends.
    pub spent: bool,
    /// The ms at which it happened last.
    pub fired_ms: Option<Ms>,
}

/// An event that happens at the end of a step of length 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Fired {
    /// Number in [`Binding::laws`].
    pub law: usize,
    /// False: it was due, but not all of it could be done, so nothing was; a gap says why.
    pub done: bool,
}

/// A signal that an event sends.
#[derive(Clone, Debug, PartialEq)]
pub struct Pulsed {
    /// Place in [`Bound::sends`].
    pub send: usize,
    /// In the order of [`super::bind::Send::with`], worked out from the stores before the event.
    pub sent: Vec<f64>,
}

/// A finished step that has not been taken yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Ahead {
    pub island: usize,
    /// Where the island stands afterwards.
    pub pace: Pace,
    /// The value of every store of the island afterwards, in the order of [`super::bind::Island::slots`]. For a store with grains it is
    /// the amount of the grains after `moved`.
    pub values: Vec<f64>,
    /// Grains to add, sorted by store; fixed stores are among them.
    pub moved: Vec<(SlotId, Grains)>,
    pub fired: Option<Fired>,
    /// What the event sends. Empty if it was not done.
    pub pulses: Vec<Pulsed>,
    /// Events whose condition ended in this step, so that they can happen again (`arm`).
    pub armed: Vec<usize>,
    pub gaps: Vec<GapNote>,
    /// For the report only: steps tried and laws worked out.
    pub steps: u64,
    pub calls: u64,
}

/// Works out the next step of an island, or the event that is due now. A pure function of its inputs; the world does not
/// change. `memory` is by number in [`Binding::laws`].
///
/// 1. If an event is due it happens alone, in a step of length 0: in the order of keys the first whose condition holds and that is
///    not `spent`; a dated one if now is one of its dates. No event happens twice in one ms: if one that has already happened now is due
///    again, the step is 1 ms long.
/// 2. The first try is `pace.step_ms`, not over `longest_ms` of the island, [`LONGEST_MS`], the next date and `limit` (an instant that must
///    not be passed: an input, or the end of a look). If `limit` is not after now and no event is due, the step has length 0 and changes nothing.
/// 3. The step is cut and tried again if the solver finds no answer, if its error is above 1, if a store of the island cannot hold in the ledger what comes in it, if a store ran dry inside, if a law had to be cut because of motion ([`post::post`]), if a node that still holds
///    something would not be above 0 K, or if a condition changes inside ([`locate::locate`]). Never below 1 ms: if something would not be above
///    0 K even then, the step is worked out once more, roughly but so that this cannot be ([`Span::rough`], [`Manner::Rough`]); what cannot be
///    stepped even so stays for that ms, with the gap `cannot be stepped`. So does what grows faster than the
///    shortest step can follow; what grows fast but can be followed roughly is taken with the gap `too fast`, and so is a step off by more
///    than is allowed in which a row leaves the ramp of its strict condition, and one that would throw something stiff past its aim
///    and over a threshold, or far past its aim because a row falls asleep in it or because its rate is cut off there ([`solve::solve`]). A step in which a flat rate is cut off on the way is taken only as far as
///    the aim, with the same gap; there is no gap if only the end of a payer or another store cuts it off. A condition that loses its value inside the step that is taken is
///    a gap ([`locate::lost`]), and so is one that could not be proved over it and was only looked at in places ([`locate::Found::gaps`]).
///    It is halved and tried again also if something that is sent changes too much in it (`sends::too_much`), or if somebody who is heard or
///    hears goes too far in it (`sends::too_far`), but not below the floor of number 5.
/// 4. `pace.step_ms` afterwards: the longest length whose error was good, times at most 8 (`good*more`), and not over `step_ms` before if that error
///    left no room to grow; at most twice the length if a signal made the step short. A step cut by `limit`, a date or a condition does not make the next one short.
/// 5. More than [`BUDGET`] steps in one day: no step below 1 s, and the gap `needs more than 200000 steps in a day; held at 1 s`. That floor yields to
///    `limit` and to dates. What cannot be stepped in 1 s stays for that second.
/// 6. Whatever step comes out, an event too, is looked at once more before it is given out (`guard`): every number is finite, no store is beyond
///    its limits, the books close, and no condition is at the end another than the search says. If not, the step is taken back whole and tried again
///    at half its length; if it is the shortest, or an event, that is an error with the name of the place ([`LawsError::Fault`]).
///
/// Errors: what the ledger cannot hold even in the shortest step or in an event, and a reaction whose masses do not balance to the grain ([`post::post`]).
/// An account of the outside that is too full does not shorten a step, because other islands book on it too; it is an error when the step is
/// taken (`World::take_step`).
pub fn advance(
    ctx: &Ctx<'_>,
    island: usize,
    mut pace: Pace,
    memory: &[Memory],
    limit: Option<Ms>,
) -> Result<Ahead> {
    let mut most = None;
    let (mut steps, mut calls) = (0, 0);
    loop {
        let mut made = work_out(ctx, island, pace, memory, limit, most)?;
        #[cfg(test)]
        guard::by_hand::spoil(&mut made);
        let Some(fault) = guard::look(ctx, &made)? else {
            made.step.steps += steps;
            made.step.calls += calls;
            return Ok(made.step);
        };
        if made.length_ms <= made.shortest_ms {
            return Err(fault.at(pace.at_ms));
        }
        most = Some(made.length_ms / 2);
        // The work was done all the same, and it counts for the budget.
        steps += made.step.steps;
        calls += made.step.calls;
        (pace.day, pace.steps) = (made.step.pace.day, made.step.pace.steps);
    }
}

/// [`advance`] without the last look. `most`: a longer step was taken back by it.
fn work_out(
    ctx: &Ctx<'_>,
    island: usize,
    pace: Pace,
    memory: &[Memory],
    limit: Option<Ms>,
    most: Option<Ms>,
) -> Result<Made> {
    let binding = ctx.binding;
    let isl = binding.islands.get(island);
    let isl = isl.ok_or_else(|| LawsError::why(format!("no island number {island}")))?;
    let now = pace.at_ms;
    let start: Vec<f64> = isl.slots.iter().map(|s| ctx.stores.value(*s)).collect();
    let point = Point {
        ctx,
        values: &start,
        at_ms: now,
    };
    let mut stack = Vec::new();
    let mut before = Vec::with_capacity(isl.laws.len());
    let mut laws = Vec::with_capacity(isl.laws.len());
    for l in &isl.laws {
        let law = binding.law(*l);
        let law = law.ok_or_else(|| LawsError::why(format!("no law number {l}")))?;
        before.push(flags(&point, law, &mut stack));
        laws.push((*l, law, memory.get(*l).copied().unwrap_or_default()));
    }
    let mut out = Ahead {
        island,
        pace,
        values: start.clone(),
        moved: Vec::new(),
        fired: None,
        pulses: Vec::new(),
        armed: Vec::new(),
        gaps: Vec::new(),
        steps: 0,
        calls: 0,
    };
    for (f, (l, law, memory)) in before.iter().zip(&laws) {
        if f.on {
            continue;
        }
        out.gaps.extend(f.gap.clone());
        if law.pulse == Pulse::Event && memory.spent {
            out.armed.push(*l);
        }
    }

    let mut again = false;
    for (f, (l, law, memory)) in before.iter().zip(&laws).filter(|(f, _)| f.on) {
        let happened = memory.fired_ms == Some(now);
        let due = match law.pulse {
            Pulse::Running => false,
            Pulse::Event => !memory.spent,
            Pulse::Dated { every_ms, first_ms } => {
                let since = now.saturating_sub(first_ms);
                since >= 0 && since.checked_rem(every_ms) == Some(0) && !happened
            }
        };
        if due && happened {
            again = true;
        } else if due {
            let step = fire(ctx, isl, &point, (*l, *law), f, out)?;
            return Ok(Made::at_once(start, step));
        }
    }

    // How long the first try is.
    let day = math::div_floor(now, DAY_MS);
    let mut count = if pace.day == day { pace.steps } else { 0 };
    let mut floor = 1;
    if count > BUDGET {
        floor = FLOOR_MS;
        out.gaps.push(GapNote {
            at: name(isl),
            sort: "budget".to_string(),
            text: format!("needs more than {BUDGET} steps in a day; held at 1 s"),
        });
    }
    let mut length = pace.step_ms.max(floor).min(LONGEST_MS);
    length = length.min(isl.longest_ms.unwrap_or(LONGEST_MS)).max(1);
    for (_, law, _) in &laws {
        if let Pulse::Dated { every_ms, first_ms } = law.pulse {
            length = length.min(next_date(now, every_ms, first_ms).unwrap_or(LONGEST_MS));
        }
    }
    if let Some(limit) = limit {
        length = length.min(limit.saturating_sub(now));
    }
    if length <= 0 {
        return Ok(Made::at_once(start, out));
    }
    if let Some(most) = most {
        length = length.min(most.max(floor));
    }
    if again {
        length = 1;
    }

    let acting: Vec<(usize, &Flags)> = before
        .iter()
        .zip(&laws)
        .filter(|(f, (_, law, _))| f.on && law.pulse == Pulse::Running && !law.flows.is_empty())
        .map(|(f, (l, _, _))| (*l, f))
        .collect();
    let mut good = Good {
        refused: most.is_some(),
        ..Good::default()
    };
    loop {
        out.steps += 1;
        count = count.saturating_add(1);
        let span = Span {
            start: &start,
            start_ms: now,
            length_ms: length,
            last: length <= floor,
            rough: false,
        };
        let done = match attempt(ctx, island, isl, &acting, span, &mut out.calls)? {
            Tried::Done(done) => done,
            Tried::Shorter(shorter) => {
                good = Good {
                    refused: true,
                    told: good.told,
                    ..Good::default()
                };
                length = shorter.min(length - 1).max(floor);
                continue;
            }
        };
        good.note(length, done.error);
        let course = Course {
            ctx,
            island,
            start_ms: now,
            length_ms: length,
            start: &start,
            end: &done.values,
            first: &done.first,
        };
        if length > floor && (sends::too_far(&course) || sends::too_much(&course, &before)) {
            // Not what the solver could do, but it holds from now on: else each step would first try a longer one than the last.
            good = Good {
                refused: true,
                told: true,
                ..Good::default()
            };
            length = (length / 2).max(floor);
            continue;
        }
        let found = locate::locate(&course, &before);
        if found.end_ms < length && length > floor {
            length = found.end_ms.max(floor);
            continue;
        }
        out.armed.extend(found.armed);
        out.armed.sort_unstable();
        out.armed.dedup();
        out.gaps.extend(done.gaps);
        out.gaps.extend(found.gaps);
        out.gaps.extend(locate::lost(&course));
        out.values = done.values;
        out.moved = done.moved;
        out.pace = Pace {
            at_ms: now.saturating_add(length),
            step_ms: good.next(pace.step_ms),
            day,
            steps: count,
        };
        let searched = (found.end_ms >= length).then_some(Searched {
            before,
            changed: found.changed,
        });
        return Ok(Made {
            start,
            step: out,
            length_ms: length,
            shortest_ms: floor,
            searched,
        });
    }
}

fn name(isl: &Island) -> String {
    isl.nodes.first().cloned().unwrap_or_default()
}

/// ms from `now` to the next date after it.
fn next_date(now: Ms, every_ms: Ms, first_ms: Ms) -> Option<Ms> {
    let since = now.saturating_sub(first_ms);
    if since < 0 {
        return Some(since.saturating_neg());
    }
    Some(every_ms - since.checked_rem(every_ms)?)
}

/// The longest length in this step whose error was good, and what it says about the next step.
#[derive(Copy, Clone, Debug, Default)]
struct Good {
    length: Ms,
    /// How much longer a step might be.
    more: f64,
    /// A longer one was tried and was not good.
    refused: bool,
    /// Something that is sent, or a way, changed too much in a longer one.
    told: bool,
}

impl Good {
    fn note(&mut self, length: Ms, error: f64) {
        if length > self.length {
            let most = if self.told { GROWTH_WHILE_TOLD } else { GROWTH };
            self.length = length;
            self.more = (0.8 / math::sqrt(error.max(1e-9))).min(most);
        }
    }
    fn next(self, before: Ms) -> Ms {
        let grown = (self.length as f64 * self.more) as Ms;
        // Cut by a date, an input or a condition: that says nothing against the length before.
        let next = if self.more >= 1.0 && !self.refused {
            grown.max(before)
        } else {
            grown
        };
        next.clamp(1, LONGEST_MS)
    }
}

/// A step that may be taken if no condition changes in it.
struct Done {
    values: Vec<f64>,
    moved: Vec<(SlotId, Grains)>,
    first: Vec<f64>,
    gaps: Vec<GapNote>,
    error: f64,
}

enum Tried {
    Done(Done),
    /// Try this length, ms.
    Shorter(Ms),
}

fn attempt(
    ctx: &Ctx<'_>,
    island: usize,
    isl: &Island,
    acting: &[(usize, &Flags)],
    span: Span<'_>,
    calls: &mut u64,
) -> Result<Tried> {
    let resting = |gaps, error| {
        Tried::Done(Done {
            values: span.start.to_vec(),
            moved: Vec::new(),
            first: vec![0.0; span.start.len()],
            gaps,
            error,
        })
    };
    if acting.is_empty() {
        return Ok(resting(Vec::new(), 0.0));
    }
    // An error of 1 lets the next step not grow.
    let stuck = || {
        let gap = GapNote {
            at: name(isl),
            sort: STUCK.to_string(),
            text: "cannot be stepped".to_string(),
        };
        resting(vec![gap], 1.0)
    };
    let length = span.length_ms;
    let Some(mut trial) = solve::solve(ctx, island, acting, span, calls) else {
        return Ok(match span.last {
            true => stuck(),
            false => Tried::Shorter(length / 8),
        });
    };
    if trial.error > 1.0 && !span.last {
        let share = (0.8 / math::sqrt(trial.error)).max(0.1);
        return Ok(Tried::Shorter((length as f64 * share) as Ms));
    }
    let laws: Vec<usize> = acting.iter().map(|(l, _)| *l).collect();
    let length_s = seconds(length);
    let manner = match trial.balanced {
        true => Manner::Kept { length_s },
        false => Manner::Running { length_s },
    };
    let mut posted = match post::post(ctx, island, &laws, &trial.amounts, span.start, manner) {
        // What comes in a shorter step may still fit the ledger.
        Err(LawsError::Ledger { .. }) if !span.last => return Ok(Tried::Shorter(length / 2)),
        posted => posted?,
    };
    if posted.swept {
        // What is swept up goes without the time to pay for it: the last film of water would take the heat of its drying at once.
        let manner = Manner::Kept { length_s };
        let kept = post::post(ctx, island, &laws, &trial.amounts, span.start, manner)?;
        if chills(ctx, isl, &kept.values, &posted.values) {
            posted = kept;
        }
    }
    if posted.ran_dry && !span.last {
        return Ok(Tried::Shorter(length / 4));
    }
    if !frozen(ctx, isl, &posted.values).is_empty() {
        if !span.last {
            return Ok(Tried::Shorter(length / 2));
        }
        // Most of what a node holds goes in this step, and heat and stuff do not fit each other any more. To stand still would not help:
        // the next step would begin at the same place.
        let rough = Span {
            rough: true,
            ..span
        };
        let Some(again) = solve::solve(ctx, island, acting, rough, calls) else {
            return Ok(stuck());
        };
        trial = again;
        posted = post::post(
            ctx,
            island,
            &laws,
            &trial.amounts,
            span.start,
            Manner::Rough { length_s },
        )?;
        if posted.moved.is_empty() || !frozen(ctx, isl, &posted.values).is_empty() {
            return Ok(stuck());
        }
    }
    let mut gaps = trial.gaps;
    gaps.extend(posted.gaps);
    Ok(Tried::Done(Done {
        values: posted.values,
        moved: posted.moved,
        first: trial.first,
        gaps,
        error: trial.error,
    }))
}

/// Is a node that holds something in both cases warmer or colder in the other one by more than is allowed?
fn chills(ctx: &Ctx<'_>, isl: &Island, one: &[f64], other: &[f64]) -> bool {
    isl.warmth.iter().any(|w| {
        let both = temperature(ctx, one, w).zip(temperature(ctx, other, w));
        both.is_some_and(|(a, b)| !((a - b).abs() <= solve::allowed_heat(a, ctx.tol)))
    })
}

/// The heat of the nodes that hold something and are not above 0 K.
fn frozen(ctx: &Ctx<'_>, isl: &Island, values: &[f64]) -> Vec<SlotId> {
    let cold = |w: &&Warmth| temperature(ctx, values, w).is_some_and(|t| !(t > 0.0));
    let nodes = isl.warmth.iter().filter(cold);
    nodes.map(|w| w.heat).collect()
}

/// What an event does at this instant: the amounts of its flows, and what it sends. Both from the stores before it.
fn deeds(
    point: &Point<'_>,
    law: &Bound,
    flags: &Flags,
) -> std::result::Result<(Vec<f64>, Vec<Pulsed>), Rest> {
    let mut stack = Vec::new();
    let amounts = rates(point, law, flags, &mut stack)?;
    let mut pulses = Vec::with_capacity(law.sends.len());
    for (send, row) in law.sends.iter().enumerate() {
        let sent = sends::sent(point, law, row, flags, &mut stack)?;
        pulses.push(Pulsed { send, sent });
    }
    Ok((amounts, pulses))
}

/// Why an event is not done that takes more than there is, or that would bring a state beyond a limit. It is never cut at the limit.
fn too_much_asked(point: &Point<'_>, law: &Bound, amounts: &[f64], short: &[SlotId]) -> String {
    let rows = short
        .iter()
        .filter_map(|s| Some((*s, point.ctx.stores.row(*s)?)));
    let (states, stores): (Vec<_>, Vec<_>) = rows.partition(|(_, r)| r.sort == Sort::State);
    let mut all = Vec::new();
    if !stores.is_empty() {
        let names: Vec<&str> = stores.iter().map(|(_, r)| r.name.as_str()).collect();
        all.push(format!("too little of {}", names.join(", ")));
    }
    all.extend(states.into_iter().map(|(slot, row)| {
        let flows = law.flows.iter().zip(amounts);
        let by = flows.filter(|(f, _)| matches!(f.what, What::State { slot: s, .. } if s == slot));
        let is = level(point.ctx, point.values, slot);
        beyond(row, by.fold(is, |sum, (_, a)| sum + a))
    }));
    all.join("; ")
}

/// The limit that a state would pass if it came to `would`.
fn beyond(row: &StoreRow, would: f64) -> String {
    let above = row.hi.filter(|hi| would > *hi);
    let below = row.lo.filter(|lo| would < *lo);
    let (side, limit) = match (above, below) {
        (Some(hi), _) => ("above its max", hi),
        (None, Some(lo)) => ("below its min", lo),
        // Something else than a row of the kind `state` changes it.
        (None, None) => return format!("{} would pass its min or max", row.name),
    };
    let short = (g(would, 6), g(limit, 6));
    let (would, limit) = if short.0 == short.1 {
        (g(would, 17), g(limit, 17))
    } else {
        short
    };
    format!("{} would be {would}, {side} {limit}", row.name)
}

/// An event happens (`fire`): wholly, or not at all with a gap that says why. What it sends belongs to it: if a value of that has no number,
/// nothing is done.
fn fire(
    ctx: &Ctx<'_>,
    isl: &Island,
    point: &Point<'_>,
    (l, law): (usize, &Bound),
    flags: &Flags,
    mut out: Ahead,
) -> Result<Ahead> {
    let not_done = |why: String| GapNote {
        at: law.key.clone(),
        sort: "not done".to_string(),
        text: format!("not done: {why}"),
    };
    out.calls += 1;
    let mut done = false;
    match deeds(point, law, flags) {
        Err(Rest::Gap(gap)) => out.gaps.push(gap),
        Err(Rest::Empty) => {
            let why = "it reads the temperature of something empty";
            out.gaps.push(not_done(why.to_string()));
        }
        Ok((amounts, pulses)) => {
            let posted = post::post(
                ctx,
                out.island,
                &[l],
                std::slice::from_ref(&amounts),
                point.values,
                Manner::Event,
            )?;
            let Posted {
                values,
                moved,
                mut short,
                gaps,
                ..
            } = posted;
            let sound = gaps.is_empty();
            out.gaps.extend(gaps);
            if sound && short.is_empty() {
                short = frozen(ctx, isl, &values);
            }
            if !short.is_empty() {
                let why = too_much_asked(point, law, &amounts, &short);
                out.gaps.push(not_done(why));
            } else if sound {
                done = true;
                out.values = values;
                out.moved = moved;
                out.pulses = pulses;
            }
        }
    }
    out.fired = Some(Fired { law: l, done });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, Sources, World};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn an_event_beyond_a_limit_is_not_done_and_names_the_limit_and_the_value() {
        let event = |id: &str, does: serde_json::Value| json!({"id": id, "on": ["a"], "event": true, "do": does});
        let mut book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "high": ["1", "a number with a max"], "low": ["1", "a number with a min"],
                "close": ["1", "a number close to its max"], "held": ["J", "what is stored"]
            },
            "laws": [
                event("m1", json!([{"state": "a.high", "by": "1"}])),
                event("m2", json!([{"state": "a.low", "by": "-2"}])),
                event("m3", json!([
                    {"state": "a.high", "by": "0.75"}, {"state": "a.high", "by": "0.5"},
                    {"energy": "7 J", "from": "a.held", "to": "w"}
                ])),
                event("m4", json!([{"state": "a.close", "by": "1e-9"}])),
                // One that is to end at the limit says so.
                event("m5", json!([{"state": "a.low", "by": "-a.low"}]))
            ]
        });
        book["laws"][2]["outside"] = json!("made up");
        let thing = json!({"nodes": {"a": {
            "energy": {"held": "5 J"},
            "state": {
                "high": {"value": "0.5", "min": "0", "max": "1"}, "low": {"value": "0.5", "min": "0"},
                "close": {"value": "1", "max": "1"}
            }
        }}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &json!({ "t": thing }).to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        w.run_to(1000).unwrap();
        let told: Vec<(&str, &str)> = w
            .gaps()
            .map(|g| (g.note.at.as_str(), g.note.text.as_str()))
            .collect();
        assert_eq!(
            told,
            [
                ("m1@t.a", "not done: t.a.high would be 1.5, above its max 1"),
                ("m2@t.a", "not done: t.a.low would be -1.5, below its min 0"),
                (
                    "m3@t.a",
                    "not done: too little of t.a.E.held; t.a.high would be 1.75, above its max 1"
                ),
                (
                    "m4@t.a",
                    "not done: t.a.close would be 1.0000000010000001, above its max 1"
                ),
            ]
        );
        let get = |word: &str| w.get("t.a", word).unwrap().unwrap().value;
        assert_eq!((get("high"), get("low"), get("held")), (0.5, 0.0, 5.0));
    }

    #[test]
    fn dates_lie_at_whole_multiples_after_the_first() {
        assert_eq!(next_date(0, 10, 25), Some(25));
        assert_eq!(next_date(25, 10, 25), Some(10));
        assert_eq!(next_date(31, 10, 25), Some(4));
        assert_eq!(next_date(31, 0, 25), None);
    }

    #[test]
    fn a_step_that_was_too_long_for_what_is_sent_grows_slowly() {
        let mut told = Good {
            refused: true,
            told: true,
            ..Good::default()
        };
        told.note(512, 0.0);
        assert_eq!(told.next(1 << 20), 1024);
    }

    #[test]
    fn only_an_error_makes_the_next_step_short() {
        let mut cut = Good::default();
        cut.note(5, 1e-3);
        assert_eq!(cut.next(100_000), 100_000);
        cut.note(50_000, 1e-3);
        assert_eq!(cut.next(100_000), 400_000);
        let mut close = Good::default();
        close.note(1000, 1.0);
        assert_eq!(close.next(1000), 800);
        let mut refused = Good {
            refused: true,
            ..Good::default()
        };
        refused.note(10, 1e-3);
        assert_eq!(refused.next(100_000), 80);
    }
}
