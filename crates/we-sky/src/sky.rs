//! Sun and moon positions, light state, events, daylight, insolation, seasons, phases and eclipses
//! (p3 3.5-3.8; eclipses and the unified moon horizon are p3 8 [NEW]).
//!
//! Time `t` is seconds since the world epoch (`TimeBase::sky_t`). Everything is closed form in t.

use crate::astro::{self, angle_mod, clamp1, kepler, pymod, remainder};
use crate::calendar::calendar_day;
use crate::consts::MAX_TOTAL_SCAN_STEPS;
use crate::error::{fin, invalid, within, SkyError, SkyResult};
use crate::light::makes_day;
use crate::system::{Moon, PlanetSystem};
use serde::{Deserialize, Serialize};
use we_core::math::{self, PI, TAU};

/// A body position: Cartesian (m), distance and in-plane longitude (rad).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BodyVec {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub r: f64,
    pub lon: f64,
}

impl BodyVec {
    pub fn xyz(&self) -> [f64; 3] {
        [self.x, self.y, self.z]
    }
}

/// Altitude, azimuth (0 = N, 90 = E), declination and hour angle, degrees.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Horizontal {
    pub altitude_deg: f64,
    pub azimuth_deg: f64,
    pub declination_deg: f64,
    pub hour_angle_deg: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightState {
    Day,
    CivilTwilight,
    NauticalTwilight,
    AstronomicalTwilight,
    Night,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SunState {
    pub altitude_deg: f64,
    pub azimuth_deg: f64,
    pub declination_deg: f64,
    pub hour_angle_deg: f64,
    pub light: LightState,
    pub is_day: bool,
    /// Top-of-atmosphere normal flux, W/m^2.
    pub flux_w_m2: f64,
    /// max(0, flux sin alt).
    pub surface_flux_w_m2: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SunEventKind {
    Rise,
    Set,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SunEvent {
    pub t_s: f64,
    pub kind: SunEventKind,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayState {
    Normal,
    PermanentDay,
    PermanentNight,
    LongDay,
    LongNight,
    PolarDay,
    PolarNight,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SunTimes {
    pub day_index: i64,
    pub start_s: f64,
    pub end_s: f64,
    pub sunrise_s: Option<f64>,
    pub sunset_s: Option<f64>,
    pub daylight_s: f64,
    pub daylight_h: f64,
    pub state: DayState,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Season {
    Spring,
    Summer,
    Autumn,
    Winter,
    None,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeasonState {
    pub season: Season,
    pub solar_longitude_deg: f64,
    pub year_fraction_of_seasons: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoonPhaseName {
    New,
    WaxingCrescent,
    FirstQuarter,
    WaxingGibbous,
    Full,
    WaningGibbous,
    LastQuarter,
    WaningCrescent,
}

const PHASE_NAMES: [MoonPhaseName; 8] = [
    MoonPhaseName::New,
    MoonPhaseName::WaxingCrescent,
    MoonPhaseName::FirstQuarter,
    MoonPhaseName::WaxingGibbous,
    MoonPhaseName::Full,
    MoonPhaseName::WaningGibbous,
    MoonPhaseName::LastQuarter,
    MoonPhaseName::WaningCrescent,
];

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoonPhase {
    pub moon_index: usize,
    /// Illuminated share of the disk, 0..1.
    pub illumination: f64,
    pub elongation_deg: f64,
    pub phase_angle_deg: f64,
    pub phase: MoonPhaseName,
    pub distance_km: f64,
    pub fallen: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoonInSky {
    pub phase: MoonPhase,
    pub altitude_deg: f64,
    pub azimuth_deg: f64,
    pub declination_deg: f64,
    /// Geometric: alt > 0 (p3 3.8).
    pub is_up: bool,
    /// [NEW] (p3 8): apparent, alt > -(refraction + semidiameter), consistent with the sun.
    pub is_up_apparent: bool,
    /// Angular semidiameter, degrees.
    pub semidiameter_deg: f64,
}

// ------------------------------------------------------------------------------------------ positions

/// What the planet circles, seen from it, planet-orbit plane (p3 3.5): the star, or the middle between two near ones. Years, seasons
/// and phases go by it, light, tides and eclipses by [`suns`]. M0 = -varpi: mean longitude 0 at t = 0.
pub fn sun_vector(sys: &PlanetSystem, t: f64) -> BodyVec {
    let o = &sys.orbit;
    o.star_at(o.m0 + angle_mod(o.n, t))
}

/// \[NEW\] One sun of the sky: where it stands seen from the planet, its size and its light.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Sun {
    pub at: BodyVec,
    pub radius_m: f64,
    pub luminosity_w: f64,
}

impl Sun {
    /// Top-of-atmosphere normal flux at the planet, W/m^2.
    pub fn flux_w_m2(&self) -> f64 {
        self.luminosity_w / (4.0 * PI * self.at.r * self.at.r)
    }
}

/// \[NEW\] The suns of the sky: the first star and, in a pair, the second.
pub fn suns(sys: &PlanetSystem, t: f64) -> (Sun, Option<Sun>) {
    let middle = sun_vector(sys, t);
    let first = Sun { at: middle, radius_m: sys.star.radius_m, luminosity_w: sys.star.luminosity_w };
    let Some(c) = &sys.companion else { return (first, None) };
    let [one, two] = c.stars(middle.xyz(), c.m0 + angle_mod(c.n, t)).map(|v| BodyVec {
        x: v[0],
        y: v[1],
        z: v[2],
        r: astro::norm(v),
        lon: math::atan2(v[1], v[0]),
    });
    let first = Sun { at: one, luminosity_w: c.first_luminosity_w, ..first };
    (first, Some(Sun { at: two, radius_m: c.radius_m, luminosity_w: c.luminosity_w }))
}

/// Moon position, planet-orbit plane (p3 3.5). Node drift rotates the plane while the mean longitude
/// still advances at n. With secular moons [NEW] a and the phase follow the closed-form a(t).
pub fn moon_vector(sys: &PlanetSystem, moon: &Moon, t: f64) -> BodyVec {
    let m = moon.m0 + sys.moon_mean_advance(moon, t);
    let (nu, ra) = kepler(m, moon.eccentricity);
    let r = sys.moon_a_at(moon, t) * ra;
    let drift = angle_mod(moon.node_rate, t);
    let om = moon.node0 + drift;
    let u = nu + moon.argp - drift;
    let [x, mut y, mut z] = astro::on_orbit(r, u, om, moon.inclination_rad);
    if moon.eps_ref != 0.0 {
        let (se, ce) = (math::sin(moon.eps_ref), math::cos(moon.eps_ref));
        let (y2, z2) = (y * ce + z * se, -y * se + z * ce);
        y = y2;
        z = z2;
    }
    BodyVec { x, y, z, r, lon: math::atan2(y, x) }
}

/// Planet-orbit plane -> planet equator frame (rotation by the obliquity).
pub fn to_equator(sys: &PlanetSystem, v: [f64; 3]) -> [f64; 3] {
    let e = sys.planet.obliquity_rad;
    let (s, c) = (math::sin(e), math::cos(e));
    [v[0], v[1] * c - v[2] * s, v[1] * s + v[2] * c]
}

/// Local sidereal angle: theta0 + fmod(omega t, 2 pi) + lon (radians).
pub fn local_theta(sys: &PlanetSystem, lon_rad: f64, t: f64) -> f64 {
    sys.spin.theta0 + angle_mod(sys.spin.omega, t) + lon_rad
}

/// Horizontal coordinates of a body vector (planet-orbit frame) at (lat, lon) in radians.
pub fn horizontal(sys: &PlanetSystem, v: [f64; 3], lat_rad: f64, lon_rad: f64, t: f64) -> Horizontal {
    let q = to_equator(sys, v);
    let r = astro::norm(q).max(1e-300);
    let dec = math::asin(clamp1(q[2] / r));
    let h = local_theta(sys, lon_rad, t) - math::atan2(q[1], q[0]);
    let (sp, cp) = (math::sin(lat_rad), math::cos(lat_rad));
    let (sd, cd) = (math::sin(dec), math::cos(dec));
    let alt = math::asin(clamp1(sp * sd + cp * cd * math::cos(h)));
    let az = pymod(math::atan2(-cd * math::sin(h), sd * cp - cd * math::cos(h) * sp), TAU);
    let mut hour = remainder(h, TAU);
    if hour <= -PI {
        hour += TAU;
    }
    Horizontal {
        altitude_deg: math::to_deg(alt),
        azimuth_deg: math::to_deg(az),
        declination_deg: math::to_deg(dec),
        hour_angle_deg: math::to_deg(hour),
    }
}

/// Altitude of the sun's upper limb at the horizon with refraction: -(asin(R*/a) + refraction), degrees.
pub fn horizon_deg(sys: &PlanetSystem) -> f64 {
    horizon_of(sys, sys.star.radius_m, sys.orbit.a_m)
}

/// The same of a star of this size at this mean distance.
fn horizon_of(sys: &PlanetSystem, radius_m: f64, distance_m: f64) -> f64 {
    -(math::to_deg(math::asin((radius_m / distance_m).min(1.0))) + sys.planet.refraction_deg)
}

/// \[NEW\] The same of the second star; that of the first when there is none.
fn second_horizon_deg(sys: &PlanetSystem) -> f64 {
    sys.companion.as_ref().map_or_else(
        || horizon_deg(sys),
        |c| horizon_of(sys, c.radius_m, if c.near { sys.orbit.a_m } else { c.a_m }),
    )
}

/// Validated (lat, lon) in radians: |lat| <= 90, |lon| <= 360.
pub fn check_lat_lon(lat_deg: f64, lon_deg: f64) -> SkyResult<(f64, f64)> {
    let lat = within(lat_deg, -90.0, 90.0, "lat_deg")?;
    let lon = within(lon_deg, -360.0, 360.0, "lon_deg")?;
    Ok((math::to_rad(lat), math::to_rad(lon)))
}

/// How far the suns stand above their levels, degrees: the higher counts. A second star too faint to make day does not.
fn suns_over(sys: &PlanetSystem, lat: f64, lon: f64, t: f64, level: (f64, f64)) -> f64 {
    let (first, second) = suns(sys, t);
    let alt = |s: &Sun| horizontal(sys, s.at.xyz(), lat, lon, t).altitude_deg;
    let up = alt(&first) - level.0;
    match second.filter(|s| makes_day(s.flux_w_m2())) {
        Some(s) => up.max(alt(&s) - level.1),
        None => up,
    }
}

/// \[NEW\] Altitude of the higher of the suns that make day, degrees.
pub fn day_altitude_deg(sys: &PlanetSystem, lat_deg: f64, lon_deg: f64, t: f64) -> SkyResult<f64> {
    let (lat, lon) = check_lat_lon(lat_deg, lon_deg)?;
    Ok(suns_over(sys, lat, lon, fin(t, "t")?, (0.0, 0.0)))
}

/// Light state by sun altitude (p3 3.6).
pub fn light_state(sys: &PlanetSystem, altitude_deg: f64) -> LightState {
    light_over(altitude_deg, horizon_deg(sys))
}

fn light_over(altitude_deg: f64, horizon_deg: f64) -> LightState {
    if altitude_deg >= horizon_deg {
        LightState::Day
    } else if altitude_deg >= -6.0 {
        LightState::CivilTwilight
    } else if altitude_deg >= -12.0 {
        LightState::NauticalTwilight
    } else if altitude_deg >= -18.0 {
        LightState::AstronomicalTwilight
    } else {
        LightState::Night
    }
}

/// The sun at a place and time (p3 3.6): the first star of a pair.
pub fn sun_at(sys: &PlanetSystem, lat_deg: f64, lon_deg: f64, t: f64) -> SkyResult<SunState> {
    Ok(suns_at(sys, lat_deg, lon_deg, t)?.0)
}

/// \[NEW\] Every sun at a place and time, each with its own light: the first star and, in a pair, the second.
pub fn suns_at(sys: &PlanetSystem, lat_deg: f64, lon_deg: f64, t: f64) -> SkyResult<(SunState, Option<SunState>)> {
    let (lat, lon) = check_lat_lon(lat_deg, lon_deg)?;
    let t = fin(t, "t")?;
    let state = |sun: Sun, horizon: f64| {
        let h = horizontal(sys, sun.at.xyz(), lat, lon, t);
        let light = light_over(h.altitude_deg, horizon);
        let flux = sun.flux_w_m2();
        SunState {
            altitude_deg: h.altitude_deg,
            azimuth_deg: h.azimuth_deg,
            declination_deg: h.declination_deg,
            hour_angle_deg: h.hour_angle_deg,
            light,
            is_day: light == LightState::Day && makes_day(flux),
            flux_w_m2: flux,
            surface_flux_w_m2: (flux * math::sin(math::to_rad(h.altitude_deg))).max(0.0),
        }
    };
    let (first, second) = suns(sys, t);
    let one = state(first, horizon_deg(sys));
    // The first star is the sun of its planet however faint.
    let one = SunState { is_day: one.light == LightState::Day, ..one };
    Ok((one, second.map(|s| state(s, second_horizon_deg(sys)))))
}

fn check_interval(t0: f64, t1: f64) -> SkyResult<()> {
    fin(t0, "t0")?;
    fin(t1, "t1")?;
    if t1 <= t0 {
        return Err(invalid("t1", "must be after t0"));
    }
    Ok(())
}

/// Largest |t| (s) of a sun scan: 2^52, about 143 million years. Up to here neighbouring f64 times are at
/// most 0.5 s apart, so a bracket wider than 0.5 s always has a time strictly inside it and the bisection
/// of `sun_events` ends; further out its midpoint can round back to an end of the bracket for ever.
const MAX_SUN_SCAN_T_S: f64 = 4_503_599_627_370_496.0;

/// Every crossing of `altitude_deg` (default: the horizon) in [t0, t1], to about a second (p3 3.6). In a pair day begins with the
/// first of the suns that make day and ends with the last.
/// The 200 000-step cap of the source is lifted (p3 7.9): the scan is one loop with no per-step buffer.
/// A window of more than `MAX_TOTAL_SCAN_STEPS` steps is refused, and so is one that reaches past
/// `MAX_SUN_SCAN_T_S`, where f64 seconds no longer resolve a crossing.
pub fn sun_events(
    sys: &PlanetSystem,
    lat_deg: f64,
    lon_deg: f64,
    t0: f64,
    t1: f64,
    altitude_deg: Option<f64>,
) -> SkyResult<Vec<SunEvent>> {
    let (lat, lon) = check_lat_lon(lat_deg, lon_deg)?;
    check_interval(t0, t1)?;
    let level = match altitude_deg {
        Some(a) => (fin(a, "altitude_deg")?, a),
        None => (horizon_deg(sys), second_horizon_deg(sys)),
    };
    crossings(sys, t0, t1, |t| suns_over(sys, lat, lon, t, level))
}

/// \[NEW\] Rises and sets of the second star alone, however faint, in [t0, t1]; none when the planet has one sun.
pub fn second_sun_events(sys: &PlanetSystem, lat_deg: f64, lon_deg: f64, t0: f64, t1: f64) -> SkyResult<Vec<SunEvent>> {
    let (lat, lon) = check_lat_lon(lat_deg, lon_deg)?;
    check_interval(t0, t1)?;
    if sys.companion.is_none() {
        return Ok(Vec::new());
    }
    let level = second_horizon_deg(sys);
    crossings(sys, t0, t1, |t| {
        suns(sys, t).1.map_or(-90.0, |s| horizontal(sys, s.at.xyz(), lat, lon, t).altitude_deg - level)
    })
}

/// Every change of sign of `f` in [t0, t1], to about a second.
fn crossings(sys: &PlanetSystem, t0: f64, t1: f64, f: impl Fn(f64) -> f64) -> SkyResult<Vec<SunEvent>> {
    let year = sys.orbit.period_s;
    let solar = sys.spin.solar_day_s.unwrap_or(year);
    let mut step = solar.min(year) / 96.0;
    if solar > year / 4.0 {
        step *= math::powf(1.0 - sys.orbit.e, 1.5);
    }
    if let Some(c) = &sys.companion {
        step = step.min(c.period_s * math::powf(1.0 - c.e, 1.5) / 96.0);
    }
    // The scan grid is the global lattice k step (not anchored at t0), so a crossing is always bracketed
    // and bisected the same way whatever window contains it: splitting a window gives exactly the
    // concatenation of the parts (events.rs). Only crossings with t0 <= t <= t1 are kept.
    let k0 = (t0 / step).floor();
    let k1 = (t1 / step).ceil().max(k0 + 1.0);
    let count = k1 - k0;
    if !count.is_finite() || count > MAX_TOTAL_SCAN_STEPS as f64 {
        return Err(SkyError::ScanTooLong { steps: if count.is_finite() { count as u64 } else { u64::MAX } });
    }
    if (k0 * step).abs().max((k1 * step).abs()) > MAX_SUN_SCAN_T_S {
        return Err(invalid("t1", "window too far from the epoch to resolve a sun crossing"));
    }
    let count = count as u64;
    let mut events = Vec::new();
    let mut a = k0 * step;
    let mut fa = f(a);
    for i in 1..=count {
        let b = (k0 + i as f64) * step;
        let fb = f(b);
        if (fa < 0.0) != (fb < 0.0) {
            let (mut lo, mut hi, mut flo) = (a, b, fa);
            while hi - lo > 0.5 {
                let mid = 0.5 * (lo + hi);
                let fm = f(mid);
                if (fm < 0.0) == (flo < 0.0) {
                    lo = mid;
                    flo = fm;
                } else {
                    hi = mid;
                }
            }
            let t = 0.5 * (lo + hi);
            if t0 <= t && t <= t1 {
                events.push(SunEvent { t_s: t, kind: if fa < 0.0 { SunEventKind::Rise } else { SunEventKind::Set } });
            }
        }
        a = b;
        fa = fb;
    }
    Ok(events)
}

/// Start of calendar day `day_index` at a longitude: d day_s - lon/360 solar_day (negated for omega_solar < 0).
/// The shift is one solar cycle (day_s / solar_cycles), so packed days still start at local solar
/// midnight; the longitude is wrapped to [-180, 180) (see `Calendar::lon_shift_s`).
pub fn day_start_s(sys: &PlanetSystem, lon_deg: f64, day_index: i64) -> f64 {
    let cd = calendar_day(sys);
    let sign = if sys.spin.omega_solar < 0.0 { -1.0 } else { 1.0 };
    let shift = crate::calendar::lon_shift(sign, lon_deg, cd.day_s / f64::from(cd.solar_cycles.max(1)));
    day_index as f64 * cd.day_s - shift
}

/// Sunrise, sunset and daylight within one calendar day (p3 3.6).
pub fn sun_times(sys: &PlanetSystem, lat_deg: f64, lon_deg: f64, day_index: i64) -> SkyResult<SunTimes> {
    let (lat, lon) = check_lat_lon(lat_deg, lon_deg)?;
    let cd = calendar_day(sys);
    let start = day_start_s(sys, lon_deg, day_index);
    let end = start + cd.day_s;
    let level = (horizon_deg(sys), second_horizon_deg(sys));
    let events = sun_events(sys, lat_deg, lon_deg, start, end, None)?;
    let mut up = suns_over(sys, lat, lon, start, level) >= 0.0;
    let mut light = 0.0;
    let mut cursor = start;
    for e in &events {
        if up {
            light += e.t_s - cursor;
        }
        up = e.kind == SunEventKind::Rise;
        cursor = e.t_s;
    }
    if up {
        light += end - cursor;
    }
    let rise = events.iter().find(|e| e.kind == SunEventKind::Rise).map(|e| e.t_s);
    let sets = events.iter().find(|e| e.kind == SunEventKind::Set).map(|e| e.t_s);
    let state = if !events.is_empty() {
        DayState::Normal
    } else {
        let lit = light > 0.0;
        match (sys.spin.solar_day_s.is_none(), cd.conventional, lit) {
            (true, _, true) => DayState::PermanentDay,
            (true, _, false) => DayState::PermanentNight,
            (false, true, true) => DayState::LongDay,
            (false, true, false) => DayState::LongNight,
            (false, false, true) => DayState::PolarDay,
            (false, false, false) => DayState::PolarNight,
        }
    };
    Ok(SunTimes {
        day_index,
        start_s: start,
        end_s: end,
        sunrise_s: rise,
        sunset_s: sets,
        daylight_s: light,
        daylight_h: light / 3600.0,
        state,
    })
}

/// Daily-mean top-of-atmosphere insolation, W/m^2 (p3 3.6). Locked and slow rotators need `lon_deg`.
pub fn daily_insolation(sys: &PlanetSystem, lat_deg: f64, t: f64, lon_deg: Option<f64>) -> SkyResult<f64> {
    let (lat, _) = check_lat_lon(lat_deg, lon_deg.unwrap_or(0.0))?;
    let t = fin(t, "t")?;
    let year = sys.orbit.period_s;
    let on_ground = |lon: f64, t: f64| -> SkyResult<f64> {
        let (first, second) = suns_at(sys, lat_deg, lon, t)?;
        Ok(first.surface_flux_w_m2 + second.map_or(0.0, |s| s.surface_flux_w_m2))
    };
    match sys.spin.solar_day_s {
        None => on_ground(lon_deg.ok_or(SkyError::LongitudeRequired)?, t),
        Some(solar) if solar > year / 4.0 => {
            let lon = lon_deg.ok_or(SkyError::LongitudeRequired)?;
            let window = if solar <= 8.0 * year { solar } else { year };
            let count = 192;
            let mut acc = Vec::with_capacity(count);
            for i in 0..count {
                let ti = t + (i as f64 + 0.5) / count as f64 * window - 0.5 * window;
                acc.push(on_ground(lon, ti)?);
            }
            Ok(we_core::math::sum_neumaier(acc) / count as f64)
        }
        Some(_) => {
            let day = |s: &Sun| {
                let q = to_equator(sys, s.at.xyz());
                let dec = math::asin(clamp1(q[2] / s.at.r));
                astro::daily_insolation_toa(s.flux_w_m2(), lat, dec)
            };
            let (first, second) = suns(sys, t);
            Ok(day(&first) + second.map_or(0.0, |s| day(&s)))
        }
    }
}

/// Astronomical season: quarters of solar longitude, swapped in the south; None when the obliquity is
/// within 3 degrees of 0 or 180 (p3 3.6).
pub fn season_at(sys: &PlanetSystem, lat_deg: f64, t: f64) -> SkyResult<SeasonState> {
    within(lat_deg, -90.0, 90.0, "lat_deg")?;
    let t = fin(t, "t")?;
    let eps = sys.planet.obliquity_rad;
    let lam = pymod(sun_vector(sys, t).lon, TAU);
    let frac = lam / TAU;
    let season = if eps.min(PI - eps) < math::to_rad(3.0) {
        Season::None
    } else {
        let mut k = ((lam / (PI / 2.0)).floor() as i64).rem_euclid(4);
        if lat_deg < 0.0 {
            k = (k + 2) % 4;
        }
        [Season::Spring, Season::Summer, Season::Autumn, Season::Winter][k as usize]
    };
    Ok(SeasonState { season, solar_longitude_deg: math::to_deg(lam), year_fraction_of_seasons: frac })
}

/// Phase of one moon (p3 3.8). Err(UnknownMoon) for a dropped or unknown index.
pub fn moon_phase(sys: &PlanetSystem, moon_index: usize, t: f64) -> SkyResult<MoonPhase> {
    let t = fin(t, "t")?;
    let moon = sys.moon(moon_index)?;
    Ok(moon_phase_of(sys, moon, t))
}

fn moon_phase_of(sys: &PlanetSystem, moon: &Moon, t: f64) -> MoonPhase {
    let s = sun_vector(sys, t);
    let m = moon_vector(sys, moon, t);
    let (illumination, elong) = moon_lit(&suns(sys, t).0, &m);
    let mut d = pymod(m.lon - s.lon, TAU);
    if moon.n_ecl - sys.orbit.n < 0.0 {
        d = pymod(-d, TAU);
    }
    let k = (((d + PI / 8.0) / (PI / 4.0)).floor() as i64).rem_euclid(8) as usize;
    MoonPhase {
        moon_index: moon.index,
        illumination,
        elongation_deg: math::to_deg(elong),
        phase_angle_deg: math::to_deg(pymod(d, TAU)),
        phase: PHASE_NAMES[k],
        distance_km: m.r / 1000.0,
        fallen: sys.moon_fallen(moon, t),
    }
}

/// Lit share of the disk of a moon under one sun, and its elongation from that sun, rad.
pub fn moon_lit(sun: &Sun, moon: &BodyVec) -> (f64, f64) {
    let cos_e = clamp1(astro::dot(sun.at.xyz(), moon.xyz()) / (sun.at.r * moon.r));
    ((1.0 - cos_e) / 2.0, math::acos(cos_e))
}

/// Moons in the sky at a place (p3 3.8): fallen moons are skipped.
pub fn moons_at(sys: &PlanetSystem, lat_deg: f64, lon_deg: f64, t: f64) -> SkyResult<Vec<MoonInSky>> {
    let (lat, lon) = check_lat_lon(lat_deg, lon_deg)?;
    let t = fin(t, "t")?;
    let mut out = Vec::new();
    for moon in &sys.moons {
        if sys.moon_fallen(moon, t) {
            continue;
        }
        let v = moon_vector(sys, moon, t);
        let h = horizontal(sys, v.xyz(), lat, lon, t);
        let semi = math::to_deg(math::asin((moon.radius_m / v.r).min(1.0)));
        out.push(MoonInSky {
            phase: moon_phase_of(sys, moon, t),
            altitude_deg: h.altitude_deg,
            azimuth_deg: h.azimuth_deg,
            declination_deg: h.declination_deg,
            is_up: h.altitude_deg > 0.0,
            is_up_apparent: h.altitude_deg > -(sys.planet.refraction_deg + semi),
            semidiameter_deg: semi,
        });
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------ eclipses [NEW]

/// Area share of a disk of radius `r1` covered by a disk of radius `r2` whose centre is `d` away.
pub fn disk_overlap_share(r1: f64, r2: f64, d: f64) -> f64 {
    if r1 <= 0.0 {
        return 0.0;
    }
    let r2 = r2.max(0.0);
    if d >= r1 + r2 {
        return 0.0;
    }
    if d <= (r1 - r2).abs() {
        let small = r1.min(r2);
        return (small * small / (r1 * r1)).min(1.0);
    }
    let a1 = r1 * r1 * math::acos(clamp1((d * d + r1 * r1 - r2 * r2) / (2.0 * d * r1)));
    let a2 = r2 * r2 * math::acos(clamp1((d * d + r2 * r2 - r1 * r1) / (2.0 * d * r2)));
    let k = 0.5 * math::sqrt(((-d + r1 + r2) * (d + r1 - r2) * (d - r1 + r2) * (d + r1 + r2)).max(0.0));
    ((a1 + a2 - k) / (PI * r1 * r1)).clamp(0.0, 1.0)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EclipseKind {
    SolarPartial,
    SolarAnnular,
    SolarTotal,
    LunarPenumbral,
    LunarPartial,
    LunarTotal,
}

/// Eclipses seen from one place at one instant. [NEW] (p3 8).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct LocalEclipse {
    /// Share of the star's disk hidden by moons and by the other star of a pair (0..1, summed and capped).
    pub sun_obscured: f64,
    /// Per moon: (index, share of the star's disk it hides).
    pub solar: Vec<(usize, f64)>,
    /// Per moon: (index, brightness factor 0..1 from the planet's shadow).
    pub lunar: Vec<(usize, f64)>,
}

/// Brightness left on a moon in totality (deep red Moon, about magnitude +1 vs -12.7). [unverified]
pub const TOTAL_LUNAR_ECLIPSE_FACTOR: f64 = 5e-4;
/// Brightness lost across the penumbra (mean of a linear limb ramp). [unverified]
pub const PENUMBRA_DIMMING: f64 = 0.5;

fn shadow_radii(sys: &PlanetSystem, rs: f64, sun_r: f64, moon_r: f64) -> (f64, f64) {
    let rp = sys.planet.radius_m;
    let umbra = rp - moon_r * (rs - rp) / sun_r;
    let penumbra = rp + moon_r * (rs + rp) / sun_r;
    (umbra, penumbra)
}

/// Brightness factor of a moon in the planet's shadow (1 = no eclipse) for the light of one sun.
fn lunar_shadow_factor(sys: &PlanetSystem, sun: &Sun, moon: &Moon, t: f64) -> f64 {
    let s = &sun.at;
    let m = moon_vector(sys, moon, t);
    let anti = astro::scale(s.xyz(), -1.0 / s.r);
    let along = astro::dot(m.xyz(), anti);
    if along <= 0.0 {
        return 1.0;
    }
    let perp = astro::norm(astro::cross(m.xyz(), anti));
    let (umbra, penumbra) = shadow_radii(sys, sun.radius_m, s.r, along);
    let rm = moon.radius_m.max(1.0);
    let a_u = disk_overlap_share(rm, umbra.max(0.0), perp);
    let a_p = disk_overlap_share(rm, penumbra, perp);
    (1.0 - (1.0 - TOTAL_LUNAR_ECLIPSE_FACTOR) * a_u - PENUMBRA_DIMMING * (a_p - a_u).max(0.0)).clamp(0.0, 1.0)
}

/// Eclipse state at (lat, lon, t): topocentric solar obscuration and lunar shadow factors, for the light of the first star.
pub fn eclipse_at(sys: &PlanetSystem, lat_deg: f64, lon_deg: f64, t: f64) -> SkyResult<LocalEclipse> {
    let (first, second) = suns(sys, fin(t, "t")?);
    eclipse_of(sys, &first, second.as_ref(), lat_deg, lon_deg, t)
}

/// \[NEW\] The same for the light of `sun`, which the `other` star of a pair hides as well when it stands before it.
pub fn eclipse_of(
    sys: &PlanetSystem,
    sun: &Sun,
    other: Option<&Sun>,
    lat_deg: f64,
    lon_deg: f64,
    t: f64,
) -> SkyResult<LocalEclipse> {
    let (lat, lon) = check_lat_lon(lat_deg, lon_deg)?;
    let t = fin(t, "t")?;
    let rp = sys.planet.radius_m;
    // Observer in the planet-orbit frame: equatorial position rotated back by the obliquity.
    let th = local_theta(sys, lon, t);
    let obs_eq = [rp * math::cos(lat) * math::cos(th), rp * math::cos(lat) * math::sin(th), rp * math::sin(lat)];
    let e = sys.planet.obliquity_rad;
    let (se, ce) = (math::sin(e), math::cos(e));
    let obs = [obs_eq[0], obs_eq[1] * ce + obs_eq[2] * se, -obs_eq[1] * se + obs_eq[2] * ce];
    let s_top = astro::sub(sun.at.xyz(), obs);
    let ds = astro::norm(s_top);
    let rho_s = math::asin((sun.radius_m / ds).min(1.0));
    let mut out = LocalEclipse::default();
    let mut total = 0.0;
    // How much of the sun a body before it hides.
    let hides = |at: &BodyVec, radius_m: f64| {
        let top = astro::sub(at.xyz(), obs);
        let d = astro::norm(top);
        if d < ds {
            let rho = math::asin((radius_m / d).min(1.0));
            disk_overlap_share(rho_s, rho, astro::angle_between(s_top, top))
        } else {
            0.0
        }
    };
    if let Some(o) = other {
        total += hides(&o.at, o.radius_m);
    }
    for moon in &sys.moons {
        if sys.moon_fallen(moon, t) {
            continue;
        }
        let share = hides(&moon_vector(sys, moon, t), moon.radius_m);
        if share > 0.0 {
            out.solar.push((moon.index, share));
            total += share;
        }
        let f = lunar_shadow_factor(sys, sun, moon, t);
        if f < 1.0 {
            out.lunar.push((moon.index, f));
        }
    }
    out.sun_obscured = total.min(1.0);
    Ok(out)
}

/// One eclipse somewhere on the planet. [NEW]
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EclipseEvent {
    pub t_s: f64,
    pub moon_index: usize,
    pub kind: EclipseKind,
    /// Solar: (r_planet + r_penumbra - miss)/r_planet share; lunar: umbral magnitude (>= 1 total).
    pub magnitude: f64,
    /// \[NEW\] It is the second sun of a pair whose light is lost; the first still shines on the moon and on the planet.
    #[serde(default)]
    pub second: bool,
}

/// Perpendicular miss distance of a moon from the axis between a sun at `s` and the planet (m) and along-axis distance.
fn axis_miss(sys: &PlanetSystem, s: BodyVec, moon: &Moon, t: f64, solar: bool) -> (f64, f64, f64) {
    let m = moon_vector(sys, moon, t);
    let dir = astro::scale(s.xyz(), if solar { 1.0 / s.r } else { -1.0 / s.r });
    let along = astro::dot(m.xyz(), dir);
    (astro::norm(astro::cross(m.xyz(), dir)), along, s.r)
}

/// Indices k of the syzygies (mean elongation `base + rate t` = k pi, even = new moon) that cover [t0, t1].
fn syzygy_indices(base: f64, rate: f64, t0: f64, t1: f64) -> SkyResult<core::ops::RangeInclusive<i64>> {
    let (a, b) = (t0 * rate + base, t1 * rate + base);
    crate::tides::lattice_indices(a.min(b), a.max(b), PI, 1.0, MAX_TOTAL_SCAN_STEPS)
}

/// Every eclipse in [t0, t1] (global, as seen from anywhere on the planet). Syzygies come from the mean
/// lunation; the minimum of the miss distance is refined by Brent's method ([NEW], p3 8; was golden
/// section). Of a pair each sun that makes day has eclipses of its own. A window of more than `MAX_TOTAL_SCAN_STEPS` syzygies of one moon, or too far from the
/// epoch, is refused.
pub fn eclipses_between(sys: &PlanetSystem, t0: f64, t1: f64) -> SkyResult<Vec<EclipseEvent>> {
    check_interval(t0, t1)?;
    let mut out = Vec::new();
    let rp = sys.planet.radius_m;
    let sun = |second: bool, t: f64| match suns(sys, t) {
        (_, Some(two)) if second => two,
        (one, _) => one,
    };
    let two = suns(sys, t0).1.is_some_and(|s| makes_day(s.flux_w_m2()));
    // How fast each sun goes round the sky on the mean: a star that stands outside goes its own way.
    let round = |second: bool| match &sys.companion {
        Some(c) if second && !c.near => c.n * if math::cos(c.tilt_rad) < 0.0 { -1.0 } else { 1.0 },
        _ => sys.orbit.n,
    };
    let passes = sys.moons.iter().flat_map(|m| [(m, false), (m, true)]);
    for (moon, second) in passes.filter(|x| two || !x.1) {
        let rate = moon.n_ecl - round(second);
        if rate == 0.0 {
            continue;
        }
        let syn = TAU / rate.abs();
        let elong = |t: f64| moon_vector(sys, moon, t).lon - sun(second, t).at.lon;
        let base = elong(0.0);
        // A sun of a pair runs ahead of its mean way and falls behind it.
        let pad = if sys.companion.is_some() { syn / 2.0 } else { 0.0 };
        for k in syzygy_indices(base, rate, t0 - pad, t1 + pad)? {
            let target = k as f64 * PI;
            let mut t = (target - base) / rate;
            for _ in 0..8 {
                t -= remainder(elong(t) - target, TAU) / rate;
            }
            let solar = k.rem_euclid(2) == 0;
            let w = syn / 20.0;
            let tm = crate::optim::brent_min(|x| axis_miss(sys, sun(second, x).at, moon, x, solar).0, t - w, t + w, 0.01, 200).x;
            if tm < t0 || tm > t1 || sys.moon_fallen(moon, tm) {
                continue;
            }
            let Sun { at, radius_m: rs, .. } = sun(second, tm);
            let (miss, along, sun_r) = axis_miss(sys, at, moon, tm, solar);
            if along <= 0.0 {
                continue;
            }
            let rm = moon.radius_m;
            if solar {
                let pen = rm + along * (rs + rm) / sun_r;
                let umb = rm - along * (rs - rm) / sun_r;
                if miss < rp + pen {
                    let kind = if miss < rp {
                        if umb > 0.0 { EclipseKind::SolarTotal } else { EclipseKind::SolarAnnular }
                    } else {
                        EclipseKind::SolarPartial
                    };
                    out.push(EclipseEvent { t_s: tm, moon_index: moon.index, kind, magnitude: (rp + pen - miss) / rp, second });
                }
            } else {
                let (umbra, penumbra) = shadow_radii(sys, rs, sun_r, along);
                if miss < penumbra + rm {
                    let mag = (umbra + rm - miss) / (2.0 * rm);
                    let kind = if miss < umbra - rm {
                        EclipseKind::LunarTotal
                    } else if miss < umbra + rm {
                        EclipseKind::LunarPartial
                    } else {
                        EclipseKind::LunarPenumbral
                    };
                    out.push(EclipseEvent { t_s: tm, moon_index: moon.index, kind, magnitude: mag, second });
                }
            }
        }
    }
    out.sort_by(|a, b| a.t_s.total_cmp(&b.t_s).then(a.moon_index.cmp(&b.moon_index)).then(a.second.cmp(&b.second)));
    out.dedup_by(|a, b| a.moon_index == b.moon_index && a.second == b.second && a.kind == b.kind && (a.t_s - b.t_s).abs() < 3600.0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::{build_system, earth_spec};
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    #[test]
    fn a_runaway_eclipse_window_is_refused_not_overflowed() {
        let sys = build_system(&earth_spec(), Stream::root(WorldSeed(1))).unwrap();
        for (t0, t1) in [(0.0, 1e300), (-1e300, 0.0)] {
            assert_eq!(eclipses_between(&sys, t0, t1), Err(SkyError::ScanTooLong { steps: u64::MAX }), "[{t0}, {t1}]");
        }
        // Only thousands of steps long, but the indices (about 7.8e18) are past 2^53: they still fit in i64,
        // yet neighbouring ones are no longer distinct in f64.
        let far = eclipses_between(&sys, 1e25, 1.000_000_000_000_001e25);
        assert!(matches!(far, Err(SkyError::Invalid(_))), "{far:?}");
    }

    /// The 200 000-step cap of the source (about 8 000 years of half lunations) does not apply to
    /// eclipses either (p3 7.9, p3 8). Checked on the scan range, since refining that many syzygies takes
    /// seconds.
    #[test]
    fn an_eclipse_scan_is_bounded_by_the_total_step_bound_only() {
        let sys = build_system(&earth_spec(), Stream::root(WorldSeed(1))).unwrap();
        let rate = sys.moons[0].n_ecl - sys.orbit.n;
        for rate in [rate, -rate] {
            let ks = syzygy_indices(0.3, rate, 0.0, 10_000.0 * sys.orbit.period_s).unwrap();
            let steps = ks.end() - ks.start();
            assert!((240_000..260_000).contains(&steps), "{steps}");
        }
        let long = eclipses_between(&sys, 0.0, 1e14);
        assert!(matches!(long, Err(SkyError::ScanTooLong { steps }) if steps > MAX_TOTAL_SCAN_STEPS && steps < u64::MAX), "{long:?}");
    }

    #[test]
    fn a_sun_scan_too_far_from_the_epoch_is_refused_not_endless() {
        let sys = build_system(&earth_spec(), Stream::root(WorldSeed(1))).unwrap();
        // One day, but f64 times are 1 s apart here: a 0.5 s bisection would never end.
        for t0 in [5e15, -5e15] {
            let r = sun_events(&sys, 45.0, 10.0, t0, t0 + 86_400.0, None);
            assert!(matches!(r, Err(SkyError::Invalid(_))), "{t0}: {r:?}");
        }
        // Just inside the bound (times 0.5 s apart) the scan ends and finds the rises and sets of two days.
        for t0 in [4.5e15, -4.5e15] {
            let ev = sun_events(&sys, 45.0, 10.0, t0, t0 + 2.0 * 86_400.0, None).unwrap();
            assert!((3..=5).contains(&ev.len()), "{t0}: {ev:?}");
            assert!(ev.windows(2).all(|w| w[0].t_s < w[1].t_s && w[0].kind != w[1].kind), "{t0}: {ev:?}");
        }
    }
}
