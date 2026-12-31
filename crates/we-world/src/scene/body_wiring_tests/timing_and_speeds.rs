//! Tests of act seconds and walking speeds by body and ground, the light and floor of a room, the sound of rain, and body cues.

use super::*;

#[test]
pub(super) fn a_room_without_a_point_keeps_its_own_floor_and_light() {
    let (e, mut run, me) = rainy_scene(false);
    let at = run.next_time();
    dry_day(&mut run);
    let dry = act_seconds(&e, &run, me, &act("step"), at);
    run.scene.env = None;
    // It rains on mud outside: not on this floor.
    assert_eq!(act_seconds(&e, &run, me, &act("step"), at), dry);
    // Neither the hillside nor the night outside is in the room; the air still is.
    let b =
        e.st.people
            .get(me.person().unwrap())
            .unwrap()
            .body
            .as_ref()
            .unwrap();
    let hill = we_contracts::body::BodyEnv {
        air_c: Some(4.0),
        slope_deg: Some(20.0),
        surface: Some(Surface::Snow),
        lux: Some(0.001),
        ..Default::default()
    };
    let room = body_env_in(&run.scene, me, b, || hill.clone());
    assert_eq!(
        (room.air_c, room.slope_deg, room.surface, room.lux),
        (Some(4.0), Some(0.0), Some(Surface::Dry), None)
    );
    run.scene.light = Light::Outdoor;
    // Out of doors all of it is there; the oxygen is that of the scene.
    let open = body_env_in(&run.scene, me, b, || hill.clone());
    let o2_hpa = open.o2_hpa;
    assert!(o2_hpa.is_some());
    assert_eq!(open, we_contracts::body::BodyEnv { o2_hpa, ..hill });
}

#[test]
pub(super) fn carried_gear_slows_a_timed_step_but_not_hand_work() {
    let (mut e, mut run, me) = rainy_scene(true);
    let at = run.next_time();
    dry_day(&mut run);
    let secs =
        |e: &Engine<MemStore>, run: &SceneRun, verb: &str| act_seconds(e, run, me, &act(verb), at);
    let (step, door) = (secs(&e, &run, "step"), secs(&e, &run, "open_door"));
    load_with_mail(&mut e, &mut run, me);
    let loaded = secs(&e, &run, "step");
    assert!(loaded > step && loaded < 60.0, "{loaded} vs {step}");
    assert!(door > 0.0);
    assert_eq!(secs(&e, &run, "open_door"), door);
}

/// REQ-SOC-6: a pending door act lasts what the timing port says of this body, and the words
/// said with it add their syllables.
#[test]
pub(super) fn a_pending_door_act_takes_the_seconds_of_the_timing_port() {
    use we_contracts::ports::{BodyTiming, TimedAct};
    let (mut e, mut run, me) = rainy_scene(true);
    let (pid, at) = (me.person().unwrap(), run.next_time());
    dry_day(&mut run);
    let mut said = act("open_door");
    said.say = Some((
        SpeechText("Come in".into()),
        Volume::Normal,
        SpeechAct::Statement,
    ));
    let words = f64::from(stage::syllables("Come in")) / e.or.body.cfg.syl_per_s;
    assert!(words > 0.0);
    let mut last = 0.0;
    for hand_exposure in [0.0, 1.0] {
        let body = e.st.people.get_mut(pid).unwrap().body.as_mut().unwrap();
        body.thermal.hand_exposure = hand_exposure;
        let port = we_links::timing::WorldTiming {
            st: &e.st,
            or: &e.or,
            at,
        };
        let door = port
            .action_seconds(me, TimedAct::DoorOpen)
            .expect("sound hands");
        assert!(door > last, "cold hands are slower: {door} vs {last}");
        assert_eq!(act_seconds(&e, &run, me, &act("open_door"), at), door);
        assert_eq!(act_seconds(&e, &run, me, &said, at), door + words);
        last = door;
    }
}

/// An act the body has no speed for is resolved last; an actor without a known body takes no time.
#[test]
pub(super) fn an_act_without_an_end_comes_last_and_an_unknown_body_takes_no_time() {
    let (mut e, mut run, me) = rainy_scene(true);
    let (pid, at) = (me.person().unwrap(), run.next_time());
    dry_day(&mut run);
    lame_leg(&mut e, pid);
    assert_eq!(act_seconds(&e, &run, me, &act("step"), at), f64::MAX);
    let creature = ActorId::Creature(we_core::id::CreatureId(pid.0));
    assert_eq!(act_seconds(&e, &run, creature, &act("open_door"), at), 0.0);
    e.st.people.get_mut(pid).unwrap().body = None;
    assert_eq!(act_seconds(&e, &run, me, &act("open_door"), at), 0.0);
}

#[test]
pub(super) fn an_approach_covers_the_metres_of_this_body_on_this_ground() {
    let (mut e, mut run, me) = rainy_scene(true);
    let (pid, at) = (me.person().unwrap(), run.next_time());
    let other = run.scene.actors.keys().copied().find(|a| *a != me).unwrap();
    // The metres of one Approach across the street, corner to corner.
    let metres = |e: &Engine<MemStore>, run: &mut SceneRun| {
        let far = run.scene.side_m - 1.0;
        let from = we_core::geo::Xy { x: 1.0, y: 1.0 };
        run.scene.set_pos(me, from);
        run.scene
            .set_pos(other, we_core::geo::Xy { x: far, y: far });
        e.load_speeds(&mut run.scene, run.site, at);
        let go = we_links::Intent::new(we_links::ActionId::Approach, Target::Actor(other));
        e.links.apply(&mut run.scene, me, &go).unwrap();
        run.scene.actors[&me].pos.unwrap().dist(from)
    };
    dry_day(&mut run);
    let flat = metres(&e, &mut run);
    let run_flat = run.scene.actors[&me].run_ms.unwrap();
    assert!(flat > 0.0);
    run.scene.env.as_mut().unwrap().ground.slope_deg = 15.0;
    let hill = metres(&e, &mut run);
    assert!(hill > 0.0 && hill < flat, "{hill} vs {flat}");
    assert!(run.scene.actors[&me].run_ms.unwrap() < run_flat);
    dry_day(&mut run);
    run.scene.env.as_mut().unwrap().ground.surface = Surface::Ice;
    let ice = metres(&e, &mut run);
    assert!(ice > 0.0 && ice < flat, "{ice} vs {flat}");
    dry_day(&mut run);
    let body = e.st.people.get_mut(pid).and_then(|x| x.body.as_mut());
    body.unwrap().profile.age = 3.0;
    let child = metres(&e, &mut run);
    assert!(child > 0.0 && child < flat, "{child} vs {flat}");
}

#[test]
pub(super) fn the_speeds_of_the_cast_are_read_at_the_open_and_before_every_moment() {
    let (mut e, mut run, me) = rainy_scene(true);
    let (id, at) = (run.id, run.next_time());
    for x in run.scene.actors.values() {
        // Mud: nobody opens the scene at the speeds of the bare actor sheet.
        assert!(x.walk_ms.is_some_and(|v| v < 1.4), "{:?}", x.walk_ms);
    }
    e.load_speeds(&mut run.scene, run.site, at);
    let before = run.scene.actors[&me].walk_ms.unwrap();
    let swim = |e: &mut Engine<MemStore>, run: &mut SceneRun, skill: f64| {
        let body =
            e.st.people
                .get_mut(me.person().unwrap())
                .and_then(|x| x.body.as_mut());
        body.unwrap().profile.swim = skill;
        e.load_speeds(&mut run.scene, run.site, at);
        run.scene.actors[&me].swim_ms.unwrap()
    };
    let (poor, good) = (swim(&mut e, &mut run, 20.0), swim(&mut e, &mut run, 90.0));
    assert!(good > poor, "the swimmer's own skill: {good} vs {poor}");
    let body =
        e.st.people
            .get_mut(me.person().unwrap())
            .and_then(|x| x.body.as_mut());
    body.unwrap().profile.age = 3.0;
    assert!(!run.ready);
    e.scenes.insert(id, run);
    e.run_scenes().unwrap();
    let after = e.scenes[&id].scene.actors[&me].walk_ms.unwrap();
    assert!(after > 0.0 && after < before, "{after} vs {before}");
}

/// The pace of a species is in every road once: the walk of the scene, the walk of the fight and the roads of
/// the world. A body that neither runs nor swims walks instead of running and does not swim.
#[test]
pub(super) fn the_pace_of_the_species_is_the_same_on_every_road() {
    use we_contracts::fight::{FightPorts, SpeciesCard};
    use we_contracts::scales::MoveMode;
    use we_contracts::world::SpeciesProfile;
    use we_sim::oracles::WalkPace;
    const PACE: f64 = 0.015;
    let (mut e, mut run, me) = rainy_scene(true);
    let (pid, at) = (me.person().unwrap(), run.next_time());
    dry_day(&mut run);
    // Who can swim, so that the species card has something to forbid.
    e.st.people
        .get_mut(pid)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .profile
        .swim = 50.0;
    let speeds = |e: &Engine<MemStore>, run: &mut SceneRun| {
        e.load_speeds(&mut run.scene, run.site, at);
        let x = &run.scene.actors[&me];
        (x.walk_ms.unwrap(), x.run_ms.unwrap(), x.swim_ms.unwrap())
    };
    // The longest road from the street, in minutes before they are rounded, and the pace on it.
    let street = run.spec.place;
    let ends: Vec<PlaceId> = e.graphs[&run.site]
        .graph
        .places
        .iter()
        .map(|p| p.id)
        .collect();
    let road = |e: &Engine<MemStore>, to: PlaceId| e.or.road_minutes(&e.st, pid, street, to, at);
    let far = ends
        .into_iter()
        .filter_map(|to| Some((road(&e, to)?, to)))
        .filter(|(m, _)| m.is_finite())
        .max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .expect("a road")
        .1;
    let pace = |e: &Engine<MemStore>| WalkPace::of(&e.st, &e.or, pid, at).unwrap();
    let (human, human_pace) = (speeds(&e, &mut run), pace(&e));
    assert!(human.1 > human.0 && human.2 > 0.0, "{human:?}");
    let profile = SpeciesProfile {
        is_human: false,
        pace: PACE,
        run: false,
        swim: false,
        ..we_cosmos::life::species::human_profile()
    };
    let card = SpeciesCard {
        run: false,
        swim: false,
    };
    run.scene.actors.get_mut(&me).unwrap().species =
        Some(we_links::scene::SpeciesBody { profile, card });
    let body = e.st.people.get_mut(pid).unwrap().body.as_mut().unwrap();
    body.profile.pace = PACE;
    let (walk, running, swim) = speeds(&e, &mut run);
    assert!((walk - human.0 * PACE).abs() < 1e-12, "{walk} vs {human:?}");
    assert_eq!((running, swim), (walk, 0.0));
    let ports = we_links::fight::ScenePorts::of(&run.scene);
    let sheet = &run.scene.actors[&me].sheet;
    let fought = ports.move_speed_m_s(sheet, MoveMode::Walk).value().unwrap();
    assert!((fought - walk).abs() < 1e-9, "fight {fought}, scene {walk}");
    let own = pace(&e);
    for (slow, quick) in [
        (own.outdoors_ms, human_pace.outdoors_ms),
        (own.indoors_ms, human_pace.indoors_ms),
    ] {
        assert!((slow - quick * PACE).abs() < 1e-12, "{slow} vs {quick}");
    }
    // The same road at a hundredth of his pace has no floor of a minute in it, so the minutes compare.
    let graph = &e.graphs[&run.site].graph;
    let minutes = |p: &WalkPace, share: f64| {
        let p = WalkPace {
            outdoors_ms: p.outdoors_ms * share,
            indoors_ms: p.indoors_ms * share,
        };
        we_sim::oracles::walk_minutes(
            graph,
            street,
            far,
            &p,
            &BTreeMap::new(),
            &Default::default(),
        )
        .unwrap()
    };
    let ratio = minutes(&own, 0.01) / minutes(&human_pace, 0.01);
    assert!((ratio - 1.0 / PACE).abs() < 1e-6, "{ratio}");
}

#[test]
pub(super) fn a_newcomer_has_the_speeds_of_his_own_body_before_his_first_moment() {
    let (mut e, run, _) = rainy_scene(true);
    let id = run.id;
    let who = people(&e)
        .into_iter()
        .find(|p| !run.scene.actors.contains_key(&ActorId::Person(*p)))
        .expect("a third person");
    e.scenes.insert(id, run);
    let body =
        e.st.people
            .get_mut(who)
            .and_then(|x| x.body.as_mut())
            .unwrap();
    body.posture = Posture::Stand;
    body.profile.age = 3.0;
    body.profile.swim = 90.0;
    body.pain = 50.0;
    e.admit(id, who).unwrap();
    let a = &e.scenes[&id].scene.actors[&ActorId::Person(who)];
    assert_eq!(
        (a.pain, a.needs.is_some()),
        (0.5, true),
        "his state comes in with him"
    );
    // Not the figures of the bare actor sheet (1.4, 4.0 and 0.8 m/s): a toddler walks 0.9 m/s
    // at most, and this one swims well.
    let (walk, run, swim) = (a.walk_ms.unwrap(), a.run_ms.unwrap(), a.swim_ms.unwrap());
    assert!(walk > 0.0 && walk < 0.9, "{walk}");
    assert!(run > 0.0 && run < 4.0, "{run}");
    assert!(swim > 0.8, "{swim}");
}

#[test]
pub(super) fn who_lies_in_the_scene_crawls_though_his_body_row_stands() {
    let (e, mut run, me) = rainy_scene(true);
    let at = run.next_time();
    dry_day(&mut run);
    let speeds = |run: &mut SceneRun, posture: Posture| {
        run.scene.actors.get_mut(&me).unwrap().posture = posture;
        e.load_speeds(&mut run.scene, run.site, at);
        let a = &run.scene.actors[&me];
        (a.walk_ms.unwrap(), a.run_ms.unwrap())
    };
    let (_, up) = speeds(&mut run, Posture::Stand);
    let (walk, down) = speeds(&mut run, Posture::LieDown);
    let b =
        e.st.people
            .get(me.person().unwrap())
            .unwrap()
            .body
            .as_ref()
            .unwrap();
    assert_eq!(b.posture, Posture::Stand);
    assert_eq!(walk, down, "one crawl speed");
    assert!(down > 0.0 && down < up, "{down} vs {up}");
}

#[test]
pub(super) fn a_dry_room_is_walked_as_a_floor_and_not_as_earth() {
    use we_body::locomotion::{speed_ms, Gait, Ground, MoveEnv};
    let (e, mut run, me) = rainy_scene(false);
    assert!(run.scene.indoors);
    let at = run.next_time();
    dry_day(&mut run);
    let pid = me.person().unwrap();
    let b = e.st.people.get(pid).unwrap().body.as_ref().unwrap();
    let load_kg = we_sim::gear::gear_kg(&e.st, pid);
    let mover = b.mover_view(load_kg, &e.st.step_ctx(pid, at), &e.or.body);
    let on = |ground: Ground| {
        let env = MoveEnv {
            ground,
            lux: Some(1000.0),
            ..MoveEnv::default()
        };
        Some(speed_ms(&mover, Gait::Walk, &env, &e.or.body))
    };
    let step = act("step");
    e.load_speeds(&mut run.scene, run.site, at);
    assert_eq!(run.scene.actors[&me].walk_ms, on(Ground::Floor));
    let room_s = act_seconds(&e, &run, me, &step, at);
    // The same dry, level, lit point in the open is earth.
    run.scene.indoors = false;
    run.scene.light = Light::Outdoor;
    e.load_speeds(&mut run.scene, run.site, at);
    assert_eq!(run.scene.actors[&me].walk_ms, on(Ground::Dirt));
    assert!(on(Ground::Dirt) < on(Ground::Floor));
    assert!(act_seconds(&e, &run, me, &step, at) > room_s);
}

#[test]
pub(super) fn rain_starts_with_a_sound_and_snow_does_not() {
    // Whether the scene hears rain start when this precipitation begins at this air temperature.
    let heard = |air_c: f64, precip_mm_h: f64, snow_mm_h: f64| {
        let mut e = bare(65, 3, |c| {
            let w = c.bare_weather.as_mut().unwrap();
            (w.air_c, w.precip_mm_h, w.snow_mm_h) = (air_c, precip_mm_h, snow_mm_h);
        });
        let p = people(&e);
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let mut run = e.scenes.remove(&id).unwrap();
        let at = run.next_time();
        run.amb.rain = Some(false);
        let mut inbox = BTreeMap::new();
        e.ambient(&mut run, id, at, &mut inbox);
        let rain = |h: &HeardRaw| h.item.sound == Some(SoundKind::Rain);
        let sound = inbox.values().any(|i| i.heard.iter().any(rain));
        let code = run.codes.iter().any(|k| k == "weather.rain_start");
        assert_eq!(sound, code, "{air_c} C, {precip_mm_h} mm/h");
        code
    };
    assert!(heard(10.0, 2.0, 0.0));
    assert!(!heard(-10.0, 2.0, 0.0), "a sample without a split");
    assert!(!heard(-10.0, 2.0, 1.95), "a sample with its own split");
    // The trace of rain in a heavy snowfall is above the threshold, but the hour is snow.
    assert!(!heard(-1.0, 4.0, 3.8), "a heavy snowfall");
    // Sleet: the rain part is loud enough.
    assert!(heard(1.0, 2.0, 1.0));
}

#[test]
pub(super) fn body_events_give_the_cues_of_the_perception_rules() {
    use crate::moment::BodyCue;
    let at = Instant::default();
    for (kind, cause, want) in [
        (BodyEventKind::Vomit, None, Some(BodyCue::Vomit)),
        (BodyEventKind::Seizure, None, Some(BodyCue::Seizure)),
        (BodyEventKind::Faint, None, Some(BodyCue::Faint)),
        (BodyEventKind::FellAsleep, None, Some(BodyCue::FellAsleep)),
        (
            BodyEventKind::Woke,
            Some(Cause::BloodLoss),
            Some(BodyCue::ComesTo),
        ),
        (
            BodyEventKind::Woke,
            Some(Cause::Sound),
            Some(BodyCue::WokeSleep),
        ),
        (BodyEventKind::Woke, None, Some(BodyCue::WokeSleep)),
        // A kind with a payload has a plain key and is no cue.
        (BodyEventKind::Shock { class: 2 }, None, None),
    ] {
        let e = BodyEvent {
            kind,
            cause,
            at,
            at_s: 0.0,
        };
        let (code, why) = body_event_codes(&e);
        assert_eq!(moment::body_cue(&code, why.as_deref()), want, "{e:?}");
    }
    let shock = BodyEvent {
        kind: BodyEventKind::Shock { class: 2 },
        cause: Some(Cause::BloodLoss),
        at,
        at_s: 0.0,
    };
    assert_eq!(
        body_event_codes(&shock),
        ("shock".to_string(), Some("blood_loss".to_string()))
    );
}
