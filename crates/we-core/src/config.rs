//! Config validation vocabulary. Every params struct (`BodyParams`, `FightParams`, `WorldConfig`, ...)
//! implements `Validate`. `Option` fields mean "undecided": the mechanics that need them report gaps.

use crate::error::InvalidReason;
use serde::Serialize;

/// Where a default came from; reported by `we config --pending`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// Taken from a cited source (the citation).
    Sourced(&'static str),
    /// Proposed by a spec, not verified.
    Proposed,
    /// Decided by the owner (DECISIONS.md).
    Decided,
}

/// One invalid config key.
#[derive(Clone, Debug, PartialEq, Serialize, thiserror::Error)]
#[error("config {key}: {reason}")]
pub struct ConfigError {
    pub key: &'static str,
    pub reason: InvalidReason,
}

impl ConfigError {
    pub fn new(key: &'static str, reason: InvalidReason) -> ConfigError {
        ConfigError { key, reason }
    }
}

/// An undecided key and why it matters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PendingKey {
    pub key: &'static str,
    pub why: &'static str,
}

/// Implemented by every params struct.
pub trait Validate {
    fn validate(&self) -> Vec<ConfigError>;
    /// Option fields that are None: the mechanics that need them will report gaps.
    fn pending(&self) -> Vec<PendingKey> {
        Vec::new()
    }
    /// Ok if `validate` found nothing.
    fn check(&self) -> Result<(), Vec<ConfigError>> {
        let errs = self.validate();
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs)
        }
    }
}

/// Helpers for writing `validate` bodies.
pub mod rules {
    use super::ConfigError;
    use crate::error::InvalidReason;

    /// Push an error if x is not finite or outside [lo, hi].
    pub fn range(errs: &mut Vec<ConfigError>, key: &'static str, x: f64, lo: f64, hi: f64) {
        if !x.is_finite() {
            errs.push(ConfigError::new(key, InvalidReason::NonFinite));
        } else if x < lo || x > hi {
            errs.push(ConfigError::new(key, InvalidReason::OutOfRange { lo, hi, got: x }));
        }
    }
    /// Push an error if x is not a finite share in [0, 1].
    pub fn share(errs: &mut Vec<ConfigError>, key: &'static str, x: f64) {
        range(errs, key, x, 0.0, 1.0)
    }
    /// Push an error if x is not finite and > 0.
    pub fn positive(errs: &mut Vec<ConfigError>, key: &'static str, x: f64) {
        if !x.is_finite() {
            errs.push(ConfigError::new(key, InvalidReason::NonFinite));
        } else if x <= 0.0 {
            errs.push(ConfigError::new(key, InvalidReason::Negative));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct P {
        share: f64,
        speed: f64,
        undecided: Option<f64>,
    }
    impl Validate for P {
        fn validate(&self) -> Vec<ConfigError> {
            let mut e = Vec::new();
            rules::share(&mut e, "p.share", self.share);
            rules::positive(&mut e, "p.speed", self.speed);
            e
        }
        fn pending(&self) -> Vec<PendingKey> {
            if self.undecided.is_none() {
                vec![PendingKey { key: "p.undecided", why: "needed by the x mechanic" }]
            } else {
                vec![]
            }
        }
    }

    #[test]
    fn validate_and_pending() {
        assert!(P { share: 0.5, speed: 1.0, undecided: Some(1.0) }.check().is_ok());
        let bad = P { share: 1.5, speed: 0.0, undecided: None };
        let errs = bad.validate();
        assert_eq!(errs.len(), 2);
        assert_eq!(errs[0].key, "p.share");
        assert_eq!(bad.pending()[0].key, "p.undecided");
        assert_eq!(errs[1].to_string(), "config p.speed: negative");
        assert_eq!(serde_json::to_string(&Provenance::Sourced("p6 3.2")).unwrap(), "{\"sourced\":\"p6 3.2\"}");
    }
}
