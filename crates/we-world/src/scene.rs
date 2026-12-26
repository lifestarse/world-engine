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
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::{CodeKey, Cost, Outcome, Verdict};
use we_contracts::control::{FeltItem, HeardItem, OutcomeView};
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::{SceneKey, VerbKey};
use we_contracts::perception::{Percept, SpeechText};
use we_contracts::scales::{
    CastTier, EndKind, Feel, FeltKind, FightEndReason, HearLevel, IntentSource, ItemKind,
    ItemState, Light, PersonSlot, PlaceMedium, Posture, RefuseReason, SceneKind, SoundKind,
    SpeechAct, Volume,
};
use we_contracts::scene::{CastRole, Moment, MomentIntent, SceneEnd, SceneLog, SceneSpec};
use we_contracts::simple::SimpleValue;
use we_core::canon::{self, Hash128};
use we_core::gap::Gap;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SceneId, SiteId};
use we_core::record::EventStore;
use we_core::sched::Lod;
use we_core::time::{Instant, Span};
use we_links::scene::{Delegate, MoveRec, Moves, Scene, SceneActor, SceneEvent, SceneItem};
use we_links::{ActionId, PortFail, Target};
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

/// A line said in a moment: words, volume, act.
type Say = (SpeechText, Volume, SpeechAct);

/// What an applied link action leaves to the moment loop.
struct LinkMove {
    /// How the actor feels about it.
    feel: Feel,
    /// It was refused before anything of it was tried: his body does no work for it.
    refused: bool,
    /// What the actor says in the moment: his own words, or the line of an action that is speech.
    say: Option<Say>,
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

/// The body environment of a cast member: the scene's own point; a scene without one takes the
/// site's `outside`, where only the slope is known without weather. A room without a point
/// still has a level, dry floor (as `surround::inside_point` and the dwelling of `we_sim::sky`),
/// and its light is unknown: the ground and the light outside are not those of the room.
fn body_env_in(
    s: &Scene,
    b: &we_body::body::Body,
    outside: impl FnOnce() -> we_contracts::body::BodyEnv,
) -> we_contracts::body::BodyEnv {
    if let Some(e) = s.env.as_ref() {
        return e.body_env(Some(b.bsa_m2()));
    }
    let out = outside();
    if s.light == Light::Outdoor {
        return out;
    }
    we_contracts::body::BodyEnv {
        slope_deg: Some(0.0),
        surface: Some(we_contracts::scales::Surface::Dry),
        lux: None,
        ..out
    }
}

/// The ground and the light a cast member moves on (w3 3.6.1); dry ground indoors is a floor
/// (s06 3.6 TERRAIN_ETA), as in a fight. The load is not in it: the mover carries it
/// (`Body::mover_view`), so it counts once.
fn ground_in(
    s: &Scene,
    b: &we_body::body::Body,
    outside: impl FnOnce() -> we_contracts::body::BodyEnv,
) -> we_body::locomotion::MoveEnv {
    let env = body_env_in(s, b, outside);
    let ground = we_body::locomotion::MoveEnv::from_body_env(&env);
    if s.indoors {
        ground.on_floor()
    } else {
        ground
    }
}

/// How the leave of a cast member ended for him, when he did not go.
fn leave_view(feel: Feel, refusal: Option<RefuseReason>) -> Option<OutcomeView> {
    VerbKey::new("leave").ok().map(|verb| OutcomeView {
        verb,
        feel,
        degree: None,
        refusal,
        issues: Vec::new(),
    })
}

/// The kind code and the cause code of a body event, as `moment::body_cue` and the world event
/// read them. The contract event has no cause, so that one comes from the body's own event.
fn body_event_codes(e: &we_body::types::BodyEvent) -> (String, Option<String>) {
    let kind = we_contracts::body::BodyEvent::from(e).kind;
    (kind.key().to_string(), e.cause.as_ref().map(kind_code))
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
    if x.wet {
        x.soak_kg = it.soak;
    }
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
        let (place_kind, light, medium, indoors, area, tags) = {
            let g = self
                .graphs
                .get(&site)
                .ok_or(SceneError::NoPlace(spec.place))?;
            let p = g.place(spec.place).ok_or(SceneError::NoPlace(spec.place))?;
            (p.kind, p.light, p.medium, p.is_indoors(), p.area_m2, p.tags.clone())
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
        // The scene gives a prisoner back the clock of its end, so the custody before it goes by now.
        for pid in &persons {
            we_sim::law::pass_custody(&mut self.st, *pid, now);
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
        s.config.rules = self.or.judge.rules;
        s.place_kind = Some(place_kind);
        s.light = light;
        s.indoors = indoors;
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
        let placed = self.seat_cast(&spec, s.env.as_ref(), side_m);
        let mut species_gaps: Vec<Gap> = Vec::new();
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
            let (mut a, gap) = self.load_actor(pid, pos, spec.start)?;
            species_gaps.extend(gap);
            a.facing = c.face_deg.unwrap_or(we_core::units::Compass::new(face));
            a.side = c.side;
            a.group = c.group;
            s.actors.insert(c.actor, a);
            self.load_gear(&mut s, c.actor);
        }
        self.report_gaps(species_gaps);
        self.load_speeds(&mut s, site, now);
        self.load_ties(&mut s, now);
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
        let next = run.next_time();
        let first = next.max(now);
        // Refused before his body is stepped: a refused call is not logged.
        self.load_actor(who, pos, first)?;
        // He comes in with the body of now, but never past the start of the next moment.
        self.catch_up_newcomer(who, now.min(next))?;
        let (mut a, gap) = self.load_actor(who, pos, first)?;
        self.report_gaps(gap);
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
        let site = run.site;
        let mut sc = std::mem::replace(
            &mut run.scene,
            Scene::new(self.seed, "", SceneKind::Daily, PlaceId(0), now, 1.0, 1.0),
        );
        self.load_gear(&mut sc, actor);
        self.load_speeds(&mut sc, site, now);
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
        we_sim::law::pass_custody(&mut self.st, who, now);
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

    /// The cast at the start of a due moment: bodies still behind it (the scene starts later than it
    /// was opened, or somebody came in between two moments) live up to it before the moment touches
    /// them, and the scene copies follow. They live the time as the daily tick would have them live it
    /// (`we_sim::daily::live_to`); only a body that is in the water of a water scene already spends it
    /// there. A death on the way is recorded by the moment itself, with the cause of the body.
    fn cast_to_moment(&mut self, run: &mut SceneRun, at: Instant) {
        let late: Vec<PersonId> = run
            .scene
            .present()
            .into_iter()
            .filter_map(|a| a.person())
            .filter(|p| {
                let x = self.st.people.get(*p);
                x.is_some_and(|x| x.core.alive && x.body.is_some() && x.cursor < at)
            })
            .collect();
        if late.is_empty() {
            return;
        }
        let outside = self.outside_of_bodies(run, at);
        for pid in late {
            let body = self.st.people.get(pid).and_then(|p| p.body.as_ref());
            if let Some(b) = body.filter(|b| run.water && b.water.in_water) {
                let ctx = self.st.step_ctx(pid, at);
                let env = body_env_in(&run.scene, b, || outside.clone());
                if let Some(p) = self.st.people.get_mut(pid) {
                    // The body's own events of this time are not told, as those of the daily tick
                    // are not.
                    catch_up_body(p, at, &env, &ctx, &self.or.body, &mut Vec::new());
                }
            } else {
                let (evs, _) = we_sim::daily::live_to(&mut self.st, &self.or, pid, at);
                self.log_sim(evs);
            }
            let a = ActorId::Person(pid);
            let fights = run.scene.fight.as_ref().is_some_and(|f| f.sides.contains_key(&a));
            let body = self.st.people.get(pid).and_then(|p| p.body.as_ref());
            if let (Some(b), Some(x)) = (body, run.scene.actors.get_mut(&a)) {
                follow_body(x, b, !fights || run.water);
            }
        }
        we_links::population::load_sleep(&mut run.scene, &self.st);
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
    /// A person without a body, or whose skills cannot be read, is refused. A species the biosphere does
    /// not list comes back as the gap `world.dispatch.species`: the caller reports it once nothing refuses
    /// the person any more.
    fn load_actor(
        &self,
        pid: PersonId,
        pos: we_core::geo::Xy,
        first: Instant,
    ) -> Result<(SceneActor, Option<Gap>), SceneError> {
        we_links::population::actor_of(&self.st, &self.or, pid, pos, first)
            .map_err(SceneError::Actor)
    }

    /// The gear of a cast member from the world item registry (w3 3.13): every item he holds,
    /// wears or carries becomes a scene item with its holder and slot, and what is in his hands
    /// fills his hands in order. Items already in the scene keep their scene state. One used up in an
    /// open scene, this one or another, stays gone: the world hears of it only at the close. A thing
    /// dropped by him or wrested from him in an open scene, this one or another, is not his to bring,
    /// though the record still names him (`moved_copy`, DECISIONS.md 28).
    pub(crate) fn load_gear(&self, s: &mut Scene, actor: ActorId) {
        for it in self.st.items.on(actor) {
            let ItemAt::Person { slot, .. } = it.at else {
                continue;
            };
            // `s` is out of `self.scenes` while it loads, so it is asked first.
            if s.consumed.contains(&it.id)
                || self.scenes.values().any(|run| run.scene.consumed.contains(&it.id))
                || s.items.get(&it.id).is_some_and(|x| x.holder != Some(actor))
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

    /// Is it the body that keeps `a` where he is (DECISIONS.md 54): legs that carry nobody, a speed
    /// capacity of 0 (a leg wound of severity 5, a tourniquet on a leg)? The place has no say in it: the
    /// speed of a sound non-swimmer in deep water is 0 too (`SceneActor.walk_ms`), and he may leave.
    /// Without a body nothing is known to hold him.
    pub(crate) fn cannot_walk(&self, a: ActorId, at: Instant) -> bool {
        a.person().is_some_and(|pid| {
            let body = self.st.people.get(pid).and_then(|p| p.body.as_ref());
            body.is_some_and(|b| b.caps(&self.st.step_ctx(pid, at), &self.or.body).speed <= 0.0)
        })
    }

    /// Walk, run and swim speeds of the persons of a scene (w2 3.12 `walk_speed(view)`): the body's own
    /// (age, wounds, effort, carried gear) on the ground and in the light of the scene, in the
    /// posture he has in the scene; swimming is by his own skill in still water. Read when he enters
    /// and before the inputs of every moment, after the body tick of the last one. The fight moves
    /// him by the same mover (`SceneActor.mover`). A person without a body has no known speed.
    fn load_speeds(&self, s: &mut Scene, site: SiteId, at: Instant) {
        use we_body::locomotion::{speed_ms, swim_speed, Gait};
        let pb = &self.or.body;
        let scene: &Scene = s;
        // One reading for the whole cast, and none for a scene with a point of its own.
        let outside = LazyCell::new(|| {
            we_sim::sky::outside_body_env(&self.st, &self.or, site, at)
        });
        type Row = (ActorId, [Option<f64>; 3], Option<we_body::locomotion::MoverView>);
        let rows: Vec<Row> = scene
            .actors
            .iter()
            .filter_map(|(a, x)| {
                let pid = a.person()?;
                let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
                    return Some((*a, [None; 3], None));
                };
                let ground = ground_in(scene, b, || (*outside).clone());
                let load_kg = we_sim::gear::gear_kg(&self.st, pid);
                let mut mover = b.mover_view(load_kg, &self.st.step_ctx(pid, at), pb);
                mover.lying = x.lying();
                let speeds = [
                    speed_ms(&mover, Gait::Walk, &ground, pb),
                    speed_ms(&mover, Gait::Run, &ground, pb),
                    swim_speed(&mover, pb),
                ];
                let speeds = speeds.map(|v| Some(v).filter(|v| v.is_finite()));
                Some((*a, speeds, Some(mover)))
            })
            .collect();
        for (a, [walk, run, swim], mover) in rows {
            if let Some(x) = s.actors.get_mut(&a) {
                x.walk_ms = walk;
                x.run_ms = run;
                x.swim_ms = swim;
                x.mover = mover;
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
    /// slot, worn, hands), its state, the water in it and its mass. Only a changed field is written (the
    /// state and the water go together): the links keep changes of their own in the scene copy (a thing
    /// drawn, lit or stowed there) that the record does not know. Such a change of where a thing is ends
    /// when an act moves the thing (`moved`), also to where its record had it all along. A thing whose
    /// record is gone, or that went to somebody or somewhere outside the scene, leaves it; one that came
    /// to the cast enters it, unless it was used up in the scene.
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
            // Used up in the scene, though its record stands until the close: it does not come back.
            if s.consumed.contains(&i) {
                continue;
            }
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
            if was.state != now.state || was.soak != now.soak {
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
                // Before the inputs of a due moment: the environment of its minute, the speeds of
                // the cast in it and the world arrivals at the door (w3 3.6.1, 3.14).
                if let Some(mut r) = self.scenes.remove(&id) {
                    let due = !r.ready && r.next_time() <= now;
                    if due {
                        let (site, water, at) = (r.site, r.water, r.next_time());
                        let mut c = std::mem::take(&mut r.envc);
                        self.refresh_env(&mut r.scene, site, water, &mut c, at);
                        r.envc = c;
                        self.cast_to_moment(&mut r, at);
                        self.load_speeds(&mut r.scene, site, at);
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
        // Who is on the arena as the moment begins: their bodies live it, also of who leaves in it.
        let began = run.scene.present();
        for &a in &began {
            let Some(c) = a.person().and_then(|p| by_person.get(&p).copied()) else {
                continue;
            };
            if let Some(p) = self.sessions.get_mut(&c).and_then(|s| s.pending.take()) {
                decided.insert(a, p);
            }
        }
        // Order (w3 3.12 step 1): reaction time of the body (240 ms / reaction capacity), then
        // the seconds of the chosen act (0 if unknown), then id; actors without a body go last.
        let order = self.moment_order(&run, &decided, at);
        let mut moves: Moves = BTreeMap::new();
        let mut inbox: BTreeMap<ActorId, Inbox> = BTreeMap::new();
        let mut views: BTreeMap<ActorId, OutcomeView> = BTreeMap::new();
        let mut fight_moves: BTreeMap<ActorId, moment::MoveSpec> = BTreeMap::new();
        let mut verb_of: BTreeMap<ActorId, String> = BTreeMap::new();
        // Whose act was refused before anything of it was tried: the verb stays what he meant to do,
        // but his body does no work for it.
        let mut refused: BTreeSet<ActorId> = BTreeSet::new();
        // Whose free act came to nothing, refused or tried in vain: the scene log counts it as not done.
        // His view does not tell: `Partial` is also how a deed of a link that was done can feel.
        let mut undone: BTreeSet<ActorId> = BTreeSet::new();
        let mut intents: Vec<MomentIntent> = Vec::new();
        let mut leaving: Vec<(ActorId, Option<PlaceId>)> = Vec::new();
        let mut spoke: Vec<ActorId> = Vec::new();
        // What everybody can see of the link actions of the moment, before its resolution.
        let mut deeds: Vec<SceneEvent> = Vec::new();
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
                        let said = self.utter(&mut run, id, a, &text, volume, act, to, &mut inbox);
                        if said.is_some() {
                            spoke.push(a);
                        }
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
                    let mut say = p.say.clone();
                    let mut to = p.to;
                    match &p.kind {
                        MenuKind::Link { action, target } => {
                            let verb = kind_code(action);
                            rec.action = Some(*action);
                            rec.target = target.clone();
                            if link_words(*action).is_some() {
                                to = to.or(target.actor());
                            }
                            match self
                                .apply_link(&mut run, id, a, *action, target, say, &mut deeds)
                            {
                                Ok(m) => {
                                    if m.refused {
                                        refused.insert(a);
                                    }
                                    say = m.say;
                                    view = VerbKey::new(&verb).ok().map(|v| OutcomeView {
                                        verb: v,
                                        feel: m.feel,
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
                            verb_of.insert(a, "leave".into());
                            acted = true;
                            if self.cannot_walk(a, at) {
                                // Who cannot walk stays, as outside a scene (DECISIONS.md 54; nobody
                                // is carried in a scene). The links never hear of a leaver: they
                                // would take him off the arena and count him at the door.
                                self.emit(WorldEvent::MoveFailed {
                                    scene: id,
                                    actor: a,
                                    cause: "exit.cannot_walk".into(),
                                });
                                view = leave_view(Feel::Refused, Some(RefuseReason::BodyPosture));
                                refused.insert(a);
                            } else {
                                rec.verb = Some("leave".into());
                                rec.target = Target::Place(*to);
                                leaving.push((a, Some(*to)));
                            }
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
                                let mut r = self.with_gear(&mut run, |e, run| {
                                    e.dispatch_free_in(c, pid, frame, Some(run))
                                });
                                // An act longer than the step (or durative) runs on as a
                                // process of the acts store (s11 3.10).
                                let going = r.going;
                                if going {
                                    run.busy.insert(a, r.verb.clone());
                                }
                                if r.feel == Feel::Refused {
                                    // Out of the scene only the Leave move takes him.
                                    let cause = if r.by_leave { "exit.by_leave" } else { "act.refused" };
                                    self.emit(WorldEvent::MoveFailed {
                                        scene: id,
                                        actor: a,
                                        cause: cause.into(),
                                    });
                                }
                                // The dispatcher knows no metres: up to somebody on the arena he goes by
                                // the Approach of the menu, or he is told what keeps him where he is.
                                if let Some(b) = self.walks_up_to(c, a, frame).filter(|_| r.done) {
                                    let up = Target::Actor(b);
                                    match self.apply_link(&mut run, id, a, ActionId::Approach, &up, None, &mut deeds) {
                                        Ok(m) => {
                                            r.feel = m.feel;
                                            if m.refused {
                                                (r.done, r.seconds) = (false, 0.0);
                                                r.refusal = Some(if run.scene.pos(b).is_some() {
                                                    RefuseReason::BodyPosture
                                                } else {
                                                    RefuseReason::ThingNoReach
                                                });
                                            }
                                        }
                                        Err(e) => {
                                            link_err = Some(e);
                                            break;
                                        }
                                    }
                                }
                                // The links read the verb as a deed: a refused flight takes him
                                // nowhere, a refused surrender makes no captive.
                                if r.done || going {
                                    rec.verb = Some(r.verb.clone());
                                } else {
                                    undone.insert(a);
                                    if r.seconds <= 0.0 {
                                        // An attempt that failed took its seconds and its effort.
                                        refused.insert(a);
                                    }
                                }
                                view = VerbKey::new(&r.verb).ok().map(|v| OutcomeView {
                                    verb: v,
                                    feel: r.feel,
                                    degree: None,
                                    refusal: r.refusal,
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
                    if let Some((text, volume, act)) = say.as_mut() {
                        rec.speech =
                            self.utter(&mut run, id, a, text, *volume, *act, to, &mut inbox);
                        if let Some(v) = rec.speech {
                            *volume = v;
                            spoke.push(a);
                        }
                        acted = true;
                    }
                    if let Some(v) = view {
                        views.insert(a, v);
                    }
                    if let Some(v) = verb_of.get(&a).and_then(|v| VerbKey::new(v).ok()) {
                        let mut mi = MomentIntent::new(a, v, IntentSource::Controller);
                        mi.say = say.as_ref().map(|s| s.0.clone());
                        mi.volume = say.as_ref().map(|s| s.1);
                        mi.act = say.as_ref().map(|s| s.2);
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
                        // The policy chooses no action that is speech ([`link_words`]): there is
                        // nothing to utter here.
                        match self.apply_link(
                            &mut run,
                            id,
                            a,
                            intent.action,
                            &intent.target,
                            None,
                            &mut deeds,
                        ) {
                            Ok(m) => {
                                if m.refused {
                                    refused.insert(a);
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
                        let volume = Volume::Normal;
                        let said = self.utter(&mut run, id, a, &text, volume, act, to, &mut inbox);
                        // A greeting answered is not answered again (no ping-pong of greetings).
                        if let Some(t) = to {
                            if act == SpeechAct::Greeting
                                && run.asked.get(&t) == Some(&(a, SpeechAct::Greeting))
                            {
                                run.asked.remove(&t);
                            }
                        }
                        if said.is_some() {
                            spoke.push(a);
                        }
                        acted = true;
                        if let (Ok(v), false) = (VerbKey::new("speak"), verb_of.contains_key(&a)) {
                            let mut mi = MomentIntent::new(a, v, IntentSource::Npc);
                            mi.say = Some(text);
                            mi.volume = said.or(Some(volume));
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
                    if !matches!(rep.feel, Feel::Done | Feel::DoneSlow) {
                        undone.insert(rep.actor);
                    }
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
        // The events of the moment: the link actions, then what the resolution made of the moves.
        let mut events = deeds;
        match reg.resolve(&mut run.scene, &moves) {
            Ok(ev) => events.extend(ev),
            Err(e) => {
                // The moment is not resolved on partial events: the scene fails (w2 3.1).
                self.scenes.insert(id, run);
                return self.fail_scene(id, &e);
            }
        };
        self.log_link_gaps(&run.scene, &mut run.diag_logged);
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
        // Body tick (w3 3.12.3 - 3.12.4), the body events as perceived (3.12.6). The body reads the
        // verb as a deed too: who was refused spent the moment waiting.
        for a in refused {
            verb_of.insert(a, "wait".into());
        }
        self.body_tick(
            &mut run,
            id,
            at,
            t_end,
            &began,
            &fight_moves,
            &verb_of,
            &moves,
            &after,
            &mut inbox,
        );
        // Deaths (w2 2.4). Who the fight killed dies in his world body too, and the log has the cause
        // of that body (a shock death is one of its wounds). Any other link that killed somebody says of
        // what in its `Death` event: that was before the body tick of the moment, so it goes before what
        // the body says. A death that nothing explains is a gap.
        let fought = fight_causes(&events);
        self.fight_deaths(&run, &fought);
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
            let of_body = x.body.as_ref().and_then(|b| b.vit.death_cause);
            let of_body = of_body.map(|c| kind_code(&c));
            let cause = match fought.get(a) {
                Some(c) => of_body.or_else(|| Some(c.clone())),
                None => link_causes.remove(a).or(of_body),
            };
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
        // Who died, fainted or fell asleep in the moment he chose to leave did not get out: he lies here,
        // also when the links had let him through the door before his body gave way (DECISIONS.md 68).
        let (stay, leaving): (Vec<_>, Vec<_>) = leaving.into_iter().partition(|(a, _)| {
            run.scene.actors.get(a).is_none_or(|x| !x.alive || x.unconscious || x.asleep)
        });
        for (a, _) in stay {
            we_links::space::exit_undo(&mut run.scene, a);
            // A death is told as such (above).
            if run.scene.actors.get(&a).is_some_and(|x| x.alive) {
                self.emit(WorldEvent::MoveFailed {
                    scene: id,
                    actor: a,
                    cause: "exit.senseless".into(),
                });
            }
            if let Some(v) = leave_view(Feel::Stopped, None) {
                views.insert(a, v);
            }
        }
        // Leaving (w3 3.14): the door lets only so many through in a moment, the others are held.
        if !leaving.is_empty() {
            let who: Vec<ActorId> = leaving.iter().map(|l| l.0).collect();
            let held: BTreeSet<ActorId> = we_links::space::exit_held(&mut run.scene, &who);
            let free: Vec<ActorId> = who.iter().copied().filter(|a| !held.contains(a)).collect();
            let _ = we_links::space::exit_commit(&mut run.scene, &free);
            we_links::fight::leave(&mut run.scene, &free);
            for (a, to) in &leaving {
                if held.contains(a) {
                    self.emit(WorldEvent::MoveFailed {
                        scene: id,
                        actor: *a,
                        cause: "exit.held".into(),
                    });
                    if let Some(v) = leave_view(Feel::Stopped, None) {
                        views.insert(*a, v);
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
        let by_schedule = self.schedule_leavers(&run, at);
        let who: Vec<ActorId> = by_schedule.iter().map(|l| l.0).collect();
        we_links::fight::leave(&mut run.scene, &who);
        for (a, to) in by_schedule {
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
                    .map(|(actor, v)| log_outcome(v, undone.contains(actor)))
                    .collect();
                if !rows.is_empty() {
                    m.insert(viewer, rows);
                }
            }
            m
        };
        // The moment for the scene log (w3 2, SceneLog).
        if run.log.len() < run.spec.max_moments as usize {
            let outs: Vec<Outcome> = views.iter().map(|(a, v)| log_outcome(v, undone.contains(a))).collect();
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
                s.deliver(b);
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

    /// The order in which the present actors of a moment act (w3 3.12 step 1) on the decisions
    /// taken for them. One reading of the outside serves all their acts, and there is none when no
    /// act is timed or the scene has a point of its own.
    fn moment_order(
        &self,
        run: &SceneRun,
        decided: &BTreeMap<ActorId, crate::control::Pending>,
        at: Instant,
    ) -> Vec<ActorId> {
        let outside = LazyCell::new(|| {
            we_sim::sky::outside_body_env(&self.st, &self.or, run.site, at)
        });
        let rows: Vec<(ActorId, f64, f64)> = run
            .scene
            .present()
            .into_iter()
            .map(|a| {
                let secs = decided.get(&a).map_or(0.0, |p| {
                    self.pending_seconds(run, a, p, at, || (*outside).clone())
                });
                (a, self.reaction_of(a, at), secs)
            })
            .collect();
        stage::resolve_order(&rows)
    }

    /// Applies a link action of `a` (w3 3.12 "link verb row": own feel, public aside). Its public
    /// event goes to the scene log and to `deeds`, the events of the moment. An action that is
    /// speech ([`link_words`]) is said aloud: with the actor's own words `said`, else with its
    /// line, and no louder than his body lets him. Who has no breath for the first word, or cannot
    /// speak for another reason (the link refuses with `NoWords` and hands no speech over), says
    /// nothing, so nobody is addressed.
    fn apply_link(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        a: ActorId,
        action: ActionId,
        target: &Target,
        said: Option<Say>,
        deeds: &mut Vec<SceneEvent>,
    ) -> Result<LinkMove, we_links::LinkError> {
        let words = link_words(action);
        let mut intent = we_links::scene::Intent::new(action, target.clone());
        if let Some((_, line, volume)) = words {
            let (text, volume) = said
                .as_ref()
                .map_or((line, volume), |(t, v, _)| (t.0.as_str(), *v));
            let (budget, volume) = self.voice(a, run.spec.step_seconds(), volume);
            if stage::fit_speech(text, budget, self.cfg.scene.say_over).is_none() {
                self.emit(WorldEvent::MoveFailed {
                    scene: id,
                    actor: a,
                    cause: "speech.no_breath".into(),
                });
                return Ok(LinkMove {
                    feel: Feel::Refused,
                    refused: true,
                    say: None,
                });
            }
            // The listeners the link asks are those who hear these words.
            intent.volume = Some(volume);
        }
        if matches!(action, ActionId::Draw | ActionId::Stow) {
            // Hand work does not ask what is under the feet.
            let (at, ground) = (run.next_time(), we_body::locomotion::MoveEnv::default());
            let reaction_ms = self.reaction_of(a, at);
            let timing = we_links::timing::PersonTiming::new(
                &self.st,
                &self.or,
                a,
                at,
                &ground,
                reaction_ms,
            );
            intent.hands = timing.map(|t| t.hand_seconds());
        }
        let res = self.links.apply(&mut run.scene, a, &intent)?;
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
        let refused = !res.done && res.feel == Some(Feel::Refused);
        let feel = res.feel.unwrap_or(if res.done {
            Feel::Done
        } else {
            Feel::Refused
        });
        if let Some(kind) = res.public {
            let ev = SceneEvent::new(kind, Some(a), run.scene.moment).on(res.target);
            deeds.push(run.scene.emit(ev));
        }
        let mute = words.is_some() && matches!(res.reason, Some(PortFail::NoWords));
        let say = match (res.delegate, words, said) {
            // The link found that he cannot speak: his own words stay unsaid too. (Words that were
            // said, but that nobody could take in, have the same reason and come with the speech.)
            (None, _, _) if mute => None,
            (None, _, said) | (Some(Delegate::Speech { .. }), _, said @ Some(_)) => said,
            (Some(Delegate::Speech { volume }), Some((act, line, _)), None) => {
                Some((SpeechText(line.to_string()), volume, act))
            }
            (Some(d), _, said) => {
                // No link hands these over today; one that does needs its path here.
                self.gap("world.scene.link_delegate", format!("{action:?} {d:?}"));
                said
            }
        };
        Ok(LinkMove { feel, refused, say })
    }

    /// Seconds of a decided act for the resolve order (w3 3.12 step 1 `action_seconds(verb)`,
    /// s06 3.23): the timed body action of the verb, walked with the carried gear on the ground and
    /// in the light of the scene, plus the syllables of the speech; 0 when the verb is not a timed
    /// action and nothing is said, or the body is unknown. `outside` is the body environment
    /// outside at `at`, read only for a timed act in a scene without a point of its own.
    pub(crate) fn pending_seconds(
        &self,
        run: &SceneRun,
        a: ActorId,
        p: &crate::control::Pending,
        at: Instant,
        outside: impl FnOnce() -> we_contracts::body::BodyEnv,
    ) -> f64 {
        let verb = match &p.kind {
            MenuKind::Link { action, .. } => kind_code(action),
            MenuKind::Fight { key, .. } => key.clone(),
            MenuKind::World { verb, .. } => verb.clone(),
            MenuKind::Go { .. } | MenuKind::Leave { .. } => "go".into(),
            MenuKind::Free { frame } => frame.class.as_str().to_string(),
            MenuKind::Wait | MenuKind::Continue => String::new(),
        };
        let timed = stage::action_kind(&verb);
        if timed.is_none() && p.say.is_none() {
            return 0.0;
        }
        let Some(pid) = a.person() else { return 0.0 };
        let Some(b) = self.st.people.get(pid).and_then(|x| x.body.as_ref()) else {
            return 0.0;
        };
        let ground = ground_in(&run.scene, b, outside);
        let reaction_ms = self.reaction_of(a, at);
        let Some(t) = we_links::timing::PersonTiming::new(
            &self.st,
            &self.or,
            a,
            at,
            &ground,
            reaction_ms,
        ) else {
            return 0.0;
        };
        // Not the port method: an act he cannot do is resolved last, not first.
        let mut s = timed.map_or(0.0, |k| t.kind_seconds(&k));
        if let Some((text, _, _)) = &p.say {
            let n = stage::syllables(&text.0);
            s += t.kind_seconds(&we_body::timing::ActionKind::Syllables { n });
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
        let outside = self.outside_of_bodies(run, at);
        let params = self.or.body.clone();
        let mut cues: Vec<(ActorId, String, Option<String>)> = Vec::new();
        for (a, cause) in woken {
            let Some(pid) = a.person() else { continue };
            let ctx = self.st.step_ctx(pid, at);
            let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
                continue;
            };
            let env = body_env_in(&run.scene, b, || outside.clone());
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

    /// The outside of the site of a scene at `at`, for the bodies of its cast (`body_env_in`). It samples
    /// the terrain and the sun: it is read only for a scene without a point of its own, which is the only
    /// one that takes it.
    fn outside_of_bodies(&self, run: &SceneRun, at: Instant) -> we_contracts::body::BodyEnv {
        match run.scene.env {
            Some(_) => we_contracts::body::BodyEnv::default(),
            None => we_sim::sky::outside_body_env(&self.st, &self.or, run.site, at),
        }
    }

    /// The body tick of a moment (w3 3.12.4): the world bodies of the present cast advance in
    /// place to the end of the moment (scenes run in place, w3 8.1, so there is nothing to fold
    /// back on close). So does the body of who was on the arena when the moment `began` and whom the
    /// links have taken off it since: he can faint or die on the way out (DECISIONS.md 68). Who went in
    /// an earlier moment is not stepped here. The bodies stand at the moment start already (`catch_up`
    /// at the open and at an admission, `cast_to_moment` before the moment): what the moment did to
    /// them, a wound or a faint, runs for this moment only. Holds in water, doze, the scene copy of the
    /// body.
    fn body_tick(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        at: Instant,
        t_end: Instant,
        began: &[ActorId],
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
        // The outside env samples the terrain and the sun: read once, and only for a scene without a
        // point of its own (`body_env_in`).
        let outside = match run.scene.env {
            Some(_) => we_contracts::body::BodyEnv::default(),
            None => {
                let (env, ground) =
                    we_sim::sky::outside_body_env_ground(&self.st, &self.or, run.site, at);
                // Outdoors that ground is the scene's: what is undecided in it is a gap, as in
                // `refresh_env`.
                if let Some(g) = ground.filter(|_| run.scene.light == Light::Outdoor) {
                    self.ground_gaps(&g);
                }
                env
            }
        };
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
        let cast: Vec<ActorId> = run
            .scene
            .actors
            .values()
            .filter(|x| x.pos.is_some() || began.contains(&x.id))
            .map(|x| x.id)
            .collect();
        let mut cues: Vec<(ActorId, String, Option<String>)> = Vec::new();
        let mut unfit: Vec<String> = Vec::new();
        for a in &cast {
            let Some(pid) = a.person() else { continue };
            let ctx0 = self.st.step_ctx(pid, at);
            let ctx = self.st.step_ctx(pid, t_end);
            let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
                continue;
            };
            let env = body_env_in(&run.scene, b, || outside.clone());
            let verb = verb_of.get(a).map(String::as_str);
            let extra_heat = run.scene.actors.get(a).map_or(0.0, |x| x.extra_heat_w);
            let bound = run.scene.actors.get(a).is_some_and(|x| x.bound);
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
            let mut evs = Vec::new();
            catch_up_body(p, at, &env, &ctx0, &params, &mut evs);
            let dt = t_end.since(p.cursor.max(at)).as_seconds_f64();
            let Some(b) = p.body.as_mut() else { continue };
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
            unfit.extend(we_sim::daily::wound_row_gap(*a, b));
            p.cursor = p.cursor.max(t_end);
            // The scene copy follows the body (w3 3.15: the body owns blood and consciousness).
            if let Some(x) = run.scene.actors.get_mut(a) {
                follow_body(x, b, !fighting.contains(a) || water);
            }
            cues.extend(evs.iter().map(|e| body_cue_row(*a, e)));
        }
        // A wound outside the schema is a gap of the world (w1 3.15 c), as in the daily tick, which
        // leaves the bodies held by a scene alone.
        for about in unfit {
            self.gap(we_sim::daily::WOUND_ROW_GAP, about);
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
    /// stand at their last daily step, so their sleep is asked of the instant, read on the clock of each
    /// body (`Person::body_min`), not of the minute the body stands at.
    fn awake_next_door(&self, run: &SceneRun, at: Instant) -> u32 {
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
                                        .zip(x.body_min(at))
                                        .is_some_and(|(b, t)| !b.needs.sleep.asleep_at(t))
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
    /// drawn from the scene stream). Every present person hears the sounds. Only rain is
    /// heard: snow falls without a sound, and so does the trace of rain in a snowfall
    /// (`we_sim::sky::wetting_rain`).
    pub(crate) fn ambient(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        at: Instant,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        let site = run.site;
        let rain = we_sim::sky::outside_weather(&self.st, &self.or, site, at)
            .map(|w| we_sim::sky::wetting_rain(&w) >= stage::RAIN_HEARD_MM_H);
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

    /// Speech of a moment (w3 3.11): budget, truncation, dedupe, audibility. Returns the volume he
    /// spoke at, which is `volume` or the loudest his body manages; None when he had no breath for a
    /// word.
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
    ) -> Option<Volume> {
        let (budget, volume) = self.voice(speaker, run.spec.step_seconds(), volume);
        // Words addressed to a visitor at the door reach him through it (w3 8.8): he comes in.
        // A loud call with no addressee reaches every visitor waiting there.
        let loud_call = act == SpeechAct::Call && volume >= Volume::Loud && to.is_none();
        let at_door: Vec<ActorId> = run.at_door.keys().copied().collect();
        for v in at_door {
            if (to == Some(v) && volume >= Volume::Normal) || loud_call {
                run.called.insert(v);
            }
        }
        let Some((kept, cut)) = stage::fit_speech(&text.0, budget, self.cfg.scene.say_over) else {
            self.emit(WorldEvent::MoveFailed {
                scene: id,
                actor: speaker,
                cause: "speech.no_breath".into(),
            });
            return None;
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
            return Some(volume);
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
        Some(volume)
    }

    /// What the body of `a` makes of words meant at `volume` (w3 3.11, we-body speech budget): the
    /// syllables he can say in `seconds`, and the volume he reaches, `<= budget.max_volume`. Who has
    /// no voice or no body has 0 syllables.
    fn voice(&self, a: ActorId, seconds: f64, volume: Volume) -> (u32, Volume) {
        let budget = a.person().and_then(|pid| {
            let b = self.st.people.get(pid)?.body.as_ref()?;
            let ctx = self.st.step_ctx(pid, self.st.now);
            Some(b.speech_budget(seconds, volume, &ctx, &self.or.body))
        });
        match budget.and_then(|b| Some((b.syllables, b.max_volume?))) {
            Some((syllables, max)) => (syllables, volume.min(max)),
            None => (0, volume),
        }
    }

    /// Syllables a person can say in `seconds` at `volume` (we-body speech budget).
    pub(crate) fn speech_budget(&self, pid: PersonId, seconds: f64, volume: Volume) -> u32 {
        self.voice(ActorId::Person(pid), seconds, volume).0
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
    /// (`society::leave`). The fight of the scene has to know before (`fight::leave`), of everybody who
    /// leaves in the moment at once. The world acts for them from here on.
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
    /// scene: a person can bring it into the scene, and nothing interrupts them while the scene
    /// holds them. So call it after `release`, with everybody released.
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

    /// Moves the attack records of the scene's fight moments into the world's ledger (p6 8.1), so a
    /// saved and reopened world holds them. Run after every resolved moment, and at the close before
    /// the queued effects are applied: a moment that failed after its fight was resolved still gives
    /// its wounds to the world. A record that clashes with a kept one under the same id is refused by
    /// the ledger and recorded as a gap. The gap log keeps one row per subject, so the subject names the
    /// scene key, the blow and the digest of the refused record: each refused record has its own row.
    ///
    /// The id comes from the dice key of the blow: world seed, scene key (w3 3.2), own or free strike,
    /// moment, attacker and defender. The keys of automatic fights differ by minute and first person,
    /// but `open_scene` does not refuse a key that an earlier scene had: a second fight of the same
    /// people under it repeats the dice and the ids, and its differing records end as that gap.
    pub(crate) fn keep_attacks(&mut self, scene: &mut we_links::scene::Scene) {
        let moment = std::mem::take(&mut scene.attacks);
        for rec in moment.iter() {
            if let Err(e) = self.st.attacks.insert(rec.clone()) {
                let (id, by, on) = (rec.id(), rec.attacker(), rec.defender());
                let about = format!("{}: {id} {by} -> {on} {}: {e}", scene.key, rec.digest());
                self.gap("world.scene.attack_ledger", about);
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
        self.keep_attacks(&mut run.scene);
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

/// \[NEW\] The link actions that are speech (w2 3.9): the act, the line voiced when the actor gives
/// no words of his own (like [`stage::act_line`], it only fills the text slot) and the volume.
/// None = the action is no speech.
fn link_words(action: ActionId) -> Option<(SpeechAct, &'static str, Volume)> {
    Some(match action {
        ActionId::Order => (
            SpeechAct::Order,
            stage::act_line(SpeechAct::Order),
            Volume::Normal,
        ),
        ActionId::Hearten => (SpeechAct::Statement, "Take heart!", Volume::Loud),
        ActionId::Hold => (SpeechAct::Order, "Hold fast!", Volume::Loud),
        ActionId::Charge => (SpeechAct::Order, "Charge!", Volume::Loud),
        ActionId::Incite => (SpeechAct::Request, "Rise with me!", Volume::Loud),
        ActionId::Intimidate => (
            SpeechAct::Threat,
            stage::act_line(SpeechAct::Threat),
            Volume::Loud,
        ),
        _ => return None,
    })
}

/// The scene copy of an actor follows his world body (w3 3.15: the body owns blood and
/// consciousness). `posture`: the body's posture too; that of a fighter on land is the fight's.
fn follow_body(x: &mut SceneActor, b: &we_body::body::Body, posture: bool) {
    x.alive = x.alive && b.vit.alive;
    x.asleep = b.asleep();
    x.unconscious = b.vit.loc_cause.is_some();
    if b.pain.is_finite() {
        x.pain = we_body::pain::pain01(b.pain);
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
    let (kind, cause) = body_event_codes(e);
    (a, kind, cause)
}


/// The outcome row of a controller's move for the scene log. `undone`: his free act came to nothing.
fn log_outcome(v: &OutcomeView, undone: bool) -> Outcome {
    let done = !undone
        && matches!(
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
        "heatstroke" => Some(D::Heatstroke),
        "hypothermia" => Some(D::Hypothermia),
        "shock" if wounded => Some(D::Wound),
        "shock" => Some(D::BloodLoss),
        _ => None,
    }
}

/// The causes of death the fight rows of a moment tell, by the one who died: the `died` rows with the
/// cause the fight gave, and the `drowned` rows. The first cause told stands; a `died` row without a
/// cause tells none. The deaths of the other links (hazards) are no fight's (`link_death_code`).
fn fight_causes(events: &[we_links::scene::SceneEvent]) -> BTreeMap<ActorId, String> {
    use we_links::scene::SceneEventKind;
    let mut out = BTreeMap::new();
    for ev in events {
        let cause = match &ev.kind {
            SceneEventKind::Fight { code, cause, .. } if code == we_fight::Code::Died.key() => {
                cause.clone()
            }
            SceneEventKind::Fight { code, .. } if code == we_fight::Code::Drowned.key() => {
                Some(kind_code(&we_body::types::DeathCause::Drowning))
            }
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

/// A bare world and a scene in it, for the tests of the scene modules.
#[cfg(test)]
pub(crate) mod fixture {
    use super::*;
    use crate::config::EngineConfig;
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::keys::SideId;
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;

    /// A bare world of `persons` people, its configuration changed by `f`.
    pub(crate) fn bare(
        seed: u64,
        persons: u32,
        f: impl FnOnce(&mut EngineConfig),
    ) -> Engine<MemStore> {
        let mut s: GenesisSpec = serde_json::from_str("{}").unwrap();
        s.persons = persons;
        let mut cfg = EngineConfig::bare();
        f(&mut cfg);
        Engine::genesis(WorldSeed(seed), &s, cfg, MemStore::new()).unwrap()
    }

    /// The living people with a body, by id.
    pub(crate) fn people(e: &Engine<MemStore>) -> Vec<PersonId> {
        e.st.people
            .iter()
            .filter(|(_, p)| p.core.alive && p.body.is_some())
            .map(|(p, _)| p)
            .collect()
    }

    /// A leg wound that carries nobody (severity 5) and does not bleed.
    pub(crate) fn lame_leg(e: &mut Engine<MemStore>, who: PersonId) {
        let now = e.st.now;
        let body = e.st.people.get_mut(who).and_then(|x| x.body.as_mut());
        body.unwrap().wounds.push(we_body::types::Wound::new(
            we_core::id::WoundId(1),
            we_core::scale::BodyPart::LeftLeg,
            we_contracts::scales::WoundKind::Cut,
            5,
            0.0,
            now,
        ));
    }

    /// Opens a scene of the cast (with sides) where its first member is, in steps of 6 s.
    pub(crate) fn open(
        e: &mut Engine<MemStore>,
        kind: SceneKind,
        cast: &[(PersonId, Option<u64>)],
    ) -> SceneId {
        open_with_step(e, kind, cast, 6)
    }

    /// `open` with steps of `step_s` seconds.
    pub(crate) fn open_with_step(
        e: &mut Engine<MemStore>,
        kind: SceneKind,
        cast: &[(PersonId, Option<u64>)],
        step_s: i64,
    ) -> SceneId {
        let first = ActorId::Person(cast[0].0);
        let place = e.st.whereabouts.place_of(first).unwrap();
        for (p, _) in cast {
            assert!(crate::engine::put(&mut e.st, ActorId::Person(*p), place));
        }
        let spec = SceneSpec {
            key: SceneKey::new(format!("t.{}", kind_code(&kind))).unwrap(),
            kind,
            place,
            start: e.st.now,
            step: Span::seconds(step_s),
            cast: cast
                .iter()
                .map(|(p, side)| CastRole {
                    actor: ActorId::Person(*p),
                    tier: CastTier::Lead,
                    side: side.map(SideId),
                    group: None,
                    at_m: None,
                    face_deg: None,
                })
                .collect(),
            ends: Vec::new(),
            max_moments: 20,
            beats: Vec::new(),
        };
        e.open_scene(spec).unwrap()
    }
}

#[cfg(test)]
mod body_wiring_tests {
    use super::fixture::{bare, lame_leg, open, people};
    use super::*;
    use crate::control::Pending;
    use we_body::types::{BodyEvent, BodyEventKind, Cause};
    use we_contracts::scales::{Posture, Surface};
    use we_core::record::MemStore;

    /// A bare world with rain falling (mud from 5 mm in the ground's window) and a scene of two
    /// people on the street (or in the home of the first), taken out of the engine as in the moment
    /// loop; the first is about 30 (the person nearest that age), stands and carries nothing.
    fn rainy_scene(on_street: bool) -> (Engine<MemStore>, SceneRun, ActorId) {
        let mut e = bare(65, 3, |c| c.bare_weather.as_mut().unwrap().precip_mm_h = 3.0);
        e.or.cfg.mud_rain_mm = Some(5.0);
        let mut cast = people(&e);
        let off = |p: &PersonId| {
            let body = e.st.people.get(*p).and_then(|x| x.body.as_ref());
            (body.unwrap().profile.age - 30.0).abs()
        };
        cast.sort_by(|a, b| off(a).total_cmp(&off(b)).then(a.cmp(b)));
        let me = ActorId::Person(cast[0]);
        let graph = e.graphs.values().find(|g| g.home_of.contains_key(&cast[0])).unwrap();
        let place = if on_street { graph.street } else { graph.home_of[&cast[0]] };
        assert!(crate::engine::put(&mut e.st, me, place));
        let id = open(&mut e, SceneKind::Daily, &[(cast[0], None), (cast[1], None)]);
        let mut run = e.scenes.remove(&id).unwrap();
        assert_eq!(run.scene.light == Light::Outdoor, on_street);
        let p = e.st.people.get_mut(cast[0]).unwrap();
        p.ext.gear.clear();
        p.body.as_mut().unwrap().posture = Posture::Stand;
        run.scene.actors.get_mut(&me).unwrap().posture = Posture::Stand;
        (e, run, me)
    }

    fn act(verb: &str) -> Pending {
        Pending {
            kind: MenuKind::World {
                verb: verb.into(),
                target: None,
            },
            say: None,
            to: None,
        }
    }

    /// s06 3.23: a draw and a stow in a scene take the hands of the world's body: cold ones are slower.
    #[test]
    fn cold_hands_draw_and_stow_slower_in_a_scene() {
        const KNIFE: ItemId = ItemId(1_000_000);
        // The seconds of the action, by the body table and by the scene.
        let seconds = |action: ActionId, exposure: f64| -> (f64, f64) {
            let (mut e, mut run, me) = rainy_scene(false);
            let pid = me.person().unwrap();
            let body = e.st.people.get_mut(pid).unwrap().body.as_mut().unwrap();
            body.thermal.hand_exposure = exposure;
            let mut knife = SceneItem::new(KNIFE, "knife", ItemKind::Weapon, 0.3);
            knife.holder = Some(me);
            knife.slot = Some(PersonSlot::Bag);
            let x = run.scene.actors.get_mut(&me).unwrap();
            x.hands = vec![None, None];
            if action == ActionId::Stow {
                knife.slot = Some(PersonSlot::Hand);
                x.hands[0] = Some(KNIFE);
                run.scene.touch.origin.insert(KNIFE, PersonSlot::Bag);
            }
            run.scene.items.insert(KNIFE, knife);
            let at = run.next_time();
            let ctx = e.st.step_ctx(pid, at);
            let body = e.st.people.get(pid).unwrap().body.as_ref().unwrap();
            let ground = we_body::locomotion::MoveEnv::default();
            let view = body.timing_view(0.0, &ground, 240.0, &ctx, &e.or.body);
            let key = if action == ActionId::Stow { "stow:bag" } else { "draw:bag" };
            let table = we_body::timing::item_seconds(key, &view, &e.or.body).unwrap();
            let id = run.id;
            let knife = Target::Item(KNIFE);
            let r = e.apply_link(&mut run, id, me, action, &knife, None, &mut Vec::new());
            assert!(!r.unwrap().refused, "{action:?}");
            // Longer than a moment of 6 s: the rest is what the hands still have to do.
            let left = run.scene.touch.hand[&KNIFE].ready_s.unwrap();
            (table, left + run.scene.step_s)
        };
        for action in [ActionId::Draw, ActionId::Stow] {
            let (warm_table, warm) = seconds(action, 0.0);
            let (cold_table, cold) = seconds(action, 1.0);
            assert!((warm - warm_table).abs() < 1e-9, "{action:?}: {warm}, not {warm_table}");
            assert!((cold - cold_table).abs() < 1e-9, "{action:?}: {cold}, not {cold_table}");
            assert!(warm >= 8.0 && cold > 1.5 * warm, "{action:?}: {warm} -> {cold}");
        }
    }

    /// `Engine::pending_seconds` with the outside read for this act alone.
    fn act_seconds(
        e: &Engine<MemStore>,
        run: &SceneRun,
        a: ActorId,
        p: &Pending,
        at: Instant,
    ) -> f64 {
        e.pending_seconds(run, a, p, at, || {
            we_sim::sky::outside_body_env(&e.st, &e.or, run.site, at)
        })
    }

    /// Level dry ground in daylight at the scene's own point.
    fn dry_day(run: &mut SceneRun) {
        let point = run.scene.env.as_mut().expect("a bare scene has an env");
        point.lux = 1000.0;
        point.ground.slope_deg = 0.0;
        point.ground.surface = Surface::Dry;
    }

    /// The body tick of the next moment, in which nobody does anything.
    fn idle_tick(e: &mut Engine<MemStore>, run: &mut SceneRun) {
        let (id, at, began) = (run.id, run.next_time(), run.scene.present());
        e.body_tick(
            run,
            id,
            at,
            at.saturating_add(Span::seconds(6)),
            &began,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &Moves::new(),
            &BTreeMap::new(),
            &mut BTreeMap::new(),
        );
    }

    #[test]
    fn a_step_is_timed_on_the_scene_ground_or_else_on_the_ground_outside() {
        let (mut e, mut run, me) = rainy_scene(true);
        let at = run.next_time();
        let step = act("step");
        dry_day(&mut run);
        let dry = act_seconds(&e, &run, me, &step, at);
        assert!(dry > 0.0 && dry < 60.0, "{dry}");
        // Without a point of its own the scene lies on the ground outside: mud in this rain.
        run.scene.env = None;
        let mud = act_seconds(&e, &run, me, &step, at);
        assert!(mud > dry && mud < 60.0, "{mud} vs {dry}");
        // Without the owner's threshold the same rain makes no mud (s01 3.9).
        e.or.cfg.mud_rain_mm = None;
        let undecided = act_seconds(&e, &run, me, &step, at);
        assert!(undecided < mud, "{undecided} vs {mud}");
        // Without weather nothing is known of the ground: no mud is made up.
        e.or.weather = None;
        assert_eq!(act_seconds(&e, &run, me, &step, at), undecided);
    }

    #[test]
    fn a_body_tick_on_the_undecided_ground_outside_is_a_gap() {
        for on_street in [true, false] {
            let (mut e, mut run, _) = rainy_scene(on_street);
            e.or.cfg.mud_rain_mm = None;
            run.scene.env = None;
            let seen = |e: &Engine<MemStore>| {
                e.st.gaps.seen().any(|(c, about)| {
                    c.as_str() == we_sim::sky::MUD_GAP && about == Some(crate::upkeep::MUD_ABOUT)
                })
            };
            assert!(!seen(&e), "the scene opened with a threshold");
            idle_tick(&mut e, &mut run);
            assert_eq!(seen(&e), on_street, "the mud outside is not on the floor of a room");
        }
    }

    #[test]
    fn a_body_tick_in_frost_leaves_the_snow_outside_undecided() {
        for (on_street, air_c, want) in [(true, -10.0, true), (false, -10.0, false), (true, 10.0, false)] {
            let (mut e, mut run, _) = rainy_scene(on_street);
            let dry = we_sim::oracles::WeatherSample {
                air_c,
                rh: 0.6,
                wind_m_s: 1.0,
                cloud: 0.4,
                precip_mm_h: 0.0,
                snow_mm_h: 0.0,
                fog: false,
            };
            e.or.weather = Some(std::sync::Arc::new(crate::genesis::ConstWeather(dry)));
            run.scene.env = None;
            let seen = |e: &Engine<MemStore>| {
                e.st.gaps.seen().any(|(c, about)| {
                    c.as_str() == we_sim::sky::SNOW_GAP && about == Some(crate::upkeep::SNOW_ABOUT)
                })
            };
            assert!(!seen(&e), "the scene opened in the rain");
            idle_tick(&mut e, &mut run);
            assert_eq!(seen(&e), want, "street {on_street}, {air_c} C");
        }
    }

    /// Without weather the known slope of the site still slows a scene on it.
    #[test]
    fn a_street_on_a_hill_without_weather_keeps_its_slope() {
        use we_core::id::WorldSeed;
        let (mut e, mut run, me) = rainy_scene(true);
        let at = run.next_time();
        run.scene.env = None;
        e.or.weather = None;
        let walk = |e: &Engine<MemStore>, run: &mut SceneRun| {
            e.load_speeds(&mut run.scene, run.site, at);
            run.scene.actors[&me].walk_ms.unwrap()
        };
        let level = walk(&e, &mut run);
        let cosmos = we_cosmos::PlanetCosmosService::new(we_cosmos::CosmosConfig {
            subdiv: 2,
            planet_cache: 2,
            card_cache: 256,
            ..we_cosmos::CosmosConfig::default()
        })
        .expect("cosmos");
        let genesis = cosmos
            .try_genesis_world(WorldSeed(1), &we_contracts::genesis::GenesisSpec::default())
            .expect("a genesis planet");
        let model = std::sync::Arc::new(we_cosmos::assemble(&cosmos, &genesis).expect("model"));
        let planet = &model.planet;
        let (lat, lon) = (0..planet.n_cells() as u32)
            .filter_map(|i| planet.cell(i).ok())
            .filter(|c| c.land)
            .map(|c| (c.lat, c.lon))
            .find(|&(lat, lon)| planet.gradient(lat, lon, 1.0).is_ok_and(|g| g.slope_deg > 0.0))
            .expect("sloping land");
        let site = e.st.sites.get_mut(run.site).unwrap();
        (site.lat, site.lon) = (lat, lon);
        e.or.model = Some(model);
        let hill = walk(&e, &mut run);
        assert!(hill > 0.0 && hill < level, "{hill} vs {level}");
    }

    /// A fight opens on the ground and in the light the scene is walked in: one rule for both.
    #[test]
    fn a_fight_moves_on_the_ground_the_scene_is_walked_on() {
        for on_street in [true, false] {
            let (e, mut run, me) = rainy_scene(on_street);
            for (slope_deg, surface) in [(0.0, Surface::Dry), (12.0, Surface::Dry), (0.0, Surface::Mud)] {
                dry_day(&mut run);
                let ground = &mut run.scene.env.as_mut().unwrap().ground;
                (ground.slope_deg, ground.surface) = (slope_deg, surface);
                let b = e.st.people.get(me.person().unwrap()).unwrap().body.as_ref().unwrap();
                let walked = ground_in(&run.scene, b, || unreachable!("the scene has a point"));
                let fought = we_links::fight::ScenePorts::of(&run.scene).ground;
                assert_eq!(fought, walked, "street {on_street}");
                let floor = walked.ground == we_body::locomotion::Ground::Floor;
                assert_eq!(floor, !on_street && surface == Surface::Dry);
            }
        }
    }

    #[test]
    fn the_light_and_the_gear_set_the_speeds_of_the_cast() {
        let (mut e, mut run, me) = rainy_scene(true);
        let at = run.next_time();
        let speeds = |e: &Engine<MemStore>, run: &mut SceneRun| {
            e.load_speeds(&mut run.scene, run.site, at);
            let a = &run.scene.actors[&me];
            [a.walk_ms.unwrap(), a.run_ms.unwrap()]
        };
        dry_day(&mut run);
        let day = speeds(&e, &mut run);
        run.scene.env.as_mut().unwrap().lux = 0.5;
        let night = speeds(&e, &mut run);
        dry_day(&mut run);
        let p = e.st.people.get_mut(me.person().unwrap()).unwrap();
        p.ext.gear.insert("mail".into(), 3);
        let loaded = speeds(&e, &mut run);
        for i in 0..2 {
            assert!(night[i] > 0.0 && night[i] < day[i], "{night:?} vs {day:?}");
            assert!(loaded[i] > 0.0 && loaded[i] < day[i], "{loaded:?} vs {day:?}");
        }
    }

    /// A scene in the home of the first of two people, each with a controller.
    fn driven_scene() -> (Engine<MemStore>, SceneId, [(ActorId, we_contracts::keys::ControllerId); 2]) {
        let (mut e, run, me) = rainy_scene(false);
        let other = run.scene.actors.keys().copied().find(|a| *a != me).unwrap();
        let id = run.id;
        e.scenes.insert(id, run);
        let driven = [me, other].map(|a| {
            let who = a.person().unwrap();
            (a, e.attach(who, crate::control::ControlMode::External).unwrap())
        });
        for (a, _) in driven {
            assert!(e.scenes[&id].scene.actors[&a].able(), "{a:?}");
        }
        (e, id, driven)
    }

    /// All of `who` pick the way to the street in the same moment, which is then resolved.
    /// Returns the causes of the moves that failed.
    fn leave_together(
        e: &mut Engine<MemStore>,
        id: SceneId,
        who: &[(ActorId, we_contracts::keys::ControllerId)],
    ) -> BTreeMap<ActorId, String> {
        let to = e.graphs[&e.scenes[&id].site].street;
        for (_, c) in who {
            e.sessions.get_mut(c).unwrap().pending = Some(Pending {
                kind: MenuKind::Leave { to },
                say: None,
                to: None,
            });
        }
        e.resolve_moment(id).unwrap();
        e.commit_input().unwrap();
        let events = e.god().events_of::<WorldEvent>().unwrap();
        events
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::MoveFailed { actor, cause, .. } => Some((actor, cause)),
                _ => None,
            })
            .collect()
    }

    /// Who cannot walk stays in the scene he wants to leave, and is told so (DECISIONS.md 54).
    #[test]
    fn who_cannot_walk_does_not_leave_the_scene() {
        use crate::control::ControlMode;
        for lame in [false, true] {
            let mut e = bare(65, 3, |_| {});
            let p = people(&e);
            let me = ActorId::Person(p[0]);
            let c = e.attach(p[0], ControlMode::External).unwrap();
            if lame {
                lame_leg(&mut e, p[0]);
            }
            let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
            let here = e.st.whereabouts.place_of(me);
            e.run_until_decision(Span::minutes(30)).unwrap();
            e.observe(c).unwrap();
            let leave = e.sessions[&c]
                .menu
                .iter()
                .find(|m| matches!(m.kind, MenuKind::Leave { .. }))
                .expect("an exit")
                .id;
            e.submit(c, we_contracts::control::Intent::pick(leave)).unwrap();
            assert_eq!(e.st.whereabouts.place_of(me) == here, lame);
            assert_eq!(e.st.people.get(p[0]).unwrap().scene_held, lame.then_some(id));
            let failed = e.god().events_of::<WorldEvent>().unwrap().into_iter().any(|w| {
                matches!(w, WorldEvent::MoveFailed { actor, cause, .. } if actor == me && cause == "exit.cannot_walk")
            });
            assert_eq!(failed, lame);
            let refused = e.sessions[&c].inbox.results.iter().any(|v| {
                v.verb.as_str() == "leave"
                    && v.feel == Feel::Refused
                    && v.refusal == Some(RefuseReason::BodyPosture)
            });
            assert_eq!(refused, lame);
            if lame {
                // He is still in the scene with all his body: seen, stepped and asked again.
                let run = &e.scenes[&id];
                assert!(run.scene.actors[&me].pos.is_some());
                assert!(run.scene.present().contains(&me));
                let next = run.next_time();
                assert_eq!(e.st.people.get(p[0]).unwrap().cursor, next, "his body lived the moment");
                e.run_until_decision(Span::minutes(1)).unwrap();
                assert!(e.waiting().contains(&c), "his next decision is awaited");
            }
        }
    }

    /// Refused the exit, a person the scene does not turn on is no ghost in it: he keeps his place on
    /// the arena, is present and can act.
    #[test]
    fn who_cannot_walk_and_is_not_the_lead_stays_on_the_arena() {
        let (mut e, id, [lead, other]) = driven_scene();
        assert_eq!(e.scenes[&id].spec.cast[0].actor, lead.0);
        lame_leg(&mut e, other.0.person().unwrap());
        let failed = leave_together(&mut e, id, &[other]);
        assert_eq!(failed.get(&other.0).map(String::as_str), Some("exit.cannot_walk"));
        assert_eq!(e.st.people.get(other.0.person().unwrap()).unwrap().scene_held, Some(id));
        let s = &e.scenes[&id].scene;
        assert!(s.actors[&other.0].pos.is_some());
        assert!(!s.space.exited.contains(&other.0), "the door did not count him");
        assert!(s.present().contains(&other.0) && s.actors[&other.0].able());
    }

    /// The water a sound person cannot swim in is not a leg that carries nobody.
    #[test]
    fn who_cannot_swim_leaves_deep_water_and_who_cannot_walk_does_not() {
        use we_contracts::keys::PropKey;
        for lame in [false, true] {
            let (mut e, id, [me, _]) = driven_scene();
            let who = me.0.person().unwrap();
            e.st.people.get_mut(who).and_then(|x| x.body.as_mut()).unwrap().profile.swim = 0.0;
            if lame {
                lame_leg(&mut e, who);
            }
            let mut run = e.scenes.remove(&id).unwrap();
            run.scene.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt {
                depth_m: 3.0,
                flow_ms: 0.0,
                flow_to: Some(we_core::units::Compass::new(0.0)),
                temp_c: Some(18.0),
                temp_gap: None,
                temp_hours_needed: None,
                bottom: PropKey::new("sand").unwrap(),
                kind: PropKey::new("lake").unwrap(),
                wade: we_contracts::scales::WadeLevel::Swim,
                lake_depth_m: None,
                temp_window_full: true,
            });
            let at = run.next_time();
            e.load_speeds(&mut run.scene, run.site, at);
            assert_eq!(run.scene.actors[&me.0].walk_ms, Some(0.0), "he does not swim");
            e.scenes.insert(id, run);
            let failed = leave_together(&mut e, id, &[me]);
            assert_eq!(e.st.people.get(who).unwrap().scene_held, lame.then_some(id));
            assert_eq!(
                failed.get(&me.0).map(String::as_str),
                lame.then_some("exit.cannot_walk")
            );
        }
    }

    /// Who never goes through the door does not hold it against the others.
    #[test]
    fn who_cannot_walk_does_not_hold_the_door_against_a_healthy_leaver() {
        let (mut e, id, [me, other]) = driven_scene();
        lame_leg(&mut e, me.0.person().unwrap());
        let failed = leave_together(&mut e, id, &[me, other]);
        let want = BTreeMap::from([(me.0, "exit.cannot_walk".to_string())]);
        assert_eq!(failed, want);
        let held = |a: ActorId| e.st.people.get(a.person().unwrap()).unwrap().scene_held;
        assert_eq!((held(me.0), held(other.0)), (Some(id), None));
    }

    /// Who faints in the moment he chose to leave does not walk out (DECISIONS.md 68): he lies where he
    /// stood, in the scene and in the world, and is told that he got nowhere. The faint comes from the
    /// body, after the links had let him through the door. With a little more blood in him he is gone.
    #[test]
    fn who_faints_in_the_moment_of_leaving_stays() {
        use we_body::bleeding::FAINT_SHARE;
        use we_body::types::{LocCause, Wound};
        use we_contracts::scales::WoundKind;
        use we_core::scale::BodyPart;
        // The wound takes 60 ml in the moment of 6 s.
        for (short_l, faints) in [(0.03, true), (0.3, false)] {
            let (mut e, id, [me, other]) = driven_scene();
            // Nobody presses on his wound.
            e.sessions.get_mut(&other.1).unwrap().pending = Some(Pending { kind: MenuKind::Wait, say: None, to: None });
            let who = me.0.person().unwrap();
            let here = e.st.whereabouts.place_of(me.0).unwrap();
            let now = e.st.now;
            let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
            b.blood.lost_l = FAINT_SHARE * b.blood_volume_l() - short_l;
            b.wounds.push(Wound::new(we_core::id::WoundId(1), BodyPart::LeftArm, WoundKind::Cut, 5, 600.0, now));
            assert!(!e.cannot_walk(me.0, now), "his legs carry him");
            let end = e.scenes[&id].time_of(1);
            let failed = leave_together(&mut e, id, &[me]);
            assert_eq!(e.st.people.get(who).unwrap().cursor, end, "his body lived the moment");
            let body = e.st.people.get(who).unwrap().body.as_ref().unwrap();
            assert_eq!(body.vit.loc_cause, faints.then_some(LocCause::BloodLoss), "the set-up");
            assert_eq!(e.st.people.get(who).unwrap().scene_held, faints.then_some(id));
            assert_eq!(e.st.whereabouts.place_of(me.0) == Some(here), faints);
            assert_eq!(failed.get(&me.0).map(String::as_str), faints.then_some("exit.senseless"));
            let left = e.god().events_of::<WorldEvent>().unwrap().into_iter().any(|w| matches!(w, WorldEvent::ActorLeft { actor, .. } if actor == me.0));
            assert_eq!(left, !faints);
            if faints {
                let s = &e.scenes[&id].scene;
                assert!(s.pos(me.0).is_some() && !s.space.exited.contains(&me.0), "he lies on the arena");
                let view = e.sessions[&me.1].inbox.results.last().expect("a view");
                assert_eq!((view.verb.as_str(), view.feel, view.refusal), ("leave", Feel::Stopped, None));
            }
        }
    }

    /// w3 3.12.4: who runs off the arena lives the moment he runs in, though he is gone from it before the
    /// bodies are stepped. The scene still holds him, but the moments after it are not his.
    #[test]
    fn who_runs_off_the_arena_lives_that_moment_and_no_later_one() {
        let (mut e, id, [me, other]) = driven_scene();
        let run = e.scenes.get_mut(&id).unwrap();
        let end = run.time_of(1);
        let edge = we_core::geo::Xy { x: 0.1, y: run.scene.side_m / 2.0 };
        run.scene.set_pos(other.0, edge);
        run.scene.actors.get_mut(&other.0).unwrap().run_ms = Some(3.0);
        for next in ["flee", "wait"] {
            for (c, verb) in [(me.1, "wait"), (other.1, next)] {
                e.sessions.get_mut(&c).unwrap().pending = Some(act(verb));
            }
            e.resolve_moment(id).unwrap();
            assert_eq!(e.scenes[&id].scene.present(), vec![me.0], "{next}: he is off the arena");
            let p = e.st.people.get(other.0.person().unwrap()).unwrap();
            assert_eq!((p.scene_held, p.cursor), (Some(id), end), "{next}");
        }
    }

    /// Two at once are more than the door of a home lets through in a moment: they stay and are told.
    #[test]
    fn who_is_held_at_the_exit_stays_and_is_told() {
        let (mut e, id, driven) = driven_scene();
        let failed = leave_together(&mut e, id, &driven);
        for (a, c) in driven {
            assert_eq!(failed.get(&a).map(String::as_str), Some("exit.held"));
            assert_eq!(e.st.people.get(a.person().unwrap()).unwrap().scene_held, Some(id));
            assert!(e.scenes[&id].scene.present().contains(&a));
            let told: Vec<&OutcomeView> = e.sessions[&c]
                .inbox
                .results
                .iter()
                .filter(|v| v.verb.as_str() == "leave")
                .collect();
            assert_eq!(told.len(), 1, "{told:?}");
            assert_eq!((told[0].feel, told[0].refusal), (Feel::Stopped, None));
        }
    }

    /// A free act that was refused is no deed for the links: who was refused the flight stands where
    /// he would have stood waiting.
    #[test]
    fn a_refused_free_flight_moves_nobody() {
        let after = |kind: MenuKind| {
            let (mut e, id, [me, _]) = driven_scene();
            e.sessions.get_mut(&me.1).unwrap().pending = Some(Pending {
                kind,
                say: None,
                to: None,
            });
            e.resolve_moment(id).unwrap();
            e.commit_input().unwrap();
            let refused = e.god().events_of::<WorldEvent>().unwrap().into_iter().any(|w| {
                matches!(w, WorldEvent::MoveFailed { actor, cause, .. } if actor == me.0 && cause == "act.refused")
            });
            let x = &e.scenes[&id].scene.actors[&me.0];
            assert!(x.run_ms.is_some_and(|v| v > 0.0), "he could run: {:?}", x.run_ms);
            (refused, x.pos)
        };
        let flee = MenuKind::Free {
            frame: we_contracts::control::Frame {
                class: we_contracts::keys::ClassId::new("flee").unwrap(),
                roles: BTreeMap::new(),
                amount: None,
            },
        };
        let (refused, stands) = after(flee);
        assert!(refused, "no class of the catalogue is called so");
        assert!(stands.is_some());
        assert_eq!(stands, after(MenuKind::Wait).1);
    }

    /// Who goes up to somebody in a scene stands beside him then and can touch him. Who lies is told that it
    /// is his posture, and who goes up to one who is not on the arena that he does not reach him.
    #[test]
    fn a_free_approach_ends_within_reach() {
        use we_contracts::control::{EntityRef, Frame, Handle};
        for class in ["motion.approach", "motion.walk"] {
            for (hindrance, want) in [
                ("none", (Feel::Done, None)),
                ("lies", (Feel::Refused, Some(RefuseReason::BodyPosture))),
                ("gone", (Feel::Refused, Some(RefuseReason::ThingNoReach))),
            ] {
                let (mut e, id, [me, other]) = driven_scene();
                let h = e.sessions.get_mut(&me.1).unwrap().handle(crate::control::HKey::Actor(other.0));
                let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
                let (from, far) = (we_core::geo::Xy::new(1.0, 1.0), we_core::geo::Xy::new(2.2, 1.0));
                sc.set_pos(me.0, from);
                sc.set_pos(other.0, far);
                match hindrance {
                    "lies" => sc.actors.get_mut(&me.0).unwrap().posture = Posture::LieDown,
                    "gone" => sc.actors.get_mut(&other.0).unwrap().pos = None,
                    _ => {}
                }
                let act = |e: &mut Engine<MemStore>, class: &str| {
                    let patient = EntityRef::Stranger(Handle(h));
                    let frame = Frame {
                        class: we_contracts::keys::ClassId::new(class).unwrap(),
                        roles: [(we_contracts::scales::Role::Patient, patient)].into_iter().collect(),
                        amount: None,
                    };
                    e.sessions.get_mut(&me.1).unwrap().pending = Some(Pending { kind: MenuKind::Free { frame }, say: None, to: None });
                    e.resolve_moment(id).unwrap();
                    let view = e.sessions[&me.1].inbox.results.last().unwrap();
                    (view.feel, view.refusal)
                };
                assert_eq!(act(&mut e, class), want, "{class}, {hindrance}");
                if hindrance != "none" {
                    assert_eq!(e.scenes[&id].scene.pos(me.0), Some(from), "{class}, {hindrance}");
                    continue;
                }
                assert!(e.scenes[&id].scene.dist(me.0, other.0).unwrap() < 0.7, "{class}");
                assert_eq!(act(&mut e, "body_care.embrace").1, None, "{class}: he is in reach");
            }
        }
    }

    /// Who is refused a free act is told why: a way out of the scene is left to the Leave move, and
    /// his body has no say in it; an act his body refuses names the body.
    #[test]
    fn a_refused_free_act_tells_its_cause_and_its_reason() {
        use we_contracts::control::{EntityRef, Frame, Handle};
        use we_contracts::keys::ClassId;
        for (class, cause, refusal) in [
            ("climb", "exit.by_leave", None),
            ("sweep", "act.refused", Some(RefuseReason::BodyDown)),
        ] {
            let (mut e, id, [me, _]) = driven_scene();
            let who = me.0.person().unwrap();
            let here = e.st.whereabouts.place_of(me.0).unwrap();
            let mut roles = BTreeMap::new();
            if class == "climb" {
                let to = e.graphs[&e.scenes[&id].site].neighbours(here)[0].0;
                let s = e.sessions.get_mut(&me.1).unwrap();
                let exit = EntityRef::Place(Handle(s.handle(crate::control::HKey::Place(to))));
                roles.insert(we_contracts::scales::Role::Destination, exit);
            } else {
                roles.insert(we_contracts::scales::Role::Patient, EntityRef::Me);
                // Asleep, though the scene has not seen it yet.
                let body = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
                body.needs.sleep = body.needs.sleep.apply_sleep(body.now_min(), 60.0, None);
            }
            let frame = Frame {
                class: ClassId::new(class).unwrap(),
                roles,
                amount: None,
            };
            e.sessions.get_mut(&me.1).unwrap().pending = Some(Pending {
                kind: MenuKind::Free { frame },
                say: None,
                to: None,
            });
            e.resolve_moment(id).unwrap();
            e.commit_input().unwrap();
            let events = e.god().events_of::<WorldEvent>().unwrap();
            let causes: Vec<String> = events
                .into_iter()
                .filter_map(|w| match w {
                    WorldEvent::MoveFailed { actor, cause, .. } if actor == me.0 => Some(cause),
                    _ => None,
                })
                .collect();
            assert_eq!(causes, [cause], "{class}");
            assert_eq!(e.st.whereabouts.place_of(me.0), Some(here), "{class}");
            let view = e.sessions[&me.1].inbox.results.last().unwrap();
            assert_eq!((view.feel, view.refusal), (Feel::Refused, refusal), "{class}");
        }
    }

    /// The fight moves a person by his body: what the scene walks and runs at, spent effort and a tied
    /// leg included.
    #[test]
    fn the_fight_moves_at_the_speeds_of_the_body() {
        use we_contracts::fight::FightPorts;
        use we_contracts::scales::MoveMode;
        let (mut e, mut run, me) = rainy_scene(true);
        let (pid, at) = (me.person().unwrap(), run.next_time());
        dry_day(&mut run);
        // Walk, run and sprint of the fight, after checking them against the scene.
        let speeds = |e: &Engine<MemStore>, run: &mut SceneRun| {
            e.load_speeds(&mut run.scene, run.site, at);
            let x = &run.scene.actors[&me];
            let ports = we_links::fight::ScenePorts::of(&run.scene);
            let v = [MoveMode::Walk, MoveMode::Run, MoveMode::Sprint]
                .map(|m| ports.move_speed_m_s(&x.sheet, m).value().expect("a known speed"));
            for (fought, walked) in [(v[0], x.walk_ms), (v[1], x.run_ms)] {
                let walked = walked.unwrap();
                assert!((fought - walked).abs() < 1e-9, "fight {fought}, scene {walked}");
            }
            v
        };
        let rested = speeds(&e, &mut run);
        fn body(e: &mut Engine<MemStore>, who: PersonId) -> &mut we_body::body::Body {
            e.st.people.get_mut(who).unwrap().body.as_mut().unwrap()
        }
        let effort = body(&mut e, pid).effort.clone();
        body(&mut e, pid).effort.w_bal_j = 0.0;
        let spent = speeds(&e, &mut run);
        for i in 0..3 {
            assert!(spent[i] > 0.0 && spent[i] < rested[i], "{spent:?} vs {rested:?}");
        }
        body(&mut e, pid).effort = effort;
        let mut tied = we_body::types::Wound::new(
            we_core::id::WoundId(1),
            we_core::scale::BodyPart::LeftLeg,
            we_contracts::scales::WoundKind::Cut,
            2,
            0.0,
            at,
        );
        tied.tourniquet_s = Some(0.0);
        body(&mut e, pid).wounds.push(tied);
        assert_eq!(speeds(&e, &mut run), [0.0; 3]);
    }

    /// requests:REQ-SIM-29: a wound outside the schema does not bleed, so it is no death risk and
    /// opens no scene; a valid one that bleeds does.
    #[test]
    fn an_unfit_wound_opens_no_death_risk_scene() {
        for (severity, opens) in [(9, false), (3, true)] {
            let mut e = bare(65, 2, |_| {});
            let p = people(&e);
            let here = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
            assert!(crate::engine::put(&mut e.st, ActorId::Person(p[1]), here));
            let now = e.st.now;
            let mut w = we_body::types::Wound::new(
                we_core::id::WoundId(1),
                we_core::scale::BodyPart::LeftArm,
                we_contracts::scales::WoundKind::Cut,
                3,
                50.0,
                now,
            );
            (w.severity, w.age_s) = (severity, 10.0);
            e.st.people.get_mut(p[0]).unwrap().body.as_mut().unwrap().wounds.push(w);
            assert!(e.scenes.is_empty());
            e.auto_scenes();
            assert_eq!(!e.scenes.is_empty(), opens, "severity {severity}");
        }
    }

    /// An act refused before it began costs the body what waiting costs: nobody walked, ran or went
    /// up to anyone.
    #[test]
    fn a_refused_act_costs_the_body_what_waiting_costs() {
        use we_links::ids::ActionId;
        // The moment of a lame person who picks this: the causes of his failed moves, then the
        // effort and the food store of his body.
        let after = |pick: &dyn Fn(PlaceId) -> MenuKind| {
            let (mut e, id, [me, _]) = driven_scene();
            let who = me.0.person().unwrap();
            lame_leg(&mut e, who);
            let kind = pick(e.graphs[&e.scenes[&id].site].street);
            e.sessions.get_mut(&me.1).unwrap().pending = Some(Pending {
                kind,
                say: None,
                to: None,
            });
            e.resolve_moment(id).unwrap();
            e.commit_input().unwrap();
            let events = e.god().events_of::<WorldEvent>().unwrap();
            let failed: Vec<String> = events
                .into_iter()
                .filter_map(|w| match w {
                    WorldEvent::MoveFailed { actor, cause, .. } if actor == me.0 => Some(cause),
                    _ => None,
                })
                .collect();
            let body = e.st.people.get(who).unwrap().body.as_ref().unwrap();
            (failed, (body.effort.met, body.needs.reserves.store_kcal))
        };
        let (failed, waited) = after(&|_| MenuKind::Wait);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(Some(waited.0), moment::met_of_verb("wait"));
        let flee = |_: PlaceId| MenuKind::Free {
            frame: we_contracts::control::Frame {
                class: we_contracts::keys::ClassId::new("flee").unwrap(),
                roles: BTreeMap::new(),
                amount: None,
            },
        };
        // Up to nobody: the link refuses it.
        let approach = |_: PlaceId| MenuKind::Link {
            action: ActionId::Approach,
            target: Target::None,
        };
        let picks: [(&str, &dyn Fn(PlaceId) -> MenuKind); 3] = [
            ("leave", &|to| MenuKind::Leave { to }),
            ("flee", &flee),
            ("approach", &approach),
        ];
        for (verb, pick) in picks {
            assert!(moment::met_of_verb(verb) > Some(waited.0), "{verb} is work");
            let (failed, spent) = after(pick);
            assert_eq!(failed.len(), 1, "{verb}: {failed:?}");
            assert_eq!(spent, waited, "{verb}");
        }
    }

    /// A scene without a point of its own reads the weather outside once for its whole cast, and
    /// one with a point not at all.
    #[test]
    fn a_moment_reads_the_ground_outside_once_for_the_cast() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use we_sim::oracles::{WeatherOracle, WeatherSample};
        struct Counted(AtomicU32, WeatherSample);
        impl WeatherOracle for Counted {
            fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Some(self.1)
            }
        }
        for on_street in [true, false] {
            let (mut e, mut run, _) = rainy_scene(on_street);
            assert!(run.scene.actors.len() > 1);
            let sky = std::sync::Arc::new(Counted(AtomicU32::new(0), e.cfg.bare_weather.unwrap()));
            e.or.weather = Some(sky.clone());
            let read = || sky.0.swap(0, Ordering::Relaxed);
            let at = run.next_time();
            e.load_speeds(&mut run.scene, run.site, at);
            idle_tick(&mut e, &mut run);
            assert_eq!(read(), 0, "the scene has its own point");
            run.scene.env = None;
            let env = we_sim::sky::outside_body_env(&e.st, &e.or, run.site, at);
            assert!(env.air_c.is_some());
            let once = read();
            assert!(once > 0);
            e.load_speeds(&mut run.scene, run.site, at);
            assert_eq!(read(), once, "the speeds of the cast");
            idle_tick(&mut e, &mut run);
            assert_eq!(read(), once, "the body tick");
            // The order of the moment: every present person has decided.
            let present = run.scene.present();
            assert!(present.len() > 1);
            let order = |act: Pending| {
                let decided: BTreeMap<ActorId, Pending> =
                    present.iter().map(|a| (*a, act.clone())).collect();
                assert_eq!(e.moment_order(&run, &decided, at).len(), present.len());
                read()
            };
            assert_eq!(order(act("step")), once, "the timed acts of the cast");
            let wait = Pending {
                kind: MenuKind::Wait,
                say: None,
                to: None,
            };
            assert_eq!(order(wait), 0, "nobody does anything timed");
            assert_eq!(order(act("no_such_verb")), 0, "a verb without a timed action");
        }
    }

    #[test]
    fn a_room_without_a_point_keeps_its_own_floor_and_light() {
        let (e, mut run, me) = rainy_scene(false);
        let at = run.next_time();
        dry_day(&mut run);
        let dry = act_seconds(&e, &run, me, &act("step"), at);
        run.scene.env = None;
        // It rains on mud outside: not on this floor.
        assert_eq!(act_seconds(&e, &run, me, &act("step"), at), dry);
        // Neither the hillside nor the night outside is in the room; the air still is.
        let b = e.st.people.get(me.person().unwrap()).unwrap().body.as_ref().unwrap();
        let hill = we_contracts::body::BodyEnv {
            air_c: Some(4.0),
            slope_deg: Some(20.0),
            surface: Some(Surface::Snow),
            lux: Some(0.001),
            ..Default::default()
        };
        let room = body_env_in(&run.scene, b, || hill.clone());
        assert_eq!(
            (room.air_c, room.slope_deg, room.surface, room.lux),
            (Some(4.0), Some(0.0), Some(Surface::Dry), None)
        );
        run.scene.light = Light::Outdoor;
        assert_eq!(body_env_in(&run.scene, b, || hill.clone()), hill);
    }

    #[test]
    fn carried_gear_slows_a_timed_step_but_not_hand_work() {
        let (mut e, mut run, me) = rainy_scene(true);
        let at = run.next_time();
        dry_day(&mut run);
        let secs = |e: &Engine<MemStore>, verb: &str| act_seconds(e, &run, me, &act(verb), at);
        let (step, door) = (secs(&e, "step"), secs(&e, "open_door"));
        let pid = me.person().unwrap();
        e.st.people.get_mut(pid).unwrap().ext.gear.insert("mail".into(), 3);
        assert!(we_sim::gear::gear_kg(&e.st, pid) > 20.0);
        let loaded = secs(&e, "step");
        assert!(loaded > step && loaded < 60.0, "{loaded} vs {step}");
        assert!(door > 0.0);
        assert_eq!(secs(&e, "open_door"), door);
    }

    /// REQ-SOC-6: a pending door act lasts what the timing port says of this body, and the words
    /// said with it add their syllables.
    #[test]
    fn a_pending_door_act_takes_the_seconds_of_the_timing_port() {
        use we_contracts::ports::{BodyTiming, TimedAct};
        let (mut e, mut run, me) = rainy_scene(true);
        let (pid, at) = (me.person().unwrap(), run.next_time());
        dry_day(&mut run);
        let mut said = act("open_door");
        said.say = Some((SpeechText("Come in".into()), Volume::Normal, SpeechAct::Statement));
        let words = f64::from(stage::syllables("Come in")) / e.or.body.cfg.syl_per_s;
        assert!(words > 0.0);
        let mut last = 0.0;
        for hand_exposure in [0.0, 1.0] {
            let body = e.st.people.get_mut(pid).unwrap().body.as_mut().unwrap();
            body.thermal.hand_exposure = hand_exposure;
            let port = we_links::timing::WorldTiming {
                st: &e.st,
                or: &e.or,
                at,
            };
            let door = port.action_seconds(me, TimedAct::DoorOpen).expect("sound hands");
            assert!(door > last, "cold hands are slower: {door} vs {last}");
            assert_eq!(act_seconds(&e, &run, me, &act("open_door"), at), door);
            assert_eq!(act_seconds(&e, &run, me, &said, at), door + words);
            last = door;
        }
    }

    /// An act the body has no speed for is resolved last; an actor without a known body takes no time.
    #[test]
    fn an_act_without_an_end_comes_last_and_an_unknown_body_takes_no_time() {
        let (mut e, mut run, me) = rainy_scene(true);
        let (pid, at) = (me.person().unwrap(), run.next_time());
        dry_day(&mut run);
        lame_leg(&mut e, pid);
        assert_eq!(act_seconds(&e, &run, me, &act("step"), at), f64::MAX);
        let creature = ActorId::Creature(we_core::id::CreatureId(pid.0));
        assert_eq!(act_seconds(&e, &run, creature, &act("open_door"), at), 0.0);
        e.st.people.get_mut(pid).unwrap().body = None;
        assert_eq!(act_seconds(&e, &run, me, &act("open_door"), at), 0.0);
    }

    #[test]
    fn an_approach_covers_the_metres_of_this_body_on_this_ground() {
        let (mut e, mut run, me) = rainy_scene(true);
        let (pid, at) = (me.person().unwrap(), run.next_time());
        let other = run.scene.actors.keys().copied().find(|a| *a != me).unwrap();
        // The metres of one Approach across the street, corner to corner.
        let metres = |e: &Engine<MemStore>, run: &mut SceneRun| {
            let far = run.scene.side_m - 1.0;
            let from = we_core::geo::Xy { x: 1.0, y: 1.0 };
            run.scene.set_pos(me, from);
            run.scene.set_pos(other, we_core::geo::Xy { x: far, y: far });
            e.load_speeds(&mut run.scene, run.site, at);
            let go = we_links::Intent::new(we_links::ActionId::Approach, Target::Actor(other));
            e.links.apply(&mut run.scene, me, &go).unwrap();
            run.scene.actors[&me].pos.unwrap().dist(from)
        };
        dry_day(&mut run);
        let flat = metres(&e, &mut run);
        let run_flat = run.scene.actors[&me].run_ms.unwrap();
        assert!(flat > 0.0);
        run.scene.env.as_mut().unwrap().ground.slope_deg = 15.0;
        let hill = metres(&e, &mut run);
        assert!(hill > 0.0 && hill < flat, "{hill} vs {flat}");
        assert!(run.scene.actors[&me].run_ms.unwrap() < run_flat);
        dry_day(&mut run);
        run.scene.env.as_mut().unwrap().ground.surface = Surface::Ice;
        let ice = metres(&e, &mut run);
        assert!(ice > 0.0 && ice < flat, "{ice} vs {flat}");
        dry_day(&mut run);
        let body = e.st.people.get_mut(pid).and_then(|x| x.body.as_mut());
        body.unwrap().profile.age = 3.0;
        let child = metres(&e, &mut run);
        assert!(child > 0.0 && child < flat, "{child} vs {flat}");
    }

    #[test]
    fn the_speeds_of_the_cast_are_read_at_the_open_and_before_every_moment() {
        let (mut e, mut run, me) = rainy_scene(true);
        let (id, at) = (run.id, run.next_time());
        for x in run.scene.actors.values() {
            // Mud: nobody opens the scene at the speeds of the bare actor sheet.
            assert!(x.walk_ms.is_some_and(|v| v < 1.4), "{:?}", x.walk_ms);
        }
        e.load_speeds(&mut run.scene, run.site, at);
        let before = run.scene.actors[&me].walk_ms.unwrap();
        let swim = |e: &mut Engine<MemStore>, run: &mut SceneRun, skill: f64| {
            let body = e.st.people.get_mut(me.person().unwrap()).and_then(|x| x.body.as_mut());
            body.unwrap().profile.swim = skill;
            e.load_speeds(&mut run.scene, run.site, at);
            run.scene.actors[&me].swim_ms.unwrap()
        };
        let (poor, good) = (swim(&mut e, &mut run, 20.0), swim(&mut e, &mut run, 90.0));
        assert!(good > poor, "the swimmer's own skill: {good} vs {poor}");
        let body = e.st.people.get_mut(me.person().unwrap()).and_then(|x| x.body.as_mut());
        body.unwrap().profile.age = 3.0;
        assert!(!run.ready);
        e.scenes.insert(id, run);
        e.run_scenes().unwrap();
        let after = e.scenes[&id].scene.actors[&me].walk_ms.unwrap();
        assert!(after > 0.0 && after < before, "{after} vs {before}");
    }

    #[test]
    fn a_newcomer_has_the_speeds_of_his_own_body_before_his_first_moment() {
        let (mut e, run, _) = rainy_scene(true);
        let id = run.id;
        let who = people(&e)
            .into_iter()
            .find(|p| !run.scene.actors.contains_key(&ActorId::Person(*p)))
            .expect("a third person");
        e.scenes.insert(id, run);
        let body = e.st.people.get_mut(who).and_then(|x| x.body.as_mut()).unwrap();
        body.posture = Posture::Stand;
        body.profile.age = 3.0;
        body.profile.swim = 90.0;
        body.pain = 50.0;
        e.admit(id, who).unwrap();
        let a = &e.scenes[&id].scene.actors[&ActorId::Person(who)];
        assert_eq!((a.pain, a.needs.is_some()), (0.5, true), "his state comes in with him");
        // Not the figures of the bare actor sheet (1.4, 4.0 and 0.8 m/s): a toddler walks 0.9 m/s
        // at most, and this one swims well.
        let (walk, run, swim) = (a.walk_ms.unwrap(), a.run_ms.unwrap(), a.swim_ms.unwrap());
        assert!(walk > 0.0 && walk < 0.9, "{walk}");
        assert!(run > 0.0 && run < 4.0, "{run}");
        assert!(swim > 0.8, "{swim}");
    }

    #[test]
    fn who_lies_in_the_scene_crawls_though_his_body_row_stands() {
        let (e, mut run, me) = rainy_scene(true);
        let at = run.next_time();
        dry_day(&mut run);
        let speeds = |run: &mut SceneRun, posture: Posture| {
            run.scene.actors.get_mut(&me).unwrap().posture = posture;
            e.load_speeds(&mut run.scene, run.site, at);
            let a = &run.scene.actors[&me];
            (a.walk_ms.unwrap(), a.run_ms.unwrap())
        };
        let (_, up) = speeds(&mut run, Posture::Stand);
        let (walk, down) = speeds(&mut run, Posture::LieDown);
        let b = e.st.people.get(me.person().unwrap()).unwrap().body.as_ref().unwrap();
        assert_eq!(b.posture, Posture::Stand);
        assert_eq!(walk, down, "one crawl speed");
        assert!(down > 0.0 && down < up, "{down} vs {up}");
    }

    #[test]
    fn a_dry_room_is_walked_as_a_floor_and_not_as_earth() {
        use we_body::locomotion::{speed_ms, Gait, Ground, MoveEnv};
        let (e, mut run, me) = rainy_scene(false);
        assert!(run.scene.indoors);
        let at = run.next_time();
        dry_day(&mut run);
        let pid = me.person().unwrap();
        let b = e.st.people.get(pid).unwrap().body.as_ref().unwrap();
        let load_kg = we_sim::gear::gear_kg(&e.st, pid);
        let mover = b.mover_view(load_kg, &e.st.step_ctx(pid, at), &e.or.body);
        let on = |ground: Ground| {
            let env = MoveEnv {
                ground,
                lux: Some(1000.0),
                ..MoveEnv::default()
            };
            Some(speed_ms(&mover, Gait::Walk, &env, &e.or.body))
        };
        let step = act("step");
        e.load_speeds(&mut run.scene, run.site, at);
        assert_eq!(run.scene.actors[&me].walk_ms, on(Ground::Floor));
        let room_s = act_seconds(&e, &run, me, &step, at);
        // The same dry, level, lit point in the open is earth.
        run.scene.indoors = false;
        run.scene.light = Light::Outdoor;
        e.load_speeds(&mut run.scene, run.site, at);
        assert_eq!(run.scene.actors[&me].walk_ms, on(Ground::Dirt));
        assert!(on(Ground::Dirt) < on(Ground::Floor));
        assert!(act_seconds(&e, &run, me, &step, at) > room_s);
    }

    #[test]
    fn rain_starts_with_a_sound_and_snow_does_not() {
        // Whether the scene hears rain start when this precipitation begins at this air temperature.
        let heard = |air_c: f64, precip_mm_h: f64, snow_mm_h: f64| {
            let mut e = bare(65, 3, |c| {
                let w = c.bare_weather.as_mut().unwrap();
                (w.air_c, w.precip_mm_h, w.snow_mm_h) = (air_c, precip_mm_h, snow_mm_h);
            });
            let p = people(&e);
            let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
            let mut run = e.scenes.remove(&id).unwrap();
            let at = run.next_time();
            run.amb.rain = Some(false);
            let mut inbox = BTreeMap::new();
            e.ambient(&mut run, id, at, &mut inbox);
            let rain = |h: &HeardRaw| h.item.sound == Some(SoundKind::Rain);
            let sound = inbox.values().any(|i| i.heard.iter().any(rain));
            let code = run.codes.iter().any(|k| k == "weather.rain_start");
            assert_eq!(sound, code, "{air_c} C, {precip_mm_h} mm/h");
            code
        };
        assert!(heard(10.0, 2.0, 0.0));
        assert!(!heard(-10.0, 2.0, 0.0), "a sample without a split");
        assert!(!heard(-10.0, 2.0, 1.95), "a sample with its own split");
        // The trace of rain in a heavy snowfall is above the threshold, but the hour is snow.
        assert!(!heard(-1.0, 4.0, 3.8), "a heavy snowfall");
        // Sleet: the rain part is loud enough.
        assert!(heard(1.0, 2.0, 1.0));
    }

    #[test]
    fn body_events_give_the_cues_of_the_perception_rules() {
        use crate::moment::BodyCue;
        let at = Instant::default();
        for (kind, cause, want) in [
            (BodyEventKind::Vomit, None, Some(BodyCue::Vomit)),
            (BodyEventKind::Seizure, None, Some(BodyCue::Seizure)),
            (BodyEventKind::Faint, None, Some(BodyCue::Faint)),
            (BodyEventKind::FellAsleep, None, Some(BodyCue::FellAsleep)),
            (
                BodyEventKind::Woke,
                Some(Cause::BloodLoss),
                Some(BodyCue::ComesTo),
            ),
            (
                BodyEventKind::Woke,
                Some(Cause::Sound),
                Some(BodyCue::WokeSleep),
            ),
            (BodyEventKind::Woke, None, Some(BodyCue::WokeSleep)),
            // A kind with a payload has a plain key and is no cue.
            (BodyEventKind::Shock { class: 2 }, None, None),
        ] {
            let e = BodyEvent {
                kind,
                cause,
                at,
                at_s: 0.0,
            };
            let (code, why) = body_event_codes(&e);
            assert_eq!(moment::body_cue(&code, why.as_deref()), want, "{e:?}");
        }
        let shock = BodyEvent {
            kind: BodyEventKind::Shock { class: 2 },
            cause: Some(Cause::BloodLoss),
            at,
            at_s: 0.0,
        };
        assert_eq!(
            body_event_codes(&shock),
            ("shock".to_string(), Some("blood_loss".to_string()))
        );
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

    /// A free act that was tried and failed is no refusal: its view says how it went, nothing is told of
    /// a failed move, and the scene log has it as not done. So for an act done within the moment and for
    /// one that ends as a long act.
    #[test]
    fn a_failed_free_act_in_a_scene_is_not_refused() {
        for (class, step_s, long) in [("look", 120, false), ("search", 10, true)] {
            let mut s = Stage::new(step_s);
            // Hardly an eye for things: many of his tries fail.
            let me = s.a[0].person().unwrap();
            let mind = &mut s.e.st.people.get_mut(me).unwrap().mind;
            mind.learned.insert(we_core::scale::SkillId::ATTENTION, 5);
            let mut failed = 0;
            for _ in 0..36 {
                let kind = if s.going() { MenuKind::Continue } else { s.act(class, s.loaf, None) };
                s.moment(kind);
                let view = s.e.sessions[&s.c[0]].inbox.results.last().expect("a view").clone();
                assert_eq!((view.verb.as_str(), view.refusal), (class, None), "gaps {:?}", s.e.st.gaps);
                let done = match view.feel {
                    Feel::Going => {
                        assert!(long, "{view:?}");
                        true
                    }
                    Feel::Done | Feel::DoneSlow => true,
                    Feel::Partial | Feel::Spoiled => false,
                    other => panic!("{class}: {other:?}"),
                };
                let row = s.e.scenes[&s.id].log.last().expect("a moment in the log");
                assert_eq!(row.outcomes.iter().map(|o| o.done).collect::<Vec<_>>(), [done], "{class}: {view:?}");
                failed += usize::from(!done);
            }
            assert!(failed > 0, "{class}: no try failed: {:?}", s.e.st.acts.log);
            let causes: Vec<String> = s
                .e
                .god()
                .events_of::<WorldEvent>()
                .unwrap()
                .into_iter()
                .filter_map(|w| if let WorldEvent::MoveFailed { cause, .. } = w { Some(cause) } else { None })
                .collect();
            assert_eq!(causes, Vec::<String>::new(), "{class}");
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
        assert!(s.e.dispatch_free(s.c[0], p, &frame).done, "gaps {:?}", s.e.st.gaps);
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

    /// How wet a thing is comes into the scene with it and follows its record there, also when the thing is
    /// wet before and after the change; a wet record that does not say how much makes it unknown there.
    #[test]
    fn the_water_in_a_thing_follows_its_record_into_the_scene() {
        let mut s = Stage::new(20);
        let (me, cloak) = (s.a[0], s.cloak);
        let water = |s: &Stage, i: ItemId| {
            let (x, it) = (&s.scene().items[&i], s.e.st.items.get(i).unwrap());
            assert_eq!((x.state, x.wet, x.soak_kg), (it.state, it.state == ItemState::Wet, it.soak));
            (x.wet, x.soak_kg)
        };
        // One that comes to the cast while the scene is open.
        let shirt = s.e.with_open_gear(|e| {
            let bag = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
            let i = e.st.items.create(&mut e.st.ids, ItemKind::Clothing, SpecKey::new("shirt").unwrap(), 0.3, ItemSize::Small, bag, Some(me));
            let it = e.st.items.get_mut(i).unwrap();
            (it.state, it.soak) = (ItemState::Wet, Some(0.2));
            i
        });
        assert_eq!(water(&s, shirt), (true, Some(0.2)));
        // Wetted, wetted more, half dried.
        for kg in [0.1, 0.25, 0.05] {
            s.e.with_open_gear(|e| {
                let it = e.st.items.get_mut(cloak).unwrap();
                (it.state, it.soak) = (ItemState::Wet, Some(kg));
            });
            assert_eq!(water(&s, cloak), (true, Some(kg)));
        }
        let now = s.e.st.now;
        for (to, wet) in [(ItemState::Whole, false), (ItemState::Wet, true)] {
            let fx = [Effect::ItemState { item: cloak, from: None, to }];
            s.e.with_open_gear(|e| e.apply_act_contract(&fx, false, now, "t.contract"));
            assert_eq!(water(&s, cloak), (wet, None));
        }
    }

    /// The record of a thing used up in the scene stands until the close. An act that moves the record
    /// to another of the cast meanwhile does not bring the thing back into the scene.
    #[test]
    fn a_thing_used_up_in_the_scene_does_not_come_back_with_its_record() {
        let mut s = Stage::new(20);
        let (other, loaf) = (s.a[1], s.loaf);
        let mut run = s.e.scenes.remove(&s.id).unwrap();
        let now = s.e.st.now;
        run.scene.consume(loaf);
        let take = [Effect::ItemMoved {
            item: loaf,
            to: ItemAt::Person { slot: PersonSlot::Hand, holder: other },
        }];
        s.e.with_gear(&mut run, |e, _| e.apply_act_contract(&take, false, now, "t.contract"));
        assert_eq!(s.e.st.items.get(loaf).unwrap().at.holder_actor(), Some(other), "the record moved");
        assert!(!run.scene.items.contains_key(&loaf));
        assert_eq!(run.scene.actors[&other].free_hands(), 2);
        assert_eq!(run.scene.consumed, vec![loaf], "broken once, at the end of the scene");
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

    /// Stores a fear of 90 that no hazard of a scene raised.
    fn panic_outside_the_scene(e: &mut Engine<MemStore>, who: PersonId) {
        let now = e.st.now.minute().0;
        let mind = &mut e.st.people.get_mut(who).unwrap().mind;
        we_mind::effects::raise_fear(mind, who, now, 90.0, &e.or.mind);
    }

    /// spec-mind-perc:F4: a fear the scene did not raise cannot interrupt a person it holds. The old
    /// action is broken off when the scene ends: the person gets out of the house that burnt
    /// meanwhile at that minute. (The fire itself frightens nobody a scene holds, DECISIONS 63.)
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

    /// w2 3.6: a wound a hazard gives in a scene has one id, on the scene's sheet and in the world's
    /// body, so whoever presses it in the scene presses it in the body too.
    #[test]
    fn a_press_reaches_the_wound_a_hazard_gave_in_the_scene() {
        use we_contracts::effect::Effect;
        use we_contracts::scales::AidKind;
        use we_hazards::local::{HazardEvent, HazardKind, Site};
        let mut pressed = 0;
        for k in 0..60 {
            if pressed == 3 {
                break;
            }
            let mut e = bare(62, 4);
            let p = people(&e);
            let site = e.st.people.get(p[0]).unwrap().core.site;
            let place = e.graphs[&site].home_of[&p[0]];
            e.st.sites.get_mut(site).unwrap().hazard_site =
                Some(Site::flat(we_planet::Biome::Grassland));
            let ctrl = [p[0], p[1]].map(|x| e.attach(x, ControlMode::External).unwrap());
            let cast = [(p[0], CastTier::Lead), (p[1], CastTier::Lead)];
            let spec = daily(&mut e, place, &cast, 60);
            let id = e.open_scene(spec).unwrap();
            let s = &mut e.scenes.get_mut(&id).unwrap().scene;
            let start = we_links::hazards::window(s).0;
            s.hazards.ledger.as_mut().unwrap().events.push(HazardEvent {
                id: format!("quake.test.{k}"),
                day: start.div_euclid(1440),
                minute: start.rem_euclid(1440),
                dur_min: 1,
                near: true,
                start,
                data: HazardKind::Quake {
                    mw: 7.0,
                    dist_km: 10.0,
                    mmi: 9.0,
                    collapse: 0.5,
                    main: true,
                    level: 3,
                },
            });
            let decide = |e: &mut Engine<MemStore>, kind: MenuKind| {
                for c in ctrl {
                    e.sessions.get_mut(&c).unwrap().pending =
                        Some(crate::control::Pending { kind: kind.clone(), say: None, to: None });
                }
            };
            decide(&mut e, MenuKind::Wait);
            e.resolve_moment(id).unwrap();
            let Some(run) = e.scenes.get(&id) else {
                continue;
            };
            for (a, x) in &run.scene.actors {
                let body = e.st.people.get(a.person().unwrap()).unwrap().body.as_ref().unwrap();
                for w in x.sheet.wounds.iter().filter(|w| w.extra.contains_key("hazard")) {
                    assert!(body.wounds.iter().any(|o| o.id == w.id), "quake {k}: {a:?}, {w:?}");
                }
            }
            let press = MenuKind::Link { action: ActionId::PressWound, target: Target::Myself };
            decide(&mut e, press);
            e.resolve_moment(id).unwrap();
            e.commit(false, false).unwrap();
            // Whether the body took each press.
            let taken: Vec<bool> = e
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
                    matches!(*effect, Effect::Aid { kind: AidKind::Press, .. }).then_some(taken)
                })
                .collect();
            assert!(taken.iter().all(|x| *x), "quake {k}: {taken:?}");
            assert!(e.st.gaps.seen().all(|(c, _)| c.as_str() != "sim.effects.aid"), "quake {k}");
            pressed += usize::from(!taken.is_empty());
        }
        assert!(pressed > 0, "nobody could press a wound of the quake");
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

    /// DECISIONS 66: a prisoner two days in custody comes into a scene, as its cast or later, and is freed at its end.
    /// He was fed and slept in prison: neither the scene nor the release leaves him the hunger of the custody.
    #[test]
    fn a_prisoner_freed_in_a_scene_does_not_bring_the_hunger_of_the_custody() {
        use we_contracts::effect::OffenceKind;
        use we_core::time::LocalDay;
        use we_sim::law::{accept, in_custody, surrender, LawCase, LawStep, LawStepKind, RawCase, Sentence};
        for admitted in [false, true] {
            let (mut e, p) = world();
            let me = p[2];
            let now = e.st.now;
            let arrest = now - Span::std_days(2);
            let today = e.st.clock_of(me).local(now).day;
            let x = e.st.people.get_mut(me).unwrap();
            let site = x.core.site;
            x.plan.busy_until = arrest.minute().0;
            let old = arrest.minute().0 - 60;
            (x.ext.last_meal, x.ext.last_drink, x.ext.woke, x.ext.last_wash, x.ext.last_talk) = (old, old, old, old, old);
            let acts_from = x.ext.acts_from;
            e.st.society.captives.insert(me, accept("guard", surrender(me, "", arrest), arrest).unwrap());
            let raw = RawCase { at: arrest, kind: OffenceKind::Stole, actor: me, victim: Some(p[0]), witnesses: vec![], victim_alive: true, actor_left: false, self_defence: false, at_war_with_victim: false };
            let steps = vec![LawStep { kind: LawStepKind::Rumor, after: None }];
            e.st.society.cases.push(LawCase { n: 1, raw, site, steps, done: Vec::new(), held: true, held_day: Some(LocalDay(today.0 - 2)), sentence: Some(Sentence::Prison), fine: None, release_day: Some(today), death: false, closed: false });

            let id = if admitted {
                let id = open(&mut e, &p[..2]).unwrap();
                e.admit(id, me).unwrap();
                id
            } else {
                open(&mut e, &p[..3]).unwrap()
            };
            e.close_scene(id, "test", None).unwrap();
            assert!(!in_custody(&e.st, me) && e.st.society.cases[0].closed, "admitted {admitted}: released");
            let x = e.st.people.get(me).unwrap();
            assert_eq!(x.plan.busy_until, now.minute().0, "admitted {admitted}");
            let fed = now.minute().0 - 60;
            assert_eq!([x.ext.last_meal, x.ext.last_drink, x.ext.woke, x.ext.last_wash, x.ext.last_talk], [fed; 5], "admitted {admitted}");
            assert_eq!(x.ext.acts_from, acts_from, "admitted {admitted}: he decided for himself up to the arrest");
        }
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
    /// asked of the instant of the moment, also when a fold has left the clock of his body more than a year
    /// behind the world's.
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
        let folded = from - Span::std_days(400);
        for (epoch, left_min, up) in [(from, -30.0, true), (from, 30.0, false), (folded, -30.0, true), (folded, 30.0, false)] {
            let x = e.st.people.get_mut(p[2]).unwrap();
            x.cursor = from;
            let b = x.body.as_mut().unwrap();
            (b.epoch, b.t_s) = (epoch, 0.0);
            b.needs.sleep = we_body::needs::SleepAnchor {
                asleep: true,
                since: b.now_min() - 60.0,
                s0: 0.5,
                until: b.now_min() + 360.0 + left_min,
                q: None,
            };
            assert!(b.asleep());
            assert_eq!(e.awake_next_door(&e.scenes[&id], at) > 0, up, "{left_min} min of sleep left, body clock from {epoch:?}");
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

/// The bodies of the cast in a scene: what a fight does to them, the time they live before a moment,
/// their deaths and the gaps told with them.
#[cfg(test)]
mod fight_body_tests {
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

    /// The records of two blows, `a` at `b` and `b` at `a`, struck from `distance_m`. The dice key is
    /// the same for every distance, so the ids are too, and only the content differs.
    fn exchange(a: PersonId, b: PersonId, distance_m: f64) -> we_checks::combat::AttackLedger {
        use we_checks::{Actor, Body, DiceScope, DiceSource, Judge, RollKey};
        let judge = Judge::standard();
        let catalog = we_checks::combat::Catalog::standard();
        let src = DiceSource::new(WorldSeed(7), DiceScope::Fight);
        let actor = |p| Actor::new(ActorId::Person(p), Body::reference(30.0).unwrap());
        let opts = we_checks::combat::AttackOpts {
            distance_m: Some(distance_m),
            ..Default::default()
        };
        let mut out = we_checks::combat::AttackLedger::new();
        for (by, on) in [(actor(a), actor(b)), (actor(b), actor(a))] {
            let key = RollKey::new(("strike", 1u32, by.id, on.id));
            let fist = catalog.weapon("fist").unwrap();
            judge.attack_logged(&mut out, &by, &on, fist, &src, &key, &opts).unwrap();
        }
        out
    }

    /// REQ-CHECKS-4-LEDGER: a record that differs from the kept one under its id is refused, and every
    /// refused record leaves a gap that names its blow, also when the same ids are refused again.
    #[test]
    fn every_refused_attack_record_is_a_gap_that_names_its_blow() {
        const CODE: &str = "world.scene.attack_ledger";
        let (mut e, id, a, b) = pair(SceneKind::Fight);
        let mut run = e.scenes.remove(&id).unwrap();
        let kept = exchange(a, b, 0.5);
        // The second time they are the same records: no clash.
        for _ in 0..2 {
            run.scene.attacks = kept.clone();
            e.keep_attacks(&mut run.scene);
        }
        assert_eq!(e.st.attacks, kept);
        assert_eq!(gap_subjects(&e, CODE), Vec::<String>::new());
        let mut refused = 0;
        for distance_m in [0.4, 0.3] {
            let other = exchange(a, b, distance_m);
            run.scene.attacks = other.clone();
            e.keep_attacks(&mut run.scene);
            assert_eq!(e.st.attacks, kept, "the kept records stay");
            refused += other.len();
            let rows = gap_subjects(&e, CODE);
            assert_eq!(rows.len(), refused, "{rows:?}");
            for rec in other.iter() {
                assert!(kept.contains(rec.id()), "the same id");
                let blow = format!("{} {} -> {}", rec.id(), rec.attacker(), rec.defender());
                let named = |s: &&String| {
                    s.starts_with(&run.scene.key)
                        && s.contains(&blow)
                        && s.contains(&rec.digest().hex())
                };
                assert_eq!(rows.iter().filter(named).count(), 1, "{blow}: {rows:?}");
            }
        }
        assert_eq!(refused, 4);
        // The log of the world has them too.
        e.scenes.insert(id, run);
        e.commit(false, false).unwrap();
        let logged = e.god().events_of::<GapReported>().unwrap();
        assert_eq!(logged.iter().filter(|g| g.code == CODE).count(), refused);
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

    /// w3 3.17, w2 3.9: the last fighter of a side walks out of a live fight. The fight ends in flight in
    /// that very moment, and the engagement record counts him as fled, with the wound he got in it.
    #[test]
    fn the_last_of_a_side_who_walks_out_of_a_fight_fled_it() {
        for hurt in [false, true] {
            let (mut e, id, a, b) = pair(SceneKind::Fight);
            let (stays, leaves) = (ActorId::Person(a), ActorId::Person(b));
            let to = e.graphs[&e.scenes[&id].site].street;
            all_wait(&mut e, &[a]);
            let run = e.scenes.get_mut(&id).unwrap();
            // Nothing holds him: no door to queue at.
            run.scene.door_xy = None;
            assert!(run.fight_opened && run.scene.fight_live());
            if hurt {
                let new = we_contracts::body::Wound::new(
                    WoundId(9_001),
                    Some(BodyPart::LeftArm),
                    WoundKind::Cut,
                    1,
                    run.spec.start,
                );
                run.scene.actors.get_mut(&leaves).unwrap().sheet.wounds.push(new.clone());
                run.scene.fight.as_mut().unwrap().bodies.get_mut(&leaves).unwrap().wounds.push(new);
                let mut own = leg_cut(0.0, e.st.now);
                (own.id, own.part, own.severity) = (WoundId(9_001), BodyPart::LeftArm, 1);
                e.st.people.get_mut(b).unwrap().body.as_mut().unwrap().wounds.push(own);
            }
            let ctrl = e.attach(b, ControlMode::External).unwrap();
            e.sessions.get_mut(&ctrl).unwrap().pending =
                Some(Pending { kind: MenuKind::Leave { to }, say: None, to: None });
            e.resolve_moment(id).unwrap();
            assert!(!e.scenes.contains_key(&id), "the fight is over in the moment he goes");
            e.commit(false, false).unwrap();
            let events = e.god().events_of::<WorldEvent>().unwrap();
            assert!(events.iter().any(|w| matches!(
                w,
                WorldEvent::ActorLeft { actor, reason: LeftReason::Go, .. } if *actor == leaves
            )));
            let ends: Vec<(String, Option<FightEndReason>)> = events
                .into_iter()
                .filter_map(|w| match w {
                    WorldEvent::SceneClosed { scene, end, fight_reason, .. } if scene == id => {
                        Some((end, fight_reason))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(ends, vec![("fled".to_string(), Some(FightEndReason::Fled))]);
            let sides = &e.link.engagements.last().unwrap().sides;
            assert_eq!(sides[&SideId(1)], [0; 4], "{stays:?} held the place");
            assert_eq!(sides[&SideId(2)], [0, u32::from(hurt), 1, 0]);
        }
    }

    /// w3 3.17, 8.10: the last fighter of a side flees by the fight move through the open door, in sight of
    /// his enemy. The fight's own escape rule does not mark him, but he is off the arena: the fight ends in
    /// flight in that moment, the record counts him as fled, and the pursuit opens.
    #[test]
    fn the_last_of_a_side_who_flees_through_the_door_in_sight_fled_the_fight() {
        let (mut e, id, a, b) = pair(SceneKind::Fight);
        e.cfg.auto_scenes = true;
        let (stays, flees) = (ActorId::Person(a), ActorId::Person(b));
        all_wait(&mut e, &[a]);
        let ctrl = e.attach(b, ControlMode::External).unwrap();
        e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
            kind: MenuKind::Fight { key: "flee".into(), target: None },
            say: None,
            to: None,
        });
        let links = e.links;
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        let door = sc.door_xy.expect("a door");
        assert!(sc.door_open, "the set-up");
        // Out of reach of a free strike, face to face.
        let (at, from) = (Xy { x: door.x - 0.5, y: door.y }, Xy { x: door.x - 3.0, y: door.y });
        sc.set_pos(flees, at);
        sc.set_pos(stays, from);
        sc.actors.get_mut(&stays).unwrap().facing = from.bearing_to(at).unwrap();
        we_links::Link::before_inputs(&we_links::fight::FightLink, sc).unwrap();
        links.perceive(sc, &mut BTreeMap::new()).unwrap();
        // Control: he is seen, so the fight alone does not let him go.
        let mut copy = sc.clone();
        let rec = MoveRec { fight: Some("flee".into()), ..MoveRec::default() };
        we_links::fight::run_moment(&mut copy, &Moves::from([(flees, rec)]));
        assert!(!copy.fight.as_ref().unwrap().has_status(flees, FightStatus::Fled), "the set-up");
        assert!(copy.pos(flees).is_some() && copy.fight_live(), "the set-up");
        e.resolve_moment(id).unwrap();
        assert!(!e.scenes.contains_key(&id), "the fight is over in the moment he goes");
        e.commit(false, false).unwrap();
        let ends: Vec<(String, Option<FightEndReason>)> = e
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::SceneClosed { scene, end, fight_reason, .. } if scene == id => Some((end, fight_reason)),
                _ => None,
            })
            .collect();
        assert_eq!(ends, vec![("fled".to_string(), Some(FightEndReason::Fled))]);
        let sides = &e.link.engagements.last().unwrap().sides;
        assert_eq!((sides[&SideId(1)], sides[&SideId(2)]), ([0; 4], [0, 0, 1, 0]));
        let open = e.open_scenes();
        assert_eq!(open.len(), 1, "the pursuit");
        let run = &e.scenes[&open[0]];
        assert_eq!((run.spec.kind, run.auto.as_deref()), (SceneKind::Chase, Some("fight.fled")));
    }

    /// What was used up in the scene is still his in the world until the close; the gear of a person who
    /// comes back into the scene, or enters another one meanwhile, is loaded without it.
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
        let mut elsewhere = run.scene.clone();
        elsewhere.items.clear();
        elsewhere.consumed.clear();
        e.scenes.insert(id, run);
        e.load_gear(&mut elsewhere, me);
        assert!(elsewhere.items.contains_key(&kept) && !elsewhere.items.contains_key(&used));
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
        let mut run = e.scenes.remove(&id).unwrap();
        run.water = true;
        // Shallow: he stands in it.
        run.scene.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt {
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
            e.cast_to_moment(&mut run, now);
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

    /// Who does not live to the scene is dead in the world, with the cause of his body by the name the
    /// daily tick gives it, and the scene does not open on him.
    #[test]
    fn a_body_that_dies_before_the_scene_is_a_recorded_death() {
        let (mut e, spec, _, c) = two(SceneKind::Daily);
        let now = e.st.now;
        let p = e.st.people.get_mut(c).unwrap();
        p.cursor = now.saturating_add(Span::minutes(-720));
        p.body.as_mut().unwrap().wounds.push(leg_cut(600.0, now));
        assert!(matches!(e.open_scene(spec), Err(SceneError::Spec(_))));
        assert!(!alive(&e, c) && e.scenes.is_empty());
        assert_eq!(causes(&mut e, c), vec!["bloodloss".to_string()]);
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
            assert_eq!(body_death("heatstroke", wounded), Some(D::Heatstroke));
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
            let began = run.scene.present();
            e.body_tick(
                &mut run,
                id,
                at,
                t_end,
                &began,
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

    /// Whom the ledger names in the gaps of that save (`Fight: <actor>:<why>`), sorted.
    fn unmade_saves(e: &Engine<MemStore>) -> Vec<String> {
        let mut out: Vec<String> = gap_subjects(e, SAVE).iter().map(|s| saver(s)).collect();
        out.sort();
        out
    }

    fn saver(subject: &str) -> String {
        let told = subject.strip_prefix("Fight: ").expect("the subject leads with the link");
        told.split_once(':').expect("the actor, then the reason").0.to_string()
    }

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
            assert!(unmade_saves(&e).contains(&ha.to_string()));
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
        assert_eq!(unmade_saves(&e), want, "told in the moment it happened");
        e.close_scene(id, "skip", None).unwrap();
        assert!(e.scenes.is_empty());
        assert_eq!(unmade_saves(&e), want);
        // The log has each of them once, though the close read the scene again.
        e.commit(false, false).unwrap();
        let mut logged: Vec<String> = e
            .god()
            .events_of::<GapReported>()
            .unwrap()
            .into_iter()
            .filter(|g| g.code == SAVE)
            .filter_map(|g| g.subject)
            .map(|s| saver(&s))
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
        assert_eq!(gap_subjects(&e, "t.start"), vec!["Perception: x".to_string()]);
        e.commit(false, false).unwrap();
        let logged = e.god().events_of::<GapReported>().unwrap();
        let logged: Vec<Option<String>> = logged
            .into_iter()
            .filter(|g| g.code == "t.start")
            .map(|g| g.subject)
            .collect();
        assert_eq!(logged, vec![Some("Perception: x".to_string())]);
    }

    #[test]
    fn a_gap_noted_after_the_last_moment_is_told_at_the_close() {
        let (mut e, id, _, _) = pair(SceneKind::Daily);
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        sc.gap(we_links::LinkId::Fight, "t.late", "x");
        e.close_scene(id, "skip", None).unwrap();
        assert_eq!(gap_subjects(&e, "t.late"), vec!["Fight: x".to_string()]);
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
        assert_eq!(causes(&mut e, c), vec![DEATH_CAUSE_UNKNOWN.to_string()]);
        assert_eq!(cause_gaps(&e), 1);
    }

    #[test]
    fn the_fight_rows_of_a_moment_tell_the_causes_of_its_deaths() {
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
        let told = fight_causes(&[
            // A faint has a cause too, but it is not a death.
            row("fainted", Some("heatstroke"), 1),
            row("died", Some("shock"), 2),
            row("drowned", None, 3),
            row("died", None, 4),
            // A hazard death is not the fight's: the `Death` event names it (`link_death_code`).
            hazard(DeathCause::Lightning, 5),
            hazard(DeathCause::Rubble, 2),
            // The first cause told stands.
            row("died", Some("asphyxia"), 2),
        ]);
        let want = [(2, "shock"), (3, "drowning")];
        let want: BTreeMap<ActorId, String> =
            want.into_iter().map(|(n, c)| (a(n), c.to_string())).collect();
        assert_eq!(told, want);
        assert_eq!(link_death_code(&DeathCause::Other("fall".into())), "fall");
    }

    /// A link that tells of a shock death in the fight, as the fight link does.
    struct KillsByShock(ActorId);

    impl we_links::Link for KillsByShock {
        fn id(&self) -> we_links::LinkId {
            we_links::LinkId::Perception
        }
        fn resolve(&self, s: &mut Scene, _m: &Moves) -> Result<Vec<SceneEvent>, String> {
            let f = s.fight.as_mut().ok_or("no fight")?;
            f.status.entry(self.0).or_default().insert(FightStatus::Dead);
            s.actors.get_mut(&self.0).ok_or("nobody")?.alive = false;
            let died = SceneEventKind::Fight {
                code: we_fight::Code::Died.key().into(),
                forced: true,
                weapon: None,
                part: None,
                cause: Some("shock".into()),
            };
            let death = SceneEventKind::Death {
                cause: DeathCause::Other("shock".into()),
            };
            Ok([died, death]
                .into_iter()
                .map(|k| SceneEvent::new(k, Some(self.0), s.moment))
                .collect())
        }
    }

    /// The log names what the body of the killed died of, not the word of the fight.
    #[test]
    fn a_shock_death_is_recorded_by_the_cause_of_the_body() {
        let (mut e, id, _, c) = pair(SceneKind::Fight);
        let kills = KillsByShock(ActorId::Person(c));
        let reg = we_links::LinkRegistry::build(vec![Box::new(kills)]).unwrap();
        e.set_links(Box::leak(Box::new(reg)));
        // No wound on the body: the shock was one of its lost blood.
        e.st.people.get_mut(c).unwrap().body.as_mut().unwrap().wounds.clear();
        e.resolve_moment(id).unwrap();
        let own = Some(we_body::types::DeathCause::BloodLoss);
        assert_eq!(body(&e, c).vit.death_cause, own);
        assert_eq!(causes(&mut e, c), vec!["blood_loss".to_string()]);
        assert_eq!(cause_gaps(&e), 0);
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::control::Pending;
    use crate::{BodyFilter, ControlMode};
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::keys::{ControllerId, SideId};
    use we_core::event::GapReported;
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;
    use we_links::{LinkId, LinkWorld, SceneEventKind};

    fn world(seed: u64, persons: u32) -> (Engine<MemStore>, Vec<PersonId>) {
        let mut s: GenesisSpec = serde_json::from_str("{}").unwrap();
        s.persons = persons;
        let e = Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new()).unwrap();
        let p = e
            .candidates(&BodyFilter::default())
            .into_iter()
            .map(|c| c.person)
            .collect();
        (e, p)
    }

    fn spec(e: &Engine<MemStore>, kind: SceneKind, cast: &[(PersonId, Option<u64>)]) -> SceneSpec {
        SceneSpec {
            key: SceneKey::new("t.scene").unwrap(),
            kind,
            place: e.st.whereabouts.place_of(ActorId::Person(cast[0].0)).unwrap(),
            start: e.st.now,
            step: SceneSpec::default_step(kind),
            cast: cast
                .iter()
                .map(|(p, side)| CastRole {
                    actor: ActorId::Person(*p),
                    tier: CastTier::Lead,
                    side: side.map(SideId),
                    group: None,
                    at_m: None,
                    face_deg: None,
                })
                .collect(),
            ends: Vec::new(),
            max_moments: 20,
            beats: Vec::new(),
        }
    }

    fn decide(e: &mut Engine<MemStore>, c: ControllerId, kind: MenuKind, say: Option<Say>) {
        e.sessions.get_mut(&c).unwrap().pending = Some(Pending {
            kind,
            say,
            to: None,
        });
    }

    fn link(action: ActionId, target: Target) -> MenuKind {
        MenuKind::Link { action, target }
    }

    fn words(text: &str, volume: Volume) -> Option<Say> {
        Some((SpeechText(text.into()), volume, SpeechAct::Statement))
    }

    /// The only open scene.
    fn stage_of(e: &mut Engine<MemStore>) -> &mut Scene {
        &mut e.scenes.values_mut().next().unwrap().scene
    }

    /// Two comrades (the first two) against one man, all controlled. The first does `kind` and says
    /// `say`, the others wait; one moment is resolved.
    fn fight_moment(
        kind: MenuKind,
        say: Option<Say>,
        change: impl FnOnce(&mut Engine<MemStore>, [PersonId; 3]),
    ) -> (Engine<MemStore>, SceneId, [ActorId; 3], [ControllerId; 3]) {
        let (mut e, p) = world(66, 5);
        let p = [p[0], p[1], p[2]];
        let c = p.map(|who| e.attach(who, ControlMode::External).unwrap());
        let cast = [(p[0], Some(1)), (p[1], Some(1)), (p[2], Some(2))];
        let sp = spec(&e, SceneKind::Fight, &cast);
        let id = e.open_scene(sp).unwrap();
        // The listeners are awake and share the language of the speaker.
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        let langs = sc.actors[&ActorId::Person(p[0])].langs.clone();
        for a in sc.actors.values_mut() {
            a.langs = langs.clone();
            a.asleep = false;
        }
        // The sides form up before the inputs of the first moment, which moves the comrades to
        // their slots. So the places are given after that, while the moment waits for decisions.
        e.run_scenes().unwrap();
        let run = e.scenes.get_mut(&id).unwrap();
        assert!(run.ready && run.scene.moment == 0, "moment 0 waits for its decisions");
        let sc = &mut run.scene;
        assert!(sc.space.form.built, "the sides have formed up");
        // The comrades stand together and the enemy in the corner: no clash drowns the words.
        let mid = sc.side_m / 2.0;
        for (who, x, y) in [(p[0], mid, mid), (p[1], mid + 1.0, mid), (p[2], 0.0, 0.0)] {
            sc.set_pos(ActorId::Person(who), we_core::geo::Xy { x, y });
        }
        change(&mut e, p);
        decide(&mut e, c[0], kind, say);
        decide(&mut e, c[1], MenuKind::Wait, None);
        decide(&mut e, c[2], MenuKind::Wait, None);
        e.run_scenes().unwrap();
        assert_eq!(e.scenes[&id].scene.moment, 1);
        (e, id, p.map(ActorId::Person), c)
    }

    /// [`fight_moment`] in which the first man heartens his side with the line of the action.
    fn hearten(
        change: impl FnOnce(&mut Engine<MemStore>, [PersonId; 3]),
    ) -> (Engine<MemStore>, SceneId, [ActorId; 3], [ControllerId; 3]) {
        fight_moment(link(ActionId::Hearten, Target::All), None, change)
    }

    /// Puts `who` in a corner: at least 2.1 m from the middle, where a whisper (words up to about
    /// 1.3 m) does not reach him and a loud voice does.
    fn stand_off(e: &mut Engine<MemStore>, who: PersonId) {
        let sc = stage_of(e);
        let far = we_core::geo::Xy {
            x: sc.side_m,
            y: sc.side_m,
        };
        sc.set_pos(ActorId::Person(who), far);
    }

    /// Was anybody asked by an address: every listener who was has agreed (fear) or refused.
    fn asked(s: &Scene) -> bool {
        !(s.society.fear.is_empty() && s.society.refusals.is_empty())
    }

    /// What the controller heard from `from` in the last moment.
    fn heard_from(e: &Engine<MemStore>, c: ControllerId, from: ActorId) -> Option<&HeardItem> {
        let heard = &e.sessions[&c].inbox.heard;
        heard.iter().find(|h| h.from == Some(from)).map(|h| &h.item)
    }

    fn world_events(e: &mut Engine<MemStore>) -> Vec<WorldEvent> {
        e.save_point().unwrap();
        e.god().events_of().unwrap()
    }

    #[test]
    fn a_group_address_is_heard_and_seen_in_the_world() {
        let (e, id, [speaker, ..], [_, listener, _]) = hearten(|_, _| {});
        let run = &e.scenes[&id];
        assert!(run.codes.iter().any(|c| c == "addressed"), "{:?}", run.codes);
        let seen: Vec<&SceneEvent> = run
            .scene
            .events
            .iter()
            .filter(|ev| matches!(ev.kind, SceneEventKind::Addressed { .. }))
            .collect();
        assert_eq!(seen.len(), 1, "logged once");
        assert_eq!((seen[0].actor, &seen[0].target), (Some(speaker), &Target::All));
        // The comrade hears the words, and the links know who spoke and how loud.
        let heard = &e.sessions[&listener].inbox.heard;
        let item = heard
            .iter()
            .find(|h| h.from == Some(speaker))
            .expect("the comrade hears him");
        assert_eq!(item.item.level, HearLevel::Words);
        assert_eq!(item.item.act, Some(SpeechAct::Statement));
        assert_eq!(item.item.volume, Some(Volume::Loud));
        assert_eq!(run.scene.perception.spoke.get(&speaker), Some(&Volume::Loud));
        assert_eq!(run.spoke_last, [speaker]);
    }

    /// The speech budget of the body holds for an address too: without breath no word is said, so
    /// nobody is moved by it.
    #[test]
    fn who_has_no_breath_addresses_nobody() {
        let (e, id, [speaker, ..], [_, listener, _]) = hearten(|e, [who, ..]| {
            let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
            b.airway = we_body::types::AirwayState::Held;
        });
        let run = &e.scenes[&id];
        assert!(!run.codes.iter().any(|c| c == "addressed"), "{:?}", run.codes);
        assert!(run.scene.society.fear.is_empty() && run.scene.society.refusals.is_empty());
        let heard = &e.sessions[&listener].inbox.heard;
        assert!(heard.iter().all(|h| h.from != Some(speaker)));
        assert!(run.spoke_last.is_empty());
    }

    /// w3 3.11: the volume is `<= budget.max_volume`, for the line of an address, for own words in
    /// it and for plain speech. With a bad neck wound that is a whisper, so a comrade out of its
    /// range is not asked.
    #[test]
    fn nobody_speaks_louder_than_his_body_lets_him() {
        let hearten = || link(ActionId::Hearten, Target::All);
        for (kind, say) in [
            (hearten(), None),
            (hearten(), words("Go!", Volume::Loud)),
            (MenuKind::Wait, words("Go!", Volume::Loud)),
        ] {
            let case = format!("{kind:?} {say:?}");
            let (e, id, [speaker, ..], [_, listener, _]) =
                fight_moment(kind, say, |e, [who, comrade, _]| {
                    stand_off(e, comrade);
                    let now = e.st.now;
                    let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
                    let mut w = we_body::types::Wound::new(
                        we_core::id::WoundId(9001),
                        we_core::scale::BodyPart::Neck,
                        we_contracts::scales::WoundKind::Cut,
                        3,
                        0.0,
                        now,
                    );
                    // Half healed, so that he has the syllables for the line.
                    w.healed = 0.5;
                    b.wounds.push(w);
                });
            let run = &e.scenes[&id];
            assert_eq!(run.spoke_last, [speaker], "{case}");
            let spoke = &run.scene.perception.spoke;
            assert_eq!(spoke.get(&speaker), Some(&Volume::Whisper), "{case}");
            let intents = &run.log[0].intents;
            let mine = intents.iter().find(|i| i.actor == speaker).unwrap();
            assert_eq!(mine.volume, Some(Volume::Whisper), "{case}");
            assert!(!asked(&run.scene), "{case}");
            let heard = heard_from(&e, listener, speaker);
            assert!(heard.is_none_or(|h| h.text.is_none()), "{case}");
        }
    }

    /// An address is made with the person's own words, and only who hears them is asked.
    #[test]
    fn own_words_carry_an_address_as_far_as_they_are_heard() {
        for (volume, reaches) in [(Volume::Whisper, false), (Volume::Loud, true)] {
            let (e, id, [speaker, ..], [_, listener, _]) = fight_moment(
                link(ActionId::Hearten, Target::All),
                words("Stand with me", volume),
                |e, [_, comrade, _]| stand_off(e, comrade),
            );
            let run = &e.scenes[&id];
            assert_eq!(run.scene.perception.spoke.get(&speaker), Some(&volume));
            assert_eq!(asked(&run.scene), reaches, "{volume:?}");
            let text = heard_from(&e, listener, speaker).and_then(|h| h.text.clone());
            let own = SpeechText("Stand with me".into());
            assert_eq!(text, reaches.then_some(own), "{volume:?}");
        }
    }

    #[test]
    fn a_threat_is_addressed_to_the_man_it_is_meant_for() {
        // The same world as in `fight_moment`: its third person is the enemy.
        let enemy = ActorId::Person(world(66, 5).1[2]);
        let kind = link(ActionId::Intimidate, Target::Actor(enemy));
        let (e, _, [speaker, _, third], [_, comrade, foe]) = fight_moment(kind, None, |_, _| {});
        assert_eq!(third, enemy);
        let to_foe = heard_from(&e, foe, speaker).expect("the enemy hears him");
        assert_eq!(to_foe.act, Some(SpeechAct::Threat));
        assert!(to_foe.to_me);
        let aside = heard_from(&e, comrade, speaker).expect("the comrade hears him");
        assert!(!aside.to_me);
    }

    /// The links judge the speaker by his check sheet (p6 speech barrier), the budget by the world
    /// body. Who fails the first says nothing even with breath and words of his own (w2 3.9).
    #[test]
    fn who_cannot_speak_keeps_his_own_words_to_himself() {
        let (mut e, id, [speaker, ..], [_, listener, _]) = fight_moment(
            link(ActionId::Hearten, Target::All),
            words("Stand with me", Volume::Loud),
            |e, [who, ..]| {
                let sc = stage_of(e);
                let sheet = &mut sc.actor_mut(ActorId::Person(who)).unwrap().sheet;
                sheet.age_years = 1.0;
                sheet.mass_kg = 10.0;
                sheet.height_m = 0.75;
            },
        );
        let run = &e.scenes[&id];
        assert!(!run.codes.iter().any(|c| c == "addressed"), "{:?}", run.codes);
        assert!(!asked(&run.scene));
        assert!(run.spoke_last.is_empty() && run.scene.perception.spoke.is_empty());
        assert_eq!(heard_from(&e, listener, speaker), None);
        let evs = world_events(&mut e);
        assert!(!evs.iter().any(|w| matches!(w, WorldEvent::Utterance { .. })));
        assert!(evs.iter().any(|w| matches!(
            w,
            WorldEvent::MoveFailed { actor, cause, .. } if *actor == speaker && cause == "no_words"
        )));
    }

    /// The public event of a link action reaches the world with the target the link resolved.
    #[test]
    fn a_touch_is_felt_by_the_person_next_to_him() {
        let (mut e, p) = world(61, 4);
        let ca = e.attach(p[0], ControlMode::External).unwrap();
        let cb = e.attach(p[1], ControlMode::External).unwrap();
        let sp = spec(&e, SceneKind::Daily, &[(p[0], None), (p[1], None), (p[2], None)]);
        let id = e.open_scene(sp).unwrap();
        let sc = stage_of(&mut e);
        let mid = sc.side_m / 2.0;
        for (who, x, y) in [(p[0], mid, mid), (p[1], mid + 0.5, mid), (p[2], 0.0, 0.0)] {
            sc.set_pos(ActorId::Person(who), we_core::geo::Xy { x, y });
        }
        decide(&mut e, ca, link(ActionId::Touch, Target::None), None);
        decide(&mut e, cb, MenuKind::Wait, None);
        e.run_scenes().unwrap();
        let (by, on) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
        let run = &e.scenes[&id];
        let touches: Vec<_> = run
            .scene
            .events
            .iter()
            .filter(|ev| ev.kind == SceneEventKind::Touch)
            .map(|ev| (ev.actor, ev.target.clone()))
            .collect();
        assert_eq!(touches, [(Some(by), Target::Actor(on))]);
        assert!(run.codes.iter().any(|c| c == "touch"), "{:?}", run.codes);
        let felt = |c: ControllerId| {
            let felt = &e.sessions[&c].inbox.felt;
            felt.iter().filter(|f| f.kind == FeltKind::Touch).count()
        };
        assert_eq!((felt(ca), felt(cb)), (0, 1));
        let rows: Vec<ActorId> = world_events(&mut e)
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::Felt { target, code, .. } if code == "touch" => Some(target),
                _ => None,
            })
            .collect();
        assert_eq!(rows, [on]);
    }

    /// The action reports the ignition with who did it; the fire link does not report it again when
    /// it steps the room in the same moment.
    #[test]
    fn a_house_set_on_fire_is_reported_once() {
        use we_links::fire::{acts, FireBody, FireLabel, PlaceFire};
        use we_links::FireId;
        let (mut e, p) = world(61, 4);
        let c = e.attach(p[0], ControlMode::External).unwrap();
        let sp = spec(&e, SceneKind::Daily, &[(p[0], None)]);
        let id = e.open_scene(sp).unwrap();
        let who = ActorId::Person(p[0]);
        let sc = stage_of(&mut e);
        // A room with a lit candle at hand.
        sc.place_kind = Some(we_contracts::scales::PlaceKind::Room);
        sc.fire.fire_ok = true;
        acts::build_room_fire(sc);
        let kind = we_environ::fire::sources::SourceKind::Candle;
        let mut at = sc.pos(who).unwrap();
        at.x += 0.6;
        let candle = PlaceFire {
            body: FireBody::Source(acts::new_source(kind, 0.05, 0.0, true)),
            at,
            label: FireLabel::Candle,
            radius_m: 0.0,
        };
        sc.fire.fires.insert(FireId::World(9001), candle);
        decide(&mut e, c, link(ActionId::FireSet, Target::House), None);
        e.run_scenes().unwrap();
        let lit: Vec<_> = e.scenes[&id]
            .scene
            .events
            .iter()
            .filter(|ev| ev.kind == SceneEventKind::FireLit { fire: FireId::Room })
            .map(|ev| (ev.actor, ev.target.clone()))
            .collect();
        assert_eq!(lit, [(Some(who), Target::House)]);
    }

    #[test]
    fn a_person_let_in_brings_pain_and_needs_like_the_cast() {
        let (mut e, p) = world(61, 4);
        for who in [p[0], p[1]] {
            e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().pain = 50.0;
        }
        let sp = spec(&e, SceneKind::Daily, &[(p[0], None)]);
        let id = e.open_scene(sp).unwrap();
        e.admit(id, p[1]).unwrap();
        for who in [p[0], p[1]] {
            let a = &e.scenes[&id].scene.actors[&ActorId::Person(who)];
            assert_eq!(a.pain, 0.5, "{who:?}");
            assert!(a.needs.is_some(), "{who:?}");
        }
    }

    /// The hand slots of a scene actor are those of the species: a body that cannot grip holds
    /// nothing, also when an item record says that a thing is in its hand.
    #[test]
    fn a_cast_member_has_the_hands_of_the_species() {
        use we_contracts::items::ItemAt;
        use we_contracts::keys::{SpecKey, SpeciesId};
        use we_contracts::scales::{ItemKind, ItemSize, PersonSlot};
        let model = crate::dispatch::tests::native_model(&[(78, 0.4), (79, 0.12)]);
        for (species, slots, holds) in [(78, 2, true), (79, 0, false)] {
            let (mut e, p) = world(61, 4);
            e.or.model = Some(std::sync::Arc::clone(&model));
            e.st.people.get_mut(p[0]).unwrap().core.species = Some(SpeciesId(species));
            let me = ActorId::Person(p[0]);
            let knife = e.st.items.create(
                &mut e.st.ids,
                ItemKind::Weapon,
                SpecKey::new("knife").unwrap(),
                0.2,
                ItemSize::Small,
                ItemAt::Person {
                    slot: PersonSlot::Hand,
                    holder: me,
                },
                Some(me),
            );
            let sp = spec(&e, SceneKind::Daily, &[(p[0], None)]);
            let id = e.open_scene(sp).unwrap();
            let sc = &e.scenes[&id].scene;
            assert!(sc.items.contains_key(&knife), "species {species}");
            assert_eq!(sc.actors[&me].hands.len(), slots, "species {species}");
            assert_eq!(sc.actors[&me].holds(knife), holds, "species {species}");
        }
    }

    #[test]
    fn a_species_missing_from_the_biosphere_is_a_gap_of_the_world_once() {
        use we_contracts::keys::SpeciesId;
        let (mut e, p) = world(61, 4);
        e.or.model = Some(crate::dispatch::tests::native_model(&[(78, 0.4)]));
        for who in [p[0], p[1], p[2]] {
            e.st.people.get_mut(who).unwrap().core.species = Some(SpeciesId(99));
        }
        let sp = spec(&e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        let id = e.open_scene(sp).unwrap();
        e.admit(id, p[2]).unwrap();
        let hands = |who: PersonId| e.scenes[&id].scene.actors[&ActorId::Person(who)].hands.len();
        assert_eq!([p[0], p[1], p[2]].map(hands), [2, 2, 2]);
        e.save_point().unwrap();
        let gaps: Vec<GapReported> = e.god().events_of().unwrap();
        let told = gaps.iter().filter(|g| g.code == "world.dispatch.species");
        assert_eq!(told.count(), 1, "{gaps:?}");
    }

    /// The check rules of the world reach its scenes.
    #[test]
    fn a_scene_has_the_check_rules_of_its_world() {
        use we_checks::Rules;
        for (python_parity, want) in [(true, Rules::python_parity()), (false, Rules::default())] {
            let mut g: GenesisSpec = serde_json::from_str("{}").unwrap();
            g.persons = 4;
            let cfg = EngineConfig {
                python_parity,
                ..EngineConfig::bare()
            };
            let mut e = Engine::genesis(WorldSeed(61), &g, cfg, MemStore::new()).unwrap();
            let who = e.candidates(&BodyFilter::default())[0].person;
            let sp = spec(&e, SceneKind::Daily, &[(who, None)]);
            let id = e.open_scene(sp).unwrap();
            assert_eq!(e.scenes[&id].scene.config.rules, want, "parity {python_parity}");
        }
    }

    /// A link that starts with a missing input and cannot be rolled back.
    struct Stuck;
    impl we_links::Link for Stuck {
        fn id(&self) -> LinkId {
            LinkId::Perception
        }
        fn scene_start(&self, s: &mut Scene, _w: &mut LinkWorld<'_>) -> Result<(), String> {
            s.gap(self.id(), "test.start", "x");
            Ok(())
        }
        fn scene_end(
            &self,
            _s: &mut Scene,
            _w: &mut LinkWorld<'_>,
            _l: Option<&SceneLog>,
        ) -> Result<(), String> {
            Err("stuck".into())
        }
    }

    /// A link that refuses every scene; it starts after `Stuck`.
    struct Refuses;
    impl we_links::Link for Refuses {
        fn id(&self) -> LinkId {
            LinkId::Touch
        }
        fn scene_start(&self, _s: &mut Scene, _w: &mut LinkWorld<'_>) -> Result<(), String> {
            Err("no start".into())
        }
    }

    #[test]
    fn a_scene_that_does_not_open_leaves_its_gaps_to_the_world() {
        let (mut e, p) = world(61, 4);
        let reg = we_links::LinkRegistry::build(vec![Box::new(Stuck), Box::new(Refuses)]).unwrap();
        e.set_links(Box::leak(Box::new(reg)));
        let sp = spec(&e, SceneKind::Daily, &[(p[0], None)]);
        match e.open_scene(sp) {
            Err(SceneError::Link(why)) => assert!(why.contains("no start"), "{why}"),
            other => panic!("the scene must not open: {other:?}"),
        }
        assert!(e.scenes.is_empty());
        e.save_point().unwrap();
        let gaps: Vec<GapReported> = e.god().events_of().unwrap();
        let of = |code: &str| -> Vec<&str> {
            gaps.iter()
                .filter(|g| g.code == code)
                .filter_map(|g| g.subject.as_deref())
                .collect()
        };
        assert_eq!(of("test.start"), ["Perception: x"]);
        assert_eq!(of("scene_end"), ["Perception: stuck"]);
    }
}
