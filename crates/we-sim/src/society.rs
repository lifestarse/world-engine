//! Polity bridge (w1 3.22.1): what daily life needs to know about a state of the polity simulator.
use crate::oracles::PolityFacts;
use we_contracts::keys::PolityId;
use we_contracts::polity::PolityCard;

/// Facts of one state card (the Society port's polity card).
pub fn facts_of(card: &PolityCard) -> PolityFacts {
    PolityFacts {
        polity: PolityId(card.id),
        population: card.population,
        army: if card.army.is_finite() && card.army > 0.0 {
            card.army.round() as u64
        } else {
            0
        },
        wars: card.wars.iter().map(|w| PolityId(*w)).collect(),
        allies: card.allies.iter().map(|a| PolityId(*a)).collect(),
        conscription: card.conscription,
        law: Some(card.law),
        land: Some(card.land),
        food_months: card.food.is_finite().then_some(card.food),
        // Names need the map: `MapPolity::facts_from_sim` of we-world fills it.
        state: None,
    }
}

#[cfg(test)]
pub(crate) use timeline::PolityTimeline;

/// Test support: a [`crate::oracles::PolityOracle`] of facts written down by hand.
#[cfg(test)]
mod timeline {
    use crate::oracles::{PolityFacts, PolityOracle, PolityUnavailable};
    use std::collections::BTreeMap;
    use we_contracts::keys::PolityId;
    use we_core::id::SiteId;

    /// Facts of countries and guards of settlements by year; a year without a row is `NotRecorded`.
    #[derive(Default)]
    pub(crate) struct PolityTimeline {
        years: BTreeMap<i64, BTreeMap<PolityId, PolityFacts>>,
        guards: BTreeMap<i64, BTreeMap<SiteId, u64>>,
    }

    impl PolityTimeline {
        pub fn new() -> PolityTimeline {
            PolityTimeline::default()
        }
        pub fn insert(&mut self, year: i64, f: PolityFacts) {
            self.years.entry(year).or_default().insert(f.polity, f);
        }
        pub fn insert_guard(&mut self, year: i64, site: SiteId, guards: u64) {
            self.guards.entry(year).or_default().insert(site, guards);
        }
    }

    impl PolityOracle for PolityTimeline {
        fn facts(&self, polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable> {
            self.years
                .get(&year)
                .and_then(|row| row.get(&polity))
                .cloned()
                .ok_or(PolityUnavailable::NotRecorded)
        }
        fn site_guard(&self, site: SiteId, year: i64) -> Result<u64, PolityUnavailable> {
            self.guards
                .get(&year)
                .and_then(|row| row.get(&site))
                .copied()
                .ok_or(PolityUnavailable::NotRecorded)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::world_acts::LevyWay;

    #[test]
    fn the_facts_carry_the_laws_of_the_card() {
        use we_society::culture::Conscription;
        use we_society::culture::{LandLaw, LawCode};
        use we_society::polity::{Gov, Laws};
        use we_society::world::StateCard;
        let card = |land| StateCard {
            id: 3,
            alive: true,
            gov: Gov::Monarchy,
            laws: Laws {
                succession: Gov::Monarchy.succession(),
                conscription: Conscription::Feudal,
                code: LawCode::Written,
                land,
            },
            tax: 0.1,
            treasury: 0.0,
            army: 400.0,
            stability: 0.5,
            legitimacy: 0.5,
            food: 2.5,
            language: 0,
            faith: 0,
            faith_kind: "",
            factions: vec![],
            house: 0,
            capital: 0,
            founded: 0,
            died: None,
            cause: None,
            parent: None,
            overlord: None,
            population: 10_000,
            urban: 0,
            guard: 0,
            provinces: vec![0],
            cells: 1,
            area_km2: 1.0,
            vassals: vec![],
            wars: vec![4],
            allies: vec![],
            treaties: vec![],
            neighbours: vec![4],
            ruler: we_contracts::polity::RulerCard {
                figure: 5,
                since: 0,
                sex: we_contracts::scales::Sex::Female,
                house: 0,
            },
        };
        for land in [LandLaw::Communal, LandLaw::Feudal, LandLaw::Private] {
            let f = facts_of(&PolityCard::from(&card(land)));
            assert_eq!(
                (f.land, f.law, f.conscription),
                (Some(land), Some(LawCode::Written), LevyWay::Feudal)
            );
        }
        assert_eq!(LevyWay::from(Conscription::Standing), LevyWay::Standing);
    }
}
