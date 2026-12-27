//! What travels between nodes: `send` and `gets` (lines 1354-1363, 1436-1466 and 1671-1816 of kernel.py).
//!
//! | File | Job | Prototype |
//! |---|---|---|
//! | this one | what is in the air, on its way and heard | `now`, `last`, `peak`, `way`, `heard`, `got` |
//! | [`wave`] | a carrier made ready to run: how long it takes, and what is felt | `feelfn`, `feel` |
//! | [`path`] | from a sender to a hearer: distance, direction, the words that a carrier reads | `extra`, `dist` |
//! | `tell` | who sends is asked, who hears is told, also when somebody moved or came | `resend`, `again`, `hush`, `shout`, `tell` |
//! | `arrive` | the words of the hearer, and the events that a pulse sets off | `arrive`, `sets`, `settle`, `rearm` |
//! | [`seen`] | what is felt at a distance, for who looks at the world from outside | `seen` |
//!
//! **Two sorts.** A running row sends a **lasting** signal. It is told again only when a value has changed by more than `step` of the
//! carrier (counted against the larger of the old and the new value, and at least against 1e-9 of the most it has been). The
//! row of an event or a date sends a **pulse**. It is felt for the one instant at which it arrives, by events alone.
//!
//! **Who goes by.** Nobody who moves and hears a lasting carrier, or sends one, goes more than a quarter of the way to the other in one step (less, if `step` is
//! less than 0.1). At the end of each step he is told anew, or heard anew, from where he is.
//! If the other one has come so near meanwhile that the step he is in could take him more than half of the way that is left (twice what is right now),
//! that step ends at once. So nobody passes a sender unheard ([`super::bind::ways`]).
//!
//! **Silence.** A signal all of whose values are 0 is none. A pulse of it is not sent; a lasting one stops what was heard before.
//!
//! **Arrival.** Never in the ms in which it is sent, always at a whole ms. An island may be brought to the present only later, by an arrival or a hand;
//! what it sent before that arrives in the next ms at the earliest, for time does not go back. At one ms the steps of all islands come first, then what arrives
//! there in the order of [`Due`]. Energy that a signal carries stays in the account `~out.E.under way/<carrier>` until a law takes it out.
//!
//! **Without rooms** everything stands in one open space, so every sender reaches every hearer and what a link lets `pass` is not asked
//! (the prototype gives the share 1 inside one room). Rooms, sends to one receiver, loads and messages come with branch 2: a share goes
//! into [`Path`], a receiver and a load into [`Arrival`].
mod arrive;
pub mod path;
pub mod seen;
mod tell;
pub mod wave;

pub use path::Path;
pub use seen::Seen;
pub use wave::{Felt, Wave};

use super::kept::{Kept, Undo};
use super::place::Node;
use super::store::SlotId;
use super::Ms;
use crate::book::Book;
use crate::error::{LawsError, Result};
use std::collections::BTreeMap;

/// All signals of a world. Everything in it is saved.
///
/// The name of an **emitter** is `<key of the law>!<place among its sends>`: one for each send of a law at a place. Values that are sent stand in
/// the order of [`Wave::sends`], values that are felt in the order of [`Wave::felt`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signals {
    /// The number that the next arrival gets.
    pub next: u64,
    /// By emitter.
    pub air: Kept<String, Air>,
    /// What has been sent and has not arrived yet.
    pub way: Kept<Due, Arrival>,
    /// By emitter of a lasting signal and node that hears its carrier.
    pub heard: Kept<(String, String), Heard>,
    /// By node and carrier, then by emitter: what is felt there now of each lasting signal. One that is felt as nothing has no entry.
    pub got: Kept<(String, String), BTreeMap<String, Vec<f64>>>,
    /// By name of a node that can move and that hears, or is heard, from elsewhere ([`super::bind::ways::Goer`]): how far it may go in one step, m. It is
    /// worked out when its island comes to stand. If somebody comes near by motion, so that it is more than twice what is right, its island is brought
    /// to that instant and it is worked out anew. The others may stand later when the same step is worked out again, after an opening; so it is saved.
    pub strides: Kept<String, f64>,
}

impl Undo for Signals {
    /// The next number, and what is in the air, on its way, heard, felt, and the strides.
    type Mark = (u64, [usize; 5]);
    fn mark(&self) -> (u64, [usize; 5]) {
        let notes = [
            self.air.mark(),
            self.way.mark(),
            self.heard.mark(),
            self.got.mark(),
            self.strides.mark(),
        ];
        (self.next, notes)
    }
    fn back(&mut self, (next, [air, way, heard, got, strides]): (u64, [usize; 5])) {
        self.next = next;
        self.air.back(air);
        self.way.back(way);
        self.heard.back(heard);
        self.got.back(got);
        self.strides.back(strides);
    }
    fn settle(&mut self) {
        self.air.settle();
        self.way.settle();
        self.heard.settle();
        self.got.settle();
        self.strides.settle();
    }
    /// The next number has no note: it is part of the mark.
    fn is_settled(&self) -> bool {
        self.air.is_settled()
            && self.way.is_settled()
            && self.heard.is_settled()
            && self.got.is_settled()
            && self.strides.is_settled()
    }
}

impl Signals {
    /// The words that arrive at a node, made of the lasting signals: their sum in the order of the emitters, or the largest for a carrier whose
    /// strongest counts. 0 if nothing is felt.
    pub(in crate::run) fn words(&self, book: &Book, node: &Node) -> Result<Vec<(SlotId, f64)>> {
        self.words_with(book, node, None)
    }

    /// The same while a pulse is felt there: its carrier, and what is felt of it. It counts as the last of the emitters.
    fn words_with(
        &self,
        book: &Book,
        node: &Node,
        pulse: Option<(&str, &[f64])>,
    ) -> Result<Vec<(SlotId, f64)>> {
        let mut out = Vec::new();
        for (id, slots) in &node.gets {
            let Some(c) = book.carriers.get(id) else {
                let why = format!("hears {id}, which is no carrier in the book");
                return Err(LawsError::why(why).at(&node.name));
            };
            let from = self.got.get(&(node.name.clone(), id.clone()));
            let now = pulse.filter(|(of, _)| of == id).map(|(_, xs)| xs);
            for (i, (name, _, _)) in c.feel.iter().enumerate() {
                let Some(slot) = slots.get(name) else {
                    let why = format!("has no word for {id}.{name}");
                    return Err(LawsError::why(why).at(&node.name));
                };
                let all = from.into_iter().flat_map(BTreeMap::values);
                let all = all.map(Vec::as_slice).chain(now);
                let all = all.filter_map(|xs| xs.get(i).copied());
                let x = if c.joins_max {
                    all.reduce(f64::max).unwrap_or(0.0)
                } else {
                    // Not `sum()`, which starts at -0.0.
                    all.fold(0.0, |sum, x| sum + x)
                };
                out.push((*slot, x));
            }
        }
        Ok(out)
    }
}

/// What an emitter told last.
#[derive(Clone, Debug, PartialEq)]
pub struct Air {
    pub carrier: String,
    /// The node of the letter `a`.
    pub from: String,
    pub sent: Vec<f64>,
    /// The instant of a pulse, which is kept only to be looked at ([`super::World::seen`]). None: a lasting signal.
    pub pulse_ms: Option<Ms>,
    /// The largest size that each value has had since the emitter was silent; zeros for a pulse.
    pub peak: Vec<f64>,
}

impl Air {
    /// Nothing is sent.
    fn is_silent(&self) -> bool {
        silent(&self.sent)
    }
}

/// Are all values 0?
fn silent(values: &[f64]) -> bool {
    values.iter().all(|x| *x == 0.0)
}

/// When and where something arrives. The order of the fields is the order of arrival.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Due {
    pub at_ms: Ms,
    pub node: String,
    pub carrier: String,
    /// [`Signals::next`] when it was sent.
    pub number: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arrival {
    pub emitter: String,
    pub pulse: bool,
    pub felt: Vec<f64>,
}

/// What a hearer was told last of a lasting signal.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    /// None: there was no way to tell where the two stand; a gap says so.
    pub path: Option<Path>,
    /// It is felt, or on its way to be felt, as more than nothing. Only then must its end be told.
    pub loud: bool,
    /// How long it took. The end of a signal that no longer comes through takes as long.
    pub delay_ms: Ms,
}
