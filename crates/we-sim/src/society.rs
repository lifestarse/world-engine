//! Polity bridge (w1 3.22.1): a [`PolityTimeline`] records what daily life needs to know about
//! every living state of a we-society `PolityWorld` year by year and serves it through
//! [`PolityOracle`]. Only recorded years are answered (the future is never exposed; an unrecorded
//! year is `PolityUnavailable::NotRecorded` and the caller records a gap).
use crate::oracles::{PolityFacts, PolityOracle, PolityUnavailable};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::PolityId;
use we_contracts::polity::PolityCard;
use we_core::id::{CellId, SiteId};
use we_society::{PolityError, PolityWorld};

/// Facts of one state card (the Society port's polity card).
pub fn facts_of(card: &PolityCard) -> PolityFacts {
    PolityFacts {
        polity: PolityId(card.id),
        population: card.population,
        army: if card.army.is_finite() && card.army > 0.0 { card.army.round() as u64 } else { 0 },
        wars: card.wars.iter().map(|w| PolityId(*w)).collect(),
        allies: card.allies.iter().map(|a| PolityId(*a)).collect(),
        conscription: card.conscription,
        law: Some(card.law),
        land: Some(card.land),
        food_months: card.food.is_finite().then_some(card.food),
    }
}

/// Yearly polity facts recorded from a running polity world.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PolityTimeline {
    pub years: BTreeMap<i64, BTreeMap<PolityId, PolityFacts>>,
    /// The guards of every settlement by year.
    pub guards: BTreeMap<i64, BTreeMap<SiteId, u64>>,
}

impl PolityTimeline {
    pub fn new() -> PolityTimeline {
        PolityTimeline::default()
    }
    /// Records the world's current year for every living state and every settlement.
    pub fn record(&mut self, w: &PolityWorld) -> Result<(), PolityError> {
        let mut row = BTreeMap::new();
        for id in w.states(true) {
            let card = w.state_card(id)?;
            row.insert(PolityId(id), facts_of(&PolityCard::from(&card)));
        }
        let mut guards = BTreeMap::new();
        for (i, s) in w.sim.geo.sites.iter().enumerate() {
            guards.insert(SiteId { cell: CellId(s.cell), nth: s.slot }, w.settlement(i as u32)?.card.guard);
        }
        self.years.insert(w.year(), row);
        self.guards.insert(w.year(), guards);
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
    /// Inserts the guards of a settlement directly.
    pub fn insert_guard(&mut self, year: i64, site: SiteId, guards: u64) {
        self.guards.entry(year).or_default().insert(site, guards);
    }
    /// Last recorded year.
    pub fn last_year(&self) -> Option<i64> {
        self.years.keys().next_back().copied()
    }
}

impl PolityOracle for PolityTimeline {
    fn facts(&self, polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable> {
        self.years.get(&year).and_then(|row| row.get(&polity)).cloned().ok_or(PolityUnavailable::NotRecorded)
    }
    fn site_guard(&self, site: SiteId, year: i64) -> Result<u64, PolityUnavailable> {
        self.guards.get(&year).and_then(|row| row.get(&site)).copied().ok_or(PolityUnavailable::NotRecorded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::world_acts::LevyWay;

    #[test]
    fn the_facts_carry_the_laws_of_the_card() {
        use we_society::culture::{LandLaw, LawCode};
        use we_society::culture::Conscription;
        use we_society::polity::{Gov, Laws};
        use we_society::world::StateCard;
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
            let f = facts_of(&PolityCard::from(&card(land)));
            assert_eq!((f.land, f.law, f.conscription), (Some(land), Some(LawCode::Written), LevyWay::Feudal));
        }
        assert_eq!(LevyWay::from(Conscription::Standing), LevyWay::Standing);
    }

    #[test]
    fn only_recorded_years_are_answered() {
        let mut t = PolityTimeline::new();
        let f = PolityFacts { polity: PolityId(3), population: 10_000, army: 400, wars: [PolityId(4)].into(), allies: Default::default(), conscription: LevyWay::Levy, law: None, land: None, food_months: None };
        t.insert(120, f.clone());
        assert_eq!(t.facts(PolityId(3), 120), Ok(f));
        assert_eq!(t.facts(PolityId(3), 121), Err(PolityUnavailable::NotRecorded));
        assert_eq!(t.facts(PolityId(4), 120), Err(PolityUnavailable::NotRecorded));
        // No guards on record is not a place without guards.
        let site = |nth| SiteId { cell: CellId(5), nth };
        t.insert_guard(120, site(0), 0);
        assert_eq!(t.site_guard(site(0), 120), Ok(0));
        assert_eq!(t.site_guard(site(1), 120), Err(PolityUnavailable::NotRecorded));
        assert_eq!(t.site_guard(site(0), 121), Err(PolityUnavailable::NotRecorded));
        assert_eq!(t.last_year(), Some(120));
    }
}
