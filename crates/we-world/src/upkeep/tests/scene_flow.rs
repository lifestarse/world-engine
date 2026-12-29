//! Tests of day plans, pursuits, work leave, time skips, a controlled death, outside light, logged gaps, a beast's faint and a fight death.

use super::*;

#[test]
pub(super) fn a_fainted_beast_sinks_once() {
    let (mut e, mut run, _, who) = duel(7);
    let beast = ActorId::Creature(we_core::id::CreatureId(9));
    let mut x = we_links::SceneActor::person(beast, Xy { x: 1.0, y: 1.0 });
    x.side = Some(SideId(2));
    x.sheet.conditions.insert(
        we_contracts::keys::ConditionKey::new(faint::FAINTED).unwrap(),
        we_contracts::fight::SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    run.scene.actors.insert(beast, x);
    assert!(we_links::fight::open_fight(&mut run.scene));
    let f = run.scene.fight.as_mut().unwrap();
    f.env.body.water_c = Some(20.0);
    f.env.body.depth_m = Some(1.0);
    f.status
        .entry(beast)
        .or_default()
        .insert(FightStatus::Fainted);
    let none = we_links::Moves::new();
    let mut sank = 0;
    let mut held = 0.0;
    for i in 0..3 {
        let rows = fight_moment(&mut e, &mut run, &none, who, &land());
        sank += usize::from(has_row(&rows, Code::Under, beast));
        let f = run.scene.fight.as_ref().unwrap();
        let now = f.bodies[&beast].body.breath_held_s;
        assert!(
            now.is_some_and(|t| t > held),
            "its breath clock runs on: {now:?}"
        );
        held = now.unwrap();
        assert!(status(&run, beast, FightStatus::Under), "moment {i}");
    }
    assert_eq!(sank, 1, "one row for one sinking");
    // Out of the water the fight itself brings the head up.
    run.scene.fight.as_mut().unwrap().env.body.depth_m = Some(0.0);
    let rows = fight_moment(&mut e, &mut run, &none, who, &land());
    assert!(has_row(&rows, Code::Surfaced, beast), "{rows:?}");
    assert!(!status(&run, beast, FightStatus::Under));
}

#[test]
pub(super) fn a_death_in_the_fight_outlives_the_sync_with_a_living_body() {
    let (e, mut run, _, c) = duel(7);
    let ca = ActorId::Person(c);
    assert!(vit(&e, c).conscious());
    let f = run.scene.fight.as_mut().unwrap();
    f.status
        .entry(ca)
        .or_default()
        .extend([FightStatus::Dead, FightStatus::Out]);
    let at = run.next_time();
    e.sync_fight_sheets(&mut run, at);
    assert!(status(&run, ca, FightStatus::Dead) && status(&run, ca, FightStatus::Out));
    let f = run.scene.fight.as_ref().unwrap();
    let conds = &f.bodies[&ca].conditions;
    assert!(!conds.keys().any(|k| k.as_str() == "dead"));
}

#[test]
pub(super) fn a_flight_opens_a_pursuit() {
    let mut e = bare(7, 4, |c| c.auto_scenes = true);
    let p = people(&e);
    let id = open(
        &mut e,
        SceneKind::Fight,
        &[(p[0], Some(1)), (p[1], Some(2))],
    );
    let (a, b) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
    // The hunt goes on where he fled to: next door, not in the room he left.
    let (site, room) = (e.scenes[&id].site, e.scenes[&id].spec.place);
    let away = e.graphs[&site]
        .way_off(room)
        .expect("a way out of the room");
    // He got out two seconds ago through the exit his foe stands at, slowly.
    let at = e.scenes[&id].next_time();
    {
        let run = e.scenes.get_mut(&id).unwrap();
        let f = run.scene.fight.as_mut().unwrap();
        f.status.entry(a).or_default().insert(FightStatus::Fled);
        let side = f.sides[&a];
        let exit = run.scene.actors[&b].pos.unwrap();
        run.scene.actors.remove(&a);
        run.away.insert(
            a,
            crate::scene::Away {
                place: away,
                exit,
                since: at - Span::seconds(2),
                run_ms: 1.0,
                side,
            },
        );
    }
    assert!(crate::engine::put(&mut e.st, a, away));
    assert_eq!(
        e.pursuit_of(&e.scenes[&id], at),
        None,
        "who began nothing lets him go"
    );
    we_links::society::note_begun(&mut e.scenes.get_mut(&id).unwrap().scene, b, a);
    let plan = e.pursuit_of(&e.scenes[&id], at).unwrap();
    assert_eq!((plan.site, plan.place), (site, away));
    assert_eq!(
        plan.at,
        vec![(p[0], SideId(1), 2.0), (p[1], SideId(2), 0.0)]
    );
    assert_eq!(plan.after, vec![(p[1], p[0])]);
    e.close_scene(id, "fled", Some(we_contracts::scales::FightEndReason::Fled))
        .expect("the scene closes");
    let open = e.open_scenes();
    assert_eq!(open.len(), 1);
    let run = &e.scenes[&open[0]];
    assert_eq!(
        (run.spec.kind.clone(), run.spec.place),
        (SceneKind::Fight, away)
    );
    let apart = run.scene.dist(a, b).unwrap();
    assert!((apart - 2.0).abs() < 0.2, "{apart} m between them");
    assert_eq!(run.auto.as_deref(), Some("fight.fled"));
}

#[test]
pub(super) fn the_day_plan_opens_the_scene_of_the_hour() {
    let mut e = bare(11, 6, |c| c.scene.max_second = 1);
    let p = people(&e);
    let plan = e.day_plan(p[0]);
    assert!(!plan.is_empty());
    let dm = e.st.clock_of(p[0]).local(e.st.now).day_minutes;
    let total: u32 = plan.iter().map(|s| s.minutes).sum();
    assert_eq!(total, dm);
    let place = e.st.whereabouts.bound_for(ActorId::Person(p[0])).unwrap();
    for q in &p[1..4] {
        crate::engine::put(&mut e.st, ActorId::Person(*q), place);
    }
    let id = e.open_planned(p[0]).unwrap().unwrap();
    let run = &e.scenes[&id];
    assert!(run.spec.key.as_str().starts_with("plan.d"));
    assert_eq!(run.spec.cast[0].tier, CastTier::Lead);
    let seconds = run
        .spec
        .cast
        .iter()
        .filter(|c| c.tier == CastTier::Second)
        .count();
    assert_eq!(seconds, 1);
    assert!(run.spec.cast.iter().any(|c| c.tier == CastTier::Crowd));
    assert_eq!(run.spec.ends.len(), 4);
    // Held people get no second scene.
    assert_eq!(e.open_planned(p[0]).unwrap(), None);
}

/// A second scene in the same block of the day has a key, and so dice, of its own.
#[test]
pub(super) fn two_scenes_of_one_block_have_two_keys() {
    let mut e = bare(11, 6, |_| {});
    let p = people(&e);
    let first = e.st.now.minute().0;
    let mut keys = Vec::new();
    for _ in 0..2 {
        let id = e
            .open_planned(p[0])
            .unwrap()
            .expect("the scene of the hour");
        keys.push((
            e.scenes[&id].spec.key.as_str().to_string(),
            e.st.now.minute().0,
        ));
        e.close_scene(id, "test", None).expect("the scene closes");
        e.advance(Span::minutes(5)).unwrap();
    }
    assert!(keys[0].1 == first && keys[1].1 > first);
    for (key, m) in &keys {
        assert!(key.contains(&format!(".m{m}.p{}", p[0].0)), "{key} at {m}");
    }
    assert_ne!(keys[0].0, keys[1].0);
}

#[test]
pub(super) fn day_scenes_run_from_the_master_loop() {
    let mut e = bare(13, 3, |c| c.scene.day_scenes = true);
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    e.set_autopilot(c, false).ok();
    let end = e.st.now.saturating_add(Span::hours(2));
    for _ in 0..200 {
        let left = end.since(e.st.now);
        if left <= Span::ZERO {
            break;
        }
        let r = e.advance(left).unwrap();
        if r.stopped == StopReason::NeedDecision {
            e.defer(c).unwrap();
        } else {
            break;
        }
    }
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(evs
        .iter()
        .any(|w| matches!(w, WorldEvent::DayPlanned { person, .. } if *person == p[0])));
    assert!(evs.iter().any(
        |w| matches!(w, WorldEvent::SceneOpened { auto: Some(a), .. } if a.starts_with("plan."))
    ));
}

#[test]
pub(super) fn a_controlled_death_stops_the_loop() {
    let mut e = bare(5, 3, |_| {});
    let p = people(&e);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let at = e.st.now;
    let ev = we_sim::life::apply_deaths(&mut e.st, &e.or, &[(p[0], "test".into())], at);
    e.log_sim(ev);
    let r = e.advance(Span::minutes(5)).unwrap();
    assert_eq!(r.stopped, StopReason::ControlledPersonDied(c));
}

/// DECISIONS 25 in a world with a planet: every hour of a day the light outside is the one of
/// the scene environment, by the same sky and the same cloud and fog.
#[test]
pub(super) fn the_light_outside_is_the_light_of_the_scene_environment_all_day() {
    let cfg = EngineConfig {
        cosmos_subdiv: 2,
        ..Default::default()
    };
    let spec = GenesisSpec {
        planet_preset: we_contracts::genesis::PlanetPreset::Earth,
        ..Default::default()
    };
    let mut e = Engine::genesis(WorldSeed(1), &spec, cfg, MemStore::new()).unwrap();
    assert!(e.or.model.is_some());
    let who = e.info().head.unwrap();
    let site = e.st.people.get(who).unwrap().core.site;
    let street = e.graphs[&site].street;
    let start = e.st.now;
    for h in 0..24 {
        let at = start + Span::hours(h);
        let mut sc = Scene::new(
            e.seed,
            "t.day",
            SceneKind::Daily,
            street,
            at,
            6.0,
            10.0,
            &e.or.bare.physics,
        );
        e.refresh_env(&mut sc, site, false, &mut EnvCache::default(), at);
        let scene = sc.outside.as_ref().unwrap().lux;
        assert_eq!(e.lux_of(site, at), Some(scene), "hour {h}");
        // Outside the scenes it is read from the oracles of we-sim.
        assert_eq!(
            we_sim::sky::lux_at(&e.st, &e.or, site, at),
            Some(scene),
            "hour {h}"
        );
    }
}

/// A gap a link notes in a scene reaches the event log, once: here two tsunami waves strike a
/// scene in two moments. Its building class is unknown, so the hazards link skips the harm of
/// each (ARCHITECTURE.md principle 5) and meets the same gap twice.
#[test]
pub(super) fn a_gap_of_a_link_is_logged_once() {
    use we_hazards::local::{HazardEvent, HazardKind, Site};
    let mut e = bare(62, 5, |_| {});
    let p = people(&e);
    let site = e.st.people.get(p[0]).unwrap().core.site;
    e.st.sites.get_mut(site).unwrap().hazard_site = Some(Site::flat(we_planet::Biome::Grassland));
    // Moments of a minute: the second wave starts in the second moment.
    let id = open_with_step(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)], 60);
    let run = e.scenes.get_mut(&id).unwrap();
    let start = we_links::hazards::window(&run.scene).0;
    let place = run.scene.place;
    let h = &mut run.scene.hazards;
    // The waves and the missing class are of this scene alone: it takes nothing over from the world meanwhile.
    h.seen_min = i64::MAX;
    assert!(h.building.take().is_some(), "the link knows the building");
    for k in 0..2 {
        let start = start + k;
        h.ledger.as_mut().unwrap().events.push(HazardEvent {
            id: format!("tsunami.test.{k}"),
            day: start.div_euclid(1440),
            minute: start.rem_euclid(1440),
            dur_min: 5,
            near: true,
            start,
            data: HazardKind::Tsunami {
                wave_m: 3.0,
                death: 1.0,
            },
        });
    }
    let fired = |e: &Engine<MemStore>| -> Vec<String> {
        e.scenes[&id].scene.hazards.fired.iter().cloned().collect()
    };
    e.settle().unwrap();
    assert_eq!(fired(&e), ["tsunami.test.0"], "moment 0");
    e.advance(Span::minutes(1)).unwrap();
    assert_eq!(fired(&e), ["tsunami.test.0", "tsunami.test.1"], "moment 1");
    for q in [p[0], p[1]] {
        assert!(
            e.st.people.get(q).unwrap().core.alive,
            "no harm without a class"
        );
    }
    e.advance(Span::minutes(20)).unwrap();
    assert!(!e.open_scenes().contains(&id), "at most 20 moments of 60 s");
    // The event log holds a gap as `core.gap`, not as a `SimEvent`.
    let gaps: Vec<Option<String>> = e
        .god()
        .events_of::<we_core::event::GapReported>()
        .unwrap()
        .into_iter()
        .filter(|g| g.code == "hazards.no_building")
        .map(|g| g.subject)
        .collect();
    assert_eq!(
        gaps,
        [Some(format!("Hazards: {place:?}"))],
        "two waves struck, one missing building"
    );
}

#[test]
pub(super) fn a_far_skip_demotes_to_statistical() {
    let mut e = bare(3, 2, |c| {
        c.skip_threshold_days = 1;
        c.far_threshold_years = 1;
    });
    let from = e.st.now;
    e.advance(Span::hours(400 * 24)).unwrap();
    let evs = e.god().events_of::<WorldEvent>().unwrap();
    assert!(evs
        .iter()
        .any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. })));
    assert!(evs.iter().any(|w| matches!(
        w,
        WorldEvent::SiteLod {
            lod: we_core::sched::Lod::Statistical,
            ..
        }
    )));
    // The site settles the timeline year that ends in the skip (ARCHITECTURE.md 7.2), and its rows
    // carry the instant of that step: the last local midnight of the year.
    let (mut rollups, mut rolled_up) = (Vec::new(), Vec::new());
    for (_, ev) in e.god().events(EventSeq(1), EventSeq(u64::MAX)).unwrap() {
        match ev.decode::<SimEvent>().unwrap() {
            Some(SimEvent::Rollup { .. }) => rollups.push(ev.at),
            Some(SimEvent::RolledUp { days, .. }) => {
                assert!(days > 0);
                rolled_up.push(ev.at);
            }
            _ => {}
        }
    }
    assert!(!rollups.is_empty(), "nothing was rolled up");
    assert_eq!(rollups, rolled_up);
    for at in rollups {
        assert!(from < at && at < e.st.now, "{at:?}");
        assert_eq!(
            at.saturating_add(Span::std_days(1)).year(),
            at.year() + 1,
            "{at:?}"
        );
    }
    assert!(
        e.st.people.values().any(|p| p.core.alive),
        "somebody lives at the end"
    );
}

#[test]
pub(super) fn a_second_leaves_when_his_shift_is_due() {
    let mut e = bare(61, 4, |_| {});
    let p = people(&e);
    let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    if let Some(r) = e.scenes.get_mut(&id) {
        r.spec.cast[1].tier = CastTier::Second;
    }
    let at = e.scenes[&id].next_time();
    let lt = e.st.clock_of(p[1]).local(at);
    let job: we_mind::person::work::Job = serde_json::from_value(serde_json::json!({
        "person": p[1],
        "occupation": "clerk",
        "hirer": serde_json::to_value(we_contracts::effect::Party::World).unwrap(),
        "shift": {"start": lt.minute, "end": (lt.minute + 300) % lt.day_minutes},
        "workdays": 127,
        "wage": 0,
        "food": 0,
        "period_days": 7,
        "paid_to": 0,
        "state": "employed"
    }))
    .unwrap();
    e.st.people.get_mut(p[1]).unwrap().econ.job = Some(job.clone());
    let leave = e.schedule_leavers(&e.scenes[&id], at);
    let street = e.graphs[&e.scenes[&id].site].street;
    if e.scenes[&id].spec.place != street {
        assert_eq!(leave, vec![(ActorId::Person(p[1]), street)]);
    }
    // On the street he goes on to his workplace, when there is one of the graph and a way to it.
    let site = e.scenes[&id].site;
    let work = e.graphs[&site]
        .way_off(street)
        .expect("a place off the street");
    let indoors = e.scenes[&id].spec.place;
    let set_work = |e: &mut Engine<MemStore>, place: Option<PlaceId>| {
        e.st.people
            .get_mut(p[1])
            .unwrap()
            .econ
            .job
            .as_mut()
            .unwrap()
            .place = place;
    };
    set_work(&mut e, Some(work));
    e.scenes.get_mut(&id).unwrap().spec.place = street;
    assert!(crate::engine::put(&mut e.st, ActorId::Person(p[1]), street));
    let there = matches!(
        e.go_road(p[1], work, at),
        we_sim::oracles::RoadTime::Minutes(_)
    );
    let out = e.schedule_leavers(&e.scenes[&id], at);
    assert_eq!(
        out,
        if there {
            vec![(ActorId::Person(p[1]), work)]
        } else {
            vec![]
        }
    );
    set_work(&mut e, None);
    assert!(
        e.schedule_leavers(&e.scenes[&id], at).is_empty(),
        "no workplace to go to"
    );
    e.scenes.get_mut(&id).unwrap().spec.place = indoors;
    assert!(crate::engine::put(
        &mut e.st,
        ActorId::Person(p[1]),
        indoors
    ));
    // A leg that carries nobody keeps him here.
    lame_leg(&mut e, p[1]);
    assert!(e.schedule_leavers(&e.scenes[&id], at).is_empty());
    let body =
        e.st.people
            .get_mut(p[1])
            .and_then(|x| x.body.as_mut())
            .unwrap();
    assert!(body.wounds.pop().is_some());
    // The place does not: a sound non-swimmer in deep water has the speed 0 too.
    let actor = ActorId::Person(p[1]);
    let x = e
        .scenes
        .get_mut(&id)
        .and_then(|r| r.scene.actors.get_mut(&actor))
        .unwrap();
    x.walk_ms = Some(0.0);
    assert_eq!(e.schedule_leavers(&e.scenes[&id], at), leave);
    // Without the shift nobody leaves; the lead never leaves by schedule.
    let mut late = job;
    late.shift = Some(we_mind::person::work::Shift {
        start: (lt.minute + 600) % lt.day_minutes,
        end: (lt.minute + 700) % lt.day_minutes,
    });
    e.st.people.get_mut(p[1]).unwrap().econ.job = Some(late);
    assert!(e.schedule_leavers(&e.scenes[&id], at).is_empty());
}

/// The road counts in who leaves, but a moment does not sample the world for every person: the
/// roads are walked in the outside of the scene, or in one reading of the site, and inside the
/// shift no road is asked for.
#[test]
pub(super) fn a_moment_reads_the_outside_once_for_all_who_may_leave() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use we_sim::oracles::{RoadOracle, WalkPace, WeatherOracle, WeatherSample};
    struct Sky(AtomicU32, WeatherSample);
    impl WeatherOracle for Sky {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Some(self.1)
        }
    }
    struct Roads(AtomicU32);
    impl RoadOracle for Roads {
        fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &WalkPace) -> Option<f64> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Some(13.0)
        }
    }
    let mut e = bare(61, 4, |_| {});
    let id = open_at(&mut e, false);
    let p = people(&e);
    let lead = e.scenes[&id].spec.cast[0].actor;
    let place = e.scenes[&id].spec.place;
    // Two more people of the scene, both sound and awake, work on the street.
    let sound = e.scenes[&id].scene.actors[&lead].clone();
    let workers = [p[1], p[2]];
    crate::engine::put(&mut e.st, ActorId::Person(p[2]), place);
    let run = e.scenes.get_mut(&id).unwrap();
    run.spec.cast[1].tier = CastTier::Second;
    for w in workers {
        let mut x = sound.clone();
        x.id = ActorId::Person(w);
        (x.alive, x.asleep, x.unconscious) = (true, false, false);
        x.walk_ms = Some(1.0);
        run.scene.actors.insert(ActorId::Person(w), x);
    }
    let at = e.scenes[&id].next_time();
    let lt = e.st.clock_of(p[1]).local(at);
    let street = e.graphs[&e.scenes[&id].site].street;
    let shift_in = |e: &mut Engine<we_core::record::MemStore>, minutes: u32| {
        for w in workers {
            let job = serde_json::from_value(serde_json::json!({
                "person": w,
                "occupation": "clerk",
                "place": street,
                "hirer": serde_json::to_value(we_contracts::effect::Party::World).unwrap(),
                "shift": {"start": lt.minute + minutes, "end": lt.minute + 300},
                "workdays": 127,
                "wage": 0,
                "food": 0,
                "period_days": 7,
                "paid_to": 0,
                "state": "employed"
            }))
            .unwrap();
            e.st.people.get_mut(w).unwrap().econ.job = Some(job);
        }
    };
    let sky = Arc::new(Sky(AtomicU32::new(0), e.cfg.bare_weather.unwrap()));
    let roads = Arc::new(Roads(AtomicU32::new(0)));
    e.or.weather = Some(sky.clone());
    e.or.roads = Some(roads.clone());
    // Who leaves, the weather samples and the roads one moment asks for.
    let moment = |e: &Engine<we_core::record::MemStore>| {
        sky.0.store(0, Ordering::Relaxed);
        roads.0.store(0, Ordering::Relaxed);
        let gone: BTreeSet<ActorId> = e
            .schedule_leavers(&e.scenes[&id], at)
            .into_iter()
            .map(|(a, _)| a)
            .collect();
        (
            gone,
            sky.0.load(Ordering::Relaxed),
            roads.0.load(Ordering::Relaxed),
        )
    };
    let both = BTreeSet::from(workers.map(ActorId::Person));
    assert!(
        e.scenes[&id].scene.outside.is_some(),
        "the scene knows its outside"
    );
    shift_in(&mut e, 10);
    assert_eq!(
        moment(&e),
        (both.clone(), 0, 2),
        "10 minutes to the shift, 13 to walk"
    );
    shift_in(&mut e, 20);
    assert_eq!(moment(&e), (BTreeSet::new(), 0, 2), "time enough");
    // Without an outside point of the scene the site is read once, not once for each.
    e.scenes.get_mut(&id).unwrap().scene.outside = None;
    we_sim::sky::outside_body_env(&e.st, &e.or, e.scenes[&id].site, at);
    let one = sky.0.load(Ordering::Relaxed);
    assert!(one > 0);
    assert_eq!(moment(&e), (BTreeSet::new(), one, 2));
    shift_in(&mut e, 0);
    assert_eq!(moment(&e), (both, 0, 0), "due whatever the road");
}
