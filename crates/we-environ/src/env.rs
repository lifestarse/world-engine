//! The environment at a point (s09 2.7, 2.9, 2.10): light (sky, canopy, daylight indoors, flames), air, wind,
//! wetness, water, footing, heat sources and smoke, assembled into the contracts' EnvPoint.

use crate::cell::CellClimate;
use crate::error::{fin, nonneg, EnvResult};
use crate::fire::radiant::{source_effects, SourceAt};
use crate::fire::smoke::{smoke_at, Plume};
use crate::ground::{ground_at, GroundCell, GroundCtx};
use crate::water::{water_at_pressure, Hydro, WaterCell};
use crate::weather::WeatherHour;
use serde::{Deserialize, Serialize};
use we_contracts::env::{CoverObj, EnvPoint, SmokeAt, SWIM_DEPTH_FRAC};
use we_core::math;
use we_core::units::Compass;
use we_planet::ChannelLaw;
use we_sky::light::{is_day, lux_outdoor, SkyView};

/// Beer-Lambert extinction of light under a canopy: T = exp(-k LAI), k = 0.5 for a spherical leaf angle
/// distribution (Monsi & Saeki 1953; Campbell & Norman 1998).
pub const CANOPY_K: f64 = 0.5;

/// Canopy transmittance of a leaf area index.
pub fn canopy_transmittance(lai: f64) -> f64 {
    math::exp(-CANOPY_K * lai.max(0.0))
}

/// Indoor facts of a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Indoors {
    /// Daylight factor of the room (daylight::of_build), 0..1.
    pub daylight_factor: f64,
    /// Room air temperature; None = the outdoor air.
    pub air_c: Option<f64>,
    /// Smoke in the room (building fire), if any.
    pub smoke: Option<SmokeAt>,
}

/// Everything env_of needs about one point and the body standing there.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvCtx<'a> {
    pub weather: &'a WeatherHour,
    pub sky: &'a SkyView,
    pub climate: &'a CellClimate,
    pub ground: &'a GroundCell,
    /// Water at the point and its body.
    pub water: Option<(&'a WaterCell, &'a Hydro)>,
    pub indoors: Option<Indoors>,
    /// Leaf area index over the point (0 = open sky).
    pub lai: f64,
    pub cover: Vec<CoverObj>,
    pub sources: Vec<SourceAt>,
    pub plumes: Vec<Plume>,
    /// Scene position, m (for plumes).
    pub xy: (f64, f64),
    pub height_m: f64,
    pub bsa_m2: f64,
    pub mud_rain_mm: Option<f64>,
    pub law: ChannelLaw,
}

/// The environment at a point.
pub fn env_of(c: &EnvCtx<'_>) -> EnvResult<EnvPoint> {
    let w = c.weather;
    w.check()?;
    nonneg(c.height_m, "height_m")?;
    let sky_lux = lux_outdoor(c.sky, w.cloud, w.fog)?;
    let outdoor_lux = sky_lux * canopy_transmittance(c.lai);
    let heat = source_effects(&c.sources, c.bsa_m2)?;
    let flame_lux: f64 = heat.iter().map(|h| h.lux).sum();
    let inside = c.indoors.as_ref();
    // natural light (s09 3.16): outdoor lux under the canopy, or times the daylight factor indoors; flames excluded
    let natural = match inside {
        Some(i) => outdoor_lux * fin(i.daylight_factor, "daylight_factor")?.clamp(0.0, 1.0),
        None => outdoor_lux,
    };
    let lux = natural + flame_lux;
    let water = if inside.is_some() {
        None
    } else {
        c.water.and_then(|(cell, h)| {
            water_at_pressure(
                cell,
                h,
                c.climate.water.as_ref(),
                c.height_m,
                SWIM_DEPTH_FRAC,
                &c.law,
                w.pressure_hpa,
            )
        })
    };
    let air_c = inside.and_then(|i| i.air_c).unwrap_or(w.temp_c);
    let gctx = GroundCtx {
        water_depth_m: water.as_ref().map_or(0.0, |x| x.depth_m),
        height_m: c.height_m,
        swim_frac: SWIM_DEPTH_FRAC,
        air_c: Some(air_c),
        indoors: inside.is_some(),
        mud_rain_mm: c.mud_rain_mm,
    };
    let ground = ground_at(c.ground, c.climate, &gctx).at;
    let smoke = match inside {
        Some(i) => i.smoke.clone(),
        None if !c.plumes.is_empty() => Some(smoke_at(
            &c.plumes,
            c.xy,
            w.wind_ms,
            w.wind_from_deg,
            w.temp_c,
            w.pressure_hpa,
        )),
        None => None,
    };
    let out = inside.is_none();
    Ok(EnvPoint {
        air_c,
        wind_ms: if out { w.wind_ms } else { 0.0 },
        wind_from: Compass::new(w.wind_from_deg),
        rain_mm: if out { w.rain_mm } else { 0.0 },
        snow_mm: if out { w.snow_mm } else { 0.0 },
        lux,
        is_day: is_day(natural)?,
        water,
        ground,
        cover: c.cover.clone(),
        indoors: !out,
        heat_sources: heat,
        gust_ms: if out { w.gust_ms } else { 0.0 },
        cloud: w.cloud,
        fog: w.fog,
        humidity: w.rh,
        feels_like_c: if out { w.feels_like_c } else { None },
        sun_elev_deg: Some(w.sun_elev_deg),
        smoke,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::water::WaterKind;
    use we_contracts::scales::{Footing, WadeLevel};
    use we_sky::light::sky_of_sun_elevation;

    fn base<'a>(
        w: &'a WeatherHour,
        sky: &'a SkyView,
        cl: &'a CellClimate,
        g: &'a GroundCell,
    ) -> EnvCtx<'a> {
        EnvCtx {
            weather: w,
            sky,
            climate: cl,
            ground: g,
            water: None,
            indoors: None,
            lai: 0.0,
            cover: Vec::new(),
            sources: Vec::new(),
            plumes: Vec::new(),
            xy: (0.0, 0.0),
            height_m: 1.71,
            bsa_m2: 1.8,
            mud_rain_mm: Some(5.0),
            law: ChannelLaw::earth(),
        }
    }

    #[test]
    fn day_night_indoors_canopy() {
        let w = WeatherHour::calm(15.0, 40.0);
        let sky = sky_of_sun_elevation(40.0, 1.0).unwrap();
        let (cl, g) = (CellClimate::default(), GroundCell::default());
        let open = env_of(&base(&w, &sky, &cl, &g)).unwrap();
        assert!(open.is_day && open.lux > 10_000.0 && !open.indoors);
        assert_eq!(open.ground.footing, Footing::Good);
        let mut c = base(&w, &sky, &cl, &g);
        c.lai = 4.0;
        let forest = env_of(&c).unwrap();
        assert!((forest.lux / open.lux - math::exp(-2.0)).abs() < 1e-9);
        let mut c = base(&w, &sky, &cl, &g);
        c.indoors = Some(Indoors {
            daylight_factor: 0.0137,
            air_c: Some(18.0),
            smoke: None,
        });
        let room = env_of(&c).unwrap();
        assert!(room.indoors && room.wind_ms == 0.0 && room.air_c == 18.0);
        assert!((room.lux - open.lux * 0.0137).abs() < 1e-6);
        let mut c = base(&w, &sky, &cl, &g);
        c.indoors = Some(Indoors {
            daylight_factor: 0.0,
            air_c: Some(18.0),
            smoke: None,
        });
        c.sources = vec![SourceAt::new("candle", 1.0, crate::fire::radiant::CANDLE_W)];
        let dark_room = env_of(&c).unwrap();
        assert!(
            !dark_room.is_day,
            "a windowless room is not day at noon, even by candlelight"
        );
        let night_w = WeatherHour::calm(5.0, -20.0);
        let night = sky_of_sun_elevation(-20.0, 1.0).unwrap();
        let mut c = base(&night_w, &night, &cl, &g);
        c.sources = vec![SourceAt::new("candle", 1.0, crate::fire::radiant::CANDLE_W)];
        let e = env_of(&c).unwrap();
        assert!(!e.is_day);
        assert!(e.lux >= 1.0 && e.heat_sources.len() == 1);
    }

    #[test]
    fn water_and_smoke() {
        let w = WeatherHour::calm(15.0, 40.0);
        let sky = sky_of_sun_elevation(40.0, 1.0).unwrap();
        let (cl, g) = (CellClimate::default(), GroundCell::default());
        let cell = WaterCell {
            depth_m: Some(0.6),
            ..Default::default()
        };
        let h = Hydro {
            kind: Some(WaterKind::Lake),
            lake_depth_m: Some(5.0),
            ..Default::default()
        };
        let mut c = base(&w, &sky, &cl, &g);
        c.water = Some((&cell, &h));
        c.plumes = vec![Plume::of_burn((-50.0, 0.0), 0.05, 1.0)];
        let mut w2 = w.clone();
        w2.wind_ms = 3.0;
        w2.wind_from_deg = 270.0;
        c.weather = &w2;
        let e = env_of(&c).unwrap();
        let wa = e.water.expect("water here");
        assert_eq!(wa.wade, WadeLevel::Knee);
        let smoke = e.smoke.unwrap();
        assert!(smoke.g_m3 > 0.0);
        // the same plume in half the air: the same soot, twice the share of CO, and a longer water window
        let mut thin = w2.clone();
        thin.pressure_hpa = w2.pressure_hpa / 2.0;
        let mut c2 = c.clone();
        c2.weather = &thin;
        let t = env_of(&c2).unwrap();
        let s2 = t.smoke.unwrap();
        assert_eq!(s2.g_m3, smoke.g_m3);
        assert!(
            (s2.co_ppm.unwrap() - 2.0 * smoke.co_ppm.unwrap()).abs() < 1e-9 * s2.co_ppm.unwrap()
        );
        assert!(t.water.unwrap().temp_hours_needed > wa.temp_hours_needed);
    }
}
