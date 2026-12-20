//! Errors (ARCHITECTURE.md 5.6). Three kinds of "not ok" are kept apart: invalid input (`Err`),
//! missing data (`gap::Gap`), and in-world refusals (typed codes inside `Ok` values, owned by upper crates).

use serde::Serialize;

/// Why a field was rejected.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InvalidReason {
    NonFinite,
    OutOfRange { lo: f64, hi: f64, got: f64 },
    Empty,
    Negative,
    Duplicate,
    Unknown,
    Other(&'static str),
}

impl core::fmt::Display for InvalidReason {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            InvalidReason::NonFinite => f.write_str("not finite"),
            InvalidReason::OutOfRange { lo, hi, got } => write!(f, "{got} outside [{lo}, {hi}]"),
            InvalidReason::Empty => f.write_str("empty"),
            InvalidReason::Negative => f.write_str("negative"),
            InvalidReason::Duplicate => f.write_str("duplicate"),
            InvalidReason::Unknown => f.write_str("unknown"),
            InvalidReason::Other(s) => f.write_str(s),
        }
    }
}

/// Shared building block of every crate's error enum. The field name, not the message, carries meaning.
#[derive(Clone, Debug, PartialEq, Serialize, thiserror::Error)]
#[error("invalid {field}: {reason}")]
pub struct InvalidInput {
    pub field: &'static str,
    pub reason: InvalidReason,
}

impl InvalidInput {
    pub fn new(field: &'static str, reason: InvalidReason) -> InvalidInput {
        InvalidInput { field, reason }
    }
}

/// The error enum of we-core.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CoreError {
    #[error(transparent)]
    Invalid(#[from] InvalidInput),
    #[error(transparent)]
    Time(#[from] crate::time::TimeError),
    #[error(transparent)]
    Canon(#[from] crate::canon::CanonError),
    #[error(transparent)]
    Store(#[from] crate::record::StoreError),
    #[error(transparent)]
    Ledger(#[from] crate::ledger::LedgerError),
    #[error(transparent)]
    Data(#[from] crate::data::DataError),
}

pub type CoreResult<T> = Result<T, CoreError>;
