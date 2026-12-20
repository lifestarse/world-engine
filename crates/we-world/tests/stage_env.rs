//! The scene environment on a real planet (w3 3.6.1, 3.16) and the scene goldens: a fought
//! scene and a controller run in a bare world. Set WE_BLESS=1 to rewrite the golden file.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use std::path::PathBuf;
use we_contracts::control::Intent;
use we_contracts::keys::{SceneKey, SideId};
use we_contracts::scales::{CastTier, PlaceMedium, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::id::{ActorId, PersonId, WorldSeed};
use we_core::record::MemStore;
use we_core::time::Span;
use we_world::{BodyFilter, ControlMode, Engine, StopReason, WorldEvent};

fn role(p: PersonId, side: Option<u64>) -> CastRole {
    CastRole {
        actor: ActorId::Person(p),
        tier: CastTier::Lead,
        side: side.map(SideId),
        group: None,
        at_m: None,
        face_deg: None,
    }
}

fn people(e: &Engine<MemStore>) -> Vec<PersonId> {
    e.candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .collect()
}

fn spec(
    e: &Engine<MemStore>,
    key: &str,
    kind: SceneKind,
    place: we_core::id::PlaceId,
    cast: Vec<CastRole>,
    step_s: i64,
    max: u32,
) -> SceneSpec {
    SceneSpec {
        key: SceneKey::new(key).unwrap(),
        kind,
        place,
        start: e.now(),
        step: Span::seconds(step_s),
        cast,
        ends: vec![],
        max_moments: max,
        beats: vec![],
    }
}

#[test]
fn scenes_on_a_planet_have_an_environment() {
    let mut e =
        Engine::genesis(WorldSeed(1), &common::spec(6), full_cfg(), MemStore::new()).unwrap();
    let p = people(&e);
    assert!(p.len() >= 2);
    let place = e
        .god()
        .state()
        .whereabouts
        .place_of(ActorId::Person(p[0]))
        .unwrap();
    let id = e
        .open_scene(spec(
            &e,
            "t.env",
            SceneKind::Daily,
            place,
            vec![role(p[0], None), role(p[1], None)],
            60,
            3,
        ))
        .unwrap();
    let run = e.god().scene(id).unwrap();
    let inside = run.scene.env.clone().expect("inside point");
    let outside = run.scene.outside.clone().expect("outside point");
    assert!(inside.lux <= outside.lux + 1e-9);
    assert_eq!(inside.is_day, outside.is_day);
    assert_eq!(inside.air_c, outside.air_c);
    assert!(run.scene.actors.values().all(|a| a.pos.is_some()));
    // A water place gets the water of the planet (or an honest gap).
    let site = e.god().person(p[0]).unwrap().core.site;
    let water = e.god().places(site).and_then(|g| {
        g.keys
            .values()
            .copied()
            .find(|id| g.place(*id).is_some_and(|x| x.medium == PlaceMedium::Water))
    });
    let w = water.expect("the home site of seed 1 has a water place");
    {
        let free = p
            .iter()
            .copied()
            .find(|q| e.god().person(*q).is_some_and(|x| x.scene_held.is_none()))
            .unwrap();
        let id = e
            .open_scene(spec(
                &e,
                "t.water",
                SceneKind::Water,
                w,
                vec![role(free, None)],
                3,
                2,
            ))
            .unwrap();
        let run = e.god().scene(id).unwrap();
        let env = run.scene.env.as_ref().unwrap();
        // The water of the planet, or an honest gap recorded for it.
        match env.water.as_ref() {
            Some(wa) => assert!(wa.depth_m >= 0.0),
            None => assert!(
                !e.god().state().gaps.is_empty(),
                "no water and no gap recorded"
            ),
        }
        assert!(run.envc.water_hour.is_some());
    }
    e.run_until_decision(Span::minutes(10));
    assert!(e.open_scenes().iter().all(|s| e.god().scene(*s).is_some()));
}

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/scenes.json")
}

/// A fought scene to its end: fingerprint and the scene events.
fn fought(seed: u64) -> (String, usize) {
    let mut e = bare(seed, 4);
    let p = people(&e);
    let place = e
        .god()
        .state()
        .whereabouts
        .place_of(ActorId::Person(p[0]))
        .unwrap();
    e.open_scene(spec(
        &e,
        "g.fight",
        SceneKind::Fight,
        place,
        vec![role(p[0], Some(1)), role(p[1], Some(2))],
        3,
        12,
    ))
    .unwrap();
    e.run_until_decision(Span::minutes(5));
    let n = e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .iter()
        .filter(|w| w.scene().is_some())
        .count();
    (e.fingerprint().hex(), n)
}

/// A controller in a daily scene who waits every moment; then the daily mode.
fn controlled(seed: u64) -> String {
    let mut e = bare(seed, 4);
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let place = e
        .god()
        .state()
        .whereabouts
        .place_of(ActorId::Person(p[0]))
        .unwrap();
    e.open_scene(spec(
        &e,
        "g.talk",
        SceneKind::Daily,
        place,
        vec![role(p[0], None), role(p[1], None)],
        30,
        4,
    ))
    .unwrap();
    for _ in 0..30 {
        let r = e.run_until_decision(Span::minutes(30));
        match r.stopped {
            StopReason::NeedDecision => {
                e.submit(c, Intent::wait()).ok();
                if !e.waiting().is_empty() {
                    e.defer(c).unwrap();
                }
            }
            _ => break,
        }
    }
    e.fingerprint().hex()
}

#[test]
fn scene_goldens() {
    let (fp, n) = fought(5);
    assert_eq!(fought(5), (fp.clone(), n));
    let ctl = controlled(9);
    assert_eq!(controlled(9), ctl);
    let got =
        serde_json::json!({ "fight_seed5": fp, "fight_scene_events": n, "controlled_seed9": ctl });
    let path = golden_path();
    if std::env::var("WE_BLESS").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
    }
    // A missing golden is a failure, never a silent pass.
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("golden {path:?} missing ({e}); run with WE_BLESS=1 once"));
    let want: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(got, want, "golden mismatch (WE_BLESS=1 to accept)");
}
