//! Scene upkeep (w3 3.3, 3.6.1, 3.14 - 3.17): the environment of the scene place, seating by
//! relation and mutual sight, faint rows reaching the bodies and the fight sheets rebuilt from
//! them, world arrivals as visitors, leave by schedule, the day plan and the pursuit that follows
//! a fight that ended in flight.
use crate::engine::Engine;
use crate::error::SceneError;
use crate::events::WorldEvent;
use crate::faint;
use crate::moment::FightRow;
use crate::scene::{SceneRun, AUTO_CAST_MAX};
use crate::stage::{self, PlannedScene, Seat, Standing};
use crate::surround;
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use we_body::body::Body;
use we_body::types::{HeadPos, LocCause};
use we_contracts::actions::CodeKey;
use we_contracts::env::{EnvPoint, WaterAt};
use we_contracts::keys::{PropKey, SceneKey, SideId};
use we_contracts::scales::{CastTier, FightStatus, Light, SceneKind, SightLevel, WadeLevel};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::geo::Xy;
use we_core::id::{ActorId, PersonId, PlaceId, SceneId, SiteId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span};
use we_fight::Code;
use we_links::scene::Scene;

/// Caches of the environment refresh: the minute the scene environment was built for, and the
/// water of a water place by weather hour (w3 3.16: one temperature per hour).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvCache {
    #[serde(default)]
    pub env_min: Option<i64>,
    #[serde(default)]
    pub water_hour: Option<i64>,
    #[serde(default)]
    pub water: Option<WaterAt>,
    /// The flood water at the scene place and the weather hour of its temperature.
    #[serde(default)]
    pub flood: Option<(i64, WaterAt)>,
}

/// Default standing height when a body has none, m (\[NEW\] \[unverified\]).
pub use we_sim::senses::DEFAULT_HEIGHT_M;
/// Sight of an observer whose own acuity is unknown (no body, or the senses refuse the view) for
/// the seating range (\[NEW\] \[unverified\]: normal acuity).
pub const SEAT_SIGHT: f64 = 1.0;

/// Subject of the gap `we_sim::sky::MUD_GAP` of a scene: one for the world, so it is reported once.
pub(crate) const MUD_ABOUT: &str = "rain on the ground of a scene";
/// Subject of the gap `we_sim::sky::SNOW_GAP` of a scene: one for the world, so it is reported once.
pub(crate) const SNOW_ABOUT: &str = "snow on the ground of a scene";

/// The fight keeps the head of this world body under water for its next step
/// (`BodyAction::head_under`): a dive or a shove under. The world body owns the head and the breath,
/// so the fight only asks: the body holds its breath and comes up when that runs out, and
/// `sync_fight_sheets` writes the answer back. An Under that is the body's own (it sank) is no
/// request, else a body that sank would be held down as a diver. The fight itself never brings such
/// a head up, so a diver's own move up (float, swim, stand; `fight_move` is his move of the moment)
/// ends the request here. A move up in the moment that first puts him under does not: the fight
/// lands a shove after such moves.
pub(crate) fn put_under(scene: &Scene, a: ActorId, b: &Body, fight_move: Option<&str>) -> bool {
    let under = scene
        .fight
        .as_ref()
        .is_some_and(|f| f.has_status(a, FightStatus::Under));
    if b.water.diving {
        under && !matches!(fight_move, Some("float" | "swim" | "stand"))
    } else {
        under && b.water.head != HeadPos::Under
    }
}

/// The weather over a point at an instant, in a world with a planet model (`Engine::outdoor_sky`).
struct OutdoorSky {
    wx: we_sim::EngineWeather,
    hour: we_environ::weather::WeatherHour,
}

/// \[NEW\] The flight and those who run after it, as the fight goes on behind the exit (w3 8.10).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pursuit {
    pub site: SiteId,
    pub place: PlaceId,
    /// Each with his side and how far he is beyond the exit, m (less than 0 = not yet at it).
    pub at: Vec<(PersonId, SideId, f64)>,
    /// Who goes for whom.
    pub after: Vec<(PersonId, PersonId)>,
}

impl<S: EventStore> Engine<S> {
    /// Builds the outside and inside points of a scene place for `at` (w3 3.6.1), once per world
    /// minute. Without a planet model (bare worlds) the points come from the coarse weather sample and
    /// the constant light of the world, on level ground. Any missing input (bare: the weather or the
    /// light; planet: the weather hour, the sky or the ground slope) is the gap `world.scene.env`,
    /// and the scene keeps what it had: at the open, no environment.
    pub(crate) fn refresh_env(
        &mut self,
        s: &mut Scene,
        site: SiteId,
        water: bool,
        c: &mut EnvCache,
        at: Instant,
    ) {
        let minute = at.minute().0;
        if c.env_min == Some(minute) {
            return;
        }
        c.env_min = Some(minute);
        let Some((lat, lon)) = self.st.sites.get(site).map(|x| (x.lat, x.lon)) else {
            return;
        };
        let height = s
            .actors
            .values()
            .map(|a| a.sheet.height_m)
            .find(|h| h.is_finite() && *h > 0.0)
            .unwrap_or(DEFAULT_HEIGHT_M);
        let Some(model) = self.or.model.clone() else {
            // A bare world (no planet model): the coarse weather oracle and the sky light of the
            // site, without water detail (w3 3.6.1, \[NEW\] fallback).
            // The sample and the ground read the same weather: without it both are None and
            // `ground_of` has recorded the gap.
            let sample = we_sim::sky::outside_weather(&self.st, &self.or, site, at);
            let ground = self.ground_of(s.light, site, at);
            let lux = self.lux_of(site, at);
            if lux.is_none() {
                self.gap("world.scene.env", "no light");
            }
            let (Some(w), Some(ground), Some(lux)) = (sample, ground, lux) else {
                return;
            };
            // No sky: the constant light of a bare world reads as a sun above the horizon. No
            // terrain: the slope is None, level ground.
            let hour = surround::sample_hour(
                &w,
                self.or.bare.sun_elev_deg,
                1000.0 * self.or.bare.physics.pressure_bar,
            );
            let out = surround::outside_point(&hour, lux, ground, None);
            s.env = Some(surround::inside_point(&out, s.light, None));
            self.room_of(s, site, at);
            s.outside = Some(out);
            self.flood_scene(s, site, at, height, None, c);
            return;
        };
        let sky = match self.outdoor_sky(&model, lat, lon, at) {
            Ok(x) => x,
            Err(e) => {
                self.gap("world.scene.env", e);
                return;
            }
        };
        // The light the roads and the acts of this minute have: one rule for all (w1 3.27).
        let Some(lux) = self.lux_of(site, at) else {
            self.gap("world.scene.env", "no light");
            return;
        };
        let Some(slope) = we_sim::sky::slope_deg(&self.or, lat, lon) else {
            self.gap("world.scene.env", "no ground slope");
            return;
        };
        let Some(ground) = self.ground_of(s.light, site, at) else {
            return;
        };
        let out = surround::outside_point(&sky.hour, lux, ground, Some(slope));
        let w = if water {
            self.water_of(&model, &sky.wx, (lat, lon), at, height, c)
        } else {
            None
        };
        s.env = Some(surround::inside_point(&out, s.light, w));
        self.room_of(s, site, at);
        s.outside = Some(out);
        self.flood_scene(s, site, at, height, Some((&sky.wx, (lat, lon))), c);
    }

    /// The air of the room of a scene. A place that burns has here the air without its fire: the fire of the scene heats it.
    fn room_of(&self, s: &mut Scene, site: SiteId, at: Instant) {
        let burns = we_sim::hazards::burning_room(&self.st, &self.or, site, s.place, at).is_some();
        let place = Some(s.place).filter(|_| !burns);
        let air = we_sim::air::air_at(&self.st, &self.or, site, place, at);
        if let Some((e, air)) = s.env.as_mut().zip(air) {
            surround::in_room(e, &air);
        }
    }

    /// The flood standing at the place of the scene (the world's hazard ledger), over its environment.
    /// `sky`: the weather and the point of a world with a planet; without it the temperature of the
    /// water is a gap of the point.
    fn flood_scene(
        &mut self,
        s: &mut Scene,
        site: SiteId,
        at: Instant,
        height: f64,
        sky: Option<(&we_sim::EngineWeather, (f64, f64))>,
        c: &mut EnvCache,
    ) {
        let Some(f) = we_sim::flood::at(&self.st, site, s.place, at).cloned() else {
            c.flood = None;
            return;
        };
        let hour = sky.map_or(0, |(wx, _)| wx.base.weather_hour_index(at));
        let kept = c
            .flood
            .as_ref()
            .filter(|(h, w)| *h == hour && w.depth_m == f.depth_m && w.flow_ms == f.flow_ms)
            .map(|(_, w)| w.clone());
        let water = match kept {
            Some(w) => w,
            None => {
                // Water that came down the valley: it has lived in the weather of the hours before
                // like any water of its depth.
                // The air it lies under: that of the point, or of the bare place in a world without a planet.
                let hpa = match sky {
                    Some((wx, p)) => self.mean_hpa(wx, p),
                    None => Some(1000.0 * self.or.bare.physics.pressure_bar),
                };
                let temp = sky
                    .zip(hpa)
                    .and_then(|((wx, p), hpa)| self.water_temp(wx, p, hour, f.depth_m, hpa));
                let t = temp.as_ref().and_then(|x| x.valid_c());
                let (Ok(bottom), Ok(kind)) = (PropKey::new("unknown"), PropKey::new("flood"))
                else {
                    return;
                };
                let why = if temp.is_some() {
                    "env.water.window"
                } else {
                    "env.water.no_history"
                };
                WaterAt {
                    depth_m: f.depth_m,
                    flow_ms: f.flow_ms,
                    flow_to: None,
                    temp_c: t,
                    temp_gap: if t.is_none() {
                        CodeKey::new(why).ok()
                    } else {
                        None
                    },
                    temp_hours_needed: hpa
                        .filter(|_| t.is_none())
                        .map(|hpa| we_environ::water_temp::hours_needed(f.depth_m, hpa)),
                    bottom,
                    kind,
                    wade: we_contracts::env::wade_level(
                        f.depth_m,
                        height,
                        we_contracts::env::SWIM_DEPTH_FRAC,
                    )
                    .unwrap_or(WadeLevel::Swim),
                    lake_depth_m: None,
                    temp_window_full: temp.as_ref().is_some_and(|x| x.full()),
                }
            }
        };
        c.flood = Some((hour, water.clone()));
        if let Some(e) = s.env.as_mut() {
            surround::flood_point(e, water);
        }
    }

    /// The open ground at the point of a scene in `light`, for its environment. Without weather there
    /// is none (gap `world.scene.env`). What is undecided in it is a gap of its own (`ground_gaps`)
    /// only for a scene outdoors: the floor of a room is dry whatever lies outside
    /// (`surround::inside_point`).
    fn ground_of(
        &mut self,
        light: Light,
        site: SiteId,
        at: Instant,
    ) -> Option<we_sim::sky::OutsideGround> {
        let ground = we_sim::sky::outside_ground(&self.st, &self.or, site, at);
        match &ground {
            None => self.gap("world.scene.env", "no weather sample"),
            Some(g) if light == Light::Outdoor => self.ground_gaps(g),
            Some(_) => {}
        }
        ground
    }

    /// The gaps of the open ground a scene lies on: rain without the owner's mud threshold is
    /// `MUD_GAP` (s01 3.9), older snow that neither the snowpack of the site nor the weather window
    /// decides is `SNOW_GAP`. Both can be.
    pub(crate) fn ground_gaps(&mut self, g: &we_sim::sky::OutsideGround) {
        if g.mud_unknown {
            self.gap(we_sim::sky::MUD_GAP, MUD_ABOUT);
        }
        if g.snow_unknown {
            self.gap(we_sim::sky::SNOW_GAP, SNOW_ABOUT);
        }
    }

    /// The weather and its hour over a point of a world with a planet model, under the dust of a
    /// cataclysm. The light is `lux_of`.
    fn outdoor_sky(
        &self,
        model: &we_cosmos::assembly::PlanetModel,
        lat: f64,
        lon: f64,
        at: Instant,
    ) -> Result<OutdoorSky, String> {
        let wx = we_sim::EngineWeather::from_model(model, self.st.epoch)
            .under(self.or.cataclysm.clone());
        let hour = wx
            .hour(lat, lon, at)
            .map(|h| we_environ::weather::WeatherHour::from(&h))
            .ok_or("no weather hour")?;
        Ok(OutdoorSky { wx, hour })
    }

    /// Temperature of the open water of a site at `at`, C, for an act that draws from it (w3 3.16). None
    /// without a planet model, or when it is unknown (`water_of` records why).
    pub(crate) fn source_water_c(&mut self, site: SiteId, at: Instant) -> Option<f64> {
        let (lat, lon) = self.st.sites.get(site).map(|x| (x.lat, x.lon))?;
        let model = self.or.model.clone()?;
        let sky = match self.outdoor_sky(&model, lat, lon, at) {
            Ok(x) => x,
            Err(e) => {
                self.gap("water.temp", e);
                return None;
            }
        };
        let water = self.water_of(
            &model,
            &sky.wx,
            (lat, lon),
            at,
            DEFAULT_HEIGHT_M,
            &mut EnvCache::default(),
        );
        water?.temp_c
    }

    /// \[NEW\] Does a well or a spring of a site give water at `at`: what sank into the ground there in the last year feeds it, and
    /// a drought dries it. Other water does, and so does one of which nothing is known.
    pub(crate) fn source_runs(&self, site: SiteId, source: &str, at: Instant) -> bool {
        let runs = || {
            let (lat, lon) = self.st.sites.get(site).map(|x| (x.lat, x.lon))?;
            let (model, wx) = (self.or.model.as_ref()?, self.or.weather.as_ref()?);
            let cell = model.planet.cell(model.planet.nearest(lat, lon)).ok()?;
            let under = model.planet.ground_water(cell.index)?;
            let year_days = model.planet.body.year_days;
            let months = wx.month_climate(lat, lon, at)?.months_per_year;
            if !(months >= 1.0 && cell.precip_mm > 0.0) {
                return None;
            }
            let days = year_days / months;
            let mut flow = 1.0;
            for back in (0..months.min(24.0) as i64).rev() {
                let then = at - Span::std_days((back as f64 * days) as i64);
                let rain_mm_y = wx.month_climate(lat, lon, then)?.precip_mm / days * 365.25;
                flow = under.after(flow, days, rain_mm_y / cell.precip_mm);
            }
            Some(match source {
                "well" => under.well_has_water(flow, under.in_the_dry(&cell.precip_share)),
                _ => we_planet::ground_water::GroundWater::spring_runs(flow),
            })
        };
        !matches!(source, "well" | "spring") || runs().unwrap_or(true)
    }

    /// The water of a water place for the weather hour of `at` (w3 3.16), cached per hour.
    fn water_of(
        &mut self,
        model: &we_cosmos::assembly::PlanetModel,
        wx: &we_sim::EngineWeather,
        (lat, lon): (f64, f64),
        at: Instant,
        height: f64,
        c: &mut EnvCache,
    ) -> Option<WaterAt> {
        let hour = wx.base.weather_hour_index(at);
        if c.water_hour == Some(hour) {
            return c.water.clone();
        }
        c.water_hour = Some(hour);
        let Some(h) = surround::hydro_of(&model.planet, lat, lon) else {
            self.gap("water.hydro", "no water near the point");
            c.water = None;
            return None;
        };
        let law = model.planet.channel_law();
        let Some(hpa) = self.mean_hpa(wx, (lat, lon)) else {
            c.water = None;
            return None;
        };
        let temp = match we_environ::water::body_depth(&h, &law) {
            Ok(depth) => self.water_temp(wx, (lat, lon), hour, depth, hpa),
            Err(code) => {
                self.gap("water.temp", code);
                None
            }
        };
        let w = surround::water_here(&h, temp.as_ref(), height, &law, hpa);
        if w.is_none() {
            self.gap("water.hydro", "no water at the point");
        }
        c.water = w.clone();
        w
    }

    /// Mean air pressure of a point, hPa: the one the weather window of its water is sized at. None with the gap
    /// `water.temp`.
    fn mean_hpa(&mut self, wx: &we_sim::EngineWeather, (lat, lon): (f64, f64)) -> Option<f64> {
        let p = we_sky::weather::engine::WeatherPoint::new(lat, lon);
        match wx.engine.site(p) {
            Ok(s) => Some(s.p_s_hpa),
            Err(e) => {
                self.gap("water.temp", e.to_string());
                None
            }
        }
    }

    /// Temperature state of a water body of this mean depth at weather hour `hour`, under the mean pressure of
    /// its point: the weather of the hours before, each with the starlight of its own hour. None with the gap
    /// `water.temp`.
    fn water_temp(
        &mut self,
        wx: &we_sim::EngineWeather,
        (lat, lon): (f64, f64),
        hour: i64,
        depth: f64,
        hpa: f64,
    ) -> Option<we_environ::water_temp::WaterTempState> {
        let (start, _) = surround::temp_window(hour, depth, hpa);
        let mut rows: Vec<(we_environ::weather::WeatherHour, f64)> = Vec::new();
        let mut i = start;
        while i <= hour {
            let k = ((hour - i + 1) as usize).min(surround::WEATHER_CHUNK_H);
            match wx.hours(lat, lon, i, k) {
                Ok(r) => rows.extend(r.iter().zip(i..).map(|(h, j)| {
                    (
                        we_environ::weather::WeatherHour::from(h),
                        wx.flux_ratio_of_hour(j),
                    )
                })),
                Err(e) => {
                    self.gap("water.temp", e);
                    return None;
                }
            }
            i += k as i64;
        }
        if rows
            .iter()
            .any(|(_, flux)| !flux.is_finite() || *flux <= 0.0)
        {
            self.gap("water.temp", "no stellar flux");
            return None;
        }
        match surround::water_temp_of(&rows, depth) {
            Ok(s) => Some(s),
            Err(e) => {
                self.gap("water.temp", e);
                None
            }
        }
    }

    /// Seats the cast of a scene (w3 3.3 `stage_seat.seat`): relation by sides or society stance
    /// (one direction is enough for Apart), groups as far apart as they still see each other at
    /// Figure level in the light of the place. Who already has a position in the place, because he
    /// has not left it since, keeps it.
    pub(crate) fn seat_cast(
        &mut self,
        spec: &SceneSpec,
        env: Option<&EnvPoint>,
        side_m: f64,
    ) -> BTreeMap<ActorId, (Xy, f64)> {
        let stood = |a: ActorId| -> Option<Xy> {
            let w = self.st.whereabouts.where_is(a)?;
            let inside = |v: f64| (0.0..=side_m).contains(&v);
            let there = self.st.whereabouts.place_at(a, self.st.now) == Some(spec.place);
            w.pos
                .filter(|p| there && w.place == spec.place && inside(p.x) && inside(p.y))
        };
        let seats: Vec<Seat> = spec
            .cast
            .iter()
            .map(|c| Seat {
                actor: c.actor,
                side: c.side.map(|x| x.0),
                fixed: c.at_m.or_else(|| stood(c.actor)),
            })
            .collect();
        let heights: BTreeMap<ActorId, f64> = spec
            .cast
            .iter()
            .filter_map(|c| {
                let pid = c.actor.person()?;
                let b = self.st.people.get(pid)?.body.as_ref()?;
                (b.profile.cm.is_finite() && b.profile.cm > 0.0)
                    .then_some((c.actor, b.profile.cm / 100.0))
            })
            .collect();
        let lux = env.map(|e| e.lux);
        // A malformed wound is left out of the senses with a gap for each person (w3 3.6.3).
        for pid in spec.cast.iter().filter_map(|c| c.actor.person()) {
            let unfit = self
                .st
                .people
                .get(pid)
                .and_then(|p| p.body.as_ref())
                .is_some_and(|b| !b.wounds.iter().all(|w| w.fits_schema()));
            if unfit {
                self.gap(
                    "seat.wound",
                    format!("{pid:?}: a malformed wound is left out of the senses"),
                );
            }
        }
        // The observer's own sight (s08 3.9 senses_of over the body) and the sight path of the
        // place (a forest shortens it, w3 3.3).
        let sight: BTreeMap<ActorId, f64> = spec
            .cast
            .iter()
            .filter_map(|c| Some((c.actor, self.seat_sight(c.actor.person()?)?)))
            .collect();
        let path_m = self
            .graphs
            .values()
            .find_map(|g| g.place(spec.place))
            .and_then(|p| p.sight_path_m)
            .filter(|m| m.is_finite() && *m > 0.0);
        let r = {
            let st = &self.st;
            let rel = |a: ActorId, b: ActorId| -> Standing {
                let (Some(pa), Some(pb)) = (a.person(), b.person()) else {
                    return Standing::Unknown;
                };
                use we_sim::polity::Stance;
                let two = [
                    we_sim::polity::stance(st, pa, pb),
                    we_sim::polity::stance(st, pb, pa),
                ];
                if two
                    .iter()
                    .any(|x| matches!(x, Stance::Enemy | Stance::Stranger))
                {
                    Standing::Apart
                } else if two.contains(&Stance::Own) {
                    Standing::Own
                } else {
                    Standing::Unknown
                }
            };
            let sees = |a: ActorId, b: ActorId| -> Option<f64> {
                let lux = lux?;
                let eye = sight.get(&a).copied().unwrap_or(SEAT_SIGHT);
                use we_perception::senses::light::{
                    detect_range_m, forest_level, sight_level, DetectTarget,
                };
                let size = heights
                    .get(&b)
                    .copied()
                    .unwrap_or(we_contracts::perception::DEFAULT_SOURCE_SIZE_M);
                let t = DetectTarget {
                    size_m: size,
                    path_m,
                    ..DetectTarget::default()
                };
                let d =
                    detect_range_m(lux, SightLevel::Figure, eye, &t) * (1.0 - stage::SEAT_INSIDE);
                if !(d > 0.0) {
                    return Some(0.0);
                }
                let lvl = forest_level(
                    sight_level(d, size, lux, t.contrast, eye, t.moving, t.has_face),
                    d,
                    t.path_m,
                    t.moving,
                );
                Some(if lvl >= SightLevel::Figure { d } else { 0.0 })
            };
            stage::seat_full(&seats, side_m, &rel, &sees)
        };
        if r.lux_gap {
            self.gap(
                "seat.lux",
                "no light of the place, groups across the whole arena",
            );
        }
        r.at
    }

    /// Faint rows of a fight packet reach the bodies (w3 3.15 `body_faint`). A faint of a failed
    /// shock save is a shock faint, which the body ends by its own timer. A choke loads the body's
    /// own compression model for the moment, and the faint it brings is an asphyxia faint, which no
    /// shock timer ends: the fight's `woke` row does once the neck is free, or the body itself when
    /// its oxygen debt is repaid (also after the fight).
    pub(crate) fn body_faint(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        rows: &[FightRow],
        fainted0: &BTreeSet<ActorId>,
    ) {
        for r in rows {
            if r.code == Code::Choked.key() {
                // The holder is the actor of the row, the captive its target.
                if let Some(b) = r
                    .target
                    .and_then(|t| t.person())
                    .and_then(|p| self.st.people.get_mut(p))
                    .and_then(|p| p.body.as_mut())
                {
                    b.compress_chest(0.0, run.scene.step_s);
                    // Out from shock already: the shock timer does not run while the neck is shut.
                    if b.vit.loc_cause == Some(LocCause::Shock) {
                        b.vit.unconscious_s = faint::FAINT_ON_S;
                    }
                }
                continue;
            }
            let Some(a) = r.actor else { continue };
            let sheet = run.scene.fight.as_ref().and_then(|f| f.bodies.get(&a));
            let fainted_now =
                sheet.is_some_and(|s| s.conditions.keys().any(|k| k.as_str() == faint::FAINTED));
            // The body port runs this clock from the faint of a choke until the body comes to.
            let choked_out = sheet.is_some_and(|s| s.body.choke_out_s.is_some());
            let cleared = fainted0.contains(&a) && !fainted_now;
            let Some(b) = a
                .person()
                .and_then(|p| self.st.people.get_mut(p))
                .and_then(|p| p.body.as_mut())
            else {
                continue;
            };
            let shock = b.vit.loc_cause == Some(LocCause::Shock);
            let asphyxia = b.vit.loc_cause == Some(LocCause::Asphyxia);
            // The fight may end the faint it gave: from shock, or by `woke` from its choke.
            let ends = shock || (asphyxia && r.code == Code::Woke.key());
            match faint::faint_act(&r.code, b.vit.conscious(), ends, cleared) {
                Some(faint::FaintAct::Faint) => {
                    let cause = if choked_out {
                        LocCause::Asphyxia
                    } else {
                        LocCause::Shock
                    };
                    b.faint_from_fight(cause, &mut Vec::new());
                    b.posture = faint::faint_posture(b.posture);
                    let posture = b.posture;
                    if let Some(x) = run.scene.actors.get_mut(&a) {
                        x.unconscious = true;
                        x.posture = posture;
                    }
                    self.emit(WorldEvent::Fainted {
                        scene: id,
                        actor: a,
                        woke: false,
                    });
                }
                Some(faint::FaintAct::Wake) => {
                    // A body its blood loss keeps down stays out: the sync tells the fight so.
                    if b.wake_from_fight(&mut Vec::new()) {
                        if let Some(x) = run.scene.actors.get_mut(&a) {
                            x.unconscious = false;
                        }
                        self.emit(WorldEvent::Fainted {
                            scene: id,
                            actor: a,
                            woke: true,
                        });
                    }
                }
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests;

mod visitors_and_senses;
#[cfg(test)]
use visitors_and_senses::*;

mod schedule_and_pursuit;
