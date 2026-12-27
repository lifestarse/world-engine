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
use super::world::GapNote;
use super::Ms;
use crate::book::{Book, Grain, Law};
use crate::error::{LawsError, Result};
use crate::expr::code::Code;
use build::{Built, Way};
use scope::{Gauges, Want};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use ways::Ways;

/// Most rounds in which the laws may ask for stores that are not there yet.
const ROUNDS: usize = 60;

/// One comparison of a condition.
#[derive(Clone, Debug, PartialEq)]
pub struct Leaf {
    /// Left side minus right side.
    pub margin: Code,
    /// |left| + |right|: the ramp of a running row is 1e-3 of it wide, but never narrower than a least width that hangs on the scales of the stores
    /// and on `threshold` (`step::eval`).
    pub size: Code,
    /// The side that reads no gauge, if there is one: the number with which the other side is compared.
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
    /// It lacks nothing but words that one of two nodes has and the other not, and without which mass must not move from one to the other
    /// (`with_mass`): one gap for each word. Empty in every other case.
    pub gaps: Vec<GapNote>,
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
    /// the same reaction too; here a law without a reaction takes the place of the other for all its reactions.) A law that gives way still
    /// takes others away: if z stands instead of y and y instead of x, only z acts. All three tell the same thing, so x beside z
    /// would count it twice.
    ///
    /// Refused:
    /// * two laws that move the same thing between the same two nodes by the same `path`:
    ///   `<law> and <law> both move heat between x.n and x.o by the path "p"; one of them must go, or ...` (what: `heat` or the kind or tag).
    ///   Links do not count here: over two links it may be one flow told twice or two real ones, and only another path says which;
    /// * laws that take each other's place in a circle where they meet: none of them would act, and nothing tells which one should:
    ///   `x and y take each other's place at x.n`. If a law outside the circle takes the place of one of them, that one acts;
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

    /// The first thing that is bound here in another way than in `other`; None: the same laws act at the same places, the same others sleep for the
    /// same reasons, and the same nodes are stepped together ([`super::World::check_kept`]).
    pub fn differs(&self, other: &Binding) -> Option<String> {
        let laws = |b: &Binding| -> BTreeMap<String, Bound> {
            b.laws.iter().map(|l| (l.key.clone(), l.clone())).collect()
        };
        let asleep = |b: &Binding| -> BTreeMap<String, Asleep> {
            let name = |a: &Asleep| format!("{} at {:?}", a.law, a.site);
            b.asleep.iter().map(|a| (name(a), a.clone())).collect()
        };
        let islands = |b: &Binding| -> BTreeMap<String, Island> {
            let named = b.islands.iter();
            named
                .filter_map(|i| Some((i.nodes.first()?.clone(), i.clone())))
                .collect()
        };
        let rest = [
            (self.gauges != other.gauges, "the gauges"),
            (self.seats != other.seats, "the seats of the stores"),
            (self.waves != other.waves, "the carriers"),
        ];
        first_other(&laws(self), &laws(other))
            .map(|key| format!("the law {key}"))
            .or_else(|| {
                let law = first_other(&asleep(self), &asleep(other))?;
                Some(format!("the sleep of {law}"))
            })
            .or_else(|| {
                let island = first_other(&islands(self), &islands(other))?;
                Some(format!("the island {island}"))
            })
            .or_else(|| {
                let (_, what) = rest.into_iter().find(|(differ, _)| *differ)?;
                Some(what.to_string())
            })
    }
}

/// The first key under which two maps do not hold the same.
fn first_other<V: PartialEq>(
    one: &BTreeMap<String, V>,
    other: &BTreeMap<String, V>,
) -> Option<String> {
    let mut keys = one.keys().chain(other.keys());
    keys.find(|key| one.get(*key) != other.get(*key)).cloned()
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

        // Where another law stands instead, nobody misses the one that sleeps.
        for one in asleep.iter_mut().filter(|a| !a.gaps.is_empty()) {
            let Some(law) = book.laws.get(&one.law) else {
                continue;
            };
            if replaced.by(law, &one.site)?.is_some() {
                one.gaps.clear();
            }
        }

        let mut faults = BTreeMap::new();
        for (law, site, e) in self.refused {
            match replaced.by(law, &site)? {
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
            let taken = match book.laws.get(&bound.law) {
                Some(law) => replaced.by(law, &bound.site)?.map(|why| (law, why)),
                None => None,
            };
            match taken {
                Some((law, because)) => asleep.push(replaced_at(law, bound.site, because)),
                None => awake.push((bound, ways)),
            }
        }
        let ways = push::ways(book, places, &mut gauges)?;
        awake.extend(ways.into_iter().map(|bound| (bound, Vec::new())));
        awake.sort_by(|(a, _), (b, _)| a.key.cmp(&b.key));
        asleep.sort_by(|a, b| (&a.law, &a.site).cmp(&(&b.law, &b.site)));

        let mut laws: Vec<Bound> = Vec::new();
        // Who moves it already: the law and its key.
        let mut taken: BTreeMap<Way, (String, String)> = BTreeMap::new();
        for (bound, ways) in awake {
            for way in ways {
                match taken.get(&way) {
                    Some(first) if first.0 != bound.law => return Err(twice(first, &bound, &way)),
                    _ => taken.insert(way, (bound.law.clone(), bound.key.clone())),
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

/// `first`: a law and its key. The keys name the links.
fn twice(first: &(String, String), second: &Bound, way: &Way) -> LawsError {
    let (law, key) = first;
    let (other_law, other_key) = (&second.law, &second.key);
    let Way {
        one,
        other,
        what,
        path,
    } = way;
    LawsError::why(format!(
        "{law} and {other_law} both move {what} between {one} and {other} by the path \"{path}\"; one of them must go, or, if both flows are real, one needs another path, a new name under \"paths\" (they are {key} and {other_key})"
    ))
}

fn replaced_at(law: &Law, site: Site, because: String) -> Asleep {
    Asleep {
        law: law.id.clone(),
        site,
        lacks: Vec::new(),
        because: Some(because),
        gaps: Vec::new(),
    }
}

/// A law at a place: its reaction (None: it has none, and takes the place of another for all), and its name.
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

    /// Who takes the place of a law at a place.
    fn takers(&self, (reaction, law): &Taker, place: &str) -> Vec<&Taker> {
        let all = self.0.get(&(law.clone(), place.to_string()));
        all.into_iter()
            .flatten()
            .filter(|(r, _)| r.is_none() || r == reaction)
            .collect()
    }

    /// Why a law gives way. None: nobody takes its place. It names the nearest one that does not give way itself: who takes the place, or
    /// who takes the place of that one. An error: there is none, they all give way to each other.
    fn by(&self, law: &Law, site: &Site) -> Result<Option<String>> {
        let place = site.place(law);
        let this = (site.reaction.clone(), law.id.clone());
        let mut todo = VecDeque::from(self.takers(&this, &place));
        if todo.is_empty() {
            return Ok(None);
        }
        let mut seen = BTreeSet::new();
        while let Some(taker) = todo.pop_front() {
            let next = self.takers(taker, &place);
            if next.is_empty() {
                return Ok(Some(format!("{} takes its place", taker.1)));
            }
            if seen.insert(taker) {
                todo.extend(next);
            }
        }
        Err(self.circle(&this, &place))
    }

    /// The refusal of the circle that is met on the way from a law to who takes its place.
    fn circle(&self, from: &Taker, place: &str) -> LawsError {
        let mut way = vec![from];
        let mut last = from;
        while let Some(next) = self.takers(last, place).first().copied() {
            if let Some(first) = way.iter().position(|t| *t == next) {
                way.drain(..first);
                break;
            }
            way.push(next);
            last = next;
        }
        let names: BTreeSet<&str> = way.iter().map(|(_, law)| law.as_str()).collect();
        let names: Vec<&str> = names.into_iter().collect();
        LawsError::why(format!(
            "{} take each other's place at {}",
            names.join(" and "),
            place.trim_start_matches('@')
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, Sources};
    use serde_json::{json, Value};

    /// A law that changes a word which the node has, instead of these others.
    fn law(id: &str, instead_of: &[&str]) -> Value {
        json!({"id": id, "on": ["a"], "do": [{"state": "a.x", "by": "1 s^-1"}], "instead_of": instead_of})
    }

    /// The same for nodes that have `y` too. The one here has not.
    fn elsewhere(id: &str, instead_of: &[&str]) -> Value {
        let mut row = law(id, instead_of);
        row["when"] = json!("a.y>0");
        row
    }

    /// Who acts at the one node, and who does not and why.
    fn bound(laws: &[Value]) -> std::result::Result<(Vec<String>, Vec<String>), String> {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {"x": ["1", "a number"], "y": ["1", "another number"]},
            "laws": laws
        });
        let things = json!({"t": {"nodes": {"a": {"state": {"x": "0"}}}}});
        let mut sources = Sources::default();
        sources.add("book", &book.to_string()).unwrap();
        sources.add("things", &things.to_string()).unwrap();
        let c = check(&sources, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let book = c.book.unwrap();
        let (mut places, mut stores) = (Places::default(), Stores::default());
        places
            .add(&book, &mut stores, "t", &c.things["t"], 0)
            .unwrap();
        let made = Binding::make(&book, &mut places, &mut stores).map_err(|e| e.to_string())?;
        let why = |a: &Asleep| {
            let because = a.because.clone();
            format!("{}: {}", a.law, because.unwrap_or(a.lacks.join(" ")))
        };
        let acts = made.laws.iter().map(|l| l.law.clone()).collect();
        Ok((acts, made.asleep.iter().map(why).collect()))
    }

    fn only(laws: &[Value], acts: &str, asleep: &[&str]) {
        let (awake, others) = bound(laws).unwrap();
        assert_eq!(awake, [acts]);
        assert_eq!(others, asleep);
    }

    #[test]
    fn a_law_that_gives_way_still_takes_the_place_of_others() {
        let row = [law("w1", &[]), law("w2", &["w1"]), law("w3", &["w2"])];
        let gone = ["w1: w3 takes its place", "w2: w3 takes its place"];
        only(&row, "w3", &gone);
        // Where the last one lacks a word it takes no place.
        let row = [law("w1", &[]), law("w2", &["w1"]), elsewhere("w3", &["w2"])];
        only(&row, "w2", &["w1: w2 takes its place", "w3: a.y"]);
    }

    #[test]
    fn laws_that_take_each_others_place_are_refused_where_they_meet() {
        let want = Err("w1 and w2 take each other's place at t.a".to_string());
        let two = [law("w1", &["w2"]), law("w2", &["w1"])];
        assert_eq!(bound(&two), want);
        // One that only stands behind the circle is not named.
        let behind = [law("w0", &[]), law("w1", &["w0", "w2"]), law("w2", &["w1"])];
        assert_eq!(bound(&behind), want);
        let three = [law("w1", &["w2"]), law("w2", &["w3"]), law("w3", &["w1"])];
        let all = "w1 and w2 and w3 take each other's place at t.a";
        assert_eq!(bound(&three), Err(all.to_string()));
        // No circle where one of them cannot act.
        let one = [law("w1", &["w2"]), elsewhere("w2", &["w1"])];
        only(&one, "w1", &["w2: a.y"]);
        // Somebody else takes the place of one of them, and so of both.
        let settled = [law("w1", &["w2"]), law("w2", &["w1"]), law("w3", &["w1"])];
        let gone = ["w1: w3 takes its place", "w2: w3 takes its place"];
        only(&settled, "w3", &gone);
    }
}
