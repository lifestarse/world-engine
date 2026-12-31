//! The environment of a scene (w3 3.6.1) and the water of a water place (w3 3.16).
//!
//! The outside point comes from the planet's hourly weather and its sky (sun, moons, starlight
//! through cloud and fog); the inside point keeps the outside air and lets daylight in through the
//! daylight factor of the place. A water place adds the water at the point: the hydrology of the
//! nearest wet planet sample and the temperature integrated over a weather window that depends
//! only on the hour, the depth and the mean air pressure of the point, so call order cannot change it.
use we_contracts::env::{EnvPoint, GroundAt, WaterAt};
use we_contracts::scales::{Footing, Light, Surface, WadeLevel};
use we_core::units::Compass;
use we_environ::ground::{slope_slips, worst, GroundKind};
use we_environ::water::{Hydro, WaterCell};
use we_environ::water_temp::{hours_needed, WaterTempState};
use we_environ::weather::WeatherHour;
use we_sim::sky::OutsideGround;

pub use we_sim::sky::{daylight_factor, DF_INNER, DF_WINDOW};

/// Weather rows read at once for the water temperature (w3 3.16: chunks of at most one year).
pub const WEATHER_CHUNK_H: usize = 366 * 24;

/// \[NEW\] A weather hour from a coarse weather sample (bare worlds without a planet model): vapour
/// pressure from the relative humidity by the Magnus formula over water (Alduchov and Eskridge
/// 1996: e_s = 6.1094 exp(17.625 T / (T + 243.04)) hPa), the pressure of the bare place, the wind
/// from the north [unverified] with gusts equal to the mean, precipitation split by the rule of the
/// daily ground (`we_sim::sky::rain_and_snow`).
pub fn sample_hour(
    w: &we_sim::oracles::WeatherSample,
    sun_elev_deg: f64,
    pressure_hpa: f64,
) -> WeatherHour {
    let t = if w.air_c.is_finite() { w.air_c } else { 10.0 };
    let rh = if w.rh.is_finite() {
        w.rh.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let es = 6.1094 * we_core::math::exp(17.625 * t / (t + 243.04));
    let (rain_mm, snow_mm) = we_sim::sky::rain_and_snow(w);
    let wind = if w.wind_m_s.is_finite() {
        w.wind_m_s.max(0.0)
    } else {
        0.0
    };
    WeatherHour {
        temp_c: t,
        vapor_hpa: rh * es,
        pressure_hpa,
        wind_ms: wind,
        wind_from_deg: 0.0,
        gust_ms: wind,
        cloud: if w.cloud.is_finite() {
            w.cloud.clamp(0.0, 1.0)
        } else {
            0.5
        },
        fog: w.fog,
        rain_mm,
        snow_mm,
        sun_elev_deg: if sun_elev_deg.is_finite() {
            sun_elev_deg
        } else {
            0.0
        },
        second_sun: None,
        rh: Some(rh),
        feels_like_c: None,
    }
}

/// The outside point of an hour of weather with the sky's illuminance (w3 3.6.1), on open earth in
/// the state `ground` (`we_sim::sky::outside_ground`, the rule of the daily body environment too),
/// inclined by `slope_deg` (degrees, clamped to 0..=90). A None slope is a bare world without a
/// planet model: it has no terrain, so its ground is level by definition; a world with a planet
/// passes the slope it has. The rain of the hour alone never makes mud (s01 3.9): the caller reports
/// `ground.mud_unknown` as the gap `we_sim::sky::MUD_GAP`. A contract point must name a surface, so
/// one nothing tells of is `Dry`, the start of the s09 3.16 rule; the caller reports
/// `ground.snow_unknown` (the snowpack of the site, `HazardState::swe_mm`, is unknown and the weather
/// window does not decide) as the gap `we_sim::sky::SNOW_GAP`, so that this `Dry` does not pass for a
/// known one. The footing is the one `ground_at` gave the level ground; a slope a walker slips on
/// makes it poor.
pub fn outside_point(
    h: &WeatherHour,
    lux: f64,
    ground: OutsideGround,
    slope_deg: Option<f64>,
) -> EnvPoint {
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
    let surface = ground.surface.unwrap_or(Surface::Dry);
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
            footing: footing_on_slope(ground.footing, slope_deg, surface),
            slope_deg,
            surface,
            snow_we_mm: ground.snow_we_mm,
        },
        cover: Vec::new(),
        indoors: false,
        heat_sources: Vec::new(),
        gust_ms: h.gust_ms.max(h.wind_ms).max(0.0),
        cloud: h.cloud.clamp(0.0, 1.0),
        fog: h.fog,
        humidity: h.rh.map(|r| r.clamp(0.0, 1.0)),
        feels_like_c: h.feels_like_c,
        sun_elev_deg: Some(h.day_elev_deg()),
        smoke: None,
    }
}

/// `footing`, or poor when a walker slips on earth with this surface at this slope (s09 3.16).
fn footing_on_slope(footing: Footing, slope_deg: f64, surface: Surface) -> Footing {
    if slope_slips(slope_deg, surface, GroundKind::Earth, false) {
        worst(footing, Footing::Poor)
    } else {
        footing
    }
}

/// The ground under water of a depth above 0 (s09 3.16): the surface is the water whatever lies on
/// the land around, and water deeper than the ankle makes the footing poor.
fn under_water(land: &GroundAt, wade: WadeLevel) -> GroundAt {
    let footing = match wade {
        WadeLevel::Dry | WadeLevel::Ankle => Footing::Good,
        WadeLevel::Knee | WadeLevel::Waist | WadeLevel::Chest | WadeLevel::Swim => Footing::Poor,
    };
    GroundAt {
        footing: footing_on_slope(footing, land.slope_deg, Surface::ShallowWater),
        surface: Surface::ShallowWater,
        ..land.clone()
    }
}

/// The point inside the place (w3 3.6.1): outdoors it is the outside point (plus the water of a
/// water place, which is then the ground stood on); indoors there is no wind and no precipitation (its air is told by
/// `in_room`), the natural light is the outside light times the daylight factor, the floor is
/// dry and good. The day predicate stays the outside one (one formula of day for the whole engine).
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
        if let Some(w) = water.as_ref().filter(|w| w.depth_m > 0.0) {
            e.ground = under_water(&out.ground, w.wade);
        }
        e.water = water;
    }
    e
}

/// The air of a room at an indoor point, as every body, act and thing under this roof has it (`we_sim::air::air_at`).
pub fn in_room(e: &mut EnvPoint, air: &we_contracts::body::BodyEnv) {
    let Some(c) = air.air_c.filter(|c| c.is_finite() && e.indoors) else {
        return;
    };
    e.air_c = c;
    e.feels_like_c = Some(c);
    e.humidity = air.rh.map(|r| r.clamp(0.0, 1.0)).or(e.humidity);
}

/// Flood water over a point, out of doors or on a floor. It is the ground stood on when it is deeper than the water of the place.
pub fn flood_point(e: &mut EnvPoint, flood: WaterAt) {
    if e.water.as_ref().is_some_and(|w| w.depth_m >= flood.depth_m) {
        return;
    }
    e.ground = under_water(&e.ground, flood.wade);
    e.water = Some(flood);
}

/// The weather window of the water temperature (w3 3.16 `temp_of`): hours needed `W`, chunk
/// `q = max(1, ceil(W / 8))`, first hour `start = (hour div q) * q - W`; the series runs from
/// `start` to `hour` inclusive, so it has between W+1 and W+q rows and depends only on the hour,
/// the depth and `pressure_hpa`. That is the mean pressure of the point (`Site::p_s_hpa` of the weather),
/// not that of an hour: in thin air the water follows the weather more slowly and `W` is longer.
pub fn temp_window(hour: i64, depth_m: f64, pressure_hpa: f64) -> (i64, u32) {
    let w = hours_needed(depth_m, pressure_hpa);
    let q = i64::from(w.div_ceil(8).max(1));
    ((hour.div_euclid(q)) * q - i64::from(w), w)
}

/// Integrates the water temperature over the rows of a window (w3 3.16): each hour of weather with the
/// starlight of its own hour over that of the Earth.
pub fn water_temp_of(rows: &[(WeatherHour, f64)], depth_m: f64) -> Result<WaterTempState, String> {
    let mut s = WaterTempState::default();
    for (r, flux) in rows {
        s.step_hour(r, depth_m, *flux).map_err(|e| e.to_string())?;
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
/// else the nearest wet sample of the street grid, then of the district grid, then the river within a walk; None -> gap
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
    // The river itself, narrower than the grids: people of a town over its floods walk down to it.
    let n = planet.river_beside(lat, lon)?;
    let walk = n.dist_km - n.width_m / 2000.0;
    (walk <= we_society::geo::DAILY_WALK_KM)
        .then(|| wet(n.lat, n.lon))
        .flatten()
}

/// The water at a water place (w3 3.16 `with_temp`): depth and flow of the hydrology, the
/// temperature from the integrated window (None with a gap code when the window or the depth is
/// missing). `pressure_hpa` is the one of `temp_window`: the hours a gap names are those of that window.
pub fn water_here(
    h: &Hydro,
    temp: Option<&WaterTempState>,
    height_m: f64,
    law: &we_planet::ChannelLaw,
    pressure_hpa: f64,
) -> Option<WaterAt> {
    let cell = WaterCell::default();
    we_environ::water::water_at(
        &cell,
        h,
        temp,
        height_m,
        we_contracts::env::SWIM_DEPTH_FRAC,
        law,
        pressure_hpa,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Open earth on which the weather window shows no snow, ice or mud.
    const BARE: OutsideGround = OutsideGround {
        surface: None,
        footing: Footing::Good,
        snow_we_mm: 0.0,
        mud_unknown: false,
        snow_unknown: false,
    };

    /// The hour of a scene and the ground of the daily tick split a sample alike, broken numbers too:
    /// an unknown air temperature is the hour's mild 10 C, so its precipitation is rain.
    #[test]
    fn the_hour_of_a_sample_has_the_rain_and_snow_of_the_daily_ground() {
        for (air_c, precip_mm_h, snow_mm_h, want) in [
            (0.1, 2.0, 0.0, (2.0, 0.0)),
            (0.0, 2.0, 0.0, (0.0, 2.0)),
            (1.0, 2.0, 0.5, (1.5, 0.5)),
            (-1.0, 2.0, 0.5, (1.5, 0.5)),
            (-1.0, 2.0, 3.0, (0.0, 2.0)),
            (f64::NAN, 2.0, 0.0, (2.0, 0.0)),
            (f64::NEG_INFINITY, 2.0, 0.0, (2.0, 0.0)),
            (-1.0, f64::NAN, 0.0, (0.0, 0.0)),
            (5.0, f64::INFINITY, 0.0, (0.0, 0.0)),
        ] {
            let w = we_sim::oracles::WeatherSample {
                air_c,
                rh: 0.8,
                wind_m_s: 3.0,
                cloud: 0.5,
                precip_mm_h,
                snow_mm_h,
                fog: false,
            };
            let h = sample_hour(&w, 30.0, 700.0);
            assert_eq!(h.pressure_hpa, 700.0, "the air of the place");
            assert_eq!((h.rain_mm, h.snow_mm), want, "{w:?}");
            assert_eq!(we_sim::sky::rain_and_snow(&w), want, "{w:?}");
        }
    }

    #[test]
    fn indoors_takes_the_daylight_factor_and_keeps_the_day() {
        let h = WeatherHour::calm(12.0, 30.0);
        let out = outside_point(&h, 20_000.0, BARE, None);
        assert!(out.is_day && !out.indoors);
        let inner = inside_point(&out, Light::Indoor, None);
        assert!(inner.indoors && inner.is_day);
        assert!((inner.lux - 20_000.0 * DF_INNER).abs() < 1e-9);
        assert_eq!(inner.wind_ms, 0.0);
        let win = inside_point(&out, Light::Window, None);
        assert!((win.lux - 400.0).abs() < 1e-9);
        let night = outside_point(&WeatherHour::calm(5.0, -30.0), 0.002, BARE, None);
        assert!(!night.is_day);
    }

    #[test]
    fn the_humidity_of_a_point_is_a_share() {
        use we_contracts::validate::Record;
        let mut h = WeatherHour::calm(12.0, 30.0);
        h.rh = Some(0.6);
        let out = outside_point(&h, 20_000.0, BARE, None);
        for e in [&out, &inside_point(&out, Light::Indoor, None)] {
            assert_eq!(e.humidity, Some(0.6));
            assert_eq!(
                e.body_env(None).rh,
                Some(0.6),
                "the body breathes the same air"
            );
            assert!(e.check().is_ok(), "{:?}", e.check());
        }
        h.rh = None;
        assert_eq!(
            outside_point(&h, 20_000.0, BARE, None).humidity,
            None,
            "unknown stays unknown"
        );
    }

    #[test]
    fn the_slope_of_the_site_is_the_ground_outdoors_only() {
        let h = WeatherHour::calm(12.0, 30.0);
        let out = outside_point(&h, 20_000.0, BARE, Some(12.0));
        assert_eq!(
            (out.ground.slope_deg, out.ground.surface),
            (12.0, Surface::Dry)
        );
        let outdoors = inside_point(&out, Light::Outdoor, None);
        assert_eq!(outdoors.ground.slope_deg, 12.0);
        assert_eq!(outdoors.body_env(None).slope_deg, Some(12.0));
        for light in [Light::Window, Light::Indoor] {
            let floor = inside_point(&out, light, None);
            assert_eq!(floor.ground.slope_deg, 0.0, "a floor is level");
            assert_eq!(floor.body_env(None).slope_deg, Some(0.0));
        }
        assert_eq!(
            outside_point(&h, 20_000.0, BARE, None).ground.slope_deg,
            0.0,
            "a bare world has no terrain"
        );
        assert_eq!(
            outside_point(&h, 20_000.0, BARE, Some(120.0))
                .ground
                .slope_deg,
            90.0
        );
    }

    /// The point and `ground_at` (s09 3.16) name the same footing for the same ground and slope: any
    /// lying snow is poor, however thin.
    #[test]
    fn the_footing_of_a_point_is_the_one_of_ground_at() {
        use we_environ::cell::CellClimate;
        use we_environ::ground::{ground_at, GroundCell, GroundCtx};
        let report = |swe_mm: f64, rain_mm: f64, air_c: f64, slope_deg: f64| {
            let mut climate = CellClimate::default();
            climate.snow.swe_mm = swe_mm;
            climate.rain.push(rain_mm);
            let cell = GroundCell {
                slope_deg: Some(slope_deg),
                ..GroundCell::default()
            };
            let ctx = GroundCtx {
                water_depth_m: 0.0,
                height_m: 1.71,
                swim_frac: we_contracts::env::SWIM_DEPTH_FRAC,
                air_c: Some(air_c),
                indoors: false,
                mud_rain_mm: Some(5.0),
            };
            ground_at(&cell, &climate, &ctx).at
        };
        let (dry, snow, mud, ice) = (Surface::Dry, Surface::Snow, Surface::Mud, Surface::Ice);
        for (swe_mm, rain_mm, air_c, slope_deg, want) in [
            (0.0, 0.0, 10.0, 0.0, (dry, Footing::Good)),
            // Dry earth holds a walker up to about 15.3 degrees.
            (0.0, 0.0, 10.0, 12.0, (dry, Footing::Good)),
            (0.0, 0.0, 10.0, 20.0, (dry, Footing::Poor)),
            (0.01, 0.0, -5.0, 0.0, (snow, Footing::Poor)),
            (0.5, 0.0, -5.0, 0.0, (snow, Footing::Poor)),
            (20.0, 0.0, -5.0, 12.0, (snow, Footing::Poor)),
            (0.0, 6.0, 10.0, 0.0, (mud, Footing::Poor)),
            (0.0, 6.0, 10.0, 12.0, (mud, Footing::Poor)),
            (0.0, 1.0, -2.0, 0.0, (ice, Footing::Ice)),
            (0.0, 1.0, -2.0, 12.0, (ice, Footing::Ice)),
        ] {
            let level = report(swe_mm, rain_mm, air_c, 0.0);
            let state = OutsideGround {
                surface: (level.surface != dry).then_some(level.surface),
                footing: level.footing,
                snow_we_mm: level.snow_we_mm,
                ..BARE
            };
            let h = WeatherHour::calm(air_c, 30.0);
            let got = outside_point(&h, 20_000.0, state, Some(slope_deg)).ground;
            assert_eq!(
                (got.surface, got.footing),
                want,
                "{swe_mm} {rain_mm} {air_c} {slope_deg}"
            );
            assert_eq!(got, report(swe_mm, rain_mm, air_c, slope_deg));
        }
        let level = outside_point(&WeatherHour::calm(10.0, 30.0), 20_000.0, BARE, None).ground;
        assert_eq!(
            (level.surface, level.footing),
            (dry, Footing::Good),
            "a bare world"
        );
    }

    /// s01 3.9: without `env.mud_rain_mm` rain never makes mud, however much falls in the hour.
    #[test]
    fn the_rain_of_the_hour_makes_no_mud_of_its_own() {
        for rain_mm in [0.01, 2.0, 50.0] {
            let mut h = WeatherHour::calm(10.0, 30.0);
            h.rain_mm = rain_mm;
            let undecided = OutsideGround {
                mud_unknown: true,
                ..BARE
            };
            let e = outside_point(&h, 20_000.0, undecided, None);
            assert_eq!(e.rain_mm, rain_mm);
            assert_eq!(
                (e.ground.surface, e.ground.footing),
                (Surface::Dry, Footing::Good),
                "{rain_mm} mm"
            );
        }
    }

    #[test]
    fn the_ground_of_a_water_place_is_the_water() {
        use we_contracts::env::{wade_level, SWIM_DEPTH_FRAC};
        use we_contracts::keys::PropKey;
        let water = |depth_m: f64| WaterAt {
            depth_m,
            flow_ms: 0.2,
            flow_to: Some(Compass::new(90.0)),
            temp_c: Some(12.0),
            temp_gap: None,
            temp_hours_needed: None,
            bottom: PropKey::new("gravel").unwrap(),
            kind: PropKey::new("river").unwrap(),
            wade: wade_level(depth_m, 1.71, SWIM_DEPTH_FRAC).unwrap(),
            lake_depth_m: None,
            temp_window_full: true,
        };
        let h = WeatherHour::calm(12.0, 30.0);
        let ground = |depth_m: f64, land: OutsideGround, slope: f64, light: Light| {
            let out = outside_point(&h, 20_000.0, land, Some(slope));
            let e = inside_point(&out, light, Some(water(depth_m)));
            assert_eq!(
                e.body_env(None).surface,
                Some(e.ground.surface),
                "the body stands on it"
            );
            (e.ground.surface, e.ground.footing)
        };
        let wet = Surface::ShallowWater;
        assert_eq!(
            ground(0.6, BARE, 0.0, Light::Outdoor),
            (wet, Footing::Poor),
            "knee deep"
        );
        assert_eq!(
            ground(1.6, BARE, 0.0, Light::Outdoor),
            (wet, Footing::Poor),
            "swimming"
        );
        assert_eq!(
            ground(0.05, BARE, 0.0, Light::Outdoor),
            (wet, Footing::Good),
            "ankle deep"
        );
        // The wet bottom holds a walker up to about 5.4 degrees, dry earth would hold at 10.
        assert_eq!(
            ground(0.05, BARE, 10.0, Light::Outdoor),
            (wet, Footing::Poor)
        );
        // The ice of the land around is not in the water.
        let ice = OutsideGround {
            surface: Some(Surface::Ice),
            footing: Footing::Ice,
            ..BARE
        };
        assert_eq!(ground(0.05, ice, 0.0, Light::Outdoor), (wet, Footing::Good));
        // No water at the point, or a floor above it: the ground stays what it was.
        assert_eq!(
            ground(0.0, ice, 0.0, Light::Outdoor),
            (Surface::Ice, Footing::Ice)
        );
        assert_eq!(
            ground(0.6, BARE, 0.0, Light::Indoor),
            (Surface::Dry, Footing::Good)
        );
    }

    #[test]
    fn the_window_depends_only_on_hour_depth_and_pressure() {
        for (depth, hpa) in [(0.5, 1013.25), (2.0, 1013.25), (8.0, 1013.25), (2.0, 300.0)] {
            let w = i64::from(hours_needed(depth, hpa));
            let q = (w + 7) / 8;
            let q = q.max(1);
            for hour in [0i64, 1, 17, 1000, 1001] {
                let (start, ww) = temp_window(hour, depth, hpa);
                assert_eq!(i64::from(ww), w);
                let len = hour - start + 1;
                assert!(len > w && len <= w + q, "len {len} w {w} q {q}");
                // The next hour inside the same chunk keeps the start: one more row.
                let (s2, _) = temp_window(hour + 1, depth, hpa);
                if (hour + 1).div_euclid(q) == hour.div_euclid(q) {
                    assert_eq!(s2, start);
                }
            }
        }
    }

    /// In thin air the water follows the weather more slowly: the window of that air fills, the one of the
    /// reference air does not, and a gap names the hours of the place.
    #[test]
    fn the_window_of_a_place_with_thin_air_fills() {
        let (depth, thin, reference) = (0.5, 253.0, we_environ::weather::P0_HPA);
        let mut row = WeatherHour::calm(5.0, -10.0);
        row.vapor_hpa = 6.1;
        row.wind_ms = 1.3;
        row.pressure_hpa = thin;
        for hour in 0..60 {
            let over = |hpa: f64| {
                let (start, _) = temp_window(hour, depth, hpa);
                water_temp_of(
                    &vec![(row.clone(), 1.0); (hour - start + 1) as usize],
                    depth,
                )
                .unwrap()
            };
            assert!(over(thin).valid_c().is_some(), "hour {hour}");
            assert_eq!(over(reference).valid_c(), None, "hour {hour}");
        }
        let lake = Hydro {
            kind: Some(we_environ::water::WaterKind::Lake),
            lake_depth_m: Some(depth),
            depth_m: Some(depth),
            ..Hydro::default()
        };
        let law = we_planet::ChannelLaw::earth();
        let w = water_here(&lake, None, 1.7, &law, thin).unwrap();
        assert_eq!(w.temp_hours_needed, Some(hours_needed(depth, thin)));
    }

    #[test]
    fn chunked_integration_equals_one_pass() {
        let rows: Vec<(WeatherHour, f64)> = (0..200)
            .map(|i| {
                (
                    WeatherHour::calm(5.0 + (i % 24) as f64 * 0.5, (i % 24) as f64 * 5.0 - 40.0),
                    1.0,
                )
            })
            .collect();
        let one = water_temp_of(&rows, 1.5).unwrap();
        let mut s = WaterTempState::default();
        for c in rows.chunks(7) {
            for r in c {
                s.step_hour(&r.0, 1.5, r.1).unwrap();
            }
        }
        assert_eq!(one, s);
        assert!(water_temp_of(&rows, -1.0).is_err());
    }

    /// The starlight of each hour warms the water in that hour, not the light of the present in all of them.
    #[test]
    fn the_water_remembers_the_light_of_its_hours() {
        let (dim, bright) = (0.592, 2.041);
        let run = |flux: &dyn Fn(f64) -> f64| {
            let rows: Vec<(WeatherHour, f64)> = (0..200)
                .map(|i| {
                    (
                        WeatherHour::calm(
                            5.0 + (i % 24) as f64 * 0.5,
                            (i % 24) as f64 * 5.0 - 40.0,
                        ),
                        flux(f64::from(i) / 199.0),
                    )
                })
                .collect();
            water_temp_of(&rows, 1.5).unwrap().t_c.unwrap()
        };
        let falling = run(&|x| bright + (dim - bright) * x);
        let rising = run(&|x| dim + (bright - dim) * x);
        let (cold, warm) = (run(&|_| dim), run(&|_| bright));
        assert!(
            rising > falling,
            "the last hours weigh most: {rising} {falling}"
        );
        for t in [falling, rising] {
            assert!(cold < t && t < warm, "{cold} < {t} < {warm}");
        }
    }

    /// A flood stands on the floor of a room too, and the deeper water of a place wins.
    #[test]
    fn a_flood_is_the_ground_stood_on() {
        use we_contracts::keys::PropKey;
        let flood = |depth_m: f64| WaterAt {
            depth_m,
            flow_ms: 0.5,
            flow_to: None,
            temp_c: Some(8.0),
            temp_gap: None,
            temp_hours_needed: None,
            bottom: PropKey::new("unknown").unwrap(),
            kind: PropKey::new("flood").unwrap(),
            wade: we_contracts::env::wade_level(depth_m, 1.71, we_contracts::env::SWIM_DEPTH_FRAC)
                .unwrap(),
            lake_depth_m: None,
            temp_window_full: true,
        };
        let out = outside_point(&WeatherHour::calm(12.0, 30.0), 20_000.0, BARE, None);
        for light in [Light::Outdoor, Light::Indoor] {
            let mut e = inside_point(&out, light, None);
            flood_point(&mut e, flood(0.6));
            assert_eq!(
                (e.ground.surface, e.ground.footing),
                (Surface::ShallowWater, Footing::Poor)
            );
            assert_eq!(e.water.as_ref().map(|w| w.depth_m), Some(0.6));
            flood_point(&mut e, flood(0.2));
            assert_eq!(
                e.water.as_ref().map(|w| w.depth_m),
                Some(0.6),
                "the deeper water stays"
            );
        }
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
