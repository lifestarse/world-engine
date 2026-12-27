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
    let part = if law.leaves.iter().any(|l| l.ramp) {
        let mut parts = Vec::with_capacity(law.leaves.len());
        for (i, leaf) in law.leaves.iter().enumerate() {
            parts.push(match leaf.ramp {
                true => ramp(at, leaf, stack),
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
    let env = OnSide::new(at, start.sides.as_deref());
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
            run(lib, code, at, &[], stack).map_err(|stop| rest(at.ctx, &law.key, stop))?;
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
        second_law(at, law, &out, stack)?;
    }
    if law.pulse == Pulse::Running {
        let z = fading(at, law, &out, stack)?.min(part);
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
fn ramp(at: &Point<'_>, leaf: &Leaf, stack: &mut Vec<f64>) -> f64 {
    let lib = &at.ctx.book.library;
    let margin = run(lib, &leaf.margin, at, &[], stack);
    let size = run(lib, &leaf.size, at, &[], stack);
    let (Ok(margin), Ok(size)) = (margin, size) else {
        return 0.0;
    };
    let above = if leaf.below { -margin } else { margin };
    if above > 0.0 {
        let mut least = least_width(at, leaf, margin, stack);
        if let Some(code) = &leaf.threshold {
            match run(lib, code, at, &[], stack) {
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
    at: &Point<'_>,
    law: &Bound,
    amounts: &[f64],
    stack: &mut Vec<f64>,
) -> Result<(), Rest> {
    let (mut sum, mut size, mut unknown) = (0.0, 0.0, false);
    for h in law.heat.iter().filter(|h| !h.free) {
        let r = amounts.get(h.flow).copied().unwrap_or(0.0);
        if r == 0.0 {
            continue;
        }
        for (code, gain) in [(&h.from, -r), (&h.to, r)] {
            let Some(code) = code else { continue };
            let t = match run(&at.ctx.book.library, code, at, &[], stack) {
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
fn drawn(at: &Point<'_>, law: &Bound, amounts: &[f64]) -> Vec<f64> {
    let mut out = amounts.to_vec();
    // The push whose flows come now, if it starts from rest. The work that its taker gets is the last of them.
    let mut starts = 0.0;
    for (f, r) in law.flows.iter().zip(&mut out) {
        match &f.what {
            What::Push { speed, other, .. } => {
                starts = if apart(at, *speed, *other).abs() < f64::MIN_POSITIVE {
                    r.abs()
                } else {
                    0.0
                };
            }
            What::Follow { .. } => {}
            What::Work { gives: true, .. } if starts != 0.0 => *r = starts,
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
fn fading(at: &Point<'_>, law: &Bound, amounts: &[f64], stack: &mut Vec<f64>) -> Result<f64, Rest> {
    let drawn = drawn(at, law, amounts);
    let mut z: f64 = 1.0;
    for (f, r) in law.flows.iter().zip(&drawn) {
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
        let t = run(&at.ctx.book.library, code, at, &[], stack)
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
    for (f, r) in law.flows.iter().zip(&drawn) {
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
mod tests {
    use super::super::super::bind::Binding;
    use super::super::super::place::Places;
    use super::super::super::signal::Signals;
    use super::super::super::store::Stores;
    use super::*;
    use crate::thing::Thing;
    use crate::{check, Book, Sources, World};
    use serde_json::{json, Value};
    use std::sync::Arc;

    /// A book with these laws, and the thing `t` with the one node `a`.
    fn checked(laws: Value, node: Value) -> (Book, Thing) {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {"x": ["1", "a number"], "y": ["1", "another number"]},
            "kinds": {
                "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
                "k2": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}
            },
            "reactions": [{"id": "r1", "by": ["turns"], "turn": {"k1": -1, "k2": 1}}],
            "laws": laws
        });
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        let things = json!({"t": {"nodes": {"a": node}}});
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        (c.book.unwrap(), c.things["t"].clone())
    }

    /// A law that a reaction names, so that every book here has one. At `a.x` below -1e9 it would act.
    fn turns() -> Value {
        json!({"id": "turns", "on": ["a", "r"], "when": "a.x<-1e9", "do": [{"turn": "0 kg s^-1"}]})
    }

    /// A world with one law more than [`turns`], after `until` ms.
    fn world(law: Value, node: Value, tol: f64, until: Ms) -> World {
        ran(json!([turns(), law]), node, tol, until)
    }

    fn ran(laws: Value, node: Value, tol: f64, until: Ms) -> World {
        let (book, thing) = checked(laws, node);
        let mut w = World::new(Arc::new(book), tol).unwrap();
        w.place("t", &thing).unwrap();
        w.look(until).unwrap()
    }

    fn told(w: &World) -> Vec<String> {
        let all = w.gaps().map(|g| &g.note);
        all.map(|n| format!("{} {}: {}", n.at, n.sort, n.text))
            .collect()
    }

    fn get(w: &World, word: &str) -> f64 {
        w.get("t.a", word).unwrap().unwrap().value
    }

    fn done(w: &World) -> Vec<bool> {
        w.events().iter().map(|e| e.done).collect()
    }

    /// The gaps, and what the event has added to `y`, after 10 s with this condition.
    fn after(when: &str, x: &str) -> (Vec<String>, f64) {
        let adds = json!({"id": "adds", "on": ["a"], "event": true, "when": when, "do": [{"state": "a.y", "by": "1"}]});
        let node = json!({"stuff": {"k1": "0 kg"}, "state": {"x": x, "y": "0"}});
        let w = world(adds, node, World::TOLERANCE, 10_000);
        (told(&w), get(&w, "y"))
    }

    fn at<'a>(ctx: &'a Ctx<'a>, values: &'a [f64]) -> Point<'a> {
        Point {
            ctx,
            values,
            at_ms: 0,
        }
    }

    #[test]
    fn a_rate_keeps_the_sides_on_which_the_step_began() {
        let law = json!({"id": "picks", "on": ["a"], "do": [
            {"state": "a.x", "by": "-if(a.x>1, if(a.y>1, 3 s^-1, 5 s^-1), 7 s^-1)"},
            {"state": "a.y", "by": "a.x*if(a.y>1, 11 s^-1, 13 s^-1)"}
        ]});
        let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "2", "y": "0"}});
        let (book, thing) = checked(json!([turns(), law]), node);
        let (mut places, mut stores) = (Places::default(), Stores::default());
        places.add(&book, &mut stores, "t", &thing, 0).unwrap();
        let binding = Binding::make(&book, &mut places, &mut stores).unwrap();
        let ctx = Ctx {
            book: &book,
            binding: &binding,
            stores: &stores,
            signals: &Signals::default(),
            tol: World::TOLERANCE,
        };
        let law = binding.laws.iter().find(|l| l.law == "picks").unwrap();
        let slots = &binding.islands.get(0).unwrap().slots;
        let point = |x: f64, y: f64| -> Vec<f64> {
            let mut values: Vec<f64> = slots.iter().map(|s| stores.value(*s)).collect();
            for (name, v) in [("t.a.x", x), ("t.a.y", y)] {
                let slot = stores.find(name).unwrap();
                values[seat(&ctx, slot).unwrap().place] = v;
            }
            values
        };
        let (first, later) = (point(2.0, 0.0), point(0.5, 2.0));
        let mut stack = Vec::new();
        let start = flags(&at(&ctx, &first), law, &mut stack);
        assert_eq!(start.sides, Some(vec![true, false, false]));
        let held = rates(&at(&ctx, &later), law, &start, &mut stack);
        assert_eq!(held, Ok(vec![-5.0, 6.5]));
        // A step that begins there takes the other sides.
        let start = flags(&at(&ctx, &later), law, &mut stack);
        assert_eq!(start.sides, Some(vec![false, true]));
        let fresh = rates(&at(&ctx, &later), law, &start, &mut stack);
        assert_eq!(fresh, Ok(vec![-7.0, 5.5]));
    }

    /// The rates of a law of this book at the thing `t` of the one node `a`, if these words of it have these values.
    fn rates_of(book: &Value, node: &Value, law: &str, words: &[(&str, f64)]) -> Vec<f64> {
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        let things = json!({"t": {"nodes": {"a": node}}});
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let (book, thing) = (c.book.unwrap(), c.things["t"].clone());
        let (mut places, mut stores) = (Places::default(), Stores::default());
        places.add(&book, &mut stores, "t", &thing, 0).unwrap();
        let binding = Binding::make(&book, &mut places, &mut stores).unwrap();
        let ctx = Ctx {
            book: &book,
            binding: &binding,
            stores: &stores,
            signals: &Signals::default(),
            tol: World::TOLERANCE,
        };
        let mut laws = binding.laws.numbered();
        let (_, place, law) = laws.find(|(_, _, l)| l.law == law).unwrap();
        let island = binding.islands.iter().find(|i| i.laws.contains(&place));
        let slots = island.unwrap().slots.iter();
        let mut values: Vec<f64> = slots.map(|s| stores.value(*s)).collect();
        for (word, x) in words {
            let slot = stores.find(&format!("t.a.{word}")).unwrap();
            values[seat(&ctx, slot).unwrap().place] = *x;
        }
        let mut stack = Vec::new();
        let start = flags(&at(&ctx, &values), law, &mut stack);
        rates(&at(&ctx, &values), law, &start, &mut stack).unwrap()
    }

    /// The rate of a push of 5 N on 1 kg at this speed. `by` pays: a store that is nearly empty, or the heat of a node at 0.5 K.
    fn pushed_at(force: &str, by: &str, speed: f64) -> f64 {
        let book = json!({
            "world": {"T_air": "300 K"},
            "motions": {"x": {"speed": "vx", "inertia": "m"}},
            "words": {
                "x": ["m", "place"], "vx": ["m s^-1", "speed"], "held": ["J", "what is stored"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [{"id": "pushes", "on": ["a"], "makes_work": "for the test", "do": [
                {"push": force, "along": "x", "by": by, "to": "a"}
            ]}]
        });
        let node = json!({
            "T": "0.5 K", "stuff": {"k1": "1 kg"}, "energy": {"held": "1e-6 J"},
            "state": {"x": "0 m", "vx": "0 m s^-1"}
        });
        rates_of(&book, &node, "pushes", &[("vx", speed)])[0]
    }

    #[test]
    fn a_push_from_rest_fades_as_one_that_drives() {
        for by in ["a.held", "a"] {
            for (force, sign) in [("5 N", 1.0), ("-5 N", -1.0)] {
                let rest = pushed_at(force, by, 0.0);
                assert!(
                    rest * sign > 0.0 && rest.abs() < 4.0,
                    "{by} {force}: {rest}"
                );
                assert_eq!(rest, pushed_at(force, by, sign * 1e-9), "{by} {force}");
                // One that brakes takes nothing from its payer.
                assert_eq!(pushed_at(force, by, -sign * 1e-9), sign * 5.0);
            }
        }
        for sign in [1.0, -1.0] {
            // So little is no speed any more.
            let force = if sign > 0.0 { "5 N" } else { "-5 N" };
            let rest = pushed_at(force, "a.held", 0.0);
            for speed in [5e-324, -5e-324, -1e-310] {
                assert_eq!(pushed_at(force, "a.held", sign * speed), rest);
            }
        }
    }

    #[test]
    fn what_a_row_brings_to_a_store_pays_for_what_it_takes() {
        // f is 1/2 where 0.01 J are left, because the scale of the store is 1 J.
        let at = |takes: &str, brings: &str, held: f64| {
            let book = json!({
                "world": {"T_air": "300 K"},
                "words": {"held": ["J", "what is stored"], "deep": ["J", "what is stored elsewhere"]},
                "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
                "laws": [{"id": "turns_over", "on": ["a"], "do": [
                    {"energy": takes, "from": "a.held", "to": "a.deep"},
                    {"energy": brings, "from": "a.deep", "to": "a.held"}
                ]}]
            });
            let node = json!({"stuff": {"k1": "1 kg"}, "energy": {"held": "1 J", "deep": "1e6 J"}});
            rates_of(&book, &node, "turns_over", &[("E.held", held)])
        };
        let near = |got: Vec<f64>, want: [f64; 2]| {
            assert_eq!(got.len(), 2);
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 1e-6, "{got:?} is not {want:?}");
            }
        };
        near(at("3 W", "0 W", 0.01), [1.5, 0.0]);
        // It needs only 2 of its 3 W from the store: 1/2 x 3 / 2.
        near(at("3 W", "1 W", 0.01), [2.25, 0.75]);
        near(at("3 W", "2.9 W", 0.01), [3.0, 2.9]);
        near(at("3 W", "3 W", 0.0), [3.0, 3.0]);
        near(at("3 W", "4 W", 0.0), [3.0, 4.0]);
        // One that needs something gets nothing from an empty store.
        near(at("3 W", "1 W", 0.0), [0.0, 0.0]);
    }

    /// Two bodies of 1 kg with a spring of 2 N/m that starts slack, with nothing in its store. One moves with 1 m/s.
    #[test]
    fn a_spring_that_starts_slack_is_filled_by_the_push_that_brakes() {
        let book = json!({
            "world": {"T_air": "300 K"},
            "motions": {"x": {"speed": "vx", "inertia": "m"}},
            "words": {
                "x": ["m", "place"], "vx": ["m s^-1", "speed"], "wound": ["J", "energy in the spring"],
                "stiff": ["kg s^-2", "force for each metre"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [{"id": "springs", "on": ["a", "b"], "let": {"S": "l.stiff*(b.x-a.x)"}, "do": [
                {"push": "S", "along": "x", "of": "a", "by": "a.wound"},
                {"push": "-S", "along": "x", "of": "b", "by": "a.wound"}
            ]}]
        });
        let body = |v: &str| json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0 m", "vx": v}});
        let mut a = body("0 m s^-1");
        a["energy"] = json!({"wound": "0 J"});
        let link = json!({"a": "a", "b": "b", "par": {"stiff": "2 kg s^-2"}});
        let thing = json!({"nodes": {"a": a, "b": body("1 m s^-1")}, "links": [link]});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &json!({"t": thing}).to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let book = Arc::new(c.book.unwrap());
        for (tol, off) in [(World::TOLERANCE, 5e-3), (0.001, 5e-4)] {
            let mut w = World::new(book.clone(), tol).unwrap();
            w.place("t", &c.things["t"]).unwrap();
            for ms in [500, 1000] {
                w.run_to(ms).unwrap();
                // Beside their common 0.5 m/s they swing with sqrt(2 x 2 N/m / 1 kg) = 2 in a second.
                let turned = 2.0 * seconds(ms);
                let v = 0.5 * (1.0 - math::cos(turned));
                let wound = 0.25 * math::powi(math::sin(turned), 2);
                let of = |node: &str, word: &str| w.get(node, word).unwrap().unwrap().value;
                for (got, want) in [
                    (of("t.a", "vx"), v),
                    (of("t.b", "vx"), 1.0 - v),
                    (of("t.a", "wound"), wound),
                ] {
                    assert!(
                        (got - want).abs() < off,
                        "{ms} ms at {tol}: {got} not {want}"
                    );
                }
            }
            assert!(w.books().unwrap().is_zero());
            assert_eq!(told(&w), Vec::<String>::new());
        }
    }

    #[test]
    fn a_ramp_does_not_become_a_jump_beside_0() {
        // The scale of both states is 1e-3, so the ramp is at least 1e-7 wide for each.
        let part = |when: &str, x: f64, y: f64| {
            let book = json!({
                "world": {"T_air": "300 K"},
                "words": {"x": ["1", "a number"], "y": ["1", "another number"], "rose": ["1", "what is changed"]},
                "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
                "laws": [
                    {"id": "adds", "on": ["a"], "when": when, "do": [{"state": "a.rose", "by": "1 s^-1"}]},
                    // Only what a running row changes needs a width.
                    {"id": "stirs", "on": ["a"], "do": [
                        {"state": "a.x", "by": "1 s^-1"}, {"state": "a.y", "by": "1 s^-1"}
                    ]}
                ]
            });
            let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0", "y": "0", "rose": "0"}});
            rates_of(&book, &node, "adds", &[("x", x), ("y", y)])[0]
        };
        for (when, x, y, want) in [
            ("a.x>0", 0.0, 0.0, 0.0),
            ("a.x>0", 2.5e-8, 0.0, 0.25),
            ("a.x>0", 1e-6, 0.0, 1.0),
            ("a.x<0", -2.5e-8, 0.0, 0.25),
            ("a.x>a.y", 5e-8, 0.0, 0.25),
            // The half that holds more counts.
            ("a.x>0 or a.y>0", 2.5e-8, 7.5e-8, 0.75),
            ("a.x>0 and a.y>0", 2.5e-8, 7.5e-8, 0.25),
            // Far from 0 it is a thousandth of the size of both sides, as ever.
            ("a.x>1", 1.001, 0.0, 0.001 / 0.002001),
            // This one switches.
            ("a.x>=0", 0.0, 0.0, 1.0),
        ] {
            let got = part(when, x, y);
            assert!(
                (got - want).abs() < 1e-6,
                "{when} at {x}, {y}: {got} not {want}"
            );
        }
    }

    #[test]
    fn a_small_threshold_does_not_hold_a_row_back() {
        // The scale of the store is 1 J and that of what is heard 1, a million times these thresholds.
        let part = |when: &str, word: &str, x: f64| {
            let book = json!({
                "world": {"T_air": "300 K"},
                "words": {
                    "held": ["J", "what is stored"], "deep": ["J", "what is stored elsewhere"],
                    "rose": ["1", "what is changed"]
                },
                "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
                "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v"}}},
                "laws": [
                    {"id": "adds", "on": ["a"], "when": when, "do": [{"state": "a.rose", "by": "1 s^-1"}]},
                    {"id": "drains", "on": ["a"], "do": [{"energy": "1 W", "from": "a.held", "to": "a.deep"}]}
                ]
            });
            let node = json!({
                "stuff": {"k1": "1 kg"}, "energy": {"held": "0 J", "deep": "0 J"}, "state": {"rose": "0"}
            });
            rates_of(&book, &node, "adds", &[(word, x)])[0]
        };
        let (heard, held) = ("gets.hum.near", "E.held");
        for (when, word, x, want) in [
            ("a.gets.hum.near>1e-6", heard, 5e-6, 1.0),
            // It only jumps when something arrives, so beside 0 it needs no width either.
            ("a.gets.hum.near>0", heard, 1e-9, 1.0),
            ("a.gets.hum.near>1e-6", heard, 1.001e-6, 0.001 / 0.002001),
            ("a.held>1e-6 J", held, 1e-5, 1.0),
            ("1e-6 J<a.held", held, 1e-5, 1.0),
            ("a.held<1e-6 J", held, 5e-7, 1.0),
            // The band is a tenth of the threshold wide.
            ("a.held>1e-6 J", held, 1.025e-6, 0.25),
            ("a.held<1e-6 J", held, 0.975e-6, 0.25),
            // It is the number that is compared with, whatever stands on the other side.
            ("a.held/a.m>1e-6 J kg^-1", held, 1e-5, 1.0),
            // Beside 0 it is 1e-4 of the scale of the store.
            ("a.held>0 J", held, 2.5e-5, 0.25),
        ] {
            let got = part(when, word, x);
            assert!((got - want).abs() < 1e-6, "{when} at {x}: {got} not {want}");
        }
    }

    /// 100 t lose 20 kW and freeze a little below 273.15 K. The first grain of ice makes the other half of the condition true.
    #[test]
    fn a_row_with_two_ways_to_hold_freezes_at_once_whichever_stands_first() {
        for when in ["a.T<r.T_f or a.kg.k2>0 kg", "a.kg.k2>0 kg or a.T<r.T_f"] {
            let book = json!({
                "world": {"T_air": "300 K"},
                "kinds": {
                    "k1": {"of": {"e": 1}, "c_p": "4000 J kg^-1 K^-1"},
                    "k2": {"of": {"e": 1}, "h": "-3.34e5 J kg^-1", "c_p": "4000 J kg^-1 K^-1"}
                },
                "reactions": [{
                    "id": "r1", "by": ["freezes"], "turn": {"k1": -1, "k2": 1}, "reverse": true,
                    "num": {"T_f": "273.15 K", "film": "5e5 W K^-1"}
                }],
                "laws": [
                    {"id": "freezes", "on": ["a", "r"], "when": when, "do": [{"turn": "r.film*(r.T_f-a.T)/q"}]},
                    {"id": "cools", "on": ["a"], "outside": "for the test", "makes_work": "for the test", "do": [
                        {"energy": "20000 W", "from": "a", "to": "w"}
                    ]}
                ]
            });
            for start in ["273.2 K", "273.149 K", "273.1 K"] {
                let mut s = Sources::default();
                s.add("book", &book.to_string()).unwrap();
                let node = json!({"T": start, "stuff": {"k1": "100000 kg"}});
                let things = json!({"t": {"nodes": {"a": node}}});
                s.add("things", &things.to_string()).unwrap();
                let c = check(&s, false);
                assert!(c.ok(), "{:?}", c.first_fault());
                let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
                w.place("t", &c.things["t"]).unwrap();
                let first = get(&w, "T");
                w.run_to(10_000_000).unwrap();
                // 20 kW go through the film at 0.04 K. What was lost comes out of the ice but for what cooled the whole.
                let last = 273.15 - 0.04;
                let ice = (2e8 - 4e8 * (first - last)) / 3.34e5;
                let (t, got) = (get(&w, "T"), get(&w, "kg.k2"));
                assert!((t - last).abs() < 0.02, "{when} from {start}: {t} K");
                assert!(
                    (got - ice).abs() < 25.0,
                    "{when} from {start}: {got} kg not {ice}"
                );
                assert_eq!(told(&w), Vec::<String>::new());
            }
        }
    }

    /// If the sides were asked for again beside the threshold, the slope there would be a jump over nearly nothing, and x would stand still.
    #[test]
    fn a_store_that_falls_slowly_through_the_threshold_of_an_if_goes_on() {
        let law = json!({"id": "falls", "on": ["a"], "do": [
            {"state": "a.x", "by": "-if(a.x>1, 0.001 s^-1, 0.0001 s^-1)"}
        ]});
        let until = 9_937_100;
        for tol in [World::TOLERANCE, 0.001] {
            for x in [1.9371, 1.5, 1.2345, 1.0] {
                let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": x.to_string()}});
                let w = world(law.clone(), node, tol, until);
                // 0.001 in a second down to 1, then a tenth of that.
                let slow = seconds(until) - (x - 1.0) / 0.001;
                let (got, want) = (get(&w, "x"), 1.0 - 0.0001 * slow);
                // A change so near the end of a step that it costs less than a state may be off (its scale is 1e-3) may be passed over;
                // one that is not is placed to the ms.
                let off = tol * (1e-3 + 1e-3 * x) + 0.001 * 0.001;
                assert!((got - want).abs() <= off, "{x} at {tol}: {got} not {want}");
                assert!(w.work().0 < 60, "{x} at {tol}: {} steps", w.work().0);
                assert_eq!(told(&w), Vec::<String>::new());
            }
        }
    }

    #[test]
    fn a_reaction_that_would_run_backwards_is_a_gap_and_nothing_turns() {
        let laws = json!([{"id": "turns", "on": ["a", "r"], "do": [{"turn": "-1e-9 kg s^-1"}]}]);
        let node = json!({"stuff": {"k1": "1 kg", "k2": "1 kg"}});
        let w = ran(laws, node, World::TOLERANCE, 10_000);
        let want = "turns@t.a:r1 backwards: would run its reaction backwards";
        assert_eq!(told(&w), [want]);
        assert_eq!((get(&w, "kg.k1"), get(&w, "kg.k2")), (1.0, 1.0));
    }

    #[test]
    fn an_event_that_would_pass_the_most_of_a_state_does_nothing() {
        let jumps = |by: &str| {
            let law = json!({"id": "jumps", "on": ["a"], "event": true, "when": "a.x<1.5", "do": [
                {"state": "a.x", "by": by}, {"state": "a.y", "by": "1"}
            ]});
            let x = json!({"value": "0", "max": 2});
            let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": x, "y": "0"}});
            world(law, node, World::TOLERANCE, 10_000)
        };
        let w = jumps("3");
        assert_eq!(
            told(&w),
            ["jumps@t.a not done: not done: t.a.x would be 3, above its max 2"]
        );
        assert_eq!((get(&w, "x"), get(&w, "y")), (0.0, 0.0));
        assert_eq!(done(&w), [false]);
        // Just as much as fits.
        let w = jumps("2");
        assert_eq!(told(&w), Vec::<String>::new());
        assert_eq!((get(&w, "x"), get(&w, "y")), (2.0, 1.0));
        assert_eq!(done(&w), [true]);
    }

    #[test]
    fn a_rate_that_cannot_be_computed_is_a_gap_and_changes_nothing() {
        let law = json!({"id": "adds", "on": ["a"], "do": [{"state": "a.x", "by": "1 s^-1/a.x"}]});
        let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0"}});
        let w = world(law, node, World::TOLERANCE, 10_000);
        let want = "adds@t.a math: cannot be computed: a division by zero";
        assert_eq!(told(&w), [want]);
        assert_eq!(get(&w, "x"), 0.0);
    }

    #[test]
    fn an_event_that_reads_the_temperature_of_something_empty_is_not_done() {
        let law = json!({"id": "adds", "on": ["a"], "event": true, "do": [{"state": "a.x", "by": "a.T/1 K"}]});
        let node = json!({"stuff": {"k1": "0 kg"}, "state": {"x": "0"}});
        let w = world(law, node, World::TOLERANCE, 10_000);
        let want = "adds@t.a not done: not done: it reads the temperature of something empty";
        assert_eq!(told(&w), [want]);
        assert_eq!((get(&w, "x"), done(&w)), (0.0, vec![false]));
    }

    /// The rate itself has a value, but twice as much is more than an f64 holds, so no step has an answer, however short.
    #[test]
    fn what_cannot_be_stepped_stands_still_and_says_so() {
        let law =
            json!({"id": "bursts", "on": ["a"], "do": [{"state": "a.x", "by": "1e308 s^-1"}]});
        let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0"}});
        let w = world(law, node, World::TOLERANCE, 3);
        assert_eq!(told(&w), ["t.a stuck: cannot be stepped"]);
        assert_eq!((w.now_ms(), get(&w, "x")), (3, 0.0));
    }

    #[test]
    fn a_condition_that_cannot_be_computed_is_a_gap() {
        let gap = |why: &str| vec![format!("adds@t.a math: cannot be computed: {why}")];
        let by_zero = "a division by zero";
        assert_eq!(after("1/a.x>0.5", "0"), (gap(by_zero), 0.0));
        assert_eq!(after("sqrt(a.x)>0.5", "-1"), (gap("sqrt"), 0.0));
        // The same condition where it has a value.
        assert_eq!(after("1/a.x>0.5", "4"), (vec![], 0.0));
        assert_eq!(after("1/a.x>0.5", "1"), (vec![], 1.0));
        // The other side decides, so the law acts and nothing is missing.
        assert_eq!(after("1/a.x>0.5 or a.x<1", "0"), (vec![], 1.0));
    }

    #[test]
    fn an_if_without_a_value_is_a_gap_only_while_the_law_acts() {
        let after = |when: &str| {
            let law = json!({"id": "adds", "on": ["a"], "when": when, "do": [
                {"state": "a.y", "by": "if(1/a.x>0.5, 1 s^-1, 2 s^-1)"}
            ]});
            let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0", "y": "0"}});
            let w = world(law, node, World::TOLERANCE, 10_000);
            (told(&w), get(&w, "y"))
        };
        let gap = "adds@t.a math: cannot be computed: a division by zero".to_string();
        assert_eq!(after("a.x>1"), (vec![], 0.0));
        assert_eq!(after("a.x<1"), (vec![gap.clone()], 0.0));
        // The condition itself has none.
        assert_eq!(after("1/a.x>1"), (vec![gap], 0.0));
    }

    #[test]
    fn the_temperature_of_something_empty_is_no_gap_but_hides_none() {
        assert_eq!(after("a.T>1 K", "0"), (vec![], 0.0));
        let (told, y) = after("a.T>1 K and 1/a.x>0.5", "0");
        assert_eq!((told.len(), y), (1, 0.0), "{told:?}");
    }
}
