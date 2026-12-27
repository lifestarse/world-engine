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
use we_contracts::polity::{
    Coexistence, CountryCount, GenesisCounts, LedgerRow, PEvent, PolityCard, PolityPlace,
    PolityQuery, SocietyFault, SocietyWorld,
};
use we_contracts::ports::{PlanetHandle, Society};
use we_contracts::scales::{Habitat, TravelMode};
use we_contracts::world::{
    Biosphere, CosmicYear, Country, HomeSetup, KnownPerson, NoLandRoute, PlaceQuery,
    PlanetConditions, PoliticalMap, Province, RelationKey, ScenePoint, Settlement, SpeciesCount,
    TierKey, Trip,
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
        let total = self.scripted_total.unwrap_or_else(|| {
            math::round_half_even(math::sum_neumaier(raw.iter().copied())).max(0.0) as u64
        });
        if !raw.iter().any(|x| *x > 0.0) {
            raw = geo
                .sites
                .iter()
                .map(|x| math::round_half_even(x.ks))
                .collect();
        }
        let people = largest_remainder(total, &to_weights(&raw));
        let provinces: Vec<u64> = geo
            .provs
            .iter()
            .map(|p| p.sites.iter().map(|i| people[*i as usize]).sum::<u64>())
            .collect();
        let states: Vec<(u32, u64)> = if total > 0 {
            hist.alive()
                .map(|sid| {
                    (
                        sid,
                        hist.states[sid as usize]
                            .mem
                            .iter()
                            .map(|p| provinces[*p as usize])
                            .sum::<u64>(),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        Count {
            total,
            people,
            provinces,
            states,
        }
    }

    fn site_id(&self, i: usize) -> SiteId {
        SiteId {
            cell: CellId(self.geo.sites[i].cell),
            nth: self.geo.sites[i].slot,
        }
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
            countries: n
                .states
                .iter()
                .map(|&(sid, population)| CountryCount {
                    country_id: PolityId(sid),
                    capital: self.capital(sid).cell,
                    population,
                })
                .collect(),
            owners: self
                .geo
                .sites
                .iter()
                .enumerate()
                .filter_map(|(i, st)| {
                    Some((self.site_id(i), self.owner(n.total, st.prov as usize)?))
                })
                .collect(),
            people: n
                .people
                .iter()
                .enumerate()
                .filter(|(_, n)| **n > 0)
                .map(|(i, n)| (self.site_id(i), *n))
                .collect(),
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
    s.parse()
        .or_else(|_| fallback.parse())
        .unwrap_or_else(|_| unreachable!("static fallback key"))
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
    K::try_from(key.to_string()).map_err(|_| crate::household::PackError::BadKey {
        pack: crate::household::HouseholdPack::builtin().name.clone(),
        key: key.to_string(),
    })
}

/// polity_seed: 48 bits of (seed, planet, path, epoch).
pub fn polity_seed(c: &PlanetConditions, b: &Biosphere) -> u64 {
    let p = c.planet.path;
    rngx::key(
        c.planet.seed.0,
        DOM_SEED,
        (
            (c.planet.planet_id.0, p[0], p[1]),
            (p[2], p[3], p[4]),
            b.epoch,
        ),
    ) >> 16
}

/// offset(lat, lon, km, turn, R) of F.3.
pub fn offset(lat: f64, lon: f64, km: f64, turn: f64, radius_km: f64) -> (f64, f64) {
    let a = turn * 2.0 * std::f64::consts::PI;
    let dlat = math::to_deg(km * math::cos(a) / radius_km);
    let dlon =
        math::to_deg(km * math::sin(a) / (radius_km * math::cos(math::to_rad(lat)).max(0.05)));
    (
        (lat + dlat).clamp(-89.9, 89.9),
        (lon + dlon + 180.0).rem_euclid(360.0) - 180.0,
    )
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
        SocietyEngine {
            tech,
            names,
            surfaces: Mutex::default(),
            civs: Mutex::default(),
            geos: Mutex::default(),
            hists: Mutex::default(),
            home_people: Mutex::default(),
            targets: None,
            skies: Mutex::default(),
        }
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
    fn surface(
        &self,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
    ) -> Result<Arc<Surface>, SocietyError> {
        let fp = h.fingerprint().hex();
        if let Some(s) = lock(&self.surfaces).get(&fp) {
            return Ok(s.clone());
        }
        let s = Arc::new(Surface::from_handle(h, c).map_err(SocietyError::Planet)?);
        lock(&self.surfaces).insert(fp, s.clone());
        Ok(s)
    }

    fn world(
        &self,
        tech: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        mut mode: CivMode,
    ) -> Result<World, SocietyError> {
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
        let civ = lock(&self.civs)
            .entry(ck)
            .or_insert_with(|| Arc::new(Civ::new(mode, cw)))
            .clone();
        Ok(World {
            surface,
            seed: polity_seed(c, b),
            species: civ.world.species.clone(),
            shares: civ.world.shares.clone(),
            civ,
            planet: c.planet.clone(),
        })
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
            g.extend(
                crate::civ::chronicle::Gift::parse_all(&extra)
                    .map_err(|e| SocietyError::Gift(e.to_string()))?,
            );
            g.sort_by(|a, b| a.year.total_cmp(&b.year).then(a.node.cmp(&b.node)));
        }
        Ok(m)
    }

    fn geo(&self, w: &World, sp: &Species, tier: TechTier) -> (String, Arc<PolityGeo>) {
        let k = format!(
            "{}|{}|{}|{:?}",
            w.surface.fingerprint.hex(),
            w.seed,
            sp.cache_key(),
            tier
        );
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
        order
            .iter()
            .copied()
            .find(|i| {
                self.geo(w, &w.species[*i], w.civ.tech_tier(w.species[*i].id, year))
                    .1
                    .has_sites()
            })
            .or(order.first().copied())
            .unwrap_or(0)
    }

    fn hist_input(
        &self,
        w: &World,
        geo: &PolityGeo,
        lead: SpeciesId,
        start: Year,
        to: Year,
    ) -> HistInput {
        let t = tech(geo.tier);
        let adj = (0..geo.provs.len())
            .map(|p| {
                geo.padj[p]
                    .iter()
                    .map(|(q, d)| (*q, *d, geo.near_km(&w.surface, p, *q as usize)))
                    .collect()
            })
            .collect();
        let fill = match w.civ.civ_fill(to as f64) {
            None => Fill::Emergent,
            Some(_) => Fill::Scripted {
                series: (start..=to)
                    .map(|y| w.civ.civ_fill(y as f64).unwrap_or(0.0).max(1e-9))
                    .collect(),
            },
        };
        let mut shocks = Vec::new();
        if let (CivMode::Chronicle { .. }, Some(mf)) = (&w.civ.mode, w.civ.world.minds_from) {
            // Every epoch whose chronicle can hold a shock applied in (start, to]: the jitter moves shocks
            // up to SHOCK_JITTER_YEARS earlier, so events up to to + jitter are read (the next epoch's
            // chronicle too when that crosses an epoch boundary).
            let reach = to as f64 + SHOCK_JITTER_YEARS;
            let epochs: BTreeSet<u32> = [start as f64, to as f64, reach]
                .into_iter()
                .filter_map(|y| w.civ.epoch_of(y))
                .map(|x| x.0)
                .collect();
            for e in epochs {
                let e0 = mf + f64::from(e) * BIO_EPOCH;
                for (j, ev) in w
                    .civ
                    .chronicle(e)
                    .iter()
                    .flat_map(|c| c.events.iter())
                    .enumerate()
                {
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
            share: geo
                .sites
                .iter()
                .map(|s| {
                    let k = geo.provs[s.prov as usize].k;
                    if k > 0.0 {
                        s.ks / k
                    } else {
                        1.0 / geo.provs[s.prov as usize].sites.len().max(1) as f64
                    }
                })
                .collect(),
            kmd: t.kmd,
            reach_km: std::array::from_fn(|i| TECHS[i].reach_km),
            yields: std::array::from_fn(|i| TECHS[i].yield_),
            armies: std::array::from_fn(|i| TECHS[i].army),
            seed: w.seed,
            start,
            tech0: w.civ.tech_tier(lead, start).index(),
            changes: w
                .civ
                .tech_changes(lead, start, to)
                .into_iter()
                .map(|(y, t)| (y, t.index()))
                .collect(),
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
        HistoryOrigin {
            start: base + n * HORIZON_YEARS,
            segment: seg.0,
            cause: if n > 0 { RestartCause::Horizon } else { seg.1 },
        }
    }

    /// The history at 'year', started at 'anchor'. Snapshots are reused when they lie in the past.
    fn history(
        &self,
        w: &World,
        gk: &str,
        geo: &PolityGeo,
        lead: SpeciesId,
        anchor: Year,
        year: Year,
    ) -> Hist {
        let k = format!("{gk}|{anchor}|{:?}", w.civ.mode);
        let input = self.hist_input(w, geo, lead, anchor, year.max(anchor));
        // A cached run is reusable when every input entry it has already lived through is the same; a
        // run ahead of 'year' rewinds to a kept snapshot (A.3.4 step 10, s04 8.8).
        let same_past = |h: &Hist| {
            let past = |v: &[(Year, usize)]| {
                v.iter()
                    .filter(|x| x.0 <= h.year)
                    .copied()
                    .collect::<Vec<_>>()
            };
            let past_s = |v: &[(Year, ShockKind)]| {
                v.iter()
                    .filter(|x| x.0 <= h.year)
                    .copied()
                    .collect::<Vec<_>>()
            };
            past(&h.input.changes) == past(&input.changes)
                && past_s(&h.input.shocks) == past_s(&input.shocks)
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
    fn person_name(
        &self,
        seed: u64,
        lang: u32,
        id: PersonId,
        sex: we_contracts::scales::Sex,
    ) -> String {
        let req = NameRequest::person(
            LanguageId::base(WorldSeed(seed), lang),
            NameKey::person(id),
            crate::names_sex(sex),
        );
        match self.names.make(&req) {
            Ok(r) => r.display().to_string(),
            Err(_) => self.name(seed, lang, NameKind::Person, NameKey::person(id), || {
                format!("N{}", id.0)
            }),
        }
    }

    fn name(
        &self,
        seed: u64,
        lang: u32,
        kind: NameKind,
        key: NameKey,
        fallback: impl FnOnce() -> String,
    ) -> String {
        match self.names.make(&NameRequest::new(
            LanguageId::base(WorldSeed(seed), lang),
            kind,
            key,
        )) {
            Ok(r) => r.display().to_string(),
            Err(_) => fallback(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;

mod assemble;

mod genesis_home_in;
pub use genesis_home_in::*;
