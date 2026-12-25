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
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::{SceneKey, VerbKey};
use we_contracts::perception::{Percept, SpeechText};
use we_contracts::scales::{
    CastTier, EndKind, Feel, FeltKind, FightEndReason, HearLevel, IntentSource, ItemKind,
    ItemState, Light, PersonSlot, PlaceMedium, Posture, SceneKind, SoundKind, SpeechAct, Volume,
};
use we_contracts::scene::{CastRole, Moment, MomentIntent, SceneEnd, SceneLog, SceneSpec};
use we_contracts::simple::SimpleValue;
use we_core::canon::{self, Hash128};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SceneId, SiteId};
use we_core::record::EventStore;
use we_core::sched::Lod;
use we_core::time::{Instant, Span};
use we_links::scene::{MoveRec, Moves, Scene, SceneActor, SceneItem};
use we_links::Target;
use we_sim::state::SceneSlot;

/// Most cast members of an automatically opened scene (\[NEW\]: the scene model is O(n^2)).
pub const AUTO_CAST_MAX: usize = 12;
/// Most people at one place for which pair checks run (\[NEW\]).
pub const AUTO_PLACE_MAX: usize = 40;
/// Threat intensity (0..100, s06 3.18) a body feels in every moment of a live fight
/// (\[NEW\] \[unverified\]: a fight in reach is a strong, not a maximal, threat).
pub const FIGHT_THREAT: f64 = 60.0;

/// Cause in the log of a scene death that neither a link nor the body explains (\[NEW\]); the gap
/// `world.scene.death_cause` goes with it.
pub const DEATH_CAUSE_UNKNOWN: &str = "unknown";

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
    /// \[NEW\] The verbs of the long acts still running (w3 3.12 step 4 "continuation if busy").
    /// The time left is the act's own (`left_s` of its process in the acts store). An older build
    /// saved `[verb, seconds]` here; that form does not decode (no migration, ARCHITECTURE.md 10.2).
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub busy: BTreeMap<ActorId, String>,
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
    /// \[NEW\] Rows of `scene.diag` (the gaps of the links) already handed to the world: a scan
    /// cursor only, so that a moment does not go through the old rows again. It is not saved. A
    /// restored run goes through them once more, and `WorldState.gaps`, which is saved, keeps each
    /// gap to one row of the event log.
    #[serde(skip)]
    pub diag_logged: usize,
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

/// Whether the scene has a thing where its record has it: on the same one in the same slot, or lying
/// at the place of the scene.
fn copy_in_step(s: &Scene, it: &Item) -> bool {
    s.items.get(&it.id).is_some_and(|x| match &it.at {
        ItemAt::Person { slot, holder } => x.holder == Some(*holder) && x.slot == Some(*slot),
        ItemAt::Place { holder, .. } => x.holder.is_none() && *holder == s.place,
    })
}

/// The scene item of a thing `actor` has on him in `slot`, from its world record.
fn scene_item(it: &Item, actor: ActorId, slot: PersonSlot) -> SceneItem {
    let spec = it.spec.as_str();
    let mut x = SceneItem::new(it.id, spec, it.kind, it.mass_kg);
    x.holder = Some(actor);
    x.slot = Some(slot);
    x.state = it.state;
    x.worn = slot == PersonSlot::Worn;
    x.wet = it.state == ItemState::Wet;
    if it.kind == ItemKind::Weapon {
        x.weapon = we_contracts::keys::WeaponKey::new(spec).ok();
    }
    x.torch = spec == "torch";
    x
}

/// Code of a scene event kind (its serde tag).
pub(crate) fn kind_code<T: Serialize>(k: &T) -> String {
    match serde_json::to_value(k) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(serde_json::Value::Object(m)) => m.keys().next().cloned().unwrap_or_default(),
        _ => String::new(),
    }
}

/// Cause of a death a link reports, as the event log names it. A hazard death has the text of the
/// daily hazard pass (`we_sim::hazards::death_code`), so the log says the same whether a scene was
/// open or not.
fn link_death_code(c: &we_links::scene::DeathCause) -> String {
    if let we_links::scene::DeathCause::Other(text) = c {
        return text.clone();
    }
    match we_links::hazards::hazard_cause(c) {
        Some(h) => we_sim::hazards::death_code(h),
        None => kind_code(c),
    }
}

impl<S: EventStore> Engine<S> {
    /// Opens a scene on request (w3 3.2). The cast must be alive, embodied, free and at one site;
    /// one whose body does not live to this minute dies, and the open is refused.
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
        // Whoever cannot be read is refused before any body is stepped.
        let persons: Vec<PersonId> = spec.cast.iter().filter_map(|c| c.actor.person()).collect();
        for pid in &persons {
            self.load_actor(*pid, we_core::geo::Xy { x: 0.0, y: 0.0 }, spec.start)?;
        }
        for pid in &persons {
            self.catch_up(*pid, now);
        }
        // A body can die on the way to this minute. That death stands (it is logged, and replay
        // steps the same bodies), so the next open is planned without him; the dead are not cast.
        if let Some(pid) = persons.iter().find(|p| !self.person_lives(**p)) {
            return Err(SceneError::Spec(format!("{pid:?} died before the scene")));
        }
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
        self.refresh_env(&mut s, site, medium == PlaceMedium::Water, &mut envc, now);
        let placed = self.seat_cast(&spec, s.env.as_ref(), side_m);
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
            let mut a = self.load_actor(pid, pos, spec.start)?;
            a.facing = c.face_deg.unwrap_or(we_core::units::Compass::new(face));
            a.side = c.side;
            a.group = c.group;
            s.actors.insert(c.actor, a);
            self.load_gear(&mut s, c.actor);
        }
        self.load_ties(&mut s, now);
        we_links::society::load_kin(&mut s, &self.st);
        we_links::population::load_sleep(&mut s, &self.st);
        let started = {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            self.links.scene_start(&mut s, &mut w)
        };
        let mut diag_logged = 0;
        self.log_link_gaps(&s, &mut diag_logged);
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
                water: medium == PlaceMedium::Water,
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
                diag_logged,
                amb: Ambient::default(),
            },
        );
        Ok(id)
    }

    /// Admits a person to an open scene (w3 8.8): through the door when the place has one, else
    /// at the arena edge. The newcomer acts from the next moment. A refused admission changes
    /// nothing: only an admission is logged, so replay could not repeat anything else.
    pub fn admit(&mut self, id: SceneId, who: PersonId) -> Result<(), SceneError> {
        self.refuse_if_degraded().map_err(SceneError::Commit)?;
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
        let now = self.st.now;
        let first = run.next_time().max(now);
        // Refused before his body is stepped: a refused call is not logged.
        self.load_actor(who, pos, first)?;
        self.catch_up_newcomer(who, now)?;
        let mut a = self.load_actor(who, pos, first)?;
        a.facing = we_core::units::Compass::new(stage::facing(
            pos,
            we_core::geo::Xy {
                x: side / 2.0,
                y: side / 2.0,
            },
        ));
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
        we_links::population::load_sleep(&mut sc, &self.st);
        // What the scene start notes of each cast member, by the same functions of the links: needs
        // into pain, the wounds he brings, the bonds of a captive.
        we_links::body::join(&mut sc, actor);
        we_links::society::join(&mut sc, &self.link, actor);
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

    /// Steps the body of a person of the cast of a scene that opens to `now`, where it otherwise stands
    /// at its last daily step, with the sleep, needs and drink of that minute.
    pub(crate) fn catch_up(&mut self, pid: PersonId, now: Instant) {
        let evs = we_sim::daily::catch_up_person(&mut self.st, &self.or, pid, now);
        self.log_sim(evs);
    }

    /// `catch_up` for a person to be admitted. One whose body does not live to `now` is refused and
    /// left as he was, at his last daily step, with nothing logged (see `admit`): the world layer
    /// goes on with him as with anybody outside a scene.
    fn catch_up_newcomer(&mut self, pid: PersonId, now: Instant) -> Result<(), SceneError> {
        let before = self
            .st
            .people
            .get(pid)
            .cloned()
            .ok_or_else(|| SceneError::Spec(format!("unknown person {pid:?}")))?;
        let gaps = self.st.gaps.clone();
        let evs = we_sim::daily::catch_up_person(&mut self.st, &self.or, pid, now);
        if self.person_lives(pid) {
            self.log_sim(evs);
            return Ok(());
        }
        self.st.people.insert(pid, before);
        self.st.gaps = gaps;
        Err(SceneError::Spec(format!("{pid:?} does not live to this minute")))
    }

    fn person_lives(&self, pid: PersonId) -> bool {
        self.st.people.get(pid).is_some_and(|p| p.core.alive)
    }

    /// A scene actor at `pos` read from the world person (w3 3.2, `population::actor_of`), for the cast
    /// at the open and for a newcomer alike: the body as it stands now, the fear at `first`, his first
    /// moment in the scene. Facing, side and group are the caller's.
    /// A person without a body, or whose skills cannot be read, is refused.
    fn load_actor(
        &self,
        pid: PersonId,
        pos: we_core::geo::Xy,
        first: Instant,
    ) -> Result<SceneActor, SceneError> {
        we_links::population::actor_of(&self.st, &self.or, pid, pos, first)
            .map_err(SceneError::Actor)
    }

    /// The gear of a cast member from the world item registry (w3 3.13): every item he holds,
    /// wears or carries becomes a scene item with its holder and slot, and what is in his hands
    /// fills his hands in order. Items already in the scene keep their scene state. A thing dropped
    /// by him or wrested from him in an open scene, this one or another, is not his to bring, though
    /// the record still names him (`moved_copy`, DECISIONS.md 28).
    pub(crate) fn load_gear(&self, s: &mut Scene, actor: ActorId) {
        for it in self.st.items.on(actor) {
            let ItemAt::Person { slot, .. } = it.at else {
                continue;
            };
            // `s` is out of `self.scenes` while it loads, so it is asked first.
            if s.items.get(&it.id).is_some_and(|x| x.holder != Some(actor))
                || self.moved_copy(it, None).is_some()
            {
                continue;
            }
            s.items
                .entry(it.id)
                .or_insert_with(|| scene_item(it, actor, slot));
            if slot == PersonSlot::Hand {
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

    /// Runs something that acts on the world records from inside a scene (a free act, a step or the
    /// break-off of a long act) and brings the scene's own copy of the things it changed in step.
    /// The links read that copy (`Scene.items`, `SceneActor.hands`), not the records. The other open
    /// scenes are brought in step too (`with_open_gear`): one who left them with a thing can use it,
    /// lay it down or hand it on here, and they still have a copy of it.
    fn with_gear<R>(
        &mut self,
        run: &mut SceneRun,
        act: impl FnOnce(&mut Self, &SceneRun) -> R,
    ) -> R {
        let before = self.gear_records(&run.scene);
        let (r, moved) = self.moves_of(|e| e.with_open_gear(|e| act(e, run)));
        self.refresh_gear(&mut run.scene, &before, &moved);
        r
    }

    /// Runs something that acts on the world records and brings every open scene in step: the held
    /// residue of a long act that lands between two moments, a free act outside the scenes, and the
    /// acts and link effects of a scene that is out of `self.scenes` while it runs, for the others.
    pub(crate) fn with_open_gear<R>(&mut self, act: impl FnOnce(&mut Self) -> R) -> R {
        let before: Vec<(SceneId, BTreeMap<ItemId, Item>)> = self
            .scenes
            .iter()
            .map(|(id, run)| (*id, self.gear_records(&run.scene)))
            .collect();
        let (r, moved) = self.moves_of(act);
        for (id, before) in before {
            if let Some(mut run) = self.scenes.remove(&id) {
                self.refresh_gear(&mut run.scene, &before, &moved);
                self.scenes.insert(id, run);
            }
        }
        r
    }

    /// Runs `act` and returns the things it moved (`note_moves`) with its result. An outer call
    /// learns of them too.
    fn moves_of<R>(&mut self, act: impl FnOnce(&mut Self) -> R) -> (R, BTreeSet<ItemId>) {
        let outer = self.moves_seen.replace(BTreeSet::new());
        let r = act(self);
        let moved = std::mem::replace(&mut self.moves_seen, outer).unwrap_or_default();
        if let Some(outer) = self.moves_seen.as_mut() {
            outer.extend(&moved);
        }
        (r, moved)
    }

    /// Notes the things that applied effects moved, for the `moves_of` that is running. The records
    /// alone do not tell: a thing dropped or wrested by the links and taken back by the one its record
    /// still names moves to where the record already has it. `log_sim` calls this for all applied
    /// effects, in a replay too.
    pub(crate) fn note_moves(&mut self, evs: &[we_sim::events::SimEvent]) {
        let Some(seen) = self.moves_seen.as_mut() else {
            return;
        };
        for ev in evs {
            if let we_sim::events::SimEvent::Applied { effect, .. } = ev {
                if let we_contracts::effect::Effect::ItemMoved { item, .. } = effect.as_ref() {
                    seen.insert(*item);
                }
            }
        }
    }

    /// Applies the effects the links of a scene left (`Scene.effects`) to the world state. That scene
    /// has them already; the other open ones take over what became of their things.
    fn apply_link_effects(&mut self, fx: &[we_contracts::effect::Effect], at: Instant) {
        if fx.is_empty() {
            return;
        }
        self.with_open_gear(|e| match we_sim::apply_effects(&mut e.st, &e.or, fx, None, at) {
            Ok(ev) => e.log_sim(ev),
            Err(err) => e.gap("world.scene.effects", err.to_string()),
        });
    }

    /// `interrupt_acts_of` for an actor of an open scene.
    fn interrupt_in_scene(&mut self, a: ActorId, run: &mut SceneRun, at: Instant) {
        if self.going_acts(a).is_empty() {
            return;
        }
        self.with_gear(run, |e, run| e.interrupt_acts_of(a, Some(run), at));
    }

    /// The world records of the things of a scene: those it has a copy of and those its cast has
    /// on them.
    fn gear_records(&self, s: &Scene) -> BTreeMap<ItemId, Item> {
        self.st
            .items
            .iter()
            .filter(|it| {
                s.items.contains_key(&it.id)
                    || it.at.holder_actor().is_some_and(|a| s.actors.contains_key(&a))
            })
            .map(|it| (it.id, it.clone()))
            .collect()
    }

    /// Carries what changed in the records since `before` into the scene: where a thing is (holder,
    /// slot, worn, hands), its state and its mass. Only a changed field is written: the links keep
    /// changes of their own in the scene copy (a thing drawn, lit or stowed there) that the record
    /// does not know. Such a change of where a thing is ends when an act moves the thing (`moved`),
    /// also to where its record had it all along. A thing whose record is gone, or that went to
    /// somebody or somewhere outside the scene, leaves it; one that came to the cast enters it.
    fn refresh_gear(
        &self,
        s: &mut Scene,
        before: &BTreeMap<ItemId, Item>,
        moved: &BTreeSet<ItemId>,
    ) {
        let after = self.gear_records(s);
        let ids: BTreeSet<ItemId> = before.keys().chain(after.keys()).copied().collect();
        let mut to_hand: Vec<(ActorId, ItemId)> = Vec::new();
        for i in ids {
            let was = before.get(&i);
            let now = after.get(&i);
            let taken_back = moved.contains(&i) && now.is_some_and(|it| !copy_in_step(s, it));
            if taken_back || was.map(|it| &it.at) != now.map(|it| &it.at) {
                // Out of whatever hand had it; a draw or stow under way is void.
                for a in s.actors.values_mut() {
                    for h in a.hands.iter_mut().filter(|h| **h == Some(i)) {
                        *h = None;
                    }
                }
                s.touch.hand.remove(&i);
                s.touch.origin.remove(&i);
                match now.map(|it| (it, &it.at)) {
                    Some((it, ItemAt::Person { slot, holder })) if s.actors.contains_key(holder) => {
                        let x = s
                            .items
                            .entry(i)
                            .or_insert_with(|| scene_item(it, *holder, *slot));
                        x.holder = Some(*holder);
                        x.slot = Some(*slot);
                        x.worn = *slot == PersonSlot::Worn;
                        x.at = None;
                        if *slot == PersonSlot::Hand {
                            to_hand.push((*holder, i));
                        }
                    }
                    Some((_, ItemAt::Place { holder, pos, .. })) if *holder == s.place => {
                        // An act names the place, not the point: the thing lies where the one who
                        // had it stands.
                        let feet = s.items.get(&i).and_then(|x| x.holder).and_then(|h| s.pos(h));
                        if let Some(x) = s.items.get_mut(&i) {
                            x.holder = None;
                            x.slot = None;
                            x.worn = false;
                            x.at = pos.or(feet).or(x.at);
                        }
                    }
                    _ => {
                        s.items.remove(&i);
                    }
                }
            }
            let (Some(was), Some(now), Some(x)) = (was, now, s.items.get_mut(&i)) else {
                continue;
            };
            if was.state != now.state {
                x.state = now.state;
                x.wet = now.state == ItemState::Wet;
                x.soak_kg = if x.wet { now.soak } else { None };
            }
            if was.mass_kg != now.mass_kg {
                x.mass_kg = now.mass_kg;
            }
        }
        // After every hand is emptied of what left it: a swap finds the hands free.
        for (a, i) in to_hand {
            let grips = s.items.get(&i).map_or(1, |x| usize::from(x.grips.max(1)));
            if let Some(x) = s.actors.get_mut(&a) {
                for h in x.hands.iter_mut().filter(|h| h.is_none()).take(grips) {
                    *h = Some(i);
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
                let mut made_ready = None;
                if !run.ready {
                    let reg = self.links;
                    let at = run.next_time();
                    let logged = run.scene.events.len();
                    let mut percepts = BTreeMap::new();
                    // The perceive point runs only after a clean before_inputs (w2 3.1).
                    let r = reg
                        .before_inputs(&mut run.scene)
                        .and_then(|()| reg.perceive(&mut run.scene, &mut percepts));
                    run.percepts = percepts;
                    run.ready = true;
                    made_ready = Some(run.scene.moment);
                    progress = true;
                    let new_events = run.scene.events.get(logged..).unwrap_or_default();
                    let woken = woken(new_events, |a| waking_cause(run.percepts.get(&a)));
                    if let Err(e) = r {
                        // The moment never reaches its inputs: the scene fails (w2 3.1).
                        self.fail_scene(id, &e)?;
                        break;
                    }
                    // Who woke decides in this moment, so his body is awake before he does.
                    self.wake_before_inputs(id, &woken, at);
                }
                if !self.scene_decided(id) {
                    // The moment waits: its ready pass has no other row, and replay must run it
                    // before the inputs that follow.
                    if let Some(i) = made_ready {
                        self.emit(WorldEvent::MomentReady { scene: id, i });
                    }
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
                self.interrupt_in_scene(a, &mut run, at);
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
            if let Some(verb) = run.busy.get(&a).cloned() {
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
                self.interrupt_in_scene(a, &mut run, at);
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
                                let r = self.with_gear(&mut run, |e, run| {
                                    e.dispatch_free_in(c, pid, frame, Some(run))
                                });
                                // An act longer than the step (or durative) runs on as a
                                // process of the acts store (s11 3.10).
                                let going = r.going;
                                if going {
                                    run.busy.insert(a, r.verb.clone());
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
        for rep in self.with_gear(&mut run, |e, run| e.advance_acts(run, at)) {
            let feel = match rep.state {
                we_acts::ProcState::Going => Feel::Going,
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
        self.log_link_gaps(&run.scene, &mut run.diag_logged);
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
        self.apply_link_effects(&fx, at);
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
        // Sleepers woken in the resolution (a touch) wake in their bodies too.
        let shaken = woken(&events, |_| we_body::types::Cause::Forced);
        self.wake_bodies(&run, id, &shaken, at, &after, &mut inbox);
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
        // Deaths (w2 2.4). A link that killed somebody says of what in its `Death` event. That was
        // before the body tick of the moment, so it goes before what the body says. A death that
        // neither explains is a gap.
        let mut link_causes: BTreeMap<ActorId, String> = BTreeMap::new();
        for ev in &events {
            if let (we_links::scene::SceneEventKind::Death { cause }, Some(a)) =
                (&ev.kind, ev.actor)
            {
                link_causes
                    .entry(a)
                    .or_insert_with(|| link_death_code(cause));
            }
        }
        let mut dead: Vec<(PersonId, String)> = Vec::new();
        for (a, _) in run.scene.actors.iter().filter(|(_, x)| !x.alive) {
            let Some(p) = a.person() else { continue };
            let Some(x) = self.st.people.get(p).filter(|x| x.core.alive) else {
                continue;
            };
            let cause = link_causes.remove(a).or_else(|| {
                let of_body = x.body.as_ref().and_then(|b| b.vit.death_cause);
                of_body.map(|c| kind_code(&c))
            });
            let cause = match cause {
                Some(c) => c,
                None => {
                    self.gap("world.scene.death_cause", format!("{p:?}"));
                    DEATH_CAUSE_UNKNOWN.to_string()
                }
            };
            dead.push((p, cause));
        }
        if !dead.is_empty() {
            for (p, _) in &dead {
                run.busy.remove(&ActorId::Person(*p));
                self.interrupt_in_scene(ActorId::Person(*p), &mut run, at);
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
        // Who was killed in the moment he chose to leave did not get out: the body stays here.
        leaving.retain(|(a, _)| {
            let alive = run.scene.actors.get(a).is_some_and(|x| x.alive);
            if let (false, Some(v)) = (alive, views.get_mut(a)) {
                v.feel = Feel::Stopped;
            }
            alive
        });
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
                self.leave_scene(&mut run.scene, *a, *to, at);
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
            self.interrupt_in_scene(a, &mut run, at);
            self.leave_scene(&mut run.scene, a, Some(to), at);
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

    /// Wakes the bodies of those the perceive point of the moment at `at` woke (w2 3.10), before the
    /// decisions are asked for: acts, menus and reaction times read the body. What the
    /// controllers felt or heard of it joins the inbox of the decision they now owe.
    fn wake_before_inputs(
        &mut self,
        id: SceneId,
        woken: &[(ActorId, we_body::types::Cause)],
        at: Instant,
    ) {
        if woken.is_empty() {
            return;
        }
        let Some(run) = self.scenes.remove(&id) else {
            return;
        };
        let mut inbox: BTreeMap<ActorId, Inbox> = BTreeMap::new();
        self.wake_bodies(&run, id, woken, at, &run.percepts, &mut inbox);
        self.scenes.insert(id, run);
        for s in self.sessions.values_mut() {
            if let Some(b) = inbox.remove(&ActorId::Person(s.person)) {
                s.inbox.felt.extend(b.felt);
                s.inbox.heard.extend(b.heard);
            }
        }
    }

    /// The links wake the scene copy of a sleeper; the sleep itself belongs to the body (w3 3.15),
    /// and the body tick copies it back into the scene. So each body of `woken` is caught up to
    /// `at` and woken there, with its sleep inertia and its Woke event. An unconscious body
    /// does not wake from a sound or a touch. The end of the sleep that was broken off holds nobody
    /// any longer: who is woken is free from that minute on, once the scene lets him go
    /// (DECISIONS.md 35).
    fn wake_bodies(
        &mut self,
        run: &SceneRun,
        id: SceneId,
        woken: &[(ActorId, we_body::types::Cause)],
        at: Instant,
        percepts: &BTreeMap<ActorId, Vec<Percept>>,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        if woken.is_empty() {
            return;
        }
        let outside = we_sim::sky::outside_env(&self.st, &self.or, run.site, at).map(|x| x.1);
        let params = self.or.body.clone();
        let mut cues: Vec<(ActorId, String, Option<String>)> = Vec::new();
        for (a, cause) in woken {
            let Some(pid) = a.person() else { continue };
            let ctx = self.st.step_ctx(pid, at);
            let env = self.body_env_in(run, pid, outside.as_ref());
            let Some(p) = self.st.people.get_mut(pid).filter(|p| p.core.alive) else {
                continue;
            };
            let mut evs = Vec::new();
            catch_up_body(p, at, &env, &ctx, &params, &mut evs);
            let mut held_until = None;
            if let Some(b) = p.body.as_mut().filter(|b| b.vit.conscious() && b.asleep()) {
                b.wake(*cause, &ctx, &params, &mut evs);
                let minute = at.minute().0;
                let old = p.plan.busy_until;
                p.plan.busy_until = old.min(minute);
                p.ext.woke = p.ext.woke.min(minute);
                held_until = Some(old);
            }
            cues.extend(evs.iter().map(|e| body_cue_row(*a, e)));
            if held_until.is_some() {
                self.st.schedule_wake(pid, held_until);
            }
        }
        self.tell_body_events(id, &run.scene.present(), cues, percepts, inbox);
    }

    /// The environment of a cast body: the scene's, else the weather outside.
    fn body_env_in(
        &self,
        run: &SceneRun,
        pid: PersonId,
        outside: Option<&we_contracts::body::BodyEnv>,
    ) -> we_contracts::body::BodyEnv {
        match (
            run.scene.env.as_ref(),
            self.st.people.get(pid).and_then(|p| p.body.as_ref()),
        ) {
            (Some(e), Some(b)) => e.body_env(Some(b.bsa_m2())),
            _ => outside.cloned().unwrap_or_default(),
        }
    }

    /// The body tick of a moment (w3 3.12.4): the world bodies of the present cast advance in
    /// place to the end of the moment (scenes run in place, w3 8.1, so there is nothing to fold
    /// back on close). A body behind the moment start is first caught up at its logged mean MET
    /// (as the daily step would have done). Holds in water, doze, the scene copy of the body.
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
            let ctx0 = self.st.step_ctx(pid, at);
            let ctx = self.st.step_ctx(pid, t_end);
            let env = self.body_env_in(run, pid, outside.as_ref());
            let verb = verb_of.get(a).map(String::as_str);
            let extra_heat = run.scene.actors.get(a).map_or(0.0, |x| x.extra_heat_w);
            let bound = run.scene.actors.get(a).is_some_and(|x| x.bound);
            let fight_live = run.scene.fight_live();
            let Some(p) = self.st.people.get_mut(pid) else {
                continue;
            };
            if !p.core.alive {
                continue;
            }
            let mut evs = Vec::new();
            catch_up_body(p, at, &env, &ctx0, &params, &mut evs);
            let dt = t_end.since(p.cursor.max(at)).as_seconds_f64();
            let Some(b) = p.body.as_mut() else { continue };
            if dt > 0.0 {
                let mut act = we_body::body::BodyAction {
                    met: verb.and_then(moment::met_of_verb),
                    extra_heat_w: extra_heat,
                    threat: if fight_live { FIGHT_THREAT } else { 0.0 },
                    ..we_body::body::BodyAction::default()
                };
                if !(fighting.contains(a) && !water) && !water {
                    act.posture = verb.and_then(moment::posture_of_verb);
                }
                if water {
                    if let Some(m) = verb.and_then(moment::swim_of_verb) {
                        act.swim = m;
                    }
                } else if bound && act.posture.unwrap_or(b.posture) == Posture::Stand {
                    // The bound do not stand (w2 2.9, `society::join`): the body sits as his scene
                    // copy does, which follows it from here on.
                    act.posture = Some(Posture::Sit);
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
            let (alive, asleep, uncon, pain, lost, posture) = (
                b.vit.alive,
                b.asleep(),
                b.vit.loc_cause.is_some(),
                b.pain,
                b.blood.lost_l,
                b.posture,
            );
            if let Some(x) = run.scene.actors.get_mut(a) {
                x.alive = x.alive && alive;
                x.asleep = asleep;
                x.unconscious = uncon;
                x.pain = if pain.is_finite() {
                    we_body::pain::pain01(pain)
                } else {
                    x.pain
                };
                if lost.is_finite() {
                    x.sheet.blood_lost_l = x.sheet.blood_lost_l.max(lost);
                }
                if !fighting.contains(a) || water {
                    x.posture = posture;
                }
            }
            cues.extend(evs.iter().map(|e| body_cue_row(*a, e)));
        }
        // Who fell asleep or woke in this step: his sleep phase follows the body too.
        we_links::population::load_sleep(&mut run.scene, &self.st);
        // The fight sheets follow the bodies (w3 3.15 sync_fight_sheets).
        self.sync_fight_sheets(run, t_end);
        // 3. Body events as perceived (w3 3.12.6).
        self.tell_body_events(id, &cast, cues, after, inbox);
    }

    /// Body events as perceived (w3 3.12.6): each is logged with who saw it; the subject and the
    /// hearers get it in the inbox.
    fn tell_body_events(
        &mut self,
        id: SceneId,
        cast: &[ActorId],
        cues: Vec<(ActorId, String, Option<String>)>,
        percepts: &BTreeMap<ActorId, Vec<Percept>>,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        for (s, kind, cause) in cues {
            let mut seen_by = Vec::new();
            if let Some(cue) = moment::body_cue(&kind, cause.as_deref()) {
                for v in cast {
                    let own = *v == s;
                    let ps = percepts.get(v).map(Vec::as_slice).unwrap_or(&[]);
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

    /// People awake at `at` in the places linked to the scene place, not in the scene. Their bodies
    /// stand at their last daily step, so their sleep is asked of the instant, not of the body's clock.
    fn awake_next_door(&self, run: &SceneRun, at: Instant) -> u32 {
        let at_min = at.total_ms() as f64 / 60_000.0;
        self.graphs.get(&run.site).map_or(0, |g| {
            g.neighbours(run.spec.place)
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
                                x.core.alive
                                    && x.body
                                        .as_ref()
                                        .is_some_and(|b| !b.needs.sleep.asleep_at(at_min))
                            })
                        })
                        .count() as u32
                })
                .sum::<u32>()
        })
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
        let p = stage::neighbour_noise_p(self.awake_next_door(run, at), run.spec.step_seconds());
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

    /// Takes a person out of a scene that goes on (w3 3.14). The link folds back what the hazards of
    /// the scene left on them now: the fear, while the scene still knows their state (at the end of
    /// the scene it would have calmed), and the events already settled for them, which a midnight
    /// before the end of the scene must not settle again. Their captivity goes to the world with them
    /// (`society::leave`). The world acts for them from here on.
    fn leave_scene(&mut self, s: &mut Scene, a: ActorId, to: Option<PlaceId>, at: Instant) {
        {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            we_links::hazards::leave(s, &mut w, a);
        }
        we_links::society::leave(s, &mut self.link, a);
        s.actors.remove(&a);
        self.release(a, to, at);
        self.act_on_fear(s, a.person(), at);
    }

    /// \[NEW\] (spec-mind-perc:F4) Logs the fear the hazards link stored since the last call, and
    /// breaks off the action the `released` had before the scene if their fear calls for flight, as
    /// the daily pass does: a panic calms below the flee threshold within minutes, so a plan that
    /// ran on until the evening would hide it from every decision. The fear need not come from the
    /// scene: a household fire of the daily pass frightens a held person too, but cannot interrupt
    /// them while the scene holds them. So call it after `release`, with everybody released.
    fn act_on_fear(
        &mut self,
        s: &mut Scene,
        released: impl IntoIterator<Item = PersonId>,
        at: Instant,
    ) {
        let raised = std::mem::take(&mut s.hazards.raised);
        let mut who: BTreeSet<PersonId> = released.into_iter().collect();
        // The scene end also stores the fear of people who are no longer in the scene.
        who.extend(raised.iter().filter_map(|e| e.actor()));
        let who: Vec<PersonId> = who.into_iter().collect();
        self.log_sim(raised.into_iter().map(we_sim::SimEvent::Mind).collect());
        we_sim::hazards::break_off(&mut self.st, &self.or, at, &who);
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

    /// Closes a scene (w3 3.18): link end point, fold-back, release of the cast.
    ///
    /// A failing `scene_end` (w2 3.1: every link still ran it, the first error is returned)
    /// fails the scene: `SceneFailed`, end [`SCENE_FAILED`] without a fight reason, and no
    /// pursuit scene follows. The fold-back effects are still applied: they are what the links
    /// that ended cleanly (and the moments before) handed back, and links write part of their
    /// fold-back straight into the world, so dropping the queued rest would leave the world half
    /// folded. The cast is released either way, and who is in panic then, from the scene or from the
    /// daily pass, drops the old plan (`act_on_fear`).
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
        self.log_link_gaps(&run.scene, &mut run.diag_logged);
        let (end, fight_reason, pursuit) = match ended {
            Ok(()) => (end, fight_reason, pursuit),
            Err(e) => {
                self.note_failure(id, &e);
                (SCENE_FAILED, None, None)
            }
        };
        let fx = std::mem::take(&mut run.scene.effects);
        self.apply_link_effects(&fx, at);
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
        self.with_open_gear(|e| {
            for a in busy {
                e.interrupt_acts_of(a, Some(&run), at);
            }
        });
        run.busy.clear();
        let mut released: Vec<PersonId> = Vec::new();
        for a in cast {
            let Some(pid) = a.person() else { continue };
            cast_persons.insert(pid);
            if self
                .st
                .people
                .get(pid)
                .is_some_and(|p| p.scene_held == Some(id))
            {
                self.release(a, None, at);
                released.push(pid);
            }
        }
        self.act_on_fear(&mut run.scene, released, at);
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
                self.gap("world.scene.auto", e.to_string());
            }
        }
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

/// The actors woken in these scene events (w2 2.4 `Woke`), each with the cause for his body.
fn woken(
    events: &[we_links::scene::SceneEvent],
    cause: impl Fn(ActorId) -> we_body::types::Cause,
) -> Vec<(ActorId, we_body::types::Cause)> {
    events
        .iter()
        .filter(|e| e.kind == we_links::scene::SceneEventKind::Woke)
        .filter_map(|e| e.actor)
        .map(|a| (a, cause(a)))
        .collect()
}

/// What woke a sleeper at the perceive point: a sound he heard, else he was shaken awake (a
/// vibration, w2 3.10).
fn waking_cause(percepts: Option<&Vec<Percept>>) -> we_body::types::Cause {
    let heard = percepts.is_some_and(|l| {
        l.iter()
            .any(|x| matches!(x.level, we_contracts::scales::PerceptLevel::Hearing(_)))
    });
    if heard {
        we_body::types::Cause::Sound
    } else {
        we_body::types::Cause::Forced
    }
}

/// Steps a body that is behind `at` up to it, at the mean MET logged since its last step (as the
/// daily step would have done). The logged minutes are spent either way.
fn catch_up_body(
    p: &mut we_sim::Person,
    at: Instant,
    env: &we_contracts::body::BodyEnv,
    ctx: &we_body::body::StepCtx,
    params: &we_body::params::BodyParams,
    evs: &mut Vec<we_body::types::BodyEvent>,
) {
    let (met_min, cover) = (
        std::mem::take(&mut p.ext.met_min),
        std::mem::take(&mut p.ext.met_cover_min),
    );
    let lag = at.since(p.cursor).as_seconds_f64();
    let Some(b) = p.body.as_mut() else { return };
    if lag > 0.0 {
        let act = we_body::body::BodyAction {
            met: we_sim::daily::mean_met(met_min, cover, lag / 60.0),
            ..we_body::body::BodyAction::default()
        };
        b.step(lag, env, &act, ctx, params, evs);
        p.cursor = at;
    }
}

/// A body event as the row `tell_body_events` reads: whose, kind code, cause code.
fn body_cue_row(
    a: ActorId,
    e: &we_body::types::BodyEvent,
) -> (ActorId, String, Option<String>) {
    (a, body_kind_code(&e.kind), e.cause.as_ref().map(kind_code))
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
    use crate::control::{ControlMode, HKey, Pending};
    use we_contracts::control::{EntityRef, Frame, Handle};
    use we_contracts::effect::Effect;
    use we_contracts::keys::{ClassId, ControllerId, SpecKey};
    use we_contracts::scales::{ItemSize, PlaceSlot, Role};
    use we_core::geo::Xy;
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;

    struct Stage {
        e: Engine<MemStore>,
        c: [ControllerId; 2],
        a: [ActorId; 2],
        id: SceneId,
        cloak: ItemId,
        loaf: ItemId,
    }

    impl Stage {
        /// A daily scene of two controlled persons within arm's reach, with a step of `step_s`
        /// seconds; the first has a cloak and a loaf in his hands, the second has empty hands.
        fn new(step_s: i64) -> Stage {
            let mut g: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
            g.persons = 4;
            let mut e = Engine::genesis(
                WorldSeed(63),
                &g,
                crate::config::EngineConfig::bare(),
                MemStore::new(),
            )
            .unwrap();
            let p: Vec<PersonId> = e
                .st
                .people
                .iter()
                .filter(|(_, x)| x.core.alive && x.body.is_some())
                .map(|(p, _)| p)
                .take(2)
                .collect();
            let a = [ActorId::Person(p[0]), ActorId::Person(p[1])];
            let place = e.st.whereabouts.place_of(a[0]).unwrap();
            crate::engine::put(&mut e.st, a[1], place);
            // Free hands: whatever genesis put in them goes to the bag.
            for holder in a {
                let ids: Vec<ItemId> = e.st.items.on(holder).iter().map(|it| it.id).collect();
                for i in ids {
                    let it = e.st.items.get_mut(i).unwrap();
                    if it.at.in_hand_of(holder) {
                        it.at = ItemAt::Person { slot: PersonSlot::Bag, holder };
                    }
                }
            }
            let mut give = |kind, spec: &str, mass_kg| {
                e.st.items.create(
                    &mut e.st.ids,
                    kind,
                    SpecKey::new(spec).unwrap(),
                    mass_kg,
                    ItemSize::Small,
                    ItemAt::Person { slot: PersonSlot::Hand, holder: a[0] },
                    Some(a[0]),
                )
            };
            let cloak = give(ItemKind::Clothing, "cloak", 1.5);
            let loaf = give(ItemKind::Food, "bread", 0.5);
            let c = [
                e.attach(p[0], ControlMode::External).unwrap(),
                e.attach(p[1], ControlMode::External).unwrap(),
            ];
            let role = |actor, x| CastRole {
                actor,
                tier: CastTier::Lead,
                side: None,
                group: None,
                at_m: Some(Xy::new(x, 1.0)),
                face_deg: None,
            };
            let spec = SceneSpec {
                key: SceneKey::new("t.gear").unwrap(),
                kind: SceneKind::Daily,
                place,
                start: e.st.now,
                step: Span::seconds(step_s),
                cast: vec![role(a[0], 1.0), role(a[1], 1.5)],
                ends: vec![],
                max_moments: 40,
                beats: vec![],
            };
            let id = e.open_scene(spec).unwrap();
            assert_eq!(e.run_until_decision(Span::minutes(5)).unwrap().waiting.len(), 2);
            let s = Stage { e, c, a, id, cloak, loaf };
            assert!(s.holds(0, cloak) && s.holds(0, loaf));
            s
        }

        fn scene(&self) -> &Scene {
            &self.e.scenes[&self.id].scene
        }

        fn holds(&self, who: usize, i: ItemId) -> bool {
            self.scene().actors[&self.a[who]].holds(i)
        }

        fn going(&self) -> bool {
            !self.e.going_acts(self.a[0]).is_empty()
        }

        /// One moment: the first does `kind`, the second waits.
        fn moment(&mut self, kind: MenuKind) {
            for (c, kind) in [(self.c[0], kind), (self.c[1], MenuKind::Wait)] {
                self.e.sessions.get_mut(&c).unwrap().pending =
                    Some(Pending { kind, say: None, to: None });
            }
            self.e.settle().unwrap();
            let waiting = self.e.run_until_decision(Span::minutes(5)).unwrap().waiting;
            assert_eq!(waiting.len(), 2, "gaps {:?}", self.e.st.gaps);
        }

        fn handle(&mut self, k: HKey) -> Handle {
            Handle(self.e.sessions.get_mut(&self.c[0]).unwrap().handle(k))
        }

        /// The free act `class` of the first on a thing.
        fn act(&mut self, class: &str, on: ItemId, to: Option<ActorId>) -> MenuKind {
            let mut roles = BTreeMap::new();
            roles.insert(Role::Patient, EntityRef::Thing(self.handle(HKey::Item(on))));
            if let Some(to) = to {
                roles.insert(Role::Recipient, EntityRef::Stranger(self.handle(HKey::Actor(to))));
            }
            MenuKind::Free {
                frame: Frame { class: ClassId::new(class).unwrap(), roles, amount: None },
            }
        }
    }

    /// The links read the scene's copy of a thing: what a free act does to the record is there in
    /// the same moment, also when the act ends as a long act of a later one.
    #[test]
    fn a_cloak_put_on_in_a_scene_is_worn_there() {
        for (step_s, long) in [(120, false), (5, true)] {
            let mut s = Stage::new(step_s);
            let (me, cloak) = (s.a[0], s.cloak);
            let wear = s.act("wear", cloak, None);
            s.moment(wear);
            assert_eq!(s.going(), long, "step {step_s} s, gaps {:?}", s.e.st.gaps);
            if long {
                assert!(s.holds(0, cloak), "not on yet");
            }
            for _ in 0..30 {
                if s.going() {
                    s.moment(MenuKind::Continue);
                }
            }
            let worn = ItemAt::Person { slot: PersonSlot::Worn, holder: me };
            assert_eq!(s.e.st.items.get(cloak).unwrap().at, worn, "gaps {:?}", s.e.st.gaps);
            let x = &s.scene().items[&cloak];
            assert_eq!((x.holder, x.slot, x.worn), (Some(me), Some(PersonSlot::Worn), true));
            assert!(!s.holds(0, cloak), "step {step_s} s");
            assert!(s.holds(0, s.loaf), "the other hand keeps its thing");
            assert_eq!(s.scene().actors[&me].free_hands(), 1);
        }
    }

    /// A long `wear` puts the thing on the one who dressed, whoever has it when the act ends
    /// (DECISIONS.md 28).
    #[test]
    fn a_cloak_taken_while_dressing_is_not_worn_by_the_taker() {
        for taken in [true, false] {
            let mut s = Stage::new(5);
            let ([me, other], cloak) = (s.a, s.cloak);
            let place = s.e.scenes[&s.id].spec.place;
            let wear = s.act("wear", cloak, None);
            s.moment(wear);
            assert!(s.going(), "gaps {:?}", s.e.st.gaps);
            let to = if taken {
                ItemAt::Person { slot: PersonSlot::Hand, holder: other }
            } else {
                ItemAt::Place { slot: PlaceSlot::Place, holder: place, pos: None }
            };
            let now = s.e.st.now;
            let moved = [Effect::ItemMoved { item: cloak, to: to.clone() }];
            s.e.with_open_gear(|e| e.apply_act_contract(&moved, false, now, "t.contract"));
            assert_eq!(s.e.st.items.get(cloak).unwrap().at, to);
            for _ in 0..30 {
                if s.going() {
                    s.moment(MenuKind::Continue);
                }
                let at = &s.e.st.items.get(cloak).unwrap().at;
                assert_ne!(*at, ItemAt::Person { slot: PersonSlot::Worn, holder: other });
            }
            assert!(!s.going());
            let worn = ItemAt::Person { slot: PersonSlot::Worn, holder: me };
            assert_eq!(s.e.st.items.get(cloak).unwrap().at, worn, "taken {taken}: gaps {:?}", s.e.st.gaps);
            assert!(!s.holds(1, cloak));
            let late = s.e.st.gaps.seen().any(|(c, _)| c.as_str() == "world.acts.late");
            assert!(!late, "{:?}", s.e.st.gaps);
        }
    }

    /// Whoever takes the thing and leaves with it keeps it: the re-check of the next moment finds it out
    /// of reach and breaks the dressing off, which leaves the condition of the thing as it was
    /// (DECISIONS.md 28).
    #[test]
    fn a_cloak_carried_out_while_dressing_stays_with_the_taker() {
        for open in [None, Some(we_contracts::keys::StateKey::new("cut").unwrap())] {
            let mut s = Stage::new(5);
            let ([me, other], cloak) = (s.a, s.cloak);
            let thing = we_contracts::actions::EntityId::Item(cloak);
            if let Some(key) = &open {
                s.e.st.entity_states.insert(thing.clone(), key.clone());
            }
            let wear = s.act("wear", cloak, None);
            s.moment(wear);
            assert!(s.going(), "gaps {:?}", s.e.st.gaps);
            let theirs = ItemAt::Person { slot: PersonSlot::Hand, holder: other };
            let now = s.e.st.now;
            let moved = [Effect::ItemMoved { item: cloak, to: theirs.clone() }];
            s.e.with_open_gear(|e| e.apply_act_contract(&moved, false, now, "t.contract"));
            assert_eq!(s.e.st.items.get(cloak).unwrap().at, theirs);
            let away = {
                let (g, here) = s.e.place_of(me.person().unwrap()).unwrap();
                let l = g.graph.links.iter().find(|l| l.a == here || l.b == here).unwrap();
                if l.a == here { l.b } else { l.a }
            };
            let decide = |s: &mut Stage, who: usize, kind: MenuKind| {
                s.e.sessions.get_mut(&s.c[who]).unwrap().pending = Some(Pending { kind, say: None, to: None });
            };
            decide(&mut s, 0, MenuKind::Continue);
            decide(&mut s, 1, MenuKind::Go { to: away });
            s.e.settle().unwrap();
            assert!(!s.scene().actors.contains_key(&other), "he left");
            assert_eq!(s.e.st.whereabouts.place_of(other), Some(away));
            assert!(s.going(), "still dressing when the other leaves");
            // Outside the scene he has a decision of his own to make: he waits, and the scene goes on.
            s.e.wait_inner(s.c[1], Span::hours(1));
            for _ in 0..30 {
                if !s.going() {
                    break;
                }
                decide(&mut s, 0, MenuKind::Continue);
                s.e.settle().unwrap();
                s.e.run_until_decision(Span::minutes(5)).unwrap();
                assert_eq!(s.e.st.items.get(cloak).unwrap().at, theirs, "gaps {:?}", s.e.st.gaps);
            }
            assert!(!s.going());
            assert_eq!(s.e.st.items.get(cloak).unwrap().at, theirs);
            assert_eq!(s.e.st.entity_states.get(&thing), open.as_ref(), "a broken-off dressing leaves the condition of the cloak alone");
            assert!(s.e.scenes.contains_key(&s.id), "the re-check stopped the act, not the end of the scene");
            let ends: Vec<String> = s
                .e
                .god()
                .events_of::<WorldEvent>()
                .unwrap()
                .into_iter()
                .filter_map(|w| match w {
                    WorldEvent::LongAct { actor, end, .. } if actor == me => Some(end),
                    _ => None,
                })
                .collect();
            assert_eq!(ends, ["stopped"]);
        }
    }

    /// What a staged long act does to its things is held until its work time is over and lands
    /// between two moments: the eaten loaf leaves the scene and the hand there, too.
    #[test]
    fn a_loaf_eaten_by_a_staged_long_act_leaves_the_scene() {
        let mut s = Stage::new(5);
        let (me, cloak, loaf) = (s.a[0], s.cloak, s.loaf);
        // A crust: a minute of eating (the food table: 1200 s per kg), within the scene's moments.
        s.e.st.items.get_mut(loaf).unwrap().mass_kg = 0.05;
        let eat = s.act("food.eat", loaf, None);
        s.moment(eat);
        assert!(s.going(), "gaps {:?}", s.e.st.gaps);
        assert_eq!(s.e.acts_ext.router.pending(), 1, "staged, its rows wait: {:?}", s.e.st.gaps);
        assert!(s.e.st.items.get(loaf).is_some() && s.holds(0, loaf), "not eaten yet");
        for _ in 0..30 {
            if s.e.acts_ext.router.pending() > 0 {
                s.moment(MenuKind::Continue);
            }
        }
        assert!(s.e.st.items.get(loaf).is_none(), "gaps {:?}", s.e.st.gaps);
        assert!(!s.scene().items.contains_key(&loaf));
        assert!(!s.holds(0, loaf) && s.holds(0, cloak));
        assert_eq!(s.scene().actors[&me].free_hands(), 1);
    }

    #[test]
    fn a_thing_handed_over_in_a_scene_is_in_the_others_hand_there() {
        let mut s = Stage::new(120);
        let (other, loaf) = (s.a[1], s.loaf);
        let give = s.act("transfer_possession", loaf, Some(other));
        s.moment(give);
        assert!(s.e.st.items.get(loaf).unwrap().at.in_hand_of(other), "gaps {:?}", s.e.st.gaps);
        let x = &s.scene().items[&loaf];
        assert_eq!((x.holder, x.slot), (Some(other), Some(PersonSlot::Hand)));
        assert!(!s.holds(0, loaf) && s.holds(1, loaf));
    }

    /// The links drop and wrest a thing in the scene's copy only, so its record still names the one who
    /// lost it. When he takes it back by a free act the record does not change, but the scene has the
    /// thing in his hand again, and nobody else has it there.
    #[test]
    fn a_thing_lost_in_a_scene_and_taken_back_is_in_the_hand_there() {
        for wrested in [false, true] {
            let mut s = Stage::new(120);
            let ([me, other], loaf) = (s.a, s.loaf);
            if wrested {
                // What the fight link leaves of a wrest: the scene's copy and the hands there.
                let scene = &mut s.e.scenes.get_mut(&s.id).unwrap().scene;
                scene.items.get_mut(&loaf).unwrap().holder = Some(other);
                for h in scene.actors.get_mut(&me).unwrap().hands.iter_mut() {
                    if *h == Some(loaf) {
                        *h = None;
                    }
                }
                scene.actors.get_mut(&other).unwrap().hands[0] = Some(loaf);
            } else {
                let action = we_links::ActionId::Drop;
                s.moment(MenuKind::Link { action, target: Target::Item(loaf) });
            }
            assert_eq!(s.scene().items[&loaf].holder, wrested.then_some(other));
            assert!(!s.holds(0, loaf), "wrested {wrested}");
            let recorded = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
            assert_eq!(s.e.st.items.get(loaf).unwrap().at, recorded, "the links leave the record alone");
            let grasp = s.act("grasp", loaf, None);
            s.moment(grasp);
            assert_eq!(s.e.st.items.get(loaf).unwrap().at, recorded);
            let x = &s.scene().items[&loaf];
            let has = (x.holder, x.slot, x.at);
            assert_eq!(has, (Some(me), Some(PersonSlot::Hand), None), "wrested {wrested}: gaps {:?}", s.e.st.gaps);
            assert!(s.holds(0, loaf) && s.holds(0, s.cloak), "wrested {wrested}");
            assert!(!s.holds(1, loaf), "wrested {wrested}");
            let run = &s.e.scenes[&s.id];
            assert!(s.e.moved_copy(s.e.st.items.get(loaf).unwrap(), Some(run)).is_none(), "his again");
        }
    }

    /// The same when he left the scene and picks the thing up from its floor in the daily mode: he has
    /// it with him, so the scene has it no more.
    #[test]
    fn a_thing_dropped_in_a_scene_and_picked_up_from_outside_leaves_the_scene() {
        let mut s = Stage::new(120);
        let (me, loaf) = (s.a[0], s.loaf);
        s.moment(MenuKind::Link { action: we_links::ActionId::Drop, target: Target::Item(loaf) });
        assert_eq!(s.scene().items[&loaf].holder, None);
        let p = me.person().unwrap();
        s.e.scenes.get_mut(&s.id).unwrap().scene.actors.remove(&me).unwrap();
        s.e.st.people.get_mut(p).unwrap().scene_held = None;
        let MenuKind::Free { frame } = s.act("grasp", loaf, None) else { unreachable!() };
        assert!(s.e.dispatch_free(s.c[0], p, &frame).0, "gaps {:?}", s.e.st.gaps);
        assert!(s.e.st.items.get(loaf).unwrap().at.in_hand_of(me));
        assert!(!s.scene().items.contains_key(&loaf));
        assert!(s.e.moved_copy(s.e.st.items.get(loaf).unwrap(), None).is_none(), "his again");
    }

    /// Only what the act changed is carried over: a thing the links moved in the scene alone stays
    /// as they left it, a thing used up leaves the scene, one laid down lies where its holder stood.
    #[test]
    fn the_scene_takes_over_only_what_the_records_changed() {
        let mut s = Stage::new(20);
        let ([me, other], cloak, loaf) = (s.a, s.cloak, s.loaf);
        let mut run = s.e.scenes.remove(&s.id).unwrap();
        let (now, place) = (s.e.st.now, run.spec.place);
        // Stowed by the hand link: the record still says in the hand.
        run.scene.items.get_mut(&loaf).unwrap().slot = Some(PersonSlot::Bag);
        for h in run.scene.actors.get_mut(&me).unwrap().hands.iter_mut() {
            if *h == Some(loaf) {
                *h = None;
            }
        }
        let floor = ItemAt::Place { slot: PlaceSlot::Place, holder: place, pos: None };
        let fx = [
            Effect::ItemState { item: cloak, from: None, to: ItemState::Wet },
            Effect::ItemMoved { item: cloak, to: floor },
        ];
        s.e.with_gear(&mut run, |e, _| e.apply_act_contract(&fx, false, now, "t.contract"));
        let x = &run.scene.items[&cloak];
        assert_eq!((x.holder, x.slot, x.state, x.wet), (None, None, ItemState::Wet, true));
        assert!(x.at.is_some() && x.at == run.scene.pos(me));
        assert_eq!(run.scene.items[&loaf].slot, Some(PersonSlot::Bag));
        assert_eq!(run.scene.actors[&me].free_hands(), 2);

        let take = [Effect::ItemMoved {
            item: cloak,
            to: ItemAt::Person { slot: PersonSlot::Hand, holder: other },
        }];
        s.e.with_gear(&mut run, |e, _| {
            e.apply_act_contract(&take, false, now, "t.contract");
            e.st.remove_item(loaf);
        });
        let x = &run.scene.items[&cloak];
        assert_eq!((x.holder, x.slot, x.at), (Some(other), Some(PersonSlot::Hand), None));
        assert!(run.scene.actors[&other].holds(cloak));
        assert!(!run.scene.items.contains_key(&loaf));
        assert!(run.scene.consumed.is_empty(), "nothing left to break at the end of the scene");
    }
}

/// Fear, deaths and gaps of the links in a scene.
#[cfg(test)]
mod outcome_tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::{ControlMode, StopReason};
    use we_contracts::control::Intent;
    use we_contracts::scales::{FearState, MoveClass};
    use we_core::event::GapReported;
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;
    use we_links::hazards::HazardFright;
    use we_links::{Link, LinkId, LinkRegistry, LinkWorld, Point};
    use we_mind::events::MindEvent;
    use we_sim::SimEvent;

    fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
        let mut s: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        s.persons = persons;
        Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new()).unwrap()
    }

    fn people(e: &Engine<MemStore>) -> Vec<PersonId> {
        e.st.people
            .iter()
            .filter(|(_, p)| p.core.alive && p.body.is_some())
            .map(|(p, _)| p)
            .collect()
    }

    /// Brings the cast to `place` and describes a daily scene of 5 moments there.
    fn daily(
        e: &mut Engine<MemStore>,
        place: PlaceId,
        cast: &[(PersonId, CastTier)],
        step_s: i64,
    ) -> SceneSpec {
        for (p, _) in cast {
            assert!(crate::engine::put(&mut e.st, ActorId::Person(*p), place));
        }
        SceneSpec {
            key: SceneKey::new("t.daily").unwrap(),
            kind: SceneKind::Daily,
            place,
            start: e.st.now,
            step: Span::seconds(step_s),
            cast: cast
                .iter()
                .map(|(p, tier)| CastRole {
                    actor: ActorId::Person(*p),
                    tier: *tier,
                    side: None,
                    group: None,
                    at_m: None,
                    face_deg: None,
                })
                .collect(),
            ends: Vec::new(),
            max_moments: 5,
            beats: Vec::new(),
        }
    }

    /// spec-mind-perc:F4: a person enters a scene in the fear state of the fear a hazard left in
    /// their mind, so the scene and the daily view tell the same; who has none comes in steady.
    #[test]
    fn a_person_enters_a_scene_with_the_stored_fear() {
        let mut e = bare(73, 4);
        let who = people(&e);
        let (scared, calm) = (who[0], who[1]);
        let site = e.st.people.get(scared).unwrap().core.site;
        let place = e.graphs[&site].home_of[&scared];
        let now = e.st.now.minute().0;
        let mind = &mut e.st.people.get_mut(scared).unwrap().mind;
        we_mind::effects::raise_fear(mind, scared, now, 90.0, &e.or.mind);
        let c = e.attach(scared, ControlMode::External).unwrap();
        let cast = [(scared, CastTier::Lead), (calm, CastTier::Second)];
        let spec = daily(&mut e, place, &cast, 60);
        let id = e.open_scene(spec).unwrap();
        let fear = |p: PersonId| e.scenes[&id].scene.actors[&ActorId::Person(p)].fear;
        assert_eq!((fear(scared), fear(calm)), (FearState::Panic, FearState::Steady));
        assert_eq!(e.observe(c).unwrap().me.fear, FearState::Panic);
    }

    /// spec-mind-perc:F4: a scene that starts in an hour takes the fear of its start, for the cast
    /// and for who is admitted before it: a panic of now has calmed by then, and a scene never lowers
    /// a fear state.
    #[test]
    fn a_scene_that_starts_later_takes_the_fear_of_its_start() {
        let mut e = bare(73, 4);
        let who = people(&e);
        let (cast, admitted) = (who[0], who[1]);
        let site = e.st.people.get(cast).unwrap().core.site;
        let place = e.graphs[&site].home_of[&cast];
        let now = e.st.now;
        for p in [cast, admitted] {
            let mind = &mut e.st.people.get_mut(p).unwrap().mind;
            we_mind::effects::raise_fear(mind, p, now.minute().0, 90.0, &e.or.mind);
            let felt = we_links::population::felt_fear(e.st.people.get(p).unwrap(), &e.or, now);
            assert_eq!(felt, FearState::Panic);
        }
        let mut spec = daily(&mut e, place, &[(cast, CastTier::Lead)], 60);
        spec.start = now.saturating_add(Span::hours(1));
        let id = e.open_scene(spec).unwrap();
        // Who is admitted brings the state of the body and the job too, as the cast does.
        let x = e.st.people.get_mut(admitted).unwrap();
        x.core.occupation = Some("cook".to_string());
        x.body.as_mut().unwrap().pain = 50.0;
        e.admit(id, admitted).unwrap();
        for p in [cast, admitted] {
            let fear = e.scenes[&id].scene.actors[&ActorId::Person(p)].fear;
            assert_eq!(fear, FearState::Steady, "{p:?}");
        }
        let a = &e.scenes[&id].scene.actors[&ActorId::Person(admitted)];
        assert_eq!((a.pain, a.job.as_deref()), (0.5, Some("cook")));
        assert!(a.needs.is_some());
    }

    /// Review pass 4: who is admitted with an old grave wound and no stored fear is not frightened by
    /// it as by a new one.
    #[test]
    fn an_admitted_person_does_not_fear_old_wounds() {
        use we_contracts::keys::WoundId;
        use we_contracts::scales::WoundKind;
        use we_core::scale::BodyPart;
        let mut e = bare(73, 4);
        let who = people(&e);
        let (cast, admitted) = (who[0], who[1]);
        let site = e.st.people.get(cast).unwrap().core.site;
        let place = e.graphs[&site].home_of[&cast];
        let now = e.st.now;
        let spec = daily(&mut e, place, &[(cast, CastTier::Lead)], 60);
        let id = e.open_scene(spec).unwrap();
        let wound = we_body::types::Wound::new(WoundId(1), BodyPart::LeftLeg, WoundKind::Crush, 4, 0.0, now);
        e.st.people.get_mut(admitted).unwrap().body.as_mut().unwrap().wounds = vec![wound];
        e.admit(id, admitted).unwrap();
        let a = ActorId::Person(admitted);
        let s = &mut e.scenes.get_mut(&id).unwrap().scene;
        assert_eq!(s.actors[&a].sheet.wounds.len(), 1);
        assert_eq!(s.body.seen.get(&a), Some(&1), "the old wound is known");
        let ev = we_links::body::fear_step(s);
        assert!(ev.iter().all(|x| x.actor != Some(a)), "{ev:?}");
        assert_eq!(s.actors[&a].fear, FearState::Steady);
    }

    /// Review pass 4: a skill sheet the mind refuses is told with the person and the reason, for the
    /// cast and for who is admitted: the scene is refused to them, they do not play as unskilled ones.
    #[test]
    fn a_refused_skill_sheet_is_told_for_the_cast_and_the_admitted() {
        use we_core::scale::SkillId;
        let mut e = bare(64, 5);
        let p = people(&e);
        let (cast, admitted) = (p[0], p[1]);
        let place = e.st.whereabouts.place_of(ActorId::Person(cast)).unwrap();
        let odd = SkillId(40);
        for who in [cast, admitted] {
            e.st.people.get_mut(who).unwrap().mind.learned.insert(odd, 5);
        }
        let refused = |r: Result<(), SceneError>, who: PersonId| {
            let why = we_mind::MindError::UnknownSkill(odd);
            let want = we_links::population::ActorError::Skills(who, why);
            assert!(matches!(&r, Err(SceneError::Actor(got)) if *got == want), "{who:?}: {r:?}");
        };
        let spec = daily(&mut e, place, &[(cast, CastTier::Lead)], 60);
        refused(e.open_scene(spec).map(|_| ()), cast);
        e.st.people.get_mut(cast).unwrap().mind.learned.remove(&odd);
        let spec = daily(&mut e, place, &[(cast, CastTier::Lead)], 60);
        let id = e.open_scene(spec).unwrap();
        refused(e.admit(id, admitted), admitted);
    }

    /// Review pass 4 (w3 3.12.1): a controlled holder who picks flee in a fight is told that he stood.
    #[test]
    fn a_holder_who_flees_is_told_that_the_move_failed() {
        let mut told = 0;
        for seed in 64..70 {
            let mut e = bare(seed, 4);
            e.cfg.scene.can_max = 64;
            let p = people(&e);
            let me = ActorId::Person(p[0]);
            let place = e.st.whereabouts.place_of(me).unwrap();
            let c = e.attach(p[0], ControlMode::External).unwrap();
            let cast = [(p[0], CastTier::Lead), (p[1], CastTier::Lead)];
            let mut spec = daily(&mut e, place, &cast, 3);
            spec.kind = SceneKind::Fight;
            for (role, side) in spec.cast.iter_mut().zip([1, 2]) {
                role.side = Some(we_contracts::keys::SideId(side));
            }
            let id = e.open_scene(spec).unwrap();
            assert_eq!(e.run_until_decision(Span::minutes(1)).unwrap().stopped, StopReason::NeedDecision);
            e.scenes.get_mut(&id).unwrap().scene.society.holding.insert(me, true);
            let menu = e.observe(c).unwrap().menu;
            let flee = menu.iter().find(|x| x.verb.as_str() == "flee").expect("flee is offered").id;
            assert!(e.submit(c, Intent::pick(flee)).unwrap().is_empty());
            assert_eq!(e.run_until_decision(Span::minutes(1)).unwrap().stopped, StopReason::NeedDecision);
            let s = &e.scenes[&id].scene;
            // The fight can frighten him into a panic, which breaks the hold.
            if s.fight.as_ref().unwrap().has_status(me, we_contracts::scales::FightStatus::Panic) {
                continue;
            }
            assert!(s.actors[&me].pos.is_some(), "seed {seed}: he stands");
            let results = e.observe(c).unwrap().results;
            assert!(results.iter().any(|r| r.verb.as_str() == "flee" && r.feel == Feel::Stopped), "seed {seed}: {results:?}");
            let evs = e.god().events_of::<WorldEvent>().unwrap();
            let failed = evs.iter().any(|w| matches!(w, WorldEvent::MoveFailed { actor, cause, .. } if *actor == me && cause == "holds_ground"));
            assert!(failed, "seed {seed}: no MoveFailed");
            told += 1;
        }
        assert!(told > 0, "somebody holds without a panic");
    }

    /// A deadly hazard of the current moment threatened `who`, as `harm_step` notes it.
    fn threaten(e: &mut Engine<MemStore>, id: SceneId, who: PersonId) {
        let s = &mut e.scenes.get_mut(&id).unwrap().scene;
        let minute = s.minute;
        s.hazards.frights.push(HazardFright {
            person: who,
            minute,
            fear: 100.0,
            panic: false,
        });
    }

    fn fear_of(e: &Engine<MemStore>, who: PersonId, minute: i64) -> f64 {
        let p = e.st.people.get(who).unwrap();
        p.mind.fear.at(minute, &e.or.mind.morale)
    }

    fn busy_until(e: &Engine<MemStore>, who: PersonId) -> i64 {
        e.st.people.get(who).unwrap().plan.busy_until
    }

    /// Minutes at which `who` fled.
    fn flights(e: &Engine<MemStore>, who: PersonId) -> Vec<i64> {
        let evs = e.god().events_of::<SimEvent>().unwrap();
        evs.iter()
            .filter_map(|ev| match ev {
                SimEvent::Action { actor, verb, done: true, start, .. }
                    if *actor == ActorId::Person(who) && verb.as_str() == we_sim::action::FLEE =>
                {
                    Some(start.minute().0)
                }
                _ => None,
            })
            .collect()
    }

    /// Logged rises of the stored fear of `who`.
    fn fear_rows(e: &Engine<MemStore>, who: PersonId) -> usize {
        let evs = e.god().events_of::<SimEvent>().unwrap();
        evs.iter()
            .filter(|ev| matches!(ev, SimEvent::Mind(MindEvent::FearChanged(f)) if f.pid == who))
            .count()
    }

    /// spec-mind-perc:F4: a person cast in the middle of a long action leaves the scene in panic.
    /// The action does not go on until its end: the next turn is at the end of the scene, and it is
    /// the flight home. Who was not threatened goes on with the old action.
    #[test]
    fn a_panic_of_a_scene_breaks_off_the_plan_and_the_person_flees() {
        let mut e = bare(62, 5);
        let p = people(&e);
        let site = e.st.people.get(p[0]).unwrap().core.site;
        let (street, home) = (e.graphs[&site].street, e.graphs[&site].home_of[&p[0]]);
        assert_eq!(e.st.people.get(p[0]).unwrap().ext.home, Some(home));
        let m = e.st.now.minute().0;
        for q in [p[0], p[1]] {
            e.busy(q, 480);
        }
        let spec = daily(&mut e, street, &[(p[0], CastTier::Lead), (p[1], CastTier::Lead)], 6);
        let id = e.open_scene(spec).unwrap();
        threaten(&mut e, id, p[0]);
        e.advance(Span::minutes(2)).unwrap();
        assert!(!e.open_scenes().contains(&id), "5 moments of 6 s are over");
        assert_eq!(flights(&e, p[0]), vec![m], "flees at the minute the scene ended");
        assert_eq!(e.st.whereabouts.place_of(ActorId::Person(p[0])), Some(home));
        assert_eq!(fear_rows(&e, p[0]), 1, "the rise of the fear is logged once");
        assert_eq!(flights(&e, p[1]), Vec::<i64>::new());
        assert_eq!(busy_until(&e, p[1]), m + 480, "a calm person goes on");
        assert_eq!(fear_rows(&e, p[1]), 0);
    }

    /// Gives `who` a job whose shift is on all day, every day: they leave a scene by schedule.
    fn on_shift(e: &mut Engine<MemStore>, who: PersonId) {
        let lt = e.st.clock_of(who).local(e.st.now);
        let job: we_mind::person::work::Job = serde_json::from_value(serde_json::json!({
            "person": who,
            "occupation": "clerk",
            "hirer": serde_json::to_value(we_contracts::effect::Party::World).unwrap(),
            "shift": {"start": 0, "end": lt.day_minutes - 1},
            "workdays": 127,
            "wage": 0,
            "period_days": 7,
            "paid_to": 0,
            "state": "employed"
        }))
        .unwrap();
        e.st.people.get_mut(who).unwrap().econ.job = Some(job);
    }

    /// Stores a fear of 90 that no hazard of a scene raised, as the daily pass does.
    fn panic_outside_the_scene(e: &mut Engine<MemStore>, who: PersonId) {
        let now = e.st.now.minute().0;
        let mind = &mut e.st.people.get_mut(who).unwrap().mind;
        we_mind::effects::raise_fear(mind, who, now, 90.0, &e.or.mind);
    }

    /// spec-mind-perc:F4: the household fires of the daily pass frighten a person a scene holds, but
    /// cannot interrupt them. The scene's own hazards raised nothing, and still the old action is
    /// broken off when the scene ends: the person gets out of the burnt house at that minute.
    #[test]
    fn a_household_fire_breaks_off_the_plan_when_the_scene_ends() {
        let mut e = bare(62, 5);
        let site = e.info.home_site;
        let now = e.st.now;
        let day = e.st.sites.get(site).unwrap().clock(e.st.epoch).local(now).day;
        // The same fires on a copy of the world: the scene is that of a person who survives them.
        let mut burnt = e.st.clone();
        we_sim::wide::house_fires(&mut burnt, &e.or, site, day, now, 1.0);
        let who = people(&e)
            .into_iter()
            .find(|p| burnt.people.get(*p).unwrap().core.alive)
            .expect("a survivor");
        let home = e.graphs[&site].home_of[&who];
        let m = now.minute().0;
        e.busy(who, 480);
        let spec = daily(&mut e, home, &[(who, CastTier::Lead)], 6);
        let id = e.open_scene(spec).unwrap();
        let ev = we_sim::wide::house_fires(&mut e.st, &e.or, site, day, now, 1.0);
        e.log_sim(ev);
        assert!(e.st.people.get(who).unwrap().ext.displaced.is_some());
        // Whatever the fear save gave: the person panics.
        panic_outside_the_scene(&mut e, who);
        we_sim::hazards::break_off(&mut e.st, &e.or, now, &[who]);
        assert_eq!(busy_until(&e, who), m + 480, "the scene holds the person");
        assert!(e.scenes[&id].scene.hazards.frights.is_empty(), "no hazard of the scene");
        let out = we_sim::action::flee_target(&e.st, &e.or, who, now);
        assert!(out.is_some_and(|p| p != home), "out of the burnt house");
        e.advance(Span::minutes(2)).unwrap();
        assert!(!e.open_scenes().contains(&id), "at most 5 moments of 6 s");
        assert_eq!(flights(&e, who), vec![m], "flees at the minute the scene ended");
    }

    /// spec-mind-perc:F4: the same for who leaves a scene that goes on. Who stays is still held.
    #[test]
    fn a_fear_from_outside_the_scene_breaks_off_the_plan_of_who_leaves() {
        let mut e = bare(61, 4);
        let p = people(&e);
        let (stays, leaves) = (p[0], p[1]);
        let site = e.st.people.get(stays).unwrap().core.site;
        let place = e.graphs[&site].home_of[&stays];
        let m = e.st.now.minute().0;
        on_shift(&mut e, leaves);
        for q in [stays, leaves] {
            e.busy(q, 480);
        }
        let cast = [(stays, CastTier::Lead), (leaves, CastTier::Second)];
        let spec = daily(&mut e, place, &cast, 60);
        let id = e.open_scene(spec).unwrap();
        for q in [stays, leaves] {
            panic_outside_the_scene(&mut e, q);
        }
        // Moment 0: the shift calls one of them away.
        e.settle().unwrap();
        let left: Vec<ActorId> = e.scenes[&id].scene.actors.keys().copied().collect();
        assert_eq!(left, vec![ActorId::Person(stays)]);
        assert_eq!(busy_until(&e, leaves), m, "the old action is broken off");
        assert_eq!(busy_until(&e, stays), m + 480, "still in the scene");
        e.advance(Span::minutes(1)).unwrap();
        assert_eq!(flights(&e, leaves), vec![m]);
        assert_eq!(flights(&e, stays), Vec::<i64>::new());
    }

    /// spec-mind-perc:F4: who walks out of the scene after the hazard takes the fear along at once,
    /// by choice or by schedule, while the scene goes on for the others.
    #[test]
    fn who_leaves_the_scene_takes_the_fear_along() {
        let mut e = bare(61, 4);
        let p = people(&e);
        let (stays, scheduled, chooses) = (p[0], p[1], p[2]);
        let site = e.st.people.get(stays).unwrap().core.site;
        let place = e.graphs[&site].home_of[&stays];
        let now = e.st.now;
        let m = now.minute().0;
        on_shift(&mut e, scheduled);
        e.busy(scheduled, 480);
        let c = e.attach(chooses, ControlMode::External).unwrap();
        let cast = [
            (stays, CastTier::Lead),
            (scheduled, CastTier::Second),
            (chooses, CastTier::Second),
        ];
        let spec = daily(&mut e, place, &cast, 60);
        let id = e.open_scene(spec).unwrap();
        // The scene perceives moment 0 and waits for the controller; the clock stands still.
        let r = e.run_until_decision(Span::minutes(1)).unwrap();
        assert_eq!((r.stopped, e.st.now), (StopReason::NeedDecision, now));
        for q in [stays, scheduled, chooses] {
            threaten(&mut e, id, q);
        }
        let leave = e
            .observe(c)
            .unwrap()
            .menu
            .iter()
            .find(|x| x.class == MoveClass::Leave && x.target.is_some())
            .expect("an exit")
            .id;
        let issues = e.submit(c, Intent::pick(leave)).unwrap();
        assert!(issues.is_empty(), "the choice is taken: {issues:?}");
        let run = e.scenes.get(&id).expect("the scene goes on for who stays");
        let left: Vec<ActorId> = run.scene.actors.keys().copied().collect();
        assert_eq!(left, vec![ActorId::Person(stays)]);
        assert_eq!(fear_of(&e, scheduled, m), 100.0, "left by schedule");
        assert_eq!(fear_of(&e, chooses, m), 100.0, "left by choice");
        assert_eq!(fear_of(&e, stays, m), 0.0, "still in the scene: stored at its end");
        assert_eq!(busy_until(&e, scheduled), m, "the old action is broken off");
        e.detach(c).unwrap();
        e.advance(Span::minutes(1)).unwrap();
        assert_eq!(flights(&e, scheduled), vec![m]);
        assert_eq!((fear_rows(&e, scheduled), fear_rows(&e, chooses)), (1, 1));
    }

    /// Mild days without any storm: the daily hazard pass brings no event of its own.
    struct CalmDays;

    impl we_sim::oracles::WeatherOracle for CalmDays {
        fn at(&self, _: f64, _: f64, _: Instant) -> Option<we_sim::WeatherSample> {
            None
        }
        fn hazard_hours(
            &self,
            _: f64,
            _: f64,
            _: Instant,
            hours: u32,
        ) -> Option<Vec<we_hazards::local::HazardHour>> {
            let hour = we_hazards::local::HazardHour::calm(15.0, 60.0);
            Some(vec![hour; hours as usize])
        }
        fn month_climate(
            &self,
            _: f64,
            _: f64,
            _: Instant,
        ) -> Option<we_hazards::local::MonthClimate> {
            Some(we_hazards::local::MonthClimate::default())
        }
    }

    /// w2 3.6: a wave strikes the scene, one person leaves, and local midnight comes while the scene
    /// is still open. The daily pass settles the wave for who was elsewhere, not a second time for
    /// who left: their fright is not raised again hours later.
    #[test]
    fn who_left_the_scene_is_not_struck_again_at_midnight() {
        use we_hazards::local::{HazardEvent, HazardKind, Site};
        let mut e = bare(61, 4);
        let p = people(&e);
        let (stays, leaves, elsewhere) = (p[0], p[1], p[2]);
        let site = e.st.people.get(stays).unwrap().core.site;
        let place = e.graphs[&site].home_of[&stays];
        let (now, epoch) = (e.st.now, e.st.epoch);
        let ss = e.st.sites.get_mut(site).unwrap();
        ss.hazard_site = Some(Site::flat(we_planet::Biome::Grassland));
        let today = ss.clock(epoch).local(now).day;
        let midnight = ss.clock(epoch).day_start(we_core::time::LocalDay(today.0 + 1));
        let start = ss.ledger_minute(epoch, now);
        let wave = "tsunami.test";
        ss.hazards.events.push(HazardEvent {
            id: wave.to_string(),
            day: today.0,
            minute: start - today.0 * i64::from(ss.day_min),
            dur_min: 30,
            near: true,
            start,
            // Hardly deadly: a threat to everybody that all of them survive and soon forget.
            data: HazardKind::Tsunami {
                wave_m: 0.1,
                death: 0.0001,
                mw: 7.0,
            },
        });
        let cast = [(stays, CastTier::Lead), (leaves, CastTier::Second)];
        let spec = daily(&mut e, place, &cast, 60);
        let id = e.open_scene(spec).unwrap();
        let mut run = e.scenes.remove(&id).unwrap();
        we_links::hazards::harm_step(&mut run.scene);
        assert_eq!(run.scene.hazards.applied[wave].len(), 2, "struck in the scene");
        e.leave_scene(&mut run.scene, ActorId::Person(leaves), None, now);
        e.scenes.insert(id, run);
        assert_eq!(
            e.st.sites.get(site).unwrap().hazards.applied[wave],
            BTreeSet::from([leaves]),
            "who stays is recorded at the end"
        );
        assert!(fear_of(&e, leaves, now.minute().0) > 0.0, "took the fear along");
        assert_eq!(fear_of(&e, leaves, midnight.minute().0), 0.0, "calm by midnight");

        e.or.weather = Some(std::sync::Arc::new(CalmDays));
        let evs = we_sim::hazards::local_day(&mut e.st, &e.or, site, today, midnight);
        let scared: Vec<PersonId> = evs
            .iter()
            .filter_map(|ev| match ev {
                SimEvent::Mind(MindEvent::FearChanged(f)) => Some(f.pid),
                _ => None,
            })
            .collect();
        assert!(scared.contains(&elsewhere), "the pass settles the wave: {evs:?}");
        assert!(!scared.contains(&leaves), "settled in the scene already");
        assert!(!scared.contains(&stays), "still held by the scene");
    }

    /// A link that notes a gap in every moment, and fails the scene at one point if asked to.
    struct Notes {
        fails: Option<Point>,
    }

    impl Link for Notes {
        fn id(&self) -> LinkId {
            LinkId::Perception
        }
        fn scene_start(&self, s: &mut Scene, _w: &mut LinkWorld<'_>) -> Result<(), String> {
            if self.fails == Some(Point::SceneStart) {
                s.gap(self.id(), "test.start", "door");
                return Err("no start".into());
            }
            Ok(())
        }
        fn resolve(
            &self,
            s: &mut Scene,
            _m: &Moves,
        ) -> Result<Vec<we_links::SceneEvent>, String> {
            s.gap(self.id(), "test.resolve", "door");
            Ok(Vec::new())
        }
        fn scene_end(
            &self,
            _s: &mut Scene,
            _w: &mut LinkWorld<'_>,
            _l: Option<&SceneLog>,
        ) -> Result<(), String> {
            if self.fails == Some(Point::SceneEnd) {
                return Err("no end".into());
            }
            Ok(())
        }
    }

    /// A world whose scenes run on the link `Notes` alone, and a two-person scene for it.
    fn noting(fails: Option<Point>) -> (Engine<MemStore>, SceneSpec) {
        let mut e = bare(61, 4);
        let reg = LinkRegistry::build(vec![Box::new(Notes { fails })]).unwrap();
        e.set_links(Box::leak(Box::new(reg)));
        let p = people(&e);
        let place = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
        let spec = daily(&mut e, place, &[(p[0], CastTier::Lead), (p[1], CastTier::Lead)], 60);
        (e, spec)
    }

    /// The gaps of the link `Notes` in the event log: code and subject (it leads with the link).
    fn link_gaps(e: &Engine<MemStore>) -> Vec<(String, String)> {
        e.god()
            .events_of::<GapReported>()
            .unwrap()
            .into_iter()
            .filter(|g| g.code.starts_with("test.") || g.code == "scene_end")
            .map(|g| (g.code, g.subject.unwrap()))
            .collect()
    }

    fn gap_row(code: &str, subject: &str) -> (String, String) {
        (code.to_string(), subject.to_string())
    }

    #[test]
    fn a_gap_of_a_moment_is_logged_while_the_scene_is_open() {
        let (mut e, spec) = noting(None);
        let id = e.open_scene(spec).unwrap();
        e.advance(Span::minutes(1)).unwrap();
        assert!(e.open_scenes().contains(&id));
        assert_eq!(link_gaps(&e), vec![gap_row("test.resolve", "Perception: door")]);
    }

    /// The cursor over the gaps of the links is not saved: a restored run goes through all of them
    /// again, and the saved gap log of the world keeps the event log free of a second row.
    #[test]
    fn a_restored_scene_does_not_log_its_gaps_again() {
        let (mut e, spec) = noting(None);
        let id = e.open_scene(spec).unwrap();
        e.advance(Span::minutes(1)).unwrap();
        let run = e.scenes.remove(&id).expect("the scene is open");
        let rows = run.scene.diag.len();
        assert!(rows > 0 && run.diag_logged == rows, "all handed over");
        let bytes = canon::to_canon_bytes(&run).unwrap();
        let back: SceneRun = canon::from_json_bytes(&bytes).unwrap();
        assert_eq!((back.diag_logged, back.scene.diag.len()), (0, rows));
        e.scenes.insert(id, back);
        e.advance(Span::minutes(1)).unwrap();
        assert_eq!(link_gaps(&e), vec![gap_row("test.resolve", "Perception: door")]);
    }

    /// The deaths in the event log: who and of what.
    fn deaths(e: &Engine<MemStore>) -> Vec<(PersonId, String)> {
        let evs = e.god().events_of::<SimEvent>().unwrap();
        evs.into_iter()
            .filter_map(|ev| match ev {
                SimEvent::PersonDied { who, cause, .. } => Some((who, cause)),
                _ => None,
            })
            .collect()
    }

    /// Who died in a scene without a known cause, by the gap log.
    fn unexplained(e: &Engine<MemStore>) -> Vec<String> {
        e.god()
            .events_of::<GapReported>()
            .unwrap()
            .into_iter()
            .filter(|g| g.code == "world.scene.death_cause")
            .map(|g| g.subject.unwrap())
            .collect()
    }

    /// A wave that kills everybody in the scene strikes in its next moment.
    fn deadly_wave(e: &mut Engine<MemStore>, id: SceneId) {
        use we_hazards::local::{HazardEvent, HazardKind};
        let s = &mut e.scenes.get_mut(&id).unwrap().scene;
        let start = we_links::hazards::window(s).0;
        s.hazards.ledger.as_mut().unwrap().events.push(HazardEvent {
            id: "tsunami.test".to_string(),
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

    /// w2 2.4: a wave that kills the cast of an open scene is the cause of their deaths in the event
    /// log, by the name the daily hazard pass gives it.
    #[test]
    fn a_hazard_death_in_a_scene_keeps_its_cause() {
        use we_hazards::local::{DeathCause, Site};
        let mut e = bare(62, 5);
        let p = people(&e);
        let site = e.st.people.get(p[0]).unwrap().core.site;
        let place = e.graphs[&site].home_of[&p[0]];
        e.st.sites.get_mut(site).unwrap().hazard_site =
            Some(Site::flat(we_planet::Biome::Grassland));
        let cast = [(p[0], CastTier::Lead), (p[1], CastTier::Lead)];
        let spec = daily(&mut e, place, &cast, 60);
        let id = e.open_scene(spec).unwrap();
        deadly_wave(&mut e, id);
        e.settle().unwrap();
        e.commit(false, false).unwrap();
        let by_day = we_sim::hazards::death_code(DeathCause::SweptByWave);
        let mut want = vec![(p[0], by_day.clone()), (p[1], by_day)];
        want.sort();
        let mut got = deaths(&e);
        got.sort();
        assert_eq!(got, want);
        assert_eq!(unexplained(&e), Vec::<String>::new());
    }

    /// w3 3.14: who is killed in the moment they chose to leave does not walk out: they left the
    /// scene once, by dying, and the body is where they were killed.
    #[test]
    fn who_dies_in_the_moment_of_leaving_stays_there() {
        use we_hazards::local::Site;
        let mut e = bare(61, 4);
        let p = people(&e);
        let (other, chooses) = (p[0], p[1]);
        let site = e.st.people.get(other).unwrap().core.site;
        let place = e.graphs[&site].home_of[&other];
        e.st.sites.get_mut(site).unwrap().hazard_site =
            Some(Site::flat(we_planet::Biome::Grassland));
        let c = e.attach(chooses, ControlMode::External).unwrap();
        let cast = [(other, CastTier::Lead), (chooses, CastTier::Second)];
        let spec = daily(&mut e, place, &cast, 60);
        let id = e.open_scene(spec).unwrap();
        let r = e.run_until_decision(Span::minutes(1)).unwrap();
        assert_eq!(r.stopped, StopReason::NeedDecision);
        deadly_wave(&mut e, id);
        let leave = e
            .observe(c)
            .unwrap()
            .menu
            .iter()
            .find(|x| x.class == MoveClass::Leave && x.target.is_some())
            .expect("an exit")
            .id;
        let issues = e.submit(c, Intent::pick(leave)).unwrap();
        assert!(issues.is_empty(), "the choice is taken: {issues:?}");
        assert!(!e.st.people.get(chooses).unwrap().core.alive, "killed by the wave");
        let me = ActorId::Person(chooses);
        let left: Vec<(Option<PlaceId>, LeftReason)> = e
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::ActorLeft { actor, to, reason, .. } if actor == me => {
                    Some((to, reason))
                }
                _ => None,
            })
            .collect();
        assert_eq!(left, vec![(None, LeftReason::Died)]);
        assert_eq!(e.st.whereabouts.place_of(me), Some(place));
    }

    /// Who is choked to death in a fight died of that, though the body in the world had no such
    /// injury: the fight link gives the cause.
    #[test]
    fn a_death_in_a_fight_keeps_the_cause_of_the_fight() {
        use we_contracts::fight::{Grab, SheetCondition};
        use we_contracts::keys::{ConditionKey, SideId};
        use we_contracts::scales::GrabWhat;
        use we_fight::{kernel::CHOKE_DEATH_S, ops::cond, MoveKind};
        let mut e = bare(64, 4);
        let p = people(&e);
        let (holder, held) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
        let place = e.st.whereabouts.place_of(holder).unwrap();
        let c = e.attach(p[0], ControlMode::External).unwrap();
        // One moment is longer than the choke needs to kill.
        let step_s = CHOKE_DEATH_S as i64 + 60;
        let cast = [(p[0], CastTier::Lead), (p[1], CastTier::Lead)];
        let mut spec = daily(&mut e, place, &cast, step_s);
        spec.kind = SceneKind::Fight;
        for (role, side) in spec.cast.iter_mut().zip([1, 2]) {
            role.side = Some(SideId(side));
        }
        let id = e.open_scene(spec).unwrap();
        // The held one lies fainted in the arms of the other, half a metre from him.
        let s = &mut e.scenes.get_mut(&id).unwrap().scene;
        let mid = s.side_m / 2.0;
        for (a, x) in [(holder, mid), (held, mid + 0.5)] {
            s.actors.get_mut(&a).unwrap().pos = Some(we_core::geo::Xy { x, y: mid });
        }
        let sheet = &mut s.actors.get_mut(&held).unwrap().sheet;
        for k in [cond::GRABBED, cond::PRONE, cond::FAINTED] {
            let on = SheetCondition { level: 1, until_s: None };
            sheet.conditions.insert(ConditionKey::new(k).unwrap(), on);
        }
        let grab = Grab { target: held, what: GrabWhat::Body, item: None };
        s.fight.as_mut().unwrap().grabbed.insert(holder, grab);
        e.sessions.get_mut(&c).unwrap().pending = Some(crate::control::Pending {
            kind: MenuKind::Fight {
                key: MoveKind::Keep.move_key().as_str().to_string(),
                target: Some(held),
            },
            say: None,
            to: None,
        });
        e.settle().unwrap();
        e.commit(false, false).unwrap();
        assert_eq!(deaths(&e), vec![(p[1], "asphyxia".to_string())]);
        assert_eq!(unexplained(&e), Vec::<String>::new());
    }

    /// A death that neither a link nor the body explains is logged as unknown, with a gap.
    #[test]
    fn a_scene_death_without_a_cause_is_a_gap() {
        let (mut e, spec) = noting(None);
        let id = e.open_scene(spec).unwrap();
        let who = people(&e)[0];
        let s = &mut e.scenes.get_mut(&id).unwrap().scene;
        s.actors.get_mut(&ActorId::Person(who)).unwrap().alive = false;
        e.settle().unwrap();
        e.commit(false, false).unwrap();
        assert_eq!(deaths(&e), vec![(who, DEATH_CAUSE_UNKNOWN.to_string())]);
        assert_eq!(unexplained(&e), vec![format!("{who:?}")]);
    }

    #[test]
    fn a_gap_of_the_scene_end_is_logged() {
        let (mut e, spec) = noting(Some(Point::SceneEnd));
        let id = e.open_scene(spec).unwrap();
        e.advance(Span::minutes(10)).unwrap();
        assert!(!e.open_scenes().contains(&id));
        let want = vec![
            gap_row("test.resolve", "Perception: door"),
            gap_row("scene_end", "Perception: no end"),
        ];
        assert_eq!(link_gaps(&e), want);
    }

    #[test]
    fn a_gap_of_a_scene_that_did_not_start_is_logged() {
        let (mut e, spec) = noting(Some(Point::SceneStart));
        assert!(matches!(e.open_scene(spec), Err(SceneError::Link(_))));
        e.advance(Span::minutes(1)).unwrap();
        assert!(e.open_scenes().is_empty());
        assert_eq!(link_gaps(&e), vec![gap_row("test.start", "Perception: door")]);
    }
}

/// How a person enters a scene: his body, sleep, wounds, captivity and skills, and what of a long act
/// is saved with it.
#[cfg(test)]
mod entry_tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::control::ControlMode;
    use crate::engine::StopReason;
    use we_contracts::control::{Choice, EntityRef, Frame, Intent};
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::keys::{ClassId, ControllerId};
    use we_contracts::scales::Role;
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;
    use we_core::scale::SkillId;
    use we_links::population::ActorError;

    /// A bare world of five and its living people; everybody is at the place of the first.
    fn world() -> (Engine<MemStore>, Vec<PersonId>) {
        world_of(61, 5)
    }

    fn world_of(seed: u64, persons: u32) -> (Engine<MemStore>, Vec<PersonId>) {
        let mut s: GenesisSpec = serde_json::from_str("{}").unwrap();
        s.persons = persons;
        let mut e =
            Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new()).unwrap();
        let p: Vec<PersonId> = e
            .st
            .people
            .iter()
            .filter(|(_, x)| x.core.alive && x.body.is_some())
            .map(|(p, _)| p)
            .collect();
        let place = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
        for x in &p {
            crate::engine::put(&mut e.st, ActorId::Person(*x), place);
        }
        (e, p)
    }

    fn open(e: &mut Engine<MemStore>, cast: &[PersonId]) -> Result<SceneId, SceneError> {
        let place = e.st.whereabouts.place_of(ActorId::Person(cast[0])).unwrap();
        e.open_scene(SceneSpec {
            key: SceneKey::new("t.load").unwrap(),
            kind: SceneKind::Daily,
            place,
            start: e.st.now,
            step: Span::seconds(60),
            cast: cast
                .iter()
                .map(|p| CastRole {
                    actor: ActorId::Person(*p),
                    tier: CastTier::Lead,
                    side: None,
                    group: None,
                    at_m: None,
                    face_deg: None,
                })
                .collect(),
            ends: Vec::new(),
            max_moments: 20,
            beats: Vec::new(),
        })
    }

    /// Asleep, in pain `pain` (0..100), short of water, with an occupation.
    fn sleeper(e: &mut Engine<MemStore>, who: PersonId, pain: f64) {
        let ctx = e.st.step_ctx(who, e.st.now);
        let p = e.st.people.get_mut(who).unwrap();
        p.core.occupation = Some("clerk".into());
        let b = p.body.as_mut().unwrap();
        b.fall_asleep(None, None, &ctx, &mut Vec::new());
        assert!(b.asleep());
        b.pain = pain;
        let r = &mut b.needs.reserves;
        r.water_def_ml = 0.5 * we_body::needs::LETHAL_TBW_FRAC * r.tbw0_l * 1000.0;
    }

    #[test]
    fn a_newcomer_enters_as_the_body_is_and_as_the_cast_does() {
        // Pain above and below what the thirst alone hurts.
        for pain in [60.0, 0.0] {
            let read = |admitted: bool| {
                let (mut e, p) = world();
                sleeper(&mut e, p[2], pain);
                let id = if admitted {
                    let id = open(&mut e, &p[..2]).unwrap();
                    e.admit(id, p[2]).unwrap();
                    id
                } else {
                    open(&mut e, &p[..3]).unwrap()
                };
                e.scenes[&id].scene.actors[&ActorId::Person(p[2])].clone()
            };
            let (new, cast) = (read(true), read(false));
            assert!(new.asleep, "a sleeper is admitted asleep");
            assert!(!new.able());
            assert_eq!(new.job.as_deref(), Some("clerk"));
            let needs = new.needs.as_ref().expect("the needs of the body");
            assert!(needs.thirst > 0.0);
            let noted = we_links::body::needs_pain(needs);
            assert!(noted > 0.0);
            assert_eq!(new.pain, (pain / 100.0).max(noted));
            let view = |a: &SceneActor| {
                serde_json::to_value((
                    (a.asleep, a.pain, &a.needs, &a.job, a.posture),
                    (a.alive, a.unconscious, &a.sheet, &a.langs),
                ))
                .unwrap()
            };
            assert_eq!(view(&new), view(&cast), "one loader for both ways in");
        }
    }

    /// The sleep phase and the alcohol of a sleeper come from his body, for the cast and for a
    /// newcomer alike: they decide what wakes him.
    #[test]
    fn a_sleeper_brings_his_sleep_phase_and_his_drink() {
        for slept_min in [30.0, 180.0] {
            for admitted in [false, true] {
                let (mut e, p) = world();
                sleeper(&mut e, p[2], 0.0);
                let b = e.st.people.get_mut(p[2]).unwrap().body.as_mut().unwrap();
                b.needs.sleep.since -= slept_min;
                b.intox.bac_g_l = 1.5;
                let id = if admitted {
                    let id = open(&mut e, &p[..2]).unwrap();
                    e.admit(id, p[2]).unwrap();
                    id
                } else {
                    open(&mut e, &p[..3]).unwrap()
                };
                let s = &e.scenes[&id].scene;
                let a = ActorId::Person(p[2]);
                assert_eq!(s.actors[&a].bac_g_l, 1.5, "admitted {admitted}");
                let got = s.body.asleep_min.get(&a).copied().expect("a sleep phase");
                assert!((got - slept_min).abs() < 1e-6, "admitted {admitted}: {got}");
                assert!(!s.body.asleep_min.contains_key(&ActorId::Person(p[0])), "awake: no phase");
            }
        }
    }

    /// Who falls asleep during the scene gets his phase from the body at the next body step.
    #[test]
    fn one_who_falls_asleep_in_the_scene_gets_a_sleep_phase() {
        let (mut e, p) = world();
        let id = open(&mut e, &p[..3]).unwrap();
        let a = ActorId::Person(p[2]);
        assert!(!e.scenes[&id].scene.body.asleep_min.contains_key(&a));
        let ctx = e.st.step_ctx(p[2], e.st.now);
        let b = e.st.people.get_mut(p[2]).unwrap().body.as_mut().unwrap();
        b.fall_asleep(None, None, &ctx, &mut Vec::new());
        e.run_until_decision(Span::seconds(30)).unwrap();
        let s = &e.scenes[&id].scene;
        assert_eq!(s.moment, 1);
        assert!(s.actors[&a].asleep);
        // He fell asleep at the very start of the scene.
        let got = s.body.asleep_min.get(&a).copied().expect("a sleep phase");
        assert!(got.abs() < 1e-6, "{got}");
    }

    #[test]
    fn a_newcomers_old_wounds_are_not_fresh_ones() {
        use we_links::scene::SceneEventKind::{FearPanic, FearShaken};
        let (mut e, p) = world();
        let (who, now) = (p[2], e.st.now);
        let old = we_body::types::Wound::new(
            we_core::id::WoundId(7),
            we_core::scale::BodyPart::LeftLeg,
            we_contracts::scales::WoundKind::Cut,
            4,
            0.0,
            now,
        );
        let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
        b.wounds = vec![old];
        let id = open(&mut e, &p[..2]).unwrap();
        e.admit(id, who).unwrap();
        let actor = ActorId::Person(who);
        let s = &e.scenes[&id].scene;
        assert_eq!(s.actors[&actor].sheet.wounds.len(), 1);
        assert_eq!(s.body.seen.get(&actor), Some(&1), "the fear step knows the wound");
        assert!(s.society.start_wounds[&actor].contains(&we_core::id::WoundId(7)));
        e.run_until_decision(Span::seconds(30)).unwrap();
        let s = &e.scenes[&id].scene;
        assert_eq!(s.moment, 1);
        assert_eq!(s.actors[&actor].fear, we_contracts::scales::FearState::Steady);
        assert!(!s
            .events
            .iter()
            .any(|x| x.actor == Some(actor) && matches!(x.kind, FearPanic | FearShaken)));
    }

    #[test]
    fn a_bound_captive_is_admitted_bound_and_stays_a_captive() {
        use we_contracts::scales::Posture;
        let (mut e, p) = world();
        let (captor, actor) = (ActorId::Person(p[0]), ActorId::Person(p[2]));
        let held = we_links::society::Captive {
            captor,
            state: we_links::society::CaptiveState::Bound,
            since_min: 0,
            bound: true,
            disarmed: false,
            guarded_by: None,
        };
        e.link.captives.insert(actor, held.clone());
        let b = e.st.people.get_mut(p[2]).unwrap().body.as_mut().unwrap();
        b.posture = Posture::Stand;
        let id = open(&mut e, &p[..2]).unwrap();
        e.admit(id, p[2]).unwrap();
        let x = &e.scenes[&id].scene.actors[&actor];
        assert!(x.bound);
        assert_eq!(x.posture, Posture::Sit);
        // The body tick, whose posture the scene copy takes, does not put him on his feet.
        e.run_until_decision(Span::seconds(30)).unwrap();
        let s = &e.scenes[&id].scene;
        assert_eq!(s.moment, 1);
        assert!(s.actors[&actor].bound);
        assert_eq!(s.actors[&actor].posture, Posture::Sit);
        assert_eq!(e.st.people.get(p[2]).unwrap().body.as_ref().unwrap().posture, Posture::Sit);
        // The end of the scene does not take him for one released in it.
        e.close_scene(id, "test", None).unwrap();
        assert_eq!(e.link.captives.get(&actor), Some(&held));
    }

    /// `who` fell asleep `lag` ago and his body was not stepped since. He is slept out: once awake
    /// he does not doze off again by himself.
    fn slept_out(e: &mut Engine<MemStore>, who: PersonId, lag: Span) {
        let from = e.st.now - lag;
        let ctx = e.st.step_ctx(who, from);
        let p = e.st.people.get_mut(who).unwrap();
        p.cursor = from;
        let b = p.body.as_mut().unwrap();
        (b.epoch, b.t_s) = (from, 0.0);
        b.needs.sleep = we_body::needs::SleepAnchor::awake(b.now_min(), 0.1);
        b.fall_asleep(None, None, &ctx, &mut Vec::new());
        assert!(b.asleep());
    }

    #[test]
    fn a_sleeper_woken_in_the_scene_is_awake_in_his_body() {
        type Rouse = fn(&mut Scene, ActorId, ActorId);
        let words: Rouse = |s, by, _| {
            s.perception.spoke.insert(by, Volume::Shout);
        };
        let hand: Rouse = |s, by, on| s.touch.touches.push((by, on));
        let left: Rouse = |_, _, _| {};
        for (rouse, cause) in [(words, Some("sound")), (hand, Some("forced")), (left, None)] {
            let (mut e, p) = world();
            slept_out(&mut e, p[2], Span::ZERO);
            let id = open(&mut e, &p[..3]).unwrap();
            let (by, on) = (ActorId::Person(p[0]), ActorId::Person(p[2]));
            rouse(&mut e.scenes.get_mut(&id).unwrap().scene, by, on);
            e.run_until_decision(Span::seconds(30)).unwrap();
            let s = &e.scenes[&id].scene;
            assert_eq!(s.moment, 1);
            let b = e.st.people.get(p[2]).unwrap().body.as_ref().unwrap();
            assert_eq!(b.asleep(), cause.is_none(), "{cause:?}: the body");
            assert_eq!(s.actors[&on].asleep, cause.is_none(), "{cause:?}: the scene copy");
            let woke: Vec<String> = e
                .god()
                .events_of::<WorldEvent>()
                .unwrap()
                .into_iter()
                .filter_map(|w| match w {
                    WorldEvent::BodyEvent { actor, kind, cause, .. }
                        if actor == on && kind == "woke" =>
                    {
                        cause
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(woke, cause.map(String::from).into_iter().collect::<Vec<_>>());
        }
    }

    /// The daily layer leaves a body at its last step: it is brought up to the opening once, and
    /// woken at the moment.
    #[test]
    fn a_sleeper_whose_body_lags_is_caught_up_once_and_woken_at_the_moment() {
        let (mut e, p) = world();
        let at = e.st.now;
        // Just into his second sleep cycle: as light a sleep as at its start.
        let lag = Span::minutes(92);
        slept_out(&mut e, p[2], lag);
        let id = open(&mut e, &p[..3]).unwrap();
        let body = |e: &Engine<MemStore>| e.st.people.get(p[2]).unwrap().body.clone().unwrap();
        assert_eq!(body(&e).now(), at, "the open brings him up to its instant");
        assert!(body(&e).asleep());
        let s = &mut e.scenes.get_mut(&id).unwrap().scene;
        s.perception.spoke.insert(ActorId::Person(p[0]), Volume::Shout);
        e.run_until_decision(Span::seconds(30)).unwrap();
        assert_eq!(e.scenes[&id].scene.moment, 1);
        // The lag and the moment, each lived once.
        let end = at + Span::seconds(60);
        assert_eq!(e.st.people.get(p[2]).unwrap().cursor, end);
        let b = body(&e);
        assert_eq!(b.now(), end);
        // Awake since the instant of the moment, not since the last step of his body.
        assert!(!b.asleep());
        let since = b.needs.sleep.since;
        let want = at.total_ms() as f64 / 60_000.0;
        assert!(!b.needs.sleep.asleep && (since - want).abs() < 1e-5, "{since} for {want}");
    }

    /// Outside scenes a body is stepped once a day. Who enters a scene enters as he is at that
    /// minute, cast and newcomer alike: one whose sleep is over is awake, one who went to bed an
    /// hour ago is an hour asleep, and what he drank is in his blood.
    #[test]
    fn a_body_behind_the_clock_enters_the_scene_as_it_is_now() {
        use we_contracts::effect::Effect;
        use we_contracts::scales::NeedKey;
        let entered = |lag: i64, admitted: bool, fx: &dyn Fn(PersonId) -> Vec<Effect>| {
            let (mut e, p) = world();
            let (who, at) = (p[2], e.st.now);
            let from = at - Span::minutes(lag);
            let x = e.st.people.get_mut(who).unwrap();
            x.cursor = from;
            let b = x.body.as_mut().unwrap();
            (b.epoch, b.t_s) = (from, 0.0);
            b.needs.sleep = we_body::needs::SleepAnchor::awake(b.now_min(), 0.1);
            we_sim::apply_effects(&mut e.st, &e.or, &fx(who), None, from).unwrap();
            let id = if admitted {
                let id = open(&mut e, &p[..2]).unwrap();
                e.admit(id, who).unwrap();
                id
            } else {
                open(&mut e, &p[..3]).unwrap()
            };
            assert_eq!(e.st.people.get(who).unwrap().cursor, at);
            let s = &e.scenes[&id].scene;
            let a = ActorId::Person(who);
            (s.actors[&a].clone(), s.body.asleep_min.get(&a).copied())
        };
        let sleep = |m: i32| move |who| vec![Effect::Need { who, need: NeedKey::Sleep, delta: m }];
        let drink = |who| vec![Effect::Intox { who: ActorId::Person(who), ethanol_g: 60.0 }];
        for admitted in [false, true] {
            // Asleep from 11:30 for nine hours, the scene at 21:00.
            let (x, phase) = entered(570, admitted, &sleep(540));
            assert!(!x.asleep && phase.is_none(), "admitted {admitted}: {phase:?}");
            let (x, phase) = entered(60, admitted, &sleep(480));
            let phase = phase.expect("a sleep phase");
            assert!(x.asleep && (phase - 60.0).abs() < 1e-3, "admitted {admitted}: {phase}");
            let (x, _) = entered(60, admitted, &drink);
            assert!(x.bac_g_l > 0.0, "admitted {admitted}");
        }
    }

    /// `who` was last stepped ten hours ago, awake and with a fresh wound that kills within them:
    /// alive in the books, he does not live to this minute.
    fn dying(e: &mut Engine<MemStore>, who: PersonId) {
        let from = e.st.now - Span::hours(10);
        let p = e.st.people.get_mut(who).unwrap();
        p.cursor = from;
        // He acted that day, so he is not fed as an off-screen person (w1 3.15 e).
        p.ext.onscreen = Some(from);
        let b = p.body.as_mut().unwrap();
        (b.epoch, b.t_s) = (from, 0.0);
        b.needs.sleep = we_body::needs::SleepAnchor::awake(b.now_min(), 0.1);
        // Severity 5 does not clot: 30 l in ten hours.
        b.wounds = vec![we_body::types::Wound::new(
            we_core::id::WoundId(7),
            we_core::scale::BodyPart::LeftLeg,
            we_contracts::scales::WoundKind::Cut,
            5,
            50.0,
            from,
        )];
        assert!(p.core.alive && b.vit.alive);
    }

    /// The body of a neighbour stands at its last daily step, inside his sleep: whether he is up is
    /// asked of the instant of the moment.
    #[test]
    fn a_neighbour_is_awake_by_the_clock_of_the_moment() {
        let (mut e, p) = world();
        let id = open(&mut e, &p[..2]).unwrap();
        let (site, place) = (e.scenes[&id].site, e.scenes[&id].spec.place);
        assert_eq!(e.awake_next_door(&e.scenes[&id], e.st.now), 0, "all are at the scene place");
        let next = e.graphs[&site].neighbours(place)[0].0;
        assert!(crate::engine::put(&mut e.st, ActorId::Person(p[2]), next));
        let at = e.st.now;
        let from = at - Span::hours(6);
        for (left_min, up) in [(-30.0, true), (30.0, false)] {
            let x = e.st.people.get_mut(p[2]).unwrap();
            x.cursor = from;
            let b = x.body.as_mut().unwrap();
            (b.epoch, b.t_s) = (from, 0.0);
            b.needs.sleep = we_body::needs::SleepAnchor {
                asleep: true,
                since: b.now_min() - 60.0,
                s0: 0.5,
                until: b.now_min() + 360.0 + left_min,
                q: None,
            };
            assert!(b.asleep());
            assert_eq!(e.awake_next_door(&e.scenes[&id], at) > 0, up, "{left_min} min of sleep left");
        }
    }

    #[test]
    fn one_who_dies_on_the_way_to_the_open_is_not_cast() {
        use we_core::id::EventSeq;
        let (mut e, p) = world();
        let at = e.st.now;
        dying(&mut e, p[2]);
        // The dying body is in the snapshot; the request is replayed from the log.
        e.close().unwrap();
        let got = open(&mut e, &p[..3]);
        assert!(matches!(got, Err(SceneError::Spec(_))), "{got:?}");
        assert!(e.scenes.is_empty());
        assert!(p.iter().all(|x| e.st.people.get(*x).unwrap().scene_held.is_none()));
        let core = &e.st.people.get(p[2]).unwrap().core;
        assert!(!core.alive, "his death stands");
        assert_eq!(core.dies, at);
        e.commit(false, false).unwrap();
        let deaths = e.god().deaths(EventSeq(1), EventSeq(u64::MAX)).unwrap();
        assert_eq!(deaths, vec![p[2]]);
        let print = e.fingerprint().unwrap();
        let mut again = Engine::open(e.into_store(), None).unwrap();
        assert!(!again.st.people.get(p[2]).unwrap().core.alive);
        assert_eq!(again.fingerprint().unwrap(), print);
        // The living get their scene.
        open(&mut again, &p[..2]).unwrap();
    }

    /// The automatic opener finds a wounded man at risk by his body of the last daily step. One who
    /// has bled to death since then leads no scene, and is not found again an hour later.
    #[test]
    fn no_scene_opens_for_one_who_has_bled_to_death() {
        use we_core::id::EventSeq;
        let (mut e, p) = world();
        dying(&mut e, p[2]);
        let site = e.st.people.get(p[2]).unwrap().core.site;
        e.st.sites.get_mut(site).unwrap().lod = Lod::Active;
        for _ in 0..2 {
            e.auto_scenes();
            assert!(e.scenes.is_empty());
            assert!(e.st.people.get(p[2]).unwrap().scene_held.is_none());
            e.commit(false, false).unwrap();
            let deaths = e.god().deaths(EventSeq(1), EventSeq(u64::MAX)).unwrap();
            assert_eq!(deaths, vec![p[2]], "he dies once");
        }
        let refused = e.st.gaps.seen().filter(|(c, _)| c.as_str() == "world.scene.auto").count();
        assert_eq!(refused, 1);
    }

    #[test]
    fn one_who_dies_on_the_way_in_is_not_admitted_and_nothing_changes() {
        // Without weather the step of his body also meets a gap, which must not stay either.
        for weather in [true, false] {
            let (mut e, p) = world();
            let id = open(&mut e, &p[..2]).unwrap();
            dying(&mut e, p[2]);
            if !weather {
                e.or.weather = None;
            }
            let (print, rows) = (e.fingerprint().unwrap(), e.events);
            let got = e.admit(id, p[2]);
            assert!(matches!(got, Err(SceneError::Spec(_))), "{got:?}");
            assert_eq!(e.fingerprint().unwrap(), print, "weather {weather}");
            assert_eq!(e.events, rows, "weather {weather}: nothing is logged");
        }
    }

    #[test]
    fn a_visitor_who_dies_on_the_way_in_does_not_enter() {
        let (mut e, p) = world();
        let id = open(&mut e, &p[..2]).unwrap();
        dying(&mut e, p[2]);
        let a = ActorId::Person(p[2]);
        let run = e.scenes.get_mut(&id).unwrap();
        run.scene.door_open = true;
        // He comes to the place only now; the others there are known to the scene.
        assert!(run.world_seen.remove(&a));
        e.arrivals(id);
        let run = &e.scenes[&id];
        assert!(run.world_seen.contains(&a), "he was tried");
        assert!(!run.scene.actors.contains_key(&a));
        assert!(!run.visitors.contains(&a) && !run.greet.contains(&a));
        assert!(e.st.people.get(p[2]).unwrap().scene_held.is_none());
        assert!(e.st.gaps.seen().any(|(c, _)| c.as_str() == "world.scene.visitor"));
        e.commit(false, false).unwrap();
        let log = e.god().events_of::<WorldEvent>().unwrap();
        assert!(!log.iter().any(|w| matches!(
            w,
            WorldEvent::ActorAdmitted { actor, .. } | WorldEvent::Visitor { actor, .. } if *actor == a
        )));
    }

    /// Who wakes at the perceive point owes the decision of this very moment: his body is awake
    /// before he is asked, and he feels that he woke.
    #[test]
    fn a_controlled_sleeper_is_awake_and_knows_it_when_he_is_asked() {
        let (mut e, p) = world();
        let c = e.attach(p[2], ControlMode::External).unwrap();
        slept_out(&mut e, p[2], Span::ZERO);
        let id = open(&mut e, &p[..3]).unwrap();
        let s = &mut e.scenes.get_mut(&id).unwrap().scene;
        s.perception.spoke.insert(ActorId::Person(p[0]), Volume::Shout);
        let r = e.run_until_decision(Span::seconds(30)).unwrap();
        assert_eq!((r.stopped, r.waiting), (StopReason::NeedDecision, vec![c]));
        assert_eq!(e.scenes[&id].scene.moment, 0, "nothing is resolved yet");
        assert!(!e.st.people.get(p[2]).unwrap().body.as_ref().unwrap().asleep());
        let woke = FeltItem {
            kind: FeltKind::Other,
            from: None,
            part: None,
            strength: None,
            bearing: None,
        };
        assert_eq!(e.observe(c).unwrap().felt, vec![woke]);
    }

    /// Who sleeps from exhaustion is busy until that sleep ends. Woken in a scene he is not: he is asked
    /// as soon as the scene lets him go.
    #[test]
    fn who_is_woken_from_his_exhaustion_is_asked_when_the_scene_lets_him_go() {
        let (mut e, p) = world();
        let c = e.attach(p[2], ControlMode::External).unwrap();
        slept_out(&mut e, p[2], Span::ZERO);
        let now = e.st.now.minute().0;
        assert!(e.run_until_decision(Span::ZERO).unwrap().waiting.is_empty(), "asked asleep");
        let busy = |e: &Engine<MemStore>| e.st.people.get(p[2]).unwrap().plan.busy_until;
        assert!(busy(&e) > now + 60, "busy until {} at {now}", busy(&e));

        let id = open(&mut e, &p[..3]).unwrap();
        let s = &mut e.scenes.get_mut(&id).unwrap().scene;
        s.perception.spoke.insert(ActorId::Person(p[0]), Volume::Shout);
        assert_eq!(e.run_until_decision(Span::seconds(30)).unwrap().waiting, vec![c]);
        e.close_scene(id, "test", None).unwrap();
        assert!(!e.st.people.get(p[2]).unwrap().body.as_ref().unwrap().asleep());
        assert_eq!(busy(&e), now);
        assert_eq!(e.waiting(), vec![c]);
    }

    /// Refused for the stored skills of `who`, not as a bad scene spec: the request is sound.
    fn refused_for_skills<T: core::fmt::Debug>(r: Result<T, SceneError>, who: PersonId) {
        match r {
            Err(SceneError::Actor(ActorError::Skills(p, _))) => assert_eq!(p, who),
            other => panic!("not refused for the skills: {other:?}"),
        }
    }

    #[test]
    fn a_person_whose_skills_cannot_be_read_is_refused_not_unskilled() {
        type Spoil = fn(&mut Engine<MemStore>, PersonId);
        let bad_years: Spoil = |e, who| {
            let job = serde_json::from_value(serde_json::json!({
                "person": who,
                "occupation": "clerk",
                "hirer": we_contracts::effect::Party::World,
                "wage": 0,
                "period_days": 7,
                "paid_to": 0,
                "state": "employed",
                "years": -1.0
            }))
            .unwrap();
            e.st.people.get_mut(who).unwrap().econ.job = Some(job);
        };
        let unknown_skill: Spoil = |e, who| {
            let learned = &mut e.st.people.get_mut(who).unwrap().mind.learned;
            learned.insert(SkillId(u16::MAX), 50);
        };
        for spoil in [bad_years, unknown_skill] {
            let (mut e, p) = world();
            spoil(&mut e, p[2]);
            // Cast at the open: no scene, nobody is held.
            refused_for_skills(open(&mut e, &p[..3]), p[2]);
            assert!(e.scenes.is_empty());
            assert!(p.iter().all(|x| e.st.people.get(*x).unwrap().scene_held.is_none()));
            // Admitted later: the scene goes on without him.
            let id = open(&mut e, &p[..2]).unwrap();
            refused_for_skills(e.admit(id, p[2]), p[2]);
            assert_eq!(e.scenes[&id].scene.actors.len(), 2);
            assert!(e.st.people.get(p[2]).unwrap().scene_held.is_none());
        }
    }

    /// An open scene in which a controlled person has begun to sweep himself down: 90 s of work
    /// in a 60 s step, so the act is still running (tests/long_acts.rs).
    fn sweeping() -> (Engine<MemStore>, ControllerId, SceneId, ActorId) {
        let (mut e, p) = world_of(63, 4);
        let c = e.attach(p[0], ControlMode::External).unwrap();
        let id = open(&mut e, &p[..2]).unwrap();
        assert_eq!(e.run_until_decision(Span::minutes(5)).unwrap().waiting, vec![c]);
        let sweep = Frame {
            class: ClassId::new("sweep").unwrap(),
            roles: [(Role::Patient, EntityRef::Me)].into_iter().collect(),
            amount: None,
        };
        e.submit(c, Intent { choice: Choice::Free(sweep), ..Intent::wait() }).unwrap();
        let me = ActorId::Person(p[0]);
        assert!(e.scenes[&id].busy.contains_key(&me), "the act runs on");
        (e, c, id, me)
    }

    #[test]
    fn a_long_act_survives_a_save_and_goes_on_to_its_end() {
        let finish = |e: &mut Engine<MemStore>, c: ControllerId, id: SceneId| {
            let mut moments = 0;
            while !e.scenes[&id].busy.is_empty() {
                assert!(moments < 8, "the long act never finished");
                e.run_until_decision(Span::minutes(5)).unwrap();
                e.submit(c, Intent { choice: Choice::Continue, ..Intent::wait() }).unwrap();
                moments += 1;
            }
            assert!(moments > 0);
        };
        let (mut e, c, id, me) = sweeping();
        let busy = e.scenes[&id].busy.clone();
        let print = e.fingerprint().unwrap();
        e.close().unwrap();
        let mut again = Engine::open(e.into_store(), None).unwrap();
        assert_eq!(again.scenes[&id].busy, busy);
        assert_eq!(again.fingerprint().unwrap(), print);
        finish(&mut again, c, id);
        let ends: Vec<String> = again
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .iter()
            .filter_map(|w| match w {
                WorldEvent::LongAct { actor, end, .. } if *actor == me => Some(end.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(ends, vec!["done".to_string()]);
        // The same world, never saved in between, ends the act the same way.
        let (mut straight, c, id, _) = sweeping();
        finish(&mut straight, c, id);
        assert_eq!(again.fingerprint().unwrap(), straight.fingerprint().unwrap());
    }

    #[test]
    fn a_running_act_in_the_old_saved_form_is_refused() {
        let (e, _, id, _) = sweeping();
        let run = &e.scenes[&id];
        let read = |v: &serde_json::Value| {
            canon::from_json_bytes::<SceneRun>(&canon::value_bytes(v).unwrap())
        };
        let mut saved = canon::to_value(run).unwrap();
        assert_eq!(read(&saved).unwrap().busy, run.busy);
        // Before, the value was the verb with the seconds left.
        let verb = saved["busy"][0][1].take();
        assert!(verb.is_string(), "{verb}");
        saved["busy"][0][1] = serde_json::json!([verb, 30.0]);
        let err = read(&saved).unwrap_err().to_string();
        assert!(err.contains("expected a string"), "{err}");
    }
}
