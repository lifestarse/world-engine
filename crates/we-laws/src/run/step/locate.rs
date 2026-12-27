//! The first ms inside a step at which a condition is not what it was (`prove`, `first`, `locate` of kernel.py).
use super::super::bind::{Bound, Gate, Leaf, Pulse};
use super::super::gauge::Reader;
use super::super::store::SlotId;
use super::super::Ms;
use super::eval::{capacity, flags, gauge, level, rates, reach, seat, seconds, Flags, Point};
use super::solve::allowed;
use super::stretch::{Course, Stretch};
use crate::expr::line::Val;
use crate::expr::run::{run, Env, Stop};
use std::cell::Cell;
use std::collections::BTreeMap;

/// Halvings before the rest is only looked at in places.
const HALVINGS_EVENT: u32 = 160;
const HALVINGS_ROW: u32 = 120;
/// Those places.
const PLACES: Ms = 16;
/// Changes of a running row that may be passed over in one step.
const CHANGES: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Where the step must end: ms after its start; its full length if nothing changes.
    pub end_ms: Ms,
    /// Events whose condition ended up to there (places in the binding).
    pub armed: Vec<usize>,
}

/// Looks through all laws of the island. `before` holds the conditions at the start, by place in [`super::super::bind::Island::laws`].
///
/// * It is **proved** on lines that nothing changes over a stretch ([`Course::stretch`]); if it cannot be, the stretch is halved, the earlier half
///   first, down to 1 ms. After 160 halvings for an event and 120 for a running row the rest is looked at in 16 places instead.
/// * An event whose condition holds at the start must first cease to hold (then it is armed), and is looked for from there on. An event
///   ends the step at the ms at which it becomes true. Dated rows are not looked for: the step ends at their dates anyway.
/// * A running row ends the step only if to ignore the change would matter: the amount that would be wrong, over all its changes in the step, is more
///   than what the error of a store may be ([`super::solve::allowed`]; for heat 0.3 K x tol x capacity). After 40 changes the step ends in any case.
/// * A law that reads nothing which moves is skipped.
pub fn locate(course: &Course<'_>, before: &[Flags]) -> Found {
    let mut found = Found {
        end_ms: course.length_ms,
        armed: Vec::new(),
    };
    let binding = course.ctx.binding;
    let Some(island) = binding.islands.get(course.island) else {
        return found;
    };
    let mut look = Look {
        course,
        places: BTreeMap::new(),
        numbers: Vec::new(),
        lines: Vec::new(),
    };
    let laws: Vec<(usize, &Bound, &Flags)> = island
        .laws
        .iter()
        .zip(before)
        .filter_map(|(l, f)| Some((*l, binding.laws.get(*l)?, f)))
        .filter(|(_, law, _)| !(law.leaves.is_empty() && law.eats.is_empty()))
        .filter(|(_, law, _)| moves(course, law))
        .collect();
    // The place of an event and the ms at which its condition ended.
    let mut ended = Vec::new();
    for (l, law, was) in laws.iter().filter(|(_, law, _)| law.pulse == Pulse::Event) {
        let mut from = 0;
        if was.on {
            let on = Told::event(true);
            let Some(end) = look.first(law, &on, 0, found.end_ms) else {
                continue;
            };
            ended.push((*l, end));
            if end >= found.end_ms {
                continue;
            }
            from = end;
        }
        if let Some(m) = look.first(law, &Told::event(false), from, found.end_ms) {
            found.end_ms = found.end_ms.min(m);
        }
    }
    for (_, law, was) in laws
        .iter()
        .filter(|(_, law, _)| law.pulse == Pulse::Running)
    {
        found.end_ms = look.running(law, was, found.end_ms);
    }
    ended.retain(|(_, m)| *m <= found.end_ms);
    found.armed = ended.into_iter().map(|(l, _)| l).collect();
    found
}

/// Does anything that the law reads change in the step?
fn moves(course: &Course<'_>, law: &Bound) -> bool {
    let changes = |s: &SlotId| {
        let Some(p) = seat(course.ctx, *s).map(|seat| seat.place) else {
            return false;
        };
        let rate = course.first.get(p).copied().unwrap_or(0.0);
        course.start.get(p) != course.end.get(p) || rate != 0.0
    };
    law.reads_time || law.reads.iter().any(changes)
}

/// What is looked at of a law: does it act, and which side of each `if` counts. Of an event only the first.
#[derive(Clone, Debug, PartialEq)]
struct Told {
    on: bool,
    ifs: Vec<bool>,
}

impl Told {
    fn event(on: bool) -> Told {
        Told {
            on,
            ifs: Vec::new(),
        }
    }
    fn of(law: &Bound, f: Flags) -> Told {
        match law.pulse {
            Pulse::Running => Told {
                on: f.on,
                ifs: f.ifs,
            },
            Pulse::Event | Pulse::Dated { .. } => Told::event(f.on),
        }
    }
}

/// A condition over a stretch.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Sure {
    Yes,
    No,
    /// It changes, or it cannot be told.
    Open,
}

impl Sure {
    fn of(yes: bool, no: bool) -> Sure {
        match (yes, no) {
            (true, _) => Sure::Yes,
            (false, true) => Sure::No,
            (false, false) => Sure::Open,
        }
    }
    fn told(self) -> Option<bool> {
        match self {
            Sure::Yes => Some(true),
            Sure::No => Some(false),
            Sure::Open => None,
        }
    }
}

/// [`super::eval::gate`] with a third value.
fn sure_gate(g: &Gate, leaves: &[Sure]) -> Sure {
    match g {
        Gate::Fixed(b) => Sure::of(*b, !*b),
        Gate::Leaf(i) => leaves.get(*i).copied().unwrap_or(Sure::Open),
        Gate::And(v) => {
            let all: Vec<Sure> = v.iter().map(|g| sure_gate(g, leaves)).collect();
            Sure::of(all.iter().all(|s| *s == Sure::Yes), all.contains(&Sure::No))
        }
        Gate::Or(v) => {
            let all: Vec<Sure> = v.iter().map(|g| sure_gate(g, leaves)).collect();
            Sure::of(all.contains(&Sure::Yes), all.iter().all(|s| *s == Sure::No))
        }
    }
}

/// Is a leaf true for every margin from `lo` to `hi`, or for none?
fn sure_leaf(leaf: &Leaf, lo: f64, hi: f64) -> Sure {
    match (leaf.below, leaf.strict) {
        (true, true) => Sure::of(hi < 0.0, lo >= 0.0),
        (true, false) => Sure::of(hi <= 0.0, lo > 0.0),
        (false, true) => Sure::of(lo > 0.0, hi <= 0.0),
        (false, false) => Sure::of(lo >= 0.0, hi < 0.0),
    }
}

fn ends(v: Val) -> (f64, f64) {
    match v {
        Val::Still(x) => (x, x),
        Val::Line(l) => (l.lo(), l.hi()),
    }
}

/// A stretch that notes whether anything that was read moves.
struct Watched<'a> {
    stretch: Stretch<'a>,
    moved: Cell<bool>,
}

impl Watched<'_> {
    fn noted(&self, v: Result<Val, Stop>) -> Result<Val, Stop> {
        if !matches!(v, Ok(Val::Still(_))) {
            self.moved.set(true);
        }
        v
    }
}

impl Reader<Val> for Watched<'_> {
    fn level(&self, s: SlotId) -> Result<Val, Stop> {
        self.noted(self.stretch.level(s))
    }
    fn since(&self, born_ms: Ms) -> Result<Val, Stop> {
        self.noted(self.stretch.since(born_ms))
    }
    fn phase(&self, length_ms: Ms) -> Result<Val, Stop> {
        self.noted(self.stretch.phase(length_ms))
    }
}

impl Env<Val> for Watched<'_> {
    fn slot(&self, n: u32) -> Result<Val, Stop> {
        gauge(self.stretch.course.ctx, n)?.read::<Val, _>(self)
    }
}

/// The search in one step.
struct Look<'a> {
    course: &'a Course<'a>,
    /// The stores at the ms that were looked at.
    places: BTreeMap<Ms, Vec<f64>>,
    numbers: Vec<f64>,
    lines: Vec<Val>,
}

impl Look<'_> {
    fn flags(&mut self, law: &Bound, ms: Ms) -> Flags {
        let course = self.course;
        let values = self.places.entry(ms).or_insert_with(|| course.at(ms));
        let point = Point {
            ctx: course.ctx,
            values,
            at_ms: course.start_ms.saturating_add(ms),
        };
        flags(&point, law, &mut self.numbers)
    }

    /// None: the law cannot be worked out there.
    fn rates(&mut self, law: &Bound, leaves: &[bool], ms: Ms) -> Option<Vec<f64>> {
        let course = self.course;
        let values = self.places.entry(ms).or_insert_with(|| course.at(ms));
        let point = Point {
            ctx: course.ctx,
            values,
            at_ms: course.start_ms.saturating_add(ms),
        };
        rates(&point, law, leaves, &mut self.numbers).ok()
    }

    fn differs(&mut self, law: &Bound, base: &Told, ms: Ms) -> bool {
        Told::of(law, self.flags(law, ms)) != *base
    }

    /// What the conditions are over the whole stretch. None: it is not proved.
    fn prove(&mut self, law: &Bound, from: Ms, to: Ms) -> Option<Told> {
        let course = self.course;
        let stretch = course.stretch(from, to);
        let mut leaves = Vec::with_capacity(law.leaves.len());
        for leaf in &law.leaves {
            let env = Watched {
                stretch,
                moved: Cell::new(false),
            };
            let lib = &course.ctx.book.library;
            leaves.push(match run(lib, &leaf.margin, &env, &[], &mut self.lines) {
                Ok(v) => {
                    let (lo, hi) = ends(v);
                    sure_leaf(leaf, lo, hi)
                }
                // Where all stands still, what cannot be worked out now cannot be at any other ms.
                Err(_) if !env.moved.get() => Sure::No,
                Err(_) => Sure::Open,
            });
        }
        let mut on = sure_gate(&law.when, &leaves).told()?;
        for s in &law.eats {
            if on {
                let (lo, hi) = ends(stretch.level(*s).ok()?);
                on = Sure::of(lo > 0.0, hi <= 0.0).told()?;
            }
        }
        if law.pulse != Pulse::Running {
            return Some(Told::event(on));
        }
        let ifs = law.ifs.iter().map(|g| sure_gate(g, &leaves).told());
        Some(Told {
            on,
            ifs: ifs.collect::<Option<_>>()?,
        })
    }

    /// The first ms after `from`, up to `to`, at which the conditions are not `base`.
    fn first(&mut self, law: &Bound, base: &Told, from: Ms, to: Ms) -> Option<Ms> {
        let most = match law.pulse {
            Pulse::Running => HALVINGS_ROW,
            Pulse::Event | Pulse::Dated { .. } => HALVINGS_EVENT,
        };
        let mut todo = vec![(from, to)];
        let mut looked = 0;
        while let Some((a, b)) = todo.pop() {
            looked += 1;
            if looked > most {
                let end = todo.first().map_or(b, |(_, end)| *end);
                return self.by_places(law, base, a, end);
            }
            if let Some(told) = self.prove(law, a, b) {
                if told == *base {
                    continue;
                }
                if looked == 1 {
                    let soon = a.saturating_add(1).min(b);
                    if self.differs(law, base, soon) {
                        return Some(soon);
                    }
                }
            }
            if b - a <= 1 {
                if self.differs(law, base, b) {
                    return Some(b);
                }
                continue;
            }
            let middle = a + (b - a) / 2;
            todo.push((middle, b));
            todo.push((a, middle));
        }
        None
    }

    /// Too tangled to prove: looks at a few places of what is left, and then for the change before the first that differs.
    fn by_places(&mut self, law: &Bound, base: &Told, from: Ms, to: Ms) -> Option<Ms> {
        let mut same = from;
        for i in 1..=PLACES {
            let m = from + ((to - from) * i / PLACES).max(1);
            if m > to {
                break;
            }
            if !self.differs(law, base, m) {
                same = m;
                continue;
            }
            let mut other = m;
            while other - same > 1 {
                let middle = same + (other - same) / 2;
                if self.differs(law, base, middle) {
                    other = middle;
                } else {
                    same = middle;
                }
            }
            return Some(other);
        }
        None
    }

    /// Where the step must end because of a running row, at most `end`.
    fn running(&mut self, law: &Bound, was: &Flags, end: Ms) -> Ms {
        let base = Told::of(law, was.clone());
        let mut now = base.clone();
        let (mut from, mut wrong) = (0, 0.0);
        for _ in 0..CHANGES {
            let next = self.first(law, &now, from, end);
            if from > 0 && now != base {
                wrong += self.wrong(law, was, now.ifs != base.ifs, from, next.unwrap_or(end));
                if wrong > 1.0 {
                    return from;
                }
            }
            match next {
                Some(m) if m < end => {
                    now = Told::of(law, self.flags(law, m));
                    from = m;
                }
                _ => return end,
            }
        }
        from
    }

    /// The largest amount that is wrong between two ms if the step takes no notice of a change, as a share of what is allowed. `turned`: an `if` has
    /// changed sides, so the step took the way between its rates at both ends and not the rates of this side.
    fn wrong(&mut self, law: &Bound, was: &Flags, turned: bool, from: Ms, to: Ms) -> f64 {
        let length = self.course.length_ms;
        // What the step took: nothing, if the law did not act at its start or could not be worked out there.
        let start = match was.on {
            true => self.rates(law, &was.leaves, 0),
            false => None,
        };
        let last = self.rates(law, &was.leaves, length);
        let last = last.or_else(|| start.clone());
        let mut worst: f64 = 0.0;
        for p in [from, from + (to - from) / 2, to] {
            let here = self.flags(law, p);
            let right = match here.on {
                true => self.rates(law, &here.leaves, p),
                false => None,
            };
            let taken = match (&start, &last) {
                (Some(a), Some(b)) if turned => {
                    let x = p as f64 / length as f64;
                    Some(a.iter().zip(b).map(|(a, b)| a + (b - a) * x).collect())
                }
                (Some(_), _) => self.rates(law, &was.leaves, p),
                (None, _) => None,
            };
            let rate = |v: &Option<Vec<f64>>, i: usize| {
                let r = v.as_ref().and_then(|v| v.get(i).copied());
                r.unwrap_or(0.0)
            };
            for (i, f) in law.flows.iter().enumerate() {
                let off = (rate(&right, i) - rate(&taken, i)).abs() * seconds(to - from);
                reach(&f.what, |s, n| {
                    if let Some(most) = self.bound(s) {
                        worst = worst.max(off * n.abs() / most);
                    }
                });
            }
        }
        worst
    }

    /// The error that a store may have. None: it is fixed, nothing in it can be wrong.
    fn bound(&self, s: SlotId) -> Option<f64> {
        let (ctx, start) = (self.course.ctx, self.course.start);
        let row = ctx.stores.row(s).filter(|row| !row.fixed)?;
        let island = ctx.binding.islands.get(self.course.island)?;
        if let Some(w) = island.warmth.iter().find(|w| w.heat == s) {
            let c = capacity(ctx, start, w).max(1e-2 * w.capacity0);
            if c > 0.0 {
                return Some(0.3 * ctx.tol * c);
            }
        }
        Some(allowed(row, level(ctx, start, s), ctx.tol))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gate_is_sure_as_soon_as_one_leaf_settles_it() {
        let leaves = [Sure::Yes, Sure::No, Sure::Open];
        let of = |v: &[usize]| v.iter().map(|i| Gate::Leaf(*i)).collect::<Vec<_>>();
        let and = |v: &[usize]| sure_gate(&Gate::And(of(v)), &leaves);
        let or = |v: &[usize]| sure_gate(&Gate::Or(of(v)), &leaves);
        assert_eq!((and(&[1, 2]), or(&[0, 2])), (Sure::No, Sure::Yes));
        assert_eq!((and(&[0, 2]), or(&[1, 2])), (Sure::Open, Sure::Open));
        assert_eq!((and(&[0, 0]), or(&[1, 1])), (Sure::Yes, Sure::No));
        assert_eq!((and(&[]), or(&[])), (Sure::Yes, Sure::No));
    }
}
