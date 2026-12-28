//! Tests of how a person's own pain and wounds are banded in the observation.

use super::*;
use crate::config::EngineConfig;
use crate::control::ControlMode;
use we_body::types::Wound;
use we_contracts::body::OwnSign;
use we_contracts::scales::{WoundKind, WoundTier};
use we_core::id::{WorldSeed, WoundId};
use we_core::record::MemStore;
use we_core::scale::BodyPart;

/// A bare world with one attached person without wounds.
fn world() -> (Engine<MemStore>, PersonId, Session) {
    let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 1;
    let mut e =
        Engine::genesis(WorldSeed(91), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let s = e.sessions.get(&c).cloned().unwrap();
    body(&mut e, who).wounds.clear();
    (e, who, s)
}

fn body(e: &mut Engine<MemStore>, who: PersonId) -> &mut we_body::body::Body {
    e.st.people.get_mut(who).unwrap().body.as_mut().unwrap()
}

/// The pain band and the own signs of one view come from one rule (s06 3.16: below 1 none,
/// below 5 mild, below 7 moderate, else severe on the 0..10 scale), whether the pain is the
/// body's 0..100 or the scene's 0..1.
#[test]
fn pain_is_banded_by_the_body_rule() {
    let (mut e, who, mut s) = world();
    for (pain, want) in [
        (0.0, PainBand::None),
        (9.0, PainBand::None),
        (10.0, PainBand::Mild),
        (40.0, PainBand::Mild),
        (49.0, PainBand::Mild),
        (50.0, PainBand::Moderate),
        (67.0, PainBand::Moderate),
        (70.0, PainBand::Severe),
        (100.0, PainBand::Severe),
    ] {
        body(&mut e, who).pain = pain;
        let me = e.build_observation(&mut s).unwrap().me;
        assert_eq!(me.pain, want, "body pain {pain}");
        assert_eq!(me.signs.contains(&OwnSign::SeverePain), want == PainBand::Severe, "{pain}");
        let some = matches!(want, PainBand::Mild | PainBand::Moderate);
        assert_eq!(me.signs.contains(&OwnSign::Pain), some, "{pain}");
        // The same pain on the scene's scale, with a body that does not hurt.
        body(&mut e, who).pain = 0.0;
        let at = we_core::geo::Xy::new(0.0, 0.0);
        let mut actor = we_links::scene::SceneActor::person(ActorId::Person(who), at);
        actor.pain = we_body::pain::pain01(pain);
        let me = e.self_view(&mut s, who, Some(&actor), 1.0).unwrap();
        assert_eq!(me.pain, want, "scene pain {pain}");
    }
}

/// Each wound is shown with the tier of the shared scale (s01 3.8): severity alone is never
/// mortal, a heavy bleed makes a small wound heavy, and what has no tier is not shown.
#[test]
fn a_wound_is_shown_on_the_shared_tier_scale() {
    let (mut e, who, mut s) = world();
    let now = body(&mut e, who).now();
    let w = |part, sev, bleed| Wound::new(WoundId(1), part, WoundKind::Cut, sev, bleed, now);
    let mut malformed = w(BodyPart::LeftArm, 2, 0.0);
    malformed.severity = 9;
    for (wound, want) in [
        // Not lethal: 0.36 L in 6 h.
        (w(BodyPart::LeftLeg, 5, 1.0), Some(WoundTier::Heavy)),
        (w(BodyPart::Neck, 5, 1.0), Some(WoundTier::Mortal)),
        // 1 L before it clots: about 0.4 of the lethal loss.
        (w(BodyPart::LeftLeg, 1, 500.0), Some(WoundTier::Heavy)),
        (w(BodyPart::LeftLeg, 2, 0.0), Some(WoundTier::Light)),
        (w(BodyPart::LeftLeg, 3, 0.0), Some(WoundTier::Heavy)),
        (w(BodyPart::LeftLeg, 0, 0.0), None),
        (malformed, None),
    ] {
        body(&mut e, who).wounds = vec![wound.clone()];
        let seen = e.build_observation(&mut s).unwrap().me.wounds;
        let tiers: Vec<WoundTier> = seen.iter().map(|x| x.tier).collect();
        assert_eq!(tiers, Vec::from_iter(want), "{wound:?}");
    }
}
