//! What happens when a signal arrives (`arrive`, `rearm`, `sets`, `settle`, lines 1764-1816 of kernel.py, without parcels).
use super::super::world::World;
use crate::error::Result;

impl World {
    /// Takes the first arrival off the way and gives the number of the island of its hearer, whose look-ahead is dropped. None: nothing is on the way.
    ///
    /// 1. The island of the hearer is brought exactly to the instant.
    /// 2. A lasting signal: [`super::Signals::got`] of this emitter becomes what arrived, and the words `<node>.gets.<carrier>.<felt>` are worked out from all
    ///    emitters: their sum in the order of the emitters, or the largest for a carrier whose strongest counts.
    /// 3. A pulse: the words are those of the lasting signals and of this pulse together. Then all events that are due happen, one after
    ///    the other (`settle`; what is not an event stops it, and 1000 of them are a gap `endless`). Then the words are again those of the
    ///    lasting signals alone, and every event of the island that is `spent` and whose condition does not hold any more is armed, also for
    ///    this same ms (`rearm`). So two pulses in one ms are two events.
    /// 4. The senders of the island are asked what they send now ([`World::ask_senders`]): with a pulse once while it is felt and once after it.
    pub(in crate::run) fn arrive(&mut self) -> Result<Option<usize>> {
        todo!("task: core of signals")
    }
}
