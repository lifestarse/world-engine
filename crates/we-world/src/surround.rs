//! The environment of a scene (w3 3.6.1) and the water of a water place (w3 3.16).
//!
//! The outside point comes from the planet's hourly weather and its sky (sun, moons, starlight
//! through cloud and fog); the inside point keeps the outside air and lets daylight in through the
//! daylight factor of the place. A water place adds the water at the point: the hydrology of the
//! nearest wet planet sample and the temperature integrated over a weather window that depends
//! only on the hour and the depth, so call order cannot change it.
use we_contracts::env::{EnvPoint, GroundAt, WaterAt};
use we_contracts::scales::{Footing, Light, Surface};
use we_core::units::Compass;
use we_environ::ground::{slope_slips, worst, GroundKind};
use we_environ::water::{Hydro, WaterCell};
use we_environ::water_temp::{hours_needed, WaterTempState};
use we_environ::weather::WeatherHour;

/// Daylight factor of a room with windows (\[NEW\] \[unverified\]: 2 % is the usual "adequately
/// daylit" average daylight factor of building guidance, e.g. BS 8206-2).
pub const DF_WINDOW: f64 = 0.02;
/// Daylight factor of an inner room lit only through doors and gaps (\[NEW\] \[unverified\]).
pub const DF_INNER: f64 = 0.002;
/// Weather rows read at once for the water temperature (w3 3.16: chunks of at most one year).
pub const WEATHER_CHUNK_H: usize = 366 * 24;
/// Snow water equivalent that turns the footing poor, mm (\[NEW\] \[unverified\]).
pub const SNOW_POOR_MM: f64 = 1.0;

/// Daylight factor of a place by its light class; None outdoors (the full sky).
pub fn daylight_factor(light: Light) -> Option<f64> {
    match light {
        Light::Outdoor => None,
        Light::Window => Some(DF_WINDOW),
        Light::Indoor => Some(DF_INNER),
    }
}

/// \[NEW\] A weather hour from a coarse weather sample (bare worlds without a planet model): vapour
/// pressure from the relative humidity by the Magnus formula over water (Alduchov and Eskridge
/// 1996: e_s = 6.1094 exp(17.625 T / (T + 243.04)) hPa), standard sea-level pressure, the wind
/// from the north [unverified] with gusts equal to the mean, precipitation split by the sample's
/// `snow_mm_h`, or (without one) as rain above 0 C and as snow at or below.
pub fn sample_hour(w: &we_sim::oracles::WeatherSample, sun_elev_deg: f64) -> WeatherHour {
    let t = if w.air_c.is_finite() { w.air_c } else { 10.0 };
    let rh = if w.rh.is_finite() {
        w.rh.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let es = 6.1094 * we_core::math::exp(17.625 * t / (t + 243.04));
    let p = if w.precip_mm_h.is_finite() {
        w.precip_mm_h.max(0.0)
    } else {
        0.0
    };
    let wind = if w.wind_m_s.is_finite() {
        w.wind_m_s.max(0.0)
    } else {
        0.0
    };
    WeatherHour {
        temp_c: t,
        vapor_hpa: rh * es,
        pressure_hpa: 1013.25,
        wind_ms: wind,
        wind_from_deg: 0.0,
        gust_ms: wind,
        cloud: if w.cloud.is_finite() {
            w.cloud.clamp(0.0, 1.0)
        } else {
            0.5
        },
        fog: false,
        // The sample's own snow split when it has one, else rain above 0 C and snow at or below.
        rain_mm: if w.snow_mm_h > 0.0 { (p - w.snow_mm_h).max(0.0) } else if t > 0.0 { p } else { 0.0 },
        snow_mm: if w.snow_mm_h > 0.0 { w.snow_mm_h.min(p) } else if t <= 0.0 { p } else { 0.0 },
        sun_elev_deg: if sun_elev_deg.is_finite() {
            sun_elev_deg
        } else {
            0.0
        },
        rh: Some(rh),
        feels_like_c: None,
    }
}

/// The outside point of an hour of weather with the sky's illuminance (w3 3.6.1), on ground
/// inclined by `slope_deg` (degrees, clamped to 0..=90). None is a bare world without a planet
/// model: it has no terrain, so its ground is level by definition; a world with a planet passes
/// the slope it has. The surface is read from the hour by the rule of the daily body environment
/// (`we_sim::sky::surface_of`) \[NEW\]. Snow and mud make the footing poor, and so does a slope a
/// walker slips on for that surface (s09 3.16).
pub fn outside_point(h: &WeatherHour, lux: f64, slope_deg: Option<f64>) -> EnvPoint {
    let lux = if lux.is_finite() { lux.max(0.0) } else { 0.0 };
    let snow = if h.snow_mm.is_finite() {
        h.snow_mm.max(0.0)
    } else {
        0.0
    };
    let rain = if h.rain_mm.is_finite() {
        h.rain_mm.max(0.0)
    } else {
        0.0
    };
    let slope_deg = slope_deg.map_or(0.0, |s| s.clamp(0.0, 90.0));
    let surface = we_sim::sky::surface_of(rain, snow, h.temp_c);
    let mut footing = if surface == Surface::Snow && snow >= SNOW_POOR_MM || surface == Surface::Mud {
        Footing::Poor
    } else {
        Footing::Good
    };
    if slope_slips(slope_deg, surface, GroundKind::Earth, false) {
        footing = worst(footing, Footing::Poor);
    }
    EnvPoint {
        air_c: h.temp_c,
        wind_ms: h.wind_ms.max(0.0),
        wind_from: Compass::new(h.wind_from_deg),
        rain_mm: rain,
        snow_mm: snow,
        lux,
        is_day: we_sky::light::is_day(lux).unwrap_or(false),
        water: None,
        ground: GroundAt {
            footing,
            slope_deg,
            surface,
            snow_we_mm: if surface == Surface::Snow { snow } else { 0.0 },
        },
        cover: Vec::new(),
        indoors: false,
        heat_sources: Vec::new(),
        gust_ms: h.gust_ms.max(h.wind_ms).max(0.0),
        cloud: h.cloud.clamp(0.0, 1.0),
        fog: h.fog,
        humidity: h.rh.map(|r| r.clamp(0.0, 1.0)),
        feels_like_c: h.feels_like_c,
        sun_elev_deg: Some(h.sun_elev_deg),
        smoke: None,
    }
}

/// The point inside the place (w3 3.6.1): outdoors it is the outside point (plus the water of a
/// water place); indoors the air is the outside air without wind or precipitation, the natural
/// light is the outside light times the daylight factor, the floor is dry and good. The day
/// predicate stays the outside one (one formula of day for the whole engine).
pub fn inside_point(out: &EnvPoint, light: Light, water: Option<WaterAt>) -> EnvPoint {
    let mut e = out.clone();
    if let Some(df) = daylight_factor(light) {
        e.indoors = true;
        e.lux = out.lux * df;
        e.wind_ms = 0.0;
        e.gust_ms = 0.0;
        e.rain_mm = 0.0;
        e.snow_mm = 0.0;
        e.fog = false;
        e.ground = GroundAt {
            footing: Footing::Good,
            slope_deg: 0.0,
            surface: Surface::Dry,
            snow_we_mm: 0.0,
        };
        e.water = None;
    } else {
        e.water = water;
    }
    e
}

/// The body environment of a water place when the water is known (w3 3.6.1 `body_water`):
/// depth 0 or None mean "no water data".
pub fn body_water(e: &EnvPoint) -> Option<(f64, Option<f64>, f64)> {
    let w = e.water.as_ref()?;
    (w.depth_m > 0.0).then_some((w.depth_m, w.temp_c, w.flow_ms))
}

/// The weather window of the water temperature (w3 3.16 `temp_of`): hours needed `W`, chunk
/// `q = max(1, ceil(W / 8))`, first hour `start = (hour div q) * q - W`; the series runs from
/// `start` to `hour` inclusive, so it has between W+1 and W+q rows and depends only on the hour
/// and the depth.
pub fn temp_window(hour: i64, depth_m: f64) -> (i64, u32) {
    let w = hours_needed(depth_m);
    let q = i64::from(w.div_ceil(8).max(1));
    ((hour.div_euclid(q)) * q - i64::from(w), w)
}

/// Integrates the water temperature over the rows of a window (w3 3.16).
pub fn water_temp_of(
    rows: &[WeatherHour],
    depth_m: f64,
    flux_ratio: f64,
) -> Result<WaterTempState, String> {
    let mut s = WaterTempState::default();
    for r in rows {
        s.step_hour(r, depth_m, flux_ratio)
            .map_err(|e| e.to_string())?;
    }
    Ok(s)
}

/// Squared chord between two points on the unit sphere (w3 3.16 nearest wet sample).
pub fn chord2(a: (f64, f64), b: (f64, f64)) -> f64 {
    let xyz = |(lat, lon): (f64, f64)| {
        let (la, lo) = (lat.to_radians(), lon.to_radians());
        use we_core::math::{cos, sin};
        (cos(la) * cos(lo), cos(la) * sin(lo), sin(la))
    };
    let (p, q) = (xyz(a), xyz(b));
    let sq = |x: f64| x * x;
    sq(p.0 - q.0) + sq(p.1 - q.1) + sq(p.2 - q.2)
}

/// Street grid of the nearest-water search: 5 x 5 points 100 m apart (\[NEW\] \[unverified\]: the
/// scale at which a water place enters the place graph of a settlement).
pub const STREET_GRID: (usize, f64) = (5, 100.0);
/// District grid: 5 x 5 points 1 km apart (w3 3.16: the district grid is 5x5; spacing \[unverified\]).
pub const DISTRICT_GRID: (usize, f64) = (5, 1000.0);
/// Metres per degree of latitude on a sphere of `radius_m`.
fn m_per_deg(radius_m: f64) -> f64 {
    radius_m * std::f64::consts::PI / 180.0
}

/// Points of a grid around (lat, lon) in grid order (row-major, south-west first).
pub fn grid_points(lat: f64, lon: f64, grid: (usize, f64), radius_m: f64) -> Vec<(f64, f64)> {
    let (n, step) = grid;
    let half = (n as f64 - 1.0) / 2.0;
    let dlat = step / m_per_deg(radius_m);
    let dlon = dlat / we_core::math::cos(lat.to_radians()).abs().max(1e-6);
    let mut out = Vec::with_capacity(n * n);
    for i in 0..n {
        for j in 0..n {
            let la = (lat + (i as f64 - half) * dlat).clamp(-90.0, 90.0);
            let lo = lon + (j as f64 - half) * dlon;
            out.push((la, lo));
        }
    }
    out
}

/// Picks the nearest wet sample of a grid (squared chord, ties -> first in grid order).
pub fn nearest_wet(
    at: (f64, f64),
    points: &[(f64, f64)],
    wet: &dyn Fn(f64, f64) -> Option<Hydro>,
) -> Option<Hydro> {
    let mut best: Option<(f64, Hydro)> = None;
    for p in points {
        if let Some(h) = wet(p.0, p.1) {
            let d = chord2(at, *p);
            if best.as_ref().is_none_or(|(b, _)| d < *b) {
                best = Some((d, h));
            }
        }
    }
    best.map(|b| b.1)
}

/// Hydrology of a water place (w3 3.16 `hydro_of`): the planet sample at the point when wet,
/// else the nearest wet sample of the street grid, then of the district grid; None -> gap
/// `water.hydro`.
pub fn hydro_of(planet: &we_planet::Planet, lat: f64, lon: f64) -> Option<Hydro> {
    let wet = |la: f64, lo: f64| {
        let h = Hydro::from_sample(&planet.sample(la, lo));
        h.kind.is_some().then_some(h)
    };
    if let Some(h) = wet(lat, lon) {
        return Some(h);
    }
    let r = planet.body.radius_km * 1000.0;
    for g in [STREET_GRID, DISTRICT_GRID] {
        if let Some(h) = nearest_wet((lat, lon), &grid_points(lat, lon, g, r), &wet) {
            return Some(h);
        }
    }
    None
}

/// The water at a water place (w3 3.16 `with_temp`): depth and flow of the hydrology, the
/// temperature from the integrated window (None with a gap code when the window or the depth is
/// missing).
pub fn water_here(
    h: &Hydro,
    temp: Option<&WaterTempState>,
    height_m: f64,
    law: &we_planet::ChannelLaw,
) -> Option<WaterAt> {
    let cell = WaterCell::default();
    we_environ::water::water_at(
        &cell,
        h,
        temp,
        height_m,
        we_contracts::env::SWIM_DEPTH_FRAC,
        law,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indoors_takes_the_daylight_factor_and_keeps_the_day() {
        let h = WeatherHour::calm(12.0, 30.0);
        let out = outside_point(&h, 20_000.0, None);
        assert!(out.is_day && !out.indoors);
        let inner = inside_point(&out, Light::Indoor, None);
        assert!(inner.indoors && inner.is_day);
        assert!((inner.lux - 20_000.0 * DF_INNER).abs() < 1e-9);
        assert_eq!(inner.wind_ms, 0.0);
        let win = inside_point(&out, Light::Window, None);
        assert!((win.lux - 400.0).abs() < 1e-9);
        let night = outside_point(&WeatherHour::calm(5.0, -30.0), 0.002, None);
        assert!(!night.is_day);
    }

    #[test]
    fn the_humidity_of_a_point_is_a_share() {
        use we_contracts::validate::Record;
        let mut h = WeatherHour::calm(12.0, 30.0);
        h.rh = Some(0.6);
        let out = outside_point(&h, 20_000.0, None);
        for e in [&out, &inside_point(&out, Light::Indoor, None)] {
            assert_eq!(e.humidity, Some(0.6));
            assert_eq!(e.body_env(None).rh, Some(0.6), "the body breathes the same air");
            assert!(e.check().is_ok(), "{:?}", e.check());
        }
        h.rh = None;
        assert_eq!(outside_point(&h, 20_000.0, None).humidity, None, "unknown stays unknown");
    }

    #[test]
    fn the_slope_of_the_site_is_the_ground_outdoors_only() {
        let h = WeatherHour::calm(12.0, 30.0);
        let out = outside_point(&h, 20_000.0, Some(12.0));
        assert_eq!((out.ground.slope_deg, out.ground.surface), (12.0, Surface::Dry));
        let outdoors = inside_point(&out, Light::Outdoor, None);
        assert_eq!(outdoors.ground.slope_deg, 12.0);
        assert_eq!(outdoors.body_env(None).slope_deg, Some(12.0));
        for light in [Light::Window, Light::Indoor] {
            let floor = inside_point(&out, light, None);
            assert_eq!(floor.ground.slope_deg, 0.0, "a floor is level");
            assert_eq!(floor.body_env(None).slope_deg, Some(0.0));
        }
        assert_eq!(outside_point(&h, 20_000.0, None).ground.slope_deg, 0.0, "a bare world has no terrain");
        assert_eq!(outside_point(&h, 20_000.0, Some(120.0)).ground.slope_deg, 90.0);
    }

    #[test]
    fn a_slope_that_slips_makes_the_footing_poor() {
        let ground = |temp_c: f64, rain_mm: f64, snow_mm: f64, slope: Option<f64>| {
            let mut h = WeatherHour::calm(temp_c, 30.0);
            h.rain_mm = rain_mm;
            h.snow_mm = snow_mm;
            let g = outside_point(&h, 20_000.0, slope).ground;
            (g.surface, g.footing)
        };
        // Less snow than SNOW_POOR_MM is good footing on the level: only the slope makes it poor.
        let light_snow = SNOW_POOR_MM / 2.0;
        assert_eq!(ground(-5.0, 0.0, light_snow, Some(0.0)), (Surface::Snow, Footing::Good));
        assert_eq!(ground(-5.0, 0.0, light_snow, Some(12.0)), (Surface::Snow, Footing::Poor));
        // Dry earth holds a walker up to about 15.3 degrees.
        assert_eq!(ground(12.0, 0.0, 0.0, None), (Surface::Dry, Footing::Good));
        assert_eq!(ground(12.0, 0.0, 0.0, Some(0.0)), (Surface::Dry, Footing::Good));
        assert_eq!(ground(12.0, 0.0, 0.0, Some(12.0)), (Surface::Dry, Footing::Good));
        assert_eq!(ground(12.0, 0.0, 0.0, Some(20.0)), (Surface::Dry, Footing::Poor));
        // Mud and lying snow are poor on the level and stay poor on a slope.
        for slope in [0.0, 12.0] {
            assert_eq!(ground(12.0, 2.0, 0.0, Some(slope)), (Surface::Mud, Footing::Poor));
            assert_eq!(ground(-5.0, 0.0, SNOW_POOR_MM, Some(slope)), (Surface::Snow, Footing::Poor));
        }
    }

    #[test]
    fn the_window_depends_only_on_hour_and_depth() {
        for depth in [0.5, 2.0, 8.0] {
            let w = i64::from(hours_needed(depth));
            let q = (w + 7) / 8;
            let q = q.max(1);
            for hour in [0i64, 1, 17, 1000, 1001] {
                let (start, ww) = temp_window(hour, depth);
                assert_eq!(i64::from(ww), w);
                let len = hour - start + 1;
                assert!(len > w && len <= w + q, "len {len} w {w} q {q}");
                // The next hour inside the same chunk keeps the start: one more row.
                let (s2, _) = temp_window(hour + 1, depth);
                if (hour + 1).div_euclid(q) == hour.div_euclid(q) {
                    assert_eq!(s2, start);
                }
            }
        }
    }

    #[test]
    fn chunked_integration_equals_one_pass() {
        let rows: Vec<WeatherHour> = (0..200)
            .map(|i| WeatherHour::calm(5.0 + (i % 24) as f64 * 0.5, (i % 24) as f64 * 5.0 - 40.0))
            .collect();
        let one = water_temp_of(&rows, 1.5, 1.0).unwrap();
        let mut s = WaterTempState::default();
        for c in rows.chunks(7) {
            for r in c {
                s.step_hour(r, 1.5, 1.0).unwrap();
            }
        }
        assert_eq!(one, s);
        assert!(water_temp_of(&rows, -1.0, 1.0).is_err());
    }

    #[test]
    fn nearest_wet_prefers_the_closest_then_grid_order() {
        let pts = grid_points(10.0, 20.0, STREET_GRID, 6.371e6);
        assert_eq!(pts.len(), 25);
        let wet_far = pts[0];
        let wet_near = pts[7];
        let lake = |d: f64| Hydro {
            kind: Some(we_environ::water::WaterKind::Lake),
            lake_depth_m: Some(d),
            ..Hydro::default()
        };
        let f = |la: f64, lo: f64| {
            if (la, lo) == wet_far {
                Some(lake(1.0))
            } else if (la, lo) == wet_near {
                Some(lake(2.0))
            } else {
                None
            }
        };
        let h = nearest_wet((10.0, 20.0), &pts, &f).unwrap();
        assert_eq!(h.lake_depth_m, Some(2.0));
        assert!(nearest_wet((10.0, 20.0), &pts, &|_, _| None).is_none());
        assert!(chord2((0.0, 0.0), (0.0, 0.0)).abs() < 1e-15);
    }
}
