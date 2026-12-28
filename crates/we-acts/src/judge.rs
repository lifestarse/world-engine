//! The judge (s11 3.3 to 3.5): physics, body and perception may refuse; society only qualifies.

use crate::catalog::{ActsCatalog, StepBind, MOUTH_OK};
use crate::plan::{props_meet, Facts, Plan, Step};
use crate::prim::{Need, Prim, PrimGroup};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::actions::EntityId;
use we_contracts::acts::{EntityFacts, RoleFill, SlotUse};
use we_contracts::effect::OffenceKind;
use we_contracts::keys::{ActorId, ItemId, PropKey};
use we_contracts::scales::{CoarsePosture, EntityKind, Manner, RefuseReason, Role};
use we_core::scale::{Difficulty, SkillId};

/// An offence tagged on an act (never a refusal).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Offence {
    pub kind: OffenceKind,
    pub victim: ActorId,
    /// \[NEW\] The thing a theft or a robbery took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemId>,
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
        ActRuling {
            ok: false,
            reason: Some(reason),
            role,
            skill: None,
            difficulty: Difficulty::Average,
            bind: BTreeMap::new(),
            quals: Vec::new(),
            attempt: false,
            failed_step: None,
        }
    }
    pub fn allow() -> ActRuling {
        ActRuling {
            ok: true,
            reason: None,
            role: None,
            skill: None,
            difficulty: Difficulty::Average,
            bind: BTreeMap::new(),
            quals: Vec::new(),
            attempt: false,
            failed_step: None,
        }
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
    /// PY-BUG-4 reproduced when false: an instrument named but not perceived, or left unresolved in
    /// the frame, is silently replaced.
    pub named_tool_must_be_seen: bool,
    /// PY-BUG-5 fixed when true: a handless animal uses its mouth for 'hands:1'.
    pub mouth_grasp: bool,
}

impl Default for JudgeRules {
    fn default() -> Self {
        JudgeRules {
            contact_always_insult: false,
            tool_quality: true,
            named_tool_must_be_seen: true,
            mouth_grasp: true,
        }
    }
}

impl JudgeRules {
    /// The Python behaviour, defects included.
    pub fn python_parity() -> JudgeRules {
        JudgeRules {
            contact_always_insult: true,
            tool_quality: false,
            named_tool_must_be_seen: false,
            mouth_grasp: false,
        }
    }
}

/// Core classes whose going ('move_self') is no feat: who can walk arrives, without a roll (owner, 26 Dec 2026). What
/// stops him is refused with its reason (down, tired, cannot walk). Climbing and crawling are still rolled; a
/// family clears the skill of its own walking classes.
const PLAIN_GOING: [&str; 2] = ["move_self", "fetch"];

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
    StepNo {
        reason,
        role,
        attempt: false,
    }
}

/// The refusal of a place that has none of the props.
fn place_lacks(want: &[PropKey]) -> StepNo {
    let reason = match want.first().map(PropKey::as_str) {
        Some("water") => RefuseReason::PlaceNoWater,
        Some("fire") => RefuseReason::PlaceNoFire,
        Some("ground") => RefuseReason::PlaceNoGround,
        _ => RefuseReason::PlaceMedium,
    };
    no(reason, None)
}

/// First entity that has one of the props: held ones first, then those within reach; ids in sorted
/// order; 'exclude' ids skipped (s11 3.3 find_tool).
pub fn find_tool(facts: &Facts, want: &[PropKey], exclude: &[&EntityId]) -> Option<EntityId> {
    for held in [true, false] {
        for (id, e) in &facts.entities {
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
pub fn find_tool_ranked(
    facts: &Facts,
    want: &[PropKey],
    exclude: &[&EntityId],
) -> Option<(EntityId, bool)> {
    let first = want.first()?;
    let mut best: Option<((bool, bool), &EntityId)> = None;
    for (id, e) in &facts.entities {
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
    if props_meet(&facts.place.props, want) {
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
    let b = &facts.body;
    let mut up = 0;
    up += i32::from(!facts.place.lux_ok);
    up += i32::from(b.cold_hands);
    up += i32::from(b.tired >= 3);
    up += i32::from(b.pain >= 0.5);
    up += i32::from(b.posture == CoarsePosture::InWater);
    base.harder(up)
}

/// Whether the frame left a name unresolved for this role of a step (PY-BUG-10 decided per role); a
/// name with no role speaks for every role, as in Python. Unresolved names carry frame roles, and a
/// step may take its role from another one ("pour(patient=material)"), so the role is translated back
/// through the binding of the step first. 'from' is None for class-level needs (frame roles already).
fn unbound_for(plan: &Plan, from: Option<&StepBind>, role: Role) -> bool {
    let left = |r: Role| plan.frame.unbound.iter().any(|u| u.for_role(r));
    match from {
        Some(StepBind::Explicit(list)) if list.iter().any(|(mine, _)| *mine == role) => list
            .iter()
            .any(|(mine, theirs)| *mine == role && left(*theirs)),
        _ => left(role),
    }
}

struct NeedCtx<'a> {
    cat: &'a ActsCatalog,
    facts: &'a Facts,
    plan: &'a Plan,
    rules: &'a JudgeRules,
}

impl NeedCtx<'_> {
    /// Check one need against a role map. 'prim' is None for class-level needs (every role is taken);
    /// 'from' is how the step took its roles from the frame.
    fn check(
        &self,
        need: &Need,
        prim: Option<Prim>,
        from: Option<&StepBind>,
        roles: &BTreeMap<Role, RoleFill>,
        bind: &mut BTreeMap<Role, EntityId>,
        shift: &mut i32,
    ) -> Result<(), StepNo> {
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
                // s11 8.4: things this step itself acts on do not block the slot that holds them.
                let own: Vec<&EntityId> = roles
                    .values()
                    .filter_map(|f| {
                        if let RoleFill::Entity(e) = f {
                            Some(e)
                        } else {
                            None
                        }
                    })
                    .chain(bind.values())
                    .collect();
                self.hands(*n, prim, facts.hands_for(&own), facts.mouth_for(&own))
            }
            Need::Speech => {
                if facts.species.speech {
                    Ok(())
                } else {
                    Err(no(RefuseReason::SpeciesCannot, None))
                }
            }
            Need::Light => {
                if facts.place.lux_ok {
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
                    if matches!(need, Need::Prop(..))
                        && matches!(role, Role::Instrument | Role::Material | Role::Destination)
                    {
                        return Ok(());
                    }
                    let unseen = prim != Some(Prim::Wait) && unbound_for(self.plan, from, role);
                    return Err(no(
                        if unseen {
                            RefuseReason::ThingNotSeen
                        } else {
                            RefuseReason::ThingNone
                        },
                        Some(role),
                    ));
                };
                let Some(e) = facts.entity(&id) else {
                    return Err(no(RefuseReason::ThingNotSeen, Some(role)));
                };
                match need {
                    Need::Reach(_) if !(e.reach || e.held) => {
                        Err(no(RefuseReason::ThingNoReach, Some(role)))
                    }
                    Need::Held(_) if !e.held && !(e.reach && has_prop(e, "grabbable")) => Err(no(
                        if e.reach {
                            RefuseReason::ThingUnfit
                        } else {
                            RefuseReason::ThingNotHeld
                        },
                        Some(role),
                    )),
                    Need::Lift(_) => match (facts.body.lift_kg, e.mass_kg) {
                        (Some(cap), Some(m)) if m.is_finite() && cap.is_finite() && m > cap => {
                            Err(StepNo {
                                reason: RefuseReason::BodyWeak,
                                role: Some(role),
                                attempt: true,
                            })
                        }
                        _ => Ok(()),
                    },
                    Need::Prop(_, set) if !props_meet(&e.props, set) => {
                        Err(no(RefuseReason::ThingUnfit, Some(role)))
                    }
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
                        None if self.rules.named_tool_must_be_seen => {
                            return Err(no(RefuseReason::ThingNotSeen, Some(role)))
                        }
                        None => {}
                    }
                } else if self.rules.named_tool_must_be_seen && unbound_for(self.plan, from, role) {
                    // PY-BUG-4: the tool was named and is not there. No other one takes its place.
                    return Err(no(RefuseReason::ThingNotSeen, Some(role)));
                }
                let exclude: Vec<&EntityId> = roles
                    .values()
                    .filter_map(|v| {
                        if let RoleFill::Entity(e) = v {
                            Some(e)
                        } else {
                            None
                        }
                    })
                    .collect();
                let found = if self.rules.tool_quality {
                    find_tool_ranked(facts, set, &exclude).map(|(id, _)| id)
                } else {
                    find_tool(facts, set, &exclude)
                };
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
                // What only strikes a spark lights a fire and heats nothing: a flint in the bag cooks no meat.
                let hot = || {
                    let warm: Vec<PropKey> = ["heat_source", "burning"]
                        .iter()
                        .filter_map(|p| PropKey::new(*p).ok())
                        .collect();
                    props_meet(&facts.place.props, set) || find_tool(facts, &warm, &[]).is_some()
                };
                if place_has(facts, set) && (prim != Some(Prim::Heat) || hot()) {
                    Ok(())
                } else {
                    Err(place_lacks(set))
                }
            }
        }
    }

    /// `Hands(n)` (s11 3.3, 8.4) with the count of the hands and the mouth that can be used: 'n' hands, and
    /// none hurt. A species without hands uses its mouth, one slot, for the primitives the species gate
    /// admitted that way.
    fn hands(&self, n: u8, prim: Option<Prim>, hands: u32, mouth: bool) -> Result<(), StepNo> {
        let species = &self.facts.species;
        if species.has_hands() || !self.rules.mouth_grasp {
            if hands < u32::from(n) {
                return Err(no(RefuseReason::BodyNoHands, None));
            }
            if self.facts.body.hurt_hands {
                return Err(StepNo {
                    reason: RefuseReason::BodyHurt,
                    role: None,
                    attempt: true,
                });
            }
            return Ok(());
        }
        let mouth_ok = prim.is_some_and(|p| MOUTH_OK.contains(&p)) && species.mouth && mouth;
        if n > 1 || !mouth_ok {
            return Err(no(RefuseReason::BodyNoHands, None));
        }
        Ok(())
    }

    /// The part of a step the core judges for a plan its family judges itself (DECISIONS 43): the species and
    /// body gate, hands that work when the act needs 'hands' at all, and the fire that heats.
    fn family_step(&self, step: &Step, hands: bool) -> Result<(), StepNo> {
        self.gate(step)?;
        let slots = self.facts.grasp_slots();
        let working = |hand: bool| {
            slots
                .iter()
                .filter(|s| s.kind.is_hand() == hand && s.state != SlotUse::Lost)
                .count() as u32
        };
        for need in &self.cat.prim(step.prim).needs {
            match need {
                // What the hands hold is the family's affair: its tools are not in the roles of every step.
                Need::Hands(n) if hands => {
                    self.hands(*n, Some(step.prim), working(true), working(false) > 0)?
                }
                // s11 8.6: the fire can go out while the act runs, and the typed facts of the family are used
                // up by then. Only the fire of the place heats: 'place_has' would take a flint in the
                // pocket or a torch in the hand. (The fire `ignite` asks for is the igniter, which the family
                // has judged.)
                Need::PlaceHas(set)
                    if step.prim == Prim::Heat && !props_meet(&self.facts.place.props, set) =>
                {
                    return Err(place_lacks(set))
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Species and body gate of a step: who can do the primitive at all.
    fn gate(&self, step: &Step) -> Result<(), StepNo> {
        let b = &self.facts.body;
        if !self.cat.species_allowed(step.prim, &self.facts.species) {
            return Err(no(RefuseReason::SpeciesCannot, None));
        }
        if step.prim != Prim::Sleep && (!b.conscious || b.asleep) {
            return Err(no(RefuseReason::BodyDown, None));
        }
        if b.tired >= 4
            && matches!(
                self.cat.prim(step.prim).group,
                PrimGroup::Body | PrimGroup::Matter
            )
        {
            return Err(no(RefuseReason::BodyTired, None));
        }
        Ok(())
    }

    /// Judge the step at 'index' of the plan (the steps of a plan follow the template of its class).
    fn step(&self, index: usize, step: &Step) -> Result<StepOk, StepNo> {
        self.gate(step)?;
        let def = self.cat.prim(step.prim);
        let from = self
            .cat
            .class(&self.plan.frame.cls)
            .and_then(|c| c.plan.get(index))
            .map(|t| &t.bind);
        let mut bind = BTreeMap::new();
        let mut shift = 0;
        for need in &def.needs {
            self.check(
                need,
                Some(step.prim),
                from,
                &step.roles,
                &mut bind,
                &mut shift,
            )?;
        }
        // A thing takes another in only when it is made to hold things. A place and a person are no such
        // destination.
        if matches!(step.prim, Prim::Place | Prim::Release | Prim::Throw) {
            let into = step
                .entity(Role::Destination)
                .and_then(|id| self.facts.entity(id));
            if into.is_some_and(|e| {
                matches!(e.kind, EntityKind::Thing | EntityKind::Substance)
                    && !has_prop(e, "container")
            }) {
                return Err(no(RefuseReason::ThingUnfit, Some(Role::Destination)));
            }
        }
        let plain =
            step.prim == Prim::MoveSelf && PLAIN_GOING.contains(&self.plan.frame.cls.as_str());
        let (skill, difficulty) = match def.skill.filter(|_| !plain) {
            Some(s) => {
                // Own tools help only craft work (s11 8.5); a makeshift tool hurts any skill.
                let shift = if s == SkillId::CRAFT {
                    shift
                } else {
                    shift.max(0)
                };
                (Some(s), difficulty_for(def.diff, self.facts).harder(shift))
            }
            None => (None, Difficulty::Average),
        };
        Ok(StepOk {
            skill,
            difficulty,
            bind,
        })
    }
}

fn has_prop(e: &EntityFacts, p: &str) -> bool {
    e.props.iter().any(|k| k.as_str() == p)
}

/// Judge one step alone (species gate, body gate, needs).
pub fn judge_step(
    cat: &ActsCatalog,
    plan: &Plan,
    index: usize,
    facts: &Facts,
    rules: &JudgeRules,
) -> ActRuling {
    let ctx = NeedCtx {
        cat,
        facts,
        plan,
        rules,
    };
    match plan.steps.get(index).map(|s| ctx.step(index, s)) {
        Some(Ok(ok)) => ActRuling {
            skill: ok.skill,
            difficulty: ok.difficulty,
            bind: ok.bind,
            ..ActRuling::allow()
        },
        Some(Err(n)) => ActRuling {
            attempt: n.attempt,
            failed_step: Some(index),
            ..ActRuling::refuse(n.reason, n.role)
        },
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
    let ctx = NeedCtx {
        cat,
        facts,
        plan,
        rules,
    };
    let mut out = ActRuling::allow();
    let mut hardest: (Option<SkillId>, Difficulty) = (None, Difficulty::Routine);
    for (i, step) in plan.steps.iter().enumerate() {
        match ctx.step(i, step) {
            Ok(ok) => {
                for (r, id) in ok.bind {
                    out.bind.insert(r, id);
                }
                if ok.skill.is_some() && ok.difficulty >= hardest.1 {
                    hardest = (ok.skill, ok.difficulty);
                }
            }
            Err(n) => {
                return ActRuling {
                    attempt: n.attempt,
                    failed_step: Some(i),
                    ..ActRuling::refuse(n.reason, n.role)
                }
            }
        }
    }
    if let Some(class) = cat.class(&plan.frame.cls) {
        let mut shift = 0;
        for need in &class.needs {
            let mut bind = out.bind.clone();
            if let Err(n) = ctx.check(need, None, None, &plan.frame.roles, &mut bind, &mut shift) {
                // Class-level needs are judged after every step: the whole plan was tried.
                return ActRuling {
                    attempt: n.attempt,
                    failed_step: plan.steps.len().checked_sub(1),
                    ..ActRuling::refuse(n.reason, n.role)
                };
            }
            out.bind = bind;
        }
        if hardest.0.is_some() && shift > 0 {
            hardest.1 = hardest.1.harder(shift);
        }
    }
    out.skill = hardest.0;
    out.difficulty = if hardest.0.is_some() {
        hardest.1
    } else {
        Difficulty::Average
    };
    out.quals = quals(cat, plan, facts, rules);
    out
}

/// \[NEW\] The core part of the judgement of a plan that its family judges itself
/// ('ActFamily::judges_alone', DECISIONS 43), at the start and in every re-check of a long act: the species
/// and body gate of every step, the hands it needs (not lost, not hurt), the fire of the place for a step that
/// heats, and every thing the frame names is perceived and in reach. The other needs of the primitives are
/// left to the family. Offences are tagged as in 'judge_with'.
/// 'hands' is the answer of 'ActFamily::uses_hands'. When it is false no step asks for hands: the plan of the
/// class also lists steps the family does only under a condition (`el.dry` takes off what is worn), and an act
/// that can be done without hands is not refused for them.
pub fn judge_family_plan(
    cat: &ActsCatalog,
    plan: &Plan,
    facts: &Facts,
    rules: &JudgeRules,
    hands: bool,
) -> ActRuling {
    let ctx = NeedCtx {
        cat,
        facts,
        plan,
        rules,
    };
    for (i, step) in plan.steps.iter().enumerate() {
        if let Err(n) = ctx.family_step(step, hands) {
            return ActRuling {
                attempt: n.attempt,
                failed_step: Some(i),
                ..ActRuling::refuse(n.reason, n.role)
            };
        }
    }
    for (role, fill) in &plan.frame.roles {
        let RoleFill::Entity(id) = fill else { continue };
        match facts.entity(id) {
            None => return ActRuling::refuse(RefuseReason::ThingNotSeen, Some(*role)),
            Some(e) if !(e.reach || e.held) => {
                return ActRuling::refuse(RefuseReason::ThingNoReach, Some(*role))
            }
            Some(_) => {}
        }
    }
    ActRuling {
        quals: quals(cat, plan, facts, rules),
        ..ActRuling::allow()
    }
}

/// The offence a primitive can be: `OFFENCE_OF` of s11 3.5, plus `wear`, which s11 does not list (DECISIONS.md 28).
fn offence_of(prim: Prim) -> Option<OffenceKind> {
    use Prim::*;
    Some(match prim {
        Grasp | Carry | Ingest | TransferPossession | Harvest | Break | Cut | Dismantle
        | Deform | Wear => OffenceKind::Stole,
        Ignite => OffenceKind::Arson,
        Strike | ExertForce | Throw => OffenceKind::Struck,
        Expel | Express | BodyContact => OffenceKind::Insulted,
        _ => return None,
    })
}

const LIVING_ONLY: &[Prim] = &[
    Prim::Strike,
    Prim::ExertForce,
    Prim::Throw,
    Prim::Expel,
    Prim::Express,
    Prim::BodyContact,
];

/// Social qualification (s11 3.5): tags offences, never forbids. Deduplicated by (kind, victim, thing), first
/// occurrence order. \[NEW\] The offence of a class ('ClassDef::contact_offence') is tagged once against the
/// person it is done to, whatever primitives it is made of.
pub fn quals(cat: &ActsCatalog, plan: &Plan, facts: &Facts, rules: &JudgeRules) -> Vec<Offence> {
    let class = cat.class(&plan.frame.cls);
    let class_offence = class.and_then(|c| c.contact_offence).and_then(|kind| {
        [Role::Patient, Role::Recipient].into_iter().find_map(|r| {
            let Some(RoleFill::Entity(id)) = plan.frame.roles.get(&r) else {
                return None;
            };
            let victim = id.actor()?;
            let e = facts.entity(id)?;
            (e.kind == EntityKind::Person && !facts.consent.contains(&victim)).then_some(Offence {
                kind,
                victim,
                item: None,
            })
        })
    });
    let mut out: Vec<Offence> = class_offence.into_iter().collect();
    for step in &plan.steps {
        let Some(mut kind) = offence_of(step.prim) else {
            continue;
        };
        // A throw is done to whom it is aimed at, not to the thing that flies.
        let target = if step.prim == Prim::Throw {
            step.entity(Role::Destination)
        } else {
            step.entity(Role::Patient)
                .or_else(|| step.entity(Role::Recipient))
        };
        let Some(target) = target else { continue };
        let Some(e) = facts.entity(target) else {
            continue;
        };
        let victim = if LIVING_ONLY.contains(&step.prim) {
            let Some(who) = target.actor() else { continue };
            if e.kind != EntityKind::Person || facts.consent.contains(&who) {
                continue;
            }
            if class_offence.is_some_and(|o| o.victim == who) {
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
            // DECISIONS.md 68, not in s11 3.5: an owner who gets his own thing into his hands loses nothing.
            if step.prim == Prim::TransferPossession
                && step.entity(Role::Recipient).and_then(EntityId::actor) == Some(owner)
            {
                continue;
            }
            owner
        };
        let item = match target {
            EntityId::Item(i) if matches!(kind, OffenceKind::Stole | OffenceKind::Robbed) => {
                Some(*i)
            }
            _ => None,
        };
        let o = Offence { kind, victim, item };
        if !out.contains(&o) {
            out.push(o);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{ClassDef, CoreData, FamilyData, FamilyId};
    use crate::notice::ObserverView;
    use crate::plan::{decompose, entity, human_facts};
    use crate::process::ProcState;
    use crate::system::{
        ActFamily, ActsStore, AttemptCtx, Families, FixedRoller, ProcessWorld, Rolled,
    };
    use we_contracts::acts::{ActFrame, GraspSlot, SlotKind, Unbound};
    use we_contracts::keys::{ClassId, ItemId, PersonId};
    use we_contracts::scales::FrameSource;
    use we_core::id::IdAlloc;
    use we_core::scale::Degree;
    use we_core::time::Instant;

    /// The plan of a class whose controller filled 'roles' and left a name unresolved for each role of
    /// 'ghosts'.
    fn plan(cat: &ActsCatalog, cls: &str, roles: &[(Role, u64)], ghosts: &[Role]) -> Plan {
        let frame = ActFrame {
            cls: ClassId::new(cls).unwrap(),
            lemma: None,
            roles: roles
                .iter()
                .map(|(r, n)| (*r, RoleFill::Entity(EntityId::Item(ItemId(*n)))))
                .collect(),
            unbound: ghosts.iter().map(|r| Unbound::role(*r, "ghost")).collect(),
            source: FrameSource::Free,
        };
        decompose(cat, &frame).unwrap()
    }

    /// The refusal of such a plan: reason, role and step.
    fn ruling(
        cat: &ActsCatalog,
        facts: &Facts,
        cls: &str,
        roles: &[(Role, u64)],
        ghosts: &[Role],
    ) -> (Option<RefuseReason>, Option<Role>, Option<usize>) {
        let plan = plan(cat, cls, roles, ghosts);
        let r = judge(cat, &plan, facts);
        assert!(!r.ok);
        if let Some(i) = r.failed_step {
            let alone = judge_step(cat, &plan, i, facts, &JudgeRules::default());
            assert_eq!(
                (alone.reason, alone.role),
                (r.reason, r.role),
                "the step alone and the plan agree"
            );
        }
        (r.reason, r.role, r.failed_step)
    }

    /// PY-BUG-10 per role: fill is pour(patient=material, destination=patient), so the liquid the pour
    /// misses is the Material of the frame, not its Patient.
    #[test]
    fn unbound_name_follows_the_renamed_role_of_fill() {
        let cat = ActsCatalog::standard();
        let facts = human_facts().with_entity(
            EntityId::Item(ItemId(1)),
            entity(EntityKind::Thing, &["grabbable", "container"]),
        );
        let step = |reason| (Some(reason), Some(Role::Patient), Some(0));
        let vessel = [(Role::Patient, 1)];
        assert_eq!(
            ruling(&cat, &facts, "fill", &vessel, &[Role::Material]),
            step(RefuseReason::ThingNotSeen)
        );
        assert_eq!(
            ruling(&cat, &facts, "fill", &vessel, &[]),
            step(RefuseReason::ThingNone)
        );
        // An unseen vessel says nothing about the liquid that was never named.
        assert_eq!(
            ruling(&cat, &facts, "fill", &[], &[Role::Patient]),
            step(RefuseReason::ThingNone)
        );
        assert_eq!(
            ruling(&cat, &facts, "fill", &[], &[Role::Patient, Role::Material]),
            step(RefuseReason::ThingNotSeen)
        );
    }

    /// PY-BUG-4: a tool that was named and resolved to nothing is not replaced by another in reach.
    #[test]
    fn an_unresolved_tool_is_not_replaced() {
        let cat = ActsCatalog::standard();
        let (bread, knife) = (EntityId::Item(ItemId(1)), EntityId::Item(ItemId(2)));
        let facts = human_facts()
            .with_entity(
                bread,
                entity(EntityKind::Thing, &["grabbable", "cuttable", "edible"]),
            )
            .with_entity(
                knife.clone(),
                entity(EntityKind::Thing, &["grabbable", "sharp"]),
            );
        let on_bread = [(Role::Patient, 1)];
        assert_eq!(
            ruling(&cat, &facts, "cut", &on_bread, &[Role::Instrument]),
            (
                Some(RefuseReason::ThingNotSeen),
                Some(Role::Instrument),
                Some(0)
            )
        );
        // Not named at all, the knife is found; so it is for Python, whatever was named.
        let r = judge(&cat, &plan(&cat, "cut", &on_bread, &[]), &facts);
        assert_eq!((r.ok, r.bind.get(&Role::Instrument)), (true, Some(&knife)));
        let r = judge_with(
            &cat,
            &plan(&cat, "cut", &on_bread, &[Role::Instrument]),
            &facts,
            &JudgeRules::python_parity(),
        );
        assert_eq!((r.ok, r.bind.get(&Role::Instrument)), (true, Some(&knife)));
    }

    /// The shape of the data classes of the material families (food.cut: grasp the instrument, then cut).
    #[test]
    fn unbound_instrument_is_not_seen_when_the_first_step_grasps_it() {
        let food = FamilyId::new("food").unwrap();
        let cut = ClassDef::new(
            "food.cut",
            &food,
            "grasp(patient=instrument) > cut(patient,instrument)",
            1.0,
        )
        .unwrap();
        let cat = ActsCatalog::load(
            &CoreData::embedded(),
            &[FamilyData {
                id: Some(food),
                classes: vec![cut],
                ..FamilyData::default()
            }],
        )
        .unwrap();
        let facts = human_facts().with_entity(
            EntityId::Item(ItemId(1)),
            entity(EntityKind::Thing, &["grabbable", "cuttable", "edible"]),
        );
        let step = |reason| (Some(reason), Some(Role::Patient), Some(0));
        let bread = [(Role::Patient, 1)];
        assert_eq!(
            ruling(&cat, &facts, "food.cut", &bread, &[Role::Instrument]),
            step(RefuseReason::ThingNotSeen)
        );
        assert_eq!(
            ruling(&cat, &facts, "food.cut", &bread, &[]),
            step(RefuseReason::ThingNone)
        );
        // An unseen bread does not make the unnamed knife "not seen".
        assert_eq!(
            ruling(&cat, &facts, "food.cut", &[], &[Role::Patient]),
            step(RefuseReason::ThingNone)
        );
    }

    /// A family that judges its long acts itself: field work with a tool, heating at a fire, and drying, which
    /// needs no hands although its plan has steps for what is worn.
    struct Alone(Vec<ClassDef>);
    impl Alone {
        fn new() -> Alone {
            let fam = FamilyId::new("alone").unwrap();
            let class =
                |id: &str, plan: &str| ClassDef::new(id, &fam, plan, 5.0).unwrap().durative();
            Alone(vec![
                class("till", "grasp(patient=instrument) > deform(patient)"),
                class("simmer", "grasp(patient=instrument) > heat(patient)"),
                class("bask", "doff(patient) > dry(patient) > wear(patient)"),
            ])
        }
    }
    impl ActFamily for Alone {
        fn id(&self) -> FamilyId {
            FamilyId::new("alone").unwrap()
        }
        fn classes(&self) -> &[ClassDef] {
            &self.0
        }
        fn judges_alone(&self, _: &Plan, _: &Facts) -> bool {
            true
        }
        fn uses_hands(&self, plan: &Plan) -> bool {
            plan.frame.cls.as_str() != "bask"
        }
    }

    /// The actor as he is now.
    struct Now(Facts);
    impl ProcessWorld for Now {
        fn tempo(&self, _: ActorId) -> f64 {
            1.0
        }
        fn facts(&self, _: ActorId) -> Option<Facts> {
            Some(self.0.clone())
        }
        fn observers(&self, _: ActorId) -> Vec<ObserverView> {
            Vec::new()
        }
    }

    /// Does 'cls' with thing 1 as its instrument. With 'later' None: the refusal at the start. Else the act
    /// starts under 'facts', and it is the refusal that stops it at the next step under 'later'. The flag
    /// says whether the ruling is a tried one.
    fn alone(cls: &str, facts: &Facts, later: Option<&Facts>) -> Option<(RefuseReason, bool)> {
        let fam = Alone::new();
        let mut fams = Families::new();
        fams.register(&fam).unwrap();
        let cat = fams.catalog().unwrap();
        let rules = JudgeRules::default();
        let roller = FixedRoller(Rolled::Degree(Degree::Great));
        let ctx = AttemptCtx {
            cat: &cat,
            families: &fams,
            rules,
            now: Instant::at_minute(100),
            step_s: Some(60.0),
            roller: &roller,
            observers: &[],
        };
        let plan = plan(&cat, cls, &[(Role::Instrument, 1)], &[]);
        let mut store = ActsStore::new();
        let rep = store.attempt(
            &ctx,
            &mut IdAlloc::default(),
            ActorId::Person(PersonId(1)),
            facts,
            &plan.frame,
        );
        let start = rep.ledger.refusal.map(|r| r.reason);
        let (reason, seen) = match later {
            None => (start, facts),
            Some(now) => {
                assert_eq!(start, None, "{cls} starts");
                let pid = rep.process.expect("a durative class is a process");
                store.processes.get_mut(&pid).unwrap().need_s = 600.0;
                let reps = store.advance_processes_with(
                    &cat,
                    &rules,
                    Some(&fams),
                    &Now(now.clone()),
                    Instant::at_minute(101),
                    60.0,
                );
                assert_eq!(reps.len(), 1);
                assert_eq!(
                    reps[0].state,
                    if reps[0].refused.is_some() {
                        ProcState::Stopped
                    } else {
                        ProcState::Going
                    }
                );
                (reps[0].refused.as_ref().map(|r| r.reason), now)
            }
        };
        let r = judge_family_plan(&cat, &plan, seen, &rules, fam.uses_hands(&plan));
        assert_eq!(r.reason, reason);
        reason.map(|x| (x, r.attempt))
    }

    fn slots(right: SlotUse, left: SlotUse) -> Option<Vec<GraspSlot>> {
        Some(vec![
            GraspSlot::new(SlotKind::RightHand, right),
            GraspSlot::new(SlotKind::LeftHand, left),
            GraspSlot::new(SlotKind::Mouth, SlotUse::Free),
        ])
    }

    /// DECISIONS 43: hurt and lost hands refuse the act of a family that judges alone as they refuse any other
    /// (s11 3.3, 8.4), at its start and while it runs. What the hands hold does not.
    #[test]
    fn a_family_that_judges_alone_needs_hands_that_work() {
        let spade = EntityId::Item(ItemId(1));
        let mut whole = human_facts().with_entity(
            spade.clone(),
            EntityFacts {
                held: true,
                ..entity(EntityKind::Thing, &["grabbable"])
            },
        );
        // The step that works the ground does not name the spade that fills both hands.
        whole.body.free_hands = 0;
        whole.body.slots = slots(SlotUse::Holds(spade.clone()), SlotUse::Holds(spade.clone()));
        assert_eq!(alone("till", &whole, None), None);
        assert_eq!(alone("till", &whole, Some(&whole)), None);

        let mut hurt = whole.clone();
        hurt.body.hurt_hands = true;
        let mut one_arm = whole.clone();
        one_arm.body.slots = slots(SlotUse::Holds(spade), SlotUse::Lost);
        for (now, want) in [
            (&hurt, (RefuseReason::BodyHurt, true)),
            (&one_arm, (RefuseReason::BodyNoHands, false)),
        ] {
            assert_eq!(alone("till", now, None), Some(want));
            assert_eq!(alone("till", &whole, Some(now)), Some(want));
        }
        // One hand is enough for a step that asks for one.
        one_arm.place.props = vec![PropKey::new("fire").unwrap()];
        assert_eq!(alone("simmer", &one_arm, None), None);
    }

    /// An act its family does without hands (s12 3.5.1: `el.dry` has hands 0) is not refused for the hands of the
    /// steps it leaves out, neither at its start nor while it runs. The body gate still holds.
    #[test]
    fn an_act_that_needs_no_hands_is_not_refused_for_them() {
        let whole = human_facts().with_entity(
            EntityId::Item(ItemId(1)),
            entity(EntityKind::Thing, &["grabbable"]),
        );
        let mut hurt = whole.clone();
        hurt.body.hurt_hands = true;
        let mut handless = whole.clone();
        handless.body.slots = slots(SlotUse::Lost, SlotUse::Lost);
        for now in [&hurt, &handless] {
            assert_eq!(alone("bask", now, None), None);
            assert_eq!(alone("bask", &whole, Some(now)), None);
            assert!(
                alone("till", now, None).is_some(),
                "work of the hands is still refused"
            );
        }
        let mut asleep = whole.clone();
        asleep.body.asleep = true;
        assert_eq!(
            alone("bask", &asleep, None),
            Some((RefuseReason::BodyDown, false))
        );
    }

    /// s11 8.6: heating is broken off when the fire of the place goes out. A flint or a burning
    /// thing at hand is no fire of the place.
    #[test]
    fn a_heating_judged_by_its_family_stops_when_the_fire_goes_out() {
        let mut burning = human_facts()
            .with_entity(
                EntityId::Item(ItemId(1)),
                entity(EntityKind::Thing, &["grabbable", "container"]),
            )
            .with_entity(
                EntityId::Item(ItemId(2)),
                entity(EntityKind::Thing, &["grabbable", "fire_starter"]),
            );
        let out = burning.clone();
        burning.place.props = vec![PropKey::new("fire").unwrap()];
        assert_eq!(alone("simmer", &burning, None), None);
        assert_eq!(alone("simmer", &burning, Some(&burning)), None);
        let no_fire = Some((RefuseReason::PlaceNoFire, false));
        assert_eq!(alone("simmer", &burning, Some(&out)), no_fire);
        assert_eq!(alone("simmer", &out, None), no_fire);
        // Nor is a burning thing at hand, though 'place_has' would count it (DECISIONS 43).
        let torch = out.clone().with_entity(
            EntityId::Item(ItemId(3)),
            entity(EntityKind::Thing, &["grabbable", "burning", "heat_source"]),
        );
        assert_eq!(alone("simmer", &torch, None), no_fire);
        assert_eq!(alone("simmer", &burning, Some(&torch)), no_fire);
        // Work that heats nothing asks for no fire.
        assert_eq!(alone("till", &out, None), None);
    }
}
