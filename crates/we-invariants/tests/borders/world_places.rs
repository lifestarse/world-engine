//! we-world on other ground: no air, another weight, another day and year, and a whole generated planet.
use crate::common::*;
use we_contracts::config::BarePlace;
use we_contracts::genesis::TechTier;
use we_core::time::Span;
use we_invariants::{below_zero, none, within};
use we_sim::air::air_at;
use we_sim::life::PersonKind;
use we_sim::sky::outside_body_env;
use we_sim::vital::conception_chance;
use we_sim::SimEvent;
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
                within(name, 180, move || {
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
                        let or = e.god().oracles();
                        // What the sky tells the bodies is of this ground too.
                        for env in [
                            Some(outside_body_env(st, or, e.info().home_site, e.now())),
                            air_at(st, or, e.info().home_site, None, e.now()),
                        ] {
                            let env = env.unwrap();
                            assert_eq!(env.gravity_ms2, Some(place.physics.gravity_ms2), "{name}");
                            let hpa = env.pressure_hpa.unwrap();
                            assert!((hpa - 1000.0 * place.physics.pressure_bar).abs() < 1e-6);
                        }
                        bad.extend(faults_of_books(st));
                        bad.extend(below_zero(&we_core::canon::to_value(st).unwrap(), &AMOUNTS));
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
    within("a planet", 180, || {
        let cfg = EngineConfig {
            cosmos_subdiv: 2,
            tech: Default::default(),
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
                &below_zero(&we_core::canon::to_value(st).unwrap(), &AMOUNTS),
            );
            none("a planet", &lost_things(st));
        }
    });
}

/// Children come by the time that passes and not by the number of sunrises.
#[test]
fn a_long_day_has_more_conceptions() {
    let kind = PersonKind::human();
    for tech in TechTier::ALL {
        let of = |day_min: u32| conception_chance(*tech, &kind, day_min).unwrap();
        let ten_days = 1.0 - we_core::math::powi(1.0 - of(1440), 10);
        assert!(
            of(1440) > 0.0 && (of(14_400) / ten_days - 1.0).abs() < 1e-9,
            "{tech:?}: {} in a day of ten days, {ten_days} in ten days",
            of(14_400)
        );
    }
}

/// A town of eight where only the day has another length.
fn with_days_of(day_min: u32) -> World {
    let mut cfg = EngineConfig::bare();
    let p = &mut cfg.bare_place;
    p.day_min = day_min;
    p.spring_equinox_day = (p.year_s / (f64::from(day_min) * 60.0) / 4.0).floor();
    made(5, 8, cfg)
}

/// Food goes by the time that passes: on days as long as four of ours nobody gets thin in two months.
#[test]
fn a_long_day_feeds_its_people() {
    within("days of 96 h", 180, || {
        let mut e = with_days_of(4 * 1440);
        for days in [3, 60] {
            e.advance(Span::std_days(days)).unwrap();
        }
        let st = e.god().state();
        let grown = st
            .people
            .values()
            .filter(|p| p.core.alive && p.core.age_years(e.now()) > 18.0);
        let mut kept: Vec<f64> = grown
            .filter_map(|p| p.body.as_ref())
            .map(|b| b.needs.reserves.kg / b.needs.reserves.kg0)
            .collect();
        kept.sort_by(f64::total_cmp);
        // The half and not everybody: a nursing mother gets thin on short days too.
        assert!(
            kept.len() > 3 && kept[kept.len() / 2] > 0.97,
            "share of the weight that is left: {kept:?}"
        );
    });
}

/// Mild air, water and food: the length of the day alone kills nobody in the first three days.
#[test]
fn a_long_day_kills_nobody() {
    let bad: Vec<String> = [5760, 14_400, 57_600]
        .into_iter()
        .flat_map(|day_min| {
            let mut e = with_days_of(day_min);
            e.advance(Span::std_days(3)).unwrap();
            let died = |r: &(_, SimEvent)| match &r.1 {
                SimEvent::PersonDied { at, cause, .. } => {
                    Some(format!("a day of {day_min} min: dead of {cause} at {at:?}"))
                }
                _ => None,
            };
            sim_rows(&e).iter().filter_map(died).collect::<Vec<_>>()
        })
        .collect();
    none("deaths", &bad);
}
