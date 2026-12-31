//! Tests of which traces a person perceives at a place, by which sense and in what light, moonlight included.

use super::*;
use crate::control::ControlMode;
use we_contracts::effect::{Effect, TraceKind};
use we_contracts::keys::{ControllerId, TraceKey};
use we_contracts::scales::{Band3, Channel};
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_core::time::{Instant, Span};

/// A bare world of two persons with a controller on the head: (engine, session, head, the
/// other person, the head's place).
fn watched() -> (Engine<MemStore>, ControllerId, PersonId, PersonId, PlaceId) {
    let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 2;
    let mut e = Engine::genesis(
        WorldSeed(71),
        &spec,
        crate::config::EngineConfig::bare(),
        MemStore::new(),
    )
    .unwrap();
    let who = e.info().head.unwrap();
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let here = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    assert!(e.observe(c).unwrap().place.traces.is_empty());
    (e, c, who, other, here)
}

/// A trace with a life of one hour, left by `by` at `at`.
fn leave(
    e: &mut Engine<MemStore>,
    place: PlaceId,
    kind: TraceKind,
    channel: Channel,
    key: &str,
    by: PersonId,
    at: Instant,
) {
    let fx = Effect::Trace {
        place,
        kind,
        key: TraceKey::new(key).unwrap(),
        channel,
        by: ActorId::Person(by),
        life: Span::hours(1),
    };
    we_sim::apply_effects(&mut e.st, &e.or, &[fx], None, at).unwrap();
}

fn keys(e: &mut Engine<MemStore>, c: ControllerId) -> Vec<String> {
    let obs = e.observe(c).unwrap();
    obs.place
        .traces
        .iter()
        .map(|t| t.key.as_str().to_string())
        .collect()
}

/// A trace elsewhere, a trace whose life is over and a trace not yet left are not at hand; the
/// same key left here and now is.
#[test]
fn a_trace_elsewhere_or_expired_is_not_perceived() {
    let (mut e, c, who, other, here) = watched();
    let site = e.st.people.get(who).unwrap().core.site;
    let next = e.graphs[&site].neighbours(here)[0].0;
    assert_ne!(next, here);
    let now = e.st.now;
    let lay = |e: &mut Engine<MemStore>, place: PlaceId, at| {
        leave(
            e,
            place,
            TraceKind::Debris,
            Channel::Sight,
            "lock_scratches",
            other,
            at,
        );
    };
    lay(&mut e, next, now);
    assert!(
        e.observe(c).unwrap().place.traces.is_empty(),
        "another place"
    );
    lay(&mut e, here, now - Span::hours(1));
    assert!(
        e.observe(c).unwrap().place.traces.is_empty(),
        "its life is over"
    );
    lay(&mut e, here, now + Span::hours(1));
    assert!(
        e.observe(c).unwrap().place.traces.is_empty(),
        "not yet left"
    );
    lay(&mut e, here, now);
    let obs = e.observe(c).unwrap();
    let keys: Vec<&str> = obs.place.traces.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(keys, ["lock_scratches"]);
    assert!(obs.boundary_leaks(ObservationDetail::Coarse).is_empty());
}

/// REQ-TRACEKEY end to end: a trace left at a place reaches the observation of a person there
/// by its exact key, with its channel and a freshness band.
#[test]
fn a_trace_left_at_the_place_is_perceived_by_its_exact_key() {
    let (mut e, c, who, other, here) = watched();
    let now = e.st.now;
    let old = now - Span::minutes(50);
    let (sight, smell) = (Channel::Sight, Channel::Smell);
    leave(
        &mut e,
        here,
        TraceKind::Debris,
        sight,
        "lock_scratches",
        other,
        old,
    );
    leave(
        &mut e,
        here,
        TraceKind::Debris,
        sight,
        "lock_scratches",
        other,
        now,
    );
    leave(
        &mut e,
        here,
        TraceKind::Smell,
        smell,
        "smoke_smell",
        other,
        old,
    );
    leave(
        &mut e,
        PlaceId(77),
        TraceKind::Ash,
        sight,
        "pyre_ash",
        other,
        now,
    );

    let seen = |key: &str, channel, fresh| TraceView {
        key: TraceKey::new(key).unwrap(),
        channel,
        fresh,
    };
    let smell = seen("smoke_smell", Channel::Smell, Band3::Low);
    let obs = e.observe(c).unwrap();
    // Two scratches of one key are one entry, the freshest; the ash of another place is not here.
    assert_eq!(
        obs.place.traces,
        vec![
            seen("lock_scratches", Channel::Sight, Band3::High),
            smell.clone()
        ]
    );
    assert!(obs.boundary_leaks(ObservationDetail::Coarse).is_empty());

    // In the dark only the smell is left.
    e.or.bare_lux = Some(0.0);
    assert_eq!(e.observe(c).unwrap().place.traces, vec![smell.clone()]);

    // Unknown light is a gap: nothing is seen by eye, the smell stays.
    e.or.bare_lux = None;
    assert_eq!(e.observe(c).unwrap().place.traces, vec![smell]);

    // A sleeper perceives none.
    let ctx = e.st.step_ctx(who, now);
    let mut ev = Vec::new();
    let body = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
    body.fall_asleep(Some(60.0), None, &ctx, &mut ev);
    assert!(e.observe(c).unwrap().place.traces.is_empty());

    // Without a body the senses are unknown: nothing is perceived, not even by daylight.
    e.or.bare_lux = Some(10_000.0);
    e.st.people.get_mut(who).unwrap().body = None;
    assert!(e.observe(c).unwrap().place.traces.is_empty());
}

/// A trace reaches the person by the sense its family declares (s12 body care traces), not by one
/// guessed from the coarse kind.
#[test]
fn a_trace_is_perceived_by_its_own_sense() {
    let (mut e, c, _, other, here) = watched();
    let now = e.st.now;
    leave(
        &mut e,
        here,
        TraceKind::Other,
        Channel::Smell,
        "excrement",
        other,
        now,
    );
    leave(
        &mut e,
        here,
        TraceKind::Smell,
        Channel::Sight,
        "steam",
        other,
        now,
    );
    leave(
        &mut e,
        here,
        TraceKind::Other,
        Channel::Touch,
        "draft",
        other,
        now,
    );
    let seen = |key: &str, channel| TraceView {
        key: TraceKey::new(key).unwrap(),
        channel,
        fresh: Band3::High,
    };
    let stink = seen("excrement", Channel::Smell);
    // The draught is felt, not seen: it needs no light.
    let draught = seen("draft", Channel::Touch);
    assert_eq!(
        e.observe(c).unwrap().place.traces,
        vec![
            seen("steam", Channel::Sight),
            stink.clone(),
            draught.clone()
        ]
    );
    e.or.bare_lux = Some(0.0);
    assert_eq!(e.observe(c).unwrap().place.traces, vec![stink, draught]);
}

/// A scene of one person at a place.
fn alone(e: &mut Engine<MemStore>, who: PersonId, place: PlaceId) -> we_core::id::SceneId {
    let spec = we_contracts::scene::SceneSpec {
        key: we_contracts::keys::SceneKey::new("t.alone").unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.st.now,
        step: Span::seconds(6),
        cast: vec![we_contracts::scene::CastRole {
            actor: ActorId::Person(who),
            tier: we_contracts::scales::CastTier::Lead,
            side: None,
            group: None,
            at_m: None,
            face_deg: None,
        }],
        ends: Vec::new(),
        max_moments: 20,
        beats: Vec::new(),
    };
    e.open_scene(spec).unwrap()
}

/// DECISIONS 25: a mark is judged in the light at the place, not in the outdoor light: the
/// daylight factor of the place's light class indoors (the one the scene uses), the sky share
/// under a canopy.
#[test]
fn a_trace_is_seen_by_the_light_at_the_place() {
    use crate::surround::DF_INNER;
    use we_contracts::scales::Light;
    let (mut e, c, who, other, _) = watched();
    // Twenty years old: eyes and light factor without a loss by age.
    e.st.people.get_mut(who).unwrap().core.born = e.st.now - Span::years(20).unwrap();
    let site = e.st.people.get(who).unwrap().core.site;
    let (home, street) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
    assert_eq!(e.graphs[&site].place(home).unwrap().light, Light::Window);
    assert_eq!(e.graphs[&site].place(street).unwrap().light, Light::Outdoor);
    let now = e.st.now;
    leave(
        &mut e,
        home,
        TraceKind::Debris,
        Channel::Sight,
        "lock_scratches",
        other,
        now,
    );
    leave(
        &mut e,
        street,
        TraceKind::Debris,
        Channel::Sight,
        "rope_bits",
        other,
        now,
    );
    let place_mut = |e: &mut Engine<MemStore>, id: PlaceId, light: Light, sky: Option<f64>| {
        let g = e.graphs.get_mut(&site).unwrap();
        let p = g.graph.places.iter_mut().find(|p| p.id == id).unwrap();
        p.light = light;
        p.sky_light = sky;
        e.graphs_changed();
    };
    // A home has windows; for this test it starts as an inner room.
    place_mut(&mut e, home, Light::Indoor, None);
    let me = ActorId::Person(who);

    // 0.2 lx outside: enough in the open, not under a canopy that leaves 0.0004 lx.
    e.or.bare_lux = Some(0.2);
    assert!(crate::engine::put(&mut e.st, me, street));
    assert_eq!(keys(&mut e, c), ["rope_bits"]);
    place_mut(&mut e, street, Light::Outdoor, Some(0.002));
    assert!(keys(&mut e, c).is_empty(), "under a dense canopy");

    // An inner room has 0.0004 lx too, below the least light an eye uses (0.0005 lx); a
    // windowed room has 0.004 lx and the mark is made out.
    assert!(crate::engine::put(&mut e.st, me, home));
    assert!(keys(&mut e, c).is_empty(), "an inner room");
    place_mut(&mut e, home, Light::Window, None);
    assert_eq!(keys(&mut e, c), ["lock_scratches"]);
    place_mut(&mut e, home, Light::Indoor, None);

    // The light the observation names is that of the inner room: 20 lx of 10 000 lx.
    e.or.bare_lux = Some(10_000.0);
    let obs = e.observe(c).unwrap();
    assert_eq!(obs.place.light, LightView::Dim);
    assert_eq!(obs.place.traces.len(), 1);

    // A scene in the room has the same light, and the person sees the mark no better.
    e.or.bare_lux = Some(0.2);
    let id = alone(&mut e, who, home);
    let lux = e.scenes[&id].scene.lux().unwrap();
    assert!((lux - 0.2 * DF_INNER).abs() < 1e-12, "{lux}");
    assert!(keys(&mut e, c).is_empty(), "the same room in a scene");
    // So do the acts of the person there, by the number and by the hand-work flag: 1000 lx
    // outside are 2 lx in the room.
    let acts = std::sync::Arc::clone(&e.acts);
    assert!((e.act_lux(who).unwrap() - lux).abs() < 1e-12);
    e.or.bare_lux = Some(1_000.0);
    assert!((e.lux_at(site, Some(home)).unwrap() - 1_000.0 * DF_INNER).abs() < 1e-9);
    assert_eq!(e.act_lux(who), e.lux_at(site, Some(home)));
    assert!(
        !e.act_facts(who, &acts.catalog).place.lux_ok,
        "too dark for hand work"
    );
}

/// DECISIONS 25 in a world with a planet: on a moonlit night the observation, the acts and the
/// scene have one light, that of the sun, the moons and the stars under the cloud and fog of
/// the hour (w1 3.27), not the light of the sun alone.
#[test]
fn a_moonlit_night_is_as_light_for_the_observation_as_for_the_scene() {
    use we_contracts::scales::Light;
    // The Earth preset has a Moon.
    let spec = we_contracts::genesis::GenesisSpec {
        planet_preset: we_contracts::genesis::PlanetPreset::Earth,
        ..Default::default()
    };
    let cfg = crate::config::EngineConfig {
        cosmos_subdiv: 2,
        tech: Default::default(),
        ..Default::default()
    };
    let mut e = Engine::genesis(WorldSeed(1), &spec, cfg, MemStore::new()).unwrap();
    let who = e.info().head.unwrap();
    let site = e.st.people.get(who).unwrap().core.site;
    let (lat, lon) = e.st.sites.get(site).map(|s| (s.lat, s.lon)).unwrap();
    let (home, street) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);

    // The first hour of full night whose moon gives over 0.01 lx even under a full cover of
    // cloud, so the weather of the hour does not matter. The sun and the stars alone give
    // 0.001 lx at most.
    let model = e.or.model.clone().unwrap();
    let start = e.st.now;
    let at = (0..24 * 400)
        .map(|h| start + Span::hours(h))
        .find(|at| {
            let t = e.st.epoch.seconds(*at);
            let view = we_sky::light::sky_view(&model.sky, lat, lon, t).unwrap();
            view.sun_elev_deg < -18.0
                && we_sky::light::lux_outdoor(&view, 1.0, true).unwrap() > 0.01
        })
        .expect("a moonlit night within 400 days");
    e.st.now = at;

    for (place, light) in [(street, Light::Outdoor), (home, Light::Window)] {
        assert_eq!(e.graphs[&site].place(place).unwrap().light, light);
        let mut sc = we_links::scene::Scene::new(
            e.seed,
            "t.moon",
            SceneKind::Daily,
            place,
            at,
            6.0,
            10.0,
            &e.or.bare.physics,
        );
        sc.light = light;
        e.refresh_env(
            &mut sc,
            site,
            false,
            &mut crate::upkeep::EnvCache::default(),
            at,
        );
        let scene = sc.lux().unwrap();
        let seen = e.lux_at(site, Some(place)).unwrap();
        assert!(
            (seen - scene).abs() < 1e-12,
            "{light:?}: {seen} lx, the scene has {scene} lx"
        );
    }
    assert!(
        e.lux_of(site, at).unwrap() > 0.01,
        "the moon lights the night"
    );
}

/// DECISIONS 25: an unconscious or dead person perceives no trace. The senses know only sleep,
/// so nothing but the gate keeps the marks and the smells from him.
#[test]
fn the_unconscious_and_the_dead_perceive_no_trace() {
    let (mut e, c, who, other, here) = watched();
    let now = e.st.now;
    leave(
        &mut e,
        here,
        TraceKind::Debris,
        Channel::Sight,
        "lock_scratches",
        other,
        now,
    );
    leave(
        &mut e,
        here,
        TraceKind::Smell,
        Channel::Smell,
        "smoke_smell",
        other,
        now,
    );
    let both = ["lock_scratches", "smoke_smell"];
    assert_eq!(keys(&mut e, c), both);
    let awake = e.st.people.get(who).unwrap().body.clone().unwrap();

    let mut out = awake.clone();
    assert!(out.faint_from_fight(we_body::types::LocCause::Shock, &mut Vec::new()));
    assert!(!out.asleep());
    e.st.people.get_mut(who).unwrap().body = Some(out);
    assert!(keys(&mut e, c).is_empty(), "unconscious");

    let mut dead = awake.clone();
    dead.vit.alive = false;
    e.st.people.get_mut(who).unwrap().body = Some(dead);
    assert!(keys(&mut e, c).is_empty(), "dead");

    // On the arena the scene actor's state decides, whatever the body says.
    e.st.people.get_mut(who).unwrap().body = Some(awake);
    let id = alone(&mut e, who, here);
    assert_eq!(keys(&mut e, c), both);
    let set = |e: &mut Engine<MemStore>, f: fn(&mut we_links::scene::SceneActor)| {
        let run = e.scenes.get_mut(&id).unwrap();
        f(run.scene.actors.get_mut(&ActorId::Person(who)).unwrap());
    };
    set(&mut e, |a| a.unconscious = true);
    assert!(keys(&mut e, c).is_empty(), "unconscious in the scene");
    set(&mut e, |a| (a.unconscious, a.asleep) = (false, true));
    assert!(keys(&mut e, c).is_empty(), "asleep in the scene");
    set(&mut e, |a| (a.asleep, a.alive) = (false, false));
    assert!(keys(&mut e, c).is_empty(), "dead in the scene");
    set(&mut e, |a| a.alive = true);
    assert_eq!(keys(&mut e, c), both);
}
