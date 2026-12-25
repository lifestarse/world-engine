//! s10 section 8 items 11-21 plus ledger, scene and cue invariants.

use super::*;
use crate::physics::quake::BoundaryKind;
use crate::physics::sky::*;
use we_checks::{DiceScope, DiceSource};
use we_contracts::genesis::TechTier;
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_planet::Biome;
use std::collections::BTreeSet;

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
        places.push(PlaceInfo { id: home, indoor: true, home: Some(home), ground_burns: false });
        hearths.push(Hearth { home, place: home });
        for k in 0..3u64 {
            let id = PersonId(h * 10 + k);
            people.push(PersonInfo { id, place: Some(if k == 2 { PlaceId(1) } else { home }), home: Some(home), height_m: 1.7, mass_kg: 70.0, alive: true, in_scene: false });
        }
    }
    places.push(PlaceInfo { id: PlaceId(1), indoor: false, home: None, ground_burns: true });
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
    let until = b.until.expect("the end of the fire");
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
    // Old saves (no end) keep the ledger-days rule.
    let old: BurningPlace = serde_json::from_str(r#"{"fuel":"timber","area_m2":null,"moisture_pct":10.0,"day":3}"#).expect("old row");
    assert_eq!(old.until, None);
    assert!(old.burning_at(i64::MAX));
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
    l.state.fires.push(Wildfire { id: "wf1".into(), day0: 0, dist_km: 5.0, bearing_deg: 90.0, fuel: Fuel::Grass, head_m: 5000.0, area_ha: 500.0, ros_m_s: 1.0, front_m: 2000.0, at: false, out: false });
    let out = OutsideWeather { thunder: false, wind_ms: 5.0, wind_from_deg: 90.0, daylight: false };
    let c = scene_cues(&l, (0, 60), &PlaceView { place: None, indoor: false, window: false }, &out);
    assert!(c.iter().any(|c| c.cue == CueKind::GlowFar));
    assert!(c.iter().any(|c| c.cue == CueKind::SmokeSmell));
    let upwind = OutsideWeather { wind_from_deg: 270.0, ..out };
    let c = scene_cues(&l, (0, 60), &PlaceView { place: None, indoor: true, window: false }, &upwind);
    assert!(c.is_empty());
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

/// Review fix (stubs:S7, s10 9.4 calibration): the day's roof-strike roll covers the whole
/// settlement disc, so a strike lands on a given modelled building only with probability
/// ROOF_COLLECT_KM2 / disc; a disc no larger than the modelled buildings puts every strike on one.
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
    let row = |until: i64| BurningPlace { fuel: Fuel::Timber, area_m2: None, moisture_pct: 10.0, day: 5, until: Some(until) };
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
    let places = [PlaceInfo { id: field, indoor: false, home: None, ground_burns: true }];
    let slide = ev_at("landslide.d3.all", 3, 600, 10, HazardKind::Landslide { n: 1, roll: 0.5 });
    let run = |burial_death: f64| {
        let params = HazardParams { burial_death, ..HazardParams::default() };
        let ctx = SettlementCtx { site: &site, tables: &t, weather: &w, day_min: 1440, settle_km: 1.0, tech: TechTier::Iron, places: &places, people: &[], hearths: &[], dice: &d, params: &params };
        let mut l = HazardLedger::new();
        l.events.push(slide.clone());
        let mut actors = vec![SceneActor { person: PersonId(7), place: Some(field), height_m: 1.7, mass_kg: 70.0, alive: true, threat: 0.0 }];
        let fx = scene_resolve(&mut l, &ctx, (3 * 1440, 4 * 1440), &mut actors);
        (fx[0].outcome.clone(), actors[0].threat, expected_lethality(&slide, false, false, 1.7, &params))
    };
    let (o, threat, e) = run(1.0);
    assert_eq!(o, HarmOutcome::Death(DeathCause::Buried));
    assert_eq!((threat, e), (1.0, 1.0));
    let (o, threat, e) = run(0.0);
    assert!(matches!(o, HarmOutcome::Wounds(_)), "{o:?}");
    assert_eq!((threat, e), (0.0, 0.0));
    assert_eq!(run(crate::physics::BURIAL_DEATH).2, crate::physics::BURIAL_DEATH);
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
        PlaceInfo { id: HALL, indoor: true, home: Some(HALL), ground_burns: false },
        PlaceInfo { id: ROOM, indoor: true, home: Some(HALL), ground_burns: false },
        PlaceInfo { id: YARD, indoor: false, home: Some(HALL), ground_burns: true },
        PlaceInfo { id: FIELD, indoor: false, home: None, ground_burns: true },
        PlaceInfo { id: SQUARE, indoor: false, home: None, ground_burns: false },
        PlaceInfo { id: SHOP, indoor: true, home: None, ground_burns: false },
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
    let lost = Displaced { day: 5, cause: HazardCause::Wildfire, home: HALL };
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
        l.burning.insert(id, BurningPlace { fuel: Fuel::Timber, area_m2: None, moisture_pct: 10.0, day: 5, until: Some(6 * 1440) });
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
        PlaceInfo { id: SHOP, indoor: true, home: None, ground_burns: false },
        PlaceInfo { id: shop2, indoor: true, home: None, ground_burns: false },
        PlaceInfo { id: FIELD, indoor: false, home: None, ground_burns: true },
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
