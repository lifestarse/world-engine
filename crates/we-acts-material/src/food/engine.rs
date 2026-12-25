//! Food binding, judgement, cost, outcome and offer (s12 3.1.3 - 3.1.5).

use super::data::{data, FoodClass, TraceDef};
use super::*;
use crate::common::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::actions::EntityId;
use we_contracts::scales::{MoodAxis, Role};
use we_core::id::ActorId;
use we_core::scale::Degree;

/// Where a perceived thing is.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Where {
    Hand,
    Near,
    Far,
}

impl Where {
    pub fn reach(self) -> bool {
        matches!(self, Where::Hand | Where::Near)
    }
}

/// A perceived thing (food, tool or both).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodThing {
    pub id: EntityId,
    #[serde(default)]
    pub food: Option<FoodState>,
    /// Key into the food tools table ("knife", "small_pot"...).
    #[serde(default)]
    pub tool: Option<String>,
    pub at: Where,
    #[serde(default)]
    pub mass_kg: Option<f64>,
    #[serde(default = "one_u32")]
    pub count: u32,
    #[serde(default)]
    pub owner: Option<ActorId>,
    /// Hands of the actor that hold it while it is in hand (a two-handed thing: 2).
    #[serde(default = "one_u8")]
    pub grips: u8,
}

fn one_u32() -> u32 {
    1
}
fn one_u8() -> u8 {
    1
}

impl FoodThing {
    pub fn food(id: EntityId, fs: FoodState, at: Where, mass_kg: f64) -> FoodThing {
        FoodThing { id, food: Some(fs), tool: None, at, mass_kg: Some(mass_kg), count: 1, owner: None, grips: 1 }
    }
    pub fn tool(id: EntityId, tool: &str, at: Where) -> FoodThing {
        FoodThing { id, food: None, tool: Some(tool.to_string()), at, mass_kg: None, count: 1, owner: None, grips: 1 }
    }
    /// mass(thing) = mass_kg or unit_kg * count.
    pub fn mass(&self) -> f64 {
        self.mass_kg.unwrap_or_else(|| self.food.as_ref().and_then(|f| f.def()).map_or(0.0, |d| d.unit_kg * f64::from(self.count)))
    }
    pub fn caps(&self) -> Vec<String> {
        self.tool.as_ref().and_then(|t| data().tools.tools.get(t)).map(|t| t.caps.clone()).unwrap_or_default()
    }
    fn tool_def(&self) -> Option<&'static super::data::ToolDef> {
        self.tool.as_ref().and_then(|t| data().tools.tools.get(t))
    }
    fn is_water(&self) -> bool {
        self.food.as_ref().is_some_and(|f| f.food == "water")
    }
}

/// A perceived living being (milk source, recipient).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodBeing {
    pub id: EntityId,
    pub person: bool,
    pub alive: bool,
    pub conscious: bool,
    #[serde(default)]
    pub lactating: bool,
    #[serde(default)]
    pub infant: bool,
    #[serde(default)]
    pub tame: bool,
    #[serde(default)]
    pub tied: bool,
    /// Milk-table key ("cow") or world species class ("ungulate").
    #[serde(default)]
    pub species: Option<String>,
    /// Diet of a beast (herbivore, carnivore, omnivore); None for persons.
    #[serde(default)]
    pub diet: Option<String>,
    /// The being agreed to be fed (None = unknown).
    #[serde(default)]
    pub consent: Option<bool>,
    #[serde(default)]
    pub owner: Option<ActorId>,
    pub at: Where,
}

/// The actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodActor {
    pub id: ActorId,
    pub alive: bool,
    pub awake: bool,
    pub hands: u8,
    pub hands_free: u8,
    pub mouth: bool,
    #[serde(default)]
    pub lactating: bool,
    /// Diet of a beast actor (None = human).
    #[serde(default)]
    pub diet: Option<String>,
    #[serde(default = "one_f")]
    pub pace: f64,
    /// Craft skill level 0..100.
    #[serde(default)]
    pub craft: f64,
    #[serde(default)]
    pub cold_hands: bool,
    #[serde(default)]
    pub mouth_has: Option<EntityId>,
    /// Hunger and thirst on the 0..9 scale of the menu.
    #[serde(default)]
    pub hunger: f64,
    #[serde(default)]
    pub thirst: f64,
    #[serde(default)]
    pub poison: Option<FoodPoison>,
}

fn one_f() -> f64 {
    1.0
}

impl FoodActor {
    pub fn human(id: ActorId) -> FoodActor {
        FoodActor { id, alive: true, awake: true, hands: 2, hands_free: 2, mouth: true, lactating: false, diet: None, pace: 1.0, craft: 50.0, cold_hands: false, mouth_has: None, hunger: 0.0, thirst: 0.0, poison: None }
    }
    pub fn beast(id: ActorId, diet: &str) -> FoodActor {
        FoodActor { hands: 0, hands_free: 0, diet: Some(diet.to_string()), craft: 0.0, ..FoodActor::human(id) }
    }
}

/// A heat source of the place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeatSrc {
    pub kind: String,
    pub lit: bool,
}

/// The place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodPlace {
    pub id: Option<EntityId>,
    pub water: bool,
    #[serde(default = "yes")]
    pub water_clean: bool,
    #[serde(default)]
    pub salt_water: bool,
    pub surface: bool,
    pub cold: bool,
    pub frost: bool,
    pub air_c: f64,
    #[serde(default = "rh")]
    pub rh_pct: f64,
    #[serde(default)]
    pub sun: bool,
    #[serde(default = "lux")]
    pub lux: f64,
    #[serde(default)]
    pub heat: Vec<HeatSrc>,
}

fn yes() -> bool {
    true
}
fn rh() -> f64 {
    60.0
}
fn lux() -> f64 {
    300.0
}

impl Default for FoodPlace {
    fn default() -> FoodPlace {
        FoodPlace { id: None, water: false, water_clean: true, salt_water: false, surface: false, cold: false, frost: false, air_c: 20.0, rh_pct: 60.0, sun: false, lux: 300.0, heat: Vec::new() }
    }
}

/// Everything the family reads (a perception-filtered snapshot).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodFacts {
    pub actor: FoodActor,
    #[serde(default)]
    pub things: Vec<FoodThing>,
    #[serde(default)]
    pub beings: Vec<FoodBeing>,
    pub place: FoodPlace,
    pub now_min: i64,
    #[serde(default)]
    pub step_s: Option<f64>,
}

impl FoodFacts {
    pub fn new(actor: FoodActor) -> FoodFacts {
        FoodFacts { actor, things: Vec::new(), beings: Vec::new(), place: FoodPlace::default(), now_min: 0, step_s: None }
    }
    pub fn thing(&self, id: &EntityId) -> Option<&FoodThing> {
        self.things.iter().find(|t| &t.id == id)
    }
    pub fn being(&self, id: &EntityId) -> Option<&FoodBeing> {
        self.beings.iter().find(|b| &b.id == id)
    }
    /// Things in deterministic order: in-hand first, then near, then far, then by id.
    pub fn sorted_things(&self) -> Vec<&FoodThing> {
        let mut v: Vec<&FoodThing> = self.things.iter().collect();
        v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        v
    }
    fn sorted_beings(&self) -> Vec<&FoodBeing> {
        let mut v: Vec<&FoodBeing> = self.beings.iter().collect();
        v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        v
    }
    /// Heat modes available at the place, with the kind that gives each (first lit source wins).
    pub fn heat_modes(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for h in self.place.heat.iter().filter(|h| h.lit) {
            let kind = if data().tools.heat_modes.contains_key(&h.kind) { h.kind.clone() } else { "fire".to_string() };
            for m in data().tools.heat_modes.get(&kind).into_iter().flatten() {
                if !out.iter().any(|(mm, _)| mm == m) {
                    out.push((m.clone(), kind.clone()));
                }
            }
        }
        if self.place.sun {
            for m in data().tools.heat_modes.get("sun").into_iter().flatten() {
                if !out.iter().any(|(mm, _)| mm == m) {
                    out.push((m.clone(), "sun".to_string()));
                }
            }
        }
        out
    }
}

/// Amount words of the old text frames as an enum (s12 3.1.4).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Amount {
    All,
    Half,
    Piece,
    Morsel,
    Little,
    Sip,
    Bit,
    Share(f64),
}

impl Amount {
    pub fn share(self) -> f64 {
        match self {
            Amount::All => 1.0,
            Amount::Half => 0.5,
            Amount::Piece => 0.25,
            Amount::Morsel | Amount::Little => 0.1,
            Amount::Sip | Amount::Bit => 0.05,
            Amount::Share(f) => f.clamp(0.0, 1.0),
        }
    }
}

/// What a role is bound to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bind {
    Entity(EntityId),
    /// The place itself (drink from the river).
    Place,
}

impl Bind {
    pub fn entity(&self) -> Option<&EntityId> {
        match self {
            Bind::Entity(e) => Some(e),
            Bind::Place => None,
        }
    }
}

/// A typed food intent (s12 8: no text frames).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodFrame {
    pub class: String,
    #[serde(default)]
    pub roles: BTreeMap<Role, Bind>,
    #[serde(default)]
    pub amount: Option<Amount>,
}

impl FoodFrame {
    pub fn new(class: &str) -> FoodFrame {
        FoodFrame { class: class.to_string(), roles: BTreeMap::new(), amount: None }
    }
    #[must_use]
    pub fn with(mut self, role: Role, id: EntityId) -> FoodFrame {
        self.roles.insert(role, Bind::Entity(id));
        self
    }
    fn get(&self, r: Role) -> Option<&EntityId> {
        self.roles.get(&r).and_then(Bind::entity)
    }
}

/// Cost of a ruling (s12 3.1.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodCost {
    pub active_s: f64,
    pub passive_s: f64,
    pub attend: bool,
    pub met: String,
    pub process: bool,
}

/// An allowed food act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodVerdict {
    /// The class after resolution (fry may become roast).
    pub class: String,
    pub frame: FoodFrame,
    #[serde(default)]
    pub check: Option<CheckSpec>,
    pub quals: Vec<SocialQual>,
    /// The heat kind used (pace of cooking).
    #[serde(default)]
    pub heat_kind: Option<String>,
    pub cost: FoodCost,
}

const NOHANDS_OK: &[&str] = &["eat", "drink", "sniff", "taste", "spit", "vomit", "feed", "breastfeed", "give_drink"];
const CONSUMING: &[&str] = &["eat", "drink", "taste", "feed", "give_drink", "cut", "boil", "fry", "roast", "bake", "smoke", "salt", "grind", "butcher", "mix", "knead", "ferment", "churn", "gut", "pluck", "peel", "crack"];

fn alt_of(c: &str) -> &'static [&'static str] {
    match c {
        "fry" => &["roast"],
        "bake" => &["roast"],
        "knead" => &["mix"],
        _ => &[],
    }
}

fn class(c: &str) -> Option<&'static FoodClass> {
    data().classes.get(c)
}

fn refuse(code: &str) -> FamRefusal {
    FamRefusal::new(FOOD, code)
}

fn keys_of(t: &FoodThing) -> Vec<String> {
    t.food.as_ref().map(FoodState::keys).unwrap_or_default()
}

fn intersects(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| b.contains(x))
}

/// Fill unset roles (s12 3.1.3 bind): in-hand before near, then by id.
pub fn bind(cls: &str, frame: &FoodFrame, facts: &FoodFacts) -> FoodFrame {
    let Some(c) = class(cls) else { return frame.clone() };
    let mut f = frame.clone();
    f.class = cls.to_string();
    let things = facts.sorted_things();
    if c.roles.contains_key("patient") && !f.roles.contains_key(&Role::Patient) {
        if let Some(t) = things.iter().find(|t| t.at.reach() && intersects(&keys_of(t), &c.need.prop)) {
            f.roles.insert(Role::Patient, Bind::Entity(t.id.clone()));
        } else if cls == "drink" && facts.place.water {
            f.roles.insert(Role::Source, Bind::Place);
        }
    }
    let patient = f.get(Role::Patient).cloned();
    for (role_key, role) in [("instrument", Role::Instrument), ("destination", Role::Destination)] {
        if c.roles.get(role_key).map(String::as_str) == Some("tool") && !f.roles.contains_key(&role) && !c.need.tool.is_empty() {
            let best = things
                .iter()
                .filter(|t| t.at.reach() && Some(&t.id) != patient.as_ref() && intersects(&t.caps(), &c.need.tool))
                .min_by_key(|t| (t.tool_def().is_some_and(|d| d.improvised), t.at != Where::Hand));
            if let Some(t) = best {
                f.roles.insert(role, Bind::Entity(t.id.clone()));
            }
        }
    }
    if !c.need.material.is_empty() && !f.roles.contains_key(&Role::Material) {
        if let Some(t) = things.iter().find(|t| t.at.reach() && Some(&t.id) != patient.as_ref() && intersects(&keys_of(t), &c.need.material)) {
            f.roles.insert(Role::Material, Bind::Entity(t.id.clone()));
        }
    }
    if cls == "fry" && !f.roles.contains_key(&Role::Material) {
        if let Some(t) = things.iter().find(|t| t.at.reach() && Some(&t.id) != patient.as_ref() && keys_of(t).iter().any(|k| k == "fat")) {
            f.roles.insert(Role::Material, Bind::Entity(t.id.clone()));
        }
    }
    if c.need.beast_milk && !f.roles.contains_key(&Role::Source) {
        if let Some(b) = facts.sorted_beings().into_iter().find(|b| !b.person && milk_species(b).is_some()) {
            f.roles.insert(Role::Source, Bind::Entity(b.id.clone()));
        }
    }
    if c.need.infant && !f.roles.contains_key(&Role::Recipient) {
        if let Some(b) = facts.sorted_beings().into_iter().find(|b| b.infant) {
            f.roles.insert(Role::Recipient, Bind::Entity(b.id.clone()));
        }
    }
    f
}

/// Milk-table key of a being (direct species or the world-class bridge).
pub fn milk_species(b: &FoodBeing) -> Option<String> {
    let sp = b.species.as_ref()?;
    if data().tools.milk.contains_key(sp) {
        return Some(sp.clone());
    }
    data().tools.beast_milk.get(sp).cloned()
}

fn not_prop(prop: &str) -> String {
    match prop {
        "edible" | "herbivore_food" | "carnivore_food" => "not_edible".into(),
        "drinkable" => "not_drinkable".into(),
        "liquid" | "pourable" => "not_liquid".into(),
        "boilable" => "not_cookable".into(),
        "raw_meat" => "not_washable".into(),
        p => format!("not_{p}"),
    }
}

/// judge(class, bound frame, facts) (s12 3.1.3 judge; first failing rule wins).
pub fn judge_bound(cls: &str, f: &FoodFrame, facts: &FoodFacts) -> Result<Option<String>, FamRefusal> {
    let c = class(cls).ok_or_else(|| refuse("unclear"))?;
    let a = &facts.actor;
    let tried = |code: &str| refuse(code).tried(c.work.s.min(20.0));
    // 1. body
    if !a.alive {
        return Err(refuse("species_cannot"));
    }
    if !a.awake {
        return Err(refuse("asleep"));
    }
    if c.need.hands > 0 && a.hands == 0 && !NOHANDS_OK.contains(&cls) {
        return Err(refuse("no_hands"));
    }
    if a.hands == 0 && ["eat", "drink", "taste"].contains(&cls) && !a.mouth {
        return Err(refuse("species_cannot"));
    }
    if a.hands > 0 && c.need.hands > 0 {
        // The hands that hold the things of the act are usable for it (s11 8.4), both of a two-handed one.
        let held_bound: u8 = f.roles.values().filter_map(Bind::entity).filter_map(|e| facts.thing(e)).filter(|t| t.at == Where::Hand).map(|t| t.grips).sum();
        if a.hands_free.saturating_add(held_bound) < c.need.hands.min(a.hands) {
            return Err(refuse("hands_busy"));
        }
    }
    if c.need.lactating && !a.lactating {
        return Err(refuse("not_lactating"));
    }
    // 2. spit / vomit
    if cls == "spit" {
        return if a.mouth_has.is_some() { Ok(None) } else { Err(refuse("nothing_to_spit")) };
    }
    if cls == "vomit" {
        return Ok(None);
    }
    // 3. patient
    let drink_place = cls == "drink" && f.get(Role::Patient).is_none() && f.roles.get(&Role::Source) == Some(&Bind::Place);
    let mut patient: Option<&FoodThing> = None;
    if c.roles.contains_key("patient") && !drink_place {
        let Some(pid) = f.get(Role::Patient) else { return Err(refuse("no_patient")) };
        let Some(t) = facts.thing(pid) else { return Err(refuse("unknown_thing")) };
        if !t.at.reach() {
            return Err(refuse("out_of_reach"));
        }
        let Some(fs) = &t.food else { return Err(refuse("not_food")) };
        let keys = fs.keys();
        if !c.need.prop.is_empty() && !intersects(&keys, &c.need.prop) {
            return Err(refuse(&not_prop(&c.need.prop[0])));
        }
        if ["eat", "taste"].contains(&cls) {
            match &a.diet {
                None => {
                    if !keys.iter().any(|k| k == "edible" || (cls == "taste" && (k == "drinkable" || k == "cookable" || k == "fermentable"))) {
                        return Err(refuse("not_edible"));
                    }
                }
                Some(d) => {
                    if !diet_ok(fs, Some(d.as_str())) {
                        return Err(refuse("wrong_diet"));
                    }
                }
            }
        }
        patient = Some(t);
    }
    // 4. tools
    if !c.need.tool.is_empty() {
        let role = if c.roles.get("destination").map(String::as_str) == Some("tool") { Role::Destination } else { Role::Instrument };
        let mut caps: Vec<String> = f.get(role).and_then(|id| facts.thing(id)).filter(|t| t.at.reach()).map(FoodThing::caps).unwrap_or_default();
        if facts.place.surface {
            caps.push("surface".into());
        }
        if !intersects(&caps, &c.need.tool) {
            return Err(refuse(&format!("no_{}", c.need.tool[0])));
        }
    }
    if !c.need.material.is_empty() {
        let ok = f.get(Role::Material).and_then(|id| facts.thing(id)).is_some_and(|t| t.at.reach() && intersects(&keys_of(t), &c.need.material));
        if !ok {
            // s12 7.4: name the missing material instead of a blanket no_salt.
            return Err(refuse(&format!("no_material:{}", c.need.material[0])));
        }
    }
    if cls == "ferment" {
        if let Some(need) = patient.and_then(|t| t.food.as_ref()).and_then(|fs| fs.def()).and_then(|d| d.ferment_needs.clone()) {
            let has = facts.things.iter().any(|t| t.at.reach() && t.food.as_ref().is_some_and(|fs| fs.food == need));
            if !has {
                return Err(refuse(&format!("no_material:{need}")));
            }
        }
    }
    // 5. living roles
    if c.need.beast_milk {
        let Some(sid) = f.get(Role::Source) else { return Err(refuse("no_beast")) };
        let Some(b) = facts.being(sid) else { return Err(refuse("no_beast")) };
        if b.person {
            return Err(refuse("no_beast"));
        }
        if !b.alive {
            return Err(refuse("dead"));
        }
        if !b.lactating || milk_species(b).is_none() {
            return Err(tried("no_milk"));
        }
    }
    if c.need.recipient {
        let Some(rid) = f.get(Role::Recipient) else { return Err(refuse("no_recipient")) };
        let Some(b) = facts.being(rid) else { return Err(refuse("no_recipient")) };
        if !b.alive {
            return Err(refuse("dead"));
        }
        if !b.conscious {
            return Err(tried("cannot_swallow"));
        }
        if c.need.infant && !b.infant {
            return Err(refuse("not_infant"));
        }
        if cls == "feed" {
            if let Some(fs) = patient.and_then(|t| t.food.as_ref()) {
                if !diet_ok(fs, b.diet.as_deref()) {
                    return Err(tried("wrong_diet"));
                }
            }
        }
    }
    // 6. place
    if c.need.water && !drink_place {
        let liquid_patient = patient.and_then(|t| t.food.as_ref()).is_some_and(|fs| fs.keys().iter().any(|k| k == "liquid"));
        let has_water = facts.place.water || facts.things.iter().any(|t| t.at.reach() && t.is_water() && Some(&t.id) != patient.map(|p| &p.id));
        if !has_water && !(cls == "boil" && liquid_patient) {
            return Err(refuse("no_water"));
        }
    }
    if c.need.surface {
        let has = facts.place.surface || facts.things.iter().any(|t| t.at.reach() && t.caps().iter().any(|c| c == "surface"));
        if !has {
            return Err(refuse("no_surface"));
        }
    }
    if c.need.cold && !(facts.place.cold || facts.place.air_c <= data().spoil.chill.cold_c) {
        return Err(refuse("no_cold"));
    }
    if c.need.frost && !(facts.place.frost || facts.place.air_c <= data().spoil.chill.freeze_c) {
        return Err(refuse("no_frost"));
    }
    let mut heat_kind = None;
    if !c.need.heat.is_empty() {
        let modes = facts.heat_modes();
        if modes.is_empty() {
            return Err(refuse("no_heat"));
        }
        match modes.iter().find(|(m, _)| c.need.heat.contains(m)) {
            None => return Err(refuse("heat_wrong")),
            Some((_, k)) => heat_kind = Some(k.clone()),
        }
    }
    if c.passive.as_deref() == Some("cook") {
        if let (Some(fs), Some(m)) = (patient.and_then(|t| t.food.as_ref()), c.method.as_deref().and_then(CookMethod::of)) {
            if cook_minutes(fs, m, patient.map_or(1.0, FoodThing::mass), heat_kind.as_deref()).is_none() {
                return Err(refuse("not_cookable"));
            }
        }
    }
    if c.passive.as_deref() == Some("ferment") {
        if let Some(fs) = patient.and_then(|t| t.food.as_ref()) {
            if ferment_hours(fs, facts.place.air_c).is_none() {
                return Err(tried("not_fermentable"));
            }
        }
    }
    Ok(heat_kind)
}

/// Social qualification (s12 3.1.3 qualify): labels, never forbids.
pub fn qualify(cls: &str, f: &FoodFrame, facts: &FoodFacts) -> Vec<SocialQual> {
    let me = facts.actor.id;
    let mut out = Vec::new();
    for r in [Role::Patient, Role::Material] {
        let Some(id) = f.get(r) else { continue };
        let Some(t) = facts.thing(id) else { continue };
        if let Some(owner) = t.owner.filter(|o| *o != me) {
            let key = if CONSUMING.contains(&cls) { "consume" } else { "use" };
            out.push(SocialQual::new(QualKind::Property, key, me).victim(Some(EntityId::Actor(owner))).thing(Some(id.clone())));
        }
    }
    if cls == "milk" {
        if let Some(b) = f.get(Role::Source).and_then(|id| facts.being(id)) {
            if let Some(owner) = b.owner.filter(|o| *o != me) {
                out.push(SocialQual::new(QualKind::Property, "take_produce", me).victim(Some(EntityId::Actor(owner))).thing(Some(b.id.clone())));
            }
        }
    }
    if ["feed", "give_drink"].contains(&cls) {
        if let Some(b) = f.get(Role::Recipient).and_then(|id| facts.being(id)) {
            if b.person && b.consent == Some(false) {
                out.push(SocialQual::new(QualKind::Person, "force_feed", me).victim(Some(b.id.clone())));
            }
        }
    }
    if cls == "set_table" {
        if let Some(r) = f.get(Role::Recipient) {
            out.push(SocialQual::new(QualKind::Custom, "hospitality", me).victim(Some(r.clone())));
        }
    }
    out
}

/// check_spec (s12 3.1.3).
pub fn check_spec(cls: &str, f: &FoodFrame, facts: &FoodFacts) -> Option<CheckSpec> {
    let c = class(cls)?;
    let skill = skill_of(c.skill.as_deref()?)?;
    let base = difficulty_of(c.difficulty.as_deref()?)?;
    let mut steps = 0;
    if f.get(Role::Instrument).and_then(|id| facts.thing(id)).and_then(FoodThing::tool_def).is_some_and(|d| d.improvised) {
        steps += 1;
    }
    if c.skill.as_deref() == Some("craft") {
        if facts.place.lux < 1.0 {
            steps += 1;
        }
        if facts.actor.cold_hands {
            steps += 1;
        }
    }
    if cls == "cut" && f.get(Role::Patient).and_then(|id| facts.thing(id)).and_then(|t| t.food.as_ref()).is_some_and(|fs| fs.has(FoodLabel::Frozen)) {
        steps += 1;
    }
    if cls == "milk" {
        if let Some(b) = f.get(Role::Source).and_then(|id| facts.being(id)) {
            if !b.tame {
                steps += 2;
            }
            if b.tied {
                steps -= 1;
            }
        }
    }
    if cls == "fry" && f.get(Role::Material).is_none() {
        steps += 1;
    }
    Some(CheckSpec::new(skill, shift_difficulty(base, steps)))
}

/// eat_mass(frame, thing).
pub fn eat_mass(f: &FoodFrame, t: Option<&FoodThing>) -> f64 {
    let Some(t) = t else { return 0.3 };
    let m = t.mass();
    match f.amount {
        Some(a) => m * a.share(),
        None => {
            let unit = t.food.as_ref().and_then(|fs| fs.def()).map_or(m, |d| d.unit_kg);
            if m <= 1.5 * unit {
                m
            } else {
                unit
            }
        }
    }
}

/// Cost (s12 3.1.4).
pub fn cost(cls: &str, f: &FoodFrame, facts: &FoodFacts, heat_kind: Option<&str>) -> FoodCost {
    let Some(c) = class(cls) else { return FoodCost { active_s: 0.0, passive_s: 0.0, attend: false, met: "stand".into(), process: false } };
    let patient = f.get(Role::Patient).and_then(|id| facts.thing(id));
    let mass = patient.map_or(0.0, FoodThing::mass);
    let units = match c.work.unit.as_str() {
        "kg" => {
            if ["eat", "feed"].contains(&cls) {
                eat_mass(f, patient)
            } else {
                mass.max(0.05)
            }
        }
        "item" => f64::from(patient.map_or(1, |t| t.count.max(1))),
        "l" => match patient {
            None => 0.25,
            Some(_) if ["drink", "give_drink"].contains(&cls) => mass.min(0.5),
            Some(_) => mass,
        },
        "milk" => {
            let sp = f.get(Role::Source).and_then(|id| facts.being(id)).and_then(milk_species);
            sp.and_then(|s| data().tools.milk.get(&s)).map_or(1.0, |m| m.l_per_milking / m.l_per_min.max(1e-6))
        }
        _ => 1.0,
    };
    let instrument_pace = f.get(Role::Instrument).and_then(|id| facts.thing(id)).and_then(FoodThing::tool_def).map_or(1.0, |d| d.pace);
    let sp = if c.skill.as_deref() == Some("craft") { skill_pace(facts.actor.craft) } else { 1.0 };
    let pace = (facts.actor.pace * instrument_pace * sp).max(0.05);
    let active = if c.work.unit == "milk" { 60.0 * units / pace } else { c.work.s * units / pace };
    let k = we_core::math::powf(mass.max(0.05), 2.0 / 3.0);
    let hp = heat_pace(heat_kind);
    let fs = patient.and_then(|t| t.food.as_ref());
    let passive = match (c.passive.as_deref(), fs) {
        (Some("cook"), Some(fs)) => c.method.as_deref().and_then(CookMethod::of).and_then(|m| cook_minutes(fs, m, mass, heat_kind)).map_or(0.0, |mins| 60.0 * mins * (1.0 - fs.cook).max(0.0)),
        (Some("dry"), Some(fs)) => {
            let env = DryEnv { sun: facts.place.sun, fire: facts.heat_modes().iter().any(|(m, k)| m == "dry" && k != "sun"), rh_pct: facts.place.rh_pct, air_c: facts.place.air_c };
            3600.0 * (1.0 - fs.dry) / dry_per_h(env).max(1e-6)
        }
        (Some("ferment"), Some(fs)) => ferment_hours(fs, facts.place.air_c).map_or(0.0, |h| 3600.0 * h * (1.0 - fs.ferm)),
        (Some("melt"), _) => 300.0 * k / hp.max(0.05),
        (Some("chill"), _) => {
            if cls == "freeze" {
                14400.0 * k
            } else {
                3600.0 * k
            }
        }
        (Some("thaw"), fs) => {
            if fs.is_some_and(|s| s.has(FoodLabel::Frozen)) {
                3600.0 * k / hp.max(0.2)
            } else {
                600.0 * k / hp.max(0.2)
            }
        }
        (Some("steep"), _) => 600.0,
        _ => 0.0,
    };
    let (active, passive) = (r1(active), r1(passive));
    let process = facts.step_s.is_some_and(|s| active + passive > s);
    FoodCost { active_s: active, passive_s: passive, attend: c.attend.unwrap_or(false), met: c.met.clone(), process }
}

/// resolve(frame, facts) (s12 3.1.3): try [c] ++ resolve ++ ALT[c]; abstract classes are skipped; the
/// first allowed wins, else the first failure.
pub fn judge(frame: &FoodFrame, facts: &FoodFacts) -> Result<FoodVerdict, FamRefusal> {
    let Some(c0) = class(&frame.class) else { return Err(refuse("unclear")) };
    let mut tries: Vec<String> = vec![frame.class.clone()];
    tries.extend(c0.resolve.iter().cloned());
    tries.extend(alt_of(&frame.class).iter().map(|s| s.to_string()));
    let mut first_err: Option<FamRefusal> = None;
    let mut seen: Vec<String> = Vec::new();
    for cls in tries {
        if seen.contains(&cls) {
            continue;
        }
        seen.push(cls.clone());
        let Some(c) = class(&cls) else { continue };
        if !c.resolve.is_empty() {
            continue;
        }
        let f = bind(&cls, frame, facts);
        match judge_bound(&cls, &f, facts) {
            Ok(heat) => {
                let cost = cost(&cls, &f, facts, heat.as_deref());
                return Ok(FoodVerdict { class: cls.clone(), check: check_spec(&cls, &f, facts), quals: qualify(&cls, &f, facts), heat_kind: heat, frame: f, cost });
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
    }
    Err(first_err.unwrap_or_else(|| refuse("unclear")))
}

/// Outcome kind of a degree (s12 3.1.5): full when no roll or degree >= 1, else the class fail map.
pub fn outcome_kind(cls: &str, degree: Option<Degree>) -> String {
    let Some(c) = class(cls) else { return "full".into() };
    match degree {
        None => "full".into(),
        Some(_) if c.skill.is_none() => "full".into(),
        Some(d) if d.value() >= 1 => "full".into(),
        Some(d) => {
            let k = d.value().max(-3).to_string();
            c.fail.get(&k).cloned().unwrap_or_else(|| "partial".into())
        }
    }
}

fn grade_of_kind(kind: &str) -> Grade {
    match kind {
        "full" => Grade::Good,
        "partial" | "under" | "miss" => Grade::Poor,
        "spoil" | "burnt" | "spill" => Grade::Spoil,
        k if k.starts_with("injury") => Grade::Harm,
        _ => Grade::Fail,
    }
}

/// One food outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodOutcome {
    pub kind: String,
    pub grade: Grade,
    pub effects: Vec<MatEffect>,
    pub sign: Sign,
}

struct Out<'a> {
    facts: &'a FoodFacts,
    dice: &'a dyn Dice,
    now: Vec<MatEffect>,
    later: Vec<MatEffect>,
}

impl Out<'_> {
    fn set(&mut self, later: bool, thing: &EntityId, state: FoodState) {
        let e = MatEffect::FoodSet { thing: thing.clone(), state };
        if later {
            self.later.push(e)
        } else {
            self.now.push(e)
        }
    }
    fn mass(&mut self, later: bool, thing: &EntityId, kg: f64) {
        let e = MatEffect::Num { entity: thing.clone(), key: "mass_kg".into(), value: kg.max(0.0) };
        if later {
            self.later.push(e)
        } else {
            self.now.push(e)
        }
    }
    fn consume(&mut self, later: bool, thing: &EntityId, kg: Option<f64>) {
        let e = MatEffect::Consumed { thing: thing.clone(), kg, count: None };
        if later {
            self.later.push(e)
        } else {
            self.now.push(e)
        }
    }
    fn made(&mut self, later: bool, food: FoodState, kg: f64, at: Option<EntityId>, from: Vec<EntityId>) {
        let mut m = MadeThing::new(&food.food, kg);
        m.at = at;
        m.from = from;
        m.food = Some(food);
        if later {
            self.later.push(MatEffect::Made(m))
        } else {
            self.now.push(MatEffect::Made(m))
        }
    }
    fn ingest(&mut self, eater: EntityId, suffix: &str, fs: &FoodState, m: f64, share: f64) {
        let (kcal, ml) = nutrition(fs, m);
        let salt = self.facts.place.salt_water && fs.food == "water";
        if kcal != 0.0 {
            self.now.push(MatEffect::Need { who: eater.clone(), need: NeedKind::Kcal, delta: kcal });
        }
        if ml != 0.0 {
            self.now.push(MatEffect::Need { who: eater.clone(), need: if salt { NeedKind::SeaMl } else { NeedKind::Ml }, delta: ml });
        }
        let eth = ethanol_g(fs, m);
        if eth > 0.0 {
            self.now.push(MatEffect::Intox { who: eater.clone(), ethanol_g: eth });
        }
        if let Some(p) = roll_poison(self.dice, suffix, fs, share, self.facts.now_min) {
            self.now.push(MatEffect::Poison { who: eater, poison: p });
        }
    }
}

/// Sense and lifetime (h) of a trace key; a key without a row, or a sense that is none, is an error.
fn trace_row(table: &BTreeMap<String, TraceDef>, key: &str) -> Result<(Sense, f64), String> {
    let d = table.get(key).ok_or_else(|| format!("unknown trace {key}"))?;
    let sense = Sense::of(&d.sense).ok_or_else(|| format!("trace {key}: unknown sense {:?}", d.sense))?;
    Ok((sense, d.fade_h))
}

/// outcome(verdict, degree, facts, dice) (s12 3.1.5).
///
/// # Panics
/// On a class trace without a valid row, as `data()` does: `FoodData::parse` refuses such tables.
pub fn outcome(v: &FoodVerdict, degree: Option<Degree>, facts: &FoodFacts, dice: &dyn Dice) -> FoodOutcome {
    let cls = v.class.as_str();
    let c = class(cls);
    let kind = outcome_kind(cls, degree);
    let grade = grade_of_kind(&kind);
    let me = facts.actor.id;
    let f = &v.frame;
    let patient = f.get(Role::Patient).and_then(|id| facts.thing(id));
    let pid = patient.map(|t| t.id.clone());
    let fs = patient.and_then(|t| t.food.clone());
    let mass = patient.map_or(0.0, FoodThing::mass);
    let deferred = v.cost.passive_s > 0.0;
    let mut o = Out { facts, dice, now: vec![MatEffect::Time { who: me, seconds: v.cost.active_s }], later: Vec::new() };
    let full = kind == "full";
    let partial = kind == "partial";
    let spoil = kind == "spoil";
    let container = f.get(Role::Instrument).or_else(|| f.get(Role::Destination)).cloned();
    let result = c.map_or("", |c| c.result.as_str());
    match (result, &pid, &fs) {
        ("slice" | "peel" | "gut" | "pluck" | "wash" | "cover", Some(p), Some(s)) => {
            if !partial {
                let mut s2 = s.clone();
                let label = match result {
                    "slice" => FoodLabel::Sliced,
                    "peel" => FoodLabel::Peeled,
                    "gut" => FoodLabel::Gutted,
                    "pluck" => FoodLabel::Plucked,
                    "wash" => FoodLabel::Washed,
                    _ => FoodLabel::Covered,
                };
                s2.labels.insert(label);
                if spoil {
                    s2.spoil += 0.5;
                }
                o.set(false, p, s2);
                if result == "gut" {
                    o.mass(false, p, mass * 0.85);
                }
                if result == "peel" && !s.keys().iter().any(|k| k == "guttable") {
                    o.mass(false, p, mass * 0.9);
                }
            }
        }
        ("butcher", Some(p), Some(s)) => {
            let share = if full { 1.0 } else if partial { 0.5 } else { 0.8 };
            if let Some(d) = s.def() {
                let into = d.into.get("butcher").cloned().unwrap_or_else(|| "meat".into());
                let y = d.yield_.get("butcher").copied().unwrap_or(0.5);
                o.made(false, new_state(&into, &[], s.spoil), mass * y * share, None, vec![p.clone()]);
            }
            if partial {
                o.mass(false, p, mass * 0.5);
            } else {
                o.consume(false, p, None);
            }
        }
        ("mix" | "knead", Some(p), Some(s)) => {
            let d = s.def();
            let into = d.and_then(|d| d.into.get("mix").cloned());
            if !partial {
                match into {
                    Some(t) => {
                        let water = mass * d.and_then(|d| d.needs_water.get("mix").copied()).unwrap_or(0.6);
                        let mut st = new_state(&t, &[], if spoil { 0.5 } else { s.spoil });
                        if result == "knead" && full {
                            st.labels.insert(FoodLabel::Kneaded);
                        }
                        o.made(false, st, mass + water, container.clone(), vec![p.clone()]);
                        o.consume(false, p, None);
                        if let Some(w) = facts.sorted_things().into_iter().find(|t| t.at.reach() && t.is_water() && &t.id != p) {
                            o.consume(false, &w.id.clone(), Some(water));
                        }
                    }
                    None => {
                        if s.keys().iter().any(|k| k == "kneadable") {
                            let mut s2 = s.clone();
                            s2.labels.insert(FoodLabel::Kneaded);
                            if spoil {
                                s2.spoil = s2.spoil.max(0.5);
                            }
                            o.set(false, p, s2);
                        }
                    }
                }
            }
        }
        ("cook" | "smoke", Some(p), Some(s)) => {
            if let Some(m) = c.and_then(|c| c.method.as_deref()).and_then(CookMethod::of) {
                let frac = match kind.as_str() {
                    "full" => 1.0,
                    "under" | "partial" => 0.6,
                    "burnt" => 2.0,
                    _ => 1.0,
                };
                let mut done = cook_apply(s, m, frac);
                if kind == "burnt" && m == CookMethod::Boil {
                    done.state.labels.insert(FoodLabel::Burnt);
                }
                let water_k = s.def().and_then(|d| d.needs_water.get("boil").copied()).unwrap_or(0.0);
                if done.transformed {
                    let k = match m {
                        CookMethod::Boil => 1.0 + water_k,
                        CookMethod::Bake => 0.85,
                        _ => 1.0,
                    };
                    o.made(deferred, done.state, mass * k, container.clone(), vec![p.clone()]);
                    o.consume(deferred, p, None);
                    if m == CookMethod::Boil && water_k > 0.0 {
                        if let Some(w) = facts.sorted_things().into_iter().find(|t| t.at.reach() && t.is_water() && &t.id != p) {
                            o.consume(deferred, &w.id.clone(), Some(mass * water_k));
                        }
                    }
                } else {
                    let k = match m {
                        CookMethod::Fry | CookMethod::Roast | CookMethod::Bake => 0.75,
                        CookMethod::Smoke => 0.6,
                        _ => 1.0,
                    };
                    o.set(deferred, p, done.state);
                    if k < 1.0 {
                        o.mass(deferred, p, mass * k);
                    }
                }
                if m == CookMethod::Fry {
                    if let Some(fat) = f.get(Role::Material) {
                        o.consume(deferred, fat, Some(0.02));
                    }
                }
            }
        }
        ("salt", Some(p), Some(s)) => {
            if let Some(m) = f.get(Role::Material) {
                o.consume(false, m, Some(salt_needed_kg(mass)));
            }
            if !partial {
                let mut s2 = s.clone();
                s2.labels.insert(FoodLabel::Salted);
                o.set(false, p, s2);
            }
        }
        ("dry", Some(p), Some(s)) => {
            let mut s2 = s.clone();
            if partial {
                s2.dry = 0.5;
            } else {
                s2.labels.insert(FoodLabel::Dried);
                s2.dry = 1.0;
                if spoil {
                    s2.spoil += 0.6;
                }
                let w = s.def().map_or(0.0, |d| d.water_pct);
                o.mass(true, p, mass * (1.0 - 0.8 * w / 100.0));
            }
            o.set(true, p, s2);
        }
        ("ferment", Some(p), Some(s)) => {
            let mut now = s.clone();
            now.labels.insert(FoodLabel::Fermenting);
            o.set(false, p, now.clone());
            if !partial {
                let d = s.def();
                let into = d.and_then(|d| d.into.get("ferment").cloned());
                let base_spoil = if spoil { s.spoil.max(1.6) } else { s.spoil };
                match into {
                    Some(t) => {
                        let w = d.and_then(|d| d.needs_water.get("ferment").copied()).unwrap_or(0.0);
                        let mut st = new_state(&t, &[], base_spoil);
                        st.labels.insert(FoodLabel::Fermented);
                        o.made(true, st, mass * (1.0 + w), container.clone(), vec![p.clone()]);
                        o.consume(true, p, None);
                        if let Some(need) = d.and_then(|d| d.ferment_needs.clone()) {
                            if let Some(salt) = facts.sorted_things().into_iter().find(|t| t.at.reach() && t.food.as_ref().is_some_and(|x| x.food == need)) {
                                o.consume(true, &salt.id.clone(), Some(salt_needed_kg(mass)));
                            }
                        }
                    }
                    None => {
                        let mut st = now;
                        st.labels.remove(&FoodLabel::Fermenting);
                        st.labels.insert(FoodLabel::Fermented);
                        st.ferm = 1.0;
                        st.spoil = base_spoil;
                        o.set(true, p, st);
                    }
                }
            }
        }
        ("grind" | "churn", Some(p), Some(s)) => {
            let share = match kind.as_str() {
                "full" => 1.0,
                "partial" => 0.5,
                "spoil" => 0.7,
                _ => 0.5,
            };
            let d = s.def();
            let rate = if result == "grind" { 0.95 } else { d.and_then(|d| d.yield_.get("churn").copied()).unwrap_or(0.04) };
            match d.and_then(|d| d.into.get(result).cloned()) {
                Some(t) => {
                    o.made(false, new_state(&t, &[], s.spoil), mass * share * rate, container.clone(), vec![p.clone()]);
                    if share < 1.0 {
                        o.mass(false, p, mass * (1.0 - share));
                    } else {
                        o.consume(false, p, None);
                    }
                }
                None => {
                    let mut s2 = s.clone();
                    s2.labels.insert(FoodLabel::Peeled);
                    o.set(false, p, s2);
                }
            }
        }
        ("crack", Some(p), Some(s)) => {
            let mut s2 = s.clone();
            s2.labels.insert(FoodLabel::Peeled);
            o.set(false, p, s2);
            o.mass(false, p, mass * 0.45);
        }
        ("melt" | "chill" | "freeze" | "thaw", Some(p), Some(s)) => {
            let mut s2 = s.clone();
            match result {
                "melt" => {
                    s2.labels.insert(FoodLabel::Melted);
                }
                "chill" => {
                    s2.labels.insert(FoodLabel::Chilled);
                }
                "freeze" => {
                    s2.labels.insert(FoodLabel::Frozen);
                }
                _ => {
                    s2.labels.remove(&FoodLabel::Frozen);
                    s2.labels.remove(&FoodLabel::Chilled);
                }
            }
            o.set(true, p, s2);
        }
        ("steep", Some(p), Some(s)) => {
            let vessel = container.as_ref().and_then(|id| facts.thing(id)).and_then(FoodThing::tool_def).and_then(|d| d.vessel_l).unwrap_or(0.5);
            if let Some(t) = s.def().and_then(|d| d.into.get("steep").cloned()) {
                o.made(true, new_state(&t, &[FoodLabel::Boiled, FoodLabel::Cooked], 0.0), vessel, container.clone(), vec![p.clone()]);
            }
            o.consume(true, p, None);
            if let Some(w) = facts.sorted_things().into_iter().find(|t| t.at.reach() && t.is_water() && &t.id != p) {
                o.consume(true, &w.id.clone(), Some(vessel));
            }
        }
        ("strain", Some(p), _) => {
            if kind == "spill" {
                o.mass(false, p, mass * 0.5);
            }
        }
        ("pour", Some(p), Some(s)) => {
            let dest = f.get(Role::Destination).and_then(|id| facts.thing(id));
            let cap = dest.and_then(FoodThing::tool_def).and_then(|d| d.vessel_l).unwrap_or(mass);
            let moved = mass.min(cap);
            o.made(false, s.clone(), moved, dest.map(|d| d.id.clone()), vec![p.clone()]);
            o.consume(false, p, Some(moved));
        }
        ("set_table", Some(p), _) => {
            if let Some(place) = facts.place.id.clone() {
                o.now.push(MatEffect::State { entity: p.clone(), key: "at".into(), value: format!("{place:?}") });
            }
        }
        ("store", Some(p), Some(s)) => {
            let mut s2 = s.clone();
            s2.labels.insert(FoodLabel::Stored);
            if facts.place.cold {
                s2.labels.insert(FoodLabel::Chilled);
            }
            if f.get(Role::Destination).and_then(|id| facts.thing(id)).is_some_and(|t| t.caps().iter().any(|c| c == "lid")) {
                s2.labels.insert(FoodLabel::Covered);
            }
            o.set(false, p, s2);
        }
        ("eat", Some(p), Some(s)) => {
            let m = eat_mass(f, patient);
            let share = if mass > 0.0 { (m / mass).min(1.0) } else { 1.0 };
            o.ingest(EntityId::Actor(me), "", s, m, share);
            o.consume(false, p, Some(m));
            if s.has(FoodLabel::Burnt) {
                o.now.push(MatEffect::Mood { who: EntityId::Actor(me), axis: MoodAxis::Pleasure, delta: -5 });
            }
        }
        ("drink", Some(p), Some(s)) => {
            let m = match f.amount {
                Some(a) => mass * a.share(),
                None => mass.min(0.25),
            };
            o.ingest(EntityId::Actor(me), "", s, m, if mass > 0.0 { (m / mass).min(1.0) } else { 1.0 });
            o.consume(false, p, Some(m));
        }
        ("feed" | "give_drink", Some(p), Some(s)) => {
            if let Some(r) = f.get(Role::Recipient).cloned() {
                let m = if result == "feed" { eat_mass(f, patient) } else { mass.min(0.25) };
                o.ingest(r.clone(), &format!(":{r:?}"), s, m, if mass > 0.0 { (m / mass).min(1.0) } else { 1.0 });
                o.consume(false, p, Some(m));
            }
        }
        ("taste", Some(p), Some(s)) => {
            let unit = s.def().map_or(0.1, |d| d.unit_kg);
            let m = mass.min(unit * 0.1);
            o.ingest(EntityId::Actor(me), "", s, m, data().spoil.taste_share);
            o.now.push(MatEffect::State { entity: EntityId::Actor(me), key: "mouth_has".into(), value: format!("{p:?}") });
            if full {
                o.now.push(MatEffect::Perceived { who: me, channel: Sense::Touch, tag: taste_tag(s) });
            }
        }
        ("sniff", Some(_), Some(s)) if full => {
            o.now.push(MatEffect::Perceived { who: me, channel: Sense::Smell, tag: food_level(s).key().to_string() });
        }
        _ => {}
    }
    // Classes without a patient food.
    match result {
        "drink" if pid.is_none() => {
            // From the place: 0.25 L of water; risk when the water is not clean; sea water.
            let water = new_state("water", &[], 0.0);
            let m = 0.25;
            o.now.push(MatEffect::Need { who: EntityId::Actor(me), need: if facts.place.salt_water { NeedKind::SeaMl } else { NeedKind::Ml }, delta: 250.0 });
            if !facts.place.water_clean {
                let risk = data().tools.dirty_water_risk as u16;
                let ill = dice.die(":ill", 1000).unwrap_or(1000);
                let sev = dice.die(":sev", 100).unwrap_or(100);
                let on = dice.die(":onset", 100).unwrap_or(100);
                let mut w = water.clone();
                w.labels.remove(&FoodLabel::Cooked);
                if let Some(pz) = poison(risk, ill, sev, on, &w, facts.now_min) {
                    o.now.push(MatEffect::Poison { who: EntityId::Actor(me), poison: pz });
                }
            }
            let _ = m;
        }
        "milk" => {
            if let Some(b) = f.get(Role::Source).and_then(|id| facts.being(id)) {
                let share = match kind.as_str() {
                    "full" => 1.0,
                    "partial" => 0.5,
                    "spoil" => 0.3,
                    _ => 0.2,
                };
                if let Some(sp) = milk_species(b) {
                    let mdef = data().tools.milk.get(&sp);
                    let minutes = mdef.map_or(1.0, |m| m.l_per_milking / m.l_per_min.max(1e-6));
                    let cap = container.as_ref().and_then(|id| facts.thing(id)).and_then(FoodThing::tool_def).and_then(|d| d.vessel_l).unwrap_or(f64::INFINITY);
                    let litres = milk_yield_l(&sp, minutes, share).min(cap);
                    let st = new_state("milk", &[], if spoil { 0.5 } else { 0.0 });
                    o.made(false, st, litres, container.clone(), vec![b.id.clone()]);
                    o.now.push(MatEffect::Num { entity: b.id.clone(), key: "milked_at".into(), value: facts.now_min as f64 });
                }
            }
        }
        "breastfeed" => {
            if let Some(r) = f.get(Role::Recipient).cloned() {
                let bf = &data().tools.breastfeed;
                let kcal = (bf.ml * bf.kcal_100ml / 100.0).round();
                o.now.push(MatEffect::Need { who: r.clone(), need: NeedKind::Kcal, delta: kcal });
                o.now.push(MatEffect::Need { who: r, need: NeedKind::Ml, delta: bf.ml });
                o.now.push(MatEffect::Need { who: EntityId::Actor(me), need: NeedKind::Kcal, delta: -kcal });
                o.now.push(MatEffect::Need { who: EntityId::Actor(me), need: NeedKind::Ml, delta: -bf.ml });
            }
        }
        "spit" => {
            o.now.push(MatEffect::State { entity: EntityId::Actor(me), key: "mouth_has".into(), value: String::new() });
            o.now.push(MatEffect::PoisonCut { who: EntityId::Actor(me), share: data().spoil.spit_cut });
        }
        "vomit" => {
            o.now.push(MatEffect::Mood { who: EntityId::Actor(me), axis: MoodAxis::Pleasure, delta: -10 });
            if let Some(p) = &facts.actor.poison {
                if (facts.now_min - p.from_min) as f64 <= data().spoil.vomit_window_min {
                    let r = dice.die(":vomit", 100).unwrap_or(100);
                    if f64::from(r) <= data().spoil.vomit_cut * 100.0 {
                        o.now.push(MatEffect::PoisonCut { who: EntityId::Actor(me), share: 1.0 });
                    }
                }
            }
        }
        _ => {}
    }
    // Injuries.
    if let Some(inj) = kind.strip_prefix("injury_") {
        let (wk, part) = match inj {
            "cut" => ("cut", "hand"),
            "burn" => ("burn", "hand"),
            "crush" => ("crush", "hand"),
            _ => ("blunt", "leg"),
        };
        o.now.push(MatEffect::Wound { who: EntityId::Actor(me), kind: wk.into(), part: part.into(), sev: 1, cause: cls.into() });
    }
    // Traces (none on partial, except cut and butcher).
    if kind != "partial" || ["cut", "butcher"].contains(&cls) {
        for t in c.map(|c| c.traces.as_slice()).unwrap_or(&[]) {
            let (sense, fade_h) = match trace_row(&data().traces, t) {
                Ok(row) => row,
                Err(e) => panic!("embedded food tables are invalid: class {cls}: {e}"),
            };
            o.now.push(MatEffect::Trace { place: facts.place.id.clone(), kind: t.clone(), sense, fade_h, by: me });
        }
    }
    for q in &v.quals {
        o.now.push(MatEffect::Qual(q.clone()));
    }
    if !o.later.is_empty() || v.cost.passive_s > 0.0 {
        let then = std::mem::take(&mut o.later);
        o.now.push(MatEffect::Process { left_s: v.cost.passive_s, attend: v.cost.attend, then });
    }
    let sign = c.map_or_else(|| Sign::of_class(cls), |c| Sign { sight: c.sign.get("sight").cloned().or_else(|| Some(cls.to_string())), sound: c.sign.get("sound").cloned(), smell: c.sign.get("smell").cloned(), loud: 0 });
    FoodOutcome { kind, grade, effects: o.now, sign }
}

/// Perceived taste tag: the spoil level, or when fresh the first of burnt / raw / sour / salty.
pub fn taste_tag(s: &FoodState) -> String {
    let lvl = food_level(s);
    if lvl != SpoilLevel::Fresh {
        return lvl.key().into();
    }
    if s.has(FoodLabel::Burnt) {
        "burnt".into()
    } else if s.has(FoodLabel::Raw) {
        "raw".into()
    } else if s.has(FoodLabel::Fermented) {
        "sour".into()
    } else if s.has(FoodLabel::Salted) {
        "salty".into()
    } else {
        "fresh".into()
    }
}

/// interrupt(done_share): the half-done product of a passive process.
pub fn interrupt(v: &FoodVerdict, done_share: f64, facts: &FoodFacts) -> Vec<MatEffect> {
    let share = done_share.clamp(0.0, 1.0);
    let Some(p) = v.frame.get(Role::Patient).and_then(|id| facts.thing(id)) else { return Vec::new() };
    let Some(fs) = &p.food else { return Vec::new() };
    let c = class(&v.class);
    match c.and_then(|c| c.passive.as_deref()) {
        Some("cook") => {
            let Some(m) = c.and_then(|c| c.method.as_deref()).and_then(CookMethod::of) else { return Vec::new() };
            vec![MatEffect::FoodSet { thing: p.id.clone(), state: cook_apply(fs, m, share).state }]
        }
        Some("dry") => {
            let mut s = fs.clone();
            s.dry = (s.dry + share).min(1.0);
            vec![MatEffect::FoodSet { thing: p.id.clone(), state: s }]
        }
        Some("ferment") => {
            let mut s = fs.clone();
            s.labels.insert(FoodLabel::Fermenting);
            s.ferm = (s.ferm + share).min(1.0);
            vec![MatEffect::FoodSet { thing: p.id.clone(), state: s }]
        }
        _ => Vec::new(),
    }
}

/// One menu row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionOption {
    pub family: String,
    pub class: String,
    pub bindings: BTreeMap<Role, Bind>,
    /// Lower = more urgent.
    pub rank: f64,
}

/// offer (s12 3.1.3): every class the judge allows on a perceived target, ranked.
pub fn offer(facts: &FoodFacts, limit: usize) -> Vec<ActionOption> {
    let mut rows: Vec<ActionOption> = Vec::new();
    let heat = !facts.heat_modes().is_empty();
    for (cls, c) in &data().classes {
        if ["spit", "cook"].contains(&cls.as_str()) || (cls == "vomit" && facts.actor.poison.is_none()) {
            continue;
        }
        let mut frames: Vec<FoodFrame> = Vec::new();
        if c.roles.contains_key("patient") {
            for t in facts.sorted_things().into_iter().filter(|t| t.food.is_some() && t.at.reach()) {
                frames.push(FoodFrame::new(cls).with(Role::Patient, t.id.clone()));
            }
        } else if c.need.beast_milk {
            for b in facts.beings.iter().filter(|b| !b.person) {
                frames.push(FoodFrame::new(cls).with(Role::Source, b.id.clone()));
            }
        } else if c.need.recipient {
            for b in &facts.beings {
                frames.push(FoodFrame::new(cls).with(Role::Recipient, b.id.clone()));
            }
        } else {
            frames.push(FoodFrame::new(cls));
        }
        for fr in frames {
            if c.need.recipient && c.roles.contains_key("patient") {
                // feed / give drink: pair the food with each being.
                for b in &facts.beings {
                    let mut f2 = fr.clone();
                    f2.roles.insert(Role::Recipient, Bind::Entity(b.id.clone()));
                    push_row(&mut rows, cls, &f2, facts, heat);
                }
            } else {
                push_row(&mut rows, cls, &fr, facts, heat);
            }
        }
    }
    rows.sort_by(|a, b| a.rank.total_cmp(&b.rank).then_with(|| a.class.cmp(&b.class)).then_with(|| a.bindings.cmp(&b.bindings)));
    rows.truncate(limit);
    rows
}

fn push_row(rows: &mut Vec<ActionOption>, cls: &str, fr: &FoodFrame, facts: &FoodFacts, heat: bool) {
    let Ok(v) = judge(fr, facts) else { return };
    if v.class != cls {
        return;
    }
    let rank = match cls {
        "eat" => 10.0 - facts.actor.hunger.min(9.0),
        "drink" | "give_drink" => 10.0 - facts.actor.thirst.min(9.0),
        "boil" | "fry" | "roast" | "bake" if heat => 30.0,
        "sniff" | "taste" | "pour" | "cover" | "chill" | "store" | "thaw" => 70.0,
        _ => 50.0,
    };
    let row = ActionOption { family: FOOD.into(), class: cls.into(), bindings: v.frame.roles.clone(), rank };
    if !rows.iter().any(|r| r.class == row.class && r.bindings == row.bindings) {
        rows.push(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::food::data::{FoodData, CLASSES_JSON, FOODS_JSON, SPOIL_JSON, TOOLS_JSON};

    #[test]
    fn a_trace_without_a_valid_row_is_an_error_not_a_sight_of_a_day() {
        let row = |sense: &str| TraceDef { sense: sense.into(), fade_h: 48.0 };
        let table: BTreeMap<String, TraceDef> = [("vomit".to_string(), row("smell")), ("odd".to_string(), row("taste"))].into();
        assert_eq!(trace_row(&table, "vomit"), Ok((Sense::Smell, 48.0)));
        assert!(trace_row(&table, "vomitt").unwrap_err().contains("vomitt"));
        assert!(trace_row(&table, "odd").unwrap_err().contains("taste"));
    }

    #[test]
    fn every_class_trace_has_a_row_and_a_misspelled_one_is_refused_at_load() {
        for (id, c) in &data().classes {
            for t in &c.traces {
                assert!(trace_row(&data().traces, t).is_ok(), "{id}: {t}");
            }
        }
        let mut classes: serde_json::Value = serde_json::from_str(CLASSES_JSON).unwrap();
        classes["classes"]["vomit"]["traces"] = serde_json::json!(["vomitt"]);
        let err = FoodData::parse(FOODS_JSON, TOOLS_JSON, &classes.to_string(), SPOIL_JSON).unwrap_err();
        assert!(err.contains("class vomit: unknown trace vomitt"), "{err}");
    }

    #[test]
    fn an_outcome_lays_the_table_sense_and_lifetime() {
        let facts = FoodFacts::new(FoodActor::human(ActorId::Person(we_core::id::PersonId(1))));
        let v = judge(&FoodFrame::new("vomit"), &facts).unwrap();
        let out = outcome(&v, None, &facts, &NoDice);
        let laid: Vec<_> = out.effects.iter().filter_map(|e| if let MatEffect::Trace { kind, sense, fade_h, .. } = e { Some((kind.as_str(), *sense, *fade_h)) } else { None }).collect();
        assert_eq!(laid, [("vomit", Sense::Smell, 48.0)]);
    }
}
