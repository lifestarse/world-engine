//! The society service (s04b part F): map assembly, place lookup, trips and the genesis home behind
//! the 'Society' port. Pure functions plus memoisation; caches never change results.
//!
//! The political state comes from the continuous history ('hist'). s04 7.2 / 8.1: one run per world
//! segment, stepped forward and reused through snapshots; it restarts only where its inputs force it
//! (minds arrive, a new chronicle epoch, a new lead tech tier and so a new province grid) or, \[NEW\], at
//! the HORIZON_YEARS cost cap, and every restart is reported (MapLore.origin). A map depends only on
//! (world, year) and never on the order of queries.

use crate::alloc::{largest_remainder, split_species, to_weights, SCALE};
use crate::civ::chronicle::{CivEventKind, SpaceTarget, BIO_EPOCH};
use crate::civ::space::{SpaceBranch, TargetProvider};
use crate::civ::{civ_people, Civ, CivMode, CivWorld};
use crate::geo::{PolityGeo, Reason};
use crate::hist::{Fill, Hist, HistInput, ShockKind, Year, WINDOW};
use crate::rngx;
use crate::surface::{arc, xyz_of, Surface};
use crate::tech::{tech, tier_of, Species, TECHS};
use crate::{stream, DOM_HOME, DOM_PLACE, DOM_SEED};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use we_contracts::genesis::{GenesisSpec, GiftKey, TechConfig, TechTier};
use we_contracts::keys::{CurrencyKey, GoodId, PolityId, PropKey, ProvinceId, SpeciesId};
use we_contracts::polity::{Coexistence, CountryCount, GenesisCounts, LedgerRow, PEvent, PolityCard, PolityPlace, PolityQuery, SocietyFault, SocietyWorld};
use we_contracts::ports::{PlanetHandle, Society};
use we_contracts::scales::{Habitat, TravelMode};
use we_contracts::world::{
    Biosphere, CosmicYear, Country, HomeSetup, KnownPerson, NoLandRoute, PlaceQuery, PlanetConditions, PoliticalMap, Province, RelationKey, ScenePoint, Settlement,
    SpeciesCount, TierKey, Trip,
};
use we_core::id::{CellId, PersonId, SiteId, WorldSeed};
use we_core::math;
use we_core::units::Money;
use we_names::{LanguageId, NameKey, NameKind, NameRequest, NameService};

pub const CITY_PEOPLE_PER_KM2: f64 = 3000.0;
/// Below this rural density the place is wilderness.
pub const WILD_PEOPLE_PER_KM2: f64 = 1.0;
/// A rural spot gathers people from this area.
pub const RURAL_REACH_KM2: f64 = 25.0;
/// A rural spot never becomes a town.
pub const RURAL_MAX_PEOPLE: u64 = 1999;
pub const RAIL_KMH: f64 = 120.0;
pub const RAIL_DETOUR: f64 = 1.25;
pub const WALK_KMH: f64 = 4.2;
/// 8 h marching per day (FM 21-18).
pub const WALK_DAY_SHARE: f64 = 1.0 / 3.0;
/// \[NEW\] Cost cap of one continuous run: a segment longer than this is cut into runs of this length on
/// a grid fixed at the segment start (an explicit 'horizon' restart, reported in MapLore.origin). A fresh
/// query steps at most HORIZON_YEARS + WINDOW years. // [unverified] the length is a cost choice.
pub const HORIZON_YEARS: Year = 20_000;

pub use we_contracts::polity::{HistoryOrigin, MapLore, RestartCause, StateLore};
/// A.3.10: chronicle shocks are moved up to this many years earlier (proto-shock jitter).
pub const SHOCK_JITTER_YEARS: f64 = 500.0;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SocietyError {
    #[error("the year is not a finite non-negative number")]
    BadYear,
    #[error("the biosphere has no species")]
    NoSpecies,
    #[error("a genesis biosphere has its own map: use genesis_map")]
    GenesisBiosphere,
    #[error("the planet cannot hold the requested tech: no settlement sites")]
    NoSites,
    #[error("the genesis species is not in the biosphere")]
    SpeciesMissing,
    #[error("unknown settlement")]
    UnknownSettlement,
    /// s04b C.5 rule 6: in Schedule mode the genesis year must have the requested tier.
    #[error("the tech schedule gives {have:?} at the genesis year, not the requested {want:?}")]
    TechMismatch { want: TechTier, have: TechTier },
    #[error("roll must lie in [0, 1)")]
    BadRoll,
    #[error("no home could be placed on this map")]
    NoHome,
    #[error("gift: {0}")]
    Gift(String),
    /// s04 A.3.10: Chronicle mode cannot build a history here (no minds, outside the mind window, or no
    /// chronicle for the epoch).
    #[error("history unavailable: {0}")]
    HistoryUnavailable(&'static str),
    /// The household pack has no job open at the home (F.5 job draw).
    #[error("household: {0}")]
    Household(#[from] crate::household::PackError),
    /// The planet behind the handle gave inconsistent columns (PlanetColumns::errors).
    #[error("planet columns: {0}")]
    Planet(String),
    /// The space-branch target provider could not list the targets (s04b C.3.4).
    #[error(transparent)]
    Targets(#[from] crate::civ::space::TargetError),
    /// The space branch is on but the engine was built without a target provider.
    #[error("the chronicle's space branch needs a target provider (SocietyEngine::with_targets)")]
    NoTargetProvider,
}

impl From<SocietyError> for SocietyFault {
    fn from(e: SocietyError) -> SocietyFault {
        match e {
            SocietyError::BadYear => SocietyFault::BadYear,
            SocietyError::NoSpecies => SocietyFault::NoSpecies,
            SocietyError::GenesisBiosphere => SocietyFault::GenesisBiosphere,
            SocietyError::NoSites => SocietyFault::NoSites,
            SocietyError::SpeciesMissing => SocietyFault::SpeciesMissing,
            SocietyError::UnknownSettlement => SocietyFault::UnknownSettlement,
            SocietyError::TechMismatch { want, have } => SocietyFault::TechMismatch { want, have },
            SocietyError::BadRoll => SocietyFault::BadRoll,
            SocietyError::NoHome => SocietyFault::NoHome,
            SocietyError::Gift(g) => SocietyFault::Gift(g),
            SocietyError::HistoryUnavailable(w) => SocietyFault::HistoryUnavailable(w.to_string()),
            SocietyError::Household(p) => SocietyFault::Household(p.to_string()),
            SocietyError::Planet(p) => SocietyFault::Planet(p),
            // The bare reason: both error types put "space targets" in front of it.
            SocietyError::Targets(t) => SocietyFault::Targets(t.0),
            SocietyError::NoTargetProvider => SocietyFault::NoTargetProvider,
        }
    }
}

/// Earth 2026 people and land area (s04b F.4 step 2): 55.0 people per km2 of land.
pub const MODERN_PEOPLE: f64 = 8.2e9;
pub const MODERN_LAND_KM2: f64 = 1.49e8;

/// What a map of one year is read from: the lead species, its grid and its history at that year.
struct Reading {
    lead: usize,
    geo: Arc<PolityGeo>,
    hist: Hist,
    /// The total the civilisation or the genesis anchor dictates (None: the history's own people).
    scripted_total: Option<u64>,
    origin: HistoryOrigin,
}

/// The whole-number people of one reading: the one source of the map's records and of GenesisCounts.
struct Count {
    total: u64,
    /// Per site of the grid.
    people: Vec<u64>,
    /// Per province.
    provinces: Vec<u64>,
    /// Living states with their people; none when nobody lives here.
    states: Vec<(u32, u64)>,
}

impl Reading {
    fn count(&self) -> Count {
        let (geo, hist) = (&self.geo, &self.hist);
        let mut raw = hist.settlement_people();
        let total = self.scripted_total.unwrap_or_else(|| math::round_half_even(math::sum_neumaier(raw.iter().copied())).max(0.0) as u64);
        if !raw.iter().any(|x| *x > 0.0) {
            raw = geo.sites.iter().map(|x| math::round_half_even(x.ks)).collect();
        }
        let people = largest_remainder(total, &to_weights(&raw));
        let provinces: Vec<u64> = geo.provs.iter().map(|p| p.sites.iter().map(|i| people[*i as usize]).sum::<u64>()).collect();
        let states: Vec<(u32, u64)> = if total > 0 {
            hist.alive().map(|sid| (sid, hist.states[sid as usize].mem.iter().map(|p| provinces[*p as usize]).sum::<u64>())).collect()
        } else {
            Vec::new()
        };
        Count { total, people, provinces, states }
    }

    fn site_id(&self, i: usize) -> SiteId {
        SiteId { cell: CellId(self.geo.sites[i].cell), nth: self.geo.sites[i].slot }
    }

    /// The main settlement of the capital province of a state.
    fn capital(&self, sid: u32) -> SiteId {
        self.site_id(self.geo.provs[self.hist.states[sid as usize].cap as usize].main as usize)
    }

    /// The country of a province (None on a map without people).
    fn owner(&self, total: u64, p: usize) -> Option<PolityId> {
        (total > 0).then(|| PolityId(self.hist.prov[p].owner))
    }

    fn genesis_counts(&self) -> GenesisCounts {
        let n = self.count();
        GenesisCounts {
            countries: n.states.iter().map(|&(sid, population)| CountryCount { country_id: PolityId(sid), capital: self.capital(sid).cell, population }).collect(),
            owners: self.geo.sites.iter().enumerate().filter_map(|(i, st)| Some((self.site_id(i), self.owner(n.total, st.prov as usize)?))).collect(),
            people: n.people.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, n)| (self.site_id(i), *n)).collect(),
        }
    }
}

struct World {
    surface: Arc<Surface>,
    civ: Arc<Civ>,
    seed: u64,
    species: Vec<Species>,
    shares: Vec<f64>,
    planet: we_contracts::world::PlanetRef,
}

/// The society engine. Construct once per world.
pub struct SocietyEngine {
    /// The tech of the inherent 'try_*' queries. The 'Society' port reads 'SocietyWorld.tech' instead.
    tech: TechConfig,
    /// The names generator of the world: every name on a map and in a genesis home comes from it.
    names: Arc<NameService>,
    surfaces: Mutex<BTreeMap<String, Arc<Surface>>>,
    civs: Mutex<BTreeMap<String, Arc<Civ>>>,
    geos: Mutex<BTreeMap<String, Arc<PolityGeo>>>,
    hists: Mutex<BTreeMap<String, Hist>>,
    /// The people of a genesis history at its home year (the divisor of genesis_total). A run keeps only
    /// its last few snapshots, so without this every later year would replay the run up to the home year.
    home_people: Mutex<BTreeMap<String, f64>>,
    /// s04b C.3.4: the colonisation target provider (used when ChronicleConfig.space is on).
    targets: Option<Arc<dyn TargetProvider>>,
    /// The targets of each world, fetched once (C.3.4).
    skies: Mutex<BTreeMap<String, Arc<Vec<SpaceTarget>>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn key<K: std::str::FromStr + Clone>(s: &str, fallback: &str) -> K {
    s.parse().or_else(|_| fallback.parse()).unwrap_or_else(|_| unreachable!("static fallback key"))
}

fn tier_key(s: &str) -> TierKey {
    TierKey::new(s).unwrap_or_else(|_| unreachable!("static tier key"))
}
fn prop(s: &str) -> PropKey {
    PropKey::new(s).unwrap_or_else(|_| unreachable!("static prop key"))
}

/// A key drawn from the built-in household pack (F.5) as a contract key. A key the contract refuses is a
/// fault of the pack, never replaced or dropped.
fn pack_key<K: TryFrom<String>>(key: &str) -> Result<K, crate::household::PackError> {
    K::try_from(key.to_string()).map_err(|_| crate::household::PackError::BadKey { pack: crate::household::HouseholdPack::builtin().name.clone(), key: key.to_string() })
}

/// polity_seed: 48 bits of (seed, planet, path, epoch).
pub fn polity_seed(c: &PlanetConditions, b: &Biosphere) -> u64 {
    let p = c.planet.path;
    rngx::key(c.planet.seed.0, DOM_SEED, ((c.planet.planet_id.0, p[0], p[1]), (p[2], p[3], p[4]), b.epoch)) >> 16
}

/// offset(lat, lon, km, turn, R) of F.3.
pub fn offset(lat: f64, lon: f64, km: f64, turn: f64, radius_km: f64) -> (f64, f64) {
    let a = turn * 2.0 * std::f64::consts::PI;
    let dlat = math::to_deg(km * math::cos(a) / radius_km);
    let dlon = math::to_deg(km * math::sin(a) / (radius_km * math::cos(math::to_rad(lat)).max(0.05)));
    ((lat + dlat).clamp(-89.9, 89.9), (lon + dlon + 180.0).rem_euclid(360.0) - 180.0)
}

fn gc_km(a: (f64, f64), b: (f64, f64), radius_km: f64) -> f64 {
    radius_km * arc(xyz_of(a.0, a.1), xyz_of(b.0, b.1))
}

/// Settlements tried as the genesis home (F.4), and with a caller's test \[NEW\].
pub const HOME_TRIES: usize = 40;
pub const HOME_TRIES_TESTED: usize = 160;

impl SocietyEngine {
    /// `names` is the one generator of the world, shared with `WorldOracles.names`: the snapshot stamps
    /// its hash (s05 8.10), and the stored site and kin names come from this engine. There is no default,
    /// so a caller cannot end up with a second, unstamped generator.
    pub fn new(tech: TechConfig, names: Arc<NameService>) -> SocietyEngine {
        SocietyEngine { tech, names, surfaces: Mutex::default(), civs: Mutex::default(), geos: Mutex::default(), hists: Mutex::default(), home_people: Mutex::default(), targets: None, skies: Mutex::default() }
    }

    /// The names generator behind every name this engine gives.
    pub fn names(&self) -> &Arc<NameService> {
        &self.names
    }

    /// Set the space-branch target provider (none by default). With 'ChronicleConfig.space' on, every
    /// query that builds the world (the port's and the 'try_*' ones) fails with 'NoTargetProvider'
    /// without a provider and with 'Targets' when the provider cannot list its targets.
    /// Clears the caches so nothing simulated with old targets is reused.
    ///
    /// The colonies, contacts and empires of the branch stay in the 'Chronicle': no map, history or tier
    /// query reads them yet (requests/we-society.md item 11).
    pub fn with_targets(mut self, provider: Arc<dyn TargetProvider>) -> SocietyEngine {
        self.targets = Some(provider);
        lock(&self.skies).clear();
        lock(&self.civs).clear();
        lock(&self.hists).clear();
        lock(&self.home_people).clear();
        self
    }

    /// The surface behind a handle, built once per planet fingerprint from the port's cells and columns.
    fn surface(&self, h: &dyn PlanetHandle, c: &PlanetConditions) -> Result<Arc<Surface>, SocietyError> {
        let fp = h.fingerprint().hex();
        if let Some(s) = lock(&self.surfaces).get(&fp) {
            return Ok(s.clone());
        }
        let s = Arc::new(Surface::from_handle(h, c).map_err(SocietyError::Planet)?);
        lock(&self.surfaces).insert(fp, s.clone());
        Ok(s)
    }

    fn world(&self, tech: &TechConfig, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, mut mode: CivMode) -> Result<World, SocietyError> {
        if b.species.is_empty() {
            return Err(SocietyError::NoSpecies);
        }
        let surface = self.surface(h, c)?;
        let cw = CivWorld::new(c, b, surface.stores());
        if let (CivMode::Chronicle { space, .. }, TechConfig::Chronicle(cfg)) = (&mut mode, tech) {
            if cfg.space {
                *space = Some(self.space_branch(&cw)?);
            }
        }
        let ck = format!("{}|{:?}|{:?}", surface.fingerprint.hex(), mode, cw);
        let civ = lock(&self.civs).entry(ck).or_insert_with(|| Arc::new(Civ::new(mode, cw))).clone();
        Ok(World { surface, seed: polity_seed(c, b), species: civ.world.species.clone(), shares: civ.world.shares.clone(), civ, planet: c.planet.clone() })
    }

    fn space_branch(&self, cw: &CivWorld) -> Result<SpaceBranch, SocietyError> {
        let provider = self.targets.clone().ok_or(SocietyError::NoTargetProvider)?;
        let k = format!("{cw:?}");
        let hit = lock(&self.skies).get(&k).cloned();
        let targets = match hit {
            Some(t) => t,
            None => {
                let t = Arc::new(provider.targets(cw)?);
                lock(&self.skies).insert(k, t.clone());
                t
            }
        };
        Ok(SpaceBranch { targets, provider })
    }

    fn mode(tech: &TechConfig, gifts: &[GiftKey]) -> Result<CivMode, SocietyError> {
        let mut m = CivMode::from_config(tech).map_err(|e| SocietyError::Gift(e.to_string()))?;
        if let CivMode::Chronicle { gifts: g, .. } = &mut m {
            let extra: Vec<String> = gifts.iter().map(|k| k.as_str().replace(':', "|")).collect();
            g.extend(crate::civ::chronicle::Gift::parse_all(&extra).map_err(|e| SocietyError::Gift(e.to_string()))?);
            g.sort_by(|a, b| a.year.total_cmp(&b.year).then(a.node.cmp(&b.node)));
        }
        Ok(m)
    }

    fn geo(&self, w: &World, sp: &Species, tier: TechTier) -> (String, Arc<PolityGeo>) {
        let k = format!("{}|{}|{}|{:?}", w.surface.fingerprint.hex(), w.seed, sp.cache_key(), tier);
        if let Some(g) = lock(&self.geos).get(&k) {
            return (k, g.clone());
        }
        let g = Arc::new(PolityGeo::build(&w.surface, w.seed, sp, tier));
        lock(&self.geos).insert(k.clone(), g.clone());
        (k, g)
    }

    /// The lead species: the first of the lead order whose geo at its tier has sites (else the first).
    fn lead(&self, w: &World, year: Year) -> usize {
        let order = w.civ.world.lead_order();
        order.iter().copied().find(|i| self.geo(w, &w.species[*i], w.civ.tech_tier(w.species[*i].id, year)).1.has_sites()).or(order.first().copied()).unwrap_or(0)
    }

    fn hist_input(&self, w: &World, geo: &PolityGeo, lead: SpeciesId, start: Year, to: Year) -> HistInput {
        let t = tech(geo.tier);
        let adj = (0..geo.provs.len()).map(|p| geo.padj[p].iter().map(|(q, d)| (*q, *d, geo.near_km(&w.surface, p, *q as usize))).collect()).collect();
        let fill = match w.civ.civ_fill(to as f64) {
            None => Fill::Emergent,
            Some(_) => Fill::Scripted { series: (start..=to).map(|y| w.civ.civ_fill(y as f64).unwrap_or(0.0).max(1e-9)).collect() },
        };
        let mut shocks = Vec::new();
        if let (CivMode::Chronicle { .. }, Some(mf)) = (&w.civ.mode, w.civ.world.minds_from) {
            // Every epoch whose chronicle can hold a shock applied in (start, to]: the jitter moves shocks
            // up to SHOCK_JITTER_YEARS earlier, so events up to to + jitter are read (the next epoch's
            // chronicle too when that crosses an epoch boundary).
            let reach = to as f64 + SHOCK_JITTER_YEARS;
            let epochs: BTreeSet<u32> = [start as f64, to as f64, reach].into_iter().filter_map(|y| w.civ.epoch_of(y)).map(|x| x.0).collect();
            for e in epochs {
                let e0 = mf + f64::from(e) * BIO_EPOCH;
                for (j, ev) in w.civ.chronicle(e).iter().flat_map(|c| c.events.iter()).enumerate() {
                    let t = e0 + ev.age;
                    let kind = match ev.kind {
                        CivEventKind::Climate => ShockKind::Climate,
                        CivEventKind::MassExtinction => ShockKind::MassExtinction,
                        _ => continue,
                    };
                    if t <= start as f64 || t > reach {
                        continue;
                    }
                    // A.3.10: when = int(t - h64("proto-shock", seed, j) / 2^64 x 500), at least start + 1.
                    // Filtered on the applied (jittered) year, so the history behind every later map
                    // passes through the same states as the map of an earlier year.
                    let u = rngx::u(w.seed, crate::DOM_HIST, ("proto-shock", e, j as u64));
                    let when = ((t - u * SHOCK_JITTER_YEARS).floor() as Year).max(start + 1);
                    if when <= to {
                        shocks.push((when, kind));
                    }
                }
            }
            shocks.sort();
        }
        HistInput {
            e: geo.provs.iter().map(|p| p.k / t.yield_).collect(),
            adj,
            area_km2: geo.provs.iter().map(|p| p.area_km2).collect(),
            prov_of: geo.sites.iter().map(|s| s.prov as i32).collect(),
            share: geo.sites.iter().map(|s| { let k = geo.provs[s.prov as usize].k; if k > 0.0 { s.ks / k } else { 1.0 / geo.provs[s.prov as usize].sites.len().max(1) as f64 } }).collect(),
            kmd: t.kmd,
            reach_km: std::array::from_fn(|i| TECHS[i].reach_km),
            yields: std::array::from_fn(|i| TECHS[i].yield_),
            armies: std::array::from_fn(|i| TECHS[i].army),
            seed: w.seed,
            start,
            tech0: w.civ.tech_tier(lead, start).index(),
            changes: w.civ.tech_changes(lead, start, to).into_iter().map(|(y, t)| (y, t.index())).collect(),
            shocks,
            fill,
        }
    }

    /// s04 7.2 / 8.1: the start of the run behind a map of 'y' for the species 'lead'. The segment starts
    /// at the latest forcing input at or before 'y' (minds arrive, a new epoch, a lead tier change); the
    /// run starts WINDOW years before it (warm-up on the segment's grid) and, past HORIZON_YEARS, at the
    /// last point of a grid fixed at that start. Every year of one segment window shares one run.
    fn origin(&self, w: &World, lead: SpeciesId, y: Year) -> HistoryOrigin {
        let mut seg = (0, RestartCause::CosmicStart);
        if let Some(mf) = w.civ.world.minds_from {
            let m = mf.ceil() as Year;
            if m <= y && m > seg.0 {
                seg = (m, RestartCause::MindsArrive);
            }
        }
        if let Some((e, st)) = w.civ.epoch_of(y as f64) {
            let s = st.ceil() as Year;
            if e > 0 && s <= y && s > seg.0 {
                seg = (s, RestartCause::Epoch);
            }
        }
        if let Some(&(c, _)) = w.civ.tech_changes(lead, seg.0, y).last() {
            if c > seg.0 {
                seg = (c, RestartCause::TechTier);
            }
        }
        let base = seg.0 - WINDOW;
        let n = (y - seg.0).div_euclid(HORIZON_YEARS).max(0);
        HistoryOrigin { start: base + n * HORIZON_YEARS, segment: seg.0, cause: if n > 0 { RestartCause::Horizon } else { seg.1 } }
    }

    /// The history at 'year', started at 'anchor'. Snapshots are reused when they lie in the past.
    fn history(&self, w: &World, gk: &str, geo: &PolityGeo, lead: SpeciesId, anchor: Year, year: Year) -> Hist {
        let k = format!("{gk}|{anchor}|{:?}", w.civ.mode);
        let input = self.hist_input(w, geo, lead, anchor, year.max(anchor));
        // A cached run is reusable when every input entry it has already lived through is the same; a
        // run ahead of 'year' rewinds to a kept snapshot (A.3.4 step 10, s04 8.8).
        let same_past = |h: &Hist| {
            let past = |v: &[(Year, usize)]| v.iter().filter(|x| x.0 <= h.year).copied().collect::<Vec<_>>();
            let past_s = |v: &[(Year, ShockKind)]| v.iter().filter(|x| x.0 <= h.year).copied().collect::<Vec<_>>();
            past(&h.input.changes) == past(&input.changes) && past_s(&h.input.shocks) == past_s(&input.shocks)
        };
        let cached = lock(&self.hists).get(&k).cloned().and_then(|mut h| {
            if h.year > year && !h.restore_to(year) {
                return None;
            }
            Some(h).filter(|h| h.year <= year && same_past(h))
        });
        let mut h = match cached {
            Some(mut h) => {
                h.input.changes = input.changes;
                h.input.shocks = input.shocks;
                h.input.fill = input.fill;
                h
            }
            None => Hist::new(input),
        };
        h.run_to(year);
        let mut cache = lock(&self.hists);
        if cache.get(&k).is_none_or(|old| old.year < h.year) {
            if cache.len() >= 8 {
                cache.pop_first();
            }
            cache.insert(k, h.clone());
        }
        h
    }

    /// A sexed person name (s05: `NameRequest::person` with the known person's sex).
    fn person_name(&self, seed: u64, lang: u32, id: PersonId, sex: we_contracts::scales::Sex) -> String {
        let req = NameRequest::person(LanguageId::base(WorldSeed(seed), lang), NameKey::person(id), crate::names_sex(sex));
        match self.names.make(&req) {
            Ok(r) => r.display().to_string(),
            Err(_) => self.name(seed, lang, NameKind::Person, NameKey::person(id), || format!("N{}", id.0)),
        }
    }

    fn name(&self, seed: u64, lang: u32, kind: NameKind, key: NameKey, fallback: impl FnOnce() -> String) -> String {
        match self.names.make(&NameRequest::new(LanguageId::base(WorldSeed(seed), lang), kind, key)) {
            Ok(r) => r.display().to_string(),
            Err(_) => fallback(),
        }
    }

    /// F.2 assemble.
    fn assemble(&self, w: &World, year: CosmicYear, r: &Reading) -> (PoliticalMap, MapLore) {
        let (lead, geo, hist) = (r.lead, &r.geo, &r.hist);
        let t = tech(geo.tier);
        let s = &w.surface;
        let Count { total, people, provinces: province_people, states } = r.count();
        // Capitals.
        let mut capital_of: BTreeMap<u32, u32> = BTreeMap::new();
        for sid in hist.alive() {
            capital_of.insert(geo.provs[hist.states[sid as usize].cap as usize].main, sid);
        }
        let urban: Vec<u64> = geo.sites.iter().enumerate().map(|(i, st)| {
            let mut f = st.uf;
            if let Some(sid) = capital_of.get(&(i as u32)) {
                // B.3: the capital bonus ramps in over CAP_RAMP years from cap_since.
                let ramp = ((hist.year - hist.states[*sid as usize].cap_since) as f64 / crate::hist::CAP_RAMP as f64).clamp(0.0, 1.0);
                f += ((2.2 * f + 0.05).clamp(0.0, 0.85) - f) * ramp;
            }
            let pop = people[i];
            pop.min(math::round_half_even((pop as f64 * f).min(t.max_city as f64)) as u64)
        }).collect();
        // Species.
        let air_ok = |sp: &Species| s.o2_bar >= sp.o2_min_bar && sp.p_min_bar <= s.pressure_bar && s.pressure_bar <= sp.p_max_bar;
        let aff = |sp: &Species, cell: usize| -> u128 {
            let tm = s.t_mean_c[cell];
            let medium = match sp.habitat {
                Habitat::Water => s.sea[cell] || s.lake[cell] || s.nbr[cell].iter().any(|j| s.sea[*j as usize]),
                _ => !s.sea[cell],
            };
            if air_ok(sp) && medium && sp.t_min_c <= tm && tm <= sp.t_max_c { SCALE } else { 0 }
        };
        let affinity: Vec<Vec<u128>> = geo.sites.iter().map(|st| w.species.iter().enumerate().map(|(j, sp)| if j == lead { SCALE } else { aff(sp, st.cell as usize) }).collect()).collect();
        let targets = largest_remainder(total, &to_weights(&w.shares));
        let rows = split_species(&people, &targets, &affinity, lead);
        // Records.
        let seed = w.planet.seed.0 ^ w.seed;
        let mut lore = MapLore { history: hist.print.hex(), origin: Some(r.origin), ..Default::default() };
        let mut settlements = Vec::with_capacity(geo.sites.len());
        for (i, st) in geo.sites.iter().enumerate() {
            let id = r.site_id(i);
            let lang = geo.provs[st.prov as usize].lang;
            let tier = if total == 0 { "empty" } else if capital_of.contains_key(&(i as u32)) { "capital" } else { tier_of(urban[i]).key() };
            lore.site_reasons.insert(id, st.reasons.clone());
            settlements.push(Settlement {
                settlement_id: id,
                name: self.name(seed, lang, NameKind::Place, NameKey::site(id), || format!("S{}-{}", st.cell, st.slot)),
                tier: tier_key(tier),
                lat: s.lat[st.cell as usize],
                lon: s.lon[st.cell as usize],
                cell: CellId(st.cell),
                population: people[i],
                urban: urban[i],
                rural: people[i] - urban[i],
                species: w.species.iter().enumerate().map(|(j, sp)| SpeciesCount { species_id: sp.id, people: rows[i][j] }).collect(),
                province_id: ProvinceId(st.prov),
                country_id: r.owner(total, st.prov as usize),
                is_port: st.reasons.iter().any(|r| matches!(r, Reason::Harbor | Reason::Coast)),
            });
        }
        let mut provinces = Vec::with_capacity(geo.provs.len());
        for (p, pr) in geo.provs.iter().enumerate() {
            let mut ids: Vec<u32> = pr.sites.clone();
            ids.sort_unstable();
            provinces.push(Province {
                province_id: ProvinceId(p as u32),
                name: self.name(seed, pr.lang, NameKind::Province, NameKey::province(ProvinceId(p as u32)), || format!("P{p}")),
                country_id: r.owner(total, p),
                population: province_people[p],
                settlement_ids: ids.iter().map(|i| r.site_id(*i as usize)).collect(),
            });
            lore.prov_lang.push(pr.lang);
            lore.prov_faith.push(hist.prov[p].fa);
            lore.prov_kin.push(hist.prov[p].kin);
        }
        let mut countries = Vec::with_capacity(states.len());
        for (sid, population) in states {
            let st = &hist.states[sid as usize];
            let id = PolityId(sid);
            let lang = geo.provs[st.cap as usize].lang;
            countries.push(Country {
                country_id: id,
                name: self.name(seed, lang, NameKind::State, NameKey::state(id), || format!("C{sid}")),
                capital_id: r.capital(sid),
                population,
                province_ids: st.mem.iter().map(|p| ProvinceId(*p)).collect(),
            });
            lore.states.insert(id, StateLore { level: st.level, law: st.law, house: st.house, faith: st.faith, founded: st.founded, capital_province: ProvinceId(st.cap), at_war_with: (st.war_t >= 0).then_some(PolityId(st.war_t as u32)), army_share: t.army });
        }
        let by_species = w.species.iter().enumerate().map(|(j, sp)| SpeciesCount { species_id: sp.id, people: rows.iter().map(|r| r[j]).sum() }).collect();
        // s04b F.2: people in provinces no living country holds (none in a part A history unless its owner
        // died out; computed rather than assumed so the identity population = countries + unclaimed holds).
        let claimed: u64 = countries.iter().map(|c| c.population).sum();
        let unclaimed_population = total.saturating_sub(claimed);
        let map = PoliticalMap { planet: w.planet.clone(), year, tech: geo.tier, population: total, civ_population: total, unclaimed_population, by_species, countries, provinces, settlements };
        (map, lore)
    }

    fn map_of(&self, w: &World, year: CosmicYear, anchor_from: Year) -> Result<(PoliticalMap, MapLore), SocietyError> {
        self.map_with(w, year, anchor_from, None)
    }

    /// s04b F.4 step 2 population anchor for a Modern genesis world: total = round(8.2e9 x land_km2 /
    /// 1.49e8) (Earth 2026 density on land) at the home year, and total x pop(year) / pop(home_year) at
    /// any other year so the same history follows. Other tiers keep the Emergent capacity (the \[NEW\]
    /// generalisation of the spec).
    fn genesis_total(&self, w: &World, geo: &PolityGeo, gk: &str, lead: SpeciesId, home: Year, year: Year) -> u64 {
        let s = &w.surface;
        let land_km2 = math::sum_neumaier((0..s.n).filter(|i| !s.sea[*i]).map(|i| s.area_km2 * s.frac[i]));
        let total = math::round_half_even(MODERN_PEOPLE * land_km2 / MODERN_LAND_KM2);
        let anchor = self.origin(w, lead, home).start;
        let p_home = self.people_at_home(w, gk, geo, lead, anchor, home.max(anchor));
        let p_now = self.history(w, gk, geo, lead, anchor, year.max(anchor)).people();
        if p_home > 0.0 { math::round_half_even(total * p_now / p_home).max(0.0) as u64 } else { total as u64 }
    }

    /// The people of the history started at 'anchor' at the home year, remembered per run.
    fn people_at_home(&self, w: &World, gk: &str, geo: &PolityGeo, lead: SpeciesId, anchor: Year, home: Year) -> f64 {
        let k = format!("{gk}|{anchor}|{:?}|{home}", w.civ.mode);
        if let Some(p) = lock(&self.home_people).get(&k) {
            return *p;
        }
        let p = self.history(w, gk, geo, lead, anchor, home).people();
        lock(&self.home_people).insert(k, p);
        p
    }

    /// The map of 'w' at 'year'. 'genesis' is the genesis species (index in the world's species) when 'w'
    /// is a genesis world: that species leads the map in every year, so its tier, grid and history are
    /// the ones 'genesis_world' checked. None: the lead species of the year.
    fn map_with(&self, w: &World, year: CosmicYear, anchor_from: Year, genesis: Option<usize>) -> Result<(PoliticalMap, MapLore), SocietyError> {
        Ok(self.assemble(w, year, &self.reading(w, year, anchor_from, genesis)?))
    }

    /// The history, the grid and the total behind the map of 'year' (map_with's arguments).
    fn reading(&self, w: &World, year: CosmicYear, anchor_from: Year, genesis: Option<usize>) -> Result<Reading, SocietyError> {
        if !year.0.is_finite() || year.0 < 0.0 {
            return Err(SocietyError::BadYear);
        }
        let y = year.0.floor() as Year;
        self.check_history(w, y)?;
        let lead = genesis.unwrap_or_else(|| self.lead(w, y));
        let sp = &w.species[lead];
        let tier = w.civ.tech_tier(sp.id, y);
        let (gk, geo) = self.geo(w, sp, tier);
        if !geo.has_sites() {
            return Err(SocietyError::NoSites);
        }
        let origin = self.origin(w, sp.id, anchor_from);
        let anchor = origin.start;
        let hist = self.history(w, &gk, &geo, sp.id, anchor, y.max(anchor));
        let scripted_total = w.civ.civ_fill(year.0).map(|f| civ_people(f, geo.sum_ks, tier)).or_else(|| (genesis.is_some() && tier == TechTier::Modern).then(|| self.genesis_total(w, &geo, &gk, sp.id, anchor_from, y)));
        Ok(Reading { lead, geo, hist, scripted_total, origin })
    }

    /// s04 A.3.10 HistoryUnavailable cases (Chronicle mode only; Fixed and Schedule are Emergent and need
    /// no chronicle). \[NEW\] the window [year - 1000, year] may cross an epoch boundary: the run reads
    /// each epoch's chronicle in turn (a new epoch restarts the run, see origin).
    fn check_history(&self, w: &World, y: Year) -> Result<(), SocietyError> {
        if !matches!(w.civ.mode, CivMode::Chronicle { .. }) {
            return Ok(());
        }
        if w.civ.world.minds_from.is_none() {
            return Err(SocietyError::HistoryUnavailable("the planet has no minds"));
        }
        let Some((e, _)) = w.civ.epoch_of(y as f64) else { return Err(SocietyError::HistoryUnavailable("the year lies outside the mind window")) };
        let Some(ch) = w.civ.chronicle(e) else { return Err(SocietyError::HistoryUnavailable("no chronicle for the epoch")) };
        // No lead species: every share is zero (the sapient species died out) or none is valid.
        if !w.shares.iter().any(|s| s.is_finite() && *s > 0.0) {
            return Err(SocietyError::HistoryUnavailable("no lead species"));
        }
        // Series endpoints: the scripted fill at both ends of the window must be the chronicle's size there
        // (same epoch) and a finite non-negative number.
        for end in [y - WINDOW, y] {
            let Some(f) = w.civ.civ_fill(end as f64) else { return Err(SocietyError::HistoryUnavailable("series endpoints differ from the civilisation state")) };
            let expect = match w.civ.epoch_of(end as f64) {
                Some((e2, start)) if e2 == e => ch.size((end as f64 - start).clamp(0.0, ch.span)),
                Some((e2, start)) => w.civ.chronicle(e2).map_or(0.0, |c| c.size((end as f64 - start).clamp(0.0, c.span))),
                None => 0.0,
            };
            if !f.is_finite() || f < 0.0 || (f - expect).abs() > 1e-9 * expect.abs().max(1.0) {
                return Err(SocietyError::HistoryUnavailable("series endpoints differ from the civilisation state"));
            }
        }
        Ok(())
    }

    /// \[NEW\] s04 8.9: every sapient species with settlement sites gets its own PolityGeo (at its own
    /// tech tier) and its own part A history on the shared cell grid; contact edges join provinces of
    /// different species that share or neighbour cells. The port map keeps showing the lead species'
    /// polities (other species are counted in its settlements by affinity).
    pub fn try_coexistence(&self, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, year: CosmicYear, gifts: &[GiftKey]) -> Result<crate::coexist::Coexistence, SocietyError> {
        self.coexistence_in(&self.tech, h, c, b, year, gifts)
    }

    fn coexistence_in(&self, tech: &TechConfig, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, year: CosmicYear, gifts: &[GiftKey]) -> Result<crate::coexist::Coexistence, SocietyError> {
        if b.genesis {
            return Err(SocietyError::GenesisBiosphere);
        }
        if !year.0.is_finite() || year.0 < 0.0 {
            return Err(SocietyError::BadYear);
        }
        let w = self.world(tech, h, c, b, Self::mode(tech, gifts)?)?;
        let y = year.0.floor() as Year;
        self.check_history(&w, y)?;
        let mut species = Vec::new();
        let mut geos: Vec<Option<Arc<PolityGeo>>> = Vec::new();
        for i in w.civ.world.lead_order() {
            let sp = &w.species[i];
            let tier = w.civ.tech_tier(sp.id, y);
            let (gk, geo) = self.geo(&w, sp, tier);
            let (states, people, history) = if geo.has_sites() {
                let anchor = self.origin(&w, sp.id, y).start;
                let hist = self.history(&w, &gk, &geo, sp.id, anchor, y.max(anchor));
                (hist.alive().count() as u32, hist.people(), hist.print.hex())
            } else {
                (0, 0.0, String::new())
            };
            species.push(crate::coexist::SpeciesPolity { species_id: sp.id, tier, provinces: geo.provs.len() as u32, sites: geo.sites.len() as u32, states, people, history });
            geos.push(geo.has_sites().then_some(geo));
        }
        let refs: Vec<Option<&PolityGeo>> = geos.iter().map(|g| g.as_deref()).collect();
        let contacts = crate::coexist::contacts(&w.surface, &refs);
        Ok(crate::coexist::Coexistence { year: y, species, contacts })
    }

    /// political_map with its lore; errors instead of an empty map.
    pub fn try_political_map(&self, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, year: CosmicYear, gifts: &[GiftKey]) -> Result<(PoliticalMap, MapLore), SocietyError> {
        self.political_map_in(&self.tech, h, c, b, year, gifts)
    }

    fn political_map_in(&self, tech: &TechConfig, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, year: CosmicYear, gifts: &[GiftKey]) -> Result<(PoliticalMap, MapLore), SocietyError> {
        if b.genesis {
            return Err(SocietyError::GenesisBiosphere);
        }
        let w = self.world(tech, h, c, b, Self::mode(tech, gifts)?)?;
        self.map_of(&w, year, year.0.max(0.0).floor() as Year)
    }

    /// The yearly polity simulator of s04 B.3-B.4 grafted onto the part A history (s04 8.1): ownership,
    /// capitals and settlement people at 'year' come from the history the map is built from, and the
    /// returned world runs on from there with the full state model (economy, diplomacy, rulers).
    pub fn try_polity_world(&self, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, year: CosmicYear, gifts: &[GiftKey]) -> Result<crate::world::PolityWorld, SocietyError> {
        self.polity_world_in(&self.tech, h, c, b, year, gifts)
    }

    fn polity_world_in(&self, tech: &TechConfig, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, year: CosmicYear, gifts: &[GiftKey]) -> Result<crate::world::PolityWorld, SocietyError> {
        if b.genesis {
            return Err(SocietyError::GenesisBiosphere);
        }
        if !year.0.is_finite() || year.0 < 0.0 {
            return Err(SocietyError::BadYear);
        }
        let w = self.world(tech, h, c, b, Self::mode(tech, gifts)?)?;
        let y = year.0.floor() as Year;
        self.check_history(&w, y)?;
        self.polity_of(&w, y, self.lead(&w, y), None)
    }

    /// The polity simulator grafted onto the history of 'w' at year 'y' (see try_polity_world) for the
    /// species 'lead' (index in the world's species), the one the map of that year is built on. 'people'
    /// replaces the history's settlement people (same order as the geo sites), e.g. a genesis map's
    /// anchored populations.
    fn polity_of(&self, w: &World, y: Year, lead: usize, people: Option<Vec<f64>>) -> Result<crate::world::PolityWorld, SocietyError> {
        let sp = &w.species[lead];
        let tier = w.civ.tech_tier(sp.id, y);
        let (gk, geo) = self.geo(w, sp, tier);
        if !geo.has_sites() {
            return Err(SocietyError::NoSites);
        }
        let anchor = self.origin(w, sp.id, y).start;
        let hist = self.history(w, &gk, &geo, sp.id, anchor, y.max(anchor));
        let owners: Vec<Option<u32>> = hist.prov.iter().map(|p| Some(p.owner).filter(|o| hist.states.get(*o as usize).is_some_and(|s| s.alive))).collect();
        let caps: BTreeMap<u32, u32> = hist.alive().map(|s| (s, hist.states[s as usize].cap)).collect();
        let cfg = crate::polity::SimConfig::new(&geo, &w.surface, sp, w.seed);
        let people = people.filter(|p| p.len() == geo.sites.len()).unwrap_or_else(|| hist.settlement_people());
        let sim = crate::polity::PolitySim::from_owners(geo.clone(), cfg, y, &owners, &caps, Some(&people));
        Ok(crate::world::PolityWorld::new(sim))
    }

    /// \[NEW\] (requests we-world 3) the polity world of a genesis world: the same genesis world, history and
    /// population anchor as try_genesis_map at 'home_year' (settlement people are the genesis map's), run
    /// on with the full state model (army, treasury, wars, alliances, laws). A genesis biosphere is
    /// allowed here, unlike try_polity_world. Map country ids are history labels; find a map place's
    /// state with PolityWorld::state_of(cell).
    pub fn try_genesis_polity(&self, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, home_year: CosmicYear) -> Result<crate::world::PolityWorld, SocietyError> {
        self.genesis_polity_in(&self.tech, h, c, b, spec, home_year)
    }

    fn genesis_polity_in(&self, tech: &TechConfig, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, home_year: CosmicYear) -> Result<crate::world::PolityWorld, SocietyError> {
        let (w, sp) = self.genesis_world(tech, h, c, b, spec, home_year)?;
        let y = home_year.0.floor() as Year;
        let (map, _) = self.map_with(&w, home_year, y, Some(sp))?;
        let people: Vec<f64> = map.settlements.iter().map(|s| s.population as f64).collect();
        self.polity_of(&w, y, sp, Some(people))
    }

    /// The civilisation mode of the genesis world (s04b C.5). Schedule and Chronicle: the configured
    /// mode itself, so the tech_tier query stays the single tier source and a genesis map read at another
    /// year follows the configured tier changes. Fixed: spec.tech is the owner's explicit choice for the
    /// genesis world and overrides the fixed tier (Python first_home builds at spec.tech directly) \[NEW\].
    fn genesis_mode(tech: &TechConfig, spec: &GenesisSpec) -> Result<CivMode, SocietyError> {
        match tech {
            TechConfig::Fixed(_) => Ok(CivMode::Fixed(spec.tech)),
            _ => Self::mode(tech, &[]),
        }
    }

    /// The genesis world and the index of its genesis species (`GenesisSpec::wanted_species`, else the
    /// lead species of the maps). That one species leads the home map, the map at another year, the polity
    /// world and the tech timeline (s04b F.4 step 1), also where another species outweighs it.
    ///
    /// s04b C.5 rule 6: the genesis year must satisfy tech_tier(species, year) == spec.tech in every mode
    /// (the fire cap included); in Chronicle mode the genesis search walks years upstream (w1) until it
    /// does.
    fn genesis_world(&self, tech: &TechConfig, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, home_year: CosmicYear) -> Result<(World, usize), SocietyError> {
        if !home_year.0.is_finite() || home_year.0 < 0.0 {
            return Err(SocietyError::BadYear);
        }
        let y = home_year.0.floor() as Year;
        let w = self.world(tech, h, c, b, Self::genesis_mode(tech, spec)?)?;
        let sp = match spec.wanted_species() {
            Some(id) => w.species.iter().position(|s| s.id == id).ok_or(SocietyError::SpeciesMissing)?,
            None => self.lead(&w, y),
        };
        let have = w.civ.tech_tier(w.species[sp].id, y);
        if have != spec.tech {
            return Err(SocietyError::TechMismatch { want: spec.tech, have });
        }
        Ok((w, sp))
    }

    /// genesis_map: the same history as the home map, read at another year.
    pub fn try_genesis_map(&self, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, home_year: CosmicYear, year: CosmicYear) -> Result<(PoliticalMap, MapLore), SocietyError> {
        self.genesis_map_in(&self.tech, h, c, b, spec, home_year, year)
    }

    #[allow(clippy::too_many_arguments)]
    fn genesis_map_in(&self, tech: &TechConfig, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, home_year: CosmicYear, year: CosmicYear) -> Result<(PoliticalMap, MapLore), SocietyError> {
        let (w, r) = self.genesis_reading(tech, h, c, b, spec, home_year, year)?;
        Ok(self.assemble(&w, year, &r))
    }

    /// The genesis world and its history, started for the home year and read at 'year': the source of
    /// both the genesis map and its nameless counts.
    #[allow(clippy::too_many_arguments)]
    fn genesis_reading(&self, tech: &TechConfig, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, home_year: CosmicYear, year: CosmicYear) -> Result<(World, Reading), SocietyError> {
        let (w, sp) = self.genesis_world(tech, h, c, b, spec, home_year)?;
        let r = self.reading(&w, year, home_year.0.floor() as Year, Some(sp))?;
        Ok((w, r))
    }

    // ------------------------------------------------------------------ places (F.3)

    fn settlement(m: &PoliticalMap, id: SiteId) -> Option<&Settlement> {
        m.settlements.iter().find(|s| s.settlement_id == id)
    }

    /// (free same-medium neighbour cells not occupied by another settlement, cell km2, round km2).
    fn around(h: &dyn PlanetHandle, m: &PoliticalMap, s: &Settlement) -> (Vec<CellId>, f64, f64) {
        let card = h.card();
        let r_km = card.radius_m / 1000.0;
        let cell_km2 = 4.0 * std::f64::consts::PI * r_km * r_km / f64::from(card.cells.max(1));
        let own = h.cell(s.cell);
        let land = own.as_ref().is_some_and(|c| c.is_land);
        let taken: BTreeSet<CellId> = m.settlements.iter().filter(|o| o.cell != s.cell).map(|o| o.cell).collect();
        let mut free: Vec<CellId> = own.map(|c| c.neighbors).unwrap_or_default().into_iter().filter(|c| !taken.contains(c) && h.cell(*c).is_some_and(|x| x.is_land == land)).collect();
        free.sort();
        let round = cell_km2 * (1 + free.len()) as f64;
        (free, cell_km2, round)
    }

    fn rural_here(s: &Settlement, round_km2: f64) -> u64 {
        let density = s.rural as f64 / round_km2.max(1e-9);
        if density < WILD_PEOPLE_PER_KM2 { 0 } else { s.rural.min(RURAL_MAX_PEOPLE).min(math::round_half_even(density * RURAL_REACH_KM2) as u64) }
    }

    fn point(h: &dyn PlanetHandle, m: &PoliticalMap, s: &Settlement, lat: f64, lon: f64, local: u64) -> ScenePoint {
        let cell = h.nearest(lat, lon);
        let info = h.cell(cell);
        let prov = m.provinces.iter().find(|p| p.province_id == s.province_id);
        ScenePoint {
            planet: m.planet.clone(),
            year: m.year,
            lat,
            lon,
            cell,
            biome: info.as_ref().map(|i| i.biome.clone()).unwrap_or_else(|| key("barren", "barren")),
            elev_m: info.as_ref().map_or(0.0, |i| i.elev_m),
            t_mean_c: info.as_ref().map_or(0.0, |i| i.t_mean_c),
            is_land: info.as_ref().is_some_and(|i| i.is_land),
            settlement_id: s.settlement_id,
            settlement_name: s.name.clone(),
            province_id: s.province_id,
            province_name: prov.map(|p| p.name.clone()).unwrap_or_default(),
            country_id: s.country_id,
            country_name: s.country_id.and_then(|c| m.countries.iter().find(|x| x.country_id == c)).map(|c| c.name.clone()),
            local_people: local,
            tech: m.tech,
        }
    }

    /// Keep a point in the settlement's medium: slide back to the centre, then rings around it.
    fn settle(h: &dyn PlanetHandle, centre: (f64, f64), p: (f64, f64), land: bool, r_km: f64) -> (f64, f64) {
        let ok = |q: (f64, f64)| h.cell(h.nearest(q.0, q.1)).is_some_and(|c| c.is_land == land);
        for k in 0..8 {
            let f = 1.0 - f64::from(k) / 8.0;
            let q = (centre.0 + (p.0 - centre.0) * f, centre.1 + (p.1 - centre.1) * f);
            if ok(q) {
                return q;
            }
        }
        for ring in [1.0, 2.0, 4.0, 8.0, 16.0, 32.0] {
            for d in 0..12 {
                let q = offset(centre.0, centre.1, ring, f64::from(d) / 12.0, r_km);
                if ok(q) {
                    return q;
                }
            }
        }
        centre
    }

    pub fn try_scene_point(&self, h: &dyn PlanetHandle, m: &PoliticalMap, q: &PlaceQuery) -> Result<ScenePoint, SocietyError> {
        let s = Self::settlement(m, q.settlement_id).ok_or(SocietyError::UnknownSettlement)?;
        if !(0.0..1.0).contains(&q.roll) {
            return Err(SocietyError::BadRoll);
        }
        let r_km = h.card().radius_m / 1000.0;
        let share = if s.population == 0 { 0.0 } else { s.urban as f64 / s.population as f64 };
        let land = h.cell(s.cell).is_some_and(|c| c.is_land);
        let (free, cell_km2, round) = Self::around(h, m, s);
        let frac = |x: f64| x - x.floor();
        let centre = (s.lat, s.lon);
        let (base, reach, u, local) = if q.roll < share {
            (centre, math::sqrt(s.urban as f64 / CITY_PEOPLE_PER_KM2 / std::f64::consts::PI), q.roll / share, s.urban)
        } else {
            let u = if share >= 1.0 { 0.0 } else { (q.roll - share) / (1.0 - share) };
            let base = if free.is_empty() { centre } else {
                let c = free[((u * free.len() as f64).floor() as usize).min(free.len() - 1)];
                h.cell(c).map_or(centre, |i| (i.center.lat_deg, i.center.lon_deg))
            };
            (base, 0.5 * math::sqrt(cell_km2 / std::f64::consts::PI), u, Self::rural_here(s, round))
        };
        let p = offset(base.0, base.1, reach * math::sqrt(frac(31.0 * u)), frac(97.0 * u), r_km);
        let p = Self::settle(h, centre, p, land, r_km);
        Ok(Self::point(h, m, s, p.0, p.1, local))
    }

    pub fn try_point_at(&self, h: &dyn PlanetHandle, m: &PoliticalMap, lat: f64, lon: f64) -> Option<ScenePoint> {
        let r_km = h.card().radius_m / 1000.0;
        let s = m.settlements.iter().min_by(|a, b| gc_km((a.lat, a.lon), (lat, lon), r_km).total_cmp(&gc_km((b.lat, b.lon), (lat, lon), r_km)).then(a.settlement_id.cmp(&b.settlement_id)))?;
        let d = gc_km((s.lat, s.lon), (lat, lon), r_km);
        let (_, _, round) = Self::around(h, m, s);
        let local = if d <= math::sqrt(s.urban as f64 / CITY_PEOPLE_PER_KM2 / std::f64::consts::PI) {
            s.urban
        } else if d <= math::sqrt(round / std::f64::consts::PI) {
            Self::rural_here(s, round)
        } else {
            0
        };
        Some(Self::point(h, m, s, lat, lon, local))
    }

    fn same_landmass(h: &dyn PlanetHandle, a: CellId, b: CellId) -> bool {
        let land = |c: CellId| h.cell(c).filter(|i| i.is_land);
        if land(a).is_none() || land(b).is_none() {
            return false;
        }
        let mut seen: BTreeSet<CellId> = [a].into_iter().collect();
        let mut q: VecDeque<CellId> = [a].into_iter().collect();
        while let Some(c) = q.pop_front() {
            if c == b {
                return true;
            }
            for n in land(c).map(|i| i.neighbors).unwrap_or_default() {
                if land(n).is_some() && seen.insert(n) {
                    q.push_back(n);
                }
            }
        }
        false
    }

    // ------------------------------------------------------------------ genesis home (F.4, F.5)

    pub fn try_genesis_home(&self, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, year: CosmicYear) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyError> {
        self.genesis_home_in(&self.tech, h, c, b, spec, year, None)
    }

    /// The home, and \[NEW\] the caller's test 'ok' of the home settlement's coordinates (lat, lon):
    /// with it, only a settlement that passes can become the home, and up to `HOME_TRIES_TESTED`
    /// settlements are tried instead of `HOME_TRIES`. The society knows a cell by its annual mean only;
    /// the caller knows the weather and the body (requests: a home where the body model kills
    /// everybody in the first hot season). A relative who lives away from home lives in a settlement
    /// that passes too: the place drawn for him, else the next one of the neighbour list that does;
    /// when none of them does, the household is drawn without neighbour settlements. Only the drawn
    /// places are tested, because the caller's test may be costly.
    #[allow(clippy::too_many_arguments)]
    fn genesis_home_in(&self, cfg: &TechConfig, h: &dyn PlanetHandle, c: &PlanetConditions, b: &Biosphere, spec: &GenesisSpec, year: CosmicYear, ok: Option<&dyn Fn(f64, f64) -> bool>) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyError> {
        let (w, sp) = self.genesis_world(cfg, h, c, b, spec, year)?;
        let species = w.species[sp].id;
        let (map, mut lore) = self.map_with(&w, year, year.0.floor() as Year, Some(sp))?;
        lore.species = Some(species);
        let seed = w.seed;
        let st = stream(seed, DOM_HOME);
        let in_town = st.unit("in-town") < tech(map.tech).urban;
        let has = |s: &Settlement| s.species.iter().any(|x| x.species_id == species && x.people > 0);
        let weight = |s: &Settlement| if in_town { s.urban } else { s.rural } as f64;
        let mut order: Vec<(f64, &Settlement)> = map
            .settlements
            .iter()
            .filter(|s| s.country_id.is_some() && weight(s) > 0.0 && has(s) && h.cell(s.cell).is_some_and(|c| c.is_land))
            .map(|s| (-math::ln(st.unit(("town", s.settlement_id)).max(1e-12)) / weight(s), s))
            .collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.settlement_id.cmp(&b.1.settlement_id)));
        let mut found = None;
        let tries = if ok.is_some() { HOME_TRIES_TESTED } else { HOME_TRIES };
        'search: for (_, s) in order.iter().take(tries) {
            if ok.is_some_and(|f| !f(s.lat, s.lon)) {
                continue;
            }
            let share = if s.population == 0 { 0.0 } else { s.urban as f64 / s.population as f64 };
            for k in 0..24u32 {
                let u = st.unit(("spot", s.settlement_id, k)).min(0.999_999);
                let roll = if in_town { u * share } else { share + u * (1.0 - share) };
                let Ok(p) = self.try_scene_point(h, &map, &PlaceQuery { settlement_id: s.settlement_id, roll: roll.min(0.999_999_9) }) else { continue };
                let Some(at) = self.try_point_at(h, &map, p.lat, p.lon) else { continue };
                if at.settlement_id == s.settlement_id && at.is_land && at.local_people > 0 && h.sample(at.lat, at.lon).river_q_m3s.is_none() {
                    found = Some((*s, at));
                    break 'search;
                }
            }
        }
        let (home, point) = found.ok_or(SocietyError::NoHome)?;
        // Neighbour settlements for relatives.
        let r_km = h.card().radius_m / 1000.0;
        let mut near: Vec<&Settlement> = Vec::new();
        let mut coords: BTreeSet<(u64, u64)> = [(home.lat.to_bits(), home.lon.to_bits())].into_iter().collect();
        let mut cand: Vec<&Settlement> = map.settlements.iter().filter(|s| s.population > 0 && has(s) && s.settlement_id != home.settlement_id).collect();
        cand.sort_by(|a, b| (a.country_id != home.country_id).cmp(&(b.country_id != home.country_id)).then(gc_km((a.lat, a.lon), (home.lat, home.lon), r_km).total_cmp(&gc_km((b.lat, b.lon), (home.lat, home.lon), r_km))).then(a.settlement_id.cmp(&b.settlement_id)));
        for s in cand {
            if near.len() >= 16 {
                break;
            }
            if coords.insert((s.lat.to_bits(), s.lon.to_bits())) && Self::same_landmass(h, home.cell, s.cell) {
                near.push(s);
            }
        }
        let lang = lore.prov_lang.get(home.province_id.0 as usize).copied().unwrap_or(0);
        let reasons = lore.site_reasons.get(&home.settlement_id).cloned().ok_or(SocietyError::UnknownSettlement)?;
        let draw = |near: usize| crate::household::Household::draw(&crate::household::HomeInput {
            seed,
            tier: map.tech,
            in_town,
            capital: home.tier.as_str() == "capital",
            rank: tier_of(home.urban).rank(),
            reasons: &reasons,
            near,
            country: home.country_id.map_or(0, |c| c.0),
            t_mean_c: point.t_mean_c,
        });
        let mut details = draw(near.len())?;
        if let Some(f) = ok {
            let mut verdicts: Vec<Option<bool>> = vec![None; near.len()];
            let mut passes = |k: usize| *verdicts[k].get_or_insert_with(|| f(near[k].lat, near[k].lon));
            let mut refused = false;
            for p in &mut details.people {
                let Some(k) = p.away else { continue };
                p.away = (0..near.len()).map(|d| (k + d) % near.len()).find(|j| passes(*j));
                refused |= p.away.is_none();
            }
            if refused {
                // No neighbour settlement passes: the same draws with nobody away, so that the
                // housing knows of a parent who lives at home.
                details = draw(0)?;
            }
        }
        let name_seed = w.planet.seed.0 ^ seed;
        let tier = map.tech.index() as u8;
        let people = details
            .people
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let at = p.away.and_then(|k| near.get(k).copied()).unwrap_or(home);
                let id: PersonId = we_core::id::derive_id(st, ("person", i as u32, p.relation));
                let sex = crate::household::person_sex(seed, p.relation, id);
                let occupation = if crate::household::known_person_works(p.relation) {
                    // The job rows open where the person lives (the home: the household's town flag;
                    // a neighbour settlement: town when urban outnumbers rural).
                    let reasons = lore.site_reasons.get(&at.settlement_id).ok_or(SocietyError::UnknownSettlement)?;
                    let town = if p.away.is_some() { at.urban > at.rural } else { in_town };
                    let rank = tier_of(at.urban).rank();
                    let job = if crate::household::works_with_head(p.relation) {
                        // Always at home, so these are the rows the head's own job was drawn from.
                        crate::household::coworker_job(seed, id, tier, rank, town, reasons, &details.workplace)?
                    } else {
                        crate::household::person_job(seed, id, tier, rank, town, reasons)?
                    };
                    Some(pack_key(&job)?)
                } else {
                    None
                };
                Ok(KnownPerson {
                    person_id: id,
                    name: self.person_name(name_seed, lang, id, sex),
                    relation: RelationKey::new(p.relation).unwrap_or_else(|_| unreachable!("static relation key")),
                    settlement_id: at.settlement_id,
                    city: at.name.clone(),
                    sex: Some(sex),
                    occupation,
                })
            })
            .collect::<Result<Vec<_>, SocietyError>>()?;
        let street = self.name(name_seed, lang, NameKind::Street, NameKey::raw(&format!("street:{}:{}", home.cell.0, details.street)), || format!("Street {}", details.street));
        let address = match details.flat {
            Some(f) => format!("{street} {}-{f}", details.house),
            None => format!("{street} {}", details.house),
        };
        let setup = HomeSetup {
            city_id: home.settlement_id,
            city_kind: tier_key(details.place_kind),
            housing: prop(details.housing),
            occupation: pack_key(&details.occupation)?,
            workplace: pack_key(&details.workplace)?,
            address,
            currency: CurrencyKey::new(format!("currency.{}", home.country_id.map_or(0, |c| c.0))).unwrap_or_else(|_| unreachable!("dotted key")),
            monthly_income: Money(details.income),
            monthly_rent: Money(details.rent),
            savings: Money(details.savings),
            people,
            belongings: details.belongings.iter().map(|g| pack_key::<GoodId>(g)).collect::<Result<Vec<_>, _>>()?,
            point,
        };
        Ok((map, setup, lore))
    }
}

/// The polity world behind the port's polity facade (s04 B.5).
impl PolityQuery for crate::world::PolityWorld {
    fn now(&self) -> f64 {
        crate::world::PolityWorld::now(self)
    }
    fn year(&self) -> Year {
        crate::world::PolityWorld::year(self)
    }
    fn advance(&mut self, years: f64) -> Result<(), SocietyFault> {
        crate::world::PolityWorld::advance(self, years).map_err(|e| SocietyFault::Polity(e.to_string()))
    }
    fn state_of(&self, cell: CellId) -> Option<u32> {
        crate::world::PolityWorld::state_of(self, cell.0)
    }
    fn states(&self, alive_only: bool) -> Vec<u32> {
        crate::world::PolityWorld::states(self, alive_only)
    }
    fn state_card(&self, id: u32) -> Result<PolityCard, SocietyFault> {
        crate::world::PolityWorld::state_card(self, id).map(|c| PolityCard::from(&c)).map_err(|e| SocietyFault::Polity(e.to_string()))
    }
    fn settlement_guard(&self, site: SiteId) -> Result<u64, SocietyFault> {
        let i = self.settlement_at(site).ok_or(SocietyFault::UnknownSettlement)?;
        crate::world::PolityWorld::settlement(self, i).map(|v| v.card.guard).map_err(|e| SocietyFault::Polity(e.to_string()))
    }
    fn events_for(&self, place: PolityPlace, t0: f64, t1: f64) -> Result<Vec<PEvent>, SocietyFault> {
        use crate::world::PolityError;
        crate::world::PolityWorld::events_for(self, place, t0, t1).map_err(|e| match e {
            PolityError::UnknownSettlement(_) => SocietyFault::UnknownSettlement,
            e => SocietyFault::Polity(e.to_string()),
        })
    }
    fn ledger(&self, id: u32, year: Year) -> Option<LedgerRow> {
        crate::world::PolityWorld::ledger(self, id, year)
    }
}

impl Society for SocietyEngine {
    fn political_map(&self, w: &SocietyWorld<'_>, year: CosmicYear, gifts: &[GiftKey]) -> Result<(PoliticalMap, MapLore), SocietyFault> {
        Ok(self.political_map_in(w.tech, w.planet, w.conditions, w.biosphere, year, gifts)?)
    }

    fn genesis_home(&self, w: &SocietyWorld<'_>, spec: &GenesisSpec, year: CosmicYear, site_ok: Option<&dyn Fn(f64, f64) -> bool>) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyFault> {
        Ok(self.genesis_home_in(w.tech, w.planet, w.conditions, w.biosphere, spec, year, site_ok)?)
    }

    fn scene_point(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, q: &PlaceQuery) -> Result<ScenePoint, SocietyFault> {
        Ok(self.try_scene_point(planet, m, q)?)
    }

    fn genesis_map(&self, w: &SocietyWorld<'_>, spec: &GenesisSpec, home_year: CosmicYear, year: CosmicYear) -> Result<(PoliticalMap, MapLore), SocietyFault> {
        Ok(self.genesis_map_in(w.tech, w.planet, w.conditions, w.biosphere, spec, home_year, year)?)
    }

    /// \[NEW\] Without making a name: a yearly walk over centuries reads one per year.
    fn genesis_counts(&self, w: &SocietyWorld<'_>, spec: &GenesisSpec, home_year: CosmicYear, year: CosmicYear) -> Result<GenesisCounts, SocietyFault> {
        Ok(self.genesis_reading(w.tech, w.planet, w.conditions, w.biosphere, spec, home_year, year)?.1.genesis_counts())
    }

    /// \[NEW\] (stubs:S16) From the same tech_tier query as the maps (Fixed: spec.tech, no steps).
    /// we-world turns it into the cataclysm tech epochs (p5 2.3).
    fn genesis_tech(&self, w: &SocietyWorld<'_>, spec: &GenesisSpec, home_year: CosmicYear, to: Year) -> Result<(TechTier, Vec<(Year, TechTier)>), SocietyFault> {
        let (world, sp) = self.genesis_world(w.tech, w.planet, w.conditions, w.biosphere, spec, home_year)?;
        let sp = world.species[sp].id;
        let from = home_year.0.floor() as Year;
        Ok((world.civ.tech_tier(sp, from), world.civ.tech_changes(sp, from, to)))
    }

    fn point_at(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, lat: f64, lon: f64) -> Result<ScenePoint, SocietyFault> {
        self.try_point_at(planet, m, lat, lon).ok_or(SocietyFault::NoSettlement)
    }

    fn trip(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, from: &ScenePoint, settlement: SiteId) -> Result<Trip, NoLandRoute> {
        let s = Self::settlement(m, settlement).ok_or(NoLandRoute { to: settlement })?;
        if !Self::same_landmass(planet, from.cell, s.cell) {
            return Err(NoLandRoute { to: settlement });
        }
        let km = gc_km((from.lat, from.lon), (s.lat, s.lon), planet.card().radius_m / 1000.0) * RAIL_DETOUR;
        let rail = matches!(m.tech, TechTier::Industrial | TechTier::Modern);
        let kmh = if rail { RAIL_KMH } else { WALK_KMH * WALK_DAY_SHARE };
        Ok(Trip { km, minutes: (km / kmh * 60.0).ceil().clamp(1.0, f64::from(u32::MAX)) as u32, mode: if rail { TravelMode::Rail } else { TravelMode::Foot } })
    }

    fn polity(&self, w: &SocietyWorld<'_>, year: CosmicYear, gifts: &[GiftKey]) -> Result<Box<dyn PolityQuery>, SocietyFault> {
        Ok(Box::new(self.polity_world_in(w.tech, w.planet, w.conditions, w.biosphere, year, gifts)?))
    }

    fn genesis_polity(&self, w: &SocietyWorld<'_>, spec: &GenesisSpec, home_year: CosmicYear) -> Result<Box<dyn PolityQuery>, SocietyFault> {
        Ok(Box::new(self.genesis_polity_in(w.tech, w.planet, w.conditions, w.biosphere, spec, home_year)?))
    }

    fn coexistence(&self, w: &SocietyWorld<'_>, year: CosmicYear, gifts: &[GiftKey]) -> Result<Coexistence, SocietyFault> {
        Ok(self.coexistence_in(w.tech, w.planet, w.conditions, w.biosphere, year, gifts)?)
    }
}

/// Seed of the stream that places things inside a settlement (roads, markets) - reserved for we-links.
pub fn place_stream(seed: u64, site: SiteId) -> we_core::rng::Stream {
    stream(seed, DOM_PLACE).sub(site)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::surface::tests::earth;
    use we_contracts::consistency::{home_setup_errors, population_errors};
    use we_contracts::genesis::HomeSpec;
    use we_contracts::world::{PlanetRef, SpeciesProfile};
    use we_cosmos::SurfaceHandle;

    pub(crate) fn handle() -> SurfaceHandle {
        SurfaceHandle::new((*earth()).clone())
    }

    pub(crate) fn conditions(h: &SurfaceHandle) -> PlanetConditions {
        let card = PlanetHandle::card(h);
        PlanetConditions {
            planet: PlanetRef { seed: WorldSeed(11), path: [0; 5], planet_id: we_core::id::PlanetId(3) },
            world_type: "terrestrial".into(),
            star_class: "G".into(),
            star_mass_sun: 1.0,
            star_age_gyr: 4.6,
            gravity_g: card.gravity_g,
            pressure_bar: card.pressure_bar,
            o2_bar: 0.21 * card.pressure_bar,
            t_surface_k: card.t_surface_k,
            sea_fraction: card.sea_fraction,
            land_fraction: card.land_fraction,
            ice_fraction: card.ice_fraction,
            hydrothermal_vents: false,
            solar_day_h: card.solar_day_h,
            year_days: card.year_days,
            has_life: true,
            land_plants: true,
            biosphere_from: Some(CosmicYear(1.0e9)),
            minds_from: Some(CosmicYear(4.0e9)),
            life_until: None,
            fingerprint: PlanetHandle::fingerprint(h),
        }
    }

    fn profile(id: u64, human: bool, habitat: Habitat) -> SpeciesProfile {
        SpeciesProfile {
            species_id: SpeciesId(id), is_human: human, solo_mind: false, name: format!("sp{id}"), habitat, diet: prop(if human { "omnivore" } else { "filter" }), fire: human,
            density: 1.0, communication: we_contracts::scales::Communication::ALL[0], lifespan_y: 70.0, maturity_y: 16.0, o2_min_bar: 0.1, t_min_c: -15.0, t_max_c: 40.0, p_min_bar: 0.3, p_max_bar: 3.0,
            mass_kg: 70.0, sex_system: we_contracts::scales::SexSystem::Two, manipulator: if human { 0.9 } else { 0.5 }, tech_cap: if human { 16 } else { 9 },
        }
    }

    pub(crate) fn biosphere(c: &PlanetConditions, two: bool) -> Biosphere {
        let mut species = vec![profile(1, true, Habitat::Land)];
        if two {
            species.push(profile(2, false, Habitat::Water));
        }
        Biosphere { planet: c.planet.clone(), epoch: 0, year: CosmicYear(4.0e9), shares: if two { vec![0.8, 0.2] } else { vec![1.0] }, species, genesis: false }
    }

    fn engine(tech: TechConfig) -> SocietyEngine {
        SocietyEngine::new(tech, Arc::new(NameService::default_service()))
    }

    /// The port's view of a test world.
    fn port<'a>(h: &'a SurfaceHandle, c: &'a PlanetConditions, b: &'a Biosphere, tech: &'a TechConfig) -> SocietyWorld<'a> {
        SocietyWorld { planet: h, conditions: c, biosphere: b, tech }
    }

    const Y: f64 = 4.0e9 + 12_345.0;

    #[test]
    fn political_map_is_consistent_deterministic_and_order_independent() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let a = engine(TechConfig::default());
        let (m, lore) = a.try_political_map(&h, &c, &b, CosmicYear(Y), &[]).unwrap();
        assert_eq!(population_errors(&m), vec![]);
        assert_eq!(m.tech, TechTier::Medieval);
        assert!(m.population > 1_000_000, "a medieval Earth holds millions, got {}", m.population);
        assert!(m.countries.len() >= 2 && m.countries.len() < m.provinces.len(), "{} countries of {} provinces", m.countries.len(), m.provinces.len());
        assert!(m.settlements.iter().all(|s| !s.name.is_empty()));
        assert_eq!(m.settlements.iter().filter(|s| s.tier.as_str() == "capital").count(), m.countries.len());
        assert!(m.countries.iter().all(|k| m.settlements.iter().any(|s| s.settlement_id == k.capital_id && s.country_id == Some(k.country_id))));
        assert_eq!(lore.states.len(), m.countries.len());
        let urban: u64 = m.settlements.iter().map(|s| s.urban).sum();
        assert!(urban > 0 && (urban as f64) < 0.5 * m.population as f64);
        // Another engine, queried in another order, answers the same.
        let later = CosmicYear(Y + 150.0);
        let tech = TechConfig::default();
        let w = port(&h, &c, &b, &tech);
        let m2 = a.political_map(&w, later, &[]).unwrap().0;
        let z = engine(TechConfig::default());
        assert_eq!(z.political_map(&w, later, &[]).unwrap().0, m2);
        assert_eq!(z.political_map(&w, CosmicYear(Y), &[]).unwrap(), (m.clone(), lore.clone()));
        assert_ne!(m2.population, m.population);
        assert_eq!(population_errors(&m2), vec![]);
        // Places.
        let big = m.settlements.iter().max_by_key(|s| s.urban).unwrap();
        let p = a.scene_point(&h, &m, &PlaceQuery { settlement_id: big.settlement_id, roll: 0.0 }).unwrap();
        assert_eq!((p.settlement_id, p.local_people, p.is_land), (big.settlement_id, big.urban, true));
        let wild = a.scene_point(&h, &m, &PlaceQuery { settlement_id: big.settlement_id, roll: 0.999 }).unwrap();
        assert!(wild.local_people <= RURAL_MAX_PEOPLE && wild.is_land);
        assert!(a.try_scene_point(&h, &m, &PlaceQuery { settlement_id: big.settlement_id, roll: 1.0 }).is_err());
        // The port refuses a bad roll and an unknown settlement instead of answering somewhere else.
        assert_eq!(a.scene_point(&h, &m, &PlaceQuery { settlement_id: big.settlement_id, roll: 1.0 }), Err(SocietyFault::BadRoll));
        let nowhere = SiteId { cell: CellId(u32::MAX), nth: 0 };
        assert_eq!(a.scene_point(&h, &m, &PlaceQuery { settlement_id: nowhere, roll: 0.5 }), Err(SocietyFault::UnknownSettlement));
        let empty = PoliticalMap { settlements: vec![], ..m.clone() };
        assert_eq!(a.point_at(&h, &empty, big.lat, big.lon), Err(SocietyFault::NoSettlement));
        let at = a.point_at(&h, &m, big.lat, big.lon).unwrap();
        assert_eq!((at.settlement_id, at.local_people), (big.settlement_id, big.urban));
        // Trips: on foot, 1.4 km/h of elapsed time; none across the sea.
        let near = m.settlements.iter().filter(|s| s.cell != big.cell && SocietyEngine::same_landmass(&h, big.cell, s.cell)).min_by(|x, y| gc_km((x.lat, x.lon), (big.lat, big.lon), 6371.0).total_cmp(&gc_km((y.lat, y.lon), (big.lat, big.lon), 6371.0))).unwrap();
        let t = a.trip(&h, &m, &at, near.settlement_id).unwrap();
        assert_eq!(t.mode, TravelMode::Foot);
        assert!((f64::from(t.minutes) - t.km / 1.4 * 60.0).abs() <= 1.0 && t.km > 0.0);
        let far = m.settlements.iter().find(|s| !SocietyEngine::same_landmass(&h, big.cell, s.cell));
        if let Some(far) = far {
            assert!(a.trip(&h, &m, &at, far.settlement_id).is_err());
        }
    }

    #[test]
    fn the_space_branch_needs_a_provider_and_asks_it_once() {
        use crate::civ::space::{tests::SyntheticTargets, TargetError};
        use std::sync::atomic::{AtomicU32, Ordering};
        #[derive(Debug, Default)]
        struct Counted(AtomicU32);
        impl TargetProvider for Counted {
            fn targets(&self, w: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                SyntheticTargets.targets(w)
            }
            fn minds(&self, w: &CivWorld, t: &SpaceTarget, y: f64) -> bool {
                SyntheticTargets.minds(w, t, y)
            }
        }
        #[derive(Debug)]
        struct Broken;
        impl TargetProvider for Broken {
            fn targets(&self, _: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError> {
                Err(TargetError("no sky".into()))
            }
            fn minds(&self, _: &CivWorld, _: &SpaceTarget, _: f64) -> bool {
                false
            }
        }
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let cfg = |space| TechConfig::Chronicle(we_contracts::genesis::ChronicleConfig { space, ..Default::default() });
        let world = |e: &SocietyEngine| e.world(&e.tech, &h, &c, &b, SocietyEngine::mode(&e.tech, &[]).unwrap());
        // No invented neighbourhood: without a provider the query fails, and a provider's error is passed on.
        assert!(matches!(world(&engine(cfg(true))), Err(SocietyError::NoTargetProvider)));
        assert!(matches!(engine(cfg(true)).try_political_map(&h, &c, &b, CosmicYear(Y), &[]), Err(SocietyError::NoTargetProvider)));
        assert!(matches!(world(&engine(cfg(true)).with_targets(Arc::new(Broken))), Err(SocietyError::Targets(e)) if e.0 == "no sky"));
        // The port reports both, for the tech of the world that is asked about (the engine's own has no
        // space branch).
        let on = cfg(true);
        let asked = port(&h, &c, &b, &on);
        let spec = GenesisSpec::default();
        let no_sky = SocietyFault::Targets("no sky".into());
        for (e, want) in [(engine(TechConfig::default()), SocietyFault::NoTargetProvider), (engine(TechConfig::default()).with_targets(Arc::new(Broken)), no_sky.clone())] {
            assert_eq!(e.political_map(&asked, CosmicYear(Y), &[]).unwrap_err(), want);
            assert_eq!(e.genesis_home(&asked, &spec, CosmicYear(Y), None).unwrap_err(), want);
        }
        assert_eq!(no_sky.to_string(), "space targets: no sky");
        // The branch is off by default: no provider is asked.
        let counted = Arc::new(Counted::default());
        assert!(world(&engine(cfg(false)).with_targets(counted.clone())).is_ok());
        assert_eq!(counted.0.load(Ordering::Relaxed), 0);
        // With a provider its targets reach the civilisation, and they are fetched once.
        let e = engine(cfg(true)).with_targets(counted.clone());
        let w = world(&e).unwrap_or_else(|x| panic!("{x}"));
        let CivMode::Chronicle { space: Some(s), .. } = &w.civ.mode else { panic!("space branch") };
        assert_eq!(*s.targets, SyntheticTargets.targets(&w.civ.world).unwrap());
        assert_eq!(w.civ.world.path, c.planet.path);
        assert!(world(&e).is_ok());
        assert_eq!(counted.0.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn two_species_coexist_with_their_own_histories() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, true);
        let e = engine(TechConfig::Fixed(TechTier::Bronze));
        let co = e.try_coexistence(&h, &c, &b, CosmicYear(Y), &[]).unwrap();
        assert_eq!(co.species.len(), 2);
        assert_eq!(co, engine(TechConfig::Fixed(TechTier::Bronze)).try_coexistence(&h, &c, &b, CosmicYear(Y), &[]).unwrap());
        let lead = &co.species[0];
        assert!(lead.sites > 0 && lead.states > 0 && lead.people > 0.0 && !lead.history.is_empty());
        // The lead layer is the one the port map is built from.
        let (_, lore) = e.try_political_map(&h, &c, &b, CosmicYear(Y), &[]).unwrap();
        assert_eq!(lore.history, lead.history);
        assert!(co.contacts.windows(2).all(|p| (p[0].a, p[0].b, p[0].prov_a, p[0].prov_b) < (p[1].a, p[1].b, p[1].prov_a, p[1].prov_b)));
        for k in &co.contacts {
            assert!(k.a < k.b && k.b < co.species.len() && k.cells > 0);
            assert!(k.prov_a < co.species[k.a].provinces && k.prov_b < co.species[k.b].provinces);
        }
        let cells: Vec<u32> = co.species.iter().map(|s| s.sites).collect();
        let p = co.pressure(0, 1, &cells);
        assert!((0.0..=1.0).contains(&p));
        assert_eq!(co.contacts.is_empty(), p == 0.0);
    }

    #[test]
    fn two_species_add_up_through_the_port() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, true);
        let poor = engine(TechConfig::Fixed(TechTier::Bronze));
        let bronze = TechConfig::Fixed(TechTier::Bronze);
        let (m, _) = poor.political_map(&port(&h, &c, &b, &bronze), CosmicYear(Y), &[]).unwrap();
        assert_eq!(population_errors(&m), vec![]);
        assert!(m.population > 0 && m.by_species.len() == 2);
        let water = m.by_species[1].people as f64 / m.population as f64;
        assert!((water - 0.2).abs() < 0.02, "the second species keeps its share: {water}");
        assert!(poor.try_political_map(&h, &c, &Biosphere { genesis: true, ..b.clone() }, CosmicYear(Y), &[]).is_err());
        let genesis = Biosphere { genesis: true, ..b.clone() };
        assert_eq!(poor.political_map(&port(&h, &c, &genesis, &bronze), CosmicYear(Y), &[]).unwrap_err(), SocietyFault::GenesisBiosphere);
        let none = Biosphere { species: vec![], shares: vec![], ..b };
        assert_eq!(poor.political_map(&port(&h, &c, &none, &bronze), CosmicYear(Y), &[]).unwrap_err(), SocietyFault::NoSpecies);
    }

    #[test]
    fn polity_world_continues_the_history() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let e = engine(TechConfig::Fixed(TechTier::Medieval));
        let (map, _) = e.try_political_map(&h, &c, &b, CosmicYear(Y), &[]).unwrap();
        let mut w = e.try_polity_world(&h, &c, &b, CosmicYear(Y), &[]).unwrap();
        assert!(w.validate().is_empty(), "{:?}", w.validate());
        // same people as the map (rounding per settlement aside).
        let diff = (w.sim.world_population() as f64 - map.population as f64).abs();
        assert!(diff <= map.settlements.len() as f64 + 0.001 * map.population as f64, "{} vs {}", w.sim.world_population(), map.population);
        assert!(w.sim.alive().len() >= map.countries.len().min(1));
        w.advance(50.0).unwrap();
        assert!(w.validate().is_empty());
        assert!(e.try_polity_world(&h, &c, &b, CosmicYear(-1.0), &[]).is_err());
    }

    #[test]
    fn genesis_home_passes_the_home_checks_at_every_tier() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let e = engine(TechConfig::default());
        let tech = TechConfig::default();
        let w = port(&h, &c, &b, &tech);
        for tier in [TechTier::Neolithic, TechTier::Medieval, TechTier::Modern] {
            let spec = GenesisSpec { tech: tier, ..Default::default() };
            let (m, home, _) = e.genesis_home(&w, &spec, CosmicYear(Y), None).unwrap();
            assert_eq!(population_errors(&m), vec![], "{tier:?}");
            assert_eq!(home_setup_errors(&HomeSpec { species_id: SpeciesId(1), tech: tier }, &home, &m), vec![], "{tier:?}");
            assert_eq!(e.genesis_home(&w, &spec, CosmicYear(Y), None).unwrap().1, home);
            // The same history read at the home year and a generation later.
            assert_eq!(e.genesis_map(&w, &spec, CosmicYear(Y), CosmicYear(Y)).unwrap().0, m);
            let (next, _) = e.genesis_map(&w, &spec, CosmicYear(Y), CosmicYear(Y + 25.0)).unwrap();
            assert_eq!(population_errors(&next), vec![]);
            let kept = next.countries.iter().filter(|k| m.countries.iter().any(|o| o.country_id == k.country_id && o.name == k.name)).count();
            assert!(kept * 2 >= m.countries.len(), "most countries survive 25 years: {kept} of {}", m.countries.len());
            let home_city = next.settlements.iter().find(|s| s.settlement_id == home.city_id).unwrap();
            assert_eq!(home_city.name, home.point.settlement_name);
        }
        let (modern, _) = e.genesis_map(&w, &GenesisSpec { tech: TechTier::Modern, ..Default::default() }, CosmicYear(Y), CosmicYear(Y)).unwrap();
        let (stone, _) = e.genesis_map(&w, &GenesisSpec { tech: TechTier::Neolithic, ..Default::default() }, CosmicYear(Y), CosmicYear(Y)).unwrap();
        assert!(modern.population > 20 * stone.population, "{} vs {}", modern.population, stone.population);
        // F.4 step 2: the Modern genesis map carries the Earth 2026 land density.
        let s = crate::surface::tests::earth_surface();
        let land: f64 = (0..s.n).filter(|i| !s.sea[*i]).map(|i| s.area_km2 * s.frac[i]).sum();
        let want = MODERN_PEOPLE * land / MODERN_LAND_KM2;
        assert!((modern.population as f64 - want).abs() <= 1.0 + 1e-9 * want, "{} vs {want}", modern.population);
        let sched = engine(TechConfig::Schedule { initial: TechTier::Bronze, changes: vec![(Y as i64 - 10, TechTier::Iron)] });
        let wrong = GenesisSpec { tech: TechTier::Bronze, ..Default::default() };
        assert_eq!(sched.try_genesis_home(&h, &c, &b, &wrong, CosmicYear(Y)).unwrap_err(), SocietyError::TechMismatch { want: TechTier::Bronze, have: TechTier::Iron });
        let missing = GenesisSpec { species: Some(SpeciesId(99)), ..Default::default() };
        assert_eq!(e.try_genesis_home(&h, &c, &b, &missing, CosmicYear(Y)).unwrap_err(), SocietyError::SpeciesMissing);
    }

    /// s05 8.10: the names on the map and in the genesis home come from the service the engine was given
    /// (the one whose hash the snapshot stamps), not from a private default one.
    #[test]
    fn every_name_comes_from_the_given_names_service() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let spec = GenesisSpec::default();
        let tech = TechConfig::default();
        let w = port(&h, &c, &b, &tech);
        let (m, home, _) = engine(tech.clone()).genesis_home(&w, &spec, CosmicYear(Y), None).unwrap();
        let kin = &home.people[0];
        // Another generator: it may not give the names the default one gave to these two.
        let taken = [m.settlements[0].name.to_lowercase(), kin.name.to_lowercase()];
        let svc = Arc::new(NameService::new(we_names::NamesSettings { reserved_substrings: taken.to_vec(), ..Default::default() }).unwrap());
        assert_ne!(svc.generator_hash().unwrap(), NameService::default_service().generator_hash().unwrap());
        let e = SocietyEngine::new(TechConfig::default(), svc.clone());
        assert!(Arc::ptr_eq(e.names(), &svc));
        let (m2, home2, _) = e.genesis_home(&w, &spec, CosmicYear(Y), None).unwrap();
        assert_eq!((m2.population, m2.settlements.len(), home2.city_id), (m.population, m.settlements.len(), home.city_id), "only the names differ");
        let names: Vec<&String> = m2.settlements.iter().map(|s| &s.name).chain(m2.provinces.iter().map(|p| &p.name)).chain(m2.countries.iter().map(|k| &k.name)).chain(home2.people.iter().map(|p| &p.name)).collect();
        for n in names {
            assert!(!taken.iter().any(|t| n.to_lowercase().contains(t.as_str())), "{n} is reserved in the given service ({taken:?})");
        }
        assert_eq!(home2.people[0].person_id, kin.person_id);
    }

    /// The home belongs to the wanted species: the human on the Earth preset also where a native
    /// outweighs them, the lead species elsewhere, and the named one wherever a species is named.
    #[test]
    fn the_genesis_home_is_placed_for_the_wanted_species() {
        use we_contracts::genesis::PlanetPreset;
        let h = handle();
        let c = conditions(&h);
        let native = SpeciesProfile { fire: true, tech_cap: 16, ..profile(2, false, Habitat::Land) };
        let b = Biosphere { species: vec![profile(1, true, Habitat::Land), native], shares: vec![0.3, 0.7], ..biosphere(&c, false) };
        let e = engine(TechConfig::default());
        for (planet_preset, species, want) in [
            (PlanetPreset::Earth, None, SpeciesId(1)),
            (PlanetPreset::Earth, Some(SpeciesId(2)), SpeciesId(2)),
            (PlanetPreset::default(), None, SpeciesId(2)),
            (PlanetPreset::default(), Some(SpeciesId(1)), SpeciesId(1)),
        ] {
            let spec = GenesisSpec { planet_preset, species, ..Default::default() };
            let (m, home, lore) = e.try_genesis_home(&h, &c, &b, &spec, CosmicYear(Y)).unwrap();
            assert_eq!(lore.species, Some(want), "{spec:?}");
            let city = m.settlements.iter().find(|s| s.settlement_id == home.city_id).unwrap();
            assert!(city.species.iter().any(|x| x.species_id == want && x.people > 0), "{spec:?}: {:?}", city.species);
            // A map alone has no home, so it names no species.
            assert_eq!(e.try_genesis_map(&h, &c, &b, &spec, CosmicYear(Y), CosmicYear(Y)).unwrap().1.species, None);
        }
    }

    /// The tier that was checked is the tier of the whole genesis world: a fire-less native with the
    /// larger share does not pull the map, the home or the polity of a human genesis to the Neolithic.
    #[test]
    fn a_genesis_world_is_built_at_the_tier_of_its_own_species() {
        use we_contracts::genesis::PlanetPreset;
        let h = handle();
        let c = conditions(&h);
        let native = SpeciesProfile { fire: false, ..profile(2, false, Habitat::Land) };
        let b = Biosphere { species: vec![profile(1, true, Habitat::Land), native], shares: vec![0.3, 0.7], ..biosphere(&c, false) };
        let e = engine(TechConfig::default());
        let year = CosmicYear(Y);
        for (planet_preset, species) in [(PlanetPreset::Earth, None), (PlanetPreset::default(), Some(SpeciesId(1)))] {
            let spec = GenesisSpec { planet_preset, species, tech: TechTier::Medieval, ..Default::default() };
            let (m, home, lore) = e.try_genesis_home(&h, &c, &b, &spec, year).unwrap();
            assert_eq!((m.tech, lore.species), (TechTier::Medieval, Some(SpeciesId(1))), "{spec:?}");
            assert_eq!(home_setup_errors(&HomeSpec { species_id: SpeciesId(1), tech: TechTier::Medieval }, &home, &m), vec![], "{spec:?}");
            assert_eq!(population_errors(&m), vec![]);
            // The tech timeline and the map of a later year agree with the home map.
            assert_eq!(e.genesis_tech(&port(&h, &c, &b, &e.tech), &spec, year, Y as i64 + 100).unwrap(), (m.tech, vec![]));
            let (later, _) = e.try_genesis_map(&h, &c, &b, &spec, year, CosmicYear(Y + 25.0)).unwrap();
            assert_eq!(later.tech, m.tech);
            assert!(later.settlements.iter().any(|s| s.settlement_id == home.city_id && s.name == home.point.settlement_name));
            // So does the polity world: the same settlements with the same people.
            let w = e.try_genesis_polity(&h, &c, &b, &spec, year).unwrap();
            assert_eq!(w.sim.geo.tier, m.tech);
            let diff = (w.sim.world_population() as f64 - m.population as f64).abs();
            assert!(diff <= m.settlements.len() as f64 + 0.001 * m.population as f64, "{} vs {}", w.sim.world_population(), m.population);
        }
        // With no species asked for the native leads, and it has no Medieval tier.
        let native_led = GenesisSpec { tech: TechTier::Medieval, ..Default::default() };
        assert_eq!(e.try_genesis_home(&h, &c, &b, &native_led, year).unwrap_err(), SocietyError::TechMismatch { want: TechTier::Medieval, have: TechTier::Neolithic });
    }

    /// With no species asked for, the genesis species is the lead species of the maps: the first by share
    /// that can settle the planet, not one that has no settlement on it.
    #[test]
    fn the_genesis_lead_species_can_settle_the_planet() {
        let h = handle();
        let c = conditions(&h);
        let nowhere = SpeciesProfile { t_min_c: 90.0, t_max_c: 100.0, ..profile(2, false, Habitat::Land) };
        let b = Biosphere { species: vec![profile(1, true, Habitat::Land), nowhere], shares: vec![0.3, 0.7], ..biosphere(&c, false) };
        let e = engine(TechConfig::default());
        let spec = GenesisSpec::default();
        let (m, home, lore) = e.try_genesis_home(&h, &c, &b, &spec, CosmicYear(Y)).unwrap();
        assert_eq!(lore.species, Some(SpeciesId(1)));
        assert_eq!(home_setup_errors(&HomeSpec { species_id: SpeciesId(1), tech: spec.tech }, &home, &m), vec![]);
        // Asked for by name, it is refused instead of being replaced.
        let named = GenesisSpec { species: Some(SpeciesId(2)), tech: TechTier::Neolithic, ..Default::default() };
        assert_eq!(e.try_genesis_home(&h, &c, &b, &named, CosmicYear(Y)).unwrap_err(), SocietyError::NoSites);
        assert_eq!(e.try_genesis_home(&h, &c, &b, &spec, CosmicYear(f64::NAN)).unwrap_err(), SocietyError::BadYear);
    }

    #[test]
    fn genesis_follows_the_configured_tech_tier() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        // Schedule: the genesis map read after a scheduled change follows the schedule (s04b C.5: tech_tier
        // driven by WorldConfig.tech is the only tier source).
        let sched = engine(TechConfig::Schedule { initial: TechTier::Bronze, changes: vec![(Y as i64 + 10, TechTier::Iron)] });
        let spec = GenesisSpec { tech: TechTier::Bronze, ..Default::default() };
        let (home, _) = sched.try_genesis_map(&h, &c, &b, &spec, CosmicYear(Y), CosmicYear(Y)).unwrap();
        assert_eq!(home.tech, TechTier::Bronze);
        let (later, _) = sched.try_genesis_map(&h, &c, &b, &spec, CosmicYear(Y), CosmicYear(Y + 25.0)).unwrap();
        assert_eq!(later.tech, TechTier::Iron, "the scheduled change at Y+10 is followed");
        // The tech timeline of the same genesis world names the same step.
        let to = Y as i64 + 100;
        let timeline = (TechTier::Bronze, vec![(Y as i64 + 10, TechTier::Iron)]);
        assert_eq!(sched.genesis_tech(&port(&h, &c, &b, &sched.tech), &spec, CosmicYear(Y), to).unwrap(), timeline);
        // The timeline follows the tech of the world that is asked about, not the engine's own.
        let fixed = engine(TechConfig::default());
        assert_eq!(fixed.genesis_tech(&port(&h, &c, &b, &sched.tech), &spec, CosmicYear(Y), to).unwrap(), timeline);
        let iron = GenesisSpec { tech: TechTier::Iron, ..Default::default() };
        assert_eq!(fixed.genesis_tech(&port(&h, &c, &b, &fixed.tech), &iron, CosmicYear(Y), to).unwrap(), (TechTier::Iron, vec![]), "Fixed: spec.tech for the whole span");
        assert_eq!(
            fixed.genesis_tech(&port(&h, &c, &b, &sched.tech), &iron, CosmicYear(Y), to).unwrap_err(),
            SocietyFault::TechMismatch { want: TechTier::Iron, have: TechTier::Bronze },
            "rule 6 holds for the timeline too"
        );
        assert_eq!(population_errors(&later), vec![]);
        // Rule 6 with the fire cap: a fire-less species cannot found a Medieval genesis world.
        let mut fireless = b.clone();
        fireless.species[0].fire = false;
        let e = engine(TechConfig::default());
        let medieval = GenesisSpec { tech: TechTier::Medieval, ..Default::default() };
        assert_eq!(e.try_genesis_map(&h, &c, &fireless, &medieval, CosmicYear(Y), CosmicYear(Y)).unwrap_err(), SocietyError::TechMismatch { want: TechTier::Medieval, have: TechTier::Neolithic });
        let stone = GenesisSpec { tech: TechTier::Neolithic, ..Default::default() };
        assert_eq!(e.try_genesis_map(&h, &c, &fireless, &stone, CosmicYear(Y), CosmicYear(Y)).unwrap().0.tech, TechTier::Neolithic);
        // Chronicle: the chronicle's tier is the genesis tier; exactly one spec.tech fits the year (rule 6:
        // the genesis search walks years upstream), instead of every tier being built as if Fixed.
        let chron = engine(TechConfig::Chronicle(Default::default()));
        let year = CosmicYear(4.0e9 + 900_000.0);
        let tiers = [TechTier::Neolithic, TechTier::Bronze, TechTier::Iron, TechTier::Medieval, TechTier::EarlyModern, TechTier::Industrial, TechTier::Modern];
        let mut fits = Vec::new();
        for t in tiers {
            match chron.try_genesis_map(&h, &c, &b, &GenesisSpec { tech: t, ..Default::default() }, year, year) {
                Ok((m, _)) => {
                    assert_eq!(m.tech, t);
                    fits.push(t);
                }
                Err(SocietyError::TechMismatch { want, have }) => assert!(want == t && have != t),
                Err(other) => panic!("{t:?}: {other:?}"),
            }
        }
        assert_eq!(fits.len(), 1, "{fits:?}");
    }

    #[test]
    fn genesis_counts_are_those_of_the_genesis_map() {
        let h = handle();
        let c = conditions(&h);
        let b = Biosphere { genesis: true, ..biosphere(&c, true) };
        let home = CosmicYear(Y);
        let schedule = TechConfig::Schedule { initial: TechTier::Bronze, changes: vec![(Y as i64 + 10, TechTier::Iron)] };
        for (cfg, tier) in [(TechConfig::default(), TechTier::Medieval), (TechConfig::default(), TechTier::Modern), (schedule, TechTier::Bronze)] {
            let spec = GenesisSpec { tech: tier, ..Default::default() };
            // One engine answers only counts, the other only maps: neither leans on the other's caches.
            let (counting, mapping) = (engine(cfg.clone()), engine(cfg.clone()));
            let w = port(&h, &c, &b, &cfg);
            let mut seen = Vec::new();
            for later in [0.0, 1.0, 25.0, 150.0] {
                let year = CosmicYear(Y + later);
                let n = counting.genesis_counts(&w, &spec, home, year).unwrap();
                let (m, lore) = mapping.genesis_map(&w, &spec, home, year).unwrap();
                assert_eq!(population_errors(&m), vec![], "{tier:?} +{later}");
                assert_eq!(n, GenesisCounts::of(&m), "{tier:?} +{later}");
                assert!(!n.countries.is_empty() && n.owners.len() == m.settlements.len(), "{tier:?} +{later}");
                assert_eq!(n.countries.iter().map(|k| k.population).sum::<u64>() + m.unclaimed_population, m.population);
                assert_eq!(n.people.values().sum::<u64>(), m.population, "{tier:?} +{later}");
                // The map is the same after a query for counts.
                assert_eq!(counting.genesis_map(&w, &spec, home, year).unwrap(), (m, lore), "{tier:?} +{later}");
                seen.push(n);
            }
            assert_ne!(seen[0], seen[3], "{tier:?}: 150 years change the people or the borders");
            // Read backwards the years answer the same.
            assert_eq!(counting.genesis_counts(&w, &spec, home, home).unwrap(), seen[0]);
            // The Modern anchor reads the home year once, not once per year asked.
            assert_eq!(lock(&counting.home_people).len(), usize::from(tier == TechTier::Modern));
        }
        let e = engine(TechConfig::default());
        let tech = TechConfig::default();
        let w = port(&h, &c, &b, &tech);
        let spec = GenesisSpec::default();
        assert_eq!(e.genesis_counts(&w, &spec, home, CosmicYear(-1.0)).unwrap_err(), SocietyFault::BadYear);
        let missing = GenesisSpec { species: Some(SpeciesId(99)), ..Default::default() };
        assert_eq!(e.genesis_counts(&w, &missing, home, home).unwrap_err(), SocietyFault::SpeciesMissing);
        // The tech is the world's, not the engine's: the counts of an engine built for another tech.
        let bronze = TechConfig::Schedule { initial: TechTier::Bronze, changes: vec![] };
        let of_bronze = GenesisSpec { tech: TechTier::Bronze, ..Default::default() };
        let asked = port(&h, &c, &b, &bronze);
        assert_eq!(e.genesis_counts(&asked, &of_bronze, home, home), engine(bronze.clone()).genesis_counts(&asked, &of_bronze, home, home));
        assert_eq!(e.genesis_counts(&asked, &spec, home, home).unwrap_err(), SocietyFault::TechMismatch { want: spec.tech, have: TechTier::Bronze });
        // A map without people has no countries and no owners; the counts say the same.
        let (w, mut r) = e.genesis_reading(&tech, &h, &c, &b, &spec, home, home).unwrap();
        r.scripted_total = Some(0);
        let (empty, _) = e.assemble(&w, home, &r);
        assert_eq!((empty.population, r.genesis_counts()), (0, GenesisCounts::default()));
        assert_eq!(GenesisCounts::of(&empty), GenesisCounts::default());
    }

    #[test]
    fn genesis_polity_has_armies_and_wars() {
        let h = handle();
        let c = conditions(&h);
        let b = Biosphere { genesis: true, ..biosphere(&c, false) };
        let e = engine(TechConfig::default());
        let spec = GenesisSpec::default();
        // A genesis biosphere has no polity through the generic query, but has one through the genesis query.
        assert_eq!(e.try_polity_world(&h, &c, &b, CosmicYear(Y), &[]).unwrap_err(), SocietyError::GenesisBiosphere);
        let (map, home, _) = e.try_genesis_home(&h, &c, &b, &spec, CosmicYear(Y)).unwrap();
        let mut w = e.try_genesis_polity(&h, &c, &b, &spec, CosmicYear(Y)).unwrap();
        assert!(w.validate().is_empty(), "{:?}", w.validate());
        assert_eq!(w.year(), Y.floor() as Year);
        // The genesis map's population anchor.
        let diff = (w.sim.world_population() as f64 - map.population as f64).abs();
        assert!(diff <= map.settlements.len() as f64 + 0.001 * map.population as f64, "{} vs {}", w.sim.world_population(), map.population);
        // The home lies in a state of the polity world.
        let home_cell = map.settlements.iter().find(|s| s.settlement_id == home.city_id).unwrap().cell;
        let home_state = w.state_of(home_cell.0).expect("the home is in a state");
        assert!(w.state_card(home_state).unwrap().army > 0.0);
        let armed = w.states(true).into_iter().filter(|s| w.state_card(*s).is_ok_and(|c| c.army > 0.0)).count();
        assert!(armed > 0);
        w.advance(100.0).unwrap();
        assert!(w.validate().is_empty(), "{:?}", w.validate());
        assert!(w.count(crate::polity::PKind::WarDeclared) > 0, "a century of a genesis world has some war");
        // Deterministic.
        let mut again = e.try_genesis_polity(&h, &c, &b, &spec, CosmicYear(Y)).unwrap();
        again.advance(100.0).unwrap();
        assert_eq!(again.fingerprint(), w.fingerprint());
    }

    #[test]
    fn history_runs_on_across_the_old_era_boundaries() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let e = engine(TechConfig::default());
        let w = e.world(&e.tech, &h, &c, &b, SocietyEngine::mode(&e.tech, &[]).unwrap()).unwrap();
        let sp = w.species[e.lead(&w, Y as i64)].id;
        let m0 = 4_000_000_000i64;
        // One run behind every year of the segment window: no restart at 4000-year marks.
        let o = e.origin(&w, sp, m0 + 3999);
        assert_eq!(o, HistoryOrigin { start: m0 - WINDOW, segment: m0, cause: RestartCause::MindsArrive });
        for y in [m0, m0 + 4000, m0 + 8000, m0 + HORIZON_YEARS - 1] {
            assert_eq!(e.origin(&w, sp, y), o, "{y}");
        }
        // The cost cap is an explicit, reported restart on a grid fixed at the segment start.
        let far = e.origin(&w, sp, m0 + HORIZON_YEARS + 5);
        assert_eq!(far, HistoryOrigin { start: m0 - WINDOW + HORIZON_YEARS, segment: m0, cause: RestartCause::Horizon });
        assert!(e.origin(&w, sp, m0 + HORIZON_YEARS).start + WINDOW <= m0 + HORIZON_YEARS);
        // Maps either side of an old era mark come from one history: the later run passes through the
        // earlier year's state.
        let (a, la) = e.try_political_map(&h, &c, &b, CosmicYear((m0 + 3999) as f64), &[]).unwrap();
        let (z, lz) = engine(TechConfig::default()).try_political_map(&h, &c, &b, CosmicYear((m0 + 4000) as f64), &[]).unwrap();
        assert_eq!(la.origin, lz.origin);
        assert_eq!(population_errors(&z), vec![]);
        let kept = z.countries.iter().filter(|k| a.countries.iter().any(|o| o.country_id == k.country_id && o.capital_id == k.capital_id)).count();
        assert!(kept * 10 >= a.countries.len() * 9, "one year later most countries stand: {kept} of {}", a.countries.len());
        let geo = e.geo(&w, &w.species[e.lead(&w, m0 + 4000)], w.civ.tech_tier(sp, m0 + 4000)).1;
        let mut run = Hist::new(e.hist_input(&w, &geo, sp, o.start, m0 + 4000));
        run.run_to(m0 + 3999);
        assert_eq!(run.print.hex(), la.history);
        run.run_to(m0 + 4000);
        assert_eq!(run.print.hex(), lz.history);
        // Schedule mode: a tier change restarts the run on the new grid, reported as such.
        let ch = m0 + 2500;
        let s = engine(TechConfig::Schedule { initial: TechTier::Bronze, changes: vec![(ch, TechTier::Iron)] });
        let ws = s.world(&s.tech, &h, &c, &b, SocietyEngine::mode(&s.tech, &[]).unwrap()).unwrap();
        assert_eq!(s.origin(&ws, sp, ch + 10), HistoryOrigin { start: ch - WINDOW, segment: ch, cause: RestartCause::TechTier });
        assert_eq!(s.origin(&ws, sp, ch - 10).cause, RestartCause::MindsArrive);
    }

    #[test]
    fn chronicle_mode_scripts_the_population() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let e = engine(TechConfig::Chronicle(Default::default()));
        let year = CosmicYear(4.0e9 + 900_000.0);
        let (m, _) = e.try_political_map(&h, &c, &b, year, &[]).unwrap();
        assert_eq!(population_errors(&m), vec![]);
        let chronicle = TechConfig::Chronicle(Default::default());
        let (again, _) = engine(TechConfig::Chronicle(Default::default())).political_map(&port(&h, &c, &b, &chronicle), year, &[]).unwrap();
        assert_eq!(again, m);
        assert!(m.population > 0, "minds have lived here for 900 000 years");
        // Before the minds: nobody, and the history says why.
        assert_eq!(e.try_political_map(&h, &c, &b, CosmicYear(3.0e9), &[]).unwrap_err(), SocietyError::HistoryUnavailable("the year lies outside the mind window"));
        assert_eq!(e.political_map(&port(&h, &c, &b, &chronicle), CosmicYear(3.0e9), &[]).unwrap_err(), SocietyFault::HistoryUnavailable("the year lies outside the mind window".into()));
    }

    /// requests we-society 2: the port takes WorldConfig.tech per call; an engine built with another
    /// tech answers the port with the world's tech.
    #[test]
    fn the_port_reads_the_world_tech() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        // A schedule, because the genesis queries read a Fixed tech of any tier as the tier of the spec.
        let e = engine(TechConfig::Schedule { initial: TechTier::Bronze, changes: vec![] });
        let medieval = TechConfig::Fixed(TechTier::Medieval);
        let own = engine(medieval.clone());
        let w = port(&h, &c, &b, &medieval);
        let (m, lore) = e.political_map(&w, CosmicYear(Y), &[]).unwrap();
        assert_eq!(m.tech, TechTier::Medieval);
        assert_eq!(own.try_political_map(&h, &c, &b, CosmicYear(Y), &[]).unwrap(), (m, lore));
        assert_eq!(e.try_political_map(&h, &c, &b, CosmicYear(Y), &[]).unwrap().0.tech, TechTier::Bronze, "the inherent API keeps the engine's tech");
        // The genesis map, read at another year than the home's; the engine's own tech has no such genesis.
        let spec = GenesisSpec { tech: TechTier::Medieval, ..Default::default() };
        let later = CosmicYear(Y + 25.0);
        assert_eq!(e.try_genesis_map(&h, &c, &b, &spec, CosmicYear(Y), later).unwrap_err(), SocietyError::TechMismatch { want: TechTier::Medieval, have: TechTier::Bronze });
        assert_eq!(e.genesis_map(&w, &spec, CosmicYear(Y), later).unwrap(), own.try_genesis_map(&h, &c, &b, &spec, CosmicYear(Y), later).unwrap());
        // The polity worlds: the year, the states and their cards.
        let cards = |q: &dyn PolityQuery| q.states(false).into_iter().map(|s| q.state_card(s).unwrap()).collect::<Vec<_>>();
        let genesis = e.genesis_polity(&w, &spec, CosmicYear(Y)).unwrap();
        let polity = e.polity(&w, CosmicYear(Y), &[]).unwrap();
        for (q, want) in [(genesis, own.try_genesis_polity(&h, &c, &b, &spec, CosmicYear(Y)).unwrap()), (polity, own.try_polity_world(&h, &c, &b, CosmicYear(Y), &[]).unwrap())] {
            assert_eq!((q.year(), want.year()), (Y as Year, Y as Year));
            assert!(!q.states(true).is_empty());
            assert_eq!(cards(&*q), cards(&want));
            assert_ne!(cards(&*q), cards(&e.try_polity_world(&h, &c, &b, CosmicYear(Y), &[]).unwrap()), "the engine's own tech gives other states");
        }
    }

    /// requests we-society 9: `polity` refuses a genesis biosphere (that world has `genesis_polity`) and
    /// reads the gifts of the call: a gift it cannot parse is an error, not a world without the gift.
    #[test]
    fn the_port_polity_refuses_a_genesis_biosphere_and_a_bad_gift() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let genesis = Biosphere { genesis: true, ..b.clone() };
        let e = engine(TechConfig::default());
        let tech = TechConfig::default();
        assert_eq!(e.polity(&port(&h, &c, &genesis, &tech), CosmicYear(Y), &[]).err(), Some(SocietyFault::GenesisBiosphere));
        let chronicle = TechConfig::Chronicle(Default::default());
        let bad = GiftKey::new("no_such_gift").unwrap();
        let fault = e.polity(&port(&h, &c, &b, &chronicle), CosmicYear(Y), &[bad]).err();
        assert!(matches!(&fault, Some(SocietyFault::Gift(why)) if why.contains("no_such_gift")), "{fault:?}");
    }

    /// requests we-society 1: a genesis home that cannot be placed is an error through the port, not
    /// a degenerate home.
    #[test]
    fn the_port_refuses_a_home_it_cannot_place() {
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let tech = TechConfig::default();
        let never = |_: f64, _: f64| false;
        let e = engine(TechConfig::default());
        assert_eq!(e.genesis_home(&port(&h, &c, &b, &tech), &GenesisSpec::default(), CosmicYear(Y), Some(&never)).unwrap_err(), SocietyFault::NoHome);
        let missing = GenesisSpec { species: Some(SpeciesId(99)), ..Default::default() };
        assert_eq!(e.genesis_home(&port(&h, &c, &b, &tech), &missing, CosmicYear(Y), None).unwrap_err(), SocietyFault::SpeciesMissing);
    }

    /// The caller's test holds for the relatives of the genesis home too: nobody lives in a settlement
    /// it refuses (a relative placed in a too hot one died of heatstroke on his third day). Who lived
    /// there lives in another neighbour settlement, or at home when none passes; the others stay.
    #[test]
    fn relatives_live_only_where_the_caller_lets_people_live() {
        let h = handle();
        let base = conditions(&h);
        let tech = TechConfig::default();
        let e = engine(tech.clone());
        // A parent who comes home can change the housing, and with it whether there is a landlord.
        let household = |s: &HomeSetup| s.people.iter().filter(|k| k.relation.as_str() != "landlord").count();
        // Relatives who lived in a refused settlement and live in another one now.
        let mut moved = 0;
        for seed in 1..=24 {
            let c = PlanetConditions { planet: PlanetRef { seed: WorldSeed(seed), ..base.planet.clone() }, ..base.clone() };
            let b = biosphere(&c, false);
            let w = port(&h, &c, &b, &tech);
            // Soon after the minds arrive: the shortest history.
            let spec = GenesisSpec { tech: TechTier::Medieval, ..Default::default() };
            let home_with = |ok: Option<&dyn Fn(f64, f64) -> bool>| e.genesis_home(&w, &spec, CosmicYear(4.0e9 + 50.0), ok).unwrap();
            let (map, free, _) = home_with(None);
            let Some(gone) = free.people.iter().map(|k| k.settlement_id).find(|s| *s != free.city_id) else { continue };
            let at = |id: SiteId| map.settlements.iter().find(|s| s.settlement_id == id).map(|s| (s.lat, s.lon)).unwrap();
            assert_eq!(home_with(Some(&|_: f64, _: f64| true)).1, free, "seed {seed}: a test that refuses nothing changes nothing");

            let hot = at(gone);
            let (_, spared, _) = home_with(Some(&|lat: f64, lon: f64| (lat, lon) != hot));
            assert_eq!((spared.city_id, household(&spared)), (free.city_id, household(&free)), "seed {seed}");
            for (was, now) in free.people.iter().zip(&spared.people) {
                if was.settlement_id == gone {
                    assert_eq!(now.person_id, was.person_id, "seed {seed}");
                    assert_ne!(at(now.settlement_id), hot, "seed {seed}: {} lives in a refused settlement", now.relation.as_str());
                    moved += usize::from(now.settlement_id != free.city_id);
                } else {
                    assert_eq!(now, was, "seed {seed}");
                }
            }

            let centre = at(free.city_id);
            let (_, alone, _) = home_with(Some(&|lat: f64, lon: f64| (lat, lon) == centre));
            assert_eq!(alone.city_id, free.city_id, "seed {seed}");
            assert!(alone.people.iter().all(|k| k.settlement_id == free.city_id), "seed {seed}: only the home passes: {:?}", alone.people);
            if moved > 0 {
                return;
            }
        }
        panic!("no home of the 24 has a relative who moves to another neighbour settlement");
    }

    /// requests we-society 9 and 12: the polity facade and the coexistence query of the port answer
    /// what the engine's own polity world and coexistence answer.
    #[test]
    fn the_port_polity_facade_and_coexistence_follow_the_engine() {
        let h = handle();
        let c = conditions(&h);
        let b = Biosphere { genesis: true, ..biosphere(&c, false) };
        let tech = TechConfig::default();
        let e = engine(TechConfig::default());
        let spec = GenesisSpec::default();
        let w = port(&h, &c, &b, &tech);
        let (map, home, _) = e.genesis_home(&w, &spec, CosmicYear(Y), None).unwrap();
        let mut q = e.genesis_polity(&w, &spec, CosmicYear(Y)).unwrap();
        let mut own = e.try_genesis_polity(&h, &c, &b, &spec, CosmicYear(Y)).unwrap();
        let home_cell = map.settlements.iter().find(|s| s.settlement_id == home.city_id).unwrap().cell;
        let state = q.state_of(home_cell).expect("the home is in a state");
        assert_eq!(Some(state), own.state_of(home_cell.0));
        let card = q.state_card(state).unwrap();
        assert_eq!(card, PolityCard::from(&own.state_card(state).unwrap()));
        assert!(card.alive && card.army > 0.0 && card.population > 0);
        assert!(q.advance(-1.0).is_err(), "time only runs forward");
        q.advance(30.0).unwrap();
        own.advance(30.0).unwrap();
        assert_eq!(q.year(), own.year());
        assert_eq!(q.states(true), own.states(true));
        let t0 = Y.floor();
        let events = q.events_for(PolityPlace::World, t0, t0 + 30.0).unwrap();
        assert_eq!(events, own.events_for(PolityPlace::World, t0, t0 + 30.0).unwrap());
        assert!(!events.is_empty(), "thirty years of a world have events");
        // A known place answers; an unknown one is an error, not a quiet place.
        assert_eq!(q.events_for(PolityPlace::State(state), t0, t0 + 30.0).unwrap(), own.events_for(PolityPlace::State(state), t0, t0 + 30.0).unwrap());
        for (place, fault) in [
            (PolityPlace::Settlement(u32::MAX), SocietyFault::UnknownSettlement),
            (PolityPlace::Province(u32::MAX), SocietyFault::Polity("unknown province 4294967295".into())),
            (PolityPlace::State(u32::MAX), SocietyFault::Polity("unknown state 4294967295".into())),
        ] {
            assert_eq!(q.events_for(place, t0, t0 + 30.0), Err(fault), "{place:?}");
        }
        let y = own.year() - 1;
        assert!(q.ledger(state, y).is_some() || !own.state_card(state).unwrap().alive);
        assert_eq!(q.ledger(state, y), own.ledger(state, y));
        assert!(q.state_card(u32::MAX).is_err());
        // The guards of a map settlement are those of its own card (s04 B.5), and those of a state are their
        // sum; a place with too few townspeople has none.
        let mut sums: BTreeMap<u32, u64> = BTreeMap::new();
        for (i, s) in map.settlements.iter().enumerate() {
            let v = own.settlement(i as u32).unwrap();
            let guard = q.settlement_guard(s.settlement_id).unwrap();
            assert_eq!((v.cell, guard), (s.cell.0, v.card.guard), "{:?}", s.settlement_id);
            assert!(v.urban >= 125 || guard == 0, "{} townspeople keep {guard} guards", v.urban);
            if let Some(o) = v.state {
                *sums.entry(o).or_default() += guard;
            }
        }
        for (o, sum) in &sums {
            assert_eq!(q.state_card(*o).unwrap().guard, *sum, "state {o}");
        }
        assert!(sums.values().any(|sum| *sum > 0));
        assert_eq!(q.settlement_guard(SiteId { cell: CellId(u32::MAX), nth: 0 }), Err(SocietyFault::UnknownSettlement));
        // Coexistence (s04 8.9) through the port.
        let two = biosphere(&c, true);
        let bronze = TechConfig::Fixed(TechTier::Bronze);
        let co = e.coexistence(&port(&h, &c, &two, &bronze), CosmicYear(Y), &[]).unwrap();
        assert_eq!(co, engine(bronze.clone()).try_coexistence(&h, &c, &two, CosmicYear(Y), &[]).unwrap());
        assert_eq!(co.species.len(), 2);
        assert_eq!(e.coexistence(&port(&h, &c, &b, &bronze), CosmicYear(Y), &[]).unwrap_err(), SocietyFault::GenesisBiosphere);
    }

    /// The numbers of the polity port are those of the genesis map of the same world (DECISIONS.md 52): a
    /// settlement number is the index in its settlements, a province number its `ProvinceId`.
    #[test]
    fn the_place_numbers_of_the_polity_port_are_those_of_the_genesis_map() {
        let h = handle();
        let c = conditions(&h);
        let b = Biosphere { genesis: true, ..biosphere(&c, false) };
        let tech = TechConfig::default();
        let e = engine(TechConfig::default());
        let spec = GenesisSpec::default();
        let w = port(&h, &c, &b, &tech);
        let (map, _, _) = e.genesis_home(&w, &spec, CosmicYear(Y), None).unwrap();
        let q = e.genesis_polity(&w, &spec, CosmicYear(Y)).unwrap();
        let own = e.try_genesis_polity(&h, &c, &b, &spec, CosmicYear(Y)).unwrap();
        for (i, s) in map.settlements.iter().enumerate() {
            let v = own.settlement(i as u32).unwrap();
            assert_eq!((v.cell, v.province), (s.cell.0, s.province_id.0), "settlement {i}");
        }
        let states = q.states(true);
        assert!(!states.is_empty());
        for id in states {
            let card = q.state_card(id).unwrap();
            let capital = map.settlements.get(card.capital as usize).unwrap_or_else(|| panic!("state {id}: no settlement {}", card.capital));
            assert!(card.provinces.contains(&capital.province_id.0), "state {id}: the capital lies in {:?}, not in {:?}", capital.province_id, card.provinces);
            for p in &card.provinces {
                assert!(map.provinces.iter().any(|x| x.province_id.0 == *p), "state {id}: province {p} is not on the map");
            }
        }
        // The ranges end where the map ends.
        let (t0, t1) = (Y.floor(), Y.floor() + 1.0);
        let (last_s, last_p) = (map.settlements.len() as u32 - 1, map.provinces.iter().map(|p| p.province_id.0).max().unwrap());
        assert!(q.events_for(PolityPlace::Settlement(last_s), t0, t1).is_ok());
        assert_eq!(q.events_for(PolityPlace::Settlement(last_s + 1), t0, t1), Err(SocietyFault::UnknownSettlement));
        assert!(q.events_for(PolityPlace::Province(last_p), t0, t1).is_ok());
        assert!(q.events_for(PolityPlace::Province(last_p + 1), t0, t1).is_err());
    }

    /// requests we-society 3: columns the planet gets wrong are refused through the port, not patched up,
    /// and the refusal is not remembered for the planet.
    #[test]
    fn the_port_refuses_a_planet_with_broken_columns() {
        use we_contracts::world::{CellInfo, PlanetCard, PlanetColumns, RefineLevel, RefinedPatch, SurfaceSample};
        /// The test planet with the given columns.
        struct WithColumns<'a>(&'a SurfaceHandle, PlanetColumns);
        impl PlanetHandle for WithColumns<'_> {
            fn card(&self) -> PlanetCard {
                PlanetHandle::card(self.0)
            }
            fn cell(&self, i: CellId) -> Option<CellInfo> {
                PlanetHandle::cell(self.0, i)
            }
            fn nearest(&self, lat: f64, lon: f64) -> CellId {
                PlanetHandle::nearest(self.0, lat, lon)
            }
            fn sample(&self, lat: f64, lon: f64) -> SurfaceSample {
                PlanetHandle::sample(self.0, lat, lon)
            }
            fn refine(&self, lat: f64, lon: f64, level: RefineLevel, n: u32) -> RefinedPatch {
                PlanetHandle::refine(self.0, lat, lon, level, n)
            }
            fn columns(&self) -> PlanetColumns {
                self.1.clone()
            }
            fn fingerprint(&self) -> we_core::canon::Hash128 {
                PlanetHandle::fingerprint(self.0)
            }
        }
        let h = handle();
        let c = conditions(&h);
        let b = biosphere(&c, false);
        let tech = TechConfig::default();
        let spec = GenesisSpec::default();
        let e = engine(TechConfig::default());
        let whole = WithColumns(&h, PlanetHandle::columns(&h));
        let mut short = WithColumns(&h, PlanetHandle::columns(&h));
        short.1.iron.pop();
        let w = SocietyWorld { planet: &short, conditions: &c, biosphere: &b, tech: &tech };
        let faults = [
            e.political_map(&w, CosmicYear(Y), &[]).err(),
            e.genesis_home(&w, &spec, CosmicYear(Y), None).err(),
            e.genesis_map(&w, &spec, CosmicYear(Y), CosmicYear(Y)).err(),
            e.genesis_tech(&w, &spec, CosmicYear(Y), Y as i64 + 100).err(),
            e.polity(&w, CosmicYear(Y), &[]).err(),
            e.genesis_polity(&w, &spec, CosmicYear(Y)).err(),
            e.coexistence(&w, CosmicYear(Y), &[]).err(),
        ];
        for (i, f) in faults.iter().enumerate() {
            assert!(matches!(f, Some(SocietyFault::Planet(why)) if why.contains("one entry per cell in every column")), "query {i}: {f:?}");
        }
        assert_eq!(e.genesis_tech(&SocietyWorld { planet: &whole, ..w }, &spec, CosmicYear(Y), Y as i64 + 100), Ok((spec.tech, vec![])));
    }

    /// F.5: a key of the household pack that is no contract key is a fault of the pack for the head, the
    /// relatives and the belongings alike. (The engine always draws from the built-in pack, whose keys are
    /// valid, so the rule itself is tested.)
    #[test]
    fn a_bad_key_of_the_household_pack_is_refused() {
        use crate::household::PackError;
        assert_eq!(pack_key::<PropKey>("salt_boiler"), Ok(prop("salt_boiler")));
        for bad in ["Smith", "salt boiler", ""] {
            let fault = PackError::BadKey { pack: "builtin".into(), key: bad.into() };
            assert_eq!(pack_key::<PropKey>(bad), Err(fault.clone()));
            assert_eq!(pack_key::<GoodId>(bad), Err(fault.clone()));
            assert_eq!(SocietyFault::from(SocietyError::from(fault.clone())), SocietyFault::Household(fault.to_string()));
        }
    }

    /// truth:T3: the working known people of a genesis home (relatives, friend, neighbour, landlord) carry
    /// the job drawn for them from the rows open where they live (the reasons of the lore, the rank of the
    /// urban population, the town flag), and the colleague and the boss a job of the head's workplace;
    /// children and grandparents carry none.
    #[test]
    fn known_people_of_a_home_have_occupations() {
        use crate::household::{coworker_job, known_person_works, person_job, works_with_head, HouseholdPack};
        let h = handle();
        let base = conditions(&h);
        let e = engine(TechConfig::default());
        let tiers = [TechTier::Neolithic, TechTier::Medieval, TechTier::Modern].map(|tier| (11, Y, tier));
        // More homes, soon after the minds arrive (the shortest history), until each wrong argument below
        // would have been noticed.
        let more = (1..=24).map(|seed| (seed, 4.0e9 + 50.0, TechTier::Medieval));
        let mut noticed = [0usize; 5];
        for (n, (seed, year, tier)) in tiers.into_iter().chain(more).enumerate() {
            if n >= tiers.len() && noticed.iter().all(|k| *k > 0) {
                break;
            }
            let c = PlanetConditions { planet: PlanetRef { seed: WorldSeed(seed), ..base.planet.clone() }, ..base.clone() };
            let b = biosphere(&c, false);
            let spec = GenesisSpec { tech: tier, ..Default::default() };
            let (map, home, lore) = e.try_genesis_home(&h, &c, &b, &spec, CosmicYear(year)).unwrap();
            let place = |id: SiteId| {
                let at = map.settlements.iter().find(|s| s.settlement_id == id).unwrap();
                (at, tier_of(at.urban).rank(), lore.site_reasons[&id].as_slice())
            };
            let (_, home_rank, home_reasons) = place(home.city_id);
            let job = |k: &KnownPerson, rank: usize, town: bool, reasons: &[Reason]| person_job(polity_seed(&c, &b), k.person_id, tier.index() as u8, rank, town, reasons).unwrap();
            for r in ["friend", "neighbour", "colleague", "boss"] {
                assert!(home.people.iter().any(|k| k.relation.as_str() == r), "every home knows a {r}");
            }
            for k in &home.people {
                let relation = k.relation.as_str();
                assert_eq!(k.occupation.is_some(), known_person_works(relation), "{tier:?} {relation}: {:?}", k.occupation);
                assert!(k.occupation.is_some() || !matches!(relation, "friend" | "neighbour" | "landlord" | "colleague" | "boss"), "{tier:?} {relation} has no job");
                let Some(o) = &k.occupation else { continue };
                let (at, rank, reasons) = place(k.settlement_id);
                // At home the household's own flag, which the kind of the home place tells; elsewhere the
                // larger part of the people.
                let town = if k.settlement_id == home.city_id { !matches!(home.city_kind.as_str(), "suburb" | "countryside") } else { at.urban > at.rural };
                let open: Vec<(&str, &str)> = HouseholdPack::builtin().job_rows(tier.index() as u8, rank, town, reasons).into_iter().map(|(j, _)| (j.occupation.as_str(), j.workplace.as_str())).collect();
                assert!(open.iter().any(|(j, _)| *j == o.as_str()), "{tier:?} {relation}: {o:?} is not a job open in {} ({open:?})", at.name);
                if works_with_head(relation) {
                    let work = home.workplace.as_str();
                    assert_eq!(k.settlement_id, home.city_id, "{tier:?} {relation} works with the head");
                    assert!(open.contains(&(o.as_str(), work)), "{tier:?} {relation}: {o:?} is not a job at the {work} of the head ({open:?})");
                    let want = coworker_job(polity_seed(&c, &b), k.person_id, tier.index() as u8, rank, town, reasons, work).unwrap();
                    assert_eq!(o.as_str(), want, "seed {seed} {tier:?} {relation}");
                    noticed[4] += usize::from(job(k, rank, town, reasons).as_str() != o.as_str());
                    continue;
                }
                assert_eq!(o.as_str(), job(k, rank, town, reasons), "seed {seed} {tier:?} {relation} in {}", at.name);
                let wrong = [job(k, 0, town, reasons), job(k, rank, town, &[]), job(k, rank, !town, reasons), job(k, home_rank, town, home_reasons)];
                for (seen, w) in noticed.iter_mut().zip(&wrong) {
                    *seen += usize::from(w.as_str() != o.as_str());
                }
            }
            if n < tiers.len() {
                assert_eq!(e.try_genesis_home(&h, &c, &b, &spec, CosmicYear(year)).unwrap().1, home, "deterministic");
            }
        }
        assert!(noticed.iter().all(|k| *k > 0), "people whose job tells a wrong rank, reasons, town flag, place, a job apart from the head's workplace: {noticed:?}");
    }
}
