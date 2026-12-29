//! Errors of the cosmos crate (ARCHITECTURE.md 5.6: one thiserror enum per crate).

use thiserror::Error;
use we_astro::AstroError;
use we_contracts::error::{ContractError, PortError};
use we_contracts::keys::SpeciesId;
use we_planet::PlanetError;
use we_sky::SkyError;

/// Everything that can go wrong in the address tree, the planet service, life and assembly.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum CosmosError {
    /// An address path longer than nine levels.
    #[error("address path has {0} levels, at most 9 are allowed")]
    PathTooLong(usize),
    /// A path component outside its parent's fan-out.
    #[error("address component {index} = {value} is outside 0..{fanout}")]
    BadComponent {
        index: usize,
        value: u64,
        fanout: u64,
    },
    /// A negative component of a contract path: no level has one, whatever its fan-out.
    #[error("address component {index} = {value} is negative")]
    NegativeComponent { index: usize, value: i64 },
    /// A path of the wrong depth for the call (a planet needs 5 levels, a system 4...).
    #[error("address has {got} levels, {want} are required")]
    WrongDepth { got: usize, want: usize },
    /// A planet ref whose id does not match its path (s02 3.9 "forged ref").
    #[error("planet ref is forged: the id does not match the path")]
    ForgedRef,
    /// The life service was given a bad setting or a bad age.
    #[error("life: {0}")]
    Life(&'static str),
    /// The founder biosphere cannot live on this planet. A genesis that asks for no species gives this
    /// when no native can live there either.
    #[error("the template species cannot live on this planet")]
    FounderUnfit,
    /// A genesis asks for a species that the planet does not have.
    #[error("species {0} is not in the biosphere of this planet")]
    MissingSpecies(SpeciesId),
    /// The sky system of a planet cannot be built, so no full model exists for it.
    #[error("no sky system for this planet: {0}")]
    NoSky(String),
    /// [NEW] The star has no planet with this number.
    #[error("this star has {have} planets, there is no planet {slot}")]
    NoPlanet { slot: u64, have: usize },
    /// [NEW] A planet of gas: there is no ground, so no surface, sea or life of this model.
    #[error("a planet of gas has no ground")]
    NoGround,
    /// A stored audit record does not match the regenerated model (model drift, s03 4.3).
    #[error("model drift: {what} fingerprint differs from the record")]
    Drift { what: &'static str },
    /// A query radius or argument outside its supported range.
    #[error("bad argument: {0}")]
    BadArg(&'static str),
    /// A contract record (species profile, planet conditions) that breaks one of its own rules.
    #[error("bad argument: {0}")]
    BadRecord(#[from] ContractError),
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

/// What a port caller sees of an error of this crate: the kind says whose fault it is, the text keeps
/// the cause. `PortError::BadArg` prints its own "bad argument: ", so it takes the bare text.
impl From<CosmosError> for PortError {
    fn from(e: CosmosError) -> PortError {
        match e {
            CosmosError::PathTooLong(_)
            | CosmosError::BadComponent { .. }
            | CosmosError::NegativeComponent { .. }
            | CosmosError::WrongDepth { .. }
            | CosmosError::NoPlanet { .. } => PortError::BadAddress(e.to_string()),
            CosmosError::ForgedRef => PortError::ForgedRef,
            CosmosError::Life(_) | CosmosError::MissingSpecies(_) => {
                PortError::BadArg(e.to_string())
            }
            CosmosError::BadArg(rule) => PortError::BadArg(rule.to_string()),
            CosmosError::BadRecord(broken) => PortError::BadArg(broken.to_string()),
            CosmosError::FounderUnfit => PortError::Unavailable {
                what: "biosphere",
                reason: e.to_string(),
            },
            CosmosError::NoSky(_)
            | CosmosError::NoGround
            | CosmosError::Drift { .. }
            | CosmosError::Planet(_)
            | CosmosError::Astro(_)
            | CosmosError::Sky(_) => PortError::Unavailable {
                what: "planet model",
                reason: e.to_string(),
            },
        }
    }
}

/// Result alias of the crate.
pub type CosmosResult<T> = Result<T, CosmosError>;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every variant, the port error it becomes and the text a port caller reads.
    #[test]
    fn every_error_reaches_the_port_with_its_kind_and_cause() {
        let address = |s: &str| PortError::BadAddress(s.to_string());
        let arg = |s: &str| PortError::BadArg(s.to_string());
        let planet = |s: &str| PortError::Unavailable {
            what: "planet model",
            reason: s.to_string(),
        };
        let life = |s: &str| PortError::Unavailable {
            what: "biosphere",
            reason: s.to_string(),
        };
        let table = [
            (
                CosmosError::PathTooLong(10),
                address("address path has 10 levels, at most 9 are allowed"),
                "bad address: address path has 10 levels, at most 9 are allowed",
            ),
            (
                CosmosError::BadComponent {
                    index: 4,
                    value: 12,
                    fanout: 7,
                },
                address("address component 4 = 12 is outside 0..7"),
                "bad address: address component 4 = 12 is outside 0..7",
            ),
            (
                CosmosError::NegativeComponent {
                    index: 0,
                    value: -1,
                },
                address("address component 0 = -1 is negative"),
                "bad address: address component 0 = -1 is negative",
            ),
            (
                CosmosError::WrongDepth { got: 4, want: 5 },
                address("address has 4 levels, 5 are required"),
                "bad address: address has 4 levels, 5 are required",
            ),
            (
                CosmosError::ForgedRef,
                PortError::ForgedRef,
                "planet ref is forged: the id does not match the path",
            ),
            (
                CosmosError::Life("year must be finite"),
                arg("life: year must be finite"),
                "bad argument: life: year must be finite",
            ),
            (
                CosmosError::BadArg("subdiv must be in 2..=7"),
                arg("subdiv must be in 2..=7"),
                "bad argument: subdiv must be in 2..=7",
            ),
            (
                CosmosError::from(ContractError::rule(
                    "species.tech_cap",
                    "above the highest tech tier",
                )),
                arg("species.tech_cap: above the highest tech tier"),
                "bad argument: species.tech_cap: above the highest tech tier",
            ),
            (
                CosmosError::MissingSpecies(SpeciesId(12)),
                arg("species sp_000000000000000c is not in the biosphere of this planet"),
                "bad argument: species sp_000000000000000c is not in the biosphere of this planet",
            ),
            (
                CosmosError::FounderUnfit,
                life("the template species cannot live on this planet"),
                "biosphere unavailable: the template species cannot live on this planet",
            ),
            (
                CosmosError::NoSky("no orbit".to_string()),
                planet("no sky system for this planet: no orbit"),
                "planet model unavailable: no sky system for this planet: no orbit",
            ),
            (
                CosmosError::Drift { what: "sky" },
                planet("model drift: sky fingerprint differs from the record"),
                "planet model unavailable: model drift: sky fingerprint differs from the record",
            ),
            (
                CosmosError::Planet(PlanetError::FingerprintMismatch),
                planet("planet fingerprint mismatch"),
                "planet model unavailable: planet fingerprint mismatch",
            ),
            (
                CosmosError::Astro("no star".to_string()),
                planet("astro: no star"),
                "planet model unavailable: astro: no star",
            ),
            (
                CosmosError::Sky("no moon".to_string()),
                planet("sky: no moon"),
                "planet model unavailable: sky: no moon",
            ),
        ];
        for (error, want, text) in table {
            let got = PortError::from(error.clone());
            assert_eq!(got, want, "{error:?}");
            assert_eq!(got.to_string(), text, "{error:?}");
        }
    }

    /// Inside the crate's own errors a broken record reads like any other bad argument, rule included.
    #[test]
    fn a_broken_record_names_the_field_and_the_rule() {
        let e = CosmosError::from(ContractError::rule(
            "o2_bar",
            "partial pressure above total",
        ));
        assert_eq!(
            e.to_string(),
            "bad argument: o2_bar: partial pressure above total"
        );
    }
}
