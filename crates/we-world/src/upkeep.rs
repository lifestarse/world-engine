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
use we_contracts::env::{EnvPoint, WaterAt};
use we_contracts::keys::{SceneKey, SideId};
use we_contracts::scales::{CastTier, FightStatus, Light, SceneKind, SightLevel};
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
}

/// Default standing height when a body has none, m (\[NEW\] \[unverified\]).
pub const DEFAULT_HEIGHT_M: f64 = 1.7;
/// Sight of an observer whose own acuity is unknown (no body, or the senses refuse the view) for
/// the seating range (\[NEW\] \[unverified\]: normal acuity).
pub const SEAT_SIGHT: f64 = 1.0;

/// Sun elevation the constant light of a bare world stands for, degrees (\[NEW\] \[unverified\]).
const BARE_SUN_DEG: f64 = 30.0;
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

/// The sky over a point at an instant, in a world with a planet model (`Engine::outdoor_sky`).
struct OutdoorSky {
    wx: we_sim::EngineWeather,
    hour: we_environ::weather::WeatherHour,
    view: we_sky::light::SkyView,
}

/// A pursuit to open after a fight scene closed in flight (w3 8.10).
pub(crate) type Pursuit = (SiteId, PlaceId, Vec<(PersonId, Option<u64>)>);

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
            let hour = surround::sample_hour(&w, BARE_SUN_DEG);
            let out = surround::outside_point(&hour, lux, ground, None);
            s.env = Some(surround::inside_point(&out, s.light, None));
            s.outside = Some(out);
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
        let height = s
            .actors
            .values()
            .map(|a| a.sheet.height_m)
            .find(|h| h.is_finite() && *h > 0.0)
            .unwrap_or(DEFAULT_HEIGHT_M);
        let w = if water {
            self.water_of(&model, &sky.wx, (lat, lon), at, sky.view.flux_ratio, height, c)
        } else {
            None
        };
        s.env = Some(surround::inside_point(&out, s.light, w));
        s.outside = Some(out);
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

    /// The sky and the weather hour over a point of a world with a planet model. The light they give
    /// is `lux_of`.
    fn outdoor_sky(
        &self,
        model: &we_cosmos::assembly::PlanetModel,
        lat: f64,
        lon: f64,
        at: Instant,
    ) -> Result<OutdoorSky, String> {
        let wx = we_sim::EngineWeather::from_model(model, self.st.epoch);
        let hour = wx
            .hour(lat, lon, at)
            .map(|h| we_environ::weather::WeatherHour::from(&h))
            .ok_or("no weather hour")?;
        let view = we_sky::light::sky_view(&model.sky, lat, lon, self.st.epoch.seconds(at))
            .map_err(|e| e.to_string())?;
        Ok(OutdoorSky { wx, hour, view })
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
        let water = self.water_of(&model, &sky.wx, (lat, lon), at, sky.view.flux_ratio, DEFAULT_HEIGHT_M, &mut EnvCache::default());
        water?.temp_c
    }

    /// The water of a water place for the weather hour of `at` (w3 3.16), cached per hour.
    fn water_of(
        &mut self,
        model: &we_cosmos::assembly::PlanetModel,
        wx: &we_sim::EngineWeather,
        (lat, lon): (f64, f64),
        at: Instant,
        flux: f64,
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
        let temp = match we_environ::water::body_depth(&h, &law) {
            Ok(depth) if flux.is_finite() && flux > 0.0 => {
                let (start, _) = surround::temp_window(hour, depth);
                let mut rows = Vec::new();
                let mut i = start;
                let mut ok = true;
                let p = we_sky::weather::engine::WeatherPoint::new(lat, lon);
                while i <= hour {
                    let k = ((hour - i + 1) as usize).min(surround::WEATHER_CHUNK_H);
                    match wx.engine.hours(p, i, k) {
                        Ok(r) => rows.extend(r.iter().map(we_environ::weather::WeatherHour::from)),
                        Err(e) => {
                            self.gap("water.temp", e.to_string());
                            ok = false;
                            break;
                        }
                    }
                    i += k as i64;
                }
                if ok {
                    match surround::water_temp_of(&rows, depth, flux) {
                        Ok(s) => Some(s),
                        Err(e) => {
                            self.gap("water.temp", e);
                            None
                        }
                    }
                } else {
                    None
                }
            }
            Ok(_) => {
                self.gap("water.temp", "no stellar flux");
                None
            }
            Err(code) => {
                self.gap("water.temp", code);
                None
            }
        };
        let w = surround::water_here(&h, temp.as_ref(), height, &law);
        if w.is_none() {
            self.gap("water.hydro", "no water at the point");
        }
        c.water = w.clone();
        w
    }

    /// Seats the cast of a scene (w3 3.3 `stage_seat.seat`): relation by sides or society stance
    /// (one direction is enough for Apart), groups as far apart as they still see each other at
    /// Figure level in the light of the place.
    pub(crate) fn seat_cast(
        &mut self,
        spec: &SceneSpec,
        env: Option<&EnvPoint>,
        side_m: f64,
    ) -> BTreeMap<ActorId, (Xy, f64)> {
        let seats: Vec<Seat> = spec
            .cast
            .iter()
            .map(|c| Seat {
                actor: c.actor,
                side: c.side.map(|x| x.0),
                fixed: c.at_m,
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

    /// Rebuilds the fight sheets from the bodies after the body tick (w3 3.15
    /// `sync_fight_sheets`): blood, wounds and consciousness from the body, the fight's own
    /// conditions kept, the under / drowned / fainted flags by the body. The fight's body state
    /// (`ActorSheet.body`) is the fight's port's alone: `KernelPorts.water_breath_elsewhere` keeps
    /// the breath in water of a fighter with a world body off its clock, so nothing is cleared
    /// here. A fighter without a world body (a beast) has no other owner of his state: the fight's
    /// own sheet and statuses stand, Under included, which the port sets and clears. So do those of
    /// a fighter who left the scene: he is `Fled` in the fight as he was when he left, and what
    /// becomes of his body elsewhere is no loss of this fight.
    pub(crate) fn sync_fight_sheets(&self, run: &mut SceneRun, at: Instant) {
        let scene = &mut run.scene;
        let Some(f) = scene.fight.as_mut() else {
            return;
        };
        let ids: Vec<ActorId> = f
            .bodies
            .keys()
            .copied()
            .filter(|a| scene.actors.contains_key(a))
            .collect();
        for a in ids {
            let body = a
                .person()
                .and_then(|p| self.st.people.get(p).map(|x| (p, x)))
                .and_then(|(p, x)| x.body.as_ref().map(|b| (p, b)));
            let Some((pid, b)) = body else {
                continue;
            };
            let Some(old) = f.bodies.get(&a).cloned() else {
                continue;
            };
            let ctx = self.st.step_ctx(pid, at);
            let fresh = b.actor_sheet(&ctx, &self.or.body);
            let mut new = old.clone();
            if b.blood.lost_l.is_finite() {
                new.blood_lost_l = b.blood.lost_l.max(0.0);
            }
            new.wounds = b.wounds.iter().map(we_contracts::body::Wound::from).collect();
            new.conditions = faint::merge_conditions(
                faint::body_conditions(&fresh, b.vit.loc_cause.is_some()),
                &old.conditions,
            );
            let dr = faint::drowned(
                b.vit.alive,
                b.vit.death_cause,
                b.vit.death_reported,
                b.water.in_water,
            );
            let fl = faint::flags(
                b.vit.alive,
                b.vit.loc_cause,
                b.water.in_water,
                b.water.head == HeadPos::Under,
                dr,
            );
            let mut status = f.status.remove(&a).unwrap_or_default();
            faint::apply_flags(&mut status, &mut new.conditions, fl);
            if !status.is_empty() {
                f.status.insert(a, status);
            }
            if let Some(x) = scene.actors.get_mut(&a) {
                x.sheet = new.clone();
            }
            f.bodies.insert(a, new);
        }
    }

    /// World arrivals at a scene place (w3 3.14, 8.8): somebody the world now places here who
    /// is not known to the scene comes in through the door, or waits at a closed door for
    /// `guest_wait` moments (`AtDoor{waited} -> In | Gone`); the door opened lets him in.
    pub(crate) fn arrivals(&mut self, id: SceneId) {
        if !self.cfg.scene.visitors {
            return;
        }
        let Some(run) = self.scenes.get(&id) else {
            return;
        };
        let (site, place) = (run.site, run.spec.place);
        let open = run.scene.door_xy.is_none() || run.scene.door_open;
        let mut known: BTreeSet<ActorId> = run.world_seen.clone();
        known.extend(run.scene.actors.keys().copied());
        known.extend(run.at_door.keys().copied());
        let waiting: Vec<(ActorId, u32)> = run.at_door.iter().map(|(a, w)| (*a, *w)).collect();
        let room = AUTO_CAST_MAX.saturating_sub(run.scene.actors.len());
        let here = |e: &Self, pid: PersonId| {
            e.st.people.get(pid).is_some_and(|p| {
                p.core.alive && p.body.is_some() && p.scene_held.is_none() && p.core.site == site
            }) && e.st.whereabouts.place_of(ActorId::Person(pid)) == Some(place)
        };
        let new: Vec<PersonId> = self
            .st
            .people
            .iter()
            .map(|(pid, _)| pid)
            .filter(|pid| !known.contains(&ActorId::Person(*pid)) && here(self, *pid))
            .take(room)
            .collect();
        let called: BTreeSet<ActorId> = run.called.clone();
        let cast: Vec<PersonId> = run.cast_persons();
        let mut events = Vec::new();
        let mut admit = Vec::new();
        let mut gone = Vec::new();
        let mut kept = Vec::new();
        for (a, w) in waiting {
            let Some(pid) = a.person() else { continue };
            let wait_max = self.patience(pid, &cast);
            if !here(self, pid) {
                gone.push((a, w));
            } else if open || called.contains(&a) {
                admit.push((a, w));
            } else if w + 1 >= wait_max {
                gone.push((a, w + 1));
            } else {
                kept.push((a, w + 1));
            }
        }
        for pid in new {
            let a = ActorId::Person(pid);
            if open {
                admit.push((a, 0));
            } else {
                kept.push((a, 0));
                events.push((a, "at_door", 0));
            }
        }
        // A knock (w3 8.8): who waits at the closed door is heard by the people inside as a
        // noise from him; a controller can then speak to him through the door.
        let knocks: Vec<ActorId> = events.iter().map(|e| e.0).collect();
        if !knocks.is_empty() {
            let inside: BTreeSet<PersonId> = self
                .scenes
                .get(&id)
                .map(|r| {
                    r.scene
                        .present()
                        .into_iter()
                        .filter_map(|a| a.person())
                        .collect()
                })
                .unwrap_or_default();
            for s in self.sessions.values_mut() {
                if !inside.contains(&s.person) {
                    continue;
                }
                for k in &knocks {
                    s.inbox.heard.push(crate::scene::HeardRaw {
                        from: Some(*k),
                        item: we_contracts::control::HeardItem {
                            from: None,
                            level: we_contracts::scales::HearLevel::Noise,
                            act: None,
                            text: None,
                            lang: None,
                            sound: Some(we_contracts::scales::SoundKind::Other),
                            bearing: None,
                            volume: None,
                            to_me: false,
                        },
                    });
                }
            }
        }
        if let Some(run) = self.scenes.get_mut(&id) {
            run.at_door.clear();
            run.called.clear();
            for (a, w) in &kept {
                run.at_door.insert(*a, *w);
            }
            for (a, _) in &gone {
                run.world_seen.insert(*a);
            }
        }
        for (a, w) in gone {
            events.push((a, "gone", w));
        }
        for (a, w) in admit {
            let Some(pid) = a.person() else { continue };
            match self.admit(id, pid) {
                Ok(()) => {
                    if let Some(run) = self.scenes.get_mut(&id) {
                        run.visitors.insert(a);
                        run.world_seen.insert(a);
                        run.greet.insert(a);
                    }
                    events.push((a, "in", w));
                }
                Err(e) => {
                    if let Some(run) = self.scenes.get_mut(&id) {
                        run.world_seen.insert(a);
                    }
                    self.gap("world.scene.visitor", e.to_string());
                }
            }
        }
        for (a, state, waited) in events {
            self.emit(WorldEvent::Visitor {
                scene: id,
                actor: a,
                state: state.to_string(),
                waited,
            });
        }
    }

    /// The acuity of a person for the seating; None when his senses are unknown.
    pub(crate) fn seat_sight(&self, pid: PersonId) -> Option<f64> {
        self.person_senses(pid)
            .map(|s| s.sight)
            .filter(|x| x.is_finite() && *x >= 0.0)
    }

    /// The senses of a person (s08 3.9 senses_of): age, blood alcohol, pain, fatigue, sleep,
    /// blood-loss shock, the head under water and the wounded eyes and ears (s06 3.12) of the body;
    /// None without a body or when the senses refuse the view. The percepts of a running scene
    /// (we-links `perception`) do not use them: they take normal acuity and the hearing loss of the
    /// body profile (w3 3.6.3, OPEN in requests/we-world.md).
    pub(crate) fn person_senses(&self, pid: PersonId) -> Option<we_contracts::perception::Senses> {
        let p = self.st.people.get(pid)?;
        let b = p.body.as_ref()?;
        let ctx = self.st.step_ctx(pid, self.st.now);
        let nv = b.needs_view(&ctx, &self.or.body);
        let view = we_contracts::perception::SensesBodyView {
            bac_g_l: Some(b.intox.bac_g_l).filter(|x| x.is_finite()),
            pain: Some(b.pain).filter(|x| x.is_finite()).map(we_body::pain::pain01),
            arousal: Some(0.0),
            asleep: Some(b.asleep()),
            age_years: Some(p.core.age_years(self.st.now)).filter(|x| x.is_finite()),
            fatigue: Some(f64::from(nv.exhausted.min(3)) / 3.0),
            // A wound has a part, not a side of the head: no eye is reported on its own.
            part_functions: Some(sense_functions(&b.wounds)),
            submerged: Some(
                b.water.in_water && b.water.head == we_body::types::HeadPos::Under,
            ),
            // w3 3.6.3: the shock of the blood-loss share alone (class 2 begins at the 0.15 of
            // the kernel's vital_status), not the cold shock.
            shock: Some(
                we_body::bleeding::shock_class_of(b.blood.lost_l, b.blood_volume_l()) >= 2,
            ),
            ..Default::default()
        };
        we_perception::senses::observer::senses_of(
            &view,
            &we_perception::senses::observer::SenseTraits::default(),
            None,
        )
        .ok()
    }

    /// Outdoor light at a site, lx (w1 3.27 lux_at): sun, moons and stars under the cloud and fog of
    /// the hour, or the constant light of a bare world (`WorldOracles::bare_lux`). The scene
    /// environment, the observation, the acts and the roads all take their light from here
    /// (DECISIONS 25). None = unknown.
    pub(crate) fn lux_of(&self, site: SiteId, at: Instant) -> Option<f64> {
        we_sim::sky::lux_at(&self.st, &self.or, site, at)
    }

    /// How many moments a visitor waits at a closed door (w3 8.8, \[NEW\] derived instead of the
    /// fixed `guest_wait`): the configured wait, one more for somebody with a tie to a person
    /// inside (he knows they are in), one less when his own needs press (hunger, thirst or sleep
    /// at the strong sheet level or worse); at least one moment.
    pub(crate) fn patience(&self, visitor: PersonId, inside: &[PersonId]) -> u32 {
        let base = self.cfg.scene.guest_wait.max(1);
        let Some(p) = self.st.people.get(visitor) else {
            return base;
        };
        let tie = inside.iter().any(|o| {
            p.core.head == Some(*o)
                || self.st.people.get(*o).is_some_and(|x| {
                    x.core.head == Some(visitor)
                        || (x.core.head.is_some() && x.core.head == p.core.head)
                })
                || self.st.ties.get(visitor, *o).is_some()
        });
        let pressed = p.body.as_ref().is_some_and(|b| {
            let ctx = self.st.step_ctx(visitor, self.st.now);
            let nv = b.needs_view(&ctx, &self.or.body);
            nv.food_level.max(nv.water_level).max(nv.sleep_level) >= 2
        });
        let w = base + u32::from(tie);
        if pressed {
            w.saturating_sub(1).max(1)
        } else {
            w
        }
    }

    /// Who leaves a non-fight scene by schedule this moment (w3 3.14): a non-lead, able,
    /// awake member whose shift (with the road to work) is due, unless the scene is at his
    /// workplace. He goes to the street.
    pub(crate) fn schedule_leavers(&self, run: &SceneRun, at: Instant) -> Vec<(ActorId, PlaceId)> {
        let mut out = Vec::new();
        if !self.cfg.scene.leave_by_schedule || run.spec.kind.has_fight_order() {
            return out;
        }
        let Some(g) = self.graphs.get(&run.site) else {
            return out;
        };
        let street = if g.street != run.spec.place {
            g.street
        } else {
            return out;
        };
        let leads: BTreeSet<ActorId> = run
            .spec
            .cast
            .iter()
            .filter(|c| c.tier == CastTier::Lead)
            .map(|c| c.actor)
            .collect();
        let cal = we_sim::time::week_calendar(self.seed);
        // The outside the roads to work are walked in: the scene's own outside point, built once a
        // minute (`refresh_env`). A scene without one reads the site, once for everybody.
        let outside = OnceCell::new();
        let read_outside = || {
            outside.get_or_init(|| match &run.scene.outside {
                Some(e) => e.body_env(None),
                None => we_sim::sky::outside_body_env(&self.st, &self.or, run.site, at),
            })
        };
        for a in run.scene.present() {
            if leads.contains(&a) {
                continue;
            }
            let Some(x) = run.scene.actors.get(&a) else {
                continue;
            };
            if !x.able() || x.asleep {
                continue;
            }
            let Some(pid) = a.person() else { continue };
            let Some(p) = self.st.people.get(pid) else {
                continue;
            };
            let Some(job) = p.econ.job.as_ref().filter(|j| j.employed()) else {
                continue;
            };
            if job.place == Some(run.spec.place) {
                continue;
            }
            let Some(shift) = job.shift.as_ref() else {
                continue;
            };
            let lt = self.st.clock_of(pid).local(at);
            if !cal.is_workday(lt.day, job.workdays) {
                continue;
            }
            let due = |road: u32| {
                stage::schedule_due(lt.minute, shift.start, shift.end, road, lt.day_minutes)
            };
            // Inside the shift he is due whatever the road, so it is not asked for.
            let is_due = due(0)
                || due(we_sim::agents::road_lead_in(
                    &self.st,
                    &self.or,
                    pid,
                    at,
                    read_outside,
                ));
            // Who cannot walk goes nowhere, as in the daily commute (DECISIONS.md 54). Asked last:
            // it reads the whole body, and in most moments nobody is due.
            if is_due && !self.cannot_walk(a, at) {
                out.push((a, street));
            }
        }
        out
    }

    /// The day of a person cut into scenes (w3 3.17 `plan_day`): the blocks of the job's day,
    /// a meal or a rest inserted when hungry or tired.
    pub fn day_plan(&self, pid: PersonId) -> Vec<PlannedScene> {
        let Some(p) = self.st.people.get(pid) else {
            return Vec::new();
        };
        let now = self.st.now;
        let lt = self.st.clock_of(pid).local(now);
        let cal = we_sim::time::week_calendar(self.seed);
        let job = p.econ.job.as_ref().filter(|j| j.employed());
        let workday = job.is_some_and(|j| cal.is_workday(lt.day, j.workdays));
        let shift = job.and_then(|j| j.shift.as_ref()).map(|s| (s.start, s.end));
        let road = we_sim::agents::road_lead(&self.st, &self.or, pid, now);
        // The blocks from the life agent's schedule (we-mind schedule_window over the day, in
        // standard minutes), with the road around work; the job rule is the fallback.
        let dm = lt.day_minutes.max(1);
        let to_std = |m: u32| (u64::from(m) * 1440 / u64::from(dm)).min(1439) as u16;
        let shift_std = shift.map(|(s, e)| (to_std(s), to_std(e)));
        let rows: Vec<stage::BlockKind> = (0..dm.div_ceil(stage::SCHEDULE_STEP_MIN))
            .map(|i| {
                let m = i * stage::SCHEDULE_STEP_MIN;
                stage::role_block(&we_mind::schedule_window(to_std(m), shift_std, workday))
            })
            .collect();
        let blocks = if rows.is_empty() {
            stage::day_blocks(shift, workday, road, lt.day_minutes)
        } else {
            stage::schedule_blocks(&rows, stage::SCHEDULE_STEP_MIN, road, dm)
        };
        let (hunger, tired) = p
            .body
            .as_ref()
            .map(|b| {
                let ctx = self.st.step_ctx(pid, now);
                let nv = b.needs_view(&ctx, &self.or.body);
                (
                    (nv.hunger_pm / 1000.0).clamp(0.0, 1.0),
                    (nv.sleepy_pm / 1000.0).clamp(0.0, 1.0),
                )
            })
            .unwrap_or((0.0, 0.0));
        stage::plan_day(lt.day.0, &blocks, hunger, tired, &self.cfg.scene)
    }

    /// Opens the planned scene of the block a free person is in now (w3 3.17): the rest of the
    /// block at the person's place, the lead with up to `max_second` seconds (first those the
    /// lead has a tie with, then by id) and the others there as crowd. Ok(None) when the person
    /// is held, dead or nowhere.
    ///
    /// This is an input: it is logged as [`WorldEvent::PlannedRequested`] so that replay
    /// re-opens the same scene.
    pub fn open_planned(&mut self, pid: PersonId) -> Result<Option<SceneId>, SceneError> {
        self.refuse_if_degraded().map_err(SceneError::Commit)?;
        self.emit(WorldEvent::PlannedRequested { person: pid });
        self.open_planned_inner(pid)
    }

    /// [`Engine::open_planned`] without the input row (the hour-grid hook and replay).
    pub(crate) fn open_planned_inner(
        &mut self,
        pid: PersonId,
    ) -> Result<Option<SceneId>, SceneError> {
        let Some(p) = self.st.people.get(pid) else {
            return Err(SceneError::Spec(format!("unknown person {pid:?}")));
        };
        if !p.core.alive || p.body.is_none() || p.scene_held.is_some() {
            return Ok(None);
        }
        let site = p.core.site;
        let Some(place) = self.st.whereabouts.place_of(ActorId::Person(pid)) else {
            return Ok(None);
        };
        if self
            .graphs
            .get(&site)
            .and_then(|g| g.place(place))
            .is_none()
        {
            return Ok(None);
        }
        let now = self.st.now;
        let lt = self.st.clock_of(pid).local(now);
        let plan = self.day_plan(pid);
        let day = lt.day.0;
        self.emit(WorldEvent::DayPlanned {
            person: pid,
            day,
            scenes: plan.len() as u32,
        });
        let minute = lt.minute;
        let Some(ps) = plan
            .iter()
            .find(|s| s.start_min <= minute && minute < s.start_min + s.minutes)
            .cloned()
        else {
            return Ok(None);
        };
        let left = ps.start_min + ps.minutes - minute;
        let step = ps.step_min.max(1);
        let cap = match ps.kind {
            stage::BlockKind::Road => self.cfg.scene.max_road,
            stage::BlockKind::Sleep => self.cfg.scene.max_sleep,
            _ => self.cfg.scene.default_max,
        };
        let ps = PlannedScene {
            minutes: left,
            max_moments: cap.min(left.div_ceil(step)).max(1),
            ..ps
        };
        // Cast tiers: lead, seconds, crowd.
        let mut others: Vec<(bool, PersonId)> = self
            .st
            .people
            .iter()
            .filter(|(o, x)| {
                *o != pid
                    && x.core.alive
                    && x.body.is_some()
                    && x.scene_held.is_none()
                    && x.core.site == site
                    && self.st.whereabouts.place_of(ActorId::Person(*o)) == Some(place)
            })
            .map(|(o, _)| (self.st.ties.get(pid, o).is_none(), o))
            .collect();
        others.sort();
        let role = |p: PersonId, tier: CastTier| CastRole {
            actor: ActorId::Person(p),
            tier,
            side: None::<SideId>,
            group: None,
            at_m: None,
            face_deg: None,
        };
        let mut cast = vec![role(pid, CastTier::Lead)];
        for (i, (_, o)) in others.iter().take(AUTO_CAST_MAX - 1).enumerate() {
            let tier = if i < self.cfg.scene.max_second as usize {
                CastTier::Second
            } else {
                CastTier::Crowd
            };
            cast.push(role(*o, tier));
        }
        let key = SceneKey::new(format!("plan.{}.p{}", ps.key.replace(':', "."), pid.0))
            .map_err(|e| SceneError::Spec(e.to_string()))?;
        let spec = SceneSpec {
            key,
            kind: SceneKind::Daily,
            place,
            start: now,
            step: Span::minutes(i64::from(step)),
            cast,
            ends: stage::planned_ends(&ps, &self.cfg.scene),
            max_moments: ps.max_moments.max(self.cfg.scene.min_moments),
            beats: Vec::new(),
        };
        self.open_scene_inner(spec, Some(format!("plan.{}", ps.kind.key())))
            .map(Some)
    }

    /// The hour-grid hook of day-plan scenes: every controlled, free person gets the scene of
    /// the block he is in.
    pub(crate) fn day_scenes(&mut self) {
        if !self.cfg.scene.day_scenes {
            return;
        }
        let who: Vec<PersonId> = self
            .sessions
            .values()
            .filter(|s| !s.autopilot && !s.died)
            .map(|s| s.person)
            .collect();
        for pid in who {
            if let Err(e) = self.open_planned_inner(pid) {
                self.gap("world.scene.plan", e.to_string());
            }
        }
    }

    /// The pursuit after a fight that ended in flight (w3 8.10): those who fled (side 1) and the
    /// able fighters of the other sides (side 2) at the same place.
    pub(crate) fn pursuit_of(&self, run: &SceneRun) -> Option<Pursuit> {
        if !self.cfg.auto_scenes || run.spec.kind != SceneKind::Fight {
            return None;
        }
        let f = run.scene.fight.as_ref()?;
        let fled: Vec<ActorId> = f
            .bodies
            .keys()
            .copied()
            .filter(|a| f.has_status(*a, FightStatus::Fled))
            .filter(|a| run.scene.actors.get(a).is_some_and(|x| x.alive))
            .collect();
        if fled.is_empty() {
            return None;
        }
        let fled_sides: BTreeSet<_> = fled.iter().filter_map(|a| f.sides.get(a)).collect();
        let chasers: Vec<ActorId> = run
            .scene
            .present()
            .into_iter()
            .filter(|a| !fled.contains(a))
            .filter(|a| f.sides.get(a).is_some_and(|s| !fled_sides.contains(s)))
            .filter(|a| run.scene.actors.get(a).is_some_and(|x| x.able()))
            .collect();
        if chasers.is_empty() {
            return None;
        }
        let mut cast: Vec<(PersonId, Option<u64>)> = Vec::new();
        for a in fled.iter().chain(chasers.iter()).take(AUTO_CAST_MAX) {
            if let Some(p) = a.person() {
                cast.push((p, Some(if fled.contains(a) { 1 } else { 2 })));
            }
        }
        (cast.len() >= 2).then_some((run.site, run.spec.place, cast))
    }

    /// Opens the pursuit scene (`fight.fled`) once the fight scene has released its cast.
    pub(crate) fn open_pursuit(&mut self, p: Pursuit) {
        let (site, place, cast) = p;
        let now = self.st.now;
        let cast: Vec<(PersonId, Option<u64>)> = cast
            .into_iter()
            .filter(|(pid, _)| {
                self.st.people.get(*pid).is_some_and(|x| {
                    x.core.alive
                        && x.body.is_some()
                        && x.scene_held.is_none()
                        && x.core.site == site
                })
            })
            .collect();
        if cast.len() < 2 || cast.iter().all(|c| c.1 == cast[0].1) {
            return;
        }
        let Ok(key) = SceneKey::new(format!("auto.chase.m{}.p{}", now.minute().0, cast[0].0 .0))
        else {
            return;
        };
        let roles: Vec<CastRole> = cast
            .iter()
            .map(|(p, side)| CastRole {
                actor: ActorId::Person(*p),
                tier: CastTier::Lead,
                side: side.map(SideId),
                group: None,
                at_m: None,
                face_deg: None,
            })
            .collect();
        let spec = SceneSpec {
            key,
            kind: SceneKind::Chase,
            place,
            start: now,
            step: SceneSpec::default_step(SceneKind::Chase),
            cast: roles,
            ends: Vec::new(),
            max_moments: self.cfg.scene.auto_max_moments,
            beats: Vec::new(),
        };
        if let Err(e) = self.open_scene_inner(spec, Some("fight.fled".into())) {
            self.gap("world.scene.auto", e.to_string());
        }
    }
}

/// The functions of eyes, ears and head left by the wounds (w3 3.6.3 `part_functions`); wounds
/// that do not fit the schema are skipped.
fn sense_functions(
    wounds: &[we_body::types::Wound],
) -> we_contracts::perception::SensesPartFunctions {
    let fit: Vec<we_body::types::Wound> =
        wounds.iter().filter(|w| w.fits_schema()).cloned().collect();
    let f = we_body::injury::part_functions(&fit);
    we_contracts::perception::SensesPartFunctions {
        eyes: Some(f.eyes),
        ears: Some(f.ears),
        head: Some(f.head),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::engine::StopReason;
    use crate::scene::fixture::{bare, lame_leg, open, open_with_step, people};
    use crate::ControlMode;
    use we_contracts::genesis::GenesisSpec;
    use we_core::id::{EventSeq, WorldSeed};
    use we_core::record::MemStore;
    use we_sim::SimEvent;

    #[test]
    fn a_visitor_waits_at_a_closed_door_and_goes() {
        let mut e = bare(61, 5, |c| c.scene.guest_wait = 2);
        let p = people(&e);
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let place = e.scenes[&id].spec.place;
        {
            let run = e.scenes.get_mut(&id).unwrap();
            run.scene.door_xy = Some(Xy { x: 0.0, y: 1.0 });
            run.scene.door_open = false;
            run.world_seen.remove(&ActorId::Person(p[2]));
        }
        crate::engine::put(&mut e.st, ActorId::Person(p[2]), place);
        let wait = e.patience(p[2], &[p[0], p[1]]);
        assert!((1..=3).contains(&wait));
        e.arrivals(id);
        assert_eq!(e.scenes[&id].at_door.get(&ActorId::Person(p[2])), Some(&0));
        for w in 1..wait {
            e.arrivals(id);
            assert_eq!(e.scenes[&id].at_door.get(&ActorId::Person(p[2])), Some(&w));
        }
        e.arrivals(id);
        assert!(e.scenes[&id].at_door.is_empty());
        assert!(e.scenes[&id].world_seen.contains(&ActorId::Person(p[2])));
        // The door opened: the next arrival comes straight in as a visitor.
        e.scenes.get_mut(&id).unwrap().scene.door_open = true;
        e.scenes
            .get_mut(&id)
            .unwrap()
            .world_seen
            .remove(&ActorId::Person(p[3]));
        crate::engine::put(&mut e.st, ActorId::Person(p[3]), place);
        e.arrivals(id);
        let run = &e.scenes[&id];
        assert!(run.visitors.contains(&ActorId::Person(p[3])));
        assert!(run.scene.actors.contains_key(&ActorId::Person(p[3])));
        assert_eq!(e.st.people.get(p[3]).unwrap().scene_held, Some(id));
    }

    #[test]
    fn a_visitor_called_through_the_door_comes_in_and_greets() {
        let mut e = bare(61, 5, |c| c.scene.guest_wait = 4);
        let p = people(&e);
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let place = e.scenes[&id].spec.place;
        {
            let run = e.scenes.get_mut(&id).unwrap();
            run.scene.door_xy = Some(Xy { x: 0.0, y: 1.0 });
            run.scene.door_open = false;
            run.world_seen.remove(&ActorId::Person(p[2]));
        }
        crate::engine::put(&mut e.st, ActorId::Person(p[2]), place);
        e.arrivals(id);
        let v = ActorId::Person(p[2]);
        assert!(e.scenes[&id].at_door.contains_key(&v));
        // Words addressed to him through the closed door (w3 8.8).
        {
            let mut run = e.scenes.remove(&id).unwrap();
            let mut inbox = BTreeMap::new();
            let text = we_contracts::perception::SpeechText("Come in".into());
            e.utter(
                &mut run,
                id,
                ActorId::Person(p[0]),
                &text,
                we_contracts::scales::Volume::Normal,
                we_contracts::scales::SpeechAct::Call,
                Some(v),
                &mut inbox,
            );
            assert!(run.called.contains(&v));
            e.scenes.insert(id, run);
        }
        e.arrivals(id);
        let run = &e.scenes[&id];
        assert!(run.at_door.is_empty() && run.called.is_empty());
        assert!(run.visitors.contains(&v) && run.greet.contains(&v));
    }

    #[test]
    fn world_sides_fill_only_when_two_sides_exist() {
        let mut e = bare(63, 3, |_| {});
        let p = people(&e);
        let place = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
        let now = e.st.now;
        let mk = |sides: [Option<u64>; 2]| SceneSpec {
            key: SceneKey::new("t.sides").unwrap(),
            kind: SceneKind::Fight,
            place,
            start: now,
            step: Span::seconds(3),
            cast: (0..2)
                .map(|i| CastRole {
                    actor: ActorId::Person(p[i]),
                    tier: CastTier::Lead,
                    side: sides[i].map(SideId),
                    group: None,
                    at_m: None,
                    face_deg: None,
                })
                .collect(),
            ends: vec![],
            max_moments: 5,
            beats: vec![],
        };
        let given = mk([Some(1), Some(2)]);
        assert_eq!(e.with_world_sides(given.clone()), given);
        // One country, no units: no second side, the roles stay as they were.
        let none = mk([None, None]);
        for q in &p[..2] {
            assert!(e.st.people.get(*q).unwrap().ext.squad.is_none());
        }
        assert_eq!(e.with_world_sides(none.clone()), none);
        // Two units: two world sides, ids after the given ones, in key order.
        for (q, unit) in [(p[0], "u.alpha"), (p[1], "u.beta")] {
            e.st.people.get_mut(q).unwrap().ext.squad = Some(we_sim::polity::SquadMembership {
                unit: unit.into(),
                rank: we_sim::polity::Rank::Private,
                leader: q,
                enemy: we_core::id::PolityId(9),
                kit: false,
            });
        }
        let out = e.with_world_sides(none.clone());
        let sides: Vec<Option<SideId>> = out.cast.iter().map(|c| c.side).collect();
        assert_eq!(sides, vec![Some(SideId(1)), Some(SideId(2))]);
        // A given side keeps its id; the other unit gets the next one.
        let out = e.with_world_sides(mk([Some(5), None]));
        let sides: Vec<Option<SideId>> = out.cast.iter().map(|c| c.side).collect();
        assert_eq!(sides, vec![Some(SideId(5)), Some(SideId(6))]);
    }

    #[test]
    fn the_world_makes_ambient_events_at_a_scene() {
        let mut e = bare(64, 3, |_| {});
        let p = people(&e);
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let mut run = e.scenes.remove(&id).unwrap();
        let at = run.next_time();
        let (site, water) = (run.site, run.water);
        let mut c = std::mem::take(&mut run.envc);
        e.refresh_env(&mut run.scene, site, water, &mut c, at);
        assert!(
            run.scene.env.is_some(),
            "a bare world has a scene environment"
        );
        let mut inbox = BTreeMap::new();
        // The first reading only sets the state.
        e.ambient(&mut run, id, at, &mut inbox);
        assert!(!run.codes.iter().any(|k| k.starts_with("light.")));
        // Night before, day now: dawn.
        run.amb.day = Some(false);
        run.amb.rain = Some(true);
        e.ambient(&mut run, id, at, &mut inbox);
        assert!(run.codes.contains(&"light.dawn".to_string()));
        assert!(run.codes.contains(&"weather.rain_stop".to_string()));
        assert_eq!(run.amb.day, Some(true));
    }

    #[test]
    fn a_bare_scene_without_weather_or_light_has_no_env_and_says_so() {
        let gaps = |f: fn(&mut EngineConfig)| {
            let mut e = bare(67, 3, f);
            let p = people(&e);
            let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
            let s = &e.scenes[&id].scene;
            let has_env = (s.env.is_some(), s.outside.is_some());
            let about: Vec<String> = e
                .st
                .gaps
                .seen()
                .filter(|(c, _)| c.as_str() == "world.scene.env")
                .map(|(_, about)| about.unwrap_or("").to_string())
                .collect();
            (has_env, about)
        };
        let row = |about: &[&str]| about.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(gaps(|_| {}), ((true, true), row(&[])));
        assert_eq!(
            gaps(|c| c.bare_weather = None),
            ((false, false), row(&["no weather sample"]))
        );
        assert_eq!(
            gaps(|c| c.bare_lux = None),
            ((false, false), row(&["no light"]))
        );
        let mut both = gaps(|c| {
            c.bare_weather = None;
            c.bare_lux = None;
        });
        both.1.sort();
        assert_eq!(both, ((false, false), row(&["no light", "no weather sample"])));
    }

    /// On a planet a scene and a road of the same minute lie in the same light: the full sky (sun,
    /// moons, stars) under the cloud and the fog of the hour (w1 3.27).
    #[test]
    fn the_light_of_a_planet_scene_is_the_light_of_its_roads() {
        let mut e = bare(69, 3, |_| {});
        let id = open_at(&mut e, true);
        let mut run = e.scenes.remove(&id).unwrap();
        let cosmos = we_cosmos::PlanetCosmosService::new(we_cosmos::CosmosConfig {
            subdiv: 2,
            planet_cache: 2,
            card_cache: 256,
            ..we_cosmos::CosmosConfig::default()
        })
        .expect("cosmos");
        let genesis = cosmos
            .try_genesis_world(
                we_core::id::WorldSeed(1),
                &we_contracts::genesis::GenesisSpec::default(),
            )
            .expect("a genesis planet");
        let model = std::sync::Arc::new(we_cosmos::assemble(&cosmos, &genesis).expect("model"));
        let wx = we_sim::EngineWeather::from_model(&model, e.st.epoch);
        // A foggy hour under an open sky, so that the fog and not the cloud makes the light.
        let first = wx.base.weather_hour_index(e.st.now);
        let planet = &model.planet;
        let (lat, lon, hour) = (0..planet.n_cells() as u32)
            .filter_map(|i| planet.cell(i).ok())
            .filter(|c| c.land && planet.gradient(c.lat, c.lon, 1.0).is_ok())
            .find_map(|c| {
                let p = we_sky::weather::engine::WeatherPoint::new(c.lat, c.lon);
                let rows = wx.engine.hours(p, first, 120 * 24).ok()?;
                let i = rows.iter().position(|h| h.fog && h.cloud < 0.9)?;
                Some((c.lat, c.lon, first + i as i64))
            })
            .expect("a foggy hour on land");
        let place = e.st.sites.get_mut(run.site).unwrap();
        (place.lat, place.lon) = (lat, lon);
        e.or.weather = Some(std::sync::Arc::new(wx.clone()));
        e.or.model = Some(model.clone());
        // The foggy hour and the day after it: fog and clear air, sun and night.
        for i in 0..24 {
            let start = wx.base.instant_of_weather_h((hour + i) as f64).unwrap();
            let at = start.saturating_add(Span::minutes(30));
            run.scene.outside = None;
            e.refresh_env(&mut run.scene, run.site, false, &mut EnvCache::default(), at);
            let scene = run.scene.outside.as_ref().expect("an outside point").lux;
            let road = we_sim::sky::outside_body_env(&e.st, &e.or, run.site, at).lux;
            assert_eq!(Some(scene), road, "hour {i}");
            let h = wx.hour(lat, lon, at).unwrap();
            let sky =
                we_sky::light::sky_view(&model.sky, lat, lon, e.st.epoch.seconds(at)).unwrap();
            let lux = |fog: bool| we_sky::light::lux_outdoor(&sky, h.cloud, fog).unwrap();
            assert_eq!(scene, lux(h.fog), "hour {i}");
            if i == 0 {
                assert!(h.fog && scene < lux(false), "the fog dims the light");
            }
        }
    }

    /// Opens a daily scene of two people on the street or in the home of the first.
    fn open_at(e: &mut Engine<we_core::record::MemStore>, on_street: bool) -> SceneId {
        let p = people(e);
        let graph = e.graphs.values().find(|g| g.home_of.contains_key(&p[0])).unwrap();
        let place = if on_street { graph.street } else { graph.home_of[&p[0]] };
        assert!(crate::engine::put(&mut e.st, ActorId::Person(p[0]), place));
        let id = open(e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        assert_eq!(e.scenes[&id].scene.light == Light::Outdoor, on_street);
        id
    }

    #[test]
    fn rain_makes_mud_in_a_scene_only_from_the_decided_threshold() {
        use we_contracts::scales::Surface;
        // The surface outside the scene, and whether the undecided mud was reported.
        let ground = |on_street: bool, precip_mm_h: f64, mud_rain_mm: Option<f64>| {
            let mut e = bare(68, 3, |c| {
                c.bare_weather.as_mut().unwrap().precip_mm_h = precip_mm_h;
                c.sim.mud_rain_mm = mud_rain_mm;
            });
            let id = open_at(&mut e, on_street);
            let out = e.scenes[&id].scene.outside.as_ref().expect("an outside point");
            let gap = e
                .st
                .gaps
                .seen()
                .any(|(c, about)| c.as_str() == we_sim::sky::MUD_GAP && about == Some(MUD_ABOUT));
            (out.ground.surface, gap)
        };
        assert_eq!(ground(true, 3.0, None), (Surface::Dry, true));
        assert_eq!(ground(true, 0.0, None), (Surface::Dry, false), "no rain, nothing undecided");
        assert_eq!(ground(true, 3.0, Some(5.0)), (Surface::Mud, false), "9 mm in the window");
        assert_eq!(ground(true, 1.0, Some(5.0)), (Surface::Dry, false), "3 mm in the window");
        // The outside point of a room lies in the same rain, but nobody there stands on that ground.
        assert_eq!(ground(false, 3.0, None), (Surface::Dry, false), "a room has a floor");
        assert_eq!(ground(false, 3.0, Some(5.0)), (Surface::Mud, false), "the mud at the door");
    }

    #[test]
    fn frost_without_snow_in_the_window_leaves_the_snow_of_a_scene_undecided() {
        use we_contracts::scales::{Footing, Surface};
        let ground = |on_street: bool, air_c: f64, precip_mm_h: f64| {
            let mut e = bare(68, 3, |c| {
                let w = c.bare_weather.as_mut().unwrap();
                (w.air_c, w.precip_mm_h) = (air_c, precip_mm_h);
            });
            let id = open_at(&mut e, on_street);
            let out = e.scenes[&id].scene.outside.as_ref().expect("an outside point");
            let gap = e
                .st
                .gaps
                .seen()
                .any(|(c, about)| c.as_str() == we_sim::sky::SNOW_GAP && about == Some(SNOW_ABOUT));
            (out.ground.surface, out.ground.footing, gap)
        };
        let dry = (Surface::Dry, Footing::Good);
        assert_eq!(ground(true, -10.0, 0.0), (dry.0, dry.1, true), "older snow may lie");
        assert_eq!(ground(true, 10.0, 0.0), (dry.0, dry.1, false), "no sign of snow");
        let snow = (Surface::Snow, Footing::Poor, false);
        assert_eq!(ground(true, -10.0, 0.1), snow, "the snow is seen");
        assert_eq!(ground(false, -10.0, 0.0), (dry.0, dry.1, false), "a room has a floor");
    }

    #[test]
    fn the_ground_and_light_of_the_scene_set_the_seconds_of_a_step() {
        use we_contracts::scales::Surface;
        let mut e = bare(65, 3, |_| {});
        let p = people(&e);
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        e.st.people.get_mut(p[0]).and_then(|x| x.body.as_mut()).unwrap().posture =
            we_contracts::scales::Posture::Stand;
        let mut run = e.scenes.remove(&id).unwrap();
        let at = run.next_time();
        let pending = |verb: &str| crate::control::Pending {
            kind: crate::control::MenuKind::World {
                verb: verb.into(),
                target: None,
            },
            say: None,
            to: None,
        };
        let mut secs = |verb: &str, slope_deg: f64, surface: Surface, lux: f64| {
            let env = run.scene.env.as_mut().expect("a bare scene has an env");
            env.ground.slope_deg = slope_deg;
            env.ground.surface = surface;
            env.lux = lux;
            e.pending_seconds(&run, ActorId::Person(p[0]), &pending(verb), at, || unreachable!("the scene has its own point"))
        };
        let flat = secs("walk", 0.0, Surface::Dry, 1000.0);
        assert!(flat > 0.0 && flat < 60.0, "{flat}");
        for (what, s) in [
            ("hill", secs("walk", 15.0, Surface::Dry, 1000.0)),
            ("ice", secs("walk", 0.0, Surface::Ice, 1000.0)),
            ("dark", secs("walk", 0.0, Surface::Dry, 0.5)),
        ] {
            assert!(s > flat, "{what}: {s} vs {flat}");
        }
        // Hand work does not depend on the ground.
        assert_eq!(
            secs("open_door", 15.0, Surface::Ice, 1000.0),
            secs("open_door", 0.0, Surface::Dry, 1000.0)
        );
    }

    #[test]
    fn an_unfit_wound_of_a_body_held_by_a_scene_is_a_gap_of_the_world() {
        use we_core::id::WoundId;
        let mut e = bare(66, 3, |_| {});
        let p = people(&e);
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let (site, now) = (e.scenes[&id].site, e.st.now);
        let mut w = we_body::types::Wound::new(
            WoundId(3),
            we_core::scale::BodyPart::LeftArm,
            we_contracts::scales::WoundKind::Blunt,
            1,
            0.0,
            now,
        );
        // `Wound::new` clamps the severity; a stored row can carry any value.
        w.severity = 9;
        let body = e.st.people.get_mut(p[0]).and_then(|x| x.body.as_mut());
        body.unwrap().wounds.push(w);
        let settled = e.st.sites.get(site).unwrap().daily_done;
        e.run_until_decision(Span::minutes(1)).unwrap();
        assert_eq!(
            e.st.sites.get(site).unwrap().daily_done,
            settled,
            "no daily tick ran: the scene reported the gap"
        );
        let got: Vec<&str> = e
            .st
            .gaps
            .seen()
            .filter(|(c, _)| c.as_str() == we_sim::daily::WOUND_ROW_GAP)
            .filter_map(|(_, about)| about)
            .collect();
        let want = format!("{:?}:{}", ActorId::Person(p[0]), WoundId(3));
        assert_eq!(got, vec![want.as_str()]);
    }

    #[test]
    fn the_gear_of_the_cast_enters_the_scene() {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, ItemSize, PersonSlot};
        let mut e = bare(62, 3, |_| {});
        let p = people(&e);
        let me = ActorId::Person(p[0]);
        let spec = we_contracts::keys::SpecKey::new("knife").unwrap();
        let knife = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Weapon,
            spec.clone(),
            0.2,
            ItemSize::Small,
            ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: me,
            },
            Some(me),
        );
        let bag = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Misc,
            we_contracts::keys::SpecKey::new("bread").unwrap(),
            0.5,
            ItemSize::Small,
            ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: me,
            },
            Some(me),
        );
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let sc = &e.scenes[&id].scene;
        assert!(sc.actors[&me].hands.contains(&Some(knife)));
        assert!(!sc.actors[&me].hands.contains(&Some(bag)));
        assert_eq!(sc.items[&knife].holder, Some(me));
        assert_eq!(sc.items[&knife].slot, Some(PersonSlot::Hand));
        assert!(sc.items[&knife].weapon.is_some());
        assert!(sc.items[&bag].in_bag());
    }

    #[test]
    fn patience_grows_with_a_tie_and_shrinks_with_pressing_needs() {
        let e = bare(61, 5, |c| c.scene.guest_wait = 2);
        let p = people(&e);
        assert!(e.patience(p[2], &[]) >= 1);
        assert!(e.patience(p[2], &[]) <= 2);
        let with = e.patience(p[2], &[p[0], p[1], p[3], p[4]]);
        assert!(with >= e.patience(p[2], &[]));
    }

    fn wound(
        id: u64,
        part: we_core::scale::BodyPart,
        severity: u8,
        at: Instant,
    ) -> we_body::types::Wound {
        let kind = we_contracts::scales::WoundKind::Blunt;
        we_body::types::Wound::new(we_core::id::WoundId(id), part, kind, severity, 0.0, at)
    }

    #[test]
    fn wounds_of_the_head_set_the_functions_of_the_senses() {
        use we_core::scale::BodyPart;
        let f = sense_functions(&[]);
        assert_eq!((f.eyes, f.ears, f.head), (Some(1.0), Some(1.0), Some(1.0)));
        let at = Instant::ZERO;
        let f = sense_functions(&[wound(1, BodyPart::Head, 4, at)]);
        assert_eq!((f.eyes, f.ears, f.head), (Some(0.2), Some(0.2), Some(0.2)));
        // The neck carries the head but not the eyes and ears.
        let f = sense_functions(&[wound(1, BodyPart::Neck, 4, at)]);
        assert_eq!((f.eyes, f.ears, f.head), (Some(1.0), Some(1.0), Some(0.2)));
    }

    #[test]
    fn a_head_wound_lowers_the_sight_for_the_seating() {
        use we_core::scale::BodyPart;
        let mut e = bare(7, 4, |_| {});
        let p = people(&e);
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let spec = e.scenes[&id].spec.clone();
        let now = e.st.now;
        let ctx = e.st.step_ctx(p[0], now);
        let set = |e: &mut Engine<MemStore>, wounds: Vec<we_body::types::Wound>| {
            let b = e.st.people.get_mut(p[0]).unwrap().body.as_mut().unwrap();
            b.wake(
                we_body::types::Cause::Sound,
                &ctx,
                &e.or.body,
                &mut Vec::new(),
            );
            assert!(!b.asleep());
            b.wounds = wounds;
        };
        let gaps = |e: &Engine<MemStore>| {
            e.st.gaps
                .seen()
                .filter(|(c, _)| c.as_str() == "seat.wound")
                .map(|(_, about)| about.unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        set(&mut e, Vec::new());
        let healthy = e.seat_sight(p[0]).unwrap();
        assert!(healthy > 0.0);
        set(&mut e, vec![wound(1, BodyPart::Head, 4, now)]);
        let hurt = e.seat_sight(p[0]).unwrap();
        assert!(
            (hurt - 0.2 * healthy).abs() < 1e-12,
            "healthy {healthy}, hurt {hurt}"
        );
        e.seat_cast(&spec, None, 30.0);
        assert!(gaps(&e).is_empty(), "a well-formed wound is no gap");
        // A stored row outside the schema does not blind him; the seating reports it.
        let mut bad = wound(2, BodyPart::Head, 1, now);
        bad.severity = 9;
        set(&mut e, vec![bad.clone()]);
        assert_eq!(e.seat_sight(p[0]), Some(healthy));
        e.seat_cast(&spec, None, 30.0);
        let one = gaps(&e);
        assert_eq!(one.len(), 1, "{one:?}");
        assert!(one[0].contains(&format!("{:?}", p[0])), "{one:?}");
        // A second person hurt the same way is reported too, by his own id; the first is not
        // repeated.
        let b = e.st.people.get_mut(p[1]).unwrap().body.as_mut().unwrap();
        b.wounds = vec![bad];
        e.seat_cast(&spec, None, 30.0);
        let two = gaps(&e);
        assert_eq!(two.len(), 2, "{two:?}");
        for who in &p[..2] {
            let id = format!("{who:?}");
            assert!(two.iter().any(|g| g.contains(&id)), "{id}: {two:?}");
        }
    }

    /// The seating takes its acuity from the same senses the observation uses: a drunk sees worse,
    /// a sleeper sees nothing, and without a body both are unknown.
    #[test]
    fn the_seat_sight_is_the_sight_of_the_persons_senses() {
        let mut e = bare(61, 2, |_| {});
        let p = people(&e)[0];
        let sober = e.person_senses(p).unwrap();
        assert!(sober.sight > 0.0 && sober.smell > 0.0);
        assert_eq!(e.seat_sight(p), Some(sober.sight));

        e.st.people.get_mut(p).unwrap().body.as_mut().unwrap().intox.bac_g_l = 2.0;
        let drunk = e.seat_sight(p).unwrap();
        assert!(drunk < sober.sight, "{drunk} < {}", sober.sight);

        let ctx = e.st.step_ctx(p, e.st.now);
        let mut ev = Vec::new();
        let body = e.st.people.get_mut(p).unwrap().body.as_mut().unwrap();
        body.fall_asleep(Some(60.0), None, &ctx, &mut ev);
        assert_eq!(e.seat_sight(p), Some(0.0));

        e.st.people.get_mut(p).unwrap().body = None;
        assert!(e.person_senses(p).is_none());
        assert_eq!(e.seat_sight(p), None);
    }

    /// A head wound takes the eyes and ears by its severity (s06 3.12: 4 leaves a fifth, 5 nothing),
    /// for the seating and for the traces alike; a wound elsewhere takes neither.
    #[test]
    fn a_head_wound_takes_the_sight_and_hearing_of_the_persons_senses() {
        use we_body::types::Wound;
        use we_contracts::scales::{Channel, WoundKind};
        use we_core::id::WoundId;
        use we_core::scale::BodyPart;
        use we_perception::senses::{perceive_traces, TraceAt};
        let mut e = bare(61, 2, |_| {});
        let p = people(&e)[0];
        let now = e.st.now;
        let mark = [TraceAt {
            key: we_contracts::keys::TraceKey::new("lock_scratches").unwrap(),
            channel: Channel::Sight,
            fresh: 1.0,
        }];
        let sees_mark = |s: &we_contracts::perception::Senses| {
            !perceive_traces(s, Some(10_000.0), &mark).is_empty()
        };
        let whole = e.person_senses(p).unwrap();
        assert!(whole.sight > 0.0 && whole.hearing > 0.0 && sees_mark(&whole));

        let mut wounded = |part: BodyPart, severity: u8| {
            let w = Wound::new(WoundId(1), part, WoundKind::Blunt, severity, 0.0, now);
            e.st.people.get_mut(p).unwrap().body.as_mut().unwrap().wounds = vec![w];
            let s = e.person_senses(p).unwrap();
            assert_eq!(e.seat_sight(p), Some(s.sight));
            s
        };
        let leg = wounded(BodyPart::LeftLeg, 4);
        assert_eq!((leg.sight, leg.hearing), (whole.sight, whole.hearing));
        let hurt = wounded(BodyPart::Head, 4);
        assert!(
            (hurt.sight - whole.sight * 0.2).abs() < 1e-12,
            "{} of {}",
            hurt.sight,
            whole.sight
        );
        assert!(hurt.hearing < whole.hearing);
        let blind = wounded(BodyPart::Head, 5);
        assert_eq!((blind.sight, blind.hearing), (0.0, 0.0));
        assert!(!sees_mark(&blind));
    }

    /// w3 3.6.3: a person in blood-loss shock sees half as sharply and hears 10 dB worse, for the
    /// seating and for the traces alike; a loss below the shock share takes neither.
    #[test]
    fn blood_loss_shock_halves_the_sight_and_dulls_the_hearing_of_the_persons_senses() {
        use we_perception::senses::observer::{SHOCK_LOSS_DB, SHOCK_SIGHT};
        let mut e = bare(61, 2, |_| {});
        let p = people(&e)[0];
        let whole = e.person_senses(p).unwrap();
        let whole_loss = whole.hearing_loss_db.unwrap();
        assert!(whole.sight > 0.0);

        let mut bled = |share: f64| {
            let b = e.st.people.get_mut(p).unwrap().body.as_mut().unwrap();
            b.blood.lost_l = share * b.blood_volume_l();
            let s = e.person_senses(p).unwrap();
            assert_eq!(e.seat_sight(p), Some(s.sight));
            s
        };
        assert_eq!(bled(0.1), whole);
        // Shock (0.2) and the unconscious share (0.4) alike.
        for share in [0.2, 0.42] {
            let s = bled(share);
            assert!(
                (s.sight - whole.sight * SHOCK_SIGHT).abs() < 1e-12,
                "{share}: {} of {}",
                s.sight,
                whole.sight
            );
            let loss = s.hearing_loss_db.unwrap();
            assert!(
                (loss - whole_loss - SHOCK_LOSS_DB).abs() < 1e-9,
                "{share}: {loss} dB of {whole_loss} dB"
            );
        }
    }

    /// s08 3.9: with the head under water nothing is smelled and the acuity is a tenth. The mouth in
    /// the water is not the head under it, and out of the water the head position says nothing.
    #[test]
    fn a_head_under_water_smells_nothing_and_sees_a_tenth() {
        use we_body::types::HeadPos;
        use we_contracts::scales::Channel;
        use we_perception::senses::{perceive_traces, TraceAt};
        let mut e = bare(61, 2, |_| {});
        let p = people(&e)[0];
        let smoke = [TraceAt {
            key: we_contracts::keys::TraceKey::new("smoke_smell").unwrap(),
            channel: Channel::Smell,
            fresh: 1.0,
        }];
        let dry = e.person_senses(p).unwrap();
        assert!(dry.sight > 0.0 && dry.smell > 0.0);
        assert_eq!(perceive_traces(&dry, None, &smoke).len(), 1);

        let mut senses = |in_water: bool, head: HeadPos| {
            let b = e.st.people.get_mut(p).unwrap().body.as_mut().unwrap();
            b.water.in_water = in_water;
            b.water.head = head;
            e.person_senses(p).unwrap()
        };
        assert_eq!(senses(true, HeadPos::Above), dry);
        assert_eq!(senses(true, HeadPos::MouthIn), dry);
        assert_eq!(senses(false, HeadPos::Under), dry);

        let under = senses(true, HeadPos::Under);
        assert_eq!(under.smell, 0.0);
        assert!(perceive_traces(&under, None, &smoke).is_empty());
        assert!(
            (under.sight - dry.sight * 0.1).abs() < 1e-12,
            "{} of {}",
            under.sight,
            dry.sight
        );
    }

    #[test]
    fn a_fight_faint_reaches_the_body_and_the_sheet() {
        let mut e = bare(7, 4, |_| {});
        let p = people(&e);
        let id = open(
            &mut e,
            SceneKind::Fight,
            &[(p[0], Some(1)), (p[1], Some(2))],
        );
        let mut run = e.scenes.remove(&id).unwrap();
        assert!(run.scene.fight.is_some());
        let a = ActorId::Person(p[1]);
        let rows = vec![FightRow::new("fainted", Some(a), None)];
        e.body_faint(&mut run, id, &rows, &BTreeSet::new());
        let b = e.st.people.get(p[1]).unwrap().body.as_ref().unwrap();
        assert_eq!(b.vit.loc_cause, Some(LocCause::Shock));
        assert!(run.scene.actors[&a].unconscious);
        let at = run.next_time();
        e.sync_fight_sheets(&mut run, at);
        let f = run.scene.fight.as_ref().unwrap();
        let keys: Vec<&str> = f.bodies[&a].conditions.keys().map(|k| k.as_str()).collect();
        assert!(
            keys.contains(&"fainted") && keys.contains(&"unconscious"),
            "{keys:?}"
        );
        assert_eq!(run.scene.actors[&a].sheet, f.bodies[&a]);
        // A shock row that cleared the faint wakes a shock faint.
        let fainted0: BTreeSet<ActorId> = [a].into();
        if let Some(f) = run.scene.fight.as_mut() {
            f.bodies
                .get_mut(&a)
                .unwrap()
                .conditions
                .retain(|k, _| k.as_str() != "fainted");
        }
        e.body_faint(
            &mut run,
            id,
            &[FightRow::new("shock", Some(a), None)],
            &fainted0,
        );
        assert!(e
            .st
            .people
            .get(p[1])
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .vit
            .loc_cause
            .is_none());
        // The fight's body-environment state is not the world body's: the sync keeps it whole, in
        // water too, where the fight's port alone rules its breath clock.
        let state = we_contracts::fight::BodyState {
            core_c: Some(34.5),
            breath_held_s: Some(14.0),
            sank_unconscious: true,
            ..Default::default()
        };
        if let Some(f) = run.scene.fight.as_mut() {
            f.bodies.get_mut(&a).unwrap().body = state.clone();
        }
        // Head under water: the fight status says so.
        if let Some(b) = e.st.people.get_mut(p[1]).and_then(|x| x.body.as_mut()) {
            b.water.in_water = true;
            b.water.head = HeadPos::Under;
        }
        e.sync_fight_sheets(&mut run, at);
        assert!(run
            .scene
            .fight
            .as_ref()
            .unwrap()
            .has_status(a, FightStatus::Under));
        assert_eq!(run.scene.actors[&a].sheet.body, state);
        e.scenes.insert(id, run);
    }

    /// A fight scene of two persons at arm's length, taken out of the engine. The scene has no
    /// light reading, so nobody makes a fear save for the dark and the moves given are the moves
    /// made.
    fn duel(seed: u64) -> (Engine<MemStore>, SceneRun, PersonId, PersonId) {
        let mut e = bare(seed, 4, |_| {});
        let p = people(&e);
        let id = open(
            &mut e,
            SceneKind::Fight,
            &[(p[0], Some(1)), (p[1], Some(2))],
        );
        let mut run = e.scenes.remove(&id).unwrap();
        run.scene.env = None;
        let mid = run.scene.side_m / 2.0;
        for (q, dx) in [(p[0], 0.0), (p[1], 0.5)] {
            let a = ActorId::Person(q);
            let at = Xy {
                x: mid + dx,
                y: mid,
            };
            run.scene.actors.get_mut(&a).unwrap().pos = Some(at);
            let f = run.scene.fight.as_mut().unwrap();
            f.arena.pos.insert(a, at);
        }
        (e, run, p[0], p[1])
    }

    /// One fight moment as the stage runs it: the fight, its faint rows to the bodies, the step of
    /// `who`'s body in `env`, the sync. Returns the rows of the fight.
    fn fight_moment(
        e: &mut Engine<MemStore>,
        run: &mut SceneRun,
        moves: &we_links::Moves,
        who: PersonId,
        env: &we_contracts::body::BodyEnv,
    ) -> Vec<FightRow> {
        let fainted0: BTreeSet<ActorId> = run
            .scene
            .fight
            .as_ref()
            .unwrap()
            .bodies
            .iter()
            .filter(|(_, s)| s.conditions.keys().any(|k| k.as_str() == faint::FAINTED))
            .map(|(a, _)| *a)
            .collect();
        let rows: Vec<FightRow> = we_links::fight::run_moment(&mut run.scene, moves)
            .iter()
            .filter_map(|ev| match &ev.kind {
                we_links::SceneEventKind::Fight { code, .. } => {
                    let target = match &ev.target {
                        we_links::Target::Actor(t) => Some(*t),
                        _ => None,
                    };
                    Some(FightRow::new(code, ev.actor, target))
                }
                _ => None,
            })
            .collect();
        let id = run.id;
        e.body_faint(run, id, &rows, &fainted0);
        let own = moves.get(&ActorId::Person(who));
        let own = own.and_then(|m| m.fight.as_deref());
        step_body(e, run, who, env, run.scene.step_s, own);
        run.scene.advance_clock();
        let at = run.next_time();
        e.sync_fight_sheets(run, at);
        rows
    }

    fn step_body(
        e: &mut Engine<MemStore>,
        run: &SceneRun,
        who: PersonId,
        env: &we_contracts::body::BodyEnv,
        seconds: f64,
        fight_move: Option<&str>,
    ) {
        let ctx = e.st.step_ctx(who, run.next_time());
        let params = e.or.body.clone();
        let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
        let act = we_body::body::BodyAction {
            head_under: put_under(&run.scene, ActorId::Person(who), b, fight_move),
            ..Default::default()
        };
        b.step(seconds, env, &act, &ctx, &params, &mut Vec::new());
    }

    fn land() -> we_contracts::body::BodyEnv {
        we_contracts::body::BodyEnv {
            air_c: Some(20.0),
            rh: Some(0.5),
            depth_m: Some(0.0),
            ..Default::default()
        }
    }

    fn vit(e: &Engine<MemStore>, p: PersonId) -> &we_body::types::Vitals {
        &e.st.people.get(p).unwrap().body.as_ref().unwrap().vit
    }

    fn status(run: &SceneRun, a: ActorId, s: FightStatus) -> bool {
        run.scene.fight.as_ref().unwrap().has_status(a, s)
    }

    fn has_row(rows: &[FightRow], code: Code, a: ActorId) -> bool {
        rows.iter()
            .any(|r| r.code == code.key() && r.actor == Some(a))
    }

    /// The holder keeps a body hold on the captive, who lies.
    fn choke_moves(h: ActorId, c: ActorId) -> we_links::Moves {
        let keep = we_links::MoveRec {
            fight: Some("keep".into()),
            target: we_links::Target::Actor(c),
            ..Default::default()
        };
        [(h, keep)].into()
    }

    /// Chokes the captive until the fight puts him out. A captive who breaks free first is held
    /// again; the hold starts with the breath held for 14 s, so one whole moment of it is enough.
    fn choke_out(e: &mut Engine<MemStore>, run: &mut SceneRun, h: PersonId, c: PersonId) {
        use we_contracts::fight::{Grab, SheetCondition};
        let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
        run.scene.actors.get_mut(&ha).unwrap().sheet.mass_kg = 110.0;
        run.scene.actors.get_mut(&ca).unwrap().sheet.mass_kg = 45.0;
        for _ in 0..20 {
            let f = run.scene.fight.as_mut().unwrap();
            f.grabbed.entry(ha).or_insert(Grab {
                target: ca,
                what: we_contracts::scales::GrabWhat::Body,
                item: None,
            });
            let s = &mut run.scene.actors.get_mut(&ca).unwrap().sheet;
            for k in ["grabbed", "prone"] {
                let k = we_contracts::keys::ConditionKey::new(k).unwrap();
                s.conditions.insert(
                    k,
                    SheetCondition {
                        level: 1,
                        until_s: None,
                    },
                );
            }
            s.body.breath_held_s = Some(14.0);
            let rows = fight_moment(e, run, &choke_moves(ha, ca), c, &land());
            if has_row(&rows, Code::Fainted, ca) {
                return;
            }
        }
        panic!("the choke never put the captive out");
    }

    #[test]
    fn a_choked_out_captive_stays_out_until_after_the_release() {
        let (mut e, mut run, h, c) = duel(7);
        let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
        choke_out(&mut e, &mut run, h, c);
        assert_eq!(vit(&e, c).loc_cause, Some(LocCause::Asphyxia));
        // Sixty seconds more, three times the shock timer of the body.
        for i in 0..10 {
            let rows = fight_moment(&mut e, &mut run, &choke_moves(ha, ca), c, &land());
            assert!(has_row(&rows, Code::Choked, ha), "moment {i}: {rows:?}");
            assert!(!has_row(&rows, Code::Fainted, ca), "one faint, moment {i}");
            assert!(status(&run, ca, FightStatus::Fainted), "moment {i}");
            assert_eq!(vit(&e, c).loc_cause, Some(LocCause::Asphyxia));
        }
        // The neck is free: he comes to 20 s later, in the fight and in the world at once.
        run.scene.fight.as_mut().unwrap().grabbed.remove(&ha);
        for i in 0..3 {
            let rows = fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &land());
            assert!(!has_row(&rows, Code::Woke, ca), "moment {i}");
            assert!(status(&run, ca, FightStatus::Fainted), "moment {i}");
            assert!(!vit(&e, c).conscious(), "moment {i}");
        }
        let rows = fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &land());
        assert!(has_row(&rows, Code::Woke, ca), "{rows:?}");
        assert!(vit(&e, c).conscious());
        assert!(!status(&run, ca, FightStatus::Fainted));
    }

    #[test]
    fn a_woke_row_does_not_wake_a_body_its_blood_loss_keeps_down() {
        let (mut e, mut run, h, c) = duel(7);
        let ca = ActorId::Person(c);
        choke_out(&mut e, &mut run, h, c);
        assert_eq!(vit(&e, c).loc_cause, Some(LocCause::Asphyxia));
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        b.blood.lost_l = 0.45 * b.blood_volume_l();
        let sheet = run.scene.fight.as_mut().unwrap().bodies.get_mut(&ca);
        let conds = &mut sheet.unwrap().conditions;
        conds.retain(|k, _| k.as_str() != faint::FAINTED);
        let id = run.id;
        let woke = [FightRow::new(Code::Woke.key(), Some(ca), None)];
        e.body_faint(&mut run, id, &woke, &[ca].into());
        assert_eq!(vit(&e, c).loc_cause, Some(LocCause::BloodLoss));
        assert!(run.scene.actors[&ca].unconscious);
        let at = run.next_time();
        e.sync_fight_sheets(&mut run, at);
        let conds = &run.scene.fight.as_ref().unwrap().bodies[&ca].conditions;
        let out = conds.keys().any(|k| k.as_str() == "unconscious");
        assert!(out, "out in the fight too: {conds:?}");
        e.commit(false, false).unwrap();
        let told = e.god().events_of::<WorldEvent>().unwrap();
        assert!(!told
            .iter()
            .any(|w| matches!(w, WorldEvent::Fainted { woke: true, .. })));
    }

    #[test]
    fn what_becomes_of_a_fighter_who_left_is_no_loss_of_the_fight() {
        let (mut e, mut run, _, c) = duel(7);
        let ca = ActorId::Person(c);
        run.scene.actors.remove(&ca);
        let f = run.scene.fight.as_mut().unwrap();
        f.status.entry(ca).or_default().insert(FightStatus::Fled);
        let (sheet, flags) = (f.bodies[&ca].clone(), f.status[&ca].clone());
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        b.blood.lost_l = 0.45 * b.blood_volume_l();
        b.water.in_water = true;
        b.water.head = HeadPos::Under;
        assert!(b.die_from_fight(we_body::types::DeathCause::Drowning, &mut Vec::new()));
        let at = run.next_time();
        e.sync_fight_sheets(&mut run, at);
        let f = run.scene.fight.as_ref().unwrap();
        assert_eq!((&f.bodies[&ca], &f.status[&ca]), (&sheet, &flags));
        let l = we_links::fight::with_cx(&run.scene, we_fight::outcome::losses).unwrap();
        assert!(l.fled.contains(&ca));
        assert!(!l.killed.contains(&ca) && !l.drowned.contains(&ca));
    }

    #[test]
    fn a_choke_holds_the_shock_timer_of_a_body_already_out() {
        let (mut e, mut run, h, c) = duel(7);
        let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
        let id = run.id;
        let none = BTreeSet::new();
        e.body_faint(
            &mut run,
            id,
            &[FightRow::new(Code::Fainted.key(), Some(ca), None)],
            &none,
        );
        assert_eq!(vit(&e, c).loc_cause, Some(LocCause::Shock));
        let choked = [FightRow::new(Code::Choked.key(), Some(ha), Some(ca))];
        for i in 0..10 {
            e.body_faint(&mut run, id, &choked, &none);
            step_body(&mut e, &run, c, &land(), 6.0, None);
            assert!(!vit(&e, c).conscious(), "moment {i}");
        }
        // The neck is free: the shock timer runs again.
        step_body(&mut e, &run, c, &land(), 6.0, None);
        assert!(!vit(&e, c).conscious());
        step_body(&mut e, &run, c, &land(), 24.0, None);
        assert!(vit(&e, c).conscious());
    }

    #[test]
    fn only_the_world_body_drowns_a_person_under_water() {
        let (mut e, mut run, _, c) = duel(7);
        let ca = ActorId::Person(c);
        // Water too light to bear him up; he cannot swim but holds his breath long.
        let water = we_contracts::body::BodyEnv {
            air_c: Some(20.0),
            water_c: Some(28.0),
            depth_m: Some(2.5),
            water_density: Some(950.0),
            ..Default::default()
        };
        run.scene.fight.as_mut().unwrap().env.body = water.clone();
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        b.profile.swim = 0.0;
        b.profile.apnea_trained = 1.0;
        // A breath clock left on the sheet (a choke on the shore) ends with the first moment in water.
        let s = &mut run.scene.actors.get_mut(&ca).unwrap().sheet;
        s.body.breath_held_s = Some(14.0);
        s.body.sank_unconscious = true;
        let (mut under, mut out) = (0, false);
        for i in 0..200 {
            let rows = fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &water);
            for code in [Code::Fainted, Code::Drowned] {
                assert!(!has_row(&rows, code, ca), "moment {i}: {rows:?}");
            }
            under += u32::from(status(&run, ca, FightStatus::Under));
            let s = &run.scene.actors[&ca].sheet.body;
            assert!(s.breath_held_s.is_none() && !s.sank_unconscious, "moment {i}");
            let v = vit(&e, c);
            if v.loc_cause.is_some() {
                out = true;
                assert_eq!(v.loc_cause, Some(LocCause::Drowning), "moment {i}");
            }
            // Drowned in the fight when, and only when, the body drowned.
            assert_eq!(status(&run, ca, FightStatus::Drowned), !v.alive, "moment {i}");
            if !v.alive {
                assert!(out && under > 1, "under {under}");
                return;
            }
        }
        panic!("the body never drowned: under {under}, out {out}");
    }

    /// The fight does not tell that a head came up which the world body keeps under.
    #[test]
    fn a_float_does_not_surface_a_body_that_sank_by_itself() {
        let (mut e, mut run, _, c) = duel(7);
        let ca = ActorId::Person(c);
        let water = we_contracts::body::BodyEnv {
            air_c: Some(20.0),
            water_c: Some(28.0),
            depth_m: Some(2.5),
            water_density: Some(950.0),
            ..Default::default()
        };
        run.scene.fight.as_mut().unwrap().env.body = water.clone();
        e.st.people.get_mut(c).unwrap().body.as_mut().unwrap().profile.swim = 0.0;
        let rec = we_links::MoveRec {
            fight: Some("float".into()),
            ..Default::default()
        };
        let float: we_links::Moves = [(ca, rec)].into();
        let mut sunk = 0;
        for i in 0..200 {
            let b = body_of(&e, c);
            let under = b.water.head == HeadPos::Under;
            sunk += u32::from(under && b.vit.conscious());
            if !b.vit.alive {
                break;
            }
            let rows = fight_moment(&mut e, &mut run, &float, c, &water);
            assert!(!(under && has_row(&rows, Code::Surfaced, ca)), "moment {i}: {rows:?}");
        }
        assert!(sunk > 0, "he never sank awake");
    }

    /// The fight has no row for a fighter whom his world body drowns: his side fears that fall in the
    /// next moment, and in that one only.
    #[test]
    fn a_comrade_drowned_by_his_world_body_frightens_his_side() {
        use we_links::fight::{FightLink, ScenePorts};
        use we_links::Link;
        let water = we_contracts::body::BodyEnv {
            air_c: Some(20.0),
            water_c: Some(28.0),
            depth_m: Some(2.5),
            water_density: Some(950.0),
            ..Default::default()
        };
        // The moments in which the first person is afraid while the `nth` one drowns. The water is
        // the drowning body's alone, so nobody fears it for itself.
        let afraid = |seed: u64, nth: usize| {
            let mut e = bare(seed, 4, |_| {});
            let p = people(&e);
            let cast = [(p[0], Some(1)), (p[1], Some(1)), (p[2], Some(2))];
            let id = open(&mut e, SceneKind::Fight, &cast);
            let mut run = e.scenes.remove(&id).unwrap();
            run.scene.env = None;
            e.st.people.get_mut(p[nth]).unwrap().body.as_mut().unwrap().profile.swim = 0.0;
            let (watcher, sinks) = (ActorId::Person(p[0]), ActorId::Person(p[nth]));
            let none = we_links::Moves::new();
            let mut moments = 0;
            let mut told = 0;
            for i in 0..200 {
                let rows = fight_moment(&mut e, &mut run, &none, p[nth], &water);
                for code in [Code::Fainted, Code::Died, Code::Drowned] {
                    assert!(!has_row(&rows, code, sinks), "moment {i}: {rows:?}");
                }
                let fears = [Code::Panic, Code::Shaken];
                moments += usize::from(fears.into_iter().any(|k| has_row(&rows, k, watcher)));
                if told > 0 {
                    assert!(ScenePorts::of(&run.scene).fell.is_empty(), "a fall counts once");
                    return moments;
                }
                FightLink.before_inputs(&mut run.scene).unwrap();
                if !vit(&e, p[nth]).alive {
                    assert_eq!(ScenePorts::of(&run.scene).fell, BTreeSet::from([sinks]));
                    told += 1;
                }
            }
            panic!("the body never drowned (seed {seed})");
        };
        assert!((0..20).map(|seed| afraid(seed, 1)).sum::<usize>() > 0);
        assert_eq!((0..4).map(|seed| afraid(seed, 2)).sum::<usize>(), 0, "a foe");
    }

    /// A duel in deep, calm, warm water; the second fighter swims well and holds his breath long.
    fn deep_water_duel() -> (Engine<MemStore>, SceneRun, PersonId, we_contracts::body::BodyEnv) {
        let (mut e, mut run, _, c) = duel(7);
        let water = we_contracts::body::BodyEnv {
            air_c: Some(20.0),
            water_c: Some(28.0),
            depth_m: Some(2.5),
            ..Default::default()
        };
        run.scene.fight.as_mut().unwrap().env.body = water.clone();
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        b.profile.swim = 100.0;
        b.profile.apnea_trained = 1.0;
        (e, run, c, water)
    }

    fn body_of(e: &Engine<MemStore>, p: PersonId) -> &Body {
        e.st.people.get(p).unwrap().body.as_ref().unwrap()
    }

    #[test]
    fn a_dive_takes_the_world_body_under_until_he_floats_up() {
        let (mut e, mut run, c, water) = deep_water_duel();
        let ca = ActorId::Person(c);
        let go = |key: &str| -> we_links::Moves {
            let rec = we_links::MoveRec {
                fight: Some(key.into()),
                ..Default::default()
            };
            [(ca, rec)].into()
        };
        let rows = fight_moment(&mut e, &mut run, &go("dive"), c, &water);
        assert!(has_row(&rows, Code::Dived, ca), "{rows:?}");
        let held = body_of(&e, c).water.held_s;
        assert_eq!(body_of(&e, c).water.head, HeadPos::Under);
        assert!(held > 0.0, "the body holds its breath");
        assert!(status(&run, ca, FightStatus::Under), "the sync keeps it");
        // He stays down, on the same breath, until he moves up.
        fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &water);
        assert!(body_of(&e, c).water.held_s > held);
        assert!(status(&run, ca, FightStatus::Under));
        let rows = fight_moment(&mut e, &mut run, &go("float"), c, &water);
        // The fight lets him float and says nothing of his head: that is the body's (it came up).
        assert!(has_row(&rows, Code::Afloat, ca), "{rows:?}");
        assert!(!has_row(&rows, Code::Surfaced, ca), "{rows:?}");
        assert_eq!(body_of(&e, c).water.head, HeadPos::Above);
        assert_eq!(body_of(&e, c).water.held_s, 0.0);
        assert!(!status(&run, ca, FightStatus::Under));
    }

    #[test]
    fn a_swimmer_shoved_under_comes_up_when_his_breath_runs_out() {
        let (mut e, mut run, c, water) = deep_water_duel();
        let ca = ActorId::Person(c);
        // What the landing of a shove into deep water does.
        let f = run.scene.fight.as_mut().unwrap();
        f.status.entry(ca).or_default().insert(FightStatus::Under);
        let none = we_links::Moves::new();
        let mut under = 0;
        for i in 0..20 {
            fight_moment(&mut e, &mut run, &none, c, &water);
            let b = body_of(&e, c);
            assert!(b.vit.conscious() && !b.water.aspirated, "moment {i}");
            let down = b.water.head == HeadPos::Under;
            assert_eq!(status(&run, ca, FightStatus::Under), down, "moment {i}");
            assert!(!down || under == i, "once up he stays up, moment {i}");
            under += i32::from(down);
        }
        assert!(under > 0 && under < 20, "under for {under} moments");
        // A body that sank by itself is not held down as a diver.
        let f = run.scene.fight.as_mut().unwrap();
        f.status.entry(ca).or_default().insert(FightStatus::Under);
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        assert!(put_under(&run.scene, ca, b, None));
        // A shove that lands in the moment of his float still puts him under; the next float ends it.
        assert!(put_under(&run.scene, ca, b, Some("float")));
        b.water.head = HeadPos::Under;
        assert!(!put_under(&run.scene, ca, b, None));
        b.water.diving = true;
        assert!(put_under(&run.scene, ca, b, None));
        assert!(!put_under(&run.scene, ca, b, Some("float")));
    }

    #[test]
    fn a_choked_out_body_comes_to_by_itself_after_the_fight() {
        let (mut e, mut run, h, c) = duel(7);
        let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
        choke_out(&mut e, &mut run, h, c);
        for _ in 0..3 {
            fight_moment(&mut e, &mut run, &choke_moves(ha, ca), c, &land());
        }
        // No fight any more, so no `woke` row: the body repays its oxygen debt.
        run.scene.fight = None;
        step_body(&mut e, &run, c, &land(), 6.0, None);
        assert!(!vit(&e, c).conscious());
        step_body(&mut e, &run, c, &land(), 120.0, None);
        assert!(vit(&e, c).conscious());
    }

    #[test]
    fn a_body_held_up_in_deep_water_is_neither_sunk_nor_drowned_by_the_fight() {
        let (mut e, mut run, h, c) = duel(7);
        let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
        let water = we_contracts::body::BodyEnv {
            air_c: Some(20.0),
            water_c: Some(28.0),
            depth_m: Some(2.5),
            ..Default::default()
        };
        run.scene.fight.as_mut().unwrap().env.body = water.clone();
        // He is in the water, awake, before anyone holds him: only a body in water can be held.
        step_body(&mut e, &run, c, &water, 1.0, None);
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        assert!(b.water.in_water && b.vit.conscious() && !b.water.aspirated);
        // Out for a cause that does not pass by itself here (no oxygen debt to repay).
        b.vit.loc_cause = Some(LocCause::Asphyxia);
        let at = run.next_time();
        e.sync_fight_sheets(&mut run, at);
        // More than the 180 s after which the fight's own breath clock drowns a fighter.
        for i in 0..35 {
            let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
            b.hold_in_water(Some(ha));
            let rows = fight_moment(&mut e, &mut run, &we_links::Moves::new(), c, &water);
            let b = e.st.people.get(c).unwrap().body.as_ref().unwrap();
            assert!(b.water.in_water && b.water.head == HeadPos::Above);
            assert!(b.vit.alive && !b.vit.conscious());
            for code in [Code::Under, Code::Aspirated, Code::Drowned] {
                assert!(!has_row(&rows, code, ca), "moment {i}: {rows:?}");
            }
            assert!(!status(&run, ca, FightStatus::Under), "moment {i}");
            assert!(!status(&run, ca, FightStatus::Drowned), "moment {i}");
            assert!(run.scene.actors[&ca].alive, "moment {i}");
        }
    }

    #[test]
    fn a_fainted_beast_sinks_once() {
        let (mut e, mut run, _, who) = duel(7);
        let beast = ActorId::Creature(we_core::id::CreatureId(9));
        let mut x = we_links::SceneActor::person(beast, Xy { x: 1.0, y: 1.0 });
        x.side = Some(SideId(2));
        x.sheet.conditions.insert(
            we_contracts::keys::ConditionKey::new(faint::FAINTED).unwrap(),
            we_contracts::fight::SheetCondition {
                level: 1,
                until_s: None,
            },
        );
        run.scene.actors.insert(beast, x);
        assert!(we_links::fight::open_fight(&mut run.scene));
        let f = run.scene.fight.as_mut().unwrap();
        f.env.body.water_c = Some(20.0);
        f.env.body.depth_m = Some(1.0);
        f.status
            .entry(beast)
            .or_default()
            .insert(FightStatus::Fainted);
        let none = we_links::Moves::new();
        let mut sank = 0;
        let mut held = 0.0;
        for i in 0..3 {
            let rows = fight_moment(&mut e, &mut run, &none, who, &land());
            sank += usize::from(has_row(&rows, Code::Under, beast));
            let f = run.scene.fight.as_ref().unwrap();
            let now = f.bodies[&beast].body.breath_held_s;
            assert!(now.is_some_and(|t| t > held), "its breath clock runs on: {now:?}");
            held = now.unwrap();
            assert!(status(&run, beast, FightStatus::Under), "moment {i}");
        }
        assert_eq!(sank, 1, "one row for one sinking");
        // Out of the water the fight itself brings the head up.
        run.scene.fight.as_mut().unwrap().env.body.depth_m = Some(0.0);
        let rows = fight_moment(&mut e, &mut run, &none, who, &land());
        assert!(has_row(&rows, Code::Surfaced, beast), "{rows:?}");
        assert!(!status(&run, beast, FightStatus::Under));
    }

    #[test]
    fn a_death_in_the_fight_outlives_the_sync_with_a_living_body() {
        let (e, mut run, _, c) = duel(7);
        let ca = ActorId::Person(c);
        assert!(vit(&e, c).conscious());
        let f = run.scene.fight.as_mut().unwrap();
        f.status
            .entry(ca)
            .or_default()
            .extend([FightStatus::Dead, FightStatus::Out]);
        let at = run.next_time();
        e.sync_fight_sheets(&mut run, at);
        assert!(status(&run, ca, FightStatus::Dead) && status(&run, ca, FightStatus::Out));
        let f = run.scene.fight.as_ref().unwrap();
        let conds = &f.bodies[&ca].conditions;
        assert!(!conds.keys().any(|k| k.as_str() == "dead"));
    }

    #[test]
    fn a_flight_opens_a_pursuit() {
        let mut e = bare(7, 4, |c| c.auto_scenes = true);
        let p = people(&e);
        let id = open(
            &mut e,
            SceneKind::Fight,
            &[(p[0], Some(1)), (p[1], Some(2))],
        );
        let a = ActorId::Person(p[0]);
        {
            let run = e.scenes.get_mut(&id).unwrap();
            let f = run.scene.fight.as_mut().unwrap();
            f.status.entry(a).or_default().insert(FightStatus::Fled);
        }
        let plan = e.pursuit_of(&e.scenes[&id]).unwrap();
        assert_eq!(plan.2, vec![(p[0], Some(1)), (p[1], Some(2))]);
        e.close_scene(id, "fled", Some(we_contracts::scales::FightEndReason::Fled))
            .expect("the scene closes");
        let open = e.open_scenes();
        assert_eq!(open.len(), 1);
        let run = &e.scenes[&open[0]];
        assert_eq!(run.spec.kind, SceneKind::Chase);
        assert_eq!(run.auto.as_deref(), Some("fight.fled"));
    }

    #[test]
    fn the_day_plan_opens_the_scene_of_the_hour() {
        let mut e = bare(11, 6, |c| c.scene.max_second = 1);
        let p = people(&e);
        let plan = e.day_plan(p[0]);
        assert!(!plan.is_empty());
        let dm = e.st.clock_of(p[0]).local(e.st.now).day_minutes;
        let total: u32 = plan.iter().map(|s| s.minutes).sum();
        assert_eq!(total, dm);
        let place = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
        for q in &p[1..4] {
            crate::engine::put(&mut e.st, ActorId::Person(*q), place);
        }
        let id = e.open_planned(p[0]).unwrap().unwrap();
        let run = &e.scenes[&id];
        assert!(run.spec.key.as_str().starts_with("plan.d"));
        assert_eq!(run.spec.cast[0].tier, CastTier::Lead);
        let seconds = run
            .spec
            .cast
            .iter()
            .filter(|c| c.tier == CastTier::Second)
            .count();
        assert_eq!(seconds, 1);
        assert!(run.spec.cast.iter().any(|c| c.tier == CastTier::Crowd));
        assert_eq!(run.spec.ends.len(), 4);
        // Held people get no second scene.
        assert_eq!(e.open_planned(p[0]).unwrap(), None);
    }

    #[test]
    fn day_scenes_run_from_the_master_loop() {
        let mut e = bare(13, 3, |c| c.scene.day_scenes = true);
        let p = people(&e);
        let c = e.attach(p[0], ControlMode::External).unwrap();
        e.set_autopilot(c, false).ok();
        let end = e.st.now.saturating_add(Span::hours(2));
        for _ in 0..200 {
            let left = end.since(e.st.now);
            if left <= Span::ZERO {
                break;
            }
            let r = e.advance(left).unwrap();
            if r.stopped == StopReason::NeedDecision {
                e.defer(c).unwrap();
            } else {
                break;
            }
        }
        let evs = e.god().events_of::<WorldEvent>().unwrap();
        assert!(evs
            .iter()
            .any(|w| matches!(w, WorldEvent::DayPlanned { person, .. } if *person == p[0])));
        assert!(evs.iter().any(
            |w| matches!(w, WorldEvent::SceneOpened { auto: Some(a), .. } if a.starts_with("plan."))
        ));
    }

    #[test]
    fn a_controlled_death_stops_the_loop() {
        let mut e = bare(5, 3, |_| {});
        let p = people(&e);
        let c = e.attach(p[0], ControlMode::External).unwrap();
        let at = e.st.now;
        let ev = we_sim::life::apply_deaths(&mut e.st, &[(p[0], "test".into())], at);
        e.log_sim(ev);
        let r = e.advance(Span::minutes(5)).unwrap();
        assert_eq!(r.stopped, StopReason::ControlledPersonDied(c));
    }

    /// DECISIONS 25 in a world with a planet: every hour of a day the light outside is the one of
    /// the scene environment, by the same sky and the same cloud and fog.
    #[test]
    fn the_light_outside_is_the_light_of_the_scene_environment_all_day() {
        let cfg = EngineConfig {
            cosmos_subdiv: 2,
            ..Default::default()
        };
        let spec = GenesisSpec {
            planet_preset: we_contracts::genesis::PlanetPreset::Earth,
            ..Default::default()
        };
        let mut e = Engine::genesis(WorldSeed(1), &spec, cfg, MemStore::new()).unwrap();
        assert!(e.or.model.is_some());
        let who = e.info().head.unwrap();
        let site = e.st.people.get(who).unwrap().core.site;
        let street = e.graphs[&site].street;
        let start = e.st.now;
        for h in 0..24 {
            let at = start + Span::hours(h);
            let mut sc = Scene::new(e.seed, "t.day", SceneKind::Daily, street, at, 6.0, 10.0);
            e.refresh_env(&mut sc, site, false, &mut EnvCache::default(), at);
            let scene = sc.outside.as_ref().unwrap().lux;
            assert_eq!(e.lux_of(site, at), Some(scene), "hour {h}");
            // The wild patches (`we_sim::daily::SiteSky`) read it from the oracles of we-sim.
            assert_eq!(we_sim::sky::lux_at(&e.st, &e.or, site, at), Some(scene), "hour {h}");
        }
    }

    /// A gap a link notes in a scene reaches the event log, once: here two tsunami waves strike a
    /// scene in two moments. Its building class is unknown, so the hazards link skips the harm of
    /// each (ARCHITECTURE.md principle 5) and meets the same gap twice.
    #[test]
    fn a_gap_of_a_link_is_logged_once() {
        use we_hazards::local::{HazardEvent, HazardKind, Site};
        let mut e = bare(62, 5, |_| {});
        let p = people(&e);
        let site = e.st.people.get(p[0]).unwrap().core.site;
        e.st.sites.get_mut(site).unwrap().hazard_site =
            Some(Site::flat(we_planet::Biome::Grassland));
        // Moments of a minute: the second wave starts in the second moment.
        let id = open_with_step(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)], 60);
        let run = e.scenes.get_mut(&id).unwrap();
        let start = we_links::hazards::window(&run.scene).0;
        let place = run.scene.place;
        let h = &mut run.scene.hazards;
        assert!(h.building.take().is_some(), "the link knows the building");
        for k in 0..2 {
            let start = start + k;
            h.ledger.as_mut().unwrap().events.push(HazardEvent {
                id: format!("tsunami.test.{k}"),
                day: start.div_euclid(1440),
                minute: start.rem_euclid(1440),
                dur_min: 5,
                near: true,
                start,
                data: HazardKind::Tsunami {
                    wave_m: 3.0,
                    death: 1.0,
                    mw: 8.5,
                },
            });
        }
        let fired = |e: &Engine<MemStore>| -> Vec<String> {
            e.scenes[&id].scene.hazards.fired.iter().cloned().collect()
        };
        e.settle().unwrap();
        assert_eq!(fired(&e), ["tsunami.test.0"], "moment 0");
        e.advance(Span::minutes(1)).unwrap();
        assert_eq!(fired(&e), ["tsunami.test.0", "tsunami.test.1"], "moment 1");
        for q in [p[0], p[1]] {
            assert!(e.st.people.get(q).unwrap().core.alive, "no harm without a class");
        }
        e.advance(Span::minutes(20)).unwrap();
        assert!(!e.open_scenes().contains(&id), "at most 20 moments of 60 s");
        // The event log holds a gap as `core.gap`, not as a `SimEvent`.
        let gaps: Vec<Option<String>> = e
            .god()
            .events_of::<we_core::event::GapReported>()
            .unwrap()
            .into_iter()
            .filter(|g| g.code == "hazards.no_building")
            .map(|g| g.subject)
            .collect();
        assert_eq!(
            gaps,
            [Some(format!("Hazards: {place:?}"))],
            "two waves struck, one missing building"
        );
    }

    #[test]
    fn a_far_skip_demotes_to_statistical() {
        let mut e = bare(3, 2, |c| {
            c.skip_threshold_days = 1;
            c.far_threshold_years = 1;
        });
        let from = e.st.now;
        e.advance(Span::hours(400 * 24)).unwrap();
        let evs = e.god().events_of::<WorldEvent>().unwrap();
        assert!(evs
            .iter()
            .any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. })));
        assert!(evs.iter().any(|w| matches!(
            w,
            WorldEvent::SiteLod {
                lod: we_core::sched::Lod::Statistical,
                ..
            }
        )));
        // The site settles the timeline year that ends in the skip (ARCHITECTURE.md 7.2), and its rows
        // carry the instant of that step: the last local midnight of the year.
        let (mut rollups, mut rolled_up) = (Vec::new(), Vec::new());
        for (_, ev) in e.god().events(EventSeq(1), EventSeq(u64::MAX)).unwrap() {
            match ev.decode::<SimEvent>().unwrap() {
                Some(SimEvent::Rollup { .. }) => rollups.push(ev.at),
                Some(SimEvent::RolledUp { days, .. }) => {
                    assert!(days > 0);
                    rolled_up.push(ev.at);
                }
                _ => {}
            }
        }
        assert!(!rollups.is_empty(), "nothing was rolled up");
        assert_eq!(rollups, rolled_up);
        for at in rollups {
            assert!(from < at && at < e.st.now, "{at:?}");
            assert_eq!(at.saturating_add(Span::std_days(1)).year(), at.year() + 1, "{at:?}");
        }
        assert!(e.st.people.values().any(|p| p.core.alive), "somebody lives at the end");
    }

    #[test]
    fn a_second_leaves_when_his_shift_is_due() {
        let mut e = bare(61, 4, |_| {});
        let p = people(&e);
        let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        if let Some(r) = e.scenes.get_mut(&id) {
            r.spec.cast[1].tier = CastTier::Second;
        }
        let at = e.scenes[&id].next_time();
        let lt = e.st.clock_of(p[1]).local(at);
        let job: we_mind::person::work::Job = serde_json::from_value(serde_json::json!({
            "person": p[1],
            "occupation": "clerk",
            "hirer": serde_json::to_value(we_contracts::effect::Party::World).unwrap(),
            "shift": {"start": lt.minute, "end": (lt.minute + 300) % lt.day_minutes},
            "workdays": 127,
            "wage": 0,
            "period_days": 7,
            "paid_to": 0,
            "state": "employed"
        }))
        .unwrap();
        e.st.people.get_mut(p[1]).unwrap().econ.job = Some(job.clone());
        let leave = e.schedule_leavers(&e.scenes[&id], at);
        let street = e.graphs[&e.scenes[&id].site].street;
        if e.scenes[&id].spec.place != street {
            assert_eq!(leave, vec![(ActorId::Person(p[1]), street)]);
        }
        // A leg that carries nobody keeps him here.
        lame_leg(&mut e, p[1]);
        assert!(e.schedule_leavers(&e.scenes[&id], at).is_empty());
        let body = e.st.people.get_mut(p[1]).and_then(|x| x.body.as_mut()).unwrap();
        assert!(body.wounds.pop().is_some());
        // The place does not: a sound non-swimmer in deep water has the speed 0 too.
        let actor = ActorId::Person(p[1]);
        let x = e.scenes.get_mut(&id).and_then(|r| r.scene.actors.get_mut(&actor)).unwrap();
        x.walk_ms = Some(0.0);
        assert_eq!(e.schedule_leavers(&e.scenes[&id], at), leave);
        // Without the shift nobody leaves; the lead never leaves by schedule.
        let mut late = job;
        late.shift = Some(we_mind::person::work::Shift {
            start: (lt.minute + 600) % lt.day_minutes,
            end: (lt.minute + 700) % lt.day_minutes,
        });
        e.st.people.get_mut(p[1]).unwrap().econ.job = Some(late);
        assert!(e.schedule_leavers(&e.scenes[&id], at).is_empty());
    }

    /// The road counts in who leaves, but a moment does not sample the world for every person: the
    /// roads are walked in the outside of the scene, or in one reading of the site, and inside the
    /// shift no road is asked for.
    #[test]
    fn a_moment_reads_the_outside_once_for_all_who_may_leave() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;
        use we_sim::oracles::{RoadOracle, WalkPace, WeatherOracle, WeatherSample};
        struct Sky(AtomicU32, WeatherSample);
        impl WeatherOracle for Sky {
            fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Some(self.1)
            }
        }
        struct Roads(AtomicU32);
        impl RoadOracle for Roads {
            fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &WalkPace) -> Option<f64> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Some(13.0)
            }
        }
        let mut e = bare(61, 4, |_| {});
        let id = open_at(&mut e, false);
        let p = people(&e);
        let lead = e.scenes[&id].spec.cast[0].actor;
        let place = e.scenes[&id].spec.place;
        // Two more people of the scene, both sound and awake, work on the street.
        let sound = e.scenes[&id].scene.actors[&lead].clone();
        let workers = [p[1], p[2]];
        crate::engine::put(&mut e.st, ActorId::Person(p[2]), place);
        let run = e.scenes.get_mut(&id).unwrap();
        run.spec.cast[1].tier = CastTier::Second;
        for w in workers {
            let mut x = sound.clone();
            x.id = ActorId::Person(w);
            (x.alive, x.asleep, x.unconscious) = (true, false, false);
            x.walk_ms = Some(1.0);
            run.scene.actors.insert(ActorId::Person(w), x);
        }
        let at = e.scenes[&id].next_time();
        let lt = e.st.clock_of(p[1]).local(at);
        let street = e.graphs[&e.scenes[&id].site].street;
        let shift_in = |e: &mut Engine<we_core::record::MemStore>, minutes: u32| {
            for w in workers {
                let job = serde_json::from_value(serde_json::json!({
                    "person": w,
                    "occupation": "clerk",
                    "place": street,
                    "hirer": serde_json::to_value(we_contracts::effect::Party::World).unwrap(),
                    "shift": {"start": lt.minute + minutes, "end": lt.minute + 300},
                    "workdays": 127,
                    "wage": 0,
                    "period_days": 7,
                    "paid_to": 0,
                    "state": "employed"
                }))
                .unwrap();
                e.st.people.get_mut(w).unwrap().econ.job = Some(job);
            }
        };
        let sky = Arc::new(Sky(AtomicU32::new(0), e.cfg.bare_weather.unwrap()));
        let roads = Arc::new(Roads(AtomicU32::new(0)));
        e.or.weather = Some(sky.clone());
        e.or.roads = Some(roads.clone());
        // Who leaves, the weather samples and the roads one moment asks for.
        let moment = |e: &Engine<we_core::record::MemStore>| {
            sky.0.store(0, Ordering::Relaxed);
            roads.0.store(0, Ordering::Relaxed);
            let gone: BTreeSet<ActorId> =
                e.schedule_leavers(&e.scenes[&id], at).into_iter().map(|(a, _)| a).collect();
            (gone, sky.0.load(Ordering::Relaxed), roads.0.load(Ordering::Relaxed))
        };
        let both = BTreeSet::from(workers.map(ActorId::Person));
        assert!(e.scenes[&id].scene.outside.is_some(), "the scene knows its outside");
        shift_in(&mut e, 10);
        assert_eq!(moment(&e), (both.clone(), 0, 2), "10 minutes to the shift, 13 to walk");
        shift_in(&mut e, 20);
        assert_eq!(moment(&e), (BTreeSet::new(), 0, 2), "time enough");
        // Without an outside point of the scene the site is read once, not once for each.
        e.scenes.get_mut(&id).unwrap().scene.outside = None;
        we_sim::sky::outside_body_env(&e.st, &e.or, e.scenes[&id].site, at);
        let one = sky.0.load(Ordering::Relaxed);
        assert!(one > 0);
        assert_eq!(moment(&e), (BTreeSet::new(), one, 2));
        shift_in(&mut e, 0);
        assert_eq!(moment(&e), (both, 0, 0), "due whatever the road");
    }
}
