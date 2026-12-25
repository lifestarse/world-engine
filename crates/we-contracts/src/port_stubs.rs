//! Deterministic toy implementations of every port trait (s01 4.1 asks for a stub test per trait). They show
//! the contract each port must keep: same inputs + seed -> same outputs, query methods never mutate, cheap
//! guarantees ("may_host false = no life") hold, society outputs pass the consistency checks, and a scene
//! dump resumes exactly. Test-only; downstream crates implement the real ports.

use crate::consistency::{home_setup_errors, population_errors};
use crate::control::Observation;
use crate::genesis::{GenesisSpec, GiftKey, HomeSpec, TechTier};
use crate::keys::*;
use crate::ports::*;
use crate::scales::*;
use crate::simple::SimpleValue;
use crate::validate::Record;
use crate::world::*;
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
        self.stream().range_f64(("elev", u64::from(i)), -2000.0, 3000.0).round()
    }
    fn lon_of(&self, i: u32) -> f64 {
        -180.0 + 360.0 * (f64::from(i) + 0.5) / f64::from(self.cells)
    }
}

impl PlanetHandle for ToyPlanet {
    fn card(&self) -> PlanetCard {
        let land = (0..self.cells).filter(|i| self.elev(*i) > 0.0).count() as f64 / f64::from(self.cells);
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
            neighbors: vec![CellId((i.0 + self.cells - 1) % self.cells), CellId((i.0 + 1) % self.cells)],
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
        let elev: Vec<f64> = (0..n * n).map(|k| base + s.range_f64(("e", u64::from(k)), -5.0, 5.0)).collect();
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
        ToyCosmos { cache: RefCell::new(BTreeMap::new()), limit: 2 }
    }
}

impl PlanetCosmos for ToyCosmos {
    fn genesis_world(&self, seed: WorldSeed, _spec: &GenesisSpec) -> PlanetRef {
        // The first hosting planet of system 0.
        (0..).map(|k| self.planet_ref(seed, [0, 0, 0, 0, k])).find(|r| self.may_host(r)).expect("some planet hosts")
    }
    fn planet_ref(&self, seed: WorldSeed, path: [i64; 5]) -> PlanetRef {
        let h = fp(&(seed, path)).low_u64() >> 1; // 63-bit hash id
        PlanetRef { seed, path, planet_id: PlanetId(h) }
    }
    fn planets_of(&self, seed: WorldSeed, system: [i64; 4]) -> Vec<PlanetRef> {
        let n = Stream::root(seed).sub("planets").below(fp(&system).low_u64(), 6) as i64 + 1;
        (0..n).map(|k| self.planet_ref(seed, [system[0], system[1], system[2], system[3], k])).collect()
    }
    fn may_host(&self, r: &PlanetRef) -> bool {
        r.path[4] % 2 == 1
    }
    fn conditions(&self, r: &PlanetRef) -> PlanetConditions {
        let life = self.may_host(r);
        let card = self.planet(r).card();
        PlanetConditions {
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
            solar_day_h: card.solar_day_h,
            year_days: card.year_days,
            has_life: life,
            land_plants: life,
            biosphere_from: life.then_some(CosmicYear(1.0e9)),
            minds_from: life.then_some(CosmicYear(4.0e9)),
            life_until: life.then_some(CosmicYear(5.5e9)),
            fingerprint: card.fingerprint,
        }
    }
    fn planet(&self, r: &PlanetRef) -> Arc<dyn PlanetHandle> {
        let mut c = self.cache.borrow_mut();
        if let Some(p) = c.get(r) {
            return p.clone();
        }
        if c.len() >= self.limit {
            let first = c.keys().next().cloned().expect("non-empty");
            c.remove(&first);
        }
        let p = Arc::new(ToyPlanet { r: r.clone(), cells: 16 });
        c.insert(r.clone(), p.clone());
        p
    }
    fn cache_info(&self) -> CacheInfo {
        CacheInfo { planets: self.cache.borrow().len(), limit: self.limit }
    }
    fn snapshot_year(&self, _r: &PlanetRef) -> CosmicYear {
        CosmicYear(4.6e9)
    }
    fn window(&self, r: &PlanetRef) -> LifeWindow {
        let life = self.may_host(r);
        LifeWindow { minds_from: life.then_some(CosmicYear(4.0e9)), life_until: life.then_some(CosmicYear(5.5e9)) }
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
    BodyDraft { species_id: p.species_id, age_years: age, span_years: p.lifespan_y, sex, stage, phase: 0 }
}

impl Life for ToyLife {
    fn may_have_humans(&self, r: &PlanetRef, year: CosmicYear) -> bool {
        ToyCosmos::new().window(r).minds_from.is_some_and(|m| m.0 <= year.0)
    }
    fn biosphere(&self, c: &PlanetConditions, year: CosmicYear) -> Option<Biosphere> {
        let minds = c.minds_from?;
        (year.0 >= minds.0 && c.life_until.is_none_or(|u| year.0 < u.0)).then(|| Biosphere {
            planet: c.planet.clone(),
            epoch: 0,
            year,
            species: vec![human()],
            shares: vec![1.0],
            genesis: false,
        })
    }
    fn genesis_biosphere(&self, c: &PlanetConditions, _spec: &GenesisSpec, year: CosmicYear) -> Biosphere {
        Biosphere { planet: c.planet.clone(), epoch: 0, year, species: vec![human()], shares: vec![1.0], genesis: true }
    }
    fn body_facts(&self, p: &SpeciesProfile, seed: WorldSeed, age_years: f64) -> BodyFacts {
        let imprint = Stream::root(seed).sub("imprint").unit(p.species_id.0);
        BodyFacts { species_id: p.species_id, is_human: p.is_human, solo_mind: p.solo_mind, imprint, age_years }
    }
    fn young_body(&self, p: &SpeciesProfile, rng: Stream) -> BodyDraft {
        let sex = if rng.chance("sex", 0.5) { Sex::Female } else { Sex::Male };
        draft(p, sex, rng.range_f64("age", 0.0, p.maturity_y))
    }
    fn genesis_body(&self, spec: &GenesisSpec, rng: Stream) -> BodyDraft {
        let p = human();
        let sex = spec.sex.unwrap_or(if rng.chance("sex", 0.5) { Sex::Female } else { Sex::Male });
        let age = spec.age_years.unwrap_or_else(|| rng.range_f64("age", p.maturity_y, 40.0));
        draft(&p, sex, age)
    }
    fn brain_power(&self, p: &SpeciesProfile, age_years: f64) -> f64 {
        (age_years / p.maturity_y).clamp(0.0, 1.0)
    }
}

// ------------------------------------------------------------------ society

struct ToySociety;

const POP: [u64; 2] = [1200, 300];

impl ToySociety {
    fn map_of(&self, planet: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, year: CosmicYear, tech: TechTier) -> PoliticalMap {
        let card = planet.card();
        let land: Vec<CellInfo> = (0..card.cells).filter_map(|i| planet.cell(CellId(i))).filter(|x| x.is_land).take(2).collect();
        let sp = b.species[0].species_id;
        let country = PolityId(1);
        let province = ProvinceId(1);
        let settlements: Vec<Settlement> = land
            .iter()
            .zip(POP)
            .enumerate()
            .map(|(k, (cell, pop))| Settlement {
                settlement_id: SiteId { cell: cell.cell, nth: 0 },
                name: format!("Town{k}"),
                tier: TierKey::new(if k == 0 { "town" } else { "village" }).unwrap(),
                lat: cell.center.lat_deg,
                lon: cell.center.lon_deg,
                cell: cell.cell,
                population: pop,
                urban: pop * 2 / 3,
                rural: pop - pop * 2 / 3,
                species: vec![SpeciesCount { species_id: sp, people: pop }],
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
            by_species: vec![SpeciesCount { species_id: sp, people: total }],
            countries: settlements
                .first()
                .map(|s| Country { country_id: country, name: "Realm".into(), capital_id: s.settlement_id, population: total, province_ids: vec![province] })
                .into_iter()
                .collect(),
            provinces: vec![Province { province_id: province, name: "March".into(), country_id: Some(country), population: total, settlement_ids: settlements.iter().map(|s| s.settlement_id).collect() }],
            settlements,
        }
    }
}

impl Society for ToySociety {
    fn political_map(&self, planet: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, year: CosmicYear, _gifts: &[GiftKey]) -> PoliticalMap {
        self.map_of(planet, c, b, year, TechTier::DEFAULT)
    }
    fn genesis_home(&self, planet: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, year: CosmicYear) -> (PoliticalMap, HomeSetup) {
        let m = self.map_of(planet, c, b, year, spec.tech);
        let city = m.settlements[0].clone();
        let point = self.scene_point(planet, &m, &PlaceQuery { settlement_id: city.settlement_id, roll: 0.0 });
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
            people: vec![KnownPerson { person_id: PersonId(2), name: "Ana".into(), relation: RelationKey::new("mother").unwrap(), settlement_id: city.settlement_id, city: city.name.clone(), sex: Some(crate::scales::Sex::Female) }],
            belongings: vec![GoodId::new("knife").unwrap()],
            point,
        };
        (m, home)
    }
    fn scene_point(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, q: &PlaceQuery) -> ScenePoint {
        let s = m.settlement(q.settlement_id).expect("settlement of the map");
        let cell = planet.cell(s.cell).expect("cell");
        let p = m.province(s.province_id).expect("province");
        let country = s.country_id.and_then(|id| m.country(id));
        ScenePoint {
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
        }
    }
    fn genesis_map(&self, planet: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, _home_year: CosmicYear, year: CosmicYear) -> PoliticalMap {
        self.map_of(planet, c, b, year, spec.tech)
    }
    fn point_at(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, _lat: f64, lon: f64) -> ScenePoint {
        let s = m.settlements.iter().min_by(|a, b| (a.lon - lon).abs().total_cmp(&(b.lon - lon).abs()).then(a.settlement_id.cmp(&b.settlement_id))).expect("settlements");
        self.scene_point(planet, m, &PlaceQuery { settlement_id: s.settlement_id, roll: 0.5 })
    }
    fn trip(&self, _planet: &dyn PlanetHandle, m: &PoliticalMap, from: &ScenePoint, settlement: SiteId) -> Result<Trip, NoLandRoute> {
        let to = m.settlement(settlement).ok_or(NoLandRoute { to: settlement })?;
        let km = (to.lon - from.lon).abs() * 111.32;
        Ok(Trip { km, minutes: (km / 5.0 * 60.0).round() as u32, mode: TravelMode::Foot })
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
        (!self.s.alive).then(|| FatalInfo { cause: BodyEnvEventKind::Drowned, at_s: self.s.ms as f64 / 1000.0 })
    }
    fn request(&self) -> &SceneRequest {
        &self.req
    }
    fn step(&mut self, span: Span) -> Vec<MemoryRow> {
        self.s.ms += span.as_ms();
        let actor = ActorId::Person(PersonId(1));
        vec![MemoryRow::new(actor, FactId::new("scene.minutes").unwrap(), SimpleValue::int(self.s.ms / 60_000), self.now(), MemorySource::Seen)]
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
        SceneSnapshot { state: SimpleValue::of(&self.s).expect("simple"), fingerprint: self.fingerprint() }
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
            .unwrap_or(ToyState { ms: 0, x: start.x, y: start.y, alive: true });
        Box::new(ToyScene { req: req.clone(), s })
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
            TimedAct::Take | TimedAct::HandOver | TimedAct::DoorClose | TimedAct::Bolt => by_hand(1.0),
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
    let r = cos.genesis_world(WorldSeed(42), &GenesisSpec::default());
    let c = cos.conditions(&r);
    let b = ToyLife.biosphere(&c, cos.snapshot_year(&r)).expect("minds");
    (cos, r, c, b)
}

#[test]
fn planet_and_cosmos_contracts() {
    let (cos, r, c, _) = world();
    assert!(cos.may_host(&r));
    assert!(c.check().is_ok(), "{:?}", c.errors());
    // Same ref -> same fingerprint, through the cache and after eviction.
    let fp1 = cos.planet(&r).fingerprint();
    for k in 0..4 {
        cos.planet(&cos.planet_ref(WorldSeed(42), [9, 9, 9, 9, k]));
    }
    assert!(cos.cache_info().planets <= cos.cache_info().limit);
    assert_eq!(cos.planet(&r).fingerprint(), fp1);
    assert_eq!(ToyCosmos::new().planet(&r).fingerprint(), fp1);
    // A different seed gives a different planet.
    assert_ne!(cos.planet_ref(WorldSeed(43), r.path).planet_id, r.planet_id);
    // may_host false GUARANTEES no life.
    for pr in cos.planets_of(WorldSeed(42), [0, 0, 0, 0]) {
        if !cos.may_host(&pr) {
            let pc = cos.conditions(&pr);
            assert!(!pc.has_life && pc.minds_from.is_none());
            assert!(ToyLife.biosphere(&pc, CosmicYear(4.6e9)).is_none());
            assert!(!ToyLife.may_have_humans(&pr, CosmicYear(4.6e9)));
            assert_eq!(cos.window(&pr), LifeWindow::default());
        }
    }
    let p = cos.planet(&r);
    let card = p.card();
    assert!(card.check().is_ok());
    assert!(p.cell(CellId(card.cells)).is_none());
    let s = p.sample(0.0, 10.0);
    assert_eq!(s.cell, p.nearest(0.0, 10.0));
    let patch = p.refine(0.0, 10.0, RefineLevel::City, REFINE_N);
    assert!(patch.check().is_ok());
    assert_eq!(patch, p.refine(0.0, 10.0, RefineLevel::City, REFINE_N));
}

#[test]
fn life_contracts() {
    let (_, r, c, b) = world();
    assert!(b.check().is_ok());
    assert!(b.has_human());
    assert!(ToyLife.may_have_humans(&r, b.year));
    let p = &b.species[0];
    let st = Stream::root(WorldSeed(7)).sub("young");
    let d1 = ToyLife.young_body(p, st);
    assert_eq!(d1, ToyLife.young_body(p, st), "same stream, same body");
    assert!(d1.check().is_ok());
    let spec = GenesisSpec { sex: Some(Sex::Female), age_years: Some(30.0), ..GenesisSpec::default() };
    let g = ToyLife.genesis_body(&spec, st);
    assert_eq!((g.sex, g.age_years, g.stage), (Sex::Female, 30.0, LifeStage::Adult));
    assert!(ToyLife.genesis_biosphere(&c, &spec, b.year).genesis);
    let f = ToyLife.body_facts(p, WorldSeed(7), 30.0);
    assert!(f.check().is_ok());
    assert_eq!(f, ToyLife.body_facts(p, WorldSeed(7), 30.0));
    assert_eq!(ToyLife.brain_power(p, 40.0), 1.0);
}

#[test]
fn society_contracts() {
    let (cos, r, c, b) = world();
    let planet = cos.planet(&r);
    let m = ToySociety.political_map(planet.as_ref(), &c, &b, b.year, &[]);
    assert_eq!(population_errors(&m), vec![], "MUST pass population_errors");
    assert!(m.check().is_ok());
    let spec = GenesisSpec::default();
    let (gm, home) = ToySociety.genesis_home(planet.as_ref(), &c, &b, &spec, b.year);
    let hs = HomeSpec { species_id: b.species[0].species_id, tech: spec.tech };
    assert_eq!(home_setup_errors(&hs, &home, &gm), vec![]);
    assert!(home.check().is_ok());
    assert_eq!(ToySociety.genesis_map(planet.as_ref(), &c, &b, &spec, b.year, b.year), gm, "same history as genesis_home");
    let pt = ToySociety.point_at(planet.as_ref(), &gm, 0.0, home.point.lon);
    assert_eq!(pt.settlement_id, home.city_id);
    assert!(pt.check().is_ok());
    let other = gm.settlements[1].settlement_id;
    let t = ToySociety.trip(planet.as_ref(), &gm, &home.point, other).unwrap();
    assert!(t.km > 0.0 && t.minutes > 0);
    let nowhere = SiteId { cell: CellId(999), nth: 0 };
    assert_eq!(ToySociety.trip(planet.as_ref(), &gm, &home.point, nowhere), Err(NoLandRoute { to: nowhere }));
    // A broken map is caught.
    let mut bad = m.clone();
    bad.settlements[0].urban += 1;
    assert!(!population_errors(&bad).is_empty());
}

#[test]
fn scene_contracts() {
    let (cos, r, c, b) = world();
    let planet = cos.planet(&r);
    let (_, home) = ToySociety.genesis_home(planet.as_ref(), &c, &b, &GenesisSpec::default(), b.year);
    let req = SceneRequest {
        seed: WorldSeed(42),
        minute: Minute(600),
        place_key: SceneKey::new("street").unwrap(),
        point: home.point.clone(),
        body: ToyLife.genesis_body(&GenesisSpec::default(), Stream::root(WorldSeed(42)).sub("body")),
        roster: vec![SpeciesCount { species_id: b.species[0].species_id, people: 3 }],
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
    assert_eq!(a.can_do(&VerbKey::new("swim").unwrap()), Err(RefuseReason::PlaceNoWater));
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
            (hale, ToyMover { hands: 1.0, walk_ms: 1.5 }),
            (hurt, ToyMover { hands: 0.5, walk_ms: 0.75 }),
            (bound, ToyMover { hands: 0.0, walk_ms: 0.0 }),
        ]),
    };
    let port: &dyn BodyTiming = &toy;
    let by_hand = [TimedAct::Take, TimedAct::HandOver, TimedAct::DoorOpen, TimedAct::DoorClose, TimedAct::Bolt, TimedAct::KeyInLock];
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
    assert_eq!(port.action_seconds(hale, TimedAct::Step { n: 1 }), Some(0.5));
    assert_eq!(port.action_seconds(hale, TimedAct::Step { n: 4 }), Some(2.0));
    assert_eq!(port.action_seconds(hurt, TimedAct::Step { n: 1 }), Some(1.0));
    assert_eq!(port.action_seconds(bound, TimedAct::Step { n: 1 }), None);
    // A round lasts the same for every body.
    assert_eq!(port.action_seconds(hale, TimedAct::Round), Some(crate::fight::ROUND_S));
    assert_eq!(port.action_seconds(hurt, TimedAct::Round), Some(crate::fight::ROUND_S));
    // A body the port does not know has no duration at all, a creature with a person's number included.
    for who in [ActorId::Person(PersonId(9)), ActorId::Creature(CreatureId(1))] {
        for act in by_hand.into_iter().chain([TimedAct::Round, TimedAct::Step { n: 1 }]) {
            assert_eq!(port.action_seconds(who, act), None, "{who:?} {act:?}");
        }
    }
}
