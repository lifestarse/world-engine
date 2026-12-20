//! Generic fauna tables (s03 3.36): which familiar animals can live under a BioCard, and what the
//! sapient species hunt. Behaviour belongs to the creatures subsystem; these are data and filters.

use super::species::{BioCard, Species};
use super::tables::{Air, Diet, Habitat, Sense};
use serde::{Deserialize, Serialize};

/// The generic animals.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Animal {
    Worm,
    Ant,
    Beetle,
    Spider,
    Mouse,
    Rat,
    Bird,
    Dog,
    Bat,
    Butterfly,
    Fly,
    Dragonfly,
    Frog,
    Lizard,
    Snake,
    Fish,
    Krill,
    Jellyfish,
    Snail,
    Squid,
    Eel,
}

use Animal as A;

impl Animal {
    pub const ALL: [Animal; 21] = [
        A::Worm, A::Ant, A::Beetle, A::Spider, A::Mouse, A::Rat, A::Bird, A::Dog, A::Bat, A::Butterfly, A::Fly, A::Dragonfly, A::Frog, A::Lizard,
        A::Snake, A::Fish, A::Krill, A::Jellyfish, A::Snail, A::Squid, A::Eel,
    ];
    /// Land animals: (min C, max C, min BioCard.water) (ANIMAL_CLIMATE). None for aquatic animals.
    pub fn climate(self) -> Option<(f64, f64, f64)> {
        Some(match self {
            A::Worm => (-10.0, 38.0, 0.1),
            A::Ant => (-5.0, 62.0, 0.0),
            A::Beetle => (-35.0, 62.0, 0.0),
            A::Spider => (-15.0, 50.0, 0.0),
            A::Mouse => (-25.0, 42.0, 0.05),
            A::Rat => (-20.0, 42.0, 0.05),
            A::Bird => (-30.0, 45.0, 0.05),
            A::Dog => (-30.0, 42.0, 0.05),
            A::Bat => (-10.0, 42.0, 0.1),
            A::Butterfly => (-2.0, 42.0, 0.15),
            A::Fly => (-5.0, 48.0, 0.05),
            A::Dragonfly => (2.0, 42.0, 0.25),
            A::Frog => (0.0, 38.0, 0.25),
            A::Lizard => (2.0, 62.0, 0.0),
            A::Snake => (0.0, 52.0, 0.0),
            _ => return None,
        })
    }
    /// Aquatic animals: highest water temperature, C (WATER_HEAT; water stays liquid under ice,
    /// so there is no lower bound).
    pub fn water_heat(self) -> Option<f64> {
        Some(match self {
            A::Fish | A::Snail => 42.0,
            A::Krill => 62.0,
            A::Jellyfish | A::Eel => 38.0,
            A::Squid => 34.0,
            _ => return None,
        })
    }
    pub fn is_aquatic(self) -> bool {
        self.water_heat().is_some()
    }
    pub fn is_flyer(self) -> bool {
        matches!(self, A::Bird | A::Butterfly | A::Fly | A::Dragonfly | A::Bat)
    }
    /// What an aquatic animal eats (WATER_EATS food web).
    pub fn eats(self) -> &'static [Animal] {
        match self {
            A::Fish | A::Jellyfish => &[A::Krill],
            A::Squid => &[A::Fish, A::Krill],
            A::Eel => &[A::Fish, A::Snail],
            _ => &[],
        }
    }
    /// The three WATER_ANIMALS numbers of an aquatic animal. Their meaning is not documented in
    /// the life subsystem (most plausibly sense reach m, speed m/s, group size); the creatures
    /// subsystem owns the semantics. \[unverified\]
    pub fn water_numbers(self) -> Option<(f64, f64, u32)> {
        Some(match self {
            A::Fish => (6.0, 3.0, 12),
            A::Krill => (1.5, 0.8, 30),
            A::Jellyfish => (1.0, 0.4, 10),
            A::Snail => (3.0, 0.1, 16),
            A::Squid => (2.0, 3.0, 5),
            A::Eel => (9.0, 2.0, 4),
            _ => return None,
        })
    }
}

/// The animals every living sea has.
pub const WATER_CORE: [Animal; 2] = [A::Fish, A::Krill];
/// Default senses of a generic animal, metres.
pub const ANIMAL_SENSES: [(Sense, f64); 3] = [(Sense::Sight, 8.0), (Sense::Hearing, 6.0), (Sense::Smell, 4.0)];
/// Highest gravity a generic flyer can fly in, g.
pub const FLYER_MAX_G: f64 = 1.45;

/// Can the animal live under the card.
pub fn animal_fits(a: Animal, card: &BioCard) -> bool {
    if let Some(max) = a.water_heat() {
        return card.temperature_c <= max;
    }
    let Some((lo, hi, water)) = a.climate() else { return false };
    let ok = card.temperature_c >= lo && card.temperature_c <= hi && card.water >= water;
    ok && (!a.is_flyer() || (card.gravity <= FLYER_MAX_G && card.air != Air::Thin))
}

/// [NEW] (s03 8.11, table part) The generic fauna of a planet: every animal that fits, in table order.
pub fn fauna(card: &BioCard) -> Vec<Animal> {
    Animal::ALL.iter().copied().filter(|a| animal_fits(*a, card)).collect()
}

/// Which generic animals a species hunts; None when its diet takes no animal prey.
pub fn diet_prey(sp: &Species) -> Option<&'static [Animal]> {
    if sp.habitat == Habitat::Water {
        match sp.diet {
            Diet::Predator => Some(&[A::Fish, A::Squid, A::Eel]),
            Diet::Planktivore => Some(&[A::Krill, A::Jellyfish]),
            Diet::FilterFeeder => Some(&[A::Krill]),
            _ => None,
        }
    } else {
        match sp.diet {
            Diet::Predator => Some(&[A::Rat, A::Mouse, A::Bird, A::Frog, A::Lizard, A::Snake]),
            Diet::Insectivore => Some(&[A::Fly, A::Butterfly, A::Ant, A::Beetle, A::Dragonfly, A::Spider, A::Worm]),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::life::species::{biocard, human, make_species, tests::earthlike};
    use crate::life::tables::{plan_row, BodyPlan};
    use we_core::id::WorldSeed;

    #[test]
    fn fits_and_food_web() {
        let card = biocard(&earthlike(1, 1));
        assert_eq!(fauna(&card).len(), 21, "Earth hosts all of them");
        let hot = BioCard { temperature_c: 55.0, ..card.clone() };
        let f = fauna(&hot);
        assert!(f.contains(&A::Ant) && f.contains(&A::Krill) && !f.contains(&A::Fish) && !f.contains(&A::Frog));
        let heavy = BioCard { gravity: 1.6, ..card.clone() };
        assert!(!animal_fits(A::Bird, &heavy) && animal_fits(A::Dog, &heavy));
        let thin = BioCard { air: Air::Thin, ..card.clone() };
        assert!(!animal_fits(A::Bat, &thin));
        let dry = BioCard { water: 0.02, ..card };
        assert!(!animal_fits(A::Frog, &dry) && animal_fits(A::Lizard, &dry));
        for a in Animal::ALL {
            assert_eq!(a.is_aquatic(), a.climate().is_none());
            assert_eq!(a.is_aquatic(), a.water_numbers().is_some());
            assert!(a.eats().iter().all(|p| p.is_aquatic()));
        }
        assert!(WATER_CORE.iter().all(|a| a.is_aquatic()));
    }

    #[test]
    fn prey() {
        assert_eq!(diet_prey(&human()), None);
        let card = biocard(&earthlike(1, 1));
        for epoch in 0..30 {
            let fish = make_species(WorldSeed(1), 4, epoch, 0, plan_row(BodyPlan::Fishlike), &card, false);
            let prey = diet_prey(&fish).expect("fishlike diets take prey");
            assert!(prey.iter().all(|a| a.is_aquatic()));
            let fl = make_species(WorldSeed(1), 4, epoch, 0, plan_row(BodyPlan::Furred), &card, false);
            if fl.diet == Diet::Predator {
                assert!(diet_prey(&fl).unwrap().iter().all(|a| !a.is_aquatic()));
            }
        }
    }
}
