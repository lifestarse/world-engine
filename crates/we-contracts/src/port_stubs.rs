//! Deterministic toy implementations of every port trait (s01 4.1 asks for a stub test per trait). They show
//! the contract each port must keep: same inputs + seed -> same outputs, query methods never mutate, cheap
//! guarantees ("may_host false = no life") hold, society outputs pass the consistency checks, and a scene
//! dump resumes exactly. Test-only; downstream crates implement the real ports.

use crate::consistency::{home_setup_errors, population_errors};
use crate::control::Observation;
use crate::error::{PortError, PortResult};
use crate::genesis::{GenesisSpec, GiftKey, HomeSpec, TechTier};
use crate::keys::*;
use crate::polity::*;
use crate::ports::*;
use crate::scales::*;
use crate::simple::SimpleValue;
use crate::validate::Record;
use crate::world::*;
use crate::world_acts::LevyWay;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;
use we_core::canon::{hash128, to_canon_bytes, Hash128};
use we_core::geo::{GeoPoint, Xy};
use we_core::id::{PersonId, WorldSeed};
use we_core::rng::Stream;
use we_core::time::{Instant, Minute, Span};
use we_core::units::{Compass, Money};

fn fp<T: serde::Serialize>(x: &T) -> Hash128 {
    hash128(&to_canon_bytes(x).expect("canon"))
}

// ------------------------------------------------------------------ planet

/// A ring of cells along the equator; elevation drawn from the planet stream.
struct ToyPlanet {
    r: PlanetRef,
    cells: u32,
}

impl ToyPlanet {
    fn stream(&self) -> Stream {
        Stream::root(self.r.seed).sub(self.r.planet_id.0)
    }
    fn elev(&self, i: u32) -> f64 {
        self.stream()
            .range_f64(("elev", u64::from(i)), -2000.0, 3000.0)
            .round()
    }
    fn lon_of(&self, i: u32) -> f64 {
        -180.0 + 360.0 * (f64::from(i) + 0.5) / f64::from(self.cells)
    }
}

impl PlanetHandle for ToyPlanet {
    fn card(&self) -> PlanetCard {
        let land =
            (0..self.cells).filter(|i| self.elev(*i) > 0.0).count() as f64 / f64::from(self.cells);
        PlanetCard {
            world_type: "terran".into(),
            radius_m: 6.371e6,
            gravity_g: 1.0,
            pressure_bar: 1.0,
            t_surface_k: 288.0,
            sea_fraction: 1.0 - land,
            land_fraction: land,
            ice_fraction: 0.0,
            cells: self.cells,
            solar_day_h: 24.0,
            year_days: 365.25,
            fingerprint: self.fingerprint(),
        }
    }
    fn cell(&self, i: CellId) -> Option<CellInfo> {
        if i.0 >= self.cells {
            return None;
        }
        let e = self.elev(i.0);
        Some(CellInfo {
            cell: i,
            center: GeoPoint::new(0.0, self.lon_of(i.0)).ok()?,
            elev_m: e,
            is_land: e > 0.0,
            biome: BiomeKey::new(if e > 0.0 { "grassland" } else { "ocean" }).ok()?,
            t_mean_c: 15.0 - 0.0065 * e.max(0.0),
            precip_mm_y: 800.0,
            neighbors: vec![
                CellId((i.0 + self.cells - 1) % self.cells),
                CellId((i.0 + 1) % self.cells),
            ],
        })
    }
    fn nearest(&self, _lat: f64, lon: f64) -> CellId {
        let x = ((lon + 180.0) / 360.0 * f64::from(self.cells)).floor();
        CellId((x.max(0.0) as u32).min(self.cells - 1))
    }
    fn sample(&self, lat: f64, lon: f64) -> SurfaceSample {
        let c = self.cell(self.nearest(lat, lon)).expect("cell");
        SurfaceSample {
            at: GeoPoint::new(lat, lon).expect("geo"),
            cell: c.cell,
            elev_m: c.elev_m,
            is_land: c.is_land,
            biome: c.biome,
            t_mean_c: c.t_mean_c,
            slope_deg: 2.0,
            lake_depth_m: None,
            river_q_m3s: None,
        }
    }
    fn refine(&self, lat: f64, lon: f64, level: RefineLevel, n: u32) -> RefinedPatch {
        let base = self.sample(lat, lon).elev_m;
        let s = self.stream().sub("refine");
        let elev: Vec<f64> = (0..n * n)
            .map(|k| base + s.range_f64(("e", u64::from(k)), -5.0, 5.0))
            .collect();
        RefinedPatch {
            center: GeoPoint::new(lat, lon).expect("geo"),
            level,
            n,
            spacing_m: match level {
                RefineLevel::Region => 1000.0,
                RefineLevel::City => 30.0,
                RefineLevel::Street => 1.0,
            },
            land: elev.iter().map(|e| *e > 0.0).collect(),
            elev_m: elev,
        }
    }
    /// Equal cell areas; land cells carry middling soil and water, every third land cell some ore; a
    /// river runs east along the land.
    fn columns(&self) -> PlanetColumns {
        let n = self.cells as usize;
        let land: Vec<bool> = (0..self.cells).map(|i| self.elev(i) > 0.0).collect();
        let on = |i: usize, x: f64| if land[i] { x } else { 0.0 };
        let ore = |i: usize| if land[i] && i % 3 == 0 { 0.4 } else { 0.0 };
        PlanetColumns {
            area_frac: vec![1.0 / n as f64; n],
            sea: land.iter().map(|l| !l).collect(),
            lake: vec![false; n],
            ice: vec![false; n],
            river: land.clone(),
            flow_km3y: (0..n).map(|i| on(i, 1.0)).collect(),
            next: (0..n)
                .map(|i| land[i].then(|| CellId(((i + 1) % n) as u32)))
                .collect(),
            stand: vec![None; n],
            boundary: vec![PlateBoundary::None; n],
            volcano: vec![0.0; n],
            fertile_soil: (0..n).map(|i| on(i, 0.6)).collect(),
            fresh_water: (0..n).map(|i| on(i, 0.7)).collect(),
            iron: (0..n).map(ore).collect(),
            copper: (0..n).map(ore).collect(),
            tin: vec![0.0; n],
            salt: (0..n).map(|i| on(i, 0.1)).collect(),
            coal: (0..n).map(|i| on(i, 0.2)).collect(),
        }
    }
    fn fingerprint(&self) -> Hash128 {
        let elev: Vec<i64> = (0..self.cells).map(|i| self.elev(i) as i64).collect();
        fp(&(&self.r, elev))
    }
}

struct ToyCosmos {
    cache: RefCell<BTreeMap<PlanetRef, Arc<ToyPlanet>>>,
    limit: usize,
}

impl ToyCosmos {
    fn new() -> ToyCosmos {
        ToyCosmos {
            cache: RefCell::new(BTreeMap::new()),
            limit: 2,
        }
    }
}

impl PlanetCosmos for ToyCosmos {
    fn genesis_world(&self, seed: WorldSeed, _spec: &GenesisSpec) -> PortResult<PlanetRef> {
        // The first hosting planet of system 0.
        for k in 0..64 {
            let r = self.planet_ref(seed, [0, 0, 0, 0, k])?;
            if self.may_host(&r)? {
                return Ok(r);
            }
        }
        Err(PortError::Unavailable {
            what: "genesis world",
            reason: "no hosting planet in system 0".into(),
        })
    }
    fn planet_ref(&self, seed: WorldSeed, path: [i64; 5]) -> PortResult<PlanetRef> {
        if path.iter().any(|c| *c < 0) {
            return Err(PortError::BadAddress(format!("{path:?}")));
        }
        Ok(ToyCosmos::make_ref(seed, path))
    }
    fn planets_of(&self, seed: WorldSeed, system: [i64; 4]) -> PortResult<Vec<PlanetRef>> {
        if system.iter().any(|c| *c < 0) {
            return Err(PortError::BadAddress(format!("{system:?}")));
        }
        let n = Stream::root(seed)
            .sub("planets")
            .below(fp(&system).low_u64(), 6) as i64
            + 1;
        Ok((0..n)
            .map(|k| ToyCosmos::make_ref(seed, [system[0], system[1], system[2], system[3], k]))
            .collect())
    }
    fn may_host(&self, r: &PlanetRef) -> PortResult<bool> {
        ToyCosmos::check(r)?;
        Ok(r.path[4] % 2 == 1)
    }
    fn conditions(&self, r: &PlanetRef) -> PortResult<PlanetConditions> {
        let life = self.may_host(r)?;
        let card = self.planet(r)?.card();
        Ok(PlanetConditions {
            planet: r.clone(),
            world_type: card.world_type,
            star_class: "G2V".into(),
            star_mass_sun: 1.0,
            star_age_gyr: 4.6,
            gravity_g: card.gravity_g,
            pressure_bar: card.pressure_bar,
            o2_bar: if life { 0.21 } else { 0.0 },
            t_surface_k: card.t_surface_k,
            sea_fraction: card.sea_fraction,
            land_fraction: card.land_fraction,
            ice_fraction: 0.0,
            hydrothermal_vents: false,
            solar_day_h: card.solar_day_h,
            year_days: card.year_days,
            has_life: life,
            land_plants: life,
            growth_kg_yr: if life { 1.05e14 } else { 0.0 },
            land_growth_kg_yr: if life { 5.6e13 } else { 0.0 },
            biosphere_from: life.then_some(CosmicYear(1.0e9)),
            movers_from: life.then_some(CosmicYear(3.4e9)),
            green_land_from: life.then_some(CosmicYear(3.5e9)),
            minds_from: life.then_some(CosmicYear(4.0e9)),
            life_until: life.then_some(CosmicYear(5.5e9)),
            dyings: 1.0,
            fingerprint: card.fingerprint,
            // The air and the calendar of a toy Earth: this stub is a named fixture.
            air_gas_constant: 287.05,
            air_cp_j_kg_k: 1005.0,
            lapse_k_per_km: 6.5,
            calendar: Some(PlanetCalendar {
                months: 12,
                equinox_offset_s: 0.0,
                obliquity_deg: 23.44,
                tidally_locked: false,
            }),
            draw: 0,
        })
    }
    fn planet(&self, r: &PlanetRef) -> PortResult<Arc<dyn PlanetHandle>> {
        ToyCosmos::check(r)?;
        let mut c = self.cache.borrow_mut();
        if let Some(p) = c.get(r) {
            return Ok(p.clone());
        }
        if c.len() >= self.limit {
            if let Some(first) = c.keys().next().cloned() {
                c.remove(&first);
            }
        }
        let p = Arc::new(ToyPlanet {
            r: r.clone(),
            cells: 16,
        });
        c.insert(r.clone(), p.clone());
        Ok(p)
    }
    fn cache_info(&self) -> CacheInfo {
        CacheInfo {
            planets: self.cache.borrow().len(),
            limit: self.limit,
        }
    }
    fn snapshot_year(&self, r: &PlanetRef) -> PortResult<CosmicYear> {
        ToyCosmos::check(r)?;
        Ok(CosmicYear(4.6e9))
    }
    fn window(&self, r: &PlanetRef) -> PortResult<LifeWindow> {
        let life = self.may_host(r)?;
        Ok(LifeWindow {
            minds_from: life.then_some(CosmicYear(4.0e9)),
            life_until: life.then_some(CosmicYear(5.5e9)),
        })
    }
}

impl ToyCosmos {
    fn make_ref(seed: WorldSeed, path: [i64; 5]) -> PlanetRef {
        let h = fp(&(seed, path)).low_u64() >> 1; // 63-bit hash id
        PlanetRef {
            seed,
            path,
            planet_id: PlanetId(h),
        }
    }
    /// A ref whose id does not match its path is forged.
    fn check(r: &PlanetRef) -> PortResult<()> {
        if ToyCosmos::make_ref(r.seed, r.path) == *r {
            Ok(())
        } else {
            Err(PortError::ForgedRef)
        }
    }
}

// ------------------------------------------------------------------ life

struct ToyLife;

fn human() -> SpeciesProfile {
    SpeciesProfile {
        species_id: SpeciesId(1),
        is_human: true,
        solo_mind: true,
        name: "people".into(),
        habitat: Habitat::Land,
        diet: PropKey::new("omnivore").unwrap(),
        fire: true,
        density: 1.0,
        communication: Communication::Speech,
        lifespan_y: 72.0,
        maturity_y: 16.0,
        o2_min_bar: 0.12,
        t_min_c: -40.0,
        t_max_c: 45.0,
        p_min_bar: 0.5,
        p_max_bar: 3.0,
        mass_kg: 65.0,
        coat_clo: 0.0,
        sex_system: SexSystem::Two,
        manipulator: 0.9,
        tech_cap: 16,
        signals: HUMAN_SIGNALS.to_vec(),
        senses: [Sense::Sight, Sense::Hearing, Sense::Smell]
            .into_iter()
            .map(|s| (s, s.human_reach_m()))
            .collect(),
        night_eyes: false,
        pace: 1.0,
        run: true,
        swim: true,
        dig: true,
        mind: MindCard::default(),
    }
}

fn draft(p: &SpeciesProfile, sex: Sex, age: f64) -> BodyDraft {
    let stage = if age < 2.0 {
        LifeStage::Infant
    } else if age < 12.0 {
        LifeStage::Child
    } else if age < p.maturity_y {
        LifeStage::Youth
    } else if age < 0.8 * p.lifespan_y {
        LifeStage::Adult
    } else {
        LifeStage::Elder
    };
    BodyDraft {
        species_id: p.species_id,
        age_years: age,
        span_years: p.lifespan_y,
        sex,
        stage,
        phase: 0,
    }
}

/// A year outside the timeline is a bad argument, never "no humans" or "no minds".
fn check_year(year: CosmicYear) -> PortResult<()> {
    if year.0.is_finite() {
        Ok(())
    } else {
        Err(PortError::BadArg(format!("year {}", year.0)))
    }
}

fn check_age(age_years: f64) -> PortResult<f64> {
    if age_years.is_finite() && age_years >= 0.0 {
        Ok(age_years)
    } else {
        Err(PortError::BadArg(format!("age {age_years}")))
    }
}

impl Life for ToyLife {
    fn biosphere(&self, c: &PlanetConditions, year: CosmicYear) -> PortResult<Option<Biosphere>> {
        check_year(year)?;
        let Some(minds) = c.minds_from else {
            return Ok(None);
        };
        Ok(
            (year.0 >= minds.0 && c.life_until.is_none_or(|u| year.0 < u.0)).then(|| Biosphere {
                planet: c.planet.clone(),
                epoch: 0,
                year,
                species: vec![human()],
                shares: vec![1.0],
                genesis: false,
            }),
        )
    }
    fn genesis_biosphere(
        &self,
        c: &PlanetConditions,
        _spec: &GenesisSpec,
        year: CosmicYear,
    ) -> PortResult<Biosphere> {
        check_year(year)?;
        Ok(Biosphere {
            planet: c.planet.clone(),
            epoch: 0,
            year,
            species: vec![human()],
            shares: vec![1.0],
            genesis: true,
        })
    }
    fn body_facts(
        &self,
        p: &SpeciesProfile,
        seed: WorldSeed,
        age_years: f64,
    ) -> PortResult<BodyFacts> {
        let age_years = check_age(age_years)?;
        let imprint = Stream::root(seed).sub("imprint").unit(p.species_id.0);
        Ok(BodyFacts {
            species_id: p.species_id,
            is_human: p.is_human,
            solo_mind: p.solo_mind,
            imprint,
            age_years,
        })
    }
    fn young_body(&self, p: &SpeciesProfile, rng: Stream) -> PortResult<BodyDraft> {
        let sex = if rng.chance("sex", 0.5) {
            Sex::Female
        } else {
            Sex::Male
        };
        Ok(draft(p, sex, rng.range_f64("age", 0.0, p.maturity_y)))
    }
    fn genesis_body(
        &self,
        p: &SpeciesProfile,
        spec: &GenesisSpec,
        rng: Stream,
    ) -> PortResult<BodyDraft> {
        let asked = spec.age_years.map(check_age).transpose()?;
        let sex = spec.sex.unwrap_or(if rng.chance("sex", 0.5) {
            Sex::Female
        } else {
            Sex::Male
        });
        let age = asked.unwrap_or_else(|| rng.range_f64("age", p.maturity_y, 40.0));
        Ok(draft(p, sex, age))
    }
    fn brain_power(&self, p: &SpeciesProfile, age_years: f64) -> PortResult<f64> {
        Ok((check_age(age_years)? / p.maturity_y).clamp(0.0, 1.0))
    }
}

// ------------------------------------------------------------------ society

struct ToySociety;

const POP: [u64; 2] = [1200, 300];

impl ToySociety {
    fn map_of(
        &self,
        planet: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        year: CosmicYear,
        tech: TechTier,
    ) -> PoliticalMap {
        let card = planet.card();
        let land: Vec<CellInfo> = (0..card.cells)
            .filter_map(|i| planet.cell(CellId(i)))
            .filter(|x| x.is_land)
            .take(2)
            .collect();
        let sp = b.species[0].species_id;
        let country = PolityId(1);
        let province = ProvinceId(1);
        let settlements: Vec<Settlement> = land
            .iter()
            .zip(POP)
            .enumerate()
            .map(|(k, (cell, pop))| Settlement {
                settlement_id: SiteId {
                    cell: cell.cell,
                    nth: 0,
                },
                name: format!("Town{k}"),
                tier: TierKey::new(if k == 0 { "town" } else { "village" }).unwrap(),
                lat: cell.center.lat_deg,
                lon: cell.center.lon_deg,
                cell: cell.cell,
                population: pop,
                urban: pop * 2 / 3,
                rural: pop - pop * 2 / 3,
                species: vec![SpeciesCount {
                    species_id: sp,
                    people: pop,
                }],
                province_id: province,
                country_id: Some(country),
                is_port: false,
            })
            .collect();
        let total: u64 = settlements.iter().map(|s| s.population).sum();
        PoliticalMap {
            planet: c.planet.clone(),
            year,
            tech,
            population: total,
            civ_population: total,
            unclaimed_population: 0,
            by_species: vec![SpeciesCount {
                species_id: sp,
                people: total,
            }],
            countries: settlements
                .first()
                .map(|s| Country {
                    country_id: country,
                    name: "Realm".into(),
                    capital_id: s.settlement_id,
                    population: total,
                    province_ids: vec![province],
                })
                .into_iter()
                .collect(),
            provinces: vec![Province {
                province_id: province,
                name: "March".into(),
                country_id: Some(country),
                population: total,
                settlement_ids: settlements.iter().map(|s| s.settlement_id).collect(),
            }],
            settlements,
        }
    }
}

impl ToySociety {
    fn point_of(
        &self,
        planet: &dyn PlanetHandle,
        m: &PoliticalMap,
        q: &PlaceQuery,
    ) -> Result<ScenePoint, SocietyFault> {
        if !(0.0..1.0).contains(&q.roll) {
            return Err(SocietyFault::BadRoll);
        }
        let s = m
            .settlement(q.settlement_id)
            .ok_or(SocietyFault::UnknownSettlement)?;
        let cell = planet.cell(s.cell).ok_or(SocietyFault::UnknownSettlement)?;
        let p = m
            .province(s.province_id)
            .ok_or(SocietyFault::UnknownSettlement)?;
        let country = s.country_id.and_then(|id| m.country(id));
        Ok(ScenePoint {
            planet: m.planet.clone(),
            year: m.year,
            lat: s.lat,
            lon: s.lon,
            cell: s.cell,
            biome: cell.biome,
            elev_m: cell.elev_m,
            t_mean_c: cell.t_mean_c,
            is_land: cell.is_land,
            settlement_id: s.settlement_id,
            settlement_name: s.name.clone(),
            province_id: p.province_id,
            province_name: p.name.clone(),
            country_id: country.map(|c| c.country_id),
            country_name: country.map(|c| c.name.clone()),
            // The roll picks a spot; denser near the centre.
            local_people: ((1.0 - q.roll) * s.population as f64).ceil() as u64,
            tech: m.tech,
        })
    }
    fn lore(m: &PoliticalMap) -> MapLore {
        MapLore {
            prov_lang: vec![0; 2],
            site_reasons: m
                .settlements
                .iter()
                .map(|s| (s.settlement_id, vec![SiteReason::Farmland]))
                .collect(),
            ..MapLore::default()
        }
    }
}

/// One state that owns the cells of the toy map's settlements; its army grows by one per year.
struct ToyPolity {
    year: i64,
    cells: Vec<CellId>,
    population: u64,
}

impl PolityQuery for ToyPolity {
    fn now(&self) -> f64 {
        self.year as f64
    }
    fn year(&self) -> i64 {
        self.year
    }
    fn advance(&mut self, years: f64) -> Result<(), SocietyFault> {
        if !(years.is_finite() && years >= 0.0) {
            return Err(SocietyFault::Polity("time only runs forward".into()));
        }
        self.year += years.floor() as i64;
        Ok(())
    }
    fn state_of(&self, cell: CellId) -> Option<u32> {
        self.cells.contains(&cell).then_some(0)
    }
    fn states(&self, _alive_only: bool) -> Vec<u32> {
        vec![0]
    }
    fn state_card(&self, id: u32) -> Result<PolityCard, SocietyFault> {
        if id != 0 {
            return Err(SocietyFault::Polity(format!("unknown state {id}")));
        }
        Ok(PolityCard {
            id,
            name: "Realm".into(),
            alive: true,
            population: self.population,
            urban: self.population / 2,
            army: self.year as f64,
            guard: 1,
            tax: 0.1,
            treasury: 0.0,
            stability: 0.5,
            legitimacy: 0.5,
            food: 6.0,
            conscription: LevyWay::Levy,
            law: LawCode::Custom,
            land: LandLaw::Communal,
            capital: 0,
            founded: 0,
            died: None,
            overlord: None,
            provinces: vec![0],
            vassals: vec![],
            wars: vec![],
            allies: vec![],
            neighbours: vec![],
            ruler: RulerCard {
                figure: 0,
                since: 0,
                sex: Sex::Male,
                house: 0,
            },
            language: 0,
            faith: 0,
            faith_kind: "ancestor_cult".into(),
        })
    }
    /// The one guard of the state stands in the first settlement.
    fn settlement_guard(&self, site: SiteId) -> Result<u64, SocietyFault> {
        let i = self
            .cells
            .iter()
            .position(|c| SiteId { cell: *c, nth: 0 } == site)
            .ok_or(SocietyFault::UnknownSettlement)?;
        Ok(u64::from(i == 0))
    }
    /// Every year of the toy is a normal one.
    fn settlement_grain(&self, site: SiteId) -> Result<f64, SocietyFault> {
        self.settlement_guard(site).map(|_| 1.0)
    }
    fn settlement_facts(&self, site: SiteId) -> Result<SettlementFacts, SocietyFault> {
        self.settlement_guard(site)?;
        Ok(SettlementFacts {
            iron_price: 9.0,
            goods: [1.0; 4],
            faith: 0,
            faith_kind: "ancestor_cult".into(),
        })
    }
    /// Nobody moves and nobody is lost.
    fn people_factor(&self, site: SiteId) -> Result<PeopleFactor, SocietyFault> {
        self.settlement_guard(site).map(|_| PeopleFactor {
            moved: 1.0,
            lost: 1.0,
        })
    }
    /// They share the toy's count alike, half of them in towns.
    fn settlement_people(&self, site: SiteId) -> Result<crate::polity::SitePeople, SocietyFault> {
        self.settlement_guard(site)?;
        let people = self.population / self.cells.len() as u64;
        Ok(crate::polity::SitePeople {
            people,
            urban: people / 2,
            kept: 1.0,
        })
    }
    /// The toy has no harvest and no wars: nothing of the input changes it.
    fn feed(&mut self, _input: PolityYearInput) {}
    fn provinces(&self) -> Vec<ProvinceSpot> {
        self.cells
            .first()
            .map(|cell| ProvinceSpot { id: 0, cell: *cell })
            .into_iter()
            .collect()
    }
    fn language_of(&self, cell: CellId) -> Option<u32> {
        self.state_of(cell)
    }
    fn events_for(
        &self,
        place: PolityPlace,
        _t0: f64,
        _t1: f64,
    ) -> Result<Vec<PEvent>, SocietyFault> {
        match place {
            PolityPlace::Settlement(i) if i as usize >= self.cells.len() => {
                Err(SocietyFault::UnknownSettlement)
            }
            PolityPlace::State(id) if id != 0 => {
                Err(SocietyFault::Polity(format!("unknown state {id}")))
            }
            PolityPlace::Province(id) if id != 0 => {
                Err(SocietyFault::Polity(format!("unknown province {id}")))
            }
            _ => Ok(Vec::new()),
        }
    }
    fn ledger(&self, _id: u32, _year: i64) -> Option<LedgerRow> {
        None
    }
}

impl Society for ToySociety {
    fn political_map(
        &self,
        w: &SocietyWorld<'_>,
        year: CosmicYear,
        _gifts: &[GiftKey],
    ) -> Result<(PoliticalMap, MapLore), SocietyFault> {
        if w.biosphere.species.is_empty() {
            return Err(SocietyFault::NoSpecies);
        }
        let m = self.map_of(w.planet, w.conditions, w.biosphere, year, TechTier::DEFAULT);
        let lore = Self::lore(&m);
        Ok((m, lore))
    }
    fn genesis_home(
        &self,
        w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        year: CosmicYear,
        head: &dyn Fn(&SpeciesProfile) -> Result<HeadFacts, String>,
        test: Option<&HomeTest<'_>>,
    ) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyFault> {
        let species = w.biosphere.species.first().ok_or(SocietyFault::NoSpecies)?;
        // The toy household is the same for every head; a caller who has no head gets no home.
        head(species).map_err(SocietyFault::Head)?;
        let m = self.map_of(w.planet, w.conditions, w.biosphere, year, spec.tier());
        let (city, home_days) = match test {
            None => (m.settlements.first().ok_or(SocietyFault::NoHome)?, None),
            Some(t) => {
                let tried: Vec<(&Settlement, u32)> = m
                    .settlements
                    .iter()
                    .filter_map(|s| Some((s, (t.lived)(species, s.lat, s.lon)?)))
                    .collect();
                let passed = tried.iter().find(|(_, d)| *d >= t.days);
                // the first of the longest: min_by_key keeps the first of equals
                let (s, d) = passed
                    .or_else(|| tried.iter().min_by_key(|(_, d)| std::cmp::Reverse(*d)))
                    .ok_or(SocietyFault::NoHome)?;
                (*s, Some(*d))
            }
        };
        let city = city.clone();
        let point = self.point_of(
            w.planet,
            &m,
            &PlaceQuery {
                settlement_id: city.settlement_id,
                roll: 0.0,
            },
        )?;
        let home = HomeSetup {
            city_id: city.settlement_id,
            city_kind: city.tier.clone(),
            housing: PropKey::new("house").unwrap(),
            occupation: PropKey::new("farmer").unwrap(),
            workplace: PropKey::new("field").unwrap(),
            address: "1 Mill Lane".into(),
            currency: CurrencyKey::new("coin").unwrap(),
            monthly_income: Money(100),
            monthly_rent: Money(10),
            savings: Money(0),
            people: vec![KnownPerson {
                person_id: PersonId(2),
                name: "Ana".into(),
                relation: RelationKey::new("mother").unwrap(),
                settlement_id: city.settlement_id,
                city: city.name.clone(),
                sex: Some(crate::scales::Sex::Female),
                occupation: Some(PropKey::new("weaver").unwrap()),
                in_town: false,
                age_years: None,
                lives_in: None,
                mother: None,
                father: None,
            }],
            belongings: vec![GoodId::new("knife").unwrap()],
            point,
            in_town: false,
            holder: None,
            land: None,
            store: None,
            houses: Vec::new(),
        };
        let lore = MapLore {
            species: Some(species.species_id),
            home_days,
            ..Self::lore(&m)
        };
        Ok((m, home, lore))
    }
    fn scene_point(
        &self,
        planet: &dyn PlanetHandle,
        m: &PoliticalMap,
        q: &PlaceQuery,
    ) -> Result<ScenePoint, SocietyFault> {
        self.point_of(planet, m, q)
    }
    fn genesis_map(
        &self,
        w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        _home_year: CosmicYear,
        year: CosmicYear,
    ) -> Result<(PoliticalMap, MapLore), SocietyFault> {
        let m = self.map_of(w.planet, w.conditions, w.biosphere, year, spec.tier());
        let lore = Self::lore(&m);
        Ok((m, lore))
    }
    fn genesis_counts(
        &self,
        w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        home_year: CosmicYear,
        year: CosmicYear,
    ) -> Result<GenesisCounts, SocietyFault> {
        let (m, lore) = self.genesis_map(w, spec, home_year, year)?;
        Ok(GenesisCounts::of(&m, &lore))
    }
    fn genesis_tech(
        &self,
        _w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        _home_year: CosmicYear,
        _to: i64,
    ) -> Result<(TechTier, Vec<(i64, TechTier)>), SocietyFault> {
        Ok((spec.tier(), vec![]))
    }
    fn point_at(
        &self,
        planet: &dyn PlanetHandle,
        m: &PoliticalMap,
        _lat: f64,
        lon: f64,
    ) -> Result<ScenePoint, SocietyFault> {
        let s = m
            .settlements
            .iter()
            .min_by(|a, b| {
                (a.lon - lon)
                    .abs()
                    .total_cmp(&(b.lon - lon).abs())
                    .then(a.settlement_id.cmp(&b.settlement_id))
            })
            .ok_or(SocietyFault::NoSettlement)?;
        self.point_of(
            planet,
            m,
            &PlaceQuery {
                settlement_id: s.settlement_id,
                roll: 0.5,
            },
        )
    }
    fn trip(
        &self,
        _planet: &dyn PlanetHandle,
        m: &PoliticalMap,
        from: &ScenePoint,
        settlement: SiteId,
    ) -> Result<Trip, NoLandRoute> {
        let to = m
            .settlement(settlement)
            .ok_or(NoLandRoute { to: settlement })?;
        let km = (to.lon - from.lon).abs() * 111.32;
        Ok(Trip {
            km,
            minutes: (km / 5.0 * 60.0).round() as u32,
            mode: TravelMode::Foot,
        })
    }
    fn polity(
        &self,
        w: &SocietyWorld<'_>,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<Box<dyn PolityQuery>, SocietyFault> {
        let (m, _) = self.political_map(w, year, gifts)?;
        Ok(Box::new(ToyPolity {
            year: year.0.floor() as i64,
            cells: m.settlements.iter().map(|s| s.cell).collect(),
            population: m.population,
        }))
    }
    fn genesis_polity(
        &self,
        w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        home_year: CosmicYear,
    ) -> Result<Box<dyn PolityQuery>, SocietyFault> {
        let (m, _) = self.genesis_map(w, spec, home_year, home_year)?;
        Ok(Box::new(ToyPolity {
            year: home_year.0.floor() as i64,
            cells: m.settlements.iter().map(|s| s.cell).collect(),
            population: m.population,
        }))
    }
    fn coexistence(
        &self,
        w: &SocietyWorld<'_>,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<Coexistence, SocietyFault> {
        let (m, _) = self.political_map(w, year, gifts)?;
        let species = w
            .biosphere
            .species
            .iter()
            .map(|p| SpeciesPolity {
                species_id: p.species_id,
                tier: m.tech,
                provinces: 1,
                sites: m.settlements.len() as u32,
                states: 1,
                people: m.population as f64,
                history: String::new(),
            })
            .collect();
        Ok(Coexistence {
            year: year.0.floor() as i64,
            species,
            contacts: vec![],
        })
    }
}

// ------------------------------------------------------------------ scene

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
struct ToyState {
    ms: i64,
    x: f64,
    y: f64,
    alive: bool,
}

struct ToyScene {
    req: SceneRequest,
    s: ToyState,
}

impl SceneHandle for ToyScene {
    fn now(&self) -> Instant {
        Instant::from_minute(self.req.minute) + Span::ms(self.s.ms)
    }
    fn fatal(&self) -> Option<FatalInfo> {
        (!self.s.alive).then(|| FatalInfo {
            cause: BodyEnvEventKind::Drowned,
            at_s: self.s.ms as f64 / 1000.0,
        })
    }
    fn request(&self) -> &SceneRequest {
        &self.req
    }
    fn step(&mut self, span: Span) -> Vec<MemoryRow> {
        self.s.ms += span.as_ms();
        let actor = ActorId::Person(PersonId(1));
        vec![MemoryRow::new(
            actor,
            FactId::new("scene.minutes").unwrap(),
            SimpleValue::int(self.s.ms / 60_000),
            self.now(),
            MemorySource::Seen,
        )]
    }
    fn perceive(&self) -> Observation {
        crate::control::tests::sample_obs()
    }
    fn can_do(&self, verb: &VerbKey) -> Result<(), RefuseReason> {
        match verb.as_str() {
            _ if !self.s.alive => Err(RefuseReason::BodyDown),
            "swim" if self.req.point.is_land => Err(RefuseReason::PlaceNoWater),
            _ => Ok(()),
        }
    }
    fn go(&mut self, bearing: Compass, metres: f64) -> bool {
        if !self.s.alive || !(metres.is_finite() && metres >= 0.0) {
            return false;
        }
        let r = we_core::math::to_rad(bearing.deg());
        self.s.x += metres * we_core::math::sin(r);
        self.s.y += metres * we_core::math::cos(r);
        true
    }
    fn fallen(&self) -> Vec<PersonId> {
        Vec::new()
    }
    fn body_alive(&self) -> bool {
        self.s.alive
    }
    fn body_xy(&self) -> Xy {
        Xy::new(self.s.x, self.s.y)
    }
    fn walking(&self) -> bool {
        false
    }
    fn alive(&self) -> u32 {
        u32::from(self.s.alive)
    }
    fn dump(&self) -> SceneSnapshot {
        SceneSnapshot {
            state: SimpleValue::of(&self.s).expect("simple"),
            fingerprint: self.fingerprint(),
        }
    }
    fn fingerprint(&self) -> Hash128 {
        fp(&(&self.req, &self.s))
    }
}

struct ToyScenes;

impl ScenePort for ToyScenes {
    fn open(&self, req: &SceneRequest, saved: Option<&SceneSnapshot>) -> Box<dyn SceneHandle> {
        let start = req.spot.unwrap_or(Xy::new(0.0, 0.0));
        let s = saved
            .and_then(|d| serde_json::from_value::<ToyState>(d.state.get().clone()).ok())
            .unwrap_or(ToyState {
                ms: 0,
                x: start.x,
                y: start.y,
                alive: true,
            });
        Box::new(ToyScene {
            req: req.clone(),
            s,
        })
    }
}

// ------------------------------------------------------------------ body timing

/// What the toy timing knows of a body.
struct ToyMover {
    /// Fine use of the hands 0..1; 0 = no usable hand.
    hands: f64,
    /// Walking speed under the present load on the present ground, m/s; 0 = cannot walk.
    walk_ms: f64,
}

struct ToyTiming {
    bodies: BTreeMap<ActorId, ToyMover>,
}

impl BodyTiming for ToyTiming {
    fn action_seconds(&self, who: ActorId, act: TimedAct) -> Option<f64> {
        const STEP_M: f64 = 0.75;
        let b = self.bodies.get(&who)?;
        let by_hand = |base_s: f64| (b.hands > 0.0).then(|| base_s / b.hands);
        match act {
            TimedAct::Take | TimedAct::HandOver | TimedAct::DoorClose | TimedAct::Bolt => {
                by_hand(1.0)
            }
            TimedAct::DoorOpen => by_hand(1.5),
            TimedAct::KeyInLock => by_hand(3.0),
            TimedAct::Round => Some(crate::fight::ROUND_S),
            TimedAct::Step { n } => (b.walk_ms > 0.0).then(|| f64::from(n) * STEP_M / b.walk_ms),
        }
    }
}

// ------------------------------------------------------------------ tests

fn world() -> (ToyCosmos, PlanetRef, PlanetConditions, Biosphere) {
    let cos = ToyCosmos::new();
    let r = cos
        .genesis_world(WorldSeed(42), &GenesisSpec::default())
        .unwrap();
    let c = cos.conditions(&r).unwrap();
    let b = ToyLife
        .biosphere(&c, cos.snapshot_year(&r).unwrap())
        .unwrap()
        .expect("minds");
    (cos, r, c, b)
}

#[test]
fn planet_and_cosmos_contracts() {
    let (cos, r, c, _) = world();
    assert!(cos.may_host(&r).unwrap());
    assert!(c.check().is_ok(), "{:?}", c.errors());
    // Same ref -> same fingerprint, through the cache and after eviction.
    let fp1 = cos.planet(&r).unwrap().fingerprint();
    for k in 0..4 {
        cos.planet(&cos.planet_ref(WorldSeed(42), [9, 9, 9, 9, k]).unwrap())
            .unwrap();
    }
    assert!(cos.cache_info().planets <= cos.cache_info().limit);
    assert_eq!(cos.planet(&r).unwrap().fingerprint(), fp1);
    assert_eq!(ToyCosmos::new().planet(&r).unwrap().fingerprint(), fp1);
    // A different seed gives a different planet.
    assert_ne!(
        cos.planet_ref(WorldSeed(43), r.path).unwrap().planet_id,
        r.planet_id
    );
    // may_host false GUARANTEES no life.
    for pr in cos.planets_of(WorldSeed(42), [0, 0, 0, 0]).unwrap() {
        if !cos.may_host(&pr).unwrap() {
            let pc = cos.conditions(&pr).unwrap();
            assert!(!pc.has_life && pc.minds_from.is_none());
            assert!(ToyLife.biosphere(&pc, CosmicYear(4.6e9)).unwrap().is_none());
            assert_eq!(cos.window(&pr).unwrap(), LifeWindow::default());
        }
    }
    // Bad input is an error, never folded into another planet or a panic.
    assert!(matches!(
        cos.planet_ref(WorldSeed(42), [-1, 0, 0, 0, 0]),
        Err(PortError::BadAddress(_))
    ));
    let forged = PlanetRef {
        planet_id: PlanetId(r.planet_id.0 ^ 1),
        ..r.clone()
    };
    assert_eq!(cos.conditions(&forged), Err(PortError::ForgedRef));
    let p = cos.planet(&r).unwrap();
    let card = p.card();
    assert!(card.check().is_ok());
    assert!(p.cell(CellId(card.cells)).is_none());
    let s = p.sample(0.0, 10.0);
    assert_eq!(s.cell, p.nearest(0.0, 10.0));
    let patch = p.refine(0.0, 10.0, RefineLevel::City, REFINE_N);
    assert!(patch.check().is_ok());
    assert_eq!(patch, p.refine(0.0, 10.0, RefineLevel::City, REFINE_N));
    let cols = p.columns();
    assert_eq!(cols.errors(), vec![], "MUST pass PlanetColumns::errors");
    assert_eq!(cols.cells(), card.cells as usize);
    assert_eq!(
        cols,
        p.columns(),
        "columns are a pure function of the planet"
    );
}

#[test]
fn life_contracts() {
    let (_, _, c, b) = world();
    assert!(b.check().is_ok());
    assert!(b.has_human());
    let p = &b.species[0];
    assert!(p.check().is_ok(), "{:?}", p.errors());
    let st = Stream::root(WorldSeed(7)).sub("young");
    let d1 = ToyLife.young_body(p, st).unwrap();
    assert_eq!(
        d1,
        ToyLife.young_body(p, st).unwrap(),
        "same stream, same body"
    );
    assert!(d1.check().is_ok());
    let spec = GenesisSpec {
        sex: Some(Sex::Female),
        age_years: Some(30.0),
        ..GenesisSpec::default()
    };
    let g = ToyLife.genesis_body(p, &spec, st).unwrap();
    assert_eq!(
        (g.sex, g.age_years, g.stage),
        (Sex::Female, 30.0, LifeStage::Adult)
    );
    assert!(
        ToyLife
            .genesis_biosphere(&c, &spec, b.year)
            .unwrap()
            .genesis
    );
    let f = ToyLife.body_facts(p, WorldSeed(7), 30.0).unwrap();
    assert!(f.check().is_ok());
    assert_eq!(f, ToyLife.body_facts(p, WorldSeed(7), 30.0).unwrap());
    assert_eq!(ToyLife.brain_power(p, 40.0).unwrap(), 1.0);
    // Bad input is an error, never "no humans", "no minds" or a made-up value.
    let lifeless = PlanetConditions {
        minds_from: None,
        ..c.clone()
    };
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let year = CosmicYear(bad);
        assert!(
            matches!(ToyLife.biosphere(&c, year), Err(PortError::BadArg(_))),
            "{bad}"
        );
        assert!(
            matches!(
                ToyLife.biosphere(&lifeless, year),
                Err(PortError::BadArg(_))
            ),
            "{bad}"
        );
        assert!(
            matches!(
                ToyLife.genesis_biosphere(&c, &spec, year),
                Err(PortError::BadArg(_))
            ),
            "{bad}"
        );
    }
    for bad in [f64::NAN, f64::INFINITY, -1.0] {
        let asked = GenesisSpec {
            age_years: Some(bad),
            ..GenesisSpec::default()
        };
        assert!(
            matches!(
                ToyLife.genesis_body(p, &asked, st),
                Err(PortError::BadArg(_))
            ),
            "{bad}"
        );
        assert!(
            matches!(
                ToyLife.body_facts(p, WorldSeed(7), bad),
                Err(PortError::BadArg(_))
            ),
            "{bad}"
        );
        assert!(
            matches!(ToyLife.brain_power(p, bad), Err(PortError::BadArg(_))),
            "{bad}"
        );
    }
}

/// The head every caller of these tests brings.
fn grown(_: &SpeciesProfile) -> Result<HeadFacts, String> {
    Ok(HeadFacts {
        age_years: 30.0,
        sex: Sex::Female,
        work_age_y: 12.0,
        partner_age_y: 17.0,
    })
}

#[test]
fn society_contracts() {
    let (cos, r, c, b) = world();
    let planet = cos.planet(&r).unwrap();
    let tech = crate::genesis::TechConfig::default();
    let w = SocietyWorld {
        planet: planet.as_ref(),
        conditions: &c,
        biosphere: &b,
        tech: &tech,
    };
    let (m, lore) = ToySociety.political_map(&w, b.year, &[]).unwrap();
    assert_eq!(population_errors(&m), vec![], "MUST pass population_errors");
    assert!(m.check().is_ok());
    assert!(
        m.settlements
            .iter()
            .all(|s| lore.site_reasons.contains_key(&s.settlement_id)),
        "lore covers every settlement"
    );
    let spec = GenesisSpec::default();
    let (gm, home, home_lore) = ToySociety
        .genesis_home(&w, &spec, b.year, &grown, None)
        .unwrap();
    let hs = HomeSpec {
        species_id: b.species[0].species_id,
        tech: spec.tier(),
    };
    assert_eq!(home_setup_errors(&hs, &home, &gm), vec![]);
    assert!(home.check().is_ok());
    let (gm2, map_lore) = ToySociety.genesis_map(&w, &spec, b.year, b.year).unwrap();
    assert_eq!(gm2, gm, "same history as genesis_home");
    assert_eq!(
        home_lore.species,
        Some(b.species[0].species_id),
        "the home names its genesis species"
    );
    assert_eq!(home_lore.home_days, None, "no test, no days");
    assert_eq!(
        map_lore.species, None,
        "a map without a home has no genesis species"
    );
    let counts = ToySociety
        .genesis_counts(&w, &spec, b.year, b.year)
        .unwrap();
    assert_eq!(
        counts,
        GenesisCounts::of(&gm, &map_lore),
        "the counts of the genesis map"
    );
    assert_eq!(
        (counts.countries.len(), counts.owners.len()),
        (gm.countries.len(), gm.settlements.len())
    );
    // The tech timeline agrees with the genesis map, for a tier other than the default too.
    for tech in [spec.tier(), TechTier::Bronze] {
        let asked = GenesisSpec {
            tech: Some(tech),
            ..spec.clone()
        };
        let (map, _) = ToySociety.genesis_map(&w, &asked, b.year, b.year).unwrap();
        let to = b.year.0.floor() as i64 + 100;
        assert_eq!(
            ToySociety.genesis_tech(&w, &asked, b.year, to).unwrap(),
            (map.tech, vec![]),
            "{tech}"
        );
        assert_eq!(map.tech, tech);
    }
    // Nowhere is lived in: the best of the bad ones is the home, and its lore tells the days.
    let hard = HomeTest {
        days: 10,
        lived: &|_, _, _| Some(0),
        water: &|_, _| true,
    };
    let (_, at, hard_lore) = ToySociety
        .genesis_home(&w, &spec, b.year, &grown, Some(&hard))
        .unwrap();
    assert_eq!(
        (at.city_id, hard_lore.home_days),
        (gm.settlements[0].settlement_id, Some(0)),
        "ties go to the first drawn"
    );
    // The first that passes wins over one drawn before it that does not.
    let second = gm.settlements[1].clone();
    let lived = |p: &SpeciesProfile, _: f64, lon: f64| {
        assert_eq!(
            p.species_id, b.species[0].species_id,
            "the test is asked for the species of the home"
        );
        Some(if lon == second.lon { 10 } else { 9 })
    };
    let (_, at, lore10) = ToySociety
        .genesis_home(
            &w,
            &spec,
            b.year,
            &grown,
            Some(&HomeTest {
                days: 10,
                lived: &lived,
                water: &|_, _| true,
            }),
        )
        .unwrap();
    assert_eq!(
        (at.city_id, lore10.home_days),
        (second.settlement_id, Some(10))
    );
    // Places nobody knows give an error, not a degenerate home; so does a head that cannot be made.
    let unknown = HomeTest {
        days: 10,
        lived: &|_, _, _| None,
        water: &|_, _| true,
    };
    assert_eq!(
        ToySociety
            .genesis_home(&w, &spec, b.year, &grown, Some(&unknown))
            .err(),
        Some(SocietyFault::NoHome)
    );
    let nobody = |_: &SpeciesProfile| -> Result<HeadFacts, String> { Err("no such head".into()) };
    assert_eq!(
        ToySociety
            .genesis_home(&w, &spec, b.year, &nobody, None)
            .err(),
        Some(SocietyFault::Head("no such head".into()))
    );
    let pt = ToySociety
        .point_at(planet.as_ref(), &gm, 0.0, home.point.lon)
        .unwrap();
    assert_eq!(pt.settlement_id, home.city_id);
    assert!(pt.check().is_ok());
    let bad_roll = PlaceQuery {
        settlement_id: home.city_id,
        roll: 1.0,
    };
    assert_eq!(
        ToySociety.scene_point(planet.as_ref(), &gm, &bad_roll),
        Err(SocietyFault::BadRoll)
    );
    let other = gm.settlements[1].settlement_id;
    let t = ToySociety
        .trip(planet.as_ref(), &gm, &home.point, other)
        .unwrap();
    assert!(t.km > 0.0 && t.minutes > 0);
    let nowhere = SiteId {
        cell: CellId(999),
        nth: 0,
    };
    assert_eq!(
        ToySociety.trip(planet.as_ref(), &gm, &home.point, nowhere),
        Err(NoLandRoute { to: nowhere })
    );
    // The polity facade: time runs forward only; the home cell belongs to a state with a card.
    let mut pw = ToySociety.genesis_polity(&w, &spec, b.year).unwrap();
    let state = pw.state_of(home.point.cell).expect("home cell has a state");
    let y0 = pw.year();
    pw.advance(2.0).unwrap();
    assert_eq!(pw.year(), y0 + 2);
    assert!(pw.advance(-1.0).is_err());
    assert!(pw.state_card(state).unwrap().alive);
    // The guards of a state are those of its settlements; an unknown place is an error, not a place without guards.
    let guards: u64 = gm
        .settlements
        .iter()
        .map(|s| pw.settlement_guard(s.settlement_id).unwrap())
        .sum();
    assert_eq!(guards, pw.state_card(state).unwrap().guard);
    assert_eq!(
        pw.settlement_guard(nowhere),
        Err(SocietyFault::UnknownSettlement)
    );
    for s in &gm.settlements {
        assert_eq!(pw.settlement_grain(s.settlement_id), Ok(1.0));
        assert!(pw.settlement_facts(s.settlement_id).unwrap().iron_price > 0.0);
        assert_eq!(
            pw.people_factor(s.settlement_id),
            Ok(PeopleFactor {
                moved: 1.0,
                lost: 1.0
            })
        );
        assert!(pw.language_of(s.cell).is_some());
    }
    assert_eq!(
        pw.settlement_grain(nowhere),
        Err(SocietyFault::UnknownSettlement)
    );
    assert_eq!(
        pw.settlement_facts(nowhere),
        Err(SocietyFault::UnknownSettlement)
    );
    assert_eq!(
        pw.people_factor(nowhere),
        Err(SocietyFault::UnknownSettlement)
    );
    assert_eq!(pw.language_of(nowhere.cell), None);
    let spots = pw.provinces();
    assert!(
        !spots.is_empty() && spots.windows(2).all(|x| x[0].id < x[1].id),
        "ascending"
    );
    assert!(spots.iter().all(|x| pw.state_of(x.cell).is_some()));
    pw.feed(PolityYearInput::default());
    pw.advance(1.0).unwrap();
    // The events of a known place are a list; an unknown place is an error.
    let (t0, t1) = (y0 as f64, y0 as f64 + 2.0);
    assert!(pw.events_for(PolityPlace::State(state), t0, t1).is_ok());
    assert_eq!(
        pw.events_for(PolityPlace::Settlement(u32::MAX), t0, t1),
        Err(SocietyFault::UnknownSettlement)
    );
    for (place, what) in [
        (PolityPlace::State(u32::MAX), "state"),
        (PolityPlace::Province(u32::MAX), "province"),
    ] {
        assert_eq!(
            pw.events_for(place, t0, t1),
            Err(SocietyFault::Polity(format!("unknown {what} {}", u32::MAX)))
        );
    }
    let co = ToySociety.coexistence(&w, b.year, &[]).unwrap();
    assert_eq!(co.species.len(), b.species.len());
    // A broken map is caught.
    let mut bad = m.clone();
    bad.settlements[0].urban += 1;
    assert!(!population_errors(&bad).is_empty());
}

#[test]
fn planet_columns_catch_bad_rows() {
    let (cos, r, _, _) = world();
    let good = cos.planet(&r).unwrap().columns();
    let mut short = good.clone();
    short.iron.pop();
    assert!(!short.errors().is_empty(), "a short column is refused");
    let mut rich = good.clone();
    rich.coal[0] = 1.5;
    assert!(
        !rich.errors().is_empty(),
        "a resource outside 0..1 is refused"
    );
    let mut area = good.clone();
    area.area_frac[0] += 0.5;
    assert!(!area.errors().is_empty(), "cell areas must sum to 1");
    let fields = |c: &PlanetColumns| c.errors().iter().map(|e| e.field()).collect::<Vec<_>>();
    let mut next = good.clone();
    next.next[0] = Some(CellId(good.cells() as u32));
    assert_eq!(
        fields(&next),
        vec![Some("columns.next")],
        "a downstream cell outside the planet is refused"
    );
    let mut flow = good;
    flow.flow_km3y[0] = -1.0;
    assert_eq!(
        fields(&flow),
        vec![Some("columns.flow_km3y")],
        "a negative discharge is refused"
    );
}

#[test]
fn scene_contracts() {
    let (cos, r, c, b) = world();
    let planet = cos.planet(&r).unwrap();
    let tech = crate::genesis::TechConfig::default();
    let w = SocietyWorld {
        planet: planet.as_ref(),
        conditions: &c,
        biosphere: &b,
        tech: &tech,
    };
    let (_, home, _) = ToySociety
        .genesis_home(&w, &GenesisSpec::default(), b.year, &grown, None)
        .unwrap();
    let req = SceneRequest {
        seed: WorldSeed(42),
        minute: Minute(600),
        place_key: SceneKey::new("street").unwrap(),
        point: home.point.clone(),
        body: ToyLife
            .genesis_body(
                &b.species[0],
                &GenesisSpec::default(),
                Stream::root(WorldSeed(42)).sub("body"),
            )
            .unwrap(),
        roster: vec![SpeciesCount {
            species_id: b.species[0].species_id,
            people: 3,
        }],
        contacts: vec![],
        spot: None,
    };
    assert!(req.check().is_ok());
    let port: &dyn ScenePort = &ToyScenes;
    let mut a = port.open(&req, None);
    assert_eq!(a.request(), &req);
    assert!(a.go(Compass::new(90.0), 10.0));
    let rows = a.step(Span::seconds(3));
    assert!(rows.iter().all(|x| x.check().is_ok()));
    assert_eq!(
        a.can_do(&VerbKey::new("swim").unwrap()),
        Err(RefuseReason::PlaceNoWater)
    );
    assert!(a.can_do(&VerbKey::new("walk").unwrap()).is_ok());
    // dump -> open resumes exactly.
    let snap = a.dump();
    let mut b2 = port.open(&req, Some(&snap));
    assert_eq!(b2.fingerprint(), snap.fingerprint);
    assert_eq!(b2.now(), a.now());
    assert_eq!(a.step(Span::minutes(1)), b2.step(Span::minutes(1)));
    assert_eq!(a.fingerprint(), b2.fingerprint());
    assert!((a.body_xy().x - 10.0).abs() < 1e-9 && a.body_xy().y.abs() < 1e-9);
    assert!(a.body_alive() && a.fatal().is_none() && a.alive() == 1 && a.fallen().is_empty());
    // perceive gives only handles: no world id text in the observation.
    let o = a.perceive();
    let j = serde_json::to_string(&o).unwrap();
    assert!(!j.contains("\"person\":") && !j.contains("planet_id") && !j.contains("settlement_id"));
    assert!(o.id_leaks().is_empty(), "{:?}", o.id_leaks());
}

#[test]
fn body_timing_contracts() {
    let hale = ActorId::Person(PersonId(1));
    let hurt = ActorId::Person(PersonId(2));
    let bound = ActorId::Person(PersonId(3));
    let toy = ToyTiming {
        bodies: BTreeMap::from([
            (
                hale,
                ToyMover {
                    hands: 1.0,
                    walk_ms: 1.5,
                },
            ),
            (
                hurt,
                ToyMover {
                    hands: 0.5,
                    walk_ms: 0.75,
                },
            ),
            (
                bound,
                ToyMover {
                    hands: 0.0,
                    walk_ms: 0.0,
                },
            ),
        ]),
    };
    let port: &dyn BodyTiming = &toy;
    let by_hand = [
        TimedAct::Take,
        TimedAct::HandOver,
        TimedAct::DoorOpen,
        TimedAct::DoorClose,
        TimedAct::Bolt,
        TimedAct::KeyInLock,
    ];
    for act in by_hand {
        let s = port.action_seconds(hale, act).expect("a hale body can");
        assert!(s.is_finite() && s > 0.0, "{act:?}");
        // The answer already holds the slow hand, once.
        assert_eq!(port.action_seconds(hurt, act), Some(2.0 * s), "{act:?}");
        // No usable hand: the act is impossible, not infinitely long.
        assert_eq!(port.action_seconds(bound, act), None, "{act:?}");
    }
    assert_eq!(port.action_seconds(hale, TimedAct::KeyInLock), Some(3.0));
    // Steps follow the walk of the body and their number.
    assert_eq!(
        port.action_seconds(hale, TimedAct::Step { n: 1 }),
        Some(0.5)
    );
    assert_eq!(
        port.action_seconds(hale, TimedAct::Step { n: 4 }),
        Some(2.0)
    );
    assert_eq!(
        port.action_seconds(hurt, TimedAct::Step { n: 1 }),
        Some(1.0)
    );
    assert_eq!(port.action_seconds(bound, TimedAct::Step { n: 1 }), None);
    // A round lasts the same for every body.
    assert_eq!(
        port.action_seconds(hale, TimedAct::Round),
        Some(crate::fight::ROUND_S)
    );
    assert_eq!(
        port.action_seconds(hurt, TimedAct::Round),
        Some(crate::fight::ROUND_S)
    );
    // A body the port does not know has no duration at all, a creature with a person's number included.
    for who in [
        ActorId::Person(PersonId(9)),
        ActorId::Creature(CreatureId(1)),
    ] {
        for act in by_hand
            .into_iter()
            .chain([TimedAct::Round, TimedAct::Step { n: 1 }])
        {
            assert_eq!(port.action_seconds(who, act), None, "{who:?} {act:?}");
        }
    }
}
