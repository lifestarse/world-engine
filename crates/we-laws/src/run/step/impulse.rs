//! Pushes, moved mass and changed inertia become speeds and grains (the part of `post` from line 1168 on, `meet` and the loop over `spin`, lines
//! 1168-1209 of kernel.py).
//!
//! The energy of motion has no store, so every joule that a speed gains or loses is booked here on a store: what goes out of the stores is exactly, to the
//! grain, what [`super::super::motion::Mover::energy`] finds more afterwards.
use super::super::bind::{Island, What};
use super::super::gauge::Gauge;
use super::super::grains::Grains;
use super::super::motion::{Inertia, Mover};
use super::super::store::SlotId;
use super::eval::{level, reach, Point};
use super::post::{row, within, Deed, Manner};
use super::Ctx;
use crate::book::Grain;
use crate::error::{LawsError, Result};
use std::collections::BTreeMap;

/// A node of which no more than this share of its mass is left has run empty: a quotient by the rest would only be rounding.
const TRACE: f64 = 1e-9;
/// Work below this share of push times speeds is the rounding of a push that does none.
const SLACK: f64 = 1e-12;

/// Grains on a store because of motion.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Paid {
    /// The number of the deed for which it is. None: the rounding of a mass that a reaction in the node itself has changed.
    pub deed: Option<usize>,
    pub store: SlotId,
    pub grains: Grains,
}

/// What the motion of a step comes to.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Settled {
    /// The new speeds and places.
    pub states: Vec<(SlotId, f64)>,
    /// Work, heat of braking and of meeting, and the rests, in the order in which they were found; a store may come more than once.
    pub moved: Vec<Paid>,
    /// The largest energy of motion in it, J: `moved` is as exact as this number.
    pub size: f64,
}

/// Why a step cannot be settled as it stands, and what is to be done.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Cut {
    /// A push that heat pays would drive. The deed with this number does only this share of what it does now: that at which it brings the two to
    /// rest against each other. (At the share at which its work is 0 they would fly apart as fast as they met, which no friction does.)
    Drives { deed: usize, share: f64 },
    /// The inertia of a node would not stay above 0. These deeds change it, or if none does, push it.
    Inertia { deeds: Vec<usize> },
}

/// Settles all motion of an island.
///
/// `start` are the values at the start; `values` those after everything else (states and grains) was posted, speeds and places still as at the start.
/// `deeds` have their final shares.
///
/// Notation, for one mover: m0 and m1 its inertia in `start` and in `values`, v0 its speed, A the sum over all flows of all deeds that change the speed
/// ([`super::eval::reach`]) of amount x share.
/// * **Impulse.** Of a push with amount a: running P = a (m0 + m1)/2, in an event P = a m0. The node `against` gets -P.
/// * **An event** pushes first; then mass moves, then an inertia changes. The amounts that are there for the solver say nothing in it, so A is
///   (sum of P)/m0.
/// * **Mean speed** w: (v0 + v1)/2 if the mover has no moved mass and no changed inertia (then the work is exact), else v0 + A/2.
/// * **Moved mass** ([`super::super::bind::Load`]), x kg from giver to taker (the sign turns them round): it leaves with v0 + A/2 of the giver, in an event
///   with v0 + A; one that stands still or is outside has 0. It takes x v out of the giver and brings it to the taker.
/// * **New speed**: m1 v1 = m0 v0 + sum of P + what came - what went. An inertia that changes by a state keeps m v in the same way. A mover without anything that
///   changes its speed or inertia keeps the bits of its speed. One that has run empty has v0 + A. A speed keeps within its limits like any state.
/// * **Work** of a push: W = P (w - w of the node against). W > 0 comes out of `by`, else -W goes into `to`.
/// * **Rest**: for each mover, energy before + work + 0.5 |x| v^2 of what came - that of what went - energy after. The packets of moved mass that reach a side that
///   stands still go into its heat. The rest goes, in grains, to the heat of the node if mass was moved; to `pays` if the inertia is a state that changed; else it is
///   rounding, or what a limit of the speed has stopped, and goes to the store of the push with the largest |W| on this mover (the first by key if equal).
/// * **Place**: + (v0 + v1)/2 x length, in a running step only.
///
/// [`super::super::bind::What::Follow`] and [`super::super::bind::What::Work`] are never booked.
pub(super) fn settle(
    ctx: &Ctx<'_>,
    isl: &Island,
    start: &[f64],
    values: &[f64],
    deeds: &[Deed<'_>],
    manner: Manner,
) -> Result<std::result::Result<Settled, Cut>> {
    if isl.movers.is_empty() {
        return Ok(Ok(Settled::default()));
    }
    let mut all = Motion::read(ctx, isl, start, values, manner)?;
    all.collect(deeds)?;
    if let Some(cut) = all.without_inertia(deeds) {
        return Ok(Err(cut));
    }
    all.carry();
    for m in &mut all.movers {
        let v = m.new_speed(all.event);
        m.v1 = within(row(ctx, m.mover.speed)?, v)?;
    }
    if let Some(cut) = all.drives() {
        return Ok(Err(cut));
    }
    let moved = all.book()?;
    Ok(Ok(Settled {
        states: all.states(deeds, manner)?,
        moved,
        size: all
            .movers
            .iter()
            .fold(0.0, |most: f64, m| most.max(m.size())),
    }))
}

/// Who may have to take the rest of a mover: the size of what it did, its deed and the store.
type Largest = Option<(f64, usize, SlotId)>;

fn larger(before: Largest, size: f64, deed: usize, store: SlotId) -> Largest {
    match before {
        Some((most, ..)) if most >= size => before,
        _ => Some((size, deed, store)),
    }
}

/// One mover in this step. The letters are those of [`settle`].
struct Moving<'a> {
    mover: &'a Mover,
    m0: f64,
    m1: f64,
    v0: f64,
    v1: f64,
    /// A of a running step, as the solver found it.
    change: f64,
    /// The sum of P.
    impulse: f64,
    /// What moved mass changes in the momentum, but for the part that it has at the speed v0.
    carried: f64,
    /// kg that came.
    came: f64,
    /// The first deed that moved mass to it or from it.
    loaded: Option<usize>,
    /// The deed that changed its inertia the most, and who pays.
    spun_by: Largest,
    pushed_by: Largest,
    /// Energy that is to be booked still.
    rest: Grains,
}

impl Moving<'_> {
    fn same_inertia(&self) -> bool {
        self.m0.to_bits() == self.m1.to_bits()
    }

    /// Is the inertia a state that has changed?
    fn spun(&self) -> bool {
        matches!(self.mover.inertia, Inertia::Read(Gauge::Level(_))) && !self.same_inertia()
    }

    /// A.
    fn turn(&self, event: bool) -> f64 {
        match event {
            false => self.change,
            true if self.impulse == 0.0 => 0.0,
            true => self.impulse / self.m0,
        }
    }

    /// The speed of the mass that leaves it.
    fn leaving(&self, event: bool) -> f64 {
        let turn = self.turn(event);
        self.v0 + if event { turn } else { turn / 2.0 }
    }

    /// w, when v1 is known.
    fn mean(&self, event: bool) -> f64 {
        if self.loaded.is_some() || self.spun() {
            self.v0 + self.turn(event) / 2.0
        } else {
            self.v0 / 2.0 + self.v1 / 2.0
        }
    }

    fn new_speed(&self, event: bool) -> f64 {
        let spun = match self.spun() {
            true => (self.m0 - self.m1) * self.v0,
            false => 0.0,
        };
        // m1 (v1 - v0): so what stays behind when mass leaves is not found as the difference of two large numbers.
        let more = self.impulse + self.carried + spun;
        if more == 0.0 {
            return self.v0;
        }
        if self.loaded.is_some() && !(self.m1 > TRACE * (self.m0 + self.came)) {
            return self.v0 + self.turn(event);
        }
        self.v0 + more / self.m1
    }

    fn add(&mut self, x: Grains) -> Result<()> {
        self.rest = self.rest.add_to(&self.mover.node, x, Grain::Fine)?;
        Ok(())
    }

    fn size(&self) -> f64 {
        let energy = |m: f64, v: f64| 0.5 * m * v * v;
        energy(self.m0, self.v0).max(energy(self.m1, self.v1))
    }
}

/// A push in this step. Movers are given by their place in [`Motion::movers`].
struct Shove {
    deed: usize,
    impulse: f64,
    of: usize,
    against: Option<usize>,
    by: SlotId,
    to: SlotId,
    from_heat: bool,
}

/// Mass on its way.
struct Packet {
    deed: usize,
    /// Above 0.
    kg: f64,
    speed: f64,
    from: Option<usize>,
    to: Option<usize>,
    /// The heat of the side that takes.
    heat: SlotId,
}

struct Motion<'a> {
    ctx: &'a Ctx<'a>,
    start: &'a [f64],
    event: bool,
    /// As the movers of the island.
    movers: Vec<Moving<'a>>,
    by_speed: BTreeMap<SlotId, usize>,
    shoves: Vec<Shove>,
    packets: Vec<Packet>,
}

impl<'a> Motion<'a> {
    fn read(
        ctx: &'a Ctx<'a>,
        isl: &'a Island,
        start: &'a [f64],
        values: &[f64],
        manner: Manner,
    ) -> Result<Motion<'a>> {
        let inertia = |mover: &Mover, values: &[f64]| {
            // An inertia reads no clock.
            let at = Point {
                ctx,
                values,
                at_ms: 0,
            };
            let x = mover.inertia.read(&at);
            x.map_err(|stop| ctx.book.library.explain(stop).at(&mover.node))
        };
        let mut movers = Vec::with_capacity(isl.movers.len());
        let mut by_speed = BTreeMap::new();
        for mover in &isl.movers {
            by_speed.insert(mover.speed, movers.len());
            let v0 = level(ctx, start, mover.speed);
            movers.push(Moving {
                mover,
                m0: inertia(mover, start)?,
                m1: inertia(mover, values)?,
                v0,
                v1: v0,
                change: 0.0,
                impulse: 0.0,
                carried: 0.0,
                came: 0.0,
                loaded: None,
                spun_by: None,
                pushed_by: None,
                rest: Grains::ZERO,
            });
        }
        Ok(Motion {
            ctx,
            start,
            event: manner == Manner::Event,
            movers,
            by_speed,
            shoves: Vec::new(),
            packets: Vec::new(),
        })
    }

    /// The place of the mover with this speed.
    fn with_speed(&self, speed: SlotId) -> Result<usize> {
        match self.by_speed.get(&speed) {
            Some(i) => Ok(*i),
            None => {
                let name = &row(self.ctx, speed)?.name;
                Err(LawsError::why("is no speed of this place").at(name))
            }
        }
    }

    fn maybe_with_speed(&self, speed: Option<SlotId>) -> Result<Option<usize>> {
        speed.map(|s| self.with_speed(s)).transpose()
    }

    /// Reads out of the deeds what pushes, what moves mass and what changes an inertia.
    fn collect(&mut self, deeds: &[Deed<'_>]) -> Result<()> {
        for (deed, d) in deeds.iter().enumerate() {
            for (f, a) in d.law.flows.iter().zip(d.amounts) {
                let a = a * d.share;
                if a == 0.0 {
                    continue;
                }
                reach(&f.what, |s, n| {
                    if let Some(i) = self.by_speed.get(&s) {
                        self.movers[*i].change += n * a;
                    }
                });
                match &f.what {
                    What::Push {
                        speed,
                        other,
                        by,
                        to,
                        from_heat,
                    } => {
                        let (of, against) =
                            (self.with_speed(*speed)?, self.maybe_with_speed(*other)?);
                        let m = &mut self.movers[of];
                        let inertia = if self.event {
                            m.m0
                        } else {
                            m.m0 / 2.0 + m.m1 / 2.0
                        };
                        let impulse = a * inertia;
                        m.impulse += impulse;
                        if let Some(i) = against {
                            self.movers[i].impulse -= impulse;
                        }
                        self.shoves.push(Shove {
                            deed,
                            impulse,
                            of,
                            against,
                            by: *by,
                            to: *to,
                            from_heat: *from_heat,
                        });
                    }
                    What::State { spins, .. } => {
                        for spin in spins {
                            let i = self.with_speed(spin.speed)?;
                            let m = &mut self.movers[i];
                            m.spun_by = larger(m.spun_by, a.abs(), deed, spin.pays);
                        }
                    }
                    What::Pair { .. }
                    | What::Turn { .. }
                    | What::Follow { .. }
                    | What::Work { .. }
                    | What::Way { .. } => {}
                }
            }
            for load in &d.law.loads {
                let Some(a) = d.amounts.get(load.flow) else {
                    let why = format!("moves mass by its flow {}, which it has not", load.flow);
                    return Err(LawsError::why(why).at(&d.law.key));
                };
                let kg = a * d.share * load.kg;
                if kg == 0.0 {
                    continue;
                }
                let (giver, taker) = match kg > 0.0 {
                    true => (&load.from, &load.to),
                    false => (&load.to, &load.from),
                };
                self.packets.push(Packet {
                    deed,
                    kg: kg.abs(),
                    speed: 0.0,
                    from: self.maybe_with_speed(giver.speed)?,
                    to: self.maybe_with_speed(taker.speed)?,
                    heat: taker.heat,
                });
            }
        }
        Ok(())
    }

    /// The first mover whose inertia does not stay above 0, if a deed has to do with that.
    fn without_inertia(&self, deeds: &[Deed<'_>]) -> Option<Cut> {
        for (i, m) in self.movers.iter().enumerate() {
            if m.m1 > 0.0 {
                continue;
            }
            let changes = |d: &Deed<'_>| {
                let mut flows = d.law.flows.iter().zip(d.amounts);
                flows.any(|(f, a)| match &f.what {
                    What::State { spins, .. } => {
                        a * d.share != 0.0 && spins.iter().any(|s| s.speed == m.mover.speed)
                    }
                    _ => false,
                })
            };
            let numbered = deeds.iter().enumerate().filter(|(_, d)| changes(d));
            let mut those: Vec<usize> = numbered.map(|(k, _)| k).collect();
            if those.is_empty() {
                let on_it = |s: &&Shove| s.of == i || s.against == Some(i);
                those = self.shoves.iter().filter(on_it).map(|s| s.deed).collect();
                those.dedup();
            }
            if !those.is_empty() {
                return Some(Cut::Inertia { deeds: those });
            }
        }
        None
    }

    /// Moved mass takes its momentum along.
    fn carry(&mut self) {
        for p in &mut self.packets {
            p.speed = p.from.map_or(0.0, |i| self.movers[i].leaving(self.event));
            if let Some(i) = p.from {
                let m = &mut self.movers[i];
                m.carried -= p.kg * (p.speed - m.v0);
                m.loaded = m.loaded.or(Some(p.deed));
            }
            if let Some(i) = p.to {
                let m = &mut self.movers[i];
                m.carried += p.kg * (p.speed - m.v0);
                m.came += p.kg;
                m.loaded = m.loaded.or(Some(p.deed));
            }
        }
    }

    /// The first push out of heat that would do work.
    fn drives(&self) -> Option<Cut> {
        for s in self.shoves.iter().filter(|s| s.from_heat) {
            let of = &self.movers[s.of];
            let against = s.against.map(|i| &self.movers[i]);
            // Of the one against the other.
            let apart = |v: fn(&Moving<'_>) -> f64| v(of) - against.map_or(0.0, v);
            let size = |m: &Moving<'_>| m.v0.abs() + m.v1.abs();
            let rounding = SLACK * s.impulse.abs() * (size(of) + against.map_or(0.0, size));
            let mean = of.mean(self.event) - against.map_or(0.0, |m| m.mean(self.event));
            if !(s.impulse * mean > rounding) {
                continue;
            }
            // What this push alone does to the speed at the end.
            let own = s.impulse / of.m1 + against.map_or(0.0, |m| s.impulse / m.m1);
            let share = match s.impulse * apart(|m| m.v0) > 0.0 {
                true => 0.0,
                false => (own - apart(|m| m.v1)) / own,
            };
            let share = if share > 0.0 {
                share.min(1.0 - f64::EPSILON)
            } else {
                0.0
            };
            return Some(Cut::Drives {
                deed: s.deed,
                share,
            });
        }
        None
    }

    fn grains(&self, store: SlotId, joules: f64) -> Result<Grains> {
        Grains::of(&row(self.ctx, store)?.name, joules, Grain::Fine)
    }

    /// Work, packets and rests, when the new speeds are known.
    fn book(&mut self) -> Result<Vec<Paid>> {
        let mut out = Vec::new();
        for s in std::mem::take(&mut self.shoves) {
            let speed = self.movers[s.of].mean(self.event);
            let other = s.against.map(|i| (i, self.movers[i].mean(self.event)));
            let work = s.impulse * (speed - other.map_or(0.0, |(_, w)| w));
            let store = if work > 0.0 { s.by } else { s.to };
            let all = self.grains(store, work)?;
            out.push(Paid {
                deed: Some(s.deed),
                store,
                grains: all.negated(),
            });
            let mut own = all;
            if let Some((i, w)) = other {
                // Both parts add up to the whole, to the grain.
                let part = self.grains(store, -s.impulse * w)?;
                own = own.add_to(&self.movers[i].mover.node, part.negated(), Grain::Fine)?;
                self.movers[i].add(part)?;
            }
            self.movers[s.of].add(own)?;
            for i in [Some(s.of), s.against].into_iter().flatten() {
                let m = &mut self.movers[i];
                m.pushed_by = larger(m.pushed_by, work.abs(), s.deed, store);
            }
        }
        for p in std::mem::take(&mut self.packets) {
            let energy = self.grains(p.heat, 0.5 * p.kg * p.speed * p.speed)?;
            if let Some(i) = p.from {
                self.movers[i].add(energy.negated())?;
            }
            match p.to {
                Some(i) => self.movers[i].add(energy)?,
                None => out.push(Paid {
                    deed: Some(p.deed),
                    store: p.heat,
                    grains: energy,
                }),
            }
        }
        for m in &mut self.movers {
            if !(m.same_inertia() && m.v0.to_bits() == m.v1.to_bits()) {
                let (before, after) = (m.mover.energy(m.m0, m.v0)?, m.mover.energy(m.m1, m.v1)?);
                m.add(before)?;
                m.add(after.negated())?;
            }
            if m.rest.is_zero() {
                continue;
            }
            let by_mass = m.loaded.is_some() || !(m.spun() || m.same_inertia());
            let paid = match (by_mass, m.spun()) {
                (true, _) => Some((m.loaded, m.mover.heat)),
                (false, true) => m.spun_by.map(|(_, deed, store)| (Some(deed), store)),
                (false, false) => m.pushed_by.map(|(_, deed, store)| (Some(deed), store)),
            };
            let Some((deed, store)) = paid else {
                let why = "its energy of motion has changed, and nobody pays for it";
                return Err(LawsError::why(why).at(&m.mover.node));
            };
            out.push(Paid {
                deed,
                store,
                grains: m.rest,
            });
        }
        out.retain(|p| !p.grains.is_zero());
        Ok(out)
    }

    /// The speeds that have changed, and the places.
    fn states(&self, deeds: &[Deed<'_>], manner: Manner) -> Result<Vec<(SlotId, f64)>> {
        let changed = self
            .movers
            .iter()
            .filter(|m| m.v0.to_bits() != m.v1.to_bits());
        let mut out: Vec<(SlotId, f64)> = changed.map(|m| (m.mover.speed, m.v1)).collect();
        let (Manner::Running { length_s } | Manner::Rough { length_s }) = manner else {
            return Ok(out);
        };
        for f in deeds.iter().flat_map(|d| &d.law.flows) {
            if let What::Way { place, speed } = f.what {
                let m = &self.movers[self.with_speed(speed)?];
                let way = (m.v0 / 2.0 + m.v1 / 2.0) * length_s;
                let x = level(self.ctx, self.start, place) + way;
                out.push((place, within(row(self.ctx, place)?, x)?));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::bind::{Bound, Flow, Load, LoadEnd, Spin};
    use super::*;
    use crate::expr::code::{Code, Op};
    use crate::{check, Sources, World};
    use serde_json::json;
    use std::sync::Arc;

    const SECOND: Manner = Manner::Running { length_s: 1.0 };

    /// Two nodes in one island. `a` (2 kg) runs at 3 m/s and turns at 5 / s with the inertia 4; `b` (6 kg) stands. No law of the book pushes.
    fn scene() -> World {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "p": ["m", "a place"], "u": ["m s^-1", "its speed"],
                "ang": ["1", "how far it has turned"], "om": ["s^-1", "how fast it turns"],
                "moi": ["kg m^2", "what resists turning"],
                "x": ["1", "a number"], "k": ["s^-1", "how fast it changes"],
                "held": ["J", "what is stored"]
            },
            "motions": {"p": {"speed": "u", "inertia": "m"}, "ang": {"speed": "om", "inertia": "moi"}},
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [{"id": "joins", "on": ["a", "b"], "do": [{"state": "a.x", "by": "a.k*b.x"}]}]
        });
        let a = json!({
            "stuff": {"k1": "2 kg"}, "energy": {"held": "100 J"}, "par": {"k": "1 s^-1"},
            "state": {"u": "3 m s^-1", "om": "5 s^-1", "moi": "4 kg m^2", "x": "0"}
        });
        let b = json!({"stuff": {"k1": "6 kg"}, "state": {"u": "0 m s^-1", "x": "0"}});
        let things = json!({"t": {"nodes": {"a": a, "b": b}, "links": [{"a": "a", "b": "b"}]}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        assert_eq!(w.binding.islands.len(), 1);
        w
    }

    fn slot(w: &World, name: &str) -> SlotId {
        w.stores.find(name).unwrap()
    }

    fn place(w: &World, name: &str) -> usize {
        let slot = slot(w, name);
        let slots = &w.binding.islands[0].slots;
        slots.iter().position(|s| *s == slot).unwrap()
    }

    /// A law that does this, with amounts that a test gives.
    fn law(w: &World, whats: Vec<What>, loads: Vec<Load>) -> Bound {
        let flow = |what| Flow {
            rate: Code::new(vec![Op::Const(0.0)]).unwrap(),
            fade: false,
            what,
        };
        Bound {
            key: "l".to_string(),
            flows: whats.into_iter().map(flow).collect(),
            heat: Vec::new(),
            lifts: Vec::new(),
            loads,
            ..w.binding.laws[0].clone()
        }
    }

    /// A push on `a` that the store `by` pays and whose heat stays in `a`.
    fn push(w: &World, by: &str, against: bool) -> What {
        What::Push {
            speed: slot(w, "t.a.u"),
            other: against.then(|| slot(w, "t.b.u")),
            by: slot(w, by),
            to: slot(w, "t.a.H"),
            from_heat: by == "t.a.H",
        }
    }

    /// kg from `a` to `b`.
    fn load(w: &World) -> (What, Load) {
        let end = |node: &str| LoadEnd {
            speed: Some(slot(w, &format!("t.{node}.u"))),
            heat: slot(w, &format!("t.{node}.H")),
        };
        let what = What::Pair {
            from: slot(w, "t.a.kg.k1"),
            to: slot(w, "t.b.kg.k1"),
            grain: Grain::Mass,
        };
        let load = Load {
            flow: 0,
            kg: 1.0,
            from: end("a"),
            to: end("b"),
        };
        (what, load)
    }

    struct Outcome {
        values: Vec<f64>,
        settled: Settled,
    }

    impl Outcome {
        fn of(&self, w: &World, name: &str) -> f64 {
            self.values[place(w, name)]
        }
        /// Joules that motion brought to a store.
        fn paid(&self, w: &World, name: &str) -> f64 {
            let of = slot(w, name);
            let own = self.settled.moved.iter().filter(|p| p.store == of);
            own.map(|p| p.grains.amount(Grain::Fine)).sum()
        }
    }

    /// Settles these laws. `changed` are the values that stuff and states have at the end. What the stores get must be what motion has lost.
    fn run(
        w: &World,
        laws: &[(Bound, Vec<f64>)],
        changed: &[(&str, f64)],
        manner: Manner,
    ) -> std::result::Result<Outcome, Cut> {
        let ctx = w.ctx();
        let isl = &w.binding.islands[0];
        let start: Vec<f64> = isl.slots.iter().map(|s| w.stores.value(*s)).collect();
        let mut values = start.clone();
        for (name, x) in changed {
            values[place(w, name)] = *x;
        }
        let deeds: Vec<Deed<'_>> = laws
            .iter()
            .map(|(law, amounts)| Deed {
                law,
                amounts,
                pulls: Vec::new(),
                share: 1.0,
            })
            .collect();
        let settled = settle(&ctx, isl, &start, &values, &deeds, manner).unwrap()?;
        for (s, x) in &settled.states {
            let place = isl.slots.iter().position(|of| of == s).unwrap();
            values[place] = *x;
        }
        let motion = |values: &[f64]| {
            let at = Point {
                ctx: &ctx,
                values,
                at_ms: 0,
            };
            isl.movers.iter().fold(Grains::ZERO, |sum, m| {
                let speed = level(&ctx, values, m.speed);
                let one = m.energy(m.inertia.read(&at).unwrap(), speed).unwrap();
                sum.plus(one).unwrap()
            })
        };
        let mut sum = motion(&values).minus(motion(&start)).unwrap();
        for p in &settled.moved {
            sum = sum.plus(p.grains).unwrap();
        }
        assert!(sum.is_zero(), "{sum} grains too many");
        Ok(Outcome { values, settled })
    }

    fn near(got: f64, want: f64) {
        assert!((got - want).abs() < 1e-9, "{got} is not {want}");
    }

    #[test]
    fn a_push_costs_what_the_speed_gains() {
        let w = scene();
        let push = law(&w, vec![push(&w, "t.a.E.held", false)], Vec::new());
        for manner in [SECOND, Manner::Event] {
            let o = run(&w, &[(push.clone(), vec![2.0])], &[], manner).unwrap();
            near(o.of(&w, "t.a.u"), 5.0);
            near(o.paid(&w, "t.a.E.held"), -16.0);
            // Braking: from 3 to 1 m/s.
            let o = run(&w, &[(push.clone(), vec![-2.0])], &[], manner).unwrap();
            near(o.of(&w, "t.a.u"), 1.0);
            near(o.paid(&w, "t.a.H"), 8.0);
            assert_eq!(o.paid(&w, "t.a.E.held"), 0.0);
        }
    }

    #[test]
    fn a_push_against_another_keeps_the_momentum() {
        let w = scene();
        let push = law(&w, vec![push(&w, "t.a.E.held", true)], Vec::new());
        for a in [1.0, -1.0, 1.0 / 3.0, -2.9] {
            let o = run(&w, &[(push.clone(), vec![a])], &[], SECOND).unwrap();
            let (ua, ub) = (o.of(&w, "t.a.u"), o.of(&w, "t.b.u"));
            near(ua, 3.0 + a);
            near(2.0 * ua + 6.0 * ub, 6.0);
        }
    }

    #[test]
    fn what_nothing_changes_keeps_its_bits() {
        let w = scene();
        let idle = law(&w, vec![push(&w, "t.a.E.held", true)], Vec::new());
        let o = run(&w, &[(idle, vec![0.0])], &[], SECOND).unwrap();
        assert_eq!(
            o.settled,
            Settled {
                size: 50.0,
                ..Settled::default()
            }
        );
    }

    #[test]
    fn the_place_goes_on_by_the_mean_speed_and_not_in_an_event() {
        let w = scene();
        let way = What::Way {
            place: slot(&w, "t.a.p"),
            speed: slot(&w, "t.a.u"),
        };
        let both = law(&w, vec![push(&w, "t.a.E.held", false), way], Vec::new());
        let o = run(&w, &[(both.clone(), vec![2.0, 4.0])], &[], SECOND).unwrap();
        near(o.of(&w, "t.a.p"), 4.0);
        let o = run(&w, &[(both, vec![2.0, 4.0])], &[], Manner::Event).unwrap();
        assert_eq!(o.of(&w, "t.a.p"), 0.0);
    }

    #[test]
    fn mass_brings_its_speed_and_the_meeting_is_heat() {
        let w = scene();
        let (what, load) = load(&w);
        let pours = law(&w, vec![what], vec![load]);
        let after = [("t.a.kg.k1", 1.0), ("t.b.kg.k1", 7.0)];
        let o = run(&w, &[(pours.clone(), vec![1.0])], &after, Manner::Event).unwrap();
        assert_eq!(o.of(&w, "t.a.u"), 3.0);
        near(o.of(&w, "t.b.u"), 3.0 / 7.0);
        // 4.5 J came, and 0.5 x 7 kg x (3/7 m/s)^2 are left.
        near(o.paid(&w, "t.b.H"), 4.5 - 4.5 / 7.0);
        // Back: what stands slows the other down.
        let after = [("t.a.kg.k1", 3.0), ("t.b.kg.k1", 5.0)];
        let o = run(&w, &[(pours, vec![-1.0])], &after, Manner::Event).unwrap();
        near(o.of(&w, "t.a.u"), 2.0);
        assert_eq!(o.of(&w, "t.b.u"), 0.0);
        near(o.paid(&w, "t.a.H"), 9.0 - 6.0);
    }

    #[test]
    fn mass_that_comes_to_what_does_not_move_ends_as_heat() {
        let w = scene();
        let (what, mut load) = load(&w);
        load.to.speed = None;
        let pours = law(&w, vec![what], vec![load]);
        let after = [("t.a.kg.k1", 1.5), ("t.b.kg.k1", 6.5)];
        let o = run(&w, &[(pours, vec![0.5])], &after, SECOND).unwrap();
        assert_eq!(o.of(&w, "t.a.u"), 3.0);
        near(o.paid(&w, "t.b.H"), 0.5 * 0.5 * 9.0);
    }

    #[test]
    fn a_node_that_runs_empty_keeps_the_speed_that_it_would_have() {
        let w = scene();
        let (what, load) = load(&w);
        let both = law(&w, vec![what, push(&w, "t.a.E.held", false)], vec![load]);
        let after = [("t.a.kg.k1", 0.0), ("t.b.kg.k1", 8.0)];
        for manner in [SECOND, Manner::Event] {
            let o = run(&w, &[(both.clone(), vec![2.0, 1.0])], &after, manner).unwrap();
            near(o.of(&w, "t.a.u"), 4.0);
            // It left with 3.5 m/s on the mean; in an event after the push.
            let left = if manner == SECOND { 3.5 } else { 4.0 };
            near(o.of(&w, "t.b.u"), 2.0 * left / 8.0);
        }
    }

    #[test]
    fn a_smaller_inertia_turns_faster_and_its_payer_gives_the_work() {
        let w = scene();
        let pulls = What::State {
            slot: slot(&w, "t.a.moi"),
            spins: vec![Spin {
                speed: slot(&w, "t.a.om"),
                pays: slot(&w, "t.a.E.held"),
            }],
        };
        let pulls = law(&w, vec![pulls], Vec::new());
        let o = run(
            &w,
            &[(pulls.clone(), vec![-2.0])],
            &[("t.a.moi", 2.0)],
            SECOND,
        )
        .unwrap();
        near(o.of(&w, "t.a.om"), 10.0);
        near(o.paid(&w, "t.a.E.held"), -50.0);
        for left in [0.0, -1.0] {
            let cut = run(
                &w,
                &[(pulls.clone(), vec![-4.0])],
                &[("t.a.moi", left)],
                SECOND,
            );
            assert_eq!(cut.err(), Some(Cut::Inertia { deeds: vec![0] }));
        }
    }

    #[test]
    fn friction_brings_to_rest_and_never_drives() {
        let w = scene();
        // 3 m/s; against `b` the speed between the two changes by a (1 + 2/6).
        for (against, stops) in [(false, 3.0), (true, 2.25)] {
            let rubs = law(&w, vec![push(&w, "t.a.H", against)], Vec::new());
            let o = run(&w, &[(rubs.clone(), vec![-stops])], &[], SECOND).unwrap();
            near(o.of(&w, "t.a.u"), o.of(&w, "t.b.u"));
            let much = run(&w, &[(rubs, vec![-4.0 * stops])], &[], SECOND);
            let Err(Cut::Drives { deed: 0, share }) = much.map(drop) else {
                panic!("it was not cut");
            };
            near(share, 0.25);
        }
        // One that would drive from the start does nothing.
        let drives = law(&w, vec![push(&w, "t.a.H", false)], Vec::new());
        let cut = run(&w, &[(drives, vec![1.0])], &[], SECOND).map(drop);
        assert_eq!(
            cut,
            Err(Cut::Drives {
                deed: 0,
                share: 0.0
            })
        );
    }
}
