//! Who sends is asked what it sends, and who hears is told (`resend`, `hush`, `again`, lines 1436-1466, `shout`, `tell`, lines 1739-1763, and the
//! end of `bind`, lines 714-717 of kernel.py).
use super::super::bind::{Binding, Change, Island, Pulse};
use super::super::kept::Undo;
use super::super::save_signals::still_sends;
use super::super::step::eval::{flags, rates, Point, Rest};
use super::super::step::sends::{differs, sent, stride, unpaid};
use super::super::step::{advance, Pulsed};
use super::super::store::{SlotId, Sort};
use super::super::world::{GapNote, World};
use super::super::Ms;
use super::{silent, Air, Felt, Heard, Path, Wave};
use crate::book::scope::AXES;
use crate::error::{LawsError, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// A stride may be this many times what is right for the distance now, before the step it was worked out for ends early. The other one goes at most a
/// quarter of the way in his next step, and he himself then at most half of it: so the two cannot pass each other before one of them is asked again.
const STALE: f64 = 2.0;

/// What a running row sends at an instant.
struct Now {
    emitter: String,
    carrier: String,
    from: String,
    sent: Vec<f64>,
}

/// What is in the stores at the instant at which something is told. An island stands at the end of its last step, and that may be long ago: the
/// step in which it is now is not finished. So who moves is worked out up to this instant, his values are kept here, and all is taken back.
struct Then {
    at_ms: Ms,
    /// Every store of the islands that had to be worked out. All others are as they stand.
    values: BTreeMap<SlotId, f64>,
    /// These islands.
    brought: BTreeSet<usize>,
}

impl Then {
    fn at(at_ms: Ms) -> Then {
        Then {
            at_ms,
            values: BTreeMap::new(),
            brought: BTreeSet::new(),
        }
    }
}

impl World {
    /// After a step of an island was taken, after an input and after an arrival there: every running row of it that sends is asked what it sends
    /// at the instant at which the island stands (`resend`), then what moved is told anew (`again`).
    ///
    /// * A row that is not on sends zeros. So does one that is on and that the kernel does not let act ([`rates`]: uphill, outside a range, backwards, a
    ///   sent value without a number, ...), with a gap.
    /// * A row that acts only in part (near a strict threshold, an empty store or 0 K) still sends what the book says, with the gap `unpaid`.
    /// * v is told if nothing was told yet and one value is not 0, or if for one value |v - L| > step x max(|v|, |L|, 1e-9 x peak) with L what was
    ///   told last, or if v became 0 or stopped being 0. Then [`super::Air`] holds it, the peak grows to it, or is 0 again if all values are 0.
    ///   If the row told something at this very instant already, L and the peak are those of before the instant, and what it told is taken back
    ///   ([`super::instant`]).
    /// * `again`: for each lasting signal that is not silent and each hearer of it, if the sender or the hearer is a node of this island: the
    ///   [`super::Path`] is made anew, and if it [`super::Path::is_other_than`] the one in [`super::Heard`], this hearer is told.
    /// * At last [`super::Signals::strides`] of the nodes here are worked out for the next step, and whoever is in a step that has become too long,
    ///   because somebody from here came near him, is brought to this instant ([`World::recall`]).
    pub(in crate::run) fn ask_senders(&mut self, island: usize) -> Result<()> {
        let binding = Arc::clone(&self.binding);
        let at_ms = self.pace(island)?.at_ms;
        let mut then = Then::at(at_ms);
        for now in self.sent_now(&binding, island, at_ms) {
            let step = wave(&binding, &now.carrier)?.step;
            let sender = (now.emitter.clone(), now.carrier.clone());
            let told = self.signals.air.get(&now.emitter);
            if told.is_some_and(|air| air.sent == now.sent) {
                continue;
            }
            let before = self.signals.sender_before(&sender, at_ms);
            let again = before.is_some();
            let last = before.map_or(told, |b| b.air.as_ref());
            let news = match last {
                Some(last) => is_news(last, &now.sent, step),
                None => !silent(&now.sent),
            };
            if !news && !again {
                continue;
            }
            let last = last.cloned();
            if !news {
                self.unsay(now, last, &mut then)?;
                continue;
            }
            let mut peak = match &last {
                Some(last) => last.peak.clone(),
                None => vec![0.0; now.sent.len()],
            };
            self.signals.note_sender(&sender, at_ms, last);
            for (most, x) in peak.iter_mut().zip(&now.sent) {
                *most = if silent(&now.sent) {
                    0.0
                } else {
                    most.max(x.abs())
                };
            }
            let hearers = self.hearers(&now.carrier, &now.from);
            let air = Air {
                carrier: now.carrier,
                from: now.from,
                sent: now.sent,
                pulse_ms: None,
                peak,
            };
            self.signals
                .put_air(&self.places, now.emitter.clone(), air.clone());
            for hearer in hearers {
                self.tell(&now.emitter, &air, &hearer, &mut then)?;
            }
        }
        self.moved(&binding, island, &mut then)?;
        let outrun = self.measure(&binding, island, &mut then)?;
        self.recall(&outrun, at_ms)
    }

    /// At the instant of `then` a row told something, and then something else came at the same ms, by which it sends no other than `last`, what it
    /// told before the instant: so it told nothing. Whoever was told is judged anew, for his path may be another one.
    fn unsay(&mut self, now: Now, last: Option<Air>, then: &mut Then) -> Result<()> {
        let sender = (now.emitter, now.carrier);
        self.signals.forget_sender(&sender);
        let hearers = self.signals.told_at(&sender, then.at_ms);
        let (emitter, carrier) = sender;
        let was_there = last.is_some();
        // It sends nothing, or it would be news.
        let air = last.unwrap_or_else(|| Air {
            carrier,
            from: now.from,
            peak: vec![0.0; now.sent.len()],
            sent: now.sent,
            pulse_ms: None,
        });
        self.signals
            .put_air(&self.places, emitter.clone(), air.clone());
        for hearer in hearers {
            self.judge(&emitter, &air, &hearer, then)?;
        }
        if !was_there {
            self.signals.drop_air(&self.places, &emitter);
        }
        Ok(())
    }

    /// Ends the steps of the islands of these nodes at `at_ms` and works out their strides anew. An island that is being brought to now, and stands before it, calls
    /// nobody: it does so when it has come there.
    ///
    /// It hangs only on what is saved and on places worked out from it, so it is the same after an opening. It comes to an end: whoever has been
    /// brought here has a stride that is right for this instant.
    fn recall(&mut self, nodes: &BTreeSet<String>, at_ms: Ms) -> Result<()> {
        if nodes.is_empty() || at_ms < self.now_ms {
            return Ok(());
        }
        // While a step is being taken, now is still the end of the one before.
        self.go_to(at_ms);
        for island in self.homes(nodes)? {
            self.bring(island)?;
            // It may have stood here already, with a stride from before the other one came.
            self.ask_senders(island)?;
        }
        Ok(())
    }

    /// How far each node of the island may go in its next step, by where all stand at the instant of `then`. The least of all routes counts, also
    /// of those on which nothing is sent now: that can begin while the step runs. Where nothing can come through (no way, a word that is lacking)
    /// there is no limit.
    ///
    /// Gives those at the other ends whose own stride is more than [`STALE`] times what is right for the distance now. Each fixed it when
    /// he came to stand, and since then somebody from here came near.
    fn measure(
        &mut self,
        binding: &Binding,
        island: usize,
        then: &mut Then,
    ) -> Result<BTreeSet<String>> {
        let mut outrun = BTreeSet::new();
        let goers = binding.islands.get(island).map(|i| &i.ways.goers);
        for goer in goers.into_iter().flatten() {
            let mut most = f64::MAX;
            for route in &goer.routes {
                let wave = wave(binding, &route.carrier)?;
                if let Ok(path) = self.path(then, wave, &route.from, &route.to)? {
                    let right = stride(path.r_m, wave.step);
                    most = most.min(right);
                    let other = if route.from == goer.node {
                        &route.to
                    } else {
                        &route.from
                    };
                    let his = self.signals.strides.get(other);
                    if his.is_some_and(|his| *his > STALE * right) {
                        outrun.insert(other.clone());
                    }
                }
            }
            self.signals.strides.insert(goer.node.clone(), most);
        }
        Ok(outrun)
    }

    /// The pulses of an event that was taken at `at_ms` (line 1425). Each replaces the pulse in [`super::Signals::air`] of its own emitter, and every node
    /// that hears the carrier is told, but not the sender. One whose values are all 0 is not sent. (The prototype keeps one pulse for each carrier.)
    pub(in crate::run) fn send_pulses(
        &mut self,
        law: usize,
        pulses: Vec<Pulsed>,
        at_ms: Ms,
    ) -> Result<()> {
        let binding = Arc::clone(&self.binding);
        let mut then = Then::at(at_ms);
        for Pulsed { send, sent } in pulses {
            if silent(&sent) {
                continue;
            }
            let law = binding.laws.get(law);
            let Some((law, row)) = law.and_then(|l| Some((l, l.sends.get(send)?))) else {
                return Err(LawsError::why(format!("there is no send number {send}")));
            };
            let emitter = law.emitter(send);
            let air = Air {
                carrier: row.carrier.clone(),
                from: law.site.a.clone(),
                peak: vec![0.0; sent.len()],
                sent,
                pulse_ms: Some(at_ms),
            };
            self.signals
                .put_air(&self.places, emitter.clone(), air.clone());
            for hearer in self.hearers(&row.carrier, &law.site.a) {
                self.tell(&emitter, &air, &hearer, &mut then)?;
            }
        }
        Ok(())
    }

    /// After laws were bound anew. The islands of `change.new` stand at now; all others keep their steps and their strides, are not asked, and may stand
    /// before now: where somebody of them is then, [`Then`] works out. Binding itself tells nobody anything.
    ///
    /// 1. A lasting emitter that no law in the binding sends any more is heard to stop, and is forgotten together with its rows in `heard`; a pulse of
    ///    such a law is forgotten (`hush`). A law that is still there but sends another carrier, from another node, or a pulse instead of what
    ///    lasts, does not send it any more ([`super::super::save_signals::still_sends`]). Only what is sent from the islands that changed, or from
    ///    outside, is looked at ([`World::gone`]).
    /// 2. Whoever hears a carrier only since now (`change.ears`) is told every lasting signal of it that is not silent (lines 714-717).
    /// 3. The strides of the islands in `change.new` are forgotten, also those of nodes that go by nobody any more. Then [`World::ask_senders`] for each of
    ///    these islands, in the order of their names, which works the strides out anew. So a signal starts at the instant at which its sender is
    ///    placed. (In the prototype it starts at the end of the first step of the sender.)
    pub(in crate::run) fn bound_anew(&mut self, change: &Change) -> Result<()> {
        let binding = Arc::clone(&self.binding);
        let mut then = Then::at(self.now_ms);
        for emitter in self.gone(&binding, change) {
            self.hush(&emitter, &mut then)?;
        }

        let mut new = Vec::new();
        for (node, carrier) in &change.ears {
            for emitter in self.signals.lasting(carrier) {
                let air = self.signals.air.get(emitter);
                let sounds = |a: &&Air| !a.is_silent() && a.from != *node;
                if let Some(air) = air.filter(sounds) {
                    new.push((emitter.clone(), air.clone(), node.clone()));
                }
            }
        }
        for (emitter, air, node) in new {
            self.tell(&emitter, &air, &node, &mut then)?;
        }

        let mut asked = Vec::new();
        for name in &change.new {
            let number = binding.islands.number(name);
            let island = number.and_then(|n| Some((n, binding.islands.get(n)?)));
            let Some((number, island)) = island else {
                return Err(LawsError::why("is the first node of no island").at(name));
            };
            for node in &island.nodes {
                self.signals.strides.remove(node);
            }
            asked.push(number);
        }
        asked.into_iter().try_for_each(|i| self.ask_senders(i))
    }

    /// The emitters in the air that no law sends any more after this change. A law that went, or does something else now, had its nodes in islands that
    /// are gone or changed, and all nodes of these are in the islands of `change.new` now. One that sends from outside is found under no island, so
    /// all of those are asked.
    fn gone(&self, binding: &Binding, change: &Change) -> BTreeSet<String> {
        let islands = change.new.iter();
        let islands = islands.filter_map(|name| binding.islands.named(name));
        let nodes = islands.flat_map(|i| &i.nodes).map(|n| Some(n.as_str()));
        let emitters = nodes
            .chain([None])
            .flat_map(|node| self.signals.sent_from(node));
        let gone = emitters.filter(|emitter| {
            let air = self.signals.air.get(*emitter);
            air.is_some_and(|air| !still_sends(binding, emitter, air))
        });
        gone.cloned().collect()
    }

    /// Who has gone or no longer sends is heard to stop.
    fn hush(&mut self, emitter: &str, then: &mut Then) -> Result<()> {
        let hearers = self.signals.told(emitter);
        let hearers: Vec<String> = hearers.map(|(_, node)| node.clone()).collect();
        let key = emitter.to_string();
        let air = self.signals.air.get(&key).cloned();
        let air = air.ok_or_else(|| LawsError::why("sends nothing that could end").at(emitter))?;
        let nothing = air.silenced();
        let sender = (key.clone(), air.carrier.clone());
        if air.pulse_ms.is_none() {
            self.signals.note_sender(&sender, then.at_ms, Some(air));
        }
        for hearer in hearers {
            self.tell(emitter, &nothing, &hearer, then)?;
        }
        self.signals.drop_air(&self.places, &key);
        let before = self.signals.sender_before(&sender, then.at_ms);
        if before.is_some_and(|b| b.air.is_none()) {
            // It came and went at one instant.
            self.signals.forget_sender(&sender);
        }
        Ok(())
    }

    /// The nodes that hear a carrier, but not the sender.
    fn hearers(&self, carrier: &str, from: &str) -> Vec<String> {
        let hear = self.places.hearers(carrier).filter(|n| n.name != from);
        hear.map(|n| n.name.clone()).collect()
    }

    /// What the running rows of an island send at the instant at which it stands. A row that does nothing sends nothing: the step that begins here leaves
    /// out all flows of a row that [`rates`] refuses. Why is told here, because a row without flows is in no step.
    fn sent_now(&mut self, binding: &Binding, island: usize, at_ms: Ms) -> Vec<Now> {
        let Some(isl) = binding.islands.get(island) else {
            return Vec::new();
        };
        let laws = isl.laws.iter().filter_map(|l| binding.laws.get(*l));
        let mut laws = laws
            .filter(|l| l.pulse == Pulse::Running && !l.sends.is_empty())
            .peekable();
        if laws.peek().is_none() {
            return Vec::new();
        }
        let values: Vec<f64> = isl.slots.iter().map(|s| self.stores.value(*s)).collect();
        let ctx = self.ctx();
        let point = Point {
            ctx: &ctx,
            values: &values,
            at_ms,
        };
        let (mut out, mut gaps, mut stack) = (Vec::new(), Vec::new(), Vec::new());
        for law in laws {
            let here = flags(&point, law, &mut stack);
            let acts = match here.on {
                true => rates(&point, law, &here, &mut stack).map(|_| ()),
                false => Ok(()),
            };
            let rests = acts.is_err();
            if let Err(Rest::Gap(gap)) = acts {
                gaps.push(gap);
            }
            for (i, send) in law.sends.iter().enumerate() {
                let nothing = || vec![0.0; send.with.len()];
                let sent = match rests {
                    true => nothing(),
                    false => sent(&point, law, send, &here, &mut stack).unwrap_or_else(|rest| {
                        if let Rest::Gap(gap) = rest {
                            gaps.push(gap);
                        }
                        nothing()
                    }),
                };
                gaps.extend(unpaid(&point, law, send, &sent, &mut stack));
                out.push(Now {
                    emitter: law.emitter(i),
                    carrier: send.carrier.clone(),
                    from: law.site.a.clone(),
                    sent,
                });
            }
        }
        for gap in gaps {
            self.note(at_ms, gap);
        }
        out
    }

    /// The path between two nodes at the instant of `then`. Whoever moves and stands earlier is worked out up to there. An island that stands later already
    /// (after an input all are brought to now, one after the other) is taken where it stands: nothing arrives before now anyway.
    fn path(
        &mut self,
        then: &mut Then,
        wave: &Wave,
        from: &str,
        to: &str,
    ) -> Result<std::result::Result<Path, Vec<GapNote>>> {
        for (letter, node) in [("a.", from), ("b.", to)] {
            let late = self.late(wave, letter, node, then.at_ms)?;
            let Some(island) = late.filter(|i| !then.brought.contains(i)) else {
                continue;
            };
            let values = self.work_out(island, then.at_ms)?;
            then.values.extend(values);
            then.brought.insert(island);
        }
        let (places, stores) = (&self.places, &self.stores);
        Ok(Path::between(places, stores, &then.values, wave, from, to))
    }

    /// The island of a node, if it stands before `at_ms` and something can change what the path reads of this node: its place, and the words of the
    /// carrier with this letter.
    fn late(&self, wave: &Wave, letter: &str, node: &str, at_ms: Ms) -> Result<Option<usize>> {
        let Some(node) = self.places.nodes.get(node) else {
            return Ok(None);
        };
        let words = wave.reads.iter().filter_map(|w| w.strip_prefix(letter));
        for word in AXES.into_iter().chain(words) {
            let slot = node.state.get(word).or_else(|| node.energy.get(word));
            let seat = slot.and_then(|s| {
                let i = usize::try_from(s.0).ok()?;
                Some((*s, self.binding.seats.get(i).copied().flatten()?.island))
            });
            let Some((slot, island)) = seat else {
                continue;
            };
            let isl = self.binding.islands.get(island);
            if isl.is_some_and(|isl| changes(&self.binding, isl, slot))
                && self.pace(island)?.at_ms < at_ms
            {
                return Ok(Some(island));
            }
        }
        Ok(None)
    }

    /// What is in the stores of an island at `at_ms`, later than it stands. Stores and memory are afterwards as they were.
    fn work_out(&mut self, island: usize, at_ms: Ms) -> Result<Vec<(SlotId, f64)>> {
        let before = (self.stores.mark(), self.memory.mark());
        let values = self.step_up(island, at_ms);
        self.stores.back(before.0);
        self.memory.back(before.1);
        values
    }

    /// Steps an island up to `at_ms` in its stores and its memory alone, and gives what is in its stores then; the caller takes all back. It starts
    /// where the island stands and not from the step that waits, so it is the same in a world that was just opened. Only its own stores are
    /// moved: what it books on accounts changes no path.
    fn step_up(&mut self, island: usize, at_ms: Ms) -> Result<Vec<(SlotId, f64)>> {
        let binding = Arc::clone(&self.binding);
        let Some(isl) = binding.islands.get(island) else {
            return Err(LawsError::why(format!(
                "there is no island number {island}"
            )));
        };
        let mut pace = self.pace(island)?;
        while pace.at_ms < at_ms {
            let step = advance(&self.ctx(), island, pace, &self.memory, Some(at_ms))?;
            for (slot, x) in step.moved {
                if isl.slots.contains(&slot) {
                    self.stores.shift(slot, x)?;
                }
            }
            for (slot, value) in isl.slots.iter().zip(step.values) {
                let row = self.stores.row(*slot);
                if row.is_some_and(|r| r.sort == Sort::State) {
                    self.stores.set_state(*slot, value)?;
                }
            }
            for law in step.armed {
                self.remember(law, |m| m.spent = false)?;
            }
            if let Some(fired) = step.fired {
                let law = binding.laws.get(fired.law);
                self.remember(fired.law, |m| {
                    m.fired_ms = Some(step.pace.at_ms);
                    m.spent = law.is_some_and(|l| l.pulse == Pulse::Event);
                })?;
            }
            pace = step.pace;
        }
        let slots = isl.slots.iter();
        Ok(slots.map(|s| (*s, self.stores.value(*s))).collect())
    }

    /// Every emitter and hearer in [`super::Signals::heard`] of which one end is a node of this island.
    fn told_here(&self, island: &Island) -> BTreeSet<(String, String)> {
        let mut out = BTreeSet::new();
        for name in &island.nodes {
            for emitter in self.signals.sent_from(Some(name)) {
                out.extend(self.signals.told(emitter).cloned());
            }
            let node = self.places.nodes.get(name);
            for carrier in node.into_iter().flat_map(|n| n.gets.keys()) {
                let pairs = self.signals.lasting(carrier);
                let pairs = pairs.map(|emitter| (emitter.clone(), name.clone()));
                out.extend(pairs.filter(|pair| self.signals.heard.contains_key(pair)));
            }
        }
        out
    }

    /// Tells whoever hears or is heard in this island if the path between the two has changed because of what happened here. If one fell silent at this
    /// very instant, his silence goes by the new path too.
    fn moved(&mut self, binding: &Binding, island: usize, then: &mut Then) -> Result<()> {
        let Some(isl) = binding.islands.get(island) else {
            return Ok(());
        };
        for (emitter, hearer) in self.told_here(isl) {
            if let Some(air) = self.signals.air.get(&emitter).cloned() {
                self.judge(&emitter, &air, &hearer, then)?;
            }
        }
        for (sender, air) in self.signals.ended(then.at_ms) {
            for hearer in self.signals.told_at(&sender, then.at_ms) {
                if isl.nodes.contains(&hearer) || isl.nodes.contains(&air.from) {
                    self.tell(&sender.0, &air, &hearer, then)?;
                }
            }
        }
        Ok(())
    }

    /// Tells a hearer of a lasting signal if there is something new for him: the path is made anew, and it [`super::Path::is_other_than`] the one
    /// that he was told by before the instant of `then`. If he was told at this instant already, it may also be that there is nothing new any more:
    /// then all that he was told is taken back.
    fn judge(&mut self, emitter: &str, air: &Air, hearer: &str, then: &mut Then) -> Result<()> {
        let at_ms = then.at_ms;
        let binding = Arc::clone(&self.binding);
        let wave = wave(&binding, &air.carrier)?;
        let path = self.path(then, wave, &air.from, hearer)?;
        let same = |heard: &Heard| match (&path, &heard.path) {
            (Ok(path), Some(old)) => !path.is_other_than(old, wave.step),
            (Err(_), None) => true,
            (Ok(_), None) | (Err(_), Some(_)) => false,
        };
        let sender = (emitter.to_string(), air.carrier.clone());
        let sends_other = self.signals.sender_before(&sender, at_ms).is_some();
        let told = (sender.0, hearer.to_string(), sender.1);
        if let Some(before) = self.signals.hearer_before(&told, at_ms) {
            if !sends_other && before.heard.as_ref().is_some_and(same) {
                self.signals.take_back(&told, at_ms);
                return Ok(());
            }
        } else {
            let pair = (emitter.to_string(), hearer.to_string());
            if self.signals.heard.get(&pair).is_some_and(same) {
                return Ok(());
            }
        }
        self.tell(emitter, air, hearer, then)
    }

    /// Tells one hearer what an emitter sends, from the instant of `then` on (`tell`).
    ///
    /// * Both ends count as they are at that instant ([`Then`]).
    /// * What comes ([`super::Felt::Comes`], not `faint`) arrives after its delay, at least 1 ms, and never before the ms after now.
    /// * What does not come, is `faint` or felt as nothing but zeros, cannot be told, or has no path: a hearer who was told more than nothing is told zeros. So he is when the
    ///   sender falls silent, whatever the carrier makes of nothing. They take as long as the signal would, else as long as it took the last time.
    ///   Anybody else is told nothing.
    /// * A gap is told in each case, once for each `at` and `sort`, and both name the sender, or the two ends ([`named`]); but not of silence, in which
    ///   there is nothing that could be missing.
    /// * News of a lasting signal overtakes what is older: arrivals of the same emitter at the same hearer that would come at the same ms
    ///   or later are taken off the way. (In the prototype the older news comes last and stays.)
    /// * If the hearer was told of a lasting signal at this very instant already, that is taken back, and "told before" means before this instant
    ///   ([`super::instant`]).
    ///
    /// `air`: what the emitter sends now.
    fn tell(&mut self, emitter: &str, air: &Air, hearer: &str, then: &mut Then) -> Result<()> {
        let at_ms = then.at_ms;
        let binding = Arc::clone(&self.binding);
        let wave = wave(&binding, &air.carrier)?;
        let pulse = air.pulse_ms.is_some();
        let silent_now = air.is_silent();
        let told = (emitter.to_string(), hearer.to_string(), air.carrier.clone());
        let before = if pulse {
            None
        } else if let Some(before) = self.signals.hearer_before(&told, at_ms) {
            before.heard.clone()
        } else {
            let pair = (told.0.clone(), told.1.clone());
            self.signals.heard.get(&pair).cloned()
        };
        let was = before.as_ref();
        let (was_loud, was_delay) = was.map_or((false, 0), |h| (h.loud, h.delay_ms));
        if silent_now && !was_loud {
            return match pulse {
                true => Ok(()),
                false => self.signals.say(&told, at_ms, before, None, None),
            };
        }

        let mut gaps = Vec::new();
        let (mut delay, mut felt) = (None, None);
        let path = self.path(then, wave, &air.from, hearer)?;
        let path = path.map_err(|lacking| gaps.extend(lacking)).ok();
        match path.as_ref().map(|p| wave.feel(&self.book, &air.sent, p)) {
            Some(Felt::Comes {
                delay_ms,
                values,
                faint,
                gaps: missing,
            }) => {
                delay = Some(delay_ms);
                felt = (!faint && !silent_now && !silent(&values)).then_some(values);
                gaps.extend(
                    missing
                        .into_iter()
                        .map(|gap| named(wave, gap, &air.from, hearer)),
                );
            }
            Some(Felt::Unknown(gap)) => gaps.push(named(wave, gap, &air.from, hearer)),
            Some(Felt::Never) | None => {}
        }
        if !silent_now {
            for gap in gaps {
                self.note(at_ms, gap);
            }
        }

        let delay_ms = delay.unwrap_or(was_delay);
        let comes = felt.or_else(|| was_loud.then(|| vec![0.0; wave.felt.len()]));
        let first = self.now_ms.saturating_add(1);
        let due_ms = at_ms.saturating_add(delay_ms.max(1)).max(first);
        if pulse {
            return match comes {
                Some(felt) => self.signals.send(&told, due_ms, true, felt),
                None => Ok(()),
            };
        }
        let loud = comes.as_deref().is_some_and(|xs| !silent(xs));
        let heard = (!silent_now).then_some(Heard {
            path,
            loud,
            delay_ms,
        });
        let news = comes.map(|felt| (due_ms, felt));
        self.signals.say(&told, at_ms, before, heard, news)
    }
}

/// A gap of [`Wave::feel`] with the names of those between whom it arose. The world keeps one gap for each place and sort, so without them the first
/// would hide those of all others. That something is sent outside its range hangs on the sender alone.
fn named(wave: &Wave, mut gap: GapNote, from: &str, to: &str) -> GapNote {
    let sent = gap.sort.strip_prefix("range ");
    if sent.is_some_and(|name| wave.sends.iter().any(|(n, _)| n == name)) {
        gap.sort = format!("{} {from}", gap.sort);
        gap.text = format!("{}, sent by {from}", gap.text);
    } else {
        gap.sort = format!("{} {from} {to}", gap.sort);
        gap.text = format!("{}, from {from} to {to}", gap.text);
    }
    gap
}

/// Must a row that told `last` tell this?
fn is_news(last: &Air, sent: &[f64], step: f64) -> bool {
    let mut each = sent.iter().zip(&last.sent).zip(&last.peak);
    each.any(|((x, l), peak)| (*x == 0.0) != (*l == 0.0) || differs(*x, *l, *peak, step))
}

/// Can something in the island change this store? Moved mass changes a speed without a flow of its own.
fn changes(binding: &Binding, island: &Island, slot: SlotId) -> bool {
    let laws = island.laws.iter().filter_map(|l| binding.laws.get(*l));
    let mut flows = laws.flat_map(|l| &l.flows);
    flows.any(|f| f.what.slots().contains(&slot))
        || island
            .movers
            .iter()
            .any(|m| m.place == slot || m.speed == slot)
}

fn wave<'a>(binding: &'a Binding, carrier: &str) -> Result<&'a Wave> {
    let wave = binding.waves.get(carrier);
    wave.ok_or_else(|| LawsError::why(format!("{carrier} is no carrier with a speed")))
}

#[cfg(test)]
mod tests {
    use super::super::Lists;
    use super::*;
    use crate::quantity::Quantity;
    use crate::{check, Checked, Sources};
    use serde_json::{json, Value};

    /// A world with the nodes p and q of one thing t. The hum goes at 10 m/s.
    fn world(hum: &Value, laws: &Value, p: &Value, q: &Value) -> World {
        let mut carrier = json!({"speed": "10 m s^-1"});
        for (key, v) in hum.as_object().unwrap() {
            carrier[key] = v.clone();
        }
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "vx": ["m s^-1", "how fast it goes east"],
                "loud": ["1", "how loud it is"], "odd": ["1", "a number that may have no root"],
                "away": ["1", "how far away it was heard, in m"],
                "held": ["J", "what is stored"]
            },
            "carriers": {"hum": carrier},
            "laws": laws
        });
        let things = json!({"t": {"nodes": {"p": p, "q": q}}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        w
    }

    fn get(w: &World, node: &str, word: &str) -> f64 {
        w.get(node, word).unwrap().unwrap().value
    }

    #[test]
    fn a_row_that_the_kernel_stops_sends_nothing_while_it_lasts() {
        // Its value has a number all the time; what else it does has none while odd is below 0.
        let laws = json!([
            {"id": "m1", "on": ["a"], "do": [
                {"send": "hum", "with": {"P": "a.loud*1 W"}, "energy": "a.loud*1 W", "from": "a.held"},
                {"state": "a.away", "by": "sqrt(a.odd)*1 s^-1"}
            ]},
            {"id": "m2", "on": ["a"], "event": true, "when": "a.gets.hum.P>5 W", "do": [{"state": "a.vx", "by": "1 m s^-1"}]}
        ]);
        let p = json!({
            "par": {"x": "0 m", "y": "0 m", "z": "0 m", "loud": "10"},
            "state": {"odd": "1", "away": "0"}, "energy": {"held": "1e6 J"}
        });
        let q = json!({"par": {"x": "34 m", "y": "0 m", "z": "0 m"}, "state": {"vx": "0 m s^-1"}});
        let hum = json!({"sends": {"P": "W"}, "carries": "energy"});
        let mut w = world(&hum, &laws, &p, &q);
        let heard = |w: &mut World, t: Ms| {
            w.run_to(t).unwrap();
            get(w, "t.q", "gets.hum.P")
        };
        assert_eq!(heard(&mut w, 10_000), 10.0);
        assert_eq!(w.gaps().count(), 0);

        w.set("t.p", "odd", &Quantity::plain(-1.0)).unwrap();
        let held = get(&w, "t.p", "held");
        // Silence takes 3.4 s like the sound.
        assert_eq!([13_399, 13_400].map(|t| heard(&mut w, t)), [10.0, 0.0]);
        w = w.look(20_000).unwrap();
        assert_eq!(get(&w, "t.p", "held"), held);
        let sorts: Vec<&str> = w.gaps().map(|g| g.note.sort.as_str()).collect();
        assert_eq!(sorts, ["math"]);

        w.set("t.p", "odd", &Quantity::plain(1.0)).unwrap();
        assert_eq!([23_399, 23_400].map(|t| heard(&mut w, t)), [0.0, 10.0]);
        assert!(w.books().unwrap().is_zero());
    }

    /// p stands at 0 m, q goes east from there at 1 m/s and keeps how far away it heard something. Its steps grow long.
    fn walker(sends: &Value) -> World {
        let laws = json!([
            sends,
            {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
            {"id": "m3", "on": ["a"], "event": true, "when": "a.gets.hum.near>1.5", "do": [{"state": "a.away", "by": "a.gets.hum.way"}]}
        ]);
        let p = json!({"par": {"x": "0 m", "y": "0 m", "z": "0 m"}, "state": {"loud": "1"}});
        let q = json!({"par": {"y": "0 m", "z": "0 m", "vx": "1 m s^-1"}, "state": {"x": "0 m", "away": "0"}});
        let hum = json!({"sends": {"v": "1"}, "num": {"r1": "1 m"}, "feel": {"near": "v", "way": "r/r1"}});
        world(&hum, &laws, &p, &q)
    }

    /// What q sent off by a hum of 500 s: when it was heard, and how far away.
    fn heard_at_500_m(w: &World) {
        let events = w.events().iter().filter(|e| e.law == "m3");
        let at: Vec<Ms> = events.map(|e| e.at_ms).collect();
        assert!(
            matches!(at[..], [t] if (549_999..=550_002).contains(&t)),
            "{at:?}"
        );
        let far = get(w, "t.q", "away");
        assert!((far - 500.0).abs() < 0.01, "{far}");
        assert_eq!(w.gaps().count(), 0);
    }

    #[test]
    fn a_pulse_finds_a_walker_where_he_is_when_it_is_sent() {
        let calls = json!({"id": "m1", "on": ["a"], "every": "10000 s", "at": "500 s", "do": [{"send": "hum", "with": {"v": "2*a.loud"}}]});
        let start = walker(&calls);
        let mut once = start.clone();
        once.run_to(499_999).unwrap();
        // The step in which he is began long before.
        let q = once.island_of("t.q").unwrap();
        assert!(once.pace(q).unwrap().at_ms < 400_000);
        once.run_to(700_000).unwrap();
        heard_at_500_m(&once);
        let want = once.save().unwrap();

        for t in [80_000, 499_999, 500_000, 500_001] {
            let mut w = start.clone();
            w.run_to(t).unwrap();
            w.look(t + 1_000).unwrap();
            let mut again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
            for w in [&mut w, &mut again] {
                w.run_to(700_000).unwrap();
                assert_eq!(w.save().unwrap(), want, "{t} ms");
            }
        }
    }

    #[test]
    fn who_comes_fast_and_stops_ahead_of_a_slow_sender_hears_him_pass() {
        // p hums and goes east at 1 m/s. q comes towards him at 100 m/s and stops at 2000 m, when p is at 980 m in steps that had grown long.
        let laws = json!([
            {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
            {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
            {"id": "m3", "on": ["a"], "do": [{"state": "a.x", "by": "a.odd*1 m s^-1"}]},
            {"id": "m4", "on": ["a"], "event": true, "when": "a.x<2000 m", "do": [{"state": "a.odd", "by": "100"}]},
            {"id": "m5", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5", "do": [{"state": "a.away", "by": "a.gets.hum.way"}]}
        ]);
        let p = json!({"par": {"y": "0 m", "z": "0 m", "vx": "1 m s^-1", "loud": "1"}, "state": {"x": "0 m"}});
        let q = json!({"par": {"y": "0 m", "z": "0 m"}, "state": {"x": "100000 m", "odd": "-100", "away": "0"}});
        let hum = json!({
            "speed": "1000 m s^-1", "sends": {"v": "1"}, "num": {"r1": "1 m"},
            "feel": {"near": "v*(10 m/(r+1 m))", "way": "r/r1"}
        });
        let start = world(&hum, &laws, &p, &q);
        let mut once = start.clone();
        once.run_to(981_000).unwrap();
        assert_eq!(once.events().iter().filter(|e| e.law == "m4").count(), 1);
        // The two are about 1020 m apart.
        let most = once.signals.strides["t.p"];
        assert!(most < 550.0, "{most}");

        once.run_to(2_400_000).unwrap();
        // It is felt as more than 0.5 within 19 m, and told a tenth and then a quarter of the way later at the most.
        let heard = once.events().iter().filter(|e| e.law == "m5");
        let heard: Vec<Ms> = heard.map(|e| e.at_ms).collect();
        assert!(
            matches!(heard[..], [t] if (1_979_000..=1_988_000).contains(&t)),
            "{heard:?}"
        );
        let far = get(&once, "t.q", "away");
        assert!((12.5..=19.0).contains(&far), "{far}");
        assert_eq!(once.gaps().count(), 0);
        let want = once.save().unwrap();

        for t in [300_000, 979_999, 980_001, 1_500_000, 1_983_000] {
            let mut w = start.clone();
            w.run_to(t).unwrap();
            w.look(t + 1_000).unwrap();
            let mut again = World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap();
            for w in [&mut w, &mut again] {
                w.run_to(2_400_000).unwrap();
                assert_eq!(w.save().unwrap(), want, "{t} ms");
            }
        }
    }

    #[test]
    fn news_of_what_lasts_finds_a_walker_where_he_is_when_it_is_sent() {
        let sounds =
            json!({"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]});
        let mut w = walker(&sounds);
        w.run_to(500_000).unwrap();
        w.set("t.p", "loud", &Quantity::plain(2.0)).unwrap();
        w.run_to(551_000).unwrap();
        heard_at_500_m(&w);
    }

    /// A node that stands still so many m to the east.
    fn at(x: f64, mut node: Value) -> Value {
        for (axis, far) in [("x", x), ("y", 0.0), ("z", 0.0)] {
            node["par"][axis] = json!(format!("{far} m"));
        }
        node
    }

    /// A node that goes east from there at 1 m/s.
    fn goes(x: f64, mut node: Value) -> Value {
        node["state"]["x"] = json!(format!("{x} m"));
        node["par"] = json!({"y": "0 m", "z": "0 m", "vx": "1 m s^-1"});
        node
    }

    /// An empty world under this book, and the things.
    fn empty(book: &Value, things: &Value) -> (World, Checked) {
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let book = Arc::new(c.book.clone().unwrap());
        (World::new(book, World::TOLERANCE).unwrap(), c)
    }

    /// The nodes of these names in the thing t: p sounds and hears, q hears, r sounds and goes, s hears and goes, u sounds. From o, which is outside, a
    /// law sends over a link to u. As soon as u can hold k1, both laws that sound there give way to others. The thing v, which is not placed,
    /// sounds.
    fn crowd(names: &[&str]) -> (World, Checked) {
        let book = json!({
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "vx": ["m s^-1", "how fast it goes east"],
                "loud": ["1", "how loud it is"], "tone": ["1", "how loud it is outside"],
                "hits": ["1", "how often it was heard"], "leak": ["s^-1", "share that goes in a second"]
            },
            "kinds": {"k1": {"of": {"e": 1}}},
            "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}},
            "laws": [
                {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
                {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
                {"id": "m3", "on": ["a"], "event": true, "when": "a.gets.hum.v>1000", "do": [{"state": "a.hits", "by": "1"}]},
                {"id": "m5", "on": ["a", "b"], "do": [{"send": "hum", "with": {"v": "a.tone*b.loud"}}]},
                {"id": "m6", "on": ["a", "b"], "instead_of": ["m5"], "outside": "for the test", "do": [
                    {"move": "l.leak*b.kg.k1", "of": "k1", "from": "b", "to": "w"}
                ]},
                {"id": "m9", "on": ["a"], "instead_of": ["m1"], "outside": "for the test", "do": [
                    {"move": "0.001 s^-1*a.kg.k1", "of": "k1", "from": "a", "to": "w"}
                ]}
            ]
        });
        let all = json!({
            "p": at(0.0, json!({"state": {"loud": "1", "hits": "0"}})),
            "q": at(50.0, json!({"state": {"hits": "0"}})),
            "r": goes(1_000.0, json!({"state": {"loud": "1"}})),
            "s": goes(-5_000.0, json!({"state": {"hits": "0"}})),
            "u": at(200.0, json!({"state": {"loud": "1"}})),
            "o": at(300.0, json!({"outside": true, "par": {"tone": "2"}}))
        });
        let mut nodes = json!({});
        for name in names {
            nodes[*name] = all[*name].clone();
        }
        let v = at(-100.0, json!({"state": {"loud": "1"}}));
        let things = json!({
            "t": {"nodes": nodes, "links": [{"a": "o", "b": "u", "par": {"leak": "0.001 s^-1"}}]},
            "v": {"nodes": {"n": v}}
        });
        let (mut w, c) = empty(&book, &things);
        w.place("t", &c.things["t"]).unwrap();
        (w, c)
    }

    /// The lists beside the signals are those that would be made from nothing.
    fn check_lists(w: &World) {
        let s = &w.signals;
        let (senders, hearers) = (&s.senders_before, &s.hearers_before);
        let lists = Lists::of(&w.places, &s.air, &s.way, senders, hearers);
        assert_eq!(s.lists, lists);
    }

    /// Exactly those who go by somebody have a stride.
    fn check_strides(w: &World) {
        let goers = w.binding.islands.iter().flat_map(|i| &i.ways.goers);
        let goers: BTreeSet<&String> = goers.map(|g| &g.node).collect();
        assert_eq!(w.signals.strides.keys().collect::<BTreeSet<_>>(), goers);
    }

    #[test]
    fn only_those_are_looked_at_whom_a_pass_over_all_would_find() {
        let (mut w, _) = crowd(&["p", "q", "r", "s", "u", "o"]);
        // Four who sound, and three who hear; p does not hear himself.
        assert_eq!(w.signals.heard.len(), 11);
        for t in [0, 10_000, 100_000, 300_000] {
            w.run_to(t).unwrap();
            check_lists(&w);
            for island in w.all_islands() {
                let island = w.binding.islands.get(island).unwrap();
                let all = w.signals.heard.keys().filter(|(emitter, hearer)| {
                    let from = &w.signals.air[emitter].from;
                    island.nodes.contains(from) || island.nodes.contains(hearer)
                });
                let all: BTreeSet<(String, String)> = all.cloned().collect();
                assert_eq!(w.told_here(island), all, "{:?} at {t} ms", island.nodes);
            }
        }

        // u can hold k1 now.
        w.bring_all().unwrap();
        let book = Arc::clone(&w.book);
        w.places.stuff(&book, &mut w.stores, "t.u", "k1").unwrap();
        let touched = BTreeSet::from(["t.u".to_string()]);
        let binding = Arc::make_mut(&mut w.binding);
        let change = binding
            .change(&book, &mut w.places, &mut w.stores, &touched)
            .unwrap();
        let air = w.signals.air.iter();
        let gone = air.filter(|(emitter, air)| !still_sends(&w.binding, emitter, air));
        let gone: BTreeSet<String> = gone.map(|(emitter, _)| emitter.clone()).collect();
        let want = ["m1@t.u!0", "m5@t.o>t.u/t#0!0"].map(str::to_string);
        assert_eq!(gone, BTreeSet::from(want));
        assert_eq!(w.gone(&w.binding, &change), gone);

        w.bound_anew(&change).unwrap();
        check_lists(&w);
        check_strides(&w);
        assert_eq!(w.signals.heard.len(), 5);
        for emitter in &gone {
            assert!(!w.signals.air.contains_key(emitter));
            let ends = w.signals.way.iter();
            let ends = ends.filter(|(_, a)| a.emitter == *emitter && silent(&a.felt));
            let ends: BTreeSet<&str> = ends.map(|(due, _)| due.node.as_str()).collect();
            assert_eq!(ends, BTreeSet::from(["t.p", "t.q", "t.s"]));
        }
        // All of it is noted.
        let (before, mark) = (w.signals.clone(), w.signals.mark());
        w.hush("m1@t.p!0", &mut Then::at(w.now_ms)).unwrap();
        assert_ne!(w.signals, before);
        w.signals.back(mark);
        assert_eq!(w.signals, before);
    }

    #[test]
    fn what_is_taken_back_at_one_instant_leaves_no_trace_in_the_numbers_and_lists() {
        let (mut w, _) = crowd(&["p", "q", "r", "s", "u", "o"]);
        w.run_to(300_000).unwrap();
        let set = |w: &mut World, louds: &[(&str, f64)]| {
            for (node, loud) in louds {
                w.set(node, "loud", &Quantity::plain(*loud)).unwrap();
                check_lists(w);
                check_strides(w);
            }
        };
        let mut other = w.clone();
        set(&mut w, &[("t.p", 1.0), ("t.u", 3.0)]);
        // The numbers of what u sends come after those of p, until these are free again.
        set(&mut other, &[("t.p", 5.0), ("t.u", 3.0)]);
        assert_eq!(other.signals.next, w.signals.next + 2);
        set(&mut other, &[("t.p", 0.0), ("t.p", 1.0)]);
        assert_eq!(other.signals, w.signals);
        for w in [&mut w, &mut other] {
            assert!(!w.signals.senders_before.is_empty() && !w.signals.hearers_before.is_empty());
            w.run_to(300_001).unwrap();
            assert!(w.signals.senders_before.is_empty() && w.signals.hearers_before.is_empty());
            check_lists(w);
        }
        assert_eq!(other.save().unwrap(), w.save().unwrap());
    }

    #[test]
    fn a_new_hearer_is_told_where_a_sender_in_a_long_step_is_now() {
        // What p holds goes down by 1 J in a second, and m goes 1 m. r, far away, has heard both all the time.
        let book = json!({
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "vx": ["m s^-1", "how fast it goes east"],
                "loud": ["1", "how loud it is"], "hits": ["1", "how often it was heard"],
                "held": ["J", "what is stored"], "spent": ["J", "what is stored elsewhere"]
            },
            "carriers": {"hum": {
                "sends": {"v": "1"}, "reads": {"a.held": "J"}, "num": {"j1": "1 J"}, "speed": "10 m s^-1",
                "feel": {"near": "v", "left": "v*a.held/j1"}
            }},
            "laws": [
                {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
                {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
                {"id": "m3", "on": ["a"], "do": [{"energy": "1 W", "from": "a.held", "to": "a.spent"}]},
                {"id": "m4", "on": ["a"], "event": true, "when": "a.gets.hum.near>1000", "do": [{"state": "a.hits", "by": "1"}]}
            ]
        });
        let p = json!({"state": {"loud": "1"}, "energy": {"held": "1e6 J", "spent": "0 J"}});
        let m = json!({"state": {"loud": "1"}, "energy": {"held": "5 J"}});
        let hears = || json!({"state": {"hits": "0"}});
        let things = json!({
            "t": {"nodes": {"p": at(0.0, p), "m": goes(0.0, m), "r": at(100_000.0, hears())}},
            "u": {"nodes": {"q": at(100.0, hears())}}
        });
        let (mut w, c) = empty(&book, &things);
        w.place("t", &c.things["t"]).unwrap();
        w.run_to(500_500).unwrap();
        for node in ["t.p", "t.m"] {
            let island = w.island_of(node).unwrap();
            assert!(w.pace(island).unwrap().at_ms < 500_000, "{node}");
        }
        w.place("u", &c.things["u"]).unwrap();
        check_lists(&w);
        check_strides(&w);
        let path = |from: &str| {
            let pair = (format!("m1@{from}!0"), "u.q".to_string());
            w.signals.heard[&pair].path.clone().unwrap()
        };
        let (p, m) = (path("t.p"), path("t.m"));
        assert_eq!(p.to_m, [100.0, 0.0, 0.0]);
        // A store fades by its law: with 1e6 J, of which 0.01 of the scale is 10 J, a share of 1e-5 of the 500.5 J stays.
        let held = 1e6 - 500.5 * (1.0 - 1e-5);
        assert!((p.words[0] - held).abs() < 1e-5, "{p:?}");
        assert!((m.to_m[0] + 400.5).abs() < 1e-6, "{m:?}");
        assert_eq!(m.words, [5.0]);
    }

    #[test]
    fn who_moves_gets_a_stride_when_something_can_come_through() {
        // As long as nobody has a link to something outside nothing comes to q, and he may go as far as he likes in one step.
        let book = json!({
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "vx": ["m s^-1", "how fast it goes east"], "wind": ["m s^-1", "how fast the air goes"],
                "loud": ["1", "how loud it is"], "hits": ["1", "how often it was heard"]
            },
            "carriers": {"hum": {"sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "speed": "m.wind"}},
            "laws": [
                {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
                {"id": "m2", "on": ["a"], "do": [{"state": "a.x", "by": "a.vx"}]},
                {"id": "m4", "on": ["a"], "event": true, "when": "a.gets.hum.v>1000", "do": [{"state": "a.hits", "by": "1"}]}
            ]
        });
        let things = json!({
            "t": {"nodes": {
                "p": at(0.0, json!({"state": {"loud": "1"}})),
                "q": goes(1_000.0, json!({"state": {"hits": "0"}}))
            }},
            "u": {
                "nodes": {"o": {"outside": true, "par": {"wind": "10 m s^-1"}}},
                "links": [{"a": "o", "b": "t.p"}]
            }
        });
        let (mut w, c) = empty(&book, &things);
        w.place("t", &c.things["t"]).unwrap();
        w.run_to(500_000).unwrap();
        assert_eq!(w.signals.strides["t.q"], f64::MAX);
        // The link is that of p, who stands still.
        w.place("u", &c.things["u"]).unwrap();
        w.check_kept().unwrap();
        check_strides(&w);
        // A quarter of the 1500 m.
        let most = w.signals.strides["t.q"];
        assert!((most - 375.0).abs() < 1e-6, "{most}");
    }

    #[test]
    fn strides_after_a_change_are_those_of_an_opened_world() {
        let (mut w, c) = crowd(&["s", "u", "o"]);
        let check_opened = |w: &mut World, goers: &[&str]| {
            check_lists(w);
            check_strides(w);
            let strides = w.signals.strides.keys().map(String::as_str);
            assert_eq!(strides.collect::<Vec<_>>(), goers);
            let mut opened = World::load(Arc::clone(&w.book), &w.save().unwrap()).unwrap();
            assert_eq!(opened.signals, w.signals);
            let later = w.now_ms + 50_000;
            for w in [&mut opened, &mut *w] {
                w.run_to(later).unwrap();
            }
            assert_eq!(opened.save().unwrap(), w.save().unwrap());
        };
        check_opened(&mut w, &["t.s"]);
        // Nobody sounds any more, so s goes by nobody.
        let some = Quantity::parse(&w.book.units, "1 kg").unwrap();
        w.give("t.u", "k1", &some).unwrap();
        check_opened(&mut w, &[]);
        w.place("v", &c.things["v"]).unwrap();
        check_opened(&mut w, &["t.s"]);
    }
}
