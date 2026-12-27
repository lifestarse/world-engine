//! The first ms inside a step at which a condition is not what it was (`prove`, `first`, `locate` of kernel.py).
use super::super::bind::{Bound, Gate, Leaf, Pulse};
use super::super::gauge::Reader;
use super::super::store::SlotId;
use super::super::Ms;
use super::eval::{capacity, flags, level, rates, reach, seat, seconds, Flags, Point};
use super::solve::allowed;
use super::stretch::Course;
use crate::expr::line::Val;
use crate::expr::run::{run, Stop};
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
///   first, down to 1 ms. A condition that has no value anywhere in a stretch (outside the range of a formula, say) is false there. After 160
///   halvings for an event and 120 for a running row the rest is looked at in 16 places instead.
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
    fn rates(&mut self, law: &Bound, start: &Flags, ms: Ms) -> Option<Vec<f64>> {
        let course = self.course;
        let values = self.places.entry(ms).or_insert_with(|| course.at(ms));
        let point = Point {
            ctx: course.ctx,
            values,
            at_ms: course.start_ms.saturating_add(ms),
        };
        rates(&point, law, start, &mut self.numbers).ok()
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
            let lib = &course.ctx.book.library;
            let margin = run(lib, &leaf.margin, &stretch, &[], &mut self.lines);
            leaves.push(match margin {
                Ok(v) => {
                    let (lo, hi) = ends(v);
                    sure_leaf(leaf, lo, hi)
                }
                Err(Stop::Unsure) => Sure::Open,
                // It has no value at any ms of the stretch, and [`flags`] counts such a leaf as false.
                Err(Stop::Range { .. } | Stop::Math(_)) => Sure::No,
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
                wrong += self.wrong(law, was, from, next.unwrap_or(end));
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

    /// The largest amount that is wrong between two ms if the step takes no notice of a change, as a share of what is allowed. The step
    /// took the rates with the conditions and the sides of every `if` as they were at its start.
    fn wrong(&mut self, law: &Bound, was: &Flags, from: Ms, to: Ms) -> f64 {
        // What the step took: nothing, if the law did not act at its start or could not be worked out there.
        let took = was.on && self.rates(law, was, 0).is_some();
        let mut worst: f64 = 0.0;
        for p in [from, from + (to - from) / 2, to] {
            let here = self.flags(law, p);
            let right = match here.on {
                true => self.rates(law, &here, p),
                false => None,
            };
            let taken = match took {
                true => self.rates(law, was, p),
                false => None,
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
    use super::super::super::bind::Binding;
    use super::super::super::place::Places;
    use super::super::super::store::Stores;
    use super::super::Ctx;
    use super::*;
    use crate::{check, Sources};
    use serde_json::json;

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

    /// x runs evenly from `from` to `to` in one step of 10 s. Where the step must end because of an event with the condition `when`, and
    /// what a look at every ms says. `t.sq` is the square of a number from 0 to 1.
    fn even_run(when: &str, from: f64, to: f64) -> (Ms, Option<Ms>) {
        let formula = json!([{
            "id": "t.sq", "science": "test", "title": "a square", "kind": "value", "status": "model", "expr": "a*a",
            "in": {"a": {"unit": "1", "desc": "a number", "min": 0.0, "max": 1.0}},
            "out": {"name": "y", "unit": "1"},
            "valid": "in this test",
            "source": [{"title": "made for this test", "year": 2026}],
            "examples": [{"in": {"a": 1.0}, "out": 1.0}],
            "used_for": "a test"
        }]);
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {"x": ["1", "a number"], "y": ["1", "another number"]},
            "laws": [{"id": "e", "on": ["a"], "event": true, "when": when, "do": [{"state": "a.y", "by": "1"}]}]
        });
        let state = json!({"x": from.to_string(), "y": "0"});
        let things = json!({"t": {"nodes": {"a": {"state": state}}}});
        let mut sources = Sources::default();
        for (name, v) in [("formulas", formula), ("book", book), ("things", things)] {
            sources.add(name, &v.to_string()).unwrap();
        }
        let c = check(&sources, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let book = c.book.unwrap();
        let (mut places, mut stores) = (Places::default(), Stores::default());
        places
            .add(&book, &mut stores, "t", &c.things["t"], 0)
            .unwrap();
        let binding = Binding::make(&book, &mut places, &mut stores).unwrap();
        let ctx = Ctx {
            book: &book,
            binding: &binding,
            stores: &stores,
            tol: 0.1,
        };
        let slots = &binding.islands[0].slots;
        let start: Vec<f64> = slots.iter().map(|s| stores.value(*s)).collect();
        let x = stores.find("t.a.x").unwrap();
        let x = slots.iter().position(|s| *s == x).unwrap();
        let (mut end, mut first) = (start.clone(), vec![0.0; start.len()]);
        (end[x], first[x]) = (to, to - from);
        let course = Course {
            ctx: &ctx,
            island: 0,
            start_ms: 0,
            length_ms: 10_000,
            start: &start,
            end: &end,
            first: &first,
        };
        let at = |ms: Ms| {
            let point = Point {
                ctx: &ctx,
                values: &course.at(ms),
                at_ms: ms,
            };
            flags(&point, &binding.laws[0], &mut Vec::new())
        };
        let before = at(0);
        assert!(!before.on);
        let found = locate(&course, &[before]);
        (found.end_ms, (1..=10_000).find(|ms| at(*ms).on))
    }

    #[test]
    fn a_short_window_is_found_behind_a_stretch_without_a_value() {
        // Each window is 50 ms long, and at the start of the step the condition has no value: outside the range of a formula, or the
        // root of a number below 0.
        let window = "t.sq(a=a.x)>0.36 and t.sq(a=a.x)<0.3844";
        for (when, from, to, about) in [
            (window, 3.0, -1.0, 5950),
            (window, -3.0, 1.0, 9000),
            ("sqrt(a.x)>0.6 and a.x<0.38", -3.0, 1.0, 8400),
        ] {
            let (got, want) = even_run(when, from, to);
            assert_eq!(Some(got), want, "{when}");
            assert!((about..=about + 2).contains(&got), "{when}: {got}");
        }
    }
}
