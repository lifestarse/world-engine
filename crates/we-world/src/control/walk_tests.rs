//! Tests of walks to a neighbouring place: minutes, mud and snow gaps, wounds, unknown roads and the street.

use super::*;
use crate::scene::fixture::bare;
use std::sync::Arc;
use we_core::id::WoundId;
use we_core::record::MemStore;
use we_sim::oracles::{GraphRoads, WeatherSample, ROAD_MUD_ABOUT, ROAD_SNOW_ABOUT};
use we_sim::sky::{MUD_GAP, SNOW_GAP};

/// What came of a walk.
struct Walk {
    done: bool,
    /// Minutes of the act in the record.
    minutes: u32,
    /// Minutes the walker is busy after it.
    busy: i64,
    /// What the road oracle told before he set out.
    road: Option<f64>,
    /// The gap of an undecided mud on a road was recorded.
    mud_gap: bool,
    /// The gap of an undecided snow cover on a road was recorded.
    snow_gap: bool,
    /// The gap of an exit without a known road was recorded.
    road_gap: bool,
    view: OutcomeView,
}

/// The head of a household picks the exit of his dwelling, a 600 m road, after `change` was
/// made to him or to the world.
fn go_out(road_known: bool, change: impl FnOnce(&mut Engine<MemStore>, PersonId)) -> Walk {
    let mut e = bare(43, 4, |_| {});
    let who = e.info().head.unwrap();
    // First: it rebuilds the place graphs and the roads.
    let c = e.attach(who, ControlMode::External).unwrap();
    for g in e.graphs.values_mut() {
        for l in &mut g.graph.links {
            l.length_m = Some(600.0);
        }
    }
    let graphs = e
        .graphs
        .iter()
        .map(|(k, g)| (*k, g.graph.clone()))
        .collect();
    e.or.roads = None;
    if road_known {
        e.or.roads = Some(Arc::new(GraphRoads {
            graphs,
            opts: Default::default(),
        }));
    }
    change(&mut e, who);
    let now = e.st.now;
    let stood = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
    let (_, from) = e.place_of(who).unwrap();
    e.observe(c).unwrap();
    let menu = &e.sessions[&c].menu;
    let (go, exit) = menu
        .iter()
        .find_map(|m| match m.kind {
            MenuKind::Go { to } => Some((m.id, to)),
            _ => None,
        })
        .unwrap();
    let road = e.or.road_minutes(&e.st, who, from, exit, now);
    e.submit(c, Intent::pick(go)).unwrap();
    let acts: Vec<(bool, u32)> = e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .into_iter()
        .filter_map(|w| match w {
            WorldEvent::Acted {
                person,
                verb,
                done,
                minutes,
            } if person == who && verb == "go" => Some((done, minutes)),
            _ => None,
        })
        .collect();
    assert_eq!(acts.len(), 1, "{acts:?}");
    let to = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
    let (done, minutes) = acts[0];
    assert_eq!(
        to,
        if done { exit } else { stood },
        "he moves exactly when the act is done"
    );
    let gap = |code: &str, subject: &str| {
        e.st.gaps
            .seen()
            .any(|(c, about)| c.as_str() == code && about == Some(subject))
    };
    Walk {
        done,
        minutes,
        busy: e.st.people.get(who).unwrap().plan.busy_until - now.minute().0,
        road,
        mud_gap: gap(MUD_GAP, ROAD_MUD_ABOUT),
        snow_gap: gap(SNOW_GAP, ROAD_SNOW_ABOUT),
        road_gap: gap(GO_ROAD_GAP, GO_ROAD_ABOUT),
        view: e.sessions[&c].inbox.results.last().unwrap().clone(),
    }
}

/// `go_out` with a leg wound of `severity` (0 = none).
fn go_out_wounded(severity: u8) -> (bool, u32, OutcomeView) {
    let w = go_out(true, |e, who| {
        if severity == 0 {
            return;
        }
        let now = e.st.now;
        let body = e.st.people.get_mut(who).and_then(|p| p.body.as_mut());
        body.unwrap().wounds.push(we_body::types::Wound::new(
            WoundId(1),
            we_core::scale::BodyPart::LeftLeg,
            we_contracts::scales::WoundKind::Cut,
            severity,
            0.0,
            now,
        ));
    });
    (w.done, w.minutes, w.view)
}

/// requests:REQ-BODY-2: the move of the menu takes the minutes of the road oracle, so the age of
/// the walker and the ground outside set the minutes of the act and the time he is busy.
#[test]
fn the_go_move_takes_the_walkers_own_minutes_on_the_ground_of_the_moment() {
    // Everybody is unloaded, so only the age and the ground differ.
    let walk = |age: f64, rain_mm_h: f64| {
        let w = go_out(true, |e, who| {
            let p = e.st.people.get_mut(who).unwrap();
            p.body.as_mut().unwrap().profile.age = age;
            let carried: Vec<_> =
                e.st.items
                    .on(ActorId::Person(who))
                    .into_iter()
                    .map(|i| i.id)
                    .collect();
            for i in carried {
                e.st.items.remove(i);
            }
            e.or.cfg.mud_rain_mm = Some(5.0);
            e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(WeatherSample {
                air_c: 16.0,
                rh: 0.6,
                wind_m_s: 2.0,
                cloud: 0.4,
                precip_mm_h: rain_mm_h,
                snow_mm_h: 0.0,
                fog: false,
            })));
        });
        let what = format!("age {age}, rain {rain_mm_h} mm/h");
        let road = w.road.expect("the road is known");
        assert!(w.done, "{what}");
        assert_eq!(
            i64::from(w.minutes),
            (road.ceil() as i64).max(1),
            "{what}: road {road}"
        );
        assert_eq!(w.busy, i64::from(w.minutes), "{what}");
        w.minutes
    };
    let adult = walk(30.0, 0.0);
    let child = walk(3.0, 0.0);
    let mud = walk(30.0, 3.0);
    assert!(child > adult, "a child of 3: {child} vs {adult} min");
    assert!(mud > adult, "mud: {mud} vs {adult} min");
}

/// s01 3.9, s09 3.16: a walk over open ground records what is undecided of it: the mud of the rain
/// without the owner's threshold, and in frost older snow the weather window does not decide. Neither is
/// recorded in dry warmth, on the way between two rooms, or when nobody went.
#[test]
fn a_walk_records_the_undecided_mud_and_snow() {
    // (mud, snow) recorded.
    let walk =
        |air_c: f64, precip_mm_h: f64, mud_rain_mm: Option<f64>, roofed: bool, lame: bool| {
            let w = go_out(true, |e, who| {
                e.or.cfg.mud_rain_mm = mud_rain_mm;
                let p = e.st.people.get_mut(who).unwrap();
                let site = p.core.site;
                if lame {
                    p.body
                        .as_mut()
                        .unwrap()
                        .wounds
                        .push(we_body::types::Wound::new(
                            WoundId(1),
                            we_core::scale::BodyPart::LeftLeg,
                            we_contracts::scales::WoundKind::Cut,
                            5,
                            0.0,
                            e.st.now,
                        ));
                }
                if roofed {
                    for p in &mut e.graphs.get_mut(&site).unwrap().graph.places {
                        p.light = we_contracts::scales::Light::Indoor;
                        p.medium = we_contracts::scales::PlaceMedium::Land;
                    }
                    let graphs = e
                        .graphs
                        .iter()
                        .map(|(k, g)| (*k, g.graph.clone()))
                        .collect();
                    e.or.roads = Some(Arc::new(GraphRoads {
                        graphs,
                        opts: Default::default(),
                    }));
                }
                e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(WeatherSample {
                    air_c,
                    rh: 0.6,
                    wind_m_s: 2.0,
                    cloud: 0.4,
                    precip_mm_h,
                    snow_mm_h: 0.0,
                    fog: false,
                })));
            });
            assert_eq!(w.done, !lame);
            (w.mud_gap, w.snow_gap)
        };
    let (mud, snow, neither) = ((true, false), (false, true), (false, false));
    assert_eq!(walk(16.0, 3.0, None, false, false), mud);
    assert_eq!(walk(16.0, 0.0, None, false, false), neither, "no rain");
    assert_eq!(
        walk(16.0, 3.0, Some(5.0), false, false),
        neither,
        "a decided threshold"
    );
    assert_eq!(
        walk(16.0, 3.0, None, true, false),
        neither,
        "no open ground on the way"
    );
    assert_eq!(walk(16.0, 3.0, None, false, true), neither, "nobody walked");

    assert_eq!(walk(-10.0, 0.0, None, false, false), snow);
    assert_eq!(
        walk(-10.0, 0.0, Some(5.0), false, false),
        snow,
        "a threshold of mud alone"
    );
    assert_eq!(
        walk(-10.0, 3.0, None, false, false),
        neither,
        "the window shows the snow"
    );
    assert_eq!(
        walk(-10.0, 0.0, None, true, false),
        neither,
        "no open ground on the way"
    );
    assert_eq!(
        walk(-10.0, 0.0, None, false, true),
        neither,
        "nobody walked"
    );
}

/// A worse leg makes the way longer, and the worst one stops it.
#[test]
fn who_cannot_walk_does_not_go() {
    let (done, healthy, view) = go_out_wounded(0);
    assert!(done && healthy > 1, "{healthy} min");
    assert_eq!((view.feel, view.refusal), (Feel::Done, None));

    let (done, lame, view) = go_out_wounded(4);
    assert!(done, "a lame leg still walks");
    assert!(lame > 2 * healthy, "{lame} vs {healthy} min");
    assert_eq!((view.feel, view.refusal), (Feel::Done, None));

    let (done, tried, view) = go_out_wounded(5);
    assert!(!done, "nobody arrives without a speed");
    assert_eq!(tried, 1, "the attempt costs the minute");
    assert_eq!(
        (view.feel, view.refusal),
        (Feel::Refused, Some(RefuseReason::BodyPosture))
    );
}

/// An exit without a known road is refused and told: no pace and no length is made up for it.
#[test]
fn a_road_nobody_knows_is_refused_and_told() {
    let w = go_out(false, |_, _| {});
    assert!(!w.done && w.road_gap);
    assert_eq!((w.minutes, w.busy), (1, 1), "the attempt costs the minute");
    assert_eq!(
        (w.view.feel, w.view.refusal),
        (Feel::Refused, Some(RefuseReason::PlaceNoRoad)),
        "his body is sound"
    );
    assert!(!go_out(true, |_, _| {}).road_gap);
}

/// A refused free act tells its reason in the result, as the Go move does: the body that cannot walk,
/// or the road nobody knows (and the gap).
#[test]
fn who_cannot_walk_is_told_so_by_a_free_act() {
    use we_contracts::control::{EntityRef, Handle};
    // The result of a `climb` to a neighbouring place 600 m away, and whether the road gap was told.
    let climb = |lame: bool, road_known: bool| {
        let mut e = bare(43, 4, |_| {});
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        for g in e.graphs.values_mut() {
            for l in &mut g.graph.links {
                l.length_m = Some(600.0);
            }
        }
        let graphs = e
            .graphs
            .iter()
            .map(|(k, g)| (*k, g.graph.clone()))
            .collect();
        let roads = GraphRoads {
            graphs,
            opts: Default::default(),
        };
        e.or.roads = None;
        if road_known {
            e.or.roads = Some(Arc::new(roads));
        }
        if lame {
            crate::scene::fixture::lame_leg(&mut e, who);
        }
        e.observe(c).unwrap();
        let here = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
        let site = e.st.people.get(who).unwrap().core.site;
        let to = e.graphs[&site].neighbours(here)[0].0;
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(to));
        let exit = EntityRef::Place(Handle(h));
        let frame = we_contracts::control::Frame {
            class: we_contracts::keys::ClassId::new("climb").unwrap(),
            roles: [(we_contracts::scales::Role::Destination, exit)]
                .into_iter()
                .collect(),
            amount: None,
            topic: None,
            due_days: None,
        };
        e.submit(
            c,
            Intent {
                choice: Choice::Free(frame),
                ..Intent::wait()
            },
        )
        .unwrap();
        assert_eq!(e.st.whereabouts.bound_for(ActorId::Person(who)), Some(here));
        let view = e.sessions[&c].inbox.results.last().unwrap();
        let told = e.st.gaps.seen().any(|(k, _)| k.as_str() == GO_ROAD_GAP);
        (view.feel, view.refusal, told)
    };
    assert_eq!(
        climb(true, true),
        (Feel::Refused, Some(RefuseReason::BodyPosture), false)
    );
    assert_eq!(
        climb(false, false),
        (Feel::Refused, Some(RefuseReason::PlaceNoRoad), true)
    );
}

/// Somebody whose place is not in the graph of his site is offered the exits of the street, and
/// he walks from there.
#[test]
fn somebody_off_the_graph_walks_from_the_street() {
    let w = go_out(true, |e, who| {
        let nowhere = PlaceId(1);
        assert!(e.graphs.values().all(|g| g.place(nowhere).is_none()));
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), nowhere));
    });
    assert!(w.done && !w.road_gap);
    let road = w.road.expect("a road from the street");
    assert_eq!(i64::from(w.minutes), (road.ceil() as i64).max(1));
}

/// A locked door keeps out who has no key, and he is told so; who lives there walks in. The way is offered until he knows.
#[test]
fn a_locked_door_keeps_the_neighbour_out() {
    use we_contracts::scales::DoorState;
    let mut e = bare(43, 12, |_| {});
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let g = &e.graphs[&e.st.people.get(who).unwrap().core.site];
    let own = g.home_of[&who];
    let me = ActorId::Person(who);
    let other = g
        .home_of
        .values()
        .copied()
        .find(|h| {
            let d = we_sim::marks::door_of(*h);
            *h != own && !we_sim::ports::holds_key(&e.st, &e.or, me, d)
        })
        .expect("a neighbour's home he has no key to");
    let before = |home: PlaceId| g.neighbours(home)[0].0;
    let ways = [(other, before(other), false), (own, before(own), true)];
    for (home, from, gets_in) in ways {
        // Where he came from he is offered to go back to.
        assert!(crate::engine::put(&mut e.st, me, home));
        e.st.now = e.st.now.saturating_add(Span::minutes(1));
        assert!(crate::engine::put(&mut e.st, me, from));
        e.st.marks
            .set_door(we_sim::marks::door_of(home), DoorState::Locked);
        let now = e.now().minute().0;
        // What he sees of the door from where he stands, and whether the way is offered.
        let sees = |e: &mut Engine<MemStore>| {
            let o = e.observe(c).unwrap();
            let g = &e.graphs[&e.st.people.get(who).unwrap().core.site];
            let nth = g.neighbours(from).iter().position(|(to, _)| *to == home);
            let door = o.place.exits[nth.unwrap()].door;
            let to_it = |m: &MenuEntry| m.kind == MenuKind::Go { to: home };
            (door, e.sessions[&c].menu.iter().any(to_it))
        };
        let looks = if gets_in {
            DoorState::Locked
        } else {
            DoorState::Closed
        };
        assert_eq!(sees(&mut e), (Some(looks), true));
        e.sessions.get_mut(&c).unwrap().menu = vec![MenuEntry {
            id: MoveId(77),
            kind: MenuKind::Go { to: home },
        }];
        e.apply_intent(c, &Intent::pick(MoveId(77)), &[]);
        let view = e.sessions[&c].inbox.results.last().unwrap();
        let want = if gets_in {
            (Feel::Done, None)
        } else {
            (Feel::Refused, Some(RefuseReason::PlaceLocked))
        };
        assert_eq!((view.feel, view.refusal), want);
        let stands = if gets_in { home } else { from };
        assert_eq!(e.st.whereabouts.bound_for(me), Some(stands));
        if !gets_in {
            let busy = e.st.people.get(who).unwrap().plan.busy_until;
            assert_eq!(busy, now + 1, "the attempt costs the minute");
            e.run(e.now().saturating_add(Span::minutes(1)), false)
                .unwrap();
            assert_eq!(sees(&mut e), (Some(DoorState::Locked), false), "he knows");
        }
    }
}

/// A walk has two instants: he left at the departure and is at the goal at the end of his minutes.
#[test]
fn a_walker_is_there_when_his_minutes_are_over() {
    let mut e = bare(43, 4, |_| {});
    let who = e.info().head.unwrap();
    let me = ActorId::Person(who);
    let from = e.now();
    let (g, here) = e.place_of(who).unwrap();
    let to = g.neighbours(here)[0].0;
    let minutes = e.set_out(who, to, from).expect("a known road");
    let there = from.saturating_add(Span::minutes(minutes));
    assert_eq!(
        e.st.whereabouts.bound_for(me),
        Some(to),
        "where his decision ends"
    );
    let trail = &e.st.whereabouts;
    assert_ne!(
        trail.place_at(me, from),
        Some(to),
        "he is not there when he sets out"
    );
    assert_eq!(trail.place_at(me, there), Some(to));
}

/// Who wades walks slower than on dry ground, and the pace and the minutes of the way say the same; water
/// over his head closes the way.
#[test]
fn a_flooded_road_is_waded_or_closed() {
    use we_hazards::local::FloodedPlace;
    use we_sim::oracles::RoadTime;
    let way = |depth_m: Option<f64>| {
        let mut e = bare(43, 4, |_| {});
        let who = e.info().head.unwrap();
        let site = e.st.people.get(who).unwrap().core.site;
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .profile
            .age = 30.0;
        let (street, field) = {
            let g = &e.graphs[&site];
            (g.street, g.keys["field"])
        };
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), street));
        let now = e.st.now;
        let epoch = e.st.epoch;
        if let Some(depth_m) = depth_m {
            let s = e.st.sites.get_mut(site).unwrap();
            let at = s.ledger_minute(epoch, now);
            s.hazards.water.push(FloodedPlace {
                event: "flood.test".into(),
                place: field,
                from: at,
                until: at + 1440,
                depth_m,
                flow_ms: 0.0,
            });
        }
        let pace = e.go_pace(who, field, now).expect("his speed is known");
        let minutes = match e.go_road(who, field, now) {
            RoadTime::Minutes(m) => Some(m),
            _ => None,
        };
        (pace, minutes)
    };
    let (dry, dry_min) = way(None);
    let (wet, wet_min) = way(Some(0.5));
    assert!(0.0 < wet && wet < dry, "{wet} vs {dry} m/s");
    assert!(
        wet_min.expect("he wades") > dry_min.expect("a dry way"),
        "{wet_min:?} {dry_min:?}"
    );
    let (deep, closed) = way(Some(3.0));
    assert_eq!((deep, closed), (0.0, None), "nobody walks under water");
}
