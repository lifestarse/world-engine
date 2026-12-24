//! The error enum of we-contracts (ARCHITECTURE.md 5.6). Variants name the offending field; refusals
//! are not errors (they are typed codes inside normal values, e.g. 'Verdict').

use we_core::error::{InvalidInput, InvalidReason};

/// Why a contract value was rejected. Python's TypeError cases are prevented by the type system;
/// what remains are value errors, unknown keys and failed lookups.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ContractError {
    /// A field outside its range, non-finite, empty, duplicated...
    #[error(transparent)]
    Invalid(#[from] InvalidInput),
    /// A cross-field rule failed ("a refusal carries no adjustments", "a != b", ...).
    #[error("{field}: {rule}")]
    Rule { field: &'static str, rule: &'static str },
    /// Key not in a closed scale.
    #[error("unknown {scale} key {key:?}")]
    UnknownKey { scale: &'static str, key: String },
    /// Key text that fails the key grammar of its kind.
    #[error("bad {kind} {key:?}")]
    BadKey { kind: &'static str, key: String },
    /// Lookup by id failed.
    #[error("{what} {id} not found")]
    NotFound { what: &'static str, id: String },
    /// An aggregate consistency check failed (population sums, home setup, ...).
    #[error("{what} inconsistent: {issue}")]
    Inconsistent { what: &'static str, issue: String },
    /// A text form (location grammar, JSON) could not be parsed.
    #[error("cannot parse {what}: {reason}")]
    Parse { what: &'static str, reason: String },
}

impl ContractError {
    pub fn invalid(field: &'static str, reason: InvalidReason) -> ContractError {
        ContractError::Invalid(InvalidInput::new(field, reason))
    }
    pub fn rule(field: &'static str, rule: &'static str) -> ContractError {
        ContractError::Rule { field, rule }
    }
    pub fn not_found(what: &'static str, id: impl core::fmt::Display) -> ContractError {
        ContractError::NotFound { what, id: id.to_string() }
    }
    /// The offending field, when the error names one.
    pub fn field(&self) -> Option<&'static str> {
        match self {
            ContractError::Invalid(i) => Some(i.field),
            ContractError::Rule { field, .. } => Some(field),
            _ => None,
        }
    }
}

pub type ContractResult<T> = Result<T, ContractError>;

/// Why a subsystem port (`PlanetCosmos`, `Life`) could not answer. Ports never fold bad input into
/// some other value and never panic: the caller gets the cause.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PortError {
    /// An address path outside the tree (a component outside its fan-out, a negative index...).
    #[error("bad address: {0}")]
    BadAddress(String),
    /// A planet ref whose id does not match its path.
    #[error("planet ref is forged: the id does not match the path")]
    ForgedRef,
    /// An argument outside its domain (a non-finite year, a negative age...).
    #[error("bad argument: {0}")]
    BadArg(String),
    /// The model behind the port failed to build what was asked (planet, sky, biosphere...).
    #[error("{what} unavailable: {reason}")]
    Unavailable { what: &'static str, reason: String },
}

pub type PortResult<T> = Result<T, PortError>;
