//! Continuous state history (s04 part A): a yearly, province-level, fully deterministic model of people and of the germs of
//! every province (`crate::plague`), of who feeds the armed and whom they obey (`crate::power`, `holding`), of wars by a ratio
//! contest-success function (Tullock 1980; Hirshleifer 1989), unions, collapses, secessions, rulers, faith and kinship drift.
//! An age of machines keeps its old tables: treasury and internal warfare after Turchin 2003, Historical Dynamics, ch. 7
//! (attribution provisional as in the spec), and the army and reach of its tier.
//!
//! Every draw is addressed by (yearly stream key, entity, channel): no draw depends on iteration order.
//! \[NEW\] (s04 8.2) the model steps without a fixed window. How many live follows from food: the land of a province keeps so
//! many by the ways of its tier, and the births and deaths of a year are those of a people fed so (`crate::people`). Disorder
//! takes from the harvest and kills. No series and no table says how many there are.

use crate::plague::{self, Plague};
use crate::power::{self, Hold};
use crate::rngx::{key, mix, normal, pick, unit};
use crate::tech::TIERS;
use crate::{people, DOM_HIST};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, OnceLock};
use we_core::canon::{hash128_chain, Hash128};
use we_core::math;

pub type Year = i64;
pub const VERSION: &str = "proto8-3";
pub const WINDOW: Year = 1000;
pub const NOEND: Year = Year::MIN;

/// PARAMS of the model (s04 A.1 table; "paper" values are Turchin's, the rest the modeller's).
pub mod par;
use par::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShockKind {
    Climate,
    MassExtinction,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Plague,
    Famine,
    Bankrupt,
    Unrest,
    RulerDeath,
    HouseChange,
    War,
    Peace,
    Take,
    CapitalMoved,
    End,
    Union,
    Join,
    Collapse,
    Revolt,
    BirthCollapse,
    BirthSecession,
    Level,
    Law,
    Convert,
    Schism,
    Kin,
    Tech,
    ShockClimate,
    ShockMassExtinction,
}

impl EventKind {
    /// ACQ_KINDS.
    pub fn is_acquisition(self) -> bool {
        matches!(
            self,
            EventKind::Take
                | EventKind::Join
                | EventKind::BirthCollapse
                | EventKind::BirthSecession
        )
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Main {
    Army,
    Distance,
    War,
    Faith,
    Size,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Event(u32),
    Ratio(f64),
    Target(u32),
    Main(Main),
    Value(f64),
    Front(u32),
    Seed,
    Chronicle,
    Drift,
    Conquered,
    Union,
    Bankrupt,
    Unrest,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistEvent {
    pub id: u32,
    pub year: Year,
    pub kind: EventKind,
    pub prov: Option<u32>,
    pub state: Option<u32>,
    pub causes: Vec<Cause>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndCause {
    Conquered,
    Union,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistInput {
    /// Per province: the people its land keeps by the ways of each tier, and what a head wins there of its need where land
    /// is free.
    pub keeps: Vec<[f64; TIERS]>,
    pub most: Vec<[f64; TIERS]>,
    /// Human years that the species lives through in one (`crate::people::pace`).
    pub pace: f64,
    /// Sorted by neighbour: (province, days, near_km).
    pub adj: Vec<Vec<(u32, f64, f64)>>,
    pub area_km2: Vec<f64>,
    /// Per settlement: province or -1.
    pub prov_of: Vec<i32>,
    /// Per settlement: its share of the province capacity.
    pub share: Vec<f64>,
    pub kmd: f64,
    pub reach_km: [f64; 7],
    pub armies: [f64; 7],
    pub seed: u64,
    pub start: Year,
    pub tech0: usize,
    /// Sorted (year, tier) after start.
    pub changes: Vec<(Year, usize)>,
    pub shocks: Vec<(Year, ShockKind)>,
    /// \[NEW\] What the people of the provinces tell; None = nobody knows, and the older rule holds.
    pub told: Option<ToldFaith>,
}

/// \[NEW\] The speech and the faiths of the provinces as they were told by `crate::tales`, and how they go on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToldFaith {
    /// The language of each province.
    pub lang: Vec<u32>,
    /// Per province.
    pub faith: Vec<u32>,
    /// How many faiths there are: a faith that parts from another has its number and some times so many.
    pub faiths: u32,
    /// The year they were told in: what neighbours hear of each other is in them till then.
    pub from: Year,
    /// Per province and neighbour (as `adj`): the part of a year in which the neighbour's faith is taken over.
    pub hears: Vec<Vec<f64>>,
    /// The same for a faith of its own.
    pub parts: f64,
}

/// One state (never reused; the initial states have id == province id).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HState {
    pub alive: bool,
    pub cap: u32,
    pub faith: i64,
    pub house: i64,
    pub ruler_age: i64,
    pub level: i64,
    pub law: i64,
    pub founded: Year,
    pub ended: Year,
    pub founder: u32,
    pub p_s: f64,
    pub s_s: f64,
    pub w_s: f64,
    pub war_cost: f64,
    pub crisis: f64,
    pub was_zero: bool,
    pub was_hi: bool,
    pub last_b: i64,
    pub last_u: i64,
    pub war_t: i64,
    pub war_ev: i64,
    pub tr_with: i64,
    pub tr_until: Year,
    pub mem: BTreeSet<u32>,
    pub end_cause: Option<EndCause>,
    pub parent: Option<u32>,
    /// Year the capital was last set (founding or move); drives the s04 B.3 capital urban ramp.
    /// \[NEW\] the initial states of 'start' get start - 20, i.e. a fully grown capital (as B.4 genesis).
    #[serde(default)]
    pub cap_since: Year,
    /// \[NEW\] The year its ruler came to rule, and the ratio of forces from which this one dares a war.
    pub since: Year,
    pub dares: f64,
}

/// Per-province state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HProv {
    pub p: f64,
    pub s: f64,
    pub w: f64,
    pub plague: Plague,
    /// Its last outbreak: event and year.
    pub plague_ev: i64,
    pub plague_at: Year,
    pub fam: bool,
    pub owner: u32,
    pub coh: f64,
    pub acq: i64,
    pub fa: i64,
    /// \[NEW\] Its language; 0 where nobody knows what is spoken.
    pub speech: u32,
    pub kin: i64,
    pub tk: usize,
    pub occ: i64,
    pub front: u32,
    pub war_loss: f64,
    pub shock: f64,
    pub base: f64,
    /// \[NEW\] Its armed, their barns and its robbers.
    pub hold: Hold,
    /// \[NEW\] Months of food in the houses of its people.
    pub food: f64,
    /// \[NEW\] Who lost it last, and when.
    pub was: i64,
    pub lost_at: Year,
}

struct Tables {
    mort: Vec<f64>,
    /// People against those the land keeps: by the law of power, and in an age of machines.
    f0: [f64; 2],
    /// The armed, the barns and the robbers of a land that nobody has troubled for long.
    hold: Hold,
}

/// What disorder `w` leaves of the land, of K_MAX.
fn order(w: f64) -> f64 {
    (K_MAX - C * w).max(K_MIN)
}

/// Treasury and disorder of a year in which `n` (people, K_MAX = as many as the land keeps) hold still.
fn rhs(n: f64, [s, w]: [f64; 2]) -> [f64; 2] {
    let l = n * (1.0 - n / order(w));
    let mut d = [RHO0 * l - BETA * n, (A * n) * n - B * w - ALPHA * s];
    for (d, y) in d.iter_mut().zip([s, w]) {
        if y <= 0.0 && *d < 0.0 {
            *d = 0.0;
        }
    }
    d
}

/// One year of treasury and disorder: RK4, h = 0.1, 10 sub-steps, clamped at 0.
pub fn integrate_year(n: f64, mut y: [f64; 2]) -> [f64; 2] {
    let ax = |y: [f64; 2], k: [f64; 2], s: f64| [y[0] + s * k[0], y[1] + s * k[1]];
    for _ in 0..RK_SUB {
        let k1 = rhs(n, y);
        let k2 = rhs(n, ax(y, k1, RK_H / 2.0));
        let k3 = rhs(n, ax(y, k2, RK_H / 2.0));
        let k4 = rhs(n, ax(y, k3, RK_H));
        for i in 0..2 {
            y[i] = (y[i] + RK_H / 6.0 * (((k1[i] + 2.0 * k2[i]) + 2.0 * k3[i]) + k4[i])).max(0.0);
        }
    }
    y
}

/// \[NEW\] How many times itself a people is after a year on land that keeps `keeps` of it, under disorder `w`: fields that
/// nobody dares to till feed nobody, and disorder kills.
pub fn people_year(p: f64, keeps: f64, most: f64, w: f64, pace: f64) -> f64 {
    let fed = people::fed_on(p, keeps, most, order(w) / K_MAX);
    people::growth(fed, pace) * math::exp(-DELTA * w)
}

#[allow(clippy::approx_constant)]
fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        // Note the truncated e literal of the reference model.
        let mort = (0..256)
            .map(|a| (RULER_A * math::powf(2.718281828, RULER_B * (f64::from(a) - 30.0))).min(0.9))
            .collect();
        let (mut p, mut y) = (0.5, [0.0, W_INIT / 2.0]);
        let mut acc = Vec::with_capacity(1000);
        for year in 1..=2000 {
            let up = people_year(p, 1.0, FREE_LAND, y[1], 1.0);
            y = integrate_year(K_MAX * p, y);
            p *= up;
            if year > 1000 {
                acc.push(p);
            }
        }
        let mean = |v: &[f64]| math::round_to(math::sum_neumaier(v.iter().copied()) / 1000.0, 9);
        let machines = mean(&acc);
        acc.clear();
        let (mut p, mut hold) = (0.5, Hold::settled());
        let mut held = Vec::with_capacity(1000);
        for year in 1..=2000 {
            let won = people::fed_on(p, 1.0, FREE_LAND, hold.order());
            let y = hold.live(won, 0.0, 0.0, 0.0, 1.0);
            p *= people::growth(y.fed, 1.0) * y.spared;
            if year > 1000 {
                acc.push(p);
                held.push(hold);
            }
        }
        let of = |f: fn(&Hold) -> f64| mean(&held.iter().map(f).collect::<Vec<f64>>());
        Tables {
            mort,
            f0: [mean(&acc), machines],
            hold: Hold {
                armed: of(|h| h.armed),
                store: of(|h| h.store),
                robbers: of(|h| h.robbers),
                dues: of(|h| h.dues),
                unpaid: of(|h| h.unpaid),
                asks: 1.0,
            },
        }
    })
}

/// People of one province that nobody attacks and no plague visits, against those its land keeps, on the mean of a thousand
/// years, by the ways of a tier: its own armed and its own disorder hold it under them.
pub fn f0(tier: usize) -> f64 {
    tables().f0[usize::from(!power::holds_in(tier))]
}

/// \[NEW\] How a land stands that has long had its lord and that nobody has troubled: the mean of those years.
pub fn long_held() -> Hold {
    tables().hold
}

const STREAMS: [&str; 6] = ["demo", "politics", "rule", "faith", "kin", "chron"];
const DEMO: usize = 0;
const POL: usize = 1;
const RULE: usize = 2;
const FAITH: usize = 3;
const KIN: usize = 4;
const CHRON: usize = 5;

/// The running history.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hist {
    pub input: HistInput,
    pub year: Year,
    pub prov: Vec<HProv>,
    pub states: Vec<HState>,
    pub events: Vec<HistEvent>,
    pub next_house: i64,
    pub next_faith: i64,
    pub ci: u64,
    pub si: u64,
    pub change_at: usize,
    pub shock_at: usize,
    pub truce_blocked: u64,
    pub print: Hash128,
    /// Keep the event journal (false = only acquisition events are needed for check_acquired, but the
    /// journal is still dense; set false to drop non-structural events in very long runs).
    pub keep_minor: bool,
    /// A.3.4 step 10: the last COPIES snapshots, one every COPY_EVERY years from start. Unlike the Python
    /// model these restore (s04 8.8): 'restore_to' rewinds to one and the run replays identically.
    #[serde(default)]
    pub snaps: VecDeque<Snap>,
    #[serde(skip)]
    geom: Option<Arc<Geom>>,
    #[serde(skip)]
    living: Living,
}

/// \[NEW\] The living among the states: of those that ever were, most are dead for long, and nobody asks them every year.
#[derive(Clone, Debug, Default)]
struct Living {
    /// In the order of their numbers, of the first `seen` states.
    ids: Vec<u32>,
    seen: usize,
    /// Where each stands in `ids`; of the dead it says nothing.
    at: Vec<u32>,
}

/// It says nothing that the states do not say.
impl PartialEq for Living {
    fn eq(&self, _: &Living) -> bool {
        true
    }
}

/// One snapshot of A.3.4 step 10: everything that changes, plus the event count and the fingerprint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snap {
    pub year: Year,
    pub prov: Vec<HProv>,
    pub states: Vec<HState>,
    pub events: usize,
    pub next_house: i64,
    pub next_faith: i64,
    pub ci: u64,
    pub si: u64,
    pub change_at: usize,
    pub shock_at: usize,
    pub truce_blocked: u64,
    pub print: Hash128,
}

/// A.1 copy_every and copies: snapshot period (years) and retained count.
pub const COPY_EVERY: Year = 32;
pub const COPIES: usize = 3;
/// s04 B.3 capital urban ramp (years).
pub const CAP_RAMP: Year = 20;

/// The A.3.10 output record ("Warmup"): what a consumer of the history needs, without the inputs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Warmup {
    pub version: String,
    pub params_hash: String,
    pub fingerprint: Hash128,
    pub start: Year,
    pub origin: Year,
    pub owner: Vec<u32>,
    pub people: Vec<f64>,
    pub states: Vec<HState>,
    pub events: Vec<HistEvent>,
    /// Histogram of event kinds by the prefix of their snake-case name before the first '_'
    /// (birth_collapse and birth_secession count as "birth", as the Python "birth:..." kinds).
    pub kinds: BTreeMap<String, usize>,
    pub truce_blocked: u64,
}

/// The A.1 PARAMS table by name (sorted), the input of params_hash.
pub fn params() -> BTreeMap<&'static str, f64> {
    [
        ("free_land", FREE_LAND),
        ("rho0", RHO0),
        ("c", C),
        ("a", A),
        ("k_max", K_MAX),
        ("b", B),
        ("beta", BETA),
        ("delta", DELTA),
        ("alpha", ALPHA),
        ("k_min", K_MIN),
        ("rk_h", RK_H),
        ("rk_sub", RK_SUB as f64),
        ("w_init", W_INIT),
        ("plague_every", PLAGUE_EVERY as f64),
        ("w_ref", W_REF),
        ("bankrupt_mult", BANKRUPT_MULT),
        ("def_bonus", DEF_BONUS),
        ("war_p", WAR_P),
        ("peace_p", PEACE_P),
        ("war_cost", WAR_COST),
        ("war_dead", WAR_DEAD),
        ("war_dead_mult", WAR_DEAD_MULT),
        ("war_dead_cap", WAR_DEAD_CAP),
        ("size_free", SIZE_FREE),
        ("size_pen", SIZE_PEN),
        ("truce_min", TRUCE_MIN as f64),
        ("truce_max", TRUCE_MAX as f64),
        ("coh_new", COH_NEW),
        ("coh_union", COH_UNION),
        ("coh_home", COH_HOME),
        ("coh_rate", COH_RATE),
        ("faith_pen", FAITH_PEN),
        ("union_p", UNION_P),
        ("sec_below", SEC_BELOW),
        ("sec_p", SEC_P),
        ("w_coll", W_COLL),
        ("coll_p", COLL_P),
        ("coll_coh", COLL_COH),
        ("kin_crisis_w", KIN_CRISIS_W),
        ("ruler_a", RULER_A),
        ("ruler_b", RULER_B),
        ("convert", CONVERT),
        ("schism", SCHISM),
        ("court_speech", COURT_SPEECH),
        ("kin_shift", KIN_SHIFT),
        ("kin_kinds", KIN_KINDS as f64),
        ("law_risk", LAW_RISK),
        ("level_risk", LEVEL_RISK),
        ("tech_spread", TECH_SPREAD),
        ("shock_loss", SHOCK_LOSS),
        ("faiths0", FAITHS0 as f64),
        ("copy_every", COPY_EVERY as f64),
        ("copies", COPIES as f64),
    ]
    .into_iter()
    .collect()
}

/// BLAKE2b-64 of VERSION and the table of parameters, 16 hex digits.
pub fn params_hash() -> String {
    let table = we_core::canon::to_canon_string(&params()).unwrap_or_default();
    let power = include_str!("../data/power.json");
    format!(
        "{:016x}",
        we_core::canon::blake2b64(format!("{VERSION}{table}{power}").as_bytes())
    )
}

#[derive(Clone, Debug, PartialEq)]
struct Geom {
    dkm: Vec<Vec<f64>>,
    /// Reach distance Dr\[c\]\[q\].
    dr: Vec<Vec<f64>>,
    /// The same in days of way: days\[q\]\[c\], those who come to one place in a row.
    days: Vec<Vec<f64>>,
    /// The chance that a ruler dies within the year, by his age in years (`Hist::dies_in`).
    dies: Vec<f64>,
    m: Vec<u32>,
    cum: Vec<Vec<f64>>,
}

fn build_geom(inp: &HistInput) -> Geom {
    let n = inp.keeps.len();
    let mut d = vec![vec![f64::INFINITY; n]; n];
    for p in 0..n {
        d[p][p] = 0.0;
        for (q, w, _) in &inp.adj[p] {
            d[p][*q as usize] = d[p][*q as usize].min(w * inp.kmd);
        }
    }
    for k in 0..n {
        for i in 0..n {
            let dik = d[i][k];
            if !dik.is_finite() {
                continue;
            }
            for j in 0..n {
                let x = dik + d[k][j];
                if x < d[i][j] {
                    d[i][j] = x;
                }
            }
        }
    }
    let mut dr = d.clone();
    for c in 0..n {
        for q in 0..n {
            if c == q {
                continue;
            }
            for (p, _, near) in &inp.adj[q] {
                dr[c][q] = dr[c][q].min(d[c][*p as usize] + near);
            }
        }
    }
    let mut lists: Vec<Vec<(f64, usize)>> = vec![Vec::new(); n];
    for (i, p) in inp.prov_of.iter().enumerate() {
        if *p >= 0 {
            lists[*p as usize].push((inp.share[i], i));
        }
    }
    let mut cum = Vec::with_capacity(n);
    let mut m = Vec::with_capacity(n);
    for l in lists.iter_mut() {
        l.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut c = vec![0.0];
        for (s, _) in l.iter() {
            c.push(c[c.len() - 1] + s);
        }
        m.push((l.len() as u32).max(1));
        if c.len() < 2 {
            c.push(1.0);
        }
        cum.push(c);
    }
    let to = |q: usize| dr.iter().map(|row| row[q] / inp.kmd).collect();
    Geom {
        days: (0..n).map(to).collect(),
        dies: (0..200)
            .map(|age| holding::dies_at_pace(age, inp.pace))
            .collect(),
        dkm: d,
        dr,
        m,
        cum,
    }
}

/// Synthetic inputs for tests and benches (the Python ring14 / grid fixtures).
pub mod fixtures;

#[cfg(test)]
mod tests;

mod yearly_run;

mod holding;

mod politics;
