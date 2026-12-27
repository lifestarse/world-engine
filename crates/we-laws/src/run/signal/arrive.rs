//! What happens when a signal arrives (`arrive`, `rearm`, `sets`, `settle`, lines 1764-1816 of kernel.py, without parcels).
use super::super::bind::Pulse;
use super::super::place::Pace;
use super::super::step::eval::{flags, Point};
use super::super::step::Memory;
use super::super::store::Levels;
use super::super::world::{Event, GapNote, GapRow, World};
use super::super::Ms;
use super::{silent, Arrival, Due, Signals};
use crate::error::{LawsError, Result};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Most events that one pulse sets off.
const MOST_EVENTS: usize = 1000;

/// All of a world that an arrival may change, as it was before. What only grows and can be long (what is on its way, the events, the gaps) is not
/// copied but put aside whole: the arrival writes into empty lists, which are added to the old ones if it comes to its end.
struct Before {
    levels: Levels,
    memory: Vec<Memory>,
    /// In the order of the nodes.
    paces: Vec<Pace>,
    /// Without what is on its way.
    signals: Signals,
    way: BTreeMap<Due, Arrival>,
    events: Vec<Event>,
    gaps: BTreeMap<(String, String), GapRow>,
}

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
    /// An arrival happens wholly or not at all: on an error in 2 to 4 nothing of them is left, and it is still on its way. So the same error comes
    /// again at every further call and after an opening, and no event happens twice.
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
        let before = self.put_aside();
        if let Err(e) = self.happen(island, &due, arrival) {
            self.undo(before);
            return Err(e);
        }
        self.keep(before);
        self.signals.way.remove(&due);
        Ok(Some(island))
    }

    /// Steps 2 to 4 of [`World::arrive`].
    fn happen(&mut self, island: usize, due: &Due, arrival: Arrival) -> Result<()> {
        if arrival.pulse {
            self.rearm(island)?;
            self.set_words(&due.node, Some((&due.carrier, &arrival.felt)))?;
            self.meet(island)?;
            self.set_words(&due.node, None)?;
            self.rearm(island)?;
        } else {
            self.hear(due, arrival);
            self.set_words(&due.node, None)?;
        }
        self.ask_senders(island)
    }

    fn put_aside(&mut self) -> Before {
        let way = std::mem::take(&mut self.signals.way);
        Before {
            levels: self.stores.levels.clone(),
            memory: self.memory.clone(),
            paces: self.places.nodes.values().map(|n| n.pace).collect(),
            signals: self.signals.clone(),
            way,
            events: std::mem::take(&mut self.events),
            gaps: std::mem::take(&mut self.gaps),
        }
    }

    /// Nothing has happened. A look-ahead that was dropped meanwhile is worked out again from what is saved.
    fn undo(&mut self, before: Before) {
        self.stores.levels = before.levels;
        self.memory = before.memory;
        for (node, pace) in self.places.nodes.values_mut().zip(before.paces) {
            node.pace = pace;
        }
        self.signals = before.signals;
        self.signals.way = before.way;
        self.events = before.events;
        self.gaps = before.gaps;
    }

    /// It has happened: what is new is added to what was put aside.
    fn keep(&mut self, before: Before) {
        let new = std::mem::replace(&mut self.signals.way, before.way);
        // News of a lasting signal overtakes what is older (`tell`), here also what lay aside: by emitter, hearer and carrier the first ms of the news.
        let mut news: BTreeMap<(&str, &str, &str), Ms> = BTreeMap::new();
        for (due, a) in new.iter().filter(|(_, a)| !a.pulse) {
            let key = (a.emitter.as_str(), due.node.as_str(), due.carrier.as_str());
            news.entry(key).or_insert(due.at_ms);
        }
        if !news.is_empty() {
            self.signals.way.retain(|due, a| {
                let key = (a.emitter.as_str(), due.node.as_str(), due.carrier.as_str());
                a.pulse || news.get(&key).is_none_or(|first| due.at_ms < *first)
            });
        }
        self.signals.way.extend(new);

        let new = std::mem::replace(&mut self.events, before.events);
        // Another island may have been brought here from further back.
        let ends = self.events.last().zip(new.first());
        let mixed = ends.is_some_and(|(last, first)| first.at_ms < last.at_ms);
        self.events.extend(new);
        if mixed {
            self.events.sort_by_key(|e| e.at_ms);
        }

        // Of each gap the first stays.
        let new = std::mem::replace(&mut self.gaps, before.gaps);
        for (key, row) in new {
            self.gaps.entry(key).or_insert(row);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quantity::Quantity;
    use crate::{check, Sources};
    use serde_json::{json, Value};

    /// A world with the thing t of these nodes, all on the line of x. The hum goes at 10 m/s; the puff goes the faster the stronger it is.
    fn world(laws: &Value, nodes: &[(&str, f64, Value)]) -> World {
        let book = json!({
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "loud": ["1", "how loud it is"], "tone": ["1", "how loud a call is"],
                "gain": ["1", "how much louder it is sent on"], "hits": ["1", "how often it was heard"],
                "load": ["J", "what comes at once"], "held": ["J", "what is stored"]
            },
            "carriers": {
                "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
                "puff": {"sends": {"v": "1"}, "num": {"v0": "1 m s^-1"}, "speed": "v*v0"}
            },
            "laws": laws
        });
        let mut all = json!({});
        for (name, x, node) in nodes {
            let mut node = node.clone();
            for (axis, far) in [("x", *x), ("y", 0.0), ("z", 0.0)] {
                node["par"][axis] = json!(format!("{far} m"));
            }
            all[*name] = node;
        }
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &json!({"t": {"nodes": all}}).to_string())
            .unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        w
    }

    /// Runs into an error. It comes again at the next call and after an opening, and no bit of the world changes any more.
    fn stops(mut w: World, says: &str) -> World {
        let e = w.run_to(10_000).unwrap_err();
        assert!(e.to_string().contains(says), "{e}");
        let (now, text, events) = (w.now_ms(), w.save().unwrap(), w.events().to_vec());
        let mut opened = World::load(Arc::clone(&w.book), &text).unwrap();
        assert!(opened.save().unwrap() == text, "opened as another world");
        for again in [&mut w, &mut opened] {
            assert_eq!(again.run_to(10_000), Err(e.clone()));
            assert_eq!(again.now_ms(), now);
            assert!(again.save().unwrap() == text, "it has gone on");
            assert!(again.books().unwrap().is_zero());
        }
        assert_eq!(w.events(), events);
        w
    }

    /// Calls once, 5 s after the start.
    fn calls() -> Value {
        json!({"id": "m1", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [{"send": "hum", "with": {"v": "a.tone"}}]})
    }

    /// Answers each call and counts it.
    fn answers() -> Value {
        json!({"id": "m2", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5", "do": [
            {"send": "hum", "with": {"v": "a.gets.hum.v"}}, {"state": "a.hits", "by": "1"}
        ]})
    }

    #[test]
    fn a_pulse_whose_second_event_fails_has_not_set_off_the_first() {
        // More than the ledger can hold.
        let fills = json!({"id": "m3", "on": ["a"], "event": true, "outside": "for the test", "when": "a.gets.hum.v>0.5", "do": [
            {"energy": "a.load", "from": "w", "to": "a.held"}
        ]});
        let p = json!({"par": {"tone": "1"}, "state": {"hits": "0"}});
        let q =
            json!({"par": {"load": "2e38 J"}, "state": {"hits": "0"}, "energy": {"held": "0 J"}});
        let w = world(
            &json!([calls(), answers(), fills]),
            &[("p", 0.0, p), ("q", 10.0, q)],
        );
        let w = stops(w, "more than the ledger can hold");
        assert_eq!(w.now_ms(), 6_000);
        assert_eq!(w.get("t.q", "hits").unwrap().unwrap().value, 0.0);
        assert!(w.events().iter().all(|e| e.law == "m1"), "{:?}", w.events());
        // The call is still on its way, and no answer to it.
        let way: Vec<&str> = w.signals.way.keys().map(|d| d.node.as_str()).collect();
        assert_eq!(way, ["t.q"]);
    }

    #[test]
    fn what_lasts_and_cannot_be_added_up_is_not_heard_at_all() {
        let laws = json!([
            {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
            {"id": "m2", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5", "do": [{"state": "a.hits", "by": "1"}]}
        ]);
        let loud = || json!({"par": {}, "state": {"loud": "1e308"}});
        let q = json!({"par": {}, "state": {"hits": "0"}});
        let w = world(
            &laws,
            &[("p", 0.0, loud()), ("q", 34.0, q), ("r", 84.0, loud())],
        );
        let w = stops(w, "is no finite number");
        assert_eq!(w.now_ms(), 5_000);
        assert_eq!(w.get("t.q", "gets.hum.v").unwrap().unwrap().value, 1e308);
    }

    #[test]
    fn a_world_with_too_many_signals_can_be_saved_and_opened() {
        // Three who answer each other. It stops in the middle of a ms, with arrivals of that ms still on their way.
        let node = |tone: &str| json!({"par": {"tone": tone}, "state": {"hits": "0"}});
        let nodes = ["p", "q", "r"].map(|n| (n, 0.0, node(if n == "p" { "1" } else { "0" })));
        let w = stops(
            world(&json!([calls(), answers()]), &nodes),
            "more than 100000 signals are on their way",
        );
        let first = w.signals.way.keys().next().map(|due| due.at_ms);
        assert_eq!(first, Some(w.now_ms()));
    }

    #[test]
    fn news_sent_by_an_arrival_overtakes_what_was_under_way_before() {
        let laws = json!([
            {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
            {"id": "m2", "on": ["a"], "do": [{"send": "puff", "with": {"v": "a.gain*a.gets.hum.v"}}]},
            {"id": "m3", "on": ["a"], "event": true, "when": "a.gets.puff.v>0.5", "do": [{"state": "a.hits", "by": "1"}]}
        ]);
        let mut w = world(
            &laws,
            &[
                ("p", 0.0, json!({"par": {}, "state": {"loud": "1"}})),
                ("q", 10.0, json!({"par": {"gain": "1"}})),
                ("r", 20.0, json!({"par": {}, "state": {"hits": "0"}})),
            ],
        );
        let due = |w: &World| -> Vec<Ms> { w.signals.way.keys().map(|d| d.at_ms).collect() };
        w.run_to(1_000).unwrap();
        assert_eq!(due(&w), [11_000]);
        w.set("t.p", "loud", &Quantity::plain(10.0)).unwrap();
        assert_eq!(due(&w), [2_000, 11_000]);
        // q hears it at 2 s, and what it sends on now takes 1 s and not 10.
        w.run_to(2_000).unwrap();
        assert_eq!(due(&w), [3_000]);
        w.run_to(20_000).unwrap();
        let heard = |word: &str| w.get("t.r", word).unwrap().unwrap().value;
        assert_eq!((heard("gets.puff.v"), heard("hits")), (10.0, 1.0));
        assert_eq!(w.gaps().count(), 0);
    }
}
