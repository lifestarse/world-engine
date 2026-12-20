//! The one error enum of we-astro (ARCHITECTURE.md 5.6). Variants name the offending field or body.

use we_core::error::{InvalidInput, InvalidReason};

/// Every failure of a stars or orbits query. Invalid input is `Err`; in-world outcomes are data.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum AstroError {
    /// A numeric argument was non-finite, negative or out of range.
    #[error(transparent)]
    Invalid(#[from] InvalidInput),
    /// An event kind name that is not in the KINDS table (p1 3.5.8).
    #[error("unknown event kind: {0}")]
    UnknownKind(String),
    /// A time that must stay finite became infinite (p1 3.8).
    #[error("time not finite")]
    TimeNotFinite,
    /// A saved state with a version this build cannot read.
    #[error("unsupported version {0}")]
    UnsupportedVersion(u32),
    /// A state vector with non-negative orbital energy (p2 3.4).
    #[error("orbit is not elliptic")]
    NotElliptic,
    /// A body name that is not part of the system.
    #[error("unknown body: {0}")]
    UnknownBody(String),
    /// A moon queried before its birth (p2 3.9).
    #[error("{name} does not exist yet at t = {t}")]
    NotYetBorn { name: String, t: f64 },
    /// A parameter outside the domain of a formula.
    #[error("bad parameter: {0}")]
    BadParam(&'static str),
    /// A serialized system or state that does not parse or fails validation.
    #[error("schema: {0}")]
    Schema(String),
}

/// Result alias of the crate.
pub type AstroResult<T> = Result<T, AstroError>;

pub(crate) fn invalid(field: &'static str, reason: InvalidReason) -> AstroError {
    AstroError::Invalid(InvalidInput::new(field, reason))
}

/// "number": finite.
pub(crate) fn number(field: &'static str, x: f64) -> AstroResult<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(invalid(field, InvalidReason::NonFinite))
    }
}

/// "positive": finite and > 0.
pub(crate) fn positive(field: &'static str, x: f64) -> AstroResult<f64> {
    let x = number(field, x)?;
    if x > 0.0 {
        Ok(x)
    } else {
        Err(invalid(field, InvalidReason::OutOfRange { lo: 0.0, hi: f64::MAX, got: x }))
    }
}

/// "non_negative": finite and >= 0.
pub(crate) fn non_negative(field: &'static str, x: f64) -> AstroResult<f64> {
    let x = number(field, x)?;
    if x >= 0.0 {
        Ok(x)
    } else {
        Err(invalid(field, InvalidReason::Negative))
    }
}

/// Finite and inside [lo, hi].
pub(crate) fn in_range(field: &'static str, x: f64, lo: f64, hi: f64) -> AstroResult<f64> {
    let x = number(field, x)?;
    if (lo..=hi).contains(&x) {
        Ok(x)
    } else {
        Err(invalid(field, InvalidReason::OutOfRange { lo, hi, got: x }))
    }
}
