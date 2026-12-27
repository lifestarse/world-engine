//! The front door of a running world (`add`, `run`, `take`, `sync`, `look` of kernel.py). What a hand does is in `hand`, questions that
//! change nothing are in [`super::ask`].
//!
//! Whatever comes from outside (a thing, an amount, a hand on a state) is done on a copy, which then takes the place of
//! the world. So an error leaves nothing half done.
use super::bind::{Binding, Island, Pulse};
use super::books::{AccountRow, Totals};
use super::grains::Grains;
use super::place::{Pace, Places, FIRST_STEP_MS};
use super::signal::Signals;
use super::step::{advance, Ahead, Ctx, Memory, DAY_MS};
use super::store::{SlotId, Sort, Stores};
use super::{Ms, MAX_MS};
use crate::book::Book;
use crate::error::{LawsError, Result};
use crate::text::g;
use crate::thing::Thing;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The account of the energy that signals of a carrier have with them: this, and the name of the carrier.
pub(super) const UNDER_WAY: &str = "~out.E.under way/";
/// With more signals than this on their way a world does not go on. Three who answer each other's pulses double them at every hop.
const MOST_ON_THE_WAY: usize = 100_000;

/// Something the kernel cannot do right, told by a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GapNote {
    /// The key of the law at its place, the name of an island (its first node), `carrier <id>`, or the name of an account.
    pub at: String,
    /// What sort of gap: `range <formula>.<input>`, `math`, `backwards`, `uphill`, `motion`, `lift`, `inertia` (`an inertia must stay above zero`), `not done`, `stuck`, `too fast`, `budget`, `unbounded`. Of a
    /// carrier also `no place <node>`, `no word <node> <word>`, `no word <from> <to> <word>`, `distance <from> <to>`, `range <what is sent> <from>`,
    /// and `math speed`, `math <what is felt>`, `range <formula>.<input>`, each with ` <from> <to>` after it. Of the account of what is under way `overdrawn`, of an island `endless` (one signal sets off too many events),
    /// of a law `unpaid` (it says more than it does, because it acts only in part), and `no word <node> <word>` (it would move mass between two nodes, and
    /// only the other one has a word that is needed to count what goes along; told when the laws are bound). Without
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

/// A law that would act if it had one word more ([`World::nearly`]).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Nearly {
    pub law: String,
    /// The law at its place.
    pub key: String,
    /// The word as it stands in the law.
    pub word: String,
}

/// The answer to: why does this law do nothing here?
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// It has every word. `now`: its condition holds at this instant. `text` is the condition as it is written, empty without one.
    /// `because`: the gap that keeps the condition from being worked out now; or why a running row does nothing, or less than 0.9 of what it says,
    /// although its condition holds (a gap, an empty store, a strict threshold, 0 K). None: it acts, or its condition is simply not true.
    Acts {
        key: String,
        now: bool,
        text: String,
        because: Option<String>,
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
    /// instant; then all laws are bound anew. What it sends starts now, and it is told what it hears. Events that wait keep what they remember, by key. On an error the world is as it was before.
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
    /// islands. A signal arrives at its ms, `until` included, after all steps that end there. A step that would pass `until` waits, so slicing changes no bit (`run`). On an error the world stands where the last good step left it.
    /// The next step is always worked out ahead, so an error may be that of the step after `until`; then nothing at all can follow.
    /// More than 100000 signals on their way are an error too, and it comes again at every further call.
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
        self.look_ahead_everywhere()?;
        loop {
            if self.signals.way.len() > MOST_ON_THE_WAY {
                return Err(LawsError::why(format!(
                    "more than {MOST_ON_THE_WAY} signals are on their way at {} ms; too many send at once, or pulses set off more and more pulses",
                    self.now_ms
                )));
            }
            let end = self.ahead.first_key_value().map(|((end, _), _)| *end);
            let comes = self.signals.way.first_key_value().map(|(due, _)| due.at_ms);
            let next = end.into_iter().chain(comes).min();
            if next.is_none_or(|ms| ms > until) {
                break;
            }
            if next == end {
                let Some(((end, island), step)) = self.ahead.pop_first() else {
                    break;
                };
                let jumped = self.take(step)?;
                self.now_ms = self.now_ms.max(end);
                if jumped {
                    self.rouse(island)?;
                }
                self.look_ahead(island)?;
            } else if let Some(island) = self.arrive()? {
                self.look_ahead(island)?;
            }
            self.look_ahead_everywhere()?;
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

    /// The world as text ([`super::save`]).
    pub fn save(&self) -> Result<String> {
        super::save::save(self)
    }
    /// Opens what [`World::save`] wrote ([`super::save::load`]). Another pace of time than 1 in it is refused as in [`World::set`].
    pub fn load(book: Arc<Book>, text: &str) -> Result<World> {
        super::save::load(book, text)
    }

    /// What there is now minus what was placed: zero in every number, always.
    pub fn books(&self) -> Result<Totals> {
        self.totals()?.minus(&self.placed)
    }
    /// Is what is bound the same as if all laws were bound from nothing now? An error says what is not. It costs as much as binding everything, so it is
    /// for tests alone. Numbers of laws, islands and gauges may differ: they hang on what came and went before ([`super::table`]).
    pub fn check_kept(&self) -> Result<()> {
        let (mut places, mut stores) = (self.places.clone(), self.stores.clone());
        let made = Binding::make(&self.book, &mut places, &mut stores)?;
        let other = match self.binding.differs(&made) {
            None if stores != self.stores || places != self.places => {
                Some("the stores that laws need".to_string())
            }
            other => other,
        };
        match other {
            None => Ok(()),
            Some(what) => Err(LawsError::why(format!("{what}: not as if bound anew"))),
        }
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

    /// The number of the island of a node. None: it is outside, or there is no such node.
    pub(super) fn island_of(&self, node: &str) -> Option<usize> {
        let has = |i: &Island| i.nodes.iter().any(|n| n == node);
        self.binding.islands.iter().position(has)
    }

    /// Keeps a gap, once for each `at` and `sort`.
    pub(super) fn note(&mut self, first_ms: Ms, note: GapNote) {
        let key = (note.at.clone(), note.sort.clone());
        self.gaps.entry(key).or_insert(GapRow { first_ms, note });
    }

    pub(super) fn next_step(&self, island: usize, limit: Option<Ms>) -> Result<Ahead> {
        advance(&self.ctx(), island, self.pace(island)?, &self.memory, limit)
    }

    fn look_ahead(&mut self, island: usize) -> Result<()> {
        let step = self.next_step(island, None)?;
        self.ahead.insert((step.pace.at_ms, island), step);
        Ok(())
    }

    /// The same for every island for which no step waits.
    fn look_ahead_everywhere(&mut self) -> Result<()> {
        let all = self.binding.islands.len();
        if self.ahead.len() == all {
            return Ok(());
        }
        let waiting: BTreeSet<usize> = self.ahead.keys().map(|(_, island)| *island).collect();
        let mut others = (0..all).filter(|island| !waiting.contains(island));
        others.try_for_each(|island| self.look_ahead(island))
    }

    /// Makes a finished step true, and tells who hears it what it sends. If its grains cannot be moved nothing of it is true.
    /// Gives whether an event in it changed a place at once; then the caller must [`World::rouse`] who goes by, when now is the end of the step.
    /// Asking the senders may bring other islands to the end of this step, if somebody here came near one who is in a long step; then now is already
    /// the end of the step.
    pub(super) fn take(&mut self, step: Ahead) -> Result<bool> {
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
        let filled = self.fill(island, &step);
        let owing = filled.and_then(|()| self.overdrawn(&step));
        let owing = match owing {
            Ok(owing) => owing,
            Err(e) => {
                self.stores.levels = before;
                return Err(e);
            }
        };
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
            self.note(from.at_ms, note);
        }
        self.steps += step.steps;
        self.calls += step.calls;
        for account in owing {
            let note = GapNote {
                at: account,
                sort: "overdrawn".to_string(),
                text: "more was taken from it than was sent".to_string(),
            };
            self.note(step.pace.at_ms, note);
        }
        if let Some((law, ..)) = fired {
            self.send_pulses(law, step.pulses, step.pace.at_ms)?;
        }
        self.ask_senders(step.island)?;
        Ok(fired.is_some_and(|(_, done, law)| {
            let mut slots = law.flows.iter().flat_map(|f| f.what.slots());
            done && slots.any(|slot| island.ways.places.contains(&slot))
        }))
    }

    /// A place in this island was changed at once, by an event or a hand and not by motion. Whoever moves elsewhere and is heard here, or hears
    /// somebody here, is in a step whose length was right for the old place. So that step ends now.
    pub(super) fn rouse(&mut self, island: usize) -> Result<()> {
        let binding = Arc::clone(&self.binding);
        let beside = binding.islands.get(island).map(|i| &i.ways.beside);
        for other in beside.into_iter().flatten().filter(|i| **i != island) {
            self.bring(*other)?;
            // It may have stood at now before the place was changed.
            self.ask_senders(*other)?;
        }
        Ok(())
    }

    /// The accounts of what is under way that this step has moved and that owe something at its end. The other islands may stand earlier:
    /// a sender with long steps is booked after a taker with short ones. So what they move until that instant is counted too. It is worked
    /// out from where they stand and not from the steps that wait, so it is the same in a world that was just opened.
    fn overdrawn(&self, step: &Ahead) -> Result<Vec<String>> {
        let mut owing: BTreeMap<SlotId, (&str, Grains)> = BTreeMap::new();
        for (slot, _) in &step.moved {
            let row = self.stores.row(*slot);
            let row = row.filter(|r| r.name.starts_with(UNDER_WAY));
            let booked = self.stores.levels.booked.get(slot);
            if let (Some(row), Some(x)) = (row, booked.filter(|x| x.is_negative())) {
                owing.insert(*slot, (row.name.as_str(), *x));
            }
        }
        if owing.is_empty() {
            return Ok(Vec::new());
        }
        let at_ms = step.pace.at_ms;
        for other in (0..self.binding.islands.len()).filter(|i| *i != step.island) {
            if self.pace(other)?.at_ms >= at_ms {
                continue;
            }
            for (slot, x) in self.next_step(other, Some(at_ms))?.moved {
                if let Some((name, sum)) = owing.get_mut(&slot) {
                    let more = sum.plus(x);
                    *sum =
                        more.ok_or_else(|| LawsError::why("is too full for the ledger").at(name))?;
                }
            }
        }
        let below = owing.into_values().filter(|(_, x)| x.is_negative());
        Ok(below.map(|(name, _)| name.to_string()).collect())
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

    /// Brings one island exactly to now and drops its look-ahead (`sync`). What it sends on the way is told.
    pub(super) fn bring(&mut self, island: usize) -> Result<()> {
        self.ahead.retain(|(_, i), _| *i != island);
        let events = self.events.len();
        let mut jumped = false;
        while self.pace(island)?.at_ms < self.now_ms {
            let step = self.next_step(island, Some(self.now_ms))?;
            jumped |= self.take(step)?;
        }
        if jumped {
            self.rouse(island)?;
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
    /// short step; the steps of this day count on. Then who came or went is told or heard to stop (`bound_anew`). A law that sleeps although it would
    /// act here is told as a gap ([`super::bind::Asleep::gaps`]).
    pub(super) fn rebind(&mut self, remembered: BTreeMap<String, Memory>) -> Result<()> {
        let heard_before = self.ears();
        let old = self.bind(remembered)?;
        let before: BTreeSet<&[String]> = old.islands.iter().map(|i| i.nodes.as_slice()).collect();
        let new = Arc::clone(&self.binding);
        for gap in new.asleep.iter().flat_map(|a| &a.gaps) {
            self.note(self.now_ms, gap.clone());
        }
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
        self.bound_anew(&heard_before)
    }
}

/// "there is x, y", or "there is nothing".
pub(super) fn listed(names: &[&str]) -> String {
    match names {
        [] => "there is nothing".to_string(),
        _ => format!("there is {}", names.join(", ")),
    }
}
