//! Builds the read-only oracles of a derived world: the countries of each year, the tech epochs and the cataclysm schedule.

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
    pub(super) fn world(&self) -> Result<SocietyWorld<'_>, PolityUnavailable> {
        let biosphere = self.model.biosphere.as_ref().ok_or(PolityUnavailable::NoBiosphere)?;
        Ok(SocietyWorld { planet: &*self.model.surface, conditions: &self.model.conditions, biosphere, tech: &self.tech })
    }

    /// Refuses the years before the home year.
    pub(super) fn since_home(&self, year: i64) -> Result<(), PolityUnavailable> {
        if year < self.home_year.floor() as i64 {
            return Err(PolityUnavailable::BeforeHome);
        }
        Ok(())
    }

    /// Asks the polity simulator, run to `year`, which is not before the home year. It runs only forward, so
    /// a year before the last asked one starts it anew.
    pub(super) fn in_year<T>(&self, year: i64, ask: impl FnOnce(&dyn PolityQuery) -> Result<T, PolityUnavailable>) -> Result<T, PolityUnavailable> {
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
    pub(super) fn facts_from_sim(&self, map: &GenesisCounts, polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable> {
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

pub(super) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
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

/// Diameters the impact law of a planet is fitted at, km: they lie inside the bands of the impact tiers
/// (0.02 to 30 km), where the counts of the small bodies are close to one power law.
pub(super) const IMPACT_FIT_KM: (f64, f64) = (0.1, 10.0);

/// The impacts on this planet by the orbits of its own system (`PlanetModel::impacts_per_year`), as the power law
/// N(>D) per year of the impact tiers. The tiers multiply by the area of the planet over that of the Earth
/// (`RateInjection::impact`), and the rate is already that of the whole planet, so `area` is taken out here.
pub(super) fn impact_law(model: &we_cosmos::PlanetModel, area: f64) -> Result<we_hazards::cataclysm::PowerLaw, String> {
    let at = |d_km: f64| model.impacts_per_year(d_km, 0.0).map_err(|e| e.to_string());
    let (small, big) = IMPACT_FIT_KM;
    let (n, m) = (at(small)?, at(big)?);
    if !(n.is_finite() && n > m && m > 0.0 && area > 0.0) {
        return Err(format!("no power law through {n} and {m} impacts a year"));
    }
    let slope = we_core::math::ln(n / m) / we_core::math::ln(big / small);
    Ok(we_hazards::cataclysm::PowerLaw { coeff: n * we_core::math::powf(small, slope) / area, slope })
}

/// What the cataclysm tiers do not know of this planet: its volcanism, the distance to its star (flares
/// thin out with the square; the activity of the star is in the input already) and the impacts of its
/// system at the snapshot. What is unknown is a gap.
pub(super) fn cataclysm_rates(
    model: &we_cosmos::PlanetModel,
    input: &we_hazards::cataclysm::PlanetInput,
    gaps: &mut Vec<String>,
) -> we_hazards::cataclysm::RateInjection {
    let impact = impact_law(model, input.area()).map_err(|e| gaps.push(format!("world.cataclysm.impact:{e}"))).ok();
    let mut known = |x: f64, ok: bool, code: &str| {
        if !ok {
            gaps.push(format!("world.cataclysm.{code}:{x}"));
        }
        ok.then_some(x)
    };
    let volcano = input.volcanism_index;
    let volcano_factor = known(volcano, volcano.is_finite() && volcano >= 0.0, "volcanism");
    let a = input.a_au;
    let flare_factor = known(a, a.is_finite() && a > 0.0, "distance").map(|a| 1.0 / (a * a));
    we_hazards::cataclysm::RateInjection { impact, flare_factor, volcano_factor, ..Default::default() }
}

/// The cataclysm schedule of a planet world (ARCHITECTURE.md C1): the plain-number planet input
/// through the typed adapter of we-hazards (requests/we-world.md 8), its regions peopled from the
/// genesis map (REQ-COSMOS-10), and the tech epochs of the society's timeline under `world_tech`,
/// the `WorldConfig.tech` (`Society::genesis_tech`, stubs:S16). What cannot be filled is a gap.
pub(super) fn cataclysm_world(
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
    if model.origin != we_cosmos::Origin::Earth {
        // How far the ice of a planet answers its orbit is known for the Earth only: no ice ages elsewhere.
        gaps.push("world.cataclysm.glacial:the response of the ice to the orbit is known for the Earth only".to_string());
    }
    let rates = cataclysm_rates(model, &input, gaps);
    let options = we_hazards::cataclysm::WorldOptions { rates, ..Default::default() };
    match we_hazards::cataclysm::CataclysmWorld::with_options(seed.0, input, tech, Vec::new(), options) {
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
    or.bare = cfg.bare_place;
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

