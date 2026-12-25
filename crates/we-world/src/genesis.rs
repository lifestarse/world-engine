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
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::{FactId, PolityId};
use we_contracts::validate::Record;
use we_contracts::world::LifeConfig;
use we_contracts::world::{CosmicYear, HomeSetup, PoliticalMap};
use we_core::id::{ActorId, PersonId, SiteId, WorldSeed};
use we_core::sched::Lod;
use we_core::time::{Epoch, Instant, Minute};
use we_cosmos::assembly::{assemble_world, PlanetModel};
use we_cosmos::life::service::LifeService;
use we_cosmos::service::{CosmosConfig, PlanetCosmosService};
use we_names::NameService;
use we_perception::knowledge::{Learn, Value};
use we_sim::oracles::{PolityFacts, PolityOracle, WeatherOracle};
use we_sim::state::{PersonInit, Relation, SiteState};
use we_sim::{SimEvent, WeatherSample, WorldOracles, WorldState};
use we_society::engine::{CountryCount, GenesisCounts, SocietyEngine};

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

/// Derives the planet, the year, the map and the home (w1 3.2 steps 1-3).
pub fn derive(
    seed: WorldSeed,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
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
        });
    }
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: cfg.cosmos_subdiv,
        ..CosmosConfig::default()
    })
    .map_err(|e| GenesisError::Cosmos(e.to_string()))?;
    let life = LifeService::new(
        LifeConfig {
            human_share: cfg.human_share,
        },
        None,
    )
    .map_err(|e| GenesisError::Cosmos(e.to_string()))?;
    let mut model = assemble_world(&cosmos, &life, seed, spec)
        .map_err(|e| GenesisError::Cosmos(e.to_string()))?;
    let society = SocietyEngine::new(cfg.tech.clone(), names.clone());
    let snapshot = model.window.snapshot;
    let base = first_year(snapshot, cfg.block_years, cfg.first_block_year);
    let mut last = String::from("no attempt");
    for attempt in 0..cfg.first_tries {
        let year = base + f64::from(attempt) * cfg.block_years as f64;
        model.with_life(&life, spec, year);
        let Some(bio) = model.biosphere.as_ref() else {
            last = "no biosphere".into();
            continue;
        };
        // [NEW] The home must be a place where the body model lets people live: a housed, fed
        // adult and child live through a local year of its weather. If no tried settlement
        // passes, the untested choice stands and the world records a gap.
        let start = Minute::from_years_ceil(year).map(Instant::from_minute).unwrap_or(Instant::ZERO);
        let day_min = we_sim::time::day_minutes(model.sky.spin.solar_day_s.map(|s| s / 3600.0), model.sky.spin.star_locked);
        let mut probe = WorldOracles::bare();
        probe.cfg = cfg.sim.clone();
        probe.weather = Some(Arc::new(we_sim::EngineWeather::from_model(&model, Epoch::new(start))));
        let year_days = (model.calendar.year_s / 60.0 / f64::from(day_min.max(1))).ceil();
        let days = if year_days.is_finite() { year_days.clamp(1.0, f64::from(cfg.sim.max_catchup_days.max(1))) as u32 } else { cfg.sim.max_catchup_days.max(1) };
        let livable = |lat: f64, lon: f64| we_sim::daily::livable(&probe, lat, lon, day_min, start, days).unwrap_or(true);
        let tested = society.try_genesis_home_where(&*model.surface, &model.conditions, bio, spec, CosmicYear(year), Some(&livable));
        let harsh_home = matches!(tested, Err(we_society::engine::SocietyError::NoHome));
        let got = if harsh_home { society.try_genesis_home(&*model.surface, &model.conditions, bio, spec, CosmicYear(year)) } else { tested };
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
                    return Ok(Derived {
                        names,
                        model: Some(Arc::new(model)),
                        society: Some(Arc::new(society)),
                        map: Some(Arc::new(map)),
                        home: Some(home),
                        year,
                        attempts: attempt + 1,
                        home_reasons,
                        prov_lang: lore.prov_lang,
                        harsh_home,
                    });
                }
                last = if in_country {
                    format!("inconsistent map: {pop:?}")
                } else {
                    "home without a country".into()
                };
            }
            Err(e) => last = e.to_string(),
        }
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

/// The polity oracle of a genesis world (w1 3.5.1, 3.22.1). Two we-society models together:
/// * the political map by calendar year (the same genesis history read at another year, without its
///   names: `SocietyEngine::try_genesis_counts`): which countries exist, their ids (the ids sites and
///   persons carry), their population and which of them owns each settlement;
/// * the polity simulator of the genesis world (`SocietyEngine::try_genesis_polity`), started at
///   the home year with the genesis map's people and run only forward (asking for an earlier year
///   rebuilds it, w1 3.22.1): army, wars, allies, conscription, guard, law code and food stock.
///
/// The simulator numbers its own states; a map country is the state that owns its capital's cell
/// in that year (`PolityWorld::state_of`). A war or alliance is reported against every map country
/// whose capital lies in the other state; a state that holds no map capital has no map id and so
/// cannot appear in `wars` / `allies`. Years before the home year are unavailable (None: the
/// simulator does not run backwards and the caller records a gap), as is a country whose capital
/// no living state owns in that year. The owner of a settlement (`site_polity`) is a country of the same
/// year's map, so `facts` knows it unless its capital is such a one.
pub struct MapPolity {
    pub society: Arc<SocietyEngine>,
    pub model: Arc<PlanetModel>,
    pub spec: GenesisSpec,
    pub home_year: f64,
    cache: Mutex<BTreeMap<i64, Option<Arc<GenesisCounts>>>>,
    /// The running polity simulator; `Err` = it cannot be built for this world (not retried, the
    /// build is a pure function of the derived inputs).
    run: Mutex<Option<Result<we_society::PolityWorld, we_society::SocietyError>>>,
    /// Facts of the last asked year, by map country.
    facts: Mutex<Option<(i64, BTreeMap<PolityId, Option<PolityFacts>>)>>,
}

/// The people and borders of a map, as `try_genesis_counts` gives them for its year.
fn counts_of(map: &PoliticalMap) -> GenesisCounts {
    let count = |c: &we_contracts::world::Country| {
        let capital = map.settlement(c.capital_id)?.cell;
        Some(CountryCount { country_id: c.country_id, capital, population: c.population })
    };
    GenesisCounts {
        countries: map.countries.iter().filter_map(count).collect(),
        owners: map.settlements.iter().filter_map(|s| Some((s.settlement_id, s.country_id?))).collect(),
    }
}

/// Years kept by `MapPolity`.
pub const MAP_CACHE: usize = 8;

impl MapPolity {
    pub fn new(
        society: Arc<SocietyEngine>,
        model: Arc<PlanetModel>,
        spec: GenesisSpec,
        home_year: f64,
        first: Option<&PoliticalMap>,
    ) -> MapPolity {
        let mut cache = BTreeMap::new();
        if let Some(m) = first {
            cache.insert(home_year.floor() as i64, Some(Arc::new(counts_of(m))));
        }
        MapPolity {
            society,
            model,
            spec,
            home_year,
            cache: Mutex::new(cache),
            run: Mutex::new(None),
            facts: Mutex::new(None),
        }
    }

    /// The countries and borders of a timeline year; None when the history cannot be read there.
    pub fn counts_at(&self, year: i64) -> Option<Arc<GenesisCounts>> {
        let mut cache = lock(&self.cache);
        if let Some(hit) = cache.get(&year) {
            return hit.clone();
        }
        let bio = self.model.biosphere.as_ref()?;
        let got = self
            .society
            .try_genesis_counts(
                &*self.model.surface,
                &self.model.conditions,
                bio,
                &self.spec,
                CosmicYear(self.home_year),
                CosmicYear(year as f64),
            )
            .ok()
            .map(Arc::new);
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
    /// The facts of map country `polity` in `year`, from the polity simulator run to that year.
    fn facts_from_sim(&self, map: &GenesisCounts, polity: PolityId, year: i64) -> Option<PolityFacts> {
        let c = map.countries.iter().find(|c| c.country_id == polity)?;
        let mut run = lock(&self.run);
        let stale = match run.as_ref() {
            None => true,
            Some(Ok(w)) => w.year() > year,
            Some(Err(_)) => false,
        };
        if stale {
            let bio = self.model.biosphere.as_ref()?;
            *run = Some(self.society.try_genesis_polity(
                &*self.model.surface,
                &self.model.conditions,
                bio,
                &self.spec,
                CosmicYear(self.home_year),
            ));
        }
        let w = run.as_mut()?.as_mut().ok()?;
        if w.year() > year {
            // The simulator starts at the home year; it cannot answer an earlier one.
            return None;
        }
        if w.year() < year {
            w.advance((year - w.year()) as f64).ok()?;
        }
        let w = &*w;
        let state_of = |k: &CountryCount| w.state_of(k.capital.0);
        let state = state_of(c)?;
        let card = w.state_card(state).ok()?;
        let others = |states: &[u32]| {
            map.countries
                .iter()
                .filter(|k| k.country_id != polity)
                .filter(|k| state_of(k).is_some_and(|s| states.contains(&s)))
                .map(|k| k.country_id)
                .collect()
        };
        let sim = we_sim::society::facts_of(&card);
        Some(PolityFacts {
            polity,
            population: c.population,
            wars: others(&card.wars),
            allies: others(&card.allies),
            ..sim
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
    fn facts(&self, polity: PolityId, year: i64) -> Option<PolityFacts> {
        if year < self.home_year.floor() as i64 {
            return None;
        }
        if let Some((y, row)) = lock(&self.facts).as_ref() {
            if *y == year {
                if let Some(hit) = row.get(&polity) {
                    return hit.clone();
                }
            }
        }
        let map = self.counts_at(year)?;
        let got = self.facts_from_sim(&map, polity, year);
        let mut facts = lock(&self.facts);
        if facts.as_ref().is_none_or(|(y, _)| *y != year) {
            *facts = Some((year, BTreeMap::new()));
        }
        if let Some((_, row)) = facts.as_mut() {
            row.insert(polity, got.clone());
        }
        got
    }
    fn site_polity(&self, site: SiteId, year: i64) -> Option<PolityId> {
        if year < self.home_year.floor() as i64 {
            return None;
        }
        self.counts_at(year)?.owners.get(&site).copied()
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
/// genesis map (REQ-COSMOS-10), and the tech epochs of the society's timeline (stubs:S16). What
/// cannot be filled is a gap.
fn cataclysm_world(
    seed: WorldSeed,
    spec: &GenesisSpec,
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
            soc.try_genesis_tech(
                &*model.surface,
                &model.conditions,
                bio,
                spec,
                CosmicYear(d.year),
                end,
            )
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
    let mut or = WorldOracles::bare();
    or.names = d.names.clone();
    or.cfg = cfg.sim.clone();
    or.judge = if cfg.python_parity {
        we_checks::Judge::python_parity()
    } else {
        we_checks::Judge::standard()
    };
    match &d.model {
        Some(model) => {
            or.model = Some(model.clone());
            or.weather = Some(Arc::new(we_sim::EngineWeather::from_model(model, epoch)));
            if let Some(w) = cataclysm_world(seed, spec, d, model, &epoch, &mut gaps) {
                or.cataclysm = Some(Arc::new(w));
            }
            if let Some(soc) = &d.society {
                or.polity = Some(Arc::new(MapPolity::new(
                    soc.clone(),
                    model.clone(),
                    spec.clone(),
                    d.year,
                    d.map.as_deref(),
                )));
            }
        }
        None => {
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
pub fn home_reasons(lore: &we_society::engine::MapLore, home: SiteId) -> Result<Vec<we_society::geo::Reason>, GenesisError> {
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
    pub species: Option<we_contracts::keys::SpeciesId>,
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
        species: Option<we_contracts::keys::SpeciesId>,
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
        use we_contracts::scales::Sex;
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
    Roster::plan(seed, site, spec.species, &place, epoch, want)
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
    let todo: Vec<(PersonId, SiteId, we_contracts::scales::Sex)> = st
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

fn learn(st: &mut WorldState, who: PersonId, key: &str, value: String, events: &mut Vec<SimEvent>) {
    let Ok(fact) = FactId::new(key) else { return };
    let at = st.now;
    if let Err(e) = st.knowledge.learn(
        ActorId::Person(who),
        Learn::new(fact, Value::Str(value), at),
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

/// What a person knows from the start: the home settlement, the address and the occupation.
fn starting_knowledge(st: &mut WorldState, ids: &BTreeSet<PersonId>, events: &mut Vec<SimEvent>) {
    for pid in ids {
        let Some(p) = st.people.get(*pid) else {
            continue;
        };
        let site_name = st.sites.get(p.core.site).and_then(|s| s.name.clone());
        let occ = p.core.occupation.clone();
        let addr = p.ext.address.as_ref().map(|a| a.to_string());
        if let Some(v) = site_name {
            learn(st, *pid, "home.settlement", v, events);
        }
        if let Some(v) = addr {
            learn(st, *pid, "home.address", v, events);
        }
        if let Some(v) = occ {
            learn(st, *pid, "work.occupation", v, events);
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
                Some(site)
            };
            let mut home_state = site_of(home.city_id, Lod::Active)
                .ok_or_else(|| GenesisError::Sim("home settlement is not on the map".into()))?;
            if home.monthly_income.0 > 0 {
                // [NEW] w1 8.9: the settlement reference income; the home income is the only local figure.
                home_state.ref_income = home.monthly_income;
            }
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
            init.sex = spec.sex;
            init.species = spec.species;
            init.name = spec.name.clone();
            init.occupation = Some(home.occupation.as_str().to_string());
            let head = add(&mut st, or, init, &mut events)?;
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
                init.species = spec.species;
                add(&mut st, or, init, &mut events)?;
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
            init.sex = spec.sex;
            init.species = spec.species;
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
    /// that held it at the start of the world has died by then.
    #[test]
    fn a_settlement_follows_its_owner_when_its_country_dies() {
        let cfg = EngineConfig { cosmos_subdiv: 2, ..EngineConfig::default() };
        let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        let d = derive(WorldSeed(1), &spec, &cfg).unwrap();
        let (map, home) = (d.map.clone().unwrap(), d.home.clone().unwrap().city_id);
        let polity = MapPolity::new(d.society.clone().unwrap(), d.model.clone().unwrap(), spec, d.year, d.map.as_deref());
        let y0 = d.year.floor() as i64;
        let at_start = polity.site_polity(home, y0);
        assert!(at_start.is_some() && at_start == map.settlement(home).unwrap().country_id);
        assert_eq!(polity.site_polity(home, y0 - 1), None, "nothing is known before the home year");

        let fallen = (1..=20).find_map(|k| {
            let year = y0 + 25 * k;
            let now = polity.counts_at(year)?;
            let lives = |id: PolityId| now.countries.iter().any(|c| c.country_id == id);
            for (site, owner) in &now.owners {
                assert!(lives(*owner), "{site:?} belongs to the dead {owner:?} in {year}");
                assert_eq!(polity.site_polity(*site, year), Some(*owner));
            }
            let lost = |s: &&we_contracts::world::Settlement| s.country_id.is_some_and(|id| !lives(id)) && now.owners.contains_key(&s.settlement_id);
            map.settlements.iter().find(lost).map(|s| (s.settlement_id, s.country_id, year))
        });
        let (site, old, year) = fallen.expect("a country dies within 500 years (seed 1)");
        assert_ne!(polity.site_polity(site, year), old);
        assert_eq!(old.and_then(|id| polity.facts(id, year)), None, "a dead country has no facts");
    }

    /// goldens:G6: the facts of a year read from the counts are those of the full, named map of that year,
    /// made by a society engine of its own.
    #[test]
    fn facts_of_later_years_are_those_of_the_full_map() {
        let cfg = EngineConfig { cosmos_subdiv: 2, ..EngineConfig::default() };
        let spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        let d = derive(WorldSeed(1), &spec, &cfg).unwrap();
        let model = d.model.clone().unwrap();
        let polity = MapPolity::new(d.society.clone().unwrap(), model.clone(), spec.clone(), d.year, d.map.as_deref());
        let mapping = Arc::new(SocietyEngine::new(cfg.tech.clone(), d.names.clone()));
        let reference = MapPolity::new(mapping.clone(), model.clone(), spec.clone(), d.year, None);
        let bio = model.biosphere.as_ref().unwrap();
        for later in [1, 2, 10, 50] {
            let year = d.year.floor() as i64 + later;
            let (map, _) = mapping
                .try_genesis_map(&*model.surface, &model.conditions, bio, &spec, CosmicYear(d.year), CosmicYear(year as f64))
                .unwrap();
            let counts = counts_of(&map);
            assert_eq!(counts.countries.len(), map.countries.len());
            let mut known = 0;
            for c in &map.countries {
                let got = polity.facts(c.country_id, year);
                assert_eq!(got, reference.facts_from_sim(&counts, c.country_id, year), "{:?} +{later}", c.country_id);
                if let Some(f) = got {
                    assert_eq!((f.polity, f.population), (c.country_id, c.population), "+{later}");
                    known += 1;
                }
            }
            assert!(known > 0, "+{later}");
            for s in &map.settlements {
                assert_eq!(polity.site_polity(s.settlement_id, year), s.country_id, "{:?} +{later}", s.settlement_id);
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
        let lore = we_society::engine::MapLore::default();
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
