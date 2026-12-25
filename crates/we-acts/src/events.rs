//! Events of the act pipeline (s11 4). One enum; 'kind' is the stable record kind.

use crate::catalog::FamilyId;
use crate::outcome::{ActWound, MadeKey, Severity, WoundSite};
use serde::{Deserialize, Serialize};
use we_contracts::actions::EntityId;
use we_contracts::effect::{OffenceKind, TraceKind};
use we_contracts::keys::{ActorId, ClassId, PlaceId, ProcessId, SpecKey, StateKey, TraceKey};
use we_contracts::scales::{BearingKey, Channel, PerceptLevel, RefuseReason, Role};
use we_core::canon::CanonError;
use we_core::event::{Audience, Event, Scope};
use we_core::scale::{Degree, Difficulty, SkillId};
use we_core::time::{Instant, Span};

/// What happened in the pipeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActEvent {
    Attempted { actor: ActorId, class: ClassId, family: FamilyId, n: u64, skill: Option<SkillId>, difficulty: Difficulty, degree: Option<Degree>, seconds: f64, met: Option<f64> },
    Refused { actor: ActorId, class: ClassId, reason: RefuseReason, role: Option<Role>, attempt: bool },
    EntityStateChanged { entity: EntityId, from: Option<StateKey>, to: StateKey, by: ActorId },
    ThingMade { key: MadeKey, kind: SpecKey, from: Vec<EntityId>, by: ActorId, at: Option<PlaceId> },
    TraceLeft { place: PlaceId, kind: TraceKind, key: TraceKey, by: ActorId, life: Option<Span> },
    /// 'actor' acted, 'victim' is the wounded body (the actor itself for a mishap to oneself).
    WoundInflicted { actor: ActorId, victim: ActorId, kind: ActWound, site: WoundSite, severity: Severity },
    OffenceCommitted { kind: OffenceKind, actor: ActorId, victim: ActorId, witnesses: Vec<ActorId> },
    Noticed { observer: ActorId, actor: ActorId, channel: Channel, level: PerceptLevel, bearing: BearingKey },
    ProcessStarted { pid: ProcessId, actor: ActorId, family: FamilyId },
    ProcessAdvanced { pid: ProcessId, actor: ActorId, family: FamilyId, share: f64 },
    ProcessFinished { pid: ProcessId, actor: ActorId, family: FamilyId },
    ProcessInterrupted { pid: ProcessId, actor: ActorId, family: FamilyId },
    EnergySpent { actor: ActorId, met: f64, seconds: f64 },
}

/// Event kinds of this crate with their audience (we-core 6.2 'event::check_kinds').
pub const KIND_AUDIENCES: &[(&str, Audience)] = &[
    ("acts.attempted", Audience::Engine),
    ("acts.refused", Audience::Engine),
    ("acts.entity_state_changed", Audience::Engine),
    ("acts.thing_made", Audience::Engine),
    ("acts.trace_left", Audience::Engine),
    ("acts.wound_inflicted", Audience::Engine),
    ("acts.offence_committed", Audience::Engine),
    ("acts.noticed", Audience::Engine),
    ("acts.process_started", Audience::Engine),
    ("acts.process_advanced", Audience::Engine),
    ("acts.process_finished", Audience::Engine),
    ("acts.process_interrupted", Audience::Engine),
    ("acts.energy_spent", Audience::Engine),
];

impl ActEvent {
    /// Stable kind of the record row.
    pub fn kind(&self) -> &'static str {
        match self {
            ActEvent::Attempted { .. } => "acts.attempted",
            ActEvent::Refused { .. } => "acts.refused",
            ActEvent::EntityStateChanged { .. } => "acts.entity_state_changed",
            ActEvent::ThingMade { .. } => "acts.thing_made",
            ActEvent::TraceLeft { .. } => "acts.trace_left",
            ActEvent::WoundInflicted { .. } => "acts.wound_inflicted",
            ActEvent::OffenceCommitted { .. } => "acts.offence_committed",
            ActEvent::Noticed { .. } => "acts.noticed",
            ActEvent::ProcessStarted { .. } => "acts.process_started",
            ActEvent::ProcessAdvanced { .. } => "acts.process_advanced",
            ActEvent::ProcessFinished { .. } => "acts.process_finished",
            ActEvent::ProcessInterrupted { .. } => "acts.process_interrupted",
            ActEvent::EnergySpent { .. } => "acts.energy_spent",
        }
    }
    /// The acting (or observed) actor of the event.
    pub fn actor(&self) -> Option<ActorId> {
        match self {
            ActEvent::Attempted { actor, .. }
            | ActEvent::Refused { actor, .. }
            | ActEvent::WoundInflicted { actor, .. }
            | ActEvent::OffenceCommitted { actor, .. }
            | ActEvent::Noticed { actor, .. }
            | ActEvent::ProcessStarted { actor, .. }
            | ActEvent::ProcessAdvanced { actor, .. }
            | ActEvent::ProcessFinished { actor, .. }
            | ActEvent::ProcessInterrupted { actor, .. }
            | ActEvent::EnergySpent { actor, .. } => Some(*actor),
            ActEvent::EntityStateChanged { by, .. } | ActEvent::ThingMade { by, .. } | ActEvent::TraceLeft { by, .. } => Some(*by),
        }
    }
    /// The envelope for the event record: the body is the canonical value of the variant's fields.
    pub fn envelope(&self, at: Instant, scope: Scope, place: Option<PlaceId>) -> Result<Event, CanonError> {
        let v = we_core::canon::to_value(self)?;
        // An externally tagged enum serializes as {"<variant>": {fields}}; the kind carries the variant.
        let body = match v {
            serde_json::Value::Object(m) if m.len() == 1 => m.into_iter().next().map(|(_, b)| b).unwrap_or(serde_json::Value::Null),
            other => other,
        };
        Ok(Event { at, scope, kind: self.kind().to_string(), audience: Audience::Engine, actor: self.actor(), place, cause: None, body })
    }
}
