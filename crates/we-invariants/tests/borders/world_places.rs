//! we-world on other ground: no air, another weight, another day and year, and a whole generated planet.
use crate::common::*;
use we_contracts::config::BarePlace;
use we_core::time::Span;
use we_invariants::{below_zero, none, within};
use we_world::EngineConfig;

const AMOUNTS: [&str; 8] = [
    "kg",
    "fat_kg",
    "lean_kg",
    "gut_kcal",
    "gut_ml",
    "water_def_ml",
    "lost_l",
    "mass_kg",
];

fn places() -> Vec<(&'static str, BarePlace, f64)> {
    let earth = BarePlace::default();
    let with = |g: f64, bar: f64, o2: f64, day_min: u32, year_d: f64| {
        let mut p = earth;
        (
            p.physics.gravity_ms2,
            p.physics.pressure_bar,
            p.physics.o2_bar,
        ) = (g, bar, o2);
        (p.day_min, p.year_s) = (day_min, year_d * 86_400.0);
        // Spring begins after a quarter of the year.
        p.spring_equinox_day = (p.year_s / (f64::from(day_min) * 60.0) / 4.0).floor();
        p
    };
    vec![
        ("light, thin air", with(3.7, 0.4, 0.15, 1477, 687.0), -5.0),
        ("heavy, thick air", with(20.0, 4.0, 0.4, 600, 90.0), 30.0),
        ("no air", with(1.6, 0.0, 0.0, 1440, 365.0), -60.0),
        ("a day of 40 days", with(9.0, 1.0, 0.2, 57_600, 200.0), 15.0),
        ("a year of 10 days", with(9.0, 1.0, 0.2, 1440, 10.0), 15.0),
    ]
}

#[test]
fn a_town_on_other_ground_keeps_its_numbers() {
    let runs: Vec<_> = places()
        .into_iter()
        .map(|(name, place, air_c)| {
            std::thread::spawn(move || {
                within(name, 60, move || {
                    let mut cfg = EngineConfig::bare();
                    cfg.bare_place = place;
                    if let Some(w) = cfg.bare_weather.as_mut() {
                        w.air_c = air_c;
                    }
                    let mut e = made(5, 8, cfg);
                    let mut bad = Vec::new();
                    // The world stands on the ground it was given and not on the Earth.
                    let or = e.god().oracles();
                    assert_eq!(or.gravity_ms2(), place.physics.gravity_ms2, "{name}");
                    let here = or.place(e.god().state(), place.lat, place.lon, e.now());
                    assert_eq!(here, Some(place.physics), "{name}");
                    let site = e.god().site(e.info().home_site).unwrap();
                    assert_eq!(site.day_min(), place.day_min, "{name}");
                    // Lived, then skipped.
                    for days in [3, 60] {
                        e.advance(Span::std_days(days)).unwrap();
                        hash(&e);
                        let st = e.god().state();
                        bad.extend(faults_of_books(st));
                        bad.extend(below_zero(&serde_json::to_value(st).unwrap(), &AMOUNTS));
                    }
                    bad.into_iter()
                        .map(|f| format!("{name}: {f}"))
                        .collect::<Vec<_>>()
                })
            })
        })
        .collect();
    let bad: Vec<String> = runs.into_iter().flat_map(|r| r.join().unwrap()).collect();
    none("other ground", &bad);
}

/// A generated planet with its weather, its countries and its towns.
#[test]
fn a_whole_planet_keeps_its_books() {
    within("a planet", 60, || {
        let cfg = EngineConfig {
            cosmos_subdiv: 2,
            ..EngineConfig::default()
        };
        let mut e = made(42, 8, cfg);
        for days in [2, 40] {
            e.advance(Span::std_days(days)).unwrap();
            hash(&e);
            let st = e.god().state();
            none("a planet", &faults_of_books(st));
            none(
                "a planet",
                &below_zero(&serde_json::to_value(st).unwrap(), &AMOUNTS),
            );
            none("a planet", &lost_things(st));
        }
    });
}
