//! Attitude and persuasion (p6 3.16). A refusal stands until something new is put on the table;
//! grounds have a kind and a weight; repeated attempts get harder; pressure costs attitude.

use crate::actor::{capacities, Actor};
use crate::contests::{speech_barrier, Barrier};
use crate::dice::{DiceSource, RollKey};
use crate::error::{clamp_finite, CheckError};
use crate::ids::{GroundId, TopicId};
use crate::judge::Judge;
use crate::resolve::{CheckCtx, CheckResult};
use crate::skills::skill_capacity;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::id::ActorId;
use we_core::math;
use we_core::scale::SkillId;

/// Kind of a ground; the value is its worth at weight 1.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroundKind {
    Argument,
    Benefit,
    Pressure,
}

impl GroundKind {
    /// argument 30, benefit 35, pressure 25.
    pub fn worth(self) -> f64 {
        match self {
            GroundKind::Argument => 30.0,
            GroundKind::Benefit => 35.0,
            GroundKind::Pressure => 25.0,
        }
    }
}

/// Weights below this are not reasons and buy no new attempt.
pub const MIN_WEIGHT: f64 = 0.1;
/// Target penalty per earlier attempt on the topic.
pub const REPEAT_PENALTY: f64 = 8.0;
/// Past this raw modifier no words help: refused without a roll.
pub const HOPELESS_MOD: f64 = -60.0;
/// After these attempts only a strictly stronger ground reopens the topic.
pub const FREE_ATTEMPTS: u32 = 3;
/// Attitude lost per unit of pressure weight.
pub const PRESSURE_COST: f64 = 15.0;
/// Attitude gained per unit of benefit weight on success.
pub const BENEFIT_GAIN: f64 = 2.0;

/// One ground put forward.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ground {
    pub kind: GroundKind,
    pub id: GroundId,
    /// 0..1, quantised to 0.1.
    pub weight: f64,
}

/// What is asked: a topic and its cost to the listener (0..100, default 50).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub topic: TopicId,
    pub cost: f64,
}

/// The standing refusal of a topic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Refusal {
    pub used: BTreeSet<GroundId>,
    pub attempts: u32,
    /// Strongest rejected weight per kind.
    pub best: BTreeMap<GroundKind, f64>,
}

/// What an agreement was bought with.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgreedBy {
    Goodwill,
    Ground(GroundKind),
}

/// A standing agreement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agreement {
    pub by: Vec<AgreedBy>,
    pub coerced: bool,
    pub cost: f64,
}

/// A listener's stance toward one persuader.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Attitude {
    /// -100..=100.
    pub value: i8,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub refusals: BTreeMap<TopicId, Refusal>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agreed: BTreeMap<TopicId, Agreement>,
}

impl Attitude {
    pub fn new(value: i32) -> Attitude {
        Attitude { value: value.clamp(-100, 100) as i8, ..Attitude::default() }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersuadeOutcome {
    Agreed,
    AlreadyAgreed,
    Refused,
    RefusedNoNewGrounds,
    CannotCommunicate,
}

/// Why a persuasion ended as it did, when it was not a roll.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersuadeReason {
    Barrier(Barrier),
    Hopeless,
    SpeakerCannotSpeak,
}

/// Result of one persuasion attempt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersuadeResult {
    pub persuader: ActorId,
    pub target: ActorId,
    pub topic: TopicId,
    pub key: RollKey,
    pub outcome: PersuadeOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<PersuadeReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckResult>,
    pub new_grounds: Vec<GroundId>,
}

impl PersuadeResult {
    pub fn agreed(&self) -> bool {
        matches!(self.outcome, PersuadeOutcome::Agreed | PersuadeOutcome::AlreadyAgreed)
    }
}

/// Weights quantised to .1; the same id with different content is an error (in any order); weights
/// below .1 dropped; sorted by id.
pub fn clean_grounds(grounds: &[Ground]) -> Result<Vec<Ground>, CheckError> {
    let mut seen: BTreeMap<GroundId, Ground> = BTreeMap::new();
    for g in grounds {
        let w = math::round_to(clamp_finite(g.weight, 0.0, 1.0, "ground.weight")?, 1);
        let item = Ground { weight: w, ..*g };
        if let Some(prev) = seen.get(&g.id) {
            if *prev != item {
                return Err(CheckError::GroundConflict(g.id));
            }
            continue;
        }
        seen.insert(g.id, item);
    }
    Ok(seen.into_values().filter(|g| g.weight >= MIN_WEIGHT).collect())
}

fn best_of(items: &[Ground]) -> BTreeMap<GroundKind, f64> {
    let mut best = BTreeMap::new();
    for g in items {
        let e = best.entry(g.kind).or_insert(0.0f64);
        *e = e.max(g.weight);
    }
    best
}

/// Per kind only the strongest ground counts: ten weak arguments are not one strong one.
fn bonus(fresh: &[Ground]) -> f64 {
    best_of(fresh).iter().map(|(k, w)| k.worth() * w).sum()
}

/// A new ground may not be weaker than what was rejected in its kind; after the free attempts it must
/// be strictly stronger.
fn admissible(fresh: Vec<Ground>, record: Option<&Refusal>) -> Vec<Ground> {
    let Some(r) = record else { return fresh };
    let strict = r.attempts >= FREE_ATTEMPTS;
    fresh
        .into_iter()
        .filter(|g| {
            let rejected = r.best.get(&g.kind).copied().unwrap_or(0.0);
            if strict {
                g.weight > rejected
            } else {
                g.weight >= rejected
            }
        })
        .collect()
}

impl Judge {
    /// One persuasion attempt (p6 3.16). Returns the result and the new attitude; the input is untouched.
    #[allow(clippy::too_many_arguments)]
    pub fn persuade(
        &self,
        persuader: &Actor,
        target: &Actor,
        attitude: &Attitude,
        ask: &Ask,
        grounds: &[Ground],
        src: &DiceSource,
        key: &RollKey,
    ) -> Result<(PersuadeResult, Attitude), CheckError> {
        let topic = ask.topic;
        let cost = clamp_finite(ask.cost, 0.0, 100.0, "ask.cost")?;
        let grounds = clean_grounds(grounds)?;
        let mut state = attitude.clone();
        let mut out = PersuadeResult {
            persuader: persuader.id,
            target: target.id,
            topic,
            key: *key,
            outcome: PersuadeOutcome::Refused,
            reason: None,
            check: None,
            new_grounds: Vec::new(),
        };
        let done = |mut out: PersuadeResult, o: PersuadeOutcome, r: Option<PersuadeReason>, s: Attitude| {
            out.outcome = o;
            out.reason = r;
            Ok((out, s))
        };
        if let Some(b) = speech_barrier(persuader, target) {
            return done(out, PersuadeOutcome::CannotCommunicate, Some(PersuadeReason::Barrier(b)), state);
        }
        if let Some(deal) = state.agreed.get(&topic) {
            if cost <= deal.cost {
                return done(out, PersuadeOutcome::AlreadyAgreed, None, state);
            }
        }
        let record = state.refusals.get(&topic).cloned();
        let used: BTreeSet<GroundId> = record.as_ref().map(|r| r.used.clone()).unwrap_or_default();
        let fresh = admissible(grounds.into_iter().filter(|g| !used.contains(&g.id)).collect(), record.as_ref());
        out.new_grounds = fresh.iter().map(|g| g.id).collect();
        if record.is_some() && fresh.is_empty() {
            return done(out, PersuadeOutcome::RefusedNoNewGrounds, None, state);
        }
        if record.is_none() && fresh.is_empty() {
            if cost <= f64::from(state.value.max(0)) / 2.0 {
                state.agreed.insert(topic, Agreement { by: vec![AgreedBy::Goodwill], coerced: false, cost });
                return done(out, PersuadeOutcome::Agreed, None, state);
            }
            state.refusals.insert(topic, Refusal { used: BTreeSet::new(), attempts: 1, best: BTreeMap::new() });
            return done(out, PersuadeOutcome::Refused, None, state);
        }
        let attempt = record.as_ref().map_or(0, |r| r.attempts);
        let insight = f64::from(target.skill(SkillId::INSIGHT));
        let insight_eff = if self.rules.insight_capacity_resist {
            // Fix p6 7.7: a drunk or concussed listener resists less.
            let cap = skill_capacity(self.skills.get(SkillId::INSIGHT)?, &capacities(target));
            insight * cap.min(1.0)
        } else {
            insight
        };
        let resist = 0.2 * insight_eff + REPEAT_PENALTY * f64::from(attempt);
        let raw = 0.3 * f64::from(state.value) + bonus(&fresh) - 0.6 * cost - resist;
        let best = best_of(&fresh);
        let pressure = best.get(&GroundKind::Pressure).copied().unwrap_or(0.0);
        let benefit = best.get(&GroundKind::Benefit).copied().unwrap_or(0.0);
        let refuse = |state: &mut Attitude| {
            let mut merged = record.as_ref().map(|r| r.best.clone()).unwrap_or_default();
            for (k, w) in &best {
                let e = merged.entry(*k).or_insert(0.0);
                *e = e.max(*w);
            }
            let mut used2 = used.clone();
            used2.extend(fresh.iter().map(|g| g.id));
            state.refusals.insert(topic, Refusal { used: used2, attempts: attempt + 1, best: merged });
        };
        let shift = |v: i8, d: f64| math::clamp(math::round_half_even(f64::from(v) + d), -100.0, 100.0) as i8;
        if raw < HOPELESS_MOD {
            state.value = shift(state.value, -PRESSURE_COST * pressure);
            refuse(&mut state);
            return done(out, PersuadeOutcome::Refused, Some(PersuadeReason::Hopeless), state);
        }
        let c = self.check(persuader, SkillId::PERSUASION, src, &key.sub((target.id, topic, attempt)), &CheckCtx::default().with_modifier(raw))?;
        if !c.possible() {
            out.check = Some(c);
            return done(out, PersuadeOutcome::CannotCommunicate, Some(PersuadeReason::SpeakerCannotSpeak), state);
        }
        let ok = c.success();
        out.check = Some(c);
        state.value = shift(state.value, -PRESSURE_COST * pressure + if ok { BENEFIT_GAIN * benefit } else { 0.0 });
        if ok {
            state.refusals.remove(&topic);
            let by: BTreeSet<GroundKind> = fresh.iter().map(|g| g.kind).collect();
            state.agreed.insert(topic, Agreement { by: by.into_iter().map(AgreedBy::Ground).collect(), coerced: pressure > 0.0, cost });
            return done(out, PersuadeOutcome::Agreed, None, state);
        }
        refuse(&mut state);
        done(out, PersuadeOutcome::Refused, None, state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::tests::*;
    use crate::body_ref::Body;
    use crate::dice::DiceScope;
    use we_core::id::WorldSeed;

    fn src(n: u64) -> DiceSource {
        DiceSource::new(WorldSeed(n), DiceScope::Social)
    }
    fn g(kind: GroundKind, name: &str, w: f64) -> Ground {
        Ground { kind, id: GroundId::named(name), weight: w }
    }
    fn ask(cost: f64) -> Ask {
        Ask { topic: TopicId::named("loan"), cost }
    }

    #[test]
    fn refusals_stand() {
        let j = Judge::standard();
        let p = adult(1).with_skill(SkillId::PERSUASION, 60).unwrap();
        let t = adult(2);
        let a0 = Attitude::new(0);
        let (r, a1) = j.persuade(&p, &t, &a0, &ask(50.0), &[], &src(1), &RollKey::new(0u64)).unwrap();
        assert_eq!(r.outcome, PersuadeOutcome::Refused);
        assert!(r.check.is_none());
        assert_eq!(a0, Attitude::new(0)); // input untouched
        for i in 1..10u64 {
            let (r, _) = j.persuade(&p, &t, &a1, &ask(50.0), &[], &src(1), &RollKey::new(i)).unwrap();
            assert_eq!(r.outcome, PersuadeOutcome::RefusedNoNewGrounds);
            assert!(r.check.is_none());
        }
        // a spent ground cannot be reused
        let arg = g(GroundKind::Argument, "a1", 0.5);
        let (r, a2) = j.persuade(&p, &t, &Attitude::new(-100), &ask(100.0), &[arg], &src(1), &RollKey::new(1u64)).unwrap();
        assert_eq!(r.outcome, PersuadeOutcome::Refused);
        let (r, _) = j.persuade(&p, &t, &a2, &ask(100.0), &[arg], &src(1), &RollKey::new(2u64)).unwrap();
        assert_eq!(r.outcome, PersuadeOutcome::RefusedNoNewGrounds);
        // weaker ground after a stronger rejected one
        let weak = g(GroundKind::Argument, "a2", 0.3);
        let (r, _) = j.persuade(&p, &t, &a2, &ask(100.0), &[weak], &src(1), &RollKey::new(3u64)).unwrap();
        assert_eq!(r.outcome, PersuadeOutcome::RefusedNoNewGrounds);
    }

    #[test]
    fn benefit_flips_and_weights() {
        let j = Judge::standard();
        let p = adult(1).with_skill(SkillId::PERSUASION, 50).unwrap();
        let t = adult(2).with_skill(SkillId::INSIGHT, 30).unwrap();
        let base = Attitude::new(0);
        let count = |gr: &[Ground]| {
            (0..500u64)
                .filter(|&i| j.persuade(&p, &t, &base, &ask(50.0), gr, &src(2), &RollKey::new(i)).unwrap().0.agreed())
                .count()
        };
        let strong = count(&[g(GroundKind::Benefit, "b", 1.0)]);
        let weak = count(&[g(GroundKind::Argument, "x", 0.1)]);
        assert!(strong > weak + 100, "{strong} {weak}");
        // p6 6.47: after a refusal, a new benefit 1.0 flips > 200 of 500
        let p60 = adult(1).with_skill(SkillId::PERSUASION, 60).unwrap();
        let (_, refused) = j.persuade(&p60, &t, &base, &ask(50.0), &[], &src(2), &RollKey::new("first")).unwrap();
        let flips = (0..500u64)
            .filter(|&i| j.persuade(&p60, &t, &refused, &ask(50.0), &[g(GroundKind::Benefit, "b", 1.0)], &src(2), &RollKey::new(i)).unwrap().0.agreed())
            .count();
        assert!(flips > 200, "{flips}");
        // weight 0 buys nothing: same as no grounds (refused, no roll)
        let (r, _) = j.persuade(&p, &t, &base, &ask(50.0), &[g(GroundKind::Benefit, "z", 0.0)], &src(2), &RollKey::new(0u64)).unwrap();
        assert!(r.check.is_none() && r.new_grounds.is_empty());
        // 20 equal arguments give the same target as one
        let one = j.persuade(&p, &t, &base, &ask(50.0), &[g(GroundKind::Argument, "a0", 0.5)], &src(2), &RollKey::new(0u64)).unwrap().0;
        let many: Vec<Ground> = (0..20).map(|i| g(GroundKind::Argument, &format!("a{i}"), 0.5)).collect();
        let twenty = j.persuade(&p, &t, &base, &ask(50.0), &many, &src(2), &RollKey::new(0u64)).unwrap().0;
        assert_eq!(one.check.unwrap().plan.target, twenty.check.unwrap().plan.target);
    }

    #[test]
    fn goodwill_pressure_baby() {
        let j = Judge::standard();
        let p = adult(1).with_skill(SkillId::PERSUASION, 50).unwrap();
        let t = adult(2);
        let (r, a) = j.persuade(&p, &t, &Attitude::new(60), &ask(10.0), &[], &src(3), &RollKey::new(0u64)).unwrap();
        assert_eq!(r.outcome, PersuadeOutcome::Agreed);
        assert_eq!(a.agreed[&ask(10.0).topic].by, vec![AgreedBy::Goodwill]);
        // small yes is not a big yes
        let (r2, _) = j.persuade(&p, &t, &a, &ask(10.0), &[], &src(3), &RollKey::new(1u64)).unwrap();
        assert_eq!(r2.outcome, PersuadeOutcome::AlreadyAgreed);
        let (r3, _) = j.persuade(&p, &t, &a, &ask(90.0), &[], &src(3), &RollKey::new(2u64)).unwrap();
        assert_ne!(r3.outcome, PersuadeOutcome::AlreadyAgreed);
        // pressure 1.0 from 20 -> value <= 7
        let (_, a) = j.persuade(&p, &t, &Attitude::new(20), &ask(50.0), &[g(GroundKind::Pressure, "threat", 1.0)], &src(3), &RollKey::new(3u64)).unwrap();
        assert!(a.value <= 7, "{}", a.value);
        // a baby persuader cannot communicate and records no refusal
        let baby = Actor::new(pid(5), Body::reference(1.0).unwrap()).with_skill(SkillId::PERSUASION, 100).unwrap();
        let (r, a) = j.persuade(&baby, &t, &Attitude::new(0), &ask(50.0), &[g(GroundKind::Argument, "x", 1.0)], &src(3), &RollKey::new(4u64)).unwrap();
        assert_eq!(r.outcome, PersuadeOutcome::CannotCommunicate);
        assert!(a.refusals.is_empty());
    }

    #[test]
    fn grinding_a_hostile_target_fails() {
        let j = Judge::standard();
        let t = adult(2);
        for level in [100u8, 40] {
            let p = adult(1).with_skill(SkillId::PERSUASION, level).unwrap();
            for seed in 0..300u64 {
                let mut a = Attitude::new(-100);
                let mut rolls = 0;
                for i in 0..30 {
                    let gr = [g(GroundKind::Argument, &format!("w{i}"), 0.1)];
                    let (r, next) = j.persuade(&p, &t, &a, &ask(100.0), &gr, &src(seed), &RollKey::new(i as u64)).unwrap();
                    assert!(!r.agreed());
                    if r.check.is_some() {
                        rolls += 1;
                    }
                    a = next;
                }
                assert!(rolls <= 3);
            }
        }
    }

    #[test]
    fn duplicate_ids() {
        let a = g(GroundKind::Argument, "same", 0.5);
        let b = g(GroundKind::Argument, "same", 0.7);
        assert!(clean_grounds(&[a, b]).is_err());
        assert!(clean_grounds(&[b, a]).is_err());
        assert_eq!(clean_grounds(&[a, a]).unwrap().len(), 1);
        assert!(clean_grounds(&[Ground { weight: f64::NAN, ..a }]).is_err());
    }

    #[test]
    fn concussed_listener_resists_less() {
        // fix p6 7.7
        let j = Judge::standard();
        let p = adult(1).with_skill(SkillId::PERSUASION, 50).unwrap();
        let sharp = adult(2).with_skill(SkillId::INSIGHT, 100).unwrap();
        let mut dazed = sharp.clone();
        dazed.wounds.push(crate::actor::Wound {
            id: <crate::ids::WoundId as crate::ids::WoundIds>::derived(9u64),
            part: we_core::scale::BodyPart::Head,
            kind: crate::actor::DamageKind::Blunt,
            severity: 3,
            bleed_ml_min: 0.0,
            age_s: 0.0,
        });
        let gr = [g(GroundKind::Argument, "a", 0.5)];
        let t1 = j.persuade(&p, &sharp, &Attitude::new(0), &ask(50.0), &gr, &src(4), &RollKey::new(0u64)).unwrap().0.check.unwrap().plan.target;
        let t2 = j.persuade(&p, &dazed, &Attitude::new(0), &ask(50.0), &gr, &src(4), &RollKey::new(0u64)).unwrap().0.check.unwrap().plan.target;
        assert!(t2 > t1);
        let jp = Judge::python_parity();
        let t3 = jp.persuade(&p, &sharp, &Attitude::new(0), &ask(50.0), &gr, &src(4), &RollKey::new(0u64)).unwrap().0.check.unwrap().plan.target;
        let t4 = jp.persuade(&p, &dazed, &Attitude::new(0), &ask(50.0), &gr, &src(4), &RollKey::new(0u64)).unwrap().0.check.unwrap().plan.target;
        assert_eq!(t3, t4);
    }
}
