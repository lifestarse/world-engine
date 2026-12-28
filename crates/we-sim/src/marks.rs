//! Scene-scale marks kept by the world layer \[NEW\]: door states, holds, concealment, lies,
//! signals, texts, forced states and processes not owned by the acts store. These are the stores
//! of the `Effect` variants that have no richer owner reachable from we-sim (ARCHITECTURE.md 8.3:
//! every effect has exactly one writer; for these the writer is `apply_effects` itself).
//!
//! All tables are ordered (BTreeMap/BTreeSet) so snapshots and fingerprints are deterministic.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{ProcessOp, TextOp};
use we_contracts::keys::{ClassId, DoorId, ItemId};
use we_contracts::scales::{DoorState, ForcedCause, GestureKind};
use we_core::id::{ActorId, ProcessId};
use we_core::time::{Instant, Span};
use we_core::units::Permille;

/// How long a forced state lasts when nothing ends it \[NEW\] \[unverified\]: 10 minutes
/// (panic and shock wear off within a scene; unconsciousness is the body's business after that).
pub const FORCED_LIFE_MIN: i64 = 10;
/// How long a signal stays in the log \[NEW\]: 24 h (a gesture is seen when made, the
/// log only lets later readers ask who signalled what).
pub const SIGNAL_LIFE_MIN: i64 = 1440;
/// How long a lie stays in the log \[NEW\]: 30 standard days (enough for the law and for rumours).
pub const LIE_LIFE_MIN: i64 = 30 * 1440;
/// Finished processes are kept this long after their end \[NEW\].
pub const PROCESS_KEEP_MIN: i64 = 1440;

/// One lie told.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LieRow {
    pub speaker: ActorId,
    pub listener: ActorId,
    pub believed: bool,
    pub at: Instant,
}

/// One signal made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignalRow {
    pub from: ActorId,
    pub gesture: GestureKind,
    pub to: Option<ActorId>,
    pub at: Instant,
}

/// Who wrote and who read a text item.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TextMarks {
    pub writers: Vec<(ActorId, Instant)>,
    pub readers: BTreeSet<ActorId>,
}

/// State of a process the acts store does not own.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtProcState {
    Going,
    Interrupted,
    Finished,
}

/// A process reported through `Effect::Process` and not owned by the acts store.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtProcess {
    pub actor: ActorId,
    pub class: ClassId,
    pub started: Instant,
    pub until: Instant,
    pub done: Permille,
    pub state: ExtProcState,
    /// When it stopped (finished or interrupted).
    #[serde(default)]
    pub ended: Option<Instant>,
    #[serde(default)]
    pub why: Option<String>,
}

/// The marks tables.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Marks {
    #[serde(default)]
    pub doors: BTreeMap<DoorId, DoorState>,
    /// (holder, held).
    #[serde(default)]
    pub grabs: BTreeSet<(ActorId, ActorId)>,
    /// (hidden actor, from whom; None = from everyone).
    #[serde(default)]
    pub hidden: BTreeSet<(ActorId, Option<ActorId>)>,
    /// (actor hidden from everyone, observer that found it all the same).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub found: BTreeSet<(ActorId, ActorId)>,
    #[serde(default)]
    pub lies: Vec<LieRow>,
    #[serde(default)]
    pub signals: Vec<SignalRow>,
    #[serde(default)]
    pub texts: BTreeMap<ItemId, TextMarks>,
    #[serde(default)]
    pub forced: BTreeMap<ActorId, (ForcedCause, Instant)>,
    #[serde(default)]
    pub processes: BTreeMap<ProcessId, ExtProcess>,
}

impl Marks {
    /// The overlay state of a door, if an effect set one.
    pub fn door(&self, d: DoorId) -> Option<DoorState> {
        self.doors.get(&d).copied()
    }
    /// Who holds `who` (in holder order). No rule reads this yet: the judge lets a held person leave.
    /// Nothing ends a hold by itself either, and no catalogue verb releases one, so a refusal needs a
    /// way out first (requests/we-world.md, "Review pass 1 of chunk r1-dead-won (C6)").
    pub fn held_by(&self, who: ActorId) -> Vec<ActorId> {
        self.grabs.iter().filter(|(_, t)| *t == who).map(|(h, _)| *h).collect()
    }
    /// Whom `who` holds.
    pub fn holding(&self, who: ActorId) -> Vec<ActorId> {
        self.grabs.iter().filter(|(h, _)| *h == who).map(|(_, t)| *t).collect()
    }
    /// Whether `who` is hidden from `observer`: by a row of his own, or hidden from everyone and not
    /// found by him. No rule reads this yet:
    /// daily observations and the judge treat `who` as seen, and moving away does not end the mark
    /// (requests/we-world.md, "Review pass 1 of chunk r1-dead-won (C6)").
    pub fn hidden_from(&self, who: ActorId, observer: ActorId) -> bool {
        let from_all = self.hidden.contains(&(who, None)) && !self.found.contains(&(who, observer));
        from_all || self.hidden.contains(&(who, Some(observer)))
    }
    /// The forced state of `who` at `now` (it lapses after `FORCED_LIFE_MIN`, except
    /// unconsciousness, which lasts until an effect or the body clears it).
    pub fn forced_of(&self, who: ActorId, now: Instant) -> Option<ForcedCause> {
        let (c, at) = self.forced.get(&who)?;
        (*c == ForcedCause::Unconscious || now.since(*at) < Span::minutes(FORCED_LIFE_MIN)).then_some(*c)
    }
    /// Lies `listener` was told by `speaker` and did not believe.
    pub fn caught_lies(&self, speaker: ActorId, listener: ActorId) -> usize {
        self.lies.iter().filter(|l| l.speaker == speaker && l.listener == listener && !l.believed).count()
    }
    pub fn set_door(&mut self, d: DoorId, s: DoorState) {
        self.doors.insert(d, s);
    }
    pub fn set_grab(&mut self, holder: ActorId, target: ActorId, on: bool) {
        if on {
            self.grabs.insert((holder, target));
        } else {
            self.grabs.remove(&(holder, target));
        }
    }
    /// Hiding from everyone replaces per-observer rows, and whoever had found him has to find him anew;
    /// showing to everyone clears all rows. Of one hidden from everyone, one observer is told apart by a
    /// `found` row: seen by him, still hidden from the others.
    pub fn set_hidden(&mut self, who: ActorId, from: Option<ActorId>, hidden: bool) {
        match (from, hidden) {
            (None, true) => {
                self.hidden.retain(|(w, _)| *w != who);
                self.hidden.insert((who, None));
                self.found.retain(|(w, _)| *w != who);
            }
            (None, false) => {
                self.hidden.retain(|(w, _)| *w != who);
                self.found.retain(|(w, _)| *w != who);
            }
            (Some(o), true) => {
                if self.hidden.contains(&(who, None)) {
                    self.found.remove(&(who, o));
                } else {
                    self.hidden.insert((who, Some(o)));
                }
            }
            (Some(o), false) => {
                self.hidden.remove(&(who, Some(o)));
                if self.hidden.contains(&(who, None)) {
                    self.found.insert((who, o));
                }
            }
        }
    }
    pub fn text(&mut self, who: ActorId, item: ItemId, op: TextOp, at: Instant) {
        let t = self.texts.entry(item).or_default();
        match op {
            TextOp::Write => t.writers.push((who, at)),
            TextOp::Read => {
                t.readers.insert(who);
            }
        }
    }
    /// Applies a process op to an external process; false when the op does not fit (an unknown
    /// id for progress/finish/interrupt, or a start of an id already going).
    pub fn process(&mut self, op: &ProcessOp, at: Instant) -> bool {
        match op {
            ProcessOp::Start { id, actor, class, until } => {
                if self.processes.get(id).is_some_and(|p| p.state == ExtProcState::Going) {
                    return false;
                }
                self.processes.insert(*id, ExtProcess { actor: *actor, class: class.clone(), started: at, until: *until, done: Permille::ZERO, state: ExtProcState::Going, ended: None, why: None });
                true
            }
            ProcessOp::Progress { id, done } => match self.processes.get_mut(id) {
                Some(p) if p.state == ExtProcState::Going => {
                    p.done = (*done).clamp_share().max(p.done);
                    true
                }
                _ => false,
            },
            ProcessOp::Interrupt { id, why } => match self.processes.get_mut(id) {
                Some(p) if p.state == ExtProcState::Going => {
                    p.state = ExtProcState::Interrupted;
                    p.ended = Some(at);
                    p.why = Some(why.as_str().to_string());
                    true
                }
                _ => false,
            },
            ProcessOp::Finish { id } => match self.processes.get_mut(id) {
                Some(p) if p.state == ExtProcState::Going => {
                    p.state = ExtProcState::Finished;
                    p.done = Permille::FULL;
                    p.ended = Some(at);
                    true
                }
                _ => false,
            },
        }
    }
    /// Drops lapsed rows; returns how many went. Called by the daily pipeline.
    pub fn sweep(&mut self, now: Instant) -> usize {
        let before = self.lies.len() + self.signals.len() + self.forced.len() + self.processes.len();
        self.lies.retain(|l| now.since(l.at) < Span::minutes(LIE_LIFE_MIN));
        self.signals.retain(|s| now.since(s.at) < Span::minutes(SIGNAL_LIFE_MIN));
        self.forced.retain(|_, (c, at)| *c == ForcedCause::Unconscious || now.since(*at) < Span::minutes(FORCED_LIFE_MIN));
        self.processes.retain(|_, p| p.ended.is_none_or(|e| now.since(e) < Span::minutes(PROCESS_KEEP_MIN)));
        before - (self.lies.len() + self.signals.len() + self.forced.len() + self.processes.len())
    }
}

#[cfg(test)]
mod hidden_tests {
    use super::*;
    use we_core::id::PersonId;

    /// One observer finds who hides from everyone: he stays hidden from the others.
    #[test]
    fn who_hides_from_everyone_is_found_by_one_observer_at_a_time() {
        let p = |n: u64| ActorId::Person(PersonId(n));
        let (who, b, c) = (p(1), p(2), p(3));
        let mut m = Marks::default();
        m.set_hidden(who, None, true);
        m.set_hidden(who, Some(b), false);
        assert!(!m.hidden_from(who, b) && m.hidden_from(who, c));
        // Hidden from the finder again, by himself and by a new hiding from everyone.
        m.set_hidden(who, Some(b), true);
        assert!(m.hidden_from(who, b) && m.hidden_from(who, c));
        m.set_hidden(who, Some(b), false);
        m.set_hidden(who, None, true);
        assert!(m.hidden_from(who, b));
        m.set_hidden(who, Some(b), false);
        m.set_hidden(who, None, false);
        assert!(!m.hidden_from(who, c) && m.hidden.is_empty() && m.found.is_empty(), "{m:?}");
    }
}
