//! Tests of visitors, sides, gear, wounds and patience of the cast, and of the light, weather, ground and ambient events of a scene.

use super::*;
use crate::config::EngineConfig;
use crate::engine::StopReason;
use crate::scene::fixture::{bare, lame_leg, open, open_with_step, people};
use crate::ControlMode;
use we_contracts::genesis::GenesisSpec;
use we_contracts::scales::DoorState;
use we_core::id::{EventSeq, WorldSeed};
use we_core::record::MemStore;
use we_sim::SimEvent;

#[test]
fn a_visitor_waits_at_a_closed_door_and_goes() {
    let mut e = bare(61, 5, |c| c.scene.guest_wait = 2);
    let p = people(&e);
    // Nobody lives on the street, so nobody opens its door himself.
    let id = open_at(&mut e, true);
    let place = e.scenes[&id].spec.place;
    e.st.marks
        .set_door(we_sim::marks::door_of(place), DoorState::Closed);
    {
        let run = e.scenes.get_mut(&id).unwrap();
        run.scene.door_xy = Some(Xy { x: 0.0, y: 1.0 });
        run.scene.door_open = false;
        run.world_seen.remove(&ActorId::Person(p[2]));
    }
    crate::engine::put(&mut e.st, ActorId::Person(p[2]), place);
    let wait = e.patience(p[2], &e.scenes[&id].cast_persons());
    assert!((1..=3).contains(&wait));
    e.arrivals(id);
    assert_eq!(e.scenes[&id].at_door.get(&ActorId::Person(p[2])), Some(&0));
    let outside = e.st.whereabouts.bound_for(ActorId::Person(p[2])).unwrap();
    let g = &e.graphs[&e.scenes[&id].site];
    assert!(
        outside != place && g.neighbours(place).iter().any(|(to, _)| *to == outside),
        "he stands in front of the door"
    );
    for w in 1..wait {
        e.arrivals(id);
        assert_eq!(e.scenes[&id].at_door.get(&ActorId::Person(p[2])), Some(&w));
    }
    e.arrivals(id);
    assert!(e.scenes[&id].at_door.is_empty());
    assert!(
        !e.scenes[&id].world_seen.contains(&ActorId::Person(p[2])),
        "he can come again"
    );
    assert_eq!(
        e.st.whereabouts.bound_for(ActorId::Person(p[2])),
        Some(outside),
        "gone, he is still outside"
    );
    // The door opened: the next arrival comes straight in as a visitor.
    e.scenes.get_mut(&id).unwrap().scene.door_open = true;
    e.st.marks
        .set_door(we_sim::marks::door_of(place), DoorState::Open);
    e.scenes
        .get_mut(&id)
        .unwrap()
        .world_seen
        .remove(&ActorId::Person(p[3]));
    crate::engine::put(&mut e.st, ActorId::Person(p[3]), place);
    e.arrivals(id);
    let run = &e.scenes[&id];
    assert!(run.visitors.contains(&ActorId::Person(p[3])));
    assert!(run.scene.actors.contains_key(&ActorId::Person(p[3])));
    assert_eq!(e.st.people.get(p[3]).unwrap().scene_held, Some(id));
}

#[test]
fn a_visitor_called_through_the_door_comes_in_and_greets() {
    let mut e = bare(61, 5, |c| c.scene.guest_wait = 4);
    let p = people(&e);
    let id = open_at(&mut e, true);
    let place = e.scenes[&id].spec.place;
    {
        let run = e.scenes.get_mut(&id).unwrap();
        run.scene.door_xy = Some(Xy { x: 0.0, y: 1.0 });
        run.scene.door_open = false;
        run.world_seen.remove(&ActorId::Person(p[2]));
    }
    crate::engine::put(&mut e.st, ActorId::Person(p[2]), place);
    e.arrivals(id);
    let v = ActorId::Person(p[2]);
    assert!(e.scenes[&id].at_door.contains_key(&v));
    // Words addressed to him through the closed door (w3 8.8).
    {
        let mut run = e.scenes.remove(&id).unwrap();
        let mut inbox = BTreeMap::new();
        let text = we_contracts::perception::SpeechText("Come in".into());
        e.utter(
            &mut run,
            id,
            ActorId::Person(p[0]),
            &text,
            we_contracts::scales::Volume::Normal,
            we_contracts::scales::SpeechAct::Call,
            Some(&we_contracts::scene::Addressee::Person(v)),
            None,
            false,
            &mut inbox,
        );
        assert!(run.called.contains(&v));
        e.scenes.insert(id, run);
    }
    e.arrivals(id);
    let run = &e.scenes[&id];
    assert!(run.at_door.is_empty() && run.called.is_empty());
    assert!(run.visitors.contains(&v) && run.greet.contains(&v));
}

#[test]
fn world_sides_fill_only_when_two_sides_exist() {
    let mut e = bare(63, 3, |_| {});
    let p = people(&e);
    let place = e.st.whereabouts.bound_for(ActorId::Person(p[0])).unwrap();
    let now = e.st.now;
    let mk = |sides: [Option<u64>; 2]| SceneSpec {
        key: SceneKey::new("t.sides").unwrap(),
        kind: SceneKind::Fight,
        place,
        start: now,
        step: Span::seconds(3),
        cast: (0..2)
            .map(|i| CastRole {
                actor: ActorId::Person(p[i]),
                tier: CastTier::Lead,
                side: sides[i].map(SideId),
                group: None,
                at_m: None,
                face_deg: None,
            })
            .collect(),
        ends: vec![],
        max_moments: 5,
        beats: vec![],
    };
    let given = mk([Some(1), Some(2)]);
    assert_eq!(e.with_world_sides(given.clone()), given);
    // One country, no units: no second side, the roles stay as they were.
    let none = mk([None, None]);
    for q in &p[..2] {
        assert!(e.st.people.get(*q).unwrap().ext.squad.is_none());
    }
    assert_eq!(e.with_world_sides(none.clone()), none);
    // Two units: two world sides, ids after the given ones, in key order.
    for (q, unit) in [(p[0], "u.alpha"), (p[1], "u.beta")] {
        e.st.people.get_mut(q).unwrap().ext.squad = Some(we_sim::polity::SquadMembership {
            unit: unit.into(),
            rank: we_sim::polity::Rank::Private,
            leader: q,
            enemy: we_core::id::PolityId(9),
            kit: false,
        });
    }
    let out = e.with_world_sides(none.clone());
    let sides: Vec<Option<SideId>> = out.cast.iter().map(|c| c.side).collect();
    assert_eq!(sides, vec![Some(SideId(1)), Some(SideId(2))]);
    // A given side keeps its id; the other unit gets the next one.
    let out = e.with_world_sides(mk([Some(5), None]));
    let sides: Vec<Option<SideId>> = out.cast.iter().map(|c| c.side).collect();
    assert_eq!(sides, vec![Some(SideId(5)), Some(SideId(6))]);
}

#[test]
fn the_world_makes_ambient_events_at_a_scene() {
    let mut e = bare(64, 3, |_| {});
    let p = people(&e);
    let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    let mut run = e.scenes.remove(&id).unwrap();
    let at = run.next_time();
    let (site, water) = (run.site, run.water);
    let mut c = std::mem::take(&mut run.envc);
    e.refresh_env(&mut run.scene, site, water, &mut c, at);
    assert!(
        run.scene.env.is_some(),
        "a bare world has a scene environment"
    );
    let mut inbox = BTreeMap::new();
    // The first reading only sets the state.
    e.ambient(&mut run, id, at, &mut inbox);
    assert!(!run.codes.iter().any(|k| k.starts_with("light.")));
    // Night before, day now: dawn.
    run.amb.day = Some(false);
    run.amb.rain = Some(true);
    e.ambient(&mut run, id, at, &mut inbox);
    assert!(run.codes.contains(&"light.dawn".to_string()));
    assert!(run.codes.contains(&"weather.rain_stop".to_string()));
    assert_eq!(run.amb.day, Some(true));
}

#[test]
fn a_bare_scene_without_weather_or_light_has_no_env_and_says_so() {
    let gaps = |f: fn(&mut EngineConfig)| {
        let mut e = bare(67, 3, f);
        let p = people(&e);
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let s = &e.scenes[&id].scene;
        let has_env = (s.env.is_some(), s.outside.is_some());
        let about: Vec<String> =
            e.st.gaps
                .seen()
                .filter(|(c, _)| c.as_str() == "world.scene.env")
                .map(|(_, about)| about.unwrap_or("").to_string())
                .collect();
        (has_env, about)
    };
    let row = |about: &[&str]| about.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(gaps(|_| {}), ((true, true), row(&[])));
    assert_eq!(
        gaps(|c| c.bare_weather = None),
        ((false, false), row(&["no weather sample"]))
    );
    assert_eq!(
        gaps(|c| c.bare_lux = None),
        ((false, false), row(&["no light"]))
    );
    let mut both = gaps(|c| {
        c.bare_weather = None;
        c.bare_lux = None;
    });
    both.1.sort();
    assert_eq!(
        both,
        ((false, false), row(&["no light", "no weather sample"]))
    );
}

/// On a planet a scene and a road of the same minute lie in the same light: the full sky (sun,
/// moons, stars) under the cloud and the fog of the hour (w1 3.27).
#[test]
fn the_light_of_a_planet_scene_is_the_light_of_its_roads() {
    let mut e = bare(69, 3, |_| {});
    let id = open_at(&mut e, true);
    let mut run = e.scenes.remove(&id).unwrap();
    let cosmos = we_cosmos::PlanetCosmosService::new(we_cosmos::CosmosConfig {
        subdiv: 2,
        planet_cache: 2,
        card_cache: 256,
        ..we_cosmos::CosmosConfig::default()
    })
    .expect("cosmos");
    let genesis = cosmos
        .try_genesis_world(
            we_core::id::WorldSeed(1),
            &we_contracts::genesis::GenesisSpec::default(),
        )
        .expect("a genesis planet");
    let model = std::sync::Arc::new(we_cosmos::assemble(&cosmos, &genesis).expect("model"));
    let wx = we_sim::EngineWeather::from_model(&model, e.st.epoch);
    // A foggy hour under an open sky, so that the fog and not the cloud makes the light.
    let first = wx.base.weather_hour_index(e.st.now);
    let planet = &model.planet;
    let (lat, lon, hour) = (0..planet.n_cells() as u32)
        .filter_map(|i| planet.cell(i).ok())
        .filter(|c| c.land && planet.gradient(c.lat, c.lon, 1.0).is_ok())
        .find_map(|c| {
            let p = we_sky::weather::engine::WeatherPoint::new(c.lat, c.lon);
            let rows = wx.engine.hours(p, first, 120 * 24).ok()?;
            let i = rows.iter().position(|h| h.fog && h.cloud < 0.9)?;
            Some((c.lat, c.lon, first + i as i64))
        })
        .expect("a foggy hour on land");
    let place = e.st.sites.get_mut(run.site).unwrap();
    (place.lat, place.lon) = (lat, lon);
    e.or.weather = Some(std::sync::Arc::new(wx.clone()));
    e.or.model = Some(model.clone());
    // The foggy hour and the day after it: fog and clear air, sun and night.
    for i in 0..24 {
        let start = wx.base.instant_of_weather_h((hour + i) as f64).unwrap();
        let at = start.saturating_add(Span::minutes(30));
        run.scene.outside = None;
        e.refresh_env(
            &mut run.scene,
            run.site,
            false,
            &mut EnvCache::default(),
            at,
        );
        let scene = run.scene.outside.as_ref().expect("an outside point").lux;
        let road = we_sim::sky::outside_body_env(&e.st, &e.or, run.site, at).lux;
        assert_eq!(Some(scene), road, "hour {i}");
        let h = wx.hour(lat, lon, at).unwrap();
        let sky = we_sky::light::sky_view(&model.sky, lat, lon, e.st.epoch.seconds(at)).unwrap();
        let lux = |fog: bool| we_sky::light::lux_outdoor(&sky, h.cloud, fog).unwrap();
        assert_eq!(scene, lux(h.fog), "hour {i}");
        if i == 0 {
            assert!(h.fog && scene < lux(false), "the fog dims the light");
        }
    }
}

/// A genesis planet for the scenes of a bare world.
fn planet_model() -> std::sync::Arc<we_cosmos::assembly::PlanetModel> {
    let cosmos = we_cosmos::PlanetCosmosService::new(we_cosmos::CosmosConfig {
        subdiv: 2,
        planet_cache: 2,
        card_cache: 256,
        ..we_cosmos::CosmosConfig::default()
    })
    .expect("cosmos");
    let genesis = cosmos
        .try_genesis_world(we_core::id::WorldSeed(1), &GenesisSpec::default())
        .expect("a genesis planet");
    std::sync::Arc::new(we_cosmos::assemble(&cosmos, &genesis).expect("model"))
}

/// A war of 0.30 years ago with 79 Tg of soot: 5.564 K below the climate now, on a planet of quiet skies.
fn war_winter(e: &Engine<MemStore>) -> std::sync::Arc<we_hazards::cataclysm::CataclysmWorld> {
    use we_hazards::cataclysm::{
        example_planet, years_of, CataclysmWorld, ForcedEventSpec, Kind, PlanetInput,
    };
    let quiet = PlanetInput {
        volcanoes: vec![],
        co2_bar: 0.0,
        glacial_sensitivity: 0.0,
        ..example_planet(3, 8e9, 48)
    };
    let war = ForcedEventSpec::new(Kind::NuclearWar, years_of(&e.st.epoch, e.st.now) - 0.30)
        .at(10.0, 20.0)
        .with_scale(5)
        .num("share_used", 1.0)
        .num("warheads", 1500.0)
        .num("warhead_kt", 100.0);
    std::sync::Arc::new(CataclysmWorld::new(1, quiet, vec![], vec![war]).expect("a war"))
}

/// The air of a scene, of a road and of the hour of a plot is one air, under the dust of a war too; open
/// water has lived in that air.
#[test]
fn a_scene_a_road_and_a_plot_lie_in_the_same_cold_air() {
    let mut e = bare(69, 3, |_| {});
    let id = open_at(&mut e, true);
    let mut run = e.scenes.remove(&id).unwrap();
    let model = planet_model();
    let planet = &model.planet;
    let clear = we_sim::EngineWeather::from_model(&model, e.st.epoch);
    let now = e.st.now;
    // An hour far from any rain.
    let calm = |lat: f64, lon: f64, at: Instant| {
        (-6..=6).all(|k| {
            clear
                .hour(lat, lon, at.saturating_add(Span::hours(k)))
                .is_some_and(|x| x.precip_mm == 0.0)
        })
    };
    let land = (0..planet.n_cells() as u32)
        .filter_map(|i| planet.cell(i).ok())
        .find(|c| {
            c.land
                && c.lat.abs() < 45.0
                && planet.gradient(c.lat, c.lon, 1.0).is_ok()
                && surround::hydro_of(planet, c.lat, c.lon).is_some_and(|h| {
                    we_environ::water::body_depth(&h, &planet.channel_law()).is_ok()
                })
                && (0..48).any(|h| calm(c.lat, c.lon, now.saturating_add(Span::hours(h))))
        })
        .expect("land with water and a dry hour in two days");
    let (lat, lon) = (land.lat, land.lon);
    let site = e.st.sites.get_mut(run.site).unwrap();
    (site.lat, site.lon) = (lat, lon);
    e.or.model = Some(model.clone());
    e.or.weather = Some(std::sync::Arc::new(clear.clone()));
    let warm = e.source_water_c(run.site, now);

    let war = war_winter(&e);
    e.or.cataclysm = Some(war.clone());
    e.or.weather = Some(std::sync::Arc::new(clear.clone().under(Some(war))));
    let mut dry = 0;
    for h in 0..48 {
        let at = now.saturating_add(Span::hours(h));
        run.scene.outside = None;
        e.refresh_env(
            &mut run.scene,
            run.site,
            false,
            &mut EnvCache::default(),
            at,
        );
        let scene = run.scene.outside.as_ref().expect("an outside point").air_c;
        let road = we_sim::sky::outside_body_env(&e.st, &e.or, run.site, at).air_c;
        assert_eq!(Some(scene), road, "hour {h}");
        let was = clear.hour(lat, lon, at).unwrap().temp_c;
        assert!(scene < was, "hour {h}: {scene} under {was}");
        // An hour far from any rain keeps the whole shift; the rain moves the hours around it.
        if calm(lat, lon, at) {
            dry += 1;
            assert!(
                (was - scene - 5.564).abs() < 0.1,
                "hour {h}: {was} -> {scene}"
            );
        }
    }
    assert!(dry > 0, "no dry hour in two days");
    let cold = e.source_water_c(run.site, now);
    let (warm, cold) = (
        warm.expect("water without the war"),
        cold.expect("water under the war"),
    );
    assert!(
        cold <= warm && (cold < warm || warm <= 0.0),
        "{cold} under {warm}"
    );
}

/// The flood of the hazard ledger stands in the scene at that place as long as it lasts, on the street and on
/// the floor of a room, and nowhere else.
#[test]
fn a_scene_in_a_flooded_street_stands_in_the_water() {
    use we_contracts::scales::{Surface, WadeLevel};
    for on_street in [true, false] {
        let mut e = bare(68, 3, |_| {});
        let id = open_at(&mut e, on_street);
        let mut run = e.scenes.remove(&id).unwrap();
        let (site, place, at) = (run.site, run.scene.place, e.st.now);
        let minute = e.st.sites.get(site).unwrap().ledger_minute(e.st.epoch, at);
        let elsewhere = e.graphs[&site].neighbours(place)[0].0;
        let put_flood = |e: &mut Engine<MemStore>, place: PlaceId| {
            let ledger = &mut e.st.sites.get_mut(site).unwrap().hazards;
            ledger.water = vec![we_hazards::local::FloodedPlace {
                event: "flood.test".into(),
                place,
                from: minute,
                until: minute + 30,
                depth_m: 2.0,
                flow_ms: 0.5,
            }];
        };
        let env = |e: &mut Engine<MemStore>, run: &mut SceneRun, at: Instant| {
            e.refresh_env(&mut run.scene, site, false, &mut EnvCache::default(), at);
            run.scene
                .env
                .clone()
                .expect("a bare world has an environment")
        };
        put_flood(&mut e, elsewhere);
        assert!(
            env(&mut e, &mut run, at).water.is_none(),
            "the water is next door"
        );
        put_flood(&mut e, place);
        let wet = env(&mut e, &mut run, at);
        let w = wet.water.as_ref().expect("the flood");
        assert_eq!(
            (w.depth_m, w.flow_ms, w.kind.as_str(), w.wade),
            (2.0, 0.5, "flood", WadeLevel::Swim)
        );
        assert_eq!(wet.ground.surface, Surface::ShallowWater);
        assert!(
            w.temp_c.is_none() && w.temp_gap.is_some(),
            "a bare world has no history of its weather"
        );
        assert!(
            run.scene.outside.as_ref().unwrap().water.is_none(),
            "the outside of the site stays dry"
        );
        let after = env(&mut e, &mut run, at.saturating_add(Span::minutes(30)));
        assert!(
            after.water.is_none() && after.ground.surface == Surface::Dry,
            "the water ran off"
        );
    }
}

/// Who has a point in the place, because he has not left it, is seated there; a point outside the arena is none.
#[test]
fn who_has_not_left_the_place_stands_where_he_stood() {
    let mut e = bare(62, 3, |_| {});
    let p = people(&e);
    let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    let spec = e.scenes[&id].spec.clone();
    let now = e.st.now;
    let (at, far) = (Xy { x: 1.0, y: 1.0 }, Xy { x: 400.0, y: 1.0 });
    e.st.whereabouts
        .relocate(ActorId::Person(p[0]), spec.place, Some(at), now);
    e.st.whereabouts
        .relocate(ActorId::Person(p[1]), spec.place, Some(far), now);
    let seats = e.seat_cast(&spec, None, 10.0);
    assert_eq!(seats[&ActorId::Person(p[0])].0, at);
    let other = seats[&ActorId::Person(p[1])].0;
    assert!(other.x <= 10.0 && other != far, "{other:?}");
}

/// Opens a daily scene of two people on the street or in the home of the first.
fn open_at(e: &mut Engine<we_core::record::MemStore>, on_street: bool) -> SceneId {
    let p = people(e);
    let graph = e
        .graphs
        .values()
        .find(|g| g.home_of.contains_key(&p[0]))
        .unwrap();
    let place = if on_street {
        graph.street
    } else {
        graph.home_of[&p[0]]
    };
    assert!(crate::engine::put(&mut e.st, ActorId::Person(p[0]), place));
    let id = open(e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    assert_eq!(e.scenes[&id].scene.light == Light::Outdoor, on_street);
    id
}

#[test]
fn rain_makes_mud_in_a_scene_only_from_the_decided_threshold() {
    use we_contracts::scales::Surface;
    // The surface outside the scene, and whether the undecided mud was reported.
    let ground = |on_street: bool, precip_mm_h: f64, mud_rain_mm: Option<f64>| {
        let mut e = bare(68, 3, |c| {
            c.bare_weather.as_mut().unwrap().precip_mm_h = precip_mm_h;
            c.sim.mud_rain_mm = mud_rain_mm;
        });
        let id = open_at(&mut e, on_street);
        let out = e.scenes[&id]
            .scene
            .outside
            .as_ref()
            .expect("an outside point");
        let gap =
            e.st.gaps
                .seen()
                .any(|(c, about)| c.as_str() == we_sim::sky::MUD_GAP && about == Some(MUD_ABOUT));
        (out.ground.surface, gap)
    };
    assert_eq!(ground(true, 3.0, None), (Surface::Dry, true));
    assert_eq!(
        ground(true, 0.0, None),
        (Surface::Dry, false),
        "no rain, nothing undecided"
    );
    assert_eq!(
        ground(true, 3.0, Some(5.0)),
        (Surface::Mud, false),
        "9 mm in the window"
    );
    assert_eq!(
        ground(true, 1.0, Some(5.0)),
        (Surface::Dry, false),
        "3 mm in the window"
    );
    // The outside point of a room lies in the same rain, but nobody there stands on that ground.
    assert_eq!(
        ground(false, 3.0, None),
        (Surface::Dry, false),
        "a room has a floor"
    );
    assert_eq!(
        ground(false, 3.0, Some(5.0)),
        (Surface::Mud, false),
        "the mud at the door"
    );
}

#[test]
fn frost_without_snow_in_the_window_leaves_the_snow_of_a_scene_undecided() {
    use we_contracts::scales::{Footing, Surface};
    let ground = |on_street: bool, air_c: f64, precip_mm_h: f64| {
        let mut e = bare(68, 3, |c| {
            let w = c.bare_weather.as_mut().unwrap();
            (w.air_c, w.precip_mm_h) = (air_c, precip_mm_h);
        });
        let id = open_at(&mut e, on_street);
        let out = e.scenes[&id]
            .scene
            .outside
            .as_ref()
            .expect("an outside point");
        let gap =
            e.st.gaps
                .seen()
                .any(|(c, about)| c.as_str() == we_sim::sky::SNOW_GAP && about == Some(SNOW_ABOUT));
        (out.ground.surface, out.ground.footing, gap)
    };
    let dry = (Surface::Dry, Footing::Good);
    assert_eq!(
        ground(true, -10.0, 0.0),
        (dry.0, dry.1, true),
        "older snow may lie"
    );
    assert_eq!(
        ground(true, 10.0, 0.0),
        (dry.0, dry.1, false),
        "no sign of snow"
    );
    let snow = (Surface::Snow, Footing::Poor, false);
    assert_eq!(ground(true, -10.0, 0.1), snow, "the snow is seen");
    assert_eq!(
        ground(false, -10.0, 0.0),
        (dry.0, dry.1, false),
        "a room has a floor"
    );
}

#[test]
fn the_ground_and_light_of_the_scene_set_the_seconds_of_a_step() {
    use we_contracts::scales::Surface;
    let mut e = bare(65, 3, |_| {});
    let p = people(&e);
    let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    e.st.people
        .get_mut(p[0])
        .and_then(|x| x.body.as_mut())
        .unwrap()
        .posture = we_contracts::scales::Posture::Stand;
    let mut run = e.scenes.remove(&id).unwrap();
    let at = run.next_time();
    let pending = |verb: &str| crate::control::Pending {
        kind: crate::control::MenuKind::World {
            verb: verb.into(),
            target: None,
        },
        say: None,
        to: None,
    };
    let mut secs = |verb: &str, slope_deg: f64, surface: Surface, lux: f64| {
        let env = run.scene.env.as_mut().expect("a bare scene has an env");
        env.ground.slope_deg = slope_deg;
        env.ground.surface = surface;
        env.lux = lux;
        e.pending_seconds(&run, ActorId::Person(p[0]), &pending(verb), at, || {
            unreachable!("the scene has its own point")
        })
    };
    let flat = secs("walk", 0.0, Surface::Dry, 1000.0);
    assert!(flat > 0.0 && flat < 60.0, "{flat}");
    for (what, s) in [
        ("hill", secs("walk", 15.0, Surface::Dry, 1000.0)),
        ("ice", secs("walk", 0.0, Surface::Ice, 1000.0)),
        ("dark", secs("walk", 0.0, Surface::Dry, 0.5)),
    ] {
        assert!(s > flat, "{what}: {s} vs {flat}");
    }
    // Hand work does not depend on the ground.
    assert_eq!(
        secs("open_door", 15.0, Surface::Ice, 1000.0),
        secs("open_door", 0.0, Surface::Dry, 1000.0)
    );
}

#[test]
fn an_unfit_wound_of_a_body_held_by_a_scene_is_a_gap_of_the_world() {
    use we_core::id::WoundId;
    let mut e = bare(66, 3, |_| {});
    let p = people(&e);
    let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    let (site, now) = (e.scenes[&id].site, e.st.now);
    let mut w = we_body::types::Wound::new(
        WoundId(3),
        we_core::scale::BodyPart::LeftArm,
        we_contracts::scales::WoundKind::Blunt,
        1,
        0.0,
        now,
    );
    // `Wound::new` clamps the severity; a stored row can carry any value.
    w.severity = 9;
    let body = e.st.people.get_mut(p[0]).and_then(|x| x.body.as_mut());
    body.unwrap().wounds.push(w);
    let settled = e.st.sites.get(site).unwrap().daily_done;
    e.run_until_decision(Span::minutes(1)).unwrap();
    assert_eq!(
        e.st.sites.get(site).unwrap().daily_done,
        settled,
        "no daily tick ran: the scene reported the gap"
    );
    let got: Vec<&str> =
        e.st.gaps
            .seen()
            .filter(|(c, _)| c.as_str() == we_sim::daily::WOUND_ROW_GAP)
            .filter_map(|(_, about)| about)
            .collect();
    let want = format!("{:?}:{}", ActorId::Person(p[0]), WoundId(3));
    assert_eq!(got, vec![want.as_str()]);
}

#[test]
fn the_gear_of_the_cast_enters_the_scene() {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, ItemSize, PersonSlot};
    let mut e = bare(62, 3, |_| {});
    let p = people(&e);
    let me = ActorId::Person(p[0]);
    let spec = we_contracts::keys::SpecKey::new("knife").unwrap();
    let knife = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Weapon,
        spec.clone(),
        0.2,
        ItemSize::Small,
        ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        },
        Some(me),
    );
    let bag = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Misc,
        we_contracts::keys::SpecKey::new("bread").unwrap(),
        0.5,
        ItemSize::Small,
        ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        },
        Some(me),
    );
    let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    let sc = &e.scenes[&id].scene;
    assert!(sc.actors[&me].hands.contains(&Some(knife)));
    assert!(!sc.actors[&me].hands.contains(&Some(bag)));
    assert_eq!(sc.items[&knife].holder, Some(me));
    assert_eq!(sc.items[&knife].slot, Some(PersonSlot::Hand));
    assert!(sc.items[&knife].weapon.is_some());
    assert!(sc.items[&bag].in_bag());
}

#[test]
fn patience_grows_with_a_tie_and_shrinks_with_pressing_needs() {
    let e = bare(61, 5, |c| c.scene.guest_wait = 2);
    let p = people(&e);
    assert!(e.patience(p[2], &[]) >= 1);
    assert!(e.patience(p[2], &[]) <= 2);
    let with = e.patience(p[2], &[p[0], p[1], p[3], p[4]]);
    assert!(with >= e.patience(p[2], &[]));
}

fn wound(
    id: u64,
    part: we_core::scale::BodyPart,
    severity: u8,
    at: Instant,
) -> we_body::types::Wound {
    let kind = we_contracts::scales::WoundKind::Blunt;
    we_body::types::Wound::new(we_core::id::WoundId(id), part, kind, severity, 0.0, at)
}

#[test]
fn wounds_of_the_head_set_the_functions_of_the_senses() {
    use we_core::scale::BodyPart;
    let f = sense_functions(&[]);
    assert_eq!((f.eyes, f.ears, f.head), (Some(1.0), Some(1.0), Some(1.0)));
    let at = Instant::ZERO;
    let f = sense_functions(&[wound(1, BodyPart::Head, 4, at)]);
    assert_eq!((f.eyes, f.ears, f.head), (Some(0.2), Some(0.2), Some(0.2)));
    // The neck carries the head but not the eyes and ears.
    let f = sense_functions(&[wound(1, BodyPart::Neck, 4, at)]);
    assert_eq!((f.eyes, f.ears, f.head), (Some(1.0), Some(1.0), Some(0.2)));
}

mod senses_and_duel;
use senses_and_duel::*;

mod choking_and_drowning;

mod scene_flow;
