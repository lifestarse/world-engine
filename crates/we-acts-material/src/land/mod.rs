//! Family LAND_ANIMALS (s12 3.6): agriculture, forestry, foraging, hunting, trapping, fishing,
//! husbandry, and beasts' own acts.
//!
//! The only family of this group with its OWN PERSISTENT STATE ('LandStore': plots, trees, herd
//! records, carcasses, traps, sheaves lots, forage counters, traces, processes) and a DAILY TICK
//! (crop growth, weeds, soil moisture, traps, trace decay, forage regrowth). The herd record in the
//! store is the single source of truth for a creature's husbandry state (s12 7).

pub mod data;
pub mod ops;
pub mod tick;
#[cfg(test)]
mod tests;

pub use data::{data, LaClass, ToolAlt};
pub use ops::{run_step, StepEnv, StepResult};
pub use tick::{beast_step, daily, offer, DayWeather, LaOption};

use crate::common::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::EntityId;
use we_core::id::ActorId;
use we_core::scale::{Degree, Difficulty};

/// Seconds a refused attempt costs (TRY_S = min(20 s, step)).
pub const TRY_S: f64 = 20.0;
/// Default plot area: a quarter hectare.
pub const PLOT_M2: f64 = 2500.0;
/// Ops whose speed follows walking speed.
pub const WALK_OPS: &[&str] = &["till", "sow", "water", "herd", "lead", "hunt", "gather", "graze"];
/// Ops whose place-kind patient makes the place owner the victim.
pub const PLACE_OPS: &[&str] = &["till", "sow", "weed", "water", "gather", "fell", "hunt", "trap_set", "fish"];

/// What an act is done to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaRef {
    Plot(EntityId),
    /// tree:<place>:<n>.
    Tree(EntityId, u32),
    Forage(EntityId, String),
    Creature(EntityId),
    Herd(Vec<EntityId>),
    Carcass(u64),
    Trap(u64),
    Water(EntityId),
    Tracks(EntityId),
    Place(EntityId),
    Myself,
    Person(EntityId),
    /// A lot of sheaves (item:sheaves).
    Lot(u64),
}

impl LaRef {
    pub fn kind(&self) -> &'static str {
        match self {
            LaRef::Plot(_) => "plot",
            LaRef::Tree(..) => "tree",
            LaRef::Forage(..) => "forage",
            LaRef::Creature(_) => "creature",
            LaRef::Herd(_) => "herd",
            LaRef::Carcass(_) => "carcass",
            LaRef::Trap(_) => "trap",
            LaRef::Water(_) => "water",
            LaRef::Tracks(_) => "tracks",
            LaRef::Place(_) => "place",
            LaRef::Myself => "self",
            LaRef::Person(_) => "person",
            LaRef::Lot(_) => "item:sheaves",
        }
    }
    fn place_kind(&self) -> bool {
        matches!(self, LaRef::Plot(_) | LaRef::Tree(..) | LaRef::Forage(..) | LaRef::Water(_) | LaRef::Tracks(_) | LaRef::Place(_))
    }
}

/// The actor's body view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaActor {
    pub id: ActorId,
    pub human: bool,
    pub alive: bool,
    pub conscious: bool,
    pub asleep: bool,
    pub hands: u8,
    pub free_hands: u8,
    /// Species grip 0..1 (human 1).
    pub grip: f64,
    pub grip_kg: f64,
    /// standing | sitting | lying | kneeling.
    pub posture: String,
    pub pain: f64,
    pub effort: f64,
    pub cold: f64,
    pub shivering: bool,
    pub speed_mult: f64,
    /// Skill levels 0..100 by skill name.
    pub skills: BTreeMap<String, f64>,
    pub can: BTreeSet<String>,
    pub diet: Option<String>,
    pub behave: Vec<String>,
    pub hungry: bool,
    pub breeding: bool,
    pub kg: f64,
    /// Species class of a beast actor.
    pub sp: Option<String>,
}

impl LaActor {
    pub fn human(id: ActorId) -> LaActor {
        LaActor {
            id,
            human: true,
            alive: true,
            conscious: true,
            asleep: false,
            hands: 2,
            free_hands: 2,
            grip: 1.0,
            grip_kg: 40.0,
            posture: "standing".into(),
            pain: 0.0,
            effort: 1.0,
            cold: 0.0,
            shivering: false,
            speed_mult: 1.0,
            skills: BTreeMap::new(),
            can: BTreeSet::new(),
            diet: None,
            behave: Vec::new(),
            hungry: false,
            breeding: false,
            kg: 70.0,
            sp: None,
        }
    }
    /// A beast actor of a species class (diet, behaviours, dig ability from the beasts table).
    pub fn beast(id: ActorId, sp: &str, kg: f64) -> LaActor {
        let s = data().beasts.species.get(sp);
        let diet = s.map(|s| s.diet.clone());
        let behave = s.map(|s| s.behave.clone()).unwrap_or_default();
        let mut can = BTreeSet::new();
        if behave.iter().any(|b| b == "dig") {
            can.insert("dig".to_string());
        }
        LaActor { human: false, hands: 0, free_hands: 0, grip: 0.0, grip_kg: 0.0, diet, behave, can, kg, sp: Some(sp.into()), ..LaActor::human(id) }
    }
}

/// An item the actor holds or sees.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaItem {
    pub id: EntityId,
    pub spec: String,
    pub kind: Option<String>,
    pub kg: f64,
    /// Crop id of a seed item.
    pub crop: Option<String>,
    pub in_hand: bool,
    /// A broken thing is no working tool (DECISIONS 40); as patient or material it stays what it is.
    #[serde(default)]
    pub broken: bool,
}

impl LaItem {
    pub fn new(id: EntityId, spec: &str, kg: f64) -> LaItem {
        LaItem { id, spec: spec.into(), kind: None, kg, crop: None, in_hand: true, broken: false }
    }
    /// Tags: tool row, item kind, seed items, fodder. What the thing is, whole or broken;
    /// what it can do as a tool is in `tool_tags`.
    pub fn tags(&self) -> BTreeSet<String> {
        let d = data();
        let mut t: BTreeSet<String> = d.tools.tools.get(&self.spec).map(|x| x.tags.iter().cloned().collect()).unwrap_or_default();
        match self.kind.as_deref() {
            Some("rope") => t.extend(["bind", "lead", "snare_cord", "harness_poor"].map(String::from)),
            Some("food") => {
                t.insert("feed".into());
            }
            Some("container") => {
                t.insert("container".into());
            }
            _ => {}
        }
        if self.crop.is_some() || d.crops.crops.contains_key(&self.spec) {
            t.insert("seed".into());
            t.insert("feed".into());
        }
        if ["hay", "straw", "grain"].contains(&self.spec.as_str()) {
            t.insert("feed".into());
        }
        t
    }
    /// The tags the thing has as a tool: none when it is broken.
    pub fn tool_tags(&self) -> BTreeSet<String> {
        if self.broken {
            return BTreeSet::new();
        }
        self.tags()
    }
    /// Quality as a tool (percent): a broken thing gives no bonus.
    pub fn quality(&self) -> f64 {
        if self.broken {
            return 0.0;
        }
        data().tools.tools.get(&self.spec).map_or(0.0, |t| t.quality)
    }
    /// Litres it holds as a vessel: None when it is broken or no vessel.
    pub fn cap_l(&self) -> Option<f64> {
        if self.broken {
            return None;
        }
        data().tools.tools.get(&self.spec).and_then(|t| t.cap_l)
    }
    pub fn crop_id(&self) -> Option<String> {
        self.crop.clone().or_else(|| data().crops.crops.contains_key(&self.spec).then(|| self.spec.clone()))
    }
}

/// A creature the actor perceives (body facts; husbandry state lives in the store).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaCreature {
    pub id: EntityId,
    pub sp: String,
    pub kg: f64,
    pub alive: bool,
    pub dist_m: f64,
    pub breeding: bool,
    pub trapped: bool,
    pub lactating: bool,
    pub owner: Option<ActorId>,
}

/// The place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaPlace {
    pub id: EntityId,
    pub owner: Option<ActorId>,
    /// land | water.
    pub medium: String,
    pub soil: bool,
    pub trees: u32,
    pub grass: bool,
    pub water: bool,
    pub water_near: bool,
    pub biome: Option<String>,
    pub t_c: f64,
    pub rain_mm: f64,
    pub snow_mm: f64,
    pub surface: Option<String>,
    pub lux: f64,
    pub richness: f64,
    pub wet_days: u32,
    /// Fish per km2.
    pub fish_density: f64,
}

impl LaPlace {
    pub fn field(id: EntityId) -> LaPlace {
        LaPlace { id, owner: None, medium: "land".into(), soil: true, trees: 0, grass: true, water: false, water_near: false, biome: Some("grassland".into()), t_c: 15.0, rain_mm: 0.0, snow_mm: 0.0, surface: None, lux: 10_000.0, richness: 1.0, wet_days: 0, fish_density: 400.0 }
    }
}

/// Everything the family reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaFacts {
    pub actor: LaActor,
    pub held: Vec<LaItem>,
    pub near: Vec<LaItem>,
    pub creatures: Vec<LaCreature>,
    /// (person, distance m).
    pub persons: Vec<(EntityId, f64)>,
    pub place: LaPlace,
    pub consent: BTreeSet<ActorId>,
    pub now_min: i64,
    pub day: i64,
}

impl LaFacts {
    pub fn new(actor: LaActor, place: LaPlace) -> LaFacts {
        LaFacts { actor, held: Vec::new(), near: Vec::new(), creatures: Vec::new(), persons: Vec::new(), place, consent: BTreeSet::new(), now_min: 0, day: 0 }
    }
    pub fn creature(&self, id: &EntityId) -> Option<&LaCreature> {
        self.creatures.iter().find(|c| &c.id == id)
    }
    fn items(&self) -> impl Iterator<Item = &LaItem> {
        self.held.iter().chain(self.near.iter())
    }
    pub fn item(&self, id: &EntityId) -> Option<&LaItem> {
        self.items().find(|i| &i.id == id)
    }
}

/// A plot (one per place).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plot {
    pub area_m2: f64,
    pub tilled: f64,
    pub crop: Option<String>,
    pub sown: f64,
    pub density: f64,
    pub gdd: f64,
    pub ripe: bool,
    pub weeds: f64,
    pub moisture: f64,
    pub loss: f64,
    pub cut: f64,
    pub owner: Option<ActorId>,
    pub watered: bool,
    /// [NEW] The day the crop was first sown. A tick of that day or of an earlier one that comes late does not
    /// touch the plot, so the crop never grows for days before it was in the ground.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sown_day: Option<i64>,
}

impl Default for Plot {
    fn default() -> Plot {
        Plot { area_m2: PLOT_M2, tilled: 0.0, crop: None, sown: 0.0, density: 0.0, gdd: 0.0, ripe: false, weeds: 0.0, moisture: 0.5, loss: 0.0, cut: 0.0, owner: None, watered: false, sown_day: None }
    }
}

/// Trees of a place.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TreeStand {
    pub felled: u32,
    /// cm2 done per tree.
    pub cuts: BTreeMap<u32, f64>,
}

/// The husbandry record of a creature (single source of truth).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HerdRec {
    pub tame: f64,
    pub tamed: bool,
    pub owner: Option<ActorId>,
    pub harnessed: bool,
    pub restrained: bool,
    pub last_milk_min: Option<i64>,
    pub wool_day: Option<i64>,
    pub hurt: bool,
    pub healing: bool,
    pub follow: Option<EntityId>,
    pub dead: bool,
    pub fled: bool,
    pub aware: bool,
    pub full_min: Option<i64>,
    pub stalked_by: Option<ActorId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Carcass {
    pub sp: String,
    pub kg: f64,
    pub place: EntityId,
    pub owner: Option<ActorId>,
    pub done_kg: f64,
    pub butchered: bool,
    pub day: i64,
    /// The creature it came from (None for trapped game: a fresh entity, s12 7).
    pub from: Option<EntityId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trap {
    /// snare | trap_jaw | pit | net.
    pub kind: String,
    pub place: EntityId,
    pub owner: Option<ActorId>,
    pub quality: f64,
    pub day: i64,
    /// (species, days caught).
    pub caught: Option<(String, u32)>,
    pub item: Option<EntityId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lot {
    pub crop: String,
    pub grain_kg: f64,
    pub place: EntityId,
    pub owner: Option<ActorId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaTrace {
    pub kind: String,
    pub t_h: f64,
    pub by: String,
    pub strength: f64,
    pub life_h: f64,
}

/// A multi-step continuation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaProc {
    pub cls: String,
    pub patient: LaRef,
    pub degree: Option<i8>,
    pub progress: f64,
    pub kill: Option<i8>,
}

/// The land subsystem state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LandStore {
    #[serde(with = "crate::common::pairs")]
    pub plots: BTreeMap<EntityId, Plot>,
    #[serde(with = "crate::common::pairs")]
    pub trees: BTreeMap<EntityId, TreeStand>,
    #[serde(with = "crate::common::pairs")]
    pub herd: BTreeMap<EntityId, HerdRec>,
    pub carcass: BTreeMap<u64, Carcass>,
    pub traps: BTreeMap<u64, Trap>,
    pub lots: BTreeMap<u64, Lot>,
    /// (place, kind) -> (day, kg taken).
    #[serde(with = "crate::common::pairs")]
    pub forage: BTreeMap<(EntityId, String), (i64, f64)>,
    #[serde(with = "crate::common::pairs")]
    pub traces: BTreeMap<EntityId, Vec<LaTrace>>,
    #[serde(with = "crate::common::pairs")]
    pub procs: BTreeMap<ActorId, LaProc>,
    /// [NEW] Things hidden at a place (caches, buried stores, concealed snares): place -> things.
    /// Hidden things are not offered to passers-by; 'search' reveals them (s12 3.6.1 'hidden').
    #[serde(default)]
    #[serde(with = "crate::common::pairs")]
    pub hidden: BTreeMap<EntityId, BTreeSet<EntityId>>,
    /// [NEW] Land claims kept by the store: place -> owner. Used as the place owner when the facts
    /// carry none, so a claimed field stays someone's between scenes (s12 3.6.1 'owned').
    #[serde(default)]
    #[serde(with = "crate::common::pairs")]
    pub owned: BTreeMap<EntityId, ActorId>,
    /// [NEW] Last world day an actor worked or watched a place (s12 3.6.1 'seen'); the world uses it
    /// as the actor's knowledge of the place's land state (plots, traps, traces).
    #[serde(default)]
    #[serde(with = "crate::common::pairs")]
    pub seen: BTreeMap<(ActorId, EntityId), i64>,
    /// Places whose daily tick ran last on this day.
    pub last_day: Option<i64>,
    pub n: u64,
}

impl LandStore {
    pub fn next_id(&mut self) -> u64 {
        self.n += 1;
        self.n
    }
    pub fn plot(&mut self, place: &EntityId) -> &mut Plot {
        self.plots.entry(place.clone()).or_default()
    }
    pub fn rec(&self, id: &EntityId) -> HerdRec {
        self.herd.get(id).cloned().unwrap_or_default()
    }
    /// [NEW] The claimant of a place, if any.
    pub fn claim_of(&self, place: &EntityId) -> Option<ActorId> {
        self.owned.get(place).copied()
    }
    /// [NEW] Claim a place. An existing claim by someone else is kept and returned as Err (the
    /// dispute belongs to society, not to the land store); re-claiming one's own place is Ok.
    pub fn claim(&mut self, place: &EntityId, by: ActorId) -> Result<(), ActorId> {
        match self.owned.get(place) {
            Some(o) if *o != by => Err(*o),
            _ => {
                self.owned.insert(place.clone(), by);
                Ok(())
            }
        }
    }
    /// [NEW] Give up or transfer a claim (None = unclaimed).
    pub fn set_claim(&mut self, place: &EntityId, to: Option<ActorId>) {
        match to {
            Some(a) => {
                self.owned.insert(place.clone(), a);
            }
            None => {
                self.owned.remove(place);
            }
        }
    }
    /// [NEW] Hide a thing at a place.
    pub fn hide(&mut self, place: &EntityId, thing: EntityId) {
        self.hidden.entry(place.clone()).or_default().insert(thing);
    }
    /// [NEW] The hidden things at a place, in id order.
    pub fn hidden_at(&self, place: &EntityId) -> Vec<EntityId> {
        self.hidden.get(place).map(|s| s.iter().cloned().collect()).unwrap_or_default()
    }
    /// [NEW] Reveal (un-hide) a thing; true if it was hidden there.
    pub fn reveal(&mut self, place: &EntityId, thing: &EntityId) -> bool {
        let Some(s) = self.hidden.get_mut(place) else { return false };
        let hit = s.remove(thing);
        if s.is_empty() {
            self.hidden.remove(place);
        }
        hit
    }
    /// [NEW] A search of a place: each hidden thing is found with probability 'p_find'
    /// (the caller's search check turned into a share, clamped 0..1), drawn per thing in id order
    /// from 'dice' under key "search:<thing>". Found things are revealed and returned.
    pub fn search(&mut self, place: &EntityId, p_find: f64, dice: &dyn Dice) -> Vec<EntityId> {
        let p = if p_find.is_finite() { p_find.clamp(0.0, 1.0) } else { 0.0 };
        let found: Vec<EntityId> = self.hidden_at(place).into_iter().filter(|t| dice.unit(&format!("search:{}", ent_key(t))).is_some_and(|u| u < p)).collect();
        for t in &found {
            self.reveal(place, t);
        }
        found
    }
    /// [NEW] Record that an actor saw or worked a place on a day (keeps the latest day).
    pub fn mark_seen(&mut self, who: ActorId, place: &EntityId, day: i64) {
        let e = self.seen.entry((who, place.clone())).or_insert(day);
        *e = (*e).max(day);
    }
    /// [NEW] The last day 'who' saw 'place'.
    pub fn last_seen(&self, who: ActorId, place: &EntityId) -> Option<i64> {
        self.seen.get(&(who, place.clone())).copied()
    }
}

/// A typed land intent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaFrame {
    pub class: String,
    pub patient: Option<LaRef>,
    pub instrument: Option<EntityId>,
    pub material: Option<EntityId>,
}

impl LaFrame {
    pub fn new(class: &str) -> LaFrame {
        LaFrame { class: class.into(), patient: None, instrument: None, material: None }
    }
    #[must_use]
    pub fn on(mut self, p: LaRef) -> LaFrame {
        self.patient = Some(p);
        self
    }
    #[must_use]
    pub fn with(mut self, i: EntityId) -> LaFrame {
        self.instrument = Some(i);
        self
    }
    #[must_use]
    pub fn material(mut self, m: EntityId) -> LaFrame {
        self.material = Some(m);
        self
    }
}

/// The chosen tool: item (None = hands / body) and the alternative.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickedTool {
    pub item: Option<EntityId>,
    pub alt: ToolAlt,
}

/// An allowed land act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaRuling {
    pub class: String,
    pub op: String,
    pub patient: LaRef,
    pub owner: Option<ActorId>,
    pub tool: Option<PickedTool>,
    pub material: Option<EntityId>,
    pub check: Option<CheckSpec>,
    pub quality: f64,
    pub offence: Option<SocialQual>,
}

fn refuse(code: &str) -> FamRefusal {
    let r = FamRefusal::new(LAND, code);
    if code == "not_understood" || code == "no_patient" {
        r
    } else {
        r.tried(TRY_S)
    }
}

fn hand_tag(t: &str) -> bool {
    data().tools.hands.tags.iter().any(|x| x == t)
}

/// pick_tool (s12 3.6.2). A broken thing is no working tool (DECISIONS 40): named as the instrument
/// it refuses the act, unnamed it is passed over.
pub fn pick_tool(c: &LaClass, f: &LaFacts, crop_kind: Option<&str>, named: Option<&EntityId>) -> Result<Option<PickedTool>, &'static str> {
    if c.tools.is_empty() {
        return Ok(None);
    }
    // Neither another tool nor bare hands take the place of a broken thing that was named.
    if named.and_then(|i| f.item(i)).is_some_and(|i| i.broken) {
        return Err("no_tool");
    }
    let mut needs_draft = false;
    let mut best: Option<((u8, f64), PickedTool)> = None;
    let mut held: Vec<&LaItem> = f.held.iter().collect();
    held.sort_by(|a, b| (Some(&a.id) != named).cmp(&(Some(&b.id) != named)).then_with(|| a.id.cmp(&b.id)));
    for alt in &c.tools {
        if !alt.crop.is_empty() && crop_kind.is_some_and(|k| !alt.crop.iter().any(|x| x == k)) {
            continue;
        }
        let pick: Option<(Option<EntityId>, bool)> = if hand_tag(&alt.tag) {
            (c.body.hands == 0 || f.actor.free_hands >= 1).then_some((None, false))
        } else {
            held.iter().find(|i| i.tool_tags().contains(&alt.tag)).map(|i| (Some(i.id.clone()), Some(&i.id) == named))
        };
        let Some((item, is_named)) = pick else { continue };
        if alt.with_.as_deref() == Some("draft") && !f.creatures.iter().any(|cr| data().beasts.species.get(&cr.sp).is_some_and(|s| s.draft) && cr.alive && cr.dist_m <= 10.0) {
            needs_draft = true;
            continue;
        }
        let key = (u8::from(!is_named), -alt.rate);
        if best.as_ref().is_none_or(|(k, _)| key.0 < k.0 || (key.0 == k.0 && key.1 < k.1)) {
            best = Some((key, PickedTool { item, alt: alt.clone() }));
        }
    }
    match best {
        Some((_, p)) => Ok(Some(p)),
        None if needs_draft => Err("needs_draft"),
        None => Err("no_tool"),
    }
}

fn forage_growing(kind: &str, p: &LaPlace) -> bool {
    let Some(k) = data().forage.kinds.get(kind) else { return false };
    p.biome.as_ref().is_some_and(|b| k.biomes.contains(b)) && p.t_c >= k.t_min && p.t_c <= k.t_max && (!k.wet || p.rain_mm > 0.0 || p.wet_days > 0)
}

/// Default patient for a class when the frame names none (bind only what is visible / held).
pub fn default_patient(c: &LaClass, f: &LaFacts, store: &LandStore) -> Option<LaRef> {
    let p = &f.place.id;
    for k in &c.patient {
        let r = match k.as_str() {
            "plot" => Some(LaRef::Plot(p.clone())),
            "place" => Some(LaRef::Place(p.clone())),
            "water" => (f.place.water || f.place.water_near).then(|| LaRef::Water(p.clone())),
            "self" => Some(LaRef::Myself),
            "tree" => {
                let felled = store.trees.get(p).map_or(0, |t| t.felled);
                (f.place.trees > felled).then(|| LaRef::Tree(p.clone(), felled))
            }
            "forage" => data().forage.kinds.keys().find(|k| forage_growing(k, &f.place)).map(|k| LaRef::Forage(p.clone(), k.clone())),
            "creature" => {
                let mut v: Vec<&LaCreature> = f.creatures.iter().filter(|c| !store.rec(&c.id).dead && c.alive).collect();
                v.sort_by(|a, b| a.id.cmp(&b.id));
                v.first().map(|c| LaRef::Creature(c.id.clone()))
            }
            "herd" => {
                let v: Vec<EntityId> = f.creatures.iter().filter(|c| store.rec(&c.id).tamed && c.alive).map(|c| c.id.clone()).collect();
                (!v.is_empty()).then_some(LaRef::Herd(v))
            }
            "carcass" => store.carcass.iter().find(|(_, c)| &c.place == p && !c.butchered).map(|(k, _)| LaRef::Carcass(*k)),
            "trap" => store.traps.iter().find(|(_, t)| &t.place == p).map(|(k, _)| LaRef::Trap(*k)),
            "item:sheaves" => store.lots.iter().find(|(_, l)| &l.place == p && l.grain_kg > 0.0).map(|(k, _)| LaRef::Lot(*k)),
            "tracks" => store.traces.get(p).and_then(|v| v.iter().any(|t| t.kind.starts_with("prints") || t.kind == "hooves").then(|| LaRef::Tracks(p.clone()))),
            _ => None,
        };
        if r.is_some() {
            return r;
        }
    }
    None
}

/// The merged creature view: body facts plus the herd record.
fn creature_state(f: &LaFacts, store: &LandStore, id: &EntityId) -> Option<(LaCreature, HerdRec)> {
    let c = f.creature(id)?.clone();
    let mut rec = store.rec(id);
    if rec.owner.is_none() {
        rec.owner = c.owner;
    }
    Some((c, rec))
}

/// judge(frame, facts, store) (s12 3.6.2): the first failure wins.
pub fn judge(fr: &LaFrame, f: &LaFacts, store: &LandStore) -> Result<LaRuling, FamRefusal> {
    let d = data();
    let c = d.classes.get(&fr.class).ok_or_else(|| refuse("not_understood"))?;
    let a = &f.actor;
    // body
    if !a.alive || !a.conscious || a.asleep {
        return Err(refuse("dead"));
    }
    if (c.actor == "animal") == a.human {
        return Err(refuse("species_cannot"));
    }
    let b = &c.body;
    if a.human {
        if b.hands > 0 && (a.hands < 1 || a.grip < 0.25) {
            return Err(refuse("species_cannot"));
        }
        if a.grip < b.grip || (b.fine && a.grip < we_contracts::world::FINE_GRIP) {
            return Err(refuse("species_cannot"));
        }
        if a.hands < b.hands {
            return Err(refuse("no_hands"));
        }
        if a.grip_kg < 4.0 * b.grip {
            return Err(refuse("weak_grip"));
        }
    }
    if b.can.as_ref().is_some_and(|x| !a.can.contains(x)) || b.diet.as_ref().is_some_and(|x| a.diet.as_ref() != Some(x)) || b.behave.as_ref().is_some_and(|x| !a.behave.contains(x)) {
        return Err(refuse("species_cannot"));
    }
    if b.stand && ["lying", "sitting", "kneeling"].contains(&a.posture.as_str()) {
        return Err(refuse("not_standing"));
    }
    if f.place.lux < b.lux {
        return Err(refuse("too_dark"));
    }
    // patient
    let patient = match &fr.patient {
        Some(p) => p.clone(),
        None => default_patient(c, f, store).ok_or_else(|| refuse("no_patient"))?,
    };
    if !c.patient.iter().any(|k| k == patient.kind()) {
        return Err(refuse("no_patient"));
    }
    let mut owner = None;
    let crop_kind: Option<String> = match &patient {
        LaRef::Plot(p) => store.plots.get(p).and_then(|x| x.crop.clone()).and_then(|k| d.crops.crops.get(&k).map(|c| c.kind.clone())),
        _ => None,
    };
    // tool
    let tool = pick_tool(c, f, crop_kind.as_deref(), fr.instrument.as_ref()).map_err(refuse)?;
    // material
    let mut material = None;
    if let Some(m) = &c.material {
        if m.tag == "water" {
            if !(f.place.water_near || f.place.water) {
                return Err(refuse("no_water"));
            }
        } else {
            let mut items: Vec<&LaItem> = f.items().collect();
            items.sort_by(|x, y| (Some(&x.id) != fr.material.as_ref()).cmp(&(Some(&y.id) != fr.material.as_ref())).then_with(|| x.id.cmp(&y.id)));
            let found = items.into_iter().find(|i| {
                i.tags().contains(&m.tag) && (m.tag != "seed" || m.how.as_ref().is_none_or(|how| i.crop_id().and_then(|cr| d.crops.crops.get(&cr)).is_some_and(|cr| &cr.how == how)))
            });
            match found {
                Some(i) => material = Some(i.id.clone()),
                None if m.optional => {}
                None => return Err(refuse(match m.tag.as_str() {
                    "seed" => "no_seed",
                    "feed" => "no_feed",
                    _ => "no_tool",
                })),
            }
        }
    }
    // place
    let pl = &f.place;
    let pn = &c.place;
    if !pn.medium.is_empty() && !pn.medium.contains(&pl.medium) && !(pn.needs.as_deref() == Some("water") && pl.water_near) {
        return Err(refuse("wrong_medium"));
    }
    match pn.needs.as_deref() {
        Some("soil") if !pl.soil => return Err(refuse("no_soil")),
        Some("trees") if pl.trees == 0 => return Err(refuse("no_trees")),
        Some("grass") => {
            let g = &d.forage.grass;
            if (!pl.biome.as_ref().is_some_and(|b| g.biomes.contains(b)) && !pl.grass) || pl.t_c < g.t_min {
                return Err(refuse("no_grass"));
            }
        }
        Some("water") if !(pl.water || pl.water_near) => return Err(refuse("no_water")),
        Some("forage") => {
            if let LaRef::Forage(_, k) = &patient {
                if !forage_growing(k, pl) {
                    return Err(refuse("no_forage"));
                }
            }
        }
        _ => {}
    }
    if pn.near.as_deref() == Some("water") && !pl.water_near && !pl.water {
        return Err(refuse("no_water"));
    }
    if let Some(s) = &pl.surface {
        if pn.surface_not.contains(s) {
            return Err(refuse(if pl.soil && (s == "snow" || s == "ice") { "frozen_ground" } else { "bad_surface" }));
        }
    }
    if pn.air_min_c.is_some_and(|m| pl.t_c < m) {
        return Err(refuse(if pn.needs.as_deref() == Some("soil") { "frozen_ground" } else { "too_cold" }));
    }
    // patient state
    let n = &c.need;
    let need_tilled = d.crops.soil.need_tilled;
    match &patient {
        LaRef::Plot(p) => {
            let plot = store.plots.get(p).cloned().unwrap_or_default();
            owner = plot.owner.or(pl.owner).or_else(|| store.claim_of(&pl.id));
            if n.tilled_max.is_some_and(|m| plot.tilled >= m) {
                return Err(refuse("already_tilled"));
            }
            let tmin = match &n.tilled_min {
                Some(data::NumOrKey::Num(x)) => Some(*x),
                Some(data::NumOrKey::Key(_)) => Some(need_tilled),
                None => None,
            };
            if tmin.is_some_and(|m| plot.tilled < m) {
                return Err(refuse("not_tilled"));
            }
            if n.crop == Some(false) && plot.crop.is_some() {
                let seed_crop = material.as_ref().and_then(|m| f.item(m)).and_then(LaItem::crop_id);
                if plot.sown >= 0.999 {
                    return Err(refuse("already_sown"));
                }
                if seed_crop.is_some() && seed_crop != plot.crop {
                    return Err(refuse("already_sown"));
                }
            }
            if n.crop == Some(true) && plot.crop.is_none() {
                return Err(refuse("no_crop"));
            }
            if n.ripe == Some(true) && !plot.ripe {
                return Err(refuse("not_ripe"));
            }
            if n.weeds_min.is_some_and(|m| plot.weeds < m) {
                return Err(refuse("nothing_to_weed"));
            }
        }
        LaRef::Tree(p, i) => {
            if store.trees.get(p).is_some_and(|t| t.felled > *i) || pl.trees <= *i {
                return Err(refuse("tree_down"));
            }
            owner = pl.owner.or_else(|| store.claim_of(&pl.id));
        }
        LaRef::Creature(id) => {
            let (cr, rec) = creature_state(f, store, id).ok_or_else(|| refuse("no_patient"))?;
            let sp = d.beasts.species.get(&cr.sp);
            owner = rec.owner;
            let alive = cr.alive && !rec.dead;
            if n.alive == Some(true) && !alive {
                return Err(refuse("not_alive"));
            }
            if n.tame == Some(true) && !rec.tamed {
                return Err(refuse("not_tame"));
            }
            if n.tame == Some(false) && rec.tamed {
                return Err(refuse("already_tame"));
            }
            if n.wild == Some(true) && rec.tamed {
                return Err(refuse("not_wild"));
            }
            if n.tamable == Some(true) && sp.is_none_or(|s| s.tame_sessions == 0) {
                return Err(refuse("not_tamable"));
            }
            if n.lactating == Some(true) && (!cr.lactating || sp.is_none_or(|s| s.milk_kg_per_kg_day <= 0.0)) {
                return Err(refuse("not_lactating"));
            }
            if n.wool == Some(true) {
                let regrow = sp.and_then(|s| s.wool_regrow_days).unwrap_or(365.0);
                if sp.is_none_or(|s| s.wool_kg_per_kg <= 0.0) || rec.wool_day.is_some_and(|w| ((f.day - w) as f64) < regrow) {
                    return Err(refuse("no_wool"));
                }
            }
            if n.restrained == Some(true) && !(rec.restrained || rec.tamed || cr.trapped) {
                return Err(refuse("not_restrained"));
            }
            if n.draft == Some(true) && sp.is_none_or(|s| !s.draft) {
                return Err(refuse("not_draft"));
            }
            if n.harnessed == Some(false) && rec.harnessed {
                return Err(refuse("already_harnessed"));
            }
            if n.harnessed == Some(true) && !rec.harnessed {
                return Err(refuse("not_harnessed"));
            }
            if n.hurt == Some(true) && !rec.hurt {
                return Err(refuse("not_hurt"));
            }
            if n.leadable == Some(true) && sp.is_none_or(|s| !s.lead) {
                return Err(refuse("not_leadable"));
            }
            if n.breeding == Some(true) && !cr.breeding {
                return Err(refuse("not_breeding"));
            }
            if c.op == "hunt" {
                if let Some(t) = &tool {
                    if t.alt.range_m.is_some_and(|r| cr.dist_m > r.max(d.beasts.species.get(&cr.sp).map_or(0.0, |s| s.flee_m))) {
                        return Err(refuse("out_of_reach"));
                    }
                }
            }
        }
        LaRef::Herd(ids) => {
            if ids.iter().all(|i| creature_state(f, store, i).is_none_or(|(c, r)| !c.alive || r.dead)) {
                return Err(refuse("not_alive"));
            }
            if n.tame == Some(true) && !ids.iter().any(|i| store.rec(i).tamed) {
                return Err(refuse("not_tame"));
            }
            owner = ids.first().and_then(|i| creature_state(f, store, i)).and_then(|(_, r)| r.owner);
        }
        LaRef::Carcass(k) => {
            let cc = store.carcass.get(k).ok_or_else(|| refuse("no_patient"))?;
            if n.butchered == Some(false) && cc.butchered {
                return Err(refuse("already_butchered"));
            }
            owner = cc.owner;
        }
        LaRef::Trap(k) => owner = store.traps.get(k).ok_or_else(|| refuse("no_patient"))?.owner,
        LaRef::Lot(k) => {
            owner = store.lots.get(k).ok_or_else(|| refuse("no_patient"))?.owner;
            // The lot is the record of the grain; what is threshed are the sheaves themselves.
            if ops::sheaves_at_hand(f).is_none() {
                return Err(refuse("no_patient"));
            }
        }
        _ => {}
    }
    if owner.is_none() && patient.place_kind() && PLACE_OPS.contains(&c.op.as_str()) {
        owner = pl.owner.or_else(|| store.claim_of(&pl.id));
    }
    let offence = c.society.get("owner_other").and_then(|k| {
        let o = owner?;
        (o != a.id && !f.consent.contains(&o)).then(|| {
            let mut q = SocialQual::new(QualKind::Law, k, a.id).victim(Some(EntityId::Actor(o)));
            q.offence = offence_of(k);
            q
        })
    });
    let quality = tool.as_ref().map_or(0.0, |t| {
        t.alt.quality.or_else(|| t.item.as_ref().and_then(|i| f.item(i)).map(LaItem::quality)).unwrap_or(if t.item.is_none() && hand_tag(&t.alt.tag) { data().tools.hands.quality } else { 0.0 })
    });
    let check = check_spec(c, &patient, f, store, quality);
    Ok(LaRuling { class: fr.class.clone(), op: c.op.clone(), patient, owner, tool, material, check, quality, offence })
}

/// check_spec (only with a skill): hunt difficulty from the species' stalk; modifiers.
pub fn check_spec(c: &LaClass, patient: &LaRef, f: &LaFacts, store: &LandStore, quality: f64) -> Option<CheckSpec> {
    let skill = skill_of(c.skill.as_deref()?)?;
    let mut diff = difficulty_of(c.difficulty.as_deref()?)?;
    let creature = if let LaRef::Creature(id) = patient { f.creature(id) } else { None };
    if c.op == "hunt" {
        if let Some(s) = creature.and_then(|cr| data().beasts.species.get(&cr.sp)) {
            diff = difficulty_of(&s.stalk).unwrap_or(diff);
        }
    }
    let mut m = 0i32;
    if f.place.rain_mm > 0.0 && ["reap", "thresh", "gather", "trap_set"].contains(&c.op.as_str()) {
        m -= 10;
    }
    if f.place.lux < 50.0 && ["hunt", "fish"].contains(&c.op.as_str()) {
        m += 5;
    }
    if creature.is_some_and(|cr| store.rec(&cr.id).tamed) && ["milk", "shear", "harness", "treat", "lead", "slaughter"].contains(&c.op.as_str()) {
        m += 10;
    }
    let mut cs = CheckSpec::new(skill, diff);
    cs.modifier = m.clamp(-60, 60) as i16;
    cs.tool = Some(ToolBonus { for_skills: vec![skill], quality: quality.clamp(-25.0, 25.0) as i8 });
    Some(cs)
}

/// skill_mult(level 0..100) = 0.5 + level / 100.
pub fn skill_mult(level: f64) -> f64 {
    0.5 + level.clamp(0.0, 100.0) / 100.0
}

/// body_mult(view, op), clamped to 0.1..1.6.
pub fn body_mult(a: &LaActor, op: &str) -> f64 {
    let mut m = (1.0 - 0.6 * a.pain.clamp(0.0, 1.0)) * (0.5 + 0.5 * a.effort.clamp(0.0, 1.0)) * (1.0 - 0.7 * a.cold.clamp(0.0, 1.0));
    if a.shivering {
        m *= 0.8;
    }
    if WALK_OPS.contains(&op) {
        m *= a.speed_mult.clamp(0.0, 1.5);
    }
    m.clamp(0.1, 1.6)
}

/// Units per hour of a ruling.
pub fn rate_per_h(c: &LaClass, r: &LaRuling, f: &LaFacts) -> f64 {
    let d = data();
    let Some(t) = &r.tool else {
        // Tool-less (animal) classes: jobs by job_min, hours by the clock.
        return match c.unit.as_str() {
            "job" => 60.0 / c.job_min.unwrap_or(1.0).max(1e-6),
            _ => 1.0,
        };
    };
    let base = if c.unit == "job" {
        60.0 / (t.alt.job_min.or(c.job_min).unwrap_or(1.0) * t.alt.job_mult.unwrap_or(1.0)).max(1e-6)
    } else {
        match t.alt.rate_from.as_deref() {
            Some("container") => {
                let cap = t.item.as_ref().and_then(|i| f.item(i)).and_then(LaItem::cap_l).unwrap_or(5.0);
                let trips = if f.place.water_near || f.place.water { 12.0 } else { 0.0 };
                cap * trips / d.crops.water.l_per_m2
            }
            Some("forage") => match &r.patient {
                LaRef::Forage(_, k) => d.forage.kinds.get(k).map_or(0.0, |x| x.kg_h) * f.place.richness,
                _ => 0.0,
            },
            _ => t.alt.rate,
        }
    };
    let skill = t.alt.skill.as_ref().or(c.skill.as_ref()).and_then(|s| f.actor.skills.get(s)).copied().unwrap_or(50.0);
    let sm = if c.skill.is_some() || t.alt.skill.is_some() { skill_mult(skill) } else { 1.0 };
    // s12 3.6.2: rate_per_h = base * skill_mult * body_mult * (1 + q/100), jobs and hour classes
    // (hunt, fish, herd, lead) included; only tool-less beast acts run by the clock (returned above).
    let job_like = c.unit == "job";
    let mult = if job_like { 1.0 } else { sm * body_mult(&f.actor, &c.op) * (1.0 + r.quality / 100.0) };
    let job_mult = if c.unit == "job" { sm.max(0.1) * body_mult(&f.actor, &c.op) * (1.0 + r.quality / 100.0) } else { 1.0 };
    (base * mult * job_mult).max(1e-9)
}

/// job_seconds = 3600 / rate.
pub fn job_seconds(rate: f64) -> f64 {
    3600.0 / rate.max(1e-9)
}

/// units_in(s) = rate * s / 3600.
pub fn units_in(rate: f64, s: f64) -> f64 {
    rate * s / 3600.0
}

/// Land grades with their unit multipliers (s12 7.1).
pub fn grade_of(degree: Option<Degree>) -> (Grade, f64) {
    match degree.map(Degree::value) {
        None => (Grade::Good, 1.0),
        Some(3) => (Grade::Good, 1.15),
        Some(2) => (Grade::Good, 1.0),
        Some(1) | Some(0) => (Grade::Poor, 0.8),
        Some(-1) => (Grade::Fail, 0.3),
        Some(-2) => (Grade::Fail, 0.0),
        Some(-3) => (Grade::Spoil, 0.0),
        Some(_) => (Grade::Harm, 0.0),
    }
}

/// MET of a ruling and kcal for a duration.
pub fn met_kcal(c: &LaClass, r: &LaRuling, kg: f64, seconds: f64) -> (f64, f64) {
    let met = r.tool.as_ref().and_then(|t| t.alt.met).or(c.met).unwrap_or(2.0);
    (met, met * if kg > 0.0 { kg } else { 70.0 } * seconds / 3600.0)
}

/// Default difficulty used when a hunt's species is unknown.
pub const HUNT_DEFAULT: Difficulty = Difficulty::Hard;
