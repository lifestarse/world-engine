//! The actor sheet (p6 2.3): a body, a memory, wounds, conditions and blood loss; capacities (3.6),
//! vital status (3.5) and conditions (3.8).

use crate::body_ref::{self, blood_volume_l, shock_class, Body, REF_GRIP_KG, REF_REACTION_MS, REF_SPRINT_M_S};
use crate::error::{finite, CheckError};
use crate::ids::{TopicId, WoundId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::error::{InvalidInput, InvalidReason};
use we_core::id::ActorId;
use we_core::math;
use we_core::scale::{BodyPart, SkillId};

/// Capacity attributes (p6 2.4).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Attr {
    Strength,
    Speed,
    Reaction,
    Agility,
    Fine,
    Endurance,
    Speech,
    Cognition,
    Vision,
    Hearing,
}

impl Attr {
    pub const ALL: [Attr; 10] = [
        Attr::Strength,
        Attr::Speed,
        Attr::Reaction,
        Attr::Agility,
        Attr::Fine,
        Attr::Endurance,
        Attr::Speech,
        Attr::Cognition,
        Attr::Vision,
        Attr::Hearing,
    ];
}

/// Current ability of the body relative to a healthy reference adult (1.0). Dimensionless.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capacities {
    pub strength: f64,
    pub speed: f64,
    pub reaction: f64,
    pub agility: f64,
    pub fine: f64,
    pub endurance: f64,
    pub speech: f64,
    pub cognition: f64,
    pub vision: f64,
    pub hearing: f64,
}

impl Capacities {
    pub fn get(&self, a: Attr) -> f64 {
        match a {
            Attr::Strength => self.strength,
            Attr::Speed => self.speed,
            Attr::Reaction => self.reaction,
            Attr::Agility => self.agility,
            Attr::Fine => self.fine,
            Attr::Endurance => self.endurance,
            Attr::Speech => self.speech,
            Attr::Cognition => self.cognition,
            Attr::Vision => self.vision,
            Attr::Hearing => self.hearing,
        }
    }
    fn get_mut(&mut self, a: Attr) -> &mut f64 {
        match a {
            Attr::Strength => &mut self.strength,
            Attr::Speed => &mut self.speed,
            Attr::Reaction => &mut self.reaction,
            Attr::Agility => &mut self.agility,
            Attr::Fine => &mut self.fine,
            Attr::Endurance => &mut self.endurance,
            Attr::Speech => &mut self.speech,
            Attr::Cognition => &mut self.cognition,
            Attr::Vision => &mut self.vision,
            Attr::Hearing => &mut self.hearing,
        }
    }
    /// Multiply several attributes by one factor.
    pub fn scale(&mut self, attrs: &[Attr], f: f64) {
        for &a in attrs {
            *self.get_mut(a) *= f;
        }
    }
    /// Raw capacities of a body with no wounds, shock or conditions.
    pub fn of_body(b: &Body) -> Capacities {
        Capacities {
            strength: b.grip_kg / REF_GRIP_KG,
            speed: b.sprint_m_s / REF_SPRINT_M_S,
            reaction: if b.reaction_ms > 0.0 { REF_REACTION_MS / b.reaction_ms } else { 0.0 },
            agility: b.agility,
            fine: b.fine_motor,
            endurance: b.endurance,
            speech: b.speech,
            cognition: b.cognition,
            vision: b.vision,
            hearing: math::clamp(1.0 - b.hearing_db / 100.0, 0.0, 1.0),
        }
    }
}

/// Conditions of p6 2.3. Declaration order is the sort order of outputs.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    Blinded,
    Prone,
    Grabbed,
    Poisoned,
    Exhausted,
}

impl Condition {
    pub const ALL: [Condition; 5] =
        [Condition::Blinded, Condition::Prone, Condition::Grabbed, Condition::Poisoned, Condition::Exhausted];
}

/// Highest exhaustion level; at it every motor skill is impossible ("collapsed") and the turn budget is 0.
pub const EXHAUSTED_MAX: u8 = 5;

/// State of one condition. `level` is 1, or 1..=5 for Exhausted. `until_s` None = until removed.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CondState {
    pub level: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_s: Option<f64>,
}

/// Damage kinds, also the index of `absorb_j` arrays.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DamageKind {
    Blunt,
    Cut,
    Pierce,
}

impl DamageKind {
    pub const ALL: [DamageKind; 3] = [DamageKind::Blunt, DamageKind::Cut, DamageKind::Pierce];
    pub fn index(self) -> usize {
        self as usize
    }
}

/// One wound. Belongs to the body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wound {
    pub id: WoundId,
    pub part: BodyPart,
    pub kind: DamageKind,
    /// 1..=5 (0 = no wound, never stored).
    pub severity: u8,
    /// Initial outward bleeding rate, ml/min.
    pub bleed_ml_min: f64,
    /// Seconds since infliction.
    pub age_s: f64,
}

/// \[NEW\] Care state of one wound, kept by the body subsystem (we-body request 4): healing progress
/// and a tourniquet. It lives in `Actor::wound_care` keyed by wound id, not on `Wound` itself, so that
/// adding it does not break code that builds `Wound` literals; an actor with no care entries keeps its
/// JSON bytes.
///
/// Effect on the part factor of the wound (`part_factors_of`): `WOUND_FACTOR[sev]` becomes
/// `WF + (1 - WF) * healed`; a tourniquet on a limb (arm or leg) makes that limb's factor 0 (no effect
/// on head, neck or trunk, where a tourniquet cannot go).
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WoundCare {
    /// Healing progress 0..=1.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub healed: f64,
    /// A tourniquet is on the limb of this wound.
    #[serde(default, skip_serializing_if = "is_false")]
    pub tourniquet: bool,
}

fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Arms and legs: the parts a tourniquet can go on.
pub fn is_limb(part: BodyPart) -> bool {
    matches!(part, BodyPart::LeftArm | BodyPart::RightArm | BodyPart::LeftLeg | BodyPart::RightLeg)
}

/// Vital status (p6 3.5).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VitalStatus {
    Ok,
    Wounded,
    Shock,
    Unconscious,
    Dead,
}

impl VitalStatus {
    /// Not dead and not unconscious.
    pub fn can_act(self) -> bool {
        !matches!(self, VitalStatus::Dead | VitalStatus::Unconscious)
    }
}

/// Memory: skills and knowledge levels 0..=100. Survives a body swap.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skills: BTreeMap<SkillId, u8>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub knowledge: BTreeMap<TopicId, u8>,
    /// \[NEW\] p6 8.6: fractional practice progress toward the next level, in thousandths of a level.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub progress: BTreeMap<SkillId, u16>,
}

impl Memory {
    pub fn skill(&self, s: SkillId) -> u8 {
        self.skills.get(&s).copied().unwrap_or(0)
    }
}

/// The actor sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Actor {
    pub id: ActorId,
    pub body: Body,
    #[serde(default)]
    pub memory: Memory,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wounds: Vec<Wound>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub conditions: BTreeMap<Condition, CondState>,
    /// 0..=blood_volume_l(body).
    #[serde(default)]
    pub blood_lost_l: f64,
    /// \[NEW\] p6 8.7: continuous fatigue 0..1 from exertion (the body subsystem sets it).
    #[serde(default)]
    pub fatigue: f64,
    /// \[NEW\] we-body request 4: healing and tourniquet state of wounds, by wound id. Every key must be
    /// the id of a wound in `wounds` (`validate`); `capacities` reads it through `part_factors_of`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wound_care: BTreeMap<WoundId, WoundCare>,
}

/// Highest skill or knowledge level.
pub const MAX_LEVEL: u8 = 100;

impl Actor {
    /// A fresh actor: no skills, wounds or conditions.
    pub fn new(id: ActorId, body: Body) -> Actor {
        Actor {
            id,
            body,
            memory: Memory::default(),
            wounds: Vec::new(),
            conditions: BTreeMap::new(),
            blood_lost_l: 0.0,
            fatigue: 0.0,
            wound_care: BTreeMap::new(),
        }
    }
    /// Builder: set a skill level (0..=100).
    pub fn with_skill(mut self, s: SkillId, level: u8) -> Result<Actor, CheckError> {
        check_level(level)?;
        self.memory.skills.insert(s, level);
        Ok(self)
    }
    /// Builder: set a knowledge level (0..=100).
    pub fn with_knowledge(mut self, t: TopicId, level: u8) -> Result<Actor, CheckError> {
        check_level(level)?;
        self.memory.knowledge.insert(t, level);
        Ok(self)
    }
    pub fn skill(&self, s: SkillId) -> u8 {
        self.memory.skill(s)
    }
    pub fn has(&self, c: Condition) -> bool {
        self.conditions.contains_key(&c)
    }
    pub fn exhausted_level(&self) -> u8 {
        self.conditions.get(&Condition::Exhausted).map_or(0, |c| c.level)
    }
    /// Validate a sheet from any source (levels, blood, fatigue, wounds).
    pub fn validate(&self) -> Result<(), CheckError> {
        self.body.validate()?;
        for &l in self.memory.skills.values().chain(self.memory.knowledge.values()) {
            check_level(l)?;
        }
        let lost = finite(self.blood_lost_l, "blood_lost_l")?;
        if lost < 0.0 || lost > blood_volume_l(&self.body) + 1e-9 {
            return Err(InvalidInput::new("blood_lost_l", InvalidReason::OutOfRange {
                lo: 0.0,
                hi: blood_volume_l(&self.body),
                got: lost,
            })
            .into());
        }
        crate::error::in_range(self.fatigue, 0.0, 1.0, "fatigue")?;
        for w in &self.wounds {
            if !(1..=5).contains(&w.severity) {
                return Err(InvalidInput::new("wound.severity", InvalidReason::OutOfRange {
                    lo: 1.0,
                    hi: 5.0,
                    got: f64::from(w.severity),
                })
                .into());
            }
            crate::error::non_negative(w.bleed_ml_min, "wound.bleed_ml_min")?;
            crate::error::non_negative(w.age_s, "wound.age_s")?;
        }
        for (id, care) in &self.wound_care {
            if !self.wounds.iter().any(|w| w.id == *id) {
                return Err(InvalidInput::new("wound_care", InvalidReason::Other("no wound with this id")).into());
            }
            crate::error::in_range(care.healed, 0.0, 1.0, "wound_care.healed")?;
        }
        Ok(())
    }
}

fn check_level(level: u8) -> Result<(), CheckError> {
    if level > MAX_LEVEL {
        return Err(InvalidInput::new("level", InvalidReason::OutOfRange {
            lo: 0.0,
            hi: 100.0,
            got: f64::from(level),
        })
        .into());
    }
    Ok(())
}

/// `make_actor` of p6 4: an actor with skills and knowledge, levels validated.
pub fn make_actor(
    id: ActorId,
    body: Body,
    skills: &[(SkillId, u8)],
    knowledge: &[(TopicId, u8)],
) -> Result<Actor, CheckError> {
    let mut a = Actor::new(id, body);
    for &(s, l) in skills {
        a = a.with_skill(s, l)?;
    }
    for &(t, l) in knowledge {
        a = a.with_knowledge(t, l)?;
    }
    Ok(a)
}

/// p6 3.18 `sheet(actor_id, age, skills, conditions)`: `make_actor(make_body(age))` (fitness 0, no
/// immunity, no overrides), then `add_condition` for each (condition, level), indefinite, applied in
/// sorted order so the result does not depend on the order given.
pub fn sheet(
    id: ActorId,
    age_years: f64,
    skills: &[(SkillId, u8)],
    conditions: &[(Condition, i32)],
) -> Result<Actor, CheckError> {
    let mut a = make_actor(id, Body::reference(age_years)?, skills, &[])?;
    let mut cs = conditions.to_vec();
    cs.sort_unstable();
    for (c, level) in cs {
        a = add_condition(&a, c, None, level)?;
    }
    Ok(a)
}

/// Same memory in another body; wounds, conditions, blood loss and fatigue stay with the old body.
pub fn with_body(actor: &Actor, body: Body) -> Actor {
    let mut a = Actor::new(actor.id, body);
    a.memory = actor.memory.clone();
    a
}

/// Level of a topic: the knowledge level, or for the topic of a skill (`TopicId::of_skill`) the higher
/// of that and the skill level (the explicit mapping of p6 7.15).
pub fn knows(actor: &Actor, topic: TopicId) -> u8 {
    let k = actor.memory.knowledge.get(&topic).copied().unwrap_or(0);
    let s = actor
        .memory
        .skills
        .iter()
        .filter(|(s, _)| TopicId::of_skill(**s) == topic)
        .map(|(_, &l)| l)
        .max()
        .unwrap_or(0);
    k.max(s)
}

/// Capacity factor of a part by the severity of a wound on it (p6 3.6).
pub const WOUND_FACTOR: [f64; 6] = [1.0, 0.97, 0.85, 0.55, 0.2, 0.0];
/// Capacity factor by ATLS shock class 0..=4 (p6 3.6).
pub const SHOCK_FACTOR: [f64; 5] = [1.0, 0.98, 0.9, 0.65, 0.3];
/// Capacity loss per exhaustion level (p6 3.6): strength, speed, endurance times max(1 - .15 L, 0).
pub const EXHAUSTION_STEP: f64 = 0.15;

/// Product of WOUND_FACTOR over the wounds of each part, in `BodyPart::ALL` order (default 1).
pub fn part_factors(wounds: &[Wound]) -> [f64; 8] {
    let mut f = [1.0; 8];
    for w in wounds {
        f[w.part as usize] *= WOUND_FACTOR[usize::from(w.severity.min(5))];
    }
    f
}

/// \[NEW\] Part factors of an actor's wounds with their care (`Actor::wound_care`, we-body request 4):
/// per wound `WF[sev] + (1 - WF[sev]) * healed`; a limb with a tourniquet on any of its wounds is 0.
/// Equals `part_factors(&actor.wounds)` when there is no care entry. A non-finite `healed` counts as 0.
pub fn part_factors_of(actor: &Actor) -> [f64; 8] {
    if actor.wound_care.is_empty() {
        return part_factors(&actor.wounds);
    }
    let mut f = [1.0; 8];
    let mut cut_off = [false; 8];
    for w in &actor.wounds {
        let wf = WOUND_FACTOR[usize::from(w.severity.min(5))];
        let care = actor.wound_care.get(&w.id).copied().unwrap_or_default();
        let healed = if care.healed.is_finite() { care.healed.clamp(0.0, 1.0) } else { 0.0 };
        f[w.part as usize] *= wf + (1.0 - wf) * healed;
        if care.tourniquet && is_limb(w.part) {
            cut_off[w.part as usize] = true;
        }
    }
    for (x, off) in f.iter_mut().zip(cut_off) {
        if off {
            *x = 0.0;
        }
    }
    f
}

/// Capacities of an actor (p6 3.6): body, wounds by part (with their care, `part_factors_of`), haemorrhagic shock, blindness, exhaustion.
/// Continuous fatigue (p6 8.7) is not a capacity loss: it acts through one channel only, the motor-skill
/// modifier `FATIGUE_MOD_FULL`, gated by `Rules::fatigue` in `Judge::compute_target`.
pub fn capacities(actor: &Actor) -> Capacities {
    let mut c = Capacities::of_body(&actor.body);
    if !actor.wounds.is_empty() {
        let f = part_factors_of(actor);
        let (la, ra) = (f[BodyPart::LeftArm as usize], f[BodyPart::RightArm as usize]);
        let (ll, rl) = (f[BodyPart::LeftLeg as usize], f[BodyPart::RightLeg as usize]);
        let head = f[BodyPart::Head as usize] * f[BodyPart::Neck as usize];
        let trunk = f[BodyPart::Chest as usize] * f[BodyPart::Abdomen as usize];
        c.strength *= (la + ra) / 2.0 * math::sqrt(trunk);
        c.fine *= la.max(ra);
        c.speed *= ll.min(rl);
        c.agility *= (ll + rl) / 2.0;
        c.endurance *= trunk;
        c.scale(&[Attr::Cognition, Attr::Vision, Attr::Hearing, Attr::Reaction, Attr::Speech], head);
    }
    let sc = shock_class(actor.blood_lost_l, &actor.body);
    if sc > 0 {
        c.scale(
            &[Attr::Strength, Attr::Speed, Attr::Agility, Attr::Reaction, Attr::Endurance, Attr::Cognition],
            SHOCK_FACTOR[usize::from(sc.min(4))],
        );
    }
    if actor.has(Condition::Blinded) {
        c.vision = 0.0;
    }
    if let Some(e) = actor.conditions.get(&Condition::Exhausted) {
        let f = (1.0 - EXHAUSTION_STEP * f64::from(e.level)).max(0.0);
        c.scale(&[Attr::Strength, Attr::Speed, Attr::Endurance], f);
    }
    c
}

/// Vital status (p6 3.5): severity 5 on head, neck or chest -> Dead; blood share >= .5 Dead, >= .4
/// Unconscious, >= .15 Shock; any wound Wounded; else Ok.
pub fn vital_status(actor: &Actor) -> VitalStatus {
    if actor
        .wounds
        .iter()
        .any(|w| w.severity >= 5 && matches!(w.part, BodyPart::Head | BodyPart::Neck | BodyPart::Chest))
    {
        return VitalStatus::Dead;
    }
    let vol = blood_volume_l(&actor.body);
    let share = if vol > 0.0 { actor.blood_lost_l / vol } else { 0.0 };
    if share >= 0.5 {
        VitalStatus::Dead
    } else if share >= 0.4 {
        VitalStatus::Unconscious
    } else if share >= 0.15 {
        VitalStatus::Shock
    } else if !actor.wounds.is_empty() {
        VitalStatus::Wounded
    } else {
        VitalStatus::Ok
    }
}

/// Not dead and not unconscious.
pub fn can_act(actor: &Actor) -> bool {
    vital_status(actor).can_act()
}

/// Add a condition (p6 3.8), returning the new actor.
///
/// * Exhausted: the level changes by `level` (may be negative), clamped to 0..=5; level 0 removes it.
/// * Others: level 1.
/// * Expiry (all conditions, fixes p6 7.8): the later of the old and new expiry is kept; None
///   (indefinite) wins.
pub fn add_condition(actor: &Actor, c: Condition, until_s: Option<f64>, level: i32) -> Result<Actor, CheckError> {
    if let Some(u) = until_s {
        finite(u, "until_s")?;
    }
    let mut out = actor.clone();
    let cur = out.conditions.get(&c).copied();
    let until = match (cur, until_s) {
        (None, u) => u,
        (Some(CondState { until_s: None, .. }), _) | (Some(_), None) => None,
        (Some(CondState { until_s: Some(a), .. }), Some(b)) => Some(a.max(b)),
    };
    if c == Condition::Exhausted {
        let total = i32::from(cur.map_or(0, |s| s.level)).saturating_add(level).clamp(0, i32::from(EXHAUSTED_MAX));
        if total == 0 {
            out.conditions.remove(&c);
        } else {
            out.conditions.insert(c, CondState { level: total as u8, until_s: until });
        }
    } else {
        out.conditions.insert(c, CondState { level: 1, until_s: until });
    }
    Ok(out)
}

/// Remove a condition.
pub fn remove_condition(actor: &Actor, c: Condition) -> Actor {
    let mut out = actor.clone();
    out.conditions.remove(&c);
    out
}

/// Keep conditions with `until_s` None or later than `now_s` (they expire at equality).
pub fn expire_conditions(actor: &Actor, now_s: f64) -> Result<Actor, CheckError> {
    finite(now_s, "now_s")?;
    let mut out = actor.clone();
    out.conditions.retain(|_, s| s.until_s.is_none_or(|u| u > now_s));
    Ok(out)
}

/// \[NEW\] p6 8.7 pain: check penalty per wound severity, summed and capped. // [unverified]
pub const PAIN_BY_SEVERITY: [f64; 6] = [0.0, 0.0, -3.0, -10.0, -15.0, -20.0];
/// \[NEW\] Most pain can take off a check.
pub const PAIN_CAP: f64 = -30.0;

/// \[NEW\] p6 8.7: pain modifier of an actor's wounds, reduced by composure (acting through pain):
/// sum(PAIN_BY_SEVERITY) capped at -30, times (1 - composure/200). Healing wounds should be removed or
/// downgraded by the body subsystem.
pub fn pain_modifier(actor: &Actor) -> f64 {
    let raw: f64 = actor.wounds.iter().map(|w| PAIN_BY_SEVERITY[usize::from(w.severity.min(5))]).sum();
    let raw = raw.max(PAIN_CAP);
    let composure = f64::from(actor.skill(SkillId::COMPOSURE));
    raw * (1.0 - composure / 200.0)
}

/// \[NEW\] p6 8.7: fatigue modifier of motor skills, -20 at full fatigue. // [unverified]
pub const FATIGUE_MOD_FULL: f64 = -20.0;

/// \[NEW\] Re-export of the blood helpers next to the actor (they read `actor.body`).
pub fn blood_share_lost(actor: &Actor) -> f64 {
    let vol = body_ref::blood_volume_l(&actor.body);
    if vol > 0.0 {
        actor.blood_lost_l / vol
    } else {
        1.0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use we_core::id::PersonId;

    pub(crate) fn pid(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    pub(crate) fn adult(n: u64) -> Actor {
        Actor::new(pid(n), Body::reference(30.0).unwrap())
    }

    fn wound(part: BodyPart, sev: u8) -> Wound {
        Wound { id: <WoundId as crate::ids::WoundIds>::derived((part, sev)), part, kind: DamageKind::Cut, severity: sev, bleed_ml_min: 0.0, age_s: 0.0 }
    }

    #[test]
    fn reference_capacities() {
        let c = capacities(&adult(1));
        assert!((c.strength - 41.6667 / 41.0).abs() < 1e-12);
        assert!((c.reaction - 240.0 / 245.0).abs() < 1e-12);
        assert!((c.hearing - (1.0 - 0.033333)).abs() < 1e-12);
    }

    /// we-body request 4: healing and tourniquets act on capacities through `Actor::wound_care`.
    #[test]
    fn wound_care_heals_and_tourniquet_cuts_off_limb() {
        let base = capacities(&adult(1));
        let mut a = adult(1);
        let arm = wound(BodyPart::LeftArm, 3);
        let arm2 = wound(BodyPart::RightArm, 3);
        a.wounds.push(arm.clone());
        a.wounds.push(arm2.clone());
        let raw = capacities(&a);
        assert!((raw.fine - base.fine * 0.55).abs() < 1e-12);
        // Half healed: factor .55 + .45 * .5 = .775 on that arm.
        a.wound_care.insert(arm.id, WoundCare { healed: 0.5, tourniquet: false });
        a.wound_care.insert(arm2.id, WoundCare { healed: 0.5, tourniquet: false });
        a.validate().unwrap();
        let c = capacities(&a);
        assert!((c.fine - base.fine * 0.775).abs() < 1e-12, "{} {}", c.fine, base.fine);
        assert!((c.strength - base.strength * 0.775).abs() < 1e-12);
        // Fully healed = no loss.
        a.wound_care.insert(arm.id, WoundCare { healed: 1.0, tourniquet: false });
        a.wound_care.insert(arm2.id, WoundCare { healed: 1.0, tourniquet: false });
        assert!((capacities(&a).fine - base.fine).abs() < 1e-12);

        // A tourniquet on a leg: that leg is 0, so speed (min of legs) is 0, agility halves.
        let mut b = adult(2);
        let leg = wound(BodyPart::LeftLeg, 1);
        b.wounds.push(leg.clone());
        b.wound_care.insert(leg.id, WoundCare { healed: 0.0, tourniquet: true });
        let c = capacities(&b);
        assert_eq!(c.speed, 0.0);
        assert!((c.agility - base.agility * 0.5).abs() < 1e-12);
        assert_eq!(part_factors_of(&b)[BodyPart::LeftLeg as usize], 0.0);
        // Not on the head: a tourniquet flag there changes nothing.
        let mut h = adult(3);
        let head = wound(BodyPart::Head, 2);
        h.wounds.push(head.clone());
        let before = capacities(&h);
        h.wound_care.insert(head.id, WoundCare { healed: 0.0, tourniquet: true });
        assert_eq!(capacities(&h), before);
        // No care entries: the same as part_factors.
        assert_eq!(part_factors_of(&adult(4)), part_factors(&[]));
    }

    #[test]
    fn wound_care_serde_and_validation() {
        let mut a = adult(1);
        let w = wound(BodyPart::LeftArm, 2);
        a.wounds.push(w.clone());
        // No care: the field is skipped, so existing sheets keep their bytes.
        let plain = serde_json::to_string(&a).unwrap();
        assert!(!plain.contains("wound_care"));
        let back: Actor = serde_json::from_str(&plain).unwrap();
        assert_eq!(back, a);
        a.wound_care.insert(w.id, WoundCare { healed: 0.25, tourniquet: true });
        let s = serde_json::to_string(&a).unwrap();
        let back: Actor = serde_json::from_str(&s).unwrap();
        assert_eq!(back, a);
        // Default fields are skipped inside a care entry too.
        a.wound_care.insert(w.id, WoundCare::default());
        assert!(serde_json::to_string(&a).unwrap().contains("\"wound_care\":{"));
        // Out-of-range healing and an entry without its wound are refused.
        a.wound_care.insert(w.id, WoundCare { healed: 1.5, tourniquet: false });
        assert!(a.validate().is_err());
        a.wound_care.insert(w.id, WoundCare { healed: f64::NAN, tourniquet: false });
        assert!(a.validate().is_err());
        let mut o = adult(2);
        o.wound_care.insert(w.id, WoundCare::default());
        assert!(o.validate().is_err());
    }

    #[test]
    fn wounds_shock_conditions() {
        let mut a = adult(1);
        a.wounds.push(wound(BodyPart::LeftArm, 4));
        a.wounds.push(wound(BodyPart::RightArm, 4));
        let c = capacities(&a);
        let base = capacities(&adult(1));
        assert!((c.strength - base.strength * 0.2).abs() < 1e-12);
        assert!((c.fine - base.fine * 0.2).abs() < 1e-12);
        assert_eq!(vital_status(&a), VitalStatus::Wounded);
        a.wounds.push(wound(BodyPart::Neck, 5));
        assert_eq!(vital_status(&a), VitalStatus::Dead);
        let mut b = adult(2);
        let vol = blood_volume_l(&b.body);
        b.blood_lost_l = 0.2 * vol;
        assert_eq!(vital_status(&b), VitalStatus::Shock);
        assert!((capacities(&b).cognition - base.cognition * 0.9).abs() < 1e-12);
        b.blood_lost_l = 0.42 * vol;
        assert_eq!(vital_status(&b), VitalStatus::Unconscious);
        b.blood_lost_l = 0.5 * vol;
        assert_eq!(vital_status(&b), VitalStatus::Dead);
        let blind = add_condition(&adult(3), Condition::Blinded, None, 1).unwrap();
        assert_eq!(capacities(&blind).vision, 0.0);
        let ex = add_condition(&adult(3), Condition::Exhausted, None, 2).unwrap();
        assert!((capacities(&ex).speed - base.speed * 0.7).abs() < 1e-12);
    }

    #[test]
    fn condition_rules() {
        let a = adult(1);
        // expiry at equality (p6 6.41)
        let p = add_condition(&a, Condition::Prone, Some(100.0), 1).unwrap();
        assert!(expire_conditions(&p, 99.0).unwrap().has(Condition::Prone));
        assert!(!expire_conditions(&p, 100.0).unwrap().has(Condition::Prone));
        // later expiry kept; indefinite wins
        let p2 = add_condition(&p, Condition::Prone, Some(50.0), 1).unwrap();
        assert_eq!(p2.conditions[&Condition::Prone].until_s, Some(100.0));
        let p3 = add_condition(&p2, Condition::Prone, None, 1).unwrap();
        assert_eq!(p3.conditions[&Condition::Prone].until_s, None);
        // exhaustion accumulates, clamps, removes at 0, keeps the later expiry (fixes p6 7.8)
        let e = add_condition(&a, Condition::Exhausted, Some(10.0), 3).unwrap();
        let e = add_condition(&e, Condition::Exhausted, Some(5.0), 4).unwrap();
        assert_eq!(e.conditions[&Condition::Exhausted], CondState { level: 5, until_s: Some(10.0) });
        let e = add_condition(&e, Condition::Exhausted, None, -5).unwrap();
        assert!(!e.has(Condition::Exhausted));
        assert!(add_condition(&a, Condition::Prone, Some(f64::NAN), 1).is_err());
        assert!(expire_conditions(&a, f64::INFINITY).is_err());
        assert!(!remove_condition(&p, Condition::Prone).has(Condition::Prone));
    }

    #[test]
    fn memory_survives_body_swap() {
        let t = TopicId::named("anatomy");
        let a = make_actor(pid(1), Body::reference(35.0).unwrap(), &[(SkillId::MELEE, 80)], &[(t, 100)]).unwrap();
        let mut hurt = a.clone();
        hurt.wounds.push(wound(BodyPart::Chest, 2));
        let baby = with_body(&hurt, Body::reference(0.2).unwrap());
        assert!(baby.wounds.is_empty());
        assert_eq!(knows(&baby, t), 100);
        assert_eq!(knows(&baby, TopicId::of_skill(SkillId::MELEE)), 80);
        assert_eq!(knows(&baby, TopicId::named("melee")), 0);
        assert!(make_actor(pid(1), Body::reference(35.0).unwrap(), &[(SkillId::MELEE, 101)], &[]).is_err());
    }

    #[test]
    fn pain_and_fatigue() {
        let mut a = adult(1);
        assert_eq!(pain_modifier(&a), 0.0);
        for _ in 0..4 {
            a.wounds.push(wound(BodyPart::LeftLeg, 4));
        }
        assert_eq!(pain_modifier(&a), -30.0);
        let stoic = a.clone().with_skill(SkillId::COMPOSURE, 100).unwrap();
        assert_eq!(pain_modifier(&stoic), -15.0);
        let mut f = adult(2);
        f.fatigue = 1.0;
        // one channel only: fatigue is a modifier, never a capacity loss
        assert_eq!(capacities(&f), capacities(&adult(2)));
        f.validate().unwrap();
        f.fatigue = 2.0;
        assert!(f.validate().is_err());
    }

    #[test]
    fn sheet_bridge_and_exhaustion_saturates() {
        let s = sheet(pid(3), 30.0, &[(SkillId::MELEE, 40)], &[(Condition::Exhausted, 2), (Condition::Prone, 1), (Condition::Exhausted, 1)]).unwrap();
        let t = sheet(pid(3), 30.0, &[(SkillId::MELEE, 40)], &[(Condition::Exhausted, 1), (Condition::Exhausted, 2), (Condition::Prone, 1)]).unwrap();
        assert_eq!(s, t);
        assert_eq!(s.exhausted_level(), 3);
        assert!(s.has(Condition::Prone));
        assert_eq!(s.skill(SkillId::MELEE), 40);
        assert_eq!(s.body, Body::reference(30.0).unwrap());
        assert!(sheet(pid(3), 130.0, &[], &[]).is_err());
        // huge levels saturate instead of wrapping
        let one = add_condition(&adult(4), Condition::Exhausted, None, 1).unwrap();
        assert_eq!(add_condition(&one, Condition::Exhausted, None, i32::MAX).unwrap().exhausted_level(), EXHAUSTED_MAX);
        assert!(!add_condition(&one, Condition::Exhausted, None, i32::MIN).unwrap().has(Condition::Exhausted));
    }

    #[test]
    fn serde_round_trip() {
        let a = add_condition(&adult(5), Condition::Exhausted, Some(3.0), 2).unwrap();
        let j = serde_json::to_string(&a).unwrap();
        let back: Actor = serde_json::from_str(&j).unwrap();
        assert_eq!(a, back);
    }
}
