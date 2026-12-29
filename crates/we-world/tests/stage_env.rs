//! The scene environment on a real planet (w3 3.6.1, 3.16) and the scene goldens: a fought
//! scene and a controller run in a bare world. Blessing the golden: see `check_golden` in
//! tests/common (WE_BLESS=1, WE_BLESS_ONLY, WE_BLESS_REASON; logged in BLESS_LOG.md).
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_contracts::control::Intent;
use we_contracts::keys::{SceneKey, SideId};
use we_contracts::scales::{CastTier, FightEndReason, PlaceMedium, SceneKind};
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
    // Relatives of the genesis household live in other settlements too: only who is at home.
    let at_home = BodyFilter {
        site: Some(e.info().home_site),
        ..BodyFilter::default()
    };
    e.candidates(&at_home)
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

/// Is there open water within the daily walk of the home site?
fn has_water(e: &Engine<MemStore>) -> bool {
    let home = e.god().site(e.info().home_site).unwrap();
    home.ground.contains(&we_society::geo::Ground::Water)
}

/// The water place of the home site.
fn water_of(e: &Engine<MemStore>) -> Option<we_core::id::PlaceId> {
    let g = e.god().places(e.info().home_site)?;
    g.keys
        .values()
        .copied()
        .find(|id| g.place(*id).is_some_and(|x| x.medium == PlaceMedium::Water))
}

/// A water place gets the water of the planet (or an honest gap): at the first seed whose home has any.
#[test]
fn a_water_place_has_the_water_of_the_planet() {
    let mut e = (1..=40)
        .map(|seed| {
            Engine::genesis(
                WorldSeed(seed),
                &common::spec(6),
                full_cfg(),
                MemStore::new(),
            )
            .unwrap()
        })
        .find(has_water)
        .expect("one of forty homes lies at open water");
    let w = water_of(&e).expect("a home at open water has a water place");
    let free = people(&e)[0];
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
        .bound_for(ActorId::Person(p[0]))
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
    // The ground outside has the slope of the planet at the site, not a level default.
    let at = e.god().site(run.site).unwrap();
    let slope = we_sim::sky::slope_deg(e.god().oracles(), at.lat, at.lon);
    assert_eq!(Some(outside.ground.slope_deg), slope);
    // On exactly level land the equality would also hold for a hard-coded 0.
    assert!(
        outside.ground.slope_deg > 0.0,
        "the home site of seed 1 ({}, {}) is level: use a seed whose home site slopes",
        at.lat,
        at.lon
    );
    assert!(run.scene.actors.values().all(|a| a.pos.is_some()));
    // A site has a water place exactly when there is open water within its walk.
    assert_eq!(water_of(&e).is_some(), has_water(&e), "seed 1");
    e.run_until_decision(Span::minutes(10)).unwrap();
    assert!(e.open_scenes().iter().all(|s| e.god().scene(*s).is_some()));
}

/// What a fought scene left behind: the golden values and what the fight did.
struct Fought {
    /// The world when the fight is over and the pursuit after it waits for its first decision.
    fp: String,
    /// World events of the fight scene (those of the pursuit are not counted).
    events: usize,
    /// Fight codes of the scene, in order.
    codes: Vec<String>,
    /// Largest distance any fighter got from the point it was seated at, m.
    moved_m: f64,
    /// Wounds of the opponent when the scene closed.
    wounds: usize,
    /// Wounds of the controlled fighter when the scene closed.
    own_wounds: usize,
    /// Fight verbs the NPC chose itself (intents with source `Npc`), in order.
    npc_verbs: Vec<String>,
    end: String,
    reason: Option<FightEndReason>,
}

/// A fought scene to its end. The controlled fighter (side 1) and the NPC (side 2) start within
/// arm's reach in the middle of the arena. The controller strikes (or closes in when the other is
/// out of reach) at every decision, and gives ground once, after his first wound; the NPC fights back
/// with the s10 default FightController moves (A2). The fight ends by its own rules in the moment one of
/// them is off the arena: he has fled it (DECISIONS 69), before the scene's limit of 120 moments
/// (6 minutes). The pursuit (w3 8.10) then opens and waits for the controller, who is given no more to
/// do: the golden pins the fight and the opening of the pursuit, not its course.
/// The step back is chosen, not left to a panic: fists leave closed bruises, which frighten nobody
/// (DECISIONS 38), so fear alone seldom drives a fighter off.
/// The fighters are named by natural key (the first roster household's head controls, the genesis
/// head is the NPC), not by their place in the candidate list: that order follows the person ids,
/// so any change to who the genesis households hold would silently swap in other fighters.
fn fought(seed: u64) -> Fought {
    let mut e = bare(seed, 4);
    let who = |key: &str| {
        people(&e)
            .into_iter()
            .find(|q| e.god().person(*q).is_some_and(|x| x.core.natural == key))
            .unwrap_or_else(|| panic!("no {key} in the bare world"))
    };
    let p = [who("genesis.hh.0.head"), who("genesis.head")];
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let place = e
        .god()
        .state()
        .whereabouts
        .bound_for(ActorId::Person(p[0]))
        .unwrap();
    let at = |x: f64| Some(we_core::geo::Xy::new(x, 2.4));
    let mut cast = vec![role(p[0], Some(1)), role(p[1], Some(2))];
    cast[0].at_m = at(2.0);
    cast[1].at_m = at(2.6);
    let id = e
        .open_scene(spec(&e, "g.fight", SceneKind::Fight, place, cast, 3, 120))
        .unwrap();
    let seats: std::collections::BTreeMap<ActorId, we_core::geo::Xy> = e
        .god()
        .scene(id)
        .unwrap()
        .scene
        .actors
        .iter()
        .filter_map(|(a, x)| Some((*a, x.pos?)))
        .collect();
    let mut codes: Vec<String> = Vec::new();
    let mut npc_verbs: Vec<String> = Vec::new();
    let mut moved_m = 0.0f64;
    let (mut seen, mut seen_log) = (0, 0);
    let (me, npc) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
    let my_wounds = |e: &Engine<MemStore>| {
        e.god()
            .scene(id)
            .map_or(0, |run| run.scene.actors[&me].sheet.wounds.len())
    };
    let old_wounds = my_wounds(&e);
    let mut gave_ground = false;
    loop {
        let r = e.run_until_decision(Span::minutes(3)).unwrap();
        if let Some(run) = e.god().scene(id) {
            for ev in &run.scene.events[seen..] {
                if let we_links::scene::SceneEventKind::Fight { code, .. } = &ev.kind {
                    codes.push(code.clone());
                }
            }
            seen = run.scene.events.len();
            for m in &run.log[seen_log..] {
                for i in m.intents.iter().filter(|i| i.actor == npc) {
                    assert_eq!(i.source, we_contracts::scales::IntentSource::Npc, "{i:?}");
                    npc_verbs.push(i.verb.as_str().to_string());
                }
            }
            seen_log = run.log.len();
            for (a, x) in &run.scene.actors {
                if let (Some(s), Some(q)) = (seats.get(a), x.pos) {
                    moved_m = moved_m.max(s.dist(q));
                }
            }
        }
        if r.stopped != StopReason::NeedDecision || !e.open_scenes().contains(&id) {
            break;
        }
        let obs = e.observe(c).unwrap();
        let find = |verb: &str, aimed: bool| {
            obs.menu
                .iter()
                .find(|m| m.verb.as_str() == verb && m.target.is_some() == aimed)
                .map(|m| m.id)
        };
        let back = find("retreat", true).filter(|_| !gave_ground && my_wounds(&e) > old_wounds);
        gave_ground |= back.is_some();
        match back
            .or_else(|| find("strike", true))
            .or_else(|| find("approach", true))
            // The other ran, and he is asked whether he goes after him.
            .or_else(|| {
                let run = e.god().scene(id)?;
                run.after.and_then(|_| find("leave", true))
            }) {
            Some(i) => e.submit(c, Intent::pick(i)).unwrap(),
            None => e.submit(c, Intent::wait()).unwrap(),
        };
    }
    e.run_until_decision(Span::minutes(5)).unwrap();
    let open = e.open_scenes();
    assert!(!open.contains(&id), "the fight scene is still open");
    assert_eq!(open.len(), 1, "one pursuit follows the flight");
    let chase = e.god().scene(open[0]).unwrap();
    assert_eq!(
        (chase.spec.kind, chase.auto.as_deref()),
        (SceneKind::Fight, Some("fight.fled"))
    );
    let cast: std::collections::BTreeSet<ActorId> =
        chase.spec.cast.iter().map(|r| r.actor).collect();
    assert_eq!(
        cast,
        std::collections::BTreeSet::from([me, npc]),
        "both fighters are in the pursuit"
    );
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    let (end, reason) = evs
        .iter()
        .find_map(|w| match w {
            WorldEvent::SceneClosed {
                scene,
                end,
                fight_reason,
                ..
            } if *scene == id => Some((end.clone(), *fight_reason)),
            _ => None,
        })
        .expect("the fight scene closed");
    let wounds_of = |q: PersonId| {
        e.god()
            .person(q)
            .and_then(|x| x.body.as_ref())
            .expect("a fighter has a body")
            .wounds
            .len()
    };
    let (wounds, own_wounds) = (wounds_of(p[1]), wounds_of(p[0]));
    Fought {
        fp: fingerprint_of(&e).hex(),
        events: evs.iter().filter(|w| w.scene() == Some(id)).count(),
        codes,
        moved_m,
        wounds,
        own_wounds,
        npc_verbs,
        end,
        reason,
    }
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
        .bound_for(ActorId::Person(p[0]))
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
        let r = e.run_until_decision(Span::minutes(30)).unwrap();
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
    fingerprint_of(&e).hex()
}

#[test]
fn scene_goldens() {
    // Seed 12: the arena is a home, a windowed room (s09 3.1.4 LIGHT_OF), so 200 lx of the bare
    // world's 10 000: no dark penalty on strikes and no fear of the dark (we-checks
    // `light_modifier` is 0 from 100 lx).
    let f = fought(12);
    // The golden pins a real fight (goldens:G4): blows landed, somebody moved, the fight ended it.
    // Both fighters choose moves: the controller strikes, steps back once when he is first wounded and
    // closes in again; the NPC strikes back and follows him with its default FightController moves
    // (A2); both land wounds, and the fight ends in flight: who goes off the arena has fled it in that
    // moment (DECISIONS 69). It ends neither as a stopped side nor at the moment limit.
    for code in ["chosen", "approach", "retreat", "hit", "wound"] {
        assert!(
            f.codes.iter().any(|c| c == code),
            "no {code}: {:?}",
            f.codes
        );
    }
    for verb in ["strike", "approach"] {
        assert!(
            f.npc_verbs.iter().any(|v| v == verb),
            "the NPC never chose {verb}: {:?}",
            f.npc_verbs
        );
    }
    assert!(f.wounds > 0, "the opponent took no wound");
    assert!(
        f.own_wounds > 0,
        "the NPC never wounded the controlled fighter"
    );
    assert!(f.moved_m > 0.1, "nobody moved ({} m)", f.moved_m);
    assert_eq!(
        (f.end.as_str(), f.reason),
        ("fled", Some(FightEndReason::Fled)),
        "the fight did not end in flight"
    );
    let again = fought(12);
    assert_eq!((&again.fp, again.events), (&f.fp, f.events));
    let ctl = controlled(9);
    assert_eq!(controlled(9), ctl);
    let got = serde_json::json!({ "fight_seed12": f.fp, "fight_scene_events": f.events, "controlled_seed9": ctl });
    // A missing golden is a failure; a bless needs WE_BLESS=1, WE_BLESS_ONLY and a reason.
    check_golden("scene_goldens", "scenes.json", &got);
}
