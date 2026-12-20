//! Public and threat views of events (s10 6.3 'public_view', 'raw_facts').

use crate::codes::Code;
use serde::{Deserialize, Serialize};
use we_contracts::actions::TargetRef;
use we_contracts::fight::FightEvent;
use we_contracts::scales::BodyPart;
use we_core::id::ActorId;

/// The numberless public view of an event (a perception filter for observers): engine data dropped.
pub fn public_view(e: &FightEvent) -> FightEvent {
    e.public()
}

/// Facts a body can feel or a mind can fear from an event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreatFacts {
    pub code: Code,
    pub actor: Option<ActorId>,
    pub target: Option<TargetRef>,
    pub part: Option<BodyPart>,
    /// Wound severity when known.
    pub severity: Option<u8>,
}

/// Threat facts of hit/miss/parried/dodged/wound/swept/into_water/under events; None otherwise.
pub fn raw_facts(e: &FightEvent) -> Option<ThreatFacts> {
    let code = Code::from_key(e.code.as_str())?;
    if !matches!(code, Code::Hit | Code::FreeStrike | Code::Miss | Code::Parried | Code::Dodged | Code::Wound | Code::Swept | Code::IntoWater | Code::Under) {
        return None;
    }
    let severity = e.data.get().get("severity").and_then(serde_json::Value::as_u64).and_then(|s| u8::try_from(s).ok());
    Some(ThreatFacts { code, actor: e.actor, target: e.target.clone(), part: e.part, severity })
}
