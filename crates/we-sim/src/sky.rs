//! Sky, light and weather glue (w1 3.27): sun elevation from the planet model, outdoor light under cloud and
//! fog, and the outdoor body environment for the daily tick.
//! Time convention: the sky system is queried with seconds since the world epoch
//! (`Epoch::seconds`, exact differences, w1 3.1).
use crate::oracles::{RoomAir, WeatherSample, WorldOracles, HPA_PER_BAR};
use crate::state::{SiteState, WorldState};
use we_contracts::body::BodyEnv;
use we_contracts::env::{PlacePhysics, SWIM_DEPTH_FRAC};
use we_contracts::scales::{Footing, Light, Surface};
use we_core::id::{PersonId, PlaceId, SiteId};
use we_core::time::{Instant, LocalDay, Span};
use we_environ::cell::CellClimate;
use we_environ::ground::{ground_at, FootingReason, GroundCell, GroundCtx};
use we_environ::snow::SnowState;
use we_environ::weather::MOIST_H;
use we_hazards::local::step_snow;
use we_sky::weather::extras::SNOW_KIND_SHARE;

/// Elevation of the sun that makes the day, degrees, at a point and instant (under two suns the higher); None without a planet model
/// (never a default sky).
pub fn sun_elevation(
    st: &WorldState,
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    at: Instant,
) -> Option<f64> {
    let m = or.model.as_ref()?;
    we_sky::sky::day_altitude_deg(&m.sky, lat, lon, st.epoch.seconds(at)).ok()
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
/// graph for has the outdoor light. None = the outdoor light is unknown. What somebody sees by is `light_in`.
pub fn daylight_in(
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

/// \[NEW\] The one light of a place, lx: the daylight there and the light of what burns there, that is lamps and torches,
/// the fire somebody lit and a place on fire; out of doors also the fires of the places next to it. Who is at a place
/// stands at its fire and at its lamps; a place that burns shines from half its side, a neighbour from as far as its
/// link is long. None = the outdoor light is unknown.
pub fn light_in(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    place: Option<PlaceId>,
    at: Instant,
) -> Option<f64> {
    let sky = daylight_in(st, or, site, place, at)?;
    Some(sky + place.map_or(0.0, |p| flames_at(st, or, site, p, at)))
}

/// \[NEW\] `light_in` for somebody where he is at `at`. Who is on a journey has the light of the sky.
pub fn light_on(st: &WorldState, or: &WorldOracles, who: PersonId, at: Instant) -> Option<f64> {
    let site = st.people.get(who)?.core.site;
    light_in(st, or, site, crate::agents::where_at(st, who, at), at)
}

/// Half the side of a place whose size nobody knows, m \[NEW\] \[unverified\].
const HALF_SIDE_M: f64 = 5.0;
/// Burning ground of a place whose size nobody knows, m2 \[NEW\] \[unverified\].
const BURNING_M2: f64 = 100.0;

/// The light the flames give at a place, lx.
fn flames_at(st: &WorldState, or: &WorldOracles, site: SiteId, here: PlaceId, at: Instant) -> f64 {
    use we_contracts::items::ItemAt;
    use we_contracts::perception::Pos3;
    use we_contracts::scales::{ItemState, PersonSlot};
    use we_environ::fire::wild::{FireCell, WildFire};
    // Distance in m and light in cd of each flame.
    let mut flames: Vec<(f64, f64)> = Vec::new();
    flames.extend(crate::fires::flame_cd(st, here).map(|cd| (0.0, cd)));
    // One walk over the things: hardly any of them is lit.
    for it in st.items.iter().filter(|it| it.state == ItemState::Lit) {
        let lies = match &it.at {
            ItemAt::Person {
                slot: PersonSlot::Bag,
                ..
            }
            | ItemAt::In { .. } => None,
            ItemAt::Person { holder, .. } => holder
                .person()
                .and_then(|p| crate::agents::where_at(st, p, at)),
            ItemAt::Place { holder, .. } => Some(*holder),
        };
        if lies == Some(here) {
            let row = crate::lights::light_row(it.spec.as_str(), it.mass_kg);
            flames.extend(row.map(|r| (0.0, r.candela())));
        }
    }
    if let (Some(g), Some(s)) = (or.place_graph(site), st.sites.get(site)) {
        let now = s.ledger_minute(st.epoch, at);
        let indoors = |p: PlaceId| g.place(p).is_ok_and(|x| x.is_indoors());
        let area = |p: PlaceId| g.place(p).ok().and_then(|x| x.area_m2);
        let half = |p: PlaceId| we_space::graph::half_side(area(p)).unwrap_or(HALF_SIDE_M);
        let burns = |p: PlaceId| {
            let b = s.hazards.burning.get(&p).filter(|b| b.burning_at(now))?;
            let m2 = area(p).unwrap_or(BURNING_M2);
            let cell = FireCell {
                sheltered: indoors(p),
                ..FireCell::new(Some(b.fuel), b.moisture_pct, m2)
            };
            Some(WildFire::cell_power_w(&cell, 0.0) / we_environ::fire::radiant::CANDLE_W)
        };
        flames.extend(burns(here).map(|cd| (half(here), cd)));
        if !indoors(here) {
            // What burns in the open, or burns down, is seen along the streets. Hardly ever anything does.
            let fires: Vec<(PlaceId, f64)> = (g.places.iter().map(|p| p.id))
                .filter(|n| *n != here)
                .flat_map(|n| {
                    let open = (!indoors(n)).then(|| crate::fires::flame_cd(st, n));
                    let cd = burns(n).into_iter().chain(open.flatten());
                    cd.map(move |cd| (n, cd))
                })
                .collect();
            if !fires.is_empty() {
                let ways = we_space::graph::open_ways(g, here, &Default::default());
                flames.extend(
                    fires
                        .iter()
                        .filter_map(|(n, cd)| Some((*ways.get(n)?, *cd))),
                );
            }
        }
    }
    if flames.is_empty() {
        return 0.0;
    }
    let flames: Vec<(Pos3, f64)> = flames
        .into_iter()
        .map(|(d, cd)| (Pos3::new(d, 0.0, 0.0), cd))
        .collect();
    we_perception::senses::light::lux_at(Pos3::new(0.0, 0.0, 0.0), 0.0, &flames)
}

/// \[NEW\] Does it thunder in the hour that holds `at` at a site. The hours are those of the weather, which do not begin at
/// the local midnight. None = no hourly weather.
pub fn thunder_at(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<bool> {
    let s = st.sites.get(site)?;
    let rows = or.weather.as_ref()?.hazard_hours(s.lat, s.lon, at, 1)?;
    rows.first().map(|r| r.thunder)
}

/// Outdoor horizontal light at a point in the weather `w` of that hour (None = unknown), lux: the sky
/// of the planet, that is sun, moons and stars with eclipses and the star's own flux, under the cloud and
/// the fog of the hour (w1 3.27 `lux_fn_of`); without a planet model the decided constant light of the
/// world (`WorldOracles::bare_lux`). None if the sky, the weather or that value is unknown. The one rule
/// for every reader (scenes, roads, `GodView::sky_at`), so a scene and a road of the same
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
    let (rain, snow) = rain_and_snow(w);
    BodyEnv {
        air_c: Some(w.air_c),
        rh: Some(w.rh.clamp(0.0, 1.0)),
        wind_m_s: Some(w.wind_m_s.max(0.0)),
        depth_m: Some(0.0),
        lux,
        slope_deg,
        surface,
        precip_mm_h: Some(rain + snow),
        snow_mm_h: Some(snow),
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

/// \[NEW\] The light at a point and the heat its sun lays on a body standing there, in one reading of the sky
/// (`we_sky::light::sky_view`, as `lux_under` reads it): the outdoor lux under that cloud and fog, and the shortwave flux
/// of the sun that makes the day on the ground as clothes take it in (`we_body::thermal::sun_on_body_w_m2`). Without a
/// planet model only the decided light of a bare world is known and no sun is guessed. In the shade of a roof or a
/// canopy the reader lowers both.
fn light_and_sun(
    st: &WorldState,
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    at: Instant,
    w: &WeatherSample,
) -> (Option<f64>, Option<f64>) {
    let Some(m) = or.model.as_ref() else {
        return (lux_under(st, or, lat, lon, at, Some(w)), None);
    };
    let Ok(view) = we_sky::light::sky_view(&m.sky, lat, lon, st.epoch.seconds(at)) else {
        return (None, None);
    };
    let elev = we_sky::light::day_elevation_deg(view.sun_elev_deg, view.second_sun);
    let sun = we_sky::light::shortwave_w_m2(elev, w.cloud, w.fog, view.flux_ratio)
        .ok()
        .map(we_body::thermal::sun_on_body_w_m2);
    (we_sky::light::lux_outdoor(&view, w.cloud, w.fog).ok(), sun)
}

/// The body environment one outside weather sample of a site makes (w1 3.15 step 2, 3.27 `outside_env`) on
/// the known terrain slope, and the ground in it, with the sun of the open sky on the body. None when the weather is
/// unknown.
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
    let (lux, sun) = light_and_sun(st, or, s.lat, s.lon, at, &w);
    let ground = ground_over(st, s, wx, at, &w, or.cfg.mud_rain_mm);
    let env = BodyEnv {
        heat_w_m2: sun,
        ..body_env(
            &w,
            or.place(st, s.lat, s.lon, at),
            lux,
            slope_deg,
            ground.surface,
        )
    };
    Some((env, ground))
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
/// \[NEW\] How people keep a room.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RoomWarmth {
    /// A hearth burns there.
    pub fire: bool,
    /// \[NEW\] The part of the wanted warmth its wood does for.
    pub wood: f64,
    /// What it keeps the room at, C: `HEARTH_C` for a human (`life::PersonKind::warmth`).
    pub keep_c: f64,
}

impl RoomWarmth {
    /// The share of the wanted warmth such a fire gives.
    fn share(self) -> f64 {
        if self.fire {
            self.wood
        } else {
            0.0
        }
    }
}

/// Air movement in a shut room, m/s, and the most a dwelling opened to the wind lets through
/// \[NEW\] \[unverified\].
pub const INDOOR_WIND_M_S: f64 = 0.1;
pub const VENT_WIND_M_S: f64 = 2.0;
/// Above this air temperature a human opens his dwelling to the wind, C \[NEW\] \[unverified\].
pub const VENT_FROM_C: f64 = 24.0;
/// Heaviest clothing (with bedding) a person wears, clo \[NEW\] \[unverified\].
pub const CLO_MAX: f64 = 4.0;

/// \[NEW\] The air of a dwelling over the local day of length `day` that ends at `at`: the mean outside air of four
/// samples a quarter of a day apart, with a fire (`warm`) never colder than a hearth keeps the room; still air in the
/// cold, the outside wind (up to `VENT_WIND_M_S`) through the open house in the heat; the mean
/// vapour pressure of the samples (a room holds the water of the air that fills it) as relative
/// humidity at the room's temperature. The gravity and the air pressure are those of the place at `at`.
pub fn shelter_at(
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    day: Span,
    at: Instant,
    warm: RoomWarmth,
) -> Option<BodyEnv> {
    let (air, wind, vap) = day_means(or.weather.as_ref()?.as_ref(), lat, lon, day, at)?;
    let raw = RawAir {
        air_c: air,
        vapour_kpa: vap,
        wind_m_s: wind,
        place: or.place_at(lat, lon, at),
    };
    Some(raw.room(warm.share(), warm.keep_c))
}

/// \[NEW\] The air at a place under a roof at `at`, for the things that lie there: that of `air::air_at`, still. None as
/// the place = a room of the settlement that is no home (a stall, a store). None when the weather or the pressure is
/// unknown.
pub fn room_air(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    room: Option<PlaceId>,
    at: Instant,
) -> Option<RoomAir> {
    let s = st.sites.get(site)?;
    let place = or.place(st, s.lat, s.lon, at)?;
    let env = crate::air::air_at(st, or, site, room, at)?;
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

/// \[NEW\] What a room without a fire has of the outside: its air and its water vapour, the wind that blows through it when
/// it is open, and the gravity and air pressure of the place.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RawAir {
    pub air_c: f64,
    pub vapour_kpa: f64,
    pub wind_m_s: f64,
    pub place: Option<PlacePhysics>,
}

impl RawAir {
    /// The room when its hearth gives the share `fire` (0..=1) of the heat that would keep it at `keep_c`. Who wants it
    /// warmer than a human opens it later to the wind, and nobody opens it to the warmth of his own fire. Its floor
    /// is level and dry whatever the ground and the weather outside; the light inside over a slice of
    /// the day is not known here, so `lux` stays None.
    pub fn room(&self, fire: f64, keep_c: f64) -> BodyEnv {
        let air = self.air_c + fire.clamp(0.0, 1.0) * (keep_c - self.air_c).max(0.0);
        let rh = (self.vapour_kpa / we_body::thermal::p_sat_kpa(air).max(1e-9)).clamp(0.0, 1.0);
        let draught = if self.air_c > VENT_FROM_C + (keep_c - HEARTH_C) {
            self.wind_m_s.clamp(INDOOR_WIND_M_S, VENT_WIND_M_S)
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
            ..place_env(self.place)
        }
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
    /// The same room without a fire.
    pub raw: RawAir,
    /// Where he may go instead when it is too hot or too cold: the shade out of doors (the outside air and wind, no sun),
    /// the room of who is out of doors, or the camp of who walks a road. None = unknown.
    pub other: Option<BodyEnv>,
    /// He is under way in `env`: only rest takes him to `other`.
    pub walks: bool,
}

/// \[NEW\] The dwelling's air slice by slice (at most `SLICE_MIN` each) from `from`, the start of a local day of
/// length `day`, to `at`, so the daily body tick follows the day's weather (w1 7.3):
/// the unheated room starts at the mean outside air of the day before (`day_means`) and follows the outside
/// air of each slice (sampled at its middle) as a first-order lag of `DWELLING_TAU_H`, and so does
/// the room's water vapour (it starts at the day's mean vapour pressure: the walls and the stored
/// goods buffer moisture as the mass buffers heat; the noon vapour of a hot humid day put into a
/// cooler room would saturate it); the draught of an opened house and the relative humidity at the room's air are those
/// of `RawAir::room`, per slice. It needs no world, so genesis asks it of
/// places where nobody lives yet; who lives in the world has his air from `air`.
/// Each slice has the shade out of doors beside the room. A slice without a sample keeps the room's air with the mean wind and vapour. The air pressure is
/// that of the middle of each slice. None when there is no weather at all.
pub fn shelter_slices(
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    day: Span,
    from: Instant,
    at: Instant,
    warm: RoomWarmth,
) -> Option<Vec<RoomSlice>> {
    let wx = or.weather.as_ref()?.as_ref();
    let (mean, mean_wind, mean_vap) = day_means(wx, lat, lon, day, from)?;
    let (mut inside, mut vap_in) = (mean, mean_vap);
    let mut out = Vec::new();
    let mut t = from;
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
        let raw = RawAir {
            air_c: inside,
            vapour_kpa: vap_in,
            wind_m_s: wind,
            place,
        };
        out.push(RoomSlice {
            from: t,
            to: next,
            env: raw.room(warm.share(), warm.keep_c),
            other: outside.map(|w| body_env(&w, raw.place, None, None, None)),
            raw,
            walks: false,
        });
        t = next;
    }
    Some(out)
}

/// \[NEW\] The whole local day of length `day` that ends at `at` as one slice, at the mean air of the day.
pub(crate) fn mean_slice(
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    day: Span,
    at: Instant,
) -> Option<RoomSlice> {
    let (air_c, wind_m_s, vapour_kpa) =
        day_means(or.weather.as_ref()?.as_ref(), lat, lon, day, at)?;
    let raw = RawAir {
        air_c,
        vapour_kpa,
        wind_m_s,
        place: or.place_at(lat, lon, at),
    };
    Some(RoomSlice {
        from: at.saturating_add(-day),
        to: at,
        env: raw.room(1.0, HEARTH_C),
        raw,
        other: None,
        walks: false,
    })
}

/// \[NEW\] Clothing (and bedding) a person cannot do without in the air around them at the effort of the
/// day (what he puts on when he has it is more, `clothes::choose`): the least insulation at which the body's own heat balance (we-body `thermal`, we-checks
/// `cold`: tissue + clothing + air layer in series) holds a 37 C core without shivering,
/// `clo = ((37 - air) / (basal max(met, 1.3)) - R_tissue - 1 / h(wind, p_rel)) / 0.155` less its fur, within
/// `0..=CLO_MAX`; heat, tissue and fur are those of this body (`Shell`). It is never more than the body can wear without sweating in that model.
/// This is the body model's thermoneutral clothing, deliberately not ISO 7730 comfort clothing
/// (DECISIONS.md 21: in ISO 7730 clothing the body sweats 0.2-0.4 l a day at rest).
/// `p_rel` is the air pressure of the place over the reference pressure of that heat balance (`p_rel_of`): a
/// thin air carries less heat away.
pub fn dress_clo(
    shell: &we_checks::cold::Shell,
    air_c: f64,
    met: f64,
    wind_m_s: f64,
    p_rel: f64,
) -> f64 {
    use we_checks::cold::SUSTAINED_FACTOR;
    if !air_c.is_finite() {
        return 0.0;
    }
    let met = if met.is_finite() {
        met.clamp(0.8, 6.0)
    } else {
        1.0
    };
    let heat = shell.basal_w_m2 * met.max(SUSTAINED_FACTOR);
    clo_for(shell, air_c, heat, wind_m_s, p_rel)
}

/// \[NEW\] The clothing over its fur in which a body that makes so much heat, W/m2, holds its core of 37 C in this air
/// (`dress_clo`), clo.
pub(crate) fn clo_for(
    shell: &we_checks::cold::Shell,
    air_c: f64,
    heat_w_m2: f64,
    wind_m_s: f64,
    p_rel: f64,
) -> f64 {
    use we_checks::cold::CLO_R;
    let wind = if wind_m_s.is_finite() {
        wind_m_s.max(0.0)
    } else {
        0.0
    };
    let heat = heat_w_m2.max(1e-9);
    let air_r = 1.0 / we_body::thermal::air_h(wind, p_rel);
    (((37.0 - air_c) / heat - shell.tissue_r - air_r) / CLO_R - shell.coat_clo).clamp(0.0, CLO_MAX)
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let lux = |p: Option<PlaceId>| daylight_in(&st, &or, site_a(), p, st.now).expect("light");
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

/// The room of a human with all the wood he wants.
#[cfg(test)]
pub(crate) const HEARTH: RoomWarmth = RoomWarmth {
    fire: true,
    wood: 1.0,
    keep_c: HEARTH_C,
};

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
