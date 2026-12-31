//! Tests of the local hazard formulas from their cause to their last effect: rivers and floods, waves, faults, drought and
//! the price of grain, the wound of a falling tree.

use super::*;

/// Runs `f` with the context of a town of one-person homes.
fn town_of<T>(
    site: &Site,
    tables: &HazardTables,
    weather: &dyn WeatherSource,
    homes: u64,
    f: impl Fn(&SettlementCtx) -> T,
) -> T {
    let places = buildings(homes, BuildingClass::Timber, RoofClass::Timber);
    let people: Vec<PersonInfo> = places
        .iter()
        .enumerate()
        .map(|(k, p)| PersonInfo {
            id: PersonId(k as u64),
            place: Some(p.id),
            home: Some(p.id),
            height_m: 1.7,
            mass_kg: 70.0,
            alive: true,
            in_scene: false,
        })
        .collect();
    let (d, params) = (dice(7), HazardParams::default());
    f(&SettlementCtx {
        site,
        tables,
        weather,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &[],
        dice: &d,
        params: &params,
    })
}

fn damaged(fx: &[WorldEffect]) -> BTreeSet<PlaceId> {
    fx.iter()
        .filter_map(|e| {
            if let WorldEffect::PlaceDamaged { place, .. } = e {
                Some(*place)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn a_town_without_a_river_is_not_flooded() {
    let rain = FixedWeather(
        HazardHour {
            rain_mm: 30.0,
            ..hour(15.0, 95.0)
        },
        MonthClimate::default(),
    );
    let t = no_tables();
    let day = |river: bool| {
        let mut site = river_site();
        if !river {
            (site.river, site.river_dist_km, site.over_river_m) = (None, None, None);
        }
        town_of(&site, &t, &rain, 100, |ctx| {
            daily(&mut HazardLedger::new(), ctx, 0)
        })
    };
    let flood = |fx: &[WorldEffect]| {
        fx.iter()
            .any(|e| matches!(e, WorldEffect::Event { event } if event.data.code() == "flood"))
    };
    let dry = day(false);
    assert!(
        !flood(&dry)
            && damaged(&dry).is_empty()
            && !dry.iter().any(|e| matches!(e, WorldEffect::Death { .. })),
        "{dry:?}"
    );
    let wet = day(true);
    assert!(flood(&wet) && !damaged(&wet).is_empty());

    // of a planet: water in a cell is no river at the town
    let p = we_planet::generate(1, 0, &we_planet::PlanetOverrides::earth_at(4)).unwrap();
    let (sea, g) = (p.columns.sea.as_slice(), p.grid());
    let mut far_river = 0;
    for i in (0..g.n).filter(|&i| !sea[i]).step_by(5) {
        let s = site_of(&p, g.lat[i], g.lon[i]).unwrap();
        assert!(
            s.river.is_none() || s.river_dist_km.is_some(),
            "cell {i}: a flow without a river"
        );
        far_river +=
            usize::from(s.river.is_none() && p.cell(i as u32).unwrap().flow_km3y > 0.0);
    }
    assert!(
        far_river > 0,
        "some town lies away from the rivers of its cell"
    );
}

#[test]
fn only_the_low_strip_is_under_water() {
    let site = Site {
        river_dist_km: Some(0.0),
        slope_deg: 0.5,
        ..river_site()
    };
    let flood = |id: &str| {
        ev_at(
            id,
            0,
            600,
            1440,
            HazardKind::Flood {
                depth_m: 2.0,
                rise_m_h: 20.0,
                fast: false,
                onset: true,
                flow_ms: 1.0,
            },
        )
    };
    let (t, calm) = (
        no_tables(),
        FixedWeather(hour(15.0, 60.0), MonthClimate::default()),
    );
    town_of(&site, &t, &calm, 2000, |ctx| {
        let struck = |ev: &HazardEvent| {
            let mut l = HazardLedger::new();
            l.events.push(ev.clone());
            (daily(&mut l, ctx, 0), l)
        };
        let ev = flood("flood.d0.a");
        let (fx, l) = struck(&ev);
        let wet = damaged(&fx);
        // less than 2.0 / 8.7269 = 0.2292 km from the river: 28.9 % of the disc
        assert!(
            (498..=658).contains(&wet.len()),
            "{} of 2000 homes",
            wet.len()
        );
        for p in ctx.places {
            let depth = flood_depth_at(
                &ev,
                WaterSpot::Building(p.id),
                ctx.site,
                ctx.settle_km,
                ctx.dice,
            );
            assert_eq!(depth > 0.0, wet.contains(&p.id), "{:?}: {depth}", p.id);
            assert!(depth <= 2.0);
            assert_eq!(
                flood_at(&l, p.id, ev.start).map(|w| w.depth_m),
                (depth > 0.0).then_some(depth)
            );
        }
        for e in &fx {
            if let WorldEffect::Death { person, .. } | WorldEffect::Threat { person, .. } = e {
                let home = ctx
                    .people
                    .iter()
                    .find(|p| p.id == *person)
                    .and_then(|p| p.home)
                    .expect("a resident");
                assert!(wet.contains(&home), "{e:?} on dry ground");
            }
        }
        assert!(fx.iter().any(|e| matches!(e, WorldEffect::Threat { .. })));
        // the same houses in every flood
        assert_eq!(damaged(&struck(&flood("flood.d0.b")).0), wet);
    });

    // the same river does not reach a town on higher ground
    let floods = |over_river_m: f64| {
        let site = Site {
            river_dist_km: Some(2.0),
            over_river_m: Some(over_river_m),
            ..site.clone()
        };
        let calm = day_of(hour(15.0, 60.0));
        step(
            &mut after_rains(&site, &[300.0; 3]),
            &site,
            &no_tables(),
            &calm,
            &MonthClimate::default(),
            0,
            &dice(1),
        )
        .iter()
        .any(|e| e.data.code() == "flood")
    };
    assert!(floods(0.5) && !floods(30.0));
}

/// Slow water lets people out, fast water on flat ground does not; the small and the sleeping are worse off.
#[test]
fn a_flood_drowns_whom_it_catches() {
    let site = Site {
        slope_deg: 0.1,
        ..river_site()
    };
    let chance = |rise_m_h: f64, minute: i64, water_m: f64, height_m: f64, mass_kg: f64| {
        let data = HazardKind::Flood {
            depth_m: 4.0,
            rise_m_h,
            fast: true,
            onset: true,
            flow_ms: 0.5,
        };
        let ev = ev_at("flood.d0.a", 0, minute, 1440, data);
        drowns(&ev, water_m, &site, 1440, height_m, mass_kg)
    };
    assert_eq!(chance(0.1, 720, 4.0, 1.7, 70.0), 0.0, "time enough");
    let grown = chance(3.0, 720, 4.0, 1.7, 70.0);
    assert!(grown > 0.05, "{grown}");
    assert!(chance(3.0, 60, 4.0, 1.7, 70.0) > grown, "asleep");
    assert!(chance(3.0, 720, 4.0, 1.1, 20.0) > grown, "a child");
    assert_eq!(chance(3.0, 720, 1.0, 1.7, 70.0), 0.0, "the feet hold");
}

/// The coast and the height of the settlement stop a wave of the planet schedule (`field_at`, `planet_event`).
#[test]
fn a_wave_stops_at_its_reach_and_under_high_ground() {
    use crate::cataclysm::{
        example_planet, field_at, EventId, Field, HazardChannel, Kind, NodeKind, SiteNode,
    };
    let planet = example_planet(1, 1e6, 4);
    let field = Field::WaveQuake {
        mw: 9.0,
        deep_m: 1000.0,
    };
    let lon = we_core::math::to_deg(100.0 / planet.radius_km);
    let at = |coast_km: Option<f64>, elev_m: f64| {
        let site = Site {
            coast_km,
            elev_m,
            ..Site::flat(Biome::Grassland)
        };
        let (value, death, _) = field_at(&field, 0.0, 0.0, 0.0, lon, site.query_site(), &planet);
        let event = EventId::Forced {
            i: 0,
            kind: Kind::Earthquake,
        };
        let n = SiteNode {
            node: "F0:earthquake/tsunami".into(),
            event,
            kind: NodeKind::Tsunami,
            channel: HazardChannel::Wave,
            start: 0.0,
            end: 0.1,
            value,
            death,
            dist_km: 100.0,
            field: field.clone(),
        };
        planet_event(&n, 600, &site, 1440, &dice(1))
    };
    let hit = at(Some(5.0), 2.0).expect("5 km inland is within its reach");
    let HazardKind::Tsunami { wave_m, death } = hit.data else {
        panic!("{hit:?}")
    };
    let reach = crate::physics::tsunami_reach_km(wave_m);
    assert!(
        (5.0..10.0).contains(&reach),
        "a wave of {wave_m} m runs {reach} km inland"
    );
    assert!((death - crate::physics::tsunami::wave_death_share(wave_m, 2.0)).abs() < 1e-3);
    assert!(at(Some(10.0), 2.0).is_none(), "beyond its reach");
    assert!(at(Some(5.0), 20.0).is_none(), "above it");
    assert!(at(None, 2.0).is_none(), "no coast");
    // the local tables make no wave at all, whatever the quake under the sea
    let site = Site {
        coast_km: Some(1.0),
        elev_m: 2.0,
        sea_depth_m: Some(4000.0),
        ..Site::flat(Biome::Grassland)
    };
    let t = HazardTables {
        quakes: vec![QuakeRow {
            mw: 6.25,
            dist_km: 20.0,
            length_km: 0.0,
            along: 0.0,
            kind: BoundaryKind::Subduction,
            sea: true,
            rate: 1e6,
        }],
        ..no_tables()
    };
    let calm = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let fx = town_of(&site, &t, &calm, 20, |ctx| {
        daily(&mut HazardLedger::new(), ctx, 0)
    });
    assert!(fx
        .iter()
        .any(|e| matches!(e, WorldEffect::Event { event } if event.data.code() == "quake")));
    assert!(!fx
        .iter()
        .any(|e| matches!(e, WorldEffect::Event { event } if event.data.code() == "tsunami")));
    assert!(!fx.iter().any(|e| matches!(
        e,
        WorldEffect::Death {
            cause: DeathCause::SweptByWave,
            ..
        }
    )));
}

/// The coast of a site is the shore itself, not the edge of the next sea cell.
#[test]
fn a_town_on_the_shore_is_on_the_shore() {
    use crate::physics::geo::{along_arc, distance_km};
    let p = we_planet::generate(1, 0, &we_planet::PlanetOverrides::earth_at(4)).unwrap();
    let (sea, g) = (p.columns.sea.as_slice(), p.grid());
    let point = |i: usize| (g.lat[i], g.lon[i]);
    // on the way from a land cell to a sea cell next to it: the last land before a sea at least 3 km wide
    let (lat, lon, shore) = (0..g.n)
        .filter(|&i| !sea[i])
        .flat_map(|i| p.neighbors(i as u32).iter().map(move |&j| (i, j as usize)))
        .filter(|&(_, j)| sea[j])
        .find_map(|(i, j)| {
            let (a, b) = (point(i), point(j));
            let d = distance_km(a.0, a.1, b.0, b.1, p.body.radius_km);
            let land = |km: f64| {
                let (la, lo) = along_arc(a, b, km / d);
                p.sample(la, lo).land
            };
            let n = (d / 0.25) as usize;
            let k = (2..n.saturating_sub(12)).find(|&k| {
                land(0.25 * (k - 2) as f64)
                    && land(0.25 * (k - 1) as f64)
                    && (k..k + 12).all(|m| !land(0.25 * m as f64))
            })?;
            let from = 0.25 * (k - 2) as f64;
            let (la, lo) = along_arc(a, b, from / d);
            Some((la, lo, 0.25 * k as f64 - from))
        })
        .expect("a shore");
    let s = site_of(&p, lat, lon).unwrap();
    let coast = s.coast_km.expect("a coast");
    assert!(coast < 1.1, "{coast} km, the sea is {shore} km off");
}

#[test]
fn a_shock_starts_anywhere_on_its_fault() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 0.005, "{a} against {b}");
    for (along, u, want) in [
        (0.0, 0.5, 50.0),
        (0.0, 0.0, 70.71),
        (0.0, 1.0, 70.71),
        (1.0, 0.0, 0.0),
        (1.0, 1.0, 100.0),
    ] {
        near(epicentre_km(50.0, 100.0, along, u), want);
    }
    near(nearest_km(50.0, 100.0, 1.0), 0.0);
    near(nearest_km(200.0, 100.0, 1.0), 150.0);
    near(nearest_km(200.0, 100.0, 0.0), 200.0);

    let site = Site::flat(Biome::Grassland);
    let t = HazardTables {
        quakes: vec![QuakeRow {
            mw: 7.0,
            dist_km: 50.0,
            length_km: 100.0,
            along: 0.0,
            kind: BoundaryKind::Collision,
            sea: false,
            rate: 1e6,
        }],
        ..no_tables()
    };
    let hours = day_of(hour(15.0, 60.0));
    let mut places = BTreeSet::new();
    let mut after = 0;
    for day in 0..200 {
        let evs = step(
            &mut new_state(),
            &site,
            &t,
            &hours,
            &MonthClimate::default(),
            day,
            &dice(3),
        );
        let mut main = None;
        for e in &evs {
            let HazardKind::Quake {
                dist_km,
                mmi,
                main: is_main,
                ..
            } = e.data
            else {
                continue;
            };
            if is_main {
                assert!((50.0..=70.72).contains(&dist_km), "{dist_km}");
                assert!((7.02..=7.56).contains(&mmi), "{mmi} at {dist_km} km");
                places.insert((dist_km * 100.0) as i64);
                main = Some(dist_km);
            } else {
                assert_eq!(
                    Some(dist_km),
                    main,
                    "an aftershock starts where its main shock did"
                );
                after += 1;
            }
        }
        assert!(main.is_some(), "day {day}");
    }
    assert!(
        places.len() > 100 && after > 0,
        "{} places, {after} aftershocks",
        places.len()
    );
}

/// From the month to the price: only the rain a crop could have used is missed, and the price takes a season to go up
/// and a season to come back.
#[test]
fn rain_above_the_need_of_the_crop_does_not_price_grain() {
    let t = no_tables();
    let dry = |precip_mm: f64, norm_precip_mm: f64| {
        FixedWeather(
            hour(25.0, 30.0),
            MonthClimate {
                precip_mm,
                norm_precip_mm,
                spi3: -2.0,
                months_per_year: 12.0,
            },
        )
    };
    let day0 = |site: &Site, w: &FixedWeather| {
        town_of(site, &t, w, 5, |ctx| {
            let mut l = HazardLedger::new();
            let fx = daily(&mut l, ctx, 0);
            (fx, l)
        })
    };
    // 800 mm a year at 12 C: a crop uses 707.2 mm, so 70.7 of the 80 mm of the month
    let (_, l) = day0(&Site::flat(Biome::Grassland), &dry(20.0, 80.0));
    let target = drought_price_factor(0.753, -0.3);
    let at = |days: i64| price_factor(&l, Good::Grain, days * 1440);
    assert_eq!(at(0), 1.0);
    assert!((at(60) - (1.0 + target) / 2.0).abs() < 1e-9, "{}", at(60));
    assert!(
        (at(120) - target).abs() < 1e-9 && at(121) == at(120),
        "{} against {target}",
        at(120)
    );

    // a rainforest that gets 150 of 250 mm: a crop uses 127.7
    let forest = Site {
        precip_mm: 3000.0,
        t_mean_c: 26.0,
        ..Site::flat(Biome::Grassland)
    };
    let (fx, l) = day0(&forest, &dry(150.0, 250.0));
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::Event { event } if matches!(event.data, HazardKind::Drought { loss, .. } if loss == 0.0))), "{fx:?}");
    assert!(!fx
        .iter()
        .any(|e| matches!(e, WorldEffect::PriceShock { .. })));
    assert_eq!(price_factor(&l, Good::Grain, 200 * 1440), 1.0);

    // a drought of 60 days, lived day by day and skipped at once
    let calm = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    town_of(&Site::flat(Biome::Grassland), &t, &calm, 5, |ctx| {
        let start = || {
            let mut l = HazardLedger::new();
            l.events.push(ev_at(
                "drought.d0.all",
                0,
                0,
                1440,
                HazardKind::Drought {
                    loss: 0.5,
                    spi3: -2.0,
                },
            ));
            l.events.push(ev_at(
                "drought_end.d60.all",
                60,
                0,
                1440,
                HazardKind::DroughtEnd { spi3: 0.0 },
            ));
            daily(&mut l, ctx, 0);
            l
        };
        let ended = |fx: &[WorldEffect]| {
            fx.iter()
                .filter(|e| matches!(e, WorldEffect::PriceShockEnded { good: Good::Grain }))
                .count()
        };
        let mut lived = start();
        let mut ends = 0;
        for day in 1..=200i64 {
            ends += ended(&daily(&mut lived, ctx, day));
            let want = match day {
                59 => 5.5397,
                119 => 3.2699,
                179 | 200 => 1.0,
                _ => continue,
            };
            let mut skipped = start();
            let skip_ends = ended(&daily(&mut skipped, ctx, day));
            let now = (day + 1) * 1440;
            let (a, b) = (
                price_factor(&lived, Good::Grain, now),
                price_factor(&skipped, Good::Grain, now),
            );
            assert_eq!(
                a.to_bits(),
                b.to_bits(),
                "day {day}: {a} lived, {b} skipped"
            );
            assert!((a - want).abs() < 1e-3, "day {day}: {a} against {want}");
            assert_eq!(lived.prices, skipped.prices);
            assert_eq!(
                (ends, skip_ends),
                if day >= 179 { (1, 1) } else { (0, 0) },
                "day {day}"
            );
        }
        assert!(lived.prices.is_empty(), "the row is gone");
    });
}

/// A falling tree frightens by the wound it gives, not as if every blow killed.
#[test]
fn a_tree_wounds_more_than_it_kills() {
    let mean = crush_lethality(1.75, 70.0);
    assert!((mean - 0.0752).abs() < 5e-4, "{mean}");
    assert!(crush_lethality(1.2, 25.0) > mean, "a child has less blood");
}
