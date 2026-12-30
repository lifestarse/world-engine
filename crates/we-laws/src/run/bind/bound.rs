//! What a bound law is: conditions, flows, what it sends, where it acts; and who is stepped together.
use super::super::gauge::Warmth;
use super::super::motion::Mover;
use super::super::store::SlotId;
use super::super::world::GapNote;
use super::super::Ms;
use super::ways::Ways;
use crate::book::{Grain, Law};
use crate::error::{LawsError, Result};
use crate::expr::code::{Code, Op};
use crate::formula::Library;
use std::collections::{BTreeMap, BTreeSet};

/// One comparison of a condition.
#[derive(Clone, Debug, PartialEq)]
pub struct Leaf {
    /// Left side minus right side.
    pub margin: Code,
    /// |left| + |right|: the ramp of a running row is 1e-3 of it wide, but never narrower than a least width that hangs on the scales of the stores
    /// and on `threshold` (`step::eval`).
    pub size: Code,
    /// The side that reads no gauge, or only what is told of a room, if there is one: the number with which the other side is compared.
    pub threshold: Option<Code>,
    /// `<` and `<=`: true where the margin is below 0.
    pub below: bool,
    /// `<` and `>`: on the threshold itself it is false, and a running row rises over a ramp. `<=` and `>=` switch.
    pub strict: bool,
    /// Has a ramp: strict, in the `when` of a running row, and it reads a store (one that reads only time has none).
    pub ramp: bool,
}

/// A condition over the leaves of its law. A leaf that cannot be worked out is false and is told as a gap if the
/// law is not on (only the temperature of something empty is no gap); the other leaves count all the same.
#[derive(Clone, Debug, PartialEq)]
pub enum Gate {
    /// No condition, or one that is settled at this place (`same`, `known`).
    Fixed(bool),
    Leaf(usize),
    And(Vec<Gate>),
    Or(Vec<Gate>),
}

/// One of the kinds in a turn.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub slot: SlotId,
    /// Units per unit of turnover; negative: used up.
    pub n: f64,
    pub grain: Grain,
    /// kg of one unit.
    pub kg: f64,
}

/// The work of changing the inertia of a node that moves.
#[derive(Clone, Debug, PartialEq)]
pub struct Spin {
    pub speed: SlotId,
    /// Gives the work, or gets it.
    pub pays: SlotId,
}

/// What a flow does with its amount. Branch 2 adds counted kinds.
///
/// **Motion.** A law that pushes has a [`What::Push`] and beside it flows that follow from it: [`What::Follow`] (another speed that
/// changes with it) and [`What::Work`] (the power, out of who pays or into who takes the heat). These are there for the solver
/// alone, so that slopes, errors, fading and the search for changes see all that a push does. When the amounts become grains
/// (`step::impulse`) only the amount of the push counts; speeds and work are worked out from it so that the books close.
/// The same holds for mass that takes its motion along ([`Bound::loads`]) and for an inertia that changes ([`Spin`]).
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// The same number of grains leaves one store and enters the other (`two`). A negative amount flows back.
    Pair {
        from: SlotId,
        to: SlotId,
        grain: Grain,
    },
    /// A reaction. Without `reverse` a negative amount stops the row: `would run its reaction backwards`.
    Turn { parts: Vec<Part>, reverse: bool },
    State {
        slot: SlotId,
        /// If it is the inertia of a motion of its node: one for each such motion.
        spins: Vec<Spin>,
    },
    /// A force. The rate is force / inertia: the change of `speed`.
    Push {
        speed: SlotId,
        /// The speed of the node it pushes against, if that one can move. It gets the same push the other way.
        other: Option<SlotId>,
        /// Pays while the push drives.
        by: SlotId,
        /// Takes the heat while the push brakes.
        to: SlotId,
        /// `by` is the heat of a node, inside or outside, and the row does not say `makes_work`: such a push can only brake.
        from_heat: bool,
    },
    /// The change of a speed that follows from another flow of the law. For the solver alone.
    Follow { speed: SlotId },
    /// The power of a push, or what else becomes of the energy of motion. For the solver alone.
    Work {
        store: SlotId,
        /// The amount leaves the store; else it enters it (and leaves it if it is below 0).
        gives: bool,
    },
    /// What has a speed changes its place. The rate is the speed.
    Way { place: SlotId, speed: SlotId },
}

impl What {
    /// The stores it changes.
    pub fn slots(&self) -> Vec<SlotId> {
        match self {
            What::Pair { from, to, .. } => vec![*from, *to],
            What::Turn { parts, .. } => parts.iter().map(|p| p.slot).collect(),
            What::State { slot, spins } => {
                let spins = spins.iter().flat_map(|s| [s.speed, s.pays]);
                std::iter::once(*slot).chain(spins).collect()
            }
            What::Push {
                speed,
                other,
                by,
                to,
                ..
            } => [*speed, *by, *to].into_iter().chain(*other).collect(),
            What::Follow { speed } => vec![*speed],
            What::Work { store, .. } => vec![*store],
            What::Way { place, .. } => vec![*place],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    /// Per second in a running row, else the whole amount.
    pub rate: Code,
    /// The row fades when the giver is nearly empty, and crumbs go with the last gulp. True for every pair but the parts of
    /// a move by tag, and for a turn. (Energy always fades, but leaves no crumbs: see [`super::super::step::eval`].)
    pub fade: bool,
    pub what: What,
}

/// Energy that leaves or enters heat, for the second law and the end at 0 K.
#[derive(Clone, Debug, PartialEq)]
pub struct HeatPass {
    /// Place in [`Bound::flows`].
    pub flow: usize,
    /// The temperature of the giver and of the taker, if that end is the heat of a node. None also for an outside node that has no
    /// temperature, where a push, height or motion gives heat or takes it (its heat never changes).
    pub from: Option<Code>,
    pub to: Option<Code>,
    /// Not held to the second law: the row says `makes_work`, or the energy goes to a carrier.
    pub free: bool,
    /// The energy goes to a carrier. It may come from what the same row sets free, which is not counted as coming in.
    pub sent: bool,
}

/// One side of a [`Load`].
#[derive(Clone, Debug, PartialEq)]
pub struct LoadEnd {
    /// None: it does not move on this way, or it is outside. Then it counts as standing still.
    pub speed: Option<SlotId>,
    /// The heat of the node, or the account of the energy that the outside gave.
    pub heat: SlotId,
}

/// Mass that goes from one node to another takes its motion along, on one way on which the mass is the inertia of at least one of the two.
#[derive(Clone, Debug, PartialEq)]
pub struct Load {
    /// Place in [`Bound::flows`] of the pair or the turn that moves the mass.
    pub flow: usize,
    /// kg that go from `from` to `to` for one unit of its amount. Below 0 it goes back.
    pub kg: f64,
    pub from: LoadEnd,
    pub to: LoadEnd,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Pulse {
    Running,
    /// Once each time its condition becomes true.
    Event,
    /// At `first_ms`, then every `every_ms`, if its condition holds then.
    Dated {
        every_ms: Ms,
        first_ms: Ms,
    },
}

/// A signal to all around, sent from the node of the letter `a`. Energy that goes with it is a [`What::Pair`] beside it. Branch 2 adds one receiver.
#[derive(Clone, Debug, PartialEq)]
pub struct Send {
    pub carrier: String,
    /// In the order of [`Wave::sends`].
    pub with: Vec<Code>,
}

/// Where a law acts. Names of nodes and of the link.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site {
    pub a: String,
    pub b: Option<String>,
    pub c: Option<String>,
    pub link: Option<String>,
    pub reaction: Option<String>,
}

impl Site {
    /// `<law>@a>b>c/link:reaction`, with only the ends that are in `on` of the law: the key of the prototype.
    pub fn key(&self, law: &Law) -> String {
        let reaction = self.reaction.as_ref().map(|r| format!(":{r}"));
        let place = self.place(law);
        format!("{}{place}{}", law.id, reaction.unwrap_or_default())
    }

    /// The middle of the key: `@a>b>c/link`.
    pub(super) fn place(&self, law: &Law) -> String {
        let ends = [
            ("a", Some(&self.a)),
            ("b", self.b.as_ref()),
            ("c", self.c.as_ref()),
        ];
        let ends: Vec<&str> = ends
            .into_iter()
            .filter(|(letter, _)| law.on.contains_key(*letter))
            .filter_map(|(_, node)| node.map(String::as_str))
            .collect();
        let link = self.link.as_ref().map(|l| format!("/{l}"));
        format!("@{}{}", ends.join(">"), link.unwrap_or_default())
    }
}

/// A law at a place where it has every word it needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Bound {
    pub key: String,
    pub law: String,
    pub site: Site,
    pub pulse: Pulse,
    pub leaves: Vec<Leaf>,
    pub when: Gate,
    /// The conditions of every `if` that a rate, a sent value or a let used by one contains, for each neighbour of a `sum` and in the energies of
    /// `with_mass` too; a change of one is looked for like a change of `when`. Those inside formulas of the library are not in it.
    pub ifs: Vec<Gate>,
    pub flows: Vec<Flow>,
    pub heat: Vec<HeatPass>,
    /// What is lifted here and paid by nobody, or only by the store that the lift goes into (`lift`): if one of these is above 0, the law does
    /// nothing and says so.
    pub lifts: Vec<Code>,
    pub loads: Vec<Load>,
    /// In the order of `do`.
    pub sends: Vec<Send>,
    /// What a turn that cannot run backwards uses up (not outside, running rows only): without it the row rests.
    pub eats: Vec<SlotId>,
    /// The givers and takers near whose end the row fades: kinds, and stores of energy that have a lower limit.
    pub stock: BTreeSet<SlotId>,
    /// All stores that rates, conditions, ifs, temperatures, what is sent, `eats` and (running rows) energies in `stock` read.
    pub reads: BTreeSet<SlotId>,
    /// Does anything in it read a clock?
    pub reads_time: bool,
    /// The longest step it allows: 1/16 of a cycle that a rate reads, also in an `if` inside it; 1/2 of one that only `when` reads.
    pub longest_ms: Option<Ms>,
    /// Nodes that must be stepped together with it (none of them outside).
    pub nodes: BTreeSet<String>,
    /// The numbers in [`Gauges`] that its codes read, in the order of their first use.
    pub gauges: Vec<u32>,
}

impl Bound {
    /// The name under which [`super::super::signal::Signals`] keeps what the send at this place in `sends` told.
    pub fn emitter(&self, send: usize) -> String {
        format!("{}!{send}", self.key)
    }

    /// Every code of it, always in the same order.
    fn codes(&mut self) -> impl Iterator<Item = &mut Code> + '_ {
        let leaves = self.leaves.iter_mut();
        let leaves =
            leaves.flat_map(|l| [Some(&mut l.margin), Some(&mut l.size), l.threshold.as_mut()]);
        let flows = self.flows.iter_mut().map(|f| Some(&mut f.rate));
        let heat = self.heat.iter_mut();
        let heat = heat.flat_map(|h| [h.from.as_mut(), h.to.as_mut()]);
        let sent = self.sends.iter_mut().flat_map(|s| s.with.iter_mut());
        let rest = self.lifts.iter_mut().chain(sent).map(Some);
        leaves.chain(flows).chain(heat).chain(rest).flatten()
    }

    /// Makes its codes ready to run and fills [`Bound::gauges`] from them.
    pub(super) fn list_gauges(&mut self, lib: &Library) {
        let (mut list, mut known) = (Vec::new(), BTreeSet::new());
        for code in self.codes() {
            code.quicken(lib);
            for op in code.ops() {
                if let Op::Slot(n) = op {
                    if known.insert(*n) {
                        list.push(*n);
                    }
                }
            }
        }
        self.gauges = list;
    }

    /// The same law, but its codes name each gauge by its place in [`Bound::gauges`], which is empty here. So laws of two bindings can be compared.
    pub(super) fn plain(&self) -> Result<Bound> {
        let places: BTreeMap<u32, u32> = self.gauges.iter().copied().zip(0..).collect();
        let mut out = self.clone();
        out.gauges.clear();
        for code in out.codes() {
            let mut ops = code.ops().to_vec();
            for op in &mut ops {
                if let Op::Slot(n) = op {
                    let place = places.get(n);
                    *n = *place.ok_or_else(|| {
                        LawsError::why("reads a gauge that it does not hold").at(&self.key)
                    })?;
                }
            }
            *code = Code::new(ops)?;
        }
        Ok(out)
    }

    /// The stores on which its amounts can be booked.
    pub(super) fn books(&self) -> BTreeSet<SlotId> {
        let flows = self.flows.iter().flat_map(|f| f.what.slots());
        let loads = self.loads.iter().flat_map(|l| [l.from.heat, l.to.heat]);
        flows.chain(loads).collect()
    }

    /// The carriers of the lasting signals that it sends.
    pub(super) fn sounds(&self) -> impl Iterator<Item = &String> + '_ {
        let runs = self.pulse == Pulse::Running;
        self.sends.iter().filter(move |_| runs).map(|s| &s.carrier)
    }
}

/// A law that does not act at a place where its letters fit.
#[derive(Clone, Debug, PartialEq)]
pub struct Asleep {
    pub law: String,
    pub site: Site,
    /// Every word it lacks here, as it stands in the law (`missing`), sorted. For a reaction also the kinds it would use up.
    pub lacks: Vec<String>,
    /// Another reason: `<other law> takes its place`, `no node inside has a part in it that can change`.
    pub because: Option<String>,
    /// It lacks nothing but words that one of two nodes has and the other not, and without which mass must not move from one to the other
    /// (`with_mass`): one gap for each word. Empty in every other case.
    pub gaps: Vec<GapNote>,
}

/// What is stepped together. Nobody else reads or changes its stores.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Island {
    /// Sorted; the first gives the island its name.
    pub nodes: Vec<String>,
    /// Numbers in [`Binding::laws`], in the order of the keys. The numbers themselves need not rise.
    pub laws: Vec<usize>,
    /// Every store that can change here, by name of the store. The numbers of a step stand in this order.
    pub slots: Vec<SlotId>,
    /// Places in `slots` of what running rows change, in the order in which the equations are solved
    /// ([`islands::order`]).
    pub moving: Vec<usize>,
    /// One for each node with something that holds heat.
    pub warmth: Vec<Warmth>,
    /// Everything that moves here, by node and way.
    pub movers: Vec<Mover>,
    /// The least [`Bound::longest_ms`].
    pub longest_ms: Option<Ms>,
    /// Who of it is heard, or hears, while somebody moves.
    pub ways: Ways,
}

/// Where a store stands: number of the island, place in its `slots`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Seat {
    pub island: usize,
    pub place: usize,
}
