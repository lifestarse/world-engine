//! Genesis inputs (s01 4.2 [NEW] GenesisSpec, DECISIONS.md 10 and 13) and the tech tier vocabulary
//! (critic C2, s04b C.5).

use crate::error::ContractError;
use crate::keys::*;
use crate::scales::Sex;
use crate::validate::{Errs, Record};
use serde::{Deserialize, Serialize};
use we_core::error::InvalidReason;

scale!(
    /// Tech tier; index = s04 B.1 TECHS row.
    TechTier { Neolithic => "neolithic", Bronze => "bronze", Iron => "iron", Medieval => "medieval", EarlyModern => "early_modern", Industrial => "industrial", Modern => "modern" });

impl TechTier {
    /// "The middle agrarian tier" of C2 and the owner default "pre-industrial agrarian" (DECISIONS 13).
    pub const DEFAULT: TechTier = TechTier::Medieval;
    /// Fire cap (s04b C.5 rule 1): a species that cannot use fire never passes the Neolithic.
    pub fn capped_by_fire(self, can_use_fire: bool) -> TechTier {
        if can_use_fire {
            self
        } else {
            self.min(TechTier::Neolithic)
        }
    }
}

impl Default for TechTier {
    fn default() -> TechTier {
        TechTier::DEFAULT
    }
}

/// Can a species use fire on a planet (s04b C.5 rule 1): it makes fire, does not live in water, and an open fire burns in
/// its air ([`we_core::air::open_fire_lives`]).
pub fn can_use_fire(
    species_fire: bool,
    habitat: crate::scales::Habitat,
    o2_bar: f64,
    pressure_bar: f64,
) -> bool {
    species_fire
        && habitat != crate::scales::Habitat::Water
        && we_core::air::open_fire_lives(o2_bar, pressure_bar)
}

key_type!(
    /// A gift (knowledge granted from outside) of the chronicle model.
    GiftKey,
    crate::keys::is_dotted
);

/// Settings of the chronicle model (s04b part C).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChronicleConfig {
    #[serde(default)]
    pub gifts: Vec<GiftKey>,
    /// C.3.4 space colonies.
    #[serde(default)]
    pub space: bool,
    /// Bug C-3 fix.
    #[serde(default)]
    pub doom: bool,
    /// \[NEW\] The genesis asks for no level: its people live in a year of their own history before the machines, and
    /// `GenesisSpec.tech` becomes the level that history has in that year.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lived: bool,
}

/// WorldConfig.tech: where the tech tier of every species and year comes from (C2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TechConfig {
    /// Same tier for every species and year.
    Fixed(TechTier),
    /// 'initial' before the first change, else the tier of the last change with year <= year.
    Schedule {
        initial: TechTier,
        changes: Vec<(i64, TechTier)>,
    },
    /// Part C simulation.
    Chronicle(ChronicleConfig),
}

impl Default for TechConfig {
    fn default() -> TechConfig {
        TechConfig::Fixed(TechTier::DEFAULT)
    }
}

impl TechConfig {
    /// \[NEW\] The level of the world is that of the history of its people.
    pub fn of_history() -> TechConfig {
        TechConfig::Chronicle(ChronicleConfig {
            lived: true,
            ..ChronicleConfig::default()
        })
    }
    pub fn is_of_history(&self) -> bool {
        matches!(self, TechConfig::Chronicle(c) if c.lived)
    }
    /// The tier at a calendar year for Fixed and Schedule; None in Chronicle mode (the society crate
    /// simulates it).
    pub fn scheduled_tier(&self, year: i64) -> Option<TechTier> {
        match self {
            TechConfig::Fixed(t) => Some(*t),
            TechConfig::Schedule { initial, changes } => Some(
                changes
                    .iter()
                    .take_while(|(y, _)| *y <= year)
                    .last()
                    .map(|(_, t)| *t)
                    .unwrap_or(*initial),
            ),
            TechConfig::Chronicle(_) => None,
        }
    }
    /// Steps of the schedule in (from, to]; empty for Fixed; None in Chronicle mode.
    pub fn scheduled_changes(&self, from: i64, to: i64) -> Option<Vec<(i64, TechTier)>> {
        match self {
            TechConfig::Fixed(_) => Some(Vec::new()),
            TechConfig::Schedule { changes, .. } => Some(
                changes
                    .iter()
                    .filter(|(y, _)| *y > from && *y <= to)
                    .copied()
                    .collect(),
            ),
            TechConfig::Chronicle(_) => None,
        }
    }
    pub fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        if let TechConfig::Schedule { changes, .. } = self {
            e.rule(
                changes.windows(2).any(|w| w[0].0 >= w[1].0),
                "tech.changes",
                "years must strictly increase",
            );
        }
        e.finish()
    }
}

/// Which planet a genesis uses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanetPreset {
    /// An Earth-like preset planet and Sun-like host.
    Earth,
    /// A generated habitable planet whose host star is about this old (DECISIONS 13: 4.6 Gyr).
    Random { host_age_gyr: f64 },
    /// An exact address path (supercluster, cluster, galaxy, star, planet).
    Path([i64; 5]),
}

impl Default for PlanetPreset {
    fn default() -> PlanetPreset {
        PlanetPreset::Random {
            host_age_gyr: DEFAULT_HOST_AGE_GYR,
        }
    }
}

/// Host-star age of the default genesis planet, Gyr (DECISIONS 13; the Sun is 4.57 Gyr).
pub const DEFAULT_HOST_AGE_GYR: f64 = 4.6;
/// Ages of the host star a `PlanetPreset::Random` world can ask for, Gyr, both ends included. The
/// cosmos accepts the same range and refuses an age outside it (we-cosmos `chain::resolve_charted`).
pub const HOST_AGE_RANGE_GYR: (f64, f64) = (0.8, 12.0);

/// How a world's first observed persons are placed. No canon: every person field is optional and
/// drawn by the engine when None; none of the genesis persons is privileged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GenesisSpec {
    pub sex: Option<Sex>,
    pub age_years: Option<f64>,
    /// None = the lead sapient species of the biosphere, or the human on the Earth preset (see
    /// `GenesisSpec::wanted_species`).
    pub species: Option<SpeciesId>,
    /// Tech stage the society must have reached (`GenesisSpec::tier`). None = nobody asks for one: the history of the people
    /// says it under `ChronicleConfig::lived`, else it is the default. Any stage named here fixes the level of the world.
    pub tech: Option<TechTier>,
    /// Calendar (cosmic) year of the genesis: the only year tried, refused if it is before the snapshot of the
    /// planet, outside the time of its minds or not at the tier 'tech'. None = the first candidate year that has
    /// 'tech'.
    pub tech_year: Option<i64>,
    pub planet_preset: PlanetPreset,
    /// None = drawn by the names subsystem.
    pub name: Option<String>,
    /// Persons of the home settlement; also asked for in every other settlement with residents. Never more than
    /// its people.
    pub persons: u32,
    /// Settlements simulated in the Active tier at genesis (the rest are Statistical).
    pub active_settlements: u32,
}

impl Default for GenesisSpec {
    fn default() -> GenesisSpec {
        GenesisSpec {
            sex: None,
            age_years: None,
            species: None,
            tech: None,
            tech_year: None,
            planet_preset: PlanetPreset::default(),
            name: None,
            persons: 1,
            active_settlements: 1,
        }
    }
}

impl GenesisSpec {
    /// The tech stage of the society: the one asked for or found in its history, else the default.
    pub fn tier(&self) -> TechTier {
        self.tech.unwrap_or(TechTier::DEFAULT)
    }
    /// The species the genesis persons must have; None = the lead species of the biosphere. An Earth
    /// preset that names no species means the template human. The biosphere of a genesis and the
    /// placement of its home both ask here, so they agree.
    pub fn wanted_species(&self) -> Option<SpeciesId> {
        self.species
            .or(matches!(self.planet_preset, PlanetPreset::Earth).then_some(HUMAN_SPECIES))
    }
}

impl Record for GenesisSpec {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.opt_range("genesis.age_years", self.age_years, 0.0, 1.0e4);
        if let PlanetPreset::Random { host_age_gyr } = self.planet_preset {
            e.range(
                "genesis.host_age_gyr",
                host_age_gyr,
                HOST_AGE_RANGE_GYR.0,
                HOST_AGE_RANGE_GYR.1,
            );
        }
        if let Some(n) = &self.name {
            e.non_empty("genesis.name", n);
        }
        e.rule(
            self.tech_year.is_some_and(|y| y < 0),
            "genesis.tech_year",
            "a year is not negative",
        );
        if self.persons == 0 {
            e.bad("genesis.persons", InvalidReason::Empty);
        }
        e.rule(
            self.active_settlements == 0,
            "genesis.active_settlements",
            "at least one active settlement",
        );
        e.finish()
    }
}

/// The species and tech of a genesis person, as the home checks need them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeSpec {
    pub species_id: SpeciesId,
    pub tech: TechTier,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};

    #[test]
    fn tech_schedule() {
        let t = TechConfig::Schedule {
            initial: TechTier::Bronze,
            changes: vec![(100, TechTier::Iron), (200, TechTier::Medieval)],
        };
        assert_eq!(t.scheduled_tier(50), Some(TechTier::Bronze));
        assert_eq!(t.scheduled_tier(100), Some(TechTier::Iron));
        assert_eq!(t.scheduled_tier(250), Some(TechTier::Medieval));
        assert_eq!(
            t.scheduled_changes(100, 200).unwrap(),
            vec![(200, TechTier::Medieval)]
        );
        for y in 0..300 {
            let before = t.scheduled_tier(y - 1).unwrap();
            let now = t.scheduled_tier(y).unwrap();
            let steps = t.scheduled_changes(y - 1, y).unwrap();
            assert_eq!(
                before != now,
                !steps.is_empty(),
                "changes agree with tiers at {y}"
            );
        }
        assert!(t.errors().is_empty());
        let bad = TechConfig::Schedule {
            initial: TechTier::Bronze,
            changes: vec![(2, TechTier::Iron), (2, TechTier::Iron)],
        };
        assert_eq!(bad.errors().len(), 1);
        assert_eq!(
            TechConfig::default().scheduled_tier(-5),
            Some(TechTier::Medieval)
        );
        assert_eq!(TechTier::Modern.capped_by_fire(false), TechTier::Neolithic);
        assert!(!can_use_fire(
            true,
            crate::scales::Habitat::Water,
            0.21,
            1.0
        ));
        assert!(can_use_fire(true, crate::scales::Habitat::Land, 0.21, 1.0));
        assert!(!can_use_fire(true, crate::scales::Habitat::Land, 0.21, 3.0));
    }

    #[test]
    fn genesis_defaults_have_no_canon() {
        let g = GenesisSpec::default();
        assert!(
            g.sex.is_none() && g.age_years.is_none() && g.name.is_none() && g.species.is_none()
        );
        assert!(g.tech.is_none(), "the level grows from the world");
        assert_eq!(g.planet_preset, PlanetPreset::Random { host_age_gyr: 4.6 });
        let back: GenesisSpec = parse(&to_json(&g).unwrap()).unwrap();
        assert_eq!(back, g);
        assert_eq!(parse::<GenesisSpec>("{}").unwrap(), g);
        assert!(parse::<GenesisSpec>(r#"{"persons":0}"#).is_err());
        assert!(parse::<GenesisSpec>(r#"{"hero":true}"#).is_err());
    }

    #[test]
    fn the_earth_preset_means_the_human_unless_a_species_is_named() {
        let wanted = |planet_preset, species| {
            GenesisSpec {
                planet_preset,
                species,
                ..GenesisSpec::default()
            }
            .wanted_species()
        };
        assert_eq!(wanted(PlanetPreset::Earth, None), Some(HUMAN_SPECIES));
        assert_eq!(
            wanted(PlanetPreset::Earth, Some(SpeciesId(7))),
            Some(SpeciesId(7))
        );
        assert_eq!(wanted(PlanetPreset::default(), None), None);
        assert_eq!(
            wanted(PlanetPreset::Path([0; 5]), Some(SpeciesId(7))),
            Some(SpeciesId(7))
        );
    }

    #[test]
    fn the_genesis_year_is_not_negative() {
        let errors = |tech_year| {
            GenesisSpec {
                tech_year,
                ..GenesisSpec::default()
            }
            .errors()
        };
        for year in [None, Some(0), Some(4_600_000_000)] {
            assert!(errors(year).is_empty(), "{year:?}");
        }
        let e = errors(Some(-1));
        assert_eq!(
            e.iter().map(|x| x.field()).collect::<Vec<_>>(),
            [Some("genesis.tech_year")]
        );
    }

    #[test]
    fn the_host_age_has_a_range() {
        let errors = |host_age_gyr: f64| {
            GenesisSpec {
                planet_preset: PlanetPreset::Random { host_age_gyr },
                ..GenesisSpec::default()
            }
            .errors()
        };
        for age in [
            HOST_AGE_RANGE_GYR.0,
            DEFAULT_HOST_AGE_GYR,
            HOST_AGE_RANGE_GYR.1,
        ] {
            assert!(errors(age).is_empty(), "{age}");
        }
        for age in [-1.0, 0.0, 0.1, 0.79, 12.01, 50.0, f64::NAN, f64::INFINITY] {
            let e = errors(age);
            assert_eq!(e.len(), 1, "{age}: {e:?}");
            assert_eq!(e[0].field(), Some("genesis.host_age_gyr"), "{age}");
        }
    }
}
