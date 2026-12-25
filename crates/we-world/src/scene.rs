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
use we_links::scene::{Delegate, MoveRec, Moves, Scene, SceneActor, SceneEvent};
use we_links::{ActionId, PortFail, Target};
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

/// A line said in a moment: words, volume, act.
type Say = (SpeechText, Volume, SpeechAct);

/// What an applied link action leaves to the moment loop.
struct LinkMove {
    /// How the actor feels about it.
    feel: Feel,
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
    /// Entries of `scene.diag` already handed to the world gaps (the list only grows). Not saved:
    /// after a load the list is handed over once more and the world, which keeps each gap once,
    /// ignores it.
    #[serde(skip)]
    gaps_told: usize,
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
        s.config.rules = self.or.judge.rules;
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
            let mut a = self.actor_at(pid, pos, now)?;
            a.facing = c.face_deg.unwrap_or(we_core::units::Compass::new(face));
            a.side = c.side;
            a.group = c.group;
            s.actors.insert(c.actor, a);
            self.load_gear(&mut s, c.actor);
        }
        self.load_ties(&mut s, now);
        let started = {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            self.links.scene_start(&mut s, &mut w)
        };
        if let Err(e) = started {
            // The scene is dropped here: what its links missed, and what failed while the started
            // ones were rolled back, is in its diagnostics only (w2 3.1).
            self.scene_gaps(&s.diag);
            return Err(SceneError::Link(format!("{e:?}")));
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
                gaps_told: 0,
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
        let now = self.st.now;
        let mut a = self.actor_at(who, pos, now)?;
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

    /// The scene actor of a world person standing at `pos` (w3 3.2), for the cast and for people let
    /// in later. Facing, side, group and gear are the caller's. A person whose skill sheet is refused
    /// is not put in a scene; a species the biosphere does not list is the gap
    /// `world.dispatch.species`.
    fn actor_at(
        &mut self,
        pid: PersonId,
        pos: we_core::geo::Xy,
        now: Instant,
    ) -> Result<SceneActor, SceneError> {
        let (a, gap) = we_links::population::actor_of(&self.st, &self.or, pid, pos, now)
            .map_err(|e| SceneError::Spec(e.to_string()))?;
        if let Some(g) = gap {
            let ev = self.st.report_gap(g);
            self.log_sim(ev.into_iter().collect());
        }
        Ok(a)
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
                self.interrupt_acts_of(a, Some(&run), at);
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
                        if let Err(e) = self.apply_link(
                            &mut run,
                            id,
                            a,
                            intent.action,
                            &intent.target,
                            None,
                            &mut deeds,
                        ) {
                            link_err = Some(e);
                            break;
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
        // The events of the moment: the link actions, then what the resolution made of the moves.
        let mut events = deeds;
        match reg.resolve(&mut run.scene, &moves) {
            Ok(ev) => events.extend(ev),
            Err(e) => {
                // The moment is not resolved on partial events: the scene fails (w2 3.1).
                self.scenes.insert(id, run);
                return self.fail_scene(id, &e);
            }
        }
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
        self.tell_gaps(&mut run);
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
                    say: None,
                });
            }
            // The listeners the link asks are those who hear these words.
            intent.volume = Some(volume);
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
        Ok(LinkMove { feel, say })
    }

    /// Hands what the links missed since the last call to the world gaps.
    fn tell_gaps(&mut self, run: &mut SceneRun) {
        self.scene_gaps(&run.scene.diag[run.gaps_told..]);
        run.gaps_told = run.scene.diag.len();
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
        // Also what a failed moment met before its link error (see `fail_scene`).
        self.tell_gaps(&mut run);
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
        // The comrades stand together and the enemy in the corner: no clash drowns the words.
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        let mid = sc.side_m / 2.0;
        for (who, x, y) in [(p[0], mid, mid), (p[1], mid + 1.0, mid), (p[2], 0.0, 0.0)] {
            sc.set_pos(ActorId::Person(who), we_core::geo::Xy { x, y });
        }
        // The listeners are awake and share the language of the speaker.
        let langs = sc.actors[&ActorId::Person(p[0])].langs.clone();
        for a in sc.actors.values_mut() {
            a.langs = langs.clone();
            a.asleep = false;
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

    /// A person whose skill sheet is refused is not put in a scene, neither with the cast nor later:
    /// an actor without one would roll every check with skill 0.
    #[test]
    fn a_person_without_a_skill_sheet_is_not_put_in_a_scene() {
        let (mut e, p) = world(61, 4);
        let mut job: we_mind::person::work::Job = serde_json::from_value(serde_json::json!({
            "person": p[1],
            "occupation": "clerk",
            "hirer": serde_json::to_value(we_contracts::effect::Party::World).unwrap(),
            "workdays": 127,
            "wage": 0,
            "period_days": 7,
            "paid_to": 0,
            "state": "employed"
        }))
        .unwrap();
        job.years = Some(-1.0);
        e.st.people.get_mut(p[1]).unwrap().econ.job = Some(job);
        let refused = |r: Result<(), SceneError>| match r {
            Err(SceneError::Spec(why)) => assert!(why.contains("skill sheet"), "{why}"),
            got => panic!("not a spec error: {got:?}"),
        };
        let both = spec(&e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
        refused(e.open_scene(both).map(|_| ()));
        assert!(e.scenes.is_empty());
        let alone = spec(&e, SceneKind::Daily, &[(p[0], None)]);
        let id = e.open_scene(alone).unwrap();
        refused(e.admit(id, p[1]));
        let outside = ActorId::Person(p[1]);
        assert!(!e.scenes[&id].scene.actors.contains_key(&outside));
        assert_eq!(e.st.people.get(p[1]).unwrap().scene_held, None);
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
        assert_eq!(of("test.start"), ["x"]);
        let ends = of("scene_end");
        assert!(ends.len() == 1 && ends[0].contains("stuck"), "{ends:?}");
    }
}
