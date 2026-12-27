//! Continuous state history (s04 part A, model "proto6-2"): a yearly, province-level, fully
//! deterministic model of people, treasury and internal warfare (Turchin 2003, Historical Dynamics, ch. 7;
//! Turchin & Korotayev 2006 - attribution provisional as in the spec), epidemics (SIRS with yearly final
//! size; Kermack & McKendrick 1927), wars by a ratio contest-success function (Tullock 1980;
//! Hirshleifer 1989), unions, collapses, secessions, rulers, faith and kinship drift.
//!
//! Every draw is addressed by (yearly stream key, entity, channel): no draw depends on iteration order.
//! \[NEW\] (s04 8.2) the model steps without a fixed window and has an Emergent mode in which capacity
//! comes from the land and the tech tier instead of a scripted fill series.

use crate::rngx::{key, mix, pick, unit};
use crate::DOM_HIST;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::OnceLock;
use we_core::canon::{hash128_chain, Hash128};
use we_core::math;

pub type Year = i64;
pub const VERSION: &str = "proto6-2";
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

/// Where the overall level of population comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fill {
    /// The chronicle dictates s(t) per year from 'start' (the last value holds afterwards).
    Scripted { series: Vec<f64> },
    /// The land and the tech tier dictate capacity.
    Emergent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistInput {
    /// Province capacity in Ks / yield units.
    pub e: Vec<f64>,
    /// Sorted by neighbour: (province, days, near_km).
    pub adj: Vec<Vec<(u32, f64, f64)>>,
    pub area_km2: Vec<f64>,
    /// Per settlement: province or -1.
    pub prov_of: Vec<i32>,
    /// Per settlement: its share of the province capacity.
    pub share: Vec<f64>,
    pub kmd: f64,
    pub reach_km: [f64; 7],
    pub yields: [f64; 7],
    pub armies: [f64; 7],
    pub seed: u64,
    pub start: Year,
    pub tech0: usize,
    /// Sorted (year, tier) after start.
    pub changes: Vec<(Year, usize)>,
    pub shocks: Vec<(Year, ShockKind)>,
    pub fill: Fill,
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
}

/// Per-province state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HProv {
    pub p: f64,
    pub s: f64,
    pub w: f64,
    pub imm: f64,
    pub a_prev: f64,
    pub plague_ev: i64,
    pub fam: bool,
    pub owner: u32,
    pub coh: f64,
    pub acq: i64,
    pub fa: i64,
    pub kin: i64,
    pub tk: usize,
    pub occ: i64,
    pub front: u32,
    pub war_loss: f64,
    pub shock: f64,
    pub base: f64,
}

struct Tables {
    a_tab: Vec<f64>,
    mort: Vec<f64>,
    f0: f64,
}

fn rhs(y: [f64; 3]) -> [f64; 3] {
    let (n, s, w) = (y[0], y[1], y[2]);
    let mut t = C * w;
    t = K_MAX - t;
    let k = t.max(K_MIN);
    let mut q = n / k;
    q = 1.0 - q;
    let l = n * q;
    let mut d = [
        R0_GROWTH * l - (DELTA * n) * w,
        RHO0 * l - BETA * n,
        (A * n) * n - B * w - ALPHA * s,
    ];
    for i in 0..3 {
        if y[i] <= 0.0 && d[i] < 0.0 {
            d[i] = 0.0;
        }
    }
    d
}

/// One year of the N-S-W equations: RK4, h = 0.1, 10 sub-steps, clamped at 0.
pub fn integrate_year(mut y: [f64; 3]) -> [f64; 3] {
    let ax = |y: [f64; 3], k: [f64; 3], s: f64| [y[0] + s * k[0], y[1] + s * k[1], y[2] + s * k[2]];
    for _ in 0..RK_SUB {
        let k1 = rhs(y);
        let k2 = rhs(ax(y, k1, RK_H / 2.0));
        let k3 = rhs(ax(y, k2, RK_H / 2.0));
        let k4 = rhs(ax(y, k3, RK_H));
        for i in 0..3 {
            y[i] = (y[i] + RK_H / 6.0 * (((k1[i] + 2.0 * k2[i]) + 2.0 * k3[i]) + k4[i])).max(0.0);
        }
    }
    y
}

#[allow(clippy::approx_constant)]
fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let a_tab = (0..=1000)
            .map(|i| {
                let s = f64::from(i) / 1000.0;
                if R0 * s <= 1.0 {
                    return 0.0;
                }
                let mut a = s;
                for _ in 0..200 {
                    a = s * (1.0 - math::exp(-R0 * a));
                }
                math::round_to(a, 9)
            })
            .collect();
        // Note the truncated e literal of the reference model.
        let mort = (0..256)
            .map(|a| (RULER_A * math::powf(2.718281828, RULER_B * (f64::from(a) - 30.0))).min(0.9))
            .collect();
        let mut y = [K_MAX / 2.0, 0.0, W_INIT / 2.0];
        let mut acc = Vec::with_capacity(1000);
        for year in 1..=2000 {
            y = integrate_year(y);
            if year > 1000 {
                acc.push(y[0] / K_MAX);
            }
        }
        Tables {
            a_tab,
            mort,
            f0: math::round_to(math::sum_neumaier(acc.iter().copied()) / 1000.0, 9),
        }
    })
}

/// Mean fill of the equations on one isolated province (world-independent).
pub fn f0() -> f64 {
    tables().f0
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
    geom: Option<Geom>,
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
        ("r0_growth", R0_GROWTH),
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
        ("r0", R0),
        ("ifr", IFR),
        ("imm_loss", IMM_LOSS),
        ("seed_p", SEED_P),
        ("spread_p", SPREAD_P),
        ("hops", HOPS as f64),
        ("a_min", A_MIN),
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
        ("kin_shift", KIN_SHIFT),
        ("kin_kinds", KIN_KINDS as f64),
        ("law_risk", LAW_RISK),
        ("level_risk", LEVEL_RISK),
        ("tech_spread", TECH_SPREAD),
        ("shock_loss", SHOCK_LOSS),
        ("faiths0", FAITHS0 as f64),
        ("copy_every", COPY_EVERY as f64),
        ("copies", COPIES as f64),
        ("civ_base", CIV_BASE),
    ]
    .into_iter()
    .collect()
}

/// Entries of the Python PARAMS dict that steer only the numpy rounding of the reference model (s04 A.1);
/// the Rust model does not read them, they enter params_hash only.
pub mod par_py {
    pub const CSS_K: i64 = 2;
    pub const A_NODES: i64 = 1001;
    pub const A_ROUND: i64 = 9;
    pub const DEC_ROUND: i64 = 12;
    pub const F0_ROUND: i64 = 9;
    pub const F0_SKIP: i64 = 1000;
    pub const F0_YEARS: i64 = 2000;
}

/// A number of the Python PARAMS dict: int or float (json.dumps writes them differently).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum PyNum {
    Int(i64),
    Float(f64),
}

/// The Python PARAMS dict (s04 A.1) under its own names, with its int / float types.
pub fn params_py() -> BTreeMap<&'static str, PyNum> {
    use par_py::*;
    use PyNum::{Float as F, Int as I};
    [
        ("r0", F(R0_GROWTH)),
        ("rho0", F(RHO0)),
        ("c", F(C)),
        ("a", F(A)),
        ("k_max", F(K_MAX)),
        ("b", F(B)),
        ("beta", F(BETA)),
        ("delta", F(DELTA)),
        ("alpha", F(ALPHA)),
        ("K_min", F(K_MIN)),
        ("rk_h", F(RK_H)),
        ("rk_sub", I(RK_SUB as i64)),
        ("w_init", F(W_INIT)),
        ("R0", F(R0)),
        ("ifr", F(IFR)),
        ("imm_loss", F(IMM_LOSS)),
        ("seed_p", F(SEED_P)),
        ("spread_p", F(SPREAD_P)),
        ("hops", I(HOPS as i64)),
        ("A_min", F(A_MIN)),
        ("w_ref", F(W_REF)),
        ("bankrupt_mult", F(BANKRUPT_MULT)),
        ("def_bonus", F(DEF_BONUS)),
        ("css_k", I(CSS_K)),
        ("war_p", F(WAR_P)),
        ("peace_p", F(PEACE_P)),
        ("war_cost", F(WAR_COST)),
        ("war_dead", F(WAR_DEAD)),
        ("war_dead_mult", I(WAR_DEAD_MULT as i64)),
        ("war_dead_cap", F(WAR_DEAD_CAP)),
        ("size_free", I(SIZE_FREE as i64)),
        ("size_pen", F(SIZE_PEN)),
        ("truce_min", I(TRUCE_MIN)),
        ("truce_max", I(TRUCE_MAX)),
        ("coh_new", F(COH_NEW)),
        ("coh_union", F(COH_UNION)),
        ("coh_home", F(COH_HOME)),
        ("coh_rate", F(COH_RATE)),
        ("faith_pen", F(FAITH_PEN)),
        ("union_p", F(UNION_P)),
        ("sec_below", F(SEC_BELOW)),
        ("sec_p", F(SEC_P)),
        ("w_coll", F(W_COLL)),
        ("coll_p", F(COLL_P)),
        ("coll_coh", F(COLL_COH)),
        ("kin_crisis_w", F(KIN_CRISIS_W)),
        ("ruler_a", F(RULER_A)),
        ("ruler_b", F(RULER_B)),
        ("convert", F(CONVERT)),
        ("schism", F(SCHISM)),
        ("kin_shift", F(KIN_SHIFT)),
        ("kin_kinds", I(KIN_KINDS)),
        ("law_risk", F(LAW_RISK)),
        ("level_risk", F(LEVEL_RISK)),
        ("tech_spread", F(TECH_SPREAD)),
        ("shock_loss", F(SHOCK_LOSS)),
        ("faiths0", I(FAITHS0 as i64)),
        ("copy_every", I(COPY_EVERY)),
        ("copies", I(COPIES as i64)),
        ("civ_base", F(CIV_BASE)),
        ("A_nodes", I(A_NODES)),
        ("A_round", I(A_ROUND)),
        ("dec_round", I(DEC_ROUND)),
        ("f0_round", I(F0_ROUND)),
        ("f0_skip", I(F0_SKIP)),
        ("f0_years", I(F0_YEARS)),
    ]
    .into_iter()
    .collect()
}

/// Python's `repr(float)` (shortest round trip; exponent form when the decimal point is at or below -4 or
/// above 16 digits, exponent with a sign and at least two digits; integral values keep ".0").
pub fn py_float_repr(x: f64) -> String {
    if x == 0.0 {
        return if x.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    let sci = format!("{:e}", x.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let decpt = exp.parse::<i32>().unwrap_or(0) + 1;
    let n = digits.len() as i32;
    let body = if decpt > -4 && decpt <= 16 {
        if decpt <= 0 {
            format!("0.{}{}", "0".repeat((-decpt) as usize), digits)
        } else if decpt >= n {
            format!("{}{}.0", digits, "0".repeat((decpt - n) as usize))
        } else {
            format!(
                "{}.{}",
                &digits[..decpt as usize],
                &digits[decpt as usize..]
            )
        }
    } else {
        let e = decpt - 1;
        let frac = if n > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        format!(
            "{}{}e{}{:02}",
            &digits[..1],
            frac,
            if e < 0 { '-' } else { '+' },
            e.abs()
        )
    };
    if x < 0.0 {
        format!("-{body}")
    } else {
        body
    }
}

/// Python `json.dumps(PARAMS, sort_keys=True)` (default separators ", " and ": ").
pub fn params_py_json() -> String {
    let rows: Vec<String> = params_py()
        .into_iter()
        .map(|(k, v)| match v {
            PyNum::Int(i) => format!("\"{k}\": {i}"),
            PyNum::Float(f) => format!("\"{k}\": {}", py_float_repr(f)),
        })
        .collect();
    format!("{{{}}}", rows.join(", "))
}

/// params_hash (s04 A.1): BLAKE2b-64 of VERSION + json.dumps(PARAMS, sort_keys=True), 16 hex digits; equal to
/// the Python reference value.
pub fn params_hash() -> String {
    format!(
        "{:016x}",
        we_core::canon::blake2b64(format!("{VERSION}{}", params_py_json()).as_bytes())
    )
}

#[derive(Clone, Debug, PartialEq)]
struct Geom {
    dkm: Vec<Vec<f64>>,
    /// Reach distance Dr\[c\]\[q\].
    dr: Vec<Vec<f64>>,
    m: Vec<u32>,
    cum: Vec<Vec<f64>>,
}

fn build_geom(inp: &HistInput) -> Geom {
    let n = inp.e.len();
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
    Geom { dkm: d, dr, m, cum }
}

/// Synthetic inputs for tests and benches (the Python ring14 / grid fixtures).
pub mod fixtures;

#[cfg(test)]
mod tests;

mod demo;

mod politics;
