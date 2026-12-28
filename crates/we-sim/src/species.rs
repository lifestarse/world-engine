//! The species of a settlement: who of them can live on land, and the draw of one person's species.
use we_contracts::keys::SpeciesId;
use we_contracts::scales::Habitat;
use we_contracts::world::{Biosphere, SpeciesCount};

/// The species that can live in a settlement on land: persons have no water body yet, so a water people stays a count
/// (a gap at genesis).
pub fn housed(species: &[SpeciesCount], bio: Option<&Biosphere>) -> Vec<SpeciesCount> {
    species
        .iter()
        .filter(|c| {
            c.people > 0
                && !bio
                    .and_then(|b| b.species(c.species_id))
                    .is_some_and(|p| p.habitat == Habitat::Water)
        })
        .cloned()
        .collect()
}

/// The species at `u` in \[0, 1) of the people, in list order, in whole people. None = nobody is counted.
pub fn pick(species: &[SpeciesCount], u: f64) -> Option<SpeciesId> {
    let total: u64 = species.iter().map(|c| c.people).sum();
    let mut left = ((u.clamp(0.0, 1.0) * total as f64) as u64).min(total.checked_sub(1)?);
    for c in species {
        if left < c.people {
            return Some(c.species_id);
        }
        left -= c.people;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(id: SpeciesId, people: u64) -> SpeciesCount {
        SpeciesCount {
            species_id: id,
            people,
        }
    }

    /// 600 and 400 of a thousand: the 590th is of the first people, the 610th of the second.
    #[test]
    fn a_person_is_of_a_species_by_its_share_of_the_people() {
        let (a, b) = (SpeciesId(7), SpeciesId(8));
        let town = [count(a, 600), count(b, 400)];
        for (u, want) in [(0.0, a), (0.59, a), (0.61, b), (0.999_999, b), (1.0, b)] {
            assert_eq!(pick(&town, u), Some(want), "{u}");
        }
        assert_eq!(pick(&[], 0.5), None);
        assert_eq!(pick(&[count(a, 0)], 0.5), None, "a people of nobody");
    }

    /// A species the planet does not know, or a world without a biosphere, is taken as one of the land.
    #[test]
    fn a_people_of_nobody_is_not_housed() {
        let (a, b) = (SpeciesId(7), SpeciesId(8));
        assert_eq!(housed(&[count(a, 0), count(b, 4)], None), [count(b, 4)]);
    }
}
