//! What was told at one instant counts once: what it was before the instant, and what it is at its end. A state that lasted no time is told to nobody.
//!
//! At one ms the same row may be asked, and the same hearer told, more than once: two things are placed, a hand sets twice, a step ends where
//! something arrives. Between two of these the world stands in a state that lasts no time. News of it could be faster than the news that takes its
//! place, or could have overtaken older news that was right. So the first telling at an instant notes what was told **before** it ([`SenderBefore`],
//! [`HearerBefore`]), and every further one at the same instant takes the earlier ones back and is judged against that. So what is on
//! its way does not hang on the order in which inputs of one ms come.
//!
//! The notes are saved, for a world may be opened between two inputs of one ms. They are forgotten when time goes on ([`Signals::forget_before`]).
//! A pulse is an event and no state: it is never taken back.
use super::super::Ms;
use super::{Air, Arrival, Due, Heard, Signals};
use crate::error::{LawsError, Result};
use std::collections::BTreeMap;

/// An emitter of a lasting signal, and its carrier. (Under another book the same emitter may send another carrier.)
pub(in crate::run) type Sender = (String, String);
/// An emitter of a lasting signal, a node that hears it, and the carrier.
pub(in crate::run) type Told = (String, String, String);

/// What an emitter had told before the instant at which it told something else.
#[derive(Clone, Debug, PartialEq)]
pub struct SenderBefore {
    /// That instant.
    pub at_ms: Ms,
    /// None: it was not there.
    pub air: Option<Air>,
}

/// What a hearer had been told of a lasting signal before the instant at which it was told anew, and what this did to the signals on their way.
#[derive(Clone, Debug, PartialEq)]
pub struct HearerBefore {
    /// That instant.
    pub at_ms: Ms,
    /// None: nothing.
    pub heard: Option<Heard>,
    /// When the news of this instant arrives. None: none was sent.
    pub due_ms: Option<Ms>,
    /// Older news that it overtook, and what would be felt of it.
    pub overtaken: Vec<(Due, Vec<f64>)>,
}

/// Where the number of a signal is in use.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::run) struct Numbered {
    pub(super) due: Due,
    /// The emitter, if the signal was overtaken and is kept in [`HearerBefore::overtaken`]. None: it is on its way.
    pub(super) overtaken: Option<String>,
}

fn same_bits(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
}

/// Senders.
impl Signals {
    /// What an emitter had told before `at_ms`, if it told something else at that instant.
    pub(super) fn sender_before(&self, sender: &Sender, at_ms: Ms) -> Option<&SenderBefore> {
        let before = self.senders_before.get(sender);
        before.filter(|b| b.at_ms == at_ms)
    }

    /// Notes what an emitter had told before `at_ms`. A note of the same instant stays.
    pub(super) fn note_sender(&mut self, sender: &Sender, at_ms: Ms, air: Option<Air>) {
        if self.sender_before(sender, at_ms).is_none() {
            let before = SenderBefore { at_ms, air };
            self.senders_before.insert(sender.clone(), before);
            self.list_ended(sender);
        }
    }

    pub(super) fn forget_sender(&mut self, sender: &Sender) {
        self.senders_before.remove(sender);
        self.list_ended(sender);
    }

    /// Keeps [`super::Lists::ended`] right for one emitter, after what it tells or what it had told was written.
    pub(super) fn list_ended(&mut self, sender: &Sender) {
        let before = self.senders_before.get(sender);
        if before.is_some_and(|b| b.is_over(sender, &self.air)) {
            self.lists.ended.insert_new(sender.clone(), ());
        } else {
            self.lists.ended.remove(sender);
        }
    }

    /// The emitters that fell silent or went at `at_ms`, with what they send now: nothing.
    pub(super) fn ended(&self, at_ms: Ms) -> Vec<(Sender, Air)> {
        let its = self.lists.ended.keys().filter_map(|sender| {
            let air = self.sender_before(sender, at_ms)?.air.as_ref()?;
            Some((sender.clone(), air.silenced()))
        });
        its.collect()
    }
}

/// Hearers.
impl Signals {
    /// What a hearer had been told before `at_ms`, if it was told anew at that instant.
    pub(super) fn hearer_before(&self, told: &Told, at_ms: Ms) -> Option<&HearerBefore> {
        let before = self.hearers_before.get(told);
        before.filter(|b| b.at_ms == at_ms)
    }

    /// Who was told anew of an emitter at `at_ms`, sorted.
    pub(super) fn told_at(&self, (emitter, carrier): &Sender, at_ms: Ms) -> Vec<String> {
        let first = (emitter.clone(), String::new(), String::new());
        let its = self.hearers_before.range(first..);
        let its = its.take_while(|((of, ..), _)| of == emitter);
        its.filter(|((_, _, by), b)| by == carrier && b.at_ms == at_ms)
            .map(|((_, hearer, _), _)| hearer.clone())
            .collect()
    }

    /// A hearer is told at `at_ms`: from now on `heard` is what it was told last, and `news` (when it comes, and what is felt then) goes on its way.
    /// `before` is what it had been told before this instant. What was told at this instant already is taken back first; if that was the same, it
    /// stays as it is.
    ///
    /// News overtakes what is older: arrivals of the same emitter at the same hearer that would come at the same ms or later are taken off the way.
    pub(super) fn say(
        &mut self,
        told: &Told,
        at_ms: Ms,
        before: Option<Heard>,
        heard: Option<Heard>,
        news: Option<(Ms, Vec<f64>)>,
    ) -> Result<()> {
        let no_news = news.is_none() && before.is_none() && heard.is_none();
        self.set_heard(told, heard);
        if let (Some((due_ms, felt)), Some(b)) = (&news, self.hearer_before(told, at_ms)) {
            let sent = b.due_ms.filter(|ms| ms == due_ms);
            let sent = sent.and_then(|ms| self.sent(told, ms));
            let sent = sent.and_then(|due| self.way.get(&due));
            if sent.is_some_and(|a| same_bits(&a.felt, felt)) {
                return Ok(());
            }
        }
        self.unsend(told, at_ms);
        let mut now = HearerBefore {
            at_ms,
            heard: before,
            due_ms: None,
            overtaken: Vec::new(),
        };
        if let Some((due_ms, felt)) = news {
            now.overtaken = self.overtake(told, due_ms);
            now.due_ms = Some(due_ms);
            self.send(told, due_ms, false, felt)?;
        }
        if !no_news {
            self.note_hearer(told, now);
        }
        Ok(())
    }

    /// Takes back all that a hearer was told at `at_ms`.
    pub(super) fn take_back(&mut self, told: &Told, at_ms: Ms) {
        if let Some(before) = self.unsend(told, at_ms) {
            self.set_heard(told, before.heard);
        }
    }

    fn set_heard(&mut self, (emitter, hearer, _): &Told, heard: Option<Heard>) {
        let pair = (emitter.clone(), hearer.clone());
        match heard {
            Some(heard) => self.heard.insert(pair, heard),
            None => drop(self.heard.remove(&pair)),
        }
    }

    /// Sends something on its way. `pulse`: it does not last.
    pub(super) fn send(
        &mut self,
        (emitter, hearer, carrier): &Told,
        at_ms: Ms,
        pulse: bool,
        felt: Vec<f64>,
    ) -> Result<()> {
        let number = self.next;
        let Some(next) = number.checked_add(1) else {
            return Err(LawsError::why("the world has had too many signals"));
        };
        self.next = next;
        let due = Due {
            at_ms,
            node: hearer.clone(),
            carrier: carrier.clone(),
            number,
        };
        let arrival = Arrival {
            emitter: emitter.clone(),
            pulse,
            felt,
        };
        self.put_way(due, arrival);
        Ok(())
    }

    /// Takes older news of a lasting signal off the way, if it would not come before `from_ms`, and gives it.
    fn overtake(&mut self, told: &Told, from_ms: Ms) -> Vec<(Due, Vec<f64>)> {
        let mut out = Vec::new();
        for due in self.news(told, from_ms) {
            // What this name sent by another carrier, before the book was another one, is not found by this key and stays.
            if let Some(felt) = self.way.get(&due).map(|a| a.felt.clone()) {
                self.drop_way(&due);
                out.push((due, felt));
            }
        }
        out
    }

    /// The news of a lasting signal that comes to a hearer at just this ms.
    fn sent(&self, told: &Told, at_ms: Ms) -> Option<Due> {
        let mut news = self.news(told, at_ms).into_iter();
        news.find(|due| due.at_ms == at_ms && self.way.contains_key(due))
    }

    /// Takes the news that was sent at `at_ms` off the way, puts back what it overtook, and gives the note of it, which is forgotten.
    fn unsend(&mut self, told: &Told, at_ms: Ms) -> Option<HearerBefore> {
        let before = self.hearer_before(told, at_ms)?.clone();
        self.forget_hearer(told);
        let sent = before.due_ms.and_then(|ms| self.sent(told, ms));
        if let Some(due) = sent {
            self.drop_way(&due);
            for (due, felt) in &before.overtaken {
                let arrival = Arrival {
                    emitter: told.0.clone(),
                    pulse: false,
                    felt: felt.clone(),
                };
                self.put_way(due.clone(), arrival);
            }
            self.close_up(due.number);
        }
        Some(before)
    }

    /// The number of a signal that was taken back is free. All later ones move up by one, so the numbers are those of a world in which it was never
    /// sent. Every later one was sent since that instant.
    fn close_up(&mut self, free: u64) {
        let later = self.lists.numbers.range(free..);
        let later: Vec<(u64, Numbered)> = later.map(|(n, at)| (*n, at.clone())).collect();
        for (number, at) in later {
            let due = Due {
                number: number - 1,
                ..at.due.clone()
            };
            if let Some(emitter) = at.overtaken {
                let told = (emitter.clone(), due.node.clone(), due.carrier.clone());
                self.hearers_before.change(&told, |b| {
                    for (old, _) in b.overtaken.iter_mut().filter(|(old, _)| *old == at.due) {
                        *old = due.clone();
                    }
                });
                self.lists.numbers.remove(&number);
                let overtaken = Some(emitter);
                let at = Numbered { due, overtaken };
                self.lists.numbers.insert(number - 1, at);
            } else if let Some(arrival) = self.way.get(&at.due).cloned() {
                self.drop_way(&at.due);
                self.put_way(due, arrival);
            }
        }
        self.next -= 1;
    }

    fn note_hearer(&mut self, told: &Told, before: HearerBefore) {
        self.forget_hearer(told);
        for (due, _) in &before.overtaken {
            let at = Numbered {
                due: due.clone(),
                overtaken: Some(told.0.clone()),
            };
            self.lists.numbers.insert(due.number, at);
        }
        self.hearers_before.insert(told.clone(), before);
    }

    fn forget_hearer(&mut self, told: &Told) {
        let before = self.hearers_before.get(told);
        for (due, _) in before.into_iter().flat_map(|b| &b.overtaken) {
            self.lists.numbers.remove(&due.number);
        }
        self.hearers_before.remove(told);
    }
}

impl Signals {
    /// Time has come to `now_ms`: what was told at an earlier instant has lasted, and is not taken back any more.
    pub(in crate::run) fn forget_before(&mut self, now_ms: Ms) {
        let old = self.senders_before.iter();
        let old = old.filter(|(_, b)| b.at_ms < now_ms).map(|(s, _)| s);
        for sender in old.cloned().collect::<Vec<Sender>>() {
            self.forget_sender(&sender);
        }
        let old = self.hearers_before.iter();
        let old = old.filter(|(_, b)| b.at_ms < now_ms).map(|(t, _)| t);
        for told in old.cloned().collect::<Vec<Told>>() {
            self.forget_hearer(&told);
        }
    }
}

impl SenderBefore {
    /// Did the emitter sound before, and is it silent or gone now?
    pub(super) fn is_over(&self, (emitter, carrier): &Sender, air: &BTreeMap<String, Air>) -> bool {
        let sounds = |a: &Air| a.pulse_ms.is_none() && a.carrier == *carrier && !a.is_silent();
        self.air.as_ref().is_some_and(sounds) && !air.get(emitter).is_some_and(sounds)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::place::Places;
    use super::super::Lists;
    use super::*;

    fn check(s: &Signals) {
        let places = Places::default();
        let (senders, hearers) = (&s.senders_before, &s.hearers_before);
        assert_eq!(
            s.lists,
            Lists::of(&places, &s.air, &s.way, senders, hearers)
        );
    }

    /// When each signal comes, its number, and what is felt.
    fn way(s: &Signals) -> Vec<(Ms, u64, f64)> {
        let its = s.way.iter();
        its.map(|(due, a)| (due.at_ms, due.number, a.felt[0]))
            .collect()
    }

    #[test]
    fn news_that_was_overtaken_comes_back_with_the_number_that_it_would_have() {
        let told = |who: &str| ("l1@x.n!0".to_string(), who.to_string(), "hum".to_string());
        let (one, two) = (told("x.o"), told("x.p"));
        let heard = |delay_ms| Heard {
            path: None,
            loud: true,
            delay_ms,
        };
        let mut s = Signals::default();
        let say = |s: &mut Signals, to: &Told, at_ms, before, due_ms, felt| {
            let (heard, news) = (Some(heard(due_ms - at_ms)), Some((due_ms, vec![felt])));
            s.say(to, at_ms, before, heard, news).unwrap();
            check(s);
        };
        say(&mut s, &one, 1000, None, 1500, 1.0);
        // An island that is brought to now later sends from an earlier instant.
        say(&mut s, &two, 990, None, 2000, 2.0);
        say(&mut s, &two, 1000, Some(heard(1010)), 1600, 3.0);
        assert_eq!(way(&s), [(1500, 0, 1.0), (1600, 2, 3.0)]);
        // The same once more changes nothing.
        let before = s.clone();
        say(&mut s, &two, 1000, Some(heard(1010)), 1600, 3.0);
        assert_eq!(s, before);

        s.take_back(&one, 1000);
        check(&s);
        assert_eq!((way(&s), s.next), (vec![(1600, 1, 3.0)], 2));
        s.take_back(&two, 1000);
        check(&s);
        assert_eq!((way(&s), s.next), (vec![(2000, 0, 2.0)], 1));
        assert_eq!(s.heard.values().collect::<Vec<_>>(), [&heard(1010)]);
        assert!(s.hearers_before.is_empty());
    }
}
