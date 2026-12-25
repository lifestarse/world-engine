//! Family CRAFT (s12 3.3): cut, saw, plane, drill, forge, cast, mould, fire clay, spin, weave, sew,
//! plait, knot, tan, dye, glue, build, repair, sharpen, polish, bend, knap, felt, dismantle.
//!
//! No product or item exists in code, only in data; materials and tools are described by
//! properties and capabilities with quality factors. Low skill, a poor tool, dark or cold never
//! forbid: they raise difficulty and duration. Only physical impossibility refuses.

pub mod data;
#[cfg(test)]
mod tests;

pub use data::{data, CraftClass, EffectKind, GroupSpec, MoreTool, Needs, Phase, Recipe, ToolField, ToolSpec};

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
pub const HARDNESS_FREE: &[&str] = &["whet", "abrasive", "hammer", "anvil", "loom", "spindle", "brush", "vessel", "crucible", "vessel_heat", "mold"];
/// Fallback quality of a recipe with tool_none_ok.
pub const TOOL_NONE_OK: f64 = 0.3;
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
        let mat = row.map_or_else(|| recipe.and_then(|r| r.inputs.first()).and_then(|i| i.mat_any.first()).cloned().unwrap_or_else(|| fallback_mat(word).to_string()), |r| r.mat.clone());
        let form = row.map_or_else(|| if word.starts_with("raw_") { "ware_raw".to_string() } else { "piece".to_string() }, |r| r.form.clone());
        let m = d.materials.get(&mat);
        let mut props: BTreeSet<String> = m.map(|m| m.props.iter().cloned().collect()).unwrap_or_default();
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
        Some(if self.marks.contains("sharp") { (q * 1.15).min(1.2) } else { q })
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
        CraftActor { id, able: true, awake: true, manip: vec!["hands".into(), "teeth".into()], hands_total: 2, fine: 1.0, fine_ok: true, lift_kg: 40.0, in_water: false, exhausted: 0, skill: 50.0 }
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
        t.heat_c.get(kind).or_else(|| t.place_heat.get(kind).and_then(|k| t.heat_c.get(k))).copied()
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
        CraftFacts { actor, things: Vec::new(), place: CraftPlace::default() }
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
        CraftFrame { class: Some(c.to_string()), product: None, patient: None, instrument: None, material: Vec::new(), second: None, amount: 1 }
    }
    pub fn make(product: &str) -> CraftFrame {
        CraftFrame { product: Some(product.to_string()), ..CraftFrame::class("build") }.no_class()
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
        Some(c) if [("cut", "plane"), ("mould", "fire_clay"), ("plane", "cut")].contains(&(c, r.cls.as_str())) => Some(r.cls.clone()),
        _ => None,
    }
}

/// allocate(recipe, frame): named things first, then held, then id; partial masses; None on shortfall.
pub fn allocate(recipe: &Recipe, frame: &CraftFrame, facts: &CraftFacts) -> Option<Vec<(EntityId, f64)>> {
    let named: Vec<&EntityId> = frame.patient.iter().chain(frame.material.iter()).chain(frame.second.iter()).collect();
    let mut order: Vec<&CraftThing> = facts.ordered();
    // [NEW] things with tool caps (and the named instrument) are taken last, so that a held hammer
    // is not melted into the nail it is meant to forge.
    order.retain(|t| frame.instrument.as_ref() != Some(&t.id));
    order.sort_by_key(|t| (named.iter().position(|n| **n == t.id).unwrap_or(usize::MAX), !t.caps.is_empty()));
    let mut used: BTreeSet<EntityId> = BTreeSet::new();
    let mut out = Vec::new();
    for inp in &recipe.inputs {
        let mut need = inp.kg * f64::from(frame.amount.max(1));
        for t in &order {
            if need <= 1e-9 {
                break;
            }
            if used.contains(&t.id) || t.broken || !inp.mat_any.contains(&t.mat) || (!inp.form_any.is_empty() && !inp.form_any.contains(&t.form)) {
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
pub fn pick_tool(spec: &ToolSpec, pool: &[&CraftThing], patient_hard: u8, organ: Option<&data::OrganCaps>, named: bool) -> Result<(Option<EntityId>, f64, bool), FamRefusal> {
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
            if let Some(q) = spec.alt.iter().filter_map(|(c, m)| o.caps.get(c).map(|q| q * m)).max_by(f64::total_cmp) {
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
    Err(refuse(if too_soft { "things.tool_too_soft" } else { "things.no_tool" }))
}

/// work_seconds (s12 3.3.2 step 8).
pub fn work_seconds(scale: &str, s: f64, ref_kg: f64, mass: f64, q: f64, skill: f64, fine: f64, fine_cls: bool, recipe_s: Option<f64>, amount: u32) -> f64 {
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
    let hand = if fine_cls { fine.max(t.fine_floor) } else { fine.max(0.5) };
    base / (q.max(0.01) * sk * hand)
}

struct Resolved {
    cls: String,
    tool: Option<ToolSpec>,
    tools_more: Vec<MoreTool>,
    needs: Needs,
    heat: Option<String>,
    scale: String,
    s: f64,
    ref_kg: f64,
}

/// judge(frame, facts) (s12 3.3.2): pure; the first refusal wins.
pub fn judge(frame: &CraftFrame, facts: &CraftFacts) -> Result<CraftRuling, FamRefusal> {
    let d = data();
    let tempo = &d.actions.tempo;
    // 0. class and product
    let mut cls = frame.class.clone();
    if let Some(p) = &frame.product {
        if !d.recipes.contains_key(p) {
            return Err(refuse("frame.unknown_product"));
        }
        cls = Some(resolve_class(cls.as_deref(), p).ok_or_else(|| refuse("frame.unclear"))?);
    }
    let cls = cls.ok_or_else(|| refuse("frame.unclear"))?;
    let c = d.actions.classes.get(&cls).ok_or_else(|| refuse("frame.unclear"))?;
    let a = &facts.actor;
    // 1. body
    if !a.able {
        return Err(refuse("body.unable"));
    }
    if !a.awake {
        return Err(refuse("body.asleep"));
    }
    let Some(organ) = c.body.manip.iter().find(|o| a.manip.contains(o)).cloned() else { return Err(refuse("body.no_manip")) };
    if a.in_water && cls != "knot" {
        return Err(refuse("body.in_water"));
    }
    let mut recipe_key = frame.product.clone();
    let fine_cls = c.body.fine || recipe_key.as_ref().and_then(|p| d.recipes.get(p)).is_some_and(|r| r.fine);
    if fine_cls && organ == "hands" && !a.fine_ok {
        return Err(refuse("body.no_fine"));
    }
    if a.exhausted >= 4 {
        return Err(refuse("body.too_tired"));
    }
    // 2. effect and recipe choice
    let mut effect = c.effect;
    if let Some(r) = recipe_key.as_ref().and_then(|p| d.recipes.get(p)) {
        effect = if r.from.is_some() { EffectKind::Transform } else { EffectKind::Make };
    }
    if recipe_key.is_none() && matches!(effect, EffectKind::Make | EffectKind::Transform) {
        let found = d.recipes.iter().filter(|(_, r)| r.cls == cls).find(|(_, r)| match &r.from {
            Some(f) => facts.things.iter().any(|t| (&t.word == f || &t.mat == f) && frame.patient.as_ref().is_none_or(|p| *p == t.id)),
            None => allocate(r, frame, facts).is_some(),
        });
        match found {
            Some((k, _)) => recipe_key = Some(k.clone()),
            None => return Err(refuse(if cls == "fire_clay" { "things.not_raw" } else { "things.no_material" })),
        }
    }
    let recipe = recipe_key.as_ref().and_then(|k| d.recipes.get(k));
    // 3. patient and inputs
    let mut inputs: Vec<(EntityId, f64)> = Vec::new();
    let patient: &CraftThing = match effect {
        EffectKind::Transform => {
            let from = recipe.and_then(|r| r.from.clone()).unwrap_or_default();
            let fits = |t: &&CraftThing| t.word == from || t.mat == from;
            match &frame.patient {
                Some(p) => {
                    let t = facts.thing(p).ok_or_else(|| refuse("frame.no_patient"))?;
                    if !fits(&t) {
                        return Err(refuse(if cls == "fire_clay" { "things.not_raw" } else { "things.patient_wrong" }));
                    }
                    t
                }
                None => facts.ordered().into_iter().find(fits).ok_or_else(|| refuse("frame.no_patient"))?,
            }
        }
        EffectKind::Make => {
            let r = recipe.ok_or_else(|| refuse("things.no_material"))?;
            inputs = allocate(r, frame, facts).ok_or_else(|| refuse("things.no_material"))?;
            facts.thing(&inputs[0].0).ok_or_else(|| refuse("things.no_material"))?
        }
        _ => {
            let spec = &c.patient;
            let check = |t: &CraftThing| -> Result<(), &'static str> {
                if !spec.state_any.is_empty() && !(spec.state_any.iter().any(|s| s == "broken") && t.broken) {
                    return Err("things.not_broken");
                }
                if spec.parts && t.parts.is_empty() {
                    return Err("things.no_parts");
                }
                if !spec.form_any.is_empty() && !spec.form_any.contains(&t.form) {
                    return Err("things.not_raw");
                }
                if !spec.caps_any.is_empty() && !spec.caps_any.iter().any(|c| t.caps.contains_key(c)) {
                    return Err("things.no_edge");
                }
                if !spec.props_any.is_empty() && !spec.props_any.iter().any(|p| t.props.contains(p)) {
                    return Err("things.patient_wrong");
                }
                Ok(())
            };
            match &frame.patient {
                Some(p) => {
                    let t = facts.thing(p).ok_or_else(|| refuse("frame.no_patient"))?;
                    check(t).map_err(refuse)?;
                    t
                }
                None => facts.ordered().into_iter().find(|t| check(t).is_ok() && Some(&t.id) != frame.instrument.as_ref()).ok_or_else(|| refuse("frame.no_patient"))?,
            }
        }
    };
    let mut r = Resolved { cls: cls.clone(), tool: None, tools_more: c.tools_more.clone(), needs: c.needs.clone(), heat: c.place.heat.clone(), scale: c.work.scale.clone(), s: c.work.s, ref_kg: c.work.ref_kg };
    if let Some(ToolField::Spec(t)) = &c.tool {
        r.tool = Some(t.clone());
    }
    if effect == EffectKind::Repair {
        let g = c.by_group.get(&patient.group).or_else(|| if ["iron", "copper", "bronze", "tin", "lead"].contains(&patient.mat.as_str()) { c.by_group.get("metal") } else { None });
        let g = g.ok_or_else(|| refuse("things.patient_wrong"))?;
        r.tool = g.tool.clone();
        r.tools_more = g.tools_more.clone();
        r.needs = g.needs.clone();
        r.heat = g.heat.clone();
        r.scale = g.scale.clone();
        r.s = g.s;
        r.ref_kg = g.ref_kg;
    }
    if recipe.is_some_and(|x| x.tool_none_ok) {
        if let Some(t) = &mut r.tool {
            t.none = Some(t.none.unwrap_or(TOOL_NONE_OK));
        }
    }
    let mut used: BTreeSet<EntityId> = inputs.iter().map(|(i, _)| i.clone()).collect();
    used.insert(patient.id.clone());
    // 4. lift
    let heaviest = used.iter().filter_map(|i| facts.thing(i)).map(|t| t.mass_kg).fold(0.0, f64::max);
    if a.lift_kg > 0.0 && heaviest > a.lift_kg && !["fire_clay", "tan", "dye"].contains(&cls.as_str()) {
        return Err(refuse("body.too_heavy"));
    }
    // 5. tools
    let ph = inputs.iter().filter_map(|(i, _)| facts.thing(i)).map(CraftThing::hard).chain(std::iter::once(patient.hard())).max().unwrap_or(0);
    let mut steps = 0;
    let (mut tool, mut q, mut substitute) = (None, 1.0, false);
    if let Some(spec) = &r.tool {
        // A broken thing named as the tool is no tool, and teeth or bare hands do not take its place.
        if frame.instrument.as_ref().and_then(|i| facts.thing(i)).is_some_and(|t| t.broken) {
            return Err(refuse("things.no_tool"));
        }
        let pool: Vec<&CraftThing> = match &frame.instrument {
            Some(i) => facts.thing(i).into_iter().filter(|t| !used.contains(&t.id)).collect(),
            None => facts.ordered().into_iter().filter(|t| !used.contains(&t.id)).collect(),
        };
        // [NEW] body caps of any organ the actor has for this class (teeth cut a rope even when
        // the hands are the first manipulator).
        let organ_caps = c.body.body_caps.get(&organ).or_else(|| c.body.manip.iter().filter(|o| a.manip.contains(o)).find_map(|o| c.body.body_caps.get(o)));
        let (t, qq, alt) = pick_tool(spec, &pool, ph, organ_caps, frame.instrument.is_some())?;
        tool = t;
        q = qq;
        substitute = alt;
        if let Some(t) = &tool {
            used.insert(t.clone());
        }
    }
    for m in &r.tools_more {
        let found = facts.ordered().into_iter().filter(|t| !used.contains(&t.id)).find_map(|t| t.cap(&m.cap).map(|qq| (t.id.clone(), qq)));
        match (found, m.none) {
            (Some((id, qq)), _) => {
                q *= qq.min(1.0);
                used.insert(id);
            }
            (None, None) => return Err(refuse(&format!("things.no_{}", m.cap))),
            (None, Some(n)) => {
                q *= n;
                steps += 1;
            }
        }
    }
    let mut thread = None;
    if r.needs.thread {
        let t = facts.ordered().into_iter().find(|t| !used.contains(&t.id) && t.props.contains("thread")).ok_or_else(|| refuse("things.no_thread"))?;
        thread = Some(t.id.clone());
        used.insert(t.id.clone());
    }
    let mut substance: Option<&CraftThing> = None;
    if !r.needs.substance_any.is_empty() {
        let pool: Vec<&CraftThing> = {
            let mut v = facts.ordered();
            v.sort_by_key(|t| !frame.material.contains(&t.id));
            v
        };
        substance = pool.into_iter().find(|t| {
            !used.contains(&t.id) && r.needs.substance_any.iter().any(|p| t.props.contains(p) || (p == "fastener" && t.form == "fastener") || (p == "rope" && t.mat == "rope"))
        });
        match substance {
            Some(t) => {
                used.insert(t.id.clone());
            }
            None if !r.needs.substance_optional => return Err(refuse("things.no_substance")),
            None => {}
        }
    }
    let mut second = None;
    if r.needs.second || frame.second.is_some() {
        let s = match &frame.second {
            Some(s) => facts.thing(s),
            None => facts.ordered().into_iter().find(|t| !used.contains(&t.id) && c.patient.props_any.iter().any(|p| t.props.contains(p))),
        };
        match s {
            Some(t) => {
                second = Some(t.id.clone());
                used.insert(t.id.clone());
            }
            None if r.needs.second => return Err(refuse("things.no_second")),
            None => {}
        }
    }
    if organ == "hands" {
        let busy: u8 = facts.things.iter().filter(|t| t.in_hand && !used.contains(&t.id)).map(|t| t.grips).sum();
        if a.hands_total.saturating_sub(busy) < c.body.hands {
            return Err(refuse("body.hands_busy"));
        }
    }
    // 6. place
    let p = &facts.place;
    if c.place.surface && p.surface == Some(false) {
        return Err(refuse("place.no_surface"));
    }
    if c.place.ground && p.ground == Some(false) {
        return Err(refuse("place.no_ground"));
    }
    if let (Some(need), Some(have)) = (recipe.and_then(|r| r.room_m2), p.room_m2) {
        if need > have {
            return Err(refuse("place.no_room"));
        }
    }
    let water = p.water || facts.things.iter().any(CraftThing::water);
    match c.place.water.as_deref() {
        Some("need") if !water => return Err(refuse("place.no_water")),
        Some("material") if !patient.wet && !water && d.materials.get(&patient.mat).is_some_and(|m| m.needs_water) => return Err(refuse("things.not_plastic")),
        _ => {}
    }
    if c.place.vessel && !p.water && !facts.things.iter().any(|t| t.cap("vessel").is_some()) {
        return Err(refuse("place.no_vessel"));
    }
    let heat_key = match r.heat.as_deref() {
        Some("forge") => Some("forge_c"),
        Some("melt") => Some("melt_c"),
        Some("fire") => Some("fire_c"),
        Some("glue") => Some("glue_c"),
        _ => None,
    };
    let have_c = p.heat_c.map(|h| if p.bellows { h.max(d.things.bellows_heat_c) } else { h });
    if let Some(key) = heat_key {
        let mats: Vec<String> = if key == "glue_c" {
            substance.map(|s| vec![s.mat.clone()]).unwrap_or_default()
        } else {
            let from_inputs: Vec<String> = inputs.iter().filter_map(|(i, _)| facts.thing(i)).map(|t| t.mat.clone()).filter(|m| d.materials.get(m).and_then(|x| x.temp(key)).is_some()).collect();
            if from_inputs.is_empty() {
                vec![patient.mat.clone()]
            } else {
                from_inputs
            }
        };
        let need_c = mats.iter().filter_map(|m| d.materials.get(m).and_then(|x| x.temp(key))).fold(0.0, f64::max);
        if need_c > 0.0 {
            match have_c {
                None => return Err(refuse("place.no_heat")),
                Some(h) if h < need_c => return Err(refuse("place.heat_low")),
                _ => {}
            }
        }
    }
    // 7. difficulty steps
    if substitute {
        steps += 1;
    }
    if ph >= 2 {
        steps += 1;
    }
    if let Some(lux) = p.lux {
        if lux < tempo.dark_lux {
            steps += if fine_cls { 2 } else { 1 };
        } else if lux < tempo.dim_lux && fine_cls {
            steps += 1;
        }
    }
    if fine_cls && a.fine < 0.5 {
        steps += 1;
    }
    if a.exhausted >= tempo.tired_level {
        steps += 1;
    }
    if cls == "fire_clay" && patient.wet {
        steps += 1;
    }
    if ["sharpen", "bend"].contains(&cls.as_str()) && c.place.water.as_deref() == Some("opt") && !water {
        steps += 1;
    }
    if c.place.heat.as_deref() == Some("opt_bend") && have_c.is_none() && patient.hard() >= 1 {
        steps += 1;
    }
    if q >= 1.1 && tool.is_some() {
        steps -= 1;
    }
    let check = CheckSpec::new(we_core::scale::SkillId::CRAFT, shift_difficulty(difficulty_of(&c.difficulty).unwrap_or(we_core::scale::Difficulty::Average), steps));
    // 8. seconds
    let mass = if inputs.is_empty() { patient.mass_kg } else { inputs.iter().map(|(_, k)| k).sum() };
    let seconds = r1(work_seconds(&r.scale, r.s, r.ref_kg, mass, q, a.skill, a.fine, fine_cls, recipe.and_then(|x| x.work_s), frame.amount));
    let passive_s = if c.passive_by.is_empty() {
        c.work.passive_s
    } else {
        substance.map_or(0.0, |s| s.props.iter().filter_map(|p| c.passive_by.get(p)).copied().fold(f64::INFINITY, f64::min))
    };
    let passive_s = if passive_s.is_finite() { passive_s } else { 0.0 };
    // 9. society
    let mut consumed: Vec<EntityId> = inputs.iter().map(|(i, _)| i.clone()).chain(thread.clone()).chain(substance.map(|s| s.id.clone())).collect();
    let altered: Vec<EntityId> = std::iter::once(patient.id.clone()).chain(second.clone()).collect();
    if matches!(effect, EffectKind::Transform) {
        consumed.push(patient.id.clone());
    }
    if !matches!(effect, EffectKind::Make | EffectKind::Transform) {
        consumed.retain(|x| !altered.contains(x));
    }
    let mut quals = Vec::new();
    for (ids, key) in [(&consumed, "stole"), (&altered, "damaged")] {
        for id in ids.iter() {
            if key == "damaged" && consumed.contains(id) {
                continue;
            }
            if let Some(o) = facts.thing(id).and_then(|t| t.owner).filter(|o| *o != a.id) {
                quals.push(SocialQual::new(QualKind::Law, key, a.id).victim(Some(EntityId::Actor(o))).thing(Some(id.clone())));
            }
        }
    }
    let _ = r.cls;
    Ok(CraftRuling {
        class: cls,
        effect,
        recipe: recipe_key,
        amount: frame.amount.max(1),
        patient: Some(patient.id.clone()),
        inputs,
        tool,
        tool_q: q,
        substitute,
        thread,
        substance: substance.map(|s| s.id.clone()),
        second,
        organ,
        check,
        seconds,
        passive_s,
        quals,
    })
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

impl CraftGrade {
    pub fn of(d: Degree) -> CraftGrade {
        match d.value() {
            v if v >= 2 => CraftGrade::Great,
            1 => CraftGrade::Done,
            -1 | 0 => CraftGrade::Partial,
            -2 => CraftGrade::Spoiled,
            -3 => CraftGrade::Wounded,
            _ => CraftGrade::Impossible,
        }
    }
    pub fn grade(self) -> Grade {
        match self {
            CraftGrade::Great => Grade::Good,
            CraftGrade::Done => Grade::Good,
            CraftGrade::Partial => Grade::Poor,
            CraftGrade::Spoiled => Grade::Spoil,
            CraftGrade::Wounded => Grade::Harm,
            CraftGrade::Impossible => Grade::Impossible,
        }
    }
    pub fn good(self) -> bool {
        matches!(self, CraftGrade::Great | CraftGrade::Done)
    }
}

fn small_use(t: &CraftThing, kg_base: f64) -> f64 {
    t.mass_kg.min(0.01_f64.max(0.05 * kg_base))
}

fn part_effects(e: &mut Vec<MatEffect>, p: &CraftThing, share: f64, quality: &str, place: Option<EntityId>) {
    let d = data();
    let total: f64 = p.parts.values().sum();
    e.push(MatEffect::Consumed { thing: p.id.clone(), kg: None, count: None });
    if total <= 0.0 {
        return;
    }
    for (mat, kg_part) in &p.parts {
        let Some(word) = d.things.part_word.get(mat) else { continue };
        let kg = p.mass_kg * kg_part / total * share;
        if kg >= d.actions.tempo.part_min_kg {
            let mut m = MadeThing::new(word, kg);
            m.tags = vec![format!("mat:{mat}"), format!("quality:{quality}")];
            m.from = vec![p.id.clone()];
            m.at = place.clone();
            e.push(MatEffect::Made(m));
        }
    }
}

/// outcome(ruling, degree) (s12 3.3.2): the effects of one roll.
pub fn outcome(r: &CraftRuling, degree: Degree, facts: &CraftFacts) -> (CraftGrade, Vec<MatEffect>) {
    let d = data();
    let g = CraftGrade::of(degree);
    let me = facts.actor.id;
    let Some(c) = d.actions.classes.get(&r.class) else { return (g, Vec::new()) };
    let mut e: Vec<MatEffect> = Vec::new();
    if matches!(g, CraftGrade::Impossible | CraftGrade::Partial) {
        return (g, e);
    }
    e.push(MatEffect::Time { who: me, seconds: r.seconds });
    let patient = r.patient.as_ref().and_then(|p| facts.thing(p));
    let recipe = r.recipe.as_ref().and_then(|k| d.recipes.get(k));
    let quality = if g == CraftGrade::Great { "fine" } else { "plain" };
    let place = facts.place.id.clone();
    let substance = r.substance.as_ref().and_then(|s| facts.thing(s));
    let thread = r.thread.as_ref().and_then(|s| facts.thing(s));
    let patient_kg = patient.map_or(0.0, |p| p.mass_kg);
    if g.good() {
        match r.effect {
            EffectKind::Make => {
                let mut used = 0.0;
                for (id, kg) in &r.inputs {
                    e.push(MatEffect::Consumed { thing: id.clone(), kg: Some(*kg), count: None });
                    used += kg;
                }
                if let Some(rc) = recipe {
                    let key = r.recipe.clone().unwrap_or_default();
                    let mass = rc.mass_kg.unwrap_or(0.0);
                    let mut m = MadeThing::new(rc.spec.as_deref().unwrap_or(&key), mass);
                    m.count = r.amount;
                    let mat = if rc.mat_from_input { r.inputs.first().and_then(|(i, _)| facts.thing(i)).map(|t| t.mat.clone()) } else { None };
                    m.tags = vec![format!("kind:{}", rc.kind), format!("size:{}", rc.size), format!("quality:{quality}")];
                    if let Some(mat) = mat {
                        m.tags.push(format!("mat:{mat}"));
                    }
                    if d.things.things.get(&key).is_some_and(|t| t.form == "ware_raw") || key.starts_with("raw_") {
                        m.tags.push("mark:raw".into());
                    }
                    m.at = if rc.at.as_deref() == Some("place") { place.clone() } else { None };
                    m.from = r.inputs.iter().map(|(i, _)| i.clone()).collect();
                    m.owner = Some(me);
                    e.push(MatEffect::Made(m));
                    if let Some(t) = &c.trace {
                        let kg = (used - mass * f64::from(r.amount)).max(0.0);
                        e.push(MatEffect::Trace { place: place.clone(), kind: t.clone(), sense: Sense::Sight, fade_h: TRACE_BASE_H * (1.0 + kg), by: me });
                    }
                }
                if let Some(s) = substance {
                    e.push(MatEffect::Consumed { thing: s.id.clone(), kg: Some(small_use(s, patient_kg)), count: None });
                }
            }
            EffectKind::Transform => {
                if let (Some(p), Some(rc)) = (patient, recipe) {
                    e.push(MatEffect::Consumed { thing: p.id.clone(), kg: None, count: None });
                    let key = r.recipe.clone().unwrap_or_default();
                    let mut m = MadeThing::new(rc.spec.as_deref().unwrap_or(&key), p.mass_kg * rc.yield_.unwrap_or(1.0));
                    m.tags = vec![format!("kind:{}", rc.kind), format!("quality:{quality}")];
                    m.at = if p.in_hand { None } else { place.clone() };
                    m.from = vec![p.id.clone()];
                    m.owner = p.owner.or(Some(me));
                    e.push(MatEffect::Made(m));
                    if let Some(s) = substance {
                        e.push(MatEffect::Consumed { thing: s.id.clone(), kg: Some(small_use(s, p.mass_kg)), count: None });
                    }
                }
            }
            EffectKind::Split => {
                if let Some(p) = patient {
                    let lost = p.mass_kg * c.waste.unwrap_or(0.02);
                    let half = (p.mass_kg - lost) / 2.0;
                    e.push(MatEffect::Num { entity: p.id.clone(), key: "mass_kg".into(), value: half });
                    let mut m = MadeThing::new(&p.word, half);
                    m.tags = std::iter::once(format!("mat:{}", p.mat)).chain(p.marks.iter().map(|k| format!("mark:{k}"))).collect();
                    m.from = vec![p.id.clone()];
                    m.owner = p.owner;
                    e.push(MatEffect::Made(m));
                    if let Some(t) = &c.trace {
                        e.push(MatEffect::Trace { place: place.clone(), kind: t.clone(), sense: Sense::Sight, fade_h: TRACE_BASE_H * (1.0 + lost), by: me });
                    }
                }
            }
            EffectKind::Mark => {
                if let Some(p) = patient {
                    let mark = c.mark.clone().unwrap_or_else(|| r.class.clone());
                    e.push(MatEffect::State { entity: p.id.clone(), key: format!("mark:{mark}"), value: quality.into() });
                    if let Some(w) = c.waste {
                        e.push(MatEffect::Num { entity: p.id.clone(), key: "mass_kg".into(), value: p.mass_kg * (1.0 - w) });
                    }
                    if r.class == "dye" {
                        e.push(MatEffect::State { entity: p.id.clone(), key: "state".into(), value: "wet".into() });
                    }
                    if let Some(s) = substance {
                        e.push(MatEffect::Consumed { thing: s.id.clone(), kg: Some(small_use(s, p.mass_kg)), count: None });
                    }
                    if let Some(t) = &c.trace {
                        e.push(MatEffect::Trace { place: place.clone(), kind: t.clone(), sense: Sense::Sight, fade_h: TRACE_BASE_H, by: me });
                    }
                }
            }
            EffectKind::Join => {
                if let Some(p) = patient {
                    let mark = c.mark.clone().unwrap_or_else(|| "sewn".into());
                    let with = r.second.as_ref().map(ent_key).unwrap_or_default();
                    e.push(MatEffect::State { entity: p.id.clone(), key: format!("mark:{mark}"), value: format!("with:{with}") });
                    if let Some(s) = &r.second {
                        e.push(MatEffect::State { entity: s.clone(), key: format!("mark:{mark}"), value: format!("with:{}", ent_key(&p.id)) });
                    }
                    for t in thread.into_iter().chain(substance) {
                        e.push(MatEffect::Consumed { thing: t.id.clone(), kg: Some(small_use(t, p.mass_kg)), count: None });
                    }
                }
            }
            EffectKind::Repair => {
                if let Some(p) = patient {
                    e.push(MatEffect::State { entity: p.id.clone(), key: "state".into(), value: "whole".into() });
                    e.push(MatEffect::State { entity: p.id.clone(), key: "mark:mended".into(), value: quality.into() });
                    for t in thread.into_iter().chain(substance) {
                        e.push(MatEffect::Consumed { thing: t.id.clone(), kg: Some(small_use(t, p.mass_kg)), count: None });
                    }
                    if let Some(t) = &c.trace {
                        e.push(MatEffect::Trace { place: place.clone(), kind: t.clone(), sense: Sense::Sight, fade_h: TRACE_BASE_H, by: me });
                    }
                }
            }
            EffectKind::Dismantle => {
                if let Some(p) = patient {
                    part_effects(&mut e, p, 1.0, quality, place.clone());
                }
            }
        }
    } else {
        match r.effect {
            EffectKind::Make => {
                for (id, kg) in &r.inputs {
                    e.push(MatEffect::Consumed { thing: id.clone(), kg: Some(kg * SPOIL_SHARE), count: None });
                }
            }
            EffectKind::Dismantle => {
                if let Some(p) = patient {
                    part_effects(&mut e, p, 0.5, "poor", place.clone());
                }
            }
            _ => {
                if let Some(p) = patient {
                    e.push(MatEffect::State { entity: p.id.clone(), key: "state".into(), value: "broken".into() });
                    e.push(MatEffect::State { entity: p.id.clone(), key: "mark:spoiled".into(), value: String::new() });
                }
            }
        }
        if g == CraftGrade::Wounded {
            if let Some(inj) = &c.injury {
                e.push(MatEffect::Wound { who: EntityId::Actor(me), kind: inj.clone(), part: "hand".into(), sev: 1, cause: r.class.clone() });
            }
        }
    }
    for q in &r.quals {
        e.push(MatEffect::Qual(q.clone()));
    }
    (g, e)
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

impl CraftProcess {
    pub fn start(r: CraftRuling) -> CraftProcess {
        CraftProcess { need_s: r.seconds, passive_s: r.passive_s, ruling: r, done_s: 0.0, waited_s: 0.0, phase: ProcPhase::Active, rolls: 0 }
    }
    /// work(dt): returns the seconds spent.
    pub fn work(&mut self, dt: f64) -> f64 {
        if self.phase == ProcPhase::Paused {
            self.phase = ProcPhase::Active;
        }
        if self.phase != ProcPhase::Active {
            return 0.0;
        }
        let spent = dt.max(0.0).min(self.need_s - self.done_s);
        self.done_s += spent;
        if self.done_s >= self.need_s {
            self.phase = ProcPhase::Roll;
        }
        spent
    }
    pub fn pause(&mut self) {
        if self.phase == ProcPhase::Active {
            self.phase = ProcPhase::Paused;
        }
    }
    /// finish(outcome): good with passive -> Waiting, else Done; partial -> extend.
    pub fn finish(&mut self, g: CraftGrade) {
        if g == CraftGrade::Partial {
            self.extend();
            return;
        }
        self.phase = if g.good() && self.passive_s > 0.0 { ProcPhase::Waiting } else { ProcPhase::Done };
        self.rolls += 1;
    }
    /// extend() (partial success): need_s *= 1.25, back to Active.
    pub fn extend(&mut self) {
        self.need_s *= PARTIAL_EXTRA;
        self.phase = ProcPhase::Active;
        self.rolls += 1;
    }
    pub fn wait(&mut self, dt: f64) {
        if self.phase != ProcPhase::Waiting {
            return;
        }
        self.waited_s = self.passive_s.min(self.waited_s + dt.max(0.0));
        if self.waited_s >= self.passive_s {
            self.phase = ProcPhase::Done;
        }
    }
    pub fn left_s(&self) -> f64 {
        match self.phase {
            ProcPhase::Active | ProcPhase::Paused => self.need_s - self.done_s,
            _ => self.passive_s - self.waited_s,
        }
    }
}

/// One craft menu row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftOption {
    pub rank: u8,
    pub frame: CraftFrame,
}

/// offer (s12 3.3.2): processes 0, repairs 1, recipes 2, marks of held things 3; dedupe; take n.
pub fn offer(facts: &CraftFacts, procs: &[CraftProcess], n: usize) -> Vec<CraftOption> {
    let mut out: Vec<CraftOption> = Vec::new();
    let push = |rank: u8, f: CraftFrame, out: &mut Vec<CraftOption>| {
        if !out.iter().any(|o| o.frame == f) {
            out.push(CraftOption { rank, frame: f });
        }
    };
    for p in procs.iter().filter(|p| matches!(p.phase, ProcPhase::Active | ProcPhase::Paused)) {
        let mut f = CraftFrame::class(&p.ruling.class);
        f.product = p.ruling.recipe.clone();
        f.patient = p.ruling.patient.clone();
        push(0, f, &mut out);
    }
    // Every broken thing within reach (s12 3.3.2: repairs of held things; all things in the facts are
    // within the actor's reach, in_hand only marks the hand they occupy).
    for t in facts.ordered().into_iter().filter(|t| t.broken) {
        let f = CraftFrame::class("repair").on(t.id.clone());
        if judge(&f, facts).is_ok() {
            push(1, f, &mut out);
        }
    }
    for k in data().recipes.keys() {
        let f = CraftFrame::make(k);
        if judge(&f, facts).is_ok() {
            push(2, f, &mut out);
        }
    }
    for t in facts.ordered().into_iter().filter(|t| t.in_hand) {
        for cls in ["sharpen", "plane", "dye", "polish", "knot", "dismantle"] {
            let f = CraftFrame::class(cls).on(t.id.clone());
            if judge(&f, facts).is_ok() {
                push(3, f, &mut out);
            }
        }
    }
    out.sort_by_key(|o| o.rank);
    out.truncate(n);
    out
}
