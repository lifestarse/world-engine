//! The weather engine (p4 3.5-3.13, 3.15): hourly weather at any point and time as a pure function of
//! (seed, climate, planet, lat, lon, elevation, t). Month -> day -> hour downscaling is exactly
//! conservative; caches never change results.
//!
//! Time `t` is weather hours since the northern vernal equinox (`TimeBase::weather_h`).

use crate::astro::{pymod, sinc, unit};
use crate::error::{fin, within, SkyError, SkyResult};
use crate::light::SunLight;
use crate::weather::climate::{wrap_lon, ClimateColumns, ClimateMap};
use crate::weather::noise::Waves;
use crate::weather::physics as ph;
use crate::weather::planet::{CalendarInfo, PlanetParams, WeatherCalendar};
use crate::weather::storms::{
    self, limit_season, season_lag, season_terms, ActiveStorm, Front, Storm, StormCatalog,
    StormEffect, StormKind, StormListing,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use we_core::canon::{Fingerprint, Hash128};
use we_core::math::{self, PI, TAU};
use we_core::rng::Stream;
use we_core::store::Lru;

/// State format version of the weather engine (p4 3.15; Python was 2). 4: the planet block carries its
/// lapse rate and has no defaults. 5: the planet block carries the heat capacity of its air.
/// 6: air warmer than its season holds no more vapour for it, and none more than the warmest sea gives.
pub const STATE_VERSION: u32 = 7;
/// Unit: precipitation is given in mm per Julian year of 8766 h, on every planet.
pub const JULIAN_YEAR_H: f64 = 8766.0;
/// Relative humidity that rain brings the air to while it cools it (share of saturation) [unverified].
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
        WeatherPoint {
            lat_deg,
            lon_deg,
            elevation_m: None,
        }
    }
    pub fn at(lat_deg: f64, lon_deg: f64, elevation_m: f64) -> WeatherPoint {
        WeatherPoint {
            lat_deg,
            lon_deg,
            elevation_m: Some(elevation_m),
        }
    }
}

/// Everything the engine is built from (the full state together with the seed).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

/// \[NEW\] Which end of the climate a spell is taken from.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SpellEnd {
    Hot,
    Cold,
}

/// \[NEW\] The air of a rare spell of days at a point (`WeatherEngine::spell`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Spell {
    /// Mean of the spell, C.
    pub mean_c: f64,
    /// Half of the range between day and night, K.
    pub swing_k: f64,
    /// Relative humidity at the mean of the day, 0..=1.
    pub rh: f64,
    pub wind_m_s: f64,
    pub pressure_hpa: f64,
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
    /// [NEW] The second sun of a pair in the middle of the hour; the elevation above is that of the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_sun: Option<SunLight>,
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
    temps: Vec<f64>,
    rain: Vec<f64>,
    rate: Vec<f64>,
    /// Share of the hour's rain that falls from showers, 0..=1.
    shower: Vec<f64>,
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
    /// By site, day and the bits of the temperature shift.
    hours: Lru<(SiteKey, i64, u64), Arc<Vec<HourWeather>>>,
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
    /// [`ClimateMap::warmest_sea_c`].
    sea_c: Option<f64>,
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
        f.debug_struct("WeatherEngine")
            .field("seed", &self.seed)
            .field("hash", &self.hash)
            .field("cells", &self.cmap.n)
            .finish()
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
        vals.iter()
            .map(|v| (centre + k * (v - centre)).max(floor))
            .collect()
    } else {
        vals.iter().map(|v| v.max(floor)).collect()
    }
}

fn mean(xs: &[f64]) -> f64 {
    xs.iter().sum::<f64>() / xs.len().max(1) as f64
}

impl WeatherEngine {
    /// Build from climate columns, planet parameters and the weather stream.
    pub fn new(
        climate: ClimateColumns,
        planet: PlanetParams,
        seed: Stream,
    ) -> SkyResult<WeatherEngine> {
        planet.validate()?;
        let cmap = ClimateMap::new(&climate)?;
        let cal = WeatherCalendar::new(&planet);
        let y = planet.year_h;
        let low = (
            (0.2 * y).max(2.0 * cal.month_h),
            (30.0 * y).max(40.0 * cal.month_h),
        );
        let f_temp = Waves::new(seed, "temp", 12, (1.2, 3.0), low);
        let f_precip = Waves::new(seed, "precip", 12, (1.2, 3.0), low);
        let f_block = Waves::new(seed, "block", 10, (2.0, 5.0), (120.0, 960.0));
        let f_wet = Waves::new(seed, "wet", 10, (6.0, 14.0), (36.0, 150.0));
        let v3 = f_precip.variance_of_mean(3.0 * cal.month_h).max(1e-9);
        let storms = StormCatalog::new(&cmap, &planet, seed, cal.day_h, cal.month_h, cal.locked);
        let input = WeatherInput { climate, planet };
        let hash = input.fingerprint();
        let m_eq = crate::astro::mean_from_true(
            -math::to_rad(input.planet.perihelion_deg),
            input.planet.eccentricity,
        );
        Ok(WeatherEngine {
            seed,
            input,
            sea_c: cmap.warmest_sea_c(),
            cmap,
            cal,
            f_temp,
            f_precip,
            f_block,
            f_wet,
            v3,
            storms,
            hash,
            m_eq,
            caches: Mutex::new(Caches::new()),
        })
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
        let lon = if lat.abs() == 90.0 {
            0.0
        } else {
            wrap_lon(lon)
        };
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

    fn moist_air(&self) -> ph::MoistAir {
        ph::MoistAir {
            r_dry: self.input.planet.r_dry,
            cp_j_kg_k: self.input.planet.cp_j_kg_k,
        }
    }
}

mod fields_and_storms;

mod hours_and_summaries;
