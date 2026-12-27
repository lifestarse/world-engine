//! Who sends is asked what it sends, and who hears is told (`resend`, `hush`, `again`, lines 1436-1466, `shout`, `tell`, lines 1739-1763, and the
//! end of `bind`, lines 714-717 of kernel.py).
use super::super::bind::{Binding, Pulse};
use super::super::save_signals::still_sends;
use super::super::step::eval::{flags, Point, Rest};
use super::super::step::sends::{differs, sent, unpaid};
use super::super::step::Pulsed;
use super::super::world::World;
use super::super::Ms;
use super::{silent, Air, Arrival, Due, Felt, Heard, Path, Wave};
use crate::error::{LawsError, Result};
use std::collections::BTreeSet;
use std::sync::Arc;

/// What a running row sends at an instant.
struct Now {
    emitter: String,
    carrier: String,
    from: String,
    sent: Vec<f64>,
}

impl World {
    /// After a step of an island was taken, after an input and after an arrival there: every running row of it that sends is asked what it sends
    /// at the instant at which the island stands (`resend`), then what moved is told anew (`again`).
    ///
    /// * A row that is not on sends zeros. So does one whose value cannot be worked out; the gap of the step evaluation is kept, once.
    /// * A row whose energy comes out of a store that is nearly empty still sends what the book says, with the gap `unpaid`.
    /// * v is told if nothing was told yet and one value is not 0, or if for one value |v - L| > step x max(|v|, |L|, 0.1 x peak) with L what was
    ///   told last, or if v became 0 or stopped being 0. Then [`super::Air`] holds it, the peak grows to it, or is 0 again if all values are 0.
    /// * `again`: for each lasting signal that is not silent and each hearer of it, if the sender or the hearer is a node of this island: the
    ///   [`super::Path`] is made anew, and if it [`super::Path::is_other_than`] the one in [`super::Heard`], this hearer is told.
    pub(in crate::run) fn ask_senders(&mut self, island: usize) -> Result<()> {
        let binding = Arc::clone(&self.binding);
        let at_ms = self.pace(island)?.at_ms;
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
                self.tell(&now.emitter, &hearer, at_ms)?;
            }
        }
        for (emitter, hearer) in self.moved(&binding, island)? {
            self.tell(&emitter, &hearer, at_ms)?;
        }
        Ok(())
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
                self.tell(&emitter, &hearer, at_ms)?;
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
    /// 3. [`World::ask_senders`] for every island. So a signal starts at the instant at which its sender is placed. (In the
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
        for (emitter, node) in new {
            self.tell(&emitter, &node, self.now_ms)?;
        }

        (0..binding.islands.len()).try_for_each(|island| self.ask_senders(island))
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
        if let Some(air) = self.signals.air.get_mut(emitter) {
            air.sent.fill(0.0);
        }
        for hearer in hearers {
            self.tell(emitter, &hearer, self.now_ms)?;
        }
        self.signals.air.remove(emitter);
        Ok(())
    }

    /// The nodes that hear a carrier, but not the sender.
    fn hearers(&self, carrier: &str, from: &str) -> Vec<String> {
        let nodes = self.places.nodes.values();
        let hear = nodes.filter(|n| n.gets.contains_key(carrier) && n.name != from);
        hear.map(|n| n.name.clone()).collect()
    }

    /// What the running rows of an island send at the instant at which it stands.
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
            for (i, send) in law.sends.iter().enumerate() {
                let sent = sent(&point, law, send, &here, &mut stack).unwrap_or_else(|rest| {
                    if let Rest::Gap(gap) = rest {
                        gaps.push(gap);
                    }
                    vec![0.0; send.with.len()]
                });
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

    /// The emitters and hearers between which the path has changed because of what happened in this island.
    fn moved(&self, binding: &Binding, island: usize) -> Result<Vec<(String, String)>> {
        let mut out = Vec::new();
        let Some(isl) = binding.islands.get(island) else {
            return Ok(out);
        };
        let here = |node: &str| isl.nodes.binary_search_by(|n| n.as_str().cmp(node)).is_ok();
        for ((emitter, hearer), heard) in &self.signals.heard {
            let air = self.signals.air.get(emitter);
            let Some(air) = air.filter(|a| here(&a.from) || here(hearer)) else {
                continue;
            };
            let wave = wave(binding, &air.carrier)?;
            let path = Path::between(&self.places, &self.stores, wave, &air.from, hearer);
            let other = match (&path, &heard.path) {
                (Ok(path), Some(old)) => path.is_other_than(old, wave.step),
                (Err(_), None) => false,
                (Ok(_), None) | (Err(_), Some(_)) => true,
            };
            if other {
                out.push((emitter.clone(), hearer.clone()));
            }
        }
        Ok(out)
    }

    /// Tells one hearer what an emitter sends, from `at_ms` on (`tell`).
    ///
    /// * What comes ([`super::Felt::Comes`], not `faint`) arrives after its delay, at least 1 ms, and never before the ms after now.
    /// * What does not come, is `faint` or felt as nothing but zeros, cannot be told, or has no path: a hearer who was told more than nothing is told zeros. So he is when the
    ///   sender falls silent, whatever the carrier makes of nothing. They take as long as the signal would, else as long as it took the last time.
    ///   Anybody else is told nothing.
    /// * A gap is told in each case, once for each `at` and `sort`; but not of silence, in which there is nothing that could be missing.
    /// * News of a lasting signal overtakes what is older: arrivals of the same emitter at the same hearer that would come at the same ms
    ///   or later are taken off the way. (In the prototype the older news comes last and stays.)
    fn tell(&mut self, emitter: &str, hearer: &str, at_ms: Ms) -> Result<()> {
        let binding = Arc::clone(&self.binding);
        let Some(air) = self.signals.air.get(emitter) else {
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
        let path = Path::between(&self.places, &self.stores, wave, &air.from, hearer);
        let path = path.map_err(|gap| gaps.push(gap)).ok();
        match path.as_ref().map(|p| wave.feel(&self.book, &air.sent, p)) {
            Some(Felt::Comes {
                delay_ms,
                values,
                faint,
                gaps: missing,
            }) => {
                delay = Some(delay_ms);
                felt = (!faint && !silent_now && !silent(&values)).then_some(values);
                gaps.extend(missing);
            }
            Some(Felt::Unknown(gap)) => gaps.push(gap),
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

/// Must a row that told `last` tell this?
fn is_news(last: &Air, sent: &[f64], step: f64) -> bool {
    let mut each = sent.iter().zip(&last.sent).zip(&last.peak);
    each.any(|((x, l), peak)| (*x == 0.0) != (*l == 0.0) || differs(*x, *l, *peak, step))
}

fn wave<'a>(binding: &'a Binding, carrier: &str) -> Result<&'a Wave> {
    let wave = binding.waves.get(carrier);
    wave.ok_or_else(|| LawsError::why(format!("{carrier} is no carrier with a speed")))
}
