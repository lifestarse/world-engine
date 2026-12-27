//! What a rate that reads a clock does between the first and the last ms of a step.
use super::super::super::bind::Flow;
use super::super::super::Ms;
use super::super::eval::{gauge, seconds, OnSide, Point};
use super::super::stretch::Course;
use super::super::Ctx;
use crate::expr::code::{Code, Op};
use crate::expr::line::Val;
use crate::expr::run::{run, Arith, Env};

/// Pieces into which a step is cut at most to find what a rate does between its ends.
const PIECES: usize = 200;

pub(super) fn reads_clock(ctx: &Ctx<'_>, flow: &Flow) -> bool {
    let clock = |op: &Op| matches!(op, Op::Slot(n) if gauge(ctx, *n).is_ok_and(|g| g.is_clock()));
    flow.rate.ops().iter().any(clock)
}

/// The sides that are left for the next flow of a law when this rate has taken its own. None: it has no value at the start.
pub(super) fn sides_after<'a>(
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
pub(super) struct Between {
    /// Its amount over the step less that of the straight way between its values at both ends.
    pub(super) missed: f64,
    /// So far may the true amount lie from that.
    pub(super) off: f64,
    /// False: it has no bound, and `off` comes from the places that were looked at.
    pub(super) sure: bool,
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
pub(super) fn between(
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
