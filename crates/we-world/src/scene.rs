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
use we_contracts::keys::{SceneKey, VerbKey};
use we_contracts::perception::{Percept, SpeechText};
use we_contracts::scales::{
    CastTier, EndKind, Feel, FeltKind, FightEndReason, HearLevel, IntentSource, Light, PlaceMedium,
    RefuseReason, SceneKind, SoundKind, SpeechAct, Volume,
};
use we_contracts::scene::{CastRole, Moment, MomentIntent, SceneEnd, SceneLog, SceneSpec};
use we_contracts::simple::SimpleValue;
use we_core::canon::{self, Hash128};
use we_core::id::{ActorId, PersonId, PlaceId, SceneId, SiteId};
use we_core::record::EventStore;
use we_core::sched::Lod;
use we_core::time::{Instant, Span};
use we_links::scene::{MoveRec, Moves, Scene};
use we_links::Target;
use we_sim::state::SceneSlot;

/// Most cast members of an automatically opened scene (\[NEW\]: the scene model is O(n^2)).
pub const AUTO_CAST_MAX: usize = 12;
/// Most people at one place for which pair checks run (\[NEW\]).
pub const AUTO_PLACE_MAX: usize = 40;
/// Threat intensity (0..100, s06 3.18) a body feels in every moment of a live fight
/// (\[NEW\] \[unverified\]: a fight in reach is a strong, not a maximal, threat).
pub const FIGHT_THREAT: f64 = 60.0;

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
            let mut a = we_links::population::actor_of(&self.st, &self.or, pid, pos, now)
                .ok_or_else(|| SceneError::Spec(format!("unknown person {pid:?}")))?;
            a.facing = c.face_deg.unwrap_or(we_core::units::Compass::new(face));
            a.side = c.side;
            a.group = c.group;
            s.actors.insert(c.actor, a);
            self.load_gear(&mut s, c.actor);
        }
        self.load_speeds(&mut s, site, now);
        self.load_ties(&mut s, now);
        we_links::society::load_kin(&mut s, &self.st);
        {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            self.links
                .scene_start(&mut s, &mut w)
                .map_err(|e| SceneError::Link(format!("{e:?}")))?;
        }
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
                amb: Ambient::default(),
            },
        );
        Ok(id)
    }

    /// Admits a person to an open scene (w3 8.8): through the door when the place has one, else
    /// at the arena edge. The newcomer acts from the next moment.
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
        let run = self.scenes.get_mut(&id).ok_or(SceneError::Unknown)?;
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
        // The same reading of the person as at the open: also his sleep, pain, needs and trade.
        let now = self.st.now;
        let mut a = we_links::population::actor_of(&self.st, &self.or, who, pos, now)
            .ok_or_else(|| SceneError::Spec(format!("unknown person {who:?}")))?;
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

    /// The gear of a cast member from the world item registry (w3 3.13): every item he holds,
    /// wears or carries becomes a scene item with its holder and slot, and what is in his hands
    /// fills his hands in order. Items already in the scene keep their scene state.
    pub(crate) fn load_gear(&self, s: &mut Scene, actor: ActorId) {
        let items: Vec<we_contracts::items::Item> =
            self.st.items.on(actor).into_iter().cloned().collect();
        for it in items {
            let we_contracts::items::ItemAt::Person { slot, .. } = it.at else {
                continue;
            };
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

    /// Is it the body that keeps `a` where he is (DECISIONS.md 26): legs that carry nobody, a speed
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
        let order = self.moment_order(&run, &decided, at);
        let mut moves: Moves = BTreeMap::new();
        let mut inbox: BTreeMap<ActorId, Inbox> = BTreeMap::new();
        let mut views: BTreeMap<ActorId, OutcomeView> = BTreeMap::new();
        let mut fight_moves: BTreeMap<ActorId, moment::MoveSpec> = BTreeMap::new();
        let mut verb_of: BTreeMap<ActorId, String> = BTreeMap::new();
        // Whose act was refused before anything of it was tried: the verb stays what he meant to do,
        // but his body does no work for it.
        let mut refused: BTreeSet<ActorId> = BTreeSet::new();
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
                                    if !res.done && res.feel == Some(Feel::Refused) {
                                        refused.insert(a);
                                    }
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
                            verb_of.insert(a, "leave".into());
                            acted = true;
                            if self.cannot_walk(a, at) {
                                // Who cannot walk stays, as outside a scene (DECISIONS.md 26; nobody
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
                                let r = self.dispatch_free_in(c, pid, frame, Some(&run));
                                // An act longer than the step (or durative) runs on as a
                                // process of the acts store (s11 3.10).
                                let going = r.going;
                                if going {
                                    run.busy.insert(a, (r.verb.clone(), r.seconds));
                                }
                                if !r.done && !going {
                                    // Out of the scene only the Leave move takes him.
                                    let cause = if r.by_leave { "exit.by_leave" } else { "act.refused" };
                                    self.emit(WorldEvent::MoveFailed {
                                        scene: id,
                                        actor: a,
                                        cause: cause.into(),
                                    });
                                }
                                // The links read the verb as a deed: a refused flight takes him
                                // nowhere, a refused surrender makes no captive.
                                if r.done || going {
                                    rec.verb = Some(r.verb.clone());
                                } else if r.seconds <= 0.0 {
                                    // An attempt that failed took its seconds and its effort.
                                    refused.insert(a);
                                }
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
                                if !res.done && res.feel == Some(Feel::Refused) {
                                    refused.insert(a);
                                }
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
            &fight_moves,
            &verb_of,
            &moves,
            &after,
            &mut inbox,
        );
        let dead: Vec<(PersonId, String)> = run
            .scene
            .actors
            .iter()
            .filter(|(_, x)| !x.alive)
            .filter_map(|(a, _)| a.person())
            .filter(|p| self.st.people.get(*p).is_some_and(|x| x.core.alive))
            .map(|p| {
                let cause = self
                    .st
                    .people
                    .get(p)
                    .and_then(|x| x.body.as_ref())
                    .and_then(|b| b.vit.death_cause)
                    .map(|c| kind_code(&c))
                    .unwrap_or_else(|| "scene".to_string());
                (p, cause)
            })
            .collect();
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
        // Leaving (w3 3.14): the door lets only so many through in a moment, the others are held.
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
                    if let Some(v) = leave_view(Feel::Stopped, None) {
                        views.insert(*a, v);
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
        let cast: Vec<ActorId> = run.scene.present();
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
            let fight_live = run.scene.fight_live();
            let Some(p) = self.st.people.get_mut(pid) else {
                continue;
            };
            if !p.core.alive {
                continue;
            }
            let cursor = p.cursor;
            let (met_min, cover) = (
                std::mem::take(&mut p.ext.met_min),
                std::mem::take(&mut p.ext.met_cover_min),
            );
            let Some(b) = p.body.as_mut() else { continue };
            let mut evs = Vec::new();
            let lag = at.since(cursor).as_seconds_f64();
            if lag > 0.0 {
                let act = we_body::body::BodyAction {
                    met: we_sim::daily::mean_met(met_min, cover, lag / 60.0),
                    ..we_body::body::BodyAction::default()
                };
                b.step(lag, &env, &act, &ctx0, &params, &mut evs);
            }
            let dt = t_end.since(cursor.max(at)).as_seconds_f64();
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
                    crate::observe::pain01(pain)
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
            for e in evs {
                let (kind, cause) = body_event_codes(&e);
                cues.push((*a, kind, cause));
            }
        }
        // A wound outside the schema is a gap of the world (w1 3.15 c), as in the daily tick, which
        // leaves the bodies held by a scene alone.
        for about in unfit {
            self.gap(we_sim::daily::WOUND_ROW_GAP, about);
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
            step: Span::seconds(6),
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
mod tests {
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
        let (id, at) = (run.id, run.next_time());
        e.body_tick(
            run,
            id,
            at,
            at.saturating_add(Span::seconds(6)),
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

    /// Who cannot walk stays in the scene he wants to leave, and is told so (DECISIONS.md 26).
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
                flow_to: we_core::units::Compass::new(0.0),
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
