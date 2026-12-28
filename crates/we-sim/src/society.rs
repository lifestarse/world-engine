//! Polity bridge (w1 3.22.1): a [`PolityTimeline`] records what daily life needs to know about
//! every living state of a we-society `PolityWorld` year by year and serves it through
//! [`PolityOracle`]. Only recorded years are answered (the future is never exposed; an unrecorded
//! year is `PolityUnavailable::NotRecorded` and the caller records a gap).
use crate::oracles::{PolityFacts, PolityOracle, PolityUnavailable, SiteSociety};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::PolityId;
use we_contracts::polity::{PolityCard, PolityQuery};
use we_core::id::{CellId, SiteId};
use we_society::{PolityError, PolityWorld};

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

/// Yearly polity facts recorded from a running polity world.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PolityTimeline {
    pub years: BTreeMap<i64, BTreeMap<PolityId, PolityFacts>>,
    /// The guards of every settlement by year.
    pub guards: BTreeMap<i64, BTreeMap<SiteId, u64>>,
    /// The price of grain of every settlement by year.
    pub grain: BTreeMap<i64, BTreeMap<SiteId, f64>>,
    /// The province of every settlement by year.
    pub societies: BTreeMap<i64, BTreeMap<SiteId, SiteSociety>>,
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
        let (mut guards, mut grain, mut societies) =
            (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        for (i, s) in w.sim.geo.sites.iter().enumerate() {
            let card = w.settlement(i as u32)?.card;
            let id = SiteId {
                cell: CellId(s.cell),
                nth: s.slot,
            };
            guards.insert(id, card.guard);
            grain.insert(id, card.prices.grain);
            // The site is one of this very list, so the question has only this way to fail.
            let x = PolityQuery::settlement_facts(w, id)
                .map_err(|_| PolityError::UnknownSettlement(i as u32))?;
            societies.insert(
                id,
                SiteSociety {
                    year: w.year(),
                    iron_price: x.iron_price,
                    goods: x.goods,
                    faith: x.faith,
                    faith_kind: x.faith_kind,
                },
            );
        }
        self.years.insert(w.year(), row);
        self.guards.insert(w.year(), guards);
        self.grain.insert(w.year(), grain);
        self.societies.insert(w.year(), societies);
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
    /// Inserts the price of grain of a settlement directly.
    pub fn insert_grain(&mut self, year: i64, site: SiteId, price: f64) {
        self.grain.entry(year).or_default().insert(site, price);
    }
    /// Inserts the province of a settlement directly.
    pub fn insert_society(&mut self, year: i64, site: SiteId, x: SiteSociety) {
        self.societies.entry(year).or_default().insert(site, x);
    }
    /// Last recorded year.
    pub fn last_year(&self) -> Option<i64> {
        self.years.keys().next_back().copied()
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
    /// A timeline without any price (facts put in by hand) knows no market; in one that has them a missing year
    /// or site is not recorded.
    fn site_grain(&self, site: SiteId, year: i64) -> Result<Option<f64>, PolityUnavailable> {
        if self.grain.is_empty() {
            return Ok(None);
        }
        self.grain
            .get(&year)
            .and_then(|row| row.get(&site))
            .copied()
            .map(Some)
            .ok_or(PolityUnavailable::NotRecorded)
    }
    fn site_society(
        &self,
        site: SiteId,
        year: i64,
    ) -> Result<Option<SiteSociety>, PolityUnavailable> {
        Ok(self
            .societies
            .get(&year)
            .and_then(|row| row.get(&site))
            .cloned())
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
            name: "s".into(),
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

    #[test]
    fn only_recorded_years_are_answered() {
        let mut t = PolityTimeline::new();
        let f = PolityFacts {
            polity: PolityId(3),
            population: 10_000,
            army: 400,
            wars: [PolityId(4)].into(),
            allies: Default::default(),
            conscription: LevyWay::Levy,
            law: None,
            land: None,
            food_months: None,
            state: None,
        };
        t.insert(120, f.clone());
        assert_eq!(t.facts(PolityId(3), 120), Ok(f));
        assert_eq!(
            t.facts(PolityId(3), 121),
            Err(PolityUnavailable::NotRecorded)
        );
        assert_eq!(
            t.facts(PolityId(4), 120),
            Err(PolityUnavailable::NotRecorded)
        );
        // No guards on record is not a place without guards.
        let site = |nth| SiteId {
            cell: CellId(5),
            nth,
        };
        t.insert_guard(120, site(0), 0);
        assert_eq!(t.site_guard(site(0), 120), Ok(0));
        assert_eq!(
            t.site_guard(site(1), 120),
            Err(PolityUnavailable::NotRecorded)
        );
        assert_eq!(
            t.site_guard(site(0), 121),
            Err(PolityUnavailable::NotRecorded)
        );
        assert_eq!(t.last_year(), Some(120));
        // Without any price there is no market; with one, a year or a site without a row is not recorded.
        assert_eq!(t.site_grain(site(0), 120), Ok(None));
        t.insert_grain(120, site(0), 1.88);
        assert_eq!(t.site_grain(site(0), 120), Ok(Some(1.88)));
        assert_eq!(
            t.site_grain(site(1), 120),
            Err(PolityUnavailable::NotRecorded)
        );
        assert_eq!(
            t.site_grain(site(0), 121),
            Err(PolityUnavailable::NotRecorded)
        );
        // The province of a site is not known where nobody wrote it down.
        let x = SiteSociety {
            year: 120,
            iron_price: 9.0,
            goods: [1.0; 4],
            faith: 2,
            faith_kind: "sky_cult".to_string(),
        };
        t.insert_society(120, site(0), x.clone());
        assert_eq!(
            (t.site_society(site(0), 120), t.site_society(site(0), 121)),
            (Ok(Some(x)), Ok(None))
        );
    }
}
