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
                    let home_reasons = home_reasons(&lore, home.city_id)?;
                    return Ok(Derived {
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

/// The political map by calendar year as the polity oracle (w1 3.5.1, 3.22.1): the same genesis
/// history read at another year. Only what the map carries is reported: population; army, wars,
/// allies and guards are not on the map and stay at their empty values (requests/we-world.md).
pub struct MapPolity {
    pub society: Arc<SocietyEngine>,
    pub model: Arc<PlanetModel>,
    pub spec: GenesisSpec,
    pub home_year: f64,
    cache: Mutex<BTreeMap<i64, Option<Arc<PoliticalMap>>>>,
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
        }
    }

    /// The map of a timeline year; None when the history cannot be read there.
    pub fn map_at(&self, year: i64) -> Option<Arc<PoliticalMap>> {
        let mut cache = match self.cache.lock() {
            Ok(c) => c,
            Err(p) => p.into_inner(),
        };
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

impl PolityOracle for MapPolity {
    fn facts(&self, polity: PolityId, year: i64) -> Option<PolityFacts> {
        let map = self.map_at(year)?;
        let c = map.countries.iter().find(|c| c.country_id == polity)?;
        Some(PolityFacts {
            polity,
            population: c.population,
            army: 0,
            wars: Default::default(),
            allies: Default::default(),
            conscription: we_contracts::world_acts::LevyWay::Levy,
            guard: 0,
            law: None,
            food_months: None,
        })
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
            // Plain-number planet input of the cataclysm schedule (ARCHITECTURE.md C1), through
            // the typed adapter of we-hazards (requests/we-world.md 8).
            let input = we_hazards::cataclysm::PlanetInput::from(&model.cataclysm_planet(0.0));            match we_hazards::cataclysm::CataclysmWorld::new(seed.0, input, Vec::new(), Vec::new()) {
                Ok(w) => or.cataclysm = Some(Arc::new(w)),
                Err(e) => gaps.push(format!("world.cataclysm.input:{e}")),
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

/// \[NEW\] Fills the home settlement up to `want` persons with whole households: a working
/// head, usually a partner, children and sometimes a parent of the head. Every draw is keyed by
/// the household number, so the same seed gives the same people.
fn add_households(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    want: u32,
    species: Option<we_contracts::keys::SpeciesId>,
    place: &JobPlace,
    events: &mut Vec<SimEvent>,
) -> Result<(), GenesisError> {
    use we_contracts::scales::Sex;
    // Jobs of the settlement from the household pack of the society model (the same table and
    // weights the first household's occupation comes from).
    let rows = we_society::household::HouseholdPack::builtin().job_rows(place.tier, place.rank, place.in_town, &place.reasons);
    let job = |u: f64| -> Result<String, GenesisError> {
        we_society::household::weighted(&rows, u)
            .map(|j| j.occupation.clone())
            .ok_or_else(|| GenesisError::Sim(format!("no household job at tech tier {}", place.tier)))
    };
    let children_work = usize::from(place.tier) < we_contracts::genesis::TechTier::Industrial.index();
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
        let head_age = head_age(s.unit("age"));
        let head_occ = job(s.unit("occ"))?;
        let mut init = PersonInit::new(format!("{key}.head"), site);
        init.relation = Some(Relation::Head);
        init.species = species;
        init.sex = Some(head_sex);
        init.age = Some(head_age);
        init.occupation = Some(head_occ.clone());
        let hid = add(st, or, init, events)?;
        left -= 1;
        if left > 0 && s.unit("partnered") < HH_PARTNERED {
            let age = (head_age + 10.0 * (s.unit("partner_age") - 0.5)).clamp(MOTHER_FIRST, HH_MAX_AGE);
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
                init.occupation = Some(job(s.unit("partner_occ"))?);
            }
            add(st, or, init, events)?;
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
                init.head = Some(hid);
                init.species = species;
                let age = (lo + (hi - lo) * c.unit("age")).max(0.1);
                init.age = Some(age);
                if children_work && age >= CHILD_WORK_AGE {
                    init.occupation = Some(head_occ.clone());
                }
                add(st, or, init, events)?;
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
            init.head = Some(hid);
            init.species = species;
            init.age = Some(elder_age);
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
    let (home_site, head, place) = match (&d.model, &d.map, &d.home) {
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
            let home_urban = map
                .settlements
                .iter()
                .find(|s| s.settlement_id == home.city_id)
                .map_or(0, |s| s.urban);
            let place = JobPlace {
                tier: map.tech.index() as u8,
                rank: we_society::tech::tier_of(home_urban).rank(),
                in_town: home_state.urban,
                reasons: d.home_reasons.clone(),
            };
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
            (home.city_id, head, place)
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
            let place = JobPlace {
                tier: spec.tech.index() as u8,
                rank: 0,
                in_town: false,
                reasons: Vec::new(),
            };
            (BARE_SITE, head, place)
        }
    };
    // Further residents of the home settlement, materialised from natural keys (w1 3.16) as
    // whole households ([NEW], owner decision 10: one Active settlement around the first persons).
    add_households(&mut st, or, home_site, want, spec.species, &place, &mut events)?;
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

    fn bare_households(persons: u32) -> WorldState {
        let cfg = EngineConfig::bare();
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = persons;
        let seed = WorldSeed(1234);
        let d = derive(seed, &spec, &cfg).unwrap();
        let (or, _) = oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        populate(seed, &spec, &cfg, &d, &or).unwrap().0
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
        add_households(&mut st, &or, BARE_SITE, want, None, place, &mut Vec::new()).unwrap();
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
