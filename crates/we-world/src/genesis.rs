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
use std::collections::BTreeMap;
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
use we_perception::knowledge::{Learn, Value};
use we_sim::oracles::{PolityFacts, PolityOracle, WeatherOracle};
use we_sim::state::{PersonInit, Relation, SiteState};
use we_sim::{SimEvent, WeatherSample, WorldOracles, WorldState};
use we_society::engine::SocietyEngine;

/// The site of a `Bare` world: cell 1, 45 N 10 E (\[NEW\], arbitrary but fixed).
pub const BARE_SITE: SiteId = SiteId {
    cell: we_core::id::CellId(1),
    nth: 0,
};
pub const BARE_LAT: f64 = 45.0;
pub const BARE_LON: f64 = 10.0;

/// Everything derived from the inputs (ARCHITECTURE.md 8.1 "derived oracles").
pub struct Derived {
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
    if cfg.genesis == GenesisMode::Bare {
        return Ok(Derived {
            model: None,
            society: None,
            map: None,
            home: None,
            year: 0.0,
            attempts: 0,
            prov_lang: Vec::new(),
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
    let society = SocietyEngine::new(cfg.tech.clone());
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
                    return Ok(Derived {
                        model: Some(Arc::new(model)),
                        society: Some(Arc::new(society)),
                        map: Some(Arc::new(map)),
                        home: Some(home),
                        year,
                        attempts: attempt + 1,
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
/// * the political map by calendar year (the same genesis history read at another year): which
///   countries exist, their ids (the ids sites and persons carry) and their population;
/// * the polity simulator of the genesis world (`SocietyEngine::try_genesis_polity`), started at
///   the home year with the genesis map's people and run only forward (asking for an earlier year
///   rebuilds it, w1 3.22.1): army, wars, allies, conscription, guard, law code and food stock.
///
/// The simulator numbers its own states; a map country is the state that owns its capital's cell
/// in that year (`PolityWorld::state_of`). A war or alliance is reported against every map country
/// whose capital lies in the other state; a state that holds no map capital has no map id and so
/// cannot appear in `wars` / `allies`. Years before the home year are unavailable (None: the
/// simulator does not run backwards and the caller records a gap), as is a country whose capital
/// no living state owns in that year.
pub struct MapPolity {
    pub society: Arc<SocietyEngine>,
    pub model: Arc<PlanetModel>,
    pub spec: GenesisSpec,
    pub home_year: f64,
    cache: Mutex<BTreeMap<i64, Option<Arc<PoliticalMap>>>>,
    /// The running polity simulator; `Err` = it cannot be built for this world (not retried, the
    /// build is a pure function of the derived inputs).
    run: Mutex<Option<Result<we_society::PolityWorld, we_society::SocietyError>>>,
    /// Facts of the last asked year, by map country.
    facts: Mutex<Option<(i64, BTreeMap<PolityId, Option<PolityFacts>>)>>,
}

/// Maps kept by `MapPolity`.
pub const MAP_CACHE: usize = 8;

impl MapPolity {
    pub fn new(
        society: Arc<SocietyEngine>,
        model: Arc<PlanetModel>,
        spec: GenesisSpec,
        home_year: f64,
        first: Option<Arc<PoliticalMap>>,
    ) -> MapPolity {
        let mut cache = BTreeMap::new();
        if let Some(m) = first {
            cache.insert(home_year.floor() as i64, Some(m));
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

    /// The map of a timeline year; None when the history cannot be read there.
    pub fn map_at(&self, year: i64) -> Option<Arc<PoliticalMap>> {
        let mut cache = lock(&self.cache);
        if let Some(hit) = cache.get(&year) {
            return hit.clone();
        }
        let bio = self.model.biosphere.as_ref()?;
        let got = self
            .society
            .try_genesis_map(
                &*self.model.surface,
                &self.model.conditions,
                bio,
                &self.spec,
                CosmicYear(self.home_year),
                CosmicYear(year as f64),
            )
            .ok()
            .map(|(m, _)| Arc::new(m));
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
    fn facts_from_sim(&self, map: &PoliticalMap, polity: PolityId, year: i64) -> Option<PolityFacts> {
        let c = map.country(polity)?;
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
        let state_of = |k: &we_contracts::world::Country| {
            map.settlement(k.capital_id)
                .and_then(|s| w.state_of(s.cell.0))
        };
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
        let map = self.map_at(year)?;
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
                    d.map.clone(),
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

/// \[NEW\] Fills the home settlement up to `want` persons with whole households: a working
/// head, usually a partner, children and sometimes a parent of the head. Every draw is keyed by
/// the household number, so the same seed gives the same people.
fn add_households(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    want: u32,
    species: Option<we_contracts::keys::SpeciesId>,
    events: &mut Vec<SimEvent>,
) -> Result<(), GenesisError> {
    use we_contracts::scales::Sex;
    // Jobs of the settlement's tech tier from the household pack of the society model (the
    // same table the first household's occupation comes from); town-only jobs need a town.
    let (tier, urban) = st
        .sites
        .get(site)
        .map(|s| (s.tech.index() as u8, s.urban))
        .unwrap_or((0, false));
    let mut occs: Vec<String> = we_society::household::HouseholdPack::builtin()
        .jobs
        .iter()
        .filter(|j| j.first_tier <= tier && tier <= j.last_tier && j.min_rank <= usize::from(urban) * 2)
        .filter(|j| match j.scope {
            we_society::household::JobScope::Anywhere => true,
            we_society::household::JobScope::Town => urban,
            we_society::household::JobScope::Tag(_) => false,
        })
        .map(|j| j.occupation.clone())
        .collect();
    occs.sort();
    occs.dedup();
    if occs.is_empty() {
        occs.push("farmer".to_string());
    }
    let mut k = 0u32;
    while (st.people.len() as u32) < want && k < want.saturating_mul(2) {
        let s = we_core::rng::Stream::root(st.seed)
            .domain(DOMAIN_GENESIS)
            .sub(k);
        let key = format!("genesis.hh.{k}");
        k += 1;
        let mut left = want - st.people.len() as u32;
        let head_sex = if s.unit("sex") < 0.5 {
            Sex::Female
        } else {
            Sex::Male
        };
        let head_age = 20.0 + 40.0 * s.unit("age");
        let mut init = PersonInit::new(format!("{key}.head"), site);
        init.relation = Some(Relation::Head);
        init.species = species;
        init.sex = Some(head_sex);
        init.age = Some(head_age);
        init.occupation = s.pick("occ", &occs).cloned();
        let hid = add(st, or, init, events)?;
        left -= 1;
        if left > 0 && s.unit("partnered") < HH_PARTNERED {
            let age = (head_age + 10.0 * (s.unit("partner_age") - 0.5)).clamp(17.0, 80.0);
            let mut init = PersonInit::new(format!("{key}.partner"), site);
            init.relation = Some(if head_sex == Sex::Male {
                Relation::Wife
            } else {
                Relation::Husband
            });
            init.head = Some(hid);
            init.species = species;
            init.age = Some(age);
            if s.unit("partner_works") < HH_PARTNER_WORKS {
                init.occupation = s.pick("partner_occ", &occs).cloned();
            }
            add(st, or, init, events)?;
            left -= 1;
            // Children: the mother was at least 17 when the eldest was born; grown children
            // (18 and older) have left the household.
            let mother_age = if head_sex == Sex::Female { head_age } else { age };
            let span = (mother_age - 17.0).min(18.0);
            let kids = if span > 0.5 {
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
                init.head = Some(hid);
                init.species = species;
                init.age = Some((span * c.unit("age")).max(0.1));
                add(st, or, init, events)?;
                left -= 1;
            }
        }
        if left > 0 && s.unit("elder") < HH_ELDER {
            let mut init = PersonInit::new(format!("{key}.elder"), site);
            init.relation = Some(if s.unit("elder_sex") < 0.5 {
                Relation::Mother
            } else {
                Relation::Father
            });
            init.head = Some(hid);
            init.species = species;
            init.age = Some((head_age + 18.0 + 12.0 * s.unit("elder_age")).min(85.0));
            add(st, or, init, events)?;
        }
    }
    Ok(())
}

/// \[NEW\] Gives every person without a real name one from the names generator, in the language
/// of the settlement. The map's fallback names ("N" + id digits, used when the map could not
/// name a person without a sex) are replaced too.
fn name_people(st: &mut WorldState, or: &WorldOracles) {
    let todo: Vec<(PersonId, SiteId, we_contracts::scales::Sex)> = st
        .people
        .iter()
        .filter(|(_, p)| match p.core.name.as_deref() {
            None => true,
            Some(n) => n.len() > 1 && n.starts_with('N') && n[1..].bytes().all(|b| b.is_ascii_digit()),
        })
        .filter_map(|(id, p)| p.core.sex.map(|s| (id, p.core.site, s)))
        .collect();
    for (pid, site, sex) in todo {
        if let Some(name) = we_sim::vital::person_name(st, or, site, pid, sex) {
            if let Some(p) = st.people.get_mut(pid) {
                p.core.name = Some(name);
            }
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
    let want = spec.persons.clamp(1, cfg.max_genesis_persons.max(1));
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
    // Further residents of the home settlement, materialised from natural keys (w1 3.16) as
    // whole households ([NEW], owner decision 10: one Active settlement around the first persons).
    add_households(&mut st, or, home_site, want, spec.species, &mut events)?;
    name_people(&mut st, or);
    we_sim::homes::assign(&mut st);
    let radius_km = d
        .model
        .as_ref()
        .map_or(we_core::units::R_EARTH_M / 1000.0, |m| {
            we_contracts::ports::PlanetHandle::card(&*m.surface).radius_m / 1000.0
        });
    let ids: Vec<PersonId> = st.people.keys().collect();
    for pid in &ids {
        let origin = we_sim::origin::assign(&mut st, *pid, radius_km);
        if let (Some(o), Some(p)) = (origin, st.people.get_mut(*pid)) {
            if p.core.origin.is_none() {
                p.core.origin = Some(o);
            }
        }
        we_sim::gear::materialize_items(&mut st, *pid);
    }
    let sites: Vec<SiteId> = st.sites.keys().collect();
    for s in sites {
        we_sim::langs::refresh(&mut st, s, now);
    }
    // Starting knowledge of every genesis person (w1 3.2 step 7 [NEW]: not only the head).
    for pid in &ids {
        let Some(p) = st.people.get(*pid) else {
            continue;
        };
        let site_name = st.sites.get(p.core.site).and_then(|s| s.name.clone());
        let occ = p.core.occupation.clone();
        let addr = p.ext.address.as_ref().map(|a| a.to_string());
        if let Some(v) = site_name {
            learn(&mut st, *pid, "home.settlement", v, &mut events);
        }
        if let Some(v) = addr {
            learn(&mut st, *pid, "home.address", v, &mut events);
        }
        if let Some(v) = occ {
            learn(&mut st, *pid, "work.occupation", v, &mut events);
        }
    }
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

    #[test]
    fn the_clock_starts_at_the_ceiling_minute_of_the_year() {
        let d = Derived {
            model: None,
            society: None,
            map: None,
            home: None,
            year: 1.5,
            attempts: 0,
            prov_lang: Vec::new(),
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
}
