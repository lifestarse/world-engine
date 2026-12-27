//! Conditions and rates at one instant (`flags`, `rates` of kernel.py), and small readings that all of a step needs.
use super::super::bind::{Bound, Gate, Leaf, Pulse, Seat, What};
use super::super::gauge::{Gauge, Reader, Warmth, EMPTY};
use super::super::store::{SlotId, Sort};
use super::super::world::GapNote;
use super::super::{Ms, T0};
use super::Ctx;
use crate::error::LawsError;
use crate::expr::run::{run, Env, Stop};
use we_core::math;

/// A running row rises over this share of the size of its threshold.
const RAMP: f64 = 1e-3;
/// A row fades when less than about this share of the scale of a store is left.
const FADE: f64 = 0.01;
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

pub(super) fn gauge<'a>(ctx: &Ctx<'a>, n: u32) -> Result<&'a Gauge, Stop> {
    let place = usize::try_from(n).ok();
    place
        .and_then(|i| ctx.binding.gauges.get(i))
        .ok_or(Stop::Math("reading a gauge that is not there"))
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
    if !(c > 1e-9 * w.capacity0 + 1e-24) {
        return None;
    }
    let bound = w.kinds.iter();
    let bound = bound.fold(0.0, |sum, (s, h, _)| sum + level(ctx, values, *s) * h);
    Some(T0 + (level(ctx, values, w.heat) - bound) / c)
}

/// Calls `f` with every store that a flow reaches, and with what comes into it for one unit of the amount.
pub(super) fn reach(what: &What, mut f: impl FnMut(SlotId, f64)) {
    match what {
        What::Pair { from, to, .. } => {
            f(*from, -1.0);
            f(*to, 1.0);
        }
        What::Turn { parts, .. } => parts.iter().for_each(|p| f(p.slot, p.n)),
        What::State { slot } => f(*slot, 1.0),
    }
}

/// Does the flow pass joules on?
pub(super) fn is_energy(ctx: &Ctx<'_>, what: &What) -> bool {
    match what {
        What::Pair { from, .. } => ctx
            .stores
            .row(*from)
            .is_some_and(|r| r.sort == Sort::Energy),
        What::Turn { .. } | What::State { .. } => false,
    }
}

/// The conditions of a law at an instant.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flags {
    /// By leaf.
    pub leaves: Vec<bool>,
    /// `when` holds, and there is something of all it eats.
    pub on: bool,
    pub ifs: Vec<bool>,
    /// A leaf left the range of a formula; told only if the law is not on.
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
    for leaf in &law.leaves {
        let margin = run(&at.ctx.book.library, &leaf.margin, at, &[], stack);
        leaves.push(match margin {
            Ok(m) => holds(leaf, m),
            Err(stop) => {
                if gap.is_none() && matches!(stop, Stop::Range { .. }) {
                    gap = Some(note(at.ctx, &law.key, stop));
                }
                false
            }
        });
    }
    let fed = |s: &SlotId| level(at.ctx, at.values, *s) > 0.0;
    Flags {
        on: gate(&law.when, &leaves) && law.eats.iter().all(fed),
        ifs: law.ifs.iter().map(|g| gate(g, &leaves)).collect(),
        leaves,
        gap,
    }
}

/// Why a law does nothing at an instant at which its condition holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Rest {
    /// It reads the temperature of something empty. No gap.
    Empty,
    /// A gap: outside a range, no finite value, a reaction backwards, heat uphill.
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

fn rest(ctx: &Ctx<'_>, key: &str, stop: Stop) -> Rest {
    match stop {
        Stop::Math(what) if what == EMPTY => Rest::Empty,
        _ => Rest::Gap(note(ctx, key, stop)),
    }
}

fn refusal(law: &Bound, sort: &str, text: &str) -> Rest {
    Rest::Gap(GapNote {
        at: law.key.clone(),
        sort: sort.to_string(),
        text: text.to_string(),
    })
}

/// One amount for each flow, per second in a running row (`rates`).
///
/// `leaves` are the conditions as they stood at the start of the step ([`Flags::leaves`]). Leaves without a ramp count as they are given and not as
/// they are at this instant: a step that ends at the very ms at which a condition changes is worked out wholly on the side on which it began.
///
/// * For a running row all are multiplied by one factor: the least of the ramp (the leaves with a ramp count margin / (1e-3 size) cut to 0..1, the
///   others 0 or 1, and `and` / `or` take the least / the most; a leaf that cannot be worked out counts 0), of x / (x + 0.01 scale) for each store in
///   `stock` that gives in a flow that fades or carries energy, and of T - 0.001 for a giver of heat below 1.001 K.
/// * A turn without `reverse` below 0 (more than 1e-30): `would run its reaction backwards`.
/// * The second law, unless the book switches it off: the sum over the heat passes that are not `free` of amount / T of the taker minus amount /
///   T of the giver must not be below 0 (slack as in the prototype): `would make heat run uphill without enough work to pay for it`. The
///   temperature of an empty taker is not known; the law acts only if it is right whatever that temperature is, else it rests. Its
///   cases are tests of part 3; it stands here because a law that breaks it must never pass in silence.
pub fn rates(
    at: &Point<'_>,
    law: &Bound,
    leaves: &[bool],
    stack: &mut Vec<f64>,
) -> Result<Vec<f64>, Rest> {
    let part = if law.leaves.iter().any(|l| l.ramp) {
        let mut parts = Vec::with_capacity(law.leaves.len());
        for (i, leaf) in law.leaves.iter().enumerate() {
            parts.push(match leaf.ramp {
                true => ramp(at, leaf, stack),
                false if leaves.get(i).copied().unwrap_or(false) => 1.0,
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
    let mut out = Vec::with_capacity(law.flows.len());
    for f in &law.flows {
        let r = run(&at.ctx.book.library, &f.rate, at, &[], stack)
            .map_err(|stop| rest(at.ctx, &law.key, stop))?;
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
fn ramp(at: &Point<'_>, leaf: &Leaf, stack: &mut Vec<f64>) -> f64 {
    let lib = &at.ctx.book.library;
    let margin = run(lib, &leaf.margin, at, &[], stack);
    let size = run(lib, &leaf.size, at, &[], stack);
    let (Ok(margin), Ok(size)) = (margin, size) else {
        return 0.0;
    };
    let above = if leaf.below { -margin } else { margin };
    if above > 0.0 {
        (above / (RAMP * size)).min(1.0)
    } else {
        0.0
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

/// How much of a running row is left near an empty store and near 0 K.
fn fading(at: &Point<'_>, law: &Bound, amounts: &[f64], stack: &mut Vec<f64>) -> Result<f64, Rest> {
    let mut z: f64 = 1.0;
    for (f, r) in law.flows.iter().zip(amounts) {
        if !(f.fade || is_energy(at.ctx, &f.what)) {
            continue;
        }
        reach(&f.what, |s, n| {
            if !(n * r < 0.0 && law.stock.contains(&s)) {
                return;
            }
            if let Some(row) = at.ctx.stores.row(s).filter(|row| !row.fixed) {
                let x = level(at.ctx, at.values, s).max(0.0);
                z = z.min(x / (x + FADE * row.scale));
            }
        });
    }
    for h in &law.heat {
        let r = amounts.get(h.flow).copied().unwrap_or(0.0);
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
