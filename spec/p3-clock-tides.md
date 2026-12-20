# P3 — clock-tides: day/year, calendar, sky (sun & moons), tides

Source (read-only reference): `books/ryu-an/engine/physics/clock_tides/` — `core.py` (268 lines), `orbits.py` (268), `sky.py` (345), `tides.py` (471), `test_clock_tides.py` (563, 62 unittest cases, **all pass**: `python3 -B test_clock_tides.py` → "Ran 62 tests in 3.3s OK").
Python version tag: `VERSION = 2`.

---------------------------------------------------------------------------------------------------

## 1. Purpose and scope

clock-tides turns a small star/planet/moons description plus a seed into an immutable **PlanetSystem**, and then answers *closed-form* questions about any instant `t` (seconds since world start):

* orbit of the planet (year length, Kepler position, distance → stellar flux);
* rotation (sidereal and solar day, retrograde spin, spin–orbit resonance / tidal lock with the star, mutual lock with a moon);
* which requested moons can physically exist (Roche limit, Hill stability, tidal migration, tidal decay, mutual Hill spacing) and where they end up after `age` of tidal evolution;
* moon orbits (Kepler + nodal precession, Laplace plane), phases, sky position, fall time of decaying moons;
* sky at a lat/lon: sun altitude/azimuth, light state (day/civil/nautical/astronomical twilight/night), surface flux, sunrise/sunset search, daylight length, daily-mean insolation (TOA), seasons;
* a calendar (year, month, day, h:m:s) with uniform leap distribution, all O(1) in `t`;
* tides at a coast point: equilibrium degree‑2 potential decomposed into long‑period/diurnal/semidiurnal species per body, ocean basin resonance, shelf step, 1‑D frictional bay (Bay of Fundy‑style amplification), depth caps with a soft limiter, high/low water search, spring/neap (syzygy/quadrature) times, coarse ranges, tidal dissipation power.

Design principle (keep it): **everything is a pure function of (system, point, t)**. There is no stepping, no accumulated state; skipping time is O(1). "Plausible model with honest units, not a scientific forecast" (module docstring).

Out of scope: weather, lux/illumination with clouds (that is `sim/physics_link/sky_light.py`, a consumer — see §5), n-body integration, multiple stars, planetary rings.

---------------------------------------------------------------------------------------------------

## 2. Data model (Rust sketches)

All internal units SI (kg, m, s, rad, W). Input spec uses astronomer units (M☉, L☉, R☉, M⊕, R⊕, AU, hours, degrees, Gyr).

### 2.1 Constants

```rust
pub const G: f64 = 6.6743e-11;           // m^3 kg^-1 s^-2
pub const AU: f64 = 1.495978707e11;      // m
pub const M_SUN: f64 = 1.98847e30;       // kg
pub const L_SUN: f64 = 3.828e26;         // W
pub const R_SUN: f64 = 6.957e8;          // m
pub const M_EARTH: f64 = 5.9722e24;      // kg
pub const R_EARTH: f64 = 6.371e6;        // m
pub const JULIAN_YEAR_S: f64 = 31_557_600.0;
pub const GYR_S: f64 = JULIAN_YEAR_S * 1e9;
pub const DEFAULT_K2_OVER_Q: f64 = 0.024; // present Earth incl. ocean
pub const LONG_TERM_FACTOR: f64 = 1.0/3.0; // geological-mean k2/Q = present/3
pub const LOVE_GAMMA: f64 = 0.69;         // 1 + k2 - h2: ocean tide relative to solid ground
pub const MOI_FACTOR: f64 = 0.33;         // I = moi * M R^2
pub const MIN_PERIAPSIS_STAR_RADII: f64 = 1.1;   // reject
pub const CLOSE_PERIAPSIS_STAR_RADII: f64 = 2.0; // flag
pub const NEAR_BREAKUP: f64 = 0.5;        // ω²R³/(GM) ≥ this → flag; ≥ 1 → reject
// orbits
pub const MAX_MOON_RATIO: f64 = 0.15;       // heavier = binary planet, dropped
pub const SMALL_MOON_RATIO: f64 = 1e-5;     // ≤ this: may be young/short-lived (Phobos)
pub const NEGLIGIBLE_MOON_RATIO: f64 = 1e-7;// ≤ this: does not tighten mutual gap
pub const SYNC_TOLERANCE: f64 = 0.02;
pub const RIGID_MOON_RADIUS_M: f64 = 2.0e5; // smaller → rigid Roche coefficient
pub const FLUID_K2: f64 = 0.94;             // J2 = k2_fluid * q_rot / 3
pub const PAIR_GAP_HILL: f64 = 2.0 * 1.7320508075688772; // 2√3 (Gladman 1993)
pub const MULTI_GAP_HILL: f64 = 8.0;                      // (Chambers 1996)
// sky
pub const MAX_SCAN_STEPS: usize = 200_000;
pub const DEFAULT_REFRACTION_DEG: f64 = 0.567;
// tides
pub const BASIN_Q: f64 = 4.0;
pub const DRAG_CD: f64 = 0.0025;
pub const BAY_STEPS: usize = 48;
pub const COAST_DEPTH_CAP: f64 = 0.5;  // coastal amplitude ≤ 0.5 × depth
pub const OPEN_DEPTH_CAP: f64 = 0.1;   // open ocean ≤ 0.1 × depth
pub const KNEE: f64 = 0.7;
pub const MEAN_CAP_SHARE: f64 = 0.5;   // permanent level offset ≤ 0.5 × cap
```

### 2.2 Input spec

```rust
pub struct SystemSpec { pub star: StarSpec, pub planet: PlanetSpec, pub moons: Vec<MoonSpec> }

pub struct StarSpec {            // defaults / allowed range (inclusive); out of range → Err
    pub mass_sun: Option<f64>,       // 1.0            [0.08, 20]
    pub luminosity_sun: Option<f64>, // mass^3.5       [1e-5, 1e6]
    pub radius_sun: Option<f64>,     // mass^0.8       [0.05, 30]
}
pub struct PlanetSpec {
    pub mass_earth: Option<f64>,     // 1.0            [1e-4, 30]
    pub radius_earth: Option<f64>,   // mass^0.27      [0.03, 4]
    pub a_au: Option<f64>,           // 1.0            [0.005, 100]
    pub eccentricity: Option<f64>,   // 0.0            [0, 0.9]
    pub obliquity_deg: Option<f64>,  // 0.0            [0, 180]  (>90 = retrograde spin)
    pub rotation_h: Option<f64>,     // 24.0 if None   [0.5, 1e7]  sidereal period
    pub age_gyr: Option<f64>,        // 4.5            [0, 14]
    pub perihelion_deg: Option<f64>, // seeded 2π·u("perihelion")   [-360, 720]
    pub lock: LockMode,              // Auto (default) | Forced(true) | Disabled(false)
    pub k2_over_q: Option<f64>,      // 0.024          [1e-5, 0.3]  present dissipation
    pub k2_over_q_long: Option<f64>, // k2q/3          [1e-6, 0.3]  geological mean
    pub love_gamma: Option<f64>,     // 0.69           [0.1, 1.0]
    pub moi_factor: Option<f64>,     // 0.33           [0.05, 0.4]
    pub refraction_deg: Option<f64>, // 0.567          [0, 5]
    pub ocean_depth_m: Option<f64>,  // 4000           [1, 2e5]
}
pub enum LockMode { Auto, Forced, Disabled } // Python accepts only True/False/"auto"; 1, 1.0, 0, "true", None → error

pub struct MoonSpec {
    pub mass_ratio: f64,             // REQUIRED       [1e-12, 1.0]  m_moon / m_planet
    pub distance: MoonDistance,      // REQUIRED: Km(f64 in [1,1e9]) wins over PlanetRadii(f64 in [0.1,1e6])
    pub eccentricity: Option<f64>,   // 0.05·u("moon_e",q,a)    [0, 0.5]
    pub inclination_deg: Option<f64>,// 6.0·u("moon_i",q,a)     [0, 180]  (>90 retrograde)
    pub density_kg_m3: Option<f64>,  // 3300                    [300, 9000]
    pub phase_deg: Option<f64>,      // M0 = 2π·u("moon_M",q,a)    [-720,720]
    pub node_deg: Option<f64>,       // Ω0 = 2π·u("moon_node",q,a) [-720,720]
    pub argp_deg: Option<f64>,       // ω  = 2π·u("moon_argp",q,a) [-720,720]
}
```
All numbers must be finite and non‑bool. `moons` must be a list.

Seed: integer, string, finite float, null, or a (nested) list of those. Lists survive JSON roundtrip (tuple → list must hash identically).

### 2.3 Built system (immutable, serializable)

```rust
pub struct PlanetSystem {
    pub version: u32,               // 2
    pub seed: Seed,
    pub star: Star, pub planet: Planet, pub orbit: Orbit, pub spin: Spin,
    pub moons: Vec<Moon>,           // survivors, sorted by (a_m, index)
    pub dropped_moons: Vec<DroppedMoon>, // sorted by index
    pub calendar: CalendarDef,
    pub flags: Vec<SystemFlag>,
}
pub struct Star { mass_kg: f64, luminosity_w: f64, radius_m: f64 }
pub struct Planet {
    mass_kg, radius_m, gravity /*G M/R², m/s²*/, rho /*kg/m³*/, inertia /*kg m²*/, age_s,
    k2_over_q, k2_over_q_long, love_gamma, refraction_deg,
    obliquity_rad /*0 after star lock*/, j2, laplace_radius_m, ocean_depth_m: f64
}
pub struct Orbit { a_m, e, n /*rad/s mean motion*/, period_s /*sidereal year*/, varpi /*longitude of periapsis, rad*/, m0 /* = -varpi */: f64 }
pub struct Spin {
    omega: f64,              // sidereal spin rate rad/s (after any lock)
    theta0: f64,             // π if solar day exists else 0  (t=0 is local midnight at lon 0)
    sgn: f64,                // +1 if cos(obliquity) ≥ -1e-12 else -1 (retrograde spin)
    omega_solar: f64,        // ω - sgn·n, snapped to 0 if |·| < 1e-9·max(ω,n)
    solar_day_s: Option<f64>,// 2π/|omega_solar|, None if 0 (1:1 locked)
    sidereal_s: f64,         // 2π/ω
    star_locked: bool,
    resonance: Option<f64>,  // spin/orbit ratio when star_locked (1.0, 1.5, 2.0 …)
    moon_locked_index: Option<usize>, // mutual (dual-synchronous) lock with that moon
    star_lock_time_gyr: f64,
}
pub enum MoonStatus { Stable, Synchronous, Migrated, ReachesDualSync /*transient, becomes Synchronous*/, Decaying }
pub struct Moon {
    index: usize,           // input position (stable ID)
    mass_ratio: f64, a_m: f64, dist_r: f64 /*a/R_p*/, requested_dist_r: f64,
    status: MoonStatus,
    lifetime_gyr: Option<f64>,  // time until reaching Roche limit, from "now" (t=0)
    falls_at_s: Option<f64>,    // lifetime_gyr·GYR_S; moon is gone for t > falls_at_s
    eccentricity: f64, inclination_rad: f64,
    n: f64,                // signed mean motion: -n_abs if inclination > 90°
    n_abs: f64, period_s: f64,
    m0: f64, node0: f64, argp: f64, node_rate: f64, // rad, rad/s
    plane: MoonPlane,      // Equator (inside Laplace radius or mutual lock) | Orbit (planet's orbital plane)
    eps_ref: f64,          // obliquity if Equator else 0 — rotation from reference plane to ecliptic
    spin_sgn: f64,         // 1 if Equator else Spin.sgn
    n_ecl: f64,            // signed motion in the planet-orbit plane: n·(sgn if Equator else 1)
}
pub enum DropReason { TooMassive, InsideRoche, OutsideHill, TidalDecay, MigratedPastHill, MutualInstability }
pub struct DroppedMoon { index: usize, mass_ratio: f64, requested_dist_r: f64, reason: DropReason }
pub struct CalendarDef { day_s: f64, conventional_day: bool, days_per_year: f64, months: u32, synodic_s: Option<f64> }
pub enum SystemFlag { ObliquityDampedByLock, LockExpectedButDisabled, PeriapsisCloseToStar,
                      NearBreakupRotation, MutualLockOrbitCircularized }
```

### 2.4 Clock

```rust
pub struct Clock { pub t_s: f64 }  // Python: {"system": ..., "t_s"}; advance(dt) = t + dt, must stay finite
```

### 2.5 Query results

```rust
pub enum LightState { Day, CivilTwilight, NauticalTwilight, AstronomicalTwilight, Night }
pub struct SunState { altitude_deg, azimuth_deg /*0=N, 90=E*/, declination_deg, hour_angle_deg /*(-180,180]*/,
                      light: LightState, is_day: bool, flux_w_m2 /*TOA normal*/, surface_flux_w_m2 /*max(0, flux·sin alt)*/ }
pub enum SunEventKind { Rise, Set }
pub struct SunEvent { t_s: f64, kind: SunEventKind }
pub enum DayState { Normal, PermanentDay, PermanentNight, LongDay, LongNight, PolarDay, PolarNight }
pub struct SunTimes { day_index: i64, start_s, end_s, sunrise_s: Option<f64>, sunset_s: Option<f64>, daylight_s, daylight_h, state: DayState }
pub enum Season { Spring, Summer, Autumn, Winter, None }
pub struct SeasonState { season: Season, solar_longitude_deg: f64, year_fraction_of_seasons: f64 }
pub struct CalendarDate { year: i64, month: u32 /*0-based*/, months_in_year: u32, day_of_month: u32 /*0-based*/,
                          day_of_year: u32 /*0-based*/, days_in_year: u32, day_index: i64,
                          hour: u32, minute: u32, second: f64, day_fraction: f64, conventional_day: bool }
pub enum MoonPhaseName { New, WaxingCrescent, FirstQuarter, WaxingGibbous, Full, WaningGibbous, LastQuarter, WaningCrescent }
pub struct MoonPhase { moon_index, illumination /*0..1*/, elongation_deg /*0..180*/, phase_angle_deg /*0..360*/,
                       phase: MoonPhaseName, distance_km, fallen: bool }
pub struct MoonInSky { phase: MoonPhase, altitude_deg, azimuth_deg, declination_deg, is_up /*alt > 0*/ }

pub struct CoastPoint { lat: f64 /*deg |·|≤90*/, lon: f64 /*deg |·|≤360*/,
    ocean_depth_m: Option<f64> /*default planet.ocean_depth_m*/, basin_width_km: Option<f64> /*5000*/,
    shelf_depth_m: Option<f64> /*50*/, open_ocean: bool /*false*/, bay: Option<Bay> }  // all > 0, finite
pub struct Bay { length_km, mouth_width_km, head_width_km, mouth_depth_m, head_depth_m: f64 } // all > 0
pub enum BodyRef { Star, Moon(usize) }      // Python index -1 = star
pub struct Forcer {                        // one per tide-raising body
    body: BodyRef, q /*body mass / planet mass*/, a_m, omega /*tidal (synodic) frequency, rad/s*/,
    orbit_n, ecc, locked: bool, mean_sin2_dec, max_dec, tilt, falls_at_s: Option<f64>, h_mean_m,
    // filled by coast_response:
    gain_long, gain_1, lag_1, gain_2, lag_2, mean_m
}
pub struct CoastResponse { point: CoastPoint /*normalized*/, forcers: Vec<Forcer>, cap_m, mouth_amp_m,
                           swing_bound_m, swing_gain, lat_rad, lon_rad }
pub enum TideTrend { Rising, Falling, Slack }
pub struct TideState { height_m, mean_level_m, unlimited_height_m, unlimited_swing_m, rate_m_per_h,
                       state: TideTrend, limited: bool, swing_gain, cap_m, by_body: Vec<(BodyRef, f64)> }
pub enum WaterKind { High, Low }
pub struct TideExtremum { t_s, kind: WaterKind, height_m }
pub enum SyzygyKind { Spring, Neap }
pub struct SpringNeapEvent { t_s, kind: SyzygyKind, moon_phase: MoonPhaseName /*New|FirstQuarter|Full|LastQuarter*/, moon_index }
pub struct Constituent { body: BodyRef, equilibrium_height_m, semidiurnal_amp_m, period_h: Option<f64> }
pub struct CoarseTide { spring_range_m, neap_range_m, mean_range_m, cap_range_m }
```

---------------------------------------------------------------------------------------------------

## 3. Algorithms (exact)

### 3.1 Seeded unit numbers (`core.unit`)

`u(seed, *labels) ∈ [0,1)`:
```
head = json.dumps(seed) if seed is list/tuple else str(seed)
text = "|".join([head] + [str(x) for x in labels])
u = big_endian_u64(sha256(utf8(text))[0..8]) / 2^64
```
Bit-compat hazards for a Rust port: `str(float)` is Python repr (shortest round-trip, always has ".0" or exponent, exponent form "1e-05" for |x|<1e-4 or ≥1e16); `json.dumps([1, 2])` = `"[1, 2]"` (comma+space); `str(None)="None"`, `str(True)="True"`. Labels used: `"perihelion"`; `"moon_e"|"moon_i"|"moon_M"|"moon_node"|"moon_argp"` followed by `q` and `a_m` (floats, **a in metres** after conversion); `"tide_phase"` followed by i ∈ {0,1,2}. Reference: `u(1,"perihelion") = 0.1788519606937756`, `u((1,2),"x",3) = 0.2535408105840704`.
Moon labels deliberately use content (q, a) not input index → results independent of moon input order.

### 3.2 Hut (1981) pseudo-synchronous spin-orbit ratio

```
e2 = e²
top = 1 + 7.5e2 + 5.625e2² + 0.3125e2³
bot = (1 + 3e2 + 0.375e2²)(1 - e2)^1.5
ratio = max(1.0, round_half_even(2·top/bot) / 2)
```
**Python `round()` is banker's rounding** (2.5 → 2). Use `f64::round_ties_even` in Rust. Mercury e=0.2056 → 1.5.

### 3.3 build_system (order matters)

1. Validate & default all inputs (ranges §2.2). `star_kg = mass_sun·M_SUN`, `m = mass_earth·M_EARTH`, `R = radius_earth·R_EARTH`, `a = a_au·AU`.
2. `rho = m/(4/3 π R³)`, `I = moi·m·R²`, `R* = radius_sun·R_SUN`, `periapsis = a(1-e)`. If `periapsis < 1.1 R*` → Err.
3. `n = sqrt(G(M*+m)/a³)`, `year = 2π/n`. `varpi = rad(perihelion_deg)` or `2π·u(seed,"perihelion")`.
4. Spin: `ω = 2π/(rotation_h·3600)` (rotation_h default 24). `ratio = hut(e)`.
   `star_torque = tidal_torque(k2q_long, M*, R, a)`; `lock_time = I·|ω − ratio·n| / star_torque`.
   `star_locked = lock==Forced || (lock==Auto && lock_time < age_s)`.
   If star_locked: `ω = ratio·n`; if obliquity>0 → obliquity=0, flag `ObliquityDampedByLock`.
   Else if lock==Disabled && lock_time < age → flag `LockExpectedButDisabled`.
   If periapsis < 2 R* → flag `PeriapsisCloseToStar`.
   `eps = rad(obliquity)`, `sgn = cos(eps) ≥ -1e-12 ? 1 : -1`.
5. Moons: resolve each MoonSpec → a_m (`distance_km·1000` else `dist_r·R`), defaults via `u(seed, label, q, a_m)`, angles to radians. Run **assess_moons** (§3.4) with ctx {m, R, rho, I, ω, a, e, M*, age_s, k2q_long, GYR_S, star_locked, spin_sgn=sgn}. It returns survivors, dropped list, possibly new ω (mutual lock), spin_locked_to.
6. `breakup = ω²R³/(Gm)`: ≥1 → Err; ≥0.5 → flag `NearBreakupRotation`.
7. `J2 = FLUID_K2/3 · ω²R³/(Gm)` (hydrostatic). Laplace radius (Tremaine, Touma & Namouni 2009):
   `r_L = (J2·R²·a³·(1−e²)^1.5 · m/M*)^(1/5)`.
8. For each surviving moon: `sign = incl>90° ? -1 : 1`, `n_m = sqrt(Gm(1+q)/a_m³)`, `mutual = (spin_locked_to == index)`, `equatorial = a_m < r_L || mutual`.
   * mutual: e=0, incl=0, `node_rate=0`, flag `MutualLockOrbitCircularized`.
   * equatorial (J2-driven): `node_rate = −1.5·J2·(R/a_m)²·n_m·cos i`.
   * else (solar-driven): `node_rate = −0.75·n²/n_m·cos i` (Earth's Moon → 18.6 yr).
   Fields: `n = sign·n_m`, `period_s = 2π/n_m`, `plane`, `eps_ref = equatorial ? eps : 0`, `spin_sgn = equatorial ? 1 : sgn`, `n_ecl = sign·n_m·(equatorial ? sgn : 1)`, `falls_at_s = lifetime_gyr·GYR_S`.
9. Solar day: `ω_sol = ω − sgn·n`; if `|ω_sol| < 1e-9·max(ω,n)` → 0. `solar_day = 2π/|ω_sol|` or None. `theta0 = ω_sol≠0 ? π : 0`.
10. Calendar: `conventional = solar_day is None || solar_day > year/4`; `day_s = conventional ? 86400 : solar_day`; `days_per_year = year/day_s`.
    Main moon = max by (mass_ratio, −a_m). `months = 12`. If main exists and `rate = |n_ecl − n| > 0`: `synodic = 2π/rate`; if `2·day_s ≤ synodic ≤ year/2`: `months = clamp(round(year/synodic), 2, 24)`. Finally `months = clamp(months, 1, floor(days_per_year))`.

Note for Earth: solar day 86399.994 s < year/4 ⇒ `conventional_day = false` and `day_s` is the true mean solar day, not exactly 86400.

### 3.4 Moon fate (orbits.py) — citations: Roche; Hill sphere / Domingos, Winter & Yokoyama 2006; mutual Hill spacing Gladman 1993, Chambers et al. 1996; constant‑Q tidal migration Goldreich 1966; dual synchronicity from angular-momentum conservation (Darwin instability).

Helper formulas:
```
roche(R, ρp, ρm, rigid) = k·R·(ρp/ρm)^(1/3),  k = 1.26 rigid / 2.44 fluid
hill_radius(a, e, m, M*) = a(1−e)(m/(3M*))^(1/3)
hill_stable_limit(a, e, m, M*, e_m, retro):            // Domingos 2006
    rH = a (m/(3M*))^(1/3)                              // note: no (1-e) here
    prograde:   max(0, 0.4895 rH (1 − 1.0305 e − 0.2738 e_m))
    retrograde: max(0, 0.9309 rH (1 − 1.0764 e − 0.9812 e_m))
sync_radius(m, q, ω) = (G m (1+q)/ω²)^(1/3)
mean_motion(m, q, a) = sqrt(G m (1+q)/a³)
migration_rate(a, m, q, R, k) = 3 k q (R/a)^5 n(a) a          // |da/dt|
B(m, q, R, k) = 6.5 · 3 k q R^5 sqrt(G m (1+q))              // d(a^6.5)/dt = B
migration_time(a1, a2) = |a2^6.5 − a1^6.5| / B
migrated_distance(a0, t) = (a0^6.5 + B t)^(2/13)
tidal_torque(k, M_pert, R, d) = 1.5 k G M_pert² R^5 / d^6
dual_sync_radius(m, q, I, ω, a):     // outer root, None = Darwin unstable
    Mt = m(1+q); μ = m q/(1+q); s = sqrt(G Mt)
    L = Iω + μ s sqrt(a)
    f(x) = I s / x^1.5 + μ s sqrt(x) − L
    x_c = sqrt(3I/μ); if f(x_c) > 0 → None
    lo = x_c; hi = 2·max(x_c, a); repeat ≤200: if f(hi)>0 break; hi *= 2
    100 bisections (f(mid)>0 → hi=mid else lo=mid); return (lo+hi)/2
moon_in_equator(ctx, a, ω) = a < laplace_radius(hydrostatic_j2(m,R,ω), …)
is_retrograde(ctx, spec, a, ω):
    rev = incl > 90°
    in equator → rev ; else → rev XOR (spin_sgn < 0)
```

`judge(ctx, spec, ω, sync_ok, can_spin_up) → {a_m, status, reason, lifetime_gyr, roche_m, retrograde}` (k = k2q_long, age = age_s):
```
start: a = spec.a, status=Stable, lifetime=None
if q > 0.15: Dropped(TooMassive)
R_moon = (3 q m / (4π ρ_moon))^(1/3); roche = roche(R, ρp, ρ_moon, rigid = R_moon < 2e5 m)
if a < roche: Dropped(InsideRoche)
retro = is_retrograde(...)
limit = hill_stable_limit(a_planet, e_planet, m, M*, e_moon, retro)
if a > limit: Dropped(OutsideHill)
a_sync = sync_radius(m, q, ω)
if sync_ok && !retro && |a/a_sync − 1| ≤ 0.02: Synchronous; return
if can_spin_up && !retro && a < a_sync && q > 1e-5 && !star_locked:
    a_ds = dual_sync_radius(m, q, I, ω, a)
    if a_ds != None && roche ≤ a_ds < a:
        if migration_time(a, a_ds) < age: a = a_ds, ReachesDualSync; return
        if age > 0: a = (a^6.5 − B·age)^(2/13), Migrated
        return
if retro || a < a_sync:                     // inward migration
    life = migration_time(a, roche); lifetime_gyr = life/GYR_S
    if life < age: (q ≤ 1e-5 ? Decaying : Dropped(TidalDecay))
    return
if q > 1e-5:                                // outward migration since formation near Roche
    a_min = migrated_distance(roche, age)
    a_ds = dual_sync_radius(m, q, I, ω, a); if a_ds: a_min = min(a_min, a_ds)
    if a < a_min:
        if a_min > limit: Dropped(MigratedPastHill); return
        a = a_min, Migrated
return
```
Semantics: "Decaying" small moons are kept (young capture, like Phobos) and fall at `falls_at_s` measured from t=0 ("now"). Lifetime is only set on the inward branch.

`assess_moons(ctx, specs)` — result independent of input order:
```
canonical key = (−q, a, e, incl_deg, density, M0, node0, argp, index)
ω = ctx.ω; locked_to = None
if !star_locked:                                       // pass 1: look for a mutual lock
  for spec in sort(specs, canonical):
    if q ≤ 1e-5: break                                 // sorted by mass desc
    v = judge(ctx, spec, ω, sync_ok=true, can_spin_up=true)
    if v dropped or v.retrograde: continue
    a = v.a; a_ds = None
    if v.status == ReachesDualSync: a_ds = a
    elif a ≥ sync_radius(m,q,ω)·(1−0.02):
        n_m = mean_motion(m,q,a); torque = tidal_torque(k2q_long, m·q, R, a)
        if I·|ω − n_m|/torque < age:                    // planet despun by the moon
            a_ds = dual_sync_radius(m,q,I,ω,a)
            if a_ds && a_ds > hill_stable_limit(a_p, e_p, m, M*, e_moon /*prograde*/): a_ds = None
    if a_ds: ω = mean_motion(m,q,a_ds); spec.a = a_ds; locked_to = spec.index; break
kept, dropped = [], []
for spec in sort(specs, canonical):
    v = judge(ctx, spec, ω, sync_ok = (index == locked_to), can_spin_up = (locked_to == None))
    dropped → record (index, q, requested_dist_r, reason) ; else keep with v.a, v.status, v.lifetime
significant = count(kept, q > 1e-7)
gap = significant ≤ 2 ? 2√3 : 8
mutual filter (kept in canonical order, i.e. heavy first): for each moon, against each already-accepted other:
    rH = ((q1+q2)/3)^(1/3) · (a1+a2)/2 ; if |a1−a2| < gap·rH → dropped MutualInstability
final sorted by (a_m, index); dropped sorted by index
return {moons, dropped, ω, spin_locked_to}
```
Note: the mutual-lock moon's final status comes from the second judge with sync_ok=true and is "Synchronous". The new ω after mutual lock feeds J2, the Laplace radius, solar day, breakup check.

### 3.5 Kepler & positions (sky.py)

`kepler(M, e) → (ν, r/a)`: `M = remainder(M, 2π)` (IEEE remainder → [−π, π]); if e<1e-10 return (M, 1). `E0 = e<0.8 ? M + e sin M : (M>0 ? π : −π)`. Newton ≤12 iterations: `δ = (E − e sinE − M)/(1 − e cosE)`, stop if |δ|<1e-12. `ν = 2 atan2(√(1+e) sin(E/2), √(1−e) cos(E/2))`, `r/a = 1 − e cosE`.

`sun_vector(t)` (star seen from planet, planet-orbit plane): `M = M0 + fmod(n t, 2π)` (M0 = −varpi ⇒ mean longitude 0 at t=0, i.e. year starts near the vernal equinox), `λ = ν + varpi`, `r = a·(r/a)`; returns (r cosλ, r sinλ, 0, r, λ).

`moon_vector(moon, t)`: `M = M0 + fmod(n_abs t, 2π)`; (ν, ra); `r = a·ra`; `drift = fmod(node_rate·t, 2π)`; `Ω = node0 + drift`; `u = ν + argp − drift` (node rotates the plane while the mean longitude still advances at n);
`x = r(cosΩ cos u − sinΩ sin u cos i)`, `y = r(sinΩ cos u + cosΩ sin u cos i)`, `z = r sin u sin i`. If `eps_ref ≠ 0`: `(y, z) ← (y cosε + z sinε, −y sinε + z cosε)` (equator → orbit plane). Return (x, y, z, r, atan2(y, x)).

`to_equator(x, y, z)` with ε = obliquity: `(x, y cosε − z sinε, y sinε + z cosε)`.
`local_theta(lon, t) = theta0 + fmod(ω t, 2π) + lon`.
`horizontal(vec, lat, lon, t)`: equatorial (x,y,z); `dec = asin(clamp(z/r))`; `H = local_theta − atan2(y, x)`;
`alt = asin(clamp(sinφ sinδ + cosφ cosδ cosH))`; `az = atan2(−cosδ sinH, sinδ cosφ − cosδ cosH sinφ) mod 2π`; hour = remainder(H, 2π).
`horizon_deg = −(deg(asin(min(1, R*/a))) + refraction_deg)` (uses mean a).

### 3.6 Sun state, events, daylight

`sun_at`: light = alt ≥ horizon_deg → Day; ≥ −6 → Civil; ≥ −12 → Nautical; ≥ −18 → Astronomical; else Night. `flux = L/(4π r²)`, `surface_flux = max(0, flux·sin alt)`. lat |·|≤90, lon |·|≤360 else Err.

`sun_events(lat, lon, t0, t1, level = horizon_deg)` (t1>t0 finite):
```
solar = solar_day_s or year; step = min(solar, year)/96
if solar > year/4: step *= (1 − e)^1.5             // slow rotators: finer near periapsis
count = ceil((t1−t0)/step); if count > 200000 → Err
scan b_i = min(t1, t0 + i·step); on sign change of f = alt − level bisect until hi−lo ≤ 0.5 s
emit {t = (lo+hi)/2, Rise if f(a)<0 else Set}
```
Day boundaries: `day_start(lon, d) = d·day_s − shift`, `shift = lon/360·day_s`, negated if ω_sol < 0.
`sun_times(lat, lon, day_index)`: events in [start, start+day_s); daylight integrates "up" intervals starting from `up = alt(start) ≥ horizon`; first rise / first set. State: events → Normal; else lit=(daylight>0): no solar day → PermanentDay/PermanentNight; conventional → LongDay/LongNight; else PolarDay/PolarNight.

`daily_insolation(lat, t, lon?)` (TOA W/m², 24h-mean):
* solar None (1:1 lock): requires lon; = `sun_at(...).surface_flux`.
* solar > year/4: requires lon; `window = solar ≤ 8·year ? solar : year`; mean of `surface_flux` at 192 midpoints `t + (i+0.5)/192·window − window/2`.
* otherwise classical: dec from equatorial sun vector, `F = L/(4πr²)`; if |cosφ| > 1e-12: `h0 = acos(clamp(−tanφ tanδ))` else `h0 = φδ > 0 ? π : 0`; `Q = F/π (h0 sinφ sinδ + cosφ cosδ sin h0)`.

`season_at(lat, t)`: `λ = sun_vector(t).λ mod 2π`; if `min(ε, π−ε) < 3°` → None; `k = floor(λ/(π/2)) mod 4` → [Spring, Summer, Autumn, Winter]; southern hemisphere (lat<0) k+=2. (Seasons are quarters of solar longitude, not of time.)

### 3.7 Calendar (O(1), uniform leap distribution)

```
sign = ω_sol < 0 ? −1 : 1
local = t + sign·lon/360·day_s
day_index = floor(local/day_s); frac = local/day_s − day_index
year_start(y) = floor(y·days_per_year)
year = floor(day_index/days_per_year); fix-up: while year_start(year+1) ≤ day_index: year++; while year_start(year) > day_index: year--
length = year_start(year+1) − year_start(year); doy = day_index − year_start(year)
months = min(cal.months, max(1, length))
month = min(months−1, doy·months div length), then fix-up so that floor(month·length/months) ≤ doy < floor((month+1)·length/months)
day_of_month = doy − floor(month·length/months)
hours = frac·24; hour = int; minute = int((hours−hour)·60); second = remainder·60
```
Integer divisions are floor divisions on non‑negative ints. "Hours" are 1/24 of the local day (whatever its SI length). Year 0, day 0 begins at local midnight at t=0. Earth: 400 years contain only 365/366-day years, mean = days_per_year ±0.01.

### 3.8 Moon phase / moons in sky

`moon_phase(i, t)`: `cosE = dot(sun, moon)/(|s||m|)` clamped; `illumination = (1 − cosE)/2`; `elongation = acos(cosE)`; `Δ = (λ_moon − λ_sun) mod 2π`; if `n_ecl − n < 0` → `Δ = (−Δ) mod 2π` (moon laps the star from the other side); `k = floor((Δ + π/8)/(π/4)) mod 8` → [New, WaxingCrescent, FirstQuarter, WaxingGibbous, Full, WaningGibbous, LastQuarter, WaningCrescent]; `fallen = falls_at_s.is_some() && t > falls_at_s`.
`moons_at(lat, lon, t)`: skip fallen moons; for others horizontal coords + phase, `is_up = alt > 0` (geometric, no refraction/size).

### 3.9 Tides (tides.py)

Equilibrium amplitude: `h_eq(q, R, d) = q (R/d)³ R` (rigid sphere, sub-body point). Earth: Moon 0.357 m, Sun 0.164 m.

Soft limiter: `soft(z, cap) = |z| ≤ 0.7cap ? z : sign(z)(0.7cap + 0.3cap·tanh((|z| − 0.7cap)/(0.3cap)))` — monotone, |·| < cap.

Basin resonator: `basin(ω, L, h, g, Q=4) = 1 / complex(1 − s², s/Q)` with `ω0 = π√(gh)/L`, `s = ω/ω0`; ω ≤ 0 → 1. (positive phase = lead).
Shelf step (long-wave transmission): `shelf(h_ocean, h_shelf) = 2/(1 + √min(1, h_shelf/h_ocean))`.

Bay (1‑D channel, linearly varying width b(x) and depth h(x) from mouth x=0 to head x=L, quadratic friction linearized à la Lorentz):
```
ODE: dZ/dx = −(r + iω)·Q/(g b h),  dQ/dx = −iω b Z
start at head: Z=1, Q=0; integrate to mouth with RK4, 48 steps, dx = −L/48
friction per node fric[0..=48] init 1e-6; step i (x = L(48−i)/48) uses r = (fric[48−i] + fric[48−i−1])/2
10 outer iterations:
    integrate, keep states; Z0 = Z(mouth); scale = mouth_amp/max(|Z0|, 1e-9)
    for each state i (node idx = 48−i, x = L·idx/48): u = |Q|·scale/(b h); r_new = 8/(3π)·Cd·u/h
    fric[idx] = 0.5 fric[idx] + 0.5 max(1e-6, r_new)
return 1/Z0          // complex head/mouth ratio (uses Z0 of the final iteration)
```
Checks: uniform frictionless channel → 1/cos(kL), quarter-wave resonance at `ω = π√(gh)/(2L)`; mean Fundy (270 km, 100 km, 75 m) at M2 with mouth amp 1.5 m → gain in (2.5, 8); Fundy‑shaped bay (300 km, 90→8 km, 110→22 m) gain = 2.4396 at mouth 1 m; larger forcing → lower gain.

Body tilt (`_body_tilt`), `fold(x) = min(|rem(x,2π)|, π − |rem(x,2π)|)`:
* star: `cos2 = cos²ε`, `top = fold(ε)`;
* Equator moon: `cos2 = cos²i`, `top = fold(i)`;
* Orbit moon (node circulates; inclination to equator wanders |ε−i|..ε+i): `cos2 = (cos i cos ε)² + ½(sin i sin ε)²`, `low = |ε − i|`, `high = min(ε+i, 2π − (ε+i))`, `top = (low ≤ π/2 ≤ high) ? π/2 : max(fold(low), fold(high))`.
* `cos2` clamped to [0,1]; returns `mean_sin2_dec = ½(1 − cos2)`, `max_dec = top`, `tilt = acos(√cos2)`.

Forcers: star `{q = M*/m, a, omega = |ω − sgn·n|, orbit_n = n, ecc = e, locked = star_locked && resonance == 1.0, falls_at None}`; each moon `{q, a_m, omega = |ω − spin_sgn·n_signed|, orbit_n = n_abs, ecc, locked = (moon_locked_index == index), falls_at_s}`; `h_mean = h_eq(q, R, a)`.

Site phase (smooth along-coast phase shift, seeded): `p_i = 2π·u(seed, "tide_phase", i)`, `φ_site = cosφ sin(λ + p1) + ½cos²φ sin(2λ + p2) + ½ sin(φ + p3)` (φ=lat, λ=lon in rad).

`coast_response(system, point)` (precompute once per site):
```
shelf = open_ocean ? 1 : shelf(h_ocean, h_shelf);  outer(w) = γ·shelf·basin(w, basin_width_km·1000, h_ocean, g)
w_f = locked ? max(omega, orbit_n) : omega
h_f = locked ? h_mean·min(1, 3e) : h_mean
mouth = max(1e-3, Σ_f 0.75·h_f·cos²φ·|outer(2 w_f)|)
per forcer: g1 = outer(w_f), g2 = outer(2w_f); if bay && !open_ocean: g1 *= bay(w_f, mouth), g2 *= bay(2w_f, mouth)
    gain_long = γ, gain_1 = |g1|, lag_1 = −arg(g1) + φ_site, gain_2 = |g2|, lag_2 = −arg(g2) + 2φ_site
cap = open_ocean ? 0.1·h_ocean : 0.5·min(h_ocean, h_shelf, bay.head_depth?)
L = ¼(3 sin²φ − 1), D = 1.5 sinφ cosφ, S = 0.75 cos²φ
mean_m = locked ? 0 : h_mean (1−e²)^−1.5 γ L (3·mean_sin2_dec − 1)
bound = Σ swing_bound(f)
swing_gain = bound > 0 ? soft(bound, cap)/bound : 1
```
`swing_bound(f)` (upper bound of |deviation from mean| contributed by one body):
```
h_near = h_mean/(1−e)³; two_dec = max_dec ≥ π/4 ? 1 : sin(2 max_dec)
locked: peak = γ|L| + g1|D|·two_dec + g2·S
        return (h_near − h_mean)·peak + h_near·peak·min(2, 4e)           // libration + distance; 0 at e=0
else:   mt = 3·mean_sin2_dec − 1
        long_swing = max(3 sin²(max_dec) − 1 − mt, mt + 1)
        h_orb = h_mean (1−e²)^−1.5
        long = γ|L|(h_near·long_swing + (h_near − h_orb)|mt|)
        return long + h_near (g1|D|·two_dec + g2·S)
```
Instantaneous evaluation `evaluate(t)`:
```
for f: if falls_at && t > falls_at → contribution 0 (moon gone)
  (r, sinδ, α) from body vector in equatorial frame; cosδ = √max(0, 1 − sin²δ); H = local_theta(lon, t) − α
  h = h_eq(q, R, r)
  z = h·[γ·L·(3sin²δ − 1) + g1·D·2sinδcosδ·cos(H − lag_1) + g2·S·cos²δ·cos(2H − lag_2)]
  if locked: z −= static(f)   where static = h_mean·[L·(−1)·γ + S·g2·cos(2H0 − lag_2)],
             H0 = theta0 + lon − (moon ? node0 + argp + M0 : 0)
  total += z; mean += mean_m
height_m(t) = clamp((total − mean)·swing_gain, −cap, cap)
```
`tide_at(t)`: height; `mean_level_m = soft(Σmean_m, 0.5·cap)`; unlimited values; `rate_m_per_h = (height(t+60) − height(t−60))/120·3600`; trend Rising/Falling/Slack (exactly 0); `limited = swing_gain < 1`; per-body contributions.

`tide_extrema(t0, t1)`: `period = min over unlocked forcers with omega>0 of 2π/(2·omega)`, else `year/2`; `step = period/16`; `count = ceil((t1−t0)/step)` (>200000 → Err); grid `t_i = t0 + (t1−t0)·i/count`; local max: `z_i ≥ z_{i−1} && z_i > z_{i+1}`; min symmetric. Refine on [t_{i−1}, t_{i+1}] by golden-section search (ratio (√5−1)/2, ≤28 iterations, stop when width < 1 s) on `sign·height`; emit midpoint.

`spring_neap(moon, t0, t1)`: `rate = n_ecl − n` (0 → empty); `elong(t) = λ_moon − λ_sun` (raw, not wrapped); `base = elong(0)`; k from `floor(min(t0·rate+base, t1·rate+base)/(π/2)) − 2` to `ceil(max(...)/(π/2)) + 2` (span > 200000 → Err); for each k: target = kπ/2, `t = (target − base)/rate`, 8 Newton steps `t −= remainder(elong(t) − target, 2π)/rate`; keep if t ∈ [t0, t1] and moon not fallen. kinds[k mod 4] = [(Spring, New), (Neap, first), (Spring, Full), (Neap, last)] where (first,last) = rate>0 ? (FirstQuarter, LastQuarter) : swapped. Sorted by t.

`tide_constituents(lat=0)` (equilibrium only): per forcer `amp = locked ? 0 : 0.75·h_mean·cos²φ·cos⁴(tilt/2)·(1 − 2.5e²)` (standard M2/S2 inclination and eccentricity factors), `period_h = 2π/(2·omega)/3600` or None.

`coarse_tide(coast)` (cheap, no time): per forcer `h = locked ? h_mean·min(1,3e) : h_mean`; `s2 = sin²(tilt)`; `rms_semi = √max(0, 1 − s2 + 0.375 s2²)`; `a1 = 0.75 h |sin2φ| |sin 2tilt| /√2 · gain_1`; `a2 = 0.75 h cos²φ · gain_2`; peak = a1+a2; typical = a1 + a2·rms_semi. top = largest peak (ties by index), rest = sum of others. `spring = 2 min(cap, gain(top+rest))`, `neap = 2 min(cap, gain·max(0, top−rest))`, `mean = 2 min(cap, gain·√Σtypical²)`, `cap_range = 2cap`.

`tidal_power_w`: `Σ_{unlocked} tidal_torque(k2_over_q (present), q·m, R, a)·omega` (Earth ≈ 3.6 TW; test window 2.5–4.5 TW).

---------------------------------------------------------------------------------------------------

## 4. Public API (Rust)

```rust
// construction
pub fn earth_spec() -> SystemSpec;                           // Sun/Earth/Moon reference (values in §6)
pub fn build_system(spec: &SystemSpec, seed: &Seed) -> Result<PlanetSystem, SpecError>;
pub fn system_to_json(&PlanetSystem) -> String;  pub fn system_from_json(&str) -> Result<PlanetSystem, _>; // version check
// clock
impl Clock { fn new(t_s: f64) -> Result<Self>; fn advance(&self, dt_s: f64) -> Result<Self>; }
// orbital helpers (pure, also used by cosmos/worldgen)
roche_limit_m, hill_radius_m, hill_stable_limit_m, sync_radius_m, dual_sync_radius_m,
migration_rate_m_s, migration_time_s, migrated_distance_m, tidal_torque, mean_motion
// sky
fn sun_at(&sys, lat_deg, lon_deg, t) -> Result<SunState>;
fn sun_events(&sys, lat, lon, t0, t1, altitude_deg: Option<f64>) -> Result<Vec<SunEvent>>;
fn sun_times(&sys, lat, lon, day_index: i64) -> Result<SunTimes>;
fn daily_insolation(&sys, lat, t, lon: Option<f64>) -> Result<f64>;
fn season_at(&sys, lat, t) -> Result<SeasonState>;
fn calendar_at(&sys, t, lon_deg) -> Result<CalendarDate>;
fn moon_phase(&sys, moon_index, t) -> Result<MoonPhase>;   // Err(UnknownMoon)
fn moons_at(&sys, lat, lon, t) -> Result<Vec<MoonInSky>>;
// tides
fn coast_response(&sys, &CoastPoint) -> Result<CoastResponse>;
fn height_m(&sys, &CoastResponse, t) -> f64;
fn tide_at(&sys, &CoastResponse, t) -> TideState;
fn tide_extrema(&sys, &CoastResponse, t0, t1) -> Result<Vec<TideExtremum>>;
fn spring_neap(&sys, moon_index, t0, t1) -> Result<Vec<SpringNeapEvent>>;
fn tide_constituents(&sys, lat_deg) -> Vec<Constituent>;
fn coarse_tide(&sys, &CoastResponse) -> CoarseTide;
fn tidal_power_w(&sys) -> f64;
// low level (needed by consumers such as lighting): basin_response, bay_response, equilibrium_height_m, soft_limit
```
Events: the Python module emits none (pure queries). See [NEW] event scheduler in §8.

Consumers in the Python engine (for orientation, not to port): `sim/physics_link/sky_light.py` (lux from sun altitude + moons, cloud factor, uses `sun_at`, `moons_at`, `build_system`), `sim/world/world_sky.py` (builds spec from cosmos planet card, t=0 = world start, world minutes → seconds), `physics_link/weather.py` (sun elevation), `physics/integration_check`.

---------------------------------------------------------------------------------------------------

## 5. Dependencies & cross-cutting needs

* **Upstream**: cosmos/worldgen (star & planet & moon parameters; this module accepts plain parameters, no dependency on generator code). World seed.
* **Downstream**: lighting/perception (sun altitude, light state, moon illumination & altitude), weather/climate (insolation, season, declination, day length), ecology/agriculture (season, daylight), coast/hydrology & navigation (tide height, extrema, ranges), NPC schedules (calendar, sunrise/sunset), economy (tidal power, fishing tides).
* **Time base**: single world time `t` in seconds from world start (= present epoch, age_s ago the system formed). Python uses f64 seconds. Calendar epoch: t=0 is local midnight at lon 0, year 0 day 0.
* **RNG**: only the hash-derived `u(seed, label...)` (SHA‑256). No streaming RNG. In Rust make this a named substream of the world seed: `rng::unit(world_seed, "clock_tides", label, args)`.
* **IDs**: moons keyed by input `index` (stable across drops); star = BodyRef::Star.
* **Ledger/event log**: nothing persisted; the system is fully reconstructible from (spec, seed). Store spec+seed in saves, not the derived system (or store both and verify version).
* Errors: all invalid inputs → typed error (Python ValueError with Russian message — drop messages, keep variants).

---------------------------------------------------------------------------------------------------

## 6. Invariants and test cases to port

Reference system: `build_system(earth_spec(), seed=1)`. earth_spec = star {1, 1, 1}; planet {mass 1, radius 1, a_au 1.00000102, e 0.0167, obliquity 23.44, rotation_h 23.9344696, age 4.54, perihelion 283°, lock false}; moon {q 0.0123, dist_r 60.34, e 0.0549, i 5.145°, density 3344}.

Golden values from the Python run (use as ≈ checks, 1e-9 relative unless stated):
| quantity | value |
|---|---|
| year | 365.25139 d (test: 365.256 ± 0.01) |
| solar day | 86399.99407 s (test ± 1 s); sidereal 86164.09056 s |
| synodic month | 29.4905 d (test 29.53 ± 0.08); months = 12; days_per_year 365.25141 |
| J2 | 1.08093e-3; Laplace radius 8.4077 R |
| moon a_m | 384426140.0 m, plane Orbit, status Stable, node period 18.6 ± 1 yr (node_rate −1.11109e-8 rad/s) |
| star lock time | 62.16 Gyr (not locked) |
| varpi (seed 1, given 283°) | 4.939281783 rad |
| Moon seeded angles (seed 1) | M0 1.61857814, node0 3.16126922, argp 3.32636848 |
| tidal power | 3.6093e12 W |
| coast (30°, 40°) | cap 25 m, mouth 0.87933 m, swing_bound 1.58268 m, gain 1.0, height(12345 s) 0.412796 m; coarse spring 2.3937, neap 1.0092, mean 1.7282 m |
| calendar_at(1e9) | year 31, month 8, day_of_month 8, doy 252, days_in_year 366, day_index 11574, 01:47:48.61 |
| sun_at(45°, 10°, 5e6) | alt −17.4689°, az 324.7839°, dec 19.8029°, astronomical twilight, flux 1329.73 W/m² |
| moon_phase(0, 5e6) | illum 0.53287, elong 93.769°, FirstQuarter, dist 400186.4 km |
| constituents | Moon h 0.35669, M2 amp 0.24320, 12.4212 h; Sun h 0.16385, S2 0.11287, 12.0000 h; (M+S)/(M−S) ≈ 2.7 ± 0.1 |
| sun_times(60°, 0, day 0) | daylight 12.438 h, Normal |

Behavioural tests (from test_clock_tides.py):
* Day length at June solstice day: lat 60° 18.87 ± 0.15 h, equator 12.12 ± 0.05 h; lat 75° PolarDay, −75° PolarNight.
* Insolation: annual mean at equator 417 ± 6 W/m²; north pole at solstice 523 ± 15; south pole 0.
* Spring–neap: mean spring spacing over 20000 d = 14.765 ± 0.03 d; events over 7300 d spaced 5–10 d, count 7300/7.3826 ± 2.
* High waters at (10°, 20°) over 60 d: mean spacing 12.42 ± 0.05 h. Open coast (30°,40°) 60 d range in (0.5, 5) m.
* Moon recession at present k2/Q=0.024: 3.8 ± 0.5 cm/yr.
* Roche (Earth, ρ 3344) 18.4 ± 0.3 Mm; Hill radius 1.47 ± 0.05 Gm; geosync 42.16 ± 0.05 Mm; dual-sync radius Earth–Moon in (500, 620) Mm.
* Mercury (0.0553 M⊕, 0.383 R⊕, 0.3871 AU, e 0.2056, rot 1407.6 h, lock auto) → locked, resonance 1.5, year 87.97 d, solar day 175.94 ± 0.2 d. With obliquity 170° and lock forced → obliquity 0, solar/year = 2.
* Pluto–Charon (0.00218, 0.1868, 39.48 AU, e 0.2488, obl 57°, rot 153.3 h, k2q 0.003; moon q 0.1218 at 19596 km, ρ 1700) → 1 moon, moon_locked_index 0, period 6.387 ± 0.15 d (got 6.3895 d, a 16.47 R, Synchronous), moon tide swing < 1 m.
* Phobos on Mars (0.1074, 0.532, 1.524 AU, e 0.0934, 25.19°, 24.623 h, k2q = k2q_long = 0.0009; q 1.66e-8 at 9376 km, e 0.015, i 1.1°, ρ 1876) → Decaying, lifetime 0.02–0.12 Gyr; after 3×falls_at: fallen, absent from moons_at, no spring_neap events, tide contribution exactly 0.
* M-dwarf locked planet (0.3 M☉, L 0.012, a 0.1 AU, e 0, obl 20°, age 5): locked, no solar day, obliquity 0, tide swing < 1e-6 m, sun_times state PermanentDay at lon 0 and PermanentNight at lon 180. With L=0.01, lock forced: insolation at (0,0) = 1361.2 ± 0.5, at lon 180 = 0; insolation without lon → Err.
* Venus-like (obl 177°, rot 5832.5 h, a 0.723) solar day = 1/(1/P_rot + 1/P_orb) ± 0.01 d; slow-rotator insolation averaged over 7 samples/solar day at lat 0 ≈ flux/π ± 0.02.
* Near-synchronous eccentric rotator (a 0.1 AU, e 0.3, perihelion 0, rot = 1.0005·year): exactly 20 sun events in 10 years at lon 90.
* Heavy close moons ((0.03,5R),(0.0136,5R),(0.1,3.5R),(0.03,12R) at 24 h): either migrated beyond 20 R or mutually locked; never empty both lists.
* 400 random 1–3 moon systems with Fundy bay: coarse spring range ≤ 2·cap and < 22 m (legacy formula gave >100 m).
* Close M-dwarf, no lock (a 0.04, rot 20 h): flag LockExpectedButDisabled; coast with shelf 40 m |h| ≤ 20 m; open ocean ≤ 400 m.
* Moon at 0.995·a_sync without lock is not Synchronous. Moon q 0.03 at 12 R, e 0.05 → mutual lock, e→0, moon tide swing < 0.01 m.
* Mutual instability: (0.005, 70R) + (0.001, 70.5R) → only the 0.005 survives; dropped reason MutualInstability. Dust (1e-12) does not tighten the gap: (0.0123,60R), (1e-4,110R), (1e-12,20R) all survive.
* Range monotone as a flat moon (q 0.1, rot 5 h, age 0, obl 0) approaches 40→4 R; final 2-day swing > 49 m; saturated tide still has > 15 extrema in 2 d and swing ≤ 2cap. Depth cap uses shallowest depth: ocean 100 m, shelf 5000 m → cap 50 m.
* swing_bound holds: 120 random systems × 40 times, |unlimited_swing| ≤ bound·(1+1e-9)+1e-9.
* coarse/detailed (30-day swing) ratio in (0.5, 2) for obliquity ∈ {0, 23.44, 60, 90, 120, 170, 177.4, 180}. Retrograde spin (177.4°) keeps M2 amp > 0.2.
* Mirror geometries: moon incl 170° with obl 0 ≡ moon incl 0 with obl 170° → both TidalDecay at 30/40/50 R.
* Slow rotator (5832 h) reaches dual sync: dist 20/30/45 R → 16.63/28.11/43.84 R ± 0.02, Synchronous, locked. Age 0.01 Gyr at 45 R → Migrated, 43.84 < dist < 45, not locked.
* Retrograde Hill limit: q 1e-6 at 0.7 r_H: kept if incl 170°, dropped if 10°.
* Determinism: same seed → identical JSON; different seed → different; moon input order irrelevant (also for equal-mass/equal-distance twins); query order irrelevant; JSON roundtrip gives bit-identical heights; tuple seed (1,2) ≡ list [1,2]; NaN seed → Err; time skip O(1) exact.
* Calendar: 1000 consecutive days strictly continuous (day_index +1, doy +1 within year, months non-decreasing, doy resets to 0). Seasons at solstice+5 d: 45° Summer, −45° Winter. New moon illum < 0.01, full > 0.99. Retrograde moon (175°): "waxing*" names ⇔ illumination increasing; FirstQuarter neap ⇔ illumination growing after.
* Validation: rotation_h 0.5 at Earth mass → breakup Err; star 20 M☉ R 30 R☉ at 0.005 AU e 0.9 → Err; rotation 1.9 h → NearBreakupRotation flag; a_au −1, e 2, moons=3, NaN rotation, moon without distance → Err; lock ∈ {1, 1.0, 0, "true", None} → Err; non-finite t/intervals → Err.

---------------------------------------------------------------------------------------------------

## 7. Known bugs / weak spots in the Python version

All 62 tests pass; issues are latent:
1. **Banker's rounding** in `_spin_orbit_ratio` and in `months = round(year/synodic)` — Rust must use ties-to-even or results diverge at exact .5.
2. **Seed hashing is tied to Python `str()`/`json.dumps` formatting** of floats (moon defaults hash `q` and `a_m` in metres; `dist_r·R_EARTH` floating noise changes the hash). A port reproduces it only with a Python-repr float formatter. Resolution: define a canonical byte encoding (f64::to_bits big-endian) for Rust; keep an optional `python_compat` hasher only if bit-identical cross-checking is needed.
3. **Moons are frozen**: a_m never changes with t; a decaying moon vanishes abruptly at `falls_at_s` (tides jump, phases stop). Outward migration is applied only at build. Fine on human timescales; wrong for deep-time worlds. → [NEW] secular a(t) (§8).
4. **f64 seconds time base**: at t ~ 3e16 s (1 Gyr) ulp ≈ 4 s; `fmod(ω t, 2π)` loses sub-second phase much earlier (~1e13 s ⇒ ms). → integer ticks (§8).
5. `horizon_deg` uses mean distance a, not r(t) (angular size constant) — negligible except very eccentric orbits.
6. Synodic month for Earth is 29.49 d (real 29.53): pure two-body Kepler; no solar perturbation on lunar mean motion. Acceptable; document.
7. `tide_at.rate` from a clamped height: rate = 0 ("slack") while saturated at the cap.
8. Calendar months are equal integer splits of the year; `synodic` only chooses the *count* — months do not track moon phases (no lunisolar option). Weeks absent.
9. `sun_events`/`tide_extrema` hard cap 200000 steps (Earth sun_events ≈ 5.7 yr per call) → Err instead of chunking.
10. `season_at` ignores eccentricity (quarters of longitude) and returns the same mapping for a star-locked planet (obliquity 0 → None anyway).
11. Mutual-lock moon keeps its `lifetime_gyr` field even though it is locked (harmless, misleading).
12. `moons_at.is_up` uses alt > 0 with no refraction/semi-diameter, while the sun uses horizon_deg — inconsistent.
13. Moon has no radius/albedo in the system (see envlink note: consumers derive radius from mass and density 3344 kg/m³, NASA Moon Fact Sheet / GRAIL Wieczorek et al. 2013). → add to Moon struct.
14. Dicts with optional fields (`falls_at_s` via `.get`) and `index = -1` for the star → use enums.

---------------------------------------------------------------------------------------------------

## 8. Improvements for the Rust design

* Module layout: `clock_tides::{consts, seed, spec, orbit (kepler), fate (orbits.py), system (build), sky, calendar, tides::{forcing, ocean (basin/shelf/bay), coast, extrema}}`. `PlanetSystem` immutable, `Arc`-shared; `CoastResponse` cached per coast cell by the world.
* Strong types: `Radians`, `Seconds`, `Meters` newtypes (or uom); enums replace strings; `Result<_, ClockTidesError>` with variants per validation rule; drop Russian labels.
* Spec builder with `Default` that mirrors Python defaults; `earth_spec()` const.
* [NEW] **Time base**: `SimTime(i64)` in milliseconds (or seconds + f64 fraction) from world start; angular phases computed as `(n * (t_int mod P_int))` with period-reduced integer arithmetic to keep precision over Gyr. Provide `fn to_f64_s()` for the closed forms.
* [NEW] **Event scheduler** `SkyTideScheduler`: given a time window per world tick, emits ordered events `Sunrise/Sunset/TwilightChange{lat,lon}`, `HighWater/LowWater{coast}`, `Spring/Neap{moon}`, `MoonPhaseChange`, `MoonFell{index}`, `SeasonChange`, `DayRollover/MonthRollover/YearRollover`; internally chunks windows to avoid the 200000-step cap and caches the next event per subscriber. NPC schedules subscribe instead of polling.
* [NEW] **Secular moon evolution** a(t) = migrated_distance(a0, t) (outward) or (a0^6.5 − B t)^(2/13) (inward), with n(t) updated by integrating phase analytically (∫n dt closed form for a^6.5 linear in t); decaying moon falls when a reaches Roche → emit `MoonFell`; optionally spawns a [NEW] ring/debris flag.
* [NEW] **Moon radius & albedo** in Moon (radius from mass & density, default albedo 0.12) and an apparent-magnitude helper for lighting.
* [NEW] **Eclipses**: solar/lunar eclipse detection from moon/sun vectors and angular radii (need moon radius); event type `Eclipse{kind, magnitude}`.
* [NEW] **Calendar variants**: `CalendarKind::{SolarUniform (current), Lunisolar{intercalate by synodic}, Lunar}` and optional week length; named months via an external locale table (engine stays numeric). Local time zones = longitude bands.
* [NEW] **Tidal currents**: expose bay flux Q(x,t) → mean velocity at the mouth for navigation/fishing; `tide_rate` analytic derivative instead of ±60 s finite difference.
* [NEW] **Storm-surge hook**: `height_with_surge(t, surge_m)` lets weather add wind/pressure set-up before the cap is applied (inverse barometer ≈ 1 cm/hPa).
* [NEW] Unified horizon test for moons (refraction + semidiameter) consistent with the sun.
* Performance: tide queries are O(#bodies) trig; batch evaluation over many coast cells with SIMD; extrema search with Brent instead of golden-section.
* Determinism: no global state; all randomness through `seed::unit`; property tests (proptest) for invariants in §6 (swing bound, order independence, calendar continuity).

---------------------------------------------------------------------------------------------------

## Dropped
* Russian labels (`light_ru`, `season_ru`, `phase_ru`, `kind_ru`, `state_ru`, `MONTH_PHASES[*][1]`, `SEASONS[*][1]`, `LIGHT` dict) — prose-only output.
* Russian ValueError message texts — replaced by typed error variants.
* `__pycache__` artefacts.
