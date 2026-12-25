//! d100 resolution (p6 3.2, 3.3, 3.9-3.12): degrees, advantage, environment and condition modifiers,
//! the target formula, checks, recall, opposed checks; plus \[NEW\] expected success (8.9), assisted
//! checks (8.10), extended tasks (8.11), practice (8.6) and the sim bridge types (2.8, 3.18).

use crate::actor::{
    self, can_act, capacities, knows, pain_modifier, vital_status, Actor, Attr, Condition, Memory, VitalStatus,
    FATIGUE_MOD_FULL,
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
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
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
        Env { lux: Some(lux), ..Env::default() }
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
        Tool { quality, for_skills: skills.iter().copied().collect() }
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
        CheckCtx { difficulty: Difficulty::Average, tool: None, env: None, advantage: 0, disadvantage: 0, modifier: 0.0 }
    }
}

impl CheckCtx {
    pub fn at(difficulty: Difficulty) -> CheckCtx {
        CheckCtx { difficulty, ..CheckCtx::default() }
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
        [self.difficulty, self.tool, self.environment, self.conditions, self.situation, self.pain, self.fatigue]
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
        self.advantage.saturating_sub(self.disadvantage).clamp(-2, 2)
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
pub fn roll_d100(target: u8, src: &DiceSource, key: &RollKey, advantage: i32, disadvantage: i32) -> Result<D100, CheckError> {
    if !(1..=99).contains(&target) {
        return Err(InvalidInput::new("target", InvalidReason::OutOfRange { lo: 1.0, hi: 99.0, got: f64::from(target) }).into());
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
    let (w, l) = if wins { (active.actor(), passive.actor()) } else { (passive.actor(), active.actor()) };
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
    pub fn compute_target(&self, actor: &Actor, skill: SkillId, ctx: &CheckCtx) -> Result<CheckPlan, CheckError> {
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
            pain: if self.rules.pain { pain_modifier(actor) } else { 0.0 },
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
            Some(roll_d100(plan.target, src, &key.sub(("check", actor.id, skill)), plan.advantage, plan.disadvantage)?)
        } else {
            None
        };
        Ok(CheckResult { actor: actor.id, skill, key: *key, plan, d100 })
    }

    /// \[NEW\] p6 8.9: chance that a check would succeed, without rolling (for NPC utility).
    pub fn expected_success(&self, actor: &Actor, skill: SkillId, ctx: &CheckCtx) -> Result<f64, CheckError> {
        let p = self.compute_target(actor, skill, ctx)?;
        Ok(if p.possible { success_probability(p.target, p.net()) } else { 0.0 })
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
        Ok(AssistedCheck { helpers: rolls, assisted, result })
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
        let mut r = RecallResult { actor: actor.id, topic, key: *key, possible: false, target: None, d100: None };
        if level == 0 || factor < 0.1 || !can_act(actor) {
            return Ok(r);
        }
        let raw = math::round_half_even((25.0 + 0.7 * f64::from(level)) * factor + f64::from(difficulty.modifier()));
        let target = math::clamp(raw, 1.0, 99.0) as u8;
        r.possible = true;
        r.target = Some(target);
        r.d100 = Some(roll_d100(target, src, &key.sub(("recall", actor.id, topic)), 0, 0)?);
        Ok(r)
    }
}

/// Recall factor (p6 3.11).
pub fn recall_factor(actor: &Actor) -> f64 {
    let base = actor.body.cognition;
    let f = if base > 0.0 { math::clamp(capacities(actor).cognition / base, 0.0, 1.0) } else { 1.0 };
    f * if actor.has(Condition::Poisoned) { 0.8 } else { 1.0 }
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
pub fn apply_practice(memory: &mut Memory, skill: SkillId, gain_levels: f64) -> Result<u8, CheckError> {
    let g = finite(gain_levels, "gain_levels")?;
    let level = i64::from(memory.skill(skill));
    let frac = i64::from(memory.progress.get(&skill).copied().unwrap_or(0));
    // Clamp the step first: no gain can move more than the whole 0..=100 range (and the cast never
    // saturates into an overflowing sum).
    let step = math::round_half_even(math::clamp(g * 1000.0, -100_000.0, 100_000.0)) as i64;
    let total = (level * 1000 + frac + step).clamp(0, 100_000);
    let new_level = (total / 1000) as u8;
    let new_frac = if new_level >= 100 { 0 } else { (total % 1000) as u16 };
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
        CheckSpec { skill, difficulty, modifier: 0, advantage: 0, disadvantage: 0, tool: None, versus_skill: None }
    }
    /// Shift along the difficulty order (positive = harder), clamped at the ends (laws and rulings).
    #[must_use]
    pub fn harder(&self, steps: i32) -> CheckSpec {
        CheckSpec { difficulty: self.difficulty.harder(steps), ..self.clone() }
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
        return Err(InvalidInput::new("act number", InvalidReason::OutOfRange { lo: 1.0, hi: f64::MAX, got: 0.0 }).into());
    }
    Ok(RollKey::new(("act", n, role)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{add_condition, tests::*, with_body, DamageKind, Wound};
    use crate::body_ref::Body;
    use crate::dice::DiceScope;
    use crate::ids::WoundId;
    use we_core::id::WorldSeed;
    use we_core::scale::BodyPart;

    fn src() -> DiceSource {
        DiceSource::new(WorldSeed(12345), DiceScope::Test)
    }
    fn judge() -> Judge {
        Judge::standard()
    }
    fn aged(age: f64) -> Actor {
        Actor::new(pid(9), Body::reference(age).unwrap())
    }

    #[test]
    fn degree_table() {
        // p6 6.4
        let mut counts = std::collections::BTreeMap::new();
        for r in 1..=100u8 {
            *counts.entry(degree_of(r, 50).value()).or_insert(0) += 1;
        }
        assert_eq!(counts[&3], 5);
        assert_eq!(counts[&2], 11);
        assert_eq!(counts[&1], 34);
        assert_eq!(counts[&-1], 39);
        assert_eq!(counts[&-2], 10);
        assert_eq!(counts[&-3], 1);
        assert_eq!(degree_of(1, 1), Degree::Critical);
        assert_eq!(degree_of(100, 99), Degree::Fumble);
        // -4 is never rolled (we-core Degree docs): every face of every target gives Fumble or better.
        for target in 1..=99u8 {
            for roll in 1..=100u8 {
                assert_ne!(degree_of(roll, target), Degree::Impossible, "roll {roll} target {target}");
            }
        }
        for t in 1..=99u8 {
            let ok = (1..=100u8).filter(|&r| degree_of(r, t).is_success()).count();
            assert_eq!(ok, usize::from(t));
        }
    }

    #[test]
    fn advantage_rules() {
        // p6 3.3 / 6.5
        for (t, n, p) in [(50, 1, 0.75), (50, -1, 0.25), (50, 2, 0.875), (50, -2, 0.125), (50, 5, 0.875)] {
            assert!((success_probability(t, n) - p).abs() < 1e-12);
        }
        let s = src();
        let trials = 40_000u64;
        for (net, p) in [(1, 0.75), (-1, 0.25), (2, 0.875), (-2, 0.125)] {
            let (adv, dis) = if net > 0 { (net, 0) } else { (0, -net) };
            let ok = (0..trials).filter(|&i| roll_d100(50, &s, &RollKey::new(("adv", i)), adv, dis).unwrap().success).count();
            assert!((ok as f64 / trials as f64 - p).abs() < 0.012, "net {net}");
        }
        for i in 0..500u64 {
            let k = RollKey::new(("cmp", i));
            let plain = roll_d100(50, &s, &k, 0, 0).unwrap();
            assert!(roll_d100(50, &s, &k, 1, 0).unwrap().roll <= plain.roll);
            assert!(roll_d100(50, &s, &k, 0, 1).unwrap().roll >= plain.roll);
            assert_eq!(roll_d100(50, &s, &k, 1, 1).unwrap(), plain);
        }
        assert!(roll_d100(0, &s, &RollKey::new(1u64), 0, 0).is_err());
        assert!(roll_d100(100, &s, &RollKey::new(1u64), 0, 0).is_err());
    }

    #[test]
    fn worked_targets() {
        let j = judge();
        // adult 30, melee 50 -> cap .9976, target 55
        let a = adult(1).with_skill(SkillId::MELEE, 50).unwrap();
        let p = j.compute_target(&a, SkillId::MELEE, &CheckCtx::default()).unwrap();
        assert_eq!(p.target, 55);
        assert!((p.capacity - 0.9976).abs() < 5e-5);
        // age 16, climbing 0, hard -> cap .9239, target 3
        let p = j.compute_target(&aged(16.0), SkillId::CLIMBING, &CheckCtx::at(Difficulty::Hard)).unwrap();
        assert!((p.capacity - 0.9239).abs() < 5e-5, "{}", p.capacity);
        assert_eq!(p.target, 3);
        // age 4, melee 100, routine -> cap .3322, target 38
        let kid = aged(4.0).with_skill(SkillId::MELEE, 100).unwrap();
        let p = j.compute_target(&kid, SkillId::MELEE, &CheckCtx::at(Difficulty::Routine)).unwrap();
        assert!((p.capacity - 0.3322).abs() < 5e-5, "{}", p.capacity);
        assert_eq!(p.target, 38);
        // p6 6.9: routine boosts a weak body by < 30
        let base = j.compute_target(&kid, SkillId::MELEE, &CheckCtx::default()).unwrap().target;
        assert!(38 - base < 30);
        // adult melee 100 at .25 lx on ice -> env -64.03, target 21
        let m = adult(1).with_skill(SkillId::MELEE, 100).unwrap();
        let env = Env { lux: Some(0.25), footing: Footing::Ice, situation: 0.0 };
        let p = j.compute_target(&m, SkillId::MELEE, &CheckCtx::default().with_env(env)).unwrap();
        assert!((p.mods.environment + 64.03).abs() < 0.005, "{}", p.mods.environment);
        assert_eq!(p.target, 21);
        assert!((light_modifier(0.25) + 39.03).abs() < 0.005);
        assert_eq!(light_modifier(10.0), -15.0);
        assert_eq!(light_modifier(1.0), -30.0);
        assert_eq!(light_modifier(0.01), -60.0);
        assert!(is_day(100.0) && !is_day(99.0));
    }

    #[test]
    fn master_in_baby_body() {
        // p6 6.7
        let j = judge();
        let anatomy = TopicId::named("anatomy");
        let master = Actor::new(pid(1), Body::reference(35.0).unwrap())
            .with_skill(SkillId::MELEE, 100).unwrap()
            .with_skill(SkillId::SURGERY, 100).unwrap()
            .with_skill(SkillId::PERSUASION, 95).unwrap()
            .with_knowledge(anatomy, 100).unwrap();
        let baby = with_body(&master, Body::reference(0.2).unwrap());
        assert_eq!(knows(&baby, TopicId::of_skill(SkillId::MELEE)), 100);
        let tool = Tool::new(0.0, &[SkillId::SURGERY]);
        for s in [SkillId::MELEE, SkillId::SURGERY, SkillId::PERSUASION] {
            let ctx = CheckCtx::at(Difficulty::Routine).with_dice(2, 0).with_tool(tool.clone());
            let r = j.check(&baby, s, &src(), &RollKey::new("m"), &ctx).unwrap();
            assert_eq!(r.degree(), Degree::Impossible);
            assert!(r.rolls().is_empty() && r.margin().is_none());
        }
        let r1 = j.recall(&master, anatomy, &src(), &RollKey::new("r"), Difficulty::Average).unwrap();
        let r2 = j.recall(&baby, anatomy, &src(), &RollKey::new("r"), Difficulty::Average).unwrap();
        assert_eq!(r1.target, Some(95));
        assert_eq!(r2.target, Some(95));
        // p6 6.12: head wound severity 4 -> recall target < 30
        let mut hurt = master.clone();
        hurt.wounds.push(Wound { id: <WoundId as crate::ids::WoundIds>::derived(1u64), part: BodyPart::Head, kind: DamageKind::Blunt, severity: 4, bleed_ml_min: 0.0, age_s: 0.0 });
        let r3 = j.recall(&hurt, anatomy, &src(), &RollKey::new("r"), Difficulty::Average).unwrap();
        assert!(r3.target.unwrap() < 30);
        // unknown topic is impossible
        assert!(!j.recall(&master, TopicId::named("nothing"), &src(), &RollKey::new("r"), Difficulty::Average).unwrap().possible);
    }

    #[test]
    fn child_master_between() {
        // p6 6.8
        let j = judge();
        let t = |a: &Actor| j.compute_target(a, SkillId::MELEE, &CheckCtx::default()).unwrap().target;
        let child_master = aged(8.0).with_skill(SkillId::MELEE, 100).unwrap();
        let adult_master = adult(1).with_skill(SkillId::MELEE, 100).unwrap();
        assert!(t(&child_master) < t(&adult_master));
        assert!(t(&child_master) > t(&aged(8.0)));
    }

    #[test]
    fn tool_gate_and_quality() {
        // p6 6.10
        let j = judge();
        let a = adult(1).with_skill(SkillId::LOCKPICKING, 60).unwrap();
        let plan = |tool: Option<Tool>| {
            let ctx = CheckCtx { tool, ..CheckCtx::default() };
            j.compute_target(&a, SkillId::LOCKPICKING, &ctx).unwrap()
        };
        assert_eq!(plan(None).reasons, vec![ImpossibleReason::NoTool]);
        assert!(!plan(Some(Tool::new(10.0, &[SkillId::SURGERY]))).possible);
        assert!(plan(Some(Tool::new(-10.0, &[SkillId::LOCKPICKING]))).target < plan(Some(Tool::new(15.0, &[SkillId::LOCKPICKING]))).target);
    }

    #[test]
    fn arm_wounds_lower_melee_not_memory() {
        // p6 6.11 (python rules: no pain)
        let j = Judge::python_parity();
        let mut a = adult(1).with_skill(SkillId::MELEE, 80).unwrap();
        let before = j.compute_target(&a, SkillId::MELEE, &CheckCtx::default()).unwrap().target;
        for part in [BodyPart::LeftArm, BodyPart::RightArm] {
            a.wounds.push(Wound { id: <WoundId as crate::ids::WoundIds>::derived(part), part, kind: DamageKind::Cut, severity: 4, bleed_ml_min: 0.0, age_s: 0.0 });
        }
        assert!(j.compute_target(&a, SkillId::MELEE, &CheckCtx::default()).unwrap().target < before);
        assert_eq!(knows(&a, TopicId::of_skill(SkillId::MELEE)), 80);
        // pain makes it worse still under the improved rules
        let with_pain = judge().compute_target(&a, SkillId::MELEE, &CheckCtx::default()).unwrap();
        assert_eq!(with_pain.mods.pain, -30.0);
    }

    #[test]
    fn conditions_in_checks() {
        // p6 6.40
        let j = judge();
        let a = adult(1).with_skill(SkillId::MELEE, 50).unwrap().with_skill(SkillId::DODGE, 50).unwrap();
        let t = |x: &Actor, s| j.compute_target(x, s, &CheckCtx::default()).unwrap();
        let blind = add_condition(&a, Condition::Blinded, None, 1).unwrap();
        assert!(t(&blind, SkillId::DODGE).target < t(&a, SkillId::DODGE).target);
        let prone = add_condition(&a, Condition::Prone, None, 1).unwrap();
        assert!(t(&prone, SkillId::MELEE).target < t(&a, SkillId::MELEE).target);
        assert_eq!(t(&prone, SkillId::MELEE).disadvantage, 1);
        assert!(t(&prone, SkillId::STEALTH).target > t(&a, SkillId::STEALTH).target);
        let ex = add_condition(&a, Condition::Exhausted, None, 5).unwrap();
        assert_eq!(t(&ex, SkillId::MELEE).reasons, vec![ImpossibleReason::Collapsed]);
        assert!(t(&ex, SkillId::COMPOSURE).possible);
        let grab = add_condition(&a, Condition::Grabbed, None, 1).unwrap();
        assert_eq!(t(&grab, SkillId::WRESTLING).mods.conditions, 0.0);
        assert_eq!(t(&grab, SkillId::MELEE).mods.conditions, -20.0);
    }

    #[test]
    fn non_finite_rejected() {
        // p6 6.43
        let j = judge();
        let a = adult(1);
        assert!(j.compute_target(&a, SkillId::MELEE, &CheckCtx::default().with_modifier(f64::NAN)).is_err());
        let env = Env { situation: f64::INFINITY, ..Env::default() };
        assert!(j.compute_target(&a, SkillId::MELEE, &CheckCtx::default().with_env(env)).is_err());
        assert!(j.compute_target(&a, SkillId(999), &CheckCtx::default()).is_err());
    }

    #[test]
    fn opposed_rules() {
        // p6 6.21: tie -> defender; margin +1 wins
        let mk = |n, deg: Degree, m: i32| OpRoll(pid(n), deg, Some(m));
        let o = opposed(&mk(1, Degree::Success, 5), &mk(2, Degree::Success, 5), true);
        assert!(!o.active_won);
        assert_eq!(o.winner, pid(2));
        assert!(opposed(&mk(1, Degree::Success, 6), &mk(2, Degree::Success, 5), true).active_won);
        assert!(!opposed(&mk(1, Degree::Failure, 6), &mk(2, Degree::Fumble, 5), true).active_won);
        assert!(opposed(&mk(1, Degree::Failure, 6), &mk(2, Degree::Fumble, 5), false).active_won);
        let imp = OpRoll(pid(2), Degree::Impossible, None);
        assert!(opposed(&mk(1, Degree::Success, -40), &imp, true).active_won);
        assert_eq!(opposed(&mk(1, Degree::Critical, 0), &imp, true).degree_gap, 7);
    }

    struct OpRoll(ActorId, Degree, Option<i32>);
    impl Rolled for OpRoll {
        fn actor(&self) -> ActorId {
            self.0
        }
        fn degree(&self) -> Degree {
            self.1
        }
        fn margin(&self) -> Option<i32> {
            self.2
        }
    }

    #[test]
    fn check_determinism_and_key_structure() {
        let j = judge();
        let a = adult(1).with_skill(SkillId::MELEE, 50).unwrap();
        let k = RollKey::new("x");
        let r1 = j.check(&a, SkillId::MELEE, &src(), &k, &CheckCtx::default()).unwrap();
        let r2 = j.check(&a, SkillId::MELEE, &src(), &k, &CheckCtx::default()).unwrap();
        assert_eq!(r1, r2);
        let j1 = serde_json::to_string(&r1).unwrap();
        assert_eq!(serde_json::from_str::<CheckResult>(&j1).unwrap(), r1);
    }

    #[test]
    fn bridge() {
        // p6 6.48 / 6.49
        assert_eq!(act_key(2, Role::Actor).unwrap(), RollKey::new(("act", 2u64, "a")));
        assert!(act_key(0, Role::Actor).is_err());
        let j = judge();
        let ex = add_condition(&adult(1), Condition::Exhausted, None, 5).unwrap();
        let spec = CheckSpec::new(SkillId::CLIMBING, Difficulty::Average);
        let r = j.check(&ex, spec.skill, &src(), &act_key(3, Role::Actor).unwrap(), &spec.ctx(None)).unwrap();
        assert!(r.plan.reasons.contains(&ImpossibleReason::Collapsed));
        assert!(r.rolls().is_empty() && r.degree() == Degree::Impossible && r.d100.is_none());
        assert_eq!(spec.harder(2).difficulty, Difficulty::VeryHard);
        assert_eq!(spec.harder(-9).difficulty, Difficulty::Routine);
    }

    #[test]
    fn expected_assisted_task_practice() {
        let j = judge();
        let a = adult(1).with_skill(SkillId::CRAFT, 50).unwrap();
        let p = j.expected_success(&a, SkillId::CRAFT, &CheckCtx::default()).unwrap();
        let t = j.compute_target(&a, SkillId::CRAFT, &CheckCtx::default()).unwrap().target;
        assert!((p - f64::from(t) / 100.0).abs() < 1e-12);
        // assisted: helpers never lower the chance; same key, same outcome
        let h = adult(2).with_skill(SkillId::CRAFT, 90).unwrap();
        let mut helped = 0;
        let mut plain = 0;
        for i in 0..2000u64 {
            let k = RollKey::new(("lift", i));
            let r = j.assisted_check(&a, &[&h], SkillId::CRAFT, &src(), &k, &CheckCtx::default()).unwrap();
            if r.result.success() {
                helped += 1;
            }
            if j.check(&a, SkillId::CRAFT, &src(), &k, &CheckCtx::default()).unwrap().success() {
                plain += 1;
            }
        }
        assert!(helped > plain);
        // extended task
        let spec = TaskSpec { successes_needed: 5, failures_allowed: 3 };
        let st = j.run_task(&a, SkillId::CRAFT, &src(), &RollKey::new("chair"), &CheckCtx::default(), &spec, 100).unwrap();
        assert_ne!(st.status(&spec), TaskStatus::Ongoing);
        assert_eq!(st, j.run_task(&a, SkillId::CRAFT, &src(), &RollKey::new("chair"), &CheckCtx::default(), &spec, 100).unwrap());
        // practice: diminishing returns, failures teach more than successes
        let g0 = practice_gain(0, Degree::Success, 10.0).unwrap();
        let g80 = practice_gain(80, Degree::Success, 10.0).unwrap();
        assert!(g0 > g80 && g80 > 0.0);
        assert!(practice_gain(50, Degree::Failure, 1.0).unwrap() > practice_gain(50, Degree::Success, 1.0).unwrap());
        assert!(practice_gain(50, Degree::Success, -1.0).is_err());
        let mut m = Memory::default();
        assert_eq!(apply_practice(&mut m, SkillId::CRAFT, 1.5).unwrap(), 1);
        assert_eq!(m.progress[&SkillId::CRAFT], 500);
        assert_eq!(apply_practice(&mut m, SkillId::CRAFT, 0.5).unwrap(), 2);
        assert!(!m.progress.contains_key(&SkillId::CRAFT));
        assert_eq!(apply_practice(&mut m, SkillId::CRAFT, 500.0).unwrap(), 100);
        assert_eq!(apply_practice(&mut m, SkillId::CRAFT, -1000.0).unwrap(), 0);
        assert_eq!(disuse_decay(100, 30.0).unwrap(), 0.0);
        assert!(disuse_decay(100, 455.0).unwrap() > 2.9);
    }

    #[test]
    fn assisted_helpers_use_leaders_tool_and_environment() {
        // A tool skill: helpers get the leader's tool, so they can help at all.
        let j = judge();
        let picks = Tool::new(10.0, &[SkillId::LOCKPICKING]);
        let ctx = CheckCtx { tool: Some(picks), ..CheckCtx::default() };
        let a = adult(1).with_skill(SkillId::LOCKPICKING, 50).unwrap();
        let h = adult(2).with_skill(SkillId::LOCKPICKING, 95).unwrap();
        let helper_target = j.compute_target(&h, SkillId::LOCKPICKING, &ctx).unwrap();
        assert!(helper_target.possible);
        let mut assisted = 0;
        for i in 0..300u64 {
            let r = j.assisted_check(&a, &[&h], SkillId::LOCKPICKING, &src(), &RollKey::new(("lock", i)), &ctx).unwrap();
            assert!(r.helpers[0].plan.possible);
            assert_eq!(r.helpers[0].plan.target, helper_target.target);
            if r.assisted {
                assisted += 1;
            }
        }
        assert!(assisted > 150, "assisted {assisted}/300");
        // Darkness and footing hit the helpers too.
        let dark = CheckCtx::default().with_env(Env { lux: Some(0.01), footing: Footing::Poor, situation: 0.0 });
        let ha = adult(3).with_skill(SkillId::ATHLETICS, 60).unwrap();
        let lit_t = j.compute_target(&ha, SkillId::ATHLETICS, &CheckCtx::default()).unwrap().target;
        let dark_t = j.compute_target(&ha, SkillId::ATHLETICS, &dark).unwrap().target;
        assert!(dark_t < lit_t);
        let r = j.assisted_check(&a, &[&ha], SkillId::ATHLETICS, &src(), &RollKey::new("dark"), &dark).unwrap();
        assert_eq!(r.helpers[0].plan.target, dark_t);
        // The leader's own modifier and advantages do not pass to helpers.
        let boosted = CheckCtx { modifier: 30.0, advantage: 2, ..dark.clone() };
        let r = j.assisted_check(&a, &[&ha], SkillId::ATHLETICS, &src(), &RollKey::new("dark"), &boosted).unwrap();
        assert_eq!(r.helpers[0].plan.target, dark_t);
        assert_eq!(r.helpers[0].plan.advantage, 0);
    }

    #[test]
    fn huge_advantage_counts_saturate() {
        let j = judge();
        let a = adult(1).with_skill(SkillId::ATHLETICS, 50).unwrap();
        let prone = add_condition(&a, Condition::Prone, None, 1).unwrap();
        for (adv, dis) in [(0, u32::MAX), (u32::MAX, 0), (u32::MAX, u32::MAX), (i32::MAX as u32, 0)] {
            let ctx = CheckCtx::default().with_dice(adv, dis);
            let p = j.compute_target(&prone, SkillId::ATHLETICS, &ctx).unwrap();
            assert!(p.advantage <= MAX_ADV_COUNT as i32 + 2 && p.disadvantage <= MAX_ADV_COUNT as i32 + 2);
            let r = j.check(&prone, SkillId::ATHLETICS, &src(), &RollKey::new("sat"), &ctx).unwrap();
            let net = r.d100.as_ref().unwrap().net_advantage;
            if dis == u32::MAX && adv == 0 {
                assert_eq!(net, -2, "huge disadvantage must stay a penalty");
            }
            if adv == u32::MAX && dis == 0 {
                assert_eq!(net, 2);
            }
        }
        let plan = CheckPlan { advantage: i32::MIN, disadvantage: i32::MAX, ..CheckPlan::impossible(Vec::new(), 0) };
        assert_eq!(plan.net(), -2);
    }

    #[test]
    fn practice_huge_gain_saturates() {
        let mut m = Memory::default();
        m.skills.insert(SkillId::CRAFT, 50);
        assert_eq!(apply_practice(&mut m, SkillId::CRAFT, 1e19).unwrap(), 100);
        assert_eq!(apply_practice(&mut m, SkillId::CRAFT, -1e19).unwrap(), 0);
        assert!(apply_practice(&mut m, SkillId::CRAFT, f64::NAN).is_err());
        assert!(apply_practice(&mut m, SkillId::CRAFT, f64::INFINITY).is_err());
    }
}
