//! Errors of the planet crate (ARCHITECTURE.md 5.6: one thiserror enum per crate).

use thiserror::Error;

/// Everything that can go wrong when generating, loading or querying a planet.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum PlanetError {
    /// Override keys the model does not know (sorted).
    #[error("unknown override keys: {0:?}")]
    UnknownKey(Vec<String>),
    /// A numeric override outside its inclusive range, or not finite.
    #[error("override {key} must be finite and in [{lo}, {hi}], got {got}")]
    OutOfRange { key: &'static str, lo: f64, hi: f64, got: f64 },
    /// An override of the wrong JSON type (a boolean where a number is expected, a float plate count...).
    #[error("override {key} has the wrong type")]
    BadType { key: String },
    /// A malformed explicit moon (missing or extra field, non-finite, out of range).
    #[error("bad moon {index}: {reason}")]
    BadMoon { index: usize, reason: &'static str },
    /// Two explicit moons closer than the Hill-stability gap.
    #[error("moon orbits unstable: two explicit moons are too close")]
    UnstableMoons,
    /// [NEW] (s03 7.7) an explicit moon inside 1.05 Roche radii or outside 0.45 Hill radii.
    #[error("explicit moon {index} cannot exist: {reason}")]
    ImpossibleMoon { index: usize, reason: &'static str },
    /// A stored planet of another model version.
    #[error("model version {found}, expected {expected}")]
    VersionMismatch { found: u32, expected: u32 },
    /// The stored fingerprint does not match the data (tampering or model drift).
    #[error("planet fingerprint mismatch")]
    FingerprintMismatch,
    /// Bad arguments of `refine` (level or patch size).
    #[error("bad refine arguments: {0}")]
    BadRefineArgs(&'static str),
    /// A stored planet whose arrays do not fit its grid, or that cannot be decoded.
    #[error("cannot decode planet: {0}")]
    Decode(String),
    /// A planet that cannot be encoded (canonical JSON refused a value).
    #[error("cannot encode planet: {0}")]
    Encode(String),
    /// A cell index outside the grid.
    #[error("cell {0} is outside the grid")]
    BadCell(u32),
    /// Non-finite coordinates given to a query.
    #[error("non-finite coordinate in {0}")]
    BadCoordinate(&'static str),
}
