//! `GodView` queries the CLI relies on: `sky_at` (tests:TW-07) and `deaths` (life:WB-14).
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_core::id::{EventSeq, WorldSeed};
use we_core::record::MemStore;
use we_core::time::Span;
use we_world::{Engine, EngineConfig};

#[test]
fn sky_at_refuses_points_out_of_range() {
    let e = bare(1, 1);
    let g = e.god();
    let now = e.now();
    for (lat, lon) in [
        (91.0, 0.0),
        (-90.5, 0.0),
        (f64::NAN, 0.0),
        (0.0, f64::NAN),
        (0.0, 400.0),
        (0.0, f64::INFINITY),
    ] {
        assert!(
            g.sky_at(lat, lon, now).is_none(),
            "({lat}, {lon}) must be refused"
        );
    }
    // The edges of the range are points like any other.
    assert!(g.sky_at(90.0, 360.0, now).is_some());
    assert!(g.sky_at(-90.0, -360.0, now).is_some());
}

#[test]
fn a_bare_world_has_no_sun_and_gives_the_configured_light() {
    let e = bare(2, 1);
    let s = e.god().sky_at(10.0, 20.0, e.now()).unwrap();
    assert!(s.sun.is_none() && s.view.is_none());
    assert_eq!(s.lux, EngineConfig::bare().bare_lux);
    let cloud = EngineConfig::bare().bare_weather.unwrap().cloud;
    assert_eq!(s.cloud, Some(cloud));
    assert_eq!(s.t_s, e.god().state().epoch.seconds(e.now()));
}

#[test]
fn with_a_planet_the_light_is_the_full_sky_under_the_cloud_and_the_fog() {
    let mut e =
        Engine::genesis(WorldSeed(1), &spec(2), full_cfg(), MemStore::new()).expect("full genesis");
    // Several instants across a day, so the sun is seen both up and down.
    let mut saw_day = false;
    let mut saw_night = false;
    for _ in 0..8 {
        let now = e.now();
        let s = e.god().sky_at(-33.9, 151.2, now).unwrap();
        let sun = s.sun.expect("a planet has a sun");
        assert!((-90.0..=90.0).contains(&sun.altitude_deg), "{sun:?}");
        assert!((0.0..360.0).contains(&sun.azimuth_deg), "{sun:?}");
        assert!(sun.declination_deg.abs() <= 90.0, "{sun:?}");
        let cloud = s.cloud.expect("a planet has weather");
        assert!((0.0..=1.0).contains(&cloud));
        // The glue: exactly the w1 3.27 light of the full sky under the weather of the hour.
        let w = e
            .god()
            .oracles()
            .weather
            .as_ref()
            .unwrap()
            .at(-33.9, 151.2, now)
            .unwrap();
        let view = s.view.as_ref().expect("a planet has a sky");
        assert_eq!(
            s.lux,
            Some(we_sky::light::lux_outdoor(view, w.cloud, w.fog).unwrap())
        );
        saw_day |= sun.altitude_deg > 0.0;
        saw_night |= sun.altitude_deg < 0.0;
        e.advance(Span::hours(3)).unwrap();
    }
    assert!(saw_day && saw_night, "a day has both");
}

#[test]
fn deaths_lists_everyone_who_died_controlled_or_not() {
    // At 120 the medieval hazard is 0.00013 x e^10.56 = 5.0 a year, so nobody lives 22 years more.
    let mut s = spec(1);
    s.age_years = Some(120.0);
    let mut e = Engine::genesis(WorldSeed(5), &s, EngineConfig::bare(), MemStore::new())
        .expect("bare genesis");
    let head = e.info().head.unwrap();
    let h0 = e.head();
    assert!(e.god().deaths(EventSeq(1), h0).unwrap().is_empty());
    e.advance(Span::minutes(22 * we_core::time::MINUTES_PER_YEAR))
        .unwrap();
    let dead = e.god().deaths(h0.next(), e.head()).unwrap();
    assert!(dead.contains(&head), "{dead:?}");
    let mut not_alive: Vec<_> = e
        .god()
        .state()
        .people
        .iter()
        .filter(|(_, p)| !p.core.alive)
        .map(|(id, _)| id)
        .collect();
    let mut sorted = dead.clone();
    sorted.sort();
    not_alive.sort();
    assert_eq!(sorted, not_alive);
    // A window before the deaths has none.
    assert!(e.god().deaths(EventSeq(1), h0).unwrap().is_empty());
}
