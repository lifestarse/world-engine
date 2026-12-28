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
use super::instant::Told;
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
                self.tell_hearer(&now.emitter, &air, &hearer, &mut then)?;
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
                self.tell_hearer(&emitter, &air, &hearer, &mut then)?;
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
            self.tell_hearer(&emitter, &air, &node, &mut then)?;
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
        let hearers: Vec<String> = hearers.map(|(_, node, _)| node.clone()).collect();
        let key = emitter.to_string();
        let air = self.signals.air.get(&key).cloned();
        let air = air.ok_or_else(|| LawsError::why("sends nothing that could end").at(emitter))?;
        let nothing = air.silenced();
        let sender = (key.clone(), air.carrier.clone());
        if air.pulse_ms.is_none() {
            self.signals.note_sender(&sender, then.at_ms, Some(air));
        }
        for hearer in hearers {
            self.tell_hearer(emitter, &nothing, &hearer, then)?;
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

    /// Every key in [`super::Signals::heard`] of which one end is a node of this island.
    fn told_here(&self, island: &Island) -> BTreeSet<Told> {
        let mut out = BTreeSet::new();
        for name in &island.nodes {
            for emitter in self.signals.sent_from(Some(name)) {
                out.extend(self.signals.told(emitter).cloned());
            }
            let node = self.places.nodes.get(name);
            for carrier in node.into_iter().flat_map(|n| n.gets.keys()) {
                let all = self.signals.lasting(carrier);
                let all = all.map(|emitter| (emitter.clone(), name.clone(), carrier.clone()));
                out.extend(all.filter(|told| self.signals.heard.contains_key(told)));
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
        for (emitter, hearer, _) in self.told_here(isl) {
            if let Some(air) = self.signals.air.get(&emitter).cloned() {
                self.judge(&emitter, &air, &hearer, then)?;
            }
        }
        for (sender, air) in self.signals.ended(then.at_ms) {
            for hearer in self.signals.told_at(&sender, then.at_ms) {
                if isl.nodes.contains(&hearer) || isl.nodes.contains(&air.from) {
                    self.tell_hearer(&sender.0, &air, &hearer, then)?;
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
        } else if self.signals.heard.get(&told).is_some_and(same) {
            return Ok(());
        }
        self.tell_hearer(emitter, air, hearer, then)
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
    fn tell_hearer(
        &mut self,
        emitter: &str,
        air: &Air,
        hearer: &str,
        then: &mut Then,
    ) -> Result<()> {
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
            self.signals.heard.get(&told).cloned()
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
mod tests;
