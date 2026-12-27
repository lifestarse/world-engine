//! s10 section 8 items 11-21 plus ledger, scene and cue invariants.

use super::*;
use crate::physics::quake::BoundaryKind;
use crate::physics::sky::*;
use crate::physics::volcano::RoofClass;
use std::collections::BTreeSet;
use we_checks::{DiceScope, DiceSource};
use we_contracts::genesis::TechTier;
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_core::math::round_to;
use we_planet::Biome;

fn dice(seed: u64) -> DiceSource {
    DiceSource::new(WorldSeed(seed), DiceScope::Hazard)
}

fn hour(temp: f64, rh: f64) -> HazardHour {
    HazardHour::calm(temp, rh)
}

fn day_of(h: HazardHour) -> Vec<HazardHour> {
    (0..24)
        .map(|i| HazardHour {
            sun_elevation_deg: if (7..19).contains(&i) { 30.0 } else { -20.0 },
            ..h.clone()
        })
        .collect()
}

fn no_tables() -> HazardTables {
    HazardTables {
        year_days: 365.25,
        ..HazardTables::default()
    }
}

fn step(
    st: &mut HazardState,
    site: &Site,
    t: &HazardTables,
    hours: &[HazardHour],
    m: &MonthClimate,
    day: i64,
    d: &DiceSource,
) -> Vec<HazardEvent> {
    step_day(
        st,
        site,
        t,
        hours,
        m,
        day,
        1440,
        1.0,
        d,
        &HazardParams::default(),
    )
}

fn kinds(evs: &[HazardEvent]) -> Vec<&'static str> {
    evs.iter().map(|e| e.data.code()).collect()
}

#[test]
fn empty_hours_change_nothing() {
    let mut st = new_state();
    let before = st.clone();
    assert!(step(
        &mut st,
        &Site::flat(Biome::Grassland),
        &no_tables(),
        &[],
        &MonthClimate::default(),
        0,
        &dice(1)
    )
    .is_empty());
    assert_eq!(st, before);
}

#[test]
fn three_days_deterministic() {
    let mut site = Site::flat(Biome::Grassland);
    site.quake_sources = vec![QuakeSource {
        dist_km: 30.0,
        kind: BoundaryKind::Subduction,
        sea: true,
        length_km: 100.0,
    }];
    site.volcanoes = vec![VolcanoSource {
        dist_km: 15.0,
        kind: VentKind::Arc,
    }];
    site.coast_km = Some(2.0);
    let t = tables_for(&site, 1440.0);
    let mut t = t;
    for r in &mut t.quakes {
        r.rate *= 1e4;
    }
    let hot = HazardHour {
        thunder: true,
        wind_ms: 6.0,
        gust_ms: 30.0,
        ..hour(35.0, 10.0)
    };
    let run = || {
        let mut st = new_state();
        let mut all = Vec::new();
        for d in 0..3 {
            all.extend(step(
                &mut st,
                &site,
                &t,
                &day_of(hot.clone()),
                &MonthClimate::default(),
                d,
                &dice(9),
            ));
        }
        (all, st)
    };
    let (a, sa) = run();
    let (b, sb) = run();
    assert_eq!(a, b);
    assert_eq!(
        serde_json::to_string(&sa).unwrap(),
        serde_json::to_string(&sb).unwrap()
    );
    assert!(!a.is_empty());
    let ids: std::collections::BTreeSet<&str> = a.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids.len(), a.len(), "ids unique");
}

#[test]
fn thunder_lights_fires_then_snow_puts_them_out() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let mut st = new_state();
    let d = dice(4);
    let dry = HazardHour {
        wind_ms: 5.0,
        ..hour(35.0, 10.0)
    };
    step(
        &mut st,
        &site,
        &t,
        &day_of(dry.clone()),
        &MonthClimate::default(),
        0,
        &d,
    );
    let mut evs = Vec::new();
    for day in 1..4 {
        evs.extend(step(
            &mut st,
            &site,
            &t,
            &day_of(HazardHour {
                thunder: true,
                ..dry.clone()
            }),
            &MonthClimate::default(),
            day,
            &d,
        ));
    }
    let k = kinds(&evs);
    assert!(k.contains(&"thunder"));
    assert!(k.contains(&"wildfire"), "{k:?}");
    assert!(st.fires.len() <= MAX_FIRES);
    assert!(evs
        .iter()
        .filter(|e| e.data.code() == "wildfire")
        .all(|e| !e.near));
    let snowy = HazardHour {
        snow_mm: 2.0,
        ..hour(-10.0, 90.0)
    };
    for day in 4..7 {
        step(
            &mut st,
            &site,
            &t,
            &day_of(snowy.clone()),
            &MonthClimate::default(),
            day,
            &d,
        );
    }
    assert!(st.swe_mm > 0.0);
    assert!(st.fires.is_empty());
}

#[test]
fn snow_pack_follows_snow_step() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let mut st = new_state();
    let d = dice(4);
    let snowy = HazardHour {
        snow_mm: 1.0,
        ..hour(-5.0, 90.0)
    };
    let mut reference = we_environ::snow::SnowState::default();
    for day in 0..2 {
        let hours = day_of(snowy.clone());
        step(
            &mut st,
            &site,
            &t,
            &hours,
            &MonthClimate::default(),
            day,
            &d,
        );
        for h in &hours {
            reference.step_hour(&h.to_environ(), 1.0).unwrap();
        }
        assert_eq!(st.swe_mm, reference.swe_mm);
    }
    assert!((st.swe_mm - 48.0).abs() < 1e-9, "{}", st.swe_mm);
    let mut melted_seen = false;
    for day in 2..40 {
        let hours = day_of(HazardHour {
            cloud: 0.0,
            wind_ms: 3.0,
            vapor_hpa: 12.0,
            ..hour(15.0, 60.0)
        });
        let mut melt = 0.0;
        for h in &hours {
            melt += reference.step_hour(&h.to_environ(), 1.0).unwrap();
            melted_seen |= reference.melted;
        }
        step(
            &mut st,
            &site,
            &t,
            &hours,
            &MonthClimate::default(),
            day,
            &d,
        );
        assert!((st.in3[2] - melt).abs() < 1e-9);
        melted_seen |= st.snow_melted;
        if st.swe_mm == 0.0 {
            break;
        }
    }
    assert!(melted_seen);
    assert_eq!((st.swe_mm, st.snow_melted), (0.0, false));
}

#[test]
fn old_state_reads_snow_melted_false() {
    let mut v = serde_json::to_value(new_state()).unwrap();
    v.as_object_mut().unwrap().remove("snow_melted");
    let st: HazardState = serde_json::from_value(v).unwrap();
    assert!(!st.snow_melted);
}

#[test]
fn old_state_reads_no_bound_of_unseen_snow() {
    let mut v = serde_json::to_value(HazardState {
        snow_unseen_mm: Some(3.0),
        ..new_state()
    })
    .unwrap();
    assert_eq!(v["snow_unseen_mm"], 3.0);
    v.as_object_mut().unwrap().remove("snow_unseen_mm");
    let st: HazardState = serde_json::from_value(v).unwrap();
    assert_eq!(st.snow_unseen_mm, None);
    // a state that was never stepped is saved as before the field
    assert!(serde_json::to_value(new_state())
        .unwrap()
        .get("snow_unseen_mm")
        .is_none());
}

/// A dry climate: 10 mm a month, so at most 120 mm of older snow.
fn dry_month() -> MonthClimate {
    MonthClimate {
        precip_mm: 10.0,
        norm_precip_mm: 10.0,
        spi3: 0.0,
    }
}

#[test]
fn snow_from_before_the_first_stepped_day_is_bounded_until_a_thaw() {
    let (site, t, d) = (Site::flat(Biome::Grassland), no_tables(), dice(4));
    let mut st = new_state();
    step(
        &mut st,
        &site,
        &t,
        &day_of(hour(-10.0, 60.0)),
        &dry_month(),
        0,
        &d,
    );
    assert_eq!(
        (st.swe_mm, st.snow_unseen_mm),
        (0.0, Some(UNSEEN_SNOW_MONTHS * 10.0)),
        "frost melts none of it"
    );
    let thaw = HazardHour {
        wind_ms: 5.0,
        vapor_hpa: 12.0,
        ..hour(12.0, 85.0)
    };
    let mut days = 0;
    while st.snow_unseen_mm != Some(0.0) {
        let before = st.snow_unseen_mm.expect("a bound");
        days += 1;
        step(
            &mut st,
            &site,
            &t,
            &day_of(thaw.clone()),
            &dry_month(),
            days,
            &d,
        );
        assert!(st.snow_unseen_mm.expect("a bound") < before, "day {days}");
        assert!(days < 10, "{:?}", st.snow_unseen_mm);
    }
    assert!(days > 1, "one mild day does not take 120 mm");
}

/// The trace of snow the weather engine leaves in every rain is rain; real snow and sleet keep their split.
#[test]
fn the_trace_of_snow_in_a_rain_is_rain() {
    let split = |rain_mm: f64, snow_mm: f64| {
        let w = HazardHour {
            rain_mm,
            snow_mm,
            precip_mm: rain_mm + snow_mm,
            ..hour(4.0, 95.0)
        }
        .to_environ();
        (w.rain_mm, w.snow_mm)
    };
    let (rain, snow) = split(0.4986, 0.0014);
    assert!((rain - 0.5).abs() < 1e-12 && snow == 0.0, "{rain}, {snow}");
    assert_eq!(split(1.5, 0.5), (1.5, 0.5));
    assert_eq!(split(0.0, 2.0), (0.0, 2.0));
    assert_eq!(split(0.0, 0.0), (0.0, 0.0));

    let wet = HazardHour {
        rain_mm: 0.4986,
        snow_mm: 0.0014,
        precip_mm: 0.5,
        vapor_hpa: 7.7,
        wind_ms: 1.0,
        cloud: 0.8,
        sun_elevation_deg: -20.0,
        ..hour(4.0, 95.0)
    };
    let mut st = new_state();
    step(
        &mut st,
        &Site::flat(Biome::Grassland),
        &no_tables(),
        &vec![wet; 24],
        &dry_month(),
        0,
        &dice(4),
    );
    assert_eq!((st.swe_mm, st.hn), (0.0, [0.0; 3]));
    let water: f64 = st.rain72.iter().sum();
    assert!((water - 12.0).abs() < 1e-9, "no water is lost: {water} mm");
}

#[test]
fn forced_eruption_wetness() {
    let site = Site::flat(Biome::Grassland);
    let t = HazardTables {
        volcanoes: vec![VolcanoRow {
            vei: 4.5,
            dist_km: 40.0,
            vent: 0,
            rate: 1e6,
        }],
        ..no_tables()
    };
    let d = dice(2);
    let base = day_of(hour(15.0, 60.0));
    let first = step(
        &mut new_state(),
        &site,
        &t,
        &base,
        &MonthClimate::default(),
        0,
        &d,
    );
    let er: Vec<&HazardEvent> = first
        .iter()
        .filter(|e| e.data.code() == "eruption")
        .collect();
    assert_eq!(er.len(), 1);
    let h = (er[0].minute / 60) as usize;
    let wet_of = |hours: &[HazardHour]| {
        let ev = step(
            &mut new_state(),
            &site,
            &t,
            hours,
            &MonthClimate::default(),
            0,
            &d,
        );
        ev.iter()
            .find_map(|e| {
                if let HazardKind::Eruption { wet, .. } = e.data {
                    Some(wet)
                } else {
                    None
                }
            })
            .unwrap()
    };
    assert!(!wet_of(&base));
    let mut rain = base.clone();
    rain[h].rain_mm = 2.0;
    assert!(wet_of(&rain));
    if h > 0 {
        let mut early = base.clone();
        early[h - 1].rain_mm = 2.0;
        assert!(!wet_of(&early));
    }
    let mut garbage = base.clone();
    garbage[h].rain_mm = f64::NAN;
    assert!(!wet_of(&garbage));
    // 9.7: every future eruption is signalled (rate 1e6: one per day for 60 days at 0.8 reliability)
    let signs = first
        .iter()
        .filter(|e| e.data.code() == "volcano_signs")
        .count();
    assert!(signs > 30, "{signs}");
    let legacy = step_day(
        &mut new_state(),
        &site,
        &t,
        &base,
        &MonthClimate::default(),
        0,
        1440,
        1.0,
        &d,
        &HazardParams::legacy(),
    );
    assert_eq!(
        legacy
            .iter()
            .filter(|e| e.data.code() == "volcano_signs")
            .count(),
        1
    );
}

#[test]
fn eruption_wetness_remainder_minute_uses_last_row() {
    use super::day::wet_from;
    // item 16: day_min 1465, minute 1450, 24 rows -> hour index clamps to row 23
    let mut hours = day_of(hour(15.0, 60.0));
    assert_eq!(hours.len(), 24);
    assert!(!wet_from(&hours, 1450));
    hours[23].rain_mm = 1.0;
    assert!(wet_from(&hours, 1450));
    hours[23].rain_mm = 0.0;
    hours[22].rain_mm = 1.0;
    assert!(!wet_from(&hours, 1450));
    assert!(wet_from(&hours, 22 * 60));
    // garbage and empty rows are dry
    hours[22].rain_mm = f64::NAN;
    assert!(!wet_from(&hours, 0));
    assert!(!wet_from(&[], 1450));
    // the full stepper with day_min 1465 never panics on the clamp
    let site = Site::flat(Biome::Grassland);
    let t = HazardTables {
        volcanoes: vec![VolcanoRow {
            vei: 4.5,
            dist_km: 40.0,
            vent: 0,
            rate: 1e6,
        }],
        ..no_tables()
    };
    let d = dice(5);
    let mut wet_last = day_of(hour(15.0, 60.0));
    wet_last[23].rain_mm = 3.0;
    let ev = step_day(
        &mut new_state(),
        &site,
        &t,
        &wet_last,
        &MonthClimate::default(),
        0,
        1465,
        1.0,
        &d,
        &HazardParams::default(),
    );
    let er = ev
        .iter()
        .find_map(|e| {
            if let HazardKind::Eruption { wet, .. } = e.data {
                Some((e.minute, wet))
            } else {
                None
            }
        })
        .unwrap();
    assert!(er.0 < 1465);
    assert!(er.1, "rain in the last row reaches every eruption minute");
}

fn river_site() -> Site {
    let mut s = Site::flat(Biome::Grassland);
    s.river_q_m3s = Some(20.0);
    s.river_dist_km = Some(0.05);
    s.slope_deg = 0.5;
    s
}

#[test]
fn storm_and_flood() {
    let s = river_site();
    let t = no_tables();
    let mut st = new_state();
    let d = dice(5);
    let mut evs = Vec::new();
    let wild = HazardHour {
        gust_ms: 60.0,
        wind_ms: 30.0,
        rain_mm: 30.0,
        ..hour(15.0, 95.0)
    };
    for day in 0..2 {
        evs.extend(step(
            &mut st,
            &s,
            &t,
            &day_of(wild.clone()),
            &MonthClimate::default(),
            day,
            &d,
        ));
    }
    let k = kinds(&evs);
    assert!(k.contains(&"storm") && k.contains(&"flood"), "{k:?}");
    let storm = evs.iter().find(|e| e.data.code() == "storm").unwrap();
    assert!(matches!(storm.data, HazardKind::Storm { level: 3, .. }));
    assert_eq!(wind_damage(70.0), 4);
}

#[test]
fn flood_depth_matches_hourly_series() {
    let s = river_site();
    let t = no_tables();
    let d = dice(5);
    let mut st = new_state();
    step(
        &mut st,
        &s,
        &t,
        &day_of(HazardHour {
            rain_mm: 10.0,
            ..hour(15.0, 95.0)
        }),
        &MonthClimate::default(),
        0,
        &d,
    );
    let prev = st.in3[1] + st.in3[2];
    let hours: Vec<HazardHour> = (0..24)
        .map(|i| HazardHour {
            rain_mm: if i == 5 { 200.0 } else { 3.0 },
            ..hour(15.0, 95.0)
        })
        .collect();
    let evs = step(&mut st, &s, &t, &hours, &MonthClimate::default(), 1, &d);
    let f = evs
        .iter()
        .find(|e| e.data.code() == "flood")
        .expect("flood");
    let HazardKind::Flood {
        depth_m,
        rise_m_h,
        fast,
        ..
    } = f.data
    else {
        panic!()
    };
    let above = 0.05 * 1000.0 * we_core::math::tan(we_core::math::to_rad(0.5));
    let inputs: Vec<f64> = hours.iter().map(|h| h.rain_mm).collect();
    let series = flood_depths(Some(20.0), prev, &inputs, s.precip_mm, above, 365.25);
    assert_eq!(series.len(), 25);
    assert!((series[24] - depth_m).abs() < 0.006);
    assert!((max_rise(&series) - rise_m_h).abs() < 6e-4);
    assert_eq!(fast, flood_fast(rise_m_h, depth_m));
    assert_eq!(f.minute, 5 * 60);
    // one-row day rises from the zero point of the two previous days
    let one = flood_depths(Some(20.0), 0.0, &[500.0], 800.0, 0.0, 365.25);
    assert_eq!(one[0], 0.0);
    assert!(max_rise(&one) == one[1]);
}

#[test]
fn flood_fast_bounds() {
    assert!(flood_fast(0.5, 2.1));
    assert!(!flood_fast(0.49999999999, 2.1));
    assert!(!flood_fast(0.5, 2.0999999999));
}

#[test]
fn routing_lowers_the_peak() {
    let s = river_site();
    let t = no_tables();
    let hours: Vec<HazardHour> = (0..24)
        .map(|i| HazardHour {
            rain_mm: if i < 2 { 150.0 } else { 0.0 },
            ..hour(15.0, 95.0)
        })
        .collect();
    let depth = |p: HazardParams| {
        let mut st = new_state();
        let ev = step_day(
            &mut st,
            &s,
            &t,
            &hours,
            &MonthClimate::default(),
            0,
            1440,
            1.0,
            &dice(1),
            &p,
        );
        ev.iter()
            .find_map(|e| {
                if let HazardKind::Flood { rise_m_h, .. } = e.data {
                    Some(rise_m_h)
                } else {
                    None
                }
            })
            .unwrap_or(0.0)
    };
    let raw = depth(HazardParams::default());
    let routed = depth(HazardParams {
        routing_lag_h: Some(12.0),
        ..HazardParams::default()
    });
    assert!(raw > 0.0 && routed < raw, "{raw} {routed}");
}

#[test]
fn drought_onset_and_end() {
    let s = Site::flat(Biome::Grassland);
    let t = no_tables();
    let mut st = new_state();
    let d = dice(1);
    let hours = day_of(hour(20.0, 50.0));
    let a = step(
        &mut st,
        &s,
        &t,
        &hours,
        &MonthClimate {
            precip_mm: 20.0,
            norm_precip_mm: 80.0,
            spi3: -1.5,
        },
        0,
        &d,
    );
    let dr = a.iter().find(|e| e.data.code() == "drought").unwrap();
    assert!(matches!(dr.data, HazardKind::Drought { loss, .. } if loss > 0.0));
    let b = step(
        &mut st,
        &s,
        &t,
        &hours,
        &MonthClimate {
            precip_mm: 20.0,
            norm_precip_mm: 80.0,
            spi3: -1.5,
        },
        1,
        &d,
    );
    assert!(b.iter().all(|e| e.data.code() != "drought"));
    let c = step(
        &mut st,
        &s,
        &t,
        &hours,
        &MonthClimate {
            precip_mm: 80.0,
            norm_precip_mm: 80.0,
            spi3: 0.0,
        },
        30,
        &d,
    );
    assert!(c.iter().any(|e| e.data.code() == "drought_end"));
}

#[test]
fn quakes_aftershocks_and_tsunami() {
    let mut site = Site::flat(Biome::Grassland);
    site.coast_km = Some(1.0);
    site.elev_m = 2.0;
    let t = HazardTables {
        quakes: vec![QuakeRow {
            mw: 9.0,
            dist_km: 100.0,
            kind: BoundaryKind::Subduction,
            sea: true,
            rate: 1e6,
        }],
        ..no_tables()
    };
    let mut st = new_state();
    let d = dice(8);
    let evs = step(
        &mut st,
        &site,
        &t,
        &day_of(hour(15.0, 60.0)),
        &MonthClimate::default(),
        0,
        &d,
    );
    let main = evs
        .iter()
        .find(|e| matches!(e.data, HazardKind::Quake { main: true, .. }))
        .unwrap();
    let ts = evs.iter().find(|e| e.data.code() == "tsunami").unwrap();
    assert!(ts.minute > main.minute);
    assert!(evs
        .iter()
        .any(|e| matches!(e.data, HazardKind::Quake { main: false, .. })));
    for e in &evs {
        if let HazardKind::Quake {
            main: false, mw, ..
        } = e.data
        {
            assert!(mw <= 9.0 - 1.2 + 1e-9);
        }
    }
    assert!(!st.mains.is_empty());
    // decay: far fewer aftershocks a month later with no new main shock
    let quiet = no_tables();
    let mut n = Vec::new();
    for day in [1, 2, 30, 31] {
        let e = step(
            &mut st,
            &site,
            &quiet,
            &day_of(hour(15.0, 60.0)),
            &MonthClimate::default(),
            day,
            &d,
        );
        n.push(e.iter().filter(|e| e.data.code() == "quake").count());
    }
    assert!(n[0] + n[1] >= n[2] + n[3], "{n:?}");
}

#[test]
fn site_from_planet() {
    let p = we_planet::generate(1, 0, &we_planet::PlanetOverrides::earth_at(4)).unwrap();
    let mut land = None;
    for i in 0..p.columns.sea.len() {
        if !p.columns.sea.as_slice()[i] {
            land = Some(i);
            break;
        }
    }
    let i = land.unwrap();
    let g = p.grid();
    let (lat, lon) = (g.lat[i], g.lon[i]);
    let s = site_of(&p, lat, lon).unwrap();
    assert_eq!(slope_at(&p, lat, lon).unwrap(), s.slope_deg);
    assert_eq!(s, site_of(&p, lat, lon).unwrap());
    // the colder solstice of the cell, as far below the point's mean as below the cell's
    let check_cold = |s: &Site| {
        let cell = p.cell(s.cell).unwrap();
        let cold = cell.t_north_summer_c.min(cell.t_south_summer_c);
        assert!(
            ((s.t_mean_c - s.t_cold_c) - (cell.t_mean_c - cold)).abs() < 0.011,
            "{} at mean {}, cell {cold} at {}",
            s.t_cold_c,
            s.t_mean_c,
            cell.t_mean_c
        );
        assert!(s.t_cold_c <= s.t_mean_c + 0.02);
    };
    check_cold(&s);
    // At a cell centre the point has the mean of its cell and there is nothing to shift. Part of the
    // way to a neighbour the means differ, and the cold must move with them.
    let sea = p.columns.sea.as_slice();
    let (off_cell, off_lat, off_lon) = (0..g.n)
        .filter(|&c| !sea[c])
        .find_map(|c| {
            let mean = p.cell(c as u32).unwrap().t_mean_c;
            p.neighbors(c as u32).iter().find_map(|&nb| {
                let (a, b) = (g.xyz[c], g.xyz[nb as usize]);
                let v = [0usize, 1, 2].map(|k| 0.7 * a[k] + 0.3 * b[k]);
                let len = we_core::math::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
                let (la, lo) = we_planet::xyz_to_latlon(v.map(|x| x / len));
                let q = p.sample(la, lo);
                (p.nearest(la, lo) == c as u32 && q.land && (q.t_mean_c - mean).abs() >= 0.5)
                    .then_some((c as u32, la, lo))
            })
        })
        .expect("a land point with another mean than its cell");
    let off = site_of(&p, off_lat, off_lon).unwrap();
    assert_eq!(off.cell, off_cell);
    let off_mean = p.cell(off_cell).unwrap().t_mean_c;
    assert!(
        (off.t_mean_c - off_mean).abs() >= 0.5,
        "{} against the cell's {off_mean}",
        off.t_mean_c
    );
    check_cold(&off);
    // item 21: slope_at's one refine call is identical to site_of's first (city, n=9)
    let (z, sp) = super::site::city_patch(&p, lat, lon).unwrap();
    let direct = p.refine(lat, lon, we_planet::RefineLevel::City, 9).unwrap();
    assert_eq!(z.len(), direct.samples.len());
    assert_eq!(sp, direct.spacing_km * 1000.0);
    for (zr, dr) in z.iter().zip(&direct.samples) {
        let dz: Vec<f64> = dr.iter().map(|s| s.s.elev_m).collect();
        assert_eq!(zr, &dz);
    }
    assert!(s.quake_sources.iter().all(|q| q.dist_km <= FAR_KM));
    assert!(s.river_q_m3s.is_none_or(|q| q > 0.0));
    assert!(s.g_m_s2 > 5.0 && s.radius_km > 1000.0);
    let t = tables_for(&s, 1440.0);
    assert!(t.quakes.iter().all(|r| r.rate > 0.0 && r.mw <= 9.6));
}

// ---- ledger ----

struct FixedWeather(HazardHour, MonthClimate);

impl WeatherSource for FixedWeather {
    fn hours(&self, _day: WorldDay) -> Vec<HazardHour> {
        day_of(self.0.clone())
    }
    fn month(&self, _day: WorldDay) -> MonthClimate {
        self.1
    }
}

fn town() -> (Vec<PlaceInfo>, Vec<PersonInfo>, Vec<Hearth>) {
    let mut places = Vec::new();
    let mut people = Vec::new();
    let mut hearths = Vec::new();
    for h in 0..40u64 {
        let home = PlaceId(1000 + h);
        places.push(PlaceInfo {
            id: home,
            indoor: true,
            home: Some(home),
            ground_burns: false,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        });
        hearths.push(Hearth { home, place: home });
        for k in 0..3u64 {
            let id = PersonId(h * 10 + k);
            people.push(PersonInfo {
                id,
                place: Some(if k == 2 { PlaceId(1) } else { home }),
                home: Some(home),
                height_m: 1.7,
                mass_kg: 70.0,
                alive: true,
                in_scene: false,
            });
        }
    }
    places.push(PlaceInfo {
        id: PlaceId(1),
        indoor: false,
        home: None,
        ground_burns: true,
        class: BuildingClass::Timber,
        roof: RoofClass::Timber,
    });
    (places, people, hearths)
}

#[test]
fn ledger_storm_collapse_and_idempotence() {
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
    let fx = daily(&mut l, &ctx, 10);
    assert!(fx
        .iter()
        .any(|e| matches!(e, WorldEffect::PlaceDamaged { damage, .. } if damage.level == 4)));
    assert!(fx
        .iter()
        .any(|e| matches!(e, WorldEffect::Displaced { .. })));
    assert!(fx
        .iter()
        .any(|e| matches!(e, WorldEffect::Wound { .. } | WorldEffect::Death { .. })));
    let again = daily(&mut l, &ctx, 10);
    assert!(again.is_empty(), "{again:?}");
    let mut l2 = HazardLedger::new();
    assert_eq!(fx, daily(&mut l2, &ctx, 10));
    // json round trip of the ledger
    let back: HazardLedger = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
    assert_eq!(back, l);
}

#[test]
fn ledger_catch_up_gap_and_prune() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(3);
    let params = HazardParams::default();
    let w = FixedWeather(hour(10.0, 60.0), MonthClimate::default());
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
    let fx = daily(&mut l, &ctx, 1000);
    assert!(fx
        .iter()
        .any(|e| matches!(e, WorldEffect::Gap { from: 1, to: 634 })));
    assert_eq!(l.state.day, Some(1000));
    assert!(l.events.iter().all(|e| e.day >= 970));
}

/// Places of the mixed graph: a house (hall, room and yard), the field, the market square and a
/// workshop nobody lives in.
const HALL: PlaceId = PlaceId(10);
const ROOM: PlaceId = PlaceId(11);
const YARD: PlaceId = PlaceId(12);
const FIELD: PlaceId = PlaceId(20);
const SQUARE: PlaceId = PlaceId(21);
const SHOP: PlaceId = PlaceId(30);

mod house_fires_come_through_daily;
use house_fires_come_through_daily::*;

mod building_classes_meet_hazards_differentl;
use building_classes_meet_hazards_differentl::*;
