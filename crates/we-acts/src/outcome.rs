//! Outcome (s11 3.9, 8.1): degree to typed effects and a feeling. Every declared effect of a primitive
//! becomes a typed effect (fixes PY-BUG-1); rules are consulted for every primitive that acts on a
//! patient or material (fixes PY-BUG-2).

use crate::catalog::ActsCatalog;
use crate::cost::step_seconds;
use crate::judge::ActRuling;
use crate::plan::{Facts, Plan, Step};
use crate::prim::{AtTarget, BodyNeed, EffectSpec, Prim, PrimGroup, Risk, SignalKind};
use crate::trace::{channel_of, life_of, TraceEnv};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::actions::EntityId;
use we_contracts::acts::RoleFill;
use we_contracts::effect::{Effect, Location, Signature, ThingSpec, TraceKind, WoundSpec};
use we_contracts::items::ItemAt;
use we_contracts::keys::{ActorId, PlaceId, SpecKey, StateKey, TraceKey};
use we_contracts::scales::{
    Channel, DoorState, EntityKind, Feel, GestureKind, ItemKind, ItemState, Manner, PersonSlot,
    PlaceSlot, Posture, Role, WoundKind,
};
use we_core::scale::{BodyPart, Degree, SkillId};
use we_core::time::Span;

/// Key of a thing made by an act: roll number and step index ("acts:<n>:<k>" in Python). The items
/// crate allocates the real id.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MadeKey {
    pub n: u64,
    pub k: u32,
}

crate::prim::closed!(
    /// Outcome-level wound kinds.
    ActWound { Cut => "cut", Burn => "burn", Strain => "strain", Bruise => "bruise", Choke => "choke" });
crate::prim::closed!(
    /// Where a mishap hurts.
    WoundSite { Hand => "hand", Body => "body", Leg => "leg" });
crate::prim::closed!(
    /// How bad a mishap is.
    Severity { Minor => "minor", Moderate => "moderate" });
crate::prim::closed!(
    /// Process control asked by keep_doing / stop.
    ProcessAsk { Keep => "keep", Stop => "stop" });

/// What an actor learns about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowRef {
    Entity(EntityId),
    Topic(String),
}

/// Where a moved entity ends up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveTo {
    /// Travels with the actor (carried).
    WithActor(ActorId),
    /// At, in or on another entity (a place, a container, a person).
    At(EntityId),
}

/// A typed effect of the act pipeline (s11 8.1). The world routes each variant to its owner; 'lower'
/// gives the contract effects for the variants the contract already has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActEffect {
    StateChange {
        entity: EntityId,
        from: Option<StateKey>,
        to: StateKey,
    },
    Made {
        key: MadeKey,
        kind: SpecKey,
        from: Vec<EntityId>,
        by: ActorId,
        at: Option<PlaceId>,
    },
    /// 'life' None = permanent. 'kind' is the coarse class (default lifetime); 'channel' the sense that finds
    /// the trace, from the family's trace table (a core trace: 'channel_of(kind)'); 'key' the exact trace key
    /// (a family key such as "lock_scratches"; a core trace: 'TraceKey::from(kind)').
    Trace {
        place: Option<PlaceId>,
        kind: TraceKind,
        key: TraceKey,
        channel: Channel,
        by: ActorId,
        life: Option<Span>,
    },
    /// 'who' is the wounded body, 'by' the actor whose act caused it (the same for a mishap to
    /// oneself; the patient's body when the tool slips into a living patient).
    Wound {
        who: ActorId,
        by: ActorId,
        n: u64,
        kind: ActWound,
        site: WoundSite,
        severity: Severity,
    },
    Hold {
        who: ActorId,
        entity: EntityId,
    },
    Drop {
        who: ActorId,
        entity: EntityId,
        at: Option<EntityId>,
    },
    /// \[NEW\] The thing 'by' threw came to the body of 'who' with this degree. What it does there is worked out
    /// by the body ('we_body::injury::thrown_hit'), so 'lower' leaves it out.
    Hit {
        who: ActorId,
        by: ActorId,
        thing: EntityId,
        n: u64,
        degree: Degree,
    },
    MoveEntity {
        entity: EntityId,
        to: MoveTo,
    },
    MoveSelf {
        who: ActorId,
        to: EntityId,
        from: Option<EntityId>,
    },
    Posture {
        who: ActorId,
        to: Option<Posture>,
    },
    /// A body need is served for 'seconds' (the body crate turns it into reserves).
    Need {
        who: ActorId,
        need: BodyNeed,
        seconds: f64,
        source: Option<EntityId>,
    },
    Signal {
        from: ActorId,
        kind: SignalKind,
        to: Option<EntityId>,
        topic: Option<String>,
        manner: Option<Manner>,
    },
    Learn {
        who: ActorId,
        about: KnowRef,
    },
    Practice {
        who: ActorId,
        topic: Option<String>,
        seconds: f64,
    },
    /// The thing belongs to 'to' from now on. Ownership only: handing it over is a 'MoveEntity', which a
    /// producer that also hands the thing over adds itself.
    OwnerChange {
        entity: EntityId,
        to: EntityId,
    },
    Obligation {
        from: ActorId,
        to: Option<EntityId>,
        topic: Option<String>,
    },
    Found {
        who: ActorId,
        entity: Option<EntityId>,
        place: Option<PlaceId>,
    },
    Wait {
        who: ActorId,
        seconds: f64,
    },
    ProcessControl {
        who: ActorId,
        ask: ProcessAsk,
    },
    /// A skill was used (growth happens in the mind crate).
    SkillUsed {
        who: ActorId,
        skill: SkillId,
    },
    /// Time charged to the actor's clock.
    Time {
        who: ActorId,
        seconds: f64,
    },
}

/// Result of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActResult {
    /// Degree >= 1.
    pub done: bool,
    pub feel: Feel,
    /// Critical when no roll.
    pub degree: Degree,
    pub effects: Vec<ActEffect>,
    pub seconds: f64,
}

/// Wound of a risk; None for a spill (\[NEW\]: a spill leaves a stain, not a bruise).
pub fn wound_of_risk(risk: Risk) -> Option<ActWound> {
    Some(match risk {
        Risk::Cut => ActWound::Cut,
        Risk::Burn => ActWound::Burn,
        Risk::Strain => ActWound::Strain,
        Risk::Hurt | Risk::Fall => ActWound::Bruise,
        Risk::Choke => ActWound::Choke,
        Risk::Spill => return None,
    })
}

/// Feeling of a degree (FEEL_OF).
pub fn feel_of(degree: Degree) -> Feel {
    match degree.value() {
        2 | 3 => Feel::Done,
        1 => Feel::DoneSlow,
        -1 => Feel::Partial,
        -2 => Feel::Spoiled,
        _ => Feel::Hurt,
    }
}

/// Is there a wound of the actor's own body among the effects? Only that is felt as `Hurt` (s11 3.9).
pub(crate) fn wounds_self(effects: &[ActEffect], actor: ActorId) -> bool {
    effects
        .iter()
        .any(|e| matches!(e, ActEffect::Wound { who, .. } if *who == actor))
}

/// What 'outcome' needs besides the plan.
#[derive(Copy, Clone, Debug)]
pub struct OutcomeCtx<'a> {
    pub cat: &'a ActsCatalog,
    pub actor: ActorId,
    pub facts: &'a Facts,
    /// Roles the judge filled (auto-found tools).
    pub ruling: Option<&'a ActRuling>,
    pub place: Option<PlaceId>,
    /// Roll number (key of made things and wounds).
    pub n: u64,
}

fn state_key(s: &str) -> Option<StateKey> {
    StateKey::new(s).ok()
}

fn trace(ctx: &OutcomeCtx<'_>, kind: TraceKind) -> ActEffect {
    let p = &ctx.facts.place;
    let env = TraceEnv {
        indoors: p.indoors,
        rain: p.rain,
        wind: p.wind,
    };
    ActEffect::Trace {
        place: ctx.place,
        kind,
        key: TraceKey::from(kind),
        channel: channel_of(kind),
        by: ctx.actor,
        life: Some(life_of(kind, env)),
    }
}

/// How many times its own base time a step that serves a body need lasts in an act of 'seconds': a family may make
/// the act longer than its steps (a night's sleep, 8 h on a step of 10 min), and the rest of the time is the need's.
fn need_stretch(ctx: &OutcomeCtx<'_>, plan: &Plan, seconds: f64) -> f64 {
    let (mut need, mut other) = (0.0, 0.0);
    for s in &plan.steps {
        let serves = ctx
            .cat
            .prim(s.prim)
            .effects
            .iter()
            .any(|e| matches!(e, EffectSpec::Need(_)));
        *(if serves { &mut need } else { &mut other }) += step_seconds(ctx.cat, s, ctx.facts);
    }
    if need > 0.0 {
        (seconds - other).max(0.0) / need
    } else {
        1.0
    }
}

/// 'stretch': see 'need_stretch'. 'degree' is that of the whole act.
fn step_effects(
    ctx: &OutcomeCtx<'_>,
    step: &Step,
    k: usize,
    stretch: f64,
    degree: Degree,
    out: &mut Vec<ActEffect>,
) {
    let def = ctx.cat.prim(step.prim);
    let who = ctx.actor;
    let key = MadeKey {
        n: ctx.n,
        k: k as u32,
    };
    let bound = |r: Role| -> Option<EntityId> {
        step.entity(r).cloned().or_else(|| {
            if def.roles.contains(&r) {
                ctx.ruling.and_then(|g| g.bind.get(&r).cloned())
            } else {
                None
            }
        })
    };
    let tool_props = bound(Role::Instrument)
        .and_then(|id| ctx.facts.entity(&id).map(|e| e.props.clone()))
        .unwrap_or_default();
    let secs = step_seconds(ctx.cat, step, ctx.facts);
    let mut made_done = false;
    let mut ruled: Vec<EntityId> = Vec::new();
    // The rule of this primitive for an entity: state change and product.
    let apply_rule = |id: &EntityId,
                      default_to: Option<&StateKey>,
                      out: &mut Vec<ActEffect>,
                      made_done: &mut bool| {
        let Some(e) = ctx.facts.entity(id) else {
            return;
        };
        let rule = ctx
            .cat
            .rule_for(step.prim, &e.props, e.state.as_ref(), &tool_props);
        // A declared state without a rule is the default for things, substances and places; on a living
        // target it is left to the family that owns the class (a strike on a person is a fight move).
        let living = matches!(
            e.kind,
            EntityKind::Person | EntityKind::Beast | EntityKind::Myself
        );
        let to = rule
            .as_ref()
            .and_then(|r| r.to.clone())
            .or_else(|| default_to.filter(|_| !living).cloned());
        if let Some(to) = to {
            // Worn is on whoever has the thing (the s11 row of 'wear' has only the worn state), so the actor
            // takes it first: off the ground, or from the other who has it (DECISIONS.md 28). Also when he
            // holds it now, where the taking changes nothing: the effects of a long act are applied at its end,
            // and somebody may have taken the thing from him or he may have laid it down by then.
            if step.prim == Prim::Wear {
                out.push(ActEffect::Hold {
                    who,
                    entity: id.clone(),
                });
            }
            out.push(ActEffect::StateChange {
                entity: id.clone(),
                from: e.state.clone(),
                to,
            });
        }
        if let Some(kind) = rule.and_then(|r| r.made) {
            out.push(ActEffect::Made {
                key,
                kind,
                from: vec![id.clone()],
                by: who,
                at: ctx.place,
            });
            *made_done = true;
        }
    };
    for spec in &def.effects {
        match spec {
            EffectSpec::State(r, default_to) => {
                if let Some(id) = step.entity(*r) {
                    apply_rule(id, Some(default_to), out, &mut made_done);
                    ruled.push(id.clone());
                }
            }
            EffectSpec::Made(kind) => {
                // Rules refine the product first (PY-BUG-2); the declared kind is the default.
                for r in [Role::Patient, Role::Material] {
                    if let Some(id) = step.entity(r) {
                        if !ruled.contains(id) {
                            apply_rule(id, None, out, &mut made_done);
                            ruled.push(id.clone());
                        }
                    }
                }
                if !made_done {
                    let mut from: Vec<EntityId> = [Role::Material, Role::Patient]
                        .iter()
                        .filter_map(|r| step.entity(*r).cloned())
                        .collect();
                    from.sort();
                    from.dedup();
                    out.push(ActEffect::Made {
                        key,
                        kind: kind.clone(),
                        from,
                        by: who,
                        at: ctx.place,
                    });
                    made_done = true;
                }
            }
            EffectSpec::Trace(kind) => out.push(trace(ctx, *kind)),
            EffectSpec::Hold(r) => {
                if let Some(id) = step.entity(*r) {
                    out.push(ActEffect::Hold {
                        who,
                        entity: id.clone(),
                    });
                }
            }
            EffectSpec::Drop(r) => {
                if let Some(id) = step.entity(*r) {
                    out.push(ActEffect::Drop {
                        who,
                        entity: id.clone(),
                        at: step.entity(Role::Destination).cloned(),
                    });
                }
            }
            EffectSpec::At(r, target) => {
                if let Some(id) = step.entity(*r) {
                    let to = match target {
                        AtTarget::Actor => Some(MoveTo::WithActor(who)),
                        AtTarget::Role(t) => step.entity(*t).cloned().map(MoveTo::At),
                    };
                    match to {
                        // Thrown at somebody: it strikes him and lies on the ground, not in his hand.
                        Some(MoveTo::At(EntityId::Actor(at))) if step.prim == Prim::Throw => {
                            out.push(ActEffect::Drop {
                                who,
                                entity: id.clone(),
                                at: None,
                            });
                            out.push(ActEffect::Hit {
                                who: at,
                                by: who,
                                thing: id.clone(),
                                n: ctx.n,
                                degree,
                            });
                        }
                        Some(to) => out.push(ActEffect::MoveEntity {
                            entity: id.clone(),
                            to,
                        }),
                        // Nowhere named: it lies where the actor stands.
                        None if matches!(step.prim, Prim::Throw | Prim::Place) => {
                            out.push(ActEffect::Drop {
                                who,
                                entity: id.clone(),
                                at: None,
                            })
                        }
                        None => {}
                    }
                }
            }
            EffectSpec::PlaceActor | EffectSpec::Signal(_) => {
                out.extend(go_or_show(who, spec, step))
            }
            EffectSpec::Posture => {
                // [NEW] the manner text may name the posture ("sit", "lie_down", "stand"...).
                out.push(ActEffect::Posture {
                    who,
                    to: step.text(Role::Manner).and_then(Posture::from_key),
                });
            }
            EffectSpec::Need(n) => out.push(ActEffect::Need {
                who,
                need: *n,
                seconds: secs * stretch,
                source: step.entity(Role::Patient).cloned(),
            }),
            EffectSpec::Known(r) => {
                let about = match step.roles.get(r) {
                    Some(we_contracts::acts::RoleFill::Entity(e)) => {
                        Some(KnowRef::Entity(e.clone()))
                    }
                    Some(we_contracts::acts::RoleFill::Text(t)) => Some(KnowRef::Topic(t.clone())),
                    None => None,
                };
                if let Some(about) = about {
                    out.push(ActEffect::Learn { who, about });
                }
            }
            EffectSpec::Skill(r) => out.push(ActEffect::Practice {
                who,
                topic: step.text(*r).map(str::to_string),
                seconds: secs,
            }),
            EffectSpec::Owner(r, to) => {
                if let (Some(id), Some(to)) = (step.entity(*r), step.entity(*to)) {
                    // Handed over by the actor. 'exchange' is the giving side of a trade (sell, barter): the
                    // thing becomes the other's, whoever owned it (s13 6.3.3: owner = buyer). A plain hand-over
                    // passes it only when it was the actor's to give, his own or nobody's (s13 6.3.7: giving
                    // someone else's thing keeps the owner). The core does not know the class: one where the
                    // actor is the buyer (buy) has to turn both effects round in its family hook, and one that
                    // never passes ownership (hand over, lend, return) drops the 'OwnerChange' there. For the
                    // same reason the family that has the class tags the sale of someone else's thing as the
                    // theft it is (s13 6.2 sell), not the judge of the core. A class that only agrees on
                    // something (negotiate) must have no 'exchange' step at all.
                    out.push(ActEffect::MoveEntity {
                        entity: id.clone(),
                        to: MoveTo::At(to.clone()),
                    });
                    let own = ctx
                        .facts
                        .entity(id)
                        .is_some_and(|e| e.mine || e.owner.is_none());
                    if own || step.prim == Prim::Exchange {
                        out.push(ActEffect::OwnerChange {
                            entity: id.clone(),
                            to: to.clone(),
                        });
                    }
                }
            }
            EffectSpec::Obligation => out.push(ActEffect::Obligation {
                from: who,
                to: step.entity(Role::Recipient).cloned(),
                topic: step.text(Role::Topic).map(str::to_string),
            }),
            EffectSpec::Found => out.push(ActEffect::Found {
                who,
                entity: step.entity(Role::Patient).cloned(),
                place: ctx.place,
            }),
            EffectSpec::Time => out.push(ActEffect::Wait {
                who,
                seconds: step.amount().unwrap_or(secs),
            }),
            EffectSpec::Process => out.push(ActEffect::ProcessControl {
                who,
                ask: if step.prim == Prim::Stop {
                    ProcessAsk::Stop
                } else {
                    ProcessAsk::Keep
                },
            }),
        }
    }
    // PY-BUG-2: a primitive without a state or made effect still transforms its patient by rule
    // (harvest sets "picked" and yields produce).
    for r in [Role::Patient, Role::Material] {
        if let Some(id) = step.entity(r) {
            if !ruled.contains(id) && ctx.cat.rules().iter().any(|row| row.prim == step.prim) {
                apply_rule(id, None, out, &mut made_done);
                ruled.push(id.clone());
            }
        }
    }
    if let Some(kind) = def.trace {
        out.push(trace(ctx, kind));
    }
}

/// The way of a step to its destination, or what its actor shows or says by it.
fn go_or_show(who: ActorId, spec: &EffectSpec, step: &Step) -> Option<ActEffect> {
    match spec {
        EffectSpec::PlaceActor => Some(ActEffect::MoveSelf {
            who,
            to: step.entity(Role::Destination)?.clone(),
            from: step.entity(Role::Source).cloned(),
        }),
        EffectSpec::Signal(kind) => Some(ActEffect::Signal {
            from: who,
            kind: *kind,
            to: step
                .entity(Role::Recipient)
                .or_else(|| step.entity(Role::Patient))
                .cloned(),
            topic: step.text(Role::Topic).map(str::to_string),
            manner: step.manner(),
        }),
        _ => None,
    }
}

/// \[NEW\] The core's part of an act whose outcome its family makes ('ActFamily::owns_outcome'): he goes where the
/// plan leads and is seen or heard to do it. What becomes of things and bodies is the family's alone to say.
/// The feel is `Hurt` only by a wound of his own, and that the family brings.
pub fn outcome_around(
    ctx: &OutcomeCtx<'_>,
    plan: &Plan,
    degree: Option<Degree>,
    seconds: f64,
) -> ActResult {
    let degree = degree.unwrap_or(Degree::Critical);
    let done = degree.value() >= 1;
    let mut effects = Vec::new();
    if done {
        for step in &plan.steps {
            let specs = &ctx.cat.prim(step.prim).effects;
            effects.extend(
                specs
                    .iter()
                    .filter_map(|spec| go_or_show(ctx.actor, spec, step)),
            );
        }
    }
    ActResult {
        done,
        feel: match feel_of(degree) {
            Feel::Hurt => Feel::Spoiled,
            feel => feel,
        },
        degree,
        effects,
        seconds,
    }
}

/// The work is over and nobody said where to put the tool: the worker keeps his own, and lays back one that is not his.
fn keeps_tool(ctx: &OutcomeCtx<'_>, plan: &Plan, step: &Step) -> bool {
    let tool = match plan.frame.roles.get(&Role::Instrument) {
        Some(RoleFill::Entity(e)) => Some(e),
        _ => ctx.ruling.and_then(|r| r.bind.get(&Role::Instrument)),
    };
    step.prim == Prim::Release
        && step.entity(Role::Destination).is_none()
        && tool.is_some()
        && step.entity(Role::Patient) == tool
        && tool
            .and_then(|t| ctx.facts.entity(t))
            .is_some_and(|e| e.mine || e.held)
}

/// The outcome of a plan at a degree (s11 3.9). 'degree' None = no roll = full success.
pub fn outcome(
    ctx: &OutcomeCtx<'_>,
    plan: &Plan,
    degree: Option<Degree>,
    seconds: f64,
) -> ActResult {
    let degree = degree.unwrap_or(Degree::Critical);
    let d = degree.value();
    let mut effects = Vec::new();
    if d >= 1 {
        let stretch = need_stretch(ctx, plan, seconds);
        for (k, step) in plan.steps.iter().enumerate() {
            if keeps_tool(ctx, plan, step) {
                continue;
            }
            step_effects(ctx, step, k, stretch, degree, &mut effects);
        }
    } else if d <= -2 {
        if let Some(last) = plan.steps.last() {
            let def = ctx.cat.prim(last.prim);
            let spoil = |effects: &mut Vec<ActEffect>| {
                if let Some(p) = last.entity(Role::Patient) {
                    if let Some(e) = ctx.facts.entity(p) {
                        if matches!(e.kind, EntityKind::Thing | EntityKind::Substance)
                            && def.has_state_effect()
                        {
                            if let Some(to) = state_key("spoiled") {
                                effects.push(ActEffect::StateChange {
                                    entity: p.clone(),
                                    from: e.state.clone(),
                                    to,
                                });
                            }
                        }
                    }
                }
            };
            match def.risk {
                Some(risk) if d <= -3 => match wound_of_risk(risk) {
                    Some(kind) => {
                        let severity = if d == -3 {
                            Severity::Minor
                        } else {
                            Severity::Moderate
                        };
                        let (who, site) = match living_patient(ctx, last, def.group, risk) {
                            Some(victim) => (victim, WoundSite::Body),
                            None if risk == Risk::Fall => (ctx.actor, WoundSite::Leg),
                            None => (
                                ctx.actor,
                                if matches!(def.group, PrimGroup::Matter | PrimGroup::Thing) {
                                    WoundSite::Hand
                                } else {
                                    WoundSite::Body
                                },
                            ),
                        };
                        effects.push(ActEffect::Wound {
                            who,
                            by: ctx.actor,
                            n: ctx.n,
                            kind,
                            site,
                            severity,
                        });
                    }
                    // [NEW] a spill: the thing is spoiled and a stain is left.
                    None => {
                        spoil(&mut effects);
                        effects.push(trace(ctx, TraceKind::Stain));
                    }
                },
                _ => spoil(&mut effects),
            }
        }
    }
    let mut feel = feel_of(degree);
    let has_state = effects
        .iter()
        .any(|e| matches!(e, ActEffect::StateChange { .. }));
    // `Hurt` is the actor's own body. A slip that wounded the patient is an act gone wrong: `Spoiled`.
    let is_hurt = wounds_self(&effects, ctx.actor);
    if d == -2 && !has_state {
        feel = Feel::Partial;
    }
    if d <= -3 && !is_hurt {
        feel = if effects.is_empty() {
            Feel::Partial
        } else {
            Feel::Spoiled
        };
    }
    // A throw that goes wrong leaves the hand all the same, and strikes nobody.
    if d < 1 {
        for step in plan.steps.iter().filter(|s| s.prim == Prim::Throw) {
            if let Some(thing) = step.entity(Role::Patient) {
                let at = step
                    .entity(Role::Destination)
                    .filter(|to| matches!(to, EntityId::Place(_)))
                    .cloned();
                effects.push(ActEffect::Drop {
                    who: ctx.actor,
                    entity: thing.clone(),
                    at,
                });
            }
        }
    }
    ActResult {
        done: d >= 1,
        feel,
        degree,
        effects,
        seconds,
    }
}

/// \[NEW\] spec-acts ACTS-2 (DECISIONS 39): the body a mishap of the last step wounds when it is
/// not the actor's own. A cut or a burn of a matter primitive (cut, heat, ignite, extinguish,
/// assemble, dismantle) is done by the tool or the heat to the thing worked on, so when that
/// patient is a living body other than the actor (a person or a beast) the slip wounds the
/// patient. The tool only gets to a body within the actor's reach, and not every primitive asks for
/// that (assemble has no reach need), so a patient out of reach leaves the slip to the actor's own
/// hand. Strain, a fall, a blow and choking stay the actor's own (s11 3.9 'who=actor').
fn living_patient(
    ctx: &OutcomeCtx<'_>,
    step: &Step,
    group: PrimGroup,
    risk: Risk,
) -> Option<ActorId> {
    if group != PrimGroup::Matter || !matches!(risk, Risk::Cut | Risk::Burn) {
        return None;
    }
    let id = step.entity(Role::Patient)?;
    let e = ctx.facts.entity(id)?;
    let who = id.actor()?;
    (matches!(e.kind, EntityKind::Person | EntityKind::Beast)
        && (e.reach || e.held)
        && who != ctx.actor)
        .then_some(who)
}

/// Wound of the body schema for an outcome wound (Python life_acts._as_wound): cut -> cut, burn ->
/// burn, bruise and strain -> blunt, choke -> not a wound; hand -> right arm, body -> chest, \[NEW\] leg
/// (a fall) -> right leg; minor 1, moderate 2. The bleed rate is set by the injury subsystem.
pub fn body_wound(kind: ActWound, site: WoundSite, severity: Severity) -> Option<WoundSpec> {
    let k = match kind {
        ActWound::Cut => WoundKind::Cut,
        ActWound::Burn => WoundKind::Burn,
        ActWound::Bruise | ActWound::Strain => WoundKind::Blunt,
        ActWound::Choke => return None,
    };
    let part = match site {
        WoundSite::Hand => BodyPart::RightArm,
        WoundSite::Body => BodyPart::Chest,
        WoundSite::Leg => BodyPart::RightLeg,
    };
    let severity = match severity {
        Severity::Minor => 1,
        Severity::Moderate => 2,
    };
    Some(WoundSpec {
        id: None,
        part: Some(part),
        kind: k,
        severity,
        bleed_ml_min: 0.0,
        dirty_water: false,
    })
}

/// The closed item state of a state key: the keys of the contract scale and the rule keys that mean one
/// of them; None for the open keys.
pub fn item_state_of(to: &str) -> Option<ItemState> {
    match to {
        "apart" => Some(ItemState::Broken),
        "burning" => Some(ItemState::Lit),
        "dry" | "out" => Some(ItemState::Whole),
        key => ItemState::from_key(key),
    }
}

/// Whether a state key of an entity belongs to a closed contract scale ('ItemState', 'DoorState'); the
/// other keys (cut, cooked, shaped, spoiled, half...) are open and go to 'Effect::EntityState'.
fn closed_state(entity: &EntityId, key: &StateKey) -> bool {
    match entity {
        EntityId::Item(_) => item_state_of(key.as_str()).is_some(),
        EntityId::Door(_) => DoorState::from_key(key.as_str()).is_some(),
        _ => false,
    }
}

fn seconds_span(s: f64) -> Span {
    Span::from_seconds_f64(if s.is_finite() { s.max(0.0) } else { 0.0 }).unwrap_or(Span::MAX)
}

/// Lower typed effects to the contract effects the world already routes (ARCHITECTURE.md 8.3). Effects
/// with no contract counterpart yet (learning, needs, obligations, the hit of a thrown thing) are skipped here and stay available in
/// their typed form; see requests/we-acts.md.
///
/// Every step of a plan reads the facts from before the act, so a second change of one entity expects the
/// state the first one left, not the one in the facts.
///
/// The things made come last: an 'ItemMade' uses its inputs up, so what the act does to them is said before
/// it. Whether they are really used up is the caller's to decide: a staged material act makes its things by
/// its residue, the world leaves the 'ItemMade' out, and a thing that was mended and not used up must still
/// get its new state.
///
/// The 'Effect::Trace' rows describe traces 'ActsStore::commit' has already laid: they are not to be applied
/// a second time.
pub fn lower(effects: &[ActEffect], facts: &Facts) -> Vec<Effect> {
    let mut out = Vec::new();
    let here = facts.place.id;
    let mut left: BTreeMap<&EntityId, &StateKey> = BTreeMap::new();
    let mut made = Vec::new();
    for fx in effects {
        match fx {
            ActEffect::StateChange { entity, from, to } => {
                let from = left.insert(entity, to).or(from.as_ref());
                match (
                    entity,
                    item_state_of(to.as_str()),
                    DoorState::from_key(to.as_str()),
                ) {
                    (EntityId::Item(item), Some(st), _) => {
                        let from = from.and_then(|f| item_state_of(f.as_str()));
                        if from != Some(st) {
                            out.push(Effect::ItemState {
                                item: *item,
                                from,
                                to: st,
                            });
                        }
                    }
                    (EntityId::Door(door), _, Some(st)) => out.push(Effect::Door {
                        door: *door,
                        to: st,
                    }),
                    (EntityId::Place(place), ..) => out.push(Effect::PlaceState {
                        place: *place,
                        from: from.cloned(),
                        to: to.clone(),
                    }),
                    // An open key. A closed 'from' is a record of we-space, not of the open-state store.
                    _ => out.push(Effect::EntityState {
                        entity: entity.clone(),
                        from: from.filter(|f| !closed_state(entity, f)).cloned(),
                        to: to.clone(),
                    }),
                }
            }
            ActEffect::Made {
                kind, from, by, at, ..
            } => {
                let items: Vec<_> = from
                    .iter()
                    .filter_map(|e| {
                        if let EntityId::Item(i) = e {
                            Some(*i)
                        } else {
                            None
                        }
                    })
                    .collect();
                let mass: f64 = from
                    .iter()
                    .filter_map(|e| facts.entity(e).and_then(|f| f.mass_kg))
                    .sum();
                if let (Some(at), true) = (at.or(here), mass > 0.0) {
                    let item_kind = match kind.as_str() {
                        "produce" | "mixture" => ItemKind::Food,
                        "text" => ItemKind::Text,
                        _ => ItemKind::Misc,
                    };
                    made.push(Effect::ItemMade {
                        spec: ThingSpec {
                            spec: kind.clone(),
                            kind: item_kind,
                            mass_kg: mass,
                            from: items,
                            state: ItemState::Whole,
                        },
                        by: *by,
                        at,
                    });
                }
            }
            ActEffect::Trace {
                place: Some(place),
                kind,
                key,
                channel,
                by,
                life,
            } => out.push(Effect::Trace {
                place: *place,
                kind: *kind,
                key: key.clone(),
                channel: *channel,
                by: *by,
                life: life.unwrap_or(Span::MAX),
            }),
            ActEffect::Wound {
                who,
                by,
                n,
                kind,
                site,
                severity,
            } => {
                if let Some(mut wound) = body_wound(*kind, *site, *severity) {
                    // [NEW] s11 8.4: a hand mishap lands on the arm that does the work (the
                    // facts are the actor's, so only for a wound of the actor's own body).
                    if *site == WoundSite::Hand && who == by {
                        wound.part = Some(facts.working_arm(None));
                    }
                    // A fall hurts either leg, by the number of the act.
                    if *site == WoundSite::Leg && n % 2 == 1 {
                        wound.part = Some(BodyPart::LeftLeg);
                    }
                    out.push(Effect::Wound { who: *who, wound });
                }
            }
            ActEffect::Hold {
                who,
                entity: EntityId::Item(item),
            } => out.push(Effect::ItemMoved {
                item: *item,
                to: ItemAt::Person {
                    slot: PersonSlot::Hand,
                    holder: *who,
                },
            }),
            ActEffect::Drop {
                entity: EntityId::Item(item),
                at,
                ..
            } => match at {
                Some(EntityId::Place(p)) => out.push(Effect::ItemMoved {
                    item: *item,
                    to: ItemAt::Place {
                        slot: PlaceSlot::Place,
                        holder: *p,
                        pos: None,
                    },
                }),
                Some(EntityId::Actor(a)) => out.push(Effect::ItemMoved {
                    item: *item,
                    to: ItemAt::Person {
                        slot: PersonSlot::Hand,
                        holder: *a,
                    },
                }),
                Some(EntityId::Item(c)) => out.push(Effect::ItemMoved {
                    item: *item,
                    to: ItemAt::In { container: *c },
                }),
                _ => {
                    if let Some(p) = here {
                        out.push(Effect::ItemMoved {
                            item: *item,
                            to: ItemAt::Place {
                                slot: PlaceSlot::Place,
                                holder: p,
                                pos: None,
                            },
                        });
                    }
                }
            },
            ActEffect::MoveEntity {
                entity: EntityId::Item(item),
                to,
            } => match to {
                MoveTo::WithActor(a) | MoveTo::At(EntityId::Actor(a)) => {
                    out.push(Effect::ItemMoved {
                        item: *item,
                        to: ItemAt::Person {
                            slot: PersonSlot::Hand,
                            holder: *a,
                        },
                    })
                }
                MoveTo::At(EntityId::Place(p)) => out.push(Effect::ItemMoved {
                    item: *item,
                    to: ItemAt::Place {
                        slot: PlaceSlot::Place,
                        holder: *p,
                        pos: None,
                    },
                }),
                MoveTo::At(EntityId::Item(c)) => out.push(Effect::ItemMoved {
                    item: *item,
                    to: ItemAt::In { container: *c },
                }),
                _ => {}
            },
            ActEffect::MoveSelf {
                who,
                to: EntityId::Place(p),
                ..
            } => out.push(Effect::Move {
                who: *who,
                to: Location {
                    place: *p,
                    pos: None,
                },
            }),
            ActEffect::Posture { who, to: Some(to) } => {
                out.push(Effect::Posture { who: *who, to: *to })
            }
            ActEffect::Signal {
                from,
                kind: SignalKind::Gesture,
                to,
                topic,
                manner,
            } => {
                let gesture = topic.as_deref().and_then(GestureKind::from_key).unwrap_or(
                    if *manner == Some(Manner::Hard) {
                        GestureKind::Threaten
                    } else {
                        GestureKind::Point
                    },
                );
                out.push(Effect::Signal {
                    from: *from,
                    signature: Signature {
                        gesture,
                        to: to.as_ref().and_then(EntityId::actor),
                    },
                });
            }
            ActEffect::OwnerChange {
                entity: EntityId::Item(item),
                to: EntityId::Actor(a),
            } => out.push(Effect::ItemOwner {
                item: *item,
                to: Some(*a),
            }),
            ActEffect::SkillUsed {
                who: ActorId::Person(p),
                skill,
            } => out.push(Effect::Skill {
                who: *p,
                skill: *skill,
                mark: true,
            }),
            ActEffect::Time { who, seconds } => out.push(Effect::Time {
                who: *who,
                spent: seconds_span(*seconds),
            }),
            _ => {}
        }
    }
    out.append(&mut made);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{decompose, entity};
    use we_contracts::acts::{ActFrame, RoleFill};
    use we_contracts::keys::{ClassId, ItemId, PersonId};
    use we_contracts::scales::FrameSource;

    fn item(n: u64) -> EntityId {
        EntityId::Item(ItemId(n))
    }
    fn person(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }
    fn key(s: &str) -> StateKey {
        StateKey::new(s).unwrap()
    }
    fn change(e: EntityId, from: Option<&str>, to: &str) -> ActEffect {
        ActEffect::StateChange {
            entity: e,
            from: from.map(key),
            to: key(to),
        }
    }
    /// Facts with item 1 in the given state.
    fn with_state(state: Option<&str>) -> Facts {
        let mut e = entity(EntityKind::Thing, &[]);
        e.state = state.map(key);
        crate::plan::human_facts().with_entity(item(1), e)
    }

    #[test]
    fn every_key_of_the_closed_scales_is_closed() {
        for &s in ItemState::ALL {
            assert_eq!(item_state_of(s.key()), Some(s), "{}", s.key());
            assert!(closed_state(&item(1), &key(s.key())), "{}", s.key());
        }
        let door = EntityId::Door(we_contracts::keys::DoorId(4));
        for &s in DoorState::ALL {
            assert!(closed_state(&door, &key(s.key())), "{}", s.key());
            let low = lower(
                &[change(door.clone(), None, s.key())],
                &crate::plan::human_facts(),
            );
            assert_eq!(
                low,
                vec![Effect::Door {
                    door: we_contracts::keys::DoorId(4),
                    to: s
                }]
            );
        }
        // A loaded thing that is struck: "loaded" is a record of we-space, not an open key to expect.
        let low = lower(
            &[change(item(1), Some("loaded"), "struck")],
            &with_state(Some("loaded")),
        );
        assert_eq!(
            low,
            vec![Effect::EntityState {
                entity: item(1),
                from: None,
                to: key("struck")
            }]
        );
    }

    #[test]
    fn a_thing_handed_over_changes_owner_only_when_it_was_the_actors_to_give() {
        let cat = ActsCatalog::standard();
        let to = EntityId::Actor(person(2));
        // Person 1 hands person 2 a thing of the given owner.
        let given = |cls: &str, owner: Option<u64>| {
            let mut e = entity(EntityKind::Thing, &["grabbable"]);
            (e.held, e.mine) = (true, owner == Some(1));
            e.owner = owner.map(person);
            let facts = crate::plan::human_facts()
                .with_entity(item(1), e)
                .with_entity(to.clone(), entity(EntityKind::Person, &["alive"]));
            let roles = [(Role::Patient, item(1)), (Role::Recipient, to.clone())]
                .into_iter()
                .map(|(r, e)| (r, RoleFill::Entity(e)))
                .collect();
            let plan = decompose(
                &cat,
                &ActFrame {
                    cls: ClassId::new(cls).unwrap(),
                    lemma: None,
                    roles,
                    unbound: vec![],
                    source: FrameSource::Free,
                },
            )
            .unwrap();
            let ctx = OutcomeCtx {
                cat: &cat,
                actor: person(1),
                facts: &facts,
                ruling: None,
                place: None,
                n: 1,
            };
            lower(&outcome(&ctx, &plan, None, 1.0).effects, &facts)
        };
        let moved = Effect::ItemMoved {
            item: ItemId(1),
            to: ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: person(2),
            },
        };
        let passed = vec![
            moved.clone(),
            Effect::ItemOwner {
                item: ItemId(1),
                to: Some(person(2)),
            },
        ];
        for owner in [Some(1), None] {
            assert_eq!(given("transfer_possession", owner), passed, "{owner:?}");
        }
        // Someone else's thing passes from hand to hand; its owner stays.
        assert_eq!(given("transfer_possession", Some(3)), vec![moved]);
        // What is sold or bartered is the other's, whoever owned it.
        for owner in [Some(1), None, Some(3)] {
            assert_eq!(given("exchange", owner), passed, "{owner:?}");
        }
    }

    #[test]
    fn a_thing_not_in_the_hand_is_taken_before_it_is_put_on() {
        let cat = ActsCatalog::standard();
        let dressed = |held: bool| {
            let mut cloak = entity(EntityKind::Thing, &["grabbable", "wearable"]);
            (cloak.reach, cloak.held) = (true, held);
            let facts = crate::plan::human_facts().with_entity(item(1), cloak);
            let roles = [(Role::Patient, RoleFill::Entity(item(1)))]
                .into_iter()
                .collect();
            let plan = decompose(
                &cat,
                &ActFrame {
                    cls: ClassId::new("dress").unwrap(),
                    lemma: None,
                    roles,
                    unbound: vec![],
                    source: FrameSource::Free,
                },
            )
            .unwrap();
            // The judge allows both: within reach is as good as held.
            assert!(crate::judge::judge(&cat, &plan, &facts).ok, "held {held}");
            let ctx = OutcomeCtx {
                cat: &cat,
                actor: person(1),
                facts: &facts,
                ruling: None,
                place: None,
                n: 1,
            };
            lower(&outcome(&ctx, &plan, None, 1.0).effects, &facts)
        };
        let worn = Effect::EntityState {
            entity: item(1),
            from: None,
            to: key("worn"),
        };
        // DECISIONS.md 28: worn is on whoever has it, so the actor takes it into the hand first. Held at the
        // start as well: a long act applies this at its end, when another may have the thing.
        let taken = Effect::ItemMoved {
            item: ItemId(1),
            to: ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: person(1),
            },
        };
        for held in [true, false] {
            assert_eq!(
                dressed(held),
                vec![taken.clone(), worn.clone()],
                "held {held}"
            );
        }
    }

    /// The outcome of person 1 doing 'cls' to person 2 (in his reach or not) at a degree. The judge
    /// lets the act through.
    fn done_to_person_2(cls: &str, reach: bool, degree: Degree) -> ActResult {
        let cat = ActsCatalog::standard();
        let mut other = entity(EntityKind::Person, &["alive"]);
        other.reach = reach;
        let mut facts = crate::plan::human_facts().with_entity(EntityId::Actor(person(2)), other);
        facts.place.props = vec![we_contracts::keys::PropKey::new("fire").unwrap()];
        let roles = [(Role::Patient, RoleFill::Entity(EntityId::Actor(person(2))))]
            .into_iter()
            .collect();
        let plan = decompose(
            &cat,
            &ActFrame {
                cls: ClassId::new(cls).unwrap(),
                lemma: None,
                roles,
                unbound: vec![],
                source: FrameSource::Free,
            },
        )
        .unwrap();
        let ruling = crate::judge::judge(&cat, &plan, &facts);
        assert!(ruling.ok, "{cls} reach {reach}: {ruling:?}");
        outcome(
            &OutcomeCtx {
                cat: &cat,
                actor: person(1),
                facts: &facts,
                ruling: Some(&ruling),
                place: None,
                n: 1,
            },
            &plan,
            Some(degree),
            1.0,
        )
    }

    #[test]
    fn the_actor_feels_hurt_only_by_a_wound_of_his_own() {
        for degree in [Degree::Fumble, Degree::Impossible] {
            for cls in ["heat", "sew"] {
                let r = done_to_person_2(cls, true, degree);
                assert!(
                    matches!(&r.effects[..], [ActEffect::Wound { who, by, .. }] if *who == person(2) && *by == person(1)),
                    "{cls}: {:?}",
                    r.effects
                );
                assert_eq!(r.feel, Feel::Spoiled, "{cls} {degree:?}");
            }
        }
    }

    #[test]
    fn a_slip_does_not_wound_a_patient_out_of_reach() {
        // 'assemble' has no reach need, so the judge lets the sewing through at any distance.
        let r = done_to_person_2("sew", false, Degree::Fumble);
        assert_eq!(
            r.effects,
            vec![ActEffect::Wound {
                who: person(1),
                by: person(1),
                n: 1,
                kind: ActWound::Cut,
                site: WoundSite::Hand,
                severity: Severity::Minor
            }]
        );
        assert_eq!(r.feel, Feel::Hurt);
    }

    #[test]
    fn states_of_doors_and_places_lower_to_their_stores() {
        use we_contracts::effect::StoreOwner;
        let id = we_contracts::keys::DoorId(4);
        let door = EntityId::Door(id);
        let facts = crate::plan::human_facts();
        // Open and closed are the door's record; any other key is an open state.
        let low = lower(
            &[
                change(door.clone(), None, "open"),
                change(door.clone(), None, "closed"),
                change(door.clone(), None, "operated"),
            ],
            &facts,
        );
        assert_eq!(
            low,
            vec![
                Effect::Door {
                    door: id,
                    to: DoorState::Open
                },
                Effect::Door {
                    door: id,
                    to: DoorState::Closed
                },
                Effect::EntityState {
                    entity: door,
                    from: None,
                    to: key("operated")
                },
            ]
        );
        assert_eq!(
            low.iter().map(Effect::owner).collect::<Vec<_>>(),
            [StoreOwner::Space, StoreOwner::Space, StoreOwner::Acts]
        );
        // Both steps read the place before the act; the second expects what the first one left.
        let place = PlaceId(3);
        let room = EntityId::Place(place);
        let low = lower(
            &[
                change(room.clone(), Some("dirty"), "swept"),
                change(room, Some("dirty"), "wet"),
            ],
            &facts,
        );
        assert_eq!(
            low,
            vec![
                Effect::PlaceState {
                    place,
                    from: Some(key("dirty")),
                    to: key("swept")
                },
                Effect::PlaceState {
                    place,
                    from: Some(key("swept")),
                    to: key("wet")
                },
            ]
        );
        assert!(low.iter().all(|e| e.owner() == StoreOwner::Acts));
    }

    #[test]
    fn a_thing_is_changed_before_it_is_used_up() {
        // craft.repair on its staged path: the core steps attach and assemble, then the family's own "whole".
        let mut rope = entity(EntityKind::Thing, &[]);
        rope.mass_kg = Some(0.5);
        rope.state = Some(key("broken"));
        let facts = crate::plan::human_facts().with_entity(item(1), rope);
        let (by, at) = (person(1), PlaceId(9));
        let spec = SpecKey::new("thing").unwrap();
        let made = ActEffect::Made {
            key: MadeKey { n: 1, k: 1 },
            kind: spec.clone(),
            from: vec![item(1)],
            by,
            at: Some(at),
        };
        let low = lower(
            &[
                change(item(1), Some("broken"), "attached"),
                made,
                change(item(1), None, "whole"),
            ],
            &facts,
        );
        let thing = ThingSpec {
            spec,
            kind: ItemKind::Misc,
            mass_kg: 0.5,
            from: vec![ItemId(1)],
            state: ItemState::Whole,
        };
        // The mending stands with or without the last row, which the world leaves out for a staged act.
        assert_eq!(
            low,
            vec![
                Effect::EntityState {
                    entity: item(1),
                    from: None,
                    to: key("attached")
                },
                Effect::ItemState {
                    item: ItemId(1),
                    from: None,
                    to: ItemState::Whole
                },
                Effect::ItemMade {
                    spec: thing,
                    by,
                    at
                },
            ]
        );
    }

    #[test]
    fn a_trace_keeps_its_exact_key_and_channel() {
        // REQ-TRACEKEY: neither the key nor the sense is coarsened to that of the kind.
        let (place, kind, by) = (PlaceId(9), TraceKind::Debris, person(1));
        let trace = |key: &str, channel| ActEffect::Trace {
            place: Some(place),
            kind,
            key: TraceKey::new(key).unwrap(),
            channel,
            by,
            life: None,
        };
        let low = lower(
            &[
                trace("lock_scratches", Channel::Sight),
                trace("offal", Channel::Smell),
            ],
            &crate::plan::human_facts(),
        );
        let laid = |key: &str, channel| Effect::Trace {
            place,
            kind,
            key: TraceKey::new(key).unwrap(),
            channel,
            by,
            life: Span::MAX,
        };
        assert_eq!(
            low,
            vec![
                laid("lock_scratches", Channel::Sight),
                laid("offal", Channel::Smell)
            ]
        );
    }
}
