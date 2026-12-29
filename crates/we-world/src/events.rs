//! Events of the world layer (w3 4 "events emitted", w1 4.2): one typed payload, kind `world.event`.
//!
//! Everything the facade itself decides is logged here: lifecycle, scene lifecycle and moments,
//! controller sessions and their intents (so a run with external controllers is replayable,
//! ARCHITECTURE.md 9.4), tier changes of sites, save points and rollbacks. Events of lower crates
//! keep their own kinds (`sim.event`, `cosmos.planet_materialized`, `core.gap`).
use serde::{Deserialize, Serialize};
use we_contracts::control::{Intent, IntentIssue};
use we_contracts::keys::ControllerId;
use we_contracts::scales::{FightEndReason, SceneKind};
use we_core::canon::Hash128;
use we_core::event::{Audience, EventPayload};
use we_core::id::{ActorId, EventSeq, PersonId, PlaceId, SceneId, SiteId};
use we_core::sched::Lod;
use we_core::time::Instant;
use we_links::{LinkId, Point};

/// Why an actor left a scene (w3 3.14).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftReason {
    Go,
    Schedule,
    Fled,
    Died,
}

/// The `SceneClosed` end of a scene that a link error stopped (w2 3.1). It is no rule kind of
/// the scene spec: the links see it as the fault `world.failed` (`SceneEnd::Fault`).
pub const SCENE_FAILED: &str = "failed";

/// The typed payload of the world layer.
// Events are built once and encoded at once; boxing the intent rows would only add indirection.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorldEvent {
    /// Genesis finished (w1 4.2 `WorldStarted`).
    Started {
        seed: u64,
        site: SiteId,
        persons: u32,
        year: f64,
    },
    /// A save was opened and continued.
    Resumed {
        fingerprint: Hash128,
    },
    SceneOpened {
        scene: SceneId,
        key: String,
        kind: SceneKind,
        site: SiteId,
        place: PlaceId,
        cast: Vec<ActorId>,
        auto: Option<String>,
    },
    ActorSeated {
        scene: SceneId,
        actor: ActorId,
        x: f64,
        y: f64,
        facing_deg: f64,
    },
    ActorAdmitted {
        scene: SceneId,
        actor: ActorId,
        door: bool,
    },
    /// \[NEW\] An input: somebody was asked into a scene and is refused, because his body did not live to this minute. His
    /// death stands before this row.
    AdmissionRefused {
        scene: SceneId,
        person: PersonId,
    },
    ActorLeft {
        scene: SceneId,
        actor: ActorId,
        to: Option<PlaceId>,
        reason: LeftReason,
    },
    /// \[NEW\] A due moment was made ready (environment, arrivals, percepts) and waits for a controller
    /// of the cast. Not an input: it tells replay that the run had settled before the inputs that
    /// follow. A moment that resolves in the same pass has only its `MomentResolved` row.
    MomentReady {
        scene: SceneId,
        i: u32,
    },
    MomentResolved {
        scene: SceneId,
        i: u32,
        minute: i64,
        outcomes: u32,
        fingerprint: Hash128,
    },
    Utterance {
        scene: SceneId,
        speaker: ActorId,
        volume: we_contracts::scales::Volume,
        cut: bool,
        listeners: u32,
    },
    Introduced {
        scene: SceneId,
        listener: ActorId,
        who: ActorId,
    },
    MoveFailed {
        scene: SceneId,
        actor: ActorId,
        cause: String,
    },
    Felt {
        scene: SceneId,
        target: ActorId,
        code: String,
    },
    /// A body event of a scene body (w3 3.12.6), with who saw it.
    BodyEvent {
        scene: SceneId,
        actor: ActorId,
        kind: String,
        cause: Option<String>,
        #[serde(default)]
        seen_by: Vec<ActorId>,
    },
    /// The strongest emotion of a moment for an actor (w3 3.12.5 salience table).
    Salient {
        scene: SceneId,
        actor: ActorId,
        emotion: String,
        strength: u8,
    },
    /// A visitor at a scene place (w3 3.14 world arrivals, 8.8): `at_door`, `in` or `gone`.
    Visitor {
        scene: SceneId,
        actor: ActorId,
        state: String,
        waited: u32,
    },
    /// The day plan of a person was cut into scenes (w3 3.17).
    DayPlanned {
        person: PersonId,
        day: i64,
        scenes: u32,
    },
    /// A fight body changed consciousness by a fight row (w3 3.15 `body_faint`).
    Fainted {
        scene: SceneId,
        actor: ActorId,
        woke: bool,
    },
    /// The ambient beat of a scene (w3 3.17).
    Beat {
        scene: SceneId,
        key: String,
    },
    /// An ambient event the world generated at a scene (w3 8.8 (a)): `weather.rain_start`,
    /// `weather.rain_stop`, `light.dusk`, `light.dawn`, `neighbour.noise`.
    Ambient {
        scene: SceneId,
        key: String,
    },
    TieDeed {
        scene: SceneId,
        deed: String,
        actor: ActorId,
        perceivers: Vec<ActorId>,
    },
    /// A link failed inside a scene (w2 3.1: a `LinkError` is never swallowed, the scene fails
    /// loudly). Emitted for the first failure of a moment or of the scene end; the scene is then
    /// closed with the end [`SCENE_FAILED`] (`SceneClosed`), and the failure is listed in
    /// `StepReport::failed`.
    SceneFailed {
        scene: SceneId,
        link: LinkId,
        point: Point,
        error: String,
    },
    SceneClosed {
        scene: SceneId,
        end: String,
        fight_reason: Option<FightEndReason>,
        moments: u32,
        fingerprint: Hash128,
    },
    /// A controller took a body (ARCHITECTURE.md 9.4).
    Attached {
        controller: ControllerId,
        person: PersonId,
    },
    Detached {
        controller: ControllerId,
        person: PersonId,
        died: bool,
    },
    /// The decision of an external or scripted controller as submitted and as applied.
    IntentSubmitted {
        controller: ControllerId,
        person: PersonId,
        tick: u64,
        intent: Intent,
        normalized: Intent,
        issues: Vec<IntentIssue>,
    },
    /// A decision point passed without a submitted intent: the NPC policy drove the person.
    Deferred {
        controller: ControllerId,
        person: PersonId,
    },
    /// \[NEW\] An observation at a decision point changed the session: new handles, a new menu
    /// (input: replay observes again, so that later handles get the same numbers), or it showed the
    /// controller something new. Not logged for the observation behind an `IntentSubmitted`, which
    /// replay repeats by itself.
    Observed {
        controller: ControllerId,
    },
    /// Tier change of a site (ARCHITECTURE.md 7.3 `world.lod_changed`).
    SiteLod {
        site: SiteId,
        lod: Lod,
    },
    Watch {
        site: SiteId,
        on: bool,
    },
    /// \[NEW\] A book of laws was described to the world (input). The whole texts stand here: the snapshot only
    /// names this row, and every opening reads the book from it (`crate::described`).
    LawsDescribed {
        files: Vec<crate::described::LawFile>,
    },
    /// \[NEW\] A described thing was put into a place of a settlement (input), with the open place of each of its outside
    /// nodes (`Engine::place_described`).
    ThingPlaced {
        site: SiteId,
        id: String,
        thing: String,
        /// The key of the place.
        place: String,
        outdoors: std::collections::BTreeMap<String, String>,
    },
    /// A long skip folded detail (ARCHITECTURE.md 7.2).
    LongSkip {
        from: Instant,
        to: Instant,
        far: bool,
    },
    SavePoint {
        fingerprint: Hash128,
    },
    RolledBack {
        to: EventSeq,
        fingerprint: Hash128,
    },
    /// Speech outside a scene: heard by the people at the same place.
    Said {
        speaker: PersonId,
        place: PlaceId,
        listeners: u32,
        cut: bool,
    },
    /// A controlled person acted in the daily mode.
    Acted {
        person: PersonId,
        verb: String,
        done: bool,
        minutes: u32,
    },
    /// A controller chose to wait (input).
    Waited {
        controller: ControllerId,
        person: PersonId,
        minutes: i64,
    },
    /// The NPC policy drives the person of a controller while this is on (input).
    Autopilot {
        controller: ControllerId,
        on: bool,
    },
    /// A scene was requested from outside (input).
    SceneRequested {
        spec: Box<we_contracts::scene::SceneSpec>,
    },
    /// A day-plan scene was requested from outside (`Engine::open_planned`, input).
    PlannedRequested {
        person: PersonId,
    },
    /// End of an `advance` / `step` / `run_until_decision` call that moved the clock or changed
    /// the world (input: replay runs one run up to here).
    Advanced {
        to: Instant,
    },
    /// A free act went through the family dispatcher (w2 3.14).
    FamilyAct {
        actor: ActorId,
        family: String,
        class: String,
        done: bool,
        seconds: f64,
    },
    /// \[NEW\] A long act (a process of the acts store, s11 3.10) ended: `done` (its deferred
    /// effects were applied) or `stopped` (broken off; `refused` names the re-check that
    /// failed, s11 8.6, none when the actor left or chose something else).
    LongAct {
        actor: ActorId,
        process: we_contracts::keys::ProcessId,
        end: String,
        refused: Option<String>,
    },
    /// \[NEW\] The acts of a closed world day (s11 8.9 `close_day`): rows taken out of the acts
    /// log, their seconds, and the seconds per ATUS major category.
    ActsDay {
        day: i64,
        acts: u64,
        seconds: f64,
        by_major: std::collections::BTreeMap<u8, f64>,
    },
}

impl EventPayload for WorldEvent {
    const KIND: &'static str = "world.event";
}

/// Event kinds of this crate with their audience (workspace uniqueness test).
pub const KIND_AUDIENCES: &[(&str, Audience)] = &[
    (WorldEvent::KIND, Audience::Engine),
    (crate::scene::Blow::KIND, Audience::Engine),
];
