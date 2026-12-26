//! s10 section 8 items 11-21 plus ledger, scene and cue invariants.

use super::*;
use crate::physics::quake::BoundaryKind;
use crate::physics::sky::*;
use crate::physics::volcano::RoofClass;
use we_checks::{DiceScope, DiceSource};
use we_contracts::genesis::TechTier;
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_planet::Biome;
use std::collections::BTreeSet;
use we_core::math::round_to;

fn dice(seed: u64) -> DiceSource {
    DiceSource::new(WorldSeed(seed), DiceScope::Hazard)
}

fn hour(temp: f64, rh: f64) -> HazardHour {
    HazardHour::calm(temp, rh)
}

fn day_of(h: HazardHour) -> Vec<HazardHour> {
    (0..24).map(|i| HazardHour { sun_elevation_deg: if (7..19).contains(&i) { 30.0 } else { -20.0 }, ..h.clone() }).collect()
}

fn no_tables() -> HazardTables {
    HazardTables { year_days: 365.25, ..HazardTables::default() }
}

fn step(st: &mut HazardState, site: &Site, t: &HazardTables, hours: &[HazardHour], m: &MonthClimate, day: i64, d: &DiceSource) -> Vec<HazardEvent> {
    step_day(st, site, t, hours, m, day, 1440, 1.0, d, &HazardParams::default())
}

fn kinds(evs: &[HazardEvent]) -> Vec<&'static str> {
    evs.iter().map(|e| e.data.code()).collect()
}

#[test]
fn empty_hours_change_nothing() {
    let mut st = new_state();
    let before = st.clone();
    assert!(step(&mut st, &Site::flat(Biome::Grassland), &no_tables(), &[], &MonthClimate::default(), 0, &dice(1)).is_empty());
    assert_eq!(st, before);
}

#[test]
fn three_days_deterministic() {
    let mut site = Site::flat(Biome::Grassland);
    site.quake_sources = vec![QuakeSource { dist_km: 30.0, kind: BoundaryKind::Subduction, sea: true, length_km: 100.0 }];
    site.volcanoes = vec![VolcanoSource { dist_km: 15.0, kind: VentKind::Arc }];
    site.coast_km = Some(2.0);
    let t = tables_for(&site, 1440.0);
    let mut t = t;
    for r in &mut t.quakes {
        r.rate *= 1e4;
    }
    let hot = HazardHour { thunder: true, wind_ms: 6.0, gust_ms: 30.0, ..hour(35.0, 10.0) };
    let run = || {
        let mut st = new_state();
        let mut all = Vec::new();
        for d in 0..3 {
            all.extend(step(&mut st, &site, &t, &day_of(hot.clone()), &MonthClimate::default(), d, &dice(9)));
        }
        (all, st)
    };
    let (a, sa) = run();
    let (b, sb) = run();
    assert_eq!(a, b);
    assert_eq!(serde_json::to_string(&sa).unwrap(), serde_json::to_string(&sb).unwrap());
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
    let dry = HazardHour { wind_ms: 5.0, ..hour(35.0, 10.0) };
    step(&mut st, &site, &t, &day_of(dry.clone()), &MonthClimate::default(), 0, &d);
    let mut evs = Vec::new();
    for day in 1..4 {
        evs.extend(step(&mut st, &site, &t, &day_of(HazardHour { thunder: true, ..dry.clone() }), &MonthClimate::default(), day, &d));
    }
    let k = kinds(&evs);
    assert!(k.contains(&"thunder"));
    assert!(k.contains(&"wildfire"), "{k:?}");
    assert!(st.fires.len() <= MAX_FIRES);
    assert!(evs.iter().filter(|e| e.data.code() == "wildfire").all(|e| !e.near));
    let snowy = HazardHour { snow_mm: 2.0, ..hour(-10.0, 90.0) };
    for day in 4..7 {
        step(&mut st, &site, &t, &day_of(snowy.clone()), &MonthClimate::default(), day, &d);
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
    let snowy = HazardHour { snow_mm: 1.0, ..hour(-5.0, 90.0) };
    let mut reference = we_environ::snow::SnowState::default();
    for day in 0..2 {
        let hours = day_of(snowy.clone());
        step(&mut st, &site, &t, &hours, &MonthClimate::default(), day, &d);
        for h in &hours {
            reference.step_hour(&h.to_environ(), 1.0).unwrap();
        }
        assert_eq!(st.swe_mm, reference.swe_mm);
    }
    assert!((st.swe_mm - 48.0).abs() < 1e-9, "{}", st.swe_mm);
    let mut melted_seen = false;
    for day in 2..40 {
        let hours = day_of(HazardHour { cloud: 0.0, wind_ms: 3.0, vapor_hpa: 12.0, ..hour(15.0, 60.0) });
        let mut melt = 0.0;
        for h in &hours {
            melt += reference.step_hour(&h.to_environ(), 1.0).unwrap();
            melted_seen |= reference.melted;
        }
        step(&mut st, &site, &t, &hours, &MonthClimate::default(), day, &d);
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
    let mut v = serde_json::to_value(HazardState { snow_unseen_mm: Some(3.0), ..new_state() }).unwrap();
    assert_eq!(v["snow_unseen_mm"], 3.0);
    v.as_object_mut().unwrap().remove("snow_unseen_mm");
    let st: HazardState = serde_json::from_value(v).unwrap();
    assert_eq!(st.snow_unseen_mm, None);
    // a state that was never stepped is saved as before the field
    assert!(serde_json::to_value(new_state()).unwrap().get("snow_unseen_mm").is_none());
}

/// A dry climate: 10 mm a month, so at most 120 mm of older snow.
fn dry_month() -> MonthClimate {
    MonthClimate { precip_mm: 10.0, norm_precip_mm: 10.0, spi3: 0.0 }
}

#[test]
fn snow_from_before_the_first_stepped_day_is_bounded_until_a_thaw() {
    let (site, t, d) = (Site::flat(Biome::Grassland), no_tables(), dice(4));
    let mut st = new_state();
    step(&mut st, &site, &t, &day_of(hour(-10.0, 60.0)), &dry_month(), 0, &d);
    assert_eq!((st.swe_mm, st.snow_unseen_mm), (0.0, Some(UNSEEN_SNOW_MONTHS * 10.0)), "frost melts none of it");
    let thaw = HazardHour { wind_ms: 5.0, vapor_hpa: 12.0, ..hour(12.0, 85.0) };
    let mut days = 0;
    while st.snow_unseen_mm != Some(0.0) {
        let before = st.snow_unseen_mm.expect("a bound");
        days += 1;
        step(&mut st, &site, &t, &day_of(thaw.clone()), &dry_month(), days, &d);
        assert!(st.snow_unseen_mm.expect("a bound") < before, "day {days}");
        assert!(days < 10, "{:?}", st.snow_unseen_mm);
    }
    assert!(days > 1, "one mild day does not take 120 mm");
}

/// The trace of snow the weather engine leaves in every rain is rain; real snow and sleet keep their split.
#[test]
fn the_trace_of_snow_in_a_rain_is_rain() {
    let split = |rain_mm: f64, snow_mm: f64| {
        let w = HazardHour { rain_mm, snow_mm, precip_mm: rain_mm + snow_mm, ..hour(4.0, 95.0) }.to_environ();
        (w.rain_mm, w.snow_mm)
    };
    let (rain, snow) = split(0.4986, 0.0014);
    assert!((rain - 0.5).abs() < 1e-12 && snow == 0.0, "{rain}, {snow}");
    assert_eq!(split(1.5, 0.5), (1.5, 0.5));
    assert_eq!(split(0.0, 2.0), (0.0, 2.0));
    assert_eq!(split(0.0, 0.0), (0.0, 0.0));

    let wet = HazardHour { rain_mm: 0.4986, snow_mm: 0.0014, precip_mm: 0.5, vapor_hpa: 7.7, wind_ms: 1.0, cloud: 0.8, sun_elevation_deg: -20.0, ..hour(4.0, 95.0) };
    let mut st = new_state();
    step(&mut st, &Site::flat(Biome::Grassland), &no_tables(), &vec![wet; 24], &dry_month(), 0, &dice(4));
    assert_eq!((st.swe_mm, st.hn), (0.0, [0.0; 3]));
    let water: f64 = st.rain72.iter().sum();
    assert!((water - 12.0).abs() < 1e-9, "no water is lost: {water} mm");
}

#[test]
fn forced_eruption_wetness() {
    let site = Site::flat(Biome::Grassland);
    let t = HazardTables { volcanoes: vec![VolcanoRow { vei: 4.5, dist_km: 40.0, vent: 0, rate: 1e6 }], ..no_tables() };
    let d = dice(2);
    let base = day_of(hour(15.0, 60.0));
    let first = step(&mut new_state(), &site, &t, &base, &MonthClimate::default(), 0, &d);
    let er: Vec<&HazardEvent> = first.iter().filter(|e| e.data.code() == "eruption").collect();
    assert_eq!(er.len(), 1);
    let h = (er[0].minute / 60) as usize;
    let wet_of = |hours: &[HazardHour]| {
        let ev = step(&mut new_state(), &site, &t, hours, &MonthClimate::default(), 0, &d);
        ev.iter().find_map(|e| if let HazardKind::Eruption { wet, .. } = e.data { Some(wet) } else { None }).unwrap()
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
    let signs = first.iter().filter(|e| e.data.code() == "volcano_signs").count();
    assert!(signs > 30, "{signs}");
    let legacy = step_day(&mut new_state(), &site, &t, &base, &MonthClimate::default(), 0, 1440, 1.0, &d, &HazardParams::legacy());
    assert_eq!(legacy.iter().filter(|e| e.data.code() == "volcano_signs").count(), 1);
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
    let t = HazardTables { volcanoes: vec![VolcanoRow { vei: 4.5, dist_km: 40.0, vent: 0, rate: 1e6 }], ..no_tables() };
    let d = dice(5);
    let mut wet_last = day_of(hour(15.0, 60.0));
    wet_last[23].rain_mm = 3.0;
    let ev = step_day(&mut new_state(), &site, &t, &wet_last, &MonthClimate::default(), 0, 1465, 1.0, &d, &HazardParams::default());
    let er = ev.iter().find_map(|e| if let HazardKind::Eruption { wet, .. } = e.data { Some((e.minute, wet)) } else { None }).unwrap();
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
    let wild = HazardHour { gust_ms: 60.0, wind_ms: 30.0, rain_mm: 30.0, ..hour(15.0, 95.0) };
    for day in 0..2 {
        evs.extend(step(&mut st, &s, &t, &day_of(wild.clone()), &MonthClimate::default(), day, &d));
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
    step(&mut st, &s, &t, &day_of(HazardHour { rain_mm: 10.0, ..hour(15.0, 95.0) }), &MonthClimate::default(), 0, &d);
    let prev = st.in3[1] + st.in3[2];
    let hours: Vec<HazardHour> = (0..24).map(|i| HazardHour { rain_mm: if i == 5 { 200.0 } else { 3.0 }, ..hour(15.0, 95.0) }).collect();
    let evs = step(&mut st, &s, &t, &hours, &MonthClimate::default(), 1, &d);
    let f = evs.iter().find(|e| e.data.code() == "flood").expect("flood");
    let HazardKind::Flood { depth_m, rise_m_h, fast, .. } = f.data else { panic!() };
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
    let hours: Vec<HazardHour> = (0..24).map(|i| HazardHour { rain_mm: if i < 2 { 150.0 } else { 0.0 }, ..hour(15.0, 95.0) }).collect();
    let depth = |p: HazardParams| {
        let mut st = new_state();
        let ev = step_day(&mut st, &s, &t, &hours, &MonthClimate::default(), 0, 1440, 1.0, &dice(1), &p);
        ev.iter().find_map(|e| if let HazardKind::Flood { rise_m_h, .. } = e.data { Some(rise_m_h) } else { None }).unwrap_or(0.0)
    };
    let raw = depth(HazardParams::default());
    let routed = depth(HazardParams { routing_lag_h: Some(12.0), ..HazardParams::default() });
    assert!(raw > 0.0 && routed < raw, "{raw} {routed}");
}

#[test]
fn drought_onset_and_end() {
    let s = Site::flat(Biome::Grassland);
    let t = no_tables();
    let mut st = new_state();
    let d = dice(1);
    let hours = day_of(hour(20.0, 50.0));
    let a = step(&mut st, &s, &t, &hours, &MonthClimate { precip_mm: 20.0, norm_precip_mm: 80.0, spi3: -1.5 }, 0, &d);
    let dr = a.iter().find(|e| e.data.code() == "drought").unwrap();
    assert!(matches!(dr.data, HazardKind::Drought { loss, .. } if loss > 0.0));
    let b = step(&mut st, &s, &t, &hours, &MonthClimate { precip_mm: 20.0, norm_precip_mm: 80.0, spi3: -1.5 }, 1, &d);
    assert!(b.iter().all(|e| e.data.code() != "drought"));
    let c = step(&mut st, &s, &t, &hours, &MonthClimate { precip_mm: 80.0, norm_precip_mm: 80.0, spi3: 0.0 }, 30, &d);
    assert!(c.iter().any(|e| e.data.code() == "drought_end"));
}

#[test]
fn quakes_aftershocks_and_tsunami() {
    let mut site = Site::flat(Biome::Grassland);
    site.coast_km = Some(1.0);
    site.elev_m = 2.0;
    let t = HazardTables { quakes: vec![QuakeRow { mw: 9.0, dist_km: 100.0, kind: BoundaryKind::Subduction, sea: true, rate: 1e6 }], ..no_tables() };
    let mut st = new_state();
    let d = dice(8);
    let evs = step(&mut st, &site, &t, &day_of(hour(15.0, 60.0)), &MonthClimate::default(), 0, &d);
    let main = evs.iter().find(|e| matches!(e.data, HazardKind::Quake { main: true, .. })).unwrap();
    let ts = evs.iter().find(|e| e.data.code() == "tsunami").unwrap();
    assert!(ts.minute > main.minute);
    assert!(evs.iter().any(|e| matches!(e.data, HazardKind::Quake { main: false, .. })));
    for e in &evs {
        if let HazardKind::Quake { main: false, mw, .. } = e.data {
            assert!(mw <= 9.0 - 1.2 + 1e-9);
        }
    }
    assert!(!st.mains.is_empty());
    // decay: far fewer aftershocks a month later with no new main shock
    let quiet = no_tables();
    let mut n = Vec::new();
    for day in [1, 2, 30, 31] {
        let e = step(&mut st, &site, &quiet, &day_of(hour(15.0, 60.0)), &MonthClimate::default(), day, &d);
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
        assert!(((s.t_mean_c - s.t_cold_c) - (cell.t_mean_c - cold)).abs() < 0.011, "{} at mean {}, cell {cold} at {}", s.t_cold_c, s.t_mean_c, cell.t_mean_c);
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
                (p.nearest(la, lo) == c as u32 && q.land && (q.t_mean_c - mean).abs() >= 0.5).then_some((c as u32, la, lo))
            })
        })
        .expect("a land point with another mean than its cell");
    let off = site_of(&p, off_lat, off_lon).unwrap();
    assert_eq!(off.cell, off_cell);
    let off_mean = p.cell(off_cell).unwrap().t_mean_c;
    assert!((off.t_mean_c - off_mean).abs() >= 0.5, "{} against the cell's {off_mean}", off.t_mean_c);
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
        places.push(PlaceInfo { id: home, indoor: true, home: Some(home), ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber });
        hearths.push(Hearth { home, place: home });
        for k in 0..3u64 {
            let id = PersonId(h * 10 + k);
            people.push(PersonInfo { id, place: Some(if k == 2 { PlaceId(1) } else { home }), home: Some(home), height_m: 1.7, mass_kg: 70.0, alive: true, in_scene: false });
        }
    }
    places.push(PlaceInfo { id: PlaceId(1), indoor: false, home: None, ground_burns: true, class: BuildingClass::Timber, roof: RoofClass::Timber });
    (places, people, hearths)
}

#[test]
fn ledger_storm_collapse_and_idempotence() {
    let site = Site::flat(Biome::TemperateForest);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(3);
    let params = HazardParams::default();
    let w = FixedWeather(HazardHour { gust_ms: 75.0, wind_ms: 40.0, ..hour(15.0, 80.0) }, MonthClimate::default());
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &hearths, dice: &d, params: &params };
    let mut l = HazardLedger::new();
    let fx = daily(&mut l, &ctx, 10);
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::PlaceDamaged { damage, .. } if damage.level == 4)));
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::Displaced { .. })));
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::Wound { .. } | WorldEffect::Death { .. })));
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
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &hearths, dice: &d, params: &params };
    let mut l = HazardLedger::new();
    daily(&mut l, &ctx, 0);
    let fx = daily(&mut l, &ctx, 1000);
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::Gap { from: 1, to: 634 })));
    assert_eq!(l.state.day, Some(1000));
    assert!(l.events.iter().all(|e| e.day >= 970));
}

/// Snow of a day nobody stepped is unseen snow again.
#[test]
fn a_missed_day_takes_the_bound_of_unseen_snow_away() {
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
    for (missing, to, want) in [(-1, 2, Some(0.0)), (1, 2, Some(120.0)), (2, 2, None), (-1, 1000, Some(120.0))] {
        let w = Skips(missing);
        let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &hearths, dice: &d, params: &params };
        let mut l = HazardLedger::new();
        daily(&mut l, &ctx, 0);
        l.state.snow_unseen_mm = Some(0.0);
        daily(&mut l, &ctx, to);
        assert_eq!((l.state.day, l.state.snow_unseen_mm), (Some(to), want), "no rows on day {missing}, up to day {to}");
    }
}

#[test]
fn drought_prices() {
    assert!((drought_price_factor(0.0, -0.3) - 1.0).abs() < 1e-12);
    assert!(drought_price_factor(0.3, -0.3) > 1.0);
    assert!(drought_price_factor(2.0, -0.3) == drought_price_factor(0.95, -0.3));
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(3);
    let params = HazardParams::default();
    let dry = FixedWeather(hour(25.0, 30.0), MonthClimate { precip_mm: 10.0, norm_precip_mm: 80.0, spi3: -2.0 });
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &dry, day_min: 1440, settle_km: 1.0, tech: TechTier::Modern, places: &places, people: &people, hearths: &hearths, dice: &d, params: &params };
    let mut l = HazardLedger::new();
    daily(&mut l, &ctx, 0);
    assert!(price_factor(&l, Good::Grain) > 1.0);
    let wet = FixedWeather(hour(25.0, 30.0), MonthClimate { precip_mm: 80.0, norm_precip_mm: 80.0, spi3: 0.5 });
    let ctx = SettlementCtx { weather: &wet, ..ctx };
    daily(&mut l, &ctx, 1);
    assert_eq!(price_factor(&l, Good::Grain), 1.0);
}

#[test]
fn scene_resolve_then_daily_skips() {
    let mut site = Site::flat(Biome::Grassland);
    site.coast_km = Some(1.0);
    site.elev_m = 1.0;
    let t = HazardTables { quakes: vec![QuakeRow { mw: 9.2, dist_km: 60.0, kind: BoundaryKind::Subduction, sea: true, rate: 1e6 }], ..no_tables() };
    let (places, people, hearths) = town();
    let d = dice(6);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let mut ppl = people.clone();
    ppl[0].in_scene = true;
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Modern, places: &places, people: &ppl, hearths: &hearths, dice: &d, params: &params };
    // step the day without applying: run step_day directly into the ledger
    let mut l = HazardLedger::new();
    let evs = step_day(&mut l.state, &site, &t, &w.hours(0), &w.month(0), 0, 1440, 1.0, &d, &params);
    l.events = evs;
    let mut actors = vec![SceneActor { person: ppl[0].id, place: ppl[0].place, height_m: 1.7, mass_kg: 70.0, alive: true, threat: 0.0 }];
    let fx = scene_resolve(&mut l, &ctx, (0, 1440 * 2), &mut actors);
    assert!(!fx.is_empty());
    assert!(actors[0].threat > 0.0);
    let again = scene_resolve(&mut l, &ctx, (0, 1440 * 2), &mut actors);
    assert!(again.is_empty());
    let cues = scene_cues(&l, (0, 1440), &PlaceView { place: ppl[0].place, indoor: true, window: false }, &OutsideWeather { thunder: false, wind_ms: 2.0, wind_from_deg: 0.0, daylight: true });
    assert!(cues.iter().any(|c| c.cue == CueKind::Quake && c.channel == we_contracts::scales::Channel::Vibration));
    assert!(cues.iter().any(|c| c.cue == CueKind::Tsunami));
    let world = daily(&mut l, &ctx, 0);
    for e in world {
        match e {
            WorldEffect::Wound { person, .. } | WorldEffect::Death { person, .. } => assert_ne!(person, ppl[0].id),
            _ => {}
        }
    }
}

#[test]
fn house_fires_come_through_daily() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(11);
    let params = HazardParams::default();
    let w = FixedWeather(hour(0.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &hearths, dice: &d, params: &params };
    let mut l = HazardLedger::new();
    let mut fires = 0;
    for day in 0..400 {
        fires += daily(&mut l, &ctx, day).iter().filter(|e| matches!(e, WorldEffect::PlaceBurning { .. })).count();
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
    let burning: BTreeSet<PlaceId> = fx.iter().filter_map(|e| match e {
        WorldEffect::PlaceBurning { event, place, .. } if event.starts_with("house_fire.") => Some(*place),
        _ => None,
    }).collect();
    assert_eq!(burning.len(), hearths.len(), "{fx:?}");
    // A house fire burns out: it burns while its event lasts (it used to count as burning for
    // `ledger_days`, and a scene there lit it again).
    let (pl, b) = fx.iter().filter_map(|e| match e {
        WorldEffect::PlaceBurning { place, burning, .. } => Some((*place, *burning)),
        _ => None,
    }).min_by_key(|(_, b)| b.until).expect("a burning place");
    let until = b.until;
    assert!(b.burning_at(until) && !b.burning_at(until + 1));
    assert!(until < 501 * 1440, "a house fire lasts its hour");
    // Review fix (stubs:S7, spec-body-env:SPEC5-02): the burnt-out row is dropped by the end of
    // its day, so no reader takes it for a fire, and the place can catch fire again (s10 3.10 has
    // no no-relight rule; the row used to stay for `ledger_days` and block any new fire there).
    assert!(!l.burning.contains_key(&pl), "a fire that ended on day 500 is dropped");
    assert!(l.burning.values().all(|b| b.burning_at(501 * 1440)), "only fires burning past midnight stay");
    daily(&mut l, &ctx, 501);
    l.events.extend(house_fires(502, &hearths, 1.0, 1440, &d));
    let fx = daily(&mut l, &ctx, 502);
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::PlaceBurning { event, place, .. } if *place == pl && event.starts_with("house_fire.d502"))), "a burnt-out house catches fire again: {fx:?}");
}

/// Review fix (s10 3.10): a catch-up applies the events of every stepped day, not only the last
/// `ledger_days`.
#[test]
fn catch_up_applies_every_stepped_day() {
    let site = Site::flat(Biome::TemperateForest);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(3);
    let params = HazardParams::default();
    let w = FixedWeather(HazardHour { gust_ms: 75.0, wind_ms: 40.0, ..hour(15.0, 80.0) }, MonthClimate::default());
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &hearths, dice: &d, params: &params };
    let mut l = HazardLedger::new();
    daily(&mut l, &ctx, 0);
    let fx = daily(&mut l, &ctx, 100);
    let generated: BTreeSet<String> = fx.iter().filter_map(|e| match e {
        WorldEffect::Event { event } => Some(event.id.clone()),
        _ => None,
    }).collect();
    let early: Vec<&String> = generated.iter().filter(|id| fx.iter().any(|e| matches!(e, WorldEffect::Event { event } if &event.id == *id && event.day < 70))).collect();
    assert!(!early.is_empty());
    // each early event that has consequences shows them: at least one non-Event effect names an early day's event
    let early_days: BTreeSet<i64> = fx.iter().filter_map(|e| match e {
        WorldEffect::Event { event } if event.day < 70 => Some(event.day),
        _ => None,
    }).collect();
    assert!(early_days.contains(&1));
    let applied_early = fx.iter().filter(|e| !matches!(e, WorldEffect::Event { .. } | WorldEffect::Gap { .. })).any(|e| {
        let s = serde_json::to_string(e).unwrap();
        early.iter().any(|id| s.contains(&format!("\"{id}\"")))
    });
    assert!(applied_early, "no consequence from days < 70 was applied");
    assert!(l.events.iter().all(|e| e.day >= 70));
}

#[test]
fn distant_fire_cues() {
    let mut l = HazardLedger::new();
    l.state.fires.push(Wildfire { id: "wf1".into(), day0: 0, dist_km: 5.0, bearing_deg: 90.0, fuel: Fuel::Grass, head_m: 5000.0, area_ha: 500.0, ros_m_s: 1.0, front_m: 2000.0, seen: true, at: false, out: false });
    let out = OutsideWeather { thunder: false, wind_ms: 5.0, wind_from_deg: 90.0, daylight: false };
    let c = scene_cues(&l, (0, 60), &PlaceView { place: None, indoor: false, window: false }, &out);
    assert!(c.iter().any(|c| c.cue == CueKind::GlowFar));
    assert!(c.iter().any(|c| c.cue == CueKind::SmokeSmell));
    let upwind = OutsideWeather { wind_from_deg: 270.0, ..out };
    let c = scene_cues(&l, (0, 60), &PlaceView { place: None, indoor: true, window: false }, &upwind);
    assert!(c.is_empty());
    // a fire whose smoke is still below the horizon shows neither smoke nor glow
    l.state.fires[0].seen = false;
    let c = scene_cues(&l, (0, 60), &PlaceView { place: None, indoor: false, window: false }, &upwind);
    assert!(c.is_empty(), "{c:?}");
}

/// NEW:wildfire-rate (DECISIONS 65): a temperate forest with 30 thunder days of two rainy thunder hours a year
/// (about 3 ground flashes per km2) has a few spreading lightning fires a year inside the smoke horizon of a
/// town, and the town is told of each at most once. The flame probability alone lit eight in every
/// thunder hour, 480 a year.
#[test]
fn lightning_fires_of_a_temperate_year_are_few() {
    const YEARS: i64 = 20;
    let site = Site::flat(Biome::TemperateForest);
    let t = no_tables();
    let d = dice(12);
    let mut st = new_state();
    let (mut told, mut thunder) = (Vec::new(), 0);
    for day in 0..365 * YEARS {
        let n = day % 365;
        let (winter, storm) = (!(90..335).contains(&n), (120..270).contains(&n) && n % 5 == 0);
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
                HazardHour { wind_ms: 3.0, wind_dir_deg: (day * 97 % 360) as f64, rain_mm: if wet { 2.0 } else { 0.0 }, snow_mm: if winter { 0.05 } else { 0.0 }, thunder: storm && (h == 15 || h == 16), ..hour(temp, rh) }
            })
            .collect();
        for e in step(&mut st, &site, &t, &hours, &MonthClimate::default(), day, &d) {
            match e.data {
                HazardKind::Wildfire { fire, .. } => told.push(fire),
                HazardKind::Thunder { hours, .. } => {
                    assert_eq!((hours, e.minute, e.dur_min), (2, 15 * 60, 120), "the storm lasts its own hours");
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
    assert_eq!(told.iter().collect::<BTreeSet<_>>().len(), told.len(), "each fire is told once");
}

/// NEW:wildfire-rate: a far fire is told at the hour its smoke first rises above the horizon of the town, not when
/// the flash lights it, and never again; one that rain puts out before is never told.
#[test]
fn a_far_fire_is_told_when_its_smoke_is_seen() {
    let site = Site::flat(Biome::TemperateForest);
    let (t, d) = (no_tables(), dice(1));
    let dry = HazardHour { wind_ms: 3.0, ..hour(25.0, 40.0) };
    let run = |days: &[HazardHour]| {
        let mut st = new_state();
        for day in 0..10 {
            step(&mut st, &site, &t, &day_of(dry.clone()), &MonthClimate::default(), day, &d);
        }
        st.fires.push(Wildfire { id: "wf1".into(), day0: 10, dist_km: 40.0, bearing_deg: 180.0, fuel: Fuel::Litter, head_m: 0.0, area_ha: 0.0, ros_m_s: 0.0, front_m: 0.0, seen: false, at: false, out: false });
        let told: Vec<i64> = (10..).zip(days).flat_map(|(day, h)| step(&mut st, &site, &t, &day_of(h.clone()), &MonthClimate::default(), day, &d)).filter(|e| e.data.code() == "wildfire").map(|e| e.start).collect();
        (told, st)
    };
    let (told, st) = run(&[dry.clone(), dry.clone(), dry.clone(), dry.clone()]);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0] > 10 * 1440 + 360, "a fire just lit is too small to see: {told:?}");
    assert!(st.fires[0].seen);
    let rain = HazardHour { rain_mm: 3.0, wind_ms: 3.0, ..hour(12.0, 95.0) };
    let (told, st) = run(&[rain.clone(), rain.clone(), rain]);
    assert!(told.is_empty() && st.fires.is_empty(), "{told:?}");
}

#[test]
fn horizon_on_earth() {
    assert!((horizon_km(6371.0, 1000.0) - 112.88).abs() < 0.05);
}

/// Review fix (s10 3.1.3): arc volcanoes stand on the land side of a subduction / island-arc boundary.
#[test]
fn arc_cells_are_land_cells() {
    use we_planet::Boundary;
    assert!(is_arc_cell(Boundary::Subduction, false));
    assert!(!is_arc_cell(Boundary::Subduction, true));
    assert!(is_arc_cell(Boundary::IslandArc, false));
    assert!(!is_arc_cell(Boundary::IslandArc, true));
    assert!(!is_arc_cell(Boundary::Collision, false));
    assert!(!is_arc_cell(Boundary::Transform, false));
}


fn ev_at(id: &str, day: i64, minute: i64, dur_min: i64, data: HazardKind) -> HazardEvent {
    HazardEvent { id: id.into(), day, minute, dur_min, near: true, start: day * 1440 + minute, data }
}

/// Review fix (stubs:S7, s10 9.4 calibration): the roof-strike roll of each thunder hour covers
/// the disc passed as `settle_km`, so a strike lands on a given modelled building only with
/// probability min(ROOF_COLLECT_KM2 / disc, 1 / buildings); a disc no larger than the buildings'
/// collection areas together puts every strike on one of them.
#[test]
fn lightning_roof_strike_scales_with_modelled_buildings() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, _) = town();
    let d = dice(21);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let days = 600i64;
    let run = |settle_km: f64| {
        let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km, tech: TechTier::Iron, places: &places, people: &people, hearths: &[], dice: &d, params: &params };
        let mut l = HazardLedger::new();
        let mut hits = 0usize;
        for day in 0..days {
            l.events.push(ev_at(&format!("lightning_fire.d{day}.h12"), day, 750, 60, HazardKind::LightningFire { roll: 0.5 }));
            hits += daily(&mut l, &ctx, day).iter().filter(|e| matches!(e, WorldEffect::PlaceBurning { event, .. } if event.starts_with("lightning_fire."))).count();
        }
        hits
    };
    // 1 km disc, 40 modelled houses: 600 * 40 * ROOF_COLLECT_KM2 / pi ~ 3.6 expected hits (the
    // old pick put all 600 strikes on the 40 houses, held down only by the no-relight rule).
    let expect = days as f64 * 40.0 * ROOF_COLLECT_KM2 / core::f64::consts::PI;
    let wide = run(1.0);
    assert!((wide as f64) < 4.0 * expect + 4.0, "{wide} hits, ~{expect} expected");
    // A disc smaller than the 40 houses' collection area: every strike hits a modelled house,
    // and a house that burnt out days before can burn again.
    assert_eq!(run(0.01), days as usize);
}

/// Review fix (spec-body-env:SPEC5-02): a ledger row whose fire ended before an event or a scene
/// window is not a burning place for the wildfire impact, the harm roll or the cues.
#[test]
fn burnt_out_row_is_not_burning() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, hearths) = town();
    let d = dice(5);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &hearths, dice: &d, params: &params };
    let home = PlaceId(1000);
    let front = HazardKind::WildfireReach { fire: "wf1".into(), fuel: Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 90.0, bldg_p: 0.0 };
    let row = |until: i64| BurningPlace { fuel: Fuel::Timber, area_m2: None, moisture_pct: 10.0, day: 5, until };
    let reach_start = 5 * 1440 + 600;
    let run = |until: i64| {
        let mut l = HazardLedger::new();
        l.state.day = Some(4);
        l.burning.insert(home, row(until));
        l.events.push(ev_at("wildfire_reach.d5.wf1", 5, 600, 1440, front.clone()));
        let cues = scene_cues(&l, (reach_start, reach_start + 60), &PlaceView { place: Some(home), indoor: true, window: false }, &OutsideWeather { thunder: false, wind_ms: 2.0, wind_from_deg: 0.0, daylight: true });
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
    assert!(cues.iter().any(|c| c.cue == CueKind::SmokeSmell), "{cues:?}");
    // Still burning at 10:00: the house burns on (level 4, residents flee) and its own fire hides the cue.
    let (fx, cues) = run(reach_start + 120);
    assert_eq!(hit_home(&fx), (true, true), "{fx:?}");
    assert!(!cues.iter().any(|c| c.cue == CueKind::SmokeSmell), "{cues:?}");
}

/// Review fix (spec-body-env:SPEC5-04): the threat of an outdoor slide is the same tunable
/// burial death share as its harm roll (s10 3.10).
#[test]
fn burial_death_param_drives_harm_and_threat() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(8);
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let field = PlaceId(1);
    let places = [PlaceInfo { id: field, indoor: false, home: None, ground_burns: true, class: BuildingClass::Timber, roof: RoofClass::Timber }];
    let slide = ev_at("landslide.d3.all", 3, 600, 10, HazardKind::Landslide { n: 1, roll: 0.5 });
    let run = |burial_death: f64| {
        let params = HazardParams { burial_death, ..HazardParams::default() };
        let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &[], hearths: &[], dice: &d, params: &params };
        let mut l = HazardLedger::new();
        l.events.push(slide.clone());
        let mut actors = vec![SceneActor { person: PersonId(7), place: Some(field), height_m: 1.7, mass_kg: 70.0, alive: true, threat: 0.0 }];
        let fx = scene_resolve(&mut l, &ctx, (3 * 1440, 4 * 1440), &mut actors);
        (fx[0].outcome.clone(), actors[0].threat, expected_lethality(&slide, false, false, 0.0, 1.7, &params))
    };
    let (o, threat, e) = run(1.0);
    assert_eq!(o, HarmOutcome::Death(DeathCause::Buried));
    assert_eq!((threat, e), (1.0, 1.0));
    let (o, threat, e) = run(0.0);
    assert!(matches!(o, HarmOutcome::Wounds(_)), "{o:?}");
    assert_eq!((threat, e), (0.0, 0.0));
    assert_eq!(run(crate::physics::BURIAL_DEATH).2, crate::physics::BURIAL_DEATH);
}

/// Places of one building class: `n` single-room buildings.
fn buildings(n: u64, class: BuildingClass, roof: RoofClass) -> Vec<PlaceInfo> {
    (0..n).map(|i| PlaceInfo { id: PlaceId(2000 + i), indoor: true, home: Some(PlaceId(2000 + i)), ground_burns: false, class, roof }).collect()
}

/// Buildings of `places` an injected event collapses (level-4 damage) or sets burning.
fn hit_by(places: &[PlaceInfo], ev: &HazardEvent) -> (usize, usize) {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(17);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places, people: &[], hearths: &[], dice: &d, params: &params };
    let mut l = HazardLedger::new();
    l.events.push(ev.clone());
    let fx = daily(&mut l, &ctx, ev.day);
    let mine = |e: &str| e == ev.id;
    let collapsed = fx.iter().filter(|e| matches!(e, WorldEffect::PlaceDamaged { event, damage, .. } if mine(event) && damage.level == 4)).count();
    let burning = fx.iter().filter(|e| matches!(e, WorldEffect::PlaceBurning { event, .. } if mine(event))).count();
    (collapsed, burning)
}

/// Review fix (spec-body-env:SPEC5-05, s10 9.8): the building class of a place decides its quake,
/// wind and ember behaviour, its roof class the ash collapse; light timber keeps the event's
/// own (timber) share.
#[test]
fn building_classes_meet_hazards_differently() {
    use we_environ::dwelling::{RoofMat, WallMat};
    let n = 400;
    let timber = buildings(n, BuildingClass::Timber, RoofClass::Timber);
    let classes = [BuildingClass::Timber, BuildingClass::Earthen, BuildingClass::Masonry, BuildingClass::Concrete];
    let of = |class: BuildingClass, ev: &HazardEvent| hit_by(&buildings(n, class, RoofClass::Timber), ev);
    // the count of a class against its expected share (4 sigma)
    let near = |what: &str, got: usize, share: f64| {
        let e = share * n as f64;
        assert!((got as f64 - e).abs() < 4.0 * e.sqrt() + 2.0, "{what}: {got} of {n} at share {share}");
    };
    let collapse_share = crate::physics::quake::collapse_share;
    let mmi = 8.5;
    let share = round_to(collapse_share(mmi), 4);
    let quake = ev_at("quake.d3.0", 3, 600, 1, HazardKind::Quake { mw: 6.5, dist_km: 20.0, mmi, collapse: share, main: true, level: 2 });
    let [t_q, e_q, m_q, c_q] = classes.map(|c| of(c, &quake).0);
    assert!(e_q > m_q && m_q > t_q && t_q > c_q, "quake collapses: earthen {e_q}, masonry {m_q}, timber {t_q}, concrete {c_q}");
    // light timber has the event's share, the others shift the intensity (+2, +1, -1)
    near("quake timber", t_q, share);
    near("quake earthen", e_q, collapse_share(mmi + 2.0));
    near("quake masonry", m_q, collapse_share(mmi + 1.0));
    near("quake concrete", c_q, collapse_share(mmi - 1.0));
    // a gust at the timber median (132 mph): earth walls mostly fail, masonry and concrete mostly stand
    let gust_ms = 132.0 * MPH;
    let storm = ev_at("storm.d3.0", 3, 600, 60, HazardKind::Storm { gust_ms, level: 3, trees: 0.0, cover: 0.0 });
    let [t_s, e_s, m_s, c_s] = classes.map(|c| of(c, &storm).0);
    assert!(e_s > t_s && t_s > n as usize / 4 && m_s < t_s / 4 && m_s > c_s, "storm at the timber median: earthen {e_s}, timber {t_s}, masonry {m_s}, concrete {c_s}");
    near("storm timber", t_s, 0.5);
    near("storm earthen", e_s, wind_fragility(gust_ms, 110.0 * MPH, 0.1));
    near("storm masonry", m_s, wind_fragility(gust_ms, 152.0 * MPH, 0.1));
    near("storm concrete", c_s, wind_fragility(gust_ms, 200.0 * MPH, 0.1));
    let ash = ev_at("eruption.d3.0", 3, 600, 60, HazardKind::Eruption { vei: 5.0, dist_km: 30.0, wet: false, ash_m: 0.2, collapse: round_to(crate::physics::volcano::ash_collapse_share(0.2, 9.80665, false, RoofClass::Timber), 4), pyro: false, death: 0.0 });
    let (t_a, _) = of(BuildingClass::Timber, &ash);
    let (s_a, _) = hit_by(&buildings(n, BuildingClass::Timber, RoofClass::Sap), &ash);
    assert!(s_a > 4 * t_a.max(1), "ash 0.2 m: sheet roofs {s_a}, timber roofs {t_a}");
    let bldg_p = 0.8;
    let front = ev_at("wildfire_reach.d3.wf1", 3, 600, 1440, HazardKind::WildfireReach { fire: "wf1".into(), fuel: Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 90.0, bldg_p });
    let [t_f, e_f, m_f, c_f] = classes.map(|c| of(c, &front).1);
    // same places and dice, same factor: earth and masonry walls catch in exactly the same houses
    assert_eq!(e_f, m_f);
    assert!(t_f > e_f && m_f > c_f && c_f > 0, "embers: timber {t_f}, earthen {e_f}, masonry {m_f}, concrete {c_f}");
    near("embers timber", t_f, bldg_p);
    near("embers earthen", e_f, bldg_p * 0.5);
    near("embers concrete", c_f, bldg_p * 0.2);
    // wall and roof materials map onto the classes
    for (wall, class) in [
        (WallMat::Log, BuildingClass::Timber),
        (WallMat::Wattle, BuildingClass::Timber),
        (WallMat::Adobe, BuildingClass::Earthen),
        (WallMat::Turf, BuildingClass::Earthen),
        (WallMat::Stone, BuildingClass::Masonry),
        (WallMat::Brick, BuildingClass::Masonry),
        (WallMat::Concrete, BuildingClass::Concrete),
    ] {
        assert_eq!(BuildingClass::of_wall(wall), class, "{wall:?}");
    }
    for (roof, class) in [
        (RoofMat::Metal, RoofClass::Sap),
        (RoofMat::Concrete, RoofClass::RcOld),
        (RoofMat::Thatch, RoofClass::Timber),
        (RoofMat::Bark, RoofClass::Timber),
        (RoofMat::Shingles, RoofClass::Timber),
        (RoofMat::Tiles, RoofClass::Timber),
        (RoofMat::Turf, RoofClass::Timber),
        (RoofMat::Earth, RoofClass::Timber),
    ] {
        assert_eq!(roof_class_of(roof), class, "{roof:?}");
    }
    // a place without its class, roof or ground is rejected, not read as light timber on bare ground
    let full = serde_json::to_value(timber[0]).unwrap();
    assert_eq!(serde_json::from_value::<PlaceInfo>(full.clone()).unwrap(), timber[0]);
    for key in ["class", "roof", "ground_burns"] {
        let mut v = full.clone();
        assert!(v.as_object_mut().unwrap().remove(key).is_some(), "{key} is written");
        assert!(serde_json::from_value::<PlaceInfo>(v).is_err(), "a place without {key} must be rejected");
    }
}

/// Review fix (spec-mind-perc:F4): the daily pass reports the threat an event posed to each person
/// it caught and did not kill (the world's fear input): the collapse lethality in a collapsed
/// house, the home-fire death share in a burning one, nothing out of harm's way.
#[test]
fn daily_reports_the_threat_to_people_caught() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, _) = town();
    let d = dice(4);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &[], dice: &d, params: &params };
    let threats = |ev: HazardEvent| {
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let fx = daily(&mut l, &ctx, ev.day);
        let dead: BTreeSet<PersonId> = fx.iter().filter_map(|e| if let WorldEffect::Death { person, .. } = e { Some(*person) } else { None }).collect();
        let th: std::collections::BTreeMap<PersonId, f64> = fx.iter().filter_map(|e| if let WorldEffect::Threat { event, person, lethality } = e { (*event == ev.id).then_some((*person, *lethality)) } else { None }).collect();
        (th, dead)
    };
    let quake = ev_at("quake.d3.0", 3, 600, 1, HazardKind::Quake { mw: 7.5, dist_km: 5.0, mmi: 10.0, collapse: 1.0, main: true, level: 4 });
    let (th, dead) = threats(quake);
    for p in &people {
        let indoor = p.place != Some(PlaceId(1));
        match (indoor, dead.contains(&p.id)) {
            (_, true) => assert!(!th.contains_key(&p.id), "no threat for the dead {:?}", p.id),
            (true, false) => assert_eq!(th.get(&p.id), Some(&crate::physics::quake::COLLAPSE_LETHALITY), "{:?}", p.id),
            (false, false) => assert!(!th.contains_key(&p.id), "outdoors a quake brings no collapse threat {:?}", p.id),
        }
    }
    assert!(th.len() > 40, "{} threatened", th.len());
    let home = PlaceId(1000);
    let fire = ev_at("house_fire.d3.0", 3, 600, 60, HazardKind::HouseFire { place: home });
    let (th, _) = threats(fire);
    let at_home: BTreeSet<PersonId> = people.iter().filter(|p| p.place == Some(home)).map(|p| p.id).collect();
    assert_eq!(th.keys().copied().collect::<BTreeSet<_>>(), at_home);
    assert!(th.values().all(|x| *x == HOME_FIRE_DEATH_SHARE && *x > 0.0));
}

/// Review fix (spec-body-env:SPEC5-05, spec-mind-perc:F4): in a house that stands, the threat is the
/// collapse lethality times the collapse share of that house's own class (quake) or roof (ash), and
/// not the event's timber share. The daily pass and a scene agree on it.
#[test]
fn threat_reads_the_collapse_share_of_the_building() {
    use crate::physics::quake::{collapse_share, COLLAPSE_LETHALITY};
    use crate::physics::volcano::ash_collapse_share;
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(4);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    // Checks 60 houses of one class and roof, one resident each, against the threat `standing`
    // expected in a house that did not collapse.
    let check = |ev: &HazardEvent, class: BuildingClass, roof: RoofClass, standing: f64| {
        let places = buildings(60, class, roof);
        let people: Vec<PersonInfo> = places.iter().enumerate().map(|(i, p)| PersonInfo { id: PersonId(i as u64), place: Some(p.id), home: p.home, height_m: 1.7, mass_kg: 70.0, alive: true, in_scene: false }).collect();
        let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &[], dice: &d, params: &params };
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let fx = daily(&mut l, &ctx, ev.day);
        let collapsed: BTreeSet<PlaceId> = fx.iter().filter_map(|e| if let WorldEffect::PlaceDamaged { event, place, damage } = e { (*event == ev.id && damage.level == 4).then_some(*place) } else { None }).collect();
        assert!(collapsed.len() < places.len(), "{class:?} {roof:?}: no house stands");
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let mut actors: Vec<SceneActor> = people.iter().map(|p| SceneActor { person: p.id, place: p.place, height_m: p.height_m, mass_kg: p.mass_kg, alive: true, threat: 0.0 }).collect();
        scene_resolve(&mut l, &ctx, (ev.day * 1440, (ev.day + 1) * 1440), &mut actors);
        for (p, a) in people.iter().zip(&actors) {
            let down = p.place.is_some_and(|h| collapsed.contains(&h));
            let want = if down { COLLAPSE_LETHALITY } else { standing };
            assert_eq!(a.threat, want, "scene, {class:?} {roof:?} {:?}, collapsed {down}", p.id);
            let dead = fx.iter().any(|e| matches!(e, WorldEffect::Death { person, .. } if *person == p.id));
            assert!(down || !dead, "{class:?} {roof:?} {:?} died in a standing house", p.id);
            let got: Vec<f64> = fx.iter().filter_map(|e| if let WorldEffect::Threat { event, person, lethality } = e { (*event == ev.id && *person == p.id).then_some(*lethality) } else { None }).collect();
            assert_eq!(got, if dead { vec![] } else { vec![want] }, "daily, {class:?} {roof:?} {:?}, collapsed {down}", p.id);
        }
    };
    let mmi = 8.5;
    let collapse = round_to(collapse_share(mmi), 4);
    let quake = ev_at("quake.d3.0", 3, 600, 1, HazardKind::Quake { mw: 6.5, dist_km: 20.0, mmi, collapse, main: true, level: 2 });
    check(&quake, BuildingClass::Timber, RoofClass::Timber, COLLAPSE_LETHALITY * collapse);
    check(&quake, BuildingClass::Earthen, RoofClass::Timber, COLLAPSE_LETHALITY * round_to(collapse_share(mmi + 2.0), 4));
    check(&quake, BuildingClass::Masonry, RoofClass::Timber, COLLAPSE_LETHALITY * round_to(collapse_share(mmi + 1.0), 4));
    check(&quake, BuildingClass::Concrete, RoofClass::RcOld, COLLAPSE_LETHALITY * round_to(collapse_share(mmi - 1.0), 4));
    // ash: the roof class decides, on top of the event's own death share
    let (ash_m, death) = (0.2, 0.01);
    let ash_share = |roof: RoofClass| round_to(ash_collapse_share(ash_m, site.g_m_s2, false, roof), 4);
    let ash = ev_at("eruption.d3.0", 3, 600, 60, HazardKind::Eruption { vei: 5.0, dist_km: 30.0, wet: false, ash_m, collapse: ash_share(RoofClass::Timber), pyro: false, death });
    assert!(ash_share(RoofClass::Sap) > 4.0 * ash_share(RoofClass::Timber));
    check(&ash, BuildingClass::Timber, RoofClass::Timber, death + COLLAPSE_LETHALITY * ash_share(RoofClass::Timber));
    check(&ash, BuildingClass::Timber, RoofClass::Sap, death + COLLAPSE_LETHALITY * ash_share(RoofClass::Sap));
}

/// Review fix (spec-mind-perc:F4, s10 3.10): the threat of a flood (fast and slow), a tsunami, a
/// storm and thunder, indoors and outdoors: the daily pass reports it for every survivor and a scene
/// reads the same figure.
#[test]
fn threat_of_water_storm_and_thunder() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(4);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let (house, field) = (PlaceId(100), PlaceId(1));
    let places = [
        PlaceInfo { id: field, indoor: false, home: None, ground_burns: true, class: BuildingClass::Timber, roof: RoofClass::Timber },
        PlaceInfo { id: house, indoor: true, home: Some(house), ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber },
    ];
    // twenty people in the house and twenty in the field, half of each short (lightning reads the height)
    let people: Vec<PersonInfo> = (0..40u64)
        .map(|k| PersonInfo { id: PersonId(k), place: Some(if k % 2 == 0 { house } else { field }), home: Some(house), height_m: if k % 4 < 2 { 1.2 } else { 1.8 }, mass_kg: 60.0, alive: true, in_scene: false })
        .collect();
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &[], dice: &d, params: &params };
    // `indoor` and `outdoor` (by height) are the expected lethalities; 0 means no threat at all
    let check = |data: HazardKind, indoor: f64, outdoor: &dyn Fn(f64) -> f64| {
        let ev = ev_at(&format!("{}.d3.all", data.code()), 3, 600, 60, data);
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let fx = daily(&mut l, &ctx, ev.day);
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let mut actors: Vec<SceneActor> = people.iter().map(|p| SceneActor { person: p.id, place: p.place, height_m: p.height_m, mass_kg: p.mass_kg, alive: true, threat: 0.0 }).collect();
        scene_resolve(&mut l, &ctx, (ev.day * 1440, (ev.day + 1) * 1440), &mut actors);
        let mut survivors = [0, 0];
        for (p, a) in people.iter().zip(&actors) {
            let inside = p.place == Some(house);
            let want = if inside { indoor } else { outdoor(p.height_m) };
            assert_eq!(a.threat, want, "scene, {:?}, {:?}, inside {inside}", ev.data, p.id);
            let dead = fx.iter().any(|e| matches!(e, WorldEffect::Death { person, .. } if *person == p.id));
            let got: Vec<f64> = fx.iter().filter_map(|e| if let WorldEffect::Threat { event, person, lethality } = e { (*event == ev.id && *person == p.id).then_some(*lethality) } else { None }).collect();
            assert_eq!(got, if dead || want == 0.0 { vec![] } else { vec![want] }, "daily, {:?}, {:?}, inside {inside}, dead {dead}", ev.data, p.id);
            survivors[usize::from(inside)] += usize::from(!dead);
        }
        assert!(survivors.iter().all(|n| *n > 0), "{:?}: survivors outdoors and indoors {survivors:?}", ev.data);
    };
    // the same depth, rising fast and slowly
    let depth_m = 2.5;
    let (fast, slow) = (drown_share(depth_m, true), drown_share(depth_m, false));
    assert!(fast > 2.0 * slow && slow > 0.0, "fast {fast}, slow {slow}");
    check(HazardKind::Flood { depth_m, rise_m_h: 0.8, fast: true, onset: true, flow_ms: 1.0 }, fast, &|_| fast);
    check(HazardKind::Flood { depth_m, rise_m_h: 0.1, fast: false, onset: true, flow_ms: 1.0 }, slow, &|_| slow);
    check(HazardKind::Tsunami { wave_m: 3.0, death: 0.3, mw: 8.5 }, 0.3, &|_| 0.3);
    // falling trees reach only people outdoors; the gust is far below any wall collapse
    let (trees, cover) = (0.4, 0.5);
    check(HazardKind::Storm { gust_ms: 30.0, level: 1, trees, cover }, 0.0, &|_| trees * cover);
    // a strike reaches only people outdoors, the taller the likelier, and kills one in ten it hits
    let ng = 0.324;
    check(HazardKind::Thunder { hours: 6, ng }, 0.0, &|h| ng * strike_area_km2(h) * STRIKE_DEATH);
}

/// Places of the mixed graph: a house (hall, room and yard), the field, the market square and a
/// workshop nobody lives in.
const HALL: PlaceId = PlaceId(10);
const ROOM: PlaceId = PlaceId(11);
const YARD: PlaceId = PlaceId(12);
const FIELD: PlaceId = PlaceId(20);
const SQUARE: PlaceId = PlaceId(21);
const SHOP: PlaceId = PlaceId(30);

fn mixed_places() -> Vec<PlaceInfo> {
    vec![
        PlaceInfo { id: HALL, indoor: true, home: Some(HALL), ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber },
        PlaceInfo { id: ROOM, indoor: true, home: Some(HALL), ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber },
        PlaceInfo { id: YARD, indoor: false, home: Some(HALL), ground_burns: true, class: BuildingClass::Timber, roof: RoofClass::Timber },
        PlaceInfo { id: FIELD, indoor: false, home: None, ground_burns: true, class: BuildingClass::Timber, roof: RoofClass::Timber },
        PlaceInfo { id: SQUARE, indoor: false, home: None, ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber },
        PlaceInfo { id: SHOP, indoor: true, home: None, ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber },
    ]
}

fn person_at(id: u64, place: PlaceId, home: Option<PlaceId>) -> PersonInfo {
    PersonInfo { id: PersonId(id), place: Some(place), home, height_m: 1.7, mass_kg: 70.0, alive: true, in_scene: false }
}

/// One calm day (day 5) in which only the given event happens, over a prepared ledger.
fn day5(mut l: HazardLedger, places: &[PlaceInfo], people: &[PersonInfo], data: HazardKind) -> (Vec<WorldEffect>, HazardLedger) {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(5);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places, people, hearths: &[], dice: &d, params: &params };
    l.state.day = Some(4);
    l.events.push(ev_at("only.d5.x", 5, 600, 60, data));
    let fx = daily(&mut l, &ctx, 5);
    (fx, l)
}

fn front(bldg_p: f64) -> HazardKind {
    HazardKind::WildfireReach { fire: "wf1".into(), fuel: Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 90.0, bldg_p }
}

/// Every flight of the effects: who, and the home they lost by it.
fn flights(fx: &[WorldEffect]) -> Vec<(u64, Option<Displaced>)> {
    fx.iter().filter_map(|e| if let WorldEffect::Fled { person, displaced, .. } = e { Some((person.0, *displaced)) } else { None }).collect()
}

fn displaced_ids(fx: &[WorldEffect]) -> Vec<u64> {
    fx.iter().filter_map(|e| if let WorldEffect::Displaced { person, .. } = e { Some(person.0) } else { None }).collect()
}

fn harmed_ids(fx: &[WorldEffect]) -> BTreeSet<u64> {
    fx.iter().filter_map(|e| match e {
        WorldEffect::Wound { person, .. } | WorldEffect::Death { person, .. } => Some(person.0),
        _ => None,
    }).collect()
}

/// stubs:S12: a flight from a burning place that is not the home (field, own yard) keeps the home;
/// a homeless person flees too, with no invented home.
#[test]
fn flight_from_a_burning_field_keeps_the_home() {
    let people = [person_at(1, FIELD, Some(HALL)), person_at(2, FIELD, None), person_at(3, YARD, Some(HALL)), person_at(4, HALL, Some(HALL))];
    let (fx, l) = day5(HazardLedger::new(), &mixed_places(), &people, front(0.0));
    assert_eq!(flights(&fx), vec![(1, None), (2, None), (3, None)], "{fx:?}");
    assert!(l.fled.is_empty() && l.displaced.is_empty(), "{:?} {:?}", l.fled, l.displaced);
    assert!(displaced_ids(&fx).is_empty(), "{fx:?}");
}

/// A flight from the burning home, or from a room of it, still costs the home and is kept.
#[test]
fn flight_from_the_burning_home_displaces() {
    let people = [person_at(1, HALL, Some(HALL)), person_at(2, ROOM, Some(HALL)), person_at(3, SHOP, Some(HALL))];
    let (fx, l) = day5(HazardLedger::new(), &mixed_places(), &people, front(1.0));
    let lost = Displaced { day: 5, cause: HazardCause::Wildfire, home: Some(HALL) };
    assert_eq!(flights(&fx), vec![(1, Some(lost)), (2, Some(lost)), (3, None)], "{fx:?}");
    assert_eq!(l.fled, std::collections::BTreeMap::from([(PersonId(1), lost), (PersonId(2), lost)]));
    // the house burnt down, so its absent resident is displaced as well
    assert_eq!(displaced_ids(&fx), vec![1, 2, 3], "{fx:?}");
}

/// s10 3.10: a front burns the field and the yard, not the paved square; open ground burns with the
/// moisture of the front.
#[test]
fn wildfire_front_burns_open_ground_only() {
    use we_contracts::scales::PlaceKind;
    let (fx, _) = day5(HazardLedger::new(), &mixed_places(), &[person_at(1, SQUARE, Some(HALL))], front(0.0));
    let burning: Vec<(PlaceId, Fuel, f64)> = fx.iter().filter_map(|e| if let WorldEffect::PlaceBurning { place, burning, .. } = e { Some((*place, burning.fuel, burning.moisture_pct)) } else { None }).collect();
    assert_eq!(burning, vec![(YARD, Fuel::Grass, 5.0), (FIELD, Fuel::Grass, 5.0)]);
    let damaged: Vec<(PlaceId, u8)> = fx.iter().filter_map(|e| if let WorldEffect::PlaceDamaged { place, damage, .. } = e { Some((*place, damage.level)) } else { None }).collect();
    assert_eq!(damaged, vec![(YARD, 2), (FIELD, 2)]);
    assert!(flights(&fx).is_empty(), "nobody flees the square: {fx:?}");
    assert!([PlaceKind::Field, PlaceKind::Yard, PlaceKind::Forest].into_iter().all(ground_burns));
    assert!(![PlaceKind::Street, PlaceKind::Market, PlaceKind::Station, PlaceKind::Pier, PlaceKind::Water].into_iter().any(ground_burns));
}

/// Lightning and falling trees hit the person in the open and spare the one under a roof.
#[test]
fn thunder_and_storm_trees_hit_only_outdoors() {
    let people = [person_at(1, FIELD, Some(HALL)), person_at(2, HALL, Some(HALL)), person_at(3, SQUARE, None), person_at(4, SHOP, None)];
    let thunder = HazardKind::Thunder { hours: 3, ng: 1e6 };
    let trees = HazardKind::Storm { gust_ms: 20.0, level: 0, trees: 1.0, cover: 1.0 };
    for data in [thunder, trees] {
        let (fx, _) = day5(HazardLedger::new(), &mixed_places(), &people, data.clone());
        assert_eq!(harmed_ids(&fx), BTreeSet::from([1, 3]), "{data:?}: {fx:?}");
    }
}

/// space-place-graph#0: an event meets each person where he is when it starts, whatever place the settlement
/// has for him; it does not reach who is away. Thunder that struck nobody is not told, a strike is.
#[test]
fn an_event_meets_people_where_they_are_at_its_minute() {
    let people = [person_at(1, HALL, Some(HALL)), person_at(2, FIELD, Some(HALL)), person_at(3, FIELD, Some(HALL))];
    let site = Site::flat(Biome::Grassland);
    let (t, d, params) = (no_tables(), dice(5), HazardParams::default());
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let places = mixed_places();
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &people, hearths: &[], dice: &d, params: &params };
    let run = |minute: i64, data: HazardKind| {
        let mut l = HazardLedger::new();
        l.state.day = Some(4);
        l.events.push(ev_at("only.d5.x", 5, minute, 60, data));
        // The first is in the field from noon on, the second until noon; the third has gone.
        let stands = |p: &PersonInfo, at: AbsMinute| match (p.id.0, at < 5 * 1440 + 720) {
            (1, true) | (2, false) => PersonSpot::In(HALL),
            (3, _) => PersonSpot::Away,
            _ => PersonSpot::In(FIELD),
        };
        let fx = daily_at(&mut l, &ctx, 5, &stands);
        let met: Vec<u64> = l.applied["only.d5.x"].iter().map(|p| p.0).collect();
        assert_eq!(met, [1, 2], "who is away is not met");
        (harmed_ids(&fx), fx.iter().any(|e| matches!(e, WorldEffect::Rumour { .. })))
    };
    let trees = HazardKind::Storm { gust_ms: 20.0, level: 0, trees: 1.0, cover: 1.0 };
    let thunder = |ng: f64| HazardKind::Thunder { hours: 1, ng };
    for data in [trees, thunder(1e6)] {
        assert_eq!(run(600, data.clone()), (BTreeSet::from([2]), true), "{data:?}");
        assert_eq!(run(840, data.clone()), (BTreeSet::from([1]), true), "{data:?}");
    }
    assert_eq!(run(840, thunder(0.0)), (BTreeSet::new(), false), "thunder that struck nobody is weather");
}

/// A person away from a destroyed home loses it without being hurt by its collapse.
#[test]
fn absent_resident_of_a_destroyed_home_is_displaced_unhurt() {
    let (places, people, _) = town();
    let quake = HazardKind::Quake { mw: 7.0, dist_km: 10.0, mmi: 7.5, collapse: 1.0, main: true, level: 3 };
    let (fx, _) = day5(HazardLedger::new(), &places, &people, quake);
    let away: BTreeSet<u64> = people.iter().filter(|p| p.place != p.home).map(|p| p.id.0).collect();
    assert_eq!(away.len(), 40);
    let displaced: BTreeSet<u64> = displaced_ids(&fx).into_iter().collect();
    assert!(away.is_subset(&displaced), "{fx:?}");
    let harmed = harmed_ids(&fx);
    assert!(!harmed.is_empty(), "the collapse hurts people at home");
    assert!(harmed.is_disjoint(&away), "{harmed:?}");
}

/// Old light damage of the home place does not hide a room wrecked today; a wrecked yard is not a
/// wrecked home.
#[test]
fn wrecked_room_displaces_and_wrecked_yard_does_not() {
    let people = [person_at(1, SQUARE, Some(HALL))];
    let burning = |id: PlaceId| {
        let mut l = HazardLedger::new();
        l.damage.insert(HALL, PlaceDamage { level: 1, cause: HazardCause::Storm, day: 2 });
        l.burning.insert(id, BurningPlace { fuel: Fuel::Timber, area_m2: None, moisture_pct: 10.0, day: 5, until: 6 * 1440 });
        l
    };
    let (fx, _) = day5(burning(ROOM), &mixed_places(), &people, front(0.0));
    assert_eq!(displaced_ids(&fx), vec![1], "{fx:?}");
    // a slide buries the yard alone
    let yard: Vec<PlaceInfo> = mixed_places().into_iter().filter(|p| p.id == YARD).collect();
    let (fx, l) = day5(HazardLedger::new(), &yard, &people, HazardKind::Landslide { n: 1, roll: 0.5 });
    assert_eq!(damage_of(&l, YARD).map(|d| d.level), Some(4));
    assert!(displaced_ids(&fx).is_empty(), "{fx:?}");
}

/// Roof strikes choose among buildings: each workshop without a home is its own building, and
/// outdoor places are none.
#[test]
fn roof_strike_counts_homeless_buildings_one_by_one() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(21);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let shop2 = PlaceId(31);
    let places = [
        PlaceInfo { id: SHOP, indoor: true, home: None, ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber },
        PlaceInfo { id: shop2, indoor: true, home: None, ground_burns: false, class: BuildingClass::Timber, roof: RoofClass::Timber },
        PlaceInfo { id: FIELD, indoor: false, home: None, ground_burns: true, class: BuildingClass::Timber, roof: RoofClass::Timber },
    ];
    let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 0.01, tech: TechTier::Iron, places: &places, people: &[], hearths: &[], dice: &d, params: &params };
    let mut l = HazardLedger::new();
    let mut struck = Vec::new();
    for day in 0..200i64 {
        l.events.push(ev_at(&format!("lightning_fire.d{day}.h12"), day, 750, 60, HazardKind::LightningFire { roll: 0.5 }));
        struck.extend(daily(&mut l, &ctx, day).into_iter().filter_map(|e| if let WorldEffect::PlaceBurning { place, .. } = e { Some(place) } else { None }));
    }
    assert_eq!(struck.len(), 200, "every strike lands on a building");
    let first = struck.iter().filter(|p| **p == SHOP).count();
    assert!((60..=140).contains(&first), "{first} of 200 on the first of two equal buildings");
    assert!(struck.iter().all(|p| *p == SHOP || *p == shop2), "{struck:?}");
}
