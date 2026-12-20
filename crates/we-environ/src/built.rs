//! Construction choice (s09 3.19, built.choose): variants of a wooden door leaf or window shutter from the
//! residents' bodies, the wood on site, the tools and fasteners. The log is as heavy as the adults can carry
//! (D = sqrt(4M/(pi rho L))); boards are split, hewn or sawn from it, divided until a board no longer holds the
//! strongest push; the leaf must be light enough to hang; nails and pegs are sized from withdrawal and shear.
//! Variants are compared on interval quantities at three comparability levels (same species and way / same
//! species / different species) and the Pareto front decides. Hours per world year come from the sourced work
//! regressions (built_hours) where they apply and from marked \[NEW\] estimates elsewhere.

use crate::built_hours::{self as bh, Stone, Worker};
use crate::materials::{self, bar_bend_n, is_wood, part_life_y, peg_double_shear_n, withdrawal_n, Exposure, FastenerLaw, NAIL_SIZES, PEG_D_M, PEG_G_MIN};
use crate::dwelling::{build_dwelling, AreaKey, DwellingClimate, HousingClass, RoofMat, WallMat, ROOM_MIN_M2};
use crate::stock::hearth_kind;
use crate::water::pk;
use we_contracts::genesis::TechTier;
use we_contracts::scales::{HearthKind, Market, PriceGood};
use we_contracts::simple::{SimpleMap, SimpleValue};
use we_core::math;
use serde::{Deserialize, Serialize};
use we_checks::body_ref::{anthro, BodyAttr};
use we_contracts::keys::{MaterialKey, PropKey};
use we_contracts::scales::{FastenerKind, LifeSource};
use we_contracts::space::{Built, BuiltChoice, BuiltFacts, BuiltResult, DoorSpec, Dropped, Fastener, Materials, OpenRange, PartSpec};
use we_core::time::JULIAN_YEAR_S;
use we_core::units::G0;

/// Adults from this age (the household norm adult_age) carry the log and hang the leaf [unverified].
pub const ADULT_AGE_Y: f64 = 16.0;
/// Carry limit as a multiple of the body's maximum force / g (Python carry.CARRY_MAX_OF_FORCE): a load on the
/// shoulders is twice what the arms hold.
pub const CARRY_MAX_OF_FORCE: f64 = 2.0;
/// Maximum force of one body, N (hold.max_force_n): grip_kg g (mass/70)^(1/3).
pub fn body_force_n(age_y: f64, kg: f64) -> f64 {
    let m = if kg > 0.0 && kg.is_finite() { kg } else { 70.0 };
    BodyAttr::GripKg.at_age(age_y) * G0 * math::powf(m / 70.0, 1.0 / 3.0)
}
/// Push of a 70 kg body on a door, N.
pub fn push_n(age_y: f64) -> f64 {
    body_force_n(age_y, 70.0)
}
/// Carry limit of a body, kg: CARRY_MAX_OF_FORCE max_force / g.
pub fn carry_limit_kg(age_y: f64, kg: f64) -> f64 {
    CARRY_MAX_OF_FORCE * body_force_n(age_y, kg) / G0
}
/// Carry limit of a 70 kg body, kg.
pub fn carry_kg(age_y: f64) -> f64 {
    carry_limit_kg(age_y, 70.0)
}
/// \[NEW\] Resident horizon when no service life is known: years until 80, at least 10 [unverified].
pub fn resident_horizon_y(ages: &[f64]) -> f64 {
    let young = ages.iter().copied().fold(f64::INFINITY, f64::min);
    if young.is_finite() {
        (80.0 - young).max(10.0)
    } else {
        30.0
    }
}

/// Diameter of the largest log the adults can carry, m: rho pi D^2/4 L = M.
pub fn log_diameter_m(mass_kg: f64, rho: f64, length_m: f64) -> Option<f64> {
    (mass_kg > 0.0 && rho > 0.0 && length_m > 0.0).then(|| math::sqrt(4.0 * mass_kg / (math::PI * rho * length_m)))
}

/// How boards are made.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// Split into 2^k sectors (wedges): t = pi D / 2^k at the bark, b = D/2.
    Split,
    /// Hewn: the square inscribed in the log, t = b = D/sqrt 2.
    Hew,
    /// Sawn: t = D/n, b = sqrt(D^2 - t^2).
    Saw,
}

/// One division of a log.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Cut {
    /// k (split), 1 (hew) or n (saw).
    pub num: u32,
    pub t_m: f64,
    pub b_m: f64,
    /// Boards of this width per log.
    pub per_log: u32,
}

/// Safety cap on the division loop (bending falls with t^2, so the loop always ends well before).
pub const MAX_DIVISIONS: u32 = 64;

impl Way {
    pub const ALL: [Way; 3] = [Way::Split, Way::Hew, Way::Saw];
    pub fn key(self) -> &'static str {
        match self {
            Way::Split => "split",
            Way::Hew => "hew",
            Way::Saw => "saw",
        }
    }
    /// Tool capabilities that allow the way (any one): split needs a chopping tool, hew a plane-class tool, saw a saw.
    pub fn needs(self) -> &'static [&'static str] {
        match self {
            Way::Split => &["chop", "split", "axe"],
            Way::Hew => &["plane", "hew", "adze"],
            Way::Saw => &["saw"],
        }
    }
    /// The first division: split from k = ceil(log2 2 pi) = 3 (the first k with t <= b), saw from n = 2.
    pub fn first(self) -> u32 {
        match self {
            Way::Split => math::log2(2.0 * math::PI).ceil() as u32,
            Way::Hew => 1,
            Way::Saw => 2,
        }
    }
    /// The cut of division 'num' of a log of diameter d.
    pub fn cut(self, d: f64, num: u32) -> Cut {
        match self {
            Way::Split => {
                let parts = math::powi(2.0, num as i32);
                Cut { num, t_m: math::PI * d / parts, b_m: d / 2.0, per_log: parts as u32 }
            }
            Way::Hew => {
                let t = d / math::SQRT_2;
                Cut { num: 1, t_m: t, b_m: t, per_log: 1 }
            }
            Way::Saw => {
                let t = d / f64::from(num);
                Cut { num, t_m: t, b_m: math::sqrt(d * d - t * t), per_log: 1 }
            }
        }
    }
    /// Whether the way has more than one division.
    pub fn divides(self) -> bool {
        self != Way::Hew
    }
    /// \[NEW\] Person-hours per m2 of new surface of the way (built_hours estimates).
    pub fn hours_m2(self) -> f64 {
        match self {
            Way::Split => bh::SPLIT_H_M2,
            Way::Hew => bh::HEW_H_M2,
            Way::Saw => bh::SAW_H_M2,
        }
    }
    /// Work name of the way (built_hours.WORKS).
    pub fn work(self) -> &'static str {
        match self {
            Way::Split => "split",
            Way::Hew => "hew_timber",
            Way::Saw => "saw",
        }
    }
}

/// Split boards are wedges: mass x [0.5, 1] (triangle b t/2 vs b t).
pub const WEDGE_MASS: f64 = 0.5;
/// Split boards are wedges: bend x [0.25, 1] (W of a triangle b t^2/24 vs b t^2/6).
pub const WEDGE_BEND: f64 = 0.25;
/// Hardness step of wood that a tool must reach (materials.json wood hard; the Python WOOD_HARD fallback).
pub const WOOD_HARD: u8 = 1;

/// An interval quantity at the three comparability levels, written "less is better" (more-better quantities
/// are negated): [0] same species and way (or fastener), [1] same species, [2] different species.
pub type Quant = [(f64, f64); 3];

/// Compared quantities (name, more is better). "buy_h" is \[NEW\]: the money of a bought leaf in labour-hours
/// (0 for own work), so a bought leaf does not win for free.
pub const QUANTITIES: [(&str, bool); 14] = [
    ("wood_kg", false),
    ("split_m2", false),
    ("saw_m2", false),
    ("hew_m2", false),
    ("nail_n", false),
    ("nail_m3", false),
    ("peg_n", false),
    ("peg_m3", false),
    ("leaf_kg", false),
    ("heat_w", false),
    ("leaf_n", true),
    ("fastener_n", true),
    ("life_y", true),
    ("buy_h", false),
];
const FAST_Q: [&str; 5] = ["nail_n", "nail_m3", "peg_n", "peg_m3", "fastener_n"];

fn same(v: f64) -> Quant {
    [(v, v); 3]
}
fn minus(q: Quant) -> Quant {
    q.map(|(lo, hi)| (-hi, -lo))
}

/// Board geometry of a variant (for the whole leaf).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Geom {
    /// Log diameter, m.
    pub d_m: f64,
    /// Board width, m.
    pub b_m: f64,
    /// Span (leaf height), m.
    pub length_m: f64,
    pub area_m2: f64,
    pub boards: u32,
    /// Share of logs on all boards (lo, hi).
    pub logs: (f64, f64),
    pub split_m2: f64,
    pub hew_m2: f64,
    pub saw_m2: f64,
}

/// One door / shutter variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoorVariant {
    pub key: String,
    pub mat: String,
    pub way: Way,
    /// Division number (k, 1 or n); 0 for a bought leaf.
    pub num: u32,
    pub thickness_m: f64,
    pub width_m: f64,
    pub height_m: f64,
    /// Leaf mass at the bark thickness, kg (an upper estimate for split wedges).
    pub leaf_kg: f64,
    pub g: f64,
    /// Bending force a board holds, N (MOR low end; upper estimate for wedges).
    pub bend_n: f64,
    pub fastener: Fastener,
    /// Wood of the pegs; None for nails.
    pub peg_wood: Option<String>,
    pub geom: Geom,
    /// Person-hours of all known and estimated works (lo, hi).
    pub work_h: (f64, f64),
    pub life_y: OpenRange,
    pub life_src: LifeSource,
    pub hours: OpenRange,
    /// Heat through the leaf at the cold month, W (thick end); None inside or with no climate.
    pub heat_w: Option<f64>,
    /// A bought leaf (market timber), not the household's own work.
    pub bought: bool,
    /// Labour-hours equal to the price of a bought leaf (0 for own work).
    pub buy_h: f64,
    /// Works whose hours are estimates, sorted.
    pub estimated: Vec<String>,
    /// The compared quantities; None = unknown for this variant.
    pub q: Vec<(String, Option<Quant>)>,
}

impl DoorVariant {
    /// The quantity 'name', if known.
    pub fn quant(&self, name: &str) -> Option<Quant> {
        self.q.iter().find(|(n, _)| n == name).and_then(|(_, q)| *q)
    }
    fn tags(&self) -> (String, String, String, String) {
        let fk = match self.fastener.kind {
            FastenerKind::Peg => "peg",
            _ => "nail",
        };
        let way = if self.bought { "bought" } else { self.way.key() };
        (
            format!("{}|{}|{}", self.mat, way, self.num),
            self.mat.clone(),
            format!("{}|{}", self.mat, way),
            format!("{}|{}|{}", self.mat, fk, self.peg_wood.as_deref().unwrap_or("")),
        )
    }
}

fn drop(dropped: &mut Vec<Dropped>, what: &str, why: &'static str) {
    if let Ok(w) = PropKey::new(what) {
        dropped.push(Dropped { what: w, why: pk(why) });
    }
}

/// The construction model of this crate.
#[derive(Copy, Clone, Debug, Default)]
pub struct EnvironBuilt;

/// \[NEW\] Craft names that mark skilled woodworkers in the settlement: their work hours are CRAFT_FACTOR of a
/// household's own.
pub const WOOD_CRAFTS: [&str; 4] = ["carpentry", "joinery", "woodwork", "carpenter"];
/// \[NEW\] Hours share of skilled craft work vs. household work [unverified, estimate].
pub const CRAFT_FACTOR: f64 = 0.5;
/// \[NEW\] Timber bought per relative price unit (grain = 1), kg [unverified].
pub const TIMBER_KG_PER_UNIT: f64 = 10.0;
/// \[NEW\] Iron nails bought per relative price unit, kg [unverified].
pub const IRON_KG_PER_UNIT: f64 = 1.0;
/// \[NEW\] Wood of a bought leaf: sawn red pine boards with nails (a common market softwood with a full row).
pub const BOUGHT_WOOD: &str = "wood_pine_red";
/// \[NEW\] Thickness of bought sawn boards, m [unverified].
pub const BOUGHT_T_M: f64 = 0.025;
/// \[NEW\] Width of bought sawn boards, m [unverified].
pub const BOUGHT_B_M: f64 = 0.15;
/// \[NEW\] Hours to hang a bought leaf (frame, hinges) [unverified, estimate].
pub const HANG_H: f64 = 2.0;
/// \[NEW\] Ledger (cross batten) a thin board is nailed into when no nail size fits (t, 2t], m.
pub const LEDGER_M: f64 = 0.05;
/// Tools that bore peg holes (drill class).
pub const PEG_TOOLS: [&str; 4] = ["drill", "auger", "bore", "gimlet"];
/// Tools that drive nails.
pub const NAIL_TOOLS: [&str; 1] = ["hammer"];
/// Tech node words that mean metal working (saw blades and nails).
pub const METAL_WORDS: [&str; 5] = ["iron", "steel", "bronze", "copper", "metal"];
/// Inside heating base for the heat-loss objective, deg C (CIBSE TM41).
pub use crate::dwelling::{HEATING_BASE_C, RSE, RSI};

/// The facts of one choice resolved into numbers.
#[derive(Clone, Debug)]
struct Site {
    exposure: Exposure,
    ages: Vec<f64>,
    workers: Vec<Worker>,
    push: f64,
    /// Log mass: the adults' carry limits summed, kg.
    log_kg: f64,
    /// Hang limit: max force / g of the strongest adult, kg.
    hang_kg: f64,
    width: f64,
    height: f64,
    woods: Vec<String>,
    caps: Vec<(String, u8)>,
    metal: bool,
    nails: bool,
    pegs: bool,
    year_ratio: f64,
    dt_k: Option<f64>,
    craft: f64,
    slope_deg: f64,
}

impl Site {
    fn has(&self, names: &[&str], hard: u8) -> bool {
        self.caps.iter().any(|(c, h)| names.contains(&c.as_str()) && *h >= hard)
    }
}

/// The tech tier the facts show: the highest tier whose key is part of a tech node (\"iron_smelting\" -> Iron);
/// none named -> Iron when iron is in reach (market), else Neolithic \[NEW\].
pub fn tier_of_facts(facts: &BuiltFacts) -> TechTier {
    let named = TechTier::ALL.iter().rev().copied().find(|t| facts.tech.iter().any(|n| n.as_str().contains(t.key())));
    named.unwrap_or_else(|| if has_market(facts) { TechTier::Iron } else { TechTier::Neolithic })
}

fn has_market(facts: &BuiltFacts) -> bool {
    matches!(facts.market, Some(Market::Weekly | Market::Major))
}

/// Metal working in reach: a metal tech node, or a market to buy blades and nails \[NEW\].
pub fn has_metal(facts: &BuiltFacts) -> bool {
    has_market(facts) || facts.tech.iter().any(|t| METAL_WORDS.iter().any(|w| t.as_str().contains(w)))
}

/// Temperature difference of the cold time, K: door_in unknown; t_cold, else t_mean when below the base.
pub fn cold_dt_k(kind: &str, c: &we_contracts::space::Climate) -> Option<f64> {
    if kind == "door_in" {
        return None;
    }
    if let Some(t) = c.t_cold_c.filter(|t| t.is_finite()) {
        return Some((HEATING_BASE_C - t).max(0.0));
    }
    c.t_mean_c.filter(|t| t.is_finite() && *t < HEATING_BASE_C).map(|t| HEATING_BASE_C - t)
}

/// One fastener option for a board: the fastener and, for pegs, the peg wood.
#[derive(Clone, Debug)]
struct FastOpt {
    f: Fastener,
    peg_wood: Option<String>,
    /// Capacity of one fastener (lo, hi), N.
    one: (f64, f64),
}

/// Rho of a wood row (lo, hi): the row's rho, else 1000 G (1 + 12/100).
fn rho_of(m: &dyn Materials, w: &str, g: f64) -> (f64, f64) {
    materials::bounds(m, w, "rho").unwrap_or_else(|| {
        let r = materials::wood_rho(g, 12.0);
        (r, r)
    })
}

/// Lambda of a wood row (lo, hi): the row's lam, else WH4 eq. 4-17 at 12 %.
fn lam_of(m: &dyn Materials, w: &str, g: f64) -> Option<(f64, f64)> {
    materials::bounds(m, w, "lam").or_else(|| materials::wood_lam(g, 12.0).map(|l| (l, l)))
}

impl EnvironBuilt {
    fn site(&self, kind: &str, facts: &BuiltFacts, dropped: &mut Vec<Dropped>) -> Option<Site> {
        let exposure = if kind == "door_in" { Exposure::Sheltered } else { Exposure::Above };
        let ages: Vec<f64> = facts.bodies.iter().map(|b| b.age_y).collect();
        if facts.bodies.is_empty() {
            drop(dropped, "bodies", "missing");
            return None;
        }
        let workers: Vec<Worker> = facts.bodies.iter().filter(|b| b.age_y >= ADULT_AGE_Y).map(|b| Worker { age_y: b.age_y, kg: b.kg }).collect();
        // step 1: push = the max force of any resident; log = the adults' carry limits summed; hang = the
        // strongest adult's force / g
        let push = facts.bodies.iter().map(|b| body_force_n(b.age_y, b.kg)).fold(0.0, f64::max);
        let log_kg: f64 = workers.iter().map(|w| carry_limit_kg(w.age_y, w.kg)).sum();
        let hang_kg = workers.iter().map(|w| body_force_n(w.age_y, w.kg) / G0).fold(0.0, f64::max);
        if !(push > 0.0 && log_kg > 0.0) {
            drop(dropped, "bodies", "no_adult");
            return None;
        }
        let tallest = facts.bodies.iter().map(|b| b.m).filter(|m| *m > 0.0).fold(0.0, f64::max);
        let tallest = if tallest > 0.0 { tallest } else { anthro::ADULT_HEIGHT_M };
        let (width, height) = if kind == "window" {
            // the shutter of the dwelling's room window (s09 3.2 window rule) [NEW: Python sizes 1 m2]
            let climate = DwellingClimate::from_contract(&facts.climate, facts.slope_deg);
            let b = build_dwelling(HousingClass::House, tier_of_facts(facts), &climate, facts.bodies.len().max(1) as u32, None, tallest);
            match b.windows.get(&AreaKey::Room).filter(|w| w.area_m2 > 0.0 && w.height_m > 0.0) {
                Some(w) => (w.area_m2 / w.height_m, w.height_m),
                None => {
                    drop(dropped, "window", "no_window");
                    return None;
                }
            }
        } else {
            // spec: width = max shoulder width, height = max stature, no clearance
            let w = facts.bodies.iter().map(|b| anthro::shoulder_width_m(if b.m > 0.0 { b.m } else { anthro::ADULT_HEIGHT_M })).fold(0.0, f64::max);
            (w, tallest)
        };
        let woods: Vec<String> = facts.raw.iter().filter(|(k, v)| **v && is_wood(k.as_str())).map(|(k, _)| k.as_str().to_string()).collect();
        let caps: Vec<(String, u8)> = facts.tools.iter().map(|t| (t.capability.as_str().to_string(), t.hardness)).collect();
        let metal = has_metal(facts);
        let nails = metal && caps.iter().any(|(c, _)| NAIL_TOOLS.contains(&c.as_str()));
        let pegs = caps.iter().any(|(c, h)| PEG_TOOLS.contains(&c.as_str()) && *h >= WOOD_HARD);
        let year_ratio = facts.year_s.map_or(1.0, |ys| JULIAN_YEAR_S / ys);
        let dt_k = cold_dt_k(kind, &facts.climate);
        let craft = if facts.crafts.iter().any(|c| WOOD_CRAFTS.contains(&c.as_str())) { CRAFT_FACTOR } else { 1.0 };
        let slope_deg = facts.slope_deg.filter(|s| (0.0..=90.0).contains(s)).unwrap_or(0.0);
        Some(Site { exposure, ages, workers, push, log_kg, hang_kg, width, height, woods, caps, metal, nails, pegs, year_ratio, dt_k, craft, slope_deg })
    }

    /// Life of a part of wood 'w' in world years and its source.
    fn life(&self, s: &Site, w: &str) -> (OpenRange, LifeSource) {
        match part_life_y(w, s.exposure) {
            Some((lo, hi)) => (OpenRange { lo: lo * s.year_ratio, hi: hi.map(|h| h * s.year_ratio) }, LifeSource::Source),
            None => {
                let r = resident_horizon_y(&s.ages) * s.year_ratio;
                (OpenRange::closed(r, r), LifeSource::Resident)
            }
        }
    }

    /// Fasteners for a board of thickness t of wood with G g (step 4). Nails: metal tech + hammer, every size with
    /// L in (t, 2t] (\[NEW\] fallback into a LEDGER_M ledger when none fits), n = ceil(push / withdrawal(G, D, L - t)).
    /// Pegs: drill-class tool, local wood with G >= 0.57 (and >= the leaf's), every TFEC diameter, n = ceil(push /
    /// Z_low), L = 2t.
    fn fasteners(&self, s: &Site, g: f64, t: f64, own: bool) -> Vec<FastOpt> {
        let m: &dyn Materials = materials::table();
        let mut out = Vec::new();
        if s.nails || !own {
            let mut fits: Vec<(f64, f64)> = NAIL_SIZES.iter().filter(|(_, l, _)| *l > t && *l <= 2.0 * t).map(|(_, l, d)| (*l, *d)).collect();
            if fits.is_empty() {
                fits = NAIL_SIZES.iter().filter(|(_, l, _)| *l > t && *l <= t + LEDGER_M).map(|(_, l, d)| (*l, *d)).collect();
            }
            for (l, d) in fits {
                if let Some(wd) = withdrawal_n(FastenerLaw::Nail, g, d, l - t).filter(|x| *x > 0.0) {
                    let n = (s.push / wd).ceil().max(1.0) as u32;
                    out.push(FastOpt { f: Fastener { kind: FastenerKind::Nail, n, d_m: d, l_m: l }, peg_wood: None, one: (wd, wd) });
                }
            }
        }
        if own && s.pegs {
            for pw in &s.woods {
                let Some(gp) = materials::mid(m, pw, "g").filter(|x| *x >= PEG_G_MIN) else { continue };
                for d in PEG_D_M {
                    if let Some(z) = peg_double_shear_n(d, gp, g).filter(|z| z.0 > 0.0) {
                        let n = (s.push / z.0).ceil().max(1.0) as u32;
                        out.push(FastOpt { f: Fastener { kind: FastenerKind::Peg, n, d_m: d, l_m: 2.0 * t }, peg_wood: Some(pw.clone()), one: z });
                    }
                }
            }
        }
        out
    }

    /// Variants of one wood and way: divisions of the log while a board holds the push (step 3).
    fn way_variants(&self, kind: &str, s: &Site, w: &str, way: Way, dropped: &mut Vec<Dropped>) -> Vec<DoorVariant> {
        let m: &dyn Materials = materials::table();
        let (Some((g_lo, _)), Some(mor)) = (materials::bounds(m, w, "g"), materials::bounds(m, w, "mor")) else {
            drop(dropped, w, "no_data");
            return Vec::new();
        };
        let rho = rho_of(m, w, g_lo);
        let rho_mid = 0.5 * (rho.0 + rho.1);
        let Some(d) = log_diameter_m(s.log_kg, rho_mid, s.height) else {
            drop(dropped, w, "no_log");
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut num = way.first();
        while num < way.first() + MAX_DIVISIONS {
            let cut = way.cut(d, num);
            let tag = format!("{kind}.{w}.{}_{num}", way.key());
            let b_eff = cut.b_m.min(s.width);
            let bend = bar_bend_n(mor.0, b_eff, cut.t_m, s.height).unwrap_or(0.0);
            if bend < s.push {
                drop(dropped, &tag, "too_weak");
                break;
            }
            let leaf_kg = rho_mid * cut.t_m * s.width * s.height;
            if leaf_kg <= s.hang_kg {
                out.extend(self.board_variants(kind, s, w, way, &cut, d, (g_lo, rho, mor, bend, leaf_kg), &tag, dropped));
            } else {
                drop(dropped, &tag, "too_heavy");
            }
            if !way.divides() {
                break;
            }
            num += 1;
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn board_variants(&self, kind: &str, s: &Site, w: &str, way: Way, cut: &Cut, d: f64, props: (f64, (f64, f64), (f64, f64), f64, f64), tag: &str, dropped: &mut Vec<Dropped>) -> Vec<DoorVariant> {
        let (g, _rho, _mor, bend, leaf_kg) = props;
        let l = s.height;
        let boards = (s.width / cut.b_m).ceil().max(1.0) as u32;
        let nb = f64::from(boards);
        let per = f64::from(cut.per_log);
        let (logs, split_m2, hew_m2, saw_m2) = match way {
            Way::Split => ((nb / per, nb / per), nb * d * l / 2.0, 0.0, 0.0),
            Way::Hew => ((nb, nb), 0.0, nb * 4.0 * cut.t_m * l, 0.0),
            Way::Saw => ((nb * cut.b_m * cut.t_m / (math::PI * d * d / 4.0), nb), 0.0, 0.0, nb * 2.0 * (cut.b_m + cut.t_m) * l),
        };
        let geom = Geom { d_m: d, b_m: cut.b_m, length_m: l, area_m2: s.width * l, boards, logs, split_m2, hew_m2, saw_m2 };
        let fasts = self.fasteners(s, g, cut.t_m, true);
        if fasts.is_empty() {
            drop(dropped, tag, "no_fastener");
        }
        fasts.into_iter().map(|fo| self.make_variant(kind, s, w, way, cut.num, cut.t_m, g, bend, leaf_kg, fo, geom.clone(), None)).collect()
    }

    /// Hours of a variant's works (lo, hi) and the estimated work names (step 7).
    fn work_hours(&self, s: &Site, way: Way, geom: &Geom, rho_mid: f64, f: &Fastener, bought: Option<f64>) -> ((f64, f64), Vec<String>) {
        let mut est = Vec::new();
        let mut lo = 0.0;
        let mut hi = 0.0;
        let fast_h = f64::from(f.n) * if f.kind == FastenerKind::Peg { bh::PEG_H } else { bh::NAIL_H };
        est.push("fasten".to_string());
        if let Some(cost_h) = bought {
            est.push("buy.leaf".to_string());
            return ((cost_h + HANG_H + fast_h, cost_h + HANG_H + fast_h), est);
        }
        // fell: one log per board share; Putz et al. 2023 in range, the [NEW] area extrapolation beyond
        let stone = !s.metal;
        if s.has(Way::Split.needs(), WOOD_HARD) {
            let sourced = bh::fell(geom.d_m, stone, false, &s.workers);
            let got = sourced.or_else(|| bh::fell_extrapolated(geom.d_m, stone, false, &s.workers));
            if let Some((a, b)) = got {
                lo += a * geom.logs.0;
                hi += b * geom.logs.1;
                if sourced.is_none() {
                    est.push("fell".to_string());
                }
            }
        }
        // haul the board share of the log (upper end) over the [NEW] default distance
        let log_kg = geom.logs.1 * rho_mid * math::PI * geom.d_m * geom.d_m / 4.0 * geom.length_m;
        if let Some((a, b)) = bh::haul(log_kg, bh::HAUL_DIST_M, s.slope_deg, &s.workers) {
            lo += a;
            hi += b;
            est.push("haul".to_string());
        }
        let surf = match way {
            Way::Split => geom.split_m2,
            Way::Hew => geom.hew_m2,
            Way::Saw => geom.saw_m2,
        };
        let craft = s.craft * (way.hours_m2() * surf + fast_h);
        lo += craft;
        hi += craft;
        est.push(way.work().to_string());
        est.sort();
        est.dedup();
        ((lo, hi), est)
    }

    #[allow(clippy::too_many_arguments)]
    fn make_variant(&self, kind: &str, s: &Site, w: &str, way: Way, num: u32, t: f64, g: f64, bend: f64, leaf_kg: f64, fo: FastOpt, geom: Geom, bought: Option<f64>) -> DoorVariant {
        let m: &dyn Materials = materials::table();
        let rho = rho_of(m, w, g);
        let rho_mid = 0.5 * (rho.0 + rho.1);
        let (life_y, life_src) = self.life(s, w);
        let (work_h, estimated) = self.work_hours(s, way, &geom, rho_mid, &fo.f, bought);
        let hours = OpenRange {
            lo: life_y.hi.map_or(0.0, |h| if h > 0.0 { work_h.0 / h } else { 0.0 }),
            hi: if life_y.lo > 0.0 { Some(work_h.1 / life_y.lo) } else { None },
        };
        let lam = lam_of(m, w, g);
        let heat = |th: f64, la: f64, dt: f64| geom.area_m2 * dt / (RSI + th / la + RSE);
        let heat_w = s.dt_k.and_then(|dt| lam.map(|(la, _)| heat(t, la, dt)));
        let fk = match fo.f.kind {
            FastenerKind::Peg => format!("peg_{}_{:.1}", fo.peg_wood.as_deref().unwrap_or(""), fo.f.d_m * 1e3),
            _ => format!("nail_{:.1}x{:.2}", fo.f.l_m * 1e3, fo.f.d_m * 1e3),
        };
        let key = match bought {
            Some(_) => format!("{kind}.bought.{w}.{fk}"),
            None => format!("{kind}.{w}.{}_{num}.{fk}", way.key()),
        };
        // step 5 quantities
        let wedge = way == Way::Split && bought.is_none();
        let mut q: Vec<(String, Option<Quant>)> = Vec::new();
        let log_m3 = math::PI * geom.d_m * geom.d_m / 4.0 * geom.length_m;
        let (a, b) = (geom.logs.0 * log_m3, geom.logs.1 * log_m3);
        let wood = if bought.is_some() { same(0.0) } else { [(a * rho_mid, b * rho_mid), (a * rho_mid, b * rho_mid), (a * rho.0, b * rho.1)] };
        q.push(("wood_kg".into(), Some(wood)));
        q.push(("split_m2".into(), Some(same(geom.split_m2))));
        q.push(("saw_m2".into(), Some(same(geom.saw_m2))));
        q.push(("hew_m2".into(), Some(same(geom.hew_m2))));
        let f = &fo.f;
        let f_m3 = f64::from(f.n) * math::PI * f.d_m * f.d_m / 4.0 * f.l_m;
        let is_peg = f.kind == FastenerKind::Peg;
        q.push(("nail_n".into(), Some(same(if is_peg { 0.0 } else { f64::from(f.n) }))));
        q.push(("nail_m3".into(), Some(same(if is_peg { 0.0 } else { f_m3 }))));
        q.push(("peg_n".into(), Some(same(if is_peg { f64::from(f.n) } else { 0.0 }))));
        q.push(("peg_m3".into(), Some(same(if is_peg { f_m3 } else { 0.0 }))));
        let m3 = t * geom.area_m2;
        let share = if wedge { WEDGE_MASS } else { 1.0 };
        q.push(("leaf_kg".into(), Some([(m3 * rho_mid, m3 * rho_mid), (share * m3 * rho_mid, m3 * rho_mid), (share * m3 * rho.0, m3 * rho.1)])));
        let hq = s.dt_k.and_then(|dt| {
            lam.map(|(llo, lhi)| {
                let thin = if wedge { 0.0 } else { t };
                [(heat(t, llo, dt), heat(t, llo, dt)), (heat(t, llo, dt), heat(thin, llo, dt)), (heat(t, llo, dt), heat(thin, lhi, dt))]
            })
        });
        q.push(("heat_w".into(), hq));
        let mor = materials::bounds(m, w, "mor").unwrap_or((0.0, 0.0));
        let b_eff = geom.b_m.min(s.width);
        let f_lo = bar_bend_n(mor.0, b_eff, t, geom.length_m).unwrap_or(0.0);
        let f_hi = bar_bend_n(mor.1, b_eff, t, geom.length_m).unwrap_or(f_lo);
        let bs = if wedge { WEDGE_BEND } else { 1.0 };
        q.push(("leaf_n".into(), Some(minus([(f_lo, f_lo), (bs * f_lo, f_lo), (bs * f_lo, f_hi)]))));
        let n = f64::from(f.n);
        q.push(("fastener_n".into(), Some(minus([(n * fo.one.0, n * fo.one.0), (n * fo.one.0, n * fo.one.1), (n * fo.one.0, n * fo.one.1)]))));
        let life_q = (life_src == LifeSource::Source).then(|| {
            let hi = life_y.hi.unwrap_or(f64::INFINITY);
            minus([(life_y.lo, life_y.lo), (life_y.lo, life_y.lo), (life_y.lo, hi)])
        });
        q.push(("life_y".into(), life_q));
        let buy_h = bought.unwrap_or(0.0);
        q.push(("buy_h".into(), Some(same(buy_h))));
        DoorVariant {
            key,
            mat: w.to_string(),
            way,
            num: if bought.is_some() { 0 } else { num },
            thickness_m: t,
            width_m: s.width,
            height_m: s.height,
            leaf_kg,
            g,
            bend_n: bend,
            fastener: fo.f,
            peg_wood: fo.peg_wood,
            geom,
            work_h,
            life_y,
            life_src,
            hours,
            heat_w,
            bought: bought.is_some(),
            buy_h,
            estimated,
            q,
        }
    }

    /// Labour-hours equal to the price of a bought leaf, or why it cannot be bought.
    fn bought_cost_h(&self, s: &Site, facts: &BuiltFacts) -> Result<f64, &'static str> {
        if !has_market(facts) {
            return Err("no_market");
        }
        let unit = facts.price_unit.ok_or("no_price_unit")?;
        let timber = facts.prices.get(&PriceGood::Timber).copied().ok_or("no_price")?;
        let iron = facts.prices.get(&PriceGood::Iron).copied().unwrap_or(0.0);
        let m: &dyn Materials = materials::table();
        let g = materials::mid(m, BOUGHT_WOOD, "g").ok_or("no_data")?;
        let kg = materials::wood_rho(g, 12.0) * s.width * s.height * BOUGHT_T_M;
        // [NEW] nails ~ 0.2 kg per leaf
        let cost = unit * (timber * kg / TIMBER_KG_PER_UNIT + iron * 0.2 / IRON_KG_PER_UNIT);
        let econ = facts.econ.as_ref().ok_or("no_econ")?;
        if let Some(cash) = econ.cash {
            if cash < cost {
                return Err("unaffordable");
            }
        }
        // the money as the hours that earn it; unknown income -> the price cannot be weighed against work
        econ.income_h.filter(|i| *i > 0.0).map(|i| cost / i).ok_or("no_income")
    }

    /// The bought leaf: sawn BOUGHT_WOOD boards BOUGHT_T_M thick, nailed.
    fn bought_variants(&self, kind: &str, s: &Site, cost_h: f64, dropped: &mut Vec<Dropped>) -> Vec<DoorVariant> {
        let m: &dyn Materials = materials::table();
        let w = BOUGHT_WOOD;
        let tag = format!("{kind}.bought.{w}");
        let (Some(g), Some((mor, _))) = (materials::mid(m, w, "g"), materials::bounds(m, w, "mor")) else {
            drop(dropped, &tag, "no_data");
            return Vec::new();
        };
        let t = BOUGHT_T_M;
        let bend = bar_bend_n(mor, BOUGHT_B_M.min(s.width), t, s.height).unwrap_or(0.0);
        if bend < s.push {
            drop(dropped, &tag, "too_weak");
            return Vec::new();
        }
        let leaf_kg = materials::wood_rho(g, 12.0) * s.width * s.height * t;
        if leaf_kg > s.hang_kg {
            drop(dropped, &tag, "too_heavy");
            return Vec::new();
        }
        let boards = (s.width / BOUGHT_B_M).ceil().max(1.0) as u32;
        let geom = Geom { d_m: 0.0, b_m: BOUGHT_B_M, length_m: s.height, area_m2: s.width * s.height, boards, logs: (0.0, 0.0), split_m2: 0.0, hew_m2: 0.0, saw_m2: 0.0 };
        let fasts = self.fasteners(s, g, t, false);
        if fasts.is_empty() {
            drop(dropped, &tag, "no_fastener");
        }
        fasts.into_iter().map(|fo| self.make_variant(kind, s, w, Way::Saw, 0, t, g, bend, leaf_kg, fo, geom.clone(), Some(cost_h))).collect()
    }

    /// All door, inner door or window-shutter variants for the facts, with drops, sorted by key.
    pub fn door_variants(&self, kind: &str, facts: &BuiltFacts) -> (Vec<DoorVariant>, Vec<Dropped>) {
        let mut dropped = Vec::new();
        let Some(s) = self.site(kind, facts, &mut dropped) else {
            dropped.sort();
            return (Vec::new(), dropped);
        };
        if s.woods.is_empty() {
            drop(&mut dropped, "raw.wood", "missing");
        }
        if !s.nails {
            drop(&mut dropped, "nail", "no_metal_or_hammer");
        }
        if !s.pegs {
            drop(&mut dropped, "peg", "no_drill");
        }
        let mut out = Vec::new();
        for way in Way::ALL {
            if !s.has(way.needs(), WOOD_HARD) {
                drop(&mut dropped, &format!("way.{}", way.key()), "no_tool");
                continue;
            }
            if way == Way::Saw && !s.metal {
                drop(&mut dropped, "way.saw", "no_metal");
                continue;
            }
            for w in &s.woods {
                out.extend(self.way_variants(kind, &s, w, way, &mut dropped));
            }
        }
        match self.bought_cost_h(&s, facts) {
            Ok(cost_h) => out.extend(self.bought_variants(kind, &s, cost_h, &mut dropped)),
            Err(why) => drop(&mut dropped, &format!("{kind}.bought"), why),
        }
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out.dedup_by(|a, b| a.key == b.key);
        dropped.sort();
        dropped.dedup();
        (out, dropped)
    }

    /// Walls, roof or hearth of the household's dwelling (s09 3.2 dwelling physics), as PartSpec::Other with
    /// the material and its numbers, person-hours per world year from the build volume, and life.
    pub fn fabric(&self, kind: &str, facts: &BuiltFacts) -> BuiltResult {
        let tier = tier_of_facts(facts);
        let climate = DwellingClimate::from_contract(&facts.climate, facts.slope_deg);
        let tallest = facts.bodies.iter().map(|b| b.m).fold(anthro::ADULT_HEIGHT_M, f64::max);
        let n = facts.bodies.len().max(1) as u32;
        let b = build_dwelling(HousingClass::House, tier, &climate, n, None, tallest);
        let total: f64 = [AreaKey::Room, AreaKey::Kitchen, AreaKey::Hall].iter().filter_map(|k| b.area(*k)).sum::<f64>()
            + b.area(AreaKey::Room).unwrap_or(0.0) * f64::from(b.living_rooms.saturating_sub(1));
        let side = math::sqrt(total.max(ROOM_MIN_M2));
        let ages: Vec<f64> = facts.bodies.iter().map(|x| x.age_y).collect();
        let workers: Vec<Worker> = facts.bodies.iter().filter(|x| x.age_y >= ADULT_AGE_Y).map(|x| Worker { age_y: x.age_y, kg: x.kg }).collect();
        let slope = facts.slope_deg.filter(|s| (0.0..=90.0).contains(s)).unwrap_or(0.0);
        let year_ratio = facts.year_s.map_or(1.0, |ys| JULIAN_YEAR_S / ys);
        let mut p = SimpleMap::new();
        let mut put = |k: &str, v: SimpleValue| {
            p.insert(k.to_string(), v);
        };
        let num = |x: f64| SimpleValue::number(math::round_to(x, 4)).unwrap_or(SimpleValue::NULL);
        let mut est: Vec<String> = Vec::new();
        let (key, work_h, life) = match kind {
            "walls" => {
                let wm = b.walls.material;
                let vol = 4.0 * side * b.ceiling_m * b.walls.thickness_m;
                put("material", SimpleValue::text(wm.key()));
                put("thickness_m", num(b.walls.thickness_m));
                put("insulation_m", num(b.walls.insulation_m));
                put("u_w_m2k", num(b.walls.u_w_m2k));
                put("volume_m3", num(vol));
                put("combustible", SimpleValue::flag(b.walls.combustible));
                let life = match wm {
                    WallMat::Log => part_life_y("log", Exposure::Above).or_else(|| part_life_y("wood", Exposure::Above)),
                    WallMat::Wattle => Some((WATTLE_LIFE_Y, None)),
                    WallMat::Adobe | WallMat::Turf => Some((EARTH_LIFE_Y, None)),
                    _ => Some((MASONRY_LIFE_Y, None)),
                };
                let iron = has_metal(facts) && facts.tools.iter().any(|t| STONE_TOOLS.contains(&t.capability.as_str()));
                let wh = wall_work_h(wm, vol, b.walls.thickness_m, side, iron, slope, &workers, &mut est);
                (format!("walls.{}", wm.key()), wh, life)
            }
            "roof" => {
                let pitch = math::to_rad(b.roof.pitch_deg);
                let area = total / math::cos(pitch).max(0.1);
                let rk = serde_json::to_value(b.roof.material).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
                put("material", SimpleValue::text(rk.clone()));
                put("pitch_deg", num(b.roof.pitch_deg));
                put("area_m2", num(area));
                put("combustible", SimpleValue::flag(b.roof.combustible));
                let life = if b.roof.combustible { Some((ORGANIC_ROOF_LIFE_Y, Some(2.0 * ORGANIC_ROOF_LIFE_Y))) } else { Some((MASONRY_LIFE_Y, None)) };
                est.push(format!("work.roof.{rk}"));
                let h = roof_hours_m2(b.roof.material) * area;
                (format!("roof.{rk}"), (h, h), life)
            }
            "hearth" => {
                let hk = facts.hearth.or_else(|| hearth_kind(tier));
                let Some(hk) = hk else {
                    let mut d = Vec::new();
                    drop(&mut d, "hearth", "modern_heating");
                    return BuiltResult::none(Vec::new(), false, d);
                };
                let name = crate::fire::hearths::hearth_key(hk);
                put("kind", SimpleValue::text(name));
                put("open_flame", SimpleValue::flag(crate::fire::hearths::open_flame(hk)));
                est.push(format!("work.hearth.{name}"));
                let h = hearth_hours(hk);
                (format!("hearth.{name}"), (h, h), Some((HEARTH_LIFE_Y, None)))
            }
            _ => {
                let mut d = Vec::new();
                drop(&mut d, kind, "unsupported");
                return BuiltResult::none(Vec::new(), false, d);
            }
        };
        put("work_h_lo", num(work_h.0));
        put("work_h_hi", num(work_h.1));
        let (life_y, life_src) = match life {
            Some((lo, hi)) => (OpenRange { lo: lo * year_ratio, hi: hi.map(|h| h * year_ratio) }, LifeSource::Source),
            None => {
                let r = resident_horizon_y(&ages) * year_ratio;
                (OpenRange::closed(r, r), LifeSource::Resident)
            }
        };
        let hours = OpenRange { lo: life_y.hi.map_or(0.0, |h| if h > 0.0 { work_h.0 / h } else { 0.0 }), hi: if life_y.lo > 0.0 { Some(work_h.1 / life_y.lo) } else { None } };
        let Ok(kk) = PropKey::new(kind) else { return BuiltResult::none(Vec::new(), false, Vec::new()) };
        est.sort();
        est.dedup();
        BuiltResult {
            spec: Some(PartSpec::Other { kind: kk, params: p }),
            hours,
            dropped: Vec::new(),
            choice: BuiltChoice { key: PropKey::new(&key).ok(), life_y, life_src, tie: false, estimated: est.iter().filter_map(|e| PropKey::new(e).ok()).collect(), front: Vec::new() },
        }
    }
}

/// Tool capabilities that work stone (chisel class; the Pegoretti rates are for iron tools only).
pub const STONE_TOOLS: [&str; 2] = ["chisel", "stone"];
/// \[NEW\] Density of green log-wall timber, kg/m3 [unverified].
pub const LOG_WALL_RHO: f64 = 600.0;
/// \[NEW\] Notching and fitting log walls, person-hours per m3 [unverified, estimate].
pub const LOG_NOTCH_H_M3: f64 = 2.0;
/// \[NEW\] Life of wattle walls, earth years (daub renewed) [unverified].
pub const WATTLE_LIFE_Y: f64 = 25.0;
/// \[NEW\] Life of adobe and turf walls with upkeep, earth years [unverified].
pub const EARTH_LIFE_Y: f64 = 40.0;
/// \[NEW\] Life of masonry, earth years (open-ended) [unverified].
pub const MASONRY_LIFE_Y: f64 = 100.0;
/// \[NEW\] Thatch, bark, shingle roofs: 20-40 earth years [unverified].
pub const ORGANIC_ROOF_LIFE_Y: f64 = 20.0;
/// \[NEW\] Hearth or stove life, earth years [unverified].
pub const HEARTH_LIFE_Y: f64 = 30.0;

/// Person-hours (lo, hi) to build a wall of 'vol' m3, pushing the estimated work names into 'est'.
/// Earth (adobe, turf): dig 5 h / 2.6 m3 (Erasmus 1965) + lift (0, 0.342 x 5 h/m3) (ECAFE), plus the haul of the
/// earth (\[NEW\] distance). Stone with iron tools and a chisel: limestone quarry (Pegoretti) + dressing of both
/// faces; without them the \[NEW\] rate. Log: one tree felled per log of the wall's thickness (Putz et al.,
/// extrapolated), hauled, plus \[NEW\] notching. Others: the \[NEW\] wall_hours_m3 rate.
#[allow(clippy::too_many_arguments)]
pub fn wall_work_h(w: WallMat, vol: f64, thick_m: f64, side_m: f64, iron: bool, slope_deg: f64, workers: &[Worker], est: &mut Vec<String>) -> (f64, f64) {
    let add = |a: (f64, f64), b: Option<(f64, f64)>| b.map_or(a, |b| (a.0 + b.0, a.1 + b.1));
    let flat = |r: f64| (r * vol, r * vol);
    match w {
        WallMat::Adobe | WallMat::Turf => {
            let mut h = add(add((0.0, 0.0), bh::dig(vol)), bh::lift(vol));
            if let Some(x) = bh::haul(vol * bh::EARTH_RHO, bh::HAUL_DIST_M, slope_deg, workers) {
                h = add(h, Some(x));
                est.push("haul".into());
            }
            h
        }
        WallMat::Stone if iron => {
            let faces = if thick_m > 0.0 { 2.0 * vol / thick_m } else { 0.0 };
            add(add((0.0, 0.0), bh::quarry(Stone::Limestone, vol)), bh::dress_stone(Stone::Limestone, faces))
        }
        WallMat::Log if thick_m > 0.0 && side_m > 0.0 => {
            let one_m3 = math::PI * thick_m * thick_m / 4.0 * side_m;
            let logs = (vol / one_m3).ceil();
            let mut h = flat(LOG_NOTCH_H_M3);
            est.push("work.walls.log".into());
            if let Some((a, b)) = bh::fell_extrapolated(thick_m, !iron, false, workers) {
                h = add(h, Some((a * logs, b * logs)));
                est.push("fell".into());
            }
            if let Some(x) = bh::haul(vol * LOG_WALL_RHO, bh::HAUL_DIST_M, slope_deg, workers) {
                h = add(h, Some(x));
                est.push("haul".into());
            }
            h
        }
        _ => {
            est.push(format!("work.walls.{}", w.key()));
            flat(wall_hours_m3(w))
        }
    }
}

/// Person-hours per m3 of wall, one number: earth walls dig 5 h / 2.6 m3 + the lift upper end 0.342 x 5 h/m3
/// (s09 3.19); \[NEW\] others [unverified, estimate]: wattle 6, log 6, stone 10, brick 8, concrete 6.
pub fn wall_hours_m3(w: WallMat) -> f64 {
    match w {
        WallMat::Adobe | WallMat::Turf => bh::DIG_H_M3 + bh::LIFT_H_M3,
        WallMat::Wattle | WallMat::Log | WallMat::Concrete => 6.0,
        WallMat::Stone => 10.0,
        WallMat::Brick => 8.0,
    }
}

/// \[NEW\] Person-hours per m2 of roof [unverified, estimate]: thatch 1.5, turf 1, bark and shingles 1, tiles
/// 0.8, metal 0.3, earth 1.2, concrete 0.6.
pub fn roof_hours_m2(r: RoofMat) -> f64 {
    match r {
        RoofMat::Thatch => 1.5,
        RoofMat::Bark | RoofMat::Shingles | RoofMat::Turf => 1.0,
        RoofMat::Tiles => 0.8,
        RoofMat::Metal => 0.3,
        RoofMat::Earth => 1.2,
        RoofMat::Concrete => 0.6,
    }
}

/// \[NEW\] Person-hours to build a hearth (stone ring and hood 20), stove (40, bought parts) or range (60)
/// [unverified, estimate].
pub fn hearth_hours(h: HearthKind) -> f64 {
    match h {
        HearthKind::Hearth => 20.0,
        HearthKind::Stove => 40.0,
        HearthKind::Range => 60.0,
    }
}

type Tags = (String, String, String, String);

/// (no worse, strictly better) of i against j on quantity 'name' (s09 3.19 step 6; Python built_pareto._cmp):
/// fastener quantities compare at level 0 for the same wood and fastener, 1 for the same wood, 2 otherwise;
/// other quantities are equal on the same board, else level 0 for the same wood and way, 1 same wood, 2 else.
/// i is no worse when its hi <= j's lo, strictly better when hi < lo.
fn cmp_q(name: &str, qi: &Quant, qj: &Quant, ti: &Tags, tj: &Tags) -> (bool, bool) {
    let level = if FAST_Q.contains(&name) {
        if ti.3 == tj.3 { 0 } else if ti.1 == tj.1 { 1 } else { 2 }
    } else if ti.0 == tj.0 {
        return (true, false);
    } else if ti.2 == tj.2 {
        0
    } else if ti.1 == tj.1 {
        1
    } else {
        2
    };
    let hi = qi[level].1;
    let lo = qj[level].0;
    (hi <= lo, hi < lo)
}

/// Names of the quantities known for every variant (the compared ones).
pub fn compared(vs: &[DoorVariant]) -> Vec<&'static str> {
    QUANTITIES.iter().map(|(n, _)| *n).filter(|n| vs.iter().all(|v| v.quant(n).is_some())).collect()
}

/// i beats j: no worse on all compared quantities and strictly better on one.
fn beats(i: &DoorVariant, j: &DoorVariant, ti: &Tags, tj: &Tags, names: &[&str]) -> bool {
    let mut better = false;
    for n in names {
        let (Some(a), Some(b)) = (i.quant(n), j.quant(n)) else { continue };
        let (ok, strict) = cmp_q(n, &a, &b, ti, tj);
        if !ok {
            return false;
        }
        better |= strict;
    }
    better
}

/// Pareto front (in the order of 'vs', which door_variants sorts by key).
pub fn pareto(vs: &[DoorVariant]) -> Vec<&DoorVariant> {
    let names = compared(vs);
    let tags: Vec<Tags> = vs.iter().map(DoorVariant::tags).collect();
    vs.iter()
        .enumerate()
        .filter(|(j, v)| !vs.iter().enumerate().any(|(i, o)| i != *j && beats(o, v, &tags[i], &tags[*j], &names)))
        .map(|(_, v)| v)
        .collect()
}

fn result_of(v: &DoorVariant, front: Vec<PropKey>, tie: bool, dropped: Vec<Dropped>) -> BuiltResult {
    let spec = DoorSpec {
        leaf_mat: MaterialKey::new(&v.mat).ok(),
        thickness_m: Some(v.thickness_m),
        width_m: Some(v.width_m),
        height_m: Some(v.height_m),
        leaf_kg: Some(v.leaf_kg),
        wood_g: Some(v.g),
        fastener: Some(v.fastener.clone()),
        bar: None,
        glass_m: None,
    };
    BuiltResult {
        spec: Some(PartSpec::Door(spec)),
        hours: v.hours.clone(),
        dropped,
        choice: BuiltChoice {
            key: PropKey::new(&v.key).ok(),
            life_y: v.life_y.clone(),
            life_src: v.life_src,
            tie,
            estimated: v.estimated.iter().filter_map(|e| PropKey::new(e).ok()).collect(),
            front,
        },
    }
}

fn wood_hi(v: &DoorVariant) -> f64 {
    v.quant("wood_kg").map_or(f64::INFINITY, |q| q[2].1)
}

impl Built for EnvironBuilt {
    /// Doors ("door", "door_in") and window shutters ("window"); "walls", "roof" and "hearth" come from the
    /// dwelling physics (EnvironBuilt::fabric); other kinds are dropped as unsupported. One front member is
    /// chosen; several (front listed) are a tie decided deterministically (s09 7, \[NEW\]; tie stays false
    /// because the contract keeps tie for an undecided choice, and "built.choice" is dropped with the rule used): by the
    /// household's labour when 'econ.free_h' is known (fewest hours, then least wood, then key), otherwise by
    /// least wood (wood_kg hi) then key, so a spec exists whenever a variant does.
    fn choose(&self, kind: &PropKey, facts: &BuiltFacts) -> BuiltResult {
        let k = kind.as_str();
        let facts = facts.normalized();
        if !matches!(k, "door" | "door_in" | "window") {
            return self.fabric(k, &facts);
        }
        let (vs, mut dropped) = self.door_variants(k, &facts);
        for (n, _) in QUANTITIES {
            if !vs.is_empty() && vs.iter().any(|v| v.quant(n).is_none()) {
                drop(&mut dropped, n, "not_compared");
            }
        }
        dropped.sort();
        dropped.dedup();
        let front = pareto(&vs);
        let mut keys: Vec<PropKey> = front.iter().filter_map(|v| PropKey::new(&v.key).ok()).collect();
        keys.sort();
        match front.len() {
            0 => BuiltResult::none(Vec::new(), false, dropped),
            1 => result_of(front[0], keys, false, dropped),
            _ => {
                let by_labour = facts.econ.as_ref().and_then(|e| e.free_h).is_some();
                let best = front.iter().min_by(|a, b| {
                    let lab = if by_labour { a.hours.lo.total_cmp(&b.hours.lo) } else { std::cmp::Ordering::Equal };
                    lab.then(wood_hi(a).total_cmp(&wood_hi(b))).then(a.key.cmp(&b.key))
                });
                // the contract keeps 'tie' for an undecided choice (no spec): a broken tie is a decision, logged
                drop(&mut dropped, "built.choice", if by_labour { "tie_broken_by_labour" } else { "tie_broken_by_wood" });
                dropped.sort();
                match best {
                    Some(b) => result_of(b, keys, false, dropped),
                    None => BuiltResult::none(keys, true, dropped),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use we_contracts::keys::SpeciesId;
    use we_contracts::space::{BuiltBody, BuiltEcon, BuiltTool};
    use we_contracts::scales::{Market, PriceGood};

    fn facts(woods: &[&str], caps: &[&str], free_h: Option<f64>) -> BuiltFacts {
        let mut raw = BTreeMap::new();
        for w in woods {
            raw.insert(MaterialKey::new(*w).unwrap(), true);
        }
        let tools = caps
            .iter()
            .map(|c| BuiltTool { kind: we_contracts::keys::SpecKey::new("axe").unwrap(), hardness: 2, capability: PropKey::new(*c).unwrap() })
            .collect();
        let sp = SpeciesId(1);
        BuiltFacts {
            raw,
            tools,
            bodies: vec![BuiltBody { age_y: 35.0, species: sp, kg: 75.0, m: 1.75 }, BuiltBody { age_y: 8.0, species: sp, kg: 25.0, m: 1.28 }],
            econ: free_h.map(|f| BuiltEcon { income_h: None, cash: None, free_h: Some(f) }),
            ..BuiltFacts::default()
        }
    }

    fn valid(r: &BuiltResult) {
        use we_contracts::validate::Record;
        assert!(r.errors().is_empty(), "{:?}", r.errors());
    }

    #[test]
    fn log_and_cuts() {
        // rho pi D^2/4 L = M
        let d = log_diameter_m(100.0, 700.0, 2.0).unwrap();
        assert!((700.0 * math::PI * d * d / 4.0 * 2.0 - 100.0).abs() < 1e-9);
        assert!(log_diameter_m(0.0, 700.0, 2.0).is_none());
        assert_eq!(Way::Split.first(), 3);
        let c = Way::Split.cut(0.3, 3);
        assert!((c.t_m - math::PI * 0.3 / 8.0).abs() < 1e-12 && c.b_m == 0.15 && c.per_log == 8);
        assert!(c.t_m <= c.b_m, "k = 3 is the first board");
        let h = Way::Hew.cut(0.3, 1);
        assert!((h.t_m - 0.3 / math::SQRT_2).abs() < 1e-12 && h.t_m == h.b_m);
        let s = Way::Saw.cut(0.3, 3);
        assert!((s.t_m - 0.1).abs() < 1e-12 && (s.b_m - math::sqrt(0.09 - 0.01)).abs() < 1e-12);
        assert!((carry_limit_kg(35.0, 70.0) - 2.0 * 42.0).abs() < 1e-9);
    }

    #[test]
    fn oak_door_with_pegs() {
        let f = facts(&["wood_oak_white"], &["split", "drill"], None);
        let r = EnvironBuilt.choose(&pk("door"), &f);
        valid(&r);
        let Some(PartSpec::Door(d)) = &r.spec else { panic!("a door is chosen: {r:?}") };
        assert_eq!(d.leaf_mat.as_ref().map(|m| m.as_str()), Some("wood_oak_white"));
        assert_eq!(d.fastener.as_ref().map(|x| x.kind), Some(FastenerKind::Peg));
        // spec sizes: max stature, max shoulder width, no clearance
        assert_eq!(d.height_m, Some(1.75));
        assert!((d.width_m.unwrap() - anthro::shoulder_width_m(1.75)).abs() < 1e-12);
        assert_eq!(r.choice.life_src, LifeSource::Source);
        assert!(r.hours.lo >= 0.0 && r.hours.hi.is_none_or(|h| h >= r.hours.lo));
        assert!(r.choice.estimated.iter().any(|e| e.as_str() == "split"));
    }

    #[test]
    fn divisions_stop_at_the_first_weak_board() {
        let f = facts(&["wood_oak_white"], &["split", "drill"], None);
        let (vs, dropped) = EnvironBuilt.door_variants("door", &f);
        let push = body_force_n(35.0, 75.0);
        let hang = push / G0;
        let mut ks: Vec<u32> = vs.iter().map(|v| v.num).collect();
        ks.sort();
        ks.dedup();
        assert!(!ks.is_empty());
        assert!(ks.windows(2).all(|w| w[1] == w[0] + 1), "consecutive divisions {ks:?}");
        let last = *ks.last().unwrap();
        assert!(dropped.iter().any(|d| d.what.as_str() == format!("door.wood_oak_white.split_{}", last + 1) && d.why.as_str() == "too_weak"));
        for v in &vs {
            assert!(v.bend_n >= push && v.leaf_kg <= hang + 1e-9);
            // n = ceil(push / Z_low)
            assert_eq!(v.fastener.l_m, 2.0 * v.thickness_m);
            let z = peg_double_shear_n(v.fastener.d_m, materials::mid(materials::table(), "wood_oak_white", "g").unwrap(), v.g).unwrap().0;
            assert_eq!(v.fastener.n, (push / z).ceil() as u32);
            // split boards are wedges at levels 1 and 2
            let lk = v.quant("leaf_kg").unwrap();
            assert!((lk[1].0 - WEDGE_MASS * lk[0].0).abs() < 1e-9);
            let ln = v.quant("leaf_n").unwrap();
            assert!((ln[1].1 + WEDGE_BEND * v.bend_n).abs() < 1e-6 * v.bend_n);
        }
    }

    #[test]
    fn nails_need_metal_and_hammer_and_saw_needs_metal() {
        let f = facts(&["wood_spruce_w"], &["saw", "hammer", "chop"], None);
        let (vs, d) = EnvironBuilt.door_variants("door", &f);
        assert!(vs.is_empty());
        assert!(d.iter().any(|x| x.what.as_str() == "way.saw" && x.why.as_str() == "no_metal"));
        let mut g = f.clone();
        g.tech = vec![pk("iron_smelting")];
        let (vs, _) = EnvironBuilt.door_variants("door", &g);
        assert!(!vs.is_empty());
        assert!(vs.iter().all(|v| v.fastener.kind == FastenerKind::Nail));
        assert!(vs.iter().any(|v| v.way == Way::Saw));
        for v in &vs {
            assert!(v.fastener.l_m > v.thickness_m);
        }
        let r = EnvironBuilt.choose(&pk("door"), &g);
        valid(&r);
        assert!(r.spec.is_some());
    }

    #[test]
    fn window_shutter_is_smaller_than_a_door() {
        let f = facts(&["wood_oak_white"], &["split", "drill"], None);
        let (doors, _) = EnvironBuilt.door_variants("door", &f);
        let (wins, _) = EnvironBuilt.door_variants("window", &f);
        assert!(!wins.is_empty());
        assert!(wins[0].width_m * wins[0].height_m < doors[0].width_m * doors[0].height_m);
        let r = EnvironBuilt.choose(&pk("window"), &f);
        valid(&r);
        assert!(r.spec.is_some());
    }

    #[test]
    fn heat_objective_only_outside_and_with_climate() {
        let mut f = facts(&["wood_oak_white", "wood_spruce_w"], &["split", "saw", "drill"], None);
        f.tech = vec![pk("iron")];
        let (vs, _) = EnvironBuilt.door_variants("door", &f);
        assert!(!vs.is_empty());
        assert!(vs.iter().all(|v| v.heat_w.is_none() && v.quant("heat_w").is_none()));
        assert!(!compared(&vs).contains(&"heat_w"));
        f.climate.t_cold_c = Some(-5.0);
        let (vs, _) = EnvironBuilt.door_variants("door", &f);
        for v in &vs {
            let lam = materials::bounds(materials::table(), &v.mat, "lam").unwrap().0;
            let want = v.width_m * v.height_m * 20.5 / (RSI + v.thickness_m / lam + RSE);
            assert!((v.heat_w.unwrap() - want).abs() < 1e-9);
        }
        assert!(compared(&vs).contains(&"heat_w"));
        let (vi, _) = EnvironBuilt.door_variants("door_in", &f);
        assert!(vi.iter().all(|v| v.heat_w.is_none()));
        f.climate.t_cold_c = None;
        f.climate.t_mean_c = Some(5.0);
        assert_eq!(cold_dt_k("door", &f.climate), Some(10.5));
    }

    #[test]
    fn bought_leaf_needs_market_prices_cash_and_income() {
        let mut f = facts(&[], &[], Some(500.0));
        let r = EnvironBuilt.choose(&pk("door"), &f);
        assert!(r.spec.is_none() && r.dropped.iter().any(|d| d.what.as_str() == "door.bought" && d.why.as_str() == "no_market"));
        f.market = Some(Market::Weekly);
        f.price_unit = Some(2.0);
        f.prices.insert(PriceGood::Timber, 1.5);
        f.econ = Some(BuiltEcon { income_h: Some(1.0), cash: Some(1.0), free_h: Some(500.0) });
        let r = EnvironBuilt.choose(&pk("door"), &f);
        assert!(r.spec.is_none() && r.dropped.iter().any(|d| d.why.as_str() == "unaffordable"), "{r:?}");
        f.econ = Some(BuiltEcon { income_h: None, cash: Some(1000.0), free_h: Some(500.0) });
        let r = EnvironBuilt.choose(&pk("door"), &f);
        assert!(r.spec.is_none() && r.dropped.iter().any(|d| d.why.as_str() == "no_income"));
        f.econ = Some(BuiltEcon { income_h: Some(1.0), cash: Some(1000.0), free_h: Some(500.0) });
        let r = EnvironBuilt.choose(&pk("door"), &f);
        valid(&r);
        let Some(PartSpec::Door(d)) = &r.spec else { panic!("bought door: {r:?}") };
        assert_eq!(d.leaf_mat.as_ref().map(|m| m.as_str()), Some(BOUGHT_WOOD));
        assert!(r.choice.estimated.iter().any(|e| e.as_str() == "buy.leaf"));
        assert!(r.choice.key.as_ref().unwrap().as_str().starts_with("door.bought."));
    }

    #[test]
    fn bought_and_own_trade_money_for_work() {
        let mut f = facts(&["wood_oak_white"], &["split", "drill"], None);
        f.market = Some(Market::Weekly);
        f.price_unit = Some(1.0);
        f.prices.insert(PriceGood::Timber, 1.0);
        f.econ = Some(BuiltEcon { income_h: Some(1.0), cash: Some(1e6), free_h: None });
        let (vs, _) = EnvironBuilt.door_variants("door", &f);
        let front = pareto(&vs);
        assert!(front.iter().any(|v| v.bought) && front.iter().any(|v| !v.bought), "neither dominates: buy_h vs wood");
    }

    #[test]
    fn craft_halves_own_way_work() {
        let f = facts(&["wood_oak_white"], &["split", "drill"], None);
        let mut g = f.clone();
        g.crafts = vec![pk("carpentry")];
        let (a, _) = EnvironBuilt.door_variants("door", &f);
        let (b, _) = EnvironBuilt.door_variants("door", &g);
        assert_eq!(a.len(), b.len());
        assert!(b[0].work_h.0 < a[0].work_h.0 && b[0].work_h.1 < a[0].work_h.1);
    }

    #[test]
    fn pareto_drops_dominated() {
        let f = facts(&["wood_oak_white", "wood_ash_white", "wood_spruce_w"], &["split", "hew", "drill"], None);
        let (vs, _) = EnvironBuilt.door_variants("door", &f);
        let front = pareto(&vs);
        assert!(!front.is_empty() && front.len() <= vs.len());
        // no front member is beaten by any variant
        let names = compared(&vs);
        let tags: Vec<Tags> = vs.iter().map(DoorVariant::tags).collect();
        for v in &front {
            let tv = v.tags();
            assert!(!vs.iter().zip(&tags).any(|(o, to)| o.key != v.key && beats(o, v, to, &tv, &names)));
        }
        // a cloned variant with more wood and the same rest is dominated
        let mut worse = vs[0].clone();
        worse.key = "zz.worse".into();
        worse.num += 100;
        for (n, q) in worse.q.iter_mut() {
            if n == "wood_kg" {
                *q = q.map(|x| x.map(|(lo, hi)| (lo + 1e6, hi + 1e6)));
            }
        }
        let both = vec![vs[0].clone(), worse];
        let p = pareto(&both);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].key, vs[0].key);
    }

    #[test]
    fn fabric_parts() {
        let mut f = facts(&[], &[], None);
        f.climate.biome = Some(we_contracts::keys::BiomeKey::new("taiga").unwrap());
        f.tech = vec![pk("iron_smelting")];
        for k in ["walls", "roof", "hearth"] {
            let r = EnvironBuilt.choose(&pk(k), &f);
            valid(&r);
            let Some(PartSpec::Other { kind, params }) = &r.spec else { panic!("{k}: {r:?}") };
            assert_eq!(kind.as_str(), k);
            assert!(!params.is_empty() && r.hours.lo >= 0.0);
            assert!(r.choice.key.is_some());
        }
        let w = EnvironBuilt.choose(&pk("walls"), &f);
        assert_eq!(w.choice.key.as_ref().unwrap().as_str(), "walls.log");
        assert!(w.choice.estimated.iter().any(|e| e.as_str() == "fell"));
        f.tech = vec![pk("modern")];
        let h = EnvironBuilt.choose(&pk("hearth"), &f);
        assert!(h.spec.is_none() && h.dropped.iter().any(|d| d.why.as_str() == "modern_heating"));
        assert_eq!(tier_of_facts(&f), TechTier::Modern);
        assert!((wall_hours_m3(WallMat::Adobe) - (5.0 / 2.6 + 1.71)).abs() < 1e-12);
        let mut est = Vec::new();
        let earth = wall_work_h(WallMat::Adobe, 2.6, 0.4, 4.0, false, 0.0, &[], &mut est);
        assert!((earth.0 - 5.0).abs() < 1e-12 && (earth.1 - (5.0 + 2.6 * 1.71)).abs() < 1e-9 && est.is_empty());
        let stone = wall_work_h(WallMat::Stone, 1.0, 0.5, 4.0, true, 0.0, &[], &mut est);
        assert!((stone.0 - (52.5 + 4.0 * 2.4)).abs() < 1e-9 && est.is_empty(), "Pegoretti with iron tools");
        let _ = wall_work_h(WallMat::Stone, 1.0, 0.5, 4.0, false, 0.0, &[], &mut est);
        assert_eq!(est, vec!["work.walls.stone".to_string()]);
    }

    #[test]
    fn ties_are_decided_deterministically() {
        let woods = ["wood_oak_white", "wood_spruce_w", "wood_ash_white"];
        let mut f = facts(&woods, &["split", "saw", "hew", "drill", "hammer"], None);
        f.tech = vec![pk("iron")];
        let a = EnvironBuilt.choose(&pk("door"), &f);
        let mut f2 = f.clone();
        f2.tools.reverse();
        let b = EnvironBuilt.choose(&pk("door"), &f2);
        assert_eq!(a, b, "order-independent");
        valid(&a);
        assert!(a.spec.is_some(), "a spec exists whenever a variant does");
        assert!(!a.choice.tie);
        if a.choice.front.len() > 1 {
            assert!(a.dropped.iter().any(|d| d.what.as_str() == "built.choice" && d.why.as_str() == "tie_broken_by_wood"));
            let (vs, _) = EnvironBuilt.door_variants("door", &f);
            let front = pareto(&vs);
            let min_wood = front.iter().map(|v| wood_hi(v)).fold(f64::INFINITY, f64::min);
            let chosen = vs.iter().find(|v| Some(v.key.as_str()) == a.choice.key.as_ref().map(|k| k.as_str())).unwrap();
            assert_eq!(wood_hi(chosen), min_wood);
        }
        let mut g = f.clone();
        g.econ = Some(BuiltEcon { income_h: None, cash: None, free_h: Some(500.0) });
        let c = EnvironBuilt.choose(&pk("door"), &g);
        valid(&c);
        assert!(c.spec.is_some());
    }
}
