//! Long actions (s11 3.10, 8.6): a process accumulates work-seconds, can be interrupted and leaves
//! half-finished things.

use crate::catalog::FamilyId;
use crate::judge::Offence;
use crate::outcome::ActEffect;
use crate::plan::Plan;
use serde::{Deserialize, Serialize};
use we_contracts::actions::EntityId;
use we_contracts::keys::{ActorId, PlaceId, ProcessId, StateKey};
use we_contracts::scales::Feel;
use we_contracts::simple::SimpleValue;
use we_core::scale::Degree;
use we_core::time::Instant;

/// Slowest tempo a process advances at (at most 20 times slower).
pub const TEMPO_FLOOR: f64 = 0.05;
/// \[NEW\] What the sum of many ticks may miss, s.
const SUM_EPS_S: f64 = 1e-6;
/// State key of a half-finished thing.
pub const HALF_STATE: &str = "half";
/// State keys that say how a thing is joined to a person or to another thing, not what condition it is
/// in (DECISIONS.md 28; `join_of` in we-sim effects.rs reads the same four). A join is made or not made:
/// there is no half of it.
const JOIN_STATES: [&str; 4] = ["worn", "off", "attached", "detached"];

/// Whether a state change of an entity joins or unjoins it (things only, DECISIONS.md 28).
fn is_join(entity: &EntityId, to: &StateKey) -> bool {
    matches!(entity, EntityId::Item(_)) && JOIN_STATES.contains(&to.as_str())
}

crate::prim::closed!(
    /// State of a process.
    ProcState { Going => "going", Done => "done", Stopped => "stopped" });

/// A long action in progress.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Process {
    pub id: ProcessId,
    pub actor: ActorId,
    pub plan: Plan,
    /// Work-seconds to finish.
    pub need_s: f64,
    /// Accumulated work-seconds.
    pub done_s: f64,
    pub place: Option<PlaceId>,
    /// Effects applied on completion.
    pub effects: Vec<ActEffect>,
    pub state: ProcState,
    /// Owner family ("core" for the core pipeline).
    pub family: FamilyId,
    /// Opaque family fields (the core never reads them).
    #[serde(default, skip_serializing_if = "SimpleValue::is_null")]
    pub data: SimpleValue,
    pub started_at: Instant,
    /// \[NEW\] The degree rolled when the process started (None = no roll); the outcome is deferred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<Degree>,
    /// \[NEW\] Feeling on completion.
    pub feel: Feel,
    /// \[NEW\] Roll number of the attempt that started it.
    pub n: u64,
    /// \[NEW\] Energy load while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub met: Option<f64>,
    /// \[NEW\] Wall-clock seconds spent on it so far (energy and clock charge; differs from
    /// 'done_s' when the tempo is not 1).
    #[serde(default)]
    pub wall_s: f64,
    /// Offences tagged when it started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quals: Vec<Offence>,
    /// \[NEW\] The family judged the plan itself when it started ('ActFamily::judges_alone'); the
    /// re-check while it runs asks the core judge no more than the start did (DECISIONS 43).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alone: bool,
    /// \[NEW\] The family had the act on its stage when it started ('ActFamily::owns_outcome'): what comes of it, and whom it
    /// wrongs, is the family's to say.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owned: bool,
}

impl Process {
    /// Start a process (state Going, nothing done).
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        id: ProcessId,
        actor: ActorId,
        plan: Plan,
        need_s: f64,
        place: Option<PlaceId>,
        effects: Vec<ActEffect>,
        family: FamilyId,
        data: SimpleValue,
        now: Instant,
    ) -> Process {
        let need_s = if need_s.is_finite() {
            need_s.max(0.0)
        } else {
            0.0
        };
        Process {
            id,
            actor,
            plan,
            need_s,
            done_s: 0.0,
            place,
            effects,
            state: ProcState::Going,
            family,
            data,
            started_at: now,
            wall_s: 0.0,
            degree: None,
            feel: Feel::Done,
            n: 0,
            met: None,
            quals: Vec::new(),
            alone: false,
            owned: false,
        }
    }
    /// Advance by 'seconds' at a tempo (floored at 0.05). Returns true when the process has just finished.
    pub fn advance(&mut self, seconds: f64, tempo: f64) -> bool {
        if self.state != ProcState::Going {
            return false;
        }
        let s = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        let t = if tempo.is_finite() {
            tempo.max(TEMPO_FLOOR)
        } else {
            1.0
        };
        let left = (self.need_s - self.done_s).max(0.0);
        self.done_s += s * t;
        if self.done_s + SUM_EPS_S >= self.need_s {
            // Only the part of the tick that was needed is spent on it.
            self.wall_s += (left / t).min(s);
            self.state = ProcState::Done;
            return true;
        }
        self.wall_s += s;
        false
    }
    /// Whether the rolled degree is a success (or there was no roll).
    pub fn succeeded(&self) -> bool {
        self.degree.is_none_or(|d| d.value() >= 1)
    }
    /// Interrupt (s11 3.9, 3.10). A skill use is always kept. With nothing done, nothing else happens.
    /// After some work, a successful process (or one with no roll) leaves its deferred state changes
    /// as "half"; a failed one keeps its mishap: the spoil, wound and trace effects stand as rolled
    /// (stopping early does not undo a failure). Putting on, taking off, attaching and detaching leave
    /// nothing half-done: the thing stays joined as it was and keeps its condition (DECISIONS.md 28).
    pub fn interrupt(&mut self) -> Vec<ActEffect> {
        if self.state != ProcState::Going {
            return Vec::new();
        }
        self.state = ProcState::Stopped;
        let used: Vec<ActEffect> = self
            .effects
            .iter()
            .filter(|e| matches!(e, ActEffect::SkillUsed { .. }))
            .cloned()
            .collect();
        if !(self.done_s > 0.0) {
            return used;
        }
        if !self.succeeded() {
            return self
                .effects
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        ActEffect::StateChange { .. }
                            | ActEffect::Wound { .. }
                            | ActEffect::Trace { .. }
                            | ActEffect::SkillUsed { .. }
                    )
                })
                .cloned()
                .collect();
        }
        let Ok(half) = StateKey::new(HALF_STATE) else {
            return used;
        };
        let mut out: Vec<ActEffect> = self
            .effects
            .iter()
            .filter_map(|e| match e {
                ActEffect::StateChange { entity, from, to } if !is_join(entity, to) => {
                    Some(ActEffect::StateChange {
                        entity: entity.clone(),
                        from: from.clone(),
                        to: half.clone(),
                    })
                }
                _ => None,
            })
            .collect();
        out.extend(used);
        out
    }
    /// Work-seconds left (0 unless going).
    pub fn left_s(&self) -> f64 {
        if self.state == ProcState::Going {
            (self.need_s - self.done_s).max(0.0)
        } else {
            0.0
        }
    }
    /// Share done, 0..1.
    pub fn share(&self) -> f64 {
        if self.need_s > 0.0 {
            (self.done_s / self.need_s).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }
    /// Index of the step being worked on, by the shares of the steps in the plan time (tempo 1).
    pub fn current_step(&self, step_seconds: &[f64]) -> usize {
        let total: f64 = step_seconds.iter().sum();
        if !(total > 0.0) || step_seconds.is_empty() {
            return 0;
        }
        let at = self.share() * total;
        let mut acc = 0.0;
        for (i, s) in step_seconds.iter().enumerate() {
            acc += s;
            if at < acc {
                return i;
            }
        }
        step_seconds.len() - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use we_contracts::acts::ActFrame;
    use we_contracts::keys::{ClassId, ItemId, PersonId};
    use we_contracts::scales::FrameSource;
    use we_core::scale::SkillId;

    #[test]
    fn a_join_that_is_broken_off_leaves_nothing_half_done() {
        // DECISIONS.md 28: a join is made or not made; "half" would take the place of the thing's condition.
        let key = |s: &str| StateKey::new(s).unwrap();
        let change = |n: u64, to: &str| ActEffect::StateChange {
            entity: EntityId::Item(ItemId(n)),
            from: Some(key("cut")),
            to: key(to),
        };
        let me = ActorId::Person(PersonId(1));
        let used = ActEffect::SkillUsed {
            who: me,
            skill: SkillId::CRAFT,
        };
        for join in ["worn", "off", "attached", "detached"] {
            let frame = ActFrame {
                cls: ClassId::new("dress").unwrap(),
                lemma: None,
                roles: BTreeMap::new(),
                unbound: vec![],
                source: FrameSource::Free,
            };
            let effects = vec![
                ActEffect::Hold {
                    who: me,
                    entity: EntityId::Item(ItemId(1)),
                },
                change(1, join),
                change(2, "cooked"),
                used.clone(),
            ];
            let mut p = Process::start(
                ProcessId(1),
                me,
                Plan {
                    frame,
                    steps: vec![],
                },
                30.0,
                None,
                effects,
                FamilyId::core(),
                SimpleValue::NULL,
                Instant::ZERO,
            );
            assert!(!p.advance(5.0, 1.0));
            // The condition of the other thing is half-changed as before.
            assert_eq!(
                p.interrupt(),
                vec![change(2, HALF_STATE), used.clone()],
                "{join}"
            );
        }
    }
}
