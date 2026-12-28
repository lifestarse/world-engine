//! Builds the read-only oracles of a derived world: the countries of each year, the journeys on the map, the tech epochs and
//! the cataclysm schedule.

use super::*;
use we_contracts::polity::{PolityCard, PolityYearInput, ProvinceInput, WarInput};
use we_contracts::world::Trip;
use we_core::time::{Span, MINUTES_PER_YEAR};
use we_hazards::cataclysm::YearShock;
use we_names::{LanguageId, NameKey, NameKind, NameRequest};
use we_sim::oracles::{RulerFacts, SiteSeat, SiteYear, StateFacts, TripOracle, TripUnavailable};
use we_sim::polity::OutsideYear;

/// The first instant of a calendar year.
fn year_start(year: i64) -> Instant {
    Instant::at_minute(year.saturating_mul(MINUTES_PER_YEAR))
}

/// Yield against the usual one after a loss: the land the simulator counts on is that of a usual year.
fn yield_of(loss: f64, usual: f64) -> f64 {
    if usual < 1.0 {
        (1.0 - loss) / (1.0 - usual)
    } else {
        1.0
    }
}

impl MapPolity {
    pub fn new(
        society: Arc<dyn Society + Send + Sync>,
        model: Arc<PlanetModel>,
        spec: GenesisSpec,
        tech: TechConfig,
        home_year: f64,
        first: Option<Arc<GenesisCounts>>,
        around: Surroundings,
    ) -> MapPolity {
        let mut cache = BTreeMap::new();
        if let Some(c) = first {
            cache.insert(home_year.floor() as i64, Ok(c));
        }
        MapPolity {
            society,
            model,
            spec,
            tech,
            home_year,
            cache: Mutex::new(cache),
            run: Mutex::new(None),
            answers: Mutex::new(BTreeMap::new()),
            around,
            lands: Mutex::new(None),
            heard: Mutex::new(BTreeMap::new()),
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
    pub(super) fn world(&self) -> Result<SocietyWorld<'_>, PolityUnavailable> {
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
    pub(super) fn since_home(&self, year: i64) -> Result<(), PolityUnavailable> {
        if year < self.home_year.floor() as i64 {
            return Err(PolityUnavailable::BeforeHome);
        }
        Ok(())
    }

    /// Asks the polity simulator, run to `year`, which is not before the home year. It runs only forward, so
    /// a year before the last asked one starts it anew. Every year is stepped with what the world brings to it; a year
    /// that cannot be fed stops the run there, and the next question tries again and gives the same reason.
    pub(super) fn in_year<T>(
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
        while w.year() < year {
            let input = self.input_of(&**w, w.year())?;
            w.feed(input);
            w.advance(1.0)?;
        }
        ask(&**w)
    }

    /// Share of the harvest a year's droughts take at a point, by the usual rain of its seasons.
    fn drought_of(
        &self,
        lat: f64,
        lon: f64,
        t_mean_c: f64,
        precip_mm_y: f64,
        year: i64,
    ) -> Result<f64, PolityUnavailable> {
        let (mut lost, mut rain) = (0.0, 0.0);
        for f in SEASONS {
            let at = year_start(year)
                .saturating_add(Span::minutes((f * MINUTES_PER_YEAR as f64) as i64));
            let m = self
                .around
                .weather
                .month_climate(lat, lon, at)
                .ok_or(PolityUnavailable::NoWeather)?;
            lost += m.norm_precip_mm * m.crop_loss(t_mean_c, precip_mm_y);
            rain += m.norm_precip_mm;
        }
        // Without rain there is none to lose.
        Ok(if rain > 0.0 { lost / rain } else { 0.0 })
    }

    /// The land of every province, read once.
    fn lands(&self, w: &dyn PolityQuery) -> Result<Arc<Vec<Land>>, PolityUnavailable> {
        if let Some(l) = lock(&self.lands).clone() {
            return Ok(l);
        }
        let home = self.home_year.floor() as i64;
        let mut out = Vec::new();
        for p in w.provinces() {
            let c = we_contracts::ports::PlanetHandle::cell(&*self.model.surface, p.cell)
                .ok_or(PolityUnavailable::NotOnMap)?;
            let (lat, lon) = (c.center.lat_deg, c.center.lon_deg);
            let mut usual = 0.0;
            for y in home - USUAL_YEARS..home {
                usual += self.drought_of(lat, lon, c.t_mean_c, c.precip_mm_y, y)?;
            }
            out.push(Land {
                id: p.id,
                lat,
                lon,
                t_mean_c: c.t_mean_c,
                precip_mm_y: c.precip_mm_y,
                usual: usual / USUAL_YEARS as f64,
            });
        }
        let out = Arc::new(out);
        *lock(&self.lands) = Some(out.clone());
        Ok(out)
    }

    /// What the world brings to the polity year `year`.
    pub(super) fn input_of(
        &self,
        w: &dyn PolityQuery,
        year: i64,
    ) -> Result<PolityYearInput, PolityUnavailable> {
        let lands = self.lands(w)?;
        let t =
            |y: i64| we_hazards::cataclysm::years_of(&self.around.epoch, year_start(y)).max(0.0);
        let points: Vec<(f64, f64)> = lands.iter().map(|l| (l.lat, l.lon)).collect();
        let shocks = match &self.around.cataclysm {
            Some(c) if t(year + 1) > t(year) => c
                .year_shocks(&points, t(year), t(year + 1))
                .map_err(|e| PolityUnavailable::Cataclysm(e.to_string()))?,
            _ => vec![YearShock::default(); points.len()],
        };
        let mut out = PolityYearInput::default();
        for (l, s) in lands.iter().zip(shocks) {
            let dry = self.drought_of(l.lat, l.lon, l.t_mean_c, l.precip_mm_y, year)?;
            out.provinces.insert(
                l.id,
                ProvinceInput {
                    harvest: yield_of(dry.max(s.crops), l.usual),
                    harvest_weather: yield_of(dry, l.usual),
                    deaths: s.deaths,
                    displaced: s.displaced,
                    collapse: s.collapse,
                },
            );
        }
        let row = lock(&self.heard).get(&year).cloned();
        if let Some(row) = row {
            self.add_row(w, year, &row, &mut out)?;
        }
        Ok(out)
    }

    /// Battles and fines of map countries, as inputs of the states that hold their capitals. Numbers go from the people of
    /// the map to the people of the simulator by `people_scale`. A country without a state has nobody to hand them to.
    fn add_row(
        &self,
        w: &dyn PolityQuery,
        year: i64,
        row: &OutsideYear,
        out: &mut PolityYearInput,
    ) -> Result<(), PolityUnavailable> {
        let map = self.counts_at(year)?;
        let state = |c: PolityId| {
            map.countries
                .iter()
                .find(|k| k.country_id == c)
                .and_then(|k| w.state_of(k.capital))
        };
        let mut ids: BTreeSet<PolityId> = row.fines_milli.keys().copied().collect();
        ids.extend(row.wars.values().flat_map(|t| t.losses.keys().copied()));
        for c in ids {
            let Some(s) = state(c) else { continue };
            let scale = self.people_scale(w, &map, c)?;
            if scale > 0.0 {
                let x = out.states.entry(s).or_default();
                x.army_lost += row.lost(c) as f64 / scale;
                x.fines += row.fines_milli.get(&c).copied().unwrap_or(0) as f64 / 1000.0 / scale;
            }
        }
        for (a, b, t) in row.pairs() {
            if let (Some(a), Some(b)) = (state(a), state(b)) {
                if a != b {
                    out.wars.push(WarInput {
                        a,
                        b,
                        score: t.score_ppm as f64 / 1e6,
                    });
                }
            }
        }
        Ok(())
    }

    /// People of a map country now: its count times the factors of its settlements.
    pub(super) fn people_of(
        &self,
        w: &dyn PolityQuery,
        map: &GenesisCounts,
        c: &CountryCount,
    ) -> Result<f64, PolityUnavailable> {
        let (mut counted, mut left) = (0.0, 0.0);
        for (site, _) in map.owners.iter().filter(|(_, o)| **o == c.country_id) {
            let n = map.people.get(site).copied().unwrap_or(0) as f64;
            let f = w.people_factor(*site)?;
            counted += n;
            left += n * f.moved * f.lost;
        }
        Ok(if counted > 0.0 {
            c.population as f64 * left / counted
        } else {
            c.population as f64
        })
    }

    /// People of the map for one of the simulator's; 0 when the state has nobody.
    fn people_scale(
        &self,
        w: &dyn PolityQuery,
        map: &GenesisCounts,
        id: PolityId,
    ) -> Result<f64, PolityUnavailable> {
        let c = map
            .countries
            .iter()
            .find(|c| c.country_id == id)
            .ok_or(PolityUnavailable::NotOnMap)?;
        let card = w.state_card(w.state_of(c.capital).ok_or(PolityUnavailable::NoState)?)?;
        if card.population == 0 {
            return Ok(0.0);
        }
        Ok(self.people_of(w, map, c)? / card.population as f64)
    }

    /// A name of the map in a language of this world; None = the name service refused it.
    fn name(&self, lang: u32, ask: impl FnOnce(LanguageId) -> NameRequest) -> Option<String> {
        let seed =
            we_society::engine::name_seed(&self.model.conditions, self.model.biosphere.as_ref()?);
        self.around
            .names
            .make(&ask(LanguageId::base(seed, lang)))
            .ok()
            .map(|r| r.display().to_string())
    }

    /// What the map tells about a country beside its numbers. A country is named by the very request of the map, so it has
    /// the same name.
    fn state_facts(
        &self,
        w: &dyn PolityQuery,
        map: &GenesisCounts,
        polity: PolityId,
        card: &PolityCard,
        wars: &BTreeSet<PolityId>,
        allies: &BTreeSet<PolityId>,
    ) -> StateFacts {
        let country = |id: PolityId| {
            let k = map.countries.iter().find(|k| k.country_id == id)?;
            self.name(w.language_of(k.capital)?, |l| {
                NameRequest::new(l, NameKind::State, NameKey::state(id))
            })
        };
        let r = &card.ruler;
        let ruler = RulerFacts {
            figure: r.figure,
            since: r.since,
            sex: r.sex,
            name: self.name(card.language, |l| {
                NameRequest::person(
                    l,
                    NameKey::Person(FIGURE_KEY | u64::from(r.figure)),
                    we_society::names_sex(r.sex),
                )
            }),
            house: r.house,
            house_name: self.name(card.language, |l| {
                NameRequest::new(
                    l,
                    NameKind::Family,
                    NameKey::Family(FIGURE_KEY | u64::from(r.house)),
                )
            }),
        };
        StateFacts {
            names: std::iter::once(&polity)
                .chain(wars)
                .chain(allies)
                .filter_map(|id| Some((*id, country(*id)?)))
                .collect(),
            ruler,
            faith: card.faith,
            faith_kind: card.faith_kind.clone(),
            tax: card.tax,
            treasury: card.treasury,
            stability: card.stability,
        }
    }

    /// The share of its count a settlement has kept or won by people who moved. The dead of the cataclysm nodes are not
    /// in it: they are in `SiteState.losses`.
    pub(super) fn moved(&self, site: SiteId, year: i64) -> Result<f64, PolityUnavailable> {
        if let Some(hit) = YearAnswers::of(&mut lock(&self.answers), year)
            .moved
            .get(&site)
        {
            return hit.clone();
        }
        let got = self.in_year(year, |w| Ok(w.people_factor(site)?.moved));
        YearAnswers::of(&mut lock(&self.answers), year)
            .moved
            .insert(site, got.clone());
        got
    }

    /// The facts of map country `polity` in `year`, from the polity simulator run to that year.
    pub(super) fn facts_from_sim(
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
            let others = |states: &[u32]| -> BTreeSet<PolityId> {
                map.countries
                    .iter()
                    .filter(|k| k.country_id != polity)
                    .filter(|k| state_of(k).is_some_and(|s| states.contains(&s)))
                    .map(|k| k.country_id)
                    .collect()
            };
            let sim = we_sim::society::facts_of(&card);
            let people = self.people_of(w, map, c)?;
            let (wars, allies) = (others(&card.wars), others(&card.allies));
            // The simulator counts other people than the map: its army is scaled to those of the map.
            let army = if card.population > 0 {
                (card.army.max(0.0) * people / card.population as f64).round() as u64
            } else {
                0
            };
            Ok(PolityFacts {
                polity,
                population: people.round() as u64,
                army,
                state: Some(self.state_facts(w, map, polity, &card, &wars, &allies)),
                wars,
                allies,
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
        let n = self
            .counts_at(year)?
            .people
            .get(&site)
            .copied()
            .unwrap_or(0);
        if n == 0 {
            return Ok(Some(0));
        }
        Ok(Some((n as f64 * self.moved(site, year)?).round() as u64))
    }
    fn site_grain(&self, site: SiteId, year: i64) -> Result<Option<f64>, PolityUnavailable> {
        self.since_home(year)?;
        if let Some(hit) = YearAnswers::of(&mut lock(&self.answers), year)
            .grain
            .get(&site)
        {
            return hit.clone().map(Some);
        }
        let got = self.in_year(year, |w| Ok(w.settlement_grain(site)?));
        YearAnswers::of(&mut lock(&self.answers), year)
            .grain
            .insert(site, got.clone());
        got.map(Some)
    }
    fn site_society(
        &self,
        site: SiteId,
        year: i64,
    ) -> Result<Option<SiteSociety>, PolityUnavailable> {
        self.since_home(year)?;
        if let Some(hit) = YearAnswers::of(&mut lock(&self.answers), year)
            .societies
            .get(&site)
        {
            return hit.clone().map(Some);
        }
        let got = self.in_year(year, |w| {
            let f = w.settlement_facts(site)?;
            Ok(SiteSociety {
                year,
                iron_price: f.iron_price,
                goods: f.goods,
                faith: f.faith,
                faith_kind: f.faith_kind,
            })
        });
        YearAnswers::of(&mut lock(&self.answers), year)
            .societies
            .insert(site, got.clone());
        got.map(Some)
    }
    /// A battle of the running year changes a row no step has used yet, so a normal game never resets the run. A rollback
    /// or a load does, once.
    fn hear(&self, rows: &BTreeMap<i64, OutsideYear>) {
        let first = {
            let mut heard = lock(&self.heard);
            let changed = heard
                .keys()
                .chain(rows.keys())
                .copied()
                .filter(|y| heard.get(y) != rows.get(y))
                .min();
            let Some(first) = changed else { return };
            *heard = rows.clone();
            first
        };
        // The row of `first` was used by the step from `first` to the year after it.
        {
            let mut run = lock(&self.run);
            if run
                .as_ref()
                .is_some_and(|r| r.as_ref().is_ok_and(|w| w.year() > first))
            {
                *run = None;
            }
        }
        lock(&self.answers).retain(|y, _| *y <= first);
    }
    fn site_year(&self, site: SiteId, year: i64) -> Result<Option<SiteYear>, PolityUnavailable> {
        self.since_home(year)?;
        if let Some(hit) = YearAnswers::of(&mut lock(&self.answers), year)
            .site_years
            .get(&site)
        {
            return hit.clone().map(Some);
        }
        let got = self.counts_at(year).map(|c| SiteYear {
            tech: c.tech,
            seat: c.reasons.get(&site).map(|r| SiteSeat {
                people: c.people.get(&site).copied().unwrap_or(0),
                urban: c.urban.get(&site).copied().unwrap_or(0),
                species: c.species.get(&site).cloned().unwrap_or_default(),
                reasons: r.clone(),
            }),
        });
        YearAnswers::of(&mut lock(&self.answers), year)
            .site_years
            .insert(site, got.clone());
        got.map(Some)
    }
    fn space(&self, year: i64) -> Result<Option<SpaceLore>, PolityUnavailable> {
        self.since_home(year)?;
        Ok(Some(self.counts_at(year)?.space.clone()))
    }
}

/// \[NEW\] Journeys on the genesis map: its land and settlements, with the means of the year (`Society::genesis_tech`). The
/// settlements of the world are those of the genesis map, so the map of another year is not needed.
pub struct MapTrips {
    society: Arc<dyn Society + Send + Sync>,
    model: Arc<PlanetModel>,
    /// The map once per tier the timeline has.
    maps: Vec<(TechTier, PoliticalMap)>,
    at_start: TechTier,
    /// The steps of the timeline (calendar year, tier), ascending.
    steps: Vec<(i64, TechTier)>,
    /// Answers by the two settlements and the map. Derived, never saved; it changes no answer.
    cache: Mutex<BTreeMap<(SiteId, SiteId, usize), Result<Trip, TripUnavailable>>>,
}

impl MapTrips {
    pub fn new(
        society: Arc<dyn Society + Send + Sync>,
        model: Arc<PlanetModel>,
        map: &PoliticalMap,
        at_start: TechTier,
        steps: Vec<(i64, TechTier)>,
    ) -> MapTrips {
        let mut maps: Vec<(TechTier, PoliticalMap)> = Vec::new();
        for tier in std::iter::once(at_start).chain(steps.iter().map(|s| s.1)) {
            if maps.iter().all(|(t, _)| *t != tier) {
                maps.push((
                    tier,
                    PoliticalMap {
                        tech: tier,
                        ..map.clone()
                    },
                ));
            }
        }
        MapTrips {
            society,
            model,
            maps,
            at_start,
            steps,
            cache: Mutex::new(BTreeMap::new()),
        }
    }
}

impl TripOracle for MapTrips {
    fn trip(&self, from: SiteId, to: SiteId, year: i64) -> Result<Trip, TripUnavailable> {
        let tier = self
            .steps
            .iter()
            .rev()
            .find(|(y, _)| *y <= year)
            .map_or(self.at_start, |(_, t)| *t);
        let k = self
            .maps
            .iter()
            .position(|(t, _)| *t == tier)
            .ok_or_else(|| TripUnavailable::Unknown("no map of the tier".into()))?;
        if let Some(hit) = lock(&self.cache).get(&(from, to, k)) {
            return hit.clone();
        }
        let m = &self.maps[k].1;
        let planet = &*self.model.surface;
        let got = match m.settlement(from) {
            None => Err(TripUnavailable::Unknown("not on the map".into())),
            Some(_) if m.settlement(to).is_none() => {
                Err(TripUnavailable::Unknown("not on the map".into()))
            }
            Some(s) => self
                .society
                .point_at(planet, m, s.lat, s.lon)
                .map_err(|e| TripUnavailable::Unknown(e.to_string()))
                .and_then(|p| {
                    self.society
                        .trip(planet, m, &p, to)
                        .map_err(|_| TripUnavailable::NoRoute)
                }),
        };
        lock(&self.cache).insert((from, to, k), got.clone());
        got
    }
}

/// \[NEW\] \[unverified\] The cataclysm tech parameters of a tech tier over [t0, t1) (p5 2.3,
/// stubs:S16, DECISIONS.md 19). Modern: the TECH of the p5 tests, the Earth reference of p5 3.3
/// (4000 warheads of 100 kt at 0.02 nuclear wars a year, 400 reactors, 2 stations of 420 t,
/// bio-lab index 1, epidemics at 20 000 km/yr, a sky survey). Every older tier: the p5 default
/// epoch (no warheads, reactors, stations, bio-labs or sky survey; epidemics at 1000 km/yr).
pub fn tech_epoch(tier: TechTier, t0: f64, t1: f64) -> we_hazards::cataclysm::TechEpoch {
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
    at_start: TechTier,
    steps: &[(i64, TechTier)],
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
pub(super) fn impact_law(
    model: &we_cosmos::PlanetModel,
    area: f64,
) -> Result<we_hazards::cataclysm::PowerLaw, String> {
    let at = |d_km: f64| model.impacts_per_year(d_km, 0.0).map_err(|e| e.to_string());
    let (small, big) = IMPACT_FIT_KM;
    let (n, m) = (at(small)?, at(big)?);
    if !(n.is_finite() && n > m && m > 0.0 && area > 0.0) {
        return Err(format!("no power law through {n} and {m} impacts a year"));
    }
    let slope = we_core::math::ln(n / m) / we_core::math::ln(big / small);
    Ok(we_hazards::cataclysm::PowerLaw {
        coeff: n * we_core::math::powf(small, slope) / area,
        slope,
    })
}

/// What the cataclysm tiers do not know of this planet: its volcanism, the distance to its star (flares
/// thin out with the square; the activity of the star is in the input already) and the impacts of its
/// system at the snapshot. What is unknown is a gap.
pub(super) fn cataclysm_rates(
    model: &we_cosmos::PlanetModel,
    input: &we_hazards::cataclysm::PlanetInput,
    gaps: &mut Vec<String>,
) -> we_hazards::cataclysm::RateInjection {
    let impact = impact_law(model, input.area())
        .map_err(|e| gaps.push(format!("world.cataclysm.impact:{e}")))
        .ok();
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
    we_hazards::cataclysm::RateInjection {
        impact,
        flare_factor,
        volcano_factor,
        ..Default::default()
    }
}

/// \[NEW\] The tier of the home year and the steps of the society's timeline after it, up to `TECH_HORIZON_YEARS`, under
/// `world_tech`, the `WorldConfig.tech` (`Society::genesis_tech`, stubs:S16).
pub(super) fn tech_steps(
    spec: &GenesisSpec,
    world_tech: &TechConfig,
    d: &Derived,
    model: &PlanetModel,
) -> Result<(TechTier, Vec<(i64, TechTier)>), String> {
    let (Some(soc), Some(bio)) = (&d.society, model.biosphere.as_ref()) else {
        return Err("no society".to_string());
    };
    let end = d.year.floor() as i64 + TECH_HORIZON_YEARS;
    let world = SocietyWorld {
        planet: &*model.surface,
        conditions: &model.conditions,
        biosphere: bio,
        tech: world_tech,
    };
    soc.genesis_tech(&world, spec, CosmicYear(d.year), end)
        .map_err(|e| e.to_string())
}

/// The cataclysm schedule of a planet world (ARCHITECTURE.md C1): the plain-number planet input
/// through the typed adapter of we-hazards (requests/we-world.md 8), its regions peopled from the
/// genesis map (REQ-COSMOS-10), and the tech epochs of the society's timeline (`tech_steps`). What cannot be filled
/// is a gap.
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
    let end = d.year.floor() as i64 + TECH_HORIZON_YEARS;
    let tech = tech_steps(spec, world_tech, d, model)
        .and_then(|(at, steps)| tech_epochs(epoch, at, &steps, end));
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
    let options = we_hazards::cataclysm::WorldOptions {
        rates,
        ..Default::default()
    };
    match we_hazards::cataclysm::CataclysmWorld::with_options(
        seed.0,
        input,
        tech,
        Vec::new(),
        options,
    ) {
        Ok(w) => Some(w),
        Err(e) => {
            gaps.push(format!("world.cataclysm.input:{e}"));
            None
        }
    }
}

/// The read-only oracle bundle of a derived world (ARCHITECTURE.md 8.4). Every question to the society names the species of
/// the home (`Derived.world_spec`), whatever `_spec`, the spec as the player gave it, says.
pub fn oracles(
    seed: WorldSeed,
    _spec: &GenesisSpec,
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
    if let (None, Some(id)) = (&d.model, d.species.filter(|s| *s != HUMAN_ID)) {
        // A world without a planet has no biosphere to read the species from.
        gaps.push(format!(
            "world.genesis.no_biosphere:{id:?} has the bodies of the template"
        ));
    }
    let mut or = WorldOracles::bare();
    or.names = d.names.clone();
    // The customs of the dead need no described law; the matter oracle comes with the book (`Engine::describe`, or a load).
    or.rites = Some(Arc::new(crate::rites::Rites));
    or.species = d.species;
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
            // The schedule first: the air is that of the sky under it, and the countries live under both.
            if let Some(w) =
                cataclysm_world(seed, &d.world_spec, &cfg.tech, d, model, &epoch, &mut gaps)
            {
                or.cataclysm = Some(Arc::new(w));
            }
            let weather: Arc<dyn WeatherOracle> = Arc::new(
                we_sim::EngineWeather::from_model(model, epoch).under(or.cataclysm.clone()),
            );
            or.weather = Some(weather.clone());
            if let Some(soc) = &d.society {
                let around = Surroundings {
                    names: d.names.clone(),
                    weather,
                    cataclysm: or.cataclysm.clone(),
                    epoch,
                };
                or.polity = Some(Arc::new(MapPolity::new(
                    soc.clone(),
                    model.clone(),
                    d.world_spec.clone(),
                    cfg.tech.clone(),
                    d.year,
                    d.counts.clone(),
                    around,
                )));
                if let Some(map) = &d.map {
                    match tech_steps(&d.world_spec, &cfg.tech, d, model) {
                        Ok((at, steps)) => {
                            or.trips = Some(Arc::new(MapTrips::new(
                                soc.clone(),
                                model.clone(),
                                map,
                                at,
                                steps,
                            )))
                        }
                        Err(e) => gaps.push(format!("world.travel.tech:{e}")),
                    }
                }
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
