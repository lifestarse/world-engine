use super::fixture::{bare, lame_leg, open, people};
use super::*;
use crate::control::Pending;
use we_body::types::{BodyEvent, BodyEventKind, Cause};
use we_contracts::scales::{ItemKind, Posture, Surface};
use we_core::record::MemStore;

/// A bare world with rain falling (mud from 5 mm in the ground's window) and a scene of two
/// people on the street (or in the home of the first), taken out of the engine as in the moment
/// loop; the first is about 30 (the person nearest that age), stands and carries nothing.
fn rainy_scene(on_street: bool) -> (Engine<MemStore>, SceneRun, ActorId) {
    let mut e = bare(65, 3, |c| {
        c.bare_weather.as_mut().unwrap().precip_mm_h = 3.0
    });
    e.or.cfg.mud_rain_mm = Some(5.0);
    let mut cast = people(&e);
    let off = |p: &PersonId| {
        let body = e.st.people.get(*p).and_then(|x| x.body.as_ref());
        (body.unwrap().profile.age - 30.0).abs()
    };
    cast.sort_by(|a, b| off(a).total_cmp(&off(b)).then(a.cmp(b)));
    let me = ActorId::Person(cast[0]);
    let graph = e
        .graphs
        .values()
        .find(|g| g.home_of.contains_key(&cast[0]))
        .unwrap();
    let place = if on_street {
        graph.street
    } else {
        graph.home_of[&cast[0]]
    };
    assert!(crate::engine::put(&mut e.st, me, place));
    strip(&mut e, cast[0]);
    let id = open(
        &mut e,
        SceneKind::Daily,
        &[(cast[0], None), (cast[1], None)],
    );
    let mut run = e.scenes.remove(&id).unwrap();
    assert_eq!(run.scene.light == Light::Outdoor, on_street);
    let p = e.st.people.get_mut(cast[0]).unwrap();
    p.body.as_mut().unwrap().posture = Posture::Stand;
    run.scene.actors.get_mut(&me).unwrap().posture = Posture::Stand;
    (e, run, me)
}

/// Takes everything from a person: the things on him and what he counts.
fn strip(e: &mut Engine<MemStore>, who: PersonId) {
    let on_him: Vec<ItemId> =
        e.st.items
            .carried(ActorId::Person(who))
            .into_iter()
            .map(|i| i.id)
            .collect();
    for i in on_him {
        e.st.remove_item(i);
    }
    e.st.people.get_mut(who).unwrap().econ.stock.0.clear();
    assert_eq!(we_sim::gear::gear_kg(&e.st, who), 0.0);
}

/// Puts 27 kg of mail on a person, in the world and in the open scene he is in.
fn load_with_mail(e: &mut Engine<MemStore>, run: &mut SceneRun, me: ActorId) {
    let pid = me.person().unwrap();
    let mail = we_contracts::keys::GoodId::new("mail").unwrap();
    e.st.people
        .get_mut(pid)
        .unwrap()
        .econ
        .stock
        .0
        .insert(mail, 3);
    assert_eq!(we_sim::gear::materialize_items(&mut e.st, pid), (3, 0));
    e.load_gear(&mut run.scene, me);
    assert!((run.scene.load_kg(&e.st, me) - 27.0).abs() < 1e-9);
}

fn act(verb: &str) -> Pending {
    Pending {
        kind: MenuKind::World {
            verb: verb.into(),
            target: None,
        },
        say: None,
        to: None,
    }
}

/// s06 3.23: a draw and a stow in a scene take the hands of the world's body: cold ones are slower.
#[test]
fn cold_hands_draw_and_stow_slower_in_a_scene() {
    const KNIFE: ItemId = ItemId(1_000_000);
    // The seconds of the action, by the body table and by the scene.
    let seconds = |action: ActionId, exposure: f64| -> (f64, f64) {
        let (mut e, mut run, me) = rainy_scene(false);
        let pid = me.person().unwrap();
        let body = e.st.people.get_mut(pid).unwrap().body.as_mut().unwrap();
        body.thermal.hand_exposure = exposure;
        let mut knife = SceneItem::new(KNIFE, "knife", ItemKind::Weapon, 0.3);
        knife.holder = Some(me);
        knife.slot = Some(PersonSlot::Bag);
        let x = run.scene.actors.get_mut(&me).unwrap();
        x.hands = vec![None, None];
        if action == ActionId::Stow {
            knife.slot = Some(PersonSlot::Hand);
            x.hands[0] = Some(KNIFE);
            run.scene.touch.origin.insert(KNIFE, PersonSlot::Bag);
        }
        run.scene.items.insert(KNIFE, knife);
        let at = run.next_time();
        let ctx = e.st.step_ctx(pid, at);
        let body = e.st.people.get(pid).unwrap().body.as_ref().unwrap();
        let ground = we_body::locomotion::MoveEnv::default();
        let view = body.timing_view(0.0, &ground, 240.0, &ctx, &e.or.body);
        let key = if action == ActionId::Stow {
            "stow:bag"
        } else {
            "draw:bag"
        };
        let table = we_body::timing::item_seconds(key, &view, &e.or.body).unwrap();
        let id = run.id;
        let knife = Target::Item(KNIFE);
        let r = e.apply_link(
            &mut run,
            id,
            me,
            action,
            &knife,
            None,
            None,
            &mut Vec::new(),
        );
        assert!(!r.unwrap().refused, "{action:?}");
        // Longer than a moment of 6 s: the rest is what the hands still have to do.
        let left = run.scene.touch.hand[&KNIFE].ready_s.unwrap();
        (table, left + run.scene.step_s)
    };
    for action in [ActionId::Draw, ActionId::Stow] {
        let (warm_table, warm) = seconds(action, 0.0);
        let (cold_table, cold) = seconds(action, 1.0);
        assert!(
            (warm - warm_table).abs() < 1e-9,
            "{action:?}: {warm}, not {warm_table}"
        );
        assert!(
            (cold - cold_table).abs() < 1e-9,
            "{action:?}: {cold}, not {cold_table}"
        );
        assert!(
            warm >= 8.0 && cold > 1.5 * warm,
            "{action:?}: {warm} -> {cold}"
        );
    }
}

/// `Engine::pending_seconds` with the outside read for this act alone.
fn act_seconds(e: &Engine<MemStore>, run: &SceneRun, a: ActorId, p: &Pending, at: Instant) -> f64 {
    e.pending_seconds(run, a, p, at, || {
        we_sim::sky::outside_body_env_at(&e.st, &e.or, run.site, run.spec.place, at)
    })
}

/// Level dry ground in daylight at the scene's own point.
fn dry_day(run: &mut SceneRun) {
    let point = run.scene.env.as_mut().expect("a bare scene has an env");
    point.lux = 1000.0;
    point.ground.slope_deg = 0.0;
    point.ground.surface = Surface::Dry;
}

/// The body tick of the next moment, in which nobody does anything.
fn idle_tick(e: &mut Engine<MemStore>, run: &mut SceneRun) {
    let (id, at, began) = (run.id, run.next_time(), run.scene.present());
    e.body_tick(
        run,
        id,
        at,
        at.saturating_add(Span::seconds(6)),
        &began,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &Moves::new(),
        &BTreeMap::new(),
        &mut BTreeMap::new(),
    );
}

#[test]
fn a_step_is_timed_on_the_scene_ground_or_else_on_the_ground_outside() {
    let (mut e, mut run, me) = rainy_scene(true);
    let at = run.next_time();
    let step = act("step");
    dry_day(&mut run);
    let dry = act_seconds(&e, &run, me, &step, at);
    assert!(dry > 0.0 && dry < 60.0, "{dry}");
    // Without a point of its own the scene lies on the ground outside: mud in this rain.
    run.scene.env = None;
    let mud = act_seconds(&e, &run, me, &step, at);
    assert!(mud > dry && mud < 60.0, "{mud} vs {dry}");
    // Without the owner's threshold the same rain makes no mud (s01 3.9).
    e.or.cfg.mud_rain_mm = None;
    let undecided = act_seconds(&e, &run, me, &step, at);
    assert!(undecided < mud, "{undecided} vs {mud}");
    // Without weather nothing is known of the ground: no mud is made up.
    e.or.weather = None;
    assert_eq!(act_seconds(&e, &run, me, &step, at), undecided);
}

#[test]
fn a_body_tick_on_the_undecided_ground_outside_is_a_gap() {
    for on_street in [true, false] {
        let (mut e, mut run, _) = rainy_scene(on_street);
        e.or.cfg.mud_rain_mm = None;
        run.scene.env = None;
        let seen = |e: &Engine<MemStore>| {
            e.st.gaps.seen().any(|(c, about)| {
                c.as_str() == we_sim::sky::MUD_GAP && about == Some(crate::upkeep::MUD_ABOUT)
            })
        };
        assert!(!seen(&e), "the scene opened with a threshold");
        idle_tick(&mut e, &mut run);
        assert_eq!(
            seen(&e),
            on_street,
            "the mud outside is not on the floor of a room"
        );
    }
}

#[test]
fn a_body_tick_in_frost_leaves_the_snow_outside_undecided() {
    for (on_street, air_c, want) in [
        (true, -10.0, true),
        (false, -10.0, false),
        (true, 10.0, false),
    ] {
        let (mut e, mut run, _) = rainy_scene(on_street);
        let dry = we_sim::oracles::WeatherSample {
            air_c,
            rh: 0.6,
            wind_m_s: 1.0,
            cloud: 0.4,
            precip_mm_h: 0.0,
            snow_mm_h: 0.0,
            fog: false,
        };
        e.or.weather = Some(std::sync::Arc::new(crate::genesis::ConstWeather(dry)));
        run.scene.env = None;
        let seen = |e: &Engine<MemStore>| {
            e.st.gaps.seen().any(|(c, about)| {
                c.as_str() == we_sim::sky::SNOW_GAP && about == Some(crate::upkeep::SNOW_ABOUT)
            })
        };
        assert!(!seen(&e), "the scene opened in the rain");
        idle_tick(&mut e, &mut run);
        assert_eq!(seen(&e), want, "street {on_street}, {air_c} C");
    }
}

/// Without weather the known slope of the site still slows a scene on it.
#[test]
fn a_street_on_a_hill_without_weather_keeps_its_slope() {
    use we_core::id::WorldSeed;
    let (mut e, mut run, me) = rainy_scene(true);
    let at = run.next_time();
    run.scene.env = None;
    e.or.weather = None;
    let walk = |e: &Engine<MemStore>, run: &mut SceneRun| {
        e.load_speeds(&mut run.scene, run.site, at);
        run.scene.actors[&me].walk_ms.unwrap()
    };
    let level = walk(&e, &mut run);
    let cosmos = we_cosmos::PlanetCosmosService::new(we_cosmos::CosmosConfig {
        subdiv: 2,
        planet_cache: 2,
        card_cache: 256,
        ..we_cosmos::CosmosConfig::default()
    })
    .expect("cosmos");
    let genesis = cosmos
        .try_genesis_world(WorldSeed(1), &we_contracts::genesis::GenesisSpec::default())
        .expect("a genesis planet");
    let model = std::sync::Arc::new(we_cosmos::assemble(&cosmos, &genesis).expect("model"));
    let planet = &model.planet;
    let (lat, lon) = (0..planet.n_cells() as u32)
        .filter_map(|i| planet.cell(i).ok())
        .filter(|c| c.land)
        .map(|c| (c.lat, c.lon))
        .find(|&(lat, lon)| {
            planet
                .gradient(lat, lon, 1.0)
                .is_ok_and(|g| g.slope_deg > 0.0)
        })
        .expect("sloping land");
    let site = e.st.sites.get_mut(run.site).unwrap();
    (site.lat, site.lon) = (lat, lon);
    e.or.model = Some(model);
    let hill = walk(&e, &mut run);
    assert!(hill > 0.0 && hill < level, "{hill} vs {level}");
}

/// A fight opens on the ground and in the light the scene is walked in: one rule for both.
#[test]
fn a_fight_moves_on_the_ground_the_scene_is_walked_on() {
    for on_street in [true, false] {
        let (e, mut run, me) = rainy_scene(on_street);
        for (slope_deg, surface) in [
            (0.0, Surface::Dry),
            (12.0, Surface::Dry),
            (0.0, Surface::Mud),
        ] {
            dry_day(&mut run);
            let ground = &mut run.scene.env.as_mut().unwrap().ground;
            (ground.slope_deg, ground.surface) = (slope_deg, surface);
            let b =
                e.st.people
                    .get(me.person().unwrap())
                    .unwrap()
                    .body
                    .as_ref()
                    .unwrap();
            let walked = ground_in(&run.scene, b, || unreachable!("the scene has a point"));
            let fought = we_links::fight::ScenePorts::of(&run.scene).ground;
            assert_eq!(fought, walked, "street {on_street}");
            let floor = walked.ground == we_body::locomotion::Ground::Floor;
            assert_eq!(floor, !on_street && surface == Surface::Dry);
        }
    }
}

#[test]
fn the_light_and_the_gear_set_the_speeds_of_the_cast() {
    let (mut e, mut run, me) = rainy_scene(true);
    let at = run.next_time();
    let speeds = |e: &Engine<MemStore>, run: &mut SceneRun| {
        e.load_speeds(&mut run.scene, run.site, at);
        let a = &run.scene.actors[&me];
        [a.walk_ms.unwrap(), a.run_ms.unwrap()]
    };
    dry_day(&mut run);
    let day = speeds(&e, &mut run);
    run.scene.env.as_mut().unwrap().lux = 0.5;
    let night = speeds(&e, &mut run);
    dry_day(&mut run);
    load_with_mail(&mut e, &mut run, me);
    let loaded = speeds(&e, &mut run);
    for i in 0..2 {
        assert!(night[i] > 0.0 && night[i] < day[i], "{night:?} vs {day:?}");
        assert!(
            loaded[i] > 0.0 && loaded[i] < day[i],
            "{loaded:?} vs {day:?}"
        );
    }
}

/// A scene in the home of the first of two people, each with a controller.
fn driven_scene() -> (
    Engine<MemStore>,
    SceneId,
    [(ActorId, we_contracts::keys::ControllerId); 2],
) {
    let (mut e, run, me) = rainy_scene(false);
    let other = run.scene.actors.keys().copied().find(|a| *a != me).unwrap();
    let id = run.id;
    e.scenes.insert(id, run);
    let driven = [me, other].map(|a| {
        let who = a.person().unwrap();
        (
            a,
            e.attach(who, crate::control::ControlMode::External)
                .unwrap(),
        )
    });
    for (a, _) in driven {
        assert!(e.scenes[&id].scene.actors[&a].able(), "{a:?}");
    }
    (e, id, driven)
}

/// All of `who` pick the way to the street in the same moment, which is then resolved.
/// Returns the causes of the moves that failed.
fn leave_together(
    e: &mut Engine<MemStore>,
    id: SceneId,
    who: &[(ActorId, we_contracts::keys::ControllerId)],
) -> BTreeMap<ActorId, String> {
    let to = e.graphs[&e.scenes[&id].site].street;
    for (_, c) in who {
        e.sessions.get_mut(c).unwrap().pending = Some(Pending {
            kind: MenuKind::Leave { to },
            say: None,
            to: None,
        });
    }
    e.resolve_moment(id).unwrap();
    e.commit_input().unwrap();
    let events = e.god().events_of::<WorldEvent>().unwrap();
    events
        .into_iter()
        .filter_map(|w| match w {
            WorldEvent::MoveFailed { actor, cause, .. } => Some((actor, cause)),
            _ => None,
        })
        .collect()
}

/// Who cannot walk stays in the scene he wants to leave, and is told so (DECISIONS.md 54).
#[test]
fn who_cannot_walk_does_not_leave_the_scene() {
    use crate::control::ControlMode;
    for lame in [false, true] {
        let mut e = bare(65, 3, |_| {});
        let p = people(&e);
        let me = ActorId::Person(p[0]);
        let c = e.attach(p[0], ControlMode::External).unwrap();
        if lame {
            lame_leg(&mut e, p[0]);
        }
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let here = e.st.whereabouts.place_of(me);
        e.run_until_decision(Span::minutes(30)).unwrap();
        e.observe(c).unwrap();
        let leave = e.sessions[&c]
            .menu
            .iter()
            .find(|m| matches!(m.kind, MenuKind::Leave { .. }))
            .expect("an exit")
            .id;
        e.submit(c, we_contracts::control::Intent::pick(leave))
            .unwrap();
        assert_eq!(e.st.whereabouts.place_of(me) == here, lame);
        assert_eq!(
            e.st.people.get(p[0]).unwrap().scene_held,
            lame.then_some(id)
        );
        let failed = e.god().events_of::<WorldEvent>().unwrap().into_iter().any(|w| {
            matches!(w, WorldEvent::MoveFailed { actor, cause, .. } if actor == me && cause == "exit.cannot_walk")
        });
        assert_eq!(failed, lame);
        let refused = e.sessions[&c].inbox.results.iter().any(|v| {
            v.verb.as_str() == "leave"
                && v.feel == Feel::Refused
                && v.refusal == Some(RefuseReason::BodyPosture)
        });
        assert_eq!(refused, lame);
        if lame {
            // He is still in the scene with all his body: seen, stepped and asked again.
            let run = &e.scenes[&id];
            assert!(run.scene.actors[&me].pos.is_some());
            assert!(run.scene.present().contains(&me));
            let next = run.next_time();
            assert_eq!(
                e.st.people.get(p[0]).unwrap().cursor,
                next,
                "his body lived the moment"
            );
            e.run_until_decision(Span::minutes(1)).unwrap();
            assert!(e.waiting().contains(&c), "his next decision is awaited");
        }
    }
}

/// Refused the exit, a person the scene does not turn on is no ghost in it: he keeps his place on
/// the arena, is present and can act.
#[test]
fn who_cannot_walk_and_is_not_the_lead_stays_on_the_arena() {
    let (mut e, id, [lead, other]) = driven_scene();
    assert_eq!(e.scenes[&id].spec.cast[0].actor, lead.0);
    lame_leg(&mut e, other.0.person().unwrap());
    let failed = leave_together(&mut e, id, &[other]);
    assert_eq!(
        failed.get(&other.0).map(String::as_str),
        Some("exit.cannot_walk")
    );
    assert_eq!(
        e.st.people
            .get(other.0.person().unwrap())
            .unwrap()
            .scene_held,
        Some(id)
    );
    let s = &e.scenes[&id].scene;
    assert!(s.actors[&other.0].pos.is_some());
    assert!(
        !s.space.exited.contains(&other.0),
        "the door did not count him"
    );
    assert!(s.present().contains(&other.0) && s.actors[&other.0].able());
}

/// The water a sound person cannot swim in is not a leg that carries nobody.
#[test]
fn who_cannot_swim_leaves_deep_water_and_who_cannot_walk_does_not() {
    use we_contracts::keys::PropKey;
    for lame in [false, true] {
        let (mut e, id, [me, _]) = driven_scene();
        let who = me.0.person().unwrap();
        e.st.people
            .get_mut(who)
            .and_then(|x| x.body.as_mut())
            .unwrap()
            .profile
            .swim = 0.0;
        if lame {
            lame_leg(&mut e, who);
        }
        let mut run = e.scenes.remove(&id).unwrap();
        run.scene.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt {
            depth_m: 3.0,
            flow_ms: 0.0,
            flow_to: Some(we_core::units::Compass::new(0.0)),
            temp_c: Some(18.0),
            temp_gap: None,
            temp_hours_needed: None,
            bottom: PropKey::new("sand").unwrap(),
            kind: PropKey::new("lake").unwrap(),
            wade: we_contracts::scales::WadeLevel::Swim,
            lake_depth_m: None,
            temp_window_full: true,
        });
        let at = run.next_time();
        e.load_speeds(&mut run.scene, run.site, at);
        assert_eq!(
            run.scene.actors[&me.0].walk_ms,
            Some(0.0),
            "he does not swim"
        );
        e.scenes.insert(id, run);
        let failed = leave_together(&mut e, id, &[me]);
        assert_eq!(e.st.people.get(who).unwrap().scene_held, lame.then_some(id));
        assert_eq!(
            failed.get(&me.0).map(String::as_str),
            lame.then_some("exit.cannot_walk")
        );
    }
}

/// Who never goes through the door does not hold it against the others.
#[test]
fn who_cannot_walk_does_not_hold_the_door_against_a_healthy_leaver() {
    let (mut e, id, [me, other]) = driven_scene();
    lame_leg(&mut e, me.0.person().unwrap());
    let failed = leave_together(&mut e, id, &[me, other]);
    let want = BTreeMap::from([(me.0, "exit.cannot_walk".to_string())]);
    assert_eq!(failed, want);
    let held = |a: ActorId| e.st.people.get(a.person().unwrap()).unwrap().scene_held;
    assert_eq!((held(me.0), held(other.0)), (Some(id), None));
}

/// Who faints in the moment he chose to leave does not walk out (DECISIONS.md 68): he lies where he
/// stood, in the scene and in the world, and is told that he got nowhere. The faint comes from the
/// body, after the links had let him through the door. With a little more blood in him he is gone.
#[test]
fn who_faints_in_the_moment_of_leaving_stays() {
    use we_body::bleeding::FAINT_SHARE;
    use we_body::types::{LocCause, Wound};
    use we_contracts::scales::WoundKind;
    use we_core::scale::BodyPart;
    // The wound takes 60 ml in the moment of 6 s.
    for (short_l, faints) in [(0.03, true), (0.3, false)] {
        let (mut e, id, [me, other]) = driven_scene();
        // Nobody presses on his wound.
        e.sessions.get_mut(&other.1).unwrap().pending = Some(Pending {
            kind: MenuKind::Wait,
            say: None,
            to: None,
        });
        let who = me.0.person().unwrap();
        let here = e.st.whereabouts.place_of(me.0).unwrap();
        let now = e.st.now;
        let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
        b.blood.lost_l = FAINT_SHARE * b.blood_volume_l() - short_l;
        b.wounds.push(Wound::new(
            we_core::id::WoundId(1),
            BodyPart::LeftArm,
            WoundKind::Cut,
            5,
            600.0,
            now,
        ));
        assert!(!e.cannot_walk(me.0, now), "his legs carry him");
        let end = e.scenes[&id].time_of(1);
        let failed = leave_together(&mut e, id, &[me]);
        assert_eq!(
            e.st.people.get(who).unwrap().cursor,
            end,
            "his body lived the moment"
        );
        let body = e.st.people.get(who).unwrap().body.as_ref().unwrap();
        assert_eq!(
            body.vit.loc_cause,
            faints.then_some(LocCause::BloodLoss),
            "the set-up"
        );
        assert_eq!(
            e.st.people.get(who).unwrap().scene_held,
            faints.then_some(id)
        );
        assert_eq!(e.st.whereabouts.place_of(me.0) == Some(here), faints);
        assert_eq!(
            failed.get(&me.0).map(String::as_str),
            faints.then_some("exit.senseless")
        );
        let left = e
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .into_iter()
            .any(|w| matches!(w, WorldEvent::ActorLeft { actor, .. } if actor == me.0));
        assert_eq!(left, !faints);
        if faints {
            let s = &e.scenes[&id].scene;
            assert!(
                s.pos(me.0).is_some() && !s.space.exited.contains(&me.0),
                "he lies on the arena"
            );
            let view = e.sessions[&me.1].inbox.results.last().expect("a view");
            assert_eq!(
                (view.verb.as_str(), view.feel, view.refusal),
                ("leave", Feel::Stopped, Some(RefuseReason::BodyDown))
            );
        }
    }
}

/// w3 3.12.4: who runs off the arena lives the moment he runs in, though he is gone from it before the
/// bodies are stepped. The scene still holds him, but the moments after it are not his.
#[test]
fn who_runs_off_the_arena_lives_that_moment_and_no_later_one() {
    let (mut e, id, [me, other]) = driven_scene();
    let run = e.scenes.get_mut(&id).unwrap();
    let end = run.time_of(1);
    let edge = we_core::geo::Xy {
        x: 0.1,
        y: run.scene.side_m / 2.0,
    };
    run.scene.set_pos(other.0, edge);
    run.scene.actors.get_mut(&other.0).unwrap().run_ms = Some(3.0);
    for next in ["flee", "wait"] {
        for (c, verb) in [(me.1, "wait"), (other.1, next)] {
            e.sessions.get_mut(&c).unwrap().pending = Some(act(verb));
        }
        e.resolve_moment(id).unwrap();
        assert_eq!(
            e.scenes[&id].scene.present(),
            vec![me.0],
            "{next}: he is off the arena"
        );
        let p = e.st.people.get(other.0.person().unwrap()).unwrap();
        assert_eq!((p.scene_held, p.cursor), (Some(id), end), "{next}");
    }
}

/// Two at once are more than the door of a home lets through in a moment: they stay and are told.
#[test]
fn who_is_held_at_the_exit_stays_and_is_told() {
    let (mut e, id, driven) = driven_scene();
    let failed = leave_together(&mut e, id, &driven);
    for (a, c) in driven {
        assert_eq!(failed.get(&a).map(String::as_str), Some("exit.held"));
        assert_eq!(
            e.st.people.get(a.person().unwrap()).unwrap().scene_held,
            Some(id)
        );
        assert!(e.scenes[&id].scene.present().contains(&a));
        let told: Vec<&OutcomeView> = e.sessions[&c]
            .inbox
            .results
            .iter()
            .filter(|v| v.verb.as_str() == "leave")
            .collect();
        assert_eq!(told.len(), 1, "{told:?}");
        let at_the_door = (Feel::Stopped, Some(RefuseReason::ExitHeld));
        assert_eq!((told[0].feel, told[0].refusal), at_the_door);
    }
}

mod refused_acts;

mod timing_and_speeds;

#[test]
fn co_fed_scene_faint_survives_follow_body_and_comes_to_below_one() {
    let (mut e, mut run, me) = rainy_scene(true);
    let pid = me.person().unwrap();
    let id = run.id;
    let step_s = run.scene.step_s;
    let at = run.next_time();
    e.st.people.get_mut(pid).unwrap().cursor = at;
    run.scene.fire.fed.insert(me, 1.3);
    e.body_tick(&mut run, id, at, at + we_core::time::Span::seconds(step_s as i64), &[me], &BTreeMap::new(), &BTreeMap::new(), &Moves::new(), &BTreeMap::new(), &mut BTreeMap::new());
    let b = e.st.people.get(pid).unwrap().body.as_ref().unwrap();
    assert_eq!(b.vit.loc_cause, Some(we_body::types::LocCause::Co), "body fainted from CO");
    assert!(run.scene.actors[&me].unconscious, "follow_body keeps the CO faint in the scene copy");

    let t1 = at + we_core::time::Span::seconds(step_s as i64);
    run.scene.fire.fed.insert(me, 0.4);
    e.body_tick(&mut run, id, t1, t1 + we_core::time::Span::seconds(step_s as i64), &[me], &BTreeMap::new(), &BTreeMap::new(), &Moves::new(), &BTreeMap::new(), &mut BTreeMap::new());
    assert!(e.st.people.get(pid).unwrap().body.as_ref().unwrap().vit.conscious(), "body came to below FED 1");
    assert!(!run.scene.actors[&me].unconscious);
}

#[test]
fn scene_body_tick_has_no_second_doze_roll() {
    let (mut e, mut run, me) = rainy_scene(true);
    let pid = me.person().unwrap();
    let id = run.id;
    let step_s = run.scene.step_s;
    let at = run.next_time();
    // Tired awake body so a doze chance exists; the manual body step is the reference of one roll.
    for p in [e.st.people.get_mut(pid).unwrap()] {
        let b = p.body.as_mut().unwrap();
        b.needs.sleep.s0 = 9.0 * 3600.0;
        b.needs.sleep.since = 9.0 * 3600.0 / 60.0;
        b.posture = Posture::Sit;
    }
    e.st.people.get_mut(pid).unwrap().cursor = at;
    let mut manual = e.st.people.get(pid).unwrap().body.clone().unwrap();
    let t_end = at + we_core::time::Span::seconds(step_s as i64);
    let ctx = e.st.step_ctx(pid, t_end);
    manual.step(step_s as f64, &crate::scene::body_env_in(&run.scene, &manual, || we_contracts::body::BodyEnv::default()), &we_body::body::BodyAction { posture: Some(Posture::Sit), ..Default::default() }, &ctx, &e.or.body, &mut Vec::new());

    e.body_tick(&mut run, id, at, t_end, &[me], &BTreeMap::new(), &BTreeMap::new(), &Moves::new(), &BTreeMap::new(), &mut BTreeMap::new());
    let after = &e.st.people.get(pid).unwrap().body.as_ref().unwrap().needs.sleep;
    assert_eq!(after, &manual.needs.sleep, "body_tick adds no second doze roll beside Body::step");
}

#[test]
fn comes_to_cues_cover_shock_substance_and_asphyxia() {
    for c in ["shock", "substance", "asphyxia", "heatstroke", "blood_loss", "alcohol"] {
        assert_eq!(crate::moment::body_cue("woke", Some(c)), Some(crate::moment::BodyCue::ComesTo), "{c}");
    }
    assert_eq!(crate::moment::body_cue("woke", Some("rested")), Some(crate::moment::BodyCue::WokeSleep));
}
