use super::*;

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
            let counts = self.society.genesis_counts(
                &w,
                &self.spec,
                CosmicYear(self.home_year),
                CosmicYear(year as f64),
            )?;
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
    pub(in super::super) fn world(&self) -> Result<SocietyWorld<'_>, PolityUnavailable> {
        let biosphere = self
            .model
            .biosphere
            .as_ref()
            .ok_or(PolityUnavailable::NoBiosphere)?;
        Ok(SocietyWorld {
            planet: &*self.model.surface,
            conditions: &self.model.conditions,
            biosphere,
            tech: &self.tech,
        })
    }

    /// Refuses the years before the home year.
    pub(in super::super) fn since_home(&self, year: i64) -> Result<(), PolityUnavailable> {
        if year < self.home_year.floor() as i64 {
            return Err(PolityUnavailable::BeforeHome);
        }
        Ok(())
    }

    /// Asks the polity simulator, run to `year`, which is not before the home year. It runs only forward, so
    /// a year before the last asked one starts it anew.
    pub(in super::super) fn in_year<T>(
        &self,
        year: i64,
        ask: impl FnOnce(&dyn PolityQuery) -> Result<T, PolityUnavailable>,
    ) -> Result<T, PolityUnavailable> {
        let mut run = lock(&self.run);
        if run
            .as_ref()
            .is_some_and(|r| r.as_ref().is_ok_and(|w| w.year() > year))
        {
            *run = None;
        }
        let built = run.get_or_insert_with(|| {
            let w = self.world()?;
            Ok(self
                .society
                .genesis_polity(&w, &self.spec, CosmicYear(self.home_year))?)
        });
        let w = built.as_mut().map_err(|why| why.clone())?;
        if w.year() < year {
            w.advance((year - w.year()) as f64)?;
        }
        ask(&**w)
    }

    /// The facts of map country `polity` in `year`, from the polity simulator run to that year.
    pub(in super::super) fn facts_from_sim(
        &self,
        map: &GenesisCounts,
        polity: PolityId,
        year: i64,
    ) -> Result<PolityFacts, PolityUnavailable> {
        let c = map
            .countries
            .iter()
            .find(|c| c.country_id == polity)
            .ok_or(PolityUnavailable::NotOnMap)?;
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

pub(in super::super) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

impl PolityOracle for MapPolity {
    fn facts(&self, polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable> {
        self.since_home(year)?;
        if let Some(hit) = YearAnswers::of(&mut lock(&self.answers), year)
            .facts
            .get(&polity)
        {
            return hit.clone();
        }
        let got = self
            .counts_at(year)
            .and_then(|map| self.facts_from_sim(&map, polity, year));
        YearAnswers::of(&mut lock(&self.answers), year)
            .facts
            .insert(polity, got.clone());
        got
    }
    fn site_guard(&self, site: SiteId, year: i64) -> Result<u64, PolityUnavailable> {
        self.since_home(year)?;
        if let Some(hit) = YearAnswers::of(&mut lock(&self.answers), year)
            .guards
            .get(&site)
        {
            return hit.clone();
        }
        let got = self.in_year(year, |w| Ok(w.settlement_guard(site)?));
        YearAnswers::of(&mut lock(&self.answers), year)
            .guards
            .insert(site, got.clone());
        got
    }
    fn site_polity(&self, site: SiteId, year: i64) -> Result<Option<PolityId>, PolityUnavailable> {
        self.since_home(year)?;
        Ok(self.counts_at(year)?.owners.get(&site).copied())
    }
    /// A place the map of the year counts nobody in is empty.
    fn site_people(&self, site: SiteId, year: i64) -> Result<Option<u64>, PolityUnavailable> {
        self.since_home(year)?;
        Ok(Some(
            self.counts_at(year)?
                .people
                .get(&site)
                .copied()
                .unwrap_or(0),
        ))
    }
}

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
pub(in super::super) fn cataclysm_world(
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
            let world = SocietyWorld {
                planet: &*model.surface,
                conditions: &model.conditions,
                biosphere: bio,
                tech: world_tech,
            };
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

pub(in super::super) fn relation_of(key: &str) -> Relation {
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

pub(in super::super) fn add(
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

/// Site reasons of the home settlement in the map lore. The society engine records reasons for
/// every settlement of the map, so a home missing there is a broken map, not a site without tags.
pub fn home_reasons(
    lore: &MapLore,
    home: SiteId,
) -> Result<Vec<we_society::geo::Reason>, GenesisError> {
    lore.site_reasons.get(&home).cloned().ok_or_else(|| {
        GenesisError::Sim(format!(
            "home settlement {home:?} has no site reasons in the map lore"
        ))
    })
}

/// A head age from `u` in [0, 1): the inverse of the linear-falling density on
/// [`HEAD_AGE_MIN`, `HEAD_AGE_MAX`].
pub fn head_age(u: f64) -> f64 {
    HEAD_AGE_MAX - (HEAD_AGE_MAX - HEAD_AGE_MIN) * (1.0 - u.clamp(0.0, 1.0)).sqrt()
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
    pub(in super::super) fn key_prefix(&self) -> String {
        match self.epoch.generation {
            0 => "genesis.hh.".to_string(),
            g => format!("gen.{g}.hh."),
        }
    }

    /// The draws of household `k` of this generation.
    pub(in super::super) fn stream(&self, k: u32) -> we_core::rng::Stream {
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
}
