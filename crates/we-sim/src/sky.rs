//! Sky, light and weather glue (w1 3.27): sun elevation and day phase per site from the planet
//! model, outdoor light under cloud, and the outdoor body environment for the daily tick.
//! Time convention: the sky system is queried with seconds since the world epoch
//! (`Epoch::seconds`, exact differences, w1 3.1).
use crate::oracles::{WeatherSample, WorldOracles};
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use we_contracts::body::BodyEnv;
use we_contracts::env::SWIM_DEPTH_FRAC;
use we_contracts::scales::{Footing, Surface};
use we_core::id::SiteId;
use we_core::math;
use we_core::time::Instant;
use we_environ::cell::CellClimate;
use we_environ::ground::{ground_at, FootingReason, GroundCell, GroundCtx};
use we_environ::weather::MOIST_H;

/// Sun above this elevation = day (USNO: disc radius 16' + refraction 34'), degrees (s10 4.7).
pub const DAY_ELEV_DEG: f64 = -0.833;
/// Civil twilight limit, degrees.
pub const TWILIGHT_ELEV_DEG: f64 = -6.0;

/// Phase of the day at a point.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayPhase {
    Day,
    Twilight,
    Night,
}

/// Day phase from the sun's elevation.
pub fn phase_of(elev_deg: f64) -> DayPhase {
    if elev_deg >= DAY_ELEV_DEG {
        DayPhase::Day
    } else if elev_deg >= TWILIGHT_ELEV_DEG {
        DayPhase::Twilight
    } else {
        DayPhase::Night
    }
}

/// Sun elevation in degrees at a point and instant; None without a planet model (never a default sky).
pub fn sun_elevation(st: &WorldState, or: &WorldOracles, lat: f64, lon: f64, at: Instant) -> Option<f64> {
    let m = or.model.as_ref()?;
    we_sky::sky::sun_at(&m.sky, lat, lon, st.epoch.seconds(at)).ok().map(|s| s.altitude_deg)
}

/// Day phase at a site; None when the sky is unknown.
pub fn day_phase(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<DayPhase> {
    let s = st.sites.get(site)?;
    sun_elevation(st, or, s.lat, s.lon, at).map(phase_of)
}

/// Outdoor horizontal illuminance in lux from the sun's elevation and cloud cover \[NEW\] \[unverified\]:
/// clear-sky daylight 105 000 lx x sin(h)^1.2, the Kasten & Czeplak (1980) cloud factor
/// 1 - 0.75 N^3.4, and a log-linear twilight from 400 lx at 0 deg through 3.4 lx at -6 deg
/// (civil twilight, s10 4.7) down to 0.001 lx at -18 deg (starlight).
pub fn lux_outdoor(elev_deg: f64, cloud: f64) -> f64 {
    let n = cloud.clamp(0.0, 1.0);
    let k = 1.0 - 0.75 * math::powf(n, 3.4);
    let base = if elev_deg > 0.0 {
        let day = 105_000.0 * math::powf(math::sin(elev_deg.to_radians()), 1.2);
        day.max(400.0)
    } else if elev_deg >= -6.0 {
        let f = -elev_deg / 6.0;
        math::powf(10.0, math::log10(400.0) + f * (math::log10(3.4) - math::log10(400.0)))
    } else if elev_deg >= -18.0 {
        let f = (-elev_deg - 6.0) / 12.0;
        math::powf(10.0, math::log10(3.4) + f * (math::log10(0.001) - math::log10(3.4)))
    } else {
        0.001
    };
    base * k
}

/// Outdoor lux at a site: sun under cloud. None if sky or weather is unknown (w1 3.27).
pub fn lux_at(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<f64> {
    let s = st.sites.get(site)?;
    let elev = sun_elevation(st, or, s.lat, s.lon, at)?;
    let w = or.weather.as_ref()?.at(s.lat, s.lon, at)?;
    Some(lux_outdoor(elev, w.cloud))
}

/// \[NEW\] Terrain slope at a point, degrees 0..=90: the planet's own gradient over 1 km, the source and
/// scale of the we-cosmos surface sample. None without a planet model or where the gradient has no
/// value (an unknown slope is never level ground).
pub fn slope_deg(or: &WorldOracles, lat: f64, lon: f64) -> Option<f64> {
    let g = or.model.as_ref()?.planet.gradient(lat, lon, 1.0).ok()?;
    g.slope_deg.is_finite().then(|| g.slope_deg.clamp(0.0, 90.0))
}

/// \[NEW\] Rain and snow of a sample, mm/h water equivalent: the one split for every reader of a
/// `WeatherSample`. A `snow_mm_h` above 0 is the sample's own split. 0 means that it gives none (the
/// planet's weather always has a snow part at or below 0 C, so only constant and older saved samples
/// come without): then all of it is snow at or below 0 C and rain otherwise. Precipitation that is
/// not a finite number counts as none, and an air temperature that is not one is no frost.
pub fn rain_and_snow(w: &WeatherSample) -> (f64, f64) {
    let p = if w.precip_mm_h.is_finite() { w.precip_mm_h.max(0.0) } else { 0.0 };
    if w.snow_mm_h > 0.0 {
        let snow = w.snow_mm_h.min(p);
        (p - snow, snow)
    } else if w.air_c.is_finite() && w.air_c <= 0.0 {
        (0.0, p)
    } else {
        (p, 0.0)
    }
}

/// \[NEW\] What the weather of the last `MOIST_H` hours tells about open earth at a point.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct OutsideGround {
    /// Snow, ice or mud the window shows; None = unknown. Never `Dry`: snow older than the window may
    /// still lie, and no state of the snowpack is kept to rule it out.
    pub surface: Option<Surface>,
    /// Footing of that ground on the level (s09 3.16 `ground_at`); an unknown surface counts as dry
    /// earth here. The slope is the reader's to add (`we_environ::ground::slope_slips`).
    pub footing: Footing,
    /// Snow of the window that still lies, mm water equivalent: the least there is, older snow is unknown.
    pub snow_we_mm: f64,
    /// Rain fell on the earth and `env.mud_rain_mm` has no value, so whether it is mud is undecided
    /// (s01 3.9: never mud then, and a gap). The user of the ground records `MUD_GAP`.
    pub mud_unknown: bool,
    /// The surface is None and the window holds a sign that snow may lie: frost (older snow would not
    /// have melted), snow that a thaw reached, or an hour without a temperature. Without such a sign
    /// the surface is still None, but nothing speaks for snow. The user records `SNOW_GAP`.
    pub snow_unknown: bool,
}

/// Snow share of an hour's precipitation from which it is snow alone: the limit of the weather
/// engine's `precip_kind`. Its split never reaches 1 (a logistic of the wet bulb), so the little that
/// is left as rain in a snowfall does not wet the ground, or every snowfall in frost would be ice.
pub const SNOW_ALONE_SHARE: f64 = 0.9;

/// Gap code of `OutsideGround::mud_unknown`: the unset owner value (s01 3.9).
pub const MUD_GAP: &str = "env.mud_rain_mm";
/// Gap code of `OutsideGround::snow_unknown`: no state of the snowpack is kept (s09 3.16).
pub const SNOW_GAP: &str = "env.snow_cover";

/// \[NEW\] The open ground at a point (s09 3.16 `ground_at` on earth, over the `MOIST_H` hours that end
/// with the hour of `at`). None when the weather of that hour is unknown.
pub fn outside_ground(or: &WorldOracles, lat: f64, lon: f64, at: Instant) -> Option<OutsideGround> {
    let wx = or.weather.as_ref()?.as_ref();
    let now = wx.at(lat, lon, at)?;
    Some(ground_over(wx, lat, lon, at, &now, or.cfg.mud_rain_mm))
}

/// `outside_ground` with the sample `now` of `at` already read. Snow counts as lying while no hour
/// since its fall was above freezing; a thaw or an hour without a sample leaves its remainder unknown.
fn ground_over(wx: &dyn crate::oracles::WeatherOracle, lat: f64, lon: f64, at: Instant, now: &WeatherSample, mud_rain_mm: Option<f64>) -> OutsideGround {
    let mut cell = CellClimate::default();
    let mut snow_sign = false;
    for back in (0..MOIST_H as i64).rev() {
        let hour = if back == 0 { Some(*now) } else { wx.at(lat, lon, at.saturating_add(we_core::time::Span::minutes(-60 * back))) };
        let Some(w) = hour else {
            cell.snow.swe_mm = 0.0;
            snow_sign = true;
            continue;
        };
        let (rain, snow) = rain_and_snow(&w);
        cell.rain.push(if snow >= SNOW_ALONE_SHARE * (rain + snow) { 0.0 } else { rain });
        // Without a temperature a thaw is not ruled out.
        let warm = w.air_c.is_finite() && w.air_c > 0.0;
        let frost = w.air_c.is_finite() && !warm;
        cell.snow.swe_mm = if frost { cell.snow.swe_mm + snow } else { 0.0 };
        snow_sign |= !warm || snow > 0.0;
    }
    // Dry land: the body height only grades the depth of water.
    let ctx = GroundCtx { water_depth_m: 0.0, height_m: 0.0, swim_frac: SWIM_DEPTH_FRAC, air_c: Some(now.air_c).filter(|t| t.is_finite()), indoors: false, mud_rain_mm };
    let g = ground_at(&GroundCell::default(), &cell, &ctx);
    let surface = (g.at.surface != Surface::Dry).then_some(g.at.surface);
    OutsideGround { surface, footing: g.at.footing, snow_we_mm: g.at.snow_we_mm, mud_unknown: g.reasons.contains(&FootingReason::MudUnknown), snow_unknown: surface.is_none() && snow_sign }
}

/// Body environment outdoors from a weather sample and the light, the slope and the ground surface
/// at the point (None = unknown).
pub fn body_env(w: &WeatherSample, lux: Option<f64>, slope_deg: Option<f64>, surface: Option<Surface>) -> BodyEnv {
    BodyEnv {
        air_c: Some(w.air_c),
        rh: Some(w.rh.clamp(0.0, 1.0)),
        wind_m_s: Some(w.wind_m_s.max(0.0)),
        depth_m: Some(0.0),
        lux,
        slope_deg,
        surface,
        ..BodyEnv::default()
    }
}

/// The outside weather sample at a site alone, for callers that need no light and no ground
/// (`outside_env` also samples the terrain, the sun and the hours before).
pub fn outside_weather(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<WeatherSample> {
    let s = st.sites.get(site)?;
    or.weather.as_ref()?.at(s.lat, s.lon, at)
}

/// One outside weather sample for a site with the body environment it makes (w1 3.15 step 2, 3.27
/// `outside_env`). The environment keeps an undecided ground only as surface None: who spends minutes or
/// strength on that ground records the gap (`outside_ground`, `WorldOracles::road_mud_unknown` for a road).
pub fn outside_env(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<(WeatherSample, BodyEnv)> {
    outside_env_on(st, or, site, at, site_slope(st, or, site))
}

/// `outside_env` on the known terrain slope of the site.
fn outside_env_on(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant, slope_deg: Option<f64>) -> Option<(WeatherSample, BodyEnv)> {
    let s = st.sites.get(site)?;
    let wx = or.weather.as_ref()?.as_ref();
    let w = wx.at(s.lat, s.lon, at)?;
    let lux = sun_elevation(st, or, s.lat, s.lon, at).map(|e| lux_outdoor(e, w.cloud));
    let ground = ground_over(wx, s.lat, s.lon, at, &w, or.cfg.mud_rain_mm);
    Some((w, body_env(&w, lux, slope_deg, ground.surface)))
}

/// \[NEW\] Terrain slope at a site (`slope_deg`). It never changes, so a caller may keep it.
pub(crate) fn site_slope(st: &WorldState, or: &WorldOracles, site: SiteId) -> Option<f64> {
    st.sites.get(site).and_then(|s| slope_deg(or, s.lat, s.lon))
}

/// \[NEW\] The outside body environment of a site. Without weather only the terrain slope is known:
/// the one fallback for everybody who walks there (roads and scenes).
pub fn outside_body_env(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> BodyEnv {
    outside_body_env_on(st, or, site, at, site_slope(st, or, site))
}

/// `outside_body_env` on the known terrain slope of the site.
pub(crate) fn outside_body_env_on(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant, slope_deg: Option<f64>) -> BodyEnv {
    match outside_env_on(st, or, site, at, slope_deg) {
        Some((_, env)) => env,
        None => BodyEnv { slope_deg, ..BodyEnv::default() },
    }
}

/// Air temperature a hearth keeps in a dwelling through the cold season, C \[NEW\] \[unverified\]
/// (pre-industrial heated rooms: roughly 10-16 C).
pub const HEARTH_C: f64 = 14.0;
/// Air movement in a shut room, m/s, and the most a dwelling opened to the wind lets through
/// \[NEW\] \[unverified\].
pub const INDOOR_WIND_M_S: f64 = 0.1;
pub const VENT_WIND_M_S: f64 = 2.0;
/// Above this air temperature a dwelling is opened to the wind, C \[NEW\] \[unverified\].
pub const VENT_FROM_C: f64 = 24.0;
/// Heaviest clothing (with bedding) a person wears, clo \[NEW\] \[unverified\].
pub const CLO_MAX: f64 = 4.0;

/// \[NEW\] The environment of a person who lives the day in and around a dwelling (the daily body
/// tick, w1 3.15): see `shelter_at`. None when the weather is unknown.
pub fn sheltered_env(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<BodyEnv> {
    let s = st.sites.get(site)?;
    shelter_at(or.weather.as_ref()?.as_ref(), s.lat, s.lon, s.day_min, at)
}

/// \[NEW\] The air of a dwelling over the local day that ends at `at`: the mean outside air of four
/// samples a quarter of a day apart, never colder than a hearth keeps the room; still air in the
/// cold, the outside wind (up to `VENT_WIND_M_S`) through the open house in the heat; the mean
/// vapour pressure of the samples (a room holds the water of the air that fills it) as relative
/// humidity at the room's temperature.
pub fn shelter_at(wx: &dyn crate::oracles::WeatherOracle, lat: f64, lon: f64, day_min: u32, at: Instant) -> Option<BodyEnv> {
    let (air, wind, vap) = day_means(wx, lat, lon, day_min, at)?;
    Some(room(air, wind, vap))
}

/// Mean outside air (C), wind (m/s) and vapour pressure (kPa) of four samples a quarter of the
/// local day ending at `at` apart.
fn day_means(wx: &dyn crate::oracles::WeatherOracle, lat: f64, lon: f64, day_min: u32, at: Instant) -> Option<(f64, f64, f64)> {
    let day_min = i64::from(day_min.max(1));
    let (mut sum, mut wind, mut vap, mut n) = (0.0, 0.0, 0.0, 0.0);
    for k in 1..=4i64 {
        let t = at.saturating_add(we_core::time::Span::minutes(-day_min + k * day_min / 4));
        if let Some(w) = wx.at(lat, lon, t) {
            sum += w.air_c;
            wind += w.wind_m_s.max(0.0);
            vap += w.rh.clamp(0.0, 1.0) * we_body::thermal::p_sat_kpa(w.air_c);
            n += 1.0;
        }
    }
    (n > 0.0).then(|| (sum / n, wind / n, vap / n))
}

/// A room whose unheated air would be `air` C, with the outside wind and vapour pressure. Its floor
/// is level and dry whatever the ground and the weather outside; the light inside over a slice of
/// the day is not known here, so `lux` stays None.
fn room(air: f64, wind: f64, vap_kpa: f64) -> BodyEnv {
    let air = air.max(HEARTH_C);
    let rh = (vap_kpa / we_body::thermal::p_sat_kpa(air).max(1e-9)).clamp(0.0, 1.0);
    let draught = if air > VENT_FROM_C { wind.clamp(INDOOR_WIND_M_S, VENT_WIND_M_S) } else { INDOOR_WIND_M_S };
    BodyEnv { air_c: Some(air), rh: Some(rh), wind_m_s: Some(draught), depth_m: Some(0.0), slope_deg: Some(0.0), surface: Some(Surface::Dry), ..BodyEnv::default() }
}

/// \[NEW\] Thermal time constant of a dwelling, hours \[unverified\]: heavy pre-industrial houses
/// (earth, stone, timber with a hearth mass) follow the outside air with a lag of the order of a
/// day, so the room swings a fraction of the outside daily range.
pub const DWELLING_TAU_H: f64 = 24.0;
/// Longest body slice of the daily tick, minutes (w1 7.3: weather-driven terms in sub-steps of at
/// most 60 minutes).
pub const SLICE_MIN: i64 = 60;

/// One slice of the day in a dwelling.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomSlice {
    pub from: Instant,
    pub to: Instant,
    pub env: BodyEnv,
}

/// \[NEW\] The dwelling's air slice by slice (at most `SLICE_MIN` each) over the local day of
/// `day_min` minutes that ends at `at`, so the daily body tick follows the day's weather (w1 7.3):
/// the unheated room starts at the day's mean outside air (`shelter_at`) and follows the outside
/// air of each slice (sampled at its middle) as a first-order lag of `DWELLING_TAU_H`, and so does
/// the room's water vapour (it starts at the day's mean vapour pressure: the walls and the stored
/// goods buffer moisture as the mass buffers heat; the noon vapour of a hot humid day put into a
/// cooler room would saturate it); the hearth floor, the draught of an opened house and the
/// relative humidity at the room's air are those of `shelter_at`, per slice.
/// A slice without a sample keeps the room's air with the day's mean wind and vapour. None when
/// the day has no weather at all.
pub fn shelter_slices(wx: &dyn crate::oracles::WeatherOracle, lat: f64, lon: f64, day_min: u32, at: Instant) -> Option<Vec<RoomSlice>> {
    let (mean, mean_wind, mean_vap) = day_means(wx, lat, lon, day_min, at)?;
    let start = at.saturating_add(we_core::time::Span::minutes(-i64::from(day_min.max(1))));
    let (mut inside, mut vap_in) = (mean, mean_vap);
    let mut out = Vec::new();
    let mut t = start;
    while t < at {
        let next = t.saturating_add(we_core::time::Span::minutes(SLICE_MIN)).min(at);
        let secs = next.since(t).as_seconds_f64();
        let mid = t.saturating_add(we_core::time::Span::seconds((secs / 2.0) as i64));
        let wind = match wx.at(lat, lon, mid) {
            Some(w) => {
                let k = 1.0 - we_core::math::exp(-secs / 3600.0 / DWELLING_TAU_H);
                inside += (w.air_c - inside) * k;
                vap_in += (w.rh.clamp(0.0, 1.0) * we_body::thermal::p_sat_kpa(w.air_c) - vap_in) * k;
                w.wind_m_s.max(0.0)
            }
            None => mean_wind,
        };
        out.push(RoomSlice { from: t, to: next, env: room(inside, wind, vap_in) });
        t = next;
    }
    Some(out)
}

/// \[NEW\] Clothing (and bedding) a person puts on for the air around them and the effort of the
/// day: the least insulation at which the body's own heat balance (we-body `thermal`, we-checks
/// `cold`: tissue + clothing + air layer in series) holds a 37 C core without shivering,
/// `clo = ((37 - air) / (58.2 max(met, 1.3)) - R_tissue - 1 / h(wind)) / 0.155`, within
/// `0..=CLO_MAX`. It is never more than the body can wear without sweating in that model.
/// This is the body model's thermoneutral clothing, deliberately not ISO 7730 comfort clothing
/// (DECISIONS.md 21: in ISO 7730 clothing the s06 body sweats 1.3-5.9 l a day at rest).
pub fn dress_clo(air_c: f64, met: f64, wind_m_s: f64) -> f64 {
    use we_checks::cold::{BASAL_W_M2, CLO_R, SUSTAINED_FACTOR, TISSUE_R};
    if !air_c.is_finite() {
        return 0.0;
    }
    let met = if met.is_finite() { met.clamp(0.8, 6.0) } else { 1.0 };
    let wind = if wind_m_s.is_finite() { wind_m_s.max(0.0) } else { 0.0 };
    let heat = BASAL_W_M2 * met.max(SUSTAINED_FACTOR);
    (((37.0 - air_c) / heat - TISSUE_R - 1.0 / we_body::thermal::air_h(wind)) / CLO_R).clamp(0.0, CLO_MAX)
}

/// Hourly air temperatures and sun elevations over one local day starting at `start`.
pub fn day_profile(st: &WorldState, or: &WorldOracles, site: SiteId, start: Instant) -> Option<(Vec<f64>, Vec<f64>)> {
    let s = st.sites.get(site)?;
    let wx = or.weather.as_ref()?;
    let hours = (s.day_min / 60).max(1);
    let mut temps = Vec::new();
    let mut sun = Vec::new();
    for h in 0..hours {
        let t = start.saturating_add(we_core::time::Span::minutes(i64::from(h) * 60));
        temps.push(wx.at(s.lat, s.lon, t)?.air_c);
        sun.push(sun_elevation(st, or, s.lat, s.lon, t)?);
    }
    Some((temps, sun))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases() {
        assert_eq!(phase_of(10.0), DayPhase::Day);
        assert_eq!(phase_of(-0.9), DayPhase::Twilight);
        assert_eq!(phase_of(-6.1), DayPhase::Night);
    }

    #[test]
    fn light_is_monotone_and_dimmed_by_cloud() {
        let mut last = 0.0;
        for e in [-30.0, -18.0, -12.0, -6.0, -3.0, 0.0, 1.0, 10.0, 45.0, 90.0] {
            let l = lux_outdoor(e, 0.0);
            assert!(l >= last, "{e}: {l} < {last}");
            last = l;
        }
        assert!((lux_outdoor(-6.0, 0.0) - 3.4).abs() < 1e-6);
        assert!(lux_outdoor(45.0, 1.0) < 0.3 * lux_outdoor(45.0, 0.0));
    }

    /// The w1 3.27 reference points: 400 lx at the horizon, 0.001 lx (starlight) at -18 deg and
    /// below, 105 000 lx at the clear zenith and k = 1 - 0.75 = 0.25 of it under full overcast.
    #[test]
    fn light_reference_values() {
        let close = |got: f64, want: f64| (got - want).abs() <= 1e-6 * want;
        for (e, c, want) in [(0.0, 0.0, 400.0), (-18.0, 0.0, 0.001), (-30.0, 0.0, 0.001), (90.0, 0.0, 105_000.0), (90.0, 1.0, 26_250.0)] {
            let got = lux_outdoor(e, c);
            assert!(close(got, want), "lux_outdoor({e}, {c}) = {got}, want {want}");
        }
    }
}

#[cfg(test)]
mod shelter_tests {
    use super::*;
    use crate::oracles::WeatherOracle;

    pub(super) struct Const(pub(super) WeatherSample);
    impl WeatherOracle for Const {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            Some(self.0)
        }
    }
    struct Unknown;
    impl WeatherOracle for Unknown {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            None
        }
    }

    #[test]
    fn clothing_follows_the_air_and_the_effort() {
        let mut last = f64::INFINITY;
        for t in [-40.0, -10.0, 0.0, 10.0, 14.0, 21.0, 28.0, 33.0, 40.0] {
            let clo = dress_clo(t, 1.0, INDOOR_WIND_M_S);
            assert!((0.0..=CLO_MAX).contains(&clo), "{t}: {clo}");
            assert!(clo <= last, "warmer air never needs more clothing: {t}: {clo} > {last}");
            last = clo;
        }
        assert_eq!(dress_clo(40.0, 1.0, 0.1), 0.0);
        assert_eq!(dress_clo(-60.0, 1.0, 0.1), CLO_MAX);
        // DECISIONS.md 21: clothing is the body model's own thermoneutral clothing (s06 3.9 cold
        // kernel), not ISO 7730 comfort clothing (about 1.4 clo at 21 C and 2.6-3.0 clo at 14 C at
        // rest, which makes the s06 body sweat 1.3-5.9 l a day: `sheltered_day_tests`). In that
        // balance a resting body needs nothing at 21 C still air, and
        // ((37 - 14) / (58.2 * 1.3) - 0.09 - 1 / (3.1 + 4.7)) / 0.155 = 0.5535 clo by the hearth.
        assert_eq!(dress_clo(21.0, 1.0, INDOOR_WIND_M_S), 0.0);
        let room = dress_clo(HEARTH_C, 1.0, INDOOR_WIND_M_S);
        assert!((room - 0.553_462).abs() < 1e-5, "by the hearth at rest: {room}");
        assert!(dress_clo(5.0, 4.0, 0.1) < dress_clo(5.0, 1.0, 0.1), "hard work needs less clothing");
        assert!(dress_clo(5.0, 1.0, 8.0) > dress_clo(5.0, 1.0, 0.1), "wind needs more clothing");
        assert_eq!(dress_clo(f64::NAN, 1.0, 0.0), 0.0);
    }

    #[test]
    fn a_dwelling_keeps_the_frost_and_the_wind_out_and_opens_in_the_heat() {
        let at = Instant::at_minute(1_000_000);
        let frost = Const(WeatherSample { air_c: -20.0, rh: 0.8, wind_m_s: 10.0, cloud: 0.5, precip_mm_h: 0.0, snow_mm_h: 0.0 });
        let e = shelter_at(&frost, 50.0, 10.0, 1440, at).expect("env");
        assert_eq!(e.air_c, Some(HEARTH_C));
        assert_eq!(e.wind_m_s, Some(INDOOR_WIND_M_S));
        assert!(e.rh.is_some_and(|rh| rh < 0.2), "heated winter air is dry: {:?}", e.rh);
        let heat = Const(WeatherSample { air_c: 32.0, rh: 0.5, wind_m_s: 6.0, cloud: 0.1, precip_mm_h: 0.0, snow_mm_h: 0.0 });
        let e = shelter_at(&heat, 20.0, 10.0, 1440, at).expect("env");
        assert_eq!(e.air_c, Some(32.0));
        assert_eq!(e.wind_m_s, Some(VENT_WIND_M_S));
        assert!(e.rh.is_some_and(|rh| (rh - 0.5).abs() < 1e-9), "{:?}", e.rh);
        assert_eq!(e.heat_w_m2, BodyEnv::default().heat_w_m2, "no sun indoors");
        assert!(shelter_at(&Unknown, 0.0, 0.0, 1440, at).is_none(), "unknown weather is a gap, not a guess");
    }
}

/// Light, slope and surface of the hand-built body environments (requests/we-body.md 2).
#[cfg(test)]
mod ground_tests {
    use super::shelter_tests::Const;
    use super::*;
    use crate::state::SiteState;
    use std::sync::Arc;
    use we_core::id::{CellId, WorldSeed};

    fn sample(air_c: f64, precip_mm_h: f64, snow_mm_h: f64) -> WeatherSample {
        WeatherSample { air_c, rh: 0.8, wind_m_s: 3.0, cloud: 0.5, precip_mm_h, snow_mm_h }
    }

    fn world_at(lat: f64, lon: f64) -> (WorldState, SiteId) {
        let now = Instant::at_minute(10_000);
        let site = SiteId { cell: CellId(7), nth: 0 };
        let mut st = WorldState::new(WorldSeed(1), now);
        st.add_site(SiteState::new(site, lat, lon, now));
        (st, site)
    }

    /// The smallest whole planet model (subdivision 2) of a default genesis.
    fn small_model() -> Arc<we_cosmos::PlanetModel> {
        let cosmos = we_cosmos::PlanetCosmosService::new(we_cosmos::CosmosConfig { subdiv: 2, planet_cache: 2, card_cache: 256, ..we_cosmos::CosmosConfig::default() }).expect("cosmos");
        let r = cosmos.try_genesis_world(WorldSeed(1), &we_contracts::genesis::GenesisSpec::default()).expect("a genesis planet");
        Arc::new(we_cosmos::assemble(&cosmos, &r).expect("model"))
    }

    /// A land cell centre of the planet where the ground is not level.
    fn sloping_land(p: &we_planet::Planet) -> (f64, f64) {
        (0..p.n_cells() as u32)
            .filter_map(|i| p.cell(i).ok())
            .filter(|c| c.land)
            .map(|c| (c.lat, c.lon))
            .find(|&(lat, lon)| p.gradient(lat, lon, 1.0).is_ok_and(|g| g.slope_deg > 0.0))
            .expect("sloping land")
    }

    /// Hourly weather back from `now`: the first sample is the current hour; None or beyond the list
    /// = unknown.
    struct Hours {
        now: Instant,
        back: Vec<Option<WeatherSample>>,
    }
    impl crate::oracles::WeatherOracle for Hours {
        fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
            let h = usize::try_from((self.now.minute().0 - at.minute().0) / 60).ok()?;
            self.back.get(h).copied().flatten()
        }
    }

    /// The ground at the end of the hours (current hour first) under a mud threshold.
    fn ground(back: &[Option<WeatherSample>], mud_rain_mm: Option<f64>) -> OutsideGround {
        let now = Instant::at_minute(10_000);
        let mut or = WorldOracles::bare();
        or.cfg.mud_rain_mm = mud_rain_mm;
        or.weather = Some(Arc::new(Hours { now, back: back.to_vec() }));
        outside_ground(&or, 45.0, 10.0, now).expect("the current hour is known")
    }

    #[test]
    fn body_env_carries_light_slope_and_surface_and_keeps_the_unknown() {
        let w = sample(10.0, 2.0, 0.0);
        let e = body_env(&w, Some(123.0), Some(7.5), Some(Surface::Ice));
        assert_eq!((e.lux, e.slope_deg, e.surface), (Some(123.0), Some(7.5), Some(Surface::Ice)));
        let e = body_env(&w, None, None, None);
        assert_eq!((e.lux, e.slope_deg, e.surface), (None, None, None));
    }

    #[test]
    fn precipitation_is_split_by_the_sample_or_else_by_the_air() {
        // (air C, precipitation, its snow part) -> (rain, snow).
        for (air, p, snow, want) in [
            (10.0, 2.0, 0.0, (2.0, 0.0)),
            (0.1, 2.0, 0.0, (2.0, 0.0)),
            (0.0, 2.0, 0.0, (0.0, 2.0)),
            (-1.0, 2.0, 0.0, (0.0, 2.0)),
            (1.0, 2.0, 0.5, (1.5, 0.5)),
            (-1.0, 2.0, 0.5, (1.5, 0.5)),
            (1.0, 2.0, 3.0, (0.0, 2.0)),
            (10.0, -1.0, 0.0, (0.0, 0.0)),
            (10.0, f64::NAN, 0.0, (0.0, 0.0)),
            (10.0, f64::INFINITY, 0.0, (0.0, 0.0)),
            // Without a temperature there is no frost to make it snow.
            (f64::NAN, 2.0, 0.0, (2.0, 0.0)),
            (f64::NEG_INFINITY, 2.0, 0.0, (2.0, 0.0)),
            (f64::INFINITY, 2.0, 0.0, (2.0, 0.0)),
            (f64::NEG_INFINITY, 2.0, 0.5, (1.5, 0.5)),
        ] {
            assert_eq!(rain_and_snow(&sample(air, p, snow)), want, "{air} C, {p} mm/h, snow {snow}");
        }
    }

    /// s01 3.9: without `env.mud_rain_mm` rain never makes mud, and the undecided mud is reported.
    #[test]
    fn rain_makes_mud_only_from_the_decided_threshold_over_the_moist_window() {
        let (rain, calm) = (Some(sample(10.0, 2.0, 0.0)), Some(sample(10.0, 0.0, 0.0)));
        let unknown = OutsideGround { surface: None, footing: Footing::Good, snow_we_mm: 0.0, mud_unknown: false, snow_unknown: false };
        for p in [0.1, 2.0, 50.0] {
            assert_eq!(ground(&[Some(sample(10.0, p, 0.0)), calm, calm], None), OutsideGround { mud_unknown: true, ..unknown }, "{p} mm");
        }
        let mud = OutsideGround { surface: Some(Surface::Mud), footing: Footing::Poor, ..unknown };
        assert_eq!(ground(&[rain, rain, rain], Some(5.0)), mud, "6 mm in three hours");
        assert_eq!(ground(&[rain, rain, calm], Some(5.0)), unknown, "4 mm");
        assert_eq!(ground(&[calm, calm, Some(sample(10.0, 6.0, 0.0))], Some(5.0)), mud, "the window, not the current hour");
        assert_eq!(ground(&[calm, calm, calm, Some(sample(10.0, 6.0, 0.0))], Some(5.0)), unknown, "rain before the window");
        assert_eq!(ground(&[calm, calm, calm], None), unknown, "no rain, nothing undecided");
    }

    #[test]
    fn snow_and_ice_outlast_the_hour_they_formed_in_and_bare_ground_is_never_claimed() {
        let (frost, snow) = (Some(sample(-10.0, 0.0, 0.0)), Some(sample(-10.0, 2.0, 2.0)));
        let surface = |back: &[Option<WeatherSample>]| ground(back, None).surface;
        assert_eq!(surface(&[snow, frost, frost]), Some(Surface::Snow));
        assert_eq!(surface(&[Some(sample(0.0, 1.0, 0.0)), frost, frost]), Some(Surface::Snow), "precipitation at freezing without a split");
        assert_eq!(surface(&[frost, frost, snow]), Some(Surface::Snow), "it stopped snowing, the snow lies");
        assert_eq!(ground(&[frost, snow, snow], None).snow_we_mm, 4.0);
        // The weather engine leaves a trace of rain in every snowfall: that is snow, not ice.
        for air in [-1.0, -5.0, -10.0] {
            let part = we_sky::weather::physics::snow_fraction(air);
            assert!(part < 1.0, "{air} C: {part}");
            let fall = Some(sample(air, 2.0, 2.0 * part));
            assert_eq!(surface(&[fall, fall, fall]), Some(Surface::Snow), "{air} C, snow share {part}");
        }
        assert_eq!(surface(&[frost, frost, frost, snow]), None, "older snow is unknown, not dry ground");
        assert_eq!(surface(&[frost, Some(sample(5.0, 0.0, 0.0)), snow]), None, "a thaw leaves an unknown rest");
        assert_eq!(surface(&[frost, None, snow]), None, "so does an unknown hour");
        assert_eq!(surface(&[Some(sample(1.0, 2.0, 2.0)), frost, frost]), None, "snow falling above freezing");
        let rain = Some(sample(3.0, 1.0, 0.0));
        assert_eq!(surface(&[frost, frost, rain]), Some(Surface::Ice), "rain, then frost");
        assert_eq!(surface(&[Some(sample(-1.0, 2.0, 0.5)), None, None]), Some(Surface::Ice), "freezing rain needs no earlier hour");
    }

    /// An hour with a broken temperature neither freezes the ground nor keeps the snow on it.
    #[test]
    fn an_hour_without_a_temperature_makes_no_ice_and_leaves_the_snow_unknown() {
        let (frost, snow, rain) = (Some(sample(-10.0, 0.0, 0.0)), Some(sample(-10.0, 2.0, 2.0)), Some(sample(3.0, 1.0, 0.0)));
        for air in [f64::NAN, f64::NEG_INFINITY, f64::INFINITY] {
            let broken = Some(sample(air, 0.0, 0.0));
            let g = ground(&[broken, frost, rain], None);
            assert_eq!((g.surface, g.footing, g.mud_unknown), (None, Footing::Good, true), "{air}: no ice");
            let g = ground(&[frost, broken, snow], None);
            assert_eq!((g.surface, g.snow_we_mm, g.snow_unknown), (None, 0.0, true), "{air}: the snow may have melted");
        }
    }

    #[test]
    fn the_footing_is_the_one_of_ground_at_and_any_lying_snow_is_poor() {
        let (frost, calm) = (Some(sample(-10.0, 0.0, 0.0)), Some(sample(10.0, 0.0, 0.0)));
        for mm in [0.01, 0.5, 20.0] {
            let g = ground(&[Some(sample(-10.0, mm, mm)), frost, frost], None);
            assert_eq!((g.surface, g.footing, g.snow_we_mm), (Some(Surface::Snow), Footing::Poor, mm));
        }
        let g = ground(&[frost, frost, Some(sample(3.0, 1.0, 0.0))], None);
        assert_eq!((g.surface, g.footing), (Some(Surface::Ice), Footing::Ice));
        assert_eq!(ground(&[calm, calm, calm], None).footing, Footing::Good);
    }

    #[test]
    fn snow_is_undecided_only_where_the_window_holds_a_sign_of_it() {
        let (frost, snow, calm) = (Some(sample(-10.0, 0.0, 0.0)), Some(sample(-10.0, 2.0, 2.0)), Some(sample(10.0, 0.0, 0.0)));
        // (is the mud undecided, is the snow undecided)
        let open = |back: &[Option<WeatherSample>]| {
            let g = ground(back, None);
            (g.mud_unknown, g.snow_unknown)
        };
        assert_eq!(open(&[frost, frost, frost]), (false, true), "older snow would still lie");
        assert_eq!(open(&[calm, calm, snow]), (false, true), "a thaw leaves an unknown rest");
        assert_eq!(open(&[calm, None, calm]), (false, true), "an unknown hour");
        assert_eq!(open(&[calm, calm, calm]), (false, false), "no sign of snow");
        assert_eq!(open(&[snow, frost, frost]), (false, false), "the snow is seen");
        let rain = Some(sample(10.0, 3.0, 0.0));
        assert_eq!(open(&[rain, calm, calm]), (true, false));
        assert_eq!(open(&[rain, calm, frost]), (true, true));
    }

    #[test]
    fn outside_env_of_a_bare_world_reads_the_ground_but_not_the_light_or_the_slope() {
        let mut or = WorldOracles::bare();
        let (st, site) = world_at(45.0, 10.0);
        assert!(outside_env(&st, &or, site, st.now).is_none(), "no weather, no environment");
        assert!(outside_weather(&st, &or, site, st.now).is_none() && outside_ground(&or, 45.0, 10.0, st.now).is_none());
        let w = sample(10.0, 2.0, 0.0);
        or.weather = Some(Arc::new(Const(w)));
        let (got, e) = outside_env(&st, &or, site, st.now).expect("env");
        assert_eq!((got, outside_weather(&st, &or, site, st.now)), (w, Some(w)));
        assert_eq!((e.lux, e.slope_deg, e.surface), (None, None, None), "no mud without env.mud_rain_mm");
        assert_eq!(slope_deg(&or, 45.0, 10.0), None);
        or.cfg.mud_rain_mm = Some(5.0);
        let (_, e) = outside_env(&st, &or, site, st.now).expect("env");
        assert_eq!(e.surface, Some(Surface::Mud), "6 mm in the window");
    }

    #[test]
    fn outside_env_takes_the_slope_and_the_light_of_the_planet_model() {
        let model = small_model();
        let (lat, lon) = sloping_land(&model.planet);
        let want = model.planet.gradient(lat, lon, 1.0).expect("gradient").slope_deg;
        let mut or = WorldOracles::bare();
        or.model = Some(model);
        assert_eq!(slope_deg(&or, lat, lon), Some(want));
        assert_eq!(slope_deg(&or, f64::NAN, lon), None, "a failed gradient is unknown, not level");

        let (st, site) = world_at(lat, lon);
        assert!(outside_env(&st, &or, site, st.now).is_none(), "no weather");
        let bare = BodyEnv { slope_deg: Some(want), ..BodyEnv::default() };
        assert_eq!(outside_body_env(&st, &or, site, st.now), bare, "the hill stays without weather");

        let w = sample(10.0, 0.0, 0.0);
        or.weather = Some(Arc::new(Const(w)));
        let (_, e) = outside_env(&st, &or, site, st.now).expect("env");
        assert_eq!(outside_body_env(&st, &or, site, st.now), e);
        let elev = sun_elevation(&st, &or, lat, lon, st.now).expect("sun");
        assert_eq!((e.lux, e.slope_deg, e.surface), (Some(lux_outdoor(elev, w.cloud)), Some(want), None));
    }

    #[test]
    fn a_dwelling_floor_is_level_and_dry_in_any_weather() {
        let at = Instant::at_minute(1_000_000);
        for w in [sample(10.0, 5.0, 0.0), sample(-10.0, 5.0, 5.0), sample(30.0, 0.0, 0.0)] {
            let wx = Const(w);
            let day = shelter_at(&wx, 50.0, 10.0, 1440, at).expect("env");
            let slices = shelter_slices(&wx, 50.0, 10.0, 1440, at).expect("slices");
            assert_eq!(slices.len(), 24);
            for e in std::iter::once(&day).chain(slices.iter().map(|s| &s.env)) {
                assert_eq!((e.lux, e.slope_deg, e.surface), (None, Some(0.0), Some(Surface::Dry)), "{w:?}");
            }
        }
    }
}

/// The sheltered day measured (external review D3, tests:TW-09, spec-world:WSPEC-07; decided in
/// DECISIONS.md 21): a resting adult lives days in a constant environment, fed and watered as the
/// daily tick does it (`daily::ration`), stepped hour by hour through the real body model, dressed
/// by `dress_clo`, by the ISO 7730 comfort rule, or living in the literal w1 outside sample.
#[cfg(test)]
mod sheltered_day_tests {
    use super::*;
    use we_body::body::{Body, BodyAction, StepCtx};
    use we_body::params::BodyParams;
    use we_body::thermal::{step_thermal, ThermalIn, ThermalState};
    use we_contracts::body::Clothing;
    use we_core::id::PersonId;

    /// ISO 7730:2005 (Fanger) PMV, the Annex D algorithm: air = mean radiant `ta` C, air speed
    /// `vel` m/s, relative humidity `rh` (0..1), `met`, `clo`, no external work.
    fn iso7730_pmv(ta: f64, vel: f64, rh: f64, met: f64, clo: f64) -> f64 {
        let tr = ta;
        // Pa; ISO 7730 writes RH * 10 * exp(..) with RH in per cent.
        let pa = rh * 1000.0 * (16.6536 - 4030.183 / (ta + 235.0)).exp();
        let icl = 0.155 * clo;
        let m = met * 58.15;
        let mw = m;
        let fcl = if icl <= 0.078 { 1.0 + 1.29 * icl } else { 1.05 + 0.645 * icl };
        let hcf = 12.1 * vel.sqrt();
        let (taa, tra) = (ta + 273.0, tr + 273.0);
        let tcla = taa + (35.5 - ta) / (3.5 * icl + 0.1);
        let (p1, p2) = (icl * fcl, icl * fcl * 3.96);
        let (p3, p4) = (p1 * 100.0, p1 * taa);
        let p5 = 308.7 - 0.028 * mw + p2 * (tra / 100.0).powi(4);
        let (mut xn, mut xf) = (tcla / 100.0, tcla / 50.0);
        let mut hc = hcf;
        let mut n = 0;
        while (xn - xf).abs() > 0.00015 {
            xf = (xf + xn) / 2.0;
            hc = hcf.max(2.38 * (100.0 * xf - taa).abs().powf(0.25));
            xn = (p5 + p4 * hc - p2 * xf.powi(4)) / (100.0 + p3 * hc);
            n += 1;
            assert!(n < 1000, "PMV iteration does not converge");
        }
        let tcl = 100.0 * xn - 273.0;
        let hl1 = 3.05e-3 * (5733.0 - 6.99 * mw - pa);
        let hl2 = if mw > 58.15 { 0.42 * (mw - 58.15) } else { 0.0 };
        let hl3 = 1.7e-5 * m * (5867.0 - pa);
        let hl4 = 0.0014 * m * (34.0 - ta);
        let hl5 = 3.96 * fcl * (xn.powi(4) - (tra / 100.0).powi(4));
        let hl6 = fcl * hc * (tcl - ta);
        (0.303 * (-0.036 * m).exp() + 0.028) * (mw - hl1 - hl2 - hl3 - hl4 - hl5 - hl6)
    }

    /// ISO 7730 comfort clothing: the clo at which PMV = 0 (bisection; PMV grows with clo).
    fn iso7730_clo(ta: f64, vel: f64, rh: f64, met: f64) -> f64 {
        let (mut lo, mut hi) = (0.0, CLO_MAX);
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if iso7730_pmv(ta, vel, rh, met, mid) < 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        0.5 * (lo + hi)
    }

    /// One measured run.
    #[derive(Debug)]
    struct Lived {
        alive: bool,
        core_c: f64,
        /// Mean sweat per day of the s06 3.9 thermal step at rest, litres.
        sweat_l_day: f64,
    }

    /// What `days` local days of 1440 min in a constant `env` do to a resting 30-year-old man
    /// dressed `clo` around the clock: life and core from the whole body (rations as the daily
    /// tick gives them), sweat from the same body's thermal step (1 met, set point 37 C).
    fn live(env: &BodyEnv, clo: f64, days: u32) -> Lived {
        let or = crate::oracles::WorldOracles::bare();
        let params = BodyParams::default();
        let ctx = StepCtx { day_min: 1440.0, local_min: 0.0 };
        let seed = we_core::id::WorldSeed(0);
        let pid = PersonId(1);
        let prof = we_body::profile::make_profile(seed, pid, 30.0, Some(we_contracts::scales::Sex::Male), None, false, &we_body::profile::PopulationParams::default(), &[], &params).expect("profile");
        let mut b = Body::new(we_core::id::ActorId::Person(pid), seed, prof, Instant::at_minute(0), &ctx, &params).expect("body");
        b.clothing.clo = clo;
        b.clothing.worn = clo > 0.0;
        let (mut th, mut cl) = (ThermalState::default(), Clothing { clo, worn: clo > 0.0, ..Clothing::default() });
        let inp = ThermalIn { in_water: false, air_c: env.air_c, water_c: None, wind: env.wind_m_s.unwrap_or(0.0), rh: env.rh, heat_w_m2: 0.0, met: 1.0, extra_heat_w: 0.0, t_set: 37.0, heat_loss: 1.0, endurance: 1.0 };
        let mut sweat_ml = 0.0;
        for _ in 0..days {
            let mut sink = Vec::new();
            crate::daily::ration(&mut b, &or.cfg, &params, 1440.0, None);
            b.fall_asleep(None, None, &ctx, &mut sink);
            for _ in 0..24 {
                b.step(3600.0, env, &BodyAction::default(), &ctx, &params, &mut sink);
                sweat_ml += step_thermal(&mut th, &mut cl, &b.phys, 3600.0, &inp, &params).sweat_ml;
                if !b.vit.alive {
                    return Lived { alive: false, core_c: b.thermal.core_c, sweat_l_day: sweat_ml / 1000.0 / f64::from(days) };
                }
            }
        }
        Lived { alive: true, core_c: b.thermal.core_c, sweat_l_day: sweat_ml / 1000.0 / f64::from(days) }
    }

    fn room_env(air_c: f64, rh: f64) -> BodyEnv {
        BodyEnv { air_c: Some(air_c), rh: Some(rh), wind_m_s: Some(INDOOR_WIND_M_S), depth_m: Some(0.0), ..BodyEnv::default() }
    }

    fn outside_env(air_c: f64, wind: f64) -> BodyEnv {
        BodyEnv { air_c: Some(air_c), rh: Some(0.8), wind_m_s: Some(wind), depth_m: Some(0.0), ..BodyEnv::default() }
    }

    /// The PMV code reproduces the ISO 7730:2005 Annex D Table D.1 first row (22 C air and
    /// radiant, 0.1 m/s, 60 % rh, 1.2 met, 0.5 clo -> PMV -0.75).
    #[test]
    fn the_iso7730_reference_is_the_standard() {
        let pmv = iso7730_pmv(22.0, 0.1, 0.6, 1.2, 0.5);
        assert!((pmv + 0.75).abs() < 0.02, "PMV {pmv}");
    }

    /// DECISIONS.md 21 (a): `dress_clo` is the body model's own thermoneutral clothing, not the
    /// ISO 7730 comfort clothing. In a 14 C (HEARTH_C) and a 21 C room a resting adult dressed by
    /// `dress_clo` holds 37 C and does not sweat; dressed by ISO 7730 (PMV = 0) the same body sweats
    /// litres a day at 21 C and in a humid 14 C room, because the s06 3.9 warm branch has no comfort
    /// band (at a 37 C core any heat it cannot shed through TISSUE_R + clothing + air is sweated)
    /// and the clothed sweat efficiency `max(0.1, 1 - rh) / (1 + clo)` multiplies the litres.
    #[test]
    fn dress_clo_keeps_a_resting_body_neutral_where_iso7730_clothing_makes_it_sweat() {
        let mut iso_sweat = Vec::new();
        for (air, rh) in [(HEARTH_C, 0.2), (HEARTH_C, 0.5), (HEARTH_C, 0.8), (21.0, 0.5)] {
            let env = room_env(air, rh);
            let ours = dress_clo(air, 1.0, INDOOR_WIND_M_S);
            let a = live(&env, ours, 3);
            assert!(a.alive && (a.core_c - 37.0).abs() < 1e-6 && a.sweat_l_day == 0.0, "dress_clo {ours} clo at {air} C rh {rh}: {a:?}");
            let iso = iso7730_clo(air, INDOOR_WIND_M_S, rh, 1.0);
            let b = live(&env, iso, 3);
            eprintln!("{air} C rh {rh}: dress_clo {ours:.3} clo -> {a:?}; ISO 7730 {iso:.3} clo -> {b:?}");
            iso_sweat.push((air, rh, iso, b));
        }
        // Measured (DECISIONS.md 21): ISO 7730 asks 2.6-3.0 clo at 14 C and 1.4 clo at 21 C at rest;
        // the s06 body sweats 1.3 (14 C, rh 0.2) to 5.9 (14 C, rh 0.8) litres a day in them.
        for (air, rh, iso, b) in &iso_sweat {
            let want = if *air == HEARTH_C { 2.5..=3.1 } else { 1.3..=1.6 };
            assert!(want.contains(iso), "ISO 7730 clo at {air} C rh {rh}: {iso}");
            assert!(b.sweat_l_day > 1.0, "ISO 7730 clothing at {air} C rh {rh}: {b:?}");
        }
        let humid = iso_sweat.iter().find(|r| r.0 == HEARTH_C && r.1 == 0.8).map(|r| &r.3).expect("row");
        assert!(humid.sweat_l_day > 5.0, "ISO 7730 at 14 C rh 0.8: {humid:?}");
    }

    /// DECISIONS.md 21 (b): w1 3.15 step 2 / 3.27 literally give the daily body tick the one
    /// outside sample (no indoor climate). A winter day of -10 C and 4 m/s wind kills a resting
    /// adult in 2 clo within three days, and -40 C kills even in the heaviest clothing (CLO_MAX);
    /// the sheltered day (hearth floor HEARTH_C, still air, `dress_clo`) does not.
    #[test]
    fn the_literal_outside_sample_kills_in_winter_and_the_sheltered_day_does_not() {
        let m10 = live(&outside_env(-10.0, 4.0), 2.0, 3);
        assert!(!m10.alive, "outside at -10 C in 2 clo: {m10:?}");
        let m40 = live(&outside_env(-40.0, 4.0), CLO_MAX, 3);
        assert!(!m40.alive, "outside at -40 C in {CLO_MAX} clo: {m40:?}");
        let room = live(&room_env(HEARTH_C, 0.2), dress_clo(HEARTH_C, 1.0, INDOOR_WIND_M_S), 3);
        assert!(room.alive && (room.core_c - 37.0).abs() < 1e-6 && room.sweat_l_day == 0.0, "sheltered: {room:?}");
    }
}
