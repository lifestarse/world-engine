//! Who sends is asked what it sends, and who hears is told (`resend`, `hush`, `again`, lines 1436-1466, `shout`, `tell`, lines 1739-1763, and the
//! end of `bind`, lines 714-717 of kernel.py).
use super::super::step::Pulsed;
use super::super::world::World;
use crate::error::Result;
use std::collections::BTreeSet;

impl World {
    /// After a step of an island was taken, after an input and after an arrival there: every running row of it that sends is asked what it sends
    /// at the instant at which the island stands (`resend`), then what moved is told anew (`again`).
    ///
    /// * A row that is not on sends zeros. So does one whose value cannot be worked out; the gap of the step evaluation is kept, once.
    /// * v is told if nothing was told yet and one value is not 0, or if for one value |v - L| > step x max(|v|, |L|, 0.1 x peak) with L what was
    ///   told last, or if v became 0 or stopped being 0. Then [`super::Air`] holds it, the peak grows to it, or is 0 again if all values are 0.
    /// * `again`: for each lasting signal that is not silent and each hearer of it, if the sender or the hearer is a node of this island: the
    ///   [`super::Path`] is made anew, and if it [`super::Path::is_other_than`] the one in [`super::Heard`], this hearer is told.
    pub(in crate::run) fn ask_senders(&mut self, island: usize) -> Result<()> {
        let _ = island;
        todo!("task: core of signals")
    }

    /// The pulses of an event that was taken at `at_ms` (line 1425). Each replaces the pulse in [`super::Signals::air`] of its own emitter, and every node
    /// that hears the carrier is told, but not the sender. One whose values are all 0 is not sent. (The prototype keeps one pulse for each carrier.)
    pub(in crate::run) fn send_pulses(
        &mut self,
        law: usize,
        pulses: Vec<Pulsed>,
        at_ms: super::Ms,
    ) -> Result<()> {
        let _ = (law, pulses, at_ms);
        todo!("task: core of signals")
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
        let _ = before;
        todo!("task: core of signals")
    }

    /// Tells one hearer what an emitter sends, from `at_ms` on (`tell`).
    ///
    /// * What comes ([`super::Felt::Comes`], not `faint`) arrives after its delay, at least 1 ms.
    /// * What does not come, is `faint`, cannot be told, or has no path: a hearer who was told more than nothing is told zeros, after the delay of
    ///   the last time; anybody else is told nothing.
    /// * A gap is told in each case, once for each `at` and `sort`.
    /// * News of a lasting signal overtakes what is older: arrivals of the same emitter at the same hearer that would come at the same ms
    ///   or later are taken off the way. (In the prototype the older news comes last and stays.)
    fn tell(&mut self, emitter: &str, hearer: &str, at_ms: super::Ms) -> Result<()> {
        let _ = (emitter, hearer, at_ms);
        todo!("task: core of signals")
    }
}
