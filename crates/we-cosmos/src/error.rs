//! Errors of the cosmos crate (ARCHITECTURE.md 5.6: one thiserror enum per crate).

use thiserror::Error;
use we_astro::AstroError;
use we_contracts::error::PortError;
use we_planet::PlanetError;
use we_sky::SkyError;

/// Everything that can go wrong in the address tree, the planet service, life and assembly.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum CosmosError {
    /// An address path longer than nine levels.
    #[error("address path has {0} levels, at most 9 are allowed")]
    PathTooLong(usize),
    /// A path component outside its parent's fan-out (or negative).
    #[error("address component {index} = {value} is outside 0..{fanout}")]
    BadComponent { index: usize, value: i128, fanout: u64 },
    /// A path of the wrong depth for the call (a planet needs 5 levels, a system 4...).
    #[error("address has {got} levels, {want} are required")]
    WrongDepth { got: usize, want: usize },
    /// A planet ref whose id does not match its path (s02 3.9 "forged ref").
    #[error("planet ref is forged: the id does not match the path")]
    ForgedRef,
    /// The life service was given a bad setting or a bad age.
    #[error("life: {0}")]
    Life(&'static str),
    /// The founder (genesis) biosphere cannot live on this planet.
    #[error("the template species cannot live on this planet")]
    FounderUnfit,
    /// The sky system of a planet cannot be built, so no full model exists for it.
    #[error("no sky system for this planet: {0}")]
    NoSky(String),
    /// A stored audit record does not match the regenerated model (model drift, s03 4.3).
    #[error("model drift: {what} fingerprint differs from the record")]
    Drift { what: &'static str },
    /// A query radius or argument outside its supported range.
    #[error("bad argument: {0}")]
    BadArg(&'static str),
    #[error(transparent)]
    Planet(#[from] PlanetError),
    #[error("astro: {0}")]
    Astro(String),
    #[error("sky: {0}")]
    Sky(String),
}

impl From<AstroError> for CosmosError {
    fn from(e: AstroError) -> CosmosError {
        CosmosError::Astro(e.to_string())
    }
}

impl From<SkyError> for CosmosError {
    fn from(e: SkyError) -> CosmosError {
        CosmosError::Sky(e.to_string())
    }
}

/// What a port caller sees of an error of this crate.
impl From<CosmosError> for PortError {
    fn from(e: CosmosError) -> PortError {
        match e {
            CosmosError::PathTooLong(_) | CosmosError::BadComponent { .. } | CosmosError::WrongDepth { .. } => PortError::BadAddress(e.to_string()),
            CosmosError::ForgedRef => PortError::ForgedRef,
            CosmosError::Life(_) | CosmosError::BadArg(_) => PortError::BadArg(e.to_string()),
            CosmosError::FounderUnfit => PortError::Unavailable { what: "biosphere", reason: e.to_string() },
            CosmosError::NoSky(_) | CosmosError::Drift { .. } | CosmosError::Planet(_) | CosmosError::Astro(_) | CosmosError::Sky(_) => {
                PortError::Unavailable { what: "planet model", reason: e.to_string() }
            }
        }
    }
}

/// Result alias of the crate.
pub type CosmosResult<T> = Result<T, CosmosError>;
