//! Which law acts where (`bind`, `build`, `places`, `missing`, `order` of kernel.py).
//!
//! A binding is kept, and it hangs on the rows, the places and which stores there are, on no amount. If a node comes or gets a new sort of store, only
//! the laws are bound anew that stand there or looked there ([`Binding::change`]); all others stay as they are, and so do the islands that
//! none of this touches. What is kept is what [`Binding::make`] would bind from nothing ([`Binding::differs`]). Every change is noted
//! ([`super::kept`]), so it can be taken back. The world does this: it binds a change once to learn whom it touches, takes it back, brings
//! these to now by the laws of before, and binds it again (`World::bring_touched`, `World::bind_touched`).
//!
//! What is kept of a place: what came of each law there by itself, also of those that sleep or are refused, because another law decides whether they
//! count, and that one may come or go later ([`Lists`]).

mod acts;
pub mod build;
mod conditions;
mod draft;
pub mod islands;
mod push;
pub mod scope;
pub mod ways;

use super::gauge::Warmth;
use super::kept::{Kept, List, Undo};
use super::motion::Mover;
use super::place::{Link, Node, Places};
use super::signal::Wave;
use super::store::{SlotId, Stores};
use super::table::Table;
use super::world::GapNote;
use super::Ms;
use crate::book::{Book, Grain, Law};
use crate::error::{LawsError, Result};
use crate::expr::code::{Code, Op};
use build::{Built, Way};
use scope::{Gauges, Want};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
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
    /// The numbers in [`Gauges`] that its codes read, in the order of their first use.
    pub gauges: Vec<u32>,
}

impl Bound {
    /// The name under which [`super::signal::Signals`] keeps what the send at this place in `sends` told.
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

    /// Fills [`Bound::gauges`] from its codes.
    fn list_gauges(&mut self) {
        let (mut list, mut known) = (Vec::new(), BTreeSet::new());
        for code in self.codes() {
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
    fn plain(&self) -> Result<Bound> {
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
    fn books(&self) -> BTreeSet<SlotId> {
        let flows = self.flows.iter().flat_map(|f| f.what.slots());
        let loads = self.loads.iter().flat_map(|l| [l.from.heat, l.to.heat]);
        flows.chain(loads).collect()
    }

    /// The carriers of the lasting signals that it sends.
    fn sounds(&self) -> impl Iterator<Item = &String> + '_ {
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

/// Everything that is bound. Laws, islands and gauges have numbers that stay while they are there and mean nothing else ([`super::table`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Binding {
    pub gauges: Gauges,
    /// By key.
    pub laws: Table<Arc<Bound>>,
    /// By law and site.
    pub asleep: Kept<(String, Site), Asleep>,
    /// By first node. Every node that is not outside is in one.
    pub islands: Table<Island>,
    /// By [`SlotId`]; None for fixed stores, and for what a node heard before it was made deaf.
    pub seats: List<Option<Seat>>,
    /// Every carrier of the book that has a speed, by name. It hangs on the book alone: the first [`Binding::change`] fills it, and it is not taken
    /// back.
    pub waves: BTreeMap<String, Wave>,
    pub(super) lists: Lists,
}

/// Where the answer for a law stands: the text of [`Site::place`], the law, the reaction. So all laws at one place stand together.
type At = (String, String, Option<String>);

/// The order in which laws are bound: by law, by link or node, by reaction.
type Turn = (String, String, Option<String>);

/// What came of a law at a place, before any other law is asked.
#[derive(Clone, Debug, PartialEq)]
enum Found {
    Awake {
        bound: Arc<Bound>,
        ways: Vec<Way>,
    },
    Asleep(Asleep),
    /// It has every word here, but does what cannot be done.
    Refused(LawsError),
}

#[derive(Clone, Debug, PartialEq)]
struct Raw {
    site: Site,
    found: Found,
    /// The nodes that were looked at, without the ends of the site.
    seen: BTreeSet<String>,
}

impl Raw {
    fn gauges(&self) -> &[u32] {
        match &self.found {
            Found::Awake { bound, .. } => &bound.gauges,
            Found::Asleep(_) | Found::Refused(_) => &[],
        }
    }
}

/// What a binding must know to change only in part. Only this module and those below it write here.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Lists {
    /// Every node that was bound, and the number of its island; None: it is outside.
    home: Kept<String, Option<usize>>,
    /// Every link that was bound.
    links: Kept<String, ()>,
    sites: Kept<At, Raw>,
    /// A node, there or not, and a law that looked at it from elsewhere.
    watch: Kept<(String, At), ()>,
    /// What each law that acts moves by a path, by key; not those that move nothing by one.
    ways: Kept<String, Vec<Way>>,
    /// Who moves it: by key the law, and the place of the way in its list.
    taken: Kept<Way, BTreeMap<String, (String, usize)>>,
    /// Carrier, node and key of each running law that sends.
    sends: Kept<(String, String, String), ()>,
    /// A fixed store and the key of a law that can book on it.
    books: Kept<(SlotId, String), ()>,
}

impl Undo for Lists {
    /// In the order of the fields.
    type Mark = [usize; 8];
    fn mark(&self) -> [usize; 8] {
        [
            self.home.mark(),
            self.links.mark(),
            self.sites.mark(),
            self.watch.mark(),
            self.ways.mark(),
            self.taken.mark(),
            self.sends.mark(),
            self.books.mark(),
        ]
    }
    fn back(&mut self, [home, links, sites, watch, ways, taken, sends, books]: [usize; 8]) {
        self.home.back(home);
        self.links.back(links);
        self.sites.back(sites);
        self.watch.back(watch);
        self.ways.back(ways);
        self.taken.back(taken);
        self.sends.back(sends);
        self.books.back(books);
    }
    fn settle(&mut self) {
        self.home.settle();
        self.links.settle();
        self.sites.settle();
        self.watch.settle();
        self.ways.settle();
        self.taken.settle();
        self.sends.settle();
        self.books.settle();
    }
    fn is_settled(&self) -> bool {
        self.home.is_settled()
            && self.links.is_settled()
            && self.sites.is_settled()
            && self.watch.is_settled()
            && self.ways.is_settled()
            && self.taken.is_settled()
            && self.sends.is_settled()
            && self.books.is_settled()
    }
}

/// A moment of a [`Binding`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Marks {
    gauges: [usize; 4],
    laws: [usize; 3],
    asleep: usize,
    islands: [usize; 3],
    seats: usize,
    lists: [usize; 8],
}

impl Undo for Binding {
    type Mark = Marks;
    fn mark(&self) -> Marks {
        Marks {
            gauges: self.gauges.mark(),
            laws: self.laws.mark(),
            asleep: self.asleep.mark(),
            islands: self.islands.mark(),
            seats: self.seats.mark(),
            lists: self.lists.mark(),
        }
    }
    fn back(&mut self, to: Marks) {
        self.gauges.back(to.gauges);
        self.laws.back(to.laws);
        self.asleep.back(to.asleep);
        self.islands.back(to.islands);
        self.seats.back(to.seats);
        self.lists.back(to.lists);
    }
    fn settle(&mut self) {
        self.gauges.settle();
        self.laws.settle();
        self.asleep.settle();
        self.islands.settle();
        self.seats.settle();
        self.lists.settle();
    }
    fn is_settled(&self) -> bool {
        self.gauges.is_settled()
            && self.laws.is_settled()
            && self.asleep.is_settled()
            && self.islands.is_settled()
            && self.seats.is_settled()
            && self.lists.is_settled()
    }
}

/// What a [`Binding::change`] did, for the world that steps by it. Islands are named by their first node, because their numbers may have
/// gone to others.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    /// Islands of before that are gone, or whose step reads something else now. A law that keeps its key and does something else counts.
    pub old: BTreeSet<String>,
    /// Islands that are new, or whose step reads something else now.
    pub new: BTreeSet<String>,
    /// The numbers whose law came or went, sorted: what is remembered under them begins anew. A law that keeps its key keeps its number and what it
    /// remembers.
    pub laws: Vec<usize>,
    /// Those of `new` that have the same nodes as before.
    pub same_nodes: BTreeSet<String>,
    /// Node and carrier that is heard there only since now.
    pub ears: BTreeSet<(String, String)>,
    /// Those of the laws that sleep with gaps since now ([`Asleep::gaps`]).
    pub gaps: Vec<GapNote>,
}

impl Binding {
    /// Binds every law at every place where its letters fit, from nothing: a [`Binding::change`] of a binding without laws that touches every node. The
    /// numbers of laws and islands are 0, 1, 2 in the order of keys and of first nodes.
    pub fn make(book: &Book, places: &mut Places, stores: &mut Stores) -> Result<Binding> {
        let (made, _) = Binding::make_all(book, places, stores)?;
        Ok(made)
    }

    /// [`Binding::make`], and what it did: every law and every island is new.
    pub(super) fn make_all(
        book: &Book,
        places: &mut Places,
        stores: &mut Stores,
    ) -> Result<(Binding, Change)> {
        let all = places.nodes.keys().cloned().collect();
        let mut made = Binding::default();
        let change = made.change(book, places, stores, &all)?;
        made.settle();
        Ok((made, change))
    }

    /// Binds the laws anew that a change of the world can have touched. `touched`: every node that is new and every node that got a new sort of store.
    /// New links are found here. **On an error the caller goes back to its marks of the binding, the places and the stores;** until
    /// then nothing of them may be used.
    ///
    /// **Who is bound anew:** the laws at the touched nodes and at their links; at the ends of new links; at the nodes that a new node names, and at those
    /// that name it; and every law that looked at such a node from elsewhere, or looked for it when it was not there.
    ///
    /// Rounds: a law that can bring a kind to a node, or that reads a field or what arrives, needs stores there. The builder tells what is
    /// wanted; the stores are made with nothing in them, and the laws that those nodes touch are built again, until a round wants nothing (more
    /// than 60 rounds is an error). At last `instead_of`, doubled ways, islands.
    ///
    /// `instead_of` takes the other law away where this one has every word it needs, at the same nodes and link. (The prototype asks for
    /// the same reaction too; here a law without a reaction takes the place of the other for all its reactions.) A law that gives way still
    /// takes others away: if z stands instead of y and y instead of x, only z acts. All three tell the same thing, so x beside z
    /// would count it twice. Nobody takes a place elsewhere, so only the places are judged again at which something came out differently.
    ///
    /// Refused:
    /// * two laws that move the same thing between the same two nodes by the same `path`:
    ///   `<law> and <law> both move heat between x.n and x.o by the path "p"; one of them must go, or ...` (what: `heat` or the kind or tag).
    ///   Links do not count here: over two links it may be one flow told twice or two real ones, and only another path says which;
    /// * laws that take each other's place in a circle where they meet: none of them would act, and nothing tells which one should:
    ///   `x and y take each other's place at x.n`. If a law outside the circle takes the place of one of them, that one acts;
    /// * everything that [`build::law`] refuses, unless another law takes the place of the refused one.
    pub fn change(
        &mut self,
        book: &Book,
        places: &mut Places,
        stores: &mut Stores,
        touched: &BTreeSet<String>,
    ) -> Result<Change> {
        let mut change = Change::default();
        let mut nodes = touched.clone();
        nodes.extend(self.note_links(places));
        nodes.retain(|n| places.nodes.contains_key(n));
        let judged = self.rounds(book, places, stores, &mut nodes, &mut change.ears)?;

        let verdict = self.judge(book, &judged)?;
        let mut news = self.settle_sleep(book, verdict, &mut change.gaps);
        for node in nodes.iter().filter_map(|n| places.nodes.get(n)) {
            for bound in push::ways(book, node, &mut self.gauges)? {
                let old = self.laws.named(&bound.key);
                if old.is_some_and(|old| **old == bound) {
                    continue;
                }
                let held = old.map(|old| old.gauges.clone()).unwrap_or_default();
                self.gauges.hold(&bound.gauges);
                self.gauges.let_go(&held);
                news.come(Arc::new(bound), Vec::new());
            }
        }
        let put = self.put_laws(stores, news, &mut nodes, &mut change.laws)?;
        if self.waves.is_empty() {
            self.waves = Wave::all(book)?;
        }

        let region = self.regroup(book, places, stores, &nodes, &put.laws)?;
        let mut before = region.before;
        for (name, island) in self.refill(places, &region.nodes, &nodes, put.carriers) {
            // What an island in the region was before is known already, and a new one was nothing.
            if !region.nodes.contains(&name) {
                before.insert(name, island);
            }
        }
        self.compare(&before, &region.nodes, &put.laws, &mut change);
        self.gauges.sweep()?;
        Ok(change)
    }

    /// The law with this number.
    pub fn law(&self, number: usize) -> Option<&Bound> {
        let law = self.laws.get(number)?;
        Some(law)
    }

    /// The number of the island of a node. None: it is outside, or was never bound.
    pub fn home(&self, node: &str) -> Option<usize> {
        self.lists.home.get(node).copied().flatten()
    }

    /// Where a store stands.
    fn seat(&self, slot: SlotId) -> Option<Seat> {
        let place = usize::try_from(slot.0).ok()?;
        self.seats.get(place).copied().flatten()
    }

    /// The first nodes of the islands with a law that can book on this account.
    pub fn bookers(&self, slot: SlotId) -> BTreeSet<String> {
        let all = self.lists.books.range((slot, String::new())..);
        let its = all.take_while(|((of, _), ())| *of == slot);
        let first = its.filter_map(|((_, key), ())| {
            let node = self.laws.named(key)?.nodes.first()?;
            self.islands.get(self.home(node)?)?.nodes.first()
        });
        first.cloned().collect()
    }

    /// Notes the links that were never bound, and gives their ends.
    fn note_links(&mut self, places: &Places) -> BTreeSet<String> {
        let mut ends = BTreeSet::new();
        // No link ever goes away.
        if self.lists.links.len() == places.links.len() {
            return ends;
        }
        for link in places.links.values() {
            if self.lists.links.contains_key(&link.name) {
                continue;
            }
            self.lists.links.insert(link.name.clone(), ());
            ends.extend([link.a.clone(), link.b.clone()]);
            ends.extend(link.c.clone());
        }
        ends
    }

    /// Builds the laws near the touched nodes, and makes the stores that they want, until they want none. Gives the places at which something came
    /// out differently. Nodes with new stores come to `touched`.
    fn rounds(
        &mut self,
        book: &Book,
        places: &mut Places,
        stores: &mut Stores,
        touched: &mut BTreeSet<String>,
        ears: &mut BTreeSet<(String, String)>,
    ) -> Result<BTreeSet<String>> {
        let mut judged = BTreeSet::new();
        let mut nodes = self.widened(places, touched);
        // Those that wait for a store. What was known of them before stays until then.
        let mut waiting: BTreeMap<Turn, Site> = BTreeMap::new();
        for _ in 0..ROUNDS {
            let mut todo = self.sites_at(book, places, &nodes);
            todo.append(&mut waiting);
            let mut wants: BTreeSet<Want> = BTreeSet::new();
            for (turn, site) in todo {
                let Some(law) = book.laws.get(&turn.0) else {
                    continue;
                };
                let mut seen = BTreeSet::new();
                let built = build::law(
                    book,
                    places,
                    stores,
                    &mut self.gauges,
                    law,
                    &site,
                    &mut seen,
                );
                let found = match built {
                    Ok(Built::Awake { bound, ways }) => Found::Awake {
                        bound: Arc::from(bound),
                        ways,
                    },
                    Ok(Built::Asleep(a)) => Found::Asleep(a),
                    Ok(Built::Wants(w)) => {
                        wants.extend(w);
                        waiting.insert(turn, site);
                        continue;
                    }
                    Err(e) => Found::Refused(e),
                };
                let place = site.place(law);
                let at = (place.clone(), law.id.clone(), site.reaction.clone());
                if self.keep(at, Raw { site, found, seen }) {
                    judged.insert(place);
                }
            }
            if wants.is_empty() {
                return Ok(judged);
            }
            nodes.clear();
            for want in wants {
                let node = match want {
                    Want::Kind { node, kind } => {
                        places.stuff(book, stores, &node, &kind)?;
                        node
                    }
                    Want::Field { node, field } => {
                        places.field(book, stores, &node, &field)?;
                        node
                    }
                    Want::Ear { node, carrier } => {
                        places.ear(book, stores, &node, &carrier)?;
                        ears.insert((node.clone(), carrier));
                        node
                    }
                };
                nodes.insert(node);
            }
            touched.extend(nodes.iter().cloned());
        }
        Err(LawsError::why(format!(
            "after {ROUNDS} rounds the laws still ask for new stores"
        )))
    }

    /// The touched nodes, and for each new one those that it names and those that name it.
    fn widened(&self, places: &Places, touched: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = touched.clone();
        for name in touched {
            if self.lists.home.contains_key(name) {
                continue;
            }
            let whom = places.nodes.get(name).into_iter();
            out.extend(whom.flat_map(|n| n.refs.values().cloned()));
            out.extend(places.naming(name).map(|n| n.name.clone()));
        }
        out
    }

    /// Every law at these nodes and at their links, and every law that looked at one of them from elsewhere.
    fn sites_at(
        &self,
        book: &Book,
        places: &Places,
        nodes: &BTreeSet<String>,
    ) -> BTreeMap<Turn, Site> {
        let here: Vec<&Node> = nodes.iter().filter_map(|n| places.nodes.get(n)).collect();
        let links = nodes.iter().flat_map(|n| places.links_of(n));
        let links: BTreeMap<&String, &Link> = links.map(|l| (&l.name, l)).collect();
        let mut out = BTreeMap::new();
        for law in book.laws.values() {
            let all = build::sites(book, law, here.iter().copied(), links.values().copied());
            out.extend(all.into_iter().map(|site| (turn(law, &site), site)));
        }
        for node in nodes {
            let first: At = (String::new(), String::new(), None);
            let from = self.lists.watch.range((node.clone(), first)..);
            for ((_, at), ()) in from.take_while(|((of, _), ())| of == node) {
                if let (Some(law), Some(raw)) = (book.laws.get(&at.1), self.lists.sites.get(at)) {
                    out.insert(turn(law, &raw.site), raw.site.clone());
                }
            }
        }
        out
    }

    /// Keeps what came of a law at a place. Gives whether it is something else than before; who was looked at does not count for that.
    fn keep(&mut self, at: At, mut raw: Raw) -> bool {
        let Site { a, b, c, .. } = &raw.site;
        for end in [Some(a), b.as_ref(), c.as_ref()].into_iter().flatten() {
            raw.seen.remove(end);
        }
        let old = self.lists.sites.get(&at);
        if old == Some(&raw) {
            return false;
        }
        let differs = old.is_none_or(|old| old.found != raw.found);
        let held = old.map(|old| old.gauges().to_vec()).unwrap_or_default();
        let seen = old.map(|old| old.seen.clone()).unwrap_or_default();
        self.gauges.hold(raw.gauges());
        self.gauges.let_go(&held);
        for node in seen.difference(&raw.seen) {
            self.lists.watch.remove(&(node.clone(), at.clone()));
        }
        for node in raw.seen.difference(&seen) {
            self.lists.watch.insert((node.clone(), at.clone()), ());
        }
        self.lists.sites.insert(at, raw);
        differs
    }

    /// Which laws act at these places and which give way.
    fn judge(&self, book: &Book, places: &BTreeSet<String>) -> Result<Verdict> {
        let mut here: BTreeMap<Turn, (&Law, &Raw)> = BTreeMap::new();
        for place in places {
            let first: At = (place.clone(), String::new(), None);
            let from = self.lists.sites.range(first..);
            for ((_, law, _), raw) in from.take_while(|((of, _, _), _)| of == place) {
                if let Some(law) = book.laws.get(law) {
                    here.insert(turn(law, &raw.site), (law, raw));
                }
            }
        }
        let mut replaced = Replaced::default();
        for (law, raw) in here.values() {
            if matches!(raw.found, Found::Awake { .. }) {
                replaced.note(law, &raw.site);
            }
        }
        for (law, raw) in here.values() {
            if matches!(raw.found, Found::Refused(_)) {
                replaced.note(law, &raw.site);
            }
        }

        let mut out = Verdict::default();
        for (law, raw) in here.values() {
            let Found::Asleep(one) = &raw.found else {
                continue;
            };
            let mut one = one.clone();
            // Where another law stands instead, nobody misses the one that sleeps.
            if !one.gaps.is_empty() && replaced.by(law, &one.site)?.is_some() {
                one.gaps.clear();
            }
            out.asleep.push(one);
        }
        let mut faults = BTreeMap::new();
        for (law, raw) in here.values() {
            let Found::Refused(e) = &raw.found else {
                continue;
            };
            match replaced.by(law, &raw.site)? {
                Some(because) => out.asleep.push(replaced_at(law, &raw.site, because)),
                None => {
                    faults.insert(raw.site.key(law), e.clone());
                }
            }
        }
        if let Some((_, e)) = faults.pop_first() {
            return Err(e);
        }
        for (law, raw) in here.values() {
            let Found::Awake { bound, ways } = &raw.found else {
                continue;
            };
            match replaced.by(law, &raw.site)? {
                Some(because) => out.asleep.push(replaced_at(law, &raw.site, because)),
                None => out.awake.push((Arc::clone(bound), ways.clone())),
            }
        }
        Ok(out)
    }

    /// Writes down who sleeps now, and gives the laws that go and those that come or do something else.
    fn settle_sleep(&mut self, book: &Book, verdict: Verdict, gaps: &mut Vec<GapNote>) -> News {
        let mut news = News::default();
        for one in verdict.asleep {
            if let Some(law) = book.laws.get(&one.law) {
                let key = one.site.key(law);
                if self.laws.number(&key).is_some() {
                    news.go.insert(key);
                }
            }
            let name = (one.law.clone(), one.site.clone());
            if self.asleep.get(&name) != Some(&one) {
                gaps.extend(one.gaps.iter().cloned());
                self.asleep.insert(name, one);
            }
        }
        for (bound, ways) in verdict.awake {
            self.asleep.remove(&(bound.law.clone(), bound.site.clone()));
            if self.laws.named(&bound.key) != Some(&bound) {
                news.come(bound, ways);
            }
        }
        news
    }

    /// Puts laws in and takes laws out. `nodes` gets all their nodes, those of before too; `numbers` the numbers whose law came or went.
    fn put_laws(
        &mut self,
        stores: &Stores,
        news: News,
        nodes: &mut BTreeSet<String>,
        numbers: &mut Vec<usize>,
    ) -> Result<Put> {
        let mut put = Put::default();
        for key in news.go.iter().chain(news.come.keys()) {
            if let Some(old) = self.laws.named(key).cloned() {
                nodes.extend(old.nodes.iter().cloned());
                put.carriers.extend(old.sounds().cloned());
                self.unlist(&old);
            }
        }
        for key in &news.go {
            numbers.extend(self.laws.remove(key));
        }
        let mut moved: BTreeSet<Way> = BTreeSet::new();
        for (key, (bound, ways)) in news.come {
            nodes.extend(bound.nodes.iter().cloned());
            put.carriers.extend(bound.sounds().cloned());
            self.list(stores, &bound, &ways);
            moved.extend(ways);
            let is_new = self.laws.number(&key).is_none();
            let number = self.laws.put(&key, bound);
            if is_new {
                numbers.push(number);
            }
            put.laws.insert(number);
        }
        numbers.sort_unstable();
        numbers.dedup();
        self.no_doubles(&moved)?;
        Ok(put)
    }

    /// Takes a law out of the lists beside the laws.
    fn unlist(&mut self, law: &Bound) {
        for carrier in law.sounds() {
            let row = (carrier.clone(), law.site.a.clone(), law.key.clone());
            self.lists.sends.remove(&row);
        }
        for slot in law.books() {
            self.lists.books.remove(&(slot, law.key.clone()));
        }
        let ways = self.lists.ways.get(&law.key).cloned();
        for way in ways.into_iter().flatten() {
            let mut who = self.lists.taken.get(&way).cloned().unwrap_or_default();
            who.remove(&law.key);
            if who.is_empty() {
                self.lists.taken.remove(&way);
            } else {
                self.lists.taken.insert(way, who);
            }
        }
        self.lists.ways.remove(&law.key);
    }

    /// Puts a law into the lists beside the laws.
    fn list(&mut self, stores: &Stores, law: &Bound, ways: &[Way]) {
        for carrier in law.sounds() {
            let row = (carrier.clone(), law.site.a.clone(), law.key.clone());
            self.lists.sends.insert_new(row, ());
        }
        for slot in law.books() {
            if stores.row(slot).is_some_and(|r| r.fixed) {
                self.lists.books.insert((slot, law.key.clone()), ());
            }
        }
        for (place, way) in ways.iter().enumerate() {
            let mut who = self.lists.taken.get(way).cloned().unwrap_or_default();
            let me = (law.law.clone(), place);
            who.entry(law.key.clone()).or_insert(me);
            self.lists.taken.insert(way.clone(), who);
        }
        if !ways.is_empty() {
            self.lists.ways.insert(law.key.clone(), ways.to_vec());
        }
    }

    /// Refuses two laws that move the same by one of these ways. Of several such pairs the one is told that is met first when all laws are gone through
    /// in the order of their keys.
    fn no_doubles(&self, ways: &BTreeSet<Way>) -> Result<()> {
        let mut found: Option<((&String, usize), LawsError)> = None;
        for way in ways {
            let Some(who) = self.lists.taken.get(way) else {
                continue;
            };
            let mut pairs = who.iter().zip(who.iter().skip(1));
            let Some((first, second)) = pairs.find(|((_, (a, _)), (_, (b, _)))| a != b) else {
                continue;
            };
            let ((key, (law, _)), (other_key, (other_law, place))) = (first, second);
            let rank = (other_key, *place);
            if found.as_ref().is_none_or(|(least, _)| rank < *least) {
                found = Some((rank, twice([law, key], [other_law, other_key], way)));
            }
        }
        found.map_or(Ok(()), |(_, e)| Err(e))
    }

    /// The nodes from which running laws send a carrier, sorted; one stands there once for each such law.
    fn senders<'a>(&'a self, carrier: &'a str) -> impl Iterator<Item = &'a String> + 'a {
        let first = (carrier.to_string(), String::new(), String::new());
        let its = self.lists.sends.range(first..);
        let its = its.take_while(move |((of, _, _), ())| of == carrier);
        its.map(|((_, node, _), ())| node)
    }

    /// Does a running law send this carrier from this node?
    fn sends_from(&self, carrier: &str, node: &str) -> bool {
        let first = (carrier.to_string(), node.to_string(), String::new());
        let next = self.lists.sends.range(first..).next();
        next.is_some_and(|((of, from, _), ())| of == carrier && from == node)
    }

    /// Tells which islands are new, are gone or read something else now. `before` holds those that may have changed, `nodes` are those that were put
    /// together anew, and `put` are the numbers of the laws that came or do something else.
    fn compare(
        &self,
        before: &BTreeMap<String, Island>,
        nodes: &BTreeSet<String>,
        put: &BTreeSet<usize>,
        change: &mut Change,
    ) {
        for (name, old) in before {
            let new = self.islands.named(name);
            if let Some(new) = new {
                if same_step(old, new) && new.laws.iter().all(|l| !put.contains(l)) {
                    continue;
                }
                if new.nodes == old.nodes {
                    change.same_nodes.insert(name.clone());
                }
                change.new.insert(name.clone());
            }
            change.old.insert(name.clone());
        }
        let islands: BTreeSet<usize> = nodes.iter().filter_map(|n| self.home(n)).collect();
        let islands = islands.into_iter().filter_map(|i| self.islands.get(i));
        let names = islands.filter_map(|i| i.nodes.first());
        let new = names.filter(|n| !before.contains_key(*n));
        change.new.extend(new.cloned());
    }

    /// The first thing that is bound here in another way than in `other`; None: the same laws act at the same places, the same others sleep for the
    /// same reasons, and the same nodes are stepped together ([`super::World::check_kept`]). Numbers of laws, islands and gauges do not count: laws are
    /// compared by key, islands by first node, gauges by what they read.
    pub fn differs(&self, other: &Binding) -> Option<String> {
        self.other_law(other)
            .map(|key| format!("the law {key}"))
            .or_else(|| {
                let (law, site) = first_other(&self.asleep, &other.asleep)?;
                Some(format!("the sleep of {law} at {site:?}"))
            })
            .or_else(|| {
                let island = first_other(&self.plain_islands(), &other.plain_islands())?;
                Some(format!("the island {island}"))
            })
            .or_else(|| {
                let node = first_other(&self.plain_homes(), &other.plain_homes())?;
                Some(format!("the island of {node}"))
            })
            .or_else(|| {
                let (one, two) = (&self.lists, &other.lists);
                let rest = [
                    (
                        self.plain_seats() != other.plain_seats(),
                        "the seats of the stores",
                    ),
                    (self.waves != other.waves, "the carriers"),
                    (one.links != two.links, "the links"),
                    (one.watch != two.watch, "who looks at whom"),
                    (one.ways != two.ways, "what moves by a path"),
                    (one.taken != two.taken, "who moves it by a path"),
                    (one.sends != two.sends, "who sends"),
                    (one.books != two.books, "who books on an account"),
                ];
                let (_, what) = rest.into_iter().find(|(differ, _)| *differ)?;
                Some(what.to_string())
            })
    }

    /// The key of the first law that is not the same in both.
    fn other_law(&self, other: &Binding) -> Option<String> {
        let keys = |b: &Binding| -> Vec<String> { b.laws.iter().map(|l| l.key.clone()).collect() };
        let mut all: BTreeSet<String> = keys(self).into_iter().collect();
        all.extend(keys(other));
        all.into_iter().find(|key| {
            let (one, two) = (self.laws.named(key), other.laws.named(key));
            let (Some(one), Some(two)) = (one, two) else {
                return true;
            };
            let read = one.gauges.iter().map(|n| self.gauges.get(*n));
            let same = read.eq(two.gauges.iter().map(|n| other.gauges.get(*n)));
            let same = same && matches!((one.plain(), two.plain()), (Ok(a), Ok(b)) if a == b);
            !same
        })
    }

    /// The islands by first node, without the numbers of their laws, and the keys of these.
    fn plain_islands(&self) -> BTreeMap<String, (Island, Vec<String>)> {
        let mut out = BTreeMap::new();
        for (name, _, island) in self.islands.numbered() {
            let laws = island.laws.iter().filter_map(|l| self.law(*l));
            let keys = laws.map(|l| l.key.clone()).collect();
            let mut island = island.clone();
            island.laws.clear();
            out.insert(name.to_string(), (island, keys));
        }
        out
    }

    /// The first node of an island.
    fn first_node(&self, island: usize) -> Option<&str> {
        self.islands.get(island)?.nodes.first().map(String::as_str)
    }

    /// Each node and the first node of its island.
    fn plain_homes(&self) -> BTreeMap<String, Option<&str>> {
        let all = self.lists.home.iter();
        all.map(|(node, island)| (node.clone(), island.and_then(|i| self.first_node(i))))
            .collect()
    }

    /// By store: the first node of its island and its place there. Stores that have no seat are left out: how many of them were opened since is of no
    /// interest.
    fn plain_seats(&self) -> Vec<(usize, Option<&str>, usize)> {
        let all = self.seats.iter().enumerate();
        all.filter_map(|(slot, seat)| {
            let seat = (*seat)?;
            Some((slot, self.first_node(seat.island), seat.place))
        })
        .collect()
    }
}

/// Would a step of both read the same, but for what their laws are, and does what it tells go by the same paths? Who goes beside, which places are told
/// elsewhere, and routes that came or went, a step does not ask.
fn same_step(one: &Island, other: &Island) -> bool {
    if other.ways.reads_elsewhere(&one.ways) {
        return false;
    }
    let read = |island: &Island| -> Island {
        let mut out = island.clone();
        out.ways.beside.clear();
        out.ways.places.clear();
        out.ways.outside.clear();
        out
    };
    read(one) == read(other)
}

/// The first key under which two maps do not hold the same.
fn first_other<K: Ord + Clone, V: PartialEq>(
    one: &BTreeMap<K, V>,
    other: &BTreeMap<K, V>,
) -> Option<K> {
    let mut keys = one.keys().chain(other.keys());
    keys.find(|key| one.get(*key) != other.get(*key)).cloned()
}

fn turn(law: &Law, site: &Site) -> Turn {
    let name = site.link.as_ref().unwrap_or(&site.a);
    (law.id.clone(), name.clone(), site.reaction.clone())
}

/// What the laws at some places come to when all of them are asked.
#[derive(Default)]
struct Verdict {
    asleep: Vec<Asleep>,
    awake: Vec<(Arc<Bound>, Vec<Way>)>,
}

/// Laws that change.
#[derive(Default)]
struct News {
    /// The keys of those that act no more.
    go: BTreeSet<String>,
    /// Those that are new or do something else, by key, each with what it moves by a path.
    come: BTreeMap<String, (Arc<Bound>, Vec<Way>)>,
}

impl News {
    fn come(&mut self, bound: Arc<Bound>, ways: Vec<Way>) {
        self.come.insert(bound.key.clone(), (bound, ways));
    }
}

/// What was changed by [`Binding::put_laws`].
#[derive(Default)]
struct Put {
    /// The numbers of the laws that are new or do something else.
    laws: BTreeSet<usize>,
    /// What the laws that changed send all the time, or sent.
    carriers: BTreeSet<String>,
}

/// Two laws, each with its key. The keys name the links.
fn twice([law, key]: [&String; 2], [other_law, other_key]: [&String; 2], way: &Way) -> LawsError {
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

fn replaced_at(law: &Law, site: &Site, because: String) -> Asleep {
    Asleep {
        law: law.id.clone(),
        site: site.clone(),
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
    use super::super::gauge::Gauge;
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
        Ok((acts, made.asleep.values().map(why).collect()))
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

    /// A world of places without time, to which things are added one by one.
    struct Scene {
        book: Book,
        things: BTreeMap<String, crate::thing::Thing>,
        places: Places,
        stores: Stores,
        binding: Binding,
    }

    impl Scene {
        fn new(laws: &Value, things: &Value) -> Scene {
            let kind = json!({"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"});
            let book = json!({
                "world": {"T_air": "300 K"},
                "words": {
                    "x": ["1", "a number"], "y": ["1", "another number"], "z": ["1", "a third"],
                    "k": ["W K^-1", "heat that goes"], "j": ["W K^-1", "the same again"]
                },
                "kinds": {"k1": kind, "k2": kind, "k3": kind},
                "paths": ["p"],
                "laws": laws
            });
            Scene::of(&book, things)
        }

        fn of(book: &Value, things: &Value) -> Scene {
            let mut sources = Sources::default();
            sources.add("book", &book.to_string()).unwrap();
            sources.add("things", &things.to_string()).unwrap();
            let c = check(&sources, false);
            assert!(c.ok(), "{:?}", c.first_fault());
            Scene {
                book: c.book.unwrap(),
                things: c.things,
                places: Places::default(),
                stores: Stores::default(),
                binding: Binding::default(),
            }
        }

        fn change(&mut self, touched: &BTreeSet<String>) -> Result<Change> {
            let (places, stores) = (&mut self.places, &mut self.stores);
            let done = self.binding.change(&self.book, places, stores, touched);
            if done.is_ok() {
                self.is_as_bound_anew();
            }
            done
        }

        fn add(&mut self, id: &str) -> Result<Change> {
            let thing = &self.things[id];
            self.places
                .add(&self.book, &mut self.stores, id, thing, 0)
                .unwrap();
            let new = thing.nodes.keys().map(|n| format!("{id}.{n}")).collect();
            self.change(&new)
        }

        /// A new sort of store in a node.
        fn brings(&mut self, node: &str, kind: &str) -> Change {
            self.places
                .stuff(&self.book, &mut self.stores, node, kind)
                .unwrap();
            self.change(&set(&[node])).unwrap()
        }

        fn is_as_bound_anew(&self) {
            let (mut places, mut stores) = (self.places.clone(), self.stores.clone());
            let made = Binding::make(&self.book, &mut places, &mut stores).unwrap();
            assert_eq!(self.binding.differs(&made), None);
            assert_eq!(made.differs(&self.binding), None);
            assert!(places == self.places && stores == self.stores);
        }

        fn keys(&self) -> Vec<&str> {
            self.binding.laws.iter().map(|l| l.key.as_str()).collect()
        }

        fn islands(&self) -> Vec<Vec<&str>> {
            let all = self.binding.islands.iter();
            all.map(|i| i.nodes.iter().map(String::as_str).collect())
                .collect()
        }
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    /// A law by which the node that `a` names as its lord changes `x`, instead of these others. `b`: with this end too, of which it reads only a number.
    fn led(id: &str, instead_of: &[&str], b: bool) -> Value {
        let mut row = json!({"id": id, "on": {"a": null, "top": "a.lord"}, "instead_of": instead_of,
            "do": [{"state": "a.x", "by": "top.y*1 s^-1"}]});
        if b {
            row["on"]["b"] = Value::Null;
            row["do"][0]["by"] = json!("top.y*b.z*1 s^-1");
        }
        row
    }

    #[test]
    fn a_node_that_comes_later_wakes_the_law_that_looked_for_it_and_this_can_be_undone() {
        let things = json!({
            "one": {"nodes": {"n": {"ref": {"lord": "top.n"}, "state": {"x": "0"}}}},
            "top": {"nodes": {"n": {"state": {"y": "2"}}}}
        });
        let mut s = Scene::new(&json!([law("w1", &[]), led("w2", &["w1"], false)]), &things);
        let first = s.add("one").unwrap();
        assert_eq!((first.old, first.new), (set(&[]), set(&["one.n"])));
        assert_eq!(s.keys(), ["w1@one.n"]);

        let before = (s.binding.clone(), s.places.clone(), s.stores.clone());
        let marks = (s.binding.mark(), s.places.mark(), s.stores.mark());
        let change = s.add("top").unwrap();
        assert_eq!(s.keys(), ["w2@one.n"]);
        assert_eq!(s.islands(), [["one.n", "top.n"]]);
        assert_eq!(
            (&change.old, &change.new),
            (&set(&["one.n"]), &set(&["one.n"]))
        );
        assert!(change.same_nodes.is_empty());
        // The one took the number of the other, so what was remembered under it is void.
        assert_eq!(change.laws, [0]);
        let mut because = s
            .binding
            .asleep
            .values()
            .filter_map(|a| a.because.as_deref());
        assert_eq!(because.next(), Some("w2 takes its place"));
        assert!(s.binding.differs(&before.0).is_some());

        s.binding.back(marks.0);
        s.places.back(marks.1);
        s.stores.back(marks.2);
        assert_eq!(s.binding.differs(&before.0), None);
        // The numbers are the old ones too.
        assert!((&s.binding, &s.places, &s.stores) == (&before.0, &before.1, &before.2));
        assert_eq!(s.add("top").unwrap(), change);
    }

    #[test]
    fn a_node_with_one_store_more_has_new_gauges_and_the_old_numbers_are_used_again() {
        let mut row = law("w1", &[]);
        row["when"] = json!("a.T>1 K");
        let node = json!({"stuff": {"k1": "1 kg"}, "state": {"x": "0"}});
        let mut s = Scene::new(&json!([row]), &json!({"t": {"nodes": {"n": node}}}));
        s.add("t").unwrap();
        // The number of the temperature, and how many kinds it adds up.
        let reads = |s: &Scene| -> (u32, usize) {
            let [n] = s.binding.law(0).unwrap().gauges[..] else {
                panic!("{:?}", s.binding.law(0));
            };
            let Some(Gauge::Temperature(w)) = s.binding.gauges.get(n) else {
                panic!("{:?}", s.binding.gauges);
            };
            (n, w.kinds.len())
        };
        assert_eq!(reads(&s), (0, 1));
        let change = s.brings("t.n", "k2");
        assert_eq!(reads(&s), (1, 2));
        assert_eq!(s.binding.gauges.get(0), None);
        // It is the same law, so it remembers what it did; but a step reads something else.
        let all = set(&["t.n"]);
        assert!(change.laws.is_empty());
        assert_eq!((&change.old, &change.new), (&all, &all));
        assert_eq!(change.same_nodes, all);
        s.brings("t.n", "k3");
        assert_eq!(reads(&s), (0, 3));
        assert_eq!(s.binding.gauges.iter().count(), 1);

        // Where nothing changed nothing is told.
        assert_eq!(s.change(&all), Ok(Change::default()));
    }

    #[test]
    fn islands_join_and_split_and_their_numbers_are_used_again() {
        let ties =
            json!({"id": "w1", "on": ["a", "b"], "do": [{"state": "a.x", "by": "b.x*1 s^-1"}]});
        let things = json!({
            "pair": {
                "nodes": {
                    "n": {"ref": {"lord": "top.n"}, "state": {"x": "0"}},
                    "o": {"state": {"x": "1"}, "par": {"z": "1"}}
                },
                "links": [{"a": "n", "b": "o"}]
            },
            "top": {"nodes": {"n": {"state": {"x": "0", "y": "2"}}}},
            "tie": {"nodes": {"n": {}}, "links": [{"a": "pair.o", "b": "top.n"}]}
        });
        let mut s = Scene::new(&json!([ties, led("w2", &["w1"], true)]), &things);
        s.add("pair").unwrap();
        assert_eq!(s.islands(), [["pair.n", "pair.o"]]);

        // Another law acts there now, and it reads nothing of the second node that can change.
        let change = s.add("top").unwrap();
        assert_eq!(s.keys(), ["w2@pair.n>pair.o/pair#0"]);
        assert_eq!(s.islands(), [vec!["pair.n", "top.n"], vec!["pair.o"]]);
        assert_eq!(change.old, set(&["pair.n"]));
        assert_eq!(change.new, set(&["pair.n", "pair.o"]));
        assert_eq!(s.binding.islands.number("pair.o"), Some(1));

        // A link between two old nodes, of which only the new thing tells.
        let change = s.add("tie").unwrap();
        assert_eq!(
            s.islands(),
            [vec!["pair.n", "pair.o", "top.n"], vec!["tie.n"]]
        );
        assert_eq!(change.old, set(&["pair.n", "pair.o"]));
        assert_eq!(change.new, set(&["pair.n", "tie.n"]));
        assert_eq!(s.binding.islands.number("tie.n"), Some(1));
        assert_eq!(s.binding.home("pair.o"), Some(0));
        assert_eq!(s.binding.home("nobody.n"), None);
    }

    #[test]
    fn a_way_that_a_later_link_doubles_is_refused() {
        let passes = |id: &str, word: &str| {
            json!({"id": id, "on": ["a", "b"], "path": "p",
                "do": [{"energy": format!("l.{word}*(a.T-b.T)"), "from": "a", "to": "b"}]})
        };
        let node = json!({"stuff": {"k1": "1 kg"}});
        let things = json!({
            "two": {
                "nodes": {"n": node, "o": node},
                "links": [{"a": "n", "b": "o", "par": {"k": "1 W K^-1"}}]
            },
            "tie": {
                "nodes": {"n": {}},
                "links": [{"a": "two.o", "b": "two.n", "par": {"j": "1 W K^-1"}}]
            }
        });
        let mut s = Scene::new(&json!([passes("w1", "k"), passes("w2", "j")]), &things);
        s.add("two").unwrap();
        let before = s.binding.clone();
        let mark = s.binding.mark();
        let e = s.add("tie").unwrap_err().to_string();
        assert_eq!(
            e,
            "w1 and w2 both move heat between two.n and two.o by the path \"p\"; one of them must go, or, if both flows are real, one needs another path, a new name under \"paths\" (they are w1@two.n>two.o/two#0 and w2@two.o>two.n/tie#0)"
        );
        s.binding.back(mark);
        assert!(s.binding == before);
    }

    #[test]
    fn who_can_book_on_an_account_is_known() {
        let mut row = law("w1", &[]);
        row["outside"] = json!("for the test");
        row["path"] = json!("p");
        row["do"] = json!([{"energy": "a.x*1 W", "from": "w", "to": "a"}]);
        let with = |x: Value| json!({"nodes": {"n": {"stuff": {"k1": "1 kg"}, "state": x}}});
        let things = json!({"one": with(json!({"x": "1"})), "two": with(json!({"x": "1"})), "not": with(json!({}))});
        let mut s = Scene::new(&json!([row]), &things);
        for id in ["one", "two", "not"] {
            s.add(id).unwrap();
        }
        let account = s.stores.find("~out.E.given/w1").unwrap();
        assert_eq!(s.binding.bookers(account), set(&["one.n", "two.n"]));
        let heat = s.stores.find("one.n.H").unwrap();
        assert!(s.binding.bookers(heat).is_empty());
    }

    #[test]
    fn what_a_node_hears_no_more_has_no_seat() {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {"got": ["1", "how often"]},
            "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}},
            "laws": [{"id": "w1", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5",
                "do": [{"state": "a.got", "by": "1"}]}]
        });
        let things = json!({"t": {"nodes": {"n": {"state": {"got": "0"}}}}});
        let mut s = Scene::of(&book, &things);
        s.add("t").unwrap();
        let ear = s.places.nodes["t.n"].gets["hum"].values().copied().next();
        let ear = ear.unwrap();
        assert!(s.binding.seat(ear).is_some());

        s.places.deafen("t.n", "hum").unwrap();
        let (nodes, laws) = (set(&["t.n"]), BTreeSet::new());
        s.binding
            .regroup(&s.book, &s.places, &s.stores, &nodes, &laws)
            .unwrap();
        assert_eq!(s.binding.seat(ear), None);
        // All others stand where the island has them.
        let got = s.places.nodes["t.n"].state["got"];
        let seat = s.binding.seat(got).unwrap();
        let island = s.binding.islands.get(seat.island).unwrap();
        assert_eq!(island.slots[seat.place], got);
        assert!(!island.slots.contains(&ear));
    }

    #[test]
    fn who_goes_beside_somebody_does_not_end_his_step() {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "vx": ["m s^-1", "speed"], "tone": ["1", "what is sent"], "got": ["1", "how often"]
            },
            "motions": {"x": {"speed": "vx", "inertia": "m"}},
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}},
            "laws": [
                {"id": "w1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.tone"}}]},
                {"id": "w2", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5",
                 "do": [{"state": "a.got", "by": "1"}]}
            ]
        });
        let at = |x: &str, state: Value| {
            let par = json!({"x": x, "y": "0 m", "z": "0 m"});
            json!({"nodes": {"n": {"stuff": {"k1": "1 kg"}, "par": par, "state": state}}})
        };
        let things = json!({
            "sends": at("0 m", json!({"tone": "1"})),
            "near": at("5 m", json!({"got": "0"})),
            "runs": at("9 m", json!({"got": "0", "vx": "1 m s^-1"}))
        });
        let mut s = Scene::of(&book, &things);
        s.add("sends").unwrap();
        // Two that stand still need know nothing of each other.
        let change = s.add("near").unwrap();
        assert_eq!((change.old, change.new), (set(&[]), set(&["near.n"])));
        let pair = ("near.n".to_string(), "hum".to_string());
        assert_eq!(change.ears, BTreeSet::from([pair]));

        let change = s.add("runs").unwrap();
        assert_eq!((change.old, change.new), (set(&[]), set(&["runs.n"])));
        let ways = |name: &str| &s.binding.islands.named(name).unwrap().ways;
        assert_eq!(ways("sends.n").beside, set(&["runs.n"]));
        assert!(ways("near.n").beside.is_empty());
        let [goer] = ways("runs.n").goers.as_slice() else {
            panic!("{:?}", ways("runs.n"));
        };
        assert_eq!((goer.node.as_str(), goer.routes.len()), ("runs.n", 1));
    }

    #[test]
    fn who_reads_something_else_of_the_outside_is_changed_and_nobody_beside() {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "wind": ["m s^-1", "how fast the air goes"],
                "tone": ["1", "what is sent"], "got": ["1", "how often"]
            },
            "carriers": {"hum": {"sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "speed": "m.wind"}},
            "laws": [
                {"id": "w1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.tone"}}]},
                {"id": "w2", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5",
                 "do": [{"state": "a.got", "by": "1"}]}
            ]
        });
        let at = |x: &str, state: Value| json!({"par": {"x": x, "y": "0 m", "z": "0 m"}, "state": state});
        let air = json!({"outside": true, "par": {"wind": "5 m s^-1"}});
        let things = json!({
            "sends": {"nodes": {"n": at("0 m", json!({"tone": "1"}))}},
            "near": {"nodes": {"n": at("5 m", json!({"got": "0"}))}},
            "far": {"nodes": {"n": at("9 m", json!({"got": "0"})), "o": air}, "links": [{"a": "n", "b": "o"}]},
            "open": {"nodes": {"o": air}, "links": [{"a": "o", "b": "near.n"}]},
            "more": {"nodes": {"o": air}, "links": [{"a": "o", "b": "near.n"}]},
            "next": {"nodes": {"o": air}, "links": [{"a": "o", "b": "near.n"}]}
        });
        let mut s = Scene::of(&book, &things);
        for id in ["sends", "near"] {
            s.add(id).unwrap();
        }
        // One more who hears, by an outside of his own, makes no way of the others another one.
        let change = s.add("far").unwrap();
        assert_eq!((change.old, change.new), (set(&[]), set(&["far.n"])));

        // No law acts on the link, and yet something can come through to the one who is linked now.
        let both = set(&["near.n", "sends.n"]);
        let change = s.add("open").unwrap();
        assert!(change.laws.is_empty());
        assert_eq!((&change.old, &change.new), (&both, &both));
        assert_eq!(change.same_nodes, both);
        // A link that comes before the other one leads to another node. It counts also with the same wind, whatever was linked in between.
        let change = s.add("more").unwrap();
        assert_eq!((change.old, change.new), (both.clone(), both));
        // One that comes after it changes nothing.
        let change = s.add("next").unwrap();
        assert_eq!((change.old, change.new), (set(&[]), set(&[])));
    }
}
