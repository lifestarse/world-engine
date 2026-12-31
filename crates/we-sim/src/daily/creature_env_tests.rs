//! Test that the daily step of creatures reads one outside weather sample and needs no ground data.

use super::*;
use crate::oracles::{WeatherOracle, WeatherSample};
use crate::state::Creature;
use crate::tests::{oracles, site_a, world};
use std::sync::{Arc, Mutex};
use we_core::id::CreatureId;
use we_core::time::Span;

/// Cold rain at every hour; keeps the instants it was asked for.
#[derive(Default)]
struct Asked(Mutex<Vec<Instant>>);
impl WeatherOracle for Asked {
    fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
        self.0.lock().expect("asked").push(at);
        Some(WeatherSample {
            air_c: 4.0,
            rh: 0.9,
            wind_m_s: 3.0,
            cloud: 1.0,
            precip_mm_h: 2.0,
            snow_mm_h: 0.0,
            fog: false,
        })
    }
}

#[test]
fn creatures_read_one_weather_sample_and_miss_nothing_of_the_ground() {
    let mut or = oracles(false);
    let (mut st, ids) = world(75, &or);
    let wx = Arc::new(Asked::default());
    or.weather = Some(wx.clone());
    or.cfg.mud_rain_mm = Some(5.0);
    let (from, at) = (st.now, st.now.saturating_add(Span::minutes(60)));
    let ctx = StepCtx {
        day_min: 1440.0,
        local_min: 0.0,
    };
    let start = st
        .people
        .get(ids[0])
        .and_then(|p| p.body.clone())
        .expect("body");
    let stepped = |env: &BodyEnv| {
        let mut b = start.clone();
        b.step(
            at.since(from).as_seconds_f64(),
            env,
            &BodyAction::default(),
            &ctx,
            &or.body,
            &mut Vec::new(),
        );
        b
    };
    // The full outside environment: 6 mm of rain in the hours before made mud.
    let full = crate::sky::outside_body_env(&st, &or, site_a(), at);
    assert_eq!(full.surface, Some(we_contracts::scales::Surface::Mud));
    let mut want = stepped(&full);
    assert_ne!(
        want,
        stepped(&BodyEnv::default()),
        "the weather reaches the body"
    );

    // What passed through a creature is booked at the end of its step.
    want.needs.reserves.take_book();

    for n in 0..2 {
        let id = CreatureId(77 + n);
        st.creatures.insert(
            id,
            Creature {
                id,
                species: None,
                site: site_a(),
                alive: true,
                body: Some(start.clone()),
                cursor: Some(from),
                name: String::new(),
            },
        );
    }
    wx.0.lock().expect("asked").clear();
    creatures(&mut st, &or, site_a(), at, &ctx, &mut Vec::new());
    assert_eq!(
        *wx.0.lock().expect("asked"),
        vec![at],
        "one sample for all creatures, none of the hours before"
    );
    for n in 0..2 {
        let c = st.creatures.get(CreatureId(77 + n)).expect("creature");
        assert_eq!(
            c.body.as_ref(),
            Some(&want),
            "the ground changes nothing in the body step"
        );
    }
}
