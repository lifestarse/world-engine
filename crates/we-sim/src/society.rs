//! Polity bridge (w1 3.22.1): a [`PolityTimeline`] records what daily life needs to know about
//! every living state of a we-society `PolityWorld` year by year and serves it through
//! [`PolityOracle`]. Only recorded years are answered (the future is never exposed; an unrecorded
//! year is None and the caller records a gap).
use crate::oracles::{PolityFacts, PolityOracle};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::PolityId;
use we_contracts::world_acts::LevyWay;
use we_society::culture::Conscription;
use we_society::world::StateCard;
use we_society::{PolityError, PolityWorld};

/// Share of a state's army that keeps the peace, spread over its provinces (one guard record per
/// settlement of a province) \[NEW\] \[unverified\].
pub const GUARD_SHARE_OF_ARMY: f64 = 0.05;

/// The levy way of a we-society conscription law.
pub fn levy_way(c: Conscription) -> LevyWay {
    match c {
        Conscription::Levy => LevyWay::Levy,
        Conscription::Feudal => LevyWay::Feudal,
        Conscription::Standing => LevyWay::Standing,
    }
}

/// Guards per settlement record of a state \[NEW\]: a share of the army over the provinces.
pub fn guard_of(army: f64, provinces: usize) -> u32 {
    if !(army > 0.0) {
        return 0;
    }
    (army * GUARD_SHARE_OF_ARMY / provinces.max(1) as f64).round().clamp(0.0, f64::from(u32::MAX)) as u32
}

/// Facts of one state card.
pub fn facts_of(card: &StateCard) -> PolityFacts {
    PolityFacts {
        polity: PolityId(card.id),
        population: card.population,
        army: if card.army.is_finite() && card.army > 0.0 { card.army.round() as u64 } else { 0 },
        wars: card.wars.iter().map(|w| PolityId(*w)).collect(),
        allies: card.allies.iter().map(|a| PolityId(*a)).collect(),
        conscription: levy_way(card.laws.conscription),
        guard: guard_of(card.army, card.provinces.len()),
        law: Some(card.laws.code),
        land: Some(card.laws.land),
        food_months: card.food.is_finite().then_some(card.food),
    }
}

/// Yearly polity facts recorded from a running polity world.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PolityTimeline {
    pub years: BTreeMap<i64, BTreeMap<PolityId, PolityFacts>>,
}

impl PolityTimeline {
    pub fn new() -> PolityTimeline {
        PolityTimeline::default()
    }
    /// Records the world's current year for every living state.
    pub fn record(&mut self, w: &PolityWorld) -> Result<(), PolityError> {
        let mut row = BTreeMap::new();
        for id in w.states(true) {
            let card = w.state_card(id)?;
            row.insert(PolityId(id), facts_of(&card));
        }
        self.years.insert(w.year(), row);
        Ok(())
    }
    /// Records the current year, then advances the world one year at a time, `years` times.
    pub fn record_years(&mut self, w: &mut PolityWorld, years: u32) -> Result<(), PolityError> {
        self.record(w)?;
        for _ in 0..years {
            w.advance(1.0)?;
            self.record(w)?;
        }
        Ok(())
    }
    /// Inserts facts directly (tests, imported histories).
    pub fn insert(&mut self, year: i64, f: PolityFacts) {
        self.years.entry(year).or_default().insert(f.polity, f);
    }
    /// Last recorded year.
    pub fn last_year(&self) -> Option<i64> {
        self.years.keys().next_back().copied()
    }
}

impl PolityOracle for PolityTimeline {
    fn facts(&self, polity: PolityId, year: i64) -> Option<PolityFacts> {
        self.years.get(&year)?.get(&polity).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_is_a_share_of_the_army_per_province() {
        assert_eq!(guard_of(0.0, 3), 0);
        assert_eq!(guard_of(f64::NAN, 3), 0);
        assert_eq!(guard_of(1000.0, 0), 50);
        assert_eq!(guard_of(1000.0, 5), 10);
        assert_eq!(levy_way(Conscription::Standing), LevyWay::Standing);
    }

    #[test]
    fn the_facts_carry_the_laws_of_the_card() {
        use we_society::culture::{LandLaw, LawCode};
        use we_society::polity::{Gov, Laws};
        let card = |land| StateCard {
            id: 3,
            name: "s".into(),
            alive: true,
            gov: Gov::Monarchy,
            laws: Laws { succession: Gov::Monarchy.succession(), conscription: Conscription::Feudal, code: LawCode::Written, land },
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
            currency_name: "c".into(),
            house_name: "h".into(),
            capital: 0,
            capital_name: "k".into(),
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
        };
        for land in [LandLaw::Communal, LandLaw::Feudal, LandLaw::Private] {
            let f = facts_of(&card(land));
            assert_eq!((f.land, f.law, f.conscription), (Some(land), Some(LawCode::Written), LevyWay::Feudal));
        }
    }

    #[test]
    fn only_recorded_years_are_answered() {
        let mut t = PolityTimeline::new();
        let f = PolityFacts { polity: PolityId(3), population: 10_000, army: 400, wars: [PolityId(4)].into(), allies: Default::default(), conscription: LevyWay::Levy, guard: 20, law: None, land: None, food_months: None };
        t.insert(120, f.clone());
        assert_eq!(t.facts(PolityId(3), 120), Some(f));
        assert_eq!(t.facts(PolityId(3), 121), None);
        assert_eq!(t.facts(PolityId(4), 120), None);
        assert_eq!(t.last_year(), Some(120));
    }
}
