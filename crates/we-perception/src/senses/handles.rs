//! Per-observer handles (ARCHITECTURE.md 9.2): an observer refers to what it perceives by small
//! numbers it allocated itself, stable while it keeps track of the entity. A handle is never derived
//! from a world id; handles are never reused within one book.

use serde::{Deserialize, Serialize};
use we_contracts::control::{EntityRef, Handle};
use we_contracts::perception::PerceptSource;
use we_core::id::ActorId;

/// One tracked entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandleEntry {
    pub src: PerceptSource,
    pub handle: Handle,
    /// Tick it was last perceived.
    pub last: u64,
}

/// What kind of reference a source makes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    /// A person or beast: Known when its name is known, else Stranger.
    Being,
    Thing,
    Place,
}

/// The handle book of one observer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandleBook {
    pub owner: ActorId,
    /// Next handle number (starts at 1).
    pub next: u32,
    /// Sorted by source.
    pub entries: Vec<HandleEntry>,
}

impl HandleBook {
    pub fn new(owner: ActorId) -> HandleBook {
        HandleBook { owner, next: 1, entries: Vec::new() }
    }
    fn pos(&self, src: &PerceptSource) -> Result<usize, usize> {
        self.entries.binary_search_by(|e| e.src.cmp(src))
    }
    /// The handle of a perceived source (allocated on first sight), refreshed to `tick`.
    pub fn handle(&mut self, src: PerceptSource, tick: u64) -> Handle {
        match self.pos(&src) {
            Ok(i) => {
                self.entries[i].last = self.entries[i].last.max(tick);
                self.entries[i].handle
            }
            Err(i) => {
                let h = Handle(self.next);
                self.next = self.next.saturating_add(1);
                self.entries.insert(i, HandleEntry { src, handle: h, last: tick });
                h
            }
        }
    }
    /// The handle if already tracked.
    pub fn peek(&self, src: &PerceptSource) -> Option<Handle> {
        self.pos(src).ok().map(|i| self.entries[i].handle)
    }
    /// The observer's reference to a source.
    pub fn entity_ref(&mut self, src: PerceptSource, kind: RefKind, name_known: bool, tick: u64) -> EntityRef {
        if src == PerceptSource::Actor(self.owner) {
            return EntityRef::Me;
        }
        let h = self.handle(src, tick);
        match kind {
            RefKind::Being if name_known => EntityRef::Known(h),
            RefKind::Being => EntityRef::Stranger(h),
            RefKind::Thing => EntityRef::Thing(h),
            RefKind::Place => EntityRef::Place(h),
        }
    }
    /// Engine side: the source behind a handle (to compile an intent). Never shown to the observer.
    pub fn resolve(&self, h: Handle) -> Option<PerceptSource> {
        self.entries.iter().find(|e| e.handle == h).map(|e| e.src)
    }
    /// Stop tracking entities not perceived since `before`; their handles are retired, not reused.
    pub fn release_older_than(&mut self, before: u64) -> usize {
        let n = self.entries.len();
        self.entries.retain(|e| e.last >= before);
        n - self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::PersonId;

    #[test]
    fn handles_are_personal_and_stable() {
        let me = ActorId::Person(PersonId(1));
        let a = PerceptSource::Actor(ActorId::Person(PersonId(0xdead_beef)));
        let b = PerceptSource::Actor(ActorId::Person(PersonId(7)));
        let mut book = HandleBook::new(me);
        let ha = book.handle(a, 1);
        let hb = book.handle(b, 1);
        assert_eq!((ha, hb), (Handle(1), Handle(2)));
        assert_eq!(book.handle(a, 2), ha);
        assert_eq!(book.entity_ref(PerceptSource::Actor(me), RefKind::Being, true, 2), EntityRef::Me);
        assert_eq!(book.entity_ref(b, RefKind::Being, true, 2), EntityRef::Known(hb));
        assert_eq!(book.resolve(ha), Some(a));
        assert_eq!(book.release_older_than(2), 0);
        assert_eq!(book.release_older_than(3), 2);
        assert_eq!(book.handle(a, 3), Handle(3), "retired handles are not reused");
        let mut other = HandleBook::new(ActorId::Person(PersonId(2)));
        assert_eq!(other.handle(b, 1), Handle(1), "each observer numbers on its own");
    }
}
