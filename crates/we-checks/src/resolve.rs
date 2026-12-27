//! d100 resolution (p6 3.2, 3.3, 3.9-3.12): degrees, advantage, environment and condition modifiers,
//! the target formula, checks, recall, opposed checks; plus \[NEW\] expected success (8.9), assisted
//! checks (8.10), extended tasks (8.11), practice (8.6) and the sim bridge types (2.8, 3.18).

use crate::actor::{
    self, can_act, capacities, knows, pain_modifier, vital_status, Actor, Attr, Condition, Memory,
    VitalStatus, FATIGUE_MOD_FULL,
};
use crate::dice::{DiceSource, RollKey};
use crate::error::{clamp_finite, finite, non_negative, CheckError};
use crate::ids::TopicId;
use crate::judge::Judge;
use crate::skills::{best_of_value, skill_capacity, Posture, SkillDef};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::collections::BTreeSet;
use we_core::error::{InvalidInput, InvalidReason};
use we_core::id::ActorId;
use we_core::math;
use we_core::rng::{KeyHasher, KeyPart};
use we_core::scale::{Degree, Difficulty, SkillId};

// ------------------------------------------------------------------------------------------ inputs

/// Footing (p6 2.5), motor skills only: Good 0, Poor -10, Ice -25, Cramped -15.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum Footing {
    #[default]
    Good,
    Poor,
    Ice,
    Cramped,
}

impl Footing {
    pub fn modifier(self) -> f64 {
        match self {
            Footing::Good => 0.0,
            Footing::Poor => -10.0,
            Footing::Ice => -25.0,
            Footing::Cramped => -15.0,
        }
    }
}

/// Circumstances of a check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Env {
    /// Illuminance at the actor, lux. None = light does not matter / unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lux: Option<f64>,
    #[serde(default)]
    pub footing: Footing,
    /// Situational modifier, clamped to -30..30.
    #[serde(default)]
    pub situation: f64,
}

impl Env {
    pub fn lit(lux: f64) -> Env {
        Env {
            lux: Some(lux),
            ..Env::default()
        }
    }
    pub fn validate(&self) -> Result<(), CheckError> {
        if let Some(l) = self.lux {
            finite(l, "env.lux")?;
        }
        finite(self.situation, "env.situation")?;
        Ok(())
    }
}

/// Quality of an improvised surgery tool: a dressing made of what is at hand (s06 3.13).
pub const IMPROVISED_QUALITY: f64 = -15.0;

/// A tool: quality -25..25 applies to the listed skills only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub quality: f64,
    pub for_skills: BTreeSet<SkillId>,
}

impl Tool {
    pub fn new(quality: f64, skills: &[SkillId]) -> Tool {
        Tool {
            quality,
            for_skills: skills.iter().copied().collect(),
        }
    }
}

/// Everything a check takes besides the actor and the skill.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckCtx {
    pub difficulty: Difficulty,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<Tool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<Env>,
    #[serde(default)]
    pub advantage: u32,
    #[serde(default)]
    pub disadvantage: u32,
    /// Situation modifier of the act, clamped to -60..60.
    #[serde(default)]
    pub modifier: f64,
}

impl Default for CheckCtx {
    fn default() -> Self {
        CheckCtx {
            difficulty: Difficulty::Average,
            tool: None,
            env: None,
            advantage: 0,
            disadvantage: 0,
            modifier: 0.0,
        }
    }
}

impl CheckCtx {
    pub fn at(difficulty: Difficulty) -> CheckCtx {
        CheckCtx {
            difficulty,
            ..CheckCtx::default()
        }
    }
    #[must_use]
    pub fn with_env(mut self, env: Env) -> CheckCtx {
        self.env = Some(env);
        self
    }
    #[must_use]
    pub fn with_tool(mut self, tool: Tool) -> CheckCtx {
        self.tool = Some(tool);
        self
    }
    #[must_use]
    pub fn with_modifier(mut self, m: f64) -> CheckCtx {
        self.modifier = m;
        self
    }
    #[must_use]
    pub fn with_dice(mut self, advantage: u32, disadvantage: u32) -> CheckCtx {
        self.advantage = advantage;
        self.disadvantage = disadvantage;
        self
    }
}

// ----------------------------------------------------------------------------------------- outputs

/// Why no dice are rolled.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImpossibleReason {
    Dead,
    Unconscious,
    /// Exhausted at level 5 (motor skills).
    Collapsed,
    /// A capacity below the skill's hard minimum.
    Body(Attr),
    /// No working sense for a best-of skill.
    NoSenses,
    NoTool,
}

/// The modifier parts of a target.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Mods {
    pub difficulty: f64,
    pub tool: f64,
    pub environment: f64,
    pub conditions: f64,
    pub situation: f64,
    /// \[NEW\] p6 8.7.
    #[serde(default)]
    pub pain: f64,
    /// \[NEW\] p6 8.7.
    #[serde(default)]
    pub fatigue: f64,
}

impl Mods {
    fn parts(&self) -> [f64; 7] {
        [
            self.difficulty,
            self.tool,
            self.environment,
            self.conditions,
            self.situation,
            self.pain,
            self.fatigue,
        ]
    }
}

/// Output of `compute_target`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckPlan {
    pub possible: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<ImpossibleReason>,
    /// 1..=99 when possible, 0 when not.
    pub target: u8,
    pub capacity: f64,
    pub level: u8,
    pub mods: Mods,
    pub advantage: i32,
    pub disadvantage: i32,
}

impl CheckPlan {
    fn impossible(reasons: Vec<ImpossibleReason>, level: u8) -> CheckPlan {
        CheckPlan {
            possible: false,
            reasons,
            target: 0,
            capacity: 0.0,
            level,
            mods: Mods::default(),
            advantage: 0,
            disadvantage: 0,
        }
    }
    /// Net advantage, clamped to -2..=2.
    pub fn net(&self) -> i32 {
        self.advantage
            .saturating_sub(self.disadvantage)
            .clamp(-2, 2)
    }
}

/// One d100 resolution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct D100 {
    /// All dice, die 0 first.
    pub rolls: SmallVec<[u8; 3]>,
    /// The die that counts.
    pub roll: u8,
    pub net_advantage: i8,
    pub degree: Degree,
    pub success: bool,
    /// target - roll.
    pub margin: i32,
}

/// Result of a skill check. `d100` is None when the check was impossible.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckResult {
    pub actor: ActorId,
    pub skill: SkillId,
    pub key: RollKey,
    pub plan: CheckPlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d100: Option<D100>,
}

/// Anything with a degree and margin that can take part in an opposed check.
pub trait Rolled {
    fn actor(&self) -> ActorId;
    fn degree(&self) -> Degree;
    /// None when impossible (p6 7.11: no fake margin).
    fn margin(&self) -> Option<i32>;
    fn success(&self) -> bool {
        self.degree().is_success()
    }
}

impl CheckResult {
    pub fn degree(&self) -> Degree {
        Rolled::degree(self)
    }
    pub fn success(&self) -> bool {
        Rolled::success(self)
    }
    pub fn margin(&self) -> Option<i32> {
        Rolled::margin(self)
    }
    pub fn possible(&self) -> bool {
        self.plan.possible
    }
    pub fn target(&self) -> Option<u8> {
        self.plan.possible.then_some(self.plan.target)
    }
    pub fn rolls(&self) -> &[u8] {
        self.d100.as_ref().map_or(&[], |d| d.rolls.as_slice())
    }
}

impl Rolled for CheckResult {
    fn actor(&self) -> ActorId {
        self.actor
    }
    fn degree(&self) -> Degree {
        self.d100.as_ref().map_or(Degree::Impossible, |d| d.degree)
    }
    fn margin(&self) -> Option<i32> {
        self.d100.as_ref().map(|d| d.margin)
    }
}

/// Result of a recall of knowledge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallResult {
    pub actor: ActorId,
    pub topic: TopicId,
    pub key: RollKey,
    pub possible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d100: Option<D100>,
}

impl RecallResult {
    pub fn degree(&self) -> Degree {
        Rolled::degree(self)
    }
    pub fn success(&self) -> bool {
        Rolled::success(self)
    }
}

impl Rolled for RecallResult {
    fn actor(&self) -> ActorId {
        self.actor
    }
    fn degree(&self) -> Degree {
        self.d100.as_ref().map_or(Degree::Impossible, |d| d.degree)
    }
    fn margin(&self) -> Option<i32> {
        self.d100.as_ref().map(|d| d.margin)
    }
}

/// Outcome of an opposed check.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Opposed {
    pub winner: ActorId,
    pub loser: ActorId,
    pub active_won: bool,
    pub degree_gap: u8,
}

// ------------------------------------------------------------------------------------- the formulas

/// Degree table (p6 3.2). roll 1..=100, target 1..=99. For every target exactly `target` faces succeed.
pub fn degree_of(roll: u8, target: u8) -> Degree {
    if roll >= 100 || (roll == 99 && target < 50) {
        return Degree::Fumble;
    }
    if roll <= 1 || roll <= target {
        if roll <= (target / 10).max(1) {
            return Degree::Critical;
        }
        if roll <= (target / 3).max(1) {
            return Degree::Great;
        }
        return Degree::Success;
    }
    if u16::from(roll) >= u16::from(target) + 40 {
        Degree::BadFailure
    } else {
        Degree::Failure
    }
}

/// d100 with advantage (p6 3.3): net = clamp(adv - dis, -2, 2); |net|+1 dice keyed `key.sub(("d", i))`;
/// best (lowest) with advantage, worst with disadvantage. Die 0 is the plain roll.
pub fn roll_d100(
    target: u8,
    src: &DiceSource,
    key: &RollKey,
    advantage: i32,
    disadvantage: i32,
) -> Result<D100, CheckError> {
    if !(1..=99).contains(&target) {
        return Err(InvalidInput::new(
            "target",
            InvalidReason::OutOfRange {
                lo: 1.0,
                hi: 99.0,
                got: f64::from(target),
            },
        )
        .into());
    }
    let net = advantage.saturating_sub(disadvantage).clamp(-2, 2);
    let n = net.unsigned_abs() as u64 + 1;
    let rolls: SmallVec<[u8; 3]> = (0..n).map(|i| src.d100(&key.sub(("d", i)))).collect();
    let roll = match net.cmp(&0) {
        core::cmp::Ordering::Greater => rolls.iter().copied().min(),
        core::cmp::Ordering::Less => rolls.iter().copied().max(),
        core::cmp::Ordering::Equal => rolls.first().copied(),
    }
    .unwrap_or(100);
    let degree = degree_of(roll, target);
    Ok(D100 {
        rolls,
        roll,
        net_advantage: net as i8,
        degree,
        success: degree.is_success(),
        margin: i32::from(target) - i32::from(roll),
    })
}

/// Exact chance of success: 1 - (1-p)^n with net >= 0, p^n with net < 0; p = t/100, n = |clamp(net)|+1.
pub fn success_probability(target: u8, net_advantage: i32) -> f64 {
    let p = f64::from(target.min(99)) / 100.0;
    let net = net_advantage.clamp(-2, 2);
    let n = net.abs() + 1;
    if net >= 0 {
        1.0 - math::powi(1.0 - p, n)
    } else {
        math::powi(p, n)
    }
}

/// Light modifier (p6 3.9): 0 at >= 100 lx, -60 at <= 0, else max(-60, 15 log10(lux/100)).
/// 10 lx -15, 1 lx -30, full moon .25 lx -39.03, .01 lx -60.
pub fn light_modifier(lux: f64) -> f64 {
    if lux >= 100.0 {
        return 0.0;
    }
    if !(lux > 0.0) {
        return -60.0;
    }
    (15.0 * math::log10(lux / 100.0)).max(-60.0)
}

/// True when the light is daylight for checks (lux >= 100; the engine-wide "is it day" of p6 3.17).
pub fn is_day(lux: f64) -> bool {
    light_modifier(lux) == 0.0
}

/// Environment modifier (p6 3.9): light (light-dependent skills, lux given) + footing (motor skills) +
/// situation clamped to -30..30; the total clamped to -70..30.
pub fn env_modifier(env: Option<&Env>, def: &SkillDef) -> f64 {
    let Some(env) = env else { return 0.0 };
    let mut m = 0.0;
    if def.light {
        if let Some(l) = env.lux {
            m += light_modifier(l);
        }
    }
    if def.is_motor() {
        m += env.footing.modifier();
    }
    math::clamp(m + math::clamp(env.situation, -30.0, 30.0), -70.0, 30.0)
}

/// Condition modifiers (p6 3.8): (modifier, advantage, disadvantage).
pub fn condition_mods(actor: &Actor, def: &SkillDef) -> (f64, i32, i32) {
    let (mut m, adv, mut dis) = (0.0, 0, 0);
    let motor = def.is_motor();
    if actor.has(Condition::Blinded) && def.light {
        m -= 40.0;
        dis += 1;
    }
    if actor.has(Condition::Prone) && motor {
        match def.posture {
            Posture::Upright => {
                m -= 15.0;
                dis += 1;
            }
            Posture::Low => m += 5.0,
            Posture::Any => {}
        }
    }
    if actor.has(Condition::Grabbed) && motor && !def.grab_exempt {
        m -= 20.0;
        dis += 1;
    }
    if actor.has(Condition::Poisoned) {
        m -= 15.0;
    }
    if let Some(e) = actor.conditions.get(&Condition::Exhausted) {
        m -= 10.0 * f64::from(e.level);
    }
    (m, adv, dis)
}

/// Most advantage (or disadvantage) sources counted; only the net -2..=2 is ever rolled.
pub const MAX_ADV_COUNT: u32 = 10;

/// A caller's advantage count as i32, clamped to 0..=MAX_ADV_COUNT (deserialized counts may be huge).
fn count_i32(n: u32) -> i32 {
    n.min(MAX_ADV_COUNT) as i32
}

/// Opposed check (p6 3.12): the active side wins on a higher (degree, margin); a tie keeps the status quo
/// (the defender). With `active_must_succeed` a failed active side never wins. An impossible side has
/// degree -4 and the lowest possible margin.
pub fn opposed(active: &dyn Rolled, passive: &dyn Rolled, active_must_succeed: bool) -> Opposed {
    let key = |r: &dyn Rolled| (r.degree().value(), r.margin().unwrap_or(i32::MIN));
    let mut wins = key(active) > key(passive);
    if active_must_succeed && !active.success() {
        wins = false;
    }
    let (w, l) = if wins {
        (active.actor(), passive.actor())
    } else {
        (passive.actor(), active.actor())
    };
    Opposed {
        winner: w,
        loser: l,
        active_won: wins,
        degree_gap: (active.degree().value() - passive.degree().value()).unsigned_abs(),
    }
}

impl Judge {
    /// The target formula (p6 3.10). Gates first: dead or unconscious, collapsed (motor), capacity minima,
    /// no senses (best-of), no tool. Then
    /// `target = clamp(round_half_even((25 + .6 level) cap + gain + loss), 1, 99)` where gain is the sum of
    /// positive modifiers times min(1, cap) (a weak body cannot use good circumstances) and loss the sum of
    /// negative ones. Worked examples: adult 30 melee 50 -> 55; age 16 climbing 0 hard -> 3; age 4 melee 100
    /// routine -> 38; adult melee 100 at .25 lx on ice -> 21.
    pub fn compute_target(
        &self,
        actor: &Actor,
        skill: SkillId,
        ctx: &CheckCtx,
    ) -> Result<CheckPlan, CheckError> {
        let def = self.skills.get(skill)?;
        let situation = clamp_finite(ctx.modifier, -60.0, 60.0, "modifier")?;
        if let Some(e) = &ctx.env {
            e.validate()?;
        }
        let caps = capacities(actor);
        let level = actor.skill(skill);
        let mut reasons = Vec::new();
        match vital_status(actor) {
            VitalStatus::Dead => reasons.push(ImpossibleReason::Dead),
            VitalStatus::Unconscious => reasons.push(ImpossibleReason::Unconscious),
            _ => {}
        }
        if def.is_motor() && actor.exhausted_level() >= actor::EXHAUSTED_MAX {
            reasons.push(ImpossibleReason::Collapsed);
        }
        for &(a, m) in &def.min {
            if caps.get(a) < m {
                reasons.push(ImpossibleReason::Body(a));
            }
        }
        if let Some(b) = &def.best_of {
            if best_of_value(b, &caps) <= 0.0 {
                reasons.push(ImpossibleReason::NoSenses);
            }
        }
        let usable = ctx.tool.as_ref().filter(|t| t.for_skills.contains(&skill));
        if def.needs_tool && usable.is_none() {
            reasons.push(ImpossibleReason::NoTool);
        }
        if !reasons.is_empty() {
            return Ok(CheckPlan::impossible(reasons, level));
        }
        let cap = skill_capacity(def, &caps);
        let (cmod, cadv, cdis) = condition_mods(actor, def);
        let tool = match usable {
            Some(t) => clamp_finite(t.quality, -25.0, 25.0, "tool.quality")?,
            None => 0.0,
        };
        let mods = Mods {
            difficulty: f64::from(ctx.difficulty.modifier()),
            tool,
            environment: env_modifier(ctx.env.as_ref(), def),
            conditions: cmod,
            situation,
            pain: if self.rules.pain {
                pain_modifier(actor)
            } else {
                0.0
            },
            fatigue: if self.rules.fatigue && def.is_motor() {
                FATIGUE_MOD_FULL * math::clamp(actor.fatigue, 0.0, 1.0)
            } else {
                0.0
            },
        };
        let parts = mods.parts();
        let gain = parts.iter().filter(|v| **v > 0.0).sum::<f64>() * cap.min(1.0);
        let loss = parts.iter().filter(|v| **v < 0.0).sum::<f64>();
        let raw = math::round_half_even((25.0 + 0.6 * f64::from(level)) * cap + gain + loss);
        let target = math::clamp(raw, 1.0, 99.0) as u8;
        Ok(CheckPlan {
            possible: true,
            reasons: Vec::new(),
            target,
            capacity: cap,
            level,
            mods,
            advantage: count_i32(ctx.advantage).saturating_add(cadv),
            disadvantage: count_i32(ctx.disadvantage).saturating_add(cdis),
        })
    }

    /// A skill check: plan; if impossible no dice are rolled (degree Impossible); else d100 keyed
    /// `key.sub(("check", actor, skill))`.
    pub fn check(
        &self,
        actor: &Actor,
        skill: SkillId,
        src: &DiceSource,
        key: &RollKey,
        ctx: &CheckCtx,
    ) -> Result<CheckResult, CheckError> {
        let plan = self.compute_target(actor, skill, ctx)?;
        let d100 = if plan.possible {
            Some(roll_d100(
                plan.target,
                src,
                &key.sub(("check", actor.id, skill)),
                plan.advantage,
                plan.disadvantage,
            )?)
        } else {
            None
        };
        Ok(CheckResult {
            actor: actor.id,
            skill,
            key: *key,
            plan,
            d100,
        })
    }

    /// \[NEW\] p6 8.9: chance that a check would succeed, without rolling (for NPC utility).
    pub fn expected_success(
        &self,
        actor: &Actor,
        skill: SkillId,
        ctx: &CheckCtx,
    ) -> Result<f64, CheckError> {
        let p = self.compute_target(actor, skill, ctx)?;
        Ok(if p.possible {
            success_probability(p.target, p.net())
        } else {
            0.0
        })
    }

    /// \[NEW\] p6 8.10: group / assisted check. Each helper makes an Average check of the same skill
    /// (key `key.sub(("assist", helper))`) with the leader's tool and environment (darkness and footing
    /// hit helpers too; the leader's own modifier and advantages do not carry over); if any succeeds the
    /// leader gets one advantage (at most one).
    pub fn assisted_check(
        &self,
        leader: &Actor,
        helpers: &[&Actor],
        skill: SkillId,
        src: &DiceSource,
        key: &RollKey,
        ctx: &CheckCtx,
    ) -> Result<AssistedCheck, CheckError> {
        let helper_ctx = CheckCtx {
            difficulty: Difficulty::Average,
            tool: ctx.tool.clone(),
            env: ctx.env.clone(),
            ..CheckCtx::default()
        };
        let mut rolls = Vec::with_capacity(helpers.len());
        for h in helpers {
            rolls.push(self.check(h, skill, src, &key.sub(("assist", h.id)), &helper_ctx)?);
        }
        let assisted = rolls.iter().any(|r| r.success());
        let mut c = ctx.clone();
        if assisted {
            c.advantage = c.advantage.saturating_add(1);
        }
        let result = self.check(leader, skill, src, key, &c)?;
        Ok(AssistedCheck {
            helpers: rolls,
            assisted,
            result,
        })
    }

    /// Recall of knowledge (p6 3.11). Level = `knows`; the factor is current cognition over the body's own
    /// cognition (injury, shock, poison limit recall; an immature brain does not), times .8 if poisoned.
    /// Impossible if level 0, factor < .1, or dead/unconscious. Target
    /// `clamp(round((25 + .7 level) factor + difficulty), 1, 99)`; key `key.sub(("recall", actor, topic))`.
    pub fn recall(
        &self,
        actor: &Actor,
        topic: TopicId,
        src: &DiceSource,
        key: &RollKey,
        difficulty: Difficulty,
    ) -> Result<RecallResult, CheckError> {
        let level = knows(actor, topic);
        let factor = recall_factor(actor);
        let mut r = RecallResult {
            actor: actor.id,
            topic,
            key: *key,
            possible: false,
            target: None,
            d100: None,
        };
        if level == 0 || factor < 0.1 || !can_act(actor) {
            return Ok(r);
        }
        let raw = math::round_half_even(
            (25.0 + 0.7 * f64::from(level)) * factor + f64::from(difficulty.modifier()),
        );
        let target = math::clamp(raw, 1.0, 99.0) as u8;
        r.possible = true;
        r.target = Some(target);
        r.d100 = Some(roll_d100(
            target,
            src,
            &key.sub(("recall", actor.id, topic)),
            0,
            0,
        )?);
        Ok(r)
    }
}

/// Recall factor (p6 3.11).
pub fn recall_factor(actor: &Actor) -> f64 {
    let base = actor.body.cognition;
    let f = if base > 0.0 {
        math::clamp(capacities(actor).cognition / base, 0.0, 1.0)
    } else {
        1.0
    };
    f * if actor.has(Condition::Poisoned) {
        0.8
    } else {
        1.0
    }
}

/// \[NEW\] Result of an assisted check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssistedCheck {
    pub helpers: Vec<CheckResult>,
    pub assisted: bool,
    pub result: CheckResult,
}

// ---------------------------------------------------------------------------------- extended tasks

/// \[NEW\] p6 8.11: a long job as N successes before M failures.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSpec {
    pub successes_needed: u32,
    /// The task fails when failures exceed this.
    pub failures_allowed: u32,
}

/// \[NEW\] Progress of an extended task. Each step is keyed `(task key, step)`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct TaskState {
    pub successes: u32,
    pub failures: u32,
    pub steps: u32,
    /// Steps with degree <= BadFailure: consume materials or injure, by the family's table.
    pub mishaps: u32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Ongoing,
    Completed,
    Failed,
}

impl TaskState {
    pub fn status(&self, spec: &TaskSpec) -> TaskStatus {
        if self.successes >= spec.successes_needed {
            TaskStatus::Completed
        } else if self.failures > spec.failures_allowed {
            TaskStatus::Failed
        } else {
            TaskStatus::Ongoing
        }
    }
    /// Fold one step's degree in: Great and Critical count two successes, Success one; failures one; a
    /// bad failure or fumble is also a mishap; an impossible step is a failure.
    pub fn fold(mut self, degree: Degree) -> TaskState {
        self.steps += 1;
        match degree {
            Degree::Critical | Degree::Great => self.successes += 2,
            Degree::Success => self.successes += 1,
            Degree::Failure | Degree::Impossible => self.failures += 1,
            Degree::BadFailure | Degree::Fumble => {
                self.failures += 1;
                self.mishaps += 1;
            }
        }
        self
    }
}

impl Judge {
    /// \[NEW\] One step of an extended task (no-op when the task is already done).
    #[allow(clippy::too_many_arguments)]
    pub fn task_step(
        &self,
        actor: &Actor,
        skill: SkillId,
        src: &DiceSource,
        task_key: &RollKey,
        ctx: &CheckCtx,
        spec: &TaskSpec,
        state: TaskState,
    ) -> Result<(TaskState, Option<CheckResult>), CheckError> {
        if state.status(spec) != TaskStatus::Ongoing {
            return Ok((state, None));
        }
        let c = self.check(actor, skill, src, &task_key.sub(("step", state.steps)), ctx)?;
        Ok((state.fold(c.degree()), Some(c)))
    }

    /// \[NEW\] Run an extended task to its end or `max_steps` steps.
    #[allow(clippy::too_many_arguments)]
    pub fn run_task(
        &self,
        actor: &Actor,
        skill: SkillId,
        src: &DiceSource,
        task_key: &RollKey,
        ctx: &CheckCtx,
        spec: &TaskSpec,
        max_steps: u32,
    ) -> Result<TaskState, CheckError> {
        let mut st = TaskState::default();
        for _ in 0..max_steps {
            let (next, rolled) = self.task_step(actor, skill, src, task_key, ctx, spec, st)?;
            st = next;
            if rolled.is_none() {
                break;
            }
        }
        Ok(st)
    }
}

// --------------------------------------------------------------------------------------- practice

/// \[NEW\] p6 8.6: levels gained per hour of practice at level 0. // [unverified]
pub const PRACTICE_RATE_PER_H: f64 = 0.5;
/// \[NEW\] Days without use before a skill starts to fade. // [unverified]
pub const DECAY_GRACE_DAYS: f64 = 90.0;
/// \[NEW\] Levels lost per year of disuse at level 100 (proportional to level). // [unverified]
pub const DECAY_PER_YEAR_AT_100: f64 = 3.0;

/// \[NEW\] Learning weight of an outcome: failures teach slightly more than routine successes.
pub fn practice_weight(degree: Degree) -> f64 {
    match degree {
        Degree::Critical => 0.9,
        Degree::Great => 0.8,
        Degree::Success => 0.7,
        Degree::Failure => 1.0,
        Degree::BadFailure => 0.9,
        Degree::Fumble => 0.6,
        Degree::Impossible => 0.0,
    }
}

/// \[NEW\] p6 8.6: `gain = rate * hours * (1 - level/100)^2 * weight(degree)`, in levels. Deterministic.
pub fn practice_gain(level: u8, degree: Degree, hours: f64) -> Result<f64, CheckError> {
    let h = non_negative(hours, "hours")?;
    let room = 1.0 - f64::from(level.min(100)) / 100.0;
    Ok(PRACTICE_RATE_PER_H * h * room * room * practice_weight(degree))
}

/// \[NEW\] Levels lost after `days_unused` days without use (0 inside the grace period).
pub fn disuse_decay(level: u8, days_unused: f64) -> Result<f64, CheckError> {
    let d = non_negative(days_unused, "days_unused")?;
    let over = (d - DECAY_GRACE_DAYS).max(0.0);
    Ok(DECAY_PER_YEAR_AT_100 * f64::from(level.min(100)) / 100.0 * over / 365.0)
}

/// \[NEW\] Apply a gain (or a loss, negative) in levels to a memory, carrying thousandths of a level in
/// `Memory::progress`. Levels stay in 0..=100. Returns the new level.
pub fn apply_practice(
    memory: &mut Memory,
    skill: SkillId,
    gain_levels: f64,
) -> Result<u8, CheckError> {
    let g = finite(gain_levels, "gain_levels")?;
    let level = i64::from(memory.skill(skill));
    let frac = i64::from(memory.progress.get(&skill).copied().unwrap_or(0));
    // Clamp the step first: no gain can move more than the whole 0..=100 range (and the cast never
    // saturates into an overflowing sum).
    let step = math::round_half_even(math::clamp(g * 1000.0, -100_000.0, 100_000.0)) as i64;
    let total = (level * 1000 + frac + step).clamp(0, 100_000);
    let new_level = (total / 1000) as u8;
    let new_frac = if new_level >= 100 {
        0
    } else {
        (total % 1000) as u16
    };
    memory.skills.insert(skill, new_level);
    if new_frac == 0 {
        memory.progress.remove(&skill);
    } else {
        memory.progress.insert(skill, new_frac);
    }
    Ok(new_level)
}

// ------------------------------------------------------------------------------------ sim bridge

/// What an action asks the resolver to roll (p6 2.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckSpec {
    pub skill: SkillId,
    pub difficulty: Difficulty,
    #[serde(default)]
    pub modifier: i32,
    #[serde(default)]
    pub advantage: u32,
    #[serde(default)]
    pub disadvantage: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<Tool>,
    /// The opponent's skill when the act is opposed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versus_skill: Option<SkillId>,
}

impl CheckSpec {
    pub fn new(skill: SkillId, difficulty: Difficulty) -> CheckSpec {
        CheckSpec {
            skill,
            difficulty,
            modifier: 0,
            advantage: 0,
            disadvantage: 0,
            tool: None,
            versus_skill: None,
        }
    }
    /// Shift along the difficulty order (positive = harder), clamped at the ends (laws and rulings).
    #[must_use]
    pub fn harder(&self, steps: i32) -> CheckSpec {
        CheckSpec {
            difficulty: self.difficulty.harder(steps),
            ..self.clone()
        }
    }
    /// The check context of this spec under an environment.
    pub fn ctx(&self, env: Option<Env>) -> CheckCtx {
        CheckCtx {
            difficulty: self.difficulty,
            tool: self.tool.clone(),
            env,
            advantage: self.advantage,
            disadvantage: self.disadvantage,
            modifier: f64::from(self.modifier),
        }
    }
}

/// Side of an act (p6 3.18): the actor ("a") or the opponent ("p").
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Actor,
    Opponent,
}

impl KeyPart for Role {
    fn absorb(&self, h: &mut KeyHasher) {
        match self {
            Role::Actor => "a".absorb(h),
            Role::Opponent => "p".absorb(h),
        }
    }
}

/// Key of an act's roll (p6 3.18 `key_of`): `RollKey::new(("act", n, role))`, n >= 1 the action number.
pub fn act_key(n: u64, role: Role) -> Result<RollKey, CheckError> {
    if n < 1 {
        return Err(InvalidInput::new(
            "act number",
            InvalidReason::OutOfRange {
                lo: 1.0,
                hi: f64::MAX,
                got: 0.0,
            },
        )
        .into());
    }
    Ok(RollKey::new(("act", n, role)))
}

#[cfg(test)]
mod tests;
