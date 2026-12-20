//! Errors of the environment crate (one enum per crate, ARCHITECTURE.md 5.6).

use thiserror::Error;

/// Every failure of this crate. Missing inputs are `Gap`s, not errors; errors are malformed inputs.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum EnvironError {
    /// A numeric input is not finite or out of its documented range.
    #[error("invalid input {field}: {why}")]
    Invalid { field: &'static str, why: &'static str },
    /// An embedded data table failed to load or validate.
    #[error("data table {table}: {why}")]
    Data { table: &'static str, why: String },
    /// An id that is not in the state (fire cell, source, room).
    #[error("unknown {what} {id}")]
    Unknown { what: &'static str, id: String },
    /// A call that the state does not allow (link to itself, ignite a burnt cell...).
    #[error("refused {what}: {why}")]
    Refused { what: &'static str, why: &'static str },
    /// An error of the sky crate (light, shortwave).
    #[error("sky: {0}")]
    Sky(String),
    /// An error of the planet crate (refine).
    #[error("planet: {0}")]
    Planet(String),
}

/// Result alias.
pub type EnvResult<T> = Result<T, EnvironError>;

impl From<we_sky::SkyError> for EnvironError {
    fn from(e: we_sky::SkyError) -> Self {
        EnvironError::Sky(e.to_string())
    }
}

impl From<we_planet::PlanetError> for EnvironError {
    fn from(e: we_planet::PlanetError) -> Self {
        EnvironError::Planet(e.to_string())
    }
}

/// Finite check.
pub fn fin(x: f64, field: &'static str) -> EnvResult<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(EnvironError::Invalid { field, why: "not finite" })
    }
}

/// Finite and >= 0.
pub fn nonneg(x: f64, field: &'static str) -> EnvResult<f64> {
    if x.is_finite() && x >= 0.0 {
        Ok(x)
    } else {
        Err(EnvironError::Invalid { field, why: "must be finite and >= 0" })
    }
}

/// Finite and > 0.
pub fn positive(x: f64, field: &'static str) -> EnvResult<f64> {
    if x.is_finite() && x > 0.0 {
        Ok(x)
    } else {
        Err(EnvironError::Invalid { field, why: "must be finite and > 0" })
    }
}
