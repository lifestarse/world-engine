//! The stores of an island over a part of a step (`Bend`, `bent`, `at` of kernel.py).
use super::super::gauge::Reader;
use super::super::store::SlotId;
use super::super::Ms;
use super::eval::{gauge, seat, seconds};
use super::Ctx;
use crate::expr::line::{Line, Val};
use crate::expr::run::{Env, Stop};
use we_core::math;

/// How far the rounding of a point and that of its band may lie apart, in units of f64::EPSILON of all numbers that take
/// part. Each side makes about ten rounded operations.
const ULPS: f64 = 32.0;
/// The same for results so small that f64 loses digits.
const TINY: f64 = 4.0 * f64::MIN_POSITIVE;

/// How the stores run from the start of a step to its end: straight, or as the curve that starts with its own rate
/// `first` and ends at `end`, where that rate is no wild guess (`bent`).
#[derive(Copy, Clone, Debug)]
pub struct Course<'a> {
    pub ctx: &'a Ctx<'a>,
    pub island: usize,
    pub start_ms: Ms,
    pub length_ms: Ms,
    pub start: &'a [f64],
    pub end: &'a [f64],
    /// The change over the whole step at the rate of its start (`k1` x dt); 0 for what does not move.
    pub first: &'a [f64],
}

/// The way of one store: `start + slope x + bend x^2`, x from 0 to 1.
#[derive(Copy, Clone, Debug)]
struct Way {
    start: f64,
    end: f64,
    slope: f64,
    bend: f64,
}

impl Way {
    fn stands_still(&self) -> bool {
        self.start == self.end && self.slope == 0.0
    }

    fn at(&self, ms: Ms, length_ms: Ms) -> f64 {
        if ms <= 0 || self.stands_still() {
            return self.start;
        }
        if ms >= length_ms {
            return self.end;
        }
        let x = ms as f64 / length_ms as f64;
        self.start + self.slope * x + self.bend * x * x
    }
}

impl Course<'_> {
    /// None: the island has no such place.
    fn way(&self, place: usize) -> Option<Way> {
        let island = self.ctx.binding.islands.get(self.island)?;
        let row = self.ctx.stores.row(*island.slots.get(place)?)?;
        let (start, end) = (*self.start.get(place)?, *self.end.get(place)?);
        let first = self.first.get(place).copied().unwrap_or(0.0);
        let change = end - start;
        let near = change != 0.0 && first.abs() <= 2.5 * change.abs();
        let small = 4.0 * row.scale + 4.0 * start.abs();
        let believed = near || (first * change <= 0.0 && first.abs() < small);
        let slope = if believed { first } else { change };
        Some(Way {
            start,
            end,
            slope,
            bend: change - slope,
        })
    }

    /// The values `ms` after the start. At 0 exactly `start`, at the end exactly `end`.
    pub fn at(&self, ms: Ms) -> Vec<f64> {
        (0..self.start.len())
            .map(|p| {
                self.way(p)
                    .map_or(f64::NAN, |way| way.at(ms, self.length_ms))
            })
            .collect()
    }
    /// The part from `from` to `to` ms after the start.
    pub fn stretch(&self, from: Ms, to: Ms) -> Stretch<'_> {
        Stretch {
            course: self,
            from,
            to,
        }
    }
}

/// Every store as a line with a band that holds all its values in the stretch, the rounding of [`Course::at`]
/// included. What stands still is `Val::Still` with the same bits.
#[derive(Copy, Clone, Debug)]
pub struct Stretch<'a> {
    pub course: &'a Course<'a>,
    pub from: Ms,
    pub to: Ms,
}

/// The line from `x` to `y`, both of them rounded once.
fn between(x: f64, y: f64) -> Val {
    let e = ULPS * f64::EPSILON * (x.abs() + y.abs());
    Val::Line(Line::new(x / 2.0 + y / 2.0, y / 2.0 - x / 2.0, e))
}

impl Reader<Val> for Stretch<'_> {
    fn level(&self, s: SlotId) -> Result<Val, Stop> {
        let missing = Stop::Math("reading a store that is not there");
        let course = self.course;
        let Some(seat) = seat(course.ctx, s) else {
            let x = course.ctx.stores.value(s);
            return if x.is_finite() {
                Ok(Val::Still(x))
            } else {
                Err(missing)
            };
        };
        if seat.island != course.island {
            return Err(Stop::Math("reading a store of another island"));
        }
        let way = course.way(seat.place).ok_or(missing)?;
        if way.stands_still() || self.from >= self.to {
            return Ok(Val::Still(way.at(self.from, course.length_ms)));
        }
        let length = course.length_ms as f64;
        let (a, b) = (self.from as f64 / length, self.to as f64 / length);
        let (middle, half) = ((a + b) / 2.0, (b - a) / 2.0);
        let size = way.start.abs() + way.end.abs() + way.slope.abs() + way.bend.abs();
        Ok(Val::Line(Line::new(
            way.start + way.slope * middle + way.bend * middle * middle,
            (way.slope + 2.0 * way.bend * middle) * half,
            way.bend.abs() * half * half + ULPS * f64::EPSILON * size + TINY,
        )))
    }
    fn since(&self, born_ms: Ms) -> Result<Val, Stop> {
        let age = self.course.start_ms.saturating_sub(born_ms);
        let first = seconds(age.saturating_add(self.from));
        let last = seconds(age.saturating_add(self.to));
        Ok(if self.from >= self.to {
            Val::Still(first)
        } else {
            between(first, last)
        })
    }
    fn phase(&self, length_ms: Ms) -> Result<Val, Stop> {
        if length_ms <= 0 {
            return Err(Stop::Math("a cycle without a length"));
        }
        let now = self.course.start_ms.saturating_add(self.from);
        let first = math::mod_floor(now, length_ms);
        let last = first.saturating_add(self.to.saturating_sub(self.from));
        let share = |ms: Ms| ms as f64 / length_ms as f64;
        Ok(if last <= first {
            Val::Still(share(first))
        } else if last < length_ms {
            between(share(first), share(last))
        } else {
            Val::Line(Line::new(0.5, 0.0, 0.5))
        })
    }
}

impl Env<Val> for Stretch<'_> {
    fn slot(&self, n: u32) -> Result<Val, Stop> {
        gauge(self.course.ctx, n)?.read::<Val, _>(self)
    }
}
