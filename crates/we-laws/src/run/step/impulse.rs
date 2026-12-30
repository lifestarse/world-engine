//! Pushes, moved mass and changed inertia become speeds and grains (the part of `post` from line 1168 on, `meet` and the loop over `spin`, lines
//! 1168-1209 of kernel.py).
//!
//! The energy of motion has no store, so every joule that a speed gains or loses is booked here on a store: what goes out of the stores is exactly, to the
//! grain, what [`super::super::motion::Mover::energy`] finds more afterwards.
use super::super::bind::{Island, What};
use super::super::gauge::{Gauge, NO_MASS};
use super::super::grains::Grains;
use super::super::motion::{Inertia, Mover};
use super::super::store::SlotId;
use super::eval::{level, reach, Point};
use super::post::{row, within, Deed, Manner};
use super::Ctx;
use crate::book::Grain;
use crate::error::{LawsError, Result};
use std::collections::{BTreeMap, BTreeSet};

/// Work below this share of push times speeds is the rounding of a push that does none, and a speed of one against another below this share of
/// their speeds is rest.
const SLACK: f64 = 1e-12;
/// A rest of energy up to this share of the largest energy of motion is rounding. Two whose speeds were made equal within [`SLACK`] may have changed
/// theirs by nearly so much.
const ENERGY_SLACK: f64 = 1e-11;

/// Grains on a store because of motion.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Paid {
    /// The number of the deed for which it is. None: the rounding of a mass that a reaction in the node itself has changed.
    pub deed: Option<usize>,
    pub store: SlotId,
    pub grains: Grains,
    /// Only for a rest below 0 that is no more than the rounding of the energies of motion, and that a push has to pay: the heat of the node that
    /// moves. It gives what the store of the push has not ([`super::post`]). (Such a rest above 0 goes into that heat at once.)
    pub rounding: Option<SlotId>,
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
    /// Pushes that heat does not pay, that brake at the start and drive at the end: the deed, and the share of what it does now at which the
    /// two come to rest against each other. That much needs no payer. Several such pushes on the same two share it. Not in an event, which
    /// is done wholly or not at all.
    pub past_rest: Vec<(usize, f64)>,
    /// A push on or against a node that held no mass at the start was left out of a running step ([`Motion::left_out`]). A shorter step loses
    /// less of it; the shortest one is taken as it is, and nothing is to be told.
    pub left_out: bool,
}

/// Why a step cannot be settled as it stands, and what is to be done.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Cut {
    /// A push that heat pays would drive. The deed with this number does only this share of what it does now: that at which it brings the two to
    /// rest against each other. (At the share at which its work is 0 they would fly apart as fast as they met, which no friction does.)
    Drives { deed: usize, share: f64 },
    /// The inertia of a node would not stay above 0, or an event pushes a node that holds no mass. These deeds change the inertia, or if none
    /// does, push it.
    Inertia { deeds: Vec<usize> },
}

/// Settles all motion of an island.
///
/// `start` are the values at the start; `values` those after everything else (states and grains) was posted, speeds and places still as at the start.
/// `deeds` have their final shares.
///
/// Notation, for one mover: m0 and m1 its inertia in `start` and in `values`, v0 its speed, A what the pushes alone do to it: (sum of P) / ((m0 + m1)/2),
/// in an event (sum of P) / m0.
/// * **Impulse.** Of a push with amount a: running P = a (m0 + m1)/2, in an event P = a m0. The node `against` gets -P.
/// * **A node that began empty** is not pushed in a running step ([`Settled::left_out`]); an event that pushes one is cut ([`Cut::Inertia`]).
/// * **An event** pushes first; then mass moves, then an inertia changes.
/// * **Moved mass** ([`super::super::bind::Load`]), x kg from giver to taker (the sign turns them round): it takes x u out of the giver and brings it to the
///   taker. u = b + lag D, with b = v0 + A/2 (in an event v0 + A) and D what the mass that came has changed in the speed of the giver; one that stands still or
///   is outside has u = 0. No more goes than the giver held at the start: lag = 1/2, the rule of the middle, and in an event 0. Else mass passes through, and it
///   leaves well mixed: lag = 1. So each speed is a mean of those that there are, however much passes in one step: moved mass evens speeds out and never
///   makes motion ([`Motion::carry`]).
/// * **New speed**: m1 v1 = m0 v0 + sum of P + what came - what went, which is v1 = v0 + A + D with moved mass, also for one that has run empty. An inertia that
///   changes by a state keeps m v in the same way. A mover without anything that changes its speed or inertia keeps the bits of its speed. A speed keeps within its
///   limits like any state.
/// * **Rest is rest.** If a push brakes two against each other and at the end their speeds differ by rounding only, both get the common speed that keeps
///   their momentum ([`Motion::level_out`]). The last bit of a speed may be too coarse for the push that is left, and the two would never meet.
/// * **Mean speed** w: (v0 + v1)/2 without moved mass and changed inertia; then the work is exact. With moved mass that at which the pushes leave nothing to the
///   rest: (m0 b + m1 (b + D) + (m1 - m0) A/4) / (m0 + m1), in an event v0 + A/2. With a changed inertia v0 + (what the solver found for the speed)/2.
/// * **Work** of a push: W = P (w - w of the node against). W > 0 comes out of `by`, else -W goes into `to`.
/// * **Rest**: for each mover, energy before + work + 0.5 |x| v^2 of what came - that of what went - energy after. The packets of moved mass that reach a side that
///   stands still go into its heat. The rest goes, in grains, to the heat of the node if mass was moved; to `pays` if the inertia is a state that changed; else it is
///   rounding, or what a limit of the speed has stopped, and goes to the store of the push with the largest |W| on this mover (the first by key if equal).
///   But what is left over by rounding goes to the heat of the node: in a store that pays for pushes, rounding would become work.
/// * **Place**: + (v0 + v1)/2 x length, in a running step only. It is never cut: a place cut to a limit while the speed goes on would no longer fit
///   the work of the pushes. So a place that moves has no limits ([`super::super::motion::check`] refuses them); a push stops it.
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
    all.level_out()?;
    if let Some(cut) = all.drives() {
        return Ok(Err(cut));
    }
    let past_rest = all.past_rest();
    let left_out = all.left_out;
    let size = all
        .movers
        .iter()
        .fold(0.0, |most: f64, m| most.max(m.size()));
    let moved = all.book(size)?;
    Ok(Ok(Settled {
        past_rest,
        left_out,
        states: all.states(deeds, manner)?,
        moved,
        size,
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
    /// What all flows do to the speed, as the solver found it ([`super::eval::reach`]).
    change: f64,
    /// The sum of P.
    impulse: f64,
    /// D.
    joined: f64,
    /// kg that came, and kg that went.
    came: f64,
    gone: f64,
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

    /// Is its inertia the mass, and was there none at the start? What a push does to it has no value: [`NO_MASS`] only keeps the division finite.
    fn began_empty(&self) -> bool {
        matches!(self.mover.inertia, Inertia::Read(Gauge::Mass(_))) && self.m0 <= NO_MASS
    }

    /// What the pushes have done to the speed when mass leaves: b - v0.
    fn turned(&self, event: bool) -> f64 {
        if self.impulse == 0.0 {
            0.0
        } else if event {
            self.impulse / self.m0
        } else {
            self.impulse / (self.m0 + self.m1)
        }
    }

    /// b.
    fn pushed(&self, event: bool) -> f64 {
        self.v0 + self.turned(event)
    }

    /// How much of D the mass that leaves has already.
    fn lag(&self, event: bool) -> f64 {
        if self.gone > self.m0 {
            1.0
        } else if event {
            0.0
        } else {
            0.5
        }
    }

    /// The part of the start that is not gone, in the equation of D.
    fn stays(&self, lag: f64) -> f64 {
        self.m0 - (1.0 - lag) * self.gone
    }

    /// How much of the speed belongs to the mass that came, 0 to 1.
    fn fresh(&self, event: bool) -> f64 {
        if self.came > 0.0 {
            self.came / (self.stays(self.lag(event)) + self.came)
        } else {
            0.0
        }
    }

    /// What 1 N s more would do to v1, if no other speed changed by it.
    fn answer(&self, event: bool) -> f64 {
        if self.loaded.is_none() {
            1.0 / self.m1
        } else if event {
            (1.0 - self.fresh(event)) / self.m0
        } else {
            (2.0 - self.fresh(event)) / (self.m0 + self.m1)
        }
    }

    /// w, when v1 is known.
    fn mean(&self, event: bool) -> f64 {
        let turned = self.turned(event);
        if self.loaded.is_some() {
            if event {
                return self.v0 + turned / 2.0;
            }
            let more = self.m1 * self.joined + (self.m1 - self.m0) * turned / 2.0;
            self.v0 + turned + more / (self.m0 + self.m1)
        } else if self.spun() {
            let turned = if event { turned } else { self.change };
            self.v0 + turned / 2.0
        } else {
            self.v0 / 2.0 + self.v1 / 2.0
        }
    }

    fn new_speed(&self, event: bool) -> f64 {
        if self.loaded.is_some() {
            let turned = self.turned(event);
            let pushed = if event { turned } else { 2.0 * turned };
            let more = pushed + self.joined;
            return if more == 0.0 { self.v0 } else { self.v0 + more };
        }
        let spun = match self.spun() {
            true => (self.m0 - self.m1) * self.v0,
            false => 0.0,
        };
        // m1 (v1 - v0).
        let more = self.impulse + spun;
        if more == 0.0 {
            return self.v0;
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

/// The equation of one mover through which mass passes, for y = lag D:
/// (keeps + sum of `from`) y = pull + sum over `from` of kg x y of that mover.
#[derive(Default)]
struct Mix {
    /// kg that hold on to b: its own, and what came from those whose speed is known.
    keeps: f64,
    /// Sum of kg x (b of the giver - own b).
    pull: f64,
    /// kg by the mover that gave them, only of those that have an equation too.
    from: BTreeMap<usize, f64>,
}

/// Solves them. One mover after the other is taken out, and what it gave counts as given by those from whom it had it. Kilograms are only added, multiplied and
/// divided here, never subtracted, so no rounding makes a weight negative.
fn mixed(mut rows: BTreeMap<usize, Mix>) -> BTreeMap<usize, f64> {
    let mut taken = Vec::with_capacity(rows.len());
    while let Some((k, mut row)) = rows.pop_first() {
        // What comes back to it changes nothing.
        row.from.remove(&k);
        let mut all = row.from.values().fold(row.keeps, |sum, kg| sum + kg);
        if !(all > 0.0) {
            // Nothing tells it another speed.
            row = Mix {
                keeps: 1.0,
                ..Mix::default()
            };
            all = 1.0;
        }
        for other in rows.values_mut() {
            let Some(kg) = other.from.remove(&k) else {
                continue;
            };
            let part = kg / all;
            other.keeps += part * row.keeps;
            other.pull += part * row.pull;
            for (j, x) in &row.from {
                *other.from.entry(*j).or_default() += part * x;
            }
        }
        taken.push((k, row, all));
    }
    let mut out: BTreeMap<usize, f64> = BTreeMap::new();
    for (k, row, all) in taken.into_iter().rev() {
        let known = row.from.iter().filter_map(|(j, kg)| Some(kg * out.get(j)?));
        let sum = known.fold(row.pull, |sum, x| sum + x);
        out.insert(k, sum / all);
    }
    out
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
    /// A running row whose push on nothing is not 0 rests at the start of a step and tells it ([`super::eval::rates`]). So a push that is
    /// there all the same was 0 then, and began when mass came inside the step. That is no fault: the next step begins with that mass and
    /// pushes it. Until then the push does nothing to either side and costs nothing; the other flows of its law go on, for one of them may be
    /// what fills the node.
    left_out: bool,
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
                joined: 0.0,
                came: 0.0,
                gone: 0.0,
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
            left_out: false,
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

    /// Is this a push on or against a node that had no mass at the start?
    fn pushes_nothing(&self, what: &What) -> Result<bool> {
        let What::Push { speed, other, .. } = what else {
            return Ok(false);
        };
        let against = self.maybe_with_speed(*other)?;
        let mut both = std::iter::once(self.with_speed(*speed)?).chain(against);
        Ok(both.any(|i| self.movers[i].began_empty()))
    }

    /// Reads out of the deeds what pushes, what moves mass and what changes an inertia.
    fn collect(&mut self, deeds: &[Deed<'_>]) -> Result<()> {
        for (deed, d) in deeds.iter().enumerate() {
            for (f, a) in d.law.flows.iter().zip(d.amounts) {
                let a = a * d.share;
                if a == 0.0 {
                    continue;
                }
                if !self.event && self.pushes_nothing(&f.what)? {
                    self.left_out = true;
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

    /// The first mover whose inertia does not stay above 0, or that an event pushes while it has no mass, if a deed has to do with that. Moved mass may fill
    /// an empty node and may empty one, also while it is pushed: the push then acts on what was there.
    fn without_inertia(&self, deeds: &[Deed<'_>]) -> Option<Cut> {
        for (i, m) in self.movers.iter().enumerate() {
            if m.m1 > 0.0 && !m.began_empty() {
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

    /// Moved mass takes its momentum along: the speed of each packet, and D of each mover.
    ///
    /// With x the kg that came from each giver, and u = b + lag D its speed: (m0 - (1 - lag) gone + came) D = sum of x (u - b). All weights are 0 or more,
    /// and with the mean speed of [`Moving::mean`] the heat of meeting that is left in a mover is 0 or more too.
    fn carry(&mut self) {
        let event = self.event;
        for p in &self.packets {
            for i in [p.from, p.to].into_iter().flatten() {
                let m = &mut self.movers[i];
                m.loaded = m.loaded.or(Some(p.deed));
            }
            if let Some(i) = p.from {
                self.movers[i].gone += p.kg;
            }
            if let Some(i) = p.to {
                self.movers[i].came += p.kg;
            }
        }
        // Where the mass that leaves has something of what came, the speeds hang on each other.
        let mut rows = BTreeMap::new();
        for (i, m) in self.movers.iter().enumerate() {
            let lag = m.lag(event);
            if m.came > 0.0 && m.gone > 0.0 && lag > 0.0 {
                let keeps = (m.stays(lag) + (1.0 - lag) * m.came) / lag;
                let row = Mix {
                    keeps,
                    ..Mix::default()
                };
                rows.insert(i, row);
            }
        }
        let pushed: Vec<f64> = self.movers.iter().map(|m| m.pushed(event)).collect();
        let speed = |i: Option<usize>| i.map_or(0.0, |i| pushed[i]);
        for p in &self.packets {
            let open = p.from.filter(|i| rows.contains_key(i));
            let Some((i, row)) = p.to.and_then(|i| Some((i, rows.get_mut(&i)?))) else {
                continue;
            };
            row.pull += p.kg * (speed(p.from) - pushed[i]);
            match open {
                Some(j) => *row.from.entry(j).or_default() += p.kg,
                None => row.keeps += p.kg,
            }
        }
        let mixed = mixed(rows);
        let mut pulls = vec![0.0; self.movers.len()];
        for p in &mut self.packets {
            let more = p.from.and_then(|i| mixed.get(&i)).copied();
            p.speed = speed(p.from) + more.unwrap_or(0.0);
            if let Some(i) = p.to {
                pulls[i] += p.kg * (p.speed - pushed[i]);
            }
        }
        for (m, pull) in self.movers.iter_mut().zip(pulls) {
            if m.came > 0.0 {
                m.joined = pull / (m.stays(m.lag(event)) + m.came);
            }
        }
    }

    /// Movers that pushes brake against each other and that end with the same speed but for rounding get the same speed, to the bit, and keep their
    /// momentum. Those that already have one speed and push on each other go along.
    fn level_out(&mut self) -> Result<()> {
        // What another speed costs must have a value: 1 / answer is an inertia.
        let bends = |m: &Moving<'_>| {
            let answer = m.answer(self.event);
            answer > 0.0 && answer.is_normal()
        };
        let mut near: Vec<(usize, usize)> = Vec::new();
        for s in &self.shoves {
            let Some(i) = s.against else {
                continue;
            };
            let (of, other) = (&self.movers[s.of], &self.movers[i]);
            let brakes = s.impulse.signum() * (of.v0 - other.v0) < 0.0;
            let size = of.v0.abs() + of.v1.abs() + other.v0.abs() + other.v1.abs();
            let apart = (of.v1 - other.v1).abs();
            let meet = apart == 0.0 || (brakes && apart <= SLACK * size);
            if meet && bends(of) && bends(other) {
                near.push((s.of, i));
            }
        }
        let mut seen = BTreeSet::new();
        for (first, _) in &near {
            if !seen.insert(*first) {
                continue;
            }
            // All that hang together, each with the one by which it was found.
            let mut group: Vec<(usize, Option<usize>)> = vec![(*first, None)];
            let mut next = 0;
            while let Some((at, _)) = group.get(next).copied() {
                next += 1;
                for (i, j) in &near {
                    let other = if *i == at {
                        *j
                    } else if *j == at {
                        *i
                    } else {
                        continue;
                    };
                    if seen.insert(other) {
                        group.push((other, Some(at)));
                    }
                }
            }
            self.one_speed(&group)?;
        }
        Ok(())
    }

    /// Gives a group the common speed that keeps its momentum. For that they hand each other a little momentum, and with it the energy that it has
    /// at their mean speed. So the energy of the common motion stays among them, and nobody pays for it or gets it.
    ///
    /// Each stands in `group` after the one by which it was found.
    fn one_speed(&mut self, group: &[(usize, Option<usize>)]) -> Result<()> {
        let event = self.event;
        let answer = |i: usize| self.movers[i].answer(event);
        let all = group.iter().map(|(i, _)| *i);
        // Counted from the one that is the hardest to move, which then keeps its bits if the others are nothing against it.
        let Some(base) = all
            .clone()
            .min_by(|i, j| answer(*i).total_cmp(&answer(*j)))
            .map(|i| self.movers[i].v1)
        else {
            return Ok(());
        };
        let (mut inertia, mut pull) = (0.0, 0.0);
        for i in all.clone() {
            inertia += 1.0 / answer(i);
            pull += (self.movers[i].v1 - base) / answer(i);
        }
        let mut v = base + pull / inertia;
        for i in all.clone() {
            v = within(row(self.ctx, self.movers[i].mover.speed)?, v)?;
        }
        for i in all.clone() {
            let own = within(row(self.ctx, self.movers[i].mover.speed)?, v)?;
            if own.to_bits() != v.to_bits() {
                // Their limits allow no common speed.
                return Ok(());
            }
        }
        if all
            .clone()
            .all(|i| self.movers[i].v1.to_bits() == v.to_bits())
        {
            return Ok(());
        }
        // The momentum that each lacks, with that of those that were found by it.
        let mut lacks: BTreeMap<usize, f64> = all
            .map(|i| (i, (v - self.movers[i].v1) / answer(i)))
            .collect();
        for (i, _) in group {
            self.movers[*i].v1 = v;
        }
        for (i, found_by) in group.iter().rev() {
            let Some(j) = found_by else {
                continue;
            };
            let lack = lacks.get(i).copied().unwrap_or_default();
            *lacks.entry(*j).or_default() += lack;
            let mean = self.movers[*i].mean(event) / 2.0 + self.movers[*j].mean(event) / 2.0;
            let energy = self.grains(self.movers[*i].mover.heat, lack * mean)?;
            self.movers[*i].add(energy)?;
            self.movers[*j].add(energy.negated())?;
        }
        Ok(())
    }

    /// See [`Settled::past_rest`].
    fn past_rest(&self) -> Vec<(usize, f64)> {
        if self.event {
            return Vec::new();
        }
        // The speed against the other one along the push, at the start and at the end.
        let along = |s: &Shove, v: fn(&Moving<'_>) -> f64| {
            let against = s.against.map_or(0.0, |i| v(&self.movers[i]));
            s.impulse.signum() * (v(&self.movers[s.of]) - against)
        };
        let size = |i: usize| self.movers[i].v0.abs() + self.movers[i].v1.abs();
        let turns = |s: &&Shove| {
            let rounding = SLACK * (size(s.of) + s.against.map_or(0.0, size));
            !s.from_heat && along(s, |m| m.v0) < 0.0 && along(s, |m| m.v1) > rounding
        };
        let those: Vec<&Shove> = self.shoves.iter().filter(turns).collect();
        let mut out: BTreeMap<usize, f64> = BTreeMap::new();
        for s in &those {
            // What all of them do to the speed between the same two.
            let same = |o: &&&Shove| (o.of, o.against) == (s.of, s.against);
            let push: f64 = those.iter().filter(same).map(|o| o.impulse.abs()).sum();
            let answer = |i: usize| self.movers[i].answer(self.event);
            let own = push * (answer(s.of) + s.against.map_or(0.0, answer));
            let share = (own - along(s, |m| m.v1)) / own;
            // So near to rest that the difference is lost in the rounding: then the start alone tells it.
            let share = if share > 0.0 {
                share
            } else {
                -along(s, |m| m.v0) / own
            };
            if share < 1.0 {
                let least = out.entry(s.deed).or_insert(share);
                *least = least.min(share);
            }
        }
        out.into_iter().collect()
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
            let answer = |m: &Moving<'_>| s.impulse * m.answer(self.event);
            let own = answer(of) + against.map_or(0.0, answer);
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

    /// Work, packets and rests, when the new speeds are known. `size` is [`Settled::size`].
    fn book(&mut self, size: f64) -> Result<Vec<Paid>> {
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
                rounding: None,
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
                    rounding: None,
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
            let by_push = !by_mass && !m.spun();
            let small = m.rest.amount(Grain::Fine).abs() <= ENERGY_SLACK * size;
            let heat = (by_push && small).then_some(m.mover.heat);
            let (store, rounding) = match heat {
                Some(heat) if !m.rest.is_negative() => (heat, None),
                _ => (store, heat),
            };
            out.push(Paid {
                deed,
                store,
                grains: m.rest,
                rounding,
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
        let length_s = match manner {
            Manner::Event => return Ok(out),
            Manner::Running { length_s }
            | Manner::Kept { length_s }
            | Manner::Rough { length_s } => length_s,
        };
        for f in deeds.iter().flat_map(|d| &d.law.flows) {
            if let What::Way { place, speed } = f.what {
                let m = &self.movers[self.with_speed(speed)?];
                let way = (m.v0 / 2.0 + m.v1 / 2.0) * length_s;
                let x = level(self.ctx, self.start, place) + way;
                if !x.is_finite() {
                    return Err(LawsError::Ledger {
                        store: row(self.ctx, place)?.name.clone(),
                        amount: x,
                        most: f64::MAX,
                    });
                }
                out.push((place, x));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
