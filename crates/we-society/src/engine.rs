//! The society service (s04b part F): map assembly, place lookup, trips and the genesis home behind
//! the 'Society' port. Pure functions plus memoisation; caches never change results.
//!
//! The political state comes from the continuous history ('hist'). s04 7.2 / 8.1: one run per world
//! segment, stepped forward and reused through snapshots; it restarts only where its inputs force it
//! (minds arrive, a new chronicle epoch, a new lead tech tier and so a new province grid) or, \[NEW\], at
//! the HORIZON_YEARS cost cap, and every restart is reported (MapLore.origin). A map depends only on
//! (world, year) and never on the order of queries.

use crate::alloc::{largest_remainder, split_species, to_weights, SCALE};
use crate::civ::ages::Ages;
use crate::civ::chronicle::{Chronicle, CivEventKind, SpaceTarget, BIO_EPOCH};
use crate::civ::crafts::Lore;
use crate::civ::space::{SpaceBranch, TargetProvider};
use crate::civ::tree::{KnowMask, Node};
use crate::civ::{civ_people, Civ, CivMode, CivWorld};
use crate::geo::{settles, ClimateTest, FoodTest, Land, Outside, PolityGeo, Reason};
use crate::hist::{Hist, HistInput, ShockKind, Year, WINDOW};
use crate::household::KinFacts;
use crate::people;
use crate::power::{holds_in, rules, Realm};
use crate::rngx;
use crate::surface::{arc, xyz_of, Surface};
use crate::tales::{languages, told, Sky, Tellers, FORGOTTEN_Y};
use crate::tech::{tech, tier_of, Species, TECHS};
use crate::{stream, DOM_HOME, DOM_PLACE, DOM_SEED};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use we_contracts::genesis::{GenesisSpec, GiftKey, TechConfig, TechTier};
use we_contracts::keys::{CurrencyKey, GoodId, PolityId, PropKey, ProvinceId, SpeciesId};
use we_contracts::polity::{
    Coexistence, ColonyLore, ContactLore, CountryCount, FireLimit, GenesisCounts, HomeTest,
    LedgerRow, PEvent, PeopleFactor, PolityCard, PolityPlace, PolityQuery, PolityYearInput,
    ProvinceSpot, SettlementFacts, SitePeople, SocietyFault, SocietyWorld, SpaceLore, Tellings,
    Tongues,
};
use we_contracts::ports::{PlanetHandle, Society};
use we_contracts::scales::{Habitat, Sex, TravelMode};
use we_contracts::world::{
    Biosphere, CosmicYear, Country, HeadFacts, HomeSetup, KinHouse, KinMember, KnownPerson,
    NoLandRoute, PlaceQuery, PlanetConditions, PoliticalMap, Province, RelationKey, ScenePoint,
    Settlement, SpeciesCount, SpeciesProfile, TierKey, Trip,
};
use we_core::canon::{Fingerprint, Hash128};
use we_core::id::{CellId, PersonId, PlanetId, SiteId, WorldSeed};
use we_core::math;
use we_core::units::Money;
use we_names::{LanguageId, LanguageTree, NameKey, NameKind, NameRequest, NameService};

pub const CITY_PEOPLE_PER_KM2: f64 = 3000.0;
/// A rural spot gathers people from this area.
pub const RURAL_REACH_KM2: f64 = 25.0;
/// A rural spot never becomes a town.
pub const RURAL_MAX_PEOPLE: u64 = 1999;
pub const RAIL_KMH: f64 = 120.0;
pub const RAIL_DETOUR: f64 = 1.25;
pub const WALK_KMH: f64 = 4.2;
/// 8 h marching per 24 h (FM 21-18): human endurance, not the day of the planet.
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
    /// No year mends this: the species has no fire.
    #[error("species {species} stays {have:?} in every year, {want:?} was asked for: {why}")]
    TechByFire {
        species: SpeciesId,
        want: TechTier,
        have: TechTier,
        why: FireLimit,
    },
    #[error("roll must lie in [0, 1)")]
    BadRoll,
    /// No settlement of the species stands on land (persons live on land).
    #[error("species {species} has no settlement on land (it lives in water: {water})")]
    NoLandHome { species: SpeciesId, water: bool },
    /// There are land settlements, but none of the tried ones has a dry spot.
    #[error("no home could be placed on this map")]
    NoHome,
    /// The caller cannot make a head of this species.
    #[error("head: {0}")]
    Head(String),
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
            SocietyError::TechByFire {
                species,
                want,
                have,
                why,
            } => SocietyFault::TechByFire {
                species,
                want,
                have,
                why,
            },
            SocietyError::NoLandHome { species, water } => {
                SocietyFault::NoLandHome { species, water }
            }
            SocietyError::NoHome => SocietyFault::NoHome,
            SocietyError::Head(e) => SocietyFault::Head(e),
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

/// Reference: Earth 2026 people and land area (s04b F.4 step 2), used only as their ratio, 55.0 people per
/// km2, on the land of the planet.
pub const MODERN_PEOPLE: f64 = 8.2e9;
pub const MODERN_LAND_KM2: f64 = 1.49e8;

/// What a map of one year is read from: the lead species, its grid and its history at that year.
struct Reading {
    lead: usize,
    geo: Arc<PolityGeo>,
    hist: Hist,
    /// A total that is not the history's own: nobody before and after the minds, and the count of an age of machines.
    scripted_total: Option<u64>,
    origin: HistoryOrigin,
    /// What the space branch holds in that year.
    space: SpaceLore,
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
    /// Townspeople per site.
    urban: Vec<u64>,
    /// The state of every main settlement of a capital province.
    capital_of: BTreeMap<u32, u32>,
    /// Per site: people by species of the world.
    species: Vec<Vec<u64>>,
}

impl Reading {
    fn count(&self, w: &World) -> Count {
        let (lead, geo, hist) = (self.lead, &self.geo, &self.hist);
        let t = tech(geo.tier);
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
        // Capitals.
        let mut capital_of: BTreeMap<u32, u32> = BTreeMap::new();
        for sid in hist.alive() {
            capital_of.insert(geo.provs[hist.states[sid as usize].cap as usize].main, sid);
        }
        let urban: Vec<u64> = geo
            .sites
            .iter()
            .enumerate()
            .map(|(i, st)| {
                let seat = capital_of.get(&(i as u32)).map(|sid| {
                    // B.3: the capital bonus ramps in over CAP_RAMP years from cap_since.
                    let s = &hist.states[*sid as usize];
                    let grown = (hist.year - s.cap_since) as f64 / crate::hist::CAP_RAMP as f64;
                    let way = geo.ways_from(st.prov, 0.5 * rules().season_d);
                    let bread = hist.bread_of_seat(*sid, people[i] as f64, |p| way[p as usize]);
                    (grown, bread)
                });
                geo.townspeople(i, people[i], seat, t.max_city)
            })
            .collect();
        // Species.
        let affinity: Vec<Vec<u128>> = (geo.guests.iter())
            .map(|guests| {
                (w.species.iter().enumerate())
                    .map(|(j, sp)| {
                        if j == lead || guests.contains(&sp.id) {
                            SCALE
                        } else {
                            0
                        }
                    })
                    .collect()
            })
            .collect();
        let targets = largest_remainder(total, &to_weights(&w.shares));
        let rows = split_species(&people, &targets, &affinity, lead);
        Count {
            total,
            people,
            provinces,
            states,
            urban,
            capital_of,
            species: rows,
        }
    }

    /// \[NEW\] What a head of a settlement of so many gets of its need in a usual year, by the count that says how many live there.
    /// None in an age of machines.
    fn fed(&self, i: usize, people: u64) -> Option<f64> {
        let st = &self.geo.sites[i];
        let pr = self.hist.prov.get(st.prov as usize)?;
        let land = &self.geo.provs[st.prov as usize];
        let then = land.keeps[self.geo.tier.index()];
        if !holds_in(pr.tk) || !(then > 0.0) {
            return None;
        }
        let keeps = st.ks * land.keeps[pr.tk] / then * pr.hold.order();
        Some(people::fed_on(people as f64, keeps, land.most[pr.tk], 1.0))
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

    fn genesis_counts(&self, w: &World) -> GenesisCounts {
        let n = self.count(w);
        let some = |x: &[u64]| -> BTreeMap<SiteId, u64> {
            x.iter()
                .enumerate()
                .filter(|(_, n)| **n > 0)
                .map(|(i, n)| (self.site_id(i), *n))
                .collect()
        };
        let species = n
            .species
            .iter()
            .enumerate()
            .filter(|(i, _)| n.people[*i] > 0);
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
            people: some(&n.people),
            tech: self.geo.tier,
            urban: some(&n.urban),
            species: species
                .map(|(i, row)| {
                    (
                        self.site_id(i),
                        w.species
                            .iter()
                            .zip(row)
                            .filter(|(_, n)| **n > 0)
                            .map(|(sp, n)| SpeciesCount {
                                species_id: sp.id,
                                people: *n,
                            })
                            .collect(),
                    )
                })
                .collect(),
            reasons: self
                .geo
                .sites
                .iter()
                .enumerate()
                .map(|(i, st)| (self.site_id(i), st.reasons.clone()))
                .collect(),
            space: self.space.clone(),
            told: self.lore(),
        }
    }

    /// What the people of the grid speak and tell.
    fn lore(&self) -> Tellings {
        (self.geo.told.as_ref()).map_or_else(Tellings::default, |t| t.lore.clone())
    }
}

struct World {
    surface: Arc<Surface>,
    civ: Arc<Civ>,
    seed: u64,
    species: Vec<Species>,
    shares: Vec<f64>,
    planet: we_contracts::world::PlanetRef,
    sky: Sky,
}

/// \[NEW\] The languages of one map as its names need them.
struct Speech {
    seed: WorldSeed,
    tree: LanguageTree,
    /// Per language of the map: from which it has loan words, and how many of a thousand.
    lent: Vec<Option<(LanguageId, u16)>>,
}

impl Speech {
    fn of(seed: u64, tongues: &Tongues) -> Speech {
        let seed = WorldSeed(seed);
        let tree = languages(seed, tongues);
        let of = |(l, part): (u32, f64)| (tree.numbered(seed, l), (part * 1000.0) as u16);
        let lent = tongues.0.iter().map(|t| t.lent.map(of)).collect();
        Speech { seed, tree, lent }
    }
    fn id(&self, lang: u32) -> LanguageId {
        self.tree.numbered(self.seed, lang)
    }
}

/// \[NEW\] What the space branch of the chronicle holds in a year; empty without the branch.
fn space_lore(w: &World, year: Year) -> SpaceLore {
    let y = year as f64;
    let CivMode::Chronicle { space: Some(_), .. } = &w.civ.mode else {
        return SpaceLore::default();
    };
    let Some((e, start)) = w.civ.epoch_of(y) else {
        return SpaceLore::default();
    };
    w.civ
        .chronicle(e)
        .map_or_else(SpaceLore::default, |ch| space_at(&ch, start, y))
}

/// The living colonies, the contacts and the empire of a chronicle that starts in the year 'start', in the year 'y'.
fn space_at(ch: &Chronicle, start: f64, y: f64) -> SpaceLore {
    let age = y - start;
    let at = |a: f64| (start + a).floor() as Year;
    let colonies = ch
        .colonies
        .iter()
        .enumerate()
        .filter(|(_, c)| c.start <= age && age < c.end)
        .map(|(i, c)| ColonyLore {
            planet: PlanetId(c.to),
            ly: c.ly,
            since: at(c.start),
            free: c.free.is_some_and(|f| f <= age),
            people: ch.colony_people(i, age).round() as u64,
        })
        .collect();
    // The first meeting of each planet.
    let mut contacts: Vec<ContactLore> = Vec::new();
    for x in ch
        .events
        .iter()
        .filter(|x| x.kind == CivEventKind::Contact && x.age <= age)
    {
        match contacts.iter_mut().find(|c| c.planet == PlanetId(x.arg)) {
            Some(c) => c.since = c.since.min(at(x.age)),
            None => contacts.push(ContactLore {
                planet: PlanetId(x.arg),
                since: at(x.age),
            }),
        }
    }
    let empire = ch
        .events
        .iter()
        .filter(|x| {
            x.age <= age && matches!(x.kind, CivEventKind::Empire | CivEventKind::EmpireFell)
        })
        .max_by(|a, b| a.age.total_cmp(&b.age))
        .is_some_and(|x| x.kind == CivEventKind::Empire);
    SpaceLore {
        colonies,
        contacts,
        empire,
    }
}

/// The society engine. Construct once per world.
pub struct SocietyEngine {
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
    around: Around,
}

/// \[NEW\] What the society does not know of itself about the planet it lives on: its caller tells it (`SocietyEngine::surround`).
#[derive(Clone, Debug, Default)]
pub struct Around {
    /// Where the bodies of a species live through the weather; None = no weather is known.
    pub climate: Option<Arc<dyn ClimateTest>>,
    /// What the land feeds; None = no food is known, and nobody lives there before the machines.
    pub food: Option<Arc<dyn FoodTest>>,
    /// The cold times and the disasters of the planet.
    pub ages: Arc<Ages>,
    /// The print of everything the others are made of: with it the grid of a map is kept between runs (`we_core::kept`). None =
    /// not known, and nothing is kept for a later run.
    pub print: Option<Hash128>,
}

impl Around {
    fn outside(&self) -> Outside<'_> {
        Outside {
            climate: self.climate.as_deref(),
            food: self.food.as_deref(),
            gathers: false,
        }
    }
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

/// \[NEW\] The seed of every language of the world.
pub fn name_seed(c: &PlanetConditions, b: &Biosphere) -> WorldSeed {
    WorldSeed(c.planet.seed.0 ^ polity_seed(c, b))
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

/// Settlements tried as the genesis home (F.4).
pub const HOME_TRIES: usize = 40;

impl SocietyEngine {
    /// `names` is the one generator of the world, shared with `WorldOracles.names`: the snapshot stamps
    /// its hash (s05 8.10), and the stored site and kin names come from this engine. There is no default,
    /// so a caller cannot end up with a second, unstamped generator.
    pub fn new(names: Arc<NameService>) -> SocietyEngine {
        SocietyEngine {
            names,
            surfaces: Mutex::default(),
            civs: Mutex::default(),
            geos: Mutex::default(),
            hists: Mutex::default(),
            home_people: Mutex::default(),
            targets: None,
            skies: Mutex::default(),
            around: Around::default(),
        }
    }

    /// The names generator behind every name this engine gives.
    pub fn names(&self) -> &Arc<NameService> {
        &self.names
    }

    /// Set the space-branch target provider (none by default). With 'ChronicleConfig.space' on, every
    /// query that builds the world fails with 'NoTargetProvider'
    /// without a provider and with 'Targets' when the provider cannot list its targets.
    /// Clears the caches so nothing simulated with old targets is reused.
    ///
    /// The colonies, contacts and empires of the branch: 'MapLore.space' and 'GenesisCounts.space' show them; no
    /// history or tier query reads them yet (requests/we-society.md item 11).
    pub fn with_targets(mut self, provider: Arc<dyn TargetProvider>) -> SocietyEngine {
        self.targets = Some(provider);
        lock(&self.skies).clear();
        lock(&self.civs).clear();
        lock(&self.hists).clear();
        lock(&self.home_people).clear();
        self
    }

    /// \[NEW\] Tell it of the planet around its peoples. It clears what was built without it.
    pub fn surround(&mut self, around: Around) {
        self.around = around;
        lock(&self.civs).clear();
        lock(&self.geos).clear();
        lock(&self.hists).clear();
        lock(&self.home_people).clear();
    }

    /// Whether it was told of the planet that has this print.
    pub fn knows(&self, print: Hash128) -> bool {
        self.around.print == Some(print)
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
            .or_insert_with(|| {
                let land = self.land_of(&surface, &mode, &cw);
                Arc::new(Civ::new(mode, cw, land, self.around.ages.clone()))
            })
            .clone();
        Ok(World {
            surface,
            seed: polity_seed(c, b),
            species: civ.world.species.clone(),
            shares: civ.world.shares.clone(),
            civ,
            planet: c.planet.clone(),
            sky: Sky {
                leans: (c.calendar).map_or(0.0, |k| math::sin(math::to_rad(k.obliquity_deg)).abs()),
                moon: c.calendar.is_some_and(|k| k.months > 1),
            },
        })
    }

    /// \[NEW\] What the land feeds of the people whose history it is. Only a chronicle asks for it.
    fn land_of(&self, s: &Surface, mode: &CivMode, cw: &CivWorld) -> Land {
        let people = cw.makers().map(|i| &cw.species[i]);
        let (Some(sp), CivMode::Chronicle { .. }) = (people, mode) else {
            return Land::default();
        };
        let colder_k = self.around.ages.colder_k();
        let make = || Land::of(s, sp, self.around.outside(), colder_k);
        match self.around.print {
            Some(print) => {
                let key = (print, s.fingerprint, sp.cache_key(), colder_k);
                we_core::kept::kept("feeds", &key, make)
            }
            None => make(),
        }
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

    /// The grid of a species at the level and by the ways of food it has in a year.
    fn geo(&self, w: &World, sp: &Species, year: Year) -> (String, Arc<PolityGeo>) {
        let tier = w.civ.tech_tier(sp.id, year);
        let gathers =
            tier == TechTier::Neolithic && w.civ.known(sp.id, year) & crate::civ::tree::SOWS == 0;
        let k = format!(
            "{}|{}|{}|{:?}|{gathers}|{}",
            w.surface.fingerprint.hex(),
            w.seed,
            sp.cache_key(),
            tier,
            w.species.fingerprint().hex()
        );
        if let Some(g) = lock(&self.geos).get(&k) {
            return (k, g.clone());
        }
        let build = || {
            let out = Outside {
                gathers,
                ..self.around.outside()
            };
            let mut g = PolityGeo::build(&w.surface, w.seed, sp, tier, out);
            g.guests = (g.sites.iter())
                .map(|st| {
                    (w.species.iter())
                        .filter(|x| x.id != sp.id)
                        .filter(|x| settles(&w.surface, x, out.climate, st.cell as usize))
                        .map(|x| x.id)
                        .collect()
                })
                .collect();
            g
        };
        let g = Arc::new(match self.around.print {
            Some(print) => {
                let told = || {
                    self.around
                        .climate
                        .as_ref()
                        .map(|c| c.told())
                        .unwrap_or_default()
                };
                let (g, verdicts) = we_core::kept::kept("land", &(print, &k), || (build(), told()));
                if let Some(c) = &self.around.climate {
                    c.recall(verdicts);
                }
                g
            }
            None => build(),
        });
        lock(&self.geos).insert(k.clone(), g.clone());
        (k, g)
    }

    /// \[NEW\] The grid with the languages and faiths its people have come to by the year `until`, along its roads and through the
    /// ages of its species (`crate::tales`). From the industrial tier on the grid's own stand.
    fn telling(
        &self,
        w: &World,
        (gk, geo): (&str, &Arc<PolityGeo>),
        sp: &Species,
        until: Year,
    ) -> Arc<PolityGeo> {
        if geo.tier >= TechTier::Industrial {
            return geo.clone();
        }
        // The years of one century tell the same.
        let until = until.div_euclid(100) * 100;
        let k = format!("{gk}|told|{until}|{:?}", w.civ.mode);
        if let Some(g) = lock(&self.geos).get(&k) {
            return g.clone();
        }
        let pace = crate::people::pace(sp.maturity_y);
        let begun = until - (FORGOTTEN_Y / pace.max(0.01)).ceil() as Year;
        let since = w
            .civ
            .world
            .minds_from
            .map_or(begun, |m| begun.max(m.ceil() as Year));
        let since = since.min(until);
        let ages: Vec<(f64, TechTier)> = std::iter::once((since, w.civ.tech_tier(sp.id, since)))
            .chain(w.civ.tech_changes(sp.id, since, until))
            .map(|(y, t)| ((until - y) as f64, t))
            .collect();
        let bodies = w.species.iter().zip(&w.civ.world.bodies);
        let words = bodies
            .into_iter()
            .find(|(s, _)| s.id == sp.id)
            .map_or(1.0, |(_, b)| b.mind.words);
        let make = || {
            let tellers = Tellers {
                sky: w.sky,
                words,
                pace,
                ages: &ages,
                seed: w.seed,
                year: until,
            };
            told(&w.surface, geo, &tellers)
        };
        let told = match self.around.print {
            Some(print) => we_core::kept::kept(
                "tales",
                &(print, gk, until, w.sky, words, pace, &ages),
                make,
            ),
            None => make(),
        };
        let g = Arc::new(geo.telling(told));
        lock(&self.geos).insert(k, g.clone());
        g
    }

    /// The lead species: the first of the lead order whose geo at its tier has sites (else the first).
    fn lead(&self, w: &World, year: Year) -> usize {
        let order = w.civ.world.lead_order();
        order
            .iter()
            .copied()
            .find(|i| self.geo(w, &w.species[*i], year).1.has_sites())
            .or(order.first().copied())
            .unwrap_or(0)
    }

    /// \[NEW\] The first of the lead order that lives on land, stands at `tier` in `year` and has sites there; without
    /// one the lead species, whose refusal says why.
    fn lead_at(&self, w: &World, year: Year, tier: TechTier) -> usize {
        w.civ
            .world
            .lead_order()
            .into_iter()
            .find(|i| {
                let s = &w.species[*i];
                s.habitat != Habitat::Water
                    && w.civ.tech_tier(s.id, year) == tier
                    && self.geo(w, s, year).1.has_sites()
            })
            .unwrap_or_else(|| self.lead(w, year))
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
        let faiths = geo.faiths.len() as u32;
        let told = geo.told.as_ref().map(|t| crate::hist::ToldFaith {
            lang: t.lang.clone(),
            faith: t.faith.clone(),
            faiths,
            from: t.year,
            hears: t.hears.clone(),
            parts: t.parts,
        });
        HistInput {
            told,
            keeps: geo.provs.iter().map(|p| p.keeps).collect(),
            most: geo.provs.iter().map(|p| p.most).collect(),
            pace: (w.species.iter().find(|s| s.id == lead))
                .map_or(1.0, |s| crate::people::pace(s.maturity_y)),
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
                && h.input.told == input.told
        };
        let cached = lock(&self.hists).get(&k).cloned().and_then(|mut h| {
            if h.year > year && !h.restore_to(year) {
                return None;
            }
            Some(h).filter(|h| h.year <= year && same_past(h))
        });
        let h = match cached {
            Some(mut h) => {
                h.input.changes = input.changes;
                h.input.shocks = input.shocks;
                h.run_to(year);
                h
            }
            None => we_core::kept::kept("history", &(&input, year), || {
                let mut h = Hist::new(input.clone());
                h.run_to(year);
                h.bare()
            }),
        };
        let mut cache = lock(&self.hists);
        if cache.get(&k).is_none_or(|old| old.year < h.year) {
            if cache.len() >= 8 {
                cache.pop_first();
            }
            cache.insert(k, h.clone());
        }
        h
    }

    /// A sexed person name (s05: `NameRequest::person` with the known person's sex); None as in `name`.
    fn person_name(
        &self,
        speech: &Speech,
        lang: u32,
        id: PersonId,
        sex: we_contracts::scales::Sex,
    ) -> Option<String> {
        self.made(
            &speech.tree,
            &NameRequest::person(speech.id(lang), NameKey::person(id), crate::names_sex(sex)),
        )
    }

    /// A name of the shared generator; None = it makes none. A nameless row of a map or a home has an empty name, and
    /// who takes it into the world reports the gap.
    fn name(&self, speech: &Speech, lang: u32, kind: NameKind, key: NameKey) -> Option<String> {
        let mut req = NameRequest::new(speech.id(lang), kind, key);
        // Places keep the names that those before and beside them gave.
        let lent = speech.lent.get(lang as usize).copied().flatten();
        if let (NameKind::Place, Some((from, permille))) = (kind, lent) {
            req = req.with_contact(from, permille);
        }
        self.made(&speech.tree, &req)
    }

    fn made(&self, tree: &LanguageTree, req: &NameRequest) -> Option<String> {
        let rec = self.names.make_in(tree, req).ok()?;
        Some(rec.display().to_string())
    }
}

#[cfg(test)]
pub(crate) mod tests;

mod maps_and_polities;

mod places_and_home;
pub use places_and_home::*;
