//! Which law acts where (`bind`, `build`, `places`, `missing`, `order` of kernel.py).
//!
//! A binding is built whole, from the rows and the places alone, and does not change while the world runs. Only putting a
//! new thing in makes a new one. (To build only what a change touched comes with branch 2.)

mod acts;
pub mod build;
mod conditions;
mod draft;
pub mod islands;
mod push;
pub mod scope;
pub mod ways;

use super::gauge::{Gauge, Warmth};
use super::motion::Mover;
use super::place::Places;
use super::signal::Wave;
use super::store::{SlotId, Stores};
use super::Ms;
use crate::book::{Book, Grain, Law};
use crate::error::{LawsError, Result};
use crate::expr::code::Code;
use build::{Built, Way};
use scope::{Gauges, Want};
use std::collections::{BTreeMap, BTreeSet};
use ways::Ways;

/// Most rounds in which the laws may ask for stores that are not there yet.
const ROUNDS: usize = 60;

/// One comparison of a condition.
#[derive(Clone, Debug, PartialEq)]
pub struct Leaf {
    /// Left side minus right side.
    pub margin: Code,
    /// |left| + |right|: the ramp of a running row is 1e-3 of it wide.
    pub size: Code,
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
/// ([`super::step::impulse`]) only the amount of the push counts; speeds and work are worked out from it so that the books close.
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
    /// a move by tag, and for a turn. (Energy always fades, but leaves no crumbs: see [`super::step::eval`].)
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
    fn place(&self, law: &Law) -> String {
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
    /// What is lifted here and paid by nobody (`lift`): if one of these is above 0, the law does nothing and says so.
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
    /// The longest step it allows: 1/16 of a cycle that a rate reads, 1/2 of one that only a condition reads.
    pub longest_ms: Option<Ms>,
    /// Nodes that must be stepped together with it (none of them outside).
    pub nodes: BTreeSet<String>,
}

impl Bound {
    /// The name under which [`super::signal::Signals`] keeps what the send at this place in `sends` told.
    pub fn emitter(&self, send: usize) -> String {
        format!("{}!{send}", self.key)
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
}

/// What is stepped together. Nobody else reads or changes its stores.
#[derive(Clone, Debug, PartialEq)]
pub struct Island {
    /// Sorted; the first gives the island its name.
    pub nodes: Vec<String>,
    /// Places in [`Binding::laws`], in the order of their keys.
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Binding {
    pub gauges: Vec<Gauge>,
    /// Sorted by key.
    pub laws: Vec<Bound>,
    /// Sorted by law and site.
    pub asleep: Vec<Asleep>,
    /// Sorted by name. Every node that is not outside is in one.
    pub islands: Vec<Island>,
    /// By [`SlotId`]; None for fixed stores.
    pub seats: Vec<Option<Seat>>,
    /// Every carrier of the book that has a speed, by name.
    pub waves: BTreeMap<String, Wave>,
}

impl Binding {
    /// Binds every law at every place where its letters fit.
    ///
    /// Rounds: a law that can bring a kind to a node, or that reads a field or what arrives, needs stores there. The builder tells what is
    /// wanted; the stores are made with nothing in them and all is built again, until a round wants nothing (more
    /// than 60 rounds is an error). At last `instead_of`, doubled ways, islands.
    ///
    /// `instead_of` takes the other law away where this one has every word it needs, at the same nodes and link. (The prototype asks for
    /// the same reaction too; here a law without a reaction takes the place of the other for all its reactions.)
    ///
    /// Refused:
    /// * two laws that move the same thing between the same two nodes by the same `path`:
    ///   `<law> and <law> both move heat between x.n and x.o by the path "p"; one of them must go` (what: `heat` or the kind or tag);
    /// * everything that [`build::law`] refuses, unless another law takes the place of the refused one.
    pub fn make(book: &Book, places: &mut Places, stores: &mut Stores) -> Result<Binding> {
        for _ in 0..ROUNDS {
            let mut gauges = Gauges::default();
            let mut round = Round::default();
            for law in book.laws.values() {
                for site in build::sites(book, places, law) {
                    let id = site.reaction.as_ref();
                    let reaction = id.and_then(|r| book.reactions.get(r));
                    match build::law(book, places, stores, &mut gauges, law, reaction, &site) {
                        Ok(Built::Awake { bound, ways }) => round.awake.push((*bound, ways)),
                        Ok(Built::Asleep(a)) => round.asleep.push(a),
                        Ok(Built::Wants(w)) => round.wants.extend(w),
                        Err(e) => round.refused.push((law, site, e)),
                    }
                }
            }
            if round.wants.is_empty() {
                return round.finish(book, places, stores, gauges);
            }
            for want in round.wants {
                match want {
                    Want::Kind { node, kind } => {
                        places.stuff(book, stores, &node, &kind)?;
                    }
                    Want::Field { node, field } => {
                        places.field(book, stores, &node, &field)?;
                    }
                    Want::Ear { node, carrier } => places.ear(book, stores, &node, &carrier)?,
                }
            }
        }
        Err(LawsError::why(format!(
            "after {ROUNDS} rounds the laws still ask for new stores"
        )))
    }
}

/// What came of all laws at all places.
#[derive(Default)]
struct Round<'a> {
    awake: Vec<(Bound, Vec<Way>)>,
    asleep: Vec<Asleep>,
    wants: BTreeSet<Want>,
    /// Laws that have every word here, but do what cannot be done.
    refused: Vec<(&'a Law, Site, LawsError)>,
}

impl Round<'_> {
    fn finish(
        self,
        book: &Book,
        places: &Places,
        stores: &Stores,
        mut gauges: Gauges,
    ) -> Result<Binding> {
        let mut asleep = self.asleep;
        let mut replaced = Replaced::default();
        for (bound, _) in &self.awake {
            if let Some(law) = book.laws.get(&bound.law) {
                replaced.note(law, &bound.site);
            }
        }
        for (law, site, _) in &self.refused {
            replaced.note(law, site);
        }

        let mut faults = BTreeMap::new();
        for (law, site, e) in self.refused {
            match replaced.by(law, &site) {
                Some(because) => asleep.push(replaced_at(law, site, because)),
                None => {
                    faults.insert(site.key(law), e);
                }
            }
        }
        if let Some((_, e)) = faults.pop_first() {
            return Err(e);
        }
        let mut awake = Vec::new();
        for (bound, ways) in self.awake {
            let law = book.laws.get(&bound.law);
            match law.and_then(|law| Some((law, replaced.by(law, &bound.site)?))) {
                Some((law, because)) => asleep.push(replaced_at(law, bound.site, because)),
                None => awake.push((bound, ways)),
            }
        }
        let ways = push::ways(book, places, &mut gauges)?;
        awake.extend(ways.into_iter().map(|bound| (bound, Vec::new())));
        awake.sort_by(|(a, _), (b, _)| a.key.cmp(&b.key));
        asleep.sort_by(|a, b| (&a.law, &a.site).cmp(&(&b.law, &b.site)));

        let mut laws: Vec<Bound> = Vec::new();
        let mut taken: BTreeMap<Way, String> = BTreeMap::new();
        for (bound, ways) in awake {
            for way in ways {
                match taken.get(&way) {
                    Some(first) if *first != bound.law => {
                        return Err(twice(first, &bound.law, &way))
                    }
                    _ => taken.insert(way, bound.law.clone()),
                };
            }
            laws.push(bound);
        }
        let waves = Wave::all(book)?;
        let (mut islands, seats) = islands::islands(book, places, stores, &laws)?;
        ways::fill(places, &laws, &waves, &mut islands);
        Ok(Binding {
            gauges: gauges.list,
            laws,
            asleep,
            islands,
            seats,
            waves,
        })
    }
}

fn twice(first: &str, second: &str, way: &Way) -> LawsError {
    let Way {
        one,
        other,
        what,
        path,
    } = way;
    LawsError::why(format!(
        "{first} and {second} both move {what} between {one} and {other} by the path \"{path}\"; one of them must go"
    ))
}

fn replaced_at(law: &Law, site: Site, because: String) -> Asleep {
    Asleep {
        law: law.id.clone(),
        site,
        lacks: Vec::new(),
        because: Some(because),
    }
}

/// Who takes a place: for which reaction (None: for all), and the law.
type Taker = (Option<String>, String);

/// Which laws give way at which places: by law and place, who takes it.
#[derive(Default)]
struct Replaced(BTreeMap<(String, String), Vec<Taker>>);

impl Replaced {
    fn note(&mut self, law: &Law, site: &Site) {
        for other in &law.instead_of {
            let by = (site.reaction.clone(), law.id.clone());
            let place = (other.clone(), site.place(law));
            self.0.entry(place).or_default().push(by);
        }
    }

    fn by(&self, law: &Law, site: &Site) -> Option<String> {
        let takers = self.0.get(&(law.id.clone(), site.place(law)))?;
        let same = |r: &Option<String>| r.is_none() || *r == site.reaction;
        let (_, taker) = takers.iter().find(|(r, _)| same(r))?;
        Some(format!("{taker} takes its place"))
    }
}
