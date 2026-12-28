//! Land and animals tables (s12 3.6.1): classes (30+), crops, beasts, forage, tools, traces.
//!
//! Cited sources in data: agronomy handbooks (seeding rates 100-200 kg/ha, growing-degree sums),
//! medieval European yields (grain 0.6-1.2 t/ha); carcass yields (dressing 0.5-0.6, edible meat
//! 0.35-0.45 of live mass, hide 0.06-0.08); milk (cow 600 kg -> 15-20 L/day, goat 50 kg -> 2-3 L);
//! wool (sheep 60 kg -> 3-5 kg); forage rates (berries 0.5-1.5 kg/h, mushrooms 1-3, brushwood
//! 10-20); hand tool masses; MET from the Compendium of Physical Activities (Ainsworth et al.);
//! 1 MET = 1 kcal/kg/h.

use crate::common::Sense;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const CLASSES_JSON: &str = include_str!("../../data/land_classes.json");
pub const CROPS_JSON: &str = include_str!("../../data/land_crops.json");
pub const BEASTS_JSON: &str = include_str!("../../data/land_beasts.json");
pub const FORAGE_JSON: &str = include_str!("../../data/land_forage.json");
pub const TOOLS_JSON: &str = include_str!("../../data/land_tools.json");
pub const TRACES_JSON: &str = include_str!("../../data/land_traces.json");

/// One tool alternative of a class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolAlt {
    pub tag: String,
    #[serde(default)]
    pub rate: f64,
    #[serde(default)]
    pub met: Option<f64>,
    #[serde(default)]
    pub met_key: Option<String>,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default, rename = "with")]
    pub with_: Option<String>,
    #[serde(default)]
    pub crop: Vec<String>,
    #[serde(default)]
    pub rate_from: Option<String>,
    #[serde(default)]
    pub job_min: Option<f64>,
    #[serde(default)]
    pub job_mult: Option<f64>,
    #[serde(default)]
    pub quality: Option<f64>,
    #[serde(default)]
    pub trap: Option<String>,
    #[serde(default)]
    pub gear: Option<String>,
    #[serde(default)]
    pub range_m: Option<f64>,
    #[serde(default)]
    pub forage: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub tag: String,
    #[serde(default)]
    pub how: Option<String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub bonus: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Body {
    #[serde(default)]
    pub hands: u8,
    #[serde(default)]
    pub grip: f64,
    #[serde(default)]
    pub stand: bool,
    #[serde(default)]
    pub lux: f64,
    #[serde(default)]
    pub fine: bool,
    #[serde(default)]
    pub can: Option<String>,
    #[serde(default)]
    pub diet: Option<String>,
    #[serde(default)]
    pub behave: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaceNeed {
    #[serde(default)]
    pub medium: Vec<String>,
    #[serde(default)]
    pub needs: Option<String>,
    #[serde(default)]
    pub near: Option<String>,
    #[serde(default)]
    pub surface_not: Vec<String>,
    #[serde(default)]
    pub air_min_c: Option<f64>,
}

/// tilled_min is a number or the key "soil.need_tilled".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NumOrKey {
    Num(f64),
    Key(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatientNeed {
    #[serde(default)]
    pub tilled_max: Option<f64>,
    #[serde(default)]
    pub tilled_min: Option<NumOrKey>,
    #[serde(default)]
    pub crop: Option<bool>,
    #[serde(default)]
    pub ripe: Option<bool>,
    #[serde(default)]
    pub weeds_min: Option<f64>,
    #[serde(default)]
    pub alive: Option<bool>,
    #[serde(default)]
    pub tame: Option<bool>,
    #[serde(default)]
    pub tamable: Option<bool>,
    #[serde(default)]
    pub wild: Option<bool>,
    #[serde(default)]
    pub lactating: Option<bool>,
    #[serde(default)]
    pub wool: Option<bool>,
    #[serde(default)]
    pub restrained: Option<bool>,
    #[serde(default)]
    pub draft: Option<bool>,
    #[serde(default)]
    pub harnessed: Option<bool>,
    #[serde(default)]
    pub hurt: Option<bool>,
    #[serde(default)]
    pub butchered: Option<bool>,
    #[serde(default)]
    pub standing: Option<bool>,
    #[serde(default)]
    pub leadable: Option<bool>,
    #[serde(default)]
    pub breeding: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Harm {
    pub key: String,
    pub part: String,
    pub sev: u8,
}

/// One class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaClass {
    /// human | animal.
    pub actor: String,
    pub patient: Vec<String>,
    #[serde(default)]
    pub need: PatientNeed,
    #[serde(default)]
    pub tools: Vec<ToolAlt>,
    #[serde(default)]
    pub material: Option<Material>,
    #[serde(default)]
    pub body: Body,
    #[serde(default)]
    pub place: PlaceNeed,
    /// m2 | kg | cm2 | job | h.
    pub unit: String,
    #[serde(default)]
    pub job_min: Option<f64>,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub difficulty: Option<String>,
    pub op: String,
    #[serde(default)]
    pub met: Option<f64>,
    pub plan: Vec<(String, Vec<String>, String)>,
    #[serde(default)]
    pub traces: Vec<String>,
    #[serde(default)]
    pub sign: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub society: BTreeMap<String, String>,
    #[serde(default)]
    pub harm: Option<Harm>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub kind: String,
    pub how: String,
    pub seed_kg_m2: f64,
    pub base_c: f64,
    pub gdd: f64,
    pub yield_kg_m2: f64,
    pub straw: f64,
    pub frost_c: f64,
    /// Key of the food table for what is harvested; None: it is no food (flax).
    #[serde(default)]
    pub food: Option<String>,
    /// Height of the full-grown plant, m.
    pub height_m: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Weeds {
    pub per_day: f64,
    pub base_c: f64,
    pub loss_full: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaterRules {
    pub loss_per_c_day: f64,
    pub base_c: f64,
    pub rain_per_mm: f64,
    pub l_per_m2: f64,
    pub dry: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Soil {
    pub need_tilled: f64,
    pub revert_per_day: f64,
}

/// What standing water does to a crop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloodRules {
    /// Share of a crop lost in one day wholly under water.
    pub loss_per_day: f64,
    /// Height of the sheaves standing on a field, m.
    pub stook_m: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CropsFile {
    pub crops: BTreeMap<String, Crop>,
    pub weeds: Weeds,
    pub water: WaterRules,
    pub soil: Soil,
    pub flood: FloodRules,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CarcassShares {
    pub meat: f64,
    pub hide: f64,
    pub offal: f64,
    pub blood_l_per_kg: f64,
    pub bone: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Species {
    pub diet: String,
    pub draft: bool,
    pub milk_kg_per_kg_day: f64,
    pub wool_kg_per_kg: f64,
    #[serde(default)]
    pub wool_regrow_days: Option<f64>,
    pub tame_sessions: u32,
    pub flee_m: f64,
    #[serde(default)]
    pub kick: bool,
    #[serde(default)]
    pub bite: bool,
    pub trap: Vec<String>,
    pub stalk: String,
    pub behave: Vec<String>,
    pub lead: bool,
    /// Reference mass of one animal, kg.
    pub kg: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FishRules {
    pub per_h: BTreeMap<String, f64>,
    pub fish_kg: f64,
    pub ref_density: f64,
    pub cold_c: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrapRules {
    pub per_day: BTreeMap<String, f64>,
    pub ref_density: BTreeMap<String, f64>,
    pub tracks_mult: f64,
    pub eaten_days: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BeastsFile {
    pub carcass: CarcassShares,
    pub species: BTreeMap<String, Species>,
    pub fish: FishRules,
    pub trap: TrapRules,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ForageKind {
    pub biomes: Vec<String>,
    pub t_min: f64,
    pub t_max: f64,
    #[serde(default)]
    pub wet: bool,
    #[serde(default)]
    pub dig: bool,
    pub kg_h: f64,
    pub kind: String,
    pub risk: f64,
    #[serde(default)]
    pub tool_tag: Option<String>,
    /// Key of the food table for what is gathered; None: it is no food (brushwood).
    #[serde(default)]
    pub food: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trees {
    pub biomes: BTreeMap<String, f64>,
    pub wood_kg_m3: f64,
    pub height_m_per_d: f64,
    pub branch_share: f64,
    pub cm2_h: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grass {
    pub biomes: Vec<String>,
    pub t_min: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ForageFile {
    pub kinds: BTreeMap<String, ForageKind>,
    pub trees: Trees,
    pub grass: Grass,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub tags: Vec<String>,
    #[serde(default)]
    pub quality: f64,
    #[serde(default)]
    pub kg: f64,
    #[serde(default)]
    pub cap_l: Option<f64>,
    #[serde(default)]
    pub cap_kg: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolsFile {
    pub tools: BTreeMap<String, ToolDef>,
    pub hands: ToolDef,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceKind {
    pub hours: f64,
    #[serde(default = "one")]
    pub rain: f64,
    #[serde(default = "one")]
    pub snow: f64,
    #[serde(default = "one")]
    pub mud: f64,
    pub sense: String,
    pub range_m: f64,
}

fn one() -> f64 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Weather {
    pub rain_mm_h: f64,
    pub snow_mm_h: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TracesFile {
    pub kinds: BTreeMap<String, TraceKind>,
    pub weather: Weather,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ClassesFile {
    classes: BTreeMap<String, LaClass>,
}

/// All land tables.
#[derive(Clone, Debug, PartialEq)]
pub struct LaData {
    pub classes: BTreeMap<String, LaClass>,
    pub crops: CropsFile,
    pub beasts: BeastsFile,
    pub forage: ForageFile,
    pub tools: ToolsFile,
    pub traces: TracesFile,
}

/// Operations known to the engine.
pub const OPS: &[&str] = &[
    "till",
    "sow",
    "weed",
    "water",
    "reap",
    "thresh",
    "fell",
    "gather",
    "hunt",
    "trap_set",
    "trap_check",
    "fish",
    "herd",
    "milk",
    "shear",
    "slaughter",
    "butcher",
    "tame",
    "harness",
    "unharness",
    "treat",
    "feed",
    "lead",
    "graze",
    "dig",
    "mark",
    "groom_beast",
    "nest",
    "display",
    "guard",
];
/// Patient kinds.
pub const PATIENTS: &[&str] = &[
    "plot",
    "tree",
    "forage",
    "creature",
    "herd",
    "carcass",
    "trap",
    "water",
    "tracks",
    "place",
    "self",
    "person",
    "item:sheaves",
];

impl LaData {
    /// Parse the class and the trace table with the other embedded tables; an inconsistent set
    /// ('validate') is an error.
    pub fn parse(classes: &str, traces: &str) -> Result<LaData, String> {
        let c: ClassesFile =
            serde_json::from_str(classes).map_err(|e| format!("land classes: {e}"))?;
        let d = LaData {
            classes: c.classes,
            crops: serde_json::from_str(CROPS_JSON).map_err(|e| format!("land crops: {e}"))?,
            beasts: serde_json::from_str(BEASTS_JSON).map_err(|e| format!("land beasts: {e}"))?,
            forage: serde_json::from_str(FORAGE_JSON).map_err(|e| format!("land forage: {e}"))?,
            tools: serde_json::from_str(TOOLS_JSON).map_err(|e| format!("land tools: {e}"))?,
            traces: serde_json::from_str(traces).map_err(|e| format!("land traces: {e}"))?,
        };
        let errs = d.validate();
        if errs.is_empty() {
            Ok(d)
        } else {
            Err(errs.join("; "))
        }
    }

    /// The row of a trace kind and its sense; a kind without a row, or a sense that is none, is an error.
    pub fn trace_row(&self, kind: &str) -> Result<(&TraceKind, Sense), String> {
        let row = self
            .traces
            .kinds
            .get(kind)
            .ok_or_else(|| format!("unknown trace {kind}"))?;
        let sense = Sense::of(&row.sense)
            .ok_or_else(|| format!("trace {kind}: unknown sense {:?}", row.sense))?;
        Ok((row, sense))
    }

    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        let tags: std::collections::BTreeSet<&String> = self
            .tools
            .tools
            .values()
            .chain(std::iter::once(&self.tools.hands))
            .flat_map(|t| t.tags.iter())
            .collect();
        for (k, c) in &self.classes {
            if !OPS.contains(&c.op.as_str()) {
                e.push(format!("{k}: unknown op {}", c.op));
            }
            for p in &c.patient {
                if !PATIENTS.contains(&p.as_str()) {
                    e.push(format!("{k}: unknown patient {p}"));
                }
            }
            for (p, _, _) in &c.plan {
                if p != "delegate" && we_acts::Prim::from_key(p).is_none() {
                    e.push(format!("{k}: unknown primitive {p}"));
                }
            }
            for t in &c.traces {
                if !self.traces.kinds.contains_key(t) {
                    e.push(format!("{k}: unknown trace {t}"));
                }
            }
            for a in &c.tools {
                let known = tags.contains(&a.tag)
                    || [
                        "container_liquid",
                        "dig",
                        "mow",
                        "weed_tool",
                        "lead",
                        "harness",
                        "slaughter",
                        "skin",
                        "chop",
                        "saw",
                        "cut",
                    ]
                    .contains(&a.tag.as_str())
                    || a.tag.ends_with("_poor")
                    || a.tag == "feed";
                if !known {
                    e.push(format!("{k}: tool tag {} has no tool", a.tag));
                }
                if let Some(s) = &a.skill {
                    if crate::common::skill_of(s).is_none() {
                        e.push(format!("{k}: unknown skill {s}"));
                    }
                }
            }
            if let Some(s) = &c.skill {
                if crate::common::skill_of(s).is_none() {
                    e.push(format!("{k}: unknown skill {s}"));
                }
            }
            if c.skill.is_some() != c.difficulty.is_some() {
                e.push(format!("{k}: skill and difficulty go together"));
            }
            if c.unit == "job" && c.job_min.is_none() && c.tools.iter().all(|t| t.job_min.is_none())
            {
                e.push(format!("{k}: job without job_min"));
            }
        }
        // Every row, and the trace the engine itself leaves (a wounded animal's blood, 'land::ops').
        e.extend(
            self.traces
                .kinds
                .keys()
                .map(String::as_str)
                .chain(["blood"])
                .filter_map(|t| self.trace_row(t).err()),
        );
        for (k, s) in &self.beasts.species {
            if crate::common::difficulty_of(&s.stalk).is_none() {
                e.push(format!("{k}: unknown stalk {}", s.stalk));
            }
            if s.kg <= 0.0 {
                e.push(format!("{k}: an animal of {} kg", s.kg));
            }
            if !s.trap.is_empty() && !self.beasts.trap.ref_density.contains_key(k) {
                e.push(format!("{k}: is trapped but has no reference density"));
            }
        }
        let foods = &crate::food::data().foods;
        let harvest = self
            .crops
            .crops
            .iter()
            .map(|(k, c)| (k, &c.food))
            .chain(self.forage.kinds.iter().map(|(k, x)| (k, &x.food)));
        for (k, food) in harvest {
            if food.as_ref().is_some_and(|x| !foods.contains_key(x)) {
                e.push(format!("{k}: unknown food {food:?}"));
            }
        }
        for (k, c) in &self.crops.crops {
            if c.height_m <= 0.0 {
                e.push(format!("{k}: height {} m", c.height_m));
            }
        }
        let flood = &self.crops.flood;
        if !(0.0..=1.0).contains(&flood.loss_per_day) {
            e.push(format!("flood: loss_per_day {}", flood.loss_per_day));
        }
        if flood.stook_m <= 0.0 {
            e.push(format!("flood: stook_m {}", flood.stook_m));
        }
        for k in self.beasts.trap.ref_density.keys() {
            if !self.beasts.species.contains_key(k) {
                e.push(format!("trap density for unknown species {k}"));
            }
        }
        e
    }
}

static DATA: OnceLock<Result<LaData, String>> = OnceLock::new();

/// The embedded tables.
#[allow(clippy::panic)]
pub fn data() -> &'static LaData {
    match DATA.get_or_init(|| LaData::parse(CLASSES_JSON, TRACES_JSON)) {
        Ok(d) => d,
        Err(e) => panic!("embedded land tables are invalid: {e}"),
    }
}
