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
use we_core::id::{ActorId, PersonId, PlaceId, ProcessId};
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

/// \[NEW\] The state of a door nobody has touched yet: the one first state for ports, roads, scenes and the
/// place graph. Every road and every scene of the world runs with open doors until someone shuts one.
pub const UNTOUCHED_DOOR: DoorState = DoorState::Open;

/// \[NEW\] The door of an indoor place: it has the number of its place.
pub fn door_of(place: PlaceId) -> DoorId {
    DoorId(place.0)
}

/// Verbs a holder can do without letting go, and verbs that do not give a hidden one away. Both name the
/// catalogue verbs and the free classes of the same deeds \[NEW\].
const KEEPS_HOLD: [&str; 13] = [
    "grab",
    "hold",
    "drag_out",
    "wrestle",
    "release",
    "wait",
    "talk",
    "lie",
    "gesture",
    "nod",
    "point",
    "sign",
    "violence.wrestle",
];
/// \[NEW\] Verbs that leave both hands on a wound.
pub(crate) const HANDS_FREE: [&str; 25] = [
    we_mind::agency::planner::PRESS,
    we_mind::agency::planner::SEEK_CARE,
    we_mind::agency::planner::GO_TO_PLACE,
    "flee",
    "wait",
    "rest",
    "sleep",
    "talk",
    "lie",
    "nod",
    "stand",
    "sit",
    "kneel",
    "lie_down",
    "turn",
    "approach",
    "step_away",
    "sidestep",
    "run",
    "check",
    "listen",
    "look_out",
    "ask_origin",
    "meet",
    "travel",
];
const KEEPS_HIDING: [&str; 5] = ["hide", "wait", "rest", "sleep", "violence.hide"];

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
    /// \[NEW\] Who comes to a door that keeps him out, and when he tries it (`known::looks`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tries: BTreeMap<PersonId, (DoorId, Instant)>,
    /// (holder, held).
    #[serde(default)]
    pub grabs: BTreeSet<(ActorId, ActorId)>,
    /// \[NEW\] When the grip of a holder gives out: to hold on he has to take hold anew. No row = no known end.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grip_till: BTreeMap<ActorId, Instant>,
    /// \[NEW\] Whose wound the hands of a helper lie on (`care::press`). How long they stay is in the body of that one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pressing: BTreeMap<ActorId, PersonId>,
    /// (hidden actor, from whom; None = from everyone).
    #[serde(default)]
    pub hidden: BTreeSet<(ActorId, Option<ActorId>)>,
    /// (actor hidden from everyone, observer that found it all the same).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub found: BTreeSet<(ActorId, ActorId)>,
    /// Since when each hider hides. He is hidden only while he has not moved since (`WorldState::hidden_from`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hidden_since: BTreeMap<ActorId, Instant>,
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
    /// \[NEW\] What each searcher has found at the place he searched last (`search::search_place`); it counts while he is
    /// there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub looked: BTreeMap<ActorId, (PlaceId, Vec<ItemId>)>,
}

impl Marks {
    /// The overlay state of a door, if an effect set one.
    pub fn door(&self, d: DoorId) -> Option<DoorState> {
        self.doors.get(&d).copied()
    }
    /// \[NEW\] The state of a door now: what an effect set, else `UNTOUCHED_DOOR`.
    pub fn door_now(&self, d: DoorId) -> DoorState {
        self.door(d).unwrap_or(UNTOUCHED_DOOR)
    }
    /// Who holds `who` (in holder order), by the rows alone. Whether the hold still binds him is `held_fast`, which
    /// the judge, the roads and the scenes ask.
    pub fn held_by(&self, who: ActorId) -> Vec<ActorId> {
        self.grabs
            .iter()
            .filter(|(_, t)| *t == who)
            .map(|(h, _)| *h)
            .collect()
    }
    /// Whom `who` holds.
    pub fn holding(&self, who: ActorId) -> Vec<ActorId> {
        self.grabs
            .iter()
            .filter(|(h, _)| *h == who)
            .map(|(_, t)| *t)
            .collect()
    }
    /// Whether `who` is hidden from `observer`: by a row of his own, or hidden from everyone and not
    /// found by him. The rows alone. Rules ask `WorldState::hidden_from`, which also knows whether he has moved:
    /// daily sight, the choice of a talk partner and the sight in a scene.
    pub(crate) fn hidden_from(&self, who: ActorId, observer: ActorId) -> bool {
        let from_all = self.hidden.contains(&(who, None)) && !self.found.contains(&(who, observer));
        from_all || self.hidden.contains(&(who, Some(observer)))
    }
    /// The forced state of `who` at `now` (it lapses after `FORCED_LIFE_MIN`, except
    /// unconsciousness, which lasts until an effect or the body clears it).
    pub fn forced_of(&self, who: ActorId, now: Instant) -> Option<ForcedCause> {
        let (c, at) = self.forced.get(&who)?;
        (*c == ForcedCause::Unconscious || now.since(*at) < Span::minutes(FORCED_LIFE_MIN))
            .then_some(*c)
    }
    /// Lies `listener` was told by `speaker` and did not believe.
    pub fn caught_lies(&self, speaker: ActorId, listener: ActorId) -> usize {
        self.lies
            .iter()
            .filter(|l| l.speaker == speaker && l.listener == listener && !l.believed)
            .count()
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
        self.forget_grips();
    }
    /// \[NEW\] Who holds nobody has no grip to give out.
    fn forget_grips(&mut self) {
        let holds: BTreeSet<ActorId> = self.grabs.iter().map(|(h, _)| *h).collect();
        self.grip_till.retain(|h, _| holds.contains(h));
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
        self.forget_since(who);
    }
    /// He who has no hidden row hides since nowhen.
    fn forget_since(&mut self, who: ActorId) {
        if !self.hidden.iter().any(|(w, _)| *w == who) {
            self.hidden_since.remove(&who);
        }
    }
    /// \[NEW\] He went elsewhere, or the scene let him go: nobody holds him, he holds nobody, and hiding was
    /// hiding at that place.
    /// Hands on wounds: `WorldState::end_contacts`, which every caller outside this file asks.
    pub(crate) fn end_contacts(&mut self, who: ActorId) {
        self.grabs.retain(|(h, t)| *h != who && *t != who);
        self.forget_grips();
        self.hidden.retain(|(w, o)| *w != who && *o != Some(who));
        self.found.retain(|(w, o)| *w != who && *o != who);
        // Who hid from him alone hides from nobody now.
        let left: BTreeSet<ActorId> = self.hidden.iter().map(|(w, _)| *w).collect();
        self.hidden_since.retain(|w, _| left.contains(w));
    }
    /// \[NEW\] He did `verb`: hands that work let go, and who does something is seen.
    /// The whole of it is `WorldState::acted`.
    pub(crate) fn acted(&mut self, who: ActorId, verb: &str) {
        if !KEEPS_HOLD.contains(&verb) {
            self.grabs.retain(|(h, _)| *h != who);
            self.forget_grips();
        }
        if !KEEPS_HIDING.contains(&verb) {
            self.set_hidden(who, None, false);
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
            ProcessOp::Start {
                id,
                actor,
                class,
                until,
            } => {
                if self
                    .processes
                    .get(id)
                    .is_some_and(|p| p.state == ExtProcState::Going)
                {
                    return false;
                }
                self.processes.insert(
                    *id,
                    ExtProcess {
                        actor: *actor,
                        class: class.clone(),
                        started: at,
                        until: *until,
                        done: Permille::ZERO,
                        state: ExtProcState::Going,
                        ended: None,
                        why: None,
                    },
                );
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
        let before =
            self.lies.len() + self.signals.len() + self.forced.len() + self.processes.len();
        self.lies
            .retain(|l| now.since(l.at) < Span::minutes(LIE_LIFE_MIN));
        self.signals
            .retain(|s| now.since(s.at) < Span::minutes(SIGNAL_LIFE_MIN));
        self.forced.retain(|_, (c, at)| {
            *c == ForcedCause::Unconscious || now.since(*at) < Span::minutes(FORCED_LIFE_MIN)
        });
        self.processes.retain(|_, p| {
            p.ended
                .is_none_or(|e| now.since(e) < Span::minutes(PROCESS_KEEP_MIN))
        });
        before - (self.lies.len() + self.signals.len() + self.forced.len() + self.processes.len())
    }
}

/// \[NEW\] Who holds `who` so that he cannot walk off: a holder at his place, alive, conscious and awake. Nobody is
/// stuck: a holder who sleeps, faints, dies, goes or does anything else lets go, and so does one whose grip gave out
/// (`grip_s`). It is asked at `at`: the turns of a day run ahead of the world clock.
pub fn held_fast(st: &crate::WorldState, who: PersonId, at: Instant) -> Option<ActorId> {
    let me = ActorId::Person(who);
    let here = crate::agents::where_at(st, who, at)?;
    st.marks.held_by(me).into_iter().find(|h| {
        crate::agents::actor_at(st, *h, at) == Some(here)
            && st.marks.grip_till.get(h).is_none_or(|t| *t > at)
            && match h {
                ActorId::Person(p) => st.people.get(*p).is_some_and(|p| {
                    p.core.alive
                        && p.body
                            .as_ref()
                            .is_none_or(|b| b.vit.conscious() && !crate::contacts::abed(p, at))
                }),
                ActorId::Creature(c) => st.creatures.get(*c).is_some_and(|c| c.alive),
            }
    })
}

/// \[NEW\] \[unverified\] The share of his force somebody pulls with who does not want to be held.
const PULLS: f64 = 0.5;

/// \[NEW\] How long `holder` can hold `held`, s: his grip against what the other pulls with (`exertion::hold_time_s`).
/// Who cannot pull, being senseless, is held as long as one likes, and so is anybody whose force nobody knows (None).
pub(crate) fn grip_s(
    st: &crate::WorldState,
    or: &crate::oracles::WorldOracles,
    holder: ActorId,
    held: ActorId,
    at: Instant,
) -> Option<f64> {
    let force = |a: ActorId| {
        let pid = a.person()?;
        let b = st.people.get(pid)?.body.as_ref()?;
        let n = b.force_n(&st.step_ctx(pid, at), &or.body);
        Some(if b.vit.conscious() { n } else { 0.0 })
    };
    let (mine, his) = (force(holder)?, force(held)?);
    let s = we_body::exertion::hold_time_s(PULLS * his / mine.max(1.0));
    // A grip that is broken at once was still a grip for a moment.
    s.is_finite().then_some(s.max(1.0))
}

#[cfg(test)]
mod contact_tests {
    use super::*;
    use crate::tests::{oracles, world};

    const HERE: PlaceId = PlaceId(801);
    const THERE: PlaceId = PlaceId(802);

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    #[test]
    fn a_door_nobody_touched_is_open() {
        let mut m = Marks::default();
        let d = door_of(HERE);
        assert_eq!(d, DoorId(801));
        assert_eq!((m.door(d), m.door_now(d)), (None, UNTOUCHED_DOOR));
        m.set_door(d, DoorState::Closed);
        assert_eq!(m.door_now(d), DoorState::Closed);
    }

    /// The minute of the hiding lives as long as a hidden row of the hider does.
    #[test]
    fn the_time_of_hiding_goes_with_the_last_row() {
        let (who, b, c) = (p(1), p(2), p(3));
        let since = Instant::at_minute(50);
        let mut m = Marks::default();
        for o in [b, c] {
            m.set_hidden(who, Some(o), true);
            m.hidden_since.insert(who, since);
        }
        m.set_hidden(who, Some(b), false);
        assert_eq!(
            m.hidden_since.get(&who),
            Some(&since),
            "still hidden from the other"
        );
        m.set_hidden(who, Some(c), false);
        assert!(m.hidden_since.is_empty());
        // Found by one, he still hides from the others.
        m.set_hidden(who, None, true);
        m.hidden_since.insert(who, since);
        m.set_hidden(who, Some(b), false);
        assert_eq!(m.hidden_since.len(), 1);
        m.set_hidden(who, None, false);
        assert!(m.hidden_since.is_empty());
    }

    #[test]
    fn who_goes_leaves_no_hold_and_no_hiding() {
        let (a, b, c) = (p(1), p(2), p(3));
        let mut m = Marks::default();
        m.set_grab(a, b, true);
        m.set_grab(b, a, true);
        m.set_grab(b, c, true);
        for (who, from) in [(a, None), (b, Some(a)), (c, Some(b))] {
            m.set_hidden(who, from, true);
            m.hidden_since.insert(who, Instant::at_minute(7));
        }
        m.end_contacts(a);
        assert_eq!(m.grabs, BTreeSet::from([(b, c)]));
        assert_eq!(m.hidden, BTreeSet::from([(c, Some(b))]));
        assert_eq!(m.hidden_since.keys().copied().collect::<Vec<_>>(), [c]);
    }

    #[test]
    fn a_deed_ends_the_hold_and_the_hiding_unless_it_keeps_them() {
        let (a, b) = (p(1), p(2));
        for (verb, holds, hides) in [
            ("wait", true, true),
            ("talk", true, false),
            ("sleep", false, true),
            ("cook", false, false),
            ("violence.wrestle", true, false),
        ] {
            let mut m = Marks::default();
            m.set_grab(a, b, true);
            m.set_hidden(a, None, true);
            m.hidden_since.insert(a, Instant::at_minute(7));
            m.acted(a, verb);
            assert_eq!(
                (m.holding(a) == [b], m.hidden_from(a, b)),
                (holds, hides),
                "{verb}"
            );
            assert_eq!(m.hidden_since.is_empty(), !hides, "{verb}");
            // What the held one does frees him of nothing.
            m.set_grab(a, b, true);
            m.acted(b, verb);
            assert_eq!(m.held_by(b), [a], "{verb}");
        }
    }

    #[test]
    fn only_an_able_holder_at_the_same_place_holds_fast() {
        let or = oracles(false);
        let (start, ids) = world(33, &or);
        let (me, he) = (ids[2], ids[0]);
        let holder = ActorId::Person(he);
        let mut start = start;
        for id in [me, he] {
            start
                .whereabouts
                .relocate(ActorId::Person(id), HERE, None, start.now);
        }
        assert_eq!(held_fast(&start, me, start.now), None);
        start.marks.set_grab(holder, ActorId::Person(me), true);
        assert_eq!(held_fast(&start, me, start.now), Some(holder));
        assert_eq!(
            held_fast(&start, he, start.now),
            None,
            "the holder goes where he likes"
        );

        let mut st = start.clone();
        st.whereabouts.relocate(holder, THERE, None, st.now);
        assert_eq!(held_fast(&st, me, st.now), None, "he went away");

        let mut st = start.clone();
        st.people.get_mut(he).expect("he").core.alive = false;
        assert_eq!(held_fast(&st, me, st.now), None, "dead hands hold nobody");

        let mut st = start.clone();
        st.people
            .get_mut(he)
            .and_then(|p| p.body.as_mut())
            .expect("a body")
            .vit
            .loc_cause = Some(we_body::types::LocCause::Alcohol);
        assert_eq!(held_fast(&st, me, st.now), None, "he fainted");

        let mut st = start.clone();
        let ctx = st.step_ctx(he, st.now);
        st.people
            .get_mut(he)
            .and_then(|p| p.body.as_mut())
            .expect("a body")
            .fall_asleep(Some(480.0), None, &ctx, &mut Vec::new());
        assert_eq!(held_fast(&st, me, st.now), None, "he sleeps");
    }
}

#[cfg(test)]
mod hidden_tests {
    use super::*;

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
        assert!(
            !m.hidden_from(who, c) && m.hidden.is_empty() && m.found.is_empty(),
            "{m:?}"
        );
    }
}
