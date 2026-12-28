//! Food tables (s12 3.1.1): foods (what people know of them and do with them), tools, classes (40), traces and the
//! constants of drying, fermenting, cold and salting, embedded and validated once (s12 3.1.6).
//!
//! What a food is made of, its energy, water and germs, the mass of a piece and the courses of poisoning stand in
//! 'we_contracts::makeup', not here. How long a food must be heated stands nowhere: the laws of matter say it.
//!
//! Source kept from the original tables: WHO mature breast milk 65-70 kcal/100 mL.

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

/// How a food is cooked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CookDef {
    /// The temperature inside, C, at which it is done. Water is done when the germs in it are dead; at its boiling
    /// point it would never be, thin air lowers that.
    pub core_c: f64,
    /// Keys of the methods it can be cooked by ('CookMethod').
    pub ways: Vec<String>,
}

/// One food row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoodDef {
    pub props: Vec<String>,
    /// None: nobody cooks it.
    #[serde(default)]
    pub cook: Option<CookDef>,
    #[serde(default)]
    pub into: BTreeMap<String, String>,
    #[serde(default)]
    pub needs_water: BTreeMap<String, f64>,
    #[serde(default)]
    pub ferment_h: Option<f64>,
    #[serde(default)]
    pub ferment_needs: Option<String>,
    #[serde(default)]
    pub melt_c: Option<f64>,
}

impl FoodDef {
    pub fn has(&self, prop: &str) -> bool {
        self.props.iter().any(|p| p == prop)
    }
    /// Whether it can be cooked by the method of this key.
    pub fn cooks_by(&self, way: &str) -> bool {
        self.cook
            .as_ref()
            .is_some_and(|c| c.ways.iter().any(|w| w == way))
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

/// spoil.json: constants of tasting, vomiting, drying, fermenting, cold and salting (s12 3.1.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpoilFile {
    /// A mouthful on the tip of the tongue, kg, whatever the thing weighs. // [unverified]
    pub taste_kg: f64,
    pub spit_cut: f64,
    pub vomit_window_min: f64,
    pub vomit_cut: f64,
    pub dry_rate: DryRate,
    pub ferment_c: FermentC,
    pub chill: ChillC,
    pub salt_frac: f64,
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
            match &f.cook {
                None if f.has("cookable") => e.push(format!("food {id}: cookable without a way")),
                None => {}
                Some(c) => {
                    if !c.core_c.is_finite() {
                        e.push(format!("food {id}: core_c is no number"));
                    }
                    if c.ways.is_empty() {
                        e.push(format!("food {id}: cooked by no way"));
                    }
                    for w in &c.ways {
                        if super::CookMethod::of(w).is_none() {
                            e.push(format!("food {id}: unknown way {w}"));
                        }
                    }
                }
            }
            // The matter of what is butchered is that of the animal it was.
            if !f.has("butcherable") {
                match we_contracts::makeup::of(id) {
                    None => e.push(format!("food {id}: no make-up row")),
                    Some(m) if !m.unit_kg.is_some_and(|kg| kg > 0.0) => {
                        e.push(format!("food {id}: the make-up row has no unit_kg"));
                    }
                    Some(_) => {}
                }
            }
            for t in f.into.values().chain(f.ferment_needs.iter()) {
                if !self.foods.contains_key(t) {
                    e.push(format!("food {id}: target {t} does not exist"));
                }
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
