//! Conditions and rates at one instant (`flags`, `rates` of kernel.py), and small readings that all of a step needs.
use super::super::bind::{Bound, Gate, Leaf, Pulse, Seat, What};
use super::super::gauge::{Gauge, Reader, Warmth, EMPTY, NO_MASS};
use super::super::motion::Inertia;
use super::super::store::{SlotId, Sort};
use super::super::world::GapNote;
use super::super::{Ms, T0};
use super::Ctx;
use crate::error::LawsError;
use crate::expr::code::{Code, Op};
use crate::expr::run::{run, Arith, Env, Stop};
use crate::thing::LEAST_CAPACITY;
use std::borrow::Cow;
use std::cell::Cell;
use we_core::math;

/// A running row rises over this share of the size of its threshold.
const RAMP: f64 = 1e-3;
/// But over no less than what this share of the scales of the stores makes of the margin. It is much more than the 1e-6 of a scale
/// over which the solver takes its slopes. Beside a small threshold the ramp can be narrower ([`MOST_RAMP`]); a slope across it that lets the
/// shortest step fail is left out there ([`super::solve::solve`]).
const LEAST_RAMP: f64 = 1e-4;
/// And that least width is no more than this share of a threshold that is a number other than 0: who writes one says what size matters.
const MOST_RAMP: f64 = 0.1;
/// A row fades when less than about this share of the scale of a store is left.
const FADE: f64 = 0.01;
/// A row that takes no more from a store than it brings, but for this share of what it takes, takes nothing: the rest is rounding.
const EVEN: f64 = 1e-12;
/// A push out of heat may not drive (`would make motion out of heat`).
pub(super) const MOTION_OUT_OF_HEAT: &str = "would make motion out of heat";
/// Why a law does nothing that would leave something without inertia, or that pushes something without mass.
pub(super) const NO_INERTIA: &str = "an inertia must stay above zero";
/// Why a law without a turn does nothing that lifts mass.
const UNPAID_MOVE: &str = "lifts mass and nobody pays for it; say \"by\" in the move";
/// The same for a law with a turn, which has no `by`.
const UNPAID_TURN: &str = "lifts mass and nobody pays for it; say \"by\" in the move, and let the gas of a turn stay in \"a\" until a move takes it up";
/// Below this temperature a giver of heat gives less and less, K.
const COLD: f64 = 1.001;

/// The stores of an island at one whole ms.
#[derive(Copy, Clone, Debug)]
pub struct Point<'a> {
    pub ctx: &'a Ctx<'a>,
    /// In the order of the slots of the island.
    pub values: &'a [f64],
    pub at_ms: Ms,
}

impl Reader<f64> for Point<'_> {
    fn level(&self, s: SlotId) -> Result<f64, Stop> {
        let x = level(self.ctx, self.values, s);
        if x.is_finite() {
            Ok(x)
        } else {
            Err(Stop::Math("reading a store that is not there"))
        }
    }
    fn since(&self, born_ms: Ms) -> Result<f64, Stop> {
        Ok(seconds(self.at_ms.saturating_sub(born_ms)))
    }
    fn phase(&self, length_ms: Ms) -> Result<f64, Stop> {
        if length_ms <= 0 {
            return Err(Stop::Math("a cycle without a length"));
        }
        Ok(math::mod_floor(self.at_ms, length_ms) as f64 / length_ms as f64)
    }
}

/// `Op::Slot(n)` is gauge number n.
impl Env<f64> for Point<'_> {
    fn slot(&self, n: u32) -> Result<f64, Stop> {
        gauge(self.ctx, n)?.read::<f64, _>(self)
    }
}

/// What the gauges read at one instant, so that the laws that read the same one do not each add it up. It must not outlive the values of its
/// instant.
pub(super) struct Seen {
    /// The number of the gauge plus 1, and what it read; 0: nothing yet. A gauge has one place, by its number, and may lose it to another.
    rows: [Cell<(u32, f64)>; Seen::PLACES],
}

impl Seen {
    const PLACES: usize = 64;

    pub(super) fn nothing() -> Seen {
        Seen {
            rows: [const { Cell::new((0, 0.0)) }; Seen::PLACES],
        }
    }

    fn slot(&self, at: &Point<'_>, n: u32) -> Result<f64, Stop> {
        let place = self.rows.get(n as usize % Seen::PLACES);
        if let Some((_, x)) = place.map(Cell::get).filter(|(m, _)| *m == n + 1) {
            return Ok(x);
        }
        let x = at.slot(n)?;
        if let Some(place) = place {
            place.set((n + 1, x));
        }
        Ok(x)
    }
}

/// The same point, and each gauge is read once.
struct Once<'a> {
    at: &'a Point<'a>,
    seen: &'a Seen,
}

impl Env<f64> for Once<'_> {
    fn slot(&self, n: u32) -> Result<f64, Stop> {
        self.seen.slot(self.at, n)
    }
}

/// The same point, and it notes which way each `if` of a rate goes.
struct Noting<'a> {
    at: &'a Point<'a>,
    met: Cell<Vec<bool>>,
}

impl Env<f64> for Noting<'_> {
    fn slot(&self, n: u32) -> Result<f64, Stop> {
        self.at.slot(n)
    }
    fn side(&self, condition: f64) -> Result<bool, Stop> {
        let yes = condition.truth()?;
        let mut met = self.met.take();
        met.push(yes);
        self.met.set(met);
        Ok(yes)
    }
}

/// An instant or a stretch in which each `if` goes the way that was noted ([`Flags::sides`]). So the same ones are met in the same order.
pub(super) struct OnSide<'e, 's, E> {
    env: &'e E,
    /// The sides that no `if` has taken yet. None: each goes as it stands.
    left: Cell<Option<&'s [bool]>>,
}

impl<'e, 's, E> OnSide<'e, 's, E> {
    pub(super) fn new(env: &'e E, sides: Option<&'s [bool]>) -> Self {
        OnSide {
            env,
            left: Cell::new(sides),
        }
    }
    pub(super) fn left(&self) -> Option<&'s [bool]> {
        self.left.get()
    }
}

impl<V: Arith, E: Env<V>> Env<V> for OnSide<'_, '_, E> {
    fn slot(&self, n: u32) -> Result<V, Stop> {
        self.env.slot(n)
    }
    fn side(&self, condition: V) -> Result<bool, Stop> {
        let Some(left) = self.left.get() else {
            return self.env.side(condition);
        };
        let (yes, rest) = left
            .split_first()
            .ok_or(Stop::Math("a choice that was not made at the start"))?;
        self.left.set(Some(rest));
        Ok(*yes)
    }
}

/// The value of a code at two instants. At the second one each `if` goes the way it goes at the first.
pub(super) fn on_one_side(
    code: &Code,
    first: &Point<'_>,
    second: &Point<'_>,
    stack: &mut Vec<f64>,
) -> Result<(f64, f64), Stop> {
    let lib = &first.ctx.book.library;
    let noting = Noting {
        at: first,
        met: Cell::new(Vec::new()),
    };
    let x = run(lib, code, &noting, &[], stack)?;
    let sides = noting.met.into_inner();
    let y = run(lib, code, &OnSide::new(second, Some(&sides)), &[], stack)?;
    Ok((x, y))
}

pub(super) fn gauge<'a>(ctx: &Ctx<'a>, n: u32) -> Result<&'a Gauge, Stop> {
    let gauge = ctx.binding.gauges.get(n);
    gauge.ok_or(Stop::Math("reading a gauge that is not there"))
}

pub(super) fn seconds(ms: Ms) -> f64 {
    ms as f64 / 1000.0
}

pub(super) fn seat(ctx: &Ctx<'_>, s: SlotId) -> Option<Seat> {
    let i = usize::try_from(s.0).ok()?;
    ctx.binding.seats.get(i).copied().flatten()
}

/// What is in a store, if the stores of the island hold `values`; NaN if there is no such store.
pub(super) fn level(ctx: &Ctx<'_>, values: &[f64], s: SlotId) -> f64 {
    match seat(ctx, s) {
        Some(seat) => values.get(seat.place).copied().unwrap_or(f64::NAN),
        None => ctx.stores.value(s),
    }
}

/// The heat capacity of a node, J/K.
pub(super) fn capacity(ctx: &Ctx<'_>, values: &[f64], w: &Warmth) -> f64 {
    let each = w.kinds.iter();
    each.fold(0.0, |sum, (s, _, c)| {
        sum + level(ctx, values, *s).max(0.0) * c
    })
}

/// The temperature of a node, by the rule of [`super::super::gauge::Gauge::Temperature`]. None: it is empty.
pub(super) fn temperature(ctx: &Ctx<'_>, values: &[f64], w: &Warmth) -> Option<f64> {
    let c = capacity(ctx, values, w);
    if !(c > 1e-9 * w.capacity0 + LEAST_CAPACITY) {
        return None;
    }
    let bound = w.kinds.iter();
    let bound = bound.fold(0.0, |sum, (s, h, _)| sum + level(ctx, values, *s) * h);
    Some(T0 + (level(ctx, values, w.heat) - bound) / c)
}

/// Calls `f` with every store that a flow reaches, and with what comes into it for one unit of the amount. This is how the solver sees a
/// flow; what is booked of a push is another matter ([`super::impulse`]).
pub(super) fn reach(what: &What, mut f: impl FnMut(SlotId, f64)) {
    match what {
        What::Pair { from, to, .. } => {
            f(*from, -1.0);
            f(*to, 1.0);
        }
        What::Turn { parts, .. } => parts.iter().for_each(|p| f(p.slot, p.n)),
        What::State { slot, .. } => f(*slot, 1.0),
        What::Push { speed, .. } | What::Follow { speed } => f(*speed, 1.0),
        What::Work { store, gives } => f(*store, if *gives { -1.0 } else { 1.0 }),
        What::Way { place, .. } => f(*place, 1.0),
    }
}

/// Does the flow pass joules on?
pub(super) fn is_energy(ctx: &Ctx<'_>, what: &What) -> bool {
    match what {
        What::Pair { from, .. } => ctx
            .stores
            .row(*from)
            .is_some_and(|r| r.sort == Sort::Energy),
        What::Work { .. } => true,
        What::Turn { .. }
        | What::State { .. }
        | What::Push { .. }
        | What::Follow { .. }
        | What::Way { .. } => false,
    }
}

/// The conditions of a law at an instant.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flags {
    /// By leaf.
    pub leaves: Vec<bool>,
    /// `when` holds, and there is something of all it eats.
    pub on: bool,
    /// By place in [`Bound::ifs`]: is it true? For the search for the ms at which one changes.
    pub ifs: Vec<bool>,
    /// Which way each `if` goes while the rates are worked out, in the order in which they are met. None: each goes as it stands where
    /// [`rates`] is asked; so it is if the law has none, is no running row, does not act, or has no rate here. Those of
    /// what is sent are not among them.
    pub sides: Option<Vec<bool>>,
    /// The first leaf of `when` that cannot be worked out, by the rule of [`Rest`]: only the temperature of something empty is no gap.
    /// Told only if the law is not on. An `if` without a value is no gap here: nobody asks for it while the law rests, and while it
    /// acts [`rates`] tells it.
    pub gap: Option<GapNote>,
}

pub fn gate(g: &Gate, leaves: &[bool]) -> bool {
    match g {
        Gate::Fixed(b) => *b,
        Gate::Leaf(i) => leaves.get(*i).copied().unwrap_or(false),
        Gate::And(v) => v.iter().all(|g| gate(g, leaves)),
        Gate::Or(v) => v.iter().any(|g| gate(g, leaves)),
    }
}

/// Does the gate look at this leaf?
pub(super) fn asks(g: &Gate, leaf: usize) -> bool {
    match g {
        Gate::Fixed(_) => false,
        Gate::Leaf(i) => *i == leaf,
        Gate::And(v) | Gate::Or(v) => v.iter().any(|g| asks(g, leaf)),
    }
}

fn holds(leaf: &Leaf, margin: f64) -> bool {
    match (leaf.below, leaf.strict) {
        (true, true) => margin < 0.0,
        (true, false) => margin <= 0.0,
        (false, true) => margin > 0.0,
        (false, false) => margin >= 0.0,
    }
}

pub fn flags(at: &Point<'_>, law: &Bound, stack: &mut Vec<f64>) -> Flags {
    let mut gap = None;
    let mut leaves = Vec::with_capacity(law.leaves.len());
    for (i, leaf) in law.leaves.iter().enumerate() {
        let margin = run(&at.ctx.book.library, &leaf.margin, at, &[], stack);
        leaves.push(match margin {
            Ok(m) => holds(leaf, m),
            Err(stop) => {
                if gap.is_none() && asks(&law.when, i) {
                    gap = match rest(at.ctx, &law.key, stop) {
                        Rest::Gap(note) => Some(note),
                        Rest::Empty => None,
                    };
                }
                false
            }
        });
    }
    let on = acts(at, law, &leaves);
    let chooses = on && law.pulse == Pulse::Running && !law.ifs.is_empty();
    Flags {
        on,
        sides: chooses.then(|| sides(at, law, stack)).flatten(),
        ifs: law.ifs.iter().map(|g| gate(g, &leaves)).collect(),
        leaves,
        gap,
    }
}

/// Does `when` hold, and is there something of all it eats?
fn acts(at: &Point<'_>, law: &Bound, leaves: &[bool]) -> bool {
    let fed = |s: &SlotId| level(at.ctx, at.values, *s) > 0.0;
    gate(&law.when, leaves) && law.eats.iter().all(fed)
}

/// The same instant for the last look at a step ([`super::guard`]), which every law passes in every step: only `on` of [`flags`], and the leaves,
/// from which the rest follows.
pub(super) fn stands(
    at: &Point<'_>,
    law: &Bound,
    leaves: &mut Vec<bool>,
    stack: &mut Vec<f64>,
) -> bool {
    leaves.clear();
    for leaf in &law.leaves {
        let margin = run(&at.ctx.book.library, &leaf.margin, at, &[], stack);
        leaves.push(margin.is_ok_and(|m| holds(leaf, m)));
    }
    acts(at, law, leaves)
}

/// See [`Flags::sides`]. None: a rate cannot be worked out.
fn sides(at: &Point<'_>, law: &Bound, stack: &mut Vec<f64>) -> Option<Vec<bool>> {
    let noting = Noting {
        at,
        met: Cell::new(Vec::new()),
    };
    // In the order in which [`rates`] works them out.
    for code in law.flows.iter().map(|f| &f.rate).chain(&law.lifts) {
        run(&at.ctx.book.library, code, &noting, &[], stack).ok()?;
    }
    Some(noting.met.into_inner())
}

/// Why a law does nothing at an instant at which its condition holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Rest {
    /// It reads the temperature of something empty. No gap.
    Empty,
    /// A gap: outside a range, no finite value, a reaction backwards, motion out of heat, a push on something without mass, a lift without
    /// pay, heat uphill.
    Gap(GapNote),
}

/// A [`Stop`] as a gap of the law `key`.
fn note(ctx: &Ctx<'_>, key: &str, stop: Stop) -> GapNote {
    let (sort, text) = match ctx.book.library.explain(stop) {
        LawsError::Gap(g) => (format!("range {}.{}", g.id, g.name), g.to_string()),
        other => ("math".to_string(), other.to_string()),
    };
    GapNote {
        at: key.to_string(),
        sort,
        text,
    }
}

pub(super) fn rest(ctx: &Ctx<'_>, key: &str, stop: Stop) -> Rest {
    match stop {
        Stop::Math(what) if what == EMPTY => Rest::Empty,
        _ => Rest::Gap(note(ctx, key, stop)),
    }
}

/// The gap of a law that is not done.
pub(super) fn refused(law: &Bound, sort: &str, text: &str) -> GapNote {
    GapNote {
        at: law.key.clone(),
        sort: sort.to_string(),
        text: text.to_string(),
    }
}

fn refusal(law: &Bound, sort: &str, text: &str) -> Rest {
    Rest::Gap(refused(law, sort, text))
}

/// One amount for each flow, per second in a running row (`rates`).
///
/// `start` are the conditions as they stood at the start of the step. Leaves without a ramp and every `if` of a rate ([`Flags::sides`]) count as
/// they are given and not as they are at this instant: a step that ends at the very ms at which a condition changes is worked out wholly on
/// the side on which it began, and a slope is never taken across a jump. An `if` inside a formula of the library is not among them.
///
/// * For a running row all are multiplied by one factor: the least of the ramp (the leaves with a ramp count margin / (1e-3 size) cut to 0..1
///   ([`ramp`]), the others 0 or 1, and `and` / `or` take the least / the most; a leaf that cannot be worked out counts 0), of
///   x / (x + 0.01 scale) for each store in `stock` that gives in a flow that fades or carries energy, and of T - 0.001 for a giver of heat
///   below 1.001 K. What the row itself brings to such a store counts against what it takes ([`left_of`]).
///   So a push fades near the end of its payer only while it drives: only then its [`What::Work`] gives. One that starts from rest drives too
///   ([`drawn`]). A fixed payer has no end.
/// * A turn without `reverse` below 0 (more than 1e-30): `would run its reaction backwards`.
/// * A running row of which a sent value has no number does nothing.
/// * A push whose payer is heat may only brake, whatever the book says of the second law: with r its rate and dv the speed against the other (against 0
///   without one), r dv above 1e-12 |r|, or any r at dv = 0, is `would make motion out of heat`.
/// * A push on or against a node whose inertia is its mass and that holds none here: `an inertia must stay above zero`. [`NO_MASS`] only keeps the
///   division finite, so its rate means nothing. This holds at every instant, not only at the start of a step: a node that runs empty inside
///   a step makes the solver try a shorter one. Moved mass alone may fill an empty node.
/// * Mass that goes up while nobody pays ([`Bound::lifts`] above 0): `lifts mass and nobody pays for it; say "by" in the move`; for a law with a
///   turn there follows `, and let the gas of a turn stay in "a" until a move takes it up`.
/// * The second law (lines 975-978), unless the book switches it off: the sum over the heat passes that are not `free` of amount / T of the taker minus amount /
///   T of the giver must not be below 0 (slack as in the prototype): `would make heat run uphill without enough work to pay for it`. The
///   temperature of an empty taker is not known; the law acts only if it is right whatever that temperature is, else it rests. The work
///   of a push and what moved mass brings are `free` passes and do not count.
pub fn rates(
    at: &Point<'_>,
    law: &Bound,
    start: &Flags,
    stack: &mut Vec<f64>,
) -> Result<Vec<f64>, Rest> {
    rates_seen(at, &Seen::nothing(), law, start, stack)
}

/// [`rates`] for one law of several at the same instant, which share what they have `seen` there.
pub(super) fn rates_seen(
    at: &Point<'_>,
    seen: &Seen,
    law: &Bound,
    start: &Flags,
    stack: &mut Vec<f64>,
) -> Result<Vec<f64>, Rest> {
    let once = Once { at, seen };
    let part = if law.leaves.iter().any(|l| l.ramp) {
        let mut parts = Vec::with_capacity(law.leaves.len());
        for (i, leaf) in law.leaves.iter().enumerate() {
            parts.push(match leaf.ramp {
                true => ramp(&once, leaf, stack),
                false if start.leaves.get(i).copied().unwrap_or(false) => 1.0,
                false => 0.0,
            });
        }
        share(&law.when, &parts)
    } else {
        1.0
    };
    if part == 0.0 {
        return Ok(vec![0.0; law.flows.len()]);
    }
    let lib = &at.ctx.book.library;
    let env = OnSide::new(&once, start.sides.as_deref());
    let mut out = Vec::with_capacity(law.flows.len());
    for f in &law.flows {
        let r = run(lib, &f.rate, &env, &[], stack);
        let r = r.map_err(|stop| rest(at.ctx, &law.key, stop))?;
        let one_way = matches!(f.what, What::Turn { reverse: false, .. });
        if one_way && r < -1e-30 {
            return Err(refusal(
                law,
                "backwards",
                "would run its reaction backwards",
            ));
        }
        out.push(if one_way { r.max(0.0) } else { r });
    }
    if law.pulse == Pulse::Running {
        // What it sends belongs to it: energy must not go off with nobody told. An event looks at it by itself.
        for code in law.sends.iter().flat_map(|s| &s.with) {
            run(lib, code, &once, &[], stack).map_err(|stop| rest(at.ctx, &law.key, stop))?;
        }
    }
    for code in &law.lifts {
        let x = run(lib, code, &env, &[], stack).map_err(|stop| rest(at.ctx, &law.key, stop))?;
        if x > 0.0 {
            let turns = law
                .flows
                .iter()
                .any(|f| matches!(f.what, What::Turn { .. }));
            let why = if turns { UNPAID_TURN } else { UNPAID_MOVE };
            return Err(refusal(law, "lift", why));
        }
    }
    if pushes_nothing(at, law, &out).map_err(|stop| rest(at.ctx, &law.key, stop))? {
        return Err(refusal(law, "inertia", NO_INERTIA));
    }
    if makes_motion_of_heat(at, law, &out) {
        return Err(refusal(law, "motion", MOTION_OUT_OF_HEAT));
    }
    if at.ctx.book.settings.law_of_heat {
        second_law(&once, law, &out, stack)?;
    }
    if law.pulse == Pulse::Running {
        let z = fading(&once, law, &out, stack)?.min(part);
        if z != 1.0 {
            out.iter_mut().for_each(|r| *r *= z);
        }
    }
    Ok(out)
}

/// How far a leaf has risen above its threshold, 0 to 1.
///
/// The ramp is [`RAMP`] of the size of the two sides wide. Beside 0 that size goes to 0 together with the margin, and the ramp alone would be a
/// jump: 0 at 0, and 1 at the first grain. A slope taken across it says nothing, and a step built on that slope does nothing and shows no
/// error. So the ramp is never narrower than [`least_width`]. A threshold beside 0 that is a number of its own ([`Leaf::threshold`]) bounds this:
/// with [`MOST_RAMP`] of it to spare the row is whole, however large the scales of the stores are.
fn ramp(once: &Once<'_>, leaf: &Leaf, stack: &mut Vec<f64>) -> f64 {
    let at = once.at;
    let lib = &at.ctx.book.library;
    let margin = run(lib, &leaf.margin, once, &[], stack);
    let size = run(lib, &leaf.size, once, &[], stack);
    let (Ok(margin), Ok(size)) = (margin, size) else {
        return 0.0;
    };
    let above = if leaf.below { -margin } else { margin };
    if above > 0.0 {
        let mut least = least_width(at, leaf, margin, stack);
        if let Some(code) = &leaf.threshold {
            match run(lib, code, once, &[], stack) {
                Ok(c) if c != 0.0 => least = least.min(MOST_RAMP * c.abs()),
                Ok(_) => {}
                Err(_) => return 0.0,
            }
        }
        (above / least.max(RAMP * size)).min(1.0)
    } else {
        0.0
    }
}

/// How much the margin of a leaf changes if [`LEAST_RAMP`] of its scale comes into every store that it reads and that moves ([`moves`]): gauge by
/// gauge, all changes added, so that two that are compared do not cancel. A gauge beside which the margin has no value adds nothing.
///
/// What no running row changes, such as what a node hears, stands still in a step. No slope is taken across it, so it needs no width.
///
/// A temperature is left out. It does not go to 0 with what is in the stores, and some more stuff at the same heat would be another
/// temperature.
fn least_width(at: &Point<'_>, leaf: &Leaf, margin: f64, stack: &mut Vec<f64>) -> f64 {
    let ops = leaf.margin.ops();
    let mut sum = 0.0;
    for (i, op) in ops.iter().enumerate() {
        let Op::Slot(n) = op else { continue };
        if ops[..i].contains(op) {
            continue;
        }
        let Ok(gauge) = gauge(at.ctx, *n) else {
            continue;
        };
        if gauge.is_clock() || matches!(gauge, Gauge::Temperature(_)) {
            continue;
        }
        let more = More { at, gauge: *n };
        if let Ok(x) = run(&at.ctx.book.library, &leaf.margin, &more, &[], stack) {
            sum += (x - margin).abs();
        }
    }
    sum
}

/// Does a running row change this store? Only then the solver takes slopes across it.
fn moves(ctx: &Ctx<'_>, s: SlotId) -> bool {
    seat(ctx, s).is_some_and(|seat| {
        let island = ctx.binding.islands.get(seat.island);
        island.is_some_and(|i| i.moving.contains(&seat.place))
    })
}

/// The same point, but one gauge finds [`LEAST_RAMP`] of its scale more in every store that moves.
struct More<'a> {
    at: &'a Point<'a>,
    gauge: u32,
}

impl Env<f64> for More<'_> {
    fn slot(&self, n: u32) -> Result<f64, Stop> {
        if n == self.gauge {
            gauge(self.at.ctx, n)?.read::<f64, _>(self)
        } else {
            self.at.slot(n)
        }
    }
}

impl Reader<f64> for More<'_> {
    fn level(&self, s: SlotId) -> Result<f64, Stop> {
        let ctx = self.at.ctx;
        let row = ctx.stores.row(s).filter(|_| moves(ctx, s));
        Ok(self.at.level(s)? + LEAST_RAMP * row.map_or(0.0, |r| r.scale))
    }
    fn since(&self, born_ms: Ms) -> Result<f64, Stop> {
        self.at.since(born_ms)
    }
    fn phase(&self, length_ms: Ms) -> Result<f64, Stop> {
        self.at.phase(length_ms)
    }
}

fn share(g: &Gate, parts: &[f64]) -> f64 {
    match g {
        Gate::Fixed(true) => 1.0,
        Gate::Fixed(false) => 0.0,
        Gate::Leaf(i) => parts.get(*i).copied().unwrap_or(0.0),
        Gate::And(v) => v.iter().map(|g| share(g, parts)).fold(1.0, f64::min),
        Gate::Or(v) => v.iter().map(|g| share(g, parts)).fold(0.0, f64::max),
    }
}

/// Is there a push on or against a node that moves by its mass and has none?
fn pushes_nothing(at: &Point<'_>, law: &Bound, amounts: &[f64]) -> Result<bool, Stop> {
    for (f, r) in law.flows.iter().zip(amounts) {
        let What::Push { speed, other, .. } = &f.what else {
            continue;
        };
        if *r == 0.0 {
            continue;
        }
        for s in std::iter::once(*speed).chain(*other) {
            let island = seat(at.ctx, s).and_then(|seat| at.ctx.binding.islands.get(seat.island));
            let mover = island.and_then(|isl| isl.movers.iter().find(|m| m.speed == s));
            let Some(inertia) = mover.map(|m| &m.inertia) else {
                continue;
            };
            let by_mass = matches!(inertia, Inertia::Read(Gauge::Mass(_)));
            if by_mass && inertia.read(at)? <= NO_MASS {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The speed that a push acts on, against the other one (against 0 without one).
fn apart(at: &Point<'_>, speed: SlotId, other: Option<SlotId>) -> f64 {
    let of = |s: SlotId| level(at.ctx, at.values, s);
    of(speed) - other.map_or(0.0, of)
}

/// Would a push drive that is paid by heat?
fn makes_motion_of_heat(at: &Point<'_>, law: &Bound, amounts: &[f64]) -> bool {
    law.flows.iter().zip(amounts).any(|(f, r)| {
        let What::Push {
            speed,
            other,
            from_heat: true,
            ..
        } = &f.what
        else {
            return false;
        };
        let dv = apart(at, *speed, *other);
        *r != 0.0 && (dv == 0.0 || r * dv > 1e-12 * r.abs())
    })
}

fn second_law(
    once: &Once<'_>,
    law: &Bound,
    amounts: &[f64],
    stack: &mut Vec<f64>,
) -> Result<(), Rest> {
    let at = once.at;
    let (mut sum, mut size, mut unknown) = (0.0, 0.0, false);
    for h in law.heat.iter().filter(|h| !h.free) {
        let r = amounts.get(h.flow).copied().unwrap_or(0.0);
        if r == 0.0 {
            continue;
        }
        for (code, gain) in [(&h.from, -r), (&h.to, r)] {
            let Some(code) = code else { continue };
            let t = match run(&at.ctx.book.library, code, once, &[], stack) {
                Ok(t) => t,
                Err(Stop::Math(what)) if what == EMPTY => 0.0,
                Err(stop) => return Err(rest(at.ctx, &law.key, stop)),
            };
            if t > 0.0 {
                sum += gain / t;
                size += (gain / t).abs();
            } else if gain > 0.0 {
                unknown = true;
            } else {
                return Err(Rest::Empty);
            }
        }
    }
    let most = amounts.iter().fold(0.0, |m: f64, r| m.max(r.abs()));
    if sum >= -1e-9 * size - 1e-12 * most / T0 {
        Ok(())
    } else if unknown {
        Err(Rest::Empty)
    } else {
        Err(refusal(
            law,
            "uphill",
            "would make heat run uphill without enough work to pay for it",
        ))
    }
}

/// How much of a running row that does `amounts` is left near the end of the store `s`.
///
/// With f = x / (x + [`FADE`] scale), where x is what is there, a row that only takes does the share f of what it says. What it brings to the same store in the
/// same instant pays for a part of what it takes, so it needs less of the store: f x taken / (taken - brought), at most 1. So never more than f x
/// taken leaves the store, and that goes to 0 with it. A row that brings as much as it takes does not need the store at all. Else a
/// store that starts empty would hold back the very push that fills it, for ever.
fn left_of(at: &Point<'_>, law: &Bound, amounts: &[f64], s: SlotId, scale: f64) -> f64 {
    let x = level(at.ctx, at.values, s).max(0.0);
    let f = x / (x + FADE * scale);
    let (mut taken, mut brought) = (0.0, 0.0);
    for (flow, r) in law.flows.iter().zip(amounts) {
        reach(&flow.what, |store, n| {
            if store == s {
                taken += (-n * r).max(0.0);
                brought += (n * r).max(0.0);
            }
        });
    }
    if brought == 0.0 {
        return f;
    }
    let lacks = taken - brought;
    if lacks <= EVEN * taken {
        1.0
    } else {
        (f * taken / lacks).min(1.0)
    }
}

/// The amounts by which [`fading`] sees who gives. They are those of the law but for a push at the relative speed 0. Its work is 0
/// there, but whichever way it pushes, it drives as soon as anything moves that way. So its payer counts as giving at rest too. Else the
/// push would be whole at rest and faded right beside it, and the slope between the two would be a jump over nearly nothing.
///
/// A speed below the least normal f64 is rest too: it has lost its digits, and no share of a push could bring it to 0.
fn drawn<'r>(at: &Point<'_>, law: &Bound, amounts: &'r [f64]) -> Cow<'r, [f64]> {
    let mut out = Cow::Borrowed(amounts);
    // The push whose flows come now, if it starts from rest. The work that its taker gets is the last of them.
    let mut starts = 0.0;
    for (i, (f, r)) in law.flows.iter().zip(amounts).enumerate() {
        match &f.what {
            What::Push { speed, other, .. } => {
                starts = if apart(at, *speed, *other).abs() < f64::MIN_POSITIVE {
                    r.abs()
                } else {
                    0.0
                };
            }
            What::Follow { .. } => {}
            What::Work { gives: true, .. } if starts != 0.0 => out.to_mut()[i] = starts,
            What::Work { .. }
            | What::Pair { .. }
            | What::Turn { .. }
            | What::State { .. }
            | What::Way { .. } => starts = 0.0,
        }
    }
    out
}

/// How much of a running row is left near an empty store and near 0 K.
fn fading(
    once: &Once<'_>,
    law: &Bound,
    amounts: &[f64],
    stack: &mut Vec<f64>,
) -> Result<f64, Rest> {
    let at = once.at;
    let drawn = drawn(at, law, amounts);
    let mut z: f64 = 1.0;
    for (f, r) in law.flows.iter().zip(drawn.iter()) {
        if !(f.fade || is_energy(at.ctx, &f.what)) {
            continue;
        }
        reach(&f.what, |s, n| {
            if !(n * r < 0.0 && law.stock.contains(&s)) {
                return;
            }
            if let Some(row) = at.ctx.stores.row(s).filter(|row| !row.fixed) {
                z = z.min(left_of(at, law, amounts, s, row.scale));
            }
        });
    }
    for h in &law.heat {
        let r = drawn.get(h.flow).copied().unwrap_or(0.0);
        let giver = if r > 0.0 { &h.from } else { &h.to };
        let Some(code) = giver.as_ref().filter(|_| r != 0.0) else {
            continue;
        };
        let t = run(&at.ctx.book.library, code, once, &[], stack)
            .map_err(|stop| rest(at.ctx, &law.key, stop))?;
        if t < COLD {
            z = z.min((t - 1e-3).max(0.0));
        }
    }
    Ok(z)
}

/// The store whose end holds a running row at 0 although it says more than 0. None: no empty store does.
pub(in crate::run) fn empty_payer(
    at: &Point<'_>,
    law: &Bound,
    stack: &mut Vec<f64>,
) -> Option<SlotId> {
    let lib = &at.ctx.book.library;
    let amounts = law.flows.iter().map(|f| run(lib, &f.rate, at, &[], stack));
    let amounts: Vec<f64> = amounts.collect::<Result<_, _>>().ok()?;
    let drawn = drawn(at, law, &amounts);
    let mut found = None;
    for (f, r) in law.flows.iter().zip(drawn.iter()) {
        if !(f.fade || is_energy(at.ctx, &f.what)) {
            continue;
        }
        reach(&f.what, |s, n| {
            let row = at.ctx.stores.row(s).filter(|row| !row.fixed);
            let gives = n * r < 0.0 && law.stock.contains(&s);
            if let (None, true, Some(row)) = (found, gives, row) {
                if left_of(at, law, &amounts, s, row.scale) == 0.0 {
                    found = Some(s);
                }
            }
        });
    }
    found
}

#[cfg(test)]
mod tests;
