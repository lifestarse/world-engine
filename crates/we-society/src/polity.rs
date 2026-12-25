//! Block simulator of s04 B.3-B.4 ("polity"), run as one continuous simulation (s04 7.2: no 2000-year
//! blocks, no era turnover, state ids dense and never reused) with addressed counter-based draws (s04 5.3:
//! every decision draws from 'rngx::unit(key(year), entity, channel)', so no draw depends on the order of
//! another). It carries the rich state attributes the province history of part A lacks: government and
//! regime change, laws, tax and treasury, food stock, army, factions, rulers with houses and heirs,
//! alliances, trade treaties, truces, vassalage with tribute, sieges, annexation of unowned land, tribal
//! founding, secession, collapse and unification (s04 8.1 "graft").
//!
//! It starts either from its own genesis (B.4) or from any ownership map, typically the one the part A
//! history produced ('PolitySim::from_owners'), so the two models join without a jump.
//!
//! \[NEW\] items: dynasties with houses and heirs in a kin graph (8.3), succession laws that act (8.3),
//! migration between provinces (8.7), controller decisions (s04 4 "controller hooks"), faction effects,
//! a war with zero total power ends in peace (7.4).

use crate::culture::{Conscription, LandLaw, LawCode};
use crate::geo::PolityGeo;
use crate::kin::{Family, KinGraph, KinNode};
use crate::rngx::{self, mix, normal, pick, unit};
use crate::surface::Surface;
use crate::tech::{comm_factor, tech, Species, Tech};
use crate::DOM_POLITY;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use we_contracts::genesis::TechTier;
use we_contracts::scales::Sex;
use we_core::id::PersonId;
use we_core::math;

pub type Year = i64;

/// s04 B.1 POLITY_VERSION (2) + 1 for the continuous Rust variant.
pub const POLITY_VERSION: u32 = 3;
/// A new capital reaches its urban bonus over this time (B.1).
pub const CAPITAL_RAMP_YEARS: i64 = 20;
/// Period of settlement-level population sync (B.1).
pub const SYNC_YEARS: i64 = 8;
/// Period of the faction loyalty drift (B.4 step 7).
pub const FACTION_YEARS: i64 = 32;
/// Share of capital provinces kept at genesis, by tech tier (B.4 Genesis).
pub const GENESIS_SHARE: [f64; 7] = [0.15, 0.40, 0.60, 0.85, 0.95, 1.0, 1.0];
/// Heir count is a uniform pick from this list (B.4 Ruler).
pub const HEIR_COUNTS: [u32; 7] = [0, 1, 1, 2, 2, 3, 4];
/// \[NEW\] s04 8.6 trade: Jacobi rounds of the yearly grain flow over the province road graph.
pub const TRADE_ROUNDS: usize = 3;
/// \[NEW, unverified\] e-folding distance of grain trade, in travel days of the road graph.
pub const TRADE_REACH_DAYS: f64 = 12.0;
/// \[NEW, unverified\] share of the smaller of (surplus, deficit) that moves over one edge per round.
pub const TRADE_STEP: f64 = 0.25;
/// \[NEW, unverified\] price elasticity: grain price index = (demand / supply)^this, clamped.
pub const PRICE_ELASTICITY: f64 = 1.2;
pub const PRICE_MIN: f64 = 0.4;
pub const PRICE_MAX: f64 = 4.0;
/// \[NEW, unverified\] merchants' yearly duty on traded grain, as a share of output per unit moved.
pub const TRADE_DUTY: f64 = 0.05;
/// \[NEW\] Traded goods besides grain: salt, iron, cloth, timber.
pub const GOODS: usize = 4;

/// (demand / have)^PRICE_ELASTICITY in [PRICE_MIN, PRICE_MAX]; PRICE_MIN with no demand, PRICE_MAX with
/// demand and nothing to buy.
pub fn price_index(demand: f64, have: f64) -> f64 {
    let have = have.max(0.0);
    if demand <= 0.0 {
        PRICE_MIN
    } else if have <= 1e-9 {
        PRICE_MAX
    } else {
        math::powf(demand / have, PRICE_ELASTICITY).clamp(PRICE_MIN, PRICE_MAX)
    }
}
/// \[NEW\] treasury cap in years of income (s04 B.4 has none; without it treasuries grow without bound).
/// Money above it is spent on public works (+0.005 stability).
pub const TREASURY_YEARS: f64 = 10.0;
/// Figure traits (B.5 figures).
pub const TRAITS: [&str; 12] = ["cautious", "bold", "greedy", "pious", "cruel", "just", "vain", "patient", "shrewd", "loyal", "sickly", "learned"];

// ---------------------------------------------------------------- enums

/// GOVS of B.1.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gov {
    Chiefdom,
    Monarchy,
    Theocracy,
    Oligarchy,
    Republic,
    Junta,
    Confederation,
}

impl Gov {
    pub const ALL: [Gov; 7] = [Gov::Chiefdom, Gov::Monarchy, Gov::Theocracy, Gov::Oligarchy, Gov::Republic, Gov::Junta, Gov::Confederation];
    /// Succession law by government (B.1).
    pub fn succession(self) -> Succession {
        match self {
            Gov::Monarchy => Succession::Primogeniture,
            Gov::Chiefdom => Succession::Tanistry,
            Gov::Theocracy => Succession::Appointed,
            Gov::Oligarchy | Gov::Confederation => Succession::Council,
            Gov::Republic => Succession::Election,
            Gov::Junta => Succession::Force,
        }
    }
    /// Hereditary rule: heirs exist and succeed.
    pub fn hereditary(self) -> bool {
        matches!(self, Gov::Monarchy | Gov::Chiefdom)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Succession {
    Primogeniture,
    Tanistry,
    Appointed,
    Council,
    Election,
    Force,
}

/// FACTIONS of B.1.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactionKind {
    Court,
    Landholders,
    Clergy,
    Merchants,
    Army,
    Commons,
}

impl FactionKind {
    pub const ALL: [FactionKind; 6] = [FactionKind::Court, FactionKind::Landholders, FactionKind::Clergy, FactionKind::Merchants, FactionKind::Army, FactionKind::Commons];
}

/// ROLES (non-ruler figures) of B.1, plus the ruler and heirs.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Ruler,
    Heir,
    General,
    Merchant,
    Priest,
    GangBoss,
}

impl Role {
    pub const OFFICES: [Role; 4] = [Role::General, Role::Merchant, Role::Priest, Role::GangBoss];
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathCause {
    Conquered,
    Unified,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreatyKind {
    Alliance,
    Trade,
    Truce,
}

/// Event kinds of B.1 (era_turnover dropped with the blocks, s04 7.2) plus the \[NEW\] ones.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PKind {
    StateFounded,
    TaxChange,
    Conscription,
    Famine,
    Siege,
    Epidemic,
    RegimeChange,
    Succession,
    SuccessionCrisis,
    WarDeclared,
    Peace,
    ProvinceLost,
    StateFell,
    Secession,
    Collapse,
    Unification,
    Alliance,
    TradeTreaty,
    Vassalage,
    Annexation,
    /// \[NEW\] the ruling house changed.
    HouseChange,
    /// \[NEW\] people moved between provinces (8.7).
    Migration,
    /// \[NEW\] the ruler of a state became the ruler's chosen heir by decree.
    HeirNamed,
}

/// Scope of an event (B.5 events_for, s04 4).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    World,
    State,
    Place,
}

/// Typed cause of an event (s04 8.4: enum payloads and event-id links instead of cause strings).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PCause {
    Event(u32),
    Value(f64),
    NoFront,
    CapitalLost,
    NoHeir,
    Heir(u32),
    Decision,
    Tribal,
    Exclave,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PEvent {
    pub id: u32,
    pub year: Year,
    /// Day of the year, 0..365.
    pub day: u16,
    pub kind: PKind,
    pub scope: Scope,
    pub state: Option<u32>,
    /// The other party (war, treaty, parent state, absorbing state).
    pub other: Option<u32>,
    pub prov: Option<u32>,
    pub settlement: Option<u32>,
    pub causes: Vec<PCause>,
}

impl PEvent {
    /// Time as a year fraction.
    pub fn t(&self) -> f64 {
        self.year as f64 + f64::from(self.day) / 365.0
    }
}

// ---------------------------------------------------------------- state

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Laws {
    pub succession: Succession,
    pub conscription: Conscription,
    pub code: LawCode,
    pub land: LandLaw,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Faction {
    pub kind: FactionKind,
    /// Sums to 1 over the six factions.
    pub power: f64,
    /// 0..1.
    pub loyalty: f64,
}

/// A person of a ruling house (ruler, heir or appointed ruler) - the dynasty graph of s04 8.3 \[NEW\].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Figure {
    pub id: u32,
    pub state: u32,
    pub house: u32,
    pub parent: Option<u32>,
    pub sex: Sex,
    pub birth: Year,
    /// Pre-drawn (B.4); never revealed before it has passed (B.5).
    pub death: Year,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ruler {
    pub fig: u32,
    pub seq: u32,
    pub since: Year,
    /// Figure ids, in succession order.
    pub heirs: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PState {
    pub id: u32,
    pub capital: u32,
    /// Sorted.
    pub provinces: Vec<u32>,
    pub gov: Gov,
    pub laws: Laws,
    pub tax: f64,
    pub treasury: f64,
    pub army: f64,
    pub stability: f64,
    pub legitimacy: f64,
    /// Months of stock, 0..9.
    pub food: f64,
    pub language: u32,
    pub faith: u32,
    pub factions: Vec<Faction>,
    pub ruler: Ruler,
    pub house: u32,
    pub overlord: Option<u32>,
    pub founded: Year,
    pub died: Option<Year>,
    pub cause: Option<DeathCause>,
    pub parent: Option<u32>,
    pub alive: bool,
    /// People (exact: sum of settlement T times exp(a)).
    pub p: f64,
    /// Capacity, people.
    pub k: f64,
    /// Log growth factor since the last sync.
    pub a: f64,
    pub last_tax: f64,
    pub cap_since: Year,
    /// \[NEW\] years with famine in the last sync period (pushes migration out).
    pub famine: u32,
    /// \[NEW\] this year's harvest factor (1 = normal), the supply side of the trade solve.
    #[serde(default = "one")]
    pub harvest: f64,
}

fn one() -> f64 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct War {
    /// Aggressor.
    pub a: u32,
    pub b: u32,
    pub start: Year,
    /// > 0 favours a.
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Treaty {
    pub kind: TreatyKind,
    pub a: u32,
    pub b: u32,
    pub since: Year,
    pub until: Option<Year>,
}

/// One yearly ledger row (B.5 ledger).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LedgerRow {
    pub p0: f64,
    pub p1: f64,
    pub tax: f64,
    pub army: f64,
    pub food: f64,
}

/// Controller decisions (s04 4 "controller hooks" \[NEW\]): an external controller injects them for a state
/// before 'step'; absent decisions the built-in rules act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    DeclareWar { target: u32 },
    OfferTreaty { target: u32, kind: TreatyKind, years: u32 },
    SetTax { rate: f64 },
    NameHeir { figure: u32 },
    MakePeace { target: u32 },
}

/// Fixed parameters of one simulation (everything but the geography).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SimConfig {
    pub seed: u64,
    pub tier: TechTier,
    pub lifespan_y: f64,
    pub maturity_y: f64,
    pub comm: f64,
    pub fire: bool,
    pub radius_km: f64,
    /// Per settlement: unit position, latitude.
    pub pos: Vec<[f64; 3]>,
    pub lat: Vec<f64>,
    /// Per settlement: (salt, iron, coal, copper) resource levels 0..1 of its cell.
    pub res: Vec<[f64; 4]>,
    /// Per settlement: (tin, fertile soil, fresh water) levels 0..1 of its cell (s04 B.1 CRAFTS). Empty in
    /// saves written before it existed (read as 0).
    #[serde(default)]
    pub res_more: Vec<[f64; 3]>,
}

impl SimConfig {
    pub fn new(geo: &PolityGeo, s: &Surface, sp: &Species, seed: u64) -> SimConfig {
        SimConfig {
            seed,
            tier: geo.tier,
            lifespan_y: sp.lifespan_y.max(2.0),
            maturity_y: sp.maturity_y.clamp(0.5, sp.lifespan_y.max(2.0) - 0.5),
            comm: comm_factor(sp.communication),
            fire: sp.fire_possible(0.21),
            radius_km: s.radius_km,
            pos: geo.sites.iter().map(|x| s.xyz[x.cell as usize]).collect(),
            lat: geo.sites.iter().map(|x| s.lat[x.cell as usize]).collect(),
            res: geo.sites.iter().map(|x| { let c = x.cell as usize; [s.salt[c], s.iron[c], s.coal[c], s.copper[c]] }).collect(),
            res_more: geo.sites.iter().map(|x| { let c = x.cell as usize; [s.tin[c], s.fertile[c], s.fresh[c]] }).collect(),
        }
    }
}

/// The fingerprinted state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolityState {
    pub version: u32,
    /// The next year to step; every year before it is simulated.
    pub year: Year,
    pub states: Vec<PState>,
    pub wars: Vec<War>,
    pub treaties: Vec<Treaty>,
    /// Per province.
    pub own: Vec<Option<u32>>,
    /// Per settlement: people as of the last sync.
    pub t: Vec<f64>,
    pub figures: Vec<Figure>,
    pub next_house: u32,
    pub decisions: BTreeMap<u32, Vec<Decision>>,
    /// \[NEW\] s04 8.6: per province, the grain price index of the last trade solve (1 = normal).
    #[serde(default)]
    pub market: Vec<f64>,
    /// \[NEW\] per province, net grain imports of the last solve in people-years of food (exports < 0).
    #[serde(default)]
    pub imports: Vec<f64>,
    /// \[NEW\] per province, the price index of salt, iron, cloth and timber (GOODS order).
    #[serde(default)]
    pub goods: Vec<[f64; GOODS]>,
}

/// Journals (not part of the fingerprint).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Journal {
    pub events: Vec<PEvent>,
    /// Per province: (year, owner) at every change, starting with the initial owner.
    pub own_log: Vec<Vec<(Year, Option<u32>)>>,
    /// Per state: first year and one row per simulated year.
    pub ledger: BTreeMap<u32, (Year, Vec<LedgerRow>)>,
}

/// The simulator.
#[derive(Clone, Debug)]
pub struct PolitySim {
    pub geo: Arc<PolityGeo>,
    pub cfg: SimConfig,
    pub st: PolityState,
    pub log: Journal,
}

// Draw addressing: entity spaces and channels.
const E_WORLD: u64 = u64::MAX;
fn e_state(s: u32) -> u64 {
    u64::from(s)
}
fn e_prov(p: u32) -> u64 {
    (1u64 << 40) | u64::from(p)
}
fn e_war(a: u32, b: u32) -> u64 {
    (2u64 << 40) | (u64::from(a) << 20) | u64::from(b)
}
fn e_event(id: u32) -> u64 {
    (3u64 << 40) | u64::from(id)
}
mod ch {
    pub const CLIMATE: u64 = 1;
    pub const HARVEST: u64 = 2;
    pub const EPI: u64 = 3;
    pub const EPI_SHARE: u64 = 4;
    pub const EPI_NB: u64 = 5;
    pub const TAX: u64 = 6;
    pub const TAX_DOWN: u64 = 7;
    pub const RULER_DIE: u64 = 8;
    pub const REGIME: u64 = 9;
    pub const REGIME_PICK: u64 = 10;
    pub const DIPLO: u64 = 11;
    pub const DIPLO_PICK: u64 = 12;
    pub const DIPLO_LEN: u64 = 13;
    pub const WAR: u64 = 14;
    pub const WAR_WEAK: u64 = 15;
    pub const WAR_PICK: u64 = 16;
    pub const SCORE: u64 = 17;
    pub const LOST_A: u64 = 18;
    pub const LOST_B: u64 = 19;
    pub const SIEGE: u64 = 20;
    pub const SIEGE_M: u64 = 21;
    pub const SIEGE_D: u64 = 22;
    pub const END: u64 = 23;
    pub const TRUCE: u64 = 24;
    pub const INTERNAL: u64 = 25;
    pub const HALF: u64 = 26;
    pub const UNOWNED: u64 = 27;
    pub const ANNEX: u64 = 28;
    pub const UNIFY: u64 = 29;
    pub const UNIFY_A: u64 = 30;
    pub const UNIFY_C: u64 = 31;
    pub const DAY: u64 = 32;
    pub const FACTION: u64 = 33;
    pub const SUCC: u64 = 34;
    pub const SUCC_PICK: u64 = 35;
}

fn clamp01(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}

impl PolitySim {
    fn key(&self, part: impl we_core::rng::KeyPart) -> u64 {
        rngx::key(self.cfg.seed, DOM_POLITY, part)
    }

    fn year_key(&self) -> u64 {
        self.key(("year", self.st.year))
    }

    pub fn tech(&self) -> &'static Tech {
        tech(self.cfg.tier)
    }

    fn empty(geo: Arc<PolityGeo>, cfg: SimConfig, year: Year) -> PolitySim {
        let np = geo.provs.len();
        let ns = geo.sites.len();
        PolitySim {
            st: PolityState { version: POLITY_VERSION, year, states: vec![], wars: vec![], treaties: vec![], own: vec![None; np], t: vec![0.0; ns], figures: vec![], next_house: 0, decisions: BTreeMap::new(), market: vec![1.0; np], imports: vec![0.0; np], goods: vec![[1.0; GOODS]; np] },
            log: Journal { events: vec![], own_log: (0..np).map(|_| vec![(year, None)]).collect(), ledger: BTreeMap::new() },
            geo,
            cfg,
        }
    }

    /// B.4 Genesis (continuous variant: run once, at 'year').
    pub fn genesis(geo: Arc<PolityGeo>, cfg: SimConfig, year: Year) -> PolitySim {
        let mut sim = PolitySim::empty(geo, cfg, year);
        let kg = sim.key("genesis");
        let geo = sim.geo.clone();
        for (i, s) in geo.sites.iter().enumerate() {
            sim.st.t[i] = s.ks * (0.45 + 0.35 * unit(kg, i as u64, 0));
        }
        let t = sim.tech();
        let reach_days = t.reach_km / t.kmd * sim.cfg.comm;
        let mut rank: Vec<(f64, u32)> = geo.provs.iter().enumerate().filter(|(_, p)| p.k > 0.0).map(|(i, p)| (p.k * (0.4 + unit(kg, e_prov(i as u32), 1)), i as u32)).collect();
        rank.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut picked: Vec<u32> = Vec::new();
        for (_, p) in &rank {
            let m = geo.provs[*p as usize].main as usize;
            if picked.iter().all(|q| sim.gc_km(m, geo.provs[*q as usize].main as usize) >= 0.8 * t.reach_km) {
                picked.push(*p);
            }
        }
        let keep = ((rank.len() as f64 * GENESIS_SHARE[sim.cfg.tier.index().min(6)]).ceil() as usize).max(1).min(picked.len());
        picked.truncate(keep);
        let sources: Vec<(u32, u32)> = picked.iter().enumerate().map(|(i, p)| (*p, i as u32)).collect();
        let (_, label, _) = crate::geo::dijkstra(geo.provs.len(), &sources, reach_days, &|p, out: &mut Vec<(u32, f64)>| out.extend(geo.padj[p].iter().copied()));
        let mut groups: Vec<Vec<u32>> = vec![vec![]; picked.len()];
        for (p, l) in label.iter().enumerate() {
            if *l >= 0 && geo.provs[p].k > 0.0 {
                groups[*l as usize].push(p as u32);
            }
        }
        for (i, g) in groups.into_iter().enumerate() {
            if !g.is_empty() {
                let id = sim.make_state(&g, picked[i], None, true);
                sim.st.states[id as usize].cap_since = year - CAPITAL_RAMP_YEARS;
                sim.event(PKind::StateFounded, Scope::State, Some(id), None, Some(picked[i]), None, vec![]);
            }
        }
        sim
    }

    /// Start from an ownership map (for example the part A history at the same year): 'owners[p]' is any
    /// label (states are made per distinct label, capital = the largest-K province of the label unless
    /// 'capitals' names one); 'people' (per settlement) seeds T, else genesis T.
    pub fn from_owners(geo: Arc<PolityGeo>, cfg: SimConfig, year: Year, owners: &[Option<u32>], capitals: &BTreeMap<u32, u32>, people: Option<&[f64]>) -> PolitySim {
        let mut sim = PolitySim::empty(geo, cfg, year);
        let geo = sim.geo.clone();
        let kg = sim.key("genesis");
        for (i, s) in geo.sites.iter().enumerate() {
            sim.st.t[i] = match people {
                Some(p) if i < p.len() && p[i].is_finite() => p[i].max(0.0),
                _ => s.ks * (0.45 + 0.35 * unit(kg, i as u64, 0)),
            };
        }
        let mut groups: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (p, o) in owners.iter().enumerate().take(geo.provs.len()) {
            if let Some(o) = o {
                groups.entry(*o).or_default().push(p as u32);
            }
        }
        for (label, g) in groups {
            // Split labels that are not connected into one state per component (an exclave holds its own).
            let comps = sim.components(&g);
            let want = capitals.get(&label).copied().filter(|c| g.contains(c));
            for comp in comps {
                let cap = want.filter(|c| comp.contains(c)).unwrap_or_else(|| sim.best_k(&comp));
                let id = sim.make_state(&comp, cap, None, true);
                sim.st.states[id as usize].cap_since = year - CAPITAL_RAMP_YEARS;
                sim.event(PKind::StateFounded, Scope::State, Some(id), None, Some(cap), None, vec![PCause::Value(f64::from(label))]);
            }
        }
        sim
    }

    // ------------------------------------------------------------ helpers

    fn gc_km(&self, a: usize, b: usize) -> f64 {
        let (x, y) = (self.cfg.pos[a], self.cfg.pos[b]);
        let d = (x[0] * y[0] + x[1] * y[1] + x[2] * y[2]).clamp(-1.0, 1.0);
        math::acos(d) * self.cfg.radius_km
    }

    fn best_k(&self, provs: &[u32]) -> u32 {
        let mut best = provs[0];
        for p in provs {
            if self.geo.provs[*p as usize].k > self.geo.provs[best as usize].k || (self.geo.provs[*p as usize].k == self.geo.provs[best as usize].k && *p < best) {
                best = *p;
            }
        }
        best
    }

    /// Connected components of a province set over padj, each sorted, in order of their smallest id.
    pub fn components(&self, set: &[u32]) -> Vec<Vec<u32>> {
        let inset: BTreeSet<u32> = set.iter().copied().collect();
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for s in &inset {
            if seen.contains(s) {
                continue;
            }
            let mut comp = vec![];
            let mut q = VecDeque::from([*s]);
            seen.insert(*s);
            while let Some(x) = q.pop_front() {
                comp.push(x);
                for (y, _) in &self.geo.padj[x as usize] {
                    if inset.contains(y) && seen.insert(*y) {
                        q.push_back(*y);
                    }
                }
            }
            comp.sort_unstable();
            out.push(comp);
        }
        out
    }

    pub fn alive(&self) -> Vec<u32> {
        self.st.states.iter().filter(|s| s.alive).map(|s| s.id).collect()
    }

    pub fn state(&self, id: u32) -> Option<&PState> {
        self.st.states.get(id as usize)
    }

    pub fn owner(&self, p: u32) -> Option<u32> {
        self.st.own.get(p as usize).copied().flatten()
    }

    pub fn year(&self) -> Year {
        self.st.year
    }

    /// Alive states that border 'id' (sorted).
    pub fn neighbours(&self, id: u32) -> Vec<u32> {
        let mut out = BTreeSet::new();
        for p in &self.st.states[id as usize].provinces {
            for (q, _) in &self.geo.padj[*p as usize] {
                if let Some(o) = self.st.own[*q as usize] {
                    if o != id && self.st.states[o as usize].alive {
                        out.insert(o);
                    }
                }
            }
        }
        out.into_iter().collect()
    }

    pub fn at_war(&self, a: u32, b: u32) -> bool {
        self.st.wars.iter().any(|w| (w.a == a && w.b == b) || (w.a == b && w.b == a))
    }

    pub fn wars_of(&self, a: u32) -> usize {
        self.st.wars.iter().filter(|w| w.a == a || w.b == a).count()
    }

    pub fn has_treaty(&self, a: u32, b: u32, kind: TreatyKind) -> bool {
        self.st.treaties.iter().any(|t| t.kind == kind && ((t.a == a && t.b == b) || (t.a == b && t.b == a)))
    }

    pub fn vassals(&self, id: u32) -> Vec<u32> {
        self.st.states.iter().filter(|s| s.alive && s.overlord == Some(id)).map(|s| s.id).collect()
    }

    fn related(&self, a: u32, b: u32) -> bool {
        self.st.states[a as usize].overlord == Some(b) || self.st.states[b as usize].overlord == Some(a)
    }

    /// Exact settlement population pop(i) = round(T[i] exp(a_owner)) (B.3).
    pub fn pop(&self, i: usize) -> u64 {
        let a = self.settlement_owner(i).map_or(0.0, |s| self.st.states[s as usize].a);
        math::round_half_even(self.st.t[i] * math::exp(a)).max(0.0) as u64
    }

    pub fn settlement_owner(&self, i: usize) -> Option<u32> {
        self.st.own[self.geo.sites[i].prov as usize]
    }

    /// (urban, rural) of a settlement (B.3): capitals ramp to clamp(2.2 f + 0.05, 0, 0.85) over 20 years.
    pub fn urban_rural(&self, i: usize) -> (u64, u64) {
        let pop = self.pop(i);
        let mut f = self.geo.sites[i].uf;
        if let Some(o) = self.settlement_owner(i) {
            let s = &self.st.states[o as usize];
            if s.capital as usize == i {
                let ramp = ((self.st.year - s.cap_since) as f64 / CAPITAL_RAMP_YEARS as f64).clamp(0.0, 1.0);
                f += ((2.2 * f + 0.05).clamp(0.0, 0.85) - f) * ramp;
            }
        }
        let urban = pop.min(math::round_half_even((pop as f64 * f).min(self.tech().max_city as f64)) as u64);
        (urban, pop - urban)
    }

    pub fn world_population(&self) -> u64 {
        (0..self.geo.sites.len()).map(|i| self.pop(i)).sum()
    }

    fn settlements_of(&self, provs: &[u32]) -> Vec<u32> {
        let mut v: Vec<u32> = provs.iter().flat_map(|p| self.geo.provs[*p as usize].sites.iter().copied()).collect();
        v.sort_unstable();
        v
    }

    fn event(&mut self, kind: PKind, scope: Scope, state: Option<u32>, other: Option<u32>, prov: Option<u32>, settlement: Option<u32>, causes: Vec<PCause>) -> u32 {
        let id = self.log.events.len() as u32;
        let day = (mix(self.year_key(), e_event(id), ch::DAY) % 365) as u16;
        self.log.events.push(PEvent { id, year: self.st.year, day, kind, scope, state, other, prov, settlement, causes });
        id
    }

    fn set_owner(&mut self, p: u32, o: Option<u32>) {
        self.st.own[p as usize] = o;
        let y = self.st.year;
        self.log.own_log[p as usize].push((y, o));
    }

    /// T *= exp(a), a = 0, P = sum T (B.4 step 7; also before every transfer).
    fn sync(&mut self, id: u32) {
        let s = &self.st.states[id as usize];
        let ea = math::exp(s.a);
        let sites = self.settlements_of(&s.provinces);
        for i in &sites {
            self.st.t[*i as usize] *= ea;
        }
        let p = math::sum_neumaier(sites.iter().map(|i| self.st.t[*i as usize]));
        let k = math::sum_neumaier(self.st.states[id as usize].provinces.iter().map(|q| self.geo.provs[*q as usize].k));
        let s = &mut self.st.states[id as usize];
        s.a = 0.0;
        s.p = p;
        s.k = k;
    }

    fn scale_people(&mut self, id: u32, f: f64) {
        let f = f.max(1e-9);
        let s = &mut self.st.states[id as usize];
        s.a += math::ln(f);
        s.p *= f;
    }

    // ------------------------------------------------------------ states and rulers

    /// make_state (B.4): a new state on 'provs' with capital province 'cap'.
    fn make_state(&mut self, provs: &[u32], cap: u32, parent: Option<u32>, founder: bool) -> u32 {
        let id = self.st.states.len() as u32;
        let kf = self.key(("state", id));
        let u = |c: u64| unit(kf, 0, c);
        let tk = self.cfg.tier.index() as f64;
        let w = [if tk <= 1.0 { 2.5 } else { 0.3 }, 3.0, 0.8, 0.5 + 0.3 * tk, 0.1 + 0.3 * tk, 0.25, 0.5];
        let gov = Gov::ALL[weighted(&w, u(1))];
        let conscription = if tk < 3.0 { Conscription::Levy } else { [Conscription::Levy, Conscription::Feudal, Conscription::Standing][pick(kf, 0, 2, 3) as usize] };
        let code = if tk < 2.0 { LawCode::Custom } else { [LawCode::Custom, LawCode::Written, LawCode::Codified][pick(kf, 0, 3, 3) as usize] };
        let land = if tk < 1.0 { LandLaw::Communal } else { [LandLaw::Communal, LandLaw::Feudal, LandLaw::Private][pick(kf, 0, 4, 3) as usize] };
        let t = self.tech();
        let mut raw: Vec<f64> = (0..6).map(|i| u(10 + i) + 0.2).collect();
        let tot: f64 = raw.iter().sum();
        raw.iter_mut().for_each(|x| *x /= tot);
        let factions = FactionKind::ALL.iter().enumerate().map(|(i, k)| Faction { kind: *k, power: raw[i], loyalty: math::round_to(0.35 + 0.45 * u(20 + i as u64), 3) }).collect();
        let main = self.geo.provs[cap as usize].main;
        let house = self.st.next_house;
        self.st.next_house += 1;
        let mut provinces = provs.to_vec();
        provinces.sort_unstable();
        provinces.dedup();
        let year = self.st.year;
        self.st.states.push(PState {
            id,
            capital: main,
            provinces: provinces.clone(),
            gov,
            laws: Laws { succession: gov.succession(), conscription, code, land },
            tax: math::round_to(t.tax_cap * (0.45 + 0.4 * u(5)), 4),
            treasury: 0.0,
            army: 0.0,
            stability: 0.45 + 0.3 * u(6),
            legitimacy: 0.5 + 0.3 * u(7),
            food: 4.0 + 3.0 * u(8),
            language: self.geo.provs[cap as usize].lang,
            faith: self.geo.provs[cap as usize].faith,
            factions,
            ruler: Ruler { fig: 0, seq: 0, since: year, heirs: vec![] },
            house,
            overlord: None,
            founded: year,
            died: None,
            cause: None,
            parent,
            alive: true,
            p: 0.0,
            k: 0.0,
            a: 0.0,
            last_tax: 0.0,
            cap_since: year,
            famine: 0,
            harvest: 1.0,
        });
        for p in &provinces {
            let old = self.st.own[*p as usize];
            if let Some(o) = old {
                if o != id {
                    self.st.states[o as usize].provinces.retain(|x| x != p);
                }
            }
            self.set_owner(*p, Some(id));
        }
        self.sync(id);
        let s = &mut self.st.states[id as usize];
        s.army = s.p * t.army * 0.7;
        s.treasury = s.p * t.output * s.tax * 0.25;
        self.crown(id, founder, house, None);
        id
    }

    fn new_figure(&mut self, state: u32, house: u32, parent: Option<u32>, birth: Year, death: Year) -> u32 {
        let id = self.st.figures.len() as u32;
        let sex = if unit(self.key(("figure", id)), 0, 0) < 0.5 { Sex::Male } else { Sex::Female };
        self.st.figures.push(Figure { id, state, house, parent, sex, birth, death });
        id
    }

    /// Children of a ruler as heirs (B.4 Ruler: count from HEIR_COUNTS, birth after maturity, pre-drawn death).
    fn draw_heirs(&mut self, state: u32, ruler: u32) -> Vec<u32> {
        let (house, rb) = (self.st.figures[ruler as usize].house, self.st.figures[ruler as usize].birth);
        let k = self.key(("heirs", ruler));
        let n = HEIR_COUNTS[pick(k, 0, 0, HEIR_COUNTS.len() as u64) as usize];
        let (life, mat) = (self.cfg.lifespan_y, self.cfg.maturity_y);
        (0..n)
            .map(|j| {
                let birth = rb + (mat * (1.0 + 0.8 * unit(k, u64::from(j), 1))) as i64 + i64::from(j);
                let death = birth + ((life * (0.55 + 0.6 * unit(k, u64::from(j), 2))) as i64).max(1);
                self.new_figure(state, house, Some(ruler), birth, death)
            })
            .collect()
    }

    /// Put a ruler on the throne: 'heir' (an existing figure) or a new random ruler of 'house'.
    fn crown(&mut self, state: u32, founder: bool, house: u32, heir: Option<u32>) {
        let year = self.st.year;
        let seq = if self.st.states[state as usize].ruler.fig == 0 && self.st.states[state as usize].ruler.seq == 0 && self.st.states[state as usize].ruler.heirs.is_empty() && founder { 0 } else { self.st.states[state as usize].ruler.seq + 1 };
        let fig = match heir {
            Some(f) => f,
            None => {
                let k = self.key(("ruler", state, seq));
                let (life, mat) = (self.cfg.lifespan_y, self.cfg.maturity_y);
                let age = mat + unit(k, 0, 0) * life * if founder { 0.45 } else { 0.35 };
                let birth = year - age as i64;
                let death = (year + 1).max(birth + (life * (0.55 + 0.6 * unit(k, 0, 1))) as i64);
                self.new_figure(state, house, None, birth, death)
            }
        };
        self.st.figures[fig as usize].state = state;
        // Every ruler has children (the kin graph needs them); only hereditary laws let them succeed.
        let heirs = self.draw_heirs(state, fig);
        let s = &mut self.st.states[state as usize];
        s.ruler = Ruler { fig, seq, since: year, heirs };
        s.house = house;
    }

    fn alive_fig(&self, f: u32) -> bool {
        let x = &self.st.figures[f as usize];
        x.birth + self.cfg.maturity_y as i64 <= self.st.year && self.st.year < x.death
    }

    /// Skill of a figure in 0.25..0.95 (B.5 figure card; fixed per figure).
    pub fn skill(&self, f: u32) -> f64 {
        0.25 + 0.7 * unit(self.key(("card", f)), 0, 3)
    }

    // ------------------------------------------------------------ the year

    /// One year (B.4 steps 1-7).
    pub fn step(&mut self) {
        let ky = self.year_key();
        let t = *self.tech();
        let growth0 = 0.018 * (25.0 / self.cfg.maturity_y).clamp(0.2, 1.4);
        let climate = 0.035 * normal(ky, E_WORLD, ch::CLIMATE);
        let decisions = std::mem::take(&mut self.st.decisions);
        self.apply_internal_decisions(&decisions);
        // 2. accounting
        for id in self.alive() {
            self.account(id, ky, &t, growth0, climate);
        }
        // 3. diplomacy
        self.diplomacy(ky, &decisions);
        // 4-5. wars
        self.war_ticks(ky, &t);
        // 6. internal
        self.internal(ky);
        // [NEW] s04 8.6: grain trade over the road graph.
        self.trade(&t);
        // 7.
        for s in self.st.states.iter_mut().filter(|s| s.alive) {
            s.stability = clamp01(s.stability);
            s.legitimacy = clamp01(s.legitimacy);
        }
        self.st.year += 1;
        if self.st.year.rem_euclid(SYNC_YEARS) == 0 {
            self.sync_all(growth0);
        }
        if self.st.year.rem_euclid(FACTION_YEARS) == 0 {
            self.faction_drift();
        }
    }

    pub fn run_to(&mut self, year: Year) {
        while self.st.year < year {
            self.step();
        }
    }

    /// Queue a decision for a state; applied at the next 'step'.
    pub fn inject(&mut self, state: u32, d: Decision) {
        self.st.decisions.entry(state).or_default().push(d);
    }

    fn apply_internal_decisions(&mut self, ds: &BTreeMap<u32, Vec<Decision>>) {
        let cap = self.tech().tax_cap;
        for (s, list) in ds {
            if !self.state(*s).is_some_and(|x| x.alive) {
                continue;
            }
            for d in list {
                match d {
                    Decision::SetTax { rate } if rate.is_finite() => {
                        self.st.states[*s as usize].tax = rate.clamp(0.0, cap);
                        self.event(PKind::TaxChange, Scope::State, Some(*s), None, None, None, vec![PCause::Decision, PCause::Value(*rate)]);
                    }
                    Decision::NameHeir { figure } => {
                        let heirs = &mut self.st.states[*s as usize].ruler.heirs;
                        if let Some(pos) = heirs.iter().position(|h| h == figure) {
                            let h = heirs.remove(pos);
                            heirs.insert(0, h);
                            self.event(PKind::HeirNamed, Scope::State, Some(*s), None, None, None, vec![PCause::Heir(*figure)]);
                        }
                    }
                    Decision::MakePeace { target } => {
                        if let Some(i) = self.st.wars.iter().position(|w| (w.a == *s && w.b == *target) || (w.b == *s && w.a == *target)) {
                            let w = self.st.wars.remove(i);
                            self.truce(w.a, w.b, self.key(("decided-peace", *s, *target)));
                            self.event(PKind::Peace, Scope::State, Some(w.a), Some(w.b), None, None, vec![PCause::Decision]);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn account(&mut self, id: u32, ky: u64, t: &Tech, growth0: f64, climate: f64) {
        let e = e_state(id);
        let (p0, k) = (self.st.states[id as usize].p, self.st.states[id as usize].k);
        let at_war = self.wars_of(id) > 0;
        if p0 > 0.0 && k > 0.0 {
            let harvest = (1.0 + climate + 0.11 * normal(ky, e, ch::HARVEST)).clamp(0.45, 1.4);
            let ratio = p0 / k;
            let ration = (harvest / math::sqrt(ratio.max(0.05))).min(1.25);
            let s = &mut self.st.states[id as usize];
            s.harvest = harvest;
            s.food = (s.food + 6.0 * (ration - 1.0)).clamp(0.0, 9.0);
            let mut g = growth0 * (1.0 - ratio) + if s.food > 3.0 { 0.002 } else { -0.004 };
            if s.food <= 0.0 && harvest < 0.9 {
                let loss = (0.03 + (0.9 - harvest) * 0.45).clamp(0.02, 0.22);
                g -= loss;
                s.stability -= 0.10;
                s.legitimacy -= 0.04;
                s.famine += 1;
                let worst = self.worst_main(id);
                self.event(PKind::Famine, Scope::Place, Some(id), None, Some(self.geo.sites[worst as usize].prov), Some(worst), vec![PCause::Value(loss)]);
            }
            let pe = 0.004 + 0.012 * math::powi(ratio.min(1.2), 3);
            if unit(ky, e, ch::EPI) < pe {
                let z = normal(ky, e, ch::EPI_SHARE);
                let share = math::exp(math::ln(0.05) + 0.7 * z).clamp(0.01, 0.35);
                g -= share;
                self.st.states[id as usize].stability -= 0.06;
                let cap = self.st.states[id as usize].capital;
                let ev = self.event(PKind::Epidemic, Scope::Place, Some(id), None, Some(self.geo.sites[cap as usize].prov), Some(cap), vec![PCause::Value(share)]);
                for o in self.neighbours(id) {
                    if unit(ky, e_war(id, o), ch::EPI_NB) < 0.3 && self.st.states[o as usize].p > 0.0 {
                        self.scale_people(o, 1.0 - 0.6 * share);
                        self.st.states[o as usize].stability -= 0.03;
                        let oc = self.st.states[o as usize].capital;
                        self.event(PKind::Epidemic, Scope::Place, Some(o), Some(id), Some(self.geo.sites[oc as usize].prov), Some(oc), vec![PCause::Event(ev), PCause::Value(0.6 * share)]);
                    }
                }
            }
            let f = (1.0 + g).max(0.2);
            self.scale_people(id, f);
            // economy
            let s = &self.st.states[id as usize];
            let income = s.p * t.output * s.tax;
            let upkeep = s.army * t.output * 1.1 + 0.25 * income;
            let over = s.overlord.filter(|o| self.st.states[*o as usize].alive);
            let tribute = if over.is_some() { 0.1 * income } else { 0.0 };
            if let Some(o) = over {
                self.st.states[o as usize].treasury += tribute;
            }
            let s = &mut self.st.states[id as usize];
            if over.is_none() {
                s.overlord = None;
            }
            s.treasury += income - upkeep - tribute;
            s.last_tax = income;
            if income > 0.0 && s.treasury > TREASURY_YEARS * income {
                s.treasury = TREASURY_YEARS * income;
                s.stability += 0.005;
            }
            s.army += 0.25 * (s.p * t.army * if at_war { 1.8 } else { 1.0 } - s.army);
            s.army = s.army.max(0.0);
            if s.treasury < 0.0 {
                s.army *= 0.97;
                s.stability -= 0.012;
                if s.tax < t.tax_cap && unit(ky, e, ch::TAX) < 0.18 {
                    s.tax = (s.tax * 1.15).min(t.tax_cap);
                    s.stability -= 0.03;
                    let v = s.tax;
                    self.event(PKind::TaxChange, Scope::State, Some(id), None, None, None, vec![PCause::Value(v)]);
                }
            } else if s.treasury > 4.0 * income && s.tax > 0.3 * t.tax_cap && unit(ky, e, ch::TAX_DOWN) < 0.06 {
                s.tax *= 0.9;
                s.stability += 0.02;
            }
            let s = &mut self.st.states[id as usize];
            let over = (s.tax / t.tax_cap - 0.75).max(0.0);
            let mut target = 0.40 + 0.35 * s.legitimacy - 0.25 * over - if at_war { 0.05 } else { 0.0 } - 0.012 * (s.provinces.len() as f64 - 8.0).max(0.0);
            // [NEW] factions: a powerful disloyal faction drags the target.
            target -= s.factions.iter().map(|f| f.power * (0.5 - f.loyalty).max(0.0)).sum::<f64>() * 0.2;
            s.stability = clamp01(s.stability + 0.10 * (target - s.stability));
            s.legitimacy += 0.02 * (0.6 - s.legitimacy);
        }
        self.ruler_tick(id, ky);
        let s = &self.st.states[id as usize];
        let row = LedgerRow { p0, p1: s.p, tax: s.last_tax, army: s.army, food: s.food };
        let y = self.st.year;
        self.log.ledger.entry(id).or_insert((y, vec![])).1.push(row);
    }

    fn worst_main(&self, id: u32) -> u32 {
        let s = &self.st.states[id as usize];
        let mut best = (f64::NEG_INFINITY, s.capital);
        for p in &s.provinces {
            let m = self.geo.provs[*p as usize].main;
            let ks = self.geo.sites[m as usize].ks.max(1e-9);
            let r = self.st.t[m as usize] / ks;
            if r > best.0 {
                best = (r, m);
            }
        }
        best.1
    }

    fn ruler_tick(&mut self, id: u32, ky: u64) {
        let e = e_state(id);
        let year = self.st.year;
        let fig = self.st.states[id as usize].ruler.fig;
        let death = self.st.figures[fig as usize].death;
        if !(year >= death || unit(ky, e, ch::RULER_DIE) < 0.008 * 50.0 / self.cfg.lifespan_y) {
            return;
        }
        if year < death {
            self.st.figures[fig as usize].death = year;
        }
        let s = &self.st.states[id as usize];
        let eligible: Vec<u32> = s.ruler.heirs.iter().copied().filter(|h| self.alive_fig(*h)).collect();
        let law = s.laws.succession;
        // [NEW] succession laws act (s04 8.3): hereditary laws walk the heirs; the others choose outside the
        // house, with a contested-choice risk.
        let u = unit(ky, e, ch::SUCC);
        let (heir, crisis) = match law {
            Succession::Primogeniture => (eligible.first().copied(), eligible.is_empty()),
            Succession::Tanistry => (eligible.iter().copied().max_by(|a, b| self.skill(*a).total_cmp(&self.skill(*b)).then(b.cmp(a))), eligible.is_empty()),
            Succession::Appointed => (None, u < 0.08),
            Succession::Council | Succession::Election => {
                if !eligible.is_empty() && u < 0.3 {
                    (Some(eligible[pick(ky, e, ch::SUCC_PICK, eligible.len() as u64) as usize]), false)
                } else {
                    (None, u > 0.85)
                }
            }
            Succession::Force => (None, u < 0.5),
        };
        let house = self.st.states[id as usize].house;
        if let (Some(h), false) = (heir, crisis) {
            self.st.states[id as usize].legitimacy += 0.05;
            self.crown(id, false, house, Some(h));
            self.event(PKind::Succession, Scope::State, Some(id), None, None, None, vec![PCause::Heir(h)]);
            return;
        }
        let new_house = self.st.next_house;
        self.st.next_house += 1;
        if crisis {
            let s = &mut self.st.states[id as usize];
            s.stability -= 0.22;
            s.legitimacy -= 0.25;
            self.crown(id, false, new_house, None);
            let ev = self.event(PKind::SuccessionCrisis, Scope::State, Some(id), None, None, None, vec![PCause::NoHeir]);
            self.event(PKind::HouseChange, Scope::State, Some(id), None, None, None, vec![PCause::Event(ev), PCause::Value(f64::from(new_house))]);
            if self.st.states[id as usize].stability < 0.32 && unit(ky, e, ch::REGIME) < 0.55 {
                let cur = self.st.states[id as usize].gov;
                let opts: Vec<Gov> = Gov::ALL.iter().copied().filter(|g| *g != cur && (*g != Gov::Republic || self.cfg.tier.index() >= 2)).collect();
                let g = opts[pick(ky, e, ch::REGIME_PICK, opts.len() as u64) as usize];
                let s = &mut self.st.states[id as usize];
                s.gov = g;
                s.laws.succession = g.succession();
                s.legitimacy = 0.45;
                self.event(PKind::RegimeChange, Scope::State, Some(id), None, None, None, vec![PCause::Event(ev)]);
            }
        } else {
            // a regular non-hereditary choice: a new ruler from another family, without a crisis.
            self.st.states[id as usize].legitimacy += 0.02;
            self.crown(id, false, new_house, None);
            let nf = self.st.states[id as usize].ruler.fig;
            self.event(PKind::Succession, Scope::State, Some(id), None, None, None, vec![PCause::Heir(nf)]);
            self.event(PKind::HouseChange, Scope::State, Some(id), None, None, None, vec![PCause::Value(f64::from(new_house))]);
        }
    }

    fn purge_treaties(&mut self) {
        let y = self.st.year;
        let states = &self.st.states;
        self.st.treaties.retain(|t| t.until.is_none_or(|u| u > y) && states[t.a as usize].alive && states[t.b as usize].alive);
    }

    fn truce(&mut self, a: u32, b: u32, k: u64) {
        let y = self.st.year;
        let len = 4 + pick(k, e_war(a, b), ch::TRUCE, 12) as i64;
        self.st.treaties.retain(|t| !(t.kind == TreatyKind::Alliance && ((t.a == a && t.b == b) || (t.a == b && t.b == a))));
        self.st.treaties.push(Treaty { kind: TreatyKind::Truce, a: a.min(b), b: a.max(b), since: y, until: Some(y + len) });
    }

    fn can_war(&self, a: u32, b: u32) -> bool {
        a != b && self.st.states[b as usize].alive && !self.at_war(a, b) && !self.has_treaty(a, b, TreatyKind::Alliance) && !self.has_treaty(a, b, TreatyKind::Truce) && !self.related(a, b)
    }

    fn declare(&mut self, a: u32, b: u32, decided: bool) {
        let y = self.st.year;
        self.st.wars.push(War { a, b, start: y, score: 0.0 });
        let c = if decided { vec![PCause::Decision] } else { vec![] };
        let ev = self.event(PKind::WarDeclared, Scope::State, Some(a), Some(b), None, None, c.clone());
        self.event(PKind::WarDeclared, Scope::State, Some(b), Some(a), None, None, c);
        let share = 0.8 * self.tech().army;
        for s in [a, b] {
            self.event(PKind::Conscription, Scope::State, Some(s), None, None, None, vec![PCause::Event(ev), PCause::Value(share)]);
        }
    }

    fn diplomacy(&mut self, ky: u64, ds: &BTreeMap<u32, Vec<Decision>>) {
        self.purge_treaties();
        let y = self.st.year;
        for id in self.alive() {
            if !self.st.states[id as usize].alive {
                continue;
            }
            let e = e_state(id);
            // controller decisions first
            for d in ds.get(&id).into_iter().flatten() {
                match d {
                    Decision::DeclareWar { target } if (*target as usize) < self.st.states.len() && self.can_war(id, *target) => self.declare(id, *target, true),
                    Decision::OfferTreaty { target, kind, years } if (*target as usize) < self.st.states.len() && *kind != TreatyKind::Truce && self.st.states[*target as usize].alive && !self.at_war(id, *target) && !self.has_treaty(id, *target, *kind) && *target != id => {
                        self.st.treaties.push(Treaty { kind: *kind, a: id.min(*target), b: id.max(*target), since: y, until: Some(y + i64::from((*years).max(1))) });
                        let k = if *kind == TreatyKind::Alliance { PKind::Alliance } else { PKind::TradeTreaty };
                        self.event(k, Scope::State, Some(id), Some(*target), None, None, vec![PCause::Decision]);
                    }
                    _ => {}
                }
            }
            let nb = self.neighbours(id);
            if nb.is_empty() {
                continue;
            }
            let u = unit(ky, e, ch::DIPLO);
            let o = nb[pick(ky, e, ch::DIPLO_PICK, nb.len() as u64) as usize];
            if u < 0.03 && o > id && !self.at_war(id, o) {
                let (kind, pk, lo, span) = if u < 0.012 { (TreatyKind::Alliance, PKind::Alliance, 8, 33) } else { (TreatyKind::Trade, PKind::TradeTreaty, 10, 51) };
                if !self.has_treaty(id, o, kind) {
                    let len = lo + pick(ky, e, ch::DIPLO_LEN, span) as i64;
                    self.st.treaties.push(Treaty { kind, a: id, b: o, since: y, until: Some(y + len) });
                    self.event(pk, Scope::State, Some(id), Some(o), None, None, vec![]);
                }
            }
            let s = &self.st.states[id as usize];
            if self.wars_of(id) >= 2 || s.stability < 0.3 || unit(ky, e, ch::WAR) >= 0.028 {
                continue;
            }
            let target = if unit(ky, e, ch::WAR_WEAK) < 0.7 {
                nb.iter().copied().min_by(|a, b| self.st.states[*a as usize].army.total_cmp(&self.st.states[*b as usize].army).then(a.cmp(b))).unwrap_or(o)
            } else {
                nb[pick(ky, e, ch::WAR_PICK, nb.len() as u64) as usize]
            };
            if self.can_war(id, target) && self.st.states[id as usize].army >= 0.5 * self.st.states[target as usize].army {
                self.declare(id, target, false);
            }
        }
    }

    fn power(&self, s: u32) -> f64 {
        let x = &self.st.states[s as usize];
        x.army * (0.55 + x.stability) * if x.treasury > 0.0 { 1.15 } else { 0.8 }
    }

    /// Front: the loser's province adjacent to winner territory with the largest K (ties smaller id).
    fn front(&self, winner: u32, loser: u32) -> Option<u32> {
        let mut best: Option<u32> = None;
        for p in &self.st.states[loser as usize].provinces {
            if self.geo.padj[*p as usize].iter().any(|(q, _)| self.st.own[*q as usize] == Some(winner)) {
                let better = match best {
                    None => true,
                    Some(b) => self.geo.provs[*p as usize].k > self.geo.provs[b as usize].k,
                };
                if better {
                    best = Some(*p);
                }
            }
        }
        best
    }

    fn war_ticks(&mut self, ky: u64, t: &Tech) {
        // Every war of the tick is visited once by key: a kill inside the loop may drop wars at any index
        // (the conquered state's other wars too), so positions are looked up again for each war.
        let keys: Vec<(u32, u32, Year)> = self.st.wars.iter().map(|w| (w.a, w.b, w.start)).collect();
        for (ka, kb, ks) in keys {
            let Some(i) = self.st.wars.iter().position(|w| (w.a, w.b, w.start) == (ka, kb, ks)) else { continue };
            let War { a, b, start, .. } = self.st.wars[i].clone();
            let ew = e_war(a, b);
            if !self.st.states[a as usize].alive || !self.st.states[b as usize].alive {
                self.st.wars.remove(i);
                continue;
            }
            let (pa, pb) = (self.power(a), self.power(b));
            if pa + pb <= 0.0 {
                // s04 7.4: a war with zero total power ends with a peace event.
                self.st.wars.remove(i);
                self.truce(a, b, ky);
                self.event(PKind::Peace, Scope::State, Some(a), Some(b), None, None, vec![PCause::Value(0.0)]);
                continue;
            }
            let lean = (pa - pb) / (pa + pb);
            self.st.wars[i].score += 0.34 * lean + 0.20 * normal(ky, ew, ch::SCORE);
            for (s, c) in [(a, ch::LOST_A), (b, ch::LOST_B)] {
                let x = &mut self.st.states[s as usize];
                let lost = x.army * (0.015 + 0.04 * unit(ky, ew, c));
                x.army -= lost;
                let f = if x.p > 0.0 { (1.0 - 2.0 * lost / x.p).max(0.5) } else { 1.0 };
                x.stability -= 0.004;
                x.treasury -= x.army * t.output * 0.25;
                self.scale_people(s, f);
            }
            let score = self.st.wars[i].score;
            let (winner, loser) = if score > 0.0 { (a, b) } else { (b, a) };
            let Some(front) = self.front(winner, loser) else {
                self.st.wars.remove(i);
                self.truce(a, b, ky);
                self.event(PKind::Peace, Scope::State, Some(a), Some(b), None, None, vec![PCause::NoFront]);
                continue;
            };
            if unit(ky, ew, ch::SIEGE) < 0.30 {
                let months = 1 + pick(ky, ew, ch::SIEGE_M, 11) as i64;
                let main = self.geo.provs[front as usize].main;
                let share = (months as f64 * (0.01 + 0.01 * unit(ky, ew, ch::SIEGE_D))).clamp(0.0, 0.25);
                let dead_t = self.st.t[main as usize] * share;
                self.st.t[main as usize] -= dead_t;
                let x = &mut self.st.states[loser as usize];
                x.p = (x.p - dead_t * math::exp(x.a)).max(0.0);
                self.event(PKind::Siege, Scope::Place, Some(winner), Some(loser), Some(front), Some(main), vec![PCause::Value(months as f64), PCause::Value(dead_t)]);
            }
            if self.st.wars[i].score.abs() >= 1.0 {
                self.st.wars[i].score *= 0.25;
                self.take(winner, loser, front);
                if !self.st.states[loser as usize].alive {
                    // the war ended with the loser (kill removed it).
                    continue;
                }
            }
            let dur = self.st.year - start;
            let Some(i) = self.st.wars.iter().position(|w| (w.a, w.b, w.start) == (ka, kb, ks)) else { continue };
            if dur >= 1 && unit(ky, ew, ch::END) < 0.10 + 0.012 * dur as f64 {
                self.st.wars.remove(i);
                self.truce(a, b, ky);
                let ev = self.event(PKind::Peace, Scope::State, Some(winner), Some(loser), None, None, vec![]);
                let (lw, ll) = (&self.st.states[winner as usize], &self.st.states[loser as usize]);
                if ll.army < 0.35 * lw.army && lw.overlord.is_none() && ll.overlord.is_none() && self.vassals(loser).is_empty() {
                    self.st.states[loser as usize].overlord = Some(winner);
                    self.event(PKind::Vassalage, Scope::State, Some(loser), Some(winner), None, None, vec![PCause::Event(ev)]);
                }
            }
        }
    }

    /// B.4 step 5: taking a province.
    fn take(&mut self, winner: u32, loser: u32, p: u32) {
        self.sync(winner);
        self.sync(loser);
        self.st.states[loser as usize].provinces.retain(|x| *x != p);
        let w = &mut self.st.states[winner as usize];
        w.provinces.push(p);
        w.provinces.sort_unstable();
        self.set_owner(p, Some(winner));
        self.sync(winner);
        self.sync(loser);
        let ev = self.event(PKind::ProvinceLost, Scope::Place, Some(loser), Some(winner), Some(p), Some(self.geo.provs[p as usize].main), vec![]);
        self.st.states[loser as usize].stability -= 0.05;
        self.st.states[winner as usize].legitimacy += 0.03;
        if self.st.states[loser as usize].provinces.is_empty() {
            self.kill(loser, DeathCause::Conquered, Some(winner));
            return;
        }
        let cap_prov = self.geo.sites[self.st.states[loser as usize].capital as usize].prov;
        if cap_prov == p {
            self.move_capital(loser);
            self.event(PKind::StateFell, Scope::State, Some(loser), Some(winner), Some(p), None, vec![PCause::Event(ev), PCause::CapitalLost]);
        }
        self.fix_exclaves(loser);
    }

    fn move_capital(&mut self, id: u32) {
        let best = self.best_k(&self.st.states[id as usize].provinces.clone());
        let main = self.geo.provs[best as usize].main;
        let y = self.st.year;
        let s = &mut self.st.states[id as usize];
        s.capital = main;
        s.cap_since = y;
        s.stability -= 0.20;
        s.legitimacy -= 0.15;
    }

    /// Components not connected to the capital province split off as new states ("secession").
    fn fix_exclaves(&mut self, id: u32) {
        let provs = self.st.states[id as usize].provinces.clone();
        if provs.is_empty() {
            return;
        }
        let cap_prov = self.geo.sites[self.st.states[id as usize].capital as usize].prov;
        for comp in self.components(&provs) {
            if !comp.contains(&cap_prov) {
                let nid = self.split(id, &comp);
                self.event(PKind::Secession, Scope::State, Some(nid), Some(id), Some(comp[0]), None, vec![PCause::Exclave]);
            }
        }
    }

    /// Split 'part' off 'id' as a new state (capital = its largest-K province; stability 0.55; army and
    /// positive treasury divided by population share).
    fn split(&mut self, id: u32, part: &[u32]) -> u32 {
        self.sync(id);
        let p_before = self.st.states[id as usize].p;
        let cap = self.best_k(part);
        let nid = self.make_state(part, cap, Some(id), false);
        self.sync(id);
        let share = if p_before > 0.0 { self.st.states[nid as usize].p / p_before } else { 0.0 };
        let (army, tr) = (self.st.states[id as usize].army, self.st.states[id as usize].treasury.max(0.0));
        {
            let s = &mut self.st.states[id as usize];
            s.army -= army * share;
            s.treasury -= tr * share;
        }
        let n = &mut self.st.states[nid as usize];
        n.army = army * share;
        n.treasury = tr * share;
        n.stability = 0.55;
        let y = self.st.year;
        n.cap_since = y;
        self.event(PKind::StateFounded, Scope::State, Some(nid), Some(id), Some(cap), None, vec![]);
        nid
    }

    /// Kill: alive = false, died, cause, P = army = a = 0; vassals freed; wars and treaties with it removed.
    fn kill(&mut self, id: u32, cause: DeathCause, by: Option<u32>) {
        let y = self.st.year;
        let provs = std::mem::take(&mut self.st.states[id as usize].provinces);
        for p in provs {
            if self.st.own[p as usize] == Some(id) {
                self.set_owner(p, None);
            }
        }
        let s = &mut self.st.states[id as usize];
        s.alive = false;
        s.died = Some(y);
        s.cause = Some(cause);
        s.p = 0.0;
        s.army = 0.0;
        s.a = 0.0;
        s.overlord = None;
        for v in self.st.states.iter_mut() {
            if v.overlord == Some(id) {
                v.overlord = None;
            }
        }
        self.st.wars.retain(|w| w.a != id && w.b != id);
        self.st.treaties.retain(|t| t.a != id && t.b != id);
        self.event(PKind::StateFell, Scope::State, Some(id), by, None, None, vec![]);
    }

    fn internal(&mut self, ky: u64) {
        for id in self.alive() {
            if !self.st.states[id as usize].alive {
                continue;
            }
            let e = e_state(id);
            let s = &self.st.states[id as usize];
            let st = s.stability;
            if s.provinces.len() < 2 || st >= 0.28 || unit(ky, e, ch::INTERNAL) >= 0.05 + 0.7 * (0.28 - st) {
                continue;
            }
            let cap_prov = self.geo.sites[s.capital as usize].prov;
            if st < 0.12 && s.provinces.len() >= 4 {
                let ev = self.event(PKind::Collapse, Scope::State, Some(id), None, None, None, vec![PCause::Value(st)]);
                for round in 0..3u64 {
                    let pool: Vec<u32> = self.st.states[id as usize].provinces.iter().copied().filter(|p| *p != cap_prov).collect();
                    if pool.is_empty() {
                        break;
                    }
                    let seed = self.best_k(&pool);
                    let comp = self.components(&pool).into_iter().find(|c| c.contains(&seed)).unwrap_or_else(|| vec![seed]);
                    let part = if unit(ky, e, ch::HALF + 100 * round) < 0.5 { self.bfs_half(seed, &comp) } else { comp };
                    let nid = self.split(id, &part);
                    self.event(PKind::Secession, Scope::State, Some(nid), Some(id), Some(seed), None, vec![PCause::Event(ev)]);
                }
                self.st.states[id as usize].stability = 0.42;
                self.fix_exclaves(id);
            } else {
                let s = &self.st.states[id as usize];
                let alien = |p: u32| u32::from(self.geo.provs[p as usize].lang != s.language) + u32::from(self.geo.provs[p as usize].faith != s.faith);
                let mut best: Option<(u32, f64, u32)> = None;
                for p in s.provinces.iter().copied().filter(|p| *p != cap_prov) {
                    let key = (alien(p), self.geo.provs[p as usize].k);
                    if best.is_none_or(|b| (key.0, key.1) > (b.0, b.1)) {
                        best = Some((key.0, key.1, p));
                    }
                }
                let Some((al, _, seed)) = best else { continue };
                let mut part = vec![seed];
                for (q, _) in &self.geo.padj[seed as usize] {
                    if part.len() >= 3 {
                        break;
                    }
                    if *q != cap_prov && self.st.own[*q as usize] == Some(id) && alien(*q) >= al {
                        part.push(*q);
                    }
                }
                let nid = self.split(id, &part);
                self.st.states[id as usize].stability += 0.14;
                self.event(PKind::Secession, Scope::State, Some(nid), Some(id), Some(seed), None, vec![PCause::Value(f64::from(al))]);
                self.fix_exclaves(id);
            }
        }
        // unowned provinces
        for p in 0..self.geo.provs.len() as u32 {
            if self.st.own[p as usize].is_some() || self.geo.provs[p as usize].k <= 0.0 {
                continue;
            }
            let u = unit(ky, e_prov(p), ch::UNOWNED);
            if u < 0.002 {
                let id = self.make_state(&[p], p, None, true);
                self.event(PKind::StateFounded, Scope::State, Some(id), None, Some(p), None, vec![PCause::Tribal]);
            } else if u < 0.012 {
                let owners: Vec<u32> = self.geo.padj[p as usize].iter().filter_map(|(q, _)| self.st.own[*q as usize]).collect::<BTreeSet<u32>>().into_iter().collect();
                if owners.is_empty() {
                    continue;
                }
                let o = owners[pick(ky, e_prov(p), ch::ANNEX, owners.len() as u64) as usize];
                if self.st.states[o as usize].alive && self.st.states[o as usize].stability > 0.35 {
                    self.sync(o);
                    let s = &mut self.st.states[o as usize];
                    s.provinces.push(p);
                    s.provinces.sort_unstable();
                    self.set_owner(p, Some(o));
                    self.sync(o);
                    self.event(PKind::Annexation, Scope::Place, Some(o), None, Some(p), Some(self.geo.provs[p as usize].main), vec![]);
                }
            }
        }
        // unification
        let alive = self.alive();
        if !alive.is_empty() && unit(ky, E_WORLD, ch::UNIFY) < 0.20 {
            let a = alive[pick(ky, E_WORLD, ch::UNIFY_A, alive.len() as u64) as usize];
            let sa = &self.st.states[a as usize];
            let cands: Vec<u32> = self
                .neighbours(a)
                .into_iter()
                .filter(|c| {
                    let x = &self.st.states[*c as usize];
                    x.language == sa.language && !self.at_war(a, *c) && x.p < 0.5 * sa.p && x.stability < 0.55
                })
                .collect();
            if !cands.is_empty() && sa.stability > 0.45 {
                let c = cands[pick(ky, E_WORLD, ch::UNIFY_C, cands.len() as u64) as usize];
                self.absorb(a, c);
            }
        }
    }

    fn bfs_half(&self, seed: u32, comp: &[u32]) -> Vec<u32> {
        let set: BTreeSet<u32> = comp.iter().copied().collect();
        let want = comp.len().div_ceil(2);
        let mut out = vec![seed];
        let mut seen = BTreeSet::from([seed]);
        let mut q = VecDeque::from([seed]);
        while let Some(x) = q.pop_front() {
            for (y, _) in &self.geo.padj[x as usize] {
                if out.len() >= want {
                    break;
                }
                if set.contains(y) && seen.insert(*y) {
                    out.push(*y);
                    q.push_back(*y);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// Unification: 'a' absorbs 'c' (event unification; c dies "unified").
    fn absorb(&mut self, a: u32, c: u32) {
        self.sync(a);
        self.sync(c);
        let provs = std::mem::take(&mut self.st.states[c as usize].provinces);
        for p in &provs {
            self.set_owner(*p, Some(a));
        }
        let (army, tr) = (self.st.states[c as usize].army, self.st.states[c as usize].treasury);
        let s = &mut self.st.states[a as usize];
        s.provinces.extend(provs.iter().copied());
        s.provinces.sort_unstable();
        s.army += army;
        s.treasury += tr;
        self.sync(a);
        let ev = self.event(PKind::Unification, Scope::State, Some(a), Some(c), None, None, vec![]);
        self.kill(c, DeathCause::Unified, Some(a));
        let last = self.log.events.len() - 1;
        self.log.events[last].causes.push(PCause::Event(ev));
    }

    fn sync_all(&mut self, growth0: f64) {
        for id in self.alive() {
            self.sync(id);
        }
        // 8 % relaxation toward the Ks-proportional share of the state total (internal migration).
        for id in self.alive() {
            let sites = self.settlements_of(&self.st.states[id as usize].provinces);
            let tot = math::sum_neumaier(sites.iter().map(|i| self.st.t[*i as usize]));
            let ks = math::sum_neumaier(sites.iter().map(|i| self.geo.sites[*i as usize].ks));
            if ks > 0.0 {
                for i in &sites {
                    let target = tot * self.geo.sites[*i as usize].ks / ks;
                    let t = &mut self.st.t[*i as usize];
                    *t += 0.08 * (target - *t);
                }
            }
        }
        // unowned settlements grow logistically.
        for i in 0..self.geo.sites.len() {
            if self.settlement_owner(i).is_none() {
                let ks = self.geo.sites[i].ks;
                if ks > 0.0 {
                    let t = &mut self.st.t[i];
                    *t = (*t * (1.0 + growth0 * SYNC_YEARS as f64 * (1.0 - *t / ks))).max(0.0);
                }
            }
        }
        self.migrate();
        for id in self.alive() {
            self.sync(id);
            self.st.states[id as usize].famine = 0;
        }
    }

    /// \[NEW\] s04 8.7: migration between neighbouring provinces at each sync, driven by fill (people / K),
    /// famine and war: 2 % of the fill gap times the smaller capacity, at most 5 % of the source.
    fn migrate(&mut self) {
        let np = self.geo.provs.len();
        let people: Vec<f64> = (0..np).map(|p| math::sum_neumaier(self.geo.provs[p].sites.iter().map(|i| self.st.t[*i as usize]))).collect();
        let mut delta = vec![0.0f64; np];
        for p in 0..np {
            for (q, _) in &self.geo.padj[p] {
                let q = *q as usize;
                if q <= p {
                    continue;
                }
                let (kp, kq) = (self.geo.provs[p].k, self.geo.provs[q].k);
                if kp <= 0.0 || kq <= 0.0 {
                    continue;
                }
                let push = |x: usize| -> f64 {
                    let st = self.st.own[x].map(|o| &self.st.states[o as usize]);
                    let fam = st.map_or(0.0, |s| f64::from(s.famine.min(4)) * 0.1);
                    let war = st.map_or(0.0, |s| if self.wars_of(s.id) > 0 { 0.05 } else { 0.0 });
                    people[x] / kx(x, &self.geo) + fam + war
                };
                let (fp, fq) = (push(p), push(q));
                let gap = fp - fq;
                if gap.abs() < 0.15 {
                    continue;
                }
                let (src, dst) = if gap > 0.0 { (p, q) } else { (q, p) };
                let m = (0.02 * gap.abs() * kp.min(kq)).min(0.05 * people[src]);
                delta[src] -= m;
                delta[dst] += m;
            }
        }
        for p in 0..np {
            let d = delta[p];
            if d == 0.0 || people[p] <= 0.0 && d < 0.0 {
                continue;
            }
            let sites = &self.geo.provs[p].sites;
            if d < 0.0 {
                let f = ((people[p] + d) / people[p]).max(0.0);
                for i in sites {
                    self.st.t[*i as usize] *= f;
                }
            } else {
                let ks: f64 = sites.iter().map(|i| self.geo.sites[*i as usize].ks).sum();
                for i in sites {
                    let w = if ks > 0.0 { self.geo.sites[*i as usize].ks / ks } else { 1.0 / sites.len() as f64 };
                    self.st.t[*i as usize] += d * w;
                }
            }
            if d > 0.02 * people[p].max(1.0) {
                let o = self.st.own[p];
                self.event(PKind::Migration, Scope::Place, o, None, Some(p as u32), Some(self.geo.provs[p].main), vec![PCause::Value(d)]);
            }
        }
    }

    /// Province people now (T times the owner's growth factor since the last sync).
    pub fn province_people(&self, p: usize) -> f64 {
        let a = self.st.own[p].map_or(0.0, |o| self.st.states[o as usize].a);
        math::exp(a) * math::sum_neumaier(self.geo.provs[p].sites.iter().map(|i| self.st.t[*i as usize]))
    }

    /// \[NEW\] s04 8.6: the grain price index of a province from the last trade solve (1 = normal).
    pub fn grain_index(&self, p: u32) -> f64 {
        self.st.market.get(p as usize).copied().unwrap_or(1.0)
    }

    /// \[NEW\] s04 8.6 yearly grain flow over the road graph (province adjacency, edge weight = travel
    /// days). Supply = K x the owner's harvest (x 0.85 for a state at war); demand = people. TRADE_ROUNDS
    /// Jacobi rounds move TRADE_STEP x min(surplus, deficit) x exp(-days / TRADE_REACH_DAYS) x access over
    /// every edge from surplus to deficit, where access is 1 inside a state, 0.8 under a trade treaty or
    /// vassalage, 0.4 between other states or unowned land, and 0 between belligerents. Afterwards the
    /// price index is (demand / (supply + net imports))^PRICE_ELASTICITY in [PRICE_MIN, PRICE_MAX];
    /// imports add months of stock to the owner (6 months per people-year of food per person, the same
    /// scale as the ration rule of B.4) and duties on the volume moved go to the treasury. No draws.
    fn trade(&mut self, t: &Tech) {
        let np = self.geo.provs.len();
        let demand: Vec<f64> = (0..np).map(|p| self.province_people(p)).collect();
        let supply: Vec<f64> = (0..np)
            .map(|p| {
                let k = self.geo.provs[p].k.max(0.0);
                match self.st.own[p] {
                    Some(o) => k * self.st.states[o as usize].harvest * if self.wars_of(o) > 0 { 0.85 } else { 1.0 },
                    None => k,
                }
            })
            .collect();
        let access = |a: Option<u32>, b: Option<u32>| -> f64 {
            match (a, b) {
                (Some(x), Some(y)) if x == y => 1.0,
                (Some(x), Some(y)) if self.at_war(x, y) => 0.0,
                (Some(x), Some(y)) if self.has_treaty(x, y, TreatyKind::Trade) || self.related(x, y) => 0.8,
                _ => 0.4,
            }
        };
        let mut edges: Vec<(usize, usize, f64)> = Vec::new();
        for p in 0..np {
            for (q, days) in &self.geo.padj[p] {
                let q = *q as usize;
                if q > p {
                    let w = access(self.st.own[p], self.st.own[q]) * math::exp(-days.max(0.0) / TRADE_REACH_DAYS);
                    if w > 0.0 {
                        edges.push((p, q, w));
                    }
                }
            }
        }
        let (net, volume) = self.flow(&edges, &supply, &demand);
        let market: Vec<f64> = (0..np).map(|p| price_index(demand[p], supply[p] + net[p])).collect();
        // [NEW] s04 8.6 goods: salt, iron, cloth and timber move over the same edges with the same rule.
        self.st.goods = self.goods_solve(&edges, &demand);
        let mut by_state: BTreeMap<u32, (f64, f64)> = BTreeMap::new();
        for p in 0..np {
            if let Some(o) = self.st.own[p] {
                let e = by_state.entry(o).or_default();
                e.0 += net[p];
                e.1 += volume[p];
            }
        }
        for (o, (imp, vol)) in by_state {
            let s = &mut self.st.states[o as usize];
            if s.alive && s.p > 0.0 {
                s.food = (s.food + 6.0 * imp.max(0.0) / s.p).clamp(0.0, 9.0);
                s.treasury += TRADE_DUTY * t.output * 0.5 * vol;
            }
        }
        self.st.market = market;
        self.st.imports = net;
    }

    /// The Jacobi flow of the trade solve: TRADE_ROUNDS rounds over the access-weighted edges.
    /// Returns (net imports, volume moved through) per province.
    fn flow(&self, edges: &[(usize, usize, f64)], supply: &[f64], demand: &[f64]) -> (Vec<f64>, Vec<f64>) {
        let np = supply.len();
        let mut net = vec![0.0f64; np];
        let mut volume = vec![0.0f64; np];
        for _ in 0..TRADE_ROUNDS {
            let surplus: Vec<f64> = (0..np).map(|p| supply[p] + net[p] - demand[p]).collect();
            let mut d = vec![0.0f64; np];
            for (p, q, w) in edges {
                let (src, dst) = if surplus[*p] > 0.0 && surplus[*q] < 0.0 {
                    (*p, *q)
                } else if surplus[*q] > 0.0 && surplus[*p] < 0.0 {
                    (*q, *p)
                } else {
                    continue;
                };
                // Divide the source's surplus over its edges so a province never exports more than it has.
                let deg = self.geo.padj[src].len().max(1) as f64;
                let m = TRADE_STEP * w * (surplus[src] / deg).min(-surplus[dst]);
                d[src] -= m;
                d[dst] += m;
                volume[src] += m;
                volume[dst] += m;
            }
            for p in 0..np {
                net[p] += d[p];
            }
        }
        (net, volume)
    }

    /// \[NEW\] s04 8.6 goods other than grain, in GOODS order (salt, iron, cloth, timber). Per settlement
    /// (people n, urban u, rural r, resources res = [salt, iron, coal, copper]), in person-units a year:
    /// salt = 2 n res_salt; iron = 2 n res_iron (x 0.3 before the Iron tier: copper and stone tools stand
    /// in); cloth = 2.5 u + 0.6 r (weavers in towns, home spinning in villages); timber = 1.3 r. Demand is
    /// one unit per person for every good \[unverified\]. Belligerents trade none of them.
    fn goods_solve(&self, edges: &[(usize, usize, f64)], demand: &[f64]) -> Vec<[f64; GOODS]> {
        let np = self.geo.provs.len();
        let iron_ok = if self.cfg.tier >= TechTier::Iron { 1.0 } else { 0.3 };
        let mut supply = vec![[0.0f64; GOODS]; np];
        for (p, pr) in self.geo.provs.iter().enumerate() {
            let g = self.st.own[p].map_or(0.0, |o| self.st.states[o as usize].a);
            let grow = math::exp(g);
            for i in pr.sites.iter().map(|i| *i as usize) {
                let n = self.st.t.get(i).copied().unwrap_or(0.0) * grow;
                let r = self.cfg.res.get(i).copied().unwrap_or([0.5; 4]);
                let (u, ru) = self.urban_rural(i);
                let tot = (u + ru).max(1) as f64;
                let uf = u as f64 / tot;
                supply[p][0] += 2.0 * n * r[0].clamp(0.0, 1.0);
                supply[p][1] += 2.0 * n * r[1].clamp(0.0, 1.0) * iron_ok;
                supply[p][2] += n * (2.5 * uf + 0.6 * (1.0 - uf));
                supply[p][3] += n * 1.3 * (1.0 - uf);
            }
        }
        let mut out = vec![[1.0f64; GOODS]; np];
        for g in 0..GOODS {
            let s: Vec<f64> = supply.iter().map(|x| x[g]).collect();
            let (net, _) = self.flow(edges, &s, demand);
            for p in 0..np {
                out[p][g] = price_index(demand[p], s[p] + net[p]);
            }
        }
        out
    }

    /// \[NEW\] s04 8.6: the price index of a good (GOODS order: salt, iron, cloth, timber) in a province.
    pub fn goods_index(&self, p: u32) -> [f64; GOODS] {
        self.st.goods.get(p as usize).copied().unwrap_or([1.0; GOODS])
    }

    fn faction_drift(&mut self) {
        let y = self.st.year;
        for id in self.alive() {
            let k = self.key(("fac", id, y));
            let s = &mut self.st.states[id as usize];
            let st = s.stability;
            for (i, f) in s.factions.iter_mut().enumerate() {
                f.loyalty = clamp01(f.loyalty + 0.1 * (st - 0.5) + 0.04 * normal(k, i as u64, ch::FACTION));
            }
        }
    }

    // ------------------------------------------------------------ kin

    /// The dynasty of a state as a kin graph (s04 8.3 \[NEW\]): every figure that ever ruled or was an heir
    /// of it, with parent edges; person ids are figure ids.
    pub fn dynasty(&self, state: u32) -> KinGraph {
        let mut f = Family::default();
        for x in self.st.figures.iter().filter(|x| x.state == state) {
            f.people.insert(PersonId(u64::from(x.id)), KinNode { sex: Some(x.sex), virtual_: false });
            if let Some(p) = x.parent {
                f.parent.push((PersonId(u64::from(p)), PersonId(u64::from(x.id))));
            }
        }
        KinGraph::build(&f)
    }

    // ------------------------------------------------------------ checks

    /// Invariants of s04 6 (polity) as messages; empty = valid.
    pub fn validate(&self) -> Vec<String> {
        let mut v = Vec::new();
        for s in &self.st.states {
            if !s.alive && !s.provinces.is_empty() {
                v.push(format!("dead state {} holds provinces", s.id));
            }
            if s.alive {
                if s.provinces.is_empty() {
                    v.push(format!("alive state {} has no province", s.id));
                }
                for p in &s.provinces {
                    if self.st.own[*p as usize] != Some(s.id) {
                        v.push(format!("province {p} of state {} is owned by {:?}", s.id, self.st.own[*p as usize]));
                    }
                }
                if !s.provinces.contains(&self.geo.sites[s.capital as usize].prov) {
                    v.push(format!("capital of state {} is outside it", s.id));
                }
                if !(0.0..=1.0).contains(&s.stability) || s.p < 0.0 || s.army < 0.0 || !s.p.is_finite() {
                    v.push(format!("state {} out of range: stability {} people {} army {}", s.id, s.stability, s.p, s.army));
                }
                let sites = self.settlements_of(&s.provinces);
                let sum: u64 = sites.iter().map(|i| self.pop(*i as usize)).sum();
                let tol = 10f64.max(0.002 * s.p) + 2.0 * sites.len() as f64;
                if (sum as f64 - s.p).abs() > tol {
                    v.push(format!("state {}: settlements {} vs P {}", s.id, sum, s.p));
                }
            }
        }
        for (p, o) in self.st.own.iter().enumerate() {
            if let Some(o) = o {
                let s = &self.st.states[*o as usize];
                if !s.alive || s.provinces.binary_search(&(p as u32)).is_err() {
                    v.push(format!("own[{p}] = {o} disagrees with the state"));
                }
            }
        }
        for i in 0..self.geo.sites.len() {
            let (u, r) = self.urban_rural(i);
            if u > self.tech().max_city || u + r != self.pop(i) {
                v.push(format!("settlement {i}: urban {u} rural {r}"));
            }
        }
        for w in &self.st.wars {
            if !self.st.states[w.a as usize].alive || !self.st.states[w.b as usize].alive {
                v.push(format!("war {}-{} involves a dead state", w.a, w.b));
            }
        }
        v
    }

    /// Fingerprint of the state (journals excluded).
    pub fn fingerprint(&self) -> we_core::canon::Hash128 {
        let b = we_core::canon::to_canon_bytes(&(&self.cfg, &self.st)).unwrap_or_default();
        we_core::canon::hash128(&b)
    }
}

fn kx(x: usize, g: &PolityGeo) -> f64 {
    g.provs[x].k.max(1e-9)
}

/// Index drawn from weights with one uniform.
fn weighted(w: &[f64], u: f64) -> usize {
    let tot: f64 = w.iter().sum();
    let mut acc = 0.0;
    for (i, x) in w.iter().enumerate() {
        acc += x / tot;
        if u < acc {
            return i;
        }
    }
    w.len() - 1
}

/// The language-neutral name generator of s04 B.1 (make_name): per language seed 9 of 22 onsets, 4 of 10
/// vowels, 5 of 13 codas; 2, 2 or 3 syllables; codas after every syllable but the first, after the first
/// with p 0.3; capitalised. Used only by `PolityWorld` for the names in its cards. They differ from the names
/// of the political map (`NameService`) and are not covered by `NameService::generator_hash`, so they must not
/// be stored or shown (ARCHITECTURE.md 10.2; OPEN in requests/we-society.md).
pub fn make_name(seed: u64, lang: u32, part: &str, id: u64) -> String {
    const ONSETS: [&str; 22] = ["b", "d", "g", "k", "l", "m", "n", "r", "s", "t", "v", "z", "h", "sh", "kh", "th", "br", "dr", "kr", "tr", "ly", "ny"];
    const VOWELS: [&str; 10] = ["a", "e", "i", "o", "u", "ai", "ei", "ia", "ou", "ae"];
    const CODAS: [&str; 13] = ["", "", "", "n", "r", "l", "s", "m", "th", "k", "sk", "nd", "rt"];
    let kl = rngx::key(seed, DOM_POLITY, ("lang", lang));
    let choose = |n: usize, m: usize, c: u64| -> Vec<usize> {
        let mut idx: Vec<usize> = (0..n).collect();
        for i in 0..m {
            let j = i + pick(kl, c, i as u64, (n - i) as u64) as usize;
            idx.swap(i, j);
        }
        idx.truncate(m);
        idx
    };
    let (on, vo, co) = (choose(22, 9, 1), choose(10, 4, 2), choose(13, 5, 3));
    let k = rngx::key(seed, DOM_POLITY, ("name", lang, part, id));
    let syl = [2, 2, 3][pick(k, 0, 0, 3) as usize];
    let mut s = String::new();
    for i in 0..syl {
        s.push_str(ONSETS[on[pick(k, 1, i, 9) as usize]]);
        s.push_str(VOWELS[vo[pick(k, 2, i, 4) as usize]]);
        if i > 0 || unit(k, 3, i) < 0.3 {
            s.push_str(CODAS[co[pick(k, 4, i, 5) as usize]]);
        }
    }
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => s,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::geo::tests::geo;

    pub(crate) fn sim(tier: TechTier) -> PolitySim {
        let (s, g) = geo(tier);
        let cfg = SimConfig::new(&g, &s, &Species::human(), 5);
        PolitySim::genesis(Arc::new(g), cfg, 1000)
    }

    #[test]
    fn genesis_is_valid_and_deterministic() {
        let a = sim(TechTier::Medieval);
        assert!(a.validate().is_empty(), "{:?}", a.validate());
        assert!(!a.alive().is_empty());
        let b = sim(TechTier::Medieval);
        assert_eq!(a.fingerprint(), b.fingerprint());
        // Neolithic keeps fewer capitals and leaves land unowned.
        let n = sim(TechTier::Neolithic);
        assert!(n.validate().is_empty());
        assert!(n.st.own.iter().any(|o| o.is_none()));
    }

    #[test]
    fn three_centuries_keep_the_invariants_and_things_happen() {
        let mut s = sim(TechTier::Medieval);
        let f0 = s.fingerprint();
        let mut kinds: BTreeMap<PKind, usize> = BTreeMap::new();
        for _ in 0..300 {
            s.step();
            let v = s.validate();
            assert!(v.is_empty(), "year {}: {:?}", s.st.year, &v[..v.len().min(5)]);
        }
        assert_ne!(f0, s.fingerprint());
        for e in &s.log.events {
            *kinds.entry(e.kind).or_default() += 1;
            assert!(e.day < 365);
        }
        for k in [PKind::WarDeclared, PKind::Peace, PKind::Succession, PKind::ProvinceLost, PKind::Alliance, PKind::TradeTreaty, PKind::Epidemic] {
            assert!(kinds.get(&k).copied().unwrap_or(0) > 0, "no {k:?}: {kinds:?}");
        }
        // ledgers have one row per lived year.
        for (id, (first, rows)) in &s.log.ledger {
            let st = s.state(*id).unwrap();
            let end = st.died.map_or(s.st.year, |d| d + 1);
            assert_eq!(rows.len() as i64, end - first, "state {id}");
        }
        // sum over settlements == world population; the population stays sane.
        let world: u64 = s.world_population();
        assert!(world > 0);
        // determinism over a long run
        let mut t = sim(TechTier::Medieval);
        t.run_to(s.st.year);
        assert_eq!(s.fingerprint(), t.fingerprint());
        assert_eq!(s.log, t.log);
    }

    #[test]
    fn exact_settlement_sums_and_urban_caps() {
        let mut s = sim(TechTier::Iron);
        s.run_to(1077);
        for st in s.st.states.iter().filter(|x| x.alive) {
            let sites = s.settlements_of(&st.provinces);
            let sum: u64 = sites.iter().map(|i| s.pop(*i as usize)).sum();
            assert!((sum as f64 - st.p).abs() <= 10f64.max(0.002 * st.p) + 2.0 * sites.len() as f64);
        }
        let unowned: u64 = (0..s.geo.sites.len()).filter(|i| s.settlement_owner(*i).is_none()).map(|i| s.pop(i)).sum();
        let owned: u64 = (0..s.geo.sites.len()).filter(|i| s.settlement_owner(*i).is_some()).map(|i| s.pop(i)).sum();
        assert_eq!(owned + unowned, s.world_population());
    }

    #[test]
    fn decisions_act() {
        let mut s = sim(TechTier::Medieval);
        let a = s.alive()[0];
        let nb = s.neighbours(a);
        assert!(!nb.is_empty());
        let b = nb[0];
        s.inject(a, Decision::SetTax { rate: 0.01 });
        s.inject(a, Decision::DeclareWar { target: b });
        s.step();
        assert!(s.at_war(a, b) || !s.state(b).unwrap().alive || s.log.events.iter().any(|e| e.kind == PKind::Peace && e.state == Some(a)));
        assert!(s.log.events.iter().any(|e| e.kind == PKind::TaxChange && e.causes.contains(&PCause::Decision)));
        if s.at_war(a, b) {
            s.inject(a, Decision::MakePeace { target: b });
            s.step();
            assert!(!s.at_war(a, b));
            assert!(s.has_treaty(a, b, TreatyKind::Truce));
        }
    }

    // ---- Ports of the Python regression cases (sim/society/tests/test_polity_fixes.py, "Dynamics").

    /// test_wars_end_with_a_record: a war between two living states never vanishes without a peace event.
    /// Also the war-tick regression: every war present at the start of a tick is ticked (its score moves),
    /// even when a conquest inside the tick drops wars listed before it; and wars kill people
    /// (test_war_kills_people).
    #[test]
    fn py_wars_end_with_a_record_every_war_is_ticked_and_wars_kill() {
        let mut s = sim(TechTier::Medieval);
        let (mut vanished, mut ticked, mut dead) = (0, 0usize, 0.0f64);
        for _ in 0..200 {
            let before = s.st.wars.clone();
            if !before.is_empty() {
                let (ky, t) = (s.year_key(), *s.tech());
                let mut c = s.clone();
                let pop = c.world_population() as f64;
                c.war_ticks(ky, &t);
                dead += pop - c.world_population() as f64;
                for w in &before {
                    if let Some(n) = c.st.wars.iter().find(|n| (n.a, n.b, n.start) == (w.a, w.b, w.start)) {
                        assert_ne!(n.score, w.score, "war {}-{} was not ticked in {}", w.a, w.b, s.st.year);
                        ticked += 1;
                    }
                }
            }
            let from = s.log.events.len();
            s.step();
            for w in &before {
                let (a, b) = (w.a, w.b);
                if s.st.wars.iter().any(|n| (n.a, n.b) == (a, b)) || !(s.st.states[a as usize].alive && s.st.states[b as usize].alive) {
                    continue;
                }
                let peace = s.log.events[from..].iter().any(|e| e.kind == PKind::Peace && ((e.state, e.other) == (Some(a), Some(b)) || (e.state, e.other) == (Some(b), Some(a))));
                vanished += usize::from(!peace);
            }
        }
        assert_eq!(vanished, 0);
        assert!(ticked > 0 && dead > 0.0, "ticked {ticked}, dead {dead}");
    }

    /// test_secession_conserves_army_and_treasury.
    #[test]
    fn py_secession_conserves_army_and_treasury() {
        let mut s = sim(TechTier::Medieval);
        s.run_to(1010);
        let sid = s.alive().into_iter().max_by_key(|x| (s.st.states[*x as usize].provinces.len(), *x)).unwrap();
        s.st.states[sid as usize].treasury = 1000.0;
        let cap_p = s.geo.sites[s.st.states[sid as usize].capital as usize].prov;
        let Some(part) = s.st.states[sid as usize].provinces.iter().copied().find(|p| *p != cap_p) else { return };
        let (army, money) = (s.st.states[sid as usize].army, s.st.states[sid as usize].treasury);
        let nid = s.split(sid, &[part]);
        let (o, n) = (&s.st.states[sid as usize], &s.st.states[nid as usize]);
        assert!((o.army + n.army - army).abs() <= 1e-6 * army.max(1.0));
        assert!((o.treasury + n.treasury - money).abs() <= 1e-6 * money);
        assert!(s.validate().is_empty(), "{:?}", s.validate());
    }

    /// test_new_capital_grows_gradually.
    #[test]
    fn py_new_capital_grows_gradually() {
        let mut s = sim(TechTier::Medieval);
        s.run_to(1010);
        let sid = s.alive().into_iter().max_by_key(|x| (s.st.states[*x as usize].provinces.len(), *x)).unwrap();
        let cap_p = s.geo.sites[s.st.states[sid as usize].capital as usize].prov;
        let Some(other) = s.st.states[sid as usize].provinces.iter().copied().find(|p| *p != cap_p) else { return };
        let city = s.geo.provs[other as usize].main;
        let before = s.urban_rural(city as usize).0;
        let y = s.st.year;
        s.st.states[sid as usize].capital = city;
        s.st.states[sid as usize].cap_since = y;
        assert_eq!(s.urban_rural(city as usize).0, before);
        s.st.year += CAPITAL_RAMP_YEARS;
        assert!(s.urban_rural(city as usize).0 > before);
    }

    #[test]
    fn from_owners_splits_exclaves_and_keeps_people() {
        let (sf, g) = geo(TechTier::Medieval);
        let cfg = SimConfig::new(&g, &sf, &Species::human(), 5);
        let n = g.provs.len();
        // two labels in a checker pattern: almost every label is disconnected.
        let owners: Vec<Option<u32>> = (0..n).map(|p| Some((p % 2) as u32)).collect();
        let people: Vec<f64> = g.sites.iter().map(|s| s.ks * 0.5).collect();
        let s = PolitySim::from_owners(Arc::new(g), cfg, 500, &owners, &BTreeMap::new(), Some(&people));
        assert!(s.validate().is_empty(), "{:?}", s.validate());
        for st in s.st.states.iter().filter(|x| x.alive) {
            assert_eq!(s.components(&st.provinces).len(), 1);
        }
        let tot: f64 = people.iter().sum();
        assert!((s.world_population() as f64 - tot).abs() <= people.len() as f64);
    }

    #[test]
    fn dynasties_form_a_kin_graph() {
        let mut s = sim(TechTier::Medieval);
        s.run_to(1150);
        let id = s.st.states.iter().filter(|x| x.alive).max_by_key(|x| x.ruler.seq).unwrap().id;
        let g = s.dynasty(id);
        assert!(!g.is_empty());
        // every heir is a child of its ruler.
        let st = s.state(id).unwrap();
        for h in &st.ruler.heirs {
            assert_eq!(s.st.figures[*h as usize].parent, Some(st.ruler.fig));
            assert_eq!(g.parents_of(PersonId(u64::from(*h))), vec![PersonId(u64::from(st.ruler.fig))]);
        }
        assert!(s.log.events.iter().any(|e| e.kind == PKind::HouseChange));
    }

    /// Five centuries (genesis 1000 -> 1500) at three tiers keep the s04 polity invariants (was a
    /// print-only `probe`).
    #[test]
    fn five_centuries_at_three_tiers_keep_the_polity_invariants() {
        for tier in [TechTier::Neolithic, TechTier::Medieval, TechTier::Modern] {
            let mut s = sim(tier);
            assert!(!s.alive().is_empty(), "{tier:?}: no state at genesis");
            s.run_to(1500);
            assert_eq!(s.st.year, 1500, "{tier:?}");
            let v = s.validate();
            assert!(v.is_empty(), "{tier:?}: {:?}", &v[..v.len().min(5)]);
            let world = s.world_population();
            assert!(world > 0, "{tier:?}: the world died out");
            assert!(!s.alive().is_empty(), "{tier:?}: no state left");
            for st in s.st.states.iter().filter(|x| x.alive) {
                // A treasury may go negative (s04 B.4: "If treasury < 0: army *= 0.97 ..."), but stays finite.
                assert!(st.treasury.is_finite(), "{tier:?}: state {} treasury {}", st.id, st.treasury);
                for (what, x) in [("army", st.army), ("people", st.p), ("stability", st.stability)] {
                    assert!(x.is_finite() && x >= 0.0, "{tier:?}: state {} {what} {x}", st.id);
                }
            }
            for (p, o) in s.st.own.iter().enumerate() {
                if let Some(o) = o {
                    assert!(s.state(*o).is_some_and(|x| x.alive), "{tier:?}: province {p} owned by dead state {o}");
                }
            }
            for w in &s.st.wars {
                assert!(w.start <= s.st.year && w.score.is_finite(), "{tier:?}: war {w:?}");
                assert!(s.state(w.a).is_some_and(|x| x.alive) && s.state(w.b).is_some_and(|x| x.alive), "{tier:?}: war of a dead state {w:?}");
                assert!(
                    s.log.events.iter().any(|e| e.kind == PKind::WarDeclared && e.year == w.start && e.state == Some(w.a) && e.other == Some(w.b)),
                    "{tier:?}: war {w:?} has no declaration in the log"
                );
            }
            let mut kinds: BTreeMap<PKind, usize> = BTreeMap::new();
            for e in &s.log.events {
                *kinds.entry(e.kind).or_default() += 1;
                assert!(e.year <= 1500 && e.day < 365, "{tier:?}: {e:?}");
            }
            assert!(kinds.values().sum::<usize>() > 0, "{tier:?}: nothing happened in 500 years");
            assert!(kinds.get(&PKind::WarDeclared).copied().unwrap_or(0) > 0, "{tier:?}: no war in 500 years: {kinds:?}");
        }
    }

    #[test]
    fn goods_prices_follow_resources() {
        let mut s = sim(TechTier::Medieval);
        s.run_to(1020);
        let np = s.geo.provs.len();
        assert_eq!(s.st.goods.len(), np);
        assert!(s.st.goods.iter().all(|g| g.iter().all(|m| (PRICE_MIN..=PRICE_MAX).contains(m))));
        let t = *s.tech();
        let (mut poor, mut rich) = (s.clone(), s.clone());
        for r in poor.cfg.res.iter_mut() {
            r[0] = 0.02;
        }
        for r in rich.cfg.res.iter_mut() {
            r[0] = 0.98;
        }
        poor.trade(&t);
        rich.trade(&t);
        let mean = |x: &PolitySim, g: usize| (0..np as u32).map(|p| x.goods_index(p)[g]).sum::<f64>() / np as f64;
        assert!(mean(&poor, 0) > mean(&rich, 0), "salt {} vs {}", mean(&poor, 0), mean(&rich, 0));
        // Other goods do not depend on salt deposits.
        assert!((mean(&poor, 2) - mean(&rich, 2)).abs() < 1e-12);
        // Same seed, same prices.
        let mut again = sim(TechTier::Medieval);
        again.run_to(1020);
        assert_eq!(again.st.goods, s.st.goods);
        // Cards follow the index.
        let w = crate::world::PolityWorld::new(poor.clone());
        let w2 = crate::world::PolityWorld::new(rich.clone());
        let site = poor.state(poor.alive()[0]).unwrap().capital;
        let (a, b) = (w.settlement(site).unwrap().card.prices.salt, w2.settlement(site).unwrap().card.prices.salt);
        assert!(a > b, "salt price {a} vs {b}");
    }

    #[test]
    fn trade_prices_react_to_famine_and_war_and_treasuries_are_capped() {
        let mut s = sim(TechTier::Medieval);
        s.run_to(1040);
        let np = s.geo.provs.len();
        assert_eq!(s.st.market.len(), np);
        assert!(s.st.market.iter().all(|m| (PRICE_MIN..=PRICE_MAX).contains(m)));
        // Trade only moves food: net imports sum to zero.
        let net: f64 = s.st.imports.iter().sum();
        let gross: f64 = s.st.imports.iter().map(|x| x.abs()).sum();
        assert!(net.abs() <= 1e-6 * gross.max(1.0), "net {net} of {gross}");
        assert!(gross > 0.0, "some grain moves");
        // A failed harvest in one state raises its prices against a normal year.
        let a = s.alive()[0];
        let mut bad = s.clone();
        bad.st.states[a as usize].harvest = 0.5;
        let t = *bad.tech();
        let mut good = s.clone();
        good.st.states[a as usize].harvest = 1.0;
        bad.trade(&t);
        good.trade(&t);
        let provs = s.state(a).unwrap().provinces.clone();
        let mean = |x: &PolitySim| provs.iter().map(|p| x.grain_index(*p)).sum::<f64>() / provs.len() as f64;
        assert!(mean(&bad) > mean(&good), "famine prices {} vs {}", mean(&bad), mean(&good));
        // No grain crosses a front: at war with every neighbour, a state trades only with itself. Unowned
        // land still trades, so the check needs a state without unowned neighbours.
        let sealed = s.alive().into_iter().find(|x| {
            let pv = &s.state(*x).unwrap().provinces;
            !s.neighbours(*x).is_empty() && pv.iter().all(|p| s.geo.padj[*p as usize].iter().all(|(q, _)| s.st.own[*q as usize].is_some()))
        });
        if let Some(x) = sealed {
            let mut w = s.clone();
            w.st.treaties.clear();
            for b in w.neighbours(x) {
                w.st.wars.push(War { a: x, b, start: w.st.year, score: 0.0 });
            }
            w.trade(&t);
            let pv = w.state(x).unwrap().provinces.clone();
            let inflow: f64 = pv.iter().map(|p| w.st.imports[*p as usize]).sum();
            let vol: f64 = w.st.imports.iter().map(|v| v.abs()).sum();
            assert!(inflow.abs() <= 1e-9 * vol.max(1.0), "grain crossed a front: {inflow}");
        }
        // Treasuries never exceed TREASURY_YEARS of income (plus this year's duties).
        s.run_to(1300);
        for st in s.st.states.iter().filter(|x| x.alive && x.last_tax > 0.0) {
            assert!(st.treasury <= TREASURY_YEARS * st.last_tax * 1.5 + 1.0, "state {} treasury {} income {}", st.id, st.treasury, st.last_tax);
        }
        // Settlement cards see the market.
        let w = crate::world::PolityWorld::new(s.clone());
        let site = s.state(s.alive()[0]).unwrap().capital;
        assert!(w.settlement(site).unwrap().card.prices.grain > 0.0);
        let sc = w.state_card(s.alive()[0]).unwrap();
        assert!(!sc.currency_name.is_empty());
    }

    #[test]
    fn make_name_is_stable() {
        let a = make_name(7, 1, "state", 3);
        assert_eq!(a, make_name(7, 1, "state", 3));
        assert!(a.chars().next().unwrap().is_uppercase());
        assert!(a.len() >= 3);
    }
}
