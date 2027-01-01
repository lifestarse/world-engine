//! Tests of walks and journeys: who cannot walk, unknown roads, road times, mud and readings of the weather.

use super::*;
use crate::oracles::{RoadOracle, WeatherOracle, WeatherSample};
use crate::tests::{oracles, req, site_a, site_b, with_args, world};
use std::sync::atomic::{AtomicU32, Ordering};
use we_body::types::Wound;
use we_contracts::effect::Location;
use we_contracts::scales::WoundKind;
use we_core::id::{PlaceId, WoundId};
use we_core::scale::BodyPart;
use we_mind::person::work::Shift;

const HOME: PlaceId = PlaceId(91);
const WORK: PlaceId = PlaceId(92);
const MARKET: PlaceId = PlaceId(93);

/// 600 m of street between any two places; nobody arrives without a speed.
struct Street;
impl RoadOracle for Street {
    fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, pace: &WalkPace) -> Option<f64> {
        (pace.outdoors_ms > 0.0).then(|| 600.0 / pace.outdoors_ms / 60.0)
    }
}

/// The postman of the shared world with a home and a workplace, on shift now, standing at `here`.
fn postman(or: &WorldOracles, here: PlaceId) -> (WorldState, PersonId) {
    let (mut st, ids) = world(91, or);
    let me = ids[2];
    let local = st.clock_of(me).local(st.now);
    let p = st.people.get_mut(me).expect("postman");
    p.ext.home = Some(HOME);
    let job = p.econ.job.as_mut().expect("a postman has a job");
    job.place = Some(WORK);
    job.shift = Shift::new(
        local.minute,
        local.minute + local.day_minutes / 3,
        local.day_minutes,
    );
    let now = st.now;
    let to = Effect::Move {
        who: ActorId::Person(me),
        to: Location {
            place: here,
            pos: None,
        },
    };
    apply_effects(&mut st, or, &[to], None, now).expect("move");
    (st, me)
}

/// The same world with a leg that carries nothing: a wound of severity 5, or a tourniquet.
fn lamed(st: &WorldState, me: PersonId) -> [WorldState; 2] {
    let leg = |severity: u8, tourniquet_s: Option<f64>| {
        let mut st = st.clone();
        let mut w = Wound::new(
            WoundId(1),
            BodyPart::LeftLeg,
            WoundKind::Cut,
            severity,
            0.0,
            st.now,
        );
        w.tourniquet_s = tourniquet_s;
        st.people
            .get_mut(me)
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .wounds
            .push(w);
        st
    };
    [leg(5, None), leg(2, Some(60.0))]
}

fn place_of(st: &WorldState, who: PersonId) -> Option<PlaceId> {
    st.whereabouts.bound_for(ActorId::Person(who))
}

fn with_roads() -> WorldOracles {
    let mut or = oracles(false);
    or.roads = Some(std::sync::Arc::new(Street));
    or
}

#[test]
fn whoever_cannot_walk_does_not_flee() {
    // Without known roads too: the healthy flee in 0 minutes (unknown road), the lame stay.
    for (or, known) in [(with_roads(), true), (oracles(false), false)] {
        let (st, me) = postman(&or, MARKET);
        for mut hurt in lamed(&st, me) {
            let (out, _) = run(&mut hurt, &or, &mut NoExecutor, &req(me, FLEE), None);
            assert!(!out.done && out.n == 0, "{out:?}");
            assert_eq!(out.code().map(|c| c.as_str()), Some("body.impossible"));
            assert_eq!(place_of(&hurt, me), Some(MARKET));
        }
        let mut well = st;
        let (out, _) = run(&mut well, &or, &mut NoExecutor, &req(me, FLEE), None);
        assert!(out.done, "{out:?}");
        assert_eq!(out.cost.minutes > 1, known, "{:?}", out.cost);
        assert_eq!(place_of(&well, me), Some(HOME));
    }
}

fn go_to(me: PersonId, place: PlaceId) -> ActionRequest {
    ActionRequest {
        target: Some(TargetRef::Place(place)),
        ..req(me, GO_TO_PLACE)
    }
}

#[test]
fn whoever_cannot_walk_does_not_go_to_a_place() {
    for (or, known) in [(with_roads(), true), (oracles(false), false)] {
        let (st, me) = postman(&or, HOME);
        for mut hurt in lamed(&st, me) {
            let (out, _) = run(&mut hurt, &or, &mut NoExecutor, &go_to(me, MARKET), None);
            assert!(!out.done && out.n == 0, "{out:?}");
            assert_eq!(out.code().map(|c| c.as_str()), Some("body.impossible"));
            assert_eq!(place_of(&hurt, me), Some(HOME));
        }
        let mut well = st;
        let now = well.now;
        let road = crate::agents::road_between(&well, &or, me, HOME, MARKET, now);
        assert_eq!(road > 0, known);
        let (out, _) = run(
            &mut well,
            &or,
            &mut NoExecutor,
            &go_to(me, MARKET),
            Some(now),
        );
        assert!(out.done, "{out:?}");
        assert_eq!(out.cost.minutes, road, "the road at his own pace");
        assert_eq!(place_of(&well, me), Some(MARKET));
    }
}

/// DECISIONS.md 54: an unknown road takes 0 minutes in daily life, and the world says so, once.
#[test]
fn a_walk_over_an_unknown_road_is_told_once() {
    /// Roads that lead nowhere.
    struct NoRoute;
    impl RoadOracle for NoRoute {
        fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &WalkPace) -> Option<f64> {
            None
        }
    }
    let want = format!("{ROAD_GAP}:{ROAD_ABOUT}");
    let told = |ev: &[SimEvent]| {
        ev.iter()
            .filter(|e| matches!(e, SimEvent::Gap { code } if *code == want))
            .count()
    };
    let mut nowhere = oracles(false);
    nowhere.roads = Some(std::sync::Arc::new(NoRoute));
    for (or, gaps) in [(oracles(false), 1), (nowhere, 1), (with_roads(), 0)] {
        // A flight, a walk, a commute to work and one home from it.
        for (here, verb, to) in [
            (MARKET, FLEE, HOME),
            (HOME, GO_TO_PLACE, MARKET),
            (HOME, verbs::verb::WORK, WORK),
            (WORK, verbs::verb::REST, HOME),
        ] {
            let (mut st, me) = postman(&or, here);
            let request = if verb == GO_TO_PLACE {
                go_to(me, to)
            } else {
                req(me, verb)
            };
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &request, None);
            assert!(out.done, "{verb}: {out:?}");
            assert_eq!(place_of(&st, me), Some(to), "{verb}");
            assert_eq!(told(&ev), gaps, "{verb}: {ev:?}");
            assert_eq!(
                st.gaps
                    .seen()
                    .filter(|(c, _)| c.as_str() == ROAD_GAP)
                    .count(),
                gaps,
                "{verb}"
            );
            // The next walk does not tell it again.
            let (again, ev) = run(
                &mut st,
                &or,
                &mut NoExecutor,
                &go_to(me, if to == MARKET { HOME } else { MARKET }),
                None,
            );
            assert!(again.done, "{verb}: {again:?}");
            assert_eq!(told(&ev), 0, "{verb}: {ev:?}");
        }
        // Whoever stays has walked no road.
        let (st, me) = postman(&or, MARKET);
        for mut hurt in lamed(&st, me) {
            let (_, ev) = run(&mut hurt, &or, &mut NoExecutor, &req(me, FLEE), None);
            assert_eq!(told(&ev), 0, "{ev:?}");
        }
    }
}

/// The longest walk of the catalogue follows the body too: no legs, no journey, and the slower the
/// walker the longer it takes (w1 3.5.5).
#[test]
fn whoever_cannot_walk_does_not_travel() {
    let or = oracles(false);
    let trip = |who: PersonId| {
        with_args(
            req(who, "travel"),
            serde_json::json!({"cell": site_b().cell.0, "nth": site_b().nth}),
        )
    };
    let (st, me) = postman(&or, MARKET);
    for mut hurt in lamed(&st, me) {
        let (out, _) = run(&mut hurt, &or, &mut NoExecutor, &trip(me), None);
        assert!(!out.done && out.n == 0, "{out:?}");
        assert_eq!(out.code().map(|c| c.as_str()), Some("body.impossible"));
        assert_eq!(hurt.people.get(me).expect("me").core.site, site_a());
        assert_eq!(place_of(&hurt, me), Some(MARKET));
    }
    let old = st
        .people
        .iter()
        .find(|(_, p)| p.core.site == site_a() && p.core.age_years(st.now) > 60.0)
        .map(|(id, _)| id)
        .expect("an old neighbour");
    let km = site_km(&st, &or, site_a(), site_b()).expect("a distance");
    let [mine, slower] = [me, old].map(|who| {
        let mut st = st.clone();
        let ms = level_ms(&st, &or, who, st.now).expect("a body");
        let now = st.now;
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &trip(who), Some(now));
        assert!(out.done, "{out:?}");
        assert_eq!(i64::from(out.cost.minutes), trip_minutes(km, ms));
        // He is on the road now, at neither place, and there when the time is up.
        let on = st.people.get(who).expect("person");
        assert!(on.on_road() && !on.is_at(site_a()) && !on.is_at(site_b()));
        assert_eq!(place_of(&st, who), None);
        assert_eq!(
            judge(&st, &or, &req(who, "rest"))
                .code
                .as_ref()
                .map(|c| c.as_str()),
            Some("travelling")
        );
        let arrive = now.saturating_add(Span::minutes(i64::from(out.cost.minutes)));
        crate::daily::road::settle(&mut st, &or, arrive);
        let there = st.people.get(who).expect("person");
        assert!(
            !there.core.alive || there.is_at(site_b()),
            "{:?}",
            there.core.site
        );
        out.cost.minutes
    });
    assert!(slower > mine, "{slower} > {mine}");
}

/// The walk starts where the person stands: no free commute home from the workplace comes first.
#[test]
fn going_to_a_place_from_work_takes_its_own_road() {
    let or = with_roads();
    for to in [HOME, MARKET] {
        let (mut st, me) = postman(&or, WORK);
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &go_to(me, to), None);
        assert!(out.done && out.cost.minutes > 1, "{out:?}");
        let arrived: Vec<PlaceId> = ev
            .iter()
            .filter_map(|e| match e {
                SimEvent::Arrived { place, .. } => Some(*place),
                _ => None,
            })
            .collect();
        assert_eq!(arrived, [to]);
        assert_eq!(place_of(&st, me), Some(to));
    }
}

/// Warm rain at every place and time.
struct Rain;
impl WeatherOracle for Rain {
    fn at(&self, _: f64, _: f64, _: Instant) -> Option<WeatherSample> {
        Some(WeatherSample {
            air_c: 10.0,
            rh: 0.8,
            wind_m_s: 1.0,
            cloud: 0.9,
            precip_mm_h: 4.0,
            snow_mm_h: 0.0,
            fog: false,
        })
    }
}

/// The undecided mud of a flight is logged at the minute he set out, however the advance is cut:
/// not at the start of the slice, and not at his arrival.
#[test]
fn the_mud_gap_of_a_flight_has_the_time_of_the_flight() {
    let mut or = with_roads();
    or.weather = Some(std::sync::Arc::new(Rain));
    let mud = format!("{}:{}", crate::sky::MUD_GAP, crate::oracles::ROAD_MUD_ABOUT);
    // One call; a cut before the flight; a cut while he is on the road.
    for steps in [&[120][..], &[10, 110], &[23, 97]] {
        let (mut st, me) = postman(&or, MARKET);
        let flight = st.now.saturating_add(Span::minutes(20));
        // Only he acts, and only out of fear.
        let everybody: Vec<PersonId> = st.people.iter().map(|(id, _)| id).collect();
        for id in everybody {
            let p = st.people.get_mut(id).expect("person");
            p.plan.busy_until = flight.minute().0 + if id == me { 0 } else { 10_000 };
        }
        let p = st.people.get_mut(me).expect("me");
        p.econ.job = None;
        p.mind.fear = we_mind::mind::morale::FearAnchor {
            m: flight.minute().0,
            v: 100.0,
        };
        let mut log = Vec::new();
        for m in steps {
            let until = st.now.saturating_add(Span::minutes(*m));
            log.extend(
                crate::daily::advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"),
            );
        }
        let fled: Vec<(Instant, Instant, Instant)> = log
            .iter()
            .filter_map(|(t, e)| match e {
                SimEvent::Action {
                    actor,
                    verb,
                    done: true,
                    start,
                    end,
                    ..
                } if *actor == ActorId::Person(me) && verb.as_str() == FLEE => {
                    Some((*t, *start, *end))
                }
                _ => None,
            })
            .collect();
        let [(logged, start, end)] = fled[..] else {
            panic!("{steps:?}: one flight, not {fled:?}")
        };
        assert_eq!((logged, start), (flight, flight), "{steps:?}");
        assert!(
            end > flight.saturating_add(Span::minutes(3)),
            "the last cut finds him on the road: {end:?}"
        );
        let told: Vec<Instant> = log
            .iter()
            .filter(|(_, e)| matches!(e, SimEvent::Gap { code } if *code == mud))
            .map(|(t, _)| *t)
            .collect();
        assert_eq!(told, [flight], "{steps:?}");
    }
}

/// s01 3.9: a walk in the rain tells the undecided mud when its road crosses open ground, and only then.
#[test]
fn a_walk_tells_the_undecided_mud_of_open_ground_only() {
    /// 60 m of floor between any two places.
    struct Corridor;
    impl RoadOracle for Corridor {
        fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, pace: &WalkPace) -> Option<f64> {
            (pace.indoors_ms > 0.0).then(|| 60.0 / pace.indoors_ms / 60.0)
        }
    }
    let want = format!("{}:{}", crate::sky::MUD_GAP, crate::oracles::ROAD_MUD_ABOUT);
    let roads: [(std::sync::Arc<dyn RoadOracle>, usize); 2] = [
        (std::sync::Arc::new(Street), 1),
        (std::sync::Arc::new(Corridor), 0),
    ];
    for (road, told) in roads {
        let mut or = oracles(false);
        or.roads = Some(road);
        let (st, me) = postman(&or, MARKET);
        or.weather = Some(std::sync::Arc::new(Rain));
        for request in [go_to(me, HOME), req(me, FLEE)] {
            let mut st = st.clone();
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &request, None);
            assert!(out.done && out.cost.minutes > 0, "{out:?}");
            let gaps = ev
                .iter()
                .filter(|e| matches!(e, SimEvent::Gap { code } if *code == want))
                .count();
            assert_eq!(gaps, told, "{:?}: {ev:?}", request.verb);
        }
    }
}

#[test]
fn whoever_cannot_walk_does_not_commute_to_work() {
    let or = with_roads();
    let (st, me) = postman(&or, HOME);
    for mut hurt in lamed(&st, me) {
        let (out, _) = run(
            &mut hurt,
            &or,
            &mut NoExecutor,
            &req(me, verbs::verb::WORK),
            None,
        );
        assert!(!out.done && out.n == 0, "{out:?}");
        assert_eq!(out.code().map(|c| c.as_str()), Some("body.impossible"));
        assert_eq!(place_of(&hurt, me), Some(HOME));
        assert_eq!(
            hurt.people.get(me).expect("me").ext.arrived_work,
            None,
            "no attendance without an arrival"
        );
    }
    let mut well = st;
    assert!(
        run(
            &mut well,
            &or,
            &mut NoExecutor,
            &req(me, verbs::verb::WORK),
            None
        )
        .0
        .done
    );
    assert_eq!(place_of(&well, me), Some(WORK));
}

/// `Rain` that counts how often it is asked.
struct Counted(AtomicU32);
impl WeatherOracle for Counted {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Rain.at(lat, lon, at)
    }
}

/// The minutes of a walk and the undecided mud on it come from one reading of the outside.
#[test]
fn a_walk_reads_the_outside_once() {
    let mut or = with_roads();
    let (mut st, me) = postman(&or, HOME);
    let sky = std::sync::Arc::new(Counted(AtomicU32::new(0)));
    or.weather = Some(sky.clone());
    let (site, now) = (st.people.get(me).expect("me").core.site, st.now);
    crate::sky::outside_body_env(&st, &or, site, now);
    let once = sky.0.swap(0, Ordering::Relaxed);
    assert!(once > 0);
    let (road, told) = walk(&mut st, &or, me, HOME, MARKET, now);
    assert!(
        road > Span::minutes(0) && told.len() == 1,
        "{road:?}, {told:?}"
    );
    assert_eq!(sky.0.load(Ordering::Relaxed), once);
}

/// Everybody's shift asks whether he can walk to it: the weather outside is read only for a leg that
/// does not carry him, and for nobody else.
#[test]
fn the_weather_is_not_read_for_who_can_walk() {
    let mut or = with_roads();
    let (st, me) = postman(&or, HOME);
    let sky = std::sync::Arc::new(Counted(AtomicU32::new(0)));
    or.weather = Some(sky.clone());
    assert!(!cannot_walk(&st, &or, me, WORK, st.now));
    assert_eq!(sky.0.load(Ordering::Relaxed), 0);
    for hurt in lamed(&st, me) {
        assert!(cannot_walk(&hurt, &or, me, WORK, hurt.now));
    }
    // A configured walking speed of 0 on ice may stop a sound walker: the road is asked.
    or.body.cfg.ice_speed.walk = 0.0;
    let before = sky.0.load(Ordering::Relaxed);
    assert!(
        !cannot_walk(&st, &or, me, WORK, st.now),
        "no ice in warm rain"
    );
    assert!(sky.0.load(Ordering::Relaxed) > before);
}

#[test]
fn whoever_cannot_walk_home_from_work_rests_there() {
    let or = with_roads();
    let (st, me) = postman(&or, WORK);
    for mut hurt in lamed(&st, me) {
        let (out, _) = run(
            &mut hurt,
            &or,
            &mut NoExecutor,
            &req(me, verbs::verb::REST),
            None,
        );
        assert!(out.done, "{out:?}");
        assert_eq!(place_of(&hurt, me), Some(WORK));
    }
    let mut well = st;
    assert!(
        run(
            &mut well,
            &or,
            &mut NoExecutor,
            &req(me, verbs::verb::REST),
            None
        )
        .0
        .done
    );
    assert_eq!(place_of(&well, me), Some(HOME));
}

/// Deep water between the postman and his work keeps him at home; shallow water only slows him, and when it
/// has run off the road is dry again.
#[test]
fn deep_water_keeps_the_postman_at_home() {
    let or = with_roads();
    let (st, me) = postman(&or, HOME);
    let now = st.now;
    let site = site_a();
    let minute = |st: &WorldState, at: Instant| {
        st.sites
            .get(site)
            .expect("site")
            .ledger_minute(st.epoch, at)
    };
    let flooded = |depth_m: f64| {
        let mut st = st.clone();
        let from = minute(&st, now);
        let water = hz::FloodedPlace {
            event: "flood".to_string(),
            place: WORK,
            from,
            until: from + 1440,
            depth_m,
            flow_ms: 0.5,
        };
        st.sites
            .get_mut(site)
            .expect("site")
            .hazards
            .water
            .push(water);
        st
    };
    let road =
        |st: &WorldState, at: Instant| crate::agents::road_between(st, &or, me, HOME, WORK, at);
    let mut deep = flooded(2.0);
    assert!(cannot_walk(&deep, &or, me, WORK, now));
    let (out, _) = run(
        &mut deep,
        &or,
        &mut NoExecutor,
        &req(me, verbs::verb::WORK),
        Some(now),
    );
    assert!(!out.done && out.n == 0, "{out:?}");
    assert_eq!(out.code().map(|c| c.as_str()), Some("body.impossible"));
    assert_eq!(
        (
            place_of(&deep, me),
            deep.people.get(me).expect("me").ext.arrived_work
        ),
        (Some(HOME), None)
    );
    let after = now.saturating_add(Span::minutes(1441));
    assert!(!cannot_walk(&deep, &or, me, WORK, after));
    assert_eq!(
        road(&deep, after),
        road(&st, after),
        "the water has run off"
    );
    let mut shallow = flooded(0.3);
    assert!(road(&shallow, now) > road(&st, now), "wading takes longer");
    let (out, _) = run(
        &mut shallow,
        &or,
        &mut NoExecutor,
        &req(me, verbs::verb::WORK),
        Some(now),
    );
    assert!(out.done, "{out:?}");
    assert_eq!(place_of(&shallow, me), Some(WORK));
}

/// Depth times speed, for his mass, and the depth he has to swim from.
#[test]
fn a_strong_current_closes_a_ford() {
    use we_contracts::env::feet_hold;
    assert!(feet_hold(1.0, 1.0, 1.7, 70.0, 0.75));
    assert!(!feet_hold(1.0, 1.5, 1.7, 70.0, 0.75), "too fast");
    assert!(!feet_hold(1.0, 1.0, 1.7, 50.0, 0.75), "too light");
    assert!(!feet_hold(1.3, 0.0, 1.7, 70.0, 0.75), "too deep to stand");
}

/// `Street` with one shop, at `MARKET`.
struct Shops;
impl RoadOracle for Shops {
    fn road_minutes(&self, a: SiteId, b: PlaceId, c: PlaceId, pace: &WalkPace) -> Option<f64> {
        Street.road_minutes(a, b, c, pace)
    }
    fn nearest_kind(&self, _: SiteId, _: PlaceId, kind: PlaceKind) -> Option<PlaceId> {
        (kind == PlaceKind::Shop).then_some(MARKET)
    }
}

/// Food is bought in the shop; where the roads know no shop, at home as before, and who is held buys where he is.
#[test]
fn he_buys_in_the_shop() {
    let (street, mut shops) = (with_roads(), oracles(false));
    shops.roads = Some(std::sync::Arc::new(Shops));
    let (mut st, me) = postman(&street, WORK);
    let (now, buy) = (st.now, req(me, verbs::verb::BUY));
    assert_eq!(destination(&st, &shops, me, &buy, now), Some(MARKET));
    assert_eq!(destination(&st, &street, me, &buy, now), Some(HOME));
    let other = st
        .people
        .iter()
        .map(|(id, _)| id)
        .find(|p| {
            *p != me
                && st
                    .people
                    .get(*p)
                    .is_some_and(|p| p.core.site == site_a() && p.core.age_years(now) > 20.0)
        })
        .expect("a neighbour");
    st.whereabouts
        .relocate(ActorId::Person(other), WORK, None, now);
    let grab = Effect::Grab {
        who: ActorId::Person(other),
        target: ActorId::Person(me),
        on: true,
    };
    apply_effects(&mut st, &shops, &[grab], None, now).expect("held");
    assert_eq!(destination(&st, &shops, me, &buy, now), None);
}

/// The hurt man goes to his healer and is dressed there; an unconscious healer dresses nobody.
#[test]
fn the_hurt_man_is_dressed_by_his_healer() {
    let or = with_roads();
    let (mut st, me) = postman(&or, HOME);
    let now = st.now;
    let healer = st
        .people
        .iter()
        .map(|(id, _)| id)
        .find(|p| {
            *p != me
                && st
                    .people
                    .get(*p)
                    .is_some_and(|p| p.core.site == site_a() && p.core.age_years(now) > 20.0)
        })
        .expect("a neighbour");
    st.whereabouts
        .relocate(ActorId::Person(healer), MARKET, None, now);
    st.people
        .get_mut(healer)
        .expect("a neighbour")
        .core
        .occupation = Some("healer".to_string());
    // There he is looked for.
    st.people.get_mut(healer).expect("a neighbour").ext.home = Some(MARKET);
    let wound = Wound::new(WoundId(1), BodyPart::LeftArm, WoundKind::Cut, 2, 5.0, now);
    st.people
        .get_mut(me)
        .and_then(|p| p.body.as_mut())
        .expect("body")
        .wounds
        .push(wound);
    let ask = ActionRequest {
        target: Some(TargetRef::Actor(ActorId::Person(healer))),
        ..req(me, SEEK_CARE)
    };
    let mut out_cold = st.clone();
    out_cold
        .people
        .get_mut(healer)
        .and_then(|p| p.body.as_mut())
        .expect("body")
        .vit
        .loc_cause = Some(we_body::types::LocCause::Shock);
    let (out, _) = run(
        &mut out_cold,
        &or,
        &mut crate::ports::LocalExecutor,
        &ask,
        Some(now),
    );
    // He finds him senseless.
    assert_eq!(
        out.verdict.code.as_ref().map(|c| c.as_str()),
        Some("care.no_healer")
    );
    // A healer without cloth, when the hurt man has none either, is no healer to go to.
    let mut bare = st.clone();
    for who in [me, healer] {
        let cloth: Vec<_> = bare
            .items
            .on(ActorId::Person(who))
            .iter()
            .filter(|it| crate::ports::BANDAGE_SPECS.contains(&it.spec.as_str()))
            .map(|it| it.id)
            .collect();
        for id in cloth {
            bare.items.remove(id);
        }
    }
    let (out, _) = run(
        &mut bare,
        &or,
        &mut crate::ports::LocalExecutor,
        &ask,
        Some(now),
    );
    assert!(!out.done && out.cost.minutes == 0, "{out:?}");
    let (out, _) = run(
        &mut st,
        &or,
        &mut crate::ports::LocalExecutor,
        &ask,
        Some(now),
    );
    assert!(out.done, "{out:?}");
    assert_eq!(place_of(&st, me), Some(MARKET), "he is at the healer's");
    let treated = st
        .people
        .get(me)
        .and_then(|p| p.body.as_ref())
        .expect("body")
        .wounds[0]
        .treated;
    assert_eq!(treated, we_contracts::scales::Treatment::Dressing);
    assert!(out.cost.minutes >= 1, "{out:?}");
}

/// Whom he wronged does not talk to him; whom he did not does.
#[test]
fn who_bears_a_grudge_does_not_talk() {
    let or = oracles(false);
    let (mut st, me) = postman(&or, MARKET);
    let now = st.now;
    let other = st
        .people
        .iter()
        .map(|(id, _)| id)
        .find(|p| {
            *p != me
                && st
                    .people
                    .get(*p)
                    .is_some_and(|p| p.core.site == site_a() && p.core.age_years(now) > 20.0)
        })
        .expect("a neighbour");
    st.whereabouts
        .relocate(ActorId::Person(other), MARKET, None, now);
    let talk = ActionRequest {
        target: Some(TargetRef::Actor(ActorId::Person(other))),
        ..req(me, verbs::verb::TALK)
    };
    let mut friendly = st.clone();
    let (out, _) = run(&mut friendly, &or, &mut NoExecutor, &talk, Some(now));
    assert!(out.done, "{out:?}");
    assert!(out.effects.iter().any(|e| matches!(e, Effect::Need { who, need: we_contracts::scales::NeedKey::Social, .. } if *who == other)), "both have talked");
    st.ties.insert(
        other,
        me,
        we_mind::person::ties::Tie::new(-40, 0, now.minute().0),
    );
    let (out, _) = run(&mut st, &or, &mut NoExecutor, &talk, Some(now));
    assert!(!out.done);
    assert_eq!(
        out.verdict.reason.as_ref().map(|c| c.as_str()),
        Some("talk.refused")
    );
    st.whereabouts
        .relocate(ActorId::Person(other), HOME, None, now);
    assert_eq!(
        judge(&st, &or, &talk).code.as_ref().map(|c| c.as_str()),
        Some("target.away")
    );
}
