//! The error enum of we-checks (ARCHITECTURE.md 5.6). Invalid input is an `Err`; an in-world "no" (an
//! impossible check, a refused persuasion) is a typed value inside `Ok`.

use crate::combat::Budget;
use crate::ids::GroundId;
use we_core::error::{InvalidInput, InvalidReason};
use we_core::scale::SkillId;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CheckError {
    #[error(transparent)]
    Invalid(#[from] InvalidInput),
    #[error("unknown skill {0:?}")]
    UnknownSkill(SkillId),
    #[error("skill name already registered: {0}")]
    DuplicateSkill(String),
    #[error("not enough {0:?} left in the turn")]
    NotEnough(Budget),
    /// A stored attack or damage record whose digest does not match its content.
    #[error("record content does not match its digest")]
    Tampered,
    /// A record used with another exchange (other attacker, defender, weapon or armour). The field names it.
    #[error("record belongs to another exchange: {0}")]
    Mismatch(&'static str),
    #[error("ground {0} reused with different content")]
    GroundConflict(GroundId),
    #[error("unknown catalog entry {0}")]
    UnknownEntry(String),
    #[error("catalog does not parse: {0}")]
    Catalog(String),
}

/// Result alias of this crate.
pub type Res<T> = Result<T, CheckError>;

/// Finite check for a public numeric input.
pub(crate) fn finite(x: f64, field: &'static str) -> Result<f64, CheckError> {
    Ok(we_core::math::finite(x, field)?)
}

/// Finite and >= 0.
pub(crate) fn non_negative(x: f64, field: &'static str) -> Result<f64, CheckError> {
    let x = finite(x, field)?;
    if x < 0.0 {
        return Err(InvalidInput::new(field, InvalidReason::Negative).into());
    }
    Ok(x)
}

/// Finite and in [lo, hi].
pub(crate) fn in_range(x: f64, lo: f64, hi: f64, field: &'static str) -> Result<f64, CheckError> {
    Ok(we_core::math::in_range(x, lo, hi, field)?)
}

/// Clamp after a finite check (p6 3.0: `clamp` rejects NaN and infinity).
pub(crate) fn clamp_finite(x: f64, lo: f64, hi: f64, field: &'static str) -> Result<f64, CheckError> {
    Ok(we_core::math::clamp(finite(x, field)?, lo, hi))
}
