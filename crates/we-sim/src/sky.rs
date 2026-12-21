//! Sky, light and weather glue (w1 3.27): sun elevation and day phase per site from the planet
//! model, outdoor light under cloud, and the outdoor body environment for the daily tick.
//! Time convention: the sky system is queried with seconds since the world epoch
//! (`Epoch::seconds`, exact differences, w1 3.1).
use crate::oracles::{WeatherSample, WorldOracles};
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use we_contracts::body::BodyEnv;
use we_core::id::SiteId;
use we_core::math;
use we_core::time::Instant;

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

/// Body environment outdoors from a weather sample.
pub fn body_env(w: &WeatherSample) -> BodyEnv {
    BodyEnv { air_c: Some(w.air_c), rh: Some(w.rh.clamp(0.0, 1.0)), wind_m_s: Some(w.wind_m_s.max(0.0)), depth_m: Some(0.0), ..BodyEnv::default() }
}

/// One outside weather sample for a site (w1 3.15 step 2, 3.27 `outside_env`).
pub fn outside_env(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<(WeatherSample, BodyEnv)> {
    let s = st.sites.get(site)?;
    let w = or.weather.as_ref()?.at(s.lat, s.lon, at)?;
    Some((w, body_env(&w)))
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

/// A room whose unheated air would be `air` C, with the outside wind and vapour pressure.
fn room(air: f64, wind: f64, vap_kpa: f64) -> BodyEnv {
    let air = air.max(HEARTH_C);
    let rh = (vap_kpa / we_body::thermal::p_sat_kpa(air).max(1e-9)).clamp(0.0, 1.0);
    let draught = if air > VENT_FROM_C { wind.clamp(INDOOR_WIND_M_S, VENT_WIND_M_S) } else { INDOOR_WIND_M_S };
    BodyEnv { air_c: Some(air), rh: Some(rh), wind_m_s: Some(draught), depth_m: Some(0.0), ..BodyEnv::default() }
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

    struct Const(WeatherSample);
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
        // In the body model's own balance a resting body needs nothing at 21 C and light clothes
        // by the hearth.
        assert!(dress_clo(21.0, 1.0, INDOOR_WIND_M_S) <= 0.5);
        let room = dress_clo(HEARTH_C, 1.0, INDOOR_WIND_M_S);
        assert!((0.2..=2.0).contains(&room), "by the hearth at rest: {room}");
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
