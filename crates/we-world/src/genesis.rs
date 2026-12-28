//! World creation (w1 3.2; ARCHITECTURE.md C3: we-world owns the genesis order).
//!
//! Two halves, so that a save can be reopened without re-creating state:
//! * [`derive`]: everything that is a pure function of `(seed, GenesisSpec, EngineConfig)`: the planet
//!   model, the genesis year, the political map and the home. Never serialized.
//! * [`populate`]: the `WorldState` of the first instant: sites, the genesis household, further
//!   residents, homes, origins, languages, gear and the starting knowledge.
//!
//! \[NEW\] No protagonist (w1 8.1): the "first life" is only the head of the genesis household; any
//! person can be embodied later.
use crate::config::{EngineConfig, GenesisMode};
use crate::error::GenesisError;
use crate::targets::CosmosTargets;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use we_contracts::genesis::{GenesisSpec, TechConfig};
use we_contracts::keys::{FactId, PolityId, SpeciesId};
use we_contracts::polity::{CountryCount, GenesisCounts, MapLore, PolityQuery, SocietyFault, SocietyWorld};
use we_contracts::ports::Society;
use we_contracts::scales::Sex;
use we_contracts::validate::Record;
use we_contracts::world::{Biosphere, CosmicYear, HomeSetup, LifeConfig, PoliticalMap, SpeciesProfile};
use we_core::id::{ActorId, PersonId, SiteId, WorldSeed};
use we_core::sched::Lod;
use we_core::time::{Epoch, Instant, Minute};
use we_core::units::Money;
use we_cosmos::assembly::{assemble, PlanetModel};
use we_cosmos::life::service::LifeService;
use we_cosmos::life::species::{is_template, HUMAN_ID};
use we_cosmos::service::{CosmosConfig, PlanetCosmosService};
use we_cosmos::CosmosError;
use we_names::NameService;
use we_perception::knowledge::seed::SEED_CONF;
use we_perception::knowledge::{Learn, Value};
use we_sim::oracles::{AirRow, PolityFacts, PolityOracle, PolityUnavailable, WeatherOracle};
use we_sim::state::{PersonInit, Relation, SiteState};
use we_sim::{SimEvent, WeatherSample, WorldOracles, WorldState};
use we_society::civ::space::TargetProvider;
use we_society::engine::{polity_seed, SocietyEngine};
use we_society::household::{works_with_head, CountryMoney};

/// The site of a `Bare` world: cell 1 (\[NEW\], arbitrary but fixed), at the coordinates of
/// `EngineConfig::bare_place`.
pub const BARE_SITE: SiteId = SiteId {
    cell: we_core::id::CellId(1),
    nth: 0,
};

/// Everything derived from the inputs (ARCHITECTURE.md 8.1 "derived oracles").
pub struct Derived {
    /// The one names generator of the world, shared by the society engine (settlements of the map,
    /// people of the genesis home) and `WorldOracles.names` (everybody else). The snapshot stores its
    /// hash (s05 8.10).
    pub names: Arc<NameService>,
    pub model: Option<Arc<PlanetModel>>,
    pub society: Option<Arc<SocietyEngine>>,
    pub map: Option<Arc<PoliticalMap>>,
    pub home: Option<HomeSetup>,
    /// Cosmic year of the first instant (0 in a bare world).
    pub year: f64,
    /// Candidate years tried (w1 3.2 step 2).
    pub attempts: u32,
    /// Language index of every province of the map (map lore), for the names of residents.
    pub prov_lang: Vec<u32>,
    /// Site reasons of the home settlement (map lore): the tag-scoped jobs of its households.
    pub home_reasons: Vec<we_society::geo::Reason>,
    /// \[NEW\] No settlement passed the livability test (`we_sim::daily::livable`); the home is
    /// the untested choice and the world says so with a gap.
    pub harsh_home: bool,
    /// Species of the genesis persons: the one the society placed the home for
    /// (`MapLore::species`). In a bare world (no biosphere) what the spec says.
    pub species: Option<SpeciesId>,
    /// Sex of the head of the genesis household, a sex its species has; None = the keyed draw of
    /// the template human.
    pub head_sex: Option<Sex>,
}

impl Derived {
    /// The first instant of the world clock: `ceil(year * 525600)` minutes (w1 3.2 step 3).
    pub fn start(&self) -> Instant {
        Minute::from_years_ceil(self.year)
            .map(Instant::from_minute)
            .unwrap_or(Instant::ZERO)
    }
}

/// The names generator every world of this build runs on. It depends on neither the seed (a seed is part
/// of each name request) nor the spec nor the configuration, which has no names section.
pub(crate) fn world_names() -> Arc<NameService> {
    Arc::new(NameService::default_service())
}

/// First candidate year (w1 3.2 `_first_moment`): `first_block_year` years into the block of the
/// snapshot, one block later if that is before the snapshot.
pub fn first_year(snapshot: f64, block: i64, into: i64) -> f64 {
    let b = block as f64;
    let mut base = (snapshot / b).floor() * b + into as f64;
    if base < snapshot {
        base += b;
    }
    base
}

/// A cosmos error of genesis. The only address a genesis takes is the planet path of the spec, and
/// the only species it asks for is the requested one, so an address outside the tree and a species
/// the planet does not have are a wrong spec; everything else is a failure of the model.
fn cosmos_error(e: CosmosError) -> GenesisError {
    match e {
        CosmosError::PathTooLong(_)
        | CosmosError::BadComponent { .. }
        | CosmosError::NegativeComponent { .. }
        | CosmosError::WrongDepth { .. }
        | CosmosError::MissingSpecies(_) => GenesisError::Spec(e.to_string()),
        CosmosError::ForgedRef
        | CosmosError::Life(_)
        | CosmosError::FounderUnfit
        | CosmosError::NoSky(_)
        | CosmosError::Drift { .. }
        | CosmosError::BadArg(_)
        | CosmosError::BadRecord(_)
        | CosmosError::Planet(_)
        | CosmosError::Astro(_)
        | CosmosError::Sky(_) => GenesisError::Cosmos(e.to_string()),
    }
}

/// The profile of the genesis species. The society engine alone chooses it (`MapLore::species`), so
/// the home and the persons who live in it are always of one species.
fn home_species<'a>(lore: &MapLore, bio: &'a Biosphere) -> Result<&'a SpeciesProfile, GenesisError> {
    lore.species
        .and_then(|id| bio.species(id))
        .ok_or_else(|| GenesisError::Sim(format!("the species of the home ({:?}) is not in the biosphere", lore.species)))
}

/// The sex of the genesis head. A native species gives one of its own sexes (a requested sex it has
/// no body for is a wrong spec); the template keeps the request, or the draw every person gets.
fn genesis_sex(seed: WorldSeed, life: &LifeService, p: &SpeciesProfile, spec: &GenesisSpec) -> Result<Option<Sex>, GenesisError> {
    if is_template(p) {
        return Ok(spec.sex);
    }
    let rng = we_core::rng::Stream::root(seed).domain(DOMAIN_GENESIS).sub("head.body");
    match life.genesis_body_of(p, spec, rng) {
        Ok(body) => Ok(Some(body.sex)),
        Err(e @ CosmosError::Life(_)) => Err(GenesisError::Spec(format!("species {:?}: {e}", p.species_id))),
        // A profile that breaks its own contract is a failure of the model.
        Err(e) => Err(cosmos_error(e)),
    }
}

/// The colonisation targets of a derived world (s04b C.3.4): the star map of the very service its
/// genesis planet is registered in.
fn star_map(cosmos: Arc<PlanetCosmosService>) -> Arc<dyn TargetProvider> {
    Arc::new(CosmosTargets::new(cosmos))
}

/// Derives the planet, the year, the map and the home (w1 3.2 steps 1-3).
pub fn derive(
    seed: WorldSeed,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
) -> Result<Derived, GenesisError> {
    derive_with(seed, spec, cfg, star_map)
}

/// `derive` with the maker of the space branch's target provider.
fn derive_with(
    seed: WorldSeed,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    provider: impl FnOnce(Arc<PlanetCosmosService>) -> Arc<dyn TargetProvider>,
) -> Result<Derived, GenesisError> {
    let errs = cfg.errors();
    if let Some(e) = errs.first() {
        return Err(GenesisError::Config(e.clone()));
    }
    spec.check()
        .map_err(|e| GenesisError::Spec(format!("{e:?}")))?;
    let names = world_names();
    if cfg.genesis == GenesisMode::Bare {
        return Ok(Derived {
            names,
            model: None,
            society: None,
            map: None,
            home: None,
            year: 0.0,
            attempts: 0,
            prov_lang: Vec::new(),
            home_reasons: Vec::new(),
            harsh_home: false,
            species: spec.species,
            head_sex: spec.sex,
        });
    }
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: cfg.cosmos_subdiv,
        ..CosmosConfig::default()
    })
    .map(Arc::new)
    .map_err(|e| GenesisError::Cosmos(e.to_string()))?;
    let life = LifeService::new(
        LifeConfig {
            human_share: cfg.human_share,
        },
        None,
    )
    .map_err(|e| GenesisError::Cosmos(e.to_string()))?;
    // Without life: the year search asks for the biosphere of each candidate year.
    let planet = cosmos.try_genesis_world(seed, spec).map_err(cosmos_error)?;
    let model = assemble(&cosmos, &planet).map_err(cosmos_error)?;
    let society = SocietyEngine::new(cfg.tech.clone(), names).with_targets(provider(cosmos.clone()));
    first_home(model, &life, society, spec, cfg)
}

/// `first_home_with` under the biospheres the life service gives the planet.
fn first_home(
    model: PlanetModel,
    life: &LifeService,
    society: SocietyEngine,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
) -> Result<Derived, GenesisError> {
    first_home_with(model, life, society, spec, cfg, |m, year| m.with_life(life, spec, year))
}

/// The first candidate year that gives a home with a country (w1 3.2 step 2). `populate_year` sets
/// the biosphere of the planet in a candidate year. A year the society cannot use is followed by
/// the next one; an error no other year can mend ends the search. The species of a planet
/// change with its life epoch, so a requested species that one year lacks may live there in the
/// next, and so may a lead species with the requested sex when the spec names no species. A spec
/// that every candidate year refuses for one of the two is a wrong spec.
fn first_home_with(
    model: PlanetModel,
    life: &LifeService,
    society: SocietyEngine,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    populate_year: impl Fn(&mut PlanetModel, f64) -> Result<(), CosmosError>,
) -> Result<Derived, GenesisError> {
    // Shared with the oracles of the livability test, which end with each candidate year.
    let mut model = Arc::new(model);
    let snapshot = model.window.snapshot;
    let base = first_year(snapshot, cfg.block_years, cfg.first_block_year);
    let mut last = String::from("no attempt");
    // Candidate years without the requested species, or whose lead species lacks the requested sex.
    let mut absent = 0;
    // The last biosphere whose lead species lacks the requested sex.
    let mut sexless: Option<Biosphere> = None;
    for attempt in 0..cfg.first_tries {
        let year = base + f64::from(attempt) * cfg.block_years as f64;
        let own = Arc::get_mut(&mut model).ok_or_else(|| GenesisError::Cosmos("the planet model is still read by another year".into()))?;
        match populate_year(own, year) {
            Ok(()) => {}
            Err(e @ CosmosError::MissingSpecies(_)) => {
                absent += 1;
                last = e.to_string();
                continue;
            }
            Err(e) => return Err(cosmos_error(e)),
        }
        let Some(bio) = model.biosphere.as_ref() else {
            last = "no biosphere".into();
            continue;
        };
        // The same species with the same shares have the same lead: no home search can change it.
        if sexless.as_ref().is_some_and(|b| b.species == bio.species && b.shares == bio.shares) {
            absent += 1;
            continue;
        }
        // [NEW] The home must be a place where the body model lets people live: a housed, fed
        // adult and child live through a local year of its weather. The relatives who live elsewhere
        // live in places that pass the same test. If no tried settlement passes, the untested choice
        // stands, for the relatives too, and the world records a gap.
        let start = Minute::from_years_ceil(year).map(Instant::from_minute).unwrap_or(Instant::ZERO);
        let day_min = we_sim::time::day_minutes(model.sky.spin.solar_day_s.map(|s| s / 3600.0), model.sky.spin.star_locked, cfg.bare_place.day_min);
        // The bodies of the test live in the gravity and the air of this planet.
        let mut probe = WorldOracles::bare();
        probe.model = Some(Arc::clone(&model));
        probe.cfg = cfg.sim.clone();
        probe.weather = Some(Arc::new(we_sim::EngineWeather::from_model(&model, Epoch::new(start))));
        let year_days = (model.calendar.year_s / 60.0 / f64::from(day_min.max(1))).ceil();
        let days = if year_days.is_finite() { year_days.clamp(1.0, f64::from(cfg.sim.max_catchup_days.max(1))) as u32 } else { cfg.sim.max_catchup_days.max(1) };
        let livable = |lat: f64, lon: f64| we_sim::daily::livable(&probe, lat, lon, day_min, start, days).unwrap_or(true);
        let world = SocietyWorld { planet: &*model.surface, conditions: &model.conditions, biosphere: bio, tech: &cfg.tech };
        let tested = society.genesis_home(&world, spec, CosmicYear(year), Some(&livable));
        let harsh_home = matches!(tested, Err(SocietyFault::NoHome));
        let got = if harsh_home { society.genesis_home(&world, spec, CosmicYear(year), None) } else { tested };
        match got {
            Ok((map, home, lore)) => {
                let in_country = map
                    .settlements
                    .iter()
                    .find(|s| s.settlement_id == home.city_id)
                    .is_some_and(|s| s.country_id.is_some());
                let pop = we_contracts::consistency::population_errors(&map);
                if in_country && pop.is_empty() && home.check().is_ok() {
                    let home_reasons = home_reasons(&lore, home.city_id)?;
                    let profile = home_species(&lore, bio)?;
                    let head_sex = match genesis_sex(model.refs.seed, life, profile, spec) {
                        Ok(sex) => sex,
                        // Only the lead species of this life epoch lacks the sex.
                        Err(GenesisError::Spec(e)) if spec.wanted_species().is_none() => {
                            absent += 1;
                            last = e;
                            sexless = Some(bio.clone());
                            continue;
                        }
                        Err(e) => return Err(e),
                    };
                    let species = Some(profile.species_id);
                    return Ok(Derived {
                        names: society.names().clone(),
                        model: Some(Arc::clone(&model)),
                        society: Some(Arc::new(society)),
                        map: Some(Arc::new(map)),
                        home: Some(home),
                        year,
                        attempts: attempt + 1,
                        home_reasons,
                        prov_lang: lore.prov_lang,
                        harsh_home,
                        species,
                        head_sex,
                    });
                }
                last = if in_country {
                    format!("inconsistent map: {pop:?}")
                } else {
                    "home without a country".into()
                };
            }
            // A broken star map is not a bad year: no other year can mend it.
            Err(e @ SocietyFault::Targets(_)) => return Err(GenesisError::Cosmos(e.to_string())),
            // The gifts come from the config, the same for every year.
            Err(e @ SocietyFault::Gift(_)) => return Err(GenesisError::Config(e.to_string())),
            Err(e @ SocietyFault::SpeciesMissing) => {
                absent += 1;
                last = e.to_string();
            }
            Err(e) => last = e.to_string(),
        }
    }
    if absent == cfg.first_tries {
        return Err(GenesisError::Spec(format!("none of {absent} candidate years has the requested species or sex: {last}")));
    }
    Err(GenesisError::NoSuitablePlace {
        tries: cfg.first_tries,
        last,
    })
}

/// \[NEW\] Constant weather of a bare world.
pub struct ConstWeather(pub WeatherSample);

impl WeatherOracle for ConstWeather {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
        Some(self.0)
    }
    /// One row without an end. It has no beginning to tell either, so it is given from the instant asked.
    fn air_row(&self, _lat: f64, _lon: f64, at: Instant) -> Option<AirRow> {
        self.0.air_c.is_finite().then_some(AirRow { air_c: self.0.air_c, from: at, until: None })
    }
}

/// The polity oracle of a genesis world (w1 3.5.1, 3.22.1). Two queries of the `Society` port
/// together, both under the world's tech (`SocietyWorld.tech`):
/// * the counts of the political map by calendar year (`Society::genesis_counts`: the same genesis
///   history read at another year, without its names): which countries exist, their ids (the ids sites
///   and persons carry), their population, which of them owns each settlement and how many people it has;
/// * the polity simulator of the genesis world (`Society::genesis_polity`), started at
///   the home year with the genesis map's people and run only forward (asking for an earlier year
///   rebuilds it, w1 3.22.1): army, wars, allies, conscription, law code and food stock of a country, and
///   the guards of each settlement.
///
/// The simulator numbers its own states; a map country is the state that owns its capital's cell
/// in that year (`PolityQuery::state_of`). A war or alliance is reported against every map country
/// whose capital lies in the other state; a state that holds no map capital has no map id and so
/// cannot appear in `wars` / `allies`. Years before the home year are unavailable (the
/// simulator does not run backwards), as is a country whose capital no living state owns in that year.
/// Every refusal says why (`PolityUnavailable`), a fault of the society included, and the caller records
/// it in a gap. The owner of a settlement (`site_polity`) is a country of the same
/// year's map, so `facts` knows it unless its capital is such a one.
pub struct MapPolity {
    pub society: Arc<dyn Society + Send + Sync>,
    pub model: Arc<PlanetModel>,
    pub spec: GenesisSpec,
    /// `WorldConfig.tech` of the world.
    pub tech: TechConfig,
    pub home_year: f64,
    cache: Mutex<BTreeMap<i64, Result<Arc<GenesisCounts>, PolityUnavailable>>>,
    /// The running polity simulator; `Err` = it cannot be built for this world (not retried, the
    /// build is a pure function of the derived inputs).
    run: Mutex<Option<Result<Box<dyn PolityQuery>, PolityUnavailable>>>,
    /// The answers given for the last asked year.
    answers: Mutex<Option<YearAnswers>>,
}

/// What `MapPolity` answered about one year: the facts by map country and the guards by settlement.
struct YearAnswers {
    year: i64,
    facts: BTreeMap<PolityId, Result<PolityFacts, PolityUnavailable>>,
    guards: BTreeMap<SiteId, Result<u64, PolityUnavailable>>,
}

impl YearAnswers {
    /// The answers of `year`; those of another year are dropped.
    fn of(slot: &mut Option<YearAnswers>, year: i64) -> &mut YearAnswers {
        if slot.as_ref().is_some_and(|a| a.year != year) {
            *slot = None;
        }
        slot.get_or_insert_with(|| YearAnswers { year, facts: BTreeMap::new(), guards: BTreeMap::new() })
    }
}

/// Years kept by `MapPolity`.
pub const MAP_CACHE: usize = 8;

/// \[NEW\] Years of the society's tech timeline turned into cataclysm tech epochs, counted from the
/// genesis year (p5 2.3, DECISIONS.md 19). Past the horizon the schedule uses the p5 default
/// epoch. \[unverified\]
pub const TECH_HORIZON_YEARS: i64 = 1000;

/// What genesis created, for the start event and the god view.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GenesisInfo {
    pub home_site: SiteId,
    pub head: Option<PersonId>,
    pub year: f64,
    pub attempts: u32,
    pub persons: u32,
}

/// RNG domain of the genesis household draws \[NEW\].
pub const DOMAIN_GENESIS: we_core::rng::Domain = we_core::rng::Domain("world.genesis");

/// Share of household heads with a partner, of partners with work of their own, and of
/// households that keep a parent of the head \[NEW\] \[unverified\].
pub const HH_PARTNERED: f64 = 0.75;
pub const HH_PARTNER_WORKS: f64 = 0.5;
pub const HH_ELDER: f64 = 0.15;
/// Most children of one genesis household \[NEW\] \[unverified\].
pub const HH_MAX_CHILDREN: u64 = 4;

/// Age range of household heads \[NEW\] \[unverified\]: the density falls linearly from the
/// youngest to zero at the oldest (a pre-modern survival-shaped prior), so the age pyramid
/// thins out smoothly instead of ending at a cliff (WB-10).
pub const HEAD_AGE_MIN: f64 = 18.0;
pub const HEAD_AGE_MAX: f64 = 78.0;
/// Oldest person a genesis household holds \[NEW\] \[unverified\].
pub const HH_MAX_AGE: f64 = 85.0;
/// Fertile window of a mother: children are born when she is 17 to 45 \[NEW\] \[unverified\].
pub const MOTHER_FIRST: f64 = 17.0;
pub const MOTHER_LAST: f64 = 45.0;
/// Children at home are younger than this; grown children have left the household.
pub const CHILD_LEAVES: f64 = 18.0;
/// \[NEW\] \[unverified\] Before the industrial tier children from this age work in the family
/// trade (the head's occupation).
pub const CHILD_WORK_AGE: f64 = 12.0;

/// Where the jobs of the genesis households come from: the F.5 job rows open at the home
/// settlement (tech tier, size rank, town or countryside, site reasons).
pub struct JobPlace {
    pub tier: u8,
    pub rank: usize,
    pub in_town: bool,
    pub reasons: Vec<we_society::geo::Reason>,
}

/// \[NEW\] Households materialised on each side of an observed household on the roster (owner
/// decision 10: lazy residents near observed agents) \[unverified\]: about 50 persons around the
/// genesis household, about 100 around a controlled resident.
pub const RESIDENT_WINDOW: u32 = 16;

/// One household of the resident roster: how many persons were still to be placed when it was
/// drawn (the last household is cut to fit) and how many it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RosterHousehold {
    pub left: u32,
    pub size: u32,
}

/// \[NEW\] (goldens:G6) Who fills the home settlement since when. Generation 0 are the residents of
/// genesis (natural keys `genesis.hh.<k>.*`). After a skip that outlives them the settlement is
/// filled again by generation g > 0 (natural keys `gen.<g>.hh.<k>.*`): other people from draws of
/// their own, by the same rules.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RosterEpoch {
    pub generation: u32,
    /// The instant the ages of this generation are drawn for.
    pub at: Instant,
    /// Persons who live in the settlement apart from this generation; its households start after them.
    pub base: u32,
}

/// \[NEW\] The statistical roster of the home settlement (owner decision 10, w1 8.5): the
/// households that fill it up to the asked number of persons, as a pure function of the seed.
/// Household `i` is materialised (its persons are added to the world state, by the natural keys of
/// its generation, see [`RosterEpoch`]) only when it is near an observed agent; until then it costs
/// nothing and is simulated by nobody. Never serialized: re-derived from the seed, the genesis spec
/// and the epoch, which is all a save has to keep; which households are materialised is read from the
/// world state.
#[derive(Clone, Debug, PartialEq)]
pub struct Roster {
    /// Which generation of residents this is.
    pub epoch: RosterEpoch,
    pub site: SiteId,
    pub species: Option<SpeciesId>,
    /// The F.5 job rows open at the home settlement with their weights (occupation, weight).
    pub jobs: Vec<(String, f64)>,
    /// Tech tier of the home settlement.
    pub tier: u8,
    pub households: Vec<RosterHousehold>,
    seed: WorldSeed,
}

#[cfg(test)]
mod tests;

mod oracle_bundle;
pub use oracle_bundle::*;

mod populate;
pub use populate::*;

#[cfg(test)]
mod const_weather_tests {
    use super::*;

    #[test]
    fn constant_weather_is_one_row_without_an_end() {
        let bare = EngineConfig::bare().bare_weather.expect("the weather of a bare world");
        let w = ConstWeather(WeatherSample { air_c: -7.3, ..bare });
        for at in [Instant::ZERO, Instant::at_minute(-24), Instant::at_minute(1_000_000)] {
            let row = w.air_row(45.0, 10.0, at).expect("row");
            assert_eq!(row, AirRow { air_c: -7.3, from: at, until: None });
            assert_eq!(w.at(45.0, 10.0, at).expect("sample").air_c.to_bits(), row.air_c.to_bits());
        }
        for air_c in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(ConstWeather(WeatherSample { air_c, ..bare }).air_row(45.0, 10.0, Instant::ZERO), None);
        }
    }
}
