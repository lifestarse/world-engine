//! Errors of we-sim.
use thiserror::Error;

/// One error enum for the crate (ARCHITECTURE.md 5.6).
#[derive(Debug, Clone, PartialEq, Error)]
pub enum SimError {
    /// A person id is not in the table.
    #[error("unknown person {0}")]
    UnknownPerson(String),
    /// A site id is not in the table.
    #[error("unknown site {0}")]
    UnknownSite(String),
    /// Bad argument.
    #[error("bad input {what}: {why}")]
    BadInput { what: &'static str, why: String },
    /// An effect batch was refused by its owner; nothing was changed by that owner.
    #[error("effects refused: {0}")]
    Effects(String),
    /// The mind-owned part of an effect batch was refused (money, goods, obligations, skills), with
    /// its typed cause; nothing was changed.
    #[error("effects refused: {0}")]
    Mind(#[source] we_mind::MindError),
    /// A lower crate refused.
    #[error("{0}")]
    Lower(String),
    /// Snapshot could not be encoded or decoded.
    #[error("snapshot: {0}")]
    Snapshot(String),
    /// State machine misuse (captive).
    #[error("not allowed: {0}")]
    NotAllowed(&'static str),
}

/// Result alias.
pub type SimResult<T> = Result<T, SimError>;

pub(crate) fn bad(what: &'static str, why: impl Into<String>) -> SimError {
    SimError::BadInput {
        what,
        why: why.into(),
    }
}
