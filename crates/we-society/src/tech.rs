//! Tech tiers, species parameters and settlement size tiers (s04 B.1).

use serde::{Deserialize, Serialize};
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpeciesId;
use we_contracts::scales::{Communication, Habitat};
use we_contracts::world::SpeciesProfile;

/// One row of the TECHS table (s04 B.1).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Tech {
    pub name: &'static str,
    /// Urban share.
    pub urban: f64,
    pub max_city: u64,
    /// Km per travel day (a standard day of 24 h with 8 h of marching: human endurance, not the planet).
    pub kmd: f64,
    /// Seafaring skill 0..1.
    pub sea: f64,
    pub reach_km: f64,
    /// Mobilisable share.
    pub army: f64,
    /// Value per head-year.
    pub output: f64,
    pub tax_cap: f64,
}

const fn t(
    name: &'static str,
    urban: f64,
    max_city: u64,
    kmd: f64,
    sea: f64,
    reach_km: f64,
    army: f64,
    output: f64,
    tax_cap: f64,
) -> Tech {
    Tech {
        name,
        urban,
        max_city,
        kmd,
        sea,
        reach_km,
        army,
        output,
        tax_cap,
    }
}

/// s04 B.1 table, index = TechTier index.
pub const TECHS: [Tech; 7] = [
    t(
        "neolithic",
        0.02,
        4_000,
        20.0,
        0.08,
        180.0,
        0.030,
        90.0,
        0.05,
    ),
    t(
        "bronze", 0.05, 50_000, 25.0, 0.25, 500.0, 0.020, 120.0, 0.08,
    ),
    t("iron", 0.09, 250_000, 30.0, 0.45, 900.0, 0.018, 150.0, 0.10),
    t(
        "medieval", 0.12, 400_000, 32.0, 0.60, 1200.0, 0.014, 180.0, 0.12,
    ),
    t(
        "early_modern",
        0.20,
        900_000,
        42.0,
        0.85,
        2500.0,
        0.014,
        260.0,
        0.16,
    ),
    t(
        "industrial",
        0.50,
        6_000_000,
        300.0,
        1.00,
        6000.0,
        0.010,
        900.0,
        0.22,
    ),
    t(
        "modern", 0.75, 30_000_000, 900.0, 1.00, 12000.0, 0.005, 6000.0, 0.38,
    ),
];

/// Number of tiers.
pub const TIERS: usize = 7;

/// People that a km2 of ideal land feeds with machines, by tier index; None = no machines there: the food of the land says how
/// many live on it (`crate::geo::FoodTest`).
pub fn machine_yield(tier: usize) -> Option<f64> {
    match tier {
        5 => Some(120.0),
        6 => Some(300.0),
        _ => None,
    }
}

/// People of a land with machines against its capacity in this table.
pub const MACHINES_FILL: f64 = 0.62;

/// The TECHS row of a tier.
pub fn tech(tier: TechTier) -> &'static Tech {
    &TECHS[tier.index().min(6)]
}

/// Tier by index (clamped).
pub fn tier_at(i: usize) -> TechTier {
    TechTier::from_index(i.min(6)).unwrap_or(TechTier::Modern)
}

/// s04b C.2 tech_of_rung: < 2 Neolithic, < 3 Bronze, < 4 Iron, < 6 Medieval, < 7 EarlyModern, < 10 Industrial, else Modern.
pub fn tier_from_rung(rung: u8) -> TechTier {
    match rung {
        0..=1 => TechTier::Neolithic,
        2 => TechTier::Bronze,
        3 => TechTier::Iron,
        4..=5 => TechTier::Medieval,
        6 => TechTier::EarlyModern,
        7..=9 => TechTier::Industrial,
        _ => TechTier::Modern,
    }
}

/// Cap on settlements per map (s04 B.1).
pub const MAX_SETTLEMENTS: usize = 2400;
/// People per unit Ks at unit fill (s04 A.1 civ_base / s04b CIV_BASE_YIELD).
pub const CIV_BASE_YIELD: f64 = 20.0;

/// DIET factor (s04 B.1) of a land with machines. Unknown diets count as omnivore \[NEW\] (Python rejects unknown keys).
pub fn diet_factor(diet: &str) -> f64 {
    match diet {
        "omnivore" => 1.0,
        "herbivore" => 0.9,
        "fungivore" => 0.7,
        "filter" => 0.6,
        "chemotroph" => 0.5,
        "carnivore" => 0.15,
        _ => 1.0,
    }
}

/// COMM factor (s04 B.1).
pub fn comm_factor(c: Communication) -> f64 {
    match c {
        Communication::Speech => 1.0,
        Communication::Song => 0.9,
        Communication::Sign => 0.8,
        Communication::Chemical => 0.5,
        Communication::Radio => 1.6,
    }
}

/// Species parameters the polity model needs (s04 B.1 Species).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Species {
    pub id: SpeciesId,
    pub habitat: Habitat,
    pub diet: String,
    pub fire: bool,
    pub density: f64,
    pub communication: Communication,
    pub lifespan_y: f64,
    pub maturity_y: f64,
    pub o2_min_bar: f64,
    pub t_min_c: f64,
    pub t_max_c: f64,
    pub p_min_bar: f64,
    pub p_max_bar: f64,
}

impl Species {
    pub fn from_profile(p: &SpeciesProfile) -> Species {
        Species {
            id: p.species_id,
            habitat: p.habitat,
            diet: p.diet.as_str().to_string(),
            fire: p.fire,
            density: if p.density > 0.0 { p.density } else { 1.0 },
            communication: p.communication,
            lifespan_y: p.lifespan_y.max(2.0),
            maturity_y: p.maturity_y.max(0.5).min(p.lifespan_y.max(2.0) * 0.9),
            o2_min_bar: p.o2_min_bar,
            t_min_c: p.t_min_c,
            t_max_c: p.t_max_c,
            p_min_bar: p.p_min_bar,
            p_max_bar: p.p_max_bar,
        }
    }
    fn preset(
        id: u64,
        habitat: Habitat,
        diet: &str,
        fire: bool,
        density: f64,
        c: Communication,
        life: f64,
        mat: f64,
        o2: f64,
        t: (f64, f64),
        p: (f64, f64),
    ) -> Species {
        Species {
            id: SpeciesId(id),
            habitat,
            diet: diet.to_string(),
            fire,
            density,
            communication: c,
            lifespan_y: life,
            maturity_y: mat,
            o2_min_bar: o2,
            t_min_c: t.0,
            t_max_c: t.1,
            p_min_bar: p.0,
            p_max_bar: p.1,
        }
    }
    /// Preset "human" (s04 B.1).
    pub fn human() -> Species {
        Species::preset(
            1,
            Habitat::Land,
            "omnivore",
            true,
            1.0,
            Communication::Speech,
            70.0,
            16.0,
            0.10,
            (-12.0, 38.0),
            (0.3, 3.0),
        )
    }
    /// Preset "aquatic".
    pub fn aquatic() -> Species {
        Species::preset(
            2,
            Habitat::Water,
            "filter",
            false,
            0.7,
            Communication::Song,
            90.0,
            18.0,
            0.0,
            (-2.0, 34.0),
            (0.0, 1000.0),
        )
    }
    /// Preset "cave".
    pub fn cave() -> Species {
        Species::preset(
            3,
            Habitat::Underground,
            "fungivore",
            true,
            0.5,
            Communication::Sign,
            120.0,
            25.0,
            0.0,
            (-60.0, 70.0),
            (0.05, 10.0),
        )
    }
    /// Preset "longlived".
    pub fn longlived() -> Species {
        Species::preset(
            4,
            Habitat::Land,
            "herbivore",
            true,
            0.35,
            Communication::Chemical,
            300.0,
            45.0,
            0.05,
            (-5.0, 42.0),
            (0.3, 3.0),
        )
    }
    /// The species can live in air of this oxygen and total pressure, bar.
    pub fn breathes(&self, o2_bar: f64, pressure_bar: f64) -> bool {
        o2_bar >= self.o2_min_bar
            && self.p_min_bar <= pressure_bar
            && pressure_bar <= self.p_max_bar
    }
    /// Whether the species makes fire in this air: the rule of the contract.
    pub fn fire_possible(&self, o2_bar: f64, pressure_bar: f64) -> bool {
        we_contracts::genesis::can_use_fire(self.fire, self.habitat, o2_bar, pressure_bar)
    }
    /// Stable text of the parameters (cache keys).
    pub fn cache_key(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Settlement size tiers by urban population (s04 B.1).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeTier {
    Hamlet,
    Village,
    Town,
    LargeTown,
    City,
    Metropolis,
}

impl SizeTier {
    pub fn key(self) -> &'static str {
        match self {
            SizeTier::Hamlet => "hamlet",
            SizeTier::Village => "village",
            SizeTier::Town => "town",
            SizeTier::LargeTown => "large_town",
            SizeTier::City => "city",
            SizeTier::Metropolis => "metropolis",
        }
    }
    pub fn rank(self) -> usize {
        self as usize
    }
}

/// <500 hamlet, <2000 village, <10000 town, <50000 large_town, <250000 city, else metropolis.
pub fn tier_of(urban: u64) -> SizeTier {
    match urban {
        0..=499 => SizeTier::Hamlet,
        500..=1999 => SizeTier::Village,
        2000..=9999 => SizeTier::Town,
        10_000..=49_999 => SizeTier::LargeTown,
        50_000..=249_999 => SizeTier::City,
        _ => SizeTier::Metropolis,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tech_ladder() {
        let want = [
            (0, TechTier::Neolithic),
            (2, TechTier::Bronze),
            (3, TechTier::Iron),
            (5, TechTier::Medieval),
            (6, TechTier::EarlyModern),
            (9, TechTier::Industrial),
            (10, TechTier::Modern),
            (16, TechTier::Modern),
        ];
        for (r, t) in want {
            assert_eq!(tier_from_rung(r), t, "rung {r}");
        }
        assert_eq!(tech(TechTier::Medieval).name, "medieval");
        assert_eq!(tech(TechTier::Medieval).army, 0.014);
        for (i, t) in TECHS.iter().enumerate() {
            assert_eq!(tier_at(i).key(), t.name);
        }
    }

    #[test]
    fn tiers_and_species() {
        assert_eq!(tier_of(499), SizeTier::Hamlet);
        assert_eq!(tier_of(500), SizeTier::Village);
        assert_eq!(tier_of(250_000), SizeTier::Metropolis);
        assert!(Species::human().fire_possible(0.21, 1.0));
        assert!(!Species::human().fire_possible(0.05, 1.0));
        assert!(!Species::aquatic().fire_possible(0.21, 1.0));
        assert_eq!(diet_factor("carnivore"), 0.15);
    }
}
