//! Errors of the facade: one `thiserror` enum per concern (ARCHITECTURE.md 5.6).
use we_contracts::keys::ControllerId;
use we_core::canon::Hash128;
use we_core::id::{EventSeq, PersonId};
use we_core::record::StoreError;

/// Genesis failed (w1 3.2).
#[derive(Debug, thiserror::Error)]
pub enum GenesisError {
    #[error("config: {0}")]
    Config(String),
    #[error("genesis spec: {0}")]
    Spec(String),
    #[error("cosmos: {0}")]
    Cosmos(String),
    /// No candidate year gave a home with a country (w1 3.2 step 2).
    #[error("no suitable place after {tries} candidate years: {last}")]
    NoSuitablePlace { tries: u32, last: String },
    #[error("world state: {0}")]
    Sim(String),
    /// The act families or their merged catalogue could not be built (embedded tables).
    #[error("act catalogue: {0}")]
    Acts(String),
    #[error("store: {0}")]
    Store(#[from] StoreError),
    #[error("the store already holds a world")]
    NotEmpty,
}

/// Loading a save failed (ARCHITECTURE.md 10.2).
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("store: {0}")]
    Store(#[from] StoreError),
    #[error("no manifest or snapshot in the store")]
    Empty,
    #[error("version mismatch: save {save}, engine {engine}")]
    VersionMismatch { save: String, engine: String },
    #[error("snapshot: {0}")]
    Snapshot(String),
    #[error("oracles drifted from the save: {0}")]
    Drift(String),
    #[error("genesis: {0}")]
    Genesis(#[from] GenesisError),
    #[error("replay: {0}")]
    Replay(String),
    #[error("the configuration would change genesis-defining keys of the saved world: {0}")]
    WorldKeys(String),
    /// The names generator of this build differs from the one that wrote the save (s05 8.10):
    /// the names it would give to people born or materialised later would not fit the generated
    /// names stored in the save.
    #[error("names generator mismatch: save {save}, engine {engine}")]
    NamesGenerator { save: Hash128, engine: Hash128 },
}

/// Rollback failed; the in-memory world is unchanged (w1 3.32.3), except when the `RolledBack` row
/// could not be committed after the rewind (`Commit`): the world is then on the restored line.
#[derive(Debug, thiserror::Error)]
pub enum RollbackError {
    #[error("store: {0}")]
    Store(#[from] StoreError),
    #[error("{0} is not a save point")]
    NotKept(EventSeq),
    /// The save point was written under another snapshot format, as `LoadError::VersionMismatch`.
    #[error("version mismatch: save point {save}, engine {engine}")]
    VersionMismatch { save: String, engine: String },
    /// The save point was written by another names generator, as `LoadError::NamesGenerator`
    /// (s05 8.10).
    #[error("names generator mismatch: save point {save}, engine {engine}")]
    NamesGenerator { save: Hash128, engine: Hash128 },
    #[error("snapshot: {0}")]
    Snapshot(String),
    /// The journal could not be committed (before the rollback: an earlier failed commit that
    /// still cannot be retried; after it: the `RolledBack` row). The engine refuses inputs until
    /// a commit succeeds (requests/_external-review.md B3).
    #[error("journal commit failed: {0}")]
    Commit(String),
}

/// `attach` failed (ARCHITECTURE.md 9.4 embodiment rules).
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AttachError {
    #[error("unknown person {0}")]
    UnknownPerson(PersonId),
    #[error("person {0} is dead")]
    Dead(PersonId),
    #[error("person {0} has no body")]
    NoBody(PersonId),
    #[error("person {0} is already driven by controller {1:?}")]
    Taken(PersonId, ControllerId),
    /// The journal could not be committed: the engine is degraded and refuses inputs until a
    /// commit succeeds (requests/_external-review.md B3). When the commit at the end of `attach` fails the
    /// session exists in memory; the next `attach` that can commit answers `Taken` with its controller.
    #[error("journal commit failed: {0}")]
    Commit(String),
}

/// A controller-port call failed.
#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("controller {0:?} is not attached")]
    NotAttached(ControllerId),
    #[error("the person of controller {0:?} died")]
    Died(ControllerId),
    /// `wait` or `defer` outside a decision point: he is busy, asleep, unconscious, already deferred or has
    /// decided. Nothing was changed or logged.
    #[error("the person of controller {0:?} is not at a decision point")]
    NotAsked(ControllerId),
    /// `wait` or `defer` while the standing autopilot is on; switch it off first.
    #[error("controller {0:?} is on autopilot")]
    OnAutopilot(ControllerId),
    #[error("observation: {0}")]
    Observation(String),
    /// The journal could not be committed: the input may be applied in memory but is not
    /// durable, and the engine refuses further inputs until a commit succeeds
    /// (requests/_external-review.md B3).
    #[error("journal commit failed: {0}")]
    Commit(String),
    /// The input was applied, but the world could not run on from it (an engine error, such as
    /// a scene whose state cannot be serialized for its fingerprint).
    /// The typed error is kept so that callers can report its own stable code.
    #[error("engine: {0}")]
    Engine(#[from] EngineError),
}

/// Scene assembly or stepping failed (w3 3.1, 3.2).
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum SceneError {
    #[error("scene starts before the world clock")]
    StartBeforeClock,
    #[error("scene spec: {0}")]
    Spec(String),
    /// A world person cannot be read as a scene actor: a fault of the saved person, not of the
    /// request.
    #[error("{0}")]
    Actor(#[from] we_links::population::ActorError),
    #[error("cast member {0:?} is held by another scene")]
    Held(we_core::id::ActorId),
    #[error("no place {0:?} in the site graph")]
    NoPlace(we_core::id::PlaceId),
    #[error("link {0}")]
    Link(String),
    #[error("unknown scene")]
    Unknown,
    /// The journal could not be committed: the engine refuses inputs until a commit succeeds
    /// (requests/_external-review.md B3).
    #[error("journal commit failed: {0}")]
    Commit(String),
}

/// Anything else the engine can report.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("store: {0}")]
    Store(#[from] StoreError),
    #[error("sim: {0}")]
    Sim(String),
    #[error("snapshot: {0}")]
    Snapshot(String),
    #[error("scene: {0}")]
    Scene(#[from] SceneError),
    /// A run over more time than one run may cover (`engine::MAX_RUN_YEARS`): the caller's mistake, nothing
    /// was changed.
    #[error("one run covers at most {max_years} years; split a longer time into several runs")]
    SpanTooLong { max_years: i64 },
    /// A description of laws is refused, in the words of `we_laws`: the caller's mistake, nothing was changed.
    #[error("laws: {0}")]
    Laws(String),
    /// The journal could not be committed after a step: the world moved in memory but its rows
    /// are not durable, and the engine refuses further inputs until a commit succeeds
    /// (requests/_external-review.md B3).
    #[error("journal commit failed: {0}")]
    Commit(String),
}
