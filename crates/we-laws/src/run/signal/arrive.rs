//! What happens when a signal arrives (`arrive`, `rearm`, `sets`, `settle`, lines 1764-1816 of kernel.py, without parcels).
use super::super::bind::Pulse;
use super::super::step::eval::{flags, Point};
use super::super::step::Memory;
use super::super::world::{GapNote, World};
use super::{silent, Arrival, Due};
use crate::error::{LawsError, Result};
use std::sync::Arc;

/// Most events that one pulse sets off.
const MOST_EVENTS: usize = 1000;

impl World {
    /// Takes the first arrival off the way and gives the number of the island of its hearer, whose look-ahead is dropped. None: nothing is on the way.
    ///
    /// 1. The island of the hearer is brought exactly to the instant.
    /// 2. A lasting signal: [`super::Signals::got`] of this emitter becomes what arrived, and the words `<node>.gets.<carrier>.<felt>` are worked out from all
    ///    emitters ([`super::Signals::words`]; a save is refused if they are anything else).
    /// 3. A pulse: the words are those of the lasting signals and of this pulse together. Then all events that are due happen, one after
    ///    the other (`settle`; what is not an event stops it, and 1000 of them are a gap `endless`). Then the words are again those of the
    ///    lasting signals alone, and every event of the island that has happened and whose condition does not hold any more is armed, also for
    ///    this same ms (`rearm`). So two pulses in one ms are two events. The same is done before the pulse is felt: what a step or a lasting
    ///    signal set off in this ms does not keep the pulse from being heard. (The prototype does it only afterwards.)
    /// 4. The senders of the island are asked what they send now ([`World::ask_senders`]): with a pulse once while it is felt and once after it.
    ///
    /// On an error it is still on its way, and no word is left that is not that of the lasting signals. So the same error comes again.
    pub(in crate::run) fn arrive(&mut self) -> Result<Option<usize>> {
        let Some((due, arrival)) = self.signals.way.first_key_value() else {
            return Ok(None);
        };
        let (due, arrival) = (due.clone(), arrival.clone());
        let Some(island) = self.island_of(&due.node) else {
            let why = format!("nothing can arrive there, not even {}", due.carrier);
            return Err(LawsError::why(why).at(&due.node));
        };
        let before = self.now_ms;
        self.now_ms = before.max(due.at_ms);
        if let Err(e) = self.bring(island) {
            // It stands where its last good step left it.
            self.now_ms = before.max(self.pace(island)?.at_ms);
            return Err(e);
        }
        if arrival.pulse {
            self.rearm(island)?;
            self.set_words(&due.node, Some((&due.carrier, &arrival.felt)))?;
            let met = self.meet(island);
            self.set_words(&due.node, None)?;
            met?;
            self.rearm(island)?;
        } else {
            self.hear(&due, arrival);
            self.set_words(&due.node, None)?;
        }
        self.ask_senders(island)?;
        self.signals.way.remove(&due);
        Ok(Some(island))
    }

    /// What is felt now of a lasting signal. What is felt as nothing has no entry.
    fn hear(&mut self, due: &Due, arrival: Arrival) {
        let key = (due.node.clone(), due.carrier.clone());
        let mut from = self.signals.got.remove(&key).unwrap_or_default();
        if silent(&arrival.felt) {
            from.remove(&arrival.emitter);
        } else {
            from.insert(arrival.emitter, arrival.felt);
        }
        if !from.is_empty() {
            self.signals.got.insert(key, from);
        }
    }

    /// Sets the words that arrive at a node (`sets`), with a pulse while it is felt.
    fn set_words(&mut self, node: &str, pulse: Option<(&str, &[f64])>) -> Result<()> {
        let Some(node) = self.places.nodes.get(node) else {
            return Err(LawsError::why("is no node").at(node));
        };
        for (slot, x) in self.signals.words_with(&self.book, node, pulse)? {
            self.stores.set_state(slot, x)?;
        }
        Ok(())
    }

    /// What happens while a pulse is felt.
    fn meet(&mut self, island: usize) -> Result<()> {
        self.ask_senders(island)?;
        for _ in 0..MOST_EVENTS {
            let step = self.next_step(island, Some(self.now_ms))?;
            let fired = step.fired.is_some();
            // Also what a condition lacks now is a gap that must be told.
            if self.take(step)? {
                self.rouse(island)?;
            }
            if !fired {
                return Ok(());
            }
        }
        if self.next_step(island, Some(self.now_ms))?.fired.is_some() {
            let at = self.binding.islands.get(island);
            let at = at.and_then(|i| i.nodes.first()).cloned();
            let note = GapNote {
                at: at.unwrap_or_default(),
                sort: "endless".to_string(),
                text: format!(
                    "one signal sets off more than {MOST_EVENTS} events; the rest does not happen"
                ),
            };
            self.note(self.now_ms, note);
        }
        Ok(())
    }

    /// The signal is over: what it set off may be set off by the next one, be it in the same ms.
    fn rearm(&mut self, island: usize) -> Result<()> {
        let binding = Arc::clone(&self.binding);
        let at_ms = self.pace(island)?.at_ms;
        let Some(isl) = binding.islands.get(island) else {
            return Ok(());
        };
        let happened = |l: &usize| {
            let memory = self.memory.get(*l);
            memory.is_some_and(|m| m.spent || m.fired_ms == Some(at_ms))
        };
        let events = isl.laws.iter().copied().filter(happened);
        let events: Vec<usize> = events.collect();
        if events.is_empty() {
            return Ok(());
        }
        let values: Vec<f64> = isl.slots.iter().map(|s| self.stores.value(*s)).collect();
        let mut armed = Vec::new();
        {
            let ctx = self.ctx();
            let point = Point {
                ctx: &ctx,
                values: &values,
                at_ms,
            };
            let mut stack = Vec::new();
            for l in events {
                let law = binding.laws.get(l).filter(|l| l.pulse == Pulse::Event);
                if law.is_some_and(|law| !flags(&point, law, &mut stack).on) {
                    armed.push(l);
                }
            }
        }
        for l in armed {
            if let Some(m) = self.memory.get_mut(l) {
                *m = Memory::default();
            }
        }
        Ok(())
    }
}
