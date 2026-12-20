//! Typed event payloads of this crate (p6 4: the Python returned sealed dicts; here every resolution
//! the world keeps is an event of the record).

use crate::actor::{vital_status, Actor, CondState, Condition, VitalStatus, Wound};
use crate::combat::{AttackReason, AttackRecord, DamageRecord};
use crate::contests::{ContestKind, ForceResult, LieResult, StealthResult};
use crate::dice::RollKey;
use crate::ids::{AttackId, TopicId};
use crate::resolve::CheckResult;
use crate::saves::{SaveEffect, SaveKind, SaveResult};
use crate::social::Attitude;
use serde::{Deserialize, Serialize};
use we_core::event::{Audience, EventPayload};
use we_core::id::ActorId;
use we_core::scale::{BodyPart, Degree, SkillId};

/// A skill check was resolved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckResolved {
    pub actor: ActorId,
    pub skill: SkillId,
    pub key: RollKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<u8>,
    pub rolls: Vec<u8>,
    pub degree: Degree,
}

impl From<&CheckResult> for CheckResolved {
    fn from(c: &CheckResult) -> Self {
        CheckResolved { actor: c.actor, skill: c.skill, key: c.key, target: c.target(), rolls: c.rolls().to_vec(), degree: c.degree() }
    }
}

/// A contest was resolved. `a_won` is true when the active side (hider, liar, side a) won.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContestResolved {
    pub kind: ContestKind,
    pub a: ActorId,
    pub b: ActorId,
    pub key: RollKey,
    pub a_won: bool,
}

impl From<&StealthResult> for ContestResolved {
    fn from(r: &StealthResult) -> Self {
        ContestResolved { kind: ContestKind::Stealth, a: r.hider, b: r.observer, key: r.key, a_won: !r.detected }
    }
}
impl From<&LieResult> for ContestResolved {
    fn from(r: &LieResult) -> Self {
        ContestResolved { kind: ContestKind::Lie, a: r.liar, b: r.listener, key: r.key, a_won: r.believed }
    }
}
impl From<&ForceResult> for ContestResolved {
    fn from(r: &ForceResult) -> Self {
        ContestResolved { kind: ContestKind::Force, a: r.a, b: r.b, key: r.key, a_won: r.a_wins }
    }
}

/// An attack was resolved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttackResolved {
    pub attack: AttackId,
    pub attacker: ActorId,
    pub defender: ActorId,
    pub weapon: String,
    pub hit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<BodyPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AttackReason>,
    pub degree: Degree,
}

impl From<&AttackRecord> for AttackResolved {
    fn from(r: &AttackRecord) -> Self {
        AttackResolved {
            attack: r.id(),
            attacker: r.attacker(),
            defender: r.defender(),
            weapon: r.weapon().to_string(),
            hit: r.hit(),
            part: r.part(),
            reason: r.reason(),
            degree: r.degree(),
        }
    }
}

/// Damage of an attack was resolved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamageResolved {
    pub attack: AttackId,
    pub attacker: ActorId,
    pub defender: ActorId,
    pub energy_j: f64,
    pub net_j: f64,
    pub absorbed_j: f64,
}

impl From<&DamageRecord> for DamageResolved {
    fn from(d: &DamageRecord) -> Self {
        DamageResolved {
            attack: d.attack(),
            attacker: d.attacker(),
            defender: d.defender(),
            energy_j: d.energy_j(),
            net_j: d.net_j(),
            absorbed_j: d.absorbed_j(),
        }
    }
}

/// A wound was inflicted on an actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WoundInflicted {
    pub actor: ActorId,
    pub wound: Wound,
}

/// A condition changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditionChanged {
    pub actor: ActorId,
    pub condition: Condition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<CondState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<CondState>,
}

/// A save was resolved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveResolved {
    pub actor: ActorId,
    pub kind: SaveKind,
    pub key: RollKey,
    pub degree: Degree,
    pub effect: SaveEffect,
}

impl From<&SaveResult> for SaveResolved {
    fn from(s: &SaveResult) -> Self {
        SaveResolved { actor: s.actor, kind: s.kind, key: s.key, degree: s.degree, effect: s.effect }
    }
}

/// A listener's attitude toward a persuader changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttitudeChanged {
    pub listener: ActorId,
    pub persuader: ActorId,
    pub topic: TopicId,
    pub from: i8,
    pub to: i8,
}

/// An actor's vital status changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VitalStatusChanged {
    pub actor: ActorId,
    pub from: VitalStatus,
    pub to: VitalStatus,
}

// ------------------------------------------------------------------------------ before/after diffs

/// \[NEW\] Conditions that differ between two states of one actor, in `Condition::ALL` order (added,
/// removed, or with another level or expiry). The actor id is `after.id`.
pub fn condition_changes(before: &Actor, after: &Actor) -> Vec<ConditionChanged> {
    Condition::ALL
        .iter()
        .filter_map(|&c| {
            let (from, to) = (before.conditions.get(&c).copied(), after.conditions.get(&c).copied());
            (from != to).then_some(ConditionChanged { actor: after.id, condition: c, from, to })
        })
        .collect()
}

/// \[NEW\] The vital-status change between two states of one actor, if any.
pub fn vital_change(before: &Actor, after: &Actor) -> Option<VitalStatusChanged> {
    let (from, to) = (vital_status(before), vital_status(after));
    (from != to).then_some(VitalStatusChanged { actor: after.id, from, to })
}

/// \[NEW\] Wounds present after and not before (by wound id), in the order of `after.wounds`.
pub fn wounds_inflicted(before: &Actor, after: &Actor) -> Vec<WoundInflicted> {
    after
        .wounds
        .iter()
        .filter(|w| !before.wounds.iter().any(|b| b.id == w.id))
        .map(|w| WoundInflicted { actor: after.id, wound: w.clone() })
        .collect()
}

/// \[NEW\] Attitude change of a persuasion (`Judge::persuade` returns the new attitude), if the value moved.
pub fn attitude_change(listener: ActorId, persuader: ActorId, topic: TopicId, before: &Attitude, after: &Attitude) -> Option<AttitudeChanged> {
    (before.value != after.value).then_some(AttitudeChanged { listener, persuader, topic, from: before.value, to: after.value })
}

/// \[NEW\] Every actor-state event between two states of one actor, in a fixed order: wounds, then
/// conditions, then vital status.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorDiff {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wounds: Vec<WoundInflicted>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<ConditionChanged>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vital: Option<VitalStatusChanged>,
}

impl ActorDiff {
    pub fn between(before: &Actor, after: &Actor) -> ActorDiff {
        ActorDiff {
            wounds: wounds_inflicted(before, after),
            conditions: condition_changes(before, after),
            vital: vital_change(before, after),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.wounds.is_empty() && self.conditions.is_empty() && self.vital.is_none()
    }
}

impl EventPayload for CheckResolved {
    const KIND: &'static str = "checks.check_resolved";
}
impl EventPayload for ContestResolved {
    const KIND: &'static str = "checks.contest_resolved";
}
impl EventPayload for AttackResolved {
    const KIND: &'static str = "checks.attack_resolved";
}
impl EventPayload for DamageResolved {
    const KIND: &'static str = "checks.damage_resolved";
}
impl EventPayload for WoundInflicted {
    const KIND: &'static str = "checks.wound_inflicted";
}
impl EventPayload for ConditionChanged {
    const KIND: &'static str = "checks.condition_changed";
}
impl EventPayload for SaveResolved {
    const KIND: &'static str = "checks.save_resolved";
}
impl EventPayload for AttitudeChanged {
    const KIND: &'static str = "checks.attitude_changed";
}
impl EventPayload for VitalStatusChanged {
    const KIND: &'static str = "checks.vital_status_changed";
}

/// Kinds of this crate with their audience.
pub const KIND_AUDIENCES: &[(&str, Audience)] = &[
    (CheckResolved::KIND, CheckResolved::AUDIENCE),
    (ContestResolved::KIND, ContestResolved::AUDIENCE),
    (AttackResolved::KIND, AttackResolved::AUDIENCE),
    (DamageResolved::KIND, DamageResolved::AUDIENCE),
    (WoundInflicted::KIND, WoundInflicted::AUDIENCE),
    (ConditionChanged::KIND, ConditionChanged::AUDIENCE),
    (SaveResolved::KIND, SaveResolved::AUDIENCE),
    (AttitudeChanged::KIND, AttitudeChanged::AUDIENCE),
    (VitalStatusChanged::KIND, VitalStatusChanged::AUDIENCE),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::tests::*;
    use crate::dice::{DiceScope, DiceSource};
    use crate::judge::Judge;
    use crate::resolve::CheckCtx;
    use we_core::event::{check_kinds, Event, Scope};
    use we_core::id::WorldSeed;
    use we_core::time::Instant;

    #[test]
    fn kinds_well_formed() {
        check_kinds(&[KIND_AUDIENCES, we_core::event::KIND_AUDIENCES]).unwrap();
    }

    #[test]
    fn events_round_trip() {
        let j = Judge::standard();
        let s = DiceSource::new(WorldSeed(3), DiceScope::Test);
        let a = adult(1).with_skill(SkillId::MELEE, 50).unwrap();
        let c = j.check(&a, SkillId::MELEE, &s, &RollKey::new("e"), &CheckCtx::default()).unwrap();
        let p = CheckResolved::from(&c);
        let e = Event::new(Instant::at_minute(5), Scope::World, &p).unwrap();
        assert_eq!(e.decode::<CheckResolved>().unwrap(), Some(p));
        let w = WoundInflicted {
            actor: a.id,
            wound: Wound {
                id: <crate::ids::WoundId as crate::ids::WoundIds>::derived(1u64),
                part: BodyPart::Chest,
                kind: crate::actor::DamageKind::Cut,
                severity: 2,
                bleed_ml_min: 3.0,
                age_s: 0.0,
            },
        };
        let e = Event::new(Instant::at_minute(5), Scope::World, &w).unwrap();
        assert_eq!(e.decode::<WoundInflicted>().unwrap(), Some(w));
    }

    #[test]
    fn diffs_from_a_real_hit() {
        use crate::combat::{apply_damage, AttackOpts, Catalog};
        let j = Judge::standard();
        let s = DiceSource::new(WorldSeed(9), DiceScope::Fight);
        let c = Catalog::standard();
        let axe = c.weapon("axe").unwrap();
        let att = adult(1).with_skill(SkillId::MELEE, 100).unwrap();
        let def = adult(2);
        assert!(ActorDiff::between(&def, &def).is_empty());
        let mut seen_wound = false;
        for i in 0..200u64 {
            let opts = AttackOpts { aim: Some(BodyPart::LeftLeg), distance_m: Some(0.5), ..AttackOpts::default() };
            let r = j.attack(&att, &def, axe, &s, &RollKey::new(("d", i)), &opts).unwrap();
            if !r.hit() {
                continue;
            }
            let d = j.resolve_damage(&r, &att, &def, axe, &s, None).unwrap();
            let after = apply_damage(&def, &d).unwrap();
            let diff = ActorDiff::between(&def, &after);
            if let Some(w) = d.wound() {
                seen_wound = true;
                assert_eq!(diff.wounds, vec![WoundInflicted { actor: def.id, wound: w.clone() }]);
                assert_eq!(diff.vital, Some(VitalStatusChanged { actor: def.id, from: VitalStatus::Ok, to: vital_status(&after) }));
                if w.severity >= 3 {
                    assert_eq!(diff.conditions.len(), 1);
                    assert_eq!(diff.conditions[0].condition, Condition::Prone);
                    assert!(diff.conditions[0].from.is_none() && diff.conditions[0].to.is_some());
                }
                let e = Event::new(Instant::at_minute(1), Scope::World, &diff.wounds[0]).unwrap();
                assert_eq!(e.decode::<WoundInflicted>().unwrap().as_ref(), Some(&diff.wounds[0]));
                break;
            }
        }
        assert!(seen_wound);
        let a0 = Attitude::new(10);
        assert!(attitude_change(def.id, att.id, TopicId::named("t"), &a0, &a0).is_none());
        assert_eq!(
            attitude_change(def.id, att.id, TopicId::named("t"), &a0, &Attitude::new(-5)).map(|c| (c.from, c.to)),
            Some((10, -5))
        );
    }
}
