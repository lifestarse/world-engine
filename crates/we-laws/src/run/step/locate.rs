//! The first ms inside a step at which a condition is not what it was (`prove`, `first`, `locate` of kernel.py).
use super::super::bind::{Bound, Gate, Leaf, Pulse};
use super::super::gauge::{Reader, EMPTY};
use super::super::store::SlotId;
use super::super::world::GapNote;
use super::super::Ms;
use super::eval::{asks, capacity, flags, gate, level, rates, reach, seat, seconds, Flags, Point};
use super::sends;
use super::solve::allowed;
use super::stretch::{Course, Stretch};
use crate::expr::line::Val;
use crate::expr::run::{run, Stop};
use std::collections::BTreeMap;

/// Halvings before the rest is only looked at in places.
const HALVINGS_EVENT: u32 = 160;
const HALVINGS_ROW: u32 = 120;
/// Those places. So many ms or fewer are all looked at.
const PLACES: Ms = 16;
/// Changes of a running row that may be passed over in one step.
const CHANGES: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Where the step must end: ms after its start; its full length if nothing changes.
    pub end_ms: Ms,
    /// Events whose condition ended up to there (numbers in the binding).
    pub armed: Vec<usize>,
    /// The laws for which the search ran out of halvings and saw no change in its places. To be told only if the step is taken.
    pub gaps: Vec<GapNote>,
    /// The laws in whose conditions the search saw a change, by number in the binding, and what they are at the end of the step. None: they
    /// change at its last ms. All other laws that were searched are to the end what they were at the start. It says nothing if the step must end
    /// earlier.
    pub(super) changed: Vec<(usize, Option<Told>)>,
}

/// The gap of a law whose condition was not proved over a whole step.
fn unproved(law: &Bound) -> GapNote {
    GapNote {
        at: law.key.clone(),
        sort: "unbounded".to_string(),
        text: "its condition could not be proved over a whole step; the rest of the step was only looked at in places"
            .to_string(),
    }
}

/// Looks through all laws of the island. `before` holds the conditions at the start, by place in [`super::super::bind::Island::laws`].
///
/// * It is **proved** on lines that nothing changes over a stretch ([`Course::stretch`]); if it cannot be, the stretch is halved, the earlier half
///   first, down to 1 ms. A condition that has no value anywhere in a stretch (outside the range of a formula, say) is false there. After 160
///   halvings for an event and 120 for a running row the rest is looked at in 16 places instead. If they show no change, that is a gap
///   ([`Found::gaps`]), for a short one may lie between them. If they show one, the step ends there, and a shorter one before it can be missed.
/// * An event whose condition holds at the start must first cease to hold (then it is armed), and is looked for from there on. An event
///   ends the step at the ms at which it becomes true. Dated rows are not looked for: the step ends at their dates anyway.
/// * A running row ends the step only if to ignore the change would matter: the amount that would be wrong, over all its changes in the step, is more
///   than what the error of a store may be ([`super::solve::allowed`]; for heat 0.3 K x tol x capacity). After 40 changes the step ends in any case.
/// * A running row that sends ends the step also at the first ms at which it starts or stops to act, or at which an `if` makes what it sends
///   jump (`sends::jumps`), however little its flows would notice: who hears it must be told at that ms.
/// * A law that reads nothing which moves is skipped.
pub fn locate(course: &Course<'_>, before: &[Flags]) -> Found {
    let mut found = Found {
        end_ms: course.length_ms,
        armed: Vec::new(),
        gaps: Vec::new(),
        changed: Vec::new(),
    };
    let binding = course.ctx.binding;
    let Some(island) = binding.islands.get(course.island) else {
        return found;
    };
    let mut look = Look::new(course);
    let laws: Vec<(usize, &Bound, &Flags)> = island
        .laws
        .iter()
        .zip(before)
        .filter_map(|(l, f)| Some((*l, binding.law(*l)?, f)))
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
                found.changed.push((*l, None));
                continue;
            }
            from = end;
        }
        if let Some(m) = look.first(law, &Told::event(false), from, found.end_ms) {
            found.end_ms = found.end_ms.min(m);
            found.changed.push((*l, None));
        } else if from > 0 {
            found.changed.push((*l, Some(Told::event(false))));
        }
    }
    for (l, law, was) in laws
        .iter()
        .filter(|(_, law, _)| law.pulse == Pulse::Running)
    {
        let (end_ms, change) = look.running(law, was, found.end_ms);
        found.end_ms = end_ms;
        found.changed.extend(change.map(|told| (*l, told)));
    }
    ended.retain(|(_, m)| *m <= found.end_ms);
    found.armed = ended.into_iter().map(|(l, _)| l).collect();
    found.gaps = look.gaps;
    found
}

/// The gaps of conditions that lose their value inside the step, its end included. For a step that is taken, and over all of it.
///
/// * The rule is that of [`Flags::gap`] at each ms: the first leaf that cannot be worked out, told if the law is not on. The gaps at the
///   start itself are in the flags with which the step began.
/// * It is proved on lines that there is no such ms in a stretch, or that all of them have the same gap; else the stretch is halved as in
///   [`locate`], with the same limits; if they are reached, that is a gap of its own. So a value that is lost and comes back is told too.
///   Each sort is told once for each law, in the order of time.
/// * Dated rows are left out: their condition is asked only at their dates, and a step starts at each.
pub fn lost(course: &Course<'_>) -> Vec<GapNote> {
    let binding = course.ctx.binding;
    let Some(island) = binding.islands.get(course.island) else {
        return Vec::new();
    };
    let mut look = Look::new(course);
    let laws = island.laws.iter().filter_map(|l| binding.law(*l));
    laws.filter(|law| !law.leaves.is_empty() && !matches!(law.pulse, Pulse::Dated { .. }))
        .filter(|law| moves(course, law))
        .flat_map(|law| look.lost(law))
        .collect()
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
pub(super) struct Told {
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
    /// The same as at an instant at which the law acts or not (`on`) and its leaves are these?
    pub(super) fn agrees(&self, law: &Bound, on: bool, leaves: &[bool]) -> bool {
        self.on == on && same_ifs(law, &self.ifs, leaves)
    }
}

/// Is each `if` of a law on the side `ifs` when its leaves are these? Of an event nobody asks that.
pub(super) fn same_ifs(law: &Bound, ifs: &[bool], leaves: &[bool]) -> bool {
    let mut both = law.ifs.iter().zip(ifs);
    law.pulse != Pulse::Running || both.all(|(g, was)| gate(g, leaves) == *was)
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

/// Halvings for a law.
fn halvings(law: &Bound) -> u32 {
    match law.pulse {
        Pulse::Running => HALVINGS_ROW,
        Pulse::Event | Pulse::Dated { .. } => HALVINGS_EVENT,
    }
}

/// The places that are looked at if a stretch is too tangled to prove.
fn places(from: Ms, to: Ms) -> impl Iterator<Item = Ms> {
    let place = move |i: Ms| from + ((to - from) * i / PLACES).max(1);
    (1..=PLACES).map(place).take_while(move |m| *m <= to)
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
    /// See [`Found::gaps`].
    gaps: Vec<GapNote>,
}

/// The leaves of a law over a stretch.
struct Judged {
    leaves: Vec<Sure>,
    /// Is there a gap in them? Yes: the same one at every ms. No: at none.
    gap: Sure,
}

/// Does a law act over the whole stretch: does `when` hold, and is there something of all it eats?
fn acts(law: &Bound, stretch: &Stretch<'_>, leaves: &[Sure]) -> Sure {
    let mut on = sure_gate(&law.when, leaves);
    for s in &law.eats {
        if on == Sure::Yes {
            on = stretch.level(*s).map_or(Sure::Open, |v| {
                let (lo, hi) = ends(v);
                Sure::of(lo > 0.0, hi <= 0.0)
            });
        }
    }
    on
}

impl<'a> Look<'a> {
    fn new(course: &'a Course<'a>) -> Look<'a> {
        Look {
            course,
            places: BTreeMap::new(),
            numbers: Vec::new(),
            lines: Vec::new(),
            gaps: Vec::new(),
        }
    }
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

    /// What the leaves are over the stretch.
    fn judge(&mut self, law: &Bound, stretch: &Stretch<'_>) -> Judged {
        let mut gap = Sure::No;
        let mut leaves = Vec::with_capacity(law.leaves.len());
        for (i, leaf) in law.leaves.iter().enumerate() {
            let lib = &self.course.ctx.book.library;
            let margin = run(lib, &leaf.margin, stretch, &[], &mut self.lines);
            // The first leaf of `when` that has a gap, or may have one, decides. An `if` counts as little here as in [`flags`].
            if gap == Sure::No && asks(&law.when, i) {
                gap = match margin {
                    Ok(_) => Sure::No,
                    Err(Stop::Math(what)) if what == EMPTY => Sure::No,
                    Err(Stop::Range { .. } | Stop::Math(_)) => Sure::Yes,
                    Err(Stop::Unsure) => Sure::Open,
                };
            }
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
        Judged { leaves, gap }
    }

    /// What the conditions are over the whole stretch. None: it is not proved.
    fn prove(&mut self, law: &Bound, from: Ms, to: Ms) -> Option<Told> {
        let course = self.course;
        let stretch = course.stretch(from, to);
        let leaves = self.judge(law, &stretch).leaves;
        let on = acts(law, &stretch, &leaves).told()?;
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
        let most = halvings(law);
        let mut todo = vec![(from, to)];
        let mut looked = 0;
        while let Some((a, b)) = todo.pop() {
            looked += 1;
            if looked > most {
                let end = todo.first().map_or(b, |(_, end)| *end);
                let change = self.by_places(law, base, a, end);
                if change.is_none() && end - a > PLACES {
                    let gap = unproved(law);
                    if !self.gaps.contains(&gap) {
                        self.gaps.push(gap);
                    }
                }
                return change;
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
        for m in places(from, to) {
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

    /// See [`lost`].
    fn lost(&mut self, law: &Bound) -> Vec<GapNote> {
        let most = halvings(law);
        let mut notes = Vec::new();
        let mut todo = vec![(0, self.course.length_ms)];
        let mut looked = 0;
        while let Some((a, b)) = todo.pop() {
            looked += 1;
            if looked > most {
                let end = todo.first().map_or(b, |(_, end)| *end);
                for m in places(a, end) {
                    self.note(law, m, &mut notes);
                }
                if end - a > PLACES {
                    notes.push(unproved(law));
                }
                break;
            }
            match self.gap(law, a, b) {
                Sure::No => continue,
                // One ms stands for all. If it has no gap, nothing was proved.
                Sure::Yes if self.note(law, a.saturating_add(1).min(b), &mut notes) => continue,
                Sure::Yes | Sure::Open => {}
            }
            if b - a <= 1 {
                self.note(law, b, &mut notes);
                continue;
            }
            let middle = a + (b - a) / 2;
            todo.push((middle, b));
            todo.push((a, middle));
        }
        notes
    }

    /// Is there a gap to tell over a stretch? Yes: the same one at every ms. No: at none.
    fn gap(&mut self, law: &Bound, from: Ms, to: Ms) -> Sure {
        let course = self.course;
        let stretch = course.stretch(from, to);
        let judged = self.judge(law, &stretch);
        match (judged.gap, acts(law, &stretch, &judged.leaves)) {
            (Sure::No, _) | (_, Sure::Yes) => Sure::No,
            (Sure::Yes, Sure::No) => Sure::Yes,
            _ => Sure::Open,
        }
    }

    /// Notes the gap that a law has at this ms, once for each sort. False: it has none, or the law is on.
    fn note(&mut self, law: &Bound, ms: Ms, notes: &mut Vec<GapNote>) -> bool {
        let here = self.flags(law, ms);
        let Some(gap) = here.gap else {
            return false;
        };
        if here.on {
            return false;
        }
        if notes.iter().all(|n| n.sort != gap.sort) {
            notes.push(gap);
        }
        true
    }

    /// Where the step must end because of a running row, at most `end`; and if its conditions change, what they are there, as in
    /// [`Found::changed`].
    fn running(&mut self, law: &Bound, was: &Flags, end: Ms) -> (Ms, Option<Option<Told>>) {
        let base = Told::of(law, was.clone());
        let mut now = base.clone();
        let (mut from, mut wrong) = (0, 0.0);
        for _ in 0..CHANGES {
            let next = self.first(law, &now, from, end);
            if from > 0 && now != base {
                wrong += self.wrong(law, was, from, next.unwrap_or(end));
                if wrong > 1.0 {
                    return (from, Some(None));
                }
            }
            match next {
                Some(m) if m < end => {
                    now = Told::of(law, self.flags(law, m));
                    from = m;
                    if !law.sends.is_empty()
                        && (now.on != base.on || (now.on && self.jumps(law, m)))
                    {
                        return (from, Some(None));
                    }
                }
                Some(_) => return (end, Some(None)),
                None => return (end, (now != base).then_some(Some(now))),
            }
        }
        (from, Some(None))
    }

    /// See [`sends::jumps`].
    fn jumps(&mut self, law: &Bound, ms: Ms) -> bool {
        let course = self.course;
        let values = self.places.entry(ms).or_insert_with(|| course.at(ms));
        let start = Point {
            ctx: course.ctx,
            values: course.start,
            at_ms: course.start_ms,
        };
        let here = Point {
            ctx: course.ctx,
            values,
            at_ms: course.start_ms.saturating_add(ms),
        };
        sends::jumps(law, &start, &here, &mut self.numbers)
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
    use super::super::super::signal::Signals;
    use super::super::super::store::Stores;
    use super::super::Ctx;
    use super::*;
    use crate::thing::Thing;
    use crate::{check, Book, Sources, World};
    use serde_json::{json, Value};
    use std::sync::Arc;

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

    /// The law `e`: an event that does next to nothing.
    fn event(when: &str) -> Value {
        json!({"id": "e", "on": ["a"], "event": true, "when": when, "do": [{"state": "a.y", "by": "1"}]})
    }

    /// The same as a running row.
    fn running(when: &str) -> Value {
        json!({"id": "e", "on": ["a"], "when": when, "do": [{"state": "a.y", "by": "1 s^-1"}]})
    }

    /// A book with these laws, and the thing `t` with the one node `a`, which is empty. `t.sq` is the square of a number from 0 to 1.
    fn checked(laws: Value, x: f64) -> (Book, Thing) {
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
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": laws
        });
        let state = json!({"x": x.to_string(), "y": "0"});
        let things = json!({"t": {"nodes": {"a": {"stuff": {"k1": "0 kg"}, "state": state}}}});
        let mut sources = Sources::default();
        for (name, v) in [("formulas", formula), ("book", book), ("things", things)] {
            sources.add(name, &v.to_string()).unwrap();
        }
        let c = check(&sources, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        (c.book.unwrap(), c.things["t"].clone())
    }

    /// What a search says, and what a look at every ms says.
    struct Run {
        /// Where the step must end.
        end_ms: Ms,
        first_on: Option<Ms>,
        /// The sorts of the gaps: of the search for changes, of the one for lost values, and at every ms.
        open: Vec<String>,
        lost: Vec<String>,
        seen: Vec<String>,
    }

    /// x runs evenly from `from` to `to` in one step of 10 s, beside an event with the condition `when`.
    fn even_run(when: &str, from: f64, to: f64) -> Run {
        run_beside(event(when), from, to)
    }

    /// The same beside this law.
    fn run_beside(law: Value, from: f64, to: f64) -> Run {
        let (book, thing) = checked(json!([law]), from);
        let (mut places, mut stores) = (Places::default(), Stores::default());
        places.add(&book, &mut stores, "t", &thing, 0).unwrap();
        let binding = Binding::make(&book, &mut places, &mut stores).unwrap();
        let ctx = Ctx {
            book: &book,
            binding: &binding,
            stores: &stores,
            signals: &Signals::default(),
            tol: 0.1,
        };
        let slots = &binding.islands.get(0).unwrap().slots;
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
            flags(&point, binding.law(0).unwrap(), &mut Vec::new())
        };
        let found = locate(&course, &[at(0)]);
        let (mut first_on, mut seen) = (None, Vec::new());
        for ms in 1..=10_000 {
            let here = at(ms);
            if here.on {
                first_on = first_on.or(Some(ms));
            } else if let Some(gap) = here.gap {
                if !seen.contains(&gap.sort) {
                    seen.push(gap.sort);
                }
            }
        }
        Run {
            end_ms: found.end_ms,
            first_on,
            open: found.gaps.into_iter().map(|n| n.sort).collect(),
            lost: lost(&course).into_iter().map(|n| n.sort).collect(),
            seen,
        }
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
            let ran = even_run(when, from, to);
            let got = ran.end_ms;
            assert_eq!(Some(got), ran.first_on, "{when}");
            assert!((about..=about + 2).contains(&got), "{when}: {got}");
        }
    }

    #[test]
    fn a_value_that_is_lost_inside_a_step_is_told_as_a_look_at_every_ms_would() {
        let (math, range) = ("math", "range t.sq.a");
        let cases: [(&str, &[&str]); 9] = [
            // It is lost in the middle and comes back: for 5 s, and for 20 ms.
            ("sqrt(abs(a.x)-0.5)>9", &[math]),
            ("sqrt(abs(a.x)-0.002)>9", &[math]),
            // It is lost and stays so.
            ("sqrt(-a.x)>9", &[math]),
            // Another part makes the condition false anyway: a gap all the same.
            ("a.y>5 and sqrt(abs(a.x)-0.5)>9", &[math]),
            // Another part makes it true: nothing is missing.
            ("a.y<5 or sqrt(abs(a.x)-0.5)>9", &[]),
            // Two parts, lost at different times.
            ("sqrt(abs(a.x)-0.5)>9 and t.sq(a=a.x+0.9)>2", &[range, math]),
            // The temperature of something empty is no gap, but hides none.
            ("a.T>1 K and a.x>9", &[]),
            ("a.T>1 K and sqrt(abs(a.x)-0.5)>9", &[math]),
            ("sqrt(abs(a.x)+0.5)>9", &[]),
        ];
        for (when, want) in cases {
            let ran = even_run(when, -1.0, 1.0);
            assert_eq!(ran.seen, want, "{when}");
            assert_eq!(ran.lost, want, "{when}");
            assert!(ran.open.is_empty(), "{when}: {:?}", ran.open);
        }
    }

    #[test]
    fn a_dated_row_is_not_asked_between_its_dates() {
        // The step runs from one date to the next. In the middle of it the condition has no value.
        let law = json!({
            "id": "e", "on": ["a"], "every": "10 s", "when": "sqrt(abs(a.x)-0.5)>9",
            "do": [{"state": "a.y", "by": "1"}]
        });
        let ran = run_beside(law, -1.0, 1.0);
        assert_eq!(ran.seen, ["math"]);
        assert!(ran.lost.is_empty() && ran.open.is_empty());
        assert_eq!(ran.end_ms, 10_000);
    }

    #[test]
    fn a_condition_that_was_only_looked_at_in_places_is_told() {
        let told = ["unbounded"];
        // The lines have no answer for a gamma. It rises from 1 to 2 here.
        for law in [event("gamma(a.x)>9"), running("gamma(a.x)>9")] {
            let ran = run_beside(law, 2.0, 3.0);
            assert_eq!((ran.end_ms, ran.first_on), (10_000, None));
            assert!(ran.seen.is_empty());
            assert_eq!(ran.open, told);
            assert_eq!(ran.lost, told);
        }
        // A change that the places show ends the step.
        let ran = even_run("gamma(a.x)>1.5", 2.0, 3.0);
        assert!(ran.end_ms < 10_000);
        assert_eq!(Some(ran.end_ms), ran.first_on);
        assert!(ran.open.is_empty());
        // 30 rad in each ms: it always has a value, but how large it gets is not proved. (It is never above 0.5.)
        let ran = even_run("sin(300000*a.x)*cos(300000*a.x)>0.9", 0.0, 1.0);
        assert_eq!((ran.end_ms, ran.first_on), (10_000, None));
        assert_eq!(ran.open, told);
        assert!(ran.lost.is_empty());
    }

    /// x is 0.3 at first and falls by 0.001 in each second.
    fn falling(law: Value) -> World {
        let falls =
            json!({"id": "falls", "on": ["a"], "do": [{"state": "a.x", "by": "-0.001 s^-1"}]});
        let (book, thing) = checked(json!([falls, law]), 0.3);
        let mut w = World::new(Arc::new(book), World::TOLERANCE).unwrap();
        w.place("t", &thing).unwrap();
        w
    }

    /// All gaps up to an instant. No event may happen.
    fn told(w: &World, until: Ms) -> Vec<String> {
        let w = w.look(until).unwrap();
        assert!(w.events().is_empty());
        let all = w.gaps().map(|g| &g.note);
        all.map(|n| format!("{} {}: {}", n.at, n.sort, n.text))
            .collect()
    }

    #[test]
    fn a_world_tells_a_condition_that_was_only_looked_at_in_places() {
        // 30 rad in each ms.
        let when = "sin(30000000*a.x)*cos(30000000*a.x)>0.9";
        let gap = "e@t.a unbounded: its condition could not be proved over a whole step; the rest of the step was only looked at in places";
        for law in [event(when), running(when)] {
            assert_eq!(told(&falling(law), 500_000), [gap]);
        }
    }

    #[test]
    fn a_world_tells_a_value_that_was_lost_between_the_starts_of_two_steps() {
        // x is 0.3 at first and -0.2 at the end. The first condition has no value after 300 s, the second none from 200 s to 400 s.
        for when in ["sqrt(a.x)>2", "sqrt(abs(a.x)-0.1)>2"] {
            for law in [event(when), running(when)] {
                let w = falling(law);
                assert_eq!(told(&w, 199_000), Vec::<String>::new(), "{when}");
                let gap = "e@t.a math: cannot be computed: sqrt";
                assert_eq!(told(&w, 500_000), [gap], "{when}");
            }
        }
    }
}
