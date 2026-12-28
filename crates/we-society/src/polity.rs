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

/// s04 B.1 POLITY_VERSION (2) + 1 for the continuous Rust variant + 1 for the days, months and seasons of
/// the planet (`SimConfig`) and events stamped with a share of the year + 1 for the input of a year from outside
/// (`PolityYearInput`) and a grain trade that takes from the store of the seller.
pub const POLITY_VERSION: u32 = 5;
/// The polity year (C4) is an accounting unit of 365 standard days on every planet, like its 12 accounting
/// months where the sky gives no calendar. The planet's days, months and seasons are laid over it.
pub const POLITY_YEAR_STD_DAYS: f64 = 365.0;
pub const ACCOUNT_MONTHS: u32 = 12;
/// Tilt above which a planet has seasons, degrees (the rule of the weather model).
pub const SEASON_MIN_TILT_DEG: f64 = 3.0;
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
pub const TRAITS: [&str; 12] = [
    "cautious", "bold", "greedy", "pious", "cruel", "just", "vain", "patient", "shrewd", "loyal",
    "sickly", "learned",
];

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
    pub const ALL: [Gov; 7] = [
        Gov::Chiefdom,
        Gov::Monarchy,
        Gov::Theocracy,
        Gov::Oligarchy,
        Gov::Republic,
        Gov::Junta,
        Gov::Confederation,
    ];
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
    pub const ALL: [FactionKind; 6] = [
        FactionKind::Court,
        FactionKind::Landholders,
        FactionKind::Clergy,
        FactionKind::Merchants,
        FactionKind::Army,
        FactionKind::Commons,
    ];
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

pub use we_contracts::polity::{PCause, PEvent, PKind, Scope};
pub use we_contracts::polity::{PolityYearInput, ProvinceInput, StateInput, WarInput};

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

pub use we_contracts::polity::LedgerRow;

/// Controller decisions (s04 4 "controller hooks" \[NEW\]): an external controller injects them for a state
/// before 'step'; absent decisions the built-in rules act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    DeclareWar {
        target: u32,
    },
    OfferTreaty {
        target: u32,
        kind: TreatyKind,
        years: u32,
    },
    SetTax {
        rate: f64,
    },
    NameHeir {
        figure: u32,
    },
    MakePeace {
        target: u32,
    },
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
    /// Local days of the planet in one polity year (standard days where the sun stands still).
    pub days_per_year: f64,
    /// Years of the planet in one polity year.
    pub planet_years_per_year: f64,
    /// The polity year whose start is the epoch of the sky.
    pub season_origin: Year,
    /// Last northern spring equinox at or before the epoch, in years of the planet (<= 0).
    pub equinox_offset_years: f64,
    /// Months in one polity year: the calendar months of the planet that fit into it.
    pub months: u32,
    /// The planet has seasons: a sky, a tilt and a sun that is not locked.
    pub seasons: bool,
}

impl SimConfig {
    /// `origin_year`: the polity year that starts at the epoch of the planet's sky (the year the world starts in).
    pub fn new(
        geo: &PolityGeo,
        s: &Surface,
        sp: &Species,
        seed: u64,
        origin_year: Year,
    ) -> SimConfig {
        let cal = s.calendar;
        let locked = cal.is_some_and(|c| c.tidally_locked);
        let planet_years_per_year = POLITY_YEAR_STD_DAYS / s.year_days;
        SimConfig {
            seed,
            tier: geo.tier,
            lifespan_y: sp.lifespan_y.max(2.0),
            maturity_y: sp.maturity_y.clamp(0.5, sp.lifespan_y.max(2.0) - 0.5),
            comm: comm_factor(sp.communication),
            fire: sp.fire_possible(s.o2_bar),
            radius_km: s.radius_km,
            pos: geo.sites.iter().map(|x| s.xyz[x.cell as usize]).collect(),
            lat: geo.sites.iter().map(|x| s.lat[x.cell as usize]).collect(),
            res: geo
                .sites
                .iter()
                .map(|x| {
                    let c = x.cell as usize;
                    [s.salt[c], s.iron[c], s.coal[c], s.copper[c]]
                })
                .collect(),
            res_more: geo
                .sites
                .iter()
                .map(|x| {
                    let c = x.cell as usize;
                    [s.tin[c], s.fertile[c], s.fresh[c]]
                })
                .collect(),
            days_per_year: if locked {
                POLITY_YEAR_STD_DAYS
            } else {
                POLITY_YEAR_STD_DAYS * 24.0 / s.solar_day_h
            },
            planet_years_per_year,
            season_origin: origin_year,
            equinox_offset_years: cal
                .map_or(0.0, |c| c.equinox_offset_s / (s.year_days * 86_400.0)),
            months: cal.map_or(ACCOUNT_MONTHS, |c| {
                (math::round_half_even(f64::from(c.months) * planet_years_per_year) as u32).max(1)
            }),
            // A tilt above 90 degrees is a backward spin with the same seasons as its supplement.
            seasons: cal.is_some_and(|c| {
                !c.tidally_locked
                    && c.obliquity_deg.min(180.0 - c.obliquity_deg) > SEASON_MIN_TILT_DEG
            }),
        }
    }

    /// Local days that begin in one polity year, the last one cut by its end.
    pub fn local_days(&self) -> u32 {
        ((self.days_per_year - 1e-9).ceil() as u32).max(1)
    }

    /// Share of the planet's year since its northern spring equinox, 0..1, at the share 'frac' of a polity
    /// year; None on a planet without seasons.
    pub fn season_phase(&self, year: Year, frac: f64) -> Option<f64> {
        self.seasons.then(|| {
            (((year - self.season_origin) as f64 + frac) * self.planet_years_per_year
                - self.equinox_offset_years)
                .rem_euclid(1.0)
        })
    }

    /// Months of one year of the planet.
    pub fn season_months(&self) -> f64 {
        f64::from(self.months) / self.planet_years_per_year
    }

    /// Months from the start of a polity year to its first harvest; None on a planet without seasons.
    pub fn harvest_month(&self, year: Year, north: bool) -> Option<f64> {
        self.season_phase(year, 0.0)
            .map(|p| (crate::card::harvest_phase(north) - p).rem_euclid(1.0) * self.season_months())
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
    /// \[NEW\] per province, people moved in or out or starved by the weather, against the undisturbed history.
    pub moved: Vec<f64>,
    /// \[NEW\] per province, the share kept after the dead of cataclysms.
    pub lost: Vec<f64>,
    /// \[NEW\] per province, harvest against that of its state in the last step (unowned: against the usual one).
    pub yields: Vec<f64>,
    /// \[NEW\] what the next step takes from outside; empty after it.
    pub input: PolityYearInput,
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
            st: PolityState {
                version: POLITY_VERSION,
                year,
                states: vec![],
                wars: vec![],
                treaties: vec![],
                own: vec![None; np],
                t: vec![0.0; ns],
                figures: vec![],
                next_house: 0,
                decisions: BTreeMap::new(),
                market: vec![1.0; np],
                imports: vec![0.0; np],
                goods: vec![[1.0; GOODS]; np],
                moved: vec![1.0; np],
                lost: vec![1.0; np],
                yields: vec![1.0; np],
                input: PolityYearInput::default(),
            },
            log: Journal {
                events: vec![],
                own_log: (0..np).map(|_| vec![(year, None)]).collect(),
                ledger: BTreeMap::new(),
            },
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
        let mut rank: Vec<(f64, u32)> = geo
            .provs
            .iter()
            .enumerate()
            .filter(|(_, p)| p.k > 0.0)
            .map(|(i, p)| (p.k * (0.4 + unit(kg, e_prov(i as u32), 1)), i as u32))
            .collect();
        rank.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut picked: Vec<u32> = Vec::new();
        for (_, p) in &rank {
            let m = geo.provs[*p as usize].main as usize;
            if picked
                .iter()
                .all(|q| sim.gc_km(m, geo.provs[*q as usize].main as usize) >= 0.8 * t.reach_km)
            {
                picked.push(*p);
            }
        }
        let keep = ((rank.len() as f64 * GENESIS_SHARE[sim.cfg.tier.index().min(6)]).ceil()
            as usize)
            .max(1)
            .min(picked.len());
        picked.truncate(keep);
        let sources: Vec<(u32, u32)> = picked
            .iter()
            .enumerate()
            .map(|(i, p)| (*p, i as u32))
            .collect();
        let (_, label, _) =
            crate::geo::dijkstra(geo.provs.len(), &sources, reach_days, &|p,
                                                                          out: &mut Vec<
                (u32, f64),
            >| {
                out.extend(geo.padj[p].iter().copied())
            });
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
                sim.event(
                    PKind::StateFounded,
                    Scope::State,
                    Some(id),
                    None,
                    Some(picked[i]),
                    None,
                    vec![],
                );
            }
        }
        sim
    }

    /// Start from an ownership map (for example the part A history at the same year): 'owners[p]' is any
    /// label (states are made per distinct label, capital = the largest-K province of the label unless
    /// 'capitals' names one); 'people' (per settlement) seeds T, else genesis T.
    pub fn from_owners(
        geo: Arc<PolityGeo>,
        cfg: SimConfig,
        year: Year,
        owners: &[Option<u32>],
        capitals: &BTreeMap<u32, u32>,
        people: Option<&[f64]>,
    ) -> PolitySim {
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
                let cap = want
                    .filter(|c| comp.contains(c))
                    .unwrap_or_else(|| sim.best_k(&comp));
                let id = sim.make_state(&comp, cap, None, true);
                sim.st.states[id as usize].cap_since = year - CAPITAL_RAMP_YEARS;
                sim.event(
                    PKind::StateFounded,
                    Scope::State,
                    Some(id),
                    None,
                    Some(cap),
                    None,
                    vec![PCause::Value(f64::from(label))],
                );
            }
        }
        sim
    }
}

#[cfg(test)]
pub(crate) mod tests;

mod states_and_rulers;

mod wars_and_splits;

mod migration_and_trade;
pub use migration_and_trade::*;
