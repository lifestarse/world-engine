//! Craft tables (s12 3.3.1): actions (24 classes + tempo), materials (38), things (156 rows, caps,
//! heat table, part words) and recipes (~60 products). Embedded JSON, validated by the tests.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const ACTIONS_JSON: &str = include_str!("../../data/craft_actions.json");
pub const MATERIALS_JSON: &str = include_str!("../../data/craft_materials.json");
pub const THINGS_JSON: &str = include_str!("../../data/craft_things.json");
pub const RECIPES_JSON: &str = include_str!("../../data/craft_recipes.json");

/// Tempo constants (actions.json tempo).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tempo {
    pub skill_ref: f64,
    pub skill_floor: f64,
    pub skill_cap: f64,
    pub fine_floor: f64,
    pub dark_lux: f64,
    pub dim_lux: f64,
    pub tired_level: u8,
    pub max_hard_alt: u8,
    pub part_min_kg: f64,
}

/// Effect kinds of craft classes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectKind {
    Split,
    Mark,
    Make,
    Transform,
    Join,
    Repair,
    Dismantle,
}

/// Plan phases.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Before,
    During,
    After,
}

/// A tool requirement: proper cap, substitute caps with multipliers, quality with no tool (None = impossible).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub need: String,
    #[serde(default)]
    pub alt: BTreeMap<String, f64>,
    #[serde(default)]
    pub none: Option<f64>,
}

/// tool field: absent/null, a spec, or "by_group".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ToolField {
    ByGroup(String),
    Spec(ToolSpec),
}

/// An extra tool (anvil, mold, tongs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoreTool {
    pub cap: String,
    #[serde(default)]
    pub none: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatientSpec {
    #[serde(default)]
    pub props_any: Vec<String>,
    #[serde(default)]
    pub form_any: Vec<String>,
    #[serde(default)]
    pub caps_any: Vec<String>,
    #[serde(default)]
    pub state_any: Vec<String>,
    #[serde(default)]
    pub parts: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Needs {
    #[serde(default)]
    pub thread: bool,
    #[serde(default)]
    pub substance_any: Vec<String>,
    #[serde(default)]
    pub substance_optional: bool,
    #[serde(default)]
    pub second: bool,
}

/// Organ-specific capabilities (teeth as an edge).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrganCaps {
    #[serde(default)]
    pub max_hard: u8,
    #[serde(flatten)]
    pub caps: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BodySpec {
    pub hands: u8,
    #[serde(default)]
    pub fine: bool,
    pub manip: Vec<String>,
    #[serde(default)]
    pub body_caps: BTreeMap<String, OrganCaps>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaceSpec {
    #[serde(default)]
    pub surface: bool,
    #[serde(default)]
    pub ground: bool,
    /// "need" | "material" | "opt".
    #[serde(default)]
    pub water: Option<String>,
    #[serde(default)]
    pub vessel: bool,
    /// "forge" | "melt" | "fire" | "glue" | "opt_bend".
    #[serde(default)]
    pub heat: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkSpec {
    /// "fixed" | "area" | "mass" | "by_group".
    pub scale: String,
    #[serde(default = "one")]
    pub ref_kg: f64,
    #[serde(default)]
    pub s: f64,
    #[serde(default)]
    pub passive_s: f64,
}

fn one() -> f64 {
    1.0
}

/// Repair overrides by material group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupSpec {
    #[serde(default)]
    pub tool: Option<ToolSpec>,
    #[serde(default)]
    pub needs: Needs,
    #[serde(default)]
    pub tools_more: Vec<MoreTool>,
    #[serde(default)]
    pub heat: Option<String>,
    pub s: f64,
    #[serde(default = "one")]
    pub ref_kg: f64,
    pub scale: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SenseSpec {
    #[serde(default)]
    pub sight: Option<String>,
    #[serde(default)]
    pub sound: Option<String>,
    #[serde(default)]
    pub smell: Option<String>,
    #[serde(default)]
    pub loud: u8,
}

/// One craft class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftClass {
    #[serde(default)]
    pub patient: PatientSpec,
    #[serde(default)]
    pub tool: Option<ToolField>,
    #[serde(default)]
    pub tools_more: Vec<MoreTool>,
    #[serde(default)]
    pub needs: Needs,
    pub body: BodySpec,
    #[serde(default)]
    pub place: PlaceSpec,
    pub work: WorkSpec,
    #[serde(default)]
    pub passive_by: BTreeMap<String, f64>,
    pub met: String,
    pub difficulty: String,
    pub effect: EffectKind,
    #[serde(default)]
    pub mark: Option<String>,
    #[serde(default)]
    pub waste: Option<f64>,
    pub plan: Vec<(String, String, Phase)>,
    #[serde(default)]
    pub trace: Option<String>,
    #[serde(default)]
    pub sense: SenseSpec,
    #[serde(default)]
    pub injury: Option<String>,
    #[serde(default)]
    pub by_group: BTreeMap<String, GroupSpec>,
    #[serde(default)]
    pub lift: bool,
    #[serde(default)]
    pub force: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionsFile {
    pub tempo: Tempo,
    pub effect_kinds: Vec<EffectKind>,
    pub classes: BTreeMap<String, CraftClass>,
    #[serde(default)]
    pub primitives: serde_json::Value,
    pub phases: Vec<Phase>,
    pub plan_roles: Vec<String>,
}

/// A craft material (craft props only; physics lives in we-environ materials).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub group: String,
    pub hard: u8,
    pub props: Vec<String>,
    #[serde(default)]
    pub forge_c: Option<f64>,
    #[serde(default)]
    pub melt_c: Option<f64>,
    #[serde(default)]
    pub fire_c: Option<f64>,
    #[serde(default)]
    pub glue_c: Option<f64>,
    #[serde(default)]
    pub needs_water: bool,
}

impl Material {
    pub fn temp(&self, key: &str) -> Option<f64> {
        match key {
            "forge_c" => self.forge_c,
            "melt_c" => self.melt_c,
            "fire_c" => self.fire_c,
            "glue_c" => self.glue_c,
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialsFile {
    pub materials: BTreeMap<String, Material>,
}

/// One thing row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThingRow {
    pub mat: String,
    pub form: String,
    #[serde(default)]
    pub caps: BTreeMap<String, f64>,
    #[serde(default)]
    pub parts: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThingsFile {
    pub caps: Vec<String>,
    pub things: BTreeMap<String, ThingRow>,
    pub place_water: Vec<String>,
    pub heat_c: BTreeMap<String, f64>,
    pub bellows_heat_c: f64,
    pub place_heat: BTreeMap<String, String>,
    pub lift_per_grip: f64,
    pub part_word: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Input {
    pub mat_any: Vec<String>,
    pub kg: f64,
    #[serde(default)]
    pub form_any: Vec<String>,
}

/// One product recipe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    pub cls: String,
    #[serde(default)]
    pub inputs: Vec<Input>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default, rename = "yield")]
    pub yield_: Option<f64>,
    #[serde(default)]
    pub mass_kg: Option<f64>,
    pub kind: String,
    pub size: String,
    #[serde(default)]
    pub work_s: Option<f64>,
    #[serde(default)]
    pub fine: bool,
    #[serde(default)]
    pub mat_from_input: bool,
    /// "place" or absent (hand).
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub room_m2: Option<f64>,
    #[serde(default)]
    pub tool_none_ok: bool,
    #[serde(default)]
    pub lift: bool,
    #[serde(default)]
    pub spec: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecipesFile {
    pub recipes: BTreeMap<String, Recipe>,
}

/// All craft tables.
#[derive(Clone, Debug, PartialEq)]
pub struct CraftData {
    pub actions: ActionsFile,
    pub materials: BTreeMap<String, Material>,
    pub things: ThingsFile,
    pub recipes: BTreeMap<String, Recipe>,
}

impl CraftData {
    pub fn parse(
        actions: &str,
        materials: &str,
        things: &str,
        recipes: &str,
    ) -> Result<CraftData, String> {
        let actions: ActionsFile =
            serde_json::from_str(actions).map_err(|e| format!("craft actions: {e}"))?;
        let materials: MaterialsFile =
            serde_json::from_str(materials).map_err(|e| format!("craft materials: {e}"))?;
        let things: ThingsFile =
            serde_json::from_str(things).map_err(|e| format!("craft things: {e}"))?;
        let recipes: RecipesFile =
            serde_json::from_str(recipes).map_err(|e| format!("craft recipes: {e}"))?;
        Ok(CraftData {
            actions,
            materials: materials.materials,
            things,
            recipes: recipes.recipes,
        })
    }

    /// Referential integrity of the tables.
    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        let caps = &self.things.caps;
        let cap_ok = |c: &str| caps.iter().any(|x| x == c);
        for (k, c) in &self.actions.classes {
            if !self.actions.effect_kinds.contains(&c.effect) {
                e.push(format!("{k}: effect not listed"));
            }
            if crate::common::met_of(&c.met).is_none() {
                e.push(format!("{k}: unknown met {}", c.met));
            }
            if crate::common::difficulty_of(&c.difficulty).is_none() {
                e.push(format!("{k}: unknown difficulty"));
            }
            for (p, r, _) in &c.plan {
                if we_acts::Prim::from_key(p).is_none() {
                    e.push(format!("{k}: unknown primitive {p}"));
                }
                if !self.actions.plan_roles.contains(r) {
                    e.push(format!("{k}: unknown plan role {r}"));
                }
            }
            let mut specs: Vec<&ToolSpec> = Vec::new();
            if let Some(ToolField::Spec(t)) = &c.tool {
                specs.push(t);
            }
            if let Some(ToolField::ByGroup(s)) = &c.tool {
                if s != "by_group" || c.by_group.is_empty() {
                    e.push(format!("{k}: by_group tool without groups"));
                }
            }
            for g in c.by_group.values() {
                specs.extend(g.tool.iter());
                for m in &g.tools_more {
                    if !cap_ok(&m.cap) {
                        e.push(format!("{k}: unknown cap {}", m.cap));
                    }
                }
            }
            for t in specs {
                if !cap_ok(&t.need) || !t.alt.keys().all(|a| cap_ok(a)) {
                    e.push(format!("{k}: unknown tool cap"));
                }
            }
            for m in &c.tools_more {
                if !cap_ok(&m.cap) {
                    e.push(format!("{k}: unknown cap {}", m.cap));
                }
            }
        }
        for (k, t) in &self.things.things {
            if !self.materials.contains_key(&t.mat) {
                e.push(format!("thing {k}: unknown material {}", t.mat));
            }
            for (c, q) in &t.caps {
                if !cap_ok(c) || !(0.0..=1.2).contains(q) {
                    e.push(format!("thing {k}: bad cap {c}={q}"));
                }
            }
            for m in t.parts.keys() {
                if !self.materials.contains_key(m) {
                    e.push(format!("thing {k}: unknown part material {m}"));
                }
            }
        }
        for (k, r) in &self.recipes {
            if !self.actions.classes.contains_key(&r.cls) {
                e.push(format!("recipe {k}: unknown class {}", r.cls));
            }
            for i in &r.inputs {
                for m in &i.mat_any {
                    if !self.materials.contains_key(m) {
                        e.push(format!("recipe {k}: unknown material {m}"));
                    }
                }
            }
            match &r.from {
                Some(f) => {
                    if !self.things.things.contains_key(f)
                        && !self.materials.contains_key(f)
                        && !self.recipes.contains_key(f)
                    {
                        e.push(format!("recipe {k}: unknown from {f}"));
                    }
                    if r.yield_.is_none() {
                        e.push(format!("recipe {k}: transform without yield"));
                    }
                }
                None => {
                    if r.inputs.is_empty() || r.mass_kg.is_none() {
                        e.push(format!("recipe {k}: make recipe needs inputs and mass"));
                    }
                }
            }
        }
        for (m, w) in &self.things.part_word {
            if !self.materials.contains_key(m)
                || !self.things.things.contains_key(w)
                    && !self.recipes.contains_key(w)
                    && w != "offcuts"
                    && w != "patch"
            {
                e.push(format!("part word {m}->{w} unknown"));
            }
        }
        e
    }
}

static DATA: OnceLock<Result<CraftData, String>> = OnceLock::new();

/// The embedded tables.
#[allow(clippy::panic)]
pub fn data() -> &'static CraftData {
    match DATA
        .get_or_init(|| CraftData::parse(ACTIONS_JSON, MATERIALS_JSON, THINGS_JSON, RECIPES_JSON))
    {
        Ok(d) => d,
        Err(e) => panic!("embedded craft tables are invalid: {e}"),
    }
}
