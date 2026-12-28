# P4 — Weather subsystem (climate-driven weather generation)

Source studied (read-only): \`books/ryu-an/engine/physics/weather/\` — \`__init__.py\`, \`noise.py\`, \`synth.py\`,
\`climate.py\`, \`physics.py\`, \`storms.py\`, \`engine.py\` (762 lines), \`test_weather.py\` (61 tests, all pass,
~19 s in CPython). Consumers glanced at for context only: \`sim/physics_link/weather.py\` (adapter),
\`sim/world/scene_weather.py\` (environment glue).

---

## 1. Purpose and scope

The weather subsystem turns a **static climate map** of a planet (per-cell annual-mean temperature, solstice
temperatures, annual precipitation, land/sea, elevation, optional prevailing wind) plus **planet parameters**
(radius, gravity, rotation, year length, obliquity, tidal locking, surface pressure) into **hourly weather at any
point and any time**, as a *pure, deterministic function* of \`(seed, lat, lon, elevation, t)\`.

Key properties (all must survive the port):

* **Stateless / random access.** No stepping. \`hour(lat, lon, t)\` can be asked for any t in any order and returns
  bit-identical results regardless of query order or cache state (Python test \`Determinism.test_order\`).
* **Hierarchical closure.** Month → day → hour downscaling is *exactly conservative*: mean of daily mean temperatures
  of a month equals the month mean temperature, sum of daily precipitation equals the month total, mean of hourly
  temperature equals the daily mean, sum of hourly precipitation equals the daily total (to 1e-7..1e-8).
* **Continuity** across hour/midnight/month boundaries (no steps at midnight; month-boundary day jump < 16 K).
* **Planet-generic.** Works for Earth-like, tidally locked, Mars-like (thin, dry), slow rotators, fast rotators
  (rotation 1.4 h), retrograde rotation, short years (3 days), thin/thick atmospheres, and water phase limits
  (no liquid rain below the triple point; precipitation suppressed near boiling).
* **Synoptic storms.** A deterministic catalogue of extratropical and tropical cyclones (birth rate climatology,
  tracks, intensity life cycle, land decay, recurvature, fronts, wind/pressure/rain/cloud footprints).
* **Derived quantities:** humidity, dew point, wet-bulb, feels-like (wind chill / heat index), fog, thunder,
  storm flag, Beaufort, gusts, wind direction, snow vs rain partition, sun elevation, heat/cold waves, SPI-3
  drought index, monsoon flag.

Out of scope here (other subsystems): generating the climate map itself (planet climate generator), sky/light,
ground/snowpack/soil-moisture accumulation, water bodies, body thermoregulation. Weather provides the forcing;
those subsystems integrate it.

---

## 2. Data model (Rust-like sketches)

### 2.1 Input: climate map

\`\`\`rust
/// One climate cell. Cells are scattered points on the sphere (no grid required).
pub struct ClimateCell {
    pub lat_deg: f64,          // [-90, 90]
    pub lon_deg: f64,          // input range [-720, 720], wrapped to [-180, 180)
    pub t_mean_k: f64,         // "tm": annual mean surface air temperature, K, [20, 1500]
    pub t_nsol_k: Option<f64>, // "tj": temperature at NORTHERN summer solstice (year fraction 0.25), K, [20,1500]
    pub t_ssol_k: Option<f64>, // "td": temperature at SOUTHERN summer solstice (year fraction 0.75), K
    pub precip_mm_per_8766h: f64, // "precip": annual precip in mm per 8766 h (an Earth Julian year), [0, 1e6]
    pub sea: bool,             // default false
    pub elev_m: f64,           // "h": default 0, [-15000, 100000]; for sea cells clamped to max(h,0)
    pub wind_u_ms: Option<f64>,// prevailing eastward wind, m/s, [-200, 200]
    pub wind_v_ms: Option<f64>,// prevailing northward wind, m/s, [-200, 200]
}
// tj/td must be both present for all cells or absent; same for wind_u/wind_v (column-wise in Python).

pub struct PlanetParams {
    pub radius_km: f64,          // default 6371.0, > 0
    pub gravity_g: f64,          // in units of g0 = 9.80665 m/s², default 1.0, > 0
    pub rotation_h: f64,         // sidereal rotation period, hours; default 23.9345; NEGATIVE = retrograde; != 0
    pub year_h: f64,             // orbital period in hours; default 365.2422*24; or from year_days*24; > 0
    pub obliquity_deg: f64,      // default 23.44, |x| <= 180
    pub tidally_locked: bool,    // default false
    pub pressure_bar: f64,       // surface pressure at sea level, default 1.0, >= 0
    pub cp_j_kg_k: f64,          // specific heat of the air at constant pressure, J/(kg K), from the planet's air; Earth 1005
    pub substellar_lon_deg: f64, // default 0 (only used when locked)
    pub solar_day_h: Option<f64>,// optional override of the solar day length (sign = direction of sun motion)
}
\`\`\`

Validation (reject with error): non-finite values; required columns lat/lon/tm/precip missing; empty map; column
length mismatch; out-of-range values per the ranges above (note tm=15.0 is rejected as < 20 K — catches Celsius
input); year_h <= 0, rotation_h == 0, radius <= 0, gravity <= 0, pressure < 0, |obliquity| > 180.

Synthetic test maps (\`synth.py\`) — port them as test fixtures (see §6): \`earth_like(step)\`, \`tidally_locked(step,
period_days)\`, \`dry_planet(step)\`, \`slow_rotator(step)\`.

### 2.2 Derived engine constants (computed once per \`Weather\`)

\`\`\`rust
pub struct Calendar {
    pub solar_h: Option<f64>, // solar day length in hours; None = star fixed in sky (locked or synchronous)
    pub spin: f64,            // +1 prograde sun motion, -1 retrograde
    pub locked: bool,         // tidally_locked || solar_h.is_none()
    pub fast_day: bool,       // solar_h in [1, 48]
    pub solar_cycles: u32,    // solar days packed in one calendar day (>=1)
    pub day_h: u32,           // calendar day length in whole hours (>= 1; >= 6 when fast; 24 when not fast)
    pub hour_avg: f64,        // sinc(pi / solar_h) if fast else 1.0 : attenuation of the hourly mean of a sinusoid
    pub samples_per_day: u32, // min(4, day_h): storm field samples per day
    pub sample_h: f64,        // day_h / samples_per_day
    pub days_per_year: f64,   // year_h / day_h (real)
    pub days_per_month: f64,  // max(1, days_per_year / 12)
    pub month_h: f64,         // days_per_month * day_h
}
\`\`\`

### 2.3 Noise fields

\`\`\`rust
/// Stationary random field on (unit sphere × time), unit variance, sum of N travelling plane waves.
pub struct Waves { items: Vec<Wave> }
pub struct Wave { k: [f64; 3], omega_rad_h: f64, phase: f64, amp: f64 }
\`\`\`
Four fields per engine: \`temp\`, \`precip\`, \`block\`, \`wet\` (parameters in §3.2).

### 2.4 Site (cached per canonical point)

\`\`\`rust
pub struct Site {
    pub lat: f64, pub lon: f64, pub x: [f64;3],      // unit vector
    pub east: [f64;3], pub north: [f64;3],            // local tangent basis
    pub sea: bool,                                    // sea flag of the nearest cell
    pub h_m: f64,                                     // elevation used (map or override)
    pub tm_k: f64,                                    // annual mean at this elevation
    pub a_k: f64, pub b_k: f64,                       // annual / semi-annual seasonal amplitudes
    pub lag_rad: f64,                                 // seasonal lag
    pub precip_y: f64,                                // mm per 8766 h
    pub sigma_t: f64,                                 // K, std scaling of temperature anomaly
    pub sigma_p: f64,                                 // log-normal spread of monthly precip
    pub a_p: f64,                                     // precip seasonality amplitude, [-0.9, 0.9]
    pub monsoon: f64,                                 // monsoon strength 0..0.8
    pub p_wet: f64,                                   // base wet-day probability
    pub rh: f64,                                      // base relative humidity (fraction)
    pub a_d: f64,                                     // diurnal amplitude, K (fast-day mode)
    pub a_slow: f64,                                  // diurnal amplitude, K (slow-day mode)
    pub t_floor_k: f64,                               // absolute temperature floor
    pub t_limit_k: f64,                               // water saturation temperature at p_s (boiling/sublimation)
    pub phase_free: bool,                             // temperatures can never reach t_limit - 8 K
    pub liquid: bool,                                 // p_s >= triple-point pressure 6.112 hPa
    pub u: f64, pub v: f64,                           // prevailing wind, m/s
    pub p_s_hpa: f64,                                 // mean surface pressure
    pub log_norm: f64,                                // normaliser of the log-normal precip multiplier
}
\`\`\`

### 2.5 Storms

\`\`\`rust
pub enum StormKind { Extratropical, Tropical }
pub enum Front { Cold, Warm }
pub struct StormNode { t_h: f64, lat: f64, lon: f64 /* unwrapped */, intensity: f64 /* 0..1 */ }
pub struct Storm {
    pub id: StormId,           // (birth_day: i64, kind, ordinal n) ; Python string "{day}-{e|t}-{n}"
    pub kind: StormKind,
    pub born_h: f64, pub life_h: f64, pub end_h: f64,
    pub radius_km: f64,        // e-folding radius of the Gaussian footprint
    pub rmax_km: f64,          // radius of max wind (TC); = radius for ETC
    pub dp_hpa: f64,           // central pressure deficit at peak
    pub vmax_ms: f64,          // peak max wind
    pub nodes: Vec<StormNode>, // every NODE_H = 6 h from born_h
    pub hemisphere: f64,       // +1 / -1 : sign of Coriolis at birth (cyclonic rotation sense)
}
pub struct BirthRow { cells: Vec<CoarseKey>, cum_e: Vec<f64>, cum_t: Vec<f64>, rate_e: f64, rate_t: f64 }
pub struct StormEffect { d_t: f64, d_p: f64, du: f64, dv: f64, rain_mm_h: f64, cloud: f64,
                         front: Option<Front>, kind: Option<StormKind>, best_wind: f64 }
\`\`\`

### 2.6 Outputs

\`\`\`rust
pub struct HourWeather {
    pub t_h: i64, pub day: i64, pub hour_of_day: u32, pub month: i64,
    pub temp_c: f64, pub dew_point_c: f64, pub rh_pct: f64, pub vapor_hpa: f64, pub pressure_hpa: f64,
    pub wind_ms: f64, pub wind_dir_deg: f64 /* direction wind blows FROM, 0=N, 90=E */, pub gust_ms: f64,
    pub beaufort: u8, pub cloud: f64 /* 0..1 */,
    pub rain_mm: f64, pub snow_mm: f64 /* water equivalent */, pub precip_mm: f64,
    pub fog: bool, pub thunder: bool, pub storm: bool,
    pub front: Option<Front>, pub cyclone: Option<StormKind> /* only if cyclone_wind >= 8 m/s */,
    pub cyclone_wind_ms: f64, pub feels_like_c: f64, pub sun_elevation_deg: f64,
    pub solar_phase: Option<f64> /* local solar time as fraction, 0.5 = noon; None if locked */,
}
pub struct DayWeather {
    pub day: i64, pub month: i64, pub lat: f64, pub lon: f64,
    pub temp_c: f64, pub temp_min_c: f64, pub temp_max_c: f64, pub temp_anomaly_k: f64,
    pub rh_pct: f64, pub vapor_hpa: f64, pub pressure_hpa: f64, pub wind_ms: f64, pub gust_max_ms: f64,
    pub cloud: f64, pub rain_mm: f64, pub snow_mm: f64, pub precip_mm: f64,
    pub fog_hours: u32, pub thunder_hours: u32, pub storm_hours: u32,
    pub fronts: BTreeSet<Front>, pub cyclones: BTreeSet<StormKind>,
    pub heatwave: bool, pub coldwave: bool, pub drought: bool, pub spi3: f64,
}
pub enum DroughtClass { Moderate, Severe, Extreme }
pub struct MonthWeather {
    pub month: i64, pub lat: f64, pub lon: f64, pub days: u32,
    pub temp_c: f64, pub norm_temp_c: f64, pub temp_anomaly_k: f64,
    pub precip_mm: f64, pub norm_precip_mm: f64, pub snow_mm_est: f64,
    pub spi3: f64, pub drought: bool, pub drought_class: Option<DroughtClass>, pub monsoon: bool,
    pub detail: Option<MonthDetail>, // when asked: sums over day()
}
pub struct MonthDetail { rain_mm, snow_mm, temp_min_c, temp_max_c, wet_days /* precip>=1mm */,
    heatwave_days, coldwave_days, storm_days, thunder_days }
pub struct CalendarInfo { hour: i64, day: i64, hour_of_day: u32, month: i64, month_of_year: u32, year: i64,
    day_h: u32, solar_day_h: Option<f64>, solar_cycles_per_day: u32, days_in_month: u32, year_fraction: f64 }
pub struct StormListing { id, kind, lat, lon /* wrapped */, intensity, wind_ms /* = vmax*intensity */,
    pressure_deficit_hpa, radius_km }
\`\`\`
(Python also emits \`max_wind_ms\` identical to \`wind_ms\` — drop the duplicate.)

---

## 3. Algorithms

Notation: \`clamp(x,lo,hi)\`; \`sinc(x) = sin(x)/x\`, with \`1 - x²/6\` for |x| < 1e-5; \`unit(lat,lon) =
(cosφ cosλ, cosφ sinλ, sinφ)\`. Time \`t\` is in **hours since world epoch**; t = 0 is the **northern vernal
equinox** (year fraction 0). Temperatures internally in K.

### 3.1 Physics library (pure functions; \`physics.py\`)

Constants: \`G0 = 9.80665 m/s²\`, \`R_DRY = 287.05 J/(kg K)\`, \`OMEGA_EARTH = 7.2921e-5 rad/s\`,
\`SOLAR_CONSTANT = 1361 W/m²\`, triple point \`TRIPLE_HPA = 6.112\`.

* **Saturation vapour pressure (Buck 1996)**, hPa:
  * water: \`t = clamp(Tc, -80, 200); es = 6.1121 exp((18.678 - t/234.5) * (t/(257.14 + t)))\`
  * ice: \`t = clamp(Tc, -100, 0); es = 6.1115 exp((23.036 - t/333.7) * (t/(279.82 + t)))\`
  * \`es(Tc) = water if Tc >= 0 else ice\`.
* **Dew point** (over water, Newton inversion of Buck): \`e = max(e,1e-6); L = ln(e/6.1121); t = 243.5 L/(17.67 - L)\`;
  6 iterations: \`f = es_water(t); df = f*17.67*243.5/(t+243.5)²; t -= (f-e)/max(df,1e-9); t = clamp(t,-100,200)\`.
  (Magnus-type derivative used as approximate Jacobian; converges to 1e-3 K.)
* **Wet-bulb (Stull 2011)**: \`rh = clamp(RH%,1,100)\`;
  \`Tw = T atan(0.151977 sqrt(rh + 8.313659)) + atan(T + rh) - atan(rh - 1.676331) + 0.00391838 rh^1.5 atan(0.023101 rh) - 4.686035\`;
  return \`min(Tw, T)\`.
* **Snow fraction** by wet bulb: \`1/(1 + exp(clamp((Tw - 0.8)/0.45, -30, 30)))\` (50 % at +0.8 °C).
* **Wind chill (Canada/US 2001)**: \`v = wind_ms*3.6\` (km/h); if \`T > 10 or v < 4.8\` → T; else
  \`13.12 + 0.6215 T - 11.37 v^0.16 + 0.3965 T v^0.16\`.
* **Heat index (NWS: simple formula, Rothfusz regression, adjustments)**: if Tc <= 20 → Tc. Else F = Tc*9/5+32, r = clamp(RH,0,100):
  * \`simple = 0.5 (F + 61 + (F - 68)*1.2 + r*0.094)\`
  * \`HI = -42.379 + 2.04901523F + 10.14333127r - 0.22475541Fr - 6.83783e-3F² - 5.481717e-2r² + 1.22874e-3F²r + 8.5282e-4Fr² - 1.99e-6F²r²\`
  * if \`r < 13 && F <= 112\`: \`HI -= (13 - r)/4 * sqrt(max(17 - |F - 95|, 0)/17)\`; else if \`r > 85 && F <= 87\`: \`HI += (r - 85)/10 * (87 - F)/5\`
  * \`nws = simple + smoothstep((F - 77)/6) * (HI - simple)\` (smoothstep = x²(3-2x) on clamped x)
  * \`out = Tc + smoothstep((Tc - 20)/7) * (nws_c - Tc)\`; return \`clamp(out, Tc - 8, Tc + 22)\`.
* **Feels-like**: Tc <= 10 → wind chill; else hot = heat index; if Tc >= 15 or v < 4.8 km/h → hot; else linear blend
  \`chill + (Tc - 10)/5 * (hot - chill)\` with chill the raw 2001 formula. (Continuity: max step < 0.5 K per 0.05 K.)
* **Barometric formula (ISA by default)**: \`g = G0*gravity_g\`; if lapse <= 1e-6: \`p0 exp(-g h/(R T0))\`; if a
  \`t_top\` is given and \`T0 - L h < t_top\`: isothermal above \`h_top = (T0 - t_top)/L\`:
  \`p = p0 (t_top/T0)^(g/(R L)) * exp(-g (h - h_top)/(R t_top))\`; else \`p0 * max(1 - L h/T0, 0.01)^(g/(R L))\`.
  Defaults \`T0 = 288.15 K, L = 0.0065 K/m\`.
* **Saturation temperature** \`saturation_temp_k(p)\`: p <= 0 → 0 K; bisection on \`es(T) = p\` in [-100, 200] °C,
  48 iterations; clamps at the ends. (1013.25 hPa → 373.15 K; 6.0 hPa → 272.93 K.)
* **Rotation**: \`Ω = 2π/(|rot_h|·3600)\`; Coriolis \`f = sign(rot_h)·2Ω·sinφ\` (negative rotation flips sign);
  Rossby deformation radius \`N H/|f| /1000 km\` with N = 0.01 s⁻¹, H = 1e4 m, |f| floored at 1e-7.
* **Beaufort** thresholds (m/s, strict <): 0.5, 1.6, 3.4, 5.5, 8.0, 10.8, 13.9, 17.2, 20.8, 24.5, 28.5, 32.7 → 0..12.
* **Saffir–Simpson** (sustained m/s, >=): 33, 43, 50, 58, 70 → cat 1..5 (0 below).
* **Atkinson–Holliday (1977)** TC wind–pressure: \`V = 3.447 Δp^0.644\` (m/s, hPa); inverse \`Δp = (V/3.447)^(1/0.644)\`.
  (60 hPa → ~48.2 m/s.)
* **Declination**: \`δ = asin(sin(ε) sin(2π·year_frac))\` (year_frac 0 = northern vernal equinox).
* **Sun elevation**: \`asin(sinφ sinδ + cosφ cosδ cos H)\` degrees.
* **Diurnal forcing** (range of sin(elevation) above horizon over a day, 0..1): \`noon = cos(φ-δ); midnight = -cos(φ+δ);
  max(max(noon,0) - max(midnight,0), 0)\` (0 in polar night and at the pole).
* **Day fraction** \`acos(clamp(-tanφ tanδ,-1,1))/π\`, φ clamped to ±1.5691 rad; **daily TOA insolation**
  \`S/π (h0 sinφ sinδ + cosφ cosδ sin h0)\`, floored at 0. (Library functions; not used by the engine itself —
  keep them, the sky/agriculture subsystems need them.)

### 3.2 Deterministic noise (\`noise.py\`)

* Stable key: Python uses \`blake2b-64("|".join(repr(p)))\` → seeds \`random.Random\` (Mersenne Twister).
  **Rust: do not reproduce MT bit-exactly**; use a counter/stream RNG keyed by a stable hash of
  \`(world_seed, domain_tag, indices…)\` (see §5). All downstream consumers only need determinism, not Python parity.
* \`Waves::new(seed, name, n, kappa=(k0,k1), period_h=(P0,P1))\`: rng = stream(seed,"waves",name). \`amp = sqrt(2/n)\`.
  For each of n waves, draw in this order: \`z ~ U(-1,1)\`, \`a ~ U(0,2π)\`, \`k ~ U(k0,k1)\`, \`per = exp(U(ln P0, ln P1))\`
  (log-uniform), \`phase ~ U(0,2π)\`. With \`q = sqrt(max(1-z²,0))\`: wave vector \`k·(q cos a, q sin a, z)\` (isotropic
  direction on the sphere), \`ω = 2π/per\` rad/h.
* \`value(x,t) = Σ amp cos(k·x + phase - ω t)\` (x = unit vector). Unit variance; bounded by \`sqrt(2n)\`.
* **Exact interval mean** \`mean(x,t0,t1) = Σ amp sinc(ω·half) cos(k·x + phase - ω·mid)\`, mid = (t0+t1)/2, half = (t1-t0)/2.
  This is the analytic time-average, so means of adjacent intervals compose exactly — the backbone of closure.
* \`variance_of_mean(L) = Σ ½ amp² sinc²(ωL/2)\`.
* \`log_norm(σ, L) = Σ ln I0(σ·amp·sinc(ωL/2))\` — exact \`ln E[exp(σ·mean)]\` under uniform random phases (each
  term amp·cos(θ) with θ uniform has MGF I0). \`ln I0(x)\`: |x| > 12 → \`x - ½ln(2πx) + ln1p(1/(8x))\`; else power series
  \`Σ (x²/4)^k/(k!)²\`, k up to 59, stop when term < 1e-16·total.

Field parameters (y = year_h, M = month_h):

| field   | n  | kappa      | period range (h)                                  | role |
|---------|----|------------|---------------------------------------------------|------|
| temp    | 12 | (1.2, 3.0) | (max(0.2y, 2M), max(30y, 40M))                     | slow temperature anomaly |
| precip  | 12 | (1.2, 3.0) | same                                               | precip anomaly (also cools: −0.40) |
| block   | 10 | (2.0, 5.0) | (120, 960)                                         | blocking / synoptic-scale temperature spells |
| wet     | 10 | (6.0, 14.0)| (36, 150)                                          | convective day selector (sub-monthly) |

\`v3 = max(precip.variance_of_mean(3M), 1e-9)\`.

### 3.3 Climate map interpolation (\`climate.py\`)

* Longitude wrap to [-180, 180): if already inside, unchanged bit-for-bit; else \`(lon+180) mod 360 - 180\`, mapping
  a +180 result to -180; add +0.0 to kill negative zero.
* **Spatial index**: 5° bins \`(floor((lat+90)/5), floor((wrap(lon)+180)/5) mod 72)\`; nlat = 37, nlon = 72.
* **k-nearest (exact)**: expand square rings around the query bin (ring r: rows ia±r fully on edge rows, else only
  the two edge columns, step 2r) until ≥ k candidates; take the k-th best cosine → angular radius (+1e-6°); then
  scan every bin intersecting that radius: lat rows \`floor((lat±radius+90)/5)\` clamped; lon span = all columns if
  \`|lat| + radius >= 89.999\`, else \`ceil(asin(min(sin r/cos φ,1))/5°) + 1\` columns each side (all if 2·span+1 >= nlon).
  Sort by (−cos, index). Must equal brute force (\`test_nearest_is_exact\`). Rust: any exact kNN (e.g. a kd-tree on
  unit vectors / HEALPix bins) is acceptable as long as ties break by lower index.
* **Sample(lat,lon)**: 4 nearest; if best cos > 1 − 1e-12 use that cell alone; else inverse-squared chord distance
  weights \`w = 1/max(2(1−cos),1e-12)\`, normalised. Interpolates tm, precip, h, tj, td, wind_u, wind_v;
  \`sea\` = nearest cell's flag. Sea elevations clamped \`max(h,0)\` at load.
* \`wet_map = any(precip > 0)\` — a globally dry map disables clouds, fog, tropical cyclones and sets vapour to 15 % RH.
* Land share around a point: fraction of land among the 12 nearest cells.

### 3.4 Calendar (\`engine.py\` _solar_day, month functions)

* Solar day: locked → None. If \`solar_day_h\` given → (|s|, sign s). Else \`rate = 1/rotation_h − 1/year_h\`; if
  \`|rate|·year_h < 1e-6\` → None (synchronous rotation = locked); else \`solar_h = |1/rate|\`, \`spin = sign(rate)\`.
* \`locked = tidally_locked || solar_h is None\`.
* \`fast = solar_h in [1, 48]\`. If fast and solar_h < 6: \`solar_cycles = ceil(6/solar_h − 1e-9)\`, else 1.
  \`day_h = max(1, round(solar_h·cycles))\` if fast else 24. (Earth: solar_h = 24.0000306 → day_h 24; rotation 1.4 h
  → solar 1.40022, 5 cycles, day_h 7; rotation 600 h/year 200 d → solar 685.7 h, not fast, day_h 24.)
* \`hour_avg = sinc(π/solar_h)\` if fast else 1.
* Local solar phase \`(t/solar_h + spin·lon/360) mod 1\`; 0.5 = local noon.
* \`month_start(m) = floor(m·days_per_month + 1e-9)\` (days); \`month_of_day(d)\`: guess \`floor((d+0.5)/dpm)\` then adjust
  by ±1 until \`month_start(m) <= d < month_start(m+1)\`. Months are integer-day; lengths vary (30/31 on Earth).
* \`calendar(t)\`: hour = floor(t), day = hour div day_h (floor), year = floor(hour/year_h), year_fraction =
  clamp(hour/year_h − year, 0, 1−1e-12), month_of_year = min(int(frac·year_h/month_h), ceil(year_h/month_h) − 1).
  Note: the "month" index is a running month counter since epoch (not month-of-year).

### 3.5 Site construction (\`_site\`) — all constants

Canonicalisation: lat must be in [-90,90]; lon finite; at |lat| = 90 lon := 0 (poles are one point); lon wrapped;
elevation override must be in [−0.005 R, 0.02 R] (metres). Cache key = exact (lat, lon, elev) bits.

1. \`c = cmap.sample(lat,lon)\`. Seasonal terms:
   * locked → (a, b) = (0, 0).
   * with tj/td: \`a = (tj − td)/2\`, \`b = (tj + td)/2 − tm\`.
   * without: \`amp = (5 if sea else 17)·sin φ\`; \`a = amp·obl/23.44·clamp(press^−0.3, 0.15, 1.4)\` (press = max(p_bar,1e-3)), b = 0.
   * **limit**: if |a|+|b| > 0.4·tm, scale both by 0.4·tm/(|a|+|b|).
2. \`lapse = 6.5·g·min(1, press/0.1)\` K/km (press = max(p_bar,1e-4)).
3. Elevation override: \`tm = max(tm − lapse·(elev − h_map)/1000, min(tm, 0.72·tm_map))\` (temperature stops dropping
   at 72 % of the map value — crude tropopause); h = elev; re-limit (a,b) with the new tm.
4. \`t_floor = max(3, 0.25·tm)\`.
5. \`sigma_t = (0.45 + 2.6 sin²φ)·(0.55 if sea else 1)·clamp(press^−0.25, 0.3, 1.6)\`; \`sigma_t = min(sigma_t, 0.2·tm/12.1)\`
   (12.1 = ANOMALY_BOUND = 0.92·√24 + 0.40·√24 + 1.25·√20, the max possible |anomaly|/σ).
6. \`sigma_p = 0.30 + 0.45·exp(−P/500)\` (P = annual precip mm).
7. Hadley cell edge \`hadley = clamp(30·(|rot_h|/24)^0.33, 20, 85)\` degrees.
8. Monsoon (only if not locked and obliquity > 3°): \`coarse\` = land share (12-NN);
   \`mon = 0.80·exp(−((|φ| − 0.6·hadley)/(0.4·hadley))²)·clamp(4·coarse·(1−coarse) + 0.25·coarse, 0, 1)·clamp(obl/15, 0, 1)\`;
   Mediterranean dry-summer term (if land or coarse > 0.2): \`med = 0.55·exp(−((|φ| − 1.2·hadley)/(0.2·hadley))²)·(1 − coarse)\`.
   \`a_p = clamp(sign(lat)·(mon + 0.12 − med), −0.9, 0.9)\` (0 if locked). Positive a_p → wetter in local summer.
9. \`p_wet = 0.03 + 0.55·(1 − exp(−P/900))\` if P > 0 else 0.
10. \`rh = clamp(0.32 + 0.42·(1 − exp(−P/700)) + (0.14 if sea), 0.08, 0.92)\`; if P <= 0: \`clamp(0.05 + 0.1·sea, 0.01, 0.2)\`.
11. Diurnal amplitude: \`rot_f = clamp(sqrt((solar_h or 24)/24), 0.4, 5)\`;
    \`a_d = (0.6 if sea else 6.0)·rot_f·clamp(press^−0.37, 0.05, 25)\` (exponent 0.37 chosen so 6 mbar gives ~40 K
    amplitude, Mars-like 60–100 K range); 0 if locked; \`a_d = min(a_d, 150, 0.45·tm)\`.
    \`a_slow = min(a_d, 0.15·tm)·cos φ\`.
12. Prevailing wind (§3.6).
13. Surface pressure: \`lapse_m = max(lapse·1e-3, 1e-5)\` K/m; \`t_sea = max(tm_map + lapse_m·h_map, 30)\`;
    \`p_s = barometric(1013.25·p_bar, h, g, T0 = t_sea, L = lapse_m, t_top = 0.72·t_sea)\`.
14. \`t_limit = saturation_temp_k(p_s)\`; \`t_top = tm + |a| + |b| + 12.1·σ_t + a_slow\`;
    \`phase_free = t_top + 8 < t_limit\` (PHASE_BAND_K = 8); \`liquid = p_s >= 6.112\`.
15. \`lag = 2π·min((2 if sea else 1)·month_h/year_h, 0.2)\` (0 if locked) — sea lags ~2 months, land ~1.
16. \`log_norm = precip.log_norm(σ_p, month_h)\`.

### 3.6 Prevailing wind (\`_prevailing\`)

\`press = clamp(p_bar, 0.01, 5)\`; \`base = (5.5 sea | 3.5 land)·press^−0.2\` m/s.
* Map has wind_u/v → use them verbatim.
* Locked: with λ' = lon − substellar_lon: \`e = −sin λ'\`, \`n = −sin φ cos λ'\`, \`m = hypot(e,n) or 1\`;
  \`(u,v) = (base·e/m, base·n/m)\` (surface flow toward the substellar point). Python sets v = 0 when the unit vector
  x component ≥ 0.999 (operator-precedence accident — see §7).
* Otherwise, with \`rot = sign(rotation_h)\`, \`s = sign(lat)\`:
  * |φ| < hadley: trades \`(−base·rot, −0.45·base·s)\` (easterly, equatorward)
  * |φ| < min(88, 2·hadley): westerlies \`(base·rot, 0.35·base·s)\` (poleward)
  * else polar easterlies \`(−0.7·base·rot, −0.3·base·s)\`.

### 3.7 Temperature over an interval (exact means)

* Seasonal phase \`θ(t) = 2π(t/year_h − 0.25) − lag\` (peak N summer at year fraction 0.25 + lag).
* Norm mean over [t0,t1): \`tm + a·sinc(w·half)·cos θ(mid) + b·sinc(2w·half)·cos 2θ(mid)\`, w = 2π/year_h.
  At a point phase p (for storms): \`tm + a cos θ + b cos 2θ\` with θ = 2π(p − 0.25) − lag.
* Anomaly mean: \`σ_t·(0.92·temp.mean + (−0.40)·precip.mean + 1.25·block.mean)\` (wet months are cooler).
* Slow-day diurnal mean (only when not fast, solar_h exists, a_slow ≠ 0): w = 2π/solar_h,
  \`a_slow·sinc(w·half)·cos(w·mid + 2π(spin·lon/360 − 0.625))\` (warmest at local solar 15:00).
* \`temp_mean(t0,t1) = norm + anomaly + slow_diurnal\`.

### 3.8 Monthly precipitation

* Norm: if P <= 0 → 0; else \`P/8766·(t1−t0)·(1 + a_p·sinc(w·half)·cos θ(mid))\` mm.
* Month total: \`norm·exp(σ_p·precip.mean(x,t0,t1) − log_norm)\` (mean-preserving log-normal-like multiplier).
  If not phase_free: \`× clamp((t_limit − temp_mean(t0,t1))/8, 0, 1)\` (water cannot fall near/above boiling or
  sublimation temperature).
* SPI-3 at time t1: \`precip.mean(x, t1 − 3M, t1)/sqrt(v3)\` (≈ standard normal). Drought if ≤ −1;
  class moderate (≤−1), severe (≤−1.5), extreme (≤−2).

### 3.9 Month core: distributing the month to days (\`_month_core\`)

For month m: days d0..d1 (n days), D = day_h, ns = samples_per_day; storm effect samples \`S_k = effect(x, t = k·sample_h)\`.
For each day i (start a = (d0+i)·D):
1. \`temps[i] = temp_mean(a, a+D)\`.
2. Storm samples j = 0..ns (ns+1 samples, inclusive end): \`raw[i]\` = trapezoid mean of d_t
   \`(Σ − ½(first+last))/ns\`; \`rains[i] = max(trapezoid mean of rain rate − 0.22, 0)\` (mm/h threshold).
3. \`gs[i] = wet.value(x, a + D/2)\`.
4. Storm temperature must not change the month mean: \`bumps[i] = sin(π(i+0.5)/n)\`, \`bm = mean(bumps)\`,
   \`smooth[i] = temps[i] − mean(raw)·bumps[i]/bm\`, \`tbar[i] = smooth[i] + raw[i]\`. (Subtracting a bump that is zero
   at the month edges keeps month boundaries continuous.)
5. Floor: if min(tbar) < t_floor: \`k = max(mean − t_floor, 0)/(mean − min)\`; \`tbar = mean + k·(tbar − mean)\`;
   recompute \`smooth = tbar − raw\`. (Mean preserved.)
6. \`total = month precip\`, \`p_norm = precip_norm\`, \`ratio = total/p_norm\`.
   Wet-day probability \`pw = clamp(p_wet·sqrt(ratio)·(p_norm/(P/8766·(t1−t0))), 0.005, 0.92)\` if p_norm > 0 else 0.
   Threshold \`thr = Φ⁻¹(1 − pw)\` (standard normal quantile) or 9 if pw = 0.
7. \`conv[i] = max(gs[i] − thr, 0)\`; \`weights[i] = conv[i] + 1.2·rains[i]\`; zero weight on days where
   \`!phase_free && tbar[i] >= t_limit\`.
8. If total > 0 and Σw ≤ 0: choose the allowed day with max gs (ties → earliest), weight 1, conv 1.
9. \`precip[i] = total·w[i]/Σw\`. Output core {d0, n, tbar, smooth, precip, conv, rains, total}.
10. [NEW] (DECISIONS 98) Rain cools its day: a day moister than the month (\`rh_day > rh\`) was cooled at constant energy (\`cp dT = -L dw\`) from
    \`rh\` to \`rh_day\`; the other days are warmer by as much, so that the mean of the month stays.

### 3.10 Day base (\`_day_base\`) — per-day anchors used for cross-midnight interpolation

\`mean_cl\` = mean storm cloud over samples j = 0..ns−1; \`cloud0 = clamp(0.12 + 0.75·rh² + 0.10·min(conv,2), 0.02, 0.95)\`;
\`wet = p/(p+3)\` (p = day precip, mm); \`rh_day = clamp(rh + 0.12·wet + 0.25·mean_cl − 0.04, 0.03, 0.97)\`;
\`es = es(tbar − 273.15)\`; \`e_day = rh_day·es\` (or 0.15·es on a dry map); \`amp = 1 − 0.6·clamp(cloud0 + mean_cl, 0, 1)\`.
Returns (e_day, cloud0, amp).

\`across(n, x)\` with x ∈ [−0.5, 0.5] = hour position relative to mid-day: \`base[n] + |x|·(other[n] − base[n])\`,
other = previous day if x < 0 else next day. At x = ±0.5 both days give the midpoint → continuous at midnight.

### 3.11 Hourly fields of one day (\`_fields\`)

For hour h = 0..D−1, \`t = day·D + h + 0.5\`, \`pos = (t − day·D)/sample_h\`, \`j = min(int pos, ns−1)\`, \`f = pos − j\`;
storm values linearly interpolated between samples j and j+1 (\`mix(n)\`).
* Temperature shape: \`mid = smooth[day]\`, \`left = ½(smooth[day−1] + mid)\`, \`right = ½(mid + smooth[day+1])\`,
  \`delta = right − left\`, \`curve = 6(mid − ½(left+right))\`, \`ξ = (h+0.5)/D\`;
  \`val = mix(d_t) + left + ξ(delta + curve(1 − ξ)) − mid\` (parabola with mean = mid and shared edge values).
  * fast day, not locked: \`force = diurnal_forcing(φ, δ(t))/0.7\` (DIURNAL_REF), \`val += a_d·across(amp, ξ−0.5)·min(force,1.25)·hour_avg·cos(2π(lst − 0.625))\`.
  * slow day, not locked: \`val += slow_diurnal_mean(t−0.5, t+0.5)\`.
* Then \`temps[h] = tbar + val − mean(val)\` (hour mean = day mean exactly); floor compression about tbar as in §3.9.
* Precip rate: \`after = exp(1.6 cos 2π(lst − 0.67))\` over land (afternoon convection), \`exp(0.7 cos 2π(lst − 0.2))\` over sea
  (night/early morning); \`rate[h] = mix(rain) + conv·after\`. If not phase_free: rate = 0 where temps ≥ t_limit.
  [NEW] \`shower[h]\` = share of the convective part in \`rate[h]\`; 1 in a tropical storm (for 3.12 Thunder).
* Rain concentration: \`top = max rate\`; \`kept = (r/top)²\` if r ≥ 0.4·top else 0; \`rain[h] = p_day·kept/Σkept\`.
  Fallback if p_day > 0 and Σkept = 0: phase_free → uniform p_day/D; else all into the coldest hour (ties → earliest).
* Wind: drag = 1 sea / 0.72 land; \`u = u0 + drag·mix(du)\`, \`v = v0 + drag·mix(dv)\`; pressure delta mix(d_p);
  storm cloud mix(cloud); front/kind from the nearer sample (f < 0.5 → j, else j+1); cyclone wind mix(best).
* Local phase for locked/no-solar planets: \`(t/D + lon/360) mod 1\` (only for convection timing/mixing).

### 3.12 Hour rows (\`_hours\`)

Moisture line: last 3 h of previous day's rain + today + first 3 h of next day (MOIST_H = 3).
For hour h (t = day·D + h, x = (h+0.5)/D − 0.5):
* \`es = es(Tc)\`; \`p_h = max(p_s + dps, 0.5·p_s)\`; \`e = min(across(e_day, x), es)\`.
* \`moist = 1 − min|j|/(3+1)\` over j ∈ [−3,3] with rain>0 (0 if none). [NEW] (DECISIONS 98) On a wet map the air (\`Tc + m·6x'(1−x')\`, x' = (h+0.5)/D,
  and its e) takes up water at constant energy (\`cp dT = −L dw\`) toward 0.92 of saturation at the temperature it then has; \`moist\` is the share of
  the way. \`m\` is the warmth the rain of the day takes, solved so that the mean of the hours stays the mean of the day.
  \`e = min(e, 0.5·p_h)\` (vapour can't exceed half the atmosphere).
* \`rh = 100·clamp(e/es, 0, 1)\`; \`Tw = wet_bulb(Tc, rh)\`; snow fraction = \`snow_fraction(Tw)\` if liquid else 1 (only when pr>0).
* Wind mixing: \`mixf = 1 + (0.22 land | 0.05 sea)·cos 2π(lst − 0.6)\` (lst at t+0.5); \`speed = max(hypot(u,v)·mixf, 0.2)\`;
  \`gust = speed·(1.45 + 0.35 if pr > 1 mm)\`; \`dir = atan2(−u, −v)\` in degrees mod 360.
* Cloud: \`max(clamp(across(cloud0, x) + storm_cloud + 0.3·moist, 0, 1), 0.7·moist)\`; 0 on a dry map.
* Fog: \`rh ≥ 94 && speed < 4 && pr ≤ 0 && wet map && Tc > −30\`.
* Thunder [NEW] (DECISIONS 98): \`1.3e-11 · max(0, CAPE − (225 over sea))\` J/kg times the rain of the showers (\`pr·shower\`, kg/m² in the hour) gives at
  least one ground flash within 8 km in the hour. CAPE: the parcel is the air of the hour before its rain; the column has the lapse rate of the
  planet from the mean of the day and is nowhere colder than the lifted mean air of the day.
* Storm flag: \`speed ≥ 24.5\` (Beaufort 10).
* Sun elevation at t+0.5: locked → \`asin(x·unit(0, substellar_lon))\`; else declination at year fraction
  \`(t/year_h) mod 1\`, hour angle \`2π(lst − 0.5)\`.
* Dew point: \`dew_point(e)\` if e > 1e-5 else −100. Feels-like from (Tc, rh, speed). Pressure \`max(p_h, 1e-6)\`.
* \`cyclone = kind if cyclone_wind ≥ 8 m/s\`.

### 3.13 Day / month / region / planet aggregates

* \`day()\`: means of temp/rh/vapour/pressure/wind/cloud over hours; min/max temp; max gust; sums of rain/snow/precip;
  counts of fog/thunder/storm hours; sets of fronts/cyclones.
  * Temperature anomaly: \`tbar[day] − norm_mean(day)\`.
  * Heat/cold wave: \`limit = 1.5·sqrt(σ_t²(0.92² + 0.4² + 1.25²) + 2)\`; anomalies an[−2..+2]; heatwave if some
    3-day window within those 5 days is all ≥ limit and today ≥ limit (cold symmetric with ≤ −limit).
  * Drought/SPI: SPI-3 evaluated at the **end of the day's month**.
* \`month()\` (fast path, no days): temp = temp_mean(month); norm; precip; SPI; snow estimate
  \`precip·Φ((273.15 + 0.8 − T)/max(2.2 + 0.6·a_d, 0.5))\`; monsoon flag = \`site.monsoon ≥ 0.2 && seasonal ≥ 1.15\` with
  \`seasonal = 1 + a_p·sinc(π(t1−t0)/year_h)·cos θ(mid)\`. \`detail=true\` adds sums over \`day()\` (wet day = ≥ 1 mm).
* \`climate_normal(lat,lon,month)\` = (norm temp, norm precip) without anomalies.
* \`region_day(lat, lon, day, radius_km=300, n=5)\`: n×n grid, \`dlat = deg(radius/R)\`, rows lat + fy·dlat clamped
  ±89.9, cols lon + fx·dlat/max(cos lat, 0.05), fy, fx ∈ [−1,1]; each node = \`day()\` (exact equality); mean of
  temp/precip/snow/wind/cloud/rh/pressure; max gust; storm_share; wet_share (≥ 1 mm).
* \`planet_month(month, stride=1)\`: month() at every stride-th map cell; cos-lat weighted (floor 1e-3) mean temp and
  precip; drought share; number of storms active at the month start.

### 3.14 Storm catalogue (\`storms.py\`)

Constants: \`COARSE_DEG = 10\`, \`PHASES = 12\`, \`SST_TC_C = 26.5\` (TC genesis SST threshold), \`TC_MIN_LAT = 5°\`,
\`ETC_RATE_PER_DAY = 0.52\` (calibrated: ~5 extratropical cyclones/day on Earth), \`TC_RATE_PER_DAY = 0.225\`
(calibrated: ~90 TCs/year on Earth), \`ETC_LIFE_H = (72, 168)\`, \`TC_LIFE_H = (96, 288)\`, \`NODE_H = 6\`,
max life 288 h.

**Birth table** (built once): 18×36 coarse grid, centres \`(−90 + (a+0.5)·10, −180 + (o+0.5)·10)\`, each = cmap.sample.
\`km_deg = πR/180\`, \`rot_rel = clamp(23.9345/|rot_h|, 0, 4)\`, \`air = press/(press + 0.05)\` with press = clamp(p_bar, 0, 3).
For each phase p = (ph+0.5)/12, temps T = seasonal norm at phase (§3.7) for every coarse cell; per cell:
* \`area = cos φ\`; gradient with centred differences, one-sided at the pole rows:
  \`dy = max((min(a+1,17) − max(a−1,0))·10·km_deg, 1)\`, \`dx = max(2·10·km_deg·area, 1)\`,
  \`grad = hypot((Tn − Ts)/dy, (Te − Tw)/dx)·1000\` (K per 1000 km), lon periodic.
* ETC weight: \`area·max(grad − 2, 0)/6·min(1, |sinφ|/0.5)·rot_rel·(1 if precip > 0 else 0.25)·air\`.
* TC weight (sea, 5 ≤ |φ_cell| ≤ 35, wet map): \`area·max(T − 273.15 − 26.5, 0)·min(|sinφ|/0.2, 1)·rot_rel\`.
* \`rate_e = min(0.52·Σwe/Σarea·18, 14)·day_h/24\`, \`rate_t = min(0.225·Σwt/Σarea·18, 2)·day_h/24\` (per calendar day);
  cumulative weight arrays for sampling. (Earth fixture: rate_e 4.0–5.8/day, rate_t 0.07–0.45/day by phase.)

**Generation for birth day d** (stream (seed,"storms",d); draw order matters for reproducibility):
phase = \`(d·day_h/year_h) mod 1\`, row = table[int(phase·12) mod 12]. For kind in [ETC, TC]:
\`count = poisson(rate)\` (Knuth multiplicative, limit exp(−min(λ,30)); drawn even if the kind has no weight, then
forced to 0). For n in 0..count: \`u = U·cum_last\`, cell = first index with cum ≥ u (bisect_left), lat = cell.lat + U(−5,5),
lon = cell.lon + U(−5,5); TC: if |lat| < 5 reflect \`lat = copysign(10 − |lat|, cell.lat)\`; \`born = d·day_h + U(0, day_h)\`; track.

**Track** (\`deg_per_h(ms) = ms·3.6/(πR/180)\`, p_rel = clamp(p_bar, 0.01, 5), s = sign(lat), rot = sign(rot_h)):
* ETC: life ~ U(72,168); \`dp = (10 + 35·Beta(2,4))·p_rel\` hPa; \`vmax = 0.62·sqrt(dp·100/(1.2·p_rel·e))\` (gradient wind
  balance, Holland-type with B=1, ρ = 1.2·p_rel, 0.62 surface reduction); radius = clamp(Rossby radius at
  max(|lat|,15), 250, min(1600, 0.35R)) km; steering \`ue = rot·U(7,15)\` m/s (eastward), \`vn = s·U(0.5,3)\` (poleward); rmax = radius.
* TC: life ~ U(96,288); \`sst = norm_at_phase(cell, phase) − 273.15\`; potential intensity \`pot = clamp(30 + 9(sst − 26.5), 25, 85)\`;
  \`vmax = clamp(pot·(0.45 + 0.55·Beta(1.6,2.4)), 18, 85)\`; \`dp = AH77⁻¹(vmax)·p_rel\`; radius = clamp(U(250,550), 100, 0.2R);
  rmax = clamp(radius·U(0.08,0.16), 15, 120); \`ue = −rot·U(3,7)\` (westward), \`vn = s·U(1,3)\`.
* Both: \`recurve ~ U(0.35, 0.6)\`. Nodes i = 0..=steps, steps = int(life/6) + 1:
  \`frac = min(1, 6i/life)\`, \`shape = sin(π·frac)^(1.3 TC | 1.0 ETC)\`; TC land decay: if current position is land on
  the coarse grid, land_h += 6 (before computing), \`decay = exp(−land_h/14)\`; node = (born + 6i, la, lo, max(shape·decay, 0)).
  Motion: TC after recurvature (frac > recurve): \`e = −1.2·ue, v = 1.6·vn\`; \`la = clamp(la + deg_per_h(v)·6, −85, 85)\`;
  \`lo += deg_per_h(e)·6/max(cos(la_new), 0.15)\`.
* end_h = born + life; hemisphere = +1 if coriolis(lat_birth, rot_h) ≥ 0 else −1.

**Position at t**: None if t < node0.t or t > end_h; i = min(int((t−t0)/6), len−2); linear interpolation of lat, lon,
intensity; segment displacement (dlat, dlon).

**Active set at t**: birth days floor((t − 288)/day_h) ..= floor(t/day_h); skip if intensity ≤ 0.01. Precompute centre
unit vector c, along-track unit tangent (east·dlon·cosφ + north·dlat normalised), angular radius rr = radius/R,
rm = rmax/R, reach = min(3.5·rr, 1.5) rad.

**Effect at point x (unit), time t** — for each active storm with x·c ≥ cos(reach):
\`r = acos(x·c)\`, \`q = r/rr\`, \`gauss = exp(−q²)\`, \`o = x − c(x·c)\`, \`ξ = (o·along)/rr\` (along-track coordinate, + ahead).
* Pressure: \`drop = dp·I·gauss\`; d_p −= drop; deepest = max.
* TC: \`ratio = r/rm\`; \`speed = vmax·I·(ratio if ratio<1 else ratio^−0.6)·exp(−(q/2.2)^4)\` (modified Rankine vortex);
  d_t += 1.0·I·gauss (warm core); rain = 3·I·exp(−(q/0.8)²) mm/h; cloud = 0.75·I·exp(−(q/1.2)²).
* ETC: \`speed = vmax·I·q·exp(½(1 − q²))\` (peaks at q = 1); d_t += 5.5·I·ξ·exp(−q²/2) (warm sector ahead, cold behind);
  \`band = exp(−((ξ+0.35)/0.22)²) + 0.6·exp(−((ξ−0.55)/0.3)²)\`; rain = I·(0.35·gauss + 1.1·band·exp(−0.35q²));
  cloud = 0.7·I·exp(−0.45q²); fronts if q < 1.6 and I > 0.25: |ξ+0.35| < 0.14 → Cold; else if |ξ−0.55| < 0.14 and none yet → Warm.
* Wind direction: tangential \`τ = c × o\` normalised; \`du += hemisphere·speed·τ·east\`, \`dv += hemisphere·speed·τ·north\`
  (cyclonic: counter-clockwise in NH for prograde rotation).
* kind/best = storm with largest speed at x.
* Superposition caps: \`d_p = max(d_p, −1.25·deepest)\`; if |(du,dv)| > 1.15·best > 0 rescale to 1.15·best;
  cloud = min(cloud, 1).

**Listing at t**: per active storm: id, kind, lat, lon (wrapped, rounded 3 dp), intensity (4 dp), wind = vmax·I,
pressure deficit dp·I, radius; sorted by id. (Rounding is presentation — Rust returns raw f64.)

### 3.15 State / persistence

State = {version: 2, seed, climate_hash, climate? (deep copy of normalized input)}. climate_hash = blake2b-96 of
canonical sorted-key JSON of the normalized climate. from_state verifies version and that the supplied climate
hashes to climate_hash. Since the engine is a pure function, (seed, climate) **is** the full state; all caches are
derived and must not affect results.

---

## 4. Public API (Rust)

\`\`\`rust
pub struct WeatherEngine { /* climate map, planet, calendar, waves, storm catalogue, caches */ }

impl WeatherEngine {
    pub fn new(climate: ClimateMap, planet: PlanetParams, seed: u64) -> Result<Self, WeatherError>;
    pub fn calendar(&self, t_h: f64) -> CalendarInfo;
    pub fn month_start(&self, month: i64) -> i64;          // first day of running month
    pub fn month_of_day(&self, day: i64) -> i64;
    pub fn day_h(&self) -> u32;

    pub fn hour(&self, p: GeoPoint, t_h: f64) -> Result<HourWeather, WeatherError>;      // floor(t_h)
    pub fn hours(&self, p: GeoPoint, t0_h: i64, count: usize) -> Result<Vec<HourWeather>, _>;
    pub fn day(&self, p: GeoPoint, day: i64) -> Result<DayWeather, _>;
    pub fn month(&self, p: GeoPoint, month: i64, detail: bool) -> Result<MonthWeather, _>;
    pub fn climate_normal(&self, p: GeoPoint, month: i64) -> (f64 /*°C*/, f64 /*mm*/);
    pub fn region_day(&self, center: GeoPoint, day: i64, radius_km: f64, n: usize) -> RegionDay;
    pub fn planet_month(&self, month: i64, stride: usize) -> PlanetMonth;
    pub fn storms_at(&self, t_h: f64) -> Vec<StormListing>;
    pub fn storms_born_on(&self, day: i64) -> Arc<[Storm]>;
    pub fn to_state(&self, include_climate: bool) -> WeatherState;
    pub fn from_state(state: &WeatherState, climate: Option<ClimateMap>) -> Result<Self, _>;
}
pub struct GeoPoint { lat_deg: f64, lon_deg: f64, elevation_m: Option<f64> /* None = map elevation */ }
\`\`\`
\`&self\` methods with interior, thread-safe caches (e.g. \`DashMap\`/sharded LRU) — results are cache-independent.

Time conversion used by the world (from the adapter): world clock in seconds → weather hour = t_s/3600.
History query used by ground/snow/water subsystems: \`hours(p, floor(t_h) − n + 1, n)\` (oldest first), window ≤ one
planet year capped at 366·24 h.

Events [NEW]: the engine is pull-based; to integrate with a world event log, provide an optional scanner
\`fn events_between(&self, region, t0, t1) -> Vec<WeatherEvent>\` emitting \`StormBorn{id}\`, \`StormDissipated{id}\`,
\`StormLandfall{id, t}\`, \`HeatwaveStart/End\`, \`ColdwaveStart/End\`, \`DroughtStart/End\`, \`FirstFrost\`, \`Thunderstorm\`,
\`Fog\` — derived purely from the functions above so they are replayable.

---

## 5. Dependencies and cross-cutting needs

* **Planet/climate generator** (upstream): supplies per-cell tm, tj (N-solstice), td (S-solstice), precip (mm/yr),
  sea, elevation (clamped ≥ 0 by the adapter), optional prevailing wind; and the body block (radius, gravity,
  sidereal rotation, year length, obliquity, tidal lock, surface pressure). Adapter converts °C → K.
* **Time base**: weather hour 0 must coincide with the northern vernal equinox of orbit year 0. The world clock must
  pin this epoch (or the engine needs an \`equinox_offset_h\` parameter [NEW]). Calendar-day length day_h may differ
  from 24 h for fast rotators; the world calendar must agree with \`calendar()\`.
* **RNG**: one world seed → weather seed (adapter used \`weather_seed\` or planet \`seed\`). Streams needed:
  \`("waves", name)\` ×4, \`("storms", birth_day)\`. Use a keyed counter-based generator (e.g. \`hash(seed, tag, idx)\` →
  ChaCha8/PCG stream). Requirements: uniform f64 in [0,1), uniform ranges, Beta(α,β) (via two Gammas), Poisson (Knuth
  for λ ≤ 30 or PTRS), inverse normal CDF and normal CDF (Acklam / erfc-based; deterministic f64, no libm variance —
  prefer a pure-Rust implementation such as \`libm\` crate for sin/cos/exp to guarantee cross-platform bit determinism).
* **Hashing**: stable content hash for the climate (blake3 over canonical little-endian f64 bits), not JSON.
* **Consumers**: perception/scene (temp, wind, rain, snow, cloud, fog, thunder, storm, humidity, feels-like);
  sky/light (sun elevation — should ultimately come from a shared astronomy module, see §8); environment/ground
  (snow accumulation, wet ground, ice from hourly history); bodies (feels-like, wet-bulb for heat stress);
  agriculture/economy (monthly precip, drought, monsoon); travel/navigation (storms, wind, gusts).
* **IDs**: StormId = (birth_day: i64, kind, ordinal: u16), totally ordered.
* **Ledger**: none required (pure function). If world actions ever feed back into weather (cloud seeding, magic),
  that must be a separate overlay layer [NEW], never mutating the base function.

---

## 6. Invariants and test cases to port

Physics (exact numeric expectations):
* es_water(0) = 6.112 ±0.01; es_water(20) = 23.37 ±0.1; es_water(100) = 1013.25 ±6; es_ice(−20) = 1.032 ±0.01.
* Clausius–Clapeyron: es(16)/es(15) − 1 ∈ (0.06, 0.075).
* dew_point(es_water(t)) = t ±1e-3 for t ∈ {−20, 0, 10, 25, 40}.
* wet_bulb(20, 50) = 13.7 ±0.15; wind_chill(−10, 20 km/h) = −17.9 ±0.2; heat_index(32.2, 70) = 40.6 ±0.8.
* ISA: p(1000 m) = 898.7 ±0.5; p(5000 m) = 540.2 ±1.0.
* coriolis(45°) = 1.031e-4 ±2e-7; Rossby radius(45°) ∈ (800, 1100) km; coriolis(45, −23.9345) < 0.
* insolation(0°, δ=0) = 1361/π ±0.1; insolation(89.9°, δ=23.44°) = 1361·sin δ ±3; elevation(23.44°, δ, H=0) = 90;
  day_fraction(60°, δ)·24 = 18.5 ±0.2; day_fraction(75°, δ) = 1.
* beaufort(25) = 10; saffir_simpson(33) = 1, (71) = 5; AH77(60 hPa) = 48.2 ±1; inverse∘forward = identity (6 dp).
* feels_like(48.7, 99, 1) < 70.71; feels_like(60, 90, 1) < 82.01; feels_like continuous (step < 0.5 per 0.05 K for
  rh ∈ {20, 50, 92, 100}, wind ∈ {0.5, 8}, T from 5 to 45).
* saturation_temp_k(1013.25) ≈ 373.15.
* [NEW] (DECISIONS 98) Rain into air of 38 C and 50 %, 1 bar: 29.68 C and 38.34 hPa at 92 %; half of the way: 33.84 C and 35.75 hPa. Wet bulb 28.6 C,
  where moistening at an unchanged temperature gave 36.8 C.
* [NEW] (DECISIONS 98) CAPE at 1000 hPa and 6.5 K/km, air of the hour over the mean of the day, both with vapour e: 30 over 25 C, 24 hPa: 1660 J/kg; 20 over 15 C,
  14 hPa: 342; 5 over 0 C, 6 hPa: 242 (±2 %); 26.6 over 26 C, 28 hPa (a sea): < 5. 1000 J/kg and 10 mm/h give 0.13 flashes per km² and hour over land and
  0.10075 over sea; one flash within 8 km in the hour needs CAPE × shower rain = 382.6 J/kg·mm/h.

Determinism and closure (fixtures: earth_like(6°) seed 11; tidally_locked seed 5):
* Query order independence (25 random (lat, lon, t), forward vs reversed with interleaved day/month queries).
* Different seeds change day temp.
* State JSON round trip reproduces hour; slim state + wrong climate → error; mutating an exported state does not
  change the engine and makes the state invalid.
* Closure (to 1e-7 for month, 1e-8 for day): month mean T = mean of day means; month precip = Σ day precip; day mean =
  mean of hours; day precip = Σ hours; day max = max hour. Cases: Earth (45,10,m7), (−33,150,m123), (5,−60,m400);
  locked (10,20,m50); dry (20,30,m12); slow rotator (20,30,m12); rotation 1.4 h, 24.62 h, −23.9345 h at (30,20,m9);
  phase edges uniform 368 K/1 bar and 262 K/0.004 bar at months 3 and 40.
* region_day nodes equal day() exactly; planet_month cells equal month() exactly.
* Month boundary jump of daily temp < 16 K (months 100–111 at 45N 10E). No midnight step: mean |ΔT| at midnight
  < 1.5× overall mean; max hourly step < 6 K (48N 15E, 90 days). Midnight continuity for temp, vapour, dew point,
  cloud, rh: mean midnight step < 2× mean other step over a year.
* Close-but-different inputs never share a cache entry (lon −90 ± 2e-7; elevation 99.96 vs 100.04; storm end ±2e-7 h).
* Poles: hour identical for all lon at lat ±90.

Climatology (statistical, keep as property tests with the same tolerances):
* 200-year mean of monthly temp = site tm ±0.25 K; yearly precip / norm ∈ (0.92, 1.08) at 4 sites.
* Northern normal peak month ∈ [3,5] of the 12-month running index, southern ∈ [9,11].
* Drought frequency over 800 random month samples ∈ (0.07, 0.26).
* A monsoon site exists in 10–25° lat with monsoon ≥ 0.3; max/min normal precip > 1.6; monsoon flag fires.
* Heat and cold waves both occur, each < 600 of 3000 days at 50N 40E.
* Storms: TC per year ∈ [60, 130], ETC per day ∈ [3, 7], max TC birth |lat| < 41; >400 TCs in 3000 days, all ≥ 5°;
  no TCs on the tidally locked fixture (cold sea); a strong ETC (I > 0.7) lowers local pressure below 1012 hPa.
* Retrograde: local noon at lon 90 is 6 h after lon 0 ((noon(90) − noon(0)) mod 24 = 6); all northern storms have
  hemisphere < 0.
* Synchronous without flag (rot 2400 h, year 100 d): sun elevation constant.
* Short years (5.5, 11.2, 1.25 d): calendar year = floor(t/year_h), year_fraction ∈ [0,1). 3-day year: month = 1 day.
* Fast rotation (1.4, 2.49, 3.4 h): day_h ≥ 6 and diurnal range > 0.5 K.
* Map wind magnitude respected: map u = 20 m/s gives mean wind > (u = 1 case) + 10.
* Ranges (300 random hours, Earth): −90 < T < 62 °C; rh ∈ [0,100]; cloud ∈ [0,1]; rain, snow ≥ 0; dew ≤ T + 0.05;
  800 < p < 1040 hPa.
* Climate of weather at 48N 15E over 1500 days: mean wind ∈ [2.5, 10]; wet-day (≥1 mm) share ∈ [0.18, 0.5];
  storm-day share < 0.03.
* Locked: day side warmer than night side; sun > 85° at substellar, < −85° at antistellar; normals equal for all months.
* Dry planet: zero precip and fog; diurnal range > 40 K; Mars-like hourly range ∈ [55, 110] K at (0,0).
* Extreme cold thin atmosphere (tm 60 K, 1e-5 bar): T ≥ 15 K always, range > 5 K.
* High elevation 60 km: T > 150 K, 0.01 < p < 2 hPa; elevation 1e6 m rejected. −430 m vs 0 m pressure difference = 54 ±6 hPa.
* Water phases: for (285 K, 0.004 bar), (300, 0.01), (330, 0.1), (400, 1), (500, 1): vapour ≤ pressure and zero rain;
  precipitation only at temperatures < saturation_temp(p) + 3 K; below 0.006 bar no liquid rain.
* Polar night (85N around year fraction 0.75): diurnal harmonic < 0.3 K; 30N > 1 K.
* Input rejection: NaN/Inf in precip, tj, h, tm; lat 200; gravity 0; pressure −1; radius Inf; tm in °C (15.0); missing precip.
* Index validation: day(10.0) == day(10); day(10.5)/NaN rejected; lon Inf rejected; storms_at(NaN) rejected.
* kNN equals brute force for random maps of 12/60/300 cells.
* Performance target: 24 hours at a fresh site < 3 s (Python); planet_month < 5 s. Rust target [NEW]: 100× faster.

---

## 7. Known bugs / weak spots in the Python version

All 61 Python tests pass (verified by running \`python -B test_weather.py\`: 61 OK in 19 s). Issues found by reading:

1. **Locked prevailing wind precedence**: \`return base*e/m, base*n/m if x[0] < 0.999 else 0.0\` — the conditional binds
   only to the v component. Harmless (e, n are ~0 at the substellar point anyway) but wrong intent. Rust: explicit
   \`if dot >= 0.999 { (0,0) } else { … }\`.
2. **Precip normaliser uses nominal month length**: \`log_norm\` is computed with \`month_h\`, but real months are an
   integer number of days (e.g. 30 vs 31 on Earth, or 1 vs 2 days on short years), so \`E[multiplier] ≠ 1\` slightly;
   additionally the normaliser is an expectation over random phases, not over time for a fixed realisation, so
   long-run totals drift by up to ±8 % (tests tolerate 0.92–1.08). Rust: compute log_norm per actual month length
   (cache per length), and optionally [NEW] renormalise with the empirical mean of the realised field over a long
   reference window (e.g. 50 years at the site, computed analytically: the time mean of exp(σ·mean) can be
   estimated with a fixed quadrature) — or accept and document.
3. **Daily drought flag looks ahead**: \`day().drought\` uses SPI at the end of the month, i.e. future days. In a pure
   function that is self-consistent, but agents perceiving "drought today" would know the future. Rust: SPI over the
   trailing 3·month_h window ending at the *day's end*.
4. **Hour fields depend on day+1** (across(), parabola edge, moisture line). Fine for a pure function, but means
   \`hour(t)\` is not computable from the past only; any "forecast" API must be honest that the engine is an oracle.
   Keep, but provide a deliberately noisy \`forecast()\` [NEW] for in-world agents (see §8).
5. **Storm birth latitude can reach ±90** (coarse centre 85 + U(−5,5)); the first node is not clamped (later nodes are
   clamped to ±85). Rust: clamp the birth latitude to ±85 too.
6. **Poisson cap**: \`exp(−min(λ,30))\` silently turns any λ > 30 into Poisson(30). Rates are capped at 14·day_h/24 ≤ 28
   so unreachable now, but use a proper sampler.
7. **Tropical potential intensity uses the seasonal air-temperature norm of the coarse cell, not SST**, and is sampled
   from \`cmap.sample\` at 10° centres, so a coarse cell that is mostly land but whose nearest cell is sea counts as sea.
   Acceptable approximation; document it.
8. **Unbounded float-keyed caches** (\`active()\` keyed by exact t, LRU 4096; sample cache 60000) — correctness OK, memory
   bounded only by LRU. Rust: key storm samples by integer sample index (already done for \`_sample\`), compute
   \`active\` per integer sample index where possible.
9. \`StormCatalog.cells\` unused; \`_solar_day\` docstring placed after a statement (no-op); listing emits duplicate
   \`max_wind_ms\`; \`climate_normal\` silently ignores elevation.
10. **Rotation < 1 h** is "not fast": day_h = 24 and the slow-diurnal term averages ~0 over an hour, so ultra-fast
    rotators lose the diurnal cycle entirely. Rust: treat solar_h < 1 like fast with solar_cycles = ceil(6/solar_h).
11. **Locked planets ignore obliquity/eccentricity** (no libration) and **no planet has orbital eccentricity** —
    seasons are purely obliquity-driven sinusoids; a world with eccentric orbit gets no perihelion season. See §8.
12. Wind direction convention is "from" (meteorological) — document; the u/v fields are "to".

---

## 8. Improvements for the Rust design

* **Crate layout**: \`weather::{physics, noise, climate_map, calendar, site, norms, month, day, hour, storms, api}\`.
  \`physics\` is a no-alloc pure-function module re-exported for other subsystems (bodies, sky, hydrology).
* **Typed units**: newtypes \`Kelvin\`, \`Celsius\`, \`Hpa\`, \`Mm\`, \`MetersPerSecond\`, \`Hours\` to kill the Python K/°C mixing.
* **Integer time**: weather is hourly; take \`t: i64\` hours (plus a separate f64 API for storm positions). Use
  \`div_euclid\` for days (negative times are valid).
* **Site as a value**: \`Site\` is immutable and cheap to clone; caches keyed by \`(SiteKey, day)\` with
  \`SiteKey = (lat.to_bits(), lon.to_bits(), elev.map(to_bits))\`. Provide \`site(p) -> Arc<Site>\` publicly so hot paths
  (an NPC standing still) skip re-sampling.
* **Batch / tile evaluation** [NEW]: \`hours_tile(points: &[GeoPoint], t0, n)\` evaluating storms once per sample time
  for many points (storm \`active()\` is shared), enabling whole-region simulation each tick.
* **Shared astronomy** [NEW]: move declination / solar phase / sun elevation into a \`sky\` module that also handles
  orbital eccentricity (Kepler equation), so weather and lighting agree; weather takes \`fn insolation(lat, lon, t)\`
  and derives seasonal forcing from it. Add an eccentricity-driven seasonal term
  \`tm·(1 + e cos(M − ϖ))^(1/2)\` scaling [NEW], default e = 0 keeps current behaviour.
* **Precipitation type richness** [NEW]: classify hourly precip into drizzle/rain/showers/freezing rain/sleet/snow/
  hail: freezing rain when 0 < snow_fraction < 0.5 and Tc ≤ 0; hail when thunder and Tw ∈ [−5, 15] and rate > 5 mm/h.
  Visibility [NEW]: fog → 200 m, heavy snow → 500 m, rain → 10 km/(1 + rate), else 20+ km — needed by perception.
* **Agent-facing perception API** [NEW] (replaces the prose "scene weather words" layer):
  \`perceive(hour) -> WeatherPercept { temp_band, wind_band (Beaufort), precip_kind, intensity, cloud_oktas,
  visibility_m, thunder, sky_lit }\` — discrete, language-free categories for NPC utility functions.
* **In-world forecast** [NEW]: \`forecast(p, issue_t, lead_h, skill)\` = truth blended with a seeded error field
  (error σ growing ~ linearly with lead time, e.g. 1.0 K + 0.15 K/h for temperature; precip probability smeared
  across ±lead/8 h). Lets NPC farmers/sailors plan without the engine leaking the oracle.
* **Accumulators live elsewhere**: snowpack, soil moisture, river discharge, frost depth are stateful integrators in
  the hydrology/ground subsystem consuming \`hours()\`; weather stays pure. Provide \`degree_days(p, t0, t1, base)\` and
  \`precip_sum(p, t0, t1)\` helpers computed from month/day cores (cheap, exact).
* **Weather overlays** [NEW]: \`WeatherOverlay\` trait (e.g. a spell, a volcanic ash cloud, a city heat island) applied
  after the base function: \`fn modify(&self, p, t, &mut HourWeather)\`; overlays are part of world state, logged,
  seeded, and ordered by id, so the base engine remains a pure oracle while the world can affect weather.
* **Storm catalogue as a first-class world object**: \`StormId\` stable, named storms [NEW] via a seeded name table
  (index only, no prose); storm categories exposed (Saffir–Simpson for TC, \`dp\`-based class for ETC).
* **Exact closure as property tests** (proptest) rather than a handful of fixed points.
* **Numerics**: use the \`libm\` crate for transcendental functions for cross-platform bit determinism; implement
  inverse-normal (Acklam with one Halley step) and normal CDF (erfc via \`libm::erfc\`).
* **Data**: no large embedded tables — the climate map comes from the planet generator at runtime. Synthetic
  fixtures (\`earth_like\`, \`tidally_locked\`, \`dry_planet\`, \`slow_rotator\`) are ~80 lines of closed-form code; port
  them into \`weather::fixtures\` (test + demo use). Formulas, for reference:
  * grid: centres \`−90 + (i+0.5)·step\`, \`−180 + (j+0.5)·step\`, step 6°.
  * sea mask: \`sin(2λ + 0.6)cos φ + 0.55 sin(3φ + λ) + 0.25 cos(5λ − 2φ) < 0.42\` (radians).
  * earth_like: \`tm = 300.15 − 45 sin²φ\`; amp = 2 + 6|sinφ| (sea) or 3 + 24|sinφ| (land); tj = tm + sgn(lat)·amp,
    td = tm − sgn·amp; precip = (250 + 1900 exp(−(|φ|/11)²) + 850 exp(−((|φ| − 48)/15)²))·(0.75 on land); h = 0 sea, 350 land;
    planet R 6371, g 1, rot 23.9345, year 365.2422 d, obl 23.44, p 1 bar.
  * tidally_locked(period 11.2 d): μ = cosφ cosλ; \`tm = 250 + 45·max(μ,0)^0.5 − 18·[μ<0]\`; tj = td = tm;
    precip = 60 + 2400·max(μ,0)²; all sea; R 7100, g 1.1, rot = year = period; obl 0; locked.
  * dry_planet: tm = 215 − 45 sin²φ, amp = 28|sinφ|; precip 0; all land, h 0; R 3390, g 0.38, rot 24.62 h,
    year 687 d, obl 25.2, p 0.006 bar.
  * slow_rotator: earth_like with rot 600 h, year 200 d, obl 5, R 6000.

---

## Dropped

* \`sim/world/scene_weather.py\` / "scene weather words" tests: glue to the environment/scene layer and golden/owner
  decision bureaucracy; the real mechanic (hourly history window ≤ one planet year, capped 366·24 h) is captured in §4.
* \`sim/physics_link/weather.py\`: Python adapter (id-keyed cache, field renaming); its unit conversion and time base are
  specified in §4–5.
* \`check_tc_relation()\` (test helper), rounding in \`listing()\` (presentation), \`max_wind_ms\` duplicate field.
* Python bit-exact RNG parity (Mersenne Twister / blake2b repr keys): not reproduced; determinism is per-Rust-engine.
