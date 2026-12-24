//! Outcome (s11 3.9, 8.1): degree to typed effects and a feeling. Every declared effect of a primitive
//! becomes a typed effect (fixes PY-BUG-1); rules are consulted for every primitive that acts on a
//! patient or material (fixes PY-BUG-2).

use crate::catalog::ActsCatalog;
use crate::cost::step_seconds;
use crate::judge::ActRuling;
use crate::plan::{Facts, Plan, Step};
use crate::prim::{AtTarget, BodyNeed, EffectSpec, Prim, PrimGroup, Risk, SignalKind};
use crate::trace::{life_of, TraceEnv};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::EntityId;
use we_contracts::effect::{Effect, Location, Signature, ThingSpec, TraceKind, WoundSpec};
use we_contracts::items::ItemAt;
use we_contracts::keys::{ActorId, ItemId, PlaceId, SpecKey, StateKey, TraceKey};
use we_contracts::scales::{DoorState, EntityKind, Feel, GestureKind, ItemKind, ItemState, Manner, PersonSlot, PlaceSlot, Posture, Role, WoundKind};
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
    WoundSite { Hand => "hand", Body => "body" });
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
    StateChange { entity: EntityId, from: Option<StateKey>, to: StateKey },
    Made { key: MadeKey, kind: SpecKey, from: Vec<EntityId>, by: ActorId, at: Option<PlaceId> },
    /// 'life' None = permanent. 'kind' is the coarse class (lifetime, channel); 'key' the exact trace key
    /// (a family key such as "lock_scratches"; a core trace: 'TraceKey::from(kind)').
    Trace { place: Option<PlaceId>, kind: TraceKind, key: TraceKey, by: ActorId, life: Option<Span> },
    Wound { who: ActorId, n: u64, kind: ActWound, site: WoundSite, severity: Severity },
    Hold { who: ActorId, entity: EntityId },
    Drop { who: ActorId, entity: EntityId, at: Option<EntityId> },
    MoveEntity { entity: EntityId, to: MoveTo },
    MoveSelf { who: ActorId, to: EntityId, from: Option<EntityId> },
    Posture { who: ActorId, to: Option<Posture> },
    /// A body need is served for 'seconds' (the body crate turns it into reserves).
    Need { who: ActorId, need: BodyNeed, seconds: f64, source: Option<EntityId> },
    Signal { from: ActorId, kind: SignalKind, to: Option<EntityId>, topic: Option<String>, manner: Option<Manner> },
    Learn { who: ActorId, about: KnowRef },
    Practice { who: ActorId, topic: Option<String>, seconds: f64 },
    OwnerChange { entity: EntityId, to: EntityId },
    Obligation { from: ActorId, to: Option<EntityId>, topic: Option<String> },
    Found { who: ActorId, entity: Option<EntityId>, place: Option<PlaceId> },
    Wait { who: ActorId, seconds: f64 },
    ProcessControl { who: ActorId, ask: ProcessAsk },
    /// A skill was used (growth happens in the mind crate).
    SkillUsed { who: ActorId, skill: SkillId },
    /// Time charged to the actor's clock.
    Time { who: ActorId, seconds: f64 },
}


impl ActEffect {
    /// \[NEW\] The actor this effect names as its doer. Every effect of a core outcome is the acting
    /// actor's own (the core builds them from 'OutcomeCtx.actor'), so a family hook, which is not told
    /// the actor (requests/we-acts-material.md 10), can read it from the core effects. None for the
    /// effects that name only an entity.
    pub fn doer(&self) -> Option<ActorId> {
        match self {
            ActEffect::Time { who, .. }
            | ActEffect::Wait { who, .. }
            | ActEffect::Wound { who, .. }
            | ActEffect::Hold { who, .. }
            | ActEffect::Drop { who, .. }
            | ActEffect::MoveSelf { who, .. }
            | ActEffect::Posture { who, .. }
            | ActEffect::Need { who, .. }
            | ActEffect::Learn { who, .. }
            | ActEffect::Practice { who, .. }
            | ActEffect::Found { who, .. }
            | ActEffect::ProcessControl { who, .. }
            | ActEffect::SkillUsed { who, .. } => Some(*who),
            ActEffect::Signal { from, .. } | ActEffect::Obligation { from, .. } => Some(*from),
            ActEffect::Made { by, .. } | ActEffect::Trace { by, .. } => Some(*by),
            ActEffect::StateChange { .. } | ActEffect::MoveEntity { .. } | ActEffect::OwnerChange { .. } => None,
        }
    }

    /// \[NEW\] The store that consumes this effect, so the world can route the typed-only variants (those
    /// the contract Effect has no variant for, requests/we-acts.md 2) to their owner directly. Matches
    /// we_contracts::effect::Effect::owner for the variants that do lower.
    pub fn owner(&self) -> we_contracts::effect::StoreOwner {
        use we_contracts::effect::StoreOwner as O;
        match self {
            ActEffect::Wound { .. } | ActEffect::Posture { .. } | ActEffect::Need { .. } => O::Body,
            ActEffect::Practice { .. } | ActEffect::SkillUsed { .. } | ActEffect::Obligation { .. } => O::Mind,
            ActEffect::Signal { .. } | ActEffect::Learn { .. } | ActEffect::Found { .. } => O::Perception,
            ActEffect::Made { .. } | ActEffect::Hold { .. } | ActEffect::Drop { .. } | ActEffect::MoveEntity { .. } | ActEffect::MoveSelf { .. } | ActEffect::OwnerChange { .. } => O::Space,
            // The closed scales of items and doors are records of we-space; every other state key is open.
            ActEffect::StateChange { entity, to, .. } if closed_state(entity, to) => O::Space,
            ActEffect::StateChange { .. } => O::Acts,
            ActEffect::Trace { .. } | ActEffect::ProcessControl { .. } => O::Acts,
            ActEffect::Wait { .. } | ActEffect::Time { .. } => O::Clock,
        }
    }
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
    let p = ctx.facts.place();
    let env = TraceEnv { indoors: p.indoors, rain: p.rain, wind: p.wind };
    ActEffect::Trace { place: ctx.place, kind, key: TraceKey::from(kind), by: ctx.actor, life: Some(life_of(kind, env)) }
}

fn step_effects(ctx: &OutcomeCtx<'_>, step: &Step, k: usize, out: &mut Vec<ActEffect>) {
    let def = ctx.cat.prim(step.prim);
    let who = ctx.actor;
    let key = MadeKey { n: ctx.n, k: k as u32 };
    let bound = |r: Role| -> Option<EntityId> { step.entity(r).cloned().or_else(|| if def.roles.contains(&r) { ctx.ruling.and_then(|g| g.bind.get(&r).cloned()) } else { None }) };
    let tool_props = bound(Role::Instrument).and_then(|id| ctx.facts.entity(&id).map(|e| e.props.clone())).unwrap_or_default();
    let secs = step_seconds(ctx.cat, step, ctx.facts);
    let mut made_done = false;
    let mut ruled: Vec<EntityId> = Vec::new();
    // The rule of this primitive for an entity: state change and product.
    let apply_rule = |id: &EntityId, default_to: Option<&StateKey>, out: &mut Vec<ActEffect>, made_done: &mut bool| {
        let Some(e) = ctx.facts.entity(id) else { return };
        let rule = ctx.cat.rule_for(step.prim, &e.props, e.state.as_ref(), &tool_props);
        // A declared state without a rule is the default for things, substances and places; on a living
        // target it is left to the family that owns the class (a strike on a person is a fight move).
        let living = matches!(e.kind, EntityKind::Person | EntityKind::Beast | EntityKind::Myself);
        let to = rule.as_ref().and_then(|r| r.to.clone()).or_else(|| default_to.filter(|_| !living).cloned());
        if let Some(to) = to {
            out.push(ActEffect::StateChange { entity: id.clone(), from: e.state.clone(), to });
        }
        if let Some(kind) = rule.and_then(|r| r.made) {
            out.push(ActEffect::Made { key, kind, from: vec![id.clone()], by: who, at: ctx.place });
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
                    let mut from: Vec<EntityId> = [Role::Material, Role::Patient].iter().filter_map(|r| step.entity(*r).cloned()).collect();
                    from.sort();
                    from.dedup();
                    out.push(ActEffect::Made { key, kind: kind.clone(), from, by: who, at: ctx.place });
                    made_done = true;
                }
            }
            EffectSpec::Trace(kind) => out.push(trace(ctx, *kind)),
            EffectSpec::Hold(r) => {
                if let Some(id) = step.entity(*r) {
                    out.push(ActEffect::Hold { who, entity: id.clone() });
                }
            }
            EffectSpec::Drop(r) => {
                if let Some(id) = step.entity(*r) {
                    out.push(ActEffect::Drop { who, entity: id.clone(), at: step.entity(Role::Destination).cloned() });
                }
            }
            EffectSpec::At(r, target) => {
                if let Some(id) = step.entity(*r) {
                    let to = match target {
                        AtTarget::Actor => Some(MoveTo::WithActor(who)),
                        AtTarget::Role(t) => step.entity(*t).cloned().map(MoveTo::At),
                    };
                    if let Some(to) = to {
                        out.push(ActEffect::MoveEntity { entity: id.clone(), to });
                    }
                }
            }
            EffectSpec::PlaceActor => {
                if let Some(to) = step.entity(Role::Destination) {
                    out.push(ActEffect::MoveSelf { who, to: to.clone(), from: step.entity(Role::Source).cloned() });
                }
            }
            EffectSpec::Posture => {
                // [NEW] the manner text may name the posture ("sit", "lie_down", "stand"...).
                out.push(ActEffect::Posture { who, to: step.text(Role::Manner).and_then(Posture::from_key) });
            }
            EffectSpec::Need(n) => out.push(ActEffect::Need { who, need: *n, seconds: secs, source: step.entity(Role::Patient).cloned() }),
            EffectSpec::Signal(kind) => out.push(ActEffect::Signal {
                from: who,
                kind: *kind,
                to: step.entity(Role::Recipient).or_else(|| step.entity(Role::Patient)).cloned(),
                topic: step.text(Role::Topic).map(str::to_string),
                manner: step.manner(),
            }),
            EffectSpec::Known(r) => {
                let about = match step.roles.get(r) {
                    Some(we_contracts::acts::RoleFill::Entity(e)) => Some(KnowRef::Entity(e.clone())),
                    Some(we_contracts::acts::RoleFill::Text(t)) => Some(KnowRef::Topic(t.clone())),
                    None => None,
                };
                if let Some(about) = about {
                    out.push(ActEffect::Learn { who, about });
                }
            }
            EffectSpec::Skill(r) => out.push(ActEffect::Practice { who, topic: step.text(*r).map(str::to_string), seconds: secs }),
            EffectSpec::Owner(r, to) => {
                if let (Some(id), Some(to)) = (step.entity(*r), step.entity(*to)) {
                    out.push(ActEffect::OwnerChange { entity: id.clone(), to: to.clone() });
                }
            }
            EffectSpec::Obligation => out.push(ActEffect::Obligation { from: who, to: step.entity(Role::Recipient).cloned(), topic: step.text(Role::Topic).map(str::to_string) }),
            EffectSpec::Found => out.push(ActEffect::Found { who, entity: step.entity(Role::Patient).cloned(), place: ctx.place }),
            EffectSpec::Time => out.push(ActEffect::Wait { who, seconds: step.amount().unwrap_or(secs) }),
            EffectSpec::Process => out.push(ActEffect::ProcessControl { who, ask: if step.prim == Prim::Stop { ProcessAsk::Stop } else { ProcessAsk::Keep } }),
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

/// The outcome of a plan at a degree (s11 3.9). 'degree' None = no roll = full success.
pub fn outcome(ctx: &OutcomeCtx<'_>, plan: &Plan, degree: Option<Degree>, seconds: f64) -> ActResult {
    let degree = degree.unwrap_or(Degree::Critical);
    let d = degree.value();
    let mut effects = Vec::new();
    if d >= 1 {
        for (k, step) in plan.steps.iter().enumerate() {
            step_effects(ctx, step, k, &mut effects);
        }
    } else if d <= -2 {
        if let Some(last) = plan.steps.last() {
            let def = ctx.cat.prim(last.prim);
            let spoil = |effects: &mut Vec<ActEffect>| {
                if let Some(p) = last.entity(Role::Patient) {
                    if let Some(e) = ctx.facts.entity(p) {
                        if matches!(e.kind, EntityKind::Thing | EntityKind::Substance) && def.has_state_effect() {
                            if let Some(to) = state_key("spoiled") {
                                effects.push(ActEffect::StateChange { entity: p.clone(), from: e.state.clone(), to });
                            }
                        }
                    }
                }
            };
            match def.risk {
                Some(risk) if d <= -3 => match wound_of_risk(risk) {
                    Some(kind) => effects.push(ActEffect::Wound {
                        who: ctx.actor,
                        n: ctx.n,
                        kind,
                        site: if matches!(def.group, PrimGroup::Matter | PrimGroup::Thing) { WoundSite::Hand } else { WoundSite::Body },
                        severity: if d == -3 { Severity::Minor } else { Severity::Moderate },
                    }),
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
    let has_state = effects.iter().any(|e| matches!(e, ActEffect::StateChange { .. }));
    let has_wound = effects.iter().any(|e| matches!(e, ActEffect::Wound { .. }));
    if d == -2 && !has_state {
        feel = Feel::Partial;
    }
    if d <= -3 && !has_wound {
        feel = if effects.is_empty() { Feel::Partial } else { Feel::Spoiled };
    }
    ActResult { done: d >= 1, feel, degree, effects, seconds }
}

/// Wound of the body schema for an outcome wound (Python life_acts._as_wound): cut -> cut, burn ->
/// burn, bruise and strain -> blunt, choke -> not a wound; hand -> right arm, body -> chest; minor 1,
/// moderate 2. The bleed rate is set by the injury subsystem.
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
    };
    let severity = match severity {
        Severity::Minor => 1,
        Severity::Moderate => 2,
    };
    Some(WoundSpec { part: Some(part), kind: k, severity, bleed_ml_min: 0.0, dirty_water: false })
}

/// The closed item state of a state key; None for the open keys.
pub fn item_state_of(to: &str) -> Option<ItemState> {
    Some(match to {
        "broken" | "apart" | "spoiled" => ItemState::Broken,
        "wet" => ItemState::Wet,
        "burning" | "lit" => ItemState::Lit,
        "dry" | "out" | "whole" => ItemState::Whole,
        _ => return None,
    })
}

fn door_state_of(to: &str) -> Option<DoorState> {
    Some(match to {
        "open" => DoorState::Open,
        "closed" => DoorState::Closed,
        _ => return None,
    })
}

/// Whether a state key of an entity belongs to a closed contract scale ('ItemState', 'DoorState'); the
/// other keys (cut, cooked, shaped, half...) are open and go to 'Effect::EntityState'.
fn closed_state(entity: &EntityId, key: &StateKey) -> bool {
    match entity {
        EntityId::Item(_) => item_state_of(key.as_str()).is_some(),
        EntityId::Door(_) => door_state_of(key.as_str()).is_some(),
        _ => false,
    }
}

fn seconds_span(s: f64) -> Span {
    Span::from_seconds_f64(if s.is_finite() { s.max(0.0) } else { 0.0 }).unwrap_or(Span::MAX)
}

/// Lower typed effects to the contract effects the world already routes (ARCHITECTURE.md 8.3). Effects
/// with no contract counterpart yet (learning, needs, obligations) are skipped here and stay available in
/// their typed form; see requests/we-acts.md.
///
/// Every step of a plan reads the facts from before the act, so a second change of one entity expects the
/// state the first one left, not the one in the facts; a thing already used up by an 'ItemMade' of the
/// same act has no state left to change.
pub fn lower(effects: &[ActEffect], facts: &Facts) -> Vec<Effect> {
    let mut out = Vec::new();
    let here = facts.place().id;
    let mut left: BTreeMap<&EntityId, &StateKey> = BTreeMap::new();
    let mut used: BTreeSet<ItemId> = BTreeSet::new();
    for fx in effects {
        match fx {
            ActEffect::StateChange { entity: EntityId::Item(item), .. } if used.contains(item) => {}
            ActEffect::StateChange { entity, from, to } => {
                let from = left.insert(entity, to).or(from.as_ref());
                match (entity, item_state_of(to.as_str()), door_state_of(to.as_str())) {
                    (EntityId::Item(item), Some(st), _) => {
                        let from = from.and_then(|f| item_state_of(f.as_str()));
                        if from != Some(st) {
                            out.push(Effect::ItemState { item: *item, from, to: st });
                        }
                    }
                    (EntityId::Door(door), _, Some(st)) => out.push(Effect::Door { door: *door, to: st }),
                    (EntityId::Place(place), ..) => out.push(Effect::PlaceState { place: *place, from: from.cloned(), to: to.clone() }),
                    // An open key. A closed 'from' is a record of we-space, not of the open-state store.
                    _ => out.push(Effect::EntityState { entity: entity.clone(), from: from.filter(|f| !closed_state(entity, f)).cloned(), to: to.clone() }),
                }
            }
            ActEffect::Made { kind, from, by, at, .. } => {
                let items: Vec<_> = from.iter().filter_map(|e| if let EntityId::Item(i) = e { Some(*i) } else { None }).collect();
                let mass: f64 = from.iter().filter_map(|e| facts.entity(e).and_then(|f| f.mass_kg)).sum();
                if let (Some(at), true) = (at.or(here), mass > 0.0) {
                    used.extend(items.iter().copied());
                    let item_kind = match kind.as_str() {
                        "produce" | "mixture" => ItemKind::Food,
                        "text" => ItemKind::Text,
                        _ => ItemKind::Misc,
                    };
                    out.push(Effect::ItemMade { spec: ThingSpec { spec: kind.clone(), kind: item_kind, mass_kg: mass, from: items, state: ItemState::Whole }, by: *by, at });
                }
            }
            ActEffect::Trace { place: Some(place), kind, key, by, life } => out.push(Effect::Trace { place: *place, kind: *kind, key: key.clone(), by: *by, life: life.unwrap_or(Span::MAX) }),
            ActEffect::Wound { who, kind, site, severity, .. } => {
                if let Some(mut wound) = body_wound(*kind, *site, *severity) {
                    // [NEW] s11 8.4: a hand mishap lands on the arm that does the work.
                    if *site == WoundSite::Hand {
                        wound.part = Some(facts.working_arm(None));
                    }
                    out.push(Effect::Wound { who: *who, wound });
                }
            }
            ActEffect::Hold { who, entity: EntityId::Item(item) } => out.push(Effect::ItemMoved { item: *item, to: ItemAt::Person { slot: PersonSlot::Hand, holder: *who } }),
            ActEffect::Drop { entity: EntityId::Item(item), at, .. } => match at {
                Some(EntityId::Place(p)) => out.push(Effect::ItemMoved { item: *item, to: ItemAt::Place { slot: PlaceSlot::Place, holder: *p, pos: None } }),
                Some(EntityId::Actor(a)) => out.push(Effect::ItemMoved { item: *item, to: ItemAt::Person { slot: PersonSlot::Hand, holder: *a } }),
                _ => {
                    if let Some(p) = here {
                        out.push(Effect::ItemMoved { item: *item, to: ItemAt::Place { slot: PlaceSlot::Place, holder: p, pos: None } });
                    }
                }
            },
            ActEffect::MoveEntity { entity: EntityId::Item(item), to } => match to {
                MoveTo::WithActor(a) | MoveTo::At(EntityId::Actor(a)) => out.push(Effect::ItemMoved { item: *item, to: ItemAt::Person { slot: PersonSlot::Hand, holder: *a } }),
                MoveTo::At(EntityId::Place(p)) => out.push(Effect::ItemMoved { item: *item, to: ItemAt::Place { slot: PlaceSlot::Place, holder: *p, pos: None } }),
                _ => {}
            },
            ActEffect::MoveSelf { who, to: EntityId::Place(p), .. } => out.push(Effect::Move { who: *who, to: Location { place: *p, pos: None } }),
            ActEffect::Posture { who, to: Some(to) } => out.push(Effect::Posture { who: *who, to: *to }),
            ActEffect::Signal { from, kind: SignalKind::Gesture, to, topic, manner } => {
                let gesture = topic.as_deref().and_then(GestureKind::from_key).unwrap_or(if *manner == Some(Manner::Hard) { GestureKind::Threaten } else { GestureKind::Point });
                out.push(Effect::Signal { from: *from, signature: Signature { gesture, to: to.as_ref().and_then(EntityId::actor) } });
            }
            // Handed over: into the new owner's hand, and his by the item record.
            ActEffect::OwnerChange { entity: EntityId::Item(item), to: EntityId::Actor(a) } => {
                out.push(Effect::ItemMoved { item: *item, to: ItemAt::Person { slot: PersonSlot::Hand, holder: *a } });
                out.push(Effect::ItemOwner { item: *item, to: Some(*a) });
            }
            ActEffect::SkillUsed { who: ActorId::Person(p), skill } => out.push(Effect::Skill { who: *p, skill: *skill, mark: true }),
            ActEffect::Time { who, seconds } => out.push(Effect::Time { who: *who, spent: seconds_span(*seconds) }),
            _ => {}
        }
    }
    out
}
