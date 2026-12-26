//! Contests (p6 3.13 second half): stealth vs attention, lie vs insight, force vs force; the speech
//! barrier shared with persuasion.

use crate::actor::{can_act, capacities, Actor};
use crate::body_ref::{G, REF_GRIP_KG, REF_MASS_KG};
use crate::dice::{DiceSource, RollKey};
use crate::error::{clamp_finite, CheckError};
use crate::judge::Judge;
use crate::resolve::{opposed, CheckCtx, CheckResult, Env, Tool};
use crate::senses::{attention_info, Passive, Signal, MIN_COGNITION, MIN_SPEECH};
use serde::{Deserialize, Serialize};
use we_core::id::ActorId;
use we_core::math;
use we_core::scale::{Degree, SkillId};

/// Kinds of contest (for events and observation).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContestKind {
    Stealth,
    Lie,
    Force,
}

/// Result of stealth vs attention.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StealthResult {
    pub hider: ActorId,
    pub observer: ActorId,
    pub key: RollKey,
    pub hide: CheckResult,
    pub active: bool,
    pub detected: bool,
    /// True when no sense of the observer could reach the hider at all.
    pub undetectable: bool,
    /// The observer's search check (active only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seek: Option<CheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passive: Option<Passive>,
}

/// Why spoken words cannot pass between two actors.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Barrier {
    SpeakerDown,
    ListenerDown,
    SpeakerCannotSpeak,
    ListenerCannotHear,
    ListenerCannotUnderstand,
}

/// The first barrier between a speaker and a listener, or None.
pub fn speech_barrier(speaker: &Actor, listener: &Actor) -> Option<Barrier> {
    if !can_act(speaker) {
        return Some(Barrier::SpeakerDown);
    }
    if !can_act(listener) {
        return Some(Barrier::ListenerDown);
    }
    let (said, heard) = (capacities(speaker), capacities(listener));
    if said.speech < MIN_SPEECH || said.cognition < MIN_COGNITION {
        return Some(Barrier::SpeakerCannotSpeak);
    }
    if heard.hearing <= 0.0 {
        return Some(Barrier::ListenerCannotHear);
    }
    if heard.cognition < MIN_COGNITION {
        return Some(Barrier::ListenerCannotUnderstand);
    }
    None
}

/// Result of a lie vs insight contest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LieResult {
    pub liar: ActorId,
    pub listener: ActorId,
    pub key: RollKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrier: Option<Barrier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lie: Option<CheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<CheckResult>,
    pub believed: bool,
}

/// Grip-derived pushing force with a mild mass leverage term: strength * 41 * g * (mass/70)^(1/3)
/// (adult 30 -> 402.02 N).
pub fn effective_force_n(actor: &Actor) -> f64 {
    capacities(actor).strength * REF_GRIP_KG * G * math::cbrt(actor.body.mass_kg / REF_MASS_KG)
}

/// Force ratio at or above which physics decides without dice.
pub const FORCE_AUTO_RATIO: f64 = 8.0;

/// Result of force vs force.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForceResult {
    pub a: ActorId,
    pub b: ActorId,
    pub key: RollKey,
    pub force_a_n: f64,
    pub force_b_n: f64,
    /// Decided without dice.
    pub auto: bool,
    pub a_wins: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_check: Option<CheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b_check: Option<CheckResult>,
}

impl Judge {
    /// Stealth vs attention (p6 3.13). The hider's stealth check is keyed `key.sub("hide")`. If no sense
    /// of the observer can reach the hider, nothing is detected. Otherwise the observer notices without
    /// trying when the hide fumbles or its margin is <= the passive score; an active search
    /// (`key.sub("seek")`) adds what it finds when it succeeds and the hide does not beat it.
    /// Searching never finds less than not searching.
    #[allow(clippy::too_many_arguments)]
    pub fn stealth_vs_attention(
        &self,
        hider: &Actor,
        observer: &Actor,
        src: &DiceSource,
        key: &RollKey,
        signal: Option<&Signal>,
        active: bool,
        env: Option<&Env>,
        hider_tool: Option<&Tool>,
    ) -> Result<StealthResult, CheckError> {
        let own = CheckCtx { tool: hider_tool.cloned(), ..CheckCtx::default() };
        self.stealth_vs_attention_with(hider, observer, src, key, signal, active, env, &own)
    }

    /// [`Judge::stealth_vs_attention`] with the hider's own check context: difficulty, tool, advantages
    /// and modifier of the hide check (w1 8.7, fixes w1 7.10). `env` replaces `own.env`; the observer's
    /// side does not see `own`.
    #[allow(clippy::too_many_arguments)]
    pub fn stealth_vs_attention_with(
        &self,
        hider: &Actor,
        observer: &Actor,
        src: &DiceSource,
        key: &RollKey,
        signal: Option<&Signal>,
        active: bool,
        env: Option<&Env>,
        own: &CheckCtx,
    ) -> Result<StealthResult, CheckError> {
        let hide_ctx = CheckCtx { env: env.cloned(), ..own.clone() };
        let hide = self.check(hider, SkillId::STEALTH, src, &key.sub("hide"), &hide_ctx)?;
        let mut out = StealthResult {
            hider: hider.id,
            observer: observer.id,
            key: *key,
            hide,
            active,
            detected: false,
            undetectable: false,
            seek: None,
            passive: None,
        };
        let info = attention_info(observer, signal, env)?;
        if !info.detectable {
            out.undetectable = true;
            return Ok(out);
        }
        let passive = self.passive_attention(observer, signal, env)?;
        let hide_margin = out.hide.margin();
        let noticed = passive.possible
            && (out.hide.degree() == Degree::Fumble
                || passive.score.is_some_and(|s| hide_margin.is_none_or(|m| m <= s)));
        out.passive = Some(passive);
        out.detected = noticed;
        if active {
            let ctx = CheckCtx { env: env.cloned(), modifier: info.modifier, ..CheckCtx::default() };
            let seek = self.check(observer, SkillId::ATTENTION, src, &key.sub("seek"), &ctx)?;
            out.detected = noticed || (seek.success() && !opposed(&out.hide, &seek, true).active_won);
            out.seek = Some(seek);
        }
        Ok(out)
    }

    /// Lie vs insight (p6 3.13): plausibility (-40..40) helps the lie, evidence (0..40) helps insight.
    /// Believed when the lie succeeds and beats the probe.
    pub fn lie_vs_insight(
        &self,
        liar: &Actor,
        listener: &Actor,
        src: &DiceSource,
        key: &RollKey,
        plausibility: f64,
        evidence: f64,
    ) -> Result<LieResult, CheckError> {
        self.lie_vs_insight_with(liar, listener, src, key, plausibility, evidence, &CheckCtx::default())
    }

    /// [`Judge::lie_vs_insight`] with the liar's own check context (w1 8.7, fixes w1 7.10): the
    /// plausibility is added to `own.modifier` and the check clamps the sum to -60..60. The listener's
    /// side does not see `own`.
    #[allow(clippy::too_many_arguments)]
    pub fn lie_vs_insight_with(
        &self,
        liar: &Actor,
        listener: &Actor,
        src: &DiceSource,
        key: &RollKey,
        plausibility: f64,
        evidence: f64,
        own: &CheckCtx,
    ) -> Result<LieResult, CheckError> {
        let plaus = clamp_finite(plausibility, -40.0, 40.0, "plausibility")?;
        let evid = clamp_finite(evidence, 0.0, 40.0, "evidence")?;
        let mut out =
            LieResult { liar: liar.id, listener: listener.id, key: *key, barrier: None, lie: None, probe: None, believed: false };
        if let Some(b) = speech_barrier(liar, listener) {
            out.barrier = Some(b);
            return Ok(out);
        }
        let lie = self.check(liar, SkillId::DECEPTION, src, &key.sub("lie"), &own.clone().with_modifier(own.modifier + plaus))?;
        let probe = self.check(listener, SkillId::INSIGHT, src, &key.sub("probe"), &CheckCtx::default().with_modifier(evid))?;
        out.believed = lie.success() && opposed(&lie, &probe, true).active_won;
        out.lie = Some(lie);
        out.probe = Some(probe);
        Ok(out)
    }

    /// Force vs force (p6 3.13). Either side down: a wins iff a is up and b down. A force <= 0 or a ratio
    /// of 8 or more: a wins iff fa > fb, no dice. Else wrestling checks with
    /// `shift = clamp(15 log2(fa/fb), -45, 45)` (a: `key.sub("a")`, +shift; b: `key.sub("b")`, -shift);
    /// a wins the opposed check.
    pub fn force_vs_force(&self, a: &Actor, b: &Actor, src: &DiceSource, key: &RollKey) -> Result<ForceResult, CheckError> {
        self.force_vs_force_with(a, b, src, key, &CheckCtx::default())
    }

    /// [`Judge::force_vs_force`] with a's own check context (w1 8.7, fixes w1 7.10): the force shift is
    /// added to `own.modifier` and the check clamps the sum to -60..60. b's side does not see `own`, and
    /// a contest decided by physics does not use it.
    pub fn force_vs_force_with(&self, a: &Actor, b: &Actor, src: &DiceSource, key: &RollKey, own: &CheckCtx) -> Result<ForceResult, CheckError> {
        let (fa, fb) = (effective_force_n(a), effective_force_n(b));
        let mut out = ForceResult {
            a: a.id,
            b: b.id,
            key: *key,
            force_a_n: fa,
            force_b_n: fb,
            auto: true,
            a_wins: false,
            a_check: None,
            b_check: None,
        };
        let (a_up, b_up) = (can_act(a), can_act(b));
        if !a_up || !b_up {
            out.a_wins = a_up && !b_up;
            return Ok(out);
        }
        if fa <= 0.0 || fb <= 0.0 || fa.max(fb) / fa.min(fb) >= FORCE_AUTO_RATIO {
            out.a_wins = fa > fb;
            return Ok(out);
        }
        let shift = math::clamp(15.0 * math::log2(fa / fb), -45.0, 45.0);
        let ca = self.check(a, SkillId::WRESTLING, src, &key.sub("a"), &own.clone().with_modifier(own.modifier + shift))?;
        let cb = self.check(b, SkillId::WRESTLING, src, &key.sub("b"), &CheckCtx::default().with_modifier(-shift))?;
        out.auto = false;
        out.a_wins = opposed(&ca, &cb, true).active_won;
        out.a_check = Some(ca);
        out.b_check = Some(cb);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::tests::*;
    use crate::body_ref::{blood_volume_l, Body};
    use crate::dice::DiceScope;
    use we_core::id::WorldSeed;
    use we_core::scale::Difficulty;

    fn src(seed: u64) -> DiceSource {
        DiceSource::new(WorldSeed(seed), DiceScope::Test)
    }

    #[test]
    fn adult_force() {
        assert!((effective_force_n(&adult(1)) - 402.02).abs() < 0.01, "{}", effective_force_n(&adult(1)));
    }

    #[test]
    fn stealth_skill_matters() {
        // p6 6.22
        let j = Judge::standard();
        let good = adult(1).with_skill(SkillId::STEALTH, 90).unwrap();
        let bad = adult(1);
        let obs = adult(2).with_skill(SkillId::ATTENTION, 40).unwrap();
        let s = src(1);
        let (mut ug, mut ub) = (0, 0);
        for i in 0..1500u64 {
            let k = RollKey::new(("st", i));
            if !j.stealth_vs_attention(&good, &obs, &s, &k, None, false, None, None).unwrap().detected {
                ug += 1;
            }
            if !j.stealth_vs_attention(&bad, &obs, &s, &k, None, false, None, None).unwrap().detected {
                ub += 1;
            }
        }
        assert!(ug - ub > 400, "{ug} {ub}");
    }

    #[test]
    fn too_far_too_dark() {
        // p6 6.23
        let j = Judge::standard();
        let sig = Signal { distance_m: 2000.0, size_m: 0.3, lux: Some(0.001), source_db: Some(40.0), ambient_db: 40.0, occluded: false };
        let obs = adult(2).with_skill(SkillId::ATTENTION, 100).unwrap();
        for i in 0..200u64 {
            let r = j.stealth_vs_attention(&adult(1), &obs, &src(2), &RollKey::new(i), Some(&sig), true, None, None).unwrap();
            assert!(r.undetectable && !r.detected);
        }
    }

    #[test]
    fn darkness_helps_and_search_never_hurts() {
        // p6 6.25
        let j = Judge::standard();
        let hider = adult(1).with_skill(SkillId::STEALTH, 40).unwrap();
        let obs = adult(2).with_skill(SkillId::ATTENTION, 50).unwrap();
        let s = src(3);
        let count = |lux: f64, active: bool| {
            (0..2000u64)
                .filter(|&i| {
                    let env = Env::lit(lux);
                    j.stealth_vs_attention(&hider, &obs, &s, &RollKey::new(("d", i)), None, active, Some(&env), None)
                        .unwrap()
                        .detected
                })
                .count()
        };
        let (bright, moon, dark) = (count(10_000.0, false), count(0.25, false), count(0.0, false));
        assert!(bright > moon + 100, "{bright} {moon}");
        assert!(moon >= dark);
        for i in 0..1000u64 {
            let k = RollKey::new(("s", i));
            let p = j.stealth_vs_attention(&hider, &obs, &s, &k, None, false, None, None).unwrap();
            let a = j.stealth_vs_attention(&hider, &obs, &s, &k, None, true, None, None).unwrap();
            assert!(a.detected || !p.detected);
        }
    }

    #[test]
    fn lies() {
        // p6 6.26
        let j = Judge::standard();
        let liar = adult(1).with_skill(SkillId::DECEPTION, 80).unwrap();
        let listener = adult(2).with_skill(SkillId::INSIGHT, 20).unwrap();
        let s = src(4);
        let count = |pl: f64, ev: f64| {
            (0..800u64)
                .filter(|&i| j.lie_vs_insight(&liar, &listener, &s, &RollKey::new(("l", i)), pl, ev).unwrap().believed)
                .count()
        };
        let (easy, hard) = (count(20.0, 0.0), count(-30.0, 30.0));
        assert!(easy > hard + 200, "{easy} {hard}");
        let baby = Actor::new(pid(3), Body::reference(1.0).unwrap()).with_skill(SkillId::DECEPTION, 100).unwrap();
        let r = j.lie_vs_insight(&baby, &listener, &s, &RollKey::new("b"), 40.0, 0.0).unwrap();
        assert_eq!(r.barrier, Some(Barrier::SpeakerCannotSpeak));
        assert!(!r.believed);
        assert!(j.lie_vs_insight(&liar, &listener, &s, &RollKey::new("n"), f64::NAN, 0.0).is_err());
    }

    #[test]
    fn force() {
        // p6 6.27
        let j = Judge::standard();
        let baby = Actor::new(pid(1), Body::reference(0.5).unwrap()).with_skill(SkillId::WRESTLING, 100).unwrap();
        let man = adult(2).with_skill(SkillId::WRESTLING, 10).unwrap();
        for i in 0..100u64 {
            let r = j.force_vs_force(&baby, &man, &src(5), &RollKey::new(i)).unwrap();
            assert!(r.auto && !r.a_wins);
        }
        let strong = adult(1).with_skill(SkillId::WRESTLING, 80).unwrap();
        let weak = adult(2).with_skill(SkillId::WRESTLING, 10).unwrap();
        let wins = (0..1000u64).filter(|&i| j.force_vs_force(&strong, &weak, &src(6), &RollKey::new(i)).unwrap().a_wins).count();
        assert!(wins > 550, "{wins}");
    }

    /// w1 7.10 / 8.7: the active side's own context reaches its check and only its check; a default
    /// context is the plain contest.
    #[test]
    fn the_own_context_reaches_only_the_active_side() {
        let j = Judge::standard();
        let me = adult(1).with_skill(SkillId::STEALTH, 50).unwrap().with_skill(SkillId::DECEPTION, 50).unwrap().with_skill(SkillId::WRESTLING, 50).unwrap();
        let other = adult(2).with_skill(SkillId::ATTENTION, 40).unwrap().with_skill(SkillId::INSIGHT, 40).unwrap().with_skill(SkillId::WRESTLING, 50).unwrap();
        let s = src(8);
        // (won, own check, opponent's check) of each contest under a context.
        let hide = |k: &RollKey, own: &CheckCtx| {
            let r = j.stealth_vs_attention_with(&me, &other, &s, k, None, true, None, own).unwrap();
            (!r.detected, r.hide, r.seek.unwrap())
        };
        let lie = |k: &RollKey, own: &CheckCtx| {
            let r = j.lie_vs_insight_with(&me, &other, &s, k, 5.0, 5.0, own).unwrap();
            (r.believed, r.lie.unwrap(), r.probe.unwrap())
        };
        let force = |k: &RollKey, own: &CheckCtx| {
            let r = j.force_vs_force_with(&me, &other, &s, k, own).unwrap();
            (r.a_wins, r.a_check.unwrap(), r.b_check.unwrap())
        };
        type Contest<'a> = &'a dyn Fn(&RollKey, &CheckCtx) -> (bool, CheckResult, CheckResult);
        let contests: [(&str, Contest<'_>); 3] = [("hide", &hide), ("lie", &lie), ("force", &force)];
        let plain = CheckCtx::default();
        for (what, run) in contests {
            let k = RollKey::new(("own", what));
            let (_, base, base_other) = run(&k, &plain);
            for own in [CheckCtx::at(Difficulty::Hard), plain.clone().with_modifier(-20.0)] {
                let (_, mine, theirs) = run(&k, &own);
                assert!(mine.plan.target < base.plan.target, "{what}: {own:?}");
                assert_eq!(theirs, base_other, "{what}: {own:?}");
            }
            let (_, mine, theirs) = run(&k, &plain.clone().with_dice(2, 0));
            assert_eq!(mine.plan.advantage, base.plan.advantage + 2, "{what}");
            assert_eq!(theirs, base_other, "{what}");
            let wins = |own: &CheckCtx| (0..600u64).filter(|i| run(&RollKey::new((what, *i)), own).0).count();
            let (easy, hard) = (wins(&CheckCtx::at(Difficulty::Routine)), wins(&CheckCtx::at(Difficulty::Extreme)));
            assert!(easy > hard + 60, "{what}: {easy} {hard}");
        }
        let k = RollKey::new("plain");
        assert_eq!(
            j.stealth_vs_attention_with(&me, &other, &s, &k, None, true, None, &plain).unwrap(),
            j.stealth_vs_attention(&me, &other, &s, &k, None, true, None, None).unwrap()
        );
        assert_eq!(j.lie_vs_insight_with(&me, &other, &s, &k, 5.0, 5.0, &plain).unwrap(), j.lie_vs_insight(&me, &other, &s, &k, 5.0, 5.0).unwrap());
        assert_eq!(j.force_vs_force_with(&me, &other, &s, &k, &plain).unwrap(), j.force_vs_force(&me, &other, &s, &k).unwrap());
    }

    /// p6 3.13 with w1 8.7: the contest's own shift (force ratio, plausibility) and the modifier of the
    /// active side's context add up, and the check clamps the sum, not the parts, to -60..60.
    #[test]
    fn the_contest_shift_adds_to_the_own_modifier() {
        let j = Judge::standard();
        let s = src(9);
        let k = RollKey::new("sum");
        let own = |m: f64| CheckCtx::default().with_modifier(m);

        // A quarter of the grip at the same mass: force ratio 4, shift 15 * log2(4) = 30.
        let strong = adult(1);
        let mut weak = adult(2);
        weak.body.grip_kg /= 4.0;
        let force = |a: &Actor, b: &Actor, m: f64| {
            let r = j.force_vs_force_with(a, b, &s, &k, &own(m)).unwrap();
            assert!(!r.auto);
            (r.a_check.unwrap().plan.mods.situation, r.b_check.unwrap().plan.mods.situation)
        };
        for (m, as_strong, as_weak) in [(0.0, 30.0, -30.0), (-20.0, 10.0, -50.0), (20.0, 50.0, -10.0), (50.0, 60.0, 20.0), (-50.0, -20.0, -60.0)] {
            let (mine, theirs) = force(&strong, &weak, m);
            assert!((mine - as_strong).abs() < 1e-9 && (theirs + 30.0).abs() < 1e-9, "strong {m}: {mine} {theirs}");
            let (mine, theirs) = force(&weak, &strong, m);
            assert!((mine - as_weak).abs() < 1e-9 && (theirs - 30.0).abs() < 1e-9, "weak {m}: {mine} {theirs}");
        }

        for (m, plausibility, want) in [(0.0, 5.0, 5.0), (-20.0, 5.0, -15.0), (20.0, -30.0, -10.0), (40.0, 40.0, 60.0), (-40.0, -40.0, -60.0)] {
            let r = j.lie_vs_insight_with(&strong, &weak, &s, &k, plausibility, 7.0, &own(m)).unwrap();
            assert_eq!(r.lie.unwrap().plan.mods.situation, want, "lie {m} {plausibility}");
            assert_eq!(r.probe.unwrap().plan.mods.situation, 7.0, "probe {m} {plausibility}");
        }
    }

    #[test]
    fn unconscious_listener() {
        // p6 6.28
        let j = Judge::standard();
        let mut down = adult(2).with_skill(SkillId::ATTENTION, 100).unwrap();
        down.blood_lost_l = 2.2;
        assert!(2.2 / blood_volume_l(&down.body) >= 0.4);
        let talker = adult(1).with_skill(SkillId::DECEPTION, 100).unwrap().with_skill(SkillId::WRESTLING, 10).unwrap();
        assert_eq!(speech_barrier(&talker, &down), Some(Barrier::ListenerDown));
        for i in 0..100u64 {
            let k = RollKey::new(i);
            assert!(!j.lie_vs_insight(&talker, &down, &src(7), &k, 40.0, 0.0).unwrap().believed);
            assert!(!j.stealth_vs_attention(&adult(3), &down, &src(7), &k, None, true, None, None).unwrap().detected);
            assert!(!j.force_vs_force(&down, &talker, &src(7), &k).unwrap().a_wins);
            assert!(j.force_vs_force(&talker, &down, &src(7), &k).unwrap().a_wins);
        }
    }
}
