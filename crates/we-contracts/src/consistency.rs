//! Aggregate consistency checks (s01 3.5): population sums settlement -> province -> country -> planet,
//! home setup checks and memory topic coverage. Each returns every issue found (empty = consistent).

use crate::genesis::{HomeSpec, TechTier};
use crate::keys::*;
use crate::scales::MemoryTopic;
use crate::world::{HomeSetup, MemoryRow, PoliticalMap};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// One inconsistency of a political map. Variants follow the 14 checks of s01 3.5, in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PopulationIssue {
    /// 1. Settlement or province ids repeat.
    IdsRepeat,
    /// 2. urban + rural != population.
    UrbanRural { settlement: SiteId },
    /// 3. Species counts do not sum to the population.
    SpeciesSum { settlement: SiteId },
    /// 4. The settlement's province is missing, does not list it, or has another country.
    SettlementProvince { settlement: SiteId },
    /// 5. Province lists do not cover every settlement exactly once.
    ProvinceListing,
    /// 6. Province population != sum of its settlements.
    ProvincePopulation { province: ProvinceId },
    /// 7. Country lists do not cover the claimed provinces exactly once.
    CountryListing,
    /// 8. Country population != sum of its provinces, or a listed province has another country.
    CountryPopulation { country: PolityId },
    /// 9. Unclaimed population != sum of provinces without a country.
    Unclaimed,
    /// 10. Countries + unclaimed != map population.
    CountriesTotal,
    /// 11. Settlements total != map population.
    SettlementsTotal,
    /// 12. by_species total != map population.
    BySpeciesTotal,
    /// 13. Per-species totals across settlements != by_species.
    BySpecies,
    /// 14. map population != civilisation population.
    CivPopulation,
}

impl core::fmt::Display for PopulationIssue {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PopulationIssue::IdsRepeat => f.write_str("ids repeat"),
            PopulationIssue::UrbanRural { settlement } => {
                write!(f, "urban + rural != population in {settlement}")
            }
            PopulationIssue::SpeciesSum { settlement } => {
                write!(f, "species do not sum to population in {settlement}")
            }
            PopulationIssue::SettlementProvince { settlement } => {
                write!(f, "province of {settlement} inconsistent")
            }
            PopulationIssue::ProvinceListing => {
                f.write_str("province settlement lists inconsistent")
            }
            PopulationIssue::ProvincePopulation { province } => {
                write!(f, "population of {province:?} != its settlements")
            }
            PopulationIssue::CountryListing => f.write_str("country province lists inconsistent"),
            PopulationIssue::CountryPopulation { country } => {
                write!(f, "population of {country:?} != its provinces")
            }
            PopulationIssue::Unclaimed => f.write_str("unclaimed population inconsistent"),
            PopulationIssue::CountriesTotal => f.write_str("countries + unclaimed != population"),
            PopulationIssue::SettlementsTotal => f.write_str("settlements != population"),
            PopulationIssue::BySpeciesTotal => f.write_str("by_species != population"),
            PopulationIssue::BySpecies => f.write_str("per-species totals inconsistent"),
            PopulationIssue::CivPopulation => f.write_str("population != civ_population"),
        }
    }
}

fn sorted<T: Ord + Clone>(xs: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut v: Vec<T> = xs.into_iter().collect();
    v.sort();
    v
}

/// Empty iff the political map is consistent (s01 3.5, checks 1..14 in order).
pub fn population_errors(map: &PoliticalMap) -> Vec<PopulationIssue> {
    let mut out = Vec::new();
    // 1
    let sids: BTreeSet<SiteId> = map.settlements.iter().map(|s| s.settlement_id).collect();
    let pids: BTreeSet<ProvinceId> = map.provinces.iter().map(|p| p.province_id).collect();
    if sids.len() != map.settlements.len() || pids.len() != map.provinces.len() {
        out.push(PopulationIssue::IdsRepeat);
    }
    let prov: BTreeMap<ProvinceId, &crate::world::Province> =
        map.provinces.iter().map(|p| (p.province_id, p)).collect();
    let pop_of_settlement: BTreeMap<SiteId, u64> = map
        .settlements
        .iter()
        .map(|s| (s.settlement_id, s.population))
        .collect();
    for s in &map.settlements {
        // 2 (u64 fields are >= 0 by type)
        if s.urban.checked_add(s.rural) != Some(s.population) {
            out.push(PopulationIssue::UrbanRural {
                settlement: s.settlement_id,
            });
        }
        // 3
        let sp: u128 = s.species.iter().map(|c| u128::from(c.people)).sum();
        if sp != u128::from(s.population) {
            out.push(PopulationIssue::SpeciesSum {
                settlement: s.settlement_id,
            });
        }
        // 4
        let ok = prov.get(&s.province_id).is_some_and(|p| {
            p.settlement_ids.contains(&s.settlement_id) && p.country_id == s.country_id
        });
        if !ok {
            out.push(PopulationIssue::SettlementProvince {
                settlement: s.settlement_id,
            });
        }
    }
    // 5
    let listed = sorted(
        map.provinces
            .iter()
            .flat_map(|p| p.settlement_ids.iter().copied()),
    );
    if listed != sorted(map.settlements.iter().map(|s| s.settlement_id)) {
        out.push(PopulationIssue::ProvinceListing);
    }
    // 6
    for p in &map.provinces {
        let sum: u128 = p
            .settlement_ids
            .iter()
            .filter_map(|id| pop_of_settlement.get(id))
            .map(|x| u128::from(*x))
            .sum();
        if sum != u128::from(p.population) {
            out.push(PopulationIssue::ProvincePopulation {
                province: p.province_id,
            });
        }
    }
    // 7
    let clisted = sorted(
        map.countries
            .iter()
            .flat_map(|c| c.province_ids.iter().copied()),
    );
    let claimed = sorted(
        map.provinces
            .iter()
            .filter(|p| p.country_id.is_some())
            .map(|p| p.province_id),
    );
    if clisted != claimed {
        out.push(PopulationIssue::CountryListing);
    }
    // 8
    for c in &map.countries {
        let mut sum: u128 = 0;
        let mut foreign = false;
        for pid in &c.province_ids {
            if let Some(p) = prov.get(pid) {
                sum += u128::from(p.population);
                foreign |= p.country_id != Some(c.country_id);
            }
        }
        if sum != u128::from(c.population) || foreign {
            out.push(PopulationIssue::CountryPopulation {
                country: c.country_id,
            });
        }
    }
    // 9
    let unclaimed: u128 = map
        .provinces
        .iter()
        .filter(|p| p.country_id.is_none())
        .map(|p| u128::from(p.population))
        .sum();
    if unclaimed != u128::from(map.unclaimed_population) {
        out.push(PopulationIssue::Unclaimed);
    }
    // 10
    let countries: u128 = map
        .countries
        .iter()
        .map(|c| u128::from(c.population))
        .sum::<u128>()
        + u128::from(map.unclaimed_population);
    if countries != u128::from(map.population) {
        out.push(PopulationIssue::CountriesTotal);
    }
    // 11
    let settlements: u128 = map
        .settlements
        .iter()
        .map(|s| u128::from(s.population))
        .sum();
    if settlements != u128::from(map.population) {
        out.push(PopulationIssue::SettlementsTotal);
    }
    // 12
    let by: u128 = map.by_species.iter().map(|c| u128::from(c.people)).sum();
    if by != u128::from(map.population) {
        out.push(PopulationIssue::BySpeciesTotal);
    }
    // 13
    let mut across: BTreeMap<SpeciesId, u128> = BTreeMap::new();
    for s in &map.settlements {
        for c in &s.species {
            if c.people > 0 {
                *across.entry(c.species_id).or_insert(0) += u128::from(c.people);
            }
        }
    }
    let mut declared: BTreeMap<SpeciesId, u128> = BTreeMap::new();
    for c in &map.by_species {
        if c.people > 0 {
            *declared.entry(c.species_id).or_insert(0) += u128::from(c.people);
        }
    }
    if across != declared {
        out.push(PopulationIssue::BySpecies);
    }
    // 14
    if map.population != map.civ_population {
        out.push(PopulationIssue::CivPopulation);
    }
    out
}

/// One failed home check (Python first_home_errors, generalised to any person).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeIssue {
    CityMissing,
    CityStateless,
    CityHasNoneOfSpecies,
    NoPeople,
    NobodyInCity,
    PersonSettlementMissing { person: PersonId },
    PersonCityName { person: PersonId },
    NoBelongings,
    NoAddress,
    NoIncome,
    NegativeRent,
    NegativeSavings,
    PointNotCity,
    PointNotLand,
    PointEmpty,
    TechMismatch,
}

/// Empty iff the home is consistent with the map and the spec (s01 3.5 home_setup_errors).
/// Non-empty city kind, housing, occupation, workplace and currency are guaranteed by their key types.
pub fn home_setup_errors(spec: &HomeSpec, home: &HomeSetup, map: &PoliticalMap) -> Vec<HomeIssue> {
    let mut out = Vec::new();
    match map.settlement(home.city_id) {
        None => out.push(HomeIssue::CityMissing),
        Some(city) => {
            if city.country_id.is_none() {
                out.push(HomeIssue::CityStateless);
            }
            if !city
                .species
                .iter()
                .any(|c| c.species_id == spec.species_id && c.people > 0)
            {
                out.push(HomeIssue::CityHasNoneOfSpecies);
            }
        }
    }
    if home.people.is_empty() {
        out.push(HomeIssue::NoPeople);
    } else if !home.people.iter().any(|p| p.settlement_id == home.city_id) {
        out.push(HomeIssue::NobodyInCity);
    }
    for p in &home.people {
        match map.settlement(p.settlement_id) {
            None => out.push(HomeIssue::PersonSettlementMissing {
                person: p.person_id,
            }),
            Some(s) if s.name != p.city => out.push(HomeIssue::PersonCityName {
                person: p.person_id,
            }),
            Some(_) => {}
        }
    }
    if home.belongings.is_empty() {
        out.push(HomeIssue::NoBelongings);
    }
    if home.address.is_empty() {
        out.push(HomeIssue::NoAddress);
    }
    // Before the Bronze Age there is no coin: an income of 0 is then no fault.
    if home.monthly_income.0 < 0
        || (home.monthly_income.0 == 0 && home.point.tech >= TechTier::Bronze)
    {
        out.push(HomeIssue::NoIncome);
    }
    if home.monthly_rent.0 < 0 {
        out.push(HomeIssue::NegativeRent);
    }
    if home.savings.0 < 0 {
        out.push(HomeIssue::NegativeSavings);
    }
    if home.point.settlement_id != home.city_id {
        out.push(HomeIssue::PointNotCity);
    }
    if !home.point.is_land {
        out.push(HomeIssue::PointNotLand);
    }
    if home.point.local_people == 0 {
        out.push(HomeIssue::PointEmpty);
    }
    if !(map.tech == spec.tech && spec.tech == home.point.tech) {
        out.push(HomeIssue::TechMismatch);
    }
    out
}

/// The topics not covered by the rows (a newly spawned person's memory must cover all six).
pub fn memory_topic_errors(rows: &[MemoryRow]) -> Vec<MemoryTopic> {
    let have: BTreeSet<MemoryTopic> = rows.iter().filter_map(|r| r.topic).collect();
    MemoryTopic::ALL
        .iter()
        .copied()
        .filter(|t| !have.contains(t))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::simple::SimpleValue;
    use crate::world::*;
    use we_core::id::WorldSeed;
    use we_core::time::Instant;
    use we_core::units::Money;

    pub fn site(c: u32) -> SiteId {
        SiteId {
            cell: CellId(c),
            nth: 0,
        }
    }
    pub fn planet() -> PlanetRef {
        PlanetRef {
            seed: WorldSeed(1),
            path: [0, 0, 0, 0, 1],
            planet_id: PlanetId(9),
        }
    }
    const HUMAN: SpeciesId = SpeciesId(1);
    const OTHER: SpeciesId = SpeciesId(2);

    fn settlement(c: u32, prov: u32, country: Option<u32>, pop: u64) -> Settlement {
        Settlement {
            settlement_id: site(c),
            name: format!("s{c}"),
            tier: TierKey::new("town").unwrap(),
            lat: 10.0,
            lon: 20.0,
            cell: CellId(c),
            population: pop,
            urban: pop / 2,
            rural: pop - pop / 2,
            species: vec![SpeciesCount {
                species_id: HUMAN,
                people: pop,
            }],
            province_id: ProvinceId(prov),
            country_id: country.map(PolityId),
            is_port: false,
        }
    }

    /// Two countries' worth of map: country 0 with provinces 0 (two towns) and 1, plus unclaimed province 2.
    pub fn good_map() -> PoliticalMap {
        let s = vec![
            settlement(1, 0, Some(0), 100),
            settlement(2, 0, Some(0), 50),
            settlement(3, 1, Some(0), 30),
            settlement(4, 2, None, 20),
        ];
        PoliticalMap {
            planet: planet(),
            year: CosmicYear(1.0e9),
            tech: TechTier::Medieval,
            population: 200,
            civ_population: 200,
            unclaimed_population: 20,
            by_species: vec![SpeciesCount {
                species_id: HUMAN,
                people: 200,
            }],
            countries: vec![Country {
                country_id: PolityId(0),
                name: "c0".into(),
                capital_id: site(1),
                population: 180,
                province_ids: vec![ProvinceId(0), ProvinceId(1)],
            }],
            provinces: vec![
                Province {
                    province_id: ProvinceId(0),
                    name: "p0".into(),
                    country_id: Some(PolityId(0)),
                    population: 150,
                    settlement_ids: vec![site(1), site(2)],
                },
                Province {
                    province_id: ProvinceId(1),
                    name: "p1".into(),
                    country_id: Some(PolityId(0)),
                    population: 30,
                    settlement_ids: vec![site(3)],
                },
                Province {
                    province_id: ProvinceId(2),
                    name: "p2".into(),
                    country_id: None,
                    population: 20,
                    settlement_ids: vec![site(4)],
                },
            ],
            settlements: s,
        }
    }

    #[test]
    fn good_map_passes() {
        assert_eq!(population_errors(&good_map()), vec![]);
        assert!(crate::validate::Record::check(&good_map()).is_ok());
    }

    #[test]
    fn each_mutation_is_detected() {
        let mut m = good_map();
        m.population += 1;
        assert!(!population_errors(&m).is_empty());
        let mut m = good_map();
        m.civ_population += 1;
        assert!(population_errors(&m).contains(&PopulationIssue::CivPopulation));
        let mut m = good_map();
        m.unclaimed_population = 1;
        assert!(population_errors(&m).contains(&PopulationIssue::Unclaimed));
        let mut m = good_map();
        m.by_species = vec![SpeciesCount {
            species_id: OTHER,
            people: 200,
        }];
        assert!(population_errors(&m).contains(&PopulationIssue::BySpecies));
        let mut m = good_map();
        m.settlements[0].urban += 1;
        assert!(
            population_errors(&m).contains(&PopulationIssue::UrbanRural {
                settlement: site(1)
            })
        );
        let mut m = good_map();
        m.provinces[0].population = 1;
        assert!(
            population_errors(&m).contains(&PopulationIssue::ProvincePopulation {
                province: ProvinceId(0)
            })
        );
        let mut m = good_map();
        m.countries[0].population = 1;
        assert!(
            population_errors(&m).contains(&PopulationIssue::CountryPopulation {
                country: PolityId(0)
            })
        );
        let mut m = good_map();
        m.settlements.push(settlement(1, 0, Some(0), 0));
        assert!(population_errors(&m).contains(&PopulationIssue::IdsRepeat));
        let mut m = good_map();
        m.provinces[1].settlement_ids.clear();
        let errs = population_errors(&m);
        assert!(
            errs.contains(&PopulationIssue::ProvinceListing)
                && errs.contains(&PopulationIssue::SettlementProvince {
                    settlement: site(3)
                })
        );
    }

    fn point(city: SiteId) -> ScenePoint {
        ScenePoint {
            planet: planet(),
            year: CosmicYear(1.0e9),
            lat: 10.0,
            lon: 20.0,
            cell: CellId(1),
            biome: BiomeKey::new("temperate_forest").unwrap(),
            elev_m: 100.0,
            t_mean_c: 10.0,
            is_land: true,
            settlement_id: city,
            settlement_name: "s1".into(),
            province_id: ProvinceId(0),
            province_name: "p0".into(),
            country_id: Some(PolityId(0)),
            country_name: Some("c0".into()),
            local_people: 100,
            tech: TechTier::Medieval,
        }
    }

    pub fn good_home() -> HomeSetup {
        HomeSetup {
            city_id: site(1),
            city_kind: TierKey::new("town").unwrap(),
            housing: PropKey::new("house").unwrap(),
            occupation: PropKey::new("farmer").unwrap(),
            workplace: PropKey::new("field").unwrap(),
            address: "lane 1".into(),
            currency: CurrencyKey::new("penny").unwrap(),
            monthly_income: Money(100),
            monthly_rent: Money(10),
            savings: Money(0),
            people: vec![KnownPerson {
                person_id: PersonId(5),
                name: "x".into(),
                relation: RelationKey::new("mother").unwrap(),
                settlement_id: site(1),
                city: "s1".into(),
                sex: None,
                occupation: None,
                in_town: false,
                age_years: None,
                lives_in: None,
                mother: None,
                father: None,
            }],
            belongings: vec![GoodId::new("knife").unwrap()],
            point: point(site(1)),
            in_town: false,
            holder: None,
            land: None,
            store: None,
            houses: Vec::new(),
        }
    }

    #[test]
    fn home_checks() {
        let spec = HomeSpec {
            species_id: HUMAN,
            tech: TechTier::Medieval,
        };
        let map = good_map();
        assert_eq!(home_setup_errors(&spec, &good_home(), &map), vec![]);
        let mut h = good_home();
        h.city_id = site(4);
        let errs = home_setup_errors(&spec, &h, &map);
        assert!(
            errs.contains(&HomeIssue::CityStateless) && errs.contains(&HomeIssue::PointNotCity)
        );
        let mut h = good_home();
        h.people[0].city = "elsewhere".into();
        assert_eq!(
            home_setup_errors(&spec, &h, &map),
            vec![HomeIssue::PersonCityName {
                person: PersonId(5)
            }]
        );
        let mut h = good_home();
        h.monthly_income = Money(0);
        h.point.tech = TechTier::Iron;
        let errs = home_setup_errors(&spec, &h, &map);
        assert!(errs.contains(&HomeIssue::NoIncome) && errs.contains(&HomeIssue::TechMismatch));
        // without coin there is no income to miss, but a negative one is a fault in every age
        h.point.tech = TechTier::Neolithic;
        assert!(!home_setup_errors(&spec, &h, &map).contains(&HomeIssue::NoIncome));
        h.monthly_income = Money(-1);
        assert!(home_setup_errors(&spec, &h, &map).contains(&HomeIssue::NoIncome));
        let other = HomeSpec {
            species_id: OTHER,
            tech: TechTier::Medieval,
        };
        assert_eq!(
            home_setup_errors(&other, &good_home(), &map),
            vec![HomeIssue::CityHasNoneOfSpecies]
        );
    }

    #[test]
    fn memory_topics() {
        let a = ActorId::Person(PersonId(1));
        let rows: Vec<MemoryRow> = MemoryTopic::ALL
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut r = MemoryRow::new(
                    a,
                    FactId::new(format!("f.{i}")).unwrap(),
                    SimpleValue::int(1),
                    Instant::ZERO,
                    crate::scales::MemorySource::Seen,
                );
                r.topic = Some(*t);
                r
            })
            .collect();
        assert!(memory_topic_errors(&rows).is_empty());
        assert_eq!(memory_topic_errors(&rows[1..]), vec![MemoryTopic::Myself]);
    }
}
