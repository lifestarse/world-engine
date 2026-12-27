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
        let (Manner::Running { length_s } | Manner::Rough { length_s }) = manner else {
            return Ok(out);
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
        with_a("2 kg", "3 m s^-1")
    }

    /// The same, with so much in `a` and this speed of it.
    fn with_a(kg: &str, u: &str) -> World {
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
            "stuff": {"k1": kg}, "energy": {"held": "100 J"}, "par": {"k": "1 s^-1"},
            "state": {"u": u, "om": "5 s^-1", "moi": "4 kg m^2", "x": "0"}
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
        let slots = &w.binding.islands.get(0).unwrap().slots;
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
            ..w.binding.law(0).unwrap().clone()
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
        let isl = w.binding.islands.get(0).unwrap();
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

    /// `a` and `b` hand each other so many kg in one step, so both keep their mass.
    fn hand_over(w: &World, kg: f64, push: Option<(What, f64)>, manner: Manner) -> Outcome {
        let (what, load) = load(w);
        let pours = law(w, vec![what], vec![load]);
        let mut laws = vec![(pours.clone(), vec![kg]), (pours, vec![-kg])];
        if let Some((push, a)) = push {
            laws.push((law(w, vec![push], Vec::new()), vec![a]));
        }
        run(w, &laws, &[], manner).unwrap()
    }

    #[test]
    fn however_much_passes_it_only_evens_out_the_speeds() {
        let w = scene();
        // Ten times what `a` holds: 22 ua = 6 + 20 ub and 26 ub = 20 ua.
        for manner in [SECOND, Manner::Event] {
            let o = hand_over(&w, 20.0, None, manner);
            near(o.of(&w, "t.a.u"), 156.0 / 172.0);
            near(o.of(&w, "t.b.u"), 120.0 / 172.0);
        }
        for kg in [0.5, 2.0, 2.1, 7.0, 1e3, 1e6] {
            for manner in [SECOND, Manner::Event] {
                for push in [None, Some(1.0), Some(-0.5)] {
                    let by_hand = push.map(|a| (self::push(&w, "t.a.E.held", false), a));
                    let o = hand_over(&w, kg, by_hand, manner);
                    let (ua, ub) = (o.of(&w, "t.a.u"), o.of(&w, "t.b.u"));
                    let momentum = 6.0 + 2.0 * push.unwrap_or(0.0);
                    assert!((2.0 * ua + 6.0 * ub - momentum).abs() < 1e-6, "{kg} kg");
                    assert!((0.0..=5.0).contains(&ua), "{ua} m/s with {kg} kg");
                    assert!((0.0..=5.0).contains(&ub), "{ub} m/s with {kg} kg");
                    // Meeting only warms.
                    for heat in ["t.a.H", "t.b.H"] {
                        let got = o.paid(&w, heat);
                        assert!(got > -1e-6, "{heat} gets {got} J with {kg} kg");
                    }
                }
            }
        }
    }

    #[test]
    fn little_that_passes_follows_the_closed_formula() {
        let w = scene();
        // The speed between the two falls with exp(-kg (1/2 + 1/6)); the rule of the middle is off by a twelfth of the cube.
        let o = hand_over(&w, 0.1, None, SECOND);
        let apart = o.of(&w, "t.a.u") - o.of(&w, "t.b.u");
        let want = 3.0 * we_core::math::exp(-0.2 / 3.0);
        assert!((apart - want).abs() < 1e-4, "{apart} is not {want}");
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
    fn nothing_cannot_be_pushed_but_it_can_be_filled() {
        let w = with_a("0 kg", "0 m s^-1");
        let from_b = What::Push {
            speed: slot(&w, "t.b.u"),
            other: Some(slot(&w, "t.a.u")),
            by: slot(&w, "t.a.E.held"),
            to: slot(&w, "t.b.H"),
            from_heat: false,
        };
        let still: [(&str, f64); 0] = [];
        let filled = [("t.a.kg.k1", 1.0), ("t.b.kg.k1", 5.0)];
        for manner in [SECOND, Manner::Event] {
            for what in [push(&w, "t.a.E.held", false), from_b.clone()] {
                let pushes = law(&w, vec![what], Vec::new());
                for after in [&still[..], &filled[..]] {
                    // 10 N for 1 ms on 1e-30 kg, and hardly anything.
                    for a in [1e28, 1e-3] {
                        let got = run(&w, &[(pushes.clone(), vec![a])], after, manner);
                        if manner == Manner::Event {
                            assert_eq!(got.err(), Some(Cut::Inertia { deeds: vec![0] }));
                            continue;
                        }
                        // Such a push was 0 when the step began. Neither side feels it and nobody pays.
                        let o = got.unwrap();
                        assert!(o.settled.left_out);
                        assert_eq!((o.of(&w, "t.a.u"), o.of(&w, "t.b.u")), (0.0, 0.0));
                        assert!(o.settled.moved.is_empty(), "{:?}", o.settled.moved);
                    }
                }
            }
            let (what, load) = load(&w);
            let pours = law(&w, vec![what], vec![load]);
            let o = run(&w, &[(pours, vec![-1.0])], &filled, manner).unwrap();
            assert_eq!((o.of(&w, "t.a.u"), o.of(&w, "t.b.u")), (0.0, 0.0));
            assert!(!o.settled.left_out);
        }
    }

    #[test]
    fn an_empty_node_with_a_drag_is_filled_from_a_moving_one_without_a_gap() {
        let pour = json!({"move": "l.pump", "of": "k1", "from": "a", "to": "b"});
        // The drag as a law of its own, and in the law that fills the node.
        let alone = json!([
            {"id": "pours", "on": ["a", "b"], "do": [pour]},
            {"id": "drags", "on": ["a"], "do": [{"push": "-a.rub*a.u", "along": "p", "to": "a"}]}
        ]);
        let drag = json!({"push": "-b.rub*b.u", "along": "p", "of": "b", "to": "b"});
        let together = json!([{"id": "pours", "on": ["a", "b"], "do": [pour, drag]}]);
        for laws in [alone, together] {
            let book = json!({
                "world": {"T_air": "300 K"},
                "words": {
                    "p": ["m", "a place"], "u": ["m s^-1", "its speed"],
                    "rub": ["kg s^-1", "force for each m/s"], "pump": ["kg s^-1", "what is pumped"]
                },
                "motions": {"p": {"speed": "u", "inertia": "m"}},
                "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
                "laws": laws
            });
            let a = json!({"stuff": {"k1": "100 kg"}, "state": {"u": "4 m s^-1"}});
            let b = json!({
                "stuff": {"k1": "0 kg"}, "par": {"rub": "1 kg s^-1"}, "state": {"u": "0 m s^-1"}
            });
            let link = json!({"a": "a", "b": "b", "par": {"pump": "1 kg s^-1"}});
            let things = json!({"t": {"nodes": {"a": a, "b": b}, "links": [link]}});
            let mut s = Sources::default();
            s.add("book", &book.to_string()).unwrap();
            s.add("things", &things.to_string()).unwrap();
            let c = check(&s, false);
            assert!(c.ok(), "{:?}", c.first_fault());
            let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
            w.place("t", &c.things["t"]).unwrap();
            for ms in [1, 2, 10_000] {
                w.run_to(ms).unwrap();
                let end = w.look(ms).unwrap();
                let told: Vec<_> = end.gaps().collect();
                assert!(told.is_empty(), "{told:?}");
                assert!(end.books().unwrap().is_zero());
            }
            let end = w.look(10_000).unwrap();
            let u = |node: &str| end.get(node, "u").unwrap().unwrap().value;
            assert!((u("t.a") - 4.0).abs() < 1e-9, "{}", u("t.a"));
            // d(m u)/dt = pump x 4 - rub u with m = pump t: u = 4 pump / (pump + rub).
            assert!((u("t.b") - 2.0).abs() < 0.04, "{}", u("t.b"));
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
    fn a_push_that_brakes_and_then_drives_tells_the_share_that_brings_to_rest() {
        let w = scene();
        // 3 m/s; against `b` the speed between the two changes by a (1 + 2/6).
        for (against, much) in [(false, -4.0), (true, -3.0)] {
            let pulls = law(&w, vec![push(&w, "t.a.E.held", against)], Vec::new());
            let past = |laws: &[(Bound, Vec<f64>)], manner| {
                let o = run(&w, laws, &[], manner).unwrap();
                o.settled.past_rest
            };
            let one = past(&[(pulls.clone(), vec![much])], SECOND);
            assert_eq!(one.len(), 1);
            assert_eq!(one[0].0, 0);
            near(one[0].1, 0.75);
            // Two alike share it.
            let alike = (pulls.clone(), vec![much]);
            let two = past(&[alike.clone(), alike], SECOND);
            assert_eq!(two.len(), 2);
            for (deed, (of, share)) in two.into_iter().enumerate() {
                assert_eq!(of, deed);
                near(share, 0.375);
            }
            // One that only brakes, one that drives from the start, and an event.
            for (a, manner) in [(0.5 * much, SECOND), (-much, SECOND), (much, Manner::Event)] {
                assert!(past(&[(pulls.clone(), vec![a])], manner).is_empty());
            }
        }
    }

    #[test]
    fn two_that_a_push_brings_to_rest_within_the_rounding_have_one_speed() {
        let w = scene();
        let pulls = law(&w, vec![push(&w, "t.a.E.held", true)], Vec::new());
        // 3 m/s; the speed between the two changes by a (1 + 2/6).
        let ends = |much: f64| {
            let o = run(&w, &[(pulls.clone(), vec![-2.25 * much])], &[], SECOND).unwrap();
            (o.of(&w, "t.a.u"), o.of(&w, "t.b.u"))
        };
        for off in [0.0, 1e-15, -1e-15, 2e-13, -2e-13] {
            let (ua, ub) = ends(1.0 + off);
            assert_eq!(ua, ub, "{off}");
            near(ua, 0.75);
        }
        // More than rounding stays as it is.
        for off in [1e-9, -1e-9] {
            let (ua, ub) = ends(1.0 + off);
            assert!((ub - ua - 3.0 * off).abs() < 1e-12, "{ua} {ub}");
        }
    }

    #[test]
    fn one_speed_keeps_the_momentum_and_fills_no_store() {
        let w = scene();
        // The payer of the push takes the work of braking too.
        let held = slot(&w, "t.a.E.held");
        let pulls = What::Push {
            speed: slot(&w, "t.a.u"),
            other: Some(slot(&w, "t.b.u")),
            by: held,
            to: held,
            from_heat: false,
        };
        let pulls = law(&w, vec![pulls], Vec::new());
        for off in [0.0, 1e-15, -1e-15, 2e-13, -2e-13] {
            let much = 2.25 * (1.0 + off);
            let o = run(&w, &[(pulls.clone(), vec![-much])], &[], SECOND).unwrap();
            let (ua, ub) = (o.of(&w, "t.a.u"), o.of(&w, "t.b.u"));
            assert_eq!(ua, ub, "{off}");
            let lost = 2.0 * ua + 6.0 * ub - 6.0;
            assert!(lost.abs() < 1e-14, "{lost} N s with {off}");
            // 2 kg x a over the mean of 3 m/s and 0.
            let over = o.paid(&w, "t.a.E.held") - much * 2.0 * 1.5;
            assert!(over < 1e-14 && over > -1e-11, "{over} J with {off}");
        }
    }

    #[test]
    fn three_in_a_row_that_come_to_rest_have_one_speed() {
        let w = scene();
        // For the settling a speed is a speed: 2 at 3, 6 at 0 and 4 at 5 end at 26/12.
        let against = |speed: &str, other: &str| What::Push {
            speed: slot(&w, speed),
            other: Some(slot(&w, other)),
            by: slot(&w, "t.a.E.held"),
            to: slot(&w, "t.a.H"),
            from_heat: false,
        };
        let whats = vec![against("t.a.u", "t.b.u"), against("t.b.u", "t.a.om")];
        let both = law(&w, whats, Vec::new());
        for off in [0.0, 1e-15, 2e-13, -2e-13] {
            let amounts = vec![-5.0 / 6.0 * (1.0 + off), 34.0 / 18.0 * (1.0 - off)];
            let o = run(&w, &[(both.clone(), amounts)], &[], SECOND).unwrap();
            let v = o.of(&w, "t.b.u");
            assert_eq!((o.of(&w, "t.a.u"), o.of(&w, "t.a.om")), (v, v), "{off}");
            assert!((12.0 * v - 26.0).abs() < 5e-14, "{v} with {off}");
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
