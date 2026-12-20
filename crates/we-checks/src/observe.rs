//! The number-free observation filter (p6 8.8; replaces the Python `views.public_view` word tables).
//!
//! Actors observe categories, never targets, rolls, margins or energies. Who sees what:
//!
//! * `ObserverRole::Actor` — the one who acted: their own outcome degree and what they could feel;
//! * `ObserverRole::Target` — the one acted upon: what was done to them;
//! * `ObserverRole::Bystander { noticed }` — a third party; nothing unless their own perception noticed
//!   it (the caller decides with a perception check), then only the visible part.
//!
//! \[NEW\] Hidden things stay hidden: a hider does not learn whether they were seen; an undetected hider
//! is not observed by the observer at all; a liar does not learn whether they were believed.

use crate::actor::DamageKind;
use crate::combat::{AttackReason, AttackRecord, DamageRecord};
use crate::contests::{ContestKind, ForceResult, LieResult, StealthResult};
use crate::resolve::{CheckResult, RecallResult};
use crate::saves::{SaveEffect, SaveKind, SaveResult};
use crate::social::{PersuadeOutcome, PersuadeResult};
use serde::{Deserialize, Serialize};
use we_core::scale::{BodyPart, Degree, SkillId};

/// Whose eyes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObserverRole {
    Actor,
    Target,
    Bystander { noticed: bool },
}

/// What kind of event was observed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedKind {
    Check,
    Recall,
    Contest(ContestKind),
    Attack,
    Damage,
    Save(SaveKind),
    Persuade,
}

/// Tier of a wound as seen (severity 1..5).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WoundTier {
    Scratch,
    Light,
    Serious,
    Dangerous,
    Grave,
}

impl WoundTier {
    pub fn of(severity: u8) -> Option<WoundTier> {
        match severity {
            1 => Some(WoundTier::Scratch),
            2 => Some(WoundTier::Light),
            3 => Some(WoundTier::Serious),
            4 => Some(WoundTier::Dangerous),
            s if s >= 5 => Some(WoundTier::Grave),
            _ => None,
        }
    }
}

/// A seen wound.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenWound {
    pub part: BodyPart,
    pub kind: DamageKind,
    pub tier: WoundTier,
}

/// The number-free view of a resolution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub kind: ObservedKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Degree>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<BodyPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AttackReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wound: Option<SeenWound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub believed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub won: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<SaveEffect>,
}

impl Observation {
    fn new(kind: ObservedKind) -> Observation {
        Observation {
            kind,
            outcome: None,
            skill: None,
            hit: None,
            part: None,
            reason: None,
            wound: None,
            detected: None,
            believed: None,
            won: None,
            agreed: None,
            effect: None,
        }
    }
}

/// Coarse outcome a bystander can see: success or failure, never the grade.
fn coarse(d: Degree) -> Degree {
    if d == Degree::Impossible {
        d
    } else if d.is_success() {
        Degree::Success
    } else {
        Degree::Failure
    }
}

/// Anything that can be observed.
pub trait Observe {
    /// The view of `role`, or None when that role perceives nothing.
    fn observe(&self, role: ObserverRole) -> Option<Observation>;
}

fn bystander_blind(role: ObserverRole) -> bool {
    matches!(role, ObserverRole::Bystander { noticed: false })
}

impl Observe for CheckResult {
    fn observe(&self, role: ObserverRole) -> Option<Observation> {
        if bystander_blind(role) {
            return None;
        }
        let mut o = Observation::new(ObservedKind::Check);
        o.skill = Some(self.skill);
        o.outcome = Some(match role {
            ObserverRole::Actor => self.degree(),
            _ => coarse(self.degree()),
        });
        Some(o)
    }
}

impl Observe for RecallResult {
    fn observe(&self, role: ObserverRole) -> Option<Observation> {
        // Remembering happens inside the head.
        (role == ObserverRole::Actor).then(|| Observation { outcome: Some(self.degree()), ..Observation::new(ObservedKind::Recall) })
    }
}

impl Observe for AttackRecord {
    fn observe(&self, role: ObserverRole) -> Option<Observation> {
        if bystander_blind(role) {
            return None;
        }
        let mut o = Observation::new(ObservedKind::Attack);
        o.hit = Some(self.hit());
        o.part = self.part();
        o.reason = self.reason();
        if role == ObserverRole::Actor {
            o.outcome = Some(self.degree());
        }
        Some(o)
    }
}

impl Observe for DamageRecord {
    fn observe(&self, role: ObserverRole) -> Option<Observation> {
        if bystander_blind(role) {
            return None;
        }
        let mut o = Observation::new(ObservedKind::Damage);
        o.wound = self.wound().and_then(|w| WoundTier::of(w.severity).map(|tier| SeenWound { part: w.part, kind: w.kind, tier }));
        o.part = o.wound.map(|w| w.part);
        Some(o)
    }
}

impl Observe for StealthResult {
    fn observe(&self, role: ObserverRole) -> Option<Observation> {
        let mut o = Observation::new(ObservedKind::Contest(ContestKind::Stealth));
        match role {
            // The hider knows how well they moved, not whether they were seen.
            ObserverRole::Actor => o.outcome = Some(self.hide.degree()),
            // The observer perceives only what was detected.
            ObserverRole::Target => {
                if !self.detected {
                    return None;
                }
                o.detected = Some(true);
            }
            ObserverRole::Bystander { noticed } => {
                if !noticed {
                    return None;
                }
                o.detected = Some(self.detected);
            }
        }
        Some(o)
    }
}

impl Observe for LieResult {
    fn observe(&self, role: ObserverRole) -> Option<Observation> {
        if bystander_blind(role) {
            return None;
        }
        let mut o = Observation::new(ObservedKind::Contest(ContestKind::Lie));
        match role {
            ObserverRole::Actor => o.outcome = self.lie.as_ref().map(|c| c.degree()),
            ObserverRole::Target => o.believed = Some(self.believed),
            ObserverRole::Bystander { .. } => {}
        }
        Some(o)
    }
}

impl Observe for ForceResult {
    fn observe(&self, role: ObserverRole) -> Option<Observation> {
        if bystander_blind(role) {
            return None;
        }
        let mut o = Observation::new(ObservedKind::Contest(ContestKind::Force));
        o.won = Some(match role {
            ObserverRole::Target => !self.a_wins,
            _ => self.a_wins,
        });
        Some(o)
    }
}

impl Observe for SaveResult {
    fn observe(&self, role: ObserverRole) -> Option<Observation> {
        if bystander_blind(role) {
            return None;
        }
        let mut o = Observation::new(ObservedKind::Save(self.kind));
        o.effect = Some(self.effect);
        if role == ObserverRole::Actor {
            o.outcome = Some(if self.success { Degree::Success } else { Degree::Failure });
        }
        Some(o)
    }
}

impl Observe for PersuadeResult {
    fn observe(&self, role: ObserverRole) -> Option<Observation> {
        if bystander_blind(role) {
            return None;
        }
        let mut o = Observation::new(ObservedKind::Persuade);
        o.agreed = Some(self.agreed());
        if role == ObserverRole::Actor && self.outcome == PersuadeOutcome::CannotCommunicate {
            o.outcome = Some(Degree::Impossible);
        }
        Some(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::tests::*;
    use crate::dice::{DiceScope, DiceSource, RollKey};
    use crate::judge::Judge;
    use crate::resolve::CheckCtx;
    use we_core::id::WorldSeed;

    #[test]
    fn no_numbers_and_roles() {
        let j = Judge::standard();
        let s = DiceSource::new(WorldSeed(1), DiceScope::Test);
        let a = adult(1).with_skill(SkillId::MELEE, 70).unwrap();
        let c = j.check(&a, SkillId::MELEE, &s, &RollKey::new("o"), &CheckCtx::default()).unwrap();
        let mine = c.observe(ObserverRole::Actor).unwrap();
        assert_eq!(mine.outcome, Some(c.degree()));
        let theirs = c.observe(ObserverRole::Bystander { noticed: true }).unwrap();
        assert!(matches!(theirs.outcome, Some(Degree::Success | Degree::Failure)));
        assert!(c.observe(ObserverRole::Bystander { noticed: false }).is_none());
        let text = serde_json::to_string(&mine).unwrap();
        assert!(!text.contains("target") && !text.contains("roll") && !text.contains("margin"));
        assert_eq!(WoundTier::of(0), None);
        assert_eq!(WoundTier::of(5), Some(WoundTier::Grave));
    }

    #[test]
    fn hidden_stays_hidden() {
        let j = Judge::standard();
        let s = DiceSource::new(WorldSeed(2), DiceScope::Test);
        let hider = adult(1).with_skill(SkillId::STEALTH, 90).unwrap();
        let obs = adult(2);
        for i in 0..200u64 {
            let r = j.stealth_vs_attention(&hider, &obs, &s, &RollKey::new(i), None, false, None, None).unwrap();
            assert!(r.observe(ObserverRole::Actor).unwrap().detected.is_none());
            assert_eq!(r.observe(ObserverRole::Target).is_some(), r.detected);
        }
    }
}
