//! The front door of a running world (`add`, `run`, `take`, `sync`, `look` of kernel.py). What a hand does is in `hand`, questions that
//! change nothing are in [`super::ask`].
//!
//! **Nothing is done on a copy.** Whatever comes from outside (a thing, an amount, a hand on a state), and every step and arrival, is done in the
//! world itself, which notes what it replaces ([`super::kept`]). On an error the notes bring it back to the bit (`World::deed`). So an error
//! leaves nothing half done. Only [`World::look`] works on a copy.
//!
//! **Only what is touched.** An input, an arrival or a step costs what it touches, however much else there is. A new thing, or a new sort of store,
//! brings to now the islands that are bound in another way afterwards, and no other (`World::bring_touched`). Whose step was dropped is noted
//! (`super::waiting`).
use super::bind::{Binding, Change, Island, Pulse};
use super::books::{AccountRow, Totals};
use super::grains::Grains;
use super::kept::{Kept, List, Undo};
use super::place::{Pace, Places, FIRST_STEP_MS};
use super::signal::Signals;
use super::step::{advance, Ahead, Ctx, Memory, DAY_MS};
use super::store::{SlotId, Sort, Stores};
use super::waiting::Waiting;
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
    /// By number in [`Binding::laws`]; there is a place for every number below its end.
    pub(super) memory: List<Memory>,
    /// The sum of all that was placed; [`World::books`] compares with it.
    pub(super) placed: Totals,
    /// By `at` and `sort`.
    pub(super) gaps: Kept<(String, String), GapRow>,
    /// In the order of time; among equal instants in the order in which they were told.
    pub(super) events: List<Event>,
    pub(super) book_changed: bool,
    waiting: Waiting,
    pub(super) steps: u64,
    pub(super) calls: u64,
    /// How many deeds are being done, one inside the other ([`World::deed`]).
    deeds: usize,
}

/// A moment to which the world can go back.
struct Mark {
    places: <Places as Undo>::Mark,
    stores: <Stores as Undo>::Mark,
    signals: <Signals as Undo>::Mark,
    memory: usize,
    gaps: usize,
    events: usize,
    binding: <Binding as Undo>::Mark,
    now_ms: Ms,
    placed: Totals,
    steps: u64,
    calls: u64,
    book_changed: bool,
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
            memory: List::default(),
            placed: Totals::default(),
            gaps: Kept::default(),
            events: List::default(),
            book_changed: false,
            waiting: Waiting::default(),
            steps: 0,
            calls: 0,
            deeds: 0,
        })
    }

    /// Puts a thing into the world now, under the name `id`. Everything in it is booked as placed. What it sends starts now, and it is told what it hears.
    /// On an error the world is as it was before.
    ///
    /// **Who is brought to this instant:** the islands that are bound in another way when the thing is there, and no other. These are the islands that the
    /// thing joins by a law, and every other one of which something changes that its step reads: its nodes, its laws and what these read and do, its
    /// stores, the routes of what it sends or hears. They come to now by the laws of before; what they do on the way may bring others too, as in any
    /// step. Only then are the laws bound anew that the thing touches. An island with other nodes than before starts with a short step.
    /// Every other island keeps the step in which it is, to the bit.
    ///
    /// Events that wait keep what they remember, as long as their law acts at the same place.
    pub fn place(&mut self, id: &str, thing: &Thing) -> Result<()> {
        let nodes = thing.nodes.keys().map(|n| format!("{id}.{n}"));
        let nodes: BTreeSet<String> = nodes.collect();
        let put = |w: &mut World| w.places.add(&w.book, &mut w.stores, id, thing, w.now_ms);
        self.deed(|w| {
            w.bring_touched(&nodes, put)?;
            put(w)?;
            let new = nodes.iter().filter_map(|n| w.places.nodes.get(n));
            let added = Totals::of_nodes(&w.book, &w.stores, new)?;
            w.placed = w.placed.plus(&added)?;
            w.bind_touched(&nodes)
        })
    }

    /// Runs to the instant `until` (never backwards; at most [`super::MAX_MS`]). Steps are taken in the order of their ends, at equal ends in the order of
    /// the first nodes of the islands. A signal arrives at its ms, `until` included, after all steps that end there. A step that would pass `until` waits, so slicing changes no bit (`run`). On an error the world stands where the last good step left it.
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
            let end = self.waiting.first_end();
            let comes = self.signals.way.first_key_value().map(|(due, _)| due.at_ms);
            let next = end.into_iter().chain(comes).min();
            if next.is_none_or(|ms| ms > until) {
                break;
            }
            if next == end {
                let Some(step) = self.waiting.take_first() else {
                    break;
                };
                let (end, island) = (step.pace.at_ms, step.island);
                // Who must be roused belongs to the step: if that fails, the next call must come to it again.
                self.deed(|w| {
                    let jumped = w.do_step(step)?;
                    w.go_to(end);
                    match jumped {
                        true => w.rouse(island),
                        false => Ok(()),
                    }
                })?;
                self.look_ahead(island)?;
            } else if let Some(island) = self.arrive()? {
                self.look_ahead(island)?;
            }
            self.look_ahead_everywhere()?;
        }
        self.deed(|w| {
            w.go_to(until);
            Ok(())
        })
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
    /// Is what is kept the same as if it were worked out from nothing now? An error says what is not. Asked are the laws, the islands and all that belongs
    /// to them, and every step that waits; and whether an island was forgotten, for which no step waits and none will be worked out. It costs as
    /// much as binding everything, so it is for tests alone. Numbers of laws, islands and gauges may differ: they hang on what came and went before
    /// ([`super::table`]).
    pub fn check_kept(&self) -> Result<()> {
        let (mut places, mut stores) = (self.places.clone(), self.stores.clone());
        let made = Binding::make(&self.book, &mut places, &mut stores)?;
        let other = match self.binding.differs(&made) {
            None if stores != self.stores || places != self.places => {
                Some("the stores that laws need".to_string())
            }
            other => other,
        };
        if let Some(what) = other {
            return Err(LawsError::why(format!("{what}: not as if bound anew")));
        }
        for (first, step) in self.waiting.iter() {
            let island = self.binding.islands.number(first);
            let now = island.map(|i| self.next_step(i, None)).transpose()?;
            if now.as_ref() != Some(step) {
                let why = "the step that waits is not the one that would be worked out now";
                return Err(LawsError::why(why).at(first));
            }
        }
        let mut names = self.binding.islands.numbered().map(|(first, ..)| first);
        match names.find(|first| !self.waiting.knows(first)) {
            None => Ok(()),
            Some(first) => Err(LawsError::why("nobody works out its next step").at(first)),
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

/// Taking back.
impl World {
    /// Does something wholly or not at all: on an error the world is as it was before, to the bit. Deeds may stand inside each other; one that failed
    /// inside another is taken back alone. At the end of the outermost one the notes are forgotten. So its cost hangs on what it touches.
    pub(super) fn deed<T>(&mut self, how: impl FnOnce(&mut World) -> Result<T>) -> Result<T> {
        let mark = self.mark();
        self.deeds += 1;
        let done = how(self);
        self.deeds -= 1;
        if done.is_err() {
            self.back(mark);
        }
        if self.deeds == 0 {
            self.settle();
        }
        done
    }

    /// Does something only to see what comes of it, and takes it back, also if it went well. Only inside a deed, for else a deed inside `how` would
    /// be the outermost one and forget the notes.
    fn trial<T>(&mut self, how: impl FnOnce(&mut World) -> Result<T>) -> Result<T> {
        let mark = self.mark();
        let seen = how(self);
        self.back(mark);
        seen
    }

    fn mark(&self) -> Mark {
        Mark {
            places: self.places.mark(),
            stores: self.stores.mark(),
            signals: self.signals.mark(),
            memory: self.memory.mark(),
            gaps: self.gaps.mark(),
            events: self.events.mark(),
            binding: self.binding.mark(),
            now_ms: self.now_ms,
            placed: self.placed.clone(),
            steps: self.steps,
            calls: self.calls,
            book_changed: self.book_changed,
        }
    }

    fn back(&mut self, to: Mark) {
        self.places.back(to.places);
        self.stores.back(to.stores);
        self.signals.back(to.signals);
        self.memory.back(to.memory);
        self.gaps.back(to.gaps);
        self.events.back(to.events);
        // Most deeds bind nothing. The caller of such a one may hold the binding too, and then to write to it would make a copy, which has no notes. Whoever
        // binds holds it alone.
        if self.binding.mark() != to.binding {
            Arc::make_mut(&mut self.binding).back(to.binding);
        }
        self.now_ms = to.now_ms;
        self.placed = to.placed;
        self.steps = to.steps;
        self.calls = to.calls;
        self.book_changed = to.book_changed;
    }

    /// Forgets the notes. Never inside a deed.
    pub(super) fn settle(&mut self) {
        self.places.settle();
        self.stores.settle();
        self.signals.settle();
        self.memory.settle();
        self.gaps.settle();
        self.events.settle();
        if !self.binding.is_settled() {
            Arc::make_mut(&mut self.binding).settle();
        }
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
        let first = self.first_node(island)?;
        let pace = self.places.paces.get(first).copied();
        pace.ok_or_else(|| LawsError::why("stands nowhere in time").at(first))
    }

    /// The name of an island.
    pub(super) fn first_node(&self, island: usize) -> Result<&str> {
        let there = self.binding.islands.get(island);
        there
            .and_then(|i| i.nodes.first())
            .map(String::as_str)
            .ok_or_else(|| LawsError::why(format!("there is no island number {island}")))
    }

    /// Now is `at_ms`, if that is later. What was told at an earlier instant has lasted then.
    pub(super) fn go_to(&mut self, at_ms: Ms) {
        if at_ms > self.now_ms {
            self.now_ms = at_ms;
            self.signals.forget_before(at_ms);
        }
    }

    fn set_pace(&mut self, nodes: &[String], pace: Pace) -> Result<()> {
        nodes.iter().try_for_each(|n| self.places.set_pace(n, pace))
    }

    /// The number of the island of a node. None: it is outside, or there is no such node.
    pub(super) fn island_of(&self, node: &str) -> Option<usize> {
        self.binding.home(node)
    }

    /// The numbers of the islands of these nodes, each once, in the order of the first nodes.
    pub(super) fn homes<'a>(
        &self,
        nodes: impl IntoIterator<Item = &'a String>,
    ) -> Result<Vec<usize>> {
        let mut out: BTreeMap<&str, usize> = BTreeMap::new();
        for island in nodes.into_iter().filter_map(|n| self.island_of(n)) {
            out.insert(self.first_node(island)?, island);
        }
        Ok(out.into_values().collect())
    }

    /// The numbers of all islands, in the order of the first nodes.
    pub(super) fn all_islands(&self) -> Vec<usize> {
        let all = self.binding.islands.numbered();
        all.map(|(_, number, _)| number).collect()
    }

    /// Changes what a law remembers.
    pub(super) fn remember(&mut self, law: usize, how: impl FnOnce(&mut Memory)) -> Result<()> {
        let Some(mut memory) = self.memory.get(law).copied() else {
            return Err(LawsError::why(format!("there is no law number {law}")));
        };
        how(&mut memory);
        self.memory.set(law, memory);
        Ok(())
    }

    /// Puts an event behind the last one of the same or an earlier instant: other islands may stand later already.
    fn tell_event(&mut self, event: Event) {
        let at = self.events.partition_point(|e| e.at_ms <= event.at_ms);
        self.events.insert(at, event);
    }

    /// Keeps a gap, once for each `at` and `sort`.
    pub(super) fn note(&mut self, first_ms: Ms, note: GapNote) {
        let key = (note.at.clone(), note.sort.clone());
        self.gaps.insert_new(key, GapRow { first_ms, note });
    }

    pub(super) fn next_step(&self, island: usize, limit: Option<Ms>) -> Result<Ahead> {
        advance(&self.ctx(), island, self.pace(island)?, &self.memory, limit)
    }

    fn look_ahead(&mut self, island: usize) -> Result<()> {
        let step = self.next_step(island, None)?;
        let first = self.first_node(island)?.to_string();
        self.waiting.put(&first, step);
        Ok(())
    }

    /// The same for every island whose step was dropped or taken. If there is none, this costs nothing.
    fn look_ahead_everywhere(&mut self) -> Result<()> {
        while let Some(first) = self.waiting.next_without().cloned() {
            match self.binding.islands.number(&first) {
                Some(island) => self.look_ahead(island)?,
                None => self.waiting.forget(&first),
            }
        }
        Ok(())
    }

    /// Makes a finished step true, and tells who hears it what it sends. If its grains cannot be moved, or what it sends cannot be told, nothing of
    /// it is true. Gives whether an event in it changed a place at once; then the caller must [`World::rouse`] who goes by, when now is the end of the step.
    /// Asking the senders may bring other islands to the end of this step, if somebody here came near one who is in a long step; then now is already
    /// the end of the step.
    pub(super) fn take(&mut self, step: Ahead) -> Result<bool> {
        self.deed(|w| w.do_step(step))
    }

    /// [`World::take`] inside a deed: on an error a part of it may be done.
    fn do_step(&mut self, step: Ahead) -> Result<bool> {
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

        self.fill(island, &step)?;
        let owing = self.overdrawn(&step)?;
        self.set_pace(&island.nodes, step.pace)?;
        for law in step.armed {
            self.remember(law, |m| m.spent = false)?;
        }
        if let Some((place, done, law)) = fired {
            self.remember(place, |m| {
                m.fired_ms = Some(step.pace.at_ms);
                m.spent = law.pulse == Pulse::Event;
            })?;
            self.tell_event(Event {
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
        for other in self.homes(beside.into_iter().flatten())? {
            if other == island {
                continue;
            }
            self.bring(other)?;
            // It may have stood at now before the place was changed.
            self.ask_senders(other)?;
        }
        Ok(())
    }

    /// The accounts of what is under way that this step has moved and that owe something at its end. The other islands may stand earlier:
    /// a sender with long steps is booked after a taker with short ones. So what they move until that instant is counted too; only those are
    /// asked that have a law which can book there ([`Binding::bookers`]). It is worked out from where they stand and not from the steps that wait, so
    /// it is the same in a world that was just opened.
    fn overdrawn(&self, step: &Ahead) -> Result<Vec<String>> {
        let owing = self.owing(step);
        if owing.is_empty() {
            return Ok(Vec::new());
        }
        let others = owing.keys().flat_map(|slot| self.binding.bookers(*slot));
        let others: BTreeSet<String> = others.collect();
        self.still_owing(step, owing, &self.homes(&others)?)
    }

    /// Name and grains of the accounts of what is under way that this step has moved and that stand below 0 now.
    fn owing(&self, step: &Ahead) -> BTreeMap<SlotId, (String, Grains)> {
        let mut owing = BTreeMap::new();
        for (slot, _) in &step.moved {
            let row = self.stores.row(*slot);
            let row = row.filter(|r| r.name.starts_with(UNDER_WAY));
            let booked = self.stores.levels.booked.get(slot);
            if let (Some(row), Some(x)) = (row, booked.filter(|x| x.is_negative())) {
                owing.insert(*slot, (row.name.clone(), *x));
            }
        }
        owing
    }

    /// The names of those that are below 0 also with what these islands move until the end of the step.
    fn still_owing(
        &self,
        step: &Ahead,
        mut owing: BTreeMap<SlotId, (String, Grains)>,
        others: &[usize],
    ) -> Result<Vec<String>> {
        let at_ms = step.pace.at_ms;
        for other in others.iter().copied().filter(|i| *i != step.island) {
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
        Ok(below.map(|(name, _)| name).collect())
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

    /// Brings one island exactly to now and drops its look-ahead (`sync`). What it sends on the way is told. Each step stands by itself: on an error
    /// the good ones before it stay, unless all this is part of a deed.
    pub(super) fn bring(&mut self, island: usize) -> Result<()> {
        let first = self.first_node(island)?.to_string();
        self.waiting.drop_step(&first);
        let mut jumped = false;
        while self.pace(island)?.at_ms < self.now_ms {
            let step = self.next_step(island, Some(self.now_ms))?;
            jumped |= self.take(step)?;
        }
        if jumped {
            self.rouse(island)?;
        }
        Ok(())
    }

    pub(super) fn bring_all(&mut self) -> Result<()> {
        let all = self.all_islands();
        all.into_iter().try_for_each(|island| self.bring(island))
    }

    /// Brings to now whoever a change at these nodes touches: the islands that are bound in another way afterwards, and those in which the nodes are
    /// already. `how` makes the change. Whom it touches is only known when it is bound, and they must come to now by the laws of before; so it is made and
    /// bound here to learn this, and all that is taken back. Then the caller makes it for good and calls [`World::bind_touched`]. What is bound hangs on
    /// no amount, so it is the same both times. Only inside a deed.
    pub(super) fn bring_touched(
        &mut self,
        touched: &BTreeSet<String>,
        how: impl FnOnce(&mut World) -> Result<()>,
    ) -> Result<()> {
        let change = self.trial(|w| {
            how(w)?;
            w.change(touched)
        })?;
        for island in self.homes(change.old.iter().chain(touched))? {
            self.bring(island)?;
        }
        Ok(())
    }

    /// Binds the laws anew that a change at these nodes touches ([`Binding::change`]), when whoever it touches stands at now
    /// ([`World::bring_touched`]). Then who sends is asked, and who hears is told. Only inside a deed.
    pub(super) fn bind_touched(&mut self, touched: &BTreeSet<String>) -> Result<()> {
        let change = self.change(touched)?;
        while self.memory.len() < self.binding.laws.end() {
            self.memory.push(Memory::default());
        }
        for law in &change.laws {
            self.memory.set(*law, Memory::default());
        }
        self.begin(&change)
    }

    fn change(&mut self, touched: &BTreeSet<String>) -> Result<Change> {
        // The binding is copied here only if a copy of this world shares it.
        let binding = Arc::make_mut(&mut self.binding);
        binding.change(&self.book, &mut self.places, &mut self.stores, touched)
    }

    /// Binds all laws from nothing, for a world that is opened. Memory goes over by key: that of the binding before, else `remembered`. The binding before
    /// is given up and not noted, so never inside a deed. All islands of before are in [`Change::old`], and all there are now in [`Change::new`].
    pub(super) fn bind(&mut self, mut remembered: BTreeMap<String, Memory>) -> Result<Change> {
        let old = Arc::clone(&self.binding);
        for (key, number, _) in old.laws.numbered() {
            if let Some(memory) = self.memory.get(number) {
                remembered.insert(key.to_string(), *memory);
            }
        }
        let (made, mut change) = Binding::make_all(&self.book, &mut self.places, &mut self.stores)?;
        // The numbers mean other laws now, so every place is written, also those that no law has.
        for number in 0..made.laws.end().max(self.memory.len()) {
            let law = made.laws.get(number);
            let memory = law.and_then(|l| remembered.get(&l.key));
            let memory = memory.copied().unwrap_or_default();
            if !self.memory.set(number, memory) {
                self.memory.push(memory);
            }
        }
        for (first, _, before) in old.islands.numbered() {
            change.old.insert(first.to_string());
            let now = made.islands.named(first);
            if now.is_some_and(|now| now.nodes == before.nodes) {
                change.same_nodes.insert(first.to_string());
            }
        }
        self.binding = Arc::new(made);
        self.waiting = Waiting::for_all(change.new.iter().cloned());
        Ok(change)
    }

    /// Binds all laws from nothing under another book, when all islands stand at now ([`World::bind`]). Every island counts as touched.
    pub(super) fn rebind(&mut self, remembered: BTreeMap<String, Memory>) -> Result<()> {
        let change = self.bind(remembered)?;
        self.begin(&change)
    }

    /// What was bound in another way goes on from now. An island that is not the same set of nodes as before starts with a short step; the steps of
    /// this day count on. A law that sleeps although it would act here is told as a gap ([`super::bind::Asleep::gaps`]). Then who came or went is told
    /// or heard to stop (`bound_anew`).
    ///
    /// An island that does not stand at now would lose the time between. That cannot be made good any more, so it is an error.
    fn begin(&mut self, change: &Change) -> Result<()> {
        let now = self.now_ms;
        for gap in &change.gaps {
            self.note(now, gap.clone());
        }
        for first in change.old.union(&change.new) {
            self.waiting.drop_step(first);
        }
        let day = now.div_euclid(DAY_MS);
        for first in &change.new {
            let island = self.binding.islands.named(first);
            let island = island.ok_or_else(|| LawsError::why("is no island").at(first))?;
            let nodes = island.nodes.clone();
            let mut steps = 0;
            for node in &nodes {
                let pace = self.places.paces.get(node);
                let pace = pace.ok_or_else(|| LawsError::why("stands nowhere in time").at(node))?;
                if pace.at_ms != now {
                    let at = pace.at_ms;
                    let why = format!("stands at {at} ms, but is bound anew at {now} ms");
                    return Err(LawsError::why(why).at(node));
                }
                if pace.day == day {
                    steps = steps.max(pace.steps);
                }
            }
            if change.same_nodes.contains(first) {
                continue;
            }
            let pace = Pace {
                at_ms: now,
                step_ms: FIRST_STEP_MS,
                day,
                steps,
            };
            self.set_pace(&nodes, pace)?;
        }
        self.bound_anew(change)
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
    use crate::quantity::Quantity;
    use crate::{check, Checked, Sources};
    use serde_json::json;

    /// An empty world with this book, and the things.
    fn empty(book: &serde_json::Value, things: &serde_json::Value) -> (World, Checked) {
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let book = Arc::new(c.book.clone().unwrap());
        (World::new(book, World::TOLERANCE).unwrap(), c)
    }

    /// In the things p sounds, and q, which is linked to it and names it, hears that.
    fn world() -> (World, Checked) {
        let book = json!({
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "loud": ["1", "how loud it is"], "hits": ["1", "how often it was heard"]
            },
            "kinds": {"k1": {"of": {"e": 1}}, "k2": {"of": {"e": 1}}},
            "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}},
            "laws": [
                {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
                {"id": "m2", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5", "do": [{"state": "a.hits", "by": "1"}]}
            ]
        });
        let things = json!({
            "p": {"nodes": {"n": {
                "stuff": {"k1": "1 kg"}, "par": {"x": "0 m", "y": "0 m", "z": "0 m"}, "state": {"loud": "1"}
            }}},
            "q": {
                "nodes": {"n": {
                    "par": {"x": "10 m", "y": "0 m", "z": "0 m"}, "state": {"hits": "0"}, "ref": {"lord": "p.n"}
                }},
                "links": [{"a": "n", "b": "p.n"}]
            }
        });
        empty(&book, &things)
    }

    /// The same nodes and links with lists that are made from nothing.
    fn made_anew(places: &Places) -> Places {
        let mut out = Places::default();
        for (name, node) in &places.nodes {
            out.put_node(node.clone(), places.paces[name]);
        }
        for link in places.links.values() {
            out.put_link(link.clone());
        }
        out
    }

    #[test]
    fn the_lists_of_places_are_those_that_would_be_made_from_nothing() {
        let (mut w, c) = world();
        let hearers = |w: &World| -> Vec<String> {
            let all = w.places.hearers("hum");
            all.map(|n| n.name.clone()).collect()
        };
        for id in ["p", "q"] {
            w.place(id, &c.things[id]).unwrap();
            assert!(made_anew(&w.places) == w.places, "{id}");
        }
        assert_eq!(hearers(&w), ["q.n"]);
        assert_eq!(w.places.naming("p.n").count(), 1);
        assert_eq!(w.places.links_of("p.n").count(), 1);

        let some = Quantity::parse(&w.book.units, "1 kg").unwrap();
        w.give("p.n", "k2", &some).unwrap();
        assert!(made_anew(&w.places) == w.places);
        w.run_to(6_000).unwrap();
        let opened = World::load(Arc::clone(&w.book), &w.save().unwrap()).unwrap();
        assert!(made_anew(&opened.places) == opened.places);
        // Its stores have other numbers, for a save names stores.
        assert_eq!(opened.save().unwrap(), w.save().unwrap());
        assert_eq!(opened.places.paces, w.places.paces);
        assert_eq!(hearers(&opened), ["q.n"]);

        w.places.deafen("q.n", "hum").unwrap();
        assert!(made_anew(&w.places) == w.places && hearers(&w).is_empty());
    }

    #[test]
    fn events_stand_as_a_stable_sort_by_time_would_put_them() {
        let (mut w, _) = world();
        let mut want: Vec<Event> = Vec::new();
        let mut x: u64 = 9;
        for i in 0..300 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let event = Event {
                at_ms: Ms::try_from(x % 20).unwrap(),
                key: format!("{i}"),
                law: String::new(),
                node: String::new(),
                done: true,
            };
            w.tell_event(event.clone());
            want.push(event);
            want.sort_by_key(|e| e.at_ms);
            assert_eq!(w.events(), want);
        }
    }

    #[test]
    fn a_deed_that_fails_inside_another_is_taken_back_alone() {
        let (mut w, c) = world();
        w.place("p", &c.things["p"]).unwrap();
        let before = w.clone();
        let tells = |w: &mut World, sort: &str| {
            let note = GapNote {
                at: "here".to_string(),
                sort: sort.to_string(),
                text: String::new(),
            };
            w.steps += 1;
            w.note(0, note);
        };
        let mut twice = |ends: Result<()>| {
            let done = w.deed(|w| {
                tells(w, "one");
                let inner = w.deed(|w| {
                    tells(w, "two");
                    w.place("q", &c.things["q"])?;
                    Err::<(), _>(LawsError::why("inside"))
                });
                assert!(inner.is_err());
                assert!(w.places == before.places && w.stores == before.stores);
                ends.clone()
            });
            assert_eq!(done, ends);
            let sorts: Vec<String> = w.gaps().map(|g| g.note.sort.clone()).collect();
            assert!(w.places == before.places && w.signals == before.signals);
            assert!(w.gaps.is_settled() && w.places.is_settled());
            // Numbers and all.
            assert!(w.binding == before.binding && w.binding.is_settled());
            (sorts, w.steps - before.steps)
        };
        assert_eq!(twice(Err(LawsError::why("outside"))), (Vec::new(), 0));
        assert_eq!(twice(Ok(())), (vec!["one".to_string()], 1));
        // Nobody else is there, so q can come now, and p has kept its place.
        w.place("q", &c.things["q"]).unwrap();
        w.check_kept().unwrap();
    }

    #[test]
    fn who_stands_before_now_is_not_bound_anew() {
        let (mut w, c) = world();
        w.place("p", &c.things["p"]).unwrap();
        // Its first step ends at 1024 ms.
        w.run_to(500).unwrap();
        let before = w.clone();
        let p = BTreeSet::from(["p.n".to_string()]);
        let more = |w: &mut World| {
            let made = w.places.stuff(&w.book, &mut w.stores, "p.n", "k2");
            made.map(|_| ())
        };
        let e = w.deed(|w| {
            more(w)?;
            w.bind_touched(&p)
        });
        let e = e.unwrap_err().to_string();
        assert_eq!(e, "p.n: stands at 0 ms, but is bound anew at 500 ms");
        assert!(w.places == before.places && w.stores == before.stores);
        assert!(w.binding == before.binding);

        // Brought to now first it goes on from there.
        w.deed(|w| {
            w.bring_touched(&p, more)?;
            more(w)?;
            w.bind_touched(&p)
        })
        .unwrap();
        assert_eq!(w.places.paces["p.n"].at_ms, 500);
        w.check_kept().unwrap();
    }

    #[test]
    fn a_step_that_waits_too_long_or_not_at_all_is_found() {
        let (mut w, c) = world();
        w.place("p", &c.things["p"]).unwrap();
        w.run_to(500).unwrap();
        w.check_kept().unwrap();
        // The state changes, and the step from before still waits.
        let mut stale = w.clone();
        let loud = stale.stores.find("p.n.loud").unwrap();
        stale.stores.set_state(loud, 5.0).unwrap();
        let e = stale.check_kept().unwrap_err().to_string();
        assert!(e.starts_with("p.n: the step that waits"), "{e}");
        w.waiting = Waiting::default();
        let e = w.check_kept().unwrap_err().to_string();
        assert_eq!(e, "p.n: nobody works out its next step");
    }

    #[test]
    fn who_owes_is_judged_with_those_who_can_book_as_with_all() {
        let at = |x: &str, mut node: serde_json::Value| {
            let par = node["par"].as_object_mut().unwrap();
            for (axis, far) in [("x", x), ("y", "0 m"), ("z", "0 m")] {
                par.insert(axis.to_string(), json!(far));
            }
            node
        };
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "loud": ["1", "how loud it is"], "gain": ["1", "share that is taken"],
                "held": ["J", "what is stored"], "hits": ["1", "a number that is counted"]
            },
            "carriers": {"rays": {"sends": {"P": "W"}, "speed": "10 m s^-1", "carries": "energy"}},
            "laws": [
                {"id": "m1", "on": ["a"], "do": [
                    {"send": "rays", "with": {"P": "a.loud*1 W"}, "energy": "a.loud*1 W", "from": "a.held"}
                ]},
                {"id": "m2", "on": ["a"], "do": [
                    {"energy": "a.gain*a.gets.rays.P", "from": "rays", "to": "a.held"}
                ]},
                {"id": "m3", "on": ["a"], "every": "5 s", "do": [{"state": "a.hits", "by": "1"}]}
            ]
        });
        // The two who take want 1.1 W of 1 W. The first of them counts too, so his steps are short, while the sender takes long ones. The last one
        // books nothing.
        let things = json!({"t": {"nodes": {
            "p": at("0 m", json!({"par": {"loud": "1"}, "energy": {"held": "1e6 J"}})),
            "q": at("10 m", json!({"par": {"gain": "0.6"}, "energy": {"held": "0 J"}, "state": {"hits": "0"}})),
            "r": at("20 m", json!({"par": {"gain": "0.5"}, "energy": {"held": "0 J"}})),
            "s": at("30 m", json!({"par": {}, "state": {"hits": "0"}}))
        }}});
        let (mut w, c) = empty(&book, &things);
        w.place("t", &c.things["t"]).unwrap();

        let (mut asked, mut told) = (0, 0);
        while w.now_ms < 200_000 {
            w.look_ahead_everywhere().unwrap();
            let mut then = w.clone();
            let step = then.waiting.take_first().unwrap();
            let comes = w.signals.way.first_key_value().map(|(due, _)| due.at_ms);
            let next = comes.into_iter().chain([step.pace.at_ms]).min().unwrap();
            if next == step.pace.at_ms {
                let binding = Arc::clone(&then.binding);
                let island = binding.islands.get(step.island).unwrap();
                then.fill(island, &step).unwrap();
                let owing = then.owing(&step);
                asked += owing.len();
                let all = then.all_islands();
                let all = then.still_owing(&step, owing, &all).unwrap();
                assert_eq!(then.overdrawn(&step).unwrap(), all, "{next} ms");
                told += all.len();
            }
            w.run_to(next).unwrap();
        }
        // Often only the sender stood earlier.
        assert!(told > 0 && asked > told, "{asked} {told}");
    }
}
