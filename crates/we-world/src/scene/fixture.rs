//! Test fixture: a bare world, its living people, a lame leg and an open scene with a chosen cast and step.

use super::*;
use crate::config::EngineConfig;
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::SideId;
use we_core::id::WorldSeed;
use we_core::record::MemStore;

/// A bare world of `persons` people, its configuration changed by `f`.
pub(crate) fn bare(
    seed: u64,
    persons: u32,
    f: impl FnOnce(&mut EngineConfig),
) -> Engine<MemStore> {
    let mut s: GenesisSpec = serde_json::from_str("{}").unwrap();
    s.persons = persons;
    let mut cfg = EngineConfig::bare();
    f(&mut cfg);
    Engine::genesis(WorldSeed(seed), &s, cfg, MemStore::new()).unwrap()
}

/// The living people with a body, by id.
pub(crate) fn people(e: &Engine<MemStore>) -> Vec<PersonId> {
    e.st.people
        .iter()
        .filter(|(_, p)| p.core.alive && p.body.is_some())
        .map(|(p, _)| p)
        .collect()
}

/// A leg wound that carries nobody (severity 5) and does not bleed.
pub(crate) fn lame_leg(e: &mut Engine<MemStore>, who: PersonId) {
    let now = e.st.now;
    let body = e.st.people.get_mut(who).and_then(|x| x.body.as_mut());
    body.unwrap().wounds.push(we_body::types::Wound::new(
        we_core::id::WoundId(1),
        we_core::scale::BodyPart::LeftLeg,
        we_contracts::scales::WoundKind::Cut,
        5,
        0.0,
        now,
    ));
}

/// Opens a scene of the cast (with sides) where its first member is, in steps of 6 s.
pub(crate) fn open(
    e: &mut Engine<MemStore>,
    kind: SceneKind,
    cast: &[(PersonId, Option<u64>)],
) -> SceneId {
    open_with_step(e, kind, cast, 6)
}

/// `open` with steps of `step_s` seconds.
pub(crate) fn open_with_step(
    e: &mut Engine<MemStore>,
    kind: SceneKind,
    cast: &[(PersonId, Option<u64>)],
    step_s: i64,
) -> SceneId {
    let first = ActorId::Person(cast[0].0);
    let place = e.st.whereabouts.bound_for(first).unwrap();
    for (p, _) in cast {
        assert!(crate::engine::put(&mut e.st, ActorId::Person(*p), place));
    }
    let spec = SceneSpec {
        key: SceneKey::new(format!("t.{}", kind_code(&kind))).unwrap(),
        kind,
        place,
        start: e.st.now,
        step: Span::seconds(step_s),
        cast: cast
            .iter()
            .map(|(p, side)| CastRole {
                actor: ActorId::Person(*p),
                tier: CastTier::Lead,
                side: side.map(SideId),
                group: None,
                at_m: None,
                face_deg: None,
            })
            .collect(),
        ends: Vec::new(),
        max_moments: 20,
        beats: Vec::new(),
    };
    e.open_scene(spec).unwrap()
}
