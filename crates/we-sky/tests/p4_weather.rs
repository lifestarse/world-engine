//! p4 weather: determinism, exact closure month -> day -> hour, plausibility on fixtures, storms,
//! state round trip, the sky/weather agreement and the [NEW] extras.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::OnceLock;
use we_core::geo::GeoPoint;
use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::calendar::{Calendar, CalendarConfig};
use we_sky::weather::engine::*;
use we_sky::weather::extras::*;
use we_sky::weather::fixtures;
use we_sky::weather::planet::PlanetParams;
use we_sky::weather::storms::StormKind;

fn seed(n: u64) -> Stream {
    Stream::root(WorldSeed(n))
}

fn earth() -> &'static WeatherEngine {
    static E: OnceLock<WeatherEngine> = OnceLock::new();
    E.get_or_init(|| {
        let (c, p) = fixtures::earth_like(1200);
        WeatherEngine::new(c, p, seed(7)).unwrap()
    })
}

const MID: WeatherPoint = WeatherPoint {
    lat_deg: 45.0,
    lon_deg: -90.0,
    elevation_m: None,
};

#[test]
fn deterministic_and_cache_independent() {
    let (c, p) = fixtures::earth_like(1200);
    let a = WeatherEngine::new(c.clone(), p.clone(), seed(7)).unwrap();
    let b = WeatherEngine::new(c.clone(), p.clone(), seed(7)).unwrap();
    // Different query order on b.
    let late = b.hour(MID, 5000.0).unwrap();
    let h_b = b.hour(MID, 1234.0).unwrap();
    let h_a = a.hour(MID, 1234.0).unwrap();
    assert_eq!(h_a, h_b);
    a.clear_caches();
    assert_eq!(a.hour(MID, 5000.0).unwrap(), late);
    let other = WeatherEngine::new(c, p, seed(8)).unwrap();
    assert_ne!(other.hour(MID, 1234.0).unwrap().temp_c, h_a.temp_c);
}

#[test]
fn a_shift_of_zero_is_the_same_hour() {
    let w = earth();
    for p in [
        MID,
        WeatherPoint::new(5.0, 30.0),
        WeatherPoint::new(-50.0, 170.0),
    ] {
        for k in 0..1000 {
            let t = f64::from(k * 7) + 0.25;
            let hour = w.hour(p, t).unwrap();
            assert_eq!(w.hour_shifted(p, t, 0.0).unwrap(), hour);
            assert_eq!(w.hour_shifted(p, t, -0.0).unwrap(), hour);
        }
    }
    assert!(w.hour_shifted(MID, 1.0, f64::NAN).is_err());
}

#[test]
fn colder_air_keeps_its_humidity_and_turns_rain_to_snow() {
    let w = earth();
    let (mut dry_hours, mut turned) = (0, 0);
    for p in [
        WeatherPoint::new(45.0, 10.0),
        MID,
        WeatherPoint::new(55.0, 170.0),
    ] {
        for d in 1..365i64 {
            let near = w.hours(p, (d - 1) * 24, 72).unwrap();
            let dry = near.iter().all(|h| h.precip_mm == 0.0);
            for h in &near[24..48] {
                let cold = w.hour_shifted(p, h.t_h as f64, -5.6).unwrap();
                assert_eq!(
                    cold.precip_mm, h.precip_mm,
                    "the schedule changes no amount"
                );
                if dry {
                    // Rain moves the dry hours of its own day too, so only days without rain are exact.
                    assert!(
                        (h.temp_c - cold.temp_c - 5.6).abs() < 1e-9,
                        "{} and {}",
                        h.temp_c,
                        cold.temp_c
                    );
                    assert!(
                        (h.rh_pct - cold.rh_pct).abs() < 1e-9,
                        "{} and {}",
                        h.rh_pct,
                        cold.rh_pct
                    );
                    dry_hours += 1;
                } else if h.precip_mm > 0.0 && (1.4..=3.4).contains(&h.wet_bulb_c) {
                    // Snow asks the wet bulb. A drizzle leaves the air dry, so a wet bulb of 1.4 C and more is asked here and not
                    // 2 C of air, which had it when every rain brought 92 %.
                    assert!(h.snow_mm < 0.30 * h.precip_mm, "{h:?}");
                    assert!(cold.snow_mm > 0.95 * cold.precip_mm, "{cold:?}");
                    turned += 1;
                }
            }
        }
    }
    assert!(dry_hours > 100, "{dry_hours} hours of dry days");
    assert!(
        turned > 0,
        "no rain at a wet bulb of 1.4 to 3.4 C in a year at three places"
    );
}

#[test]
fn air_past_boiling_lets_no_rain_fall() {
    let w = earth();
    for k in 0..240 {
        let h = w.hour_shifted(MID, f64::from(k), 300.0).unwrap();
        assert_eq!(h.precip_mm, 0.0);
        let row = [
            h.temp_c,
            h.dew_point_c,
            h.rh_pct,
            h.vapor_hpa,
            h.pressure_hpa,
            h.feels_like_c,
            h.wet_bulb_c,
            h.cloud,
            h.visibility_m,
        ];
        assert!(row.iter().all(|v| v.is_finite()), "{h:?}");
    }
}

#[test]
fn closure_hours_days_month() {
    let w = earth();
    let m = 4i64;
    let d0 = w.month_start(m);
    let d1 = w.month_start(m + 1);
    let month = w.month(MID, m as f64, false).unwrap();
    let mut p_sum = 0.0;
    let mut t_sum = 0.0;
    for d in d0..d1 {
        let day = w.day(MID, d as f64).unwrap();
        let hours = w.hours(MID, d * 24, 24).unwrap();
        let hp: f64 = hours.iter().map(|h| h.precip_mm).sum();
        let ht: f64 = hours.iter().map(|h| h.temp_c).sum::<f64>() / 24.0;
        assert!((hp - day.precip_mm).abs() < 1e-9);
        assert!(
            (hp - w.day_precip_mm(MID, d).unwrap()).abs() < 1e-9,
            "hours sum to the day"
        );
        assert!(
            (ht - w.day_mean_temp_c(MID, d).unwrap()).abs() < 1e-9,
            "hour mean is the day mean"
        );
        for h in &hours {
            assert!((h.rain_mm + h.snow_mm - h.precip_mm).abs() < 1e-12);
            assert!(h.rh_pct >= 0.0 && h.rh_pct <= 100.0);
            assert!(h.cloud >= 0.0 && h.cloud <= 1.0);
            assert!(h.wind_dir_deg >= 0.0 && h.wind_dir_deg < 360.0);
        }
        p_sum += day.precip_mm;
        t_sum += day.temp_c;
    }
    assert!(
        (p_sum - month.precip_mm).abs() < 1e-6 * month.precip_mm.max(1.0),
        "{p_sum} vs {}",
        month.precip_mm
    );
    let t_mean = t_sum / (d1 - d0) as f64;
    assert!(
        (t_mean - month.temp_c).abs() < 1e-6,
        "{t_mean} vs {}",
        month.temp_c
    );
}

#[test]
fn hourly_temperature_is_continuous() {
    let w = earth();
    let hours = w.hours(MID, 0, 24 * 40).unwrap();
    for pair in hours.windows(2) {
        assert!(
            (pair[1].temp_c - pair[0].temp_c).abs() < 8.0,
            "jump at {}",
            pair[1].t_h
        );
    }
}

#[test]
fn seasons_and_latitudes() {
    let w = earth();
    let norm =
        |lat: f64, lon: f64, m: f64| w.climate_normal(WeatherPoint::new(lat, lon), m).unwrap().0;
    // Weather hour 0 = northern vernal equinox: month 3-4 is northern summer.
    assert!(
        norm(45.0, -90.0, 4.0) > norm(45.0, -90.0, 10.0) + 10.0,
        "land summer warmer than winter"
    );
    assert!(
        norm(-45.0, 150.0, 10.0) > norm(-45.0, 150.0, 4.0),
        "southern seasons reversed"
    );
    assert!(
        norm(0.0, 150.0, 0.0) > norm(70.0, 150.0, 0.0) + 15.0,
        "equator warmer than the arctic"
    );
    let sea_swing = norm(45.0, 170.0, 4.0) - norm(45.0, 170.0, 10.0);
    let land_swing = norm(45.0, -90.0, 4.0) - norm(45.0, -90.0, 10.0);
    assert!(land_swing > sea_swing, "continental climate swings more");
    // Diurnal cycle: afternoon warmer than pre-dawn on land in summer, on average.
    let (mut am, mut pm) = (0.0, 0.0);
    for d in 100..110 {
        let hs = w.hours(MID, d * 24, 24).unwrap();
        am += hs[4].temp_c;
        pm += hs[15].temp_c;
    }
    assert!(pm > am, "afternoon {pm} > dawn {am}");
}

#[test]
fn storms_appear_and_are_sorted() {
    let w = earth();
    let mut etc = 0;
    let mut tc = 0;
    let mut tc_max_lat: f64 = 0.0;
    let days: i32 = 3000;
    for d in 0..i64::from(days) {
        for s in w.storms_born_on(d).iter() {
            match s.kind {
                StormKind::Extratropical => etc += 1,
                StormKind::Tropical => {
                    tc += 1;
                    tc_max_lat = tc_max_lat.max(s.nodes[0].lat.abs());
                    assert!(
                        s.nodes[0].lat.abs() >= 5.0,
                        "p4 6: TCs are born at least 5 deg from the equator"
                    );
                }
            }
            assert!(s.nodes.iter().all(|n| n.lat.abs() <= 85.0));
            assert!(s
                .nodes
                .iter()
                .all(|n| n.intensity >= 0.0 && n.intensity <= 1.0));
        }
    }
    // p4 6: ETC per day in [3, 7], TC per year in [60, 130], > 400 TCs in 3000 days, max TC birth |lat| < 41.
    let years = f64::from(days) * 24.0 / w.planet().year_h;
    let etc_day = f64::from(etc) / f64::from(days);
    let tc_year = f64::from(tc) / years;
    assert!(
        (3.0..=7.0).contains(&etc_day),
        "extratropical per day {etc_day}"
    );
    assert!(
        (60.0..=130.0).contains(&tc_year),
        "tropical per year {tc_year}"
    );
    assert!(tc > 400, "tropical in 3000 days {tc}");
    assert!(tc_max_lat < 41.0, "max TC birth |lat| {tc_max_lat}");
    let now = w.storms_at(2000.5).unwrap();
    assert!(!now.is_empty());
    assert!(now.windows(2).all(|p| p[0].id < p[1].id));
    assert_eq!(now, w.storms_at(2000.5).unwrap());
}

#[test]
fn locked_world_has_no_diurnal_cycle_and_calm_substellar_point() {
    let (c, p) = fixtures::tidally_locked(800);
    let w = WeatherEngine::new(c, p, seed(3)).unwrap();
    let s = w.site(WeatherPoint::new(0.0, 0.0)).unwrap();
    assert_eq!(
        (s.u, s.v),
        (0.0, 0.0),
        "p4 7.1 fixed: no wind at the substellar point"
    );
    let day = w.hours(WeatherPoint::new(0.0, 0.0), 0, 24).unwrap();
    assert!(day.iter().all(|h| h.sun_elevation_deg > 89.0));
    let night = w.hour(WeatherPoint::new(0.0, 180.0), 10.0).unwrap();
    assert!(night.sun_elevation_deg < -89.0);
    assert!(night.temp_c < day[0].temp_c - 50.0);
}

#[test]
fn dry_world_has_no_water() {
    let (c, p) = fixtures::dry_planet(600);
    let w = WeatherEngine::new(c, p, seed(4)).unwrap();
    for d in 0..20 {
        let day = w.day(WeatherPoint::new(10.0, 20.0), d as f64).unwrap();
        assert_eq!(day.precip_mm, 0.0);
        assert_eq!(day.cloud, 0.0);
        assert_eq!(day.fog_hours, 0);
    }
}

#[test]
fn slow_and_fast_rotators() {
    let (c, p) = fixtures::slow_rotator(600);
    let w = WeatherEngine::new(c.clone(), p, seed(5)).unwrap();
    assert_eq!(w.day_h(), 24);
    assert!(!w.weather_calendar().fast_day);
    let _ = w.day(MID, 3.0).unwrap();
    let fast = WeatherEngine::new(
        c,
        PlanetParams {
            rotation_h: 0.5,
            ..PlanetParams::earth()
        },
        seed(5),
    )
    .unwrap();
    assert!(
        fast.weather_calendar().fast_day,
        "p4 7.10 fixed: sub-hour days keep a diurnal cycle"
    );
    let d = fast.day_h() as i64;
    let hs = fast.hours(MID, 0, d as usize).unwrap();
    assert_eq!(hs.len() as i64, d);
}

#[test]
fn state_round_trip() {
    let (c, p) = fixtures::earth_like(400);
    let w = WeatherEngine::new(c.clone(), p.clone(), seed(9)).unwrap();
    let full = w.to_state(true);
    let json = serde_json::to_string(&full).unwrap();
    let back: WeatherState = serde_json::from_str(&json).unwrap();
    let w2 = WeatherEngine::from_state(&back, None).unwrap();
    assert_eq!(w.hour(MID, 777.0).unwrap(), w2.hour(MID, 777.0).unwrap());
    let slim = w.to_state(false);
    assert!(WeatherEngine::from_state(&slim, None).is_err());
    let input = WeatherInput {
        climate: c.clone(),
        planet: p.clone(),
    };
    assert!(WeatherEngine::from_state(&slim, Some(input)).is_ok());
    let mut c2 = c;
    c2.tm[0] += 1.0;
    assert!(
        WeatherEngine::from_state(
            &slim,
            Some(WeatherInput {
                climate: c2,
                planet: p
            })
        )
        .is_err(),
        "climate hash checked"
    );
    let mut bad = slim;
    bad.version = 2;
    assert!(WeatherEngine::from_state(&bad, None).is_err());
}

#[test]
fn rejects_bad_input() {
    let w = earth();
    assert!(w.hour(WeatherPoint::new(91.0, 0.0), 0.0).is_err());
    assert!(w.hour(WeatherPoint::new(0.0, f64::NAN), 0.0).is_err());
    assert!(w.hour(MID, f64::INFINITY).is_err());
    assert!(w.day(MID, 1.5).is_err());
    let (c, _) = fixtures::earth_like(100);
    assert!(WeatherEngine::new(
        c,
        PlanetParams {
            rotation_h: 0.0,
            ..PlanetParams::earth()
        },
        seed(1)
    )
    .is_err());
}

#[test]
fn weather_agrees_with_the_sky() {
    let sys = we_sky::build_system(&we_sky::earth_spec(), seed(1)).unwrap();
    let cal = Calendar::new(&sys, CalendarConfig::default());
    let p = PlanetParams::from_system(
        &sys,
        &cal,
        1.0,
        we_sky::weather::physics::R_DRY,
        we_sky::weather::physics::CP_DRY,
        6.5,
    );
    assert_eq!(p.day_h, Some(24));
    let (c, _) = fixtures::earth_like(600);
    let w = WeatherEngine::new(c, p, seed(1)).unwrap();
    let off = cal.equinox_offset_s;
    for k in 0..12 {
        let t_sky = 1.0e6 + k as f64 * 7.3e6;
        let t_w = (t_sky - off) / 3600.0;
        let sky = we_sky::sky::sun_at(&sys, 45.0, 30.0, t_sky)
            .unwrap()
            .altitude_deg;
        let wh = w.hour(WeatherPoint::new(45.0, 30.0), t_w).unwrap();
        // The weather hour reports the sun at the middle of its hour; allow the hour step.
        let frac = t_w - t_w.floor();
        let mid_sky = we_sky::sky::sun_at(&sys, 45.0, 30.0, t_sky + (0.5 - frac) * 3600.0)
            .unwrap()
            .altitude_deg;
        assert!(
            (wh.sun_elevation_deg - mid_sky).abs() < 2.5,
            "k {k}: weather {} sky {mid_sky} (at t {sky})",
            wh.sun_elevation_deg
        );
    }
}

#[test]
fn extras_percept_forecast_overlay_events() {
    let w = earth();
    let h = w.hour(MID, 3000.0).unwrap();
    let pc = perceive(&h);
    assert!(pc.cloud_oktas <= 8);
    assert_eq!(
        pc.precip_kind == we_sky::weather::engine::PrecipKind::None,
        h.precip_mm <= 0.0
    );
    let f1 = forecast(w, MID, 3000.0, 48.0, 1.0).unwrap();
    assert_eq!(f1, forecast(w, MID, 3000.0, 48.0, 1.0).unwrap());
    let f0 = forecast(w, MID, 3000.0, 0.0, 1.0).unwrap();
    assert!(f1.temp_sigma_k > f0.temp_sigma_k);
    assert!(forecast(w, MID, 3000.0, -1.0, 1.0).is_err());
    let mut hh = h;
    let ov = [WeatherOverlay {
        id: 1,
        center: GeoPoint {
            lat_deg: 45.0,
            lon_deg: -90.0,
        },
        radius_km: 100.0,
        t0_h: 0.0,
        t1_h: 1e9,
        effect: OverlayEffect::TempShift { delta_c: 3.0 },
    }];
    apply_overlays(&ov, 6371.0, MID, &mut hh);
    assert!((hh.temp_c - h.temp_c - 3.0).abs() < 1e-9);
    let ev = events_between(w, MID, 1500.0, 0.0, 24.0 * 60.0).unwrap();
    assert!(ev.windows(2).all(|p| p[0].t_h <= p[1].t_h));
    assert_eq!(
        ev,
        events_between(w, MID, 1500.0, 0.0, 24.0 * 60.0).unwrap()
    );
    assert!(ev
        .iter()
        .any(|e| matches!(e.event, WeatherEventKind::StormBorn { .. })));
    assert!(w.degree_days(MID, 90, 120, 10.0).unwrap() >= 0.0);
    let ps = w
        .precip_sum(MID, w.month_start(2), w.month_start(3))
        .unwrap();
    assert!((ps - w.month(MID, 2.0, false).unwrap().precip_mm).abs() < 1e-6 * ps.max(1.0));
}

#[test]
fn month_detail_and_region() {
    let w = earth();
    let m = w.month(MID, 1.0, true).unwrap();
    let d = m.detail.unwrap();
    assert!((d.rain_mm + d.snow_mm - m.precip_mm).abs() < 1e-6 * m.precip_mm.max(1.0));
    let r = w.region_day(MID, 50.0, 300.0, 3).unwrap();
    assert_eq!(r.points.len(), 9);
    assert_eq!(
        r.points[4],
        w.day(MID, 50.0).unwrap(),
        "centre node equals day()"
    );
    let pm = w.planet_month(0.0, 50).unwrap();
    assert!(pm.mean_temp_c > -30.0 && pm.mean_temp_c < 40.0);
}
