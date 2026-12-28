//! we-planet and we-sky: a planet that is not the Earth gives numbers, never NaN, less than nothing or a hang.
use we_core::canon::to_canon_string;
use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_invariants::{none, within};
use we_planet::{generate, PlanetOverrides};
use we_sky::calendar::{Calendar, CalendarConfig};
use we_sky::sky::sun_at;
use we_sky::system::{build_system, earth_spec, LockMode};
use we_sky::weather::fixtures;
use we_sky::weather::{WeatherEngine, WeatherPoint};

fn earth() -> PlanetOverrides {
    PlanetOverrides::earth_at(2)
}

fn planets() -> Vec<(&'static str, PlanetOverrides)> {
    vec![
        ("the Earth", earth()),
        (
            "a light world",
            PlanetOverrides {
                mass: Some(0.05),
                ..earth()
            },
        ),
        (
            "a heavy world",
            PlanetOverrides {
                mass: Some(8.0),
                ..earth()
            },
        ),
        (
            "no air",
            PlanetOverrides {
                o2_bar: Some(0.0),
                n2_factor: Some(0.0),
                co2_factor: Some(0.0),
                ..earth()
            },
        ),
        (
            "thick air",
            PlanetOverrides {
                n2_factor: Some(50.0),
                ..earth()
            },
        ),
        (
            "a day of 3 h",
            PlanetOverrides {
                rotation_h: Some(3.0),
                ..earth()
            },
        ),
        (
            "a day of 2000 h",
            PlanetOverrides {
                rotation_h: Some(2000.0),
                ..earth()
            },
        ),
        (
            "locked",
            PlanetOverrides {
                rotation_h: None,
                tidally_locked: Some(true),
                ..earth()
            },
        ),
        (
            "a short hot year",
            PlanetOverrides {
                a_au: Some(0.1),
                moons: Some(Vec::new()),
                ..earth()
            },
        ),
        (
            "a long cold year",
            PlanetOverrides {
                a_au: Some(8.0),
                ..earth()
            },
        ),
        (
            "a stretched orbit",
            PlanetOverrides {
                eccentricity: Some(0.6),
                moons: Some(Vec::new()),
                ..earth()
            },
        ),
        (
            "on its side",
            PlanetOverrides {
                obliquity: Some(90.0),
                ..earth()
            },
        ),
        (
            "dry",
            PlanetOverrides {
                water_fraction: Some(0.0),
                ..earth()
            },
        ),
        (
            "drowned",
            PlanetOverrides {
                water_fraction: Some(0.05),
                ..earth()
            },
        ),
    ]
}

#[test]
fn a_planet_has_no_nan_and_no_negative_amounts() {
    let work: Vec<_> = planets()
        .into_iter()
        .map(|(name, ov)| {
            std::thread::spawn(move || {
                within(name, 180, move || {
                    let mut bad = Vec::new();
                    // A planet that cannot exist may be refused, not made up.
                    let p = match generate(7, 1, &ov) {
                        Ok(p) => p,
                        Err(e) => return (name, false, vec![format!("{name}: refused: {e}")]),
                    };
                    let d = p.data();
                    if let Err(e) = to_canon_string(d) {
                        bad.push(format!("{name}: {e}"));
                    }
                    let c = &d.columns;
                    for (what, col) in [
                        ("rain", &c.precip_mm),
                        ("evaporation", &c.pet_mm),
                        ("runoff", &c.runoff_mm),
                        ("river flow", &c.flow_km3y),
                        ("growth", &c.npp_g_m2_y),
                        ("soil", &c.soil_depth_m),
                    ] {
                        if let Some(x) =
                            col.iter().map(|(_, x)| *x).find(|x| x.is_nan() || *x < 0.0)
                        {
                            bad.push(format!("{name}: {what} {x}"));
                        }
                    }
                    for ((_, rain), (_, off)) in c.precip_mm.iter().zip(c.runoff_mm.iter()) {
                        if *off > rain + 0.11 {
                            bad.push(format!("{name}: {off} mm run off of {rain} mm of rain"));
                        }
                    }
                    for (what, x) in [
                        ("air", d.atmosphere.pressure_bar),
                        ("water", d.atmosphere.surface_water_km3),
                        ("gravity", d.body.gravity_ms2),
                    ] {
                        if x.is_nan() || x < 0.0 {
                            bad.push(format!("{name}: {what} {x}"));
                        }
                    }
                    bad.extend(
                        p.validate()
                            .iter()
                            .filter(|v| !v.is_plausibility())
                            .map(|v| format!("{name}: {v:?}")),
                    );
                    (name, true, bad)
                })
            })
        })
        .collect();
    let mut faults = Vec::new();
    let mut made = 0;
    for w in work {
        let (_, ok, bad) = w.join().unwrap();
        made += usize::from(ok);
        faults.extend(bad);
    }
    none("planets", &faults);
    assert_eq!(made, planets().len());
}

#[test]
fn the_sun_of_other_days_and_years_is_a_number() {
    let spec = |f: &dyn Fn(&mut we_sky::system::PlanetSpec)| {
        let mut s = earth_spec();
        s.moons.clear();
        f(&mut s.planet);
        s
    };
    let systems = [
        ("the Earth", earth_spec()),
        ("a day of 2 h", spec(&|p| p.rotation_h = Some(2.0))),
        ("a day of 5000 h", spec(&|p| p.rotation_h = Some(5000.0))),
        ("backwards", spec(&|p| p.obliquity_deg = Some(177.0))),
        ("locked", spec(&|p| p.lock = LockMode::Forced)),
        ("a year of days", spec(&|p| p.a_au = Some(0.05))),
        ("stretched", spec(&|p| p.eccentricity = Some(0.8))),
    ];
    for (name, spec) in systems {
        within(name, 180, move || {
            let sys = build_system(&spec, Stream::root(WorldSeed(3))).unwrap();
            assert!(sys.year_s() > 0.0 && sys.mean_flux_w_m2() > 0.0, "{name}");
            let year = sys.year_s();
            for (i, lat) in [-90.0, -45.0, 0.0, 66.0, 90.0].into_iter().enumerate() {
                for k in 0..40 {
                    let t = year * f64::from(k) / 13.0;
                    let s = sun_at(&sys, lat, 30.0 * i as f64, t).unwrap();
                    assert!(
                        s.altitude_deg.abs() <= 91.0 && s.surface_flux_w_m2 >= 0.0,
                        "{name}: {s:?}"
                    );
                    assert!(
                        s.surface_flux_w_m2 <= s.flux_w_m2 * (1.0 + 1e-9),
                        "{name}: {s:?}"
                    );
                    assert!(to_canon_string(&s).is_ok(), "{name}: {s:?}");
                }
            }
            let cal = Calendar::new(&sys, CalendarConfig::default());
            let mut last = i64::MIN;
            for k in 0..200 {
                let day = cal.day_index_at(year * f64::from(k) / 50.0, 0.0).0;
                assert!(day >= last, "{name}: the calendar goes back");
                last = day;
            }
        });
    }
}

#[test]
fn the_weather_of_other_planets_is_a_number() {
    let planets = [
        ("earth-like", fixtures::earth_like(300)),
        ("locked", fixtures::tidally_locked(300)),
        ("dry", fixtures::dry_planet(300)),
        ("slow", fixtures::slow_rotator(300)),
    ];
    for (name, (c, p)) in planets {
        within(name, 180, move || {
            let w = WeatherEngine::new(c, p, Stream::root(WorldSeed(5))).unwrap();
            for (lat, lon) in [(0.0, 0.0), (52.0, 20.0), (-85.0, 170.0)] {
                for k in 0..60 {
                    let h = w
                        .hour(WeatherPoint::new(lat, lon), f64::from(k) * 97.0)
                        .unwrap();
                    let water = [h.rain_mm, h.snow_mm, h.precip_mm, h.wind_ms, h.vapor_hpa];
                    assert!(water.iter().all(|x| *x >= 0.0), "{name}: {h:?}");
                    assert!(
                        (0.0..=100.0).contains(&h.rh_pct) && (0.0..=1.0).contains(&h.cloud),
                        "{name}: {h:?}"
                    );
                    assert!(
                        (h.rain_mm + h.snow_mm - h.precip_mm).abs() < 0.2,
                        "{name}: {h:?}"
                    );
                    assert!(
                        h.temp_c > -273.15 && to_canon_string(&h).is_ok(),
                        "{name}: {h:?}"
                    );
                }
            }
        });
    }
}

/// The sun is weaker by the square of the distance, and the day is as long as the planet turns.
#[test]
fn the_sun_is_that_of_the_planet() {
    let with = |f: &dyn Fn(&mut we_sky::system::PlanetSpec)| {
        let mut s = earth_spec();
        s.moons.clear();
        f(&mut s.planet);
        build_system(&s, Stream::root(WorldSeed(3))).unwrap()
    };
    let (near, far) = (with(&|p| p.a_au = Some(1.0)), with(&|p| p.a_au = Some(2.0)));
    assert!((near.mean_flux_w_m2() / far.mean_flux_w_m2() - 4.0).abs() < 1e-6);
    assert!((far.year_s() / near.year_s() - 8f64.sqrt()).abs() < 1e-3);
    for hours in [6.0, 100.0] {
        let sys = with(&|p| p.rotation_h = Some(hours));
        // From one passage of the horizon upwards to the next, counted over ten days.
        let (mut rises, mut last) = (0, true);
        let step = hours * 36.0;
        for k in 0..1000 {
            let up = sun_at(&sys, 0.0, 0.0, step * f64::from(k)).unwrap().is_day;
            rises += i32::from(up && !last);
            last = up;
        }
        assert!(
            (9..=11).contains(&rises),
            "{rises} sunrises in ten turns of {hours} h"
        );
    }
}
