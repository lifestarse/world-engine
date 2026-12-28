//! Tests that a storm of a watched day hurts people by where they stood at its minute.

use super::*;
use crate::action::NoExecutor;
use crate::oracles::{GraphRoads, WeatherOracle, WeatherSample};
use crate::tests::{site_a, spot, world, Mild};
use std::sync::Arc;
use we_contracts::keys::ControllerId;
use we_contracts::scales::{Light, PlaceKind};
use we_contracts::space::PlaceGraph;
use we_core::id::{PlaceId, WorldSeed};
use we_hazards::local as hz;

/// Mild days without any storm of their own.
struct Calm;
impl WeatherOracle for Calm {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Mild.at(lat, lon, at)
    }
    fn hazard_hours(
        &self,
        _lat: f64,
        _lon: f64,
        _start: Instant,
        hours: u32,
    ) -> Option<Vec<hz::HazardHour>> {
        Some(vec![hz::HazardHour::calm(15.0, 60.0); hours as usize])
    }
    fn month_climate(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<hz::MonthClimate> {
        Some(hz::MonthClimate {
            precip_mm: 60.0,
            norm_precip_mm: 60.0,
            spi3: 0.0,
            months_per_year: 12.0,
        })
    }
}

const STORM: &str = "only.x";
const HOUSE: PlaceId = PlaceId(301);
const FIELD: PlaceId = PlaceId(304);

/// Site A with a house where all its people live and a field. Every other one, from the first, stands in
/// the field, the rest at home. Controllers drive all of them, so nobody walks away.
fn field_and_house() -> (WorldState, WorldOracles, Vec<(PersonId, PlaceId)>) {
    let places = vec![
        spot(HOUSE, PlaceKind::Hall, Light::Indoor),
        spot(FIELD, PlaceKind::Field, Light::Outdoor),
    ];
    let graph = PlaceGraph {
        seed: WorldSeed(1),
        settlement: site_a(),
        places,
        links: Vec::new(),
        doors: Vec::new(),
        home: None,
        work: None,
    };
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(Calm));
    or.roads = Some(Arc::new(GraphRoads {
        graphs: [(site_a(), graph)].into_iter().collect(),
        opts: Default::default(),
    }));
    let (mut st, _) = world(71, &or);
    let ids = st.residents(site_a());
    let stands: Vec<(PersonId, PlaceId)> = ids
        .iter()
        .enumerate()
        .map(|(i, pid)| (*pid, if i % 2 == 0 { FIELD } else { HOUSE }))
        .collect();
    for (n, (pid, place)) in (1..).zip(&stands) {
        st.set_control(*pid, ControlKind::External(ControllerId(n)))
            .expect("control");
        let p = st.people.get_mut(*pid).expect("p");
        p.ext.home = Some(HOUSE);
        p.core.dies = Instant::MAX;
        st.whereabouts
            .place(ActorId::Person(*pid), *place, None, None)
            .expect("placed");
    }
    assert_eq!(st.sites.get(site_a()).expect("site").lod, Lod::Active);
    (st, or, stands)
}

/// Puts a storm that fells a tree on everybody in the open at `minute` of the local day `day`.
fn storm(st: &mut WorldState, day: i64, minute: i64) {
    let now = st.now;
    let epoch = st.epoch;
    let s = st.sites.get_mut(site_a()).expect("site");
    s.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
    s.hazards.state.day = Some(s.clock(epoch).local(now).day.0 - 1);
    let data = hz::HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    };
    s.hazards.events.push(hz::HazardEvent {
        id: STORM.into(),
        day,
        minute,
        dur_min: 60,
        near: true,
        start: day * i64::from(s.day_min()) + minute,
        data,
    });
}

/// Everybody met the storm, and it hurt those alone who stood in the field.
fn assert_hurt_in_the_field(st: &WorldState, stood: &[(PersonId, PlaceId)]) {
    let met = st
        .sites
        .get(site_a())
        .expect("site")
        .hazards
        .applied
        .get(STORM)
        .cloned()
        .unwrap_or_default();
    for (pid, place) in stood {
        assert!(met.contains(pid), "the storm came: {met:?}");
        let p = st.people.get(*pid).expect("p");
        let hurt = !p.core.alive || !p.body.as_ref().expect("body").wounds.is_empty();
        assert_eq!(hurt, *place == FIELD, "{pid:?} stood in {place:?}");
    }
}

/// stubs:S12: a day the running world steps meets people where they stand. A storm that fells a tree on
/// everybody in the open hurts who is in the field, though he has a home, and spares who is at home.
#[test]
fn s12_a_storm_of_a_watched_day_hurts_who_stands_in_the_field() {
    let (mut st, or, stands) = field_and_house();
    let clock = st.sites.get(site_a()).expect("site").clock(st.epoch);
    // Tomorrow: a storm of this morning would lie before anybody acted.
    let day = clock.local(st.now).day.0 + 1;
    storm(&mut st, day, 600);
    advance(
        &mut st,
        &or,
        &mut NoExecutor,
        clock.day_start(LocalDay(day + 1)),
    )
    .expect("advance");
    assert_hurt_in_the_field(&st, &stands);
}

/// space-place-graph#0, #16: the strike at 14:00 meets people where they were at 14:00. Who
/// worked in the field and went home at 18:00 is hurt; who was at home and went to the field then is not.
/// So it is too when the world is saved and loaded between the storm and midnight, and the pass at midnight keeps no
/// more of the day's movements than where everybody stands.
#[test]
fn a_storm_of_the_afternoon_meets_people_where_they_were_then() {
    use we_contracts::effect::{Effect, Location};
    for reload in [false, true] {
        let (mut st, or, stood) = field_and_house();
        let clock = st.sites.get(site_a()).expect("site").clock(st.epoch);
        let day = clock.local(st.now).day.0 + 1;
        storm(&mut st, day, 14 * 60);
        let evening = clock
            .day_start(LocalDay(day))
            .saturating_add(we_core::time::Span::minutes(18 * 60));
        advance(&mut st, &or, &mut NoExecutor, evening).expect("advance");
        for (pid, place) in &stood {
            let to = Location {
                place: if *place == FIELD { HOUSE } else { FIELD },
                pos: None,
            };
            crate::effects::apply_effects(
                &mut st,
                &or,
                &[Effect::Move {
                    who: ActorId::Person(*pid),
                    to,
                }],
                None,
                evening,
            )
            .expect("move");
        }
        if reload {
            let saved = serde_json::to_string(&st.whereabouts).expect("saved");
            st.whereabouts = serde_json::from_str(&saved).expect("loaded");
        }
        advance(
            &mut st,
            &or,
            &mut NoExecutor,
            clock.day_start(LocalDay(day + 1)),
        )
        .expect("advance");
        assert_hurt_in_the_field(&st, &stood);
        for (pid, _) in &stood {
            let kept = st
                .whereabouts
                .events()
                .into_iter()
                .filter(|e| e.person == ActorId::Person(*pid))
                .count();
            assert_eq!(kept, 1, "{pid:?}");
        }
    }
}

/// A hazard strikes at its own minute: who dies of it dies then and acts no more, and a wound is as old at midnight as
/// the hours since.
#[test]
fn a_storm_strikes_at_its_own_minute() {
    let (mut st, or, stood) = field_and_house();
    let clock = st.sites.get(site_a()).expect("site").clock(st.epoch);
    let day = clock.local(st.now).day.0 + 1;
    storm(&mut st, day, 600);
    let struck = clock
        .day_start(LocalDay(day))
        .saturating_add(Span::minutes(600));
    assert_eq!(
        crate::hazards::next_strike(&st, site_a(), clock.day_start(LocalDay(day)))
            .map(|t| t <= struck),
        Some(true),
        "the world stops there"
    );
    let ev = advance_timed(
        &mut st,
        &or,
        &mut NoExecutor,
        clock.day_start(LocalDay(day + 1)),
    )
    .expect("advance");
    for (pid, _) in stood.iter().filter(|(_, place)| *place == FIELD) {
        let p = st.people.get(*pid).expect("p");
        if !p.core.alive {
            assert!(p.core.dies >= struck, "{pid:?} died at {:?}", p.core.dies);
            assert!(!ev.iter().any(|(_, e)| matches!(e, SimEvent::Action { actor, start, .. } if *actor == ActorId::Person(*pid) && *start >= p.core.dies)), "{pid:?} acts after his death");
            continue;
        }
        for w in &p.body.as_ref().expect("body").wounds {
            assert!(
                (w.age_s - 14.0 * 3600.0).abs() < 1.0,
                "{pid:?}: a wound of {} s",
                w.age_s
            );
        }
    }
}

/// The stormy days are the same however they are lived.
#[test]
fn stormy_days_do_not_depend_on_the_split() {
    let whole = 10 * 1440;
    let run = |step: i64| {
        let (mut st, or) = crate::tests::stormy_world(44);
        let until = st.now.saturating_add(Span::minutes(whole));
        let mut ev = Vec::new();
        while st.now < until {
            let to = st.now.saturating_add(Span::minutes(step)).min(until);
            ev.extend(advance_timed(&mut st, &or, &mut NoExecutor, to).expect("advance"));
        }
        let hazards: Vec<(Instant, SimEvent)> = ev
            .into_iter()
            .filter(|(_, e)| matches!(e, SimEvent::Hazard { .. } | SimEvent::PersonDied { .. }))
            .collect();
        (hazards, st.fingerprint().expect("fp"))
    };
    let (one, cut) = (run(whole), run(7 * 60));
    assert!(!one.0.is_empty(), "it storms");
    assert_eq!(one.0, cut.0);
    assert_eq!(one.1, cut.1);
}
