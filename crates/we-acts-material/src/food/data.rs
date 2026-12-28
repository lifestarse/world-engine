//! Food tables (s12 3.1.1): foods (38 rows), tools, classes (40), traces and the spoilage constants,
//! embedded and validated once (s12 3.1.6).
//!
//! Sources kept from the original tables: USDA SR orders of magnitude for kcal and water [unverified],
//! the Q10 rule of microbial growth (Q10 2-3), WHO mature breast milk 65-70 kcal/100 mL, food-poisoning
//! epidemiology orders for the risk per meal [unverified].

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Closed set of food properties (s12 3.1.1 FoodProp). \[NEW\] "alcoholic" is added for fermented drinks, "fungus_food"
/// for who lives on fungi, and "staple" for what a people prepares and sells as its own daily food: everybody eats it.
pub const FOOD_PROPS: &[&str] = &[
    "edible",
    "drinkable",
    "pourable",
    "liquid",
    "boilable",
    "cookable",
    "sliceable",
    "peelable",
    "guttable",
    "pluckable",
    "butcherable",
    "washable",
    "mixable",
    "kneadable",
    "saltable",
    "smokable",
    "dryable",
    "fermentable",
    "grindable",
    "crackable",
    "churnable",
    "meltable",
    "steepable",
    "perishable",
    "dry_store",
    "raw_meat",
    "herbivore_food",
    "carnivore_food",
    "fragile",
    "cooked",
    "fermented",
    "salt",
    "fat",
    "alcoholic",
    "staple",
    "fungus_food",
];

/// Tool capabilities (s12 3.1.1 ToolCap).
pub const TOOL_CAPS: &[&str] = &[
    "edge",
    "pot",
    "pan",
    "skewer",
    "container",
    "lid",
    "cloth",
    "grind",
    "crush",
    "churn",
    "surface",
    "store",
    "full",
];
/// Heat modes.
pub const HEAT_MODES: &[&str] = &[
    "boil",
    "fry",
    "roast",
    "smoke",
    "bake_embers",
    "bake",
    "melt",
    "melt_soft",
    "dry",
    "thaw",
];
/// Passive kinds.
pub const PASSIVE: &[&str] = &["cook", "dry", "ferment", "melt", "chill", "thaw", "steep"];
/// Work units.
pub const UNITS: &[&str] = &["kg", "item", "l", "fixed", "milk"];
/// Step roles of the plans.
pub const STEP_ROLES: &[&str] = &[
    "patient",
    "instrument",
    "material",
    "source",
    "recipient",
    "destination",
    "actor",
    "place",
];

/// Spoil kind of a food.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpoilKind {
    Rot,
    Mould,
    Sour,
    None,
}

/// One food row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoodDef {
    pub kcal_100g: f64,
    pub water_pct: f64,
    pub unit_kg: f64,
    pub props: Vec<String>,
    pub shelf_h: f64,
    pub spoil_kind: SpoilKind,
    pub raw_risk: f64,
    /// Base minutes per method for 1 kg; "core_c" is informational.
    #[serde(default)]
    pub cook: BTreeMap<String, f64>,
    #[serde(default)]
    pub into: BTreeMap<String, String>,
    #[serde(default)]
    pub needs_water: BTreeMap<String, f64>,
    #[serde(default, rename = "yield")]
    pub yield_: BTreeMap<String, f64>,
    #[serde(default)]
    pub ferment_h: Option<f64>,
    #[serde(default)]
    pub ferment_needs: Option<String>,
    #[serde(default)]
    pub sours_into: Option<String>,
    #[serde(default)]
    pub melt_c: Option<f64>,
    #[serde(default)]
    pub ethanol_g_per_kg: f64,
}

impl FoodDef {
    pub fn has(&self, prop: &str) -> bool {
        self.props.iter().any(|p| p == prop)
    }
}

/// One food tool row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDef {
    pub caps: Vec<String>,
    #[serde(default = "one")]
    pub pace: f64,
    #[serde(default)]
    pub improvised: bool,
    #[serde(default)]
    pub vessel_l: Option<f64>,
}

fn one() -> f64 {
    1.0
}

/// Hand milking per species (s12 3.1.1 milk table) [unverified].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MilkDef {
    pub l_per_min: f64,
    pub l_per_milking: f64,
    pub kick: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkillPace {
    pub points: Vec<(f64, f64)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Breastfeed {
    pub ml: f64,
    pub kcal_100ml: f64,
}

/// tools.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolsFile {
    pub tools: BTreeMap<String, ToolDef>,
    pub heat_modes: BTreeMap<String, Vec<String>>,
    pub heat_pace: BTreeMap<String, f64>,
    pub milk: BTreeMap<String, MilkDef>,
    pub skill_pace: SkillPace,
    pub breastfeed: Breastfeed,
    pub place_water: Vec<String>,
    pub place_cold: Vec<String>,
    pub beast_milk: BTreeMap<String, String>,
    pub beast_diet: BTreeMap<String, String>,
    pub diet: BTreeMap<String, Vec<String>>,
}

/// Needs of a class.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FoodNeed {
    pub hands: u8,
    pub prop: Vec<String>,
    pub tool: Vec<String>,
    pub water: bool,
    pub heat: Vec<String>,
    pub material: Vec<String>,
    pub beast_milk: bool,
    pub cold: bool,
    pub frost: bool,
    pub surface: bool,
    pub mouth: bool,
    pub recipient: bool,
    pub lactating: bool,
    pub infant: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Work {
    pub unit: String,
    pub s: f64,
}

/// One food class (classes.json).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoodClass {
    pub roles: BTreeMap<String, String>,
    pub need: FoodNeed,
    pub steps: Vec<(String, String)>,
    pub work: Work,
    #[serde(default)]
    pub passive: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub attend: Option<bool>,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub difficulty: Option<String>,
    pub met: String,
    #[serde(default)]
    pub sign: BTreeMap<String, String>,
    #[serde(default)]
    pub traces: Vec<String>,
    pub result: String,
    #[serde(default)]
    pub fail: BTreeMap<String, String>,
    #[serde(default)]
    pub society: Option<String>,
    #[serde(default)]
    pub resolve: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceDef {
    pub sense: String,
    pub fade_h: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClassesFile {
    pub classes: BTreeMap<String, FoodClass>,
    pub traces: BTreeMap<String, TraceDef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DryRate {
    pub base_h: f64,
    pub sun: f64,
    pub fire: f64,
    pub rh_slow_at: f64,
    pub rh_mult: f64,
    pub cold_c: f64,
    pub cold_mult: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FermentC {
    pub low: f64,
    pub high: f64,
    pub best: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChillC {
    pub cold_c: f64,
    pub freeze_c: f64,
}

/// spoil.json: spoilage, storage and poisoning constants (s12 3.1.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpoilFile {
    pub q10: f64,
    pub ref_c: f64,
    pub freeze_c: f64,
    pub frozen_rate: f64,
    pub max_c: f64,
    pub life_mult: BTreeMap<String, f64>,
    pub levels: Vec<(String, f64)>,
    pub risk_permille: BTreeMap<String, f64>,
    pub kind_risk: BTreeMap<String, f64>,
    pub onset_min: BTreeMap<String, (f64, f64)>,
    pub severity_cut: BTreeMap<String, f64>,
    pub rotten_shift: f64,
    pub duration_min: BTreeMap<String, f64>,
    pub fluid_loss_ml: BTreeMap<String, f64>,
    pub taste_share: f64,
    pub spit_cut: f64,
    pub vomit_window_min: f64,
    pub vomit_cut: f64,
    pub boil_kills_raw: bool,
    pub dry_rate: DryRate,
    pub ferment_c: FermentC,
    pub chill: ChillC,
    pub salt_frac: f64,
    pub burn_after: f64,
    pub under_cook_risk_share: f64,
    /// Risk of one meal of a thing that is itself toxic, per mille \[unverified\].
    pub poisonous_permille: f64,
    /// Share of its energy raw meat loses as dripping fat on dry heat, 0..1 \[unverified\].
    pub drip_kcal_share: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodsFile {
    pub foods: BTreeMap<String, FoodDef>,
}

/// All food tables.
#[derive(Clone, Debug, PartialEq)]
pub struct FoodData {
    pub foods: BTreeMap<String, FoodDef>,
    pub tools: ToolsFile,
    pub classes: BTreeMap<String, FoodClass>,
    pub traces: BTreeMap<String, TraceDef>,
    pub spoil: SpoilFile,
}

pub const FOODS_JSON: &str = include_str!("../../data/food_foods.json");
pub const TOOLS_JSON: &str = include_str!("../../data/food_tools.json");
pub const CLASSES_JSON: &str = include_str!("../../data/food_classes.json");
pub const SPOIL_JSON: &str = include_str!("../../data/food_spoil.json");

impl FoodData {
    /// Parse the four tables.
    pub fn parse(foods: &str, tools: &str, classes: &str, spoil: &str) -> Result<FoodData, String> {
        let f: FoodsFile = serde_json::from_str(foods).map_err(|e| format!("food foods: {e}"))?;
        let t: ToolsFile = serde_json::from_str(tools).map_err(|e| format!("food tools: {e}"))?;
        let c: ClassesFile =
            serde_json::from_str(classes).map_err(|e| format!("food classes: {e}"))?;
        let s: SpoilFile = serde_json::from_str(spoil).map_err(|e| format!("food spoil: {e}"))?;
        let d = FoodData {
            foods: f.foods,
            tools: t,
            classes: c.classes,
            traces: c.traces,
            spoil: s,
        };
        let errs = d.validate();
        if errs.is_empty() {
            Ok(d)
        } else {
            Err(errs.join("; "))
        }
    }

    /// The s12 3.1.6 validation rules; empty when the tables are consistent.
    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        for (id, f) in &self.foods {
            for p in &f.props {
                if !FOOD_PROPS.contains(&p.as_str()) {
                    e.push(format!("food {id}: unknown prop {p}"));
                }
            }
            if !(f.kcal_100g >= 0.0
                && (0.0..=100.0).contains(&f.water_pct)
                && f.unit_kg > 0.0
                && f.shelf_h >= 0.0
                && f.raw_risk >= 0.0)
            {
                e.push(format!("food {id}: numbers out of range"));
            }
            for t in f
                .into
                .values()
                .chain(f.sours_into.iter())
                .chain(f.ferment_needs.iter())
            {
                if !self.foods.contains_key(t) {
                    e.push(format!("food {id}: target {t} does not exist"));
                }
            }
            let kind = match f.spoil_kind {
                SpoilKind::Rot => "rot",
                SpoilKind::Mould => "mould",
                SpoilKind::Sour => "sour",
                SpoilKind::None => "none",
            };
            if !self.spoil.kind_risk.contains_key(kind) {
                e.push(format!("food {id}: spoil kind {kind} has no risk"));
            }
        }
        for (id, c) in &self.classes {
            for (p, r) in &c.steps {
                if we_acts::Prim::from_key(p).is_none() {
                    e.push(format!("class {id}: unknown primitive {p}"));
                }
                if !STEP_ROLES.contains(&r.as_str()) {
                    e.push(format!("class {id}: unknown step role {r}"));
                }
            }
            if !UNITS.contains(&c.work.unit.as_str()) || !(c.work.s > 0.0) {
                e.push(format!("class {id}: bad work"));
            }
            if let Some(p) = &c.passive {
                if !PASSIVE.contains(&p.as_str()) {
                    e.push(format!("class {id}: unknown passive {p}"));
                }
            }
            if c.skill.is_some() != c.difficulty.is_some() {
                e.push(format!(
                    "class {id}: skill and difficulty must both be set or both null"
                ));
            }
            if let Some(s) = &c.skill {
                if crate::common::skill_of(s).is_none() {
                    e.push(format!("class {id}: unknown skill {s}"));
                }
            }
            if let Some(d) = &c.difficulty {
                if crate::common::difficulty_of(d).is_none() {
                    e.push(format!("class {id}: unknown difficulty {d}"));
                }
            }
            if crate::common::met_of(&c.met).is_none() {
                e.push(format!("class {id}: unknown MET key {}", c.met));
            }
            for t in &c.traces {
                if !self.traces.contains_key(t) {
                    e.push(format!("class {id}: unknown trace {t}"));
                }
            }
            for k in c.fail.keys() {
                if !["-1", "-2", "-3"].contains(&k.as_str()) {
                    e.push(format!("class {id}: bad fail key {k}"));
                }
            }
            for r in &c.resolve {
                if !self.classes.contains_key(r) {
                    e.push(format!("class {id}: resolve target {r} missing"));
                }
            }
            for t in &c.need.tool {
                if !TOOL_CAPS.contains(&t.as_str()) {
                    e.push(format!("class {id}: unknown tool cap {t}"));
                }
            }
            for h in &c.need.heat {
                if !HEAT_MODES.contains(&h.as_str()) {
                    e.push(format!("class {id}: unknown heat mode {h}"));
                }
            }
        }
        for (k, t) in &self.traces {
            if !["sight", "smell", "sound"].contains(&t.sense.as_str()) {
                e.push(format!("trace {k}: bad sense {}", t.sense));
            }
        }
        for (k, tool) in &self.tools.tools {
            for c in &tool.caps {
                if !TOOL_CAPS.contains(&c.as_str()) {
                    e.push(format!("tool {k}: unknown cap {c}"));
                }
            }
        }
        let s = &self.spoil;
        if !(0.0..=1000.0).contains(&s.poisonous_permille) {
            e.push(format!(
                "spoil: poisonous_permille {} is not in 0..=1000",
                s.poisonous_permille
            ));
        }
        if !(0.0..1.0).contains(&s.drip_kcal_share) {
            e.push(format!(
                "spoil: drip_kcal_share {} is not in 0..1",
                s.drip_kcal_share
            ));
        }
        for k in ["spoiled", "raw", "toxic"] {
            if !s.onset_min.contains_key(k) {
                e.push(format!("spoil: onset_min has no {k}"));
            }
        }
        for (k, set) in &self.tools.diet {
            for p in set {
                if !FOOD_PROPS.contains(&p.as_str()) {
                    e.push(format!("diet {k}: unknown prop {p}"));
                }
            }
        }
        for (k, d) in &self.tools.beast_diet {
            if !self.tools.diet.contains_key(d) {
                e.push(format!("beast diet {k}: unknown diet {d}"));
            }
        }
        e
    }
}

static DATA: OnceLock<Result<FoodData, String>> = OnceLock::new();

/// The embedded food tables (checked by the tests of this crate).
#[allow(clippy::panic)]
pub fn data() -> &'static FoodData {
    match DATA.get_or_init(|| FoodData::parse(FOODS_JSON, TOOLS_JSON, CLASSES_JSON, SPOIL_JSON)) {
        Ok(d) => d,
        Err(e) => panic!("embedded food tables are invalid: {e}"),
    }
}
