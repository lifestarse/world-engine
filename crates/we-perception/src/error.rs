//! Error enums of the crate (ARCHITECTURE.md 5.6): invalid input is an `Err`, a legitimate in-world
//! "no" is a typed verdict inside `Ok`.

use thiserror::Error;

/// Errors of the knowledge ledger (s08 2.2 `KnowledgeError`).
#[derive(Clone, Debug, PartialEq, Error)]
pub enum KnowledgeError {
    /// The actor cannot write here (for example a foreign registry or no memory where one is required).
    #[error("bad actor")]
    Actor,
    /// Source rules broken: Heard/Lie without a teller, Inferred without bases, a reader-only source.
    #[error("bad source: {0}")]
    Source(&'static str),
    /// A number outside its range (confidence, importance, attention).
    #[error("out of range: {0}")]
    Range(&'static str),
    /// The actor is suspended at that instant (s08 3.1.4).
    #[error("actor is suspended")]
    Dead,
    /// Suspension bookkeeping broken (overlapping or out of order).
    #[error("suspension: {0}")]
    Gap(&'static str),
    /// A value that is not simple finite data.
    #[error("bad value: {0}")]
    ValueType(&'static str),
    /// An oracle answered with more than the allowed observation shape (s08 3.5).
    #[error("oracle leak: {0}")]
    OracleLeak(String),
    /// Evidence bookkeeping (duplicate id).
    #[error("evidence: {0}")]
    Event(&'static str),
    /// Snapshot version not understood.
    #[error("snapshot version {0}")]
    Version(u32),
    /// A batch row failed validation (the whole batch is refused).
    #[error("row {0}")]
    Row(String),
    /// A fact required to be believed is not (bases of an inference, a theory).
    #[error("unknown fact {0}")]
    Unknown(String),
}

/// Errors of the pure perception functions.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum PerceptionError {
    /// A sleeping observer needs a wake rule (s08 3.9: a configuration error).
    #[error("sleeper without a wake rule")]
    MissingWake,
    /// Arousal above zero needs the body's tunnel-vision function (s08 3.9).
    #[error("arousal given without a tunnel function")]
    MissingTunnel,
    /// A non-finite or out-of-range input.
    #[error("invalid input: {0}")]
    Invalid(&'static str),
    /// A label registry used by another observer (s08 3.16).
    #[error("label registry of another observer")]
    ForeignRegistry,
    /// A label number that does not exist.
    #[error("unknown label {0}")]
    UnknownLabel(u32),
    /// A door without a width (s08 3.19).
    #[error("door without a width")]
    DoorWithoutWidth,
}

pub type KResult<T> = Result<T, KnowledgeError>;
pub type PResult<T> = Result<T, PerceptionError>;
