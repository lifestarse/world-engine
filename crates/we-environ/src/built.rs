//! Construction choice (s09 3.19, built.choose): variants of a wooden door leaf or window shutter from the
//! residents' bodies, the wood on site, the tools and fasteners. The log is as heavy as the adults can carry
//! (D = sqrt(4M/(pi rho L))); boards are split, hewn or sawn from it, divided until a board no longer holds the
//! strongest push; the leaf must be light enough to hang; nails and pegs are sized from withdrawal and shear.
//! Variants are compared on interval quantities at three comparability levels (same species and way / same
//! species / different species) and the Pareto front decides. Hours per world year come from the sourced work
//! regressions (built_hours) where they apply and from marked \[NEW\] estimates elsewhere.

use crate::built_hours::{self as bh, Stone, Worker};
use crate::dwelling::{
    build_dwelling, AreaKey, DwellingClimate, HousingClass, RoofMat, WallMat, ROOM_MIN_M2,
};
use crate::materials::{
    self, bar_bend_n, is_wood, part_life_y, peg_double_shear_n, withdrawal_n, Exposure,
    FastenerLaw, NAIL_SIZES, PEG_D_M, PEG_G_MIN,
};
use crate::stock::hearth_kind;
use crate::water::pk;
use serde::{Deserialize, Serialize};
use we_checks::body_ref::{anthro, BodyAttr};
use we_contracts::genesis::TechTier;
use we_contracts::keys::{MaterialKey, PropKey};
use we_contracts::scales::{FastenerKind, LifeSource};
use we_contracts::scales::{HearthKind, Market, PriceGood};
use we_contracts::simple::{SimpleMap, SimpleValue};
use we_contracts::space::{
    Built, BuiltChoice, BuiltFacts, BuiltResult, DoorSpec, Dropped, Fastener, Materials, OpenRange,
    PartSpec,
};
use we_core::math;
use we_core::time::JULIAN_YEAR_S;
use we_core::units::G0;

/// Adults from this age (the household norm adult_age) carry the log and hang the leaf [unverified].
pub const ADULT_AGE_Y: f64 = 16.0;
/// Carry limit as a multiple of the body's maximum force / g (Python carry.CARRY_MAX_OF_FORCE): a load on the
/// shoulders is twice what the arms hold.
pub const CARRY_MAX_OF_FORCE: f64 = 2.0;
/// Maximum force of one body, N (hold.max_force_n): grip_kg G0 (mass/70)^(1/3). The grip is measured in kgf, so G0
/// only turns it into newtons: a body is as strong on any planet.
pub fn body_force_n(age_y: f64, kg: f64) -> f64 {
    let m = if kg > 0.0 && kg.is_finite() { kg } else { 70.0 };
    BodyAttr::GripKg.at_age(age_y) * G0 * math::powf(m / 70.0, 1.0 / 3.0)
}
/// Push of a 70 kg body on a door, N.
pub fn push_n(age_y: f64) -> f64 {
    body_force_n(age_y, 70.0)
}
/// Carry limit of a body, kg: CARRY_MAX_OF_FORCE max_force / g under the gravity of the place, m/s2.
pub fn carry_limit_kg(age_y: f64, kg: f64, g_ms2: f64) -> f64 {
    CARRY_MAX_OF_FORCE * body_force_n(age_y, kg) / g_ms2
}
/// Carry limit of a 70 kg body under the gravity of the place, kg.
pub fn carry_kg(age_y: f64, g_ms2: f64) -> f64 {
    carry_limit_kg(age_y, 70.0, g_ms2)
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
    (mass_kg > 0.0 && rho > 0.0 && length_m > 0.0)
        .then(|| math::sqrt(4.0 * mass_kg / (math::PI * rho * length_m)))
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
                Cut {
                    num,
                    t_m: math::PI * d / parts,
                    b_m: d / 2.0,
                    per_log: parts as u32,
                }
            }
            Way::Hew => {
                let t = d / math::SQRT_2;
                Cut {
                    num: 1,
                    t_m: t,
                    b_m: t,
                    per_log: 1,
                }
            }
            Way::Saw => {
                let t = d / f64::from(num);
                Cut {
                    num,
                    t_m: t,
                    b_m: math::sqrt(d * d - t * t),
                    per_log: 1,
                }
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
        let way = if self.bought {
            "bought"
        } else {
            self.way.key()
        };
        (
            format!("{}|{}|{}", self.mat, way, self.num),
            self.mat.clone(),
            format!("{}|{}", self.mat, way),
            format!(
                "{}|{}|{}",
                self.mat,
                fk,
                self.peg_wood.as_deref().unwrap_or("")
            ),
        )
    }
}

/// World years per reference (Julian) year of the part lives; None and a gap when the planet's year is unknown.
fn year_ratio_of(facts: &BuiltFacts, dropped: &mut Vec<Dropped>) -> Option<f64> {
    let y = facts.year_s.filter(|y| y.is_finite() && *y > 0.0);
    if y.is_none() {
        drop(dropped, "year_s", "missing");
    }
    y.map(|y| JULIAN_YEAR_S / y)
}

/// The climate of a dwelling; None and a gap when its mean temperature is unknown.
fn climate_of(facts: &BuiltFacts, dropped: &mut Vec<Dropped>) -> Option<DwellingClimate> {
    if !facts.climate.t_mean_c.is_some_and(f64::is_finite) {
        drop(dropped, "climate.t_mean_c", "missing");
        return None;
    }
    Some(DwellingClimate::from_contract(
        &facts.climate,
        facts.slope_deg,
    ))
}

fn drop(dropped: &mut Vec<Dropped>, what: &str, why: &'static str) {
    if let Ok(w) = PropKey::new(what) {
        dropped.push(Dropped {
            what: w,
            why: pk(why),
        });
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
        self.caps
            .iter()
            .any(|(c, h)| names.contains(&c.as_str()) && *h >= hard)
    }
}

/// The tech tier the facts show: the highest tier whose key is part of a tech node (\"iron_smelting\" -> Iron);
/// none named -> Iron when iron is in reach (market), else Neolithic \[NEW\].
pub fn tier_of_facts(facts: &BuiltFacts) -> TechTier {
    let named = TechTier::ALL
        .iter()
        .rev()
        .copied()
        .find(|t| facts.tech.iter().any(|n| n.as_str().contains(t.key())));
    named.unwrap_or_else(|| {
        if has_market(facts) {
            TechTier::Iron
        } else {
            TechTier::Neolithic
        }
    })
}

fn has_market(facts: &BuiltFacts) -> bool {
    matches!(facts.market, Some(Market::Weekly | Market::Major))
}

/// Metal working in reach: a metal tech node, or a market to buy blades and nails \[NEW\].
pub fn has_metal(facts: &BuiltFacts) -> bool {
    has_market(facts)
        || facts
            .tech
            .iter()
            .any(|t| METAL_WORDS.iter().any(|w| t.as_str().contains(w)))
}

/// Temperature difference of the cold time, K: door_in unknown; t_cold, else t_mean when below the base.
pub fn cold_dt_k(kind: &str, c: &we_contracts::space::Climate) -> Option<f64> {
    if kind == "door_in" {
        return None;
    }
    if let Some(t) = c.t_cold_c.filter(|t| t.is_finite()) {
        return Some((HEATING_BASE_C - t).max(0.0));
    }
    c.t_mean_c
        .filter(|t| t.is_finite() && *t < HEATING_BASE_C)
        .map(|t| HEATING_BASE_C - t)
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
        let exposure = if kind == "door_in" {
            Exposure::Sheltered
        } else {
            Exposure::Above
        };
        let ages: Vec<f64> = facts.bodies.iter().map(|b| b.age_y).collect();
        if facts.bodies.is_empty() {
            drop(dropped, "bodies", "missing");
            return None;
        }
        let g = facts.gravity_ms2.filter(|g| g.is_finite() && *g > 0.0);
        if g.is_none() {
            drop(dropped, "gravity", "missing");
        }
        let year_ratio = year_ratio_of(facts, dropped);
        let (g, year_ratio) = (g?, year_ratio?);
        let workers: Vec<Worker> = facts
            .bodies
            .iter()
            .filter(|b| b.age_y >= ADULT_AGE_Y)
            .map(|b| Worker {
                age_y: b.age_y,
                kg: b.kg,
            })
            .collect();
        // step 1: push = the max force of any resident; log = the adults' carry limits summed; hang = the
        // strongest adult's force / g
        let push = facts
            .bodies
            .iter()
            .map(|b| body_force_n(b.age_y, b.kg))
            .fold(0.0, f64::max);
        let log_kg: f64 = workers
            .iter()
            .map(|w| carry_limit_kg(w.age_y, w.kg, g))
            .sum();
        let hang_kg = workers
            .iter()
            .map(|w| body_force_n(w.age_y, w.kg) / g)
            .fold(0.0, f64::max);
        if !(push > 0.0 && log_kg > 0.0) {
            drop(dropped, "bodies", "no_adult");
            return None;
        }
        let tallest = facts
            .bodies
            .iter()
            .map(|b| b.m)
            .filter(|m| *m > 0.0)
            .fold(0.0, f64::max);
        let tallest = if tallest > 0.0 {
            tallest
        } else {
            anthro::ADULT_HEIGHT_M
        };
        let (width, height) = if kind == "window" {
            // the shutter of the dwelling's room window (s09 3.2 window rule) [NEW: Python sizes 1 m2]
            let climate = climate_of(facts, dropped)?;
            let b = build_dwelling(
                HousingClass::House,
                tier_of_facts(facts),
                &climate,
                facts.bodies.len().max(1) as u32,
                None,
                tallest,
            );
            match b
                .windows
                .get(&AreaKey::Room)
                .filter(|w| w.area_m2 > 0.0 && w.height_m > 0.0)
            {
                Some(w) => (w.area_m2 / w.height_m, w.height_m),
                None => {
                    drop(dropped, "window", "no_window");
                    return None;
                }
            }
        } else {
            // spec: width = max shoulder width, height = max stature, no clearance
            let w = facts
                .bodies
                .iter()
                .map(|b| {
                    anthro::shoulder_width_m(if b.m > 0.0 {
                        b.m
                    } else {
                        anthro::ADULT_HEIGHT_M
                    })
                })
                .fold(0.0, f64::max);
            (w, tallest)
        };
        let woods: Vec<String> = facts
            .raw
            .iter()
            .filter(|(k, v)| **v && is_wood(k.as_str()))
            .map(|(k, _)| k.as_str().to_string())
            .collect();
        let caps: Vec<(String, u8)> = facts
            .tools
            .iter()
            .map(|t| (t.capability.as_str().to_string(), t.hardness))
            .collect();
        let metal = has_metal(facts);
        let nails = metal && caps.iter().any(|(c, _)| NAIL_TOOLS.contains(&c.as_str()));
        let pegs = caps
            .iter()
            .any(|(c, h)| PEG_TOOLS.contains(&c.as_str()) && *h >= WOOD_HARD);
        let dt_k = cold_dt_k(kind, &facts.climate);
        let craft = if facts
            .crafts
            .iter()
            .any(|c| WOOD_CRAFTS.contains(&c.as_str()))
        {
            CRAFT_FACTOR
        } else {
            1.0
        };
        let slope_deg = facts
            .slope_deg
            .filter(|s| (0.0..=90.0).contains(s))
            .unwrap_or(0.0);
        Some(Site {
            exposure,
            ages,
            workers,
            push,
            log_kg,
            hang_kg,
            width,
            height,
            woods,
            caps,
            metal,
            nails,
            pegs,
            year_ratio,
            dt_k,
            craft,
            slope_deg,
        })
    }

    /// Life of a part of wood 'w' in world years and its source.
    fn life(&self, s: &Site, w: &str) -> (OpenRange, LifeSource) {
        match part_life_y(w, s.exposure) {
            Some((lo, hi)) => (
                OpenRange {
                    lo: lo * s.year_ratio,
                    hi: hi.map(|h| h * s.year_ratio),
                },
                LifeSource::Source,
            ),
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
            let mut fits: Vec<(f64, f64)> = NAIL_SIZES
                .iter()
                .filter(|(_, l, _)| *l > t && *l <= 2.0 * t)
                .map(|(_, l, d)| (*l, *d))
                .collect();
            if fits.is_empty() {
                fits = NAIL_SIZES
                    .iter()
                    .filter(|(_, l, _)| *l > t && *l <= t + LEDGER_M)
                    .map(|(_, l, d)| (*l, *d))
                    .collect();
            }
            for (l, d) in fits {
                if let Some(wd) = withdrawal_n(FastenerLaw::Nail, g, d, l - t).filter(|x| *x > 0.0)
                {
                    let n = (s.push / wd).ceil().max(1.0) as u32;
                    out.push(FastOpt {
                        f: Fastener {
                            kind: FastenerKind::Nail,
                            n,
                            d_m: d,
                            l_m: l,
                        },
                        peg_wood: None,
                        one: (wd, wd),
                    });
                }
            }
        }
        if own && s.pegs {
            for pw in &s.woods {
                let Some(gp) = materials::mid(m, pw, "g").filter(|x| *x >= PEG_G_MIN) else {
                    continue;
                };
                for d in PEG_D_M {
                    if let Some(z) = peg_double_shear_n(d, gp, g).filter(|z| z.0 > 0.0) {
                        let n = (s.push / z.0).ceil().max(1.0) as u32;
                        out.push(FastOpt {
                            f: Fastener {
                                kind: FastenerKind::Peg,
                                n,
                                d_m: d,
                                l_m: 2.0 * t,
                            },
                            peg_wood: Some(pw.clone()),
                            one: z,
                        });
                    }
                }
            }
        }
        out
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

type Tags = (String, String, String, String);

#[cfg(test)]
mod tests;

mod door_variants;
pub use door_variants::*;

mod fabric;
pub use fabric::*;

mod matter;
use matter::house_size;
pub use matter::{house_matter, house_outside, HouseOutside, HousePart, HousePartKg};
