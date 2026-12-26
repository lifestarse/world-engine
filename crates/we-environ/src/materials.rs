//! Materials table and the exact material formulas of s09 3.19 (`materials.py`).
//!
//! The table is embedded at build time (`include_str!`) from `data/materials.json` (87 rows, 25 wood_* species rows, every number with
//! its source string) and converted to the contracts `MaterialTable` with typed source marks.
//! The rows are those of the Python reference file. The numbers of the contact laws (`rho_solid`, `e_pa`, `tens_split`, `grain_m`,
//! `hard_pa`, `flake_force`, `cut_j_m2`) are keys added to some of these rows, with cells that were there before unchanged
//! (DECISIONS.md 70). Units: kg/m3, Pa, Pa, m, Pa, multiple of the force on soda-lime glass, J/m2. The plain key is the number of
//! the dry thing, `<key>_wet` that of the wet one. These laws also read `mor`, `moe`, `comp_perp`, `G` and `hardwood`; where a
//! row of theirs had no such cell, it was added as well.
//!
//! The two companion tables (`trees.json`, Lutz et al. 2018; `service_life.json`, FWPA TDG 05 / AS 5604) are embedded too.

use crate::error::{EnvResult, EnvironError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::keys::{MaterialKey, PropKey};
use we_contracts::scales::SourceMark;
use we_contracts::space::{MaterialCell, MaterialTable, Materials, PropValue};
use we_core::math;

/// Rows of the embedded table (checked by build.rs). The spec text (s09 3.19) says 90; the reference
/// `materials.json` it describes has 87 (DECISIONS.md 16), and the embedded file keeps these rows. The keys added to
/// them for the contact laws (DECISIONS.md 70) add no row.
pub const MATERIAL_ROWS: usize = 87;
/// wood_* species rows of the embedded table (spec text says 26; reference file has 25).
pub const WOOD_SPECIES_ROWS: usize = 25;
/// The embedded material table source.
pub const MATERIALS_JSON: &str = include_str!("../data/materials.json");
/// The embedded stem table (Lutz et al. 2018, Global Ecology and Biogeography 27(7):849-864).
pub const TREES_JSON: &str = include_str!("../data/trees.json");
/// The embedded service-life table (FWPA/WoodSolutions TDG 05, AS 5604 table 3.2).
pub const SERVICE_LIFE_JSON: &str = include_str!("../data/service_life.json");

fn bad(table: &'static str, why: impl Into<String>) -> EnvironError {
    EnvironError::Data { table, why: why.into() }
}

/// Source marks found in a citation string (s09 3.19: [P], [S]/[V], [OCR], [P-HTML], [calc]).
pub fn marks_of(src: &str) -> Vec<SourceMark> {
    let mut out = Vec::new();
    let has = |s: &str| src.contains(s);
    if has("[П-HTML]") || has("[P-HTML]") {
        out.push(SourceMark::PrimaryHtml);
    }
    if has("[П]") || has("[P]") || has("[П,") || has("[П ") {
        out.push(SourceMark::Primary);
    }
    if has("[В]") || has("[S]") || has("[В,") {
        out.push(SourceMark::Secondary);
    }
    if has("OCR") {
        out.push(SourceMark::Ocr);
    }
    if has("[расч]") || has("[calc]") {
        out.push(SourceMark::Computed);
    }
    out.sort();
    out.dedup();
    out
}

/// Property key of the JSON name: "G" (specific gravity) is the contracts key "g"; others are unchanged.
pub fn prop_key(name: &str) -> EnvResult<PropKey> {
    let k = if name == "G" { "g".to_string() } else { name.to_ascii_lowercase() };
    PropKey::new(k).map_err(|_| bad("materials", format!("bad property key {name}")))
}

/// Parse and validate a material table in the materials.json schema (I11: every number has a source mark;
/// keys snake_case; no duplicate keys). Duplicate keys are detected by serde_json into a map, so they are
/// checked by scanning the raw text for repeated top-level keys.
pub fn parse_materials(src: &str) -> EnvResult<MaterialTable> {
    let v: serde_json::Value = serde_json::from_str(src).map_err(|e| bad("materials", e.to_string()))?;
    let obj = v.as_object().ok_or_else(|| bad("materials", "top level is not an object"))?;
    let mut table = BTreeMap::new();
    for (mat, row) in obj {
        let key = MaterialKey::new(mat.as_str()).map_err(|_| bad("materials", format!("bad material key {mat}")))?;
        let row = row.as_object().ok_or_else(|| bad("materials", format!("{mat}: row is not an object")))?;
        let mut cells = BTreeMap::new();
        for (p, cell) in row {
            let c = cell.as_object().ok_or_else(|| bad("materials", format!("{mat}.{p}: not an object")))?;
            let src = c.get("src").and_then(|s| s.as_str()).unwrap_or("").to_string();
            let value = match c.get("v") {
                None | Some(serde_json::Value::Null) => PropValue::None,
                Some(serde_json::Value::Number(n)) => PropValue::Num(n.as_f64().ok_or_else(|| bad("materials", format!("{mat}.{p}")))?),
                Some(serde_json::Value::Array(a)) if a.len() == 2 => {
                    let lo = a[0].as_f64().ok_or_else(|| bad("materials", format!("{mat}.{p}: range lo")))?;
                    let hi = a[1].as_f64().ok_or_else(|| bad("materials", format!("{mat}.{p}: range hi")))?;
                    PropValue::Range(lo, hi)
                }
                Some(_) => return Err(bad("materials", format!("{mat}.{p}: value is not a number, a pair or null"))),
            };
            let marks = if value.is_none() { Vec::new() } else { marks_of(&src) };
            let cell = MaterialCell { v: value, marks, src };
            use we_contracts::validate::Record;
            if !cell.errors().is_empty() {
                return Err(bad("materials", format!("{mat}.{p}: a value without a source mark")));
            }
            if cells.insert(prop_key(p)?, cell).is_some() {
                return Err(bad("materials", format!("{mat}.{p}: duplicate property")));
            }
        }
        if table.insert(key, cells).is_some() {
            return Err(bad("materials", format!("duplicate material {mat}")));
        }
    }
    if table.len() != crate::materials_scan::top_level_key_count(src) {
        return Err(bad("materials", "duplicate material keys in the source text"));
    }
    Ok(MaterialTable(table))
}


static TABLE: OnceLock<EnvResult<MaterialTable>> = OnceLock::new();

/// The embedded table, loaded once.
pub fn load() -> EnvResult<&'static MaterialTable> {
    TABLE.get_or_init(|| parse_materials(MATERIALS_JSON)).as_ref().map_err(Clone::clone)
}

/// The embedded table. The JSON is validated by the build script (build.rs, via materials_scan) and again by
/// the crate tests, so a failed load is a broken build, not a runtime condition: it panics loudly instead of
/// silently handing out an empty table.
#[allow(clippy::panic)]
pub fn table() -> &'static MaterialTable {
    match load() {
        Ok(t) => t,
        Err(e) => panic!("embedded materials.json failed to load (build.rs should have caught this): {e}"),
    }
}

/// (lo, hi) of a property of a material in a table; None if absent or null.
pub fn bounds(m: &dyn Materials, mat: &str, prop: &str) -> Option<(f64, f64)> {
    let mk = MaterialKey::new(mat).ok()?;
    let pk = prop_key(prop).ok()?;
    m.prop(&mk, &pk).bounds()
}

/// Midpoint of a property (a number is its own midpoint).
pub fn mid(m: &dyn Materials, mat: &str, prop: &str) -> Option<f64> {
    bounds(m, mat, prop).map(|(a, b)| 0.5 * (a + b))
}

/// Low end of a property.
pub fn low(m: &dyn Materials, mat: &str, prop: &str) -> Option<f64> {
    bounds(m, mat, prop).map(|(a, _)| a)
}

/// Whether a key names wood ("wood" or "wood_*").
pub fn is_wood(mat: &str) -> bool {
    mat == "wood" || mat.starts_with("wood_")
}

/// Whether a wood row is hardwood (property "hardwood" = 1).
pub fn is_hardwood(m: &dyn Materials, mat: &str) -> Option<bool> {
    bounds(m, mat, "hardwood").map(|(a, _)| a >= 0.5)
}

// ---------------------------------------------------------------- wood formulas (Wood Handbook, WH)

/// Wood density at moisture x %, kg/m3: 1000 G (1 + x/100) (s09 3.19).
pub fn wood_rho(g: f64, x_pct: f64) -> f64 {
    1000.0 * g * (1.0 + x_pct / 100.0)
}

/// Wood conductivity across the grain, W/mK: G (0.1941 + 0.004064 x) + 0.01864 (WH4 eq. 4-17; valid G > 0.3,
/// x < 25). None outside the validity range.
pub fn wood_lam(g: f64, x_pct: f64) -> Option<f64> {
    if !(g > 0.3 && (0.0..25.0).contains(&x_pct)) {
        return None;
    }
    Some(g * (0.1941 + 0.004064 * x_pct) + 0.01864)
}

/// Properties of the WH5 table 5-11a regressions.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WoodReg {
    /// Modulus of rupture, kPa.
    Mor,
    /// Modulus of elasticity, MPa.
    Moe,
    /// Work to maximum load, kJ/m3.
    Work,
    /// Compression parallel, kPa.
    Comp,
    /// Compression perpendicular, kPa.
    CompPerp,
    /// Shear parallel, kPa.
    Shear,
    /// Tension perpendicular, kPa.
    TensPerp,
    /// Side hardness, N.
    Hardness,
}

/// (a, b) of a G^b for the columns (soft, wet), (hard, wet), (soft, dry), (hard, dry) (WH5 table 5-11a).
pub fn wood_reg_coef(key: WoodReg) -> [(f64, f64); 4] {
    match key {
        WoodReg::Mor => [(109_700.0, 1.02), (118_800.0, 1.16), (168_700.0, 1.00), (171_200.0, 1.13)],
        WoodReg::Moe => [(16_100.0, 0.76), (13_900.0, 0.72), (20_300.0, 0.83), (16_500.0, 0.70)],
        WoodReg::Work => [(148.0, 1.22), (229.0, 1.52), (173.0, 1.31), (219.0, 1.54)],
        WoodReg::Comp => [(49_600.0, 0.94), (49_000.0, 1.11), (93_200.0, 0.96), (75_900.0, 0.89)],
        WoodReg::CompPerp => [(8_700.0, 1.52), (18_400.0, 2.48), (16_400.0, 1.56), (21_500.0, 2.08)],
        WoodReg::Shear => [(10_900.0, 0.73), (17_800.0, 1.24), (16_500.0, 0.84), (21_900.0, 1.13)],
        WoodReg::TensPerp => [(3_900.0, 0.80), (10_400.0, 1.37), (6_000.0, 1.11), (10_100.0, 1.30)],
        WoodReg::Hardness => [(6_320.0, 1.43), (17_620.0, 2.39), (8_620.0, 1.52), (15_880.0, 2.15)],
    }
}

/// a G^b of WH5 table 5-11a in the table's units (kPa, MPa, kJ/m3, N).
pub fn wood_reg(key: WoodReg, g: f64, hardwood: bool, wet: bool) -> f64 {
    let col = match (hardwood, wet) {
        (false, true) => 0,
        (true, true) => 1,
        (false, false) => 2,
        (true, false) => 3,
    };
    let (a, b) = wood_reg_coef(key)[col];
    a * math::powf(g, b)
}

// ---------------------------------------------------------------- acoustics (NBS BSS 77)

/// Mass law, dB: R = max(0, 20 log10(m'' f) - 48) (m'' kg/m2, f Hz).
pub fn mass_law_db(areal_kg_m2: f64, f_hz: f64) -> f64 {
    let x = areal_kg_m2 * f_hz;
    if !(x > 0.0) {
        return 0.0;
    }
    (20.0 * math::log10(x) - 48.0).max(0.0)
}

/// \[NEW\] Mass law at 500 Hz, the middle of the speech band (s09 6: mass_law(19 kg/m2 door) ~ 31.5 dB).
pub fn mass_law_500_db(areal_kg_m2: f64) -> f64 {
    mass_law_db(areal_kg_m2, 500.0)
}

/// Leak drop, dB: 10 log10(1 + (0.00229/5.08)(L/S) 10^(STC/10)) (NBS BSS 77 eq. 23); L crack length m,
/// S panel area m2.
pub fn leak_drop_db(crack_m: f64, area_m2: f64, stc: f64) -> f64 {
    if !(area_m2 > 0.0) || !(crack_m >= 0.0) {
        return 0.0;
    }
    10.0 * math::log10(1.0 + (0.00229 / 5.08) * (crack_m / area_m2) * math::powf(10.0, stc / 10.0))
}

/// Composite transmission loss of parts (area m2, R dB): -10 log10(sum S 10^(-R/10) / sum S).
pub fn composite_r_db(parts: &[(f64, f64)]) -> Option<f64> {
    let s: f64 = math::sum_neumaier(parts.iter().map(|p| p.0));
    if !(s > 0.0) {
        return None;
    }
    let t = math::sum_neumaier(parts.iter().map(|(a, r)| a * math::powf(10.0, -r / 10.0)));
    Some(-10.0 * math::log10(t / s))
}

/// A measured door of NBS BSS 77: areal mass kg/m2, STC sealed, STC closed (unsealed).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeasuredDoor {
    pub areal_kg_m2: f64,
    pub stc_sealed: f64,
    pub stc_closed: f64,
}

/// Hollow-core wood door: 6.1 kg/m2, STC 21 sealed / 20 closed (BSS 77).
pub const DOOR_HOLLOW: MeasuredDoor = MeasuredDoor { areal_kg_m2: 6.1, stc_sealed: 21.0, stc_closed: 20.0 };
/// Solid wood door: 19 kg/m2, STC 30 / 27 (BSS 77).
pub const DOOR_SOLID: MeasuredDoor = MeasuredDoor { areal_kg_m2: 19.0, stc_sealed: 30.0, stc_closed: 27.0 };
/// Solid door with aluminium skin: STC 42 / 34 (BSS 77); mass not given in the spec [unverified].
pub const DOOR_SOLID_SKIN: MeasuredDoor = MeasuredDoor { areal_kg_m2: 19.0, stc_sealed: 42.0, stc_closed: 34.0 };

// ---------------------------------------------------------------- fasteners (WH8)

/// Fastener of the withdrawal formulas.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FastenerLaw {
    Nail,
    RingNail,
    Spike,
    Screw,
}

/// Withdrawal resistance, N: p = k G^n D L with D and L (penetration) in mm (WH8 eq. 8-1a ff.): nail 54.12 G^2.5,
/// ring-shank nail 77.57 G^2, spike 45.51 G^2, screw 108.25 G^2. Inputs in m. None for bad inputs.
pub fn withdrawal_n(kind: FastenerLaw, g: f64, d_m: f64, l_m: f64) -> Option<f64> {
    if !(g > 0.0 && d_m > 0.0 && l_m > 0.0) {
        return None;
    }
    let (k, n) = match kind {
        FastenerLaw::Nail => (54.12, 2.5),
        FastenerLaw::RingNail => (77.57, 2.0),
        FastenerLaw::Spike => (45.51, 2.0),
        FastenerLaw::Screw => (108.25, 2.0),
    };
    Some(k * math::powf(g, n) * d_m * 1000.0 * l_m * 1000.0)
}

/// Lateral load coefficients K (nail, screw) of WH8 table 8-4 for a species group by G.
pub fn lateral_k(g: f64, hardwood: bool) -> Option<(f64, f64)> {
    let rows: &[(f64, f64, f64, f64)] = if hardwood {
        &[(0.33, 0.47, 50.04, 23.17), (0.48, 0.56, 69.50, 31.99), (0.57, 0.74, 94.52, 44.13)]
    } else {
        &[(0.29, 0.42, 50.04, 23.17), (0.43, 0.47, 62.55, 29.79), (0.48, 0.52, 76.45, 36.40)]
    };
    rows.iter().find(|r| g >= r.0 && g <= r.1).map(|r| (r.2, r.3))
}

/// Lateral load at 0.38 mm slip, N: nail K D^1.5, screw K D^2 (D mm, WH8 table 8-4).
pub fn lateral_n(kind: FastenerLaw, g: f64, hardwood: bool, d_m: f64) -> Option<f64> {
    let (kn, ks) = lateral_k(g, hardwood)?;
    let d = d_m * 1000.0;
    match kind {
        FastenerLaw::Screw => Some(ks * d * d),
        _ => Some(kn * math::powf(d, 1.5)),
    }
}

/// Lateral limit of a nail as a multiple of the 0.38 mm load: 3.5 softwood, 7 hardwood (WH8).
pub fn nail_lateral_limit_n(g: f64, hardwood: bool, d_m: f64) -> Option<f64> {
    lateral_n(FastenerLaw::Nail, g, hardwood, d_m).map(|p| p * if hardwood { 7.0 } else { 3.5 })
}

/// Common wire nail sizes (name, L m, D m), WH8 table 8-1.
pub const NAIL_SIZES: [(&str, f64, f64); 7] = [
    ("6d", 0.0508, 0.00287),
    ("8d", 0.0635, 0.00333),
    ("10d", 0.0762, 0.00376),
    ("12d", 0.0826, 0.00376),
    ("16d", 0.0889, 0.00411),
    ("20d", 0.1016, 0.00488),
    ("30d", 0.1143, 0.00526),
];

/// Lowest peg G (TFEC 1-07).
pub const PEG_G_MIN: f64 = 0.57;
/// Peg diameters tried, m: the TFEC 1-07 validity ends 19 and 32 mm and 25.4 mm between [unverified].
pub const PEG_D_M: [f64; 3] = [0.019, 0.0254, 0.032];

/// Peg yield stress, Pa: F_vp = 9.41e6 Gp^0.926 Gt^0.778 (TFEC 1-07); valid if Gp >= 0.57 and Gp >= Gt.
pub fn peg_fvp_pa(g_peg: f64, g_timber: f64) -> Option<f64> {
    if !(g_peg >= PEG_G_MIN && g_peg >= g_timber && g_timber > 0.0) {
        return None;
    }
    Some(9.41e6 * math::powf(g_peg, 0.926) * math::powf(g_timber, 0.778))
}

/// Double-shear capacity of a peg, N: Z in [D^2 F/2, pi D^2 F/2] (TFEC 1-07); D 19-32 mm.
pub fn peg_double_shear_n(d_m: f64, g_peg: f64, g_timber: f64) -> Option<(f64, f64)> {
    if !(0.019 - 1e-12..=0.032 + 1e-12).contains(&d_m) {
        return None;
    }
    let f = peg_fvp_pa(g_peg, g_timber)?;
    Some((d_m * d_m * f / 2.0, math::PI * d_m * d_m * f / 2.0))
}

/// Pegged joint stiffness, N/m: 19.3e6 Gt (TFEC 1-07).
pub fn peg_joint_stiffness_n_m(g_timber: f64) -> f64 {
    19.3e6 * g_timber
}

// ---------------------------------------------------------------- beams

/// Bending break force of a bar loaded at mid-span, N: F = 2 MOR b h^2 / (3 L).
pub fn bar_bend_n(mor_pa: f64, b_m: f64, h_m: f64, span_m: f64) -> Option<f64> {
    we_contracts::space::bar_break_n(mor_pa, b_m, h_m, span_m)
}

/// Shear break force, N: F = 4 tau b h / 3.
pub fn bar_shear_n(tau_pa: f64, b_m: f64, h_m: f64) -> Option<f64> {
    if [tau_pa, b_m, h_m].iter().all(|x| x.is_finite() && *x > 0.0) {
        Some(4.0 * tau_pa * b_m * h_m / 3.0)
    } else {
        None
    }
}

/// Mid-span deflection under a central load, m: F L^3 / (48 E I), I = b h^3 / 12.
pub fn bar_deflection_m(force_n: f64, span_m: f64, moe_pa: f64, b_m: f64, h_m: f64) -> Option<f64> {
    let i = b_m * h_m * h_m * h_m / 12.0;
    if !(moe_pa > 0.0 && i > 0.0) {
        return None;
    }
    Some(force_n * span_m * span_m * span_m / (48.0 * moe_pa * i))
}

// ---------------------------------------------------------------- trees

/// One forest plot of Lutz et al. 2018.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TreePlot {
    pub biome: String,
    pub n1: f64,
    pub n60: f64,
    pub d50_cm: f64,
    pub biomass_t_ha: f64,
    #[serde(default)]
    pub src: String,
}

/// A climate zone of Lutz et al. 2018 (stems >= 1 cm per ha).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TreeZone {
    pub n1: f64,
    #[serde(default)]
    pub src: String,
}

/// The stem table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trees {
    pub src: String,
    pub plots: BTreeMap<String, TreePlot>,
    pub zones: BTreeMap<String, TreeZone>,
}

static TREES: OnceLock<EnvResult<Trees>> = OnceLock::new();

/// The embedded stem table.
pub fn trees() -> EnvResult<&'static Trees> {
    TREES.get_or_init(|| serde_json::from_str(TREES_JSON).map_err(|e| bad("trees", e.to_string()))).as_ref().map_err(Clone::clone)
}

/// Stems with diameter >= d per ha: N = n1 d^(-ln(n1/n60)/ln 60) (d in cm; power law through the 1 cm and 60 cm
/// counts). None when n60 <= 0 (no stems that thick) or n1 <= 0.
pub fn stems_per_ha(n1: f64, n60: f64, d_cm: f64) -> Option<f64> {
    if !(n1 > 0.0 && n60 > 0.0 && d_cm >= 1.0) {
        return None;
    }
    let k = math::ln(n1 / n60) / math::ln(60.0);
    Some(n1 * math::powf(d_cm, -k))
}

/// \[NEW\] Mean of the plots of a biome key (planet biome snake_case): (n1, n60). None if no plot.
pub fn biome_stems(biome: &str) -> Option<(f64, f64)> {
    let t = trees().ok()?;
    let rows: Vec<&TreePlot> = t.plots.values().filter(|p| p.biome == biome).collect();
    if rows.is_empty() {
        return None;
    }
    let n = rows.len() as f64;
    Some((rows.iter().map(|p| p.n1).sum::<f64>() / n, rows.iter().map(|p| p.n60).sum::<f64>() / n))
}

// ---------------------------------------------------------------- service life

/// Exposure of a wooden part (AS 5604 table 3.2 columns).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exposure {
    Sheltered,
    Above,
    Ground,
}

#[derive(Clone, Debug, Deserialize)]
struct LifeCell {
    v: (f64, Option<f64>),
}

#[derive(Clone, Debug, Deserialize)]
struct ServiceLifeRaw {
    table_3_2: BTreeMap<String, BTreeMap<Exposure, LifeCell>>,
    #[serde(default)]
    species_class: BTreeMap<String, u8>,
}

/// The service-life table: durability class 1..4 -> exposure -> (lo, hi open) earth years.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceLife {
    pub classes: BTreeMap<u8, BTreeMap<Exposure, (f64, Option<f64>)>>,
    pub species_class: BTreeMap<String, u8>,
}

static LIFE: OnceLock<EnvResult<ServiceLife>> = OnceLock::new();

/// The embedded service-life table.
pub fn service_life() -> EnvResult<&'static ServiceLife> {
    LIFE.get_or_init(|| {
        let raw: ServiceLifeRaw = serde_json::from_str(SERVICE_LIFE_JSON).map_err(|e| bad("service_life", e.to_string()))?;
        let mut classes = BTreeMap::new();
        for (k, row) in raw.table_3_2 {
            let c: u8 = k.parse().map_err(|_| bad("service_life", format!("class {k}")))?;
            classes.insert(c, row.into_iter().map(|(e, cell)| (e, cell.v)).collect());
        }
        Ok(ServiceLife { classes, species_class: raw.species_class })
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// \[NEW\] Heartwood durability class of a wood row when the embedded species map has none (EN 350-style
/// grouping folded onto AS 5604 classes 1..4) [unverified]: white oak, chestnut, western red cedar class 2;
/// Douglas fir, tamarack, Scots/red/southern pine class 3; everything else (spruces, birches, aspen, beech, ash,
/// maple, elm, tulip, hemlock, generic wood) class 4; tropical hardwood class 1.
pub fn durability_class(mat: &str) -> Option<u8> {
    if !is_wood(mat) {
        return None;
    }
    if let Ok(t) = service_life() {
        if let Some(c) = t.species_class.get(mat) {
            return Some(*c);
        }
    }
    Some(match mat {
        "wood_tropical" => 1,
        "wood_oak_white" | "wood_chestnut" | "wood_cedar_red" => 2,
        "wood_douglas" | "wood_tamarack" | "wood_pine_scots" | "wood_pine_red" | "wood_pine_south" | "wood_pine_pond" => 3,
        _ => 4,
    })
}

/// Service life of a wooden part in earth years: (lo, hi open).
pub fn part_life_y(mat: &str, exposure: Exposure) -> Option<(f64, Option<f64>)> {
    let c = durability_class(mat)?;
    service_life().ok()?.classes.get(&c)?.get(&exposure).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_loads_and_validates() {
        let t = load().expect("embedded materials");
        // s09 3.19 says 90 rows / 26 wood_* rows; the reference data file has 87 / 25 (DECISIONS.md 16). The
        // embedded file has the same rows; some of them carry added keys (DECISIONS.md 70).
        assert_eq!(t.0.len(), MATERIAL_ROWS, "{} rows", t.0.len());
        assert_eq!(t.0.keys().filter(|k| k.as_str().starts_with("wood_")).count(), WOOD_SPECIES_ROWS);
        assert_eq!(crate::materials_scan::validate_raw(MATERIALS_JSON), Ok((MATERIAL_ROWS, WOOD_SPECIES_ROWS)));
        for (k, row) in &t.0 {
            assert!(we_contracts::keys::is_slug(k.as_str()));
            for c in row.values() {
                assert!(c.v.is_none() || !c.marks.is_empty(), "{k}: number without mark");
            }
        }
        assert!(mid(t, "wood_oak_white", "G").is_some());
        assert!(mid(t, "brick", "lam").is_some());
        assert_eq!(is_hardwood(t, "wood_oak_white"), Some(true));
        assert_eq!(is_hardwood(t, "wood_spruce_w"), Some(false));
    }

    /// A cell of the embedded table; a cell that is not there fails the test.
    fn cell(mat: &str, prop: &str) -> &'static MaterialCell {
        let key = prop_key(prop).unwrap();
        let row = table().0.iter().find(|(k, _)| k.as_str() == mat).map(|(_, r)| r);
        row.and_then(|r| r.get(&key)).unwrap_or_else(|| panic!("no cell {mat}.{prop}"))
    }

    #[test]
    fn every_number_of_the_contact_laws_is_marked_or_a_named_gap() {
        const NO_WOOD: &[&str] = &["rho_solid", "e_pa", "tens_split", "grain_m", "hard_pa", "flake_force", "mor", "comp_perp", "cut_j_m2"];
        const WOOD: &[&str] = &["g", "hardwood", "moe", "mor", "cut_j_m2"];
        let rows = [
            ("flint", NO_WOOD),
            ("limestone", NO_WOOD),
            ("sandstone", NO_WOOD),
            ("granite", NO_WOOD),
            ("wood_pine_red", WOOD),
            ("grass", NO_WOOD),
            ("hide", NO_WOOD),
        ];
        for (mat, props) in rows {
            for prop in props {
                let c = cell(mat, prop);
                if c.v.is_none() {
                    let why = c.src.strip_prefix("no number: ").unwrap_or("");
                    assert!(!why.trim().is_empty(), "{mat}.{prop}: a gap without a reason");
                } else {
                    assert!(!c.marks.is_empty(), "{mat}.{prop}: a number without a mark");
                }
            }
        }
        // what was not measured stays a gap
        for mat in ["limestone", "sandstone", "granite"] {
            assert!(cell(mat, "flake_force").v.is_none(), "{mat}.flake_force");
        }
        for mat in ["grass", "hide"] {
            assert!(NO_WOOD.iter().all(|p| cell(mat, p).v.is_none()), "{mat}");
        }
        // the contact laws know a wood by its cell g, with a number or without one
        for (mat, row) in table().0.iter().filter(|(k, _)| k.as_str().starts_with("wood_")) {
            assert!(row.contains_key(&prop_key("g").unwrap()) && row.contains_key(&prop_key("hardwood").unwrap()), "{mat}");
        }
        // SI units: a value left in g/cm3, MPa, GPa or mm breaks one of these
        for mat in ["flint", "limestone", "sandstone", "granite"] {
            let b = |p: &str| bounds(table(), mat, p).unwrap_or_else(|| panic!("{mat}.{p} is a gap"));
            let (rho, e, tens, grain, hard) = (b("rho_solid"), b("e_pa"), b("tens_split"), b("grain_m"), b("hard_pa"));
            assert!(rho.0 > 2000.0 && rho.1 < 3000.0, "{mat}: {rho:?}");
            assert!(tens.0 > 1e6 && tens.1 < hard.0 && hard.1 < e.0 && e.1 < 1e11, "{mat}: {tens:?} {hard:?} {e:?}");
            assert!(grain.0 >= 1e-6 && grain.1 <= 1e-3, "{mat}: {grain:?}");
        }
        // the wet limestone is softer than the dry one, by the ratio of one block of it
        let (dry, wet) = (mid(table(), "limestone", "e_pa").unwrap(), mid(table(), "limestone", "e_pa_wet").unwrap());
        assert!((wet / dry - 31.1 / 33.2).abs() < 1e-3, "{wet} against {dry}");
        // measured on Scots pine, carried over to red pine: the cell says so
        assert_eq!(cell("wood_pine_red", "cut_j_m2").v, cell("wood_pine_scots", "cut_j_m2").v);
        assert!(cell("wood_pine_red", "cut_j_m2").src.contains("[unverified]") && !cell("wood_pine_scots", "cut_j_m2").src.contains("[unverified]"));
    }

    /// The choice of construction, the dwelling and the daylight read these cells: a number in one of them would
    /// change ordinary worlds, so the contact laws have keys of their own.
    #[test]
    fn the_empty_cells_of_the_reference_table_stay_empty() {
        for (mat, prop) in [
            ("flint", "rho"),
            ("granite", "rho"),
            ("granite", "lam"),
            ("sandstone", "rho"),
            ("sandstone", "lam"),
            ("sandstone", "comp"),
            ("stone", "rho"),
            ("stone", "lam"),
            ("stone", "comp"),
            ("stone", "refl"),
            ("grass", "rho"),
        ] {
            assert!(cell(mat, prop).v.is_none(), "{mat}.{prop}");
        }
        let (_, stone) = table().0.iter().find(|(k, _)| k.as_str() == "stone").unwrap();
        assert!(stone.values().all(|c| c.v.is_none()), "the unnamed stone has no numbers");
    }

    #[test]
    fn duplicate_keys_refused() {
        let src = r#"{"a": {"rho": {"v": 1, "src": "[П] x"}}, "a": {"rho": {"v": 2, "src": "[П] y"}}}"#;
        assert!(parse_materials(src).is_err());
        let ok = r#"{"a": {"rho": {"v": 1, "src": "[П] x"}}, "b": {"rho": {"v": null, "src": ""}}}"#;
        assert_eq!(parse_materials(ok).unwrap().0.len(), 2);
        let unmarked = r#"{"a": {"rho": {"v": 1, "src": "nothing"}}}"#;
        assert!(parse_materials(unmarked).is_err());
        assert!(parse_materials(r#"{"Bad": {}}"#).is_err());
    }

    #[test]
    fn formulas() {
        assert!((wood_rho(0.5, 12.0) - 560.0).abs() < 1e-9);
        assert!((wood_lam(0.5, 12.0).unwrap() - (0.5 * (0.1941 + 0.004064 * 12.0) + 0.01864)).abs() < 1e-12);
        assert!(wood_lam(0.2, 12.0).is_none());
        let m = mass_law_500_db(19.0);
        assert!((m - 31.55).abs() < 0.1, "{m}");
        assert_eq!(mass_law_db(0.0, 500.0), 0.0);
        // door strength example of s09 6: two screws 4.17 x 19 mm in G 0.45; the spec prints 3473.3 N, the exact
        // formula 2 * 108.25 * 0.45^2 * 4.17 * 19 gives 3473.54 N (the spec figure is rounded from other inputs)
        let one = withdrawal_n(FastenerLaw::Screw, 0.45, 0.00417, 0.019).unwrap();
        assert!((2.0 * one - 3473.54).abs() < 0.01, "{}", 2.0 * one);
        let n = withdrawal_n(FastenerLaw::Nail, 0.5, 0.00333, 0.03).unwrap();
        assert!((n - 54.12 * we_core::math::powf(0.5, 2.5) * 3.33 * 30.0).abs() < 1e-6);
        assert!(withdrawal_n(FastenerLaw::Nail, 0.0, 0.003, 0.03).is_none());
        // peg: valid only for dense pegs
        assert!(peg_fvp_pa(0.5, 0.4).is_none());
        let (lo, hi) = peg_double_shear_n(0.025, 0.6, 0.45).unwrap();
        assert!(hi > lo && (hi / lo - math::PI).abs() < 1e-9);
        assert!(peg_double_shear_n(0.04, 0.6, 0.45).is_none());
        assert!((bar_bend_n(60e6, 0.1, 0.02, 2.0).unwrap() - 2.0 * 60e6 * 0.1 * 0.0004 / 6.0).abs() < 1e-6);
        assert!(composite_r_db(&[(1.0, 30.0), (1.0, 30.0)]).map(|r| (r - 30.0).abs() < 1e-9).unwrap());
        assert!(composite_r_db(&[(1.0, 30.0), (1.0, 10.0)]).unwrap() < 13.0);
        assert!(leak_drop_db(5.0, 2.0, 30.0) > 0.0);
        assert!(lateral_k(0.5, true).is_some() && lateral_k(0.9, true).is_none());
    }

    #[test]
    fn trees_and_life() {
        let t = trees().unwrap();
        assert!(t.plots.len() >= 10);
        assert!((stems_per_ha(1000.0, 10.0, 1.0).unwrap() - 1000.0).abs() < 1e-9);
        assert!((stems_per_ha(1000.0, 10.0, 60.0).unwrap() - 10.0).abs() < 1e-6);
        assert!(stems_per_ha(1000.0, 0.0, 10.0).is_none());
        assert!(biome_stems("temperate_forest").is_some());
        let l = service_life().unwrap();
        assert_eq!(l.classes.len(), 4);
        assert_eq!(part_life_y("wood_oak_white", Exposure::Sheltered), Some((50.0, None)));
        assert_eq!(part_life_y("wood_spruce_w", Exposure::Above), Some((0.0, Some(7.0))));
        assert!(part_life_y("stone", Exposure::Above).is_none());
    }

    #[test]
    fn marks() {
        assert_eq!(marks_of("[П] WH5"), vec![SourceMark::Primary]);
        assert_eq!(marks_of("[расч] 1120*G; [П] x"), vec![SourceMark::Primary, SourceMark::Computed]);
        assert!(marks_of("[OCR] x").contains(&SourceMark::Ocr));
        assert!(marks_of("[П-HTML] x").contains(&SourceMark::PrimaryHtml));
    }
}
