//! The front door of a running world (`add`, `run`, `take`, `sync`, `look`, `give` of kernel.py). Questions that change
//! nothing are in [`super::ask`].
//!
//! Whatever comes from outside (a thing, an amount, a hand on a state) is done on a copy, which then takes the place of
//! the world. So an error leaves nothing half done.
use super::bind::{Binding, Island, Pulse};
use super::books::{AccountRow, Totals};
use super::grains::Grains;
use super::motion;
use super::place::{Node, Pace, Places, FIRST_STEP_MS, HEAT};
use super::signal::Signals;
use super::step::{advance, Ahead, Ctx, Memory, DAY_MS};
use super::store::{Owner, SlotId, Sort, Stores};
use super::{Ms, MAX_MS, T0};
use crate::book::settings::PACE;
use crate::book::{Book, Grain, Kind};
use crate::error::{LawsError, Result};
use crate::quantity::Quantity;
use crate::text::g;
use crate::thing::Thing;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The account of the energy that a hand gives or takes.
const HAND: &str = "~out.E.given/hand";

/// Something the kernel cannot do right, told by a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GapNote {
    /// The key of the law at its place, the name of an island (its first node), or `carrier <id>`.
    pub at: String,
    /// What sort of gap: `range <formula>.<input>`, `math`, `backwards`, `uphill`, `motion`, `lift`, `inertia` (`an inertia must stay above zero`), `not done`, `stuck`, `budget`, `unbounded`. Of a
    /// carrier also `range <what is sent>`, `math speed`, `math <what is felt>`, `no place`, `no word`, `distance`, `inputs`. Without
    /// numbers, so that a gap that comes again with another value is the same one.
    pub sort: String,
    pub text: String,
}

/// A gap as the world keeps it: told once for each `at` and `sort`, with its first text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GapRow {
    pub first_ms: Ms,
    pub note: GapNote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub at_ms: Ms,
    pub key: String,
    pub law: String,
    /// The node of the letter `a`.
    pub node: String,
    /// False: due, but not done; a gap says why.
    pub done: bool,
}

/// What a thing sets going (`wakes`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wakes {
    /// Laws that have every word they need at one of its nodes.
    pub laws: BTreeSet<String>,
    /// Events among them that would happen at once. Dated rows are not in it.
    pub at_once: BTreeSet<String>,
}

/// The answer to: why does this law do nothing here?
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// It has every word. `now`: its condition holds at this instant. `text` is the condition as it is written, empty without one.
    Acts {
        key: String,
        now: bool,
        text: String,
    },
    Sleeps {
        key: String,
        lacks: Vec<String>,
        because: Option<String>,
    },
}

/// A world of placed things under one book. To clone it is cheap enough for a look.
#[derive(Clone, Debug)]
pub struct World {
    pub(super) book: Arc<Book>,
    pub(super) tol: f64,
    pub(super) now_ms: Ms,
    pub(super) places: Places,
    pub(super) stores: Stores,
    pub(super) signals: Signals,
    pub(super) binding: Arc<Binding>,
    /// By place in [`Binding::laws`].
    pub(super) memory: Vec<Memory>,
    /// The sum of all that was placed; [`World::books`] compares with it.
    pub(super) placed: Totals,
    /// By `at` and `sort`.
    pub(super) gaps: BTreeMap<(String, String), GapRow>,
    pub(super) events: Vec<Event>,
    pub(super) book_changed: bool,
    /// Finished steps that wait, by end and then by number of the island. Never saved, never compared.
    pub(super) ahead: BTreeMap<(Ms, usize), Ahead>,
    pub(super) steps: u64,
    pub(super) calls: u64,
}

impl World {
    /// The tolerance of an ordinary run.
    pub const TOLERANCE: f64 = 0.1;

    /// An empty world. `tol` must be above 0 and at most 1.
    pub fn new(book: Arc<Book>, tol: f64) -> Result<World> {
        if !(tol > 0.0 && tol <= 1.0) {
            return Err(LawsError::why(format!(
                "the tolerance {} must be above 0 and at most 1",
                g(tol, 6)
            )));
        }
        Ok(World {
            book,
            tol,
            now_ms: 0,
            places: Places::default(),
            stores: Stores::default(),
            signals: Signals::default(),
            binding: Arc::new(Binding::default()),
            memory: Vec::new(),
            placed: Totals::default(),
            gaps: BTreeMap::new(),
            events: Vec::new(),
            book_changed: false,
            ahead: BTreeMap::new(),
            steps: 0,
            calls: 0,
        })
    }

    /// Puts a thing into the world now, under the name `id`. Everything in it is booked as placed. All islands are first brought to this
    /// instant; then all laws are bound anew. Events that wait keep what they remember, by key. On an error the world is as it was before.
    pub fn place(&mut self, id: &str, thing: &Thing) -> Result<()> {
        let mut next = self.clone();
        next.bring_all()?;
        let before = next.totals()?;
        let now = next.now_ms;
        next.places
            .add(&next.book, &mut next.stores, id, thing, now)?;
        next.rebind(BTreeMap::new())?;
        let added = next.totals()?.minus(&before)?;
        next.placed = next.placed.plus(&added)?;
        *self = next;
        Ok(())
    }

    /// Runs to the instant `until` (never backwards; at most [`super::MAX_MS`]). Steps are taken in the order of their ends, at equal ends in the order of
    /// islands. A step that would pass `until` waits, so slicing changes no bit (`run`). On an error the world stands where the last good step left it.
    /// The next step is always worked out ahead, so an error may be that of the step after `until`; then nothing at all can follow.
    pub fn run_to(&mut self, until: Ms) -> Result<()> {
        if until < self.now_ms {
            return Err(LawsError::why(format!(
                "the world stands at {} ms; it cannot run back to {until} ms",
                self.now_ms
            )));
        }
        if until > MAX_MS {
            return Err(LawsError::why(format!(
                "{until} ms cannot be reached; the last instant is {MAX_MS} ms"
            )));
        }
        let waiting: BTreeSet<usize> = self.ahead.keys().map(|(_, island)| *island).collect();
        for island in 0..self.binding.islands.len() {
            if !waiting.contains(&island) {
                self.look_ahead(island)?;
            }
        }
        while let Some(((end, island), step)) = self.ahead.pop_first() {
            if end > until {
                self.ahead.insert((end, island), step);
                break;
            }
            self.take(step)?;
            self.now_ms = self.now_ms.max(end);
            self.look_ahead(island)?;
        }
        self.now_ms = until;
        Ok(())
    }

    /// A copy brought exactly to `at` (now or later). This world does not change, not even its look-ahead or its count of steps (`look`).
    pub fn look(&self, at: Ms) -> Result<World> {
        let mut seen = self.clone();
        seen.run_to(at)?;
        seen.bring_all()?;
        Ok(seen)
    }

    /// Gives something from outside, or takes it (negative): joules to `H` (the heat) or a store, or an amount of a kind, which brings
    /// its heat at the temperature of the node, else of `T_air`. Booked on `~out.E.given/hand` and `~out.M.given/hand/<kind>` (`give`). The island is
    /// first brought exactly to now and its look-ahead dropped. More than is there is refused.
    ///
    /// A kind or a field that the node did not have gets a store. Then all islands are brought to now and all laws are bound anew,
    /// because some may wake. Heat may be taken down to 0 K, that not included.
    ///
    /// Mass comes with the speed of the node and is taken with it, so no speed changes; the energy of that motion is booked on `~out.E.given/hand`
    /// too. Taking the last mass of a node that moves is refused, because there would be a speed of nothing: set the speed to 0 before. A field
    /// such as height does not change with it; it can be given for itself.
    pub fn give(&mut self, node: &str, store: &str, amount: &Quantity) -> Result<()> {
        if !self.places.nodes.contains_key(node) {
            return Err(self.no_place(node, false));
        }
        let mut next = self.clone();
        let done = match self.book.kinds.get(store) {
            Some(kind) => next.give_kind(node, kind, amount),
            None => next.give_joules(node, store, amount),
        };
        done.map_err(|e| e.at(node))?;
        *self = next;
        Ok(())
    }

    /// Sets a state from outside, such as a hand on a switch; within its limits. `node` may also name a link (`thing#0`).
    /// Another pace of time than 1 is `not_yet("time_rate other than 1")`.
    ///
    /// Setting a speed, or the inertia of a node that moves, changes its energy of motion; the difference is booked on `~out.E.given/hand`. Setting a
    /// place books nothing. Refused: an inertia that is not above 0; a speed other than 0 for a node without mass.
    pub fn set(&mut self, node: &str, state: &str, value: &Quantity) -> Result<()> {
        let states = match (self.places.nodes.get(node), self.places.links.get(node)) {
            (Some(n), _) if n.outside => {
                return Err(LawsError::why("is outside; nothing changes it").at(node));
            }
            (Some(n), _) => &n.state,
            (None, Some(l)) => &l.state,
            (None, None) => return Err(self.no_place(node, true)),
        };
        let Some(&slot) = states.get(state) else {
            let there: Vec<&str> = states.keys().map(String::as_str).collect();
            let why = format!("has no state \"{state}\"; {}", listed(&there));
            return Err(LawsError::why(why).at(node));
        };
        let mut next = self.clone();
        next.set_slot(slot, state, value).map_err(|e| e.at(node))?;
        *self = next;
        Ok(())
    }

    /// The world as text ([`super::save`]).
    pub fn save(&self) -> Result<String> {
        super::save::save(self)
    }
    /// Opens what [`World::save`] wrote. Another pace of time than 1 in it is refused as in [`World::set`].
    pub fn load(book: Arc<Book>, text: &str) -> Result<World> {
        let world = super::save::load(book, text)?;
        world.all_even()?;
        Ok(world)
    }

    /// What there is now minus what was placed: zero in every number, always.
    pub fn books(&self) -> Result<Totals> {
        self.totals()?.minus(&self.placed)
    }
    /// What the outside gave and took.
    pub fn account(&self) -> Vec<AccountRow> {
        super::books::account(&self.book, &self.stores)
    }
    pub fn now_ms(&self) -> Ms {
        self.now_ms
    }
    pub fn book(&self) -> &Book {
        &self.book
    }
    pub fn places(&self) -> &Places {
        &self.places
    }
    /// The events since the world was made or opened, in the order in which they happened.
    pub fn events(&self) -> &[Event] {
        &self.events
    }
    /// All gaps so far, by key and sort.
    pub fn gaps(&self) -> impl Iterator<Item = &GapRow> + '_ {
        self.gaps.values()
    }
    /// It was opened with another book than it was saved with.
    pub fn book_changed(&self) -> bool {
        self.book_changed
    }
    /// Steps taken and laws worked out since it was made or opened, for measuring only.
    pub fn work(&self) -> (u64, u64) {
        (self.steps, self.calls)
    }
}

/// Steps.
impl World {
    pub(super) fn ctx(&self) -> Ctx<'_> {
        Ctx {
            book: &self.book,
            binding: &self.binding,
            stores: &self.stores,
            signals: &self.signals,
            tol: self.tol,
        }
    }

    pub(super) fn totals(&self) -> Result<Totals> {
        Totals::of(&self.book, &self.places, &self.stores)
    }

    /// Where an island stands: all its nodes have the same pace.
    pub(super) fn pace(&self, island: usize) -> Result<Pace> {
        self.binding
            .islands
            .get(island)
            .and_then(|i| i.nodes.first())
            .and_then(|n| self.places.nodes.get(n))
            .map(|n| n.pace)
            .ok_or_else(|| LawsError::why(format!("there is no island number {island}")))
    }

    fn set_pace(&mut self, nodes: &[String], pace: Pace) {
        for name in nodes {
            if let Some(n) = self.places.nodes.get_mut(name) {
                n.pace = pace;
            }
        }
    }

    fn next_step(&self, island: usize, limit: Option<Ms>) -> Result<Ahead> {
        advance(&self.ctx(), island, self.pace(island)?, &self.memory, limit)
    }

    fn look_ahead(&mut self, island: usize) -> Result<()> {
        let step = self.next_step(island, None)?;
        self.ahead.insert((step.pace.at_ms, island), step);
        Ok(())
    }

    /// Makes a finished step true. On an error nothing of it is.
    fn take(&mut self, step: Ahead) -> Result<()> {
        let binding = Arc::clone(&self.binding);
        let from = self.pace(step.island)?;
        let no_law = |law: usize| LawsError::why(format!("there is no law number {law}"));
        let island = binding
            .islands
            .get(step.island)
            .ok_or_else(|| LawsError::why(format!("there is no island number {}", step.island)))?;
        let fired = match &step.fired {
            Some(f) => {
                let law = binding.laws.get(f.law).ok_or_else(|| no_law(f.law))?;
                Some((f.law, f.done, law))
            }
            None => None,
        };

        let before = self.stores.levels.clone();
        if let Err(e) = self.fill(island, &step) {
            self.stores.levels = before;
            return Err(e);
        }
        self.set_pace(&island.nodes, step.pace);
        for law in step.armed {
            if let Some(m) = self.memory.get_mut(law) {
                m.spent = false;
            }
        }
        if let Some((place, done, law)) = fired {
            if let Some(m) = self.memory.get_mut(place) {
                m.fired_ms = Some(step.pace.at_ms);
                m.spent = law.pulse == Pulse::Event;
            }
            self.events.push(Event {
                at_ms: step.pace.at_ms,
                key: law.key.clone(),
                law: law.law.clone(),
                node: law.site.a.clone(),
                done,
            });
        }
        for note in step.gaps {
            let key = (note.at.clone(), note.sort.clone());
            self.gaps.entry(key).or_insert(GapRow {
                first_ms: from.at_ms,
                note,
            });
        }
        self.steps += step.steps;
        self.calls += step.calls;
        Ok(())
    }

    /// Moves the grains of a step and sets its states. The values that the step told must be those of the grains.
    fn fill(&mut self, island: &Island, step: &Ahead) -> Result<()> {
        for (slot, x) in &step.moved {
            self.stores.shift(*slot, *x)?;
        }
        if island.slots.len() != step.values.len() {
            return Err(LawsError::why(
                "a step has another number of stores than its island",
            ));
        }
        for (slot, value) in island.slots.iter().zip(&step.values) {
            let Some(row) = self.stores.row(*slot) else {
                return Err(LawsError::why(format!(
                    "there is no store number {}",
                    slot.0
                )));
            };
            if row.sort == Sort::State {
                if !value.is_finite() {
                    return Err(LawsError::why("a step gives it no finite value").at(&row.name));
                }
                self.stores.set_state(*slot, *value)?;
            } else if self.stores.value(*slot).to_bits() != value.to_bits() {
                return Err(LawsError::why(format!(
                    "a step says {value:e}, its grains say {:e}",
                    self.stores.value(*slot)
                ))
                .at(&row.name));
            }
        }
        Ok(())
    }

    /// Brings one island exactly to now and drops its look-ahead (`sync`).
    fn bring(&mut self, island: usize) -> Result<()> {
        self.ahead.retain(|(_, i), _| *i != island);
        let events = self.events.len();
        while self.pace(island)?.at_ms < self.now_ms {
            let step = self.next_step(island, Some(self.now_ms))?;
            self.take(step)?;
        }
        if self.events.len() > events {
            // Other islands may stand later already; the list stays in the order of time.
            self.events.sort_by_key(|e| e.at_ms);
        }
        Ok(())
    }

    pub(super) fn bring_all(&mut self) -> Result<()> {
        (0..self.binding.islands.len()).try_for_each(|island| self.bring(island))
    }

    /// Binds all laws. Memory goes over by key: that of the binding before, else `remembered`. Gives the binding before.
    pub(super) fn bind(
        &mut self,
        mut remembered: BTreeMap<String, Memory>,
    ) -> Result<Arc<Binding>> {
        let old = Arc::clone(&self.binding);
        let keys = old.laws.iter().map(|l| l.key.clone());
        remembered.extend(keys.zip(self.memory.iter().copied()));
        let made = Binding::make(&self.book, &mut self.places, &mut self.stores)?;
        self.memory = made
            .laws
            .iter()
            .map(|l| remembered.get(&l.key).copied().unwrap_or_default())
            .collect();
        self.binding = Arc::new(made);
        self.ahead.clear();
        Ok(old)
    }

    /// Binds all laws, when all islands stand at now. An island that is not the same set of nodes as before starts with a
    /// short step; the steps of this day count on.
    pub(super) fn rebind(&mut self, remembered: BTreeMap<String, Memory>) -> Result<()> {
        let old = self.bind(remembered)?;
        let before: BTreeSet<&[String]> = old.islands.iter().map(|i| i.nodes.as_slice()).collect();
        let new = Arc::clone(&self.binding);
        for island in &new.islands {
            if before.contains(island.nodes.as_slice()) {
                continue;
            }
            let day = self.now_ms.div_euclid(DAY_MS);
            let paces = island.nodes.iter().filter_map(|n| self.places.nodes.get(n));
            let steps = paces
                .filter(|n| n.pace.day == day)
                .map(|n| n.pace.steps)
                .max();
            let pace = Pace {
                at_ms: self.now_ms,
                step_ms: FIRST_STEP_MS,
                day,
                steps: steps.unwrap_or(0),
            };
            self.set_pace(&island.nodes, pace);
        }
        Ok(())
    }
}

/// Inputs. All of these work on a copy that is thrown away on an error.
impl World {
    /// Ready for an input at a node: its island stands at now, or all do if a store is to be made.
    fn ready(&mut self, node: &str, new_store: bool) -> Result<()> {
        if new_store {
            return self.bring_all();
        }
        let has = |i: &Island| i.nodes.iter().any(|n| n == node);
        match self.binding.islands.iter().position(has) {
            Some(island) => self.bring(island),
            // An outside node is in no island; it never changes.
            None => Ok(()),
        }
    }

    fn give_kind(&mut self, node: &str, kind: &Kind, amount: &Quantity) -> Result<()> {
        let x = finite(amount.in_unit(&self.book.units, &kind.dim)?)?;
        let there = self.places.nodes.get(node).map(|n| &n.stuff);
        let new = !there.is_some_and(|s| s.contains_key(&kind.id));
        if new && x < 0.0 {
            return Err(LawsError::why(format!("has no {}", kind.id)));
        }
        self.ready(node, new)?;
        let warmth = if kind.c_p == 0.0 {
            T0
        } else {
            match self.places.temperature(&self.book, &self.stores, node) {
                Some(t) => t,
                None => self.air()?,
            }
        };
        let before = self.motion_of(node)?;
        let slot = self
            .places
            .stuff(&self.book, &mut self.stores, node, &kind.id)?;
        let account = format!("~out.M.given/hand/{}", kind.id);
        let account = self.stores.kind_account(&account, kind.grain)?;
        self.pay(slot, account, x, kind.grain)?;

        let heat = finite(x * (kind.h + kind.c_p * (warmth - T0)))?;
        if heat != 0.0 {
            let slot = self.node(node)?.heat;
            let account = self.stores.energy_account(HAND)?;
            self.pay(slot, account, heat, Grain::Fine)?;
        }
        if x < 0.0 && kind.kg != 0.0 {
            motion::no_empty_flight(&self.book, &self.stores, self.node(node)?)?;
        }
        self.pay_motion(node, before)?;
        if new {
            self.rebind(BTreeMap::new())?;
        }
        Ok(())
    }

    fn give_joules(&mut self, node: &str, store: &str, amount: &Quantity) -> Result<()> {
        let n = self.node(node)?;
        let outside = n.outside;
        let mut slot = match store {
            HEAT => Some(n.heat),
            _ => n.energy.get(store).copied(),
        };
        if slot.is_none() && !self.book.settings.fields.contains(store) {
            if n.state.contains_key(store) {
                return Err(LawsError::why(format!(
                    "{store} is a state; it is set, not given"
                )));
            }
            let there: Vec<&str> = std::iter::once(HEAT)
                .chain(n.energy.keys().map(String::as_str))
                .collect();
            return Err(LawsError::why(format!(
                "has no store \"{store}\"; {}, and any kind of the book can be given",
                listed(&there)
            )));
        }
        let joule = self.book.units.parse("J")?;
        let x = finite(amount.in_unit(&self.book.units, &joule)?)?;
        let new = slot.is_none();
        self.ready(node, new)?;
        if new {
            slot = Some(
                self.places
                    .field(&self.book, &mut self.stores, node, store)?,
            );
        }
        let Some(slot) = slot else {
            return Err(LawsError::why(format!("has no store \"{store}\"")));
        };
        let account = self.stores.energy_account(HAND)?;
        self.pay(slot, account, x, Grain::Fine)?;
        if store == HEAT && x < 0.0 && !outside {
            self.still_warm(node)?;
        }
        if new {
            self.rebind(BTreeMap::new())?;
        }
        Ok(())
    }

    /// The same grains into a store and out of an account. Refused if the store then holds less than it may.
    fn pay(&mut self, slot: SlotId, account: SlotId, x: f64, grain: Grain) -> Result<()> {
        let Some(row) = self.stores.row(slot).cloned() else {
            return Err(LawsError::why(format!(
                "there is no store number {}",
                slot.0
            )));
        };
        let had = self.stores.value(slot);
        let grains = Grains::of(&row.name, x, grain)?;
        self.stores.shift(slot, grains)?;
        self.stores.shift(account, grains.negated())?;
        let least = row.lo.unwrap_or(f64::NEG_INFINITY);
        if x < 0.0 && !row.fixed && self.stores.value(slot) < least {
            return Err(LawsError::why(format!(
                "{}: {} is asked for, but only {} is there",
                row.name,
                g(-x, 6),
                g(had - least, 6)
            )));
        }
        Ok(())
    }

    /// After heat was taken: is the node still above 0 K? Without anything that holds heat it must not owe any.
    fn still_warm(&self, node: &str) -> Result<()> {
        let warm = match self.places.temperature(&self.book, &self.stores, node) {
            Some(t) => t > 0.0,
            None => {
                let left = self.read(node, "heat")?.map_or(0.0, |q| q.value);
                let all = self.stores.value(self.node(node)?.heat);
                // The difference of two large numbers: a hair below 0 is 0.
                left >= -1e-12 * all.abs().max(1.0)
            }
        };
        if warm {
            return Ok(());
        }
        Err(LawsError::why("more heat is asked for than is there"))
    }

    fn node(&self, name: &str) -> Result<&Node> {
        let n = self.places.nodes.get(name);
        n.ok_or_else(|| LawsError::why("is no node"))
    }

    fn motion_of(&self, node: &str) -> Result<Grains> {
        motion::of_node(&self.book, &self.stores, self.node(node)?)
    }

    /// The hand gives what the motion of a node has more than `before`, or gets what it has less.
    fn pay_motion(&mut self, node: &str, before: Grains) -> Result<()> {
        let after = self.motion_of(node)?;
        if after == before {
            return Ok(());
        }
        let less = before.add_to(HAND, after.negated(), Grain::Fine)?;
        let account = self.stores.energy_account(HAND)?;
        self.stores.shift(account, less)
    }

    /// The temperature of the air of the world, K.
    fn air(&self) -> Result<f64> {
        let units = &self.book.units;
        match self.book.settings.world.get("T_air") {
            Some(q) => q.in_unit(units, &units.parse("K")?),
            None => Err(LawsError::why(
                "has no temperature, and the world has no T_air",
            )),
        }
    }

    fn set_slot(&mut self, slot: SlotId, state: &str, value: &Quantity) -> Result<()> {
        let dim = self.book.settings.word(state)?.dim.clone();
        let x = finite(value.in_unit(&self.book.units, &dim)?)?;
        even_pace(state, x)?;
        let Some(row) = self.stores.row(slot).cloned() else {
            return Err(LawsError::why(format!(
                "there is no store number {}",
                slot.0
            )));
        };
        let (lo, hi) = (
            row.lo.unwrap_or(f64::NEG_INFINITY),
            row.hi.unwrap_or(f64::INFINITY),
        );
        if x < lo || x > hi {
            return Err(LawsError::why(format!(
                "{state} = {} is outside its own range {}..{}",
                g(x, 6),
                g(lo, 6),
                g(hi, 6)
            )));
        }
        let Owner::Node(node) = &row.owner else {
            return Err(LawsError::why("is an account; nobody sets it").at(&row.name));
        };
        self.ready(node, false)?;
        let before = self.motion_of(node)?;
        self.stores.set_state(slot, x)?;
        let n = self.node(node)?;
        motion::check(&self.book, &self.stores, n)?;
        let ways = motion::movers(&self.book, n)?;
        if ways.iter().any(|m| m.speed == slot) {
            motion::no_empty_flight(&self.book, &self.stores, n)?;
        }
        self.pay_motion(node, before)
    }

    /// No node and no link has another pace of time than 1, neither as a state nor as a fixed value.
    fn all_even(&self) -> Result<()> {
        let nodes = self.places.nodes.values();
        let nodes = nodes.map(|n| (&n.name, &n.par, &n.state));
        let links = self.places.links.values();
        let links = links.map(|l| (&l.name, &l.par, &l.state));
        for (name, par, state) in nodes.chain(links) {
            let fixed = par.get(PACE).copied();
            let kept = state.get(PACE).map(|slot| self.stores.value(*slot));
            for x in fixed.into_iter().chain(kept) {
                even_pace(PACE, x).map_err(|e| e.at(name))?;
            }
        }
        Ok(())
    }

    /// Nothing has this name; says what there is.
    pub(super) fn no_place(&self, name: &str, links: bool) -> LawsError {
        let nodes = self.places.nodes.keys();
        let links = self.places.links.keys().filter(|_| links);
        let there: Vec<&str> = nodes.chain(links).map(String::as_str).collect();
        LawsError::why(format!("no place \"{name}\"; {}", listed(&there)))
    }
}

/// Time runs everywhere alike in this build; no step reads its pace.
fn even_pace(word: &str, x: f64) -> Result<()> {
    if word == PACE && x != 1.0 {
        return Err(LawsError::not_yet(format!("{PACE} other than 1")));
    }
    Ok(())
}

fn finite(x: f64) -> Result<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(LawsError::why("the amount is not a finite number"))
    }
}

/// "there is x, y", or "there is nothing".
pub(super) fn listed(names: &[&str]) -> String {
    match names {
        [] => "there is nothing".to_string(),
        _ => format!("there is {}", names.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, Sources};
    use serde_json::{json, Value};

    /// Two nodes and two links that say how fast time runs, each once as a state and once as a fixed value.
    fn paced() -> World {
        let book = json!({"words": {PACE: ["1", "how fast time runs"]}});
        let things = json!({"x": {
            "nodes": {
                "n": {"state": {PACE: {"value": "1", "min": "0", "max": "2"}}},
                "o": {"par": {PACE: "1"}}
            },
            "links": [
                {"a": "n", "b": "o", "state": {PACE: "1"}},
                {"a": "n", "b": "o", "par": {PACE: "1"}}
            ]
        }});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("x", &c.things["x"]).unwrap();
        w
    }

    fn refusal(place: &str) -> String {
        format!("{place}: time_rate other than 1 is not in this build yet")
    }

    #[test]
    fn a_hand_cannot_change_the_pace_of_time() {
        let mut w = paced();
        let before = w.save().unwrap();
        for place in ["x.n", "x#0"] {
            // The last one is outside the range of the node too; the missing feature is told first.
            for x in [0.01, 0.0, 2.0, 5.0] {
                let e = w.set(place, PACE, &Quantity::plain(x)).unwrap_err();
                assert_eq!(e.to_string(), refusal(place), "{x}");
            }
            assert_eq!(w.save().unwrap(), before);
            w.set(place, PACE, &Quantity::plain(1.0)).unwrap();
        }
    }

    #[test]
    fn a_save_cannot_bring_another_pace_of_time() {
        let w = paced();
        let text = w.save().unwrap();
        assert!(World::load(Arc::clone(&w.book), &text).is_ok());
        for (place, path) in [
            ("x.n", "/stores/x.n.time_rate/value"),
            ("x.o", "/nodes/x.o/par/time_rate"),
            ("x#0", "/stores/x#0.time_rate/value"),
            ("x#1", "/links/x#1/par/time_rate"),
        ] {
            let mut saved: Value = serde_json::from_str(&text).unwrap();
            let x = saved.pointer_mut(path).unwrap();
            assert_eq!(*x, json!("3ff0000000000000"), "{path}");
            // 0.5
            *x = json!("3fe0000000000000");
            let e = World::load(Arc::clone(&w.book), &saved.to_string()).unwrap_err();
            assert_eq!(e.to_string(), refusal(place));
        }
    }
}
