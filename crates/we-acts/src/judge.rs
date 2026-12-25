//! The judge (s11 3.3 to 3.5): physics, body and perception may refuse; society only qualifies.

use crate::catalog::{has_hands, ActsCatalog, MOUTH_OK};
use crate::plan::{props_meet, Facts, Plan, Step};
use crate::prim::{Need, Prim, PrimGroup};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::actions::EntityId;
use we_contracts::acts::{EntityFacts, RoleFill};
use we_contracts::effect::OffenceKind;
use we_contracts::keys::{ActorId, PropKey};
use we_contracts::scales::{CoarsePosture, EntityKind, Manner, RefuseReason, Role};
use we_core::scale::{Difficulty, SkillId};

/// An offence tagged on an act (never a refusal).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Offence {
    pub kind: OffenceKind,
    pub victim: ActorId,
}

/// The ruling of the judge on a plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActRuling {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RefuseReason>,
    /// The role the refusal refers to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// A roll is needed for this skill (the hardest skilled step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillId>,
    /// Average when no skill.
    pub difficulty: Difficulty,
    /// Roles the judge filled (auto-found tools).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bind: BTreeMap<Role, EntityId>,
    /// Social qualification (only on ok).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quals: Vec<Offence>,
    /// The refusal came after the attempt started (too heavy, hurt hands): it costs time (PY-BUG-11).
    #[serde(default)]
    pub attempt: bool,
    /// Index of the refused step (None for class-level needs and plain refusals before any step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_step: Option<usize>,
}

impl ActRuling {
    pub fn refuse(reason: RefuseReason, role: Option<Role>) -> ActRuling {
        ActRuling { ok: false, reason: Some(reason), role, skill: None, difficulty: Difficulty::Average, bind: BTreeMap::new(), quals: Vec::new(), attempt: false, failed_step: None }
    }
    pub fn allow() -> ActRuling {
        ActRuling { ok: true, reason: None, role: None, skill: None, difficulty: Difficulty::Average, bind: BTreeMap::new(), quals: Vec::new(), attempt: false, failed_step: None }
    }
}

/// Switches of the judge. The defaults are the improved behaviour (DECISIONS 11).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JudgeRules {
    /// PY-BUG-6 reproduced when true: any unconsented touch of a person is an insult whatever the manner.
    pub contact_always_insult: bool,
    /// \[NEW\] s11 8.5: makeshift tools are one step harder, own tools one step easier for craft.
    pub tool_quality: bool,
    /// PY-BUG-4 reproduced when false: a named but unperceived instrument is silently replaced.
    pub named_tool_must_be_seen: bool,
    /// PY-BUG-5 fixed when true: a handless animal uses its mouth for 'hands:1'.
    pub mouth_grasp: bool,
}

impl Default for JudgeRules {
    fn default() -> Self {
        JudgeRules { contact_always_insult: false, tool_quality: true, named_tool_must_be_seen: true, mouth_grasp: true }
    }
}

impl JudgeRules {
    /// The Python behaviour, defects included.
    pub fn python_parity() -> JudgeRules {
        JudgeRules { contact_always_insult: true, tool_quality: false, named_tool_must_be_seen: false, mouth_grasp: false }
    }
}

/// Outcome of one step.
struct StepOk {
    skill: Option<SkillId>,
    difficulty: Difficulty,
    bind: BTreeMap<Role, EntityId>,
}

struct StepNo {
    reason: RefuseReason,
    role: Option<Role>,
    attempt: bool,
}

fn no(reason: RefuseReason, role: Option<Role>) -> StepNo {
    StepNo { reason, role, attempt: false }
}

/// First entity that has one of the props: held ones first, then those within reach; ids in sorted
/// order; 'exclude' ids skipped (s11 3.3 find_tool).
pub fn find_tool(facts: &Facts, want: &[PropKey], exclude: &[&EntityId]) -> Option<EntityId> {
    for held in [true, false] {
        for (id, e) in &facts.act.entities {
            let pass = if held { e.held } else { !e.held && e.reach };
            if pass && !exclude.contains(&id) && props_meet(&e.props, want) {
                return Some(id.clone());
            }
        }
    }
    None
}

/// \[NEW\] s11 8.5 preference: a proper tool (first-listed prop) before a makeshift one, held before
/// within reach, then by id. Returns the entity and whether it is makeshift.
pub fn find_tool_ranked(facts: &Facts, want: &[PropKey], exclude: &[&EntityId]) -> Option<(EntityId, bool)> {
    let first = want.first()?;
    let mut best: Option<((bool, bool), &EntityId)> = None;
    for (id, e) in &facts.act.entities {
        if !(e.held || e.reach) || exclude.contains(&id) || !props_meet(&e.props, want) {
            continue;
        }
        let makeshift = !e.props.contains(first);
        let rank = (makeshift, !e.held);
        if best.as_ref().is_none_or(|(r, _)| rank < *r) {
            best = Some((rank, id));
        }
    }
    best.map(|((makeshift, _), id)| (id.clone(), makeshift))
}

/// Whether the place, or something at hand, provides one of the props (s11 3.3 place_has).
pub fn place_has(facts: &Facts, want: &[PropKey]) -> bool {
    if props_meet(&facts.act.place.props, want) {
        return true;
    }
    let mut expand: Vec<PropKey> = Vec::new();
    for w in want {
        let more: &[&str] = match w.as_str() {
            "fire" => &["heat_source", "fire_starter", "burning"],
            "water" => &["liquid", "water"],
            "ground" => &["ground"],
            _ => &[],
        };
        expand.extend(more.iter().filter_map(|p| PropKey::new(*p).ok()));
    }
    !expand.is_empty() && find_tool(facts, &expand, &[]).is_some()
}

/// Difficulty of a skilled primitive under the circumstances (s11 3.3): +1 each for no light, cold
/// hands, tired >= 3, pain >= 0.5, in water; clamped to the ladder.
pub fn difficulty_for(base: Difficulty, facts: &Facts) -> Difficulty {
    let b = facts.body();
    let mut up = 0;
    up += i32::from(!facts.place().lux_ok);
    up += i32::from(b.cold_hands);
    up += i32::from(b.tired >= 3);
    up += i32::from(b.pain >= 0.5);
    up += i32::from(b.posture == CoarsePosture::InWater);
    base.harder(up)
}

/// Whether the frame left a name unresolved for this role. Entries "role:name" speak for one role
/// (PY-BUG-10 fixed per role); a bare name speaks for every role, as in Python.
fn unbound_for(plan: &Plan, role: Role) -> bool {
    plan.frame.unbound.iter().any(|u| match u.split_once(':') {
        Some((r, _)) if Role::from_key(r).is_some() => r == role.key(),
        _ => true,
    })
}

struct NeedCtx<'a> {
    cat: &'a ActsCatalog,
    facts: &'a Facts,
    plan: &'a Plan,
    rules: &'a JudgeRules,
}

impl NeedCtx<'_> {
    /// Check one need against a role map. 'prim' is None for class-level needs (every role is taken).
    fn check(&self, need: &Need, prim: Option<Prim>, roles: &BTreeMap<Role, RoleFill>, bind: &mut BTreeMap<Role, EntityId>, shift: &mut i32) -> Result<(), StepNo> {
        let facts = self.facts;
        let takes = |r: Role| prim.is_none_or(|p| self.cat.prim(p).roles.contains(&r));
        let named = |r: Role, bind: &BTreeMap<Role, EntityId>| -> Option<EntityId> {
            match roles.get(&r) {
                Some(RoleFill::Entity(e)) => Some(e.clone()),
                _ => bind.get(&r).cloned(),
            }
        };
        match need {
            Need::Awake | Need::Grip | Need::Fine => Ok(()),
            Need::Hands(n) => {
                let species = facts.species();
                // s11 8.4: things this step itself acts on do not block the slot that holds them.
                let own: Vec<&EntityId> = roles.values().filter_map(|f| if let RoleFill::Entity(e) = f { Some(e) } else { None }).chain(bind.values()).collect();
                if has_hands(species) || !self.rules.mouth_grasp {
                    if facts.hands_for(&own) < u32::from(*n) {
                        return Err(no(RefuseReason::BodyNoHands, None));
                    }
                    if facts.body().hurt_hands {
                        return Err(StepNo { reason: RefuseReason::BodyHurt, role: None, attempt: true });
                    }
                    Ok(())
                } else {
                    // The species gate admitted the primitive through the mouth: one slot.
                    let mouth_ok = prim.is_some_and(|p| MOUTH_OK.contains(&p)) && species.mouth && facts.mouth_for(&own);
                    if *n > 1 || !mouth_ok {
                        return Err(no(RefuseReason::BodyNoHands, None));
                    }
                    Ok(())
                }
            }
            Need::Speech => {
                if facts.species().speech {
                    Ok(())
                } else {
                    Err(no(RefuseReason::SpeciesCannot, None))
                }
            }
            Need::Light => {
                if facts.place().lux_ok {
                    Ok(())
                } else {
                    Err(no(RefuseReason::PlaceDark, None))
                }
            }
            Need::Reach(role) | Need::Held(role) | Need::Lift(role) | Need::Prop(role, _) => {
                let role = *role;
                if !takes(role) {
                    return Ok(());
                }
                let Some(id) = named(role, bind) else {
                    if matches!(need, Need::Prop(..)) && matches!(role, Role::Instrument | Role::Material | Role::Destination) {
                        return Ok(());
                    }
                    let unseen = prim != Some(Prim::Wait) && unbound_for(self.plan, role);
                    return Err(no(if unseen { RefuseReason::ThingNotSeen } else { RefuseReason::ThingNone }, Some(role)));
                };
                let Some(e) = facts.entity(&id) else {
                    return Err(no(RefuseReason::ThingNotSeen, Some(role)));
                };
                match need {
                    Need::Reach(_) if !(e.reach || e.held) => Err(no(RefuseReason::ThingNoReach, Some(role))),
                    Need::Held(_) if !e.held && !(e.reach && has_prop(e, "grabbable")) => {
                        Err(no(if e.reach { RefuseReason::ThingUnfit } else { RefuseReason::ThingNotHeld }, Some(role)))
                    }
                    Need::Lift(_) => match (facts.body().lift_kg, e.mass_kg) {
                        (Some(cap), Some(m)) if m.is_finite() && cap.is_finite() && m > cap => Err(StepNo { reason: RefuseReason::BodyWeak, role: Some(role), attempt: true }),
                        _ => Ok(()),
                    },
                    Need::Prop(_, set) if !props_meet(&e.props, set) => Err(no(RefuseReason::ThingUnfit, Some(role))),
                    _ => Ok(()),
                }
            }
            Need::Tool(role, set) => {
                let role = *role;
                let quality = |e: &EntityFacts, shift: &mut i32| {
                    if self.rules.tool_quality {
                        if set.first().is_some_and(|f| !e.props.contains(f)) {
                            *shift += 1;
                        } else if e.mine {
                            *shift -= 1;
                        }
                    }
                };
                if let Some(id) = named(role, bind) {
                    match facts.entity(&id) {
                        Some(e) => {
                            if !props_meet(&e.props, set) {
                                return Err(no(RefuseReason::ThingNoTool, Some(role)));
                            }
                            quality(e, shift);
                            return Ok(());
                        }
                        None if self.rules.named_tool_must_be_seen => return Err(no(RefuseReason::ThingNotSeen, Some(role))),
                        None => {}
                    }
                }
                let exclude: Vec<&EntityId> = roles.values().filter_map(|v| if let RoleFill::Entity(e) = v { Some(e) } else { None }).collect();
                let found = if self.rules.tool_quality { find_tool_ranked(facts, set, &exclude).map(|(id, _)| id) } else { find_tool(facts, set, &exclude) };
                match found {
                    Some(id) => {
                        if let Some(e) = facts.entity(&id) {
                            quality(e, shift);
                        }
                        bind.insert(role, id);
                        Ok(())
                    }
                    None => Err(no(RefuseReason::ThingNoTool, Some(role))),
                }
            }
            Need::PlaceHas(set) => {
                if place_has(facts, set) {
                    Ok(())
                } else {
                    let reason = match set.first().map(PropKey::as_str) {
                        Some("water") => RefuseReason::PlaceNoWater,
                        Some("fire") => RefuseReason::PlaceNoFire,
                        Some("ground") => RefuseReason::PlaceNoGround,
                        _ => RefuseReason::PlaceMedium,
                    };
                    Err(no(reason, None))
                }
            }
        }
    }

    fn step(&self, step: &Step) -> Result<StepOk, StepNo> {
        let def = self.cat.prim(step.prim);
        let b = self.facts.body();
        if !self.cat.species_allowed(step.prim, self.facts.species()) {
            return Err(no(RefuseReason::SpeciesCannot, None));
        }
        if step.prim != Prim::Sleep && (!b.conscious || b.asleep) {
            return Err(no(RefuseReason::BodyDown, None));
        }
        if b.tired >= 4 && matches!(def.group, PrimGroup::Body | PrimGroup::Matter) {
            return Err(no(RefuseReason::BodyTired, None));
        }
        let mut bind = BTreeMap::new();
        let mut shift = 0;
        for need in &def.needs {
            self.check(need, Some(step.prim), &step.roles, &mut bind, &mut shift)?;
        }
        let (skill, difficulty) = match def.skill {
            Some(s) => {
                // Own tools help only craft work (s11 8.5); a makeshift tool hurts any skill.
                let shift = if s == SkillId::CRAFT { shift } else { shift.max(0) };
                (Some(s), difficulty_for(def.diff, self.facts).harder(shift))
            }
            None => (None, Difficulty::Average),
        };
        Ok(StepOk { skill, difficulty, bind })
    }
}

fn has_prop(e: &EntityFacts, p: &str) -> bool {
    e.props.iter().any(|k| k.as_str() == p)
}

/// Judge one step alone (species gate, body gate, needs).
pub fn judge_step(cat: &ActsCatalog, plan: &Plan, index: usize, facts: &Facts, rules: &JudgeRules) -> ActRuling {
    let ctx = NeedCtx { cat, facts, plan, rules };
    match plan.steps.get(index).map(|s| ctx.step(s)) {
        Some(Ok(ok)) => ActRuling { skill: ok.skill, difficulty: ok.difficulty, bind: ok.bind, ..ActRuling::allow() },
        Some(Err(n)) => ActRuling { attempt: n.attempt, failed_step: Some(index), ..ActRuling::refuse(n.reason, n.role) },
        None => ActRuling::refuse(RefuseReason::Unclear, None),
    }
}

/// Judge a plan with the default rules.
pub fn judge(cat: &ActsCatalog, plan: &Plan, facts: &Facts) -> ActRuling {
    judge_with(cat, plan, facts, &JudgeRules::default())
}

/// Judge a plan (s11 3.3): steps in order, the first refusal wins; the hardest skilled step sets the
/// roll (ties: the later step); class-level needs are judged last; offences are tagged on success.
pub fn judge_with(cat: &ActsCatalog, plan: &Plan, facts: &Facts, rules: &JudgeRules) -> ActRuling {
    let ctx = NeedCtx { cat, facts, plan, rules };
    let mut out = ActRuling::allow();
    let mut hardest: (Option<SkillId>, Difficulty) = (None, Difficulty::Routine);
    for (i, step) in plan.steps.iter().enumerate() {
        match ctx.step(step) {
            Ok(ok) => {
                for (r, id) in ok.bind {
                    out.bind.insert(r, id);
                }
                if ok.skill.is_some() && ok.difficulty >= hardest.1 {
                    hardest = (ok.skill, ok.difficulty);
                }
            }
            Err(n) => return ActRuling { attempt: n.attempt, failed_step: Some(i), ..ActRuling::refuse(n.reason, n.role) },
        }
    }
    if let Some(class) = cat.class(&plan.frame.cls) {
        let mut shift = 0;
        for need in &class.needs {
            let mut bind = out.bind.clone();
            if let Err(n) = ctx.check(need, None, &plan.frame.roles, &mut bind, &mut shift) {
                // Class-level needs are judged after every step: the whole plan was tried.
                return ActRuling { attempt: n.attempt, failed_step: plan.steps.len().checked_sub(1), ..ActRuling::refuse(n.reason, n.role) };
            }
            out.bind = bind;
        }
        if hardest.0.is_some() && shift > 0 {
            hardest.1 = hardest.1.harder(shift);
        }
    }
    out.skill = hardest.0;
    out.difficulty = if hardest.0.is_some() { hardest.1 } else { Difficulty::Average };
    out.quals = quals(cat, plan, facts, rules);
    out
}

/// The offence a primitive can be: `OFFENCE_OF` of s11 3.5, plus `wear`, which s11 does not list (DECISIONS.md 28).
fn offence_of(prim: Prim) -> Option<OffenceKind> {
    use Prim::*;
    Some(match prim {
        Grasp | Carry | Ingest | TransferPossession | Harvest | Break | Cut | Dismantle | Deform | Wear => OffenceKind::Stole,
        Ignite => OffenceKind::Arson,
        Strike | ExertForce | Throw => OffenceKind::Struck,
        Expel | Express | BodyContact => OffenceKind::Insulted,
        _ => return None,
    })
}

const LIVING_ONLY: &[Prim] = &[Prim::Strike, Prim::ExertForce, Prim::Throw, Prim::Expel, Prim::Express, Prim::BodyContact];

/// Social qualification (s11 3.5): tags offences, never forbids. Deduplicated by (kind, victim), first
/// occurrence order.
pub fn quals(cat: &ActsCatalog, plan: &Plan, facts: &Facts, rules: &JudgeRules) -> Vec<Offence> {
    let mut out: Vec<Offence> = Vec::new();
    let class = cat.class(&plan.frame.cls);
    for step in &plan.steps {
        let Some(mut kind) = offence_of(step.prim) else { continue };
        let Some(target) = step.entity(Role::Patient).or_else(|| step.entity(Role::Recipient)) else { continue };
        let Some(e) = facts.entity(target) else { continue };
        let victim = if LIVING_ONLY.contains(&step.prim) {
            let Some(who) = target.actor() else { continue };
            if e.kind != EntityKind::Person || facts.consent.contains(&who) {
                continue;
            }
            let rude = matches!(step.manner(), Some(Manner::Hard | Manner::Insult));
            match step.prim {
                Prim::Expel | Prim::Express if !rude => continue,
                Prim::BodyContact => match class.and_then(|c| c.contact_offence) {
                    Some(k) => kind = k,
                    None if rude || rules.contact_always_insult => {}
                    None => continue,
                },
                _ => {}
            }
            who
        } else {
            // DECISIONS.md 28, not in s11 3.5: wearing takes a thing that is not in the hand (outcome.rs), and
            // that is a theft like 'grasp'. A held one was taken before.
            if e.mine || (step.prim == Prim::Wear && e.held) {
                continue;
            }
            let Some(owner) = e.owner else { continue };
            if facts.consent.contains(&owner) {
                continue;
            }
            owner
        };
        let o = Offence { kind, victim };
        if !out.contains(&o) {
            out.push(o);
        }
    }
    out
}
