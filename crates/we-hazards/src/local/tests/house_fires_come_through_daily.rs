use super::*;

/// Snow of a day nobody stepped is unseen snow again.
#[test]
pub(in super::super) fn a_missed_day_takes_the_bound_of_unseen_snow_away() {
    /// Dry frost, with no rows on one day.
    struct Skips(WorldDay);
    impl WeatherSource for Skips {
        fn hours(&self, day: WorldDay) -> Vec<HazardHour> {
            if day == self.0 {
                return Vec::new();
            }
            day_of(hour(-10.0, 60.0))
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
pub(in super::super) fn drought_prices() {
    assert!((drought_price_factor(0.0, -0.3) - 1.0).abs() < 1e-12);
    assert!(drought_price_factor(0.3, -0.3) > 1.0);
    assert!(drought_price_factor(2.0, -0.3) == drought_price_factor(0.95, -0.3));
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(3);
    let params = HazardParams::default();
    let dry = FixedWeather(
        hour(25.0, 30.0),
        MonthClimate {
            precip_mm: 10.0,
            norm_precip_mm: 80.0,
            spi3: -2.0,
        },
    );
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &dry,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Modern,
        places: &places,
        people: &people,
        hearths: &hearths,
        dice: &d,
        params: &params,
    };
    let mut l = HazardLedger::new();
    daily(&mut l, &ctx, 0);
    assert!(price_factor(&l, Good::Grain) > 1.0);
    let wet = FixedWeather(
        hour(25.0, 30.0),
        MonthClimate {
            precip_mm: 80.0,
            norm_precip_mm: 80.0,
            spi3: 0.5,
        },
    );
    let ctx = SettlementCtx {
        weather: &wet,
        ..ctx
    };
    daily(&mut l, &ctx, 1);
    assert_eq!(price_factor(&l, Good::Grain), 1.0);
}

#[test]
pub(in super::super) fn scene_resolve_then_daily_skips() {
    let mut site = Site::flat(Biome::Grassland);
    site.coast_km = Some(1.0);
    site.elev_m = 1.0;
    let t = HazardTables {
        quakes: vec![QuakeRow {
            mw: 9.2,
            dist_km: 60.0,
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
    let mut actors = vec![SceneActor {
        person: ppl[0].id,
        place: ppl[0].place,
        height_m: 1.7,
        mass_kg: 70.0,
        alive: true,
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
pub(in super::super) fn house_fires_come_through_daily() {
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
    l.events.extend(house_fires(502, &hearths, 1.0, 1440, &d));
    let fx = daily(&mut l, &ctx, 502);
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::PlaceBurning { event, place, .. } if *place == pl && event.starts_with("house_fire.d502"))), "a burnt-out house catches fire again: {fx:?}");
}

/// Review fix (s10 3.10): a catch-up applies the events of every stepped day, not only the last
/// `ledger_days`.
#[test]
pub(in super::super) fn catch_up_applies_every_stepped_day() {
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
pub(in super::super) fn distant_fire_cues() {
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
pub(in super::super) fn lightning_fires_of_a_temperate_year_are_few() {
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
pub(in super::super) fn a_far_fire_is_told_when_its_smoke_is_seen() {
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
pub(in super::super) fn horizon_on_earth() {
    assert!((horizon_km(6371.0, 1000.0) - 112.88).abs() < 0.05);
}

/// Review fix (s10 3.1.3): arc volcanoes stand on the land side of a subduction / island-arc boundary.
#[test]
pub(in super::super) fn arc_cells_are_land_cells() {
    use we_planet::Boundary;
    assert!(is_arc_cell(Boundary::Subduction, false));
    assert!(!is_arc_cell(Boundary::Subduction, true));
    assert!(is_arc_cell(Boundary::IslandArc, false));
    assert!(!is_arc_cell(Boundary::IslandArc, true));
    assert!(!is_arc_cell(Boundary::Collision, false));
    assert!(!is_arc_cell(Boundary::Transform, false));
}

pub(in super::super) fn ev_at(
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
pub(in super::super) fn lightning_roof_strike_scales_with_modelled_buildings() {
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
pub(in super::super) fn burnt_out_row_is_not_burning() {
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
pub(in super::super) fn burial_death_param_drives_harm_and_threat() {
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
            threat: 0.0,
        }];
        let fx = scene_resolve(&mut l, &ctx, (3 * 1440, 4 * 1440), &mut actors);
        (
            fx[0].outcome.clone(),
            actors[0].threat,
            expected_lethality(&slide, false, false, 0.0, 1.7, &params),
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
pub(in super::super) fn buildings(n: u64, class: BuildingClass, roof: RoofClass) -> Vec<PlaceInfo> {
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
pub(in super::super) fn hit_by(places: &[PlaceInfo], ev: &HazardEvent) -> (usize, usize) {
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
