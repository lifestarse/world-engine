//! Typed errors of the mind, person and agency crate (s07 Dropped: Russian error strings become enums).

use thiserror::Error;
use we_core::scale::SkillId;

/// Every refusal or invalid input of this crate.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum MindError {
    #[error("unknown skill {0:?}")]
    UnknownSkill(SkillId),
    #[error("tenure years must be finite and >= 0 (got {0})")]
    BadYears(f64),
    #[error("emotion strength must be 1..=10 (got {0})")]
    BadStrength(u8),
    #[error("unknown key {scale}: {key}")]
    UnknownKey { scale: &'static str, key: String },
    #[error("fear only from own perception: event perceived by another person")]
    PerceiverMismatch,
    #[error("invalid argument {field}: {why}")]
    BadArg { field: &'static str, why: &'static str },
    #[error("stock of {good} would go below zero")]
    StockNegative { good: String },
    #[error("not enough cash: have {have}, need {need}")]
    Overdraft { have: i64, need: i64 },
    #[error("transfer to oneself")]
    SelfTransfer,
    #[error("amount must be positive")]
    NonPositive,
    #[error("unknown party {0}")]
    UnknownParty(String),
    #[error("check degree 0 does not exist")]
    BadDegree,
    #[error("obligation {0} not found")]
    NoObligation(String),
    #[error("obligation is not open")]
    NotOpen,
    #[error("payment exceeds what is owed")]
    Overpay,
    #[error("checks kernel: {0}")]
    Checks(String),
    #[error("conservation broken: {0}")]
    Conservation(String),
}

impl From<we_checks::CheckError> for MindError {
    fn from(e: we_checks::CheckError) -> Self {
        MindError::Checks(e.to_string())
    }
}

/// Result alias.
pub type MindResult<T> = Result<T, MindError>;

/// Shorthand for an argument error.
pub(crate) fn bad(field: &'static str, why: &'static str) -> MindError {
    MindError::BadArg { field, why }
}
