//! Elements tables (s12 3.5.1): classes.json (24 classes) and world.json (tags, thresholds, work,
//! shelter kinds, place materials, traces, physics).
//!
//! Cited sources (world.json doc): Beaufort scale (wind thresholds), AMS rain-intensity scale,
//! manual earthwork norms ENiR E2-1 (order of magnitude of hand digging rates), US Army survival
//! field manual FM 3-05.70 (shelters and fire), reference thermophysical constants of water.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const CLASSES_JSON: &str = include_str!("../../data/elements_classes.json");
pub const WORLD_JSON: &str = include_str!("../../data/elements_world.json");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Species {
    pub hands: u8,
    #[serde(default)]
    pub ability: Option<String>,
    #[serde(default)]
    pub beast_ok: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanStepDef {
    pub p: String,
    #[serde(default)]
    pub roles: BTreeMap<String, String>,
    #[serde(default)]
    pub manner: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Signature {
    #[serde(default)]
    pub sight: Option<String>,
    #[serde(default)]
    pub sound: Option<String>,
    #[serde(default)]
    pub smell: Option<String>,
}

/// One elements class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElClass {
    pub key: String,
    pub species: Species,
    pub needs: Vec<String>,
    pub plan: Vec<PlanStepDef>,
    #[serde(default)]
    pub port: Option<String>,
    #[serde(default)]
    pub port_alt: BTreeMap<String, String>,
    #[serde(default)]
    pub skill: Option<String>,
    pub difficulty: String,
    #[serde(default)]
    pub shifts: Vec<(String, i32)>,
    pub work: String,
    pub met: (String, Option<String>),
    #[serde(default)]
    pub process: bool,
    #[serde(default)]
    pub signature: Signature,
    #[serde(default)]
    pub traces: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub spoil: Option<String>,
    #[serde(default)]
    pub injury: Option<String>,
    #[serde(default)]
    pub society: Vec<String>,
    #[serde(default)]
    pub offer: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClassesFile {
    pub family: String,
    pub classes: Vec<ElClass>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thresholds {
    pub rain_mm_h: f64,
    pub heavy_rain_mm_h: f64,
    pub wind_ms: f64,
    pub strong_wind_ms: f64,
    pub dark_lux: f64,
    pub cold_water_c: f64,
    pub cold_air_c: f64,
    pub hot_air_c: f64,
    pub fast_water_ms: f64,
    pub shallow_wades: Vec<String>,
    pub deep_wades: Vec<String>,
    pub warm_reach_m: f64,
    pub fire_reach_m: f64,
    pub hand_factor_cold: f64,
    pub snow_we_mm_min: f64,
    pub dry_fire_w: f64,
}

/// A "by" value: seconds or "step".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ByVal {
    Secs(f64),
    Word(String),
}

/// One work entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkDef {
    /// seconds | move | step | energy | volume | bail | thickness.
    pub kind: String,
    #[serde(default)]
    pub base: Option<f64>,
    #[serde(default)]
    pub by: BTreeMap<String, ByVal>,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub mult: BTreeMap<String, f64>,
    #[serde(default)]
    pub per_kg: Option<f64>,
    #[serde(default)]
    pub plus: Option<String>,
    #[serde(default)]
    pub port_decides: bool,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub amount_m3: Option<f64>,
    #[serde(default)]
    pub amount_m3_per_m: Option<f64>,
    #[serde(default)]
    pub default_m: Option<f64>,
    #[serde(default)]
    pub rate_m3_h: BTreeMap<String, f64>,
    #[serde(default)]
    pub dip_s: Option<f64>,
    #[serde(default)]
    pub default_kg: Option<f64>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub default_cm: Option<f64>,
    #[serde(default)]
    pub rate_cm_min: BTreeMap<String, f64>,
    #[serde(default)]
    pub hole_m: Option<f64>,
}

impl WorkDef {
    /// \[NEW\] The earth this work moves, m3, by the amount asked for: metres of a ditch, else the volume itself.
    pub fn earth_m3(&self, amount: Option<f64>) -> f64 {
        match self.amount_m3_per_m {
            Some(per) => per * amount.or(self.default_m).unwrap_or(1.0),
            None => amount.or(self.amount_m3).unwrap_or(0.1),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShelterKind {
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default)]
    pub needs_tag: Option<String>,
    pub against: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceWater {
    pub kinds: BTreeMap<String, String>,
    pub tags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceDef {
    pub sense: String,
    pub fade_h: f64,
    #[serde(default = "one")]
    pub rain_mult: f64,
    #[serde(default = "one")]
    pub wind_mult: f64,
    #[serde(default)]
    pub snow_covers: bool,
    #[serde(default)]
    pub feature: bool,
    #[serde(default)]
    pub refreeze: bool,
}

fn one() -> f64 {
    1.0
}

/// Physical constants of water for the ports. The boiling point is none of them: it goes by the air pressure
/// of the place (`ports::LocalPorts::boil_c`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Physics {
    pub water_c_j_kg_k: f64,
    pub ice_c_j_kg_k: f64,
    pub fusion_j_kg: f64,
    pub vaporization_j_kg: f64,
    pub new_snow_kg_m3: f64,
    pub water_kg_l: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorldFile {
    pub tags: BTreeMap<String, Vec<String>>,
    pub kind_tags: BTreeMap<String, Vec<String>>,
    pub thresholds: Thresholds,
    pub work: BTreeMap<String, WorkDef>,
    pub shelter_kinds: BTreeMap<String, ShelterKind>,
    pub shelter_topics: Vec<String>,
    pub place_water: PlaceWater,
    pub place_materials: BTreeMap<String, Vec<String>>,
    pub surface_materials: BTreeMap<String, Vec<String>>,
    pub traces: BTreeMap<String, TraceDef>,
    pub physics: Physics,
}

/// All element tables.
#[derive(Clone, Debug, PartialEq)]
pub struct ElData {
    pub classes: BTreeMap<String, ElClass>,
    pub world: WorldFile,
}

/// Shelter kinds in their fixed order.
pub const SHELTER_ORDER: [&str; 5] = [
    "windbreak",
    "lean_to",
    "debris_hut",
    "snow_trench",
    "sheet_tarp",
];
/// Need keys known to the judge.
pub const NEEDS: &[&str] = &[
    "able",
    "hands",
    "ability",
    "breath",
    "load_ok",
    "fuel",
    "flame_source",
    "not_underwater",
    "air_for_fire",
    "fire_lit_reach",
    "fire_reach",
    "fire_reach_any",
    "fire_lit_near",
    "fire_carrier",
    "patient_held_or_near",
    "dry_source",
    "not_raining_open",
    "fireproof_container",
    "water_in_container",
    "lit_light_held",
    "container",
    "water_source",
    "outdoors",
    "flowing_shallow",
    "dam_material",
    "diggable",
    "standing_water",
    "bail_or_dig",
    "ice_here",
    "ice_tool",
    "snow_or_ice_at_hand",
    "cover_or_lee",
    "shelter_material",
    "wallow_medium",
];

impl ElData {
    /// Parse the two tables; an inconsistent set ('validate') is an error.
    pub fn parse(classes: &str, world: &str) -> Result<ElData, String> {
        let c: ClassesFile =
            serde_json::from_str(classes).map_err(|e| format!("elements classes: {e}"))?;
        let world: WorldFile =
            serde_json::from_str(world).map_err(|e| format!("elements world: {e}"))?;
        let mut classes = BTreeMap::new();
        for k in c.classes {
            if classes.insert(k.key.clone(), k).is_some() {
                return Err("duplicate elements class".into());
            }
        }
        let d = ElData { classes, world };
        let errs = d.validate();
        if errs.is_empty() {
            Ok(d)
        } else {
            Err(errs.join("; "))
        }
    }

    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        for (k, c) in &self.classes {
            if !k.starts_with("el.") {
                e.push(format!("{k}: class ids start with el."));
            }
            for n in &c.needs {
                if !NEEDS.contains(&n.as_str()) {
                    e.push(format!("{k}: unknown need {n}"));
                }
            }
            for s in &c.plan {
                if we_acts::Prim::from_key(&s.p).is_none() {
                    e.push(format!("{k}: unknown primitive {}", s.p));
                }
            }
            if !self.world.work.contains_key(&c.work) {
                e.push(format!("{k}: unknown work {}", c.work));
            }
            if crate::common::met_of(&c.met.0).is_none() {
                e.push(format!("{k}: unknown met {}", c.met.0));
            }
            if c.skill
                .as_deref()
                .is_some_and(|s| crate::common::skill_of(s).is_none())
                || crate::common::difficulty_of(&c.difficulty).is_none()
            {
                e.push(format!("{k}: bad skill/difficulty"));
            }
            for (g, ts) in &c.traces {
                if !["full", "partial", "spoil", "injury"].contains(&g.as_str()) {
                    e.push(format!("{k}: bad grade {g}"));
                }
                for t in ts {
                    if !self.world.traces.contains_key(t) {
                        e.push(format!("{k}: unknown trace {t}"));
                    }
                }
            }
        }
        for (k, t) in &self.world.traces {
            if crate::common::Sense::of(&t.sense).is_none() {
                e.push(format!("trace {k}: unknown sense {:?}", t.sense));
            }
        }
        for s in SHELTER_ORDER {
            if !self.world.shelter_kinds.contains_key(s) {
                e.push(format!("shelter kind {s} missing"));
            }
        }
        e
    }
}

static DATA: OnceLock<Result<ElData, String>> = OnceLock::new();

/// The embedded tables.
#[allow(clippy::panic)]
pub fn data() -> &'static ElData {
    match DATA.get_or_init(|| ElData::parse(CLASSES_JSON, WORLD_JSON)) {
        Ok(d) => d,
        Err(e) => panic!("embedded elements tables are invalid: {e}"),
    }
}
