//! p4 invariants not covered by p4_weather.rs: Instant wrappers, storm superposition caps, elevation
//! re-lapse, season limiting, water phases on thin and hot worlds, monsoon, heat and cold waves, drought
//! classes and the semantics of the [NEW] weather events.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::OnceLock;
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::Stream;
use we_core::time::{Epoch, Instant, Span};
use we_sky::calendar::{Calendar, CalendarConfig};
use we_sky::system::{build_system, earth_spec};
use we_sky::weather::engine::*;
use we_sky::weather::extras::{events_between, WeatherEventKind};
use we_sky::weather::fixtures;
use we_sky::weather::physics as ph;
use we_sky::weather::planet::PlanetParams;
use we_sky::weather::storms::{self, limit_season, StormKind};
use we_sky::weather::ClimateColumns;

fn seed(n: u64) -> Stream {
    Stream::root(WorldSeed(n))
}

fn earth() -> &'static WeatherEngine {
    static E: OnceLock<WeatherEngine> = OnceLock::new();
    E.get_or_init(|| {
        let (c, p) = fixtures::earth_like(1200);
        WeatherEngine::new(c, p, seed(11)).unwrap()
    })
}

/// Python `uniform(tk, bar)`: the same temperature everywhere, all sea, flat.
fn uniform(tk: f64, bar: f64) -> WeatherEngine {
    let (mut c, mut p) = fixtures::earth_like(400);
    let n = c.lat.len();
    c = ClimateColumns {
        tm: vec![tk; n],
        tj: Some(vec![tk; n]),
        td: Some(vec![tk; n]),
        precip: vec![1500.0; n],
        sea: Some(vec![true; n]),
        h: Some(vec![0.0; n]),
        ..c
    };
    p.pressure_bar = bar;
    p.lapse_k_per_km *= (bar / 0.1).min(1.0);
    WeatherEngine::new(c, p, seed(2)).unwrap()
}

#[test]
fn instant_wrappers_match_weather_hours() {
    let sys = build_system(&earth_spec(), seed(1)).unwrap();
    let cal = Calendar::new(&sys, CalendarConfig::default());
    let (c, _) = fixtures::earth_like(600);
    let w = WeatherEngine::new(
        c,
        PlanetParams::from_system(
            &sys,
            &cal,
            1.0,
            we_sky::weather::physics::R_DRY,
            we_sky::weather::physics::CP_DRY,
            6.5,
        ),
        seed(3),
    )
    .unwrap();
    let epoch = Epoch::new(Instant::new(0, 0).unwrap());
    let base = cal.time_base(epoch);
    let clock = w.clock(base);
    let p = WeatherPoint::new(40.0, 20.0);
    for k in [0i64, 7, 1000, 12_345, 40_000] {
        let at = Instant::new(k * 37, 0).unwrap();
        let h = base.weather_h(at);
        assert_eq!(clock.hour(p, at).unwrap(), w.hour(p, h).unwrap());
        assert_eq!(w.hour_at(&base, p, at).unwrap(), w.hour(p, h).unwrap());
        let d = clock.day_index(at);
        assert_eq!(d, (h / f64::from(w.day_h())).floor() as i64);
        assert_eq!(clock.day(p, at).unwrap(), w.day(p, d as f64).unwrap());
        assert_eq!(clock.month(p, at, false).unwrap().month, w.month_of_day(d));
        assert_eq!(clock.storms(at).unwrap(), w.storms_at(h).unwrap());
        // The day starts at or before the instant and ends after it.
        let start = w.instant_of_day(&base, d).unwrap();
        let next = w.instant_of_day(&base, d + 1).unwrap();
        assert!(start <= at && at < next, "{start} <= {at} < {next}");
    }
    // hours_between is half-open on hour starts.
    let from = clock.instant_of_hour(100).unwrap();
    let to = clock.instant_of_hour(148).unwrap();
    let rows = clock.hours_between(p, from, to, 10_000).unwrap();
    assert_eq!(rows.len(), 48);
    assert_eq!(rows[0].t_h, 100);
    assert_eq!(rows[47].t_h, 147);
    let mid = from + Span::minutes(1);
    assert_eq!(clock.hours_between(p, mid, to, 10_000).unwrap()[0].t_h, 101);
    assert_eq!(clock.hours_between(p, from, to, 5).unwrap().len(), 5);
    assert!(clock.hours_between(p, to, from, 100).unwrap().is_empty());
    for k in [-5000i64, -1, 0, 1, 100, 99_999] {
        assert_eq!(
            base.weather_hour_index(clock.instant_of_hour(k).unwrap()),
            k,
            "hour {k}"
        );
        assert_eq!(
            clock
                .hour(p, clock.instant_of_hour(k).unwrap())
                .unwrap()
                .t_h,
            k
        );
    }
    let f = clock.forecast(p, from, 24.0, 2.0).unwrap();
    assert_eq!(f.target_h, 124);
}

#[test]
fn storm_superposition_is_capped() {
    let w = earth();
    let radius = w.planet().radius_km;
    let mut tested = 0;
    for t in [1000.0, 2000.5, 5000.25, 7777.0] {
        let dh = f64::from(w.day_h());
        let mut all = Vec::new();
        let d0 = ((t - storms::MAX_LIFE_H) / dh).floor() as i64;
        for d in d0..=(t / dh).floor() as i64 {
            for (i, s) in w.storms_born_on(d).iter().enumerate() {
                all.push(((d, i), s.clone()));
            }
        }
        let active: Vec<(storms::ActiveStorm, storms::Storm)> = all
            .into_iter()
            .filter_map(|(k, s)| storms::prepare(&s, t, radius, k).map(|a| (a, s)))
            .collect();
        assert!(active.len() > 3, "{} active at {t}", active.len());
        let refs: Vec<(storms::ActiveStorm, &storms::Storm)> =
            active.iter().map(|(a, s)| (a.clone(), s)).collect();
        for (a, _) in &active {
            // Probe at the centre and a little off it, where neighbours overlap most.
            for off in [0.0, 3.0, -4.0] {
                let site = w
                    .site(WeatherPoint::new(
                        (a.lat + off).clamp(-89.0, 89.0),
                        a.lon + off,
                    ))
                    .unwrap();
                let e = storms::effect(&refs, site.x, site.east, site.north);
                let mut deepest: f64 = 0.0;
                let mut best: f64 = 0.0;
                for r in &refs {
                    let one =
                        storms::effect(std::slice::from_ref(r), site.x, site.east, site.north);
                    deepest = deepest.max(-one.d_p);
                    best = best.max(one.best_wind);
                }
                assert!(
                    -e.d_p <= 1.25 * deepest + 1e-9,
                    "dp {} vs deepest {deepest}",
                    e.d_p
                );
                assert!(e.d_p <= 0.0);
                assert!((e.best_wind - best).abs() < 1e-9);
                assert!(
                    math::hypot(e.du, e.dv) <= 1.15 * best + 1e-9,
                    "wind {} vs best {best}",
                    math::hypot(e.du, e.dv)
                );
                assert!(e.cloud <= 1.0 && e.rain_mm_h >= 0.0);
                tested += 1;
            }
        }
    }
    assert!(tested > 30);
}

#[test]
fn a_strong_storm_lowers_the_pressure() {
    let w = earth();
    for t in (0..3000).map(|k| k as f64 * 6.0) {
        if let Some(s) = w
            .storms_at(t)
            .unwrap()
            .into_iter()
            .find(|s| s.kind == StormKind::Extratropical && s.intensity > 0.7)
        {
            let h = w.hour(WeatherPoint::new(s.lat, s.lon), t).unwrap();
            assert!(
                h.pressure_hpa < 1012.0,
                "{} hPa under a storm of intensity {}",
                h.pressure_hpa,
                s.intensity
            );
            return;
        }
    }
    panic!("no strong extratropical storm in 750 days");
}

#[test]
fn elevation_relapse_and_limits() {
    let w = earth();
    let low = w
        .hour(WeatherPoint::at(45.0, 10.0, -430.0), 5000.0)
        .unwrap();
    let zero = w.hour(WeatherPoint::at(45.0, 10.0, 0.0), 5000.0).unwrap();
    assert!(
        (low.pressure_hpa - zero.pressure_hpa - 54.0).abs() < 6.0,
        "{} vs {}",
        low.pressure_hpa,
        zero.pressure_hpa
    );
    let high = w
        .hour(WeatherPoint::at(45.0, 10.0, 60_000.0), 5000.0)
        .unwrap();
    assert!(high.temp_c + 273.15 > 150.0, "{}", high.temp_c);
    assert!(
        0.01 < high.pressure_hpa && high.pressure_hpa < 2.0,
        "{}",
        high.pressure_hpa
    );
    assert!(w.hour(WeatherPoint::at(45.0, 10.0, 1e6), 5000.0).is_err());
    // Monotone lapse: higher is colder and thinner (same point, same hour, same anomalies).
    let mut prev = w.hour(WeatherPoint::at(45.0, 10.0, 0.0), 5000.0).unwrap();
    for h in [500.0, 1000.0, 2000.0, 4000.0, 8000.0] {
        let cur = w.hour(WeatherPoint::at(45.0, 10.0, h), 5000.0).unwrap();
        assert!(cur.temp_c < prev.temp_c, "{h} m");
        assert!(cur.pressure_hpa < prev.pressure_hpa, "{h} m");
        assert!(cur.dew_point_c <= cur.temp_c + 0.05);
        prev = cur;
    }
    // ISA sanity of the helper used for the re-lapse.
    let isa = ph::pressure_at_height_hpa(1013.25, 1000.0, 1.0, 288.15, 0.0065, None, ph::R_DRY);
    assert!((isa - 898.7).abs() < 0.5);
}

#[test]
fn season_is_limited_to_forty_percent_of_the_mean() {
    assert_eq!(limit_season(10.0, 5.0, 300.0), (10.0, 5.0));
    let (a, b) = limit_season(100.0, -50.0, 200.0);
    assert!((a.abs() + b.abs() - 80.0).abs() < 1e-12);
    assert!((a / b + 2.0).abs() < 1e-12, "the ratio and signs are kept");
    let (a, b) = limit_season(-60.0, 0.0, 100.0);
    assert_eq!((a, b), (-40.0, 0.0));
    // On a frigid world with a huge tj/td swing the hourly temperature never drops below zero kelvin.
    let (mut c, p) = fixtures::earth_like(300);
    let n = c.lat.len();
    c.tm = vec![60.0; n];
    c.tj = Some(vec![200.0; n]);
    c.td = Some(vec![20.0; n]);
    c.precip = vec![0.0; n];
    let w = WeatherEngine::new(
        c,
        PlanetParams {
            pressure_bar: 1e-5,
            lapse_k_per_km: 6.5e-3,
            rotation_h: 153.0,
            year_h: 90_560.0 * 24.0,
            ..p
        },
        seed(1),
    )
    .unwrap();
    for t in (0..400).step_by(2) {
        let h = w.hour(WeatherPoint::new(0.0, 0.0), t as f64).unwrap();
        assert!(h.temp_c + 273.15 >= 15.0, "{}", h.temp_c);
    }
}

#[test]
fn water_phases_on_thin_and_hot_worlds() {
    for (tk, bar) in [
        (285.0, 0.004),
        (300.0, 0.01),
        (330.0, 0.1),
        (400.0, 1.0),
        (500.0, 1.0),
    ] {
        let w = uniform(tk, bar);
        let rows = w
            .hours(WeatherPoint::new(20.0, 20.0), 3000, 24 * 40)
            .unwrap();
        assert!(
            rows.iter().all(|r| r.vapor_hpa <= r.pressure_hpa),
            "{tk} K {bar} bar"
        );
        let rain: f64 = rows.iter().map(|r| r.rain_mm).sum();
        assert_eq!(rain, 0.0, "{tk} K {bar} bar rains {rain} mm");
    }
    for (tk, bar) in [(368.0, 1.0), (262.0, 0.004)] {
        let w = uniform(tk, bar);
        let p = WeatherPoint::new(20.0, 20.0);
        for mo in [3i64, 40] {
            let m = w.month(p, mo as f64, false).unwrap();
            let days: Vec<DayWeather> = (w.month_start(mo)..w.month_start(mo + 1))
                .map(|d| w.day(p, d as f64).unwrap())
                .collect();
            let ps: f64 = days.iter().map(|d| d.precip_mm).sum();
            let ts = days.iter().map(|d| d.temp_c).sum::<f64>() / days.len() as f64;
            assert!(
                (ps - m.precip_mm).abs() < 1e-7 * m.precip_mm.max(1.0),
                "{tk}: {ps} vs {}",
                m.precip_mm
            );
            assert!((ts - m.temp_c).abs() < 1e-7);
        }
        let rows = w.hours(p, 3000, 24 * 60).unwrap();
        let limit = ph::saturation_temp_k(rows[0].pressure_hpa) + 3.0;
        assert!(
            rows.iter()
                .filter(|r| r.precip_mm > 0.0)
                .all(|r| r.temp_c + 273.15 < limit),
            "{tk} K"
        );
        if bar < 0.006 {
            assert_eq!(
                rows.iter().map(|r| r.rain_mm).sum::<f64>(),
                0.0,
                "no liquid rain below the triple point"
            );
        }
    }
}

#[test]
fn monsoon_site_and_flag() {
    let w = earth();
    let map = w.climate_map();
    let mut found = None;
    for i in 0..map.n {
        if (10.0..=25.0).contains(&map.lat[i].abs()) {
            let s = w.site(WeatherPoint::new(map.lat[i], map.lon[i])).unwrap();
            if s.monsoon >= 0.3 {
                found = Some((map.lat[i], map.lon[i]));
                break;
            }
        }
    }
    let (lat, lon) = found.expect("a monsoon site in 10-25 degrees");
    let p = WeatherPoint::new(lat, lon);
    let vals: Vec<f64> = (0..12)
        .map(|m| w.climate_normal(p, m as f64).unwrap().1)
        .collect();
    let (mx, mn) = (
        vals.iter().cloned().fold(f64::MIN, f64::max),
        vals.iter().cloned().fold(f64::MAX, f64::min),
    );
    assert!(mx > 1.6 * mn, "{vals:?}");
    assert!(
        (0..12).any(|m| w.month(p, m as f64, false).unwrap().monsoon),
        "the monsoon flag fires"
    );
    // A site without monsoon never raises the flag.
    let dry = WeatherPoint::new(60.0, 170.0);
    assert!(w.site(dry).unwrap().monsoon < 0.2);
    assert!((0..24).all(|m| !w.month(dry, m as f64, false).unwrap().monsoon));
}

#[test]
fn heat_and_cold_waves_occur_but_are_rare() {
    let w = earth();
    let p = WeatherPoint::new(50.0, 40.0);
    let (mut heat, mut cold) = (0, 0);
    for d in 0..3000 {
        let r = w.day(p, d as f64).unwrap();
        assert!(!(r.heatwave && r.coldwave));
        if r.heatwave {
            heat += 1;
            assert!(r.temp_anomaly_k > 0.0);
        }
        if r.coldwave {
            cold += 1;
            assert!(r.temp_anomaly_k < 0.0);
        }
    }
    assert!(0 < heat && heat < 600, "heat {heat}");
    assert!(0 < cold && cold < 600, "cold {cold}");
}

#[test]
fn drought_frequency_and_classes() {
    let w = earth();
    let mut hits = 0;
    let mut classes = std::collections::BTreeMap::new();
    for i in 0..800i64 {
        let m = w
            .month(
                WeatherPoint::new(30.0 + (i % 20) as f64, 7.0 * i as f64),
                (i * 5) as f64,
                false,
            )
            .unwrap();
        let want = if m.spi3 <= -2.0 {
            Some(DroughtClass::Extreme)
        } else if m.spi3 <= -1.5 {
            Some(DroughtClass::Severe)
        } else if m.spi3 <= -1.0 {
            Some(DroughtClass::Moderate)
        } else {
            None
        };
        assert_eq!(m.drought_class, want, "spi {}", m.spi3);
        assert_eq!(m.drought, m.spi3 <= -1.0);
        if m.drought {
            hits += 1;
        }
        *classes.entry(format!("{:?}", m.drought_class)).or_insert(0) += 1;
    }
    let share = f64::from(hits) / 800.0;
    assert!(
        0.07 < share && share < 0.26,
        "drought share {share} {classes:?}"
    );
    assert!(classes.len() >= 3, "{classes:?}");
}

#[test]
fn weather_event_semantics() {
    let w = earth();
    let p = WeatherPoint::new(45.0, -90.0);
    let dh = i64::from(w.day_h());
    let (t0, t1) = (0.0, (730 * dh) as f64);
    let ev = events_between(w, p, 500.0, t0, t1).unwrap();
    assert!(ev.windows(2).all(|x| x[0].t_h <= x[1].t_h));
    let days: Vec<DayWeather> = (-31..730).map(|d| w.day(p, d as f64).unwrap()).collect();
    let day = |d: i64| &days[(d + 31) as usize];
    let at = |k: &WeatherEventKind| {
        ev.iter()
            .filter(|e| e.event == *k)
            .map(|e| (e.t_h as i64) / dh)
            .collect::<Vec<i64>>()
    };
    // Day-flag transitions are reported exactly, in both directions.
    type Flag = fn(&DayWeather) -> bool;
    let pairs: [(WeatherEventKind, WeatherEventKind, Flag); 3] = [
        (
            WeatherEventKind::DroughtStart,
            WeatherEventKind::DroughtEnd,
            |d| d.drought,
        ),
        (
            WeatherEventKind::HeatwaveStart,
            WeatherEventKind::HeatwaveEnd,
            |d| d.heatwave,
        ),
        (
            WeatherEventKind::ColdwaveStart,
            WeatherEventKind::ColdwaveEnd,
            |d| d.coldwave,
        ),
    ];
    for (start, end, flag) in pairs {
        let want_s: Vec<i64> = (0..730)
            .filter(|&d| flag(day(d)) && !flag(day(d - 1)))
            .collect();
        let want_e: Vec<i64> = (0..730)
            .filter(|&d| !flag(day(d)) && flag(day(d - 1)))
            .collect();
        assert_eq!(at(&start), want_s, "{start:?}");
        assert_eq!(at(&end), want_e, "{end:?}");
    }
    // First frost: a frost day after at least 30 frost-free days.
    let frosts = at(&WeatherEventKind::FirstFrost);
    assert!(!frosts.is_empty(), "a continental site has autumn frosts");
    for d in &frosts {
        assert!(day(*d).temp_min_c < 0.0);
        assert!((1..=30).all(|k| day(d - k).temp_min_c >= 0.0), "day {d}");
    }
    assert!(frosts.len() <= 3, "one first frost per autumn: {frosts:?}");
    // Thunder and fog are onsets.
    for e in ev.iter().filter(|e| {
        matches!(
            e.event,
            WeatherEventKind::Thunderstorm | WeatherEventKind::Fog
        )
    }) {
        let cur = w.hour(p, e.t_h).unwrap();
        let prev = w.hour(p, e.t_h - 1.0).unwrap();
        match e.event {
            WeatherEventKind::Thunderstorm => assert!(cur.thunder && !prev.thunder),
            _ => assert!(cur.fog && !prev.fog),
        }
    }
}

#[test]
fn storm_events_birth_death_and_landfall() {
    let w = earth();
    let p = WeatherPoint::new(0.0, 0.0);
    // A radius larger than half the circumference covers the planet.
    let ev = events_between(w, p, 25_000.0, 0.0, 24.0 * 120.0).unwrap();
    let find = |id: we_sky::weather::StormId| {
        w.storms_born_on(id.birth_day)
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .unwrap()
    };
    let mut landfalls = 0;
    let mut born = 0;
    for e in &ev {
        match e.event {
            WeatherEventKind::StormBorn { id } => {
                assert_eq!(find(id).born_h, e.t_h);
                born += 1;
            }
            WeatherEventKind::StormDissipated { id } => assert_eq!(find(id).end_h, e.t_h),
            WeatherEventKind::StormLandfall { id } => {
                let s = find(id);
                assert_eq!(s.kind, StormKind::Tropical);
                let i = s.nodes.iter().position(|n| n.t_h == e.t_h).unwrap();
                assert!(i > 0);
                assert!(w.coarse_land(s.nodes[i].lat, s.nodes[i].lon));
                assert!(!w.coarse_land(s.nodes[i - 1].lat, s.nodes[i - 1].lon));
                // Only the first landfall of a storm is reported.
                assert!(s.nodes[..i]
                    .windows(2)
                    .all(|x| !(!w.coarse_land(x[0].lat, x[0].lon)
                        && w.coarse_land(x[1].lat, x[1].lon))));
                landfalls += 1;
            }
            _ => {}
        }
    }
    assert!(born > 300, "{born} storms born in 120 days");
    assert!(landfalls > 0, "no tropical landfall in 120 days");
    // Events never repeat.
    let ids: Vec<_> = ev
        .iter()
        .filter_map(|e| {
            if let WeatherEventKind::StormLandfall { id } = e.event {
                Some(id)
            } else {
                None
            }
        })
        .collect();
    let mut dedup = ids.clone();
    dedup.sort();
    dedup.dedup();
    assert_eq!(ids.len(), dedup.len());
}

#[test]
fn polar_night_has_no_diurnal_cycle() {
    let w = earth();
    let harmonic = |lat: f64| {
        let day0 = (0.75 * w.planet().year_h) as i64 / 24;
        let n = 24 * 20;
        let rows = w
            .hours(WeatherPoint::new(lat, 3.0), (day0 - 10) * 24, n)
            .unwrap();
        let (mut re, mut im) = (0.0, 0.0);
        for r in &rows {
            let a = std::f64::consts::TAU * r.t_h as f64 / 24.0;
            re += r.temp_c * math::cos(a);
            im += r.temp_c * math::sin(a);
        }
        2.0 * math::hypot(re / n as f64, im / n as f64)
    };
    // Northern winter solstice is at year fraction 0.75 in weather time.
    assert!(harmonic(85.0) < 0.3, "{}", harmonic(85.0));
    assert!(harmonic(30.0) > 1.0, "{}", harmonic(30.0));
}

#[test]
fn ranges_over_random_hours() {
    let w = earth();
    let r = seed(99).domain(we_core::rng::Domain("test.ranges"));
    for i in 0..300u32 {
        let lat = -90.0 + 180.0 * r.unit(("lat", i));
        let lon = -180.0 + 360.0 * r.unit(("lon", i));
        let t = 100_000.0 * r.unit(("t", i));
        let h = w.hour(WeatherPoint::new(lat, lon), t).unwrap();
        assert!(
            -90.0 < h.temp_c && h.temp_c < 62.0,
            "{lat} {lon} {t}: {}",
            h.temp_c
        );
        assert!((0.0..=100.0).contains(&h.rh_pct));
        assert!((0.0..=1.0).contains(&h.cloud));
        assert!(h.rain_mm >= 0.0 && h.snow_mm >= 0.0);
        assert!(h.dew_point_c <= h.temp_c + 0.05);
        assert!(
            800.0 < h.pressure_hpa && h.pressure_hpa < 1040.0,
            "{}",
            h.pressure_hpa
        );
        assert!(h.visibility_m > 0.0);
    }
}

/// The weather takes lapse, gravity and air of its planet: another planet, another hour.
#[test]
fn another_planet_has_another_air_column_and_storms() {
    let (c, p) = fixtures::earth_like(600);
    let at = |p: &PlanetParams, h: f64| {
        WeatherEngine::new(c.clone(), p.clone(), seed(5))
            .unwrap()
            .site(WeatherPoint::at(45.0, -90.0, h))
            .unwrap()
    };
    let steep = PlanetParams {
        lapse_k_per_km: 9.0,
        ..p.clone()
    };
    let drop = |p: &PlanetParams| at(p, 1000.0).tm_k - at(p, 3000.0).tm_k;
    assert!((drop(&p) - 13.0).abs() < 1e-9 && (drop(&steep) - 18.0).abs() < 1e-9);
    let heavy_gas = PlanetParams {
        r_dry: 188.9,
        ..p.clone()
    };
    let light = PlanetParams {
        gravity_g: 0.4,
        ..p.clone()
    };
    let ps = |p: &PlanetParams| at(p, 3000.0).p_s_hpa;
    assert!(ps(&heavy_gas) < ps(&p) && ps(&p) < ps(&light));
    // The same pressure deficit moves a heavier gas more slowly: wind goes with sqrt(R).
    let storm = |p: &PlanetParams| {
        let w = WeatherEngine::new(c.clone(), p.clone(), seed(5)).unwrap();
        let s = (0..30)
            .flat_map(|d| w.storms_born_on(d).iter().cloned().collect::<Vec<_>>())
            .find(|s| s.kind == StormKind::Extratropical);
        s.expect("an extratropical storm in 30 days")
    };
    let (a, b) = (storm(&p), storm(&heavy_gas));
    assert_eq!((a.id, a.dp_hpa), (b.id, b.dp_hpa));
    assert!((b.vmax_ms / a.vmax_ms - math::sqrt(188.9 / p.r_dry)).abs() < 1e-9);
}
