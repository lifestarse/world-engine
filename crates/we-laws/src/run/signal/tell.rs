//! Who sends is asked what it sends, and who hears is told (`resend`, `hush`, `again`, lines 1436-1466, `shout`, `tell`, lines 1739-1763, and the
//! end of `bind`, lines 714-717 of kernel.py).
use super::super::bind::{Binding, Island, Pulse};
use super::super::kept::Undo;
use super::super::save_signals::still_sends;
use super::super::step::eval::{flags, rates, Point, Rest};
use super::super::step::sends::{differs, sent, stride, unpaid};
use super::super::step::{advance, Pulsed};
use super::super::store::{SlotId, Sort};
use super::super::world::{GapNote, World};
use super::super::Ms;
use super::{silent, Air, Arrival, Due, Felt, Heard, Path, Wave};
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
            let last = self.signals.air.get(&now.emitter);
            let mut peak = match last {
                Some(last) if !is_news(last, &now.sent, step) => continue,
                None if silent(&now.sent) => continue,
                Some(last) => last.peak.clone(),
                None => vec![0.0; now.sent.len()],
            };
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
            self.signals.air.insert(now.emitter.clone(), air);
            for hearer in hearers {
                self.tell(&now.emitter, &hearer, &mut then)?;
            }
        }
        for (emitter, hearer) in self.moved(&binding, island, &mut then)? {
            self.tell(&emitter, &hearer, &mut then)?;
        }
        let outrun = self.measure(&binding, island, &mut then)?;
        self.recall(&outrun, at_ms)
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
        self.now_ms = at_ms;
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
            self.signals.air.insert(emitter.clone(), air);
            for hearer in self.hearers(&row.carrier, &law.site.a) {
                self.tell(&emitter, &hearer, &mut then)?;
            }
        }
        Ok(())
    }

    /// After all laws were bound anew, when all islands stand at now. `before` holds the pairs of node and carrier that heard until then, taken
    /// from `gets` of the nodes before [`World::bind`] was called, which makes new hearers. `bind` itself tells nobody anything.
    ///
    /// 1. A lasting emitter that no law in the binding sends any more is heard to stop, and is forgotten together with its rows in `heard`; a pulse of
    ///    such a law is forgotten (`hush`). A law that is still there but sends another carrier, from another node, or a pulse instead of what
    ///    lasts, does not send it any more ([`super::super::save_signals::still_sends`]).
    /// 2. Whoever hears a carrier now and did not before is told every lasting signal of it that is not silent (lines 714-717).
    /// 3. [`World::ask_senders`] for every island, which also works out all strides anew. So a signal starts at the instant at which its sender is placed. (In the
    ///    prototype it starts at the end of the first step of the sender.)
    pub(in crate::run) fn bound_anew(&mut self, before: &BTreeSet<(String, String)>) -> Result<()> {
        let binding = Arc::clone(&self.binding);
        let air = self.signals.air.iter();
        let gone = air.filter(|(emitter, air)| !still_sends(&binding, emitter, air));
        let gone: Vec<String> = gone.map(|(emitter, _)| emitter.clone()).collect();
        for emitter in gone {
            self.hush(&emitter)?;
        }

        let mut new = Vec::new();
        for (node, carrier) in self.ears().difference(before) {
            let air = self.signals.air.iter();
            let lasting = air.filter(|(_, a)| a.pulse_ms.is_none() && !a.is_silent());
            let there = lasting.filter(|(_, a)| a.carrier == *carrier && a.from != *node);
            new.extend(there.map(|(emitter, _)| (emitter.clone(), node.clone())));
        }
        let mut then = Then::at(self.now_ms);
        for (emitter, node) in new {
            self.tell(&emitter, &node, &mut then)?;
        }

        self.signals.strides.clear();
        let all = self.all_islands();
        all.into_iter().try_for_each(|i| self.ask_senders(i))
    }

    /// Every node with every carrier that it hears.
    pub(in crate::run) fn ears(&self) -> BTreeSet<(String, String)> {
        let nodes = self.places.nodes.values();
        nodes
            .flat_map(|n| n.gets.keys().map(move |id| (n.name.clone(), id.clone())))
            .collect()
    }

    /// Who has gone or no longer sends is heard to stop.
    fn hush(&mut self, emitter: &str) -> Result<()> {
        let heard = self.signals.heard.keys();
        let hearers = heard.filter(|(of, _)| of == emitter);
        let hearers: Vec<String> = hearers.map(|(_, node)| node.clone()).collect();
        let key = emitter.to_string();
        let silenced = self.signals.air.change(&key, |air| air.sent.fill(0.0));
        silenced.ok_or_else(|| LawsError::why("sends nothing that could end").at(emitter))?;
        let mut then = Then::at(self.now_ms);
        for hearer in hearers {
            self.tell(emitter, &hearer, &mut then)?;
        }
        self.signals.air.remove(&key);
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

    /// The emitters and hearers between which the path has changed because of what happened in this island.
    fn moved(
        &mut self,
        binding: &Binding,
        island: usize,
        then: &mut Then,
    ) -> Result<Vec<(String, String)>> {
        let mut out = Vec::new();
        let Some(isl) = binding.islands.get(island) else {
            return Ok(out);
        };
        let here = |node: &str| isl.nodes.binary_search_by(|n| n.as_str().cmp(node)).is_ok();
        // To work a path out steps islands to and fro in the world itself, so what is heard here is taken aside.
        let mut all = Vec::new();
        for ((emitter, hearer), heard) in &self.signals.heard {
            let air = self.signals.air.get(emitter);
            if let Some(air) = air.filter(|a| here(&a.from) || here(hearer)) {
                let ends = (air.carrier.clone(), air.from.clone());
                all.push((emitter.clone(), hearer.clone(), ends, heard.path.clone()));
            }
        }
        for (emitter, hearer, (carrier, from), old) in all {
            let wave = wave(binding, &carrier)?;
            let path = self.path(then, wave, &from, &hearer)?;
            let other = match (&path, &old) {
                (Ok(path), Some(old)) => path.is_other_than(old, wave.step),
                (Err(_), None) => false,
                (Ok(_), None) | (Err(_), Some(_)) => true,
            };
            if other {
                out.push((emitter, hearer));
            }
        }
        Ok(out)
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
    fn tell(&mut self, emitter: &str, hearer: &str, then: &mut Then) -> Result<()> {
        let at_ms = then.at_ms;
        let binding = Arc::clone(&self.binding);
        let Some(air) = self.signals.air.get(emitter).cloned() else {
            return Err(LawsError::why("sends nothing that could be told").at(emitter));
        };
        let wave = wave(&binding, &air.carrier)?;
        let (carrier, pulse) = (air.carrier.clone(), air.pulse_ms.is_some());
        let silent_now = air.is_silent();
        let key = (emitter.to_string(), hearer.to_string());
        let was = self.signals.heard.get(&key).filter(|_| !pulse);
        let (was_loud, was_delay) = was.map_or((false, 0), |h| (h.loud, h.delay_ms));
        if silent_now && !was_loud {
            if !pulse {
                self.signals.heard.remove(&key);
            }
            return Ok(());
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
        if !pulse {
            if silent_now {
                self.signals.heard.remove(&key);
            } else {
                let loud = comes.as_deref().is_some_and(|xs| !silent(xs));
                let heard = Heard {
                    path,
                    loud,
                    delay_ms,
                };
                self.signals.heard.insert(key, heard);
            }
        }
        let Some(felt) = comes else {
            return Ok(());
        };
        let first = self.now_ms.saturating_add(1);
        let due_ms = at_ms.saturating_add(delay_ms.max(1)).max(first);
        if !pulse {
            self.overtake(emitter, hearer, &carrier, due_ms);
        }
        let number = self.signals.next;
        let Some(next) = number.checked_add(1) else {
            return Err(LawsError::why("the world has had too many signals"));
        };
        self.signals.next = next;
        let due = Due {
            at_ms: due_ms,
            node: hearer.to_string(),
            carrier,
            number,
        };
        let arrival = Arrival {
            emitter: emitter.to_string(),
            pulse,
            felt,
        };
        self.signals.way.insert(due, arrival);
        Ok(())
    }

    /// Takes older news of a lasting signal off the way, if it would not come before `from_ms`.
    fn overtake(&mut self, emitter: &str, hearer: &str, carrier: &str, from_ms: Ms) {
        let first = Due {
            at_ms: from_ms,
            node: String::new(),
            carrier: String::new(),
            number: 0,
        };
        let later = self.signals.way.range(first..);
        let older = later.filter(|(due, a)| {
            !a.pulse && a.emitter == emitter && due.node == hearer && due.carrier == carrier
        });
        let older: Vec<Due> = older.map(|(due, _)| due.clone()).collect();
        for due in older {
            self.signals.way.remove(&due);
        }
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
    use super::*;
    use crate::quantity::Quantity;
    use crate::{check, Sources};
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
}
