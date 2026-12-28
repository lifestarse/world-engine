//! Tests of house, lightning and wild fires, blasts, planet events, cues, scenes, catch-up days, unseen snow, burial
//! deaths and arc cells.

use super::*;

/// Snow of a day nobody stepped is unseen snow again.
#[test]
pub(super) fn a_missed_day_takes_the_bound_of_unseen_snow_away() {
    /// Dry frost, with no rows on one day.
    struct Skips(WorldDay);
    impl WeatherSource for Skips {
        fn hours(&self, day: WorldDay) -> DayHours {
            if day == self.0 {
                return DayHours::default();
            }
            day_of(hour(-10.0, 60.0)).into()
        }
        fn month(&self, _day: WorldDay) -> MonthClimate {
            dry_month()
        }
    }
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(3);
    let params = HazardParams::default();
    // (day without rows, day stepped to, what is left of a bound of 0)
    for (missing, to, want) in [
        (-1, 2, Some(0.0)),
        (1, 2, Some(120.0)),
        (2, 2, None),
        (-1, 1000, Some(120.0)),
    ] {
        let w = Skips(missing);
        let ctx = SettlementCtx {
            site: &site,
            tables: &t,
            weather: &w,
            day_min: 1440,
            settle_km: 1.0,
            tech: TechTier::Iron,
            places: &places,
            people: &people,
            hearths: &hearths,
            dice: &d,
            params: &params,
        };
        let mut l = HazardLedger::new();
        daily(&mut l, &ctx, 0);
        l.state.snow_unseen_mm = Some(0.0);
        daily(&mut l, &ctx, to);
        assert_eq!(
            (l.state.day, l.state.snow_unseen_mm),
            (Some(to), want),
            "no rows on day {missing}, up to day {to}"
        );
    }
}

#[test]
pub(super) fn the_price_of_a_lost_harvest() {
    assert!((drought_price_factor(0.0, -0.3) - 1.0).abs() < 1e-12);
    assert!(drought_price_factor(0.3, -0.3) > 1.0);
    assert!(drought_price_factor(2.0, -0.3) == drought_price_factor(0.95, -0.3));
}

#[test]
pub(super) fn scene_resolve_then_daily_skips() {
    let mut site = Site::flat(Biome::Grassland);
    site.coast_km = Some(1.0);
    site.elev_m = 1.0;
    let t = HazardTables {
        quakes: vec![QuakeRow {
            mw: 9.2,
            dist_km: 60.0,
            length_km: 0.0,
            along: 0.0,
            kind: BoundaryKind::Subduction,
            sea: true,
            rate: 1e6,
        }],
        ..no_tables()
    };
    let (places, people, hearths) = town();
    let d = dice(6);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let mut ppl = people.clone();
    ppl[0].in_scene = true;
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Modern,
        places: &places,
        people: &ppl,
        hearths: &hearths,
        dice: &d,
        params: &params,
    };
    // step the day without applying: run step_day directly into the ledger
    let mut l = HazardLedger::new();
    let evs = step_day(
        &mut l.state,
        &site,
        &t,
        &w.hours(0),
        &w.month(0),
        0,
        1440,
        1.0,
        &d,
        &params,
    );
    l.events = evs;
    // the wave comes from the planet schedule
    l.events.push(ev_at(
        "tsunami.d0.F0:tsunami",
        0,
        900,
        30,
        HazardKind::Tsunami {
            wave_m: 12.0,
            death: 0.3,
        },
    ));
    let mut actors = vec![SceneActor {
        person: ppl[0].id,
        place: ppl[0].place,
        height_m: 1.7,
        mass_kg: 70.0,
        alive: true,
        since: 0,
        threat: 0.0,
    }];
    let fx = scene_resolve(&mut l, &ctx, (0, 1440 * 2), &mut actors);
    assert!(!fx.is_empty());
    assert!(actors[0].threat > 0.0);
    let again = scene_resolve(&mut l, &ctx, (0, 1440 * 2), &mut actors);
    assert!(again.is_empty());
    let cues = scene_cues(
        &l,
        (0, 1440),
        &PlaceView {
            place: ppl[0].place,
            indoor: true,
            window: false,
        },
        &OutsideWeather {
            thunder: false,
            wind_ms: 2.0,
            wind_from_deg: 0.0,
            daylight: true,
        },
    );
    assert!(cues
        .iter()
        .any(|c| c.cue == CueKind::Quake && c.channel == we_contracts::scales::Channel::Vibration));
    assert!(cues.iter().any(|c| c.cue == CueKind::Tsunami));
    let world = daily(&mut l, &ctx, 0);
    for e in world {
        match e {
            WorldEffect::Wound { person, .. } | WorldEffect::Death { person, .. } => {
                assert_ne!(person, ppl[0].id)
            }
            _ => {}
        }
    }
}

#[test]
pub(super) fn house_fires_come_through_daily() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(11);
    let params = HazardParams::default();
    let w = FixedWeather(hour(0.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &hearths,
        dice: &d,
        params: &params,
    };
    let mut l = HazardLedger::new();
    let mut fires = 0;
    for day in 0..400 {
        fires += daily(&mut l, &ctx, day)
            .iter()
            .filter(|e| matches!(e, WorldEffect::PlaceBurning { .. }))
            .count();
    }
    // 40 homes * 400 days * p(~1e-4) ~ 1.6 expected; just check the probability is sane
    let p = house_fire_p_day(TechTier::Iron, &[0.0; 24], 4.0, 1.0);
    assert!(p > 9e-5 && p < 1.1e-4, "{p}");
    assert!(fires < 20);
    // Forced: every home catches fire (p = 1) and the ledger turns each into a burning place.
    let mut l = HazardLedger::new();
    daily(&mut l, &ctx, 499);
    l.events.extend(house_fires(500, &hearths, 1.0, 1440, &d));
    let fx = daily(&mut l, &ctx, 500);
    let burning: BTreeSet<PlaceId> = fx
        .iter()
        .filter_map(|e| match e {
            WorldEffect::PlaceBurning { event, place, .. } if event.starts_with("house_fire.") => {
                Some(*place)
            }
            _ => None,
        })
        .collect();
    assert_eq!(burning.len(), hearths.len(), "{fx:?}");
    // A house fire burns out: it burns while its event lasts (it used to count as burning for
    // `ledger_days`, and a scene there lit it again).
    let (pl, b) = fx
        .iter()
        .filter_map(|e| match e {
            WorldEffect::PlaceBurning { place, burning, .. } => Some((*place, *burning)),
            _ => None,
        })
        .min_by_key(|(_, b)| b.until)
        .expect("a burning place");
    let until = b.until;
    assert!(b.burning_at(until) && !b.burning_at(until + 1));
    assert!(until < 501 * 1440, "a house fire lasts its hour");
    // Review fix (stubs:S7, spec-body-env:SPEC5-02): the burnt-out row is dropped by the end of
    // its day, so no reader takes it for a fire, and the place can catch fire again (s10 3.10 has
    // no no-relight rule; the row used to stay for `ledger_days` and block any new fire there).
    assert!(
        !l.burning.contains_key(&pl),
        "a fire that ended on day 500 is dropped"
    );
    assert!(
        l.burning.values().all(|b| b.burning_at(501 * 1440)),
        "only fires burning past midnight stay"
    );
    daily(&mut l, &ctx, 501);
    // built up again: a ruin does not burn
    l.damage.clear();
    l.events.extend(house_fires(502, &hearths, 1.0, 1440, &d));
    let fx = daily(&mut l, &ctx, 502);
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::PlaceBurning { event, place, .. } if *place == pl && event.starts_with("house_fire.d502"))), "a burnt-out house catches fire again: {fx:?}");
}

/// Review fix (s10 3.10): a catch-up applies the events of every stepped day, not only the last
/// `ledger_days`.
#[test]
pub(super) fn catch_up_applies_every_stepped_day() {
    let site = Site::flat(Biome::TemperateForest);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(3);
    let params = HazardParams::default();
    let w = FixedWeather(
        HazardHour {
            gust_ms: 75.0,
            wind_ms: 40.0,
            ..hour(15.0, 80.0)
        },
        MonthClimate::default(),
    );
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &hearths,
        dice: &d,
        params: &params,
    };
    let mut l = HazardLedger::new();
    daily(&mut l, &ctx, 0);
    let fx = daily(&mut l, &ctx, 100);
    let generated: BTreeSet<String> = fx
        .iter()
        .filter_map(|e| match e {
            WorldEffect::Event { event } => Some(event.id.clone()),
            _ => None,
        })
        .collect();
    let early: Vec<&String> = generated
        .iter()
        .filter(|id| {
            fx.iter().any(
                |e| matches!(e, WorldEffect::Event { event } if &event.id == *id && event.day < 70),
            )
        })
        .collect();
    assert!(!early.is_empty());
    // each early event that has consequences shows them: at least one non-Event effect names an early day's event
    let early_days: BTreeSet<i64> = fx
        .iter()
        .filter_map(|e| match e {
            WorldEffect::Event { event } if event.day < 70 => Some(event.day),
            _ => None,
        })
        .collect();
    assert!(early_days.contains(&1));
    let applied_early = fx
        .iter()
        .filter(|e| !matches!(e, WorldEffect::Event { .. } | WorldEffect::Gap { .. }))
        .any(|e| {
            let s = serde_json::to_string(e).unwrap();
            early.iter().any(|id| s.contains(&format!("\"{id}\"")))
        });
    assert!(applied_early, "no consequence from days < 70 was applied");
    assert!(l.events.iter().all(|e| e.day >= 70));
}

#[test]
pub(super) fn distant_fire_cues() {
    let mut l = HazardLedger::new();
    l.state.fires.push(Wildfire {
        id: "wf1".into(),
        day0: 0,
        dist_km: 5.0,
        bearing_deg: 90.0,
        fuel: Fuel::Grass,
        head_m: 5000.0,
        area_ha: 500.0,
        ros_m_s: 1.0,
        front_m: 2000.0,
        seen: true,
        at: false,
        out: false,
    });
    let out = OutsideWeather {
        thunder: false,
        wind_ms: 5.0,
        wind_from_deg: 90.0,
        daylight: false,
    };
    let c = scene_cues(
        &l,
        (0, 60),
        &PlaceView {
            place: None,
            indoor: false,
            window: false,
        },
        &out,
    );
    assert!(c.iter().any(|c| c.cue == CueKind::GlowFar));
    assert!(c.iter().any(|c| c.cue == CueKind::SmokeSmell));
    let upwind = OutsideWeather {
        wind_from_deg: 270.0,
        ..out
    };
    let c = scene_cues(
        &l,
        (0, 60),
        &PlaceView {
            place: None,
            indoor: true,
            window: false,
        },
        &upwind,
    );
    assert!(c.is_empty());
    // a fire whose smoke is still below the horizon shows neither smoke nor glow
    l.state.fires[0].seen = false;
    let c = scene_cues(
        &l,
        (0, 60),
        &PlaceView {
            place: None,
            indoor: false,
            window: false,
        },
        &upwind,
    );
    assert!(c.is_empty(), "{c:?}");
}

/// NEW:wildfire-rate (DECISIONS 65): a temperate forest with 30 thunder days of two rainy thunder hours a year
/// (about 3 ground flashes per km2) has a few spreading lightning fires a year inside the smoke horizon of a
/// town, and the town is told of each at most once. The flame probability alone lit eight in every
/// thunder hour, 480 a year.
#[test]
pub(super) fn lightning_fires_of_a_temperate_year_are_few() {
    const YEARS: i64 = 20;
    let site = Site::flat(Biome::TemperateForest);
    let t = no_tables();
    let d = dice(12);
    let mut st = new_state();
    let (mut told, mut thunder) = (Vec::new(), 0);
    for day in 0..365 * YEARS {
        let n = day % 365;
        let (winter, storm) = (
            !(90..335).contains(&n),
            (120..270).contains(&n) && n % 5 == 0,
        );
        let hours: Vec<HazardHour> = (0..24)
            .map(|h| {
                let light = (8..20).contains(&h);
                let wet = !winter && n % 5 == 0 && (15..21).contains(&h);
                let (temp, rh) = match (winter, light) {
                    (true, true) => (-2.0, 80.0),
                    (true, false) => (-8.0, 80.0),
                    (false, true) => (24.0, if wet { 90.0 } else { 45.0 }),
                    (false, false) => (13.0, if wet { 90.0 } else { 80.0 }),
                };
                HazardHour {
                    wind_ms: 3.0,
                    wind_dir_deg: (day * 97 % 360) as f64,
                    rain_mm: if wet { 2.0 } else { 0.0 },
                    snow_mm: if winter { 0.05 } else { 0.0 },
                    thunder: storm && (h == 15 || h == 16),
                    ..hour(temp, rh)
                }
            })
            .collect();
        for e in step(
            &mut st,
            &site,
            &t,
            &hours,
            &MonthClimate::default(),
            day,
            &d,
        ) {
            match e.data {
                HazardKind::Wildfire { fire, .. } => told.push(fire),
                HazardKind::Thunder { hours, .. } => {
                    assert_eq!(
                        (hours, e.minute, e.dur_min),
                        (2, 15 * 60, 120),
                        "the storm lasts its own hours"
                    );
                    thunder += 1;
                }
                _ => {}
            }
        }
    }
    assert_eq!(thunder, 30 * YEARS);
    let per_year = |n: usize| n as f64 / YEARS as f64;
    let lit = per_year(st.fire_n as usize);
    assert!((1.0..=10.0).contains(&lit), "{lit} fires lit a year");
    let rows = per_year(told.len());
    assert!((0.5..=10.0).contains(&rows), "{rows} fires told a year");
    assert_eq!(
        told.iter().collect::<BTreeSet<_>>().len(),
        told.len(),
        "each fire is told once"
    );
}

/// NEW:wildfire-rate: a far fire is told at the hour its smoke first rises above the horizon of the town, not when
/// the flash lights it, and never again; one that rain puts out before is never told.
#[test]
pub(super) fn a_far_fire_is_told_when_its_smoke_is_seen() {
    let site = Site::flat(Biome::TemperateForest);
    let (t, d) = (no_tables(), dice(1));
    let dry = HazardHour {
        wind_ms: 3.0,
        ..hour(25.0, 40.0)
    };
    let run = |days: &[HazardHour]| {
        let mut st = new_state();
        for day in 0..10 {
            step(
                &mut st,
                &site,
                &t,
                &day_of(dry.clone()),
                &MonthClimate::default(),
                day,
                &d,
            );
        }
        st.fires.push(Wildfire {
            id: "wf1".into(),
            day0: 10,
            dist_km: 40.0,
            bearing_deg: 180.0,
            fuel: Fuel::Litter,
            head_m: 0.0,
            area_ha: 0.0,
            ros_m_s: 0.0,
            front_m: 0.0,
            seen: false,
            at: false,
            out: false,
        });
        let told: Vec<i64> = (10..)
            .zip(days)
            .flat_map(|(day, h)| {
                step(
                    &mut st,
                    &site,
                    &t,
                    &day_of(h.clone()),
                    &MonthClimate::default(),
                    day,
                    &d,
                )
            })
            .filter(|e| e.data.code() == "wildfire")
            .map(|e| e.start)
            .collect();
        (told, st)
    };
    let (told, st) = run(&[dry.clone(), dry.clone(), dry.clone(), dry.clone()]);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0] > 10 * 1440 + 360,
        "a fire just lit is too small to see: {told:?}"
    );
    assert!(st.fires[0].seen);
    let rain = HazardHour {
        rain_mm: 3.0,
        wind_ms: 3.0,
        ..hour(12.0, 95.0)
    };
    let (told, st) = run(&[rain.clone(), rain.clone(), rain]);
    assert!(told.is_empty() && st.fires.is_empty(), "{told:?}");
}

#[test]
pub(super) fn horizon_on_earth() {
    assert!((horizon_km(6371.0, 1000.0) - 112.88).abs() < 0.05);
}

/// Review fix (s10 3.1.3): arc volcanoes stand on the land side of a subduction / island-arc boundary.
#[test]
pub(super) fn arc_cells_are_land_cells() {
    use we_planet::Boundary;
    assert!(is_arc_cell(Boundary::Subduction, false));
    assert!(!is_arc_cell(Boundary::Subduction, true));
    assert!(is_arc_cell(Boundary::IslandArc, false));
    assert!(!is_arc_cell(Boundary::IslandArc, true));
    assert!(!is_arc_cell(Boundary::Collision, false));
    assert!(!is_arc_cell(Boundary::Transform, false));
}

pub(super) fn ev_at(
    id: &str,
    day: i64,
    minute: i64,
    dur_min: i64,
    data: HazardKind,
) -> HazardEvent {
    HazardEvent {
        id: id.into(),
        day,
        minute,
        dur_min,
        near: true,
        start: day * 1440 + minute,
        data,
    }
}

/// Review fix (stubs:S7, s10 9.4 calibration): the roof-strike roll of each thunder hour covers
/// the disc passed as `settle_km`, so a strike lands on a given modelled building only with
/// probability min(ROOF_COLLECT_KM2 / disc, 1 / buildings); a disc no larger than the buildings'
/// collection areas together puts every strike on one of them.
#[test]
pub(super) fn lightning_roof_strike_scales_with_modelled_buildings() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, _) = town();
    let d = dice(21);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let days = 600i64;
    let run = |settle_km: f64| {
        let ctx = SettlementCtx {
            site: &site,
            tables: &t,
            weather: &w,
            day_min: 1440,
            settle_km,
            tech: TechTier::Iron,
            places: &places,
            people: &people,
            hearths: &[],
            dice: &d,
            params: &params,
        };
        let mut l = HazardLedger::new();
        let mut hits = 0usize;
        for day in 0..days {
            // repaired since: a ruin is no roof
            l.damage.clear();
            l.events.push(ev_at(
                &format!("lightning_fire.d{day}.h12"),
                day,
                750,
                60,
                HazardKind::LightningFire { roll: 0.5 },
            ));
            hits += daily(&mut l, &ctx, day).iter().filter(|e| matches!(e, WorldEffect::PlaceBurning { event, .. } if event.starts_with("lightning_fire."))).count();
        }
        hits
    };
    // 1 km disc, 40 modelled houses: 600 * 40 * ROOF_COLLECT_KM2 / pi ~ 3.6 expected hits (the
    // old pick put all 600 strikes on the 40 houses, held down only by the no-relight rule).
    let expect = days as f64 * 40.0 * ROOF_COLLECT_KM2 / core::f64::consts::PI;
    let wide = run(1.0);
    assert!(
        (wide as f64) < 4.0 * expect + 4.0,
        "{wide} hits, ~{expect} expected"
    );
    // A disc smaller than the 40 houses' collection area: every strike hits a modelled house,
    // and a house that burnt out days before can burn again.
    assert_eq!(run(0.01), days as usize);
}

/// Review fix (spec-body-env:SPEC5-02): a ledger row whose fire ended before an event or a scene
/// window is not a burning place for the wildfire impact, the harm roll or the cues.
#[test]
pub(super) fn burnt_out_row_is_not_burning() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(5);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &hearths,
        dice: &d,
        params: &params,
    };
    let home = PlaceId(1000);
    let front = HazardKind::WildfireReach {
        fire: "wf1".into(),
        fuel: Fuel::Grass,
        moisture: 5.0,
        ros: 0.5,
        bearing: 90.0,
        bldg_p: 0.0,
    };
    let row = |until: i64| BurningPlace {
        fuel: Fuel::Timber,
        area_m2: None,
        moisture_pct: 10.0,
        day: 5,
        until,
    };
    let reach_start = 5 * 1440 + 600;
    let run = |until: i64| {
        let mut l = HazardLedger::new();
        l.state.day = Some(4);
        l.burning.insert(home, row(until));
        l.events
            .push(ev_at("wildfire_reach.d5.wf1", 5, 600, 1440, front.clone()));
        let cues = scene_cues(
            &l,
            (reach_start, reach_start + 60),
            &PlaceView {
                place: Some(home),
                indoor: true,
                window: false,
            },
            &OutsideWeather {
                thunder: false,
                wind_ms: 2.0,
                wind_from_deg: 0.0,
                daylight: true,
            },
        );
        (daily(&mut l, &ctx, 5), cues)
    };
    let hit_home = |fx: &[WorldEffect]| {
        let fled = fx.iter().any(|e| matches!(e, WorldEffect::Fled { person, .. } if people.iter().any(|p| p.id == *person && p.place == Some(home))));
        let lvl4 = fx.iter().any(|e| matches!(e, WorldEffect::PlaceDamaged { place, damage, .. } if *place == home && damage.level == 4));
        (fled, lvl4)
    };
    // Burnt out at 01:00, the front arrives at 10:00: no level-4 damage, nobody flees, smoke is smelt.
    let (fx, cues) = run(5 * 1440 + 60);
    assert_eq!(hit_home(&fx), (false, false), "{fx:?}");
    assert!(
        cues.iter().any(|c| c.cue == CueKind::SmokeSmell),
        "{cues:?}"
    );
    // Still burning at 10:00: the house burns on (level 4, residents flee) and its own fire hides the cue.
    let (fx, cues) = run(reach_start + 120);
    assert_eq!(hit_home(&fx), (true, true), "{fx:?}");
    assert!(
        !cues.iter().any(|c| c.cue == CueKind::SmokeSmell),
        "{cues:?}"
    );
}

/// Review fix (spec-body-env:SPEC5-04): the threat of an outdoor slide is the same tunable
/// burial death share as its harm roll (s10 3.10).
#[test]
pub(super) fn burial_death_param_drives_harm_and_threat() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(8);
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let field = PlaceId(1);
    let places = [PlaceInfo {
        id: field,
        indoor: false,
        home: None,
        ground_burns: true,
        class: BuildingClass::Timber,
        roof: RoofClass::Timber,
    }];
    let slide = ev_at(
        "landslide.d3.all",
        3,
        600,
        10,
        HazardKind::Landslide { n: 1, roll: 0.5 },
    );
    let run = |burial_death: f64| {
        let params = HazardParams {
            burial_death,
            ..HazardParams::default()
        };
        let ctx = SettlementCtx {
            site: &site,
            tables: &t,
            weather: &w,
            day_min: 1440,
            settle_km: 1.0,
            tech: TechTier::Iron,
            places: &places,
            people: &[],
            hearths: &[],
            dice: &d,
            params: &params,
        };
        let mut l = HazardLedger::new();
        l.events.push(slide.clone());
        let mut actors = vec![SceneActor {
            person: PersonId(7),
            place: Some(field),
            height_m: 1.7,
            mass_kg: 70.0,
            alive: true,
            since: 3 * 1440,
            threat: 0.0,
        }];
        let fx = scene_resolve(&mut l, &ctx, (3 * 1440, 4 * 1440), &mut actors);
        (
            fx[0].outcome.clone(),
            actors[0].threat,
            expected_lethality(&slide, false, false, 0.0, 0.0, 1.7, 70.0, &params),
        )
    };
    let (o, threat, e) = run(1.0);
    assert_eq!(o, HarmOutcome::Death(DeathCause::Buried));
    assert_eq!((threat, e), (1.0, 1.0));
    let (o, threat, e) = run(0.0);
    assert!(matches!(o, HarmOutcome::Wounds(_)), "{o:?}");
    assert_eq!((threat, e), (0.0, 0.0));
    assert_eq!(
        run(crate::physics::BURIAL_DEATH).2,
        crate::physics::BURIAL_DEATH
    );
}

/// Places of one building class: `n` single-room buildings.
pub(super) fn buildings(n: u64, class: BuildingClass, roof: RoofClass) -> Vec<PlaceInfo> {
    (0..n)
        .map(|i| PlaceInfo {
            id: PlaceId(2000 + i),
            indoor: true,
            home: Some(PlaceId(2000 + i)),
            ground_burns: false,
            class,
            roof,
        })
        .collect()
}

/// Buildings of `places` an injected event collapses (level-4 damage) or sets burning.
pub(super) fn hit_by(places: &[PlaceInfo], ev: &HazardEvent) -> (usize, usize) {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(17);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places,
        people: &[],
        hearths: &[],
        dice: &d,
        params: &params,
    };
    let mut l = HazardLedger::new();
    l.events.push(ev.clone());
    let fx = daily(&mut l, &ctx, ev.day);
    let mine = |e: &str| e == ev.id;
    let collapsed = fx.iter().filter(|e| matches!(e, WorldEffect::PlaceDamaged { event, damage, .. } if mine(event) && damage.level == 4)).count();
    let burning = fx
        .iter()
        .filter(|e| matches!(e, WorldEffect::PlaceBurning { event, .. } if mine(event)))
        .count();
    (collapsed, burning)
}

/// The death share of a blast holds those the buildings kill: a town that falls whole does not die by the share of
/// a collapse on top of it. Everybody who lived there has lost the home.
#[test]
pub(super) fn a_blast_kills_by_its_own_share() {
    let places = buildings(400, BuildingClass::Timber, RoofClass::Timber);
    let people: Vec<PersonInfo> = (0..10_000u64)
        .map(|k| PersonInfo {
            id: PersonId(k),
            place: Some(places[(k % 400) as usize].id),
            home: Some(places[(k % 400) as usize].id),
            height_m: 1.7,
            mass_kg: 70.0,
            alive: true,
            in_scene: false,
        })
        .collect();
    let (fx, _) = day5(
        HazardLedger::new(),
        &places,
        &people,
        HazardKind::Blast {
            psi: 5.0,
            death: 0.3,
            collapse: 1.0,
            level: 4,
        },
    );
    let dead = fx
        .iter()
        .filter(|e| {
            matches!(
                e,
                WorldEffect::Death {
                    cause: DeathCause::Blast,
                    ..
                }
            )
        })
        .count();
    assert!(
        (dead as f64 / 10_000.0 - 0.3).abs() < 0.015,
        "{dead} of 10000"
    );
    assert!(!fx
        .iter()
        .any(|e| matches!(e, WorldEffect::Death { cause, .. } if *cause != DeathCause::Blast)));
    assert_eq!(displaced_ids(&fx).len(), people.len());
    assert!(
        fx.iter()
            .all(|e| !matches!(e, WorldEffect::Displaced { inside: false, .. })),
        "all were at home"
    );
    assert!(fx
        .iter()
        .all(|e| !matches!(e, WorldEffect::Threat { lethality, .. } if *lethality != 0.3)));
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::Rumour { kind, strength: Some(Strength::Terrible), wakes: true, .. } if kind == "blast")));
}

/// A quake that struck in a skip does not strike again when the site lives those days, whether the ledger still
/// holds it or only the mark of the window is left.
#[test]
pub(super) fn a_shock_is_applied_once() {
    let site = Site::flat(Biome::Grassland);
    let quake = ev_at(
        "quake.d5.F0:earthquake",
        5,
        600,
        1,
        HazardKind::Quake {
            mw: 7.5,
            dist_km: 5.0,
            mmi: 10.0,
            collapse: 1.0,
            main: true,
            level: 4,
        },
    );
    let t = HazardTables {
        planet: vec![quake.clone()],
        ..no_tables()
    };
    let (places, people, _) = town();
    let (d, params) = (dice(5), HazardParams::default());
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &[],
        dice: &d,
        params: &params,
    };
    let stands: Stands<'_> = &|who, _| who.place.map_or(PersonSpot::Open, PersonSpot::In);
    let blows = |fx: &[WorldEffect]| {
        fx.iter()
            .filter(|e| {
                matches!(
                    e,
                    WorldEffect::Death { .. }
                        | WorldEffect::Wound { .. }
                        | WorldEffect::PlaceDamaged { .. }
                )
            })
            .count()
    };
    for forgotten in [false, true] {
        let mut l = HazardLedger::new();
        l.state.day = Some(4);
        let fx = settle_events(&mut l, &ctx, vec![quake.clone()], stands);
        assert!(blows(&fx) > 40, "{fx:?}");
        assert!(
            !fx.iter().any(|e| matches!(
                e,
                WorldEffect::Threat { .. } | WorldEffect::Wound { fresh: true, .. }
            )),
            "nobody is frightened now"
        );
        assert_eq!(l.shocks_done, None);
        assert_eq!(
            settle_events(&mut l, &ctx, vec![quake.clone()], stands),
            Vec::new()
        );
        if forgotten {
            close_window(&mut l, 6 * 1440);
            assert_eq!(l.shocks_done, Some(6 * 1440));
            l.events.clear();
            l.done.clear();
            l.applied.clear();
            l.damage.clear();
        }
        let fx = daily(&mut l, &ctx, 10);
        assert_eq!(blows(&fx), 0, "forgotten {forgotten}: {fx:?}");
        assert_eq!(l.shocks_done, Some(11 * 1440));
    }
}

/// The felt shocks after a main one are one row when the sequence has been still for 30 days.
#[test]
pub(super) fn a_sequence_is_one_row() {
    let site = Site::flat(Biome::Grassland);
    let shock = |(k, day): (usize, i64)| {
        ev_at(
            &format!("quake.d{day}.F0:earthquake/aftershock{k}"),
            day,
            600 + k as i64,
            1,
            HazardKind::Quake {
                mw: 5.0,
                dist_km: 10.0,
                mmi: 5.0,
                collapse: 0.0,
                main: false,
                level: 0,
            },
        )
    };
    let t = HazardTables {
        planet: [1, 1, 2, 3, 5, 8, 9]
            .into_iter()
            .enumerate()
            .map(shock)
            .collect(),
        ..no_tables()
    };
    let (places, people, _) = town();
    let (d, params) = (dice(5), HazardParams::default());
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &[],
        dice: &d,
        params: &params,
    };
    let mut l = HazardLedger::new();
    let mut rows = Vec::new();
    for day in 0..=40 {
        for e in daily(&mut l, &ctx, day) {
            match e {
                WorldEffect::Event { event } => panic!("told by itself: {event:?}"),
                WorldEffect::Aftershocks { sequence, count } => rows.push((day, sequence, count)),
                _ => {}
            }
        }
    }
    assert_eq!(rows, vec![(39, "F0:earthquake".to_string(), 7)]);
    assert!(l.aftershocks.is_empty());
}

/// A home fire burns the whole dwelling and nothing else, whoever is in it, once: a ruin neither burns nor falls again.
#[test]
pub(super) fn a_home_fire_takes_the_whole_dwelling() {
    let people = [
        person_at(1, HALL, Some(HALL)),
        person_at(2, ROOM, Some(SHOP)),
        person_at(3, SQUARE, Some(HALL)),
        person_at(4, SHOP, None),
    ];
    let (fx, l) = day5(
        HazardLedger::new(),
        &mixed_places(),
        &people,
        HazardKind::HouseFire { place: ROOM },
    );
    let burnt: Vec<PlaceId> = fx
        .iter()
        .filter_map(|e| {
            if let WorldEffect::PlaceBurning { place, .. } = e {
                Some(*place)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(burnt, vec![HALL, ROOM]);
    assert!([HALL, ROOM]
        .iter()
        .all(|p| damage_of(&l, *p)
            .is_some_and(|d| d.level == 4 && d.cause == HazardCause::HouseFire)));
    assert!([YARD, SHOP, SQUARE]
        .iter()
        .all(|p| damage_of(&l, *p).is_none()));
    // the resident at home, the guest and the absent resident
    let lost: Vec<(u64, bool)> = fx
        .iter()
        .filter_map(|e| {
            if let WorldEffect::Displaced { person, inside, .. } = e {
                Some((person.0, *inside))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(lost, vec![(1, true), (3, false)]);
    let met: BTreeSet<u64> = harmed_ids(&fx)
        .into_iter()
        .chain(flights(&fx).into_iter().map(|(id, _)| id))
        .collect();
    assert_eq!(
        met,
        BTreeSet::from([1, 2]),
        "guests are in the fire too, neighbours are not"
    );
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::Rumour { kind, place: Some(ROOM), wakes: false, .. } if kind == "housefire")));

    let ruin = HazardLedger {
        damage: l.damage.clone(),
        ..HazardLedger::new()
    };
    for data in [
        HazardKind::HouseFire { place: ROOM },
        front(1.0),
        HazardKind::Quake {
            mw: 7.0,
            dist_km: 10.0,
            mmi: 9.0,
            collapse: 1.0,
            main: true,
            level: 4,
        },
    ] {
        let (fx, _) = day5(ruin.clone(), &mixed_places(), &people[..2], data.clone());
        assert!(!fx.iter().any(|e| matches!(e, WorldEffect::PlaceBurning { place, .. } | WorldEffect::PlaceDamaged { place, .. } if [HALL, ROOM].contains(place))), "{data:?}: {fx:?}");
        assert!(
            !fx.iter().any(|e| matches!(e, WorldEffect::Death { .. })),
            "no roof is left to fall: {data:?}"
        );
    }
}

/// Of the people inside burning homes 0.43 % die and 4.1 times as many are burnt; the rest get out.
#[test]
pub(super) fn a_home_fire_kills_and_burns_by_its_shares() {
    let places = buildings(1, BuildingClass::Timber, RoofClass::Timber);
    let home = places[0].id;
    let people: Vec<PersonInfo> = (0..100_000)
        .map(|k| person_at(k, home, Some(home)))
        .collect();
    let (fx, _) = day5(
        HazardLedger::new(),
        &places,
        &people,
        HazardKind::HouseFire { place: home },
    );
    let n = |f: &dyn Fn(&WorldEffect) -> bool| fx.iter().filter(|e| f(e)).count() as f64;
    let dead = n(&|e| {
        matches!(
            e,
            WorldEffect::Death {
                cause: DeathCause::Fire,
                ..
            }
        )
    });
    let burnt = n(
        &|e| matches!(e, WorldEffect::Wound { wound, .. } if wound.severity == FIRE_BURN_SEVERITY && wound.kind == we_contracts::scales::WoundKind::Burn),
    );
    let (want_dead, want_burnt) = (
        1e5 * HOME_FIRE_DEATH_P,
        1e5 * HOME_FIRE_DEATH_P * HOME_FIRE_INJURED_PER_DEATH,
    );
    assert!(
        (dead - want_dead).abs() < 5.0 * want_dead.sqrt(),
        "{dead} dead, {want_dead} expected"
    );
    assert!(
        (burnt - want_burnt).abs() < 5.0 * want_burnt.sqrt(),
        "{burnt} burnt, {want_burnt} expected"
    );
    assert_eq!(
        dead + burnt + n(&|e| matches!(e, WorldEffect::Fled { .. })),
        1e5
    );
    assert!(fx.iter().all(
        |e| !matches!(e, WorldEffect::Threat { lethality, .. } if *lethality != HOME_FIRE_DEATH_P)
    ));
}

/// The fire of a house is written into the scene's ledger as it strikes, so the people of it smell and hear it.
#[test]
pub(super) fn a_scene_sees_its_own_house_burn() {
    let site = Site::flat(Biome::Grassland);
    let (t, d, params) = (no_tables(), dice(5), HazardParams::default());
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let places = mixed_places();
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &[],
        hearths: &[],
        dice: &d,
        params: &params,
    };
    let mut l = HazardLedger::new();
    let from = 5 * 1440 + 600;
    l.events.push(ev_at(
        "house_fire.d5.x",
        5,
        600,
        60,
        HazardKind::HouseFire { place: HALL },
    ));
    let view = PlaceView {
        place: Some(ROOM),
        indoor: true,
        window: false,
    };
    let out = OutsideWeather {
        thunder: false,
        wind_ms: 2.0,
        wind_from_deg: 0.0,
        daylight: true,
    };
    let smells = |l: &HazardLedger, m: i64| {
        scene_cues(l, (m, m + 1), &view, &out)
            .iter()
            .any(|c| c.cue == CueKind::SmokeSmell)
    };
    let actor = |person: u64, since: i64| SceneActor {
        person: PersonId(person),
        place: Some(ROOM),
        height_m: 1.7,
        mass_kg: 70.0,
        alive: true,
        since,
        threat: 0.0,
    };
    // the second came into the scene after the fire broke out: the world answered for him then
    let mut actors = vec![actor(1, from - 10), actor(2, from + 1)];
    assert!(
        scene_resolve(&mut l, &ctx, (from - 1, from), &mut actors).is_empty()
            && !smells(&l, from - 1)
    );
    let fx = scene_resolve(&mut l, &ctx, (from, from + 1), &mut actors);
    assert_eq!(fx.iter().map(|e| e.person.0).collect::<Vec<_>>(), [1]);
    assert!(burning_at(&l, ROOM, from + 1) && damage_of(&l, HALL).is_some_and(|d| d.level == 4));
    assert!(smells(&l, from + 1));
    assert!(
        scene_resolve(&mut l, &ctx, (from + 1, from + 2), &mut actors).is_empty(),
        "once"
    );
    // a blast is heard
    let blast = HazardLedger {
        events: vec![ev_at(
            "blast.d5.x",
            5,
            600,
            1,
            HazardKind::Blast {
                psi: 2.0,
                death: 0.1,
                collapse: 0.25,
                level: 2,
            },
        )],
        ..HazardLedger::new()
    };
    let heard = scene_cues(&blast, (from, from + 1), &view, &out);
    assert!(heard
        .iter()
        .any(|c| c.cue == CueKind::Blast && c.threat && c.strength == Some(Strength::Strong)));
}
