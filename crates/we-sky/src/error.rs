//! The error enum of we-sky (ARCHITECTURE.md 5.6): variants name the rule that failed, no prose.

use we_core::error::{InvalidInput, InvalidReason};
use we_core::time::TimeError;

/// Every way a sky, tide or weather query can be refused as invalid input.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SkyError {
    #[error(transparent)]
    Invalid(#[from] InvalidInput),
    #[error(transparent)]
    Time(#[from] TimeError),
    /// p3 3.3 step 2: periapsis closer than 1.1 stellar radii.
    #[error("periapsis inside the star")]
    PeriapsisInsideStar,
    /// p3 3.3 step 6: omega^2 R^3 / (G m) >= 1.
    #[error("rotation beyond breakup")]
    BreakupRotation,
    /// p3 4: moon index not among the survivors.
    #[error("unknown moon {0}")]
    UnknownMoon(usize),
    /// A scan would need more steps than its hard bound (p3 3.6, 3.9): `MAX_SCAN_STEPS` or
    /// `MAX_TOTAL_SCAN_STEPS` in consts.rs, or `MAX_EVENT_WINDOW_H` in weather/extras.rs for the
    /// weather event scan, whose steps are the hours of the window.
    #[error("scan too long: {steps} steps")]
    ScanTooLong { steps: u64 },
    /// p3 3.6: daily insolation of a slow or locked rotator needs a longitude.
    #[error("longitude required for this planet")]
    LongitudeRequired,
    /// p4 2.1: a climate map rule failed (the code names it).
    #[error("climate map: {0}")]
    Climate(&'static str),
    /// p4 3.15: state version differs.
    #[error("weather state version mismatch")]
    StateVersion,
    /// p4 3.15: supplied climate does not hash to the stored climate hash.
    #[error("climate does not match the saved hash")]
    ClimateMismatch,
    /// p4 3.15: slim state and no climate supplied.
    #[error("climate missing from state")]
    ClimateMissing,
    /// p3 4 system_from_json: unknown version or broken JSON.
    #[error("system state: {0}")]
    SystemState(&'static str),
}

pub type SkyResult<T> = Result<T, SkyError>;

/// A finite number or an `Invalid` error naming the field.
pub(crate) fn fin(x: f64, field: &'static str) -> SkyResult<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(InvalidInput::new(field, InvalidReason::NonFinite).into())
    }
}

/// A finite number inside [lo, hi] (inclusive).
pub(crate) fn within(x: f64, lo: f64, hi: f64, field: &'static str) -> SkyResult<f64> {
    let x = fin(x, field)?;
    if x < lo || x > hi {
        return Err(InvalidInput::new(field, InvalidReason::OutOfRange { lo, hi, got: x }).into());
    }
    Ok(x)
}

/// An invalid-input error with a free reason.
pub(crate) fn invalid(field: &'static str, why: &'static str) -> SkyError {
    InvalidInput::new(field, InvalidReason::Other(why)).into()
}
