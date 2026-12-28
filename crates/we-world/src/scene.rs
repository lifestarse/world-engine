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

/// The body environment of a cast member: the scene's own point in the gravity and air of the scene; a
/// scene without one takes the site's `outside`, where only the slope is known without weather. A room without a point
/// still has a level, dry floor (as `surround::inside_point` and the dwelling of `we_sim::sky`),
/// and its light is unknown: the ground and the light outside are not those of the room.
fn body_env_in(
    s: &Scene,
    b: &we_body::body::Body,
    outside: impl FnOnce() -> we_contracts::body::BodyEnv,
) -> we_contracts::body::BodyEnv {
    if let Some(e) = s.env.as_ref() {
        return we_contracts::body::BodyEnv {
            gravity_ms2: Some(s.gravity),
            pressure_hpa: s.air_bar.map(|p| 1000.0 * p),
            ..e.body_env(Some(b.bsa_m2()))
        };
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

}

/// \[NEW\] Moments without any chaser perceiving the quarry after which a chase is lost.
pub const CHASE_LOST_MOMENTS: u32 = 3;

/// A bare world and a scene in it, for the tests of the scene modules.
#[cfg(test)]
pub(crate) mod fixture;

#[cfg(test)]
mod body_wiring_tests;

#[cfg(test)]
mod tests;

/// Fear, deaths and gaps of the links in a scene.
#[cfg(test)]
mod outcome_tests;

/// How a person enters a scene: his body, sleep, wounds, captivity and skills, and what of a long act
/// is saved with it.
#[cfg(test)]
mod entry_tests;

/// The bodies of the cast in a scene: what a fight does to them, the time they live before a moment,
/// their deaths and the gaps told with them.
#[cfg(test)]
mod fight_body_tests;

#[cfg(test)]
mod link_tests;

mod entry;

mod gear;

mod resolve_moment;

mod bodies;

mod speech;
use speech::*;

mod run_and_close;
pub(crate) use run_and_close::*;

mod fight;
pub(crate) use fight::*;
