//! The last look at a step before it is given out: is what it leaves behind possible at all?
//!
//! This is a test of the kernel and not of the laws. What it finds is never passed on with a notice: the step is taken back and divided, and if the
//! shortest one is no better, the run ends with an error that names the place ([`super::advance`]).
//!
//! What it does not see: a change of a condition that is gone again at the end of the step. That stays the job of the search alone. And closed books say
//! nothing about heat that turns into work.
use super::super::bind::{Island, Pulse};
use super::super::books;
use super::super::grains::Grains;
use super::super::store::StoreRow;
use super::super::Ms;
use super::eval::{level, stands, Flags, Point};
use super::locate::{same_ifs, Told};
use super::{name, Ahead, Ctx, STUCK, TOO_FAST};
use crate::error::{LawsError, Result};
use crate::text::g;

/// A finished step as it comes here.
pub(super) struct Made {
    /// The stores of the island at the start.
    pub start: Vec<f64>,
    pub step: Ahead,
    /// 0 for an event.
    pub length_ms: Ms,
    /// A step of this length is not divided any more.
    pub shortest_ms: Ms,
    /// None: there was no search, or it saw a change before the end of the step and the step was too short to be cut there.
    pub searched: Option<Searched>,
}

impl Made {
    /// An event, or nothing at all: a step of length 0.
    pub fn at_once(start: Vec<f64>, step: Ahead) -> Made {
        Made {
            start,
            step,
            length_ms: 0,
            shortest_ms: 0,
            searched: None,
        }
    }
}

/// What the search for changed conditions says about a whole step.
pub(super) struct Searched {
    /// The conditions at the start, in the order of the laws of the island.
    pub before: Vec<Flags>,
    /// As [`super::locate::Found::changed`].
    pub changed: Vec<(usize, Option<Told>)>,
}

/// What must not be, and where.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fault {
    at: String,
    why: String,
}

impl Fault {
    fn new(at: &str, why: String) -> Fault {
        let at = at.to_string();
        Fault { at, why }
    }

    /// The error that ends the run. `at_ms`: the start of the step.
    pub fn at(self, at_ms: Ms) -> LawsError {
        let Fault { at, why } = self;
        LawsError::Fault { at, at_ms, why }
    }
}

/// The first fault of a step. None: it may be taken.
pub(super) fn look(ctx: &Ctx<'_>, made: &Made) -> Result<Option<Fault>> {
    let island = ctx.binding.islands.get(made.step.island);
    let isl = island
        .ok_or_else(|| LawsError::why(format!("there is no island number {}", made.step.island)))?;
    // The books and the conditions are worked out from the numbers, so these come first.
    if let Some(fault) = numbers(ctx, isl, made) {
        return Ok(Some(fault));
    }
    if let Some(fault) = open_books(ctx, isl, made)? {
        return Ok(Some(fault));
    }
    Ok(passed(ctx, isl, made))
}

/// A number that is not finite, or a store beyond its limits. What the step has not changed is not its doing.
fn numbers(ctx: &Ctx<'_>, isl: &Island, made: &Made) -> Option<Fault> {
    let ends = isl.slots.iter().zip(&made.start).zip(&made.step.values);
    for ((slot, start), end) in ends {
        if start.to_bits() == end.to_bits() {
            continue;
        }
        let row = ctx.stores.row(*slot)?;
        if !end.is_finite() {
            return Some(Fault::new(&row.name, format!("it would hold {end}")));
        }
        if let Some(why) = beyond(row, *end) {
            return Some(Fault::new(&row.name, why));
        }
    }
    let sent = made.step.pulses.iter().flat_map(|p| &p.sent);
    let no_number = sent.copied().find(|x| !x.is_finite())?;
    let fired = made.step.fired.as_ref();
    let law = fired.and_then(|f| ctx.binding.law(f.law));
    let at = law.map_or_else(|| name(isl), |law| law.key.clone());
    Some(Fault::new(&at, format!("it would send {no_number}")))
}

fn beyond(row: &StoreRow, x: f64) -> Option<String> {
    // A limit that is no whole number of grains is kept to the grain.
    let whole = |limit: f64| {
        let grain = row.sort.grain()?;
        Some(Grains::from_amount(limit, grain)?.amount(grain))
    };
    let below = row.lo.filter(|lo| x < *lo);
    let below = below.filter(|lo| whole(*lo).is_none_or(|lo| x < lo));
    let above = row.hi.filter(|hi| x > *hi);
    let above = above.filter(|hi| whole(*hi).is_none_or(|hi| x > hi));
    let limit = below.or(above)?;
    Some(format!(
        "it would hold {}, beyond its limit {}",
        g(x, 17),
        g(limit, 17)
    ))
}

/// Do the grains that move, with the energy of motion that the speeds have gained, come to nothing in all?
fn open_books(ctx: &Ctx<'_>, isl: &Island, made: &Made) -> Result<Option<Fault>> {
    let mut motion = Vec::new();
    for mover in &isl.movers {
        let speeds = [&made.start, &made.step.values].map(|v| level(ctx, v, mover.speed));
        if speeds == [0.0, 0.0] {
            continue;
        }
        let energy = |values: &[f64], speed: f64| {
            // An inertia reads no clock.
            let at_ms = 0;
            let inertia = mover.inertia.read(&Point { ctx, values, at_ms });
            let inertia = inertia.map_err(|stop| ctx.book.library.explain(stop).at(&mover.node))?;
            mover.energy(inertia, speed)
        };
        motion.push(energy(&made.start, speeds[0])?.negated());
        motion.push(energy(&made.step.values, speeds[1])?);
    }
    let why = match books::added(ctx.book, ctx.stores, &made.step.moved, motion) {
        Ok(more) if more.is_zero() => return Ok(None),
        Ok(more) if !more.joules.is_zero() => format!("{} grains of energy", more.joules),
        Ok(more) if !more.kg.is_zero() => format!("{} grains of mass", more.kg),
        Ok(more) => {
            let parts = more.parts.iter().map(|(part, x)| format!("{x} of {part}"));
            parts.collect::<Vec<_>>().join(", ")
        }
        Err(LawsError::Ledger { store, .. }) => format!("more of {store} than can be counted"),
        Err(other) => return Err(other),
    };
    let why = format!("its books do not close; {why} would come from nothing");
    Ok(Some(Fault::new(&name(isl), why)))
}

/// A condition that is at the end of the step not what the search says. A step that is told to be rough, or to stand still, is not asked.
fn passed(ctx: &Ctx<'_>, isl: &Island, made: &Made) -> Option<Fault> {
    let searched = made.searched.as_ref()?;
    let step = &made.step;
    let told = |sort: &str| step.gaps.iter().any(|gap| gap.sort == sort);
    if told(TOO_FAST) || told(STUCK) {
        return None;
    }
    let end = Point {
        ctx,
        values: &step.values,
        at_ms: step.pace.at_ms,
    };
    let (mut leaves, mut stack) = (Vec::new(), Vec::new());
    for (l, was) in isl.laws.iter().zip(&searched.before) {
        let law = ctx.binding.law(*l)?;
        // A dated row is asked at its dates only.
        let dated = matches!(law.pulse, Pulse::Dated { .. });
        if dated || (law.leaves.is_empty() && law.eats.is_empty()) {
            continue;
        }
        let on = stands(&end, law, &mut leaves, &mut stack);
        let agrees = match searched.changed.iter().find(|(changed, _)| changed == l) {
            // Whatever it is now, the search saw it.
            Some((_, None)) => true,
            Some((_, Some(told))) => told.agrees(law, on, &leaves),
            None => on == was.on && same_ifs(law, &was.ifs, &leaves),
        };
        if !agrees {
            let why = "its condition changes in it, and the search did not see that";
            return Some(Fault::new(&law.key, why.to_string()));
        }
    }
    None
}

/// Faults that a test puts into finished steps, for the guard has nothing to find otherwise.
#[cfg(test)]
pub(super) mod by_hand {
    use super::Made;
    use std::cell::RefCell;

    type Spoils = Box<dyn Fn(&mut Made)>;

    thread_local! {
        static FAULT: RefCell<Option<Spoils>> = const { RefCell::new(None) };
    }

    pub fn spoil(made: &mut Made) {
        FAULT.with_borrow(|fault| {
            if let Some(fault) = fault {
                fault(made);
            }
        });
    }

    /// Runs `what` with a fault in every step that is worked out in it.
    pub fn with<T>(fault: impl Fn(&mut Made) + 'static, what: impl FnOnce() -> T) -> T {
        FAULT.set(Some(Box::new(fault)));
        let out = what();
        FAULT.set(None);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::place::Pace;
    use super::super::super::store::{Owner, Sort};
    use super::super::{advance, BUDGET, FLOOR_MS};
    use super::*;
    use crate::book::Grain;
    use crate::{check, Sources, World};
    use serde_json::{json, Value};
    use std::sync::Arc;

    /// The thing `t` with the node `a`, which holds 1000 J, and these laws.
    fn world(laws: Value) -> World {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {"x": ["1", "a number"], "y": ["1", "another number"], "held": ["J", "what is stored"]},
            "laws": laws
        });
        let node = json!({"energy": {"held": "1000 J"}, "state": {"x": "0", "y": {"value": "0", "min": "0"}}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        let things = json!({"t": {"nodes": {"a": node}}});
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        w
    }

    /// In each second y grows by 1, and 2 J go out.
    fn even() -> World {
        let out = json!([{"energy": "2 W", "from": "a.held", "to": "w"}]);
        world(json!([
            {"id": "l1", "on": ["a"], "when": "a.x<1", "do": [{"state": "a.y", "by": "1 s^-1"}]},
            {"id": "l2", "on": ["a"], "outside": "made up", "do": out}
        ]))
    }

    fn get(w: &World, word: &str) -> f64 {
        w.get("t.a", word).unwrap().unwrap().value
    }

    fn no_number(made: &mut Made) {
        // The slots stand by name, so the last one is y.
        *made.step.values.last_mut().unwrap() = f64::NAN;
    }
    fn below(made: &mut Made) {
        *made.step.values.last_mut().unwrap() = -1.0;
    }
    /// One grain too many: 2^-64 J.
    fn one_grain(made: &mut Made) {
        let (_, x) = made.step.moved.first_mut().unwrap();
        *x = x.plus("1".parse().unwrap()).unwrap();
    }
    fn unseen(made: &mut Made) {
        let was = &mut made.searched.as_mut().unwrap().before[0];
        was.on = !was.on;
    }

    /// A fault put in by hand, where it is found, and why.
    type Put = (fn(&mut Made), &'static str, &'static str);

    const FAULTS: [Put; 4] = [
        (no_number, "t.a.y", "it would hold NaN"),
        (below, "t.a.y", "it would hold -1, beyond its limit 0"),
        (
            one_grain,
            "t.a",
            "its books do not close; 1 grains of energy would come from nothing",
        ),
        (
            unseen,
            "l1@t.a",
            "its condition changes in it, and the search did not see that",
        ),
    ];

    #[test]
    fn a_fault_that_ends_when_the_step_is_divided_leaves_a_right_result() {
        let mut clean = even();
        clean.run_to(60_000).unwrap();
        for (fault, at, _) in FAULTS {
            let mut w = even();
            let long = move |made: &mut Made| {
                if made.length_ms > 1000 {
                    fault(made);
                }
            };
            by_hand::with(long, || w.run_to(60_000)).unwrap();
            let w = w.look(60_000).unwrap();
            assert!((get(&w, "y") - 60.0).abs() < 1e-9, "{at}");
            // A flow of energy fades with what is left of its store, here by about 1e-5 of it.
            assert!((get(&w, "held") - 880.0).abs() < 0.01, "{at}");
            assert!(w.books().unwrap().is_zero(), "{at}");
            assert_eq!(w.gaps().count(), 0, "{at}");
            // No step was longer than 1 s, and those that were taken back count too.
            let (steps, few) = (w.work().0, clean.work().0);
            assert!(steps >= 60 && steps > few, "{at}: {steps}, {few}");
        }
    }

    #[test]
    fn a_fault_that_stays_ends_the_run_and_the_world_is_as_before_the_step() {
        for (fault, place, what) in FAULTS {
            let mut w = even();
            w.run_to(5000).unwrap();
            let error = by_hand::with(fault, || w.run_to(600_000)).unwrap_err();
            let LawsError::Fault { at, at_ms, why } = &error else {
                panic!("{error}");
            };
            assert_eq!((at.as_str(), why.as_str()), (place, what));
            assert!(*at_ms >= 5000);
            assert_eq!(
                error.to_string(),
                format!("{place}: the step from {at_ms} ms on is not taken, by a fault of the kernel and not of the laws: {what}")
            );
            // Nothing of the step is there: it is the world that stopped by itself before it.
            let mut twin = even();
            twin.run_to(5000).unwrap();
            twin.run_to(*at_ms).unwrap();
            assert_eq!(w.save().unwrap(), twin.save().unwrap(), "{place}");
            // It comes again as long as it is there, and leaves nothing behind.
            assert_eq!(
                by_hand::with(fault, || w.run_to(600_000)).unwrap_err(),
                error
            );
            for w in [&mut w, &mut twin] {
                w.run_to(60_000).unwrap();
            }
            assert_eq!(w.save().unwrap(), twin.save().unwrap(), "{place}");
        }
    }

    #[test]
    fn an_event_is_looked_at_too_and_is_not_divided() {
        let mut w = world(json!([{
            "id": "l1", "on": ["a"], "event": true, "when": "a.y<1", "do": [{"state": "a.y", "by": "1"}]
        }]));
        let error = by_hand::with(below, || w.run_to(1000)).unwrap_err();
        let want = "t.a.y: the step from 0 ms on";
        assert!(error.to_string().starts_with(want), "{error}");
        assert!(w.events().is_empty());
        w.run_to(1000).unwrap();
        assert_eq!((get(&w, "y"), w.events().len()), (1.0, 1));
    }

    #[test]
    fn the_shortest_step_and_one_after_the_budget_are_looked_at_too() {
        let w = even();
        let step = |steps: u32, step_ms: Ms, longest: Ms| {
            let pace = Pace {
                at_ms: 0,
                step_ms,
                day: 0,
                steps,
            };
            let long = move |made: &mut Made| {
                if made.length_ms > longest {
                    below(made);
                }
            };
            by_hand::with(long, || advance(&w.ctx(), 0, pace, &w.memory, None))
        };
        assert!(step(0, 1, 0).is_err());
        assert_eq!(step(0, 1, 1).unwrap().pace.at_ms, 1);
        // 1 s is the shortest then.
        assert!(step(BUDGET + 1, 1, FLOOR_MS - 1).is_err());
        let taken = step(BUDGET + 1, 1500, FLOOR_MS).unwrap();
        assert_eq!(taken.pace.at_ms, FLOOR_MS);
        assert_eq!((taken.steps, taken.pace.steps), (2, BUDGET + 3));
    }

    #[test]
    fn what_is_told_to_be_rough_or_to_stand_still_is_no_unseen_change() {
        // By e in 1 ms, and by e^12.
        let by = [
            ("1000 s^-1*(1+a.x)*(1-a.x/1000)", TOO_FAST),
            ("12000 s^-1*(1+a.x)", STUCK),
        ];
        for (by, sort) in by {
            let grows = || {
                let does = json!([{"state": "a.x", "by": by}]);
                world(json!([{"id": "l1", "on": ["a"], "when": "a.x<1e9", "do": does}]))
            };
            let told = move |made: &Made| made.step.gaps.iter().any(|gap| gap.sort == sort);
            let mut clean = grows();
            clean.run_to(3).unwrap();
            assert_eq!(clean.gaps().next().unwrap().note.sort, sort);
            let mut w = grows();
            let changes = move |made: &mut Made| {
                if told(made) {
                    unseen(made);
                }
            };
            by_hand::with(changes, || w.run_to(3)).unwrap();
            assert_eq!(w.save().unwrap(), clean.save().unwrap());
            // Without what is told the same is a fault.
            let mut w = grows();
            let hidden = move |made: &mut Made| {
                if told(made) {
                    unseen(made);
                    made.step.gaps.clear();
                }
            };
            let error = by_hand::with(hidden, || w.run_to(3)).unwrap_err();
            assert!(error.to_string().starts_with("l1@t.a: "), "{error}");
        }
    }

    #[test]
    fn a_limit_between_two_grains_is_kept_to_the_grain() {
        for limit in [1e-10, 3e-10, 7e-11] {
            let mut row = StoreRow {
                name: "t.a.E.held".to_string(),
                sort: Sort::Energy,
                owner: Owner::Account,
                scale: 1.0,
                lo: Some(limit),
                hi: None,
                fixed: false,
            };
            let least = Grains::from_amount(limit, Grain::Fine).unwrap();
            let one: Grains = "1".parse().unwrap();
            let amount = |x: Option<Grains>| x.unwrap().amount(Grain::Fine);
            assert_eq!(beyond(&row, amount(Some(least))), None);
            assert!(beyond(&row, amount(least.minus(one))).is_some());
            (row.lo, row.hi) = (None, Some(limit));
            assert_eq!(beyond(&row, amount(Some(least))), None);
            assert!(beyond(&row, amount(least.plus(one))).is_some());
        }
    }
}
