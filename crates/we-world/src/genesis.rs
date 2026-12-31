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
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use we_contracts::genesis::{GenesisSpec, TechConfig, TechTier};
use we_contracts::keys::{FactId, LangId, PolityId, SpeciesId};
use we_contracts::polity::{
    CountryCount, GenesisCounts, HomeTest, MapLore, PolityQuery, SocietyFault, SocietyWorld,
    SpaceLore,
};
use we_contracts::ports::Society;
use we_contracts::scales::Sex;
use we_contracts::validate::Record;
use we_contracts::world::{
    Biosphere, BodyDraft, CosmicYear, HeadFacts, HomeSetup, PoliticalMap, SpeciesCount,
    SpeciesProfile,
};
use we_core::canon::Fingerprint;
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
use we_sim::life::PersonKind;
use we_sim::oracles::{
    AirRow, PolityFacts, PolityOracle, PolityUnavailable, SiteSociety, WeatherOracle,
};
use we_sim::state::{FoodStock, PersonInit, Relation, SiteState};
use we_sim::{SimEvent, WeatherSample, WorldOracles, WorldState};
use we_society::civ::ages::Ages;
use we_society::civ::space::TargetProvider;
use we_society::engine::{polity_seed, Around, SocietyEngine};
use we_society::geo::Ground;
use we_society::household::{works_with_head, CountryMoney, JobSpec};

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
    /// \[NEW\] The counts of the map with its lore, the same record every later year is read as. None in a bare world.
    pub counts: Option<Arc<GenesisCounts>>,
    /// \[NEW\] The spec with the species the home was placed for. Every later society query uses this one (`MapPolity`,
    /// the cataclysm schedule, the journeys): derived again at a load, while the snapshot keeps the spec as the
    /// player gave it.
    pub world_spec: GenesisSpec,
    /// Species of the genesis persons: the one the society placed the home for
    /// (`MapLore::species`). In a bare world (no biosphere) what the spec says.
    pub species: Option<SpeciesId>,
    /// Sex of the head of the genesis household, a sex its species has; None = the keyed draw of
    /// the template human.
    pub head_sex: Option<Sex>,
    /// \[NEW\] Age of the head at the first instant, the one his home was drawn for. None in a bare world.
    pub head_age: Option<f64>,
    /// \[NEW\] The body the life model gives a head of a native species. None = the template.
    pub head_body: Option<BodyDraft>,
}

impl Derived {
    /// \[NEW\] The kind of the persons of this world; the template in a world without a biosphere.
    pub fn kind(&self) -> PersonKind {
        let bio = self.model.as_ref().and_then(|m| m.biosphere.as_ref());
        self.species
            .and_then(|id| bio?.species(id))
            .map_or_else(PersonKind::human, PersonKind::of)
    }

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
/// the only species it asks for is the requested one, so an address outside the tree, a species
/// the planet does not have and a planet where nobody thinks are a wrong spec; everything else is a failure of the
/// model.
fn cosmos_error(e: CosmosError) -> GenesisError {
    match e {
        CosmosError::PathTooLong(_)
        | CosmosError::BadComponent { .. }
        | CosmosError::NegativeComponent { .. }
        | CosmosError::WrongDepth { .. }
        | CosmosError::NoPlanet { .. }
        | CosmosError::NoGround
        | CosmosError::MissingSpecies(_)
        | CosmosError::NoMinds => GenesisError::Spec(e.to_string()),
        CosmosError::ForgedRef
        | CosmosError::Life(_)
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
fn home_species<'a>(
    lore: &MapLore,
    bio: &'a Biosphere,
) -> Result<&'a SpeciesProfile, GenesisError> {
    lore.species.and_then(|id| bio.species(id)).ok_or_else(|| {
        GenesisError::Sim(format!(
            "the species of the home ({:?}) is not in the biosphere",
            lore.species
        ))
    })
}

/// \[NEW\] Refuses an age nobody of the kind reaches: a wrong spec.
fn check_age(
    id: Option<SpeciesId>,
    kind: &PersonKind,
    spec: &GenesisSpec,
) -> Result<(), GenesisError> {
    let most = kind.max_age_y();
    match spec.age_years {
        Some(a) if a > most => Err(GenesisError::Spec(format!(
            "species {id:?}: age {a} is beyond its life of at most {most} years"
        ))),
        _ => Ok(()),
    }
}

/// The body of the genesis head. A native species gives one of its own bodies (a requested sex it has no body for,
/// or an age beyond its life, is a wrong spec); None = the template, whose head is drawn like every person.
fn genesis_body(
    seed: WorldSeed,
    life: &LifeService,
    p: &SpeciesProfile,
    spec: &GenesisSpec,
) -> Result<Option<BodyDraft>, GenesisError> {
    check_age(Some(p.species_id), &PersonKind::of(p), spec)?;
    if is_template(p) {
        return Ok(None);
    }
    let rng = we_core::rng::Stream::root(seed)
        .domain(DOMAIN_GENESIS)
        .sub("head.body");
    match life.genesis_body_of(p, spec, rng) {
        Ok(body) => Ok(Some(body)),
        Err(e @ CosmosError::Life(_)) => Err(GenesisError::Spec(format!(
            "species {:?}: {e}",
            p.species_id
        ))),
        // A profile that breaks its own contract is a failure of the model.
        Err(e) => Err(cosmos_error(e)),
    }
}

/// \[NEW\] What is fixed about the head before his home is drawn, and his body: the age and the sex the spec asks for, else
/// those everybody without a word for them is drawn with.
fn head_facts(
    seed: WorldSeed,
    life: &LifeService,
    p: &SpeciesProfile,
    spec: &GenesisSpec,
) -> Result<(HeadFacts, Option<BodyDraft>), GenesisError> {
    let body = genesis_body(seed, life, p, spec)?;
    let kind = PersonKind::of(p);
    let pid = we_sim::det::person_id(seed, HEAD_KEY);
    let sex = body
        .as_ref()
        .map(|b| b.sex)
        .or(spec.sex)
        .unwrap_or_else(|| kind.body_sex(we_sim::life::drawn_sex(seed, pid)));
    let age_years = spec.age_years.unwrap_or_else(|| {
        we_sim::life::contact_years(&kind, seed, pid, Relation::Acquaintance, spec.tier()).0
    });
    let facts = HeadFacts {
        age_years,
        sex,
        work_age_y: kind.years(we_sim::life::work_age_y(spec.tier())),
        partner_age_y: kind.years(MOTHER_FIRST),
    };
    Ok((facts, body))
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
        check_age(spec.species, &PersonKind::human(), spec)?;
        return Ok(Derived {
            names,
            model: None,
            society: None,
            map: None,
            home: None,
            year: 0.0,
            attempts: 0,
            prov_lang: Vec::new(),
            counts: None,
            world_spec: spec.clone(),
            species: spec.species,
            head_sex: spec.sex,
            head_age: None,
            head_body: None,
        });
    }
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: cfg.cosmos_subdiv,
        ..CosmosConfig::default()
    })
    .map(Arc::new)
    .map_err(|e| GenesisError::Cosmos(e.to_string()))?;
    let life = LifeService::new();
    // Without life: the year search asks for the biosphere of each candidate year.
    let planet = cosmos.try_genesis_world(seed, spec).map_err(cosmos_error)?;
    let model = assemble(&cosmos, &planet).map_err(cosmos_error)?;
    let society = SocietyEngine::new(names).with_targets(provider(cosmos.clone()));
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
    first_home_with(model, life, society, spec, cfg, |m, year| {
        m.with_life(life, spec, year)
    })
}

/// The first candidate year that gives a home with a country (w1 3.2 step 2). `populate_year` sets
/// the biosphere of the planet in a candidate year. A year the society cannot use is followed by
/// the next one; an error no other year can mend ends the search. The species of a planet
/// change with its life epoch, so a requested species that one year lacks may live there in the
/// next, and so may a lead species with the requested sex, age or tier when the spec names no species, and so may
/// anybody at all after a great dying: nobody is put there who did not come of the planet's own life. A spec
/// that every candidate year refuses for one of these is a wrong spec. `GenesisSpec.tech_year` is the only year
/// tried when it is given.
fn first_home_with(
    model: PlanetModel,
    life: &LifeService,
    mut society: SocietyEngine,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    populate_year: impl Fn(&mut PlanetModel, f64) -> Result<(), CosmosError>,
) -> Result<Derived, GenesisError> {
    // Shared with the oracles of the livability test, which end with each candidate year.
    let mut model = Arc::new(model);
    let years = home_years(&mut model, &mut society, spec, cfg, &populate_year)?;
    let tries = years.len() as u32;
    let seed = model.refs.seed;
    let mut last = String::from("no attempt");
    // Candidate years without the requested species or without minds, or whose lead species cannot have the requested sex, age or tier.
    let mut absent = 0;
    // The last biosphere refused for its lead species.
    let mut unfit: Option<Biosphere> = None;
    for (attempt, (year, tech)) in years.into_iter().enumerate() {
        let own = Arc::get_mut(&mut model).ok_or_else(|| {
            GenesisError::Cosmos("the planet model is still read by another year".into())
        })?;
        match populate_year(own, year) {
            Ok(()) => {}
            Err(e @ (CosmosError::MissingSpecies(_) | CosmosError::NoMinds)) => {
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
        if unfit
            .as_ref()
            .is_some_and(|b| b.species == bio.species && b.shares == bio.shares)
        {
            absent += 1;
            continue;
        }
        surround(&mut society, &model, bio, spec, cfg)?;
        // The level is the one asked for, or that of the history in this year.
        let tech = match tech {
            Some(tech) => tech,
            None => {
                let at = GenesisSpec {
                    tech_year: Some(year.floor() as i64),
                    ..spec.clone()
                };
                let homes = histories(&society, &model, bio, &at, cfg)?;
                homes.first().map_or(TechTier::Neolithic, |(_, t)| *t)
            }
        };
        let spec = &GenesisSpec {
            tech: Some(tech),
            ..spec.clone()
        };
        // [NEW] People settle only where the body model lets them live: a housed, fed adult and child of the species
        // live through the worst spells of every cell of the map, and at the home through this very year too.
        let start = Minute::from_years_ceil(year)
            .map(Instant::from_minute)
            .unwrap_or(Instant::ZERO);
        let day = we_sim::time::SiteDay::of_planet(&model.calendar, 0.0)
            .map_err(|e| GenesisError::Sim(e.to_string()))?;
        // The bodies of the test live in the gravity and the air of this planet.
        let mut probe = WorldOracles::bare();
        probe.model = Some(Arc::clone(&model));
        probe.cfg = cfg.sim.clone();
        // The climate alone: the schedule needs the map of the countries, which this search is about to make. A
        // home is chosen by its climate, not by the veil of one year.
        probe.weather = Some(Arc::new(we_sim::EngineWeather::from_model(
            &model,
            Epoch::new(start),
        )));
        // Everything the climate, the food and the home test of this year are made of.
        let print = (seed, spec, cfg, year).try_fingerprint().ok();
        let year_days = model.calendar.days_per_year;
        let days = if year_days.is_finite() {
            // Whole years, for the worst season may be the last, and as many as make up a standard year: the bodies wear and
            // fall ill by their own time, not by the year of the planet.
            let years = (365.25 / model.conditions.year_days).ceil().max(1.0);
            (years * year_days).ceil().clamp(1.0, YEAR_DAYS_MOST) as u32
        } else {
            cfg.sim.max_catchup_days.max(1)
        };
        let sea = model.conditions.sea_level();
        let kind_of = |p: &SpeciesProfile| PersonKind::of(p).in_air(sea.o2_bar, sea.pressure_bar);
        let lived = |p: &SpeciesProfile, lat: f64, lon: f64| {
            let live = || {
                let kind = kind_of(p);
                let land = land_of(&model.planet, lat, lon);
                let wood = we_sim::daily::livable::wood_share(&kind, &sea, &land);
                we_sim::daily::lived_days(&probe, &kind, lat, lon, day.len, start, days, wood)
            };
            match print {
                Some(print) => we_core::kept::kept("home", &(print, p, lat, lon), live),
                None => live(),
            }
        };
        let water =
            |lat: f64, lon: f64| crate::surround::hydro_of(&model.planet, lat, lon).is_some();
        let test = HomeTest {
            days,
            lived: &lived,
            water: &water,
        };
        // The society asks for the head of the species it takes; why one was refused comes back beside its answer.
        let refused: RefCell<Option<GenesisError>> = RefCell::new(None);
        let facts: Cell<Option<HeadFacts>> = Cell::new(None);
        let body: RefCell<Option<BodyDraft>> = RefCell::new(None);
        let head = |p: &SpeciesProfile| match head_facts(seed, life, p, spec) {
            Ok((f, b)) => {
                facts.set(Some(f));
                *body.borrow_mut() = b;
                Ok(f)
            }
            Err(e) => {
                let text = e.to_string();
                *refused.borrow_mut() = Some(e);
                Err(text)
            }
        };
        let world = SocietyWorld {
            planet: &*model.surface,
            conditions: &model.conditions,
            biosphere: bio,
            tech: &cfg.tech,
        };
        match society.genesis_home(&world, spec, CosmicYear(year), &head, Some(&test)) {
            Ok((map, home, lore)) => {
                let in_country = map
                    .settlements
                    .iter()
                    .find(|s| s.settlement_id == home.city_id)
                    .is_some_and(|s| s.country_id.is_some());
                let pop = we_contracts::consistency::population_errors(&map);
                if in_country && pop.is_empty() && home.check().is_ok() {
                    let species = Some(home_species(&lore, bio)?.species_id);
                    let counts = GenesisCounts::of(&map, &lore);
                    // The society engine records reasons for every settlement of the map, so a home missing
                    // there is a broken map, not a site without tags.
                    if !counts.reasons.contains_key(&home.city_id) {
                        return Err(GenesisError::Sim(format!(
                            "home settlement {:?} has no site reasons in the map lore",
                            home.city_id
                        )));
                    }
                    let head = facts.get().ok_or_else(|| {
                        GenesisError::Sim("a home was drawn without its head".into())
                    })?;
                    return Ok(Derived {
                        names: society.names().clone(),
                        model: Some(Arc::clone(&model)),
                        society: Some(Arc::new(society)),
                        map: Some(Arc::new(map)),
                        home: Some(home),
                        year,
                        attempts: attempt as u32 + 1,
                        prov_lang: lore.prov_lang,
                        counts: Some(Arc::new(counts)),
                        world_spec: GenesisSpec {
                            species,
                            ..spec.clone()
                        },
                        species,
                        head_sex: Some(head.sex),
                        head_age: Some(head.age_years),
                        head_body: body.take(),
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
            Err(SocietyFault::Head(_)) => match refused.take() {
                // Only the lead species of this life epoch lacks the sex or the age.
                Some(GenesisError::Spec(e)) if spec.wanted_species().is_none() => {
                    absent += 1;
                    last = e;
                    unfit = Some(bio.clone());
                }
                Some(e) => return Err(e),
                None => return Err(GenesisError::Sim("a refused head without a reason".into())),
            },
            // The species has no fire in any year of its life epoch.
            Err(e @ SocietyFault::TechByFire { .. }) => {
                absent += 1;
                last = e.to_string();
                unfit = Some(bio.clone());
            }
            Err(e) => last = e.to_string(),
        }
    }
    if let Some(y) = spec.tech_year {
        return Err(GenesisError::Spec(format!("tech_year {y}: {last}")));
    }
    if absent == tries {
        return Err(GenesisError::Spec(format!(
            "none of {tries} candidate years has the requested species, sex, age or tier: {last}"
        )));
    }
    Err(GenesisError::NoSuitablePlace { tries, last })
}

/// \[NEW\] Tell the society of the food, the climate and the ages of the planet under its life of now. Years of one epoch of
/// life have the same.
fn surround(
    society: &mut SocietyEngine,
    model: &PlanetModel,
    bio: &Biosphere,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
) -> Result<(), GenesisError> {
    let life = (bio.epoch, &bio.species, &bio.shares);
    let print = (model.refs.seed, spec, cfg, life).try_fingerprint().ok();
    if print.is_some_and(|p| society.knows(p)) {
        return Ok(());
    }
    let day = we_sim::time::SiteDay::of_planet(&model.calendar, 0.0)
        .map_err(|e| GenesisError::Sim(e.to_string()))?;
    let sea = model.conditions.sea_level();
    let kind_of = |p: &SpeciesProfile| PersonKind::of(p).in_air(sea.o2_bar, sea.pressure_bar);
    let food = Arc::new(food::PlanetFood::new(
        Arc::clone(&model.planet),
        model.plants.clone(),
        model.animals.clone(),
        &bio.species,
    ));
    // It holds the weather, not the model: the next candidate year changes the model.
    let climate = we_sim::daily::livable::Livable::new(
        model.weather.clone(),
        sea,
        cfg.sim.clone(),
        day.len,
        bio.species
            .iter()
            .map(|p| (p.species_id, (kind_of(p), p.maturity_y)))
            .collect(),
        Box::new({
            let planet = Arc::clone(&model.planet);
            move |lat, lon| land_of(&planet, lat, lon)
        }),
    );
    // Only a history asks what the planet did to those before.
    let ages = if cfg.tech.is_of_history() {
        let make = || ages::ages_of(model, bio, &*food);
        let ages = match print {
            Some(print) => we_core::kept::try_kept("ages", &print, make),
            None => make(),
        };
        ages.map_err(GenesisError::Cosmos)?
    } else {
        Ages::default()
    };
    society.surround(Around {
        climate: Some(Arc::new(climate)),
        food: Some(food),
        ages: Arc::new(ages),
        print,
    });
    Ok(())
}

/// \[NEW\] The years a home is looked for in, with the level to be found there. Without a level asked for
/// (`ChronicleConfig::lived`) they are years of the history of those who live on the planet when it is known; the planet itself
/// hardly changes over that history.
fn home_years(
    model: &mut Arc<PlanetModel>,
    society: &mut SocietyEngine,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    populate_year: &impl Fn(&mut PlanetModel, f64) -> Result<(), CosmosError>,
) -> Result<Vec<(f64, Option<TechTier>)>, GenesisError> {
    let years = |model: &PlanetModel, tech| {
        let years = candidate_years(model, spec, cfg)?;
        Ok(years.into_iter().map(|y| (y, tech)).collect())
    };
    if !cfg.tech.is_of_history() {
        return years(model, Some(spec.tier()));
    }
    let homes = we_core::kept::try_kept("lived years", &(model.refs.seed, spec, cfg), || {
        lived_homes(model, society, spec, cfg, populate_year)
    })?;
    let homes = homes.filter(|h| !h.is_empty());
    match homes {
        Some(homes) => Ok(homes.into_iter().map(|(y, t)| (y, Some(t))).collect()),
        // Nobody asked for the default level: without a history each year has its own.
        None => years(model, spec.tech),
    }
}

/// None = nobody lives there when the planet is known.
fn lived_homes(
    model: &mut Arc<PlanetModel>,
    society: &mut SocietyEngine,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    populate_year: &impl Fn(&mut PlanetModel, f64) -> Result<(), CosmosError>,
) -> Result<Option<Vec<(f64, TechTier)>>, GenesisError> {
    let known = match spec.tech_year {
        Some(_) => candidate_years(model, spec, cfg)?[0],
        None => model.window.snapshot,
    };
    let own = Arc::get_mut(model)
        .ok_or_else(|| GenesisError::Cosmos("the planet model is still read".into()))?;
    match populate_year(own, known) {
        Ok(()) => {}
        Err(CosmosError::MissingSpecies(_) | CosmosError::NoMinds) => return Ok(None),
        Err(e) => return Err(cosmos_error(e)),
    }
    let Some(biosphere) = model.biosphere.as_ref() else {
        return Ok(None);
    };
    // Their history is that of the land that feeds them and of the planet that strikes them.
    surround(society, model, biosphere, spec, cfg)?;
    histories(society, model, biosphere, spec, cfg).map(Some)
}

/// \[NEW\] The years of homes the society finds in the history of its people, or the level of the year the spec names.
fn histories(
    society: &SocietyEngine,
    model: &PlanetModel,
    biosphere: &Biosphere,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
) -> Result<Vec<(f64, TechTier)>, GenesisError> {
    let world = SocietyWorld {
        planet: &*model.surface,
        conditions: &model.conditions,
        biosphere,
        tech: &cfg.tech,
    };
    let homes = society
        .lived_homes(&world, spec, cfg.first_tries)
        .map_err(|e| match e {
            SocietyFault::Gift(_) => GenesisError::Config(e.to_string()),
            _ => GenesisError::Cosmos(e.to_string()),
        })?;
    Ok(homes.into_iter().map(|(y, t)| (y as f64, t)).collect())
}

/// \[NEW\] The years a home is looked for in, in order: the one the spec names, or one per block. A named year in which the
/// planet is not known yet or has no minds is a wrong spec.
fn candidate_years(
    model: &PlanetModel,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
) -> Result<Vec<f64>, GenesisError> {
    let snapshot = model.window.snapshot;
    let Some(y) = spec.tech_year else {
        let base = first_year(snapshot, cfg.block_years, cfg.first_block_year);
        return Ok((0..cfg.first_tries)
            .map(|a| base + f64::from(a) * cfg.block_years as f64)
            .collect());
    };
    let (year, c) = (y as f64, &model.conditions);
    if year < snapshot {
        return Err(GenesisError::Spec(format!(
            "tech_year {y}: the planet is known from year {} on",
            snapshot.ceil()
        )));
    }
    if c.minds_from.is_some_and(|m| year < m.0) || c.life_until.is_some_and(|u| year > u.0) {
        return Err(GenesisError::Spec(format!(
            "tech_year {y}: no minds live on the planet in that year"
        )));
    }
    Ok(vec![year])
}

/// \[NEW\] Constant weather of a bare world.
pub struct ConstWeather(pub WeatherSample);

impl WeatherOracle for ConstWeather {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
        Some(self.0)
    }
    /// One row without an end. It has no beginning to tell either, so it is given from the instant asked.
    fn air_row(&self, _lat: f64, _lon: f64, at: Instant) -> Option<AirRow> {
        self.0.air_c.is_finite().then_some(AirRow {
            air_c: self.0.air_c,
            from: at,
            until: None,
        })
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
///
/// \[NEW\] The map history ends with the home year; from then on the people of a settlement are those the simulator counts
/// (`PolityQuery::settlement_people`), and those of a country are the people of its settlements. The simulator steps one year at a time, each with its input:
/// the harvest under the weather and the cataclysms of the world, the dead and the driven out, and the battles and fines
/// the running world has told of (`hear`).
///
/// Every refusal says why (`PolityUnavailable`), a fault of the society included, and the caller records
/// it in a gap. The owner of a settlement (`site_polity`) is a country of the same
/// year's map, so `facts` knows it unless its capital is such a one.
pub struct MapPolity {
    pub society: Arc<SocietyEngine>,
    pub model: Arc<PlanetModel>,
    /// `Derived.world_spec`: it names the species of the home.
    pub spec: GenesisSpec,
    /// `WorldConfig.tech` of the world.
    pub tech: TechConfig,
    pub home_year: f64,
    cache: Mutex<BTreeMap<i64, Result<Arc<GenesisCounts>, PolityUnavailable>>>,
    /// The running polity simulator; `Err` = it cannot be built for this world (not retried, the
    /// build is a pure function of the derived inputs).
    run: Mutex<Option<Result<Box<dyn PolityQuery>, PolityUnavailable>>>,
    /// The answers given for the last asked years.
    answers: Mutex<BTreeMap<i64, YearAnswers>>,
    /// \[NEW\] What the simulator asks the rest of the world for.
    around: Surroundings,
    /// \[NEW\] The land of every province; None until the first year is stepped.
    lands: Mutex<Option<Arc<Vec<Land>>>>,
    /// \[NEW\] The rows of the running world last heard.
    heard: Mutex<BTreeMap<i64, we_sim::polity::OutsideYear>>,
}

/// \[NEW\] The parts of the world around the countries: who names things, the weather of the land and the disasters.
#[derive(Clone)]
pub struct Surroundings {
    pub names: Arc<NameService>,
    pub weather: Arc<dyn WeatherOracle>,
    pub cataclysm: Option<Arc<we_hazards::cataclysm::CataclysmWorld>>,
    pub epoch: Epoch,
}

/// \[NEW\] The land of a province: its main settlement and the climate there. `usual` = the share of the crop lost to
/// drought in a mean year.
struct Land {
    id: u32,
    lat: f64,
    lon: f64,
    t_mean_c: f64,
    precip_mm_y: f64,
    usual: f64,
}

/// \[NEW\] Years before the home year a usual harvest is the mean of: a climate normal is a mean over 30 years (WMO).
const USUAL_YEARS: i64 = 30;
/// \[NEW\] Where in the year its droughts are read: one month in each quarter; the drought index of a month covers the
/// three months up to it.
const SEASONS: [f64; 4] = [2.5 / 12.0, 5.5 / 12.0, 8.5 / 12.0, 11.5 / 12.0];
/// \[NEW\] Keys of the rulers and houses of the simulator in the name service: they are not persons or families of the
/// world and must not share their keys.
const FIGURE_KEY: u64 = 1 << 63;

/// What `MapPolity` answered about one year: the facts by map country and what is known of each settlement.
#[derive(Default)]
struct YearAnswers {
    facts: BTreeMap<PolityId, Result<PolityFacts, PolityUnavailable>>,
    guards: BTreeMap<SiteId, Result<u64, PolityUnavailable>>,
    grain: BTreeMap<SiteId, Result<f64, PolityUnavailable>>,
    people: BTreeMap<SiteId, Result<we_contracts::polity::SitePeople, PolityUnavailable>>,
    societies: BTreeMap<SiteId, Result<SiteSociety, PolityUnavailable>>,
    site_years: BTreeMap<SiteId, Result<we_sim::oracles::SiteYear, PolityUnavailable>>,
}

/// \[NEW\] The most local days the bodies of the home test live through.
const YEAR_DAYS_MOST: f64 = 4000.0;

/// \[NEW\] What the ground of a point says of the wood people can burn there.
fn land_of(planet: &we_planet::Planet, lat: f64, lon: f64) -> we_sim::daily::livable::Land {
    let here = planet.sample(lat, lon);
    let t_month_c = (planet.cell(here.owner)).map_or([here.t_mean_c; 12], |c| c.t_month_c);
    we_sim::daily::livable::Land {
        npp_g_m2_y: here.npp_g_m2_y,
        climate: we_environ::dwelling::DwellingClimate {
            t_mean_c: Some(here.t_mean_c),
            t_cold_c: Some(t_month_c.iter().copied().fold(f64::INFINITY, f64::min)),
            precip_mm: Some(here.precip_mm),
            biome: Some(here.biome),
            slope_deg: None,
        },
        t_month_c,
    }
}

/// \[NEW\] Years `MapPolity` keeps its answers for: a fold asks for the year that ends and the one that begins.
const ANSWER_YEARS: usize = 2;

impl YearAnswers {
    /// The answers of `year`; the oldest year makes room for a new one.
    fn of(kept: &mut BTreeMap<i64, YearAnswers>, year: i64) -> &mut YearAnswers {
        if !kept.contains_key(&year) {
            while kept.len() >= ANSWER_YEARS {
                kept.pop_first();
            }
        }
        kept.entry(year).or_default()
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

/// \[NEW\] Natural key of the head of the genesis household, and what the keys of the people of his home start with.
const HEAD_KEY: &str = "genesis.head";
const KIN_KEY: &str = "genesis.kin.";

/// RNG domain of the genesis household draws \[NEW\].
pub const DOMAIN_GENESIS: we_core::rng::Domain = we_core::rng::Domain("world.genesis");

/// The tables of the households from the industrial level on; before it they are lived (`lived`).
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
/// Children at home are younger than this; grown children have left the household. This age, like all the others here,
/// is in human years and is read through the kind of the species (`PersonKind::years`).
pub const CHILD_LEAVES: f64 = 18.0;
/// \[NEW\] A head younger than this lives with his parents, human years \[unverified\].
const LEAVES_PARENTS_Y: f64 = 25.0;

/// Where the jobs of the households of a settlement come from: the F.5 job rows open there (tech tier, size rank, share
/// of the townspeople, site reasons, the ground within a daily walk).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct JobPlace {
    pub tier: u8,
    pub rank: usize,
    /// Share of the households that live in the town part, 0..=1.
    pub urban_share: f64,
    /// The reasons that open a trade here (`we_society::household::open_reasons`).
    pub reasons: Vec<we_society::geo::Reason>,
    pub ground: BTreeSet<Ground>,
}

/// \[NEW\] Households materialised on each side of an observed household on the roster (owner
/// decision 10: lazy residents near observed agents) \[unverified\]: about 50 persons around the
/// genesis household, about 100 around a controlled resident.
pub const RESIDENT_WINDOW: u32 = 16;
/// \[NEW\] \[unverified\] The same around a relative who lives in another settlement: about 12 persons.
pub const KIN_WINDOW: u32 = 4;
/// \[NEW\] \[unverified\] Least number of persons asked for in a settlement other than the home.
pub const SURROUND_PERSONS: u32 = 16;

/// One household of the resident roster: how many persons were still to be placed when it was
/// drawn (the last household is cut to fit) and how many it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RosterHousehold {
    pub left: u32,
    pub size: u32,
}

/// \[NEW\] (goldens:G6) Who fills one settlement since when: everything the roster is drawn from, so a load gives the same
/// roster. Generation 0 are the residents of genesis (natural keys `genesis.hh.<k>.*`). After a skip that outlives them
/// the settlement is filled again by generation g > 0 (natural keys `gen.<g>.hh.<k>.*`): other people from draws of
/// their own, by the same rules. In a settlement other than the home the keys name it: `genesis.at.<cell>-<nth>.hh.<k>.*`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RosterEpoch {
    pub site: SiteId,
    /// Is it the home settlement of the world?
    pub home: bool,
    pub generation: u32,
    /// The instant the ages of this generation are drawn for.
    pub at: Instant,
    /// Persons who live in the settlement apart from this generation; its households start after them.
    pub base: u32,
    /// Persons the settlement is filled up to: never more than its people.
    pub want: u32,
    pub place: JobPlace,
    /// People by species, those who live on land only; one species is drawn per household.
    pub species: Vec<SpeciesCount>,
    /// The species where none is counted (bare world).
    pub lead: Option<SpeciesId>,
    /// Food stock of the country at `at`, months: the residents grew up with it. None = unknown.
    pub food_months: Option<f64>,
}

/// \[NEW\] The statistical roster of one settlement (owner decision 10, w1 8.5): the
/// households that fill it up to the asked number of persons, as a pure function of the seed.
/// Household `i` is materialised (its persons are added to the world state, by the natural keys of
/// its generation, see [`RosterEpoch`]) only when it is near an observed agent; until then it costs
/// nothing and is simulated by nobody. Never serialized: re-derived from the seed and the epoch, which is all a save
/// has to keep; which households are materialised is read from the world state.
#[derive(Clone, Debug, PartialEq)]
pub struct Roster {
    /// Which generation of residents this is.
    pub epoch: RosterEpoch,
    /// The F.5 job rows open here with their weights: in the country (0) and in the town part (1).
    pub jobs: [Vec<(&'static JobSpec, f64)>; 2],
    /// The kind of every species a household here can be of.
    kinds: BTreeMap<Option<SpeciesId>, PersonKind>,
    pub households: Vec<RosterHousehold>,
    seed: WorldSeed,
    /// The generations they come from, before the industrial level.
    lived: lived::Lived,
}

#[cfg(test)]
mod tests;

mod ages;

mod food;

mod oracle_bundle;
pub use oracle_bundle::*;

mod lived;

mod populate;
pub use populate::*;

#[cfg(test)]
mod const_weather_tests {
    use super::*;

    #[test]
    fn constant_weather_is_one_row_without_an_end() {
        let bare = EngineConfig::bare()
            .bare_weather
            .expect("the weather of a bare world");
        let w = ConstWeather(WeatherSample {
            air_c: -7.3,
            ..bare
        });
        for at in [
            Instant::ZERO,
            Instant::at_minute(-24),
            Instant::at_minute(1_000_000),
        ] {
            let row = w.air_row(45.0, 10.0, at).expect("row");
            assert_eq!(
                row,
                AirRow {
                    air_c: -7.3,
                    from: at,
                    until: None
                }
            );
            assert_eq!(
                w.at(45.0, 10.0, at).expect("sample").air_c.to_bits(),
                row.air_c.to_bits()
            );
        }
        for air_c in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                ConstWeather(WeatherSample { air_c, ..bare }).air_row(45.0, 10.0, Instant::ZERO),
                None
            );
        }
    }
}
