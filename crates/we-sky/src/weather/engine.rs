//! The weather engine (p4 3.5-3.13, 3.15): hourly weather at any point and time as a pure function of
//! (seed, climate, planet, lat, lon, elevation, t). Month -> day -> hour downscaling is exactly
//! conservative; caches never change results.
//!
//! Time `t` is weather hours since the northern vernal equinox (`TimeBase::weather_h`).

use crate::astro::{pymod, sinc, unit};
use crate::error::{fin, within, SkyError, SkyResult};
use crate::weather::climate::{wrap_lon, ClimateColumns, ClimateMap};
use crate::weather::noise::Waves;
use crate::weather::physics as ph;
use crate::weather::planet::{CalendarInfo, PlanetParams, WeatherCalendar};
use crate::weather::storms::{self, season_lag, season_terms, limit_season, ActiveStorm, Front, Storm, StormCatalog, StormEffect, StormKind, StormListing};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use we_core::canon::{Fingerprint, Hash128};
use we_core::math::{self, PI, TAU};
use we_core::rng::Stream;
use we_core::store::Lru;

/// State format version of the weather engine (p4 3.15; Python was 2).
pub const STATE_VERSION: u32 = 3;
/// mm per 8766 h: precipitation is given per Earth Julian year of hours.
pub const EARTH_YEAR_H: f64 = 8766.0;
/// Relative humidity air near rain tends to (share of saturation) [unverified].
const RAIN_RH: f64 = 0.92;

/// The largest possible |anomaly| / sigma: 0.92 sqrt 24 + 0.40 sqrt 24 + 1.25 sqrt 20.
pub const ANOMALY_BOUND: f64 = 12.1;
/// Precipitation fades within this band below the saturation temperature, K.
pub const PHASE_BAND_K: f64 = 8.0;
/// Rain moisture and cloud fade over this many hours.
pub const MOIST_H: usize = 3;
/// Typical daily insolation range at mid-latitudes (diurnal forcing reference).
pub const DIURNAL_REF: f64 = 0.7;
/// [NEW] eccentric seasonal term damping over sea (thermal inertia). [unverified]
pub const ECC_SEA_DAMPING: f64 = 0.5;

/// A weather query point; `elevation_m` None = map elevation.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherPoint {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub elevation_m: Option<f64>,
}

impl WeatherPoint {
    pub fn new(lat_deg: f64, lon_deg: f64) -> WeatherPoint {
        WeatherPoint { lat_deg, lon_deg, elevation_m: None }
    }
    pub fn at(lat_deg: f64, lon_deg: f64, elevation_m: f64) -> WeatherPoint {
        WeatherPoint { lat_deg, lon_deg, elevation_m: Some(elevation_m) }
    }
}

/// Everything the engine is built from (the full state together with the seed).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherInput {
    pub climate: ClimateColumns,
    pub planet: PlanetParams,
}

/// Saved state: version, seed, climate hash and optionally the climate itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherState {
    pub version: u32,
    pub seed: Stream,
    pub climate_hash: Hash128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub climate: Option<WeatherInput>,
}

/// Cached per canonical point (p4 2.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Site {
    pub lat: f64,
    pub lon: f64,
    pub x: [f64; 3],
    pub east: [f64; 3],
    pub north: [f64; 3],
    pub sea: bool,
    pub h_m: f64,
    pub tm_k: f64,
    pub a_k: f64,
    pub b_k: f64,
    pub lag_rad: f64,
    pub precip_y: f64,
    pub sigma_t: f64,
    pub sigma_p: f64,
    pub a_p: f64,
    pub monsoon: f64,
    pub p_wet: f64,
    pub rh: f64,
    pub a_d: f64,
    pub a_slow: f64,
    pub t_floor_k: f64,
    pub t_limit_k: f64,
    pub phase_free: bool,
    pub liquid: bool,
    pub u: f64,
    pub v: f64,
    pub p_s_hpa: f64,
    /// [NEW] eccentric seasonal amplitude, K.
    pub ecc_k: f64,
}

/// Precipitation type. [NEW] (p4 8)
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrecipKind {
    None,
    Drizzle,
    Rain,
    Showers,
    FreezingRain,
    Sleet,
    Snow,
    Hail,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HourWeather {
    pub t_h: i64,
    pub day: i64,
    pub hour_of_day: u32,
    pub month: i64,
    pub temp_c: f64,
    pub dew_point_c: f64,
    pub rh_pct: f64,
    pub vapor_hpa: f64,
    pub pressure_hpa: f64,
    pub wind_ms: f64,
    /// Direction the wind blows FROM, 0 = N, 90 = E.
    pub wind_dir_deg: f64,
    pub gust_ms: f64,
    pub beaufort: u8,
    pub cloud: f64,
    pub rain_mm: f64,
    /// Water equivalent.
    pub snow_mm: f64,
    pub precip_mm: f64,
    pub fog: bool,
    pub thunder: bool,
    pub storm: bool,
    pub front: Option<Front>,
    pub cyclone: Option<StormKind>,
    pub cyclone_wind_ms: f64,
    pub feels_like_c: f64,
    pub wet_bulb_c: f64,
    pub sun_elevation_deg: f64,
    pub solar_phase: Option<f64>,
    /// [NEW] precipitation type and visibility (p4 8).
    pub precip_kind: PrecipKind,
    pub visibility_m: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DayWeather {
    pub day: i64,
    pub month: i64,
    pub lat: f64,
    pub lon: f64,
    pub temp_c: f64,
    pub temp_min_c: f64,
    pub temp_max_c: f64,
    pub temp_anomaly_k: f64,
    pub rh_pct: f64,
    pub vapor_hpa: f64,
    pub pressure_hpa: f64,
    pub wind_ms: f64,
    pub gust_max_ms: f64,
    pub cloud: f64,
    pub rain_mm: f64,
    pub snow_mm: f64,
    pub precip_mm: f64,
    pub fog_hours: u32,
    pub thunder_hours: u32,
    pub storm_hours: u32,
    pub fronts: BTreeSet<Front>,
    pub cyclones: BTreeSet<StormKind>,
    pub heatwave: bool,
    pub coldwave: bool,
    pub drought: bool,
    /// SPI-3 over the trailing 3 months ending at the day's end (p4 7.3 fixed: no look-ahead).
    pub spi3: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DroughtClass {
    Moderate,
    Severe,
    Extreme,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonthDetail {
    pub rain_mm: f64,
    pub snow_mm: f64,
    pub temp_min_c: f64,
    pub temp_max_c: f64,
    pub wet_days: u32,
    pub heatwave_days: u32,
    pub coldwave_days: u32,
    pub storm_days: u32,
    pub thunder_days: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonthWeather {
    pub month: i64,
    pub lat: f64,
    pub lon: f64,
    pub days: u32,
    pub temp_c: f64,
    pub norm_temp_c: f64,
    pub temp_anomaly_k: f64,
    pub precip_mm: f64,
    pub norm_precip_mm: f64,
    pub snow_mm_est: f64,
    pub spi3: f64,
    pub drought: bool,
    pub drought_class: Option<DroughtClass>,
    pub monsoon: bool,
    pub detail: Option<MonthDetail>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegionMean {
    pub temp_c: f64,
    pub precip_mm: f64,
    pub snow_mm: f64,
    pub wind_ms: f64,
    pub cloud: f64,
    pub rh_pct: f64,
    pub pressure_hpa: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegionDay {
    pub day: i64,
    pub center: (f64, f64),
    pub radius_km: f64,
    pub points: Vec<DayWeather>,
    pub mean: RegionMean,
    pub max_gust_ms: f64,
    pub storm_share: f64,
    pub wet_share: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanetMonth {
    pub month: i64,
    pub cells: Vec<MonthWeather>,
    pub mean_temp_c: f64,
    pub mean_precip_mm: f64,
    pub drought_share: f64,
    pub storms_active: usize,
}

type SiteKey = (u64, u64, Option<u64>);

#[derive(Clone, Debug)]
struct MonthCore {
    d0: i64,
    tbar: Vec<f64>,
    smooth: Vec<f64>,
    precip: Vec<f64>,
    conv: Vec<f64>,
}

#[derive(Clone, Debug)]
struct DayFields {
    month: i64,
    conv: f64,
    temps: Vec<f64>,
    rain: Vec<f64>,
    rate: Vec<f64>,
    us: Vec<f64>,
    vs: Vec<f64>,
    dps: Vec<f64>,
    cls: Vec<f64>,
    fronts: Vec<Option<Front>>,
    kinds: Vec<Option<StormKind>>,
    winds: Vec<f64>,
    base: (f64, f64, f64),
    before: (f64, f64, f64),
    after: (f64, f64, f64),
}

type ActiveSet = Arc<Vec<(ActiveStorm, Arc<Vec<Storm>>, usize)>>;

struct Caches {
    sites: Lru<SiteKey, Arc<Site>>,
    months: Lru<(SiteKey, i64), Arc<MonthCore>>,
    samples: Lru<(SiteKey, i64), StormEffect>,
    born: Lru<i64, Arc<Vec<Storm>>>,
    /// [NEW] storms prepared once per storm sample index, shared by every site (p4 8 batch evaluation).
    active: Lru<i64, ActiveSet>,
    bases: Lru<(SiteKey, i64), (f64, f64, f64)>,
    fields: Lru<(SiteKey, i64), Arc<DayFields>>,
    hours: Lru<(SiteKey, i64), Arc<Vec<HourWeather>>>,
}

impl Caches {
    fn new() -> Caches {
        Caches {
            sites: Lru::new(8192),
            months: Lru::new(4096),
            samples: Lru::new(60_000),
            born: Lru::new(2048),
            active: Lru::new(4096),
            bases: Lru::new(8192),
            fields: Lru::new(2048),
            hours: Lru::new(2048),
        }
    }
}

/// The engine. `&self` methods with interior caches; results are cache-independent.
pub struct WeatherEngine {
    seed: Stream,
    input: WeatherInput,
    cmap: ClimateMap,
    cal: WeatherCalendar,
    f_temp: Waves,
    f_precip: Waves,
    f_block: Waves,
    f_wet: Waves,
    v3: f64,
    storms: StormCatalog,
    hash: Hash128,
    m_eq: f64,
    caches: Mutex<Caches>,
}

impl core::fmt::Debug for WeatherEngine {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WeatherEngine").field("seed", &self.seed).field("hash", &self.hash).field("cells", &self.cmap.n).finish()
    }
}

/// Enforce the temperature floor on a block with mean `centre` and minimum `low` (< floor): p4 compresses
/// the block toward its mean by k = (centre - floor) / (centre - low) so the minimum lands on the floor.
/// [NEW] guard: when the block is flat (centre == low, e.g. one-day months) or its mean is already at or
/// below the floor, compression cannot reach the floor (0/0 or k = 0), so values are lifted to the floor
/// instead (v.max(floor)); the result is always finite.
fn floor_block(vals: &[f64], centre: f64, low: f64, floor: f64) -> Vec<f64> {
    let span = centre - low;
    if centre > floor && span > 1e-12 && span.is_finite() {
        let k = (centre - floor) / span;
        vals.iter().map(|v| (centre + k * (v - centre)).max(floor)).collect()
    } else {
        vals.iter().map(|v| v.max(floor)).collect()
    }
}

fn mean(xs: &[f64]) -> f64 {
    xs.iter().sum::<f64>() / xs.len().max(1) as f64
}

impl WeatherEngine {
    /// Build from climate columns, planet parameters and the weather stream.
    pub fn new(climate: ClimateColumns, planet: PlanetParams, seed: Stream) -> SkyResult<WeatherEngine> {
        planet.validate()?;
        let cmap = ClimateMap::new(&climate)?;
        let cal = WeatherCalendar::new(&planet);
        let y = planet.year_h;
        let low = ((0.2 * y).max(2.0 * cal.month_h), (30.0 * y).max(40.0 * cal.month_h));
        let f_temp = Waves::new(seed, "temp", 12, (1.2, 3.0), low);
        let f_precip = Waves::new(seed, "precip", 12, (1.2, 3.0), low);
        let f_block = Waves::new(seed, "block", 10, (2.0, 5.0), (120.0, 960.0));
        let f_wet = Waves::new(seed, "wet", 10, (6.0, 14.0), (36.0, 150.0));
        let v3 = f_precip.variance_of_mean(3.0 * cal.month_h).max(1e-9);
        let storms = StormCatalog::new(&cmap, &planet, seed, cal.day_h, cal.month_h, cal.locked);
        let input = WeatherInput { climate, planet };
        let hash = input.fingerprint();
        let m_eq = crate::astro::mean_from_true(-math::to_rad(input.planet.perihelion_deg), input.planet.eccentricity);
        Ok(WeatherEngine { seed, input, cmap, cal, f_temp, f_precip, f_block, f_wet, v3, storms, hash, m_eq, caches: Mutex::new(Caches::new()) })
    }

    pub fn planet(&self) -> &PlanetParams {
        &self.input.planet
    }
    pub fn climate_map(&self) -> &ClimateMap {
        &self.cmap
    }
    pub fn weather_calendar(&self) -> &WeatherCalendar {
        &self.cal
    }
    pub fn calendar(&self, t_h: f64) -> CalendarInfo {
        self.cal.info(t_h)
    }
    pub fn month_start(&self, month: i64) -> i64 {
        self.cal.month_start(month)
    }
    pub fn month_of_day(&self, day: i64) -> i64 {
        self.cal.month_of_day(day)
    }
    pub fn day_h(&self) -> u32 {
        self.cal.day_h
    }
    pub fn climate_hash(&self) -> Hash128 {
        self.hash
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Caches> {
        match self.caches.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }

    /// Drop every cache (results never change).
    pub fn clear_caches(&self) {
        *self.lock() = Caches::new();
    }

    // ------------------------------------------------------------------------------------ site

    fn canon(&self, p: WeatherPoint) -> SkyResult<(f64, f64, Option<f64>)> {
        let lat = within(p.lat_deg, -90.0, 90.0, "lat_deg")?;
        let lon = fin(p.lon_deg, "lon_deg")?;
        let lon = if lat.abs() == 90.0 { 0.0 } else { wrap_lon(lon) };
        let elev = match p.elevation_m {
            Some(e) => {
                let r = self.input.planet.radius_km * 1000.0;
                Some(within(e, -0.005 * r, 0.02 * r, "elevation_m")? + 0.0)
            }
            None => None,
        };
        Ok((lat + 0.0, lon, elev))
    }

    /// The site of a point (cached; public so hot paths can keep it).
    pub fn site(&self, p: WeatherPoint) -> SkyResult<Arc<Site>> {
        let (lat, lon, elev) = self.canon(p)?;
        let key: SiteKey = (lat.to_bits(), lon.to_bits(), elev.map(f64::to_bits));
        if let Some(s) = self.lock().sites.get(&key) {
            return Ok(Arc::clone(s));
        }
        let s = Arc::new(self.build_site(lat, lon, elev));
        self.lock().sites.insert(key, Arc::clone(&s));
        Ok(s)
    }

    fn key_of(s: &Site) -> SiteKey {
        (s.lat.to_bits(), s.lon.to_bits(), Some(s.h_m.to_bits()))
    }

    fn build_site(&self, lat: f64, lon: f64, elev: Option<f64>) -> Site {
        let pl = &self.input.planet;
        let c = self.cmap.sample(lat, lon);
        let locked = self.cal.locked;
        let (mut a, mut b) = season_terms(&c, lat, pl, locked);
        let press = pl.pressure_bar.max(1e-4);
        let mut h = c.h;
        let mut tm = c.tm;
        let lapse = 6.5 * pl.gravity_g * (press / 0.1).min(1.0);
        if let Some(e) = elev {
            tm = (tm - lapse * (e - h) / 1000.0).max(tm.min(0.72 * c.tm));
            h = e;
            let (a2, b2) = limit_season(a, b, tm);
            a = a2;
            b = b2;
        }
        let t_floor = (0.25 * tm).max(3.0);
        let (pr, lr) = (math::to_rad(lat), math::to_rad(lon));
        let sinl = math::sin(pr);
        let sea = c.sea;
        let coarse = self.cmap.land_share(lat, lon);
        let p = c.precip;
        let mut sigma_t = (0.45 + 2.6 * sinl * sinl) * if sea { 0.55 } else { 1.0 } * math::powf(press, -0.25).clamp(0.3, 1.6);
        sigma_t = sigma_t.min(0.2 * tm / ANOMALY_BOUND);
        let sigma_p = 0.30 + 0.45 * math::exp(-p / 500.0);
        let hadley = (30.0 * math::powf(pl.rotation_h.abs() / 24.0, 0.33)).clamp(20.0, 85.0);
        let (mut mon, mut med) = (0.0, 0.0);
        if !locked && pl.obliquity_deg > 3.0 {
            mon = 0.80 * math::exp(-math::powi((lat.abs() - 0.6 * hadley) / (0.4 * hadley), 2));
            mon *= (4.0 * coarse * (1.0 - coarse) + 0.25 * coarse).clamp(0.0, 1.0);
            mon *= (pl.obliquity_deg / 15.0).clamp(0.0, 1.0);
            if !sea || coarse > 0.2 {
                med = 0.55 * math::exp(-math::powi((lat.abs() - 1.2 * hadley) / (0.2 * hadley), 2)) * (1.0 - coarse);
            }
        }
        let sgn = if lat >= 0.0 { 1.0 } else { -1.0 };
        let a_p = if locked { 0.0 } else { (sgn * (mon + 0.12 - med)).clamp(-0.9, 0.9) };
        let p_wet = if p > 0.0 { 0.03 + 0.55 * (1.0 - math::exp(-p / 900.0)) } else { 0.0 };
        let rh = if p <= 0.0 {
            (0.05f64 + 0.1 * if sea { 1.0 } else { 0.0 }).clamp(0.01, 0.2)
        } else {
            (0.32 + 0.42 * (1.0 - math::exp(-p / 700.0)) + if sea { 0.14 } else { 0.0 }).clamp(0.08, 0.92)
        };
        let rot_f = math::sqrt(self.cal.solar_h.unwrap_or(24.0) / 24.0).clamp(0.4, 5.0);
        let mut a_d = if sea { 0.6 } else { 6.0 } * rot_f * math::powf(press, -0.37).clamp(0.05, 25.0);
        if locked {
            a_d = 0.0;
        }
        a_d = a_d.min(150.0).min(0.45 * tm);
        let a_slow = a_d.min(0.15 * tm) * math::cos(pr);
        let (u, v) = self.prevailing(&c, lat, lon, hadley);
        let lapse_m = (lapse * 1e-3).max(1e-5);
        let t_sea = (c.tm + lapse_m * c.h).max(30.0);
        let p_s = ph::pressure_at_height_hpa(1013.25 * pl.pressure_bar, h, pl.gravity_g, t_sea, lapse_m, Some(0.72 * t_sea));
        let t_limit = ph::saturation_temp_k(p_s);
        let ecc_k = if locked { 0.0 } else { tm * pl.eccentricity / 2.0 * if sea { ECC_SEA_DAMPING } else { 1.0 } };
        let t_top = tm + a.abs() + b.abs() + ecc_k.abs() + ANOMALY_BOUND * sigma_t + a_slow;
        Site {
            lat,
            lon,
            x: unit(lat, lon),
            east: [-math::sin(lr), math::cos(lr), 0.0],
            north: [-sinl * math::cos(lr), -sinl * math::sin(lr), math::cos(pr)],
            sea,
            h_m: h,
            tm_k: tm,
            a_k: a,
            b_k: b,
            lag_rad: season_lag(sea, self.cal.month_h, self.cal.year_h, locked),
            precip_y: p,
            sigma_t,
            sigma_p,
            a_p,
            monsoon: mon,
            p_wet,
            rh,
            a_d,
            a_slow,
            t_floor_k: t_floor,
            t_limit_k: t_limit,
            phase_free: t_top + PHASE_BAND_K < t_limit,
            liquid: p_s >= ph::TRIPLE_HPA,
            u,
            v,
            p_s_hpa: p_s,
            ecc_k,
        }
    }

    fn prevailing(&self, c: &crate::weather::climate::CellSample, lat: f64, lon: f64, hadley: f64) -> (f64, f64) {
        let pl = &self.input.planet;
        let press = pl.pressure_bar.clamp(0.01, 5.0);
        let base = if c.sea { 5.5 } else { 3.5 } * math::powf(press, -0.2);
        if let (Some(u), Some(v)) = (c.wind_u, c.wind_v) {
            return (u, v);
        }
        if self.cal.locked {
            let x = unit(lat, lon - pl.substellar_lon_deg);
            // p4 7.1 fixed: both components vanish at the substellar point.
            if x[0] >= 0.999 {
                return (0.0, 0.0);
            }
            let (pr, lr) = (math::to_rad(lat), math::to_rad(lon - pl.substellar_lon_deg));
            let e = -math::sin(lr);
            let n = -math::sin(pr) * math::cos(lr);
            let mut m = math::hypot(e, n);
            if m == 0.0 {
                m = 1.0;
            }
            return (base * e / m, base * n / m);
        }
        let al = lat.abs();
        let sgn = if lat >= 0.0 { 1.0 } else { -1.0 };
        let rot = if pl.rotation_h > 0.0 { 1.0 } else { -1.0 };
        if al < hadley {
            (-base * rot, -0.45 * base * sgn)
        } else if al < 88.0f64.min(hadley * 2.0) {
            (base * rot, 0.35 * base * sgn)
        } else {
            (-0.7 * base * rot, -0.3 * base * sgn)
        }
    }

    // ------------------------------------------------------------------------------------ temperature

    fn theta(&self, t: f64, lag: f64) -> f64 {
        2.0 * PI * (t / self.cal.year_h - 0.25) - lag
    }

    /// Mean anomaly of the orbit at weather hour t ([NEW] eccentric term).
    fn mean_anomaly(&self, t: f64) -> f64 {
        self.m_eq + TAU * t / self.cal.year_h
    }

    fn norm_mean(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        let mid = 0.5 * (t0 + t1);
        let half = 0.5 * (t1 - t0);
        let w = TAU / self.cal.year_h;
        let th = self.theta(mid, s.lag_rad);
        let mut val = s.tm_k;
        if s.a_k != 0.0 {
            val += s.a_k * sinc(w * half) * math::cos(th);
        }
        if s.b_k != 0.0 {
            val += s.b_k * sinc(2.0 * w * half) * math::cos(2.0 * th);
        }
        if s.ecc_k != 0.0 {
            val += s.ecc_k * sinc(w * half) * math::cos(self.mean_anomaly(mid) - s.lag_rad);
        }
        val
    }

    fn slow_diurnal(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        let Some(sh) = self.cal.solar_h else { return 0.0 };
        if self.cal.fast_day || s.a_slow == 0.0 {
            return 0.0;
        }
        let w = TAU / sh;
        let half = 0.5 * (t1 - t0);
        let phase = TAU * (self.cal.spin * s.lon / 360.0 + self.cal.solar_phase0 - 0.625);
        s.a_slow * sinc(w * half) * math::cos(w * 0.5 * (t0 + t1) + phase)
    }

    fn anomaly_mean(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        s.sigma_t * (0.92 * self.f_temp.mean(s.x, t0, t1) - 0.40 * self.f_precip.mean(s.x, t0, t1) + 1.25 * self.f_block.mean(s.x, t0, t1))
    }

    fn temp_mean_k(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        self.norm_mean(s, t0, t1) + self.anomaly_mean(s, t0, t1) + self.slow_diurnal(s, t0, t1)
    }

    // ------------------------------------------------------------------------------------ precipitation

    fn precip_norm(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        if s.precip_y <= 0.0 {
            return 0.0;
        }
        let mid = 0.5 * (t0 + t1);
        let half = 0.5 * (t1 - t0);
        let w = TAU / self.cal.year_h;
        let cosv = sinc(w * half) * math::cos(self.theta(mid, s.lag_rad));
        s.precip_y / EARTH_YEAR_H * (t1 - t0) * (1.0 + s.a_p * cosv)
    }

    fn precip_month(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        let norm = self.precip_norm(s, t0, t1);
        if norm <= 0.0 {
            return 0.0;
        }
        let z = self.f_precip.mean(s.x, t0, t1);
        // p4 7.2 fixed: the normaliser uses the real month length.
        let log_norm = self.f_precip.log_norm(s.sigma_p, t1 - t0);
        let mut total = norm * math::exp(s.sigma_p * z - log_norm);
        if !s.phase_free {
            total *= ((s.t_limit_k - self.temp_mean_k(s, t0, t1)) / PHASE_BAND_K).clamp(0.0, 1.0);
        }
        total
    }

    fn spi3(&self, s: &Site, t1: f64) -> f64 {
        self.f_precip.mean(s.x, t1 - 3.0 * self.cal.month_h, t1) / math::sqrt(self.v3)
    }

    // ------------------------------------------------------------------------------------ storms

    fn born_on(&self, day: i64) -> Arc<Vec<Storm>> {
        if let Some(v) = self.lock().born.get(&day) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.storms.generate(day, self.cal.month_h, self.cal.locked));
        self.lock().born.insert(day, Arc::clone(&v));
        v
    }

    fn active_at(&self, t: f64) -> Vec<(ActiveStorm, Arc<Vec<Storm>>, usize)> {
        let mut out = Vec::new();
        for day in self.storms.birth_days_for(t) {
            let born = self.born_on(day);
            for i in 0..born.len() {
                if let Some(a) = storms::prepare(&born[i], t, self.storms.radius_km(), (day, i)) {
                    out.push((a, Arc::clone(&born), i));
                }
            }
        }
        out
    }

    /// Active storms at storm sample index k, shared across sites. Identical to active_at(k * sample_h).
    fn active_sample(&self, k: i64) -> ActiveSet {
        if let Some(v) = self.lock().active.get(&k) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.active_at(k as f64 * self.cal.sample_h));
        self.lock().active.insert(k, Arc::clone(&v));
        v
    }

    fn sample(&self, s: &Site, k: i64) -> StormEffect {
        let key = (Self::key_of(s), k);
        if let Some(v) = self.lock().samples.get(&key) {
            return *v;
        }
        let act = self.active_sample(k);
        let pairs: Vec<(ActiveStorm, &Storm)> = act.iter().map(|(a, v, i)| (a.clone(), &v[*i])).collect();
        let v = storms::effect(&pairs, s.x, s.east, s.north);
        self.lock().samples.insert(key, v);
        v
    }

    /// Storms born on a weather day.
    pub fn storms_born_on(&self, day: i64) -> Arc<Vec<Storm>> {
        self.born_on(day)
    }

    /// Storms active at weather hour t, sorted by id.
    pub fn storms_at(&self, t_h: f64) -> SkyResult<Vec<StormListing>> {
        let t = fin(t_h, "t_h")?;
        let mut rows: Vec<StormListing> = self.active_at(t).iter().map(|(a, v, i)| storms::listing_row(a, &v[*i])).collect();
        rows.sort_by_key(|r| r.id);
        Ok(rows)
    }

    // ------------------------------------------------------------------------------------ month core

    fn month_core(&self, s: &Site, month: i64) -> Arc<MonthCore> {
        let key = (Self::key_of(s), month);
        if let Some(v) = self.lock().months.get(&key) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.build_month_core(s, month));
        self.lock().months.insert(key, Arc::clone(&v));
        v
    }

    fn build_month_core(&self, s: &Site, month: i64) -> MonthCore {
        let d0 = self.cal.month_start(month);
        let d1 = self.cal.month_start(month + 1);
        let n = (d1 - d0).max(1) as usize;
        let dh = f64::from(self.cal.day_h);
        let ns = i64::from(self.cal.samples_per_day);
        let (t0, t1) = (d0 as f64 * dh, d1 as f64 * dh);
        let mut temps = Vec::with_capacity(n);
        let mut raw = Vec::with_capacity(n);
        let mut rains = Vec::with_capacity(n);
        let mut gs = Vec::with_capacity(n);
        for i in 0..n {
            let day = d0 + i as i64;
            let a = day as f64 * dh;
            temps.push(self.temp_mean_k(s, a, a + dh));
            let smp: Vec<StormEffect> = (0..=ns).map(|j| self.sample(s, day * ns + j)).collect();
            let nsf = ns as f64;
            let sum_t: f64 = smp.iter().map(|v| v.d_t).sum();
            let sum_r: f64 = smp.iter().map(|v| v.rain_mm_h).sum();
            raw.push((sum_t - 0.5 * (smp[0].d_t + smp[ns as usize].d_t)) / nsf);
            rains.push(((sum_r - 0.5 * (smp[0].rain_mm_h + smp[ns as usize].rain_mm_h)) / nsf - 0.22).max(0.0));
            gs.push(self.f_wet.value(s.x, a + 0.5 * dh));
        }
        let mean_raw = mean(&raw);
        let bumps: Vec<f64> = (0..n).map(|i| math::sin(PI * (i as f64 + 0.5) / n as f64)).collect();
        let bm = mean(&bumps);
        let mut smooth: Vec<f64> = (0..n).map(|i| temps[i] - mean_raw * bumps[i] / bm).collect();
        let mut tbar: Vec<f64> = (0..n).map(|i| smooth[i] + raw[i]).collect();
        let low = tbar.iter().copied().fold(f64::INFINITY, f64::min);
        if low < s.t_floor_k {
            let mt = mean(&tbar);
            tbar = floor_block(&tbar, mt, low, s.t_floor_k);
            smooth = (0..n).map(|i| tbar[i] - raw[i]).collect();
        }
        let total = self.precip_month(s, t0, t1);
        let p_norm = self.precip_norm(s, t0, t1);
        let ratio = if p_norm > 0.0 { total / p_norm } else { 0.0 };
        let pw = if p_norm > 0.0 {
            (s.p_wet * math::sqrt(ratio.max(0.0)) * (p_norm / (s.precip_y / EARTH_YEAR_H * (t1 - t0)).max(1e-12))).clamp(0.005, 0.92)
        } else {
            0.0
        };
        let thr = if pw > 0.0 { math::norm_inv(1.0 - pw) } else { 9.0 };
        let mut conv: Vec<f64> = gs.iter().map(|g| (g - thr).max(0.0)).collect();
        let allowed: Vec<bool> = (0..n).map(|i| s.phase_free || tbar[i] < s.t_limit_k).collect();
        let mut weights: Vec<f64> = (0..n).map(|i| if allowed[i] { conv[i] + 1.2 * rains[i] } else { 0.0 }).collect();
        let mut sw: f64 = weights.iter().sum();
        if total > 0.0 && sw <= 0.0 {
            let best = (0..n).filter(|&i| allowed[i]).max_by(|&i, &j| gs[i].total_cmp(&gs[j]).then(j.cmp(&i)));
            if let Some(b) = best {
                weights[b] = 1.0;
                conv[b] = 1.0;
                sw = 1.0;
            }
        }
        let precip: Vec<f64> = weights.iter().map(|w| if sw > 0.0 { total * w / sw } else { 0.0 }).collect();
        MonthCore { d0, tbar, smooth, precip, conv }
    }

    // ------------------------------------------------------------------------------------ days and hours

    fn smooth_day(&self, s: &Site, day: i64) -> f64 {
        let mc = self.month_core(s, self.cal.month_of_day(day));
        mc.smooth[(day - mc.d0) as usize]
    }

    fn day_base(&self, s: &Site, day: i64) -> (f64, f64, f64) {
        let key = (Self::key_of(s), day);
        if let Some(v) = self.lock().bases.get(&key) {
            return *v;
        }
        let mc = self.month_core(s, self.cal.month_of_day(day));
        let i = (day - mc.d0) as usize;
        let ns = i64::from(self.cal.samples_per_day);
        let mean_cl = (0..ns).map(|j| self.sample(s, day * ns + j).cloud).sum::<f64>() / ns as f64;
        let cloud0 = (0.12 + 0.75 * s.rh * s.rh + 0.10 * mc.conv[i].min(2.0)).clamp(0.02, 0.95);
        let p_day = mc.precip[i];
        let wet = if p_day > 0.0 { p_day / (p_day + 3.0) } else { 0.0 };
        let rh_day = (s.rh + 0.12 * wet + 0.25 * mean_cl - 0.04).clamp(0.03, 0.97);
        let es = ph::es_hpa(mc.tbar[i] - 273.15);
        let e_day = if self.cmap.wet { rh_day * es } else { 0.15 * es };
        let amp = 1.0 - 0.6 * (cloud0 + mean_cl).clamp(0.0, 1.0);
        let v = (e_day, cloud0, amp);
        self.lock().bases.insert(key, v);
        v
    }

    fn phase_at(&self, s: &Site, moment: f64) -> f64 {
        match self.cal.solar_phase(moment, s.lon) {
            Some(p) => p,
            None => pymod(moment / f64::from(self.cal.day_h) + s.lon / 360.0, 1.0),
        }
    }

    /// Declination at weather hour t (shared astronomy; eccentric orbits use the true longitude).
    fn declination(&self, t: f64) -> f64 {
        let pl = &self.input.planet;
        let frac = pymod(t / self.cal.year_h, 1.0);
        let (lam, _) = crate::astro::solar_longitude_at_year_fraction(frac, pl.eccentricity, math::to_rad(pl.perihelion_deg));
        crate::astro::declination(math::to_rad(pl.obliquity_deg), lam)
    }

    fn across(f: &DayFields, n: usize, x: f64) -> f64 {
        let pick = |b: &(f64, f64, f64)| match n {
            0 => b.0,
            1 => b.1,
            _ => b.2,
        };
        let base = pick(&f.base);
        let other = if x < 0.0 { pick(&f.before) } else { pick(&f.after) };
        base + x.abs() * (other - base)
    }

    fn fields(&self, s: &Site, day: i64) -> Arc<DayFields> {
        let key = (Self::key_of(s), day);
        if let Some(v) = self.lock().fields.get(&key) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.build_fields(s, day));
        self.lock().fields.insert(key, Arc::clone(&v));
        v
    }

    fn build_fields(&self, s: &Site, day: i64) -> DayFields {
        let month = self.cal.month_of_day(day);
        let mc = self.month_core(s, month);
        let i = (day - mc.d0) as usize;
        let tbar = mc.tbar[i];
        let p_day = mc.precip[i];
        let conv = mc.conv[i];
        let d = self.cal.day_h as usize;
        let dh = f64::from(self.cal.day_h);
        let ns = i64::from(self.cal.samples_per_day);
        let smp: Vec<StormEffect> = (0..=ns).map(|j| self.sample(s, day * ns + j)).collect();
        let mut f = DayFields {
            month,
            conv,
            temps: Vec::with_capacity(d),
            rain: Vec::new(),
            rate: Vec::with_capacity(d),
            us: Vec::with_capacity(d),
            vs: Vec::with_capacity(d),
            dps: Vec::with_capacity(d),
            cls: Vec::with_capacity(d),
            fronts: Vec::with_capacity(d),
            kinds: Vec::with_capacity(d),
            winds: Vec::with_capacity(d),
            base: self.day_base(s, day),
            before: self.day_base(s, day - 1),
            after: self.day_base(s, day + 1),
        };
        let mid_t = mc.smooth[i];
        let left = 0.5 * (self.smooth_day(s, day - 1) + mid_t);
        let right = 0.5 * (mid_t + self.smooth_day(s, day + 1));
        let delta = right - left;
        let curve = 6.0 * (mid_t - 0.5 * (left + right));
        let mut shape = Vec::with_capacity(d);
        let drag = if s.sea { 1.0 } else { 0.72 };
        for h in 0..d {
            let t = day as f64 * dh + h as f64 + 0.5;
            let pos = (t - day as f64 * dh) / self.cal.sample_h;
            let j = (pos.floor() as usize).min(ns as usize - 1);
            let fr = pos - j as f64;
            let (a, b) = (&smp[j], &smp[j + 1]);
            let mix = |x: f64, y: f64| x + fr * (y - x);
            let frac = self.phase_at(s, t);
            let xi = (h as f64 + 0.5) / dh;
            let mut val = mix(a.d_t, b.d_t) + left + xi * (delta + curve * (1.0 - xi)) - mid_t;
            if self.cal.fast_day && !self.cal.locked {
                let force = ph::diurnal_forcing(s.lat, self.declination(t)) / DIURNAL_REF;
                val += s.a_d * Self::across(&f, 2, xi - 0.5) * force.min(1.25) * self.cal.hour_avg * math::cos(TAU * (frac - 0.625));
            } else if !self.cal.locked {
                val += self.slow_diurnal(s, t - 0.5, t + 0.5);
            }
            shape.push(val);
            let after = if s.sea {
                math::exp(0.7 * math::cos(TAU * (frac - 0.2)))
            } else {
                math::exp(1.6 * math::cos(TAU * (frac - 0.67)))
            };
            f.rate.push(mix(a.rain_mm_h, b.rain_mm_h) + conv * after);
            f.us.push(s.u + drag * mix(a.du, b.du));
            f.vs.push(s.v + drag * mix(a.dv, b.dv));
            f.dps.push(mix(a.d_p, b.d_p));
            f.cls.push(mix(a.cloud, b.cloud));
            let near = if fr < 0.5 { a } else { b };
            f.fronts.push(near.front);
            f.kinds.push(near.kind);
            f.winds.push(mix(a.best_wind, b.best_wind));
        }
        let ms = mean(&shape);
        let mut temps: Vec<f64> = shape.iter().map(|v| tbar + v - ms).collect();
        let low = temps.iter().copied().fold(f64::INFINITY, f64::min);
        if low < s.t_floor_k {
            temps = floor_block(&temps, tbar, low, s.t_floor_k);
        }
        if !s.phase_free {
            for h in 0..d {
                if temps[h] >= s.t_limit_k {
                    f.rate[h] = 0.0;
                }
            }
        }
        let top = f.rate.iter().copied().fold(0.0, f64::max);
        let kept: Vec<f64> = f.rate.iter().map(|&r| if top > 0.0 && r >= 0.4 * top { (r / top) * (r / top) } else { 0.0 }).collect();
        let sr: f64 = kept.iter().sum();
        let mut rain: Vec<f64> = kept.iter().map(|r| if sr > 0.0 { p_day * r / sr } else { 0.0 }).collect();
        if p_day > 0.0 && sr <= 0.0 {
            if s.phase_free {
                rain = vec![p_day / dh; d];
            } else {
                let cold = (0..d).min_by(|&x, &y| temps[x].total_cmp(&temps[y]).then(x.cmp(&y))).unwrap_or(0);
                rain = (0..d).map(|n| if n == cold { p_day } else { 0.0 }).collect();
            }
        }
        f.temps = temps;
        f.rain = rain;
        f
    }

    fn sun_elevation(&self, s: &Site, t: f64) -> f64 {
        let pl = &self.input.planet;
        if self.cal.locked {
            let v = unit(0.0, pl.substellar_lon_deg);
            return math::to_deg(math::asin(crate::astro::dot(s.x, v).clamp(-1.0, 1.0)));
        }
        let frac = self.phase_at(s, t);
        ph::sun_elevation_deg(s.lat, self.declination(t), TAU * (frac - 0.5))
    }

    fn hours_of(&self, s: &Site, day: i64) -> Arc<Vec<HourWeather>> {
        let key = (Self::key_of(s), day);
        if let Some(v) = self.lock().hours.get(&key) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.build_hours(s, day));
        self.lock().hours.insert(key, Arc::clone(&v));
        v
    }

    fn build_hours(&self, s: &Site, day: i64) -> Vec<HourWeather> {
        let fd = self.fields(s, day);
        let prev = self.fields(s, day - 1);
        let next = self.fields(s, day + 1);
        let d = self.cal.day_h as usize;
        let dh = f64::from(self.cal.day_h);
        let reach = MOIST_H;
        let mut line = Vec::with_capacity(d + 2 * reach);
        for j in 0..reach {
            let idx = d as i64 - reach as i64 + j as i64;
            line.push(if idx >= 0 { prev.rain[idx as usize] } else { 0.0 });
        }
        line.extend_from_slice(&fd.rain);
        for j in 0..reach {
            line.push(next.rain.get(j).copied().unwrap_or(0.0));
        }
        let mut rows = Vec::with_capacity(d);
        for h in 0..d {
            let t = day * i64::from(self.cal.day_h) + h as i64;
            let pr = fd.rain[h];
            let x = (h as f64 + 0.5) / dh - 0.5;
            let p_h = (s.p_s_hpa + fd.dps[h]).max(0.5 * s.p_s_hpa);
            let tc = fd.temps[h] - 273.15;
            let es = ph::es_hpa(tc);
            let mut e = Self::across(&fd, 0, x).min(es);
            let gaps = (0..=2 * reach).filter(|&k| line[h + k] > 0.0).map(|k| (k as i64 - reach as i64).unsigned_abs()).min();
            let moist = gaps.map_or(0.0, |g| 1.0 - g as f64 / (reach as f64 + 1.0));
            if self.cmap.wet && moist > 0.0 {
                // [NEW] Air near rain is moistened toward RAIN_RH of saturation, but never above the
                // saturation vapour pressure at the temperature of the falling drops (the wet bulb of
                // the air before it was moistened): evaporation cannot carry more vapour than that.
                // The old rule raised hot air to 92 % of saturation at its own temperature, which
                // gave wet-bulb temperatures above 35 C for days (requests/we-sky.md).
                let target = ph::rain_vapor_target_hpa(tc, e, RAIN_RH);
                if target > e {
                    e += moist * (target - e);
                }
            }
            e = e.min(0.5 * p_h);
            let rh = 100.0 * (e / es.max(1e-9)).clamp(0.0, 1.0);
            let tw = ph::wet_bulb_c(tc, rh);
            let sf = if pr > 0.0 { if s.liquid { ph::snow_fraction(tw) } else { 1.0 } } else { 0.0 };
            let snow = pr * sf;
            let rain = pr - snow;
            let lst = self.phase_at(s, t as f64 + 0.5);
            let mixf = 1.0 + if s.sea { 0.05 } else { 0.22 } * math::cos(TAU * (lst - 0.6));
            let speed = (math::hypot(fd.us[h], fd.vs[h]) * mixf).max(0.2);
            let gust = speed * (1.45 + if pr > 1.0 { 0.35 } else { 0.0 });
            let wdir = pymod(math::to_deg(math::atan2(-fd.us[h], -fd.vs[h])), 360.0);
            let mut cl = (Self::across(&fd, 1, x) + fd.cls[h] + 0.3 * moist).clamp(0.0, 1.0).max(0.7 * moist);
            if !self.cmap.wet {
                cl = 0.0;
            }
            let fog = rh >= 94.0 && speed < 4.0 && pr <= 0.0 && self.cmap.wet && tc > -30.0;
            let conv_share = if fd.rate[h] > 0.0 { fd.conv / (fd.rate[h] + 1e-9) } else { 0.0 };
            let thunder = pr >= 0.6 && tc >= 10.0 && e >= 9.0 && (conv_share > 0.15 || fd.kinds[h] == Some(StormKind::Tropical));
            let storm = speed >= 24.5;
            let sun = self.sun_elevation(s, t as f64 + 0.5);
            let kind = crate::weather::extras::precip_kind(pr, sf, tc, tw, thunder, conv_share);
            rows.push(HourWeather {
                t_h: t,
                day,
                hour_of_day: h as u32,
                month: fd.month,
                temp_c: tc,
                dew_point_c: if e > 1e-5 { ph::dew_point_c(e) } else { -100.0 },
                rh_pct: rh,
                vapor_hpa: e,
                pressure_hpa: p_h.max(1e-6),
                wind_ms: speed,
                wind_dir_deg: wdir,
                gust_ms: gust,
                beaufort: ph::beaufort(speed),
                cloud: cl,
                rain_mm: rain,
                snow_mm: snow,
                precip_mm: pr,
                fog,
                thunder,
                storm,
                front: fd.fronts[h],
                cyclone: if fd.winds[h] >= 8.0 { fd.kinds[h] } else { None },
                cyclone_wind_ms: fd.winds[h],
                feels_like_c: ph::feels_like_c(tc, rh, speed),
                wet_bulb_c: tw,
                sun_elevation_deg: sun,
                solar_phase: if self.cal.solar_h.is_some() { Some(lst) } else { None },
                precip_kind: kind,
                visibility_m: crate::weather::extras::visibility_m(fog, kind, pr),
            });
        }
        rows
    }

    // ------------------------------------------------------------------------------------ public levels

    fn index(v: f64, field: &'static str) -> SkyResult<i64> {
        let v = fin(v, field)?;
        if v.fract() != 0.0 || v.abs() > 9.0e15 {
            return Err(crate::error::invalid(field, "must be a whole number"));
        }
        Ok(v as i64)
    }

    /// Weather of the hour containing t_h.
    pub fn hour(&self, p: WeatherPoint, t_h: f64) -> SkyResult<HourWeather> {
        let t = fin(t_h, "t_h")?;
        let s = self.site(p)?;
        let hour = t.floor() as i64;
        let dh = i64::from(self.cal.day_h);
        let day = hour.div_euclid(dh);
        Ok(self.hours_of(&s, day)[(hour - day * dh) as usize])
    }

    /// `count` consecutive hours from floor(t0_h), oldest first.
    pub fn hours(&self, p: WeatherPoint, t0_h: i64, count: usize) -> SkyResult<Vec<HourWeather>> {
        (0..count).map(|i| self.hour(p, (t0_h + i as i64) as f64)).collect()
    }

    /// [NEW] (p4 8) Batch / tile evaluation: `count` hours from t0_h at every point (outer index = point,
    /// in input order). The tile is walked day-major, so each storm sample time is prepared once and
    /// shared by all points. Every row equals `hours(p, t0_h, count)` exactly.
    pub fn hours_tile(&self, points: &[WeatherPoint], t0_h: i64, count: usize) -> SkyResult<Vec<Vec<HourWeather>>> {
        let sites = points.iter().map(|p| self.site(*p)).collect::<SkyResult<Vec<_>>>()?;
        let mut out: Vec<Vec<HourWeather>> = sites.iter().map(|_| Vec::with_capacity(count)).collect();
        if count == 0 {
            return Ok(out);
        }
        let t1 = t0_h + count as i64; // exclusive
        let dh = i64::from(self.cal.day_h);
        for day in t0_h.div_euclid(dh)..=(t1 - 1).div_euclid(dh) {
            for (s, rows) in sites.iter().zip(out.iter_mut()) {
                let day_rows = self.hours_of(s, day);
                rows.extend(day_rows.iter().filter(|r| r.t_h >= t0_h && r.t_h < t1).copied());
            }
        }
        Ok(out)
    }

    fn day_temp_anom(&self, s: &Site, day: i64) -> f64 {
        let mc = self.month_core(s, self.cal.month_of_day(day));
        let a = day as f64 * f64::from(self.cal.day_h);
        mc.tbar[(day - mc.d0) as usize] - self.norm_mean(s, a, a + f64::from(self.cal.day_h))
    }

    fn wave_flags(&self, s: &Site, day: i64) -> (bool, bool, f64) {
        let limit = 1.5 * math::sqrt(s.sigma_t * s.sigma_t * (0.92 * 0.92 + 0.4 * 0.4 + 1.25 * 1.25) + 2.0);
        let an: Vec<f64> = (-2..=2).map(|k| self.day_temp_anom(s, day + k)).collect();
        let heat = (0..3).any(|i| an[i..i + 3].iter().all(|&v| v >= limit));
        let cold = (0..3).any(|i| an[i..i + 3].iter().all(|&v| v <= -limit));
        (heat && an[2] >= limit, cold && an[2] <= -limit, an[2])
    }

    /// Daily aggregate.
    pub fn day(&self, p: WeatherPoint, day: f64) -> SkyResult<DayWeather> {
        let day = Self::index(day, "day")?;
        let s = self.site(p)?;
        let rows = self.hours_of(&s, day);
        let n = rows.len() as f64;
        let (heat, cold, anom) = self.wave_flags(&s, day);
        let mo = self.cal.month_of_day(day);
        let spi = self.spi3(&s, (day + 1) as f64 * f64::from(self.cal.day_h));
        let avg = |f: &dyn Fn(&HourWeather) -> f64| rows.iter().map(f).sum::<f64>() / n;
        Ok(DayWeather {
            day,
            month: mo,
            lat: s.lat,
            lon: s.lon,
            temp_c: avg(&|r| r.temp_c),
            temp_min_c: rows.iter().map(|r| r.temp_c).fold(f64::INFINITY, f64::min),
            temp_max_c: rows.iter().map(|r| r.temp_c).fold(f64::NEG_INFINITY, f64::max),
            temp_anomaly_k: anom,
            rh_pct: avg(&|r| r.rh_pct),
            vapor_hpa: avg(&|r| r.vapor_hpa),
            pressure_hpa: avg(&|r| r.pressure_hpa),
            wind_ms: avg(&|r| r.wind_ms),
            gust_max_ms: rows.iter().map(|r| r.gust_ms).fold(0.0, f64::max),
            cloud: avg(&|r| r.cloud),
            rain_mm: rows.iter().map(|r| r.rain_mm).sum(),
            snow_mm: rows.iter().map(|r| r.snow_mm).sum(),
            precip_mm: rows.iter().map(|r| r.precip_mm).sum(),
            fog_hours: rows.iter().filter(|r| r.fog).count() as u32,
            thunder_hours: rows.iter().filter(|r| r.thunder).count() as u32,
            storm_hours: rows.iter().filter(|r| r.storm).count() as u32,
            fronts: rows.iter().filter_map(|r| r.front).collect(),
            cyclones: rows.iter().filter_map(|r| r.cyclone).collect(),
            heatwave: heat,
            coldwave: cold,
            drought: spi <= -1.0,
            spi3: spi,
        })
    }

    fn month_fast(&self, s: &Site, month: i64) -> MonthWeather {
        let d0 = self.cal.month_start(month);
        let d1 = self.cal.month_start(month + 1);
        let dh = f64::from(self.cal.day_h);
        let (t0, t1) = (d0 as f64 * dh, d1 as f64 * dh);
        let temp = self.temp_mean_k(s, t0, t1);
        let norm_t = self.norm_mean(s, t0, t1);
        let precip = self.precip_month(s, t0, t1);
        let norm_p = self.precip_norm(s, t0, t1);
        let spi = self.spi3(s, t1);
        let spread = 2.2 + s.a_d * 0.6;
        let snow_est = precip * math::norm_cdf((273.15 + 0.8 - temp) / spread.max(0.5));
        let seasonal = 1.0 + s.a_p * sinc(PI * (t1 - t0) / self.cal.year_h) * math::cos(self.theta(0.5 * (t0 + t1), s.lag_rad));
        MonthWeather {
            month,
            lat: s.lat,
            lon: s.lon,
            days: (d1 - d0) as u32,
            temp_c: temp - 273.15,
            norm_temp_c: norm_t - 273.15,
            temp_anomaly_k: temp - norm_t,
            precip_mm: precip,
            norm_precip_mm: norm_p,
            snow_mm_est: snow_est,
            spi3: spi,
            drought: spi <= -1.0,
            drought_class: if spi <= -2.0 {
                Some(DroughtClass::Extreme)
            } else if spi <= -1.5 {
                Some(DroughtClass::Severe)
            } else if spi <= -1.0 {
                Some(DroughtClass::Moderate)
            } else {
                None
            },
            monsoon: s.monsoon >= 0.2 && seasonal >= 1.15,
            detail: None,
        }
    }

    /// Monthly aggregate; `detail` adds sums over `day()`.
    pub fn month(&self, p: WeatherPoint, month: f64, detail: bool) -> SkyResult<MonthWeather> {
        let month = Self::index(month, "month")?;
        let s = self.site(p)?;
        let mut out = self.month_fast(&s, month);
        if detail {
            let d0 = self.cal.month_start(month);
            let d1 = self.cal.month_start(month + 1);
            let days: Vec<DayWeather> = (d0..d1).map(|d| self.day(p, d as f64)).collect::<SkyResult<_>>()?;
            out.detail = Some(MonthDetail {
                rain_mm: days.iter().map(|d| d.rain_mm).sum(),
                snow_mm: days.iter().map(|d| d.snow_mm).sum(),
                temp_min_c: days.iter().map(|d| d.temp_min_c).fold(f64::INFINITY, f64::min),
                temp_max_c: days.iter().map(|d| d.temp_max_c).fold(f64::NEG_INFINITY, f64::max),
                wet_days: days.iter().filter(|d| d.precip_mm >= 1.0).count() as u32,
                heatwave_days: days.iter().filter(|d| d.heatwave).count() as u32,
                coldwave_days: days.iter().filter(|d| d.coldwave).count() as u32,
                storm_days: days.iter().filter(|d| d.storm_hours > 0).count() as u32,
                thunder_days: days.iter().filter(|d| d.thunder_hours > 0).count() as u32,
            });
        }
        Ok(out)
    }

    /// Climate normal of a month: (temperature C, precipitation mm), no anomalies.
    pub fn climate_normal(&self, p: WeatherPoint, month: f64) -> SkyResult<(f64, f64)> {
        let month = Self::index(month, "month")?;
        let s = self.site(p)?;
        let dh = f64::from(self.cal.day_h);
        let (t0, t1) = (self.cal.month_start(month) as f64 * dh, self.cal.month_start(month + 1) as f64 * dh);
        Ok((self.norm_mean(&s, t0, t1) - 273.15, self.precip_norm(&s, t0, t1)))
    }

    /// n x n grid of day() around a centre; nodes equal day() exactly.
    pub fn region_day(&self, center: WeatherPoint, day: f64, radius_km: f64, n: usize) -> SkyResult<RegionDay> {
        if n < 1 {
            return Err(crate::error::invalid("n", "must be >= 1"));
        }
        let day_i = Self::index(day, "day")?;
        let radius_km = fin(radius_km, "radius_km")?;
        let dlat = math::to_deg(radius_km / self.input.planet.radius_km);
        let mut points = Vec::with_capacity(n * n);
        for a in 0..n {
            let fy = if n == 1 { 0.0 } else { 2.0 * a as f64 / (n - 1) as f64 - 1.0 };
            let la = (center.lat_deg + fy * dlat).clamp(-89.9, 89.9);
            let dlon = dlat / math::cos(math::to_rad(la)).max(0.05);
            for o in 0..n {
                let fx = if n == 1 { 0.0 } else { 2.0 * o as f64 / (n - 1) as f64 - 1.0 };
                points.push(self.day(WeatherPoint::new(la, center.lon_deg + fx * dlon), day_i as f64)?);
            }
        }
        let m = points.len() as f64;
        let avg = |f: &dyn Fn(&DayWeather) -> f64| points.iter().map(f).sum::<f64>() / m;
        Ok(RegionDay {
            day: day_i,
            center: (center.lat_deg, center.lon_deg),
            radius_km,
            mean: RegionMean {
                temp_c: avg(&|p| p.temp_c),
                precip_mm: avg(&|p| p.precip_mm),
                snow_mm: avg(&|p| p.snow_mm),
                wind_ms: avg(&|p| p.wind_ms),
                cloud: avg(&|p| p.cloud),
                rh_pct: avg(&|p| p.rh_pct),
                pressure_hpa: avg(&|p| p.pressure_hpa),
            },
            max_gust_ms: points.iter().map(|p| p.gust_max_ms).fold(0.0, f64::max),
            storm_share: points.iter().filter(|p| p.storm_hours > 0).count() as f64 / m,
            wet_share: points.iter().filter(|p| p.precip_mm >= 1.0).count() as f64 / m,
            points,
        })
    }

    /// month() at every stride-th map cell with cos-lat weighted means.
    pub fn planet_month(&self, month: f64, stride: usize) -> SkyResult<PlanetMonth> {
        if stride < 1 {
            return Err(crate::error::invalid("stride", "must be >= 1"));
        }
        let month_i = Self::index(month, "month")?;
        let mut cells = Vec::new();
        let (mut w_sum, mut t_sum, mut p_sum) = (0.0, 0.0, 0.0);
        for i in (0..self.cmap.n).step_by(stride) {
            let s = self.site(WeatherPoint::new(self.cmap.lat[i], self.cmap.lon[i]))?;
            let r = self.month_fast(&s, month_i);
            let w = math::cos(math::to_rad(self.cmap.lat[i])).max(1e-3);
            w_sum += w;
            t_sum += w * r.temp_c;
            p_sum += w * r.precip_mm;
            cells.push(r);
        }
        let drought_share = cells.iter().filter(|c| c.drought).count() as f64 / cells.len() as f64;
        let t_start = self.cal.month_start(month_i) as f64 * f64::from(self.cal.day_h);
        Ok(PlanetMonth {
            month: month_i,
            mean_temp_c: t_sum / w_sum,
            mean_precip_mm: p_sum / w_sum,
            drought_share,
            storms_active: self.storms_at(t_start)?.len(),
            cells,
        })
    }

    // ------------------------------------------------------------------------------------ state

    pub fn to_state(&self, include_climate: bool) -> WeatherState {
        WeatherState {
            version: STATE_VERSION,
            seed: self.seed,
            climate_hash: self.hash,
            climate: if include_climate { Some(self.input.clone()) } else { None },
        }
    }

    pub fn from_state(state: &WeatherState, climate: Option<WeatherInput>) -> SkyResult<WeatherEngine> {
        if state.version != STATE_VERSION {
            return Err(SkyError::StateVersion);
        }
        let input = match climate {
            Some(c) => c,
            None => state.climate.clone().ok_or(SkyError::ClimateMissing)?,
        };
        if input.fingerprint() != state.climate_hash {
            return Err(SkyError::ClimateMismatch);
        }
        WeatherEngine::new(input.climate, input.planet, state.seed)
    }

    // ------------------------------------------------------------------------------------ helpers for extras

    /// Daily mean temperature, C, straight from the month core (exactly the mean of day()'s hours).
    pub fn day_mean_temp_c(&self, p: WeatherPoint, day: i64) -> SkyResult<f64> {
        let s = self.site(p)?;
        let mc = self.month_core(&s, self.cal.month_of_day(day));
        Ok(mc.tbar[(day - mc.d0) as usize] - 273.15)
    }

    /// Daily precipitation, mm, straight from the month core (exactly the sum of day()'s hours).
    pub fn day_precip_mm(&self, p: WeatherPoint, day: i64) -> SkyResult<f64> {
        let s = self.site(p)?;
        let mc = self.month_core(&s, self.cal.month_of_day(day));
        Ok(mc.precip[(day - mc.d0) as usize])
    }

    /// Growing/heating degree days over [day0, day1): sum of max(0, mean - base). [NEW] (p4 8)
    pub fn degree_days(&self, p: WeatherPoint, day0: i64, day1: i64, base_c: f64) -> SkyResult<f64> {
        let base = fin(base_c, "base_c")?;
        let mut acc = Vec::new();
        for d in day0..day1 {
            acc.push((self.day_mean_temp_c(p, d)? - base).max(0.0));
        }
        Ok(math::sum_neumaier(acc))
    }

    /// Precipitation sum over [day0, day1), mm. [NEW] (p4 8)
    pub fn precip_sum(&self, p: WeatherPoint, day0: i64, day1: i64) -> SkyResult<f64> {
        let mut acc = Vec::new();
        for d in day0..day1 {
            acc.push(self.day_precip_mm(p, d)?);
        }
        Ok(math::sum_neumaier(acc))
    }

    /// Whether the coarse storm grid counts (lat, lon) as land.
    pub fn coarse_land(&self, lat: f64, lon: f64) -> bool {
        self.storms.land_at(lat, lon)
    }

    /// Exact mean temperature over [t0, t1) hours at a point (no storms: the month/day/hour levels add
    /// storm temperature on top, mean-preserving over a month).
    pub fn temp_mean_c(&self, p: WeatherPoint, t0: f64, t1: f64) -> SkyResult<f64> {
        let s = self.site(p)?;
        Ok(self.temp_mean_k(&s, fin(t0, "t0")?, fin(t1, "t1")?) - 273.15)
    }
}
