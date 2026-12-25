//! Scenes (w3): opening (by request or automatically), the moment loop
//! (observe all -> decide all -> normalize -> step) over the link registry, and closing with the
//! fold-back into the world state.
//!
//! A scene holds its cast (`Person::scene_held`): the world layer does not act for them while the
//! scene is open. The scene clock is `start + i * step`; a moment is resolved when the world clock
//! reaches its instant and every external controller of the cast has decided.
use crate::control::MenuKind;
use crate::engine::Engine;
use crate::error::{EngineError, SceneError};
use crate::events::{LeftReason, WorldEvent, SCENE_FAILED};
use crate::moment;
use crate::stage::{self, EndFacts};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::{CodeKey, Cost, Outcome, Verdict};
use we_contracts::control::{FeltItem, HeardItem, OutcomeView};
use we_contracts::keys::{SceneKey, VerbKey};
use we_contracts::perception::{Percept, SpeechText};
use we_contracts::scales::{
    CastTier, EndKind, Feel, FeltKind, FightEndReason, HearLevel, IntentSource, Light, PlaceMedium,
    SceneKind, SoundKind, SpeechAct, Volume,
};
use we_contracts::scene::{CastRole, Moment, MomentIntent, SceneEnd, SceneLog, SceneSpec};
use we_contracts::simple::SimpleValue;
use we_core::canon::{self, Hash128};
use we_core::id::{ActorId, PersonId, PlaceId, SceneId, SiteId};
use we_core::record::EventStore;
use we_core::sched::Lod;
use we_core::time::{Instant, Span};
use we_links::scene::{MoveRec, Moves, Scene, SceneActor};
use we_links::Target;
use we_sim::state::SceneSlot;

/// Most cast members of an automatically opened scene (\[NEW\]: the scene model is O(n^2)).
pub const AUTO_CAST_MAX: usize = 12;
/// Most people at one place for which pair checks run (\[NEW\]).
pub const AUTO_PLACE_MAX: usize = 40;
/// Threat intensity (0..100, s06 3.18) a body feels in every moment of a live fight
/// (\[NEW\] \[unverified\]: a fight in reach is a strong, not a maximal, threat).
pub const FIGHT_THREAT: f64 = 60.0;

/// Cause of a scene death that neither the world body nor the scene explains; always recorded
/// together with the gap `world.scene.death_cause`.
pub const UNKNOWN_DEATH: &str = "unknown";

/// Something heard, before the speaker is turned into a handle of the listener.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeardRaw {
    pub from: Option<ActorId>,
    pub item: HeardItem,
}

/// A scene the automatic opener decided on: kind, place, cast with sides, trigger.
type AutoPlan = (SceneKind, PlaceId, Vec<(PersonId, Option<u64>)>, String);

/// What a controller's body perceived and did in the last resolved moment.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Inbox {
    pub heard: Vec<HeardRaw>,
    /// People who introduced themselves (a greeting heard as words within conversation range).
    pub met: Vec<PersonId>,
    pub felt: Vec<FeltItem>,
    pub results: Vec<OutcomeView>,
}

/// One utterance kept in the current moment (w3 3.11 `say_dedupe`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaidNow {
    pub speaker: ActorId,
    pub text: String,
    /// Listeners who heard it as words.
    pub hearers: Vec<ActorId>,
}

/// An open scene.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneRun {
    pub id: SceneId,
    pub spec: SceneSpec,
    pub site: SiteId,
    /// Trigger of an automatically opened scene.
    pub auto: Option<String>,
    pub scene: Scene,
    /// Percepts of the moment being decided (after `perceive`).
    #[serde(with = "we_contracts::validate::pairs")]
    pub percepts: BTreeMap<ActorId, Vec<Percept>>,
    /// The inputs of the current moment were perceived; decisions are awaited.
    pub ready: bool,
    /// Consecutive moments without a move.
    pub idle: u32,
    /// Event codes seen so far (end rule `event`).
    pub codes: Vec<String>,
    pub fight_opened: bool,
    /// Who spoke in the previous moment (ping-pong damping).
    pub spoke_last: Vec<ActorId>,
    /// Utterances kept in the moment `said_moment` (w3 3.11 `say_dedupe`): speaker, words and who
    /// heard them as words. A later speaker of the same moment whose line is a near-duplicate of
    /// a kept one is dropped when either hears the other.
    #[serde(default)]
    pub said_now: Vec<SaidNow>,
    #[serde(default)]
    pub said_moment: u32,
    /// The scene place is water (swim modes, holds in water, no doze).
    #[serde(default)]
    pub water: bool,
    /// Consecutive still moments (beats, w3 3.17).
    #[serde(default)]
    pub still_run: u32,
    /// The beat this scene had (Some("") = its chance passed with no fitting beat).
    #[serde(default)]
    pub beat: Option<String>,
    /// Moments of the scene log (w3 2 SceneLog), handed to the links at the end.
    #[serde(default)]
    pub log: Vec<Moment>,
    /// Caches of the environment refresh (w3 3.6.1, 3.16).
    #[serde(default)]
    pub envc: crate::upkeep::EnvCache,
    /// Visitors admitted after the open (w3 3.14 world arrivals).
    #[serde(default)]
    pub visitors: BTreeSet<ActorId>,
    /// People the scene already knows of: those at the place at the open and visitors gone.
    #[serde(default)]
    pub world_seen: BTreeSet<ActorId>,
    /// Visitors waiting at the closed door, with the moments waited (w3 8.8).
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub at_door: BTreeMap<ActorId, u32>,
    /// \[NEW\] Long acts still running (w3 3.12 step 4 "continuation if busy"): verb and seconds left.
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub busy: BTreeMap<ActorId, (String, f64)>,
    /// Speech addressed to a cast member that he must answer (w3 3.11 "must speak"): who asked
    /// and the act.
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub asked: BTreeMap<ActorId, (ActorId, SpeechAct)>,
    /// \[NEW\] Visitors just in, who greet in their first moment.
    #[serde(default)]
    pub greet: BTreeSet<ActorId>,
    /// Visitors at the door who heard words addressed to them (w3 8.8: they come in).
    #[serde(default)]
    pub called: BTreeSet<ActorId>,
    /// The last ambient reading (w3 8.8 (a)).
    #[serde(default)]
    pub amb: Ambient,
    /// Hit and free-strike rows of the fight so far (w3 3.15 `hits` of the fight outcome).
    #[serde(default)]
    pub fight_hits: u32,
    /// \[NEW\] Consecutive moments in which no chaser perceived any quarry (chase scenes).
    #[serde(default)]
    pub quarry_unseen: u32,
}

/// The last ambient reading of a scene: rain heard, daylight (None = not read yet).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ambient {
    pub rain: Option<bool>,
    pub day: Option<bool>,
}

impl SceneRun {
    /// Instant of moment `i` (w3 3.1): `start + i * step`, to the millisecond.
    pub fn time_of(&self, i: u32) -> Instant {
        let ms = (f64::from(i) * self.spec.step_seconds() * 1000.0).round();
        self.spec.start.saturating_add(Span::ms(ms as i64))
    }
    /// Instant of the next unresolved moment.
    pub fn next_time(&self) -> Instant {
        self.time_of(self.scene.moment)
    }
    pub fn cast_persons(&self) -> Vec<PersonId> {
        self.scene
            .actors
            .keys()
            .filter_map(|a| a.person())
            .collect()
    }
}

/// Code of a scene event kind (its serde tag).
pub(crate) fn kind_code<T: Serialize>(k: &T) -> String {
    match serde_json::to_value(k) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(serde_json::Value::Object(m)) => m.keys().next().cloned().unwrap_or_default(),
        _ => String::new(),
    }
}

impl<S: EventStore> Engine<S> {
    /// Opens a scene on request (w3 3.2). The cast must be alive, embodied, free and at one site.
    pub fn open_scene(&mut self, spec: SceneSpec) -> Result<SceneId, SceneError> {
        self.refuse_if_degraded().map_err(SceneError::Commit)?;
        self.emit(WorldEvent::SceneRequested {
            spec: Box::new(spec.clone()),
        });
        self.open_scene_inner(spec, None)
    }

    /// Cast roles without a side get the world's sides (w3 3.3 "before a full run",
    /// w1 3.23 `sides_for`): the unit or the country of each person, kept only when at least
    /// two distinct sides exist. World side keys become side ids after the largest given one,
    /// in key order; members of a key that a given side already holds share that side.
    pub(crate) fn with_world_sides(&self, mut spec: SceneSpec) -> SceneSpec {
        if spec.cast.iter().all(|c| c.side.is_some()) {
            return spec;
        }
        let cast: Vec<PersonId> = spec.cast.iter().filter_map(|c| c.actor.person()).collect();
        let manual: BTreeMap<PersonId, String> = spec
            .cast
            .iter()
            .filter_map(|c| Some((c.actor.person()?, format!("side:{}", c.side?.0))))
            .collect();
        let world = we_sim::polity::sides_for(&self.st, &cast, &manual);
        if world.is_empty() {
            return spec;
        }
        let mut next = spec
            .cast
            .iter()
            .filter_map(|c| c.side.map(|s| s.0))
            .max()
            .map_or(1, |m| m + 1);
        let mut ids: BTreeMap<String, u64> = BTreeMap::new();
        for side in spec.cast.iter().filter_map(|c| c.side) {
            ids.insert(format!("side:{}", side.0), side.0);
        }
        let keys: BTreeSet<&String> = world.values().collect();
        for k in keys {
            if !ids.contains_key(k) {
                ids.insert(k.clone(), next);
                next += 1;
            }
        }
        for c in &mut spec.cast {
            if c.side.is_some() {
                continue;
            }
            if let Some(k) = c.actor.person().and_then(|p| world.get(&p)) {
                c.side = ids.get(k).copied().map(we_contracts::keys::SideId);
            }
        }
        spec
    }

    pub(crate) fn open_scene_inner(
        &mut self,
        spec: SceneSpec,
        auto: Option<String>,
    ) -> Result<SceneId, SceneError> {
        let now = self.st.now;
        if spec.start < now {
            return Err(SceneError::StartBeforeClock);
        }
        if spec.cast.is_empty() {
            return Err(SceneError::Spec("empty cast".into()));
        }
        if !(spec.step_seconds() > 0.0) {
            return Err(SceneError::Spec("step must be positive".into()));
        }
        let mut site: Option<SiteId> = None;
        for c in &spec.cast {
            let pid = c
                .actor
                .person()
                .ok_or_else(|| SceneError::Spec("only persons can be cast".into()))?;
            let p = self
                .st
                .people
                .get(pid)
                .ok_or_else(|| SceneError::Spec(format!("unknown person {pid:?}")))?;
            if !p.core.alive || p.body.is_none() {
                return Err(SceneError::Spec(format!("{pid:?} cannot act")));
            }
            if p.scene_held.is_some() {
                return Err(SceneError::Held(c.actor));
            }
            match site {
                None => site = Some(p.core.site),
                Some(s) if s != p.core.site => {
                    return Err(SceneError::Spec("cast is at different sites".into()))
                }
                _ => {}
            }
        }
        let site = site.ok_or_else(|| SceneError::Spec("empty cast".into()))?;
        let spec = self.with_world_sides(spec);
        let (place_kind, light, medium, area, tags) = {
            let g = self
                .graphs
                .get(&site)
                .ok_or(SceneError::NoPlace(spec.place))?;
            let p = g.place(spec.place).ok_or(SceneError::NoPlace(spec.place))?;
            (p.kind, p.light, p.medium, p.area_m2, p.tags.clone())
        };
        let side_m = match stage::arena_side(area) {
            Some(s) => s,
            None => {
                // w3 3.2 step 5: no area, no arena; a fight is impossible.
                self.gap("arena", format!("place has no area: {:?}", spec.place));
                if matches!(spec.kind, SceneKind::Fight) {
                    self.gap("fight", "no arena");
                    return Err(SceneError::Spec("fight: no arena".into()));
                }
                stage::frame_side(spec.cast.len())
            }
        };
        let id: SceneId = self.st.ids.alloc();
        let mut s = Scene::new(
            self.seed,
            spec.key.as_str(),
            spec.kind,
            spec.place,
            spec.start,
            spec.step_seconds(),
            side_m,
        );
        s.place_kind = Some(place_kind);
        s.light = light;
        s.indoors = light != Light::Outdoor && medium != PlaceMedium::Water;
        s.site = Some(site);
        s.tech = self
            .st
            .sites
            .get(site)
            .map(|x| x.tech)
            .unwrap_or(self.spec.tech);
        s.place_tags = tags.iter().map(|t| t.as_str().to_string()).collect();
        if let Some(lt) = spec
            .cast
            .first()
            .and_then(|c| c.actor.person())
            .map(|pid| self.st.clock_of(pid).local(now))
        {
            s.local_min = Some(f64::from(lt.to_std()));
        }
        // The environment of the place (w3 3.6.1, 3.16), then seating by sight in it (w3 3.3).
        let mut envc = crate::upkeep::EnvCache::default();
        let water = medium == PlaceMedium::Water;
        self.refresh_env(&mut s, site, water, &mut envc, now);
        // The scene opens on bodies of now, not of the last day boundary (w3 3.2 `open_body`).
        let who: Vec<PersonId> = spec.cast.iter().filter_map(|c| c.actor.person()).collect();
        let wet = s.env.as_ref().filter(|_| water);
        if let Some(pid) = self.catch_up_bodies(&who, now, wet).first() {
            return Err(SceneError::Spec(format!("{pid:?} cannot act")));
        }
        let placed = self.seat_cast(&spec, s.env.as_ref(), side_m);
        let params = self.or.body.clone();
        for c in &spec.cast {
            let Some(pid) = c.actor.person() else {
                continue;
            };
            let (pos, face) = placed.get(&c.actor).copied().unwrap_or((
                we_core::geo::Xy {
                    x: side_m / 2.0,
                    y: side_m / 2.0,
                },
                0.0,
            ));
            let mut a = SceneActor::person(c.actor, pos);
            a.facing = c.face_deg.unwrap_or(we_core::units::Compass::new(face));
            a.side = c.side;
            a.group = c.group;
            if let Some(p) = self.st.people.get(pid) {
                if let Some(b) = p.body.as_ref() {
                    we_links::population::apply_profile(&mut a, &b.profile);
                    let ctx = self.st.step_ctx(pid, now);
                    a.posture = b.posture;
                    a.asleep = b.asleep();
                    a.pain = crate::observe::pain01(b.pain);
                    let nv = b.needs_view(&ctx, &params);
                    a.needs = Some(we_links::scene::NeedsSnap {
                        hunger: (nv.hunger_pm / 1000.0).clamp(0.0, 1.0),
                        thirst: (nv.thirst_pm / 1000.0).clamp(0.0, 1.0),
                        sleep_debt_h: 0.0,
                    });
                }
                a.job = p.core.occupation.clone();
            }
            self.load_actor(&mut a, pid, now);
            s.actors.insert(c.actor, a);
            self.load_gear(&mut s, c.actor);
        }
        self.load_ties(&mut s, now);
        we_links::society::load_kin(&mut s, &self.st);
        let started = {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            self.links.scene_start(&mut s, &mut w)
        };
        // A refused start drops the scene, so its gaps are told before the error.
        self.scene_gaps(&s);
        started.map_err(|e| SceneError::Link(format!("{e:?}")))?;
        let fight_opened = spec.kind == SceneKind::Fight && we_links::fight::open_fight(&mut s);
        let cast: Vec<ActorId> = spec.cast.iter().map(|c| c.actor).collect();
        // Who is already at the place and not cast is known to the scene (not a visitor).
        let world_seen: BTreeSet<ActorId> = self
            .st
            .people
            .iter()
            .map(|(pid, _)| ActorId::Person(pid))
            .filter(|a| !cast.contains(a))
            .filter(|a| self.st.whereabouts.place_of(*a) == Some(spec.place))
            .collect();
        self.st.scenes.insert(
            id,
            SceneSlot {
                site,
                cast: cast.clone(),
                data: serde_json::Value::Null,
            },
        );
        for a in &cast {
            if let Some(p) = a.person().and_then(|pid| self.st.people.get_mut(pid)) {
                p.scene_held = Some(id);
            }
        }
        self.emit(WorldEvent::SceneOpened {
            scene: id,
            key: spec.key.as_str().to_string(),
            kind: spec.kind,
            site,
            place: spec.place,
            cast: cast.clone(),
            auto: auto.clone(),
        });
        for a in &cast {
            if let Some(x) = s.actors.get(a) {
                if let Some(p) = x.pos {
                    let facing_deg = x.facing.deg();
                    self.emit(WorldEvent::ActorSeated {
                        scene: id,
                        actor: *a,
                        x: p.x,
                        y: p.y,
                        facing_deg,
                    });
                }
            }
        }
        self.scenes.insert(
            id,
            SceneRun {
                id,
                spec,
                site,
                auto,
                scene: s,
                percepts: BTreeMap::new(),
                ready: false,
                idle: 0,
                codes: Vec::new(),
                fight_opened,
                spoke_last: Vec::new(),
                said_now: Vec::new(),
                said_moment: 0,
                water,
                still_run: 0,
                beat: None,
                log: Vec::new(),
                envc,
                visitors: BTreeSet::new(),
                world_seen,
                at_door: BTreeMap::new(),
                busy: BTreeMap::new(),
                asked: BTreeMap::new(),
                greet: BTreeSet::new(),
                called: BTreeSet::new(),
                fight_hits: 0,
                quarry_unseen: 0,
                amb: Ambient::default(),
            },
        );
        Ok(id)
    }

    /// Admits a person to an open scene (w3 8.8): through the door when the place has one, else
    /// at the arena edge. The newcomer acts from the next moment.
    ///
    /// This is an input: it is logged as [`WorldEvent::AdmitRequested`] before the attempt, since a
    /// refused one may have changed the world too (he lives up to now first, and may die on the way).
    pub fn admit(&mut self, id: SceneId, who: PersonId) -> Result<(), SceneError> {
        self.refuse_if_degraded().map_err(SceneError::Commit)?;
        self.emit(WorldEvent::AdmitRequested {
            scene: id,
            person: who,
        });
        self.admit_inner(id, who)
    }

    /// [`Engine::admit`] without the input row (the visitor upkeep and replay). `ActorAdmitted` is
    /// the only world row it logs, and only when it succeeds.
    pub(crate) fn admit_inner(&mut self, id: SceneId, who: PersonId) -> Result<(), SceneError> {
        let actor = ActorId::Person(who);
        let p = self
            .st
            .people
            .get(who)
            .ok_or_else(|| SceneError::Spec(format!("unknown person {who:?}")))?;
        if !p.core.alive || p.body.is_none() {
            return Err(SceneError::Spec(format!("{who:?} cannot act")));
        }
        if p.scene_held.is_some() {
            return Err(SceneError::Held(actor));
        }
        let run = self.scenes.get(&id).ok_or(SceneError::Unknown)?;
        if p.core.site != run.site {
            return Err(SceneError::Spec("the person is at another site".into()));
        }
        // He comes in with the body of now, but never past the start of his first moment.
        let to = run.next_time().min(self.st.now);
        let wet = run.scene.env.clone().filter(|_| run.water);
        if !self.catch_up_bodies(&[who], to, wet.as_ref()).is_empty() {
            return Err(SceneError::Spec(format!("{who:?} cannot act")));
        }
        let body = self.st.people.get(who).and_then(|p| p.body.as_ref());
        let profile = body.map(|b| (b.profile.clone(), b.posture));
        let run = self.scenes.get_mut(&id).ok_or(SceneError::Unknown)?;
        let door = run.scene.door_xy.is_some();
        let side = run.scene.side_m;
        let door_at = run.scene.door_xy.unwrap_or(we_core::geo::Xy {
            x: side / 2.0,
            y: 0.0,
        });
        // w3 8.4 (3): an arrival takes the door point, or the next free point along its wall.
        let taken: Vec<we_core::geo::Xy> =
            run.scene.actors.values().filter_map(|x| x.pos).collect();
        let pos = stage::wall_spot(door_at, &taken, side);
        let mut a = SceneActor::person(actor, pos);
        a.facing = we_core::units::Compass::new(stage::facing(
            pos,
            we_core::geo::Xy {
                x: side / 2.0,
                y: side / 2.0,
            },
        ));
        if let Some((prof, posture)) = profile {
            we_links::population::apply_profile(&mut a, &prof);
            a.posture = posture;
        }
        let now = self.st.now;
        self.load_actor(&mut a, who, now);
        let Some(run) = self.scenes.get_mut(&id) else {
            return Err(SceneError::Unknown);
        };
        run.scene.actors.insert(actor, a);
        let mut sc = std::mem::replace(
            &mut run.scene,
            Scene::new(self.seed, "", SceneKind::Daily, PlaceId(0), now, 1.0, 1.0),
        );
        self.load_gear(&mut sc, actor);
        self.load_ties(&mut sc, now);
        we_links::society::load_kin(&mut sc, &self.st);
        // The wounds he brings are old: they do not frighten him as new ones (w2 3.10 c).
        we_links::body::note_wounds(&mut sc, actor);
        let Some(run) = self.scenes.get_mut(&id) else {
            return Err(SceneError::Unknown);
        };
        run.scene = sc;
        let place = run.spec.place;
        if let Some(slot) = self.st.scenes.get_mut(id) {
            slot.cast.push(actor);
        }
        if let Some(p) = self.st.people.get_mut(who) {
            p.scene_held = Some(id);
        }
        crate::engine::put(&mut self.st, actor, place);
        self.emit(WorldEvent::ActorAdmitted {
            scene: id,
            actor,
            door,
        });
        Ok(())
    }

    /// Tells the world the gaps the links noted in a scene (`Scene.diag`): each goes to the gap
    /// ledger of the world state under its own code and subject, and to the log as `core.gap` the
    /// first time. The ledger knows what it was told, so a scene may be read again at any point.
    /// Every row counts: a link notes only gaps there (w2 5), never a refusal the rules ask for or a
    /// mark of its own.
    fn scene_gaps(&mut self, s: &Scene) {
        let told = s.diag.iter();
        let fresh = told.filter_map(|d| self.st.gap(d.code.clone(), &d.subject)).collect();
        self.log_sim(fresh);
    }

    /// Brings the bodies of `who` (people of one site) that are behind `to` up to it, before anything
    /// of a scene touches them: the world steps a body at the day boundary only, so a cursor can be
    /// hours old. They live the time as the daily tick would have them live it: in and around a
    /// dwelling, dressed for its air, at the logged mean MET. Only a body that is in the water already
    /// spends it in `wet`, the environment of the water place it is at. Returns who died on the way
    /// (nothing of the death is recorded here).
    fn step_bodies_to(
        &mut self,
        who: &[PersonId],
        to: Instant,
        wet: Option<&we_contracts::env::EnvPoint>,
    ) -> Vec<PersonId> {
        let late: Vec<PersonId> = who.iter().copied().filter(|p| self.is_behind(*p, to)).collect();
        let Some(site) = late
            .first()
            .and_then(|p| self.st.people.get(*p))
            .map(|p| p.core.site)
        else {
            return Vec::new();
        };
        let room = match we_sim::sky::sheltered_env(&self.st, &self.or, site, to) {
            Some(e) => e,
            None => {
                self.gap("sim.daily.no_weather", format!("{site:?}"));
                we_contracts::body::BodyEnv::default()
            }
        };
        // No slices only where there is no weather: the gap above.
        let slices = self
            .st
            .sites
            .get(site)
            .zip(self.or.weather.as_ref())
            .and_then(|(s, wx)| {
                we_sim::sky::shelter_slices(wx.as_ref(), s.lat, s.lon, s.day_min, to)
            })
            .unwrap_or_default();
        let mut dead = Vec::new();
        for pid in late {
            let ctx = self.st.step_ctx(pid, to);
            let Some(p) = self.st.people.get_mut(pid) else {
                continue;
            };
            let from = p.cursor;
            let secs = to.since(from).as_seconds_f64();
            let met = we_sim::daily::mean_met(
                std::mem::take(&mut p.ext.met_min),
                std::mem::take(&mut p.ext.met_cover_min),
                secs / 60.0,
            );
            let Some(b) = p.body.as_mut() else { continue };
            let params = &self.or.body;
            // The body's own events of this time are not told, as those of the daily tick are not.
            let mut untold = Vec::new();
            if let Some(e) = wet.filter(|_| b.water.in_water) {
                let env = e.body_env(Some(b.bsa_m2()));
                let act = we_body::body::BodyAction {
                    met,
                    ..we_body::body::BodyAction::default()
                };
                b.step(secs, &env, &act, &ctx, params, &mut untold);
            } else {
                we_sim::daily::step_sheltered(
                    b, &slices, &room, from, to, met, &ctx, params, &mut untold,
                );
            }
            p.cursor = to;
            if !b.vit.alive {
                dead.push(pid);
            }
        }
        dead
    }

    /// The person lives, and his body has not been simulated up to `to` yet.
    fn is_behind(&self, p: PersonId, to: Instant) -> bool {
        self.st
            .people
            .get(p)
            .is_some_and(|x| x.core.alive && x.body.is_some() && x.cursor < to)
    }

    /// `step_bodies_to` for people who are not in a scene yet: who dies on the way is dead in the
    /// world, by the cause of his body. Returns them.
    fn catch_up_bodies(
        &mut self,
        who: &[PersonId],
        to: Instant,
        wet: Option<&we_contracts::env::EnvPoint>,
    ) -> Vec<PersonId> {
        let dead = self.step_bodies_to(who, to, wet);
        let mut rows: Vec<(PersonId, String)> = Vec::new();
        for pid in &dead {
            let body = self.st.people.get(*pid).and_then(|p| p.body.as_ref());
            let cause = match body.and_then(|b| b.vit.death_cause) {
                Some(c) => kind_code(&c),
                None => {
                    self.gap("world.scene.death_cause", format!("{pid:?}"));
                    UNKNOWN_DEATH.to_string()
                }
            };
            rows.push((*pid, cause));
        }
        let ev = we_sim::life::apply_deaths(&mut self.st, &rows, to);
        self.log_sim(ev);
        dead
    }

    /// The cast at the start of a due moment: bodies still behind it (the scene starts later than it
    /// was opened, or somebody came in between two moments) are brought up to it, and the scene copies
    /// follow. A death on the way is recorded by the moment itself, with the cause of the body.
    fn cast_to_moment(&mut self, run: &mut SceneRun, at: Instant) {
        let present = run.scene.present().into_iter();
        let late: Vec<PersonId> = present
            .filter_map(|a| a.person())
            .filter(|p| self.is_behind(*p, at))
            .collect();
        if late.is_empty() {
            return;
        }
        let wet = run.scene.env.as_ref().filter(|_| run.water);
        self.step_bodies_to(&late, at, wet);
        for pid in late {
            let a = ActorId::Person(pid);
            let fights = run.scene.fight.as_ref().is_some_and(|f| f.sides.contains_key(&a));
            let body = self.st.people.get(pid).and_then(|p| p.body.as_ref());
            if let (Some(b), Some(x)) = (body, run.scene.actors.get_mut(&a)) {
                follow_body(x, b, !fights || run.water);
            }
        }
        self.sync_fight_sheets(run, at);
    }

    /// A person the fight killed (`FightStatus::Dead`: a choke, a shock death) dies in his world body
    /// too, by the cause the fight told; a body that is dead already keeps its own cause. A cause the
    /// fight cannot give a body (`body_death`) is a gap.
    fn fight_deaths(&mut self, run: &SceneRun, told: &BTreeMap<ActorId, String>) {
        let Some(f) = run.scene.fight.as_ref() else {
            return;
        };
        for (a, cause) in told {
            if !f.has_status(*a, we_contracts::scales::FightStatus::Dead) {
                continue;
            }
            let Some(b) = a
                .person()
                .and_then(|p| self.st.people.get_mut(p))
                .and_then(|p| p.body.as_mut())
                .filter(|b| b.vit.alive)
            else {
                continue;
            };
            match body_death(cause, !b.wounds.is_empty()) {
                Some(c) => {
                    b.die_from_fight(c, &mut Vec::new());
                }
                None => self.gap("world.scene.body_death", format!("{a} {cause}")),
            }
        }
    }

    /// The rest of a scene actor from the world person (w3 3.2): the wounds, blood loss and
    /// consciousness of the body, the skill sheet of the mind, the languages.
    fn load_actor(&self, a: &mut SceneActor, pid: PersonId, now: Instant) {
        let Some(p) = self.st.people.get(pid) else {
            return;
        };
        a.world_body = p.body.is_some();
        if let Some(b) = p.body.as_ref() {
            a.alive = b.vit.alive;
            a.unconscious = b.vit.loc_cause.is_some();
            if b.blood.lost_l.is_finite() {
                a.sheet.blood_lost_l = b.blood.lost_l.max(0.0);
            }
            // Body wounds become sheet wounds (the contract wound keeps the body's extra fields).
            a.sheet.wounds = b.wounds.iter().map(we_contracts::body::Wound::from).collect();
        }
        let years = p.econ.job.as_ref().and_then(|j| j.years);
        if let Ok(sk) = we_mind::mind::skills::skill_sheet(
            self.seed,
            pid,
            p.core.occupation.as_deref(),
            years,
            &p.mind.learned,
        ) {
            a.sheet.skills = we_mind::mind::skills::all_skills()
                .filter_map(|s| sk.0.get(usize::from(s.0)).map(|l| (s, *l)))
                .collect();
        }
        a.langs = p.langs.iter().map(|l| (l.lang, l.level)).collect();
        a.native = p.langs.first().map(|l| l.lang);
        a.home_lang = a.native;
        let _ = now;
    }

    /// The gear of a cast member from the world item registry (w3 3.13): every item he holds,
    /// wears or carries becomes a scene item with its holder and slot, and what is in his hands
    /// fills his hands in order. Items already in the scene keep their scene state, and one used up in
    /// the scene stays gone: the world hears of it only at the close.
    pub(crate) fn load_gear(&self, s: &mut Scene, actor: ActorId) {
        let items: Vec<we_contracts::items::Item> =
            self.st.items.on(actor).into_iter().cloned().collect();
        for it in items {
            let we_contracts::items::ItemAt::Person { slot, .. } = it.at else {
                continue;
            };
            if s.consumed.contains(&it.id) {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(slot_in) = s.items.entry(it.id) {
                let spec = it.spec.as_str();
                let mut x = we_links::scene::SceneItem::new(it.id, spec, it.kind, it.mass_kg);
                x.holder = Some(actor);
                x.slot = Some(slot);
                x.state = it.state;
                x.worn = slot == we_contracts::scales::PersonSlot::Worn;
                x.wet = it.state == we_contracts::scales::ItemState::Wet;
                if it.kind == we_contracts::scales::ItemKind::Weapon {
                    x.weapon = we_contracts::keys::WeaponKey::new(spec).ok();
                }
                x.torch = spec == "torch";
                slot_in.insert(x);
            }
            if slot == we_contracts::scales::PersonSlot::Hand {
                if let Some(a) = s.actors.get_mut(&actor) {
                    if a.hands.contains(&Some(it.id)) {
                        continue;
                    }
                    if let Some(h) = a.hands.iter_mut().find(|h| h.is_none()) {
                        *h = Some(it.id);
                    }
                }
            }
        }
    }

    /// Ties between the persons of a scene from the world tie book: (closeness, trust).
    fn load_ties(&self, s: &mut Scene, now: Instant) {
        let ids: Vec<PersonId> = s.actors.keys().filter_map(|a| a.person()).collect();
        let cfg = &self.or.mind.ties;
        for a in &ids {
            let day_min = self.st.clock_of(*a).local(now).day_minutes;
            let mut row = BTreeMap::new();
            for b in &ids {
                if a == b || self.st.ties.get(*a, *b).is_none() {
                    continue;
                }
                let m = now.minute().0;
                let nb = we_mind::person::ties::NoBases;
                let close = self.st.ties.value(
                    *a,
                    *b,
                    we_mind::person::ties::TieAxis::Close,
                    m,
                    &nb,
                    day_min,
                    cfg,
                );
                let trust = self.st.ties.value(
                    *a,
                    *b,
                    we_mind::person::ties::TieAxis::Trust,
                    m,
                    &nb,
                    day_min,
                    cfg,
                );
                row.insert(ActorId::Person(*b), (close, trust));
            }
            if let Some(x) = s.actors.get_mut(&ActorId::Person(*a)) {
                for (k, v) in row {
                    x.ties.insert(k, v);
                }
            }
        }
    }

    /// Runs every scene moment that is due and decided. Returns whether anything happened.
    pub(crate) fn run_scenes(&mut self) -> Result<bool, EngineError> {
        let mut progress = false;
        let ids: Vec<SceneId> = self.scenes.keys().copied().collect();
        for id in ids {
            // Bounded: a scene cannot resolve more moments than its cap in one pass.
            for _ in 0..=u32::from(u16::MAX) {
                let now = self.st.now;
                // Before the inputs of a due moment: the environment of its minute and the world
                // arrivals at the door (w3 3.6.1, 3.14).
                if let Some(mut r) = self.scenes.remove(&id) {
                    let due = !r.ready && r.next_time() <= now;
                    if due {
                        let (site, water, at) = (r.site, r.water, r.next_time());
                        let mut c = std::mem::take(&mut r.envc);
                        self.refresh_env(&mut r.scene, site, water, &mut c, at);
                        r.envc = c;
                        self.cast_to_moment(&mut r, at);
                    }
                    self.scenes.insert(id, r);
                    if due {
                        self.arrivals(id);
                    }
                }
                let Some(run) = self.scenes.get_mut(&id) else {
                    break;
                };
                if run.next_time() > now {
                    break;
                }
                if !run.ready {
                    let reg = self.links;
                    let mut percepts = BTreeMap::new();
                    // The perceive point runs only after a clean before_inputs (w2 3.1).
                    let r = reg
                        .before_inputs(&mut run.scene)
                        .and_then(|()| reg.perceive(&mut run.scene, &mut percepts));
                    run.percepts = percepts;
                    run.ready = true;
                    progress = true;
                    if let Err(e) = r {
                        // The moment never reaches its inputs: the scene fails (w2 3.1).
                        self.fail_scene(id, &e)?;
                        break;
                    }
                }
                if !self.scene_decided(id) {
                    break;
                }
                self.resolve_moment(id)?;
                progress = true;
            }
        }
        Ok(progress)
    }

    /// External controllers of the cast that still owe a decision for the current moment.
    pub(crate) fn scene_decided(&self, id: SceneId) -> bool {
        let Some(run) = self.scenes.get(&id) else {
            return true;
        };
        self.sessions.values().all(|s| {
            let in_scene = self
                .st
                .people
                .get(s.person)
                .is_some_and(|p| p.scene_held == Some(id));
            let able = run
                .scene
                .actors
                .get(&ActorId::Person(s.person))
                .is_some_and(|a| a.able());
            !in_scene || !able || s.autopilot || s.died || s.pending.is_some()
        })
    }

    fn resolve_moment(&mut self, id: SceneId) -> Result<(), EngineError> {
        let Some(mut run) = self.scenes.remove(&id) else {
            return Ok(());
        };
        let reg = self.links;
        let i = run.scene.moment;
        let at = run.next_time();
        let t_end = run.time_of(i + 1);
        let by_person: BTreeMap<PersonId, we_contracts::keys::ControllerId> = self
            .sessions
            .values()
            .filter(|s| !s.autopilot && !s.died)
            .map(|s| (s.person, s.controller))
            .collect();
        // The decisions of the controllers are taken first, so that the order can read the
        // seconds of each act (w3 3.12 step 1).
        let mut decided: BTreeMap<ActorId, crate::control::Pending> = BTreeMap::new();
        for a in run.scene.present() {
            let Some(c) = a.person().and_then(|p| by_person.get(&p).copied()) else {
                continue;
            };
            if let Some(p) = self.sessions.get_mut(&c).and_then(|s| s.pending.take()) {
                decided.insert(a, p);
            }
        }
        // Order (w3 3.12 step 1): reaction time of the body (240 ms / reaction capacity), then
        // the seconds of the chosen act (0 if unknown), then id; actors without a body go last.
        let order: Vec<ActorId> = {
            let rows: Vec<(ActorId, f64, f64)> = run
                .scene
                .present()
                .into_iter()
                .map(|a| {
                    let secs = decided
                        .get(&a)
                        .map_or(0.0, |p| self.pending_seconds(a, p, at));
                    (a, self.reaction_of(a, at), secs)
                })
                .collect();
            stage::resolve_order(&rows)
        };
        let mut moves: Moves = BTreeMap::new();
        let mut inbox: BTreeMap<ActorId, Inbox> = BTreeMap::new();
        let mut views: BTreeMap<ActorId, OutcomeView> = BTreeMap::new();
        let mut fight_moves: BTreeMap<ActorId, moment::MoveSpec> = BTreeMap::new();
        let mut verb_of: BTreeMap<ActorId, String> = BTreeMap::new();
        let mut intents: Vec<MomentIntent> = Vec::new();
        let mut leaving: Vec<(ActorId, Option<PlaceId>)> = Vec::new();
        let mut spoke: Vec<ActorId> = Vec::new();
        let mut acted = false;
        // The first link error of the moment (w2 3.1): it stops the moment and fails the scene.
        let mut link_err: Option<we_links::LinkError> = None;
        // The default fight moves of this moment, chosen when the first NPC fighter is reached.
        let mut npc_fight: Option<BTreeMap<ActorId, we_contracts::fight::Move>> = None;
        for a in order {
            let able = run.scene.actors.get(&a).is_some_and(|x| x.able());
            let ctrl = a.person().and_then(|p| by_person.get(&p).copied());
            let pending = decided.remove(&a);
            if !able {
                // An actor who can no longer act breaks off his long act.
                run.busy.remove(&a);
                self.interrupt_acts_of(a, Some(&run), at);
                continue;
            }
            // A long act is a process of the acts store; one that ended elsewhere is no longer
            // a continuation.
            if run.busy.contains_key(&a) && self.going_acts(a).is_empty() {
                run.busy.remove(&a);
            }
            // A long act still running (w3 3.12 step 4): Continue or the same free act goes on
            // (its process advances in the long-act step of the moment); anything else breaks
            // it off.
            if let Some((verb, _left)) = run.busy.get(&a).cloned() {
                let same = match pending.as_ref().map(|p| &p.kind) {
                    None | Some(MenuKind::Continue) => true,
                    Some(MenuKind::Free { frame }) => frame.class.as_str() == verb,
                    _ => false,
                };
                if same {
                    if let Some((text, volume, act)) = pending.as_ref().and_then(|p| p.say.clone())
                    {
                        let to = pending.as_ref().and_then(|p| p.to);
                        self.utter(&mut run, id, a, &text, volume, act, to, &mut inbox);
                        spoke.push(a);
                    }
                    if let Ok(v) = VerbKey::new(&verb) {
                        views.insert(
                            a,
                            OutcomeView {
                                verb: v.clone(),
                                // Settled by the long-act step below (done, going or stopped).
                                feel: Feel::Going,
                                degree: None,
                                refusal: None,
                                issues: Vec::new(),
                            },
                        );
                        intents.push(MomentIntent::new(
                            a,
                            v,
                            if ctrl.is_some() {
                                IntentSource::Controller
                            } else {
                                IntentSource::Npc
                            },
                        ));
                    }
                    verb_of.insert(a, verb);
                    acted = true;
                    continue;
                }
                run.busy.remove(&a);
                self.interrupt_acts_of(a, Some(&run), at);
            }
            match (ctrl, pending) {
                (Some(_), Some(p)) => {
                    let mut rec = MoveRec::default();
                    let mut view: Option<OutcomeView> = None;
                    match &p.kind {
                        MenuKind::Link { action, target } => {
                            let verb = kind_code(action);
                            rec.action = Some(*action);
                            rec.target = target.clone();
                            match reg.apply(
                                &mut run.scene,
                                a,
                                &we_links::scene::Intent::new(*action, target.clone()),
                            ) {
                                Ok(res) => {
                                    if !res.done {
                                        let cause = res
                                            .reason
                                            .as_ref()
                                            .map(kind_code)
                                            .unwrap_or_else(|| "refused".into());
                                        self.emit(WorldEvent::MoveFailed {
                                            scene: id,
                                            actor: a,
                                            cause,
                                        });
                                    }
                                    view = VerbKey::new(&verb).ok().map(|v| OutcomeView {
                                        verb: v,
                                        feel: res.feel.unwrap_or(if res.done {
                                            Feel::Done
                                        } else {
                                            Feel::Refused
                                        }),
                                        degree: None,
                                        refusal: None,
                                        issues: Vec::new(),
                                    });
                                }
                                Err(e) => {
                                    link_err = Some(e);
                                    break;
                                }
                            }
                            verb_of.insert(a, verb);
                            acted = true;
                        }
                        MenuKind::Fight { key, target } => {
                            rec.fight = Some(key.clone());
                            rec.target = target.map(Target::Actor).unwrap_or(Target::None);
                            fight_moves.insert(
                                a,
                                moment::MoveSpec {
                                    key: key.clone(),
                                    target: *target,
                                    forced: false,
                                },
                            );
                            verb_of.insert(a, key.clone());
                            view = VerbKey::new(key).ok().map(|v| OutcomeView {
                                verb: v,
                                feel: Feel::Done,
                                degree: None,
                                refusal: None,
                                issues: Vec::new(),
                            });
                            acted = true;
                        }
                        MenuKind::Leave { to } | MenuKind::Go { to } => {
                            rec.verb = Some("leave".into());
                            rec.target = Target::Place(*to);
                            leaving.push((a, Some(*to)));
                            verb_of.insert(a, "leave".into());
                            acted = true;
                        }
                        MenuKind::World { verb, .. } => {
                            rec.verb = Some(verb.clone());
                            verb_of.insert(a, verb.clone());
                            // The safe verbs (look around, listen, be silent) leave the moment idle.
                            if !crate::observe::SAFE_VERBS.contains(&verb.as_str()) {
                                acted = true;
                            }
                        }
                        MenuKind::Free { frame } => {
                            // A free act (w3 3.12 step 4): the acts pipeline through the family
                            // dispatcher, bounded by the step; a longer act keeps running.
                            if let (Some(c), Some(pid)) = (ctrl, a.person()) {
                                let r = self.dispatch_free_in(c, pid, frame, Some(&run));
                                // An act longer than the step (or durative) runs on as a
                                // process of the acts store (s11 3.10).
                                let going = r.going;
                                if going {
                                    run.busy.insert(a, (r.verb.clone(), r.seconds));
                                }
                                if !r.done && !going {
                                    self.emit(WorldEvent::MoveFailed {
                                        scene: id,
                                        actor: a,
                                        cause: "act.refused".into(),
                                    });
                                }
                                rec.verb = Some(r.verb.clone());
                                view = VerbKey::new(&r.verb).ok().map(|v| OutcomeView {
                                    verb: v,
                                    feel: if going {
                                        Feel::Going
                                    } else if !r.done {
                                        Feel::Refused
                                    } else {
                                        Feel::Done
                                    },
                                    degree: None,
                                    refusal: None,
                                    issues: Vec::new(),
                                });
                                verb_of.insert(a, r.verb);
                                acted = true;
                            }
                        }
                        MenuKind::Wait | MenuKind::Continue => {
                            verb_of.insert(a, "wait".into());
                        }
                    }
                    if let Some((text, volume, act)) = p.say.clone() {
                        rec.speech = Some(volume);
                        self.utter(&mut run, id, a, &text, volume, act, p.to, &mut inbox);
                        spoke.push(a);
                        acted = true;
                    }
                    if let Some(v) = view {
                        views.insert(a, v);
                    }
                    if let Some(v) = verb_of.get(&a).and_then(|v| VerbKey::new(v).ok()) {
                        let mut mi = MomentIntent::new(a, v, IntentSource::Controller);
                        mi.say = p.say.as_ref().map(|s| s.0.clone());
                        mi.volume = p.say.as_ref().map(|s| s.1);
                        mi.act = p.say.as_ref().map(|s| s.2);
                        intents.push(mi);
                    }
                    moves.insert(a, rec);
                }
                _ => {
                    // NPC policy (w3 3.9): the fight has its own default rules; elsewhere the
                    // utility policy of the links picks an offered action or waits.
                    if run.scene.fight_live() {
                        // A fighter nobody drives takes the s10 default FightController move
                        // (ARCHITECTURE 9.5), chosen once per moment over the scene's fight.
                        let fighting = run
                            .scene
                            .fight
                            .as_ref()
                            .is_some_and(|f| f.bodies.contains_key(&a));
                        if !fighting {
                            continue;
                        }
                        let chosen = npc_fight
                            .get_or_insert_with(|| we_links::fight::default_moves(&mut run.scene));
                        let Some(mv) = chosen.get(&a).cloned() else {
                            continue;
                        };
                        let target = match we_links::fight::scene_target(mv.target.as_ref()) {
                            Ok(t) => t,
                            Err(t) => {
                                self.gap("world.scene.npc_fight_target", format!("{a:?} {t:?}"));
                                continue;
                            }
                        };
                        let key = mv.key.as_str().to_string();
                        fight_moves.insert(
                            a,
                            moment::MoveSpec {
                                key: key.clone(),
                                // The settle view of the move, read against the fight rows: an item
                                // or zone target stays on the MoveRec (the fight gets it) and is
                                // None here exactly as it is None on the rows the move made.
                                target: fight_row_target(&target),
                                forced: false,
                            },
                        );
                        moves.insert(
                            a,
                            MoveRec {
                                fight: Some(key.clone()),
                                target,
                                ..MoveRec::default()
                            },
                        );
                        if let Ok(v) = VerbKey::new(&key) {
                            let mut mi = MomentIntent::new(a, v, IntentSource::Npc);
                            mi.target = mv.target.clone();
                            intents.push(mi);
                        }
                        verb_of.insert(a, key);
                        acted = true;
                        continue;
                    }
                    if let Some(intent) = we_links::attend::utility_policy(reg, &mut run.scene, a) {
                        let rec = MoveRec {
                            action: Some(intent.action),
                            target: intent.target.clone(),
                            ..MoveRec::default()
                        };
                        let verb = kind_code(&intent.action);
                        match reg.apply(&mut run.scene, a, &intent) {
                            Ok(res) => {
                                if !res.done {
                                    let cause = res
                                        .reason
                                        .as_ref()
                                        .map(kind_code)
                                        .unwrap_or_else(|| "refused".into());
                                    self.emit(WorldEvent::MoveFailed {
                                        scene: id,
                                        actor: a,
                                        cause,
                                    });
                                }
                            }
                            Err(e) => {
                                link_err = Some(e);
                                break;
                            }
                        }
                        if let Ok(v) = VerbKey::new(&verb) {
                            intents.push(MomentIntent::new(a, v, IntentSource::Npc));
                        }
                        verb_of.insert(a, verb);
                        moves.insert(a, rec);
                        acted = true;
                    }
                    // NPC speech (w3 3.11 "must speak", \[NEW\] lines of stage::npc_reply): a
                    // visitor just in greets; whoever was addressed answers.
                    let line = if run.greet.remove(&a) {
                        Some((SpeechAct::Greeting, "Good day.", None))
                    } else if let Some((asker, heard)) = run.asked.remove(&a) {
                        let hostile = match (
                            run.scene.actors.get(&a).and_then(|x| x.side),
                            run.scene.actors.get(&asker).and_then(|x| x.side),
                        ) {
                            (Some(x), Some(y)) => x != y,
                            _ => false,
                        };
                        stage::npc_reply(heard, hostile).map(|(act, t)| (act, t, Some(asker)))
                    } else {
                        None
                    };
                    if let Some((act, text, to)) = line {
                        let text = SpeechText(text.to_string());
                        self.utter(&mut run, id, a, &text, Volume::Normal, act, to, &mut inbox);
                        // A greeting answered is not answered again (no ping-pong of greetings).
                        if let Some(t) = to {
                            if act == SpeechAct::Greeting
                                && run.asked.get(&t) == Some(&(a, SpeechAct::Greeting))
                            {
                                run.asked.remove(&t);
                            }
                        }
                        spoke.push(a);
                        acted = true;
                        if let (Ok(v), false) = (VerbKey::new("speak"), verb_of.contains_key(&a)) {
                            let mut mi = MomentIntent::new(a, v, IntentSource::Npc);
                            mi.say = Some(text);
                            mi.volume = Some(Volume::Normal);
                            mi.act = Some(act);
                            intents.push(mi);
                            verb_of.insert(a, "speak".into());
                        }
                    }
                }
            }
        }
        if let Some(e) = link_err {
            self.scenes.insert(id, run);
            return self.fail_scene(id, &e);
        }
        // Long acts (s11 3.10, 8.6): the processes of the present cast advance by the step;
        // the view of each actor shows whether his act is done, going on or broken off.
        for rep in self.advance_acts(&run, at) {
            let feel = match rep.state {
                we_acts::ProcState::Going => {
                    let left = self.st.acts.processes.get(&rep.id).map(|p| p.left_s());
                    if let (Some(b), Some(left)) = (run.busy.get_mut(&rep.actor), left) {
                        b.1 = left;
                    }
                    Feel::Going
                }
                we_acts::ProcState::Done => {
                    run.busy.remove(&rep.actor);
                    rep.feel
                }
                we_acts::ProcState::Stopped => {
                    run.busy.remove(&rep.actor);
                    self.emit(WorldEvent::MoveFailed {
                        scene: id,
                        actor: rep.actor,
                        cause: "act.interrupted".into(),
                    });
                    Feel::Stopped
                }
            };
            if let Some(v) = views.get_mut(&rep.actor) {
                v.feel = feel;
            }
        }
        // Fighters lying before the packet (w3 3.12 step 5).
        let prone0: BTreeSet<ActorId> = run
            .scene
            .fight
            .as_ref()
            .map(|f| {
                f.bodies
                    .iter()
                    .filter(|(_, s)| s.conditions.keys().any(|k| k.as_str() == "prone"))
                    .map(|(a, _)| *a)
                    .collect()
            })
            .unwrap_or_default();
        let fainted0: BTreeSet<ActorId> = run
            .scene
            .fight
            .as_ref()
            .map(|f| {
                f.bodies
                    .iter()
                    .filter(|(_, s)| {
                        s.conditions
                            .keys()
                            .any(|k| k.as_str() == crate::faint::FAINTED)
                    })
                    .map(|(a, _)| *a)
                    .collect()
            })
            .unwrap_or_default();
        let was_fight = run.scene.fight_live();
        let events = match reg.resolve(&mut run.scene, &moves) {
            Ok(ev) => ev,
            Err(e) => {
                // The moment is not resolved on partial events: the scene fails (w2 3.1).
                self.scenes.insert(id, run);
                return self.fail_scene(id, &e);
            }
        };
        self.keep_attacks(&mut run.scene);
        let outcomes = events.len() as u32;
        let rows: Vec<moment::FightRow> = events
            .iter()
            .filter_map(|ev| match &ev.kind {
                we_links::scene::SceneEventKind::Fight { code, forced, .. } => Some(moment::FightRow::flagged(
                    code,
                    ev.actor,
                    fight_row_target(&ev.target),
                    *forced,
                )),
                _ => None,
            })
            .collect();
        // Faint rows reach the bodies (w3 3.15 body_faint).
        self.body_faint(&mut run, id, &rows, &fainted0);
        // Settle every fought move (w3 3.12.1): a failure row or a failed rise makes the row
        // not done; a successful bare move is replaced by the richer row of the same deed.
        for (a, mv) in &fight_moves {
            let verb = verb_of.get(a).cloned().unwrap_or_default();
            let s = moment::settle(*a, true, &rows, &prone0, &verb, Some(mv));
            if s.failed {
                let cause = s
                    .fail
                    .map(|j| rows[j].code.clone())
                    .unwrap_or_else(|| "rise_failed".into());
                self.emit(WorldEvent::MoveFailed {
                    scene: id,
                    actor: *a,
                    cause,
                });
                if let Some(v) = views.get_mut(a) {
                    v.feel = Feel::Stopped;
                }
            } else if let Some(j) = moment::deed_row(*a, mv, &rows) {
                if let (Some(v), Ok(k)) = (views.get_mut(a), VerbKey::new(&rows[j].code)) {
                    v.verb = k;
                }
            }
        }
        // Percepts after the resolution (w3 3.12 perceive_rows), on a probe copy so that the
        // perception links do not act twice on the scene.
        let after: BTreeMap<ActorId, Vec<Percept>> = {
            let mut probe = run.scene.clone();
            let mut p = BTreeMap::new();
            if let Err(e) = reg.perceive(&mut probe, &mut p) {
                self.scenes.insert(id, run);
                return self.fail_scene(id, &e);
            }
            p
        };
        let mut heard: BTreeMap<ActorId, BTreeSet<ActorId>> = BTreeMap::new();
        for (who, b) in &inbox {
            for h in &b.heard {
                if let (Some(sp), true) = (h.from, h.item.level > HearLevel::None) {
                    heard.entry(*who).or_default().insert(sp);
                }
            }
        }
        let sensed = moment::Sensed {
            percepts: Some(&after),
            heard,
        };
        // Felt contacts (w3 3.12.2).
        for (t, j) in moment::felt_contacts(&rows, &sensed) {
            let code = rows[j].code.clone();
            inbox.entry(t).or_default().felt.push(FeltItem {
                kind: felt_kind(&code),
                from: None,
                part: None,
                strength: None,
                bearing: None,
            });
            self.emit(WorldEvent::Felt {
                scene: id,
                target: t,
                code,
            });
        }
        for ev in &events {
            let code = kind_code(&ev.kind);
            if let (we_links::scene::SceneEventKind::Touch, Target::Actor(t)) =
                (&ev.kind, &ev.target)
            {
                inbox.entry(*t).or_default().felt.push(FeltItem {
                    kind: FeltKind::Touch,
                    from: None,
                    part: None,
                    strength: None,
                    bearing: None,
                });
                self.emit(WorldEvent::Felt {
                    scene: id,
                    target: *t,
                    code: code.clone(),
                });
            }
            let code = match &ev.kind {
                we_links::scene::SceneEventKind::Fight { code, .. } => code.clone(),
                _ => code,
            };
            // Blows that landed (w3 3.15: `hits` = hit and free_strike rows of the fight log).
            if matches!(code.as_str(), "hit" | "free_strike")
                && matches!(ev.kind, we_links::scene::SceneEventKind::Fight { .. })
            {
                run.fight_hits = run.fight_hits.saturating_add(1);
            }
            if !run.codes.contains(&code) {
                run.codes.push(code);
            }
        }
        acted |= was_fight || !events.is_empty();
        // Wounds and other effects leave the scene as effects on the world state.
        let fx = std::mem::take(&mut run.scene.effects);
        if !fx.is_empty() {
            match we_sim::apply_effects(&mut self.st, &self.or, &fx, None, at) {
                Ok(ev) => self.log_sim(ev),
                Err(e) => self.gap("world.scene.effects", e.to_string()),
            }
        }
        // Tie shifts from perceived fight deeds (w3 3.12.5) and the salience of the moment.
        let present_now = run.scene.present();
        self.tie_shifts(id, &rows, &after, &present_now, at);
        for a in &present_now {
            if let Some((emotion, strength)) = moment::moment_salience(*a, &rows) {
                self.emit(WorldEvent::Salient {
                    scene: id,
                    actor: *a,
                    emotion: emotion.to_string(),
                    strength,
                });
            }
        }
        // Body tick (w3 3.12.3 - 3.12.4), the body events as perceived (3.12.6).
        self.body_tick(
            &mut run,
            id,
            at,
            t_end,
            &fight_moves,
            &verb_of,
            &moves,
            &after,
            &mut inbox,
        );
        // The cause is the world body's own, else the one the scene told with the death (a choke or
        // a shock death of the fight, a hazard); a death nobody gave a cause for is a gap.
        let told = told_deaths(&events);
        self.fight_deaths(&run, &told);
        let gone: Vec<(PersonId, Option<String>)> = run
            .scene
            .actors
            .iter()
            .filter(|(_, x)| !x.alive)
            .filter_map(|(a, _)| a.person())
            .filter_map(|p| self.st.people.get(p).filter(|x| x.core.alive).map(|x| (p, x)))
            .map(|(p, x)| {
                let own = x.body.as_ref().and_then(|b| b.vit.death_cause);
                let cause = own
                    .map(|c| kind_code(&c))
                    .or_else(|| told.get(&ActorId::Person(p)).cloned());
                (p, cause)
            })
            .collect();
        let mut dead: Vec<(PersonId, String)> = Vec::new();
        for (p, cause) in gone {
            if cause.is_none() {
                self.gap("world.scene.death_cause", format!("{p:?}"));
            }
            dead.push((p, cause.unwrap_or_else(|| UNKNOWN_DEATH.to_string())));
        }
        if !dead.is_empty() {
            for (p, _) in &dead {
                run.busy.remove(&ActorId::Person(*p));
                self.interrupt_acts_of(ActorId::Person(*p), Some(&run), at);
            }
            let ev = we_sim::life::apply_deaths(&mut self.st, &dead, at);
            self.log_sim(ev);
            for (p, _) in &dead {
                self.emit(WorldEvent::ActorLeft {
                    scene: id,
                    actor: ActorId::Person(*p),
                    to: None,
                    reason: LeftReason::Died,
                });
            }
        }
        // Leaving (w3 3.14): an exit can be held by somebody in reach.
        if !leaving.is_empty() {
            let who: Vec<ActorId> = leaving.iter().map(|l| l.0).collect();
            let held: BTreeSet<ActorId> = we_links::space::exit_held(&mut run.scene, &who);
            let free: Vec<ActorId> = who.iter().copied().filter(|a| !held.contains(a)).collect();
            let _ = we_links::space::exit_commit(&mut run.scene, &free);
            for (a, to) in &leaving {
                if held.contains(a) {
                    self.emit(WorldEvent::MoveFailed {
                        scene: id,
                        actor: *a,
                        cause: "exit.held".into(),
                    });
                    if let Some(v) = views.get_mut(a) {
                        v.feel = Feel::Stopped;
                    }
                    continue;
                }
                // Who leaves chose to: his long act was broken off with the choice (above).
                run.scene.actors.remove(a);
                self.release(*a, *to, at);
                self.emit(WorldEvent::ActorLeft {
                    scene: id,
                    actor: *a,
                    to: *to,
                    reason: LeftReason::Go,
                });
            }
        }
        // Leave by schedule (w3 3.14): the outcome event is schedule:leave.
        for (a, to) in self.schedule_leavers(&run, at) {
            run.busy.remove(&a);
            self.interrupt_acts_of(a, Some(&run), at);
            run.scene.actors.remove(&a);
            self.release(a, Some(to), at);
            if !run.codes.iter().any(|c| c == "schedule:leave") {
                run.codes.push("schedule:leave".into());
            }
            self.emit(WorldEvent::ActorLeft {
                scene: id,
                actor: a,
                to: Some(to),
                reason: LeftReason::Schedule,
            });
        }
        for (a, v) in &views {
            inbox.entry(*a).or_default().results.push(v.clone());
        }
        // Who perceived which outcome (w3 3.12 perceive_rows): his own, or an actor no longer on
        // the arena, or one he saw at Figure or heard this moment (percepts after resolution).
        // \[NEW\] Chase tracking: the quarry (the side of the first cast role, the fled side of a
        // pursuit) is lost after CHASE_LOST_MOMENTS moments in which no chaser perceived it.
        if run.spec.kind == SceneKind::Chase {
            let (quarry, chasers) = chase_sides(&run);
            let seen = chasers
                .iter()
                .any(|c| quarry.iter().any(|q| sensed.perceives(*c, *q)));
            run.quarry_unseen = if seen { 0 } else { run.quarry_unseen + 1 };
        }
        let before = moment::Sensed {
            percepts: Some(&run.percepts),
            heard: sensed.heard.clone(),
        };
        let seen_outcomes: BTreeMap<ActorId, Vec<Outcome>> = {
            let mut m = BTreeMap::new();
            for viewer in run.scene.present() {
                let rows: Vec<Outcome> = views
                    .iter()
                    .filter(|(actor, _)| {
                        // An actor who left in this moment is perceived as he was before the
                        // resolution (w3 B8 fixed): the percepts of the moment being decided.
                        if run.scene.actors.contains_key(*actor) {
                            sensed.perceives(viewer, **actor)
                        } else {
                            before.perceives(viewer, **actor)
                        }
                    })
                    .map(|(_, v)| log_outcome(v))
                    .collect();
                if !rows.is_empty() {
                    m.insert(viewer, rows);
                }
            }
            m
        };
        // The moment for the scene log (w3 2, SceneLog).
        if run.log.len() < run.spec.max_moments as usize {
            let outs: Vec<Outcome> = views.values().map(log_outcome).collect();
            if let Ok(key) = SceneKey::new(run.spec.key.as_str()) {
                run.log.push(Moment {
                    scene: key,
                    i,
                    at,
                    intents,
                    outcomes: outs,
                    forced: Vec::new(),
                    seen_outcomes: Some(seen_outcomes),
                });
            }
        }
        run.scene.advance_clock();
        run.ready = false;
        run.percepts.clear();
        run.idle = if acted { 0 } else { run.idle + 1 };
        run.still_run = if acted { 0 } else { run.still_run + 1 };
        run.spoke_last = spoke;
        // Ambient events of the world itself (w3 8.8 (a)) and the ambient beat (w3 3.17).
        self.ambient(&mut run, id, at, &mut inbox);
        self.maybe_beat(&mut run, id, at, &mut inbox);
        self.scene_gaps(&run.scene);
        let fingerprint = moment_print(&run.scene)?;
        self.emit(WorldEvent::MomentResolved {
            scene: id,
            i,
            minute: run.scene.minute,
            outcomes,
            fingerprint,
        });
        // Deliver what the controllers' bodies perceived.
        for s in self.sessions.values_mut() {
            if let Some(b) = inbox.remove(&ActorId::Person(s.person)) {
                for p in &b.met {
                    if !s.known.contains(p) {
                        s.known.push(*p);
                    }
                }
                s.inbox = b;
            }
        }
        // End rules (w3 3.17).
        let fight_over = run.fight_opened && !run.scene.fight_live();
        let present = run.scene.present();
        let able: Vec<ActorId> = present
            .iter()
            .copied()
            .filter(|a| run.scene.actors.get(a).is_some_and(|x| x.able()))
            .collect();
        let sides: BTreeSet<Option<u64>> = able
            .iter()
            .filter_map(|a| run.scene.actors.get(a))
            .map(|x| x.side.map(|s| s.0))
            .collect();
        let in_water = run
            .scene
            .actors
            .values()
            .any(|x| x.posture == we_contracts::scales::Posture::Swim);
        let fight_end = if fight_over {
            Some(match fight_reason(&run.scene, run.fight_hits) {
                Some(r) => EndKind::of_fight(r),
                None if able.is_empty() => EndKind::BothOut,
                None if able.len() <= 1 && present.len() > 1 => EndKind::Won,
                None => EndKind::Parted,
            })
        } else {
            None
        };
        // Objectives (w3 3.17 `objective_done`): water - nobody in water any more (`ashore`);
        // \[NEW\] chase - a chaser within arm's reach of an able quarry or a quarry down
        // (`caught`), or the quarry gone from the scene or unseen for CHASE_LOST_MOMENTS (`lost`).
        let mut objectives: Vec<String> = Vec::new();
        match run.spec.kind {
            SceneKind::Water if !in_water => objectives.push("ashore".into()),
            SceneKind::Chase => {
                let (quarry, chasers) = chase_sides(&run);
                let sc = &run.scene;
                let caught = quarry.iter().any(|q| {
                    sc.actors.get(q).is_some_and(|x| !x.able())
                        || chasers.iter().any(|c| {
                            let (Some(d), Some(xq), Some(xc)) =
                                (sc.dist(*q, *c), sc.actors.get(q), sc.actors.get(c))
                            else {
                                return false;
                            };
                            d - xq.r_body() - xc.r_body() <= stage::ARM_REACH_M
                        })
                });
                if caught {
                    objectives.push("caught".into());
                } else if quarry.is_empty() || run.quarry_unseen >= CHASE_LOST_MOMENTS {
                    objectives.push("lost".into());
                }
            }
            _ => {}
        }
        let mut stopped_sides: Vec<u64> = run
            .spec
            .cast
            .iter()
            .filter_map(|c| c.side.map(|s| s.0))
            .filter(|s| !sides.contains(&Some(*s)))
            .collect();
        stopped_sides.sort_unstable();
        stopped_sides.dedup();
        let present_persons: Vec<u64> = present
            .iter()
            .filter_map(|a| a.person())
            .map(|p| p.0)
            .collect();
        let facts = EndFacts {
            moments: run.scene.moment,
            // Rule `left` without arg watches the lead (w3 3.17): the first Lead role, else the
            // first cast role.
            leads_present: run
                .spec
                .cast
                .iter()
                .find(|c| c.tier == CastTier::Lead)
                .or(run.spec.cast.first())
                .map_or(0, |c| u32::from(present.contains(&c.actor))),
            present: present.len() as u32,
            idle: run.idle,
            // Invariant 1 (w3 3.1): t_s = moment * step_s, never accumulated.
            seconds: f64::from(run.scene.moment) * run.spec.step_seconds(),
            codes: run.codes.clone(),
            fight_end,
            objective_done: !objectives.is_empty(),
            objectives,
            stopped_sides,
            present_persons,
            side_stopped: run.spec.kind == SceneKind::Fight
                && sides.len() <= 1
                && run
                    .spec
                    .cast
                    .iter()
                    .filter_map(|c| c.side)
                    .collect::<BTreeSet<_>>()
                    .len()
                    > 1,
        };
        let end = stage::scene_end(&run.spec, &self.cfg.scene, &facts);
        self.scenes.insert(id, run);
        if let Some(kind) = end {
            let reason = match kind {
                EndKind::Parted => Some(FightEndReason::Parted),
                EndKind::Fled => Some(FightEndReason::Fled),
                EndKind::Won => Some(FightEndReason::Won),
                EndKind::BothOut => Some(FightEndReason::BothOut),
                _ => None,
            };
            self.close_scene(id, &kind_code(&kind), reason)?;
        }
        Ok(())
    }

    /// Seconds of a decided act for the resolve order (w3 3.12 step 1 `action_seconds(verb)`,
    /// s06 3.23): the timed body action of the verb plus the syllables of the speech; 0 when
    /// the verb is not a timed action or the body is unknown.
    pub(crate) fn pending_seconds(
        &self,
        a: ActorId,
        p: &crate::control::Pending,
        at: Instant,
    ) -> f64 {
        let verb = match &p.kind {
            MenuKind::Link { action, .. } => kind_code(action),
            MenuKind::Fight { key, .. } => key.clone(),
            MenuKind::World { verb, .. } => verb.clone(),
            MenuKind::Go { .. } | MenuKind::Leave { .. } => "go".into(),
            MenuKind::Free { frame } => frame.class.as_str().to_string(),
            MenuKind::Wait | MenuKind::Continue => String::new(),
        };
        let Some(pid) = a.person() else { return 0.0 };
        let Some(b) = self.st.people.get(pid).and_then(|x| x.body.as_ref()) else {
            return 0.0;
        };
        let pb = &self.or.body;
        let ctx = self.st.step_ctx(pid, at);
        let mover = b.mover_view(0.0, &ctx, pb);
        let walk = we_body::locomotion::speed_ms(
            &mover,
            we_body::locomotion::Gait::Walk,
            &we_body::locomotion::MoveEnv::default(),
            pb,
        );
        let view = we_body::timing::TimingView {
            walk_ms: walk,
            sprint_ms: we_body::locomotion::sprint_ms(&mover),
            rise_s: we_body::locomotion::rise_seconds(mover.speed_cap, mover.load_frac, pb),
            fine_hands: b.arousal.fine_motor(pb),
            max_force_n: we_body::exertion::max_force_n(mover.strength, mover.mass_kg, 1.0, None),
            reaction_ms: self.reaction_of(a, at),
            mover,
        };
        let mut s = stage::action_kind(&verb)
            .map_or(0.0, |k| we_body::timing::action_seconds(&k, &view, pb));
        if let Some((text, _, _)) = &p.say {
            let n = stage::syllables(&text.0);
            s += we_body::timing::action_seconds(
                &we_body::timing::ActionKind::Syllables { n },
                &view,
                pb,
            );
        }
        if s.is_finite() {
            s.max(0.0)
        } else {
            f64::MAX
        }
    }

    /// Reaction time of an actor for the resolve order, ms (w3 3.12 step 1): 240 / reaction
    /// capacity of the body; no body -> last.
    fn reaction_of(&self, a: ActorId, at: Instant) -> f64 {
        let Some(pid) = a.person() else {
            return f64::INFINITY;
        };
        let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
            return f64::INFINITY;
        };
        let ctx = self.st.step_ctx(pid, at);
        stage::reaction_ms(b.caps(&ctx, &self.or.body).reaction)
    }

    /// Tie shifts of the perceived deeds of a moment (w3 3.12.5): one appraisal per perceiving
    /// person in his role; the actor is who the perceiver saw (the true actor: perception of the
    /// fight does not misattribute deeds). \[NEW\] no base ties (NoBases).
    fn tie_shifts(
        &mut self,
        id: SceneId,
        rows: &[moment::FightRow],
        after: &BTreeMap<ActorId, Vec<Percept>>,
        present: &[ActorId],
        at: Instant,
    ) {
        for d in moment::tie_deeds(rows, Some(after), present) {
            self.emit(WorldEvent::TieDeed {
                scene: id,
                deed: kind_code(&d.deed),
                actor: d.actor,
                perceivers: d.perceivers.iter().map(|p| p.0).collect(),
            });
            let Some(ap) = d.actor.person() else { continue };
            for (v, role) in &d.perceivers {
                let Some(vp) = v.person() else { continue };
                let day_min = self.st.clock_of(vp).local(at).day_minutes;
                let deed = we_mind::person::ties::PerceivedDeed {
                    kind: d.deed,
                    actor: Some(ap),
                    perceived_by: vec![vp],
                    with: None,
                    scale: 1.0,
                };
                let _ = we_mind::person::ties::apply_perceived(
                    &mut self.st.ties,
                    vp,
                    &deed,
                    *role,
                    at.minute().0,
                    &we_mind::person::ties::NoBases,
                    day_min,
                    &self.or.mind.ties,
                );
            }
        }
    }

    /// The body tick of a moment (w3 3.12.4): the world bodies of the present cast advance in
    /// place to the end of the moment (scenes run in place, w3 8.1, so there is nothing to fold
    /// back on close). The bodies stand at the moment start already (`step_bodies_to` at the open, at
    /// an admission and before the moment): what the moment did to them, a wound or a faint, runs for
    /// this moment only. Holds in water, doze, the scene copy of the body.
    fn body_tick(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        at: Instant,
        t_end: Instant,
        fight_moves: &BTreeMap<ActorId, moment::MoveSpec>,
        verb_of: &BTreeMap<ActorId, String>,
        moves: &Moves,
        after: &BTreeMap<ActorId, Vec<Percept>>,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        let water = run.water;
        let fighting: BTreeSet<ActorId> = run
            .scene
            .fight
            .as_ref()
            .map(|f| f.sides.keys().copied().collect())
            .unwrap_or_default();
        let outside = we_sim::sky::outside_env(&self.st, &self.or, run.site, at).map(|x| x.1);
        let params = self.or.body.clone();
        // 1. Holds in water (w3 3.12.4 step 1): fight moves hold / drag and the swim verbs that
        // hold another body (hold_on_water, tow_to_shore) with one target body. For holders in id
        // order the target is marked held for this step; a failure for any cause but
        // `not_in_water` is the body event `hold_failed{cause}`.
        if water {
            let mut holds: BTreeMap<ActorId, ActorId> = BTreeMap::new();
            for (holder, mv) in fight_moves {
                if let (true, Some(t)) = (matches!(mv.key.as_str(), "hold" | "drag"), mv.target) {
                    holds.insert(*holder, t);
                }
            }
            for (holder, rec) in moves {
                let swim_hold = rec
                    .verb
                    .as_deref()
                    .is_some_and(|v| {
                        matches!(v, "hold_on_water" | "tow_to_shore")
                            && moment::swim_of_verb(v).is_some()
                    });
                if let (true, Target::Actor(t)) = (swim_hold, &rec.target) {
                    holds.entry(*holder).or_insert(*t);
                }
            }
            let mut held: BTreeSet<ActorId> = BTreeSet::new();
            for (holder, target) in holds {
                let in_water = |a: ActorId, st: &we_sim::WorldState| {
                    a.person()
                        .and_then(|p| st.people.get(p))
                        .and_then(|p| p.body.as_ref())
                        .is_some_and(|b| b.water.in_water)
                };
                let cause = if holder == target {
                    Some("self")
                } else if !in_water(holder, &self.st) || !in_water(target, &self.st) {
                    Some("not_in_water")
                } else if !run.scene.actors.get(&holder).is_some_and(|x| x.able()) {
                    Some("holder_unable")
                } else if held.contains(&target) {
                    Some("held_by_other")
                } else {
                    None
                };
                // The body's own reasons (we_body::care::hold_in_water: holder unable, too heavy
                // for the holder's lift and strength) follow the scene's.
                let cause = cause.or_else(|| {
                    let (hp, tp) = (holder.person()?, target.person()?);
                    let mut other = self.st.people.get_mut(tp)?.body.take()?;
                    let r = match self.st.people.get_mut(hp).and_then(|p| p.body.as_mut()) {
                        Some(hb) => we_body::care::hold_in_water(hb, &mut other, 0.0, 1000.0, &params),
                        None => we_body::care::HoldResult { held: false, mode: None, fail: Some(we_body::care::HoldFail::HolderCannotAct), need_n: 0.0 },
                    };
                    if let Some(p) = self.st.people.get_mut(tp) {
                        p.body = Some(other);
                    }
                    match r.fail {
                        None => {
                            held.insert(target);
                            None
                        }
                        Some(we_body::care::HoldFail::NotInWater) => Some("not_in_water"),
                        Some(we_body::care::HoldFail::HolderCannotAct) => Some("holder_unable"),
                        Some(we_body::care::HoldFail::TooHeavy) => Some("too_heavy"),
                    }
                });
                match cause {
                    None => {}
                    Some("not_in_water") => {}
                    Some(c) => self.emit(WorldEvent::BodyEvent {
                        scene: id,
                        actor: holder,
                        kind: "hold_failed".into(),
                        cause: Some(c.into()),
                        seen_by: Vec::new(),
                    }),
                }
            }
        }
        // 2. Bodies by id.
        let cast: Vec<ActorId> = run.scene.present();
        let mut cues: Vec<(ActorId, String, Option<String>)> = Vec::new();
        for a in &cast {
            let Some(pid) = a.person() else { continue };
            let ctx = self.st.step_ctx(pid, t_end);
            let env = match (
                run.scene.env.as_ref(),
                self.st.people.get(pid).and_then(|p| p.body.as_ref()),
            ) {
                (Some(e), Some(b)) => e.body_env(Some(b.bsa_m2())),
                _ => outside.clone().unwrap_or_default(),
            };
            let verb = verb_of.get(a).map(String::as_str);
            let extra_heat = run.scene.actors.get(a).map_or(0.0, |x| x.extra_heat_w);
            let fight_live = run.scene.fight_live();
            let head_under = self
                .st
                .people
                .get(pid)
                .and_then(|p| p.body.as_ref())
                .is_some_and(|b| {
                    let own = fight_moves.get(a).map(|m| m.key.as_str());
                    crate::upkeep::put_under(&run.scene, *a, b, own)
                });
            let Some(p) = self.st.people.get_mut(pid) else {
                continue;
            };
            if !p.core.alive {
                continue;
            }
            // The effort of the moment is that of its verb: the acts' own MET sum is not counted again.
            p.ext.met_min = 0;
            p.ext.met_cover_min = 0;
            let dt = t_end.since(p.cursor.max(at)).as_seconds_f64();
            let Some(b) = p.body.as_mut() else { continue };
            let mut evs = Vec::new();
            if dt > 0.0 {
                let mut act = we_body::body::BodyAction {
                    met: verb.and_then(moment::met_of_verb),
                    extra_heat_w: extra_heat,
                    threat: if fight_live { FIGHT_THREAT } else { 0.0 },
                    head_under,
                    ..we_body::body::BodyAction::default()
                };
                if !(fighting.contains(a) && !water) && !water {
                    act.posture = verb.and_then(moment::posture_of_verb);
                }
                if water {
                    if let Some(m) = verb.and_then(moment::swim_of_verb) {
                        act.swim = m;
                    }
                }
                b.step(dt, &env, &act, &ctx, &params, &mut evs);
                // Doze (involuntary sleep): not dead, not asleep, not in water.
                if b.vit.alive && !b.asleep() && !water {
                    let nv = b.needs_view(&ctx, &params);
                    let chance = we_body::sleep::involuntary_chance(
                        nv.sleepy_pm,
                        moment::doze_posture(verb, b.posture),
                        b.arousal.level,
                        &params,
                    );
                    // Keyed by the moment index and the actor's stable id (w3 B2 fixed).
                    let roll = run
                        .scene
                        .rng
                        .sub(format!("doze:{}:m{}", actor_key(*a), run.scene.moment))
                        .below("roll".to_string(), 100)
                        + 1;
                    if chance > 0.0 && (roll as f64) <= chance * 100.0 {
                        b.fall_asleep(None, None, &ctx, &mut evs);
                    }
                }
            }
            p.cursor = p.cursor.max(t_end);
            // The scene copy follows the body (w3 3.15: the body owns blood and consciousness).
            if let Some(x) = run.scene.actors.get_mut(a) {
                follow_body(x, b, !fighting.contains(a) || water);
            }
            for e in evs {
                let kind = body_kind_code(&e.kind);
                let cause = e.cause.as_ref().map(kind_code);
                cues.push((*a, kind, cause));
            }
        }
        // The fight sheets follow the bodies (w3 3.15 sync_fight_sheets).
        self.sync_fight_sheets(run, t_end);
        // 3. Body events as perceived (w3 3.12.6).
        for (s, kind, cause) in cues {
            let mut seen_by = Vec::new();
            if let Some(cue) = moment::body_cue(&kind, cause.as_deref()) {
                for v in &cast {
                    let own = *v == s;
                    let ps = after.get(v).map(Vec::as_slice).unwrap_or(&[]);
                    let seen = moment::cue_seen(
                        cue,
                        own,
                        moment::sees_figure(ps, s),
                        moment::hears_any(ps, s),
                    );
                    match seen {
                        moment::CueSeen::Own => inbox.entry(*v).or_default().felt.push(FeltItem {
                            kind: FeltKind::Other,
                            from: None,
                            part: None,
                            strength: None,
                            bearing: None,
                        }),
                        moment::CueSeen::Seen => seen_by.push(*v),
                        moment::CueSeen::Heard => {
                            inbox.entry(*v).or_default().heard.push(HeardRaw {
                                from: None,
                                item: HeardItem {
                                    from: None,
                                    level: HearLevel::Noise,
                                    act: None,
                                    text: None,
                                    lang: None,
                                    sound: Some(match cue {
                                        moment::BodyCue::Faint => SoundKind::Crash,
                                        moment::BodyCue::Seizure => SoundKind::Struggle,
                                        _ => SoundKind::Other,
                                    }),
                                    bearing: None,
                                    volume: None,
                                    to_me: false,
                                },
                            })
                        }
                        moment::CueSeen::Not => {}
                    }
                }
            }
            self.emit(WorldEvent::BodyEvent {
                scene: id,
                actor: s,
                kind,
                cause,
                seen_by,
            });
        }
    }

    /// The ambient beat of a scene (w3 3.17, 8.8): at most one, from the keys of the spec that
    /// fit the setting; every present person hears it as a sound.
    fn maybe_beat(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        at: Instant,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        if run.spec.beats.is_empty()
            || !moment::beat_due(
                run.beat.is_some(),
                run.still_run,
                run.scene.moment,
                run.spec.max_moments,
            )
        {
            return;
        }
        let daylight = match run.scene.env.as_ref() {
            Some(e) => e.is_day,
            None => self.st.sites.get(run.site).is_some_and(|s| {
                we_sim::sky::sun_elevation(&self.st, &self.or, s.lat, s.lon, at)
                    .is_some_and(|e| e > 0.0)
            }),
        };
        let keys: Vec<String> = run
            .spec
            .beats
            .iter()
            .map(|k| k.as_str().to_string())
            .collect();
        let Some(key) = moment::beat_pick(&keys, id.0, run.scene.indoors, daylight) else {
            // No beat fits: the scene's one chance is spent.
            run.beat = Some(String::new());
            return;
        };
        for a in run.scene.present() {
            inbox.entry(a).or_default().heard.push(HeardRaw {
                from: None,
                item: HeardItem {
                    from: None,
                    level: HearLevel::Noise,
                    act: None,
                    text: None,
                    lang: None,
                    sound: Some(SoundKind::Other),
                    bearing: None,
                    volume: None,
                    to_me: false,
                },
            });
        }
        if !run.codes.contains(&key) {
            run.codes.push(key.clone());
        }
        run.still_run = 0;
        run.beat = Some(key.clone());
        self.emit(WorldEvent::Beat { scene: id, key });
    }

    /// Ambient events generated by the world (w3 8.8 (a), \[NEW\]): rain starting or stopping
    /// and dusk or dawn (a change of the reading since the last moment), and the noise of awake
    /// neighbours in the places next door (a Poisson process of stage::NOISE_MEAN_S per person,
    /// drawn from the scene stream). Every present person hears the sounds.
    pub(crate) fn ambient(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        at: Instant,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        let site = run.site;
        let rain = we_sim::sky::outside_env(&self.st, &self.or, site, at)
            .map(|w| w.0.precip_mm_h >= stage::RAIN_HEARD_MM_H);
        let day = match run.scene.env.as_ref() {
            Some(e) => Some(e.is_day),
            None => self.st.sites.get(site).and_then(|s| {
                we_sim::sky::sun_elevation(&self.st, &self.or, s.lat, s.lon, at).map(|e| e > 0.0)
            }),
        };
        let mut found: Vec<(String, Option<SoundKind>)> =
            stage::ambient_change(run.amb.rain, rain, run.amb.day, day)
                .into_iter()
                .map(|(k, s)| (k.to_string(), s))
                .collect();
        run.amb.rain = rain.or(run.amb.rain);
        run.amb.day = day.or(run.amb.day);
        // Neighbours: awake people at the places linked to the scene place, not in the scene.
        let place = run.spec.place;
        let awake = self.graphs.get(&site).map_or(0, |g| {
            g.neighbours(place)
                .into_iter()
                .map(|(to, _)| {
                    self.st
                        .whereabouts
                        .who_at(to)
                        .into_iter()
                        .filter(|w| !run.scene.actors.contains_key(w))
                        .filter_map(|w| w.person())
                        .filter(|p| {
                            self.st.people.get(*p).is_some_and(|x| {
                                x.core.alive && x.body.as_ref().is_some_and(|b| !b.asleep())
                            })
                        })
                        .count() as u32
                })
                .sum::<u32>()
        });
        let p = stage::neighbour_noise_p(awake, run.spec.step_seconds());
        if p > 0.0
            && run
                .scene
                .key_stream("ambient")
                .chance(("noise", u64::from(run.scene.moment)), p)
        {
            found.push(("neighbour.noise".into(), Some(SoundKind::Footsteps)));
        }
        for (key, sound) in found {
            if let Some(sound) = sound {
                for a in run.scene.present() {
                    inbox.entry(a).or_default().heard.push(HeardRaw {
                        from: None,
                        item: HeardItem {
                            from: None,
                            level: HearLevel::Noise,
                            act: None,
                            text: None,
                            lang: None,
                            sound: Some(sound),
                            bearing: None,
                            volume: None,
                            to_me: false,
                        },
                    });
                }
            }
            if !run.codes.contains(&key) {
                run.codes.push(key.clone());
            }
            self.emit(WorldEvent::Ambient { scene: id, key });
        }
    }

    /// Speech of a moment (w3 3.11): budget, truncation, dedupe, audibility.
    pub(crate) fn utter(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        speaker: ActorId,
        text: &SpeechText,
        volume: Volume,
        act: SpeechAct,
        to: Option<ActorId>,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        // Words addressed to a visitor at the door reach him through it (w3 8.8): he comes in.
        // A loud call with no addressee reaches every visitor waiting there.
        let loud_call = act == SpeechAct::Call && volume >= Volume::Loud && to.is_none();
        let at_door: Vec<ActorId> = run.at_door.keys().copied().collect();
        for v in at_door {
            if (to == Some(v) && volume >= Volume::Normal) || loud_call {
                run.called.insert(v);
            }
        }
        let budget = speaker
            .person()
            .map(|p| self.speech_budget(p, run.spec.step_seconds(), volume))
            .unwrap_or(0);
        let Some((kept, cut)) = stage::fit_speech(&text.0, budget, self.cfg.scene.say_over) else {
            self.emit(WorldEvent::MoveFailed {
                scene: id,
                actor: speaker,
                cause: "speech.no_breath".into(),
            });
            return;
        };
        let heard = we_links::attend::hears(&run.scene, speaker, volume, &[]);
        let word_set: Vec<ActorId> = heard
            .iter()
            .filter(|(w, l)| **w != speaker && **l == HearLevel::Words)
            .map(|(w, _)| *w)
            .collect();
        // Simultaneous near-duplicates (w3 3.11 `say_dedupe`): all lines of a moment sound at
        // once; the first kept (reaction order) stays, a later near-duplicate between speakers who
        // hear each other loses its words (the move is kept).
        if run.said_moment != run.scene.moment {
            run.said_moment = run.scene.moment;
            run.said_now.clear();
        }
        if run.said_now.iter().any(|k| {
            k.speaker != speaker
                && (word_set.contains(&k.speaker) || k.hearers.contains(&speaker))
                && stage::near_duplicate(&kept, &k.text)
        }) {
            self.emit(WorldEvent::MoveFailed {
                scene: id,
                actor: speaker,
                cause: "say_repeat:simultaneous".into(),
            });
            return;
        }
        // Who the words are for (w3 3.11 `addressed = to == listener`): the named addressee, or
        // the one listener who heard words when nobody was named.
        let word_hearers: Vec<ActorId> = heard
            .iter()
            .filter(|(w, l)| **w != speaker && **l == HearLevel::Words)
            .map(|(w, _)| *w)
            .collect();
        let addressee = to.or(if word_hearers.len() == 1 {
            Some(word_hearers[0])
        } else {
            None
        });
        if let Some(t) = addressee.filter(|t| word_hearers.contains(t)) {
            if stage::must_answer(act) {
                run.asked.insert(t, (speaker, act));
            }
        }
        let mut listeners = 0;
        for (who, level) in &heard {
            if *who == speaker || *level == HearLevel::None {
                continue;
            }
            listeners += 1;
            let words = *level == HearLevel::Words;
            let entry = inbox.entry(*who).or_default();
            entry.heard.push(HeardRaw {
                from: Some(speaker),
                item: HeardItem {
                    from: None,
                    level: *level,
                    act: words.then_some(act),
                    text: words.then(|| SpeechText(kept.clone())),
                    lang: None,
                    sound: None,
                    bearing: None,
                    volume: Some(volume),
                    to_me: words && to == Some(*who),
                },
            });
            // [NEW] Introduction (w3 3.11): a greeting understood within conversation range makes
            // the speaker a known person of the listener.
            let close = run.scene.dist(speaker, *who).is_some_and(|d| d <= 3.66);
            if let (true, true, SpeechAct::Greeting, Some(sp)) =
                (words, close, act, speaker.person())
            {
                entry.met.push(sp);
                self.emit(WorldEvent::Introduced {
                    scene: id,
                    listener: *who,
                    who: speaker,
                });
            }
        }
        run.said_now.push(SaidNow {
            speaker,
            text: kept,
            hearers: word_set,
        });
        self.emit(WorldEvent::Utterance {
            scene: id,
            speaker,
            volume,
            cut,
            listeners,
        });
    }

    /// Syllables a person can say in `seconds` at `volume` (we-body speech budget).
    pub(crate) fn speech_budget(&self, pid: PersonId, seconds: f64, volume: Volume) -> u32 {
        let Some(p) = self.st.people.get(pid) else {
            return 0;
        };
        let Some(b) = p.body.as_ref() else { return 0 };
        let ctx = self.st.step_ctx(pid, self.st.now);
        b.speech_budget(seconds, volume, &ctx, &self.or.body)
            .syllables
    }

    /// Gives a person back to the world layer at `to` (or where they were).
    fn release(&mut self, a: ActorId, to: Option<PlaceId>, at: Instant) {
        let Some(pid) = a.person() else { return };
        if let Some(to) = to {
            crate::engine::put(&mut self.st, a, to);
        }
        let old = self.st.people.get(pid).map(|p| p.plan.busy_until);
        if let Some(p) = self.st.people.get_mut(pid) {
            p.scene_held = None;
            p.plan.busy_until = p.plan.busy_until.max(at.minute().0);
        }
        self.st.schedule_wake(pid, old);
    }

    /// A link error stopped scene `id` (w2 3.1: never swallowed, the scene fails loudly): the
    /// failure is logged (`SceneFailed`) and kept for the step report, and the scene closes at
    /// once with the end [`SCENE_FAILED`]. The moment in progress is not resolved.
    /// An engine error of the close itself (its log fingerprint) is returned.
    pub(crate) fn fail_scene(
        &mut self,
        id: SceneId,
        e: &we_links::LinkError,
    ) -> Result<(), EngineError> {
        self.note_failure(id, e);
        self.close_scene(id, SCENE_FAILED, None)
    }

    fn note_failure(&mut self, id: SceneId, e: &we_links::LinkError) {
        self.emit(WorldEvent::SceneFailed {
            scene: id,
            link: e.link,
            point: e.point,
            error: e.cause.clone(),
        });
        self.failures.push(crate::engine::SceneFailure::of(id, e));
    }

    /// Moves the attack records of the scene's fight moments into the world's ledger (p6 8.1), so a
    /// saved and reopened world holds them. Run after every resolved moment, and at the close before
    /// the queued effects are applied: a moment that failed after its fight was resolved still gives
    /// its wounds to the world. A record that clashes with a kept one under the same id is refused by
    /// the ledger and recorded as a gap.
    ///
    /// The id comes from the dice key of the blow: world seed, scene key (w3 3.2), own or free strike,
    /// moment, attacker and defender. The keys of automatic fights differ by minute and first person,
    /// but `open_scene` does not refuse a key that an earlier scene had: a second fight of the same
    /// people under it repeats the dice and the ids, and its differing records end as that gap.
    pub(crate) fn keep_attacks(&mut self, scene: &mut we_links::scene::Scene) {
        let moment = std::mem::take(&mut scene.attacks);
        for rec in moment.iter() {
            if let Err(e) = self.st.attacks.insert(rec.clone()) {
                self.gap("world.scene.attack_ledger", e);
            }
        }
    }

    /// Closes a scene (w3 3.18): link end point, fold-back, release of the cast.
    ///
    /// A failing `scene_end` (w2 3.1: every link still ran it, the first error is returned)
    /// fails the scene: `SceneFailed`, end [`SCENE_FAILED`] without a fight reason, and no
    /// pursuit scene follows. The fold-back effects are still applied: they are what the links
    /// that ended cleanly (and the moments before) handed back, and links write part of their
    /// fold-back straight into the world, so dropping the queued rest would leave the world half
    /// folded. The cast is released either way.
    pub(crate) fn close_scene(
        &mut self,
        id: SceneId,
        end: &str,
        fight_reason: Option<FightEndReason>,
    ) -> Result<(), EngineError> {
        let Some(mut run) = self.scenes.remove(&id) else {
            return Ok(());
        };
        let at = run.next_time().max(self.st.now);
        let pursuit = if fight_reason == Some(FightEndReason::Fled) {
            self.pursuit_of(&run)
        } else {
            None
        };
        let log = scene_log(&run, end, fight_reason)?;
        let ended = {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            self.links.scene_end(&mut run.scene, &mut w, log.as_ref())
        };
        // The scene is dropped here: what it still has to tell (a failed moment, the end point).
        self.scene_gaps(&run.scene);
        self.keep_attacks(&mut run.scene);
        let (end, fight_reason, pursuit) = match ended {
            Ok(()) => (end, fight_reason, pursuit),
            Err(e) => {
                self.note_failure(id, &e);
                (SCENE_FAILED, None, None)
            }
        };
        let fx = std::mem::take(&mut run.scene.effects);
        if !fx.is_empty() {
            match we_sim::apply_effects(&mut self.st, &self.or, &fx, None, at) {
                Ok(ev) => self.log_sim(ev),
                Err(e) => self.gap("world.scene.effects", e.to_string()),
            }
        }
        let cast: Vec<ActorId> = self
            .st
            .scenes
            .get(id)
            .map(|s| s.cast.clone())
            .unwrap_or_default();
        let mut cast_persons: BTreeSet<PersonId> =
            run.scene.actors.keys().filter_map(|a| a.person()).collect();
        // The long acts of the cast end with the scene: outside a scene no clock advances them.
        let mut busy: BTreeSet<ActorId> = run.busy.keys().copied().collect();
        busy.extend(run.scene.actors.keys().copied());
        for a in busy {
            self.interrupt_acts_of(a, Some(&run), at);
        }
        run.busy.clear();
        for a in cast {
            if let Some(p) = a.person() {
                cast_persons.insert(p);
            }
            if a.person()
                .and_then(|p| self.st.people.get(p))
                .is_some_and(|p| p.scene_held == Some(id))
            {
                self.release(a, None, at);
            }
        }
        self.st.scenes.remove(id);
        // Only the decisions of this scene's cast are void; controllers in other open scenes
        // keep the decision they already gave.
        for s in self.sessions.values_mut() {
            if cast_persons.contains(&s.person) {
                s.pending = None;
            }
        }
        let fingerprint = moment_print(&run.scene)?;
        self.emit(WorldEvent::SceneClosed {
            scene: id,
            end: end.to_string(),
            fight_reason,
            moments: run.scene.moment,
            fingerprint,
        });
        if let Some(p) = pursuit {
            self.open_pursuit(p);
        }
        Ok(())
    }

    /// Automatic scene opening (w3 8.10), checked on the hour grid for Active sites: people of
    /// hostile stances at one place open a fight scene; a body in a water place opens a water scene.
    pub(crate) fn auto_scenes(&mut self) {
        let now = self.st.now;
        let mut by_place: BTreeMap<(SiteId, PlaceId), Vec<PersonId>> = BTreeMap::new();
        for (pid, p) in self.st.people.iter() {
            if !p.core.alive || p.body.is_none() || p.scene_held.is_some() {
                continue;
            }
            if !self
                .st
                .sites
                .get(p.core.site)
                .is_some_and(|s| s.lod == Lod::Active)
            {
                continue;
            }
            let Some(g) = self.graphs.get(&p.core.site) else {
                continue;
            };
            let Some(here) = self
                .st
                .whereabouts
                .place_of(ActorId::Person(pid))
                .filter(|h| g.place(*h).is_some())
            else {
                continue;
            };
            by_place.entry((p.core.site, here)).or_default().push(pid);
        }
        let mut plans: Vec<AutoPlan> = Vec::new();
        for ((site, place), who) in &by_place {
            let water = self
                .graphs
                .get(site)
                .and_then(|g| g.place(*place))
                .is_some_and(|p| p.medium == PlaceMedium::Water);
            if water {
                let cast: Vec<(PersonId, Option<u64>)> =
                    who.iter().take(AUTO_CAST_MAX).map(|p| (*p, None)).collect();
                plans.push((SceneKind::Water, *place, cast, "body.in_water".into()));
                continue;
            }
            if who.len() < 2 || who.len() > AUTO_PLACE_MAX {
                continue;
            }
            // A death risk with someone at hand (w3 8.10): the one at risk leads, the others are
            // seconds (\[NEW\]: a daily scene, the helpers act through the link menus).
            let at_risk = who.iter().copied().find(|pid| {
                self.st
                    .people
                    .get(*pid)
                    .and_then(|p| p.body.as_ref())
                    .is_some_and(|b| {
                        let rows: Vec<(u8, bool, f64)> = b
                            .wounds
                            .iter()
                            .map(|w| (w.severity, we_body::bleeding::bleeding_active(w), w.age_s))
                            .collect();
                        moment::death_risk(b.vit.alive, b.vit.loc_cause.is_some(), &rows)
                    })
            });
            if let Some(r) = at_risk {
                let mut cast: Vec<(PersonId, Option<u64>)> = vec![(r, None)];
                cast.extend(
                    who.iter()
                        .filter(|p| **p != r)
                        .take(AUTO_CAST_MAX - 1)
                        .map(|p| (*p, None)),
                );
                plans.push((SceneKind::Daily, *place, cast, "body.death_risk".into()));
                continue;
            }
            let mut pair: Option<(PersonId, PersonId)> = None;
            'outer: for (i, a) in who.iter().enumerate() {
                for b in who.iter().skip(i + 1) {
                    if we_sim::polity::stance(&self.st, *a, *b) == we_sim::polity::Stance::Enemy {
                        pair = Some((*a, *b));
                        break 'outer;
                    }
                }
            }
            let Some((a, b)) = pair else { continue };
            // Sides: 1 = with a, 2 = with b, others unaligned.
            let mut cast: Vec<(PersonId, Option<u64>)> = vec![(a, Some(1)), (b, Some(2))];
            for p in who
                .iter()
                .filter(|p| **p != a && **p != b)
                .take(AUTO_CAST_MAX - 2)
            {
                let side = if we_sim::polity::stance(&self.st, a, *p) == we_sim::polity::Stance::Own
                {
                    Some(1)
                } else if we_sim::polity::stance(&self.st, b, *p) == we_sim::polity::Stance::Own {
                    Some(2)
                } else {
                    None
                };
                cast.push((*p, side));
            }
            plans.push((SceneKind::Fight, *place, cast, "stance.enemy".into()));
        }
        for (kind, place, cast, trigger) in plans {
            let first = cast.first().map(|c| c.0 .0).unwrap_or(0);
            let Ok(key) = SceneKey::new(format!(
                "auto.{}.m{}.p{}",
                kind_code(&kind),
                now.minute().0,
                first
            )) else {
                continue;
            };
            let roles: Vec<CastRole> = cast
                .iter()
                .enumerate()
                .map(|(i, (p, side))| CastRole {
                    actor: ActorId::Person(*p),
                    tier: if i == 0 || (kind == SceneKind::Fight && i < 2) {
                        CastTier::Lead
                    } else {
                        CastTier::Second
                    },
                    side: side.map(we_contracts::keys::SideId),
                    group: None,
                    at_m: None,
                    face_deg: None,
                })
                .collect();
            let spec = SceneSpec {
                key,
                kind,
                place,
                start: now,
                step: SceneSpec::default_step(kind),
                cast: roles,
                ends: Vec::new(),
                max_moments: self.cfg.scene.auto_max_moments,
                beats: Vec::new(),
            };
            if let Err(e) = self.open_scene_inner(spec, Some(trigger)) {
                // Who died before the scene could open is a recorded death, not missing data.
                let live = |p: &PersonId| self.st.people.get(*p).is_some_and(|x| x.core.alive);
                if cast.iter().all(|(p, _)| live(p)) {
                    self.gap("world.scene.auto", e.to_string());
                }
            }
        }
    }
}

/// The scene copy of an actor follows his world body (w3 3.15: the body owns blood and
/// consciousness). `posture`: the body's posture too; that of a fighter on land is the fight's.
fn follow_body(x: &mut SceneActor, b: &we_body::body::Body, posture: bool) {
    x.alive = x.alive && b.vit.alive;
    x.asleep = b.asleep();
    x.unconscious = b.vit.loc_cause.is_some();
    if b.pain.is_finite() {
        x.pain = crate::observe::pain01(b.pain);
    }
    if b.blood.lost_l.is_finite() {
        x.sheet.blood_lost_l = x.sheet.blood_lost_l.max(b.blood.lost_l);
    }
    if posture {
        x.posture = b.posture;
    }
}

/// Felt kind of a fight contact code (w3 3.12.2).
pub(crate) fn felt_kind(code: &str) -> FeltKind {
    match code {
        "grabbed" | "kept" | "kept_failed" | "wrested" | "dragged" | "drag_moved" => FeltKind::Grab,
        "hit" | "free_strike" | "beast_attack" => FeltKind::Hit,
        "pushed" => FeltKind::Push,
        _ => FeltKind::Touch,
    }
}

/// Code of a body event kind (its internal "kind" tag).
pub(crate) fn body_kind_code(k: &we_body::types::BodyEventKind) -> String {
    match serde_json::to_value(k) {
        Ok(serde_json::Value::Object(m)) => m
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

/// The outcome row of a controller's move for the scene log.
fn log_outcome(v: &OutcomeView) -> Outcome {
    let done = matches!(
        v.feel,
        Feel::Done | Feel::DoneSlow | Feel::Partial | Feel::Going
    );
    let code = v.verb.as_str().to_string();
    let verdict = if done {
        Verdict::accept(None, None)
    } else {
        match CodeKey::new(format!("stage.{}", kind_code(&v.feel))) {
            Ok(c) => Verdict::refuse(c, None, None),
            Err(_) => Verdict::accept(None, None),
        }
    };
    Outcome {
        done: done && verdict.ok,
        n: 0,
        verdict,
        check: None,
        degree: v.degree,
        cost: Cost::default(),
        effects: Vec::new(),
        event: SimpleValue::new(serde_json::Value::String(code)).unwrap_or(SimpleValue::NULL),
        seq: None,
    }
}

/// The scene log handed to the links at the end (w3 2): None when the end is not a valid code;
/// an error when the scene's fingerprint cannot be computed.
fn scene_log(
    run: &SceneRun,
    end: &str,
    fight_reason: Option<FightEndReason>,
) -> Result<Option<SceneLog>, EngineError> {
    let kind: Option<EndKind> = serde_json::from_value(serde_json::Value::String(end.into())).ok();
    let end = match kind {
        Some(k) => SceneEnd::Kind(k),
        None => match CodeKey::new(format!("world.{end}")) {
            Ok(code) => SceneEnd::Fault(code),
            Err(_) => return Ok(None),
        },
    };
    let fight_end = matches!(
        end,
        SceneEnd::Kind(EndKind::Parted | EndKind::Fled | EndKind::Won | EndKind::BothOut)
    );
    let mut moments = run.log.clone();
    moments.truncate(run.spec.max_moments as usize);
    Ok(Some(SceneLog {
        spec: run.spec.clone(),
        moments,
        end,
        fingerprint: moment_print(&run.scene)?,
        fight_reason: if fight_end { fight_reason } else { None },
    }))
}

/// The fight's own end reason (we-fight outcome over the scene's fight state), if it ended.
pub(crate) fn fight_reason(s: &Scene, hits: u32) -> Option<FightEndReason> {
    match we_links::fight::outcome_of(s, Some(hits))? {
        we_contracts::fight::FightOutcome::End(e) => Some(e.reason),
        _ => None,
    }
}

/// The fight options of an actor in a scene (`we_links::fight::options_of`): key and target actor.
/// Empty without a live fight or for someone outside it.
pub(crate) fn fight_options(s: &Scene, a: ActorId) -> Vec<(String, Option<ActorId>)> {
    we_links::fight::options_of(s, a)
        .into_iter()
        .map(|o| {
            (
                o.key.move_key().as_str().to_string(),
                o.target.as_ref().and_then(|t| t.actor()),
            )
        })
        .collect()
}

/// A stable text key of an actor for RNG sub-streams: `p<id>` or `c<id>`.
pub(crate) fn actor_key(a: ActorId) -> String {
    match a {
        ActorId::Person(p) => format!("p{}", p.0),
        ActorId::Creature(c) => format!("c{}", c.0),
    }
}

/// \[NEW\] Moments without any chaser perceiving the quarry after which a chase is lost.
pub const CHASE_LOST_MOMENTS: u32 = 3;

/// The quarry and the chasers of a chase scene (\[NEW\]): the quarry is the side of the first
/// cast role (the fled side of a pursuit); everyone present on another side chases. Without
/// sides the first cast member is the quarry.
pub(crate) fn chase_sides(run: &SceneRun) -> (Vec<ActorId>, Vec<ActorId>) {
    let present = run.scene.present();
    let Some(first) = run.spec.cast.first() else {
        return (Vec::new(), Vec::new());
    };
    let side = run
        .scene
        .actors
        .get(&first.actor)
        .and_then(|x| x.side)
        .or(first.side);
    let is_quarry = |a: &ActorId| match side {
        Some(s) => run.scene.actors.get(a).and_then(|x| x.side) == Some(s),
        None => *a == first.actor,
    };
    let quarry = present.iter().copied().filter(|a| is_quarry(a)).collect();
    let chasers = present.iter().copied().filter(|a| !is_quarry(a)).collect();
    (quarry, chasers)
}

/// Living enemies of `a` in the fight within `a`'s engagement reach (w3 3.6.7 `noticed`), by id,
/// with `true` when also within arm's reach (a touch line; else a hearing line). Distances are
/// between body edges (centre distance less both body radii), as the fight's own reach test.
/// A viewer without a fight sheet or with an unknown reach gets no fallback (fight data gap);
/// an enemy off the arena is skipped.
pub(crate) fn fallback_targets(s: &Scene, a: ActorId) -> Vec<(ActorId, bool)> {
    let Some(st) = s.fight.as_ref() else {
        return Vec::new();
    };
    if !st.bodies.contains_key(&a) {
        return Vec::new();
    }
    let Some((Some(reach), arm)) = we_links::fight::with_cx(s, |cx, st| {
        (
            we_fight::predicates::melee_reach(cx, st, a).value(),
            we_fight::predicates::arm_reach(cx, st, a).value(),
        )
    }) else {
        return Vec::new();
    };
    let Some(me) = s.actors.get(&a) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in we_fight::predicates::enemies(st, a) {
        let Some(x) = s.actors.get(&e).filter(|x| x.alive && x.pos.is_some()) else {
            continue;
        };
        let Some(d) = s.dist(a, e) else { continue };
        let edge = (d - me.r_body() - x.r_body()).max(0.0);
        if edge <= reach + 1e-9 {
            out.push((e, arm.is_some_and(|r| edge <= r + 1e-9)));
        }
    }
    out
}

/// Bearing of `other` relative to the facing of `me` (w3 3.6.7 `rel_angle`): Near when either is
/// off the arena or they stand at one point.
pub(crate) fn rel_bearing(
    s: &Scene,
    me: ActorId,
    other: ActorId,
) -> we_contracts::scales::BearingKey {
    use we_contracts::scales::BearingKey;
    let (Some(m), Some(q)) = (s.actors.get(&me), s.pos(other)) else {
        return BearingKey::Near;
    };
    let Some(p) = m.pos else {
        return BearingKey::Near;
    };
    we_links::geom::rel_deg(p, m.facing, q).map_or(BearingKey::Near, BearingKey::from_relative_deg)
}

/// Fingerprint of a scene after a moment: clock, positions and vital flags of the cast. A scene
/// that cannot be serialized has no fingerprint: the canon error is returned.
pub(crate) fn moment_print(s: &Scene) -> Result<Hash128, EngineError> {
    let rows: Vec<(ActorId, i64, i64, bool, bool)> = s
        .actors
        .iter()
        .map(|(a, x)| {
            (
                *a,
                x.pos.map_or(i64::MIN, |p| (p.x * 1000.0).round() as i64),
                x.pos.map_or(i64::MIN, |p| (p.y * 1000.0).round() as i64),
                x.alive,
                x.able(),
            )
        })
        .collect();
    canon::to_canon_bytes(&(s.moment, s.minute, rows))
        .map(|b| canon::hash128(&b))
        .map_err(|e| EngineError::Snapshot(format!("scene moment fingerprint: {e}")))
}

/// The body's cause of death for a cause the fight tells: a shock death is one of the wounds that
/// brought the shock, or of the lost blood when no wound is left on the body. Bleeding to death is not
/// the fight's to tell: the body owns its blood (w3 3.15), knows its tourniquets and pressed wounds,
/// and dies of the loss in its own step.
fn body_death(cause: &str, wounded: bool) -> Option<we_body::types::DeathCause> {
    use we_body::types::DeathCause as D;
    match cause {
        "asphyxia" => Some(D::Asphyxia),
        "heat" => Some(D::Heatstroke),
        "hypothermia" => Some(D::Hypothermia),
        "shock" if wounded => Some(D::Wound),
        "shock" => Some(D::BloodLoss),
        _ => None,
    }
}

/// The causes of death the events of a moment tell, by the one who died: the fight's `died` rows
/// with the cause the fight gave, its `drowned` rows, and the deaths of the other links (hazards).
/// The first cause told stands; a `died` row without a cause tells none.
fn told_deaths(events: &[we_links::scene::SceneEvent]) -> BTreeMap<ActorId, String> {
    use we_links::scene::{DeathCause, SceneEventKind};
    let mut out = BTreeMap::new();
    for ev in events {
        let cause = match &ev.kind {
            SceneEventKind::Fight { code, cause, .. } if code == we_fight::Code::Died.key() => {
                cause.clone()
            }
            SceneEventKind::Fight { code, .. } if code == we_fight::Code::Drowned.key() => {
                Some(kind_code(&we_body::types::DeathCause::Drowning))
            }
            SceneEventKind::Death { cause: DeathCause::Other(what) } => Some(what.clone()),
            SceneEventKind::Death { cause } => Some(kind_code(cause)),
            _ => None,
        };
        if let (Some(a), Some(c)) = (ev.actor, cause) {
            out.entry(a).or_insert(c);
        }
    }
    out
}

/// The actor a fight row names, from the scene target of its event (moment::FightRow keeps actor
/// targets only). One mapping for the rows and for the settle view of an NPC's fight move, so a
/// move and the rows it made always read the same aim.
fn fight_row_target(t: &Target) -> Option<ActorId> {
    match t {
        Target::Actor(a) => Some(*a),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::control::Pending;
    use crate::ControlMode;
    use we_body::types::LocCause;
    use we_contracts::fight::{Grab, SheetCondition};
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::keys::{ConditionKey, SideId};
    use we_contracts::scales::{FightStatus, GrabWhat, WoundKind};
    use we_core::event::GapReported;
    use we_core::geo::Xy;
    use we_core::id::{WorldSeed, WoundId};
    use we_core::record::MemStore;
    use we_core::scale::BodyPart;
    use we_links::scene::{DeathCause, SceneEvent, SceneEventKind};
    use we_sim::SimEvent;

    /// A world of four and the spec of a scene of its first two people, who stand side by side.
    fn two(kind: SceneKind) -> (Engine<MemStore>, SceneSpec, PersonId, PersonId) {
        let mut s: GenesisSpec = serde_json::from_str("{}").unwrap();
        s.persons = 4;
        let mut e =
            Engine::genesis(WorldSeed(7), &s, EngineConfig::bare(), MemStore::new()).unwrap();
        let p: Vec<PersonId> =
            e.st.people
                .iter()
                .filter(|(_, x)| x.core.alive && x.body.is_some())
                .map(|(p, _)| p)
                .take(2)
                .collect();
        let place = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
        crate::engine::put(&mut e.st, ActorId::Person(p[1]), place);
        let role = |p: PersonId, side: u64| CastRole {
            actor: ActorId::Person(p),
            tier: CastTier::Lead,
            side: (kind == SceneKind::Fight).then_some(SideId(side)),
            group: None,
            at_m: None,
            face_deg: None,
        };
        let spec = SceneSpec {
            key: SceneKey::new("t.death").unwrap(),
            kind,
            place,
            start: e.st.now,
            step: Span::seconds(6),
            cast: vec![role(p[0], 1), role(p[1], 2)],
            ends: Vec::new(),
            max_moments: 20,
            beats: Vec::new(),
        };
        (e, spec, p[0], p[1])
    }

    /// The scene of `two`, open.
    fn pair(kind: SceneKind) -> (Engine<MemStore>, SceneId, PersonId, PersonId) {
        let (mut e, spec, a, b) = two(kind);
        let id = e.open_scene(spec).unwrap();
        (e, id, a, b)
    }

    fn body(e: &Engine<MemStore>, p: PersonId) -> &we_body::body::Body {
        e.st.people.get(p).unwrap().body.as_ref().unwrap()
    }

    /// A leg wound that does not clot and bleeds `ml_min`.
    fn leg_cut(ml_min: f64, now: Instant) -> we_body::types::Wound {
        let (part, kind) = (BodyPart::LeftLeg, WoundKind::Cut);
        we_body::types::Wound::new(WoundId(1), part, kind, 5, ml_min, now)
    }

    /// Warm water over a man's head.
    fn lake() -> we_contracts::env::WaterAt {
        we_contracts::env::WaterAt {
            depth_m: 2.5,
            flow_ms: 0.0,
            flow_to: None,
            temp_c: Some(28.0),
            temp_gap: None,
            temp_hours_needed: None,
            bottom: we_contracts::keys::PropKey::new("sand").unwrap(),
            kind: we_contracts::keys::PropKey::new("lake").unwrap(),
            wade: we_contracts::scales::WadeLevel::Swim,
            lake_depth_m: None,
            temp_window_full: true,
        }
    }

    /// The recorded causes of a person's death.
    fn causes(e: &mut Engine<MemStore>, who: PersonId) -> Vec<String> {
        e.commit(false, false).unwrap();
        e.god()
            .events_of::<SimEvent>()
            .unwrap()
            .into_iter()
            .filter_map(|ev| match ev {
                SimEvent::PersonDied { who: w, cause, .. } if w == who => Some(cause),
                _ => None,
            })
            .collect()
    }

    /// Whom the world's gap ledger names under a code.
    fn gap_subjects(e: &Engine<MemStore>, code: &str) -> Vec<String> {
        e.st.gaps
            .seen()
            .filter(|(c, _)| c.as_str() == code)
            .map(|(_, s)| s.unwrap_or_default().to_string())
            .collect()
    }

    fn cause_gaps(e: &Engine<MemStore>) -> usize {
        gap_subjects(e, "world.scene.death_cause").len()
    }

    /// Each of them is driven by a controller who waits this moment, so nobody strikes.
    fn all_wait(e: &mut Engine<MemStore>, who: &[PersonId]) {
        for p in who {
            let ctrl = e.attach(*p, ControlMode::External).unwrap();
            e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
                kind: MenuKind::Wait,
                say: None,
                to: None,
            });
        }
    }

    fn alive(e: &Engine<MemStore>, p: PersonId) -> bool {
        e.st.people.get(p).unwrap().core.alive
    }

    /// The captive lies choked out in the holder's grip, four seconds short of the choke death.
    fn on_the_brink(e: &mut Engine<MemStore>, id: SceneId, h: PersonId, c: PersonId) {
        let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        b.vit.loc_cause = Some(LocCause::Asphyxia);
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        let mid = sc.side_m / 2.0;
        sc.actors.get_mut(&ha).unwrap().pos = Some(Xy { x: mid, y: mid });
        let x = sc.actors.get_mut(&ca).unwrap();
        x.pos = Some(Xy { x: mid + 0.5, y: mid });
        x.unconscious = true;
        for k in ["grabbed", "prone", crate::faint::FAINTED] {
            x.sheet.conditions.insert(
                ConditionKey::new(k).unwrap(),
                SheetCondition { level: 1, until_s: None },
            );
        }
        x.sheet.body.breath_held_s = Some(we_fight::kernel::CHOKE_DEATH_S - 4.0);
        x.sheet.body.choke_out_s = Some(0.0);
        let f = sc.fight.as_mut().unwrap();
        f.status.entry(ca).or_default().insert(FightStatus::Fainted);
        f.grabbed.insert(ha, Grab { target: ca, what: GrabWhat::Body, item: None });
    }

    #[test]
    fn a_choke_death_is_recorded_with_its_cause() {
        let (mut e, id, h, c) = pair(SceneKind::Fight);
        let ctrl = e.attach(h, ControlMode::External).unwrap();
        on_the_brink(&mut e, id, h, c);
        e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
            kind: MenuKind::Fight {
                key: "keep".into(),
                target: Some(ActorId::Person(c)),
            },
            say: None,
            to: None,
        });
        e.resolve_moment(id).unwrap();
        assert!(!alive(&e, c), "the held choke kills");
        let v = &e.st.people.get(c).unwrap().body.as_ref().unwrap().vit;
        assert!(!v.alive, "the world body dies with the fighter");
        assert_eq!(v.death_cause, Some(we_body::types::DeathCause::Asphyxia));
        assert_eq!(causes(&mut e, c), vec!["asphyxia".to_string()]);
        assert_eq!(cause_gaps(&e), 0);
    }

    /// Lays the person down in the open fight, out from blood loss, 30 ml short of the deadly half of
    /// his blood, with a leg wound that does not clot and bleeds 60 ml in a moment of 6 s. `care`
    /// tends the wound before the fight sees the body.
    fn bleeding_out(
        e: &mut Engine<MemStore>,
        id: SceneId,
        c: PersonId,
        care: impl Fn(&mut we_body::body::Body),
    ) {
        let now = e.st.now;
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        b.blood.lost_l = we_body::bleeding::DEATH_SHARE * b.blood_volume_l() - 0.03;
        b.vit.loc_cause = Some(LocCause::BloodLoss);
        b.wounds.push(leg_cut(600.0, now));
        care(b);
        let mut run = e.scenes.remove(&id).unwrap();
        let x = run.scene.actors.get_mut(&ActorId::Person(c)).unwrap();
        x.unconscious = true;
        let at = run.next_time();
        e.sync_fight_sheets(&mut run, at);
        e.scenes.insert(id, run);
    }

    /// One moment of the fight in which nobody does anything. Returns the codes of the fight's rows
    /// about `c`, from the same moment run on a copy of the scene.
    fn idle_moment(
        e: &mut Engine<MemStore>,
        id: SceneId,
        h: PersonId,
        c: PersonId,
    ) -> Vec<String> {
        all_wait(e, &[h]);
        let mut copy = e.scenes[&id].scene.clone();
        assert!(copy.fight_live());
        let codes = we_links::fight::run_moment(&mut copy, &Moves::new())
            .into_iter()
            .filter(|ev| ev.actor == Some(ActorId::Person(c)))
            .filter_map(|ev| match ev.kind {
                SceneEventKind::Fight { code, .. } => Some(code),
                _ => None,
            })
            .collect();
        e.resolve_moment(id).unwrap();
        codes
    }

    /// The two stand half a metre apart in the middle of the arena, in the scene and in its fight.
    fn side_by_side(e: &mut Engine<MemStore>, id: SceneId, a: PersonId, b: PersonId) {
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        let mid = sc.side_m / 2.0;
        for (p, x) in [(a, mid), (b, mid + 0.5)] {
            sc.actors.get_mut(&ActorId::Person(p)).unwrap().pos = Some(Xy { x, y: mid });
        }
        we_links::Link::before_inputs(&we_links::fight::FightLink, sc).unwrap();
    }

    /// `who` is driven by a controller who makes the fight move `key` at `target` this moment. Returns
    /// the same move for a run on a copy of the scene.
    fn fights(e: &mut Engine<MemStore>, who: PersonId, key: &str, target: PersonId) -> Moves {
        let target = ActorId::Person(target);
        let ctrl = e.attach(who, ControlMode::External).unwrap();
        e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
            kind: MenuKind::Fight {
                key: key.into(),
                target: Some(target),
            },
            say: None,
            to: None,
        });
        let rec = MoveRec {
            fight: Some(key.into()),
            target: Target::Actor(target),
            ..MoveRec::default()
        };
        Moves::from([(ActorId::Person(who), rec)])
    }

    /// A link that refuses every moment, after the fight link has resolved it.
    struct RefusesResolve;

    impl we_links::Link for RefusesResolve {
        fn id(&self) -> we_links::LinkId {
            we_links::LinkId::Perception
        }
        fn resolve(&self, _s: &mut Scene, _m: &Moves) -> Result<Vec<SceneEvent>, String> {
            Err("refused".into())
        }
    }

    /// REQ-CHECKS-4-LEDGER: the wounds of a moment that fails after its fight still reach the world at
    /// the close, so the records of its blows do too.
    #[test]
    fn a_moment_that_fails_after_its_fight_keeps_the_records_of_its_blows() {
        let (mut e, id, a, b) = pair(SceneKind::Fight);
        let links: Vec<Box<dyn we_links::Link>> =
            vec![Box::new(we_links::fight::FightLink), Box::new(RefusesResolve)];
        let reg = we_links::LinkRegistry::build(links).unwrap();
        e.set_links(Box::leak(Box::new(reg)));
        side_by_side(&mut e, id, a, b);
        all_wait(&mut e, &[b]);
        let moves = fights(&mut e, a, "strike", b);
        let mut copy = e.scenes[&id].scene.clone();
        let rows = we_links::fight::run_moment(&mut copy, &moves);
        assert!(!copy.attacks.is_empty(), "a blow was struck: {rows:?}");
        assert!(e.st.attacks.is_empty());
        e.resolve_moment(id).unwrap();
        assert!(e.scenes.is_empty(), "the scene failed");
        let points: Vec<we_links::Point> = e.failures.iter().map(|f| f.point).collect();
        assert_eq!(points, vec![we_links::Point::Resolve]);
        assert_eq!(e.st.attacks, copy.attacks);
        assert_eq!(gap_subjects(&e, "world.scene.attack_ledger"), Vec::<String>::new());
    }

    const BANDAGE: we_contracts::keys::ItemId = we_contracts::keys::ItemId(1_000_000);

    /// A fight scene of three, another one for each `n` (another scene key gives other dice): a helper
    /// with surgery 70 and a bandage beside a patient with a leg cut of severity 3 that bleeds
    /// `bleed_ml_min`, both on one side, and a foe. Returns the helper, the patient and the foe.
    fn bandager_patient_foe(
        n: u32,
        bleed_ml_min: f64,
    ) -> (Engine<MemStore>, SceneId, PersonId, PersonId, PersonId) {
        let (mut e, mut spec, h, c) = two(SceneKind::Fight);
        let ha = ActorId::Person(h);
        let foe =
            e.st.people
                .iter()
                .find(|(p, x)| ![h, c].contains(p) && x.core.alive && x.body.is_some())
                .map(|(p, _)| p)
                .unwrap();
        crate::engine::put(&mut e.st, ActorId::Person(foe), spec.place);
        spec.key = SceneKey::new(format!("t.aid{n}")).unwrap();
        // Helper and patient on one side; the third person makes it a fight.
        spec.cast[1].side = spec.cast[0].side;
        let mut third = spec.cast[0].clone();
        third.actor = ActorId::Person(foe);
        third.side = Some(SideId(2));
        spec.cast.push(third);
        let id = e.open_scene(spec).unwrap();
        let mut cut = leg_cut(bleed_ml_min, e.st.now);
        // Below severity 5, where the factor has a floor.
        cut.severity = 3;
        e.st.people.get_mut(c).unwrap().body.as_mut().unwrap().wounds.push(cut);
        let mut run = e.scenes.remove(&id).unwrap();
        let at = run.next_time();
        e.sync_fight_sheets(&mut run, at);
        let x = run.scene.actors.get_mut(&ha).unwrap();
        x.hands = vec![None, None];
        x.sheet.skills.insert(we_core::scale::SkillId::SURGERY, 70);
        let kind = we_contracts::scales::ItemKind::Misc;
        let mut it = we_links::SceneItem::new(BANDAGE, "bandage", kind, 0.1);
        it.holder = Some(ha);
        assert!(run.scene.items.insert(BANDAGE, it).is_none());
        e.scenes.insert(id, run);
        side_by_side(&mut e, id, h, c);
        (e, id, h, c, foe)
    }

    /// REQ-BODY-10: a bandage in the fight slows the wound of the world's body by the factor of the
    /// degree the helper rolled, after a failed check too, and the fight and the body agree on it.
    #[test]
    fn a_fight_bandage_slows_the_same_wound_in_the_body_and_in_the_fight() {
        use we_contracts::body::Wound;
        use we_contracts::effect::Effect;
        use we_contracts::scales::AidKind;
        use we_core::scale::Degree;
        const BLEED: f64 = 60.0;
        // Whether the check succeeded, of the bandages that slowed the wound.
        let mut seen: BTreeSet<bool> = BTreeSet::new();
        for n in 0..40 {
            if seen.len() == 2 {
                break;
            }
            let (mut e, id, h, c, foe) = bandager_patient_foe(n, BLEED);
            let ca = ActorId::Person(c);
            all_wait(&mut e, &[c, foe]);
            let moves = fights(&mut e, h, "bandage", c);
            // What the fight itself makes of the wound, before any sheet follows the body.
            let mut copy = e.scenes[&id].scene.clone();
            let rows = we_links::fight::run_moment(&mut copy, &moves);
            e.resolve_moment(id).unwrap();
            e.commit(false, false).unwrap();
            let aids: Vec<Degree> = e
                .god()
                .events_of::<SimEvent>()
                .unwrap()
                .into_iter()
                .filter_map(|ev| match ev {
                    SimEvent::Applied { effect, .. } => match *effect {
                        Effect::Aid { who, wound: WoundId(1), kind: AidKind::Bandage, degree }
                            if who == ca =>
                        {
                            Some(degree)
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            let [degree] = aids[..] else {
                panic!("scene {n}: one bandage of the wound, not {aids:?}: {rows:?}")
            };
            let factor = we_body::bleeding::bandage_bleed_factor(3, degree);
            let bleed = |ws: &[Wound]| {
                ws.iter().find(|w| w.id == WoundId(1)).map(|w| w.bleed_ml_min).unwrap()
            };
            let own: Vec<Wound> = body(&e, c).wounds.iter().map(Wound::from).collect();
            let fought = &copy.fight.as_ref().unwrap().bodies[&ca].wounds;
            let synced = &e.scenes[&id].scene.fight.as_ref().unwrap().bodies[&ca].wounds;
            // The body step ages the wound; it does not change this rate.
            for (whose, ws) in [("body", &own), ("fight", fought), ("synced sheet", synced)] {
                let got = bleed(ws);
                assert!((got - BLEED * factor).abs() < 1e-9, "scene {n}, {whose}, {degree:?}: {got}");
            }
            assert_eq!(synced, &own, "scene {n}");
            if factor < 1.0 {
                seen.insert(degree.is_success());
            }
        }
        assert_eq!(seen, BTreeSet::from([false, true]), "one failure and one success");
    }

    /// REQ-BODY-10: the foe strikes the patient in the moment of the bandage and the helper dresses the
    /// new wound. The world's body gets that wound under the id of the fight, so the aid reaches it.
    #[test]
    fn a_fight_bandage_reaches_a_wound_struck_in_the_same_moment() {
        use we_contracts::body::Wound;
        use we_contracts::effect::Effect;
        use we_contracts::keys::ItemId;
        use we_contracts::scales::{AidKind, ItemKind};
        use we_core::scale::SkillId;
        const SWORD: ItemId = ItemId(1_000_001);
        // The old cut bleeds so little that a fresh one is the worst bleeder.
        const OLD: f64 = 0.5;
        for n in 0..60 {
            let (mut e, id, h, c, foe) = bandager_patient_foe(n, OLD);
            let (ca, fa) = (ActorId::Person(c), ActorId::Person(foe));
            let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
            let mid = sc.side_m / 2.0;
            let x = sc.actors.get_mut(&fa).unwrap();
            x.pos = Some(Xy { x: mid + 1.0, y: mid });
            x.hands = vec![Some(SWORD), None];
            x.sheet.skills.insert(SkillId::MELEE, 90);
            let mut it = we_links::SceneItem::new(SWORD, "sword", ItemKind::Weapon, 1.5);
            it.holder = Some(fa);
            assert!(sc.items.insert(SWORD, it).is_none());
            side_by_side(&mut e, id, h, c);
            all_wait(&mut e, &[c]);
            let mut moves = fights(&mut e, h, "bandage", c);
            moves.extend(fights(&mut e, foe, "strike", c));
            let mut copy = e.scenes[&id].scene.clone();
            let rows = we_links::fight::run_moment(&mut copy, &moves);
            let blow = copy.effects.iter().find_map(|x| match x {
                Effect::Wound { who, wound } if *who == ca => Some(wound.clone()),
                _ => None,
            });
            let aid = copy.effects.iter().find_map(|x| match x {
                Effect::Aid { who, wound, kind: AidKind::Bandage, degree } if *who == ca => {
                    Some((*wound, *degree))
                }
                _ => None,
            });
            // Not every blow lands, and not every bandage slows the wound.
            let (Some(blow), Some((treated, degree))) = (blow, aid) else {
                continue;
            };
            let factor = we_body::bleeding::bandage_bleed_factor(blow.severity, degree);
            if treated == WoundId(1) || blow.severity >= 5 || factor >= 1.0 {
                continue;
            }
            assert_eq!(blow.id, Some(treated), "scene {n}: {rows:?}");
            e.resolve_moment(id).unwrap();
            e.commit(false, false).unwrap();
            // Whether the body took the aid, and of which wound.
            let aids: Vec<(bool, WoundId)> = e
                .god()
                .events_of::<SimEvent>()
                .unwrap()
                .into_iter()
                .filter_map(|ev| {
                    let (taken, effect) = match ev {
                        SimEvent::Applied { effect, .. } => (true, effect),
                        SimEvent::Routed { effect, .. } => (false, effect),
                        _ => return None,
                    };
                    match *effect {
                        Effect::Aid { who, wound, .. } if who == ca => Some((taken, wound)),
                        _ => None,
                    }
                })
                .collect();
            assert_eq!(aids, vec![(true, treated)], "scene {n}");
            assert_eq!(gap_subjects(&e, "sim.effects.aid"), Vec::<String>::new());
            let own: Vec<Wound> = body(&e, c).wounds.iter().map(Wound::from).collect();
            let bleed = |ws: &[Wound], id: WoundId| {
                ws.iter().find(|w| w.id == id).map(|w| w.bleed_ml_min).unwrap()
            };
            let fought = &copy.fight.as_ref().unwrap().bodies[&ca].wounds;
            for (whose, ws) in [("body", &own), ("fight", fought)] {
                let got = bleed(ws, treated);
                let want = blow.bleed_ml_min * factor;
                assert!((got - want).abs() < 1e-9, "scene {n}, {whose}, {degree:?}: {got}, not {want}");
                assert_eq!(bleed(ws, WoundId(1)), OLD, "scene {n}, {whose}: the old cut");
            }
            let sc = &e.scenes[&id].scene;
            assert_eq!(sc.fight.as_ref().unwrap().bodies[&ca].wounds, own, "scene {n}");
            assert!(!sc.items.contains_key(&BANDAGE), "the bandage is used up");
            return;
        }
        panic!("no scene had a hit and a bandage of its wound");
    }

    /// What was used up in the scene is still his in the world until the close; the gear of a person who
    /// comes back into the scene is loaded without it.
    #[test]
    fn an_item_used_up_in_the_scene_does_not_come_back_with_its_owner() {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, ItemSize, PersonSlot};
        let (mut e, spec, a, _) = two(SceneKind::Daily);
        let me = ActorId::Person(a);
        let mut held = |spec: &str| {
            e.st.items.create(
                &mut e.st.ids,
                ItemKind::Misc,
                we_contracts::keys::SpecKey::new(spec).unwrap(),
                0.1,
                ItemSize::Small,
                ItemAt::Person {
                    slot: PersonSlot::Bag,
                    holder: me,
                },
                Some(me),
            )
        };
        let (used, kept) = (held("bandage"), held("bread"));
        let id = e.open_scene(spec).unwrap();
        let mut run = e.scenes.remove(&id).unwrap();
        assert!(run.scene.items.contains_key(&used) && run.scene.items.contains_key(&kept));
        run.scene.consume(used);
        run.scene.items.remove(&kept);
        e.load_gear(&mut run.scene, me);
        assert!(run.scene.items.contains_key(&kept), "his other things come with him");
        assert!(!run.scene.items.contains_key(&used), "the bandage is used up");
    }

    #[test]
    fn a_tended_wound_does_not_bleed_a_fighter_to_death() {
        use we_contracts::scales::AidKind;
        let lost = |e: &Engine<MemStore>, c: PersonId| {
            e.st.people.get(c).unwrap().body.as_ref().unwrap().blood.lost_l
        };
        for kind in [AidKind::Tourniquet, AidKind::Press] {
            let (mut e, id, h, c) = pair(SceneKind::Fight);
            bleeding_out(&mut e, id, c, |b| {
                assert!(b.aid(kind, Some(WoundId(1)), we_core::scale::Degree::Success));
            });
            let before = lost(&e, c);
            let codes = idle_moment(&mut e, id, h, c);
            assert!(
                !codes.iter().any(|k| k == we_fight::Code::Died.key()),
                "{kind:?}: {codes:?}"
            );
            // A pressed wound bleeds a fifth of the 60 ml, one under a tourniquet nothing.
            assert!(lost(&e, c) - before < 0.013, "{kind:?}");
            assert!(alive(&e, c), "{kind:?}");
            let v = &e.st.people.get(c).unwrap().body.as_ref().unwrap().vit;
            assert!(v.alive && v.death_cause.is_none(), "{kind:?}");
            let (sc, ca) = (&e.scenes[&id].scene, ActorId::Person(c));
            assert!(sc.actors[&ca].alive, "{kind:?}");
            assert!(!sc.fight.as_ref().unwrap().has_status(ca, FightStatus::Dead));
            assert_eq!(causes(&mut e, c), Vec::<String>::new(), "{kind:?}");
        }
    }

    /// The body owns the blood (w3 3.15): it alone bleeds to death, in its own step, and the death is
    /// recorded with its cause.
    #[test]
    fn a_death_of_blood_loss_in_the_fight_is_the_world_bodys_own() {
        let (mut e, id, h, c) = pair(SceneKind::Fight);
        bleeding_out(&mut e, id, c, |_| {});
        let codes = idle_moment(&mut e, id, h, c);
        assert!(
            !codes.iter().any(|k| k == we_fight::Code::Died.key()),
            "the body tells this death, not the fight: {codes:?}"
        );
        assert!(!alive(&e, c), "he bled to death");
        let v = &e.st.people.get(c).unwrap().body.as_ref().unwrap().vit;
        assert!(!v.alive);
        assert_eq!(v.death_cause, Some(we_body::types::DeathCause::BloodLoss));
        assert_eq!(causes(&mut e, c), vec!["blood_loss".to_string()]);
        assert_eq!(gap_subjects(&e, "world.scene.body_death"), Vec::<String>::new());
        assert_eq!(cause_gaps(&e), 0);
    }

    /// The fight has no `died` row for such a death: the law hears of the killing at the scene's end.
    #[test]
    fn who_wounded_a_person_that_bleeds_to_death_in_the_fight_has_killed_him() {
        use we_contracts::actions::{CodeKey, TargetRef};
        use we_contracts::effect::OffenceKind;
        let (mut e, id, h, c) = pair(SceneKind::Fight);
        bleeding_out(&mut e, id, c, |_| {});
        let wound = we_contracts::fight::FightEvent {
            code: CodeKey::new("wound").unwrap(),
            actor: Some(ActorId::Person(c)),
            target: Some(TargetRef::Actor(ActorId::Person(h))),
            forced: false,
            part: None,
            sound: None,
            moment: 0,
            data: we_contracts::simple::SimpleValue::new(serde_json::json!({"severity": 5}))
                .unwrap(),
        };
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        we_links::society::note_fight_deeds(sc, &[wound]);
        idle_moment(&mut e, id, h, c);
        assert_eq!(body(&e, c).vit.death_cause, Some(we_body::types::DeathCause::BloodLoss));
        // The moment may have ended the scene already.
        if e.scenes.contains_key(&id) {
            e.close_scene(id, "skip", None).unwrap();
        }
        let killings: Vec<(PersonId, Option<PersonId>, bool)> =
            e.st.society
                .raw
                .iter()
                .filter(|r| r.kind == OffenceKind::Killed)
                .map(|r| (r.actor, r.victim, r.victim_alive))
                .collect();
        assert_eq!(killings, vec![(h, Some(c), false)]);
    }

    /// The wounds somebody brings into an open scene are old: only one taken there is new.
    #[test]
    fn the_wounds_of_an_admitted_person_are_no_new_wounds() {
        let (mut e, id, a, b) = pair(SceneKind::Daily);
        let now = e.st.now;
        let who =
            e.st.people
                .iter()
                .find(|(p, x)| ![a, b].contains(p) && x.core.alive && x.body.is_some())
                .map(|(p, _)| p)
                .unwrap();
        let hurt = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
        hurt.wounds.push(leg_cut(600.0, now));
        e.admit(id, who).unwrap();
        let wa = ActorId::Person(who);
        let mut sc = e.scenes[&id].scene.clone();
        let n = sc.actors[&wa].sheet.wounds.len();
        assert!(n > 0);
        assert_eq!(sc.body.seen.get(&wa), Some(&n));
        let ev = we_links::body::fear_step(&mut sc);
        assert!(!ev.iter().any(|x| x.actor == Some(wa)), "{ev:?}");
        let new = |sc: &Scene| {
            let (sheet, seen) = (&sc.actors[&wa].sheet, sc.body.seen[&wa]);
            we_links::body::worst_new_lethality(sheet, seen, &sc.config.self_wound_lethality)
        };
        assert_eq!(new(&sc), None);
        let again = sc.actors[&wa].sheet.wounds[0].clone();
        sc.actors.get_mut(&wa).unwrap().sheet.wounds.push(again);
        assert!(new(&sc).is_some_and(|l| l > 0.0), "a wound taken in the scene is new");
    }

    /// A refused admission is replayed too: who died in the hours he had to live first is dead in the
    /// reopened world as well.
    #[test]
    fn a_refused_admission_that_ended_in_a_death_replays_from_the_log() {
        let (mut e, id, a, b) = pair(SceneKind::Daily);
        let now = e.st.now;
        let who =
            e.st.people
                .iter()
                .find(|(p, x)| ![a, b].contains(p) && x.core.alive && x.body.is_some())
                .map(|(p, _)| p)
                .unwrap();
        let p = e.st.people.get_mut(who).unwrap();
        p.cursor = now.saturating_add(Span::minutes(-720));
        p.body.as_mut().unwrap().wounds.push(leg_cut(600.0, now));
        // The snapshot the replay starts from: he is alive and hours behind.
        e.close().unwrap();
        let mark = e.record.last_snapshot_seq();
        assert!(alive(&e, who));
        assert!(matches!(e.admit(id, who), Err(SceneError::Spec(_))));
        assert!(!alive(&e, who), "he did not live to the scene");
        // Refused before anything is touched: replays as a refusal as well.
        assert_eq!(e.admit(id, a), Err(SceneError::Held(ActorId::Person(a))));
        assert_eq!(causes(&mut e, who), vec!["blood_loss".to_string()]);
        assert_eq!(e.record.last_snapshot_seq(), mark, "the death is in the log only");
        let print = e.fingerprint().unwrap();
        let again = Engine::open(e.into_store(), None).unwrap();
        assert!(!alive(&again, who), "the replay lost the death");
        assert_eq!(again.fingerprint().unwrap(), print);
    }

    /// The world steps a body at the day boundary only: a scene that opens hours later brings it up to
    /// its start first, so the wound and the faint of a moment run for that moment, not for the hours.
    #[test]
    fn what_a_moment_does_to_a_body_hours_behind_runs_for_that_moment_only() {
        let (mut e, spec, h, c) = two(SceneKind::Fight);
        let now = e.st.now;
        for p in [h, c] {
            e.st.people.get_mut(p).unwrap().cursor = now.saturating_add(Span::minutes(-240));
        }
        let clock = body(&e, c).now_min();
        let id = e.open_scene(spec).unwrap();
        let lived = body(&e, c).now_min() - clock;
        assert!((lived - 240.0).abs() < 1e-6, "the four hours were lived: {lived}");
        for p in [h, c] {
            assert_eq!(e.st.people.get(p).unwrap().cursor, now, "up to the start of the scene");
        }
        // Moment 0: a cut of 100 ml/min, and a shock faint, which the body ends by itself after 20 s.
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        b.wounds.push(leg_cut(100.0, now));
        b.faint_from_fight(LocCause::Shock, &mut Vec::new());
        let before = b.blood.lost_l;
        let mut run = e.scenes.remove(&id).unwrap();
        run.scene.actors.get_mut(&ActorId::Person(c)).unwrap().unconscious = true;
        e.sync_fight_sheets(&mut run, now);
        e.scenes.insert(id, run);
        idle_moment(&mut e, id, h, c);
        let lost = body(&e, c).blood.lost_l - before;
        assert!(lost > 0.0 && lost < 0.0101, "six seconds of bleeding: {lost} l");
        assert_eq!(body(&e, c).vit.loc_cause, Some(LocCause::Shock), "still out");
        assert!(alive(&e, c));
        let end = now.saturating_add(Span::seconds(6));
        assert_eq!(e.st.people.get(c).unwrap().cursor, end);
    }

    /// The hours before a water scene were not lived in its water, except by who is in it already.
    #[test]
    fn the_time_before_a_water_scene_is_not_spent_in_its_water() {
        let (mut e, id, _, c) = pair(SceneKind::Daily);
        let now = e.st.now;
        let mut env = e.scenes[&id].scene.env.clone().unwrap();
        // Shallow: he stands in it.
        env.water = Some(we_contracts::env::WaterAt {
            depth_m: 1.0,
            ..lake()
        });
        for wet in [false, true] {
            let p = e.st.people.get_mut(c).unwrap();
            p.cursor = now.saturating_add(Span::minutes(-10));
            let b = p.body.as_mut().unwrap();
            if wet {
                b.water.enter(Some(28.0));
            }
            assert_eq!(e.step_bodies_to(&[c], now, Some(&env)), Vec::<PersonId>::new());
            assert_eq!(body(&e, c).water.in_water, wet);
            assert_eq!(e.st.people.get(c).unwrap().cursor, now);
        }
    }

    /// A scene may be opened before it starts: the cast lives the time up to its first moment before
    /// that moment is perceived.
    #[test]
    fn the_cast_of_a_scene_that_starts_later_is_brought_up_to_its_first_moment() {
        let (mut e, mut spec, a, b) = two(SceneKind::Daily);
        let opened = e.st.now;
        let start = opened.saturating_add(Span::minutes(30));
        spec.start = start;
        let id = e.open_scene(spec).unwrap();
        e.attach(a, ControlMode::External).unwrap();
        assert_eq!(e.st.people.get(a).unwrap().cursor, opened);
        e.st.now = start;
        e.run_scenes().unwrap();
        let run = &e.scenes[&id];
        assert!(run.ready && run.scene.moment == 0, "moment 0 waits for its decision");
        for p in [a, b] {
            assert_eq!(e.st.people.get(p).unwrap().cursor, start);
        }
    }

    /// Who does not live to the scene is dead in the world, with the cause of his body, and the scene
    /// does not open on him.
    #[test]
    fn a_body_that_dies_before_the_scene_is_a_recorded_death() {
        let (mut e, spec, _, c) = two(SceneKind::Daily);
        let now = e.st.now;
        let p = e.st.people.get_mut(c).unwrap();
        p.cursor = now.saturating_add(Span::minutes(-720));
        p.body.as_mut().unwrap().wounds.push(leg_cut(600.0, now));
        assert!(matches!(e.open_scene(spec), Err(SceneError::Spec(_))));
        assert!(!alive(&e, c) && e.scenes.is_empty());
        assert_eq!(causes(&mut e, c), vec!["blood_loss".to_string()]);
        assert_eq!(cause_gaps(&e), 0);
    }

    /// A death the fight tells by a cause the body does not take from it is a gap, not silence.
    #[test]
    fn a_fight_death_the_body_does_not_take_is_a_gap() {
        const CODE: &str = "world.scene.body_death";
        let (mut e, id, _, c) = pair(SceneKind::Fight);
        let ca = ActorId::Person(c);
        let mut run = e.scenes.remove(&id).unwrap();
        let f = run.scene.fight.as_mut().unwrap();
        f.status.entry(ca).or_default().insert(FightStatus::Dead);
        let told = |cause: &str| BTreeMap::from([(ca, cause.to_string())]);
        e.fight_deaths(&run, &told("blood_loss"));
        assert_eq!(gap_subjects(&e, CODE), vec![format!("{ca} blood_loss")]);
        assert!(body(&e, c).vit.alive, "the gap kills nobody");
        // A body that is dead already keeps its own cause.
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        assert!(b.die_from_fight(we_body::types::DeathCause::Wound, &mut Vec::new()));
        e.fight_deaths(&run, &told("asphyxia"));
        let own = Some(we_body::types::DeathCause::Wound);
        assert_eq!(body(&e, c).vit.death_cause, own);
        assert_eq!(gap_subjects(&e, CODE).len(), 1);
    }

    #[test]
    fn every_cause_the_fight_tells_is_a_cause_of_the_body() {
        use we_body::types::DeathCause as D;
        for wounded in [true, false] {
            assert_eq!(body_death("asphyxia", wounded), Some(D::Asphyxia));
            // The body's own to tell: a fight that tells it for a world body is a gap.
            assert_eq!(body_death("blood_loss", wounded), None);
            assert_eq!(body_death("heat", wounded), Some(D::Heatstroke));
            assert_eq!(body_death("hypothermia", wounded), Some(D::Hypothermia));
            assert_eq!(body_death("lightning", wounded), None);
        }
        // A shock death is one of the wounds, or of the lost blood when no wound is left.
        assert_eq!(body_death("shock", true), Some(D::Wound));
        assert_eq!(body_death("shock", false), Some(D::BloodLoss));
    }

    /// A dive or a shove under in the fight is a request to the world body, which carries it out in
    /// its own step (w3 3.15).
    #[test]
    fn the_body_tick_takes_a_fighter_under_water_and_up_again() {
        let (mut e, id, _, c) = pair(SceneKind::Fight);
        let ca = ActorId::Person(c);
        let mut run = e.scenes.remove(&id).unwrap();
        run.water = true;
        run.scene.env.as_mut().unwrap().water = Some(lake());
        let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
        b.profile.swim = 100.0;
        b.profile.apnea_trained = 1.0;
        // Up; put under; still under; up again by his own move.
        let steps = [("wait", false), ("dive", true), ("wait", true), ("float", false)];
        for (i, (key, under)) in steps.into_iter().enumerate() {
            if key == "dive" {
                let f = run.scene.fight.as_mut().unwrap();
                f.status.entry(ca).or_default().insert(FightStatus::Under);
            }
            let own = moment::MoveSpec {
                key: key.into(),
                target: None,
                forced: false,
            };
            let own = BTreeMap::from([(ca, own)]);
            let (at, t_end) = (run.time_of(i as u32), run.time_of(i as u32 + 1));
            e.body_tick(
                &mut run,
                id,
                at,
                t_end,
                &own,
                &BTreeMap::new(),
                &Moves::new(),
                &BTreeMap::new(),
                &mut BTreeMap::new(),
            );
            let w = &e.st.people.get(c).unwrap().body.as_ref().unwrap().water;
            assert!(w.in_water, "step {i}");
            assert_eq!(w.head == we_body::types::HeadPos::Under, under, "step {i}");
            assert_eq!(w.held_s > 0.0, under, "step {i}");
            let f = run.scene.fight.as_ref().unwrap();
            assert_eq!(f.has_status(ca, FightStatus::Under), under, "step {i}");
        }
    }

    /// The gap of a fear save that cannot be made.
    const SAVE: &str = "fight.morale.save";

    /// Darkness calls for a fear save; a shift that is no number makes the save impossible.
    fn spoil_fear_saves(e: &mut Engine<MemStore>, id: SceneId, who: &[PersonId]) {
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        sc.env.as_mut().unwrap().lux = 0.0;
        for p in who {
            sc.society.fear.insert(ActorId::Person(*p), f64::NAN);
        }
    }

    /// Not every "no" is missing data (ARCHITECTURE 5.6): a hold order keeps a man from fleeing by
    /// the rules, so his flight tells the world no more gaps than his waiting does.
    #[test]
    fn a_flight_refused_by_a_hold_order_is_no_gap_of_the_world() {
        let moment = |kind: MenuKind| {
            let (mut e, id, a, b) = pair(SceneKind::Fight);
            all_wait(&mut e, &[b]);
            let ctrl = e.attach(a, ControlMode::External).unwrap();
            e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
                kind,
                say: None,
                to: None,
            });
            spoil_fear_saves(&mut e, id, &[a, b]);
            let ha = ActorId::Person(a);
            let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
            sc.society.holding.insert(ha, true);
            e.resolve_moment(id).unwrap();
            let sc = &e.scenes[&id].scene;
            assert!(we_links::society::holds_ground(sc, ha), "the order stands");
            // The gaps of the same moment still arrive.
            assert!(gap_subjects(&e, SAVE).contains(&ha.to_string()));
            assert_eq!(gap_subjects(&e, "hold.no_flee"), Vec::<String>::new());
            sc.diag.clone()
        };
        let waits = moment(MenuKind::Wait);
        let by_fight = moment(MenuKind::Fight {
            key: "flee".into(),
            target: None,
        });
        let by_verb = moment(MenuKind::World {
            verb: "flee".into(),
            target: None,
        });
        assert_eq!(by_fight, waits);
        assert_eq!(by_verb, waits);
    }

    #[test]
    fn a_refused_fear_save_reaches_the_world_and_outlives_the_scene() {
        let (mut e, id, a, b) = pair(SceneKind::Fight);
        all_wait(&mut e, &[a, b]);
        spoil_fear_saves(&mut e, id, &[a, b]);
        let mut want = vec![ActorId::Person(a).to_string(), ActorId::Person(b).to_string()];
        want.sort();
        assert_eq!(gap_subjects(&e, SAVE), Vec::<String>::new());
        e.resolve_moment(id).unwrap();
        assert_eq!(gap_subjects(&e, SAVE), want, "told in the moment it happened");
        e.close_scene(id, "skip", None).unwrap();
        assert!(e.scenes.is_empty());
        assert_eq!(gap_subjects(&e, SAVE), want);
        // The log has each of them once, though the close read the scene again.
        e.commit(false, false).unwrap();
        let mut logged: Vec<String> = e
            .god()
            .events_of::<GapReported>()
            .unwrap()
            .into_iter()
            .filter(|g| g.code == SAVE)
            .filter_map(|g| g.subject)
            .collect();
        logged.sort();
        assert_eq!(logged, want);
    }

    /// A link that notes a gap and then refuses the start of the scene.
    struct RefusesStart;

    impl we_links::Link for RefusesStart {
        fn id(&self) -> we_links::LinkId {
            we_links::LinkId::Perception
        }
        fn scene_start(
            &self,
            s: &mut Scene,
            _w: &mut we_links::LinkWorld<'_>,
        ) -> Result<(), String> {
            s.gap(we_links::LinkId::Perception, "t.start", "x");
            Err("refused".into())
        }
    }

    #[test]
    fn a_refused_start_still_tells_its_gaps() {
        let (mut e, spec, _, _) = two(SceneKind::Daily);
        let reg = we_links::LinkRegistry::build(vec![Box::new(RefusesStart)]).unwrap();
        e.set_links(Box::leak(Box::new(reg)));
        assert!(matches!(e.open_scene(spec), Err(SceneError::Link(_))));
        assert!(e.scenes.is_empty());
        assert_eq!(gap_subjects(&e, "t.start"), vec!["x".to_string()]);
        e.commit(false, false).unwrap();
        let logged = e.god().events_of::<GapReported>().unwrap();
        let logged: Vec<Option<String>> = logged
            .into_iter()
            .filter(|g| g.code == "t.start")
            .map(|g| g.subject)
            .collect();
        assert_eq!(logged, vec![Some("x".to_string())]);
    }

    #[test]
    fn a_gap_noted_after_the_last_moment_is_told_at_the_close() {
        let (mut e, id, _, _) = pair(SceneKind::Daily);
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        sc.gap(we_links::LinkId::Fight, "t.late", "x");
        e.close_scene(id, "skip", None).unwrap();
        assert_eq!(gap_subjects(&e, "t.late"), vec!["x".to_string()]);
    }

    #[test]
    fn the_body_state_of_an_open_fight_survives_a_save() {
        let (mut e, id, _, c) = pair(SceneKind::Fight);
        let ca = ActorId::Person(c);
        let body = we_contracts::fight::BodyState {
            core_c: Some(34.5),
            shiver_reserve: Some(0.4),
            immersed_s: Some(12.0),
            breath_held_s: Some(9.0),
            hands_numb_at_s: Some(10.0),
            aspirated: true,
            choke_out_s: Some(3.0),
            sank_unconscious: true,
        };
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        sc.actors.get_mut(&ca).unwrap().sheet.body = body.clone();
        let f = sc.fight.as_mut().unwrap();
        f.bodies.get_mut(&ca).unwrap().body = body.clone();
        e.close().unwrap();
        let print = e.fingerprint().unwrap();
        let again = Engine::open(e.into_store(), None).unwrap();
        assert_eq!(again.fingerprint().unwrap(), print);
        let sc = &again.scenes[&id].scene;
        assert_eq!(sc.actors[&ca].sheet.body, body);
        assert_eq!(sc.fight.as_ref().unwrap().bodies[&ca].body, body);
        assert!(sc.actors[&ca].world_body, "his breath stays the world body's");
    }

    #[test]
    fn a_scene_death_without_a_cause_is_a_gap() {
        let (mut e, id, _, c) = pair(SceneKind::Daily);
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        sc.actors.get_mut(&ActorId::Person(c)).unwrap().alive = false;
        e.resolve_moment(id).unwrap();
        assert!(!alive(&e, c));
        assert_eq!(causes(&mut e, c), vec![UNKNOWN_DEATH.to_string()]);
        assert_eq!(cause_gaps(&e), 1);
    }

    #[test]
    fn the_events_of_a_moment_tell_the_causes_of_its_deaths() {
        let a = |n: u64| ActorId::Person(PersonId(n));
        let row = |code: &str, cause: Option<&str>, who: u64| {
            let kind = SceneEventKind::Fight {
                code: code.into(),
                forced: true,
                weapon: None,
                part: None,
                cause: cause.map(str::to_string),
            };
            SceneEvent::new(kind, Some(a(who)), 0)
        };
        let hazard = |cause: DeathCause, who: u64| {
            SceneEvent::new(SceneEventKind::Death { cause }, Some(a(who)), 0)
        };
        let told = told_deaths(&[
            // A faint has a cause too, but it is not a death.
            row("fainted", Some("heat"), 1),
            row("died", Some("shock"), 2),
            row("drowned", None, 3),
            row("died", None, 4),
            hazard(DeathCause::Lightning, 5),
            hazard(DeathCause::Other("fall".into()), 6),
            // The first cause told stands.
            hazard(DeathCause::Rubble, 2),
        ]);
        let want = [(2, "shock"), (3, "drowning"), (5, "lightning"), (6, "fall")];
        let want: BTreeMap<ActorId, String> =
            want.into_iter().map(|(n, c)| (a(n), c.to_string())).collect();
        assert_eq!(told, want);
    }
}
