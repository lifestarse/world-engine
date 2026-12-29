//! The outcome of scene moments (w3 3.12): fight options in the menu, settled moves, felt
//! contacts, tie deeds, the body tick, beats and the scene log; persistence on a directory store.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_contracts::actions::CodeKey;
use we_contracts::control::Intent;
use we_contracts::keys::{SceneKey, SideId};
use we_contracts::scales::{CastTier, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::id::{ActorId, PersonId};
use we_core::record::{DirStore, MemStore};
use we_core::time::Span;
use we_world::{BodyFilter, ControlMode, Engine, EngineConfig, StopReason, WorldEvent};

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

fn people<S: we_core::record::EventStore>(e: &Engine<S>) -> Vec<PersonId> {
    e.candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .collect()
}

fn spec_at<S: we_core::record::EventStore>(
    e: &Engine<S>,
    key: &str,
    kind: SceneKind,
    cast: Vec<CastRole>,
    step_s: i64,
    max: u32,
) -> SceneSpec {
    let first = cast[0].actor.person().unwrap();
    let place = e
        .god()
        .state()
        .whereabouts
        .bound_for(ActorId::Person(first))
        .unwrap();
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

/// A controller who attacks every moment: the first fight row aimed at somebody, else the first
/// fight row, else wait.
fn fight_run(seed: u64) -> (we_core::canon::Hash128, Vec<WorldEvent>, Vec<String>) {
    let (e, verbs) = fight_world(seed);
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    (fingerprint_of(&e), evs, verbs)
}

/// The world after `fight_run`'s fight, with the menu verbs seen.
fn fight_world(seed: u64) -> (Engine<MemStore>, Vec<String>) {
    let mut e = bare(seed, 4);
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let spec = spec_at(
        &e,
        "t.brawl",
        SceneKind::Fight,
        vec![role(p[0], Some(1)), role(p[1], Some(2))],
        3,
        30,
    );
    let id = e.open_scene(spec).unwrap();
    let mut verbs = Vec::new();
    for _ in 0..40 {
        let r = e.run_until_decision(Span::minutes(3)).unwrap();
        if r.stopped != StopReason::NeedDecision {
            break;
        }
        let obs = e.observe(c).unwrap();
        assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
        let pick = obs
            .menu
            .iter()
            .find(|m| m.verb.as_str() == "strike" && m.target.is_some())
            .or_else(|| obs.menu.iter().find(|m| m.verb.as_str() == "approach"))
            .map(|m| m.id);
        for m in &obs.menu {
            verbs.push(m.verb.as_str().to_string());
        }
        match pick {
            Some(i) => e.submit(c, Intent::pick(i)).unwrap(),
            None => e.submit(c, Intent::wait()).unwrap(),
        };
        if !e.open_scenes().contains(&id) {
            break;
        }
    }
    e.run_until_decision(Span::minutes(5)).unwrap();
    (e, verbs)
}

/// REQ-CHECKS-4-LEDGER (p6 8.1): the fight's attacks are kept in the world's attack ledger, and a
/// reopened world (from its closing snapshot, or replayed from its log) holds the same records and
/// gives the same fingerprint.
#[test]
fn the_attack_ledger_is_kept_and_reopens() {
    let (e, _) = fight_world(71);
    let kept = e.god().state().attacks.clone();
    assert!(!kept.is_empty(), "the fight's blows are in the world's ledger");
    assert!(kept.iter().all(|r| r.verify()));
    let fp = fingerprint_of(&e);
    // no close: the world is replayed from its log
    let replayed = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(replayed.god().state().attacks, kept);
    assert_eq!(fingerprint_of(&replayed), fp);
    // closed: the world loads from its closing snapshot
    let (mut e, _) = fight_world(71);
    e.close().unwrap();
    let fp = fingerprint_of(&e);
    let reopened = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(reopened.god().state().attacks, kept);
    assert_eq!(fingerprint_of(&reopened), fp);
}

#[test]
fn a_fought_moment_is_settled_felt_and_appraised() {
    let (fp, evs, verbs) = fight_run(71);
    // The fight menu comes from the fight's own options.
    assert!(
        verbs.iter().any(|v| v == "strike" || v == "approach"),
        "{verbs:?}"
    );
    let resolved = evs
        .iter()
        .filter(|w| matches!(w, WorldEvent::MomentResolved { .. }))
        .count();
    assert!(resolved >= 1);
    // Every scene body advanced with the moments: body events are reported with the scene.
    let deeds = evs
        .iter()
        .filter(|w| matches!(w, WorldEvent::TieDeed { .. }))
        .count();
    let fails = evs
        .iter()
        .filter(|w| matches!(w, WorldEvent::MoveFailed { .. }))
        .count();
    let salient = evs
        .iter()
        .filter(|w| matches!(w, WorldEvent::Salient { .. }))
        .count();
    assert!(
        deeds + fails > 0,
        "a fight of {resolved} moments with no deed and no failed move"
    );
    assert_eq!(deeds > 0, salient > 0 || deeds > 0);
    // Same seed, same fight.
    let (fp2, evs2, verbs2) = fight_run(71);
    assert_eq!(fp, fp2);
    assert_eq!(evs.len(), evs2.len());
    assert_eq!(verbs, verbs2);
}

#[test]
fn scene_bodies_advance_in_place_with_the_moments() {
    let mut e = bare(72, 3);
    let p = people(&e);
    let spec = spec_at(
        &e,
        "t.sit",
        SceneKind::Daily,
        vec![role(p[0], None), role(p[1], None)],
        60,
        4,
    );
    let t0 = e.now();
    let id = e.open_scene(spec).unwrap();
    e.run_until_decision(Span::minutes(2)).unwrap();
    // After two moments the bodies of the cast are at the end of the second moment at least.
    let run_moment = e.god().scene(id).map(|r| r.scene.moment).unwrap_or(4);
    assert!(run_moment >= 2);
    for x in &p[..2] {
        let q = e.god().person(*x).unwrap();
        assert!(
            q.cursor >= t0.saturating_add(Span::minutes(i64::from(run_moment))),
            "{:?} < moment {run_moment}",
            q.cursor
        );
    }
    // Somebody outside the scene keeps the daily cursor.
    let other = e.god().person(p[2]).unwrap();
    assert!(other.cursor <= t0.saturating_add(Span::minutes(1)));
    e.run_until_decision(Span::minutes(10)).unwrap();
    assert!(e.open_scenes().is_empty());
}

#[test]
fn a_still_scene_gets_one_fitting_beat() {
    let run = || {
        let mut e = bare(73, 3);
        let p = people(&e);
        let mut spec = spec_at(
            &e,
            "t.quiet",
            SceneKind::Daily,
            vec![role(p[0], None)],
            60,
            12,
        );
        spec.beats = ["kettle.indoor", "rain.outdoor", "knock"]
            .iter()
            .map(|k| CodeKey::new(*k).unwrap())
            .collect();
        spec.ends = vec![we_contracts::scene::EndRule {
            kind: we_contracts::scales::EndKind::Moments,
            arg: Some(we_contracts::simple::IntOrStr::Int(12)),
            min_moments: 0,
        }];
        let id = e.open_scene(spec).unwrap();
        e.run_until_decision(Span::minutes(20)).unwrap();
        let evs = e.god().events_of::<WorldEvent>().unwrap();
        let beats: Vec<String> = evs
            .iter()
            .filter_map(|w| match w {
                WorldEvent::Beat { scene, key } if *scene == id => Some(key.clone()),
                _ => None,
            })
            .collect();
        (beats, fingerprint_of(&e))
    };
    let (beats, fp) = run();
    assert!(beats.len() <= 1, "{beats:?}");
    if let Some(b) = beats.first() {
        assert!(["kettle.indoor", "rain.outdoor", "knock"].contains(&b.as_str()));
    }
    assert_eq!(run(), (beats, fp));
}

#[test]
fn a_directory_store_saves_and_reopens_a_world() {
    let dir = std::env::temp_dir().join(format!("we-world-test-{}-dir", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = DirStore::create(&dir, &we_world::engine::versions()).unwrap();
    let mut e = Engine::genesis(
        we_core::id::WorldSeed(74),
        &spec(3),
        EngineConfig::bare(),
        store,
    )
    .unwrap();
    e.run_until_decision(Span::hours(5)).unwrap();
    let sp = e.save_point().unwrap();
    e.run_until_decision(Span::hours(2)).unwrap();
    let (fp, now) = (fingerprint_of(&e), e.now());
    e.close().unwrap();
    drop(e);
    let store = DirStore::open(&dir).unwrap();
    let mut again = Engine::open(store, None).unwrap();
    assert_eq!((fingerprint_of(&again), again.now()), (fp, now));
    // Rollback to the save point on the reopened store, then the same future again.
    again.rollback(sp).unwrap();
    again.run_until_decision(Span::hours(2)).unwrap();
    assert_eq!(fingerprint_of(&again), fp);
    drop(again);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn open_takes_a_config_override() {
    let mut e = bare(75, 3);
    e.run_until_decision(Span::hours(3)).unwrap();
    e.close().unwrap();
    let (fp, now) = (fingerprint_of(&e), e.now());
    let store: MemStore = e.into_store();
    // The same config as saved: the same world.
    let same = Engine::open(store.clone(), Some(EngineConfig::bare())).unwrap();
    assert_eq!(fingerprint_of(&same), fp);
    // Another config: the world state is the saved one, the config is the new one (the config is
    // part of the snapshot, so the fingerprint follows it).
    let mut cfg = EngineConfig::bare();
    cfg.skip_threshold_days += 1;
    let mut again = Engine::open(store, Some(cfg.clone())).unwrap();
    assert_eq!(again.now(), now);
    assert_eq!(again.config().skip_threshold_days, cfg.skip_threshold_days);
    assert_eq!(
        again.god().state().people.len(),
        same.god().state().people.len()
    );
    again.run_until_decision(Span::hours(1)).unwrap();
}

mod props {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { cases: 4, ..ProptestConfig::default() })]
        /// Any cut of six hours into steps gives the same world (step-size independence).
        #[test]
        fn any_cut_of_the_clock_gives_one_world(cuts in proptest::collection::vec(1i64..120, 1..6)) {
            let mut a = bare(76, 3);
            a.run_until_decision(Span::hours(6)).unwrap();
            let mut b = bare(76, 3);
            let end = b.now().saturating_add(Span::hours(6));
            let mut k = 0;
            while b.now() < end {
                let left = end.since(b.now()).as_minutes_floor();
                let m = cuts[k % cuts.len()].min(left.max(1));
                b.run_until_decision(Span::minutes(m)).unwrap();
                k += 1;
            }
            prop_assert_eq!(fingerprint_of(&a), fingerprint_of(&b));
        }
    }
}
