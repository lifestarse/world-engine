//! Errors of the space crate (invalid input; refusals are typed values inside `Ok`).

use thiserror::Error;

/// Invalid input or a broken invariant of the space crate.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum SpaceError {
    #[error("unknown place {0}")]
    UnknownPlace(String),
    #[error("unknown door {0}")]
    UnknownDoor(String),
    #[error("unknown person {0}")]
    UnknownPerson(String),
    #[error("unknown item {0}")]
    UnknownItem(String),
    #[error("{0} is already placed")]
    AlreadyPlaced(String),
    #[error("{0} is already in transit")]
    InTransit(String),
    #[error("{0} is already at the destination")]
    AlreadyThere(String),
    #[error("{0} opens onto no street")]
    NoStreet(String),
    #[error("no travel time for {0}")]
    NoMinutes(String),
    #[error("cannot move: speed {0} m/s")]
    CannotMove(f64),
    #[error("invalid {field}: {reason}")]
    Invalid { field: &'static str, reason: &'static str },
    #[error("contract: {0}")]
    Contract(String),
}

impl SpaceError {
    pub fn invalid(field: &'static str, reason: &'static str) -> SpaceError {
        SpaceError::Invalid { field, reason }
    }
}

impl From<we_contracts::ContractError> for SpaceError {
    fn from(e: we_contracts::ContractError) -> Self {
        SpaceError::Contract(e.to_string())
    }
}

pub type SpaceResult<T> = Result<T, SpaceError>;

/// A finite number or an `Invalid` error.
pub fn finite(x: f64, field: &'static str) -> SpaceResult<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(SpaceError::invalid(field, "not finite"))
    }
}
