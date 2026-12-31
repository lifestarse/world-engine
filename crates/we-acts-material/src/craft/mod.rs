//! Family CRAFT (s12 3.3): cut, saw, plane, drill, forge, cast, mould, fire clay, spin, weave, sew,
//! plait, knot, tan, dye, glue, build, repair, sharpen, polish, bend, knap, felt, dismantle.
//!
//! No product or item exists in code, only in data; materials and tools are described by
//! properties and capabilities with quality factors. Low skill, a poor tool, dark or cold never
//! forbid: they raise difficulty and duration. Only physical impossibility refuses.

pub mod data;
#[cfg(test)]
mod tests;

pub use data::{
    data, CraftClass, EffectKind, GroupSpec, MoreTool, Needs, Phase, Recipe, ToolField, ToolSpec,
};

use crate::common::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::EntityId;
use we_core::id::ActorId;
use we_core::scale::Degree;

/// Share of each input consumed by a spoiled Make (fam_craft_out SPOIL_SHARE) [unverified: estimate].
pub const SPOIL_SHARE: f64 = 0.5;
/// Extension factor of the remaining work on partial success (fam_craft_proc) [unverified: estimate].
pub const PARTIAL_EXTRA: f64 = 1.25;
/// Caps whose use does not depend on the tool being as hard as the patient.
pub const HARDNESS_FREE: &[&str] = &[
    "whet",
    "abrasive",
    "hammer",
    "anvil",
    "loom",
    "spindle",
    "brush",
    "vessel",
    "crucible",
    "vessel_heat",
    "mold",
];
/// Fallback quality of a recipe with tool_none_ok.
pub const TOOL_NONE_OK: f64 = 0.3;
/// No tool does its work better than so many times the usual one.
const BEST: f64 = 1.2;
/// Hours a craft trace lasts: a day, longer with the kilograms worked or lost. [unverified]
pub(crate) const TRACE_BASE_H: f64 = 24.0;

/// A perceived thing (s12 3.3.1 CraftThingFact).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftThing {
    pub id: EntityId,
    /// Thing-row or product word ("knife", "log", "raw_pot").
    pub word: String,
    pub mat: String,
    pub group: String,
    pub form: String,
    pub props: BTreeSet<String>,
    pub caps: BTreeMap<String, f64>,
    pub mass_kg: f64,
    pub broken: bool,
    pub wet: bool,
    pub marks: BTreeSet<String>,
    pub owner: Option<ActorId>,
    pub in_hand: bool,
    pub grips: u8,
    pub parts: BTreeMap<String, f64>,
}

/// Material fallback for words with no thing row.
fn fallback_mat(word: &str) -> &'static str {
    match word {
        w if w.contains("cotton") || w.contains("wool") => "cloth",
        w if w.contains("paper") => "paper",
        w if w.contains("stone") => "stone",
        w if w.contains("iron") || w.contains("steel") => "iron",
        _ => "wood",
    }
}

impl CraftThing {
    /// thing_fact(item, marks): the row by word; "sharp" lifts every cap by 15 % (cap 1.2).
    pub fn of(id: EntityId, word: &str, mass_kg: f64) -> CraftThing {
        let d = data();
        let row = d.things.things.get(word);
        let recipe = d.recipes.get(word);
        let mat = row.map_or_else(
            || {
                recipe
                    .and_then(|r| r.inputs.first())
                    .and_then(|i| i.mat_any.first())
                    .cloned()
                    .unwrap_or_else(|| fallback_mat(word).to_string())
            },
            |r| r.mat.clone(),
        );
        let form = row.map_or_else(
            || {
                if word.starts_with("raw_") {
                    "ware_raw".to_string()
                } else {
                    "piece".to_string()
                }
            },
            |r| r.form.clone(),
        );
        let m = d.materials.get(&mat);
        let mut props: BTreeSet<String> = m
            .map(|m| m.props.iter().cloned().collect())
            .unwrap_or_default();
        if form == "fastener" {
            props.insert("fastener".into());
        }
        CraftThing {
            id,
            word: word.to_string(),
            group: m.map_or_else(|| "wood".to_string(), |m| m.group.clone()),
            mat,
            form,
            props,
            caps: row.map(|r| r.caps.clone()).unwrap_or_default(),
            mass_kg,
            broken: false,
            wet: false,
            marks: BTreeSet::new(),
            owner: None,
            in_hand: false,
            grips: 1,
            parts: row.map(|r| r.parts.clone()).unwrap_or_default(),
        }
    }
    /// The same thing of this stuff and so well made. The caps of a row are those of a usual one; what bites bites by the
    /// hardness of its stuff, and all it does it does as well as it was made.
    #[must_use]
    pub fn made_of(mut self, mat: &str, work: f64) -> CraftThing {
        let Some(m) = data().materials.get(mat) else {
            return self;
        };
        let bite = (1.0 + f64::from(m.hard)) / (1.0 + f64::from(self.hard()));
        for (cap, q) in &mut self.caps {
            let stuff = if HARDNESS_FREE.contains(&cap.as_str()) {
                1.0
            } else {
                bite
            };
            *q = (*q * stuff * work).min(BEST);
        }
        if mat != self.mat {
            self.props = m.props.iter().cloned().collect();
            if self.form == "fastener" {
                self.props.insert("fastener".into());
            }
            self.group.clone_from(&m.group);
            self.mat = mat.to_string();
        }
        self
    }
    #[must_use]
    pub fn held(mut self) -> CraftThing {
        self.in_hand = true;
        self
    }
    #[must_use]
    pub fn mark(mut self, m: &str) -> CraftThing {
        self.marks.insert(m.to_string());
        self
    }
    pub fn hard(&self) -> u8 {
        data().materials.get(&self.mat).map_or(1, |m| m.hard)
    }
    /// Quality of a cap ("sharp" mark x1.15, capped at 1.2). A broken thing is no working tool: None.
    /// What the thing is, whole or broken, is in 'caps'.
    pub fn cap(&self, c: &str) -> Option<f64> {
        if self.broken {
            return None;
        }
        let q = *self.caps.get(c)?;
        Some(if self.marks.contains("sharp") {
            (q * we_contracts::fight::SHARP_EDGE).min(BEST)
        } else {
            q
        })
    }
    fn water(&self) -> bool {
        self.props.contains("water")
    }
}

/// The actor (s12 3.3.1 CraftActor).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftActor {
    pub id: ActorId,
    pub able: bool,
    pub awake: bool,
    pub manip: Vec<String>,
    pub hands_total: u8,
    /// Hand fitness 0..1.
    pub fine: f64,
    /// The species can do fine work.
    pub fine_ok: bool,
    pub lift_kg: f64,
    pub in_water: bool,
    /// 0..4.
    pub exhausted: u8,
    /// 0..100.
    pub skill: f64,
}

impl CraftActor {
    pub fn human(id: ActorId) -> CraftActor {
        CraftActor {
            id,
            able: true,
            awake: true,
            manip: vec!["hands".into(), "teeth".into()],
            hands_total: 2,
            fine: 1.0,
            fine_ok: true,
            lift_kg: 40.0,
            in_water: false,
            exhausted: 0,
            skill: 50.0,
        }
    }
}

/// The place (s12 3.3.1 CraftPlace).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CraftPlace {
    pub id: Option<EntityId>,
    pub heat_c: Option<f64>,
    pub water: bool,
    pub surface: Option<bool>,
    pub ground: Option<bool>,
    pub lux: Option<f64>,
    pub room_m2: Option<f64>,
    pub bellows: bool,
}

impl CraftPlace {
    /// Heat of a source kind or a place kind (smithy -> forge -> 1300 C).
    pub fn heat_of(kind: &str) -> Option<f64> {
        let t = &data().things;
        t.heat_c
            .get(kind)
            .or_else(|| t.place_heat.get(kind).and_then(|k| t.heat_c.get(k)))
            .copied()
    }
    /// Place water by place kind (river, well...).
    pub fn water_kind(kind: &str) -> bool {
        data().things.place_water.iter().any(|k| k == kind)
    }
}

/// Everything the family reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftFacts {
    pub actor: CraftActor,
    pub things: Vec<CraftThing>,
    pub place: CraftPlace,
}

impl CraftFacts {
    pub fn new(actor: CraftActor) -> CraftFacts {
        CraftFacts {
            actor,
            things: Vec::new(),
            place: CraftPlace::default(),
        }
    }
    pub fn thing(&self, id: &EntityId) -> Option<&CraftThing> {
        self.things.iter().find(|t| &t.id == id)
    }
    /// Held first, then by id.
    pub fn ordered(&self) -> Vec<&CraftThing> {
        let mut v: Vec<&CraftThing> = self.things.iter().collect();
        v.sort_by(|a, b| b.in_hand.cmp(&a.in_hand).then_with(|| a.id.cmp(&b.id)));
        v
    }
}

/// A typed craft intent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftFrame {
    pub class: Option<String>,
    pub product: Option<String>,
    pub patient: Option<EntityId>,
    pub instrument: Option<EntityId>,
    pub material: Vec<EntityId>,
    pub second: Option<EntityId>,
    pub amount: u32,
}

impl CraftFrame {
    pub fn class(c: &str) -> CraftFrame {
        CraftFrame {
            class: Some(c.to_string()),
            product: None,
            patient: None,
            instrument: None,
            material: Vec::new(),
            second: None,
            amount: 1,
        }
    }
    pub fn make(product: &str) -> CraftFrame {
        CraftFrame {
            product: Some(product.to_string()),
            ..CraftFrame::class("build")
        }
        .no_class()
    }
    fn no_class(mut self) -> CraftFrame {
        self.class = None;
        self
    }
    #[must_use]
    pub fn on(mut self, p: EntityId) -> CraftFrame {
        self.patient = Some(p);
        self
    }
    #[must_use]
    pub fn with(mut self, t: EntityId) -> CraftFrame {
        self.instrument = Some(t);
        self
    }
    #[must_use]
    pub fn second(mut self, t: EntityId) -> CraftFrame {
        self.second = Some(t);
        self
    }
}

/// An allowed craft act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftRuling {
    pub class: String,
    pub effect: EffectKind,
    pub recipe: Option<String>,
    pub amount: u32,
    pub patient: Option<EntityId>,
    /// Allocated inputs (thing, kg taken).
    pub inputs: Vec<(EntityId, f64)>,
    pub tool: Option<EntityId>,
    pub tool_q: f64,
    pub substitute: bool,
    pub thread: Option<EntityId>,
    pub substance: Option<EntityId>,
    pub second: Option<EntityId>,
    pub organ: String,
    pub check: CheckSpec,
    pub seconds: f64,
    pub passive_s: f64,
    pub quals: Vec<SocialQual>,
}

fn refuse(code: &str) -> FamRefusal {
    FamRefusal::new(CRAFT, code)
}

/// resolve_class(cls, product): the recipe's class wins for build/none and the paired classes.
pub fn resolve_class(cls: Option<&str>, product: &str) -> Option<String> {
    let r = data().recipes.get(product)?;
    match cls {
        None | Some("build") => Some(r.cls.clone()),
        Some(c) if c == r.cls => Some(r.cls.clone()),
        Some(c)
            if [("cut", "plane"), ("mould", "fire_clay"), ("plane", "cut")]
                .contains(&(c, r.cls.as_str())) =>
        {
            Some(r.cls.clone())
        }
        _ => None,
    }
}

/// allocate(recipe, frame): named things first, then held, then id; partial masses; None on shortfall.
pub fn allocate(
    recipe: &Recipe,
    frame: &CraftFrame,
    facts: &CraftFacts,
) -> Option<Vec<(EntityId, f64)>> {
    let named: Vec<&EntityId> = frame
        .patient
        .iter()
        .chain(frame.material.iter())
        .chain(frame.second.iter())
        .collect();
    let mut order: Vec<&CraftThing> = facts.ordered();
    // [NEW] things with tool caps (and the named instrument) are taken last, so that a held hammer
    // is not melted into the nail it is meant to forge.
    order.retain(|t| frame.instrument.as_ref() != Some(&t.id));
    order.sort_by_key(|t| {
        (
            named.iter().position(|n| **n == t.id).unwrap_or(usize::MAX),
            !t.caps.is_empty(),
        )
    });
    let mut used: BTreeSet<EntityId> = BTreeSet::new();
    let mut out = Vec::new();
    for inp in &recipe.inputs {
        let mut need = inp.kg * f64::from(frame.amount.max(1));
        for t in &order {
            if need <= 1e-9 {
                break;
            }
            if used.contains(&t.id)
                || t.broken
                || !inp.mat_any.contains(&t.mat)
                || (!inp.form_any.is_empty() && !inp.form_any.contains(&t.form))
            {
                continue;
            }
            let take = t.mass_kg.min(need);
            if take <= 0.0 {
                continue;
            }
            used.insert(t.id.clone());
            out.push((t.id.clone(), take));
            need -= take;
        }
        if need > 1e-9 {
            return None;
        }
    }
    Some(out)
}

/// pick_tool: the best proper or substitute cap; organ body caps; none quality; refusal.
pub fn pick_tool(
    spec: &ToolSpec,
    pool: &[&CraftThing],
    patient_hard: u8,
    organ: Option<&data::OrganCaps>,
    named: bool,
) -> Result<(Option<EntityId>, f64, bool), FamRefusal> {
    let max_alt = data().actions.tempo.max_hard_alt;
    let free = HARDNESS_FREE.contains(&spec.need.as_str());
    let mut best: Option<(Option<EntityId>, f64, bool)> = None;
    let mut too_soft = false;
    for t in pool {
        if let Some(q) = t.cap(&spec.need) {
            if free || t.hard() >= patient_hard {
                if best.as_ref().is_none_or(|b| q > b.1) {
                    best = Some((Some(t.id.clone()), q, false));
                }
            } else {
                too_soft = true;
            }
        }
        for (c, mult) in &spec.alt {
            if let Some(q) = t.cap(c) {
                if patient_hard <= max_alt && t.hard() >= patient_hard {
                    let q = q * mult;
                    if best.as_ref().is_none_or(|b| q > b.1) {
                        best = Some((Some(t.id.clone()), q, true));
                    }
                }
            }
        }
    }
    if let Some(b) = best {
        return Ok(b);
    }
    if let Some(o) = organ {
        if patient_hard <= o.max_hard {
            if let Some(q) = o.caps.get(&spec.need) {
                return Ok((None, *q, true));
            }
            if let Some(q) = spec
                .alt
                .iter()
                .filter_map(|(c, m)| o.caps.get(c).map(|q| q * m))
                .max_by(f64::total_cmp)
            {
                return Ok((None, q, true));
            }
        }
    }
    if let Some(n) = spec.none {
        return Ok((None, n, true));
    }
    if named {
        return Err(refuse("things.no_tool"));
    }
    Err(refuse(if too_soft {
        "things.tool_too_soft"
    } else {
        "things.no_tool"
    }))
}

/// work_seconds (s12 3.3.2 step 8).
pub fn work_seconds(
    scale: &str,
    s: f64,
    ref_kg: f64,
    mass: f64,
    q: f64,
    skill: f64,
    fine: f64,
    fine_cls: bool,
    recipe_s: Option<f64>,
    amount: u32,
) -> f64 {
    let t = &data().actions.tempo;
    let m = mass.max(1e-3);
    let base = match recipe_s {
        Some(w) => w * f64::from(amount.max(1)),
        None => {
            s * match scale {
                "mass" => m / ref_kg,
                "area" => we_core::math::powf(m / ref_kg, 2.0 / 3.0),
                _ => 1.0,
            }
        }
    };
    let sk = (skill / t.skill_ref).clamp(t.skill_floor, t.skill_cap);
    let hand = if fine_cls {
        fine.max(t.fine_floor)
    } else {
        fine.max(0.5)
    };
    base / (q.max(0.01) * sk * hand)
}

struct Resolved {
    tool: Option<ToolSpec>,
    tools_more: Vec<MoreTool>,
    needs: Needs,
    heat: Option<String>,
    scale: String,
    s: f64,
    ref_kg: f64,
}

/// Craft outcome grade (s12 7.1): <= -4 impossible, >= 2 great, 1 done, -1 partial, -2 spoiled, -3 spoiled + wound.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CraftGrade {
    Great,
    Done,
    Partial,
    Spoiled,
    Wounded,
    Impossible,
}

/// Process phase (s12 3.3.2 proc).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcPhase {
    Active,
    Paused,
    Roll,
    Waiting,
    Done,
}

/// A long craft process: {need_s, done_s, passive_s, waited_s, phase, rolls}.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftProcess {
    pub ruling: CraftRuling,
    pub need_s: f64,
    pub done_s: f64,
    pub passive_s: f64,
    pub waited_s: f64,
    pub phase: ProcPhase,
    pub rolls: u32,
}

/// One craft menu row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftOption {
    pub rank: u8,
    pub frame: CraftFrame,
}

mod judge;
pub use judge::*;

mod outcome;
pub use outcome::*;
