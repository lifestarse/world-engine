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
pub mod par {
    pub const R0_GROWTH: f64 = 0.015;
    pub const RHO0: f64 = 1.0;
    pub const C: f64 = 2.0;
    pub const A: f64 = 0.01;
    pub const K_MAX: f64 = 3.0;
    pub const B: f64 = 0.05;
    pub const BETA: f64 = 0.25;
    pub const DELTA: f64 = 0.1;
    pub const ALPHA: f64 = 0.1;
    pub const K_MIN: f64 = 0.1;
    pub const RK_H: f64 = 0.1;
    pub const RK_SUB: usize = 10;
    pub const W_INIT: f64 = 0.5;
    pub const R0: f64 = 2.5;
    pub const IFR: f64 = 0.10;
    pub const IMM_LOSS: f64 = 0.025;
    pub const SEED_P: f64 = 0.002;
    pub const SPREAD_P: f64 = 0.5;
    pub const HOPS: u64 = 2;
    pub const A_MIN: f64 = 0.05;
    pub const W_REF: f64 = 0.5;
    pub const BANKRUPT_MULT: f64 = 0.5;
    pub const DEF_BONUS: f64 = 1.5;
    pub const WAR_P: f64 = 0.03;
    pub const PEACE_P: f64 = 0.10;
    pub const WAR_COST: f64 = 1.0;
    pub const WAR_DEAD: f64 = 0.035;
    pub const WAR_DEAD_MULT: f64 = 2.0;
    pub const WAR_DEAD_CAP: f64 = 0.5;
    pub const SIZE_FREE: f64 = 8.0;
    pub const SIZE_PEN: f64 = 0.012;
    pub const TRUCE_MIN: i64 = 4;
    pub const TRUCE_MAX: i64 = 15;
    pub const COH_NEW: f64 = 0.2;
    pub const COH_UNION: f64 = 0.5;
    pub const COH_HOME: f64 = 0.6;
    pub const COH_RATE: f64 = 0.05;
    pub const FAITH_PEN: f64 = 0.7;
    pub const UNION_P: f64 = 0.02;
    pub const SEC_BELOW: f64 = 0.35;
    pub const SEC_P: f64 = 0.04;
    pub const W_COLL: f64 = 0.25;
    pub const COLL_P: f64 = 0.10;
    pub const COLL_COH: f64 = 0.5;
    pub const KIN_CRISIS_W: f64 = 0.05;
    pub const RULER_A: f64 = 0.004;
    pub const RULER_B: f64 = 0.07;
    pub const CONVERT: f64 = 0.004;
    pub const SCHISM: f64 = 0.0002;
    pub const KIN_SHIFT: f64 = 0.001;
    pub const KIN_KINDS: i64 = 6;
    pub const LAW_RISK: f64 = 0.006;
    pub const LEVEL_RISK: f64 = 0.010;
    pub const TECH_SPREAD: f64 = 0.12;
    pub const SHOCK_LOSS: f64 = 0.10;
    pub const FAITHS0: u64 = 12;
    pub const CIV_BASE: f64 = 20.0;
    /// \[NEW, unverified\] Emergent mode: mean people = this share of the land's capacity (the same 0.62 as the
    /// urban budget of s04 B.2).
    pub const EMERGENT_FILL: f64 = 0.62;
}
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
        matches!(self, EventKind::Take | EventKind::Join | EventKind::BirthCollapse | EventKind::BirthSecession)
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
    let mut d = [R0_GROWTH * l - (DELTA * n) * w, RHO0 * l - BETA * n, (A * n) * n - B * w - ALPHA * s];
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
        let mort = (0..256).map(|a| (RULER_A * math::powf(2.718281828, RULER_B * (f64::from(a) - 30.0))).min(0.9)).collect();
        let mut y = [K_MAX / 2.0, 0.0, W_INIT / 2.0];
        let mut acc = Vec::with_capacity(1000);
        for year in 1..=2000 {
            y = integrate_year(y);
            if year > 1000 {
                acc.push(y[0] / K_MAX);
            }
        }
        Tables { a_tab, mort, f0: math::round_to(math::sum_neumaier(acc.iter().copied()) / 1000.0, 9) }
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
        ("r0_growth", R0_GROWTH), ("rho0", RHO0), ("c", C), ("a", A), ("k_max", K_MAX), ("b", B), ("beta", BETA), ("delta", DELTA), ("alpha", ALPHA),
        ("k_min", K_MIN), ("rk_h", RK_H), ("rk_sub", RK_SUB as f64), ("w_init", W_INIT), ("r0", R0), ("ifr", IFR), ("imm_loss", IMM_LOSS), ("seed_p", SEED_P),
        ("spread_p", SPREAD_P), ("hops", HOPS as f64), ("a_min", A_MIN), ("w_ref", W_REF), ("bankrupt_mult", BANKRUPT_MULT), ("def_bonus", DEF_BONUS),
        ("war_p", WAR_P), ("peace_p", PEACE_P), ("war_cost", WAR_COST), ("war_dead", WAR_DEAD), ("war_dead_mult", WAR_DEAD_MULT), ("war_dead_cap", WAR_DEAD_CAP),
        ("size_free", SIZE_FREE), ("size_pen", SIZE_PEN), ("truce_min", TRUCE_MIN as f64), ("truce_max", TRUCE_MAX as f64), ("coh_new", COH_NEW),
        ("coh_union", COH_UNION), ("coh_home", COH_HOME), ("coh_rate", COH_RATE), ("faith_pen", FAITH_PEN), ("union_p", UNION_P), ("sec_below", SEC_BELOW),
        ("sec_p", SEC_P), ("w_coll", W_COLL), ("coll_p", COLL_P), ("coll_coh", COLL_COH), ("kin_crisis_w", KIN_CRISIS_W), ("ruler_a", RULER_A),
        ("ruler_b", RULER_B), ("convert", CONVERT), ("schism", SCHISM), ("kin_shift", KIN_SHIFT), ("kin_kinds", KIN_KINDS as f64), ("law_risk", LAW_RISK),
        ("level_risk", LEVEL_RISK), ("tech_spread", TECH_SPREAD), ("shock_loss", SHOCK_LOSS), ("faiths0", FAITHS0 as f64), ("copy_every", COPY_EVERY as f64),
        ("copies", COPIES as f64), ("civ_base", CIV_BASE),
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
        ("r0", F(R0_GROWTH)), ("rho0", F(RHO0)), ("c", F(C)), ("a", F(A)), ("k_max", F(K_MAX)), ("b", F(B)), ("beta", F(BETA)), ("delta", F(DELTA)),
        ("alpha", F(ALPHA)), ("K_min", F(K_MIN)), ("rk_h", F(RK_H)), ("rk_sub", I(RK_SUB as i64)), ("w_init", F(W_INIT)), ("R0", F(R0)), ("ifr", F(IFR)),
        ("imm_loss", F(IMM_LOSS)), ("seed_p", F(SEED_P)), ("spread_p", F(SPREAD_P)), ("hops", I(HOPS as i64)), ("A_min", F(A_MIN)), ("w_ref", F(W_REF)),
        ("bankrupt_mult", F(BANKRUPT_MULT)), ("def_bonus", F(DEF_BONUS)), ("css_k", I(CSS_K)), ("war_p", F(WAR_P)), ("peace_p", F(PEACE_P)),
        ("war_cost", F(WAR_COST)), ("war_dead", F(WAR_DEAD)), ("war_dead_mult", I(WAR_DEAD_MULT as i64)), ("war_dead_cap", F(WAR_DEAD_CAP)),
        ("size_free", I(SIZE_FREE as i64)), ("size_pen", F(SIZE_PEN)), ("truce_min", I(TRUCE_MIN)), ("truce_max", I(TRUCE_MAX)), ("coh_new", F(COH_NEW)),
        ("coh_union", F(COH_UNION)), ("coh_home", F(COH_HOME)), ("coh_rate", F(COH_RATE)), ("faith_pen", F(FAITH_PEN)), ("union_p", F(UNION_P)),
        ("sec_below", F(SEC_BELOW)), ("sec_p", F(SEC_P)), ("w_coll", F(W_COLL)), ("coll_p", F(COLL_P)), ("coll_coh", F(COLL_COH)),
        ("kin_crisis_w", F(KIN_CRISIS_W)), ("ruler_a", F(RULER_A)), ("ruler_b", F(RULER_B)), ("convert", F(CONVERT)), ("schism", F(SCHISM)),
        ("kin_shift", F(KIN_SHIFT)), ("kin_kinds", I(KIN_KINDS)), ("law_risk", F(LAW_RISK)), ("level_risk", F(LEVEL_RISK)), ("tech_spread", F(TECH_SPREAD)),
        ("shock_loss", F(SHOCK_LOSS)), ("faiths0", I(FAITHS0 as i64)), ("copy_every", I(COPY_EVERY)), ("copies", I(COPIES as i64)),
        ("civ_base", F(CIV_BASE)), ("A_nodes", I(A_NODES)), ("A_round", I(A_ROUND)), ("dec_round", I(DEC_ROUND)), ("f0_round", I(F0_ROUND)),
        ("f0_skip", I(F0_SKIP)), ("f0_years", I(F0_YEARS)),
    ]
    .into_iter()
    .collect()
}

/// Python's `repr(float)` (shortest round trip; exponent form when the decimal point is at or below -4 or
/// above 16 digits, exponent with a sign and at least two digits; integral values keep ".0").
pub fn py_float_repr(x: f64) -> String {
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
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
            format!("{}.{}", &digits[..decpt as usize], &digits[decpt as usize..])
        }
    } else {
        let e = decpt - 1;
        let frac = if n > 1 { format!(".{}", &digits[1..]) } else { String::new() };
        format!("{}{}e{}{:02}", &digits[..1], frac, if e < 0 { '-' } else { '+' }, e.abs())
    };
    if x < 0.0 { format!("-{body}") } else { body }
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
    format!("{:016x}", we_core::canon::blake2b64(format!("{VERSION}{}", params_py_json()).as_bytes()))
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

impl Hist {
    /// Initial state at year = start (A.3.2).
    pub fn new(input: HistInput) -> Hist {
        let n = input.e.len();
        let k0 = key(input.seed, DOM_HIST, ("L1", input.start, "init"));
        let mut h = Hist {
            year: input.start,
            prov: Vec::with_capacity(n),
            states: Vec::with_capacity(n.max(8) * 2),
            events: Vec::new(),
            next_house: n as i64,
            next_faith: FAITHS0 as i64,
            ci: 0,
            si: 0,
            change_at: 0,
            shock_at: 0,
            truce_blocked: 0,
            print: Hash128::ZERO,
            keep_minor: true,
            snaps: VecDeque::new(),
            geom: None,
            input,
        };
        for p in 0..n as u64 {
            let fa = (mix(k0, p, 1) % FAITHS0) as i64;
            h.prov.push(HProv {
                p: 0.0, s: 0.0, w: unit(k0, p, 4) * W_INIT, imm: 1.0 - 1.0 / R0, a_prev: 0.0, plague_ev: -1, fam: false, owner: p as u32, coh: COH_HOME,
                acq: -1, fa, kin: (mix(k0, p, 2) % KIN_KINDS as u64) as i64, tk: h.input.tech0.min(6), occ: -1, front: 0, war_loss: 0.0, shock: 0.0, base: 0.0,
            });
            h.states.push(HState {
                alive: true, cap: p as u32, faith: fa, house: p as i64, ruler_age: 20 + (mix(k0, p, 3) % 40) as i64, level: 1, law: 0, founded: h.input.start,
                ended: NOEND, founder: p as u32, p_s: 0.0, s_s: 0.0, w_s: 0.0, war_cost: 0.0, crisis: 0.0, was_zero: true, was_hi: false, last_b: -1, last_u: -1,
                war_t: -1, war_ev: -1, tr_with: -1, tr_until: 0, mem: [p as u32].into_iter().collect(), end_cause: None, parent: None,
                cap_since: h.input.start - CAP_RAMP,
            });
        }
        h.recap();
        for p in 0..n {
            let cp = h.cp(p);
            h.prov[p].p = cp * f0();
            h.states[p].p_s = h.prov[p].p;
            h.states[p].w_s = h.prov[p].w;
        }
        h
    }

    fn geom(&mut self) -> &Geom {
        if self.geom.is_none() {
            self.geom = Some(build_geom(&self.input));
        }
        self.geom.as_ref().unwrap_or_else(|| unreachable!("just built"))
    }

    /// A.3.3: base\[p\]. Scripted: tech only redistributes; Emergent: tech raises the land's capacity.
    fn recap(&mut self) {
        let inp = &self.input;
        match inp.fill {
            Fill::Scripted { .. } => {
                let se = math::sum_neumaier(inp.e.iter().copied());
                let ybar = if se == 0.0 { 1.0 } else { math::sum_neumaier(self.prov.iter().zip(&inp.e).map(|(p, e)| e * inp.yields[p.tk])) / se };
                for (p, e) in self.prov.iter_mut().zip(&inp.e) {
                    p.base = CIV_BASE * e * inp.yields[p.tk] / ybar;
                }
            }
            Fill::Emergent => {
                for (p, e) in self.prov.iter_mut().zip(&inp.e) {
                    p.base = e * inp.yields[p.tk];
                }
            }
        }
    }

    /// Carrying capacity in people this year.
    pub fn cp(&self, p: usize) -> f64 {
        match &self.input.fill {
            Fill::Scripted { series } => {
                let i = ((self.year - self.input.start).max(0) as usize).min(series.len().saturating_sub(1));
                self.prov[p].base * series.get(i).copied().unwrap_or(1e-9).max(1e-9) / f0()
            }
            Fill::Emergent => self.prov[p].base * EMERGENT_FILL / f0(),
        }
    }

    fn event(&mut self, kind: EventKind, prov: Option<u32>, state: Option<u32>, causes: Vec<Cause>) -> u32 {
        let id = self.events.len() as u32;
        self.events.push(HistEvent { id, year: self.year, kind, prov, state, causes });
        id
    }

    fn dec(&self, g: &Geom, cap: u32, q: u32) -> f64 {
        let t = self.prov[cap as usize].tk;
        math::round_to(math::exp(-g.dr[cap as usize][q as usize] / self.input.reach_km[t]), 12)
    }

    /// Advance one year (A.3.4).
    pub fn step(&mut self) {
        self.geom();
        let g = self.geom.take().unwrap_or_else(|| unreachable!("built above"));
        self.year += 1;
        let k: Vec<u64> = STREAMS.iter().map(|s| key(self.input.seed, DOM_HIST, ("L1", self.year, *s))).collect();
        self.chron(k[CHRON]);
        self.demo(k[DEMO]);
        self.kin_ruler(k[KIN]);
        self.politics(k[POL], &g);
        self.rule(k[RULE]);
        self.faith(k[FAITH]);
        self.kinship(k[KIN]);
        let mut bytes = Vec::with_capacity(self.prov.len() * 80);
        for p in &self.prov {
            for x in [p.p, p.s, p.w, p.imm, p.coh] {
                bytes.extend_from_slice(&x.to_bits().to_le_bytes());
            }
            for x in [i64::from(p.owner), p.fa, p.kin, p.occ, i64::from(p.front)] {
                bytes.extend_from_slice(&x.to_le_bytes());
            }
        }
        self.print = hash128_chain(self.print, &bytes);
        self.geom = Some(g);
        if (self.year - self.input.start).rem_euclid(COPY_EVERY) == 0 {
            if self.snaps.len() >= COPIES {
                self.snaps.pop_front();
            }
            self.snaps.push_back(self.snapshot());
        }
    }

    /// The current state as a snapshot.
    pub fn snapshot(&self) -> Snap {
        Snap {
            year: self.year,
            prov: self.prov.clone(),
            states: self.states.clone(),
            events: self.events.len(),
            next_house: self.next_house,
            next_faith: self.next_faith,
            ci: self.ci,
            si: self.si,
            change_at: self.change_at,
            shock_at: self.shock_at,
            truce_blocked: self.truce_blocked,
            print: self.print,
        }
    }

    /// Rewind to the newest kept snapshot at or before 'year' (later snapshots and events are dropped).
    /// False (and nothing changes) when no kept snapshot is that old. Running on replays identically.
    pub fn restore_to(&mut self, year: Year) -> bool {
        let Some(i) = self.snaps.iter().rposition(|s| s.year <= year) else { return false };
        let s = self.snaps[i].clone();
        self.snaps.truncate(i + 1);
        self.year = s.year;
        self.prov = s.prov;
        self.states = s.states;
        self.events.truncate(s.events);
        self.next_house = s.next_house;
        self.next_faith = s.next_faith;
        self.ci = s.ci;
        self.si = s.si;
        self.change_at = s.change_at;
        self.shock_at = s.shock_at;
        self.truce_blocked = s.truce_blocked;
        self.print = s.print;
        true
    }

    /// The A.3.10 output record at the current year (origin).
    pub fn warmup(&self) -> Warmup {
        let mut kinds = BTreeMap::new();
        for e in &self.events {
            let name = serde_json::to_value(e.kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
            let prefix = match e.kind {
                EventKind::BirthCollapse | EventKind::BirthSecession => "birth".to_string(),
                _ => name,
            };
            *kinds.entry(prefix).or_insert(0) += 1;
        }
        Warmup {
            version: VERSION.to_string(),
            params_hash: params_hash(),
            fingerprint: self.print,
            start: self.input.start,
            origin: self.year,
            owner: self.prov.iter().map(|p| p.owner).collect(),
            people: self.prov.iter().map(|p| p.p).collect(),
            states: self.states.clone(),
            events: self.events.clone(),
            kinds,
            truce_blocked: self.truce_blocked,
        }
    }

    pub fn run_to(&mut self, year: Year) {
        while self.year < year {
            self.step();
        }
    }

    fn chron(&mut self, k: u64) {
        let n = self.prov.len();
        for p in self.prov.iter_mut() {
            p.shock = 0.0;
        }
        let old: Vec<usize> = self.prov.iter().map(|p| p.tk).collect();
        let mut new = old.clone();
        let target = old.iter().copied().max().unwrap_or(0);
        let edges = self.input.adj.iter().any(|a| !a.is_empty());
        for q in 0..n {
            if old[q] < target {
                let high = self.input.adj[q].iter().any(|(p, _, _)| old[*p as usize] > old[q]);
                if !edges {
                    new[q] = target;
                } else if high && unit(k, q as u64, 2) < TECH_SPREAD {
                    new[q] = old[q] + 1;
                }
            }
        }
        while self.change_at < self.input.changes.len() && self.input.changes[self.change_at].0 <= self.year && n > 0 {
            let t = self.input.changes[self.change_at].1.min(6);
            self.change_at += 1;
            self.ci += 1;
            let p = pick(k, self.ci, 0, n as u64) as usize;
            let owner = self.prov[p].owner;
            self.event(EventKind::Tech, Some(p as u32), Some(owner), vec![Cause::Chronicle, Cause::Value(t as f64)]);
            new[p] = new[p].max(t);
        }
        while self.shock_at < self.input.shocks.len() && self.input.shocks[self.shock_at].0 <= self.year && n > 0 {
            let kind = self.input.shocks[self.shock_at].1;
            self.shock_at += 1;
            self.si += 1;
            let p = pick(k, self.si, 1, n as u64) as usize;
            let owner = self.prov[p].owner;
            self.event(if kind == ShockKind::Climate { EventKind::ShockClimate } else { EventKind::ShockMassExtinction }, Some(p as u32), Some(owner), vec![]);
            let hit: Vec<usize> = std::iter::once(p).chain(self.input.adj[p].iter().map(|x| x.0 as usize)).collect();
            for q in hit {
                self.prov[q].shock = 1.0 - (1.0 - self.prov[q].shock) * (1.0 - SHOCK_LOSS);
            }
        }
        let dirty = new != old;
        for (p, t) in self.prov.iter_mut().zip(new) {
            p.tk = p.tk.max(t);
        }
        if dirty {
            self.recap();
        }
    }

    fn demo(&mut self, k: u64) {
        let t = tables();
        let n = self.prov.len();
        let ns = self.states.len();
        let cp: Vec<f64> = (0..n).map(|p| self.cp(p)).collect();
        let wmean = |h: &Hist, f: &dyn Fn(&HProv) -> f64| {
            let (mut num, mut den) = (vec![0.0; ns], vec![0.0; ns]);
            for (p, pr) in h.prov.iter().enumerate() {
                num[pr.owner as usize] += cp[p] * f(pr);
                den[pr.owner as usize] += cp[p];
            }
            (0..ns).map(|s| num[s] / if den[s] == 0.0 { 1.0 } else { den[s] }).collect::<Vec<f64>>()
        };
        let (sm, wm) = (wmean(self, &|p| p.s), wmean(self, &|p| p.w));
        let mut nn = vec![0.0; n];
        for p in 0..n {
            let pr = &self.prov[p];
            let st = &self.states[pr.owner as usize];
            let o = pr.owner as usize;
            let y = integrate_year([K_MAX * pr.p / if cp[p] <= 0.0 { 1.0 } else { cp[p] }, (sm[o] - st.war_cost).max(0.0), wm[o] + st.crisis]);
            nn[p] = y[0] * (1.0 - pr.war_loss) * (1.0 - pr.shock);
            self.prov[p].s = y[1];
            self.prov[p].w = y[2];
        }
        // Epidemic.
        let mut aa = vec![0.0; n];
        let mut sus = vec![0.0; n];
        let mut can = vec![false; n];
        for p in 0..n {
            let pr = &mut self.prov[p];
            pr.imm *= 1.0 - IMM_LOSS;
            let s = 1.0 - pr.imm;
            let x = s * 1000.0;
            let ix = (x.floor() as usize).min(999);
            aa[p] = t.a_tab[ix] + (t.a_tab[ix + 1] - t.a_tab[ix]) * (x - ix as f64);
            sus[p] = s;
            can[p] = aa[p] >= A_MIN;
        }
        let mut wsrc: Vec<f64> = self.prov.iter().map(|p| p.a_prev).collect();
        let mut burn = vec![false; n];
        for p in 0..n {
            if can[p] && unit(k, p as u64, 0) < SEED_P {
                let owner = self.prov[p].owner;
                let ev = self.event(EventKind::Plague, Some(p as u32), Some(owner), vec![Cause::Seed, Cause::Value(sus[p]), Cause::Value(aa[p])]);
                self.prov[p].plague_ev = i64::from(ev);
                wsrc[p] += aa[p];
                burn[p] = true;
            }
        }
        for j in 0..HOPS {
            if !wsrc.iter().any(|x| *x > 0.0) {
                break;
            }
            let mut fresh = Vec::new();
            for q in 0..n {
                let wq: f64 = self.input.adj[q].iter().map(|(p, _, _)| wsrc[*p as usize]).sum();
                if !(wq > 0.0 && !burn[q] && can[q]) {
                    continue;
                }
                let est = (1.0 - 1.0 / (R0 * sus[q])).max(0.0);
                let pq = (SPREAD_P * (wq / t.a_tab[1000]) * est).min(1.0);
                if unit(k, q as u64, 1 + j) < pq {
                    fresh.push(q);
                }
            }
            if fresh.is_empty() {
                break;
            }
            for q in &fresh {
                let z = self.input.adj[*q].iter().map(|x| x.0 as usize).find(|p| wsrc[*p] > 0.0);
                let cause = match z.map(|z| self.prov[z].plague_ev) {
                    Some(e) if e >= 0 => Cause::Event(e as u32),
                    _ => Cause::Seed,
                };
                let owner = self.prov[*q].owner;
                let ev = self.event(EventKind::Plague, Some(*q as u32), Some(owner), vec![cause, Cause::Value(sus[*q]), Cause::Value(aa[*q])]);
                self.prov[*q].plague_ev = i64::from(ev);
            }
            wsrc = vec![0.0; n];
            for q in fresh {
                burn[q] = true;
                wsrc[q] = aa[q];
            }
        }
        for p in 0..n {
            let pr = &mut self.prov[p];
            if burn[p] {
                nn[p] *= 1.0 - IFR * aa[p];
                pr.imm = ((pr.imm + aa[p] * (1.0 - IFR)) / (1.0 - IFR * aa[p])).min(1.0);
            }
            pr.a_prev = if burn[p] { aa[p] } else { 0.0 };
            pr.p = nn[p] * cp[p] / K_MAX;
        }
        // Aggregates and edge events.
        let (ss, ws) = (wmean(self, &|p| p.s), wmean(self, &|p| p.w));
        let mut ps = vec![0.0; ns];
        for pr in &self.prov {
            ps[pr.owner as usize] += pr.p;
        }
        for s in 0..ns {
            if self.states[s].alive {
                self.states[s].p_s = ps[s];
                self.states[s].s_s = ss[s];
                self.states[s].w_s = ws[s];
            }
        }
        for p in 0..n {
            let owner = self.prov[p].owner;
            let kow = (K_MAX - C * self.states[owner as usize].w_s).max(K_MIN);
            let fam = nn[p] > kow;
            if fam && !self.prov[p].fam && self.keep_minor {
                self.event(EventKind::Famine, Some(p as u32), Some(owner), vec![Cause::Value(nn[p]), Cause::Value(kow)]);
            }
            self.prov[p].fam = fam;
        }
        for s in 0..ns {
            if !self.states[s].alive {
                continue;
            }
            let zero = self.states[s].s_s == 0.0;
            if zero && !self.states[s].was_zero {
                self.states[s].last_b = i64::from(self.event(EventKind::Bankrupt, None, Some(s as u32), vec![Cause::Value(0.0)]));
            }
            self.states[s].was_zero = zero;
            let hi = self.states[s].w_s >= W_COLL;
            if hi && !self.states[s].was_hi {
                let w = self.states[s].w_s;
                self.states[s].last_u = i64::from(self.event(EventKind::Unrest, None, Some(s as u32), vec![Cause::Value(w)]));
            }
            self.states[s].was_hi = hi;
        }
    }

    fn kin_ruler(&mut self, k: u64) {
        let t = tables();
        for s in 0..self.states.len() {
            self.states[s].crisis = 0.0;
            if !self.states[s].alive {
                continue;
            }
            let age = self.states[s].ruler_age + 1;
            self.states[s].ruler_age = age;
            if unit(k, s as u64, 0) < t.mort[age.clamp(0, 255) as usize] {
                let ev = self.event(EventKind::RulerDeath, None, Some(s as u32), vec![Cause::Value(age as f64)]);
                self.states[s].ruler_age = 18 + pick(k, s as u64, 2, 30) as i64;
                if (pick(k, s as u64, 1, 100) as i64) >= 70 + 20 * self.states[s].law {
                    self.states[s].house = self.next_house;
                    self.next_house += 1;
                    self.states[s].crisis = KIN_CRISIS_W;
                    self.event(EventKind::HouseChange, None, Some(s as u32), vec![Cause::Event(ev)]);
                }
            }
        }
    }

    fn truce(&self, a: u32, b: u32) -> bool {
        let t = |x: u32, y: u32| self.states[x as usize].tr_with == i64::from(y) && self.year < self.states[x as usize].tr_until;
        t(a, b) || t(b, a)
    }

    fn end_state(&mut self, sid: u32, cause: EndCause) {
        self.event(EventKind::End, None, Some(sid), vec![if cause == EndCause::Conquered { Cause::Conquered } else { Cause::Union }]);
        let year = self.year;
        let st = &mut self.states[sid as usize];
        st.alive = false;
        st.ended = year;
        st.end_cause = Some(cause);
        st.war_t = -1;
        st.war_ev = -1;
        for o in self.states.iter_mut().filter(|o| o.war_t == i64::from(sid)) {
            o.war_t = -1;
            o.war_ev = -1;
        }
    }

    fn move_prov(&mut self, q: u32, to: u32, coh: f64, acq: u32) {
        let from = self.prov[q as usize].owner;
        self.states[from as usize].mem.remove(&q);
        self.states[to as usize].mem.insert(q);
        let pr = &mut self.prov[q as usize];
        pr.owner = to;
        pr.coh = coh;
        pr.acq = i64::from(acq);
    }

    fn biggest(&self, set: impl Iterator<Item = u32>) -> Option<u32> {
        set.max_by(|a, b| self.prov[*a as usize].p.total_cmp(&self.prov[*b as usize].p).then(b.cmp(a)))
    }

    fn new_state(&mut self, p: u32, parent: u32, kind: EventKind, k: u64) -> u32 {
        let id = self.states.len() as u32;
        let house = self.next_house;
        self.next_house += 1;
        let ev = self.event(kind, Some(p), Some(id), vec![Cause::Target(parent)]);
        let len = TRUCE_MAX.min(TRUCE_MIN + ((TRUCE_MAX - TRUCE_MIN + 1) as f64 * unit(k, u64::from(id), 6)).floor() as i64);
        let par = &self.states[parent as usize];
        let st = HState {
            alive: true, cap: p, faith: self.prov[p as usize].fa, house, ruler_age: 25, level: 1, law: 0, founded: self.year, ended: NOEND, founder: p,
            p_s: 0.0, s_s: par.s_s, w_s: par.w_s, war_cost: 0.0, crisis: 0.0, was_zero: par.was_zero, was_hi: par.was_hi, last_b: -1, last_u: -1, war_t: -1,
            war_ev: -1, tr_with: i64::from(parent), tr_until: self.year + len, mem: BTreeSet::new(), end_cause: None, parent: Some(parent),
            cap_since: self.year,
        };
        self.states.push(st);
        self.move_prov(p, id, COH_HOME, ev);
        id
    }

    /// Connected components of a province set (DFS in ascending order).
    fn components(&self, set: &BTreeSet<u32>) -> Vec<Vec<u32>> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for s in set {
            if !seen.insert(*s) {
                continue;
            }
            let mut comp = vec![*s];
            let mut stack = vec![*s];
            while let Some(p) = stack.pop() {
                for (q, _, _) in &self.input.adj[p as usize] {
                    if set.contains(q) && seen.insert(*q) {
                        comp.push(*q);
                        stack.push(*q);
                    }
                }
            }
            comp.sort_unstable();
            out.push(comp);
        }
        out
    }

    fn split(&mut self, part: &[u32], parent: u32, kind: EventKind, k: u64) {
        let Some(head) = self.biggest(part.iter().copied()) else { return };
        let id = self.new_state(head, parent, kind, k);
        for q in part.iter().filter(|q| **q != head) {
            let ev = self.event(EventKind::Join, Some(*q), Some(id), vec![]);
            self.move_prov(*q, id, COH_HOME, ev);
        }
    }

    fn politics(&mut self, k: u64, g: &Geom) {
        let n = self.prov.len();
        let ns0 = self.states.len();
        // Cohesion target and armies.
        let cnt: Vec<f64> = self.states.iter().map(|s| s.mem.len() as f64).collect();
        let mut pc = vec![0.0; ns0];
        for p in 0..n {
            let o = self.prov[p].owner as usize;
            let st = &self.states[o];
            let mut t = self.dec(g, st.cap, p as u32) / (1.0 + st.w_s / W_REF);
            if self.prov[p].fa != st.faith {
                t *= FAITH_PEN;
            }
            t = (t - SIZE_PEN * (cnt[o] - SIZE_FREE).max(0.0)).max(0.0);
            let pr = &mut self.prov[p];
            pr.coh += COH_RATE * (t - pr.coh);
            pc[o] += pr.p * pr.coh * (1.0 - g.cum[p][(pr.front as usize).min(g.cum[p].len() - 1)]);
        }
        let army: Vec<f64> = (0..ns0)
            .map(|s| {
                let st = &self.states[s];
                if !st.alive {
                    return 0.0;
                }
                let a = self.input.armies[self.prov[st.cap as usize].tk] * pc[s] / (1.0 + st.w_s / W_REF);
                if st.s_s <= 0.0 { a * BANKRUPT_MULT } else { a }
            })
            .collect();
        // (a) conquest
        for s in self.states.iter_mut() {
            s.war_cost = 0.0;
        }
        for p in self.prov.iter_mut() {
            p.war_loss = 0.0;
        }
        // best[a] = (r, p, q, t, fa_decay, ft_decay)
        let mut best: BTreeMap<u32, (f64, u32, u32, u32, f64, f64)> = BTreeMap::new();
        for p in 0..n as u32 {
            let a = self.prov[p as usize].owner;
            for (q, _, near) in &self.input.adj[p as usize] {
                let t = self.prov[*q as usize].owner;
                let sa = &self.states[a as usize];
                if t == a || !(sa.war_t < 0 || sa.war_t == i64::from(t)) {
                    continue;
                }
                let occ = self.prov[*q as usize].occ;
                if !(occ < 0 || occ == i64::from(a)) {
                    continue;
                }
                if self.truce(a, t) {
                    self.truce_blocked += 1;
                    continue;
                }
                let da = g.dkm[sa.cap as usize][p as usize] + near;
                let dec_a = math::round_to(math::exp(-da / self.input.reach_km[self.prov[sa.cap as usize].tk]), 12);
                let dec_t = self.dec(g, self.states[t as usize].cap, *q);
                let r = army[a as usize] * dec_a / (army[t as usize] * dec_t * DEF_BONUS + 1e-300);
                let better = match best.get(&a) {
                    None => true,
                    Some(b) => r > b.0 || (r == b.0 && (*q, p) < (b.2, b.1)),
                };
                if better {
                    best.insert(a, (r, p, *q, t, dec_a, dec_t));
                }
            }
        }
        let mut attempts: Vec<(f64, u32, u32, u32, u32, u32)> = Vec::new();
        for a in 0..ns0 as u32 {
            let st = &self.states[a as usize];
            if !st.alive {
                continue;
            }
            let b = best.get(&a).copied();
            if st.war_t < 0 {
                let Some((r, p, q, t, dec_a, dec_t)) = b else { continue };
                if r >= 1.0 && st.s_s > 0.0 && unit(k, u64::from(a), 0) < WAR_P {
                    let ra = army[a as usize] / (army[t as usize] + 1e-300);
                    let rd = dec_a / (dec_t + 1e-300);
                    let big = |x: f64| x.max(1.0 / x.max(1e-300));
                    let main = if big(ra) >= big(rd) { Main::Army } else { Main::Distance };
                    let ev = self.event(EventKind::War, None, Some(a), vec![Cause::Ratio(r), Cause::Target(t), Cause::Main(main)]);
                    self.states[a as usize].war_t = i64::from(t);
                    self.states[a as usize].war_ev = i64::from(ev);
                    attempts.push((r, a, p, q, t, ev));
                }
            } else {
                let ev = st.war_ev.max(0) as u32;
                match b {
                    Some((r, p, q, t, _, _)) if r >= 1.0 && unit(k, u64::from(a), 2) >= PEACE_P => attempts.push((r, a, p, q, t, ev)),
                    _ => {
                        self.event(EventKind::Peace, None, Some(a), vec![Cause::Event(ev)]);
                        self.states[a as usize].war_t = -1;
                        self.states[a as usize].war_ev = -1;
                    }
                }
            }
        }
        attempts.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
        for (r, a, p, q, t, war_ev) in attempts {
            let qi = q as usize;
            if self.prov[p as usize].owner != a || self.prov[qi].owner != t || !(self.prov[qi].occ < 0 || self.prov[qi].occ == i64::from(a)) {
                continue;
            }
            let win = if r.is_finite() { r * r / (1.0 + r * r) } else { 1.0 };
            let m = g.m[qi];
            let left = m - self.prov[qi].front.min(m);
            let steps = if r.is_finite() { (r.floor() as u32).min(left) } else { left };
            for s in [a, t] {
                self.states[s as usize].war_cost += WAR_COST;
                let ps: f64 = self.states[s as usize].mem.iter().map(|x| self.prov[*x as usize].p).sum();
                let f = if ps > 0.0 { (WAR_DEAD_MULT * WAR_DEAD * army[s as usize] / ps).min(WAR_DEAD_CAP) } else { 0.0 };
                let mem: Vec<u32> = self.states[s as usize].mem.iter().copied().collect();
                for x in mem {
                    let pr = &mut self.prov[x as usize];
                    pr.war_loss = 1.0 - (1.0 - pr.war_loss) * (1.0 - f);
                }
            }
            for j in 0..u64::from(steps) {
                let u = unit(k, u64::from(a), if j == 0 { 1 } else { 16 + j });
                if u < win {
                    let f = self.prov[qi].front + 1;
                    if f >= m {
                        self.prov[qi].occ = -1;
                        self.prov[qi].front = 0;
                        self.take(a, t, q, war_ev, m);
                        break;
                    }
                    self.prov[qi].occ = i64::from(a);
                    self.prov[qi].front = f;
                } else if self.prov[qi].occ == i64::from(a) {
                    self.prov[qi].front -= 1;
                    if self.prov[qi].front == 0 {
                        self.prov[qi].occ = -1;
                    }
                }
            }
        }
        // (b) union
        let nbr_states = |h: &Hist, a: u32| -> BTreeSet<u32> {
            h.states[a as usize].mem.iter().flat_map(|p| h.input.adj[*p as usize].iter().map(|x| h.prov[x.0 as usize].owner)).filter(|o| *o != a).collect()
        };
        let mut used: BTreeSet<u32> = BTreeSet::new();
        for a in 0..ns0 as u32 {
            let sa = &self.states[a as usize];
            if !sa.alive || sa.war_t >= 0 || used.contains(&a) || unit(k, u64::from(a), 3) >= UNION_P {
                continue;
            }
            let near = nbr_states(self, a);
            let Some(b) = near.iter().copied().filter(|x| self.states[*x as usize].faith == sa.faith).max_by(|x, y| army[*x as usize].total_cmp(&army[*y as usize]).then(y.cmp(x))) else { continue };
            let threat = near.iter().copied().filter(|x| *x != b && army[*x as usize] > army[a as usize] && army[*x as usize] > army[b as usize]).max_by(|x, y| army[*x as usize].total_cmp(&army[*y as usize]).then(y.cmp(x)));
            let Some(c) = threat else { continue };
            let sb = &self.states[b as usize];
            if used.contains(&b) || !sb.alive || !(sa.p_s < sb.p_s || (sa.p_s == sb.p_s && a > b)) {
                continue;
            }
            let mut t = self.dec(g, sb.cap, sa.cap) / (1.0 + sb.w_s / W_REF);
            if self.prov[sa.cap as usize].fa != sb.faith {
                t *= FAITH_PEN;
            }
            t = (t - SIZE_PEN * ((sa.mem.len() + sb.mem.len()) as f64 - SIZE_FREE).max(0.0)).max(0.0);
            if t < SEC_BELOW {
                continue;
            }
            self.event(EventKind::Union, None, Some(b), vec![Cause::Target(c), Cause::Value(army[a as usize]), Cause::Value(army[b as usize]), Cause::Value(army[c as usize]), Cause::Target(a)]);
            let mem: Vec<u32> = self.states[a as usize].mem.iter().copied().collect();
            for q in mem {
                let ev = self.event(EventKind::Join, Some(q), Some(b), vec![]);
                self.move_prov(q, b, COH_UNION, ev);
            }
            self.end_state(a, EndCause::Union);
            used.insert(a);
            used.insert(b);
        }
        // (c) collapse
        let mut collapsed: BTreeSet<u32> = BTreeSet::new();
        for sid in 0..ns0 as u32 {
            let st = &self.states[sid as usize];
            if !(st.alive && st.s_s == 0.0 && st.w_s >= W_COLL && st.mem.len() >= 2 && unit(k, u64::from(sid), 4) < COLL_P) {
                continue;
            }
            let leave: BTreeSet<u32> = st.mem.iter().copied().filter(|p| *p != st.cap && self.prov[*p as usize].coh < COLL_COH).collect();
            if leave.is_empty() {
                continue;
            }
            let (lb, lu) = (st.last_b, st.last_u);
            self.event(EventKind::Collapse, None, Some(sid), vec![if lb >= 0 { Cause::Event(lb as u32) } else { Cause::Bankrupt }, if lu >= 0 { Cause::Event(lu as u32) } else { Cause::Unrest }]);
            for comp in self.components(&leave) {
                self.split(&comp, sid, EventKind::BirthCollapse, k);
            }
            collapsed.insert(sid);
        }
        // (d) secession
        let owner0: Vec<u32> = self.prov.iter().map(|p| p.owner).collect();
        let in_zone = |h: &Hist, p: u32| {
            let pr = &h.prov[p as usize];
            pr.coh < SEC_BELOW && h.states[owner0[p as usize] as usize].cap != p && !collapsed.contains(&owner0[p as usize])
        };
        let zone: BTreeSet<u32> = (0..n as u32).filter(|p| in_zone(self, *p)).collect();
        let mut gone: BTreeSet<u32> = BTreeSet::new();
        for q in zone.iter().copied() {
            let pr = &self.prov[q as usize];
            let risk = SEC_P * (SEC_BELOW - pr.coh) / SEC_BELOW;
            let sid = pr.owner;
            if unit(k, u64::from(q), 5) >= risk || gone.contains(&q) || sid != owner0[q as usize] || self.states[sid as usize].cap == q {
                continue;
            }
            let st = &self.states[sid as usize];
            let factors = [
                // A.3.8(d): ties broken by tuple order (value, label), labels distance < faith < size <
                // war; min_by keeps the first minimum, so the array is in label order.
                (self.dec(g, st.cap, q), Main::Distance),
                (if pr.fa != st.faith { FAITH_PEN } else { 1.0 }, Main::Faith),
                (1.0 - SIZE_PEN * (st.mem.len() as f64 - SIZE_FREE).max(0.0), Main::Size),
                (1.0 / (1.0 + st.w_s / W_REF), Main::War),
            ];
            let main = factors.iter().copied().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(Main::Distance, |x| x.1);
            let coh = pr.coh;
            self.event(EventKind::Revolt, Some(q), Some(sid), vec![Cause::Value(coh), Cause::Main(main)]);
            let same: BTreeSet<u32> = zone.iter().copied().filter(|p| owner0[*p as usize] == sid && !gone.contains(p) && self.prov[*p as usize].owner == sid && self.states[sid as usize].cap != *p).collect();
            let part = self.components(&same).into_iter().find(|c| c.contains(&q)).unwrap_or_else(|| vec![q]);
            gone.extend(part.iter().copied());
            self.split(&part, sid, EventKind::BirthSecession, k);
        }
        // (e) occupation cleanup
        for p in 0..n {
            let occ = self.prov[p].occ;
            if occ >= 0 {
                let o = &self.states[occ as usize];
                if !o.alive || o.war_t != i64::from(self.prov[p].owner) {
                    self.prov[p].occ = -1;
                    self.prov[p].front = 0;
                }
            }
        }
    }

    fn take(&mut self, a: u32, t: u32, q: u32, war_ev: u32, m: u32) {
        let ev = self.event(EventKind::Take, Some(q), Some(a), vec![Cause::Event(war_ev), Cause::Front(m)]);
        self.move_prov(q, a, COH_NEW, ev);
        if self.states[t as usize].mem.is_empty() {
            self.end_state(t, EndCause::Conquered);
        } else if self.states[t as usize].cap == q {
            if let Some(c) = self.biggest(self.states[t as usize].mem.iter().copied()) {
                self.states[t as usize].cap = c;
                self.states[t as usize].cap_since = self.year;
                self.event(EventKind::CapitalMoved, Some(c), Some(t), vec![Cause::Event(ev)]);
            }
        }
    }

    fn rule(&mut self, k: u64) {
        for s in 0..self.states.len() {
            if !self.states[s].alive {
                continue;
            }
            let u = unit(k, s as u64, 0);
            let cnt = self.states[s].mem.len();
            let want = 1 + [3, 8, 20, 50].iter().filter(|x| cnt >= **x).count() as i64;
            let level = self.states[s].level;
            if want != level && u < LEVEL_RISK {
                self.states[s].level += (want - level).signum();
                self.event(EventKind::Level, None, Some(s as u32), vec![Cause::Value(cnt as f64)]);
            } else if u > 1.0 - LAW_RISK {
                self.states[s].law = (self.states[s].law + 1) % 4;
                let w = self.states[s].w_s;
                self.event(EventKind::Law, None, Some(s as u32), vec![Cause::Value(w)]);
            }
        }
    }

    fn faith(&mut self, k: u64) {
        let old: Vec<i64> = self.prov.iter().map(|p| p.fa).collect();
        for p in 0..self.prov.len() {
            let u = unit(k, p as u64, 0);
            let deg = self.input.adj[p].len() as u64;
            let owner = self.prov[p].owner;
            if u < CONVERT && deg > 0 {
                let q = self.input.adj[p][pick(k, p as u64, 1, deg) as usize].0 as usize;
                if old[q] != old[p] {
                    self.prov[p].fa = old[q];
                    self.event(EventKind::Convert, Some(p as u32), Some(owner), vec![Cause::Target(q as u32)]);
                }
            } else if u > 1.0 - SCHISM {
                self.prov[p].fa = self.next_faith;
                self.next_faith += 1;
                self.event(EventKind::Schism, Some(p as u32), Some(owner), vec![]);
            }
        }
    }

    fn kinship(&mut self, k: u64) {
        for p in 0..self.prov.len() {
            if unit(k, p as u64, 9) < KIN_SHIFT {
                let up = (mix(k, p as u64, 10) >> 8) & 1 == 1;
                self.prov[p].kin = (self.prov[p].kin + if up { 1 } else { -1 }).rem_euclid(KIN_KINDS);
                let owner = self.prov[p].owner;
                self.event(EventKind::Kin, Some(p as u32), Some(owner), vec![Cause::Drift]);
            }
        }
    }

    /// People of every settlement: P\[prov\] * share.
    pub fn settlement_people(&self) -> Vec<f64> {
        self.input.prov_of.iter().zip(&self.input.share).map(|(p, s)| if *p >= 0 { self.prov[*p as usize].p * s } else { 0.0 }).collect()
    }

    pub fn people(&self) -> f64 {
        math::sum_neumaier(self.prov.iter().map(|p| p.p))
    }

    pub fn alive(&self) -> impl Iterator<Item = u32> + '_ {
        self.states.iter().enumerate().filter(|s| s.1.alive).map(|s| s.0 as u32)
    }

    /// A.3.11: (total, bad). Every non-founder province of a state with >= 2 provinces must point at
    /// an acquisition event for exactly (province, state).
    pub fn check_acquired(&self) -> (usize, usize) {
        let (mut total, mut bad) = (0, 0);
        for (sid, st) in self.states.iter().enumerate().filter(|s| s.1.alive && s.1.mem.len() >= 2) {
            for p in &st.mem {
                total += 1;
                let pr = &self.prov[*p as usize];
                let ok = if pr.acq < 0 {
                    st.founder == *p
                } else {
                    self.events.get(pr.acq as usize).is_some_and(|e| e.kind.is_acquisition() && e.prov == Some(*p) && e.state == Some(sid as u32))
                };
                if !ok {
                    bad += 1;
                }
            }
        }
        (total, bad)
    }

    /// Structural invariants (s04 6): ownership is a partition, capitals are owned, numbers are finite.
    pub fn errors(&self) -> Vec<String> {
        let mut e = Vec::new();
        for (p, pr) in self.prov.iter().enumerate() {
            let st = &self.states[pr.owner as usize];
            if !st.alive || !st.mem.contains(&(p as u32)) {
                e.push(format!("province {p}: owner {} dead or not listing it", pr.owner));
            }
            if !(pr.p.is_finite() && pr.p >= 0.0 && pr.s >= 0.0 && pr.w >= 0.0 && (0.0..=1.0).contains(&pr.imm) && (0.0..=1.0).contains(&pr.coh)) {
                e.push(format!("province {p}: number out of range"));
            }
        }
        let listed: usize = self.states.iter().filter(|s| s.alive).map(|s| s.mem.len()).sum();
        if listed != self.prov.len() {
            e.push(format!("{listed} provinces listed by living states, {} exist", self.prov.len()));
        }
        for (s, st) in self.states.iter().enumerate() {
            if st.alive && (st.mem.is_empty() || self.prov[st.cap as usize].owner != s as u32) {
                e.push(format!("state {s}: no provinces or foreign capital"));
            }
            if !st.alive && !st.mem.is_empty() {
                e.push(format!("state {s}: dead with provinces"));
            }
        }
        let (_, bad) = self.check_acquired();
        if bad > 0 {
            e.push(format!("{bad} provinces without a matching acquisition event"));
        }
        e
    }

    /// Histogram of event kinds.
    pub fn kinds(&self) -> BTreeMap<EventKind, usize> {
        let mut m = BTreeMap::new();
        for e in &self.events {
            *m.entry(e.kind).or_insert(0) += 1;
        }
        m
    }
}

/// Synthetic inputs for tests and benches (the Python ring14 / grid fixtures).
pub mod fixtures {
    use super::*;
    use crate::tech::TECHS;

    fn base(n: usize, adj: Vec<Vec<(u32, f64, f64)>>, seed: u64, fill: Fill) -> HistInput {
        let cap = |p: usize| 4000.0 + 900.0 * ((p * 7) % 5) as f64;
        HistInput {
            e: (0..n).map(cap).collect(),
            adj,
            area_km2: vec![40_000.0; n],
            prov_of: (0..n * 3).map(|i| (i / 3) as i32).collect(),
            share: (0..n * 3).map(|i| [0.6, 0.3, 0.1][i % 3]).collect(),
            kmd: TECHS[3].kmd,
            reach_km: std::array::from_fn(|t| TECHS[t].reach_km),
            yields: std::array::from_fn(|t| TECHS[t].yield_),
            armies: std::array::from_fn(|t| TECHS[t].army),
            seed,
            start: 0,
            tech0: 3,
            changes: Vec::new(),
            shocks: Vec::new(),
            fill,
        }
    }

    /// A ring of n provinces, 8 days and 200 km apart.
    pub fn ring(n: usize, seed: u64, fill: Fill) -> HistInput {
        let adj = (0..n)
            .map(|p| {
                let mut v = vec![(((p + n - 1) % n) as u32, 8.0, 200.0), (((p + 1) % n) as u32, 8.0, 200.0)];
                v.sort_by_key(|x| x.0);
                v.dedup_by_key(|x| x.0);
                v
            })
            .collect();
        base(n, adj, seed, fill)
    }

    /// A w x h grid, 4-neighbour.
    pub fn grid(w: usize, h: usize, seed: u64, fill: Fill) -> HistInput {
        let adj = (0..w * h)
            .map(|p| {
                let (x, y) = (p % w, p / w);
                let mut v = Vec::new();
                if y > 0 {
                    v.push((p - w) as u32);
                }
                if x > 0 {
                    v.push((p - 1) as u32);
                }
                if x + 1 < w {
                    v.push((p + 1) as u32);
                }
                if y + 1 < h {
                    v.push((p + w) as u32);
                }
                v.into_iter().map(|q| (q, 6.0, 150.0)).collect()
            })
            .collect();
        base(w * h, adj, seed, fill)
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    #[test]
    fn tables_match_the_spec() {
        let t = tables();
        assert_eq!(t.a_tab[400], 0.0);
        assert!((t.a_tab[1000] - 0.892644).abs() < 2e-6, "final size at R0 = 2.5 is {}", t.a_tab[1000]);
        assert!(t.a_tab.windows(2).all(|w| w[0] <= w[1]));
        assert!((t.mort[30] - RULER_A).abs() < 1e-15 && t.mort[255] == 0.9);
        assert!(f0() > 0.2 && f0() < 1.0, "f0 = {}", f0());
        // Zero stays zero; nothing goes negative.
        let y = integrate_year([0.0, 0.0, 0.0]);
        assert_eq!(y, [0.0, 0.0, 0.0]);
        assert!(integrate_year([2.9, 0.0, 3.0]).iter().all(|x| *x >= 0.0));
    }

    #[test]
    fn same_seed_same_history_and_invariants_hold() {
        let run = |seed: u64| {
            let mut h = Hist::new(grid(5, 4, seed, Fill::Emergent));
            for _ in 0..40 {
                for _ in 0..25 {
                    h.step();
                }
                assert_eq!(h.errors(), Vec::<String>::new(), "year {}", h.year);
            }
            h
        };
        let (a, b) = (run(4), run(4));
        assert_eq!(a.print, b.print);
        assert_eq!(a.events, b.events);
        assert_ne!(a.print, run(5).print);
        assert_eq!(a.year, 1000);
        let kinds = a.kinds();
        assert!(kinds.get(&EventKind::War).copied().unwrap_or(0) > 0, "a thousand years without a war: {kinds:?}");
        assert!(kinds.get(&EventKind::Take).copied().unwrap_or(0) > 0, "{kinds:?}");
        assert!(a.alive().count() < 20, "nobody ever conquered anybody");
        assert!(a.events.windows(2).all(|w| w[0].id + 1 == w[1].id && w[0].year <= w[1].year));
        // Emergent: people stay within the land's capacity scale.
        let cap: f64 = (0..20).map(|p| a.cp(p)).sum();
        assert!(a.people() > 0.05 * cap && a.people() < 1.2 * cap, "{} vs {cap}", a.people());
        // Settlement people add up to the province.
        let sp: f64 = a.settlement_people().iter().sum();
        assert!((sp - a.people()).abs() < 1e-6 * a.people());
    }

    #[test]
    fn saved_history_continues_identically() {
        let mut a = Hist::new(ring(14, 9, Fill::Emergent));
        a.run_to(120);
        let text = serde_json::to_string(&a).unwrap();
        let mut b: Hist = serde_json::from_str(&text).unwrap();
        a.run_to(300);
        b.run_to(300);
        assert_eq!(a.print, b.print);
        assert_eq!(a.events.len(), b.events.len());
    }

    #[test]
    fn snapshots_restore_and_replay_identically() {
        let mut a = Hist::new(ring(14, 9, Fill::Emergent));
        a.run_to(200);
        assert_eq!(a.snaps.len(), COPIES);
        assert_eq!(a.snaps.iter().map(|s| s.year).collect::<Vec<_>>(), vec![128, 160, 192]);
        let (print, events) = (a.print, a.events.clone());
        assert!(!a.restore_to(100), "older snapshots are not kept");
        assert!(a.restore_to(170));
        assert_eq!(a.year, 160);
        assert!(a.events.iter().all(|e| e.year <= 160));
        a.run_to(200);
        assert_eq!(a.print, print);
        assert_eq!(a.events, events);
        // The output record.
        let w = a.warmup();
        assert_eq!((w.version.as_str(), w.origin, w.start, w.owner.len()), (VERSION, 200, 0, 14));
        assert_eq!(w.kinds.values().sum::<usize>(), a.events.len());
        assert_eq!(w.params_hash, params_hash());
        assert_eq!(w.params_hash.len(), 16);
        // Python parity of the reference value (s04 A.1)
        assert_eq!(params_hash(), "8c7c59cef594cb8e");
        assert_eq!(params_py().len(), 66);
        for (x, s) in [(0.015, "0.015"), (2.0, "2.0"), (0.0002, "0.0002"), (1e-5, "1e-05"), (1.5e-7, "1.5e-07"), (1e16, "1e+16"), (1234.5, "1234.5"), (-0.1, "-0.1")] {
            assert_eq!(py_float_repr(x), s);
        }
        assert_eq!(params().len(), 59);
        // Capitals carry the year they were set.
        assert!(a.states.iter().filter(|s| s.alive).all(|s| s.cap_since <= a.year));
    }

    #[test]
    fn scripted_fill_dictates_the_level() {
        let series: Vec<f64> = (0..=1000).map(|y| 0.2 + 0.0006 * f64::from(y)).collect();
        let mut h = Hist::new(ring(14, 2, Fill::Scripted { series }));
        let p0 = h.people();
        h.run_to(1000);
        assert!(h.people() > 1.5 * p0, "the population follows a fourfold rise of the fill: {p0} -> {}", h.people());
        assert_eq!(h.errors(), Vec::<String>::new());
    }

    #[test]
    fn tech_changes_and_shocks_arrive() {
        let mut inp = ring(14, 3, Fill::Emergent);
        inp.changes = vec![(50, 4)];
        inp.shocks = vec![(60, ShockKind::Climate)];
        let mut h = Hist::new(inp);
        h.run_to(49);
        assert!(h.prov.iter().all(|p| p.tk == 3));
        h.run_to(60);
        assert_eq!(h.kinds()[&EventKind::Tech], 1);
        assert_eq!(h.kinds()[&EventKind::ShockClimate], 1);
        assert_eq!(h.prov.iter().filter(|p| p.shock > 0.0).count(), 3);
        h.run_to(400);
        assert!(h.prov.iter().all(|p| p.tk == 4), "tech diffuses over the ring");
    }
}
