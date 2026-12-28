//! Sky, light and weather glue (w1 3.27): sun elevation and day phase per site from the planet
//! model, outdoor light under cloud and fog, and the outdoor body environment for the daily tick.
//! Time convention: the sky system is queried with seconds since the world epoch
//! (`Epoch::seconds`, exact differences, w1 3.1).
use crate::oracles::{RoomAir, WeatherSample, WorldOracles, HPA_PER_BAR};
use crate::state::{SiteState, WorldState};
use serde::{Deserialize, Serialize};
use we_contracts::body::BodyEnv;
use we_contracts::env::{PlacePhysics, SWIM_DEPTH_FRAC};
use we_contracts::scales::{Footing, Light, Surface};
use we_core::id::{PlaceId, SiteId};
use we_core::time::{Instant, LocalDay, Span};
use we_environ::cell::CellClimate;
use we_environ::ground::{ground_at, FootingReason, GroundCell, GroundCtx};
use we_environ::snow::SnowState;
use we_environ::weather::MOIST_H;
use we_hazards::local::step_snow;
use we_sky::weather::extras::SNOW_KIND_SHARE;

/// Civil twilight limit, degrees (a convention of light, the same for every planet).
pub const TWILIGHT_ELEV_DEG: f64 = -6.0;

/// Phase of the day at a point.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayPhase {
    Day,
    Twilight,
    Night,
}

/// Day phase from the sun's elevation and the horizon of the planet: the elevation at which the upper limb of
/// its sun rises (`horizon_deg`), degrees.
pub fn phase_of(elev_deg: f64, horizon_deg: f64) -> DayPhase {
    if elev_deg >= horizon_deg {
        DayPhase::Day
    } else if elev_deg >= TWILIGHT_ELEV_DEG {
        DayPhase::Twilight
    } else {
        DayPhase::Night
    }
}

/// \[NEW\] Elevation of the sun at its rise and set, degrees: the disc of the star seen from the planet and the
/// refraction of its air (s10 4.7). None without a planet model.
pub fn horizon_deg(or: &WorldOracles) -> Option<f64> {
    or.model
        .as_ref()
        .map(|m| we_sky::sky::horizon_deg(&m.sky))
        .filter(|h| h.is_finite())
}

/// Sun elevation in degrees at a point and instant; None without a planet model (never a default sky).
pub fn sun_elevation(
    st: &WorldState,
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    at: Instant,
) -> Option<f64> {
    let m = or.model.as_ref()?;
    we_sky::sky::sun_at(&m.sky, lat, lon, st.epoch.seconds(at))
        .ok()
        .map(|s| s.altitude_deg)
}

/// Day phase at a site; None when the sky is unknown.
pub fn day_phase(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Option<DayPhase> {
    let s = st.sites.get(site)?;
    Some(phase_of(
        sun_elevation(st, or, s.lat, s.lon, at)?,
        horizon_deg(or)?,
    ))
}

/// Outdoor lux at a site (`lux_under` in the weather of `at`).
pub fn lux_at(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<f64> {
    let s = st.sites.get(site)?;
    let w = or.weather.as_ref().and_then(|wx| wx.at(s.lat, s.lon, at));
    lux_under(st, or, s.lat, s.lon, at, w.as_ref())
}

/// Daylight factor of a room with windows (\[NEW\] \[unverified\]: 2 % is the usual "adequately
/// daylit" average daylight factor of building guidance, e.g. BS 8206-2).
pub const DF_WINDOW: f64 = 0.02;
/// Daylight factor of an inner room lit only through doors and gaps (\[NEW\] \[unverified\]).
pub const DF_INNER: f64 = 0.002;

/// Daylight factor of a place by its light class; None outdoors (the full sky).
pub fn daylight_factor(light: Light) -> Option<f64> {
    match light {
        Light::Outdoor => None,
        Light::Window => Some(DF_WINDOW),
        Light::Indoor => Some(DF_INNER),
    }
}

/// \[NEW\] The daylight at a place of a site, lx: the outdoor light times the daylight factor of the light class of the
/// place, outdoors times the share of the sky under a canopy (no share = open sky). A place these roads know no
/// graph for has the outdoor light. None = the outdoor light is unknown.
pub fn lux_in(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    place: Option<PlaceId>,
    at: Instant,
) -> Option<f64> {
    let lux = lux_at(st, or, site, at)?;
    let spot = place.and_then(|h| or.place_graph(site)?.place(h).ok());
    Some(
        lux * spot.map_or(1.0, |p| {
            daylight_factor(p.light).unwrap_or_else(|| p.sky_light.unwrap_or(1.0))
        }),
    )
}

/// \[NEW\] Does it thunder in the hour of `at` at a site: the hourly row a scene reads too. None = no hourly weather.
pub fn thunder_at(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<bool> {
    let s = st.sites.get(site)?;
    let clock = s.clock(st.epoch);
    let start = clock.day_start(clock.local(at).day);
    let hour = u32::try_from(at.since(start).as_minutes_floor() / 60).ok()?;
    let rows = or
        .weather
        .as_ref()?
        .hazard_hours(s.lat, s.lon, start, hour + 1)?;
    rows.get(hour as usize).map(|r| r.thunder)
}

/// Outdoor horizontal light at a point in the weather `w` of that hour (None = unknown), lux: the sky
/// of the planet, that is sun, moons and stars with eclipses and the star's own flux, under the cloud and
/// the fog of the hour (w1 3.27 `lux_fn_of`); without a planet model the decided constant light of the
/// world (`WorldOracles::bare_lux`). None if the sky, the weather or that value is unknown. The one rule
/// for every reader (scenes, roads, wild patches, `GodView::sky_at`), so a scene and a road of the same
/// minute lie in the same light.
pub fn lux_under(
    st: &WorldState,
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    at: Instant,
    w: Option<&WeatherSample>,
) -> Option<f64> {
    let Some(m) = or.model.as_ref() else {
        return or.bare_lux.filter(|l| l.is_finite() && *l >= 0.0);
    };
    let w = w?;
    we_sky::light::illuminance_lux(&m.sky, lat, lon, st.epoch.seconds(at), w.cloud, w.fog).ok()
}

/// \[NEW\] Terrain slope at a point, degrees 0..=90: the planet's own gradient over 1 km, the source and
/// scale of the we-cosmos surface sample. None without a planet model or where the gradient has no
/// value (an unknown slope is never level ground).
pub fn slope_deg(or: &WorldOracles, lat: f64, lon: f64) -> Option<f64> {
    let g = or.model.as_ref()?.planet.gradient(lat, lon, 1.0).ok()?;
    g.slope_deg
        .is_finite()
        .then(|| g.slope_deg.clamp(0.0, 90.0))
}

/// \[NEW\] Rain and snow of a sample, mm/h water equivalent: the one split for every reader of a
/// `WeatherSample`. A `snow_mm_h` above 0 is the sample's own split. 0 means that it gives none (the
/// planet's weather always has a snow part at or below 0 C, so only constant and older saved samples
/// come without): then all of it is snow at or below 0 C and rain otherwise. Precipitation that is
/// not a finite number counts as none, and an air temperature that is not one is no frost.
pub fn rain_and_snow(w: &WeatherSample) -> (f64, f64) {
    let p = if w.precip_mm_h.is_finite() {
        w.precip_mm_h.max(0.0)
    } else {
        0.0
    };
    if w.snow_mm_h > 0.0 {
        let snow = w.snow_mm_h.min(p);
        (p - snow, snow)
    } else if w.air_c.is_finite() && w.air_c <= 0.0 {
        (0.0, p)
    } else {
        (p, 0.0)
    }
}

/// \[NEW\] Rain of a sample that wets the ground, mm/h. The planet's split of rain and snow is a logistic of
/// the wet bulb that reaches neither 0 nor 1, so every snowfall has a trace of rain: from the snow share
/// at which the weather engine calls the hour snow (`precip_kind`) on, the rain in it wets nothing. s09 3.16
/// counts any rain as wet (deviation: DECISIONS.md 57); the trace of snow in a rain is the other end of the
/// same rule (`HazardHour::to_environ`).
pub fn wetting_rain(w: &WeatherSample) -> f64 {
    let (rain, snow) = rain_and_snow(w);
    if snow >= SNOW_KIND_SHARE * (rain + snow) {
        0.0
    } else {
        rain
    }
}

/// \[NEW\] What the snowpack of a site and the weather of the last `MOIST_H` hours tell about its open earth.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct OutsideGround {
    /// Snow, ice or mud that lies there; None = none of them is known to. Never `Dry`: `mud_unknown` and
    /// `snow_unknown` tell whether the ground is undecided or nothing speaks against bare earth.
    pub surface: Option<Surface>,
    /// Footing of that ground on the level (s09 3.16 `ground_at`); an unknown surface counts as dry
    /// earth here. The slope is the reader's to add (`we_environ::ground::slope_slips`).
    pub footing: Footing,
    /// Snow that lies, mm water equivalent. Where the snowpack is not wholly known (`snowpack_mm`) it is
    /// the least there is: the snow of the window or of the days the site was stepped.
    pub snow_we_mm: f64,
    /// Rain fell on the earth and `env.mud_rain_mm` has no value, so whether it is mud is undecided
    /// (s01 3.9: never mud then, and a gap). The user of the ground records `MUD_GAP`.
    pub mud_unknown: bool,
    /// The snowpack of the site is not wholly known, the surface is None and the window holds a sign that snow
    /// may lie: frost (older snow would not have melted), snow that a thaw reached, or an hour without a
    /// temperature. The trace of snow the weather engine's split leaves in every rain is no sign. The
    /// user of the ground records `SNOW_GAP`.
    pub snow_unknown: bool,
}

/// Gap code of `OutsideGround::mud_unknown`: the unset owner value (s01 3.9).
pub const MUD_GAP: &str = "env.mud_rain_mm";
/// Gap code of `OutsideGround::snow_unknown`: the snowpack of the site (s09 3.16) is not known
/// (`snowpack_mm`: not stepped up to now, or older snow may lie), and the weather window does not decide it.
pub const SNOW_GAP: &str = "env.snow_cover";

/// \[NEW\] The open ground of a site (s09 3.16 `ground_at` on earth): its snowpack and the `MOIST_H` hours
/// that end with the hour of `at`. None when the weather of that hour is unknown.
pub fn outside_ground(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Option<OutsideGround> {
    let s = st.sites.get(site)?;
    let wx = or.weather.as_ref()?.as_ref();
    let now = wx.at(s.lat, s.lon, at)?;
    Some(ground_over(st, s, wx, at, &now, or.cfg.mud_rain_mm))
}

/// Snow on the ground of a site at `at`: mm water equivalent, and whether that is all of it. It is the
/// snowpack the hazard stepper of the site left (`HazardState::swe_mm`), carried by the stepper's own
/// balance (`step_snow`) over the hourly rows since. The stepper has done yesterday or, for a turn that
/// comes before the daily tick of its midnight (`daily::advance_timed`), the day before: yesterday is then
/// stepped here as the tick is about to do it. The hour of `at` has begun and is always in. While snow older than the first stepped day may still lie
/// (`HazardState::snow_unseen_mm` is not 0), the value is the least there is. None = unknown: the
/// stepper is further behind (a young or bare world, a site not simulated), or the hours cannot be read.
fn snowpack_mm(
    st: &WorldState,
    s: &SiteState,
    wx: &dyn crate::oracles::WeatherOracle,
    at: Instant,
) -> Option<(f64, bool)> {
    let clock = s.clock(st.epoch);
    let today = clock.local(at).day;
    let state = &s.hazards.state;
    let last = state.day?;
    // The stepper left no snowpack at a site without its facts.
    s.hazard_site.as_ref()?;
    let mut snow = SnowState {
        swe_mm: state.swe_mm,
        melted: state.snow_melted,
    };
    let mut unseen_mm = state.snow_unseen_mm;
    let mut carry = |from: Instant, to: Instant| -> Option<()> {
        for row in &crate::oracles::hours_between(wx, s.lat, s.lon, from, to)?.rows {
            step_snow(&mut snow, &mut unseen_mm, row);
        }
        Some(())
    };
    let midnight = clock.day_start(today);
    match today.0.checked_sub(last)? {
        1 => {}
        2 => carry(clock.day_start(LocalDay(last + 1)), midnight)?,
        _ => return None,
    }
    // The hour of `at` has begun, so it counts.
    carry(midnight, at.saturating_add(Span::ms(1)))?;
    Some((snow.swe_mm, unseen_mm.is_some_and(|mm| mm <= 0.0)))
}

/// `outside_ground` with the sample `now` of `at` already read. The snow of the window counts as lying
/// while no hour since its fall was above freezing; a thaw or an hour without a sample leaves its
/// remainder to the snowpack, or unknown without one.
fn ground_over(
    st: &WorldState,
    s: &SiteState,
    wx: &dyn crate::oracles::WeatherOracle,
    at: Instant,
    now: &WeatherSample,
    mud_rain_mm: Option<f64>,
) -> OutsideGround {
    let (lat, lon) = (s.lat, s.lon);
    let mut cell = CellClimate::default();
    let mut snow_sign = false;
    for back in (0..MOIST_H as i64).rev() {
        let hour = if back == 0 {
            Some(*now)
        } else {
            wx.at(lat, lon, at.saturating_add(Span::minutes(-60 * back)))
        };
        let Some(w) = hour else {
            cell.snow.swe_mm = 0.0;
            snow_sign = true;
            continue;
        };
        let (rain, snow) = rain_and_snow(&w);
        // Without this rule every snowfall in frost would be ice.
        cell.rain.push(wetting_rain(&w));
        // Without a temperature a thaw is not ruled out.
        let warm = w.air_c.is_finite() && w.air_c > 0.0;
        let frost = w.air_c.is_finite() && !warm;
        cell.snow.swe_mm = if frost { cell.snow.swe_mm + snow } else { 0.0 };
        // At the rain end of the split the trace of snow is no snowfall (`wetting_rain` for the other end).
        snow_sign |= !warm || snow > (1.0 - SNOW_KIND_SHARE) * (rain + snow);
    }
    // A wholly known snowpack decides what the window leaves open; one that may lie on older snow only
    // shows the least there is. New snow of the current hour may not be in it yet, so the snow the
    // window shows stays.
    if let Some((swe_mm, whole)) = snowpack_mm(st, s, wx, at) {
        cell.snow.swe_mm = cell.snow.swe_mm.max(swe_mm);
        snow_sign &= !whole;
    }
    // The dry land of a whole site, which has no place: flood water stands at places (`outside_body_env_at`).
    // The body height only grades the depth of water.
    let ctx = GroundCtx {
        water_depth_m: 0.0,
        height_m: 0.0,
        swim_frac: SWIM_DEPTH_FRAC,
        air_c: Some(now.air_c).filter(|t| t.is_finite()),
        indoors: false,
        mud_rain_mm,
    };
    let g = ground_at(&GroundCell::default(), &cell, &ctx);
    let surface = (g.at.surface != Surface::Dry).then_some(g.at.surface);
    OutsideGround {
        surface,
        footing: g.at.footing,
        snow_we_mm: g.at.snow_we_mm,
        mud_unknown: g.reasons.contains(&FootingReason::MudUnknown),
        snow_unknown: surface.is_none() && snow_sign,
    }
}

/// Body environment outdoors from a weather sample and the light, the slope and the ground surface
/// at the point, and the gravity and air of the place (None = unknown). It is dry land: the flood water of a
/// place comes with `outside_body_env_at`.
pub fn body_env(
    w: &WeatherSample,
    place: Option<PlacePhysics>,
    lux: Option<f64>,
    slope_deg: Option<f64>,
    surface: Option<Surface>,
) -> BodyEnv {
    BodyEnv {
        air_c: Some(w.air_c),
        rh: Some(w.rh.clamp(0.0, 1.0)),
        wind_m_s: Some(w.wind_m_s.max(0.0)),
        depth_m: Some(0.0),
        lux,
        slope_deg,
        surface,
        ..place_env(place)
    }
}

/// \[NEW\] An environment that knows only the gravity, the air pressure and the oxygen of its place. None = all unknown:
/// the body then reports the gaps.
pub(crate) fn place_env(place: Option<PlacePhysics>) -> BodyEnv {
    BodyEnv {
        gravity_ms2: place.map(|p| p.gravity_ms2),
        pressure_hpa: place.map(|p| p.pressure_bar * HPA_PER_BAR),
        o2_hpa: place.map(|p| p.o2_bar * HPA_PER_BAR),
        ..BodyEnv::default()
    }
}

/// The outside weather sample at a site alone, for callers that need no light and no ground
/// (`outside_body_env` also samples the terrain, the sun, the hours before and the snowpack).
pub fn outside_weather(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Option<WeatherSample> {
    let s = st.sites.get(site)?;
    or.weather.as_ref()?.at(s.lat, s.lon, at)
}

/// The body environment one outside weather sample of a site makes (w1 3.15 step 2, 3.27 `outside_env`) on
/// the known terrain slope, and the ground in it. None when the weather is unknown.
fn outside_env_on(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    slope_deg: Option<f64>,
) -> Option<(BodyEnv, OutsideGround)> {
    let s = st.sites.get(site)?;
    let wx = or.weather.as_ref()?.as_ref();
    let w = wx.at(s.lat, s.lon, at)?;
    let lux = lux_under(st, or, s.lat, s.lon, at, Some(&w));
    let ground = ground_over(st, s, wx, at, &w, or.cfg.mud_rain_mm);
    Some((
        body_env(
            &w,
            or.place(st, s.lat, s.lon, at),
            lux,
            slope_deg,
            ground.surface,
        ),
        ground,
    ))
}

/// \[NEW\] Terrain slope at a site (`slope_deg`). It never changes, so a caller may keep it.
pub(crate) fn site_slope(st: &WorldState, or: &WorldOracles, site: SiteId) -> Option<f64> {
    st.sites.get(site).and_then(|s| slope_deg(or, s.lat, s.lon))
}

/// \[NEW\] The outside body environment of a site. Without weather only the terrain slope and the constant
/// light, gravity and air of a bare world are known: the one fallback for everybody who walks there (roads and scenes).
/// An undecided ground is only a surface None here: who spends minutes or strength on it records its gaps
/// (`outside_body_env_ground`, `WorldOracles::road_ground_gaps` for a road).
pub fn outside_body_env(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> BodyEnv {
    outside_body_env_ground(st, or, site, at).0
}

/// \[NEW\] `outside_body_env` at one open place of the site: with the flood water standing there.
pub fn outside_body_env_at(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    place: PlaceId,
    at: Instant,
) -> BodyEnv {
    crate::flood::wet_env(
        outside_body_env(st, or, site, at),
        crate::flood::at(st, site, place, at),
    )
}

/// \[NEW\] `outside_body_env` with the open ground it was read from (`outside_ground`), in one reading of
/// the weather; None without weather.
pub fn outside_body_env_ground(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> (BodyEnv, Option<OutsideGround>) {
    outside_body_env_on(st, or, site, at, site_slope(st, or, site))
}

/// `outside_body_env_ground` on the known terrain slope of the site.
pub(crate) fn outside_body_env_on(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    slope_deg: Option<f64>,
) -> (BodyEnv, Option<OutsideGround>) {
    match outside_env_on(st, or, site, at, slope_deg) {
        Some((env, ground)) => (env, Some(ground)),
        None => {
            let place = st
                .sites
                .get(site)
                .and_then(|s| or.place(st, s.lat, s.lon, at));
            (
                BodyEnv {
                    lux: lux_at(st, or, site, at),
                    slope_deg,
                    ..place_env(place)
                },
                None,
            )
        }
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
pub fn sheltered_env(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Option<BodyEnv> {
    let s = st.sites.get(site)?;
    shelter_at(or, s.lat, s.lon, s.local_day.len, at)
}

/// \[NEW\] The air of a dwelling over the local day of length `day` that ends at `at`: the mean outside air of four
/// samples a quarter of a day apart, never colder than a hearth keeps the room; still air in the
/// cold, the outside wind (up to `VENT_WIND_M_S`) through the open house in the heat; the mean
/// vapour pressure of the samples (a room holds the water of the air that fills it) as relative
/// humidity at the room's temperature. The gravity and the air pressure are those of the place at `at`.
pub fn shelter_at(
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    day: Span,
    at: Instant,
) -> Option<BodyEnv> {
    let (air, wind, vap) = day_means(or.weather.as_ref()?.as_ref(), lat, lon, day, at)?;
    Some(room(air, wind, vap, or.place_at(lat, lon, at)))
}

/// \[NEW\] The air inside the dwellings of a site at `at`, for the things that lie there: that of `shelter_at`, still.
/// None when the weather or the pressure is unknown.
pub fn room_air(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<RoomAir> {
    let s = st.sites.get(site)?;
    let place = or.place(st, s.lat, s.lon, at)?;
    let env = shelter_at(or, s.lat, s.lon, s.local_day.len, at)?;
    let (air_c, rh) = (env.air_c?, env.rh?);
    let vapour_kpa = rh.clamp(0.0, 1.0) * we_body::thermal::p_sat_kpa(air_c);
    let kelvin = air_c + we_core::units::ZERO_CELSIUS_K;
    // Whether anything lives here whose germs could be in the air.
    let planet = or.model.as_ref();
    let life =
        s.population > 0 || planet.is_some_and(|m| m.biosphere.is_some() || m.conditions.has_life);
    (kelvin.is_finite() && vapour_kpa.is_finite()).then_some(RoomAir {
        kelvin,
        vapour_kpa,
        wind: INDOOR_WIND_M_S,
        place,
        life,
    })
}

/// \[NEW\] Mean outside air of the `day_min` minutes that end at `at`, C. None when the weather is unknown.
pub(crate) fn day_air(
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    day_min: u32,
    at: Instant,
) -> Option<f64> {
    day_means(
        or.weather.as_ref()?.as_ref(),
        lat,
        lon,
        Span::minutes(i64::from(day_min)),
        at,
    )
    .map(|m| m.0)
}

/// Mean outside air (C), wind (m/s) and vapour pressure (kPa) of four samples a quarter of the
/// local day ending at `at` apart.
fn day_means(
    wx: &dyn crate::oracles::WeatherOracle,
    lat: f64,
    lon: f64,
    day: Span,
    at: Instant,
) -> Option<(f64, f64, f64)> {
    let (mut sum, mut wind, mut vap, mut n) = (0.0, 0.0, 0.0, 0.0);
    for k in 1..=4i64 {
        let t = at.saturating_add(Span::ms(-day.as_ms() + k * day.as_ms() / 4));
        if let Some(w) = wx.at(lat, lon, t) {
            sum += w.air_c;
            wind += w.wind_m_s.max(0.0);
            vap += w.rh.clamp(0.0, 1.0) * we_body::thermal::p_sat_kpa(w.air_c);
            n += 1.0;
        }
    }
    (n > 0.0).then(|| (sum / n, wind / n, vap / n))
}

/// A room whose unheated air would be `air` C, with the outside wind and vapour pressure, at `place`. Its floor
/// is level and dry whatever the ground and the weather outside; the light inside over a slice of
/// the day is not known here, so `lux` stays None.
fn room(air: f64, wind: f64, vap_kpa: f64, place: Option<PlacePhysics>) -> BodyEnv {
    let air = air.max(HEARTH_C);
    let rh = (vap_kpa / we_body::thermal::p_sat_kpa(air).max(1e-9)).clamp(0.0, 1.0);
    let draught = if air > VENT_FROM_C {
        wind.clamp(INDOOR_WIND_M_S, VENT_WIND_M_S)
    } else {
        INDOOR_WIND_M_S
    };
    BodyEnv {
        air_c: Some(air),
        rh: Some(rh),
        wind_m_s: Some(draught),
        depth_m: Some(0.0),
        slope_deg: Some(0.0),
        surface: Some(Surface::Dry),
        ..place_env(place)
    }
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
    /// Where he may go instead when it is too hot: the shade out of doors (the outside air and wind, no sun), or the
    /// camp of who walks a road. None = unknown.
    pub other: Option<BodyEnv>,
    /// He is under way in `env`: only rest takes him to `other`.
    pub walks: bool,
}

/// \[NEW\] The dwelling's air slice by slice (at most `SLICE_MIN` each) over the local day of
/// length `day` that ends at `at`, so the daily body tick follows the day's weather (w1 7.3):
/// the unheated room starts at the day's mean outside air (`shelter_at`) and follows the outside
/// air of each slice (sampled at its middle) as a first-order lag of `DWELLING_TAU_H`, and so does
/// the room's water vapour (it starts at the day's mean vapour pressure: the walls and the stored
/// goods buffer moisture as the mass buffers heat; the noon vapour of a hot humid day put into a
/// cooler room would saturate it); the hearth floor, the draught of an opened house and the
/// relative humidity at the room's air are those of `shelter_at`, per slice.
/// Each slice has the shade out of doors beside the room. A slice without a sample keeps the room's air with the day's mean wind and vapour. The air pressure is
/// that of the middle of each slice. None when the day has no weather at all.
pub fn shelter_slices(
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    day: Span,
    at: Instant,
) -> Option<Vec<RoomSlice>> {
    let wx = or.weather.as_ref()?.as_ref();
    let (mean, mean_wind, mean_vap) = day_means(wx, lat, lon, day, at)?;
    let start = at.saturating_add(-day);
    let (mut inside, mut vap_in) = (mean, mean_vap);
    let mut out = Vec::new();
    let mut t = start;
    while t < at {
        let next = t.saturating_add(Span::minutes(SLICE_MIN)).min(at);
        let secs = next.since(t).as_seconds_f64();
        let mid = t.saturating_add(Span::seconds((secs / 2.0) as i64));
        let place = or.place_at(lat, lon, mid);
        let outside = wx.at(lat, lon, mid);
        let wind = match outside {
            Some(w) => {
                let k = 1.0 - we_core::math::exp(-secs / 3600.0 / DWELLING_TAU_H);
                inside += (w.air_c - inside) * k;
                vap_in +=
                    (w.rh.clamp(0.0, 1.0) * we_body::thermal::p_sat_kpa(w.air_c) - vap_in) * k;
                w.wind_m_s.max(0.0)
            }
            None => mean_wind,
        };
        out.push(RoomSlice {
            from: t,
            to: next,
            env: room(inside, wind, vap_in, place),
            other: outside.map(|w| body_env(&w, place, None, None, None)),
            walks: false,
        });
        t = next;
    }
    Some(out)
}

/// \[NEW\] Clothing (and bedding) a person puts on for the air around them and the effort of the
/// day: the least insulation at which the body's own heat balance (we-body `thermal`, we-checks
/// `cold`: tissue + clothing + air layer in series) holds a 37 C core without shivering,
/// `clo = ((37 - air) / (58.2 max(met, 1.3)) - R_tissue - 1 / h(wind, p_rel)) / 0.155`, within
/// `0..=CLO_MAX`. It is never more than the body can wear without sweating in that model.
/// This is the body model's thermoneutral clothing, deliberately not ISO 7730 comfort clothing
/// (DECISIONS.md 21: in ISO 7730 clothing the s06 body sweats 1.3-5.9 l a day at rest).
/// `p_rel` is the air pressure of the place over the reference pressure of that heat balance (`p_rel_of`): a
/// thin air carries less heat away.
pub fn dress_clo(air_c: f64, met: f64, wind_m_s: f64, p_rel: f64) -> f64 {
    use we_checks::cold::{BASAL_W_M2, CLO_R, SUSTAINED_FACTOR, TISSUE_R};
    if !air_c.is_finite() {
        return 0.0;
    }
    let met = if met.is_finite() {
        met.clamp(0.8, 6.0)
    } else {
        1.0
    };
    let wind = if wind_m_s.is_finite() {
        wind_m_s.max(0.0)
    } else {
        0.0
    };
    let heat = BASAL_W_M2 * met.max(SUSTAINED_FACTOR);
    (((37.0 - air_c) / heat - TISSUE_R - 1.0 / we_body::thermal::air_h(wind, p_rel)) / CLO_R)
        .clamp(0.0, CLO_MAX)
}

/// \[NEW\] Air pressure of an environment over the reference pressure of the heat formulas of the body (one
/// standard atmosphere, where they were measured). An unknown pressure counts as the reference, as in
/// the body step, which reports it (the gap `body_env.pressure`).
pub fn p_rel_of(env: &BodyEnv) -> f64 {
    env.pressure_hpa
        .map_or(1.0, |p| p / (we_core::units::ATM_PA / PA_PER_HPA))
}

/// Pascals in a hectopascal (a unit).
const PA_PER_HPA: f64 = 100.0;

/// Hourly air temperatures and sun elevations over one local day starting at `start`.
pub fn day_profile(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    start: Instant,
) -> Option<(Vec<f64>, Vec<f64>)> {
    let s = st.sites.get(site)?;
    let wx = or.weather.as_ref()?;
    let hours = (s.day_min() / 60).max(1);
    let mut temps = Vec::new();
    let mut sun = Vec::new();
    for h in 0..hours {
        let t = start.saturating_add(Span::minutes(i64::from(h) * 60));
        temps.push(wx.at(s.lat, s.lon, t)?.air_c);
        sun.push(sun_elevation(st, or, s.lat, s.lon, t)?);
    }
    Some((temps, sun))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_go_by_the_horizon_of_the_planet() {
        // The horizon of the Earth, and that of a planet close to its star under a thick air.
        for (horizon, want) in [(-0.833, DayPhase::Twilight), (-2.5, DayPhase::Day)] {
            assert_eq!(phase_of(10.0, horizon), DayPhase::Day);
            assert_eq!(phase_of(-0.9, horizon), want);
            assert_eq!(phase_of(-6.1, horizon), DayPhase::Night);
        }
    }

    #[test]
    fn a_room_has_its_share_of_the_daylight() {
        use crate::tests::{oracles, site_a, spot, world};
        use we_contracts::scales::PlaceKind;
        let mut or = oracles(false);
        or.bare_lux = Some(10_000.0);
        let (room, street, wood) = (PlaceId(1), PlaceId(2), PlaceId(3));
        let mut shade = spot(wood, PlaceKind::Street, Light::Outdoor);
        shade.sky_light = Some(0.3);
        let graph = we_contracts::space::PlaceGraph {
            seed: we_core::id::WorldSeed(1),
            settlement: site_a(),
            places: vec![
                spot(room, PlaceKind::Room, Light::Indoor),
                spot(street, PlaceKind::Street, Light::Outdoor),
                shade,
            ],
            links: vec![],
            doors: vec![],
            home: None,
            work: None,
        };
        or.roads = Some(std::sync::Arc::new(crate::oracles::GraphRoads {
            graphs: [(site_a(), graph)].into(),
            opts: Default::default(),
        }));
        let (st, _) = world(5, &or);
        let lux = |p: Option<PlaceId>| lux_in(&st, &or, site_a(), p, st.now).expect("light");
        for (place, want) in [
            (Some(room), 10_000.0 * DF_INNER),
            (Some(street), 10_000.0),
            (Some(wood), 3000.0),
            (Some(PlaceId(9)), 10_000.0),
            (None, 10_000.0),
        ] {
            assert!((lux(place) - want).abs() < 1e-9, "{place:?}");
        }
        assert_eq!(
            thunder_at(&st, &or, site_a(), st.now),
            None,
            "no hourly weather"
        );
    }
}

#[cfg(test)]
mod shelter_tests;

/// Light, slope and surface of the hand-built body environments (requests/we-body.md 2).
#[cfg(test)]
mod ground_tests;

/// The sheltered day measured (external review D3, tests:TW-09, spec-world:WSPEC-07; decided in
/// DECISIONS.md 21): a resting adult lives days in a constant environment, fed and watered as the
/// daily tick does it (`daily::ration`), stepped hour by hour through the real body model, dressed
/// by `dress_clo`, by the ISO 7730 comfort rule, or living in the literal w1 outside sample.
#[cfg(test)]
mod sheltered_day_tests;
