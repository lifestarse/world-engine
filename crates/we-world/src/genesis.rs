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
use we_sim::oracles::{PolityFacts, PolityOracle, PolityUnavailable, WeatherOracle};
use we_sim::state::{PersonInit, Relation, SiteState};
use we_sim::{SimEvent, WeatherSample, WorldOracles, WorldState};
use we_society::civ::space::TargetProvider;
use we_society::engine::{polity_seed, SocietyEngine};
use we_society::household::{works_with_head, CountryMoney};

/// The site of a `Bare` world: cell 1, 45 N 10 E (\[NEW\], arbitrary but fixed).
pub const BARE_SITE: SiteId = SiteId {
    cell: we_core::id::CellId(1),
    nth: 0,
};
pub const BARE_LAT: f64 = 45.0;
pub const BARE_LON: f64 = 10.0;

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
    mut model: PlanetModel,
    life: &LifeService,
    society: SocietyEngine,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    populate_year: impl Fn(&mut PlanetModel, f64) -> Result<(), CosmosError>,
) -> Result<Derived, GenesisError> {
    let snapshot = model.window.snapshot;
    let base = first_year(snapshot, cfg.block_years, cfg.first_block_year);
    let mut last = String::from("no attempt");
    // Candidate years without the requested species, or whose lead species lacks the requested sex.
    let mut absent = 0;
    // The last biosphere whose lead species lacks the requested sex.
    let mut sexless: Option<Biosphere> = None;
    for attempt in 0..cfg.first_tries {
        let year = base + f64::from(attempt) * cfg.block_years as f64;
        match populate_year(&mut model, year) {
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
        let day_min = we_sim::time::day_minutes(model.sky.spin.solar_day_s.map(|s| s / 3600.0), model.sky.spin.star_locked);
        let mut probe = WorldOracles::bare();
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
                        model: Some(Arc::new(model)),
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

impl MapPolity {
    pub fn new(
        society: Arc<dyn Society + Send + Sync>,
        model: Arc<PlanetModel>,
        spec: GenesisSpec,
        tech: TechConfig,
        home_year: f64,
        first: Option<&PoliticalMap>,
    ) -> MapPolity {
        let mut cache = BTreeMap::new();
        if let Some(m) = first {
            cache.insert(home_year.floor() as i64, Ok(Arc::new(GenesisCounts::of(m))));
        }
        MapPolity {
            society,
            model,
            spec,
            tech,
            home_year,
            cache: Mutex::new(cache),
            run: Mutex::new(None),
            answers: Mutex::new(None),
        }
    }

    /// The countries and borders of a timeline year, or why the history cannot be read there.
    pub fn counts_at(&self, year: i64) -> Result<Arc<GenesisCounts>, PolityUnavailable> {
        let mut cache = lock(&self.cache);
        if let Some(hit) = cache.get(&year) {
            return hit.clone();
        }
        let got = self.world().and_then(|w| {
            let counts = self.society.genesis_counts(&w, &self.spec, CosmicYear(self.home_year), CosmicYear(year as f64))?;
            Ok(Arc::new(counts))
        });
        while cache.len() >= MAP_CACHE {
            let Some(k) = cache.keys().next().copied() else {
                break;
            };
            cache.remove(&k);
        }
        cache.insert(year, got.clone());
        got
    }
}

impl MapPolity {
    fn world(&self) -> Result<SocietyWorld<'_>, PolityUnavailable> {
        let biosphere = self.model.biosphere.as_ref().ok_or(PolityUnavailable::NoBiosphere)?;
        Ok(SocietyWorld { planet: &*self.model.surface, conditions: &self.model.conditions, biosphere, tech: &self.tech })
    }

    /// Refuses the years before the home year.
    fn since_home(&self, year: i64) -> Result<(), PolityUnavailable> {
        if year < self.home_year.floor() as i64 {
            return Err(PolityUnavailable::BeforeHome);
        }
        Ok(())
    }

    /// Asks the polity simulator, run to `year`, which is not before the home year. It runs only forward, so
    /// a year before the last asked one starts it anew.
    fn in_year<T>(&self, year: i64, ask: impl FnOnce(&dyn PolityQuery) -> Result<T, PolityUnavailable>) -> Result<T, PolityUnavailable> {
        let mut run = lock(&self.run);
        if run.as_ref().is_some_and(|r| r.as_ref().is_ok_and(|w| w.year() > year)) {
            *run = None;
        }
        let built = run.get_or_insert_with(|| {
            let w = self.world()?;
            Ok(self.society.genesis_polity(&w, &self.spec, CosmicYear(self.home_year))?)
        });
        let w = built.as_mut().map_err(|why| why.clone())?;
        if w.year() < year {
            w.advance((year - w.year()) as f64)?;
        }
        ask(&**w)
    }

    /// The facts of map country `polity` in `year`, from the polity simulator run to that year.
    fn facts_from_sim(&self, map: &GenesisCounts, polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable> {
        let c = map.countries.iter().find(|c| c.country_id == polity).ok_or(PolityUnavailable::NotOnMap)?;
        self.in_year(year, |w| {
            let state_of = |k: &CountryCount| w.state_of(k.capital);
            let card = w.state_card(state_of(c).ok_or(PolityUnavailable::NoState)?)?;
            let others = |states: &[u32]| {
                map.countries
                    .iter()
                    .filter(|k| k.country_id != polity)
                    .filter(|k| state_of(k).is_some_and(|s| states.contains(&s)))
                    .map(|k| k.country_id)
                    .collect()
            };
            let sim = we_sim::society::facts_of(&card);
            Ok(PolityFacts {
                polity,
                population: c.population,
                wars: others(&card.wars),
                allies: others(&card.allies),
                ..sim
            })
        })
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

impl PolityOracle for MapPolity {
    fn facts(&self, polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable> {
        self.since_home(year)?;
        if let Some(hit) = YearAnswers::of(&mut lock(&self.answers), year).facts.get(&polity) {
            return hit.clone();
        }
        let got = self.counts_at(year).and_then(|map| self.facts_from_sim(&map, polity, year));
        YearAnswers::of(&mut lock(&self.answers), year).facts.insert(polity, got.clone());
        got
    }
    fn site_guard(&self, site: SiteId, year: i64) -> Result<u64, PolityUnavailable> {
        self.since_home(year)?;
        if let Some(hit) = YearAnswers::of(&mut lock(&self.answers), year).guards.get(&site) {
            return hit.clone();
        }
        let got = self.in_year(year, |w| Ok(w.settlement_guard(site)?));
        YearAnswers::of(&mut lock(&self.answers), year).guards.insert(site, got.clone());
        got
    }
    fn site_polity(&self, site: SiteId, year: i64) -> Result<Option<PolityId>, PolityUnavailable> {
        self.since_home(year)?;
        Ok(self.counts_at(year)?.owners.get(&site).copied())
    }
    /// A place the map of the year counts nobody in is empty.
    fn site_people(&self, site: SiteId, year: i64) -> Result<Option<u64>, PolityUnavailable> {
        self.since_home(year)?;
        Ok(Some(self.counts_at(year)?.people.get(&site).copied().unwrap_or(0)))
    }
}

/// \[NEW\] Years of the society's tech timeline turned into cataclysm tech epochs, counted from the
/// genesis year (p5 2.3, DECISIONS.md 19). Past the horizon the schedule uses the p5 default
/// epoch. \[unverified\]
pub const TECH_HORIZON_YEARS: i64 = 1000;

/// \[NEW\] \[unverified\] The cataclysm tech parameters of a tech tier over [t0, t1) (p5 2.3,
/// stubs:S16, DECISIONS.md 19). Modern: the TECH of the p5 tests, the Earth reference of p5 3.3
/// (4000 warheads of 100 kt at 0.02 nuclear wars a year, 400 reactors, 2 stations of 420 t,
/// bio-lab index 1, epidemics at 20 000 km/yr, a sky survey). Every older tier: the p5 default
/// epoch (no warheads, reactors, stations, bio-labs or sky survey; epidemics at 1000 km/yr).
pub fn tech_epoch(
    tier: we_contracts::genesis::TechTier,
    t0: f64,
    t1: f64,
) -> we_hazards::cataclysm::TechEpoch {
    use we_contracts::genesis::TechTier;
    use we_hazards::cataclysm::TechEpoch;
    match tier {
        TechTier::Modern => TechEpoch {
            t0,
            t1,
            warheads: 4000,
            warhead_kt: 100.0,
            war_risk: 0.02,
            reactors: 400,
            stations: 2,
            station_mass_t: 420.0,
            biolab: 1.0,
            grid: 1.0,
            spread_km_yr: 20_000.0,
            telescopes: true,
            ..TechEpoch::default()
        },
        TechTier::Neolithic
        | TechTier::Bronze
        | TechTier::Iron
        | TechTier::Medieval
        | TechTier::EarlyModern
        | TechTier::Industrial => TechEpoch {
            t0,
            t1,
            ..TechEpoch::default()
        },
    }
}

/// The cataclysm tech epochs of a timeline: the tier at the start, then each (calendar year, tier)
/// step in ascending year order, up to the calendar year `end` (cataclysm years from `epoch`,
/// p5 2.3). A step at or before the start sets the starting tier; steps at or after `end` are
/// past the span. An epoch never has zero length. Steps out of order are an error.
pub fn tech_epochs(
    epoch: &Epoch,
    at_start: we_contracts::genesis::TechTier,
    steps: &[(i64, we_contracts::genesis::TechTier)],
    end: i64,
) -> Result<Vec<we_hazards::cataclysm::TechEpoch>, String> {
    let t_of = |y: i64| {
        Minute::from_years_ceil(y as f64)
            .map(|m| we_hazards::cataclysm::years_of(epoch, Instant::from_minute(m)))
            .map_err(|e| format!("year {y}: {e:?}"))
    };
    let t_end = t_of(end)?;
    let (mut t0, mut tier) = (0.0, at_start);
    let mut out = Vec::new();
    let mut last = f64::NEG_INFINITY;
    for &(y, next) in steps {
        let t = t_of(y)?;
        if t < last {
            return Err(format!("tech step at year {y} is out of order"));
        }
        last = t;
        if t >= t_end {
            break;
        }
        if t > t0 {
            out.push(tech_epoch(tier, t0, t));
            t0 = t;
        }
        tier = next;
    }
    if t_end > t0 {
        out.push(tech_epoch(tier, t0, t_end));
    }
    Ok(out)
}

/// Persons of a political map per cataclysm region (REQ-COSMOS-10): every settlement counts on
/// the region of the landmass of its cell. Returns the map and the persons on no landmass.
pub fn region_population(
    planet: &we_planet::planet::Planet,
    map: &PoliticalMap,
) -> (BTreeMap<String, f64>, u64) {
    let mut by_id = BTreeMap::new();
    let mut off_land = 0u64;
    for st in &map.settlements {
        match we_cosmos::assembly::cell_region_id(planet, st.cell.0) {
            Some(id) => *by_id.entry(id).or_insert(0.0) += st.population as f64,
            None => off_land += st.population,
        }
    }
    (by_id, off_land)
}

/// The cataclysm schedule of a planet world (ARCHITECTURE.md C1): the plain-number planet input
/// through the typed adapter of we-hazards (requests/we-world.md 8), its regions peopled from the
/// genesis map (REQ-COSMOS-10), and the tech epochs of the society's timeline under `world_tech`,
/// the `WorldConfig.tech` (`Society::genesis_tech`, stubs:S16). What cannot be filled is a gap.
fn cataclysm_world(
    seed: WorldSeed,
    spec: &GenesisSpec,
    world_tech: &TechConfig,
    d: &Derived,
    model: &PlanetModel,
    epoch: &Epoch,
    gaps: &mut Vec<String>,
) -> Option<we_hazards::cataclysm::CataclysmWorld> {
    let mut planet = model.cataclysm_planet(0.0);
    match &d.map {
        Some(map) => {
            let (by_id, off_land) = region_population(&model.planet, map);
            let unlisted = planet.set_population(&by_id);
            if !unlisted.is_empty() {
                let persons: f64 = unlisted.iter().filter_map(|id| by_id.get(id)).sum();
                gaps.push(format!(
                    "world.cataclysm.population.unlisted:{persons} persons in {}",
                    unlisted.join(",")
                ));
            }
            if off_land > 0 {
                gaps.push(format!(
                    "world.cataclysm.population.off_land:{off_land} persons"
                ));
            }
        }
        None => gaps.push("world.cataclysm.population:no political map".to_string()),
    }
    let tech = match (&d.society, model.biosphere.as_ref()) {
        (Some(soc), Some(bio)) => {
            let from = d.year.floor() as i64;
            let end = from + TECH_HORIZON_YEARS;
            let world = SocietyWorld { planet: &*model.surface, conditions: &model.conditions, biosphere: bio, tech: world_tech };
            soc.genesis_tech(&world, spec, CosmicYear(d.year), end)
                .map_err(|e| e.to_string())
                .and_then(|(at, steps)| tech_epochs(epoch, at, &steps, end))
        }
        _ => Err("no society".to_string()),
    };
    let tech = match tech {
        Ok(t) => t,
        Err(e) => {
            gaps.push(format!("world.cataclysm.tech:{e}"));
            Vec::new()
        }
    };
    let input = we_hazards::cataclysm::PlanetInput::from(&planet);
    match we_hazards::cataclysm::CataclysmWorld::new(seed.0, input, tech, Vec::new()) {
        Ok(w) => Some(w),
        Err(e) => {
            gaps.push(format!("world.cataclysm.input:{e}"));
            None
        }
    }
}

/// The read-only oracle bundle of a derived world (ARCHITECTURE.md 8.4).
pub fn oracles(
    seed: WorldSeed,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    d: &Derived,
    epoch: Epoch,
) -> (WorldOracles, Vec<String>) {
    let mut gaps = Vec::new();
    if d.harsh_home {
        gaps.push("world.genesis.harsh_home".to_string());
    }
    if let Some(f) = d.model.as_ref().and_then(|m| m.forced.as_ref()) {
        // No attempt of the charted search gave a usable planet: air and water were set by hand.
        gaps.push(format!("world.genesis.forced_planet:{f}"));
    }
    if let Some(id) = d.species.filter(|s| *s != HUMAN_ID) {
        // The person model (body, ages, spans, life stages, household shape) knows the template
        // human only.
        gaps.push(format!("world.genesis.species_body:{id:?} is given human bodies, ages, life stages and households"));
    }
    let mut or = WorldOracles::bare();
    or.names = d.names.clone();
    or.cfg = cfg.sim.clone();
    or.laws = Arc::new(cfg.world_laws.clone());
    or.judge = if cfg.python_parity {
        we_checks::Judge::python_parity()
    } else {
        we_checks::Judge::standard()
    };
    match &d.model {
        Some(model) => {
            or.model = Some(model.clone());
            or.weather = Some(Arc::new(we_sim::EngineWeather::from_model(model, epoch)));
            if let Some(w) = cataclysm_world(seed, spec, &cfg.tech, d, model, &epoch, &mut gaps) {
                or.cataclysm = Some(Arc::new(w));
            }
            if let Some(soc) = &d.society {
                or.polity = Some(Arc::new(MapPolity::new(
                    soc.clone(),
                    model.clone(),
                    spec.clone(),
                    cfg.tech.clone(),
                    d.year,
                    d.map.as_deref(),
                )));
            }
        }
        None => {
            or.bare_lux = cfg.bare_lux;
            if let Some(w) = cfg.bare_weather {
                or.weather = Some(Arc::new(ConstWeather(w)));
            }
        }
    }
    (or, gaps)
}

/// What genesis created, for the start event and the god view.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GenesisInfo {
    pub home_site: SiteId,
    pub head: Option<PersonId>,
    pub year: f64,
    pub attempts: u32,
    pub persons: u32,
}

fn relation_of(key: &str) -> Relation {
    match key {
        "mother" => Relation::Mother,
        "father" => Relation::Father,
        "brother" => Relation::Brother,
        "sister" => Relation::Sister,
        "grandmother" => Relation::Grandmother,
        "grandfather" => Relation::Grandfather,
        "husband" => Relation::Husband,
        "wife" => Relation::Wife,
        "spouse" => Relation::Spouse,
        "partner" => Relation::Partner,
        "son" => Relation::Son,
        "daughter" => Relation::Daughter,
        "cousin" => Relation::Cousin,
        "neighbor" | "neighbour" => Relation::Neighbor,
        "landlord" => Relation::Landlord,
        "colleague" | "coworker" => Relation::Colleague,
        _ => Relation::Acquaintance,
    }
}

fn add(
    st: &mut WorldState,
    or: &WorldOracles,
    init: PersonInit,
    events: &mut Vec<SimEvent>,
) -> Result<PersonId, GenesisError> {
    let (id, ev) = st
        .add_person(or, init)
        .map_err(|e| GenesisError::Sim(e.to_string()))?;
    events.extend(ev);
    Ok(id)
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
/// Site reasons of the home settlement in the map lore. The society engine records reasons for
/// every settlement of the map, so a home missing there is a broken map, not a site without tags.
pub fn home_reasons(lore: &MapLore, home: SiteId) -> Result<Vec<we_society::geo::Reason>, GenesisError> {
    lore.site_reasons
        .get(&home)
        .cloned()
        .ok_or_else(|| GenesisError::Sim(format!("home settlement {home:?} has no site reasons in the map lore")))
}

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

/// A head age from `u` in [0, 1): the inverse of the linear-falling density on
/// [`HEAD_AGE_MIN`, `HEAD_AGE_MAX`].
pub fn head_age(u: f64) -> f64 {
    HEAD_AGE_MAX - (HEAD_AGE_MAX - HEAD_AGE_MIN) * (1.0 - u.clamp(0.0, 1.0)).sqrt()
}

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

impl Roster {
    /// The roster that fills `site` from the `epoch.base` persons who are there already up to `want`.
    pub fn plan(
        seed: WorldSeed,
        site: SiteId,
        species: Option<SpeciesId>,
        place: &JobPlace,
        epoch: RosterEpoch,
        want: u32,
    ) -> Result<Roster, GenesisError> {
        let jobs = we_society::household::HouseholdPack::builtin()
            .job_rows(place.tier, place.rank, place.in_town, &place.reasons)
            .into_iter()
            .map(|(j, w)| (j.occupation.clone(), w))
            .collect();
        let mut r = Roster {
            epoch,
            site,
            species,
            jobs,
            tier: place.tier,
            households: Vec::new(),
            seed,
        };
        let mut placed = epoch.base;
        while placed < want {
            let left = want - placed;
            let size = r.draw(r.households.len() as u32, left)?.len() as u32;
            r.households.push(RosterHousehold { left, size });
            placed += size;
        }
        Ok(r)
    }

    /// Persons of the whole roster, materialised or not.
    pub fn persons(&self) -> u32 {
        self.households.iter().map(|h| h.size).sum()
    }

    /// What the natural keys of this generation start with; the household number follows.
    fn key_prefix(&self) -> String {
        match self.epoch.generation {
            0 => "genesis.hh.".to_string(),
            g => format!("gen.{g}.hh."),
        }
    }

    /// The draws of household `k` of this generation.
    fn stream(&self, k: u32) -> we_core::rng::Stream {
        let s = we_core::rng::Stream::root(self.seed).domain(DOMAIN_GENESIS);
        match self.epoch.generation {
            0 => s.sub(k),
            g => s.sub("generation").sub(g).sub(k),
        }
    }

    /// Roster position of a person's household: household `i` of this generation is at `i + 1`; the
    /// genesis household, the residents of other generations and everybody else at 0.
    pub fn position(&self, natural: &str) -> u32 {
        natural
            .strip_prefix(self.key_prefix().as_str())
            .and_then(|r| r.split('.').next())
            .and_then(|k| k.parse::<u32>().ok())
            .map_or(0, |k| k.saturating_add(1))
    }

    /// Households within [`RESIDENT_WINDOW`] positions of any of the anchor positions, ascending.
    pub fn near(&self, anchors: &BTreeSet<u32>) -> Vec<usize> {
        let n = self.households.len();
        let mut out = BTreeSet::new();
        for a in anchors {
            let lo = a.saturating_sub(RESIDENT_WINDOW).max(1) as usize;
            let hi = (a.saturating_add(RESIDENT_WINDOW) as usize).min(n);
            out.extend((lo..=hi).map(|q| q - 1));
        }
        out.into_iter().collect()
    }

    /// The persons of household `i` at `epoch.at`, head first; the others name no head yet.
    pub fn members(&self, i: usize) -> Result<Vec<PersonInit>, GenesisError> {
        match self.households.get(i) {
            Some(h) => self.draw(i as u32, h.left),
            None => Ok(Vec::new()),
        }
    }

    /// \[NEW\] The draws of household `k` with `left` persons still to place: a working head,
    /// usually a partner, children and sometimes a parent of the head. Every draw is keyed by the
    /// generation and the household number, so the same seed gives the same people.
    fn draw(&self, k: u32, left: u32) -> Result<Vec<PersonInit>, GenesisError> {
        let site = self.site;
        let species = self.species;
        // F.5 weighted pick over the job rows of the place (the same weights `Household::draw`
        // uses for the first household's occupation).
        let rows: Vec<(&str, f64)> = self.jobs.iter().map(|(o, w)| (o.as_str(), *w)).collect();
        let job = |u: f64| -> Result<String, GenesisError> {
            we_society::household::weighted(&rows, u)
                .map(str::to_string)
                .ok_or_else(|| GenesisError::Sim(format!("no household job at tech tier {}", self.tier)))
        };
        let children_work = usize::from(self.tier) < we_contracts::genesis::TechTier::Industrial.index();
        let s = self.stream(k);
        let key = format!("{}{k}", self.key_prefix());
        let mut out = Vec::new();
        if left == 0 {
            return Ok(out);
        }
        let mut left = left;
        let head_sex = if s.unit("sex") < 0.5 {
            Sex::Female
        } else {
            Sex::Male
        };
        let head_age = head_age(s.unit("age"));
        let head_occ = job(s.unit("occ"))?;
        let mut init = PersonInit::new(format!("{key}.head"), site);
        init.relation = Some(Relation::Head);
        init.species = species;
        init.sex = Some(head_sex);
        init.age = Some(head_age);
        init.occupation = Some(head_occ.clone());
        out.push(init);
        left -= 1;
        if left > 0 && s.unit("partnered") < HH_PARTNERED {
            let age = (head_age + 10.0 * (s.unit("partner_age") - 0.5)).clamp(MOTHER_FIRST, HH_MAX_AGE);
            let mut init = PersonInit::new(format!("{key}.partner"), site);
            init.relation = Some(if head_sex == Sex::Male {
                Relation::Wife
            } else {
                Relation::Husband
            });
            init.species = species;
            init.age = Some(age);
            if s.unit("partner_works") < HH_PARTNER_WORKS {
                init.occupation = Some(job(s.unit("partner_occ"))?);
            }
            out.push(init);
            left -= 1;
            // Children at home: born inside the mother's fertile window and not yet grown.
            let mother_age = if head_sex == Sex::Female { head_age } else { age };
            let lo = (mother_age - MOTHER_LAST).max(0.0);
            let hi = (mother_age - MOTHER_FIRST).min(CHILD_LEAVES);
            let kids = if hi - lo > 0.5 {
                s.below("kids", HH_MAX_CHILDREN + 1).min(u64::from(left)) as u32
            } else {
                0
            };
            for j in 0..kids {
                let c = s.sub("kid").sub(j);
                let mut init = PersonInit::new(format!("{key}.child.{j}"), site);
                init.relation = Some(if c.unit("sex") < 0.5 {
                    Relation::Daughter
                } else {
                    Relation::Son
                });
                init.species = species;
                let age = (lo + (hi - lo) * c.unit("age")).max(0.1);
                init.age = Some(age);
                if children_work && age >= CHILD_WORK_AGE {
                    init.occupation = Some(head_occ.clone());
                }
                out.push(init);
                left -= 1;
            }
        }
        // A parent of the head lives in only while the head is young enough to have one alive.
        let elder_age = head_age + 18.0 + 12.0 * s.unit("elder_age");
        if left > 0 && s.unit("elder") < HH_ELDER && elder_age <= HH_MAX_AGE {
            let mut init = PersonInit::new(format!("{key}.elder"), site);
            init.relation = Some(if s.unit("elder_sex") < 0.5 {
                Relation::Mother
            } else {
                Relation::Father
            });
            init.species = species;
            init.age = Some(elder_age);
            out.push(init);
        }
        Ok(out)
    }
}

/// Persons of the genesis household (the head and the kin of the home record): the roster
/// starts after them.
fn genesis_household(st: &WorldState) -> u32 {
    st.people
        .iter()
        .filter(|(_, p)| p.core.natural == "genesis.head" || p.core.natural.starts_with("genesis.kin."))
        .count() as u32
}

/// The home settlement of a world and where its household jobs come from: from the derived map
/// (tech tier, size rank of its urban population, town when urban outnumbers rural as for the
/// site state, site reasons of the map lore), or the bare spec (a rank-0 countryside site).
pub fn home_place(spec: &GenesisSpec, d: &Derived) -> Result<(SiteId, JobPlace), GenesisError> {
    match (&d.map, &d.home) {
        (Some(map), Some(home)) => {
            let s = map
                .settlements
                .iter()
                .find(|s| s.settlement_id == home.city_id)
                .ok_or_else(|| GenesisError::Sim("home settlement is not on the map".into()))?;
            let place = JobPlace {
                tier: map.tech.index() as u8,
                rank: we_society::tech::tier_of(s.urban).rank(),
                in_town: s.urban > s.rural,
                reasons: d.home_reasons.clone(),
            };
            Ok((home.city_id, place))
        }
        _ => Ok((
            BARE_SITE,
            JobPlace {
                tier: spec.tech.index() as u8,
                rank: 0,
                in_town: false,
                reasons: Vec::new(),
            },
        )),
    }
}

/// Generation 0 of the resident roster: the residents of the first instant, after the genesis
/// household in `st`.
pub fn first_epoch(d: &Derived, st: &WorldState) -> RosterEpoch {
    RosterEpoch { generation: 0, at: d.start(), base: genesis_household(st) }
}

/// \[NEW\] (goldens:G6) The generation after `prev`: it fills `site` at `now` around the residents
/// still living there. Everybody who has died by `now` must be settled as dead in `st` already.
pub fn next_epoch(prev: RosterEpoch, st: &WorldState, site: SiteId, now: Instant) -> RosterEpoch {
    RosterEpoch { generation: prev.generation + 1, at: now, base: st.residents(site).len() as u32 }
}

/// The resident roster of a world (see [`Roster`]) in `epoch`: the home settlement and its job place
/// from [`home_place`].
///
/// Known limit: the job place (tech tier, size rank, town or countryside, site reasons) is that of the
/// genesis map for every generation. In a world whose tech timeline takes a step, or whose home grows
/// into another size rank, a later generation should draw from the job rows of its own year; nothing
/// moves the tech tier of a site after genesis yet (`SiteState.tech`), so the roster does not pretend
/// to know it.
pub fn roster(seed: WorldSeed, spec: &GenesisSpec, cfg: &EngineConfig, d: &Derived, epoch: RosterEpoch) -> Result<Roster, GenesisError> {
    let (site, place) = home_place(spec, d)?;
    let want = spec.persons.clamp(1, cfg.max_genesis_persons.max(1));
    Roster::plan(seed, site, d.species, &place, epoch, want)
}

/// \[NEW\] Materialises household `i` of the roster at `now` (idempotent: persons that exist are
/// kept). Every person keeps the birth and life span it has at the start of its generation
/// (`roster.epoch.at`), so the same resident is the same whenever it is first observed; a resident
/// whose span ended before `now` died unobserved and is not created. Returns the persons added.
pub fn materialise_household(
    st: &mut WorldState,
    or: &WorldOracles,
    roster: &Roster,
    i: usize,
    now: Instant,
    events: &mut Vec<SimEvent>,
) -> Result<Vec<PersonId>, GenesisError> {
    let start = roster.epoch.at;
    let elapsed_y = now.since(start).as_minutes_floor().max(0) as f64 / we_core::time::MINUTES_PER_YEAR as f64;
    let mut head: Option<PersonId> = None;
    let mut added = Vec::new();
    for (n, mut init) in roster.members(i)?.into_iter().enumerate() {
        let pid = we_sim::det::person_id(st.seed, &init.natural);
        let rel = init.relation.unwrap_or(Relation::Acquaintance);
        let age0 = init
            .age
            .filter(|a| a.is_finite() && *a >= 0.0)
            .ok_or_else(|| GenesisError::Sim(format!("roster person {} has no age", init.natural)))?
            .min(120.0);
        let span = we_sim::life::span_of(st.seed, pid, rel, age0);
        let (born, dies) = we_sim::life::born_dies(start, age0, span);
        let exists = st.people.contains(pid);
        if !exists && dies > now {
            init.age = Some(age0 + elapsed_y);
            init.head = head.filter(|h| st.people.contains(*h));
            let (id, ev) = st
                .add_person_at(or, init, now)
                .map_err(|e| GenesisError::Sim(e.to_string()))?;
            events.extend(ev);
            if let Some(p) = st.people.get_mut(id) {
                p.core.born = born;
                p.core.dies = dies;
                if let Some(first) = p.ext.trail.first_mut() {
                    first.1 = born;
                }
            }
            added.push(id);
        }
        if n == 0 && st.people.contains(pid) {
            head = Some(pid);
        }
    }
    Ok(added)
}

/// \[NEW\] Gives every listed person without a real name one from the names generator, in the
/// language of the settlement. The map's fallback names ("N" + id digits, used when the map could
/// not name a person without a sex) are replaced too. A person the generator cannot name keeps what
/// he has and is reported as a gap (`we_sim::vital::NAME_GAP`).
fn name_people(st: &mut WorldState, or: &WorldOracles, ids: &BTreeSet<PersonId>, events: &mut Vec<SimEvent>) {
    let todo: Vec<(PersonId, SiteId, Sex)> = st
        .people
        .iter()
        .filter(|(id, _)| ids.contains(id))
        .filter(|(_, p)| match p.core.name.as_deref() {
            None => true,
            Some(n) => n.len() > 1 && n.starts_with('N') && n[1..].bytes().all(|b| b.is_ascii_digit()),
        })
        .filter_map(|(id, p)| p.core.sex.map(|s| (id, p.core.site, s)))
        .collect();
    for (pid, site, sex) in todo {
        let (name, gap) = we_sim::vital::person_name(st, or, site, pid, sex);
        events.extend(gap);
        if let (Some(name), Some(p)) = (name, st.people.get_mut(pid)) {
            p.core.name = Some(name);
        }
    }
}

/// A row of the autobiographical seeding (s08 3.21) for any genesis person: seen, with the
/// confidence of the seeding table (`SEED_CONF`) and the importance `imp` of the row.
fn learn(st: &mut WorldState, who: PersonId, key: &str, value: String, imp: f64, events: &mut Vec<SimEvent>) {
    let Ok(fact) = FactId::new(key) else { return };
    let at = st.now;
    if let Err(e) = st.knowledge.learn(
        ActorId::Person(who),
        Learn::new(fact, Value::Str(value), at)
            .with_conf(SEED_CONF)
            .with_imp(imp),
    ) {
        events.extend(st.gap("world.genesis.knowledge", format!("{who:?}:{e}")));
    }
}

/// Radius of the planet in km (Earth's in a bare world), for the gravity model of origins.
fn radius_km(d: &Derived) -> f64 {
    d.model
        .as_ref()
        .map_or(we_core::units::R_EARTH_M / 1000.0, |m| {
            we_contracts::ports::PlanetHandle::card(&*m.surface).radius_m / 1000.0
        })
}

/// Origins (w1 3.17) and the carried items of the listed persons, in id order.
fn origins_and_gear(st: &mut WorldState, ids: &BTreeSet<PersonId>, radius_km: f64) {
    for pid in ids {
        let origin = we_sim::origin::assign(st, *pid, radius_km);
        if let (Some(o), Some(p)) = (origin, st.people.get_mut(*pid)) {
            if p.core.origin.is_none() {
                p.core.origin = Some(o);
            }
        }
        we_sim::gear::materialize_items(st, *pid);
    }
}

/// What a person knows from the start: the rows `home.city`, `home.address` and `work.occupation`
/// of s08 3.21, under the keys and importances of `first_life_rows`.
fn starting_knowledge(st: &mut WorldState, ids: &BTreeSet<PersonId>, events: &mut Vec<SimEvent>) {
    for pid in ids {
        let Some(p) = st.people.get(*pid) else {
            continue;
        };
        let site_name = st.sites.get(p.core.site).and_then(|s| s.name.clone());
        let occ = p.core.occupation.clone();
        let addr = p.ext.address.as_ref().map(|a| a.to_string());
        if let Some(v) = site_name {
            learn(st, *pid, "home.city", v, 0.95, events);
        }
        if let Some(v) = addr {
            learn(st, *pid, "home.address", v, 0.85, events);
        }
        if let Some(v) = occ {
            learn(st, *pid, "work.occupation", v, 0.85, events);
        }
    }
}

/// \[NEW\] Completes residents materialised after genesis (w1 8.5) the way genesis completes its
/// persons: names, homes (nobody who already lives somewhere moves), origins, items, languages,
/// literacy and the starting knowledge. Only the new persons are touched.
pub fn settle_new(st: &mut WorldState, or: &WorldOracles, d: &Derived, new: &BTreeSet<PersonId>, events: &mut Vec<SimEvent>) {
    let now = st.now;
    name_people(st, or, new, events);
    events.extend(we_sim::homes::assign_new(st, new));
    origins_and_gear(st, new, radius_km(d));
    for pid in new {
        let Some(site) = st.people.get(*pid).map(|p| p.core.site) else {
            continue;
        };
        let tech_k = st.sites.get(site).and_then(|s| s.tech_k);
        let langs = we_sim::langs::langs_of(st, *pid, now);
        let lit = we_sim::langs::literacy_of(st, *pid, tech_k, now);
        if let Some(p) = st.people.get_mut(*pid) {
            p.langs = langs;
            p.literacy = lit;
        }
    }
    starting_knowledge(st, new, events);
}

/// Creates the state of the first instant (w1 3.2 steps 3-7).
pub fn populate(
    seed: WorldSeed,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    d: &Derived,
    or: &WorldOracles,
) -> Result<(WorldState, Vec<SimEvent>, GenesisInfo), GenesisError> {
    let now = d.start();
    let mut st = WorldState::new(seed, now);
    let mut events = Vec::new();
    let (home_site, head) = match (&d.model, &d.map, &d.home) {
        (Some(model), Some(map), Some(home)) => {
            st.planet = Some(model.refs.clone());
            let day_min = we_sim::time::day_minutes(
                model.sky.spin.solar_day_s.map(|s| s / 3600.0),
                model.sky.spin.star_locked,
            );
            // [NEW] w1 8.9: the reference income of a settlement. The home income is the only local figure; it
            // holds in every settlement of the home country, and in another country as much of that
            // country's money (F.5). The money is drawn per country id (0 = none), as for the home.
            let bio = model.biosphere.as_ref().ok_or_else(|| GenesisError::Sim("the home planet has no biosphere".into()))?;
            let money_seed = polity_seed(&model.conditions, bio);
            let money_of = |country: Option<PolityId>| CountryMoney::of(money_seed, country.map_or(0, |c| c.0));
            let home_money = money_of(map.settlement(home.city_id).and_then(|s| s.country_id));
            let site_of = |id: SiteId, lod: Lod| -> Option<SiteState> {
                let s = map.settlements.iter().find(|s| s.settlement_id == id)?;
                let mut site = SiteState::new(id, s.lat, s.lon, now);
                site.name = Some(s.name.clone());
                site.lod = lod;
                site.day_min = day_min;
                site.population = s.population;
                site.tech = map.tech;
                site.polity = s.country_id;
                site.province = Some(s.province_id);
                site.name_lang = d.prov_lang.get(s.province_id.0 as usize).copied();
                site.urban = s.urban > s.rural;
                if home.monthly_income.0 > 0 {
                    site.ref_income = Money(home_money.income_in(home.monthly_income.0, money_of(s.country_id)));
                }
                Some(site)
            };
            let home_state = site_of(home.city_id, Lod::Active)
                .ok_or_else(|| GenesisError::Sim("home settlement is not on the map".into()))?;
            let (hlat, hlon) = (home_state.lat, home_state.lon);
            st.add_site(home_state);
            for k in &home.people {
                if let Some(s) = site_of(k.settlement_id, Lod::Background) {
                    st.add_site(s);
                }
            }
            // Further active settlements: the nearest ones by chord distance, ties by id.
            if spec.active_settlements > 1 {
                let xyz = |lat: f64, lon: f64| {
                    let (la, lo) = (lat.to_radians(), lon.to_radians());
                    (
                        we_core::math::cos(la) * we_core::math::cos(lo),
                        we_core::math::cos(la) * we_core::math::sin(lo),
                        we_core::math::sin(la),
                    )
                };
                let h = xyz(hlat, hlon);
                let mut near: Vec<(f64, SiteId)> = map
                    .settlements
                    .iter()
                    .filter(|s| s.settlement_id != home.city_id && s.population > 0)
                    .map(|s| {
                        let p = xyz(s.lat, s.lon);
                        let (dx, dy, dz) = (p.0 - h.0, p.1 - h.1, p.2 - h.2);
                        (dx * dx + dy * dy + dz * dz, s.settlement_id)
                    })
                    .collect();
                near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                for (_, id) in near.into_iter().take(spec.active_settlements as usize - 1) {
                    if let Some(mut s) = site_of(id, Lod::Active) {
                        if let Some(existing) = st.sites.get_mut(id) {
                            existing.lod = Lod::Active;
                        } else {
                            s.lod = Lod::Active;
                            st.add_site(s);
                        }
                    }
                }
            }
            let mut init = PersonInit::new("genesis.head", home.city_id);
            init.relation = Some(Relation::Head);
            init.age = spec.age_years;
            init.sex = d.head_sex;
            init.species = d.species;
            init.name = spec.name.clone();
            init.occupation = Some(home.occupation.as_str().to_string());
            let head = add(&mut st, or, init, &mut events)?;
            // The colleague and the boss work where the head does (DECISIONS 52), whatever their own trade:
            // the place graph has one workplace per occupation, so they get the head's here.
            let head_work = crate::places::place_id(seed, home.city_id, &crate::places::work_key(home.occupation.as_str()));
            for k in &home.people {
                let rel = k.relation.as_str();
                if matches!(rel, "head" | "self" | "me") {
                    continue;
                }
                let site = if st.sites.contains(k.settlement_id) {
                    k.settlement_id
                } else {
                    home.city_id
                };
                let mut init = PersonInit::new(format!("genesis.kin.{}", k.person_id.0), site);
                init.relation = Some(relation_of(rel));
                init.head = Some(head);
                init.name = Some(k.name.clone());
                if k.sex.is_some() {
                    init.sex = k.sex;
                }
                init.occupation = k.occupation.as_ref().map(|o| o.as_str().to_string());
                init.species = d.species;
                let pid = add(&mut st, or, init, &mut events)?;
                if works_with_head(rel) && site == home.city_id {
                    if let Some(job) = st.people.get_mut(pid).and_then(|p| p.econ.job.as_mut()) {
                        job.place = Some(head_work);
                    }
                }
            }
            (home.city_id, head)
        }
        _ => {
            let mut site = SiteState::new(BARE_SITE, BARE_LAT, BARE_LON, now);
            site.lod = Lod::Active;
            site.population = cfg.bare_population;
            site.tech = spec.tech;
            st.add_site(site);
            let mut init = PersonInit::new("genesis.head", BARE_SITE);
            init.relation = Some(Relation::Head);
            init.age = spec.age_years;
            init.sex = d.head_sex;
            init.species = d.species;
            init.name = spec.name.clone();
            let head = add(&mut st, or, init, &mut events)?;
            (BARE_SITE, head)
        }
    };
    // Further residents of the home settlement: the roster households near the genesis household
    // are materialised from natural keys (w1 3.16) as whole households; the rest of the roster
    // stays statistical until an observed agent comes near (owner decision 10, w1 8.5).
    let roster = roster(seed, spec, cfg, d, first_epoch(d, &st))?;
    for i in roster.near(&BTreeSet::from([0])) {
        materialise_household(&mut st, or, &roster, i, now, &mut events)?;
    }
    let ids: BTreeSet<PersonId> = st.people.keys().collect();
    name_people(&mut st, or, &ids, &mut events);
    events.extend(we_sim::homes::assign(&mut st));
    origins_and_gear(&mut st, &ids, radius_km(d));
    let sites: Vec<SiteId> = st.sites.keys().collect();
    for s in sites {
        we_sim::langs::refresh(&mut st, s, now);
    }
    // Starting knowledge of every genesis person (w1 3.2 step 7 [NEW]: not only the head).
    starting_knowledge(&mut st, &ids, &mut events);
    let info = GenesisInfo {
        home_site,
        head: Some(head),
        year: d.year,
        attempts: d.attempts,
        persons: st.people.len() as u32,
    };
    Ok((st, events, info))
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::time::Span;
    use we_society::civ::CivWorld;

    /// The constant light of a bare world reaches every reader of the oracles, so a road in the dark
    /// is walked slower; a floor is not.
    #[test]
    fn the_light_of_a_bare_world_is_the_light_of_its_roads() {
        let pace = |lux: f64| {
            let e = crate::scene::fixture::bare(43, 4, |c| c.bare_lux = Some(lux));
            let now = e.st.now;
            let site = e.info().home_site;
            assert_eq!(we_sim::sky::lux_at(&e.st, &e.or, site, now), Some(lux));
            let who = e.info().head.expect("a head");
            we_sim::oracles::WalkPace::of(&e.st, &e.or, who, now).expect("a body")
        };
        let (day, dark) = (pace(10_000.0), pace(0.1));
        assert!(dark.outdoors_ms > 0.0 && dark.outdoors_ms < day.outdoors_ms, "{dark:?} vs {day:?}");
        assert_eq!(dark.indoors_ms, day.indoors_ms);
    }

    /// The laws of a world come from its configuration, and a set this build cannot run stops genesis.
    #[test]
    fn the_laws_of_a_world_are_those_of_its_configuration() {
        use we_contracts::laws::Num;
        let ordinary = crate::scene::fixture::bare(43, 2, |_| ());
        assert!(ordinary.or.laws.is_ordinary());
        assert_eq!(ordinary.or.laws().num(Num::PointLoad), Num::PointLoad.ordinary().value);
        let bytes = ordinary.snapshot_bytes().expect("snapshot");
        assert!(!String::from_utf8_lossy(&bytes).contains("world_laws"), "an ordinary world has no such key");

        let seed = WorldSeed(43);
        let mut spec: GenesisSpec = serde_json::from_str("{}").expect("spec");
        spec.persons = 2;
        let mut cfg = EngineConfig::bare();
        let d = derive(seed, &spec, &cfg).expect("an ordinary world");
        cfg.world_laws.numbers.insert(Num::PointLoad, 1.2);
        // `derive` refuses the set (below); the oracles hand on what the configuration says, never the ordinary
        // numbers in its place.
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        assert_eq!(*or.laws, cfg.world_laws);
        assert_eq!(or.laws().num(Num::PointLoad), 1.2);

        let made = crate::engine::Engine::genesis(seed, &spec, cfg, we_core::record::MemStore::new());
        match made.err() {
            Some(GenesisError::Config(m)) => assert_eq!(m, "world_laws.numbers.point_load: not read by this build yet"),
            other => panic!("expected a refused configuration, got {other:?}"),
        }
    }

    #[test]
    fn tech_epochs_follow_the_timeline_steps() {
        use we_contracts::genesis::TechTier;
        // The world starts at calendar year 100 (cataclysm t = 0); Julian years per 365-day year.
        let epoch = Epoch::new(Instant::from_minute(
            Minute::from_years_ceil(100.0).unwrap(),
        ));
        let k = 365.0 / 365.25;
        // The step at year 50 is before the start: it sets the starting tier (Modern, not Bronze).
        let steps = [
            (50, TechTier::Modern),
            (110, TechTier::Industrial),
            (130, TechTier::Modern),
            (400, TechTier::Medieval),
        ];
        let got = tech_epochs(&epoch, TechTier::Bronze, &steps, 200).unwrap();
        let spans = [
            (TechTier::Modern, 0.0, 10.0 * k),
            (TechTier::Industrial, 10.0 * k, 30.0 * k),
            (TechTier::Modern, 30.0 * k, 100.0 * k),
        ];
        assert_eq!(got.len(), spans.len(), "{got:?}");
        for (e, (tier, t0, t1)) in got.iter().zip(spans) {
            assert!(
                (e.t0 - t0).abs() < 1e-9 && (e.t1 - t1).abs() < 1e-9,
                "{e:?}"
            );
            assert_eq!(*e, tech_epoch(tier, e.t0, e.t1));
        }
        we_hazards::cataclysm::validate_tech(&got).unwrap();
        // Only Modern carries technogenic hazards.
        for e in [&got[0], &got[2]] {
            assert!(e.warheads > 0 && e.reactors > 0 && e.telescopes, "{e:?}");
        }
        let quiet = &got[1];
        assert!(quiet.warheads == 0 && quiet.reactors == 0 && quiet.stations == 0);
        assert_eq!(quiet.biolab, 0.0);
        // A step exactly at the start year also sets the starting tier.
        let at_start = tech_epochs(&epoch, TechTier::Bronze, &[(100, TechTier::Modern)], 200);
        let at_start = at_start.unwrap();
        assert_eq!(at_start.len(), 1, "{at_start:?}");
        let e = &at_start[0];
        assert_eq!(*e, tech_epoch(TechTier::Modern, 0.0, e.t1));
        assert!((e.t1 - 100.0 * k).abs() < 1e-9, "{e:?}");
        // No steps: one epoch over the whole span; an empty span: none.
        assert_eq!(
            tech_epochs(&epoch, TechTier::Modern, &[], 200)
                .unwrap()
                .len(),
            1
        );
        assert!(tech_epochs(&epoch, TechTier::Modern, &[], 100)
            .unwrap()
            .is_empty());
        // Steps out of order are an error, not a silent reorder.
        let unordered = [(130, TechTier::Modern), (110, TechTier::Industrial)];
        assert!(tech_epochs(&epoch, TechTier::Bronze, &unordered, 200).is_err());
    }

    #[test]
    fn first_year_is_1400_years_into_a_block_at_or_after_the_snapshot() {
        // w1 3.2: base = floor(snapshot / 2000) * 2000 + 1400, one block later if before the snapshot.
        assert_eq!(first_year(0.0, 2000, 1400), 1400.0);
        assert_eq!(first_year(1400.0, 2000, 1400), 1400.0);
        assert_eq!(first_year(1500.0, 2000, 1400), 3400.0);
        assert_eq!(first_year(4.5e9, 2000, 1400), 4.5e9 + 1400.0);
        assert_eq!(first_year(4_500_001_999.0, 2000, 1400), 4_500_003_400.0);
        assert_eq!(first_year(-100.0, 2000, 1400), 1400.0);
    }

    /// goldens:G6: the owner of a settlement in a year is a country of that year, also when the country
    /// that held it at the start of the world has died by then. Seed 7: a country dies in its map history
    /// (that of seed 1 keeps the same five countries, so it has no case to test).
    #[test]
    fn a_settlement_follows_its_owner_when_its_country_dies() {
        let cfg = EngineConfig { cosmos_subdiv: 2, ..EngineConfig::default() };
        let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        let d = derive(WorldSeed(7), &spec, &cfg).unwrap();
        let (map, home) = (d.map.clone().unwrap(), d.home.clone().unwrap().city_id);
        let polity = MapPolity::new(d.society.clone().unwrap(), d.model.clone().unwrap(), spec, cfg.tech.clone(), d.year, d.map.as_deref());
        let y0 = d.year.floor() as i64;
        let at_start = polity.site_polity(home, y0);
        assert_eq!(at_start, Ok(map.settlement(home).unwrap().country_id));
        assert!(matches!(at_start, Ok(Some(_))));
        assert_eq!(polity.site_polity(home, y0 - 1), Err(PolityUnavailable::BeforeHome), "nothing is known before the home year");
        assert_eq!(polity.site_people(home, y0), Ok(Some(map.settlement(home).unwrap().population)));
        assert_eq!(polity.site_people(home, y0 - 1), Err(PolityUnavailable::BeforeHome));

        let fallen = (1..=20).find_map(|k| {
            let year = y0 + 25 * k;
            let now = polity.counts_at(year).unwrap();
            let lives = |id: PolityId| now.countries.iter().any(|c| c.country_id == id);
            for (site, owner) in &now.owners {
                assert!(lives(*owner), "{site:?} belongs to the dead {owner:?} in {year}");
                assert_eq!(polity.site_polity(*site, year), Ok(Some(*owner)));
            }
            let lost = |s: &&we_contracts::world::Settlement| s.country_id.is_some_and(|id| !lives(id)) && now.owners.contains_key(&s.settlement_id);
            map.settlements.iter().find(lost).map(|s| (s.settlement_id, s.country_id, year))
        });
        let (site, old, year) = fallen.expect("a country dies within 500 years (seed 7)");
        assert_ne!(polity.site_polity(site, year), Ok(old));
        assert_eq!(polity.facts(old.unwrap(), year), Err(PolityUnavailable::NotOnMap), "a dead country has no facts");
    }

    /// society-port-planet#2, #16, far-skip-rollup#15: a fault of the society reaches the log, from the map
    /// history and from the polity simulator.
    #[test]
    fn a_fault_of_the_society_is_named_by_the_polity_gap() {
        let (seed, cfg) = (WorldSeed(1), small_cfg());
        let d = derive(seed, &GenesisSpec::default(), &cfg).unwrap();
        let (map, home) = (d.map.clone().unwrap(), d.home.as_ref().unwrap().city_id);
        // The society has no such species, so it refuses every question.
        let spec = GenesisSpec { species: Some(SpeciesId(99)), ..GenesisSpec::default() };
        let country = map.settlement(home).unwrap().country_id.unwrap();
        let why = PolityUnavailable::Society(SocietyFault::SpeciesMissing);
        let year = d.year.floor() as i64;
        // With the genesis map at hand the owner is known and the simulator fails; without it, the history.
        for first in [Some(&*map), None] {
            let polity = MapPolity::new(d.society.clone().unwrap(), d.model.clone().unwrap(), spec.clone(), cfg.tech.clone(), d.year, first);
            assert_eq!(polity.facts(country, year), Err(why.clone()));
            assert_eq!(polity.site_guard(home, year), Err(why.clone()));
            let mut or = WorldOracles::bare();
            or.polity = Some(Arc::new(polity));
            let mut st = WorldState::new(seed, d.start());
            let mut site = SiteState::new(home, 0.0, 0.0, d.start());
            site.polity = Some(country);
            st.add_site(site);
            let day = st.sites.get(home).unwrap().clock(st.epoch).local(d.start()).day;
            let codes: Vec<String> = we_sim::polity::refresh(&mut st, &or, home, day, d.start())
                .into_iter()
                .map(|e| match e {
                    SimEvent::Gap { code } => code,
                    e => panic!("not a gap: {e:?}"),
                })
                .collect();
            let mut want = vec![format!("sim.polity.unavailable:{country:?} from {year}: {}", SocietyFault::SpeciesMissing)];
            if first.is_none() {
                want.insert(0, format!("sim.polity.owner_unavailable:{home:?}: {}", SocietyFault::SpeciesMissing));
            }
            assert_eq!(codes, want);
        }
    }

    /// goldens:G6: the facts of a year read from the counts are those of the full, named map of that year,
    /// made by a society engine of its own.
    #[test]
    fn facts_of_later_years_are_those_of_the_full_map() {
        let cfg = EngineConfig { cosmos_subdiv: 2, ..EngineConfig::default() };
        let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        let d = derive(WorldSeed(1), &spec, &cfg).unwrap();
        let model = d.model.clone().unwrap();
        let polity = MapPolity::new(d.society.clone().unwrap(), model.clone(), spec.clone(), cfg.tech.clone(), d.year, d.map.as_deref());
        let mapping = Arc::new(SocietyEngine::new(cfg.tech.clone(), d.names.clone()));
        let reference = MapPolity::new(mapping.clone(), model.clone(), spec.clone(), cfg.tech.clone(), d.year, None);
        let bio = model.biosphere.as_ref().unwrap();
        for later in [1, 2, 10, 50] {
            let year = d.year.floor() as i64 + later;
            let (map, _) = mapping
                .try_genesis_map(&*model.surface, &model.conditions, bio, &spec, CosmicYear(d.year), CosmicYear(year as f64))
                .unwrap();
            let counts = GenesisCounts::of(&map);
            assert_eq!(counts.countries.len(), map.countries.len());
            let mut known = 0;
            for c in &map.countries {
                let got = polity.facts(c.country_id, year);
                assert_eq!(got, reference.facts_from_sim(&counts, c.country_id, year), "{:?} +{later}", c.country_id);
                if let Ok(f) = got {
                    assert_eq!((f.polity, f.population), (c.country_id, c.population), "+{later}");
                    known += 1;
                }
            }
            assert!(known > 0, "+{later}");
            for s in &map.settlements {
                assert_eq!(polity.site_polity(s.settlement_id, year), Ok(s.country_id), "{:?} +{later}", s.settlement_id);
                assert_eq!(polity.site_people(s.settlement_id, year), Ok(Some(s.population)), "{:?} +{later}", s.settlement_id);
            }
        }
    }

    #[test]
    fn the_clock_starts_at_the_ceiling_minute_of_the_year() {
        let d = Derived {
            names: world_names(),
            model: None,
            society: None,
            map: None,
            home: None,
            year: 1.5,
            attempts: 0,
            prov_lang: Vec::new(),
            home_reasons: Vec::new(),
            harsh_home: false,
            species: None,
            head_sex: None,
        };
        assert_eq!(d.start().minute().0, 788_400);
        let d = Derived {
            year: 0.000_001,
            ..d
        };
        assert_eq!(d.start().minute().0, 1);
    }

    #[test]
    fn relation_keys_map_onto_the_world_relations() {
        assert_eq!(relation_of("mother"), Relation::Mother);
        assert_eq!(relation_of("neighbour"), Relation::Neighbor);
        assert_eq!(relation_of("colleague"), Relation::Colleague);
        assert_eq!(relation_of("anything_else"), Relation::Acquaintance);
    }

    /// Generation 0 at the zero instant after `base` persons.
    fn genesis_epoch(base: u32) -> RosterEpoch {
        RosterEpoch { generation: 0, at: Instant::ZERO, base }
    }

    #[test]
    fn roster_positions_and_windows() {
        let village = JobPlace { tier: 0, rank: 0, in_town: false, reasons: Vec::new() };
        let r = Roster::plan(WorldSeed(3), BARE_SITE, None, &village, genesis_epoch(1), 2000).unwrap();
        assert_eq!(r.position("genesis.hh.0.head"), 1);
        assert_eq!(r.position("genesis.hh.41.child.2"), 42);
        assert_eq!(r.position("genesis.head"), 0);
        assert_eq!(r.position("genesis.kin.7"), 0);
        assert_eq!(r.position("genesis.hh.x.head"), 0);
        assert_eq!(r.position("gen.1.hh.0.head"), 0, "a later generation");
        assert_eq!(r.persons(), 1999);
        let n = r.households.len();
        let w = RESIDENT_WINDOW as usize;
        assert_eq!(r.near(&BTreeSet::from([0])), (0..w).collect::<Vec<_>>());
        assert_eq!(r.near(&BTreeSet::from([100])), (100 - w - 1..100 + w).collect::<Vec<_>>());
        assert_eq!(r.near(&BTreeSet::from([n as u32])), (n - w - 1..n).collect::<Vec<_>>());
        assert!(r.near(&BTreeSet::new()).is_empty());
        // Only the last household is cut to fit, and each household draws the same people as
        // its plan says.
        for (i, h) in r.households.iter().enumerate() {
            assert_eq!(r.members(i).unwrap().len() as u32, h.size);
            assert!(h.size >= 1);
        }
    }

    /// goldens:G6: generation 0 keeps the natural keys and the draws the residents of genesis always had
    /// (stream: seed, domain, household number).
    #[test]
    fn generation_zero_are_the_residents_of_genesis() {
        let seed = WorldSeed(3);
        let village = JobPlace { tier: 0, rank: 0, in_town: false, reasons: Vec::new() };
        let r = Roster::plan(seed, BARE_SITE, None, &village, genesis_epoch(1), 300).unwrap();
        for i in 0..r.households.len() {
            let people = r.members(i).unwrap();
            let key = format!("genesis.hh.{i}.");
            assert!(people.iter().all(|p| p.natural.starts_with(&key)), "{people:?}");
            assert_eq!(people[0].natural, format!("{key}head"));
            let s = we_core::rng::Stream::root(seed).domain(DOMAIN_GENESIS).sub(i as u32);
            assert_eq!(people[0].age, Some(head_age(s.unit("age"))), "household {i}");
        }
    }

    /// goldens:G6: after a millennium everybody of genesis is dead; the next generation fills the
    /// settlement to the asked number with other people of the same age rules, and the one after it
    /// fills the places of those who have died since.
    #[test]
    fn later_generations_fill_the_settlement_again() {
        let cfg = EngineConfig::bare();
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 200;
        let seed = WorldSeed(8);
        let d = derive(seed, &spec, &cfg).unwrap();
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let (mut st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        let first = roster(seed, &spec, &cfg, &d, first_epoch(&d, &st)).unwrap();
        let pass = |st: &mut WorldState, years: i64| {
            st.now = st.now.saturating_add(Span::minutes(years * we_core::time::MINUTES_PER_YEAR));
            let now = st.now;
            we_sim::life::settle_deaths(st, now);
            now
        };

        let far = pass(&mut st, 1000);
        assert!(st.residents(BARE_SITE).is_empty());
        let epoch = next_epoch(first.epoch, &st, BARE_SITE, far);
        assert_eq!(epoch, RosterEpoch { generation: 1, at: far, base: 0 });
        let second = roster(seed, &spec, &cfg, &d, epoch).unwrap();
        assert_eq!(second.persons(), 200);
        let mut late = st.clone();
        materialise_all(&mut st, &or, &second);
        let living = st.residents(BARE_SITE);
        assert_eq!(living.len(), 200);
        let of_genesis: BTreeSet<PersonId> = (0..first.households.len())
            .flat_map(|i| first.members(i).unwrap())
            .map(|p| we_sim::det::person_id(seed, &p.natural))
            .collect();
        for pid in &living {
            let core = &st.people.get(*pid).unwrap().core;
            assert!(!of_genesis.contains(pid) && core.natural.starts_with("gen.1.hh."), "{}", core.natural);
            assert!(second.position(&core.natural) > 0);
            assert_eq!(first.position(&core.natural), 0, "{}", core.natural);
            let age = core.age_years(far);
            let (lo, hi) = match core.relation {
                Some(Relation::Head) => (HEAD_AGE_MIN, HEAD_AGE_MAX),
                Some(Relation::Son | Relation::Daughter) => (0.0, CHILD_LEAVES),
                _ => (MOTHER_FIRST, HH_MAX_AGE),
            };
            assert!(age > lo - 0.01 && age < hi + 0.01, "{}: {age}", core.natural);
        }
        assert_eq!(second.position("genesis.hh.0.head"), 0, "a resident of the generation before");
        // Not the people of genesis under other keys: the draws are others too.
        for i in 0..first.households.len().min(second.households.len()) {
            assert_ne!(first.members(i).unwrap()[0].age, second.members(i).unwrap()[0].age, "household {i}");
        }

        // Thirty years on: who is first observed only now was born and dies as if observed at once.
        let later = pass(&mut st, 30);
        let mut seen = 0;
        for i in 0..10 {
            for pid in materialise_household(&mut late, &or, &second, i, later, &mut Vec::new()).unwrap() {
                let (x, y) = (&st.people.get(pid).unwrap().core, &late.people.get(pid).unwrap().core);
                assert_eq!((x.born, x.dies, x.alive), (y.born, y.dies, true), "{}", x.natural);
                seen += 1;
            }
        }
        assert!(seen > 0);

        // The survivors stay; the generation after them takes the free places only.
        let left = st.residents(BARE_SITE).len() as u32;
        assert!(left > 0 && left < 200, "{left}");
        let epoch = next_epoch(second.epoch, &st, BARE_SITE, later);
        assert_eq!(epoch, RosterEpoch { generation: 2, at: later, base: left });
        let third = roster(seed, &spec, &cfg, &d, epoch).unwrap();
        assert_eq!(third.persons() + left, 200);
        assert_eq!(third.position("gen.2.hh.4.partner"), 5);
        for other in ["gen.1.hh.4.partner", "gen.21.hh.4.partner", "genesis.hh.4.partner"] {
            assert_eq!(third.position(other), 0, "{other}");
        }
        materialise_all(&mut st, &or, &third);
        assert_eq!(st.residents(BARE_SITE).len(), 200);
        // Nobody is missing: the next generation would be empty.
        let full = roster(seed, &spec, &cfg, &d, next_epoch(third.epoch, &st, BARE_SITE, later)).unwrap();
        assert!(full.households.is_empty());
    }

    #[test]
    fn a_resident_first_observed_late_keeps_its_genesis_birth_and_span() {
        let cfg = EngineConfig::bare();
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 2000;
        let seed = WorldSeed(8);
        let d = derive(seed, &spec, &cfg).unwrap();
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        let start = d.start();
        let epoch = first_epoch(&d, &st);
        // A bare genesis household is the head alone; the residents near it do not count.
        assert_eq!(epoch, RosterEpoch { generation: 0, at: start, base: 1 });
        let r = roster(seed, &spec, &cfg, &d, epoch).unwrap();
        let i = RESIDENT_WINDOW as usize;
        let mut early = st.clone();
        let mut ev = Vec::new();
        let a = materialise_household(&mut early, &or, &r, i, start, &mut ev).unwrap();
        assert_eq!(a.len() as u32, r.households[i].size);
        // Idempotent.
        assert!(materialise_household(&mut early, &or, &r, i, start, &mut ev).unwrap().is_empty());
        let later = start.saturating_add(Span::minutes(5 * we_core::time::MINUTES_PER_YEAR));
        let mut late = st.clone();
        let b = materialise_household(&mut late, &or, &r, i, later, &mut ev).unwrap();
        for pid in &b {
            let (x, y) = (early.people.get(*pid).unwrap(), late.people.get(*pid).unwrap());
            assert_eq!((x.core.born, x.core.dies), (y.core.born, y.core.dies), "{pid:?}");
            assert_eq!(y.ext.trail.first().map(|t| t.1), Some(y.core.born));
            assert!((y.core.age_years(later) - x.core.age_years(start) - 5.0).abs() < 0.01);
        }
        // Residents whose span ended unobserved are not created; the others are.
        let far = start.saturating_add(Span::minutes(60 * we_core::time::MINUTES_PER_YEAR));
        let mut old = st.clone();
        let mut seen_dead = 0;
        for j in RESIDENT_WINDOW as usize..r.households.len().min(RESIDENT_WINDOW as usize + 40) {
            let mut probe = st.clone();
            let all = materialise_household(&mut probe, &or, &r, j, start, &mut ev).unwrap();
            let got = materialise_household(&mut old, &or, &r, j, far, &mut ev).unwrap();
            for pid in &all {
                let dies = probe.people.get(*pid).unwrap().core.dies;
                assert_eq!(got.contains(pid), dies > far, "{pid:?}");
                if dies <= far {
                    seen_dead += 1;
                }
            }
        }
        assert!(seen_dead > 0);
    }

    /// A names service that can name hardly anybody: one syllable of at most two phonemes in one
    /// attempt.
    fn tight_names() -> Arc<NameService> {
        let tight = we_names::NamesSettings { max_syllables: 1, max_phonemes: 2, attempts: 1, ..Default::default() };
        Arc::new(NameService::new(tight).unwrap())
    }

    /// A genesis person the names service cannot name is reported, not left unnamed in silence.
    #[test]
    fn an_unnameable_genesis_person_is_a_gap() {
        let cfg = EngineConfig::bare();
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 7;
        let seed = WorldSeed(5);
        let mut d = derive(seed, &spec, &cfg).unwrap();
        d.names = tight_names();
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let (st, events, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        let mut unnamed = 0;
        for (pid, p) in st.people.iter() {
            let code = format!("{}:{pid:?}:", we_sim::vital::NAME_GAP);
            let gap = events.iter().any(|e| matches!(e, SimEvent::Gap { code: c } if c.starts_with(&code)));
            assert_eq!(p.core.name.is_none(), gap, "{pid:?}: {:?}", p.core.name);
            unnamed += usize::from(gap);
        }
        assert!(unnamed > 0, "the settings are too tight for names");
    }

    /// The same holds for residents materialised after genesis: the gap goes through
    /// [`settle_new`] and the engine into the event record.
    #[test]
    fn an_unnameable_resident_materialised_later_is_a_logged_gap() {
        use we_core::event::GapReported;
        use we_core::id::EventSeq;
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 2000;
        let store = we_core::record::MemStore::new();
        let mut e = crate::engine::Engine::genesis(WorldSeed(92), &spec, EngineConfig::bare(), store).unwrap();
        let before: BTreeSet<PersonId> = e.st.people.keys().collect();
        let head = e.head();
        e.or.names = tight_names();
        // Controlling the last materialised household brings in the households after it.
        let who = we_sim::det::person_id(e.st.seed, &format!("genesis.hh.{}.head", RESIDENT_WINDOW - 1));
        e.attach(who, crate::control::ControlMode::External).unwrap();
        e.commit(false, false).unwrap();
        // The record keeps a gap as `core.gap`, with the code and its subject apart
        // (`we_sim::events::to_event`), not as a `sim.event` row.
        let mut gaps = Vec::new();
        for (_, ev) in e.god().events(EventSeq(head.0 + 1), e.head()).unwrap() {
            if let Some(g) = ev.decode::<GapReported>().unwrap() {
                if g.code == we_sim::vital::NAME_GAP {
                    gaps.push(g.subject.expect("a name gap says who has no name"));
                }
            }
        }
        let mut unnamed = 0;
        for (pid, p) in e.st.people.iter().filter(|(id, _)| !before.contains(id)) {
            let subject = format!("{pid:?}:");
            let n = gaps.iter().filter(|s| s.starts_with(&subject)).count();
            assert_eq!(n, usize::from(p.core.name.is_none()), "{pid:?}: {:?} {gaps:?}", p.core.name);
            unnamed += n;
        }
        assert!(unnamed > 0, "somebody new cannot be named");
    }

    #[test]
    fn a_bare_world_derives_nothing_and_populates_one_site() {
        let cfg = EngineConfig::bare();
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 7;
        let seed = WorldSeed(5);
        let d = derive(seed, &spec, &cfg).unwrap();
        assert!(d.model.is_none() && d.home.is_none());
        let (or, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        assert!(gaps.is_empty() && or.weather.is_some() && or.model.is_none());
        assert!(Arc::ptr_eq(&or.names, &d.names), "one names service per world");
        let (st, _events, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        assert_eq!((st.people.len(), st.sites.len(), info.persons), (7, 1, 7));
        assert_eq!(info.home_site, BARE_SITE);
        let head = info.head.unwrap();
        // Everybody but the heads of households belongs to a household of the same site, and
        // everybody has a sex and a name.
        assert!(st.people.contains(head));
        assert!(st.people.iter().all(|(_, p)| match p.core.head {
            Some(h) => st.people.get(h).is_some_and(|x| x.core.site == p.core.site),
            None => p.core.relation == Some(Relation::Head),
        }));
        assert!(st
            .people
            .iter()
            .all(|(_, p)| p.core.sex.is_some() && p.core.name.is_some()));
        // Same inputs, same state.
        let (st2, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        assert_eq!(st.fingerprint().unwrap(), st2.fingerprint().unwrap());
        // A bad config stops genesis before anything is built.
        let bad = EngineConfig {
            block_years: 0,
            ..EngineConfig::bare()
        };
        assert!(matches!(
            derive(seed, &spec, &bad),
            Err(GenesisError::Config(_))
        ));
        spec.persons = 0;
        assert!(matches!(
            derive(seed, &spec, &cfg),
            Err(GenesisError::Spec(_))
        ));
    }

    /// The rows of s08 3.21 for a home with this city, address and occupation, as we-perception
    /// seeds them.
    fn seeding_rows(who: ActorId, city: &str, address: &str, occupation: &str, at: Instant) -> Vec<we_contracts::world::MemoryRow> {
        use we_contracts::genesis::TechTier;
        use we_contracts::keys::{BiomeKey, CurrencyKey, PropKey};
        use we_contracts::world::{PlanetRef, ScenePoint, TierKey};
        use we_core::id::{CellId, PlanetId, ProvinceId};
        use we_core::units::Money;
        let home = HomeSetup {
            city_id: BARE_SITE,
            city_kind: TierKey::new("town").unwrap(),
            housing: PropKey::new("house").unwrap(),
            occupation: PropKey::new(occupation).unwrap(),
            workplace: PropKey::new("mill").unwrap(),
            address: address.to_string(),
            currency: CurrencyKey::new("crown").unwrap(),
            monthly_income: Money(1200),
            monthly_rent: Money(300),
            savings: Money(50),
            people: Vec::new(),
            belongings: Vec::new(),
            point: ScenePoint {
                planet: PlanetRef {
                    seed: WorldSeed(1),
                    path: [0, 0, 0, 0, 1],
                    planet_id: PlanetId(9),
                },
                year: CosmicYear(0.0),
                lat: BARE_LAT,
                lon: BARE_LON,
                cell: CellId(1),
                biome: BiomeKey::new("forest").unwrap(),
                elev_m: 100.0,
                t_mean_c: 10.0,
                is_land: true,
                settlement_id: BARE_SITE,
                settlement_name: city.to_string(),
                province_id: ProvinceId(2),
                province_name: "Vale".into(),
                country_id: None,
                country_name: None,
                local_people: 900,
                tech: TechTier::DEFAULT,
            },
        };
        let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        we_perception::knowledge::seed::first_life_rows(&spec, &home, who, at)
    }

    /// The starting facts of a genesis person are rows of s08 3.21: same key, value, source,
    /// confidence and importance as the seeding table of we-perception.
    #[test]
    fn starting_facts_are_rows_of_the_seeding_table() {
        let cfg = EngineConfig::bare();
        let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        let seed = WorldSeed(5);
        let d = derive(seed, &spec, &cfg).unwrap();
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let (mut st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        let head = info.head.unwrap();
        // A bare site has no name and its head no given trade: give both, then seed anew.
        st.sites.get_mut(BARE_SITE).unwrap().name = Some("Oakford".into());
        let p = st.people.get_mut(head).unwrap();
        p.core.occupation = Some("miller".into());
        let address = p.ext.address.as_ref().expect("genesis houses the head").to_string();
        st.knowledge = we_perception::knowledge::Ledger::new(seed);
        let mut events = Vec::new();
        starting_knowledge(&mut st, &BTreeSet::from([head]), &mut events);
        assert!(events.is_empty(), "{events:?}");

        let who = ActorId::Person(head);
        let mem = st.knowledge.memory(who).unwrap();
        let table = seeding_rows(who, "Oakford", &address, "miller", st.now);
        let want = [
            ("home.address", address.as_str(), 0.95, 0.85),
            ("home.city", "Oakford", 0.95, 0.95),
            ("work.occupation", "miller", 0.95, 0.85),
        ];
        let keys: Vec<&str> = mem.records.keys().map(|k| k.as_str()).collect();
        assert_eq!(keys, want.map(|w| w.0));
        for (key, value, conf, imp) in want {
            let records = &mem.records[&FactId::new(key).unwrap()];
            assert_eq!(records.len(), 1, "{key}");
            let r = &records[0];
            assert_eq!(r.value, Value::text(value), "{key}");
            assert_eq!((r.conf, r.imp), (conf, imp), "{key}");
            let row = table.iter().find(|x| x.fact_id.as_str() == key).expect(key);
            assert_eq!(row.value.get(), &r.value.to_json(), "{key}");
            assert_eq!((row.source, row.confidence, row.importance), (r.source, r.conf, r.imp), "{key}");
        }
    }

    /// A name the generator refuses is a gap, and the person stays without one.
    #[test]
    fn a_genesis_name_the_generator_refuses_is_a_gap() {
        let cfg = EngineConfig::bare();
        let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        let seed = WorldSeed(5);
        let d = derive(seed, &spec, &cfg).unwrap();
        let (mut or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let (st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        let head = info.head.unwrap();
        // Whether the head gets a name in the base language `lang` of the site.
        let named = |or: &WorldOracles, lang: u32| {
            let mut st = st.clone();
            st.people.get_mut(head).unwrap().core.name = None;
            st.sites.get_mut(BARE_SITE).unwrap().name_lang = Some(lang);
            let mut events = Vec::new();
            name_people(&mut st, or, &BTreeSet::from([head]), &mut events);
            let some = st.people.get(head).unwrap().core.name.is_some();
            let code = format!("{}:{head:?}:", we_sim::vital::NAME_GAP);
            let gap = matches!(&events[..], [SimEvent::Gap { code: c }] if c.starts_with(&code));
            assert_eq!((some, events.is_empty()), (!gap, !gap), "{lang}: {events:?}");
            some
        };
        assert!((0..40).any(|lang| named(&or, lang)));
        or.names = tight_names();
        assert!(!(0..40).all(|lang| named(&or, lang)));
    }

    #[test]
    fn a_planet_path_outside_the_tree_is_a_spec_error() {
        use we_contracts::genesis::PlanetPreset;
        // A star has at most 12 planets, so index 12 names none. The path comes from the user's spec:
        // a wrong input, not a failure of the cosmos model.
        let spec = GenesisSpec { planet_preset: PlanetPreset::Path([0, 0, 0, 0, 12]), ..GenesisSpec::default() };
        assert!(spec.check().is_ok(), "only the cosmos knows the fan-out");
        match derive(WorldSeed(1), &spec, &small_cfg()) {
            Err(GenesisError::Spec(e)) => assert!(e.contains("component 4 = 12"), "{e}"),
            Err(e) => panic!("not a spec error: {e}"),
            Ok(d) => panic!("a world on {:?}", d.model.map(|m| m.refs.clone())),
        }
        // So are a negative index and a species the planet does not have.
        assert!(matches!(cosmos_error(CosmosError::NegativeComponent { index: 0, value: -1 }), GenesisError::Spec(_)));
        assert!(matches!(cosmos_error(CosmosError::MissingSpecies(SpeciesId(5))), GenesisError::Spec(_)));
        // A failure of the model itself is not blamed on the spec.
        assert!(matches!(cosmos_error(CosmosError::NoSky("no orbit".into())), GenesisError::Cosmos(_)));
        assert!(matches!(cosmos_error(CosmosError::FounderUnfit), GenesisError::Cosmos(_)));
    }

    /// A full world on a coarse planet.
    fn small_cfg() -> EngineConfig {
        EngineConfig { cosmos_subdiv: 2, ..EngineConfig::default() }
    }

    /// The same with a chronicle that has the space branch.
    fn space_cfg() -> EngineConfig {
        use we_contracts::genesis::{ChronicleConfig, TechConfig};
        let tech = TechConfig::Chronicle(ChronicleConfig { space: true, ..ChronicleConfig::default() });
        EngineConfig { tech, ..small_cfg() }
    }

    /// The life service and the genesis planet of a seed, built as `derive` does, with the biosphere
    /// of the snapshot year (`first_home` replaces it for each candidate year).
    fn planet_of(seed: WorldSeed, spec: &GenesisSpec, cfg: &EngineConfig) -> Result<(LifeService, PlanetModel), CosmosError> {
        let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: cfg.cosmos_subdiv, ..CosmosConfig::default() }).unwrap();
        let life = LifeService::new(LifeConfig { human_share: cfg.human_share }, None).unwrap();
        let planet = cosmos.try_genesis_world(seed, spec)?;
        let mut model = assemble(&cosmos, &planet)?;
        let year = model.window.snapshot;
        model.with_life(&life, spec, year)?;
        Ok((life, model))
    }

    /// A target provider whose star map cannot be read; counts how often it is asked.
    #[derive(Debug)]
    struct BrokenSky(Arc<std::sync::atomic::AtomicU32>);

    impl TargetProvider for BrokenSky {
        fn targets(&self, _: &CivWorld) -> Result<Vec<we_society::civ::chronicle::SpaceTarget>, we_society::civ::space::TargetError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(we_society::civ::space::TargetError("the star map is torn".into()))
        }
        fn minds(&self, _: &CivWorld, _: &we_society::civ::chronicle::SpaceTarget, _: f64) -> bool {
            false
        }
    }

    #[test]
    fn a_broken_star_map_ends_genesis_at_the_first_year() {
        let cfg = space_cfg();
        assert!(cfg.first_tries > 1);
        let spec = GenesisSpec::default();
        let (life, model) = planet_of(WorldSeed(1), &spec, &cfg).unwrap();
        let asked = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let society = SocietyEngine::new(cfg.tech.clone(), world_names()).with_targets(Arc::new(BrokenSky(asked.clone())));
        match first_home(model, &life, society, &spec, &cfg) {
            Err(GenesisError::Cosmos(e)) => assert_eq!(e, "space targets: the star map is torn"),
            Err(e) => panic!("not a cosmos error: {e}"),
            Ok(_) => panic!("a home under a broken star map"),
        }
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 1, "another year was tried");
    }

    #[test]
    fn conditions_the_life_model_refuses_end_genesis_with_its_error() {
        let cfg = small_cfg();
        assert!(cfg.first_tries > 1);
        let spec = GenesisSpec::default();
        let (life, mut model) = planet_of(WorldSeed(1), &spec, &cfg).unwrap();
        model.conditions.star_age_gyr = f64::NAN;
        // The conditions are the same in every year: neither a year without a biosphere nor a home
        // under the biosphere the model already has.
        match first_home(model, &life, SocietyEngine::new(cfg.tech.clone(), world_names()), &spec, &cfg) {
            Err(GenesisError::Cosmos(e)) => assert!(e.contains("star_age_gyr"), "{e}"),
            Err(e) => panic!("not a cosmos error: {e}"),
            Ok(_) => panic!("a home on a planet the life model refuses"),
        }
    }

    /// The epochs come from `WorldConfig.tech`, not from the tech the society engine was built with.
    #[test]
    fn the_cataclysm_tech_epochs_follow_the_tech_of_the_configuration() {
        use we_contracts::genesis::TechTier;
        let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), small_cfg());
        let mut d = derive(seed, &spec, &cfg).unwrap();
        // The species of the home, named, so that no other tech can move the lead to another one.
        let spec = GenesisSpec { species: d.species, ..spec };
        let from = d.year.floor() as i64;
        let step = from + TECH_HORIZON_YEARS / 4;
        // The engine's own tech has another step at another year.
        let own = TechConfig::Schedule { initial: spec.tech, changes: vec![(step + 100, TechTier::Industrial)] };
        d.society = Some(Arc::new(SocietyEngine::new(own, d.names.clone())));
        let epochs_under = |tech: TechConfig| {
            let cfg = EngineConfig { tech, ..cfg.clone() };
            let (or, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
            let gaps: Vec<String> = gaps.into_iter().filter(|g| g.starts_with("world.cataclysm.tech")).collect();
            (or.cataclysm.expect("a cataclysm schedule").state().tech, gaps)
        };
        let (got, gaps) = epochs_under(TechConfig::Schedule { initial: spec.tech, changes: vec![(step, TechTier::Modern)] });
        assert!(gaps.is_empty(), "{gaps:?}");
        let want = tech_epochs(&Epoch::new(d.start()), spec.tech, &[(step, TechTier::Modern)], from + TECH_HORIZON_YEARS).unwrap();
        assert_eq!(got, want);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[0].warheads == 0 && got[1].warheads > 0, "{got:?}");
        // A tech that contradicts the genesis tier is a gap, not the timeline of the engine's own tech.
        let (got, gaps) = epochs_under(TechConfig::Schedule { initial: TechTier::Modern, changes: Vec::new() });
        let fault = SocietyFault::TechMismatch { want: spec.tech, have: TechTier::Modern };
        assert_eq!(gaps, vec![format!("world.cataclysm.tech:{fault}")]);
        assert!(got.is_empty(), "{got:?}");
    }

    /// truth:T3: the kin of the genesis household have the occupation of their home record, and a
    /// known person without one gets none.
    #[test]
    fn known_people_bring_their_occupation_into_the_world() {
        use we_contracts::keys::PropKey;
        use we_contracts::world::{KnownPerson, RelationKey};
        let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), small_cfg());
        let mut d = derive(seed, &spec, &cfg).unwrap();
        let home = d.home.as_mut().unwrap();
        let settlement_id = home.city_id;
        let brother = |id: u64, occupation: Option<&str>| KnownPerson {
            person_id: PersonId(id),
            name: format!("Brother {id}"),
            relation: RelationKey::new("brother").unwrap(),
            settlement_id,
            city: "home".into(),
            sex: Some(Sex::Male),
            occupation: occupation.map(|o| PropKey::new(o).unwrap()),
        };
        home.people = vec![brother(11, Some("weaver")), brother(12, None)];
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        let occupation = |id: u64| {
            let pid = we_sim::det::person_id(seed, &format!("genesis.kin.{id}"));
            st.people.get(pid).expect("a known person is in the world").core.occupation.as_deref()
        };
        assert_eq!((occupation(11), occupation(12)), (Some("weaver"), None));
    }

    /// society-port-planet#0: the settlements around the home pay in the money of their country. Those of the
    /// home country have the home's reference income, and so does the wage of a relative who lives there.
    #[test]
    fn settlements_pay_on_the_scale_of_their_country() {
        let (seed, cfg) = (WorldSeed(1), small_cfg());
        let mut d = derive(seed, &GenesisSpec::default(), &cfg).unwrap();
        let map = d.map.clone().unwrap();
        let home = d.home.as_mut().unwrap();
        let country = map.settlement(home.city_id).unwrap().country_id;
        let away = map.settlements.iter().find(|s| s.settlement_id != home.city_id && s.country_id == country).expect("a second settlement of the home country");
        // Far from the default of a site (3000).
        home.monthly_income = Money(250_000);
        let friend = home.people.iter_mut().find(|k| k.relation.as_str() == "friend").expect("every home has a friend");
        friend.settlement_id = away.settlement_id;
        let natural = format!("genesis.kin.{}", friend.person_id.0);
        let trade = friend.occupation.clone().expect("the friend works");

        // Every settlement of the map is active.
        let spec = GenesisSpec { active_settlements: map.settlements.len() as u32, ..GenesisSpec::default() };
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        let model = d.model.as_ref().unwrap();
        let money_seed = polity_seed(&model.conditions, model.biosphere.as_ref().unwrap());
        let money = |c: Option<PolityId>| CountryMoney::of(money_seed, c.map_or(0, |c| c.0));
        let mut abroad = 0;
        for (id, s) in st.sites.iter() {
            if s.polity == country {
                assert_eq!(s.ref_income, Money(250_000), "{id:?}");
            } else {
                abroad += 1;
                let (own, here) = (money(s.polity), money(country));
                let want = 250_000.0 * own.base / here.base;
                assert!((s.ref_income.0 as f64 - want).abs() <= own.step(), "{id:?}: {:?} for {want}", s.ref_income);
            }
        }
        assert!(abroad > 0, "a country beside the home's");
        let (_, p) = st.people.iter().find(|(_, p)| p.core.natural == natural).unwrap();
        assert_eq!(p.core.site, away.settlement_id);
        let wage = p.econ.job.as_ref().expect("a job").wage.0 as f64;
        let usual = 250.0 * f64::from(we_mind::mind::occupations::occupation(trade.as_str()).expect("a row").income_permille);
        assert!((0.5..1.5).contains(&(wage / usual)), "{wage} for about {usual}");
    }

    /// society-port-planet#50, #51, #53: a colleague and a boss with trades of their own work in the head's
    /// building, and it stands as long as somebody works there, also when the head is dead.
    #[test]
    fn the_colleague_and_the_boss_work_in_the_heads_building() {
        use crate::places::{place_id, site_graph, work_key};
        use we_contracts::keys::PropKey;
        let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), small_cfg());
        let mut d = derive(seed, &spec, &cfg).unwrap();
        let home = d.home.as_mut().unwrap();
        let site = home.city_id;
        // Three trades of the workplace kind "workshop".
        (home.occupation, home.workplace) = (PropKey::new("potter").unwrap(), PropKey::new("workshop").unwrap());
        let mut naturals = Vec::new();
        for (rel, trade) in [("colleague", "carpenter"), ("boss", "tailor")] {
            let k = home.people.iter_mut().find(|k| k.relation.as_str() == rel).unwrap();
            k.occupation = Some(PropKey::new(trade).unwrap());
            naturals.push(format!("genesis.kin.{}", k.person_id.0));
        }
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let (mut st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        let head = info.head.unwrap();
        let work = place_id(seed, site, &work_key("potter"));
        let others: Vec<PersonId> = naturals.iter().map(|n| we_sim::det::person_id(seed, n)).collect();
        let g = site_graph(&st, site, false);
        for pid in others.iter().chain([&head]) {
            assert_eq!(g.work_of[pid], work, "{pid:?}");
        }
        for pid in &others {
            assert_eq!(st.people.get(*pid).unwrap().econ.job.as_ref().unwrap().place, Some(work));
        }
        // Everybody else in the settlement who is a potter is gone with the head.
        let potters: Vec<PersonId> = g.work_of.iter().filter(|(pid, at)| **at == work && !others.contains(*pid)).map(|(pid, _)| *pid).collect();
        assert!(potters.contains(&head));
        for pid in potters {
            st.people.get_mut(pid).unwrap().core.alive = false;
        }
        let g = site_graph(&st, site, false);
        assert_eq!(g.place(work).map(|p| p.key.as_str()), Some("work.potter"));
        assert!(others.iter().all(|pid| g.work_of[pid] == work), "{:?}", g.work_of);
    }

    /// What was asked of a target provider, and what it answered.
    type Asked = Arc<Mutex<Vec<(CivWorld, Vec<we_society::civ::chronicle::SpaceTarget>)>>>;

    /// Another provider, with a note of every question.
    #[derive(Debug)]
    struct Recorded(Arc<dyn TargetProvider>, Asked);

    impl TargetProvider for Recorded {
        fn targets(&self, w: &CivWorld) -> Result<Vec<we_society::civ::chronicle::SpaceTarget>, we_society::civ::space::TargetError> {
            let t = self.0.targets(w)?;
            lock(&self.1).push((w.clone(), t.clone()));
            Ok(t)
        }
        fn minds(&self, w: &CivWorld, t: &we_society::civ::chronicle::SpaceTarget, y: f64) -> bool {
            self.0.minds(w, t, y)
        }
    }

    #[test]
    fn genesis_asks_the_real_star_map_for_the_targets_of_the_home_world() {
        let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), space_cfg());
        let asked = Asked::default();
        let got = derive_with(seed, &spec, &cfg, |c| Arc::new(Recorded(star_map(c), asked.clone())));
        // The chronicle decides the tier of the year, so the default tier may have no home; nothing
        // else may fail.
        match got {
            Ok(_) | Err(GenesisError::NoSuitablePlace { .. }) => {}
            Err(e) => panic!("{e}"),
        }
        // The home world was asked for, and the answer is the star map of a service with the same
        // genesis planet.
        let cosmos = Arc::new(PlanetCosmosService::new(CosmosConfig { subdiv: cfg.cosmos_subdiv, ..CosmosConfig::default() }).unwrap());
        let home = cosmos.try_genesis_world(seed, &spec).unwrap();
        let asked = lock(&asked);
        let (w, t) = asked.first().expect("the provider is asked");
        assert_eq!((w.path, w.planet), (home.path, home.planet_id.0));
        assert!(!t.is_empty());
        assert_eq!(*t, CosmosTargets::new(cosmos).targets(w).unwrap());
    }

    #[test]
    fn a_planet_with_forced_conditions_is_a_gap() {
        use we_cosmos::chain::ChartFailure;
        let (seed, spec, cfg) = (WorldSeed(1), GenesisSpec::default(), small_cfg());
        let gaps_of = |forced: Option<ChartFailure>| {
            let (_, mut model) = planet_of(seed, &spec, &cfg).unwrap();
            model.forced = forced;
            // A bare derivation with that planet: no society, so nothing else speaks up.
            let mut d = derive(seed, &spec, &EngineConfig::bare()).unwrap();
            d.model = Some(Arc::new(model));
            let (_, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
            gaps.into_iter().filter(|g| g.starts_with("world.genesis.forced_planet")).collect::<Vec<_>>()
        };
        let met = ChartFailure { unsuited: 63, failed: 1, last_error: Some(CosmosError::NoSky("no orbit".into())), ..ChartFailure::default() };
        let gaps = gaps_of(Some(met));
        assert_eq!(gaps.len(), 1, "{gaps:?}");
        assert!(gaps[0].starts_with("world.genesis.forced_planet:63 unsuited") && gaps[0].contains("no orbit"), "{gaps:?}");
        assert!(gaps_of(None).is_empty());
    }

    #[test]
    fn a_year_with_the_wrong_tech_is_followed_by_the_next_year() {
        use we_contracts::genesis::{TechConfig, TechTier};
        let mut cfg = EngineConfig { first_tries: 2, ..small_cfg() };
        // The template can use fire, so the schedule alone decides the tier.
        let spec = GenesisSpec { species: Some(HUMAN_ID), ..GenesisSpec::default() };
        let (life, model) = planet_of(WorldSeed(1), &spec, &cfg).unwrap();
        // Bronze in the first candidate year, Neolithic in the second: the error names the second.
        let second = first_year(model.window.snapshot, cfg.block_years, cfg.first_block_year) as i64 + cfg.block_years;
        cfg.tech = TechConfig::Schedule { initial: TechTier::Bronze, changes: vec![(second, TechTier::Neolithic)] };
        let society = SocietyEngine::new(cfg.tech.clone(), world_names());
        let want = SocietyFault::TechMismatch { want: spec.tech, have: TechTier::Neolithic }.to_string();
        match first_home(model, &life, society, &spec, &cfg) {
            Err(GenesisError::NoSuitablePlace { tries, last }) => assert_eq!((tries, last), (2, want)),
            Err(e) => panic!("the search stopped early: {e}"),
            Ok(_) => panic!("a home at the wrong tech tier"),
        }
    }

    #[test]
    fn the_head_gets_a_sex_its_species_has() {
        use we_contracts::scales::SexSystem;
        let life = LifeService::new(LifeConfig { human_share: 0.0 }, None).unwrap();
        let human = we_cosmos::life::species::human_profile();
        let ask = |sex| GenesisSpec { sex, ..GenesisSpec::default() };
        for sex_system in [SexSystem::Unisex, SexSystem::Hermaphrodite, SexSystem::Swarm, SexSystem::Colony] {
            let p = SpeciesProfile { species_id: SpeciesId(77), is_human: false, sex_system, ..human.clone() };
            for s in 0..8 {
                // Never a Male drawn for a species with one kind of body, and never one on request.
                assert_eq!(genesis_sex(WorldSeed(s), &life, &p, &ask(None)).unwrap(), Some(Sex::Female));
                assert_eq!(genesis_sex(WorldSeed(s), &life, &p, &ask(Some(Sex::Female))).unwrap(), Some(Sex::Female));
                let got = genesis_sex(WorldSeed(s), &life, &p, &ask(Some(Sex::Male)));
                assert!(matches!(got, Err(GenesisError::Spec(_))), "{sex_system:?}: {got:?}");
            }
        }
        let p = SpeciesProfile { species_id: SpeciesId(77), is_human: false, sex_system: SexSystem::Two, ..human.clone() };
        assert_eq!(genesis_sex(WorldSeed(1), &life, &p, &ask(Some(Sex::Male))).unwrap(), Some(Sex::Male));
        assert_eq!(genesis_sex(WorldSeed(1), &life, &human, &ask(Some(Sex::Male))).unwrap(), Some(Sex::Male));
        assert_eq!(genesis_sex(WorldSeed(1), &life, &human, &ask(None)).unwrap(), None);
        // A generated profile that breaks its own contract is not blamed on the spec.
        let broken = SpeciesProfile { mass_kg: f64::NAN, ..p };
        match genesis_sex(WorldSeed(1), &life, &broken, &ask(None)) {
            Err(GenesisError::Cosmos(e)) => assert!(e.contains("mass_kg"), "{e}"),
            got => panic!("not a cosmos error: {got:?}"),
        }
    }

    #[test]
    fn a_gift_that_does_not_parse_is_a_config_error() {
        use we_contracts::genesis::{ChronicleConfig, GiftKey, TechConfig};
        let gifts = vec![GiftKey::new("fire").unwrap()];
        let cfg = EngineConfig { tech: TechConfig::Chronicle(ChronicleConfig { gifts, ..ChronicleConfig::default() }), ..small_cfg() };
        assert!(cfg.errors().is_empty(), "only the society knows the form of a gift: {:?}", cfg.errors());
        match derive(WorldSeed(1), &GenesisSpec::default(), &cfg) {
            Err(GenesisError::Config(e)) => assert!(e.contains("gift") && e.contains("fire"), "{e}"),
            Err(e) => panic!("not a config error: {e}"),
            Ok(_) => panic!("a world with a gift nobody can read"),
        }
    }

    #[test]
    fn a_species_no_candidate_year_has_is_a_spec_error() {
        let cfg = small_cfg();
        let spec = GenesisSpec { species: Some(SpeciesId(5)), ..GenesisSpec::default() };
        for seed in 1..=3 {
            match derive(WorldSeed(seed), &spec, &cfg) {
                Err(GenesisError::Spec(e)) => assert!(e.contains(&format!("none of {} candidate years", cfg.first_tries)), "{e}"),
                Err(e) => panic!("not a spec error: {e}"),
                Ok(d) => panic!("a world of {:?}", d.species),
            }
        }
    }

    #[test]
    fn a_species_of_a_later_life_epoch_is_not_refused_at_the_first_year() {
        use we_cosmos::life::species::BIO_EPOCH_YEARS;
        // One candidate year per life epoch: the species of the second year are not there in the first.
        let cfg = EngineConfig { first_tries: 2, block_years: BIO_EPOCH_YEARS as i64, ..small_cfg() };
        let found = (1..=80).map(WorldSeed).find_map(|seed| {
            let (life, model) = planet_of(seed, &neolithic(), &cfg).ok()?;
            let first = first_year(model.window.snapshot, cfg.block_years, cfg.first_block_year);
            let later = life.biosphere(&model.conditions, first + cfg.block_years as f64)?;
            let id = later.species.iter().map(|s| s.species_id).find(|id| *id != HUMAN_ID)?;
            Some((life, model, id))
        });
        let Some((life, model, id)) = found else { panic!("no seed with natives in the second epoch") };
        let spec = GenesisSpec { species: Some(id), ..neolithic() };
        match first_home(model, &life, SocietyEngine::new(cfg.tech.clone(), world_names()), &spec, &cfg) {
            Ok(d) => assert_eq!((d.attempts, d.species), (2, Some(id))),
            // The species is there in the second year, but it may have no home.
            Err(GenesisError::NoSuitablePlace { tries, .. }) => assert_eq!(tries, 2),
            Err(e) => panic!("the search blamed the spec: {e}"),
        }
    }

    /// Epochs with a one-sex lead before a lead with two sexes, on a planet with a home in both, are
    /// too rare to search for. So this is the default world of seed 1 (its home is pinned by
    /// tests/genesis_full.rs), and each candidate year has the natural species with the sex system
    /// the test gives that year, as if the years lay in different life epochs.
    #[test]
    fn a_sex_the_lead_of_a_later_life_epoch_has_is_not_refused_at_the_first_year() {
        use we_contracts::scales::SexSystem;
        let any_sex = GenesisSpec::default();
        let male = GenesisSpec { sex: Some(Sex::Male), ..GenesisSpec::default() };
        // The home search with one-sex species up to and including the year `last_one_sex`, and with
        // two sexes after it.
        let search = |spec: &GenesisSpec, cfg: &EngineConfig, last_one_sex: f64| {
            let (life, model) = planet_of(WorldSeed(1), spec, cfg).unwrap();
            let natives = |m: &mut PlanetModel, year: f64| -> Result<(), CosmosError> {
                m.with_life(&life, spec, year)?;
                let sex_system = if year <= last_one_sex { SexSystem::Unisex } else { SexSystem::Two };
                for p in m.biosphere.iter_mut().flat_map(|b| b.species.iter_mut()) {
                    p.sex_system = sex_system;
                }
                Ok(())
            };
            first_home_with(model, &life, SocietyEngine::new(cfg.tech.clone(), world_names()), spec, cfg, natives)
        };
        let any = search(&any_sex, &small_cfg(), f64::INFINITY).unwrap();
        assert_eq!(any.head_sex, Some(Sex::Female));
        // From here on the search starts at the year of that home, so its first year fails only for
        // the sex.
        let snapshot = any.model.as_ref().unwrap().window.snapshot;
        let block = small_cfg().block_years;
        let into = any.year - (snapshot / block as f64).floor() * block as f64;
        let cfg = EngineConfig { first_block_year: into as i64, ..small_cfg() };
        assert_eq!(first_year(snapshot, cfg.block_years, cfg.first_block_year), any.year);
        let d = search(&male, &cfg, any.year).unwrap();
        assert_eq!(d.head_sex, Some(Sex::Male));
        assert!(d.attempts > 1 && d.year > any.year, "attempt {}, year {}", d.attempts, d.year);
        // No candidate year has the sex: the spec is wrong.
        let cfg = EngineConfig { first_tries: 3, ..cfg };
        match search(&male, &cfg, f64::INFINITY) {
            Err(GenesisError::Spec(e)) => assert!(e.contains("none of 3 candidate years") && e.contains("no body of the requested sex"), "{e}"),
            Err(e) => panic!("not a spec error: {e}"),
            Ok(d) => panic!("a male head: {:?}", d.head_sex),
        }
    }

    #[test]
    fn genesis_persons_of_the_earth_preset_are_human_also_under_a_native_lead() {
        use we_contracts::genesis::PlanetPreset;
        use we_cosmos::life::species::{epoch_of, minds};
        let cfg = EngineConfig { human_share: 1.0, ..small_cfg() };
        let spec = GenesisSpec { planet_preset: PlanetPreset::Earth, persons: 8, ..GenesisSpec::default() };
        let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: cfg.cosmos_subdiv, ..CosmosConfig::default() }).unwrap();
        let found = (1..=400).map(WorldSeed).find_map(|seed| {
            // Cheap filter: only an epoch with two minds has a native beside the human.
            let r = cosmos.try_genesis_world(seed, &spec).ok()?;
            let year = first_year(cosmos.try_snapshot_year(&r).ok()?, cfg.block_years, cfg.first_block_year);
            if minds(&r, epoch_of(year)) < 2 {
                return None;
            }
            let d = derive(seed, &spec, &cfg).ok()?;
            let bio = d.model.as_ref()?.biosphere.clone()?;
            let human = bio.shares[bio.species.iter().position(|s| s.species_id == HUMAN_ID)?];
            bio.shares.iter().any(|s| *s > human).then_some((seed, d))
        });
        let Some((seed, d)) = found else { panic!("no Earth with a home and a native that outweighs the human") };
        assert_eq!(d.species, Some(HUMAN_ID));
        // The map and the home are at the tier the spec asks for, not at that of the native lead.
        assert_eq!(d.map.as_ref().unwrap().tech, spec.tech);
        assert_eq!(d.home.as_ref().unwrap().point.tech, spec.tech);
        let home = d.home.as_ref().unwrap().city_id;
        let city = d.map.as_ref().unwrap().settlements.iter().find(|s| s.settlement_id == home).unwrap();
        assert!(city.species.iter().any(|c| c.species_id == HUMAN_ID && c.people > 0), "{:?}", city.species);
        let (or, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        assert!(!gaps.iter().any(|g| g.starts_with("world.genesis.species_body")), "{gaps:?}");
        let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        assert!(st.people.iter().all(|(_, p)| p.core.species == Some(HUMAN_ID)));
    }

    #[test]
    fn the_genesis_species_is_the_one_the_home_was_placed_for() {
        let (_, model) = planet_of(WorldSeed(1), &GenesisSpec { species: Some(HUMAN_ID), ..GenesisSpec::default() }, &small_cfg()).unwrap();
        let bio = model.biosphere.unwrap();
        let lore = |species| MapLore { species, ..MapLore::default() };
        assert_eq!(home_species(&lore(Some(HUMAN_ID)), &bio).unwrap().species_id, HUMAN_ID);
        // No species, or one the biosphere does not have, is a broken map, not another species.
        for bad in [None, Some(SpeciesId(5))] {
            assert!(matches!(home_species(&lore(bad), &bio), Err(GenesisError::Sim(_))), "{bad:?}");
        }
    }

    /// The ages of all persons come from the human person model, so their life stage does too: a
    /// head of 30 is an adult whatever the timing of its species.
    #[test]
    fn a_working_head_of_a_native_species_is_an_adult() {
        let id = SpeciesId(77);
        for (maturity_y, lifespan_y) in [(60.0, 300.0), (5.0, 20.0)] {
            let (_, mut model) = planet_of(WorldSeed(1), &GenesisSpec::default(), &small_cfg()).unwrap();
            let bio = model.biosphere.as_mut().unwrap();
            bio.species = vec![SpeciesProfile { species_id: id, is_human: false, maturity_y, lifespan_y, ..we_cosmos::life::species::human_profile() }];
            bio.shares = vec![1.0];
            let spec = GenesisSpec { species: Some(id), age_years: Some(30.0), ..GenesisSpec::default() };
            let mut e = crate::Engine::genesis(WorldSeed(1), &spec, EngineConfig::bare(), we_core::record::MemStore::new()).unwrap();
            // The bare world has no planet of its own; give it the one with this species.
            e.or.model = Some(Arc::new(model));
            let head = e.info().head.unwrap();
            assert_eq!(e.god().person(head).unwrap().core.species, Some(id));
            assert_eq!(e.god().life_stage(head), Some("adult"), "maturity {maturity_y}, lifespan {lifespan_y}");
        }
    }

    /// A spec every species can meet (the Neolithic needs no fire).
    fn neolithic() -> GenesisSpec {
        GenesisSpec { persons: 8, tech: we_contracts::genesis::TechTier::Neolithic, ..GenesisSpec::default() }
    }

    #[test]
    fn genesis_persons_are_of_the_lead_species_when_the_spec_names_none() {
        // More persons than a genesis household holds, so that the roster has households too.
        let (seed, cfg, spec) = (WorldSeed(35), small_cfg(), GenesisSpec { persons: 40, ..neolithic() });
        let d = derive(seed, &spec, &cfg).unwrap();
        assert_ne!(d.species, Some(HUMAN_ID), "seed 35 no longer has a native lead: pin another seed");
        let bio = d.model.as_ref().unwrap().biosphere.clone().unwrap();
        let id = d.species.unwrap();
        let share = bio.shares[bio.species.iter().position(|s| s.species_id == id).unwrap()];
        assert!(bio.shares.iter().all(|s| *s <= share), "{id:?} does not lead {:?}", bio.shares);
        // The home was chosen among the settlements of this species.
        let home = d.home.as_ref().unwrap().city_id;
        let city = d.map.as_ref().unwrap().settlements.iter().find(|s| s.settlement_id == home).unwrap();
        assert!(city.species.iter().any(|c| c.species_id == id && c.people > 0));
        let (or, gaps) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        // The human stand-in body of a native species is recorded, not hidden.
        assert!(gaps.iter().any(|g| g.starts_with("world.genesis.species_body:")), "{gaps:?}");
        let (st, _, _) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        assert!(st.people.iter().any(|(_, p)| p.core.natural.starts_with("genesis.hh.")));
        for (_, p) in st.people.iter() {
            assert_eq!(p.core.species, Some(id), "{}", p.core.natural);
        }
    }

    #[test]
    fn a_world_of_a_one_sex_species_refuses_a_male_head() {
        let cfg = small_cfg();
        // The seed is pinned: a search builds a world per seed and took minutes.
        let seed = WorldSeed(44);
        let (_, model) = planet_of(seed, &neolithic(), &cfg).unwrap();
        let bio = model.biosphere.unwrap();
        let found = bio.species.iter().filter(|p| we_cosmos::life::service::profile_sexes(p).len() == 1).find_map(|p| {
            let spec = GenesisSpec { species: Some(p.species_id), ..neolithic() };
            derive(seed, &spec, &cfg).ok().map(|d| (spec, d))
        });
        let Some((spec, d)) = found else { panic!("{seed:?} has no home for a one-sex species: pin a seed that has") };
        assert_eq!((d.species, d.head_sex), (spec.species, Some(Sex::Female)));
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let (st, _, info) = populate(seed, &spec, &cfg, &d, &or).unwrap();
        assert_eq!(st.people.get(info.head.unwrap()).unwrap().core.sex, Some(Sex::Female));
        let male = GenesisSpec { sex: Some(Sex::Male), ..spec };
        match derive(seed, &male, &cfg) {
            Err(GenesisError::Spec(e)) => assert!(e.contains("no body of the requested sex"), "{e}"),
            Err(e) => panic!("not a spec error: {e}"),
            Ok(d) => panic!("a male head: {:?}", d.head_sex),
        }
    }

    #[test]
    fn head_ages_fall_off_smoothly_from_the_youngest_to_the_oldest() {
        assert_eq!(head_age(0.0), HEAD_AGE_MIN);
        assert!((head_age(1.0) - HEAD_AGE_MAX).abs() < 1e-9);
        // Median of the linear-falling density: max - span * sqrt(1/2).
        assert!((head_age(0.5) - (HEAD_AGE_MAX - 60.0 * 0.5f64.sqrt())).abs() < 1e-9);
        let mut last = head_age(0.0);
        for i in 1..=100 {
            let a = head_age(f64::from(i) / 100.0);
            assert!(a > last);
            last = a;
        }
    }

    /// Materialises every household of `roster` into `st` at its clock.
    fn materialise_all(st: &mut WorldState, or: &WorldOracles, roster: &Roster) {
        let now = st.now;
        for i in 0..roster.households.len() {
            materialise_household(st, or, roster, i, now, &mut Vec::new()).unwrap();
        }
    }

    /// A bare world of `persons` with the whole resident roster materialised.
    fn bare_households(persons: u32) -> WorldState {
        let cfg = EngineConfig::bare();
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = persons;
        let seed = WorldSeed(1234);
        let d = derive(seed, &spec, &cfg).unwrap();
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let mut st = populate(seed, &spec, &cfg, &d, &or).unwrap().0;
        let r = roster(seed, &spec, &cfg, &d, first_epoch(&d, &st)).unwrap();
        materialise_all(&mut st, &or, &r);
        assert_eq!(st.people.len() as u32, persons);
        st
    }

    #[test]
    fn the_genesis_age_pyramid_has_no_cliff_past_sixty() {
        // WB-10: heads used to be drawn uniformly from 20 to 60, so the pyramid fell from 262
        // people aged 50-59 to 36 aged 60-69 in a 2,000-person settlement.
        let st = bare_households(1000);
        let mut decade = [0u32; 10];
        for (_, p) in st.people.iter() {
            let a = p.core.age_years(st.now);
            assert!(a <= HH_MAX_AGE + 1.0, "{a}");
            decade[((a / 10.0) as usize).min(9)] += 1;
        }
        // From the twenties to the sixties no decade holds less than a third of the one before.
        for d in 2..6 {
            assert!(decade[d + 1] * 3 >= decade[d], "decade {d}: {decade:?}");
        }
        assert!(decade[6] >= 40 && decade[7] > 0, "{decade:?}");
    }

    #[test]
    fn genesis_households_draw_from_the_whole_pre_industrial_job_table() {
        // WB-10: only 5 occupations and most working-age people jobless.
        let st = bare_households(1000);
        let occs: std::collections::BTreeSet<&str> = st.people.iter().filter_map(|(_, p)| p.core.occupation.as_deref()).collect();
        assert!(occs.len() >= 12, "{occs:?}");
        // Village jobs: no town-only row in a countryside settlement of rank 0.
        assert!(!occs.contains("merchant") && !occs.contains("baker"), "{occs:?}");
        for (_, p) in st.people.iter() {
            let age = p.core.age_years(st.now);
            match p.core.relation {
                // The bare world's first head has no drawn job; every household head has one.
                Some(Relation::Head) if p.core.natural.starts_with("genesis.hh.") => assert!(p.core.occupation.is_some()),
                // Pre-industrial children from twelve work in the head's trade.
                Some(Relation::Son | Relation::Daughter) => {
                    let head = p.core.head.and_then(|h| st.people.get(h)).unwrap();
                    if age >= CHILD_WORK_AGE + 0.01 {
                        assert_eq!(p.core.occupation, head.core.occupation);
                    } else if age < CHILD_WORK_AGE - 0.01 {
                        assert_eq!(p.core.occupation, None);
                    }
                    // Born inside the mother's fertile window.
                    assert!(age <= CHILD_LEAVES);
                }
                _ => {}
            }
        }
    }

    /// Households of `want` persons at a bare site whose jobs come from `place`.
    fn households_at(place: &JobPlace, want: u32) -> WorldState {
        let cfg = EngineConfig::bare();
        let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        let seed = WorldSeed(77);
        let d = derive(seed, &spec, &cfg).unwrap();
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        let mut st = WorldState::new(seed, d.start());
        st.add_site(SiteState::new(BARE_SITE, BARE_LAT, BARE_LON, d.start()));
        let r = Roster::plan(seed, BARE_SITE, None, place, genesis_epoch(0), want).unwrap();
        materialise_all(&mut st, &or, &r);
        st
    }

    #[test]
    fn genesis_household_heads_take_the_f5_weighted_job_of_their_place() {
        // A harbour town of rank 2 at the medieval tier: town-only, rank-2 and harbour-tag rows open.
        let place = JobPlace { tier: 3, rank: 2, in_town: true, reasons: vec![we_society::geo::Reason::Harbor] };
        let st = households_at(&place, 600);
        let pack = we_society::household::HouseholdPack::builtin();
        let rows = pack.job_rows(place.tier, place.rank, place.in_town, &place.reasons);
        let mut heads = 0;
        for (_, p) in st.people.iter() {
            let Some(k) = p.core.natural.strip_prefix("genesis.hh.").and_then(|r| r.strip_suffix(".head")) else { continue };
            heads += 1;
            // Each head's job is the F.5 weighted pick of its own "occ" draw (not a uniform pick).
            let u = we_core::rng::Stream::root(st.seed).domain(DOMAIN_GENESIS).sub(k.parse::<u32>().unwrap()).unit("occ");
            let want = we_society::household::weighted(&rows, u).map(|j| j.occupation.as_str());
            assert_eq!(p.core.occupation.as_deref(), want, "head {k}");
        }
        assert!(heads > 50, "{heads}");
        // Town-only, rank-gated and harbour-tag rows are all drawn here.
        let occs = |st: &WorldState| -> std::collections::BTreeSet<String> { st.people.iter().filter_map(|(_, p)| p.core.occupation.clone()).collect() };
        let town = occs(&st);
        for o in ["merchant", "scribe", "smith", "fisher"] {
            assert!(town.contains(o), "{o}: {town:?}");
        }
        // A rank-0 countryside draws only rows open there: no town, rank-gated or harbour row.
        let village_place = JobPlace { tier: 3, rank: 0, in_town: false, reasons: Vec::new() };
        let open: std::collections::BTreeSet<&str> = pack.job_rows(3, 0, false, &[]).into_iter().map(|(j, _)| j.occupation.as_str()).collect();
        let village = occs(&households_at(&village_place, 600));
        assert!(village.iter().all(|o| open.contains(o.as_str())), "{village:?} not in {open:?}");
        for o in ["merchant", "scribe", "smith", "fisher", "priest", "guard"] {
            assert!(!open.contains(o), "{o}");
        }
    }

    #[test]
    fn a_home_missing_from_the_map_lore_is_an_error() {
        let lore = MapLore::default();
        assert!(matches!(home_reasons(&lore, BARE_SITE), Err(GenesisError::Sim(_))));
        let mut lore = lore;
        lore.site_reasons.insert(BARE_SITE, vec![we_society::geo::Reason::Coast]);
        assert_eq!(home_reasons(&lore, BARE_SITE).unwrap(), vec![we_society::geo::Reason::Coast]);
    }

    #[test]
    fn every_pre_industrial_household_job_has_an_occupation_row() {
        let table = we_mind::OccupationTable::builtin();
        let missing: Vec<&str> = we_society::household::HouseholdPack::builtin()
            .jobs
            .iter()
            .filter(|j| j.first_tier <= 4)
            .map(|j| j.occupation.as_str())
            .filter(|o| table.get(o).is_none())
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}
